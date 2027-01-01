//! Hosted run contract. Source and execution identities remain distinct.
pub mod actions;
pub mod assembly;
pub mod evidence;
pub mod ground;
pub mod live;
pub mod metric;
pub mod publication;
pub mod replay;
pub mod script;
pub mod vehicle;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use veoveo_hub_sdk::{
    calls::ProviderContract,
    registration::{Access, PermissionDefinition, Risk},
};
use veoveo_mcp_artifact::contract::ArtifactId;
use veoveo_types::{PermissionName, ResourceUri, ServerSlug, Vocabulary};

macro_rules! hex_identity {
    ($name:ident, $length:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);
        impl TryFrom<String> for $name {
            type Error = &'static str;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                if value.len() != $length
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err("expected a canonical lowercase hexadecimal identity");
                }
                Ok(Self(value))
            }
        }
        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}
hex_identity!(RepositoryId, 32);
hex_identity!(Revision, 64);
hex_identity!(Digest, 64);
hex_identity!(GitRevision, 40);

impl Revision {
    /// A reporting executable's immutable native revision cannot be the
    /// zero signature of an empty repository.
    pub(crate) fn require_nonzero(self) -> Result<Self, &'static str> {
        if self.as_str().bytes().all(|byte| byte == b'0') {
            return Err("expected a nonzero native revision");
        }
        Ok(self)
    }
}

/// Exact native source identity. The native root is "/" and other paths are repository-relative.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceIdentity {
    pub repository: RepositoryId,
    pub revision: Revision,
    pub path: String,
}

/// Exact caller-authorized logical input and its actual native contributor.
/// This receipt appears only in private admission or a fresh authorized projection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeSourceReceipt {
    pub logical: SourceIdentity,
    pub contributor: SourceIdentity,
    #[schemars(with = "String")]
    pub digest: veoveo_types::Sha384Digest,
    pub bytes: usize,
}

/// Pinned project and controller arguments for retained inspection and fixtures.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRequest {
    /// Repository-relative ordinary simulation definition; defaults to the original inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    pub repository: RepositoryId,
    /// A branch name or @ followed by its exact 64-character revision signature.
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller: Option<ArtifactId>,
    /// SHA-256 of the actual controller bytes, not the Artifact ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_sha256: Option<Digest>,
    /// Two selected simulator participants, each with exact controller and readable motion evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participants: Option<MatchParticipants>,
    /// Explicit retained parent selected for Run again or an intentional variation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<ArtifactId>,
    /// Replay constraints from a retained report; any mismatch fails before physics.
    #[serde(default)]
    pub expected_runtime: Option<ExpectedRuntime>,
}

