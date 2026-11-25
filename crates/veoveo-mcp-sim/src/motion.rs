//! An ordinary bounded-motion mission. Native project Rhai owns gate order and verdicts.
use crate::{MissionError, MissionStatus, contract::*, program::Program};
use axionomy::Quantity;
use axionomy_engine::source::SourceFiles;
use axionomy_store::{Point, Store};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub struct MotionMission {
    program: Program,
    world: WorldSpec,
    invocation: InvocationId,
    ready: bool,
    sequence: u64,
    pending: Option<Pending>,
    observations: Vec<MotionReportObservation>,
}
struct Pending {
    sequence: Sequence,
    action: String,
    point: Point,
    max_steps: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    forward_mps: f64,
    yaw_radps: f64,
    max_steps: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionReport {
    pub invocation_id: InvocationId,
    pub point: Point,
    pub status: MissionStatus,
    pub physics_dt_ns: u64,
    pub completed_physics_steps: Quantity,
    pub observations: Vec<MotionReportObservation>,
    pub unreported_physical_tail_known: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MotionReportObservation {
    pub sequence: Sequence,
    pub action: String,
    pub outcome: MotionOutcome,
    pub completed_physics_steps: u64,
    pub upright_slow_dwell_steps: u64,
    pub displacement_along_start_m: f64,
    pub signed_yaw_rad: f64,
    pub start_position_m: [f64; 3],
    pub start_orientation_wxyz: [f64; 4],
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub fell: bool,
    pub out_of_bounds: bool,
    pub semantic_rate: String,
    #[serde(default)]
    pub accepted_point: Option<String>,
    #[serde(default)]
    pub request_point: Option<String>,
    pub native_status_after: MissionStatus,
}
impl MotionMission {
    pub fn create(
        files: &SourceFiles,
        store: Store,
        invocation: InvocationId,
        world: WorldSpec,
    ) -> Result<Self, MissionError> {
        crate::mission::validate_world(&world)?;
        if world.control_mode != ControlMode::BodyVelocity {
            return Err(MissionError::InvalidWorld(
                "body velocity capability required",
            ));
        }
        Ok(Self {
            program: Program::create(files, store, invocation, world.seed)?,
            world,
            invocation,
            ready: false,
            sequence: 1,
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
        self.input(WorkerCommand::Initialize {
            world: Box::new(self.world.clone()),
        })
    }
    pub fn ready(&mut self, output: WorkerOutput) -> Result<(), MissionError> {
        if output.protocol_version != PROTOCOL_VERSION || self.ready {
            return Err(MissionError::Protocol);
        }
        if output.invocation_id != self.invocation {
            return Err(MissionError::Fence);
        }
        match output.event {
            WorkerEvent::Ready { waypoints } if waypoints.is_empty() => {}
            _ => return Err(MissionError::Protocol),
        }
        if self.program.status()? != MissionStatus::Ready {
            return Err(MissionError::Terminal);
        }
        self.ready = true;
        Ok(())
    }
    pub fn request(&mut self, max_steps: u64) -> Result<WorkerInput, MissionError> {
        if !self.ready {
            return Err(MissionError::NotReady);
        }
        if self.pending.is_some() {
            return Err(MissionError::Pending);
        }
        if self.sequence > 64 {
            return Err(MissionError::UnsupportedRequest);
        }
        let point = self.program.point()?;
        let proposal = self.program.proposal()?;
        let action = proposal
            .rate()
            .as_str()
            .strip_prefix("request/")
            .filter(|action| {
                !action.is_empty()
                    && action.len() <= 64
                    && action
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            .ok_or(MissionError::UnsupportedRequest)?
            .to_owned();
        let command: Command = self.program.command(&action)?;
        if ![command.forward_mps, command.yaw_radps]
            .into_iter()
            .all(|v| v.is_finite() && v.abs() <= 1.)
            || command.max_steps == 0
            || command.max_steps > max_steps
            || command.max_steps > 12000
        {
            return Err(MissionError::UnsupportedRequest);
        }
        let point = self.program.commit(point, proposal)?;
        let sequence = Sequence(self.sequence);
        self.sequence += 1;
        self.pending = Some(Pending {
            sequence,
            action: action.clone(),
            point,
            max_steps: command.max_steps,
        });
        Ok(self.input(WorkerCommand::Control {
            sequence,
            action,
            velocity_mps_radps: [command.forward_mps, 0., command.yaw_radps],
            max_physics_steps: command.max_steps,
        }))
    }
    pub fn accept(&mut self, output: WorkerOutput) -> Result<Point, MissionError> {
        if output.protocol_version != PROTOCOL_VERSION {
            return Err(MissionError::Protocol);
        }
        let WorkerEvent::Controlled { observation: o } = output.event else {
            return Err(MissionError::Protocol);
        };
        let pending = self.pending.as_ref().ok_or(MissionError::NoPending)?;
        if output.invocation_id != self.invocation
            || o.sequence != pending.sequence
            || o.action != pending.action
        {
            return Err(MissionError::Fence);
        }
        if self.program.point()? != pending.point {
            return Err(MissionError::SemanticFence);
        }
        validate(&self.world, &o, pending.max_steps)?;
        let exchange = self.program.observation(&o.action, &o)?;
        let semantic_rate = exchange.rate().as_str().to_owned();
        let point = self.program.commit(pending.point, exchange)?;
        let status = self.program.status()?;
        let request_point = axionomy_studio_api::PointId::from(pending.point).to_string();
        self.pending = None;
        self.observations.push(MotionReportObservation {
            sequence: o.sequence,
            action: o.action,
            outcome: o.outcome,
            completed_physics_steps: o.elapsed_steps,
            upright_slow_dwell_steps: o.upright_slow_dwell_steps,
            displacement_along_start_m: o.displacement_along_start_m,
            signed_yaw_rad: o.signed_yaw_rad,
            start_position_m: o.start_position_m,
            start_orientation_wxyz: o.start_orientation_wxyz,
            position_m: o.position_m,
            orientation_wxyz: o.orientation_wxyz,
            linear_velocity_mps: o.linear_velocity_mps,
            fell: o.fell,
            out_of_bounds: o.out_of_bounds,
            semantic_rate,
            accepted_point: Some(axionomy_studio_api::PointId::from(point).to_string()),
            request_point: Some(request_point),
            native_status_after: status,
        });
        Ok(point)
    }
    pub fn cancel_command(&self) -> Option<WorkerInput> {
        self.pending.as_ref().map(|p| {
            self.input(WorkerCommand::Cancel {
                sequence: p.sequence,
            })
        })
    }
    pub fn cancelled(&mut self) -> Result<Point, MissionError> {
        let point = self.program.halt("cancelled")?;
        self.pending = None;
        Ok(point)
    }
    pub fn interrupted(&mut self) -> Result<Point, MissionError> {
        let point = self.program.halt("interrupted")?;
        self.pending = None;
        Ok(point)
    }
    pub fn report(&self) -> Result<MotionReport, MissionError> {
        let measured = Quantity::new(
            self.observations
                .iter()
                .map(|o| o.completed_physics_steps)
                .sum::<u64>(),
        );
        let semantic = self.program.physics_steps()?;
        if measured != semantic {
            return Err(MissionError::InvalidObservation(
                "native clock differs from accepted measured work",
            ));
        }
        let status = self.program.status()?;
        Ok(MotionReport {
            invocation_id: self.invocation,
            point: self.program.point()?,
            status,
            physics_dt_ns: self.world.physics_dt_ns,
            completed_physics_steps: semantic,
            observations: self.observations.clone(),
            unreported_physical_tail_known: self.ready
                && self.pending.is_none()
                && !self.observations.is_empty()
                && matches!(status, MissionStatus::Completed | MissionStatus::Failed),
        })
    }
    pub fn export(&self, path: &Path) -> Result<Vec<u8>, MissionError> {
        self.program.export(path)
    }
}
fn validate(world: &WorldSpec, o: &MotionObservation, max: u64) -> Result<(), MissionError> {
    let invalid =
        || MissionError::InvalidObservation("bounded finite native motion measurements required");
    if o.elapsed_steps > max
        || o.upright_slow_dwell_steps > o.elapsed_steps
        || o.outcome == MotionOutcome::Completed && o.elapsed_steps != max
        || o.fell != (o.outcome == MotionOutcome::Fall)
        || o.out_of_bounds != (o.outcome == MotionOutcome::OutOfBounds)
        || !o
            .start_position_m
            .iter()
            .chain(&o.start_orientation_wxyz)
            .chain(&o.position_m)
            .chain(&o.orientation_wxyz)
            .chain(&o.linear_velocity_mps)
            .chain([&o.displacement_along_start_m, &o.signed_yaw_rad])
            .all(|v| v.is_finite())
        || [o.start_orientation_wxyz, o.orientation_wxyz]
            .iter()
            .any(|q| (q.iter().map(|v| v * v).sum::<f64>() - 1.).abs() > 0.001)
    {
        return Err(invalid());
    }
    let [sw, sx, sy, sz] = o.start_orientation_wxyz;
    let heading = (2. * (sw * sz + sx * sy)).atan2(1. - 2. * (sy * sy + sz * sz));
    let displacement = (o.position_m[0] - o.start_position_m[0]) * heading.cos()
        + (o.position_m[1] - o.start_position_m[1]) * heading.sin();
    if (displacement - o.displacement_along_start_m).abs() > 1e-5 {
        return Err(invalid());
    }
    let [_, x, y, _] = o.orientation_wxyz;
    let upright =
        1. - 2. * (x * x + y * y) >= world.acceptance.minimum_body_up_z && o.position_m[2] >= 0.15;
    if o.outcome == MotionOutcome::Completed && !upright
        || o.outcome == MotionOutcome::Fall && upright
        || o.upright_slow_dwell_steps > 0
            && (!upright
                || o.linear_velocity_mps
                    .iter()
                    .map(|v| v * v)
                    .sum::<f64>()
                    .sqrt()
                    > world.acceptance.stopped_speed_mps + 1e-6)
    {
        return Err(invalid());
    }
    Ok(())
}
