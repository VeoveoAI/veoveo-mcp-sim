//! Read-only projection of retained Sim products through the current caller's Artifact access.
use crate::{
    api::{
        Digest, InspectRunRequest, ListRunsRequest, NexusRunRelation, NexusRunSummary,
        RunCandidate, RunExecution, RunInspection, RunListing,
        live::ForkFailure,
        replay::{MAX_TICK, ReplayObservation, valid_entity},
    },
    history::{EvidenceFailure, inspection_rejection},
    relationships::{NexusForkOrigin, ParentRun},
};
use axionomy_studio_api::PointId;
use rmcp::{RoleServer, service::RequestContext};
use serde::Deserialize as _;
use serde_json::Value;
use std::{collections::BTreeSet, future::Future, sync::Arc, time::Duration};
use tokio::io::AsyncReadExt as _;
use veoveo_hub_sdk::{
    definition::ReadCollection,
    hosting::{ClientContext, ToolError},
};
use veoveo_mcp_artifact::{
    client::{ArtifactClient, ArtifactClientError},
    contract::{
        ArtifactFilter, ArtifactId, ArtifactRecord, ArtifactState, MediaType, ReadArtifact,
        ReadArtifacts,
    },
};
use veoveo_types::PageSize;

const REPORT_LIMIT: u64 = 2 * 1024 * 1024;
const PAGE_SIZE: u32 = 30;
const REPORT_FORMAT: &str = "https://veoveo.ai/formats/simulation-run";

fn rejected(message: &'static str) -> ToolError {
    ToolError::Rejected(message.into())
}

#[derive(Debug, PartialEq, Eq)]
struct ReportReadFailure {
    class: &'static str,
    http_status: Option<u16>,
    rpc_code: Option<i32>,
}

impl ReportReadFailure {
    fn class(class: &'static str) -> Self {
        Self {
            class,
            http_status: None,
            rpc_code: None,
        }
    }
}

fn report_download_failure(error: &ArtifactClientError) -> ReportReadFailure {
    use veoveo_hub_sdk::client::CallError;
    match error {
        ArtifactClientError::Storage { status, .. } => ReportReadFailure {
            class: "object_storage",
            http_status: *status,
            rpc_code: None,
        },
        ArtifactClientError::Call(CallError::Rejected { code, .. }) => ReportReadFailure {
            class: "rpc_rejection",
            http_status: None,
            rpc_code: Some(*code),
        },
        ArtifactClientError::Call(CallError::Refused { .. } | CallError::NoCallerBearer) => {
            ReportReadFailure::class("credential_acquisition")
        }
        ArtifactClientError::Call(CallError::Timeout(_)) => {
            ReportReadFailure::class("request_timeout")
        }
        ArtifactClientError::Call(CallError::Transport(_)) => {
            ReportReadFailure::class("rpc_transport")
        }
        ArtifactClientError::Call(_) => ReportReadFailure::class("artifact_call"),
        ArtifactClientError::Protocol(_) => ReportReadFailure::class("artifact_protocol"),
        ArtifactClientError::Body(_) => ReportReadFailure::class("body_io"),
        ArtifactClientError::SizeMismatch { .. } | ArtifactClientError::TooLarge { .. } => {
            ReportReadFailure::class("artifact_size")
        }
        ArtifactClientError::UploadFailed { .. } => ReportReadFailure::class("artifact_state"),
    }
}

fn report_read_failed(operation: &'static str, failure: ReportReadFailure) {
    tracing::warn!(
        operation,
        failure_class = failure.class,
        http_status = failure.http_status,
        rpc_code = failure.rpc_code,
        "Sim report inspection failed"
    );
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
        scenario: metadata
            .get("scenarioName")
            .or_else(|| metadata.get("scenario"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                metadata
                    .get("mission")
                    .and_then(Value::as_str)
                    .unwrap_or("Simulation")
            })
            .to_owned(),
        outcome: metadata
            .get("outcome")
            .and_then(Value::as_str)
            .map(str::to_owned),
        participant: metadata
            .get("participant")
            .or_else(|| metadata.get("robot"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        details_unavailable: false,
        recording_available: false,
        recording_trial: None,
        source: None,
        nexus_relation: None,
        nexus_summary: None,
    })
}

fn candidate_for_parent(
    record: &ArtifactRecord,
    parent: Option<&crate::relationships::ParentRun>,
) -> Option<RunCandidate> {
    if parent.is_some_and(|parent| {
        record.artifact_id == parent.artifact
            || !record
                .provenance
                .derived_from
                .iter()
                .any(|id| *id == parent.artifact)
    }) {
        return None;
    }
    candidate(record)
}

/// Use an explicit retained selection or actual initialized learner binding, never inventory guesses.
pub(crate) fn participant(document: &Value) -> Option<String> {
    if let Some(name) = document
        .pointer("/selection/robot/name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty() && name.len() <= 128)
    {
        return Some(name.to_owned());
    }
    if let Some(participants) = document
        .pointer("/selection/participants")
        .and_then(Value::as_object)
        && participants.len() == 2
    {
        let name = |team: &str| {
            participants
                .get(team)?
                .get("name")?
                .as_str()
                .filter(|name| {
                    !name.trim().is_empty()
                        && name.len() <= 128
                        && !name.chars().any(char::is_control)
                })
        };
        if let (Some(red), Some(blue)) = (name("red"), name("blue")) {
            return Some(format!("Red: {red} · Blue: {blue}"));
        }
    }
    let native = document.pointer("/physical/mission/trainingInputs")?;
    if native["physicsBackend"] != "newton_mujoco_warp"
        || native["terrain"] != "native_registered_flat_plane"
        || native["projectUsdSceneConsumed"] != false
    {
        return None;
    }
    let digest = native["robotUrdfSha256"].as_str()?;
    crate::api::Digest::try_from(digest.to_owned()).ok()?;
    let matched = document
        .pointer("/inputs/files")?
        .as_array()?
        .iter()
        .filter(|file| {
            file["sha256"].as_str() == Some(digest)
                && file["logicalPath"]
                    .as_str()
                    .is_some_and(|path| path.ends_with(".urdf"))
        })
        .count();
    if matched != 1 {
        return None;
    }
    let task = native["nativeTask"].as_str()?;
    let suffix = task.strip_prefix("RobotLab-Isaac-Velocity-Flat-")?;
    let (name, version) = suffix.rsplit_once("-v")?;
    if name.is_empty()
        || name.len() > 128
        || version.is_empty()
        || !version.bytes().all(|byte| byte.is_ascii_digit())
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return None;
    }
    Some(name.replace('-', " "))
}

async fn authorize_model<F, Fut>(
    model: &crate::api::ModelRunSource,
    read: F,
) -> Result<(), ToolError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = anyhow::Result<Vec<u8>>>,
{
    if crate::admission::safe_relative(&model.path).is_err()
        || !model.path.to_ascii_lowercase().ends_with(".urdf")
    {
        return Err(rejected(
            "selected model source is unavailable or not readable by the caller",
        ));
    }
    let result = tokio::time::timeout(Duration::from_secs(10), read()).await;
    let valid = result
        .ok()
        .and_then(Result::ok)
        .is_some_and(|bytes| crate::admission::digest(&bytes) == model.sha256);
    if valid {
        Ok(())
    } else {
        Err(rejected(
            "selected model source is unavailable or not readable by the caller",
        ))
    }
}

fn model_matches(document: &Value, model: &crate::api::ModelRunSource) -> bool {
    let Ok(inputs) = serde_json::from_value::<crate::admission::Inputs>(document["inputs"].clone())
    else {
        return false;
    };
    let selection = &document["selection"];
    let assets = [
        selection.pointer("/robot/asset"),
        selection.pointer("/participants/red/asset"),
        selection.pointer("/participants/blue/asset"),
    ];
    assets.into_iter().flatten().any(|asset| {
        serde_json::from_value::<crate::admission::InputFile>(asset.clone()).is_ok_and(|asset| {
            asset.source.repository == model.repository
                && asset.source.revision == model.revision
                && asset.source_path == model.path
                && asset.sha256 == model.sha256
                && inputs.files.contains(&asset)
        })
    })
}

