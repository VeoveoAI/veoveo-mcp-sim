//! Ground placement and measurement shared by the solver and the browser verifier.
use crate::api::ground::GroundGrid;
use anyhow::{Context, Result, ensure};
use nexus3d::rapier::{
    parry::{
        bounding_volume::Aabb,
        query,
        shape::{Shape, TriMeshFlags},
    },
    prelude::{ColliderBuilder, Pose, Rotation, SharedShape, Triangle, Vector},
};

const SUPPORT_ABOVE_M: f32 = 0.08;
const SUPPORT_BELOW_M: f32 = -0.04;
const MAX_PENETRATION_M: f32 = 0.25;
// A guard rail for initial terrain work, independent of the device limit.
const MAX_TRIANGLE_CANDIDATES: u32 = 8192;

pub(super) fn collider(ground: &GroundGrid) -> Result<ColliderBuilder> {
    let mesh = ground.mesh();
    let points = mesh.vertices.into_iter().map(Vector::from_array).collect();
    ColliderBuilder::trimesh_with_flags(points, mesh.faces, TriMeshFlags::ORIENTED)
        .context("Nexus refused the admitted ground mesh")
}

fn footprint(aabb: Aabb) -> ([f32; 2], [f32; 2]) {
    ([aabb.mins.x, aabb.mins.z], [aabb.maxs.x, aabb.maxs.z])
}

/// Returns the height of the surface that would place this rigid set at
/// first contact when applied by the existing level-ground spawn code.
pub(super) fn launch_height<'a>(
    ground: &GroundGrid,
    colliders: impl IntoIterator<Item = (&'a dyn Shape, Pose)>,
) -> Result<f32> {
    let mut common_level = None;
    let mut level = true;
    let mut bottom = f32::INFINITY;
    let mut candidates = Vec::new();
    for (shape, pose) in colliders {
        let aabb = shape.compute_aabb(&pose);
        let (min, max) = footprint(aabb);
        let faces = ground
            .triangles_under(min, max)
            .context("a launch collider is outside the ground")?
            .collect::<Vec<_>>();
        ensure!(aabb.mins.y.is_finite(), "invalid launch collider footprint");
        ensure!(!faces.is_empty(), "no launch collider footprint");
        bottom = bottom.min(aabb.mins.y);
        for height in faces.iter().flatten().map(|vertex| vertex[1]) {
            level &= *common_level.get_or_insert(height) == height;
        }
        candidates.push((shape, pose, aabb.mins.y, faces));
    }
    if level {
        // Preserve bit-for-bit placement on the existing level launch path.
        return common_level.context("no launch collider footprint");
    }

    let mut first_contact = f32::NEG_INFINITY;
    for (shape, pose, lowest, faces) in candidates {
        let mut contact_for_shape = None::<f32>;
        // The query only needs the local footprint; avoid cancellation near
        // the outer arena coordinates before solving for a small clearance.
        let origin = Vector::new(pose.translation.x, 0.0, pose.translation.z);
        for face in faces {
            let [a, b, c] = face.map(|v| Vector::from_array(v) - origin);
            let top = a.y.max(b.y).max(c.y);
            let low = a.y.min(b.y).min(c.y);
            let lift = (top - lowest).max(0.0) + SUPPORT_ABOVE_M;
            let raised =
                Pose::from_parts(pose.translation - origin + Vector::Y * lift, pose.rotation);
            let travel = lowest + lift - low + SUPPORT_ABOVE_M;
            let triangle = Triangle::new(a, b, c);
            if let Some(hit) = cast_down(shape, &raised, &triangle, travel)? {
                ensure!(
                    hit.status == query::ShapeCastStatus::Converged
                        && hit.time_of_impact.is_finite()
                        && hit.time_of_impact > 0.0
                        && hit.time_of_impact <= travel,
                    "launch terrain contact did not converge"
                );
                let height = lift - hit.time_of_impact;
                contact_for_shape =
                    Some(contact_for_shape.map_or(height, |first| first.max(height)));
            }
        }
        let contact = contact_for_shape.context("no terrain under a launch collider")?;
        first_contact = first_contact.max(contact);
    }
    // The level-ground path already compensates for the assembly's lowest
    // collider. Undo that part here so the result plus clearance is the
    // smallest *common* translation above every shape's first contact.
    Ok(first_contact + bottom)
}

fn cast_down(
    shape: &dyn Shape,
    raised: &Pose,
    triangle: &Triangle,
    travel: f32,
) -> Result<Option<query::ShapeCastHit>> {
    query::cast_shapes(
        &Pose::IDENTITY,
        Vector::ZERO,
        triangle,
        raised,
        -Vector::Y,
        shape,
        query::ShapeCastOptions::with_max_time_of_impact(travel),
    )
    .map_err(|_| anyhow::anyhow!("ground support query rejected an admitted primitive"))
}

