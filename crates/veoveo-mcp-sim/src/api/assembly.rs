//! Viewer-facing projection of admitted ground shapes and measured link transforms.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PartGeometry {
    Cuboid { half_extents_m: [f32; 3] },
    Cylinder { radius_m: f32, half_length_m: f32 },
}

/// Primitive axes follow the solver shapes (a cylinder is oriented along local Y).
/// The collider transform supplies the conversion from its axes to the URDF link.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartLayout {
    pub link: String,
    pub geometry: PartGeometry,
    pub collider_pose: PartTransform,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartTransform {
    pub translation_m: [f32; 3],
    pub rotation_xyzw: [f32; 4],
}
