//! Fixed-step Bevy host. Nexus owns the integrated physical state.
#[cfg(test)]
mod continuation;
#[cfg(test)]
mod move_qualification;
mod move_tick;
mod physical_fork;

use super::{
    AuthoredRoute, InputDigests, Loaded, Rover, Rules, Scenario, TickRover,
    assembly::SolvedAssembly,
    economy,
    ledger::{Delivery, Ledger},
    live::{Command, Inbox, Reply, RunLease, TICKS_PER_SECOND},
    vehicle,
};
use crate::api::assembly::PartLayout;
use crate::api::live::{
    AppliedReroute, GeographicAnchor, NEXUS_FRAME, ObservationFrame, ObservedVehicle,
    PoseObservation, REROUTES_PER_SOURCE, RerouteVehicle,
};
use crate::api::{
    Digest as SimDigest,
    replay::{RECORDING_FORMAT, RouteAncestor, route_run},
};
use anyhow::{Context, Result, ensure};
use bevy_app::{App, FixedUpdate};
use bevy_ecs::system::NonSendMut;
use khal::backend::{Backend, GpuBackend, WebGpu};
use nexus3d::{
    prelude::{BuiltInNexusPipeline, NexusCapacities, NexusState, RbdCoupling},
    rapier::prelude::{
        ColliderBuilder, FixedJointBuilder, InteractionGroups, JointAxis, RigidBodyBuilder,
    },
    rbd::{
        math::{Pose, Vec3},
        shaders::{dynamics::MultibodyInfo, queries::MAX_MANIFOLD_POINTS},
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

const DT_S: f32 = 1.0 / TICKS_PER_SECOND as f32;
const MAX_SETTLED_SPEED_MPS: f32 = 0.18;
const GROUND_TOP_M: f32 = 0.0;
const GRAVITY_MPS2: f32 = 9.81;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Recording {
    format: &'static str,
    frame: &'static str,
    pub invocation: veoveo_types::TaskId,
    ticks_per_second: u32,
    pub input_digests: InputDigests,
    geographic_anchor: Option<GeographicAnchor>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    route_ancestors: Vec<RouteAncestor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuation_id: Option<SimDigest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_economy: Option<crate::history::nexus::EconomyDescription>,
    vehicles: Vec<VehicleDescription>,
    pub frames: Vec<ObservationFrame>,
    reroutes: Vec<AppliedReroute>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    authored_reroutes: Vec<AuthoredReroute>,
    pub deliveries: Vec<Delivery>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub native_moves: Vec<economy::AppliedMove>,
    pub mission_outcome: &'static str,
    #[serde(skip)]
    pub native_head: axionomy_store::Point,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AuthoredReroute {
    source_tick: u32,
    run: veoveo_types::TaskId,
    command_id: uuid::Uuid,
    entity: String,
    destination_xz_m: [f32; 2],
    disposition: AuthoredDisposition,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum AuthoredDisposition {
    Applied,
    Superseded,
    RunFinished,
    LimitReached,
}

struct ScheduledReroute {
    source_tick: u32,
    request: RerouteVehicle,
}

impl ScheduledReroute {
    fn new(run: veoveo_types::TaskId, source_tick: u32, route: AuthoredRoute) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"ai.veoveo.sim.on_tick\0");
        hash.update(run.to_string());
        hash.update(source_tick.to_be_bytes());
        let digest = hash.finalize();
        let mut bytes: [u8; 16] = digest[..16].try_into().expect("truncated SHA-256");
        bytes[6] = bytes[6] & 0x0f | 0x80;
        bytes[8] = bytes[8] & 0x3f | 0x80;
        Self {
            source_tick,
            request: RerouteVehicle {
                run,
                command_id: uuid::Uuid::from_bytes(bytes),
                entity: route.entity,
                destination_xz_m: route.destination_xz_m,
            },
        }
    }

    fn finish(self, disposition: AuthoredDisposition) -> AuthoredReroute {
        AuthoredReroute {
            source_tick: self.source_tick,
            run: self.request.run,
            command_id: self.request.command_id,
            entity: self.request.entity,
            destination_xz_m: self.request.destination_xz_m,
            disposition,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VehicleDescription {
    #[serde(flatten)]
    rover: Rover,
    half_extents_m: [f32; 3],
    mass_kg: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parts: Vec<PartLayout>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_link: Option<String>,
}

#[cfg(test)]
pub(super) fn run(
    loaded: Loaded,
    task: veoveo_types::TaskId,
    store_path: &Path,
    stop: &CancellationToken,
    live: Option<RunLease>,
) -> Result<Recording> {
    run_with_parent(loaded, task, store_path, stop, live, None, None)
}

pub(super) fn run_with_parent(
    loaded: Loaded,
    task: veoveo_types::TaskId,
    store_path: &Path,
    stop: &CancellationToken,
    live: Option<RunLease>,
    parent: Option<super::fork::Evidence>,
    starting_move: Option<crate::api::ForkMove>,
) -> Result<Recording> {
    let mut task_state = match parent {
        Some(parent) => Simulation::continue_from(loaded, task, store_path, stop, parent)?,
        None => Simulation::new(loaded, task, store_path)?,
    };
    if let Some(choice) = starting_move {
        let at = task_state.ledger.head()?;
        task_state.initial_move = Some(
            task_state
                .prepare_move(choice.request(task, at)?)
                .map_err(|error| anyhow::anyhow!("{}", error.message))?,
        );
    }
    task_state.live = live;
    task_state.publish(&[]);
    let mut app = App::new();
    app.insert_non_send(task_state)
        .add_systems(FixedUpdate, step);
    let period = Duration::from_secs_f64(1.0 / f64::from(TICKS_PER_SECOND));
    while !stop.is_cancelled() && !app.world().non_send::<Simulation>().finished() {
        let started = Instant::now();
        app.world_mut().run_schedule(FixedUpdate);
        if app.world().non_send::<Simulation>().live.is_some() {
            std::thread::sleep(period.saturating_sub(started.elapsed()));
        }
    }
    let mut state = app
        .world_mut()
        .remove_non_send::<Simulation>()
        .expect("the Bevy app owns its simulation");
    if let Some(error) = state.error.take() {
        return Err(error);
    }
    state.finish_pending_reroute();
    state.recording.mission_outcome = if state.recording.deliveries.len() == state.vehicles.len() {
        "completed"
    } else if stop.is_cancelled() {
        "cancelled"
    } else {
        "failed"
    };
    state.recording.native_head = state.ledger.head()?;
    Ok(state.recording)
}

fn step(mut sim: NonSendMut<Simulation>) {
    if let Err(error) = sim.tick() {
        sim.error = Some(error);
    }
}

struct Simulation {
    backend: GpuBackend,
    state: NexusState,
    pipeline: BuiltInNexusPipeline,
    rules: Rules,
    economics: Option<economy::Authored>,
    ledger: Ledger,
    vehicles: Vec<Vehicle>,
    recording: Recording,
    max_ticks: u32,
    tick: u32,
    error: Option<anyhow::Error>,
    live: Option<RunLease>,
    pending_reroute: Option<ScheduledReroute>,
    caller_reroutes: usize,
    script_reroutes: usize,
    initial_move: Option<move_tick::PreparedMove>,
}

struct Vehicle {
    rover: Rover,
    model: vehicle::Vehicle,
    slot: usize,
    multibody: u32,
    link: u32,
    assembly: Option<SolvedAssembly>,
    pose: Pose,
    velocity: Vec3,
    yaw_rate: f32,
    settled: u32,
    delivered_tick: Option<u32>,
}

impl Simulation {
    fn new(loaded: Loaded, task: veoveo_types::TaskId, store_path: &Path) -> Result<Self> {
        let Loaded {
            scenario,
            rules,
            mut rovers,
            digests,
            economics,
        } = loaded;
        let Scenario {
            vehicles,
            max_ticks,
            geographic_anchor,
            native_economy: _,
        } = scenario;
        let webgpu = pollster::block_on(WebGpu::new(
            wgpu::Features::default(),
            wgpu::Limits {
                // The 3D Nexus shaders use this much workgroup storage.
                max_compute_workgroup_storage_size: 19_904,
                ..Default::default()
            },
        ))?;
        let continuation_id = physical_fork::continuation_id(&webgpu);
        let backend = GpuBackend::WebGpu(webgpu);
        let articulated = rovers.iter().any(|model| model.ground.is_some());
        let bodies = 1 + rovers
            .iter()
            .map(|model| {
                model
                    .ground
                    .as_ref()
                    .map_or(2, |ground| ground.description().parts.len() as u32)
            })
            .sum::<u32>();
        // Each admitted shape has exactly one collider. Budget every pair and
        // maximum manifold size so the assembly cannot silently exhaust contacts.
        let pair_capacity = (bodies * (bodies - 1) / 2).max(128);
        let contact_capacity = pair_capacity * MAX_MANIFOLD_POINTS as u32 * 3;
        let mut capacities = NexusCapacities::default()
            .rbd_bodies(bodies)
            .rbd_collisions(pair_capacity);
        if articulated {
            capacities = capacities.rbd_mb_contact_constraints(contact_capacity);
        }
        let mut state = NexusState::new(capacities);
        state.set_rbd_timestep(DT_S, 4);
        state.set_deterministic(&backend, true);
        state.insert_rigid_body(
            RigidBodyBuilder::fixed()
                .translation(Vec3::new(0.0, -1.0, 0.0))
                .build(),
            ColliderBuilder::cuboid(105.0, 1.0, 105.0)
                .friction(0.05)
                .build(),
            RbdCoupling::None,
        );
        let mut handles = Vec::with_capacity(vehicles.len());
        for (index, (rover, model)) in vehicles.iter().zip(&mut rovers).enumerate() {
            let [half_x, half_y, half_z] = model.half_extents;
            let [x, z] = rover.start_xz_m;
            let direction = destination(rover) - Vec3::new(x, 0.0, z);
            let yaw = heading(direction);
            if let Some(ground) = model.ground.take() {
                let spawned = ground.spawn(
                    &mut state,
                    model.assembly_bindings().expect("admitted bindings"),
                    index as u32,
                    Vec3::new(x, GROUND_TOP_M, z),
                    yaw,
                )?;
                handles.push((spawned.root, Some(spawned)));
                continue;
            }
            let position = Vec3::new(x, GROUND_TOP_M + half_y + 0.14, z);
            let chassis = state.insert_rigid_body(
                RigidBodyBuilder::dynamic()
                    .translation(position)
                    .rotation(Vec3::Y * yaw)
                    .can_sleep(false)
                    .build(),
                ColliderBuilder::cuboid(half_x, half_y, half_z)
                    .mass(model.mass_kg)
                    .friction(0.05)
                    .build(),
                RbdCoupling::None,
            );
            // The cargo is a fixed link of the free chassis. Nexus integrates the
            // chassis wrench through its native multibody force path.
            let mount = Vec3::Y * (half_y + 0.08);
            let cargo = state.insert_rigid_body(
                RigidBodyBuilder::dynamic()
                    .translation(position + mount)
                    .rotation(Vec3::Y * yaw)
                    .can_sleep(false)
                    .build(),
                ColliderBuilder::ball(0.08)
                    .mass(0.25)
                    .collision_groups(InteractionGroups::none())
                    .build(),
                RbdCoupling::None,
            );
            state
                .insert_multibody_joint(
                    chassis,
                    cargo,
                    FixedJointBuilder::new().local_anchor1(mount),
                )
                .context("constructing the Nexus cargo joint")?;
            handles.push((chassis, None));
        }
        state.finalize_now(&backend)?;
        state.set_rbd_gravity(&backend, [0.0, -GRAVITY_MPS2, 0.0]);
        let mut pipeline = BuiltInNexusPipeline::default();
        pipeline.preload_pipelines(&backend, nexus3d::prelude::NexusPipelineMask::RBD)?;
        let poses = pollster::block_on(state.read_rigid_body_poses(&backend));
        let rbd = state
            .rbd
            .as_ref()
            .context("Nexus did not initialize rigid bodies")?;
        let multibodies = rbd.multibodies();
        let mut infos = Vec::new();
        if articulated {
            ensure!(
                rbd.collision_pairs_capacity() >= pair_capacity
                    && rbd.mb_contact_constraints_capacity() >= contact_capacity,
                "Nexus could not reserve assembly contact capacity"
            );
            let buffer = multibodies.multibody_info();
            infos.resize(buffer.len() as usize, MultibodyInfo::default());
            pollster::block_on(backend.slow_read_buffer(buffer.buffer(), &mut infos))?;
        }
        let active = handles
            .into_iter()
            .zip(vehicles)
            .zip(rovers)
            .map(|(((handle, assembly), rover), model)| {
                let slot = state
                    .rigid_body_gpu_index(0, handle)
                    .context("Nexus did not bind the rover chassis")?;
                let [multibody, link] = multibodies.link_of_body(0, slot);
                ensure!(
                    multibody != u32::MAX && link != u32::MAX,
                    "Nexus did not bind the rover wrench"
                );
                let pose = *poses
                    .get(slot as usize)
                    .context("Nexus omitted the initial pose")?;
                let assembly = assembly
                    .map(|assembly| {
                        assembly.bind(
                            &state,
                            &infos,
                            &poses,
                            model.assembly_bindings().expect("admitted bindings"),
                        )
                    })
                    .transpose()?;
                Ok(Vehicle {
                    rover,
                    model,
                    slot: slot as usize,
                    multibody,
                    link,
                    assembly,
                    pose,
                    velocity: Vec3::ZERO,
                    yaw_rate: 0.0,
                    settled: 0,
                    delivered_tick: None,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let ledger = Ledger::open(
            store_path,
            task,
            active.iter().map(|vehicle| vehicle.rover.entity.clone()),
            economics.as_ref(),
        )?;
        let recording = Recording {
            format: RECORDING_FORMAT,
            frame: NEXUS_FRAME,
            invocation: task,
            ticks_per_second: TICKS_PER_SECOND,
            input_digests: digests,
            geographic_anchor,
            route_ancestors: Vec::new(),
            continuation_id,
            native_economy: economics
                .as_ref()
                .map(|authored| authored.description().clone()),
            vehicles: active
                .iter()
                .map(|vehicle| VehicleDescription {
                    rover: vehicle.rover.clone(),
                    half_extents_m: vehicle.model.half_extents,
                    mass_kg: vehicle.model.mass_kg,
                    parts: vehicle.parts().to_vec(),
                    delivery_link: vehicle.delivery_link(),
                })
                .collect(),
            frames: vec![frame(0, &active)],
            deliveries: Vec::with_capacity(active.len()),
            native_moves: Vec::new(),
            reroutes: Vec::new(),
            authored_reroutes: Vec::new(),
            mission_outcome: "running",
            native_head: ledger.head()?,
        };
        Ok(Self {
            backend,
            state,
            pipeline,
            rules,
            economics,
            ledger,
            vehicles: active,
            recording,
            max_ticks,
            tick: 0,
            error: None,
            live: None,
            pending_reroute: None,
            caller_reroutes: 0,
            script_reroutes: 0,
            initial_move: None,
        })
    }

    fn finished(&self) -> bool {
        self.error.is_some()
            || self.tick == self.max_ticks
            || self.recording.deliveries.len() == self.vehicles.len()
    }

    fn tick(&mut self) -> Result<()> {
        if let Some(initial) = self.initial_move.take() {
            return self.advance_with_move(None, Some(initial)).map(|_| ());
        }
        let command = self
            .live
            .as_mut()
            .and_then(|live| live.commands.try_recv().ok());
        match command {
            Some(Inbox::Reroute(command)) => self.advance(Some(command)),
            Some(Inbox::InspectMoves(request, reply)) => {
                if !reply.is_closed() {
                    let _ = reply.send(self.inspect_moves(request));
                }
                self.advance(None)
            }
            Some(Inbox::ApplyMove(request, reply)) => self.move_tick(request, reply),
            None => self.advance(None),
        }
    }

    fn inspect_moves(
        &self,
        request: economy::InspectMoves,
    ) -> Result<economy::MoveList, rmcp::ErrorData> {
        let refused = || {
            rmcp::ErrorData::invalid_request(
                "no live native moves are available for this run",
                None,
            )
        };
        let authored = self
            .economics
            .as_ref()
            .filter(|_| {
                !self.recording.route_ancestors.is_empty()
                    && request.run == self.recording.invocation
            })
            .ok_or_else(refused)?;
        let engine = self.ledger.engine().map_err(|_| refused())?;
        let point = self.ledger.head().map_err(|_| refused())?;
        let rovers = self
            .vehicles
            .iter()
            .map(|vehicle| super::ledger::account(&vehicle.rover.entity))
            .collect::<Result<Vec<_>>>()
            .map_err(|_| refused())?;
        authored
            .offers(&engine, point, request.set, &rovers)
            .map_err(|failure| {
                if failure.status() == 500 {
                    refused()
                } else {
                    let reason = failure.message().to_owned();
                    rmcp::ErrorData::invalid_request(
                        reason,
                        serde_json::to_value(failure.refused()).ok(),
                    )
                }
            })
    }

    fn advance(&mut self, command: Option<Command>) -> Result<()> {
        self.advance_with_move(command, None).map(|_| ())
    }

    fn advance_with_move(
        &mut self,
        command: Option<Command>,
        pending: Option<move_tick::PreparedMove>,
    ) -> Result<Option<economy::AppliedMove>> {
        let caller = command.and_then(|command| self.begin_reroute(command));
        let reroute = pending
            .as_ref()
            .and_then(|pending| pending.effect.as_ref())
            .map(|request| {
                self.apply_reroute(request)
                    .map_err(|reason| anyhow::anyhow!("{reason}"))
            })
            .transpose()?;
        let script = self.begin_script_reroute(
            caller
                .as_ref()
                .map(|(receipt, _)| receipt)
                .or(reroute.as_ref()),
        )?;
        let rbd = self
            .state
            .rbd
            .as_mut()
            .context("Nexus lost the rigid scene")?;
        for vehicle in &mut self.vehicles {
            if let Some(assembly) = &vehicle.assembly {
                let targets = if vehicle.delivered_tick.is_some() {
                    vec![0.0; assembly.motor_slots.len()]
                } else {
                    let motion = vehicle.motion(self.tick + 1);
                    vehicle
                        .model
                        .motor_targets(motion, |joint| assembly.joint(joint))?
                };
                for (&slot, velocity) in assembly.motor_slots.iter().zip(targets) {
                    rbd.multibodies_mut().set_motor_velocity(
                        &self.backend,
                        0,
                        slot,
                        JointAxis::AngX,
                        velocity,
                    )?;
                }
                continue;
            }
            let (force, torque) = vehicle.effort(self.tick + 1)?;
            rbd.multibodies_mut().set_link_external_wrench(
                &self.backend,
                0,
                vehicle.multibody,
                vehicle.link,
                force,
                torque,
                1.0,
            )?;
        }
        self.pipeline
            .simulate_step(&self.backend, &mut self.state, None)?;
        self.tick += 1;
        let applied = pending
            .map(|pending| self.ledger.apply_move(pending.request, self.tick, reroute))
            .transpose()?;
        let deliveries_before = self.recording.deliveries.len();
        let poses = pollster::block_on(self.state.read_rigid_body_poses(&self.backend));
        let links = if self
            .vehicles
            .iter()
            .any(|vehicle| vehicle.assembly.is_some())
        {
            pollster::block_on(self.state.read_multibody_links(&self.backend))
        } else {
            Vec::new()
        };
        for vehicle in &mut self.vehicles {
            let pose = *poses
                .get(vehicle.slot)
                .context("Nexus omitted a rover pose")?;
            vehicle.observe(pose)?;
            if let Some(assembly) = &mut vehicle.assembly {
                assembly.observe(&poses, &links, DT_S)?;
            }
            if vehicle.delivered_tick.is_some() || !vehicle.may_deliver(&self.rules)? {
                continue;
            }
            let observation = vehicle.delivery_observation();
            self.recording.deliveries.push(self.ledger.post(
                &vehicle.rover.entity,
                self.tick,
                &observation,
            )?);
            vehicle.delivered_tick = Some(self.tick);
        }
        self.recording.frames.push(frame(self.tick, &self.vehicles));
        let start = self.recording.reroutes.len();
        if let Some((receipt, _)) = &caller {
            self.caller_reroutes += 1;
            self.recording.reroutes.push(receipt.clone());
        }
        if let Some(applied) = &applied {
            if let Some(receipt) = &applied.reroute {
                self.caller_reroutes += 1;
                self.recording.reroutes.push(receipt.clone());
            }
            self.recording.native_moves.push(applied.clone());
        }
        if let Some(receipt) = script {
            self.script_reroutes += 1;
            self.recording.reroutes.push(receipt);
        }
        if applied.is_some() || self.recording.deliveries.len() != deliveries_before {
            self.recording.native_head = self.ledger.head()?;
        }
        self.publish(&self.recording.reroutes[start..]);
        if let Some((receipt, reply)) = caller {
            let _ = reply.send(Ok(receipt));
        }
        self.schedule_script_reroute()?;
        Ok(applied)
    }

    fn schedule_script_reroute(&mut self) -> Result<()> {
        let Some(route) = self.rules.on_tick(self.tick, || {
            self.vehicles
                .iter()
                .map(|vehicle| TickRover {
                    entity: vehicle.rover.entity.clone(),
                    distance_m: f64::from(vehicle.distance()),
                    speed_mps: f64::from(vehicle.delivery_speed()),
                    delivered_this_tick: vehicle.delivered_tick == Some(self.tick),
                })
                .collect()
        })?
        else {
            return Ok(());
        };
        self.pending_reroute = Some(ScheduledReroute::new(
            route_run(
                &self.recording.route_ancestors,
                self.recording.invocation,
                self.tick + 1,
            ),
            self.tick,
            route,
        ));
        Ok(())
    }

    fn finish_pending_reroute(&mut self) {
        if let Some(pending) = self.pending_reroute.take() {
            self.recording
                .authored_reroutes
                .push(pending.finish(AuthoredDisposition::RunFinished));
        }
    }

    fn begin_script_reroute(
        &mut self,
        caller: Option<&AppliedReroute>,
    ) -> Result<Option<AppliedReroute>> {
        let Some(pending) = self.pending_reroute.take() else {
            return Ok(None);
        };
        let request = &pending.request;
        let superseded = caller.is_some_and(|receipt| {
            receipt.entity == request.entity || receipt.command_id == request.command_id
        }) || self
            .recording
            .reroutes
            .iter()
            .any(|receipt| receipt.command_id == request.command_id);
        let (disposition, receipt) = if superseded {
            (AuthoredDisposition::Superseded, None)
        } else if self.script_reroutes == REROUTES_PER_SOURCE {
            (AuthoredDisposition::LimitReached, None)
        } else {
            let receipt = self
                .apply_reroute(request)
                .map_err(|reason| anyhow::anyhow!("Rhai on_tick reroute refused: {reason}"))?;
            (AuthoredDisposition::Applied, Some(receipt))
        };
        self.recording
            .authored_reroutes
            .push(pending.finish(disposition));
        Ok(receipt)
    }

    fn begin_reroute(&mut self, command: Command) -> Option<(AppliedReroute, Reply)> {
        let Command { request, reply } = command;
        if reply.is_closed() {
            return None;
        }
        if let Some(previous) = self
            .recording
            .reroutes
            .iter()
            .find(|entry| entry.command_id == request.command_id)
        {
            let outcome = if previous.entity == request.entity
                && previous.destination_xz_m == request.destination_xz_m
            {
                Ok(previous.clone())
            } else {
                Err("the command ID already names a different reroute")
            };
            let _ = reply.send(outcome);
            return None;
        }
        if self.caller_reroutes == REROUTES_PER_SOURCE {
            let _ = reply.send(Err("the simulation run has reached its reroute limit"));
            return None;
        }
        match self.apply_reroute(&request) {
            Ok(receipt) => Some((receipt, reply)),
            Err(reason) => {
                let _ = reply.send(Err(reason));
                None
            }
        }
    }

    fn apply_reroute(&mut self, request: &RerouteVehicle) -> Result<AppliedReroute, &'static str> {
        if !request.destination_xz_m.into_iter().all(super::in_arena) {
            return Err("the destination is outside the simulation arena");
        }
        let vehicle = self
            .vehicles
            .iter_mut()
            .find(|vehicle| vehicle.rover.entity == request.entity)
            .ok_or("unknown rover")?;
        if vehicle.delivered_tick.is_some() {
            return Err("the rover has already delivered");
        }
        vehicle.rover.destination_xz_m = request.destination_xz_m;
        vehicle.settled = 0;
        Ok(AppliedReroute {
            run: request.run,
            command_id: request.command_id,
            entity: request.entity.clone(),
            destination_xz_m: request.destination_xz_m,
            effective_tick: self.tick + 1,
        })
    }

    fn publish(&self, reroutes: &[AppliedReroute]) {
        let Some(live) = &self.live else {
            return;
        };
        let vehicles = self
            .vehicles
            .iter()
            .map(|vehicle| ObservedVehicle {
                entity: vehicle.rover.entity.clone(),
                half_extents_m: vehicle.model.half_extents,
                start_xz_m: vehicle.rover.start_xz_m,
                destination_xz_m: vehicle.rover.destination_xz_m,
                delivered_tick: vehicle.delivered_tick,
                parts: vehicle.parts().to_vec(),
                delivery_link: vehicle.delivery_link(),
            })
            .collect();
        live.publish(
            self.recording.geographic_anchor.clone(),
            vehicles,
            self.recording
                .frames
                .last()
                .expect("initial physics frame")
                .clone(),
            reroutes,
            Some(super::live::NativeObservation {
                point: self.recording.native_head,
                moves: self.economics.is_some() && !self.recording.route_ancestors.is_empty(),
            }),
        );
    }
}

impl Vehicle {
    fn parts(&self) -> &[PartLayout] {
        self.assembly
            .as_ref()
            .map_or(&[], |assembly| &assembly.layout)
    }

    fn delivery_link(&self) -> Option<String> {
        self.model
            .assembly_bindings()
            .map(|bindings| bindings.delivery_link.clone())
    }

    fn delivery_observation(&self) -> PoseObservation {
        self.assembly.as_ref().map_or_else(
            || observe(self),
            |assembly| PoseObservation {
                entity: self.rover.entity.clone(),
                translation_m: assembly.cargo_pose.translation.to_array(),
                rotation_xyzw: assembly.cargo_pose.rotation.to_array(),
                velocity_mps: assembly.cargo_velocity.to_array(),
            },
        )
    }

    fn delivery_speed(&self) -> f32 {
        self.assembly
            .as_ref()
            .map_or(self.velocity, |assembly| assembly.cargo_velocity)
            .length()
    }

    fn route_delta(&self) -> Vec3 {
        let position = self
            .assembly
            .as_ref()
            .map_or(self.pose.translation, |assembly| {
                assembly.cargo_pose.translation
            });
        destination(&self.rover) - Vec3::new(position.x, 0.0, position.z)
    }

    fn distance(&self) -> f32 {
        self.route_delta().length()
    }

    fn grounded(&self) -> bool {
        if let Some(assembly) = &self.assembly {
            return assembly.grounded && (self.pose.rotation * Vec3::Z).y >= 0.90;
        }
        self.pose.translation.y - self.model.half_extents[1] < GROUND_TOP_M + 0.08
            && (self.pose.rotation * Vec3::Y).y >= 0.95
    }

    fn effort(&mut self, tick: u32) -> Result<(Vec3, Vec3)> {
        if self.delivered_tick.is_some() || !self.grounded() {
            return Ok((Vec3::ZERO, Vec3::ZERO));
        }
        let motion = self.motion(tick);
        let controls = self.model.targets(motion)?;
        Ok((
            self.forward(self.pose) * controls.traction_n,
            Vec3::Y * controls.torque_nm,
        ))
    }

    fn forward(&self, pose: Pose) -> Vec3 {
        let local = if self.assembly.is_some() {
            Vec3::X
        } else {
            -Vec3::Z
        };
        let forward = pose.rotation * local;
        Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero()
    }

    fn motion(&self, tick: u32) -> vehicle::Motion {
        let toward = self.route_delta();
        let distance_m = toward.length();
        let forward = self.forward(self.pose);
        let heading_error_rad = if distance_m > self.rover.arrival_radius_m * 0.5 {
            angle_delta(heading(toward), heading(forward))
        } else {
            0.0
        };
        vehicle::Motion {
            tick: tick as i32,
            dt_s: DT_S,
            distance_m,
            forward_mps: self.velocity.dot(forward),
            cruise_mps: self.rover.cruise_mps,
            heading_error_rad,
            yaw_rad_s: self.yaw_rate,
        }
    }

    fn observe(&mut self, pose: Pose) -> Result<()> {
        ensure!(
            pose.translation.is_finite()
                && pose.rotation.is_finite()
                && pose.rotation.is_normalized(),
            "Nexus reported an invalid rover pose"
        );
        self.velocity = (pose.translation - self.pose.translation) / DT_S;
        self.yaw_rate = angle_delta(
            heading(self.forward(pose)),
            heading(self.forward(self.pose)),
        ) / DT_S;
        self.pose = pose;
        Ok(())
    }

    fn may_deliver(&mut self, rules: &Rules) -> Result<bool> {
        let distance = self.distance();
        let speed = self.delivery_speed();
        if distance <= self.rover.arrival_radius_m
            && speed <= MAX_SETTLED_SPEED_MPS
            && self.grounded()
        {
            self.settled += 1;
        } else {
            self.settled = 0;
        }
        Ok(self.settled >= self.rover.settle_ticks
            && rules.delivery(distance, speed, self.settled)?)
    }
}

fn destination(rover: &Rover) -> Vec3 {
    Vec3::new(rover.destination_xz_m[0], 0.0, rover.destination_xz_m[1])
}

fn heading(forward: Vec3) -> f32 {
    (-forward.x).atan2(-forward.z)
}

fn angle_delta(target: f32, current: f32) -> f32 {
    let diff = target - current;
    diff.sin().atan2(diff.cos())
}

fn frame(tick: u32, vehicles: &[Vehicle]) -> ObservationFrame {
    ObservationFrame {
        tick,
        poses: vehicles.iter().map(observe).collect(),
        part_poses: vehicles
            .iter()
            .filter_map(|vehicle| vehicle.assembly.as_ref())
            .flat_map(|assembly| assembly.poses.iter().copied())
            .collect(),
    }
}

fn observe(vehicle: &Vehicle) -> PoseObservation {
    PoseObservation {
        entity: vehicle.rover.entity.clone(),
        translation_m: vehicle.pose.translation.to_array(),
        rotation_xyzw: vehicle.pose.rotation.to_array(),
        velocity_mps: vehicle.velocity.to_array(),
    }
}
