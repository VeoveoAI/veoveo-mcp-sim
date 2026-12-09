//! Exact caller-bound source materialization, using the Hub's native Lore read API.
use crate::{
    api::{Digest, RepositoryId, Revision, RunRequest},
    contract::*,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    future::Future,
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncReadExt as _;
use veoveo_hub_sdk::client::HubClient;
use veoveo_mcp_artifact::client::ArtifactClient;

const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_INPUT_BYTES: usize = 512 * 1024 * 1024;
const MAX_CHECKPOINT_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("one or more simulation inputs are unavailable or not readable by the caller")]
pub(crate) struct SourceUnavailable;

#[derive(Debug, thiserror::Error)]
#[error("a selected simulation reference is outside the admitted source inputs")]
pub(crate) struct UnadmittedInput;

#[derive(Debug, thiserror::Error)]
#[error(
    "the installed worker does not support the authored wheel velocity penalty training setting"
)]
pub(crate) struct UnsupportedTrainingSetting;

pub(crate) fn check_read_status(status: reqwest::StatusCode) -> Result<()> {
    if matches!(
        status,
        reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::NOT_FOUND
    ) {
        return Err(SourceUnavailable.into());
    }
    ensure!(
        status.is_success(),
        "caller-bound Lore read failed with HTTP {status}"
    );
    Ok(())
}

/// Retry only the observed idempotent 503 failure, under the caller's deadline.
async fn retry_unavailable<T, F, Fut>(
    mut read: F,
    phase: ReadPhase,
) -> Result<(reqwest::StatusCode, T)>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(reqwest::StatusCode, T)>>,
{
    let first = read().await?;
    if first.0 != reqwest::StatusCode::SERVICE_UNAVAILABLE {
        return Ok(first);
    }
    drop(first);
    tracing::info!(
        phase = phase.as_str(),
        http_status = 503,
        attempt = 2,
        "retrying caller-bound Lore read"
    );
    read().await
}

#[derive(Clone, Copy)]
enum ReadPhase {
    Tree,
    Links,
    File,
    Repositories,
}

#[derive(Clone, Copy)]
enum ReadFailureStage {
    Credential,
    Transport,
    Status,
    Response,
}
impl ReadFailureStage {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Credential => "credential_acquisition",
            Self::Transport => "http_transport",
            Self::Status => "http_status",
            Self::Response => "response_validation",
        }
    }
}

impl ReadPhase {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Links => "links",
            Self::File => "file",
            Self::Repositories => "repositories",
        }
    }
}

fn selector_pin(selector: &str) -> Result<Option<Revision>> {
    ensure!(!selector.is_empty(), "empty project revision selector");
    // A branch is passed as one normally percent-encoded URL segment; Lore owns
    // branch-name validation. An explicit pin never falls back to a branch name.
    selector
        .strip_prefix('@')
        .map(|signature| signature.to_owned().try_into().map_err(anyhow::Error::msg))
        .transpose()
}

fn check_pin(expected: Option<&Revision>, actual: &Revision) -> Result<()> {
    ensure!(
        expected.is_none_or(|expected| expected == actual),
        "Lore tree disagrees with the explicitly requested revision"
    );
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceIdentity {
    pub repository: RepositoryId,
    pub revision: Revision,
    /// Native root is `/`; a nonroot subtree is repository-relative.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputFile {
    pub logical_path: String,
    pub source: SourceIdentity,
    pub source_path: String,
    pub address: String,
    pub sha256: Digest,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inputs {
    pub project: SourceIdentity,
    pub library: SourceIdentity,
    pub files: Vec<InputFile>,
    pub controller_size: u64,
}

/// Actual scenario-selected inputs, distinct from the complete admitted library inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedInputs {
    pub scenario: InputFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_name: Option<String>,
    pub mission: InputFile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub robot: Option<SelectedRobot>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub participants: std::collections::BTreeMap<String, SelectedRobot>,
    pub scene: Option<InputFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedRobot {
    /// Pinned, verified display name or the literal selected URDF filename.
    pub name: String,
    pub asset: InputFile,
    pub package_files: Vec<InputFile>,
    pub source_manifest: Option<InputFile>,
    /// Exact pinned manifest entry and package geometry hashes matched; not fitness evidence.
    pub manifest_matches_package: bool,
}

#[derive(Debug, Deserialize)]
struct Tree {
    entries: Vec<Entry>,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Entry {
    path: String,
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    address: Option<String>,
}
type WantedFile = (String, SourceIdentity, Entry);

struct Catalog {
    project: SourceIdentity,
    library: SourceIdentity,
    wanted: Vec<WantedFile>,
    mounts: Vec<String>,
}

fn merge_stage_inputs(wanted: &mut Vec<WantedFile>, layers: Vec<WantedFile>) -> Result<()> {
    for layer in layers {
        if let Some(existing) = wanted.iter().find(|(logical, _, _)| logical == &layer.0) {
            ensure!(existing == &layer, "composed source identity disagrees");
        } else {
            wanted.push(layer);
        }
    }
    ensure!(
        wanted.len() <= MAX_FILES,
        "composed input closure exceeds file bound"
    );
    wanted.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(())
}

fn stage_inspection_error(error: veoveo_hub_sdk::client::CallError) -> anyhow::Error {
    use veoveo_hub_sdk::client::CallError;
    let (failure_stage, rpc_code, input_unavailable) = match error {
        CallError::Refused { .. } | CallError::NoCallerBearer => {
            ("credential_acquisition", None, true)
        }
        CallError::Rejected { code, .. } => ("rpc_status", Some(code), code != -32603),
        CallError::Tool { .. } => ("provider_result", None, true),
        CallError::Transport(_) => ("http_transport", None, false),
        CallError::Timeout(_) => ("request_timeout", None, false),
        CallError::Decode(_) | CallError::Content { .. } => ("response_validation", None, false),
        _ => ("provider_contract", None, false),
    };
    tracing::warn!(
        phase = "stage-inspection",
        failure_stage,
        rpc_code,
        "native scene inspection failed"
    );
    if input_unavailable {
        SourceUnavailable.into()
    } else {
        anyhow::anyhow!("native scene inspection request could not complete")
    }
}

/// Native USD supplied these paths. StagePath distinguishes required layers
/// from inspection-only omissions without parsing or interpreting USD source.
fn stage_dependency_paths(
    report: &veoveo_mcp_usd::contract::StageReport,
    project: &SourceIdentity,
    scene: &str,
    root: &Entry,
) -> Result<Vec<String>> {
    verified_stage_dependencies(
        report,
        project,
        scene,
        root.address
            .as_deref()
            .context("stage root address missing")?,
    )
}

pub(crate) fn verified_stage_dependencies(
    report: &veoveo_mcp_usd::contract::StageReport,
    project: &SourceIdentity,
    scene: &str,
    address: &str,
) -> Result<Vec<String>> {
    use veoveo_mcp_usd::contract::{STAGE_FORMAT, StagePath};
    ensure!(
        report.format == STAGE_FORMAT
            && report.repository.as_str() == project.repository.as_str()
            && report.branch.as_str() == format!("@{}", project.revision.as_str())
            && report.path.as_str() == scene
            && address.trim_matches('"') == report.address
            && !report.truncated
            && report.layers.len() + report.missing.len() <= MAX_FILES
            && report.layers.iter().any(|layer| layer == scene),
        "native stage inspection disagrees with the selected source"
    );
    ensure!(
        report
            .missing
            .iter()
            .all(|path| StagePath::parse(path).is_err()),
        UnadmittedInput
    );
    let mut paths = report
        .layers
        .iter()
        .chain(&report.missing)
        .cloned()
        .collect::<Vec<_>>();
    for path in &paths {
        safe_relative(path)?;
    }
    paths.sort();
    ensure!(
        paths.windows(2).all(|pair| pair[0] != pair[1]),
        "duplicate native stage dependency"
    );
    Ok(paths)
}

fn layer_mount<'a>(mounts: &'a [String], path: &'a str) -> Result<(&'a str, &'a str)> {
    safe_relative(path)?;
    let mut found = mounts.iter().filter_map(|mount| {
        path.strip_prefix(mount.as_str())?
            .strip_prefix('/')
            .map(|relative| (mount.as_str(), relative))
    });
    let (mount, relative) = found.next().ok_or(UnadmittedInput)?;
    ensure!(found.next().is_none(), UnadmittedInput);
    safe_relative(mount)?;
    safe_relative(relative)?;
    Ok((mount, relative))
}

fn mounted_stage_file(
    logical: &str,
    relative: &str,
    source: &SourceIdentity,
    tree: &Tree,
) -> Result<WantedFile> {
    safe_relative(logical)?;
    safe_relative(relative)?;
    let path = if source.path == "/" {
        relative.to_owned()
    } else {
        safe_relative(&source.path)?;
        format!("{}/{relative}", source.path)
    };
    ensure!(
        !tree.entries.iter().any(|entry| entry.kind == Kind::Link
            && (entry.path == path || path.starts_with(&format!("{}/", entry.path)))),
        UnadmittedInput
    );
    let mut matching = tree
        .entries
        .iter()
        .filter(|entry| entry.kind == Kind::File && entry.path == path);
    let entry = matching.next().ok_or(UnadmittedInput)?;
    ensure!(matching.next().is_none(), "duplicate target file");
    Ok((logical.to_owned(), source.clone(), entry.clone()))
}

/// Select complete native directories by logical mount identity, without
/// conflating a directory with a similarly prefixed sibling.
fn training_closure(
    wanted: Vec<WantedFile>,
    scenario_path: &str,
    training: &TrainingScenario,
) -> Result<Vec<WantedFile>> {
    safe_relative(scenario_path)?;
    safe_relative(&training.mission_package)?;
    safe_relative(&training.robot_asset)?;
    let (package, urdf) = training
        .robot_asset
        .rsplit_once("/urdf/")
        .context("selected model must use its package/urdf/file layout")?;
    ensure!(
        !package.is_empty()
            && !urdf.contains('/')
            && Path::new(urdf)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("urdf")),
        "selected model must use its package/urdf/file layout"
    );
    let includes = |path: &str, dir: &str| {
        path.strip_prefix(dir)
            .is_some_and(|suffix| suffix.starts_with('/'))
    };
    let mut selected = wanted
        .into_iter()
        .filter(|(path, _, _)| {
            path == scenario_path
                || includes(path, &training.mission_package)
                || includes(path, package)
        })
        .collect::<Vec<_>>();
    selected.sort_by(|left, right| left.0.cmp(&right.0));
    let manifest = format!("{}/package.rhai", training.mission_package);
    for required in [
        scenario_path,
        training.robot_asset.as_str(),
        manifest.as_str(),
    ] {
        ensure!(
            selected.iter().any(|(path, _, _)| path == required),
            UnadmittedInput
        );
    }
    Ok(selected)
}
fn is_usd_model(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| {
            ["usd", "usda", "usdc"]
                .iter()
                .any(|ext| s.eq_ignore_ascii_case(ext))
        })
}

pub(crate) fn review_model_byte_limit(path: &str) -> usize {
    if is_usd_model(path) {
        MAX_FILE_BYTES
    } else {
        2 * 1024 * 1024
    }
}
fn browse_closure(
    wanted: Vec<WantedFile>,
    scenario: &str,
    mission: &str,
    packages: &[String],
    stages: &[String],
) -> Result<Vec<WantedFile>> {
    let within = |path: &str, dir: &str| {
        path.strip_prefix(dir)
            .is_some_and(|suffix| suffix.starts_with('/'))
    };
    let selected = wanted
        .into_iter()
        .filter(|(path, _, _)| {
            let stage = Path::new(path)
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|extension| {
                    ["usd", "usda", "usdc"]
                        .iter()
                        .any(|wanted| extension.eq_ignore_ascii_case(wanted))
                });
            if stages.contains(path) {
                return true;
            }
            if stage {
                return false;
            }
            path == scenario
                || within(path, mission)
                || packages.iter().any(|package| within(path, package))
        })
        .collect::<Vec<_>>();
    ensure!(
        selected
            .iter()
            .any(|(path, _, _)| path == &format!("{mission}/package.rhai")),
        UnadmittedInput
    );
    Ok(selected)
}

/// Join only the current four exact reads; no spawned tasks outlive this group.
async fn joined_input_reads<F, Fut, T>(
    wanted: [Option<WantedFile>; 4],
    read: &F,
) -> Result<[Option<T>; 4]>
where
    F: Fn(WantedFile) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let one = |wanted: Option<WantedFile>| async move {
        match wanted {
            Some(wanted) => read(wanted).await.map(Some),
            None => Ok(None),
        }
    };
    let [first, second, third, fourth] = wanted;
    let (first, second, third, fourth) =
        tokio::try_join!(one(first), one(second), one(third), one(fourth))?;
    Ok([first, second, third, fourth])
}

/// Account the entire bounded group before writing any of its private inputs.
async fn stage_input_batch(
    root: &Path,
    previous_size: usize,
    bodies: [Option<(InputFile, Vec<u8>)>; 4],
) -> Result<(Vec<InputFile>, usize)> {
    let mut size = previous_size;
    ensure!(size <= MAX_INPUT_BYTES, "composed input bytes exceed bound");
    for (file, bytes) in bodies.iter().flatten() {
        ensure!(
            bytes.len() <= MAX_FILE_BYTES && file.size == bytes.len() as u64,
            "source file exceeds bound or disagrees with verified size"
        );
        size = size
            .checked_add(bytes.len())
            .context("input size overflow")?;
        ensure!(size <= MAX_INPUT_BYTES, "composed input bytes exceed bound");
    }
    let mut files = Vec::new();
    for (file, bytes) in bodies.into_iter().flatten() {
        let destination = root.join(&file.logical_path);
        tokio::fs::create_dir_all(destination.parent().context("input has no parent")?).await?;
        tokio::fs::write(&destination, &bytes).await?;
        files.push(file);
    }
    Ok((files, size))
}

/// Stage the same closure in either admission phase, retaining only four bodies.
async fn materialize_input_closure<F, Fut>(
    wanted: Vec<WantedFile>,
    cached_scenario: (InputFile, Vec<u8>),
    root: &Path,
    read: F,
) -> Result<(Vec<InputFile>, usize)>
where
    F: Fn(WantedFile) -> Fut,
    Fut: Future<Output = Result<(InputFile, Vec<u8>)>>,
{
    ensure!(
        wanted.len() <= MAX_FILES,
        "composed input closure exceeds file bound"
    );
    let scenario_path = cached_scenario.0.logical_path.clone();
    ensure!(
        wanted
            .iter()
            .filter(|entry| entry.0 == scenario_path)
            .count()
            == 1,
        "selected scenario missing or appeared twice"
    );
    let (mut files, mut size) =
        stage_input_batch(root, 0, [Some(cached_scenario), None, None, None]).await?;
    let mut wanted = wanted.into_iter().filter(|entry| entry.0 != scenario_path);
    while let Some(first) = wanted.next() {
        let bodies = joined_input_reads(
            [Some(first), wanted.next(), wanted.next(), wanted.next()],
            &read,
        )
        .await?;
        let (batch, total) = stage_input_batch(root, size, bodies).await?;
        files.extend(batch);
        size = total;
    }
    files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    Ok((files, size))
}

/// Read only this definition's existing selected closure. Joined futures are
/// cancelled with the caller, and completed bodies do not accumulate in memory.
async fn read_scenario_closure<F, Fut>(
    wanted: Vec<WantedFile>,
    initial_size: usize,
    read: F,
) -> Result<Vec<InputFile>>
where
    F: Fn(WantedFile) -> Fut,
    Fut: Future<Output = Result<(InputFile, usize)>>,
{
    ensure!(
        wanted.len() <= MAX_FILES && initial_size <= MAX_INPUT_BYTES,
        "source projection exceeds existing input bounds"
    );
    let mut wanted = wanted.into_iter();
    let mut size = initial_size;
    let mut files = Vec::new();
    while let Some(first) = wanted.next() {
        let results = joined_input_reads(
            [Some(first), wanted.next(), wanted.next(), wanted.next()],
            &read,
        )
        .await?;
        for (file, bytes) in results.into_iter().flatten() {
            ensure!(
                bytes <= MAX_FILE_BYTES && file.size == bytes as u64,
                "source projection file exceeds existing byte bound"
            );
            size = size.checked_add(bytes).context("source size overflow")?;
            ensure!(
                size <= MAX_INPUT_BYTES,
                "source projection exceeds byte bound"
            );
            files.push(file);
        }
    }
    files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
    Ok(files)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Directory,
    Link,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    repository: RepositoryId,
    revision: Revision,
    path: String,
    target: SourceIdentity,
}

