//! Finite owner-scoped Task work. Domain history is native Axionomy; outputs use Artifact.
use crate::{
    InvocationId, MissionStatus,
    admission::{Inputs, Reader},
    api::{RunCompleted, RunRequest},
    execution::{self, Program, StopSignals},
    facts::RuntimeFacts,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, json};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::{
    HubProfileId,
    client::HubClient,
    definition::Product,
    durable_tasks::{TaskContext, TaskStop, mcp_task_completion},
    hosting::task_result,
};
use veoveo_mcp_artifact::{
    client::{ArtifactClient, UploadBody},
    contract::{
        ArtifactId, ArtifactLabels, ArtifactMetadataMap, ArtifactName, ArtifactResource,
        DerivedFrom, IdempotencyKey, MediaType, ObjectSize,
    },
};
use veoveo_task::{TaskFailure, TaskTransition};
use veoveo_types::{ResourceAddress, TaskId, TaskTypeName};

pub const RUN: TaskTypeName = TaskTypeName::from_static("sim.run");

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
}

pub struct Work {
    pub hub: url::Url,
    pub http: reqwest::Client,
    pub program: Program,
    pub root: PathBuf,
    pub facts: Arc<RuntimeFacts>,
    /// Per-process bounded prototype execution, not a new placement scheduler.
    pub gpu: Arc<Semaphore>,
}

impl Work {
    pub async fn admit(
        &self,
        request: RunRequest,
        caller: HubClient,
        profile: HubProfileId,
    ) -> Result<Admitted> {
        if self.gpu.is_closed() {
            return Err(ExecutionUnavailable.into());
        }
        self.facts.admit(request.expected_runtime.as_ref())?;
        let root = tempfile::tempdir_in(&self.root)?;
        let materialized = Reader::new(self.hub.clone(), self.http.clone(), caller, profile)
            .materialize(&request, root.path(), None)
            .await?;
        let files = crate::source::read(&materialized.mission_package)?;
        axionomy_engine::source::build(&files)?;
        Ok(Admitted {
            request,
            inputs: materialized.inputs,
        })
    }

