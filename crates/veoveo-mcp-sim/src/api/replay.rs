//! A validated consumer projection of a retained Nexus pose recording.
use super::assembly::{PartLayout, recording_fits, valid_layout};
use super::live::{
    AppliedReroute, GeographicAnchor, NEXUS_FRAME, ObservationFrame, REROUTES_PER_SOURCE,
};
use serde::Deserialize;
use std::collections::BTreeSet;
use veoveo_types::TaskId;

pub const RECORDING_FORMAT: &str = "https://veoveo.ai/formats/simulation-recording";
pub const MAX_RECORDING_BYTES: usize = 16 * 1024 * 1024;
const MAX_TICK: u32 = 3600;

#[derive(Debug, thiserror::Error)]
pub enum RecordingError {
    #[error("recording exceeds its byte limit")]
    Size,
    #[error("the pose recording could not be decoded")]
    Json(#[from] serde_json::Error),
    #[error("the recording is outside the Nexus pose contract")]
    Contract,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayVehicle {
    pub entity: String,
    pub half_extents_m: [f32; 3],
    pub start_xz_m: [f32; 2],
    pub destination_xz_m: [f32; 2],
    #[serde(default)]
    pub parts: Vec<PartLayout>,
    #[serde(default)]
    pub delivery_link: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayDelivery {
    pub entity: String,
    pub event: String,
    pub tick: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replay {
    format: String,
    frame: String,
    pub invocation: TaskId,
    pub ticks_per_second: u32,
    pub geographic_anchor: Option<GeographicAnchor>,
    pub vehicles: Vec<ReplayVehicle>,
    pub deliveries: Vec<ReplayDelivery>,
    pub reroutes: Vec<AppliedReroute>,
    frames: Vec<ObservationFrame>,
}

impl Replay {
    pub fn read(bytes: &[u8]) -> Result<Self, RecordingError> {
        if bytes.len() > MAX_RECORDING_BYTES {
            return Err(RecordingError::Size);
        }
        let recording: Self = serde_json::from_slice(bytes)?;
        recording.validate()?;
        Ok(recording)
    }

    pub fn frame(&self, tick: u32) -> &ObservationFrame {
        &self.frames[tick.min(self.last_tick()) as usize]
    }

    pub fn last_tick(&self) -> u32 {
        self.frames.last().expect("validated recording").tick
    }

    pub fn destination(&self, vehicle: &ReplayVehicle, tick: u32) -> [f32; 2] {
        self.reroutes
            .iter()
            .rev()
            .find(|change| change.entity == vehicle.entity && change.effective_tick <= tick)
            .map_or(vehicle.destination_xz_m, |change| change.destination_xz_m)
    }

    fn validate(&self) -> Result<(), RecordingError> {
        if self.format != RECORDING_FORMAT
            || self.frame != NEXUS_FRAME
            || self.ticks_per_second != 60
            || !(1..=4).contains(&self.vehicles.len())
            || !(1..=MAX_TICK as usize + 1).contains(&self.frames.len())
        {
            return Err(RecordingError::Contract);
        }
        let mut names = BTreeSet::new();
        let part_count = self
            .vehicles
            .iter()
            .map(|vehicle| vehicle.parts.len())
            .sum();
        if !recording_fits(self.last_tick(), part_count) {
            return Err(RecordingError::Contract);
        }
        for vehicle in &self.vehicles {
            if !valid_entity(&vehicle.entity)
                || !names.insert(vehicle.entity.as_str())
                || !vehicle
                    .half_extents_m
                    .iter()
                    .all(|extent| extent.is_finite() && *extent > 0.0)
                || !valid_location(vehicle.start_xz_m)
                || !valid_location(vehicle.destination_xz_m)
                || !valid_layout(&vehicle.parts)
                || if vehicle.parts.is_empty() {
                    vehicle.delivery_link.is_some()
                } else {
                    !vehicle
                        .delivery_link
                        .as_ref()
                        .is_some_and(|link| vehicle.parts.iter().any(|part| &part.link == link))
                }
            {
                return Err(RecordingError::Contract);
            }
        }
        if let Some(anchor) = &self.geographic_anchor
            && (!(-90.0..=90.0).contains(&anchor.latitude)
                || !(-180.0..=180.0).contains(&anchor.longitude)
                || !(-11_000.0..=100_000_000.0).contains(&anchor.ellipsoid_height_m))
        {
            return Err(RecordingError::Contract);
        }
        for (tick, frame) in self.frames.iter().enumerate() {
            if frame.tick != tick as u32
                || frame.poses.len() != self.vehicles.len()
                || frame.part_poses.len() != part_count
                || !frame.part_poses.iter().all(|pose| pose.valid())
            {
                return Err(RecordingError::Contract);
            }
            for (pose, vehicle) in frame.poses.iter().zip(&self.vehicles) {
                let norm: f32 = pose.rotation_xyzw.iter().map(|part| part * part).sum();
                if pose.entity != vehicle.entity
                    || !(0.999..=1.001).contains(&norm)
                    || !pose
                        .translation_m
                        .into_iter()
                        .chain(pose.velocity_mps)
                        .all(f32::is_finite)
                {
                    return Err(RecordingError::Contract);
                }
            }
        }
        let mut delivered = BTreeSet::new();
        for delivery in &self.deliveries {
            if !names.contains(delivery.entity.as_str())
                || !delivered.insert(&delivery.entity)
                || delivery.tick == 0
                || delivery.tick > self.last_tick()
                || delivery.event != format!("delivery/{}", delivery.entity)
            {
                return Err(RecordingError::Contract);
            }
        }
        let mut previous_tick = 0;
        let mut command_ids = BTreeSet::new();
        let mut changed = BTreeSet::new();
        if self.reroutes.len() > 2 * REROUTES_PER_SOURCE {
            return Err(RecordingError::Contract);
        }
        for change in &self.reroutes {
            if change.run != self.invocation
                || !names.contains(change.entity.as_str())
                || !valid_location(change.destination_xz_m)
                || !command_ids.insert(change.command_id)
                || change.effective_tick < previous_tick
                || change.effective_tick == 0
                || !changed.insert((change.effective_tick, change.entity.as_str()))
                || change.effective_tick > self.last_tick()
            {
                return Err(RecordingError::Contract);
            }
            previous_tick = change.effective_tick;
        }
        Ok(())
    }
}

fn valid_entity(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_location(value: [f32; 2]) -> bool {
    value
        .into_iter()
        .all(|coordinate| (-100.0..=100.0).contains(&coordinate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_decimal_assembly_geometry_and_link_transforms_as_a_recording() {
        // Both decimals and integer-looking values are exercised under the
        // workspace's serde_json arbitrary_precision feature.
        let transform = json!({
            "translationM": [0.02, 0.31, -0.10],
            "rotationXyzw": [0.0, 0.0, 0.0, 1.0],
        });
        let recording = json!({
            "format": RECORDING_FORMAT, "frame": NEXUS_FRAME,
            "invocation": TaskId::new(), "ticksPerSecond": 60,
            "vehicles": [{
                "entity": "cart", "halfExtentsM": [0.24, 0.12, 0.425],
                "startXzM": [0.0, 0.0], "destinationXzM": [5.0, 0.0],
                "deliveryLink": "wheel",
                "parts": [{
                    "link": "wheel",
                    "geometry": {"cylinder": {"radiusM": 0.16, "halfLengthM": 0.04}},
                    "colliderPose": transform,
                }],
            }],
            "frames": [{
                "tick": 0,
                "poses": [{
                    "entity": "cart", "translationM": [0.0, 0.31, 0.0],
                    "rotationXyzw": [0.0, 0.0, 0.0, 1.0], "velocityMps": [0.0, 0.0, 0.0],
                }],
                "partPoses": [transform],
            }],
            "deliveries": [], "reroutes": [],
        });
        let bytes = serde_json::to_vec(&recording).unwrap();
        let replay = Replay::read(&bytes).unwrap();
        assert_eq!(
            replay.vehicles[0].parts[0].geometry,
            crate::api::assembly::PartGeometry::Cylinder {
                radius_m: 0.16,
                half_length_m: 0.04
            },
        );
        assert_eq!(
            replay.frame(0).part_poses[0].translation_m,
            [0.02, 0.31, -0.10]
        );
    }
}
