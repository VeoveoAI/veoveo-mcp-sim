//! Runs the Nexus backend under the same durable Task and Artifact entry points.
use super::{InputDigests, browser, fork, live::RunLease, physics, verify};
use crate::{
    admission::digest,
    api::{
        Digest, NativeSourceReceipt, RunCall, RunExecution,
        live::{BackgroundFailure, ForkFailure},
    },
    relationships::{self, ParentRun},
    retention::{self, Access, ArtifactUpload},
    work::{ExecutionUnavailable, Work},
};
use anyhow::{Context, Result};
use futures::{StreamExt as _, stream::FuturesUnordered};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{future::poll_fn, path::Path, sync::Arc, time::Duration};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::{
    definition::Product,
    durable_tasks::{TaskContext, TaskStop, mcp_task_completion},
    hosting::task_result,
};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactResource};
use veoveo_task::{TaskFailure, TaskSnapshot, TaskStatus, TaskTransition};
use veoveo_types::{ResourceUri, TaskId};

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
    pub(super) script: super::script::Admission,
    pub(super) world: super::world::Admission,
    #[serde(default, skip_serializing_if = "super::visuals::Sources::is_empty")]
    pub(super) visual_sources: super::visuals::Sources,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<ParentRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<fork::Binding>,
}

impl AdmittedNexus {
    pub(crate) fn check_interpretation(&self) -> Result<()> {
        anyhow::ensure!(
            self.script.digest()? == self.input.script
                && self.world.meaning()? == self.input.world
                && self.script.models.len() == self.input.vehicles.len()
                && self.script.visuals.len() == self.input.visuals.len()
                && self.script.setup.len().checked_add(1) == Some(self.input.setup_data.len()),
            "the retained interpretation differs from its admission token"
        );
        Ok(())
    }
    pub(super) fn matches_models(&self, replay: &crate::api::replay::Replay) -> bool {
        let observed = replay.vehicles.iter().flat_map(|vehicle| {
            vehicle.parts.iter().filter_map(move |part| {
                part.visual
                    .as_ref()
                    .map(|visual| (&vehicle.entity, &part.link, &visual.sha256))
            })
        });
        serde_json::to_value(&self.input).is_ok_and(|input| replay.matches_input(&input))
            && self.script.models.len() == replay.vehicles.len()
            && self
                .script
                .models
                .iter()
                .zip(&replay.vehicles)
                .all(|(model, vehicle)| model.entity == vehicle.entity)
            && self
                .script
                .visuals
                .iter()
                .zip(&self.input.visuals)
                .map(|(slot, digest)| (&slot.entity, &slot.link, digest))
                .eq(observed)
    }
    pub(crate) fn matches_report(&self, document: &serde_json::Value) -> Result<bool> {
        Ok(
            document["inputDigests"] == serde_json::to_value(&self.input)?
                && document["parentReport"] == serde_json::to_value(&self.parent_report)?
                && document["forkOrigin"] == serde_json::to_value(&self.fork)?
                && execution(document)? == self.request.execution,
        )
    }
    pub(crate) fn definition_source(&self) -> Result<NativeSourceReceipt> {
        self.world.definition_source()
    }
    pub(crate) async fn reauthorize_interpretation(
        &self,
        hub: url::Url,
        caller: veoveo_hub_sdk::client::HubClient,
    ) -> Result<()> {
        self.check_interpretation()?;
        let reader = super::fetch::Reader::new(hub, caller)
            .context(crate::history::EvidenceFailure::Indeterminate)?;
        anyhow::ensure!(
            self.script.script.modules.len() == self.script.modules.len(),
            "retained module count differs"
        );
        for pin in &self.script.script.modules {
            let source = self
                .script
                .modules
                .get(&pin.import_path)
                .context("retained module source unavailable")?;
            anyhow::ensure!(
                pin.identity == reader.lore_url(&source.contributor)?.as_str()
                    && pin.revision == source.contributor.revision.as_str()
                    && pin.digest == source.digest,
                "retained module pin differs"
            );
        }
        // Reopen each exact native source once. A model's slot also binds the
        // public SHA-256 of the actual compiled bytes, independent of the
        // SHA-384 receipt for its logical/contributing source.
        let mut receipts: Vec<(&NativeSourceReceipt, Option<&Digest>)> = Vec::new();
        receipts.extend(
            self.script
                .scenario
                .iter()
                .map(|source| (source, Some(&self.input.scenario))),
        );
        receipts.extend(self.script.modules.values().map(|source| (source, None)));
        receipts.extend(
            self.script
                .setup
                .iter()
                .zip(&self.input.setup_data)
                .filter_map(|(source, digest)| {
                    source.as_ref().map(|source| (source, Some(digest)))
                }),
        );
        receipts.extend(
            self.script
                .models
                .iter()
                .zip(&self.input.vehicles)
                .filter_map(|(model, digest)| {
                    model.source.as_ref().map(|source| (source, Some(digest)))
                }),
        );
        receipts.extend(
            self.script
                .visuals
                .iter()
                .zip(&self.input.visuals)
                .filter_map(|(visual, digest)| {
                    visual.source.as_ref().map(|source| (source, Some(digest)))
                }),
        );
        receipts.extend(self.world.receipts().map(|source| (source, None)));
        receipts.push((
            &self.world.economy,
            Some(
                self.input
                    .setup_data
                    .last()
                    .context("missing native economy digest")?,
            ),
        ));
        reauthorize_sources(&reader, receipts).await
    }
}

