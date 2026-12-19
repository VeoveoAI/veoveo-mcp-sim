//! Independently authored example, verified by the ordinary loader and solver.
use super::*;
use crate::{
    admission::digest,
    api::{ForkMove, RunCall, replay::Replay},
    history::nexus::project_nexus,
    nexus::{
        admit,
        fork::{Binding, Evidence},
        live::LiveRuns,
        test_world, verify,
    },
};
use axionomy::{Quantity, path};
use axionomy_engine::{Engine, source};
use axionomy_store::Store;
use axionomy_studio_api::{CandidatesQuery, PointId, candidates};
use axum::{Router, response::IntoResponse, routing::get};
use serde_json::json;
use std::{
    future::Future,
    io::Write,
    net::Ipv4Addr,
    sync::Arc,
    task::{Context as PollContext, Poll, Waker},
};
use tokio::sync::oneshot;
use veoveo_hub_sdk::client::{HubClient, StaticBearer};
use veoveo_mcp_artifact::contract::ArtifactId;
use veoveo_types::TaskId;

fn warehouse_package(directory: &Path) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/nexus-delivery/warehouse-economy");
    let files = crate::source::read(&root).unwrap();
    let package = source::build(&files).unwrap();
    let output = directory.join("warehouse.redb");
    let store = Store::open(&output).unwrap();
    package.export(&store).unwrap();
    drop(store);
    axionomy_engine::zipped(&std::fs::read(output).unwrap()).unwrap()
}