pub(super) fn chassis(half: [f32; 3]) -> SharedShape {
    SharedShape::cuboid(half[0], half[1], half[2])
}

pub(super) fn chassis_height(
    ground: &GroundGrid,
    half: [f32; 3],
    start: Vector,
    yaw: f32,
) -> Result<f32> {
    let pose = Pose::from_parts(start, Rotation::from_scaled_axis(Vector::Y * yaw));
    launch_height(ground, [(chassis(half).as_ref(), pose)])
}

pub(super) fn additional_pairs<'a>(
    ground: &GroundGrid,
    shapes: impl IntoIterator<Item = &'a dyn Shape>,
) -> Result<u32> {
    let total_faces = 2 * (u32::from(ground.columns) + 1) * (u32::from(ground.rows) + 1);
    let pairs = shapes.into_iter().try_fold(0_u32, |total, shape| {
        // The radius of its local AABB bounds the footprint in any rotation.
        let width = shape.compute_local_aabb().half_extents().length() * 2.0;
        // Reserve neighbouring cells for the narrow-phase prediction distance.
        let cells = ((width + 2.0 * SUPPORT_ABOVE_M) / ground.spacing_m).ceil() as u32 + 2;
        let faces = total_faces.min(2 * cells * cells);
        total
            .checked_add(faces)
            .context("ground contact budget overflow")
    })?;
    ensure!(
        pairs <= MAX_TRIANGLE_CANDIDATES,
        "ground contact budget is too large"
    );
    Ok(pairs)
}

