//! One Nexus rigid world with bounded Wasmi control and asynchronous GPU observations.
pub(crate) mod assembly;
#[cfg(all(feature = "browser-physics", target_arch = "wasm32"))]
pub mod browser;
pub mod measurements;
pub(crate) mod model;
mod terrain;
pub(crate) mod vehicle;

use self::assembly::SolvedAssembly;
use crate::api::{
    assembly::PartLayout,
    ground::{ARENA_EDGE_M, GroundGrid},
    live::{ObservationFrame, ObservedVehicle, PoseObservation},
    vehicle::PropertyValue,
};
use anyhow::{Context, Result, ensure};
use khal::backend::{Backend, GpuBackend};
use nexus3d::{
    prelude::{BuiltInNexusPipeline, NexusCapacities, NexusState, RbdCoupling},
    rapier::prelude::{
        ColliderBuilder, FixedJointBuilder, InteractionGroups, JointAxis, RigidBodyBuilder,
    },
    rbd::{
        math::{Pose, Vec3},
        pipeline::max_collision_pairs,
        shaders::{
            dynamics::{MultibodyInfo, MultibodyLinkWorkspace},
            queries::MAX_MANIFOLD_POINTS,
        },
    },
};
use serde::{Deserialize, Serialize};

pub use crate::api::live::TICKS_PER_SECOND;
const DT_S: f32 = 1.0 / TICKS_PER_SECOND as f32;
pub(crate) const MAX_SETTLED_SPEED_MPS: f32 = 0.18;
const GROUND_TOP_M: f32 = 0.0;
const GRAVITY_MPS2: f32 = 9.81;
pub const WORKGROUP_STORAGE_BYTES: u32 = 19_904;

fn chassis_grounded(pose: Pose, half_height: f32) -> bool {
    pose.translation.y - half_height < GROUND_TOP_M + 0.08 && (pose.rotation * Vec3::Y).y >= 0.95
}

fn assembly_grounded(pose: Pose, touches_floor: bool) -> bool {
    touches_floor && (pose.rotation * Vec3::Z).y >= 0.90
}

fn assembly_touches_floor(lowest_collider: f32) -> bool {
    (-0.04..=0.08).contains(&lowest_collider)
}

/// Physical settings resolved by Sim. Source locators and caller authority stay on the server.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VehicleConfig {
    pub entity: String,
    pub start_xz_m: [f32; 2],
    pub destination_xz_m: [f32; 2],
    pub cruise_mps: f32,
    pub arrival_radius_m: f32,
    pub settle_ticks: u32,
}

pub(crate) fn in_arena(value: f32) -> bool {
    (-100.0..=100.0).contains(&value)
}

impl VehicleConfig {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=64).contains(&self.entity.len())
                && self
                    .entity
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
            "entity must be a short lowercase identifier"
        );
        ensure!(
            self.start_xz_m
                .into_iter()
                .chain(self.destination_xz_m)
                .all(in_arena),
            "route coordinates must be within 100 metres of the origin"
        );
        ensure!(
            (0.5..=8.0).contains(&self.cruise_mps),
            "cruise speed is outside the supported envelope"
        );
        ensure!(
            (0.10..=2.0).contains(&self.arrival_radius_m),
            "arrival radius is outside the supported envelope"
        );
        ensure!(
            (1..=120).contains(&self.settle_ticks),
            "settling interval must be in 1..=120 ticks"
        );
        Ok(())
    }
}

/// A caller-admitted module and its settings. Admission binds the bytes on the server.
pub struct VehicleInput<'a> {
    pub config: VehicleConfig,
    pub module: &'a [u8],
    pub module_sha256: &'a crate::api::Digest,
    /// The admitted descriptor order, including any read-only defaults.
    pub properties: &'a [PropertyValue],
    /// The server's admitted sidecar digests in declared link order.
    pub visuals: &'a std::collections::BTreeMap<String, crate::api::Digest>,
}

/// Server-authorized conditions for the next physical tick, in admitted vehicle order.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Control {
    pub entity: String,
    pub destination_xz_m: [f32; 2],
    pub delivered_tick: Option<u32>,
}

pub struct PhysicalWorld {
    pub(crate) backend: GpuBackend,
    pub(crate) state: NexusState,
    pipeline: BuiltInNexusPipeline,
    pub(crate) vehicles: Vec<Vehicle>,
    ground: Option<GroundGrid>,
    tick: u32,
    awaiting_measurement: bool,
}

pub(crate) struct Measurements {
    poses: Vec<Pose>,
    links: Vec<MultibodyLinkWorkspace>,
}

struct TerrainLaunch {
    heights: Vec<f32>,
    terrain_pairs: u32,
}