#[test]
fn the_standalone_warehouse_source_builds_as_a_normal_studio_package() {
    let directory = tempfile::tempdir().unwrap();
    let bytes = warehouse_package(directory.path());
    let engine = Engine::new(axionomy_engine::package(&bytes).unwrap()).unwrap();
    let point = engine
        .referred(&"warehouse/start".parse().unwrap())
        .unwrap();
    let dispatch = candidates(
        &engine,
        point.into(),
        CandidatesQuery {
            set: path!("warehouse/dispatch"),
        },
    )
    .unwrap();
    assert_eq!(dispatch.candidates.len(), 2);
    for candidate in dispatch.candidates {
        assert_eq!(
            serde_json::to_value(candidate.proposal).unwrap()["assessment"]["status"],
            "applicable"
        );
    }
    let storage = candidates(
        &engine,
        point.into(),
        CandidatesQuery {
            set: path!("warehouse/storage"),
        },
    )
    .unwrap();
    let [declined] = storage.candidates.as_slice() else {
        panic!("the scripted storage choice must remain visible")
    };
    assert_eq!(
        serde_json::to_value(&declined.proposal).unwrap()["assessment"]["status"],
        "infeasible"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a native WebGPU adapter and the independently compiled ground_rover.wasm"]
async fn the_selected_warehouse_move_controls_the_first_child_step_and_records_its_native_receipt()
{
    veoveo_hub_sdk::tls::install().expect("install test TLS provider");
    let guest = std::fs::read(std::env::var_os("VEOVEO_NEXUS_TEST_MODULE").unwrap()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let package = warehouse_package(directory.path());
    let scenario = include_str!("../../../../../examples/nexus-delivery/delivery-with-moves.rhai");
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let app = Router::new()
            .route("/delivery.rhai", get(move || async move { scenario }))
            .route(
                "/warehouse.zip",
                get(move || {
                    let package = package.clone();
                    async move { ([("content-type", "application/zip")], package).into_response() }
                }),
            )
            .route(
                "/ground_rover.wasm",
                get(move || {
                    let guest = guest.clone();
                    async move { ([("content-type", "application/wasm")], guest).into_response() }
                }),
            );
        axum::serve(listener, test_world::publisher(app, None))
            .await
            .unwrap();
    });
    let hub = url::Url::parse(&origin).unwrap();
    let caller = HubClient::new(
        hub.join("mcp/testing").unwrap(),
        reqwest::Client::new(),
        StaticBearer::new("unused"),
    );
    let request = RunCall {
        execution: crate::api::RunExecution::Background,
        scenario_url: Some(test_world::source(&origin, "delivery.rhai")),
        parent_report: None,
        fork_point: None,
        fork_move: None,
    };
    let admitted = admit(hub.clone(), caller.clone(), request.clone(), |_| {
        std::future::ready(None)
    })
    .await
    .unwrap();
    let first = verify(hub.clone(), caller.clone(), &request, &admitted.input)
        .await
        .unwrap();
    let fresh = verify(hub, caller, &request, &admitted.input)
        .await
        .unwrap();
    server.abort();
    tokio::task::spawn_blocking(move || check(first, fresh, directory.path()))
        .await
        .unwrap();
}

fn check(first: Loaded, fresh: Loaded, directory: &Path) {
    let parent = TaskId::new();
    let child = TaskId::new();
    let parent_store = directory.join("parent.redb");
    let child_store = directory.join("child.redb");
    let stop = CancellationToken::new();
    let parent_run = run(first, parent, &parent_store, &stop, None).unwrap();
    let [selected, parent_delivery] = parent_run.observations.as_slice() else {
        panic!("the parent must finish its observations")
    };
    assert_eq!(selected.entity, "rover-west");
    let fork_tick = selected.tick;
    let parent_tick = parent_delivery.tick;
    let point = selected.point;
    let parent_native = std::fs::read(&parent_store).unwrap();
    let parent_pose = serde_json::to_vec(&parent_run).unwrap();
    let engine = Engine::new(Store::from_bytes(&parent_native).unwrap()).unwrap();
    let set = path!("warehouse/dispatch");
    let offers = candidates(&engine, point.into(), CandidatesQuery { set: set.clone() }).unwrap();
    let detour = offers
        .candidates
        .iter()
        .find(|candidate| candidate.exchange.rate() == &path!("detour"))
        .unwrap();
    let choice = ForkMove {
        set: set.to_string(),
        program: detour.program.clone(),
        command_id: uuid::Uuid::new_v4(),
    };
    let evidence = Evidence {
        binding: Binding {
            parent_task: parent,
            point: PointId::from(point).to_string(),
            tick: fork_tick,
        },
        point,
        continuation_id: parent_run.continuation_id.unwrap(),
        recording: Replay::read(&parent_pose).unwrap(),
        refused: parent_run.refused_reroutes,
        authored: parent_run.authored_reroutes,
        observations: parent_run.observations,
        moves: Vec::new(),
        snapshot: parent_native.clone(),
    };
    let child_run = run_with_parent(
        fresh,
        child,
        &child_store,
        &stop,
        None,
        Some(evidence),
        Some(choice),
    )
    .unwrap();
    let [movement] = child_run.native_moves.as_slice() else {
        panic!("the child must retain one accepted native move")
    };
    assert_eq!(movement.request.point.point(), point);
    assert_eq!(movement.request.run, child);
    assert_eq!(movement.effective_tick, fork_tick + 1);
    assert_eq!(movement.receipt.exchange().rate(), &path!("detour"));
    let route = movement.reroute.as_ref().unwrap();
    assert_eq!(route.effective_tick, movement.effective_tick);
    assert_eq!(route.destination_xz_m, [10.25, -1.5]);
    let [inherited, delivery] = child_run.observations.as_slice() else {
        panic!("the child must also finish its observations")
    };
    assert_eq!(inherited.point, point);
    assert!(delivery.tick > parent_tick);
    let child_pose = serde_json::to_vec(&child_run).unwrap();
    let replay = Replay::read(&child_pose).unwrap();
    let parent_replay = Replay::read(&parent_pose).unwrap();
    assert!(replay.geographic_anchor.is_some());
    assert_eq!(replay.frame(fork_tick), parent_replay.frame(fork_tick));
    let tracks =
        crate::nexus::compare::compare_tracks(&parent_replay, &replay, fork_tick, parent_tick)
            .unwrap();
    let tracks = serde_json::to_value(tracks).unwrap();
    assert!(tracks[0]["peakSeparationM"].as_f64().unwrap() > 0.0);
    let east = replay
        .vehicles
        .iter()
        .find(|vehicle| vehicle.entity == "rover-east")
        .unwrap();
    assert_eq!(replay.destination(east, fork_tick), [8.0, -1.5]);
    assert_eq!(
        replay.destination(east, movement.effective_tick),
        [10.25, -1.5]
    );
    let native = std::fs::read(child_store).unwrap();
    let report = json!({"taskId":child,"inputDigests":child_run.input_digests,"physical":{"mission":{
        "lastTick":replay.last_tick(), "point":child_run.native_head, "observations":child_run.observations,
        "nativeMoves":child_run.native_moves,"nativeEconomy":child_run.native_economy
    }}});
    let timeline = project_nexus(
        ArtifactId::new(),
        ArtifactId::new(),
        digest(&native),
        None,
        &report,
        Some(movement.point.point()),
        &native,
    )
    .unwrap();
    assert_eq!(timeline.point, movement.point.to_string());
    assert_eq!(timeline.nexus_moves.unwrap()[0].tick, fork_tick + 1);
    assert_eq!(std::fs::read(parent_store).unwrap(), parent_native);
    if let Some(output) = std::env::var_os("VEOVEO_NEXUS_TEST_RECORDING_DIRECTORY") {
        for (name, bytes) in [
            ("warehouse-parent.json", &parent_pose),
            ("warehouse-child.json", &child_pose),
        ] {
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(std::path::PathBuf::from(&output).join(name))
                .unwrap()
                .write_all(bytes)
                .unwrap();
        }
    }
    println!(
        "fork_tick={fork_tick} move_tick={} parent_delivery_tick={parent_tick} child_delivery_tick={} child_recording={}",
        movement.effective_tick,
        delivery.tick,
        digest(&child_pose).as_str()
    );
}

const EAST_DETOUR: [f32; 2] = [10.25, -1.5];
const WEST_OBSERVATION_HOOK: &str = r#"
    fn on_observation(tick, rovers) {
        if rovers[1].observed_this_tick && !rovers[0].observed_this_tick {
            #{entity: "rover-east", destination_xz_m: [10.25, -1.5]}
        }
    }
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a native WebGPU adapter and the independently compiled ground_rover.wasm"]
async fn real_warehouse_route_origins_share_the_measured_boundary_and_permit_policy() {
    veoveo_hub_sdk::tls::install().expect("install test TLS provider");
    let guest = std::fs::read(std::env::var_os("VEOVEO_NEXUS_TEST_MODULE").unwrap()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let package = warehouse_package(directory.path());
    // The fixture publisher supplies actual authored examples, with a single
    // added observation callback. Both policies and native law come through
    // ordinary scenario admission, including the real vehicle guest.
    let permit = format!(
        "{}\n{WEST_OBSERVATION_HOOK}",
        include_str!("../../../../../examples/nexus-delivery/delivery-with-moves.rhai")
    );
    let direct = format!(
        "{}\n{WEST_OBSERVATION_HOOK}",
        include_str!("../../../../../examples/nexus-delivery/delivery.rhai")
    );
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let app = Router::new()
            .route(
                "/permit.rhai",
                get(move || {
                    let permit = permit.clone();
                    async move { permit }
                }),
            )
            .route(
                "/direct.rhai",
                get(move || {
                    let direct = direct.clone();
                    async move { direct }
                }),
            )
            .route(
                "/ground_rover.wasm",
                get(move || {
                    let guest = guest.clone();
                    async move { ([("content-type", "application/wasm")], guest).into_response() }
                }),
            );
        axum::serve(listener, test_world::publisher(app, Some(package)))
            .await
            .unwrap();
    });
    let hub = url::Url::parse(&origin).unwrap();
    let caller = HubClient::new(
        hub.join("mcp/testing").unwrap(),
        reqwest::Client::new(),
        StaticBearer::new("unused"),
    );
    let mut cohorts = Vec::new();
    for (permit, source, arms) in [(true, "permit.rhai", 3), (false, "direct.rhai", 2)] {
        let request = RunCall {
            execution: crate::api::RunExecution::Background,
            scenario_url: Some(test_world::source(&origin, source)),
            parent_report: None,
            fork_point: None,
            fork_move: None,
        };
        let admitted = admit(hub.clone(), caller.clone(), request.clone(), |_| {
            std::future::ready(None)
        })
        .await
        .unwrap();
        let mut loaded = Vec::new();
        for _ in 0..arms {
            loaded.push(
                verify(hub.clone(), caller.clone(), &request, &admitted.input)
                    .await
                    .unwrap(),
            );
        }
        cohorts.push((permit, loaded));
    }
    server.abort();
    tokio::task::spawn_blocking(move || {
        for (permit, loaded) in cohorts {
            let root = directory
                .path()
                .join(if permit { "permit" } else { "direct" });
            std::fs::create_dir(&root).unwrap();
            check_route_origins(permit, loaded, &root);
        }
    })
    .await
    .unwrap();
}

