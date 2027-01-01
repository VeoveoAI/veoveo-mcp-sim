//! Run assets are established from exact recorded source bytes, not inventory heuristics.
use crate::{
    admission::{InputFile, Reader, SourceIdentity, safe_relative},
    api::{
        AssetViewLink, GoverningMission, NativeTrainingEnvironment, RunAssets, SourceLibrary,
        VerifiedAsset, VerifiedRunSelection,
    },
};
use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use rmcp::{RoleServer, service::RequestContext};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, future::Future, time::Duration};
use tokio::time::Instant;

/// One caller request owns this projection. It is never reused across requests.
pub(crate) struct SourceProjection<'a> {
    reader: &'a Reader,
    deadline: Instant,
    artifacts: &'a ArtifactClient,
    scene: tokio::sync::OnceCell<ScenePreview>,
    governing: tokio::sync::OnceCell<GoverningPreview>,
}

#[derive(Clone)]
struct ScenePreview {
    binding: crate::api::Digest,
    asset: Option<VerifiedAsset>,
    picture: Option<String>,
    issues: Vec<String>,
}

impl<'a> SourceProjection<'a> {
    pub(crate) fn new(reader: &'a Reader, artifacts: &'a ArtifactClient) -> Self {
        Self::before(reader, artifacts, Instant::now() + Duration::from_secs(30))
    }

    pub(crate) fn before(
        reader: &'a Reader,
        artifacts: &'a ArtifactClient,
        deadline: Instant,
    ) -> Self {
        Self {
            reader,
            deadline,
            artifacts,
            scene: tokio::sync::OnceCell::new(),
            governing: tokio::sync::OnceCell::new(),
        }
    }

    async fn governing(&self, files: &[InputFile], package: &str, role: &str) -> GoverningResult {
        // Validate the selected closure before sharing either its links or failure.
        let unavailable = |error: anyhow::Error| {
            log_source_failure(role, "governing-binding", &error);
            GoverningUnavailable::Unreadable
        };
        let inputs = governing_inputs(files, package).map_err(unavailable)?;
        let binding = governing_binding(&inputs, package).map_err(unavailable)?;
        shared_governing(self.deadline, role, &self.governing, &binding, || {
            governing_mission(self.reader, &inputs, package)
        })
        .await
    }

    async fn scene(
        &self,
        input: &InputFile,
        files: &[InputFile],
        role: &str,
    ) -> Result<ScenePreview> {
        let binding = crate::admission::digest(&serde_json::to_vec(&(input, files))?);
        shared_scene(&self.scene, &binding, || async {
            let mut preview = ScenePreview { binding: binding.clone(), asset: None, picture: None, issues: Vec::new() };
            let result = bounded_source(optional_deadline(self.deadline), role, "scene", async {
                ensure!(!self.reader.verified_input(input).await?.is_empty(), "scene source is empty");
                preview.asset = Some(reference(input)?);
                preview.picture = scene_presentation(self.reader, self.artifacts, input, files, preview.asset.as_mut().expect("verified scene")).await?;
                Ok(())
            }).await;
            if result.is_err() {
                preview.issues.push(if preview.asset.is_some() {
                    "The native stage preview is unavailable for this request. Verified source links remain usable."
                } else {
                    "The selected scene is unavailable for this request. Readable model and governing source remain usable."
                }.into());
            }
            preview
        }).await
    }
}

type GoverningResult = std::result::Result<GoverningMission, GoverningUnavailable>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GoverningUnavailable {
    Unreadable,
    TimedOut,
}

impl GoverningUnavailable {
    fn notice(self) -> &'static str {
        match self {
            Self::Unreadable => {
                "The governing mission source could not be read and verified for this request."
            }
            Self::TimedOut => {
                "The governing mission source did not finish for this request. Retry assets to check current access."
            }
        }
    }
}

struct GoverningPreview {
    binding: crate::api::Digest,
    result: GoverningResult,
}

#[derive(Debug, thiserror::Error)]
#[error("source projection deadline exceeded")]
struct SourceDeadline;

pub(crate) fn optional_deadline(deadline: Instant) -> Instant {
    deadline.min(Instant::now() + Duration::from_secs(8))
}

fn source_failure(error: &anyhow::Error) -> (&'static str, Option<i32>, Option<u16>) {
    if error.is::<SourceDeadline>() {
        return ("deadline", None, None);
    }
    if let Some(veoveo_hub_sdk::client::CallError::Rejected { code, .. }) = error.downcast_ref() {
        return ("native_rejected", Some(*code), None);
    }
    if let Some(error) = error.downcast_ref::<reqwest::Error>() {
        return (
            "http_transport",
            None,
            error.status().map(|status| status.as_u16()),
        );
    }
    ("unavailable", None, None)
}

fn log_source_failure(role: &str, phase: &'static str, error: &anyhow::Error) {
    let (failure_class, rpc_code, http_status) = source_failure(error);
    tracing::info!(role, phase, failure_class, rpc_code=?rpc_code, http_status=?http_status, "source context unavailable");
}

pub(crate) async fn bounded_source<T>(
    deadline: Instant,
    role: &str,
    phase: &'static str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    let result = if deadline <= Instant::now() {
        Err(SourceDeadline.into())
    } else {
        tokio::time::timeout_at(deadline, future)
            .await
            .unwrap_or_else(|_| Err(SourceDeadline.into()))
    };
    if let Err(error) = &result {
        log_source_failure(role, phase, error);
    }
    result
}

async fn bounded_governing(
    deadline: Instant,
    role: &str,
    future: impl Future<Output = Result<GoverningMission>>,
) -> GoverningResult {
    bounded_source(optional_deadline(deadline), role, "governing", future)
        .await
        .map_err(|error| {
            if error.is::<SourceDeadline>() {
                GoverningUnavailable::TimedOut
            } else {
                GoverningUnavailable::Unreadable
            }
        })
}

async fn shared_governing<F, Fut>(
    deadline: Instant,
    role: &str,
    cell: &tokio::sync::OnceCell<GoverningPreview>,
    binding: &crate::api::Digest,
    initialize: F,
) -> GoverningResult
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<GoverningMission>>,
{
    let preview = cell
        .get_or_init(|| async {
            GoverningPreview {
                binding: binding.clone(),
                result: bounded_governing(deadline, role, initialize()).await,
            }
        })
        .await;
    if &preview.binding == binding {
        preview.result.clone()
    } else {
        // At most two selected roles share this request. A distinct package gets
        // its own current-caller verification instead of another cached entry.
        bounded_governing(deadline, role, initialize()).await
    }
}

async fn shared_scene<F, Fut>(
    cell: &tokio::sync::OnceCell<ScenePreview>,
    binding: &crate::api::Digest,
    initialize: F,
) -> Result<ScenePreview>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ScenePreview>,
{
    let preview = cell.get_or_init(initialize).await;
    ensure!(
        &preview.binding == binding,
        "request scene projection binding differs"
    );
    Ok(preview.clone())
}

#[derive(Debug, thiserror::Error)]
#[error("asset source phase failed")]
struct SelectionPhase(&'static str);
pub(crate) fn failure_phase(error: &anyhow::Error) -> &'static str {
    error
        .downcast_ref::<SelectionPhase>()
        .map(|phase| phase.0)
        .unwrap_or("binding")
}
pub(crate) fn source_message(phase: &str) -> String {
    let component = match phase {
        "scenario" => "The scenario source",
        "robot" => "The robot source",
        "scene" => "The scene source",
        _ => "The recorded source binding",
    };
    format!(
        "{component} could not be read and verified for this request. Retry assets to check current access at the same recorded revision."
    )
}
use veoveo_hub_sdk::hosting::{ClientContext, ToolError};
use veoveo_mcp_artifact::{
    client::ArtifactClient,
    contract::{ArtifactId, ArtifactRecord, ArtifactState, ReadArtifact},
};

#[derive(Serialize, Deserialize)]
pub(crate) struct Scenario {
    #[serde(default)]
    pub(crate) scene: Option<String>,
    #[serde(default)]
    pub(crate) native_bindings: Vec<crate::contract::EpisodeBinding>,
    #[serde(default)]
    pub(crate) control: Option<String>,
    #[serde(default)]
    seed: Option<u64>,
    #[serde(default)]
    training: Option<TrainingBudget>,
    #[serde(default)]
    pub(crate) robot_asset: Option<String>,
    #[serde(default)]
    pub(crate) participants: Vec<ScenarioParticipant>,
    pub(crate) mission_package: String,
    #[serde(default, alias = "displayName")]
    display_name: Option<String>,
    #[serde(default)]
    acceptance: Option<Acceptance>,
    #[serde(default)]
    spawn_position_m: Option<[f64; 3]>,
    #[serde(default)]
    spawn_orientation_wxyz: Option<[f64; 4]>,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct ScenarioParticipant {
    pub(crate) team: String,
    pub(crate) robot_asset: String,
}
#[derive(Serialize, Deserialize)]
struct TrainingBudget {
    num_envs: u32,
    max_iterations: u64,
    #[serde(default)]
    rel_standing_envs: Option<f64>,
    #[serde(default)]
    wheel_vel_penalty_weight: Option<f64>,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
struct Acceptance {
    arrival_radius_m: f64,
    #[serde(default)]
    dwell_physics_steps: Option<u64>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Presentation {
    entry: String,
    files: BTreeMap<String, SourceFile>,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    preview: Option<Previews>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceFile {
    sha256: crate::api::Digest,
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(default)]
    git_blob: Option<String>,
}
#[derive(Clone, Deserialize)]
struct Previews {
    thumbnail: Option<Preview>,
    model: Option<Preview>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    artifact_id: ArtifactId,
    name: String,
    #[serde(default)]
    sha256: Option<crate::api::Digest>,
    #[serde(default)]
    git_blob: Option<String>,
}

pub async fn inspect(
    report: crate::api::RunInspection,
    trial: Option<&str>,
    context: RequestContext<RoleServer>,
    reader: Reader,
) -> Result<RunAssets, ToolError> {
    let artifacts = ArtifactClient::new(context.client()?, reqwest::Client::new());
    if trial.is_none() {
        inspect_report(report, reader, &artifacts).await
    } else {
        inspect_report_trial(report, reader, &artifacts, trial).await
    }
}

// A retained Task can now select a different terminal report. Its receipts
// belong only to the execution that was proved, even for a historical read.
fn nexus_definition(
    report: &crate::api::RunInspection,
    run: veoveo_types::TaskId,
    member: &crate::api::evidence::MemberReceipt,
    recording: ArtifactId,
    scenario: &crate::api::evidence::InputSource,
) -> Option<VerifiedAsset> {
    if report.report != member.artifact
        || report.sha256 != member.sha256
        || report.pose_recording != Some(recording)
        || report.document["taskId"] != run.to_string()
        || report.document["inputDigests"]["scenario"] != scenario.sha256.as_str()
    {
        return None;
    }
    let native = &scenario.source.as_ref()?.contributor;
    source_reference(native, &native.path, &scenario.sha256).ok()
}

pub(crate) fn nexus_assets(
    report: &crate::api::RunInspection,
    evidence: Option<&crate::api::evidence::RunEvidence>,
    origin: Option<&str>,
) -> RunAssets {
    let definition = evidence.and_then(|proof| {
        nexus_definition(
            report,
            proof.run,
            &proof.report,
            proof.recording.artifact,
            &proof.inputs.scenario,
        )
    });
    RunAssets {
        report: report.report,
        unavailable: definition.is_none().then(|| {
            "The original scenario could not be verified against this execution's evidence.".into()
        }),
        definition,
        review_uri: report
            .pose_recording
            .and_then(|_| crate::playback::canonical_nexus_uri(origin, report.report)),
        selection: None,
        trial: None,
        controller: None,
        video: None,
        checkpoint: None,
        participants: BTreeMap::new(),
        related_runs: BTreeMap::new(),
        library: None,
    }
}

pub(crate) async fn inspect_report(
    report: crate::api::RunInspection,
    reader: Reader,
    artifacts: &ArtifactClient,
) -> Result<RunAssets, ToolError> {
    let trial = crate::runs::current_review_trial(&report.document, None, None, artifacts).await?;
    inspect_report_trial(report, reader, artifacts, trial.as_deref()).await
}

pub(crate) async fn inspect_report_trial(
    report: crate::api::RunInspection,
    reader: Reader,
    artifacts: &ArtifactClient,
    selected_trial: Option<&str>,
) -> Result<RunAssets, ToolError> {
    let trial_index = crate::history::trial_index(&report.document, selected_trial)?;
    let trial = trial_index.map(|index| format!("trial-{index:04}"));
    let controller =
        serde_json::from_value::<ArtifactId>(report.document["controller"]["artifact"].clone())
            .ok();
    let missing = Value::Null;
    let outputs =
        crate::playback::media_outputs(&report.document, selected_trial).unwrap_or(&missing);
    let video = outputs
        .pointer("/video/artifact")
        .cloned()
        .and_then(|id| serde_json::from_value::<ArtifactId>(id).ok());
    let checkpoint = report
        .document
        .pointer("/outputs/checkpoint/artifact")
        .cloned()
        .and_then(|id| serde_json::from_value::<ArtifactId>(id).ok());
    let map = outputs
        .pointer("/frameTimeMap/artifact")
        .cloned()
        .and_then(|id| serde_json::from_value::<ArtifactId>(id).ok());
    let projection = SourceProjection::new(&reader, artifacts);
    let (selection, controller, video, checkpoint, blue, related_runs, library) = tokio::join!(
        selected(&report.document, &projection, None),
        async {
            if let Some(id) = controller {
                artifact_link(artifacts, id).await.ok()
            } else {
                None
            }
        },
        async {
            if let (Some(id), Some(map)) = (video, map) {
                if artifact_link(artifacts, map).await.is_ok() {
                    artifact_link(artifacts, id).await.ok()
                } else {
                    None
                }
            } else {
                None
            }
        },
        async {
            if let Some(id) = checkpoint {
                artifact_link(artifacts, id).await.ok()
            } else {
                None
            }
        },
        async {
            if trial_index.is_some() {
                Some(selected(&report.document, &projection, Some("blue")).await)
            } else {
                None
            }
        },
        crate::relationships::inspect(&report.document, artifacts),
        async {
            let source = serde_json::from_value::<SourceIdentity>(
                report.document["inputs"]["library"].clone(),
            )
            .ok()?;
            tokio::time::timeout(Duration::from_secs(8), reader.readable_source(&source))
                .await
                .ok()?
                .ok()?;
            library_link(&source).ok()
        },
    );
    let (selection, mut unavailable) = selection_outcome(selection);
    let mut participants = BTreeMap::new();
    if trial_index.is_some() {
        if let Some(red) = &selection {
            participants.insert("red".into(), red.clone());
        }
        if let Some(blue) = blue {
            retain_participant("blue", blue, &mut participants, &mut unavailable);
        }
    }
    let definition = if let Some(selected) = selection.as_ref() {
        Some(selected.scenario.clone())
    } else {
        async {
            let path = crate::runs::recorded_scenario_path(&report.document)?;
            let files: Vec<InputFile> =
                serde_json::from_value(report.document["inputs"]["files"].clone()).ok()?;
            if files.len() > 4096 {
                return None;
            }
            let input = file(&files, path).ok()?;
            let project: SourceIdentity =
                serde_json::from_value(report.document["inputs"]["project"].clone()).ok()?;
            if input.source.repository != project.repository
                || input.source.revision != project.revision
                || input.source_path != path
            {
                return None;
            }
            bounded_source(
                optional_deadline(projection.deadline),
                "definition",
                "scenario",
                reader.verified_input(input),
            )
            .await
            .ok()?;
            reference(input).ok()
        }
        .await
    };
    Ok(RunAssets {
        report: report.report,
        definition,
        unavailable,
        selection,
        controller,
        video,
        checkpoint,
        participants,
        trial,
        review_uri: None,
        related_runs,
        library,
    })
}

pub(crate) type SelectionResult = Result<(VerifiedRunSelection, Vec<String>)>;

fn retain_participant(
    role: &str,
    result: SelectionResult,
    participants: &mut BTreeMap<String, VerifiedRunSelection>,
    unavailable: &mut Option<String>,
) {
    let (selection, issues) = selection_outcome(result);
    if let Some(selection) = selection {
        participants.insert(role.into(), selection);
    }
    if let Some(issues) = issues {
        if unavailable
            .as_ref()
            .is_some_and(|existing| existing.contains(&issues))
        {
            return;
        }
        let role = human_name(role);
        let notice = match issues.strip_prefix("The ") {
            Some(issues) => format!("{role}’s {issues}"),
            None => format!("{role}: {issues}"),
        };
        *unavailable = Some(match unavailable.take() {
            Some(existing) => format!("{existing} {notice}"),
            None => notice,
        });
    }
}

fn selection_outcome(result: SelectionResult) -> (Option<VerifiedRunSelection>, Option<String>) {
    match result {
        Ok((selection, issues)) => (
            Some(selection),
            (!issues.is_empty()).then(|| issues.join(" ")),
        ),
        Err(error) => {
            let phase = failure_phase(&error);
            tracing::warn!(phase, "run asset source projection failed");
            (None, Some(source_message(phase)))
        }
    }
}

pub(crate) fn library_link(source: &SourceIdentity) -> Result<SourceLibrary> {
    if source.path != "/" {
        safe_relative(&source.path)?;
    }
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("view", "files");
    query.append_pair("repository", source.repository.as_str());
    query.append_pair("branch", &format!("@{}", source.revision.as_str()));
    query.append_pair("revision", source.revision.as_str());
    if source.path != "/" {
        query.append_pair("path", &source.path);
    }
    Ok(SourceLibrary {
        repository: source.repository.clone(),
        revision: source.revision.clone(),
        path: source.path.clone(),
        view_uri: format!("/apps/repo/activity?{}", query.finish()),
    })
}

fn projected_scene<'a>(files: &'a [InputFile], path: Option<&str>) -> Option<&'a InputFile> {
    path.and_then(|path| file(files, path).ok())
}

fn file<'a>(files: &'a [InputFile], logical: &str) -> Result<&'a InputFile> {
    safe_relative(logical)?;
    let mut found = files.iter().filter(|file| file.logical_path == logical);
    let file = found.next().context("selected input is not recorded")?;
    ensure!(found.next().is_none(), "selected input is ambiguous");
    Ok(file)
}

