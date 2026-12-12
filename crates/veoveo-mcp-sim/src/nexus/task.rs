//! Runs the Nexus backend under the same durable Task and Artifact entry points.
use super::{InputDigests, browser, fork, physics, verify};
use crate::{
    admission::digest,
    api::{RunCall, RunExecution},
    relationships::{self, ParentRun},
    retention::{self, Access, ArtifactUpload},
    work::{ExecutionUnavailable, Work},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, time::Duration};
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::{
    definition::Product,
    durable_tasks::{TaskContext, TaskStop, mcp_task_completion},
    hosting::task_result,
};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactResource};
use veoveo_task::{TaskFailure, TaskSnapshot, TaskStatus, TaskTransition};
use veoveo_types::TaskId;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Admitted {
    pub nexus: AdmittedNexus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdmittedNexus {
    pub request: RunCall,
    pub input: InputDigests,
    #[serde(default, skip_serializing_if = "super::visuals::Sources::is_empty")]
    pub(super) visual_sources: super::visuals::Sources,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<ParentRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<fork::Binding>,
}

pub(super) const RETENTION_PENDING: &str = "simulation_retention_pending";
pub(super) const PUBLICATION_WINDOW: Duration = Duration::from_secs(120);

/// Binds only protected stopped evidence to an already owner-authorized Task.
pub(super) async fn retry_ready(parent: &Path, task: &TaskSnapshot) -> Result<bool> {
    if task.status != TaskStatus::Failed
        || !task.error.as_ref().is_some_and(|failure| {
            matches!(failure.code.as_str(), RETENTION_PENDING | "task_error")
        })
    {
        return Ok(false);
    }
    let Admitted { nexus } = serde_json::from_value(task.request.clone())?;
    let Some(report) = retention::ready(parent, task.task_id).await? else {
        return Ok(false);
    };
    stopped_report_matches(&report, task.task_id, &nexus)
}

fn stopped_report_matches(
    report: &serde_json::Value,
    task: TaskId,
    nexus: &AdmittedNexus,
) -> Result<bool> {
    Ok(report["backend"] == "nexus"
        && retention::stopped(report)
        && report["invocationId"] == json!(task.as_uuid())
        && report["inputDigests"] == serde_json::to_value(&nexus.input)?
        && execution(report)? == nexus.request.execution
        && report["parentReport"] == serde_json::to_value(&nexus.parent_report)?
        && report["forkOrigin"] == serde_json::to_value(&nexus.fork)?)
}

pub(super) fn execution(report: &serde_json::Value) -> Result<RunExecution> {
    report
        .get("execution")
        .map_or(Ok(RunExecution::Background), |placement| {
            Ok(serde_json::from_value(placement.clone())?)
        })
}

pub(crate) async fn run(work: &Work, ctx: TaskContext) -> Result<TaskTransition> {
    let Admitted { nexus } = serde_json::from_value(ctx.task().request.clone())?;
    if let Some(choice) = &nexus.request.fork_move {
        choice.set.parse::<axionomy_engine::CandidatesPath>()?;
    }
    anyhow::ensure!(
        nexus.request.parent_report == nexus.parent_report.as_ref().map(|parent| parent.artifact),
        "the admitted parent report binding differs"
    );
    anyhow::ensure!(
        nexus.request.fork_point.as_deref() == nexus.fork.as_ref().map(|fork| fork.point.as_str()),
        "the admitted native fork point differs"
    );
    let task = ctx.task_id();
    let execution = nexus.request.execution;
    let mut browser_lease = None;
    let mut browser_connection = None;
    if execution == RunExecution::Browser {
        let kernel = work
            .browser_kernel
            .clone()
            .context("browser execution is unavailable on this service")?;
        let mut lease = work.live.start_at(task, execution)?;
        let wait = lease
            .browser
            .take()
            .context("missing browser attachment slot")?;
        let socket = tokio::select! {
            result = tokio::time::timeout(browser::ATTACH_TIMEOUT, wait) => match result {
                Ok(Ok(socket)) => socket,
                failed => {
                    let code = if failed.is_err() {
                        browser::Code::Timeout
                    } else {
                        browser::Code::Disconnected
                    };
                    let diagnostic = browser::Failure::new(browser::Phase::Attach, code, None);
                    let mut failure = TaskFailure::new(
                        "browser_attachment_timeout", "The executing browser did not attach",
                    );
                    failure.details = Some(json!({"browserFailure":diagnostic}));
                    return Ok(TaskTransition::Failed(failure));
                }
            },
            () = ctx.cancelled() => {
                ctx.checkpoint().await?;
                return Ok(TaskTransition::Cancelled);
            }
        };
        browser_lease = Some(lease);
        browser_connection = Some((socket, kernel));
    }
    let caller = ctx.client()?;
    let client = ArtifactClient::new(caller.clone(), work.http.clone());
    let verified = tokio::select! {
        loaded = async {
            relationships::reauthorize(nexus.parent_report.as_ref(), &client).await?;
            verify(work.hub.clone(), caller, &nexus.request, &nexus.input).await
        } => loaded?,
        () = ctx.cancelled() => {
            ctx.checkpoint().await?;
            return Ok(TaskTransition::Cancelled);
        }
    };

    let permit = if execution == RunExecution::Background {
        Some(loop {
            ctx.checkpoint().await?;
            tokio::select! {
                permit = work.nexus_gpu.clone().acquire_owned() => break permit.map_err(|_| ExecutionUnavailable)?,
                () = tokio::time::sleep(Duration::from_millis(250)) => {},
            }
        })
    } else {
        None
    };
    relationships::reauthorize(nexus.parent_report.as_ref(), &client).await?;
    let parent_evidence = if let Some(binding) = &nexus.fork {
        let source = super::live::owned_run(ctx.runtime(), &ctx.task().owner, binding.parent_task)
            .await
            .map_err(|_| relationships::ParentUnavailable)?;
        anyhow::ensure!(
            source.is_terminal() && super::saved_scenario(source.request, &nexus.input).is_some(),
            relationships::ParentUnavailable
        );
        let parent = nexus
            .parent_report
            .as_ref()
            .context("missing admitted parent report")?;
        let report = crate::runs::inspect_report(parent.artifact, &client)
            .await
            .map_err(|_| relationships::ParentUnavailable)?;
        anyhow::ensure!(
            report.sha256 == parent.sha256,
            relationships::ParentUnavailable
        );
        anyhow::ensure!(
            binding.tick == 0 || self::execution(&report.document)? == execution,
            "a stepped fork needs the parent's execution location; use Run again to choose another location"
        );
        let evidence = fork::read(&report, binding.parent_task, &binding.point, &client).await?;
        anyhow::ensure!(
            &evidence.binding == binding,
            "the retained fork point differs from admission"
        );
        Some(evidence)
    } else {
        None
    };
    ctx.checkpoint().await?;
    let parent = work.root.join(task.to_string());
    tokio::fs::create_dir(&parent)
        .await
        .context("creating a fresh Nexus invocation")?;
    let store_path = parent.join("semantic-export.redb");
    let stop = ctx.cancellation_token().child_token();
    let monitor_end = CancellationToken::new();
    let monitor = {
        let stop = stop.clone();
        let done = monitor_end.clone();
        let ctx = ctx.clone();
        let limit = work.wall_timeout;
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + limit;
            loop {
                if ctx.checkpoint().await.is_err() || tokio::time::Instant::now() >= deadline {
                    stop.cancel();
                    break;
                }
                tokio::select! {
                    () = done.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_millis(250)) => {},
                }
            }
        })
    };
    work.live
        .watch_completion(&ctx, work.wall_timeout + Duration::from_secs(180));
    let result = {
        let store_path = store_path.clone();
        let stop = stop.clone();
        let live = work.live.clone();
        let starting_move = nexus.request.fork_move.clone();
        tokio::task::spawn_blocking(move || {
            let lease = match browser_lease {
                Some(lease) => lease,
                None => live.start(task)?,
            };
            let browser = browser_connection
                .map(|(socket, kernel)| {
                    let mut session = browser::Session::new(task, socket, stop.clone());
                    let compatibility = session.compatibility(&kernel)?;
                    Ok::<_, anyhow::Error>((session, compatibility))
                })
                .transpose()?;
            physics::run_at(
                verified,
                task,
                &store_path,
                &stop,
                Some(lease),
                physics::Start {
                    parent: parent_evidence,
                    starting_move,
                    browser,
                },
            )
        })
        .await
    };
    monitor_end.cancel();
    monitor.await?;
    drop(permit);
    let result = result?;
    let mut outputs = json!({});
    let mut physical = None;
    let mut outcome = "infrastructure_failed";
    let mut infrastructure_error = None;
    let mut browser_failure = None;
    let mut continuation_id = None;
    let mut executing_page = None;
    match result {
        Ok((recording, browser)) => {
            executing_page = browser;
            continuation_id = recording.continuation_id.clone();
            let bytes = serde_json::to_vec(&recording)?;
            anyhow::ensure!(
                bytes.len() <= retention::NEXUS_RECORDING_LIMIT,
                "Nexus recording is too large"
            );
            retention::atomic(&parent.join(retention::NEXUS_RECORDING), &bytes).await?;
            outputs["recording"] = json!({"sha256":digest(&bytes),"size":bytes.len()});
            let native = retention::read(&store_path, 128 * 1024 * 1024).await?;
            outcome = recording.mission_outcome;
            if outcome == "cancelled" && !ctx.cancellation_token().is_cancelled() {
                outcome = "interrupted";
            }
            physical = Some(json!({
                "mission":{"status":outcome,"lastTick":recording.frames.last().map(|frame| frame.tick),
                    "deliveries":recording.deliveries,"point":recording.native_head},
                "semanticSnapshotSha256":digest(&native)
            }));
            if let (Some(physical), Some(economy)) = (&mut physical, &recording.native_economy) {
                physical["mission"]["nativeEconomy"] = serde_json::to_value(economy)?;
                if !recording.native_moves.is_empty() {
                    physical["mission"]["nativeMoves"] =
                        serde_json::to_value(&recording.native_moves)?;
                }
            }
        }
        Err(error) => {
            if execution == RunExecution::Browser {
                browser_failure = error.downcast_ref::<browser::Failure>().copied();
                tracing::warn!(?browser_failure, "Browser simulation failed");
            } else {
                tracing::warn!(%error, "Nexus simulation failed");
            }
            infrastructure_error = Some(if error.is::<physics::BackgroundGpuUnavailable>() {
                "Background WebGPU device unavailable"
            } else if execution == RunExecution::Browser {
                "Browser physical execution failed"
            } else {
                "Nexus physical execution failed"
            });
        }
    }
    let mut report = json!({
        "format":"https://veoveo.ai/formats/simulation-run",
        "taskId":task,
        "invocationId":task.as_uuid(),
        "backend":"nexus",
        "execution":execution,
        "executables":{"axionomyRevision":crate::facts::AXIONOMY_REVISION},
        "nexusStopped":true,
        "executionGateClosed":false,
        "inputDigests":nexus.input,
        "physical":physical,
        "infrastructureError":infrastructure_error,
        "outputs":outputs,
        "incompleteOutputs":[]
    });
    if let Some(diagnostic) = browser_failure {
        report["browserFailure"] = serde_json::to_value(diagnostic)?;
    }
    if let Some(parent) = &nexus.parent_report {
        report["parentReport"] = serde_json::to_value(parent)?;
    }
    if let Some(continuation) = continuation_id {
        report["executables"]["nexusContinuation"] = serde_json::to_value(continuation)?;
    }
    if let Some(binding) = &nexus.fork {
        report["forkOrigin"] = serde_json::to_value(binding)?;
    }
    retention::atomic(
        &parent.join(retention::READY),
        &serde_json::to_vec_pretty(&report)?,
    )
    .await?;
    match ctx.checkpoint().await {
        Err(TaskStop::Cancelled) => return Ok(TaskTransition::Cancelled),
        Err(error) => return Err(error.into()),
        Ok(()) => {}
    }
    let access = Access {
        task,
        labels: ctx.task().owner.data_labels.clone(),
    };
    let artifacts = ArtifactUpload(client);
    let retained = retention::publish(
        &parent,
        &access,
        &artifacts,
        || async {
            ctx.checkpoint().await?;
            Ok(access.clone())
        },
        tokio::time::Instant::now() + PUBLICATION_WINDOW,
    )
    .await;
    let retained = match retained {
        Ok(retained) => retained,
        Err(error) if error.is::<tokio::time::error::Elapsed>() => {
            ctx.checkpoint().await?;
            let mut failure = TaskFailure::new(
                RETENTION_PENDING,
                "The simulation stopped and report publication can be retried",
            );
            failure.details = Some(json!({"run": task}));
            return Ok(TaskTransition::Failed(failure));
        }
        Err(error) => return Err(error),
    };
    drop(executing_page);
    if retained.incomplete || outcome != "completed" {
        let mut failure = TaskFailure::new(
            "mission_failed",
            "The physical mission did not complete with its evidence",
        );
        failure.details = Some(json!({"report":retained.product.report_uri}));
        return Ok(TaskTransition::Failed(failure));
    }
    let product = Product::new(
        &ArtifactResource::artifact(retained.product.report),
        retained.product,
    )?;
    Ok(mcp_task_completion(
        "Simulation report retained",
        task_result::<RunCall>(&product)
            .map_err(|error| anyhow::anyhow!(error.message.to_string()))?,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_report_must_match_the_original_admitted_evidence() {
        let task = TaskId::new();
        let input =
            json!({"scenario": digest(b"scenario"), "vehicles":[digest(b"model")], "setupData":[]});
        let nexus = serde_json::from_value(json!({
            "request":{"scenarioUrl":"https://scenario.example/delivery.rhai"},
            "input":input,
        }))
        .unwrap();
        let report = json!({
            "backend":"nexus", "invocationId":task.as_uuid(),
            "nexusStopped":true, "executionGateClosed":false, "inputDigests":input,
        });
        assert!(stopped_report_matches(&report, task, &nexus).unwrap());
        assert!(!stopped_report_matches(&report, TaskId::new(), &nexus).unwrap());
        for (field, changed) in [
            ("nexusStopped", json!(false)),
            ("executionGateClosed", json!(true)),
            (
                "inputDigests",
                json!({"scenario":digest(b"another byte set")}),
            ),
            ("parentReport", json!({"sha256":digest(b"wrong parent")})),
            ("forkOrigin", json!({"point":"wrong point"})),
        ] {
            let mut wrong = report.clone();
            wrong[field] = changed;
            assert!(!stopped_report_matches(&wrong, task, &nexus).unwrap());
        }
    }
}
