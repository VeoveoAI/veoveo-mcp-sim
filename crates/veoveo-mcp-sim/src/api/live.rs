//! Shared wire types for live observations and portable pose recordings.
use super::SimProvider;
use super::assembly::{PartLayout, PartTransform};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_hub_sdk::definition::Product;
use veoveo_mcp_artifact::contract::ArtifactId;
use veoveo_types::{ResourceProfile, ResourceProfileSpec, ResourceRouteError, ResourceUri, TaskId};

pub const LIVE_RESOURCE_META: &str = "ai.veoveo/sim-live";
pub const NEXUS_FRAME: &str = "local-x-east-y-up-z-south";
pub const TICKS_PER_SECOND: u32 = 60;
pub const LIVE_WINDOW_FRAMES: usize = 120;
pub(crate) const REROUTES_PER_SOURCE: usize = 128;

#[veoveo_types::resource_address(routes(LiveAddresses), schema = derived, wire, parse = borrowed, display)]
pub enum LiveResource {
    #[resource(template = "sim://runs/{run}/observations")]
    Observations(#[resource(variable = "run", error = |_| ResourceRouteError::Field)] TaskId),
}

#[doc(hidden)]
pub struct LiveAddresses;
impl ResourceProfile for LiveAddresses {
    type Error = ResourceRouteError;
    const PROFILE: ResourceProfileSpec<Self::Error> = ResourceProfileSpec {
        route_error: |_, error| error,
    };
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider = SimProvider, address_type = LiveResource, content = RunObservations,
    template = "sim://runs/{run}/observations", address = LiveResource::Observations(self.run),
    parse = |address| match address { LiveResource::Observations(run) => Some(Self {run:*run}) })]
pub struct ReadObservations {
    pub run: TaskId,
}

#[veoveo_types::resource_address(routes(LiveAddresses), schema = derived, wire, parse = borrowed, display)]
pub enum VisualResource {
    #[resource(template = "sim://runs/{run}/visuals/{sha256}")]
    Visual {
        #[resource(variable = "run", error = |_| ResourceRouteError::Field)]
        run: TaskId,
        #[resource(variable = "sha256", codec = VisualDigestCodec, error = |_| ResourceRouteError::Field)]
        sha256: super::Digest,
    },
}

#[doc(hidden)]
pub struct VisualDigestCodec;

impl veoveo_types::ResourceFieldCodec<super::Digest> for VisualDigestCodec {
    type Error = &'static str;

    fn parse(value: &str) -> Result<super::Digest, Self::Error> {
        value.to_owned().try_into()
    }

    fn text(value: &super::Digest) -> std::borrow::Cow<'_, str> {
        value.as_str().into()
    }

    fn encoded_pattern(
        _: veoveo_types::ResourcePatternContext,
    ) -> Option<veoveo_types::ResourceEncodedPattern> {
        Some(veoveo_types::ResourceEncodedPattern {
            pattern: "[0-9a-f]{64}".into(),
            allows_empty: false,
        })
    }
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider = SimProvider, address_type = VisualResource, content = VehicleVisual,
    template = "sim://runs/{run}/visuals/{sha256}", address = VisualResource::Visual { run: self.run, sha256: self.sha256.clone() },
    parse = |address| match address { VisualResource::Visual { run, sha256 } => Some(Self { run: *run, sha256: sha256.clone() }) })]
pub struct ReadVehicleVisual {
    pub run: TaskId,
    pub sha256: super::Digest,
}

pub const MAX_VEHICLE_VISUAL_BYTES: usize = 4 * 1024 * 1024;