async fn selected(
    report: &Value,
    projection: &SourceProjection<'_>,
    participant: Option<&str>,
) -> Result<(VerifiedRunSelection, Vec<String>)> {
    let files: Vec<InputFile> = serde_json::from_value(report["inputs"]["files"].clone())?;
    ensure!(
        files.len() <= 4096,
        "recorded input inventory exceeds bound"
    );
    let path = crate::runs::recorded_scenario_path(report)
        .context("recorded scenario identity is unavailable")?;
    let project: SourceIdentity = serde_json::from_value(report["inputs"]["project"].clone())?;
    let scenario = recorded_context(report, &files, path)?;
    selected_source_inner(
        &files,
        &project,
        path,
        report.pointer("/physical/mission/trainingInputs"),
        projection,
        participant,
        Some(scenario),
    )
    .await
}

/// Project only display/source-selection fields from one already evaluated program.
/// Native decode rejects ignored fields even without serde deny_unknown_fields.
fn source_fields(value: &rhai::Dynamic, fields: &[&str]) -> rhai::Dynamic {
    let Some(mut map) = value.clone().try_cast::<rhai::Map>() else {
        return value.clone();
    };
    map.retain(|key, _| fields.contains(&key.as_str()));
    map.into()
}

/// Read selection data without granting compatibility with the current launch contract.
pub(crate) fn definition_context(value: &rhai::Dynamic) -> Result<Scenario> {
    let projected = source_fields(
        value,
        &[
            "scene",
            "native_bindings",
            "control",
            "seed",
            "training",
            "robot_asset",
            "participants",
            "mission_package",
            "display_name",
            "displayName",
            "acceptance",
            "spawn_position_m",
            "spawn_orientation_wxyz",
        ],
    );
    let mut map = projected
        .try_cast::<rhai::Map>()
        .context("scenario must return a Rhai map")?;
    for (name, fields) in [
        (
            "training",
            &[
                "num_envs",
                "max_iterations",
                "rel_standing_envs",
                "wheel_vel_penalty_weight",
            ][..],
        ),
        (
            "acceptance",
            &["arrival_radius_m", "dwell_physics_steps"][..],
        ),
    ] {
        if let Some(value) = map.get_mut(name) {
            *value = source_fields(value, fields);
        }
    }
    if let Some(value) = map.get_mut("participants")
        && let Some(mut participants) = value.clone().try_cast::<rhai::Array>()
    {
        for participant in &mut participants {
            *participant = source_fields(participant, &["team", "robot_asset"]);
        }
        *value = participants.into();
    }
    let scenario: Scenario = axionomy_authoring::program::decode(&map.into())?;
    safe_relative(&scenario.mission_package)?;
    if let Some(scene) = &scenario.scene {
        safe_relative(scene)?;
    }
    ensure!(
        scenario.native_bindings.len() <= 32,
        "native source binding count outside bound"
    );
    for binding in &scenario.native_bindings {
        safe_relative(
            binding
                .path
                .to_str()
                .context("native binding is not UTF8")?,
        )?;
    }
    let control = scenario.control.as_deref().unwrap_or("waypoint_navigation");
    match control {
        "virtual_tag" => {
            ensure!(
                scenario.robot_asset.is_none() && scenario.participants.len() == 2,
                "paired source must select two participants"
            );
            let mut teams = std::collections::BTreeSet::new();
            for participant in &scenario.participants {
                ensure!(
                    matches!(participant.team.as_str(), "red" | "blue")
                        && teams.insert(&participant.team),
                    "paired source team is missing or ambiguous"
                );
                safe_relative(&participant.robot_asset)?;
            }
        }
        "waypoint_navigation" | "body_velocity" | "train_velocity" | "native_policy_episode" => {
            ensure!(
                scenario.participants.is_empty(),
                "ordinary source has no paired participants"
            );
            safe_relative(
                scenario
                    .robot_asset
                    .as_deref()
                    .context("selected model absent")?,
            )?;
        }
        _ => anyhow::bail!("unsupported source control family"),
    }
    Ok(scenario)
}

fn retained_training_setting(native: &Value, group: &str) -> Result<Option<f64>> {
    let value = native.get(group).and_then(|value| value.get("requested"));
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|value| value.is_finite())
            .map(Some)
            .context("retained native training setting is not finite numeric data"),
    }
}

fn recorded_context(report: &Value, files: &[InputFile], path: &str) -> Result<Scenario> {
    let selected: crate::admission::SelectedInputs = serde_json::from_value(
        report["selection"].clone(),
    )
    .context("historical selected fields were not retained; open the original pinned source")?;
    ensure!(
        &selected.scenario == file(files, path)?
            && &selected.mission == file(files, &selected.mission.logical_path)?,
        "historical selected input differs"
    );
    let mission_package = selected
        .mission
        .logical_path
        .strip_suffix("/package.rhai")
        .context("historical mission source identity unavailable")?
        .to_owned();
    let mut participants = Vec::new();
    for (team, model) in &selected.participants {
        ensure!(
            &model.asset == file(files, &model.asset.logical_path)?,
            "historical participant binding differs"
        );
        participants.push(ScenarioParticipant {
            team: team.clone(),
            robot_asset: model.asset.logical_path.clone(),
        });
    }
    if let Some(scene) = &selected.scene {
        ensure!(
            scene == file(files, &scene.logical_path)?,
            "historical scene binding differs"
        );
    }
    let robot_asset = selected
        .robot
        .as_ref()
        .map(|model| model.asset.logical_path.clone());
    if let Some(model) = selected.robot.as_ref() {
        ensure!(
            &model.asset == file(files, &model.asset.logical_path)?,
            "historical robot binding differs"
        );
    }
    let native = report
        .pointer("/physical/mission/trainingInputs")
        .filter(|value| value.is_object());
    let training = native
        .map(|native| {
            Ok::<_, anyhow::Error>(TrainingBudget {
                num_envs: native["numEnvs"]
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .context("retained native environment count absent")?,
                max_iterations: native["maxIterations"]
                    .as_u64()
                    .context("retained native budget absent")?,
                rel_standing_envs: retained_training_setting(native, "standingCommandSampling")?,
                wheel_vel_penalty_weight: retained_training_setting(
                    native,
                    "wheelVelocityPenalty",
                )?,
            })
        })
        .transpose()?;
    Ok(Scenario {
        scene: selected.scene.map(|file| file.logical_path),
        native_bindings: Vec::new(),
        control: if !participants.is_empty() {
            Some("virtual_tag".into())
        } else {
            native.map(|_| "train_velocity".into())
        },
        seed: native.and_then(|native| native["seed"].as_u64()),
        training,
        robot_asset,
        participants,
        mission_package,
        display_name: selected.mission_name,
        acceptance: None,
        spawn_position_m: None,
        spawn_orientation_wxyz: None,
    })
}

pub(crate) async fn selected_source(
    files: &[InputFile],
    project: &SourceIdentity,
    path: &str,
    training_inputs: Option<&Value>,
    projection: &SourceProjection<'_>,
    participant: Option<&str>,
) -> Result<(VerifiedRunSelection, Vec<String>)> {
    ensure!(
        crate::definition::authored_path(path),
        "an authored definition must be a .rhai source"
    );
    selected_source_inner(
        files,
        project,
        path,
        training_inputs,
        projection,
        participant,
        None,
    )
    .await
}

async fn selected_source_inner(
    files: &[InputFile],
    project: &SourceIdentity,
    path: &str,
    training_inputs: Option<&Value>,
    projection: &SourceProjection<'_>,
    participant: Option<&str>,
    recorded: Option<Scenario>,
) -> Result<(VerifiedRunSelection, Vec<String>)> {
    let reader = projection.reader;
    let artifacts = projection.artifacts;
    let role = participant.unwrap_or("robot");
    ensure!(files.len() <= 4096, "source inventory exceeds bound");
    let scenario_input = file(files, path)?;
    ensure!(
        scenario_input.source.repository == project.repository
            && scenario_input.source.revision == project.revision
            && scenario_input.source_path == path,
        "scenario is not the recorded project input"
    );
    let bytes = bounded_source(
        projection.deadline,
        role,
        "scenario",
        reader.verified_input(scenario_input),
    )
    .await
    .context(SelectionPhase("scenario"))?;
    ensure!(
        bytes.len() <= 128 * 1024,
        "scenario exceeds read-only projection bound"
    );
    let historical = recorded.is_some();
    let scenario: Scenario = if let Some(recorded) = recorded {
        recorded
    } else {
        definition_context(
            &crate::definition::evaluate(&bytes).context(SelectionPhase("scenario"))?,
        )
        .context(SelectionPhase("scenario"))?
    };
    safe_relative(&scenario.mission_package)?;
    let robot_path = if scenario.control.as_deref() == Some("virtual_tag") {
        let team = participant.unwrap_or("red");
        ensure!(
            scenario.participants.len() == 2,
            "paired source participants differ"
        );
        let mut members = scenario
            .participants
            .iter()
            .filter(|member| member.team == team);
        let member = members.next().context("selected source team missing")?;
        ensure!(members.next().is_none(), "selected source team ambiguous");
        member.robot_asset.as_str()
    } else {
        ensure!(participant.is_none(), "ordinary source has no paired team");
        scenario
            .robot_asset
            .as_deref()
            .context("selected source robot missing")?
    };
    let robot = file(files, robot_path)?;
    let training = scenario.control.as_deref() == Some("train_velocity");
    ensure!(
        historical || training || scenario.scene.is_some(),
        "physical mission has no selected scene"
    );
    ensure!(
        !training || scenario.scene.is_none(),
        "native Flat training must not claim a project USD stage"
    );
    // Partial source review grants no execution and does not require a scene grant.
    let scene = projected_scene(files, scenario.scene.as_deref());
    let robot_bytes = bounded_source(
        projection.deadline,
        role,
        "robot",
        reader.verified_input(robot),
    )
    .await
    .context(SelectionPhase("robot"))?;
    ensure!(
        !robot_bytes.is_empty()
            && robot_bytes.len() <= crate::admission::review_model_byte_limit(&robot.logical_path),
        "invalid selected robot source size"
    );
    let robot_asset = reference(robot)?;
    let mut issues = Vec::new();
    if scene.is_none() && scenario.scene.is_some() {
        issues.push("The selected scene is unavailable for this request. Readable model and governing source remain usable.".into());
    }
    let native_environment = if training {
        let budget = scenario
            .training
            .as_ref()
            .context("native training source budget missing")?;
        let seed = scenario
            .seed
            .context("native training source seed missing")?;
        let native = training_inputs.filter(|value| value.is_object());
        if let Some(native) = native {
            ensure!(
                native["robotUrdfSha256"].as_str() == Some(robot.sha256.as_str())
                    && native["numEnvs"].as_u64() == Some(u64::from(budget.num_envs))
                    && native["maxIterations"].as_u64() == Some(budget.max_iterations)
                    && native["seed"].as_u64() == Some(seed)
                    && native["terrain"].as_str() == Some("native_registered_flat_plane")
                    && native["projectUsdSceneConsumed"] == false,
                "native training report differs from selected source"
            );
        }
        Some(NativeTrainingEnvironment {
            native_task: native.and_then(|value| value["nativeTask"].as_str().map(str::to_owned)),
            initialized: native.is_some(),
            num_envs: budget.num_envs,
            max_iterations: budget.max_iterations,
            seed,
            rel_standing_envs: budget.rel_standing_envs,
            wheel_vel_penalty_weight: budget.wheel_vel_penalty_weight,
        })
    } else {
        None
    };
    let mission_name = scenario
        .display_name
        .filter(|name| !name.trim().is_empty() && name.len() <= 128)
        .unwrap_or_else(|| {
            human_name(
                scenario
                    .mission_package
                    .rsplit('/')
                    .next()
                    .unwrap_or("Simulation"),
            )
        });
    let selection = VerifiedRunSelection {
        scenario: reference(scenario_input)?,
        mission_name,
        robot: robot_asset.clone(),
        scene: None,
        native_environment,
        arrival_radius_m: scenario.acceptance.and_then(|value| {
            (value.arrival_radius_m.is_finite()
                && value.arrival_radius_m > 0.0
                && value.arrival_radius_m <= 100.0)
                .then_some(value.arrival_radius_m)
        }),
        spawn_position_m: scenario
            .spawn_position_m
            .filter(|position| position.iter().all(|value| value.is_finite())),
        thumbnail_data_uri: None,
        model: None,
        presentation_revision: None,
        scene_thumbnail_data_uri: None,
        project_name: None,
        seed: scenario.seed,
        start_heading_degrees: scenario.spawn_orientation_wxyz.and_then(start_heading),
        governing_mission: None,
        upright_slow_dwell_physics_steps: scenario
            .acceptance
            .and_then(|acceptance| acceptance.dwell_physics_steps)
            .filter(|steps| *steps > 0 && *steps <= 12000),
    };
    Ok(finish_selection(
        selection,
        issues,
        async {
            if let Some(scene) = scene {
                projection.scene(scene, files, role).await
            } else {
                Ok(ScenePreview {
                    binding: crate::admission::digest(b"no selected scene"),
                    asset: None,
                    picture: None,
                    issues: Vec::new(),
                })
            }
        },
        robot_preview(reader, artifacts, robot, files, projection.deadline, role),
        bounded_source(
            optional_deadline(projection.deadline),
            role,
            "project-name",
            reader.repository_name(&project.repository),
        ),
        projection.governing(files, &scenario.mission_package, role),
    )
    .await)
}

