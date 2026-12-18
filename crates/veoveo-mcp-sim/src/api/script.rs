use super::SimProvider;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_hub_sdk::rhai::{RhaiContext, ScriptValidation};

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
