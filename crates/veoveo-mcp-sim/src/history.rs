//! Read-only native Axionomy projections from one independently authorized retained snapshot.
use crate::api::{Digest, GitRevision, InspectRunRequest, InspectTimelineRequest, RunTimeline};
use axionomy_engine::Engine;
use axionomy_store::{Point, Store};
use rmcp::{ErrorData, RoleServer, model::ErrorCode, service::RequestContext};
use serde_json::Value;
use std::sync::{Arc, LazyLock};
use tokio::{io::AsyncReadExt as _, sync::Semaphore};
use veoveo_hub_sdk::{
    calls::TokenErrorCode,
    client::CallError,
    hosting::{ClientContext, ToolError},
};
use veoveo_mcp_artifact::{
    client::{ArtifactClient, ArtifactClientError},
    contract::{ArtifactId, ArtifactRecord, ArtifactState},
};

pub(crate) mod nexus;

const SNAPSHOT_LIMIT: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_STEPS: u64 = 128;
const RESPONSE_LIMIT: usize = 2 * 1024 * 1024;
static INSPECTIONS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

fn refused(message: &'static str) -> ToolError {
    ToolError::Rejected(message.into())
}

/// Classification for required native evidence. The owner must not report
/// a failed attempt to establish a proof as definitive absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum EvidenceFailure {
    #[error("native retained evidence is unavailable")]
    Unavailable,
    #[error("native retained evidence could not be established")]
    Indeterminate,
}
impl EvidenceFailure {
    fn refusal(code: ErrorCode) -> bool {
        matches!(
            code,
            ErrorCode::INVALID_REQUEST | ErrorCode::INVALID_PARAMS | ErrorCode::RESOURCE_NOT_FOUND
        )
    }

    pub(crate) fn call(error: &CallError) -> Self {
        match error {
            CallError::Rejected { code, .. } if Self::refusal(ErrorCode(*code)) => {
                Self::Unavailable
            }
            CallError::Refused {
                error:
                    TokenErrorCode::InvalidGrant
                    | TokenErrorCode::UnauthorizedClient
                    | TokenErrorCode::InvalidScope,
                ..
            } => Self::Unavailable,
            _ => Self::Indeterminate,
        }
    }

    pub(crate) fn artifact(error: &ArtifactClientError) -> Self {
        match error {
            ArtifactClientError::Call(error) => Self::call(error),
            // A failed signed transfer does not establish a caller denial.
            _ => Self::Indeterminate,
        }
    }

    pub(crate) fn member_size(record: &ArtifactRecord, requested: ArtifactId) -> Result<u64, Self> {
        if record.artifact_id != requested {
            return Err(Self::Indeterminate);
        }
        if record.state != ArtifactState::Available {
            return Err(Self::Unavailable);
        }
        record
            .size
            .as_ref()
            .map(|size| size.bytes())
            .ok_or(Self::Indeterminate)
    }

    pub(crate) fn protocol(error: &ErrorData) -> Self {
        if Self::refusal(error.code) {
            Self::Unavailable
        } else {
            Self::Indeterminate
        }
    }

    pub(crate) fn tool_error(error: &ToolError) -> Self {
        match error {
            ToolError::Protocol(error) => Self::protocol(error),
            ToolError::Rejected(_) => Self::Unavailable,
        }
    }

    pub(crate) fn checked(error: &anyhow::Error) -> Self {
        // Exact binding checks already use anyhow. Owner/read interruptions
        // carry the explicit class through those existing context chains.
        if let Some(class) = error.downcast_ref::<Self>() {
            return *class;
        }
        // A verified snapshot may name an absent ref or point, while an
        // unreadable store or malformed native declaration is indeterminate.
        use axionomy_store::StoreError;
        let store = error.downcast_ref::<StoreError>().or_else(|| match error
            .downcast_ref::<axionomy_engine::EngineError>(
        ) {
            Some(axionomy_engine::EngineError::Store(error)) => Some(error),
            _ => None,
        });
        if matches!(
            store,
            Some(
                StoreError::Storage(_)
                    | StoreError::Malformed(_)
                    | StoreError::MissingNode(_)
                    | StoreError::MalformedNode(_)
                    | StoreError::Closed
            )
        ) || error.downcast_ref::<serde_json::Error>().is_some()
        {
            return Self::Indeterminate;
        }
        Self::Unavailable
    }

    pub(crate) fn rpc(self) -> ErrorData {
        match self {
            Self::Unavailable => ErrorData::resource_not_found(self.to_string(), None),
            Self::Indeterminate => ErrorData::internal_error(self.to_string(), None),
        }
    }

    pub(crate) fn tool(self, message: &'static str) -> ToolError {
        match self {
            Self::Unavailable => ToolError::Rejected(message.into()),
            Self::Indeterminate => ToolError::Protocol(ErrorData::internal_error(message, None)),
        }
    }
}

/// Keep ordinary inspectors' existing safe rejection wording. Required
/// evidence instead retains the protocol class through the native chain.
pub(crate) fn inspection_rejection(error: ToolError) -> ToolError {
    match error {
        ToolError::Protocol(error) if error.code == ErrorCode::INTERNAL_ERROR => {
            ToolError::Rejected(error.message.into_owned())
        }
        other => other,
    }
}

pub(crate) async fn inspect(
    request: InspectTimelineRequest,
    context: RequestContext<RoleServer>,
    hub: &url::Url,
    live: Option<&crate::nexus::live::LiveRoutes>,
) -> Result<RunTimeline, ToolError> {
    let artifacts = ArtifactClient::new(context.client()?, reqwest::Client::new());
    if request.include_event_origins {
        let live = live.ok_or_else(|| refused("native event origins are unavailable"))?;
        let history = nexus::origins::inspect(request, &context, &artifacts, live, hub).await?;
        return Ok(with_timeline_uri(history, hub, None));
    }
    let mut report = crate::runs::inspect(
        InspectRunRequest {
            report: request.report,
        },
        context,
    )
    .await?;
    let trial = trial_index(&report.document, request.trial.as_deref())?;
    bind_trial(&mut report.document, trial)?;
    let history = inspect_report(report, request.point, &artifacts).await?;
    Ok(with_timeline_uri(history, hub, trial))
}

