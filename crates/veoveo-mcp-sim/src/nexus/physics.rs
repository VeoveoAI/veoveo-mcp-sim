//! Fixed-step Bevy host. Nexus owns the integrated physical state.
#[cfg(test)]
mod continuation;
#[cfg(test)]
mod move_qualification;
mod move_tick;
mod physical_fork;

use super::{
    AuthoredRoute, InputDigests, Loaded, Rover, Rules, Scenario, TickRover, economy,
    ledger::{Delivery, Ledger},
    live::{Command, Inbox, Reply, RunLease, TICKS_PER_SECOND},
};
use crate::api::assembly::PartLayout;
use crate::api::live::{
    AppliedReroute, GeographicAnchor, NEXUS_FRAME, ObservationFrame, REROUTES_PER_SOURCE,
    RerouteVehicle,
};
use crate::api::{
    Digest as SimDigest,
    replay::{RECORDING_FORMAT, RouteAncestor, route_run},
};
use crate::physics_kernel::{PhysicalWorld, WORKGROUP_STORAGE_BYTES};
use anyhow::{Context, Result, ensure};
use bevy_app::{App, FixedUpdate};
use bevy_ecs::system::NonSendMut;
use khal::backend::{GpuBackend, WebGpu};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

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
    state.recording.mission_outcome =
        if state.recording.deliveries.len() == state.physics.vehicles.len() {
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
    physics: PhysicalWorld,
    rules: Rules,
    economics: Option<economy::Authored>,
    ledger: Ledger,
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

impl Simulation {
    fn new(loaded: Loaded, task: veoveo_types::TaskId, store_path: &Path) -> Result<Self> {
        let Loaded {
            scenario,
            rules,
            rovers,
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
                max_compute_workgroup_storage_size: WORKGROUP_STORAGE_BYTES,
                ..Default::default()
            },
        ))?;
        let continuation_id = physical_fork::continuation_id(&webgpu);
        let physics = pollster::block_on(PhysicalWorld::new(
            GpuBackend::WebGpu(webgpu),
            vehicles.iter().map(Rover::physical_config).collect(),
            rovers,
        ))?;
        let ledger = Ledger::open(
            store_path,
            task,
            vehicles.iter().map(|rover| rover.entity.clone()),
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
            vehicles: vehicles
                .into_iter()
                .zip(&physics.vehicles)
                .map(|(rover, vehicle)| VehicleDescription {
                    rover,
                    half_extents_m: vehicle.model.half_extents,
                    mass_kg: vehicle.model.mass_kg,
                    parts: vehicle.parts().to_vec(),
                    delivery_link: vehicle.delivery_link(),
                })
                .collect(),
            frames: vec![physics.observation()],
            deliveries: Vec::with_capacity(physics.vehicles.len()),
            native_moves: Vec::new(),
            reroutes: Vec::new(),
            authored_reroutes: Vec::new(),
            mission_outcome: "running",
            native_head: ledger.head()?,
        };
        Ok(Self {
            physics,
            rules,
            economics,
            ledger,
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
            || self.recording.deliveries.len() == self.physics.vehicles.len()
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
            .physics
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
        self.physics.submit_step(self.tick + 1)?;
        self.tick += 1;
        let applied = pending
            .map(|pending| self.ledger.apply_move(pending.request, self.tick, reroute))
            .transpose()?;
        let deliveries_before = self.recording.deliveries.len();
        let measurements = pollster::block_on(self.physics.measurements());
        for vehicle in &mut self.physics.vehicles {
            vehicle.measure(&measurements)?;
            if vehicle.delivered_tick.is_some() {
                continue;
            }
            vehicle.observe_settling();
            if vehicle.settled < vehicle.rover.settle_ticks
                || !self.rules.delivery(
                    vehicle.distance(),
                    vehicle.delivery_speed(),
                    vehicle.settled,
                )?
            {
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
        self.recording.frames.push(self.physics.observation());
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
            self.physics
                .vehicles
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
            .physics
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
        live.publish(
            self.recording.geographic_anchor.clone(),
            self.physics.observed_vehicles(),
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
