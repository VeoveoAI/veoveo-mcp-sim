//! A validated consumer projection of a retained Nexus pose recording.
use super::{
    RunExecution,
    assembly::{PartLayout, recording_fits, valid_layout},
    ground::GroundGrid,
    live::{AppliedReroute, GeographicAnchor, NEXUS_FRAME, ObservationFrame, REROUTES_PER_SOURCE},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use veoveo_types::TaskId;

pub const RECORDING_FORMAT: &str = "https://veoveo.ai/formats/simulation-recording";
pub const MAX_RECORDING_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_TICK: u32 = 3600;
pub(crate) const MAX_ROUTE_ANCESTORS: usize = 16;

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
    pub observation_link: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayObservation {
    pub entity: String,
    pub event: String,
    pub tick: u32,
}

/// The ancestor which executed the recording prefix through this inclusive
/// tick. Earlier ancestors can own a shorter prefix in the same recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteAncestor {
    pub run: TaskId,
    pub through_tick: u32,
}

fn valid_source_point(value: &str) -> bool {
    let Some((run, step)) = value.split_once(':') else {
        return false;
    };
    run.strip_prefix("run-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }) && step
        .parse::<u32>()
        .is_ok_and(|number| number.to_string() == step)
}

pub(crate) fn route_run(ancestors: &[RouteAncestor], current: TaskId, tick: u32) -> TaskId {
    ancestors
        .iter()
        .find(|ancestor| tick <= ancestor.through_tick)
        .map_or(current, |ancestor| ancestor.run)
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
struct ReplayInputs {
    world: super::ObservationMeaning,
    #[serde(flatten)]
    remaining: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replay {
    format: String,
    frame: String,
    pub invocation: TaskId,
    pub execution: Option<RunExecution>,
    pub continuation_id: Option<super::Digest>,
    input_digests: ReplayInputs,
    pub ticks_per_second: u32,
    pub geographic_anchor: Option<GeographicAnchor>,
    #[serde(default)]
    pub ground: Option<GroundGrid>,
    pub vehicles: Vec<ReplayVehicle>,
    pub observations: Vec<ReplayObservation>,
    pub reroutes: Vec<AppliedReroute>,
    #[serde(default)]
    pub route_ancestors: Vec<RouteAncestor>,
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

    pub fn meaning(&self) -> &super::ObservationMeaning {
        &self.input_digests.world
    }
    #[cfg(feature = "server")]
    pub(crate) fn matches_input(&self, expected: &serde_json::Value) -> bool {
        serde_json::to_value(&self.input_digests).is_ok_and(|actual| &actual == expected)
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
            || self.ground.as_ref().is_some_and(|ground| !ground.valid())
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
                    vehicle.observation_link.is_some()
                } else {
                    !vehicle
                        .observation_link
                        .as_ref()
                        .is_some_and(|link| vehicle.parts.iter().any(|part| &part.link == link))
                }
            {
                return Err(RecordingError::Contract);
            }
        }
        if self
            .geographic_anchor
            .as_ref()
            .is_some_and(|anchor| !anchor.valid())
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
                if !pose.valid_for(&vehicle.entity) {
                    return Err(RecordingError::Contract);
                }
            }
        }
        let mut delivered = BTreeSet::new();
        for delivery in &self.observations {
            if !names.contains(delivery.entity.as_str())
                || !delivered.insert(&delivery.entity)
                || delivery.tick == 0
                || delivery.tick > self.last_tick()
                || delivery.event != format!("observation/{}", delivery.entity)
            {
                return Err(RecordingError::Contract);
            }
        }
        let mut previous_tick = 0;
        let mut command_ids = BTreeSet::new();
        let mut changed = BTreeSet::new();
        if self.reroutes.len() > 2 * REROUTES_PER_SOURCE
            || !route_ancestry_is_valid(&self.route_ancestors, self.invocation, self.last_tick())
        {
            return Err(RecordingError::Contract);
        }
        for change in &self.reroutes {
            if change.run
                != route_run(
                    &self.route_ancestors,
                    self.invocation,
                    change.effective_tick,
                )
                || !names.contains(change.entity.as_str())
                || !valid_location(change.destination_xz_m)
                || !command_ids.insert(change.command_id)
                || change.effective_tick < previous_tick
                || change.effective_tick == 0
                || change.requested_tick.checked_add(1) != Some(change.effective_tick)
                || !valid_source_point(&change.source_point)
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

fn route_ancestry_is_valid(ancestors: &[RouteAncestor], current: TaskId, last_tick: u32) -> bool {
    let mut runs = BTreeSet::from([current]);
    ancestors.len() <= MAX_ROUTE_ANCESTORS
        && ancestors
            .windows(2)
            .all(|pair| pair[0].through_tick <= pair[1].through_tick)
        && ancestors
            .iter()
            .all(|ancestor| ancestor.through_tick <= last_tick && runs.insert(ancestor.run))
}

pub(crate) fn valid_entity(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(super) fn valid_location(value: [f32; 2]) -> bool {
    value
        .into_iter()
        .all(|coordinate| (-100.0..=100.0).contains(&coordinate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inherited_route_acknowledgements_keep_their_exact_invocation_and_boundary() {
        let [root, parent, child, foreign] = [(); 4].map(|()| TaskId::new());
        let poses = json!([{
            "entity":"rover", "translationM":[0.0,0.5,0.0],
            "rotationXyzw":[0.0,0.0,0.0,1.0], "velocityMps":[0.0,0.0,0.0]
        }]);
        let mut recording = json!({
            "format":RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()}, "frame":NEXUS_FRAME, "invocation":child, "ticksPerSecond":60,
            "vehicles":[{"entity":"rover","halfExtentsM":[0.2,0.2,0.2],"startXzM":[0.0,0.0],"destinationXzM":[8.0,0.0]}],
            "frames":(0..=3).map(|tick| json!({"tick":tick,"poses":poses})).collect::<Vec<_>>(),
            "routeAncestors":[{"run":root,"throughTick":1},{"run":parent,"throughTick":2}],
            "observations":[],
            "reroutes":[
                {"origin":"caller","run":root,"commandId":uuid::Uuid::new_v4(),"entity":"rover","destinationXzM":[9.0,0.0],"effectiveTick":1,"sourcePoint":"run-00000000000000000000000000000001:0","requestedTick":0},
                {"origin":"caller","run":parent,"commandId":uuid::Uuid::new_v4(),"entity":"rover","destinationXzM":[10.0,0.0],"effectiveTick":2,"sourcePoint":"run-00000000000000000000000000000001:0","requestedTick":1},
                {"origin":"caller","run":child,"commandId":uuid::Uuid::new_v4(),"entity":"rover","destinationXzM":[11.0,0.0],"effectiveTick":3,"sourcePoint":"run-00000000000000000000000000000001:0","requestedTick":2}
            ],
        });
        let read = |value: &serde_json::Value| Replay::read(&serde_json::to_vec(value).unwrap());
        let replay = read(&recording).unwrap();
        let vehicle = &replay.vehicles[0];
        for (tick, destination) in [(0, 8.0), (1, 9.0), (2, 10.0), (3, 11.0)] {
            assert_eq!(replay.destination(vehicle, tick), [destination, 0.0]);
        }
        recording["reroutes"][1]["run"] = json!(foreign);
        assert!(read(&recording).is_err());
        recording["reroutes"][1]["run"] = json!(root);
        assert!(read(&recording).is_err());
        recording["reroutes"][1]["run"] = json!(parent);
        recording["routeAncestors"][1]["run"] = json!(root);
        assert!(read(&recording).is_err());
    }

    #[test]
    fn reads_decimal_assembly_geometry_and_link_transforms_as_a_recording() {
        // Both decimals and integer-looking values are exercised under the
        // workspace's serde_json arbitrary_precision feature.
        let transform = json!({
            "translationM": [0.02, 0.31, -0.10],
            "rotationXyzw": [0.0, 0.0, 0.0, 1.0],
        });
        let mut recording = json!({
            "format": RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()}, "frame": NEXUS_FRAME,
            "invocation": TaskId::new(), "ticksPerSecond": 60,
            "vehicles": [{
                "entity": "cart", "halfExtentsM": [0.24, 0.12, 0.425],
                "startXzM": [0.0, 0.0], "destinationXzM": [5.0, 0.0],
                "observationLink": "wheel",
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
            "observations": [], "reroutes": [],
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
        assert!(replay.ground.is_none());
        let ground = crate::api::ground::test_grid();
        recording["ground"] = json!(ground);
        let replay = Replay::read(&serde_json::to_vec(&recording).unwrap()).unwrap();
        assert_eq!(replay.ground, Some(ground));
        recording["ground"]["heightsM"][0] = json!(0.1);
        assert!(Replay::read(&serde_json::to_vec(&recording).unwrap()).is_err());
    }
}