fn live_at_boundary(world: &mut Simulation) -> Arc<LiveRuns> {
    let live = Arc::new(LiveRuns::default());
    world.live = Some(live.start(world.recording.invocation).unwrap());
    world.publish(&[]);
    live
}

// Poll an ordinary live caller request to the queued state before the fixed
// step. Unlike a wall-clock client racing the worker, the test chooses the
// exact measured boundary and waits for its real solver acknowledgement.
fn caller_tick(
    world: &mut Simulation,
    live: &LiveRuns,
    request: RerouteVehicle,
) -> std::result::Result<AppliedReroute, rmcp::ErrorData> {
    assert!(
        !world.finished(),
        "the command requires another physical step"
    );
    let mut future = std::pin::pin!(live.enqueue(request));
    let mut context = PollContext::from_waker(Waker::noop());
    assert!(future.as_mut().poll(&mut context).is_pending());
    world.tick().unwrap();
    let Poll::Ready(result) = future.as_mut().poll(&mut context) else {
        panic!("the measured step must acknowledge or refuse the queued request");
    };
    result
}

fn native_tick(
    world: &mut Simulation,
    request: economy::ApplyMove,
) -> std::result::Result<economy::AppliedMove, rmcp::ErrorData> {
    assert!(!world.finished());
    let (reply, mut received) = oneshot::channel();
    world.move_tick(request, reply).unwrap();
    received
        .try_recv()
        .expect("the native step returned its actual receipt or refusal")
}

