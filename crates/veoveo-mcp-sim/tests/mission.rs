//! Synthetic physical observations exercise the real native Axionomy adapter.
//! No Isaac instance, robot controller or physical behavior is qualified here.
use axionomy::{Quantity, path};
use axionomy_engine::{Engine, source as native_source};
use axionomy_store::Store;
use std::path::PathBuf;
use uuid::Uuid;
use veoveo_mcp_sim::{source, *};

fn files() -> native_source::SourceFiles {
    let source = std::env::var_os("VEOVEO_SIM_MISSION_SOURCE")
        .expect("set VEOVEO_SIM_MISSION_SOURCE to the admitted visit-stations source subtree");
    source::read(&PathBuf::from(source)).unwrap()
}

fn world() -> WorldSpec {
    WorldSpec {
        native_task: "Fixture-Installed-v0".into(),
        controller_contract: ControllerContract {
            native_task: "Fixture-Installed-v0".into(),
            checkpoint_sha256: "ab".repeat(32),
            interface: serde_json::json!({"synthetic":true}),
            observation_count: 45,
        },
        control_mode: ControlMode::WaypointNavigation,
        stage_path: PathBuf::from("/private/run/scene.usda"),
        robot_prim: "/World/Robot".into(),
        robot_asset_path: PathBuf::from(
            "/private/run/library/robots/go2/urdf/go2_description.urdf",
        ),
        spawn_position_m: [0.0, 0.0, 0.42],
        spawn_orientation_wxyz: [1.0, 0.0, 0.0, 0.0],
        waypoints: Waypoints {
            a: WaypointSpec {
                prim: "/World/Waypoints/A".into(),
            },
            b: WaypointSpec {
                prim: "/World/Waypoints/B".into(),
            },
            dock: WaypointSpec {
                prim: "/World/Waypoints/Dock".into(),
            },
        }
        .into(),
        physics_dt_ns: 5_000_000,
        policy_decimation: 4,
        seed: 17,
        controller_checkpoint_path: PathBuf::from("/private/run/controller.pt"),
        acceptance: Acceptance {
            arrival_radius_m: 0.3,
            stopped_speed_mps: 0.1,
            dwell_physics_steps: 200,
            minimum_body_up_z: 0.7,
        },
    }
}

fn mission() -> Mission {
    let mut mission = unready_mission();
    mission
        .ready(ready(&mission, resolved_waypoints()))
        .unwrap();
    mission
}

fn unready_mission() -> Mission {
    Mission::create(
        &files(),
        Store::memory().unwrap(),
        InvocationId(Uuid::new_v4()),
        world(),
    )
    .unwrap()
}

#[test]
fn project_names_navigation_requests_observations_and_lifecycle_exchanges() {
    let renamed = files()
        .into_iter()
        .map(|(path, text)| {
            (
                path,
                text.replace("request/", "dispatch/")
                    .replace("observe/", "inspection-observation/")
                    .replace("${operation}/", "inspection-${operation}/")
                    .replace("\"cancel/", "\"inspection-cancel/")
                    .replace("\"interrupt/", "\"inspection-interrupt/"),
            )
        })
        .collect();
    let mut mission = Mission::create(
        &renamed,
        Store::memory().unwrap(),
        InvocationId(Uuid::new_v4()),
        world(),
    )
    .unwrap();
    mission
        .ready(ready(&mission, resolved_waypoints()))
        .unwrap();
    let command = mission.request(12_000).unwrap();
    assert!(matches!(
        &command.command,
        WorkerCommand::Navigate {
            waypoint: Waypoint::A,
            ..
        }
    ));
    let point = mission
        .accept(observed(&command, ObservedOutcome::Arrived))
        .unwrap();
    let report = mission.report().unwrap();
    assert_eq!(
        report.observations[0].semantic_rate.as_deref(),
        Some("inspection-observation/a/arrived")
    );
    assert_eq!(
        report.observations[0].accepted_point.as_deref(),
        Some(
            axionomy_studio_api::PointId::from(point)
                .to_string()
                .as_str()
        )
    );
    mission.cancelled().unwrap();
    assert_eq!(mission.report().unwrap().status, MissionStatus::Cancelled);
}

