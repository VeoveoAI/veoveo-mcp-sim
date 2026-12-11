//! Finite owner-scoped Task work. Domain history is native Axionomy; outputs use Artifact.
use crate::retention::{self, Access, ArtifactUpload};
use anyhow::{Result, ensure};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Semaphore;
use veoveo_hub_sdk::{client::HubClient, durable_tasks::TaskContext};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactName};
use veoveo_task::{OwnerTaskQuery, TaskSnapshot, TaskStatus as CoreStatus, TaskTransition};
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

pub struct Work {
    pub hub: url::Url,
    pub http: reqwest::Client,
    pub wall_timeout: Duration,
    pub root: PathBuf,
    pub nexus_gpu: Arc<Semaphore>,
    pub(crate) browser_kernel: Option<crate::api::Digest>,
    pub(crate) app_origin: Option<String>,
    pub(crate) live: Arc<crate::nexus::live::LiveRuns>,
}

impl Work {
    pub(crate) fn browser_url(&self, run: TaskId) -> Option<String> {
        self.browser_kernel.as_ref()?;
        Some(format!(
            "{}/execute/{run}",
            self.app_origin.as_deref()?.trim_end_matches('/')
        ))
    }

    pub async fn run(self: Arc<Self>, ctx: TaskContext) -> Result<TaskTransition> {
        ensure!(ctx.task().task_type == RUN, "unknown simulation Task type");
        ensure!(
            ctx.task().recovery_class == veoveo_task::RecoveryClass::InterruptedIndeterminate,
            "physical work cannot use resumable recovery"
        );
        crate::nexus::run(&self, ctx).await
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