fn request(run: TaskId, command: u128) -> RerouteVehicle {
    RerouteVehicle {
        run,
        command_id: uuid::Uuid::from_u128(command),
        entity: "rover-east".into(),
        destination_xz_m: EAST_DETOUR,
    }
}

fn pending_script(world: &Simulation, selected: &ObservationEvent) -> RerouteVehicle {
    let pending = world
        .pending_reroute
        .as_ref()
        .expect("west's real observation schedules the callback");
    assert_eq!(world.tick, selected.tick);
    assert_eq!(world.ledger.head().unwrap(), selected.point);
    assert_eq!(pending.source_tick, selected.tick);
    assert_eq!(pending.source_point.point(), selected.point);
    assert_eq!(pending.request.run, world.recording.invocation);
    assert_eq!(
        pending.request.command_id,
        authored_reroute_id(world.recording.invocation, selected.tick)
    );
    assert_eq!(pending.request.entity, "rover-east");
    assert_eq!(pending.request.destination_xz_m, EAST_DETOUR);
    pending.request.clone()
}

fn no_second_effect(world: &Simulation, head: axionomy_store::Point, permit: bool) {
    assert_eq!(world.recording.reroutes.len(), 1);
    assert_eq!(
        world.recording.native_moves.len(),
        if permit { 1 } else { 0 }
    );
    assert_eq!(world.ledger.head().unwrap(), head);
    assert_eq!(
        world
            .controls()
            .iter()
            .find(|control| control.entity == "rover-east")
            .unwrap()
            .destination_xz_m,
        EAST_DETOUR
    );
}