#[test]
fn project_observation_cannot_replace_the_validated_worker_step_count() {
    let incorrect = files()
        .into_iter()
        .map(|(path, text)| {
            (
                path,
                text.replace(
                    "quantity(measurement.completed_physics_steps)",
                    "quantity(measurement.completed_physics_steps + 1)",
                ),
            )
        })
        .collect();
    let mut mission = Mission::create(
        &incorrect,
        Store::memory().unwrap(),
        InvocationId(Uuid::new_v4()),
        world(),
    )
    .unwrap();
    mission
        .ready(ready(&mission, resolved_waypoints()))
        .unwrap();
    let command = mission.request(12_000).unwrap();
    let requested = mission.point().unwrap();
    assert!(matches!(
        mission.accept(observed(&command, ObservedOutcome::Arrived)),
        Err(MissionError::InvalidObservation(_))
    ));
    assert_eq!(mission.point().unwrap(), requested);
    assert!(mission.report().unwrap().observations.is_empty());
}

fn resolved_waypoints() -> ResolvedWaypoints {
    ResolvedWaypoints {
        a: [2.0, 0.0, 0.0],
        b: [2.0, 2.0, 0.0],
        dock: [0.0, 0.0, 0.0],
    }
}

fn ready(mission: &Mission, waypoints: ResolvedWaypoints) -> WorkerOutput {
    WorkerOutput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: mission.initialize().invocation_id,
        event: WorkerEvent::Ready {
            waypoints: waypoints.into(),
        },
    }
}

fn observed(request: &WorkerInput, outcome: ObservedOutcome) -> WorkerOutput {
    let WorkerCommand::Navigate {
        sequence, waypoint, ..
    } = request.command
    else {
        panic!("not navigation")
    };
    let goal = resolved_waypoints().get(waypoint);
    WorkerOutput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: request.invocation_id,
        event: WorkerEvent::Observed {
            observation: Observation {
                sequence,
                waypoint,
                outcome,
                completed_physics_steps: 400,
                dwell_physics_steps: if outcome == ObservedOutcome::Arrived {
                    200
                } else {
                    0
                },
                position_m: [goal[0], goal[1], 0.32],
                orientation_wxyz: [1.0, 0.0, 0.0, 0.0],
                linear_velocity_mps: [0.0, 0.0, 0.0],
                arrival_distance_m: 0.0,
            },
        },
    }
}

#[test]
fn composed_stage_positions_are_required_fenced_and_used_for_acceptance() {
    let mut mission = unready_mission();
    assert!(matches!(
        mission.request(12_000),
        Err(MissionError::NotReady)
    ));
    let mut stale = ready(&mission, resolved_waypoints());
    stale.invocation_id = InvocationId(Uuid::new_v4());
    assert!(matches!(mission.ready(stale), Err(MissionError::Fence)));
    let mut invalid = resolved_waypoints();
    invalid.a[0] = f64::NAN;
    assert!(matches!(
        mission.ready(ready(&mission, invalid)),
        Err(MissionError::InvalidWorld(_))
    ));
    let mut moved = resolved_waypoints();
    moved.a = [4.0, 1.0, 0.0];
    mission.ready(ready(&mission, moved.clone())).unwrap();
    assert!(matches!(
        mission.ready(ready(&mission, resolved_waypoints())),
        Err(MissionError::Protocol)
    ));
    let request = mission.request(12_000).unwrap();
    assert!(matches!(
        mission.accept(observed(&request, ObservedOutcome::Arrived)),
        Err(MissionError::InvalidObservation(_))
    ));
    let mut output = observed(&request, ObservedOutcome::Arrived);
    let WorkerEvent::Observed { observation } = &mut output.event else {
        unreachable!()
    };
    observation.position_m = [4.0, 1.0, 0.32];
    mission.accept(output).unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.resolved_waypoints_m, Some(moved));
    assert_eq!(report.waypoint_prims.a.prim, "/World/Waypoints/A");
    let retained = serde_json::to_value(&report).unwrap();
    assert!(retained.get("resolvedWaypointsM").is_some());
    assert!(
        retained["observations"][0]
            .get("completedPhysicsSteps")
            .is_some()
    );
    assert!(
        retained["observations"][0]
            .get("completed_physics_steps")
            .is_none()
    );
}