#[derive(Default)]
struct RobotPreview {
    name: Option<String>,
    revision: Option<crate::api::Revision>,
    thumbnail: Option<String>,
    model: Option<AssetViewLink>,
    issues: Vec<String>,
}

async fn robot_preview(
    reader: &Reader,
    artifacts: &ArtifactClient,
    robot: &InputFile,
    files: &[InputFile],
    deadline: Instant,
    role: &str,
) -> RobotPreview {
    let mut output = RobotPreview::default();
    if !robot.logical_path.to_ascii_lowercase().ends_with(".urdf") {
        let result = bounded_source(optional_deadline(deadline), role, "robot-preview", async {
            output.thumbnail = Some(usd_model_thumbnail(reader, artifacts, robot, files).await?);
            Ok(())
        })
        .await;
        if result.is_err() {
            output.issues.push("The model preview is unavailable for this request. Verified source links remain usable.".into());
        }
        return output;
    }
    match bounded_source(
        optional_deadline(deadline),
        role,
        "robot-preview",
        presentation(reader, artifacts, robot, files),
    )
    .await
    {
        Ok(preview) => preview,
        Err(_) => {
            output.issues.push("The robot preview is unavailable for this request. Verified source links remain usable.".into());
            output
        }
    }
}

async fn presentation_media(
    artifacts: &ArtifactClient,
    presentation: &Presentation,
    revision: &crate::api::Revision,
    robot: &InputFile,
    gallery: Option<(ArtifactRecord, ArtifactRecord)>,
) -> RobotPreview {
    let mut output = RobotPreview {
        name: Some(presentation.display_name.clone()),
        revision: Some(revision.clone()),
        ..Default::default()
    };
    if let Some(preview) = &presentation.preview {
        let wanted_thumbnail = preview.thumbnail.is_some();
        let wanted_model = preview.model.is_some();
        let (model_record, image_record) = match gallery {
            Some((model, image)) => (Some(model), Some(image)),
            None => tokio::join!(
                async {
                    let model = preview.model.as_ref()?;
                    preview_record(artifacts, model, robot, PreviewKind::Model)
                        .await
                        .ok()
                },
                async {
                    let image = preview.thumbnail.as_ref()?;
                    preview_record(artifacts, image, robot, PreviewKind::Thumbnail)
                        .await
                        .ok()
                },
            ),
        };
        let model = model_record
            .as_ref()
            .and_then(|record| view_link(record).ok());
        let thumbnail = match image_record {
            Some(image)
                if model_record
                    .as_ref()
                    .is_none_or(|model| shared_preview_provenance(model, &image).is_ok()) =>
            {
                thumbnail(artifacts, image.artifact_id).await.ok()
            }
            _ => None,
        };
        if wanted_thumbnail && thumbnail.is_none() {
            output
                .issues
                .push("The robot thumbnail is unavailable for this request.".into());
        }
        if wanted_model && model.is_none() {
            output
                .issues
                .push("The model preview is unavailable for this request.".into());
        }
        output.thumbnail = thumbnail;
        output.model = model;
    }
    output
}

// Never publish a candidate name or link before the last protected read completes.
async fn confirmed_preview(
    selected: &crate::api::ProjectRepository,
    media: impl Future<Output = RobotPreview>,
    recheck: impl Future<Output = Result<crate::api::ProjectRepository>>,
) -> Result<RobotPreview> {
    let candidate = media.await;
    ensure!(recheck.await? == *selected, "presentation source changed");
    Ok(candidate)
}

fn usd_model_layers<'a>(
    report: &veoveo_mcp_usd::contract::StageReport,
    robot: &'a InputFile,
    files: &'a [InputFile],
) -> Result<Vec<&'a InputFile>> {
    let paths = crate::admission::verified_stage_dependencies(
        report,
        &robot.source,
        &robot.source_path,
        &robot.address,
    )?;
    let mut layers = Vec::new();
    for path in &paths {
        let input = if path == &robot.source_path {
            robot
        } else {
            files
                .iter()
                .find(|file| {
                    file.source.repository == robot.source.repository
                        && file.source.revision == robot.source.revision
                        && file.source_path == *path
                })
                .context("model layer lacks exact source proof")?
        };
        layers.push(input);
    }
    Ok(layers)
}

async fn usd_model_thumbnail(
    reader: &Reader,
    artifacts: &ArtifactClient,
    robot: &InputFile,
    files: &[InputFile],
) -> Result<String> {
    use veoveo_mcp_usd::contract::{
        BranchName, InspectStageRequest, RepositoryId, StagePath, ThumbnailRequest, ThumbnailSize,
    };
    let request = InspectStageRequest {
        repository: RepositoryId::parse(robot.source.repository.as_str())?,
        branch: BranchName::parse(format!("@{}", robot.source.revision.as_str()))?,
        path: StagePath::parse(&robot.source_path)?,
    };
    let report = artifacts.calls().call(request.clone()).await?;
    for layer in usd_model_layers(&report, robot, files)? {
        // The selected root was already verified by selected_source_inner. Native
        // inspection binds that same address; other layers need their own read.
        if layer != robot {
            reader.verified_input(layer).await?;
        }
    }
    let picture = artifacts
        .calls()
        .call(ThumbnailRequest {
            repository: request.repository,
            branch: request.branch,
            path: request.path,
            size: ThumbnailSize::Small,
        })
        .await?;
    picture_uri(picture.media_type.as_deref(), picture.data.as_deref())
}

async fn finish_selection<S, R, N, G>(
    mut selection: VerifiedRunSelection,
    mut issues: Vec<String>,
    scene: S,
    robot: R,
    name: N,
    governing: G,
) -> (VerifiedRunSelection, Vec<String>)
where
    S: Future<Output = Result<ScenePreview>>,
    R: Future<Output = RobotPreview>,
    N: Future<Output = Result<String>>,
    G: Future<Output = GoverningResult>,
{
    let (scene, robot, name, governing) = tokio::join!(scene, robot, name, governing);
    match scene {
        Ok(scene) => {selection.scene = scene.asset;selection.scene_thumbnail_data_uri = scene.picture;issues.extend(scene.issues);}
        Err(_) => issues.push("The selected scene context is unavailable for this request. Other verified source details remain usable.".into()),
    }
    if let Some(name) = robot.name {
        selection.robot.name = name;
    }
    selection.presentation_revision = robot.revision;
    selection.thumbnail_data_uri = robot.thumbnail;
    selection.model = robot.model;
    issues.extend(robot.issues);
    selection.project_name = name.ok();
    match governing {
        Ok(governing) => selection.governing_mission = Some(governing),
        Err(error) => issues.push(error.notice().into()),
    }
    (selection, issues)
}

fn start_heading(quaternion: [f64; 4]) -> Option<f64> {
    if !quaternion.iter().all(|value| value.is_finite())
        || (quaternion.iter().map(|value| value * value).sum::<f64>() - 1.).abs() > 0.001
    {
        return None;
    }
    let [w, x, y, z] = quaternion;
    Some(
        (2. * (w * z + x * y))
            .atan2(1. - 2. * (y * y + z * z))
            .to_degrees(),
    )
}

fn governing_inputs<'a>(files: &'a [InputFile], package: &str) -> Result<Vec<&'a InputFile>> {
    safe_relative(package)?;
    let logical_prefix = format!("{package}/");
    let manifest = file(files, &format!("{logical_prefix}package.rhai"))?;
    let native_prefix = manifest
        .source_path
        .strip_suffix("package.rhai")
        .context("invalid native package manifest")?;
    let mut result = Vec::new();
    let mut total = 0_u64;
    for input in files
        .iter()
        .filter(|input| input.logical_path.starts_with(&logical_prefix))
    {
        let relative = input
            .logical_path
            .strip_prefix(&logical_prefix)
            .expect("filtered prefix");
        relative.parse::<axionomy_engine::source::SourceFile>()?;
        ensure!(
            input.source.repository == manifest.source.repository
                && input.source.revision == manifest.source.revision
                && input.source_path == format!("{native_prefix}{relative}"),
            "mission source address differs from its admitted native subtree"
        );
        total = total
            .checked_add(input.size)
            .context("mission source size overflow")?;
        ensure!(
            total <= 1024 * 1024 && result.len() < 64,
            "mission projection exceeds bound"
        );
        result.push(input);
    }
    ensure!(!result.is_empty(), "governing mission has no source");
    Ok(result)
}

fn governing_binding(inputs: &[&InputFile], package: &str) -> Result<crate::api::Digest> {
    let mut inputs = inputs.to_vec();
    inputs.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    Ok(crate::admission::digest(&serde_json::to_vec(&(
        package, inputs,
    ))?))
}

async fn governing_mission(
    reader: &Reader,
    inputs: &[&InputFile],
    package: &str,
) -> Result<GoverningMission> {
    let manifest_logical = format!("{package}/package.rhai");
    let manifest_path = inputs
        .iter()
        .find(|input| input.logical_path == manifest_logical)
        .context("verified source omitted its native package manifest")?
        .source_path
        .clone();
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    let mut jobs = tokio::task::JoinSet::new();
    for &input in inputs {
        let (reader, input, slots) = (reader.clone(), input.clone(), slots.clone());
        jobs.spawn(async move {
            let _slot = slots.acquire_owned().await?;
            reader.verified_input(&input).await?;
            reference(&input)
        });
    }
    let mut files = Vec::new();
    while let Some(result) = jobs.join_next().await {
        files.push(result??);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = files
        .iter()
        .find(|file| file.path == manifest_path)
        .context("verified source omitted its native package manifest")?
        .clone();
    Ok(GoverningMission { manifest, files })
}

fn reference(input: &InputFile) -> Result<VerifiedAsset> {
    source_reference(&input.source, &input.source_path, &input.sha256)
}

fn source_reference(
    source: &SourceIdentity,
    path: &str,
    sha256: &crate::api::Digest,
) -> Result<VerifiedAsset> {
    safe_relative(path)?;
    Ok(VerifiedAsset {
        name: human_name(path.rsplit('/').next().context("source has no filename")?),
        repository: source.repository.clone(),
        revision: source.revision.clone(),
        path: path.to_owned(),
        sha256: sha256.clone(),
        view_uri: view_uri(
            "lore",
            source.repository.as_str(),
            Some(&format!("@{}", source.revision.as_str())),
            path,
        )?,
    })
}

pub(crate) fn human_name(value: &str) -> String {
    let stem = value
        .rsplit_once('.')
        .map_or(value, |(stem, _)| stem)
        .trim_end_matches("_description");
    stem.replace(['_', '-'], " ")
        .split_whitespace()
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().to_string() + letters.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn view_uri(kind: &str, id: &str, revision: Option<&str>, path: &str) -> Result<String> {
    let mut url = url::Url::parse("https://view.invalid/")?;
    let mut segments = url
        .path_segments_mut()
        .map_err(|_| anyhow::anyhow!("invalid view URL"))?;
    segments.clear().extend(["view", kind, id]);
    if let Some(revision) = revision {
        segments.push(revision);
    }
    segments.extend(path.split('/'));
    drop(segments);
    Ok(url.path().to_owned())
}

fn package_root(robot: &InputFile) -> Result<&str> {
    let (directory, _) = robot
        .source_path
        .rsplit_once('/')
        .context("model has no native directory")?;
    if directory == "urdf" {
        return Ok("");
    }
    let (package, leaf) = directory
        .rsplit_once('/')
        .context("model has no package directory")?;
    ensure!(
        leaf == "urdf",
        "model presentation requires its native URDF package layout"
    );
    Ok(package)
}

async fn presentation(
    reader: &Reader,
    artifacts: &ArtifactClient,
    robot: &InputFile,
    files: &[InputFile],
) -> Result<RobotPreview> {
    let package = package_root(robot)?;
    let path = if package.is_empty() {
        "SOURCE.json".to_owned()
    } else {
        format!("{package}/SOURCE.json")
    };
    let original = reader.presentation_file(&robot.source, &path).await;
    let pinned_manifest = original
        .as_ref()
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Presentation>(bytes).ok());
    let original = original
        .and_then(|bytes| verified_presentation(&bytes, robot, files))
        .map(|presentation| (presentation, None));
    let (selected, ready) = select_presentation(original, async {
        // Presentation only. Execution source and replay pins never move.
        let binding = reader.presentation_head(robot, &path).await?;
        let source = crate::api::SourceIdentity {
            revision: binding.revision.clone(),
            ..robot.source.clone()
        };
        let bytes = reader.presentation_file(&source, &path).await?;
        let (presentation, gallery) = match verified_presentation(&bytes, robot, files) {
            Ok(presentation) => (presentation, None),
            Err(_) => {
                let current: Presentation = serde_json::from_slice(&bytes)?;
                let cover = historical_cover(&current, pinned_manifest.as_ref(), robot, files)?;
                let records =
                    verify_historical_cover(reader, artifacts, &source, robot, &current, &cover)
                        .await?;
                (current, Some(records))
            }
        };
        let candidate = confirmed_preview(
            &binding,
            presentation_media(artifacts, &presentation, &source.revision, robot, gallery),
            reader.presentation_head(robot, &path),
        )
        .await?;
        Ok((presentation, Some(candidate)))
    })
    .await?;
    match ready {
        Some(candidate) => Ok(candidate),
        None => {
            Ok(presentation_media(artifacts, &selected, &robot.source.revision, robot, None).await)
        }
    }
}

/// Freeze only the selected package's geometry. Optional presentation never changes execution inputs.
pub(crate) fn admitted_model(
    robot: &InputFile,
    files: &[InputFile],
    manifest: Option<&[u8]>,
) -> Result<(Option<String>, Vec<InputFile>, bool)> {
    // Logical package layout is what the worker actually consumes. Native file
    // addresses may start at a repository root or belong to distinct linked origins.
    let Some((package, _)) = robot.logical_path.rsplit_once("/urdf/") else {
        return Ok((None, vec![robot.clone()], false));
    };
    let prefix = format!("{package}/");
    let selected: Vec<_> = files
        .iter()
        .filter(|file| {
            file.logical_path
                .strip_prefix(&prefix)
                .is_some_and(geometry)
        })
        .cloned()
        .collect();
    let proof = manifest.and_then(|bytes| {
        let presentation: Presentation = serde_json::from_slice(bytes).ok()?;
        safe_relative(&presentation.entry).ok()?;
        if format!("{prefix}{}", presentation.entry) != robot.logical_path
            || !selected.iter().any(|file| file == robot)
            || !presentation
                .files
                .get(&presentation.entry)
                .is_some_and(|file| file.sha256 == robot.sha256)
        {
            return None;
        }
        let recorded: BTreeMap<_, _> = selected
            .iter()
            .map(|file| {
                (
                    file.logical_path
                        .strip_prefix(&prefix)
                        .expect("selected package prefix"),
                    &file.sha256,
                )
            })
            .collect();
        if presentation.files.iter().any(|(path, expected)| {
            safe_relative(path).is_err()
                || (geometry(path)
                    && recorded
                        .get(path.as_str())
                        .is_none_or(|actual| **actual != expected.sha256))
        }) || recorded.iter().any(|(path, digest)| {
            presentation
                .files
                .get(*path)
                .is_none_or(|expected| &expected.sha256 != *digest)
        }) {
            return None;
        }
        Some(presentation)
    });
    let verified = proof.is_some();
    let name = proof.and_then(|presentation| {
        let name = presentation.display_name;
        (!name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control))
            .then_some(name)
    });
    Ok((name, selected, verified))
}