#[derive(Debug, Serialize)]
#[serde(tag = "control")]
enum Scenario {
    #[serde(rename = "native_policy_episode")]
    NativePolicyEpisode(EpisodeScenario),
    #[serde(rename = "waypoint_navigation")]
    WaypointNavigation(WorldScenario),
    #[serde(rename = "body_velocity")]
    BodyVelocity(WorldScenario),
    #[serde(rename = "train_velocity")]
    TrainVelocity(TrainingScenario),
    #[serde(rename = "virtual_tag")]
    VirtualTag(PairScenario),
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldScenario {
    scene: String,
    mission_package: String,
    robot_asset: String,
    native_task: String,
    controller_contract: String,
    robot_prim: String,
    spawn_position_m: [f64; 3],
    spawn_orientation_wxyz: [f64; 4],
    #[serde(default)]
    waypoints: std::collections::BTreeMap<Waypoint, WaypointSpec>,
    physics_dt_ns: u64,
    policy_decimation: u32,
    seed: u64,
    max_physics_steps_per_request: u64,
    acceptance: Acceptance,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairScenario {
    #[serde(default)]
    display_name: Option<String>,
    scene: String,
    mission_package: String,
    participants: Vec<SourceParticipant>,
    physics_dt_ns: u64,
    policy_decimation: u32,
    seed: u64,
    trial_seeds: [u64; 4],
    spawn_yaw_jitter_degrees: f64,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceParticipant {
    team: String,
    robot_asset: String,
    native_task: String,
    controller_contract: String,
    robot_prim: String,
    spawn_prim: String,
}
#[derive(Debug, Clone)]
pub struct PairPhysical {
    pub world: PairWorldSpec,
    pub controllers: PairParticipants<crate::api::Digest>,
    pub sizes: PairParticipants<u64>,
    pub evidence: PairParticipants<crate::prerequisite::MotionEvidence>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EpisodeScenario {
    #[serde(default)]
    display_name: Option<String>,
    scene: String,
    mission_package: String,
    robot_asset: String,
    native_task: String,
    presets: Vec<String>,
    controller_contract: String,
    native_bindings: Vec<EpisodeBinding>,
    policies: Vec<SourceEpisodePolicy>,
    command_settings: Vec<EpisodeSetting>,
    goal: EpisodeGoal,
    robot: String,
    physics_dt_ns: u64,
    policy_decimation: u32,
    seed: u64,
    max_physics_steps_per_request: u64,
    collision_buffers: EpisodeBuffers,
    camera: EpisodeCamera,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceEpisodePolicy {
    pub field: String,
    pub artifact: veoveo_mcp_artifact::contract::ArtifactId,
    pub sha256: Digest,
    pub format: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrainingScenario {
    mission_package: String,
    robot_asset: String,
    native_task: String,
    seed: u64,
    training: TrainingBudget,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrainingBudget {
    num_envs: u32,
    max_iterations: u64,
    #[serde(default)]
    rel_standing_envs: Option<f64>,
    #[serde(default)]
    wheel_vel_penalty_weight: Option<f64>,
}
#[derive(Debug, Clone)]
pub enum PhysicalSpec {
    Episode(Box<EpisodeSpec>),
    World(Box<WorldSpec>),
    Training(TrainingSpec),
    Pair(Box<PairPhysical>),
}
impl PhysicalSpec {
    pub fn checkpoint(&self) -> Option<&Path> {
        match self {
            Self::World(w) => Some(&w.controller_checkpoint_path),
            Self::Episode(e) => Some(&e.controller_checkpoint_path),
            Self::Training(_) | Self::Pair(_) => None,
        }
    }
}
/// Native addresses are frozen plans, never substitutes for unread file SHA256s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlannedFile {
    pub logical_path: String,
    pub source: SourceIdentity,
    pub source_path: String,
    pub address: String,
    pub size: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EpisodePlan {
    pub project: SourceIdentity,
    pub library: SourceIdentity,
    pub files: Vec<PlannedFile>,
    /// Only these small Rhai bodies have already passed SHA256 verification.
    pub verified_sources: Vec<InputFile>,
    pub controller: veoveo_mcp_artifact::contract::ArtifactId,
    pub controller_sha256: Digest,
    pub controller_size: u64,
    pub dependent_policies: Vec<SourceEpisodePolicy>,
}
pub enum AdmissionSource {
    Materialized(Box<Materialized>),
    Planned(Box<EpisodePlan>),
}
fn planned_files(wanted: &[WantedFile]) -> Result<Vec<PlannedFile>> {
    let mut total = 0u64;
    let files = wanted
        .iter()
        .map(|(logical, source, entry)| {
            let size = entry.size.context("native file size missing")?;
            total = total
                .checked_add(size)
                .context("native input plan size overflow")?;
            ensure!(
                size <= MAX_FILE_BYTES as u64 && total <= MAX_INPUT_BYTES as u64,
                "native input plan exceeds byte bounds"
            );
            Ok(PlannedFile {
                logical_path: logical.clone(),
                source: source.clone(),
                source_path: entry.path.clone(),
                address: entry
                    .address
                    .as_deref()
                    .context("native file content address missing")?
                    .trim_matches('"')
                    .to_owned(),
                size,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        files.len() <= MAX_FILES,
        "native input plan exceeds file bounds"
    );
    Ok(files)
}
fn verify_episode_plan(
    plan: &EpisodePlan,
    project: &SourceIdentity,
    library: &SourceIdentity,
    wanted: &[WantedFile],
    scenario: &InputFile,
) -> Result<()> {
    ensure!(
        &plan.project == project
            && &plan.library == library
            && plan.files == planned_files(wanted)?,
        "native source catalog differs from admitted plan"
    );
    ensure!(
        plan.verified_sources.iter().any(|file| file == scenario),
        "scenario bytes differ from admitted plan"
    );
    Ok(())
}

pub struct Materialized {
    pub inputs: Inputs,
    pub selection: SelectedInputs,
    pub physical: PhysicalSpec,
    pub input_root: PathBuf,
    pub mission_package: PathBuf,
    pub max_physics_steps_per_request: u64,
}
fn read_controller_value(root: &Path, files: &[InputFile], path: &str) -> Result<rhai::Dynamic> {
    safe_relative(path)?;
    ensure!(
        path.ends_with(".rhai"),
        "controller contract must be pinned Rhai source"
    );
    let selected = selected_file(root, files, path)?;
    let file = files
        .iter()
        .find(|file| file.logical_path == path)
        .ok_or(UnadmittedInput)?;
    ensure!(
        file.size <= crate::definition::MAX_BYTES as u64,
        "controller contract exceeds source bound"
    );
    use std::io::Read as _;
    ensure!(
        std::fs::symlink_metadata(&selected)?.is_file()
            && selected.canonicalize()?.starts_with(root.canonicalize()?),
        "controller contract is outside its private input root"
    );
    let mut bytes = Vec::new();
    std::fs::File::open(selected)?
        .take(crate::definition::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == file.size && digest(&bytes) == file.sha256,
        "controller contract bytes differ from admitted source"
    );
    Ok(crate::definition::evaluate(&bytes)?)
}
fn read_controller_contract(
    root: &Path,
    files: &[InputFile],
    path: &str,
    checkpoint: &Digest,
    native_task: &str,
) -> Result<ControllerContract> {
    let value = read_controller_value(root, files, path)?;
    let contract: ControllerContract = axionomy_authoring::program::decode(&value)?;
    ensure!(
        contract.native_task == native_task,
        "controller contract names a different native task"
    );
    ensure!(
        contract.checkpoint_sha256 == checkpoint.as_str(),
        "controller contract differs from selected checkpoint"
    );
    ensure!(
        (1..=4096).contains(&contract.observation_count) && contract.interface.is_object(),
        "controller interface must contain bounded native policy semantics"
    );
    Ok(contract)
}

fn read_episode_contract(
    root: &Path,
    files: &[InputFile],
    path: &str,
    sha: &Digest,
    task: &str,
) -> Result<EpisodeControllerContract> {
    let value = read_controller_value(root, files, path)?;
    let contract: EpisodeControllerContract = axionomy_authoring::program::decode(&value)?;
    ensure!(
        contract.native_task == task
            && contract.checkpoint_sha256 == sha.as_str()
            && contract.interface.is_object(),
        "native episode controller contract differs from selected input"
    );
    Ok(contract)
}

fn parse_scenario(bytes: &[u8]) -> Result<Scenario> {
    parse_scenario_value(crate::definition::evaluate(bytes)?)
}

fn parse_scenario_value(value: rhai::Dynamic) -> Result<Scenario> {
    let mut map = value
        .try_cast::<rhai::Map>()
        .context("scenario must return a Rhai map")?;
    let mode = map
        .remove("control")
        .unwrap_or_else(|| "waypoint_navigation".into());
    let mode = mode
        .try_cast::<rhai::ImmutableString>()
        .context("scenario control must be text")?;
    let body = rhai::Dynamic::from_map(map);
    use axionomy_authoring::program::decode;
    let scenario: Result<Scenario> = match mode.as_str() {
        "waypoint_navigation" => Ok(Scenario::WaypointNavigation(decode(&body)?)),
        "body_velocity" => Ok(Scenario::BodyVelocity(decode(&body)?)),
        "train_velocity" => Ok(Scenario::TrainVelocity(decode(&body)?)),
        "virtual_tag" => Ok(Scenario::VirtualTag(decode(&body)?)),
        "native_policy_episode" => Ok(Scenario::NativePolicyEpisode(decode(&body)?)),
        _ => anyhow::bail!("unsupported ordinary simulation control capability"),
    };
    let scenario: Scenario = scenario?;
    let tasks: Vec<(&str, Option<&str>)> = match &scenario {
        Scenario::NativePolicyEpisode(s) => {
            validate_episode_scenario(s)?;
            vec![(&s.native_task, Some(&s.controller_contract))]
        }
        Scenario::WaypointNavigation(s) | Scenario::BodyVelocity(s) => {
            vec![(&s.native_task, Some(&s.controller_contract))]
        }
        Scenario::TrainVelocity(s) => vec![(&s.native_task, None)],
        Scenario::VirtualTag(s) => s
            .participants
            .iter()
            .map(|p| (p.native_task.as_str(), Some(p.controller_contract.as_str())))
            .collect(),
    };
    for (task, contract) in tasks {
        ensure!(
            !task.is_empty()
                && task.len() <= 169
                && task
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
            "an installed Robot Lab Gym task identifier is required"
        );
        if let Some(path) = contract {
            safe_relative(path)?;
            ensure!(
                path.ends_with(".rhai"),
                "controller contract must be pinned Rhai source"
            );
        }
    }
    Ok(scenario)
}

fn native_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
fn native_field(field: &str, kind: &str) -> bool {
    let parts: Vec<_> = field.split('.').collect();
    parts.iter().all(|p| native_name(p))
        && match kind {
            "usd" => parts.len() == 4 && parts[0] == "scene" && parts[2..] == ["spawn", "usd_path"],
            "ground_plane" => parts == ["scene", "terrain"],
            "policy" => parts.len() == 3 && parts[0] == "actions" && parts[2] == "policy_path",
            _ => false,
        }
}
fn validate_episode_scenario(s: &EpisodeScenario) -> Result<()> {
    safe_relative(&s.scene)?;
    safe_relative(&s.robot_asset)?;
    safe_relative(&s.mission_package)?;
    ensure!(
        s.robot_asset.ends_with(".usd")
            || s.robot_asset.ends_with(".usda")
            || s.robot_asset.ends_with(".usdc"),
        "native policy episode requires an admitted USD model"
    );
    ensure!(
        native_name(&s.robot)
            && native_name(&s.goal.command)
            && native_name(&s.goal.reached)
            && native_name(&s.goal.position),
        "invalid public native scene/goal identifiers"
    );
    ensure!(
        s.presets.len() <= 8 && s.presets.iter().all(|p| native_name(p)),
        "invalid installed native presets"
    );
    ensure!(
        (100000..=20000000).contains(&s.physics_dt_ns)
            && (1..=20).contains(&s.policy_decimation)
            && s.seed <= i32::MAX as u64
            && (1..=12000).contains(&s.max_physics_steps_per_request)
            && s.max_physics_steps_per_request
                .is_multiple_of(u64::from(s.policy_decimation)),
        "native episode clock/budget outside bounds"
    );
    let frame_ns = s
        .physics_dt_ns
        .checked_mul(2 * u64::from(s.policy_decimation))
        .context("episode frame clock overflow")?;
    ensure!(
        1_000_000_000u64.is_multiple_of(frame_ns) && (1..=60).contains(&(1_000_000_000 / frame_ns)),
        "native decision cadence cannot supply bounded integral recording FPS"
    );
    ensure!(
        (1..=32).contains(&s.native_bindings.len())
            && s.policies.len() <= 8
            && s.command_settings.len() <= 16,
        "native episode binding count outside bounds"
    );
    let mut fields = std::collections::BTreeSet::new();
    let mut grounds = 0;
    let mut models = 0;
    for binding in &s.native_bindings {
        ensure!(
            native_field(&binding.field, &binding.kind) && fields.insert(binding.field.clone()),
            "unsupported or duplicate native field binding"
        );
        let path = binding
            .path
            .to_str()
            .context("native binding path is not UTF8")?;
        safe_relative(path)?;
        if binding.kind == "ground_plane" {
            ensure!(
                path == s.scene,
                "native scene must bind the consumed ground-plane source"
            );
            grounds += 1;
        }
        if binding.field == format!("scene.{}.spawn.usd_path", s.robot) {
            ensure!(
                path == s.robot_asset,
                "native model binding differs from selected model"
            );
            models += 1;
        }
    }
    ensure!(
        grounds == 1 && models == 1,
        "native episode requires exactly one consumed model and scene binding"
    );
    for p in &s.policies {
        ensure!(
            native_field(&p.field, "policy")
                && p.format == "torchscript"
                && fields.insert(p.field.clone()),
            "unsupported or duplicate dependent native policy"
        );
    }
    let mut settings = std::collections::BTreeSet::new();
    for setting in &s.command_settings {
        ensure!(
            native_name(&setting.term)
                && native_name(&setting.parameter)
                && setting.value.is_finite()
                && setting.value.abs() <= 10000.
                && settings.insert((&setting.term, &setting.parameter)),
            "invalid native command data setting"
        );
    }
    ensure!(
        (1..=5000000).contains(&s.collision_buffers.max_triangle_pairs)
            && (1..=250000).contains(&s.collision_buffers.rigid_contact_max),
        "native collision allocation outside bounds"
    );
    ensure!(
        s.camera
            .eye_offset_m
            .iter()
            .chain(&s.camera.target_offset_m)
            .all(|v| v.is_finite() && v.abs() <= 10.),
        "native camera offset outside bounds"
    );
    Ok(())
}

fn admit_training_features(
    scenario: &Scenario,
    worker: &crate::facts::WorkerIdentity,
) -> Result<()> {
    if matches!(scenario, Scenario::NativePolicyEpisode(_)) {
        ensure!(
            worker
                .worker_files_sha256
                .contains_key("veoveo_runtime_sim/native_episode.py"),
            "the installed worker does not support native policy episodes"
        );
    }
    if let Scenario::TrainVelocity(training) = scenario
        && training.training.wheel_vel_penalty_weight.is_some()
        && !worker.wheel_penalty_training()
    {
        return Err(UnsupportedTrainingSetting.into());
    }
    Ok(())
}

pub(crate) fn review_scenario(bytes: &[u8]) -> Result<(crate::assets::Scenario, bool)> {
    let value = crate::definition::evaluate(bytes)?;
    let context = crate::assets::definition_context(&value)?;
    let compatible = parse_scenario_value(value).is_ok();
    Ok((context, compatible))
}

#[cfg(test)]
mod episode_plan_tests {
    use super::*;
    fn fixture() -> (EpisodePlan, Vec<WantedFile>, InputFile) {
        let project = SourceIdentity {
            repository: "a".repeat(32).try_into().unwrap(),
            revision: "b".repeat(64).try_into().unwrap(),
            path: "/".into(),
        };
        let library = SourceIdentity {
            repository: "c".repeat(32).try_into().unwrap(),
            revision: "d".repeat(64).try_into().unwrap(),
            path: "/".into(),
        };
        let wanted = vec![
            (
                "scenarios/course.rhai".into(),
                project.clone(),
                Entry {
                    path: "scenarios/course.rhai".into(),
                    kind: Kind::File,
                    size: Some(3),
                    address: Some("\"native-address\"".into()),
                },
            ),
            (
                "library/model.usd".into(),
                library.clone(),
                Entry {
                    path: "model.usd".into(),
                    kind: Kind::File,
                    size: Some(123),
                    address: Some("native-model-address".into()),
                },
            ),
        ];
        let scenario = InputFile {
            logical_path: "scenarios/course.rhai".into(),
            source: project.clone(),
            source_path: "scenarios/course.rhai".into(),
            address: "native-address".into(),
            sha256: digest(b"#{}"),
            size: 3,
        };
        let plan = EpisodePlan {
            project,
            library,
            files: planned_files(&wanted).unwrap(),
            verified_sources: vec![scenario.clone()],
            controller: veoveo_mcp_artifact::contract::ArtifactId::new(),
            controller_sha256: digest(b"unread policy fixture"),
            controller_size: 44,
            dependent_policies: Vec::new(),
        };
        (plan, wanted, scenario)
    }
    #[test]
    fn unread_native_addresses_are_not_claimed_as_sha_verified_bytes() {
        let (plan, mut wanted, scenario) = fixture();
        let json = serde_json::to_value(&plan).unwrap();
        assert!(json["files"][1].get("sha256").is_none());
        assert_eq!(json["verifiedSources"].as_array().unwrap().len(), 1);
        wanted[0].2.address = Some("native-address".into());
        verify_episode_plan(&plan, &plan.project, &plan.library, &wanted, &scenario).unwrap();
        assert_eq!(plan.files[0].address, "native-address");
    }
    #[test]
    fn task_cannot_change_immutable_catalog_pins_or_verified_source() {
        let (plan, wanted, scenario) = fixture();
        for change in 0..5 {
            let mut changed = wanted.clone();
            let mut library = plan.library.clone();
            let mut source = scenario.clone();
            match change {
                0 => changed[1].2.address = Some("different".into()),
                1 => changed[1].2.size = Some(124),
                2 => changed[1].1.revision = "e".repeat(64).try_into().unwrap(),
                3 => library.revision = "f".repeat(64).try_into().unwrap(),
                _ => source.sha256 = digest(b"changed Rhai"),
            }
            assert!(
                verify_episode_plan(&plan, &plan.project, &library, &changed, &source).is_err()
            );
        }
    }
    #[test]
    fn catalog_byte_bounds_apply_before_a_task_is_created() {
        let (_, mut wanted, _) = fixture();
        wanted[1].2.size = Some(MAX_FILE_BYTES as u64 + 1);
        assert!(planned_files(&wanted).is_err());
        wanted[1].2.size = None;
        assert!(planned_files(&wanted).is_err());
        wanted[1].2.size = Some(123);
        wanted[1].2.address = None;
        assert!(planned_files(&wanted).is_err());
    }
}

#[cfg(test)]
mod episode_source_tests {
    use super::*;
    fn definition() -> serde_json::Value {
        serde_json::json!({"control":"native_policy_episode","scene":"library/plane.usda","mission_package":"missions/course","robot_asset":"library/model.usdc","native_task":"Fixture-Installed-v0","presets":["backlash"],"controller_contract":"controllers/policy.rhai","native_bindings":[{"kind":"ground_plane","field":"scene.terrain","path":"library/plane.usda"},{"kind":"usd","field":"scene.robot.spawn.usd_path","path":"library/model.usdc"}],"policies":[],"command_settings":[],"goal":{"command":"goal","reached":"reached","position":"position_w"},"robot":"robot","physics_dt_ns":5000000,"policy_decimation":4,"seed":17,"max_physics_steps_per_request":4000,"collision_buffers":{"max_triangle_pairs":1250000,"rigid_contact_max":62500},"camera":{"eye_offset_m":[-0.55,-0.65,1.65],"target_offset_m":[0.15,0.,0.1]}})
    }
    fn program(value: &serde_json::Value) -> Vec<u8> {
        fn literal(value: &serde_json::Value) -> String {
            match value {
                serde_json::Value::Object(m) => format!(
                    "#{{{}}}",
                    m.iter()
                        .map(|(k, v)| format!(
                            "{}:{}",
                            serde_json::to_string(k).unwrap(),
                            literal(v)
                        ))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                serde_json::Value::Array(a) => {
                    format!("[{}]", a.iter().map(literal).collect::<Vec<_>>().join(","))
                }
                _ => value.to_string(),
            }
        }
        format!(
            "let cadence=2*2; let result={}; result.policy_decimation=cadence; result",
            literal(value)
        )
        .into_bytes()
    }
    #[test]
    fn native_episode_rhai_is_readable_and_strictly_admitted() {
        let bytes = program(&definition());
        let (context, compatible) = review_scenario(&bytes).unwrap();
        assert!(compatible);
        assert_eq!(context.robot_asset.as_deref(), Some("library/model.usdc"));
        assert_eq!(context.native_bindings.len(), 2);
        assert!(matches!(
            parse_scenario(&bytes).unwrap(),
            Scenario::NativePolicyEpisode(_)
        ));
        for (field, value) in [
            (
                "native_bindings",
                serde_json::json!([{"kind":"usd","field":"scene.robot.__class__","path":"library/model.usdc"}]),
            ),
            ("max_physics_steps_per_request", serde_json::json!(4001)),
            ("robot_asset", serde_json::json!("../escape.usd")),
            ("python", serde_json::json!("untrusted")),
        ] {
            let mut bad = definition();
            bad[field] = value;
            assert!(parse_scenario(&program(&bad)).is_err(), "{field}");
        }
    }
    #[test]
    fn actual_authored_episode_project_when_supplied_uses_same_evaluation_path() {
        let Some(path) = std::env::var_os("VEOVEO_SIM_EPISODE_SCENARIO") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        assert!(review_scenario(&bytes).unwrap().1);
        assert!(matches!(
            parse_scenario(&bytes).unwrap(),
            Scenario::NativePolicyEpisode(_)
        ));
    }
}

#[cfg(test)]
pub(crate) fn scenario_projection(bytes: &[u8]) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(parse_scenario(bytes)?)?)
}

const SIM_PROJECT_KEY: &str = "veoveo.sim.project";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectMetadataMatch {
    key: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeProjectRepository {
    id: RepositoryId,
    name: String,
    default_branch: String,
    matched_metadata: ProjectMetadataMatch,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeProjectCatalog {
    repositories: Vec<NativeProjectRepository>,
    metadata_filter: ProjectMetadataMatch,
}

fn project_catalog(bytes: &[u8], metadata: &str) -> Result<Vec<crate::api::ProjectRepository>> {
    let native: NativeProjectCatalog = serde_json::from_slice(bytes)?;
    let matched = |value: &ProjectMetadataMatch| value.key == metadata && value.text == "true";
    ensure!(
        matched(&native.metadata_filter),
        "native project metadata query was not verified"
    );
    ensure!(
        native.repositories.len() <= 4096,
        "project listing exceeds repository bound"
    );
    let mut ids = std::collections::BTreeSet::new();
    let mut repositories = Vec::new();
    for entry in native.repositories {
        ensure!(
            matched(&entry.matched_metadata) && ids.insert(entry.id.as_str().to_owned()),
            "native repository did not explicitly match project metadata"
        );
        ensure!(
            !entry.name.trim().is_empty()
                && entry.name.len() <= 256
                && !entry.name.chars().any(char::is_control),
            "invalid native project name"
        );
        veoveo_mcp_repo::contract::BranchName::parse(&entry.default_branch)?;
        repositories.push(crate::api::ProjectRepository {
            repository: entry.id,
            name: entry.name,
            default_branch: entry.default_branch,
        });
    }
    Ok(repositories)
}

#[derive(Clone)]
pub struct Reader {
    base: url::Url,
    http: reqwest::Client,
    caller: HubClient,
}

impl Reader {
    pub fn new(base: url::Url, http: reqwest::Client, caller: HubClient) -> Self {
        Self { base, http, caller }
    }

    fn route(
        &self,
        repository: &RepositoryId,
        kind: &str,
        revision: &str,
        path: &str,
    ) -> Result<url::Url> {
        let mut url = self.base.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Hub origin has no path"))?
            .clear()
            .extend(["lore", "repositories", repository.as_str(), kind, revision])
            .extend(path.split('/').filter(|part| !part.is_empty()));
        Ok(url)
    }

    pub(crate) async fn project_repositories(&self) -> Result<Vec<crate::api::ProjectRepository>> {
        self.published_repositories(SIM_PROJECT_KEY).await
    }

    pub(crate) async fn published_repositories(
        &self,
        metadata: &'static str,
    ) -> Result<Vec<crate::api::ProjectRepository>> {
        let mut url = self.base.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Hub origin has no path"))?
            .clear()
            .extend(["lore", "repositories"]);
        url.query_pairs_mut()
            .append_pair("metadataKey", metadata)
            .append_pair("metadataText", "true");
        // At most 4096 records with bounded names/defaults and one short exact match.
        let (_, bytes) = self
            .get(url, ReadPhase::Repositories, 4 * 1024 * 1024)
            .await?;
        project_catalog(&bytes, metadata)
    }

    /// Native, current-caller-readable repository names. This grants no source access.
    pub(crate) async fn repository_name(&self, wanted: &RepositoryId) -> Result<String> {
        #[derive(Deserialize)]
        struct NamedRepository {
            id: RepositoryId,
            name: String,
        }
        #[derive(Deserialize)]
        struct Repositories {
            repositories: Vec<NamedRepository>,
        }
        let mut url = self.base.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Hub origin has no path"))?
            .clear()
            .extend(["lore", "repositories"]);
        let (_, bytes) = self.get(url, ReadPhase::Repositories, 1024 * 1024).await?;
        let result: Repositories = serde_json::from_slice(&bytes)?;
        ensure!(
            result.repositories.len() <= 4096,
            "repository listing exceeds bound"
        );
        let mut matches = result
            .repositories
            .into_iter()
            .filter(|entry| &entry.id == wanted);
        let entry = matches
            .next()
            .context("selected repository is not currently readable")?;
        ensure!(
            matches.next().is_none() && !entry.name.trim().is_empty() && entry.name.len() <= 256,
            "invalid native repository name"
        );
        Ok(entry.name)
    }

    async fn get(
        &self,
        url: url::Url,
        phase: ReadPhase,
        max_bytes: usize,
    ) -> Result<(reqwest::header::HeaderMap, Vec<u8>)> {
        let diagnostic = std::sync::Mutex::new((None, ReadFailureStage::Credential));
        // Includes both attempts and the bounded response body. Existing outer
        // projection/admission deadlines can cancel this future sooner.
        let result = tokio::time::timeout(Duration::from_secs(120), async {
            let (_, mut response) = retry_unavailable(
                || async {
                    *diagnostic.lock().expect("read diagnostic") =
                        (None, ReadFailureStage::Credential);
                    let bearer = self.caller.hub_bearer().await?;
                    diagnostic.lock().expect("read diagnostic").1 = ReadFailureStage::Transport;
                    let response = self
                        .http
                        .get(url.clone())
                        .bearer_auth(bearer.expose())
                        .send()
                        .await
                        .map_err(|error| error.without_url())?;
                    diagnostic.lock().expect("read diagnostic").0 =
                        Some(response.status().as_u16());
                    diagnostic.lock().expect("read diagnostic").1 = ReadFailureStage::Status;
                    Ok((response.status(), response))
                },
                phase,
            )
            .await?;
            check_read_status(response.status())?;
            diagnostic.lock().expect("read diagnostic").1 = ReadFailureStage::Response;
            let headers = response.headers().clone();
            ensure!(
                response
                    .content_length()
                    .is_none_or(|size| size <= max_bytes as u64),
                "Lore response exceeds bound"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| error.without_url())?
            {
                ensure!(
                    bytes.len().saturating_add(chunk.len()) <= max_bytes,
                    "Lore response exceeds bound"
                );
                bytes.extend_from_slice(&chunk);
            }
            anyhow::Ok((headers, bytes))
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("Lore read deadline exceeded")));
        result.map_err(|error| {
            let (status, failure_stage) = *diagnostic.lock().expect("read diagnostic");
            tracing::warn!(phase = phase.as_str(), failure_stage=failure_stage.as_str(), http_status = ?status, "caller-bound Lore read failed");
            error.context(format!("caller-bound Lore {} read failed", phase.as_str()))
        })
    }

    async fn input_bytes(&self, wanted: &WantedFile) -> Result<(InputFile, Vec<u8>)> {
        let (logical_path, source, entry) = wanted;
        ensure!(
            entry.kind == Kind::File && entry.size.is_none_or(|size| size <= MAX_FILE_BYTES as u64),
            "source file exceeds bound or is not a file"
        );
        let (headers, bytes) = self
            .get(
                self.route(
                    &source.repository,
                    "files",
                    &format!("@{}", source.revision.as_str()),
                    &entry.path,
                )?,
                ReadPhase::File,
                MAX_FILE_BYTES,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(source.revision.as_str()),
            "file read disagrees with exact source revision"
        );
        let address = headers
            .get("etag")
            .context("source byte read omitted content address")?
            .to_str()?
            .trim_matches('"')
            .to_owned();
        ensure!(
            entry
                .address
                .as_ref()
                .is_none_or(|expected| expected.trim_matches('"') == address),
            "source byte address disagrees with tree"
        );
        let file = InputFile {
            logical_path: logical_path.clone(),
            source: source.clone(),
            source_path: entry.path.clone(),
            address,
            sha256: digest(&bytes),
            size: bytes.len() as u64,
        };
        Ok((file, bytes))
    }

    async fn tree(&self, repository: &RepositoryId, revision: &str) -> Result<(Revision, Tree)> {
        let exact = selector_pin(revision)?;
        let (headers, bytes) = self
            .get(
                self.route(repository, "tree", revision, "")?,
                ReadPhase::Tree,
                MAX_FILE_BYTES,
            )
            .await?;
        let pinned: Revision = headers
            .get("lore-revision")
            .context("tree response omitted exact revision")?
            .to_str()?
            .to_owned()
            .try_into()
            .map_err(anyhow::Error::msg)?;
        check_pin(exact.as_ref(), &pinned)?;
        let tree: Tree = serde_json::from_slice(&bytes)?;
        ensure!(
            tree.entries.len() <= MAX_FILES,
            "source tree exceeds file bound"
        );
        Ok((pinned, tree))
    }

    /// Find Agent Skills directories in one exact source tree. Every file remains
    /// bound to the publisher's repository, revision and attributed content address.
    #[cfg(feature = "scoped-skills")]
    pub(crate) async fn package_skill_roots(
        &self,
        repository: &RepositoryId,
        branch: &str,
    ) -> Result<Vec<(SourceIdentity, String)>> {
        let (revision, tree) = self.tree(repository, branch).await?;
        let mut entries = std::collections::BTreeSet::new();
        for entry in tree.entries {
            if entry.kind != Kind::File {
                continue;
            }
            let Some(skill_root) = entry.path.strip_suffix("/SKILL.md") else {
                continue;
            };
            let (parent, name) = skill_root.rsplit_once('/').unwrap_or(("", skill_root));
            if safe_relative(skill_root).is_ok() && veoveo_skills::valid_skill_name(name) {
                entries.insert((parent.to_owned(), name.to_owned()));
            }
        }
        Ok(entries
            .into_iter()
            .map(|(path, name)| {
                (
                    SourceIdentity {
                        repository: repository.clone(),
                        revision: revision.clone(),
                        path: if path.is_empty() { "/".into() } else { path },
                    },
                    name,
                )
            })
            .collect())
    }

    #[cfg(feature = "scoped-skills")]
    pub(crate) async fn package_skill_files(
        &self,
        source: &SourceIdentity,
        name: &str,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        ensure!(veoveo_skills::valid_skill_name(name), SourceUnavailable);
        let skill_root = if source.path == "/" {
            name.to_owned()
        } else {
            format!("{}/{name}", source.path)
        };
        safe_relative(&skill_root)?;
        let prefix = format!("{skill_root}/");
        let exact = format!("@{}", source.revision.as_str());
        let (_, tree) = self.tree(&source.repository, &exact).await?;
        let mut files = Vec::new();
        let mut total = 0;
        for entry in tree.entries {
            let Some(path) = entry.path.strip_prefix(&prefix) else {
                continue;
            };
            if entry.kind == Kind::Directory {
                continue;
            }
            ensure!(entry.kind == Kind::File, SourceUnavailable);
            ensure!(files.len() < veoveo_skills::MAX_FILES, SourceUnavailable);
            safe_relative(&entry.path)?;
            let path = path.to_owned();
            let (_, bytes) = self
                .input_bytes(&(path.clone(), source.clone(), entry))
                .await?;
            total += bytes.len() as u64;
            ensure!(total <= veoveo_skills::MAX_BYTES, SourceUnavailable);
            files.push((path, bytes));
        }
        Ok(files)
    }

    /// Read one retained input at its recorded native address, with current caller authority.
    pub(crate) async fn verified_input(&self, input: &InputFile) -> Result<Vec<u8>> {
        safe_relative(&input.source_path)?;
        let (headers, bytes) = self
            .get(
                self.route(
                    &input.source.repository,
                    "files",
                    &format!("@{}", input.source.revision.as_str()),
                    &input.source_path,
                )?,
                ReadPhase::File,
                MAX_FILE_BYTES,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(input.source.revision.as_str()),
            "input revision mismatch"
        );
        ensure!(
            bytes.len() as u64 == input.size && digest(&bytes) == input.sha256,
            "retained source bytes differ from their recorded digest"
        );
        Ok(bytes)
    }

    pub(crate) async fn presentation_file(
        &self,
        source: &SourceIdentity,
        path: &str,
    ) -> Result<Vec<u8>> {
        safe_relative(path)?;
        let (headers, bytes) = self
            .get(
                self.route(
                    &source.repository,
                    "files",
                    &format!("@{}", source.revision.as_str()),
                    path,
                )?,
                ReadPhase::File,
                128 * 1024,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(source.revision.as_str()),
            "presentation revision mismatch"
        );
        Ok(bytes)
    }

    /// Optional display bytes only; this never adds an admitted execution input.
    pub(crate) async fn presentation_cover(
        &self,
        source: &SourceIdentity,
        path: &str,
        expected: &Digest,
        size: u64,
    ) -> Result<()> {
        safe_relative(path)?;
        ensure!(
            size > 0 && size <= 2 * 1024 * 1024,
            "gallery cover exceeds display bound"
        );
        let (headers, bytes) = self
            .get(
                self.route(
                    &source.repository,
                    "files",
                    &format!("@{}", source.revision.as_str()),
                    path,
                )?,
                ReadPhase::File,
                2 * 1024 * 1024,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(source.revision.as_str())
                && bytes.len() as u64 == size
                && &digest(&bytes) == expected,
            "gallery source differs from its immutable display binding"
        );
        Ok(())
    }

    pub(crate) async fn presentation_head(
        &self,
        source: &SourceIdentity,
    ) -> Result<SourceIdentity> {
        let (revision, _) = self.tree(&source.repository, "main").await?;
        Ok(SourceIdentity {
            repository: source.repository.clone(),
            revision,
            path: source.path.clone(),
        })
    }

    /// Reauthorize one exact model scope before exposing any run membership.
    pub(crate) async fn model_runs_source(
        &self,
        model: &crate::api::ModelRunSource,
    ) -> Result<Vec<u8>> {
        safe_relative(&model.path)?;
        ensure!(
            model.path.to_ascii_lowercase().ends_with(".urdf"),
            SourceUnavailable
        );
        let (headers, bytes) = self
            .get(
                self.route(
                    &model.repository,
                    "files",
                    &format!("@{}", model.revision.as_str()),
                    &model.path,
                )?,
                ReadPhase::File,
                MAX_FILE_BYTES,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(model.revision.as_str()),
            SourceUnavailable
        );
        Ok(bytes)
    }

    /// A source link is optional review data, never authority carried by an old report.
    pub(crate) async fn readable_source(&self, source: &SourceIdentity) -> Result<()> {
        if source.path != "/" {
            safe_relative(&source.path)?;
        }
        let (_, tree) = self
            .tree(
                &source.repository,
                &format!("@{}", source.revision.as_str()),
            )
            .await?;
        ensure!(
            source.path == "/"
                || tree.entries.iter().any(|entry| entry.path == source.path
                    || entry.path.starts_with(&format!("{}/", source.path))),
            SourceUnavailable
        );
        Ok(())
    }

    async fn download_checkpoint(
        &self,
        id: veoveo_mcp_artifact::contract::ArtifactId,
        sha: &Digest,
    ) -> Result<Vec<u8>> {
        let downloaded = ArtifactClient::new(self.caller.clone(), self.http.clone())
            .download(id)
            .await?;
        ensure!(
            downloaded
                .length
                .is_none_or(|size| size <= MAX_CHECKPOINT_BYTES),
            "controller exceeds byte bound"
        );
        let mut bytes = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(MAX_CHECKPOINT_BYTES + 1)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(
            bytes.len() as u64 <= MAX_CHECKPOINT_BYTES && digest(&bytes) == *sha,
            "controller digest or size mismatch"
        );
        Ok(bytes)
    }

    /// Freeze and authorize the required library composition without following unused mounts.
    async fn catalog(&self, repository: &RepositoryId, selector: &str) -> Result<Catalog> {
        let (revision, project_tree) = self.tree(repository, selector).await?;
        let project = SourceIdentity {
            repository: repository.clone(),
            revision,
            path: "/".into(),
        };
        let pinned = format!("@{}", project.revision.as_str());
        let (_, link_bytes) = self
            .get(
                self.route(repository, "links", &pinned, "library")?,
                ReadPhase::Links,
                MAX_FILE_BYTES,
            )
            .await?;
        let link: Link = serde_json::from_slice(&link_bytes)?;
        ensure!(
            link.repository == project.repository
                && link.revision == project.revision
                && link.path == "library",
            "link response disagrees with selected project"
        );
        if link.target.path != "/" {
            safe_relative(&link.target.path)?;
        }
        let library = link.target;
        let (library_revision, library_tree) = self
            .tree(
                &library.repository,
                &format!("@{}", library.revision.as_str()),
            )
            .await?;
        ensure!(
            library_revision == library.revision,
            "library tree changed its pinned revision"
        );
        ensure!(
            project_tree
                .entries
                .iter()
                .any(|entry| entry.kind == Kind::Link && entry.path == "library"),
            "project has no native library link"
        );
        let mounts = project_tree
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Link)
            .map(|entry| entry.path.clone())
            .collect();
        let mut wanted = Vec::new();
        for entry in project_files(project_tree.entries)? {
            wanted.push((entry.path.clone(), project.clone(), entry));
        }
        let prefix = if library.path == "/" {
            String::new()
        } else {
            format!("{}/", library.path)
        };
        for entry in library_tree.entries {
            let Some(relative) = entry.path.strip_prefix(&prefix) else {
                continue;
            };
            if relative.is_empty() {
                continue;
            }
            safe_relative(relative)?;
            ensure!(
                entry.kind != Kind::Link,
                "nested native links need separate admission and are unsupported here"
            );
            if entry.kind == Kind::File {
                wanted.push((format!("library/{relative}"), library.clone(), entry));
            }
        }
        wanted.sort_by(|left, right| left.0.cmp(&right.0));
        ensure!(
            wanted.windows(2).all(|pair| pair[0].0 != pair[1].0),
            "duplicate composed input path"
        );
        ensure!(
            wanted.len() <= MAX_FILES,
            "composed input closure exceeds file bound"
        );
        Ok(Catalog {
            project,
            library,
            wanted,
            mounts,
        })
    }

    async fn linked_stage_file(
        &self,
        project: &SourceIdentity,
        mounts: &[String],
        logical: &str,
        resolved: &mut std::collections::BTreeMap<String, (SourceIdentity, Tree)>,
    ) -> Result<WantedFile> {
        let (mount, relative) = layer_mount(mounts, logical)?;
        if !resolved.contains_key(mount) {
            let (_, bytes) = self
                .get(
                    self.route(
                        &project.repository,
                        "links",
                        &format!("@{}", project.revision.as_str()),
                        mount,
                    )?,
                    ReadPhase::Links,
                    MAX_FILE_BYTES,
                )
                .await?;
            let link: Link = serde_json::from_slice(&bytes)?;
            ensure!(
                link.repository == project.repository
                    && link.revision == project.revision
                    && link.path == mount,
                "stage mount disagrees with the selected project"
            );
            if link.target.path != "/" {
                safe_relative(&link.target.path)?;
            }
            let (revision, tree) = self
                .tree(
                    &link.target.repository,
                    &format!("@{}", link.target.revision.as_str()),
                )
                .await?;
            ensure!(
                revision == link.target.revision,
                "stage mount target changed its pinned revision"
            );
            resolved.insert(mount.to_owned(), (link.target, tree));
        }
        let (source, tree) = resolved
            .get(mount)
            .context("resolved stage mount missing")?;
        mounted_stage_file(logical, relative, source, tree)
    }

    async fn stage_inputs(
        &self,
        project: &SourceIdentity,
        mounts: &[String],
        wanted: &[WantedFile],
        scene: &str,
    ) -> Result<Vec<WantedFile>> {
        use veoveo_mcp_usd::contract::{
            BranchName, InspectStageRequest, RepositoryId as UsdRepositoryId, StagePath,
        };
        safe_relative(scene)?;
        let mut resolved = std::collections::BTreeMap::new();
        let root = match wanted.iter().find(|(logical, _, _)| logical == scene) {
            Some(root) => root.clone(),
            None => {
                self.linked_stage_file(project, mounts, scene, &mut resolved)
                    .await?
            }
        };
        let inspected = self
            .caller
            .call(InspectStageRequest {
                repository: UsdRepositoryId::parse(project.repository.as_str())?,
                branch: BranchName::parse(format!("@{}", project.revision.as_str()))?,
                path: StagePath::parse(scene)?,
            })
            .timeout(Duration::from_secs(30))
            .await
            .map_err(stage_inspection_error)?;
        let paths = stage_dependency_paths(&inspected, project, scene, &root.2)?;
        let mut files = Vec::new();
        for path in paths {
            let file = if path == scene {
                root.clone()
            } else if let Some(file) = wanted.iter().find(|(logical, _, _)| logical == &path) {
                file.clone()
            } else {
                self.linked_stage_file(project, mounts, &path, &mut resolved)
                    .await?
            };
            files.push(file);
        }
        Ok(files)
    }

    pub(crate) async fn scenario_paths(
        &self,
        repository: &RepositoryId,
        selector: &str,
    ) -> Result<(SourceIdentity, Vec<String>)> {
        let (revision, tree) = self.tree(repository, selector).await?;
        let source = SourceIdentity {
            repository: repository.clone(),
            revision,
            path: "/".into(),
        };
        let mut paths = project_files(tree.entries)?
            .into_iter()
            .filter(|entry| crate::definition::authored_path(&entry.path))
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        paths.sort();
        Ok((source, paths))
    }

    pub(crate) async fn scenario_sources(
        &self,
        repository: &RepositoryId,
        revision: &Revision,
        path: &str,
    ) -> Result<(
        SourceIdentity,
        SourceIdentity,
        Vec<InputFile>,
        serde_json::Value,
        bool,
    )> {
        safe_relative(path)?;
        ensure!(
            crate::definition::authored_path(path),
            "not a simulation definition"
        );
        let Catalog {
            project,
            library,
            mut wanted,
            mounts,
        } = self
            .catalog(repository, &format!("@{}", revision.as_str()))
            .await?;
        let entry = wanted
            .iter()
            .find(|(logical, _, _)| logical == path)
            .ok_or(UnadmittedInput)?;
        let (scenario_file, bytes) = self.input_bytes(entry).await?;
        let (scenario, launch_contract_compatible) = review_scenario(&bytes)?;
        let mission = scenario.mission_package.as_str();
        let robots = if scenario.control.as_deref() == Some("virtual_tag") {
            scenario
                .participants
                .iter()
                .map(|participant| participant.robot_asset.as_str())
                .collect::<Vec<_>>()
        } else {
            vec![
                scenario
                    .robot_asset
                    .as_deref()
                    .context("selected model missing")?,
            ]
        };
        let scene = scenario.scene.as_deref();
        safe_relative(mission)?;
        let mut packages = robots
            .iter()
            .map(|robot| {
                safe_relative(robot)?;
                if is_usd_model(robot) {
                    Ok(None)
                } else {
                    Ok(Some(
                        robot
                            .rsplit_once("/urdf/")
                            .map(|(package, _)| package.to_owned())
                            .context("selected model lacks package layout")?,
                    ))
                }
            })
            .collect::<Result<Vec<_>>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        packages.sort();
        packages.dedup();
        let mut stages = Vec::new();
        let mut roots = robots
            .iter()
            .filter(|path| is_usd_model(path))
            .map(|s| s.to_string())
            .collect::<Vec<_>>();
        if let Some(scene) = scene {
            roots.push(scene.to_owned());
        }
        roots.extend(
            scenario
                .native_bindings
                .iter()
                .map(|binding| binding.path.to_string_lossy().into_owned()),
        );
        roots.sort();
        roots.dedup();
        let usd_model = robots.iter().any(|path| is_usd_model(path));
        let mut resolved = std::collections::BTreeMap::new();
        for path in roots {
            safe_relative(&path)?;
            if usd_model {
                // Definition browsing needs the exact authored roots, not the
                // composed render/texture closure. Optional native inspection
                // has its own bounded path after a readable selection exists.
                if !wanted.iter().any(|(logical, _, _)| logical == &path) {
                    let root = self
                        .linked_stage_file(&project, &mounts, &path, &mut resolved)
                        .await?;
                    merge_stage_inputs(&mut wanted, vec![root])?;
                }
                stages.push(path);
                continue;
            }
            if let Ok(Ok(stage_files)) = tokio::time::timeout(
                Duration::from_secs(8),
                self.stage_inputs(&project, &mounts, &wanted, &path),
            )
            .await
            {
                stages.extend(stage_files.iter().map(|(logical, _, _)| logical.clone()));
                merge_stage_inputs(&mut wanted, stage_files)?;
            } else if wanted.iter().any(|(logical, _, _)| logical == &path) {
                // Independently readable model/scene roots survive an optional
                // composition failure; this does not certify an execution closure.
                stages.push(path);
            }
        }
        stages.sort();
        stages.dedup();
        let mut selected = browse_closure(wanted, path, mission, &packages, &stages)?;
        selected.sort_by(|left, right| left.0.cmp(&right.0));
        let selected = selected
            .into_iter()
            .filter(|wanted| wanted.0 != path)
            .collect();
        let mut files = read_scenario_closure(selected, bytes.len(), |wanted| async move {
            let (input, data) = self.input_bytes(&wanted).await?;
            // The digest/address checks are unchanged. Drop the verified body
            // here, before this joined future returns its small metadata tuple.
            Ok((input, data.len()))
        })
        .await?;
        files.push(scenario_file);
        files.sort_by(|a, b| a.logical_path.cmp(&b.logical_path));
        Ok((
            project,
            library,
            files,
            serde_json::to_value(scenario)?,
            launch_contract_compatible,
        ))
    }

    pub(crate) async fn source_ancestry(&self, project: &SourceIdentity) -> Result<SourceIdentity> {
        let (_, bytes) = self
            .get(
                self.route(
                    &project.repository,
                    "links",
                    &format!("@{}", project.revision.as_str()),
                    "upstream-mission",
                )?,
                ReadPhase::Links,
                128 * 1024,
            )
            .await?;
        let link: Link = serde_json::from_slice(&bytes)?;
        ensure!(
            link.repository == project.repository
                && link.revision == project.revision
                && link.path == "upstream-mission",
            "ancestry mount disagrees"
        );
        if link.target.path != "/" {
            safe_relative(&link.target.path)?;
        }
        let (revision, _) = self
            .tree(
                &link.target.repository,
                &format!("@{}", link.target.revision.as_str()),
            )
            .await?;
        ensure!(revision == link.target.revision, "ancestry target changed");
        Ok(link.target)
    }

    async fn plan_episode(
        &self,
        request: &RunRequest,
        episode: &EpisodeScenario,
        project: SourceIdentity,
        library: SourceIdentity,
        wanted: &[WantedFile],
        scenario: InputFile,
    ) -> Result<EpisodePlan> {
        use veoveo_mcp_artifact::contract::{ArtifactState, ReadArtifact};
        ensure!(
            request.participants.is_none(),
            "native policy episode has one selected robot"
        );
        let controller = request
            .controller
            .context("native episode primary controller missing")?;
        let sha = request
            .controller_sha256
            .as_ref()
            .context("native episode primary digest missing")?;
        let entry = wanted
            .iter()
            .find(|(path, _, _)| path == &episode.controller_contract)
            .ok_or(UnadmittedInput)?;
        ensure!(
            entry
                .2
                .size
                .is_some_and(|size| size <= crate::definition::MAX_BYTES as u64),
            "controller companion exceeds source bound"
        );
        let (contract_file, bytes) = self.input_bytes(entry).await?;
        let contract: EpisodeControllerContract =
            axionomy_authoring::program::decode(&crate::definition::evaluate(&bytes)?)?;
        let policies = episode
            .policies
            .iter()
            .map(|policy| EpisodePolicyContract {
                field: policy.field.clone(),
                sha256: policy.sha256.as_str().into(),
                format: policy.format.clone(),
            })
            .collect::<Vec<_>>();
        ensure!(
            contract.native_task == episode.native_task
                && contract.checkpoint_sha256 == sha.as_str()
                && contract.presets == episode.presets
                && contract.interface.is_object()
                && contract.policies == policies,
            "native episode companion differs from declared policy inputs"
        );
        // Authenticated metadata establishes current read authority and real size;
        // it does not claim those unread bytes match the authored digest yet.
        let primary = self
            .caller
            .read(ReadArtifact {
                artifact: controller,
            })
            .await?;
        ensure!(
            primary.artifact.artifact_id == controller
                && primary.artifact.state == ArtifactState::Available,
            "primary controller unavailable"
        );
        let controller_size = primary
            .artifact
            .size
            .context("primary controller size unknown")?
            .bytes();
        ensure!(
            controller_size > 0 && controller_size <= MAX_CHECKPOINT_BYTES,
            "primary controller exceeds byte bound"
        );
        let mut policy_size = controller_size;
        for policy in &episode.policies {
            let record = self
                .caller
                .read(ReadArtifact {
                    artifact: policy.artifact,
                })
                .await?;
            ensure!(
                record.artifact.artifact_id == policy.artifact
                    && record.artifact.state == ArtifactState::Available,
                "dependent controller unavailable"
            );
            let size = record
                .artifact
                .size
                .context("dependent controller size unknown")?
                .bytes();
            ensure!(
                size > 0 && size <= MAX_CHECKPOINT_BYTES,
                "dependent controller exceeds byte bound"
            );
            policy_size = policy_size
                .checked_add(size)
                .context("policy input size overflow")?;
        }
        let files = planned_files(wanted)?;
        ensure!(
            files.iter().map(|f| f.size).sum::<u64>() + policy_size <= MAX_INPUT_BYTES as u64,
            "source and policy plan exceed byte bound"
        );
        for required in [
            &episode.scene,
            &episode.robot_asset,
            &format!("{}/package.rhai", episode.mission_package),
        ] {
            ensure!(
                files.iter().any(|file| &file.logical_path == required),
                UnadmittedInput
            );
        }
        for binding in &episode.native_bindings {
            let path = binding
                .path
                .to_str()
                .context("native binding path is not UTF8")?;
            ensure!(
                files.iter().any(|file| file.logical_path == path),
                UnadmittedInput
            );
        }
        Ok(EpisodePlan {
            project,
            library,
            files,
            verified_sources: vec![scenario, contract_file],
            controller,
            controller_sha256: sha.clone(),
            controller_size,
            dependent_policies: episode.policies.clone(),
        })
    }

    pub async fn prepare_admission(
        &self,
        request: &RunRequest,
        root: &Path,
        runtime: &crate::facts::RuntimeFacts,
    ) -> Result<AdmissionSource> {
        self.materialize_inner(request, root, None, None, runtime, true)
            .await
    }
    pub async fn materialize_planned(
        &self,
        request: &RunRequest,
        root: &Path,
        plan: &EpisodePlan,
        runtime: &crate::facts::RuntimeFacts,
    ) -> Result<Materialized> {
        match self
            .materialize_inner(request, root, None, Some(plan), runtime, false)
            .await?
        {
            AdmissionSource::Materialized(value) => Ok(*value),
            AdmissionSource::Planned(_) => {
                unreachable!("execution never returns an unverified plan")
            }
        }
    }
    /// Resolve aliases only here. All subsequent reads use exact revisions.
    pub async fn materialize(
        &self,
        request: &RunRequest,
        root: &Path,
        expected: Option<&Inputs>,
        runtime: &crate::facts::RuntimeFacts,
    ) -> Result<Materialized> {
        match self
            .materialize_inner(request, root, expected, None, runtime, false)
            .await?
        {
            AdmissionSource::Materialized(value) => Ok(*value),
            AdmissionSource::Planned(_) => {
                unreachable!("execution never returns an unverified plan")
            }
        }
    }
    async fn materialize_inner(
        &self,
        request: &RunRequest,
        root: &Path,
        expected: Option<&Inputs>,
        plan: Option<&EpisodePlan>,
        runtime: &crate::facts::RuntimeFacts,
        defer_episode: bool,
    ) -> Result<AdmissionSource> {
        selector_pin(&request.revision)?;
        ensure!(
            crate::definition::authored_path(request.scenario_path()),
            "an ordinary authored definition must be a scenarios/*.rhai source"
        );

        let selected = plan
            .map(|plan| format!("@{}", plan.project.revision.as_str()))
            .unwrap_or_else(|| {
                expected.map_or_else(
                    || request.revision.clone(),
                    |inputs| format!("@{}", inputs.project.revision.as_str()),
                )
            });
        let Catalog {
            project,
            library,
            mut wanted,
            mounts,
        } = self.catalog(&request.repository, &selected).await?;
        // Verify the selected composed scenario before it can select complete
        // native training directories. Other capabilities keep the full closure.
        safe_relative(request.scenario_path())?;
        let scenario_entry = wanted
            .iter()
            .find(|(logical, _, _)| logical == request.scenario_path())
            .ok_or(UnadmittedInput)?;
        let (scenario_file, scenario_bytes) = self.input_bytes(scenario_entry).await?;
        let scenario = parse_scenario(&scenario_bytes)?;
        admit_training_features(&scenario, &runtime.worker)?;
        if let Scenario::NativePolicyEpisode(episode) = &scenario {
            let mut resolved = std::collections::BTreeMap::new();
            for binding in &episode.native_bindings {
                let path = binding
                    .path
                    .to_str()
                    .context("native binding path is not UTF8")?;
                if !wanted.iter().any(|(logical, _, _)| logical == path) {
                    let file = self
                        .linked_stage_file(&project, &mounts, path, &mut resolved)
                        .await?;
                    merge_stage_inputs(&mut wanted, vec![file])?;
                }
            }
        }
        if let Some(plan) = plan {
            verify_episode_plan(plan, &project, &library, &wanted, &scenario_file)?;
        }
        if defer_episode && let Scenario::NativePolicyEpisode(episode) = &scenario {
            let plan = tokio::time::timeout(
                Duration::from_secs(30),
                self.plan_episode(request, episode, project, library, &wanted, scenario_file),
            )
            .await
            .context("bounded native episode source planning deadline")??;
            return Ok(AdmissionSource::Planned(Box::new(plan)));
        }
        if let Scenario::TrainVelocity(training) = &scenario {
            wanted = training_closure(wanted, request.scenario_path(), training)?;
        } else {
            let scene = match &scenario {
                Scenario::WaypointNavigation(s) | Scenario::BodyVelocity(s) => &s.scene,
                Scenario::VirtualTag(s) => &s.scene,
                Scenario::NativePolicyEpisode(s) => &s.scene,
                Scenario::TrainVelocity(_) => unreachable!(),
            };
            let stage_files = self.stage_inputs(&project, &mounts, &wanted, scene).await?;
            merge_stage_inputs(&mut wanted, stage_files)?;
            if let Scenario::NativePolicyEpisode(episode) = &scenario {
                let mut roots = std::collections::BTreeSet::new();
                for binding in &episode.native_bindings {
                    let path = binding
                        .path
                        .to_str()
                        .context("native binding path is not UTF8")?;
                    if roots.insert(path.to_owned()) && path != scene {
                        let files = self.stage_inputs(&project, &mounts, &wanted, path).await?;
                        merge_stage_inputs(&mut wanted, files)?;
                    }
                }
            }
        }
        ensure!(
            wanted.len() <= MAX_FILES,
            "composed input closure exceeds file bound"
        );
        let (files, total) = materialize_input_closure(
            wanted,
            (scenario_file, scenario_bytes),
            root,
            |entry| async move { self.input_bytes(&entry).await },
        )
        .await?;
        if matches!(&scenario, Scenario::TrainVelocity(_)) {
            tracing::info!(
                phase = "selected-training-inputs",
                source_files = files.len(),
                source_bytes = total,
                reauthorization = expected.is_some(),
                "native training source closure staged"
            );
        }
        let selection = selected_inputs(root, &files, request.scenario_path(), &scenario).await?;
        let (physical, mission_package, max_steps, checkpoint) = match scenario {
            Scenario::NativePolicyEpisode(scenario) => {
                ensure!(
                    request.participants.is_none(),
                    "native policy episode has one selected robot"
                );
                let id = request
                    .controller
                    .context("native policy episode requires primary controller")?;
                let sha = request
                    .controller_sha256
                    .as_ref()
                    .context("primary controller digest required")?;
                let checkpoint = self.download_checkpoint(id, sha).await?;
                ensure!(
                    total + checkpoint.len() <= MAX_INPUT_BYTES,
                    "native episode inputs exceed byte bound"
                );
                let checkpoint_path = root.join(".runtime/controller.pt");
                tokio::fs::create_dir_all(
                    checkpoint_path
                        .parent()
                        .context("private controller parent missing")?,
                )
                .await?;
                let contract = read_episode_contract(
                    root,
                    &files,
                    &scenario.controller_contract,
                    sha,
                    &scenario.native_task,
                )?;
                ensure!(
                    contract.presets == scenario.presets,
                    "native policy preset differs from companion"
                );
                let mut policies = Vec::new();
                let mut policy_bytes = 0usize;
                for (index, policy) in scenario.policies.iter().enumerate() {
                    let bytes = self
                        .download_checkpoint(policy.artifact, &policy.sha256)
                        .await?;
                    policy_bytes = policy_bytes
                        .checked_add(bytes.len())
                        .context("dependent policy byte overflow")?;
                    ensure!(
                        total + checkpoint.len() + policy_bytes <= MAX_INPUT_BYTES,
                        "native episode inputs exceed byte bound"
                    );
                    let path = root.join(format!(".runtime/dependent-policy-{index}.pt"));
                    tokio::fs::create_dir_all(
                        path.parent().context("private policy parent missing")?,
                    )
                    .await?;
                    tokio::fs::write(&path, &bytes).await?;
                    policies.push(EpisodePolicy {
                        field: policy.field.clone(),
                        path,
                        artifact: policy.artifact.to_string(),
                        sha256: policy.sha256.as_str().into(),
                        size: bytes.len() as u64,
                        format: policy.format.clone(),
                    });
                }
                let expected: Vec<_> = policies
                    .iter()
                    .map(|p| EpisodePolicyContract {
                        field: p.field.clone(),
                        sha256: p.sha256.clone(),
                        format: p.format.clone(),
                    })
                    .collect();
                ensure!(
                    expected == contract.policies,
                    "dependent policies differ from independent companion"
                );
                let bindings = scenario
                    .native_bindings
                    .iter()
                    .map(|binding| {
                        let path = binding
                            .path
                            .to_str()
                            .context("native binding path is not UTF8")?;
                        Ok(EpisodeBinding {
                            kind: binding.kind.clone(),
                            field: binding.field.clone(),
                            path: selected_file(root, &files, path)?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let mission = selected_package(root, &files, &scenario.mission_package)?;
                let max = scenario.max_physics_steps_per_request;
                (
                    PhysicalSpec::Episode(Box::new(EpisodeSpec {
                        input_root: root.to_owned(),
                        scene: selected_file(root, &files, &scenario.scene)?,
                        robot_asset: selected_file(root, &files, &scenario.robot_asset)?,
                        native_task: scenario.native_task,
                        presets: scenario.presets,
                        controller_checkpoint_path: checkpoint_path,
                        controller_contract: contract,
                        native_bindings: bindings,
                        policies,
                        command_settings: scenario.command_settings,
                        goal: scenario.goal,
                        robot: scenario.robot,
                        physics_dt_ns: scenario.physics_dt_ns,
                        policy_decimation: scenario.policy_decimation,
                        seed: scenario.seed,
                        collision_buffers: scenario.collision_buffers,
                        camera: scenario.camera,
                    })),
                    mission,
                    max,
                    Some(checkpoint),
                )
            }
            Scenario::VirtualTag(scenario) => {
                if !runtime
                    .worker
                    .worker_files_sha256
                    .contains_key("veoveo_runtime_sim/paired_worker.py")
                {
                    return Err(crate::prerequisite::EvidenceUnavailable.into());
                }
                ensure!(
                    request.controller.is_none() && request.controller_sha256.is_none(),
                    "paired controllers must be participant-bound"
                );
                let requested = request
                    .participants
                    .as_ref()
                    .context("paired participant controllers/evidence are required")?;
                ensure!(
                    scenario.physics_dt_ns == 5_000_000
                        && scenario.policy_decimation == 4
                        && scenario.seed <= i32::MAX as u64
                        && scenario
                            .trial_seeds
                            .iter()
                            .all(|seed| *seed <= i32::MAX as u64)
                        && scenario.spawn_yaw_jitter_degrees.is_finite()
                        && (0.0..=5.0).contains(&scenario.spawn_yaw_jitter_degrees),
                    "paired native timing or seed contract differs"
                );
                let source = |name: &str| {
                    scenario
                        .participants
                        .iter()
                        .find(|member| member.team == name)
                        .context("paired participant missing")
                };
                let red = source("red")?;
                let blue = source("blue")?;
                ensure!(
                    red.robot_prim != blue.robot_prim
                        && red.spawn_prim != blue.spawn_prim
                        && [
                            &red.robot_prim,
                            &blue.robot_prim,
                            &red.spawn_prim,
                            &blue.spawn_prim
                        ]
                        .iter()
                        .all(|prim| prim.starts_with("/World/") && !prim.contains("..")),
                    "paired participant prims must be distinct native World paths"
                );
                let artifacts = ArtifactClient::new(self.caller.clone(), self.http.clone());
                let (red_proof, blue_proof) = tokio::join!(
                    crate::prerequisite::read(
                        &artifacts,
                        &requested.red,
                        selection
                            .participants
                            .get("red")
                            .context("red model missing")?,
                        runtime
                    ),
                    crate::prerequisite::read(
                        &artifacts,
                        &requested.blue,
                        selection
                            .participants
                            .get("blue")
                            .context("blue model missing")?,
                        runtime
                    )
                );
                let evidence = PairParticipants {
                    red: red_proof?,
                    blue: blue_proof?,
                };
                let (red_bytes, blue_bytes) = tokio::try_join!(
                    self.download_checkpoint(
                        requested.red.controller,
                        &requested.red.controller_sha256
                    ),
                    self.download_checkpoint(
                        requested.blue.controller,
                        &requested.blue.controller_sha256
                    )
                )?;
                let directory = root.join(".runtime");
                tokio::fs::create_dir_all(&directory).await?;
                let red_checkpoint = directory.join("red-controller.pt");
                let blue_checkpoint = directory.join("blue-controller.pt");
                tokio::fs::write(&red_checkpoint, &red_bytes).await?;
                tokio::fs::write(&blue_checkpoint, &blue_bytes).await?;
                let member =
                    |source: &SourceParticipant, checkpoint| -> Result<PairParticipantSpec> {
                        Ok(PairParticipantSpec {
                            robot_asset_path: selected_file(root, &files, &source.robot_asset)?,
                            native_task: source.native_task.clone(),
                            controller_contract: read_controller_contract(
                                root,
                                &files,
                                &source.controller_contract,
                                if source.team == "red" {
                                    &requested.red.controller_sha256
                                } else {
                                    &requested.blue.controller_sha256
                                },
                                &source.native_task,
                            )?,
                            controller_checkpoint_path: checkpoint,
                            robot_prim: source.robot_prim.clone(),
                            spawn_prim: source.spawn_prim.clone(),
                        })
                    };
                let world = PairWorldSpec {
                    stage_path: selected_file(root, &files, &scenario.scene)?,
                    input_root: root.to_owned(),
                    participants: PairParticipants {
                        red: member(red, red_checkpoint)?,
                        blue: member(blue, blue_checkpoint)?,
                    },
                    trial_seeds: scenario.trial_seeds,
                    spawn_yaw_jitter_degrees: scenario.spawn_yaw_jitter_degrees,
                    seed: scenario.seed,
                    physics_dt_ns: scenario.physics_dt_ns,
                    policy_decimation: scenario.policy_decimation,
                };
                let physical = PairPhysical {
                    world,
                    controllers: PairParticipants {
                        red: requested.red.controller_sha256.clone(),
                        blue: requested.blue.controller_sha256.clone(),
                    },
                    sizes: PairParticipants {
                        red: red_bytes.len() as u64,
                        blue: blue_bytes.len() as u64,
                    },
                    evidence,
                };
                (
                    PhysicalSpec::Pair(Box::new(physical)),
                    selected_package(root, &files, &scenario.mission_package)?,
                    400,
                    None,
                )
            }
            Scenario::TrainVelocity(scenario) => {
                ensure!(
                    request.participants.is_none()
                        && request.controller.is_none()
                        && request.controller_sha256.is_none(),
                    "from-scratch training does not accept an input controller"
                );
                ensure!(
                    scenario.seed <= i32::MAX as u64
                        && (1..=4096).contains(&scenario.training.num_envs)
                        && (1..=20_000).contains(&scenario.training.max_iterations)
                        && scenario
                            .training
                            .rel_standing_envs
                            .is_none_or(|value| value.is_finite() && (0.0..=1.0).contains(&value))
                        && scenario
                            .training
                            .wheel_vel_penalty_weight
                            .is_none_or(|value| value.is_finite() && (-0.1..=0.0).contains(&value)),
                    "native training budget is outside bounds"
                );
                let mission = selected_package(root, &files, &scenario.mission_package)?;
                let asset = selected_file(root, &files, &scenario.robot_asset)?;
                (
                    PhysicalSpec::Training(TrainingSpec {
                        robot_asset_path: asset,
                        native_task: scenario.native_task,
                        input_root: root.to_owned(),
                        seed: scenario.seed,
                        num_envs: scenario.training.num_envs,
                        max_iterations: scenario.training.max_iterations,
                        rel_standing_envs: scenario.training.rel_standing_envs,
                        wheel_vel_penalty_weight: scenario.training.wheel_vel_penalty_weight,
                    }),
                    mission,
                    0,
                    None,
                )
            }
            mode @ (Scenario::WaypointNavigation(_) | Scenario::BodyVelocity(_)) => {
                let (control_mode, scenario) = match mode {
                    Scenario::WaypointNavigation(s) => (ControlMode::WaypointNavigation, s),
                    Scenario::BodyVelocity(s) => (ControlMode::BodyVelocity, s),
                    _ => unreachable!(),
                };
                ensure!(
                    request.participants.is_none(),
                    "single-robot simulation does not accept paired participant bindings"
                );
                let controller = request
                    .controller
                    .context("this simulation requires a controller Artifact")?;
                let sha = request
                    .controller_sha256
                    .as_ref()
                    .context("this simulation requires a controller digest")?;
                ensure!(
                    scenario.max_physics_steps_per_request
                        >= scenario.acceptance.dwell_physics_steps
                        && scenario.max_physics_steps_per_request <= 12_000,
                    "mission work budget exceeds native bound"
                );
                let checkpoint_path = root.join(".runtime/controller.pt");
                tokio::fs::create_dir_all(checkpoint_path.parent().expect("checkpoint parent"))
                    .await?;
                let downloaded = ArtifactClient::new(self.caller.clone(), self.http.clone())
                    .download(controller)
                    .await?;
                ensure!(
                    downloaded
                        .length
                        .is_none_or(|size| size <= MAX_CHECKPOINT_BYTES),
                    "controller exceeds byte bound"
                );
                let mut checkpoint = Vec::new();
                downloaded
                    .body
                    .into_reader()
                    .take(MAX_CHECKPOINT_BYTES + 1)
                    .read_to_end(&mut checkpoint)
                    .await?;
                ensure!(
                    checkpoint.len() as u64 <= MAX_CHECKPOINT_BYTES && digest(&checkpoint) == *sha,
                    "controller digest or size mismatch"
                );
                let mission = selected_package(root, &files, &scenario.mission_package)?;
                let max_steps = scenario.max_physics_steps_per_request;
                (
                    PhysicalSpec::World(Box::new(WorldSpec {
                        control_mode,
                        stage_path: selected_file(root, &files, &scenario.scene)?,
                        robot_prim: scenario.robot_prim,
                        robot_asset_path: selected_file(root, &files, &scenario.robot_asset)?,
                        native_task: scenario.native_task.clone(),
                        controller_contract: read_controller_contract(
                            root,
                            &files,
                            &scenario.controller_contract,
                            sha,
                            &scenario.native_task,
                        )?,
                        spawn_position_m: scenario.spawn_position_m,
                        spawn_orientation_wxyz: scenario.spawn_orientation_wxyz,
                        waypoints: scenario.waypoints,
                        physics_dt_ns: scenario.physics_dt_ns,
                        policy_decimation: scenario.policy_decimation,
                        seed: scenario.seed,
                        controller_checkpoint_path: checkpoint_path,
                        acceptance: scenario.acceptance,
                    })),
                    mission,
                    max_steps,
                    Some(checkpoint),
                )
            }
        };
        let inputs = Inputs {
            project,
            library,
            files,
            controller_size: checkpoint.as_ref().map_or(0, |bytes| bytes.len() as u64),
        };
        ensure!(
            expected.is_none_or(|expected| expected == &inputs),
            "current authorized source closure differs from admitted inputs"
        );
        if let Some(bytes) = checkpoint {
            match &physical {
                PhysicalSpec::World(world) => {
                    tokio::fs::write(&world.controller_checkpoint_path, bytes).await?;
                }
                PhysicalSpec::Episode(spec) => {
                    tokio::fs::write(&spec.controller_checkpoint_path, bytes).await?;
                }
                _ => unreachable!("primary checkpoint belongs to single inference"),
            }
        }
        if let Some(plan) = plan {
            ensure!(
                plan.verified_sources
                    .iter()
                    .all(|expected| inputs.files.contains(expected)),
                "verified Rhai source differs from admitted plan"
            );
            let PhysicalSpec::Episode(spec) = &physical else {
                anyhow::bail!("planned native episode changed capability")
            };
            ensure!(
                request.controller == Some(plan.controller)
                    && request.controller_sha256.as_ref() == Some(&plan.controller_sha256)
                    && inputs.controller_size == plan.controller_size
                    && spec.policies.len() == plan.dependent_policies.len(),
                "planned controller identity differs"
            );
            for (actual, expected) in spec.policies.iter().zip(&plan.dependent_policies) {
                ensure!(
                    actual.field == expected.field
                        && actual.artifact == expected.artifact.to_string()
                        && actual.sha256 == expected.sha256.as_str()
                        && actual.format == expected.format,
                    "planned dependent policy identity differs"
                );
            }
        }
        Ok(AdmissionSource::Materialized(Box::new(Materialized {
            inputs,
            selection,
            physical,
            input_root: root.to_owned(),
            mission_package,
            max_physics_steps_per_request: max_steps,
        })))
    }
}

async fn selected_robot(
    root: &Path,
    files: &[InputFile],
    robot_path: &str,
) -> Result<SelectedRobot> {
    selected_file(root, files, robot_path)?;
    let robot = files
        .iter()
        .find(|file| file.logical_path == robot_path)
        .cloned()
        .context("selected robot missing")?;
    let manifest = robot
        .logical_path
        .rsplit_once("/urdf/")
        .and_then(|(package, _)| {
            files
                .iter()
                .find(|file| file.logical_path == format!("{package}/SOURCE.json"))
        })
        .cloned();
    let bytes = match &manifest {
        Some(file) if file.size <= 128 * 1024 => {
            tokio::fs::read(selected_file(root, files, &file.logical_path)?)
                .await
                .ok()
        }
        _ => None,
    };
    let (name, package_files, manifest_matches_package) =
        crate::assets::admitted_model(&robot, files, bytes.as_deref())?;
    Ok(SelectedRobot {
        name: name.unwrap_or_else(|| {
            robot
                .source_path
                .rsplit('/')
                .next()
                .unwrap_or("Selected URDF")
                .to_owned()
        }),
        asset: robot,
        package_files,
        source_manifest: manifest,
        manifest_matches_package,
    })
}
async fn selected_inputs(
    root: &Path,
    files: &[InputFile],
    scenario_path: &str,
    scenario: &Scenario,
) -> Result<SelectedInputs> {
    let recorded = |path: &str| -> Result<InputFile> {
        selected_file(root, files, path)?;
        files
            .iter()
            .find(|file| file.logical_path == path)
            .cloned()
            .context("selected input missing")
    };
    let (robot, participants, mission, scene) = match scenario {
        Scenario::NativePolicyEpisode(s) => (
            Some(selected_robot(root, files, &s.robot_asset).await?),
            Default::default(),
            s.mission_package.as_str(),
            Some(s.scene.as_str()),
        ),
        Scenario::VirtualTag(s) => {
            ensure!(
                s.participants.len() == 2,
                "paired source requires two participants"
            );
            let mut participants = std::collections::BTreeMap::new();
            for member in &s.participants {
                ensure!(
                    matches!(member.team.as_str(), "red" | "blue")
                        && !participants.contains_key(&member.team),
                    "paired team names must be distinct red/blue"
                );
                participants.insert(
                    member.team.clone(),
                    selected_robot(root, files, &member.robot_asset).await?,
                );
            }
            (
                None,
                participants,
                s.mission_package.as_str(),
                Some(s.scene.as_str()),
            )
        }
        Scenario::TrainVelocity(s) => (
            Some(selected_robot(root, files, &s.robot_asset).await?),
            Default::default(),
            s.mission_package.as_str(),
            None,
        ),
        Scenario::WaypointNavigation(s) | Scenario::BodyVelocity(s) => (
            Some(selected_robot(root, files, &s.robot_asset).await?),
            Default::default(),
            s.mission_package.as_str(),
            Some(s.scene.as_str()),
        ),
    };
    Ok(SelectedInputs {
        scenario: recorded(scenario_path)?,
        mission_name: match scenario {
            Scenario::NativePolicyEpisode(s) => s.display_name.clone().filter(|name| {
                !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
            }),
            Scenario::VirtualTag(s) => s.display_name.clone().filter(|name| {
                !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
            }),
            _ => None,
        },
        mission: recorded(&format!("{mission}/package.rhai"))?,
        robot,
        participants,
        scene: scene.map(recorded).transpose()?,
    })
}

/// Parent entries remain parent-only. Unused native targets are never fetched.
fn project_files(entries: Vec<Entry>) -> Result<Vec<Entry>> {
    let mounts: Vec<_> = entries
        .iter()
        .filter(|entry| entry.kind == Kind::Link)
        .map(|entry| entry.path.clone())
        .collect();
    let mut files = Vec::new();
    for entry in entries {
        safe_relative(&entry.path)?;
        ensure!(
            !entry.path.starts_with(".runtime/") && entry.path != ".runtime",
            "reserved private input namespace in source"
        );
        if entry.kind == Kind::File {
            ensure!(
                !mounts
                    .iter()
                    .any(|mount| entry.path == *mount
                        || entry.path.starts_with(&format!("{mount}/"))),
                "parent tree unexpectedly crossed a native mount"
            );
            files.push(entry);
        }
    }
    Ok(files)
}
fn selected_file(root: &Path, files: &[InputFile], path: &str) -> Result<PathBuf> {
    let relative = safe_relative(path)?;
    if !files.iter().any(|file| file.logical_path == path) {
        return Err(UnadmittedInput.into());
    }
    Ok(root.join(relative))
}
fn selected_package(root: &Path, files: &[InputFile], path: &str) -> Result<PathBuf> {
    let relative = safe_relative(path)?;
    let prefix = format!("{path}/");
    if !files
        .iter()
        .any(|file| file.logical_path.starts_with(&prefix))
    {
        return Err(UnadmittedInput.into());
    }
    Ok(root.join(relative))
}

pub fn digest(bytes: &[u8]) -> Digest {
    hex::encode(Sha256::digest(bytes))
        .try_into()
        .expect("SHA-256 emits canonical hex")
}

pub fn safe_relative(text: &str) -> Result<&Path> {
    let path = Path::new(text);
    ensure!(
        !text.is_empty()
            && !text.contains(['\\', '\0', '\n', '\r'])
            && text
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "source path is not a canonical safe relative path"
    );
    Ok(path)
}

pub async fn verify_files(
    root: &Path,
    inputs: &Inputs,
    checkpoint: &Path,
    controller_digest: &Digest,
) -> Result<()> {
    verify_sources(root, inputs).await?;
    verify_controller(root, inputs, checkpoint, controller_digest).await
}

pub async fn verify_sources(root: &Path, inputs: &Inputs) -> Result<()> {
    for file in &inputs.files {
        ensure!(
            file.size <= MAX_FILE_BYTES as u64,
            "declared source size exceeds original admission bound"
        );
        let found = verify_file(
            root,
            safe_relative(&file.logical_path)?,
            file.size,
            MAX_FILE_BYTES as u64,
        )
        .await?;
        ensure!(
            found == file.sha256,
            "admitted source file changed during execution"
        );
    }
    Ok(())
}
async fn verify_controller(
    root: &Path,
    inputs: &Inputs,
    checkpoint: &Path,
    controller_digest: &Digest,
) -> Result<()> {
    verify_checkpoint(root, checkpoint, inputs.controller_size, controller_digest).await
}

/// Checks an actual materialized worker checkpoint path before launch and after
/// confirmed owned-leader reap. Only the bounded file reader receives a relative
/// path. This does not establish whether unenumerated descendants terminated.
pub(crate) async fn verify_checkpoint(
    root: &Path,
    path: &Path,
    size: u64,
    expected: &Digest,
) -> Result<()> {
    let relative = path
        .strip_prefix(root)
        .context("controller escaped materialization root")?;
    ensure!(
        verify_file(root, relative, size, MAX_CHECKPOINT_BYTES).await? == *expected,
        "admitted controller bytes changed during execution"
    );
    Ok(())
}

pub(crate) async fn verify_file(
    root: &Path,
    relative: &Path,
    size: u64,
    bound: u64,
) -> Result<Digest> {
    ensure!(
        size <= bound,
        "post-run input exceeded its original byte bound"
    );
    let root_meta = tokio::fs::symlink_metadata(root).await?;
    ensure!(
        root_meta.is_dir() && !root_meta.file_type().is_symlink(),
        "materialization root was redirected"
    );
    let mut path = root.to_path_buf();
    let parts: Vec<_> = relative.components().collect();
    ensure!(!parts.is_empty(), "input has no relative file path");
    for (index, component) in parts.iter().enumerate() {
        ensure!(
            matches!(component, Component::Normal(_)),
            "post-run path escaped its input root"
        );
        path.push(component.as_os_str());
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        ensure!(
            !metadata.file_type().is_symlink(),
            "post-run input path was redirected by a symlink"
        );
        if index + 1 == parts.len() {
            ensure!(
                metadata.is_file() && metadata.len() == size,
                "post-run input is not the declared regular file"
            );
        } else {
            ensure!(
                metadata.is_dir(),
                "post-run input parent is not a directory"
            );
        }
    }
    ensure!(
        path.canonicalize()?.starts_with(root.canonicalize()?),
        "post-run input resolved outside its root"
    );
    let mut file = tokio::fs::File::open(path).await?.take(bound + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut read = 0u64;
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        read += count as u64;
        ensure!(
            read <= size && read <= bound,
            "post-run input exceeded its declared size"
        );
        hasher.update(&buffer[..count]);
    }
    ensure!(read == size, "post-run input was truncated");
    Ok(hex::encode(hasher.finalize())
        .try_into()
        .expect("SHA-256 emits canonical hex"))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Fixture construction only. Production definitions are evaluated as native Rhai.
    fn authored_fixture(value: &serde_json::Value) -> Vec<u8> {
        fn expr(value: &serde_json::Value) -> String {
            match value {
                serde_json::Value::Object(map) => format!(
                    "#{{{}}}",
                    map.iter()
                        .map(|(key, value)| format!(
                            "{}: {}",
                            serde_json::to_string(key).unwrap(),
                            expr(value)
                        ))
                        .collect::<Vec<_>>()
                        .join(",")
                ),
                serde_json::Value::Array(array) => {
                    format!("[{}]", array.iter().map(expr).collect::<Vec<_>>().join(","))
                }
                serde_json::Value::Null => "()".into(),
                _ => value.to_string(),
            }
        }
        let mut value = value.clone();
        if let Some(source) = value.as_object_mut() {
            let training =
                source.get("control").and_then(|value| value.as_str()) == Some("train_velocity");
            if source.contains_key("robot_asset") {
                source.insert("native_task".into(), "Fixture-Installed-v0".into());
                if !training {
                    source.insert(
                        "controller_contract".into(),
                        "controllers/fixture.rhai".into(),
                    );
                }
            }
            if let Some(serde_json::Value::Array(participants)) = source.get_mut("participants") {
                for participant in participants {
                    let member = participant.as_object_mut().unwrap();
                    member.insert("native_task".into(), "Fixture-Installed-v0".into());
                    member.insert(
                        "controller_contract".into(),
                        "controllers/fixture.rhai".into(),
                    );
                }
            }
        }
        expr(&value).into_bytes()
    }

    #[test]
    fn native_project_metadata_is_exact_and_old_or_unmatched_catalogs_fail_closed() {
        let marker = serde_json::json!({"key":"veoveo.sim.project","text":"true"});
        let listing = serde_json::json!({"metadataFilter":marker,"repositories":[{
            "id":"ab".repeat(16),"name":"A readable project","defaultBranch":"workspace",
            "matchedMetadata":marker}]});
        let read = |value: &serde_json::Value| {
            project_catalog(&serde_json::to_vec(value).unwrap(), SIM_PROJECT_KEY)
        };
        let projects = read(&listing).unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].default_branch, "workspace");
        for replacement in [
            serde_json::json!("TRUE"),
            serde_json::json!("true "),
            serde_json::json!(true),
            serde_json::Value::Null,
        ] {
            let mut changed = listing.clone();
            changed["repositories"][0]["matchedMetadata"]["text"] = replacement;
            assert!(read(&changed).is_err());
        }
        let mut old = listing.clone();
        old.as_object_mut().unwrap().remove("metadataFilter");
        assert!(read(&old).is_err());
        let mut missing = listing.clone();
        missing["repositories"][0]
            .as_object_mut()
            .unwrap()
            .remove("matchedMetadata");
        assert!(read(&missing).is_err());
        let mut wrong = listing.clone();
        wrong["metadataFilter"]["key"] = "other.project".into();
        assert!(read(&wrong).is_err());
        let mut duplicate = listing.clone();
        duplicate["repositories"]
            .as_array_mut()
            .unwrap()
            .push(listing["repositories"][0].clone());
        assert!(read(&duplicate).is_err());
        let empty = serde_json::json!({"metadataFilter":marker,"repositories":[]});
        assert!(read(&empty).unwrap().is_empty());
        assert!(read(&serde_json::json!({"repositories":[]})).is_err());
    }

    #[test]
    fn readable_rhai_definitions_project_all_four_families_before_strict_native_decode() {
        let native_contract_required = true;
        let world = serde_json::json!({
            "control":"body_velocity", "scene":"court.usda", "mission_package":"missions/motion",
            "robot_asset":"library/model/urdf/robot.urdf", "robot_prim":"/World/Robot",
            "spawn_position_m":[0.0,0.0,0.4], "spawn_orientation_wxyz":[1.0,0.0,0.0,0.0],
            "physics_dt_ns":5000000, "policy_decimation":4, "seed":17,
            "max_physics_steps_per_request":1200,
            "acceptance":{"arrival_radius_m":0.2,"stopped_speed_mps":0.1,
                "dwell_physics_steps":20,"minimum_body_up_z":0.7}
        });
        let mut navigation = world.clone();
        navigation["control"] = "waypoint_navigation".into();
        let training = serde_json::json!({
            "control":"train_velocity", "mission_package":"missions/training",
            "robot_asset":"library/model/urdf/robot.urdf", "seed":17,
            "training":{"num_envs":4096,"max_iterations":5000,"rel_standing_envs":0.20,
                "wheel_vel_penalty_weight":0.0}
        });
        let paired = serde_json::json!({
            "control":"virtual_tag", "display_name":"Recorded court", "scene":"court.usda",
            "mission_package":"missions/tag", "physics_dt_ns":5000000,"policy_decimation":4,
            "seed":17,"trial_seeds":[17,23,37,41],"spawn_yaw_jitter_degrees":2.0,
            "participants":[
                {"team":"red","robot_asset":"library/red/urdf/robot.urdf",
                    "robot_prim":"/World/Robots/Red","spawn_prim":"/World/Spawns/Red"},
                {"team":"blue","robot_asset":"library/blue/urdf/robot.urdf",
                    "robot_prim":"/World/Robots/Blue","spawn_prim":"/World/Spawns/Blue"}
            ]
        });
        for definition in [navigation, world, training, paired] {
            let control = definition["control"].as_str().unwrap();
            let body = String::from_utf8(authored_fixture(&definition)).unwrap();
            let (remove, bind) = if control == "virtual_tag" {
                (
                    r#"for i in 0..2 { definition["participants"][i].remove("native_task"); definition["participants"][i].remove("controller_contract"); }"#,
                    r#"for i in 0..2 { definition["participants"][i]["native_task"] = "Fixture-Installed-v0"; definition["participants"][i]["controller_contract"] = "controllers/fixture.rhai"; }"#,
                )
            } else if control == "train_velocity" {
                (
                    r#"definition.remove("native_task");"#,
                    r#"definition["native_task"] = "Fixture-Installed-v0";"#,
                )
            } else {
                (
                    r#"definition.remove("native_task"); definition.remove("controller_contract");"#,
                    r#"definition["native_task"] = "Fixture-Installed-v0"; definition["controller_contract"] = "controllers/fixture.rhai";"#,
                )
            };
            for (statements, compatible) in [
                (remove, !native_contract_required),
                (bind, native_contract_required),
            ] {
                let source = format!("let definition = {body}; {statements} definition");
                let (read, actual) = review_scenario(source.as_bytes())
                    .unwrap_or_else(|error| panic!("{control}: {error:#}"));
                assert_eq!(read.control.as_deref(), Some(control));
                assert_eq!(actual, compatible, "{control}: strict launch-format fact");
                assert_eq!(scenario_projection(source.as_bytes()).is_ok(), compatible);
                let read = serde_json::to_value(read).unwrap();
                if control == "virtual_tag" {
                    assert_eq!(read["participants"][0]["team"], "red");
                    assert_eq!(read["participants"][1]["team"], "blue");
                    assert_eq!(
                        read["participants"][1]["robot_asset"],
                        definition["participants"][1]["robot_asset"]
                    );
                } else {
                    assert_eq!(read["robot_asset"], definition["robot_asset"]);
                }
                if control == "train_velocity" {
                    assert_eq!(read["training"]["rel_standing_envs"], 0.20);
                    assert_eq!(read["training"]["wheel_vel_penalty_weight"], 0.0);
                }
                // A read-only reference projection cannot turn extra author fields into launch permission.
                let changed = format!(
                    "let definition = {body}; {statements} definition[\"unsupported_setting\"] = true; definition"
                );
                assert!(!review_scenario(changed.as_bytes()).unwrap().1);
                assert!(scenario_projection(changed.as_bytes()).is_err());
            }
        }
    }

    #[test]
    fn readable_rhai_definitions_do_not_require_or_invent_the_current_launch_contract() {
        let old = br#"let model = "library/models/urdf/robot.urdf"; #{
            control:"train_velocity", mission_package:"missions/training", robot_asset:model,
            seed:17,training:#{num_envs:4096,max_iterations:5000,rel_standing_envs:0.20}}"#;
        let (definition, compatible) = review_scenario(old).unwrap();
        assert!(!compatible);
        assert_eq!(
            definition.robot_asset.as_deref(),
            Some("library/models/urdf/robot.urdf")
        );
        assert!(parse_scenario(old).is_err());
        let current = std::str::from_utf8(old)
            .unwrap()
            .replace("seed:17", "native_task:\"Team-Installed-v0\",seed:17");
        assert!(review_scenario(current.as_bytes()).unwrap().1);
        let paired = br#"#{control:"virtual_tag",mission_package:"missions/tag",scene:"court.usda",
            participants:[#{team:"red",robot_asset:"library/red/urdf/red.urdf"},
                          #{team:"blue",robot_asset:"library/blue/urdf/blue.urdf"}]}"#;
        let (definition, compatible) = review_scenario(paired).unwrap();
        assert!(!compatible);
        assert_eq!(definition.participants[1].team, "blue");
        assert!(parse_scenario(paired).is_err());
        for bytes in [br#"import "/etc/host" as source; #{}"#.as_slice(),
            br#"#{control:"body_velocity",mission_package:"../private",robot_asset:"model.urdf"}"#,
            br#"#{control:"train_velocity",mission_package:"missions/training",robot_asset:"model.urdf",training:#{num_envs:true,max_iterations:2}}"#] {
            assert!(review_scenario(bytes).is_err());
        }
    }

    #[test]
    fn controller_contract_uses_exact_admitted_rhai_bytes_and_checkpoint_identity() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let path = "controller.rhai";
        let expected: Digest = "ab".repeat(32).try_into().unwrap();
        let body = format!(
            r#"let joint = "left_joint"; #{{
            native_task: "Team-Installed-v0", checkpoint_sha256: "{}", observation_count: 9,
            interface: #{{policy: [#{{name: "joint_pos", config: #{{joint_names: [joint]}}}}]}}
        }}"#,
            expected.as_str()
        );
        std::fs::write(root.join(path), &body).unwrap();
        let files = vec![InputFile {
            logical_path: path.into(),
            source: stage_test_source("ab", "cd", "/"),
            source_path: path.into(),
            address: "native-pinned-file".into(),
            sha256: digest(body.as_bytes()),
            size: body.len() as u64,
        }];
        let contract =
            read_controller_contract(root, &files, path, &expected, "Team-Installed-v0").unwrap();
        assert_eq!(
            contract.interface["policy"][0]["config"]["joint_names"][0],
            "left_joint"
        );
        assert_eq!(contract.observation_count, 9);
        assert!(
            read_controller_contract(root, &files, path, &expected, "Other-Installed-v0").is_err()
        );
        let other: Digest = "cd".repeat(32).try_into().unwrap();
        assert!(read_controller_contract(root, &files, path, &other, "Team-Installed-v0").is_err());
        assert!(read_controller_contract(root, &[], path, &expected, "Team-Installed-v0").is_err());
        std::fs::write(root.join(path), body.replace("left_joint", "other_joint")).unwrap();
        assert!(
            read_controller_contract(root, &files, path, &expected, "Team-Installed-v0").is_err()
        );
    }

    #[cfg(feature = "mission-fixtures")]
    #[test]
    fn controller_contract_real_producer_source_preserves_order_actor_and_checkpoint() {
        let path = std::path::PathBuf::from(std::env::var_os("VEOVEO_SIM_CONTROLLER_CONTRACT")
            .expect("set VEOVEO_SIM_CONTROLLER_CONTRACT to the frozen producer-derived Go2 Rhai companion"));
        let bytes = std::fs::read(path).unwrap();
        let value = crate::definition::evaluate(&bytes).unwrap();
        let contract: ControllerContract = axionomy_authoring::program::decode(&value).unwrap();
        assert_eq!(
            contract.checkpoint_sha256,
            "82962630f834b1dde33f0fd3e16827ec0469538aad939dfa36420bd5838f58c0"
        );
        assert_eq!(contract.interface["runner"]["actor"]["activation"], "elu");
        assert_eq!(
            contract.interface["runner"]["actor"]["obs_normalization"],
            false
        );
        assert_eq!(
            contract.interface["runner"]["actor"]["hidden_dims"],
            serde_json::json!([512, 256, 128])
        );
        let names = contract.interface["policy"]
            .as_array()
            .unwrap()
            .iter()
            .map(|term| term["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "base_ang_vel",
                "projected_gravity",
                "velocity_commands",
                "joint_pos",
                "joint_vel",
                "actions"
            ]
        );
        assert_eq!(contract.interface["physics_dt_ns"], 5_000_000);
        assert_eq!(contract.interface["policy_decimation"], 4);
        assert_eq!(contract.observation_count, 45);
    }

    #[test]
    fn controller_contract_source_is_confined_and_native_task_is_data_not_an_import() {
        let source = br#"#{control:"train_velocity", mission_package:"missions/training",
            native_task:"Team-Installed-v0", robot_asset:"library/model/urdf/model.urdf",
            seed:17, training:#{num_envs:1,max_iterations:2}}"#;
        assert!(parse_scenario(source).is_ok());
        for task in [
            "project.python:Environment",
            "../native",
            "https://native.invalid",
        ] {
            let changed = std::str::from_utf8(source)
                .unwrap()
                .replace("Team-Installed-v0", task);
            assert!(parse_scenario(changed.as_bytes()).is_err());
        }
        let missing = std::str::from_utf8(source)
            .unwrap()
            .replace("native_task:\"Team-Installed-v0\",", "");
        assert!(parse_scenario(missing.as_bytes()).is_err());
        assert!(crate::definition::evaluate(br#"import "../producer" as source; #{}"#).is_err());
    }

    #[test]
    fn unsupported_wheel_source_is_inspectable_but_refused_before_task_materialization() {
        let source = br#"#{control:"train_velocity", mission_package:"missions/training",
            robot_asset:"library/robots/unitree/go2w_description/urdf/go2w_description.urdf", native_task:"Fixture-Installed-v0",
            seed:17, training:#{num_envs:4096,max_iterations:2,rel_standing_envs:0.20,
                wheel_vel_penalty_weight:-0.01}}"#;
        let mut worker: crate::facts::WorkerIdentity = serde_json::from_value(serde_json::json!({
            "worker_revision_label":"a new-sounding label is not a capability",
            "worker_files_sha256":{"veoveo_runtime_sim/training.py":"ab".repeat(32)},
            "python":"3.12.12","packages":{},"isaaclab_revision":"ab".repeat(20),
            "robot_lab_revision":"cd".repeat(20),"confine_revision":"ef".repeat(20)
        }))
        .unwrap();
        let projection = scenario_projection(source).unwrap();
        assert_eq!(projection["training"]["wheel_vel_penalty_weight"], -0.01);
        assert_eq!(projection["training"]["rel_standing_envs"], 0.20);
        let selected = parse_scenario(source).unwrap();
        assert!(
            admit_training_features(&selected, &worker)
                .unwrap_err()
                .is::<UnsupportedTrainingSetting>()
        );
        let zero = std::str::from_utf8(source)
            .unwrap()
            .replace("weight:-0.01", "weight:0.0");
        assert!(
            admit_training_features(&parse_scenario(zero.as_bytes()).unwrap(), &worker).is_err()
        );
        let baseline = std::str::from_utf8(source)
            .unwrap()
            .replace(",\n                wheel_vel_penalty_weight:-0.01", "");
        admit_training_features(&parse_scenario(baseline.as_bytes()).unwrap(), &worker).unwrap();
        worker.worker_files_sha256.insert(
            "veoveo_runtime_sim/wheel_penalty.py".into(),
            "cd".repeat(32).try_into().unwrap(),
        );
        admit_training_features(&selected, &worker).unwrap();
        worker.worker_revision_label = "old label does not disable verified implementation".into();
        admit_training_features(&selected, &worker).unwrap();
    }

    #[test]
    fn shared_native_definition_projection_preserves_expression_settings_and_raw_identity() {
        let source = br#"
            let width = 2048 * 2;
            let updates = 25 * 200;
            #{ control: "train_velocity", mission_package: "missions/training",
               robot_asset: "library/robots/unitree/go2w_description/urdf/go2w_description.urdf", native_task:"Fixture-Installed-v0",
               seed: 17, training: #{num_envs: width, max_iterations: updates,
                   rel_standing_envs: 1.0 / 5.0, wheel_vel_penalty_weight: -1.0 / 100.0} }
        "#;
        let Scenario::TrainVelocity(execution) = parse_scenario(source).unwrap() else {
            panic!("training");
        };
        let inspection = scenario_projection(source).unwrap();
        assert_eq!(
            inspection["training"]["max_iterations"],
            execution.training.max_iterations
        );
        assert_eq!(inspection["training"]["num_envs"], 4096);
        assert_eq!(inspection["training"]["rel_standing_envs"], 0.20);
        assert_eq!(inspection["training"]["wheel_vel_penalty_weight"], -0.01);
        let temporary = std::str::from_utf8(source)
            .unwrap()
            .replace("25 * 200", "2");
        assert_eq!(
            scenario_projection(temporary.as_bytes()).unwrap()["training"]["max_iterations"],
            2
        );
        assert_ne!(digest(source), digest(temporary.as_bytes()));
        assert_ne!(
            digest(source),
            digest(&serde_json::to_vec(&inspection).unwrap())
        );
        assert!(
            parse_scenario(&serde_json::to_vec(&inspection).unwrap()).is_err(),
            "JSON is not an authored source fallback"
        );
        let mut zero = inspection.clone();
        zero["training"]["rel_standing_envs"] = 0.0.into();
        zero["training"]["wheel_vel_penalty_weight"] = 0.0.into();
        let projected = scenario_projection(&authored_fixture(&zero)).unwrap();
        assert_eq!(projected["training"]["rel_standing_envs"], 0.0);
        assert_eq!(projected["training"]["wheel_vel_penalty_weight"], 0.0);
        for field in ["num_envs", "max_iterations"] {
            let mut invalid = inspection.clone();
            invalid["training"][field] = true.into();
            assert!(parse_scenario(&authored_fixture(&invalid)).is_err());
        }
        assert!(crate::definition::authored_path("scenarios/train.rhai"));
        assert!(!crate::definition::authored_path("scenarios/train.json"));
    }

    #[test]
    fn authored_training_probability_remains_in_the_ordinary_selected_scenario() {
        let bytes = authored_fixture(&serde_json::json!({"control":"train_velocity",
            "mission_package":"missions/training","robot_asset":"library/robots/unitree/a1_description/urdf/a1.urdf", "native_task":"Fixture-Installed-v0",
            "seed":17,"training":{"num_envs":4096,"max_iterations":5000,"rel_standing_envs":0.20}}));
        let Scenario::TrainVelocity(selected) = parse_scenario(&bytes).unwrap() else {
            panic!("ordinary native training expected")
        };
        assert_eq!(selected.training.rel_standing_envs, Some(0.20));
        assert_eq!(
            (
                selected.seed,
                selected.training.num_envs,
                selected.training.max_iterations
            ),
            (17, 4096, 5000)
        );
        assert_eq!(selected.mission_package, "missions/training");
    }

    #[test]
    fn ordinary_wheel_penalty_source_keeps_native_budget_and_rejects_a_reward_map() {
        let source = serde_json::json!({"control":"train_velocity","mission_package":"missions/training","robot_asset":"library/robots/unitree/go2w_description/urdf/go2w_description.urdf", "native_task":"Fixture-Installed-v0","seed":17,"training":{"num_envs":4096,"max_iterations":5000,"rel_standing_envs":0.20,"wheel_vel_penalty_weight":-0.01}});
        let Scenario::TrainVelocity(selected) = parse_scenario(&authored_fixture(&source)).unwrap()
        else {
            panic!("ordinary native training expected")
        };
        assert_eq!(selected.training.wheel_vel_penalty_weight, Some(-0.01));
        assert_eq!(selected.training.rel_standing_envs, Some(0.20));
        assert_eq!(
            (
                selected.seed,
                selected.training.num_envs,
                selected.training.max_iterations
            ),
            (17, 4096, 5000)
        );
        let mut arbitrary = source;
        arbitrary["training"]["reward_map"] = serde_json::json!({"code":"custom"});
        assert!(parse_scenario(&authored_fixture(&arbitrary)).is_err());
    }

    fn stage_test_source(repository: &str, revision: &str, path: &str) -> SourceIdentity {
        SourceIdentity {
            repository: repository.repeat(16).try_into().unwrap(),
            revision: revision.repeat(32).try_into().unwrap(),
            path: path.into(),
        }
    }

    fn stage_test_entry(path: &str) -> Entry {
        Entry {
            path: path.into(),
            kind: Kind::File,
            address: Some("native-address".into()),
            size: Some(1),
        }
    }

    fn projected_test_files(count: usize) -> Vec<WantedFile> {
        (0..count)
            .rev()
            .map(|index| {
                let path = format!("models/{index:04}.dae");
                (
                    path.clone(),
                    stage_test_source("ab", "cd", "/"),
                    stage_test_entry(&path),
                )
            })
            .collect()
    }
    fn projected_test_file(wanted: WantedFile, size: usize) -> InputFile {
        InputFile {
            logical_path: wanted.0,
            source: wanted.1,
            source_path: wanted.2.path,
            address: wanted.2.address.unwrap(),
            sha256: digest(b"synthetic source fixture"),
            size: size as u64,
        }
    }

    #[tokio::test]
    async fn usd_definition_review_reads_roots_without_expensive_composed_dependencies() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let scenario = "scenarios/course.rhai";
        let mission = "missions/course";
        let model = "library/models/walker.usdc";
        let scene = "library/scenes/course.usda";
        let texture = "library/scenes/textures/large.png";
        let layer = "library/scenes/geometry/large.usdc";
        let model_bytes = 3 * 1024 * 1024;
        let wanted = [
            scenario,
            "missions/course/package.rhai",
            "missions/course/scripts/course.rhai",
            model,
            scene,
            texture,
            layer,
        ]
        .into_iter()
        .map(|path| {
            let mut entry = stage_test_entry(path);
            entry.size = Some(if path == model {
                model_bytes as u64
            } else if path == texture || path == layer {
                MAX_FILE_BYTES as u64
            } else {
                path.len() as u64
            });
            (path.to_owned(), stage_test_source("ab", "cd", "/"), entry)
        })
        .collect();
        let roots = vec![model.to_owned(), scene.to_owned()];
        let selected = browse_closure(wanted, scenario, mission, &[], &roots).unwrap();
        assert_eq!(selected.len(), 5);
        assert!(
            selected
                .iter()
                .all(|(path, _, _)| path != texture && path != layer)
        );

        let reads = AtomicUsize::new(0);
        let files = read_scenario_closure(selected, 0, |wanted| {
            assert!(wanted.0 != texture && wanted.0 != layer);
            reads.fetch_add(1, Ordering::SeqCst);
            async move {
                // Synthetic source bytes: the root is larger than the old URDF
                // limit; omitted texture/layer reads would fail this fixture.
                let bytes = if wanted.0 == model {
                    vec![17; model_bytes]
                } else {
                    wanted.0.as_bytes().to_vec()
                };
                let mut file = projected_test_file(wanted, bytes.len());
                file.sha256 = digest(&bytes);
                Ok((file, bytes.len()))
            }
        })
        .await
        .unwrap();
        assert_eq!(reads.load(Ordering::SeqCst), 5);
        let model_file = files
            .iter()
            .find(|file| file.logical_path == model)
            .unwrap();
        assert_eq!(model_file.size, model_bytes as u64);
        assert_eq!(model_file.sha256, digest(&vec![17; model_bytes]));
        assert_ne!(model_file.sha256.as_str(), model_file.address);
        assert!(model_bytes <= review_model_byte_limit(model));
        assert!(model_bytes > review_model_byte_limit("library/models/robot/urdf/robot.urdf"));
    }

    #[test]
    fn usd_review_roots_retain_native_file_bounds_and_urdf_keeps_its_existing_limit() {
        for path in ["model.usd", "model.USDA", "model.usdc"] {
            assert_eq!(review_model_byte_limit(path), MAX_FILE_BYTES);
        }
        for path in ["model.urdf", "model.urdf.usd.txt"] {
            assert_eq!(review_model_byte_limit(path), 2 * 1024 * 1024);
        }
    }

    struct ActiveProjectionRead(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for ActiveProjectionRead {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn materialization_test_body(wanted: WantedFile) -> (InputFile, Vec<u8>) {
        let bytes = wanted.0.as_bytes().to_vec();
        let mut file = projected_test_file(wanted, bytes.len());
        file.sha256 = digest(&bytes);
        (file, bytes)
    }

    fn materialization_test_source(count: usize) -> (Vec<WantedFile>, (InputFile, Vec<u8>)) {
        let path = "scenarios/fixture.rhai";
        let scenario = (
            path.to_owned(),
            stage_test_source("ab", "cd", "/"),
            stage_test_entry(path),
        );
        let mut wanted = projected_test_files(count);
        wanted.push(scenario.clone());
        (wanted, materialization_test_body(scenario))
    }

    #[tokio::test]
    async fn materialization_joins_four_reads_and_stages_the_exact_sorted_closure_once() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let (wanted, scenario) = materialization_test_source(8);
        let mut expected = wanted
            .iter()
            .cloned()
            .map(materialization_test_body)
            .collect::<Vec<_>>();
        expected.sort_by(|a, b| a.0.logical_path.cmp(&b.0.logical_path));
        let root = tempfile::tempdir().unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let peak = AtomicUsize::new(0);
        let barrier = tokio::sync::Barrier::new(4);
        let reads = AtomicUsize::new(0);
        let materialization =
            materialize_input_closure(wanted.clone(), scenario.clone(), root.path(), |wanted| {
                let active = Arc::clone(&active);
                let peak = &peak;
                let barrier = &barrier;
                let reads = &reads;
                async move {
                    assert_ne!(
                        wanted.0, "scenarios/fixture.rhai",
                        "cached scenario was refetched"
                    );
                    reads.fetch_add(1, Ordering::SeqCst);
                    let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                    let _live = ActiveProjectionRead(active);
                    peak.fetch_max(count, Ordering::SeqCst);
                    barrier.wait().await;
                    tokio::task::yield_now().await;
                    Ok(materialization_test_body(wanted))
                }
            });
        let (files, bytes) = tokio::time::timeout(Duration::from_secs(5), materialization)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peak.load(Ordering::SeqCst), 4);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(reads.load(Ordering::SeqCst), 8);
        assert_eq!(
            files,
            expected
                .iter()
                .map(|(file, _)| file.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            bytes,
            expected.iter().map(|(_, bytes)| bytes.len()).sum::<usize>()
        );
        for (file, bytes) in expected {
            let staged = tokio::fs::read(root.path().join(&file.logical_path))
                .await
                .unwrap();
            assert_eq!(staged, bytes);
            assert_eq!(digest(&staged), file.sha256);
        }
        // Another admission phase must perform its own reads and honor a current
        // caller refusal rather than reusing the first phase's materialization.
        let second = tempfile::tempdir().unwrap();
        let refused_reads = AtomicUsize::new(0);
        let refusal = materialize_input_closure(wanted, scenario, second.path(), |_wanted| {
            refused_reads.fetch_add(1, Ordering::SeqCst);
            async { Err(SourceUnavailable.into()) }
        })
        .await
        .unwrap_err();
        assert!(refusal.downcast_ref::<SourceUnavailable>().is_some());
        assert!(refused_reads.load(Ordering::SeqCst) > 0);
        assert!(!second.path().join("models").exists());
    }

    #[tokio::test]
    async fn materialization_checks_the_whole_batch_budget_before_any_disk_write() {
        let root = tempfile::tempdir().unwrap();
        let wanted = projected_test_files(2);
        let first = materialization_test_body(wanted[0].clone());
        let second = materialization_test_body(wanted[1].clone());
        let previous = MAX_INPUT_BYTES - first.1.len();
        let refused = stage_input_batch(
            root.path(),
            previous,
            [Some(first), Some(second), None, None],
        )
        .await;
        assert!(refused.is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
        let mut wrong_size = materialization_test_body(wanted[0].clone());
        wrong_size.0.size += 1;
        assert!(
            stage_input_batch(root.path(), 0, [Some(wrong_size), None, None, None])
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn materialization_cancellation_drops_all_reads_and_leaves_staging_with_its_owner() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let (wanted, scenario) = materialization_test_source(8);
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().to_owned();
        let active = Arc::new(AtomicUsize::new(0));
        let started = AtomicUsize::new(0);
        let all_started = tokio::sync::Notify::new();
        let mut materialization = Box::pin(materialize_input_closure(
            wanted,
            scenario,
            root.path(),
            |_wanted| {
                let active = Arc::clone(&active);
                let started = &started;
                let all_started = &all_started;
                async move {
                    active.fetch_add(1, Ordering::SeqCst);
                    let _live = ActiveProjectionRead(active);
                    if started.fetch_add(1, Ordering::SeqCst) + 1 == 4 {
                        all_started.notify_one();
                    }
                    std::future::pending::<Result<(InputFile, Vec<u8>)>>().await
                }
            },
        ));
        tokio::time::timeout(Duration::from_secs(1), async {
            tokio::select! {
                result = &mut materialization => panic!("pending source read ended: {result:?}"),
                () = all_started.notified() => {},
            }
        })
        .await
        .unwrap();
        drop(materialization);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(started.load(Ordering::SeqCst), 4);
        assert!(root.path().join("scenarios/fixture.rhai").is_file());
        assert!(!root.path().join("models").exists());
        drop(root);
        assert!(!root_path.exists());
    }

    #[tokio::test]
    async fn selected_closure_joins_four_reads_and_keeps_deterministic_native_bindings() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let active = Arc::new(AtomicUsize::new(0));
        let peak = AtomicUsize::new(0);
        let barrier = tokio::sync::Barrier::new(4);
        let seen = std::sync::Mutex::new(Vec::new());
        let read = read_scenario_closure(projected_test_files(8), 1, |wanted| {
            let active = Arc::clone(&active);
            let peak = &peak;
            let barrier = &barrier;
            let seen = &seen;
            async move {
                let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                let _live = ActiveProjectionRead(active);
                peak.fetch_max(count, Ordering::SeqCst);
                barrier.wait().await;
                tokio::task::yield_now().await;
                seen.lock().unwrap().push((
                    wanted.0.clone(),
                    wanted.1.clone(),
                    wanted.2.path.clone(),
                ));
                Ok((projected_test_file(wanted, 1), 1))
            }
        });
        let files = tokio::time::timeout(Duration::from_secs(1), read)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(peak.load(Ordering::SeqCst), 4);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(seen.lock().unwrap().len(), 8);
        assert!(
            files
                .windows(2)
                .all(|pair| pair[0].logical_path < pair[1].logical_path)
        );
        for file in files {
            assert_eq!(file.source, stage_test_source("ab", "cd", "/"));
            assert_eq!(file.logical_path, file.source_path);
            assert_eq!(file.address, "native-address");
        }
    }

    #[tokio::test]
    async fn selected_closure_denial_drops_joined_reads_and_never_starts_later_groups() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let active = Arc::new(AtomicUsize::new(0));
        let started = AtomicUsize::new(0);
        let failure = read_scenario_closure(projected_test_files(8), 0, |wanted| {
            let active = Arc::clone(&active);
            let started = &started;
            async move {
                active.fetch_add(1, Ordering::SeqCst);
                let _live = ActiveProjectionRead(active);
                started.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                if wanted.0 == "models/0007.dae" {
                    return Err(SourceUnavailable.into());
                }
                std::future::pending::<Result<(InputFile, usize)>>().await
            }
        })
        .await
        .unwrap_err();
        assert!(failure.downcast_ref::<SourceUnavailable>().is_some());
        assert_eq!(started.load(Ordering::SeqCst), 4);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn selected_closure_outer_deadline_cancels_all_live_reads_without_background_work() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let active = Arc::new(AtomicUsize::new(0));
        let started = AtomicUsize::new(0);
        let read = read_scenario_closure(projected_test_files(8), 0, |_wanted| {
            let active = Arc::clone(&active);
            let started = &started;
            async move {
                active.fetch_add(1, Ordering::SeqCst);
                let _live = ActiveProjectionRead(active);
                started.fetch_add(1, Ordering::SeqCst);
                std::future::pending::<Result<(InputFile, usize)>>().await
            }
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(20), read)
                .await
                .is_err()
        );
        assert_eq!(started.load(Ordering::SeqCst), 4);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn selected_closure_preserves_file_aggregate_limits_and_current_caller_refusal() {
        let oversize = read_scenario_closure(projected_test_files(1), 0, |wanted| async move {
            let size = MAX_FILE_BYTES + 1;
            Ok((projected_test_file(wanted, size), size))
        })
        .await;
        assert!(oversize.is_err());
        let aggregate = read_scenario_closure(projected_test_files(8), 1, |wanted| async move {
            Ok((projected_test_file(wanted, MAX_FILE_BYTES), MAX_FILE_BYTES))
        })
        .await;
        assert!(aggregate.is_err());
        let good = read_scenario_closure(projected_test_files(1), 0, |wanted| async move {
            Ok((projected_test_file(wanted, 1), 1))
        })
        .await
        .unwrap();
        assert_eq!(good.len(), 1);
        // A second caller operation performs its own read and cannot reuse the
        // first operation's result when that caller is refused.
        let refused = read_scenario_closure(projected_test_files(1), 0, |_wanted| async move {
            Err(SourceUnavailable.into())
        })
        .await
        .unwrap_err();
        assert!(refused.downcast_ref::<SourceUnavailable>().is_some());
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let oversized_inventory =
            read_scenario_closure(projected_test_files(MAX_FILES + 1), 0, |wanted| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move { Ok((projected_test_file(wanted, 1), 1)) }
            })
            .await;
        assert!(oversized_inventory.is_err());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    fn stage_test_report(
        project: &SourceIdentity,
        scene: &str,
        layers: &[&str],
        missing: &[&str],
    ) -> veoveo_mcp_usd::contract::StageReport {
        serde_json::from_value(serde_json::json!({
            "format":veoveo_mcp_usd::contract::STAGE_FORMAT,
            "repository":project.repository.as_str(),"branch":format!("@{}",project.revision.as_str()),"path":scene,
            "address":"native-address","layers":layers,"missing":missing,"bytes":5,
            "prims":1,"types":[],"cameras":[],"variantSets":[],"payloads":[],"truncated":false,
            "startTimeCode":0.0,"endTimeCode":0.0,"timeCodesPerSecond":24.0
        })).unwrap()
    }

    #[tokio::test]
    async fn idempotent_source_retry_is_one_503_only_and_keeps_the_outer_deadline() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let (status, value) = retry_unavailable(
            || async {
                let attempt = calls.fetch_add(1, Ordering::SeqCst);
                Ok((
                    if attempt == 0 {
                        reqwest::StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        reqwest::StatusCode::OK
                    },
                    "same pinned bytes",
                ))
            },
            ReadPhase::File,
        )
        .await
        .unwrap();
        assert_eq!(status, reqwest::StatusCode::OK);
        assert_eq!(value, "same pinned bytes");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        for status in [
            reqwest::StatusCode::FORBIDDEN,
            reqwest::StatusCode::NOT_FOUND,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        ] {
            calls.store(0, Ordering::SeqCst);
            let (actual, ()) = retry_unavailable(
                || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok((status, ()))
                },
                ReadPhase::File,
            )
            .await
            .unwrap();
            assert_eq!(actual, status);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        calls.store(0, Ordering::SeqCst);
        let (status, ()) = retry_unavailable(
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok((reqwest::StatusCode::SERVICE_UNAVAILABLE, ()))
            },
            ReadPhase::File,
        )
        .await
        .unwrap();
        assert_eq!(status, reqwest::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        calls.store(0, Ordering::SeqCst);
        let failed = retry_unavailable::<(), _, _>(
            || async {
                calls.fetch_add(1, Ordering::SeqCst);
                anyhow::bail!("credential or transport unavailable")
            },
            ReadPhase::File,
        )
        .await;
        assert!(failed.is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let bounded = tokio::time::timeout(
            Duration::from_millis(5),
            retry_unavailable(
                || async {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    Ok((reqwest::StatusCode::SERVICE_UNAVAILABLE, ()))
                },
                ReadPhase::File,
            ),
        )
        .await;
        assert!(bounded.is_err());
    }

    #[test]
    fn native_five_layer_plan_preserves_each_real_source_and_ignores_private_siblings() {
        let project = stage_test_source("ab", "cd", "/");
        let library = stage_test_source("ef", "12", "/");
        let overlay = stage_test_source("34", "56", "court");
        let scene = "OpenCourtTeam.usda";
        let report = stage_test_report(
            &project,
            scene,
            &[
                scene,
                "OpenCourt.usda",
                "library/OpenCourt/OpenCourt.usda",
                "team-layer/court.usda",
                "team-layer/marks.usda",
            ],
            &[],
        );
        let paths =
            stage_dependency_paths(&report, &project, scene, &stage_test_entry(scene)).unwrap();
        let mut wanted = vec![
            (scene.into(), project.clone(), stage_test_entry(scene)),
            (
                "OpenCourt.usda".into(),
                project.clone(),
                stage_test_entry("OpenCourt.usda"),
            ),
            (
                "library/OpenCourt/OpenCourt.usda".into(),
                library,
                stage_test_entry("OpenCourt/OpenCourt.usda"),
            ),
        ];
        let mounts = vec![
            "library".into(),
            "team-layer".into(),
            "private-sibling".into(),
            "upstream-mission".into(),
        ];
        let tree = Tree {
            entries: vec![
                stage_test_entry("court/court.usda"),
                stage_test_entry("court/marks.usda"),
            ],
        };
        let mut required_mounts = std::collections::BTreeSet::new();
        for path in paths {
            if wanted.iter().any(|(logical, _, _)| logical == &path) {
                continue;
            }
            let (mount, relative) = layer_mount(&mounts, &path).unwrap();
            required_mounts.insert(mount.to_owned());
            let file = mounted_stage_file(&path, relative, &overlay, &tree).unwrap();
            merge_stage_inputs(&mut wanted, vec![file]).unwrap();
        }
        assert_eq!(
            required_mounts,
            std::collections::BTreeSet::from(["team-layer".to_owned()])
        );
        assert_eq!(wanted.len(), 5);
        assert_eq!(
            wanted
                .iter()
                .find(|(path, _, _)| path == "team-layer/marks.usda")
                .unwrap()
                .2
                .path,
            "court/marks.usda"
        );
        assert_eq!(
            wanted
                .iter()
                .filter(|(_, source, _)| source == &overlay)
                .count(),
            2
        );
        // The public root does not declare either private sibling as a dependency.
        let public = stage_test_report(
            &project,
            "OpenCourt.usda",
            &["OpenCourt.usda", "library/OpenCourt/OpenCourt.usda"],
            &[],
        );
        assert!(
            stage_dependency_paths(
                &public,
                &project,
                "OpenCourt.usda",
                &stage_test_entry("OpenCourt.usda")
            )
            .unwrap()
            .iter()
            .all(|path| wanted.iter().any(|(known, _, _)| known == path))
        );
    }

    #[test]
    fn native_inspection_omissions_preserve_texture_reads_but_never_accept_missing_layers() {
        let project = stage_test_source("ab", "cd", "/");
        let mut report = stage_test_report(
            &project,
            "scene.usda",
            &["scene.usda"],
            &["team-layer/paint.png"],
        );
        let root = stage_test_entry("scene.usda");
        assert_eq!(
            stage_dependency_paths(&report, &project, "scene.usda", &root).unwrap(),
            ["scene.usda", "team-layer/paint.png"]
        );
        let overlay = stage_test_source("ef", "12", "/");
        assert!(
            mounted_stage_file(
                "team-layer/paint.png",
                "paint.png",
                &overlay,
                &Tree { entries: vec![] }
            )
            .is_err()
        );
        assert!(
            mounted_stage_file(
                "team-layer/paint.png",
                "paint.png",
                &overlay,
                &Tree {
                    entries: vec![stage_test_entry("paint.png")]
                }
            )
            .is_ok()
        );
        for missing in [
            "team-layer/missing.usda",
            "team-layer/missing.USDC",
            "../outside.png",
        ] {
            report.missing = vec![missing.into()];
            assert!(stage_dependency_paths(&report, &project, "scene.usda", &root).is_err());
        }
        report.missing = vec!["team-layer/restricted.usda".into()];
        assert!(
            stage_dependency_paths(&report, &project, "scene.usda", &root)
                .unwrap_err()
                .is::<UnadmittedInput>()
        );
        report.missing.clear();
        report.truncated = true;
        assert!(stage_dependency_paths(&report, &project, "scene.usda", &root).is_err());
        report.truncated = false;
        report.address = "changed-native-address".into();
        assert!(stage_dependency_paths(&report, &project, "scene.usda", &root).is_err());
    }

    #[test]
    fn execution_uses_existing_file_bound_rather_than_optional_discovery_limit() {
        let project = stage_test_source("ab", "cd", "/");
        let mut report = stage_test_report(&project, "scene.usda", &["scene.usda"], &[]);
        report
            .layers
            .extend((0..65).map(|index| format!("layers/{index}.usda")));
        assert_eq!(
            stage_dependency_paths(
                &report,
                &project,
                "scene.usda",
                &stage_test_entry("scene.usda")
            )
            .unwrap()
            .len(),
            66
        );
        report
            .layers
            .extend((65..MAX_FILES).map(|index| format!("layers/{index}.usda")));
        assert!(
            stage_dependency_paths(
                &report,
                &project,
                "scene.usda",
                &stage_test_entry("scene.usda")
            )
            .is_err()
        );
    }

    #[test]
    fn stage_refusal_is_private_and_service_outage_keeps_a_distinct_diagnostic_class() {
        use veoveo_hub_sdk::client::CallError;
        let refusal = stage_inspection_error(CallError::Tool {
            message: "private URL and target title".into(),
        });
        assert!(refusal.is::<SourceUnavailable>());
        assert!(!format!("{refusal:#}").contains("private"));
        let outage = stage_inspection_error(CallError::Transport("private URL".into()));
        assert!(!outage.is::<SourceUnavailable>());
        assert!(!format!("{outage:#}").contains("private"));
    }

    #[test]
    fn native_mount_mapping_refuses_prefix_collisions_nested_links_and_unadmitted_files() {
        let mounts = vec!["team-layer".into(), "upstream-mission".into()];
        for path in [
            "team-layer-copy/a.usda",
            "private/a.usda",
            "team-layer/../a.usda",
            "team-layer//a.usda",
        ] {
            assert!(layer_mount(&mounts, path).is_err());
        }
        let source = stage_test_source("ab", "cd", "/");
        let tree = Tree {
            entries: vec![Entry {
                kind: Kind::Link,
                ..stage_test_entry("nested")
            }],
        };
        assert!(
            mounted_stage_file("team-layer/nested/a.usda", "nested/a.usda", &source, &tree)
                .is_err()
        );
        let mut original = vec![(
            "team-layer/a.usda".into(),
            source.clone(),
            stage_test_entry("a.usda"),
        )];
        let changed = stage_test_source("ab", "ef", "/");
        assert!(
            merge_stage_inputs(
                &mut original,
                vec![(
                    "team-layer/a.usda".into(),
                    changed,
                    stage_test_entry("a.usda")
                )]
            )
            .is_err()
        );
        assert_eq!(
            check_read_status(reqwest::StatusCode::FORBIDDEN)
                .unwrap_err()
                .downcast_ref::<SourceUnavailable>()
                .unwrap()
                .to_string(),
            SourceUnavailable.to_string()
        );
    }

    #[tokio::test]
    async fn materialized_absolute_participant_checkpoints_share_the_ordinary_bounded_verifier() {
        // Real production directory layout with synthetic file bytes. No physics
        // or Artifact inference is represented by this filesystem regression.
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("worker/inputs/project");
        tokio::fs::create_dir_all(root.join(".runtime"))
            .await
            .unwrap();
        let bytes = b"bounded synthetic checkpoint";
        let expected = digest(bytes);
        let size = bytes.len() as u64;
        let red = root.join(".runtime/red-controller.pt");
        let blue = root.join(".runtime/blue-controller.pt");
        let ordinary = root.join(".runtime/controller.pt");
        for path in [&red, &blue, &ordinary] {
            tokio::fs::write(path, bytes).await.unwrap();
        }
        let source: SourceIdentity = serde_json::from_value(
            serde_json::json!({"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"/"}),
        )
        .unwrap();
        let inputs = Inputs {
            project: source.clone(),
            library: source,
            controller_size: size,
            files: vec![],
        };
        for _phase in ["before launch", "after confirmed leader reap"] {
            verify_files(&root, &inputs, &ordinary, &expected)
                .await
                .unwrap();
            for path in [&red, &blue] {
                verify_checkpoint(&root, path, size, &expected)
                    .await
                    .unwrap();
            }
        }
        let outside = temporary.path().join("foreign-controller.pt");
        tokio::fs::write(&outside, bytes).await.unwrap();
        assert!(
            verify_checkpoint(&root, &outside, size, &expected)
                .await
                .is_err()
        );
        assert!(
            verify_checkpoint(&root, &blue, size + 1, &expected)
                .await
                .is_err()
        );
        assert!(
            verify_checkpoint(&root, &blue, MAX_CHECKPOINT_BYTES + 1, &expected)
                .await
                .is_err()
        );
        tokio::fs::write(&blue, vec![b'x'; bytes.len()])
            .await
            .unwrap();
        assert!(
            verify_checkpoint(&root, &blue, size, &expected)
                .await
                .is_err()
        );
        verify_checkpoint(&root, &red, size, &expected)
            .await
            .unwrap();
        #[cfg(unix)]
        {
            tokio::fs::rename(root.join(".runtime"), root.join(".runtime-original"))
                .await
                .unwrap();
            std::os::unix::fs::symlink(root.join(".runtime-original"), root.join(".runtime"))
                .unwrap();
            assert!(
                verify_checkpoint(&root, &red, size, &expected)
                    .await
                    .is_err()
            );
            assert!(
                verify_files(&root, &inputs, &ordinary, &expected)
                    .await
                    .is_err()
            );
        }
    }

    fn training_inventory() -> (Vec<WantedFile>, TrainingScenario) {
        // Synthetic admitted metadata, not real Lore grants or GPU loading.
        let source: SourceIdentity = serde_json::from_value(
            serde_json::json!({"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"/"}),
        )
        .unwrap();
        let paths = [
            "scenarios/train-go2w.rhai",
            "scenarios/train-go2.rhai",
            "missions/training/package.rhai",
            "missions/training/scripts/training.rhai",
            "missions/training/tests/check.rhai",
            "missions/training/lib/helper.rhai",
            "missions/locomotion/package.rhai",
            "missions/locomotion/scripts/locomotion.rhai",
            "missions/training-extra/package.rhai",
            "library/robots/unitree/go2w_description/urdf/go2w.urdf",
            "library/robots/unitree/go2w_description/meshes/chassis.dae",
            "library/robots/unitree/go2w_description/meshes/texture.png",
            "library/robots/unitree/go2w_description/package.xml",
            "library/robots/unitree/go2w_description/SOURCE.json",
            "library/robots/unitree/go2w_description/LICENSE",
            "library/robots/unitree/go2_description/urdf/go2.urdf",
            "library/robots/unitree/go2_description/meshes/chassis.dae",
            "library/robots/unitree/go2w_description-extra/urdf/go2w.urdf",
        ];
        let wanted = paths
            .into_iter()
            .map(|path| {
                let mut file_source = source.clone();
                if path.starts_with("library/") {
                    file_source.repository = "ef".repeat(16).try_into().unwrap();
                }
                (
                    path.into(),
                    file_source,
                    Entry {
                        path: path.strip_prefix("library/").unwrap_or(path).into(),
                        kind: Kind::File,
                        size: Some(1),
                        address: Some("synthetic-address".into()),
                    },
                )
            })
            .collect();
        let Scenario::TrainVelocity(training)=parse_scenario(br#"#{"control": "train_velocity", "robot_asset": "library/robots/unitree/go2w_description/urdf/go2w.urdf", "native_task":"Fixture-Installed-v0", "mission_package": "missions/training", "seed": 17, "training": #{"num_envs": 256, "max_iterations": 25}}"#).unwrap() else {panic!("training fixture")};
        (wanted, training)
    }

    #[test]
    fn browsing_projects_preserves_selected_package_boundaries_and_never_follows_ancestry() {
        let (wanted, _) = training_inventory();
        let package = "library/robots/unitree/go2w_description".to_owned();
        let selected = browse_closure(
            wanted,
            "scenarios/train-go2w.rhai",
            "missions/training",
            &[package],
            &[],
        )
        .unwrap();
        assert_eq!(selected.len(), 11);
        assert!(selected.iter().all(|(path, _, _)| !path.contains("-extra")
            && !path.starts_with("upstream-mission/")
            && !path.contains("go2_description")));
        let (wanted, _) = training_inventory();
        assert!(
            browse_closure(
                wanted,
                "scenarios/train-go2w.rhai",
                "upstream-mission",
                &[],
                &[]
            )
            .unwrap_err()
            .is::<UnadmittedInput>()
        );
    }

    #[test]
    fn browsing_training_reads_no_usd_and_scene_projection_ignores_unrelated_oversized_stages() {
        let build = || {
            let (mut wanted, _) = training_inventory();
            let source = wanted[0].1.clone();
            for (path, size) in [
                ("open-court.usda", 1),
                ("library/OpenCourt/OpenCourt.usda", 1),
                ("library/gallery/unrelated.usdc", u64::MAX),
                (
                    "library/robots/unitree/go2w_description/unused.usda",
                    u64::MAX,
                ),
            ] {
                wanted.push((
                    path.into(),
                    source.clone(),
                    Entry {
                        path: path.into(),
                        kind: Kind::File,
                        size: Some(size),
                        address: Some("synthetic-address".into()),
                    },
                ));
            }
            wanted
        };
        let packages = vec!["library/robots/unitree/go2w_description".to_owned()];
        let training = browse_closure(
            build(),
            "scenarios/train-go2w.rhai",
            "missions/training",
            &packages,
            &[],
        )
        .unwrap();
        assert!(
            training
                .iter()
                .all(|(path, _, _)| !path.ends_with(".usda") && !path.ends_with(".usdc"))
        );
        let scene = browse_closure(
            build(),
            "scenarios/train-go2w.rhai",
            "missions/training",
            &packages,
            &[
                "open-court.usda".into(),
                "library/OpenCourt/OpenCourt.usda".into(),
            ],
        )
        .unwrap();
        assert_eq!(scene.len(), training.len() + 2);
        assert!(
            scene
                .iter()
                .all(|(_, _, entry)| entry.size != Some(u64::MAX))
        );
    }

    #[test]
    fn training_selects_complete_packages_not_prefix_siblings_in_deterministic_order() {
        let (wanted, training) = training_inventory();
        let selected = training_closure(wanted, "scenarios/train-go2w.rhai", &training).unwrap();
        assert_eq!(selected.len(), 11);
        for suffix in [
            "/SOURCE.json",
            "/LICENSE",
            "/tests/check.rhai",
            "/meshes/texture.png",
        ] {
            assert!(selected.iter().any(|(path, _, _)| path.ends_with(suffix)));
        }
        assert!(selected.iter().all(|(path, _, _)| !path.contains("-extra")
            && !path.contains("/go2_description/")
            && !path.contains("locomotion")
            && path != "scenarios/train-go2.rhai"));
        let (mut reversed, training) = training_inventory();
        reversed.reverse();
        let again = training_closure(reversed, "scenarios/train-go2w.rhai", &training).unwrap();
        let identities = |rows: Vec<WantedFile>| {
            rows.into_iter()
                .map(|(path, source, entry)| (path, source, entry.path, entry.address, entry.size))
                .collect::<Vec<_>>()
        };
        assert_eq!(identities(selected), identities(again));
    }

    #[test]
    fn training_preserves_native_case_insensitive_urdf_extension_eligibility() {
        for extension in ["URDF", "UrDf"] {
            let (mut wanted, mut training) = training_inventory();
            let original = training.robot_asset.clone();
            training.robot_asset =
                training.robot_asset.trim_end_matches("urdf").to_owned() + extension;
            for (path, _, entry) in &mut wanted {
                if path == &original {
                    *path = training.robot_asset.clone();
                    entry.path = entry.path.trim_end_matches("urdf").to_owned() + extension;
                }
            }
            let selected =
                training_closure(wanted, "scenarios/train-go2w.rhai", &training).unwrap();
            let model = selected
                .iter()
                .find(|(path, _, _)| path == &training.robot_asset)
                .unwrap();
            assert_eq!(model.2.address.as_deref(), Some("synthetic-address"));
            assert!(model.2.path.ends_with(extension));
        }
    }

    #[test]
    fn training_uses_logical_mount_membership_and_retains_native_root_package_paths() {
        let (mut wanted, training) = training_inventory();
        for (logical, source, entry) in &mut wanted {
            if let Some(relative) = logical.strip_prefix("library/robots/unitree/go2w_description/")
            {
                entry.path = relative.into();
                source.path = "/".into();
            }
        }
        let selected = training_closure(wanted, "scenarios/train-go2w.rhai", &training).unwrap();
        let model = selected
            .iter()
            .find(|(path, _, _)| path == &training.robot_asset)
            .unwrap();
        assert_eq!(model.2.path, "urdf/go2w.urdf");
        assert_eq!(model.1.path, "/");
        assert!(
            selected
                .iter()
                .any(|(_, _, entry)| entry.path == "meshes/texture.png")
        );
    }

    #[test]
    fn missing_required_or_unadmitted_training_paths_cannot_select_a_nearby_package() {
        let (mut wanted, training) = training_inventory();
        wanted.retain(|(path, _, _)| path != &training.robot_asset);
        assert!(
            training_closure(wanted, "scenarios/train-go2w.rhai", &training)
                .unwrap_err()
                .is::<UnadmittedInput>()
        );
        let (wanted, mut training) = training_inventory();
        training.mission_package = "upstream-mission/missions/training".into();
        assert!(
            training_closure(wanted, "scenarios/train-go2w.rhai", &training)
                .unwrap_err()
                .is::<UnadmittedInput>()
        );
        let (wanted, training) = training_inventory();
        assert!(training_closure(wanted, "scenarios/missing.rhai", &training).is_err());
        let (wanted, mut training) = training_inventory();
        training.robot_asset =
            "library/robots/unitree/go2w_description/../go2_description/urdf/go2.urdf".into();
        assert!(training_closure(wanted, "scenarios/train-go2w.rhai", &training).is_err());
    }

    #[tokio::test]
    async fn selected_inputs_retain_actual_chassis_and_no_project_scene_for_native_training() {
        use super::*;
        let root = tempfile::tempdir().unwrap();
        let make_file = |path: &str| InputFile {
            logical_path: path.into(),
            source: SourceIdentity {
                repository: "ab".repeat(16).try_into().unwrap(),
                revision: "cd".repeat(32).try_into().unwrap(),
                path: "/".into(),
            },
            source_path: path.strip_prefix("library/").unwrap_or(path).into(),
            address: "address".into(),
            sha256: "ef".repeat(32).try_into().unwrap(),
            size: 1,
        };
        let files = vec![
            make_file("scenarios/train-a1.rhai"),
            make_file("missions/training/package.rhai"),
            make_file("library/robots/vendor/a1/urdf/a1.urdf"),
            make_file("library/robots/vendor/a1/meshes/base.dae"),
            make_file("library/robots/vendor/go2/urdf/go2.urdf"),
        ];
        let scenario = parse_scenario(br#"#{"control": "train_velocity", "robot_asset": "library/robots/vendor/a1/urdf/a1.urdf", "native_task":"Fixture-Installed-v0", "mission_package": "missions/training", "seed": 17, "training": #{"num_envs": 256, "max_iterations": 25}}"#).unwrap();
        let selected = selected_inputs(root.path(), &files, "scenarios/train-a1.rhai", &scenario)
            .await
            .unwrap();
        assert_eq!(selected.robot.as_ref().unwrap().name, "a1.urdf");
        assert_eq!(selected.robot.as_ref().unwrap().asset, files[2]);
        assert_eq!(selected.robot.as_ref().unwrap().package_files, files[2..4]);
        assert!(selected.scene.is_none());
        assert!(selected.robot.as_ref().unwrap().source_manifest.is_none());
        assert_eq!(selected.mission, files[1]);
        assert_eq!(selected.scenario, files[0]);
        assert!(
            selected_inputs(
                root.path(),
                &files,
                "upstream-mission/scenarios/run.rhai",
                &scenario
            )
            .await
            .is_err()
        );
        let serialized = serde_json::to_value(&selected).unwrap();
        assert_eq!(
            serialized["robot"]["asset"]["sha256"],
            files[2].sha256.as_str()
        );
        assert!(serialized["robot"].get("packageFiles").is_some());
    }

    #[test]
    fn project_ancestry_mount_is_not_an_executable_input_or_parent_file_source() {
        let entry = |path: &str, kind| super::Entry {
            path: path.into(),
            kind,
            size: None,
            address: None,
        };
        let planned = super::project_files(vec![
            entry("library", super::Kind::Link),
            entry("upstream-mission", super::Kind::Link),
            entry("scenarios/tag-open-court.rhai", super::Kind::File),
            entry("missions/tag/package.rhai", super::Kind::File),
        ])
        .unwrap();
        assert_eq!(
            planned
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            ["scenarios/tag-open-court.rhai", "missions/tag/package.rhai"]
        );
        assert!(
            super::project_files(vec![
                entry("upstream-mission", super::Kind::Link),
                entry("upstream-mission/scripts/tag.rhai", super::Kind::File)
            ])
            .is_err()
        );
        let denied = super::check_read_status(reqwest::StatusCode::FORBIDDEN).unwrap_err();
        assert!(
            denied.is::<super::SourceUnavailable>(),
            "required library denial never admits a different mount"
        );
    }
    #[test]
    fn selected_paths_must_be_in_the_admitted_project_or_authorized_library() {
        let root = std::path::Path::new("/private/inputs");
        let source = super::SourceIdentity {
            repository: "ab".repeat(16).try_into().unwrap(),
            revision: "cd".repeat(32).try_into().unwrap(),
            path: "/".into(),
        };
        let files: Vec<_> = [
            "scenarios/tag-open-court.rhai",
            "missions/tag/package.rhai",
            "library/OpenCourt/OpenCourt.usda",
        ]
        .into_iter()
        .map(|path| super::InputFile {
            logical_path: path.into(),
            source: source.clone(),
            source_path: path.into(),
            address: "fixture-address".into(),
            sha256: "ef".repeat(32).try_into().unwrap(),
            size: 1,
        })
        .collect();
        assert!(super::selected_file(root, &files, "library/OpenCourt/OpenCourt.usda").is_ok());
        assert!(super::selected_package(root, &files, "missions/tag").is_ok());
        for path in [
            "upstream-mission/scenarios/run.rhai",
            "upstream-mission/scene.usda",
            "upstream-mission/robot.urdf",
        ] {
            assert!(
                super::selected_file(root, &files, path)
                    .unwrap_err()
                    .is::<super::UnadmittedInput>()
            );
        }
        assert!(
            super::selected_package(root, &files, "upstream-mission")
                .unwrap_err()
                .is::<super::UnadmittedInput>()
        );
    }

    #[test]
    fn native_training_definition_has_no_fabricated_scene_or_controller_fields() {
        let bytes=br#"#{"control": "train_velocity", "mission_package": "missions/training", "robot_asset": "library/robots/unitree/a1_description/urdf/a1.urdf", "native_task":"Fixture-Installed-v0", "seed": 17, "training": #{"num_envs": 256, "max_iterations": 25}}"#;
        let super::Scenario::TrainVelocity(definition) = super::parse_scenario(bytes).unwrap()
        else {
            panic!("wrong capability")
        };
        assert_eq!(definition.training.num_envs, 256);
        assert_eq!(definition.training.max_iterations, 25);
        let mut value = super::scenario_projection(bytes).unwrap();
        value["arbitrary_python"] = "untrusted()".into();
        assert!(super::parse_scenario(&authored_fixture(&value)).is_err());
    }
    #[test]
    fn exact_revision_selectors_never_fall_back_or_accept_a_different_tree() {
        let signature = "ab".repeat(32);
        let pin = super::selector_pin(&format!("@{signature}"))
            .unwrap()
            .unwrap();
        assert!(super::selector_pin("@not-a-signature").is_err());
        assert!(super::selector_pin(&format!("@{}", "z".repeat(64))).is_err());
        assert!(super::selector_pin("feature/warehouse").unwrap().is_none());
        assert!(super::check_pin(Some(&pin), &pin).is_ok());
        let other = "cd".repeat(32).try_into().unwrap();
        assert!(super::check_pin(Some(&pin), &other).is_err());
    }
    #[test]
    fn source_paths_do_not_escape_or_alias_input_names() {
        for path in [
            "../secret",
            "/etc/passwd",
            "a/../b",
            "a\\b",
            "",
            "./scene.usda",
            "a//b",
            "a/./b",
            "a/",
        ] {
            assert!(super::safe_relative(path).is_err(), "{path}");
        }
        assert!(super::safe_relative("library/robots/go2.urdf").is_ok());
    }
}