#[test]
fn native_package_compiles_and_its_economic_fixtures_pass() {
    let built = native_source::build(&files()).unwrap();
    assert_eq!(built.name.as_str(), "inspection");
    assert_eq!(built.tests.len(), 2);
}

#[test]
fn ordered_requests_commit_before_dispatch_and_accept_actual_reported_steps() {
    let mut mission = mission();
    for (index, expected) in [Waypoint::A, Waypoint::B, Waypoint::Dock]
        .into_iter()
        .enumerate()
    {
        let before = mission.point().unwrap();
        let request = mission.request(12_000).unwrap();
        assert_eq!(mission.report().unwrap().status, MissionStatus::Pending);
        assert_ne!(mission.point().unwrap(), before);
        assert!(
            matches!(request.command, WorkerCommand::Navigate { sequence, waypoint, .. } if sequence == Sequence(index as u64 + 1) && waypoint == expected)
        );
        assert!(matches!(
            mission.request(12_000),
            Err(MissionError::Pending)
        ));
        mission
            .accept(observed(&request, ObservedOutcome::Arrived))
            .unwrap();
    }
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert_eq!(report.completed_physics_steps, Quantity::new(1200));
    assert_eq!(
        (report.visited_a, report.visited_b, report.visited_dock),
        (Quantity::new(1), Quantity::new(1), Quantity::new(1))
    );
    assert_eq!(report.point.step, 6);
    assert_eq!(report.observations.len(), 3);
    assert!(matches!(
        mission.request(12_000),
        Err(MissionError::Terminal)
    ));
}

#[test]
fn duplicate_stale_and_other_world_reports_never_advance_the_live_ref() {
    let mut mission = mission();
    let first = mission.request(12_000).unwrap();
    let first_observation = observed(&first, ObservedOutcome::Arrived);
    mission.accept(first_observation.clone()).unwrap();
    let at = mission.point().unwrap();
    assert!(matches!(
        mission.accept(first_observation.clone()),
        Err(MissionError::NoPending)
    ));
    assert_eq!(mission.point().unwrap(), at);
    let second = mission.request(12_000).unwrap();
    let at = mission.point().unwrap();
    assert!(matches!(
        mission.accept(first_observation),
        Err(MissionError::Fence)
    ));
    let mut wrong_world = observed(&second, ObservedOutcome::Arrived);
    wrong_world.invocation_id = InvocationId(Uuid::new_v4());
    assert!(matches!(
        mission.accept(wrong_world),
        Err(MissionError::Fence)
    ));
    assert_eq!(mission.point().unwrap(), at);
    mission
        .accept(observed(&second, ObservedOutcome::Arrived))
        .unwrap();
}

#[test]
fn arrival_claims_must_meet_measured_stop_dwell_pose_and_budget_gates() {
    for fault in 0..7 {
        let mut mission = mission();
        let request = mission.request(12_000).unwrap();
        let at = mission.point().unwrap();
        let mut report = observed(&request, ObservedOutcome::Arrived);
        let WorkerEvent::Observed { observation } = &mut report.event else {
            unreachable!()
        };
        match fault {
            0 => observation.position_m[0] = f64::NAN,
            1 => observation.linear_velocity_mps[0] = 1.0,
            2 => observation.dwell_physics_steps = 199,
            3 => observation.orientation_wxyz = [0.0, 1.0, 0.0, 0.0],
            4 => observation.completed_physics_steps = 12_001,
            5 => observation.arrival_distance_m = 1.0,
            6 => {
                observation.position_m[0] += 1.0;
                observation.arrival_distance_m = 1.0;
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            mission.accept(report),
            Err(MissionError::InvalidObservation(_))
        ));
        assert_eq!(mission.point().unwrap(), at);
        // A current malformed report interrupts execution; no blind physical retry.
        mission.interrupted().unwrap();
        assert_eq!(mission.report().unwrap().status, MissionStatus::Interrupted);
        assert!(!mission.report().unwrap().unreported_physical_tail_known);
    }
}

