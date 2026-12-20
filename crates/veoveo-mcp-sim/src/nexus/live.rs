//! Run-owned observations and command inboxes, exposed only after native Task admission.
use super::economy::{AppliedMove, ApplyMove, InspectForkMoves, InspectMoves, MoveList};
use super::{family, task};
use crate::{
    api::{RunExecution, SimPermission, ground::GroundGrid, live::*},
    history::EvidenceFailure,
    retention::{self, Access, ArtifactUpload, AuthorityUnavailable},
    work::RUN,
};
use axionomy_store::Point;
use axum::extract::ws::WebSocket;
use rmcp::{ErrorData, RoleServer, service::RequestContext};
use std::{
    collections::{BTreeMap, VecDeque, btree_map::Entry},
    future::poll_fn,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use veoveo_hub_sdk::{
    SubscriptionHub,
    definition::Product,
    durable_tasks::{TaskContext, authorized_snapshot, task_owner},
    hosting::{ClientContext, ResourceSubscriptions, RoutePolicy, hub_identity},
    ontology::{
        NodeReference, OntologyDescription, OntologyShape, RelatedNode, ShapePath, ShapeProperty,
        VocabularyIri, ontology_shape,
    },
};
use veoveo_mcp_artifact::{
    client::ArtifactClient,
    contract::{ArtifactId, ArtifactResource},
};
use veoveo_task::{TaskFailure, TaskOwner, TaskRuntime, TaskSnapshot, TaskStatus};
use veoveo_types::{ResourceAddress, TaskId};

const INBOX: usize = 16;
pub(super) use crate::api::live::TICKS_PER_SECOND;

#[derive(Default)]
pub(crate) struct LiveRuns {
    active: Mutex<BTreeMap<TaskId, ActiveRun>>,
    updates: SubscriptionHub,
}

#[derive(Clone)]
struct ActiveRun {
    commands: mpsc::Sender<Inbox>,
    window: Arc<Mutex<Window>>,
    browser: Option<BrowserClaim>,
}

type BrowserClaim = Arc<Mutex<Option<oneshot::Sender<WebSocket>>>>;

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum BrowserAttachment {
    Waiting,
    Claimed,
}

#[derive(Default)]
struct Window {
    waiting_for_gpu: bool,
    frames: VecDeque<ObservationFrame>,
    vehicles: Vec<ObservedVehicle>,
    anchor: Option<GeographicAnchor>,
    ground: Option<GroundGrid>,
    routes: Vec<ObservedRoute>,
    native: Option<NativeObservation>,
    compatibility_id: Option<crate::api::Digest>,
}

#[derive(Clone)]
pub(crate) struct NativeObservation {
    pub point: Point,
    pub moves: bool,
    pub meaning: crate::api::ObservationMeaning,
}

impl Window {
    fn push(&mut self, frame: ObservationFrame) {
        if self.frames.len() == LIVE_WINDOW_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }
}

pub(super) type Reply = oneshot::Sender<Result<AppliedReroute, String>>;
pub(super) struct Command {
    pub request: RerouteVehicle,
    pub reply: Reply,
}

pub(super) enum Inbox {
    Reroute(Command),
    InspectMoves(InspectMoves, oneshot::Sender<Result<MoveList, ErrorData>>),
    ApplyMove(ApplyMove, MoveReply),
}
pub(super) type MoveReply = oneshot::Sender<Result<AppliedMove, ErrorData>>;

pub(super) struct RunLease {
    runs: Arc<LiveRuns>,
    run: TaskId,
    window: Arc<Mutex<Window>>,
    pub commands: mpsc::Receiver<Inbox>,
    pub browser: Option<oneshot::Receiver<WebSocket>>,
}

impl LiveRuns {
    #[cfg(test)]
    pub(super) fn start(self: &Arc<Self>, run: TaskId) -> anyhow::Result<RunLease> {
        self.start_at(run, RunExecution::Background)
    }

    pub(super) fn start_at(
        self: &Arc<Self>,
        run: TaskId,
        execution: RunExecution,
    ) -> anyhow::Result<RunLease> {
        let mut active = self.active.lock().expect("live runs");
        let Entry::Vacant(entry) = active.entry(run) else {
            anyhow::bail!("this simulation Task already has a running world");
        };
        let (send, commands) = mpsc::channel(INBOX);
        let window = Arc::new(Mutex::new(Window::default()));
        let (claimed, browser) = if execution == RunExecution::Browser {
            let (send, receive) = oneshot::channel();
            (Some(Arc::new(Mutex::new(Some(send)))), Some(receive))
        } else {
            (None, None)
        };
        entry.insert(ActiveRun {
            commands: send,
            window: window.clone(),
            browser: claimed,
        });
        Ok(RunLease {
            runs: self.clone(),
            run,
            window,
            commands,
            browser,
        })
    }

    pub(super) fn claim_browser(&self, run: TaskId) -> Option<oneshot::Sender<WebSocket>> {
        let browser = self.active(run)?.browser?;
        let mut claim = browser.lock().expect("browser claim");
        if claim.as_ref()?.is_closed() {
            return None;
        }
        claim.take()
    }

    fn browser_attachment(&self, run: TaskId, status: TaskStatus) -> Option<BrowserAttachment> {
        if status != TaskStatus::Running {
            return None;
        }
        let browser = self.active(run)?.browser?;
        let claim = browser.lock().expect("browser claim");
        match claim.as_ref() {
            Some(sender) if sender.is_closed() => None,
            Some(_) => Some(BrowserAttachment::Waiting),
            None => Some(BrowserAttachment::Claimed),
        }
    }

    pub(crate) fn compatibility(&self, run: TaskId) -> Option<crate::api::Digest> {
        self.active(run)?
            .window
            .lock()
            .expect("live observation window")
            .compatibility_id
            .clone()
    }

    pub(crate) fn server_gpu(
        &self,
        run: TaskId,
        execution: RunExecution,
        status: TaskStatus,
    ) -> Option<ServerGpuState> {
        (execution == RunExecution::Background
            && status == TaskStatus::Running
            && self.waiting_for_gpu(run))
        .then_some(ServerGpuState::Busy)
    }

    pub(super) fn waiting_for_gpu(&self, run: TaskId) -> bool {
        self.active(run).is_some_and(|active| {
            active
                .window
                .lock()
                .expect("live observation window")
                .waiting_for_gpu
        })
    }

    pub(super) fn watch_completion(self: &Arc<Self>, ctx: &TaskContext, limit: Duration) {
        let query = ctx.runtime().for_owner(&ctx.task().owner).of_type(RUN);
        let task = ctx.task_id();
        let runs = self.clone();
        tokio::spawn(async move {
            let watch = async {
                let mut subscription = query.subscribe(&[task]).await?;
                if !subscription.accepted_task_ids.contains(&task) {
                    return Ok::<_, veoveo_task::TaskError>(());
                }
                while let Some(next) =
                    poll_fn(|cx| subscription.updates.as_mut().poll_next(cx)).await
                {
                    if next?.is_terminal() {
                        runs.changed(task);
                        break;
                    }
                }
                Ok(())
            };
            if !matches!(tokio::time::timeout(limit, watch).await, Ok(Ok(()))) {
                tracing::warn!(%task, "simulation task observation ended without terminal notification");
            }
        });
    }

    fn observations(&self, run: TaskId, stopped: bool) -> RunObservations {
        let mut view = RunObservations {
            run,
            frame: NEXUS_FRAME.to_owned(),
            state: if stopped {
                ObservationState::Stopped
            } else {
                ObservationState::Waiting
            },
            ticks_per_second: TICKS_PER_SECOND,
            meaning: None,
            geographic_anchor: None,
            ground: None,
            vehicles: Vec::new(),
            first_tick: None,
            last_tick: None,
            frames: Vec::new(),
            routes: Vec::new(),
        };
        if !stopped && let Some(active) = self.active(run) {
            let current = active.window.lock().expect("live observation window");
            if let Some(latest) = current.frames.back() {
                view.state = ObservationState::Advancing;
                view.first_tick = current.frames.front().map(|frame| frame.tick);
                view.last_tick = Some(latest.tick);
                view.meaning = current.native.as_ref().map(|native| native.meaning.clone());
                view.geographic_anchor = current.anchor.clone();
                view.ground = current.ground.clone();
                view.vehicles = current.vehicles.clone();
                view.frames = current.frames.iter().cloned().collect();
                view.routes = current.routes.clone();
            }
        }
        view
    }

    fn active(&self, run: TaskId) -> Option<ActiveRun> {
        self.active.lock().expect("live runs").get(&run).cloned()
    }

    fn advancing(&self, run: TaskId) -> Option<ActiveRun> {
        self.active(run).filter(|active| {
            !active
                .window
                .lock()
                .expect("live observation window")
                .frames
                .is_empty()
        })
    }

    pub(crate) fn current_native(&self, run: TaskId) -> Option<(u32, NativeObservation)> {
        let active = self.active(run)?;
        let window = active.window.lock().expect("live observation window");
        Some((window.frames.back()?.tick, window.native.clone()?))
    }

    pub(crate) fn geographic(&self, run: TaskId) -> bool {
        let Some(active) = self.active(run) else {
            return false;
        };
        let window = active.window.lock().expect("live observation window");
        !window.frames.is_empty() && window.anchor.as_ref().is_some_and(GeographicAnchor::valid)
    }

    pub(super) async fn enqueue(
        &self,
        request: RerouteVehicle,
    ) -> Result<AppliedReroute, ErrorData> {
        let active = self
            .advancing(request.run)
            .ok_or_else(|| refused("the run is not advancing"))?;
        let (reply, wait) = oneshot::channel();
        active
            .commands
            .try_send(Inbox::Reroute(Command { request, reply }))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => refused("the run command queue is full"),
                mpsc::error::TrySendError::Closed(_) => refused("the simulation run has stopped"),
            })?;
        wait.await
            .map_err(|_| refused("the run stopped before the solver confirmed the command"))?
            .map_err(refused)
    }

    async fn inspect_moves(&self, request: InspectMoves) -> Result<MoveList, ErrorData> {
        let active = self
            .advancing(request.run)
            .ok_or_else(|| refused("the run is not advancing"))?;
        let (reply, wait) = oneshot::channel();
        active
            .commands
            .try_send(Inbox::InspectMoves(request, reply))
            .map_err(|_| refused("the simulation command queue is unavailable"))?;
        wait.await
            .map_err(|_| refused("the simulation stopped before offering moves"))?
    }

    async fn apply_move(&self, request: ApplyMove) -> Result<AppliedMove, ErrorData> {
        let active = self
            .advancing(request.run)
            .ok_or_else(|| refused("the run is not advancing"))?;
        let (reply, wait) = oneshot::channel();
        active
            .commands
            .try_send(Inbox::ApplyMove(request, reply))
            .map_err(|_| refused("the simulation command queue is unavailable"))?;
        wait.await
            .map_err(|_| refused("the simulation stopped before acknowledging the move"))?
    }

    #[cfg(test)]
    pub(super) fn window_ticks(&self, run: TaskId) -> Option<(u32, u32)> {
        let active = self.active(run)?;
        let window = active.window.lock().expect("live observation window");
        Some((window.frames.front()?.tick, window.frames.back()?.tick))
    }

    pub(crate) fn changed(&self, run: TaskId) {
        let uri = LiveResource::Observations(run)
            .to_uri()
            .expect("typed live resource");
        pollster::block_on(self.updates.notify_resource_updated(uri.to_string()));
    }
}