impl ReadVehicleVisual {
    /// The ordinary app-origin asset file for this run-bound typed read.
    pub fn from_asset_path(path: &str) -> Option<Self> {
        let (run, filename) = path.split_once('/')?;
        let task = TaskId::parse(run).ok()?;
        let sha = filename.strip_suffix(".glb")?;
        if task.to_string() != run
            || sha.len() != 64
            || !sha
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return None;
        }
        Some(Self {
            run: task,
            sha256: sha.to_owned().try_into().ok()?,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VehicleVisual {
    pub sha256: super::Digest,
    pub glb_base64: String,
}

#[veoveo_types::resource_address(routes(LiveAddresses), schema = derived, wire, parse = borrowed, display)]
pub enum StatusResource {
    #[resource(template = "sim://runs/{run}")]
    Run(#[resource(variable = "run", error = |_| ResourceRouteError::Field)] TaskId),
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider = SimProvider, address_type = StatusResource, content = RunStatus,
    template = "sim://runs/{run}", address = StatusResource::Run(self.run),
    parse = |address| match address { StatusResource::Run(run) => Some(Self {run:*run}) })]
pub struct ReadRunStatus {
    pub run: TaskId,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RunActivity {
    Waiting,
    Running,
    Stopping,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunStatus {
    pub run: TaskId,
    pub state: RunActivity,
    pub poll_interval_ms: Option<u64>,
    pub observations: Option<ResourceUri>,
    pub last_tick: Option<u32>,
    pub point: Option<String>,
    pub moves: bool,
    pub can_apply: bool,
    pub report: Option<ArtifactId>,
    #[serde(default)]
    pub execution: super::RunExecution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility_id: Option<super::Digest>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_retry_retention: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = Product<RetainedRunReport>, name = "retry_run_retention")]
pub struct RetryRunRetention {
    pub run: TaskId,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetainedRunReport {
    pub report: ArtifactId,
    pub mission_outcome: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GeographicAnchor {
    pub latitude: f64,
    pub longitude: f64,
    pub ellipsoid_height_m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationFrame {
    pub tick: u32,
    pub poses: Vec<PoseObservation>,
    /// Ordered by vehicle, then its sorted part layout. Empty for ABI 1 worlds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub part_poses: Vec<PartTransform>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PoseObservation {
    pub entity: String,
    pub translation_m: [f32; 3],
    pub rotation_xyzw: [f32; 4],
    pub velocity_mps: [f32; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedVehicle {
    pub entity: String,
    pub half_extents_m: [f32; 3],
    pub start_xz_m: [f32; 2],
    pub destination_xz_m: [f32; 2],
    pub delivered_tick: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedRoute {
    pub entity: String,
    pub effective_tick: u32,
    pub destination_xz_m: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ObservationState {
    Waiting,
    Advancing,
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunObservations {
    pub run: TaskId,
    pub frame: String,
    pub state: ObservationState,
    pub ticks_per_second: u32,
    pub geographic_anchor: Option<GeographicAnchor>,
    pub vehicles: Vec<ObservedVehicle>,
    pub first_tick: Option<u32>,
    pub last_tick: Option<u32>,
    pub frames: Vec<ObservationFrame>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<ObservedRoute>,
}

impl RunObservations {
    /// Validate the shape/tick table before a viewer assigns persistent part meshes.
    pub fn part_frames_are_valid(&self) -> bool {
        let part_count = self
            .vehicles
            .iter()
            .map(|vehicle| vehicle.parts.len())
            .sum::<usize>();
        self.vehicles.iter().all(|vehicle| {
            super::assembly::valid_layout(&vehicle.parts)
                && match &vehicle.delivery_link {
                    Some(link) => vehicle.parts.iter().any(|part| &part.link == link),
                    None => vehicle.parts.is_empty(),
                }
        }) && self.frames.iter().all(|frame| {
            frame.part_poses.len() == part_count && frame.part_poses.iter().all(|pose| pose.valid())
        })
    }

    /// A run seals its link identity and primitive layout before tick zero.
    pub fn same_part_layout(&self, other: &Self) -> bool {
        self.vehicles
            .iter()
            .map(|vehicle| (&vehicle.entity, &vehicle.parts, &vehicle.delivery_link))
            .eq(other
                .vehicles
                .iter()
                .map(|vehicle| (&vehicle.entity, &vehicle.parts, &vehicle.delivery_link)))
    }

    /// A prior server without route history can describe the newest route only.
    pub fn destination(&self, vehicle: &ObservedVehicle, tick: u32) -> Option<[f32; 2]> {
        if self.last_tick == Some(tick) {
            return Some(vehicle.destination_xz_m);
        }
        self.routes
            .iter()
            .rev()
            .find(|route| route.entity == vehicle.entity && route.effective_tick <= tick)
            .map(|route| route.destination_xz_m)
    }
}

/// A view's playhead. Selecting a frame never changes the live subscription.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiveCursor {
    #[default]
    Following,
    Held(u32),
}

pub struct LiveSelection<'a> {
    pub frame: &'a ObservationFrame,
    pub dropped_tick: Option<u32>,
}

impl LiveCursor {
    pub fn seek(&mut self, observations: &RunObservations, tick: u32) {
        if let (Some(first), Some(last)) = (observations.frames.first(), observations.frames.last())
        {
            *self = Self::Held(tick.clamp(first.tick, last.tick));
        }
    }

    pub fn toggle(&mut self, observations: &RunObservations) {
        match *self {
            Self::Following => {
                if let Some(last) = observations.frames.last() {
                    *self = Self::Held(last.tick);
                }
            }
            Self::Held(_) => *self = Self::Following,
        }
    }

    pub fn select(self, observations: &RunObservations) -> Option<LiveSelection<'_>> {
        let frames = &observations.frames;
        let last = frames.last()?;
        let Self::Held(requested) = self else {
            return Some(LiveSelection {
                frame: last,
                dropped_tick: None,
            });
        };
        let frame = frames.get(frames.partition_point(|frame| frame.tick < requested))?;
        Some(LiveSelection {
            frame,
            dropped_tick: (frame.tick != requested).then_some(requested),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = AppliedReroute, name = "reroute_vehicle")]
pub struct RerouteVehicle {
    pub run: TaskId,
    pub command_id: uuid::Uuid,
    pub entity: String,
    pub destination_xz_m: [f32; 2],
}

#[derive(
    Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppliedReroute {
    pub run: TaskId,
    pub command_id: uuid::Uuid,
    pub entity: String,
    pub destination_xz_m: [f32; 2],
    pub effective_tick: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_and_sought_ticks_keep_their_route_and_report_a_dropped_sample() {
        let frames = |ticks: std::ops::RangeInclusive<u32>| {
            ticks
                .map(|tick| ObservationFrame {
                    tick,
                    poses: Vec::new(),
                    part_poses: Vec::new(),
                })
                .collect()
        };
        let mut observation = RunObservations {
            run: TaskId::new(),
            frame: NEXUS_FRAME.to_owned(),
            state: ObservationState::Advancing,
            ticks_per_second: 60,
            geographic_anchor: None,
            vehicles: vec![ObservedVehicle {
                entity: "rover".to_owned(),
                half_extents_m: [0.5; 3],
                start_xz_m: [0.0; 2],
                destination_xz_m: [7.0, 1.0],
                delivered_tick: None,
                parts: Vec::new(),
                delivery_link: None,
            }],
            first_tick: Some(5),
            last_tick: Some(10),
            frames: frames(5..=10),
            routes: vec![
                ObservedRoute {
                    entity: "rover".to_owned(),
                    effective_tick: 0,
                    destination_xz_m: [5.0, 1.0],
                },
                ObservedRoute {
                    entity: "rover".to_owned(),
                    effective_tick: 12,
                    destination_xz_m: [7.0, 1.0],
                },
            ],
        };
        let mut cursor = LiveCursor::Following;
        cursor.toggle(&observation);
        observation.last_tick = Some(17);
        observation.frames = frames(5..=17);
        let selected = cursor.select(&observation).unwrap();
        assert_eq!(selected.frame.tick, 10);
        assert_eq!(
            observation.destination(&observation.vehicles[0], selected.frame.tick),
            Some([5.0, 1.0])
        );
        cursor.seek(&observation, 11);
        assert_eq!(cursor.select(&observation).unwrap().frame.tick, 11);
        observation.first_tick = Some(13);
        observation.last_tick = Some(19);
        observation.frames = frames(13..=19);
        let selected = cursor.select(&observation).unwrap();
        assert_eq!(selected.frame.tick, 13);
        assert_eq!(selected.dropped_tick, Some(11));
        assert_eq!(
            observation.destination(&observation.vehicles[0], selected.frame.tick),
            Some([7.0, 1.0])
        );
        cursor.toggle(&observation);
        assert_eq!(cursor.select(&observation).unwrap().frame.tick, 19);
    }
}

#[cfg(test)]
mod run_status_tests {
    use super::*;
    use veoveo_types::ResourceAddress as _;

    #[test]
    fn run_status_and_observation_paths_are_distinct() {
        let run = TaskId::new();
        let status = StatusResource::Run(run).to_uri().unwrap();
        let observations = LiveResource::Observations(run).to_uri().unwrap();
        assert!(
            matches!(StatusResource::parse(status.as_str()), Ok(StatusResource::Run(id)) if id == run)
        );
        assert!(LiveResource::parse(status.as_str()).is_err());
        assert!(StatusResource::parse(observations.as_str()).is_err());
    }
}
