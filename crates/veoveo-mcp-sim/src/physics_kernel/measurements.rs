//! Caller-supplied browser samples and server-derived physical evidence.
use super::{DT_S, assembly_grounded, assembly_touches_floor, chassis_grounded};
use crate::api::{
    assembly::{PartGeometry, PartTransform, valid_layout},
    live::{ObservationFrame, ObservedVehicle, PoseObservation},
};
use anyhow::{Context, Result, ensure};
use nexus3d::{
    rapier::prelude::SharedShape,
    rbd::math::{Pose, Vec3},
};
use serde::{Deserialize, Serialize};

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
    pub cargo: Vec<PoseObservation>,
    pub grounded: Vec<bool>,
}

struct Vehicle {
    entity: String,
    half_height: f32,
    first_part: usize,
    colliders: Vec<(SharedShape, Pose)>,
    cargo: Option<usize>,
}

/// An exact admitted physical layout and the last accepted sample of its Task.
pub struct Verifier {
    vehicles: Vec<Vehicle>,
    part_count: usize,
    previous: Option<Sample>,
}

impl Verifier {
    pub fn new(admitted: &[ObservedVehicle]) -> Result<Self> {
        ensure!(
            (1..=4).contains(&admitted.len()),
            "invalid admitted vehicle count"
        );
        let mut part_count = 0;
        let vehicles = admitted
            .iter()
            .map(|vehicle| {
                ensure!(
                    valid_layout(&vehicle.parts),
                    "invalid admitted collision layout"
                );
                let first_part = part_count;
                part_count += vehicle.parts.len();
                let cargo = if vehicle.parts.is_empty() {
                    ensure!(vehicle.delivery_link.is_none(), "unexpected delivery link");
                    None
                } else {
                    Some(
                        first_part
                            + vehicle
                                .parts
                                .iter()
                                .position(|part| Some(&part.link) == vehicle.delivery_link.as_ref())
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
                    half_height: vehicle.half_extents_m[1],
                    first_part,
                    colliders,
                    cargo,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            vehicles,
            part_count,
            previous: None,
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
        let mut cargo = Vec::with_capacity(self.vehicles.len());
        let mut grounded = Vec::with_capacity(self.vehicles.len());
        for (index, (vehicle, root)) in self.vehicles.iter().zip(&sample.roots).enumerate() {
            let root_pose = root.pose;
            let previous = self.previous.as_ref();
            let chassis = measured(
                &vehicle.entity,
                root_pose,
                previous.map(|last| last.roots[index].pose),
            )?;
            if let Some(part) = vehicle.cargo {
                let bottom = vehicle
                    .colliders
                    .iter()
                    .enumerate()
                    .map(|(index, (shape, collider))| {
                        let link = pose(sample.links[vehicle.first_part + index]);
                        shape.compute_aabb(&(link * *collider)).mins.y
                    })
                    .fold(f32::INFINITY, f32::min);
                grounded.push(assembly_grounded(
                    pose(root_pose),
                    assembly_touches_floor(bottom),
                ));
                cargo.push(measured(
                    &vehicle.entity,
                    sample.links[part],
                    previous.map(|last| last.links[part]),
                )?);
            } else {
                grounded.push(chassis_grounded(pose(root_pose), vehicle.half_height));
                cargo.push(chassis.clone());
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
            cargo,
            grounded,
        })
    }
}

fn pose(sample: PartTransform) -> Pose {
    Pose {
        translation: sample.translation_m.into(),
        rotation: nexus3d::rbd::math::Rotation::from_array(sample.rotation_xyzw),
    }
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
        let mut verifier = Verifier::new(&[ObservedVehicle {
            entity: "rover".into(),
            half_extents_m: [0.2; 3],
            start_xz_m: [0.; 2],
            destination_xz_m: [1., 0.],
            delivered_tick: None,
            parts: Vec::new(),
            delivery_link: None,
        }])
        .unwrap();
        assert!(verifier.accept(sample(1, 0.0), 1).is_err());
        let initial = verifier.accept(sample(0, 0.0), 0).unwrap();
        assert_eq!(initial.grounded, [true]);
        assert_eq!(initial.cargo[0].velocity_mps, [0.; 3]);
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

        let mut next = sample(1, 0.125);
        next.roots[0].pose.translation_m[1] = 0.3;
        let moved = verifier.accept(next, 1).unwrap();
        assert_eq!(moved.grounded, [false]);
        assert!((moved.cargo[0].velocity_mps[0] - 7.5).abs() < 0.0001);
        assert_eq!(moved.frame.tick, 1);
    }

    #[test]
    fn browser_cannot_supply_receipts_grounding_or_velocities() {
        let sample = serde_json::to_value(sample(0, 0.0)).unwrap();
        for field in ["deliveries", "grounded", "velocityMps"] {
            let mut changed = sample.clone();
            changed[field] = json!([]);
            assert!(serde_json::from_value::<Sample>(changed).is_err());
        }
    }
}
