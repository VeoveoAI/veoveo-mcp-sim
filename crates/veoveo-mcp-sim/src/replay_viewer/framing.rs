//! Stable course bounds and the perspective fit above the replay HUD.
use super::Layout;
use crate::api::{assembly::PartGeometry, live::ObservationFrame};
use bevy::{camera::primitives::Aabb, prelude::*};

#[derive(Resource)]
pub(super) struct CourseBounds {
    rotation: Quat,
    minimum: Vec3,
    maximum: Vec3,
}

pub(super) struct CameraFit {
    pub translation: Vec3,
    pub far: f32,
}

impl CourseBounds {
    pub fn new(rotation: Quat) -> Self {
        Self {
            rotation,
            minimum: Vec3::splat(f32::INFINITY),
            maximum: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    pub fn rotation(&self) -> Quat {
        self.rotation
    }

    pub fn centre(&self) -> Vec3 {
        self.rotation * ((self.minimum + self.maximum) * 0.5)
    }

    pub fn include_routes(&mut self, layouts: &[Layout<'_>]) {
        for vehicle in layouts {
            let [x, z] = vehicle.start_xz_m;
            self.include_point(Vec3::new(x, 0.025, z));
            if let Some(destination) = vehicle.destination_xz_m {
                self.include_destination(destination);
            }
        }
    }

    pub fn include_destination(&mut self, [x, z]: [f32; 2]) {
        self.include_point(Vec3::new(x, 0.025, z));
        self.include_point(Vec3::new(x, 0.48, z));
    }

    pub fn include_frame(&mut self, layouts: &[Layout<'_>], frame: &ObservationFrame) {
        for (vehicle, pose) in layouts.iter().zip(&frame.poses) {
            if vehicle.parts.is_empty() {
                // The small heading marker rises 0.3 half-heights above the chassis.
                let half = Vec3::from_array(vehicle.half_extents_m) * Vec3::new(1.0, 1.3, 1.0);
                self.include_box(
                    Vec3::from_array(pose.translation_m),
                    Quat::from_array(pose.rotation_xyzw),
                    half,
                );
            }
        }
        let parts = layouts.iter().flat_map(|vehicle| vehicle.parts);
        for (part, pose) in parts.zip(&frame.part_poses) {
            let link_rotation = Quat::from_array(pose.rotation_xyzw);
            let centre = Vec3::from_array(pose.translation_m)
                + link_rotation * Vec3::from_array(part.collider_pose.translation_m);
            let rotation = link_rotation * Quat::from_array(part.collider_pose.rotation_xyzw);
            // The cylinder's enclosing box is conservative for any viewing angle.
            let half = match part.geometry {
                PartGeometry::Cuboid { half_extents_m } => Vec3::from_array(half_extents_m),
                PartGeometry::Cylinder {
                    radius_m,
                    half_length_m,
                } => Vec3::new(radius_m, half_length_m, radius_m),
            };
            self.include_box(centre, rotation, half);
        }
    }

    pub fn include_vehicle(
        &mut self,
        layouts: &[Layout<'_>],
        frame: &ObservationFrame,
        entity: &str,
        mut visuals: impl FnMut(usize) -> Option<Aabb>,
    ) -> Option<()> {
        let index = layouts
            .iter()
            .position(|vehicle| vehicle.entity == entity)?;
        let vehicle = &layouts[index];
        let pose = frame
            .poses
            .get(index)
            .filter(|pose| pose.entity == entity)?;
        if vehicle.parts.is_empty() {
            self.include_box(
                Vec3::from_array(pose.translation_m),
                Quat::from_array(pose.rotation_xyzw),
                Vec3::from_array(vehicle.half_extents_m) * Vec3::new(1.0, 1.3, 1.0),
            );
            return Some(());
        }

        let start = layouts[..index]
            .iter()
            .map(|layout| layout.parts.len())
            .sum::<usize>();
        let poses = frame.part_poses.get(start..start + vehicle.parts.len())?;
        for (index, (part, pose)) in vehicle.parts.iter().zip(poses).enumerate() {
            let link_rotation = Quat::from_array(pose.rotation_xyzw);
            let centre = Vec3::from_array(pose.translation_m)
                + link_rotation * Vec3::from_array(part.collider_pose.translation_m);
            let rotation = link_rotation * Quat::from_array(part.collider_pose.rotation_xyzw);
            let visual = visuals(start + index);
            match part.geometry {
                PartGeometry::Cuboid { half_extents_m } => {
                    self.include_box(centre, rotation, Vec3::from_array(half_extents_m));
                    if let Some(visual) = visual {
                        self.include_box(
                            centre + rotation * Vec3::from(visual.center),
                            rotation,
                            visual.half_extents.into(),
                        );
                    }
                }
                PartGeometry::Cylinder {
                    radius_m,
                    half_length_m,
                } => {
                    // In collider axes, an envelope around the entire loaded
                    // mesh stays stable when the link spins around its axle.
                    let (mut minimum, mut maximum, mut radius) =
                        (-half_length_m, half_length_m, radius_m);
                    if let Some(visual) = visual {
                        let low = visual.min();
                        let high = visual.max();
                        minimum = minimum.min(low.y);
                        maximum = maximum.max(high.y);
                        let lateral = low.abs().max(high.abs());
                        radius = radius.max(lateral.x.hypot(lateral.z));
                    }
                    self.include_cylinder(
                        centre + rotation * Vec3::Y * (0.5 * (minimum + maximum)),
                        rotation * Vec3::Y,
                        radius,
                        0.5 * (maximum - minimum),
                    );
                }
            }
        }
        Some(())
    }

    fn include_point(&mut self, point: Vec3) {
        let view = self.rotation.inverse() * point;
        self.minimum = self.minimum.min(view);
        self.maximum = self.maximum.max(view);
    }

    fn include_box(&mut self, centre: Vec3, rotation: Quat, half: Vec3) {
        let to_view = self.rotation.inverse();
        let centre = to_view * centre;
        let rotation = to_view * rotation;
        let half = (rotation * Vec3::X).abs() * half.x
            + (rotation * Vec3::Y).abs() * half.y
            + (rotation * Vec3::Z).abs() * half.z;
        self.minimum = self.minimum.min(centre - half);
        self.maximum = self.maximum.max(centre + half);
    }

    fn include_cylinder(&mut self, centre: Vec3, axis: Vec3, radius: f32, half_length: f32) {
        let to_view = self.rotation.inverse();
        let centre = to_view * centre;
        let axis = (to_view * axis).abs();
        let radial = axis.map(|component| (1.0 - component * component).max(0.0).sqrt());
        let half = axis * half_length + radial * radius;
        self.minimum = self.minimum.min(centre - half);
        self.maximum = self.maximum.max(centre + half);
    }

    pub fn fit(&self, target: Vec2, hud_top: f32, fov: f32) -> Option<CameraFit> {
        self.fit_perspective(target, hud_top, fov, 2.0)
    }

    pub fn fit_vehicle(
        &self,
        target: Vec2,
        hud_top: f32,
        fov: f32,
        near: f32,
        zoom: f32,
    ) -> Option<CameraFit> {
        let mut fit = self.fit_perspective(target, hud_top, fov, 2.0 * near)?;
        let centre = self.centre();
        let mut view = self.rotation.inverse() * (centre + (fit.translation - centre) * zoom);
        view.z = view.z.max(self.maximum.z + 2.0 * near);
        fit.translation = self.rotation * view;
        Some(fit)
    }

    fn fit_perspective(
        &self,
        target: Vec2,
        hud_top: f32,
        fov: f32,
        min_distance: f32,
    ) -> Option<CameraFit> {
        let content_height = hud_top.min(target.y);
        if target.x < 1.0 || content_height < 1.0 || !self.minimum.is_finite() {
            return None;
        }
        let margin = (0.06 * target.x.min(content_height)).min(32.0);
        let left = 1.0 - 2.0 * margin / target.x;
        let upper = 1.0 - 2.0 * margin / target.y;
        let lower = 1.0 - 2.0 * (content_height - margin) / target.y;
        let vertical_tan = (0.5 * fov).tan();
        let horizontal_tan = vertical_tan * target.x / target.y;
        let span = self.maximum - self.minimum;

        // In view axes the nearest plane limits the horizontal fit. If the
        // HUD crosses the window centre, its lower crop ray limits the farthest plane.
        let far_crop = if lower > 0.0 { span.z } else { 0.0 };
        let horizontal_distance = 0.5 * span.x / (left * horizontal_tan);
        let vertical_distance = (span.y / vertical_tan + lower * far_crop) / (upper - lower);
        let near_distance = horizontal_distance.max(vertical_distance).max(min_distance);
        let lowest_camera_y = self.maximum.y - upper * near_distance * vertical_tan;
        let highest_camera_y = self.minimum.y - lower * (near_distance + far_crop) * vertical_tan;
        let centre = Vec3::new(
            0.5 * (self.minimum.x + self.maximum.x),
            0.5 * (lowest_camera_y + highest_camera_y),
            self.maximum.z + near_distance,
        );
        Some(CameraFit {
            translation: self.rotation * centre,
            far: near_distance + span.z + 32.0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::assembly::{PartLayout, PartTransform};
    use crate::api::live::PoseObservation;

    fn layout<'a>(entity: &'a str, parts: &'a [PartLayout], size: f32) -> Layout<'a> {
        Layout {
            entity,
            half_extents_m: [size; 3],
            start_xz_m: [0.0; 2],
            destination_xz_m: None,
            delivered_tick: None,
            parts,
        }
    }

    fn measured(entity: &str, position: [f32; 3]) -> PoseObservation {
        PoseObservation {
            entity: entity.into(),
            translation_m: position,
            rotation_xyzw: Quat::IDENTITY.to_array(),
            velocity_mps: [0.0; 3],
        }
    }

    #[test]
    fn focused_fit_tracks_a_nonfirst_vehicle_and_frames_its_tall_visual() {
        let body = |size| PartLayout {
            link: "body".into(),
            geometry: PartGeometry::Cuboid {
                half_extents_m: [size; 3],
            },
            collider_pose: PartTransform {
                translation_m: [0.5, 0.0, 0.0],
                rotation_xyzw: Quat::IDENTITY.to_array(),
            },
            visual: None,
        };
        let first_parts = [body(0.25)];
        let selected_parts = [body(1.0)];
        let layouts = [
            layout("small", &first_parts, 0.25),
            layout("tall", &selected_parts, 1.0),
        ];
        let visual_low = Vec3::new(-0.1, 0.0, -0.2);
        let visual_high = Vec3::new(0.1, 2.6, 0.3);
        let pose = |x| PartTransform {
            translation_m: [x, 1.0, -2.0],
            rotation_xyzw: Quat::IDENTITY.to_array(),
        };
        let measure = |x| ObservationFrame {
            tick: 4,
            poses: vec![
                measured("small", [-50.0, 1.0, -2.0]),
                measured("tall", [x, 1.0, -2.0]),
            ],
            part_poses: vec![pose(-50.0), pose(x)],
        };
        let rotation = Transform::from_xyz(0.72, 0.55, 1.0)
            .looking_at(Vec3::ZERO, Vec3::Y)
            .rotation;
        let build = |x| {
            let mut bounds = CourseBounds::new(rotation);
            bounds
                .include_vehicle(&layouts, &measure(x), "tall", |slot| {
                    assert_eq!(slot, 1);
                    Some(Aabb::from_min_max(visual_low, visual_high))
                })
                .unwrap();
            bounds
        };
        let fov = PerspectiveProjection::default().fov;
        for size in [Vec2::new(1440.0, 800.0), Vec2::new(480.0, 850.0)] {
            let a = build(20.0)
                .fit_vehicle(size, size.y, fov, 0.1, 1.0)
                .unwrap();
            let b = build(32.0)
                .fit_vehicle(size, size.y, fov, 0.1, 1.0)
                .unwrap();
            assert!((b.translation - a.translation).abs_diff_eq(Vec3::X * 12.0, 1e-4));
            let mut small = CourseBounds::new(rotation);
            small
                .include_vehicle(&layouts, &measure(32.0), "small", |_| None)
                .unwrap();
            let small_shot = small.fit_vehicle(size, size.y, fov, 0.1, 1.0).unwrap();
            assert!(
                small_shot.translation.distance(small.centre())
                    < a.translation.distance(build(20.0).centre())
            );
            for x in [visual_low.x, visual_high.x] {
                for z in [visual_low.z, visual_high.z] {
                    let point = Vec3::new(20.5 + x, 1.0 + visual_high.y, -2.0 + z);
                    let view = rotation.inverse() * (point - a.translation);
                    let depth = -view.z;
                    let y = (0.5 * fov).tan() * depth;
                    assert!(depth > 0.1 && view.y.abs() < y && view.x.abs() < y * size.x / size.y);
                }
            }
        }
    }

    #[test]
    fn wheel_spin_does_not_change_fitted_distance_or_target() {
        let wheel = [PartLayout {
            link: "tire".into(),
            geometry: PartGeometry::Cylinder {
                radius_m: 0.4,
                half_length_m: 0.16,
            },
            collider_pose: PartTransform {
                translation_m: [0.0, 0.1, 0.0],
                rotation_xyzw: Quat::IDENTITY.to_array(),
            },
            visual: None,
        }];
        let frame = |angle| ObservationFrame {
            tick: 2,
            poses: vec![measured("rover", [3.0, 0.4, 4.0])],
            part_poses: vec![PartTransform {
                translation_m: [3.0, 0.4, 4.0],
                rotation_xyzw: Quat::from_rotation_y(angle).to_array(),
            }],
        };
        let rotation = Transform::from_xyz(0.72, 0.55, 1.0)
            .looking_at(Vec3::ZERO, Vec3::Y)
            .rotation;
        let fit = |angle| {
            let mut bounds = CourseBounds::new(rotation);
            bounds
                .include_vehicle(
                    &[layout("rover", &wheel, 0.4)],
                    &frame(angle),
                    "rover",
                    |_| {
                        Some(Aabb::from_min_max(
                            Vec3::new(-0.42, -0.17, -0.4),
                            Vec3::new(0.45, 0.2, 0.39),
                        ))
                    },
                )
                .unwrap();
            bounds
                .fit_vehicle(
                    Vec2::new(1000.0, 700.0),
                    700.0,
                    PerspectiveProjection::default().fov,
                    0.1,
                    1.0,
                )
                .unwrap()
                .translation
        };
        assert!(fit(0.0).abs_diff_eq(fit(1.15), 1e-5));
    }

    #[test]
    fn course_keeps_early_and_late_colliders_above_the_hud_after_resize() {
        let direction = Vec3::new(0.48, 0.95, 0.85);
        let rotation = Transform::from_translation(direction)
            .looking_at(Vec3::ZERO, Vec3::Y)
            .rotation;
        let parts = [PartLayout {
            link: "cargo".to_owned(),
            geometry: PartGeometry::Cuboid {
                half_extents_m: [0.6, 0.3, 0.5],
            },
            collider_pose: PartTransform {
                translation_m: [-0.9, 0.2, 0.0],
                rotation_xyzw: Quat::from_rotation_y(0.5).to_array(),
            },
            visual: None,
        }];
        let layouts = [Layout {
            entity: "cart",
            half_extents_m: [0.25; 3],
            start_xz_m: [0.0, 3.0],
            destination_xz_m: Some([5.0, 3.0]),
            delivered_tick: Some(551),
            parts: &parts,
        }];
        let mut bounds = CourseBounds::new(rotation);
        bounds.include_routes(&layouts);
        let mut corners = Vec::new();
        for (tick, position, angle) in [(300, [0.1, 0.45, 3.0], 0.1), (551, [5.3, 0.45, 3.6], -0.7)]
        {
            let yaw = Quat::from_rotation_y(angle);
            bounds.include_frame(
                &layouts,
                &ObservationFrame {
                    tick,
                    poses: vec![PoseObservation {
                        entity: "cart".to_owned(),
                        translation_m: position,
                        rotation_xyzw: yaw.to_array(),
                        velocity_mps: [0.0; 3],
                    }],
                    part_poses: vec![PartTransform {
                        translation_m: position,
                        rotation_xyzw: yaw.to_array(),
                    }],
                },
            );
            for x in [-0.6, 0.6] {
                for y in [-0.3, 0.3] {
                    for z in [-0.5, 0.5] {
                        corners.push(
                            Vec3::from_array(position)
                                + yaw
                                    * (Vec3::new(-0.9, 0.2, 0.0)
                                        + Quat::from_rotation_y(0.5) * Vec3::new(x, y, z)),
                        );
                    }
                }
            }
        }
        let fov = PerspectiveProjection::default().fov;
        for (width, height, hud_top) in [
            (1140.0, 760.0, 575.0),
            (540.0, 840.0, 590.0),
            (720.0, 490.0, 215.0),
        ] {
            let fit = bounds.fit(Vec2::new(width, height), hud_top, fov).unwrap();
            let tan = (0.5 * fov).tan();
            for corner in &corners {
                let relative = rotation.inverse() * (*corner - fit.translation);
                let depth = -relative.z;
                let x = 0.5 * width * (1.0 + relative.x / (depth * tan * width / height));
                let y = 0.5 * height * (1.0 - relative.y / (depth * tan));
                assert!((8.0..width - 8.0).contains(&x), "x = {x}");
                assert!((8.0..hud_top - 8.0).contains(&y), "y = {y}");
                assert!((0.1..fit.far).contains(&depth));
            }
        }
    }
}
