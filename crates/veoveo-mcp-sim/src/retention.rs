//! Protected pending/output bytes for one stopped invocation, never credentials or Task state.
use crate::{admission::digest, api::RunCompleted, work::output_name};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{File, OpenOptions, TryLockError},
    future::Future,
    path::Path,
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use veoveo_mcp_artifact::{
    client::{ArtifactClient, ArtifactClientError, UploadBody},
    contract::{
        ArtifactId, ArtifactLabels, ArtifactMetadataMap, ArtifactResource, DerivedFrom,
        IdempotencyKey, MediaType, ObjectSize,
    },
};
use veoveo_types::{DataLabelId, ResourceAddress as _, TaskId};

pub(crate) const READY: &str = "report-ready.json";
pub(crate) const FINAL: &str = "report-final.json";
pub(crate) const RECEIPT: &str = "report-artifact-id";
pub(crate) const LOCK: &str = "report-publication.lock";
pub(crate) const LOG: &str = "worker-diagnostic.txt";
pub(crate) const NEXUS_RECORDING: &str = "nexus-recording.json";
pub(crate) const NEXUS_RECORDING_LIMIT: usize = crate::api::replay::MAX_RECORDING_BYTES;
pub(crate) const VIDEO: &str = "recorded-video.mp4";
pub(crate) const FRAMES: &str = "recorded-frame-times.jsonl";
pub(crate) const VIDEO_LIMIT: usize = 96 * 1024 * 1024;
pub(crate) const FRAME_LIMIT: usize = 16 * 1024 * 1024;

pub(crate) const TRIAL_OUTPUTS: [(&str, &str, &str); 4] = [
    ("trial-0000", "trial-0000-video", "trial-0000-frame-map"),
    ("trial-0001", "trial-0001-video", "trial-0001-frame-map"),
    ("trial-0002", "trial-0002-video", "trial-0002-frame-map"),
    ("trial-0003", "trial-0003-video", "trial-0003-frame-map"),
];

const REPORT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Access {
    pub task: TaskId,
    /// Original native Task labels, obtained only after its owner-scoped lookup.
    pub labels: BTreeSet<DataLabelId>,
}

pub(crate) struct Published {
    pub product: RunCompleted,
    pub incomplete: bool,
    pub cleanup_error: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("retention owner authorization is unavailable")]
pub(crate) struct AuthorityUnavailable;

/// Fixed classes only: provider errors can contain private identifiers or URLs.
pub(crate) fn failure_class(error: &anyhow::Error) -> &'static str {
    use veoveo_hub_sdk::client::CallError;
    if error.is::<AuthorityUnavailable>() {
        "owner-authorization"
    } else if error.is::<tokio::time::error::Elapsed>() {
        "deadline"
    } else if let Some(error) = error.downcast_ref::<ArtifactClientError>() {
        match error {
            ArtifactClientError::Call(_) => "artifact-call",
            ArtifactClientError::Storage { .. } => "artifact-storage",
            ArtifactClientError::Body(_) => "artifact-body",
            _ => "artifact-output",
        }
    } else if let Some(error) = error.downcast_ref::<CallError>() {
        match error {
            CallError::Refused { .. } | CallError::NoCallerBearer => "caller-authority",
            CallError::Timeout(_) => "artifact-deadline",
            _ => "artifact-call",
        }
    } else if error.is::<std::io::Error>() {
        "local-evidence-io"
    } else if error.is::<serde_json::Error>() {
        "local-evidence-json"
    } else {
        "native-state-or-publication"
    }
}

/// A terminal member-body/output failure can be described in a partial report.
/// A refused/failed call, uncertain storage transfer or lost grant stays retryable.
fn terminal_member_failure(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<ArtifactClientError>(),
        Some(
            ArtifactClientError::Body(_)
                | ArtifactClientError::SizeMismatch { .. }
                | ArtifactClientError::TooLarge { .. }
                | ArtifactClientError::UploadFailed { .. }
        )
    )
}

fn incomplete(report: &mut Value, message: &str) -> Result<()> {
    report["incompleteOutputs"]
        .as_array_mut()
        .context("report incomplete outputs missing")?
        .push(json!(message));
    Ok(())
}

pub(crate) trait Upload {
    fn upload<'a>(
        &'a self,
        access: &'a Access,
        kind: &'static str,
        media: &'static str,
        bytes: Vec<u8>,
        derived: BTreeSet<ArtifactId>,
    ) -> Pin<Box<dyn Future<Output = Result<ArtifactId>> + Send + 'a>>;
}

pub(crate) struct ArtifactUpload(pub ArtifactClient);
impl Upload for ArtifactUpload {
    fn upload<'a>(
        &'a self,
        access: &'a Access,
        kind: &'static str,
        media: &'static str,
        bytes: Vec<u8>,
        derived: BTreeSet<ArtifactId>,
    ) -> Pin<Box<dyn Future<Output = Result<ArtifactId>> + Send + 'a>> {
        Box::pin(async move {
            let metadata = output_metadata(access, kind, &bytes)?;
            Ok(self
                .0
                .upload(
                    output_name(access.task, kind)?,
                    MediaType::parse(media)?,
                    UploadBody::bytes(bytes),
                )
                .max_size(ObjectSize::new(128 * 1024 * 1024)?)
                .labels(ArtifactLabels::new(access.labels.clone())?)
                .metadata(metadata)
                .derived_from(DerivedFrom::new(derived)?)
                .idempotency_key(IdempotencyKey::parse(format!(
                    "sim:{}:{kind}",
                    access.task
                ))?)
                .await?
                .artifact_id)
        })
    }
}

/// Searchable labels come from the retained report, never from every mounted asset.
fn output_metadata(access: &Access, kind: &str, bytes: &[u8]) -> Result<ArtifactMetadataMap> {
    let mut metadata = serde_json::Map::from_iter([
        ("kind".into(), json!("simulation")),
        ("product".into(), json!(kind)),
        ("taskId".into(), json!(access.task.to_string())),
    ]);
    if kind == "report" {
        let report: Value = serde_json::from_slice(bytes)?;
        let scenario = report
            .pointer("/replay/arguments/scenario")
            .and_then(Value::as_str)
            .or_else(|| crate::runs::recorded_scenario_path(&report))
            .unwrap_or("Recorded simulation");
        let fallback_name = scenario
            .rsplit('/')
            .next()
            .unwrap_or(scenario)
            .trim_end_matches(".rhai")
            .trim_end_matches(".json")
            .replace('-', " ");
        let name = report
            .pointer("/selection/missionName")
            .and_then(Value::as_str)
            .filter(|name| {
                !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
            })
            .unwrap_or(&fallback_name);
        metadata.insert("scenario".into(), json!(scenario));
        metadata.insert("scenarioName".into(), json!(name));
        let outcome = crate::runs::retained_outcome(&report).unwrap_or("infrastructure_failed");
        metadata.insert("outcome".into(), json!(outcome));
        if let Some(participant) = crate::runs::participant(&report) {
            metadata.insert("participant".into(), json!(participant));
        }
    }
    ArtifactMetadataMap::new(metadata).map_err(Into::into)
}