impl RunLease {
    pub(super) fn set_waiting_for_gpu(&self, waiting: bool) {
        self.window
            .lock()
            .expect("live observation window")
            .waiting_for_gpu = waiting;
    }

    pub(super) fn bind_compatibility(&self, digest: Option<crate::api::Digest>) {
        self.window
            .lock()
            .expect("live observation window")
            .compatibility_id = digest;
    }

    pub(super) fn bind_ground(&self, ground: Option<GroundGrid>) {
        self.window.lock().expect("live observation window").ground = ground;
    }

    pub(super) fn publish(
        &self,
        anchor: Option<GeographicAnchor>,
        vehicles: Vec<ObservedVehicle>,
        frame: ObservationFrame,
        reroutes: &[AppliedReroute],
        native: Option<NativeObservation>,
    ) {
        let mut window = self.window.lock().expect("live observation window");
        if window.frames.is_empty() {
            window
                .routes
                .extend(vehicles.iter().map(|vehicle| ObservedRoute {
                    entity: vehicle.entity.clone(),
                    effective_tick: frame.tick,
                    destination_xz_m: vehicle.destination_xz_m,
                }));
        }
        window
            .routes
            .extend(reroutes.iter().map(|receipt| ObservedRoute {
                entity: receipt.entity.clone(),
                effective_tick: receipt.effective_tick,
                destination_xz_m: receipt.destination_xz_m,
            }));
        window.anchor = anchor;
        window.vehicles = vehicles;
        window.native = native;
        window.push(frame);
        drop(window);
        self.runs.changed(self.run);
    }
}

impl Drop for RunLease {
    fn drop(&mut self) {
        self.runs
            .active
            .lock()
            .expect("live runs")
            .remove(&self.run);
        self.commands.close();
        self.runs.changed(self.run);
    }
}

pub(super) struct RetainedRecording {
    pub report: crate::api::RunInspection,
    pub admitted: super::AdmittedNexus,
    verified: VerifiedRecording,
}

#[derive(Clone)]
pub(crate) struct LiveRoutes {
    runtime: TaskRuntime,
    runs: Arc<LiveRuns>,
    root: PathBuf,
}

pub(crate) async fn owned_run(
    runtime: &TaskRuntime,
    owner: &TaskOwner,
    run: TaskId,
) -> Result<TaskSnapshot, ErrorData> {
    let query = runtime.for_owner(owner).of_type(RUN);
    let task = authorized_snapshot(&query, &run.to_string()).await?;
    if task.server != *runtime.server()
        || task.deployment != runtime.deployment()
        || task.request.get("nexus").is_none()
    {
        return Err(ErrorData::resource_not_found(
            "unknown simulation run",
            None,
        ));
    }
    Ok(task)
}

impl LiveRoutes {
    pub(crate) fn new(runtime: TaskRuntime, runs: Arc<LiveRuns>, root: PathBuf) -> Self {
        Self {
            runtime,
            runs,
            root,
        }
    }

    pub(crate) async fn browser_task(
        &self,
        identity: &veoveo_hub_sdk::HubInternalIdentity,
        run: TaskId,
    ) -> Result<TaskSnapshot, ErrorData> {
        if !identity.grants(&SimPermission::RunsRun.name()) {
            return Err(refused("the browser executor is unavailable"));
        }
        let task = owned_run(&self.runtime, &task_owner(identity)?, run).await?;
        if super::browser::placement(&task) != Some(RunExecution::Browser) {
            return Err(refused("the browser executor is unavailable"));
        }
        Ok(task)
    }

    pub(crate) async fn observer_task(
        &self,
        identity: &veoveo_hub_sdk::HubInternalIdentity,
        run: TaskId,
    ) -> Result<TaskSnapshot, ErrorData> {
        if !identity.grants(&SimPermission::RunsRead.name()) {
            return Err(refused("the live observations are unavailable"));
        }
        owned_run(&self.runtime, &task_owner(identity)?, run).await
    }

