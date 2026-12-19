use super::assembly::PartLayout;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly: Option<AssemblyDescription>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assembly: Option<AssemblyBindings>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssemblyBindings {
    pub observation_link: String,
    pub motors: Vec<MotorBinding>,
    pub observations: Vec<ObservationBinding>,
}

/// A velocity-controlled hinge. The URDF also bounds both speed and effort.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MotorBinding {
    pub slot: u32,
    pub joint: String,
    pub max_velocity_rad_s: f32,
    pub max_effort_nm: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationBinding {
    pub slot: u32,
    pub source: ObservationSource,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ObservationSource {
    Route { measure: VehicleObservation },
    JointAngleRadians { joint: String },
    JointVelocityRadiansPerSecond { joint: String },
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssemblyDescription {
    pub root_link: String,
    pub parts: Vec<PartLayout>,
    pub joints: Vec<AssemblyJoint>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssemblyJoint {
    pub name: String,
    pub parent_link: String,
    pub child_link: String,
    pub kind: AssemblyJointKind,
    pub axis: Option<[f32; 3]>,
    pub limits_rad: Option<[f32; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AssemblyJointKind {
    Fixed,
    Continuous,
    Revolute,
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
