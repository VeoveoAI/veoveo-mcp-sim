use super::{Digest, SimProvider};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_types::ResourceUri;

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = VehicleModel, name = "inspect_vehicle")]
pub struct InspectVehicleRequest {
    /// Direct HTTP(S) URL to a model the caller may read.
    pub model_url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = ScenarioVehicles, name = "list_scenario_vehicles")]
pub struct ScenarioVehiclesRequest {
    /// HTTP(S) URL to the Rhai scenario, which names its own model URLs.
    pub scenario_url: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VehicleModel {
    pub sha256: Digest,
    pub descriptor: ModelDescriptor,
    /// Published references scoped to the descriptor or its native package.
    pub skill_uris: Vec<ResourceUri>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioVehicles {
    pub scenario_sha256: Digest,
    pub vehicles: Vec<ScenarioVehicle>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioVehicle {
    pub entity: String,
    pub model: VehicleModel,
    pub effective_properties: Vec<PropertyValue>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PropertyValue {
    pub key: String,
    pub value: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelDescriptor {
    pub abi_version: u32,
    pub name: String,
    pub version: String,
    pub description: String,
    pub controls: Vec<VehicleControl>,
    pub observations: Vec<VehicleObservation>,
    #[serde(default)]
    pub properties: Vec<NumericProperty>,
    #[serde(default)]
    pub documentation: Vec<ModelDocument>,
    #[serde(default)]
    pub skills: Vec<ModelSkillReference>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum ModelSkillReference {
    Published(ResourceUri),
    Relative { path: String },
}

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "camelCase")]
pub enum VehicleControl {
    TractionNewtons,
    YawTorqueNewtonMetres,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "camelCase")]
pub enum VehicleObservation {
    Tick,
    StepSeconds,
    DistanceMetres,
    ForwardMetresPerSecond,
    CruiseMetresPerSecond,
    HeadingErrorRadians,
    YawRadiansPerSecond,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NumericProperty {
    pub slot: u32,
    pub key: String,
    pub name: String,
    pub unit: String,
    pub access: PropertyAccess,
    pub min: f32,
    pub max: f32,
    pub default: f32,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PropertyAccess {
    ReadOnly,
    Tunable,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelDocument {
    pub title: String,
    pub markdown: String,
}
