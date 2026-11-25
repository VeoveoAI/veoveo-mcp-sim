//! Synthetic measurement fixtures over the real project's native Axionomy/Rhai.
//! These tests do not qualify a controller, contact dynamics, or GPU inference.
use axionomy::Quantity;
use axionomy_engine::{Engine, source};
use axionomy_store::Store;
use std::path::PathBuf;
use veoveo_mcp_sim::{motion::MotionMission, *};
fn files() -> source::SourceFiles {
    veoveo_mcp_sim::source::read(&PathBuf::from(
        std::env::var_os("VEOVEO_SIM_MOTION_SOURCE")
            .expect("set VEOVEO_SIM_MOTION_SOURCE to the admitted locomotion source subtree"),
    ))
    .unwrap()
}
fn world() -> WorldSpec {
    WorldSpec {
        native_task: "Fixture-Installed-v0".into(),
        controller_contract: ControllerContract {
            native_task: "Fixture-Installed-v0".into(),
            checkpoint_sha256: "ab".repeat(32).try_into().unwrap(),
            interface: serde_json::json!({"synthetic":true}),
            observation_count: 45,
        },
        control_mode: ControlMode::BodyVelocity,
        stage_path: "/private/run/open-court.usda".into(),
        robot_prim: "/World/Robot".into(),
        robot_asset_path:
            "/private/run/library/robots/unitree/go2_description/urdf/go2_description.urdf".into(),
        spawn_position_m: [0., 0., 0.42],
        spawn_orientation_wxyz: [1., 0., 0., 0.],
        waypoints: Default::default(),
        physics_dt_ns: 5_000_000,
        policy_decimation: 4,
        seed: 17,
        controller_checkpoint_path: "/private/run/controller.pt".into(),
        acceptance: Acceptance {
            arrival_radius_m: 0.3,
            stopped_speed_mps: 0.1,
            dwell_physics_steps: 200,
            minimum_body_up_z: 0.7,
        },
    }
}
fn mission() -> MotionMission {
    let mut mission = MotionMission::create(
        &files(),
        Store::memory().unwrap(),
        InvocationId(uuid::Uuid::new_v4()),
        world(),
    )
    .unwrap();
    let initial = mission.initialize();
    mission
        .ready(WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: initial.invocation_id,
            event: WorkerEvent::Ready {
                waypoints: Default::default(),
            },
        })
        .unwrap();
    mission
}
fn measurement(request: &WorkerInput) -> MotionObservation {
    let WorkerCommand::Control {
        sequence,
        action,
        max_physics_steps,
        ..
    } = &request.command
    else {
        panic!("not native motion")
    };
    let displacement = if action == "forward" { 0.60 } else { 0. };
    let yaw = if action == "turn" { 0.60 } else { 0. };
    MotionObservation {
        sequence: *sequence,
        action: action.clone(),
        outcome: MotionOutcome::Completed,
        elapsed_steps: *max_physics_steps,
        upright_slow_dwell_steps: if action == "stand" || action == "stop" {
            200
        } else {
            0
        },
        displacement_along_start_m: displacement,
        signed_yaw_rad: yaw,
        start_position_m: [0., 0., 0.32],
        start_orientation_wxyz: [1., 0., 0., 0.],
        position_m: [displacement, 0., 0.32],
        orientation_wxyz: [1., 0., 0., 0.],
        linear_velocity_mps: [0., 0., 0.],
        fell: false,
        out_of_bounds: false,
    }
}
fn reply(request: &WorkerInput, observation: MotionObservation) -> WorkerOutput {
    WorkerOutput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: request.invocation_id,
        event: WorkerEvent::Controlled { observation },
    }
}
#[test]
fn ordinary_native_motion_order_and_success_are_owned_by_the_project() {
    let mut mission = mission();
    for action in ["stand", "forward", "turn", "stop"] {
        let request = mission.request(1000).unwrap();
        let WorkerCommand::Control { action: actual, .. } = &request.command else {
            panic!("not motion")
        };
        assert_eq!(actual, action);
        mission
            .accept(reply(&request, measurement(&request)))
            .unwrap();
    }
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert!(report.unreported_physical_tail_known);
    assert_eq!(report.completed_physics_steps, Quantity::new(3000));
    assert_eq!(report.observations.len(), 4);
    assert_eq!(report.observations[1].semantic_rate, "observe/forward/pass");
    assert!(mission.request(1000).is_err());
}
#[test]
fn partial_cancel_is_measured_and_fenced_once_in_native_history() {
    let mut mission = mission();
    let request = mission.request(1000).unwrap();
    let mut observed = measurement(&request);
    observed.outcome = MotionOutcome::Cancelled;
    observed.elapsed_steps = 77;
    observed.upright_slow_dwell_steps = 0;
    let valid = reply(&request, observed);
    let mut stale = valid.clone();
    stale.invocation_id = InvocationId(uuid::Uuid::new_v4());
    assert!(mission.accept(stale).is_err());
    mission.accept(valid.clone()).unwrap();
    assert!(mission.accept(valid).is_err());
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Cancelled);
    assert_eq!(report.completed_physics_steps, Quantity::new(77));
    assert_eq!(report.observations.len(), 1);
    assert!(!report.unreported_physical_tail_known);
}
#[test]
fn a_real_adverse_outcome_is_accepted_as_failure_not_rejected_away() {
    let mut mission = mission();
    let request = mission.request(1000).unwrap();
    let mut observed = measurement(&request);
    observed.outcome = MotionOutcome::Fall;
    observed.elapsed_steps = 47;
    observed.upright_slow_dwell_steps = 0;
    observed.position_m[2] = 0.1;
    observed.orientation_wxyz = [0., 1., 0., 0.];
    observed.fell = true;
    mission.accept(reply(&request, observed)).unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Failed);
    assert_eq!(report.completed_physics_steps, Quantity::new(47));
    assert_eq!(report.observations[0].semantic_rate, "observe/stand/fail");
    assert_eq!(report.observations[0].outcome, MotionOutcome::Fall);
}
#[test]
fn lifecycle_interruption_does_not_invent_unmeasured_steps() {
    let mut mission = mission();
    mission.request(1000).unwrap();
    mission.interrupted().unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Interrupted);
    assert_eq!(report.completed_physics_steps, Quantity::ZERO);
    assert!(report.observations.is_empty());
    assert!(!report.unreported_physical_tail_known);
}
#[test]
fn native_classification_boundaries_are_exercised_from_the_actual_script() {
    let store = Store::memory().unwrap();
    source::build(&files()).unwrap().export(&store).unwrap();
    let engine = Engine::new(store).unwrap();
    let request = WorkerInput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: InvocationId(uuid::Uuid::new_v4()),
        command: WorkerCommand::Control {
            sequence: Sequence(1),
            action: "stand".into(),
            velocity_mps_radps: [0., 0., 0.],
            max_physics_steps: 1000,
        },
    };
    let classify = |action: &str, observation: MotionObservation| {
        let value = rhai::serde::to_dynamic(observation).unwrap();
        engine
            .call::<rhai::ImmutableString>(
                &"locomotion".parse().unwrap(),
                "classify",
                (action.to_owned(), value),
            )
            .unwrap()
            .to_string()
    };
    let mut o = measurement(&request);
    o.upright_slow_dwell_steps = 199;
    assert_eq!(classify("stand", o.clone()), "fail");
    o.upright_slow_dwell_steps = 200;
    assert_eq!(classify("stand", o.clone()), "pass");
    o.elapsed_steps = 600;
    o.displacement_along_start_m = 0.59999;
    assert_eq!(classify("forward", o.clone()), "fail");
    o.displacement_along_start_m = 0.60;
    assert_eq!(classify("forward", o.clone()), "pass");
    o.elapsed_steps = 400;
    o.signed_yaw_rad = 0.59999;
    assert_eq!(classify("turn", o.clone()), "fail");
    o.signed_yaw_rad = 0.60;
    assert_eq!(classify("turn", o), "pass");
}