/// The native cursor stays bound to Artifact's caller/filter/page-size policy.
pub async fn list(
    request: ListRunsRequest,
    context: RequestContext<RoleServer>,
    reader: Option<crate::admission::Reader>,
) -> Result<RunListing, ToolError> {
    let client = context.client()?;
    let artifacts = ArtifactClient::new(client.clone(), reqwest::Client::new());
    // This occurs before collection paging, and is repeated on every page.
    let parent = if let Some(id) = request.parent_report {
        Some(
            tokio::time::timeout(Duration::from_secs(10), inspect_report(id, &artifacts))
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or_else(|| {
                    rejected("selected parent report is unavailable or not readable by the caller")
                })?,
        )
    } else {
        None
    };
    let binding = parent.as_ref().map(|parent| ParentRun {
        artifact: parent.report,
        sha256: parent.sha256.clone(),
    });
    let model = request.model;
    if let Some(model) = &model {
        let reader = reader.as_ref().ok_or_else(|| {
            rejected("selected model source is unavailable or not readable by the caller")
        })?;
        authorize_model(model, || reader.model_runs_source(model)).await?;
    }
    let mut read = ReadCollection::new(
        ReadArtifacts {
            filter: Some(ArtifactFilter::MediaType(
                MediaType::parse("application/json").expect("Sim report media type"),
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
    let page = client
        .read(read)
        .timeout(Duration::from_secs(10))
        .await
        .map_err(|_| rejected("retained reports are unavailable or not readable by the caller"))?;
    let mut reports: Vec<_> = page
        .items()
        .iter()
        .filter_map(|entry| candidate_for_parent(&entry.artifact, binding.as_ref()))
        .collect();
    if parent.is_some() || model.is_some() {
        let reports = filtered_reports(
            reports,
            parent.as_ref(),
            move |document| {
                binding
                    .as_ref()
                    .is_none_or(|parent| crate::relationships::derived_from(document, parent))
                    && model
                        .as_ref()
                        .is_none_or(|model| model_matches(document, model))
            },
            Duration::from_secs(20),
            |id| {
                let artifacts = artifacts.clone();
                async move { inspect_report(id, &artifacts).await }
            },
            |document| {
                let artifacts = artifacts.clone();
                async move { current_recording_access(&document, &artifacts).await }
            },
        )
        .await?;
        return Ok(RunListing {
            reports,
            next_cursor: page.next_cursor().map(|cursor| cursor.as_str().to_owned()),
        });
    }
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    let mut reads = tokio::task::JoinSet::new();
    for (index, report) in reports.iter_mut().enumerate() {
        report.details_unavailable = true;
        let artifacts = artifacts.clone();
        let slots = slots.clone();
        let id = report.report;
        reads.spawn(async move {
            let _permit = slots.acquire_owned().await.expect("local read semaphore");
            let inspected = inspect_report(id, &artifacts).await;
            let recording = if let Ok(report) = &inspected {
                current_recording_access(&report.document, &artifacts).await
            } else {
                None
            };
            (index, inspected, recording)
        });
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !reads.is_empty() {
        let Ok(Some(Ok((index, Ok(inspection), recording)))) =
            tokio::time::timeout_at(deadline, reads.join_next()).await
        else {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            continue;
        };
        let report = &mut reports[index];
        enrich_candidate(report, &inspection, false);
        report.recording_available = recording.is_some();
        report.recording_trial = recording.and_then(|access| access.trial);
    }
    // Dropping JoinSet cancels pending HTTP reads; it never carries authority beyond this request.
    drop(reads);
    Ok(RunListing {
        reports,
        next_cursor: page.next_cursor().map(|cursor| cursor.as_str().to_owned()),
    })
}

/// A pre-worker cancellation records the actual Task stop, never an invented mission.
pub(crate) fn retained_outcome(report: &Value) -> Option<&str> {
    report
        .pointer("/physical/mission/status")
        .and_then(Value::as_str)
        .or_else(|| {
            crate::api::live::BackgroundFailure::from_report(report)
                .is_some()
                .then_some("failed")
        })
        .or_else(|| {
            (report["physical"].is_null()
                && report["sourcePlan"].is_object()
                && report["workerDispatchAttempted"] == false
                && report["prePhysicsOutcome"] == "cancelled")
                .then_some("cancelled")
        })
}

fn enrich_candidate(report: &mut RunCandidate, inspection: &RunInspection, retained_title: bool) {
    report.source = inspection.replay_arguments.as_ref().and_then(|replay| {
        let scenario = recorded_scenario_path(&inspection.document)?;
        let revision =
            serde_json::from_value(inspection.document["inputs"]["project"]["revision"].clone())
                .ok()?;
        Some(crate::api::SourceRunIdentity {
            repository: replay.repository.clone(),
            revision,
            scenario: scenario.to_owned(),
        })
    });
    if inspection.document["backend"] == "nexus" {
        report.scenario = "Nexus simulation".to_owned();
    }
    report.nexus_summary = retained_nexus_summary(&inspection.document);
    report.outcome = Some(
        retained_outcome(&inspection.document)
            .unwrap_or("infrastructure_failed")
            .to_owned(),
    );
    if let Some(path) = inspection
        .document
        .pointer("/replay/arguments/scenario")
        .and_then(Value::as_str)
    {
        report.scenario = path.to_owned();
    }
    if retained_title
        && let Some(title) = inspection
            .document
            .pointer("/selection/missionName")
            .and_then(Value::as_str)
            .filter(|title| {
                !title.trim().is_empty()
                    && title.len() <= 128
                    && !title.chars().any(char::is_control)
            })
    {
        report.scenario = title.to_owned();
    }
    report.details_unavailable = false;
    report.participant = participant(&inspection.document).or_else(|| report.participant.take());
}

fn retained_nexus_summary(document: &Value) -> Option<NexusRunSummary> {
    if document["backend"] != "nexus" {
        return None;
    }
    let execution = RunExecution::deserialize(&document["execution"]).ok();
    let mission = &document["physical"]["mission"];
    let last_tick = u32::deserialize(&mission["lastTick"])
        .ok()
        .filter(|tick| *tick <= MAX_TICK);
    let fork_tick = NexusForkOrigin::deserialize(&document["forkOrigin"])
        .ok()
        .filter(|origin| {
            origin.tick <= MAX_TICK
                && last_tick.is_none_or(|last| origin.tick <= last)
                && origin.point.parse::<PointId>().is_ok_and(|point| {
                    point.to_string() == origin.point
                        && point.point().step <= crate::history::MAX_STEPS
                })
        })
        .map(|origin| origin.tick);
    let observation_count = last_tick.and_then(|last| measured_observation_count(mission, last));
    let fork_failure = ForkFailure::from_report(document);
    let scenario_sha256 = Digest::deserialize(&document["inputDigests"]["scenario"]).ok();
    (execution.is_some()
        || fork_tick.is_some()
        || last_tick.is_some()
        || fork_failure.is_some()
        || scenario_sha256.is_some())
    .then_some(NexusRunSummary {
        execution,
        fork_tick,
        last_tick,
        observation_count,
        event_label: document["inputDigests"]["world"]["label"]
            .as_str()
            .filter(|label| !label.is_empty() && label.len() <= 96)
            .map(str::to_owned),
        fork_failure,
        scenario_sha256,
    })
}

fn measured_observation_count(mission: &Value, last_tick: u32) -> Option<u8> {
    let observations = mission["observations"].as_array()?;
    let count = u8::try_from(observations.len())
        .ok()
        .filter(|count| *count <= 4)?;
    let mut delivered = BTreeSet::new();
    for delivery in observations {
        let delivery = ReplayObservation::deserialize(delivery).ok()?;
        if !valid_entity(&delivery.entity)
            || !(1..=last_tick).contains(&delivery.tick)
            || delivery.event != format!("observation/{}", delivery.entity)
            || !delivered.insert(delivery.entity)
        {
            return None;
        }
    }
    Some(count)
}

fn retained_nexus_relation(child: &Value, parent: &Value) -> Option<NexusRunRelation> {
    if child["backend"] != "nexus"
        || parent["backend"] != "nexus"
        || !child["inputDigests"].is_object()
        || child["inputDigests"] != parent["inputDigests"]
    {
        return None;
    }
    let Some(fork) = child.get("forkOrigin") else {
        return Some(NexusRunRelation::Rerun);
    };
    let fork: NexusForkOrigin = serde_json::from_value(fork.clone()).ok()?;
    let point: PointId = fork.point.parse().ok()?;
    let mission = &parent["physical"]["mission"];
    if parent["taskId"].as_str()? != fork.parent_task.to_string()
        || point.to_string() != fork.point
        || point.point().step > crate::history::MAX_STEPS
        || u64::from(fork.tick) >= mission["lastTick"].as_u64()?
        || parent_point_tick(mission, point, &fork.point)? != u64::from(fork.tick)
    {
        return None;
    }
    Some(NexusRunRelation::Fork {
        parent_point: fork.point,
        parent_tick: fork.tick,
    })
}

fn parent_point_tick(mission: &Value, point: PointId, canonical: &str) -> Option<u64> {
    if point.point().step == 0 {
        if let Some(head) = mission.get("point") {
            let head: axionomy_store::Point = serde_json::from_value(head.clone()).ok()?;
            if head.step == 0 && head != point.point() {
                return None;
            }
        }
        // The trusted fork writer checked the root in the native snapshot.
        // The report need not repeat that root when its recorded head is later.
        return Some(0);
    }
    mission["observations"]
        .as_array()?
        .iter()
        .find_map(|fact| {
            let saved: axionomy_store::Point =
                serde_json::from_value(fact["point"].clone()).ok()?;
            (saved == point.point())
                .then_some(fact["tick"].as_u64())
                .flatten()
        })
        .or_else(|| {
            mission["nativeMoves"].as_array()?.iter().find_map(|fact| {
                (fact["point"].as_str()? == canonical)
                    .then_some(fact["effectiveTick"].as_u64())
                    .flatten()
            })
        })
}

/// Required report ancestry completes before optional camera discovery. Both
/// phases share one deadline; only the required phase may refuse the whole page.
#[cfg(test)]
async fn derived_reports<F, Fut, M, Media>(
    reports: Vec<RunCandidate>,
    parent: crate::relationships::ParentRun,
    budget: Duration,
    read: F,
    recording: M,
) -> Result<Vec<RunCandidate>, ToolError>
where
    F: Fn(ArtifactId) -> Fut,
    Fut: Future<Output = Result<RunInspection, ToolError>> + Send + 'static,
    M: Fn(Value) -> Media,
    Media: Future<Output = Option<RecordingAccess>> + Send + 'static,
{
    filtered_reports(
        reports,
        None,
        move |document| crate::relationships::derived_from(document, &parent),
        budget,
        read,
        recording,
    )
    .await
}

async fn filtered_reports<F, Fut, M, Media, P>(
    mut reports: Vec<RunCandidate>,
    parent: Option<&RunInspection>,
    matches: P,
    budget: Duration,
    read: F,
    recording: M,
) -> Result<Vec<RunCandidate>, ToolError>
where
    P: Fn(&Value) -> bool,
    F: Fn(ArtifactId) -> Fut,
    Fut: Future<Output = Result<RunInspection, ToolError>> + Send + 'static,
    M: Fn(Value) -> Media,
    Media: Future<Output = Option<RecordingAccess>> + Send + 'static,
{
    let deadline = tokio::time::Instant::now() + budget;
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    let mut reads = tokio::task::JoinSet::new();
    for (index, report) in reports.iter().enumerate() {
        let future = read(report.report);
        let slots = slots.clone();
        reads.spawn(async move {
            let _permit = slots.acquire_owned().await.expect("local read semaphore");
            (index, future.await)
        });
    }
    let mut confirmed = BTreeSet::new();
    let mut media = Vec::new();
    while !reads.is_empty() {
        let Ok(Some(Ok((index, Ok(inspection))))) =
            tokio::time::timeout_at(deadline, reads.join_next()).await
        else {
            return Err(rejected(
                "retained reports are unavailable or not readable by the caller",
            ));
        };
        if inspection.report != reports[index].report {
            return Err(rejected(
                "retained reports are unavailable or not readable by the caller",
            ));
        }
        if !matches(&inspection.document) {
            continue;
        }
        enrich_candidate(&mut reports[index], &inspection, true);
        if let Some(parent) = parent {
            reports[index].nexus_relation =
                retained_nexus_relation(&inspection.document, &parent.document);
        }
        confirmed.insert(reports[index].report);
        // Only the fields used by recording_access survive into optional checks.
        // Native trial validation remains in that function; no frame map is read.
        let mission = &inspection.document["physical"]["mission"];
        let trials = mission["trials"].as_array().map(|trials| {
            trials
                .iter()
                .map(|trial| serde_json::json!({"trialId":trial["trialId"]}))
                .collect::<Vec<_>>()
        });
        let mut subject = serde_json::json!({"outputs":inspection.document["outputs"]});
        if let Some(trials) = trials {
            subject["physical"] = serde_json::json!({"mission":{
                "trials":trials,"semanticSnapshotVisibility":mission["semanticSnapshotVisibility"]}});
        }
        media.push((index, subject));
    }
    // Dropping either JoinSet cancels its owned HTTP futures at this same bound.
    drop(reads);
    let mut cameras = tokio::task::JoinSet::new();
    for (index, subject) in media {
        let future = recording(subject);
        let slots = slots.clone();
        cameras.spawn(async move {
            let _permit = slots.acquire_owned().await.expect("local media semaphore");
            (index, future.await)
        });
    }
    while !cameras.is_empty() {
        let Ok(Some(Ok((index, access)))) =
            tokio::time::timeout_at(deadline, cameras.join_next()).await
        else {
            break;
        };
        reports[index].recording_available = access.is_some();
        reports[index].recording_trial = access.and_then(|access| access.trial);
    }
    drop(cameras);
    reports.retain(|report| confirmed.contains(&report.report));
    Ok(reports)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RecordingAccess {
    pub(crate) trial: Option<String>,
}

async fn recording_member_access(
    artifacts: &ArtifactClient,
    id: ArtifactId,
) -> Result<(), EvidenceFailure> {
    let entry = artifacts
        .calls()
        .read(ReadArtifact { artifact: id })
        .timeout(Duration::from_secs(5))
        .await
        .map_err(|error| EvidenceFailure::call(&error))?;
    EvidenceFailure::member_size(&entry.artifact, id).map(|_| ())
}

async fn recording_member_readable(artifacts: &ArtifactClient, id: ArtifactId) -> bool {
    recording_member_access(artifacts, id).await.is_ok()
}

pub(crate) async fn current_recording_access(
    document: &Value,
    artifacts: &ArtifactClient,
) -> Option<RecordingAccess> {
    recording_access(document, |id| recording_member_readable(artifacts, id)).await
}

/// Report references do not grant their members. Re-run this on every listing.
async fn recording_access<F, Fut>(document: &Value, mut readable: F) -> Option<RecordingAccess>
where
    F: FnMut(ArtifactId) -> Fut,
    Fut: Future<Output = bool>,
{
    let parse = |output: &Value, field: &str| {
        output
            .pointer(field)
            .cloned()
            .and_then(|value| serde_json::from_value::<ArtifactId>(value).ok())
    };
    let mut outputs = Vec::new();
    match crate::history::trial_index(document, None) {
        Ok(Some(_)) => {
            for index in 0..4 {
                if let Ok(output) =
                    crate::playback::media_outputs(document, Some(&format!("trial-{index:04}")))
                {
                    outputs.push((Some(format!("trial-{index:04}")), output))
                }
            }
        }
        Ok(None) => outputs.push((None, &document["outputs"])),
        Err(_) => return None,
    }
    for (trial, output) in outputs {
        let (Some(video), Some(map)) = (
            parse(output, "/video/artifact"),
            parse(output, "/frameTimeMap/artifact"),
        ) else {
            continue;
        };
        if video == map {
            continue;
        }
        let (video, map) = tokio::join!(readable(video), readable(map));
        if video && map {
            return Some(RecordingAccess { trial });
        }
    }
    None
}

/// Media preference applies only to implicit paired review. Named trials and
/// native points keep the existing native selector and perform no sibling probe.
pub(crate) async fn review_trial<F, Fut>(
    document: &Value,
    requested: Option<&str>,
    point: Option<&str>,
    readable: F,
) -> Result<Option<String>, ToolError>
where
    F: FnMut(ArtifactId) -> Fut,
    Fut: Future<Output = bool>,
{
    let index = crate::history::trial_index(document, requested)?;
    if index.is_some()
        && requested.is_none()
        && point.is_none()
        && let Some(access) = recording_access(document, readable).await
    {
        return Ok(access.trial);
    }
    Ok(index.map(|index| format!("trial-{index:04}")))
}

pub(crate) async fn current_review_trial(
    document: &Value,
    requested: Option<&str>,
    point: Option<&str>,
    artifacts: &ArtifactClient,
) -> Result<Option<String>, ToolError> {
    review_trial(document, requested, point, |id| {
        recording_member_readable(artifacts, id)
    })
    .await
}

/// No byte cache carries authority. Every inspection starts a fresh authorized download.
pub async fn inspect(
    request: InspectRunRequest,
    context: RequestContext<RoleServer>,
) -> Result<RunInspection, ToolError> {
    let artifacts = ArtifactClient::new(context.client()?, reqwest::Client::new());
    let mut report = inspect_report(request.report, &artifacts).await?;
    report.recording_geographic =
        crate::nexus::recording_geography::authorized(&report, &artifacts).await;
    Ok(report)
}

pub(crate) async fn inspect_report(
    report: veoveo_mcp_artifact::contract::ArtifactId,
    artifacts: &ArtifactClient,
) -> Result<RunInspection, ToolError> {
    read_report(report, artifacts, |_| false)
        .await
        .map(|read| read.inspection)
        .map_err(inspection_rejection)
}

pub(crate) async fn inspect_child_report(
    report: ArtifactId,
    artifacts: &ArtifactClient,
) -> Result<RunInspection, ToolError> {
    read_report(report, artifacts, |_| true)
        .await
        .map(|read| read.inspection)
        .map_err(inspection_rejection)
}

pub(crate) struct ReportRead {
    pub inspection: RunInspection,
    pub bytes: u64,
    // The display report may omit an optional recording, but required run
    // evidence must know whether its access check actually completed.
    pub recording_failure: Option<EvidenceFailure>,
}

pub(crate) async fn inspect_history_report_receipt(
    report: ArtifactId,
    artifacts: &ArtifactClient,
) -> Result<ReportRead, ToolError> {
    read_report(report, artifacts, |document| {
        !document["forkOrigin"].is_null()
    })
    .await
}

fn require_native_parent(record: &ArtifactRecord, document: &Value) -> Result<(), ToolError> {
    let failure = || rejected("the retained report has no matching native parent");
    let parent: crate::relationships::ParentRun =
        serde_json::from_value(document["parentReport"].clone()).map_err(|_| failure())?;
    candidate_for_parent(record, Some(&parent)).ok_or_else(failure)?;
    Ok(())
}

async fn read_report(
    report: ArtifactId,
    artifacts: &ArtifactClient,
    require_parent: impl FnOnce(&Value) -> bool + Send,
) -> Result<ReportRead, ToolError> {
    tokio::time::timeout(Duration::from_secs(30), async {
        let downloaded = artifacts
            .download(report)
            .await
            .inspect_err(|error| report_read_failed("download", report_download_failure(error)))
            .map_err(|error| {
                EvidenceFailure::artifact(&error)
                    .tool("report is unavailable or not readable by the caller")
            })?;
        let length = EvidenceFailure::member_size(&downloaded.artifact, report)
            .map_err(|failure| failure.tool("report member metadata differs"))?;
        let identified = candidate(&downloaded.artifact)
            .ok_or_else(|| rejected("artifact is not a retained Sim report"))?;
        if length == 0 || length > REPORT_LIMIT {
            return Err(rejected("report exceeds the inspection limit"));
        }
        if downloaded.artifact.media_type.as_str() != "application/json" {
            return Err(rejected("report member metadata differs"));
        }
        if downloaded.length.is_some_and(|size| size != length) {
            return Err(EvidenceFailure::Indeterminate.tool("report member length differs"));
        }
        let mut bytes = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(REPORT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .inspect_err(|_| report_read_failed("body", ReportReadFailure::class("body_io")))
            .map_err(|_| EvidenceFailure::Indeterminate.tool("report bytes could not be read"))?;
        if bytes.len() as u64 != length {
            return Err(EvidenceFailure::Indeterminate.tool("report member length differs"));
        }
        let mut document: Value = serde_json::from_slice(&bytes)
            .inspect_err(|_| {
                report_read_failed("decode", ReportReadFailure::class("response_validation"))
            })
            .map_err(|_| {
                EvidenceFailure::Indeterminate.tool("report does not contain valid JSON")
            })?;
        if require_parent(&document) {
            require_native_parent(&downloaded.artifact, &document)?;
        }
        let (replay_arguments, pose_recording, recording_failure) =
            if document["backend"] == "nexus" {
                let (recording, failure) =
                    authorize_nexus_recording(&mut document, &identified.task_id, |id| {
                        recording_member_access(artifacts, id)
                    })
                    .await?;
                (None, recording, failure)
            } else {
                let mut replay = validate(&document, &identified.task_id).inspect_err(|_| {
                    report_read_failed("binding", ReportReadFailure::class("report_contract"))
                })?;
                replay.parent_report = Some(report);
                (Some(replay), None, None)
            };
        Ok(ReportRead {
            bytes: length,
            recording_failure,
            inspection: RunInspection {
                review_uri: None,
                report,
                name: identified.name,
                created_at: identified.created_at,
                sha256: crate::admission::digest(&bytes),
                document,
                replay_arguments,
                pose_recording,
                recording_geographic: false,
                task_input_reuse: None,
            },
        })
    })
    .await
    .map_err(|_| {
        report_read_failed("deadline", ReportReadFailure::class("inspection_timeout"));
        EvidenceFailure::Indeterminate.tool("report inspection timed out")
    })?
}

async fn authorize_nexus_recording<F, Fut>(
    document: &mut Value,
    task: &str,
    readable: F,
) -> Result<(Option<ArtifactId>, Option<EvidenceFailure>), ToolError>
where
    F: FnOnce(ArtifactId) -> Fut,
    Fut: Future<Output = Result<(), EvidenceFailure>>,
{
    let Some(id) = inspect_nexus_report(document, task)? else {
        return Ok((None, None));
    };
    let Err(failure) = readable(id).await else {
        return Ok((Some(id), None));
    };
    if let Some(recording) = document
        .pointer_mut("/outputs/recording")
        .and_then(Value::as_object_mut)
    {
        recording.remove("artifact");
    }
    Ok((None, Some(failure)))
}

fn inspect_nexus_report(document: &Value, task: &str) -> Result<Option<ArtifactId>, ToolError> {
    let invalid = || rejected("report identity or recording binding does not match the Nexus run");
    let task_id = veoveo_types::TaskId::parse(task).map_err(|_| invalid())?;
    if document["format"] != REPORT_FORMAT
        || document["taskId"] != task
        || document["invocationId"].as_str()
            != Some(task_id.as_uuid().hyphenated().to_string().as_str())
        || document["nexusStopped"] != true
        || !document["outputs"].is_object()
        || !browser_exact(document)
    {
        return Err(invalid());
    }
    let Some(recording) = document.pointer("/outputs/recording") else {
        return Ok(None);
    };
    serde_json::from_value::<crate::api::Digest>(recording["sha256"].clone())
        .map_err(|_| invalid())?;
    recording["size"]
        .as_u64()
        .filter(|size| (1..=crate::api::replay::MAX_RECORDING_BYTES as u64).contains(size))
        .ok_or_else(invalid)?;
    serde_json::from_value(recording["artifact"].clone())
        .map(Some)
        .map_err(|_| invalid())
}

pub(crate) async fn read_nexus_recording(
    report: &RunInspection,
    artifacts: &ArtifactClient,
) -> anyhow::Result<Vec<u8>> {
    use crate::api::{Digest, replay::MAX_RECORDING_BYTES};
    use anyhow::{Context as _, ensure};

    let artifact = report
        .pose_recording
        .context("the recording is unavailable")?;
    let run = veoveo_types::TaskId::parse(
        report.document["taskId"]
            .as_str()
            .context("missing run ID")?,
    )?;
    let expected = &report.document["outputs"]["recording"];
    ensure!(
        expected["artifact"].as_str() == Some(artifact.to_string().as_str()),
        "the retained recording identity disagrees"
    );
    let length = expected["size"]
        .as_u64()
        .filter(|size| (1..=MAX_RECORDING_BYTES as u64).contains(size))
        .context("invalid retained recording size")?;
    let hash: Digest = serde_json::from_value(expected["sha256"].clone())?;
    tokio::time::timeout(Duration::from_secs(30), async {
        let download = artifacts
            .download(artifact)
            .await
            .map_err(|error| EvidenceFailure::artifact(&error))
            .context("the recording is unavailable")?;
        EvidenceFailure::member_size(&download.artifact, artifact)?;
        ensure!(
            matches_recording_member(&download.artifact, artifact, run, length),
            "the retained recording member disagrees"
        );
        if download.length.is_some_and(|reported| reported != length) {
            return Err(EvidenceFailure::Indeterminate).context("the recording length differs");
        }
        let mut bytes = Vec::new();
        download
            .body
            .into_reader()
            .take(length + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| EvidenceFailure::Indeterminate)
            .context("the retained recording bytes are unavailable")?;
        if bytes.len() as u64 != length {
            return Err(EvidenceFailure::Indeterminate).context("the recording length differs");
        }
        ensure!(
            crate::admission::digest(&bytes) == hash,
            "the retained recording bytes disagree"
        );
        Ok(bytes)
    })
    .await
    .map_err(|_| EvidenceFailure::Indeterminate)
    .context("reading the retained recording timed out")?
}

/// The native producer and member identity common to full and ranged reads.
pub(crate) fn matches_recording_member(
    record: &ArtifactRecord,
    artifact: ArtifactId,
    run: veoveo_types::TaskId,
    length: u64,
) -> bool {
    matches_run_member(
        record,
        artifact,
        run,
        length,
        "recording",
        "application/json",
    )
}
pub(crate) fn matches_run_member(
    record: &ArtifactRecord,
    artifact: ArtifactId,
    run: veoveo_types::TaskId,
    length: u64,
    product: &str,
    mime: &str,
) -> bool {
    let run = run.to_string();
    let metadata = record.metadata.as_object();
    record.artifact_id == artifact
        && record.state == ArtifactState::Available
        && record.media_type.as_str() == mime
        && record
            .size
            .as_ref()
            .is_some_and(|size| size.bytes() == length)
        && record
            .provenance
            .acting_server
            .as_ref()
            .is_some_and(|server| server.as_str() == "sim")
        && record
            .provenance
            .task
            .as_ref()
            .is_none_or(|task| task.as_str() == run)
        && metadata.get("kind").and_then(Value::as_str) == Some("simulation")
        && metadata.get("product").and_then(Value::as_str) == Some(product)
        && metadata.get("taskId").and_then(Value::as_str) == Some(run.as_str())
}

/// Decode only a recording that matches the authorized report's run, final tick and ground.
pub(crate) fn parse_nexus_recording(
    report: &RunInspection,
    bytes: &[u8],
) -> anyhow::Result<crate::api::replay::Replay> {
    use anyhow::{Context as _, ensure};

    ensure!(
        report.document["backend"] == "nexus" && report.pose_recording.is_some(),
        "the recording is unavailable"
    );
    let task = report.document["taskId"]
        .as_str()
        .context("missing run ID")?;
    let replay = crate::api::replay::Replay::read(bytes).context(EvidenceFailure::Indeterminate)?;
    let ground = replay
        .ground
        .as_ref()
        .map(crate::nexus::ground_digest)
        .transpose()?;
    ensure!(
        replay.invocation == veoveo_types::TaskId::parse(task)?
            && report.document["physical"]["mission"]["lastTick"] == replay.last_tick()
            && report.document["inputDigests"]["ground"] == serde_json::to_value(ground)?
            && report.document["inputDigests"]["world"] == serde_json::to_value(replay.meaning())?,
        "recording differs from the report"
    );
    Ok(replay)
}

/// Defaults in a saved report are established by its own admitted identity, never
/// by the current release's authored default or by a current branch tip.
pub(crate) fn recorded_scenario_path(document: &Value) -> Option<&str> {
    if let Some(path) = document
        .pointer("/replay/arguments/scenario")
        .and_then(Value::as_str)
    {
        return Some(path);
    }
    let files = document.pointer("/inputs/files")?.as_array()?;
    let project = document.pointer("/inputs/project")?;
    let selected = document
        .pointer("/selection/scenario/logicalPath")
        .and_then(Value::as_str);
    let candidates = files
        .iter()
        .filter(|file| {
            let Some(path) = file["logicalPath"].as_str() else {
                return false;
            };
            (selected == Some(path)
                || (selected.is_none() && path == "scenarios/go2-inspection.json"))
                && file["source"]["repository"] == project["repository"]
                && file["source"]["revision"] == project["revision"]
                && file["sourcePath"] == path
        })
        .collect::<Vec<_>>();
    (candidates.len() == 1)
        .then(|| candidates[0]["logicalPath"].as_str())
        .flatten()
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
    let mut replay: crate::api::RunRequest =
        serde_json::from_value(document["replay"]["arguments"].clone())
            .map_err(|_| rejected("report replay arguments do not match the run contract"))?;
    if !replay.revision.starts_with('@') || replay.expected_runtime.is_none() {
        return Err(rejected("report lacks pinned replay inputs"));
    }
    crate::api::Revision::try_from(replay.revision[1..].to_owned())
        .map_err(|_| rejected("report lacks pinned replay inputs"))?;
    if replay.scenario.is_none() {
        replay.scenario = recorded_scenario_path(document).map(str::to_owned);
    }
    Ok(replay)
}

pub(crate) fn browser_exact(value: &Value) -> bool {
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
    #[tokio::test]
    async fn nexus_recording_locator_requires_the_current_member_grant() {
        let task = veoveo_types::TaskId::new();
        let recording = super::ArtifactId::new();
        let original = serde_json::json!({
            "format": super::REPORT_FORMAT, "taskId": task, "invocationId": task.as_uuid(),
            "backend": "nexus", "nexusStopped": true,
            "outputs": {"recording": {"artifact": recording, "sha256": "ab".repeat(32), "size": 16}}
        });
        let mut authorized = original.clone();
        let visible =
            super::authorize_nexus_recording(&mut authorized, &task.to_string(), |id| async move {
                assert_eq!(id, recording);
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(visible, (Some(recording), None));
        assert_eq!(authorized, original);
        for class in [EvidenceFailure::Unavailable, EvidenceFailure::Indeterminate] {
            let mut withheld = original.clone();
            let hidden =
                super::authorize_nexus_recording(&mut withheld, &task.to_string(), |_| async {
                    Err(class)
                })
                .await
                .unwrap();
            assert_eq!(hidden, (None, Some(class)));
            // Optional display redacts the locator in either case, while a
            // required native proof can distinguish the failed access check.
            assert!(withheld.pointer("/outputs/recording/artifact").is_none());
            assert!(!withheld.to_string().contains(&recording.to_string()));
        }
        let mut restored = original.clone();
        assert_eq!(
            super::authorize_nexus_recording(&mut restored, &task.to_string(), |_| async {
                Ok(())
            })
            .await
            .unwrap(),
            (Some(recording), None)
        );
        assert_eq!(restored, original);
    }

    #[test]
    fn historical_omitted_definition_follows_recorded_identity_not_new_default() {
        let project = serde_json::json!({"repository":"ab".repeat(16), "revision":"cd".repeat(32)});
        let path = "scenarios/go2-inspection.json";
        let mut report = serde_json::json!({"inputs":{"project":project,"files":[{
            "logicalPath":path,"sourcePath":path,"source":project}]},"replay":{"arguments":{}}});
        assert_eq!(super::recorded_scenario_path(&report), Some(path));
        report["inputs"]["files"][0]["source"]["revision"] = "ef".repeat(32).into();
        assert!(super::recorded_scenario_path(&report).is_none());
        report["replay"]["arguments"]["scenario"] = path.into();
        assert_eq!(
            super::recorded_scenario_path(&report),
            Some(path),
            "literal old links do not evaluate or rename source"
        );
    }

    #[test]
    fn report_read_diagnostics_use_only_typed_status_and_static_classes() {
        for status in [Some(403), Some(503), None] {
            let failure = super::report_download_failure(&super::ArtifactClientError::Storage {
                status,
                message: "private signed URL, identity and token".into(),
            });
            assert_eq!(
                failure,
                super::ReportReadFailure {
                    class: "object_storage",
                    http_status: status,
                    rpc_code: None
                }
            );
            assert!(!format!("{failure:?}").contains("private"));
        }
        let failure = super::report_download_failure(&super::ArtifactClientError::Call(
            veoveo_hub_sdk::client::CallError::Rejected {
                code: -32603,
                message: "HTTP 403 private grant".into(),
            },
        ));
        assert_eq!(
            failure,
            super::ReportReadFailure {
                class: "rpc_rejection",
                http_status: None,
                rpc_code: Some(-32603)
            }
        );
        assert_eq!(
            super::report_download_failure(&super::ArtifactClientError::Call(
                veoveo_hub_sdk::client::CallError::Transport("HTTP 503 private token".into()),
            )),
            super::ReportReadFailure::class("rpc_transport")
        );
        assert_eq!(
            super::report_download_failure(&super::ArtifactClientError::Call(
                veoveo_hub_sdk::client::CallError::NoCallerBearer,
            )),
            super::ReportReadFailure::class("credential_acquisition")
        );
        match super::rejected("report is unavailable or not readable by the caller") {
            veoveo_hub_sdk::hosting::ToolError::Rejected(message) => assert_eq!(
                message,
                "report is unavailable or not readable by the caller"
            ),
            _ => panic!("public report refusal must remain the same typed rejection"),
        }
    }

    #[test]
    fn paired_summary_uses_both_selected_teams_not_unrelated_mounted_models() {
        let mut report = serde_json::json!({"selection":{"participants":{"red":{"name":"Selected red model"},"blue":{"name":"Selected blue model"}}},
            "inputs":{"files":[{"logicalPath":"library/robots/unselected/model.urdf"}]}});
        assert_eq!(
            super::participant(&report).as_deref(),
            Some("Red: Selected red model · Blue: Selected blue model")
        );
        report["selection"]["participants"]["blue"]["name"] = serde_json::json!("");
        assert!(super::participant(&report).is_none());
        report["selection"]["participants"]["blue"]["name"] =
            serde_json::json!("Selected blue model");
        report["selection"]["participants"]["unrelated"] =
            serde_json::json!({"name":"Unselected model"});
        assert!(super::participant(&report).is_none());
    }

    #[test]
    fn learner_identity_requires_an_actual_selected_binding_not_the_mounted_library() {
        let digest = "ab".repeat(32);
        let mut report = serde_json::json!({"physical":{"mission":{"trainingInputs":{
            "robotUrdfSha256":digest,"nativeTask":"RobotLab-Isaac-Velocity-Flat-Unitree-A1-v0",
            "physicsBackend":"newton_mujoco_warp","terrain":"native_registered_flat_plane",
            "projectUsdSceneConsumed":false}}},"inputs":{"files":[
                {"logicalPath":"library/robots/a1/model.urdf","sha256":digest},
                {"logicalPath":"library/robots/go2/model.urdf","sha256":"ef".repeat(32)}]}});
        assert_eq!(super::participant(&report).as_deref(), Some("Unitree A1"));
        report["physical"]["mission"]["trainingInputs"]["robotUrdfSha256"] =
            serde_json::json!("11".repeat(32));
        assert!(super::participant(&report).is_none());
        report["physical"]["mission"] = serde_json::json!({"status":"completed","observations":[]});
        assert!(super::participant(&report).is_none());
    }

    #[test]
    fn scenario_filename_does_not_establish_a_selected_robot() {
        let report = serde_json::json!({"replay":{"arguments":{"scenario":"scenarios/go2-inspection.json"}},
            "inputs":{"files":[{"logicalPath":"library/go2.urdf","sha256":"ab".repeat(32)}]}});
        assert!(super::participant(&report).is_none());
    }

    #[tokio::test]
    async fn batch_recording_marker_requires_a_currently_readable_trial_pair() {
        let video = ArtifactId::new();
        let map = ArtifactId::new();
        let mut report = serde_json::json!({"physical":{"mission":{"semanticSnapshotVisibility":"caller_owned_batch_all_four_live_refs",
            "trials":(0..4).map(|index|serde_json::json!({"trialId":format!("trial-{index:04}")})).collect::<Vec<_>>() }},
            "outputs":{"video":{"artifact":video},"frameTimeMap":{"artifact":map},"trials":[
                {"trialId":"trial-0003","video":{"artifact":video},"frameTimeMap":{"artifact":map}}]}});
        assert!(
            super::recording_access(&report, |_| async { true })
                .await
                .is_some()
        );
        assert!(
            super::recording_access(&report, |id| async move { id != map })
                .await
                .is_none()
        );
        report["outputs"]["trials"] = serde_json::json!([]);
        assert!(
            super::recording_access(&report, |_| async { true })
                .await
                .is_none()
        );
    }

    fn paired_recording_fixture() -> (Value, Vec<(ArtifactId, ArtifactId)>) {
        let members = (0..4)
            .map(|_| (ArtifactId::new(), ArtifactId::new()))
            .collect::<Vec<_>>();
        let trials = (0..4)
            .map(|index| serde_json::json!({"trialId":format!("trial-{index:04}")}))
            .collect::<Vec<_>>();
        let outputs=members.iter().enumerate().map(|(index,(video,map))|serde_json::json!({
            "trialId":format!("trial-{index:04}"),"video":{"artifact":video},"frameTimeMap":{"artifact":map}
        })).collect::<Vec<_>>();
        (
            serde_json::json!({"physical":{"mission":{"semanticSnapshotVisibility":"caller_owned_batch_all_four_live_refs","trials":trials}},
            "outputs":{"trials":outputs}}),
            members,
        )
    }

    #[tokio::test]
    async fn recording_discovery_retains_first_currently_readable_trial_for_each_caller() {
        let (report, members) = paired_recording_fixture();
        let only_two = members[2];
        let access =
            super::recording_access(
                &report,
                |id| async move { id == only_two.0 || id == only_two.1 },
            )
            .await
            .unwrap();
        assert_eq!(access.trial.as_deref(), Some("trial-0002"));
        let access = super::recording_access(&report, |_| async { true })
            .await
            .unwrap();
        assert_eq!(access.trial.as_deref(), Some("trial-0000"));
        assert!(
            super::recording_access(&report, |_| async { false })
                .await
                .is_none()
        );
        // A video grant without its own map does not select another member or leak an ID.
        assert!(
            super::recording_access(&report, |id| async move { id == only_two.0 })
                .await
                .is_none()
        );
        let ordinary = serde_json::json!({"outputs":{"video":{"artifact":only_two.0},"frameTimeMap":{"artifact":only_two.1}}});
        assert_eq!(
            super::recording_access(&ordinary, |_| async { true })
                .await
                .unwrap()
                .trial,
            None
        );
    }

    #[tokio::test]
    async fn implicit_review_prefers_readable_movie_but_explicit_trial_or_point_never_probes_siblings()
     {
        let (report, members) = paired_recording_fixture();
        let only_two = members[2];
        assert_eq!(
            super::review_trial(&report, None, None, |id| async move {
                id == only_two.0 || id == only_two.1
            })
            .await
            .unwrap()
            .as_deref(),
            Some("trial-0002")
        );
        assert_eq!(
            super::review_trial(&report, None, None, |_| async { true })
                .await
                .unwrap()
                .as_deref(),
            Some("trial-0000")
        );
        assert_eq!(
            super::review_trial(&report, None, None, |_| async { false })
                .await
                .unwrap()
                .as_deref(),
            Some("trial-0000")
        );
        for (trial, point, expected) in [
            (Some("trial-0000"), None, "trial-0000"),
            (Some("trial-0003"), None, "trial-0003"),
            (
                None,
                Some("run-00000000000000000000000000000001:4"),
                "trial-0000",
            ),
        ] {
            let checks = std::cell::Cell::new(0);
            let selected = super::review_trial(&report, trial, point, |_| {
                checks.set(checks.get() + 1);
                async { false }
            })
            .await
            .unwrap();
            assert_eq!(selected.as_deref(), Some(expected));
            assert_eq!(checks.get(), 0);
        }
        assert!(
            super::review_trial(&report, Some("trial-0004"), None, |_| async { true })
                .await
                .is_err()
        );
        let checks = std::cell::Cell::new(0);
        assert_eq!(
            super::review_trial(&serde_json::json!({}), None, None, |_| {
                checks.set(checks.get() + 1);
                async { false }
            })
            .await
            .unwrap(),
            None
        );
        assert_eq!(checks.get(), 0);
    }

    #[tokio::test]
    async fn list_recording_marker_requires_both_current_member_grants() {
        let video = veoveo_mcp_artifact::contract::ArtifactId::new();
        let map = veoveo_mcp_artifact::contract::ArtifactId::new();
        let report = serde_json::json!({"outputs":{"video":{"artifact":video},"frameTimeMap":{"artifact":map}}});
        assert!(
            super::recording_access(&report, |_| async { true })
                .await
                .is_some()
        );
        assert!(
            super::recording_access(&report, |id| async move { id != map })
                .await
                .is_none()
        );
        assert!(
            super::recording_access(&report, |_| async { false })
                .await
                .is_none()
        );
        assert!(
            super::recording_access(&serde_json::json!({"outputs":{}}), |_| async { true })
                .await
                .is_none()
        );
    }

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
    fn evidence_member_metadata_distinguishes_absence_and_malformed_success() {
        let mut record = record();
        let id = record.artifact_id;
        assert_eq!(EvidenceFailure::member_size(&record, id).unwrap(), 100);
        assert_eq!(
            EvidenceFailure::member_size(&record, ArtifactId::new()),
            Err(EvidenceFailure::Indeterminate)
        );
        record.state = ArtifactState::Deleting;
        assert_eq!(
            EvidenceFailure::member_size(&record, id),
            Err(EvidenceFailure::Unavailable)
        );
        record.state = ArtifactState::Available;
        record.size = None;
        assert_eq!(
            EvidenceFailure::member_size(&record, id),
            Err(EvidenceFailure::Indeterminate)
        );
    }

    #[test]
    fn derived_page_requires_native_producer_and_explicit_artifact_provenance() {
        let parent = crate::relationships::ParentRun {
            artifact: ArtifactId::new(),
            sha256: crate::api::Digest::try_from("ab".repeat(32)).unwrap(),
        };
        let mut report = record();
        assert!(candidate_for_parent(&report, None).is_some());
        assert!(candidate_for_parent(&report, Some(&parent)).is_none());
        report.provenance.derived_from =
            veoveo_mcp_artifact::contract::DerivedFrom::new(BTreeSet::from([parent.artifact]))
                .unwrap();
        let row = candidate_for_parent(&report, Some(&parent)).unwrap();
        let data = serde_json::to_value(row).unwrap();
        assert!(data.get("parentReport").is_none());
        assert!(!data.to_string().contains(&parent.artifact.to_string()));
        report.provenance.acting_server = None;
        assert!(candidate_for_parent(&report, Some(&parent)).is_none());
        report = record();
        report.artifact_id = parent.artifact;
        report.provenance.derived_from =
            veoveo_mcp_artifact::contract::DerivedFrom::new(BTreeSet::from([parent.artifact]))
                .unwrap();
        assert!(candidate_for_parent(&report, Some(&parent)).is_none());
    }

    #[test]
    fn direct_child_inspection_requires_the_same_native_artifact_edge() {
        let mut child = record();
        let parent = crate::relationships::ParentRun {
            artifact: ArtifactId::new(),
            sha256: crate::admission::digest(b"parent"),
        };
        let document = serde_json::json!({"parentReport":parent});
        assert!(require_native_parent(&child, &document).is_err());
        child.provenance.derived_from =
            veoveo_mcp_artifact::contract::DerivedFrom::new(BTreeSet::from([ArtifactId::new()]))
                .unwrap();
        assert!(require_native_parent(&child, &document).is_err());
        child.provenance.derived_from =
            veoveo_mcp_artifact::contract::DerivedFrom::new(BTreeSet::from([parent.artifact]))
                .unwrap();
        assert!(require_native_parent(&child, &document).is_ok());
    }

    fn derived_inspection(
        id: ArtifactId,
        parent: &crate::relationships::ParentRun,
    ) -> RunInspection {
        // Synthetic verified-reader DTO, not an Artifact byte or authorization proof.
        RunInspection {
            review_uri: None,
            report: id,
            name: "synthetic report".into(),
            created_at: "2026-11-24T00:00:00Z".into(),
            sha256: crate::api::Digest::try_from("ef".repeat(32)).unwrap(),
            document: json!({"parentReport":parent,"selection":{"missionName":"Measured locomotion","robot":{"name":"Selected robot"}},
                "physical":{"mission":{"status":"completed"}},"outputs":{}}),
            pose_recording: None,
            recording_geographic: false,
            task_input_reuse: None,
            replay_arguments: serde_json::from_value(json!({"repository":"ab".repeat(16),
                "revision":format!("@{}","cd".repeat(32)),"scenario":"scenarios/locomotion.json"}))
            .unwrap(),
        }
    }

    #[test]
    fn inspected_task_input_reuse_is_optional_and_only_exposes_the_control_flag() {
        let parent = ParentRun {
            artifact: ArtifactId::new(),
            sha256: crate::admission::digest(b"parent"),
        };
        let mut inspection = derived_inspection(ArtifactId::new(), &parent);
        let reader = serde_json::to_value(&inspection).unwrap();
        assert!(reader.get("taskInputReuse").is_none());
        let reader: RunInspection = serde_json::from_value(reader).unwrap();
        assert!(reader.task_input_reuse.is_none());
        for can_apply_move in [false, true] {
            inspection.task_input_reuse = Some(crate::api::NexusTaskInputReuse { can_apply_move });
            let owner = serde_json::to_value(&inspection).unwrap();
            assert_eq!(
                owner["taskInputReuse"],
                json!({"canApplyMove": can_apply_move})
            );
        }
    }

    #[test]
    fn recent_nexus_summary_uses_only_admitted_report_facts() {
        let native = record();
        let mut candidate = candidate(&native).unwrap();
        candidate.details_unavailable = true;
        let discovery = serde_json::to_value(&candidate).unwrap();
        assert!(discovery.get("nexusSummary").is_none());
        let parent = ParentRun {
            artifact: ArtifactId::new(),
            sha256: crate::admission::digest(b"parent"),
        };
        let mut inspection = derived_inspection(native.artifact_id, &parent);
        inspection.replay_arguments = None;
        inspection.document = json!({
            "backend":"nexus","execution":"browser","parentReport":parent,
            "forkOrigin":{"parentTask":veoveo_types::TaskId::new(),
                "point":format!("run-{}:1", "10".repeat(16)),"tick":253},
            "physical":{"mission":{"status":"completed","lastTick":570,"observations":[
                {"entity":"rover-west","event":"observation/rover-west","tick":253},
                {"entity":"rover-east","event":"observation/rover-east","tick":570}
            ]}}
        });
        enrich_candidate(&mut candidate, &inspection, false);
        let enriched = serde_json::to_value(&candidate).unwrap();
        assert_eq!(
            enriched["nexusSummary"],
            json!({"execution":"browser","forkTick":253,"lastTick":570,"observationCount":2})
        );
        assert_eq!(enriched["outcome"], "completed");
        assert_eq!(enriched["detailsUnavailable"], false);
        assert!(enriched.get("nexusRelation").is_none());
        assert!(!enriched.to_string().contains(&parent.artifact.to_string()));
    }

    #[test]
    fn recent_nexus_summary_projects_only_typed_refusals_without_physics() {
        let native = record();
        let parent = ParentRun {
            artifact: ArtifactId::new(),
            sha256: crate::admission::digest(b"parent"),
        };
        let mut inspection = derived_inspection(native.artifact_id, &parent);
        let mut candidate = candidate(&native).unwrap();
        inspection.document = json!({
            "backend":"nexus","forkFailure":"incompatibleContinuation","physical":null
        });
        enrich_candidate(&mut candidate, &inspection, false);
        let listed = serde_json::to_value(&candidate).unwrap();
        assert_eq!(
            listed["nexusSummary"],
            json!({"forkFailure":"incompatibleContinuation"})
        );
        assert_eq!(listed["outcome"], "infrastructure_failed");
        assert!(listed.get("nexusRelation").is_none());

        let summary =
            |document: &Value| serde_json::to_value(retained_nexus_summary(document)).unwrap();
        for document in [
            json!({"backend":"nexus","execution":"browser","physical":null,
                "infrastructureError":"incompatibleContinuation"}),
            json!({"backend":"nexus","execution":"browser","physical":null,
                "forkFailure":"unknown"}),
        ] {
            assert_eq!(summary(&document), json!({"execution":"browser"}));
        }
        inspection.document["physical"] = json!({"mission":{"status":"completed","lastTick":0}});
        assert_eq!(summary(&inspection.document), json!({"lastTick":0}));
        inspection.document["physical"] = Value::Null;
        inspection.document["backend"] = json!("legacy");
        assert!(summary(&inspection.document).is_null());
    }

    #[test]
    fn recent_nexus_script_digest_comes_from_an_admitted_nexus_report() {
        let native = record();
        let mut item = candidate(&native).unwrap();
        let parent = ParentRun {
            artifact: ArtifactId::new(),
            sha256: crate::admission::digest(b"parent"),
        };
        let mut inspection = derived_inspection(native.artifact_id, &parent);
        let digest = "ab".repeat(32);
        assert!(
            serde_json::to_value(&item)
                .unwrap()
                .get("nexusSummary")
                .is_none()
        );
        inspection.document = json!({
            "backend":"nexus","inputDigests":{"scenario":digest},
            "source":{"url":"https://private.example/input.rhai"}
        });
        enrich_candidate(&mut item, &inspection, false);
        let row = serde_json::to_value(&item).unwrap();
        assert_eq!(row["nexusSummary"], json!({"scenarioSha256":digest}));
        assert!(row.get("nexusRelation").is_none());
        assert!(!row.to_string().contains("private.example"));
        for invalid in [
            Value::Null,
            json!("AB".repeat(32)),
            json!("ab".repeat(31)),
            json!([digest.clone()]),
        ] {
            inspection.document["inputDigests"]["scenario"] = invalid;
            enrich_candidate(&mut item, &inspection, false);
            assert!(
                serde_json::to_value(&item)
                    .unwrap()
                    .get("nexusSummary")
                    .is_none()
            );
        }
        inspection.document = json!({
            "backend":"other","inputDigests":{"scenario":digest},"scenarioSha256":digest
        });
        assert!(retained_nexus_summary(&inspection.document).is_none());
        inspection.document = json!({"backend":"nexus","scenarioSha256":digest});
        assert!(retained_nexus_summary(&inspection.document).is_none());
    }

    #[test]
    fn recent_nexus_summary_keeps_zero_values_and_omits_unknown_or_invalid_facts() {
        let mut document = json!({
            "backend":"nexus","execution":"background",
            "forkOrigin":{"parentTask":veoveo_types::TaskId::new(),
                "point":format!("run-{}:0", "10".repeat(16)),"tick":0},
            "physical":{"mission":{"lastTick":0,"observations":[]}}
        });
        let summary =
            |document: &Value| serde_json::to_value(retained_nexus_summary(document)).unwrap();
        assert_eq!(
            summary(&document),
            json!({"execution":"background","forkTick":0,"lastTick":0,"observationCount":0})
        );
        document["physical"] = Value::Null;
        assert_eq!(
            summary(&document),
            json!({"execution":"background","forkTick":0})
        );
        document["execution"] = json!("worker");
        document["forkOrigin"]["tick"] = json!(MAX_TICK + 1);
        document["physical"]["mission"] = json!({"lastTick":MAX_TICK + 1,"observations":[]});
        assert!(summary(&document).is_null());
        document["forkOrigin"]["tick"] = json!(6);
        document["physical"]["mission"] = json!({"lastTick":5,"observations":[
            {"entity":"rover-east","event":"observation/rover-east","tick":4},
            {"entity":"rover-east","event":"observation/rover-east","tick":5}
        ]});
        assert_eq!(summary(&document), json!({"lastTick":5}));
        document["backend"] = json!("legacy");
        assert!(summary(&document).is_null());
    }

    #[tokio::test]
    async fn retained_nexus_family_distinguishes_matching_titles_and_hides_invalid_lineage() {
        let parent_id = ArtifactId::new();
        let binding = ParentRun {
            artifact: parent_id,
            sha256: crate::admission::digest(b"readable parent"),
        };
        let task = veoveo_types::TaskId::new();
        let point_name = format!("run-{}:1", "10".repeat(16));
        let point: PointId = point_name.parse().unwrap();
        let inputs =
            json!({"scenario":"12".repeat(32),"vehicles":["34".repeat(32)],"setupData":[]});
        let mut parent = derived_inspection(parent_id, &binding);
        parent.document = json!({
            "backend":"nexus","taskId":task,"inputDigests":inputs,
            "physical":{"mission":{"lastTick":348,"observations":[{"point":point.point(),"tick":309}]}}
        });
        let mut native = record();
        native.provenance.derived_from =
            veoveo_mcp_artifact::contract::DerivedFrom::new(BTreeSet::from([parent_id])).unwrap();
        let mut documents = Vec::new();
        let mut candidates = Vec::new();
        for variant in ["rerun", "fork", "uncertain", "wrong-parent"] {
            native.artifact_id = ArtifactId::new();
            let mut child = derived_inspection(native.artifact_id, &binding);
            child.document = json!({
                "backend":"nexus","inputDigests":inputs,"parentReport":binding,
                "physical":{"mission":{"status":"completed"}}
            });
            if variant != "rerun" {
                child.document["forkOrigin"] = json!({
                    "parentTask":task,"point":point_name,"tick":if variant == "uncertain" {310} else {309}
                });
            }
            if variant == "wrong-parent" {
                child.document["parentReport"]["sha256"] = json!("45".repeat(32));
            }
            candidates.push(candidate_for_parent(&native, Some(&binding)).unwrap());
            documents.push(child);
        }
        assert!(candidate_for_parent(&record(), Some(&binding)).is_none());
        assert!(
            serde_json::to_value(candidate(&record()).unwrap())
                .unwrap()
                .get("nexusRelation")
                .is_none()
        );
        let rows = filtered_reports(
            candidates,
            Some(&parent),
            |document| crate::relationships::derived_from(document, &binding),
            Duration::from_secs(1),
            |id| {
                let document = documents
                    .iter()
                    .find(|item| item.report == id)
                    .unwrap()
                    .clone();
                async move { Ok(document) }
            },
            |_| async { None },
        )
        .await
        .unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.scenario == "Nexus simulation"));
        assert_eq!(rows[0].nexus_relation, Some(NexusRunRelation::Rerun));
        assert_eq!(
            serde_json::to_value(&rows[1]).unwrap()["nexusRelation"],
            json!({"kind":"fork","parentPoint":point_name,"parentTick":309})
        );
        assert_eq!(rows[2].nexus_relation, None);
    }

    #[test]
    fn retained_root_fork_does_not_override_a_conflicting_native_zero_step_head() {
        let point: PointId = format!("run-{}:0", "10".repeat(16)).parse().unwrap();
        let other: PointId = format!("run-{}:0", "20".repeat(16)).parse().unwrap();
        assert_eq!(
            parent_point_tick(&json!({"point":point.point()}), point, &point.to_string()),
            Some(0)
        );
        assert_eq!(
            parent_point_tick(&json!({"point":other.point()}), point, &point.to_string()),
            None
        );
    }

    #[tokio::test]
    async fn verified_derived_children_survive_slow_or_unavailable_optional_cameras() {
        for slow in [false, true] {
            let parent = crate::relationships::ParentRun {
                artifact: ArtifactId::new(),
                sha256: crate::api::Digest::try_from("ab".repeat(32)).unwrap(),
            };
            let mut second = record();
            second.artifact_id = ArtifactId::new();
            let reports = vec![candidate(&record()).unwrap(), candidate(&second).unwrap()];
            let expected = reports.iter().map(|row| row.report).collect::<Vec<_>>();
            let result = derived_reports(
                reports,
                parent.clone(),
                Duration::from_millis(30),
                move |id| {
                    let inspection = derived_inspection(id, &parent);
                    async move { Ok(inspection) }
                },
                move |_| async move {
                    if slow {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    None
                },
            )
            .await
            .unwrap();
            assert_eq!(
                result.iter().map(|row| row.report).collect::<Vec<_>>(),
                expected
            );
            assert!(
                result
                    .iter()
                    .all(|row| !row.details_unavailable && !row.recording_available)
            );
            assert!(
                result
                    .iter()
                    .all(|row| row.scenario == "Measured locomotion")
            );
        }
    }

    #[tokio::test]
    async fn unresolved_derived_ancestry_refuses_the_page_before_any_optional_camera_lookup() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for timeout in [false, true] {
            let parent = crate::relationships::ParentRun {
                artifact: ArtifactId::new(),
                sha256: crate::api::Digest::try_from("ab".repeat(32)).unwrap(),
            };
            let readable = record().artifact_id;
            let mut unresolved = record();
            unresolved.artifact_id = ArtifactId::new();
            let private_id = unresolved.artifact_id.to_string();
            let reports = vec![
                candidate(&record()).unwrap(),
                candidate(&unresolved).unwrap(),
            ];
            let cameras = Arc::new(AtomicUsize::new(0));
            let seen = cameras.clone();
            let result = derived_reports(
                reports,
                parent.clone(),
                Duration::from_millis(30),
                move |id| {
                    let parent = parent.clone();
                    async move {
                        if id != readable {
                            if timeout {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                            return Err(rejected("synthetic private provider details"));
                        }
                        Ok(derived_inspection(id, &parent))
                    }
                },
                move |_| {
                    seen.fetch_add(1, Ordering::SeqCst);
                    async { None }
                },
            )
            .await;
            let ToolError::Rejected(error) = result.unwrap_err() else {
                panic!("unresolved ancestry must return the typed page rejection");
            };
            assert_eq!(
                error,
                "retained reports are unavailable or not readable by the caller"
            );
            assert!(!error.contains("synthetic private"));
            assert!(!error.contains(&private_id));
            assert_eq!(cameras.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn optional_private_native_lineage_readback_matches_both_exact_children() {
        let Ok(path) = std::env::var("SIM_LINEAGE_FIXTURE_JSON") else {
            return;
        };
        // Owner-authorized selected API fields, not original Artifact bytes or a permission probe.
        let fixture: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let parent_id: ArtifactId = serde_json::from_value(fixture["parent"].clone()).unwrap();
        let results = fixture["results"].as_array().unwrap();
        let original = results
            .iter()
            .find(|row| row["report"] == fixture["parent"])
            .unwrap();
        let parent = crate::relationships::ParentRun {
            artifact: parent_id,
            sha256: serde_json::from_value(original["sha256"].clone()).unwrap(),
        };
        let children = fixture["children"].as_array().unwrap();
        assert_eq!(children.len(), 2);
        for id in children {
            let child = results.iter().find(|row| &row["report"] == id).unwrap();
            // The retained readback omits unrelated Artifact display fields. Supply
            // synthetic defaults only for those absent required struct members.
            let mut metadata = serde_json::to_value(record()).unwrap();
            for (key, value) in child["record"].as_object().unwrap() {
                metadata[key] = value.clone();
            }
            let metadata: ArtifactRecord = serde_json::from_value(metadata).unwrap();
            let candidate = candidate_for_parent(&metadata, Some(&parent)).unwrap();
            assert_eq!(serde_json::to_value(candidate.report).unwrap(), *id);
            assert!(crate::relationships::derived_from(
                &child["document"],
                &parent
            ));
            let mut wrong = parent.clone();
            wrong.sha256 = crate::api::Digest::try_from("00".repeat(32)).unwrap();
            assert!(!crate::relationships::derived_from(
                &child["document"],
                &wrong
            ));
        }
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
    fn model_fixture() -> (crate::api::ModelRunSource, Value) {
        let scope = crate::api::ModelRunSource {
            repository: "12".repeat(16).try_into().unwrap(),
            revision: "ab".repeat(32).try_into().unwrap(),
            path: "robots/selected/urdf/model.urdf".into(),
            sha256: crate::admission::digest(b"synthetic model source"),
        };
        let source =
            serde_json::json!({"repository":scope.repository,"revision":scope.revision,"path":"/"});
        let asset = serde_json::json!({"logicalPath":"library/robots/selected/urdf/model.urdf","source":source,
            "sourcePath":scope.path,"address":"synthetic-native-address","sha256":scope.sha256,"size":22});
        let document = serde_json::json!({"inputs":{"project":source,"library":source,"files":[asset],"controllerSize":0},
            "selection":{"robot":{"asset":asset}},"physical":{"mission":{"status":"failed"}}});
        (scope, document)
    }

    #[test]
    fn model_history_matches_only_actual_selected_native_source_and_admitted_bytes() {
        let (scope, document) = model_fixture();
        assert!(model_matches(&document, &scope));
        for team in ["red", "blue"] {
            let mut pair = document.clone();
            pair["selection"] = serde_json::json!({"participants":{team:{"asset":document["selection"]["robot"]["asset"]}}});
            assert!(model_matches(&pair, &scope));
        }
        for field in ["repository", "revision", "path", "sha256"] {
            let mut other = serde_json::to_value(&scope).unwrap();
            other[field] = serde_json::json!(match field {
                "repository" => "34".repeat(16),
                "revision" | "sha256" => "cd".repeat(32),
                _ => "robots/another/urdf/model.urdf".into(),
            });
            let other = serde_json::from_value(other).unwrap();
            assert!(!model_matches(&document, &other), "{field}");
        }
        let mut inventory = document.clone();
        inventory["selection"] = serde_json::json!({});
        assert!(!model_matches(&inventory, &scope));
        let mut absent = document.clone();
        absent["inputs"]["files"] = serde_json::json!([]);
        assert!(!model_matches(&absent, &scope));
        let mut wrong = document.clone();
        wrong["selection"]["robot"]["asset"]["address"] = serde_json::json!("unadmitted");
        assert!(!model_matches(&wrong, &scope));
    }

    #[tokio::test]
    async fn model_scope_denial_and_changed_bytes_are_sanitized_before_membership() {
        let (scope, _) = model_fixture();
        authorize_model(&scope, || async { Ok(b"synthetic model source".to_vec()) })
            .await
            .unwrap();
        for result in [
            Err(anyhow::anyhow!("private provider credential details")),
            Ok(b"changed".to_vec()),
        ] {
            let ToolError::Rejected(message) = authorize_model(&scope, || async { result })
                .await
                .unwrap_err()
            else {
                panic!("typed source refusal required")
            };
            assert_eq!(
                message,
                "selected model source is unavailable or not readable by the caller"
            );
        }
        let mut invalid = scope;
        for path in ["../private.urdf", "vehicles/rover.wasm"] {
            invalid.path = path.into();
            assert!(
                authorize_model(&invalid, || async {
                    panic!("invalid scope must not read source")
                })
                .await
                .is_err()
            );
        }
    }

    #[tokio::test]
    async fn model_page_keeps_failed_and_cancelled_selected_runs_when_optional_films_are_slow() {
        let (scope, document) = model_fixture();
        let rows = vec![candidate(&record()).unwrap()];
        for status in ["failed", "cancelled"] {
            let mut document = document.clone();
            document["physical"]["mission"]["status"] = serde_json::json!(status);
            let subject = document.clone();
            let filter = scope.clone();
            let result = filtered_reports(
                rows.clone(),
                None,
                move |document| model_matches(document, &filter),
                Duration::from_millis(30),
                move |id| {
                    let document = subject.clone();
                    async move {
                        let mut report = derived_inspection(
                            id,
                            &crate::relationships::ParentRun {
                                artifact: id,
                                sha256: crate::admission::digest(b"fixture"),
                            },
                        );
                        report.document = document;
                        Ok(report)
                    }
                },
                |_| async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    None
                },
            )
            .await
            .unwrap();
            assert_eq!(result.len(), 1);
            assert_eq!(result[0].outcome.as_deref(), Some(status));
            assert!(!result[0].recording_available);
        }
    }

    #[test]
    fn optional_actual_selected_model_uses_retained_native_identity_without_revision_inference() {
        let Ok(root) = std::env::var("SIM_SIDELINE_REPORT_DIR") else {
            return;
        };
        let document: Value = serde_json::from_slice(
            &std::fs::read(std::path::Path::new(&root).join("report.json")).unwrap(),
        )
        .unwrap();
        let asset = &document["selection"]["participants"]["red"]["asset"];
        let source = crate::api::ModelRunSource {
            repository: serde_json::from_value(asset["source"]["repository"].clone()).unwrap(),
            revision: serde_json::from_value(asset["source"]["revision"].clone()).unwrap(),
            path: asset["sourcePath"].as_str().unwrap().into(),
            sha256: serde_json::from_value(asset["sha256"].clone()).unwrap(),
        };
        assert!(model_matches(&document, &source));
        let mut other = source;
        other.revision = "ef".repeat(32).try_into().unwrap();
        assert!(!model_matches(&document, &other));
    }
}
