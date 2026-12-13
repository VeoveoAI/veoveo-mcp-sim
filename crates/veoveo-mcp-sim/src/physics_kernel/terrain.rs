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

pub(super) fn launch_level<'a>(
    ground: &GroundGrid,
    colliders: impl IntoIterator<Item = (&'a dyn Shape, Pose)>,
) -> Result<f32> {
    let mut level = None;
    for (shape, pose) in colliders {
        let (min, max) = footprint(shape.compute_aabb(&pose));
        for triangle in ground
            .triangles_under(min, max)
            .context("a launch collider is outside the ground")?
        {
            for vertex in triangle {
                ensure!(
                    *level.get_or_insert(vertex[1]) == vertex[1],
                    "launch collider footprints require a common level area"
                );
            }
        }
    }
    level.context("no launch collider footprint")
}

pub(super) fn chassis(half: [f32; 3]) -> SharedShape {
    SharedShape::cuboid(half[0], half[1], half[2])
}

pub(super) fn chassis_level(
    ground: &GroundGrid,
    half: [f32; 3],
    start: Vector,
    yaw: f32,
) -> Result<f32> {
    let pose = Pose::from_parts(start, Rotation::from_rotation_y(yaw));
    launch_level(ground, [(chassis(half).as_ref(), pose)])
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
            let contact = query::cast_shapes(
                &Pose::IDENTITY,
                Vector::ZERO,
                &triangle,
                &raised,
                -Vector::Y,
                shape,
                query::ShapeCastOptions::with_max_time_of_impact(lift + SUPPORT_ABOVE_M),
            )
            .map_err(|_| anyhow::anyhow!("ground support query rejected an admitted primitive"))?;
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
            launch_level(&ground, [(shape.as_ref(), at(20.0, 0.0))]).unwrap(),
            0.0
        );
        assert!(launch_level(&ground, [(shape.as_ref(), at(0.0, 0.0))]).is_err());
    }

    #[test]
    fn slope_support_uses_the_high_side_and_refuses_deep_penetration() {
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
        let shape = chassis([0.7, 0.2, 0.1]);
        let at = |y| Pose::from_translation(Vector::new(2.2, y, 3.5));
        // Ground under the centre is 0.18 m. The right edge is at 0.285 m.
        assert!(supports(&ground, [(shape.as_ref(), at(0.495))]).unwrap());
        assert!(supports(&ground, [(shape.as_ref(), at(0.22))]).is_err());

        let half = [0.15, 0.2, 0.15];
        let start = Vector::new(3.5, 0.0, 3.5);
        let level = chassis_level(&ground, half, start, 0.4).unwrap();
        assert_eq!(level, 0.3);
        let spawn = super::super::chassis_spawn(start + Vector::Y * level, half[1]);
        assert!((spawn.y - (0.3 + 0.2 + 0.14)).abs() < 1e-6);
    }
}