fn with_timeline_uri(
    mut history: RunTimeline,
    hub: &url::Url,
    trial: Option<usize>,
) -> RunTimeline {
    history.timeline_uri = timeline_uri(hub, history.report, trial, &history.point);
    if history.timeline_uri.is_some()
        && !serde_json::to_vec(&history).is_ok_and(|bytes| bytes.len() <= RESPONSE_LIMIT)
    {
        history.timeline_uri = None;
    }
    history
}

fn timeline_uri(
    hub: &url::Url,
    report: ArtifactId,
    trial: Option<usize>,
    point: &str,
) -> Option<String> {
    if !matches!(hub.scheme(), "https" | "http") {
        return None;
    }
    let mut uri = url::Url::parse(&hub.origin().ascii_serialization()).ok()?;
    uri.set_path("/apps/sim/runs");
    {
        let mut query = uri.query_pairs_mut();
        query
            .append_pair("view", "runs")
            .append_pair("report", &report.to_string());
        if let Some(trial) = trial {
            query.append_pair("trial", &format!("trial-{trial:04}"));
        }
        query.append_pair("point", point);
    }
    Some(uri.into())
}

/// This modifies only a projection copy, choosing an actual recorded trial head.
/// The original report/snapshot are retained together and expose the whole batch.
pub(crate) fn trial_index(
    document: &Value,
    selected: Option<&str>,
) -> Result<Option<usize>, ToolError> {
    let Some(trials) = document["physical"]["mission"]["trials"].as_array() else {
        if selected.is_some() {
            return Err(refused("this simulation has no paired trial"));
        }
        return Ok(None);
    };
    if trials.len() != 4
        || document["physical"]["mission"]["semanticSnapshotVisibility"]
            != "caller_owned_batch_all_four_live_refs"
    {
        return Err(refused("paired semantic binding is incomplete"));
    }
    for (index, trial) in trials.iter().enumerate() {
        if trial["trialId"] != format!("trial-{index:04}") {
            return Err(refused("paired trial identity differs"));
        }
    }
    let selected = selected.unwrap_or("trial-0000");
    let index = trials
        .iter()
        .position(|trial| trial["trialId"] == selected)
        .ok_or_else(|| refused("selected trial is not in this report"))?;
    Ok(Some(index))
}

pub(crate) fn select_trial(document: &mut Value, selected: Option<&str>) -> Result<(), ToolError> {
    let index = trial_index(document, selected)?;
    bind_trial(document, index)
}

fn bind_trial(document: &mut Value, index: Option<usize>) -> Result<(), ToolError> {
    let Some(index) = index else {
        return Ok(());
    };
    let trial = &document["physical"]["mission"]["trials"][index];
    let _: Point = serde_json::from_value(trial["point"].clone())
        .map_err(|_| refused("trial has no recorded native point"))?;
    document["physical"]["mission"]["point"] = trial["point"].clone();
    Ok(())
}

pub(crate) async fn inspect_report(
    report: crate::api::RunInspection,
    selected_point: Option<String>,
    artifacts: &ArtifactClient,
) -> Result<RunTimeline, ToolError> {
    if report.document["backend"] == "nexus" {
        return nexus::inspect(report, selected_point, artifacts).await;
    }
    let bound = binding(&report.document)?;
    let recorded = bound.recorded;
    let point = match selected_point {
        Some(point) => point
            .parse::<axionomy_studio_api::PointId>()
            .map_err(|_| refused("invalid native semantic point"))?
            .point(),
        None => recorded,
    };
    if point.step > MAX_STEPS {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    let bytes = snapshot_bytes(bound.snapshot, &bound.expected, artifacts).await?;
    let permit = INSPECTIONS
        .clone()
        .try_acquire_owned()
        .map_err(|_| refused("native history inspection is busy; retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        project(report.report, bound, point, &bytes).map_err(|_| {
            refused("native snapshot does not contain the report's inspectable history")
        })
    })
    .await
    .map_err(|_| refused("native snapshot inspection could not complete"))?
}

/// Read a package point and bind media only to a recorded native trajectory.
pub(crate) struct ReviewHistory {
    pub(crate) history: RunTimeline,
    pub(crate) trial: Option<String>,
    pub(crate) recorded_trajectory: bool,
}