fn verified_presentation(
    bytes: &[u8],
    robot: &InputFile,
    files: &[InputFile],
) -> Result<Presentation> {
    let presentation: Presentation = serde_json::from_slice(bytes)?;
    ensure!(
        !presentation.display_name.trim().is_empty() && presentation.display_name.len() <= 128,
        "invalid model display name"
    );
    matches_run(&presentation, robot, files)?;
    Ok(presentation)
}

async fn select_presentation<T, F>(
    original: Result<(Presentation, T)>,
    current: F,
) -> Result<(Presentation, T)>
where
    F: std::future::Future<Output = Result<(Presentation, T)>>,
{
    let has_preview = |presentation: &Presentation| {
        presentation
            .preview
            .as_ref()
            .is_some_and(|preview| preview.thumbnail.is_some() || preview.model.is_some())
    };
    if original
        .as_ref()
        .is_ok_and(|(presentation, _)| has_preview(presentation))
    {
        return original;
    }
    match current.await {
        Ok(current) if has_preview(&current.0) || original.is_err() => Ok(current),
        _ => original,
    }
}

fn geometry(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, suffix)| {
        matches!(
            suffix.to_ascii_lowercase().as_str(),
            "urdf"
                | "dae"
                | "stl"
                | "obj"
                | "mtl"
                | "ply"
                | "gltf"
                | "glb"
                | "bin"
                | "usd"
                | "usda"
                | "usdc"
                | "usdz"
                | "png"
                | "jpg"
                | "jpeg"
                | "exr"
        )
    })
}

fn matches_run(presentation: &Presentation, robot: &InputFile, files: &[InputFile]) -> Result<()> {
    let package = package_root(robot)?;
    let prefix = if package.is_empty() {
        String::new()
    } else {
        format!("{package}/")
    };
    safe_relative(&presentation.entry)?;
    ensure!(
        format!("{prefix}{}", presentation.entry) == robot.source_path,
        "presentation names another model"
    );
    ensure!(
        presentation
            .files
            .get(&presentation.entry)
            .is_some_and(|file| file.sha256 == robot.sha256),
        "presentation model digest differs"
    );
    let recorded: BTreeMap<_, _> = files
        .iter()
        .filter(|file| {
            file.source.repository == robot.source.repository
                && file.source.revision == robot.source.revision
        })
        .filter_map(|file| {
            file.source_path
                .strip_prefix(&prefix)
                .map(|relative| (relative, &file.sha256))
        })
        .collect();
    for (path, source) in &presentation.files {
        safe_relative(path)?;
        if geometry(path) {
            ensure!(
                recorded
                    .get(path.as_str())
                    .is_some_and(|sha| **sha == source.sha256),
                "presentation geometry differs from the run"
            );
        }
    }
    for (path, digest) in recorded {
        if geometry(path) {
            ensure!(
                presentation
                    .files
                    .get(path)
                    .is_some_and(|source| &source.sha256 == digest),
                "presentation omits recorded geometry"
            );
        }
    }
    Ok(())
}

const COVER_LIMIT: u64 = 2 * 1024 * 1024;

struct GalleryCover {
    path: String,
    sha256: crate::api::Digest,
    bytes: u64,
    media_type: &'static str,
    same_thumbnail: bool,
}

/// This proves a portrait of an expressly bound original model, never a new model resource.
fn historical_cover(
    current: &Presentation,
    original: Option<&Presentation>,
    robot: &InputFile,
    files: &[InputFile],
) -> Result<GalleryCover> {
    ensure!(
        !current.display_name.trim().is_empty() && current.display_name.len() <= 128,
        "invalid model display name"
    );
    if let Some(original) = original {
        matches_run(original, robot, files)?;
    }
    let package = package_root(robot)?;
    let prefix = if package.is_empty() {
        String::new()
    } else {
        format!("{package}/")
    };
    let recorded = files
        .iter()
        .filter(|file| {
            file.source.repository == robot.source.repository
                && file.source.revision == robot.source.revision
        })
        .filter_map(|file| file.source_path.strip_prefix(&prefix))
        .collect::<std::collections::BTreeSet<_>>();
    let extras = current
        .files
        .iter()
        .filter(|(path, _)| geometry(path) && !recorded.contains(path.as_str()))
        .collect::<Vec<_>>();
    ensure!(
        extras.len() == 1,
        "historical display requires one explicit gallery cover"
    );
    let (path, file) = extras[0];
    safe_relative(path)?;
    ensure!(
        !path.contains('/'),
        "gallery cover must be separate from model resource directories"
    );
    let media_type = match path
        .rsplit_once('.')
        .map(|(_, suffix)| suffix.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => anyhow::bail!("extra source is not a supported gallery image"),
    };
    let preview = current
        .preview
        .as_ref()
        .and_then(|preview| preview.thumbnail.as_ref())
        .context("gallery cover has no thumbnail binding")?;
    let blob = file
        .git_blob
        .as_ref()
        .context("gallery cover has no blob identity")?;
    ensure!(
        blob.len() == 40
            && blob
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
        "gallery cover identity differs from thumbnail binding"
    );
    let same_thumbnail = preview.sha256.as_ref() == Some(&file.sha256);
    if same_thumbnail {
        ensure!(
            preview
                .git_blob
                .as_ref()
                .is_none_or(|expected| expected == blob),
            "gallery thumbnail blob differs from its source image"
        );
    }
    let bytes = file.bytes.context("gallery cover has no byte count")?;
    ensure!(
        bytes > 0 && bytes <= COVER_LIMIT,
        "gallery cover exceeds display bound"
    );
    ensure!(
        current
            .preview
            .as_ref()
            .and_then(|preview| preview.model.as_ref())
            .is_some(),
        "historical display requires an expressly bound original model preview"
    );
    let mut physical = current.clone();
    physical.files.remove(path);
    matches_run(&physical, robot, files)?;
    Ok(GalleryCover {
        path: path.clone(),
        sha256: file.sha256.clone(),
        bytes,
        media_type,
        same_thumbnail,
    })
}

fn source_bound_preview(
    record: &ArtifactRecord,
    preview: &Preview,
    robot: &InputFile,
    limit: u64,
) -> Result<(u64, Option<crate::api::Digest>)> {
    ensure!(
        record.artifact_id == preview.artifact_id
            && record.state == ArtifactState::Available
            && record.name.as_str() == preview.name,
        "authored preview Artifact is unavailable or differs"
    );
    let bytes = record.size.context("preview byte count missing")?.bytes();
    ensure!(bytes > 0 && bytes <= limit, "preview exceeds display bound");
    let metadata = record.metadata.as_object();
    if let Some(revision) = metadata.get("libraryRevision") {
        ensure!(
            revision.as_str() == Some(robot.source.revision.as_str()),
            "preview library revision differs from the recorded model"
        );
    }
    // Some publishers additionally name the native model directly. These fields
    // retain that meaning; sourceRevision alone may instead name a project.
    if metadata.contains_key("sourceRepository") || metadata.contains_key("sourceSha256") {
        ensure!(
            metadata.get("sourceRepository").and_then(Value::as_str)
                == Some(robot.source.repository.as_str()),
            "preview source repository differs"
        );
        for (field, expected) in [
            ("sourceRevision", robot.source.revision.as_str()),
            ("path", robot.source_path.as_str()),
            ("sourceSha256", robot.sha256.as_str()),
        ] {
            ensure!(
                metadata.get(field).and_then(Value::as_str) == Some(expected),
                "preview native source identity differs"
            );
        }
    }
    if let Some(report) = metadata.get("sourceReport") {
        let report = report.as_str().context("invalid preview source report")?;
        ensure!(
            record
                .provenance
                .derived_from
                .iter()
                .any(|parent| parent.to_string() == report),
            "preview source report differs from native derivation"
        );
    }
    let sha256 = metadata
        .get("sha256")
        .map(|value| -> Result<crate::api::Digest> {
            value
                .as_str()
                .context("invalid preview SHA")?
                .to_owned()
                .try_into()
                .map_err(anyhow::Error::msg)
        })
        .transpose()?;
    if let Some(expected) = &preview.sha256 {
        ensure!(
            sha256.as_ref().is_none_or(|actual| actual == expected),
            "preview SHA differs from authored binding"
        );
    }
    if let Some(expected) = &preview.git_blob {
        ensure!(
            metadata.get("gitBlob").and_then(Value::as_str) == Some(expected.as_str()),
            "preview blob differs from authored binding"
        );
    }
    Ok((bytes, sha256.or_else(|| preview.sha256.clone())))
}

fn original_model_preview(
    record: &ArtifactRecord,
    preview: &Preview,
    robot: &InputFile,
) -> Result<()> {
    ensure!(
        matches!(
            record.media_type.as_str(),
            "model/vnd.usdz+zip" | "model/gltf-binary"
        ),
        "model preview is not a supported model"
    );
    source_bound_preview(record, preview, robot, 256 * 1024 * 1024)?;
    Ok(())
}

enum PreviewKind {
    Model,
    Thumbnail,
}

async fn check_preview(
    record: &ArtifactRecord,
    preview: &Preview,
    robot: &InputFile,
    kind: PreviewKind,
    body: Option<impl tokio::io::AsyncRead + Unpin>,
) -> Result<()> {
    match kind {
        PreviewKind::Model => original_model_preview(record, preview, robot)?,
        PreviewKind::Thumbnail => {
            original_thumbnail_proof(record, preview, robot)?;
        }
    }
    if let Some(expected) = &preview.sha256 {
        let size = record.size.context("preview size missing")?.bytes();
        let body = body.context("preview digest requires the original bytes")?;
        ensure!(
            crate::admission::digest_reader(body, size).await? == *expected,
            "preview bytes differ from the manifest"
        );
    }
    Ok(())
}

async fn preview_record(
    artifacts: &ArtifactClient,
    preview: &Preview,
    robot: &InputFile,
    kind: PreviewKind,
) -> Result<ArtifactRecord> {
    let artifact = preview.artifact_id;
    // Artifact metadata is authored by its publisher. Only the object bytes
    // can establish a digest asserted by the model manifest.
    let (record, body) = if preview.sha256.is_some() {
        let download = artifacts.download(artifact).await?;
        ensure!(
            download.length.is_none_or(|length| download
                .artifact
                .size
                .is_some_and(|size| length == size.bytes())),
            "preview response size differs"
        );
        (download.artifact, Some(download.body.into_reader()))
    } else {
        let entry = artifacts
            .calls()
            .read(ReadArtifact { artifact })
            .timeout(Duration::from_secs(5))
            .await?;
        (entry.artifact, None)
    };
    check_preview(&record, preview, robot, kind, body).await?;
    Ok(record)
}

struct PortraitProof {
    bytes: u64,
    sha256: Option<crate::api::Digest>,
}

fn original_thumbnail_proof(
    record: &ArtifactRecord,
    preview: &Preview,
    robot: &InputFile,
) -> Result<PortraitProof> {
    ensure!(
        matches!(
            record.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        ),
        "portrait is not a supported image"
    );
    let (bytes, sha256) = source_bound_preview(record, preview, robot, COVER_LIMIT)?;
    Ok(PortraitProof { bytes, sha256 })
}

