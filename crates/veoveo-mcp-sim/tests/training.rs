//! Synthetic optimizer-result fixtures over the real native project package.
//! This checks semantics and fencing, not optimizer execution or controller fitness.
use axionomy::Quantity;
use axionomy_store::Store;
use serde_json::json;
use std::path::PathBuf;
use veoveo_mcp_sim::{training::TrainingMission, *};
fn setup() -> TrainingMission {
    setup_weight(None)
}
fn setup_weight(wheel: Option<f64>) -> TrainingMission {
    let files = veoveo_mcp_sim::source::read(&PathBuf::from(
        std::env::var_os("VEOVEO_SIM_TRAINING_SOURCE").expect(
            "set VEOVEO_SIM_TRAINING_SOURCE to the native missions/training source subtree",
        ),
    ))
    .unwrap();
    let mut mission = TrainingMission::create(
        &files,
        Store::memory().unwrap(),
        InvocationId(uuid::Uuid::new_v4()),
        TrainingSpec {
            native_task: "Fixture-Installed-v0".into(),
            input_root: "/private/job/inputs".into(),
            robot_asset_path: if wheel.is_some() {
                "/private/job/inputs/library/robots/unitree/go2w_description/urdf/go2w_description.urdf".into()
            } else {
                "/private/job/inputs/library/robots/unitree/a1_description/urdf/a1.urdf".into()
            },
            seed: 17,
            num_envs: 256,
            max_iterations: 25,
            rel_standing_envs: None,
            wheel_vel_penalty_weight: wheel,
        },
        "ab".repeat(32),
    )
    .unwrap();
    let init = mission.initialize();
    assert!(matches!(
        init.command,
        WorkerCommand::InitializeTraining { .. }
    ));
    let mut inputs = json!({"robotUrdfSha256":"ab".repeat(32),"seed":17,"numEnvs":256,"maxIterations":25,
        "physicsBackend":"newton_mujoco_warp","solverUseMujocoCpu":false,"terrain":"native_registered_flat_plane",
        "projectUsdSceneConsumed":false,"nativeTask":"synthetic-native-task-name",
        "standingCommandSampling":{"requested":null,"nativeDefault":0.02,"effective":0.02,"semantics":"native_command_resampling_probability"}});
    if let Some(weight) = wheel {
        let names = [
            "FR_foot_joint",
            "FL_foot_joint",
            "RR_foot_joint",
            "RL_foot_joint",
        ];
        inputs["nativeActionContract"] = json!([{"name":"joint_vel","class":"JointVelocityAction","dimensions":4,"jointOrder":names}]);
        inputs["wheelVelocityPenalty"] = json!({"requested":weight,"nativeDefault":0.0,"effective":weight,"appliedTerm":true,
            "semantics":"native_measured_wheel_velocity_standing_and_first_air","function":"robot_lab.tasks.manager_based.locomotion.velocity.mdp.rewards.wheel_vel_penalty",
            "functionSourceSha256":"cd".repeat(32),"integration":"native_reward_manager_weight_times_step_dt","rewardStepSeconds":0.02,"physicsDtNs":5000000,"policyDecimation":4,
            "gating":{"commandName":"base_velocity","commandThreshold":0.1,"velocityThresholdMps":0.5,"sensorName":"contact_forces"},"wheelActionJointNames":names,
            "resolvedRewardJointNames":names,"resolvedContactBodyNames":["FR_foot","FL_foot","RR_foot","RL_foot"],"contactUpdatePeriodSeconds":0.005,"contactTracksAirTime":true,"activeNativeRewardWeights":{"wheel_vel_penalty":weight}});
    }
    mission
        .ready(WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: init.invocation_id,
            event: WorkerEvent::TrainingReady { inputs },
        })
        .unwrap();
    mission
}
fn observation(request: &WorkerInput, outcome: TrainingOutcome, iterations: u64) -> WorkerOutput {
    WorkerOutput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: request.invocation_id,
        event: WorkerEvent::Trained {
            observation: TrainingObservation {
                sequence: Sequence(1),
                action: "train".into(),
                outcome,
                iterations,
                last_native_iteration: iterations.checked_sub(1),
                learner_wall_seconds: 1.5,
                checkpoint: (iterations > 0).then(|| CheckpointObservation {
                    path: "training/checkpoint.pt".into(),
                    sha256: "cd".repeat(32),
                    size: 100,
                }),
                diagnostic: None,
            },
        },
    }
}
#[test]
fn real_package_commits_one_learning_request_and_exact_measured_iterations() {
    let mut mission = setup();
    let request = mission.request(0).unwrap();
    assert!(matches!(
        request.command,
        WorkerCommand::Train {
            sequence: Sequence(1)
        }
    ));
    let reply = observation(&request, TrainingOutcome::Completed, 25);
    let mut stale = reply.clone();
    stale.invocation_id = InvocationId(uuid::Uuid::new_v4());
    assert!(mission.accept(stale).is_err());
    mission.accept(reply.clone()).unwrap();
    assert!(mission.accept(reply).is_err());
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert_eq!(report.completed_iterations, Quantity::new(25));
    assert_eq!(report.observations[0].semantic_rate, "observe/completed");
    assert!(report.unreported_learner_tail_known);
    let dir = tempfile::tempdir().unwrap();
    let bytes = mission.export(&dir.path().join("semantic.redb")).unwrap();
    let store = Store::from_bytes(&bytes).unwrap();
    let engine = axionomy_engine::Engine::new(store).unwrap();
    assert!(engine.reach(report.point).is_ok());
}
#[test]
fn partial_cancel_and_first_update_failure_remain_native_attempts() {
    for (outcome, iterations, status) in [
        (TrainingOutcome::Cancelled, 7, MissionStatus::Cancelled),
        (TrainingOutcome::Failed, 0, MissionStatus::Failed),
    ] {
        let mut mission = setup();
        let request = mission.request(0).unwrap();
        mission
            .accept(observation(&request, outcome, iterations))
            .unwrap();
        let report = mission.report().unwrap();
        assert_eq!(report.status, status);
        assert_eq!(report.completed_iterations, Quantity::new(iterations));
    }
}
#[test]
fn missing_worker_result_never_fabricates_completed_optimizer_updates() {
    let mut mission = setup();
    mission.request(0).unwrap();
    mission.interrupted().unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Interrupted);
    assert_eq!(report.completed_iterations, Quantity::new(0));
    assert!(report.observations.is_empty());
    assert!(!report.unreported_learner_tail_known);
    let mut before = setup();
    before.cancelled().unwrap();
    assert_eq!(before.report().unwrap().status, MissionStatus::Cancelled);
}

#[test]
fn native_training_package_retains_selected_wheel_term_without_changing_learning_lifecycle() {
    let mut mission = setup_weight(Some(-0.01));
    let request = mission.request(0).unwrap();
    mission
        .accept(observation(&request, TrainingOutcome::Completed, 25))
        .unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert_eq!(report.completed_iterations, Quantity::new(25));
    assert_eq!(
        report.training_inputs.as_ref().unwrap()["wheelVelocityPenalty"]["effective"],
        json!(-0.01)
    );
    assert_eq!(
        report.training_inputs.as_ref().unwrap()["wheelVelocityPenalty"]["semantics"],
        json!("native_measured_wheel_velocity_standing_and_first_air")
    );
    assert_eq!(report.observations.len(), 1);
}