struct SourceRead<'a> {
    receipt: &'a NativeSourceReceipt,
    expected: Vec<&'a Digest>,
}

const MAX_SOURCE_READS: usize = 4;

async fn reauthorize_sources(
    reader: &super::fetch::Reader,
    receipts: Vec<(&NativeSourceReceipt, Option<&Digest>)>,
) -> Result<()> {
    let mut reads: Vec<SourceRead<'_>> = Vec::new();
    for (receipt, expected) in receipts {
        anyhow::ensure!(
            receipt.bytes <= super::economy::MAX_PACKAGE_BYTES,
            "retained source size exceeds its bound"
        );
        let read = if let Some(index) = reads.iter().position(|read| read.receipt == receipt) {
            &mut reads[index]
        } else {
            reads.push(SourceRead {
                receipt,
                expected: Vec::new(),
            });
            reads.last_mut().expect("new source read")
        };
        read.expected.extend(expected);
    }

    let mut pending = reads.into_iter().peekable();
    let mut active = FuturesUnordered::new();
    let mut reserved = 0;
    loop {
        while active.len() < MAX_SOURCE_READS {
            let Some(read) = pending.peek() else {
                break;
            };
            let bytes = read.receipt.bytes;
            if bytes > super::economy::MAX_PACKAGE_BYTES - reserved {
                break;
            }
            reserved += bytes;
            active.push(read_source(
                reader,
                pending.next().expect("pending source read"),
            ));
        }
        let Some(result) = active.next().await else {
            break;
        };
        reserved -= result?;
    }
    Ok(())
}

async fn read_source(reader: &super::fetch::Reader, read: SourceRead<'_>) -> Result<usize> {
    let receipt = read.receipt;
    let source = reader
        .get_lore(&receipt.logical, &receipt.logical.path, receipt.bytes)
        .await?;
    anyhow::ensure!(
        source.receipt(receipt.logical.clone())? == *receipt,
        "retained interpretation source changed"
    );
    let digest = source.digest();
    anyhow::ensure!(
        read.expected
            .into_iter()
            .all(|expected| expected == &digest),
        "retained source bytes differ from the bound input"
    );
    Ok(receipt.bytes)
}

pub(super) const RETENTION_PENDING: &str = "simulation_retention_pending";
pub(super) const PUBLICATION_WINDOW: Duration = Duration::from_secs(120);
const CHECKPOINT_INTERVAL: Duration = Duration::from_millis(250);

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
        && nexus.matches_report(report)?)
}

pub(super) fn execution(report: &serde_json::Value) -> Result<RunExecution> {
    report
        .get("execution")
        .map_or(Ok(RunExecution::Background), |placement| {
            Ok(serde_json::from_value(placement.clone())?)
        })
}

fn failed_mission(
    report: ResourceUri,
    fork_failure: Option<ForkFailure>,
    background_failure: Option<BackgroundFailure>,
) -> TaskFailure {
    let mut details = json!({"report":report});
    let message = if let Some(failure) = fork_failure {
        details["forkFailure"] = json!(failure);
        failure.to_string()
    } else if let Some(failure) = background_failure {
        details["backgroundFailure"] = json!(failure);
        failure.to_string()
    } else {
        "The physical mission did not complete with its evidence".into()
    };
    let mut failure = TaskFailure::new("mission_failed", message);
    failure.details = Some(details);
    failure
}

fn background_device_failure(
    execution: RunExecution,
    error: &anyhow::Error,
) -> Option<BackgroundFailure> {
    if execution != RunExecution::Background {
        return None;
    }
    error.downcast_ref::<BackgroundFailure>().copied()
}

fn retention_pending(task: TaskId, background_failure: Option<BackgroundFailure>) -> TaskFailure {
    let mut failure = TaskFailure::new(
        RETENTION_PENDING,
        "The simulation stopped and report publication can be retried",
    );
    let mut details = json!({"run": task});
    if let Some(diagnostic) = background_failure {
        details["backgroundFailure"] = json!(diagnostic);
    }
    failure.details = Some(details);
    failure
}

