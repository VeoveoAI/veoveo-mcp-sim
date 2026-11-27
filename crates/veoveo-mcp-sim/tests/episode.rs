//! Synthetic measurements through the real authored episode package. No physics/policy/media proof.
use axionomy_store::Store;
use serde_json::json;
use std::path::PathBuf;
use veoveo_mcp_sim::{episode::EpisodeMission, *};
fn mission() -> EpisodeMission {
    let source = PathBuf::from(
        std::env::var_os("VEOVEO_SIM_EPISODE_SOURCE")
            .expect("set VEOVEO_SIM_EPISODE_SOURCE to the authored mission package"),
    );
    let files = veoveo_mcp_sim::source::read(&source).unwrap();
    let spec = EpisodeSpec {
        input_root: "/private/fixture".into(),
        scene: "/private/fixture/plane.usda".into(),
        robot_asset: "/private/fixture/model.usd".into(),
        native_task: "Fixture-Installed-v0".into(),
        presets: vec!["default".into()],
        controller_checkpoint_path: "/private/fixture/policy.pt".into(),
        controller_contract: EpisodeControllerContract {
            native_task: "Fixture-Installed-v0".into(),
            checkpoint_sha256: "ab".repeat(32),
            presets: vec!["default".into()],
            interface: json!({"synthetic":true}),
            policies: vec![],
            producer: json!({"synthetic":true}),
        },
        native_bindings: vec![],
        policies: vec![],
        command_settings: vec![],
        goal: EpisodeGoal {
            command: "goal".into(),
            reached: "reached".into(),
            position: "position_w".into(),
        },
        robot: "robot".into(),
        physics_dt_ns: 5000000,
        policy_decimation: 4,
        seed: 17,
        collision_buffers: EpisodeBuffers {
            max_triangle_pairs: 1250000,
            rigid_contact_max: 62500,
        },
        camera: EpisodeCamera {
            eye_offset_m: [-0.55, -0.65, 1.65],
            target_offset_m: [0.15, 0., 0.1],
        },
    };
    let mut mission = EpisodeMission::create(
        &files,
        Store::memory().unwrap(),
        InvocationId(uuid::Uuid::new_v4()),
        spec,
        "cd".repeat(32),
    )
    .unwrap();
    let initial = mission.initialize();
    mission.ready(WorkerOutput {protocol_version:PROTOCOL_VERSION,invocation_id:initial.invocation_id,event:WorkerEvent::EpisodeReady {inputs:json!({"nativeTask":"Fixture-Installed-v0","presets":["default"],"seed":17,"physicsDtNs":5000000,"policyDecimation":4,"modelSha256":"cd".repeat(32),"checkpointSha256":"ab".repeat(32),"physicsBackend":"newton_mujoco_warp","solverUseMujocoCpu":false})}}).unwrap();
    mission
}
fn observation(outcome: ObservedOutcome) -> EpisodeObservation {
    EpisodeObservation {
        sequence: Sequence(1),
        action: "navigate".into(),
        outcome,
        completed_physics_steps: 12,
        policy_decisions: 3,
        goal_reached: outcome == ObservedOutcome::Arrived,
        position_m: [0.81, 0., 0.3],
        orientation_wxyz: [1., 0., 0., 0.],
        linear_velocity_mps: [0., 0., 0.],
        goal_position_m: [1., 0., 0.],
        goal_distance_m: 0.19,
        terminal_terms: vec![],
    }
}
#[test]
fn native_goal_observation_is_terminal_and_keeps_exact_accepted_point() {
    let mut mission = mission();
    let request = mission.request(4000).unwrap();
    assert!(matches!(
        request.command,
        WorkerCommand::NavigateEpisode {
            max_physics_steps: 4000,
            ..
        }
    ));
    let point = mission
        .accept(WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: request.invocation_id,
            event: WorkerEvent::EpisodeObserved {
                observation: observation(ObservedOutcome::Arrived),
            },
        })
        .unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert_eq!(report.completed_physics_steps.to_string(), "12");
    assert_eq!(report.observations[0].semantic_rate, "course/goal-reached");
    assert_eq!(
        report.observations[0].accepted_point,
        axionomy_studio_api::PointId::from(point).to_string()
    );
    assert!(mission.request(4000).is_err());
    let value = serde_json::to_value(report).unwrap();
    assert_eq!(value["observations"][0]["goalReached"], true);
    assert_eq!(value["observations"][0]["policyDecisions"], 3);
}
#[test]
fn timeout_cancel_and_wrong_invocation_never_manufacture_arrival() {
    for (outcome, status) in [
        (ObservedOutcome::Timeout, MissionStatus::Failed),
        (ObservedOutcome::Cancelled, MissionStatus::Cancelled),
        (ObservedOutcome::Incomplete, MissionStatus::Interrupted),
    ] {
        let mut mission = mission();
        let request = mission.request(4000).unwrap();
        let mut reply = WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: InvocationId(uuid::Uuid::new_v4()),
            event: WorkerEvent::EpisodeObserved {
                observation: observation(outcome),
            },
        };
        assert!(mission.accept(reply.clone()).is_err());
        reply.invocation_id = request.invocation_id;
        mission.accept(reply).unwrap();
        let report = mission.report().unwrap();
        assert_eq!(report.status, status);
        assert!(!report.observations[0].goal_reached);
    }
}