fn finish(mut world: Simulation) -> Recording {
    while !world.finished() {
        world.tick().unwrap();
    }
    assert!(world.error.is_none());
    assert_eq!(
        world.recording.observations.len(),
        2,
        "both actual deliveries must complete"
    );
    assert!(world.pending_reroute.is_none());
    world.recording.native_head = world.ledger.head().unwrap();
    world.recording.mission_outcome = "completed";
    world.recording
}

fn evidence_at(parent: &Recording, snapshot: &[u8], selected: &ObservationEvent) -> Evidence {
    Evidence {
        binding: Binding {
            parent_task: parent.invocation,
            point: PointId::from(selected.point).to_string(),
            tick: selected.tick,
        },
        point: selected.point,
        continuation_id: parent.continuation_id.clone().unwrap(),
        recording: Replay::read(&serde_json::to_vec(parent).unwrap()).unwrap(),
        authored: parent.authored_reroutes.clone(),
        refused: parent.refused_reroutes.clone(),
        observations: parent.observations.clone(),
        moves: parent.native_moves.clone(),
        snapshot: snapshot.to_vec(),
    }
}

fn matched_physics(parent: &Recording, child: &Recording) {
    assert_eq!(child.input_digests, parent.input_digests);
    assert_eq!(child.frames.len(), parent.frames.len());
    for (actual, expected) in child.frames.iter().zip(&parent.frames) {
        assert!(
            actual == expected,
            "the same admitted route differs physically at tick {}",
            actual.tick
        );
    }
    assert_eq!(child.observations[0].point, parent.observations[0].point);
    assert_eq!(child.observations[1].tick, parent.observations[1].tick);
}

