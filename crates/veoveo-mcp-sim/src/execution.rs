//! The hosted Task's production semantic/physical loop.
use crate::{
    Mission, MissionReport, MissionStatus,
    admission::{self, Materialized},
    contract::*,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};
use tokio_util::sync::CancellationToken;

const MAX_MESSAGE: usize = 128 * 1024;
const CANCEL_GRACE: Duration = Duration::from_secs(2);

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
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Executed {
    pub mission: MissionReport,
    pub execution_outcome: ExecutionOutcome,
    pub infrastructure_error: Option<String>,
    pub worker_exit_success: bool,
    pub worker_cleanup: String,
    pub semantic_snapshot_sha256: crate::api::Digest,
    #[serde(skip)]
    pub semantic_snapshot: Vec<u8>,
    #[serde(skip)]
    pub worker_log: PathBuf,
}

struct ProcessGroup {
    child: Child,
    pid: rustix::process::Pid,
    reaped: bool,
}
impl ProcessGroup {
    fn kill(&self) {
        // This is the existing Thumb process-group model. A missing group means it
        // already exited; errors still lead to waiting/reaping the owned child.
        let _ = rustix::process::kill_process_group(self.pid, rustix::process::Signal::KILL);
    }

    async fn stop(&mut self) -> Result<ExitStatus> {
        self.kill();
        let status = self
            .child
            .wait()
            .await
            .context("reaping simulation worker")?;
        self.reaped = true;
        Ok(status)
    }

