//! Runs the Nexus backend under the same durable Task and Artifact entry points.
use super::{InputDigests, fork, physics, verify};
use crate::{
    admission::digest,
    api::{NexusRunRequest, RunCall},
    relationships::{self, ParentRun},
    retention::{self, Access, ArtifactUpload},
    work::{ExecutionUnavailable, Work},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::{
    definition::Product,
    durable_tasks::{TaskContext, TaskStop, mcp_task_completion},
    hosting::task_result,
};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactResource};
use veoveo_task::{TaskFailure, TaskTransition};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Admitted {
    pub nexus: AdmittedNexus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AdmittedNexus {
    pub request: NexusRunRequest,
    pub input: InputDigests,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<ParentRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<fork::Binding>,
}

pub(crate) async fn run(work: &Work, ctx: TaskContext) -> Result<TaskTransition> {
    let Admitted { nexus } = serde_json::from_value(ctx.task().request.clone())?;
    anyhow::ensure!(
        nexus.request.parent_report == nexus.parent_report.as_ref().map(|parent| parent.artifact),
        "the admitted parent report binding differs"
    );
    anyhow::ensure!(
        nexus.request.fork_point.as_deref() == nexus.fork.as_ref().map(|fork| fork.point.as_str()),
        "the admitted native fork point differs"
    );
    let task = ctx.task_id();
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

    let permit = loop {
        ctx.checkpoint().await?;
        tokio::select! {
            permit = work.nexus_gpu.clone().acquire_owned() => break permit.map_err(|_| ExecutionUnavailable)?,
            () = tokio::time::sleep(Duration::from_millis(250)) => {},
        }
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
        let limit = work.program.wall_timeout;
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
        .watch_completion(&ctx, work.program.wall_timeout + Duration::from_secs(180));
    let result = {
        let store_path = store_path.clone();
        let stop = stop.clone();
        let live = work.live.clone();
        let starting_move = nexus.request.fork_move.clone();
        tokio::task::spawn_blocking(move || {
            let lease = live.start(task)?;
            physics::run_with_parent(
                verified,
                task,
                &store_path,
                &stop,
                Some(lease),
                parent_evidence,
                starting_move,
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
    let mut continuation_id = None;
    match result {
        Ok(recording) => {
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
            tracing::warn!(%error, "Nexus simulation failed");
            infrastructure_error = Some("Nexus physical execution failed");
        }
    }
    let mut report = json!({
        "format":"https://veoveo.ai/formats/simulation-run",
        "taskId":task,
        "invocationId":task.as_uuid(),
        "backend":"nexus",
        "executables":{"axionomyRevision":crate::facts::AXIONOMY_REVISION},
        "nexusStopped":true,
        "executionGateClosed":false,
        "inputDigests":nexus.input,
        "physical":physical,
        "infrastructureError":infrastructure_error,
        "outputs":outputs,
        "incompleteOutputs":[]
    });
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
        tokio::time::Instant::now() + Duration::from_secs(120),
    )
    .await?;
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
