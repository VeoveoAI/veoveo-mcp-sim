//! One native project-authored learning request, through the ordinary Task lifecycle.
use crate::{MissionError, MissionStatus, contract::*, program::Program};
use axionomy::Quantity;
use axionomy_engine::source::SourceFiles;
use axionomy_store::{Point, Store};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

pub struct TrainingMission {
    program: Program,
    invocation: InvocationId,
    spec: TrainingSpec,
    robot_sha256: String,
    inputs: Option<Value>,
    pending: Option<Point>,
    observations: Vec<TrainingReportObservation>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrainingReport {
    pub invocation_id: InvocationId,
    pub point: Point,
    pub status: MissionStatus,
    pub completed_iterations: Quantity,
    pub training_inputs: Option<Value>,
    pub observations: Vec<TrainingReportObservation>,
    pub unreported_learner_tail_known: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrainingReportObservation {
    pub sequence: Sequence,
    pub action: String,
    pub outcome: TrainingOutcome,
    pub iterations: u64,
    pub last_native_iteration: Option<u64>,
    pub learner_wall_seconds: f64,
    pub checkpoint: Option<CheckpointObservation>,
    pub diagnostic: Option<String>,
    pub semantic_rate: String,
}
impl TrainingMission {
    pub fn create(
        files: &SourceFiles,
        store: Store,
        invocation: InvocationId,
        spec: TrainingSpec,
        robot_sha256: String,
    ) -> Result<Self, MissionError> {
        if !spec.robot_asset_path.is_absolute()
            || !spec.input_root.is_absolute()
            || !spec.robot_asset_path.starts_with(&spec.input_root)
            || spec.seed > i32::MAX as u64
            || !(1..=4096).contains(&spec.num_envs)
            || !(1..=20_000).contains(&spec.max_iterations)
            || spec
                .rel_standing_envs
                .is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
            || spec
                .wheel_vel_penalty_weight
                .is_some_and(|value| !value.is_finite() || !(-0.1..=0.0).contains(&value))
        {
            return Err(MissionError::InvalidWorld(
                "invalid finite native training specification",
            ));
        }
        Ok(Self {
            program: Program::create(files, store, invocation, spec.seed)?,
            invocation,
            spec,
            robot_sha256,
            inputs: None,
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
        self.input(WorkerCommand::InitializeTraining {
            training: Box::new(self.spec.clone()),
        })
    }
    pub fn ready(&mut self, reply: WorkerOutput) -> Result<(), MissionError> {
        if reply.protocol_version != PROTOCOL_VERSION || self.inputs.is_some() {
            return Err(MissionError::Protocol);
        }
        if reply.invocation_id != self.invocation {
            return Err(MissionError::Fence);
        }
        let WorkerEvent::TrainingReady { inputs } = reply.event else {
            return Err(MissionError::Protocol);
        };
        if inputs["robotUrdfSha256"].as_str() != Some(self.robot_sha256.as_str())
            || inputs["seed"].as_u64() != Some(self.spec.seed)
            || inputs["numEnvs"].as_u64() != Some(u64::from(self.spec.num_envs))
            || inputs["maxIterations"].as_u64() != Some(self.spec.max_iterations)
            || inputs["physicsBackend"].as_str() != Some("newton_mujoco_warp")
            || inputs["solverUseMujocoCpu"].as_bool() != Some(false)
            || inputs["terrain"].as_str() != Some("native_registered_flat_plane")
            || inputs["projectUsdSceneConsumed"].as_bool() != Some(false)
            || inputs["nativeTask"].as_str().is_none_or(str::is_empty)
            || !standing_sampling_matches(&inputs, self.spec.rel_standing_envs)
            || !wheel_penalty_matches(&inputs, self.spec.wheel_vel_penalty_weight)
        {
            return Err(MissionError::InvalidObservation(
                "native training readiness disagrees with admitted inputs",
            ));
        }
        self.inputs = Some(inputs);
        Ok(())
    }
    pub fn request(&mut self, _max_steps: u64) -> Result<WorkerInput, MissionError> {
        if self.inputs.is_none() {
            return Err(MissionError::NotReady);
        }
        if self.pending.is_some() {
            return Err(MissionError::Pending);
        }
        if !self.observations.is_empty() {
            return Err(MissionError::Terminal);
        }
        let point = self.program.point()?;
        let proposal = self.program.proposal()?;
        if proposal.rate().as_str() != "request/train" {
            return Err(MissionError::UnsupportedRequest);
        }
        let point = self.program.commit(point, proposal)?;
        self.pending = Some(point);
        Ok(self.input(WorkerCommand::Train {
            sequence: Sequence(1),
        }))
    }
    pub fn accept(&mut self, reply: WorkerOutput) -> Result<Point, MissionError> {
        if reply.protocol_version != PROTOCOL_VERSION {
            return Err(MissionError::Protocol);
        }
        let WorkerEvent::Trained { observation: o } = reply.event else {
            return Err(MissionError::Protocol);
        };
        let point = self.pending.ok_or(MissionError::NoPending)?;
        if reply.invocation_id != self.invocation
            || o.sequence != Sequence(1)
            || o.action != "train"
        {
            return Err(MissionError::Fence);
        }
        if self.program.point()? != point {
            return Err(MissionError::SemanticFence);
        }
        validate_observation(&o, self.spec.max_iterations)?;
        // Native Rhai receives a typed integer. serde_json::Value numbers use
        // arbitrary_precision's private map representation through generic serde.
        #[derive(Serialize)]
        struct Measurement {
            outcome: TrainingOutcome,
            iterations: u64,
        }
        let exchange = self.program.observation(
            "train",
            &Measurement {
                outcome: o.outcome,
                iterations: o.iterations,
            },
        )?;
        let semantic_rate = exchange.rate().as_str().to_owned();
        let point = self.program.commit(point, exchange)?;
        self.pending = None;
        self.observations.push(TrainingReportObservation {
            sequence: o.sequence,
            action: o.action,
            outcome: o.outcome,
            iterations: o.iterations,
            last_native_iteration: o.last_native_iteration,
            learner_wall_seconds: o.learner_wall_seconds,
            checkpoint: o.checkpoint,
            diagnostic: o.diagnostic,
            semantic_rate,
        });
        Ok(point)
    }
    pub fn cancel_command(&self) -> Option<WorkerInput> {
        self.pending.map(|_| {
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
    pub fn report(&self) -> Result<TrainingReport, MissionError> {
        let count = self.program.iterations()?;
        let measured = self.observations.first().map_or(0, |o| o.iterations);
        if count != Quantity::new(measured) {
            return Err(MissionError::InvalidObservation(
                "native optimizer count differs from accepted observation",
            ));
        }
        Ok(TrainingReport {
            invocation_id: self.invocation,
            point: self.program.point()?,
            status: self.program.status()?,
            completed_iterations: count,
            training_inputs: self.inputs.clone(),
            observations: self.observations.clone(),
            unreported_learner_tail_known: !self.observations.is_empty(),
        })
    }
    pub fn export(&self, path: &Path) -> Result<Vec<u8>, MissionError> {
        self.program.export(path)
    }
}

fn standing_sampling_matches(inputs: &Value, requested: Option<f64>) -> bool {
    let sampling = &inputs["standingCommandSampling"];
    let Some(native) = sampling["nativeDefault"].as_f64() else {
        return false;
    };
    let Some(effective) = sampling["effective"].as_f64() else {
        return false;
    };
    native.is_finite()
        && (0.0..=1.0).contains(&native)
        && effective.is_finite()
        && (0.0..=1.0).contains(&effective)
        && requested.map_or_else(
            || sampling["requested"].is_null(),
            |value| sampling["requested"].as_f64() == Some(value),
        )
        && effective == requested.unwrap_or(native)
        && sampling["semantics"] == "native_command_resampling_probability"
}

fn wheel_penalty_matches(inputs: &Value, requested: Option<f64>) -> bool {
    let receipt = &inputs["wheelVelocityPenalty"];
    let Some(requested) = requested else {
        return receipt.is_null();
    };
    if !requested.is_finite()
        || !(-0.1..=0.0).contains(&requested)
        || receipt["requested"].as_f64() != Some(requested)
        || receipt["nativeDefault"].as_f64() != Some(0.)
        || receipt["effective"].as_f64() != Some(requested)
        || receipt["appliedTerm"].as_bool() != Some(requested < 0.)
        || receipt["semantics"] != "native_measured_wheel_velocity_standing_and_first_air"
        || receipt["function"]
            != "robot_lab.tasks.manager_based.locomotion.velocity.mdp.rewards.wheel_vel_penalty"
        || receipt["functionSourceSha256"]
            .as_str()
            .is_none_or(|value| {
                value.len() != 64
                    || !value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
        || receipt["integration"] != "native_reward_manager_weight_times_step_dt"
        || receipt["rewardStepSeconds"].as_f64() != Some(0.02)
        || receipt["physicsDtNs"].as_u64() != Some(5_000_000)
        || receipt["policyDecimation"].as_u64() != Some(4)
        || receipt["gating"]["commandName"] != "base_velocity"
        || receipt["gating"]["commandThreshold"].as_f64() != Some(0.1)
        || receipt["gating"]["velocityThresholdMps"].as_f64() != Some(0.5)
        || receipt["gating"]["sensorName"] != "contact_forces"
    {
        return false;
    }
    let Some(actions) = inputs["nativeActionContract"].as_array() else {
        return false;
    };
    let selected = actions
        .iter()
        .filter(|action| action["name"] == "joint_vel")
        .collect::<Vec<_>>();
    if selected.len() != 1
        || selected[0]["class"] != "JointVelocityAction"
        || selected[0]["dimensions"].as_u64() != Some(4)
        || selected[0]["jointOrder"] != receipt["wheelActionJointNames"]
    {
        return false;
    }
    let Some(action) = receipt["wheelActionJointNames"].as_array() else {
        return false;
    };
    if action.len() != 4 || action.iter().any(|name| name.as_str().is_none()) {
        return false;
    }
    let action = action
        .iter()
        .map(|name| name.as_str().expect("checked names"))
        .collect::<std::collections::BTreeSet<_>>();
    if action.len() != 4 {
        return false;
    }
    if requested == 0. {
        return receipt["activeNativeRewardWeights"]["wheel_vel_penalty"].is_null()
            && receipt["resolvedRewardJointNames"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && receipt["resolvedContactBodyNames"]
                .as_array()
                .is_some_and(Vec::is_empty);
    }
    let (Some(joints), Some(bodies)) = (
        receipt["resolvedRewardJointNames"].as_array(),
        receipt["resolvedContactBodyNames"].as_array(),
    ) else {
        return false;
    };
    receipt["activeNativeRewardWeights"]["wheel_vel_penalty"].as_f64() == Some(requested)
        && joints.len() == 4
        && bodies.len() == 4
        && joints
            .iter()
            .map(Value::as_str)
            .collect::<Option<std::collections::BTreeSet<_>>>()
            .is_some_and(|names| names == action)
        && joints.iter().zip(bodies).all(|(joint, body)| {
            joint.as_str().and_then(|name| name.strip_suffix("_joint")) == body.as_str()
        })
        && receipt["contactUpdatePeriodSeconds"].as_f64() == Some(0.005)
        && receipt["contactTracksAirTime"] == true
}

#[cfg(test)]
mod sampling_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn actual_effective_sampling_must_match_authored_request_or_unchanged_native_default() {
        let native = json!({"standingCommandSampling":{"requested":null,"nativeDefault":0.02,"effective":0.02,"semantics":"native_command_resampling_probability"}});
        assert!(standing_sampling_matches(&native, None));
        assert!(!standing_sampling_matches(&native, Some(0.20)));
        let mut experiment = native.clone();
        experiment["standingCommandSampling"]["requested"] = json!(0.20);
        experiment["standingCommandSampling"]["effective"] = json!(0.20);
        assert!(standing_sampling_matches(&experiment, Some(0.20)));
        assert!(!standing_sampling_matches(&experiment, None));
        for value in [-0.1, 1.1] {
            experiment["standingCommandSampling"]["effective"] = json!(value);
            assert!(!standing_sampling_matches(&experiment, Some(0.20)));
        }
        assert!(!standing_sampling_matches(&json!({}), None));
    }
}
fn validate_observation(o: &TrainingObservation, max: u64) -> Result<(), MissionError> {
    let invalid = || MissionError::InvalidObservation("native learner observation is inconsistent");
    if o.iterations > max
        || !o.learner_wall_seconds.is_finite()
        || o.learner_wall_seconds < 0.
        || o.diagnostic.as_ref().is_some_and(|text| text.len() > 1024)
        || o.last_native_iteration != o.iterations.checked_sub(1)
        || (o.outcome == TrainingOutcome::Completed
            && (o.iterations != max || o.checkpoint.is_none()))
        || (o.iterations == 0 && o.checkpoint.is_some())
    {
        return Err(invalid());
    }
    if let Some(file) = &o.checkpoint
        && (file.path != "training/checkpoint.pt"
            || file.size == 0
            || file.size > 128 * 1024 * 1024
            || file.sha256.len() != 64
            || !file
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    {
        return Err(invalid());
    }

    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn iterations_are_counts_and_checkpoints_are_bounded_native_outputs() {
        let mut o = TrainingObservation {
            sequence: Sequence(1),
            action: "train".into(),
            outcome: TrainingOutcome::Completed,
            iterations: 25,
            last_native_iteration: Some(24),
            learner_wall_seconds: 4.5,
            checkpoint: Some(CheckpointObservation {
                path: "training/checkpoint.pt".into(),
                sha256: "ab".repeat(32),
                size: 100,
            }),
            diagnostic: None,
        };
        assert!(validate_observation(&o, 25).is_ok());
        o.last_native_iteration = Some(25);
        assert!(validate_observation(&o, 25).is_err());
        o.last_native_iteration = Some(24);
        o.checkpoint = None;
        assert!(validate_observation(&o, 25).is_err());
        o.outcome = TrainingOutcome::Failed;
        o.iterations = 0;
        o.last_native_iteration = None;
        assert!(validate_observation(&o, 25).is_ok());
    }
    fn wheel_fixture(value: f64) -> Value {
        let names = [
            "FR_foot_joint",
            "FL_foot_joint",
            "RR_foot_joint",
            "RL_foot_joint",
        ];
        let active = value < 0.;
        json!({"nativeActionContract":[{"name":"joint_vel","class":"JointVelocityAction","dimensions":4,"jointOrder":names}],"wheelVelocityPenalty":{
            "requested":value,"nativeDefault":0.0,"effective":value,"appliedTerm":active,
            "semantics":"native_measured_wheel_velocity_standing_and_first_air",
            "function":"robot_lab.tasks.manager_based.locomotion.velocity.mdp.rewards.wheel_vel_penalty","functionSourceSha256":"ab".repeat(32),
            "integration":"native_reward_manager_weight_times_step_dt","rewardStepSeconds":0.02,"physicsDtNs":5000000,"policyDecimation":4,
            "gating":{"commandName":"base_velocity","commandThreshold":0.1,"velocityThresholdMps":0.5,"sensorName":"contact_forces"},
            "wheelActionJointNames":names,"resolvedRewardJointNames":if active {json!(names)}else{json!([])},
            "resolvedContactBodyNames":if active {json!(["FR_foot","FL_foot","RR_foot","RL_foot"])}else{json!([])},
            "contactUpdatePeriodSeconds":0.005,"contactTracksAirTime":true,"activeNativeRewardWeights":if active {json!({"wheel_vel_penalty":value})}else{json!({})}}})
    }

    #[test]
    fn wheel_penalty_receipt_binds_native_weight_function_clock_activation_and_order() {
        assert!(wheel_penalty_matches(&json!({}), None));
        assert!(wheel_penalty_matches(&wheel_fixture(-0.01), Some(-0.01)));
        assert!(wheel_penalty_matches(&wheel_fixture(0.), Some(0.)));
        assert!(!wheel_penalty_matches(&wheel_fixture(-0.01), None));
        for (path, value) in [
            ("/wheelVelocityPenalty/effective", json!(-0.02)),
            ("/wheelVelocityPenalty/nativeDefault", json!(-0.01)),
            ("/wheelVelocityPenalty/function", json!("custom_reward")),
            (
                "/wheelVelocityPenalty/functionSourceSha256",
                json!("not-a-digest"),
            ),
            ("/wheelVelocityPenalty/appliedTerm", json!(false)),
            ("/wheelVelocityPenalty/rewardStepSeconds", json!(0.01)),
            (
                "/wheelVelocityPenalty/gating/velocityThresholdMps",
                json!(0.6),
            ),
            ("/wheelVelocityPenalty/contactTracksAirTime", json!(false)),
            (
                "/wheelVelocityPenalty/resolvedContactBodyNames",
                json!(["FL_foot", "FR_foot", "RR_foot", "RL_foot"]),
            ),
            (
                "/wheelVelocityPenalty/wheelActionJointNames",
                json!(["other", "FL_foot_joint", "RR_foot_joint", "RL_foot_joint"]),
            ),
        ] {
            let mut inputs = wheel_fixture(-0.01);
            *inputs.pointer_mut(path).unwrap() = value;
            assert!(!wheel_penalty_matches(&inputs, Some(-0.01)), "{path}");
        }
        assert!(!wheel_penalty_matches(
            &wheel_fixture(-0.01),
            Some(-0.10001)
        ));
        assert!(!wheel_penalty_matches(
            &wheel_fixture(-0.01),
            Some(f64::NAN)
        ));
    }
}