pub(crate) async fn inspect_review(
    mut report: crate::api::RunInspection,
    selected_point: Option<String>,
    selected_trial: Option<&str>,
    artifacts: &ArtifactClient,
) -> Result<ReviewHistory, ToolError> {
    let preferred = trial_index(&report.document, selected_trial)?;
    select_trial(&mut report.document, selected_trial)?;
    let bound = binding(&report.document)?;
    let recorded = bound.recorded;
    let point = selected_point
        .map(|point| {
            point
                .parse::<axionomy_studio_api::PointId>()
                .map(|point| point.point())
                .map_err(|_| refused("invalid native semantic point"))
        })
        .transpose()?
        .unwrap_or(recorded);
    if point.step > MAX_STEPS {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    let heads = if preferred.is_some() {
        (0..4)
            .map(|index| {
                let mut document = report.document.clone();
                select_trial(&mut document, Some(&format!("trial-{index:04}")))?;
                binding(&document).map(|bound| bound.recorded)
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        vec![recorded]
    };
    let bytes = snapshot_bytes(bound.snapshot, &bound.expected, artifacts).await?;
    let permit = INSPECTIONS
        .clone()
        .try_acquire_owned()
        .map_err(|_| refused("native history inspection is busy; retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let result = || -> anyhow::Result<ReviewHistory> {
            let engine = Engine::new(Store::from_bytes(&bytes)?)?;
            let trajectory = recorded_trajectory(&engine, &heads, preferred.unwrap_or(0), point);
            let index = trajectory.unwrap_or(preferred.unwrap_or(0));
            let history = project_engine(
                &engine,
                report.report,
                SnapshotBinding {
                    recorded: heads[index],
                    ..bound
                },
                point,
                bytes.len(),
                ProjectionExtent::RecordedIfAncestor,
            )?;
            Ok(ReviewHistory {
                history,
                trial: preferred.map(|_| format!("trial-{index:04}")),
                recorded_trajectory: trajectory.is_some(),
            })
        };
        result().map_err(|_| {
            refused("native snapshot does not contain the report's inspectable history")
        })
    })
    .await
    .map_err(|_| refused("native snapshot inspection could not complete"))?
}

fn recorded_trajectory(
    engine: &Engine,
    heads: &[Point],
    preferred: usize,
    point: Point,
) -> Option<usize> {
    let contains = |index: usize| {
        heads.get(index).is_some_and(|head| {
            point.step <= head.step
                && engine
                    .ancestor(*head, point.step)
                    .is_ok_and(|ancestor| ancestor == point)
        })
    };
    if contains(preferred) {
        return Some(preferred);
    }
    (0..heads.len()).find(|index| contains(*index))
}

#[derive(Debug, PartialEq, Eq)]
struct HistoryFailure {
    class: &'static str,
    http_status: Option<u16>,
    rpc_code: Option<i32>,
}
impl HistoryFailure {
    fn class(class: &'static str) -> Self {
        Self {
            class,
            http_status: None,
            rpc_code: None,
        }
    }
}
fn snapshot_failure(error: &ArtifactClientError) -> HistoryFailure {
    match error {
        ArtifactClientError::Storage { status, .. } => HistoryFailure {
            class: "object_storage",
            http_status: *status,
            rpc_code: None,
        },
        ArtifactClientError::Call(CallError::Rejected { code, .. }) => HistoryFailure {
            class: "rpc_rejection",
            http_status: None,
            rpc_code: Some(*code),
        },
        ArtifactClientError::Call(CallError::Timeout(_)) => {
            HistoryFailure::class("request_timeout")
        }
        ArtifactClientError::Call(CallError::Transport(_)) => {
            HistoryFailure::class("rpc_transport")
        }
        ArtifactClientError::Call(CallError::Refused { .. } | CallError::NoCallerBearer) => {
            HistoryFailure::class("credential_acquisition")
        }
        ArtifactClientError::Call(_) => HistoryFailure::class("provider_result_or_contract"),
        ArtifactClientError::Protocol(_) => HistoryFailure::class("artifact_protocol"),
        _ => HistoryFailure::class("artifact_read"),
    }
}
fn log_history_failure(
    operation: &'static str,
    failure: HistoryFailure,
    head_index: Option<usize>,
) {
    tracing::warn!(
        phase = "native-history",
        operation,
        failure_class = failure.class,
        http_status = failure.http_status,
        rpc_code = failure.rpc_code,
        head_index,
        "native history did not load"
    );
}

pub(crate) async fn snapshot_bytes(
    snapshot: ArtifactId,
    expected: &Digest,
    artifacts: &ArtifactClient,
) -> Result<Vec<u8>, ToolError> {
    snapshot_bytes_for(snapshot, expected, artifacts, None)
        .await
        .map_err(inspection_rejection)
}

async fn snapshot_bytes_for(
    snapshot: ArtifactId,
    expected: &Digest,
    artifacts: &ArtifactClient,
    producer: Option<veoveo_types::TaskId>,
) -> Result<Vec<u8>, ToolError> {
    let bytes = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let downloaded = artifacts.download(snapshot).await.map_err(|error| {
            log_history_failure("snapshot_download", snapshot_failure(&error), None);
            EvidenceFailure::artifact(&error)
                .tool("semantic snapshot is unavailable or not readable by the caller")
        })?;
        let length = EvidenceFailure::member_size(&downloaded.artifact, snapshot)
            .map_err(|failure| failure.tool("semantic snapshot member metadata differs"))?;
        if producer.is_some_and(|run| {
            !crate::runs::matches_run_member(
                &downloaded.artifact,
                snapshot,
                run,
                length,
                "semantic",
                "application/octet-stream",
            )
        }) {
            return Err(refused("semantic snapshot producer differs"));
        }
        if downloaded.length.is_some_and(|size| size != length) {
            return Err(
                EvidenceFailure::Indeterminate.tool("semantic snapshot member length differs")
            );
        }
        if length == 0 || length > SNAPSHOT_LIMIT {
            log_history_failure(
                "snapshot_metadata",
                HistoryFailure::class("size_limit"),
                None,
            );
            return Err(refused("semantic snapshot exceeds the inspection limit"));
        }
        let mut bytes = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(SNAPSHOT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|error| {
                let failure = error
                    .get_ref()
                    .and_then(|cause| cause.downcast_ref::<ArtifactClientError>())
                    .map(snapshot_failure)
                    .unwrap_or_else(|| HistoryFailure::class("body_io"));
                log_history_failure("snapshot_body", failure, None);
                EvidenceFailure::Indeterminate.tool("semantic snapshot bytes could not be read")
            })?;
        if bytes.len() as u64 != length {
            log_history_failure("snapshot_body", HistoryFailure::class("size_limit"), None);
            return Err(
                EvidenceFailure::Indeterminate.tool("semantic snapshot member length differs")
            );
        }
        if crate::admission::digest(&bytes) != *expected {
            log_history_failure(
                "snapshot_digest",
                HistoryFailure::class("binding_mismatch"),
                None,
            );
            return Err(refused(
                "semantic snapshot does not match the report's recorded digest",
            ));
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| {
        log_history_failure(
            "snapshot_read_deadline",
            HistoryFailure::class("deadline_exceeded"),
            None,
        );
        EvidenceFailure::Indeterminate.tool("semantic snapshot read timed out")
    })??;
    Ok(bytes)
}

/// One current-caller snapshot read and one bounded inspection slot for the four
/// recorded heads. It does not turn the shared store into per-trial visibility.
pub(crate) async fn inspect_batch(
    report: crate::api::RunInspection,
    artifacts: &ArtifactClient,
) -> Result<Vec<Option<RunTimeline>>, ToolError> {
    if trial_index(&report.document, None)?.is_none() {
        return Err(refused("this simulation has no paired batch"));
    }
    let mut heads = Vec::new();
    for index in 0..4 {
        let mut document = report.document.clone();
        select_trial(&mut document, Some(&format!("trial-{index:04}"))).inspect_err(|_| {
            log_history_failure(
                "batch_head_binding",
                HistoryFailure::class("binding_unavailable"),
                Some(index),
            );
        })?;
        heads.push(binding(&document).inspect_err(|_| {
            log_history_failure(
                "batch_head_binding",
                HistoryFailure::class("binding_unavailable"),
                Some(index),
            );
        })?);
    }
    let first = &heads[0];
    if heads
        .iter()
        .any(|bound| bound.snapshot != first.snapshot || bound.expected != first.expected)
    {
        log_history_failure(
            "batch_snapshot_binding",
            HistoryFailure::class("binding_mismatch"),
            None,
        );
        return Err(refused("paired snapshot bindings disagree"));
    }
    let bytes = snapshot_bytes(first.snapshot, &first.expected, artifacts).await?;
    let permit = batch_permit(INSPECTIONS.clone())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        project_heads(report.report, heads, &bytes)
    })
    .await
    .map_err(|_| {
        log_history_failure(
            "batch_blocking_join",
            HistoryFailure::class("blocking_task_failed"),
            None,
        );
        refused("native batch history inspection could not complete")
    })
}

