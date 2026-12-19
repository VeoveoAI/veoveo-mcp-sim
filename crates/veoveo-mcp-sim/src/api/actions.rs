//! Native action discovery for an exact run status, retained report and point.
use super::SimProvider;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_hub_sdk::ontology::{ActionResults, ActionSelection};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
#[veoveo_hub_sdk::tool(provider=SimProvider,output=ActionResults,name="run_actions")]
pub struct RunActions(pub ActionSelection);