pub(crate) async fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let temp = path.with_extension("tmp");
    let mut file = tokio::fs::File::create(&temp).await?;
    file.write_all(bytes).await?;
    file.sync_all().await?;
    drop(file);
    tokio::fs::rename(temp, path).await?;
    Ok(())
}

pub(crate) async fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt as _;
    let mut bytes = Vec::new();
    tokio::fs::File::open(path)
        .await?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= limit,
        "retained evidence exceeds its original bound"
    );
    Ok(bytes)
}

pub(crate) async fn ready(parent: &Path, task: TaskId) -> Result<Option<Value>> {
    let bytes = match read(&parent.join(READY), REPORT_LIMIT).await {
        Ok(bytes) => bytes,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    Ok(Some(bound_report(&bytes, task)?))
}

fn bound_report(bytes: &[u8], task: TaskId) -> Result<Value> {
    let value: Value = serde_json::from_slice(bytes)?;
    ensure!(
        value["format"] == "https://veoveo.ai/formats/simulation-run"
            && value["taskId"] == task.to_string(),
        "retained report does not match the authorized invocation"
    );
    Ok(value)
}

/// Only reads an existing receipt. It does not reconcile Artifact or clean scratch.
pub(crate) async fn receipt(parent: &Path) -> Result<Option<ArtifactId>> {
    match read(&parent.join(RECEIPT), 128).await {
        Ok(bytes) => Ok(Some(ArtifactId::parse(String::from_utf8(bytes)?)?)),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.context("native Artifact receipt is unreadable")),
    }
}

pub(crate) fn stopped(report: &Value) -> bool {
    if report["backend"] == "nexus" {
        return report["executionGateClosed"] == false && report["nexusStopped"] == true;
    }

    if report["physical"].is_null()
        && crate::runs::retained_outcome(report) == Some("cancelled")
        && report["executionGateClosed"] == false
    {
        return true;
    }
    matches!(
        report
            .pointer("/physical/workerCleanup")
            .and_then(Value::as_str),
        Some("stdin_closed_exited" | "owned_child_killed")
    ) && report
        .pointer("/physical/workerExitSuccess")
        .is_some_and(Value::is_boolean)
        && report["executionGateClosed"] == false
}

async fn authorized<F, Fut>(check: &mut F, expected: &Access) -> Result<Access>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Access>>,
{
    let current = check().await?;
    if &current != expected {
        return Err(AuthorityUnavailable.into());
    }
    Ok(current)
}

