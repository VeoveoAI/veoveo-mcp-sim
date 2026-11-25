//! Synthetic paired measurements against real project Rhai, not paired-world physics.
use axionomy::Quantity;
use axionomy_engine::{Engine, source};
use axionomy_store::Store;
use veoveo_mcp_sim::{game::*, *};
fn files() -> source::SourceFiles {
    source::SourceFiles::from_iter(
        veoveo_mcp_sim::source::read(&std::path::PathBuf::from(
            std::env::var_os("VEOVEO_SIM_TAG_SOURCE")
                .expect("set VEOVEO_SIM_TAG_SOURCE to missions/tag"),
        ))
        .unwrap(),
    )
}
fn mission(trial: u8) -> GameMission {
    GameMission::create(
        &files(),
        Store::memory().unwrap(),
        InvocationId(uuid::Uuid::new_v4()),
        trial,
        17,
        5_000_000,
    )
    .unwrap()
}
fn participant(x: f64, blue: bool) -> ParticipantObservation {
    ParticipantObservation {
        start_position_m: [x, 0., 0.32],
        position_m: [x, 0., 0.32],
        start_orientation_wxyz: if blue {
            [0., 0., 0., 1.]
        } else {
            [1., 0., 0., 0.]
        },
        orientation_wxyz: if blue {
            [0., 0., 0., 1.]
        } else {
            [1., 0., 0., 0.]
        },
        linear_velocity_mps: [0.; 3],
        fell: false,
        out_of_bounds: false,
    }
}
fn observed(c: &PairCommand) -> PairObservation {
    observed_after(c, None)
}
fn observed_after(c: &PairCommand, previous: Option<&PairObservation>) -> PairObservation {
    let mut red = participant(0., false);
    let mut blue = participant(1.2, true);
    if let Some(previous) = previous {
        for (current, previous) in [(&mut red, &previous.red), (&mut blue, &previous.blue)] {
            current.start_position_m = previous.position_m;
            current.position_m = previous.position_m;
            current.start_orientation_wxyz = previous.orientation_wxyz;
            current.orientation_wxyz = previous.orientation_wxyz;
        }
    }
    if c.red.choice == "advance" {
        red.position_m[0] += 0.2;
    }
    if c.blue.choice == "advance" {
        blue.position_m[0] -= 0.2;
    }
    PairObservation {
        invocation: c.invocation,
        trial: c.trial,
        sequence: c.sequence,
        round: c.round,
        start_physics_step: c.start_physics_step,
        end_physics_step: c.start_physics_step + c.max_physics_steps,
        outcome: IntervalOutcome::Completed,
        red,
        blue,
    }
}
#[test]
fn native_strategy_scores_both_same_interval_participants_and_finishes_twelve_rounds() {
    let mut mission = mission(0);
    let mut previous = None;
    for round in 0..12 {
        let c = mission.request(400).unwrap().unwrap();
        assert_eq!(c.round, round);
        let expected = if round % 3 == 0 { "advance" } else { "tag" };
        assert_eq!(c.red.choice, expected);
        assert_eq!(c.blue.choice, expected);
        assert_eq!(
            c.red.forward_mps,
            if expected == "advance" { 0.4 } else { 0. }
        );
        let observation = observed_after(&c, previous.as_ref());
        mission.accept(observation.clone()).unwrap();
        previous = Some(observation);
    }
    assert!(mission.request(400).unwrap().is_none());
    let report = mission.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert_eq!(report.played_rounds, Quantity::new(12));
    assert_eq!(report.red_score, Quantity::new(8));
    assert_eq!(report.blue_score, Quantity::new(8));
    assert_eq!(report.completed_physics_steps, Quantity::new(4800));
    assert_eq!(report.observations.len(), 12);
    assert_eq!(report.physics_dt_ns, 5_000_000);
}

