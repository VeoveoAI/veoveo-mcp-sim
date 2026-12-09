//! Finite owner-scoped Task work. Domain history is native Axionomy; outputs use Artifact.
use crate::{
    InvocationId, MissionStatus,
    admission::{Inputs, Reader, SelectedInputs},
    api::RunRequest,
    execution::{self, Program, StopSignals},
    facts::RuntimeFacts,
    retention::{self, Access, ArtifactUpload},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::{
    client::HubClient,
    definition::Product,
    durable_tasks::{TaskContext, TaskStop, mcp_task_completion},
    hosting::task_result,
};
use veoveo_mcp_artifact::{
    client::ArtifactClient,
    contract::{ArtifactName, ArtifactResource},
};
use veoveo_task::{
    OwnerTaskQuery, TaskFailure, TaskSnapshot, TaskStatus as CoreStatus, TaskTransition,
};
use veoveo_types::{TaskId, TaskTypeName};

pub const RUN: TaskTypeName = TaskTypeName::from_static("sim.run");

#[derive(Debug, thiserror::Error)]
#[error("cancellation requested; stopped evidence is not yet ready")]
pub(crate) struct CancelledRetentionPending;

#[derive(Debug, thiserror::Error)]
#[error(
    "simulation execution is unavailable after unconfirmed worker cleanup; native restart is required"
)]
pub(crate) struct ExecutionUnavailable;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Admitted {
    pub request: RunRequest,
    pub inputs: Inputs,
    pub selection: Option<SelectedInputs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_plan: Option<crate::admission::EpisodePlan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participant_evidence: Option<crate::PairParticipants<crate::prerequisite::MotionEvidence>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<crate::relationships::ParentRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependent_policies: Vec<crate::admission::SourceEpisodePolicy>,
}

pub struct Work {
    pub hub: url::Url,
    pub http: reqwest::Client,
    pub program: Program,
    pub root: PathBuf,
    pub facts: Option<Arc<RuntimeFacts>>,
    /// Per-process bounded prototype execution, not a new placement scheduler.
    pub gpu: Arc<Semaphore>,
    #[cfg(feature = "nexus")]
    pub nexus_gpu: Arc<Semaphore>,
    #[cfg(feature = "nexus")]
    pub(crate) live: Arc<crate::nexus::live::LiveRuns>,
}

impl Work {
    pub(crate) fn legacy_facts(&self) -> Result<&RuntimeFacts> {
        self.facts
            .as_deref()
            .context("this Simulation deployment accepts Nexus scenarios")
    }

    pub async fn admit(&self, mut request: RunRequest, caller: HubClient) -> Result<Admitted> {
        if self.gpu.is_closed() {
            return Err(ExecutionUnavailable.into());
        }
        let facts = self.legacy_facts()?;
        facts.admit(request.expected_runtime.as_ref())?;
        let parent_report = crate::relationships::admit(
            request.parent_report,
            &ArtifactClient::new(caller.clone(), self.http.clone()),
        )
        .await?;
        let root = tempfile::tempdir_in(&self.root)?;
        let source = Reader::new(self.hub.clone(), self.http.clone(), caller)
            .prepare_admission(&request, root.path(), facts)
            .await?;
        let materialized = match source {
            crate::admission::AdmissionSource::Materialized(value) => *value,
            crate::admission::AdmissionSource::Planned(plan) => {
                request.revision = format!("@{}", plan.project.revision.as_str());
                return Ok(Admitted {
                    request,
                    inputs: Inputs {
                        project: plan.project.clone(),
                        library: plan.library.clone(),
                        files: plan.verified_sources.clone(),
                        controller_size: plan.controller_size,
                    },
                    selection: None,
                    participant_evidence: None,
                    parent_report,
                    dependent_policies: plan.dependent_policies.clone(),
                    episode_plan: Some(*plan),
                });
            }
        };
        let files = crate::source::read(&materialized.mission_package)?;
        axionomy_engine::source::build(&files)?;
        let participant_evidence =
            if let crate::admission::PhysicalSpec::Pair(pair) = &materialized.physical {
                // Native pure-script eligibility before admitting any GPU Task. This
                // temporary validation store is not the Task's authoritative history.
                crate::active::ActiveMission::create(
                    &files,
                    axionomy_store::Store::memory()?,
                    InvocationId(uuid::Uuid::new_v4()),
                    &materialized.physical,
                    &materialized.inputs,
                )
                .map_err(|_| crate::prerequisite::EvidenceUnavailable)?;
                Some(pair.evidence.clone())
            } else {
                None
            };
        Ok(Admitted {
            request,
            inputs: materialized.inputs,
            selection: Some(materialized.selection),
            episode_plan: None,
            participant_evidence,
            parent_report,
            dependent_policies: dependent_policies(&materialized.physical)?,
        })
    }

