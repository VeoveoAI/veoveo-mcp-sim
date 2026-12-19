//! Shared wire types for live observations and portable pose recordings.
use super::SimProvider;
use super::assembly::{PartLayout, PartTransform};
use super::ground::GroundGrid;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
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
    #[resource(template = "sim://runs/{run}/description")]
    Description(#[resource(variable = "run", error = |_| ResourceRouteError::Field)] TaskId),
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider = SimProvider, address_type = StatusResource, content = RunStatus,
    template = "sim://runs/{run}", address = StatusResource::Run(self.run),
    parse = |address| match address { StatusResource::Run(run) => Some(Self {run:*run}), _ => None })]
pub struct ReadRunStatus {
    pub run: TaskId,
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider = SimProvider, address_type = StatusResource, content = veoveo_hub_sdk::ontology::OntologyDescription,
    template = "sim://runs/{run}/description", address = StatusResource::Description(self.run),
    parse = |address| match address { StatusResource::Description(run) => Some(Self {run:*run}), _ => None })]
pub struct ReadRunDescription {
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

/// A server-authored refusal before physical continuation starts.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum ForkFailure {
    #[error(
        "This fork needs the parent run’s simulator build and GPU profile. Open the parent run and choose Run again to start at tick zero."
    )]
    IncompatibleContinuation,
}

#[cfg(feature = "server")]
impl ForkFailure {
    pub(crate) fn from_report(report: &serde_json::Value) -> Option<Self> {
        if report["backend"] != "nexus" || !report["physical"].is_null() {
            return None;
        }
        Self::deserialize(&report["forkFailure"]).ok()
    }
}

/// A server-authored refusal before the background solver starts.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error,
)]
#[serde(rename_all = "camelCase")]
pub enum BackgroundFailure {
    #[error("The server has no compatible WebGPU device for background simulation.")]
    DeviceUnavailable,
}

#[cfg(feature = "server")]
impl BackgroundFailure {
    pub(crate) fn from_report(report: &serde_json::Value) -> Option<Self> {
        if report["backend"] != "nexus"
            || report["execution"] != "background"
            || !report["physical"].is_null()
            || report.pointer("/outputs/recording").is_some()
            || report.pointer("/outputs/semanticSnapshot").is_some()
        {
            return None;
        }
        serde_json::from_value(report["backgroundFailure"].clone()).ok()
    }
}

/// The admitted background run is queued for a live solver slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ServerGpuState {
    Busy,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub geographic: bool,
    #[serde(default)]
    pub execution: super::RunExecution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility_id: Option<super::Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_failure: Option<ForkFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_failure: Option<BackgroundFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_gpu: Option<ServerGpuState>,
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

