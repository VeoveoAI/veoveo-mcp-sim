//! Bounded paired worker dispatch over genuine project-owned Axionomy semantics.
use crate::{InvocationId, MissionError, MissionStatus, Sequence, program::Program};
use axionomy::Quantity;
use axionomy_engine::source::SourceFiles;
use axionomy_store::{Point, Store};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    Advance,
    Tag,
    Hold,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParticipantCommand {
    pub choice: Choice,
    pub forward_mps: f64,
    pub yaw_radps: f64,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Commands {
    max_steps: u64,
    red: ParticipantCommand,
    blue: ParticipantCommand,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairCommand {
    pub invocation: InvocationId,
    pub trial: u8,
    pub sequence: Sequence,
    pub round: u64,
    pub physics_dt_ns: u64,
    pub start_physics_step: u64,
    pub max_physics_steps: u64,
    pub red: ParticipantCommand,
    pub blue: ParticipantCommand,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntervalOutcome {
    Completed,
    Cancelled,
    Interrupted,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParticipantObservation {
    /// All positions use the source arena's trial-local metre frame, not clone offsets.
    pub start_position_m: [f64; 3],
    pub start_orientation_wxyz: [f64; 4],
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub fell: bool,
    pub out_of_bounds: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairObservation {
    pub invocation: InvocationId,
    pub trial: u8,
    pub sequence: Sequence,
    pub round: u64,
    pub start_physics_step: u64,
    pub end_physics_step: u64,
    pub outcome: IntervalOutcome,
    pub red: ParticipantObservation,
    pub blue: ParticipantObservation,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairReportObservation {
    pub physical: PairObservation,
    pub red_semantic_rate: String,
    pub blue_semantic_rate: String,
    pub separation_m: f64,
    pub accepted_point: Point,
    pub red_scored: bool,
    pub blue_scored: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameReport {
    pub invocation: InvocationId,
    pub trial: u8,
    pub trial_id: String,
    pub seed: u64,
    pub physics_dt_ns: u64,
    pub point: Point,
    pub status: MissionStatus,
    pub red_score: Quantity,
    pub blue_score: Quantity,
    pub played_rounds: Quantity,
    pub completed_physics_steps: Quantity,
    pub observations: Vec<PairReportObservation>,
}
struct Pending {
    command: PairCommand,
    point: Point,
}
pub struct GameMission {
    program: Program,
    invocation: InvocationId,
    trial: u8,
    seed: u64,
    physics_dt_ns: u64,
    sequence: u64,
    pending: Option<Pending>,
    observations: Vec<PairReportObservation>,
}
impl GameMission {
    pub fn create(
        source: &SourceFiles,
        store: Store,
        invocation: InvocationId,
        trial: u8,
        seed: u64,
        physics_dt_ns: u64,
    ) -> Result<Self, MissionError> {
        if physics_dt_ns != 5_000_000 {
            return Err(MissionError::InvalidWorld(
                "project proximity case requires its admitted 5 ms physics clock",
            ));
        }
        Ok(Self {
            program: Program::create_trial(source, store, invocation, seed, trial)?,
            invocation,
            trial,
            seed,
            physics_dt_ns,
            sequence: 1,
            pending: None,
            observations: Vec::new(),
        })
    }

    /// Commit only native semantic choices until both physical requests are ready.
    pub fn request(&mut self, max_steps: u64) -> Result<Option<PairCommand>, MissionError> {
        if self.pending.is_some() {
            return Err(MissionError::Pending);
        }
        // begin-round, Red choice, Blue choice; a previous round may also need end-round.
        for _ in 0..8 {
            match self.program.status()? {
                MissionStatus::Ready => {
                    let point = self.program.point()?;
                    self.program.commit(point, self.program.proposal()?)?;
                }
                MissionStatus::Pending => {
                    let Commands {
                        max_steps: steps,
                        red,
                        blue,
                    } = self.program.paired_commands()?;
                    if steps == 0
                        || steps > max_steps
                        || steps > 12000
                        || [red, blue].iter().any(|command| {
                            !command.forward_mps.is_finite()
                                || command.forward_mps.abs() > 1.
                                || !command.yaw_radps.is_finite()
                                || command.yaw_radps.abs() > 1.
                        })
                    {
                        return Err(MissionError::UnsupportedRequest);
                    }
                    let round = self
                        .program
                        .quantity("played")?
                        .to_string()
                        .parse::<u64>()
                        .map_err(|_| MissionError::UnsupportedRequest)?;
                    if round >= 12 || self.sequence > 12 {
                        return Err(MissionError::UnsupportedRequest);
                    }
                    let command = PairCommand {
                        invocation: self.invocation,
                        trial: self.trial,
                        sequence: Sequence(self.sequence),
                        round,
                        physics_dt_ns: self.physics_dt_ns,
                        start_physics_step: self.measured_steps(),
                        max_physics_steps: steps,
                        red,
                        blue,
                    };
                    self.pending = Some(Pending {
                        command: command.clone(),
                        point: self.program.point()?,
                    });
                    self.sequence += 1;
                    return Ok(Some(command));
                }
                _ => return Ok(None),
            }
        }
        Err(MissionError::UnsupportedRequest)
    }

    pub fn accept(&mut self, observation: PairObservation) -> Result<Point, MissionError> {
        let pending = self.pending.as_ref().ok_or(MissionError::NoPending)?;
        let c = &pending.command;
        if observation.invocation != c.invocation
            || observation.trial != c.trial
            || observation.sequence != c.sequence
            || observation.round != c.round
            || observation.start_physics_step != c.start_physics_step
        {
            return Err(MissionError::Fence);
        }
        if self.program.point()? != pending.point {
            return Err(MissionError::SemanticFence);
        }
        let elapsed = observation
            .end_physics_step
            .checked_sub(observation.start_physics_step)
            .filter(|steps| *steps <= c.max_physics_steps)
            .ok_or(MissionError::InvalidObservation(
                "invalid shared physical interval",
            ))?;
        validate_participant(&observation.red)?;
        validate_participant(&observation.blue)?;
        if let Some(previous) = self.observations.last()
            && (!continues(&previous.physical.red, &observation.red)
                || !continues(&previous.physical.blue, &observation.blue))
        {
            return Err(MissionError::InvalidObservation(
                "participant interval does not begin at the last accepted pose",
            ));
        }
        let adverse = [&observation.red, &observation.blue]
            .iter()
            .any(|o| o.fell || o.out_of_bounds);
        if observation.outcome == IntervalOutcome::Completed
            && !adverse
            && elapsed != c.max_physics_steps
        {
            return Err(MissionError::InvalidObservation(
                "completed shared interval is short",
            ));
        }
        let separation_m = ((observation.red.position_m[0] - observation.blue.position_m[0])
            .powi(2)
            + (observation.red.position_m[1] - observation.blue.position_m[1]).powi(2))
        .sqrt();
        let red = measurement(
            c.red.choice,
            &observation.red,
            &observation.blue,
            elapsed,
            c.max_physics_steps,
            observation.outcome,
            separation_m,
        );
        let blue = measurement(
            c.blue.choice,
            &observation.blue,
            &observation.red,
            elapsed,
            c.max_physics_steps,
            observation.outcome,
            separation_m,
        );
        if !separation_m.is_finite()
            || !red.displacement_along_start_m.is_finite()
            || !blue.displacement_along_start_m.is_finite()
        {
            return Err(MissionError::InvalidObservation(
                "derived physical measurements must remain finite",
            ));
        }
        let red_exchange = self.program.observation("red", &red)?;
        let blue_exchange = self.program.observation("blue", &blue)?;
        let red_semantic_rate = red_exchange.rate().as_str().to_owned();
        let blue_semantic_rate = blue_exchange.rate().as_str().to_owned();
        let red_before = self.program.quantity("red_score")?;
        let blue_before = self.program.quantity("blue_score")?;
        // One native atomic ordered application prevents a half-accepted physical pair.
        let point = self
            .program
            .commit_ordered(pending.point, &[red_exchange, blue_exchange])?;
        let lifecycle = observation.outcome;
        let red_scored = self.program.quantity("red_score")? > red_before;
        let blue_scored = self.program.quantity("blue_score")? > blue_before;
        self.observations.push(PairReportObservation {
            physical: observation,
            red_semantic_rate,
            blue_semantic_rate,
            separation_m,
            accepted_point: point,
            red_scored,
            blue_scored,
        });
        self.pending = None;
        if lifecycle != IntervalOutcome::Completed || adverse {
            return self.program.halt(match lifecycle {
                IntervalOutcome::Cancelled => "cancelled",
                _ => "interrupted",
            });
        }
        Ok(point)
    }
    pub fn eligible(&self, body: &ParticipantObservation) -> Result<bool, MissionError> {
        validate_participant(body)?;
        self.program.eligible(
            body_up_z(body),
            body.position_m[2],
            body.fell,
            body.out_of_bounds,
        )
    }

    pub fn halt(&mut self, reason: &str) -> Result<Point, MissionError> {
        let point = self.program.halt(reason)?;
        self.pending = None;
        Ok(point)
    }
    fn measured_steps(&self) -> u64 {
        self.observations
            .last()
            .map_or(0, |o| o.physical.end_physics_step)
    }
    pub fn report(&self) -> Result<GameReport, MissionError> {
        let steps = Quantity::new(self.measured_steps());
        if self.program.quantity("red_steps")? != steps
            || self.program.quantity("blue_steps")? != steps
        {
            return Err(MissionError::InvalidObservation(
                "native participant clocks differ from accepted shared work",
            ));
        }
        Ok(GameReport {
            invocation: self.invocation,
            trial: self.trial,
            trial_id: format!("trial-{:04}", self.trial),
            seed: self.seed,
            physics_dt_ns: self.physics_dt_ns,
            point: self.program.point()?,
            status: self.program.status()?,
            red_score: self.program.quantity("red_score")?,
            blue_score: self.program.quantity("blue_score")?,
            played_rounds: self.program.quantity("played")?,
            completed_physics_steps: steps,
            observations: self.observations.clone(),
        })
    }
    pub fn export(&self, path: &Path) -> Result<Vec<u8>, MissionError> {
        self.program.export(path)
    }
}
#[derive(Serialize)]
struct Measurement {
    choice: Choice,
    outcome: &'static str,
    elapsed_steps: u64,
    displacement_along_start_m: f64,
    separation_m: f64,
    self_body_up_z: f64,
    self_height_m: f64,
    self_fell: bool,
    self_out_of_bounds: bool,
    opponent_body_up_z: f64,
    opponent_height_m: f64,
    opponent_fell: bool,
    opponent_out_of_bounds: bool,
}
fn measurement(
    choice: Choice,
    own: &ParticipantObservation,
    other: &ParticipantObservation,
    elapsed: u64,
    max: u64,
    lifecycle: IntervalOutcome,
    separation_m: f64,
) -> Measurement {
    let [w, x, y, z] = own.start_orientation_wxyz;
    let yaw = (2. * (w * z + x * y)).atan2(1. - 2. * (y * y + z * z));
    let outcome = if own.fell {
        "fall"
    } else if own.out_of_bounds {
        "out_of_bounds"
    } else if lifecycle == IntervalOutcome::Cancelled {
        "cancelled"
    } else if lifecycle == IntervalOutcome::Interrupted || elapsed < max {
        "interrupted"
    } else {
        "completed"
    };
    Measurement {
        choice,
        outcome,
        elapsed_steps: elapsed,
        displacement_along_start_m: (own.position_m[0] - own.start_position_m[0]) * yaw.cos()
            + (own.position_m[1] - own.start_position_m[1]) * yaw.sin(),
        separation_m,
        self_body_up_z: body_up_z(own),
        self_height_m: own.position_m[2],
        self_fell: own.fell,
        self_out_of_bounds: own.out_of_bounds,
        opponent_body_up_z: body_up_z(other),
        opponent_height_m: other.position_m[2],
        opponent_fell: other.fell,
        opponent_out_of_bounds: other.out_of_bounds,
    }
}
fn validate_participant(o: &ParticipantObservation) -> Result<(), MissionError> {
    if !o
        .start_position_m
        .iter()
        .chain(&o.position_m)
        .chain(&o.start_orientation_wxyz)
        .chain(&o.orientation_wxyz)
        .chain(&o.linear_velocity_mps)
        .all(|v| v.is_finite())
        || [o.start_orientation_wxyz, o.orientation_wxyz]
            .iter()
            .any(|q| (q.iter().map(|v| v * v).sum::<f64>() - 1.).abs() > 0.001)
    {
        return Err(MissionError::InvalidObservation(
            "finite normalized same-clock participant poses required",
        ));
    }
    Ok(())
}

fn body_up_z(o: &ParticipantObservation) -> f64 {
    let [_, x, y, _] = o.orientation_wxyz;
    1. - 2. * (x * x + y * y)
}

fn continues(previous: &ParticipantObservation, current: &ParticipantObservation) -> bool {
    previous
        .position_m
        .iter()
        .zip(current.start_position_m)
        .all(|(a, b)| (a - b).abs() <= 1e-6)
        && (previous
            .orientation_wxyz
            .iter()
            .zip(current.start_orientation_wxyz)
            .map(|(a, b)| a * b)
            .sum::<f64>()
            .abs()
            - 1.)
            .abs()
            <= 1e-6
}

/// Four independent semantic refs, driven by one bounded native paired worker.
pub struct GameBatch {
    invocation: InvocationId,
    world: crate::PairWorldSpec,
    models: crate::PairParticipants<String>,
    controllers: crate::PairParticipants<String>,
    trials: Vec<GameMission>,
    ready: Option<serde_json::Value>,
    pending: Option<Vec<PairCommand>>,
    sequence: u64,
    terminal: Option<MissionStatus>,
    interruption_reason: Option<&'static str>,
    last_measured_interval: Option<Vec<PairObservation>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameBatchReport {
    pub invocation_id: InvocationId,
    pub point: Point,
    pub status: MissionStatus,
    pub physics_dt_ns: u64,
    pub completed_physics_steps: Quantity,
    pub trials: Vec<GameReport>,
    pub worker_inputs: Option<serde_json::Value>,
    pub semantic_snapshot_visibility: &'static str,
    pub shared_adverse_policy: &'static str,
    pub interruption_reason: Option<&'static str>,
    pub unreported_physical_tail_known: bool,
    pub last_measured_interval: Option<Vec<PairObservation>>,
}

impl GameBatch {
    pub fn create(
        files: &SourceFiles,
        store: Store,
        invocation: InvocationId,
        world: crate::PairWorldSpec,
        models: crate::PairParticipants<String>,
        controllers: crate::PairParticipants<String>,
        evidence: crate::PairParticipants<ParticipantObservation>,
    ) -> Result<Self, MissionError> {
        if world.physics_dt_ns != 5_000_000
            || world.policy_decimation != 4
            || !world.spawn_yaw_jitter_degrees.is_finite()
            || !(0.0..=5.0).contains(&world.spawn_yaw_jitter_degrees)
            || world.seed > i32::MAX as u64
            || world.trial_seeds.iter().any(|seed| *seed > i32::MAX as u64)
        {
            return Err(MissionError::InvalidWorld(
                "paired source clock, seeds or spawn bounds are invalid",
            ));
        }
        let trials = world
            .trial_seeds
            .iter()
            .enumerate()
            .map(|(index, seed)| {
                GameMission::create(
                    files,
                    store.clone(),
                    invocation,
                    index as u8,
                    *seed,
                    world.physics_dt_ns,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        if !trials[0].eligible(&evidence.red)? || !trials[0].eligible(&evidence.blue)? {
            return Err(MissionError::InvalidWorld(
                "project declined the selected participant motion evidence",
            ));
        }
        Ok(Self {
            invocation,
            world,
            models,
            controllers,
            trials,
            ready: None,
            pending: None,
            sequence: 1,
            terminal: None,
            interruption_reason: None,
            last_measured_interval: None,
        })
    }
    fn input(&self, command: crate::WorkerCommand) -> crate::WorkerInput {
        crate::WorkerInput {
            protocol_version: crate::PROTOCOL_VERSION,
            invocation_id: self.invocation,
            command,
        }
    }
    pub fn initialize(&self) -> crate::WorkerInput {
        self.input(crate::WorkerCommand::InitializePairs {
            pair: Box::new(self.world.clone()),
        })
    }
    pub fn ready(&mut self, reply: crate::WorkerOutput) -> Result<(), MissionError> {
        if self.ready.is_some()
            || reply.protocol_version != crate::PROTOCOL_VERSION
            || reply.invocation_id != self.invocation
        {
            return Err(MissionError::Fence);
        }
        let crate::WorkerEvent::PairsReady { inputs } = reply.event else {
            return Err(MissionError::Protocol);
        };
        if inputs["physics_dt_ns"].as_u64() != Some(self.world.physics_dt_ns)
            || inputs["policy_decimation"].as_u64() != Some(u64::from(self.world.policy_decimation))
            || inputs["accepted_game_presentation"] != true
        {
            return Err(MissionError::InvalidObservation(
                "paired worker returned another clock or lacks native presentation acknowledgement",
            ));
        }
        for (name, model, controller) in [
            ("red", &self.models.red, &self.controllers.red),
            ("blue", &self.models.blue, &self.controllers.blue),
        ] {
            if inputs["controllers"][name]["robotUrdfSha256"].as_str() != Some(model.as_str())
                || inputs["controllers"][name]["controllerSha256"].as_str()
                    != Some(controller.as_str())
            {
                return Err(MissionError::InvalidObservation(
                    "paired worker loaded another model or controller",
                ));
            }
        }
        let memberships = inputs["membership"]
            .as_array()
            .filter(|rows| rows.len() == 4)
            .ok_or(MissionError::InvalidObservation(
                "four native trial memberships required",
            ))?;
        let conditions = inputs["initial_conditions"]
            .as_array()
            .filter(|rows| rows.len() == 4)
            .ok_or(MissionError::InvalidObservation(
                "four seeded initial conditions required",
            ))?;
        let measured = inputs["initial_measurements"]
            .as_array()
            .filter(|rows| rows.len() == 4)
            .ok_or(MissionError::InvalidObservation(
                "four measured initial states required",
            ))?;
        let mut worlds = std::collections::BTreeSet::new();
        for index in 0..4 {
            let id = format!("trial-{index:04}");
            let native = memberships[index]["nativeWorld"]
                .as_u64()
                .filter(|world| *world < 4)
                .ok_or(MissionError::InvalidObservation("invalid native world"))?;
            if memberships[index]["trialId"] != id
                || !worlds.insert(native)
                || memberships[index]["participants"]["red"].as_u64() != Some(native)
                || memberships[index]["participants"]["blue"].as_u64() != Some(native)
                || conditions[index]["trialId"] != id
                || conditions[index]["seed"].as_u64() != Some(self.world.trial_seeds[index])
                || conditions[index]["gymSeed"].as_u64() != Some(self.world.seed)
                || conditions[index]["spawnYawHalfWidthDegrees"].as_f64()
                    != Some(self.world.spawn_yaw_jitter_degrees)
                || conditions[index]["initializer"] != "python312-mt19937-red-blue-uniform-v1"
                || measured[index]["trialId"] != id
                || measured[index]["physicsStep"].as_u64() != Some(0)
            {
                return Err(MissionError::InvalidObservation(
                    "paired trial seed, world or initial clock differs",
                ));
            }
            let participants = measured[index]["participants"]
                .as_array()
                .filter(|rows| rows.len() == 2)
                .ok_or(MissionError::InvalidObservation(
                    "two initial participants required",
                ))?;
            for (member, name, spec) in [
                (0, "red", &self.world.participants.red),
                (1, "blue", &self.world.participants.blue),
            ] {
                if participants[member]["name"] != name
                    || participants[member]["nativePrim"]
                        != format!(
                            "/World/envs/env_{index}{}",
                            spec.robot_prim
                                .strip_prefix("/World")
                                .ok_or(MissionError::UnsupportedRequest)?
                        )
                {
                    return Err(MissionError::InvalidObservation(
                        "paired initial participant prim differs",
                    ));
                }
                let initial = initial_observation(&participants[member])?;
                validate_participant(&initial)?;
                let offset = conditions[index]["spawnYawOffsetsDegrees"][name]
                    .as_f64()
                    .filter(|value| {
                        value.is_finite() && value.abs() <= self.world.spawn_yaw_jitter_degrees
                    })
                    .ok_or(MissionError::InvalidObservation(
                        "invalid actual seeded yaw",
                    ))?;
                let _ = offset;
            }
        }
        self.ready = Some(inputs);
        Ok(())
    }
    pub fn request(&mut self, max_steps: u64) -> Result<Option<crate::WorkerInput>, MissionError> {
        if self.ready.is_none() {
            return Err(MissionError::NotReady);
        }
        if self.pending.is_some() {
            return Err(MissionError::Pending);
        }
        if self.terminal.is_some() {
            return Ok(None);
        }
        let mut commands = Vec::new();
        for trial in &mut self.trials {
            if let Some(command) = trial.request(max_steps.min(400))? {
                commands.push(command)
            }
        }
        if commands.is_empty() {
            let statuses = self
                .trials
                .iter()
                .map(|trial| Ok(trial.report()?.status))
                .collect::<Result<Vec<_>, MissionError>>()?;
            self.terminal = Some(
                if statuses
                    .iter()
                    .all(|status| *status == MissionStatus::Completed)
                {
                    MissionStatus::Completed
                } else if statuses.contains(&MissionStatus::Failed) {
                    MissionStatus::Failed
                } else if statuses.contains(&MissionStatus::Cancelled) {
                    MissionStatus::Cancelled
                } else {
                    MissionStatus::Interrupted
                },
            );
            return Ok(None);
        }
        if commands.len() != 4
            || commands.iter().any(|c| {
                c.start_physics_step != commands[0].start_physics_step
                    || c.max_physics_steps != commands[0].max_physics_steps
            })
        {
            self.interruption_reason = Some("trial_lifecycles_or_intervals_diverged");
            self.halt("interrupted")?;
            return Ok(None);
        }
        let trials = commands
            .iter()
            .map(|c| crate::PairTrialCommand {
                trial_id: format!("trial-{:04}", c.trial),
                round: c.round,
                red: [c.red.forward_mps, 0., c.red.yaw_radps],
                blue: [c.blue.forward_mps, 0., c.blue.yaw_radps],
            })
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| MissionError::UnsupportedRequest)?;
        let interval = crate::PairInterval {
            start_physics_step: commands[0].start_physics_step,
            max_physics_steps: commands[0].max_physics_steps,
            trials,
        };
        self.pending = Some(commands);
        Ok(Some(self.input(crate::WorkerCommand::AdvancePairs {
            sequence: Sequence(self.sequence),
            interval: Box::new(interval),
        })))
    }
    pub fn accept(&mut self, reply: crate::WorkerOutput) -> Result<Point, MissionError> {
        if reply.protocol_version != crate::PROTOCOL_VERSION
            || reply.invocation_id != self.invocation
        {
            return Err(MissionError::Fence);
        }
        let crate::WorkerEvent::PairsObserved { observation } = reply.event else {
            return Err(MissionError::Protocol);
        };
        let commands = self.pending.as_ref().ok_or(MissionError::NoPending)?;
        if observation.sequence != Sequence(self.sequence)
            || observation.start_physics_step != commands[0].start_physics_step
            || observation.end_physics_step < observation.start_physics_step
            || observation.end_physics_step - observation.start_physics_step
                > commands[0].max_physics_steps
        {
            return Err(MissionError::Fence);
        }
        // Validate every physical tuple before changing any independent semantic ref.
        for (index, row) in observation.trials.iter().enumerate() {
            if row.trial_id != format!("trial-{index:04}") || row.round != commands[index].round {
                return Err(MissionError::Fence);
            }
            validate_participant(&row.red.clone().into())?;
            validate_participant(&row.blue.clone().into())?;
            if self.sequence == 1 {
                let ready = &self.ready.as_ref().ok_or(MissionError::NotReady)?["initial_measurements"]
                    [index]["participants"];
                for (member, body) in [(0, &row.red), (1, &row.blue)] {
                    if !continues(&initial_observation(&ready[member])?, &body.clone().into()) {
                        return Err(MissionError::InvalidObservation(
                            "first interval changed the measured initial pose",
                        ));
                    }
                }
            }
        }
        let adverse = observation.trials.iter().any(|row| {
            row.red.fell || row.blue.fell || row.red.out_of_bounds || row.blue.out_of_bounds
        });
        if adverse {
            self.interruption_reason = Some("participant_adverse_shared_batch_stop");
        }
        let lifecycle = match observation.outcome {
            crate::PairIntervalOutcome::Cancelled => IntervalOutcome::Cancelled,
            crate::PairIntervalOutcome::Interrupted => IntervalOutcome::Interrupted,
            crate::PairIntervalOutcome::Completed if adverse => IntervalOutcome::Interrupted,
            _ => IntervalOutcome::Completed,
        };
        self.last_measured_interval = Some(
            observation
                .trials
                .iter()
                .enumerate()
                .map(|(index, row)| PairObservation {
                    invocation: self.invocation,
                    trial: index as u8,
                    sequence: commands[index].sequence,
                    round: row.round,
                    start_physics_step: observation.start_physics_step,
                    end_physics_step: observation.end_physics_step,
                    outcome: lifecycle,
                    red: row.red.clone().into(),
                    blue: row.blue.clone().into(),
                })
                .collect(),
        );
        for (index, row) in observation.trials.into_iter().enumerate() {
            self.trials[index].accept(PairObservation {
                invocation: self.invocation,
                trial: index as u8,
                sequence: commands[index].sequence,
                round: row.round,
                start_physics_step: observation.start_physics_step,
                end_physics_step: observation.end_physics_step,
                outcome: lifecycle,
                red: row.red.into(),
                blue: row.blue.into(),
            })?;
        }
        self.pending = None;
        self.sequence += 1;
        if lifecycle != IntervalOutcome::Completed {
            self.terminal = Some(if lifecycle == IntervalOutcome::Cancelled {
                MissionStatus::Cancelled
            } else {
                MissionStatus::Interrupted
            });
        }
        Ok(self.trials[0].report()?.point)
    }
    pub fn cancel_command(&self) -> Option<crate::WorkerInput> {
        self.pending.as_ref().map(|_| {
            self.input(crate::WorkerCommand::Cancel {
                sequence: Sequence(self.sequence),
            })
        })
    }

    /// Only a fully accepted four-ref interval can acknowledge a camera boundary.
    pub fn presentation_command(&self) -> Result<Option<crate::WorkerInput>, MissionError> {
        if self.pending.is_some() || self.sequence <= 1 {
            return Ok(None);
        }
        let mut rows = Vec::new();
        let mut step = None;
        for (index, trial) in self.trials.iter().enumerate() {
            let Some(observation) = trial.observations.last() else {
                return Ok(None);
            };
            if observation.physical.sequence != Sequence(self.sequence - 1)
                || step.is_some_and(|value| value != observation.physical.end_physics_step)
            {
                return Ok(None);
            }
            step = Some(observation.physical.end_physics_step);
            rows.push(crate::PairTrialPresentation {
                trial_id: format!("trial-{index:04}"),
                round: observation.physical.round,
                accepted_point: axionomy_studio_api::PointId::from(observation.accepted_point)
                    .to_string(),
                red_semantic_rate: observation.red_semantic_rate.clone(),
                blue_semantic_rate: observation.blue_semantic_rate.clone(),
                red_scored: observation.red_scored,
                blue_scored: observation.blue_scored,
            });
        }
        Ok(Some(self.input(crate::WorkerCommand::PresentPairs {
            presentation: Box::new(crate::PairPresentation {
                sequence: Sequence(self.sequence - 1),
                observed_physics_step: step.ok_or(MissionError::NoPending)?,
                trials: rows.try_into().map_err(|_| MissionError::Protocol)?,
            }),
        })))
    }
    pub fn halt(&mut self, reason: &str) -> Result<Point, MissionError> {
        let all_completed = self.trials.iter().all(|trial| {
            trial
                .report()
                .is_ok_and(|r| r.status == MissionStatus::Completed)
        });
        for trial in &mut self.trials {
            if matches!(
                trial.report()?.status,
                MissionStatus::Ready | MissionStatus::Pending
            ) {
                trial.halt(reason)?;
            }
        }
        self.pending = None;
        if !all_completed {
            self.terminal = Some(if reason == "cancelled" {
                MissionStatus::Cancelled
            } else {
                MissionStatus::Interrupted
            });
        }
        Ok(self.trials[0].report()?.point)
    }
    pub fn report(&self) -> Result<GameBatchReport, MissionError> {
        let trials = self
            .trials
            .iter()
            .map(GameMission::report)
            .collect::<Result<Vec<_>, _>>()?;
        let status = self.terminal.unwrap_or_else(|| {
            if trials
                .iter()
                .all(|trial| trial.status == MissionStatus::Completed)
            {
                MissionStatus::Completed
            } else if self.pending.is_some() {
                MissionStatus::Pending
            } else {
                MissionStatus::Ready
            }
        });
        let steps = trials
            .iter()
            .map(|trial| trial.completed_physics_steps)
            .min()
            .unwrap_or_else(|| Quantity::new(0));
        Ok(GameBatchReport {
            invocation_id: self.invocation,
            point: trials[0].point,
            status,
            physics_dt_ns: self.world.physics_dt_ns,
            completed_physics_steps: steps,
            trials,
            worker_inputs: self.ready.clone(),
            semantic_snapshot_visibility: "caller_owned_batch_all_four_live_refs",
            shared_adverse_policy: "stop_all_trials_on_any_physical_adverse_outcome",
            interruption_reason: self.interruption_reason,
            unreported_physical_tail_known: !matches!(
                status,
                MissionStatus::Cancelled | MissionStatus::Interrupted
            ),
            last_measured_interval: self.last_measured_interval.clone(),
        })
    }
    pub fn export(&self, path: &Path) -> Result<Vec<u8>, MissionError> {
        self.trials[0].export(path)
    }
}
impl From<crate::PairBodyMeasurement> for ParticipantObservation {
    fn from(value: crate::PairBodyMeasurement) -> Self {
        Self {
            start_position_m: value.start_position_m,
            start_orientation_wxyz: value.start_orientation_wxyz,
            position_m: value.position_m,
            orientation_wxyz: value.orientation_wxyz,
            linear_velocity_mps: value.linear_velocity_mps,
            fell: value.fell,
            out_of_bounds: value.out_of_bounds,
        }
    }
}
fn initial_observation(value: &serde_json::Value) -> Result<ParticipantObservation, MissionError> {
    fn vector<const N: usize>(value: &serde_json::Value) -> Result<[f64; N], MissionError> {
        let values = value.as_array().filter(|values| values.len() == N).ok_or(
            MissionError::InvalidObservation("initial vector is missing or malformed"),
        )?;
        let mut result = [0.; N];
        for (target, value) in result.iter_mut().zip(values) {
            *target = value.as_f64().filter(|value| value.is_finite()).ok_or(
                MissionError::InvalidObservation("initial vector is nonfinite or malformed"),
            )?;
        }
        Ok(result)
    }
    let position = vector(&value["positionTrialM"])?;
    let orientation = vector(&value["orientationWxyz"])?;
    Ok(ParticipantObservation {
        start_position_m: position,
        position_m: position,
        start_orientation_wxyz: orientation,
        orientation_wxyz: orientation,
        linear_velocity_mps: vector(&value["linearVelocityMps"])?,
        fell: value["fell"]
            .as_bool()
            .ok_or(MissionError::InvalidObservation(
                "initial fall state missing",
            ))?,
        out_of_bounds: value["outOfBounds"]
            .as_bool()
            .ok_or(MissionError::InvalidObservation(
                "initial boundary state missing",
            ))?,
    })
}