fn batch_permit(
    inspections: Arc<Semaphore>,
) -> Result<tokio::sync::OwnedSemaphorePermit, ToolError> {
    inspections.try_acquire_owned().map_err(|_| {
        log_history_failure(
            "batch_inspection_capacity",
            HistoryFailure::class("busy"),
            None,
        );
        refused("native history inspection is busy; retry shortly")
    })
}

fn project_heads(
    report: ArtifactId,
    heads: Vec<SnapshotBinding>,
    bytes: &[u8],
) -> Vec<Option<RunTimeline>> {
    let store = match Store::from_bytes(bytes) {
        Ok(store) => store,
        Err(_) => {
            log_history_failure(
                "batch_store_open",
                HistoryFailure::class("native_store"),
                None,
            );
            return vec![None; heads.len()];
        }
    };
    let engine = match Engine::new(store) {
        Ok(engine) => engine,
        Err(_) => {
            log_history_failure(
                "batch_engine_open",
                HistoryFailure::class("native_engine"),
                None,
            );
            return vec![None; heads.len()];
        }
    };
    heads
        .into_iter()
        .enumerate()
        .map(|(index, bound)| {
            let point = bound.recorded;
            match project_engine(
                &engine,
                report,
                bound,
                point,
                bytes.len(),
                ProjectionExtent::Selected,
            ) {
                Ok(history) => Some(history),
                Err(_) => {
                    log_history_failure(
                        "batch_head_projection",
                        HistoryFailure::class("native_projection"),
                        Some(index),
                    );
                    None
                }
            }
        })
        .collect()
}

#[derive(Clone)]
struct SnapshotBinding {
    snapshot: ArtifactId,
    expected: Digest,
    recorded: Point,
    producer_revision: Option<GitRevision>,
}

const PREVIOUS_PRODUCER: &str = "fb91e1cc677582eaaf8203a90fdfb424e4ba1d54";

