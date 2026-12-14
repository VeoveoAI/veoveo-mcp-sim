//! Convex ground queries shared by launch and held replay inspection.
use parry3d::{
    math::{Pose, Vector},
    query::{self, ShapeCastHit, ShapeCastOptions, Unsupported},
    shape::{Shape, Triangle},
};

pub(crate) fn cast_down(
    shape: &dyn Shape,
    raised: &Pose,
    triangle: &Triangle,
    travel: f32,
) -> Result<Option<ShapeCastHit>, Unsupported> {
    query::cast_shapes(
        &Pose::IDENTITY,
        Vector::ZERO,
        triangle,
        raised,
        -Vector::Y,
        shape,
        ShapeCastOptions::with_max_time_of_impact(travel),
    )
}

#[cfg(feature = "replay-web")]
mod clearance {
    use super::{Pose, Shape, Triangle, Vector, cast_down};
    use crate::api::{assembly::PartGeometry, ground::GroundGrid};
    use parry3d::{
        query::ShapeCastStatus,
        shape::{Cuboid, Cylinder},
    };

    // The largest admitted primitive spans less than 7 m in any orientation.
    // Reserve room for the apron as well as grid cells at 0.5 m spacing.
    const MAX_FACES_PER_LINK: usize = 2 * 18 * 18;
    const CAST_MARGIN_M: f32 = 0.08;

    pub(crate) fn collider_clearance(
        ground: Option<&GroundGrid>,
        geometry: &PartGeometry,
        pose: Pose,
    ) -> Option<f32> {
        match *geometry {
            PartGeometry::Cuboid { half_extents_m } => query_clearance(
                ground,
                &Cuboid::new(Vector::from_array(half_extents_m)),
                pose,
            ),
            PartGeometry::Cylinder {
                radius_m,
                half_length_m,
            } => query_clearance(ground, &Cylinder::new(half_length_m, radius_m), pose),
        }
    }