/// Arguments accepted by the hosted simulation Task.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = veoveo_hub_sdk::definition::Product<RunCompleted>, name = "run", task = true)]
pub struct RunCall {
    /// An ordinary HTTP(S) URL to the Rhai scenario and its authored world. Omit only to
    /// recover the scenario from your own retained Nexus Task for parentReport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario_url: Option<String>,
    /// Optional retained Nexus report. Its admitted input bytes must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<ArtifactId>,
    /// Optional native point for a physical child of the caller's own retained run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_point: Option<String>,
    /// The optional authored move to apply at the first real child tick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_move: Option<ForkMove>,
    /// The solver's placement. An omitted value keeps running in the background.
    #[serde(default, skip_serializing_if = "RunExecution::is_background")]
    pub execution: RunExecution,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RunExecution {
    #[default]
    Background,
    Browser,
}

impl RunExecution {
    pub fn is_background(&self) -> bool {
        *self == Self::Background
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForkMove {
    /// The canonical name of the authored Axionomy candidate set.
    #[schemars(regex(
        pattern = "^[a-z0-9]([a-z0-9-]*[a-z0-9])?(/[a-z0-9]([a-z0-9-]*[a-z0-9])?)*$"
    ))]
    pub set: String,
    pub program: String,
    pub command_id: uuid::Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchParticipants {
    pub red: MatchController,
    pub blue: MatchController,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MatchController {
    pub controller: ArtifactId,
    pub controller_sha256: Digest,
    pub evidence_report: ArtifactId,
}

impl RunRequest {
    pub fn scenario_path(&self) -> &str {
        self.scenario.as_deref().unwrap_or(crate::DEFAULT_SCENARIO)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedRuntime {
    pub server_repository: RepositoryId,
    pub server_revision: Revision,
    pub runtime_image: String,
    pub worker_files_sha256: BTreeMap<String, Digest>,
    pub python: String,
    pub packages: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub struct RunCompleted {
    pub report: ArtifactId,
    pub report_uri: ResourceUri,
    pub members: Vec<ArtifactId>,
    /// The retained Nexus pose recording used by replay viewers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose_recording: Option<ArtifactId>,
    pub mission_outcome: String,
}

/// A page of caller-visible retained report candidates, not a Task listing.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = RunListing, name = "list_runs")]
pub struct ListRunsRequest {
    #[serde(default)]
    pub cursor: Option<String>,
    /// One caller-authorized page of reports explicitly derived from this readable parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_report: Option<ArtifactId>,
    /// Exact readable URDF selected for the run. For Nexus modules use the run evidence resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRunSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelRunSource {
    pub repository: RepositoryId,
    pub revision: Revision,
    /// Repository-relative native URDF source path, independent of a mount name.
    pub path: String,
    pub sha256: Digest,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = RunInspection, name = "inspect_run")]
pub struct InspectRunRequest {
    pub report: ArtifactId,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub struct RunListing {
    pub reports: Vec<RunCandidate>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RunCandidate {
    pub report: ArtifactId,
    pub name: String,
    pub created_at: String,
    pub task_id: String,
    pub scenario: String,
    pub outcome: Option<String>,
    pub participant: Option<String>,
    pub details_unavailable: bool,
    /// Fresh current-caller reads admitted both retained video and frame map.
    pub recording_available: bool,
    /// First paired trial whose movie and frame map passed those same reads.
    #[serde(default)]
    pub recording_trial: Option<String>,
    #[serde(default)]
    pub source: Option<SourceRunIdentity>,
    /// Present only for a verified Nexus relationship on a parent-filtered page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nexus_relation: Option<NexusRunRelation>,
    /// Facts from this candidate's caller-authorized retained Nexus report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nexus_summary: Option<NexusRunSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NexusRunSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<RunExecution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_tick: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_tick: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observation_count: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_failure: Option<live::ForkFailure>,
    /// Digest of the scenario bytes in the admitted retained report.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario_sha256: Option<Digest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NexusRunRelation {
    Rerun,
    Fork {
        parent_point: String,
        parent_tick: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub struct RunInspection {
    pub report: ArtifactId,
    pub name: String,
    /// Native Artifact publication timestamp from the current authorized read.
    pub created_at: String,
    pub sha256: Digest,
    /// Caller-readable projection of the retained report, with exact economic quantities as strings.
    pub document: serde_json::Value,
    /// Original project and controller arguments when retained as report evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_arguments: Option<RunRequest>,
    /// The currently readable Nexus pose recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose_recording: Option<ArtifactId>,
    /// The currently admitted recording has a verified geographic anchor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recording_geographic: bool,
    /// Present when the caller can run and can reuse the exact inputs from
    /// their own terminal Task on this deployment. Source access is checked at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_input_reuse: Option<NexusTaskInputReuse>,
    /// Canonical authenticated App-origin review, bound after this report read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NexusTaskInputReuse {
    /// The caller currently holds the additional simulation control permission.
    pub can_apply_move: bool,
}

/// Inspect the original native semantic store referenced by this report.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = RunTimeline, name = "inspect_timeline")]
pub struct InspectTimelineRequest {
    pub report: ArtifactId,
    /// Native trial in a caller-owned paired batch. Omission selects its first recorded trial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<String>,
    /// Optional native point within the authorized snapshot's actual Timeline tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    /// Verify the selected world's Nexus observation events and their originating Tasks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_event_origins: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub struct RunTimeline {
    pub report: ArtifactId,
    pub snapshot: ArtifactId,
    pub snapshot_sha256: Digest,
    pub snapshot_bytes: u64,
    pub engine_revision: GitRevision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub producer_engine_revision: Option<GitRevision>,
    /// Native Studio DTOs. Exact quantities stay decimal strings.
    pub document: serde_json::Value,
    pub package: serde_json::Value,
    pub timelines: serde_json::Value,
    pub point: String,
    pub recorded_point: String,
    pub ancestors: Vec<String>,
    /// Authenticated Hub Runs link to the selected native point and its resolved trial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline_uri: Option<String>,
    /// Native observation meaning, including at the empty opening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nexus_meaning: Option<ObservationMeaning>,
    /// Observation ticks verified against the native snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nexus_observations: Option<Vec<NexusTimelineObservation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nexus_moves: Option<Vec<NexusTimelineMove>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_origins: Option<EventOrigins>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NexusTimelineMove {
    pub tick: u32,
    pub point: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NexusTimelineObservation {
    pub entity: String,
    pub tick: u32,
    pub point: String,
}

/// Public event meaning checked at world admission, including an empty history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationMeaning {
    pub event_type: veoveo_hub_sdk::ontology::VocabularyIri,
    pub label: String,
    #[schemars(with = "String")]
    pub definition: veoveo_types::Sha384Digest,
    #[schemars(with = "String")]
    pub interpretation: veoveo_types::Sha384Digest,
}

#[cfg(test)]
impl ObservationMeaning {
    pub(crate) fn fixture() -> Self {
        Self {
            event_type: veoveo_hub_sdk::ontology::VocabularyIri::new(
                "https://veoveo.ai/vocab/Delivery",
            )
            .unwrap(),
            label: "Delivery".into(),
            definition: veoveo_types::Sha384Digest::from_bytes([1; 48]),
            interpretation: veoveo_types::Sha384Digest::from_bytes([2; 48]),
        }
    }
}

/// Verified source identities for a selected native history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventOrigins {
    pub meaning: ObservationMeaning,
    pub definition_source: NativeSourceReceipt,
    pub history_task: veoveo_types::TaskId,
    pub sources: Vec<EventOriginSource>,
    pub events: Vec<ObservationEventOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventOriginSource {
    pub task: veoveo_types::TaskId,
    pub report: ArtifactId,
    pub report_sha256: Digest,
    pub snapshot: ArtifactId,
    pub snapshot_sha256: Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationEventOrigin {
    pub origin_task: veoveo_types::TaskId,
    pub event_ref: String,
    pub point: String,
}

/// Establish the run's selected model and scene through independently authorized exact source reads.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = RunAssets, name = "inspect_assets")]
pub struct InspectAssetsRequest {
    pub report: ArtifactId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedAsset {
    pub name: String,
    pub repository: RepositoryId,
    pub revision: Revision,
    pub path: String,
    pub sha256: Digest,
    pub view_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AssetViewLink {
    pub artifact: ArtifactId,
    pub name: String,
    pub view_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedRunSelection {
    pub scenario: VerifiedAsset,
    pub mission_name: String,
    pub robot: VerifiedAsset,
    pub scene: Option<VerifiedAsset>,
    pub native_environment: Option<NativeTrainingEnvironment>,
    pub arrival_radius_m: Option<f64>,
    pub spawn_position_m: Option<[f64; 3]>,
    pub thumbnail_data_uri: Option<String>,
    pub model: Option<AssetViewLink>,
    pub presentation_revision: Option<Revision>,
    pub scene_thumbnail_data_uri: Option<String>,
    pub project_name: Option<String>,
    pub seed: Option<u64>,
    pub start_heading_degrees: Option<f64>,
    pub governing_mission: Option<GoverningMission>,
    pub upright_slow_dwell_physics_steps: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoverningMission {
    /// Manifest at the independently authorized, exact source address.
    pub manifest: VerifiedAsset,
    /// Complete verified native source subtree, including script imports and tests.
    pub files: Vec<VerifiedAsset>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NativeTrainingEnvironment {
    pub native_task: Option<String>,
    pub initialized: bool,
    pub num_envs: u32,
    pub max_iterations: u64,
    pub seed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel_standing_envs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel_vel_penalty_weight: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub struct RunAssets {
    pub report: ArtifactId,
    /// Original caller-readable definition, including historical non-executable source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<VerifiedAsset>,
    pub selection: Option<VerifiedRunSelection>,
    pub unavailable: Option<String>,
    pub controller: Option<AssetViewLink>,
    pub video: Option<AssetViewLink>,
    pub checkpoint: Option<AssetViewLink>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub participants: BTreeMap<String, VerifiedRunSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<String>,
    #[serde(default)]
    pub review_uri: Option<String>,
    /// Independently readable retained products. These links grant no input access.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub related_runs: BTreeMap<String, RelatedRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<SourceLibrary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RelatedRun {
    pub report: ArtifactId,
    pub title: String,
    pub outcome: Option<String>,
    pub created_at: String,
    pub review_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceLibrary {
    pub repository: RepositoryId,
    pub revision: Revision,
    pub path: String,
    pub view_uri: String,
}

/// Caller-readable source projects, or the branches/scenarios of one selected repository.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = ProjectListing, name = "list_projects")]
pub struct ListProjectsRequest {
    /// Use nextCursor unchanged with the same selection and limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// Page size. Defaults to 30 and clamps to 1 through 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    #[serde(default)]
    pub repository: Option<RepositoryId>,
    /// Select an exact offering from the list when runners share a repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment: Option<veoveo_types::DeploymentId>,
    /// Reject a changed selection instead of following a newer revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<Revision>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = ScenarioInspection, name = "inspect_scenario")]
pub struct InspectScenarioRequest {
    pub repository: RepositoryId,
    pub revision: Revision,
    pub scenario: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceRunIdentity {
    pub repository: RepositoryId,
    pub revision: Revision,
    pub scenario: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRepository {
    pub roots: Vec<String>,
    pub repository: RepositoryId,
    pub name: String,
    pub provider: veoveo_types::ServerSlug,
    pub deployment: veoveo_types::DeploymentId,
    pub active_branch: String,
    pub revision: Revision,
}
#[derive(
    Debug, Clone, Default, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput,
)]
#[serde(rename_all = "camelCase")]
pub struct ProjectListing {
    /// Use as cursor for the next page. Absent at the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// More offerings may appear when pending providers finish discovery.
    pub incomplete: bool,
    pub repositories: Vec<ProjectRepository>,
    pub selected: Option<ProjectRepository>,
    pub scenarios: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceAncestry {
    pub mount: String,
    pub repository: RepositoryId,
    pub revision: Revision,
    pub path: String,
    pub name: Option<String>,
    pub view_uri: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioInspection {
    /// Whether the definition satisfies the native mission decoder used for inspection.
    /// Nexus Task admission uses `RunCall`.
    pub launch_contract_compatible: bool,
    pub source: SourceRunIdentity,
    pub control: String,
    pub selections: BTreeMap<String, VerifiedRunSelection>,
    pub ancestry: Option<SourceAncestry>,
    pub notices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<SourceLibrary>,
}

pub struct SimProvider;
impl ProviderContract for SimProvider {
    fn slug() -> ServerSlug {
        crate::server()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Vocabulary)]
#[vocabulary(scope)]
pub enum SimScope {
    #[vocabulary(rename = "sim")]
    Sim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Vocabulary)]
pub enum SimPermission {
    #[vocabulary(rename = "sim.runs.read")]
    RunsRead,
    #[vocabulary(rename = "sim.runs.run")]
    RunsRun,
    #[vocabulary(rename = "sim.runs.control")]
    RunsControl,
}
impl SimPermission {
    pub fn name(self) -> PermissionName {
        PermissionName::parse(self.as_str()).expect("simulation permission")
    }
}
impl PermissionDefinition for SimPermission {
    fn resource(self) -> &'static str {
        "sim.run"
    }
    fn access(self) -> Access {
        match self {
            Self::RunsRead => Access::Read,
            Self::RunsRun | Self::RunsControl => Access::Write,
        }
    }
    fn risks(self) -> &'static [Risk] {
        &[]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_run_paging_is_optional_and_does_not_rewrite_empty_continuations() {
        let ordinary: ListRunsRequest = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(ordinary.parent_report.is_none());
        let parent = ArtifactId::new();
        let next: ListRunsRequest = serde_json::from_value(serde_json::json!({
            "parentReport":parent,"cursor":"native-caller-bound-cursor"}))
        .unwrap();
        assert_eq!(next.parent_report, Some(parent));
        assert_eq!(next.cursor.as_deref(), Some("native-caller-bound-cursor"));
        let page = RunListing {
            reports: vec![],
            next_cursor: Some("next-page".into()),
        };
        assert_eq!(
            serde_json::to_value(page).unwrap()["nextCursor"],
            "next-page"
        );
    }

    #[test]
    fn timeline_tool_arguments_omit_unselected_trial_and_point() {
        use serde_json::{from_value, json, to_value};

        let report = ArtifactId::new();
        let trial = "trial-0000";
        let point = "run-abcd0000000000000000000000000000:2";
        for arguments in [
            json!({"report": report}),
            json!({"report": report, "trial": trial}),
            json!({"report": report, "point": point}),
            json!({"report": report, "trial": trial, "point": point}),
            json!({"report": report, "point": point, "includeEventOrigins": true}),
        ] {
            let request: InspectTimelineRequest = from_value(arguments.clone()).unwrap();
            assert_eq!(to_value(request).unwrap(), arguments);
        }
    }

    #[test]
    fn run_call_keeps_nexus_wire_and_refuses_retired_arguments() {
        use serde_json::{from_value, json, to_value};

        let original_report = "01a2005c-b278-7c13-93ff-e3a9c4394657";
        let scenario = json!({"scenarioUrl":"https://scenarios.example/delivery.rhai"});
        let rerun = json!({"parentReport":original_report});
        let fork = json!({
            "parentReport": original_report,
            "forkPoint": "run-abcd0000000000000000000000000000:2",
            "forkMove": {
                "set": "warehouse/moves",
                "program": "detour()",
                "commandId": "01a2005c-b278-7c13-93ff-e3a9c4394656"
            }
        });
        for arguments in [scenario.clone(), rerun, fork] {
            let call = from_value::<RunCall>(arguments.clone()).unwrap();
            assert_eq!(call.execution, RunExecution::Background);
            assert_eq!(to_value(call).unwrap(), arguments);
        }
        let mut browser = scenario.clone();
        browser["execution"] = json!("browser");
        assert_eq!(
            from_value::<RunCall>(browser.clone()).unwrap().execution,
            RunExecution::Browser
        );
        browser["execution"] = json!("transfer");
        assert!(from_value::<RunCall>(browser).is_err());
        let mut retired = json!({"repository":"ab".repeat(16),"revision":"main"});
        assert!(from_value::<RunRequest>(retired.clone()).is_ok());
        assert!(from_value::<RunCall>(retired.clone()).is_err());
        retired["scenarioUrl"] = scenario["scenarioUrl"].clone();
        assert!(from_value::<RunCall>(retired).is_err());
        let mut retired_override = scenario;
        retired_override["controller"] = json!(original_report);
        assert!(from_value::<RunCall>(retired_override).is_err());
    }

    #[test]
    fn public_tool_arguments_and_schema_use_the_same_camel_case_contract() {
        let value = serde_json::json!({"repository":"ab".repeat(16),"revision":"feature/warehouse",
            "controller":"01a2005c-b278-7c13-93ff-e3a9c4394657","controllerSha256":"cd".repeat(32)});
        let request: RunRequest = serde_json::from_value(value.clone()).unwrap();
        let roundtrip = serde_json::to_value(request).unwrap();
        assert_eq!(roundtrip["controllerSha256"], value["controllerSha256"]);
        assert!(roundtrip.get("controller_sha256").is_none());
        let schema = serde_json::to_value(schemars::schema_for!(RunRequest)).unwrap();
        assert!(schema["properties"].get("controllerSha256").is_some());
        assert!(schema["properties"].get("controller_sha256").is_none());
    }
}
