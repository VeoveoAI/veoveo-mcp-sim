use crate::contract::*;
use axionomy::{Quantity, path, paths};
use axionomy_engine::{Engine, EngineError, ScriptState, source};
use axionomy_store::{Point, RefPath, Store, StoreError};
use serde::{Deserialize, Serialize};
use std::path::Path;

const MAX_PHYSICS_STEPS: u64 = 12_000;

#[derive(Debug, thiserror::Error)]
pub enum MissionError {
    #[error(transparent)]
    Source(#[from] source::Diagnostic),
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("invalid world binding: {0}")]
    InvalidWorld(&'static str),
    #[error("the worker has not supplied admitted readiness")]
    NotReady,
    #[error("the mission has a pending request")]
    Pending,
    #[error("the mission is terminal")]
    Terminal,
    #[error("the mission has no pending request")]
    NoPending,
    #[error("worker reply does not match the pending invocation, sequence or action")]
    Fence,
    #[error("unsupported worker protocol or unexpected event")]
    Protocol,
    #[error("invalid observation: {0}")]
    InvalidObservation(&'static str),
    #[error("the live semantic ref no longer matches the dispatched request")]
    SemanticFence,
    #[error("Rhai proposed a request outside this mission's bounded worker capability")]
    UnsupportedRequest,
    #[error("the snapshot destination already exists")]
    ExistingSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionStatus {
    Ready,
    Pending,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionReport {
    pub invocation_id: InvocationId,
    pub point: Point,
    pub status: MissionStatus,
    pub physics_dt_ns: u64,
    pub waypoint_prims: Waypoints,
    pub resolved_waypoints_m: Option<ResolvedWaypoints>,
    pub completed_physics_steps: Quantity,
    pub visited_a: Quantity,
    pub visited_b: Quantity,
    pub visited_dock: Quantity,
    pub observations: Vec<ReportObservation>,
    /// False: unreported physical work is unknown after interruption or cancellation.
    pub unreported_physical_tail_known: bool,
}

/// The retained Veoveo format has its own casing; private worker JSON stays unchanged.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportObservation {
    pub sequence: Sequence,
    pub waypoint: Waypoint,
    pub outcome: ObservedOutcome,
    pub completed_physics_steps: u64,
    pub dwell_physics_steps: u64,
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub arrival_distance_m: f64,
    #[serde(default)]
    pub semantic_rate: Option<String>,
    #[serde(default)]
    pub accepted_point: Option<String>,
    #[serde(default)]
    pub request_point: Option<String>,
}

impl From<Observation> for ReportObservation {
    fn from(value: Observation) -> Self {
        Self {
            sequence: value.sequence,
            waypoint: value.waypoint,
            outcome: value.outcome,
            completed_physics_steps: value.completed_physics_steps,
            dwell_physics_steps: value.dwell_physics_steps,
            position_m: value.position_m,
            orientation_wxyz: value.orientation_wxyz,
            linear_velocity_mps: value.linear_velocity_mps,
            arrival_distance_m: value.arrival_distance_m,
            semantic_rate: None,
            accepted_point: None,
            request_point: None,
        }
    }
}

struct Pending {
    sequence: Sequence,
    waypoint: Waypoint,
    expected: Point,
    max_physics_steps: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NavigationCommand {
    waypoint: Waypoint,
}

/// One private native semantic store and one nonresumable worker invocation.
pub struct Mission {
    engine: Engine,
    live: RefPath,
    invocation_id: InvocationId,
    world: WorldSpec,
    resolved_waypoints: Option<ResolvedWaypoints>,
    package_version: axionomy_engine::Version,
    pending: Option<Pending>,
    next_sequence: u64,
    observations: Vec<ReportObservation>,
}

impl Mission {
    pub fn create(
        files: &source::SourceFiles,
        store: Store,
        invocation_id: InvocationId,
        world: WorldSpec,
    ) -> Result<Self, MissionError> {
        validate_world(&world)?;
        if world.control_mode != ControlMode::WaypointNavigation {
            return Err(MissionError::InvalidWorld("navigation capability required"));
        }
        let built = source::build(files)?;
        built.export(&store)?;
        let engine = Engine::new(store)?;
        let start = engine.referred(&path!("inspection/start"))?;
        let live: RefPath = format!("inspection/live/{}", invocation_id.0.simple())
            .parse()
            .expect("a UUID under a literal path is a valid native ref");
        engine.refer(&live, start)?;
        Ok(Self {
            engine,
            live,
            invocation_id,
            world,
            resolved_waypoints: None,
            package_version: built.version,
            pending: None,
            next_sequence: 1,
            observations: Vec::new(),
        })
    }

    pub fn initialize(&self) -> WorkerInput {
        self.input(WorkerCommand::Initialize {
            world: Box::new(self.world.clone()),
        })
    }

    /// Bind the worker's actual composed-stage translations once, before dispatch.
    pub fn ready(&mut self, output: WorkerOutput) -> Result<(), MissionError> {
        if output.protocol_version != PROTOCOL_VERSION || self.resolved_waypoints.is_some() {
            return Err(MissionError::Protocol);
        }
        if output.invocation_id != self.invocation_id {
            return Err(MissionError::Fence);
        }
        let WorkerEvent::Ready { waypoints } = output.event else {
            return Err(MissionError::Protocol);
        };
        let waypoints = ResolvedWaypoints::from_map(&waypoints).ok_or(MissionError::Protocol)?;
        if ![waypoints.a, waypoints.b, waypoints.dock]
            .into_iter()
            .flatten()
            .all(f64::is_finite)
        {
            return Err(MissionError::InvalidWorld(
                "finite resolved USD waypoint coordinates",
            ));
        }
        if self.report()?.status != MissionStatus::Ready {
            return Err(MissionError::Terminal);
        }
        self.resolved_waypoints = Some(waypoints);
        Ok(())
    }

    /// Commits the native Rhai proposal before returning work for dispatch.
    /// A failed/uncertain send must interrupt, never call this to repeat physics.
    pub fn request(&mut self, max_physics_steps: u64) -> Result<WorkerInput, MissionError> {
        if self.resolved_waypoints.is_none() {
            return Err(MissionError::NotReady);
        }
        if self.pending.is_some() {
            return Err(MissionError::Pending);
        }
        if max_physics_steps < self.world.acceptance.dwell_physics_steps
            || max_physics_steps > MAX_PHYSICS_STEPS
        {
            return Err(MissionError::InvalidWorld("request physics-step budget"));
        }
        let at = self.point()?;
        let reached = self.engine.reach(at)?;
        if terminal(&reached.state.economy).is_some() {
            return Err(MissionError::Terminal);
        }
        let proposal: paths::Exchange = self.engine.call(
            &path!("inspection"),
            "request",
            (
                ScriptState::new(reached.state.economy.clone()),
                axionomy_engine::Random::new(self.world.seed),
            ),
        )?;
        let command: rhai::Map = self.engine.call(
            &path!("inspection"),
            "command",
            (proposal.rate().as_str().to_owned(),),
        )?;
        let command: NavigationCommand =
            rhai::serde::from_dynamic(&rhai::Dynamic::from_map(command))
                .map_err(|_| MissionError::UnsupportedRequest)?;
        let waypoint = command.waypoint;
        if proposal.units() != Quantity::new(1)
            || proposal.bindings().len() != 1
            || proposal.bindings().get(&path!("mission")) != Some(&path!("mission"))
            || !proposal.parameters().is_empty()
        {
            return Err(MissionError::UnsupportedRequest);
        }
        let sequence = Sequence(self.next_sequence);
        let next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(MissionError::UnsupportedRequest)?;
        let committed = self.commit(at, proposal)?;
        self.pending = Some(Pending {
            sequence,
            waypoint,
            expected: committed,
            max_physics_steps,
        });
        self.next_sequence = next_sequence;
        Ok(self.input(WorkerCommand::Navigate {
            sequence,
            waypoint,
            max_physics_steps,
        }))
    }

    /// Accepts a correlated observation exactly once in semantic history.
    /// This does not assert exactly-once physical execution.
    pub fn accept(&mut self, output: WorkerOutput) -> Result<Point, MissionError> {
        if output.protocol_version != PROTOCOL_VERSION {
            return Err(MissionError::Protocol);
        }
        let WorkerEvent::Observed { observation } = output.event else {
            return Err(MissionError::Protocol);
        };
        let pending = self.pending.as_ref().ok_or(MissionError::NoPending)?;
        if output.invocation_id != self.invocation_id
            || observation.sequence != pending.sequence
            || observation.waypoint != pending.waypoint
        {
            return Err(MissionError::Fence);
        }
        if self.point()? != pending.expected {
            return Err(MissionError::SemanticFence);
        }
        validate_observation(
            &self.world,
            self.resolved_waypoints
                .as_ref()
                .ok_or(MissionError::NotReady)?,
            pending,
            &observation,
        )?;
        let measurement = rhai::serde::to_dynamic(&observation).map_err(|_| {
            MissionError::InvalidObservation("measurement cannot enter the native script host")
        })?;
        let exchange: paths::Exchange = self.engine.call(
            &path!("inspection"),
            "observe",
            (pending.waypoint.as_str().to_owned(), measurement),
        )?;
        if exchange.units() != Quantity::new(1)
            || exchange.parameters().get(&path!("physics-steps"))
                != Some(&Quantity::new(observation.completed_physics_steps))
        {
            return Err(MissionError::InvalidObservation(
                "native observation must retain the actual measured physics steps",
            ));
        }
        let rate = exchange.rate().as_str().to_owned();
        let point = self.commit(pending.expected, exchange)?;
        let mut retained = ReportObservation::from(observation);
        retained.semantic_rate = Some(rate);
        retained.accepted_point = Some(axionomy_studio_api::PointId::from(point).to_string());
        retained.request_point =
            Some(axionomy_studio_api::PointId::from(pending.expected).to_string());
        self.observations.push(retained);
        self.pending = None;
        Ok(point)
    }

    /// Produces an optional cooperative stop message; the Task owner still kills/reaps.
    pub fn cancel_command(&self) -> Option<WorkerInput> {
        self.pending.as_ref().map(|pending| {
            self.input(WorkerCommand::Cancel {
                sequence: pending.sequence,
            })
        })
    }

    /// Call after the execution owner has stopped and reaped the worker.
    pub fn cancelled(&mut self) -> Result<Point, MissionError> {
        self.close("cancel")
    }

    /// Call on uncertain dispatch, malformed current output, crash or lost execution.
    /// Native history records interruption, not a fabricated physical failure.
    pub fn interrupted(&mut self) -> Result<Point, MissionError> {
        self.close("interrupt")
    }

    pub fn point(&self) -> Result<Point, MissionError> {
        Ok(self.engine.referred(&self.live)?)
    }

    pub fn report(&self) -> Result<MissionReport, MissionError> {
        let point = self.point()?;
        let reached = self.engine.reach(point)?;
        let economy = &reached.state.economy;
        let status = terminal(economy).unwrap_or_else(|| {
            if [Waypoint::A, Waypoint::B, Waypoint::Dock]
                .into_iter()
                .any(|waypoint| {
                    balance(economy, &format!("pending/{}", waypoint.as_str())) != Quantity::ZERO
                })
            {
                MissionStatus::Pending
            } else {
                MissionStatus::Ready
            }
        });
        Ok(MissionReport {
            invocation_id: self.invocation_id,
            point,
            status,
            physics_dt_ns: self.world.physics_dt_ns,
            waypoint_prims: Waypoints::from_map(&self.world.waypoints)
                .expect("validated navigation world"),
            resolved_waypoints_m: self.resolved_waypoints.clone(),
            completed_physics_steps: balance(economy, "physics-steps"),
            visited_a: balance(economy, "visited/a"),
            visited_b: balance(economy, "visited/b"),
            visited_dock: balance(economy, "visited/dock"),
            observations: self.observations.clone(),
            unreported_physical_tail_known: !matches!(
                status,
                MissionStatus::Pending | MissionStatus::Cancelled | MissionStatus::Interrupted
            ),
        })
    }

    /// Exports through the native package API, closes the destination, then reads bytes.
    /// This semantic artifact alone cannot resume physical execution.
    pub fn export_semantic_snapshot(&self, destination: &Path) -> Result<Vec<u8>, MissionError> {
        if destination.exists() {
            return Err(MissionError::ExistingSnapshot);
        }
        let store = Store::open(destination)?;
        self.engine.export(
            &path!("inspection"),
            self.package_version,
            self.engine.named_under(&path!("inspection"))?,
            &store,
        )?;
        drop(store);
        Ok(std::fs::read(destination)?)
    }

    fn close(&mut self, operation: &'static str) -> Result<Point, MissionError> {
        let at = self.point()?;
        let reached = self.engine.reach(at)?;
        let economy = &reached.state.economy;
        if terminal(economy).is_some() {
            return Err(MissionError::Terminal);
        }
        let exchange: paths::Exchange = self.engine.call(
            &path!("inspection"),
            "halt",
            (ScriptState::new(economy.clone()), operation.to_owned()),
        )?;
        if exchange.units() != Quantity::new(1) || !exchange.parameters().is_empty() {
            return Err(MissionError::UnsupportedRequest);
        }
        let point = self.commit(at, exchange)?;
        self.pending = None;
        Ok(point)
    }

    fn commit(&self, expected: Point, exchange: paths::Exchange) -> Result<Point, MissionError> {
        let to = self.engine.apply(expected, &[exchange])?;
        self.engine.advance(&self.live, expected, to)?;
        Ok(to)
    }

    fn input(&self, command: WorkerCommand) -> WorkerInput {
        WorkerInput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: self.invocation_id,
            command,
        }
    }
}

fn balance(economy: &paths::Economy, asset: &str) -> Quantity {
    economy.balance(
        &path!("mission"),
        &asset.parse().expect("literal mission asset path"),
    )
}

fn terminal(economy: &paths::Economy) -> Option<MissionStatus> {
    [
        ("completed", MissionStatus::Completed),
        ("failed", MissionStatus::Failed),
        ("cancelled", MissionStatus::Cancelled),
        ("interrupted", MissionStatus::Interrupted),
    ]
    .into_iter()
    .find_map(|(asset, status)| (balance(economy, asset) != Quantity::ZERO).then_some(status))
}

pub(crate) fn validate_world(world: &WorldSpec) -> Result<(), MissionError> {
    if !world.stage_path.is_absolute()
        || !world.controller_checkpoint_path.is_absolute()
        || !world.robot_asset_path.is_absolute()
    {
        return Err(MissionError::InvalidWorld(
            "private file paths must be absolute",
        ));
    }
    if world.physics_dt_ns != 5_000_000 || world.policy_decimation != 4 {
        return Err(MissionError::InvalidWorld(
            "this binding requires 200 Hz physics and 50 Hz policy",
        ));
    }
    let gates = &world.acceptance;
    if !world
        .spawn_position_m
        .into_iter()
        .chain(world.spawn_orientation_wxyz)
        .all(f64::is_finite)
        || (world
            .spawn_orientation_wxyz
            .into_iter()
            .map(|v| v * v)
            .sum::<f64>()
            - 1.0)
            .abs()
            > 0.001
    {
        return Err(MissionError::InvalidWorld(
            "finite spawn pose with unit orientation",
        ));
    }
    if !gates.arrival_radius_m.is_finite()
        || gates.arrival_radius_m <= 0.0
        || !gates.stopped_speed_mps.is_finite()
        || gates.stopped_speed_mps <= 0.0
        || !gates.minimum_body_up_z.is_finite()
        || !(0.0..=1.0).contains(&gates.minimum_body_up_z)
        || gates.dwell_physics_steps == 0
        || gates.dwell_physics_steps > MAX_PHYSICS_STEPS
    {
        return Err(MissionError::InvalidWorld("arrival acceptance gates"));
    }
    if world.control_mode == ControlMode::WaypointNavigation
        && Waypoints::from_map(&world.waypoints).is_none()
        || world.control_mode == ControlMode::BodyVelocity && !world.waypoints.is_empty()
    {
        return Err(MissionError::InvalidWorld(
            "waypoint binding differs from control capability",
        ));
    }
    let mut prims = std::collections::BTreeSet::new();
    for prim in
        std::iter::once(&world.robot_prim).chain(world.waypoints.values().map(|goal| &goal.prim))
    {
        if !prim.starts_with("/World/") || prim.contains(['\n', '\r', '\0']) || !prims.insert(prim)
        {
            return Err(MissionError::InvalidWorld(
                "unique admitted absolute prim names",
            ));
        }
    }
    Ok(())
}

fn validate_observation(
    world: &WorldSpec,
    waypoints: &ResolvedWaypoints,
    pending: &Pending,
    observation: &Observation,
) -> Result<(), MissionError> {
    if observation.outcome == ObservedOutcome::Timeout
        && observation.completed_physics_steps != pending.max_physics_steps
    {
        return Err(MissionError::InvalidObservation(
            "physical timeout did not exhaust its step budget",
        ));
    }
    if observation.completed_physics_steps > pending.max_physics_steps
        || observation.dwell_physics_steps > observation.completed_physics_steps
    {
        return Err(MissionError::InvalidObservation(
            "physics-step or dwell budget",
        ));
    }
    if !observation
        .position_m
        .into_iter()
        .chain(observation.orientation_wxyz)
        .chain(observation.linear_velocity_mps)
        .chain([observation.arrival_distance_m])
        .all(f64::is_finite)
    {
        return Err(MissionError::InvalidObservation("nonfinite measurement"));
    }
    let [w, x, y, z] = observation.orientation_wxyz;
    let norm = w * w + x * x + y * y + z * z;
    if (norm - 1.0).abs() > 0.001 {
        return Err(MissionError::InvalidObservation(
            "orientation must be a unit quaternion",
        ));
    }
    let goal = waypoints.get(pending.waypoint);
    let distance = (observation.position_m[0] - goal[0]).hypot(observation.position_m[1] - goal[1]);
    if !distance.is_finite() || (distance - observation.arrival_distance_m).abs() > 0.0001 {
        return Err(MissionError::InvalidObservation(
            "distance disagrees with reported position",
        ));
    }
    if observation.outcome == ObservedOutcome::Arrived {
        let [vx, vy, vz] = observation.linear_velocity_mps;
        let speed = vx.hypot(vy).hypot(vz);
        let body_up_z = 1.0 - 2.0 * (x * x + y * y);
        let gates = &world.acceptance;
        if distance > gates.arrival_radius_m
            || speed > gates.stopped_speed_mps
            || body_up_z < gates.minimum_body_up_z
            || observation.dwell_physics_steps < gates.dwell_physics_steps
        {
            return Err(MissionError::InvalidObservation(
                "arrival, stop, upright or dwell gate",
            ));
        }
    }
    Ok(())
}