    pub(crate) async fn task_input_reuse(
        &self,
        identity: &veoveo_hub_sdk::HubInternalIdentity,
        report: &crate::api::RunInspection,
    ) -> Option<crate::api::NexusTaskInputReuse> {
        if report.document["backend"] != "nexus" || !identity.grants(&SimPermission::RunsRun.name())
        {
            return None;
        }
        let run = TaskId::parse(report.document["taskId"].as_str()?).ok()?;
        let inputs = serde_json::from_value(report.document["inputDigests"].clone()).ok()?;
        let task = self.observer_task(identity, run).await.ok()?;
        super::retained_scenario(task, &inputs)?;
        Some(crate::api::NexusTaskInputReuse {
            can_apply_move: identity.grants(&SimPermission::RunsControl.name()),
        })
    }

    pub(super) fn claim_browser(&self, run: TaskId) -> Option<oneshot::Sender<WebSocket>> {
        self.runs.claim_browser(run)
    }

    pub(crate) async fn browser_status(
        &self,
        task: &TaskSnapshot,
        artifacts: &ArtifactClient,
    ) -> serde_json::Value {
        let run = task.task_id;
        let mut compatibility = self.runs.compatibility(run);
        let mut report = None;
        let mut replay = None;
        let mut fork_failure = None;
        let mut failure = task
            .error
            .as_ref()
            .filter(|failure| failure.code == "browser_attachment_timeout")
            .and_then(|failure| failure.details.as_ref()?.get("browserFailure"))
            .and_then(|diagnostic| {
                serde_json::from_value::<super::browser::Failure>(diagnostic.clone()).ok()
            });
        if task.is_terminal()
            && let Some(candidate) = retained_report(task)
            && let Some(mut readable) = readable_report(candidate, run, artifacts).await
        {
            compatibility = serde_json::from_value(
                readable.document["executables"]["nexusContinuation"].clone(),
            )
            .ok();
            failure = serde_json::from_value(readable.document["browserFailure"].clone()).ok();
            fork_failure = retained_fork_failure(task.status, &readable.document);
            readable.recording_geographic =
                super::recording_geography::authorized(&readable, artifacts).await;
            replay = browser_replay(&readable);
            report = Some(readable.report);
        }
        serde_json::json!({"run":run,"execution":"browser","terminal":task.is_terminal(),
            "attachment":self.runs.browser_attachment(run, task.status),
            "retainedReport":report,"compatibilityId":compatibility,
            "poseRecording":replay.map(|(recording, _)| recording),
            "recordingGeographic":replay.is_some_and(|(_, geographic)| geographic),
            "state":task.status,"browserFailure":failure,"forkFailure":fork_failure})
    }

    pub(crate) async fn authorize_run(
        &self,
        run: TaskId,
        context: &RequestContext<RoleServer>,
    ) -> Result<TaskSnapshot, ErrorData> {
        let identity = hub_identity(context)?;
        let owner = task_owner(&identity)?;
        owned_run(&self.runtime, &owner, run).await
    }

    pub(crate) async fn terminal_report_candidate(
        &self,
        task: &TaskSnapshot,
        context: &RequestContext<RoleServer>,
    ) -> Result<(Option<ArtifactId>, bool), ErrorData> {
        self.terminal_candidate(task, context, false).await
    }

    pub(crate) async fn evidence_report_candidate(
        &self,
        task: &TaskSnapshot,
        context: &RequestContext<RoleServer>,
    ) -> Result<(Option<ArtifactId>, bool), ErrorData> {
        self.terminal_candidate(task, context, true).await
    }

    async fn terminal_candidate(
        &self,
        task: &TaskSnapshot,
        context: &RequestContext<RoleServer>,
        required: bool,
    ) -> Result<(Option<ArtifactId>, bool), ErrorData> {
        if !task.is_terminal() {
            return Ok((None, false));
        }
        if let Some(candidate) = retained_report(task) {
            return Ok((Some(candidate), false));
        }
        let parent = self.root.join(task.task_id.to_string());
        if self.runs.active(task.task_id).is_some() {
            return Ok((None, false));
        }
        match task::retry_ready(&parent, task).await {
            Ok(true) => {}
            Err(_) if required => return Err(EvidenceFailure::Indeterminate.rpc()),
            _ => return Ok((None, false)),
        }
        match retention::receipt(&parent).await {
            Ok(receipt) => {
                let can_retry = receipt.is_none()
                    && hub_identity(context)?.grants(&SimPermission::RunsRun.name());
                Ok((receipt, can_retry))
            }
            Err(_) if required => Err(EvidenceFailure::Indeterminate.rpc()),
            Err(_) => Ok((None, false)),
        }
    }

    /// The current retained run binding and recording. All readers share the
    /// ordinary terminal candidate (including retry) and producer checks.
    pub(super) async fn retained_recording(
        &self,
        task: TaskSnapshot,
        expected: Option<ArtifactId>,
        hub: &url::Url,
        http: reqwest::Client,
        context: &RequestContext<RoleServer>,
    ) -> Option<RetainedRecording> {
        let run = task.task_id;
        let (candidate, _) = self.terminal_report_candidate(&task, context).await.ok()?;
        let candidate = candidate?;
        if expected.is_some_and(|expected| expected != candidate) {
            return None;
        }
        let admitted: super::Admitted = serde_json::from_value(task.request).ok()?;
        admitted.nexus.check_interpretation().ok()?;
        let client = context.client().ok()?;
        let artifacts = ArtifactClient::new(client.clone(), http);
        let report = readable_report(candidate, run, &artifacts).await?;
        if !admitted.nexus.matches_report(&report.document).ok()? {
            return None;
        }
        let bytes = crate::runs::read_nexus_recording(&report, &artifacts)
            .await
            .ok()?;
        let continuation: Option<crate::api::Digest> =
            serde_json::from_value(report.document["executables"]["nexusContinuation"].clone())
                .ok()?;
        let (report, verified) = tokio::task::spawn_blocking(move || {
            let verified = verified_recording(run, &report, &bytes)?;
            Some((report, verified))
        })
        .await
        .ok()
        .flatten()?;
        if !admitted.nexus.matches_models(&verified.replay)
            || verified.replay.execution != Some(admitted.nexus.request.execution)
            || verified.replay.continuation_id != continuation
        {
            return None;
        }
        admitted
            .nexus
            .reauthorize_interpretation(hub.clone(), client)
            .await
            .ok()?;
        Some(RetainedRecording {
            report,
            verified,
            admitted: admitted.nexus,
        })
    }

    pub(crate) async fn read_description(
        &self,
        run: TaskId,
        hub: &url::Url,
        http: reqwest::Client,
        context: &RequestContext<RoleServer>,
    ) -> Result<OntologyDescription, ErrorData> {
        let task = self.authorize_run(run, context).await?;
        let evidence = self
            .retained_recording(task, None, hub, http, context)
            .await
            .map(|retained| retained.verified);
        run_description(run, evidence)
    }

