use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

pub const PROTOCOL_VERSION: u16 = 2;
pub const DEFAULT_SCENARIO: &str = "scenarios/go2-inspection.rhai";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    #[default]
    WaypointNavigation,
    BodyVelocity,
}

/// One nonresumable worker world. Reusing this identity for another world is forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InvocationId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sequence(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Waypoint {
    A,
    B,
    Dock,
}

impl Waypoint {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A => "a",
            Self::B => "b",
            Self::Dock => "dock",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WaypointSpec {
    /// Absolute USD prim path, resolved and checked during scene admission.
    pub prim: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Waypoints {
    pub a: WaypointSpec,
    pub b: WaypointSpec,
    pub dock: WaypointSpec,
}

impl From<Waypoints> for std::collections::BTreeMap<Waypoint, WaypointSpec> {
    fn from(value: Waypoints) -> Self {
        Self::from([
            (Waypoint::A, value.a),
            (Waypoint::B, value.b),
            (Waypoint::Dock, value.dock),
        ])
    }
}
impl Waypoints {
    pub fn from_map(map: &std::collections::BTreeMap<Waypoint, WaypointSpec>) -> Option<Self> {
        (map.len() == 3).then_some(Self {
            a: map.get(&Waypoint::A)?.clone(),
            b: map.get(&Waypoint::B)?.clone(),
            dock: map.get(&Waypoint::Dock)?.clone(),
        })
    }
    pub const fn get(&self, waypoint: Waypoint) -> &WaypointSpec {
        match waypoint {
            Waypoint::A => &self.a,
            Waypoint::B => &self.b,
            Waypoint::Dock => &self.dock,
        }
    }
}

/// World-space translations resolved from the admitted composed USD stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedWaypoints {
    pub a: [f64; 3],
    pub b: [f64; 3],
    pub dock: [f64; 3],
}

impl From<ResolvedWaypoints> for std::collections::BTreeMap<Waypoint, [f64; 3]> {
    fn from(value: ResolvedWaypoints) -> Self {
        Self::from([
            (Waypoint::A, value.a),
            (Waypoint::B, value.b),
            (Waypoint::Dock, value.dock),
        ])
    }
}
impl ResolvedWaypoints {
    pub fn from_map(map: &std::collections::BTreeMap<Waypoint, [f64; 3]>) -> Option<Self> {
        (map.len() == 3).then_some(Self {
            a: *map.get(&Waypoint::A)?,
            b: *map.get(&Waypoint::B)?,
            dock: *map.get(&Waypoint::Dock)?,
        })
    }
    pub const fn get(&self, waypoint: Waypoint) -> [f64; 3] {
        match waypoint {
            Waypoint::A => self.a,
            Waypoint::B => self.b,
            Waypoint::Dock => self.dock,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acceptance {
    pub arrival_radius_m: f64,
    pub stopped_speed_mps: f64,
    pub dwell_physics_steps: u64,
    pub minimum_body_up_z: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeBinding {
    pub kind: String,
    pub field: String,
    pub path: PathBuf,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodePolicyContract {
    pub field: String,
    pub sha256: String,
    pub format: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodePolicy {
    pub field: String,
    pub path: PathBuf,
    pub artifact: String,
    pub sha256: String,
    pub size: u64,
    pub format: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeSetting {
    pub term: String,
    pub parameter: String,
    pub value: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeGoal {
    pub command: String,
    pub reached: String,
    pub position: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeCamera {
    pub eye_offset_m: [f64; 3],
    pub target_offset_m: [f64; 3],
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeBuffers {
    pub max_triangle_pairs: u64,
    pub rigid_contact_max: u64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeControllerContract {
    pub native_task: String,
    pub checkpoint_sha256: String,
    pub presets: Vec<String>,
    pub interface: serde_json::Value,
    pub policies: Vec<EpisodePolicyContract>,
    pub producer: serde_json::Value,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeSpec {
    pub input_root: PathBuf,
    pub scene: PathBuf,
    pub robot_asset: PathBuf,
    pub native_task: String,
    pub presets: Vec<String>,
    pub controller_checkpoint_path: PathBuf,
    pub controller_contract: EpisodeControllerContract,
    pub native_bindings: Vec<EpisodeBinding>,
    pub policies: Vec<EpisodePolicy>,
    pub command_settings: Vec<EpisodeSetting>,
    pub goal: EpisodeGoal,
    pub robot: String,
    pub physics_dt_ns: u64,
    pub policy_decimation: u32,
    pub seed: u64,
    pub collision_buffers: EpisodeBuffers,
    pub camera: EpisodeCamera,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeObservation {
    pub sequence: Sequence,
    pub action: String,
    pub outcome: ObservedOutcome,
    pub completed_physics_steps: u64,
    pub policy_decisions: u64,
    pub goal_reached: bool,
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub goal_position_m: [f64; 3],
    pub goal_distance_m: f64,
    pub terminal_terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldSpec {
    #[serde(default)]
    pub control_mode: ControlMode,
    pub stage_path: PathBuf,
    /// Absolute prim path at which the Isaac task spawns its one robot.
    pub robot_prim: String,
    /// Frozen caller-authorized robot model and its dependency closure, not a wheel default.
    pub robot_asset_path: PathBuf,
    pub native_task: String,
    pub spawn_position_m: [f64; 3],
    pub spawn_orientation_wxyz: [f64; 4],
    pub waypoints: std::collections::BTreeMap<Waypoint, WaypointSpec>,
    pub physics_dt_ns: u64,
    pub policy_decimation: u32,
    pub seed: u64,
    /// Admitted private local file; its digest/contract belongs in the run input record.
    pub controller_checkpoint_path: PathBuf,
    pub controller_contract: ControllerContract,
    pub acceptance: Acceptance,
}

/// Independent policy semantics from an admitted Rhai companion to the weights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControllerContract {
    pub native_task: String,
    pub checkpoint_sha256: String,
    pub interface: serde_json::Value,
    pub observation_count: u32,
}

/// A finite from-scratch learner using a trusted registered Flat task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrainingSpec {
    pub robot_asset_path: PathBuf,
    pub native_task: String,
    pub input_root: PathBuf,
    pub seed: u64,
    pub num_envs: u32,
    pub max_iterations: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel_standing_envs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel_vel_penalty_weight: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrainingOutcome {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointObservation {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrainingObservation {
    pub sequence: Sequence,
    pub action: String,
    pub outcome: TrainingOutcome,
    pub iterations: u64,
    pub last_native_iteration: Option<u64>,
    pub learner_wall_seconds: f64,
    pub checkpoint: Option<CheckpointObservation>,
    pub diagnostic: Option<String>,
}

/// Four native shared-world trials, using only frozen private file inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairWorldSpec {
    pub stage_path: PathBuf,
    pub input_root: PathBuf,
    pub participants: PairParticipants<PairParticipantSpec>,
    pub trial_seeds: [u64; 4],
    pub spawn_yaw_jitter_degrees: f64,
    pub seed: u64,
    pub physics_dt_ns: u64,
    pub policy_decimation: u32,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairParticipants<T> {
    pub red: T,
    pub blue: T,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairParticipantSpec {
    pub robot_asset_path: PathBuf,
    pub native_task: String,
    pub controller_checkpoint_path: PathBuf,
    pub controller_contract: ControllerContract,
    pub robot_prim: String,
    pub spawn_prim: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairInterval {
    pub start_physics_step: u64,
    pub max_physics_steps: u64,
    pub trials: [PairTrialCommand; 4],
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairTrialCommand {
    pub trial_id: String,
    pub round: u64,
    pub active: bool,
    pub round_start_physics_step: u64,
    pub round_end_physics_step: u64,
    pub red: [f64; 3],
    pub blue: [f64; 3],
}

/// Render-only facts from the actual native ordered observation commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairPresentation {
    pub sequence: Sequence,
    pub observed_physics_step: u64,
    pub trials: [PairTrialPresentation; 4],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairTrialPresentation {
    pub trial_id: String,
    pub round: u64,
    pub observed_physics_step: u64,
    pub round_start_physics_step: u64,
    pub native_sequence: Option<Sequence>,
    pub accepted_point: Option<String>,
    pub red_semantic_rate: Option<String>,
    pub blue_semantic_rate: Option<String>,
    pub close_recording: bool,
    pub red_scored: bool,
    pub blue_scored: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairPresentationAck {
    pub presentation: PairPresentation,
    pub frames: [PairPresentedFrame; 4],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairPresentedFrame {
    pub trial_id: String,
    pub captured_physics_step: u64,
    pub frame: u64,
    /// False only when the zero-step initial frame already existed without a cue.
    pub presentation_recorded: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairBodyMeasurement {
    pub start_position_m: [f64; 3],
    pub start_orientation_wxyz: [f64; 4],
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub fell: bool,
    pub out_of_bounds: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairIntervalOutcome {
    Completed,
    Boundary,
    Cancelled,
    Interrupted,
}
/// A transport can stop at an early cohort without finishing healthy rounds.
pub const MAX_PAIR_TRANSPORTS: u64 = 12 + 4 + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairTrialState {
    Progress,
    Completed,
    Adverse,
    Cancelled,
    Interrupted,
    Inactive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairAdverseCause {
    Fall,
    OutOfBounds,
    FallAndOutOfBounds,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairTrialTerminal {
    pub physics_step: u64,
    pub red: Option<PairAdverseCause>,
    pub blue: Option<PairAdverseCause>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairTrialMeasurement {
    pub trial_id: String,
    pub round: u64,
    pub state: PairTrialState,
    pub round_start_physics_step: u64,
    pub end_physics_step: u64,
    pub terminal: Option<PairTrialTerminal>,
    pub red: PairBodyMeasurement,
    pub blue: PairBodyMeasurement,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairBatchMeasurement {
    pub sequence: Sequence,
    pub start_physics_step: u64,
    pub end_physics_step: u64,
    pub outcome: PairIntervalOutcome,
    pub trials: [PairTrialMeasurement; 4],
}

/// One JSON object per line. No credentials, source code or economic store cross IPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerInput {
    pub protocol_version: u16,
    pub invocation_id: InvocationId,
    pub command: WorkerCommand,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerCommand {
    InitializeEpisode {
        episode: Box<EpisodeSpec>,
    },
    NavigateEpisode {
        sequence: Sequence,
        action: String,
        max_physics_steps: u64,
    },
    InitializePairs {
        pair: Box<PairWorldSpec>,
    },
    AdvancePairs {
        sequence: Sequence,
        interval: Box<PairInterval>,
    },
    PresentPairs {
        presentation: Box<PairPresentation>,
    },
    Initialize {
        world: Box<WorldSpec>,
    },
    InitializeTraining {
        training: Box<TrainingSpec>,
    },
    Train {
        sequence: Sequence,
    },
    Navigate {
        sequence: Sequence,
        waypoint: Waypoint,
        max_physics_steps: u64,
    },
    Control {
        sequence: Sequence,
        action: String,
        velocity_mps_radps: [f64; 3],
        max_physics_steps: u64,
    },
    Cancel {
        sequence: Sequence,
    },
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedOutcome {
    Arrived,
    Fall,
    Timeout,
    OutOfBounds,
    Incomplete,
    Cancelled,
}

impl ObservedOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Arrived => "arrived",
            Self::Fall => "fall",
            Self::Timeout => "timeout",
            Self::OutOfBounds => "out-of-bounds",
            Self::Incomplete => "incomplete",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub sequence: Sequence,
    pub waypoint: Waypoint,
    pub outcome: ObservedOutcome,
    /// Steps completed during this command, including its dwell; never wall-clock time.
    pub completed_physics_steps: u64,
    /// Consecutive completed physics steps meeting the arrival/stop/upright gates.
    pub dwell_physics_steps: u64,
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    /// Horizontal base-to-goal distance, checked against position in Rust.
    pub arrival_distance_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MotionOutcome {
    Completed,
    Fall,
    OutOfBounds,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionObservation {
    pub sequence: Sequence,
    pub action: String,
    pub outcome: MotionOutcome,
    pub elapsed_steps: u64,
    pub upright_slow_dwell_steps: u64,
    pub displacement_along_start_m: f64,
    pub signed_yaw_rad: f64,
    pub start_position_m: [f64; 3],
    pub start_orientation_wxyz: [f64; 4],
    pub position_m: [f64; 3],
    pub orientation_wxyz: [f64; 4],
    pub linear_velocity_mps: [f64; 3],
    pub fell: bool,
    pub out_of_bounds: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerOutput {
    pub protocol_version: u16,
    pub invocation_id: InvocationId,
    pub event: WorkerEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerEvent {
    EpisodeReady {
        inputs: serde_json::Value,
    },
    EpisodeObserved {
        observation: EpisodeObservation,
    },
    PairsReady {
        inputs: serde_json::Value,
    },
    PairsObserved {
        observation: Box<PairBatchMeasurement>,
    },
    PairsPresented {
        acknowledgement: Box<PairPresentationAck>,
    },
    TrainingReady {
        inputs: serde_json::Value,
    },
    Trained {
        observation: TrainingObservation,
    },
    Ready {
        waypoints: std::collections::BTreeMap<Waypoint, [f64; 3]>,
    },
    Observed {
        observation: Observation,
    },
    Controlled {
        observation: MotionObservation,
    },
}

// Internally tagged enum deserialization buffers fields through Serde Content.
// With serde_json/arbitrary_precision (required by native economic quantities),
// that changes decimal numbers into private maps before f64 sees them. Plain
// typed structs deserialize numbers directly. Presence preserves strict variant
// fields, including rejecting explicit null where a field must be absent.
#[derive(Default)]
enum Presence<T> {
    #[default]
    Absent,
    Present(T),
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Presence<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::Present)
    }
}

impl<'de> Deserialize<'de> for WorkerCommand {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Kind {
            InitializeEpisode,
            NavigateEpisode,
            InitializePairs,
            AdvancePairs,
            PresentPairs,
            Initialize,
            InitializeTraining,
            Train,
            Navigate,
            Control,
            Cancel,
            Shutdown,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(rename = "type")]
            kind: Kind,
            #[serde(default)]
            world: Presence<Box<WorldSpec>>,
            #[serde(default)]
            episode: Presence<Box<EpisodeSpec>>,
            #[serde(default)]
            pair: Presence<Box<PairWorldSpec>>,
            #[serde(default)]
            interval: Presence<Box<PairInterval>>,
            #[serde(default)]
            presentation: Presence<Box<PairPresentation>>,
            #[serde(default)]
            training: Presence<Box<TrainingSpec>>,
            #[serde(default)]
            sequence: Presence<Sequence>,
            #[serde(default)]
            waypoint: Presence<Waypoint>,
            #[serde(default)]
            max_physics_steps: Presence<u64>,
            #[serde(default)]
            action: Presence<String>,
            #[serde(default)]
            velocity_mps_radps: Presence<[f64; 3]>,
        }
        use Presence::{Absent, Present};
        match Wire::deserialize(deserializer)? {
            Wire {
                kind: Kind::InitializeEpisode,
                episode: Present(episode),
                presentation: Absent,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::InitializeEpisode { episode }),
            Wire {
                kind: Kind::NavigateEpisode,
                episode: Absent,
                presentation: Absent,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Present(sequence),
                waypoint: Absent,
                max_physics_steps: Present(max_physics_steps),
                action: Present(action),
                velocity_mps_radps: Absent,
            } => Ok(Self::NavigateEpisode {
                sequence,
                action,
                max_physics_steps,
            }),
            Wire {
                episode: Absent,
                kind: Kind::PresentPairs,
                presentation: Present(presentation),
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::PresentPairs { presentation }),

            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::InitializePairs,
                pair: Present(pair),
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::InitializePairs { pair }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::AdvancePairs,
                pair: Absent,
                interval: Present(interval),
                world: Absent,
                training: Absent,
                sequence: Present(sequence),
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::AdvancePairs { sequence, interval }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::Initialize,
                pair: Absent,
                interval: Absent,
                world: Present(world),
                training: Absent,
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::Initialize { world }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::Navigate,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Present(sequence),
                waypoint: Present(waypoint),
                max_physics_steps: Present(max_physics_steps),
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::Navigate {
                sequence,
                waypoint,
                max_physics_steps,
            }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::Control,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Present(sequence),
                waypoint: Absent,
                max_physics_steps: Present(max_physics_steps),
                action: Present(action),
                velocity_mps_radps: Present(velocity_mps_radps),
            } => Ok(Self::Control {
                sequence,
                action,
                velocity_mps_radps,
                max_physics_steps,
            }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::Cancel,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Present(sequence),
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::Cancel { sequence }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::Shutdown,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::Shutdown),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::InitializeTraining,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Present(training),
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::InitializeTraining { training }),
            Wire {
                episode: Absent,
                presentation: Absent,
                kind: Kind::Train,
                pair: Absent,
                interval: Absent,
                world: Absent,
                training: Absent,
                sequence: Present(sequence),
                waypoint: Absent,
                max_physics_steps: Absent,
                action: Absent,
                velocity_mps_radps: Absent,
            } => Ok(Self::Train { sequence }),
            _ => Err(serde::de::Error::custom(
                "missing or unexpected worker command fields",
            )),
        }
    }
}

impl<'de> Deserialize<'de> for WorkerEvent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Kind {
            EpisodeReady,
            EpisodeObserved,
            PairsReady,
            PairsObserved,
            PairsPresented,
            Ready,
            TrainingReady,
            Trained,
            Observed,
            Controlled,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(rename = "type")]
            kind: Kind,
            #[serde(default)]
            waypoints: Presence<std::collections::BTreeMap<Waypoint, [f64; 3]>>,
            #[serde(default)]
            observation: Presence<serde_json::Value>,
            #[serde(default)]
            inputs: Presence<serde_json::Value>,
            #[serde(default)]
            acknowledgement: Presence<serde_json::Value>,
        }
        use Presence::{Absent, Present};
        match Wire::deserialize(deserializer)? {
            Wire {
                kind: Kind::EpisodeReady,
                inputs: Present(inputs),
                acknowledgement: Absent,
                waypoints: Absent,
                observation: Absent,
            } => Ok(Self::EpisodeReady { inputs }),
            Wire {
                kind: Kind::EpisodeObserved,
                inputs: Absent,
                acknowledgement: Absent,
                waypoints: Absent,
                observation: Present(observation),
            } => Ok(Self::EpisodeObserved {
                observation: serde_json::from_value(observation)
                    .map_err(serde::de::Error::custom)?,
            }),
            Wire {
                kind: Kind::PairsPresented,
                acknowledgement: Present(acknowledgement),
                inputs: Absent,
                waypoints: Absent,
                observation: Absent,
            } => Ok(Self::PairsPresented {
                acknowledgement: serde_json::from_value(acknowledgement)
                    .map_err(serde::de::Error::custom)?,
            }),

            Wire {
                acknowledgement: Absent,
                kind: Kind::PairsReady,
                inputs: Present(inputs),
                waypoints: Absent,
                observation: Absent,
            } => Ok(Self::PairsReady { inputs }),
            Wire {
                acknowledgement: Absent,
                kind: Kind::PairsObserved,
                inputs: Absent,
                waypoints: Absent,
                observation: Present(observation),
            } => Ok(Self::PairsObserved {
                observation: serde_json::from_value(observation)
                    .map_err(serde::de::Error::custom)?,
            }),
            Wire {
                acknowledgement: Absent,
                kind: Kind::Ready,
                inputs: Absent,
                waypoints: Present(waypoints),
                observation: Absent,
            } => Ok(Self::Ready { waypoints }),
            Wire {
                acknowledgement: Absent,
                kind: Kind::Observed,
                inputs: Absent,
                waypoints: Absent,
                observation: Present(observation),
            } => Ok(Self::Observed {
                observation: serde_json::from_value(observation)
                    .map_err(serde::de::Error::custom)?,
            }),
            Wire {
                acknowledgement: Absent,
                kind: Kind::Controlled,
                inputs: Absent,
                waypoints: Absent,
                observation: Present(observation),
            } => Ok(Self::Controlled {
                observation: serde_json::from_value(observation)
                    .map_err(serde::de::Error::custom)?,
            }),
            Wire {
                acknowledgement: Absent,
                kind: Kind::TrainingReady,
                inputs: Present(inputs),
                waypoints: Absent,
                observation: Absent,
            } => Ok(Self::TrainingReady { inputs }),
            Wire {
                acknowledgement: Absent,
                kind: Kind::Trained,
                inputs: Absent,
                waypoints: Absent,
                observation: Present(observation),
            } => Ok(Self::Trained {
                observation: serde_json::from_value(observation)
                    .map_err(serde::de::Error::custom)?,
            }),
            _ => Err(serde::de::Error::custom(
                "missing or unexpected worker event fields",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_wire_preserves_exact_sequence_and_rejects_arbitrary_commands() {
        let input = WorkerInput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: InvocationId(Uuid::new_v4()),
            command: WorkerCommand::Navigate {
                sequence: Sequence(9_007_199_254_740_993),
                waypoint: Waypoint::B,
                max_physics_steps: 12_000,
            },
        };
        let value = serde_json::to_value(&input).unwrap();
        assert_eq!(
            value["command"]["sequence"].as_u64(),
            Some(9_007_199_254_740_993)
        );
        assert_eq!(
            serde_json::from_value::<WorkerInput>(value.clone()).unwrap(),
            input
        );
        let mut changed = value;
        changed["command"]["python"] = "arbitrary()".into();
        assert!(serde_json::from_value::<WorkerInput>(changed).is_err());
    }

    #[test]
    fn native_path_spelling_is_distinct_from_the_wire_enum_spelling() {
        assert_eq!(
            serde_json::to_value(ObservedOutcome::OutOfBounds).unwrap(),
            "out_of_bounds"
        );
        assert_eq!(ObservedOutcome::OutOfBounds.as_str(), "out-of-bounds");
    }

    #[test]
    fn real_json_decimal_frames_do_not_pass_through_tagged_enum_number_maps() {
        let ready = r#"{"protocol_version":2,"invocation_id":"019a5b30-0000-7000-8000-000000000001","event":{"waypoints":{"a":[2.125,-0.375,0.0],"b":[2.0,2.0,0.0],"dock":[0.0,0.0,0.0]},"type":"ready"}}"#;
        let decoded: WorkerOutput = serde_json::from_str(ready).unwrap();
        let WorkerEvent::Ready { waypoints } = decoded.event else {
            panic!("not readiness")
        };
        assert_eq!(waypoints[&Waypoint::A], [2.125, -0.375, 0.0]);
        let observed = r#"{"protocol_version":2,"invocation_id":"019a5b30-0000-7000-8000-000000000001","event":{"observation":{"sequence":7,"waypoint":"b","outcome":"cancelled","completed_physics_steps":17,"dwell_physics_steps":0,"position_m":[0.2,0.1,0.32],"orientation_wxyz":[1.0,0.0,0.0,0.0],"linear_velocity_mps":[2.0e-1,-0.001,0.0],"arrival_distance_m":2.317},"type":"observed"}}"#;
        let decoded: WorkerOutput = serde_json::from_str(observed).unwrap();
        let WorkerEvent::Observed { observation } = decoded.event else {
            panic!("not observation")
        };
        assert_eq!(observation.position_m, [0.2, 0.1, 0.32]);
        assert_eq!(observation.linear_velocity_mps, [0.2, -0.001, 0.0]);
        let initialize = r#"{"protocol_version":2,"invocation_id":"019a5b30-0000-7000-8000-000000000001","command":{"world":{"stage_path":"/private/run/scene.usda","robot_prim":"/World/Robot","robot_asset_path":"/private/run/robot.urdf","native_task":"Fixture-Installed-v0","controller_contract":{"native_task":"Fixture-Installed-v0","checkpoint_sha256":"abababababababababababababababababababababababababababababababab","interface":{"synthetic":true},"observation_count":45},"spawn_position_m":[0.0,0.0,0.42],"spawn_orientation_wxyz":[1.0,0.0,0.0,0.0],"waypoints":{"a":{"prim":"/World/Waypoints/A"},"b":{"prim":"/World/Waypoints/B"},"dock":{"prim":"/World/Waypoints/Dock"}},"physics_dt_ns":5000000,"policy_decimation":4,"seed":17,"controller_checkpoint_path":"/private/run/controller.pt","acceptance":{"arrival_radius_m":0.3,"stopped_speed_mps":0.1,"dwell_physics_steps":200,"minimum_body_up_z":0.7}},"type":"initialize"}}"#;
        let decoded: WorkerInput = serde_json::from_str(initialize).unwrap();
        let WorkerCommand::Initialize { world } = decoded.command else {
            panic!("not initialization")
        };
        assert_eq!(world.spawn_position_m[2], 0.42);
        assert_eq!(world.acceptance.stopped_speed_mps, 0.1);
    }

    #[test]
    fn body_motion_json_keeps_real_decimal_measurements_and_empty_waypoint_binding() {
        let raw = r#"{"type":"controlled","observation":{"sequence":1,"action":"turn","outcome":"completed","elapsed_steps":400,"upright_slow_dwell_steps":0,"displacement_along_start_m":0.0125,"signed_yaw_rad":0.625,"start_position_m":[0.0,0.0,0.32],"start_orientation_wxyz":[1.0,0.0,0.0,0.0],"position_m":[0.0125,0.01,0.31],"orientation_wxyz":[1.0,0.0,0.0,0.0],"linear_velocity_mps":[0.01,0.02,0.0],"fell":false,"out_of_bounds":false}}"#;
        let WorkerEvent::Controlled { observation } = serde_json::from_str(raw).unwrap() else {
            panic!("not controlled");
        };
        assert_eq!(observation.signed_yaw_rad, 0.625);
        let WorkerEvent::Ready { waypoints } =
            serde_json::from_str(r#"{"type":"ready","waypoints":{}}"#).unwrap()
        else {
            panic!("not ready");
        };
        assert!(waypoints.is_empty());
    }

    #[test]
    fn strict_variant_fields_still_reject_missing_extra_null_and_duplicate_fields() {
        for raw in [
            r#"{"type":"ready"}"#,
            r#"{"type":"ready","waypoints":{"a":[0.0,0.0,0.0],"b":[0.0,0.0,0.0],"dock":[0.0,0.0,0.0]},"observation":null}"#,
            r#"{"type":"ready","type":"ready","waypoints":{"a":[0.0,0.0,0.0],"b":[0.0,0.0,0.0],"dock":[0.0,0.0,0.0]}}"#,
        ] {
            assert!(serde_json::from_str::<WorkerEvent>(raw).is_err(), "{raw}");
        }
        for raw in [
            r#"{"type":"shutdown","sequence":1}"#,
            r#"{"type":"cancel","sequence":null}"#,
            r#"{"type":"navigate","sequence":1,"waypoint":"a"}"#,
            r#"{"type":"shutdown","python":"arbitrary()"}"#,
        ] {
            assert!(serde_json::from_str::<WorkerCommand>(raw).is_err(), "{raw}");
        }
    }
}
