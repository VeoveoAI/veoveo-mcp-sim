//! Shared wire types for live observations and portable pose recordings.
use super::SimProvider;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_types::{ResourceProfile, ResourceProfileSpec, ResourceRouteError, TaskId};

pub const LIVE_RESOURCE_META: &str = "ai.veoveo/sim-live";
pub const NEXUS_FRAME: &str = "local-x-east-y-up-z-south";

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
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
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
