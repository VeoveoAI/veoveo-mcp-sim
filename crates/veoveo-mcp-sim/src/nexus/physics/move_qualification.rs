//! Independently authored example, verified by the ordinary loader and solver.
use super::*;
use crate::{
    admission::digest,
    api::{ForkMove, RunCall, replay::Replay},
    history::nexus::project_nexus,
    nexus::{
        admit,
        fork::{Binding, Evidence},
        test_world, verify,
    },
};
use axionomy::path;
use axionomy_engine::{Engine, source};
use axionomy_store::Store;
use axionomy_studio_api::{CandidatesQuery, PointId, candidates};
use axum::{Router, response::IntoResponse, routing::get};
use serde_json::json;
use std::{io::Write, net::Ipv4Addr};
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
