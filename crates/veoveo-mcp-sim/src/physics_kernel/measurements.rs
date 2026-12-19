//! Caller-supplied browser samples and server-derived physical evidence.
use super::{
    DT_S, VehicleConfig, assembly_grounded, assembly_touches_floor, chassis_grounded,
    chassis_spawn, spawn_heading, vehicle,
};
use crate::api::{
    assembly::{PartGeometry, PartTransform, valid_layout},
    live::{ObservationFrame, ObservedVehicle, PoseObservation},
};
use anyhow::{Context, Result, ensure};
use nexus3d::{
    rapier::prelude::{RigidBodyBuilder, SharedShape},
    rbd::math::{Pose, Vec3},
};
use serde::{Deserialize, Serialize};

// Root and body poses may differ slightly from the CPU initialization after GPU conversion.
const SPAWN_TOLERANCE_M: f32 = 0.002;
const ANCHOR_TOLERANCE_M: f32 = 0.05;
// The maximum measured step allows 120 m/s at 60 Hz, well above admitted cruise speeds.
const MAX_STEP_DISTANCE_M: f32 = 2.0;
// A hard floor exists over the actual shared scene. Leave room for contact penetration.
const MAX_FLOOR_PENETRATION_M: f32 = 0.25;

pub(super) struct JointAnchor {
    pub parent: usize,
    pub child: usize,
    pub from: Vec3,
    pub to: Vec3,
}

pub(super) struct Spawn {
    pub root: PartTransform,
    pub root_part: Option<usize>,
    pub parts: Vec<PartTransform>,
    pub joints: Vec<JointAnchor>,
}

/// Replies from the executing browser. The external tag lets serde_json decode
/// decimal pose values directly into f32 even with arbitrary precision enabled.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ClientMessage {
    Device { profile: String },
    Measure(Sample),
    DeviceUnavailable {},
    DeviceTimeout {},
    DeviceLost {},
    ExecutionFailed {},
}

/// The executing browser supplies only poses. It cannot send velocity or delivery facts.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sample {
    pub tick: u32,
    pub roots: Vec<Root>,
    pub links: Vec<PartTransform>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Root {
    pub entity: String,
    pub pose: PartTransform,
}

impl From<ObservationFrame> for Sample {
    fn from(frame: ObservationFrame) -> Self {
        Self {
            tick: frame.tick,
            roots: frame
                .poses
                .into_iter()
                .map(|pose| Root {
                    entity: pose.entity,
                    pose: PartTransform {
                        translation_m: pose.translation_m,
                        rotation_xyzw: pose.rotation_xyzw,
                    },
                })
                .collect(),
            links: frame.part_poses,
        }
    }
}

pub struct Evidence {
    pub frame: ObservationFrame,
    pub measured: Vec<PoseObservation>,
    pub grounded: Vec<bool>,
}

struct Vehicle {
    entity: String,
    half_extents: [f32; 3],
    first_part: usize,
    colliders: Vec<(SharedShape, Pose)>,
    cargo: Option<usize>,
    spawn: Spawn,
}

/// An exact admitted physical layout and the last accepted sample of its Task.
pub struct Verifier {
    vehicles: Vec<Vehicle>,
    part_count: usize,
    previous: Option<Sample>,
    ground: Option<crate::api::ground::GroundGrid>,
}

impl Verifier {
    #[cfg(all(test, feature = "server"))]
    pub(crate) fn initial_sample_for_test(&self) -> Sample {
        Sample {
            tick: 0,
            roots: self
                .vehicles
                .iter()
                .map(|vehicle| Root {
                    entity: vehicle.entity.clone(),
                    pose: vehicle.spawn.root,
                })
                .collect(),
            links: self
                .vehicles
                .iter()
                .flat_map(|vehicle| vehicle.spawn.parts.iter().copied())
                .collect(),
        }
    }