async fn prepare_run<T, Checkpoint>(
    execution: RunExecution,
    gpu: &Arc<Semaphore>,
    lease: RunLease,
    cancelled: &CancellationToken,
    checkpoint: impl Fn() -> Checkpoint,
    authorize: impl Future<Output = Result<T>>,
) -> Result<(RunLease, Option<OwnedSemaphorePermit>, T)>
where
    Checkpoint: Future<Output = Result<(), TaskStop>>,
{
    let permit = if execution == RunExecution::Background {
        let acquire = gpu.clone().acquire_owned();
        tokio::pin!(acquire);
        let queued = poll_fn(|cx| {
            let slot = acquire.as_mut().poll(cx);
            lease.set_waiting_for_gpu(slot.is_pending());
            slot
        });
        tokio::pin!(queued);
        let permit = loop {
            tokio::select! {
                biased;
                () = cancelled.cancelled() => {
                    checkpoint().await?;
                    return Err(TaskStop::Cancelled.into());
                }
                slot = &mut queued => break slot.map_err(|_| ExecutionUnavailable)?,
                () = tokio::time::sleep(CHECKPOINT_INTERVAL) => checkpoint().await?,
            }
        };
        Some(permit)
    } else {
        None
    };
    checkpoint().await?;
    let verified = tokio::select! {
        biased;
        () = cancelled.cancelled() => {
            checkpoint().await?;
            return Err(TaskStop::Cancelled.into());
        }
        verified = authorize => verified?,
    };
    Ok((lease, permit, verified))
}