fn check_recording(
    recording: &Recording,
    snapshot: &Path,
    selected: &ObservationEvent,
    origin: economy::RouteOrigin,
    permit: bool,
) {
    let [west, east] = recording.observations.as_slice() else {
        panic!("expected two measured observations")
    };
    assert_eq!(west.entity, "rover-west");
    assert_eq!(east.entity, "rover-east");
    assert_eq!(west.point, selected.point);
    assert_eq!(west.tick, selected.tick);
    assert!(east.tick > west.tick);
    let [route] = recording.reroutes.as_slice() else {
        panic!("there must be exactly one physical route change")
    };
    assert_eq!(route.origin, origin);
    assert_eq!(route.run, recording.invocation);
    assert_eq!(route.entity, "rover-east");
    assert_eq!(
        route.source_point,
        PointId::from(selected.point).to_string()
    );
    assert_eq!(route.requested_tick, selected.tick);
    assert_eq!(route.effective_tick, selected.tick + 1);
    assert_eq!(route.destination_xz_m, EAST_DETOUR);
    let [authored] = recording.authored_reroutes.as_slice() else {
        panic!("the authored callback runs exactly once at west")
    };
    assert_eq!(authored.source_tick, selected.tick);
    assert_eq!(authored.source_point.point(), selected.point);
    assert_eq!(authored.run, recording.invocation);
    assert_eq!(
        authored.command_id,
        authored_reroute_id(recording.invocation, selected.tick)
    );
    assert_eq!(authored.destination_xz_m, EAST_DETOUR);
    if origin == economy::RouteOrigin::Script {
        assert_eq!(route.command_id, authored.command_id);
        assert_eq!(authored.disposition, AuthoredDisposition::Applied);
    } else {
        assert_ne!(route.command_id, authored.command_id);
        assert_eq!(authored.disposition, AuthoredDisposition::Superseded);
    }
    let native = Engine::new(Store::open(snapshot).unwrap()).unwrap();
    let account = path!("rover/rover-east");
    let asset = path!("route-permit");
    let balance = |point| {
        native
            .reach(point)
            .unwrap()
            .state
            .economy
            .balance(&account, &asset)
    };
    let before = balance(selected.point);
    assert_eq!(before, Quantity::new(1));
    let (after, receipt_sha) = if permit {
        let [movement] = recording.native_moves.as_slice() else {
            panic!("one physical detour requires one native exchange")
        };
        assert_eq!(movement.origin, origin);
        assert_eq!(movement.request.run, route.run);
        assert_eq!(movement.request.command_id, route.command_id);
        assert_eq!(movement.request.point.point(), selected.point);
        assert_eq!(movement.effective_tick, route.effective_tick);
        assert_eq!(movement.reroute.as_ref(), Some(route));
        assert_eq!(movement.receipt.exchange().rate(), &path!("detour"));
        assert_eq!(movement.receipt.exchange().units(), Quantity::new(1));
        assert_eq!(movement.point.point().step, selected.point.step + 1);
        let after = balance(movement.point.point());
        assert_eq!(after, Quantity::new(0));
        (
            after,
            Some(digest(&serde_json::to_vec(&movement.receipt).unwrap())),
        )
    } else {
        assert!(recording.native_moves.is_empty());
        (balance(selected.point), None)
    };
    let final_balance = balance(recording.native_head);
    assert_eq!(final_balance, after);
    assert_eq!(
        recording.native_head.step,
        selected.point.step + if permit { 2 } else { 1 }
    );
    assert_eq!(
        native
            .reach(recording.native_head)
            .unwrap()
            .state
            .economy
            .balance(&account, &path!("delivered")),
        Quantity::new(1)
    );
    let bytes = serde_json::to_vec(recording).unwrap();
    let replay = Replay::read(&bytes).unwrap();
    let vehicle = replay
        .vehicles
        .iter()
        .find(|vehicle| vehicle.entity == "rover-east")
        .unwrap();
    assert_eq!(replay.destination(vehicle, selected.tick), [8.0, -1.5]);
    assert_eq!(replay.destination(vehicle, selected.tick + 1), EAST_DETOUR);
    // The native timeline reader reopens the actual retained ledger and
    // checks the observation and move receipt references against the report.
    drop(native);
    let snapshot_bytes = std::fs::read(snapshot).unwrap();
    let report = json!({"taskId":recording.invocation,"inputDigests":recording.input_digests,"physical":{"mission":{
        "lastTick":replay.last_tick(), "point":recording.native_head, "observations":recording.observations,
        "nativeMoves":recording.native_moves,"nativeEconomy":recording.native_economy
    }}});
    let timeline = project_nexus(
        ArtifactId::new(),
        ArtifactId::new(),
        digest(&snapshot_bytes),
        None,
        &report,
        None,
        &snapshot_bytes,
    )
    .unwrap();
    assert_eq!(
        timeline.point,
        PointId::from(recording.native_head).to_string()
    );
    let cues = timeline.nexus_observations.unwrap();
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].tick, west.tick);
    assert_eq!(cues[1].tick, east.tick);
    let moves = timeline.nexus_moves.unwrap();
    assert_eq!(moves.len(), if permit { 1 } else { 0 });
    if permit {
        assert_eq!(moves[0].tick, route.effective_tick);
        assert_eq!(moves[0].point, recording.native_moves[0].point.to_string());
    }
    println!(
        "warehouse-route-control {}",
        json!({
            "policy": if permit { "permitRequired" } else { "direct" },
            "route": route,
            "scriptDisposition": authored.disposition,
            "westTick": west.tick, "eastTick": east.tick,
            "permitBefore": before, "permitAfter": after, "permitFinal": final_balance,
            "nativeMoveReceiptSha256": receipt_sha,
            "nativeHead": PointId::from(recording.native_head), "nativeMoveCount": recording.native_moves.len(),
            "refusedCallerCount": recording.refused_reroutes.len(), "recordingSha256": digest(&bytes),
            "recordingBytes": bytes.len(), "snapshotSha256": digest(&snapshot_bytes), "snapshotBytes": snapshot_bytes.len(),
            "measuredFramesSha256": digest(&serde_json::to_vec(&recording.frames).unwrap()),
        })
    );
}