    pub(crate) fn prepare(
        configs: &[VehicleConfig],
        rovers: &mut [vehicle::Vehicle],
        ground: Option<crate::api::ground::GroundGrid>,
    ) -> Result<(Self, Vec<ObservedVehicle>)> {
        ensure!(
            configs.len() == rovers.len(),
            "the admitted vehicle configurations differ"
        );
        let mut admitted = Vec::with_capacity(rovers.len());
        let mut spawns = Vec::with_capacity(rovers.len());
        let launch = ground
            .as_ref()
            .map(|ground| super::prepare_terrain(ground, configs, rovers))
            .transpose()?;
        for (index, (config, rover)) in configs.iter().zip(rovers).enumerate() {
            let mut vehicle = ObservedVehicle {
                entity: config.entity.clone(),
                half_extents_m: rover.half_extents,
                start_xz_m: config.start_xz_m,
                destination_xz_m: config.destination_xz_m,
                observed_tick: None,
                parts: Vec::new(),
                observation_link: None,
            };
            let (mut start, yaw) = spawn_heading(config);
            if let Some(launch) = &launch {
                start.y = launch.heights[index];
            }
            let spawn = if let Some(ground) = rover.ground.take() {
                vehicle.parts.clone_from(&ground.description().parts);
                vehicle.observation_link = rover
                    .assembly_bindings()
                    .map(|bindings| bindings.observation_link.clone());
                ground.spawn_evidence(start, yaw)
            } else {
                let body = RigidBodyBuilder::dynamic()
                    .translation(chassis_spawn(start, rover.half_extents[1]))
                    .rotation(Vec3::Y * yaw)
                    .build();
                Spawn {
                    root: super::assembly::transform(body.position()),
                    root_part: None,
                    parts: Vec::new(),
                    joints: Vec::new(),
                }
            };
            admitted.push(vehicle);
            spawns.push(spawn);
        }
        Ok((Self::new(&admitted, spawns, ground)?, admitted))
    }

