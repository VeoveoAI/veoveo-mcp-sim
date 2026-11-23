use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

pub const PROTOCOL_VERSION: u16 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    #[default]
    WaypointNavigation,
}

/// One nonresumable worker world. Reusing this identity for another world is forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct InvocationId(pub Uuid);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sequence(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

impl Waypoints {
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

impl ResolvedWaypoints {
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
pub struct WorldSpec {
    #[serde(default)]
    pub control_mode: ControlMode,
    pub stage_path: PathBuf,
    /// Absolute prim path at which the Isaac task spawns its one robot.
    pub robot_prim: String,
    /// Frozen caller-authorized robot model and its dependency closure, not a wheel default.
    pub robot_asset_path: PathBuf,
    pub spawn_position_m: [f64; 3],
    pub spawn_orientation_wxyz: [f64; 4],
    pub waypoints: Waypoints,
    pub physics_dt_ns: u64,
    pub policy_decimation: u32,
    pub seed: u64,
    /// Admitted private local file; its digest/contract belongs in the run input record.
    pub controller_checkpoint_path: PathBuf,
    pub acceptance: Acceptance,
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
    Initialize {
        world: Box<WorldSpec>,
    },
    Navigate {
        sequence: Sequence,
        waypoint: Waypoint,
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
    Ready { waypoints: ResolvedWaypoints },
    Observed { observation: Observation },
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
            Initialize,
            Navigate,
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
            sequence: Presence<Sequence>,
            #[serde(default)]
            waypoint: Presence<Waypoint>,
            #[serde(default)]
            max_physics_steps: Presence<u64>,
        }
        use Presence::{Absent, Present};
        match Wire::deserialize(deserializer)? {
            Wire {
                kind: Kind::Initialize,
                world: Present(world),
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
            } => Ok(Self::Initialize { world }),
            Wire {
                kind: Kind::Navigate,
                world: Absent,
                sequence: Present(sequence),
                waypoint: Present(waypoint),
                max_physics_steps: Present(max_physics_steps),
            } => Ok(Self::Navigate {
                sequence,
                waypoint,
                max_physics_steps,
            }),
            Wire {
                kind: Kind::Cancel,
                world: Absent,
                sequence: Present(sequence),
                waypoint: Absent,
                max_physics_steps: Absent,
            } => Ok(Self::Cancel { sequence }),
            Wire {
                kind: Kind::Shutdown,
                world: Absent,
                sequence: Absent,
                waypoint: Absent,
                max_physics_steps: Absent,
            } => Ok(Self::Shutdown),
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
            Ready,
            Observed,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(rename = "type")]
            kind: Kind,
            #[serde(default)]
            waypoints: Presence<ResolvedWaypoints>,
            #[serde(default)]
            observation: Presence<Observation>,
        }
        use Presence::{Absent, Present};
        match Wire::deserialize(deserializer)? {
            Wire {
                kind: Kind::Ready,
                waypoints: Present(waypoints),
                observation: Absent,
            } => Ok(Self::Ready { waypoints }),
            Wire {
                kind: Kind::Observed,
                waypoints: Absent,
                observation: Present(observation),
            } => Ok(Self::Observed { observation }),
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
        assert_eq!(waypoints.a, [2.125, -0.375, 0.0]);
        let observed = r#"{"protocol_version":2,"invocation_id":"019a5b30-0000-7000-8000-000000000001","event":{"observation":{"sequence":7,"waypoint":"b","outcome":"cancelled","completed_physics_steps":17,"dwell_physics_steps":0,"position_m":[0.2,0.1,0.32],"orientation_wxyz":[1.0,0.0,0.0,0.0],"linear_velocity_mps":[2.0e-1,-0.001,0.0],"arrival_distance_m":2.317},"type":"observed"}}"#;
        let decoded: WorkerOutput = serde_json::from_str(observed).unwrap();
        let WorkerEvent::Observed { observation } = decoded.event else {
            panic!("not observation")
        };
        assert_eq!(observation.position_m, [0.2, 0.1, 0.32]);
        assert_eq!(observation.linear_velocity_mps, [0.2, -0.001, 0.0]);
        let initialize = r#"{"protocol_version":2,"invocation_id":"019a5b30-0000-7000-8000-000000000001","command":{"world":{"stage_path":"/private/run/scene.usda","robot_prim":"/World/Robot","robot_asset_path":"/private/run/robot.urdf","spawn_position_m":[0.0,0.0,0.42],"spawn_orientation_wxyz":[1.0,0.0,0.0,0.0],"waypoints":{"a":{"prim":"/World/Waypoints/A"},"b":{"prim":"/World/Waypoints/B"},"dock":{"prim":"/World/Waypoints/Dock"}},"physics_dt_ns":5000000,"policy_decimation":4,"seed":17,"controller_checkpoint_path":"/private/run/controller.pt","acceptance":{"arrival_radius_m":0.3,"stopped_speed_mps":0.1,"dwell_physics_steps":200,"minimum_body_up_z":0.7}},"type":"initialize"}}"#;
        let decoded: WorkerInput = serde_json::from_str(initialize).unwrap();
        let WorkerCommand::Initialize { world } = decoded.command else {
            panic!("not initialization")
        };
        assert_eq!(world.spawn_position_m[2], 0.42);
        assert_eq!(world.acceptance.stopped_speed_mps, 0.1);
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
