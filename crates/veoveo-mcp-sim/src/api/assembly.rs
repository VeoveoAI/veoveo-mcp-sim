//! Viewer-facing projection of admitted ground shapes and measured link transforms.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<PartVisual>,
}

/// The separately authorized GLB and its transform in the measured link frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartVisual {
    pub sha256: super::Digest,
    pub origin: PartTransform,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartTransform {
    pub translation_m: [f32; 3],
    pub rotation_xyzw: [f32; 4],
}

impl PartTransform {
    pub(crate) fn valid(self) -> bool {
        self.translation_m.into_iter().all(f32::is_finite)
            && (0.999..=1.001).contains(
                &self
                    .rotation_xyzw
                    .into_iter()
                    .map(|value| value * value)
                    .sum::<f32>(),
            )
    }
}

// A transform has seven f32 values and two short JSON keys. Reserve 256
// bytes per transform, leaving half of the recording budget for roots,
// headers, routes and observations. Admission uses the complete maximum tick span.
pub(crate) fn recording_fits(max_tick: u32, parts: usize) -> bool {
    let bytes = (u64::from(max_tick) + 1) * parts as u64 * 256;
    bytes <= (super::replay::MAX_RECORDING_BYTES / 2) as u64
}

pub(crate) const MAX_PARTS_PER_VEHICLE: usize = 12;

pub(crate) fn valid_layout(parts: &[PartLayout]) -> bool {
    parts.len() <= MAX_PARTS_PER_VEHICLE
        && parts.windows(2).all(|pair| pair[0].link < pair[1].link)
        && parts.iter().all(|part| {
            (1..=64).contains(&part.link.len())
                && part
                    .link
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
                && part.collider_pose.valid()
                && part
                    .visual
                    .as_ref()
                    .is_none_or(|visual| visual.origin.valid())
                && match part.geometry {
                    PartGeometry::Cuboid { half_extents_m } => half_extents_m
                        .into_iter()
                        .all(|extent| (0.01..=2.0).contains(&extent)),
                    PartGeometry::Cylinder {
                        radius_m,
                        half_length_m,
                    } => [radius_m, half_length_m]
                        .into_iter()
                        .all(|extent| (0.01..=2.0).contains(&extent)),
                }
        })
}