#[test]
fn installed_physical_capability_accepts_project_decision_names_and_shared_slot_results() {
    let renamed = files()
        .into_iter()
        .map(|(path, text)| {
            (
                path,
                // The fixture also uses this decision name as a Rhai variable.
                text.replace("advance", "survey_pass")
                    .replace("\"Red\"", "\"Survey north\""),
            )
        })
        .collect();
    let mut mission = GameMission::create(
        &renamed,
        Store::memory().unwrap(),
        InvocationId(uuid::Uuid::new_v4()),
        0,
        17,
        5_000_000,
    )
    .unwrap();
    let command = mission.request(400).unwrap().unwrap();
    assert_eq!(command.red.choice, "survey_pass");
    assert_eq!(command.blue.choice, "survey_pass");
    assert!(!command.request_points.is_empty());
    mission.accept(observed(&command)).unwrap();
    let report = mission.report().unwrap();
    assert_eq!(report.red_label, "Survey north");
    let accepted = &report.observations[0];
    assert_ne!(accepted.red_point, accepted.blue_point);
    assert!(accepted.red_semantic_rate.contains("survey_pass"));
    assert_eq!(accepted.request_points, command.request_points);
}
#[test]
fn stale_cross_trial_duplicate_and_invalid_blue_never_half_accept_a_pair() {
    let mut mission = mission(1);
    let c = mission.request(400).unwrap().unwrap();
    let original = mission.report().unwrap().point;
    let good = observed(&c);
    let mut cross = good.clone();
    cross.trial = 0;
    assert!(mission.accept(cross).is_err());
    let mut stale = good.clone();
    stale.sequence = Sequence(99);
    assert!(mission.accept(stale).is_err());
    let mut malformed = good.clone();
    malformed.blue.position_m[0] = f64::NAN;
    assert!(mission.accept(malformed).is_err());
    assert_eq!(mission.report().unwrap().point, original);
    mission.accept(good.clone()).unwrap();
    assert!(mission.accept(good).is_err());
}
#[test]
fn partial_cancel_retains_both_measured_clocks_without_scoring_or_completing_a_round() {
    let mut mission = mission(2);
    let c = mission.request(400).unwrap().unwrap();
    let mut o = observed(&c);
    o.outcome = IntervalOutcome::Cancelled;
    o.end_physics_step = 77;
    mission.accept(o).unwrap();
    let r = mission.report().unwrap();
    assert_eq!(r.status, MissionStatus::Cancelled);
    assert_eq!(r.completed_physics_steps, Quantity::new(77));
    assert_eq!(r.played_rounds, Quantity::ZERO);
    assert_eq!(r.red_score, Quantity::ZERO);
    assert_eq!(
        r.observations[0].red_semantic_rate,
        "observe/red/advance/blocked"
    );
    assert_eq!(
        r.observations[0].blue_semantic_rate,
        "observe/blue/advance/blocked"
    );
}
#[test]
fn adverse_early_interval_keeps_both_participants_and_interrupts_the_trial() {
    let mut mission = mission(3);
    let c = mission.request(400).unwrap().unwrap();
    let mut o = observed(&c);
    o.end_physics_step = 47;
    o.red.fell = true;
    o.red.orientation_wxyz = [0., 1., 0., 0.];
    o.red.position_m[2] = 0.1;
    mission.accept(o).unwrap();
    let r = mission.report().unwrap();
    assert_eq!(r.status, MissionStatus::Interrupted);
    assert_eq!(r.completed_physics_steps, Quantity::new(47));
    assert!(r.observations[0].physical.red.fell);
    assert!(!r.observations[0].physical.blue.fell);
    assert_eq!(r.red_score, Quantity::ZERO);
    assert_eq!(r.blue_score, Quantity::ZERO);
}
#[test]
fn four_trial_refs_are_independent_even_in_one_native_store() {
    let store = Store::memory().unwrap();
    let invocation = InvocationId(uuid::Uuid::new_v4());
    let mut first =
        GameMission::create(&files(), store.clone(), invocation, 0, 17, 5_000_000).unwrap();
    let second =
        GameMission::create(&files(), store.clone(), invocation, 1, 17, 5_000_000).unwrap();
    first.halt("cancelled").unwrap();
    assert_eq!(first.report().unwrap().status, MissionStatus::Cancelled);
    assert_eq!(second.report().unwrap().status, MissionStatus::Ready);
    assert!(GameMission::create(&files(), store, invocation, 4, 17, 5_000_000).is_err());
}
#[derive(Clone, serde::Serialize)]
struct Measurement {
    outcome: &'static str,
    elapsed_steps: u64,
    displacement_along_start_m: f64,
    separation_m: f64,
    self_body_up_z: f64,
    self_height_m: f64,
    self_fell: bool,
    self_out_of_bounds: bool,
    opponent_body_up_z: f64,
    opponent_height_m: f64,
    opponent_fell: bool,
    opponent_out_of_bounds: bool,
}
#[test]
fn project_classifies_exact_proximity_movement_and_upright_boundaries() {
    let store = Store::memory().unwrap();
    source::build(&files()).unwrap().export(&store).unwrap();
    let engine = Engine::new(store).unwrap();
    let classify = |choice: &str, m: &Measurement| {
        engine
            .call::<rhai::ImmutableString>(
                &"tag".parse().unwrap(),
                "classify",
                (choice.to_owned(), rhai::serde::to_dynamic(m).unwrap()),
            )
            .unwrap()
            .to_string()
    };
    let mut m = Measurement {
        outcome: "completed",
        elapsed_steps: 400,
        displacement_along_start_m: 0.15,
        separation_m: 1.,
        self_body_up_z: 0.7,
        self_height_m: 0.15,
        self_fell: false,
        self_out_of_bounds: false,
        opponent_body_up_z: 0.7,
        opponent_height_m: 0.15,
        opponent_fell: false,
        opponent_out_of_bounds: false,
    };
    assert_eq!(classify("tag", &m), "tagged");
    m.separation_m = 1.00001;
    assert_eq!(classify("tag", &m), "missed");
    assert_eq!(classify("advance", &m), "moved");
    m.displacement_along_start_m = 0.14999;
    assert_eq!(classify("advance", &m), "blocked");
    m.opponent_body_up_z = 0.69999;
    assert_eq!(classify("tag", &m), "blocked");
    m.opponent_body_up_z = 0.7;
    m.self_fell = true;
    assert_eq!(classify("hold", &m), "blocked");
    m.self_fell = false;
    m.elapsed_steps = 399;
    assert_eq!(classify("tag", &m), "blocked");
}

