//! Authorized, revision-bound delivery measures. The authored model supplies the
//! expression, and the native history supplies all event identities.
mod profile;

use super::fetch::Reader;
use crate::api::{
    EventOrigins, InspectTimelineRequest, SourceIdentity,
    metric::{
        ComputeMetricRequest, MetricReceipt, MetricSource, Operation, ResolveMetricRequest,
        ResolvedMetric,
    },
};
use rmcp::{RoleServer, service::RequestContext};
use std::{collections::BTreeSet, time::Duration};
use veoveo_hub_sdk::hosting::{ClientContext as _, ToolError};

const FILE_LIMIT: usize = 128 * 1024;

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("metric definition is incompatible with the supported delivery profile")]
    Unsupported,
    #[error("metric definition is stale. Resolve a reviewed current definition.")]
    Stale,
    #[error(
        "metric definition sources are unavailable. Check the exact revision and current source access."
    )]
    DefinitionUnavailable,
    #[error(
        "native metric evidence is incomplete or unavailable. Select a retained authorized report and point."
    )]
    EvidenceUnavailable,
}

impl From<anyhow::Error> for Failure {
    fn from(_: anyhow::Error) -> Self {
        Self::Unsupported
    }
}

impl From<Failure> for ToolError {
    fn from(error: Failure) -> Self {
        Self::Rejected(error.to_string())
    }
}

type Resolution<T> = std::result::Result<T, Failure>;

async fn resolve_definition(
    definition: SourceIdentity,
    context: &RequestContext<RoleServer>,
    hub: &url::Url,
) -> std::result::Result<ResolvedMetric, ToolError> {
    let reader =
        Reader::new(hub.clone(), context.client()?).map_err(|_| Failure::DefinitionUnavailable)?;
    let logical = definition.clone();
    let resolved = tokio::time::timeout(
        Duration::from_secs(60),
        profile::resolve(definition, move |path: String| {
            let reader = reader.clone();
            let logical = logical.clone();
            async move {
                let source = reader
                    .get_lore(&logical, &path, FILE_LIMIT)
                    .await
                    .map_err(|_| Failure::DefinitionUnavailable)?;
                let sha256 = source.digest();
                let contributor = source.native_lore.ok_or(Failure::DefinitionUnavailable)?;
                let receipt = MetricSource {
                    logical_path: path,
                    contributor,
                    sha256,
                    size: source.bytes.len() as u64,
                };
                Ok((source.bytes, receipt))
            }
        }),
    )
    .await
    .map_err(|_| Failure::DefinitionUnavailable)??;
    Ok(resolved)
}

pub(crate) async fn resolve(
    request: ResolveMetricRequest,
    context: RequestContext<RoleServer>,
    hub: &url::Url,
) -> std::result::Result<ResolvedMetric, ToolError> {
    resolve_definition(request.definition, &context, hub).await
}

pub(crate) async fn compute(
    request: ComputeMetricRequest,
    context: RequestContext<RoleServer>,
    hub: &url::Url,
    live: Option<&super::live::LiveRoutes>,
) -> std::result::Result<MetricReceipt, ToolError> {
    let resolved = resolve_definition(request.definition, &context, hub).await?;
    let operation =
        profile::compile(resolved.measure, &resolved.expression).map_err(Failure::from)?;
    let history = crate::history::inspect(
        InspectTimelineRequest {
            report: request.report,
            trial: None,
            point: request.point.clone(),
            include_event_origins: true,
        },
        context,
        hub,
        live,
    )
    .await
    .map_err(|_| Failure::EvidenceUnavailable)?;
    let event_origins = history.event_origins.ok_or(Failure::EvidenceUnavailable)?;
    if !(event_origins.meaning.event_type.as_str() == "https://veoveo.ai/vocab/Delivery"
        && history.nexus_meaning.as_ref() == Some(&event_origins.meaning)
        && history.report == request.report
        && request
            .point
            .as_ref()
            .is_none_or(|point| point == &history.point)
        && event_origins.sources.last().is_some_and(|source| {
            source.task == event_origins.history_task
                && source.report == request.report
                && source.snapshot == history.snapshot
                && source.snapshot_sha256 == history.snapshot_sha256
        }))
    {
        return Err(Failure::EvidenceUnavailable.into());
    }
    let value = count(operation, &event_origins);
    profile::require_fresh(resolved.stale_after.as_deref(), chrono::Utc::now())?;
    Ok(MetricReceipt {
        resolved,
        operation,
        report: request.report,
        requested_point: request.point,
        point: history.point,
        engine_revision: history.engine_revision,
        event_origins,
        value,
    })
}