async fn lock<F, Fut>(
    parent: &Path,
    expected: &Access,
    check: &mut F,
    until: tokio::time::Instant,
) -> Result<File>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Access>>,
{
    authorized(check, expected).await?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join(LOCK))?;
    loop {
        authorized(check, expected).await?;
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => {
                ensure!(
                    tokio::time::Instant::now() < until,
                    "evidence publication is busy; retry the authorized request"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

/// Every call uses the supplied current authority. No client/token is stored.
pub(crate) async fn publish<U, F, Fut>(
    parent: &Path,
    access: &Access,
    uploader: &U,
    mut check: F,
    until: tokio::time::Instant,
) -> Result<Published>
where
    U: Upload + Sync,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Access>>,
{
    tokio::time::timeout_at(
        until,
        publish_inner(parent, access, uploader, &mut check, until),
    )
    .await
    .context("evidence publication deadline expired")?
}

async fn publish_inner<U, F, Fut>(
    parent: &Path,
    access: &Access,
    uploader: &U,
    check: &mut F,
    until: tokio::time::Instant,
) -> Result<Published>
where
    U: Upload + Sync,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Access>>,
{
    let lock = Arc::new(lock(parent, access, check, until).await?);
    authorized(check, access).await?;
    if let Some(id) = receipt(parent).await? {
        let final_report =
            bound_report(&read(&parent.join(FINAL), REPORT_LIMIT).await?, access.task)?;
        return finish(parent, id, &final_report, lock).await;
    }
    let frozen = parent.join(FINAL);
    let bytes = if frozen.try_exists()? {
        read(&frozen, REPORT_LIMIT).await?
    } else {
        let mut report = ready(parent, access.task)
            .await?
            .context("stopped evidence is not ready")?;
        let mut controller: BTreeSet<ArtifactId> = report
            .pointer("/controller/artifact")
            .filter(|id| !id.is_null())
            .map(|id| serde_json::from_value(id.clone()))
            .transpose()?
            .into_iter()
            .collect();
        for policy in report["dependentPolicies"].as_array().into_iter().flatten() {
            controller.insert(serde_json::from_value(policy["artifact"].clone())?);
        }
        for team in ["red", "blue"] {
            for field in ["controller", "evidenceReport"] {
                if let Some(id) = report.pointer(&format!("/participants/{team}/{field}")) {
                    controller.insert(serde_json::from_value(id.clone())?);
                }
            }
        }
        if let Some(id) = report.pointer("/parentReport/artifact") {
            controller.insert(serde_json::from_value(id.clone())?);
        }
        if report["physical"].is_object() {
            match read(&parent.join("semantic-export.redb"), 128 * 1024 * 1024).await {
                Ok(bytes) => {
                    ensure!(
                        serde_json::to_value(digest(&bytes))?
                            == report["physical"]["semanticSnapshotSha256"],
                        "local native snapshot differs from stopped report"
                    );
                    let current = authorized(check, access).await?;
                    match tokio::time::timeout_at(
                        until,
                        uploader.upload(
                            &current,
                            "semantic",
                            "application/octet-stream",
                            bytes,
                            controller.clone(),
                        ),
                    )
                    .await
                    .context("evidence publication deadline expired")?
                    {
                        Ok(id) => {
                            report["outputs"]["semanticSnapshot"] = json!({"artifact":id,"sha256":report["physical"]["semanticSnapshotSha256"]})
                        }
                        Err(error) => {
                            authorized(check, access).await?;
                            if !terminal_member_failure(&error) {
                                return Err(error);
                            }
                            incomplete(&mut report, "semantic snapshot publication failed")?;
                        }
                    }
                }
                Err(_) => incomplete(&mut report, "semantic snapshot unavailable")?,
            }
            if report["outputs"].get("workerLog").is_some() {
                match read(&parent.join(LOG), 16 * 1024 * 1024).await {
                    Ok(bytes) => {
                        let current = authorized(check, access).await?;
                        let uploaded = tokio::time::timeout_at(
                            until,
                            uploader.upload(
                                &current,
                                "worker-log",
                                "text/plain",
                                bytes,
                                BTreeSet::new(),
                            ),
                        )
                        .await
                        .context("evidence publication deadline expired")?;
                        match uploaded {
                            Ok(id) => {
                                report["outputs"]["workerLog"]["artifact"] =
                                    serde_json::to_value(id)?
                            }
                            Err(error) => {
                                authorized(check, access).await?;
                                if !terminal_member_failure(&error) {
                                    return Err(error);
                                }
                                report["outputs"]
                                    .as_object_mut()
                                    .context("report outputs missing")?
                                    .remove("workerLog");
                                incomplete(&mut report, "worker diagnostic publication failed")?;
                            }
                        }
                    }
                    Err(_) => {
                        report["outputs"]
                            .as_object_mut()
                            .context("report outputs missing")?
                            .remove("workerLog");
                        incomplete(&mut report, "worker diagnostic unavailable")?;
                    }
                }
            }
        }
        // These bounded bytes were frozen outside the worker subtree after
        // confirmed leader cleanup and before READY. Reuse native caller checks
        // and idempotency on every retry, publishing the containing report last.
        for (field, kind, media, file, limit) in [
            (
                "recording",
                "recording",
                "application/json",
                NEXUS_RECORDING,
                NEXUS_RECORDING_LIMIT,
            ),
            (
                "checkpoint",
                "checkpoint",
                "application/octet-stream",
                "trained-controller.pt",
                128 * 1024 * 1024,
            ),
            ("video", "video", "video/mp4", VIDEO, VIDEO_LIMIT),
            (
                "frameTimeMap",
                "frame-map",
                "application/x-ndjson",
                FRAMES,
                FRAME_LIMIT,
            ),
        ] {
            if report["outputs"].get(field).is_none() {
                continue;
            }
            match read(&parent.join(file), limit).await {
                Ok(bytes) => {
                    ensure!(
                        serde_json::to_value(digest(&bytes))? == report["outputs"][field]["sha256"],
                        "frozen recording differs from stopped report"
                    );
                    if field == "recording" {
                        ensure!(
                            report["outputs"][field]["size"].as_u64() == Some(bytes.len() as u64),
                            "frozen recording size differs from stopped report"
                        );
                    }
                    let current = authorized(check, access).await?;
                    match tokio::time::timeout_at(
                        until,
                        uploader.upload(&current, kind, media, bytes, controller.clone()),
                    )
                    .await
                    .context("evidence publication deadline expired")?
                    {
                        Ok(id) => report["outputs"][field]["artifact"] = serde_json::to_value(id)?,
                        Err(error) => {
                            authorized(check, access).await?;
                            if !terminal_member_failure(&error) {
                                return Err(error);
                            }
                            report["outputs"]
                                .as_object_mut()
                                .context("report outputs missing")?
                                .remove(field);
                            incomplete(
                                &mut report,
                                match field {
                                    "checkpoint" => "checkpoint publication failed",
                                    "recording" => "recording publication failed",
                                    "video" => "video publication failed",
                                    _ => "frame-map publication failed",
                                },
                            )?;
                        }
                    }
                }
                Err(_) => {
                    report["outputs"]
                        .as_object_mut()
                        .context("report outputs missing")?
                        .remove(field);
                    incomplete(
                        &mut report,
                        match field {
                            "checkpoint" => "frozen checkpoint unavailable",
                            "recording" => "frozen recording unavailable",
                            "video" => "frozen video unavailable",
                            _ => "frozen frame map unavailable",
                        },
                    )?;
                }
            }
        }
        // Trial films/maps remain independently granted members. The native
        // semantic snapshot above contains the complete caller-owned batch.
        for (id, video_kind, map_kind) in TRIAL_OUTPUTS {
            let Some(index) = report["outputs"]["trials"]
                .as_array()
                .and_then(|rows| rows.iter().position(|row| row["trialId"] == id))
            else {
                continue;
            };
            for (field, kind, media, extension, limit) in [
                ("video", video_kind, "video/mp4", "mp4", VIDEO_LIMIT),
                (
                    "frameTimeMap",
                    map_kind,
                    "application/x-ndjson",
                    "jsonl",
                    FRAME_LIMIT,
                ),
            ] {
                let bytes = read(&parent.join(format!("{kind}.{extension}")), limit).await;
                let result = match bytes {
                    Ok(bytes) => {
                        ensure!(
                            serde_json::to_value(digest(&bytes))?
                                == report["outputs"]["trials"][index][field]["sha256"],
                            "frozen trial evidence differs from stopped report"
                        );
                        let current = authorized(check, access).await?;
                        Some(
                            tokio::time::timeout_at(
                                until,
                                uploader.upload(&current, kind, media, bytes, controller.clone()),
                            )
                            .await
                            .context("trial evidence publication deadline expired")?,
                        )
                    }
                    Err(_) => None,
                };
                match result {
                    Some(Ok(artifact)) => {
                        report["outputs"]["trials"][index][field]["artifact"] = json!(artifact)
                    }
                    Some(Err(error)) => {
                        authorized(check, access).await?;
                        if !terminal_member_failure(&error) {
                            return Err(error);
                        }
                        report["outputs"]["trials"][index]
                            .as_object_mut()
                            .context("trial outputs missing")?
                            .remove(field);
                        incomplete(&mut report, &format!("{id} {field} publication failed"))?;
                    }
                    None => {
                        report["outputs"]["trials"][index]
                            .as_object_mut()
                            .context("trial outputs missing")?
                            .remove(field);
                        incomplete(&mut report, &format!("{id} frozen {field} unavailable"))?;
                    }
                }
            }
        }
        let bytes = serde_json::to_vec_pretty(&report)?;
        ensure!(
            bytes.len() <= REPORT_LIMIT,
            "final report exceeds its bound"
        );
        authorized(check, access).await?;
        atomic(&frozen, &bytes).await?;
        bytes
    };
    let report = bound_report(&bytes, access.task)?;
    let mut derived = BTreeSet::new();
    if let Some(id) = report.pointer("/parentReport/artifact") {
        derived.insert(serde_json::from_value(id.clone())?);
    }
    if let Some(id) = report
        .pointer("/controller/artifact")
        .filter(|id| !id.is_null())
    {
        derived.insert(serde_json::from_value(id.clone())?);
    }
    for policy in report["dependentPolicies"].as_array().into_iter().flatten() {
        derived.insert(serde_json::from_value(policy["artifact"].clone())?);
    }
    for team in ["red", "blue"] {
        for field in ["controller", "evidenceReport"] {
            if let Some(id) = report.pointer(&format!("/participants/{team}/{field}")) {
                derived.insert(serde_json::from_value(id.clone())?);
            }
        }
    }
    for member in report["outputs"]
        .as_object()
        .context("report outputs missing")?
        .values()
    {
        if let Some(id) = member.get("artifact") {
            derived.insert(serde_json::from_value(id.clone())?);
        }
    }
    for trial in report["outputs"]["trials"].as_array().into_iter().flatten() {
        for field in ["video", "frameTimeMap"] {
            if let Some(id) = trial[field].get("artifact") {
                derived.insert(serde_json::from_value(id.clone())?);
            }
        }
    }
    let current = authorized(check, access).await?;
    let id = tokio::time::timeout_at(
        until,
        uploader.upload(&current, "report", "application/json", bytes, derived),
    )
    .await
    .context("evidence publication deadline expired")??;
    atomic(&parent.join(RECEIPT), id.to_string().as_bytes()).await?;
    finish(parent, id, &report, lock).await
}

async fn finish(
    parent: &Path,
    id: ArtifactId,
    report: &Value,
    lock: Arc<File>,
) -> Result<Published> {
    let mut result = completed(id, report)?;
    if !result.incomplete && report["executionGateClosed"] == false {
        let parent = parent.to_owned();
        // Still under the native per-invocation file lock, so simultaneous
        // retries cannot race removing the same heavy scratch.
        result.cleanup_error = tokio::task::spawn_blocking(move || {
            // Keep the OS lock even if this request times out/disconnects
            // while blocking cleanup is still running.
            let _lock = lock;
            crate::work::release_scratch(&parent)
        })
        .await?
        .err()
        .map(|error| error.to_string());
    }
    Ok(result)
}

fn completed(id: ArtifactId, report: &Value) -> Result<Published> {
    let pose_recording = report
        .pointer("/outputs/recording/artifact")
        .cloned()
        .map(serde_json::from_value::<ArtifactId>)
        .transpose()?;
    let mut members = Vec::new();
    for name in ["semanticSnapshot", "workerLog", "video", "frameTimeMap"] {
        if let Some(id) = report["outputs"]
            .get(name)
            .and_then(|member| member.get("artifact"))
        {
            members.push(serde_json::from_value(id.clone())?);
        }
    }
    members.extend(pose_recording);
    for trial in report["outputs"]["trials"].as_array().into_iter().flatten() {
        for field in ["video", "frameTimeMap"] {
            if let Some(id) = trial[field].get("artifact") {
                members.push(serde_json::from_value(id.clone())?);
            }
        }
    }
    Ok(Published {
        product: RunCompleted {
            report: id,
            report_uri: ArtifactResource::artifact(id).to_uri()?,
            members,
            pose_recording,
            mission_outcome: crate::runs::retained_outcome(report)
                .unwrap_or("unavailable")
                .to_owned(),
        },
        incomplete: report["incompleteOutputs"]
            .as_array()
            .is_none_or(|values| !values.is_empty()),
        cleanup_error: None,
    })
}

pub(crate) fn keep(name: &std::ffi::OsStr) -> bool {
    [READY, FINAL, RECEIPT, LOCK]
        .iter()
        .any(|kept| name == std::ffi::OsStr::new(kept))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use veoveo_hub_sdk::client::CallError;

    // Synthetic publication bytes only: neither a valid redb database nor
    // physical evidence. Native semantic/physics qualification is separate.
    const SNAPSHOT: &[u8] = b"synthetic native-export publication fixture";
    #[derive(Clone)]
    struct Call {
        authority: &'static str,
        kind: &'static str,
        access: Access,
        derived: BTreeSet<ArtifactId>,
    }
    #[derive(Default)]
    struct Provider {
        records: Mutex<std::collections::BTreeMap<&'static str, (ArtifactId, Vec<u8>)>>,
        calls: Mutex<Vec<Call>>,
    }
    struct Fake {
        provider: Arc<Provider>,
        authority: &'static str,
        fail: Mutex<Option<(&'static str, bool)>>,
        terminal: bool,
        delay: Duration,
    }
    impl Fake {
        fn new(provider: Arc<Provider>, authority: &'static str) -> Self {
            Self {
                provider,
                authority,
                fail: Mutex::new(None),
                terminal: false,
                delay: Duration::ZERO,
            }
        }
    }
    impl Upload for Fake {
        fn upload<'a>(
            &'a self,
            access: &'a Access,
            kind: &'static str,
            _media: &'static str,
            bytes: Vec<u8>,
            derived: BTreeSet<ArtifactId>,
        ) -> Pin<Box<dyn Future<Output = Result<ArtifactId>> + Send + 'a>> {
            Box::pin(async move {
                self.provider.calls.lock().unwrap().push(Call {
                    authority: self.authority,
                    kind,
                    access: access.clone(),
                    derived,
                });
                let failure = {
                    let mut failure = self.fail.lock().unwrap();
                    if failure
                        .as_ref()
                        .is_some_and(|(selected, _)| *selected == kind)
                    {
                        failure.take()
                    } else {
                        None
                    }
                };
                if self.terminal && failure.is_some() {
                    return Err(ArtifactClientError::TooLarge { limit: 1 }.into());
                }
                if failure == Some((kind, false)) {
                    return Err(CallError::NoCallerBearer.into());
                }
                tokio::time::sleep(self.delay).await;
                let id = {
                    let mut records = self.provider.records.lock().unwrap();
                    let (id, first) = records
                        .entry(kind)
                        .or_insert_with(|| (ArtifactId::new(), bytes.clone()));
                    assert_eq!(
                        *first, bytes,
                        "idempotency must not hide changed report bytes"
                    );
                    *id
                };
                if failure == Some((kind, true)) {
                    return Err(
                        CallError::Transport("synthetic disconnected response".into()).into(),
                    );
                }
                Ok(id)
            })
        }
    }

    async fn fixture() -> (tempfile::TempDir, Access, ArtifactId) {
        let dir = tempfile::tempdir().unwrap();
        let access = Access {
            task: TaskId::new(),
            labels: BTreeSet::from([DataLabelId::parse("original-label").unwrap()]),
        };
        let controller = ArtifactId::new();
        let report = json!({
            "format":"https://veoveo.ai/formats/simulation-run", "taskId":access.task,
            "controller":{"artifact":controller}, "executionGateClosed":false,
            "physical":{"workerCleanup":"stdin_closed_exited","workerExitSuccess":true,"semanticSnapshotSha256":digest(SNAPSHOT),"mission":{"status":"cancelled"}},
            "outputs":{"workerLog":{"truncated":false}}, "incompleteOutputs":[]
        });
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        tokio::fs::write(dir.path().join("semantic-export.redb"), SNAPSHOT)
            .await
            .unwrap();
        tokio::fs::write(dir.path().join(LOG), b"synthetic diagnostic")
            .await
            .unwrap();
        tokio::fs::create_dir(dir.path().join("worker"))
            .await
            .unwrap();
        tokio::fs::write(dir.path().join("worker/input"), b"synthetic input")
            .await
            .unwrap();
        (dir, access, controller)
    }
    fn deadline() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(5)
    }

    #[tokio::test]
    async fn nexus_publication_deadline_keeps_exact_pose_bytes_for_authorized_retry() {
        let directory = tempfile::tempdir().unwrap();
        let access = Access {
            task: TaskId::new(),
            labels: BTreeSet::new(),
        };
        let bytes = br#"{"synthetic":"pose publication fixture"}"#;
        let report = json!({
            "format":"https://veoveo.ai/formats/simulation-run", "taskId":access.task,
            "invocationId":access.task.as_uuid(), "backend":"nexus", "nexusStopped":true,
            "executionGateClosed":false,
            "physical":{"mission":{"status":"completed"},"semanticSnapshotSha256":digest(SNAPSHOT)},
            "outputs":{"recording":{"size":bytes.len(),"sha256":digest(bytes)}},
            "incompleteOutputs":[]
        });
        atomic(
            &directory.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        atomic(&directory.path().join(NEXUS_RECORDING), bytes)
            .await
            .unwrap();
        atomic(&directory.path().join("semantic-export.redb"), SNAPSHOT)
            .await
            .unwrap();
        let provider = Arc::new(Provider::default());
        let mut initial = Fake::new(provider.clone(), "initial-task-owner");
        initial.delay = Duration::from_secs(2);
        let timeout = publish(
            directory.path(),
            &access,
            &initial,
            || std::future::ready(Ok(access.clone())),
            tokio::time::Instant::now() + Duration::from_millis(20),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&timeout), "deadline");
        assert!(receipt(directory.path()).await.unwrap().is_none());
        assert_eq!(
            read(
                &directory.path().join(NEXUS_RECORDING),
                NEXUS_RECORDING_LIMIT
            )
            .await
            .unwrap(),
            bytes
        );
        let uploader = Fake::new(provider.clone(), "current-owner");
        let before_refusal = provider.calls.lock().unwrap().len();
        let refused = publish(
            directory.path(),
            &access,
            &uploader,
            || std::future::ready(Err(AuthorityUnavailable.into())),
            deadline(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&refused), "owner-authorization");
        assert_eq!(provider.calls.lock().unwrap().len(), before_refusal);
        let result = publish(
            directory.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(
            receipt(directory.path()).await.unwrap(),
            Some(result.product.report)
        );
        let after_publication = provider.calls.lock().unwrap().len();
        let retry = publish(
            directory.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(retry.product.report, result.product.report);
        assert_eq!(provider.calls.lock().unwrap().len(), after_publication);
        let records = provider.records.lock().unwrap();
        let (recording, uploaded) = &records["recording"];
        let report: Value = serde_json::from_slice(&records["report"].1).unwrap();
        assert_eq!(uploaded, bytes);
        assert_eq!(result.product.pose_recording, Some(*recording));
        assert!(result.product.members.contains(recording));
        assert_eq!(
            report["outputs"]["recording"]["artifact"],
            serde_json::to_value(recording).unwrap()
        );
        assert!(!result.incomplete);
    }

    #[test]
    fn cancelled_source_verification_has_no_fabricated_worker_or_mission() {
        let mut report = json!({"physical":null,"sourcePlan":{"project":"synthetic"},"workerDispatchAttempted":false,"prePhysicsOutcome":"cancelled","executionGateClosed":false});
        assert!(stopped(&report));
        assert_eq!(crate::runs::retained_outcome(&report), Some("cancelled"));
        report["workerDispatchAttempted"] = json!(true);
        assert!(!stopped(&report));
        assert_eq!(crate::runs::retained_outcome(&report), None);
        report["workerDispatchAttempted"] = json!(false);
        report["sourcePlan"] = Value::Null;
        assert!(!stopped(&report));
    }

    #[tokio::test]
    async fn dependent_policy_is_retained_in_media_and_report_native_lineage() {
        let (dir, access, controller) = fixture().await;
        let walker = ArtifactId::new();
        let mut report: Value =
            serde_json::from_slice(&read(&dir.path().join(READY), REPORT_LIMIT).await.unwrap())
                .unwrap();
        report["dependentPolicies"] = json!([{"field":"actions.walker.policy_path","artifact":walker,"sha256":digest(b"synthetic walker"),"format":"torchscript"}]);
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-owner");
        publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        let calls = provider.calls.lock().unwrap();
        assert!(calls.first().unwrap().derived.contains(&walker));
        assert!(calls.last().unwrap().derived.contains(&walker));
        assert!(calls.last().unwrap().derived.contains(&controller));
    }

    #[tokio::test]
    async fn explicit_parent_is_retained_in_report_and_native_artifact_derivation() {
        let (dir, access, controller) = fixture().await;
        let parent = ArtifactId::new();
        let mut report = ready(dir.path(), access.task).await.unwrap().unwrap();
        report["parentReport"] = json!({"artifact":parent,"sha256":digest(b"synthetic parent")});
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-owner");
        publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        let calls = provider.calls.lock().unwrap();
        assert_eq!(calls[0].derived, BTreeSet::from([controller, parent]));
        assert!(calls.last().unwrap().derived.contains(&parent));
        assert!(calls.iter().all(|call| call.access == access));
        let records = provider.records.lock().unwrap();
        let retained: Value = serde_json::from_slice(&records["report"].1).unwrap();
        assert_eq!(retained["parentReport"]["artifact"], json!(parent));
    }

    #[test]
    fn readable_report_metadata_uses_only_the_selected_scenario_and_participant() {
        let access = Access {
            task: TaskId::new(),
            labels: BTreeSet::new(),
        };
        let report = json!({"replay":{"arguments":{"scenario":"scenarios/locomotion-a1.json"}},
            "selection":{"robot":{"name":"A1"}},"physical":{"mission":{"status":"failed"}},
            "inputs":{"files":[{"path":"library/robots/go2.urdf"}]}});
        let metadata =
            output_metadata(&access, "report", &serde_json::to_vec(&report).unwrap()).unwrap();
        assert_eq!(metadata.as_object()["scenarioName"], "locomotion a1");
        assert_eq!(metadata.as_object()["outcome"], "failed");
        assert_eq!(metadata.as_object()["participant"], "A1");
        assert_eq!(metadata.as_object()["product"], "report");
        assert!(!metadata.as_object().contains_key("robot"));
    }

    #[tokio::test]
    async fn missing_frozen_checkpoint_names_the_lost_member_in_the_retained_report() {
        let (dir, access, _) = fixture().await;
        let mut report: Value =
            serde_json::from_slice(&read(&dir.path().join(READY), REPORT_LIMIT).await.unwrap())
                .unwrap();
        report["controller"] = Value::Null;
        report["physical"]["mission"]["status"] = "completed".into();
        report["outputs"]["checkpoint"] = json!({"sha256":digest(b"missing checkpoint")});
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        let provider = Arc::new(Provider::default());
        let current = Fake::new(provider.clone(), "current-owner");
        let published = publish(
            dir.path(),
            &access,
            &current,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(published.incomplete);
        let records = provider.records.lock().unwrap();
        let retained: Value = serde_json::from_slice(&records.get("report").unwrap().1).unwrap();
        assert!(retained["outputs"].get("checkpoint").is_none());
        assert!(
            retained["incompleteOutputs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == "frozen checkpoint unavailable")
        );
    }

    #[tokio::test]
    async fn native_training_checkpoint_publishes_without_a_fabricated_parent_controller() {
        let (dir, access, _) = fixture().await;
        let mut report: Value =
            serde_json::from_slice(&read(&dir.path().join(READY), REPORT_LIMIT).await.unwrap())
                .unwrap();
        report["controller"] = Value::Null;
        report["physical"]["mission"]["status"] = "completed".into();
        report["outputs"]["checkpoint"] = json!({"sha256":digest(b"synthetic checkpoint bytes")});
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        tokio::fs::write(
            dir.path().join("trained-controller.pt"),
            b"synthetic checkpoint bytes",
        )
        .await
        .unwrap();
        let provider = Arc::new(Provider::default());
        let current = Fake::new(provider.clone(), "current-owner");
        let published = publish(
            dir.path(),
            &access,
            &current,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(published.product.mission_outcome, "completed");
        let calls = provider.calls.lock().unwrap();
        let checkpoint = calls.iter().find(|call| call.kind == "checkpoint").unwrap();
        assert!(checkpoint.derived.is_empty());
        let final_report = calls.iter().find(|call| call.kind == "report").unwrap();
        assert_eq!(final_report.derived.len(), 3);
    }

    #[tokio::test]
    async fn current_request_publishes_original_labels_and_native_lineage_then_retries_without_io()
    {
        let (dir, access, controller) = fixture().await;
        let provider = Arc::new(Provider::default());
        let current = Fake::new(provider.clone(), "incoming-owner-request");
        let result = publish(
            dir.path(),
            &access,
            &current,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(!result.incomplete);
        assert!(result.cleanup_error.is_none());
        assert_eq!(result.product.mission_outcome, "cancelled");
        let again = publish(
            dir.path(),
            &access,
            &current,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(result.product.report, again.product.report);
        let calls = provider.calls.lock().unwrap();
        assert_eq!(
            calls.iter().map(|call| call.kind).collect::<Vec<_>>(),
            ["semantic", "worker-log", "report"]
        );
        for call in calls.iter() {
            assert_eq!(call.authority, "incoming-owner-request");
            assert_eq!(call.access, access);
        }
        assert_eq!(calls[0].derived, BTreeSet::from([controller]));
        assert!(calls[2].derived.contains(&controller));
        assert_eq!(calls[2].derived.len(), 3);
        let records = provider.records.lock().unwrap();
        assert_eq!(
            result.product.members,
            [records["semantic"].0, records["worker-log"].0]
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 4);
        assert!(!dir.path().join("worker").exists());
    }

    async fn recording_fixture() -> (tempfile::TempDir, Access, ArtifactId) {
        let (dir, access, controller) = fixture().await;
        // Deliberately synthetic publication bytes, not a camera or encoded video.
        let video = b"synthetic compressed-video publication fixture";
        let frames = b"synthetic frame-map publication fixture";
        atomic(&dir.path().join(VIDEO), video).await.unwrap();
        atomic(&dir.path().join(FRAMES), frames).await.unwrap();
        let mut report = ready(dir.path(), access.task).await.unwrap().unwrap();
        report["outputs"]["video"] = json!({"sha256":digest(video)});
        report["outputs"]["frameTimeMap"] = json!({"sha256":digest(frames)});
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        (dir, access, controller)
    }

    #[tokio::test]
    async fn cancelled_recording_retries_lost_upload_with_current_authority_and_report_last() {
        let (dir, access, controller) = recording_fixture().await;
        let provider = Arc::new(Provider::default());
        let first = Fake::new(provider.clone(), "first-current-cancel-request");
        *first.fail.lock().unwrap() = Some(("video", true));
        assert!(
            publish(
                dir.path(),
                &access,
                &first,
                || std::future::ready(Ok(access.clone())),
                deadline()
            )
            .await
            .is_err()
        );
        assert!(!dir.path().join(FINAL).exists());
        assert!(dir.path().join(VIDEO).exists());
        let retry = Fake::new(provider.clone(), "retry-current-cancel-request");
        let result = publish(
            dir.path(),
            &access,
            &retry,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.product.members.len(), 4);
        let calls = provider.calls.lock().unwrap();
        assert_eq!(
            calls.iter().map(|call| call.kind).collect::<Vec<_>>(),
            [
                "semantic",
                "worker-log",
                "video",
                "semantic",
                "worker-log",
                "video",
                "frame-map",
                "report"
            ]
        );
        assert!(calls.iter().all(|call| call.access == access));
        assert_eq!(calls[5].authority, "retry-current-cancel-request");
        assert_eq!(calls[5].derived, BTreeSet::from([controller]));
        assert_eq!(calls.last().unwrap().derived.len(), 5);
        assert!(!dir.path().join(VIDEO).exists());
        assert!(!dir.path().join(FRAMES).exists());
        let records = provider.records.lock().unwrap();
        let report: Value = serde_json::from_slice(&records["report"].1).unwrap();
        assert_eq!(
            report["outputs"]["video"]["artifact"],
            json!(records["video"].0)
        );
        assert_eq!(
            report["outputs"]["frameTimeMap"]["artifact"],
            json!(records["frame-map"].0)
        );
    }

    #[tokio::test]
    async fn paired_trial_members_retry_with_current_authority_and_keep_batch_snapshot_visibility()
    {
        let (dir, access, _) = fixture().await;
        let mut report = ready(dir.path(), access.task).await.unwrap().unwrap();
        let mut trials = Vec::new();
        for (id, video, map) in TRIAL_OUTPUTS {
            let movie = format!("synthetic compressed packets for {id}").into_bytes();
            let frames = format!("synthetic frame metadata for {id}").into_bytes();
            atomic(&dir.path().join(format!("{video}.mp4")), &movie)
                .await
                .unwrap();
            atomic(&dir.path().join(format!("{map}.jsonl")), &frames)
                .await
                .unwrap();
            trials.push(json!({"trialId":id,"video":{"sha256":digest(&movie)},"frameTimeMap":{"sha256":digest(&frames)}}));
        }
        report["outputs"]["trials"] = json!(trials);
        report["physical"]["mission"]["semanticSnapshotVisibility"] =
            json!("caller_owned_batch_all_four_live_refs");
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        let provider = Arc::new(Provider::default());
        let first = Fake::new(provider.clone(), "first-current-owner");
        *first.fail.lock().unwrap() = Some(("trial-0002-video", true));
        assert!(
            publish(
                dir.path(),
                &access,
                &first,
                || std::future::ready(Ok(access.clone())),
                deadline()
            )
            .await
            .is_err()
        );
        assert!(!dir.path().join(FINAL).exists());
        let retry = Fake::new(provider.clone(), "retry-current-owner");
        let completed = publish(
            dir.path(),
            &access,
            &retry,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(!completed.incomplete);
        assert_eq!(completed.product.members.len(), 10);
        let records = provider.records.lock().unwrap();
        let retained: Value = serde_json::from_slice(&records["report"].1).unwrap();
        assert_eq!(
            retained["physical"]["mission"]["semanticSnapshotVisibility"],
            "caller_owned_batch_all_four_live_refs"
        );
        for (index, (_, video, map)) in TRIAL_OUTPUTS.iter().enumerate() {
            assert_eq!(
                retained["outputs"]["trials"][index]["video"]["artifact"],
                json!(records[video].0)
            );
            assert_eq!(
                retained["outputs"]["trials"][index]["frameTimeMap"]["artifact"],
                json!(records[map].0)
            );
        }
        assert_eq!(
            provider.calls.lock().unwrap().last().unwrap().kind,
            "report"
        );
    }

    #[tokio::test]
    async fn unavailable_recording_member_is_explicit_and_does_not_invent_media() {
        let (dir, access, _) = recording_fixture().await;
        tokio::fs::remove_file(dir.path().join(VIDEO))
            .await
            .unwrap();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-owner-request");
        let result = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(result.incomplete);
        let records = provider.records.lock().unwrap();
        assert!(!records.contains_key("video"));
        let report: Value = serde_json::from_slice(&records["report"].1).unwrap();
        assert!(report["outputs"].get("video").is_none());
        assert!(!report["incompleteOutputs"].as_array().unwrap().is_empty());
        // Missing output preserves diagnosable invocation scratch.
        assert!(dir.path().join("worker").exists());
    }

    #[tokio::test]
    async fn revoked_or_different_owner_cannot_touch_pending_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let access = Access {
            task: TaskId::new(),
            labels: BTreeSet::new(),
        };
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "denied-request");
        let error = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Err(AuthorityUnavailable.into())),
            deadline(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&error), "owner-authorization");
        let other = Access {
            task: TaskId::new(),
            labels: BTreeSet::new(),
        };
        assert!(
            publish(
                dir.path(),
                &access,
                &uploader,
                || std::future::ready(Ok(other.clone())),
                deadline()
            )
            .await
            .is_err()
        );
        assert!(provider.calls.lock().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn changed_original_labels_are_refused() {
        let (dir, access, _) = fixture().await;
        let mut changed = access.clone();
        changed.labels.clear();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-request");
        assert!(
            publish(
                dir.path(),
                &access,
                &uploader,
                || std::future::ready(Ok(changed.clone())),
                deadline()
            )
            .await
            .is_err()
        );
        assert!(provider.calls.lock().unwrap().is_empty());
        assert!(!dir.path().join(FINAL).exists());
    }

    #[tokio::test]
    async fn task_grant_loss_mid_members_leaves_retryable_bytes_for_current_request() {
        let (dir, access, _) = fixture().await;
        let provider = Arc::new(Provider::default());
        let old = Fake::new(provider.clone(), "original-task");
        *old.fail.lock().unwrap() = Some(("worker-log", false));
        assert!(
            publish(
                dir.path(),
                &access,
                &old,
                || std::future::ready(Ok(access.clone())),
                deadline()
            )
            .await
            .is_err()
        );
        assert!(!dir.path().join(FINAL).exists());
        assert!(!dir.path().join(RECEIPT).exists());
        assert!(dir.path().join("semantic-export.redb").exists());
        let current = Fake::new(provider.clone(), "incoming-owner-request");
        let result = publish(
            dir.path(),
            &access,
            &current,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(!result.incomplete);
        assert_eq!(
            provider.calls.lock().unwrap().last().unwrap().authority,
            "incoming-owner-request"
        );
    }

    #[tokio::test]
    async fn native_ownership_is_rechecked_between_member_uploads() {
        let (dir, access, _) = fixture().await;
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-request");
        let error = publish(
            dir.path(),
            &access,
            &uploader,
            || {
                let revoked = !provider.calls.lock().unwrap().is_empty();
                std::future::ready(if revoked {
                    Err(AuthorityUnavailable.into())
                } else {
                    Ok(access.clone())
                })
            },
            deadline(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&error), "owner-authorization");
        assert_eq!(provider.calls.lock().unwrap().len(), 1);
        assert!(!dir.path().join(FINAL).exists());
    }

    #[tokio::test]
    async fn lost_report_response_reuses_exact_frozen_bytes_and_preserves_completed_mission() {
        for outcome in ["completed", "failed"] {
            let (dir, access, _) = fixture().await;
            let mut report = ready(dir.path(), access.task).await.unwrap().unwrap();
            report["physical"]["mission"]["status"] = json!(outcome);
            atomic(
                &dir.path().join(READY),
                &serde_json::to_vec(&report).unwrap(),
            )
            .await
            .unwrap();
            let provider = Arc::new(Provider::default());
            let original = Fake::new(provider.clone(), "original-task");
            *original.fail.lock().unwrap() = Some(("report", true));
            assert!(
                publish(
                    dir.path(),
                    &access,
                    &original,
                    || std::future::ready(Ok(access.clone())),
                    deadline()
                )
                .await
                .is_err()
            );
            let frozen = std::fs::read(dir.path().join(FINAL)).unwrap();
            report["physical"]["mission"]["status"] = json!("cancelled");
            atomic(
                &dir.path().join(READY),
                &serde_json::to_vec(&report).unwrap(),
            )
            .await
            .unwrap();
            let current = Fake::new(provider.clone(), "incoming-owner-request");
            let result = publish(
                dir.path(),
                &access,
                &current,
                || std::future::ready(Ok(access.clone())),
                deadline(),
            )
            .await
            .unwrap();
            assert_eq!(result.product.mission_outcome, outcome);
            assert_eq!(std::fs::read(dir.path().join(FINAL)).unwrap(), frozen);
            assert_eq!(
                provider
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|call| call.kind == "semantic")
                    .count(),
                1
            );
        }
    }

    #[tokio::test]
    async fn simultaneous_retries_serialize_publication_and_post_receipt_cleanup() {
        let (dir, access, _) = fixture().await;
        let provider = Arc::new(Provider::default());
        let mut uploader = Fake::new(provider.clone(), "incoming-owner-request");
        uploader.delay = Duration::from_millis(10);
        let first = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        );
        let second = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        );
        let (first, second) = tokio::join!(first, second);
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(first.product.report, second.product.report);
        assert!(first.cleanup_error.is_none());
        assert!(second.cleanup_error.is_none());
        assert_eq!(provider.calls.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn waiting_on_a_publisher_is_bounded_and_rechecks_revocation() {
        let (dir, access, _) = fixture().await;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.path().join(LOCK))
            .unwrap();
        lock.try_lock().unwrap();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-request");
        let checks = AtomicUsize::new(0);
        let error = publish(
            dir.path(),
            &access,
            &uploader,
            || {
                std::future::ready(if checks.fetch_add(1, Ordering::SeqCst) >= 2 {
                    Err(AuthorityUnavailable.into())
                } else {
                    Ok(access.clone())
                })
            },
            deadline(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&error), "owner-authorization");
        let error = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            tokio::time::Instant::now() + Duration::from_millis(20),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&error), "deadline");
        assert!(provider.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn receipt_read_errors_are_not_treated_as_an_absent_receipt() {
        let (dir, access, _) = fixture().await;
        tokio::fs::create_dir(dir.path().join(RECEIPT))
            .await
            .unwrap();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "current-request");
        let error = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&error), "local-evidence-io");
        assert!(provider.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn interrupted_inflight_publication_releases_lock_for_a_fresh_authorized_request() {
        let (dir, access, _) = fixture().await;
        let provider = Arc::new(Provider::default());
        let mut interrupted = Fake::new(provider.clone(), "interrupted-request");
        interrupted.delay = Duration::from_secs(2);
        let started = tokio::time::Instant::now();
        let error = publish(
            dir.path(),
            &access,
            &interrupted,
            || std::future::ready(Ok(access.clone())),
            started + Duration::from_millis(20),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(failure_class(&error), "deadline");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!dir.path().join(FINAL).exists());
        let current = Fake::new(provider.clone(), "fresh-owner-request");
        let result = publish(
            dir.path(),
            &access,
            &current,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(!result.incomplete);
        assert!(result.cleanup_error.is_none());
        assert_eq!(
            provider.calls.lock().unwrap().last().unwrap().authority,
            "fresh-owner-request"
        );
    }

    #[tokio::test]
    async fn optional_local_diagnostic_and_terminal_member_failures_keep_partial_report() {
        for local_missing in [true, false] {
            let (dir, access, _) = fixture().await;
            let provider = Arc::new(Provider::default());
            let mut uploader = Fake::new(provider.clone(), "current-request");
            if local_missing {
                // A directory causes a bounded local read failure on supported platforms.
                tokio::fs::remove_file(dir.path().join(LOG)).await.unwrap();
                tokio::fs::create_dir(dir.path().join(LOG)).await.unwrap();
            } else {
                *uploader.fail.lock().unwrap() = Some(("worker-log", false));
                uploader.terminal = true;
            }
            let result = publish(
                dir.path(),
                &access,
                &uploader,
                || std::future::ready(Ok(access.clone())),
                deadline(),
            )
            .await
            .unwrap();
            assert!(result.incomplete);
            assert!(dir.path().join("semantic-export.redb").exists());
            assert_eq!(result.product.members.len(), 1);
            let records = provider.records.lock().unwrap();
            let report: Value = serde_json::from_slice(&records["report"].1).unwrap();
            assert_eq!(report["incompleteOutputs"].as_array().unwrap().len(), 1);
            assert!(report["outputs"].get("workerLog").is_none());
        }
    }

    #[tokio::test]
    async fn evidence_must_match_the_authorized_task_and_confirmed_worker_stop() {
        let (dir, access, _) = fixture().await;
        assert!(ready(dir.path(), TaskId::new()).await.is_err());
        let mut report = ready(dir.path(), access.task).await.unwrap().unwrap();
        assert!(stopped(&report));
        report["physical"]["workerExitSuccess"] = Value::Null;
        assert!(!stopped(&report));
        report["physical"]["workerExitSuccess"] = json!(false);
        assert!(stopped(&report));
        report["executionGateClosed"] = json!(true);
        assert!(!stopped(&report));
    }

    #[tokio::test]
    async fn live_authority_can_retain_unconfirmed_cleanup_without_releasing_quarantine() {
        let (dir, access, _) = fixture().await;
        let mut report = ready(dir.path(), access.task).await.unwrap().unwrap();
        report["executionGateClosed"] = json!(true);
        report["physical"]["workerCleanup"] = json!("unconfirmed");
        report["physical"]["workerExitSuccess"] = Value::Null;
        report["infrastructureError"] = json!("owned worker cleanup is unconfirmed");
        assert!(!stopped(&report));
        atomic(
            &dir.path().join(READY),
            &serde_json::to_vec(&report).unwrap(),
        )
        .await
        .unwrap();
        let provider = Arc::new(Provider::default());
        let uploader = Fake::new(provider.clone(), "live-original-task");
        let result = publish(
            dir.path(),
            &access,
            &uploader,
            || std::future::ready(Ok(access.clone())),
            deadline(),
        )
        .await
        .unwrap();
        assert!(dir.path().join("worker/input").exists());
        assert!(dir.path().join("semantic-export.redb").exists());
        assert!(
            result
                .product
                .report_uri
                .as_str()
                .starts_with("artifact://")
        );
        let records = provider.records.lock().unwrap();
        let retained: Value = serde_json::from_slice(&records["report"].1).unwrap();
        assert_eq!(retained["executionGateClosed"], true);
        assert!(!stopped(&retained));
    }
}