    pub async fn run(self: Arc<Self>, ctx: TaskContext) -> Result<TaskTransition> {
        ensure!(ctx.task().task_type == RUN, "unknown simulation Task type");
        ensure!(
            ctx.task().recovery_class == veoveo_task::RecoveryClass::InterruptedIndeterminate,
            "physical work cannot use resumable recovery"
        );
        #[cfg(feature = "nexus")]
        if ctx.task().request.get("nexus").is_some() {
            return crate::nexus::run(&self, ctx).await;
        }
        let admitted: Admitted = serde_json::from_value(ctx.task().request.clone())?;
        let facts = self.legacy_facts()?;
        facts.admit(admitted.request.expected_runtime.as_ref())?;
        let task = ctx.task_id();
        let caller = ctx.client()?;
        // No worker exists while this bounded prototype waits for its one GPU slot.
        let permit = loop {
            ctx.checkpoint().await?;
            tokio::select! {
                permit = self.gpu.clone().acquire_owned() => break permit.map_err(|_| ExecutionUnavailable)?,
                () = tokio::time::sleep(Duration::from_millis(500)) => {},
            }
        };
        let parent = self.root.join(task.to_string());
        // A leftover invocation is evidence of an uncertain previous attempt. Do
        // not overwrite it or manufacture recovery by redispatching physics.
        tokio::fs::create_dir(&parent)
            .await
            .context("creating a fresh nonresumable simulation invocation")?;
        let source_root = parent.join("worker/inputs/project");
        tokio::fs::create_dir_all(&source_root).await?;
        let artifacts = ArtifactUpload(ArtifactClient::new(caller.clone(), self.http.clone()));
        let invocation = InvocationId(task.as_uuid());
        let stop = StopSignals::default();
        let monitor_stop = CancellationToken::new();
        let monitor = {
            let ctx = ctx.clone();
            let stop = stop.clone();
            let done = monitor_stop.clone();
            tokio::spawn(async move {
                loop {
                    match ctx.checkpoint().await {
                        Ok(()) => {}
                        Err(TaskStop::Cancelled) => {
                            stop.cancellation.cancel();
                            break;
                        }
                        Err(_) => {
                            stop.interruption.cancel();
                            break;
                        }
                    }
                    tokio::select! {
                        () = done.cancelled() => break,
                        () = tokio::time::sleep(Duration::from_millis(500)) => {},
                    }
                }
            })
        };
        let mut worker_dispatch_attempted = false;
        let mut report_inputs = admitted.inputs.clone();
        let mut report_selection = admitted.selection.clone();
        let mut full_source_verified = admitted.episode_plan.is_none();
        let physical = async {
            crate::relationships::reauthorize(
                admitted.parent_report.as_ref(),
                &ArtifactClient::new(caller.clone(), self.http.clone()),
            )
            .await?;
            let reader=Reader::new(self.hub.clone(),self.http.clone(),caller.clone());
            let materialized=if let Some(plan)=&admitted.episode_plan {
                tokio::select! {
                    value=reader.materialize_planned(&admitted.request,&source_root,plan,facts)=>value?,
                    ()=stop.cancellation.cancelled()=>return Err(TaskStop::Cancelled.into()),
                    ()=stop.interruption.cancelled()=>anyhow::bail!("source verification interrupted before physics"),
                }
            } else {
                reader.materialize(&admitted.request,&source_root,Some(&admitted.inputs),facts).await?
            };
            report_inputs=materialized.inputs.clone();
            report_selection=Some(materialized.selection.clone());
            full_source_verified=true;
            let current_evidence = match &materialized.physical {
                crate::admission::PhysicalSpec::Pair(pair) => Some(&pair.evidence),
                _ => None,
            };
            ensure!(
                current_evidence == admitted.participant_evidence.as_ref(),
                "participant evidence changed after admission"
            );
            ensure!(
                dependent_policies(&materialized.physical)? == admitted.dependent_policies,
                "dependent policy selection changed after admission"
            );
            ctx.checkpoint().await?;
            worker_dispatch_attempted=true;
            execution::execute(
                &self.program,
                invocation,
                materialized,
                &parent,
                admitted.request.controller_sha256.as_ref(),
                stop.clone(),
                self.gpu.clone(),
            )
            .await
        }
        .await;
        monitor_stop.cancel();
        monitor.await?;
        // Capture this invocation's cleanup state while it exclusively owns the
        // slot. A later run may close the process-wide gate during publication.
        let execution_gate_closed = self.gpu.is_closed();
        drop(permit);

        let mut incomplete_outputs = Vec::new();
        let mut published = Map::new();
        let pre_physics_cancelled = admitted.episode_plan.is_some()
            && !worker_dispatch_attempted
            && stop.cancellation.is_cancelled()
            && !stop.interruption.is_cancelled();
        let infrastructure_error = physical.as_ref().map_or_else(
            |error| {
                if pre_physics_cancelled {
                    None
                } else {
                    Some(error.to_string())
                }
            },
            |executed| executed.infrastructure_error.clone(),
        );
        if let Ok(executed) = &physical {
            if let Some(trials) = executed.recording["trials"].as_array() {
                let mut outputs = Vec::new();
                for trial in trials {
                    if let (Some(video), Some(frames)) =
                        (trial.get("videoSha256"), trial.get("frameTimeMapSha256"))
                    {
                        outputs.push(json!({"trialId":trial["trialId"],"video":{"sha256":video},"frameTimeMap":{"sha256":frames}}));
                    } else {
                        incomplete_outputs.push(format!(
                            "{} recording unavailable",
                            trial["trialId"].as_str().unwrap_or("trial")
                        ));
                    }
                }
                published.insert("trials".into(), json!(outputs));
            } else if let (Some(video), Some(frames)) = (
                executed.recording.get("videoSha256"),
                executed.recording.get("frameTimeMapSha256"),
            ) {
                published.insert("video".into(), json!({"sha256":video}));
                published.insert("frameTimeMap".into(), json!({"sha256":frames}));
            } else if executed.recording["status"] != "not_requested" {
                incomplete_outputs.push("same-invocation recording unavailable".into());
            }
            if let Some(checkpoint) = &executed.trained_checkpoint {
                published.insert(
                    "checkpoint".into(),
                    json!({"sha256":checkpoint.sha256,"size":checkpoint.size}),
                );
            } else if matches!(&executed.mission,crate::active::MissionEvidence::Training(training) if training.observations.first().is_some_and(|o|o.checkpoint.is_some()))
            {
                incomplete_outputs.push("native checkpoint could not be frozen".into());
            }
            match read_log(&executed.worker_log).await {
                Ok((bytes, truncated)) => {
                    match retention::atomic(&parent.join(retention::LOG), &bytes).await {
                        Ok(()) => {
                            published.insert("workerLog".into(), json!({"truncated":truncated}));
                        }
                        Err(error) => incomplete_outputs
                            .push(format!("worker diagnostic capture unavailable: {error}")),
                    }
                }
                Err(error) => incomplete_outputs.push(format!("worker log unavailable: {error}")),
            }
        }
        // Controller identity and exact source pins remain explicit in the typed
        // report, not overloaded into Artifact's Artifact-ID-only lineage field.
        let replay = RunRequest {
            parent_report: admitted.request.parent_report,
            participants: admitted.request.participants.clone(),
            scenario: admitted.request.scenario.clone(),
            repository: admitted.inputs.project.repository.clone(),
            revision: format!("@{}", admitted.inputs.project.revision.as_str()),
            controller: admitted.request.controller,
            controller_sha256: admitted.request.controller_sha256.clone(),
            expected_runtime: Some(facts.expectation()),
        };
        let controller = admitted
            .request
            .controller
            .zip(admitted.request.controller_sha256.as_ref())
            .map(|(artifact, sha256)| json!({"artifact":artifact,"sha256":sha256}));
        let report = json!({
            "format":"https://veoveo.ai/formats/simulation-run", "taskId":task, "invocationId":invocation,
            "inputs":report_inputs, "selection":report_selection, "controller":controller,
            "sourcePlan":admitted.episode_plan,
            "inputVerification":{"fullSourceClosureVerified":full_source_verified},
            "workerDispatchAttempted":worker_dispatch_attempted,
            "prePhysicsOutcome":if pre_physics_cancelled {Some("cancelled")}else{None},
            "participants":admitted.request.participants, "participantEvidence":admitted.participant_evidence,
            "parentReport":admitted.parent_report, "dependentPolicies":admitted.dependent_policies,
            "executables":facts, "physical":physical.as_ref().ok(), "infrastructureError":infrastructure_error,
            "executionGateClosed":execution_gate_closed,
            "outputs":published, "incompleteOutputs":incomplete_outputs,
            "replay":{"tool":"sim__run","arguments":replay,"requiresCurrentInputGrants":true,"bitwiseGpuReplayQualified":false},
        });
        // Protected, atomic actual report bytes exist before any network
        // publication. A stopped Task's revoked grant is never kept for retries.
        retention::atomic(
            &parent.join(retention::READY),
            &serde_json::to_vec_pretty(&report)?,
        )
        .await?;
        if ctx.stopping() {
            return Err(TaskStop::Stopping.into());
        }
        match ctx.checkpoint().await {
            Err(TaskStop::Cancelled) => return Ok(TaskTransition::Cancelled),
            Err(error) => return Err(error.into()),
            Ok(()) => {}
        }
        let access = Access {
            task,
            labels: ctx.task().owner.data_labels.clone(),
        };
        let retained = retention::publish(
            &parent,
            &access,
            &artifacts,
            || async {
                ctx.checkpoint().await?;
                Ok(access.clone())
            },
            tokio::time::Instant::now() + Duration::from_secs(120),
        )
        .await;
        let retained = match retained {
            Ok(retained) => retained,
            Err(error) => {
                if matches!(ctx.checkpoint().await, Err(TaskStop::Cancelled)) {
                    return Ok(TaskTransition::Cancelled);
                }
                return Err(error.context(
                    "evidence publication remains pending in protected invocation scratch",
                ));
            }
        };
        let report_uri = retained.product.report_uri.clone();
        let cleanup_error = retained.cleanup_error.clone();
        if execution_gate_closed {
            let mut failure = TaskFailure::new(
                "simulation_cleanup_unconfirmed",
                "Worker leader cleanup could not be established; execution is disabled until native restart",
            );
            failure.details = Some(json!({"report":report_uri}));
            return Ok(TaskTransition::Failed(failure));
        }
        // Normal publication precedes settlement. Cancelled evidence instead uses
        // the authenticated cancel call, never the revoked originating Task grant.
        if ctx.stopping() {
            return Err(TaskStop::Stopping.into());
        }
        if stop.cancellation.is_cancelled() {
            return Ok(TaskTransition::Cancelled);
        }
        match ctx.checkpoint().await {
            Ok(()) => {}
            Err(TaskStop::Cancelled) => return Ok(TaskTransition::Cancelled),
            Err(error) => return Err(error.into()),
        }
        if infrastructure_error.is_some() || retained.incomplete || cleanup_error.is_some() {
            let mut failure = TaskFailure::new(
                "simulation_infrastructure_failed",
                "Simulation could not finish with complete retained evidence",
            );
            failure.details = Some(json!({"report":report_uri,"cleanupError":cleanup_error}));
            return Ok(TaskTransition::Failed(failure));
        }
        if physical
            .as_ref()
            .is_ok_and(|executed| executed.mission.status() != MissionStatus::Completed)
        {
            let mut failure =
                TaskFailure::new("mission_failed", "The physical mission did not complete");
            failure.details = Some(json!({"report":report_uri}));
            return Ok(TaskTransition::Failed(failure));
        }
        let product = Product::new(
            &ArtifactResource::artifact(retained.product.report),
            retained.product,
        )?;
        Ok(mcp_task_completion(
            "Simulation report retained",
            task_result::<RunRequest>(&product)
                .map_err(|error| anyhow::anyhow!(error.message.to_string()))?,
        )?)
    }

