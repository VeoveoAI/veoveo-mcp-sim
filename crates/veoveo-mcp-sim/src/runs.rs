//! Read-only projection of retained Sim products through the current caller's Artifact access.
use crate::api::{InspectRunRequest, ListRunsRequest, RunCandidate, RunInspection, RunListing};
use rmcp::{RoleServer, service::RequestContext};
use serde_json::Value;
use std::time::Duration;
use tokio::io::AsyncReadExt as _;
use veoveo_hub_sdk::{
    definition::ReadCollection,
    hosting::{ClientContext, ToolError},
};
use veoveo_mcp_artifact::{
    client::ArtifactClient,
    contract::{ArtifactFilter, ArtifactRecord, NamePrefix, ReadArtifacts},
};
use veoveo_types::PageSize;

const REPORT_LIMIT: u64 = 2 * 1024 * 1024;
const PAGE_SIZE: u32 = 30;
const REPORT_FORMAT: &str = "https://veoveo.ai/formats/simulation-run";

fn rejected(message: &'static str) -> ToolError {
    ToolError::Rejected(message.into())
}

/// Metadata is a discovery hint. Platform-filled actingServer is additionally required.
fn candidate(record: &ArtifactRecord) -> Option<RunCandidate> {
    let metadata = record.metadata.as_object();
    if record.provenance.acting_server.as_ref()?.as_str() != "sim"
        || metadata.get("kind")?.as_str()? != "simulation"
        || metadata.get("product")?.as_str()? != "report"
    {
        return None;
    }
    let task = metadata.get("taskId")?.as_str()?;
    let task: uuid::Uuid = task.parse().ok()?;
    if record
        .provenance
        .task
        .as_ref()
        .is_some_and(|origin| origin.as_str() != task.to_string())
    {
        return None;
    }
    let name = record.name.as_str();
    let stem = format!("simulation-{task}-report");
    if name != stem && name != format!("{stem}.json") {
        return None;
    }
    Some(RunCandidate {
        report: record.artifact_id,
        name: name.to_owned(),
        created_at: record.created_at.to_rfc3339(),
        task_id: task.to_string(),
    })
}

/// The native cursor stays bound to Artifact's caller/filter/page-size policy.
pub async fn list(
    request: ListRunsRequest,
    context: RequestContext<RoleServer>,
) -> Result<RunListing, ToolError> {
    let mut read = ReadCollection::new(
        ReadArtifacts {
            filter: Some(ArtifactFilter::NamePrefix(
                NamePrefix::parse("simulation-").expect("Sim report prefix"),
            )),
        },
        PageSize::new(PAGE_SIZE).expect("Sim report page size"),
    );
    if let Some(cursor) = request.cursor {
        if cursor.len() > 8192 {
            return Err(rejected("invalid run listing cursor"));
        }
        read = read.continuing(
            serde_json::from_value(Value::String(cursor))
                .map_err(|_| rejected("invalid run listing cursor"))?,
        );
    }
    let page = context
        .client()?
        .read(read)
        .timeout(Duration::from_secs(30))
        .await
        .map_err(|_| rejected("retained reports are unavailable or not readable by the caller"))?;
    Ok(RunListing {
        reports: page
            .items()
            .iter()
            .filter_map(|entry| candidate(&entry.artifact))
            .collect(),
        next_cursor: page.next_cursor().map(|cursor| cursor.as_str().to_owned()),
    })
}

/// No byte cache carries authority. Every inspection starts a fresh authorized download.
pub async fn inspect(
    request: InspectRunRequest,
    context: RequestContext<RoleServer>,
) -> Result<RunInspection, ToolError> {
    let artifacts = ArtifactClient::new(context.client()?, reqwest::Client::new());
    tokio::time::timeout(Duration::from_secs(30), async {
        let downloaded = artifacts
            .download(request.report)
            .await
            .map_err(|_| rejected("report is unavailable or not readable by the caller"))?;
        let identified = candidate(&downloaded.artifact)
            .ok_or_else(|| rejected("artifact is not a retained Sim report"))?;
        if downloaded
            .artifact
            .size
            .as_ref()
            .is_none_or(|size| size.bytes() > REPORT_LIMIT)
            || downloaded.length.is_some_and(|size| size > REPORT_LIMIT)
        {
            return Err(rejected("report exceeds the inspection limit"));
        }
        let mut bytes = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(REPORT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| rejected("report bytes could not be read"))?;
        if bytes.len() as u64 > REPORT_LIMIT {
            return Err(rejected("report exceeds the inspection limit"));
        }
        let document: Value = serde_json::from_slice(&bytes)
            .map_err(|_| rejected("report does not contain valid JSON"))?;
        let replay_arguments = validate(&document, &identified.task_id)?;
        Ok(RunInspection {
            report: request.report,
            name: identified.name,
            sha256: crate::admission::digest(&bytes),
            document,
            replay_arguments,
        })
    })
    .await
    .map_err(|_| rejected("report inspection timed out"))?
}