#[cfg(feature = "server")]
#[test]
fn native_four_command_report_satisfies_the_unchanged_evidence_predicate() {
    use veoveo_mcp_sim::{
        admission::{InputFile, Inputs, SelectedInputs, SelectedRobot, SourceIdentity},
        api::{GitRevision, MatchController},
        facts::{RuntimeFacts, WorkerIdentity},
    };
    // Metadata and physical observations are synthetic fixtures. The report and
    // point come from the actual project package and its native four-command history.
    let source: SourceIdentity = serde_json::from_value(
        serde_json::json!({"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"/"}),
    )
    .unwrap();
    let file = |path: &str| InputFile {
        logical_path: path.into(),
        source: source.clone(),
        source_path: path.into(),
        address: "synthetic-address".into(),
        sha256: "ef".repeat(32).try_into().unwrap(),
        size: 1,
    };
    let robot = SelectedRobot {
        name: "Synthetic source model".into(),
        asset: file("library/robots/vendor/model/urdf/model.urdf"),
        package_files: vec![file("library/robots/vendor/model/urdf/model.urdf")],
        source_manifest: None,
        manifest_matches_package: true,
    };
    let selection = SelectedInputs {
        scenario: file("scenarios/ordinary.json"),
        mission_name: None,
        mission: file("missions/locomotion/package.rhai"),
        robot: Some(robot.clone()),
        participants: Default::default(),
        scene: Some(file("open-court.usda")),
    };
    let controller: MatchController = serde_json::from_value(serde_json::json!({"controller":"019a5b30-0000-7000-8000-000000000001","controllerSha256":"12".repeat(32),"evidenceReport":"019a5b30-0000-7000-8000-000000000002"})).unwrap();
    let facts = RuntimeFacts {
        server_source: source.clone(),
        runtime_image: format!("registry/runtime@sha256:{}", "34".repeat(32)),
        axionomy_revision: veoveo_mcp_sim::facts::AXIONOMY_REVISION
            .to_owned()
            .try_into()
            .unwrap(),
        worker: WorkerIdentity {
            worker_revision_label: "synthetic".into(),
            worker_files_sha256: Default::default(),
            python: "3.12.12".into(),
            packages: Default::default(),
            isaaclab_revision: GitRevision::try_from("ab".repeat(20)).unwrap(),
            robot_lab_revision: "cd".repeat(20).try_into().unwrap(),
            confine_revision: "ef".repeat(20).try_into().unwrap(),
        },
    };
    let inputs = Inputs {
        project: source.clone(),
        library: source,
        controller_size: 1,
        files: vec![
            selection.scenario.clone(),
            selection.mission.clone(),
            selection.scene.clone().unwrap(),
            robot.asset.clone(),
        ],
    };
    let envelope = |motion: &veoveo_mcp_sim::motion::MotionReport| serde_json::json!({"taskId":motion.invocation_id,"invocationId":motion.invocation_id,"selection":selection,"inputs":inputs,"controller":{"artifact":controller.controller,"sha256":controller.controller_sha256},"executables":facts,"replay":{"arguments":{"scenario":"scenarios/ordinary.json"}},"executionGateClosed":false,"physical":{"executionOutcome":"finished","workerExitSuccess":true,"workerCleanup":"stdin_closed_exited","infrastructureError":null,"mission":motion}});
    let check = |motion: &veoveo_mcp_sim::motion::MotionReport| {
        validate_motion_evidence_fixture(&envelope(motion), &robot, &controller, &facts)
    };
    let mut complete = mission();
    for _ in 0..4 {
        let request = complete.request(1000).unwrap();
        complete
            .accept(reply(&request, measurement(&request)))
            .unwrap();
    }
    let report = complete.report().unwrap();
    assert!(check(&report).is_ok());
    let mut unknown = report.clone();
    unknown.unreported_physical_tail_known = false;
    assert!(check(&unknown).is_err());
    let mut pending = mission();
    pending.request(1000).unwrap();
    assert!(!pending.report().unwrap().unreported_physical_tail_known);
    assert!(check(&pending.report().unwrap()).is_err());
    for reason in ["cancelled", "interrupted"] {
        let mut partial = mission();
        let request = partial.request(1000).unwrap();
        partial
            .accept(reply(&request, measurement(&request)))
            .unwrap();
        if reason == "cancelled" {
            partial.cancelled().unwrap();
        } else {
            partial.interrupted().unwrap();
        }
        let report = partial.report().unwrap();
        assert!(!report.unreported_physical_tail_known);
        assert!(check(&report).is_err());
    }
}
