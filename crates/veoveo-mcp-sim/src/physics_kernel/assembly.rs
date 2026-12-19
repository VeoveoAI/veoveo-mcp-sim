//! Admit a bounded, caller-owned URDF before giving it to the Rapier converter.
use crate::api::{
    Digest,
    assembly::{PartGeometry, PartLayout, PartTransform, PartVisual},
    ground::GroundGrid,
    vehicle::{
        AssemblyBindings, AssemblyDescription, AssemblyJoint, AssemblyJointKind, ObservationSource,
        VehicleObservation,
    },
};
use anyhow::{Context, Result, bail, ensure};
use nexus3d::rapier::glamx::EulerRot;
use nexus3d::{
    prelude::{NexusState, RbdCoupling},
    rapier::prelude::{
        ColliderBuilder, Group, InteractionGroups, JointAxis, MassProperties, Matrix, MotorModel,
        Pose, RigidBodyBuilder, RigidBodyHandle, Rotation, SharedShape, Vector,
    },
    rbd::shaders::dynamics::{MultibodyInfo, MultibodyLinkWorkspace},
};
use quick_xml::{Reader, events::Event};
use rapier3d_urdf::{
    UrdfLoaderOptions, UrdfRobot,
    urdf_rs::{self, Geometry, Inertia, Joint, JointType, Robot},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(crate) const SECTION: &str = "ai.veoveo.vehicle.urdf";
const MAX_URDF_BYTES: usize = 16 * 1024;
pub(crate) const MAX_LINKS: usize = 12;

// The floor extends five metres beyond the ends of the allowed route coordinates.
// Budget the sum of link offsets even when the cart and trailer articulate.
const CONTACT_MARGIN_M: f64 = 5.0;
const MAX_HALF_EXTENT_M: f64 = 2.0;
const MIN_HALF_EXTENT_M: f64 = 0.01;
const MAX_ASSEMBLY_MASS_KG: f64 = 100.0;

pub(crate) struct GroundAssembly {
    pub robot: UrdfRobot,
    description: AssemblyDescription,
    pub mass_kg: f32,
    link_names: Vec<String>,
    pub(crate) visuals: BTreeMap<String, DeclaredVisual>,
}

pub(crate) struct DeclaredVisual {
    pub file: String,
    pub origin: PartTransform,
}

impl GroundAssembly {
    pub fn description(&self) -> &AssemblyDescription {
        &self.description
    }

    pub(crate) fn bind_visuals(&mut self, digests: &BTreeMap<String, Digest>) -> Result<()> {
        ensure!(
            digests.len() == self.visuals.len(),
            "wrong vehicle visual table"
        );
        for part in &mut self.description.parts {
            if let Some(visual) = self.visuals.get(&part.link) {
                part.visual = Some(PartVisual {
                    sha256: digests
                        .get(&part.link)
                        .context("missing vehicle visual digest")?
                        .clone(),
                    origin: visual.origin,
                });
            }
        }
        Ok(())
    }

    pub fn root_extents(&self) -> [f32; 3] {
        let root = self
            .description
            .parts
            .iter()
            .find(|part| part.link == self.description.root_link)
            .expect("validated assembly root");
        match root.geometry {
            PartGeometry::Cuboid {
                half_extents_m: [x, y, z],
            } => [y, z, x],
            PartGeometry::Cylinder {
                radius_m,
                half_length_m,
            } => [radius_m, half_length_m, radius_m],
        }
    }

    fn ground_rotation(heading: f32) -> Rotation {
        // Package +X forward, +Y left, +Z up. Apply one proper rigid
        // rotation to every body; local joint and collider frames stay authored.
        let basis = Matrix::from_cols(-Vector::Z, -Vector::X, Vector::Y);
        Rotation::from_rotation_y(heading) * Rotation::from_mat3(&basis)
    }

    pub(super) fn colliders(&self) -> impl Iterator<Item = &nexus3d::rapier::prelude::Collider> {
        self.robot
            .links
            .iter()
            .map(|link| &link.colliders[0].collider)
    }

    pub(super) fn launch_height(
        &self,
        ground: &GroundGrid,
        position: Vector,
        heading: f32,
    ) -> Result<f32> {
        let rotation = Pose::from_rotation(Self::ground_rotation(heading));
        let translation = Pose::from_translation(position);
        super::terrain::launch_height(
            ground,
            self.robot.links.iter().map(|link| {
                let collider = &link.colliders[0].collider;
                (
                    collider.shape(),
                    (translation * (rotation * *link.body.position())) * *collider.position(),
                )
            }),
        )
    }

    fn place(&mut self, position: Vector, heading: f32) {
        self.robot
            .append_transform(&Pose::from_rotation(Self::ground_rotation(heading)));
        let bottom = self
            .robot
            .links
            .iter()
            .map(|link| {
                let collider = &link.colliders[0].collider;
                let world = *link.body.position() * *collider.position();
                collider.shape().compute_aabb(&world).mins.y
            })
            .fold(f32::INFINITY, f32::min);
        let position = position + Vector::Y * (0.025 - bottom);
        self.robot
            .append_transform(&Pose::from_translation(position));
    }

    pub(super) fn spawn_evidence(
        mut self,
        position: Vector,
        heading: f32,
    ) -> super::measurements::Spawn {
        self.place(position, heading);
        let part_index = |name: &str| {
            self.description
                .parts
                .iter()
                .position(|part| part.link == name)
                .expect("admitted assembly link")
        };
        let mut parts = vec![None; self.description.parts.len()];
        for link in &self.robot.links {
            let name = &self.link_names[link.urdf_link_index];
            parts[part_index(name)] = Some(transform(link.body.position()));
        }
        let parts = parts
            .into_iter()
            .map(|pose| pose.expect("admitted spawn pose"))
            .collect::<Vec<_>>();
        let root_part = part_index(&self.description.root_link);
        let joints = self
            .robot
            .joints
            .iter()
            .map(|joint| super::measurements::JointAnchor {
                parent: part_index(&self.link_names[joint.link1]),
                child: part_index(&self.link_names[joint.link2]),
                from: joint.joint.local_frame1.translation,
                to: joint.joint.local_frame2.translation,
            })
            .collect();
        super::measurements::Spawn {
            root: parts[root_part],
            root_part: Some(root_part),
            parts,
            joints,
        }
    }

    pub fn spawn(
        mut self,
        state: &mut NexusState,
        bindings: &AssemblyBindings,
        group_index: u32,
        position: Vector,
        heading: f32,
    ) -> Result<SpawnedAssembly> {
        self.place(position, heading);
        let group = Group::from_bits_retain(1 << group_index);
        let mut handles = BTreeMap::new();
        let mut shapes = BTreeMap::new();
        for link in self.robot.links {
            let name = &self.link_names[link.urdf_link_index];
            let body = state.insert_body(link.body, RbdCoupling::None);
            let mut collider = link
                .colliders
                .into_iter()
                .next()
                .expect("admitted collider")
                .collider;
            collider.set_collision_groups(InteractionGroups::new(
                group,
                Group::ALL & !group,
                Default::default(),
            ));
            shapes.insert(
                name.clone(),
                (collider.shared_shape().clone(), *collider.position()),
            );
            state.insert_collider_in(0, collider, Some(body));
            handles.insert(name.clone(), body);
        }
        let joints = self.robot.joints;
        let mut pending: Vec<_> = joints.into_iter().collect();
        let mut placed = BTreeSet::from([self.description.root_link.as_str()]);
        let mut child_by_joint = BTreeMap::new();
        while !pending.is_empty() {
            let index = pending
                .iter()
                .position(|joint| placed.contains(self.link_names[joint.link1].as_str()))
                .context("URDF joints lost their admitted root order")?;
            let mut joint = pending.remove(index);
            let name = &self.description.joints[joint.urdf_joint_index].name;
            if let Some(motor) = bindings.motors.iter().find(|motor| &motor.joint == name) {
                joint
                    .joint
                    .set_motor_model(JointAxis::AngX, MotorModel::ForceBased)
                    .set_motor_velocity(JointAxis::AngX, 0.0, 12.0)
                    .set_motor_max_force(JointAxis::AngX, motor.max_effort_nm);
            }
            let parent = self.link_names[joint.link1].as_str();
            let child = self.link_names[joint.link2].as_str();
            state
                .insert_multibody_joint(handles[parent], handles[child], joint.joint)
                .context("Nexus rejected an admitted URDF joint")?;
            child_by_joint.insert(name.clone(), handles[child]);
            placed.insert(child);
        }
        let root = handles[&self.description.root_link];
        let cargo = handles[&bindings.observation_link];
        let parts = self
            .description
            .parts
            .into_iter()
            .map(|layout| {
                let handle = handles[&layout.link];
                let (shape, local_pose) = shapes.remove(&layout.link).expect("admitted collider");
                (layout, handle, shape, local_pose)
            })
            .collect();
        Ok(SpawnedAssembly {
            root,
            cargo,
            parts,
            child_by_joint,
        })
    }
}

pub(crate) struct SpawnedAssembly {
    pub root: RigidBodyHandle,
    cargo: RigidBodyHandle,
    parts: Vec<(PartLayout, RigidBodyHandle, SharedShape, Pose)>,
    child_by_joint: BTreeMap<String, RigidBodyHandle>,
}

pub(crate) struct SolvedAssembly {
    pub layout: Vec<PartLayout>,
    parts: Vec<(usize, SharedShape, Pose)>,
    pub poses: Vec<PartTransform>,
    pub cargo_pose: Pose,
    pub cargo_velocity: Vector,
    cargo_slot: usize,
    pub motor_slots: Vec<u32>,
    joints: BTreeMap<String, JointSample>,
    pub grounded: bool,
}

struct JointSample {
    slot: usize,
    angle: f32,
    velocity: f32,
}

impl SpawnedAssembly {
    pub fn bind(
        self,
        state: &NexusState,
        infos: &[MultibodyInfo],
        poses: &[Pose],
        bindings: &AssemblyBindings,
    ) -> Result<SolvedAssembly> {
        let slot = |handle| {
            state
                .rigid_body_gpu_index(0, handle)
                .map(|slot| slot as usize)
                .context("Nexus omitted an assembly body")
        };
        let multibodies = state
            .rbd
            .as_ref()
            .context("Nexus omitted the rigid state")?
            .multibodies();
        let joints = self
            .child_by_joint
            .into_iter()
            .map(|(name, handle)| {
                let [body, link] = multibodies.link_of_body(0, slot(handle)? as u32);
                let info = infos
                    .get(body as usize)
                    .context("Nexus omitted an assembly multibody")?;
                ensure!(link < info.num_links, "Nexus omitted an assembly hinge");
                Ok((
                    name,
                    JointSample {
                        slot: (info.first_link + link) as usize,
                        angle: 0.0,
                        velocity: 0.0,
                    },
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let motor_slots = bindings
            .motors
            .iter()
            .map(|motor| joints[&motor.joint].slot as u32)
            .collect();
        let mut layout = Vec::with_capacity(self.parts.len());
        let mut parts = Vec::with_capacity(self.parts.len());
        for (part, handle, shape, pose) in self.parts {
            layout.push(part);
            parts.push((slot(handle)?, shape, pose));
        }
        let cargo_slot = slot(self.cargo)?;
        let cargo_pose = *poses
            .get(cargo_slot)
            .context("Nexus omitted the initial cargo pose")?;
        let mut active = SolvedAssembly {
            poses: Vec::with_capacity(parts.len()),
            layout,
            parts,
            cargo_pose,
            cargo_velocity: Vector::ZERO,
            cargo_slot,
            motor_slots,
            joints,
            grounded: false,
        };
        active.read_poses(poses)?;
        Ok(active)
    }
}

impl SolvedAssembly {
    pub(super) fn terrain_support(&self, ground: &GroundGrid, poses: &[Pose]) -> Result<bool> {
        // read_poses has already checked these slots and transformed each link.
        super::terrain::supports(
            ground,
            self.parts
                .iter()
                .map(|(slot, shape, local)| (shape.as_ref(), poses[*slot] * *local)),
        )
    }

    pub fn joint(&self, name: &str) -> Result<(f32, f32)> {
        let sample = self
            .joints
            .get(name)
            .context("Nexus omitted a named joint")?;
        Ok((sample.angle, sample.velocity))
    }

    pub fn observe(
        &mut self,
        poses: &[Pose],
        links: &[MultibodyLinkWorkspace],
        dt: f32,
    ) -> Result<()> {
        let cargo = *poses
            .get(self.cargo_slot)
            .context("Nexus omitted the cargo link pose")?;
        self.cargo_velocity = (cargo.translation - self.cargo_pose.translation) / dt;
        self.cargo_pose = cargo;
        self.read_poses(poses)?;
        for joint in self.joints.values_mut() {
            let angle = links
                .get(joint.slot)
                .context("Nexus omitted a joint measurement")?
                .coords[0];
            ensure!(
                angle.is_finite(),
                "Nexus reported an invalid joint measurement"
            );
            let delta = angle - joint.angle;
            joint.velocity = delta.sin().atan2(delta.cos()) / dt;
            joint.angle = angle;
        }
        Ok(())
    }

    fn read_poses(&mut self, poses: &[Pose]) -> Result<()> {
        self.poses.clear();
        let mut bottom = f32::INFINITY;
        for (body_slot, shape, local_pose) in &self.parts {
            let pose = poses
                .get(*body_slot)
                .context("Nexus omitted an assembly pose")?;
            let sample = transform(pose);
            ensure!(sample.valid(), "Nexus reported an invalid assembly pose");
            self.poses.push(sample);
            let geom_pose = *pose * *local_pose;
            bottom = bottom.min(shape.compute_aabb(&geom_pose).mins.y);
        }
        self.grounded = super::assembly_touches_floor(bottom);
        Ok(())
    }
}

pub(crate) fn parse(bytes: &[u8], bindings: &AssemblyBindings) -> Result<GroundAssembly> {
    ensure!(
        (1..=MAX_URDF_BYTES).contains(&bytes.len()),
        "vehicle URDF exceeds its input limit"
    );
    let text = std::str::from_utf8(bytes).context("vehicle URDF must be UTF-8")?;
    check_xml(text)?;
    let mut parsed = urdf_rs::read_from_string(text)
        .map_err(|_| anyhow::anyhow!("vehicle URDF is malformed"))?;
    let root = check_robot(&parsed, bindings)?.to_owned();
    let mut visuals = BTreeMap::new();
    for link in &mut parsed.links {
        if let Some(visual) = take_visual(link)? {
            visuals.insert(link.name.clone(), visual);
        }
        normalize_rotation(&mut link.inertial.origin);
        normalize_rotation(&mut link.collision[0].origin);
    }
    for joint in &mut parsed.joints {
        normalize_rotation(&mut joint.origin);
    }
    let mut robot = UrdfRobot::from_robot(
        &parsed,
        UrdfLoaderOptions {
            squeeze_empty_fixed_links: false,
            create_colliders_from_visual_shapes: false,
            apply_imported_mass_props: false,
            rigid_body_blueprint: RigidBodyBuilder::dynamic().can_sleep(false),
            collider_blueprint: ColliderBuilder::ball(0.5).density(0.0).friction(0.8),
            ..Default::default()
        },
        Path::new(""),
    );
    ensure!(
        robot.links.len() == parsed.links.len() && robot.joints.len() == parsed.joints.len(),
        "URDF conversion changed the admitted topology"
    );
    // Rapier's URDF converter applies the inertial origin's translation but
    // does not rotate its tensor. Supply the mass properties in the link frame
    // with Rapier's own transform and keep the converter's joint/collider frames.
    for link in &mut robot.links {
        let inertial = &parsed.links[link.urdf_link_index].inertial;
        let [roll, pitch, yaw] = inertial.origin.rpy.0.map(|value| value as f32);
        let frame = Pose::from_parts(
            Vector::from_array(inertial.origin.xyz.0.map(|value| value as f32)),
            Rotation::from_euler(EulerRot::ZYX, yaw, pitch, roll),
        );
        let mass = MassProperties::with_inertia_matrix(
            Vector::ZERO,
            inertial.mass.value as f32,
            inertia_matrix(&inertial.inertia),
        );
        link.body
            .set_additional_mass_properties(mass.transform_by(&frame), false);
    }
    let mut parts = robot
        .links
        .iter()
        .map(|link| {
            let [collider] = link.colliders.as_slice() else {
                bail!("URDF conversion omitted an admitted primitive");
            };
            let source = &parsed.links[link.urdf_link_index];
            Ok(PartLayout {
                link: source.name.clone(),
                geometry: geometry(&source.collision[0].geometry)?,
                collider_pose: transform(collider.collider.position()),
                visual: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    parts.sort_by(|left, right| left.link.cmp(&right.link));
    let joints = parsed.joints.iter().map(joint_description).collect();
    Ok(GroundAssembly {
        robot,
        mass_kg: parsed
            .links
            .iter()
            .map(|link| link.inertial.mass.value as f32)
            .sum(),
        link_names: parsed.links.iter().map(|link| link.name.clone()).collect(),
        description: AssemblyDescription {
            root_link: root,
            parts,
            joints,
        },
        visuals,
    })
}

fn take_visual(link: &mut urdf_rs::Link) -> Result<Option<DeclaredVisual>> {
    let mut entries = std::mem::take(&mut link.visual);
    ensure!(entries.len() <= 1, "each link accepts at most one visual");
    let Some(mut visual) = entries.pop() else {
        return Ok(None);
    };
    let Geometry::Mesh {
        filename,
        scale: None,
    } = visual.geometry
    else {
        bail!("a link visual must be a static GLB in link-local metres");
    };
    ensure!(
        filename.len() <= 256
            && filename.ends_with(".glb")
            && filename
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-/.".contains(&byte)),
        "a link visual must use a package-relative GLB path"
    );
    crate::source_path::safe_relative(&filename)?;
    check_origin(&visual.origin)?;
    normalize_rotation(&mut visual.origin);
    let [roll, pitch, yaw] = visual.origin.rpy.0.map(|value| value as f32);
    let pose = Pose::from_parts(
        Vector::from_array(visual.origin.xyz.0.map(|value| value as f32)),
        Rotation::from_euler(EulerRot::ZYX, yaw, pitch, roll),
    );
    Ok(Some(DeclaredVisual {
        file: filename,
        origin: transform(&pose),
    }))
}

pub(crate) fn transform(pose: &Pose) -> PartTransform {
    PartTransform {
        translation_m: pose.translation.to_array(),
        rotation_xyzw: pose.rotation.to_array(),
    }
}

fn check_robot<'a>(robot: &'a Robot, bindings: &AssemblyBindings) -> Result<&'a str> {
    ensure!(
        (2..=MAX_LINKS).contains(&robot.links.len()) && robot.joints.len() + 1 == robot.links.len(),
        "vehicle URDF must have a bounded tree of articulated links"
    );
    let mut links = BTreeMap::new();
    let mut total_mass = 0.0;
    for link in &robot.links {
        ensure!(valid_name(&link.name), "invalid URDF link name");
        let [collider] = link.collision.as_slice() else {
            bail!("each URDF link requires exactly one collision primitive");
        };
        check_origin(&link.inertial.origin)?;
        check_origin(&collider.origin)?;
        let mass = f64::from(link.inertial.mass.value as f32);
        ensure!(
            mass.is_finite() && mass > 0.0,
            "URDF link mass must be positive"
        );
        check_inertia(&link.inertial.inertia, mass)?;
        total_mass += mass;
        let local_radius = length(collider.origin.xyz.0)
            + match geometry(&collider.geometry)? {
                PartGeometry::Cuboid { half_extents_m } => length(half_extents_m.map(f64::from)),
                PartGeometry::Cylinder {
                    radius_m,
                    half_length_m,
                } => f64::from(radius_m).hypot(f64::from(half_length_m)),
            };
        ensure!(
            links.insert(link.name.as_str(), local_radius).is_none(),
            "duplicate URDF link name"
        );
    }
    ensure!(
        (2.0..=MAX_ASSEMBLY_MASS_KG).contains(&total_mass),
        "vehicle assembly mass is outside the supported bounds"
    );
    ensure!(
        links.contains_key(bindings.observation_link.as_str()),
        "delivery link is not in the vehicle assembly"
    );
    let mut parents = BTreeMap::new();
    let mut joints = BTreeMap::new();
    for joint in &robot.joints {
        ensure!(valid_name(&joint.name), "invalid URDF joint name");
        check_joint(joint)?;
        let parent = joint.parent.link.as_str();
        let child = joint.child.link.as_str();
        ensure!(
            links.contains_key(parent) && links.contains_key(child),
            "URDF joint refers to an undeclared link"
        );
        ensure!(
            parents.insert(child, joint).is_none(),
            "a URDF link has more than one parent"
        );
        ensure!(
            joints.insert(joint.name.as_str(), joint).is_none(),
            "duplicate URDF joint name"
        );
    }
    let mut roots = links
        .keys()
        .copied()
        .filter(|name| !parents.contains_key(name));
    let root = roots.next().context("vehicle URDF has no root")?;
    ensure!(roots.next().is_none(), "vehicle URDF has several roots");
    for (link, radius) in links {
        let mut current = link;
        let mut full_radius = radius;
        for _ in 0..robot.links.len() {
            if let Some(joint) = parents.get(current) {
                full_radius += length(joint.origin.xyz.0);
                current = &joint.parent.link;
            } else {
                break;
            }
        }
        ensure!(
            current == root,
            "vehicle URDF contains a disconnected cycle"
        );
        ensure!(
            full_radius <= CONTACT_MARGIN_M,
            "vehicle shape exceeds the available ground margin around its route"
        );
    }
    check_bindings(bindings, joints, total_mass)?;
    Ok(root)
}

fn check_bindings(
    bindings: &AssemblyBindings,
    joints: BTreeMap<&str, &Joint>,
    mass_kg: f64,
) -> Result<()> {
    ensure!(
        (1..=4).contains(&bindings.motors.len()) && bindings.observations.len() <= 32,
        "vehicle assembly has too many or too few controller channels"
    );
    let mut slots = BTreeSet::new();
    let mut actuated_joints = BTreeSet::new();
    for motor in &bindings.motors {
        let joint = joints
            .get(motor.joint.as_str())
            .context("motor refers to an undeclared joint")?;
        ensure!(
            slot(motor.slot) && slots.insert(motor.slot) && actuated_joints.insert(&motor.joint),
            "invalid or duplicate motor binding"
        );
        ensure!(
            matches!(
                joint.joint_type,
                JointType::Continuous | JointType::Revolute
            ),
            "velocity motors require a hinge joint"
        );
        let speed = f64::from(motor.max_velocity_rad_s);
        let effort = f64::from(motor.max_effort_nm);
        // Reuse the existing mass-scaled torque envelope and limit the target
        // to at most one radian per nominal 60 Hz physics step.
        ensure!(
            speed > 0.0
                && speed <= joint.limit.velocity.min(60.0)
                && effort > 0.0
                && effort <= joint.limit.effort.min(10.0 * mass_kg),
            "motor exceeds its positive URDF or host limits"
        );
    }
    slots.clear();
    for observation in &bindings.observations {
        ensure!(
            slot(observation.slot) && slots.insert(observation.slot),
            "invalid or duplicate observation binding"
        );
        match &observation.source {
            ObservationSource::Route { measure } => ensure!(
                !matches!(
                    measure,
                    VehicleObservation::Tick | VehicleObservation::StepSeconds
                ),
                "tick and step duration already belong to the guest step"
            ),
            ObservationSource::JointAngleRadians { joint }
            | ObservationSource::JointVelocityRadiansPerSecond { joint } => ensure!(
                joints.get(joint.as_str()).is_some_and(|joint| matches!(
                    joint.joint_type,
                    JointType::Continuous | JointType::Revolute
                )),
                "joint observation requires a declared hinge"
            ),
        }
    }
    Ok(())
}

fn slot(value: u32) -> bool {
    (1..=i32::MAX as u32).contains(&value)
}

fn valid_name(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
}

fn length(value: [f64; 3]) -> f64 {
    value.into_iter().map(|v| v * v).sum::<f64>().sqrt()
}

fn check_origin(origin: &urdf_rs::Pose) -> Result<()> {
    ensure!(
        length(origin.xyz.0) <= CONTACT_MARGIN_M && origin.rpy.iter().all(|v| v.is_finite()),
        "invalid URDF local origin"
    );
    Ok(())
}

fn normalize_rotation(origin: &mut urdf_rs::Pose) {
    origin.rpy.0 = origin
        .rpy
        .0
        .map(|value| value.rem_euclid(std::f64::consts::TAU));
}

fn check_inertia(inertia: &Inertia, mass: f64) -> Result<()> {
    let Inertia {
        ixx,
        ixy,
        ixz,
        iyy,
        iyz,
        izz,
    } = *inertia;
    let [ixx, ixy, ixz, iyy, iyz, izz] =
        [ixx, ixy, ixz, iyy, iyz, izz].map(|value| f64::from(value as f32));
    let minor = ixx * iyy - ixy * ixy;
    let determinant = ixx * (iyy * izz - iyz * iyz) - ixy * (ixy * izz - iyz * ixz)
        + ixz * (ixy * iyz - iyy * ixz);
    let moment_limit = mass * CONTACT_MARGIN_M.powi(2);
    ensure!(
        [ixx, ixy, ixz, iyy, iyz, izz]
            .iter()
            .all(|term| (-moment_limit..=moment_limit).contains(term))
            && ixx > 0.0
            && minor > 0.0
            && determinant > 0.0,
        "URDF inertia must be a finite positive-definite tensor"
    );
    let principal =
        MassProperties::with_inertia_matrix(Vector::ZERO, mass as f32, inertia_matrix(inertia))
            .principal_inertia();
    let largest = principal.max_element();
    ensure!(
        principal.is_finite()
            && principal.min_element() > 0.0
            && largest <= principal.element_sum() - largest + largest * 1e-5,
        "URDF principal moments do not describe a physical inertia"
    );
    Ok(())
}

fn inertia_matrix(inertia: &Inertia) -> Matrix {
    Matrix::from_cols(
        Vector::new(inertia.ixx as f32, inertia.ixy as f32, inertia.ixz as f32),
        Vector::new(inertia.ixy as f32, inertia.iyy as f32, inertia.iyz as f32),
        Vector::new(inertia.ixz as f32, inertia.iyz as f32, inertia.izz as f32),
    )
}

fn check_joint(joint: &Joint) -> Result<()> {
    check_origin(&joint.origin)?;
    ensure!(
        matches!(
            joint.joint_type,
            JointType::Fixed | JointType::Continuous | JointType::Revolute
        ),
        "unsupported URDF ground joint"
    );
    if joint.joint_type != JointType::Fixed {
        ensure!(
            (0.999..=1.001).contains(&length(joint.axis.xyz.0))
                && (0.0..=f64::MAX).contains(&joint.limit.velocity)
                && (0.0..=f64::MAX).contains(&joint.limit.effort),
            "invalid URDF hinge axis or actuator limit"
        );
    }
    if joint.joint_type == JointType::Revolute {
        ensure!(
            (-std::f64::consts::PI..=0.0).contains(&joint.limit.lower)
                && (0.0..=std::f64::consts::PI).contains(&joint.limit.upper)
                && joint.limit.lower < joint.limit.upper,
            "URDF hinge limits must contain its initial position"
        );
    }
    Ok(())
}

fn joint_description(joint: &Joint) -> AssemblyJoint {
    let kind = match joint.joint_type {
        JointType::Fixed => AssemblyJointKind::Fixed,
        JointType::Continuous => AssemblyJointKind::Continuous,
        JointType::Revolute => AssemblyJointKind::Revolute,
        _ => unreachable!("validated ground joint"),
    };
    AssemblyJoint {
        name: joint.name.clone(),
        parent_link: joint.parent.link.clone(),
        child_link: joint.child.link.clone(),
        kind,
        axis: (joint.joint_type != JointType::Fixed)
            .then(|| joint.axis.xyz.0.map(|value| value as f32)),
        limits_rad: (joint.joint_type == JointType::Revolute)
            .then_some([joint.limit.lower as f32, joint.limit.upper as f32]),
    }
}

fn dimension(half_length: f64) -> Result<f32> {
    ensure!(
        (MIN_HALF_EXTENT_M..=MAX_HALF_EXTENT_M).contains(&half_length),
        "URDF collision primitive dimensions are outside the supported bounds"
    );
    Ok(half_length as f32)
}

fn geometry(geometry: &Geometry) -> Result<PartGeometry> {
    Ok(match geometry {
        Geometry::Box { size } => PartGeometry::Cuboid {
            half_extents_m: [
                dimension(size[0] * 0.5)?,
                dimension(size[1] * 0.5)?,
                dimension(size[2] * 0.5)?,
            ],
        },
        Geometry::Cylinder { radius, length } => PartGeometry::Cylinder {
            radius_m: dimension(*radius)?,
            half_length_m: dimension(*length * 0.5)?,
        },
        _ => bail!("unsupported URDF collision primitive"),
    })
}

// urdf-rs accepts extension elements in several places. Bound the tree and
// explicitly reject constructs that the ground loader does not implement.
fn check_xml(text: &str) -> Result<()> {
    let mut reader = Reader::from_str(text);
    let mut depth = 0;
    let mut elements = 0;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(start) | Event::Empty(start) => {
                elements += 1;
                let name = start.name();
                let allowed: &[&[u8]] = match name.as_ref() {
                    b"robot" => &[b"name", b"version"],
                    b"link" | b"collision" | b"visual" => &[b"name"],
                    b"joint" => &[b"name", b"type"],
                    b"origin" => &[b"xyz", b"rpy"],
                    b"parent" | b"child" => &[b"link"],
                    b"inertial" | b"geometry" => &[],
                    b"mass" => &[b"value"],
                    b"inertia" => &[b"ixx", b"ixy", b"ixz", b"iyy", b"iyz", b"izz"],
                    b"box" => &[b"size"],
                    b"cylinder" => &[b"radius", b"length"],
                    b"mesh" => &[b"filename"],
                    b"axis" => &[b"xyz"],
                    b"limit" => &[b"lower", b"upper", b"effort", b"velocity"],
                    _ => bail!("URDF contains an unsupported element"),
                };
                for attribute in start.attributes() {
                    let attribute = attribute?;
                    ensure!(
                        allowed.contains(&attribute.key.as_ref())
                            && !attribute.value.contains(&b'&'),
                        "URDF contains an unsupported attribute"
                    );
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
                ensure!(
                    depth <= 8 && elements <= 20 * MAX_LINKS,
                    "URDF is too deeply nested or too large"
                );
            }
            Event::End(_) => depth -= 1,
            Event::Text(text) if text.iter().all(u8::is_ascii_whitespace) => (),
            Event::Decl(_) | Event::Comment(_) => (),
            Event::Eof => return Ok(()),
            _ => bail!("URDF may only contain bounded primitive assembly elements"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::vehicle::ModelDescriptor;
    use nexus3d::rapier::prelude::RigidBodyAdditionalMassProps;

    const URDF: &str = include_str!("../../../../examples/nexus-assembly/cart.urdf");
    const DESCRIPTOR: &str = include_str!("../../../../examples/nexus-assembly/model.json");

    fn bindings() -> AssemblyBindings {
        serde_json::from_str::<ModelDescriptor>(DESCRIPTOR)
            .unwrap()
            .assembly
            .unwrap()
    }

    #[test]
    fn warehouse_cart_preserves_link_origins_and_primitive_frames() {
        let assembly = parse(URDF.as_bytes(), &bindings()).unwrap();
        let description = assembly.description();
        assert_eq!(description.root_link, "cart");
        assert_eq!(description.parts.len(), 9);
        assert_eq!(description.joints.len(), 8);
        assert!(
            description
                .parts
                .windows(2)
                .all(|pair| pair[0].link < pair[1].link)
        );
        let root = &assembly.robot.links[0].body;
        assert_eq!(root.position().translation.to_array(), [0.0; 3]);
        let Some(RigidBodyAdditionalMassProps::MassProps(inertial)) =
            root.mass_properties().additional_local_mprops.as_deref()
        else {
            panic!("the root's authored inertia was omitted");
        };
        assert_eq!(inertial.local_com.to_array(), [0.02, 0.0, 0.03]);
        assert!(inertial.reconstruct_inertia_matrix().x_axis.y.abs() > 0.05);
        let hitch = description
            .joints
            .iter()
            .find(|joint| joint.name == "hitch")
            .unwrap();
        assert_eq!(hitch.child_link, "trailer");
        assert_eq!(hitch.axis, Some([0.0, 0.0, 1.0]));
        assert_eq!(hitch.limits_rad, Some([-0.85, 0.85]));
        let wheel = description
            .parts
            .iter()
            .find(|part| part.link == "left-wheel")
            .unwrap();
        assert_eq!(
            wheel.geometry,
            PartGeometry::Cylinder {
                radius_m: 0.16,
                half_length_m: 0.04
            }
        );
        assert!(wheel.collider_pose.rotation_xyzw[3].abs() > 0.9999);
        let equivalent = URDF.replace("0.14 -0.09 0.25", "0.14 -0.09 12.816370614359172");
        let normalized = parse(equivalent.as_bytes(), &bindings()).unwrap();
        let Some(RigidBodyAdditionalMassProps::MassProps(normalized_inertial)) =
            normalized.robot.links[0]
                .body
                .mass_properties()
                .additional_local_mprops
                .as_deref()
        else {
            panic!("normalized frame lost the mass properties");
        };
        assert!(
            normalized_inertial
                .reconstruct_inertia_matrix()
                .abs_diff_eq(inertial.reconstruct_inertia_matrix(), 1e-5)
        );
    }

    #[test]
    fn admitted_visual_is_link_local_and_never_reaches_the_collider_converter() {
        let visual = r#"<visual><origin xyz="0 0 0.2"/><geometry><mesh filename="visual/body.glb"/></geometry></visual>"#;
        let source = URDF.replace(
            r#"<link name="cart">"#,
            &format!(r#"<link name="cart">{visual}"#),
        );
        let mut assembly = parse(source.as_bytes(), &bindings()).unwrap();
        assert_eq!(assembly.visuals["cart"].file, "visual/body.glb");
        let sha256 = "12".repeat(32).try_into().unwrap();
        assembly
            .bind_visuals(&BTreeMap::from([("cart".to_owned(), sha256)]))
            .unwrap();
        let cart = assembly
            .description
            .parts
            .iter()
            .find(|part| part.link == "cart")
            .unwrap();
        assert_eq!(
            cart.visual.as_ref().unwrap().origin.translation_m,
            [0., 0., 0.2]
        );
        assert!(matches!(cart.geometry, PartGeometry::Cuboid { .. }));
        for bad in [
            "../body.glb",
            "https://outside.test/body.glb",
            "visual/body.obj",
            "visual/%2e.glb",
        ] {
            assert!(
                parse(
                    source.replace("visual/body.glb", bad).as_bytes(),
                    &bindings()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn rejects_unsupported_resources_and_invalid_physics_before_conversion() {
        let bindings = bindings();
        for (source, expected) in [
            (
                URDF.replace(
                    "<box size=\"0.85 0.48 0.24\"/>",
                    "<mesh filename=\"file:///private.obj\"/>",
                ),
                "unsupported URDF collision primitive",
            ),
            (
                format!(
                    "<!DOCTYPE robot SYSTEM \"file:///private.dtd\">{}",
                    URDF.split_once("?>").unwrap().1
                ),
                "bounded primitive",
            ),
            (
                URDF.replace("value=\"12\"", "value=\"0\""),
                "mass must be positive",
            ),
            (
                URDF.replace("ixx=\"0.6\"", "ixx=\"-0.6\""),
                "positive-definite",
            ),
            (
                URDF.replace("ixx=\"0.6\"", "ixx=\"4.0\""),
                "physical inertia",
            ),
            (
                URDF.replace(
                    "effort=\"0\" velocity=\"10\"",
                    "effort=\"-1\" velocity=\"10\"",
                ),
                "hinge axis or actuator limit",
            ),
            (
                URDF.replace("axis xyz=\"0 1 0\"", "axis xyz=\"0 0 0\""),
                "hinge axis",
            ),
            (
                URDF.replace("child link=\"left-wheel\"", "child link=\"cart\""),
                "disconnected cycle",
            ),
        ] {
            let error = parse(source.as_bytes(), &bindings).err().unwrap();
            assert!(error.to_string().contains(expected), "{error}");
        }
        let mut invalid = bindings;
        invalid.motors[0].max_effort_nm = 17.0;
        let error = parse(URDF.as_bytes(), &invalid).err().unwrap();
        assert!(error.to_string().contains("URDF or host limits"));
    }
}
