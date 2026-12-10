//! Admit a bounded, caller-owned URDF before giving it to the Rapier converter.
use crate::api::{
    assembly::{PartGeometry, PartLayout, PartTransform},
    vehicle::{
        AssemblyBindings, AssemblyDescription, AssemblyJoint, AssemblyJointKind, ObservationSource,
        VehicleObservation,
    },
};
use anyhow::{Context, Result, bail, ensure};
use nexus3d::rapier::prelude::{ColliderBuilder, Pose, RigidBodyBuilder};
use quick_xml::{Reader, events::Event};
use rapier3d_urdf::{
    UrdfLoaderOptions, UrdfRobot,
    urdf_rs::{self, Geometry, Inertia, Joint, JointType, Robot},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) const SECTION: &str = "ai.veoveo.vehicle.urdf";
const MAX_URDF_BYTES: usize = 16 * 1024;
pub(super) const MAX_LINKS: usize = 12;

// The floor extends five metres beyond the ends of the allowed route coordinates.
// Budget the sum of link offsets even when the cart and trailer articulate.
const CONTACT_MARGIN_M: f64 = 5.0;
const MAX_HALF_EXTENT_M: f64 = 2.0;
const MIN_HALF_EXTENT_M: f64 = 0.01;
const MAX_ASSEMBLY_MASS_KG: f64 = 100.0;

pub(super) struct GroundAssembly {
    robot: UrdfRobot,
    description: AssemblyDescription,
}

impl GroundAssembly {
    pub fn description(&self) -> &AssemblyDescription {
        &self.description
    }
}

pub(super) fn parse(bytes: &[u8], bindings: &AssemblyBindings) -> Result<GroundAssembly> {
    ensure!(
        (1..=MAX_URDF_BYTES).contains(&bytes.len()),
        "vehicle URDF exceeds its input limit"
    );
    let text = std::str::from_utf8(bytes).context("vehicle URDF must be UTF-8")?;
    check_xml(text)?;
    let parsed = urdf_rs::read_from_string(text)
        .map_err(|_| anyhow::anyhow!("vehicle URDF is malformed"))?;
    let root = check_robot(&parsed, bindings)?;
    let robot = UrdfRobot::from_robot(
        &parsed,
        UrdfLoaderOptions {
            squeeze_empty_fixed_links: false,
            create_colliders_from_visual_shapes: false,
            apply_imported_mass_props: true,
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
            })
        })
        .collect::<Result<Vec<_>>>()?;
    parts.sort_by(|left, right| left.link.cmp(&right.link));
    let joints = parsed.joints.iter().map(joint_description).collect();
    Ok(GroundAssembly {
        robot,
        description: AssemblyDescription {
            root_link: root.to_owned(),
            parts,
            joints,
        },
    })
}

pub(super) fn transform(pose: &Pose) -> PartTransform {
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
        links.contains_key(bindings.delivery_link.as_str()),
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
        length(origin.xyz.0) <= CONTACT_MARGIN_M
            && origin
                .rpy
                .iter()
                .all(|v| (-std::f64::consts::TAU..=std::f64::consts::TAU).contains(v)),
        "invalid URDF local origin"
    );
    Ok(())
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
    Ok(())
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
                && joint.limit.velocity.is_finite()
                && joint.limit.effort.is_finite(),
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
            .then(|| [joint.limit.lower as f32, joint.limit.upper as f32]),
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
                    b"link" | b"collision" => &[b"name"],
                    b"joint" => &[b"name", b"type"],
                    b"origin" => &[b"xyz", b"rpy"],
                    b"parent" | b"child" => &[b"link"],
                    b"inertial" | b"geometry" => &[],
                    b"mass" => &[b"value"],
                    b"inertia" => &[b"ixx", b"ixy", b"ixz", b"iyy", b"iyz", b"izz"],
                    b"box" => &[b"size"],
                    b"cylinder" => &[b"radius", b"length"],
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
            Event::Text(text) if text.as_ref().iter().all(u8::is_ascii_whitespace) => (),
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
        assert_eq!(description.parts.len(), 8);
        assert_eq!(description.joints.len(), 7);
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
                "unsupported element",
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