fn prepare_terrain(
    ground: &GroundGrid,
    configs: &[VehicleConfig],
    vehicles: &[vehicle::Vehicle],
) -> Result<TerrainLaunch> {
    ensure!(ground.valid(), "invalid scenario ground grid");
    let mut shapes = Vec::new();
    for vehicle in vehicles {
        if let Some(assembly) = &vehicle.ground {
            shapes.extend(
                assembly
                    .colliders()
                    .map(|collider| collider.shared_shape().clone()),
            );
        } else {
            shapes.push(terrain::chassis(vehicle.half_extents));
        }
    }
    let terrain_pairs =
        terrain::additional_pairs(ground, shapes.iter().map(|shape| shape.as_ref()))?;
    let heights = configs
        .iter()
        .zip(vehicles)
        .map(|(config, vehicle)| {
            let (start, yaw) = spawn_heading(config);
            if let Some(assembly) = &vehicle.ground {
                assembly.launch_height(ground, start, yaw)
            } else {
                terrain::chassis_height(ground, vehicle.half_extents, start, yaw)
            }
        })
        .collect::<Result<_>>()?;
    Ok(TerrainLaunch {
        heights,
        terrain_pairs,
    })
}

#[cfg(feature = "server")]
pub(crate) fn validate_assembly_terrain<'a>(
    ground: &GroundGrid,
    assemblies: impl Iterator<Item = (VehicleConfig, &'a assembly::GroundAssembly)> + Clone,
) -> Result<()> {
    ensure!(ground.valid(), "invalid scenario ground grid");
    terrain::additional_pairs(
        ground,
        assemblies
            .clone()
            .flat_map(|(_, assembly)| assembly.colliders().map(|collider| collider.shape())),
    )?;
    for (config, assembly) in assemblies {
        let (start, yaw) = spawn_heading(&config);
        assembly.launch_height(ground, start, yaw)?;
    }
    Ok(())
}

impl PhysicalWorld {
    /// Open the world using an existing GPU device and the original bounded vehicle ABI.
    pub async fn from_modules(
        backend: GpuBackend,
        inputs: Vec<VehicleInput<'_>>,
        ground: Option<GroundGrid>,
    ) -> Result<Self> {
        ensure!(
            (1..=4).contains(&inputs.len()),
            "scenario requires one to four vehicles"
        );
        let mut configs = Vec::with_capacity(inputs.len());
        let mut rovers = Vec::with_capacity(inputs.len());
        let mut entities = std::collections::BTreeSet::new();
        for input in inputs {
            input.config.validate()?;
            ensure!(
                entities.insert(input.config.entity.clone()),
                "vehicle identifiers must be distinct"
            );
            let mut model = model::compile(input.module)?;
            ensure!(
                &model.info.sha256 == input.module_sha256,
                "the vehicle module differs from admission"
            );
            if let Some(ground) = &mut model.ground {
                ground.bind_visuals(input.visuals)?;
            } else {
                ensure!(input.visuals.is_empty(), "ABI 1 has no link visuals");
            }
            rovers.push(vehicle::Vehicle::from_effective(model, input.properties)?);
            configs.push(input.config);
        }
        Self::new(backend, configs, rovers, ground).await
    }

