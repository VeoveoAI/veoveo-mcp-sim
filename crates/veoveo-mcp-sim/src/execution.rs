//! The hosted Task's production semantic/physical loop.
use crate::{
    MissionStatus,
    active::{ActiveMission, MissionEvidence},
    admission::{self, Materialized, PhysicalSpec},
    contract::*,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};
use tokio_util::sync::CancellationToken;

const MAX_MESSAGE: usize = 128 * 1024;
const CANCEL_GRACE: Duration = Duration::from_secs(40);

#[derive(Debug, thiserror::Error)]
enum WaitStop {
    #[error("simulation cancellation requested")]
    Cancelled,
    #[error("simulation execution interrupted")]
    Interrupted,
    #[error("simulation wall-clock deadline exceeded")]
    Deadline,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub confine: PathBuf,
    pub python: PathBuf,
    pub runtime_root: PathBuf,
    pub wall_timeout: Duration,
}

#[derive(Clone, Default)]
pub struct StopSignals {
    pub cancellation: CancellationToken,
    pub interruption: CancellationToken,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionOutcome {
    Finished,
    Cancelled,
    Interrupted,
    InfrastructureFailed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Executed {
    pub mission: MissionEvidence,
    pub execution_outcome: ExecutionOutcome,
    pub infrastructure_error: Option<String>,
    pub cancellation_acknowledgement: Option<CancellationAcknowledgement>,
    pub worker_exit_success: Option<bool>,
    pub worker_cleanup: WorkerCleanup,
    /// No process scan or arbitrary-descendant termination is performed.
    pub worker_descendants_checked: bool,
    pub semantic_snapshot_sha256: crate::api::Digest,
    pub recording: serde_json::Value,
    pub trained_checkpoint: Option<CheckpointObservation>,
    #[serde(skip)]
    pub worker_log: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CancellationAcknowledgement {
    NoPendingRequest,
    MeasuredReply,
    DeadlineExceeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerCleanup {
    StdinClosedExited,
    OwnedChildKilled,
    LeaderReapUnconfirmed,
}

impl WorkerCleanup {
    pub fn confirmed(self) -> bool {
        self != Self::LeaderReapUnconfirmed
    }
}

#[derive(Clone, Copy)]
struct ShutdownLimits {
    write: Duration,
    grace: Duration,
    reap: Duration,
}
impl Default for ShutdownLimits {
    fn default() -> Self {
        Self {
            write: Duration::from_secs(1),
            grace: Duration::from_secs(15),
            reap: Duration::from_secs(5),
        }
    }
}

struct CleanupResult {
    outcome: WorkerCleanup,
    exit_success: Option<bool>,
    error: Option<String>,
}

/// Owns exactly the confine->exec Python leader, never a numeric process group.
struct OwnedWorker {
    child: Child,
    gpu: std::sync::Arc<tokio::sync::Semaphore>,
    reaped: bool,
}
impl OwnedWorker {
    fn unconfirmed(&self, error: String) -> CleanupResult {
        self.gpu.close();
        CleanupResult {
            outcome: WorkerCleanup::LeaderReapUnconfirmed,
            exit_success: None,
            error: Some(error),
        }
    }
    async fn shutdown(
        &mut self,
        mut input: ChildStdin,
        invocation: InvocationId,
        limits: ShutdownLimits,
    ) -> CleanupResult {
        let shutdown = WorkerInput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: invocation,
            command: WorkerCommand::Shutdown,
        };
        // EOF also releases a worker waiting for a command after READY. Always
        // close the pipe, including a failed or timed-out protocol write.
        let _ = tokio::time::timeout(limits.write, send(&mut input, &shutdown)).await;
        drop(input);
        match tokio::time::timeout(limits.grace, self.child.wait()).await {
            Ok(Ok(status)) => {
                self.reaped = true;
                return CleanupResult {
                    outcome: WorkerCleanup::StdinClosedExited,
                    exit_success: Some(status.success()),
                    error: None,
                };
            }
            Ok(Err(error)) => {
                return self.unconfirmed(format!("owned worker exit wait failed: {error}"));
            }
            Err(_) => {}
        }
        if let Err(error) = self.child.start_kill() {
            // A natural exit can race termination. Ask only our owned handle.
            if let Ok(Some(status)) = self.child.try_wait() {
                self.reaped = true;
                return CleanupResult {
                    outcome: WorkerCleanup::StdinClosedExited,
                    exit_success: Some(status.success()),
                    error: None,
                };
            }
            return self.unconfirmed(format!(
                "owned worker termination could not be established: {error}"
            ));
        }
        match tokio::time::timeout(limits.reap, self.child.wait()).await {
            Ok(Ok(status)) => {
                self.reaped = true;
                CleanupResult {
                    outcome: WorkerCleanup::OwnedChildKilled,
                    exit_success: Some(status.success()),
                    error: None,
                }
            }
            Ok(Err(error)) => self.unconfirmed(format!("owned worker reap failed: {error}")),
            Err(_) => self.unconfirmed("owned worker reap deadline exceeded".into()),
        }
    }
}
impl Drop for OwnedWorker {
    fn drop(&mut self) {
        if !self.reaped {
            // This also covers an aborted execution future. Child's configured
            // kill_on_drop is best effort; until reap is known, no more physics.
            self.gpu.close();
        }
    }
}

/// Returns bounded leader-cleanup facts. Unconfirmed cleanup retains an explicit
/// infrastructure outcome and forbids reading worker-writable inputs as final.
pub async fn execute(
    program: &Program,
    invocation: InvocationId,
    materialized: Materialized,
    job_parent: &Path,
    controller_digest: Option<&crate::api::Digest>,
    stop: StopSignals,
    gpu: std::sync::Arc<tokio::sync::Semaphore>,
) -> Result<Executed> {
    let source_files = crate::source::read(&materialized.mission_package)?;
    let store = axionomy_store::Store::open(job_parent.join("semantic.redb"))?;
    let mut mission = ActiveMission::create(
        &source_files,
        store,
        invocation,
        &materialized.physical,
        &materialized.inputs,
    )?;
    let child_job = job_parent.join("worker");
    let input_root = materialized.input_root.clone();
    ensure!(
        input_root.starts_with(&child_job),
        "physical inputs must be inside the private child subtree"
    );
    ensure!(
        program.confine.is_absolute()
            && program.python.starts_with("/usr/local/")
            && program.runtime_root.starts_with("/usr/local/"),
        "production programs must be trusted installed system inputs"
    );
    verify_inputs(&materialized, controller_digest)
        .await
        .map_err(|cause| anyhow::anyhow!("pre-launch input verification failed: {cause:#}"))?;
    for name in [
        "home",
        "tmp",
        "cache",
        "cache/warp",
        "cache/cuda",
        "cache/python",
    ] {
        tokio::fs::create_dir_all(child_job.join("scratch").join(name)).await?;
    }
    readonly_inputs(&input_root)?;
    let worker_log = job_parent.join("worker.stderr.log");
    let log = std::fs::File::create(&worker_log)?;
    let mut command = Command::new(&program.confine);
    command
        .arg("confine")
        .arg(&child_job)
        .arg("--gpu")
        .arg("--")
        .arg(&program.python)
        .args(["-m", "veoveo_runtime_sim"])
        .current_dir(&child_job)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("PYTHONPATH", &program.runtime_root)
        .env("PYTHONUNBUFFERED", "1")
        .env("HOME", child_job.join("scratch/home"))
        .env("TMPDIR", child_job.join("scratch/tmp"))
        .env("XDG_CACHE_HOME", child_job.join("scratch/cache"))
        .env("WARP_CACHE_PATH", child_job.join("scratch/cache/warp"))
        .env("CUDA_CACHE_PATH", child_job.join("scratch/cache/cuda"))
        .env(
            "PYTHONPYCACHEPREFIX",
            child_job.join("scratch/cache/python"),
        )
        .env("NVIDIA_VISIBLE_DEVICES", "all")
        .env("NVIDIA_DRIVER_CAPABILITIES", "all")
        .env("CUDA_VISIBLE_DEVICES", "0")
        .env("OMP_NUM_THREADS", "4")
        .env("OPENBLAS_NUM_THREADS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(log))
        .kill_on_drop(true);
    let child = command
        .spawn()
        .context("launching confined simulation worker")?;
    let mut worker = OwnedWorker {
        child,
        gpu,
        reaped: false,
    };
    let mut input = worker
        .child
        .stdin
        .take()
        .context("worker stdin unavailable")?;
    let mut output = BufReader::new(
        worker
            .child
            .stdout
            .take()
            .context("worker stdout unavailable")?,
    );
    let deadline = tokio::time::Instant::now() + program.wall_timeout;
    let physical = async {
        send_command(&mut input, &mission.initialize(), deadline, &stop).await?;
        let ready = receive(&mut output, deadline, &stop).await?;
        mission.ready(ready)?;
        while mission.report()?.status() == MissionStatus::Ready {
            check_stop(deadline, &stop)?;
            let Some(request) = mission.request(materialized.max_physics_steps_per_request)? else {break};
            send_command(&mut input, &request, deadline, &stop).await?;
            if let WorkerCommand::Navigate { sequence, waypoint, max_physics_steps } = request.command {
                tracing::info!(invocation = %invocation.0, sequence = sequence.0, waypoint = waypoint.as_str(), max_physics_steps,
                    "simulation navigation dispatched");
            }
            if let WorkerCommand::Control {sequence,ref action,max_physics_steps,..} = request.command {
                tracing::info!(invocation=%invocation.0,sequence=sequence.0,action,max_physics_steps,"simulation motion dispatched");
            }
            if matches!(request.command,WorkerCommand::Train {..}) {tracing::info!(invocation=%invocation.0,"simulation native training dispatched");}
            if let WorkerCommand::AdvancePairs { sequence,ref interval } = request.command {
                tracing::info!(invocation=%invocation.0, sequence=sequence.0,
                    start_physics_step=interval.start_physics_step, max_physics_steps=interval.max_physics_steps,
                    trial_count=interval.trials.len(), "simulation paired interval dispatched");
            }
            let observed = receive(&mut output, deadline, &stop).await?;
            accept_observation(&mut mission, observed)?;
            present_accepted(&mission, &mut input, &mut output, &stop.interruption).await?;
        }
        Result::<()>::Ok(())
    }
    .await;
    let caller_cancelled = stop.cancellation.is_cancelled() && !stop.interruption.is_cancelled();
    let mut infrastructure_error = physical
        .as_ref()
        .err()
        .filter(|error| !matches!(error.downcast_ref::<WaitStop>(), Some(WaitStop::Cancelled)))
        .map(ToString::to_string);
    let mut cancellation_acknowledgement = None;
    if caller_cancelled && infrastructure_error.is_none() {
        tracing::info!(invocation = %invocation.0, pending = mission.cancel_command().is_some(), "simulation cancellation observed");
        match cancel_pending(&mut mission, &mut input, &mut output, &stop).await {
            Ok(acknowledgement) => cancellation_acknowledgement = Some(acknowledgement),
            Err(error) => {
                cancellation_acknowledgement = Some(CancellationAcknowledgement::Failed);
                infrastructure_error = Some(error.to_string());
            }
        }
        tracing::info!(invocation=%invocation.0, acknowledgement=?cancellation_acknowledgement,
            "simulation cooperative cancellation acknowledgement finished");
    }
    let limits = if stop.interruption.is_cancelled() {
        ShutdownLimits {
            grace: Duration::from_secs(5),
            ..ShutdownLimits::default()
        }
    } else {
        ShutdownLimits::default()
    };
    let cleanup = worker.shutdown(input, invocation, limits).await;
    tracing::info!(invocation = %invocation.0, cleanup = ?cleanup.outcome, exit_success = ?cleanup.exit_success,
        descendants_checked = false, "simulation worker leader cleanup");
    let caller_cancelled = stop.cancellation.is_cancelled() && !stop.interruption.is_cancelled();
    let normal_shutdown_fault = if physical.is_ok() {
        normal_cleanup_fault(caller_cancelled, &cleanup)
    } else {
        None
    };
    if let Some(error) = &cleanup.error {
        infrastructure_error = Some(error.clone());
    }
    if let Some(error) = &normal_shutdown_fault {
        infrastructure_error = Some(error.clone());
    }
    let semantic_open = matches!(
        mission.report()?.status(),
        MissionStatus::Ready | MissionStatus::Pending
    );
    let execution_outcome = if !cleanup.outcome.confirmed() || normal_shutdown_fault.is_some() {
        if semantic_open {
            mission.interrupted()?;
        }
        ExecutionOutcome::InfrastructureFailed
    } else if caller_cancelled {
        if semantic_open {
            mission.cancelled()?;
        }
        ExecutionOutcome::Cancelled
    } else if physical.is_err() {
        if semantic_open {
            mission.interrupted()?;
        }
        ExecutionOutcome::Interrupted
    } else {
        ExecutionOutcome::Finished
    };
    if cleanup.outcome.confirmed()
        && let Err(error) = verify_inputs(&materialized, controller_digest).await
    {
        infrastructure_error = Some(format!("post-reap input verification failed: {error:#}"));
        // Retain any completed semantic/physical observations, but the containing
        // report marks infrastructure invalid; it cannot qualify these inputs.
    }
    let report = mission.report()?;
    let recording = if let MissionEvidence::Game(game) = &report {
        crate::recording::freeze_pairs(job_parent, game, cleanup.outcome.confirmed()).await
    } else if matches!(&report, MissionEvidence::Training(_)) {
        serde_json::json!({"status":"not_requested","reason":"native_training"})
    } else {
        crate::recording::freeze(job_parent, &report, cleanup.outcome.confirmed()).await
    };
    let trained_checkpoint = if cleanup.outcome.confirmed() {
        match freeze_checkpoint(job_parent, &report).await {
            Ok(checkpoint) => checkpoint,
            Err(error) => {
                infrastructure_error = Some(error.to_string());
                None
            }
        }
    } else {
        None
    };
    let semantic_snapshot =
        mission.export_semantic_snapshot(&job_parent.join("semantic-export.redb"))?;
    Ok(Executed {
        mission: report,
        execution_outcome,
        infrastructure_error,
        cancellation_acknowledgement,
        worker_exit_success: cleanup.exit_success,
        worker_cleanup: cleanup.outcome,
        worker_descendants_checked: false,
        semantic_snapshot_sha256: admission::digest(&semantic_snapshot),
        worker_log,
        recording,
        trained_checkpoint,
    })
}

async fn verify_inputs(
    materialized: &Materialized,
    digest: Option<&crate::api::Digest>,
) -> Result<()> {
    match &materialized.physical {
        PhysicalSpec::World(world) => {
            admission::verify_files(
                &materialized.input_root,
                &materialized.inputs,
                &world.controller_checkpoint_path,
                digest.context("controller digest missing for inference")?,
            )
            .await
        }
        PhysicalSpec::Episode(spec) => {
            admission::verify_files(
                &materialized.input_root,
                &materialized.inputs,
                &spec.controller_checkpoint_path,
                digest.context("controller digest missing for inference")?,
            )
            .await?;
            for policy in &spec.policies {
                admission::verify_checkpoint(
                    &materialized.input_root,
                    &policy.path,
                    policy.size,
                    &crate::api::Digest::try_from(policy.sha256.clone())
                        .map_err(anyhow::Error::msg)?,
                )
                .await?;
            }
            Ok(())
        }
        PhysicalSpec::Training(_) => {
            admission::verify_sources(&materialized.input_root, &materialized.inputs).await
        }
        PhysicalSpec::Pair(pair) => {
            admission::verify_sources(&materialized.input_root, &materialized.inputs).await?;
            admission::verify_checkpoint(
                &materialized.input_root,
                &pair.world.participants.red.controller_checkpoint_path,
                pair.sizes.red,
                &pair.controllers.red,
            )
            .await?;
            admission::verify_checkpoint(
                &materialized.input_root,
                &pair.world.participants.blue.controller_checkpoint_path,
                pair.sizes.blue,
                &pair.controllers.blue,
            )
            .await
        }
    }
}
async fn freeze_checkpoint(
    parent: &Path,
    report: &MissionEvidence,
) -> Result<Option<CheckpointObservation>> {
    let MissionEvidence::Training(training) = report else {
        return Ok(None);
    };
    let Some(checkpoint) = training
        .observations
        .first()
        .and_then(|o| o.checkpoint.as_ref())
    else {
        return Ok(None);
    };
    let child = parent.join("worker");
    let found = admission::verify_file(
        &child,
        Path::new(&checkpoint.path),
        checkpoint.size,
        128 * 1024 * 1024,
    )
    .await?;
    ensure!(
        found.as_str() == checkpoint.sha256,
        "native checkpoint differs from terminal observation"
    );
    let bytes = crate::retention::read(&child.join(&checkpoint.path), 128 * 1024 * 1024).await?;
    ensure!(
        bytes.len() as u64 == checkpoint.size && admission::digest(&bytes) == found,
        "native checkpoint changed during freeze"
    );
    crate::retention::atomic(&parent.join("trained-controller.pt"), &bytes).await?;
    Ok(Some(checkpoint.clone()))
}

fn normal_cleanup_fault(caller_cancelled: bool, cleanup: &CleanupResult) -> Option<String> {
    (!caller_cancelled
        && (cleanup.outcome != WorkerCleanup::StdinClosedExited
            || cleanup.exit_success != Some(true)))
    .then(|| "worker did not complete normal shutdown successfully".into())
}

async fn send_command(
    input: &mut (impl AsyncWrite + Unpin),
    message: &WorkerInput,
    deadline: tokio::time::Instant,
    stop: &StopSignals,
) -> Result<()> {
    tokio::select! {
        biased;
        () = stop.interruption.cancelled() => Err(WaitStop::Interrupted.into()),
        () = stop.cancellation.cancelled() => Err(WaitStop::Cancelled.into()),
        () = tokio::time::sleep_until(deadline) => Err(WaitStop::Deadline.into()),
        result = send(input, message) => result,
    }
}

fn check_stop(deadline: tokio::time::Instant, stop: &StopSignals) -> Result<()> {
    if stop.interruption.is_cancelled() {
        return Err(WaitStop::Interrupted.into());
    }
    if stop.cancellation.is_cancelled() {
        return Err(WaitStop::Cancelled.into());
    }
    if tokio::time::Instant::now() >= deadline {
        return Err(WaitStop::Deadline.into());
    }
    Ok(())
}

async fn cancel_pending(
    mission: &mut ActiveMission,
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    stop: &StopSignals,
) -> Result<CancellationAcknowledgement> {
    let until = tokio::time::Instant::now() + CANCEL_GRACE;
    let mut accepted = false;
    // A cancellation can race the first adverse fragment. Its terminal cohort
    // must be acknowledged before a same-tick idle cancel stops healthy pending
    // siblings. No new physical command is dispatched and the original native
    // cancellation deadline is shared by both correlated replies.
    for _ in 0..crate::MAX_PAIR_TRANSPORTS {
        let Some(cancel) = mission.cancel_command() else {
            return Ok(if accepted {
                CancellationAcknowledgement::MeasuredReply
            } else {
                CancellationAcknowledgement::NoPendingRequest
            });
        };
        let Some(observed) =
            cancellation_reply(input, output, &cancel, until, &stop.interruption).await?
        else {
            return Ok(CancellationAcknowledgement::DeadlineExceeded);
        };
        accept_observation(mission, observed)?;
        present_accepted(mission, input, output, &stop.interruption).await?;
        accepted = true;
    }
    anyhow::bail!("cooperative paired cancellation exceeded its finite transport bound")
}

async fn present_accepted(
    mission: &ActiveMission,
    input: &mut (impl AsyncWrite + Unpin),
    output: &mut (impl AsyncBufRead + Unpin),
    interruption: &CancellationToken,
) -> Result<()> {
    let Some(command) = mission.presentation_command()? else {
        return Ok(());
    };
    exchange_presentation(
        &command,
        input,
        output,
        interruption,
        Duration::from_secs(10),
    )
    .await
}

async fn exchange_presentation(
    command: &WorkerInput,
    input: &mut (impl AsyncWrite + Unpin),
    output: &mut (impl AsyncBufRead + Unpin),
    interruption: &CancellationToken,
    grace: Duration,
) -> Result<()> {
    // Acceptance already happened. Caller cancellation forbids new physics but
    // does not erase this bounded chance to render its actual final boundary.
    let render = async {
        send(input, command).await?;
        let reply = frame(output).await?;
        validate_presentation(command, &reply)
    };
    tokio::select! {
        biased;
        () = interruption.cancelled() => Err(WaitStop::Interrupted.into()),
        result = tokio::time::timeout(grace, render) => {
            result.context("native paired presentation acknowledgement timed out")?
        }
    }
}

fn validate_presentation(command: &WorkerInput, reply: &WorkerOutput) -> Result<()> {
    let WorkerCommand::PresentPairs { presentation } = &command.command else {
        anyhow::bail!("presentation validator received a physical command");
    };
    ensure!(
        reply.protocol_version == PROTOCOL_VERSION && reply.invocation_id == command.invocation_id,
        "paired presentation acknowledgement has a stale invocation"
    );
    let WorkerEvent::PairsPresented { acknowledgement } = &reply.event else {
        anyhow::bail!("expected the paired presentation acknowledgement");
    };
    ensure!(
        &acknowledgement.presentation == presentation.as_ref(),
        "paired presentation acknowledgement changed its accepted event"
    );
    for (expected, captured) in presentation.trials.iter().zip(&acknowledgement.frames) {
        let committed = expected.native_sequence.is_some();
        let nonzero_work = expected.observed_physics_step > expected.round_start_physics_step;
        ensure!(
            captured.trial_id == expected.trial_id
                && captured.captured_physics_step <= expected.observed_physics_step
                && captured.frame <= 24_000
                && if committed {
                    captured.captured_physics_step == expected.observed_physics_step
                        && captured.presentation_recorded == nonzero_work
                        && (nonzero_work || (!expected.red_scored && !expected.blue_scored))
                } else {
                    !captured.presentation_recorded
                        && !expected.red_scored
                        && !expected.blue_scored
                        && !expected.close_recording
                },
            "paired presentation acknowledgement changed trial or frame identity"
        );
    }
    tracing::info!(
        sequence = presentation.sequence.0,
        observed_physics_step = presentation.observed_physics_step,
        trial_count = presentation.trials.len(),
        "accepted paired camera boundary acknowledged"
    );
    Ok(())
}

fn accept_observation(mission: &mut ActiveMission, observed: WorkerOutput) -> Result<()> {
    let invocation = observed.invocation_id;
    let marker = match &observed.event {
        WorkerEvent::Observed { observation } => Some((
            observation.sequence,
            observation.waypoint,
            observation.outcome,
            observation.completed_physics_steps,
        )),
        WorkerEvent::Controlled { observation } => {
            tracing::info!(invocation=%invocation.0,sequence=observation.sequence.0,action=%observation.action,elapsed_steps=observation.elapsed_steps,"simulation motion observation received");
            None
        }
        WorkerEvent::Trained { observation } => {
            tracing::info!(invocation=%invocation.0,iterations=observation.iterations,outcome=?observation.outcome,"simulation learner observation received");
            None
        }
        _ => None,
    };
    mission.accept(observed)?;
    if let Some((sequence, waypoint, outcome, completed_physics_steps)) = marker {
        tracing::info!(invocation = %invocation.0, sequence = sequence.0, waypoint = waypoint.as_str(), outcome = outcome.as_str(), completed_physics_steps,
            "simulation observation accepted");
    }
    Ok(())
}

async fn cancellation_reply(
    input: &mut (impl AsyncWrite + Unpin),
    output: &mut (impl AsyncBufRead + Unpin),
    cancel: &WorkerInput,
    until: tokio::time::Instant,
    interruption: &CancellationToken,
) -> Result<Option<WorkerOutput>> {
    let measured = async {
        send(input, cancel).await?;
        // The caller's cancellation is already being handled here; only a
        // service interruption aborts this bounded final measurement grace.
        let grace_stop = StopSignals {
            cancellation: CancellationToken::new(),
            interruption: interruption.clone(),
        };
        let observed = receive(output, until, &grace_stop).await?;
        Ok::<_, anyhow::Error>(observed)
    };
    match tokio::time::timeout_at(until, measured).await {
        Ok(Ok(observed)) => Ok(Some(observed)),
        Ok(Err(error)) if matches!(error.downcast_ref::<WaitStop>(), Some(WaitStop::Deadline)) => {
            Ok(None)
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Ok(None),
    }
}

async fn send(input: &mut (impl AsyncWrite + Unpin), message: &WorkerInput) -> Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    ensure!(
        bytes.len() < MAX_MESSAGE,
        "worker input frame exceeds bound"
    );
    bytes.push(b'\n');
    input
        .write_all(&bytes)
        .await
        .context("writing simulation command")?;
    input.flush().await?;
    Ok(())
}

async fn receive(
    output: &mut (impl AsyncBufRead + Unpin),
    deadline: tokio::time::Instant,
    stop: &StopSignals,
) -> Result<WorkerOutput> {
    tokio::select! {
        biased;
        () = stop.interruption.cancelled() => Err(WaitStop::Interrupted.into()),
        () = stop.cancellation.cancelled() => Err(WaitStop::Cancelled.into()),
        () = tokio::time::sleep_until(deadline) => Err(WaitStop::Deadline.into()),
        result = frame(output) => result,
    }
}

async fn frame(output: &mut (impl AsyncBufRead + Unpin)) -> Result<WorkerOutput> {
    let mut bytes = Vec::new();
    loop {
        let available = output.fill_buf().await.context("reading simulation IPC")?;
        ensure!(
            !available.is_empty(),
            "simulation worker closed IPC before its result"
        );
        let end = available
            .iter()
            .position(|b| *b == b'\n')
            .map_or(available.len(), |index| index + 1);
        ensure!(
            bytes.len().saturating_add(end) <= MAX_MESSAGE,
            "simulation output exceeds frame bound"
        );
        let finished = available[end - 1] == b'\n';
        bytes.extend_from_slice(&available[..end]);
        output.consume(end);
        if finished {
            break;
        }
    }
    serde_json::from_slice(&bytes).context("invalid simulation result frame")
}

fn readonly_inputs(root: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fn visit(path: &Path) -> Result<()> {
            let metadata = std::fs::symlink_metadata(path)?;
            ensure!(
                !metadata.file_type().is_symlink(),
                "materialized input contains a symlink"
            );
            if metadata.is_dir() {
                for entry in std::fs::read_dir(path)? {
                    visit(&entry?.path())?;
                }
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o555))?;
            } else {
                ensure!(
                    metadata.is_file(),
                    "materialized input is not a regular file"
                );
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))?;
            }
            Ok(())
        }
        visit(root)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presentation_fixture() -> (WorkerInput, WorkerOutput) {
        let presentation = PairPresentation {
            sequence: Sequence(1),
            observed_physics_step: 400,
            trials: std::array::from_fn(|index| PairTrialPresentation {
                trial_id: format!("trial-{index:04}"),
                round: 0,
                observed_physics_step: 400,
                round_start_physics_step: 0,
                native_sequence: Some(Sequence(1)),
                close_recording: false,
                accepted_point: Some(format!("run-{}:4", "ab".repeat(16))),
                red_semantic_rate: Some("tag/rate/observe/red/tag/tagged".into()),
                blue_semantic_rate: Some("tag/rate/observe/blue/tag/missed".into()),
                red_scored: true,
                blue_scored: false,
            }),
        };
        let invocation_id = InvocationId(uuid::Uuid::new_v4());
        let reply = WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id,
            event: WorkerEvent::PairsPresented {
                acknowledgement: Box::new(PairPresentationAck {
                    presentation: presentation.clone(),
                    frames: std::array::from_fn(|index| PairPresentedFrame {
                        trial_id: format!("trial-{index:04}"),
                        captured_physics_step: 400,
                        frame: 40,
                        presentation_recorded: true,
                    }),
                }),
            },
        };
        (
            WorkerInput {
                protocol_version: PROTOCOL_VERSION,
                invocation_id,
                command: WorkerCommand::PresentPairs {
                    presentation: Box::new(presentation),
                },
            },
            reply,
        )
    }

    #[test]
    fn paired_presentation_ack_requires_all_four_native_points_and_actual_frames() {
        let (command, reply) = presentation_fixture();
        let command: WorkerInput =
            serde_json::from_slice(&serde_json::to_vec(&command).unwrap()).unwrap();
        let reply: WorkerOutput =
            serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
        validate_presentation(&command, &reply).unwrap();
        for change in 0..4 {
            let mut invalid = reply.clone();
            let WorkerEvent::PairsPresented { acknowledgement } = &mut invalid.event else {
                unreachable!()
            };
            match change {
                0 => {
                    acknowledgement.presentation.trials[3].accepted_point =
                        Some(format!("run-{}:5", "ab".repeat(16)))
                }
                1 => acknowledgement.frames[3].trial_id = "trial-0000".into(),
                2 => acknowledgement.frames[3].presentation_recorded = false,
                _ => acknowledgement.presentation.sequence = Sequence(2),
            }
            assert!(validate_presentation(&command, &invalid).is_err());
        }
    }

    #[tokio::test]
    async fn paired_presentation_ack_uses_real_jsonl_and_a_hung_renderer_is_bounded() {
        let (command, reply) = presentation_fixture();
        let mut bytes = serde_json::to_vec(&reply).unwrap();
        bytes.push(b'\n');
        let mut output = bytes.as_slice();
        exchange_presentation(
            &command,
            &mut tokio::io::sink(),
            &mut output,
            &CancellationToken::new(),
            Duration::from_secs(1),
        )
        .await
        .unwrap();
        let (quiet, _held_open) = tokio::io::duplex(4096);
        let mut output = BufReader::new(quiet);
        let started = std::time::Instant::now();
        let error = exchange_presentation(
            &command,
            &mut tokio::io::sink(),
            &mut output,
            &CancellationToken::new(),
            Duration::from_millis(20),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("acknowledgement timed out"));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    fn short_shutdown() -> ShutdownLimits {
        ShutdownLimits {
            write: Duration::from_millis(100),
            grace: Duration::from_millis(250),
            reap: Duration::from_secs(1),
        }
    }

    #[cfg(unix)]
    fn owned_fixture(
        mut command: Command,
    ) -> (
        OwnedWorker,
        ChildStdin,
        BufReader<ChildStdout>,
        std::sync::Arc<tokio::sync::Semaphore>,
    ) {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let gpu = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        (
            OwnedWorker {
                child,
                gpu: gpu.clone(),
                reaped: false,
            },
            input,
            output,
            gpu,
        )
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn stdin_eof_releases_and_reaps_a_real_waiting_owned_child() {
        let (mut worker, input, _output, gpu) = owned_fixture(Command::new("/bin/cat"));
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            worker.shutdown(input, InvocationId(uuid::Uuid::new_v4()), short_shutdown()),
        )
        .await
        .unwrap();
        assert_eq!(result.outcome, WorkerCleanup::StdinClosedExited);
        assert_eq!(result.exit_success, Some(true));
        assert!(worker.reaped && worker.child.try_wait().unwrap().is_some());
        assert!(!gpu.is_closed());
        assert!(normal_cleanup_fault(false, &result).is_none());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn unresponsive_real_owned_child_is_killed_and_reaped_within_bounds() {
        let mut command = Command::new("/bin/sleep");
        command.arg("60");
        let (mut worker, input, _output, gpu) = owned_fixture(command);
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            worker.shutdown(input, InvocationId(uuid::Uuid::new_v4()), short_shutdown()),
        )
        .await
        .unwrap();
        assert_eq!(result.outcome, WorkerCleanup::OwnedChildKilled);
        assert_eq!(result.exit_success, Some(false));
        assert!(worker.reaped && worker.child.try_wait().unwrap().is_some());
        assert!(!gpu.is_closed());
        assert!(normal_cleanup_fault(false, &result).is_some());
        assert!(normal_cleanup_fault(true, &result).is_none());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn a_normal_nonzero_worker_exit_is_an_infrastructure_fault_not_finished() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 7"]);
        let (mut worker, input, _output, _gpu) = owned_fixture(command);
        let cleanup = worker
            .shutdown(input, InvocationId(uuid::Uuid::new_v4()), short_shutdown())
            .await;
        assert!(cleanup.outcome.confirmed());
        assert_eq!(cleanup.exit_success, Some(false));
        assert!(normal_cleanup_fault(false, &cleanup).is_some());
        assert!(normal_cleanup_fault(true, &cleanup).is_none());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn indeterminate_cleanup_closes_the_existing_execution_gate_until_restart() {
        let mut command = Command::new("/bin/sleep");
        command.arg("60");
        let (mut worker, input, _output, gpu) = owned_fixture(command);
        // Inject only the knowledge failure; the real fixture is subsequently
        // stopped/reaped so this regression leaves no process behind.
        let unknown = worker.unconfirmed("synthetic reap uncertainty".into());
        assert_eq!(unknown.outcome, WorkerCleanup::LeaderReapUnconfirmed);
        assert_eq!(unknown.exit_success, None);
        assert!(gpu.is_closed());
        assert!(gpu.clone().acquire_owned().await.is_err());
        assert!(
            worker
                .shutdown(input, InvocationId(uuid::Uuid::new_v4()), short_shutdown())
                .await
                .outcome
                .confirmed()
        );
        assert!(gpu.is_closed());
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn cooperative_real_process_preserves_literal_partial_measurement_before_reap() {
        // Synthetic protocol observation, not physics evidence. The process and
        // stdin/JSONL/EOF/reap lifecycle are real, with no descendant processes.
        let cancel = cancellation();
        let reply = WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: cancel.invocation_id,
            event: WorkerEvent::Observed {
                observation: Observation {
                    sequence: Sequence(7),
                    waypoint: Waypoint::B,
                    outcome: ObservedOutcome::Cancelled,
                    completed_physics_steps: 17,
                    dwell_physics_steps: 0,
                    position_m: [0.2, 0.1, 0.32],
                    orientation_wxyz: [1., 0., 0., 0.],
                    linear_velocity_mps: [0.2, 0., 0.],
                    arrival_distance_m: 2.,
                },
            },
        };
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "IFS= read -r request; printf '%s\\n' \"$SIM_TEST_REPLY\"; while IFS= read -r line; do :; done"])
            .env("SIM_TEST_REPLY", serde_json::to_string(&reply).unwrap());
        let (mut worker, mut input, mut output, gpu) = owned_fixture(command);
        let measured = cancellation_reply(
            &mut input,
            &mut output,
            &cancel,
            tokio::time::Instant::now() + Duration::from_secs(2),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(measured, Some(reply));
        let cleanup = worker
            .shutdown(input, cancel.invocation_id, short_shutdown())
            .await;
        assert_eq!(cleanup.outcome, WorkerCleanup::StdinClosedExited);
        assert_eq!(cleanup.exit_success, Some(true));
        assert!(!gpu.is_closed());
    }

    fn cancellation() -> WorkerInput {
        WorkerInput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: InvocationId(uuid::Uuid::new_v4()),
            command: WorkerCommand::Cancel {
                sequence: Sequence(7),
            },
        }
    }

    #[tokio::test]
    async fn cold_cooperative_cancel_retains_a_partial_reply_after_the_previous_two_second_limit() {
        let cancel = cancellation();
        let expected_cancel = cancel.clone();
        let reply = WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: cancel.invocation_id,
            event: WorkerEvent::Observed {
                observation: Observation {
                    sequence: Sequence(7),
                    waypoint: Waypoint::B,
                    outcome: ObservedOutcome::Cancelled,
                    completed_physics_steps: 17,
                    dwell_physics_steps: 0,
                    position_m: [0.2, 0.1, 0.32],
                    orientation_wxyz: [1., 0., 0., 0.],
                    linear_velocity_mps: [0.2, 0., 0.],
                    arrival_distance_m: 2.,
                },
            },
        };
        let expected_reply = reply.clone();
        let (owner, worker) = tokio::io::duplex(4096);
        let (read, mut write) = tokio::io::split(owner);
        let (worker_read, mut worker_write) = tokio::io::split(worker);
        let responder = tokio::spawn(async move {
            let mut line = String::new();
            BufReader::new(worker_read)
                .read_line(&mut line)
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_str::<WorkerInput>(&line).unwrap(),
                expected_cancel
            );
            // Synthetic native-operation latency over the real JSONL transport,
            // not a measured GPU/JIT duration.
            tokio::time::sleep(Duration::from_millis(2200)).await;
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.push(b'\n');
            worker_write.write_all(&bytes).await.unwrap();
        });
        let measured = cancellation_reply(
            &mut write,
            &mut BufReader::new(read),
            &cancel,
            tokio::time::Instant::now() + CANCEL_GRACE,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(measured, Some(expected_reply));
        responder.await.unwrap();
    }

    #[tokio::test]
    async fn service_interruption_still_aborts_the_longer_cancel_acknowledgement_wait() {
        let cancel = cancellation();
        let (owner, _unresponsive_worker) = tokio::io::duplex(4096);
        let (read, mut write) = tokio::io::split(owner);
        let interruption = CancellationToken::new();
        interruption.cancel();
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            cancellation_reply(
                &mut write,
                &mut BufReader::new(read),
                &cancel,
                tokio::time::Instant::now() + CANCEL_GRACE,
                &interruption,
            ),
        )
        .await
        .unwrap();
        assert!(matches!(
            result.unwrap_err().downcast_ref::<WaitStop>(),
            Some(WaitStop::Interrupted)
        ));
    }

    #[tokio::test]
    async fn hung_cancel_reply_is_bounded_and_does_not_fabricate_an_observation() {
        let cancel = cancellation();
        let (owner, _unresponsive_worker) = tokio::io::duplex(4096);
        let (read, mut write) = tokio::io::split(owner);
        let measured = tokio::time::timeout(
            Duration::from_secs(1),
            cancellation_reply(
                &mut write,
                &mut BufReader::new(read),
                &cancel,
                tokio::time::Instant::now() + Duration::from_millis(10),
                &CancellationToken::new(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(measured, None);
    }
}