impl GeographicAnchor {
    pub(crate) fn valid(&self) -> bool {
        (-90.0..=90.0).contains(&self.latitude)
            && (-180.0..=180.0).contains(&self.longitude)
            && (-11_000.0..=100_000_000.0).contains(&self.ellipsoid_height_m)
    }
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

impl PoseObservation {
    pub(super) fn valid_for(&self, entity: &str) -> bool {
        let norm: f32 = self.rotation_xyzw.iter().map(|part| part * part).sum();
        self.entity == entity
            && (0.999..=1.001).contains(&norm)
            && self
                .translation_m
                .into_iter()
                .chain(self.velocity_mps)
                .all(f32::is_finite)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservedVehicle {
    pub entity: String,
    pub half_extents_m: [f32; 3],
    pub start_xz_m: [f32; 2],
    pub destination_xz_m: [f32; 2],
    pub observed_tick: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_link: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning: Option<super::ObservationMeaning>,
    pub geographic_anchor: Option<GeographicAnchor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<GroundGrid>,
    pub vehicles: Vec<ObservedVehicle>,
    pub first_tick: Option<u32>,
    pub last_tick: Option<u32>,
    pub frames: Vec<ObservationFrame>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<ObservedRoute>,
}

impl RunObservations {
    /// Both advancing and retained windows must contain bounded measured poses.
    pub fn valid_window(&self, run: TaskId) -> bool {
        if self.run != run || self.frame != NEXUS_FRAME || self.ticks_per_second != TICKS_PER_SECOND
        {
            return false;
        }
        if self.frames.is_empty() {
            return self.state != ObservationState::Advancing
                && self.first_tick.is_none()
                && self.last_tick.is_none()
                && self.geographic_anchor.is_none()
                && self.ground.is_none()
                && self.vehicles.is_empty()
                && self.routes.is_empty();
        }
        let (Some(first), Some(last)) = (self.first_tick, self.last_tick) else {
            return false;
        };
        let count = self.frames.len();
        let mut names = BTreeSet::new();
        self.state != ObservationState::Waiting
            && (1..=LIVE_WINDOW_FRAMES).contains(&count)
            && first.checked_add(count as u32 - 1) == Some(last)
            && last <= super::replay::MAX_TICK
            && self.ground.as_ref().is_none_or(GroundGrid::valid)
            && self
                .geographic_anchor
                .as_ref()
                .is_none_or(GeographicAnchor::valid)
            && (1..=4).contains(&self.vehicles.len())
            && self.vehicles.iter().all(|vehicle| {
                super::replay::valid_entity(&vehicle.entity)
                    && names.insert(vehicle.entity.as_str())
                    && vehicle
                        .half_extents_m
                        .iter()
                        .all(|v| v.is_finite() && *v > 0.0)
                    && super::replay::valid_location(vehicle.start_xz_m)
                    && super::replay::valid_location(vehicle.destination_xz_m)
                    && vehicle
                        .observed_tick
                        .is_none_or(|tick| (1..=last).contains(&tick))
            })
            && self.routes.len() <= self.vehicles.len() + 2 * REROUTES_PER_SOURCE
            && self
                .routes
                .windows(2)
                .all(|pair| pair[0].effective_tick <= pair[1].effective_tick)
            && self.routes.iter().all(|route| {
                names.contains(route.entity.as_str())
                    && route.effective_tick <= last
                    && super::replay::valid_location(route.destination_xz_m)
            })
            && self.part_frames_are_valid()
            && self.frames.iter().enumerate().all(|(offset, sample)| {
                sample.tick == first + offset as u32
                    && sample.poses.len() == self.vehicles.len()
                    && sample
                        .poses
                        .iter()
                        .zip(&self.vehicles)
                        .all(|(pose, vehicle)| pose.valid_for(&vehicle.entity))
            })
    }

    /// Keep an admitted window through waiting and empty stopped responses.
    pub fn update_window(&mut self, next: Self) -> bool {
        if !next.valid_window(self.run) {
            return false;
        }
        if next.frames.is_empty() {
            if next.state == ObservationState::Stopped {
                self.state = ObservationState::Stopped;
            }
            return true;
        }
        if self.state == ObservationState::Stopped && next.state != ObservationState::Stopped {
            return false;
        }
        if self.frames.is_empty() {
            *self = next;
            return true;
        }
        let first = next.frames[0].tick;
        if next.last_tick < self.last_tick
            || next.meaning != self.meaning
            || next.geographic_anchor != self.geographic_anchor
            || next.ground != self.ground
            || !next.same_part_layout(self)
            || next
                .vehicles
                .iter()
                .zip(&self.vehicles)
                .any(|(next, previous)| {
                    next.half_extents_m != previous.half_extents_m
                        || next.start_xz_m != previous.start_xz_m
                        || previous.observed_tick.is_some()
                            && next.observed_tick != previous.observed_tick
                })
            || self.frames.iter().any(|frame| {
                frame
                    .tick
                    .checked_sub(first)
                    .and_then(|index| next.frames.get(index as usize))
                    .is_some_and(|next| next != frame)
            })
        {
            return false;
        }
        *self = next;
        true
    }

    /// Validate the shape/tick table before a viewer assigns persistent part meshes.
    pub fn part_frames_are_valid(&self) -> bool {
        let part_count = self
            .vehicles
            .iter()
            .map(|vehicle| vehicle.parts.len())
            .sum::<usize>();
        self.vehicles.iter().all(|vehicle| {
            super::assembly::valid_layout(&vehicle.parts)
                && match &vehicle.observation_link {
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
            .map(|vehicle| (&vehicle.entity, &vehicle.parts, &vehicle.observation_link))
            .eq(other
                .vehicles
                .iter()
                .map(|vehicle| (&vehicle.entity, &vehicle.parts, &vehicle.observation_link)))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RouteOrigin {
    Caller,
    Script,
    Native,
}

#[derive(
    Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppliedReroute {
    pub origin: RouteOrigin,
    pub source_point: String,
    pub requested_tick: u32,
    pub run: TaskId,
    pub command_id: uuid::Uuid,
    pub entity: String,
    pub destination_xz_m: [f32; 2],
    pub effective_tick: u32,
}

impl AppliedReroute {
    #[cfg(any(feature = "server", test))]
    pub(crate) fn matches_caller_retry(&self, request: &RerouteVehicle) -> bool {
        self.origin == RouteOrigin::Caller
            && self.command_id == request.command_id
            && self.run == request.run
            && self.entity == request.entity
            && self.destination_xz_m == request.destination_xz_m
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn route_retry_matches_origin_and_complete_request() {
        let request = RerouteVehicle {
            run: TaskId::new(),
            command_id: uuid::Uuid::new_v4(),
            entity: "rover".into(),
            destination_xz_m: [1., 2.],
        };
        let mut receipt = AppliedReroute {
            origin: RouteOrigin::Caller,
            source_point: "run-00000000000000000000000000000001:0".into(),
            requested_tick: 0,
            run: request.run,
            command_id: request.command_id,
            entity: request.entity.clone(),
            destination_xz_m: request.destination_xz_m,
            effective_tick: 1,
        };
        assert!(receipt.matches_caller_retry(&request));
        for origin in [RouteOrigin::Script, RouteOrigin::Native] {
            receipt.origin = origin;
            assert!(!receipt.matches_caller_retry(&request));
        }
        receipt.origin = RouteOrigin::Caller;
        let mut changed = request.clone();
        changed.destination_xz_m[0] += 1.;
        assert!(!receipt.matches_caller_retry(&changed));
        let mut changed = request;
        changed.run = TaskId::new();
        assert!(!receipt.matches_caller_retry(&changed));
    }

    use super::*;

    #[test]
    fn a_waiting_or_advancing_view_accepts_the_exact_terminal_window() {
        let run = TaskId::new();
        let waiting = RunObservations {
            run,
            frame: NEXUS_FRAME.to_owned(),
            state: ObservationState::Waiting,
            ticks_per_second: TICKS_PER_SECOND,
            meaning: None,
            geographic_anchor: None,
            ground: None,
            vehicles: Vec::new(),
            first_tick: None,
            last_tick: None,
            frames: Vec::new(),
            routes: Vec::new(),
        };
        let mut stopped = waiting.clone();
        stopped.state = ObservationState::Stopped;
        let mut terminal = stopped.clone();
        terminal.ground = Some(crate::api::ground::test_grid());
        terminal.geographic_anchor = Some(GeographicAnchor {
            latitude: 59.,
            longitude: 18.,
            ellipsoid_height_m: 30.,
        });
        terminal.vehicles = vec![ObservedVehicle {
            entity: "rover".into(),
            half_extents_m: [0.5; 3],
            start_xz_m: [0., 1.],
            destination_xz_m: [5., 1.],
            observed_tick: Some(417),
            parts: Vec::new(),
            observation_link: None,
        }];
        terminal.first_tick = Some(416);
        terminal.last_tick = Some(417);
        terminal.frames = (416..=417)
            .map(|tick| ObservationFrame {
                tick,
                poses: vec![PoseObservation {
                    entity: "rover".into(),
                    translation_m: [4.9, 0.5, 1.],
                    rotation_xyzw: [0., 0., 0., 1.],
                    velocity_mps: [0.; 3],
                }],
                part_poses: Vec::new(),
            })
            .collect();
        let mut view = waiting;
        assert!(view.update_window(terminal.clone()));
        assert_eq!(view.last_tick, Some(417));
        assert_eq!(view.ground, terminal.ground);

        let mut advancing = terminal.clone();
        advancing.state = ObservationState::Advancing;
        advancing.last_tick = Some(416);
        advancing.frames.pop();
        advancing.vehicles[0].observed_tick = None;
        let mut view = advancing.clone();
        let mut mismatch = terminal.clone();
        mismatch.frames[0].poses[0].translation_m[0] = 4.;
        assert!(!view.update_window(mismatch));
        let mut other_anchor = terminal.clone();
        other_anchor.geographic_anchor = None;
        assert!(!view.update_window(other_anchor));
        let mut other_ground = terminal.clone();
        other_ground.ground.as_mut().unwrap().heights_m[4] = 0.1;
        assert!(!view.update_window(other_ground));
        let mut other_layout = terminal.clone();
        other_layout.vehicles[0].half_extents_m[0] = 1.;
        assert!(!view.update_window(other_layout));
        let mut malformed = terminal.clone();
        malformed.frames[1].poses[0].rotation_xyzw = [0.; 4];
        assert!(!view.update_window(malformed));
        let mut foreign = terminal.clone();
        foreign.run = TaskId::new();
        assert!(!view.update_window(foreign));
        assert_eq!(view.last_tick, Some(416));
        assert_eq!(view.state, ObservationState::Advancing);

        assert!(view.update_window(stopped));
        assert_eq!(view.last_tick, Some(416));
        assert!(view.update_window(terminal));
        assert_eq!(view.vehicles[0].observed_tick, Some(417));
        assert_eq!(view.last_tick, Some(417));
        assert!(!view.update_window(advancing));
    }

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
            meaning: None,
            geographic_anchor: None,
            ground: None,
            vehicles: vec![ObservedVehicle {
                entity: "rover".to_owned(),
                half_extents_m: [0.5; 3],
                start_xz_m: [0.0; 2],
                destination_xz_m: [7.0, 1.0],
                observed_tick: None,
                parts: Vec::new(),
                observation_link: None,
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
        let description = StatusResource::Description(run).to_uri().unwrap();
        assert!(matches!(
            StatusResource::parse(description.as_str()),
            Ok(StatusResource::Description(id)) if id == run
        ));
        assert!(LiveResource::parse(description.as_str()).is_err());
        assert_ne!(description, status);
    }
}