    pub(crate) async fn read_status(
        &self,
        run: TaskId,
        http: reqwest::Client,
        context: &RequestContext<RoleServer>,
    ) -> Result<RunStatus, ErrorData> {
        let task = self.authorize_run(run, context).await?;
        let state = match task.status {
            TaskStatus::Queued | TaskStatus::Waiting => RunActivity::Waiting,
            TaskStatus::Running => RunActivity::Running,
            TaskStatus::CancelRequested => RunActivity::Stopping,
            TaskStatus::Succeeded => RunActivity::Completed,
            TaskStatus::Failed => RunActivity::Failed,
            TaskStatus::Cancelled => RunActivity::Cancelled,
        };
        let mut report = None;
        let mut fork_failure = None;
        let mut can_retry_retention = false;
        let mut observations = None;
        let mut current = None;
        let execution = super::browser::placement(&task)
            .ok_or_else(|| refused("invalid execution location"))?;
        let mut background_failure =
            task_background_failure(task.status, execution, task.error.as_ref());
        let mut compatibility_id = self.runs.compatibility(run);
        if task.is_terminal() {
            let (candidate, can_retry) = self.terminal_report_candidate(&task, context).await?;
            can_retry_retention = can_retry;
            if let Some(candidate) = candidate {
                let artifacts = ArtifactClient::new(context.client()?, http);
                if let Some(readable) = readable_report(candidate, run, &artifacts).await {
                    compatibility_id = serde_json::from_value(
                        readable.document["executables"]["nexusContinuation"].clone(),
                    )
                    .ok();
                    fork_failure = retained_fork_failure(task.status, &readable.document);
                    if task.status == TaskStatus::Failed && execution == RunExecution::Background {
                        background_failure = background_failure
                            .or_else(|| BackgroundFailure::from_report(&readable.document));
                    }
                    report = Some(readable.report);
                }
            }
        } else {
            observations = Some(
                LiveResource::Observations(run)
                    .to_uri()
                    .map_err(|_| refused("the observation address could not be encoded"))?,
            );
            current = self.runs.current_native(run);
        }
        let moves = task.status == TaskStatus::Running
            && current.as_ref().is_some_and(|(_, native)| native.moves);
        let can_apply = moves && hub_identity(context)?.grants(&SimPermission::RunsControl.name());
        Ok(RunStatus {
            run,
            state,
            poll_interval_ms: task.poll_interval_ms,
            observations,
            last_tick: current.as_ref().map(|(tick, _)| *tick),
            point: current
                .map(|(_, native)| axionomy_studio_api::PointId::from(native.point).to_string()),
            moves,
            can_apply,
            report,
            geographic: !task.is_terminal() && self.runs.geographic(run),
            execution,
            compatibility_id,
            fork_failure,
            background_failure,
            server_gpu: self.runs.server_gpu(run, execution, task.status),
            can_retry_retention,
        })
    }

    pub(crate) async fn retry_retention(
        &self,
        request: RetryRunRetention,
        http: reqwest::Client,
        context: &RequestContext<RoleServer>,
    ) -> Result<Product<RetainedRunReport>, ErrorData> {
        RoutePolicy::permission(SimPermission::RunsRead)
            .expect("runs read permission")
            .check(context)?;
        let run = request.run;
        let task = self.authorize_run(run, context).await?;
        let parent = self.root.join(run.to_string());
        if self.runs.active(run).is_some()
            || !task::retry_ready(&parent, &task).await.unwrap_or(false)
        {
            return Err(refused("stopped report publication is unavailable"));
        }
        let access = Access {
            task: run,
            labels: task.owner.data_labels,
        };
        let artifacts = ArtifactUpload(ArtifactClient::new(context.client()?, http));
        let id = match retention::receipt(&parent).await {
            Ok(Some(id)) => id,
            Ok(None) => {
                let retained = retention::publish(
                    &parent,
                    &access,
                    &artifacts,
                    || async {
                        let current = self
                            .authorize_run(run, context)
                            .await
                            .map_err(|_| AuthorityUnavailable)?;
                        Ok(Access {
                            task: run,
                            labels: current.owner.data_labels,
                        })
                    },
                    tokio::time::Instant::now() + task::PUBLICATION_WINDOW,
                )
                .await
                .map_err(|error| {
                    tracing::warn!(
                        class = retention::failure_class(&error),
                        "Nexus report publication retry did not finish"
                    );
                    refused("stopped report publication could not finish")
                })?;
                retained.product.report
            }
            Err(_) => return Err(refused("stopped report publication is unavailable")),
        };
        let report = readable_report(id, run, &artifacts.0)
            .await
            .ok_or_else(|| refused("the retained report is unavailable"))?;
        Product::new(
            &ArtifactResource::artifact(report.report),
            RetainedRunReport {
                report: report.report,
                mission_outcome: crate::runs::retained_outcome(&report.document)
                    .unwrap_or("unavailable")
                    .to_owned(),
            },
        )
        .map_err(|_| refused("the retained report address is unavailable"))
    }

    pub(crate) async fn read(
        &self,
        run: TaskId,
        http: reqwest::Client,
        context: &RequestContext<RoleServer>,
    ) -> Result<RunObservations, ErrorData> {
        let task = self.observer_task(&hub_identity(context)?, run).await?;
        Ok(self
            .observations(&task, || {
                Some(ArtifactClient::new(context.client().ok()?, http))
            })
            .await
            .0)
    }

    pub(crate) async fn observations(
        &self,
        task: &TaskSnapshot,
        artifacts: impl FnOnce() -> Option<ArtifactClient>,
    ) -> (RunObservations, Option<ArtifactId>) {
        let run = task.task_id;
        let stopped = task.is_terminal();
        let view = self.runs.observations(run, stopped);
        if !stopped {
            return (view, None);
        }
        let candidate = match retained_report(task) {
            Some(id) => Some(id),
            None => retention::receipt(&self.root.join(run.to_string()))
                .await
                .ok()
                .flatten(),
        };
        let Some(candidate) = candidate else {
            return (view, None);
        };
        let Some(artifacts) = artifacts() else {
            return (view, None);
        };
        let Some(report) = readable_report(candidate, run, &artifacts).await else {
            return (view, None);
        };
        let Ok(bytes) = crate::runs::read_nexus_recording(&report, &artifacts).await else {
            return (view, None);
        };
        tokio::task::spawn_blocking(move || terminal_window(run, &report, &bytes))
            .await
            .ok()
            .flatten()
            .map(|(window, report)| (window, Some(report)))
            .unwrap_or((view, None))
    }