    pub async fn run(self: Arc<Self>, ctx: TaskContext) -> Result<TaskTransition> {
        ensure!(ctx.task().task_type == RUN, "unknown simulation Task type");
        ensure!(
            ctx.task().recovery_class == veoveo_task::RecoveryClass::InterruptedIndeterminate,
            "physical work cannot use resumable recovery"
        );
        let admitted: Admitted = serde_json::from_value(ctx.task().request.clone())?;
        self.facts
            .admit(admitted.request.expected_runtime.as_ref())?;
        let task = ctx.task_id();
        let caller = ctx.client()?;
        let profile = HubProfileId::parse(ctx.task().owner.surface.as_str())?;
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
        let artifacts = ArtifactClient::new(caller.clone(), self.http.clone());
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
        let physical = async {
            let materialized =
                Reader::new(self.hub.clone(), self.http.clone(), caller.clone(), profile)
                    .materialize(&admitted.request, &source_root, Some(&admitted.inputs))
                    .await?;
            ctx.checkpoint().await?;
            execution::execute(
                &self.program,
                invocation,
                materialized,
                &parent,
                &admitted.request.controller_sha256,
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

        let mut members = Vec::new();
        let mut incomplete_outputs = Vec::new();
        let mut published = Map::new();
        let mut infrastructure_error = physical.as_ref().err().map(ToString::to_string);
        if let Ok(executed) = &physical {
            infrastructure_error = executed.infrastructure_error.clone();
            let sources = [admitted.request.controller].into_iter().collect();
            match upload(
                &artifacts,
                &ctx,
                "semantic",
                "application/octet-stream",
                executed.semantic_snapshot.clone(),
                sources,
            )
            .await
            {
                Ok(id) => {
                    members.push(id);
                    published.insert(
                        "semanticSnapshot".into(),
                        json!({"artifact":id,"sha256":executed.semantic_snapshot_sha256}),
                    );
                }
                Err(error) => incomplete_outputs
                    .push(format!("semantic snapshot publication failed: {error}")),
            }
            // Diagnostics are optional evidence: an unreadable log must not hide
            // the available semantic export and typed execution report.
            match read_log(&executed.worker_log).await {
                Ok((log_bytes, truncated)) => match upload(
                    &artifacts,
                    &ctx,
                    "worker-log",
                    "text/plain",
                    log_bytes,
                    BTreeSet::new(),
                )
                .await
                {
                    Ok(id) => {
                        members.push(id);
                        published.insert(
                            "workerLog".into(),
                            json!({"artifact":id,"truncated":truncated}),
                        );
                    }
                    Err(error) => {
                        incomplete_outputs.push(format!("worker log publication failed: {error}"))
                    }
                },
                Err(error) => incomplete_outputs.push(format!("worker log unavailable: {error}")),
            }
        }
        // Controller identity and exact source pins remain explicit in the typed
        // report, not overloaded into Artifact's Artifact-ID-only lineage field.
        let mission_outcome = physical
            .as_ref()
            .map_or("unavailable".to_owned(), |executed| {
                format!("{:?}", executed.mission.status).to_lowercase()
            });
        let replay = RunRequest {
            repository: admitted.inputs.project.repository.clone(),
            revision: format!("@{}", admitted.inputs.project.revision.as_str()),
            controller: admitted.request.controller,
            controller_sha256: admitted.request.controller_sha256.clone(),
            expected_runtime: Some(self.facts.expectation()),
        };
        let report = json!({
            "format":"https://veoveo.ai/formats/simulation-run", "taskId":task, "invocationId":invocation,
            "inputs":admitted.inputs, "controller":{"artifact":admitted.request.controller,"sha256":admitted.request.controller_sha256},
            "executables":*self.facts, "physical":physical.as_ref().ok(), "infrastructureError":infrastructure_error,
            "executionGateClosed":execution_gate_closed,
            "outputs":published, "incompleteOutputs":incomplete_outputs,
            "replay":{"tool":"sim__run","arguments":replay,"requiresCurrentInputGrants":true,"bitwiseGpuReplayQualified":false},
        });
        let derived = members
            .iter()
            .copied()
            .chain([admitted.request.controller])
            .collect();
        let report_id = upload(
            &artifacts,
            &ctx,
            "report",
            "application/json",
            serde_json::to_vec_pretty(&report)?,
            derived,
        )
        .await
        .context("publishing final simulation report; earlier members may be retained")?;
        let report_uri = ArtifactResource::artifact(report_id).to_uri()?;
        // Discard local evidence only after confirmed leader reap and final
        // publication. A failed
        // publication leaves the diagnostic tail available for inspection.
        // Retain the empty parent as the existing non-redispatch fence.
        let cleanup_error = if incomplete_outputs.is_empty() && !execution_gate_closed {
            tokio::task::spawn_blocking(move || release_scratch(&parent))
                .await?
                .err()
                .map(|error| error.to_string())
        } else {
            // Retain any unpublished member for diagnosis rather than discard
            // the only local semantic snapshot or diagnostic evidence.
            None
        };
        if let Some(error) = &cleanup_error {
            tracing::warn!(task = %task, %error, "simulation scratch cleanup failed after report publication");
        }
        // Report publication precedes terminal settlement, including active-run
        // cancellation. Owner-authorized Task reads return the report-name locator.
        if execution_gate_closed {
            let mut failure = TaskFailure::new(
                "simulation_cleanup_unconfirmed",
                "Worker leader cleanup could not be established; execution is disabled until native restart",
            );
            failure.details = Some(json!({"report":report_uri}));
            return Ok(TaskTransition::Failed(failure));
        }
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
        if infrastructure_error.is_some()
            || !incomplete_outputs.is_empty()
            || cleanup_error.is_some()
        {
            let mut failure = TaskFailure::new(
                "simulation_infrastructure_failed",
                "Simulation could not finish with complete retained evidence",
            );
            failure.details = Some(json!({"report":report_uri,"cleanupError":cleanup_error}));
            return Ok(TaskTransition::Failed(failure));
        }
        if physical
            .as_ref()
            .is_ok_and(|executed| executed.mission.status != MissionStatus::Completed)
        {
            let mut failure =
                TaskFailure::new("mission_failed", "The physical mission did not complete");
            failure.details = Some(json!({"report":report_uri}));
            return Ok(TaskTransition::Failed(failure));
        }
        let product = Product::new(
            &ArtifactResource::artifact(report_id),
            RunCompleted {
                report: report_id,
                report_uri,
                members,
                mission_outcome,
            },
        )?;
        Ok(mcp_task_completion(
            "Simulation report retained",
            task_result::<RunRequest>(&product)
                .map_err(|error| anyhow::anyhow!(error.message.to_string()))?,
        )?)
    }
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

fn release_scratch(parent: &std::path::Path) -> Result<()> {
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

async fn upload(
    artifacts: &ArtifactClient,
    ctx: &TaskContext,
    kind: &str,
    media_type: &str,
    bytes: Vec<u8>,
    derived: BTreeSet<ArtifactId>,
) -> Result<ArtifactId> {
    let task: TaskId = ctx.task_id();
    let metadata = ArtifactMetadataMap::new(serde_json::from_value(
        json!({"kind":"simulation","product":kind,"robot":"go2","mission":"visit-stations","taskId":task.to_string()}),
    )?)?;
    let record = artifacts
        .upload(
            output_name(task, kind)?,
            MediaType::parse(media_type)?,
            UploadBody::bytes(bytes),
        )
        .max_size(ObjectSize::new(128 * 1024 * 1024)?)
        .labels(ArtifactLabels::new(ctx.task().owner.data_labels.clone())?)
        .metadata(metadata)
        .derived_from(DerivedFrom::new(derived)?)
        .idempotency_key(IdempotencyKey::parse(format!("sim:{task}:{kind}"))?)
        .await?;
    Ok(record.artifact_id)
}

pub(crate) fn output_name(task: TaskId, kind: &str) -> Result<ArtifactName> {
    let extension = match kind {
        "report" => "json",
        "worker-log" => "txt",
        "semantic" => "redb",
        _ => anyhow::bail!("unknown simulation output kind"),
    };
    Ok(ArtifactName::parse(format!(
        "simulation-{task}-{kind}.{extension}"
    ))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_outputs_have_exact_native_filename_extensions() {
        let id = "019a5b30-0000-7000-8000-000000000001";
        let task = veoveo_task::parse_task_id(id).unwrap();
        for (kind, extension) in [
            ("report", "json"),
            ("worker-log", "txt"),
            ("semantic", "redb"),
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
