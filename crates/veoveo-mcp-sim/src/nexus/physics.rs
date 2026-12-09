//! Fixed-step Bevy host. Nexus owns the integrated physical state.
use super::{
    GeographicAnchor, InputDigests, Loaded, Rover, Rules, Scenario,
    ledger::{Delivery, Ledger},
    vehicle,
};
use anyhow::{Context, Result, ensure};
use bevy_app::{App, FixedUpdate};
use bevy_ecs::system::NonSendMut;
use khal::backend::{GpuBackend, WebGpu};
use nexus3d::{
    prelude::{BuiltInNexusPipeline, NexusCapacities, NexusState, RbdCoupling},
    rapier::prelude::{ColliderBuilder, FixedJointBuilder, InteractionGroups, RigidBodyBuilder},
    rbd::math::{Pose, Vec3},
};
use serde::Serialize;
use std::path::Path;
use tokio_util::sync::CancellationToken;

const DT_S: f32 = 1.0 / 60.0;
const MAX_SETTLED_SPEED_MPS: f32 = 0.18;
const GROUND_TOP_M: f32 = 0.0;
const GRAVITY_MPS2: f32 = 9.81;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Recording {
    pub invocation: veoveo_types::TaskId,
    ticks_per_second: u32,
    pub input_digests: InputDigests,
    geographic_anchor: Option<GeographicAnchor>,
    vehicles: Vec<VehicleDescription>,
    pub frames: Vec<Frame>,
    pub deliveries: Vec<Delivery>,
    pub mission_outcome: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VehicleDescription {
    #[serde(flatten)]
    rover: Rover,
    half_extents_m: [f32; 3],
    mass_kg: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Frame {
    pub tick: u32,
    poses: Vec<Observation>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Observation {
    entity: String,
    translation_m: [f32; 3],
    rotation_xyzw: [f32; 4],
    velocity_mps: [f32; 3],
}

pub(super) fn run(
    loaded: Loaded,
    task: veoveo_types::TaskId,
    store_path: &Path,
    stop: &CancellationToken,
) -> Result<Recording> {
    let task_state = Simulation::new(loaded, task, store_path)?;
    let mut app = App::new();
    app.insert_non_send(task_state)
        .add_systems(FixedUpdate, step);
    while !stop.is_cancelled() && !app.world().non_send::<Simulation>().finished() {
        app.world_mut().run_schedule(FixedUpdate);
    }
    let mut state = app
        .world_mut()
        .remove_non_send::<Simulation>()
        .expect("the Bevy app owns its simulation");
    if let Some(error) = state.error.take() {
        return Err(error);
    }
    state.recording.mission_outcome = if state.recording.deliveries.len() == state.vehicles.len() {
        "completed"
    } else if stop.is_cancelled() {
        "cancelled"
    } else {
        "failed"
    };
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
    ledger: Ledger,
    vehicles: Vec<Vehicle>,
    recording: Recording,
    max_ticks: u32,
    tick: u32,
    error: Option<anyhow::Error>,
}

struct Vehicle {
    rover: Rover,
    model: vehicle::Vehicle,
    slot: usize,
    multibody: u32,
    link: u32,
    pose: Pose,
    velocity: Vec3,
    yaw_rate: f32,
    settled: u32,
    delivered: bool,
}

impl Simulation {
    fn new(loaded: Loaded, task: veoveo_types::TaskId, store_path: &Path) -> Result<Self> {
        let Loaded {
            scenario,
            rules,
            rovers,
            digests,
        } = loaded;
        let Scenario {
            vehicles,
            max_ticks,
            geographic_anchor,
        } = scenario;
        let backend = GpuBackend::WebGpu(pollster::block_on(WebGpu::new(
            wgpu::Features::default(),
            wgpu::Limits {
                // The 3D Nexus shaders use this much workgroup storage.
                max_compute_workgroup_storage_size: 19_904,
                ..Default::default()
            },
        ))?);
        let mut state = NexusState::new(
            NexusCapacities::default()
                .rbd_bodies((vehicles.len() * 2 + 1) as u32)
                .rbd_collisions(128),
        );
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
        for (rover, model) in vehicles.iter().zip(&rovers) {
            let [half_x, half_y, half_z] = model.half_extents;
            let [x, z] = rover.start_xz_m;
            let direction = destination(rover) - Vec3::new(x, 0.0, z);
            let yaw = heading(direction);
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
            handles.push(chassis);
        }
        state.finalize_now(&backend)?;
        state.set_rbd_gravity(&backend, [0.0, -GRAVITY_MPS2, 0.0]);
        let mut pipeline = BuiltInNexusPipeline::default();
        pipeline.preload_pipelines(&backend, nexus3d::prelude::NexusPipelineMask::RBD)?;
        let poses = pollster::block_on(state.read_rigid_body_poses(&backend));
        let multibodies = state
            .rbd
            .as_ref()
            .context("Nexus did not initialize rigid bodies")?
            .multibodies();
        let active = handles
            .into_iter()
            .zip(vehicles)
            .zip(rovers)
            .map(|((handle, rover), model)| {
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
                Ok(Vehicle {
                    rover,
                    model,
                    slot: slot as usize,
                    multibody,
                    link,
                    pose,
                    velocity: Vec3::ZERO,
                    yaw_rate: 0.0,
                    settled: 0,
                    delivered: false,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let recording = Recording {
            invocation: task,
            ticks_per_second: 60,
            input_digests: digests,
            geographic_anchor,
            vehicles: active
                .iter()
                .map(|vehicle| VehicleDescription {
                    rover: vehicle.rover.clone(),
                    half_extents_m: vehicle.model.half_extents,
                    mass_kg: vehicle.model.mass_kg,
                })
                .collect(),
            frames: vec![frame(0, &active)],
            deliveries: Vec::with_capacity(active.len()),
            mission_outcome: "running",
        };
        let ledger = Ledger::open(
            store_path,
            task,
            active.iter().map(|vehicle| vehicle.rover.entity.clone()),
        )?;
        Ok(Self {
            backend,
            state,
            pipeline,
            rules,
            ledger,
            vehicles: active,
            recording,
            max_ticks,
            tick: 0,
            error: None,
        })
    }

    fn finished(&self) -> bool {
        self.error.is_some()
            || self.tick == self.max_ticks
            || self.recording.deliveries.len() == self.vehicles.len()
    }

    fn tick(&mut self) -> Result<()> {
        let rbd = self
            .state
            .rbd
            .as_mut()
            .context("Nexus lost the rigid scene")?;
        for vehicle in &mut self.vehicles {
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
        let poses = pollster::block_on(self.state.read_rigid_body_poses(&self.backend));
        for vehicle in &mut self.vehicles {
            let pose = *poses
                .get(vehicle.slot)
                .context("Nexus omitted a rover pose")?;
            vehicle.observe(pose)?;
            if vehicle.delivered || !vehicle.may_deliver(&self.rules)? {
                continue;
            }
            let observation = observe(vehicle);
            self.recording.deliveries.push(self.ledger.post(
                &vehicle.rover.entity,
                self.tick,
                &observation,
            )?);
            vehicle.delivered = true;
        }
        self.recording.frames.push(frame(self.tick, &self.vehicles));
        Ok(())
    }
}

impl Vehicle {
    fn distance(&self) -> f32 {
        let position = self.pose.translation;
        let difference = destination(&self.rover) - Vec3::new(position.x, 0.0, position.z);
        difference.length()
    }

    fn grounded(&self) -> bool {
        self.pose.translation.y - self.model.half_extents[1] < GROUND_TOP_M + 0.08
            && (self.pose.rotation * Vec3::Y).y >= 0.95
    }

    fn effort(&mut self, tick: u32) -> Result<(Vec3, Vec3)> {
        if self.delivered || !self.grounded() {
            return Ok((Vec3::ZERO, Vec3::ZERO));
        }
        let distance_m = self.distance();
        let forward = self.pose.rotation * -Vec3::Z;
        let forward = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
        let heading_error_rad = if distance_m > self.rover.arrival_radius_m * 0.5 {
            let toward = destination(&self.rover) - self.pose.translation;
            angle_delta(heading(toward), heading(forward))
        } else {
            0.0
        };
        let controls = self.model.targets(vehicle::Motion {
            tick: tick as i32,
            dt_s: DT_S,
            distance_m,
            forward_mps: self.velocity.dot(forward),
            cruise_mps: self.rover.cruise_mps,
            heading_error_rad,
            yaw_rad_s: self.yaw_rate,
        })?;
        Ok((forward * controls.traction_n, Vec3::Y * controls.torque_nm))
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
            heading(pose.rotation * -Vec3::Z),
            heading(self.pose.rotation * -Vec3::Z),
        ) / DT_S;
        self.pose = pose;
        Ok(())
    }

    fn may_deliver(&mut self, rules: &Rules) -> Result<bool> {
        let distance = self.distance();
        let speed = self.velocity.length();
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

fn frame(tick: u32, vehicles: &[Vehicle]) -> Frame {
    Frame {
        tick,
        poses: vehicles.iter().map(observe).collect(),
    }
}

fn observe(vehicle: &Vehicle) -> Observation {
    Observation {
        entity: vehicle.rover.entity.clone(),
        translation_m: vehicle.pose.translation.to_array(),
        rotation_xyzw: vehicle.pose.rotation.to_array(),
        velocity_mps: vehicle.velocity.to_array(),
    }
}
