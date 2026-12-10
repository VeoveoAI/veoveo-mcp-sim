use super::SimProvider;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[veoveo_types::resource_address(routes(super::live::LiveAddresses), schema = derived, wire, parse = borrowed, display)]
pub enum ScriptResource {
    #[resource(template = "sim://rhai/scenario")]
    Context,
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider = SimProvider, address_type = ScriptResource, content = RhaiContext,
    address = ScriptResource::Context)]
pub struct ReadScriptContext;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = ScriptValidation, name = "validate_scenario_script")]
pub struct ValidateScript {
    pub script: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RhaiContext {
    pub convention: String,
    pub context: String,
    pub entry_points: Vec<EntryPoint>,
    pub module_imports: String,
    pub effects: Vec<Effect>,
    pub bindings: serde_json::Value,
    pub validation_tool: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EntryPoint {
    pub name: String,
    pub parameters: Vec<String>,
    pub result: String,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Effect {
    pub phase: String,
    pub operation: String,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptValidation {
    pub valid: bool,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Diagnostic {
    pub phase: String,
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}