    fn new(
        admitted: &[ObservedVehicle],
        spawns: Vec<Spawn>,
        ground: Option<crate::api::ground::GroundGrid>,
    ) -> Result<Self> {
        ensure!(
            (1..=4).contains(&admitted.len()) && spawns.len() == admitted.len(),
            "invalid admitted vehicle count"
        );
        let mut part_count = 0;
        let vehicles = admitted
            .iter()
            .zip(spawns)
            .map(|(vehicle, spawn)| {
                ensure!(
                    valid_layout(&vehicle.parts),
                    "invalid admitted collision layout"
                );
                let first_part = part_count;
                part_count += vehicle.parts.len();
                let cargo = if vehicle.parts.is_empty() {
                    ensure!(
                        vehicle.observation_link.is_none(),
                        "unexpected delivery link"
                    );
                    None
                } else {
                    Some(
                        first_part
                            + vehicle
                                .parts
                                .iter()
                                .position(|part| {
                                    Some(&part.link) == vehicle.observation_link.as_ref()
                                })
                                .context("the admitted layout omitted its delivery link")?,
                    )
                };
                let colliders = vehicle
                    .parts
                    .iter()
                    .map(|part| {
                        let shape = match part.geometry {
                            PartGeometry::Cuboid {
                                half_extents_m: [x, y, z],
                            } => SharedShape::cuboid(x, y, z),
                            PartGeometry::Cylinder {
                                radius_m,
                                half_length_m,
                            } => SharedShape::cylinder(half_length_m, radius_m),
                        };
                        (shape, pose(part.collider_pose))
                    })
                    .collect();
                Ok(Vehicle {
                    entity: vehicle.entity.clone(),
                    half_extents: vehicle.half_extents_m,
                    first_part,
                    colliders,
                    cargo,
                    spawn,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            vehicles,
            part_count,
            previous: None,
            ground,
        })
    }

    pub fn accept(&mut self, sample: Sample, requested_tick: u32) -> Result<Evidence> {
        ensure!(
            sample.tick == requested_tick
                && self
                    .previous
                    .as_ref()
                    .map_or(Some(0), |previous| previous.tick.checked_add(1))
                    == Some(sample.tick),
            "the browser measurement does not match the next requested physics tick"
        );
        ensure!(
            sample.roots.len() == self.vehicles.len()
                && sample.links.len() == self.part_count
                && sample.links.iter().all(|part| part.valid())
                && sample
                    .roots
                    .iter()
                    .zip(&self.vehicles)
                    .all(|(root, vehicle)| root.entity == vehicle.entity && root.pose.valid()),
            "the browser measurement differs from the admitted vehicle layout"
        );
        let mut live = Vec::with_capacity(self.vehicles.len());
        let mut measured_poses = Vec::with_capacity(self.vehicles.len());
        let mut grounded = Vec::with_capacity(self.vehicles.len());
        for (index, (vehicle, root)) in self.vehicles.iter().zip(&sample.roots).enumerate() {
            let root_pose = root.pose;
            let previous = self.previous.as_ref();
            let part_range = vehicle.first_part..vehicle.first_part + vehicle.colliders.len();
            let parts = &sample.links[part_range.clone()];
            verify_vehicle(
                vehicle,
                root_pose,
                parts,
                previous.map(|last| (last.roots[index].pose, &last.links[part_range])),
            )?;
            let chassis = measured(
                &vehicle.entity,
                root_pose,
                previous.map(|last| last.roots[index].pose),
            )?;
            if let Some(part) = vehicle.cargo {
                let colliders = vehicle
                    .colliders
                    .iter()
                    .zip(parts)
                    .map(|((shape, local), link)| (shape.as_ref(), pose(*link) * *local));
                let supported = if let Some(ground) = &self.ground {
                    super::terrain::supports(ground, colliders)?
                } else {
                    let bottom = colliders
                        .map(|(shape, pose)| shape.compute_aabb(&pose).mins.y)
                        .fold(f32::INFINITY, f32::min);
                    verify_floor(root_pose, bottom)?;
                    assembly_touches_floor(bottom)
                };
                grounded.push(assembly_grounded(pose(root_pose), supported));
                measured_poses.push(measured(
                    &vehicle.entity,
                    sample.links[part],
                    previous.map(|last| last.links[part]),
                )?);
            } else {
                if let Some(ground) = &self.ground {
                    let shape = super::terrain::chassis(vehicle.half_extents);
                    let chassis = pose(root_pose);
                    grounded.push(
                        super::terrain::supports(ground, [(shape.as_ref(), chassis)])?
                            && (chassis.rotation * Vec3::Y).y >= 0.95,
                    );
                } else {
                    let half_height = vehicle.half_extents[1];
                    verify_floor(root_pose, root_pose.translation_m[1] - half_height)?;
                    grounded.push(chassis_grounded(pose(root_pose), half_height));
                }
                measured_poses.push(chassis.clone());
            }
            live.push(chassis);
        }
        let frame = ObservationFrame {
            tick: sample.tick,
            poses: live,
            part_poses: sample.links.clone(),
        };
        self.previous = Some(sample);
        Ok(Evidence {
            frame,
            measured: measured_poses,
            grounded,
        })
    }
}

fn verify_vehicle(
    vehicle: &Vehicle,
    root: PartTransform,
    parts: &[PartTransform],
    previous: Option<(PartTransform, &[PartTransform])>,
) -> Result<()> {
    let same_pose = |left: PartTransform, right: PartTransform| {
        let (left, right) = (pose(left), pose(right));
        (left.translation - right.translation).length() <= SPAWN_TOLERANCE_M
            && left
                .rotation
                .normalize()
                .dot(right.rotation.normalize())
                .abs()
                >= 0.99999
    };
    if let Some((previous_root, previous_parts)) = previous {
        let near = |left: PartTransform, right: PartTransform| {
            (Vec3::from_array(left.translation_m) - Vec3::from_array(right.translation_m)).length()
                <= MAX_STEP_DISTANCE_M
        };
        ensure!(
            near(root, previous_root)
                && parts.iter().zip(previous_parts).all(|(&a, &b)| near(a, b)),
            "the browser reported an implausible one-tick displacement"
        );
    } else {
        ensure!(
            same_pose(root, vehicle.spawn.root)
                && parts
                    .iter()
                    .zip(&vehicle.spawn.parts)
                    .all(|(&a, &b)| same_pose(a, b)),
            "the browser's initial measurement differs from the admitted spawn"
        );
    }
    if let Some(index) = vehicle.spawn.root_part {
        ensure!(
            same_pose(root, parts[index]),
            "the chassis differs from the admitted root link"
        );
    }
    for joint in &vehicle.spawn.joints {
        let from = pose(parts[joint.parent]) * joint.from;
        let to = pose(parts[joint.child]) * joint.to;
        ensure!(
            (from - to).length() <= ANCHOR_TOLERANCE_M,
            "the browser reported disconnected assembly links"
        );
    }
    Ok(())
}

fn verify_floor(root: PartTransform, bottom: f32) -> Result<()> {
    let [x, _, z] = root.translation_m;
    ensure!(
        bottom.is_finite()
            && (x.abs() > 105.0 || z.abs() > 105.0 || bottom >= -MAX_FLOOR_PENETRATION_M),
        "the browser reported a rover below the scene floor"
    );
    Ok(())
}

fn pose(sample: PartTransform) -> Pose {
    Pose::from_parts(
        Vec3::from_array(sample.translation_m),
        nexus3d::rbd::math::Rotation::from_array(sample.rotation_xyzw),
    )
}

fn measured(
    entity: &str,
    sample: PartTransform,
    previous: Option<PartTransform>,
) -> Result<PoseObservation> {
    let velocity = previous.map_or(Vec3::ZERO, |last| {
        (Vec3::from_array(sample.translation_m) - Vec3::from_array(last.translation_m)) / DT_S
    });
    ensure!(
        velocity.length_squared().is_finite(),
        "the browser measurement has invalid displacement"
    );
    Ok(PoseObservation {
        entity: entity.to_owned(),
        translation_m: sample.translation_m,
        rotation_xyzw: sample.rotation_xyzw,
        velocity_mps: velocity.to_array(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn transform(x: f32, y: f32, z: f32) -> PartTransform {
        PartTransform {
            translation_m: [x, y, z],
            rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
        }
    }

    fn sample(tick: u32, x: f32) -> Sample {
        Sample {
            tick,
            roots: vec![Root {
                entity: "rover".into(),
                pose: transform(x, 0.2, 0.0),
            }],
            links: Vec::new(),
        }
    }

    #[test]
    fn accepts_only_exact_ordered_poses_and_derives_velocity_and_ground_support() {
        let admitted = ObservedVehicle {
            entity: "rover".into(),
            half_extents_m: [0.2; 3],
            start_xz_m: [0.; 2],
            destination_xz_m: [1., 0.],
            observed_tick: None,
            parts: Vec::new(),
            observation_link: None,
        };
        let spawn = Spawn {
            root: transform(0.0, 0.2, 0.0),
            root_part: None,
            parts: Vec::new(),
            joints: Vec::new(),
        };
        let mut verifier = Verifier::new(&[admitted], vec![spawn], None).unwrap();
        assert!(verifier.accept(sample(1, 0.0), 1).is_err());
        assert!(verifier.accept(sample(0, 0.2), 0).is_err());
        let initial = verifier.accept(sample(0, 0.0), 0).unwrap();
        assert_eq!(initial.grounded, [true]);
        assert_eq!(initial.measured[0].velocity_mps, [0.; 3]);
        assert!(verifier.accept(sample(0, 0.0), 0).is_err());
        let mut wrong = sample(1, 0.0);
        wrong.roots[0].entity = "another-rover".into();
        assert!(verifier.accept(wrong, 1).is_err());
        let mut wrong = sample(1, 0.0);
        wrong.roots[0].pose.rotation_xyzw = [0.; 4];
        assert!(verifier.accept(wrong, 1).is_err());
        let mut wrong = sample(1, 0.0);
        wrong.links.push(transform(0., 0., 0.));
        assert!(verifier.accept(wrong, 1).is_err());
        assert!(verifier.accept(sample(1, 4.0), 1).is_err());
        let mut underground = sample(1, 0.0);
        underground.roots[0].pose.translation_m[1] = -0.2;
        assert!(verifier.accept(underground, 1).is_err());

        let mut next = sample(1, 0.125);
        next.roots[0].pose.translation_m[1] = 0.3;
        let moved = verifier.accept(next, 1).unwrap();
        assert_eq!(moved.grounded, [false]);
        assert!((moved.measured[0].velocity_mps[0] - 7.5).abs() < 0.0001);
        assert_eq!(moved.frame.tick, 1);
    }

    #[test]
    fn graded_initial_chassis_rejects_the_unadjusted_level_spawn() {
        let ground = crate::api::ground::test_grid();
        let half_extents = [0.2; 3];
        let start = Vec3::ZERO;
        let height =
            super::super::terrain::chassis_height(&ground, half_extents, start, 0.0).unwrap();
        assert!(height < 0.0);
        let expected = chassis_spawn(start + Vec3::Y * height, half_extents[1]);
        let admitted = ObservedVehicle {
            entity: "rover".into(),
            half_extents_m: half_extents,
            start_xz_m: [0.0; 2],
            destination_xz_m: [0.0, -1.0],
            observed_tick: None,
            parts: Vec::new(),
            observation_link: None,
        };
        let spawn = Spawn {
            root: transform(expected.x, expected.y, expected.z),
            root_part: None,
            parts: Vec::new(),
            joints: Vec::new(),
        };
        let mut verifier = Verifier::new(&[admitted], vec![spawn], Some(ground)).unwrap();
        let mut old = sample(0, 0.0);
        old.roots[0].pose.translation_m[1] = chassis_spawn(start, half_extents[1]).y;
        assert!(verifier.accept(old, 0).is_err());
        let mut moved = sample(0, 0.0);
        moved.roots[0].pose.translation_m[1] = expected.y;
        let measured = verifier.accept(moved, 0).unwrap();
        assert_eq!(measured.frame.poses[0].translation_m, expected.to_array());
        assert_eq!(measured.grounded, [false]);
    }

    #[test]
    fn unrelated_chassis_and_detached_cargo_cannot_replace_a_valid_assembly_tick() {
        use crate::api::assembly::PartLayout;
        let parts = ["cargo", "root"]
            .into_iter()
            .map(|link| PartLayout {
                link: link.into(),
                geometry: PartGeometry::Cuboid {
                    half_extents_m: [0.2; 3],
                },
                collider_pose: transform(0., 0., 0.),
                visual: None,
            })
            .collect();
        let admitted = ObservedVehicle {
            entity: "rover".into(),
            half_extents_m: [0.2; 3],
            start_xz_m: [0.; 2],
            destination_xz_m: [1., 0.],
            observed_tick: None,
            parts,
            observation_link: Some("cargo".into()),
        };
        let spawn = Spawn {
            root: transform(0., 0.2, 0.),
            root_part: Some(1),
            parts: vec![transform(0., 0.2, 1.), transform(0., 0.2, 0.)],
            joints: vec![JointAnchor {
                parent: 1,
                child: 0,
                from: Vec3::Z,
                to: Vec3::ZERO,
            }],
        };
        let mut verifier = Verifier::new(&[admitted], vec![spawn], None).unwrap();
        let assembled = |tick, x| {
            let mut sample = sample(tick, x);
            sample.links = vec![transform(x, 0.2, 1.), transform(x, 0.2, 0.)];
            sample
        };
        verifier.accept(assembled(0, 0.), 0).unwrap();
        let mut fake_chassis = assembled(1, 0.1);
        fake_chassis.roots[0].pose.translation_m[0] += 0.1;
        assert!(verifier.accept(fake_chassis, 1).is_err());
        let mut detached = assembled(1, 0.1);
        detached.links[0].translation_m[2] += 0.15;
        assert!(verifier.accept(detached, 1).is_err());
        let accepted = verifier.accept(assembled(1, 0.1), 1).unwrap();
        assert_eq!(accepted.measured[0].translation_m, [0.1, 0.2, 1.]);
        assert!((accepted.measured[0].velocity_mps[0] - 6.0).abs() < 0.0001);
    }

    #[test]
    fn browser_cannot_supply_receipts_grounding_or_velocities() {
        let sample = serde_json::to_value(sample(0, 0.0)).unwrap();
        for field in ["observations", "grounded", "velocityMps"] {
            let mut changed = sample.clone();
            changed[field] = json!([]);
            assert!(serde_json::from_value::<Sample>(changed).is_err());
        }
    }
}