    pub(crate) async fn read_visual(
        &self,
        hub: url::Url,
        request: ReadVehicleVisual,
        context: &RequestContext<RoleServer>,
    ) -> Result<VehicleVisual, ErrorData> {
        use base64::Engine as _;
        let bytes = self
            .visual_bytes(hub, &hub_identity(context)?, context.client()?, &request)
            .await?;
        Ok(VehicleVisual {
            sha256: request.sha256,
            glb_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    pub(crate) async fn visual_bytes(
        &self,
        hub: url::Url,
        identity: &veoveo_hub_sdk::HubInternalIdentity,
        caller: veoveo_hub_sdk::client::HubClient,
        request: &ReadVehicleVisual,
    ) -> Result<Vec<u8>, ErrorData> {
        let task = self.observer_task(identity, request.run).await?;
        let unavailable = || refused("the vehicle visual is unavailable");
        let super::task::Admitted { nexus } =
            serde_json::from_value(task.request).map_err(|_| unavailable())?;
        let source = nexus
            .visual_sources
            .get(request.sha256.as_str())
            .ok_or_else(unavailable)?;
        let reader = super::fetch::Reader::new(hub, caller).map_err(|_| unavailable())?;
        source
            .read(&reader, &request.sha256)
            .await
            .map_err(|_| unavailable())
    }

    pub(crate) async fn reroute(
        &self,
        request: RerouteVehicle,
        context: &RequestContext<RoleServer>,
    ) -> Result<AppliedReroute, ErrorData> {
        let run = request.run;
        let task = self.authorize_run(run, context).await?;
        if task.is_terminal() || task.status == TaskStatus::CancelRequested {
            return Err(refused("the simulation run has stopped or is stopping"));
        }
        if !request.destination_xz_m.into_iter().all(super::in_arena) {
            return Err(refused("the destination is outside the simulation arena"));
        }
        self.runs.enqueue(request).await
    }

    pub(crate) async fn inspect_moves(
        &self,
        request: InspectMoves,
        context: &RequestContext<RoleServer>,
    ) -> Result<MoveList, ErrorData> {
        let task = self.authorize_run(request.run, context).await?;
        if task.is_terminal() || task.status == TaskStatus::CancelRequested {
            return Err(refused("the simulation run has stopped or is stopping"));
        }
        self.runs.inspect_moves(request).await
    }

    pub(crate) async fn inspect_fork_moves(
        &self,
        hub: url::Url,
        request: InspectForkMoves,
        context: &RequestContext<RoleServer>,
    ) -> Result<MoveList, ErrorData> {
        super::inspect_fork_moves(hub, context.client()?, request, |run| async move {
            self.authorize_run(run, context).await.ok()
        })
        .await
        .map_err(|error| ErrorData::invalid_params(error.to_string(), None))
    }

    pub(crate) async fn active_children(
        &self,
        request: family::Request,
        http: reqwest::Client,
        context: &RequestContext<RoleServer>,
    ) -> Result<family::Listing, ErrorData> {
        let owner = task_owner(&hub_identity(context)?)?;
        let caller = context.client()?;
        let artifacts = veoveo_mcp_artifact::client::ArtifactClient::new(caller, http);
        let report = crate::runs::inspect_report(request.parent_report, &artifacts)
            .await
            .map_err(|_| refused("the selected parent report could not be read"))?;
        if report.document["backend"] != "nexus" {
            return Err(refused("the selected parent has no Nexus task family"));
        }
        family::active(
            &self.runtime,
            &owner,
            &self.runs,
            crate::relationships::ParentRun {
                artifact: report.report,
                sha256: report.sha256,
            },
            request.cursor.as_deref(),
        )
        .await
    }

    pub(crate) async fn apply_move(
        &self,
        request: ApplyMove,
        context: &RequestContext<RoleServer>,
    ) -> Result<AppliedMove, ErrorData> {
        let task = self.authorize_run(request.run, context).await?;
        if task.is_terminal() || task.status == TaskStatus::CancelRequested {
            return Err(refused("the simulation run has stopped or is stopping"));
        }
        if request.program.is_empty() || request.program.len() > 4096 {
            return Err(refused(
                "the native candidate program is outside its bounds",
            ));
        }
        self.runs.apply_move(request).await
    }
}

struct VerifiedRecording {
    artifact: ArtifactId,
    report: ArtifactId,
    replay: crate::api::replay::Replay,
}

fn verified_recording(
    run: TaskId,
    report: &crate::api::RunInspection,
    bytes: &[u8],
) -> Option<VerifiedRecording> {
    let artifact = report.pose_recording?;
    let replay = crate::runs::parse_nexus_recording(report, bytes).ok()?;
    (replay.invocation == run && artifact != report.report).then_some(VerifiedRecording {
        artifact,
        report: report.report,
        replay,
    })
}

pub(super) const SIMULATION_RUN_TYPE: &str = "https://veoveo.ai/vocab/SimulationRun";
const POSE_RECORDING_TYPE: &str = "https://veoveo.ai/vocab/PoseRecording";
const WAS_GENERATED_BY: &str = "http://www.w3.org/ns/prov#wasGeneratedBy";

fn ontology_iri(value: &str) -> VocabularyIri {
    VocabularyIri::new(value).expect("static ontology vocabulary")
}

pub(crate) fn run_description_shape() -> OntologyShape {
    ontology_shape(
        ontology_iri(SIMULATION_RUN_TYPE),
        vec![ShapeProperty::new(
            ShapePath::inverse(ontology_iri(WAS_GENERATED_BY)),
            ontology_iri(POSE_RECORDING_TYPE),
        )],
    )
    .expect("simulation run description shape")
}

fn run_description(
    run: TaskId,
    evidence: Option<VerifiedRecording>,
) -> Result<OntologyDescription, ErrorData> {
    let invalid_address =
        |_| ErrorData::internal_error("run description address unavailable", None);
    let mut description = OntologyDescription {
        id: StatusResource::Run(run).to_uri().map_err(invalid_address)?,
        types: vec![
            ontology_iri("http://www.w3.org/ns/prov#Activity"),
            ontology_iri(SIMULATION_RUN_TYPE),
        ],
        direct: Default::default(),
        reverse: Default::default(),
    };
    if let Some(evidence) = evidence {
        let native_artifact = |id| {
            ArtifactResource::Artifact(id).to_uri().map_err(|_| {
                ErrorData::internal_error("recording description address unavailable", None)
            })
        };
        description.reverse.insert(
            ontology_iri(WAS_GENERATED_BY),
            vec![RelatedNode {
                id: native_artifact(evidence.artifact)?,
                types: vec![
                    ontology_iri("http://www.w3.org/ns/prov#Entity"),
                    ontology_iri("https://schema.org/Dataset"),
                    ontology_iri(POSE_RECORDING_TYPE),
                ],
                referenced_by: vec![NodeReference {
                    id: native_artifact(evidence.report)?,
                }],
            }],
        );
    }
    Ok(description)
}

fn terminal_window(
    run: TaskId,
    report: &crate::api::RunInspection,
    bytes: &[u8],
) -> Option<(RunObservations, ArtifactId)> {
    let replay = crate::runs::parse_nexus_recording(report, bytes).ok()?;
    if replay.invocation != run {
        return None;
    }
    let last = replay.last_tick();
    let first = last.saturating_sub(LIVE_WINDOW_FRAMES as u32 - 1);
    let frames = (first..=last)
        .map(|tick| replay.frame(tick).clone())
        .collect();
    let vehicles = replay
        .vehicles
        .iter()
        .map(|vehicle| ObservedVehicle {
            entity: vehicle.entity.clone(),
            half_extents_m: vehicle.half_extents_m,
            start_xz_m: vehicle.start_xz_m,
            destination_xz_m: replay.destination(vehicle, last),
            observed_tick: replay
                .observations
                .iter()
                .find(|delivery| delivery.entity == vehicle.entity)
                .map(|delivery| delivery.tick),
            parts: vehicle.parts.clone(),
            observation_link: vehicle.observation_link.clone(),
        })
        .collect();
    let routes = replay
        .vehicles
        .iter()
        .map(|vehicle| ObservedRoute {
            entity: vehicle.entity.clone(),
            effective_tick: 0,
            destination_xz_m: vehicle.destination_xz_m,
        })
        .chain(replay.reroutes.iter().map(|change| ObservedRoute {
            entity: change.entity.clone(),
            effective_tick: change.effective_tick,
            destination_xz_m: change.destination_xz_m,
        }))
        .collect();
    let window = RunObservations {
        run,
        frame: NEXUS_FRAME.to_owned(),
        state: ObservationState::Stopped,
        ticks_per_second: replay.ticks_per_second,
        meaning: Some(replay.meaning().clone()),
        geographic_anchor: replay.geographic_anchor,
        ground: replay.ground,
        vehicles,
        first_tick: Some(first),
        last_tick: Some(last),
        frames,
        routes,
    };
    Some((window, report.report))
}

async fn readable_report(
    candidate: ArtifactId,
    run: TaskId,
    artifacts: &ArtifactClient,
) -> Option<crate::api::RunInspection> {
    let report = crate::runs::inspect_report(candidate, artifacts)
        .await
        .ok()?;
    (report.document["backend"] == "nexus" && report.document["taskId"] == run.to_string())
        .then_some(report)
}

fn browser_replay(report: &crate::api::RunInspection) -> Option<(ArtifactId, bool)> {
    Some((report.pose_recording?, report.recording_geographic))
}

fn retained_fork_failure(status: TaskStatus, document: &serde_json::Value) -> Option<ForkFailure> {
    if status != TaskStatus::Failed {
        return None;
    }
    ForkFailure::from_report(document)
}

fn task_background_failure(
    status: TaskStatus,
    execution: RunExecution,
    failure: Option<&TaskFailure>,
) -> Option<BackgroundFailure> {
    let failure = failure?;
    if status != TaskStatus::Failed
        || execution != RunExecution::Background
        || !matches!(
            failure.code.as_str(),
            "mission_failed" | task::RETENTION_PENDING
        )
    {
        return None;
    }
    serde_json::from_value(failure.details.as_ref()?.get("backgroundFailure")?.clone()).ok()
}

fn retained_report(task: &TaskSnapshot) -> Option<ArtifactId> {
    let uri = task
        .result_uri
        .as_ref()
        .map(veoveo_types::ResourceUri::as_str)
        .or_else(|| {
            let failure = task
                .error
                .as_ref()
                .filter(|failure| failure.code == "mission_failed")?;
            failure.details.as_ref()?.get("report")?.as_str()
        })?;
    match ArtifactResource::parse(uri).ok()? {
        ArtifactResource::Artifact(id) => Some(id),
        _ => None,
    }
}

fn refused(reason: impl Into<std::borrow::Cow<'static, str>>) -> ErrorData {
    ErrorData::invalid_request(reason, None)
}

impl ResourceSubscriptions for LiveRoutes {
    type Address = LiveResource;

    async fn authorize(
        &self,
        addresses: Vec<LiveResource>,
        context: &RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        RoutePolicy::permission(SimPermission::RunsRead)
            .expect("runs read permission")
            .check(context)?;
        for LiveResource::Observations(run) in addresses {
            self.authorize_run(run, context).await?;
        }
        Ok(())
    }

    fn hub(&self) -> &SubscriptionHub {
        &self.runs.updates
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_description_links_only_the_verified_recording_fixture() {
        use serde_json::json;
        let run = TaskId::parse("019a5b30-0000-7000-8000-000000000001").unwrap();
        let recording = ArtifactId::parse("019a5b30-0000-7000-8000-000000000002").unwrap();
        let report_id = ArtifactId::parse("019a5b30-0000-7000-8000-000000000003").unwrap();
        let bytes = serde_json::to_vec(&json!({
            "format":crate::api::replay::RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()},
            "frame":NEXUS_FRAME,"invocation":run,"ticksPerSecond":60,
            "vehicles":[{"entity":"cart","halfExtentsM":[0.4,0.3,0.2],
                "startXzM":[0.0,0.0],"destinationXzM":[5.0,0.0]}],
            "frames":[{"tick":0,"poses":[{"entity":"cart",
                "translationM":[0.0,0.3,0.0],"rotationXyzw":[0.0,0.0,0.0,1.0],
                "velocityMps":[0.0,0.0,0.0]}]}],
            "observations":[],"reroutes":[]
        }))
        .unwrap();
        let mut report = crate::api::RunInspection {
            report: report_id,
            name: "synthetic fixture".into(),
            created_at: String::new(),
            sha256: crate::admission::digest(b"synthetic report"),
            document: json!({"backend":"nexus","taskId":run,
                "inputDigests":{"ground":null,"world":crate::api::ObservationMeaning::fixture()},"physical":{"mission":{"lastTick":0}},
                "outputs":{"recording":{"artifact":recording,"size":bytes.len(),
                    "sha256":crate::admission::digest(&bytes)}}}),
            replay_arguments: None,
            pose_recording: Some(recording),
            recording_geographic: false,
            task_input_reuse: None,
            review_uri: None,
        };
        let shape = run_description_shape();
        let empty = run_description(run, None).unwrap();
        assert!(shape.check_description(&empty).is_ok());
        assert_eq!(
            json!(empty),
            json!({
                "@id":format!("sim://runs/{run}"),
                "@type":["http://www.w3.org/ns/prov#Activity","https://veoveo.ai/vocab/SimulationRun"]
            })
        );
        let evidence = verified_recording(run, &report, &bytes).expect("matching synthetic replay");
        let full = run_description(run, Some(evidence)).unwrap();
        shape.check_description(&full).unwrap();
        assert_eq!(
            json!(full),
            json!({
                "@id":format!("sim://runs/{run}"),
                "@type":["http://www.w3.org/ns/prov#Activity","https://veoveo.ai/vocab/SimulationRun"],
                "@reverse":{"http://www.w3.org/ns/prov#wasGeneratedBy":[{
                    "@id":format!("artifact://artifacts/{recording}"),
                    "@type":["http://www.w3.org/ns/prov#Entity","https://schema.org/Dataset","https://veoveo.ai/vocab/PoseRecording"],
                    "http://purl.org/dc/terms/isReferencedBy":[{"@id":format!("artifact://artifacts/{report_id}")}]
                }]}
            })
        );
        let mut wrong_subject = empty.clone();
        wrong_subject
            .types
            .retain(|class| class.as_str() != SIMULATION_RUN_TYPE);
        assert!(shape.check_description(&wrong_subject).is_err());
        let mut wrong_recording = full.clone();
        wrong_recording
            .reverse
            .get_mut(&ontology_iri(WAS_GENERATED_BY))
            .unwrap()[0]
            .types
            .retain(|class| class.as_str() != POSE_RECORDING_TYPE);
        assert!(shape.check_description(&wrong_recording).is_err());
        println!("{}", serde_json::to_string(&full).unwrap());
        assert_eq!(
            run_description(run, verified_recording(run, &report, b"malformed")).unwrap(),
            empty
        );
        assert!(verified_recording(TaskId::new(), &report, &bytes).is_none());
        report.document["physical"]["mission"]["lastTick"] = json!(1);
        assert!(verified_recording(run, &report, &bytes).is_none());
        report.document["physical"]["mission"]["lastTick"] = json!(0);
        report.document["inputDigests"]["ground"] =
            json!(crate::admission::digest(b"other ground"));
        assert!(verified_recording(run, &report, &bytes).is_none());
        report.document["inputDigests"]["ground"] = json!(null);
        // The existing authorized report reader drops the recording when its
        // independent grant is absent or revoked.
        report.pose_recording = None;
        assert_eq!(
            run_description(run, verified_recording(run, &report, &bytes)).unwrap(),
            empty
        );
    }

    #[test]
    fn terminal_browser_replay_uses_only_the_admitted_recording() {
        let recording = ArtifactId::new();
        let mut report = crate::api::RunInspection {
            report: ArtifactId::new(),
            name: "fixture".into(),
            created_at: String::new(),
            sha256: crate::admission::digest(b"retained report"),
            document: serde_json::json!({"outputs":{"recording":{"artifact":recording}}}),
            replay_arguments: None,
            pose_recording: None,
            recording_geographic: true,
            task_input_reuse: None,
            review_uri: None,
        };
        assert_eq!(browser_replay(&report), None);
        report.pose_recording = Some(recording);
        report.recording_geographic = false;
        assert_eq!(browser_replay(&report), Some((recording, false)));
        report.recording_geographic = true;
        assert_eq!(browser_replay(&report), Some((recording, true)));
    }

    #[test]
    fn background_queue_and_terminal_failure_have_distinct_status_boundaries() {
        let running = TaskStatus::Running;
        let failed = TaskStatus::Failed;
        let background = RunExecution::Background;
        let browser = RunExecution::Browser;
        let runs = Arc::new(LiveRuns::default());
        let run = TaskId::new();
        let lease = runs.start(run).unwrap();
        assert_eq!(runs.server_gpu(run, background, running), None);
        lease.set_waiting_for_gpu(true);
        assert_eq!(
            runs.server_gpu(run, background, running),
            Some(ServerGpuState::Busy)
        );
        assert_eq!(runs.server_gpu(run, browser, running), None);
        assert_eq!(runs.server_gpu(run, background, failed), None);
        drop(lease);
        assert_eq!(runs.server_gpu(run, background, running), None);

        let mut task_failure = TaskFailure::new(task::RETENTION_PENDING, "stopped");
        task_failure.details = Some(serde_json::json!({"backgroundFailure":"deviceUnavailable"}));
        assert_eq!(
            task_background_failure(failed, background, Some(&task_failure)),
            Some(BackgroundFailure::DeviceUnavailable)
        );
        assert_eq!(
            task_background_failure(running, background, Some(&task_failure)),
            None
        );
        assert_eq!(
            task_background_failure(failed, browser, Some(&task_failure)),
            None
        );
        task_failure.code = "task_error".to_owned();
        assert_eq!(
            task_background_failure(failed, background, Some(&task_failure)),
            None
        );
        task_failure.code = "mission_failed".to_owned();
        task_failure.details = Some(serde_json::json!({"backgroundFailure":"driver error"}));
        assert_eq!(
            task_background_failure(failed, background, Some(&task_failure)),
            None
        );
    }

    #[test]
    fn only_a_report_without_physical_evidence_can_describe_unavailable_background_gpu() {
        let mut report = serde_json::json!({"backend":"nexus","execution":"background","physical":null,
            "backgroundFailure":"deviceUnavailable","outputs":{}});
        assert_eq!(
            BackgroundFailure::from_report(&report),
            Some(BackgroundFailure::DeviceUnavailable)
        );
        assert_eq!(crate::runs::retained_outcome(&report), Some("failed"));
        report["outputs"]["recording"] = serde_json::json!({"artifact":"unexpected"});
        assert_eq!(BackgroundFailure::from_report(&report), None);
        report["outputs"] = serde_json::json!({});
        report["execution"] = serde_json::json!("browser");
        assert_eq!(BackgroundFailure::from_report(&report), None);
    }

    #[test]
    fn fork_status_exposes_only_the_closed_refusal_from_a_failed_report() {
        let mut report = serde_json::json!({
            "backend":"nexus","forkFailure":"incompatibleContinuation","physical":null
        });
        assert_eq!(
            retained_fork_failure(TaskStatus::Failed, &report),
            Some(ForkFailure::IncompatibleContinuation)
        );
        assert_eq!(retained_fork_failure(TaskStatus::Running, &report), None);
        report["physical"] = serde_json::json!({"mission":{"status":"completed"}});
        assert_eq!(retained_fork_failure(TaskStatus::Failed, &report), None);
        report["physical"] = serde_json::Value::Null;
        report["forkFailure"] = serde_json::json!("unrecognized");
        assert_eq!(retained_fork_failure(TaskStatus::Failed, &report), None);
    }

    #[test]
    fn only_the_named_browser_run_offers_one_attachment() {
        let runs = Arc::new(LiveRuns::default());
        let native = TaskId::new();
        let browser = TaskId::new();
        let _native_lease = runs.start(native).unwrap();
        assert_eq!(runs.browser_attachment(native, TaskStatus::Running), None);
        assert_eq!(runs.browser_attachment(browser, TaskStatus::Running), None);
        let lease = runs.start_at(browser, RunExecution::Browser).unwrap();
        assert!(runs.claim_browser(native).is_none());
        assert!(runs.claim_browser(TaskId::new()).is_none());
        assert_eq!(
            runs.browser_attachment(browser, TaskStatus::Running),
            Some(BrowserAttachment::Waiting)
        );
        let claim = runs.claim_browser(browser).unwrap();
        assert_eq!(
            runs.browser_attachment(browser, TaskStatus::Running),
            Some(BrowserAttachment::Claimed)
        );
        assert_eq!(
            runs.browser_attachment(browser, TaskStatus::Succeeded),
            None
        );
        assert!(runs.claim_browser(browser).is_none());
        drop(lease);
        assert_eq!(runs.browser_attachment(browser, TaskStatus::Running), None);
        assert!(claim.is_closed());
    }

    #[test]
    fn an_expired_browser_receiver_cannot_claim_or_mark_the_slot_claimed() {
        let runs = Arc::new(LiveRuns::default());
        let browser = TaskId::new();
        let mut lease = runs.start_at(browser, RunExecution::Browser).unwrap();
        drop(lease.browser.take().unwrap());
        assert_eq!(runs.browser_attachment(browser, TaskStatus::Running), None);
        assert!(runs.claim_browser(browser).is_none());
        assert_eq!(runs.browser_attachment(browser, TaskStatus::Running), None);
    }

    #[test]
    fn observing_either_location_leaves_the_waiting_executor_unclaimed() {
        let runs = Arc::new(LiveRuns::default());
        let background = TaskId::new();
        let browser = TaskId::new();
        let lease = runs.start(background).unwrap();
        let _browser = runs.start_at(browser, RunExecution::Browser).unwrap();
        lease.publish(
            None,
            Vec::new(),
            ObservationFrame {
                tick: 12,
                poses: Vec::new(),
                part_poses: Vec::new(),
            },
            &[],
            None,
        );
        let active = runs.observations(background, false);
        assert_eq!(active.run, background);
        assert_eq!(active.last_tick, Some(12));
        let waiting = runs.observations(browser, false);
        assert_eq!(waiting.run, browser);
        assert_eq!(waiting.state, ObservationState::Waiting);
        assert!(waiting.frames.is_empty());
        assert_eq!(
            runs.browser_attachment(browser, TaskStatus::Running),
            Some(BrowserAttachment::Waiting)
        );
        let stopped = runs.observations(background, true);
        assert_eq!(stopped.state, ObservationState::Stopped);
        assert!(stopped.frames.is_empty());
        assert!(runs.claim_browser(browser).is_some());
    }

    #[test]
    fn only_an_active_measured_window_with_a_valid_anchor_is_geographic() {
        let runs = Arc::new(LiveRuns::default());
        let run = TaskId::new();
        let lease = runs.start(run).unwrap();
        assert!(!runs.geographic(run));
        let publish = |tick, anchor| {
            lease.publish(
                anchor,
                Vec::new(),
                ObservationFrame {
                    tick,
                    poses: Vec::new(),
                    part_poses: Vec::new(),
                },
                &[],
                None,
            );
        };
        publish(0, None);
        assert!(!runs.geographic(run));
        let anchor = GeographicAnchor {
            latitude: 12.0,
            longitude: -42.0,
            ellipsoid_height_m: 25.0,
        };
        publish(
            1,
            Some(GeographicAnchor {
                latitude: 91.0,
                ..anchor.clone()
            }),
        );
        assert!(!runs.geographic(run));
        publish(2, Some(anchor));
        assert!(runs.geographic(run));
        drop(lease);
        assert!(!runs.geographic(run));
    }

    #[tokio::test]
    async fn duplicate_start_preserves_the_original_run_and_end_resolves_queued_callers() {
        let runs = Arc::new(LiveRuns::default());
        let run = TaskId::new();
        let lease = runs.start(run).unwrap();
        assert!(runs.start(run).is_err());
        lease.publish(
            None,
            Vec::new(),
            ObservationFrame {
                tick: 0,
                poses: Vec::new(),
                part_poses: Vec::new(),
            },
            &[],
            None,
        );
        assert_eq!(runs.window_ticks(run), Some((0, 0)));
        let submission = runs.enqueue(RerouteVehicle {
            run,
            command_id: uuid::Uuid::new_v4(),
            entity: "rover".to_owned(),
            destination_xz_m: [1.0, 2.0],
        });
        let mut submission = std::pin::pin!(submission);
        assert!(
            poll_fn(|cx| std::task::Poll::Ready(submission.as_mut().poll(cx).is_pending())).await
        );
        assert_eq!(lease.commands.len(), 1);
        drop(lease);
        let error = submission.await.unwrap_err();
        assert!(
            error
                .message
                .contains("stopped before the solver confirmed")
        );
        assert_eq!(runs.window_ticks(run), None);
    }

    #[test]
    fn a_task_observes_only_its_own_published_native_point_and_tick() {
        let runs = Arc::new(LiveRuns::default());
        let first = TaskId::new();
        let first_lease = runs.start(first).unwrap();
        let second = TaskId::new();
        let _second_lease = runs.start(second).unwrap();
        let store = axionomy_store::Store::memory().unwrap();
        let point = Point {
            run: store.mint_run(),
            step: 2,
        };
        first_lease.publish(
            None,
            Vec::new(),
            ObservationFrame {
                tick: 42,
                poses: Vec::new(),
                part_poses: Vec::new(),
            },
            &[],
            Some(NativeObservation {
                point,
                moves: true,
                meaning: crate::api::ObservationMeaning::fixture(),
            }),
        );
        let (tick, measured) = runs.current_native(first).unwrap();
        assert_eq!((tick, measured.point), (42, point));
        assert!(measured.moves);
        assert!(runs.current_native(second).is_none());
        drop(first_lease);
        assert!(runs.current_native(first).is_none());
    }

    #[test]
    fn live_window_names_the_earliest_and_latest_held_tick_after_eviction() {
        let runs = Arc::new(LiveRuns::default());
        let run = TaskId::new();
        let lease = runs.start(run).unwrap();
        for tick in 0..200 {
            lease.publish(
                None,
                Vec::new(),
                ObservationFrame {
                    tick,
                    poses: Vec::new(),
                    part_poses: Vec::new(),
                },
                &[],
                None,
            );
        }
        assert_eq!(runs.window_ticks(run), Some((80, 199)));
    }

    #[test]
    fn terminal_window_keeps_bound_measured_frames_delivery_and_fork_routes() {
        use serde_json::json;

        let run = TaskId::new();
        let parent = TaskId::new();
        let member = ArtifactId::new();
        let last = 417_u32;
        let ground = crate::api::ground::test_grid();
        let ground_digest = super::super::ground_digest(&ground).unwrap();
        let frames = (0..=last)
            .map(|tick| {
                let x = f64::from(tick) / 60.;
                let poses = [("west", 1.), ("east", -1.)].map(|(entity, z)| {
                    json!({
                        "entity":entity,"translationM":[x,0.3,z],
                        "rotationXyzw":[0.0,0.0,0.0,1.0],"velocityMps":[0.0,0.0,0.0]
                    })
                });
                json!({
                    "tick":tick, "poses":poses,
                    "partPoses":[{"translationM":[x,0.2,1.0],
                        "rotationXyzw":[0.0,0.0,0.0,1.0]}]
                })
            })
            .collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&json!({
            "format": crate::api::replay::RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()},
            "frame": NEXUS_FRAME,
            "invocation": run, "ticksPerSecond": TICKS_PER_SECOND,
            "ground":ground,
            "geographicAnchor": {"latitude":59.0, "longitude":18.0, "ellipsoidHeightM":30.0},
            "vehicles": [
                {"entity":"west","halfExtentsM":[0.4,0.3,0.2],"startXzM":[0.0,1.0],
                    "destinationXzM":[4.0,1.0],"observationLink":"front-wheel","parts":[{
                        "link":"front-wheel",
                        "geometry":{"cylinder":{"radiusM":0.2,"halfLengthM":0.1}},
                        "colliderPose":{"translationM":[0.0,0.0,0.0],"rotationXyzw":[0.0,0.0,0.0,1.0]}
                    }]},
                {"entity":"east","halfExtentsM":[0.4,0.3,0.2],"startXzM":[0.0,-1.0],
                    "destinationXzM":[4.0,-1.0]}
            ],
            "frames": frames,
            "observations":[{"tick":last,"entity":"west","event":"observation/west"}],
            "routeAncestors":[{"run":parent,"throughTick":325}],
            "reroutes":[
                {"origin":"caller","run":parent,"commandId":uuid::Uuid::new_v4(),"entity":"west",
                    "destinationXzM":[5.0,1.0],"effectiveTick":313,"sourcePoint":"run-00000000000000000000000000000001:0","requestedTick":312},
                {"origin":"caller","run":run,"commandId":uuid::Uuid::new_v4(),"entity":"west",
                    "destinationXzM":[6.0,1.0],"effectiveTick":361,"sourcePoint":"run-00000000000000000000000000000001:0","requestedTick":360}
            ]
        }))
        .unwrap();
        let mut report = crate::api::RunInspection {
            report: ArtifactId::new(),
            name: "fixture".into(),
            created_at: String::new(),
            sha256: crate::admission::digest(b"report"),
            document: json!({"backend":"nexus","taskId":run,
                "inputDigests":{"ground":ground_digest,"world":crate::api::ObservationMeaning::fixture()},
                "physical":{"mission":{"lastTick":last}},
                "outputs":{"recording":{"artifact":member}}}),
            replay_arguments: None,
            pose_recording: Some(member),
            recording_geographic: false,
            task_input_reuse: None,
            review_uri: None,
        };
        let (final_window, admitted_report) = terminal_window(run, &report, &bytes).unwrap();
        assert_eq!(admitted_report, report.report);
        assert_eq!(final_window.ground, Some(ground));
        assert_eq!(final_window.state, ObservationState::Stopped);
        assert!(final_window.valid_window(run));
        assert_eq!(
            (final_window.first_tick, final_window.last_tick),
            (Some(298), Some(last))
        );
        assert_eq!(final_window.frames.len(), LIVE_WINDOW_FRAMES);
        assert_eq!(final_window.frames.last().unwrap().part_poses.len(), 1);
        assert_eq!(
            final_window
                .geographic_anchor
                .as_ref()
                .unwrap()
                .ellipsoid_height_m,
            30.
        );
        let west = &final_window.vehicles[0];
        assert_eq!(west.entity, "west");
        assert_eq!(west.observed_tick, Some(last));
        assert_eq!(final_window.vehicles[1].entity, "east");
        assert_eq!(final_window.vehicles[1].observed_tick, None);
        assert_eq!(final_window.destination(west, 312), Some([4., 1.]));
        assert_eq!(final_window.destination(west, 313), Some([5., 1.]));
        assert_eq!(final_window.destination(west, 361), Some([6., 1.]));
        assert_eq!(final_window.destination(west, last), Some([6., 1.]));

        assert!(terminal_window(parent, &report, &bytes).is_none());
        report.document["inputDigests"]["ground"] =
            json!(crate::admission::digest(b"other ground"));
        assert!(terminal_window(run, &report, &bytes).is_none());
        report.document["inputDigests"]["ground"] = json!(ground_digest);
        report.document["physical"]["mission"]["lastTick"] = json!(416);
        assert!(terminal_window(run, &report, &bytes).is_none());
        report.document["physical"]["mission"]["lastTick"] = json!(last);
        report.pose_recording = None;
        assert!(terminal_window(run, &report, &bytes).is_none());
    }
}