fn binding(document: &Value) -> Result<SnapshotBinding, ToolError> {
    let producer_revision = producer_revision(document)?
        .ok_or_else(|| refused("this report requires another pinned Axionomy engine revision"))?;
    let (snapshot, expected) = snapshot_member(document)?;
    let point: Point = serde_json::from_value(document["physical"]["mission"]["point"].clone())
        .map_err(|_| refused("this report has no recorded native semantic point"))?;
    if point.step > MAX_STEPS {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    Ok(SnapshotBinding {
        snapshot,
        expected,
        recorded: point,
        producer_revision: Some(producer_revision),
    })
}

pub(crate) fn producer_revision(document: &Value) -> Result<Option<GitRevision>, ToolError> {
    let Some(producer) = document["executables"].get("axionomyRevision") else {
        return Ok(None);
    };
    let producer = producer
        .as_str()
        .filter(|revision| {
            matches!(
                *revision,
                crate::facts::AXIONOMY_REVISION | PREVIOUS_PRODUCER
            )
        })
        .ok_or_else(|| refused("this report requires another pinned Axionomy engine revision"))?;
    producer
        .to_owned()
        .try_into()
        .map(Some)
        .map_err(|_| refused("invalid snapshot producer revision"))
}

pub(crate) fn snapshot_member(document: &Value) -> Result<(ArtifactId, Digest), ToolError> {
    let snapshot: ArtifactId =
        serde_json::from_value(document["outputs"]["semanticSnapshot"]["artifact"].clone())
            .map_err(|_| refused("this report has no retained semantic snapshot"))?;
    let expected: Digest =
        serde_json::from_value(document["outputs"]["semanticSnapshot"]["sha256"].clone())
            .map_err(|_| refused("this report has no semantic snapshot digest"))?;
    if document["physical"]["semanticSnapshotSha256"] != expected.as_str() {
        return Err(refused("report snapshot bindings disagree"));
    }
    Ok((snapshot, expected))
}

fn project(
    report: ArtifactId,
    bound: SnapshotBinding,
    point: Point,
    bytes: &[u8],
) -> anyhow::Result<RunTimeline> {
    let engine = Engine::new(Store::from_bytes(bytes)?)?;
    project_engine(
        &engine,
        report,
        bound,
        point,
        bytes.len(),
        ProjectionExtent::Selected,
    )
}

#[derive(Clone, Copy)]
enum ProjectionExtent {
    Selected,
    RecordedIfAncestor,
}

fn project_engine(
    engine: &Engine,
    report: ArtifactId,
    bound: SnapshotBinding,
    point: Point,
    snapshot_bytes: usize,
    extent: ProjectionExtent,
) -> anyhow::Result<RunTimeline> {
    let SnapshotBinding {
        snapshot,
        expected,
        recorded,
        producer_revision,
    } = bound;
    engine.reach(point)?;
    let package = axionomy_studio_api::packages(engine)
        .map_err(|_| anyhow::anyhow!("native packages unavailable"))?
        .packages
        .into_iter()
        .find(|package| {
            package
                .refs
                .iter()
                .any(|reference| reference.point.point() == recorded)
        })
        .ok_or_else(|| anyhow::anyhow!("recorded point has no native package ref"))?;
    let timelines = axionomy_studio_api::timelines(engine, &package.name)
        .map_err(|_| anyhow::anyhow!("native history unavailable"))?;
    anyhow::ensure!(
        timelines.segments.len() <= 4 * (MAX_STEPS as usize + 1),
        "native history exceeds segment bound"
    );
    let belongs = timelines.segments.iter().any(|segment| {
        let tip = segment.tip.point();
        point.step <= tip.step && engine.ancestor(tip, point.step).is_ok_and(|at| at == point)
    });
    anyhow::ensure!(
        belongs,
        "selected point is not in this native package history"
    );
    let point = if matches!(extent, ProjectionExtent::RecordedIfAncestor)
        && point.step <= recorded.step
        && engine
            .ancestor(recorded, point.step)
            .is_ok_and(|at| at == point)
    {
        recorded
    } else {
        point
    };
    let document = engine.draw(point)?;
    anyhow::ensure!(
        document.frames.len() == point.step as usize,
        "native document does not reach the recorded point"
    );
    let ancestors = ancestor_ids(engine, point)?;
    let result = RunTimeline {
        report,
        snapshot,
        snapshot_sha256: expected,
        snapshot_bytes: snapshot_bytes as u64,
        engine_revision: crate::facts::AXIONOMY_REVISION
            .to_owned()
            .try_into()
            .expect("pinned engine revision"),
        producer_engine_revision: producer_revision,
        document: serde_json::to_value(document)?,
        package: serde_json::to_value(package)?,
        timelines: serde_json::to_value(timelines)?,
        point: axionomy_studio_api::PointId::from(point).to_string(),
        recorded_point: axionomy_studio_api::PointId::from(recorded).to_string(),
        ancestors,
        timeline_uri: None,
        nexus_meaning: None,
        nexus_observations: None,
        nexus_moves: None,
        event_origins: None,
    };
    validate_projection(&result)?;
    Ok(result)
}

fn ancestor_ids(engine: &Engine, point: Point) -> anyhow::Result<Vec<String>> {
    Ok((0..=point.step)
        .map(|step| {
            engine
                .ancestor(point, step)
                .map(|point| axionomy_studio_api::PointId::from(point).to_string())
        })
        .collect::<Result<Vec<_>, _>>()?)
}

fn validate_projection(result: &RunTimeline) -> anyhow::Result<()> {
    let value = serde_json::to_value(result)?;
    anyhow::ensure!(
        crate::runs::browser_exact(&value),
        "native projection has a browser-inexact number"
    );
    anyhow::ensure!(
        serde_json::to_vec(&value)?.len() <= RESPONSE_LIMIT,
        "native projection exceeds response bound"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report() -> Value {
        json!({"executables":{"axionomyRevision":crate::facts::AXIONOMY_REVISION},
            "outputs":{"semanticSnapshot":{"artifact":"019a5b30-0000-7000-8000-000000000001","sha256":"ab".repeat(32)}},
            "physical":{"semanticSnapshotSha256":"ab".repeat(32),"mission":{"point":{"run":"run-00000000000000000000000000000001","step":2}}}})
    }

    fn test_binding(snapshot: ArtifactId, expected: Digest, recorded: Point) -> SnapshotBinding {
        SnapshotBinding {
            snapshot,
            expected,
            recorded,
            producer_revision: Some(
                crate::facts::AXIONOMY_REVISION
                    .to_owned()
                    .try_into()
                    .unwrap(),
            ),
        }
    }

    #[test]
    fn batch_history_diagnostics_keep_only_genuine_native_status_and_closed_causes() {
        use veoveo_hub_sdk::client::CallError;
        for status in [Some(403), Some(503), None] {
            let failure = snapshot_failure(&ArtifactClientError::Storage {
                status,
                message: "private URL, artifact ID and grant".into(),
            });
            assert_eq!(
                failure,
                HistoryFailure {
                    class: "object_storage",
                    http_status: status,
                    rpc_code: None
                }
            );
            assert!(!format!("{failure:?}").contains("private"));
        }
        let failure = snapshot_failure(&ArtifactClientError::Call(CallError::Rejected {
            code: -32603,
            message: "HTTP 403 private caller".into(),
        }));
        assert_eq!(
            failure,
            HistoryFailure {
                class: "rpc_rejection",
                http_status: None,
                rpc_code: Some(-32603)
            }
        );
        assert_eq!(
            snapshot_failure(&ArtifactClientError::Call(CallError::Transport(
                "HTTP 503 private URL".into()
            ))),
            HistoryFailure::class("rpc_transport")
        );
        assert_eq!(
            snapshot_failure(&ArtifactClientError::Call(CallError::NoCallerBearer)),
            HistoryFailure::class("credential_acquisition")
        );
        assert_eq!(
            snapshot_failure(&ArtifactClientError::Protocol("private response")),
            HistoryFailure::class("artifact_protocol")
        );
    }

    #[test]
    fn evidence_failure_disposition_is_typed_and_public_error_is_inert() {
        use EvidenceFailure::{Indeterminate, Unavailable};
        for (code, expected) in [
            (-32600, Unavailable),
            (-32602, Unavailable),
            (-32002, Unavailable),
            (-32603, Indeterminate),
        ] {
            let error = CallError::Rejected {
                code,
                message: "private diagnostic".into(),
            };
            assert_eq!(EvidenceFailure::call(&error), expected);
        }
        for (code, expected) in [
            (TokenErrorCode::InvalidGrant, Unavailable),
            (TokenErrorCode::InvalidScope, Unavailable),
            (TokenErrorCode::UnauthorizedClient, Unavailable),
            (TokenErrorCode::InvalidTarget, Indeterminate),
            (TokenErrorCode::InvalidAuthorizationDetails, Indeterminate),
            (TokenErrorCode::ServerError, Indeterminate),
        ] {
            assert_eq!(
                EvidenceFailure::call(&CallError::Refused {
                    error: code,
                    description: Some("private diagnostic".into())
                }),
                expected
            );
        }
        for error in [
            CallError::Transport("private endpoint".into()),
            CallError::Content {
                uri: "private locator".into(),
                reason: "private response".into(),
            },
            CallError::Timeout(std::time::Duration::from_secs(5)),
            CallError::NoCallerBearer,
        ] {
            assert_eq!(EvidenceFailure::call(&error), Indeterminate);
        }
        for status in [Some(403), Some(503), None] {
            assert_eq!(
                EvidenceFailure::artifact(&ArtifactClientError::Storage {
                    status,
                    message: "private diagnostic".into()
                }),
                Indeterminate
            );
        }
        assert_eq!(
            EvidenceFailure::artifact(&ArtifactClientError::Protocol("private response")),
            Indeterminate
        );
        for error in [
            anyhow::Error::new(axionomy_store::StoreError::Closed),
            anyhow::Error::new(axionomy_engine::EngineError::Store(
                axionomy_store::StoreError::Malformed("private native definition"),
            )),
            anyhow::Error::new(
                serde_json::from_str::<Value>("private malformed JSON").unwrap_err(),
            ),
            anyhow::Error::new(Indeterminate).context("private dependency context"),
        ] {
            assert_eq!(EvidenceFailure::checked(&error), Indeterminate);
        }
        assert_eq!(
            EvidenceFailure::checked(&anyhow::anyhow!("native binding differs")),
            Unavailable
        );
        assert_eq!(
            serde_json::to_value(Indeterminate.rpc()).unwrap(),
            json!({"code":-32603,"message":"native retained evidence could not be established"})
        );
        assert_eq!(
            serde_json::to_value(Unavailable.rpc()).unwrap(),
            json!({"code":-32002,"message":"native retained evidence is unavailable"})
        );
    }

    #[test]
    fn batch_history_capacity_preserves_two_slots_and_the_same_generic_busy_refusal() {
        let slots = Arc::new(Semaphore::new(2));
        let first = batch_permit(slots.clone()).unwrap();
        let second = batch_permit(slots.clone()).unwrap();
        let Err(ToolError::Rejected(message)) = batch_permit(slots.clone()) else {
            panic!("third inspection must remain busy")
        };
        assert_eq!(message, "native history inspection is busy; retry shortly");
        drop(first);
        let replacement = batch_permit(slots.clone()).unwrap();
        assert_eq!(slots.available_permits(), 0);
        drop(second);
        drop(replacement);
        assert_eq!(slots.available_permits(), 2);
    }

    #[test]
    fn batch_trial_selection_uses_its_actual_recorded_head_without_hiding_siblings() {
        let mut value = report();
        let original = value["physical"]["mission"]["point"].clone();
        value["physical"]["mission"]["semanticSnapshotVisibility"] =
            json!("caller_owned_batch_all_four_live_refs");
        value["physical"]["mission"]["trials"] = json!(
            (0..4)
                .map(|index| json!({
                    "trialId":format!("trial-{index:04}"),
                    "point":{"run":format!("run-{:032x}",index+1),"step":index+2}
                }))
                .collect::<Vec<_>>()
        );
        let trial = trial_index(&value, Some("trial-0003")).unwrap();
        bind_trial(&mut value, trial).unwrap();
        let point = binding(&value).unwrap().recorded;
        assert_eq!(point.step, 5);
        assert_ne!(value["physical"]["mission"]["point"], original);
        assert_eq!(
            value["physical"]["mission"]["trials"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        let hub = url::Url::parse("http://127.0.0.1:8080/issuer").unwrap();
        let report_id = ArtifactId::parse("019a5b30-0000-7000-8000-000000000009").unwrap();
        let point_id = axionomy_studio_api::PointId::from(point).to_string();
        assert_eq!(
            timeline_uri(&hub, report_id, trial, &point_id).unwrap(),
            "http://127.0.0.1:8080/apps/sim/runs?view=runs&report=019a5b30-0000-7000-8000-000000000009&trial=trial-0003&point=run-00000000000000000000000000000004%3A5"
        );
        let default = trial_index(&value, None).unwrap();
        bind_trial(&mut value, default).unwrap();
        let default_point = axionomy_studio_api::PointId::from(binding(&value).unwrap().recorded);
        assert_eq!(
            timeline_uri(&hub, report_id, default, &default_point.to_string()).unwrap(),
            "http://127.0.0.1:8080/apps/sim/runs?view=runs&report=019a5b30-0000-7000-8000-000000000009&trial=trial-0000&point=run-00000000000000000000000000000001%3A2"
        );
        assert!(select_trial(&mut value, Some("trial-9999")).is_err());
        let mut single = report();
        assert!(select_trial(&mut single, Some("trial-0000")).is_err());
        select_trial(&mut single, None).unwrap();
    }

    /// Synthetic economic fixture: proves native projection, not a physical simulation.
    #[test]
    fn original_native_store_projects_real_exchanges_receipts_and_account_changes() {
        use axionomy::{Quantity, Rate, basket, path, paths};
        use axionomy_engine::{Contents, Version};
        let engine = Engine::new(Store::memory().unwrap()).unwrap();
        let economy = paths::EconomyBuilder::new()
            .account(path!("source"), basket([(path!("token"), 2)]).into())
            .account(path!("destination"), basket([]).into())
            .rate(
                path!("transfer"),
                Rate::new()
                    .consume(path!("from"), basket([(path!("token"), 1)]))
                    .produce(path!("to"), basket([(path!("token"), 1)])),
            )
            .build()
            .unwrap();
        let initial = engine.author(economy).unwrap();
        let final_point = engine
            .apply(
                initial,
                &[paths::Exchange::new(path!("transfer"), Quantity::new(1))
                    .bind(path!("from"), path!("source"))
                    .bind(path!("to"), path!("destination"))],
            )
            .unwrap();
        engine.refer(&path!("fixture/head"), final_point).unwrap();
        let alternative = engine
            .apply(
                initial,
                &[paths::Exchange::new(path!("transfer"), Quantity::new(2))
                    .bind(path!("from"), path!("source"))
                    .bind(path!("to"), path!("destination"))],
            )
            .unwrap();
        engine
            .refer(&path!("fixture/alternative"), alternative)
            .unwrap();
        let extended = engine
            .apply(
                final_point,
                &[paths::Exchange::new(path!("transfer"), Quantity::new(1))
                    .bind(path!("from"), path!("source"))
                    .bind(path!("to"), path!("destination"))],
            )
            .unwrap();
        engine.refer(&path!("fixture/initial"), initial).unwrap();
        engine.refer(&path!("fixture/extended"), extended).unwrap();
        // Native sibling selection preserves a shared ancestor in the current
        // trial, resolves an actual sibling, and leaves unrecorded branches semantic-only.
        assert_eq!(
            recorded_trajectory(&engine, &[final_point, alternative], 0, alternative),
            Some(1)
        );
        assert_eq!(
            recorded_trajectory(&engine, &[final_point, alternative], 1, initial),
            Some(1)
        );
        assert_eq!(
            recorded_trajectory(&engine, &[final_point], 0, alternative),
            None
        );
        let mut missing_point = alternative;
        missing_point.step += 100;
        assert_eq!(
            recorded_trajectory(&engine, &[final_point, alternative], 0, missing_point),
            None
        );
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("snapshot.redb");
        let exported = Store::open(&file).unwrap();
        engine
            .export(
                &path!("fixture"),
                Version {
                    major: 0,
                    minor: 1,
                    patch: 0,
                },
                Contents {
                    refs: vec![
                        path!("fixture/head"),
                        path!("fixture/alternative"),
                        path!("fixture/initial"),
                        path!("fixture/extended"),
                    ],
                    definitions: vec![],
                },
                &exported,
            )
            .unwrap();
        drop(exported);
        let bytes = std::fs::read(&file).unwrap();
        let artifact =
            serde_json::from_value(json!("019a5b30-0000-7000-8000-000000000001")).unwrap();
        let projected = project(
            artifact,
            test_binding(artifact, crate::admission::digest(&bytes), final_point),
            final_point,
            &bytes,
        )
        .unwrap();
        assert_eq!(projected.ancestors.len(), 2);
        assert_eq!(projected.document["frames"].as_array().unwrap().len(), 1);
        assert!(
            projected.document["frames"][0]["exchange"]["rate"]["key"]
                .as_str()
                .unwrap()
                .ends_with("/rate/transfer")
        );
        assert!(
            !projected.document["frames"][0]["receipt"]["deltas"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(projected.point, projected.ancestors[1]);
        assert_eq!(projected.package["name"], "fixture");
        let alternate = project(
            artifact,
            test_binding(artifact, crate::admission::digest(&bytes), final_point),
            alternative,
            &bytes,
        )
        .unwrap();
        assert_ne!(alternate.point, alternate.recorded_point);
        assert_ne!(
            alternate.document["frames"][0]["exchange"],
            projected.document["frames"][0]["exchange"]
        );
        assert_eq!(alternate.recorded_point, projected.point);
        let exact = project(
            artifact,
            test_binding(artifact, crate::admission::digest(&bytes), extended),
            final_point,
            &bytes,
        )
        .unwrap();
        assert_eq!(exact.document["frames"].as_array().unwrap().len(), 1);
        assert_eq!(exact.ancestors.last(), Some(&exact.point));
        let hub = url::Url::parse("https://hub.example:8443/issuer?unrelated=1#fragment").unwrap();
        let linked = with_timeline_uri(exact.clone(), &hub, None);
        let expected = format!(
            "https://hub.example:8443/apps/sim/runs?view=runs&report={artifact}&point={}",
            exact.point.replace(':', "%3A")
        );
        assert_ne!(exact.point, exact.recorded_point);
        assert_eq!(
            serde_json::to_value(&linked).unwrap()["timelineUri"],
            expected
        );
        let mut full = exact.clone();
        full.package = json!("");
        let budget = RESPONSE_LIMIT - serde_json::to_vec(&full).unwrap().len();
        full.package = json!("x".repeat(budget));
        assert!(with_timeline_uri(full, &hub, None).timeline_uri.is_none());
        let reader = Engine::new(Store::from_bytes(&bytes).unwrap()).unwrap();
        let interactive = project_engine(
            &reader,
            artifact,
            test_binding(artifact, crate::admission::digest(&bytes), extended),
            final_point,
            bytes.len(),
            ProjectionExtent::RecordedIfAncestor,
        )
        .unwrap();
        assert_eq!(interactive.document["frames"].as_array().unwrap().len(), 2);
        assert_eq!(interactive.ancestors[1], exact.point);
        assert_eq!(interactive.point, interactive.recorded_point);
        let unrelated = project_engine(
            &reader,
            artifact,
            test_binding(artifact, crate::admission::digest(&bytes), final_point),
            alternative,
            bytes.len(),
            ProjectionExtent::RecordedIfAncestor,
        )
        .unwrap();
        assert_eq!(unrelated.point, alternate.point);
        assert_eq!(unrelated.document, alternate.document);
        assert_ne!(unrelated.point, unrelated.recorded_point);

        // All four shared-engine results must equal independent native store reads.
        // Different balances/exchange counts and a later repeated read must not
        // inherit the last reached state from another head.
        let digest = crate::admission::digest(&bytes);
        let points = [final_point, alternative, initial, extended];
        let complete = project_heads(
            artifact,
            points
                .iter()
                .map(|point| test_binding(artifact, digest.clone(), *point))
                .collect(),
            &bytes,
        );
        for (index, point) in points.iter().enumerate() {
            let independent = project(
                artifact,
                test_binding(artifact, digest.clone(), *point),
                *point,
                &bytes,
            )
            .unwrap();
            assert_eq!(
                serde_json::to_value(complete[index].as_ref().unwrap()).unwrap(),
                serde_json::to_value(independent).unwrap()
            );
        }
        assert_ne!(
            complete[0].as_ref().unwrap().document,
            complete[1].as_ref().unwrap().document
        );
        assert_eq!(
            complete[2].as_ref().unwrap().document["frames"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            complete[3].as_ref().unwrap().document["frames"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let mut mixed = points;
        mixed[1].step += 100;
        let partial = project_heads(
            artifact,
            mixed
                .iter()
                .map(|point| test_binding(artifact, digest.clone(), *point))
                .collect(),
            &bytes,
        );
        assert!(partial[1].is_none());
        for index in [0, 2, 3] {
            assert_eq!(
                serde_json::to_value(partial[index].as_ref().unwrap()).unwrap(),
                serde_json::to_value(complete[index].as_ref().unwrap()).unwrap()
            );
        }
        let repeated = project_heads(
            artifact,
            vec![test_binding(artifact, digest.clone(), final_point); 4],
            &bytes,
        );
        for view in repeated {
            assert_eq!(
                serde_json::to_value(view.unwrap()).unwrap(),
                serde_json::to_value(complete[0].as_ref().unwrap()).unwrap()
            );
        }
        let malformed = project_heads(
            artifact,
            points
                .iter()
                .map(|point| test_binding(artifact, digest.clone(), *point))
                .collect(),
            b"bad",
        );
        assert_eq!(malformed.len(), 4);
        assert!(malformed.iter().all(Option::is_none));

        // A batch uses one inspection slot for the actual heads. One unavailable
        // head must not consume the other panels or borrow a sibling's result.
        let mut missing = final_point;
        missing.step += 100;
        let digest = crate::admission::digest(&bytes);
        let views = project_heads(
            artifact,
            vec![
                test_binding(artifact, digest.clone(), final_point),
                test_binding(artifact, digest.clone(), alternative),
                test_binding(artifact, digest.clone(), final_point),
                test_binding(artifact, digest, missing),
            ],
            &bytes,
        );
        assert_eq!(views.len(), 4);
        assert_eq!(
            views[0].as_ref().unwrap().recorded_point,
            projected.recorded_point
        );
        assert_eq!(views[1].as_ref().unwrap().recorded_point, alternate.point);
        assert!(views[2].is_some());
        assert!(views[3].is_none());

        assert!(
            project(
                artifact,
                test_binding(artifact, crate::admission::digest(b"bad"), final_point),
                final_point,
                b"bad"
            )
            .is_err()
        );
    }

    #[test]
    fn retained_previous_producer_has_explicit_identity_and_unknown_producers_are_refused() {
        let mut value = report();
        value["executables"]["axionomyRevision"] = json!(PREVIOUS_PRODUCER);
        assert_eq!(
            binding(&value).unwrap().producer_revision.unwrap().as_str(),
            PREVIOUS_PRODUCER
        );
        value["executables"]["axionomyRevision"] = json!("cd".repeat(20));
        assert!(binding(&value).is_err());
    }

    /// Optional private retained bytes: native store compatibility, not a new physics run.
    #[test]
    fn actual_previous_producer_snapshot_projects_all_retained_heads_on_current_engine() {
        let (Ok(report_path), Ok(snapshot_path)) = (
            std::env::var("SIM_TIMELINE_REPORT_JSON"),
            std::env::var("SIM_TIMELINE_SNAPSHOT"),
        ) else {
            eprintln!(
                "retained native snapshot qualification requires both SIM_TIMELINE fixture paths"
            );
            return;
        };
        let value: Value = serde_json::from_slice(&std::fs::read(report_path).unwrap()).unwrap();
        let original = value.get("document").unwrap_or(&value);
        let bytes = std::fs::read(snapshot_path).unwrap();
        let count = if original["physical"]["mission"]["trials"].is_array() {
            4
        } else {
            1
        };
        let artifact: ArtifactId =
            serde_json::from_value(json!("019a5b30-0000-7000-8000-000000000001")).unwrap();
        for index in 0..count {
            let mut document = original.clone();
            if count == 4 {
                select_trial(&mut document, Some(&format!("trial-{index:04}"))).unwrap();
            }
            let bound = binding(&document).unwrap();
            assert_eq!(
                bound.producer_revision.as_ref().unwrap().as_str(),
                PREVIOUS_PRODUCER
            );
            assert_eq!(crate::admission::digest(&bytes), bound.expected);
            assert!(bytes.len() as u64 <= SNAPSHOT_LIMIT);
            let head = bound.recorded;
            let projected = project(artifact, bound, head, &bytes).unwrap();
            assert_eq!(
                projected
                    .producer_engine_revision
                    .as_ref()
                    .unwrap()
                    .as_str(),
                PREVIOUS_PRODUCER
            );
            assert_eq!(
                projected.engine_revision.as_str(),
                crate::facts::AXIONOMY_REVISION
            );
            assert_ne!(
                projected.producer_engine_revision,
                Some(projected.engine_revision)
            );
            assert_eq!(
                projected.document["frames"].as_array().unwrap().len(),
                head.step as usize
            );
            assert_eq!(projected.ancestors.len(), head.step as usize + 1);
            if head.step > 6 {
                let reader = Engine::new(Store::from_bytes(&bytes).unwrap()).unwrap();
                let selected = reader.ancestor(head, head.step - 6).unwrap();
                let exact =
                    project(artifact, binding(&document).unwrap(), selected, &bytes).unwrap();
                assert_eq!(
                    exact.document["frames"].as_array().unwrap().len(),
                    selected.step as usize
                );
                let interactive = project_engine(
                    &reader,
                    artifact,
                    binding(&document).unwrap(),
                    selected,
                    bytes.len(),
                    ProjectionExtent::RecordedIfAncestor,
                )
                .unwrap();
                assert_eq!(interactive.ancestors, projected.ancestors);
                assert_eq!(interactive.document, projected.document);
                assert_eq!(interactive.ancestors[selected.step as usize], exact.point);
            }

            assert!(
                !projected.timelines["segments"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn snapshot_digest_point_and_engine_are_bound_before_native_inspection() {
        let mut value = report();
        assert!(binding(&value).is_ok());
        value["physical"]["semanticSnapshotSha256"] = json!("cd".repeat(32));
        assert!(binding(&value).is_err());
        let mut value = report();
        value["physical"]["mission"]["point"]["step"] = json!(129);
        assert!(binding(&value).is_err());
        let mut value = report();
        value["executables"]["axionomyRevision"] = json!("cd".repeat(20));
        assert!(binding(&value).is_err());
    }

    #[test]
    fn missing_member_or_point_does_not_fabricate_a_history() {
        let mut value = report();
        value["outputs"] = json!({});
        assert!(binding(&value).is_err());
        let mut value = report();
        value["physical"]["mission"]["point"] = Value::Null;
        assert!(binding(&value).is_err());
    }
}
