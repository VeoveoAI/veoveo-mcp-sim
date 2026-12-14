//! Scenario-authored ground shared by the solver and the local viewer.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const ARENA_EDGE_M: f32 = 105.0;
const MAX_SAMPLES: u16 = 32;
pub const MIN_SPACING_M: f32 = 0.5;
const MAX_GRADE: f32 = 0.25;

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroundGrid {
    pub origin_xz_m: [f32; 2],
    pub spacing_m: f32,
    pub columns: u16,
    pub rows: u16,
    pub heights_m: Vec<f32>,
}

/// Arrays in identical winding and index order for the collider and the scene mesh.
pub struct GroundMesh {
    pub vertices: Vec<[f32; 3]>,
    pub faces: Vec<[u32; 3]>,
}

impl GroundGrid {
    pub fn valid(&self) -> bool {
        if !(2..=MAX_SAMPLES).contains(&self.columns)
            || !(2..=MAX_SAMPLES).contains(&self.rows)
            || !(MIN_SPACING_M..=10.0).contains(&self.spacing_m)
            || self.heights_m.len() != usize::from(self.columns) * usize::from(self.rows)
        {
            return false;
        }
        let [columns, rows] = self.dimensions();
        let bound = ARENA_EDGE_M - MIN_SPACING_M;
        if self
            .origin_xz_m
            .into_iter()
            .enumerate()
            .any(|(axis, origin)| {
                let end = origin + self.spacing_m * ([columns, rows][axis] - 1) as f32;
                !(-bound..=bound).contains(&origin) || !(-bound..=bound).contains(&end)
            })
        {
            return false;
        }
        for z in 0..rows {
            for x in 0..columns {
                let height = self.height(x + 1, z + 1);
                if !(-2.0..=2.0).contains(&height)
                    || ((x == 0 || x + 1 == columns || z == 0 || z + 1 == rows) && height != 0.0)
                {
                    return false;
                }
                if x + 1 < columns && z + 1 < rows {
                    let right = self.height(x + 2, z + 1);
                    let down = self.height(x + 1, z + 2);
                    let diagonal = self.height(x + 2, z + 2);
                    if (right - height).hypot(down - height) > self.spacing_m * MAX_GRADE
                        || (diagonal - down).hypot(diagonal - right) > self.spacing_m * MAX_GRADE
                    {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// A validated grid has one cell of level apron around its authored samples.
    pub fn mesh(&self) -> GroundMesh {
        let [columns, rows] = self.dimensions();
        let stride = columns + 2;
        let vertices = (0..rows + 2)
            .flat_map(|z| (0..stride).map(move |x| self.vertex(x, z)))
            .collect();
        let faces = (0..rows + 1)
            .flat_map(|z| (0..columns + 1).flat_map(move |x| cell_faces(x, z, stride)))
            .collect();
        GroundMesh { vertices, faces }
    }

    pub fn height_at(&self, [x, z]: [f32; 2]) -> Option<f32> {
        let [i, j] = [self.cell(0, x)?, self.cell(1, z)?];
        let [x0, h00, z0] = self.vertex(i, j);
        let [x1, h11, z1] = self.vertex(i + 1, j + 1);
        let [u, v] = [(x - x0) / (x1 - x0), (z - z0) / (z1 - z0)];
        let h10 = self.height(i + 1, j);
        let h01 = self.height(i, j + 1);
        Some(if u + v <= 1.0 {
            h00 + u * (h10 - h00) + v * (h01 - h00)
        } else {
            h11 + (1.0 - u) * (h01 - h11) + (1.0 - v) * (h10 - h11)
        })
    }

    #[cfg(any(feature = "nexus-kernel", feature = "replay-web"))]
    pub(crate) fn triangles_under(
        &self,
        min: [f32; 2],
        max: [f32; 2],
    ) -> Option<impl Iterator<Item = [[f32; 3]; 3]> + '_> {
        let [x0, z0] = [self.cell(0, min[0])?, self.cell(1, min[1])?];
        let last = |axis, minimum, value| {
            let cell = self.cell(axis, value)?;
            Some(if cell > minimum && value == self.axis(axis, cell) {
                cell - 1
            } else {
                cell
            })
        };
        let [x1, z1] = [last(0, x0, max[0])?, last(1, z0, max[1])?];
        let stride = usize::from(self.columns) + 2;
        Some((z0..=z1).flat_map(move |z| {
            (x0..=x1).flat_map(move |x| {
                cell_faces(x, z, stride).map(|face| {
                    face.map(|index| self.vertex(index as usize % stride, index as usize / stride))
                })
            })
        }))
    }

    fn dimensions(&self) -> [usize; 2] {
        [usize::from(self.columns), usize::from(self.rows)]
    }

    fn axis(&self, axis: usize, index: usize) -> f32 {
        if index == 0 {
            -ARENA_EDGE_M
        } else if index > self.dimensions()[axis] {
            ARENA_EDGE_M
        } else {
            self.origin_xz_m[axis] + (index - 1) as f32 * self.spacing_m
        }
    }

    fn cell(&self, axis: usize, value: f32) -> Option<usize> {
        if !(-ARENA_EDGE_M..=ARENA_EDGE_M).contains(&value) {
            return None;
        }
        let count = self.dimensions()[axis];
        Some(
            (0..count)
                .find(|index| value < self.axis(axis, index + 1))
                .unwrap_or(count),
        )
    }

    fn height(&self, x: usize, z: usize) -> f32 {
        let [columns, rows] = self.dimensions();
        if x == 0 || z == 0 || x > columns || z > rows {
            0.0
        } else {
            self.heights_m[(z - 1) * columns + x - 1]
        }
    }

    fn vertex(&self, x: usize, z: usize) -> [f32; 3] {
        [self.axis(0, x), self.height(x, z), self.axis(1, z)]
    }
}

fn cell_faces(x: usize, z: usize, stride: usize) -> [[u32; 3]; 2] {
    let a = (z * stride + x) as u32;
    let lower = a + stride as u32;
    [[a, lower, a + 1], [a + 1, lower, lower + 1]]
}

#[cfg(test)]
pub(crate) fn test_grid() -> GroundGrid {
    GroundGrid {
        origin_xz_m: [-1.0, -1.0],
        spacing_m: 1.0,
        columns: 3,
        rows: 3,
        heights_m: vec![0.0, 0.0, 0.0, 0.0, -0.1, 0.0, 0.0, 0.0, 0.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downward_crown_uses_the_mesh_diagonal_and_the_connected_zero_apron() {
        let ground = test_grid();
        assert!(ground.valid());
        let mesh = ground.mesh();
        assert_eq!(mesh.vertices.len(), 25);
        assert_eq!(mesh.faces.len(), 32);
        for face in mesh.faces {
            let [a, b, c] = face.map(|index| mesh.vertices[index as usize]);
            assert!((b[2] - a[2]) * (c[0] - a[0]) > (b[0] - a[0]) * (c[2] - a[2]));
        }
        assert_eq!(ground.height_at([-0.5, -0.5]), Some(0.0));
        assert!((ground.height_at([-0.25, -0.25]).unwrap() + 0.05).abs() < 1e-6);
        assert_eq!(ground.height_at([0.0, 0.0]), Some(-0.1));
        assert_eq!(ground.height_at([104.0, -105.0]), Some(0.0));
        assert_eq!(ground.height_at([106.0, 0.0]), None);
    }

    #[test]
    fn rejects_a_disconnected_edge_bad_size_and_excess_grade() {
        let mut ground = test_grid();
        ground.heights_m[0] = 0.1;
        assert!(!ground.valid());
        ground.heights_m[0] = 0.0;
        ground.heights_m[4] = 0.25;
        assert!(!ground.valid());
        ground.heights_m[4] = 0.0;
        ground.rows = 33;
        assert!(!ground.valid());
    }
}