fn check_route_origins(permit: bool, loaded: Vec<Loaded>, directory: &Path) {
    let mut loaded = loaded.into_iter();
    let script_path = directory.join("script.redb");
    let mut script_world =
        Simulation::new(loaded.next().unwrap(), TaskId::new(), &script_path).unwrap();
    while script_world.recording.observations.is_empty() && !script_world.finished() {
        script_world.tick().unwrap();
    }
    let [selected] = script_world.recording.observations.as_slice() else {
        panic!("first observed delivery must be west alone")
    };
    assert_eq!(selected.entity, "rover-west");
    let selected = selected.clone();
    let script_request = pending_script(&script_world, &selected);
    let script_live = live_at_boundary(&mut script_world);
    if permit {
        // An unmatched caller route cannot reserve the exchange slot. The
        // real scheduled script still performs the matched detour this tick.
        let refused = caller_tick(
            &mut script_world,
            &script_live,
            RerouteVehicle {
                destination_xz_m: [10.0, -1.5],
                ..request(script_request.run, 1)
            },
        )
        .unwrap_err();
        assert_eq!(refused.message, "the world's route permit is unavailable");
    } else {
        script_world.tick().unwrap();
    }
    let head = script_world.ledger.head().unwrap();
    let wrong_origin =
        caller_tick(&mut script_world, &script_live, script_request.clone()).unwrap_err();
    assert_eq!(
        wrong_origin.message,
        "the command ID already names a different reroute"
    );
    no_second_effect(&script_world, head, permit);
    if permit {
        let exhausted = caller_tick(
            &mut script_world,
            &script_live,
            request(script_request.run, 2),
        )
        .unwrap_err();
        assert_eq!(exhausted.message, "the world's route permit is unavailable");
        no_second_effect(&script_world, head, permit);
        assert_eq!(script_world.recording.refused_reroutes.len(), 2);
    }
    let script = finish(script_world);
    check_recording(
        &script,
        &script_path,
        &selected,
        economy::RouteOrigin::Script,
        permit,
    );
    let parent_bytes = std::fs::read(&script_path).unwrap();
    let stop = CancellationToken::new();

    // Reconstruct the very same measured prefix from the retained parent.
    // The authored route at the selected boundary is still pending in the
    // child. A successful caller command must supersede it before any debit.
    let caller_path = directory.join("caller.redb");
    let caller_id = TaskId::new();
    let mut caller_world = Simulation::continue_from(
        loaded.next().unwrap(),
        caller_id,
        &caller_path,
        &stop,
        evidence_at(&script, &parent_bytes, &selected),
    )
    .unwrap();
    let _ = pending_script(&caller_world, &selected);
    let caller_live = live_at_boundary(&mut caller_world);
    let caller_request = request(caller_id, 10);
    let ack = caller_tick(&mut caller_world, &caller_live, caller_request.clone()).unwrap();
    assert_eq!(ack.effective_tick, selected.tick + 1);
    assert_eq!(ack.command_id, caller_request.command_id);
    assert_eq!(ack.origin, economy::RouteOrigin::Caller);
    let head = caller_world.ledger.head().unwrap();
    assert_eq!(
        caller_tick(&mut caller_world, &caller_live, caller_request.clone()).unwrap(),
        ack
    );
    no_second_effect(&caller_world, head, permit);
    let changed = caller_tick(
        &mut caller_world,
        &caller_live,
        RerouteVehicle {
            destination_xz_m: [10.0, -1.5],
            ..caller_request.clone()
        },
    )
    .unwrap_err();
    assert_eq!(
        changed.message,
        "the command ID already names a different reroute"
    );
    no_second_effect(&caller_world, head, permit);
    if permit {
        let exhausted =
            caller_tick(&mut caller_world, &caller_live, request(caller_id, 11)).unwrap_err();
        assert_eq!(exhausted.message, "the world's route permit is unavailable");
        no_second_effect(&caller_world, head, permit);
        assert_eq!(caller_world.recording.refused_reroutes.len(), 1);
    }
    let caller = finish(caller_world);
    check_recording(
        &caller,
        &caller_path,
        &selected,
        economy::RouteOrigin::Caller,
        permit,
    );
    matched_physics(&script, &caller);

    if permit {
        // Direct mode explicitly disables native route proposals. The
        // permit-required variant admits the real candidate at this point.
        let native_path = directory.join("native.redb");
        let native_id = TaskId::new();
        let mut native_world = Simulation::continue_from(
            loaded.next().unwrap(),
            native_id,
            &native_path,
            &stop,
            evidence_at(&script, &parent_bytes, &selected),
        )
        .unwrap();
        let _ = pending_script(&native_world, &selected);
        let native_live = live_at_boundary(&mut native_world);
        let set = path!("warehouse/dispatch");
        let engine = native_world.ledger.engine().unwrap();
        let offered = candidates(
            &engine,
            selected.point.into(),
            CandidatesQuery { set: set.clone() },
        )
        .unwrap();
        let detour = offered
            .candidates
            .iter()
            .find(|candidate| candidate.exchange.rate() == &path!("detour"))
            .unwrap();
        let choice = ForkMove {
            set: set.to_string(),
            program: detour.program.clone(),
            command_id: uuid::Uuid::from_u128(20),
        };
        let native_request = choice.request(native_id, selected.point).unwrap();
        drop(engine);
        let accepted = native_tick(&mut native_world, native_request.clone()).unwrap();
        assert_eq!(accepted.origin, economy::RouteOrigin::Native);
        assert_eq!(accepted.effective_tick, selected.tick + 1);
        let head = native_world.ledger.head().unwrap();
        // The same native command and predecessor returns the first receipt.
        // A different point under that ID cannot acknowledge a new exchange.
        let replay = native_tick(&mut native_world, native_request.clone()).unwrap();
        assert_eq!(
            serde_json::to_vec(&replay).unwrap(),
            serde_json::to_vec(&accepted).unwrap()
        );
        no_second_effect(&native_world, head, true);
        let changed = native_tick(
            &mut native_world,
            economy::ApplyMove {
                point: head.into(),
                ..native_request
            },
        )
        .unwrap_err();
        assert_eq!(
            changed.message,
            "the command ID already names a different native move"
        );
        no_second_effect(&native_world, head, true);
        let cross_origin =
            caller_tick(&mut native_world, &native_live, request(native_id, 20)).unwrap_err();
        assert_eq!(
            cross_origin.message,
            "the command ID already names a different reroute"
        );
        no_second_effect(&native_world, head, true);
        let exhausted =
            caller_tick(&mut native_world, &native_live, request(native_id, 21)).unwrap_err();
        assert_eq!(exhausted.message, "the world's route permit is unavailable");
        no_second_effect(&native_world, head, true);
        let native = finish(native_world);
        check_recording(
            &native,
            &native_path,
            &selected,
            economy::RouteOrigin::Native,
            true,
        );
        matched_physics(&script, &native);
    }
    assert!(loaded.next().is_none());
    assert_eq!(
        std::fs::read(script_path).unwrap(),
        parent_bytes,
        "forks cannot change the parent store"
    );
}