    pub(crate) async fn new(
        backend: GpuBackend,
        vehicles: Vec<VehicleConfig>,
        mut rovers: Vec<vehicle::Vehicle>,
        ground: Option<GroundGrid>,
    ) -> Result<Self> {
        ensure!(
            vehicles.len() == rovers.len(),
            "the admitted configuration and controllers differ"
        );
        let launch = ground
            .as_ref()
            .map(|ground| prepare_terrain(ground, &vehicles, &rovers))
            .transpose()?;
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
        let pair_capacity = (bodies * (bodies - 1) / 2).max(128)
            + launch.as_ref().map_or(0, |launch| launch.terrain_pairs);
        let contact_capacity = pair_capacity * MAX_MANIFOLD_POINTS as u32 * 3;
        if ground.is_some() {
            ensure!(
                pair_capacity <= max_collision_pairs(&backend),
                "device cannot fit the admitted ground contact budget"
            );
        }
        let mut capacities = NexusCapacities::default()
            .rbd_bodies(bodies)
            .rbd_collisions(pair_capacity);
        if articulated || ground.is_some() {
            capacities = capacities.rbd_mb_contact_constraints(contact_capacity);
        }
        let mut state = NexusState::new(capacities);
        state.set_rbd_timestep(DT_S, 4);
        state.set_deterministic(&backend, true);
        let (floor, collider) = if let Some(ground) = &ground {
            (RigidBodyBuilder::fixed(), terrain::collider(ground)?)
        } else {
            (
                RigidBodyBuilder::fixed().translation(Vec3::new(0.0, -1.0, 0.0)),
                ColliderBuilder::cuboid(ARENA_EDGE_M, 1.0, ARENA_EDGE_M),
            )
        };
        state.insert_rigid_body(
            floor.build(),
            collider.friction(0.05).build(),
            RbdCoupling::None,
        );
        let mut handles = Vec::with_capacity(vehicles.len());
        for (index, (rover, model)) in vehicles.iter().zip(&mut rovers).enumerate() {
            let [half_x, half_y, half_z] = model.half_extents;
            let (mut start, yaw) = spawn_heading(rover);
            if let Some(launch) = &launch {
                start.y = launch.heights[index];
            }
            if let Some(ground) = model.ground.take() {
                let spawned = ground.spawn(
                    &mut state,
                    model.assembly_bindings().expect("admitted bindings"),
                    index as u32,
                    start,
                    yaw,
                )?;
                handles.push((spawned.root, Some(spawned)));
                continue;
            }
            let position = chassis_spawn(start, half_y);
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
        let poses = state.read_rigid_body_poses(&backend).await;
        let rbd = state
            .rbd
            .as_ref()
            .context("Nexus did not initialize rigid bodies")?;
        let multibodies = rbd.multibodies();
        let mut infos = Vec::new();
        if articulated || ground.is_some() {
            ensure!(
                rbd.collision_pairs_capacity() >= pair_capacity
                    && rbd.mb_contact_constraints_capacity() >= contact_capacity,
                "Nexus could not reserve assembly contact capacity"
            );
        }
        if articulated {
            let buffer = multibodies.multibody_info();
            infos.resize(buffer.len() as usize, MultibodyInfo::default());
            backend
                .slow_read_buffer(buffer.buffer(), &mut infos)
                .await?;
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
                let mut vehicle = Vehicle {
                    rover,
                    model,
                    slot: slot as usize,
                    multibody,
                    link,
                    assembly,
                    pose,
                    velocity: Vec3::ZERO,
                    yaw_rate: 0.0,
                    delivered_tick: None,
                    terrain_supported: None,
                };
                if let Some(ground) = &ground {
                    vehicle.measure_terrain(ground, &poses)?;
                }
                Ok(vehicle)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            backend,
            state,
            pipeline,
            vehicles: active,
            ground,
            tick: 0,
            awaiting_measurement: false,
        })
    }

    pub fn observation(&self) -> ObservationFrame {
        frame(self.tick, &self.vehicles)
    }

    pub fn observed_vehicles(&self) -> Vec<ObservedVehicle> {
        self.vehicles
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
            .collect()
    }

    pub fn apply_controls(&mut self, controls: &[Control]) -> Result<()> {
        ensure!(
            controls.len() == self.vehicles.len()
                && self
                    .vehicles
                    .iter()
                    .zip(controls)
                    .all(|(vehicle, control)| {
                        vehicle.rover.entity == control.entity
                            && control.destination_xz_m.into_iter().all(in_arena)
                            && control
                                .delivered_tick
                                .is_none_or(|tick| tick > 0 && tick <= self.tick)
                            && vehicle
                                .delivered_tick
                                .is_none_or(|tick| control.delivered_tick == Some(tick))
                    }),
            "the physics controls differ from the admitted world"
        );
        for (vehicle, control) in self.vehicles.iter_mut().zip(controls) {
            vehicle.rover.destination_xz_m = control.destination_xz_m;
            vehicle.delivered_tick = control.delivered_tick;
        }
        Ok(())
    }

    /// Submit one fixed tick. Read back its measurements before submitting the next.
    pub fn submit_step(&mut self, tick: u32) -> Result<()> {
        ensure!(
            !self.awaiting_measurement && self.tick.checked_add(1) == Some(tick),
            "the physics step must advance exactly one tick"
        );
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
                    let motion = vehicle.motion(tick);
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
            let (force, torque) = vehicle.effort(tick)?;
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
        self.tick = tick;
        self.awaiting_measurement = true;
        Ok(())
    }

    async fn measurements(&self) -> Measurements {
        let poses = self.state.read_rigid_body_poses(&self.backend).await;
        let links = if self
            .vehicles
            .iter()
            .any(|vehicle| vehicle.assembly.is_some())
        {
            self.state.read_multibody_links(&self.backend).await
        } else {
            Vec::new()
        };
        Measurements { poses, links }
    }

    /// Read the submitted tick before the next fixed schedule may advance it.
    pub async fn collect_step(&mut self) -> Result<ObservationFrame> {
        ensure!(
            self.awaiting_measurement,
            "no submitted physics tick can be collected"
        );
        let measurements = self.measurements().await;
        for vehicle in &mut self.vehicles {
            vehicle.measure(&measurements)?;
            if let Some(ground) = &self.ground {
                vehicle.measure_terrain(ground, &measurements.poses)?;
            }
        }
        self.awaiting_measurement = false;
        Ok(self.observation())
    }
}