    /// No physics, source read, control or saved credential participates here.
    pub(crate) async fn retain_cancelled(
        &self,
        query: OwnerTaskQuery,
        task: TaskId,
        caller: HubClient,
    ) -> Result<()> {
        let first = query
            .get(task)
            .await?
            .ok_or(retention::AuthorityUnavailable)?;
        if !cancelled_candidate(&first) {
            return Ok(());
        }
        let parent = self.root.join(task.to_string());
        // A queued or GPU-waiting Task has no invocation directory. Do not wait.
        if !parent.try_exists()? {
            return Ok(());
        }
        let access = Access {
            task,
            labels: first.owner.data_labels.clone(),
        };
        let until = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            let current = query
                .get(task)
                .await?
                .ok_or(retention::AuthorityUnavailable)?;
            if !cancelled_candidate(&current) {
                return Ok(());
            }
            if let Some(report) = retention::ready(&parent, task).await? {
                if !retention::stopped(&report) {
                    return Ok(());
                }
                let uploader = ArtifactUpload(ArtifactClient::new(caller, self.http.clone()));
                let retained = retention::publish(
                    &parent,
                    &access,
                    &uploader,
                    || async {
                        let current = query
                            .get(task)
                            .await?
                            .ok_or(retention::AuthorityUnavailable)?;
                        if !cancelled_candidate(&current) {
                            return Err(retention::AuthorityUnavailable.into());
                        }
                        Ok(Access {
                            task,
                            labels: current.owner.data_labels.clone(),
                        })
                    },
                    until,
                )
                .await?;
                if retained.cleanup_error.is_some() {
                    tracing::warn!(
                        phase = "cancelled-evidence-cleanup",
                        "retained output scratch cleanup is incomplete"
                    );
                }
                tracing::info!(%task, report = %retained.product.report, "cancelled simulation evidence retained with current request authority");
                return Ok(());
            }
            // Work writes READY before settling. No READY on a terminal Task
            // means no captured stopped invocation (including queued cancellation).
            if current.is_terminal() {
                return Ok(());
            }
            if tokio::time::Instant::now() >= until {
                return Err(CancelledRetentionPending.into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn cancelled_candidate(task: &TaskSnapshot) -> bool {
    cancelled_invocation(
        task.task_type.clone(),
        task.started_at.is_some(),
        task.cancel_requested_at.is_some(),
        task.status,
    )
}

fn cancelled_invocation(
    kind: TaskTypeName,
    started: bool,
    cancellation_requested: bool,
    status: CoreStatus,
) -> bool {
    kind == RUN && started && (cancellation_requested || status == CoreStatus::Cancelled)
}

async fn read_log(path: &std::path::Path) -> Result<(Vec<u8>, bool)> {
    use tokio::io::AsyncReadExt as _;
    const LIMIT: usize = 16 * 1024 * 1024;
    let mut file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    let truncated = bytes.len() > LIMIT;
    bytes.truncate(LIMIT);
    Ok((bytes, truncated))
}

pub(crate) fn release_scratch(parent: &std::path::Path) -> Result<()> {
    fn writable_directories(path: &std::path::Path) -> Result<()> {
        let metadata = std::fs::symlink_metadata(path)?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
            }
            for entry in std::fs::read_dir(path)? {
                writable_directories(&entry?.path())?;
            }
        }
        Ok(())
    }
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        if retention::keep(&entry.file_name()) {
            continue;
        }
        let path = entry.path();
        writable_directories(&path)?;
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub(crate) fn output_name(task: TaskId, kind: &str) -> Result<ArtifactName> {
    let extension = match kind {
        "report" | "recording" => "json",
        "worker-log" => "txt",
        "semantic" => "redb",
        "video" => "mp4",
        "frame-map" => "jsonl",
        "checkpoint" => "pt",
        "trial-0000-video" | "trial-0001-video" | "trial-0002-video" | "trial-0003-video" => "mp4",
        "trial-0000-frame-map"
        | "trial-0001-frame-map"
        | "trial-0002-frame-map"
        | "trial-0003-frame-map" => "jsonl",
        _ => anyhow::bail!("unknown simulation output kind"),
    };
    Ok(ArtifactName::parse(format!(
        "simulation-{task}-{kind}.{extension}"
    ))?)
}

fn dependent_policies(
    spec: &crate::admission::PhysicalSpec,
) -> Result<Vec<crate::admission::SourceEpisodePolicy>> {
    match spec {
        crate::admission::PhysicalSpec::Episode(spec) => spec
            .policies
            .iter()
            .map(|policy| {
                Ok(crate::admission::SourceEpisodePolicy {
                    field: policy.field.clone(),
                    artifact: policy.artifact.parse()?,
                    sha256: crate::api::Digest::try_from(policy.sha256.clone())
                        .map_err(anyhow::Error::msg)?,
                    format: policy.format.clone(),
                })
            })
            .collect(),
        _ => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_and_unrelated_terminal_tasks_do_not_wait_or_publish() {
        assert!(!cancelled_invocation(
            RUN,
            false,
            true,
            CoreStatus::Cancelled
        ));
        assert!(!cancelled_invocation(
            RUN,
            true,
            false,
            CoreStatus::Succeeded
        ));
        assert!(!cancelled_invocation(RUN, true, false, CoreStatus::Failed));
        assert!(!cancelled_invocation(
            TaskTypeName::from_static("another.task"),
            true,
            true,
            CoreStatus::Cancelled
        ));
        assert!(cancelled_invocation(RUN, true, true, CoreStatus::Running));
        assert!(cancelled_invocation(
            RUN,
            true,
            false,
            CoreStatus::Cancelled
        ));
        // A completed report racing an already requested cancel remains eligible
        // for immutable receipt retrieval; the report is never rewritten.
        assert!(cancelled_invocation(RUN, true, true, CoreStatus::Succeeded));
    }

    #[test]
    fn retained_outputs_have_exact_native_filename_extensions() {
        let id = "019a5b30-0000-7000-8000-000000000001";
        let task = veoveo_task::parse_task_id(id).unwrap();
        for (kind, extension) in [
            ("report", "json"),
            ("worker-log", "txt"),
            ("semantic", "redb"),
            ("video", "mp4"),
            ("frame-map", "jsonl"),
            ("checkpoint", "pt"),
        ] {
            assert_eq!(
                output_name(task, kind).unwrap().as_str(),
                format!("simulation-{id}-{kind}.{extension}")
            );
        }
        assert!(output_name(task, "unknown").is_err());
    }

    #[test]
    #[cfg(unix)]
    fn scratch_cleanup_preserves_fence_and_does_not_follow_worker_links() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let parent = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        std::fs::write(external.path().join("keep"), b"untouched").unwrap();
        let input = parent.path().join("worker/inputs");
        std::fs::create_dir_all(&input).unwrap();
        std::fs::write(input.join("scene.usda"), b"fixture").unwrap();
        std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o555)).unwrap();
        symlink(external.path(), parent.path().join("worker/redirect")).unwrap();
        release_scratch(parent.path()).unwrap();
        assert!(parent.path().is_dir());
        assert_eq!(std::fs::read_dir(parent.path()).unwrap().count(), 0);
        assert_eq!(
            std::fs::read(external.path().join("keep")).unwrap(),
            b"untouched"
        );
    }
}
