//! One finite installed-policy episode; the pinned Rhai package owns the verdict.
use crate::{MissionError, MissionStatus, contract::*, program::Program};
use axionomy::Quantity;
use axionomy_engine::source::SourceFiles;
use axionomy_store::{Point, Store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

pub struct EpisodeMission {
    program: Program,
    spec: EpisodeSpec,
    invocation: InvocationId,
    model_sha256: String,
    worker_inputs: Option<Value>,
    pending: Option<Pending>,
    observations: Vec<EpisodeReportObservation>,
}
struct Pending {
    action: String,
    point: Point,
    max_steps: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    max_physics_steps: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeReport {
    pub invocation_id: InvocationId,
    pub point: Point,
    pub status: MissionStatus,
    pub physics_dt_ns: u64,
    pub policy_decimation: u32,
    pub completed_physics_steps: Quantity,
    pub observations: Vec<EpisodeReportObservation>,
    pub worker_inputs: Option<Value>,
    pub unreported_physical_tail_known: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeReportObservation {
    pub sequence: Sequence,
    pub action: String,
    pub outcome: ObservedOutcome,
    pub completed_physics_steps: u64,
    pub policy_decisions: u64,
    pub goal_reached: bool,
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub goal_position_m: [f64; 3],
    pub goal_distance_m: f64,
    pub terminal_terms: Vec<String>,
    pub semantic_rate: String,
    pub accepted_point: String,
    pub request_point: String,
    pub native_status_after: MissionStatus,
}
impl EpisodeMission {
    pub fn create(
        files: &SourceFiles,
        store: Store,
        invocation: InvocationId,
        spec: EpisodeSpec,
        model_sha256: String,
    ) -> Result<Self, MissionError> {
        Ok(Self {
            program: Program::create(files, store, invocation, spec.seed)?,
            spec,
            invocation,
            model_sha256,
            worker_inputs: None,
            pending: None,
            observations: Vec::new(),
        })
    }
    fn input(&self, command: WorkerCommand) -> WorkerInput {
        WorkerInput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: self.invocation,
            command,
        }
    }
    pub fn initialize(&self) -> WorkerInput {
        self.input(WorkerCommand::InitializeEpisode {
            episode: Box::new(self.spec.clone()),
        })
    }
    pub fn ready(&mut self, output: WorkerOutput) -> Result<(), MissionError> {
        if output.protocol_version != PROTOCOL_VERSION || self.worker_inputs.is_some() {
            return Err(MissionError::Protocol);
        }
        if output.invocation_id != self.invocation {
            return Err(MissionError::Fence);
        }
        let WorkerEvent::EpisodeReady { inputs } = output.event else {
            return Err(MissionError::Protocol);
        };
        if inputs["nativeTask"] != self.spec.native_task
            || inputs["presets"] != serde_json::json!(self.spec.presets)
            || inputs["seed"] != self.spec.seed
            || inputs["physicsDtNs"] != self.spec.physics_dt_ns
            || inputs["policyDecimation"] != self.spec.policy_decimation
            || inputs["modelSha256"] != self.model_sha256
            || inputs["checkpointSha256"] != self.spec.controller_contract.checkpoint_sha256
            || inputs["physicsBackend"] != "newton_mujoco_warp"
            || inputs["solverUseMujocoCpu"] != false
        {
            return Err(MissionError::InvalidObservation(
                "installed policy readiness differs from admitted inputs",
            ));
        }
        if self.program.status()? != MissionStatus::Ready {
            return Err(MissionError::Terminal);
        }
        self.worker_inputs = Some(inputs);
        Ok(())
    }
    pub fn request(&mut self, max: u64) -> Result<WorkerInput, MissionError> {
        if self.worker_inputs.is_none() {
            return Err(MissionError::NotReady);
        }
        if self.pending.is_some() {
            return Err(MissionError::Pending);
        }
        if !self.observations.is_empty() {
            return Err(MissionError::UnsupportedRequest);
        }
        let before = self.program.point()?;
        let proposal = self.program.proposal()?;
        let action = proposal
            .rate()
            .as_str()
            .strip_prefix("request/")
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            .ok_or(MissionError::UnsupportedRequest)?
            .to_owned();
        let command: Command = self.program.command(&action)?;
        if command.max_physics_steps == 0
            || command.max_physics_steps > max
            || command.max_physics_steps > 12000
            || !command
                .max_physics_steps
                .is_multiple_of(u64::from(self.spec.policy_decimation))
        {
            return Err(MissionError::UnsupportedRequest);
        }
        let point = self.program.commit(before, proposal)?;
        self.pending = Some(Pending {
            action: action.clone(),
            point,
            max_steps: command.max_physics_steps,
        });
        Ok(self.input(WorkerCommand::NavigateEpisode {
            sequence: Sequence(1),
            action,
            max_physics_steps: command.max_physics_steps,
        }))
    }
    pub fn accept(&mut self, output: WorkerOutput) -> Result<Point, MissionError> {
        if output.protocol_version != PROTOCOL_VERSION {
            return Err(MissionError::Protocol);
        }
        let WorkerEvent::EpisodeObserved { observation: o } = output.event else {
            return Err(MissionError::Protocol);
        };
        let pending = self.pending.as_ref().ok_or(MissionError::NoPending)?;
        if output.invocation_id != self.invocation
            || o.sequence != Sequence(1)
            || o.action != pending.action
        {
            return Err(MissionError::Fence);
        }
        if self.program.point()? != pending.point {
            return Err(MissionError::SemanticFence);
        }
        validate(&o, pending.max_steps, self.spec.policy_decimation)?;
        let exchange = self.program.observation(&o.action, &o)?;
        let semantic_rate = exchange.rate().as_str().to_owned();
        let request_point = axionomy_studio_api::PointId::from(pending.point).to_string();
        let point = self.program.commit(pending.point, exchange)?;
        self.pending = None;
        self.observations.push(EpisodeReportObservation {
            sequence: o.sequence,
            action: o.action,
            outcome: o.outcome,
            completed_physics_steps: o.completed_physics_steps,
            policy_decisions: o.policy_decisions,
            goal_reached: o.goal_reached,
            position_m: o.position_m,
            orientation_wxyz: o.orientation_wxyz,
            linear_velocity_mps: o.linear_velocity_mps,
            goal_position_m: o.goal_position_m,
            goal_distance_m: o.goal_distance_m,
            terminal_terms: o.terminal_terms,
            semantic_rate,
            accepted_point: axionomy_studio_api::PointId::from(point).to_string(),
            request_point,
            native_status_after: self.program.status()?,
        });
        Ok(point)
    }
    pub fn cancel_command(&self) -> Option<WorkerInput> {
        self.pending.as_ref().map(|_| {
            self.input(WorkerCommand::Cancel {
                sequence: Sequence(1),
            })
        })
    }
    pub fn cancelled(&mut self) -> Result<Point, MissionError> {
        self.halt("cancelled")
    }
    pub fn interrupted(&mut self) -> Result<Point, MissionError> {
        self.halt("interrupted")
    }
    fn halt(&mut self, reason: &str) -> Result<Point, MissionError> {
        let point = self.program.halt(reason)?;
        self.pending = None;
        Ok(point)
    }
    pub fn report(&self) -> Result<EpisodeReport, MissionError> {
        let steps = self.program.physics_steps()?;
        if steps
            != Quantity::new(
                self.observations
                    .iter()
                    .map(|o| o.completed_physics_steps)
                    .sum::<u64>(),
            )
        {
            return Err(MissionError::InvalidObservation(
                "native clock differs from accepted measured work",
            ));
        }
        let status = self.program.status()?;
        Ok(EpisodeReport {
            invocation_id: self.invocation,
            point: self.program.point()?,
            status,
            physics_dt_ns: self.spec.physics_dt_ns,
            policy_decimation: self.spec.policy_decimation,
            completed_physics_steps: steps,
            observations: self.observations.clone(),
            worker_inputs: self.worker_inputs.clone(),
            unreported_physical_tail_known: self.worker_inputs.is_some()
                && self.pending.is_none()
                && !self.observations.is_empty()
                && matches!(status, MissionStatus::Completed | MissionStatus::Failed),
        })
    }
    pub fn export(&self, path: &Path) -> Result<Vec<u8>, MissionError> {
        self.program.export(path)
    }
}
fn validate(o: &EpisodeObservation, max: u64, decimation: u32) -> Result<(), MissionError> {
    let bad =
        || MissionError::InvalidObservation("bounded finite native episode measurements required");
    if o.completed_physics_steps > max
        || o.policy_decisions.checked_mul(u64::from(decimation)) != Some(o.completed_physics_steps)
        || o.outcome == ObservedOutcome::Arrived
            && (!o.goal_reached || o.completed_physics_steps == 0)
        || !o
            .position_m
            .iter()
            .chain(&o.orientation_wxyz)
            .chain(&o.linear_velocity_mps)
            .chain(&o.goal_position_m)
            .chain([&o.goal_distance_m])
            .all(|v| v.is_finite())
        || (o.orientation_wxyz.iter().map(|v| v * v).sum::<f64>() - 1.).abs() > 0.001
        || o.terminal_terms.len() > 64
        || o.terminal_terms
            .iter()
            .any(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
    {
        return Err(bad());
    }
    let distance =
        (o.position_m[0] - o.goal_position_m[0]).hypot(o.position_m[1] - o.goal_position_m[1]);
    if (distance - o.goal_distance_m).abs() > 1e-6 {
        return Err(bad());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> EpisodeObservation {
        EpisodeObservation {
            sequence: Sequence(1),
            action: "navigate".into(),
            outcome: ObservedOutcome::Arrived,
            completed_physics_steps: 12,
            policy_decisions: 3,
            goal_reached: true,
            position_m: [0.8, 0., 0.3],
            orientation_wxyz: [1., 0., 0., 0.],
            linear_velocity_mps: [0.1, 0., 0.],
            goal_position_m: [1., 0., 0.],
            goal_distance_m: 0.2,
            terminal_terms: vec![],
        }
    }
    #[test]
    fn measured_xy_goal_and_decision_clock_are_independent_of_height() {
        let mut o = sample();
        assert!(validate(&o, 4000, 4).is_ok());
        o.goal_position_m[2] = 123.;
        assert!(validate(&o, 4000, 4).is_ok());
        o.goal_distance_m = 0.;
        assert!(validate(&o, 4000, 4).is_err());
        o = sample();
        o.policy_decisions = 2;
        assert!(validate(&o, 4000, 4).is_err());
        o = sample();
        o.goal_reached = false;
        assert!(validate(&o, 4000, 4).is_err());
        o = sample();
        assert!(validate(&o, 8, 4).is_err());
    }
}
