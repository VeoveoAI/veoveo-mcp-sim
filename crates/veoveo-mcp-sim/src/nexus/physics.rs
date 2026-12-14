//! Fixed-step Bevy host. Nexus owns the integrated physical state.
#[cfg(test)]
mod browser_measurement_test;
#[cfg(test)]
mod continuation;
#[cfg(test)]
mod move_qualification;
mod move_tick;
mod physical_fork;
mod solver;

use super::{
    AuthoredRoute, InputDigests, Loaded, Rover, Rules, Scenario, StepHook, TickRover, economy,
    ledger::{Delivery, Ledger},
    live::{Command, Inbox, Reply, RunLease, TICKS_PER_SECOND},
};
use crate::api::assembly::PartLayout;
use crate::api::live::{
    AppliedReroute, BackgroundFailure, GeographicAnchor, NEXUS_FRAME, ObservationFrame,
    REROUTES_PER_SOURCE, RerouteVehicle,
};
use crate::api::{
    Digest as SimDigest, RunExecution,
    replay::{RECORDING_FORMAT, RouteAncestor, route_run},
};
use crate::physics_kernel::{
    Control, PhysicalWorld, WORKGROUP_STORAGE_BYTES, measurements::Evidence,
};
use anyhow::{Context, Result, ensure};
use bevy_app::{App, FixedUpdate};
use bevy_ecs::system::NonSendMut;
use khal::backend::{GpuBackend, WebGpu};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use solver::{RoverState, Solver};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use wgpu::DeviceType;

// Keep in sync with the executing page's bounded Step queue.
const BROWSER_STEP_WINDOW: u32 = 12;

async fn background_device() -> Result<WebGpu, BackgroundFailure> {
    let backend = request_background_device().await?;
    admit_background_adapter(backend.device().adapter_info().device_type)?;
    Ok(backend)
}

pub(super) async fn request_background_device() -> Result<WebGpu, BackgroundFailure> {
    WebGpu::new(
        wgpu::Features::default(),
        wgpu::Limits {
            max_compute_workgroup_storage_size: WORKGROUP_STORAGE_BYTES,
            ..Default::default()
        },
    )
    .await
    .map_err(|_| BackgroundFailure::DeviceUnavailable)
}