#[test]
fn adverse_physical_reports_are_terminal_and_are_not_erased_by_a_reset() {
    for outcome in [
        ObservedOutcome::Fall,
        ObservedOutcome::Timeout,
        ObservedOutcome::OutOfBounds,
        ObservedOutcome::Incomplete,
        ObservedOutcome::Cancelled,
    ] {
        let mut mission = mission();
        let request = mission.request(12_000).unwrap();
        let mut report = observed(&request, outcome);
        let WorkerEvent::Observed { observation } = &mut report.event else {
            unreachable!()
        };
        observation.orientation_wxyz = [0.0, 1.0, 0.0, 0.0];
        observation.linear_velocity_mps = [2.0, 0.0, 0.0];
        if outcome == ObservedOutcome::Timeout {
            observation.completed_physics_steps = 12_000;
        }
        mission.accept(report).unwrap();
        let report = mission.report().unwrap();
        assert_eq!(
            report.status,
            if outcome == ObservedOutcome::Cancelled {
                MissionStatus::Cancelled
            } else {
                MissionStatus::Failed
            }
        );
        assert_eq!(
            report.completed_physics_steps,
            Quantity::new(if outcome == ObservedOutcome::Timeout {
                12_000
            } else {
                400
            })
        );
        assert_eq!(report.visited_a, Quantity::ZERO);
        assert_eq!(report.observations[0].outcome, outcome);
        assert!(matches!(
            mission.request(12_000),
            Err(MissionError::Terminal)
        ));
    }
}

#[test]
fn short_physical_timeout_is_not_a_wall_clock_failure() {
    let mut mission = mission();
    let request = mission.request(12_000).unwrap();
    let at = mission.point().unwrap();
    assert!(matches!(
        mission.accept(observed(&request, ObservedOutcome::Timeout)),
        Err(MissionError::InvalidObservation(_))
    ));
    assert_eq!(mission.point().unwrap(), at);
    mission.interrupted().unwrap();
    assert_eq!(mission.report().unwrap().status, MissionStatus::Interrupted);
}

#[test]
fn cancellation_closes_ready_or_pending_mission_without_inventing_physical_steps() {
    for dispatched in [false, true] {
        let mut mission = mission();
        let request = dispatched.then(|| mission.request(12_000).unwrap());
        mission.cancelled().unwrap();
        let report = mission.report().unwrap();
        assert_eq!(report.status, MissionStatus::Cancelled);
        assert_eq!(report.completed_physics_steps, Quantity::ZERO);
        if let Some(request) = request {
            assert!(matches!(
                mission.accept(observed(&request, ObservedOutcome::Arrived)),
                Err(MissionError::NoPending)
            ));
        }
    }
}

#[test]
fn clean_native_export_retains_history_and_shipped_start_for_inspection() {
    let mut mission = mission();
    let request = mission.request(12_000).unwrap();
    mission
        .accept(observed(&request, ObservedOutcome::Fall))
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let snapshot = directory.path().join("semantic.redb");
    let bytes = mission.export_semantic_snapshot(&snapshot).unwrap();
    assert!(!bytes.is_empty());
    let restored = Engine::new(Store::from_bytes(&bytes).unwrap()).unwrap();
    let reached = restored.reach(mission.point().unwrap()).unwrap();
    assert_eq!(
        reached
            .state
            .economy
            .balance(&path!("mission"), &path!("failed")),
        Quantity::new(1)
    );
    assert_eq!(
        restored.history(mission.point().unwrap()).unwrap().1.len(),
        2
    );
    assert!(matches!(
        mission.export_semantic_snapshot(&snapshot),
        Err(MissionError::ExistingSnapshot)
    ));
}

#[test]
fn protocol_roundtrip_preserves_fences_and_rejects_undeclared_fields() {
    let mut mission = mission();
    let request = mission.request(12_000).unwrap();
    let json = serde_json::to_string(&request).unwrap();
    assert_eq!(serde_json::from_str::<WorkerInput>(&json).unwrap(), request);
    let report = observed(&request, ObservedOutcome::Arrived);
    let json = serde_json::to_string(&report).unwrap();
    assert_eq!(serde_json::from_str::<WorkerOutput>(&json).unwrap(), report);
    let mut injected = serde_json::to_value(request).unwrap();
    injected["command"]["python"] = "arbitrary()".into();
    assert!(serde_json::from_value::<WorkerInput>(injected).is_err());
}
