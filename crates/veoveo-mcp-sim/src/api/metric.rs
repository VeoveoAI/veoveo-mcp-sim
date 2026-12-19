//! The native delivery computation profile and its reproducible read receipt.
use super::{Digest, EventOrigins, GitRevision, SimProvider, SourceIdentity};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_mcp_artifact::contract::ArtifactId;

pub const DELIVERY_RUNTIME: &str = "veoveo-sim-delivery-v1";

/// Resolve an exact caller-readable OKF delivery Metric and its computation.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = ResolvedMetric, name = "resolve_metric")]
pub struct ResolveMetricRequest {
    pub definition: SourceIdentity,
}

/// Compute one pinned delivery metric on a complete verified native selection.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = MetricReceipt, name = "compute_metric")]
pub struct ComputeMetricRequest {
    pub definition: SourceIdentity,
    pub report: ArtifactId,
    #[serde(default)]
    pub point: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Measure {
    NewDeliveries,
    TotalDeliveries,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Operation {
    DistinctOriginEvents,
    AllDistinctEvents,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricSource {
    pub logical_path: String,
    pub contributor: SourceIdentity,
    pub sha256: Digest,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricSources {
    pub index: MetricSource,
    pub metric: MetricSource,
    pub computation: MetricSource,
    pub model: MetricSource,
    pub mapping: MetricSource,
    pub ontology: MetricSource,
    pub executor: MetricSource,
    pub attester: MetricSource,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedMetric {
    pub definition: SourceIdentity,
    pub runtime: String,
    pub dataset: String,
    pub measure: Measure,
    pub expression: String,
    pub unit: String,
    /// Earliest declared OKF freshness deadline, normalized to UTC, or null.
    pub stale_after: Option<String>,
    pub sources: MetricSources,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput,
)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MetricReceipt {
    pub resolved: ResolvedMetric,
    pub operation: Operation,
    pub report: ArtifactId,
    pub requested_point: Option<String>,
    pub point: String,
    pub engine_revision: GitRevision,
    pub event_origins: EventOrigins,
    pub value: u64,
}