fn portrait_bytes_check(bytes: &[u8], proof: &PortraitProof) -> Result<()> {
    ensure!(
        bytes.len() as u64 == proof.bytes
            && proof
                .sha256
                .as_ref()
                .is_none_or(|expected| &crate::admission::digest(bytes) == expected),
        "portrait bytes differ from their immutable Artifact proof"
    );
    Ok(())
}

fn shared_preview_provenance(model: &ArtifactRecord, image: &ArtifactRecord) -> Result<()> {
    let model = model.metadata.as_object();
    let image = image.metadata.as_object();
    if model.contains_key("sourceReport") || image.contains_key("sourceReport") {
        ensure!(
            model.get("sourceReport") == image.get("sourceReport")
                && model.get("sourceRevision") == image.get("sourceRevision"),
            "authored model and portrait provenance differs"
        );
    }
    Ok(())
}

fn gallery_artifact(
    record: &ArtifactRecord,
    preview: &Preview,
    cover: &GalleryCover,
) -> Result<()> {
    ensure!(
        record.artifact_id == preview.artifact_id
            && record.state == ArtifactState::Available
            && record.name.as_str() == preview.name
            && record.media_type.as_str() == cover.media_type
            && record.size.is_some_and(|size| size.bytes() == cover.bytes),
        "gallery thumbnail name/type/size differs from its source binding"
    );
    Ok(())
}

fn gallery_bytes(bytes: &[u8], cover: &GalleryCover) -> Result<()> {
    ensure!(
        bytes.len() as u64 == cover.bytes && crate::admission::digest(bytes) == cover.sha256,
        "gallery Artifact bytes differ from their source binding"
    );
    Ok(())
}