pub(super) fn supports<'a>(
    ground: &GroundGrid,
    colliders: impl IntoIterator<Item = (&'a dyn Shape, Pose)>,
) -> Result<bool> {
    let mut clearance = f32::INFINITY;
    for (shape, pose) in colliders {
        let aabb = shape.compute_aabb(&pose);
        let (min, max) = footprint(aabb);
        let triangles = ground
            .triangles_under(min, max)
            .context("a collider left the admitted ground")?;
        ensure!(
            aabb.mins.y.is_finite() && aabb.mins.y >= -2.0 - MAX_PENETRATION_M,
            "a collider penetrated the admitted ground"
        );
        for vertices in triangles {
            let [a, b, c] = vertices.map(Vector::from_array);
            let top = a.y.max(b.y).max(c.y);
            if aabb.mins.y - top > SUPPORT_ABOVE_M {
                continue;
            }
            // Start above the face and cast the full convex collider downward.
            // The high side of a slope can support a collider even when its
            // single lowest point is over a much lower part of the face.
            let lift = (top - aabb.mins.y).max(0.0) + SUPPORT_ABOVE_M;
            let raised = Pose::from_parts(pose.translation + Vector::Y * lift, pose.rotation);
            let triangle = Triangle::new(a, b, c);
            let contact = cast_down(shape, &raised, &triangle, lift + SUPPORT_ABOVE_M)?;
            if let Some(contact) = contact {
                let gap = contact.time_of_impact - lift;
                ensure!(
                    gap.is_finite() && gap >= -MAX_PENETRATION_M,
                    "a collider penetrated the admitted ground"
                );
                if contact.status == query::ShapeCastStatus::Converged {
                    clearance = clearance.min(gap);
                }
            }
        }
    }
    Ok((SUPPORT_BELOW_M..=SUPPORT_ABOVE_M).contains(&clearance))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_a_convex_collider_against_the_level_apron_and_ground() {
        let ground = crate::api::ground::test_grid();
        let shape = chassis([0.1; 3]);
        let at = |x, y| Pose::from_translation(Vector::new(x, y, 0.0));
        assert!(supports(&ground, [(shape.as_ref(), at(20.0, 0.12))]).unwrap());
        assert!(!supports(&ground, [(shape.as_ref(), at(20.0, 0.4))]).unwrap());
        assert!(supports(&ground, [(shape.as_ref(), at(20.0, -0.3))]).is_err());
        assert!(supports(&ground, [(shape.as_ref(), at(105.0, 0.12))]).is_err());
        assert_eq!(
            launch_height(&ground, [(shape.as_ref(), at(20.0, 0.0))]).unwrap(),
            0.0
        );
        assert!(launch_height(&ground, [(shape.as_ref(), at(0.0, 0.0))]).unwrap() < 0.0);
    }

    fn slope() -> GroundGrid {
        let interior = [0.0, 0.0, 0.15, 0.3, 0.3, 0.15, 0.0];
        let ground = GroundGrid {
            origin_xz_m: [0.0, 0.0],
            spacing_m: 1.0,
            columns: 7,
            rows: 7,
            heights_m: [
                [0.0; 7],
                [0.0; 7],
                interior.map(|height| height * 0.5),
                interior,
                interior,
                interior.map(|height| height * 0.5),
                [0.0; 7],
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        assert!(ground.valid());
        ground
    }

    #[test]
    fn slope_support_uses_the_high_side_and_refuses_deep_penetration() {
        let ground = slope();
        let shape = chassis([0.7, 0.2, 0.1]);
        let at = |y| Pose::from_translation(Vector::new(2.2, y, 3.5));
        // Ground under the centre is 0.18 m. The right edge is at 0.285 m.
        assert!(supports(&ground, [(shape.as_ref(), at(0.495))]).unwrap());
        assert!(supports(&ground, [(shape.as_ref(), at(0.22))]).is_err());

        let half = [0.15, 0.2, 0.15];
        let start = Vector::new(3.5, 0.0, 3.5);
        let level = chassis_height(&ground, half, start, 0.4).unwrap();
        assert_eq!(level, 0.3);
        let spawn = super::super::chassis_spawn(start + Vector::Y * level, half[1]);
        assert!((spawn.y - (0.3 + 0.2 + 0.14)).abs() < 1e-6);
    }

    #[test]
    fn graded_chassis_uses_its_rotated_footprint_across_a_cell_boundary() {
        let ground = slope();
        let start = Vector::new(2.0, 0.0, 3.5);
        let half = [0.3, 0.2, 0.1];
        let yaw = 0.4_f32;
        let extent = yaw.cos() * half[0] + yaw.sin() * half[2];
        let expected = ground.height_at([start.x + extent, start.z]).unwrap();
        let height = chassis_height(&ground, half, start, yaw).unwrap();
        let actual = super::super::chassis_spawn(start + Vector::Y * height, half[1]);
        assert!((height - expected).abs() < 2e-4);
        assert!((actual.y - half[1] - expected - 0.14).abs() < 2e-4);
        assert!(height > ground.height_at([start.x, start.z]).unwrap());
    }

    #[test]
    fn rounded_wheel_uses_first_convex_contact_not_aabb_or_triangle_top() {
        let ground = slope();
        let radius = 0.17_f32;
        let shape = SharedShape::cylinder(0.06, radius);
        let pose = Pose::from_parts(
            Vector::new(2.3, 0.0, 3.5),
            Rotation::from_rotation_x(std::f32::consts::FRAC_PI_2),
        );
        let center_height = ground
            .height_at([pose.translation.x, pose.translation.z])
            .unwrap();
        let expected = center_height + radius * (1.0_f32.hypot(0.15) - 1.0);
        let height = launch_height(&ground, [(shape.as_ref(), pose)]).unwrap();
        assert!((height - expected).abs() < 5e-4);
        let aabb_edge = ground
            .height_at([pose.translation.x + radius, pose.translation.z])
            .unwrap();
        assert!(height < aabb_edge);

        let outside = Pose::from_translation(Vector::new(105.0, 0.0, 3.5));
        assert!(launch_height(&ground, [(shape.as_ref(), outside)]).is_err());
    }

    #[test]
    fn rejects_an_excessive_combined_terrain_contact_budget() {
        let grid = GroundGrid {
            origin_xz_m: [-8.0, -8.0],
            spacing_m: 0.5,
            columns: 32,
            rows: 32,
            heights_m: vec![0.0; 32 * 32],
        };
        assert!(grid.valid());
        let shape = chassis([2.0; 3]);
        let combined = std::iter::repeat_n(shape.as_ref(), 48);
        assert!(additional_pairs(&grid, combined).is_err());
    }

    #[test]
    fn common_assembly_translation_preserves_relative_height() {
        let ground = slope();
        let shape = chassis([0.1, 0.2, 0.1]);
        let a = Pose::from_translation(Vector::new(1.5, 0.0, 3.5));
        let b = |y| Pose::from_translation(Vector::new(3.5, y, 3.5));
        let height =
            launch_height(&ground, [(shape.as_ref(), a), (shape.as_ref(), b(0.3))]).unwrap();
        assert!((height - 0.09).abs() < 2e-4);
        let translation = height + (0.025 + 0.2);
        assert!((translation - 0.2 - 0.09 - 0.025).abs() < 2e-4);
        assert!(0.3 + translation - 0.2 > 0.3 + 0.025);
        let height =
            launch_height(&ground, [(shape.as_ref(), a), (shape.as_ref(), b(0.0))]).unwrap();
        assert!((height - 0.3).abs() < 2e-4);
    }
}