fn validate(document: &Value, task: &str) -> Result<crate::api::RunRequest, ToolError> {
    if document["format"] != REPORT_FORMAT
        || document["taskId"] != task
        || !document["inputs"].is_object()
        || !document["executables"].is_object()
        || document["replay"]["tool"] != "sim__run"
    {
        return Err(rejected(
            "report identity or replay binding does not match Sim's format",
        ));
    }
    if !browser_exact(document) {
        return Err(rejected(
            "report contains a number outside the browser's exact integer range",
        ));
    }
    let replay: crate::api::RunRequest =
        serde_json::from_value(document["replay"]["arguments"].clone())
            .map_err(|_| rejected("report replay arguments do not match the run contract"))?;
    if !replay.revision.starts_with('@') || replay.expected_runtime.is_none() {
        return Err(rejected("report lacks pinned replay inputs"));
    }
    crate::api::Revision::try_from(replay.revision[1..].to_owned())
        .map_err(|_| rejected("report lacks pinned replay inputs"))?;
    Ok(replay)
}

fn browser_exact(value: &Value) -> bool {
    const MAX: u64 = 9_007_199_254_740_991;
    match value {
        Value::Number(value) => {
            if let Some(value) = value.as_u64() {
                value <= MAX
            } else if let Some(value) = value.as_i64() {
                value.unsigned_abs() <= MAX
            } else {
                value.as_f64().is_some_and(|value| {
                    value.is_finite() && (value.fract() != 0.0 || value.abs() <= MAX as f64)
                })
            }
        }
        Value::Array(values) => values.iter().all(browser_exact),
        Value::Object(values) => values.values().all(browser_exact),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record() -> ArtifactRecord {
        serde_json::from_value(json!({
            "artifactId":"019a5b30-0000-7000-8000-000000000001", "name":"simulation-019a5b30-0000-7000-8000-000000000002-report.json",
            "mediaType":"application/json", "size":100, "owner":"user@example.com", "labels":[],
            "releaseState":"private", "state":"available", "provenance":{"caller":"user@example.com","actingServer":"sim"},
            "metadata":{"kind":"simulation","product":"report","taskId":"019a5b30-0000-7000-8000-000000000002"},
            "createdAt":"2026-11-23T00:00:00Z"
        })).unwrap()
    }

    #[test]
    fn metadata_cannot_impersonate_the_platform_filled_producer() {
        let mut record = record();
        assert!(candidate(&record).is_some());
        record.provenance.acting_server = None;
        assert!(candidate(&record).is_none());
    }

    #[test]
    fn cancellation_request_production_does_not_require_a_live_task_grant() {
        let record = record();
        assert!(record.provenance.task.is_none());
        assert!(candidate(&record).is_some());
    }

    #[test]
    fn originating_task_must_agree_when_platform_provenance_names_it() {
        let mut record = record();
        record.provenance.task = Some(
            veoveo_hub_sdk::OpaqueTaskId::parse("019a5b30-0000-7000-8000-000000000002").unwrap(),
        );
        assert!(candidate(&record).is_some());
        record.provenance.task = Some(
            veoveo_hub_sdk::OpaqueTaskId::parse("019a5b30-0000-7000-8000-000000000003").unwrap(),
        );
        assert!(candidate(&record).is_none());
    }

    #[test]
    fn report_name_and_original_task_must_agree() {
        let mut record = record();
        record.name =
            veoveo_mcp_artifact::contract::ArtifactName::parse("simulation-other-report.json")
                .unwrap();
        assert!(candidate(&record).is_none());
    }

    fn report(task: &str) -> Value {
        json!({"format":REPORT_FORMAT,"taskId":task,"inputs":{},"executables":{},
        "replay":{"tool":"sim__run","arguments":{
            "repository":"ab".repeat(16),"revision":format!("@{}", "cd".repeat(32)),
            "controller":"019a5b30-0000-7000-8000-000000000001","controllerSha256":"ef".repeat(32),
            "expectedRuntime":{"serverRepository":"ab".repeat(16),"serverRevision":"cd".repeat(32),
                "runtimeImage":"registry.invalid/runtime@sha256:example","workerFilesSha256":{},"python":"3.12.12","packages":{}}
        }}})
    }

    #[test]
    fn inspection_accepts_terminal_failure_and_cancellation_without_inventing_success() {
        for outcome in ["completed", "failed", "cancelled", "interrupted"] {
            let mut report = report("original-task");
            report["physical"] = json!({"mission":{"status":outcome}});
            assert!(validate(&report, "original-task").is_ok());
            assert_eq!(report["physical"]["mission"]["status"], outcome);
        }
    }

    #[test]
    fn replay_and_report_identity_are_checked_before_the_browser_sees_them() {
        let report = report("original-task");
        assert!(validate(&report, "another-task").is_err());
        let mut moving = report.clone();
        moving["replay"]["arguments"]["revision"] = json!("main");
        assert!(validate(&moving, "original-task").is_err());
        let mut unpinned = report;
        unpinned["replay"]["arguments"]["expectedRuntime"] = Value::Null;
        assert!(validate(&unpinned, "original-task").is_err());
    }

    #[test]
    fn exact_quantities_are_strings_and_unsafe_json_integers_are_not_rounded() {
        assert!(browser_exact(
            &json!({"steps":"999999999999999999999999999", "distance":0.123, "actualSteps":4780})
        ));
        assert!(!browser_exact(&json!({"unsafe":9007199254740992_u64})));
        assert!(!browser_exact(&json!({"unsafe":-9007199254740992_i64})));
    }
}