async fn verify_historical_cover(
    reader: &Reader,
    artifacts: &ArtifactClient,
    source: &SourceIdentity,
    robot: &InputFile,
    presentation: &Presentation,
    cover: &GalleryCover,
) -> Result<(ArtifactRecord, ArtifactRecord)> {
    use tokio::io::AsyncReadExt as _;
    let previews = presentation
        .preview
        .as_ref()
        .context("model previews missing")?;
    let model = previews
        .model
        .as_ref()
        .context("original model preview missing")?;
    // Validate original model identity before requesting any image Artifact.
    let model_record = preview_record(artifacts, model, robot, PreviewKind::Model).await?;
    let image = previews
        .thumbnail
        .as_ref()
        .context("gallery thumbnail missing")?;
    let package = package_root(robot)?;
    let path = if package.is_empty() {
        cover.path.clone()
    } else {
        format!("{package}/{}", cover.path)
    };
    let source_image = reader.presentation_cover(source, &path, &cover.sha256, cover.bytes);
    let artifact_image = async {
        let download = artifacts.download(image.artifact_id).await?;
        shared_preview_provenance(&model_record, &download.artifact)?;
        let mut portrait_binding = image.clone();
        if cover.same_thumbnail {
            portrait_binding.git_blob = None;
        }
        let proof = original_thumbnail_proof(&download.artifact, &portrait_binding, robot)?;
        if cover.same_thumbnail {
            gallery_artifact(&download.artifact, image, cover)?;
        }
        ensure!(
            download.length.is_none_or(|size| size == proof.bytes),
            "portrait response size differs"
        );
        let mut bytes = Vec::new();
        download
            .body
            .into_reader()
            .take(COVER_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await?;
        portrait_bytes_check(&bytes, &proof)?;
        if cover.same_thumbnail {
            gallery_bytes(&bytes, cover)?;
        }
        Ok::<_, anyhow::Error>(download.artifact)
    };
    let (_, image) = tokio::try_join!(source_image, artifact_image)?;
    Ok((model_record, image))
}

async fn artifact_link(artifacts: &ArtifactClient, id: ArtifactId) -> Result<AssetViewLink> {
    let entry = artifacts
        .calls()
        .read(ReadArtifact { artifact: id })
        .timeout(Duration::from_secs(10))
        .await?;
    ensure!(
        entry.artifact.state == ArtifactState::Available,
        "preview is not available"
    );
    ensure!(
        entry.artifact.artifact_id == id,
        "artifact identity differs"
    );
    view_link(&entry.artifact)
}

fn view_link(record: &ArtifactRecord) -> Result<AssetViewLink> {
    let name = record.name.as_str();
    Ok(AssetViewLink {
        artifact: record.artifact_id,
        name: name.to_owned(),
        view_uri: view_uri("artifact", &record.artifact_id.to_string(), None, name)?,
    })
}

async fn thumbnail(artifacts: &ArtifactClient, id: ArtifactId) -> Result<String> {
    use veoveo_mcp_thumb::contract::{ArtifactRef, FileSource, ThumbnailRequest, ThumbnailSize};
    let picture = artifacts
        .calls()
        .call(ThumbnailRequest {
            source: FileSource::Artifact {
                artifact: ArtifactRef::parse(id.to_string())?,
            },
            size: ThumbnailSize::Small,
        })
        .timeout(Duration::from_secs(20))
        .await?;
    picture_uri(picture.media_type.as_deref(), picture.data.as_deref())
}

fn picture_uri(mime: Option<&str>, data: Option<&str>) -> Result<String> {
    let mime = mime.context("thumbnail has no media type")?;
    let data = data.context("thumbnail has no encoded bytes")?;
    ensure!(
        data.len() <= 128 * 1024,
        "thumbnail exceeds inline picture bound"
    );
    let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
    let valid = match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    ensure!(valid, "thumbnail is not a supported encoded image");
    Ok(format!("data:{mime};base64,{data}"))
}

async fn scene_presentation(
    reader: &Reader,
    artifacts: &ArtifactClient,
    scene: &InputFile,
    files: &[InputFile],
    asset: &mut VerifiedAsset,
) -> Result<Option<String>> {
    use veoveo_mcp_usd::contract::{
        BranchName, InspectStageRequest, RepositoryId, StagePath, ThumbnailRequest,
    };
    let inspected = artifacts
        .calls()
        .call(InspectStageRequest {
            repository: RepositoryId::parse(scene.source.repository.as_str())?,
            branch: BranchName::parse(format!("@{}", scene.source.revision.as_str()))?,
            path: StagePath::parse(&scene.source_path)?,
        })
        .timeout(Duration::from_secs(10))
        .await?;
    // Names come from native USD dependency discovery and exact independently
    // authorized recorded layer bytes, never an unrelated library file.
    for path in inspected.layers.iter().chain(inspected.missing.iter()) {
        if !path.starts_with("library/") {
            continue;
        }
        if let Ok(layer) = file(files, path) {
            reader.verified_input(layer).await?;
            let leaf = path.rsplit('/').next().context("layer has no filename")?;
            let name = if leaf.starts_with("base.") {
                path.rsplit_once('/')
                    .and_then(|(parent, _)| parent.rsplit('/').next())
                    .unwrap_or(leaf)
            } else {
                leaf
            };
            asset.name = human_name(name);
            break;
        }
    }
    if !inspected.missing.is_empty() {
        return Ok(None);
    }
    // Even a native thumbnail cache hit follows current reads of every recorded
    // contributing layer. Missing/unknown dependencies do not admit a preview.
    for path in &inspected.layers {
        reader.verified_input(file(files, path)?).await?;
    }
    let request: ThumbnailRequest = serde_json::from_value(serde_json::json!({
        "repository":scene.source.repository.as_str(),"branch":format!("@{}",scene.source.revision.as_str()),"path":scene.source_path,"size":"small"
    }))?;
    let picture = artifacts
        .calls()
        .call(request)
        .timeout(Duration::from_secs(20))
        .await?;
    Ok(Some(picture_uri(
        picture.media_type.as_deref(),
        picture.data.as_deref(),
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn input(model: &str, file: &str, digest: &str) -> InputFile {
        serde_json::from_value(json!({"logicalPath":format!("library/robots/vendor/{model}/{file}"),"source":{"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"/"},"sourcePath":format!("robots/vendor/{model}/{file}"),"address":"recorded-address","sha256":digest.repeat(32),"size":1})).unwrap()
    }

    #[test]
    fn nexus_definition_requires_the_proved_report_and_its_exact_native_source() {
        let run = veoveo_types::TaskId::parse("019a5b30-0000-7000-8000-000000000001").unwrap();
        let id = ArtifactId::parse("019a5b30-0000-7000-8000-000000000002").unwrap();
        let recording = ArtifactId::parse("019a5b30-0000-7000-8000-000000000003").unwrap();
        let sha = "ab".repeat(32);
        let member = crate::api::evidence::MemberReceipt {
            artifact: id,
            sha256: sha.clone().try_into().unwrap(),
            bytes: 12,
        };
        let mut scenario: crate::api::evidence::InputSource = serde_json::from_value(json!({
            "sha256":"cd".repeat(32),
            "source":{
                "logical":{"repository":"aa".repeat(16),"revision":"ab".repeat(32),"path":"mounted/run.rhai"},
                "contributor":{"repository":"bb".repeat(16),"revision":"ef".repeat(32),"path":"src/run.rhai"},
                "digest":format!("sha384:{}","de".repeat(48)),"bytes":123
            }
        })).unwrap();
        let mut report: crate::api::RunInspection = serde_json::from_value(json!({
            "report":id, "name":"run", "createdAt":"2026-01-01T00:00:00Z",
            "sha256":sha,"poseRecording":recording,
            "document":{"taskId":run,"backend":"nexus","inputDigests":{"scenario":scenario.sha256}}
        }))
        .unwrap();
        let checked = |r: &crate::api::RunInspection,
                       source: &crate::api::evidence::InputSource| {
            nexus_definition(r, run, &member, recording, source)
        };
        let definition = checked(&report, &scenario).unwrap();
        assert_eq!(definition.repository.as_str(), "bb".repeat(16));
        assert_eq!(definition.revision.as_str(), "ef".repeat(32));
        assert_eq!(definition.path, "src/run.rhai");
        assert_eq!(definition.sha256, scenario.sha256);
        assert!(nexus_assets(&report, None, None).definition.is_none());
        assert!(crate::history::trial_index(&report.document, Some("trial-0000")).is_err());
        let mut changed = report.clone();
        changed.report = recording;
        assert!(checked(&changed, &scenario).is_none());
        changed = report.clone();
        changed.sha256 = scenario.sha256.clone();
        assert!(checked(&changed, &scenario).is_none());
        changed = report.clone();
        changed.document["inputDigests"]["scenario"] = sha.into();
        assert!(checked(&changed, &scenario).is_none());
        scenario.source = None;
        assert!(checked(&report, &scenario).is_none());
        report.pose_recording = None;
        assert!(
            nexus_assets(&report, None, Some("https://sim.example"))
                .review_uri
                .is_none()
        );
    }

    #[test]
    fn usd_model_preview_uses_exact_native_identity_and_recorded_layer_proof() {
        let robot = input("walker", "model.usdc", "ab");
        let layer = input("walker", "geometry.usdc", "cd");
        let report: veoveo_mcp_usd::contract::StageReport = serde_json::from_value(json!({
            "format":veoveo_mcp_usd::contract::STAGE_FORMAT,
            "repository":robot.source.repository,"branch":format!("@{}",robot.source.revision.as_str()),
            "path":robot.source_path,"address":robot.address,
            "layers":[robot.source_path,layer.source_path],"missing":[],"bytes":5,
            "prims":1,"types":[],"cameras":[],"variantSets":[],"payloads":[],"truncated":false,
            "startTimeCode":0.0,"endTimeCode":0.0,"timeCodesPerSecond":24.0
        })).unwrap();
        let files = vec![robot.clone(), layer.clone()];
        assert_eq!(
            usd_model_layers(&report, &robot, &files).unwrap(),
            vec![&layer, &robot]
        );
        assert!(usd_model_layers(&report, &robot, std::slice::from_ref(&robot)).is_err());
        let mut foreign = layer.clone();
        foreign.source.revision = "ef".repeat(32).try_into().unwrap();
        assert!(usd_model_layers(&report, &robot, &[robot.clone(), foreign]).is_err());
        for (field, value) in [
            ("address", json!("other-address")),
            ("branch", json!(format!("@{}", "ef".repeat(32)))),
            ("repository", json!("ef".repeat(16))),
            ("path", json!("other.usdc")),
            ("missing", json!(["private-layer.usdc"])),
            ("truncated", json!(true)),
            ("layers", json!([robot.source_path, robot.source_path])),
        ] {
            let mut changed = serde_json::to_value(&report).unwrap();
            changed[field] = value;
            let changed = serde_json::from_value(changed).unwrap();
            assert!(
                usd_model_layers(&changed, &robot, &files).is_err(),
                "{field}"
            );
        }
        let mut root_only = report;
        root_only.layers = vec![robot.source_path.clone()];
        assert_eq!(
            usd_model_layers(&root_only, &robot, &[]).unwrap(),
            vec![&robot]
        );
        let texture = input("walker", "textures/body.png", "ef");
        root_only.missing = vec![texture.source_path.clone()];
        assert_eq!(
            usd_model_layers(&root_only, &robot, std::slice::from_ref(&texture)).unwrap(),
            vec![&robot, &texture]
        );
        assert!(usd_model_layers(&root_only, &robot, &[]).is_err());
        root_only.missing = vec![layer.source_path.clone()];
        assert!(usd_model_layers(&root_only, &robot, &files).is_err());
    }

    #[tokio::test]
    async fn same_request_participants_share_one_exact_scene_and_optional_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cell = tokio::sync::OnceCell::new();
        let calls = AtomicUsize::new(0);
        let binding = crate::admission::digest(b"same scene and full pinned closure");
        let initialize = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            ScenePreview {
                binding: binding.clone(),
                asset: None,
                picture: None,
                issues: vec!["The native stage preview is unavailable for this request.".into()],
            }
        };
        let (red, blue) = tokio::join!(
            shared_scene(&cell, &binding, initialize),
            shared_scene(&cell, &binding, initialize)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(red.unwrap().issues, blue.unwrap().issues);
        let changed = crate::admission::digest(b"different contributor or scene");
        assert!(shared_scene(&cell, &changed, initialize).await.is_err());
        // Another caller request owns another cell and performs its own reads.
        let fresh = tokio::sync::OnceCell::new();
        shared_scene(&fresh, &binding, initialize).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn historical_training_projection_keeps_only_explicit_native_requested_settings() {
        let native = serde_json::json!({"standingCommandSampling":{"requested":0.0},
            "wheelVelocityPenalty":{"requested":-0.01}});
        assert_eq!(
            retained_training_setting(&native, "standingCommandSampling").unwrap(),
            Some(0.0)
        );
        assert_eq!(
            retained_training_setting(&native, "wheelVelocityPenalty").unwrap(),
            Some(-0.01)
        );
        assert_eq!(
            retained_training_setting(&serde_json::json!({}), "standingCommandSampling").unwrap(),
            None
        );
        assert_eq!(
            retained_training_setting(
                &serde_json::json!({"standingCommandSampling":{"requested":null}}),
                "standingCommandSampling"
            )
            .unwrap(),
            None
        );
        assert!(
            retained_training_setting(
                &serde_json::json!({"standingCommandSampling":{"requested":true}}),
                "standingCommandSampling"
            )
            .is_err()
        );
    }

    #[test]
    fn retained_paired_rhai_context_is_independent_of_current_launch_fields_and_metadata() {
        let mut scenario = input("old", "source", "ab");
        scenario.logical_path = "scenarios/retained-pair.rhai".into();
        scenario.source_path = scenario.logical_path.clone();
        let mut mission = scenario.clone();
        mission.logical_path = "missions/tag/package.rhai".into();
        mission.source_path = mission.logical_path.clone();
        let red = input("red", "urdf/red.urdf", "ab");
        let blue = input("blue", "urdf/blue.urdf", "ab");
        let model = |asset: InputFile| crate::admission::SelectedRobot {
            name: "Retained robot".into(),
            package_files: vec![asset.clone()],
            asset,
            source_manifest: None,
            manifest_matches_package: false,
        };
        let selected = crate::admission::SelectedInputs {
            scenario: scenario.clone(),
            mission_name: Some("Original paired definition".into()),
            mission: mission.clone(),
            robot: None,
            participants: BTreeMap::from([
                ("red".into(), model(red.clone())),
                ("blue".into(), model(blue.clone())),
            ]),
            scene: None,
        };
        let mut report = serde_json::json!({"selection":selected});
        let files = vec![scenario.clone(), mission, red, blue];
        let context = recorded_context(&report, &files, &scenario.logical_path).unwrap();
        assert_eq!(context.control.as_deref(), Some("virtual_tag"));
        assert_eq!(context.participants.len(), 2);
        assert_eq!(
            context
                .participants
                .iter()
                .find(|member| member.team == "red")
                .unwrap()
                .robot_asset,
            files[2].logical_path
        );
        report["selection"]["participants"]["red"]["asset"]["sha256"] = "ff".repeat(32).into();
        assert!(recorded_context(&report, &files, &scenario.logical_path).is_err());
    }

    #[test]
    fn historical_context_uses_only_retained_exact_selection_and_never_parses_old_definition() {
        let mut scenario = input("old", "source", "ab");
        scenario.logical_path = "scenarios/retained.json".into();
        scenario.source_path = scenario.logical_path.clone();
        let mut mission = scenario.clone();
        mission.logical_path = "missions/locomotion/package.rhai".into();
        mission.source_path = mission.logical_path.clone();
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let selected = crate::admission::SelectedInputs {
            scenario: scenario.clone(),
            mission_name: Some("Retained authored title".into()),
            mission: mission.clone(),
            robot: Some(crate::admission::SelectedRobot {
                name: "Retained robot".into(),
                asset: robot.clone(),
                package_files: vec![robot.clone()],
                source_manifest: None,
                manifest_matches_package: false,
            }),
            participants: BTreeMap::new(),
            scene: None,
        };
        let mut report = serde_json::json!({"selection":selected});
        let files = vec![scenario.clone(), mission, robot.clone()];
        let context = recorded_context(&report, &files, &scenario.logical_path).unwrap();
        assert_eq!(
            context.robot_asset.as_deref(),
            Some(robot.logical_path.as_str())
        );
        assert_eq!(
            context.display_name.as_deref(),
            Some("Retained authored title")
        );
        assert!(
            context.seed.is_none() && context.training.is_none() && context.acceptance.is_none()
        );
        report["selection"]["robot"]["asset"]["sha256"] = "cd".repeat(32).into();
        assert!(recorded_context(&report, &files, &scenario.logical_path).is_err());
        report["selection"] = Value::Null;
        assert!(recorded_context(&report, &files, &scenario.logical_path).is_err());
    }

    #[test]
    fn source_environment_serialization_distinguishes_authored_zero_from_omission() {
        let mut environment = NativeTrainingEnvironment {
            native_task: None,
            initialized: false,
            num_envs: 4096,
            max_iterations: 5000,
            seed: 17,
            rel_standing_envs: None,
            wheel_vel_penalty_weight: None,
        };
        let omitted = serde_json::to_value(&environment).unwrap();
        assert!(omitted.get("relStandingEnvs").is_none());
        assert!(omitted.get("wheelVelPenaltyWeight").is_none());
        environment.rel_standing_envs = Some(0.0);
        environment.wheel_vel_penalty_weight = Some(0.0);
        let zero = serde_json::to_value(&environment).unwrap();
        assert_eq!(zero["relStandingEnvs"], 0.0);
        assert_eq!(zero["wheelVelPenaltyWeight"], 0.0);
    }

    #[test]
    fn native_library_navigation_keeps_both_revision_and_file_branch_pinned() {
        let model = input("candidate", "urdf/candidate.urdf", "ab");
        let linked = library_link(&model.source).unwrap();
        let url = url::Url::parse(&format!("https://hub.example{}", linked.view_uri)).unwrap();
        assert_eq!(url.path(), "/apps/repo/activity");
        let query = url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(query["view"], "files");
        assert_eq!(query["repository"], model.source.repository.as_str());
        assert_eq!(
            query["branch"],
            format!("@{}", model.source.revision.as_str())
        );
        assert_eq!(query["revision"], model.source.revision.as_str());
        assert_eq!(linked.path, "/");
        assert!(!query.contains_key("path"));

        let mut folder = model.source.clone();
        folder.path = "robots/unitree models".into();
        let linked = library_link(&folder).unwrap();
        let url = url::Url::parse(&format!("https://hub.example{}", linked.view_uri)).unwrap();
        let query = url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(query["path"], folder.path);
        assert_eq!(query["revision"], folder.revision.as_str());
        assert_eq!(query["branch"], format!("@{}", folder.revision.as_str()));
        assert_eq!(linked.path, folder.path);
        folder.path = "../private".into();
        assert!(library_link(&folder).is_err());
    }
    #[test]
    fn optional_scene_projection_does_not_require_private_contributors_to_read_public_sources() {
        let robot = input("test_model", "urdf/test.urdf", "ab");
        let mut ontology = robot.clone();
        ontology.logical_path = "missions/tag/ontologies/tag.rhai".into();
        let files = vec![robot.clone(), ontology.clone()];
        assert!(projected_scene(&files, Some("team-layer/private.usda")).is_none());
        assert_eq!(file(&files, &robot.logical_path).unwrap(), &robot);
        assert_eq!(file(&files, &ontology.logical_path).unwrap(), &ontology);
        assert!(reference(file(&files, &robot.logical_path).unwrap()).is_ok());
        let mut public_scene = robot;
        public_scene.logical_path = "OpenCourt.usda".into();
        let mut public_files = files;
        public_files.push(public_scene.clone());
        assert_eq!(
            projected_scene(&public_files, Some("OpenCourt.usda")),
            Some(&public_scene)
        );
        assert!(projected_scene(&public_files, None).is_none());
    }
    #[test]
    fn materialized_package_root_and_mixed_native_origins_do_not_reject_ordinary_inputs() {
        let mut robot = input("go2", "urdf/go2.urdf", "ab");
        robot.source_path = "urdf/go2.urdf".into();
        let mut mesh = input("go2", "meshes/base.dae", "cd");
        mesh.source_path = "meshes/base.dae".into();
        mesh.source.repository = "ef".repeat(16).try_into().unwrap();
        let files = vec![robot.clone(), mesh.clone()];
        let manifest = json!({"entry":"urdf/go2.urdf","displayName":"Pinned authored model",
            "files":{"urdf/go2.urdf":{"sha256":"ab".repeat(32)},"meshes/base.dae":{"sha256":"cd".repeat(32)}}});
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let (name, actual, verified) = admitted_model(&robot, &files, Some(&bytes)).unwrap();
        assert_eq!(name.as_deref(), Some("Pinned authored model"));
        assert_eq!(actual, files);
        assert!(verified);
        assert_ne!(actual[0].source.repository, actual[1].source.repository);
        assert_eq!(package_root(&robot).unwrap(), "");
        let (name, actual, verified) = admitted_model(&robot, &files, None).unwrap();
        assert!(name.is_none());
        assert_eq!(actual, files);
        assert!(!verified);
        let mut direct = robot.clone();
        direct.logical_path = "chosen.urdf".into();
        let (name, actual, verified) =
            admitted_model(&direct, &[direct.clone()], Some(&bytes)).unwrap();
        assert!(name.is_none());
        assert_eq!(actual, [direct]);
        assert!(!verified);
    }

    #[test]
    fn admitted_identity_keeps_only_selected_package_and_verified_display_name() {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let mesh = input("a1", "meshes/base.dae", "cd");
        let sibling = input("go2", "urdf/go2.urdf", "ef");
        let files = vec![robot.clone(), mesh.clone(), sibling];
        let mut manifest = json!({"entry":"urdf/a1.urdf","displayName":"Authored A1 label",
            "files":{"urdf/a1.urdf":{"sha256":"ab".repeat(32)},"meshes/base.dae":{"sha256":"cd".repeat(32)}}});
        let (name, selected, _) = admitted_model(
            &robot,
            &files,
            Some(&serde_json::to_vec(&manifest).unwrap()),
        )
        .unwrap();
        assert_eq!(name.as_deref(), Some("Authored A1 label"));
        assert_eq!(selected, [robot.clone(), mesh]);
        manifest["files"]["meshes/base.dae"]["sha256"] = json!("ef".repeat(32));
        let (name, selected, _) = admitted_model(
            &robot,
            &files,
            Some(&serde_json::to_vec(&manifest).unwrap()),
        )
        .unwrap();
        assert!(name.is_none());
        assert_eq!(selected.len(), 2);
        assert_eq!(selected[0], robot);
    }

    #[test]
    fn older_or_unusable_model_metadata_does_not_invent_a_display_identity() {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let files = vec![robot.clone()];
        let old =
            json!({"entry":"urdf/a1.urdf","files":{"urdf/a1.urdf":{"sha256":"ab".repeat(32)}}});
        let old_bytes = serde_json::to_vec(&old).unwrap();
        for bytes in [
            None,
            Some(b"not json".as_slice()),
            Some(old_bytes.as_slice()),
        ] {
            let (name, selected, _) = admitted_model(&robot, &files, bytes).unwrap();
            assert!(name.is_none());
            assert_eq!(selected, files);
        }
    }

    #[test]
    fn source_failures_name_a_safe_component_without_leaking_provider_text() {
        let error =
            anyhow::anyhow!("private URL and opaque identifiers").context(SelectionPhase("robot"));
        assert_eq!(failure_phase(&error), "robot");
        let message = source_message(failure_phase(&error));
        assert!(message.contains("robot source"));
        assert!(!message.contains("private URL"));
        assert!(!message.contains("opaque identifiers"));
        assert_eq!(
            failure_phase(&anyhow::anyhow!("invalid binding")),
            "binding"
        );
    }

    #[test]
    fn selected_model_is_explicit_and_names_are_not_universally_go2() {
        assert_eq!(human_name("a1.urdf"), "A1");
        assert_eq!(human_name("lite3.urdf"), "Lite3");
        assert_eq!(human_name("go2_description.urdf"), "Go2");
        assert!(
            file(
                &[input("a1", "urdf/a1.urdf", "ab")],
                "library/robots/vendor/go2/urdf/go2.urdf"
            )
            .is_err()
        );
    }
    #[test]
    fn newer_presentation_must_match_the_original_complete_model_geometry() {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let mesh = input("a1", "meshes/base.dae", "ef");
        let mut presentation: Presentation = serde_json::from_value(json!({"entry":"urdf/a1.urdf","displayName":"A1","files":{"urdf/a1.urdf":{"sha256":"ab".repeat(32)},"meshes/base.dae":{"sha256":"ef".repeat(32)}}})).unwrap();
        assert!(matches_run(&presentation, &robot, &[robot.clone(), mesh.clone()]).is_ok());
        presentation.files.remove("meshes/base.dae");
        assert!(matches_run(&presentation, &robot, &[robot.clone(), mesh]).is_err());
        presentation.entry = "urdf/another.urdf".into();
        assert!(matches_run(&presentation, &robot, std::slice::from_ref(&robot)).is_err());
    }
    fn cover_fixture() -> (InputFile, Vec<InputFile>, Presentation, Presentation) {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let files = vec![
            robot.clone(),
            input("a1", "meshes/base.dae", "ef"),
            input("a1", "meshes/body.png", "cd"),
        ];
        let original: Presentation = serde_json::from_value(json!({
        "entry":"urdf/a1.urdf","files":{
            "urdf/a1.urdf":{"sha256":"ab".repeat(32)},
            "meshes/base.dae":{"sha256":"ef".repeat(32)},
            "meshes/body.png":{"sha256":"cd".repeat(32)}
        }}))
        .unwrap();
        let mut current = original.clone();
        current.display_name = "Unitree A1".into();
        current.files.insert(
            "gallery.png".into(),
            serde_json::from_value(json!({
                "sha256":crate::admission::digest(b"synthetic image bytes"),
                "bytes":b"synthetic image bytes".len(),"gitBlob":"12".repeat(20)
            }))
            .unwrap(),
        );
        current.preview = Some(serde_json::from_value(json!({
            "thumbnail":{"artifactId":ArtifactId::new(),"name":"authored-model.png",
                "sha256":crate::admission::digest(b"synthetic image bytes"),"gitBlob":"12".repeat(20)},
            "model":{"artifactId":ArtifactId::new(),"name":"original-model.usdz"}
        })).unwrap());
        (robot, files, original, current)
    }

    fn model_record(preview: &Preview, robot: &InputFile) -> ArtifactRecord {
        serde_json::from_value(json!({
            "artifactId":preview.artifact_id,"name":preview.name,"mediaType":"model/vnd.usdz+zip",
            "size":1024,"owner":"source-author@example.com","labels":[],"releaseState":"private",
            "state":"available","provenance":{"caller":"source-author@example.com"},
            "metadata":{"kind":"model-preview","sourceRepository":robot.source.repository,
                "sourceRevision":robot.source.revision,"path":robot.source_path,"sourceSha256":robot.sha256},
            "createdAt":"2026-11-24T00:00:00Z"
        })).unwrap()
    }

    #[test]
    fn historical_gallery_exception_preserves_every_recorded_physical_digest() {
        let (robot, files, original, current) = cover_fixture();
        assert!(original.display_name.is_empty());
        assert!(matches_run(&original, &robot, &files).is_ok());
        assert!(matches_run(&current, &robot, &files).is_err()); // admission stays strict
        let cover = historical_cover(&current, Some(&original), &robot, &files).unwrap();
        assert_eq!(cover.path, "gallery.png");
        gallery_bytes(b"synthetic image bytes", &cover).unwrap();
        assert!(gallery_bytes(b"wrong bytes", &cover).is_err());
        for path in ["meshes/body.png", "meshes/base.dae", "urdf/a1.urdf"] {
            let mut changed = current.clone();
            changed.files.get_mut(path).unwrap().sha256 =
                crate::api::Digest::try_from("00".repeat(32)).unwrap();
            assert!(historical_cover(&changed, Some(&original), &robot, &files).is_err());
        }
        for path in ["meshes/new.dae", "meshes/new.png", "new-texture.png"] {
            let mut changed = current.clone();
            changed.files.insert(
                path.into(),
                serde_json::from_value(json!({"sha256":"11".repeat(32)})).unwrap(),
            );
            assert!(historical_cover(&changed, Some(&original), &robot, &files).is_err());
        }
        let mut absent = original.clone();
        absent.files.remove("meshes/body.png");
        assert!(historical_cover(&current, Some(&absent), &robot, &files).is_err());
    }

    #[test]
    fn recorded_geometry_proves_historical_portrait_without_an_old_source_manifest() {
        let (robot, files, _, mut current) = cover_fixture();
        let image = current
            .preview
            .as_mut()
            .unwrap()
            .thumbnail
            .as_mut()
            .unwrap();
        // Original authored references may bind just an immutable Artifact ID
        // and name. Its own currently readable record must supply the proof.
        image.sha256 = None;
        image.git_blob = None;
        let cover = historical_cover(&current, None, &robot, &files).unwrap();
        assert!(!cover.same_thumbnail);
        let image = current
            .preview
            .as_ref()
            .unwrap()
            .thumbnail
            .as_ref()
            .unwrap();
        let portrait_bytes = b"different synthetic original-model portrait";
        let mut value = serde_json::to_value(model_record(image, &robot)).unwrap();
        value["mediaType"] = json!("image/png");
        value["size"] = json!(portrait_bytes.len());
        value["metadata"]["sha256"] = json!(crate::admission::digest(portrait_bytes));
        let record = serde_json::from_value(value.clone()).unwrap();
        let portrait = original_thumbnail_proof(&record, image, &robot).unwrap();
        assert_ne!(portrait.sha256.as_ref(), Some(&cover.sha256));
        portrait_bytes_check(portrait_bytes, &portrait).unwrap();
        assert!(portrait_bytes_check(b"wrong portrait", &portrait).is_err());
        for field in ["sourceRepository", "sourceRevision", "path", "sourceSha256"] {
            let mut changed = value.clone();
            changed["metadata"].as_object_mut().unwrap().remove(field);
            let changed = serde_json::from_value(changed).unwrap();
            assert!(
                original_thumbnail_proof(&changed, image, &robot).is_err(),
                "{field}"
            );
        }
        let mut incomplete = files;
        incomplete.pop();
        assert!(historical_cover(&current, None, &robot, &incomplete).is_err());
    }

    #[test]
    fn separately_declared_portrait_keeps_its_own_hash_instead_of_the_gallery_hash() {
        let (robot, files, original, mut current) = cover_fixture();
        let bytes = b"separate synthetic portrait";
        let image = current
            .preview
            .as_mut()
            .unwrap()
            .thumbnail
            .as_mut()
            .unwrap();
        image.sha256 = Some(crate::admission::digest(bytes));
        image.git_blob = Some("34".repeat(20));
        let cover = historical_cover(&current, Some(&original), &robot, &files).unwrap();
        assert!(!cover.same_thumbnail);
        let image = current
            .preview
            .as_ref()
            .unwrap()
            .thumbnail
            .as_ref()
            .unwrap();
        let mut value = serde_json::to_value(model_record(image, &robot)).unwrap();
        value["mediaType"] = json!("image/png");
        value["size"] = json!(bytes.len());
        value["metadata"]["sha256"] = json!(image.sha256);
        value["metadata"]["gitBlob"] = json!(image.git_blob);
        let record = serde_json::from_value(value.clone()).unwrap();
        let proof = original_thumbnail_proof(&record, image, &robot).unwrap();
        portrait_bytes_check(bytes, &proof).unwrap();
        value["metadata"]["sha256"] = json!(cover.sha256);
        assert!(
            original_thumbnail_proof(&serde_json::from_value(value).unwrap(), image, &robot)
                .is_err()
        );
    }

    #[test]
    fn source_owned_preview_ids_accept_original_native_artifact_provenance_without_report_reads() {
        let (robot, files, _, mut current) = cover_fixture();
        let previews = current.preview.as_mut().unwrap();
        previews.thumbnail.as_mut().unwrap().sha256 = None;
        previews.thumbnail.as_mut().unwrap().git_blob = None;
        let previews = current.preview.as_ref().unwrap();
        let model = previews.model.as_ref().unwrap();
        let image = previews.thumbnail.as_ref().unwrap();
        let source_report = ArtifactId::new();
        let project_revision = "12".repeat(32);
        let bytes = b"synthetic independently authored model portrait";
        let record = |preview: &Preview, media: &str, size: usize, sha: crate::api::Digest| {
            let mut value = serde_json::to_value(model_record(preview, &robot)).unwrap();
            value["mediaType"] = json!(media);
            value["size"] = json!(size);
            value["metadata"] = json!({"kind":"robot-model-preview",
                "libraryRevision":robot.source.revision,"sourceRevision":project_revision,
                "sourceReport":source_report,"sha256":sha});
            value["provenance"]["derivedFrom"] = json!([source_report]);
            value
        };
        let model_value = record(
            model,
            "model/vnd.usdz+zip",
            1024,
            crate::admission::digest(b"synthetic model"),
        );
        let image_value = record(
            image,
            "image/png",
            bytes.len(),
            crate::admission::digest(bytes),
        );
        let model_record = serde_json::from_value(model_value.clone()).unwrap();
        let image_record = serde_json::from_value(image_value.clone()).unwrap();
        original_model_preview(&model_record, model, &robot).unwrap();
        let proof = original_thumbnail_proof(&image_record, image, &robot).unwrap();
        portrait_bytes_check(bytes, &proof).unwrap();
        shared_preview_provenance(&model_record, &image_record).unwrap();
        assert!(historical_cover(&current, None, &robot, &files).is_ok());

        for (field, value) in [
            ("libraryRevision", json!("34".repeat(32))),
            ("sourceReport", json!(ArtifactId::new())),
            ("sha256", json!("invalid")),
        ] {
            let mut changed = image_value.clone();
            changed["metadata"][field] = value;
            assert!(
                original_thumbnail_proof(&serde_json::from_value(changed).unwrap(), image, &robot)
                    .is_err()
            );
        }
        let other_report = ArtifactId::new();
        let mut changed = image_value;
        changed["metadata"]["sourceReport"] = json!(other_report);
        changed["provenance"]["derivedFrom"] = json!([other_report]);
        let changed = serde_json::from_value(changed).unwrap();
        original_thumbnail_proof(&changed, image, &robot).unwrap();
        assert!(shared_preview_provenance(&model_record, &changed).is_err());
    }

    #[test]
    fn historical_gallery_cover_requires_its_exact_separate_preview_identity_and_bounds() {
        let (robot, files, original, current) = cover_fixture();
        for change in 0..8 {
            let mut changed = current.clone();
            let image = changed
                .preview
                .as_mut()
                .unwrap()
                .thumbnail
                .as_mut()
                .unwrap();
            match change {
                0 => changed.preview.as_mut().unwrap().thumbnail = None,
                1 => image.git_blob = Some("ff".repeat(20)),
                2 => changed.files.get_mut("gallery.png").unwrap().bytes = None,
                3 => changed.files.get_mut("gallery.png").unwrap().bytes = Some(COVER_LIMIT + 1),
                4 => changed.preview.as_mut().unwrap().model = None,
                5 => {
                    let cover = changed.files.remove("gallery.png").unwrap();
                    changed.files.insert("meshes/gallery.png".into(), cover);
                }
                6 => {
                    let cover = changed.files.remove("gallery.png").unwrap();
                    changed.files.insert("gallery.dae".into(), cover);
                }
                _ => {
                    changed.files.get_mut("gallery.png").unwrap().git_blob =
                        Some("invalid blob".into())
                }
            }
            assert!(historical_cover(&changed, Some(&original), &robot, &files).is_err());
        }
    }

    #[tokio::test]
    async fn model_and_thumbnail_bind_the_actual_object_when_a_digest_is_declared() {
        let (robot, _, _, current) = cover_fixture();
        let mut model = current.preview.unwrap().model.unwrap();
        let mut value = serde_json::to_value(model_record(&model, &robot)).unwrap();
        value["size"] = json!(5);
        let record = serde_json::from_value(value.clone()).unwrap();
        check_preview(&record, &model, &robot, PreviewKind::Model, None::<&[u8]>)
            .await
            .unwrap();

        model.sha256 = Some(crate::admission::digest(b"bytes"));
        check_preview(
            &record,
            &model,
            &robot,
            PreviewKind::Model,
            Some(&b"bytes"[..]),
        )
        .await
        .unwrap();
        value["metadata"]["sha256"] = json!(model.sha256);
        for (media, thumbnail) in [("model/gltf-binary", false), ("image/png", true)] {
            value["mediaType"] = json!(media);
            let record = serde_json::from_value(value.clone()).unwrap();
            for (body, accepted) in [
                (Some(&b"bytes"[..]), true),
                (Some(&b"other"[..]), false),
                (Some(&b"byte"[..]), false),
                (Some(&b"bytes!"[..]), false),
                (None, false),
            ] {
                let kind = if thumbnail {
                    PreviewKind::Thumbnail
                } else {
                    PreviewKind::Model
                };
                assert_eq!(
                    check_preview(&record, &model, &robot, kind, body)
                        .await
                        .is_ok(),
                    accepted
                );
            }
            let wrong = if thumbnail {
                PreviewKind::Model
            } else {
                PreviewKind::Thumbnail
            };
            assert!(
                check_preview(&record, &model, &robot, wrong, Some(&b"bytes"[..]))
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn historical_model_and_thumbnail_records_require_current_exact_media_binding() {
        let (robot, files, original, current) = cover_fixture();
        let model = current.preview.as_ref().unwrap().model.as_ref().unwrap();
        let record = model_record(model, &robot);
        original_model_preview(&record, model, &robot).unwrap();
        for field in ["sourceRepository", "sourceRevision", "path", "sourceSha256"] {
            let mut value = serde_json::to_value(&record).unwrap();
            value["metadata"][field] = json!("different");
            let changed = serde_json::from_value(value).unwrap();
            assert!(original_model_preview(&changed, model, &robot).is_err());
        }
        for (field, value) in [
            ("name", json!("other.usdz")),
            ("mediaType", json!("application/octet-stream")),
            ("artifactId", json!(ArtifactId::new())),
        ] {
            let mut changed = serde_json::to_value(&record).unwrap();
            changed[field] = value;
            assert!(
                original_model_preview(&serde_json::from_value(changed).unwrap(), model, &robot)
                    .is_err()
            );
        }
        let image = current
            .preview
            .as_ref()
            .unwrap()
            .thumbnail
            .as_ref()
            .unwrap();
        let cover = historical_cover(&current, Some(&original), &robot, &files).unwrap();
        let mut image_record = serde_json::to_value(model_record(image, &robot)).unwrap();
        image_record["mediaType"] = json!("image/png");
        image_record["size"] = json!(cover.bytes);
        gallery_artifact(
            &serde_json::from_value(image_record.clone()).unwrap(),
            image,
            &cover,
        )
        .unwrap();
        for (field, value) in [
            ("name", json!("other.png")),
            ("mediaType", json!("image/jpeg")),
            ("size", json!(cover.bytes + 1)),
        ] {
            let mut changed = image_record.clone();
            changed[field] = value;
            assert!(
                gallery_artifact(&serde_json::from_value(changed).unwrap(), image, &cover).is_err()
            );
        }
    }

    #[tokio::test]
    async fn recheck_the_publisher_after_media_even_when_the_asset_was_readable() {
        use std::cell::Cell;
        let selected: crate::api::ProjectRepository = serde_json::from_value(json!({
            "repository":"ab".repeat(16), "name":"project", "provider":"workshop",
            "deployment":"019a5b30-0000-7000-8000-000000000002",
            "activeBranch":"experiment", "revision":"c".repeat(64), "roots":["robots"]
        }))
        .unwrap();
        let mut changed = selected.clone();
        changed.roots = vec!["other".into()];
        let mut replaced = selected.clone();
        replaced.deployment = "019a5b30-0000-7000-8000-000000000003".parse().unwrap();
        for observed in [Some(selected.clone()), Some(changed), Some(replaced), None] {
            let loaded = Cell::new(false);
            let allowed = observed.as_ref() == Some(&selected);
            let candidate = confirmed_preview(
                &selected,
                async {
                    loaded.set(true);
                    RobotPreview {
                        name: Some("candidate".into()),
                        thumbnail: Some("picture".into()),
                        ..Default::default()
                    }
                },
                async {
                    assert!(loaded.get());
                    observed.context("withdrawn")
                },
            )
            .await;
            assert_eq!(candidate.is_ok(), allowed);
            if let Ok(preview) = candidate {
                assert_eq!(preview.thumbnail.as_deref(), Some("picture"));
            }
        }
    }

    #[tokio::test]
    async fn refused_historical_cover_keeps_pinned_name_or_literal_source_without_replacement() {
        let (robot, files, original, _) = cover_fixture();
        let fallback = select_presentation::<(), _>(
            Err(anyhow::anyhow!("old manifest has no presentation")),
            async { anyhow::bail!("synthetic current Artifact grant denial") },
        )
        .await;
        assert!(fallback.is_err());
        let mut pinned = original;
        pinned.display_name = "Pinned A1".into();
        assert!(matches_run(&pinned, &robot, &files).is_ok());
        let kept = select_presentation(Ok((pinned, robot.source.revision.clone())), async {
            anyhow::bail!("synthetic current source/preview denial")
        })
        .await
        .unwrap();
        assert_eq!(kept.0.display_name, "Pinned A1");
        assert!(kept.0.preview.is_none());
    }

    fn manifest(preview: bool, mesh_digest: &str) -> Vec<u8> {
        let mut value = json!({"entry":"urdf/a1.urdf","displayName":"Unitree A1",
            "files":{"urdf/a1.urdf":{"sha256":"ab".repeat(32)},
                "meshes/base.dae":{"sha256":mesh_digest.repeat(32)}}});
        if preview {
            // Synthetic metadata fixture. Artifact visibility is checked separately at use.
            value["preview"] =
                json!({"thumbnail":{"artifactId":ArtifactId::new(),"name":"a1.webp"}});
        }
        serde_json::to_vec(&value).unwrap()
    }
    #[tokio::test]
    async fn existing_historical_manifest_without_display_fields_can_use_verified_head_preview() {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let files = [robot.clone(), input("a1", "meshes/base.dae", "ef")];
        let mut old: Value = serde_json::from_slice(&manifest(false, "ef")).unwrap();
        old.as_object_mut().unwrap().remove("displayName");
        let original = verified_presentation(&serde_json::to_vec(&old).unwrap(), &robot, &files)
            .map(|value| (value, robot.source.revision.clone()));
        assert!(original.is_err());
        let current_revision = crate::api::Revision::try_from("ef".repeat(32)).unwrap();
        let (selected, revision) = select_presentation(original, async {
            Ok((
                verified_presentation(&manifest(true, "ef"), &robot, &files)?,
                current_revision.clone(),
            ))
        })
        .await
        .unwrap();
        assert_eq!(selected.display_name, "Unitree A1");
        assert!(selected.preview.unwrap().thumbnail.is_some());
        assert_eq!(revision, current_revision);
        assert_ne!(revision, robot.source.revision);
    }
    #[tokio::test]
    async fn unusable_or_changed_current_metadata_preserves_usable_pinned_name() {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let files = [robot.clone(), input("a1", "meshes/base.dae", "ef")];
        for changed in [false, true] {
            let pinned = verified_presentation(&manifest(false, "ef"), &robot, &files).unwrap();
            let (selected, revision) =
                select_presentation(Ok((pinned, robot.source.revision.clone())), async {
                    if changed {
                        Ok((
                            verified_presentation(&manifest(true, "11"), &robot, &files)?,
                            robot.source.revision.clone(),
                        ))
                    } else {
                        anyhow::bail!("unavailable current source")
                    }
                })
                .await
                .unwrap();
            assert_eq!(revision, robot.source.revision);
            assert_eq!(selected.display_name, "Unitree A1");
            assert!(selected.preview.is_none());
        }
    }
    #[tokio::test]
    async fn complete_pinned_presentation_never_reads_current_head() {
        let robot = input("a1", "urdf/a1.urdf", "ab");
        let files = [robot.clone(), input("a1", "meshes/base.dae", "ef")];
        let pinned = verified_presentation(&manifest(true, "ef"), &robot, &files).unwrap();
        let selected = select_presentation(Ok((pinned, robot.source.revision.clone())), async {
            panic!("usable pinned presentation must not read a moving head")
        })
        .await
        .unwrap();
        assert_eq!(selected.1, robot.source.revision);
    }
    #[test]
    fn native_view_links_keep_exact_pins_and_encode_each_path_segment() {
        let value = view_uri("lore", "repository", Some("@revision"), "folder/a b.usda").unwrap();
        assert_eq!(value, "/view/lore/repository/@revision/folder/a%20b.usda");
    }

    #[test]
    fn requested_heading_uses_the_verified_wxyz_quaternion_and_rejects_invalid_values() {
        assert_eq!(start_heading([1., 0., 0., 0.]), Some(0.));
        let half = std::f64::consts::FRAC_1_SQRT_2;
        assert!((start_heading([half, 0., 0., half]).unwrap() - 90.).abs() < 1e-9);
        assert!(start_heading([0.; 4]).is_none());
        assert!(start_heading([f64::NAN, 0., 0., 0.]).is_none());
    }

    fn mission_input(relative: &str) -> InputFile {
        let path = format!("missions/locomotion/{relative}");
        serde_json::from_value(
            json!({"logicalPath":path,"source":{"repository":"ab".repeat(16),
            "revision":"cd".repeat(32),"path":"/"},"sourcePath":path,
            "address":"recorded-address","sha256":"ef".repeat(32),"size":16}),
        )
        .unwrap()
    }
    fn governing_test_binding(files: &[InputFile], package: &str) -> crate::api::Digest {
        governing_binding(&governing_inputs(files, package).unwrap(), package).unwrap()
    }

    fn governing_fixture(files: &[InputFile]) -> GoverningMission {
        GoverningMission {
            manifest: reference(&files[0]).unwrap(),
            files: files
                .iter()
                .map(|input| reference(input).unwrap())
                .collect(),
        }
    }

    #[tokio::test]
    async fn governing_request_shares_each_exact_file_once_and_reauthorizes_next_request() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let files = vec![
            mission_input("package.rhai"),
            mission_input("scripts/locomotion.rhai"),
        ];
        let key = governing_test_binding(&files, "missions/locomotion");
        let reads = AtomicUsize::new(0);
        let initialize = || async {
            for _ in &files {
                reads.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
            }
            Ok(governing_fixture(&files))
        };
        let request = tokio::sync::OnceCell::new();
        let (red, blue) = tokio::join!(
            shared_governing(
                Instant::now() + Duration::from_secs(8),
                "test",
                &request,
                &key,
                initialize
            ),
            shared_governing(
                Instant::now() + Duration::from_secs(8),
                "test",
                &request,
                &key,
                initialize
            )
        );
        assert_eq!(reads.load(Ordering::SeqCst), files.len());
        assert_eq!(
            serde_json::to_value(red.unwrap()).unwrap(),
            serde_json::to_value(blue.unwrap()).unwrap()
        );
        let next_request = tokio::sync::OnceCell::new();
        shared_governing(
            Instant::now() + Duration::from_secs(8),
            "test",
            &next_request,
            &key,
            initialize,
        )
        .await
        .unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), files.len() * 2);
    }

    #[tokio::test]
    async fn governing_request_keeps_distinct_closures_and_denied_results_separate() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let files = vec![
            mission_input("package.rhai"),
            mission_input("scripts/locomotion.rhai"),
        ];
        let first = governing_test_binding(&files, "missions/locomotion");
        let mut other = files.clone();
        other[1].sha256 = crate::admission::digest(b"different pinned strategy");
        let second = governing_test_binding(&other, "missions/locomotion");
        let calls = AtomicUsize::new(0);
        let denied = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            anyhow::bail!("private provider URL, source identity and response body must not escape")
        };
        let request = tokio::sync::OnceCell::new();
        let (red, blue, other) = tokio::join!(
            shared_governing(
                Instant::now() + Duration::from_secs(8),
                "test",
                &request,
                &first,
                denied
            ),
            shared_governing(
                Instant::now() + Duration::from_secs(8),
                "test",
                &request,
                &first,
                denied
            ),
            shared_governing(
                Instant::now() + Duration::from_secs(8),
                "test",
                &request,
                &second,
                || async { Ok(governing_fixture(&other)) }
            ),
        );
        assert_eq!(red.unwrap_err(), GoverningUnavailable::Unreadable);
        assert_eq!(blue.unwrap_err(), GoverningUnavailable::Unreadable);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(other.unwrap().files.len(), 2);
        assert_eq!(
            GoverningUnavailable::Unreadable.notice(),
            "The governing mission source could not be read and verified for this request."
        );
        // A denied result belongs only to this request; a later caller must read again.
        let next = tokio::sync::OnceCell::new();
        shared_governing(
            Instant::now() + Duration::from_secs(8),
            "test",
            &next,
            &first,
            || async { Ok(governing_fixture(&files)) },
        )
        .await
        .unwrap();
    }

    #[test]
    fn governing_request_binding_covers_full_selected_native_identity_not_inventory_order() {
        let files = vec![
            mission_input("package.rhai"),
            mission_input("scripts/locomotion.rhai"),
        ];
        let key = governing_test_binding(&files, "missions/locomotion");
        let mut reversed = files.clone();
        reversed.reverse();
        reversed.push(input("unrelated", "urdf/unused.urdf", "ab"));
        assert_eq!(
            governing_test_binding(&reversed, "missions/locomotion"),
            key
        );
        for field in [
            "repository",
            "revision",
            "root",
            "address",
            "digest",
            "size",
            "native_path",
        ] {
            let mut changed = files.clone();
            match field {
                "repository" => {
                    for file in &mut changed {
                        file.source.repository =
                            crate::api::RepositoryId::try_from("11".repeat(16)).unwrap();
                    }
                }
                "revision" => {
                    for file in &mut changed {
                        file.source.revision =
                            crate::api::Revision::try_from("11".repeat(32)).unwrap();
                    }
                }
                "root" => {
                    for file in &mut changed {
                        file.source.path = "mounted-package".into();
                    }
                }
                "address" => changed[1].address = "another-native-address".into(),
                "digest" => changed[1].sha256 = crate::admission::digest(b"changed bytes"),
                "size" => changed[1].size += 1,
                "native_path" => {
                    for file in &mut changed {
                        file.source_path = format!("nested/{}", file.source_path);
                    }
                }
                _ => unreachable!(),
            }
            assert_ne!(
                governing_test_binding(&changed, "missions/locomotion"),
                key,
                "{field}"
            );
        }
        let mut incomplete = files;
        incomplete.pop();
        assert_ne!(
            governing_test_binding(&incomplete, "missions/locomotion"),
            key
        );
    }

    #[test]
    fn governing_request_blue_keeps_optional_failure_and_verified_robot_visible() {
        let asset = reference(&mission_input("package.rhai")).unwrap();
        let selection: VerifiedRunSelection = serde_json::from_value(json!({
            "scenario":asset, "robot":asset, "missionName":"Synthetic mission"
        }))
        .unwrap();
        let mut participants = BTreeMap::new();
        let mut unavailable = Some("Existing red notice.".to_owned());
        retain_participant(
            "blue",
            Ok((
                selection,
                vec![GoverningUnavailable::Unreadable.notice().into()],
            )),
            &mut participants,
            &mut unavailable,
        );
        assert!(participants.contains_key("blue"));
        assert!(participants["blue"].governing_mission.is_none());
        assert_eq!(
            unavailable.as_deref(),
            Some(
                "Existing red notice. Blue’s governing mission source could not be read and verified for this request."
            )
        );
        let mut shared_failure = Some(GoverningUnavailable::Unreadable.notice().to_owned());
        retain_participant(
            "blue",
            Ok((
                participants["blue"].clone(),
                vec![GoverningUnavailable::Unreadable.notice().into()],
            )),
            &mut BTreeMap::new(),
            &mut shared_failure,
        );
        assert_eq!(
            shared_failure.as_deref(),
            Some(GoverningUnavailable::Unreadable.notice())
        );
        let mut unavailable = None;
        retain_participant(
            "blue",
            Err(anyhow::anyhow!("private provider failure").context(SelectionPhase("robot"))),
            &mut BTreeMap::new(),
            &mut unavailable,
        );
        let notice = unavailable.unwrap();
        assert!(notice.starts_with("Blue’s robot source"));
        assert!(!notice.contains("private provider failure"));
    }

    #[test]
    fn governing_source_is_the_selected_native_subtree_and_excludes_other_missions() {
        let mut files = vec![
            mission_input("package.rhai"),
            mission_input("scripts/locomotion.rhai"),
        ];
        let mut unrelated = mission_input("scripts/unrelated.rhai");
        unrelated.logical_path = "missions/tag/scripts/tag.rhai".into();
        files.push(unrelated);
        let selected = governing_inputs(&files, "missions/locomotion").unwrap();
        assert_eq!(selected.len(), 2);
        assert!(
            selected
                .iter()
                .all(|file| file.logical_path.starts_with("missions/locomotion/"))
        );
        files[1].source.revision = crate::api::Revision::try_from("11".repeat(32)).unwrap();
        assert!(governing_inputs(&files, "missions/locomotion").is_err());
    }
    #[test]
    fn governing_source_refuses_unrecognized_or_cross_subtree_paths() {
        let mut files = vec![
            mission_input("package.rhai"),
            mission_input("scripts/locomotion.rhai"),
        ];
        files[1].source_path = "missions/tag/scripts/tag.rhai".into();
        assert!(governing_inputs(&files, "missions/locomotion").is_err());
        files[1] = mission_input("catalog.json");
        assert!(governing_inputs(&files, "missions/locomotion").is_err());
    }
    fn verified_core_fixture() -> VerifiedRunSelection {
        let asset = reference(&mission_input("package.rhai")).unwrap();
        serde_json::from_value(
            json!({"scenario":asset,"robot":asset,"missionName":"Verified selected core"}),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn verified_core_survives_delayed_scene_and_governing_at_the_same_request_cutoff() {
        let core = verified_core_fixture();
        let expected = serde_json::to_value(&core).unwrap();
        let deadline = Instant::now() + Duration::from_millis(20);
        let (selection, issues) = tokio::time::timeout(
            Duration::from_secs(1),
            finish_selection(
                core,
                Vec::new(),
                bounded_source(deadline, "red", "scene", std::future::pending()),
                async { RobotPreview::default() },
                bounded_source(deadline, "red", "project-name", std::future::pending()),
                bounded_governing(deadline, "red", std::future::pending()),
            ),
        )
        .await
        .unwrap();
        assert_eq!(serde_json::to_value(selection).unwrap(), expected);
        assert!(issues.iter().any(|issue| issue.contains("scene context")));
        assert!(
            issues
                .iter()
                .any(|issue| issue.contains("governing mission source did not finish"))
        );
        assert!(issues.iter().all(|issue| !issue.contains("private")));
    }

    #[tokio::test]
    async fn shared_delayed_governing_finishes_once_without_cancelling_a_verified_role() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let request = tokio::sync::OnceCell::new();
        let key = crate::admission::digest(b"one immutable package");
        let calls = AtomicUsize::new(0);
        let initialize = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::pending::<Result<GoverningMission>>().await
        };
        let deadline = Instant::now() + Duration::from_millis(20);
        let (red, blue) = tokio::join!(
            shared_governing(deadline, "red", &request, &key, initialize),
            shared_governing(deadline, "blue", &request, &key, initialize)
        );
        assert_eq!(red.unwrap_err(), GoverningUnavailable::TimedOut);
        assert_eq!(blue.unwrap_err(), GoverningUnavailable::TimedOut);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn source_diagnostics_keep_typed_code_and_never_provider_text() {
        let error = anyhow::Error::new(veoveo_hub_sdk::client::CallError::Rejected {
            code: -32603,
            message: "private provider URL/grant and body".into(),
        });
        assert_eq!(
            source_failure(&error),
            ("native_rejected", Some(-32603), None)
        );
        assert_eq!(
            source_failure(&SourceDeadline.into()),
            ("deadline", None, None)
        );
        assert_eq!(
            source_failure(&anyhow::anyhow!("private details")),
            ("unavailable", None, None)
        );
    }
}