pub(crate) fn count(operation: Operation, evidence: &EventOrigins) -> u64 {
    evidence
        .events
        .iter()
        .filter(|event| {
            operation == Operation::AllDistinctEvents || event.origin_task == evidence.history_task
        })
        .map(|event| (&event.origin_task, &event.event_ref, &event.point))
        .collect::<BTreeSet<_>>()
        .len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::SimPermission, mcp::SimMcp};
    use axum::{
        Router,
        extract::{Path, State},
        http::StatusCode,
        response::IntoResponse,
        routing::get,
    };
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    };
    use veoveo_hub_sdk::hosting::{
        Hosted,
        testing::{self, TestMesh},
    };

    #[tokio::test]
    async fn hosted_resolver_checks_logical_pin_contributor_and_current_source_access() {
        veoveo_hub_sdk::tls::install().unwrap();
        let mode = Arc::new(AtomicU8::new(0));
        let mut mesh = TestMesh::bind().await;
        let hub = mesh.base().clone();
        let calls = mesh.register(crate::mcp::AUTHORIZATION.clone());
        mesh.hub_route(Router::new().route(
            "/lore/repositories/{repo}/files/{selector}/{*path}",
            get(|State(mode): State<Arc<AtomicU8>>, Path((repository, selector, path)): Path<(String, String, String)>| async move {
                assert_eq!(repository, "ab".repeat(16));
                assert_eq!(selector, format!("@{}", "cd".repeat(32)));
                let relative = path.strip_prefix("linked/knowledge/").unwrap();
                let Some(bytes) = profile::fixture_file(relative) else {
                    return StatusCode::NOT_FOUND.into_response();
                };
                // Denial, mismatched logical root pin, or missing immutable
                // contributor are all unavailable to the caller.
                let mode = mode.load(Ordering::SeqCst);
                if relative == "mapping.yaml" && mode == 1 {
                    return StatusCode::FORBIDDEN.into_response();
                }
                let revision = if relative == "mapping.yaml" && mode == 2 { "ef".repeat(32) } else { "cd".repeat(32) };
                let location = if relative == "mapping.yaml" && mode == 3 {
                    format!("/lore/repositories/{}/files/main/{relative}", "aa".repeat(16))
                } else {
                    format!("/lore/repositories/{}/files/@{}/actual/{relative}", "aa".repeat(16), "bb".repeat(32))
                };
                ([("lore-revision", revision), ("content-location", location)], bytes).into_response()
            })
        ).with_state(mode.clone()));
        mesh.serve(
            testing::for_domain::<SimMcp>()
                .calls(calls)
                .handler(move || Hosted::new(SimMcp::new(hub.clone(), reqwest::Client::new())))
                .build(),
        );
        let caller = mesh.granting([SimPermission::RunsRead.name()]).start();
        let arguments = json!({"definition":{"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"linked/knowledge/metrics/new-deliveries.md"}});
        let result = caller
            .call("sim", "resolve_metric", arguments.clone())
            .await;
        let resolved: ResolvedMetric =
            serde_json::from_value(result["result"]["structuredContent"].clone())
                .unwrap_or_else(|_| panic!("resolver failed: {result}"));
        assert_eq!(
            resolved.sources.model.logical_path,
            "linked/knowledge/semantic-model.yaml"
        );
        assert_eq!(
            resolved.sources.model.contributor.repository.as_str(),
            "aa".repeat(16)
        );
        assert_eq!(
            resolved.sources.model.contributor.revision.as_str(),
            "bb".repeat(32)
        );
        assert_eq!(
            resolved.sources.model.contributor.path,
            "actual/semantic-model.yaml"
        );
        for no_access in 1..=3 {
            mode.store(no_access, Ordering::SeqCst);
            let failed = caller
                .call("sim", "resolve_metric", arguments.clone())
                .await;
            assert!(
                failed["result"]["isError"] == true || failed["error"].is_object(),
                "{failed}"
            );
            assert!(failed["result"]["structuredContent"].is_null());
            assert!(
                failed
                    .to_string()
                    .contains("metric definition sources are unavailable")
            );
        }
        mode.store(0, Ordering::SeqCst);
        // No native retained Task runtime in this fixture: even a valid source
        // definition cannot fabricate an empty history.
        let failed = caller
            .call(
                "sim",
                "compute_metric",
                json!({
                    "definition": arguments["definition"],
                    "report":"019a5b30-0000-7000-8000-000000000001"
                }),
            )
            .await;
        assert!(failed["result"]["isError"] == true || failed["error"].is_object());
        assert!(failed["result"]["structuredContent"].is_null());
        assert!(
            failed
                .to_string()
                .contains("native metric evidence is incomplete or unavailable")
        );
    }
}