impl Vehicle {
    pub(crate) fn measure(&mut self, measurements: &Measurements) -> Result<()> {
        let pose = *measurements
            .poses
            .get(self.slot)
            .context("Nexus omitted a rover pose")?;
        self.observe(pose)?;
        if let Some(assembly) = &mut self.assembly {
            assembly.observe(&measurements.poses, &measurements.links, DT_S)?;
        }
        Ok(())
    }
}

pub(crate) struct Vehicle {
    pub(crate) rover: VehicleConfig,
    pub(crate) model: vehicle::Vehicle,
    pub(crate) slot: usize,
    pub(crate) multibody: u32,
    pub(crate) link: u32,
    pub(crate) assembly: Option<SolvedAssembly>,
    pub(crate) pose: Pose,
    pub(crate) velocity: Vec3,
    pub(crate) yaw_rate: f32,
    pub(crate) delivered_tick: Option<u32>,
    terrain_supported: Option<bool>,
}

impl Vehicle {
    pub(crate) fn parts(&self) -> &[PartLayout] {
        self.assembly
            .as_ref()
            .map_or(&[], |assembly| &assembly.layout)
    }

    pub(crate) fn delivery_link(&self) -> Option<String> {
        self.model
            .assembly_bindings()
            .map(|bindings| bindings.delivery_link.clone())
    }

    pub(crate) fn delivery_observation(&self) -> PoseObservation {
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

    fn route_delta(&self) -> Vec3 {
        let position = self
            .assembly
            .as_ref()
            .map_or(self.pose.translation, |assembly| {
                assembly.cargo_pose.translation
            });
        destination(&self.rover) - Vec3::new(position.x, 0.0, position.z)
    }

    pub(crate) fn grounded(&self) -> bool {
        if let Some(supported) = self.terrain_supported {
            return if self.assembly.is_some() {
                assembly_grounded(self.pose, supported)
            } else {
                supported && (self.pose.rotation * Vec3::Y).y >= 0.95
            };
        }
        if let Some(assembly) = &self.assembly {
            return assembly_grounded(self.pose, assembly.grounded);
        }
        chassis_grounded(self.pose, self.model.half_extents[1])
    }

    fn measure_terrain(&mut self, ground: &GroundGrid, poses: &[Pose]) -> Result<()> {
        let supported = match &self.assembly {
            Some(assembly) => assembly.terrain_support(ground, poses)?,
            None => terrain::supports(
                ground,
                [(
                    terrain::chassis(self.model.half_extents).as_ref(),
                    self.pose,
                )],
            )?,
        };
        self.terrain_supported = Some(supported);
        Ok(())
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

    pub(crate) fn observe(&mut self, pose: Pose) -> Result<()> {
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
}

fn destination(rover: &VehicleConfig) -> Vec3 {
    Vec3::new(rover.destination_xz_m[0], 0.0, rover.destination_xz_m[1])
}

fn spawn_heading(rover: &VehicleConfig) -> (Vec3, f32) {
    let [x, z] = rover.start_xz_m;
    let start = Vec3::new(x, GROUND_TOP_M, z);
    (start, heading(destination(rover) - start))
}

fn chassis_spawn(start: Vec3, half_height: f32) -> Vec3 {
    start + Vec3::Y * (half_height + 0.14)
}

fn heading(forward: Vec3) -> f32 {
    (-forward.x).atan2(-forward.z)
}

fn angle_delta(target: f32, current: f32) -> f32 {
    let diff = target - current;
    diff.sin().atan2(diff.cos())
}

pub(crate) fn frame(tick: u32, vehicles: &[Vehicle]) -> ObservationFrame {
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

#[cfg(test)]
mod tests {
    use super::VehicleConfig;

    #[test]
    fn shared_vehicle_configuration_retains_the_admitted_physical_bounds() {
        let mut vehicle = VehicleConfig {
            entity: "rover-east".into(),
            start_xz_m: [-100.0, 1.5],
            destination_xz_m: [100.0, 1.5],
            cruise_mps: 0.5,
            arrival_radius_m: 0.1,
            settle_ticks: 120,
        };
        assert!(vehicle.validate().is_ok());
        vehicle.destination_xz_m[0] = 100.01;
        assert!(vehicle.validate().is_err());
        vehicle.destination_xz_m[0] = 33.0;
        vehicle.cruise_mps = f32::NAN;
        assert!(vehicle.validate().is_err());
        vehicle.cruise_mps = 2.0;
        vehicle.settle_ticks = 0;
        assert!(vehicle.validate().is_err());
    }
}