    fn query_clearance(ground: Option<&GroundGrid>, shape: &dyn Shape, pose: Pose) -> Option<f32> {
        let rotated = shape.compute_aabb(&Pose::from_parts(Vector::ZERO, pose.rotation));
        let base_y = pose.translation.y + rotated.mins.y;
        if !base_y.is_finite() {
            return None;
        }
        let Some(ground) = ground else {
            return Some(base_y);
        };
        let origin = Vector::new(pose.translation.x, 0.0, pose.translation.z);
        let min = origin + rotated.mins;
        let max = origin + rotated.maxs;
        let faces = ground
            .triangles_under([min.x, min.z], [max.x, max.z])?
            .take(MAX_FACES_PER_LINK + 1)
            .collect::<Vec<_>>();
        if faces.is_empty() || faces.len() > MAX_FACES_PER_LINK {
            return None;
        }
        let level = faces[0][0][1];
        if faces.iter().flatten().all(|vertex| vertex[1] == level) {
            return Some(base_y - level);
        }

        let mut contact_y = f32::NEG_INFINITY;
        for face in faces {
            let [a, b, c] = face.map(|v| Vector::from_array(v) - origin);
            let top = a.y.max(b.y).max(c.y);
            let low = a.y.min(b.y).min(c.y);
            // Sweep the whole vertical extent of the collider past this face.
            // Its high side can reach a face after its lowest point has gone
            // below the face's lowest vertex.
            let raised_y = top - rotated.mins.y + CAST_MARGIN_M;
            let travel = top - low + (rotated.maxs.y - rotated.mins.y) + 2.0 * CAST_MARGIN_M;
            let raised = Pose::from_parts(Vector::Y * raised_y, pose.rotation);
            if let Some(hit) = cast_down(shape, &raised, &Triangle::new(a, b, c), travel).ok()? {
                if hit.status != ShapeCastStatus::Converged
                    || !hit.time_of_impact.is_finite()
                    || hit.time_of_impact <= 0.0
                    || hit.time_of_impact > travel
                {
                    return None;
                }
                contact_y = contact_y.max(raised_y - hit.time_of_impact);
            }
        }
        let gap = pose.translation.y - contact_y;
        gap.is_finite().then_some(gap)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use parry3d::math::Rotation;

        #[test]
        fn flat_clearance_uses_the_rotated_box_and_cylinder_support() {
            let angle = 0.41_f32;
            let (sin, cos) = angle.sin_cos();
            let pose = |y| Pose::from_parts(Vector::Y * y, Rotation::from_rotation_z(angle));
            let box_ = PartGeometry::Cuboid {
                half_extents_m: [0.2, 0.1, 0.3],
            };
            let wheel = PartGeometry::Cylinder {
                radius_m: 0.1778,
                half_length_m: 0.05715,
            };
            let bottom = 0.2 * sin + 0.1 * cos;
            let rim = 0.1778 * sin + 0.05715 * cos;
            assert!(
                (collider_clearance(None, &box_, pose(bottom + 0.01)).unwrap() - 0.01).abs() < 1e-6
            );
            assert!(
                (collider_clearance(None, &wheel, pose(rim - 0.002)).unwrap() + 0.002).abs() < 1e-6
            );
            let apron = crate::api::ground::test_grid();
            let shifted = Pose::from_parts(Vector::new(4.0, rim + 0.02, 0.0), pose(rim).rotation);
            assert!(
                (collider_clearance(Some(&apron), &wheel, shifted).unwrap() - 0.02).abs() < 1e-6
            );
            let outside = Pose::from_parts(Vector::new(105.0, rim, 0.0), shifted.rotation);
            assert!(collider_clearance(Some(&apron), &wheel, outside).is_none());
        }

        #[test]
        fn whole_cylinder_overlaps_the_uphill_side_with_its_lowest_point_clear() {
            let row = [0.0, 0.1, 0.2, 0.1, 0.0];
            let ground = GroundGrid {
                origin_xz_m: [0.0, 0.0],
                spacing_m: 1.0,
                columns: 5,
                rows: 5,
                heights_m: [[0.0; 5], row, row, row, [0.0; 5]].concat(),
            };
            assert!(ground.valid());
            let cylinder = PartGeometry::Cylinder {
                radius_m: 0.14,
                half_length_m: 0.06,
            };
            let pose = Pose::from_parts(Vector::new(1.5, 0.22, 2.0), Rotation::IDENTITY);
            let point_gap = 0.22 - 0.06 - ground.height_at([1.5, 2.0]).unwrap();
            assert!((point_gap - 0.01).abs() < 1e-6);
            let full = collider_clearance(Some(&ground), &cylinder, pose).unwrap();
            assert!((full + 0.004).abs() < 0.0002, "{full}");
        }

        #[test]
        fn reaches_a_face_under_the_high_side_of_a_tilted_box() {
            let row = [0.0, 0.0, 0.2, 0.4, 0.6, 0.8, 0.6, 0.4, 0.2, 0.0];
            let ground = GroundGrid {
                origin_xz_m: [0.0, 0.0],
                spacing_m: 1.0,
                columns: 10,
                rows: 19,
                heights_m: (0..19)
                    .flat_map(|z| row.map(|h| h * (z.min(18 - z).min(8) as f32 / 8.0)))
                    .collect(),
            };
            assert!(ground.valid());
            let shape = PartGeometry::Cuboid {
                half_extents_m: [1.0, 0.1, 0.15],
            };
            let tilt = 0.1_f32;
            let (sin, cos) = tilt.sin_cos();
            let x = 3.1;
            let right = x + cos + 0.1 * sin;
            let right_bottom = sin - 0.1 * cos;
            let gap = 0.003;
            let height = ground.height_at([right, 9.0]).unwrap() - right_bottom + gap;
            let pose =
                Pose::from_parts(Vector::new(x, height, 9.0), Rotation::from_rotation_z(tilt));
            let measured = collider_clearance(Some(&ground), &shape, pose).unwrap();
            assert!((measured - gap).abs() < 0.0002, "{measured}");
        }
    }
}

#[cfg(feature = "replay-web")]
pub(crate) use clearance::collider_clearance;