    async fn graceful(
        &mut self,
        input: &mut ChildStdin,
        invocation: InvocationId,
        cancellation: &CancellationToken,
    ) -> Result<(ExitStatus, String)> {
        let shutdown = WorkerInput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: invocation,
            command: WorkerCommand::Shutdown,
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(1), send(input, &shutdown)).await,
            Ok(Ok(()))
        ) {
            return Ok((self.stop().await?, "killed_shutdown_write_timeout".into()));
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            // Observe exit without reaping the leader. Its PID/PGID cannot be
            // recycled before descendants are signalled and Child::wait reaps it.
            let exited = rustix::process::waitid(
                rustix::process::WaitId::Pid(self.pid),
                rustix::process::WaitIdOptions::EXITED
                    | rustix::process::WaitIdOptions::NOHANG
                    | rustix::process::WaitIdOptions::NOWAIT,
            );
            match exited {
                Ok(Some(_)) => {
                    self.kill();
                    let status = self.child.wait().await?;
                    self.reaped = true;
                    return Ok((status, "shutdown_then_descendant_cleanup".into()));
                }
                Ok(None) => {}
                Err(rustix::io::Errno::CHILD) => {
                    // Ownership was unexpectedly lost. Do not signal a numeric
                    // process group after another owner might have reaped it.
                    self.reaped = true;
                    return Err(anyhow!(
                        "simulation process ownership was lost before cleanup"
                    ));
                }
                Err(error) => return Err(error.into()),
            }
            if cancellation.is_cancelled() || tokio::time::Instant::now() >= until {
                return Ok((
                    self.stop().await?,
                    "killed_shutdown_grace_expired_or_cancelled".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if !self.reaped {
            self.kill();
        }
    }
}

/// Returns only after process-group cleanup and the post-run input check. The
/// caller publishes members/report before settling the core Task.
pub async fn execute(
    program: &Program,
    invocation: InvocationId,
    materialized: Materialized,
    job_parent: &Path,
    controller_digest: &crate::api::Digest,
    stop: StopSignals,
) -> Result<Executed> {
    let source_files = crate::source::read(&materialized.mission_package)?;
    let store = axionomy_store::Store::open(job_parent.join("semantic.redb"))?;
    let mut mission =
        Mission::create(&source_files, store, invocation, materialized.world.clone())?;
    let child_job = job_parent.join("worker");
    let input_root = materialized
        .world
        .stage_path
        .parent()
        .context("stage has no private parent")?
        .to_path_buf();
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
    admission::verify_files(
        &input_root,
        &materialized.inputs,
        &materialized.world.controller_checkpoint_path,
        controller_digest,
    )
    .await?;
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
    #[cfg(unix)]
    {
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .context("launching confined simulation worker")?;
    let pid =
        rustix::process::Pid::from_raw(i32::try_from(child.id().context("worker omitted pid")?)?)
            .context("invalid worker pid")?;
    let mut input = child.stdin.take().context("worker stdin unavailable")?;
    let mut output = BufReader::new(child.stdout.take().context("worker stdout unavailable")?);
    let mut group = ProcessGroup {
        child,
        pid,
        reaped: false,
    };
    let deadline = tokio::time::Instant::now() + program.wall_timeout;
    let physical = async {
        send(&mut input, &mission.initialize()).await?;
        let ready = receive(&mut output, deadline, &stop).await?;
        mission.ready(ready)?;
        while mission.report()?.status == MissionStatus::Ready {
            check_stop(deadline, &stop)?;
            let request = mission.request(materialized.max_physics_steps_per_request)?;
            send(&mut input, &request).await?;
            let observed = receive(&mut output, deadline, &stop).await?;
            mission.accept(observed)?;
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
    let cooperative = if caller_cancelled && infrastructure_error.is_none() {
        match cancel_pending(&mut mission, &mut input, &mut output, deadline, &stop).await {
            Ok(observed) => observed,
            Err(error) => {
                infrastructure_error = Some(error.to_string());
                false
            }
        }
    } else {
        false
    };
    // Reap the whole owned group before inspecting any child-writable path.
    let (status, worker_cleanup) = if physical.is_ok() || cooperative {
        group
            .graceful(&mut input, invocation, &stop.interruption)
            .await?
    } else {
        (
            group.stop().await?,
            if caller_cancelled {
                "killed_cancel_without_measured_reply"
            } else {
                "killed_interrupted"
            }
            .into(),
        )
    };
    drop(input);
    let semantic_open = matches!(
        mission.report()?.status,
        MissionStatus::Ready | MissionStatus::Pending
    );
    let execution_outcome = if caller_cancelled {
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
    if let Err(error) = admission::verify_files(
        &input_root,
        &materialized.inputs,
        &materialized.world.controller_checkpoint_path,
        controller_digest,
    )
    .await
    {
        infrastructure_error = Some(error.to_string());
        // Retain any completed semantic/physical observations, but the containing
        // report marks infrastructure invalid; it cannot qualify these inputs.
    }
    let semantic_snapshot =
        mission.export_semantic_snapshot(&job_parent.join("semantic-export.redb"))?;
    Ok(Executed {
        mission: mission.report()?,
        execution_outcome,
        infrastructure_error,
        worker_exit_success: status.success(),
        worker_cleanup,
        semantic_snapshot_sha256: admission::digest(&semantic_snapshot),
        semantic_snapshot,
        worker_log,
    })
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
    mission: &mut Mission,
    input: &mut ChildStdin,
    output: &mut BufReader<ChildStdout>,
    deadline: tokio::time::Instant,
    stop: &StopSignals,
) -> Result<bool> {
    let Some(cancel) = mission.cancel_command() else {
        return Ok(false);
    };
    let until = deadline.min(tokio::time::Instant::now() + CANCEL_GRACE);
    if let Some(observed) =
        cancellation_reply(input, output, &cancel, until, &stop.interruption).await?
    {
        mission.accept(observed)?;
        Ok(true)
    } else {
        Ok(false)
    }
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
    async fn cooperative_cancel_retains_a_partial_reply_over_the_actual_jsonl_transport() {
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
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.push(b'\n');
            worker_write.write_all(&bytes).await.unwrap();
        });
        let measured = cancellation_reply(
            &mut write,
            &mut BufReader::new(read),
            &cancel,
            tokio::time::Instant::now() + Duration::from_secs(2),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(measured, Some(expected_reply));
        responder.await.unwrap();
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