#[test]
fn clock_and_continuity_cannot_be_changed_between_shared_intervals() {
    assert!(
        GameMission::create(
            &files(),
            Store::memory().unwrap(),
            InvocationId(uuid::Uuid::new_v4()),
            0,
            17,
            1_000_000
        )
        .is_err()
    );
    let mut mission = mission(0);
    let first = mission.request(400).unwrap().unwrap();
    assert_eq!(first.physics_dt_ns, 5_000_000);
    let actual = observed(&first);
    mission.accept(actual.clone()).unwrap();
    let second = mission.request(400).unwrap().unwrap();
    let valid = observed_after(&second, Some(&actual));
    let mut teleported = valid.clone();
    teleported.red.start_position_m[0] += 1.;
    assert!(mission.accept(teleported).is_err());
    let mut bad_clock = valid.clone();
    bad_clock.start_physics_step += 1;
    assert!(mission.accept(bad_clock).is_err());
    mission.accept(valid).unwrap();
}

#[test]
fn four_trial_refs_in_one_native_store_export_independent_actual_points() {
    let store = Store::memory().unwrap();
    let invocation = InvocationId(uuid::Uuid::new_v4());
    let mut trials = (0..4)
        .map(|trial| {
            GameMission::create(
                &files(),
                store.clone(),
                invocation,
                trial,
                [17, 27183, 31415, 16180][trial as usize],
                5_000_000,
            )
            .unwrap()
        })
        .collect::<Vec<_>>();
    for (index, trial) in trials.iter_mut().enumerate() {
        let command = trial.request(400).unwrap().unwrap();
        let mut observation = observed(&command);
        if index == 3 {
            observation.outcome = IntervalOutcome::Cancelled;
            observation.end_physics_step = observation.start_physics_step + 77;
        }
        trial.accept(observation).unwrap();
    }
    let reports = trials
        .iter()
        .map(|trial| trial.report().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(reports[0].completed_physics_steps, Quantity::new(400));
    assert_eq!(reports[3].completed_physics_steps, Quantity::new(77));
    assert_eq!(reports[3].status, MissionStatus::Cancelled);
    let directory = tempfile::tempdir().unwrap();
    let bytes = trials[0]
        .export(&directory.path().join("snapshot.redb"))
        .unwrap();
    let engine = Engine::new(Store::from_bytes(&bytes).unwrap()).unwrap();
    let package: axionomy_engine::PackagePath = "tag".parse().unwrap();
    let refs = engine.named_under(&package).unwrap();
    for (index, report) in reports.iter().enumerate() {
        let name: axionomy_store::RefPath =
            format!("tag/live/{}/trial-{index:04}", invocation.0.simple())
                .parse()
                .unwrap();
        assert_eq!(engine.referred(&name).unwrap(), report.point);
        assert!(refs.refs.contains(&name));
        engine.reach(report.point).unwrap();
    }
}

fn batch_fixture() -> (GameBatch, PairWorldSpec) {
    let root = std::path::PathBuf::from("/private/synthetic-paired-fixture");
    let spec = |name: &str| PairParticipantSpec {
        native_task: "Fixture-Installed-v0".into(),
        controller_contract: ControllerContract {
            native_task: "Fixture-Installed-v0".into(),
            checkpoint_sha256: "ab".repeat(32),
            interface: serde_json::json!({"synthetic":true}),
            observation_count: 45,
        },
        robot_asset_path: root.join("library/go2.urdf"),
        controller_checkpoint_path: root.join(format!("{name}.pt")),
        robot_prim: format!(
            "/World/Robots/{}",
            if name == "red" { "Red" } else { "Blue" }
        ),
        spawn_prim: format!(
            "/World/Spawns/{}",
            if name == "red" { "Red" } else { "Blue" }
        ),
    };
    let world = PairWorldSpec {
        stage_path: root.join("court.usda"),
        input_root: root.clone(),
        participants: PairParticipants {
            red: spec("red"),
            blue: spec("blue"),
        },
        trial_seeds: [17, 27183, 31415, 16180],
        spawn_yaw_jitter_degrees: 5.,
        seed: 17,
        physics_dt_ns: 5_000_000,
        policy_decimation: 4,
    };
    let batch = GameBatch::create(
        &files(),
        Store::memory().unwrap(),
        InvocationId(uuid::Uuid::new_v4()),
        world.clone(),
        PairParticipants {
            red: "ab".repeat(32),
            blue: "ab".repeat(32),
        },
        PairParticipants {
            red: "cd".repeat(32),
            blue: "cd".repeat(32),
        },
        PairParticipants {
            red: participant(0., false),
            blue: participant(1.2, true),
        },
    )
    .unwrap();
    (batch, world)
}
fn batch_ready(batch: &GameBatch, world: &PairWorldSpec) -> WorkerOutput {
    let initial = (0..4).map(|index| {
        let participants = [("red", participant(0.,false)), ("blue", participant(1.2,true))]
            .into_iter().map(|(name,body)| serde_json::json!({
                "name":name,
                "nativePrim":format!("/World/envs/env_{index}/Robots/{}",if name=="red" {"Red"} else {"Blue"}),
                "positionTrialM":body.position_m,"orientationWxyz":body.orientation_wxyz,
                "linearVelocityMps":body.linear_velocity_mps,"fell":false,"outOfBounds":false
            })).collect::<Vec<_>>();
        serde_json::json!({"trialId":format!("trial-{index:04}"),"physicsStep":0,"participants":participants})
    }).collect::<Vec<_>>();
    WorkerOutput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: batch.initialize().invocation_id,
        event: WorkerEvent::PairsReady {
            inputs: serde_json::json!({"physics_dt_ns":5_000_000,"policy_decimation":4,"accepted_game_presentation":true,"independent_trial_boundaries":true,
            "controllers":{"red":{"robotUrdfSha256":"ab".repeat(32),"controllerSha256":"cd".repeat(32)},
                "blue":{"robotUrdfSha256":"ab".repeat(32),"controllerSha256":"cd".repeat(32)}},
            "membership":(0..4).map(|index|serde_json::json!({"trialId":format!("trial-{index:04}"),"nativeWorld":index,"participants":{"red":index,"blue":index}})).collect::<Vec<_>>(),
            "initial_conditions":world.trial_seeds.iter().enumerate().map(|(index,seed)|serde_json::json!({"trialId":format!("trial-{index:04}"),"seed":seed,"gymSeed":17,
                "spawnYawHalfWidthDegrees":5.,"initializer":"python312-mt19937-red-blue-uniform-v1","spawnYawOffsetsDegrees":{"red":0.,"blue":0.}})).collect::<Vec<_>>(),
            "initial_measurements":initial}),
        },
    }
}
fn wire_body(body: ParticipantObservation) -> PairBodyMeasurement {
    PairBodyMeasurement {
        start_position_m: body.start_position_m,
        start_orientation_wxyz: body.start_orientation_wxyz,
        position_m: body.position_m,
        orientation_wxyz: body.orientation_wxyz,
        linear_velocity_mps: body.linear_velocity_mps,
        fell: body.fell,
        out_of_bounds: body.out_of_bounds,
    }
}
fn batch_reply(command: &WorkerInput, previous: Option<&PairBatchMeasurement>) -> WorkerOutput {
    let WorkerCommand::AdvancePairs { sequence, interval } = &command.command else {
        panic!("actual paired interval expected")
    };
    let trials = interval
        .trials
        .iter()
        .enumerate()
        .map(|(index, trial)| {
            if !trial.active {
                let mut row = previous.unwrap().trials[index].clone();
                row.state = veoveo_mcp_sim::PairTrialState::Inactive;
                return row;
            }
            let mut red = participant(0., false);
            let mut blue = participant(1.2, true);
            if let Some(previous) = previous {
                for (own, prior) in [
                    (&mut red, &previous.trials[index].red),
                    (&mut blue, &previous.trials[index].blue),
                ] {
                    own.position_m = prior.position_m;
                    own.start_position_m = if trial.round == previous.trials[index].round {
                        prior.start_position_m
                    } else {
                        prior.position_m
                    };
                    own.orientation_wxyz = prior.orientation_wxyz;
                    own.start_orientation_wxyz = if trial.round == previous.trials[index].round {
                        prior.start_orientation_wxyz
                    } else {
                        prior.orientation_wxyz
                    };
                }
            }
            if trial.red[0] != 0. {
                red.position_m[0] += 0.2;
            }
            if trial.blue[0] != 0. {
                blue.position_m[0] -= 0.2;
            }
            PairTrialMeasurement {
                trial_id: trial.trial_id.clone(),
                round: trial.round,
                state: veoveo_mcp_sim::PairTrialState::Completed,
                round_start_physics_step: trial.round_start_physics_step,
                end_physics_step: interval.start_physics_step + interval.max_physics_steps,
                terminal: None,
                red: wire_body(red),
                blue: wire_body(blue),
            }
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    WorkerOutput {
        protocol_version: PROTOCOL_VERSION,
        invocation_id: command.invocation_id,
        event: WorkerEvent::PairsObserved {
            observation: Box::new(PairBatchMeasurement {
                sequence: *sequence,
                start_physics_step: interval.start_physics_step,
                end_physics_step: interval.start_physics_step + interval.max_physics_steps,
                outcome: PairIntervalOutcome::Completed,
                trials,
            }),
        },
    }
}
#[test]
fn actual_jsonl_pair_variants_drive_four_independent_native_round_loops() {
    let (mut batch, world) = batch_fixture();
    let initialize = batch.initialize();
    assert_eq!(
        serde_json::from_slice::<WorkerInput>(&serde_json::to_vec(&initialize).unwrap()).unwrap(),
        initialize
    );
    let ready = batch_ready(&batch, &world);
    batch
        .ready(serde_json::from_slice(&serde_json::to_vec(&ready).unwrap()).unwrap())
        .unwrap();
    let mut previous = None;
    for _ in 0..12 {
        let command = batch.request(400).unwrap().unwrap();
        let decoded: WorkerInput =
            serde_json::from_slice(&serde_json::to_vec(&command).unwrap()).unwrap();
        assert_eq!(decoded, command);
        let reply = batch_reply(&command, previous.as_ref());
        let decoded: WorkerOutput =
            serde_json::from_slice(&serde_json::to_vec(&reply).unwrap()).unwrap();
        if let WorkerEvent::PairsObserved { observation } = &decoded.event {
            previous = Some((**observation).clone());
        }
        batch.accept(decoded).unwrap();
        let presentation = batch.presentation_command().unwrap().unwrap();
        let WorkerCommand::PresentPairs { presentation } = presentation.command else {
            panic!("expected only render acknowledgement")
        };
        assert_eq!(
            presentation.observed_physics_step,
            previous.as_ref().unwrap().end_physics_step
        );
        for (row, trial) in presentation
            .trials
            .iter()
            .zip(batch.report().unwrap().trials)
        {
            let observation = trial.observations.last().unwrap();
            assert_eq!(
                row.accepted_point,
                Some(axionomy_studio_api::PointId::from(observation.accepted_point).to_string())
            );
            assert_eq!(row.red_scored, observation.red_scored);
            assert_eq!(row.blue_scored, observation.blue_scored);
            assert_eq!(row.trial_id, trial.trial_id);
        }
    }
    assert!(batch.request(400).unwrap().is_none());
    let report = batch.report().unwrap();
    assert_eq!(report.status, MissionStatus::Completed);
    assert_eq!(report.completed_physics_steps, Quantity::new(4800));
    assert_eq!(
        report.semantic_snapshot_visibility,
        "caller_owned_batch_all_four_live_refs"
    );
    assert_eq!(report.trials.len(), 4);
    assert!(
        report
            .trials
            .iter()
            .all(|trial| trial.status == MissionStatus::Completed
                && trial.played_rounds == Quantity::new(12))
    );
    assert_eq!(
        report
            .trials
            .iter()
            .map(|trial| trial.seed)
            .collect::<Vec<_>>(),
        world.trial_seeds
    );
}
#[test]
fn invocation_cancel_commits_only_actual_partial_intervals_and_preserves_all_terminal_heads() {
    let (mut batch, world) = batch_fixture();
    batch.ready(batch_ready(&batch, &world)).unwrap();
    let command = batch.request(400).unwrap().unwrap();
    let mut reply = batch_reply(&command, None);
    if let WorkerEvent::PairsObserved { observation } = &mut reply.event {
        observation.end_physics_step = 77;
        observation.outcome = PairIntervalOutcome::Cancelled;
        for row in &mut observation.trials {
            row.state = veoveo_mcp_sim::PairTrialState::Cancelled;
            row.end_physics_step = 77;
        }
    }
    batch.accept(reply.clone()).unwrap();
    let report = batch.report().unwrap();
    assert_eq!(report.status, MissionStatus::Cancelled);
    assert!(report.unreported_physical_tail_known);
    assert!(
        report
            .trials
            .iter()
            .all(|trial| trial.status == MissionStatus::Cancelled
                && trial.completed_physics_steps == Quantity::new(77)
                && trial.terminal.is_none())
    );
    assert!(batch.accept(reply).is_err());
    let points = report
        .trials
        .iter()
        .map(|trial| trial.point)
        .collect::<Vec<_>>();
    assert!(batch.request(400).unwrap().is_none());
    assert_eq!(
        points,
        batch
            .report()
            .unwrap()
            .trials
            .iter()
            .map(|trial| trial.point)
            .collect::<Vec<_>>()
    );
}

fn adverse_fragment(command: &WorkerInput) -> WorkerOutput {
    let mut reply = batch_reply(command, None);
    if let WorkerEvent::PairsObserved { observation } = &mut reply.event {
        observation.end_physics_step = 77;
        observation.outcome = PairIntervalOutcome::Boundary;
        for row in &mut observation.trials {
            row.state = veoveo_mcp_sim::PairTrialState::Progress;
            row.end_physics_step = 77;
        }
        let row = &mut observation.trials[2];
        row.state = veoveo_mcp_sim::PairTrialState::Adverse;
        row.red.out_of_bounds = true;
        row.red.position_m[0] = 7.01;
        row.terminal = Some(veoveo_mcp_sim::PairTrialTerminal {
            physics_step: 77,
            red: Some(veoveo_mcp_sim::PairAdverseCause::OutOfBounds),
            blue: None,
        });
    }
    reply
}

#[test]
fn one_adverse_trial_freezes_while_healthy_native_choices_resume_and_finish_independently() {
    let (mut batch, world) = batch_fixture();
    batch.ready(batch_ready(&batch, &world)).unwrap();
    let command = batch.request(400).unwrap().unwrap();
    let pending = batch
        .report()
        .unwrap()
        .trials
        .iter()
        .map(|trial| trial.point)
        .collect::<Vec<_>>();
    let reply = adverse_fragment(&command);
    let WorkerEvent::PairsObserved {
        observation: previous,
    } = reply.event.clone()
    else {
        unreachable!()
    };
    batch.accept(reply).unwrap();
    let report = batch.report().unwrap();
    let stopped = report.trials[2].point;
    for index in [0, 1, 3] {
        assert_eq!(report.trials[index].point, pending[index]);
        assert!(report.trials[index].observations.is_empty());
    }
    assert_eq!(report.trials[2].status, MissionStatus::Interrupted);
    assert_eq!(report.trials[2].completed_physics_steps, Quantity::new(77));
    assert_eq!(
        report.trials[2]
            .terminal
            .as_ref()
            .unwrap()
            .first_adverse_physics_step,
        77
    );
    let present = batch.presentation_command().unwrap().unwrap();
    let WorkerCommand::PresentPairs { presentation } = present.command else {
        unreachable!()
    };
    assert!(presentation.trials[2].close_recording);
    assert!(presentation.trials[0].accepted_point.is_none());
    let command = batch.request(400).unwrap().unwrap();
    let WorkerCommand::AdvancePairs { interval, .. } = &command.command else {
        unreachable!()
    };
    assert_eq!(interval.start_physics_step, 77);
    assert_eq!(interval.max_physics_steps, 323);
    assert_eq!(interval.trials[0].round_start_physics_step, 0);
    assert!(!interval.trials[2].active);
    let mut previous = previous;
    let reply = batch_reply(&command, Some(&previous));
    let WorkerEvent::PairsObserved { observation } = reply.event.clone() else {
        unreachable!()
    };
    batch.accept(reply).unwrap();
    previous = observation;
    for _ in 1..12 {
        let command = batch.request(400).unwrap().unwrap();
        let reply = batch_reply(&command, Some(&previous));
        let WorkerEvent::PairsObserved { observation } = reply.event.clone() else {
            unreachable!()
        };
        batch.accept(reply).unwrap();
        previous = observation;
        assert_eq!(batch.report().unwrap().trials[2].point, stopped);
    }
    assert!(batch.request(400).unwrap().is_none());
    let report = batch.report().unwrap();
    assert_eq!(report.status, MissionStatus::Interrupted);
    assert_eq!(report.completed_physics_steps, Quantity::new(4800));
    assert!(report.unreported_physical_tail_known);
    for index in [0, 1, 3] {
        assert_eq!(report.trials[index].status, MissionStatus::Completed);
        assert_eq!(
            report.trials[index].completed_physics_steps,
            Quantity::new(4800)
        );
        assert!(report.trials[index].terminal.is_none());
    }
    assert_eq!(report.trials[2].point, stopped);
}

#[test]
fn same_tick_idle_cancel_preserves_previously_terminal_cause_and_only_commits_healthy_siblings() {
    let (mut batch, world) = batch_fixture();
    batch.ready(batch_ready(&batch, &world)).unwrap();
    let command = batch.request(400).unwrap().unwrap();
    let reply = adverse_fragment(&command);
    let WorkerEvent::PairsObserved {
        observation: mut measured,
    } = reply.event.clone()
    else {
        unreachable!()
    };
    batch.accept(reply).unwrap();
    let stopped = batch.report().unwrap().trials[2].point;
    let cancel = batch.cancel_command().unwrap();
    let WorkerCommand::Cancel { sequence } = cancel.command else {
        unreachable!()
    };
    measured.sequence = sequence;
    measured.start_physics_step = 77;
    measured.end_physics_step = 77;
    measured.outcome = PairIntervalOutcome::Cancelled;
    for (index, row) in measured.trials.iter_mut().enumerate() {
        row.state = if index == 2 {
            veoveo_mcp_sim::PairTrialState::Inactive
        } else {
            veoveo_mcp_sim::PairTrialState::Cancelled
        };
    }
    batch
        .accept(WorkerOutput {
            protocol_version: PROTOCOL_VERSION,
            invocation_id: cancel.invocation_id,
            event: WorkerEvent::PairsObserved {
                observation: measured,
            },
        })
        .unwrap();
    let report = batch.report().unwrap();
    assert_eq!(report.status, MissionStatus::Cancelled);
    assert_eq!(report.trials[2].point, stopped);
    assert_eq!(
        report.trials[2]
            .terminal
            .as_ref()
            .unwrap()
            .first_adverse_physics_step,
        77
    );
    for index in [0, 1, 3] {
        assert_eq!(report.trials[index].status, MissionStatus::Cancelled);
        assert_eq!(
            report.trials[index].completed_physics_steps,
            Quantity::new(77)
        );
    }
}