fn admit_background_adapter(device_type: DeviceType) -> Result<(), BackgroundFailure> {
    if device_type == DeviceType::Cpu {
        tracing::info!(?device_type, "Background WebGPU CPU adapter refused");
        return Err(BackgroundFailure::DeviceUnavailable);
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Recording {
    format: &'static str,
    frame: &'static str,
    pub invocation: veoveo_types::TaskId,
    pub execution: RunExecution,
    ticks_per_second: u32,
    pub input_digests: InputDigests,
    geographic_anchor: Option<GeographicAnchor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ground: Option<crate::api::ground::GroundGrid>,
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

#[cfg(test)]
#[test]
fn a_bounded_header_matches_the_actual_recording_writer() {
    use super::recording_geography::matches_header;
    use serde_json::json;

    let invocation = veoveo_types::TaskId::new();
    let store = axionomy_store::Store::memory().unwrap();
    let digest = crate::admission::digest(b"scenario input");
    let mut recording = Recording {
        format: RECORDING_FORMAT,
        frame: NEXUS_FRAME,
        invocation,
        execution: RunExecution::Browser,
        ticks_per_second: TICKS_PER_SECOND,
        input_digests: InputDigests {
            scenario: digest.clone(),
            vehicles: vec![digest.clone(); 4],
            setup_data: vec![digest.clone(); 12],
            visuals: vec![digest.clone(); 4 * crate::api::assembly::MAX_PARTS_PER_VEHICLE],
            ground: Some(digest),
        },
        geographic_anchor: Some(GeographicAnchor {
            latitude: 17.25,
            longitude: -29.5,
            ellipsoid_height_m: 35.0,
        }),
        ground: Some(crate::api::ground::test_grid()),
        route_ancestors: Vec::new(),
        continuation_id: None,
        native_economy: None,
        vehicles: Vec::new(),
        frames: Vec::new(),
        reroutes: Vec::new(),
        authored_reroutes: Vec::new(),
        deliveries: Vec::new(),
        native_moves: Vec::new(),
        mission_outcome: "completed",
        native_head: axionomy_store::Point {
            run: store.mint_run(),
            step: 0,
        },
    };
    let report = json!({"execution":recording.execution,"inputDigests":recording.input_digests});
    let encoded = serde_json::to_string_pretty(&recording).unwrap();
    let end = encoded.find("\"ground\": {").unwrap() + "\"ground\": {".len();
    assert!(end < super::recording_geography::HEADER_LIMIT as usize);
    assert!(matches_header(
        &encoded.as_bytes()[..end],
        invocation,
        &report
    ));
    assert!(!matches_header(
        &encoded.as_bytes()[..end],
        veoveo_types::TaskId::new(),
        &report
    ));
    assert!(!matches_header(
        &encoded.as_bytes()[..end],
        invocation,
        &json!({})
    ));
    let cut = encoded.find("\"ellipsoidHeightM\"").unwrap();
    assert!(!matches_header(
        &encoded.as_bytes()[..cut],
        invocation,
        &report
    ));
    let duplicate = encoded.replacen(
        "\"geographicAnchor\"",
        "\"format\": null, \"geographicAnchor\"",
        1,
    );
    assert!(!matches_header(duplicate.as_bytes(), invocation, &report));
    recording.geographic_anchor.as_mut().unwrap().latitude = 91.0;
    assert!(!matches_header(
        &serde_json::to_vec(&recording).unwrap(),
        invocation,
        &report
    ));
    recording.geographic_anchor = None;
    assert!(!matches_header(
        &serde_json::to_vec(&recording).unwrap(),
        invocation,
        &report
    ));
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AuthoredReroute {
    pub(super) source_tick: u32,
    pub(super) run: veoveo_types::TaskId,
    pub(super) command_id: uuid::Uuid,
    pub(super) entity: String,
    pub(super) destination_xz_m: [f32; 2],
    pub(super) disposition: AuthoredDisposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) enum AuthoredDisposition {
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
        Self {
            source_tick,
            request: RerouteVehicle {
                run,
                command_id: authored_reroute_id(run, source_tick),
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

pub(super) fn authored_reroute_id(run: veoveo_types::TaskId, source_tick: u32) -> uuid::Uuid {
    let mut hash = Sha256::new();
    // Both hooks share the existing recorded identity domain.
    hash.update(b"ai.veoveo.sim.on_tick\0");
    hash.update(run.to_string());
    hash.update(source_tick.to_be_bytes());
    let digest = hash.finalize();
    let mut bytes: [u8; 16] = digest[..16].try_into().expect("truncated SHA-256");
    bytes[6] = bytes[6] & 0x0f | 0x80;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    uuid::Uuid::from_bytes(bytes)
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

#[cfg(test)]
pub(super) fn run_with_parent(
    loaded: Loaded,
    task: veoveo_types::TaskId,
    store_path: &Path,
    stop: &CancellationToken,
    live: Option<RunLease>,
    parent: Option<super::fork::Evidence>,
    starting_move: Option<crate::api::ForkMove>,
) -> Result<Recording> {
    run_at(
        loaded,
        task,
        store_path,
        stop,
        live,
        Start {
            parent,
            starting_move,
            browser: None,
        },
    )
    .map(|(recording, _)| recording)
}

pub(super) struct Start {
    pub parent: Option<super::fork::Evidence>,
    pub starting_move: Option<crate::api::ForkMove>,
    pub browser: Option<(super::browser::Session, SimDigest)>,
}

pub(super) fn run_at(
    loaded: Loaded,
    task: veoveo_types::TaskId,
    store_path: &Path,
    stop: &CancellationToken,
    live: Option<RunLease>,
    start: Start,
) -> Result<(Recording, Option<super::browser::Session>)> {
    let Start {
        parent,
        starting_move,
        browser,
    } = start;
    let mut task_state = match parent {
        Some(parent) => Simulation::continue_at(loaded, task, store_path, stop, parent, browser)?,
        None => Simulation::open(loaded, task, store_path, browser, None)?,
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
    if let Some(live) = &task_state.live {
        live.bind_compatibility(task_state.recording.continuation_id.clone());
        live.bind_ground(task_state.recording.ground.clone());
    }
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
    let controls = state.controls();
    Ok((state.recording, state.physics.into_browser(&controls)))
}

fn step(mut sim: NonSendMut<Simulation>) {
    if let Err(error) = sim.tick() {
        sim.error = Some(error);
    }
}

struct Simulation {
    physics: Solver,
    vehicles: Vec<RoverState>,
    rules: Rules,
    economics: Option<economy::Authored>,
    ledger: Ledger,
    recording: Recording,
    max_ticks: u32,
    tick: u32,
    issued_tick: u32,
    error: Option<anyhow::Error>,
    live: Option<RunLease>,
    pending_reroute: Option<ScheduledReroute>,
    caller_reroutes: usize,
    script_reroutes: usize,
    initial_move: Option<move_tick::PreparedMove>,
}

impl Simulation {
    #[cfg(test)]
    fn new(loaded: Loaded, task: veoveo_types::TaskId, store_path: &Path) -> Result<Self> {
        Self::open(loaded, task, store_path, None, None)
    }

    fn open(
        loaded: Loaded,
        task: veoveo_types::TaskId,
        store_path: &Path,
        browser: Option<(super::browser::Session, SimDigest)>,
        fork_device: Option<physical_fork::ForkDevice<'_>>,
    ) -> Result<Self> {
        let Loaded {
            scenario,
            rules,
            mut rovers,
            digests,
            economics,
            browser_inputs,
        } = loaded;
        let Scenario {
            vehicles,
            max_ticks,
            geographic_anchor,
            ground,
            native_economy: _,
        } = scenario;
        let configs = vehicles
            .iter()
            .map(Rover::physical_config)
            .collect::<Vec<_>>();
        let masses = rovers.iter().map(|rover| rover.mass_kg).collect::<Vec<_>>();
        let (physics, observed, measurements, execution, continuation_id) =
            if let Some((session, compatibility)) = browser {
                let (physics, observed, first) =
                    physical_fork::open_for_device(fork_device, Some(&compatibility), || {
                        Solver::browser(
                            session,
                            &configs,
                            &mut rovers,
                            &browser_inputs,
                            ground.as_ref(),
                        )
                    })?;
                (
                    physics,
                    observed,
                    first,
                    RunExecution::Browser,
                    Some(compatibility),
                )
            } else {
                let webgpu = pollster::block_on(background_device())?;
                let compatibility = physical_fork::continuation_id(&webgpu);
                let world =
                    physical_fork::open_for_device(fork_device, compatibility.as_ref(), || {
                        pollster::block_on(PhysicalWorld::new(
                            GpuBackend::WebGpu(webgpu),
                            configs.clone(),
                            rovers,
                            ground.clone(),
                        ))
                    })?;
                let observed = world.observed_vehicles();
                let first = Solver::background_evidence(&world, world.observation());
                (
                    Solver::Background(Box::new(world)),
                    observed,
                    first,
                    RunExecution::Background,
                    compatibility,
                )
            };
        let Evidence {
            frame,
            cargo,
            grounded,
        } = measurements;
        let physical = configs
            .iter()
            .zip(observed)
            .zip(cargo.into_iter().zip(grounded))
            .map(|((config, layout), (cargo, grounded))| {
                RoverState::new(config, layout, cargo, grounded)
            })
            .collect::<Vec<_>>();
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
            execution,
            ticks_per_second: TICKS_PER_SECOND,
            input_digests: digests,
            geographic_anchor,
            ground,
            route_ancestors: Vec::new(),
            continuation_id,
            native_economy: economics
                .as_ref()
                .map(|authored| authored.description().clone()),
            vehicles: vehicles
                .into_iter()
                .zip(physical.iter().zip(masses))
                .map(|(rover, (vehicle, mass_kg))| VehicleDescription {
                    rover,
                    half_extents_m: vehicle.layout.half_extents_m,
                    mass_kg,
                    parts: vehicle.layout.parts.clone(),
                    delivery_link: vehicle.layout.delivery_link.clone(),
                })
                .collect(),
            frames: vec![frame],
            deliveries: Vec::with_capacity(physical.len()),
            native_moves: Vec::new(),
            reroutes: Vec::new(),
            authored_reroutes: Vec::new(),
            mission_outcome: "running",
            native_head: ledger.head()?,
        };
        Ok(Self {
            physics,
            vehicles: physical,
            rules,
            economics,
            ledger,
            recording,
            max_ticks,
            tick: 0,
            issued_tick: 0,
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
        self.fill_browser_window(self.max_ticks)?;
        if self.issued_tick > self.tick {
            return self.advance(None);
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

    fn fill_browser_window(&mut self, limit: u32) -> Result<()> {
        if self.recording.execution != RunExecution::Browser
            || matches!(&self.rules.step_hook, Some((StepHook::Tick, _)))
            || self.pending_reroute.is_some()
        {
            return Ok(());
        }
        let Some(steps) = self
            .vehicles
            .iter()
            .filter_map(RoverState::steps_until_possible_delivery)
            .min()
        else {
            return Ok(());
        };
        let through = (self.tick + steps.min(BROWSER_STEP_WINDOW)).min(self.max_ticks.min(limit));
        if self.issued_tick >= through {
            return Ok(());
        }
        let controls = self.controls();
        while self.issued_tick < through
            && self
                .live
                .as_ref()
                .is_none_or(|live| live.commands.is_empty())
        {
            let tick = self.issued_tick + 1;
            self.physics.submit(tick, &controls)?;
            self.issued_tick = tick;
        }
        Ok(())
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
            .map(|vehicle| super::ledger::account(&vehicle.layout.entity))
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
        ensure!(
            self.issued_tick == self.tick
                || (command.is_none() && pending.is_none() && self.pending_reroute.is_none()),
            "a control change cannot affect an issued step"
        );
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
        let tick = self.tick + 1;
        if tick > self.issued_tick {
            let controls = self.controls();
            self.physics.submit(tick, &controls)?;
            self.issued_tick = tick;
        }
        // An executing browser acknowledges the exact sample before any native move is posted.
        let mut measured = None;
        if self.recording.execution == RunExecution::Browser {
            measured = Some(self.physics.measure(tick)?);
        }
        self.tick = tick;
        let applied = pending
            .map(|pending| self.ledger.apply_move(pending.request, self.tick, reroute))
            .transpose()?;
        let deliveries_before = self.recording.deliveries.len();
        let Evidence {
            frame,
            cargo,
            grounded,
        } = match measured {
            Some(evidence) => evidence,
            None => self.physics.measure(tick)?,
        };
        for (vehicle, (cargo, grounded)) in self
            .vehicles
            .iter_mut()
            .zip(cargo.into_iter().zip(grounded))
        {
            vehicle.measure(cargo, grounded);
            if vehicle.layout.delivered_tick.is_some() || !vehicle.may_deliver(&self.rules)? {
                continue;
            }
            ensure!(
                self.issued_tick == self.tick,
                "issued controls crossed a delivery decision"
            );
            self.recording.deliveries.push(self.ledger.post(
                &vehicle.layout.entity,
                self.tick,
                vehicle.delivery_observation(),
            )?);
            vehicle.layout.delivered_tick = Some(self.tick);
        }
        self.recording.frames.push(frame);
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
        let delivered = self.recording.deliveries.len() != deliveries_before;
        if applied.is_some() || delivered {
            self.recording.native_head = self.ledger.head()?;
        }
        self.publish(&self.recording.reroutes[start..]);
        if let Some((receipt, reply)) = caller {
            let _ = reply.send(Ok(receipt));
        }
        self.schedule_script_reroute(delivered)?;
        Ok(applied)
    }

    fn schedule_script_reroute(&mut self, delivered: bool) -> Result<()> {
        let Some(route) = self.rules.after_step(self.tick, delivered, || {
            self.vehicles
                .iter()
                .map(|vehicle| TickRover {
                    entity: vehicle.layout.entity.clone(),
                    distance_m: f64::from(vehicle.distance()),
                    speed_mps: f64::from(vehicle.delivery_speed()),
                    delivered_this_tick: vehicle.layout.delivered_tick == Some(self.tick),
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
            let receipt = self.apply_reroute(request).map_err(|reason| {
                let hook = self
                    .rules
                    .step_hook
                    .as_ref()
                    .map_or("callback", |(hook, _)| hook.name());
                anyhow::anyhow!("Rhai {hook} reroute refused: {reason}")
            })?;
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
            .find(|vehicle| vehicle.layout.entity == request.entity)
            .ok_or("unknown rover")?;
        if vehicle.layout.delivered_tick.is_some() {
            return Err("the rover has already delivered");
        }
        vehicle.layout.destination_xz_m = request.destination_xz_m;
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
            self.vehicles
                .iter()
                .map(|vehicle| vehicle.layout.clone())
                .collect(),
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

    fn controls(&self) -> Vec<Control> {
        self.vehicles
            .iter()
            .map(|vehicle| Control {
                entity: vehicle.layout.entity.clone(),
                destination_xz_m: vehicle.layout.destination_xz_m,
                delivered_tick: vehicle.layout.delivered_tick,
            })
            .collect()
    }
}

#[cfg(test)]
mod background_device_tests {
    use super::{admit_background_adapter, request_background_device};
    use crate::api::live::BackgroundFailure;
    use wgpu::DeviceType;

    #[test]
    fn background_adapter_policy_rejects_only_cpu() {
        for (device_type, expected) in [
            (DeviceType::Other, Ok(())),
            (DeviceType::IntegratedGpu, Ok(())),
            (DeviceType::DiscreteGpu, Ok(())),
            (DeviceType::VirtualGpu, Ok(())),
            (DeviceType::Cpu, Err(BackgroundFailure::DeviceUnavailable)),
        ] {
            assert_eq!(admit_background_adapter(device_type), expected);
        }
    }

    #[tokio::test]
    #[ignore = "run explicitly with a requestable CPU WebGPU adapter selected by KHAL"]
    async fn background_refuses_a_requestable_cpu_webgpu_device() {
        let backend = request_background_device()
            .await
            .expect("test requires a successful KHAL WebGPU device request");
        let device_type = backend.device().adapter_info().device_type;
        assert_eq!(device_type, DeviceType::Cpu);
        assert_eq!(
            admit_background_adapter(device_type),
            Err(BackgroundFailure::DeviceUnavailable)
        );
    }
}