async fn verify_parent(
    nexus: &AdmittedNexus,
    ctx: &TaskContext,
    client: &ArtifactClient,
) -> Result<Option<fork::Evidence>> {
    let Some(binding) = &nexus.fork else {
        relationships::reauthorize(nexus.parent_report.as_ref(), client).await?;
        return Ok(None);
    };
    let source = super::live::owned_run(ctx.runtime(), &ctx.task().owner, binding.parent_task)
        .await
        .map_err(|_| relationships::ParentUnavailable)?;
    anyhow::ensure!(
        super::retained_scenario(source, &nexus.input).is_some(),
        relationships::ParentUnavailable
    );
    let parent = nexus
        .parent_report
        .as_ref()
        .context("missing admitted parent report")?;
    let report = crate::runs::inspect_report(parent.artifact, client)
        .await
        .map_err(|_| relationships::ParentUnavailable)?;
    anyhow::ensure!(
        report.sha256 == parent.sha256,
        relationships::ParentUnavailable
    );
    anyhow::ensure!(
        binding.tick == 0 || execution(&report.document)? == nexus.request.execution,
        "a stepped fork needs the parent's execution location; use Run again to choose another location"
    );
    let evidence = fork::read(&report, binding.parent_task, &binding.point, client).await?;
    anyhow::ensure!(
        &evidence.binding == binding,
        "the retained fork point differs from admission"
    );
    Ok(Some(evidence))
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
    let browser_kernel = if execution == RunExecution::Browser {
        Some(
            work.browser_kernel
                .clone()
                .context("browser execution is unavailable on this service")?,
        )
    } else {
        None
    };
    let mut lease = work.live.start_at(task, execution)?;
    let browser_connection = if let Some(kernel) = browser_kernel {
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
        Some((socket, kernel))
    } else {
        None
    };
    let (lease, permit, (client, verified, parent_evidence)) = prepare_run(
        execution,
        &work.nexus_gpu,
        lease,
        &ctx.cancellation_token(),
        || ctx.checkpoint(),
        async {
            let caller = ctx.client()?;
            let client = ArtifactClient::new(caller.clone(), work.http.clone());
            let parent = verify_parent(&nexus, &ctx, &client).await?;
            nexus.check_interpretation()?;
            let verified = verify(work.hub.clone(), caller, &nexus.request, &nexus.input).await?;
            Ok((client, verified, parent))
        },
    )
    .await?;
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
                    () = tokio::time::sleep(CHECKPOINT_INTERVAL) => {},
                }
            }
        })
    };
    work.live
        .watch_completion(&ctx, work.wall_timeout + Duration::from_secs(180));
    let result = {
        let store_path = store_path.clone();
        let stop = stop.clone();
        let starting_move = nexus.request.fork_move.clone();
        tokio::task::spawn_blocking(move || {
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
    let mut fork_failure = None;
    let mut background_failure = None;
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
            physical = Some(physical_report(&recording, &digest(&native), outcome)?);
        }
        Err(error) => {
            fork_failure = error.downcast_ref::<ForkFailure>().copied();
            background_failure = background_device_failure(execution, &error);
            if let Some(failure) = fork_failure {
                tracing::warn!(?failure, "Stepped fork refused before physical execution");
            } else if let Some(failure) = background_failure {
                tracing::warn!(?failure, "Background device request failed");
            } else if execution == RunExecution::Browser {
                browser_failure = error.downcast_ref::<browser::Failure>().copied();
                tracing::warn!(?browser_failure, "Browser simulation failed");
            } else {
                tracing::warn!(%error, "Nexus simulation failed");
            }
            infrastructure_error = Some(if fork_failure.is_some() {
                "Incompatible fork continuation"
            } else if background_failure.is_some() {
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
        "executables":crate::facts::nexus_executables()?,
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
    if let Some(diagnostic) = fork_failure {
        report["forkFailure"] = json!(diagnostic);
    }
    if let Some(diagnostic) = background_failure {
        report["backgroundFailure"] = json!(diagnostic);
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
            return Ok(TaskTransition::Failed(retention_pending(
                task,
                background_failure,
            )));
        }
        Err(error) => return Err(error),
    };
    drop(executing_page);
    if retained.incomplete || outcome != "completed" {
        return Ok(TaskTransition::Failed(failed_mission(
            retained.product.report_uri,
            fork_failure,
            background_failure,
        )));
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

// Share the physical report serialization between the Task and native qualification.
pub(super) fn physical_report(
    recording: &physics::Recording,
    snapshot: &Digest,
    outcome: &str,
) -> Result<serde_json::Value> {
    let mut physical = json!({
        "mission":{"status":outcome,"lastTick":recording.frames.last().map(|frame| frame.tick),
            "observations":recording.observations,"point":recording.native_head},
        "semanticSnapshotSha256":snapshot
    });
    if let Some(economy) = &recording.native_economy {
        physical["mission"]["nativeEconomy"] = serde_json::to_value(economy)?;
        if !recording.native_moves.is_empty() {
            physical["mission"]["nativeMoves"] = serde_json::to_value(&recording.native_moves)?;
        }
    }
    Ok(physical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::live::RerouteVehicle, nexus::live::LiveRuns};
    use std::{
        pin::Pin,
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
        task::Poll,
    };

    const TEST_LIMIT: Duration = Duration::from_secs(5);

    // Synthetic native Lore transport. Hold actual authorized HTTP responses
    // at independently controlled gates, without sleeping or simulating reads.
    #[derive(Default)]
    struct ReadWindowStats {
        active: usize,
        bytes: usize,
        peak_active: usize,
        peak_bytes: usize,
    }

    struct SourceFixture {
        reader: super::super::fetch::Reader,
        receipts: Vec<NativeSourceReceipt>,
        digests: Vec<Digest>,
        gates: Arc<Vec<Semaphore>>,
        arrivals: tokio::sync::mpsc::UnboundedReceiver<usize>,
        stats: Arc<std::sync::Mutex<ReadWindowStats>>,
        failure: Arc<std::sync::Mutex<Option<(usize, axum::http::StatusCode)>>>,
        server: tokio::task::JoinHandle<()>,
    }

    impl Drop for SourceFixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    impl SourceFixture {
        async fn start(sizes: &[usize], denied: Option<usize>) -> Self {
            use axum::{
                Router,
                body::Bytes,
                extract::Path as RoutePath,
                http::{HeaderMap, StatusCode, header},
                response::IntoResponse as _,
                routing::get,
            };
            use veoveo_hub_sdk::client::{HubClient, StaticBearer};

            veoveo_hub_sdk::tls::install().unwrap();
            let repository = "ab".repeat(16);
            let revision = "cd".repeat(32);
            let bodies = Arc::new(
                sizes
                    .iter()
                    .enumerate()
                    .map(|(index, size)| Bytes::from(vec![u8::try_from(index).unwrap(); *size]))
                    .collect::<Vec<_>>(),
            );
            let receipts = bodies
                .iter()
                .enumerate()
                .map(|(index, bytes)| {
                    let logical = crate::api::SourceIdentity {
                        repository: repository.clone().try_into().unwrap(),
                        revision: revision.clone().try_into().unwrap(),
                        path: index.to_string(),
                    };
                    NativeSourceReceipt {
                        logical: logical.clone(),
                        contributor: logical,
                        digest: super::super::fetch::sha384(bytes),
                        bytes: bytes.len(),
                    }
                })
                .collect();
            let digests = bodies.iter().map(|bytes| digest(bytes)).collect();
            let gates = Arc::new(sizes.iter().map(|_| Semaphore::new(0)).collect::<Vec<_>>());
            let stats = Arc::new(std::sync::Mutex::new(ReadWindowStats::default()));
            let failure = Arc::new(std::sync::Mutex::new(
                denied.map(|slot| (slot, StatusCode::FORBIDDEN)),
            ));
            let (entered, arrivals) = tokio::sync::mpsc::unbounded_channel();
            let app = Router::new().route(
                "/lore/repositories/{repository}/files/{revision}/{slot}",
                get({
                    let gates = gates.clone();
                    let stats = stats.clone();
                    let failure = failure.clone();
                    move |RoutePath((repo, pin, slot)): RoutePath<(String, String, usize)>,
                          headers: HeaderMap| {
                        let repository = repository.clone();
                        let revision = revision.clone();
                        let gates = gates.clone();
                        let stats = stats.clone();
                        let entered = entered.clone();
                        let bodies = bodies.clone();
                        let failure = failure.clone();
                        async move {
                            assert_eq!(repo, repository);
                            assert_eq!(pin, format!("@{revision}"));
                            assert_eq!(headers[header::AUTHORIZATION], "Bearer fixture-caller");
                            let body = bodies[slot].clone();
                            {
                                let mut stats = stats.lock().unwrap();
                                stats.active += 1;
                                stats.bytes += body.len();
                                stats.peak_active = stats.peak_active.max(stats.active);
                                stats.peak_bytes = stats.peak_bytes.max(stats.bytes);
                            }
                            entered.send(slot).unwrap();
                            gates[slot].acquire().await.unwrap().forget();
                            {
                                let mut stats = stats.lock().unwrap();
                                stats.active -= 1;
                                stats.bytes -= body.len();
                            }
                            if let Some((failed_slot, status)) = *failure.lock().unwrap()
                                && failed_slot == slot
                            {
                                return status.into_response();
                            }
                            (
                                [
                                    (
                                        header::CONTENT_LOCATION,
                                        format!("/lore/repositories/{repo}/files/{pin}/{slot}"),
                                    ),
                                    (header::HeaderName::from_static("lore-revision"), revision),
                                ],
                                body,
                            )
                                .into_response()
                        }
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let hub =
                url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
            let caller = HubClient::new(
                hub.join("mcp/testing").unwrap(),
                reqwest::Client::new(),
                StaticBearer::new("fixture-caller"),
            );
            let reader = super::super::fetch::Reader::new(hub, caller).unwrap();
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            Self {
                reader,
                receipts,
                digests,
                gates,
                arrivals,
                stats,
                failure,
                server,
            }
        }

        fn release(&self, slot: usize) {
            self.gates[slot].add_permits(1);
        }
    }

    #[tokio::test]
    async fn retained_sources_overlap_with_both_count_and_byte_limits() {
        let maximum = super::super::economy::MAX_PACKAGE_BYTES;
        let mut fixture =
            SourceFixture::start(&[maximum / 2, maximum / 4, maximum / 4, 1, 1, 1, 1], None).await;
        let mut receipts = fixture
            .receipts
            .iter()
            .zip(&fixture.digests)
            .map(|(receipt, digest)| (receipt, Some(digest)))
            .collect::<Vec<_>>();
        // Identical slot receipts are read once, even when some bind a
        // public digest and other uses bind just the native receipt.
        receipts.push((&fixture.receipts[0], None));
        receipts.push((&fixture.receipts[0], Some(&fixture.digests[0])));
        let gates = &fixture.gates;
        let arrivals = &mut fixture.arrivals;
        let stats = &fixture.stats;
        let (result, ()) = tokio::time::timeout(TEST_LIMIT, async {
            tokio::join!(reauthorize_sources(&fixture.reader, receipts), async {
                let mut initial = Vec::new();
                for _ in 0..3 {
                    initial.push(arrivals.recv().await.unwrap());
                }
                initial.sort_unstable();
                assert_eq!(initial, [0, 1, 2]);
                assert_eq!(stats.lock().unwrap().bytes, maximum);
                // Read 0 stays held across three other actual complete
                // source checks. Refill the window as each finishes.
                gates[1].add_permits(1);
                let mut next = [
                    arrivals.recv().await.unwrap(),
                    arrivals.recv().await.unwrap(),
                ];
                next.sort_unstable();
                assert_eq!(next, [3, 4]);
                gates[2].add_permits(1);
                assert_eq!(arrivals.recv().await.unwrap(), 5);
                gates[3].add_permits(1);
                assert_eq!(arrivals.recv().await.unwrap(), 6);
                for slot in [0, 4, 5, 6] {
                    gates[slot].add_permits(1);
                }
            })
        })
        .await
        .expect("three later source checks and all seven distinct reads complete");
        result.unwrap();
        assert!(arrivals.try_recv().is_err());
        let stats = stats.lock().unwrap();
        assert_eq!(stats.peak_active, MAX_SOURCE_READS);
        assert_eq!(stats.peak_bytes, maximum);
        assert_eq!(stats.active, 0);
        assert_eq!(stats.bytes, 0);
    }

    #[tokio::test]
    async fn retained_sources_refuse_denial_and_mismatched_duplicate_slot() {
        let mut fixture = SourceFixture::start(&[2, 2], None).await;
        fixture.release(0);
        let error = tokio::time::timeout(
            TEST_LIMIT,
            reauthorize_sources(
                &fixture.reader,
                vec![
                    (&fixture.receipts[0], Some(&fixture.digests[0])),
                    (&fixture.receipts[0], Some(&fixture.digests[1])),
                ],
            ),
        )
        .await
        .expect("the identical source is read once")
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "retained source bytes differ from the bound input"
        );
        assert_eq!(fixture.arrivals.try_recv().unwrap(), 0);
        assert!(fixture.arrivals.try_recv().is_err());

        let mut different_contributor = fixture.receipts[0].clone();
        different_contributor.contributor.path = "different".into();
        let gates = &fixture.gates;
        let arrivals = &mut fixture.arrivals;
        let (result, ()) = tokio::time::timeout(TEST_LIMIT, async {
            tokio::join!(
                reauthorize_sources(
                    &fixture.reader,
                    vec![(&fixture.receipts[0], None), (&different_contributor, None)],
                ),
                async {
                    assert_eq!(arrivals.recv().await.unwrap(), 0);
                    assert_eq!(arrivals.recv().await.unwrap(), 0);
                    gates[0].add_permits(2);
                }
            )
        })
        .await
        .expect("different complete receipts have separate reads");
        assert_eq!(
            result.unwrap_err().to_string(),
            "retained interpretation source changed"
        );

        let mut oversized = fixture.receipts[0].clone();
        oversized.bytes = super::super::economy::MAX_PACKAGE_BYTES + 1;
        let error = reauthorize_sources(&fixture.reader, vec![(&oversized, None)])
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "retained source size exceeds its bound");
        assert!(arrivals.try_recv().is_err());

        let mut denied = SourceFixture::start(&[2, 2, 2, 2, 2], Some(1)).await;
        let gates = &denied.gates;
        let arrivals = &mut denied.arrivals;
        let (result, ()) = tokio::time::timeout(TEST_LIMIT, async {
            tokio::join!(
                reauthorize_sources(
                    &denied.reader,
                    denied
                        .receipts
                        .iter()
                        .map(|receipt| (receipt, None))
                        .collect(),
                ),
                async {
                    let mut first = Vec::new();
                    for _ in 0..MAX_SOURCE_READS {
                        first.push(arrivals.recv().await.unwrap());
                    }
                    first.sort_unstable();
                    assert_eq!(first, [0, 1, 2, 3]);
                    // No successful source check can free capacity for slot 4.
                    gates[1].add_permits(1);
                }
            )
        })
        .await
        .expect("a denial ends the pass even with other reads held");
        assert_eq!(
            result.unwrap_err().to_string(),
            "simulation input is unavailable or unreadable"
        );
        assert!(arrivals.try_recv().is_err());
    }

    #[tokio::test]
    async fn retained_source_authorization_distinguishes_unavailable_from_interruption() {
        use crate::history::EvidenceFailure;
        use axum::http::StatusCode;

        let mut fixture = SourceFixture::start(&[2], None).await;
        for (status, expected) in [
            (StatusCode::FORBIDDEN, EvidenceFailure::Unavailable),
            (
                StatusCode::SERVICE_UNAVAILABLE,
                EvidenceFailure::Indeterminate,
            ),
        ] {
            *fixture.failure.lock().unwrap() = Some((0, status));
            fixture.release(0);
            let error = tokio::time::timeout(
                TEST_LIMIT,
                reauthorize_sources(&fixture.reader, vec![(&fixture.receipts[0], None)]),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert_eq!(EvidenceFailure::checked(&error), expected);
            assert_eq!(fixture.arrivals.try_recv().unwrap(), 0);
            assert!(fixture.arrivals.try_recv().is_err());
        }
        *fixture.failure.lock().unwrap() = None;
        fixture.release(0);
        tokio::time::timeout(
            TEST_LIMIT,
            reauthorize_sources(&fixture.reader, vec![(&fixture.receipts[0], None)]),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(fixture.arrivals.try_recv().unwrap(), 0);
        assert!(fixture.arrivals.try_recv().is_err());
    }

    #[test]
    fn incompatible_fork_keeps_the_authorized_failed_report_link_and_diagnostic() {
        let report =
            ResourceUri::new("artifact://artifacts/00000000-0000-0000-0000-000000000001").unwrap();
        let failure = failed_mission(
            report.clone(),
            Some(ForkFailure::IncompatibleContinuation),
            None,
        );
        assert_eq!(failure.code, "mission_failed");
        assert!(failure.message.contains("choose Run again"));
        assert_eq!(
            failure.details,
            Some(json!({"report":report,"forkFailure":"incompatibleContinuation"}))
        );
        assert_eq!(
            failed_mission(report.clone(), None, None).details,
            Some(json!({"report":report}))
        );
    }

    #[test]
    fn unavailable_background_device_is_distinct_from_other_execution_failures() {
        let reason = BackgroundFailure::DeviceUnavailable;
        let device = anyhow::Error::new(reason);
        assert_eq!(
            background_device_failure(RunExecution::Background, &device),
            Some(reason)
        );
        assert_eq!(
            background_device_failure(RunExecution::Browser, &device),
            None
        );
        for error in [
            anyhow::anyhow!("device unavailable"),
            anyhow::Error::new(ForkFailure::IncompatibleContinuation),
        ] {
            assert_eq!(
                background_device_failure(RunExecution::Background, &error),
                None
            );
        }
        let task = TaskId::new();
        let pending = retention_pending(task, Some(reason));
        assert_eq!(pending.code, RETENTION_PENDING);
        assert_eq!(
            pending.details,
            Some(json!({"run":task,"backgroundFailure":"deviceUnavailable"}))
        );
        assert_eq!(
            retention_pending(task, None).details,
            Some(json!({"run":task}))
        );
    }

    #[tokio::test]
    #[ignore = "run explicitly on Linux with no GPU or software WebGPU adapter"]
    async fn background_without_a_device_classifies_the_real_webgpu_request() {
        let error = physics::request_background_device()
            .await
            .err()
            .expect("test requires the raw KHAL WebGPU device request to fail");
        let diagnostic = background_device_failure(RunExecution::Background, &error.into());
        assert_eq!(diagnostic, Some(BackgroundFailure::DeviceUnavailable));
        let report =
            ResourceUri::new("artifact://artifacts/00000000-0000-0000-0000-000000000001").unwrap();
        let failure = failed_mission(report.clone(), None, diagnostic);
        assert_eq!(failure.code, "mission_failed");
        assert_eq!(
            failure.message,
            "The server has no compatible WebGPU device for background simulation."
        );
        assert_eq!(
            failure.details,
            Some(json!({"report":report,"backgroundFailure":"deviceUnavailable"}))
        );
    }

    async fn assert_pending(mut future: Pin<&mut impl Future>) {
        assert!(poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx).is_pending())).await);
    }

    #[tokio::test]
    async fn background_reads_the_current_source_only_after_acquiring_its_slot() {
        use axum::{Router, http::HeaderMap, response::IntoResponse, routing::get};
        use veoveo_hub_sdk::client::{HubClient, StaticBearer};

        veoveo_hub_sdk::tls::install().unwrap();
        let allowed = Arc::new(AtomicBool::new(true));
        let reads = Arc::new(AtomicUsize::new(0));
        let scenario = include_str!("../../../../examples/nexus-delivery/delivery.rhai");
        let app = Router::new().route(
            "/delivery.rhai",
            get({
                let allowed = allowed.clone();
                let reads = reads.clone();
                move |headers: HeaderMap| {
                    let allowed = allowed.clone();
                    let reads = reads.clone();
                    async move {
                        reads.fetch_add(1, Ordering::Relaxed);
                        let caller = headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok());
                        if caller == Some("Bearer fixture-caller")
                            && allowed.load(Ordering::Relaxed)
                        {
                            scenario.into_response()
                        } else {
                            axum::http::StatusCode::FORBIDDEN.into_response()
                        }
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let hub = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let source = hub.join("delivery.rhai").unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("fixture-caller"),
        );
        let input = super::super::fetch::Reader::new(hub.clone(), caller.clone())
            .unwrap()
            .get(source.clone(), 128 * 1024)
            .await
            .unwrap();
        assert_eq!(input.bytes, scenario.as_bytes());
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        let request = RunCall {
            scenario_url: Some(source.to_string()),
            execution: RunExecution::Background,
            parent_report: None,
            fork_point: None,
            fork_move: None,
        };
        let digests = InputDigests {
            scenario: input.digest(),
            script: super::super::fetch::sha384(b"script fixture"),
            world: super::super::world::fixture::meaning(),
            vehicles: Vec::new(),
            setup_data: Vec::new(),
            visuals: Vec::new(),
            ground: None,
        };
        drop(input);

        let gpu = Arc::new(Semaphore::new(1));
        let held = gpu.clone().acquire_owned().await.unwrap();
        let runs = Arc::new(LiveRuns::default());
        let run = TaskId::new();
        let lease = runs.start(run).unwrap();
        let cancellation = CancellationToken::new();
        let mut waiting = std::pin::pin!(prepare_run(
            RunExecution::Background,
            &gpu,
            lease,
            &cancellation,
            || std::future::ready(Ok(())),
            async {
                assert_eq!(gpu.available_permits(), 0);
                assert!(!runs.waiting_for_gpu(run));
                verify(hub, caller, &request, &digests).await
            },
        ));
        assert_pending(waiting.as_mut()).await;
        assert!(runs.waiting_for_gpu(run));
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        let refused = tokio::time::timeout(
            TEST_LIMIT,
            runs.enqueue(RerouteVehicle {
                run,
                command_id: uuid::Uuid::new_v4(),
                entity: "rover".into(),
                destination_xz_m: [3.0, 4.0],
            }),
        )
        .await
        .expect("a waiting run refuses commands immediately")
        .unwrap_err();
        assert!(refused.message.contains("run is not advancing"));
        allowed.store(false, Ordering::Relaxed);
        drop(held);

        let error = tokio::time::timeout(TEST_LIMIT, waiting)
            .await
            .unwrap()
            .err()
            .expect("source access was withdrawn");
        assert_eq!(
            error.to_string(),
            "simulation input is unavailable or unreadable"
        );
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        assert!(!runs.waiting_for_gpu(run));
        assert!(runs.window_ticks(run).is_none());
        assert!(runs.start(run).is_ok(), "refusal releases the live lease");
        assert_eq!(gpu.available_permits(), 1);
        server.abort();
    }

    #[tokio::test]
    async fn gpu_waiters_keep_fifo_order_through_checkpoints_and_release_on_cancellation() {
        let gpu = Arc::new(Semaphore::new(1));
        let held = gpu.clone().acquire_owned().await.unwrap();
        let runs = Arc::new(LiveRuns::default());
        let first_id = TaskId::new();
        let cancelled_id = TaskId::new();
        let last_id = TaskId::new();
        let stopped = CancellationToken::new();
        let live = CancellationToken::new();
        let checked = tokio::sync::Notify::new();
        let mut first = std::pin::pin!(prepare_run(
            RunExecution::Background,
            &gpu,
            runs.start(first_id).unwrap(),
            &live,
            || {
                checked.notify_one();
                std::future::ready(Ok(()))
            },
            std::future::ready(Ok(())),
        ));
        let mut cancelled = std::pin::pin!(prepare_run(
            RunExecution::Background,
            &gpu,
            runs.start(cancelled_id).unwrap(),
            &stopped,
            || std::future::ready(Ok(())),
            async { Err::<(), _>(anyhow::anyhow!("a cancelled waiter cannot verify inputs")) },
        ));
        let mut last = std::pin::pin!(prepare_run(
            RunExecution::Background,
            &gpu,
            runs.start(last_id).unwrap(),
            &live,
            || std::future::ready(Ok(())),
            std::future::ready(Ok(())),
        ));
        assert_pending(first.as_mut()).await;
        assert_pending(cancelled.as_mut()).await;
        assert_pending(last.as_mut()).await;
        assert!(
            [first_id, cancelled_id, last_id]
                .into_iter()
                .all(|run| runs.waiting_for_gpu(run))
        );
        stopped.cancel();
        let error = tokio::time::timeout(TEST_LIMIT, cancelled)
            .await
            .unwrap()
            .err()
            .expect("cancellation stops the waiter");
        assert!(matches!(
            error.downcast_ref::<TaskStop>(),
            Some(TaskStop::Cancelled)
        ));
        assert!(runs.start(cancelled_id).is_ok());

        tokio::time::timeout(TEST_LIMIT, async {
            tokio::select! {
                _ = &mut first => panic!("the occupied slot cannot be acquired"),
                () = checked.notified() => {},
            }
        })
        .await
        .unwrap();
        assert!(runs.waiting_for_gpu(first_id));
        drop(held);
        let first = tokio::time::timeout(TEST_LIMIT, first)
            .await
            .unwrap()
            .unwrap();
        assert!(!runs.waiting_for_gpu(first_id));
        assert_pending(last.as_mut()).await;
        drop(first);
        let last = tokio::time::timeout(TEST_LIMIT, last)
            .await
            .unwrap()
            .unwrap();
        assert!(!runs.waiting_for_gpu(last_id));
        drop(last);
        assert_eq!(gpu.available_permits(), 1);
    }

    #[tokio::test]
    async fn attached_browser_prepares_independently_of_the_background_slot() {
        let gpu = Arc::new(Semaphore::new(1));
        let _held = gpu.clone().acquire_owned().await.unwrap();
        let runs = Arc::new(LiveRuns::default());
        let run = TaskId::new();
        let lease = runs.start_at(run, RunExecution::Browser).unwrap();
        let cancellation = CancellationToken::new();
        let preparation = prepare_run(
            RunExecution::Browser,
            &gpu,
            lease,
            &cancellation,
            || std::future::ready(Ok(())),
            async {
                assert!(!runs.waiting_for_gpu(run));
                Ok(())
            },
        );
        let (_lease, permit, ()) = tokio::time::timeout(TEST_LIMIT, preparation)
            .await
            .unwrap()
            .unwrap();
        assert!(permit.is_none());
        assert_eq!(gpu.available_permits(), 0);
        assert!(runs.window_ticks(run).is_none());
    }

    #[test]
    fn stopped_report_must_match_the_original_admitted_evidence() {
        let task = TaskId::new();
        let (_, script) =
            super::super::script::fixture("fn scenario(){#{} } fn qualifies(d,s,n){false}");
        let (_, world, _) =
            super::super::world::fixture::build(&[super::super::world::fixture::rover("fixture")]);
        let input = json!({"scenario":digest(b"scenario"),"script":script.digest().unwrap(),"world":world.meaning().unwrap(),"vehicles":[digest(b"model")],"setupData":[]});
        let nexus = serde_json::from_value(json!({
            "request":{"scenarioUrl":"https://scenario.example/delivery.rhai"},
            "input":input,"script":script,"world":world,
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
