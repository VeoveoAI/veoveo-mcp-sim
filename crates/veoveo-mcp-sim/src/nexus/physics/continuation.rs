//! Run the normal solver and router against an uninterrupted parent before
//! turning deterministic reconstruction into a public fork operation.
use super::*;
use crate::{
    admission::digest,
    api::{RunCall, replay::Replay},
    history::nexus::project_nexus,
    nexus::{
        admit,
        fork::{Binding, Evidence},
        live::LiveRuns,
        test_world, verify,
    },
};
use axionomy_engine::Engine;
use axionomy_store::Store;
use axionomy_studio_api::PointId;
use axum::{Router, response::IntoResponse, routing::get};
use serde_json::json;
use std::{
    future::Future,
    net::Ipv4Addr,
    sync::Arc,
    task::{Context as PollContext, Poll, Waker},
};
use veoveo_hub_sdk::client::{HubClient, StaticBearer};
use veoveo_mcp_artifact::contract::ArtifactId;
use veoveo_types::TaskId;

const FIRST_CONTROL: u32 = 31;
const UNCHANGED_TICKS: u32 = 12;

fn step_at(
    world: &mut Simulation,
    live: &LiveRuns,
    command: Option<RerouteVehicle>,
) -> Option<AppliedReroute> {
    let Some(command) = command else {
        world.tick().unwrap();
        return None;
    };
    let mut pending = std::pin::pin!(live.enqueue(command));
    let mut context = PollContext::from_waker(Waker::noop());
    assert!(pending.as_mut().poll(&mut context).is_pending());
    world.tick().unwrap();
    let Poll::Ready(Ok(receipt)) = pending.as_mut().poll(&mut context) else {
        panic!("the real solver must acknowledge the queued command");
    };
    assert_eq!(receipt.effective_tick, world.tick);
    Some(receipt)
}

fn boundary_readback(world: &Simulation) -> [u8; 32] {
    let physics = world.physics.background_world();
    let velocities = pollster::block_on(physics.state.read_rigid_body_velocities(&physics.backend));
    let links = pollster::block_on(physics.state.read_multibody_links(&physics.backend));
    assert!(!velocities.is_empty() && !links.is_empty());
    let mut hash = Sha256::new();
    for velocity in velocities {
        for value in velocity
            .linear
            .to_array()
            .into_iter()
            .chain(velocity.angular.to_array())
        {
            hash.update(value.to_bits().to_be_bytes());
        }
    }
    for link in links {
        for value in link
            .coords
            .into_iter()
            .chain(link.joint_rot.to_array())
            .chain(link.rb_vels.linear.to_array())
            .chain(link.rb_vels.angular.to_array())
        {
            hash.update(value.to_bits().to_be_bytes());
        }
    }
    for vehicle in &world.vehicles {
        hash.update(vehicle.settled.to_be_bytes());
        hash.update(vehicle.layout.observed_tick.unwrap_or(0).to_be_bytes());
        for value in vehicle.layout.destination_xz_m {
            hash.update(value.to_bits().to_be_bytes());
        }
    }
    hash.finalize().into()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a native WebGPU adapter and the independently compiled ground_rover.wasm"]
async fn reconstructs_a_real_delivery_boundary_before_the_child_diverges() {
    veoveo_hub_sdk::tls::install().expect("install test TLS provider");
    let guest = std::fs::read(std::env::var_os("VEOVEO_NEXUS_TEST_MODULE").unwrap()).unwrap();
    let source = concat!(
        include_str!("../../../../../examples/nexus-delivery/delivery.rhai"),
        r#"
            fn on_tick(tick, rovers) {
                if tick == 30 {
                    #{entity: "rover-west", destination_xz_m: [7.75, 1.5]}
                } else {
                    ()
                }
            }
        "#
    );
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let app = Router::new()
            .route("/delivery.rhai", get(move || async move { source }))
            .route(
                "/ground_rover.wasm",
                get(move || {
                    let guest = guest.clone();
                    async move { ([("content-type", "application/wasm")], guest).into_response() }
                }),
            );
        axum::serve(
            listener,
            test_world::publisher(
                app,
                Some(test_world::package("nexus-delivery/warehouse-economy")),
            ),
        )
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

    tokio::task::spawn_blocking(move || check_continuation(first, fresh))
        .await
        .unwrap();
}

fn check_continuation(first: super::Loaded, fresh: super::Loaded) {
    let directory = tempfile::tempdir().unwrap();
    let parent_path = directory.path().join("parent.redb");
    let parent_replay_path = directory.path().join("parent.json");
    let parent = TaskId::new();
    let child = TaskId::new();
    let live = Arc::new(LiveRuns::default());
    let (recording, readbacks) = {
        let mut original = Simulation::new(first, parent, &parent_path).unwrap();
        original.live = Some(live.start(parent).unwrap());
        let mut readbacks = Vec::new();
        while !original.finished() {
            let command = (original.tick + 1 == FIRST_CONTROL).then(|| RerouteVehicle {
                run: parent,
                command_id: uuid::Uuid::from_u128(1),
                entity: "rover-east".into(),
                destination_xz_m: [8.75, -1.5],
            });
            step_at(&mut original, &live, command);
            if !original.recording.observations.is_empty()
                && readbacks.len() <= UNCHANGED_TICKS as usize
            {
                readbacks.push(boundary_readback(&original));
            }
        }
        original.recording.native_head = original.ledger.head().unwrap();
        original.recording.mission_outcome = "completed";
        (original.recording, readbacks)
    };
    let events = &recording.observations;
    let [selected, parent_later] = events.as_slice() else {
        panic!("parent must record both native observations")
    };
    assert_eq!(selected.entity, "rover-west");
    assert!(selected.tick + UNCHANGED_TICKS + 1 < parent_later.tick);
    let [caller, script] = recording.reroutes.as_slice() else {
        panic!("fixture must exercise both reroute sources")
    };
    assert_eq!(
        (caller.entity.as_str(), caller.effective_tick),
        ("rover-east", FIRST_CONTROL)
    );
    assert_eq!(
        (script.entity.as_str(), script.effective_tick),
        ("rover-west", FIRST_CONTROL)
    );
    assert_eq!(
        recording.authored_reroutes[0].disposition,
        AuthoredDisposition::Applied
    );
    let retained = std::fs::read(&parent_path).unwrap();
    let replay = serde_json::to_vec(&recording).unwrap();
    Replay::read(&replay).unwrap();
    std::fs::write(&parent_replay_path, &replay).unwrap();

    let child_path = directory.path().join("child.redb");
    let evidence = Evidence {
        binding: Binding {
            parent_task: parent,
            point: PointId::from(selected.point).to_string(),
            tick: selected.tick,
        },
        point: selected.point,
        continuation_id: recording
            .continuation_id
            .clone()
            .expect("exact executable and backend"),
        recording: Replay::read(&replay).unwrap(),
        refused: Vec::new(),
        authored: serde_json::from_value(
            serde_json::to_value(&recording.authored_reroutes).unwrap(),
        )
        .unwrap(),
        observations: recording.observations.clone(),
        moves: Vec::new(),
        snapshot: retained.clone(),
    };
    let mut reconstructed = Simulation::continue_from(
        fresh,
        child,
        &child_path,
        &CancellationToken::new(),
        evidence,
    )
    .unwrap();
    assert_eq!(boundary_readback(&reconstructed), readbacks[0]);
    assert_eq!(reconstructed.ledger.head().unwrap(), selected.point);
    reconstructed.live = Some(live.start(child).unwrap());
    for offset in 1..=UNCHANGED_TICKS {
        step_at(&mut reconstructed, &live, None);
        let expected_tick = selected.tick + offset;
        assert_eq!(
            reconstructed.recording.frames.last(),
            recording.frames.get(expected_tick as usize)
        );
        assert_eq!(
            boundary_readback(&reconstructed),
            readbacks[offset as usize]
        );
    }
    let command = RerouteVehicle {
        run: child,
        command_id: uuid::Uuid::from_u128(2),
        entity: "rover-east".into(),
        destination_xz_m: [10.25, -1.5],
    };
    let action = step_at(&mut reconstructed, &live, Some(command)).unwrap();
    assert_eq!(action.effective_tick, selected.tick + UNCHANGED_TICKS + 1);
    while !reconstructed.finished() {
        step_at(&mut reconstructed, &live, None);
    }
    let child_events = &reconstructed.recording.observations;
    let [child_first, child_later] = child_events.as_slice() else {
        panic!("continued world must measure the second delivery")
    };
    assert_eq!(child_first.point, selected.point);
    assert_eq!(
        serde_json::to_vec(&child_first.receipt).unwrap(),
        serde_json::to_vec(&selected.receipt).unwrap()
    );
    assert!(child_later.tick > parent_later.tick);
    assert_ne!(child_later.point, parent_later.point);
    assert_eq!(reconstructed.ledger.head().unwrap(), child_later.point);
    let child_point = child_later.point;
    let child_tick = child_later.tick;
    let child_report = json!({
        "taskId": child,"inputDigests":reconstructed.recording.input_digests,
        "physical": {"mission": {"point": child_point, "lastTick": reconstructed.tick,
            "observations": reconstructed.recording.observations}}
    });
    let child_recording = serde_json::to_vec(&reconstructed.recording).unwrap();
    let child_replay = Replay::read(&child_recording).unwrap();
    assert_eq!(child_replay.reroutes[0].run, parent);
    let east = child_replay
        .vehicles
        .iter()
        .find(|vehicle| vehicle.entity == "rover-east")
        .unwrap();
    assert_eq!(child_replay.destination(east, selected.tick), [8.75, -1.5]);
    assert_eq!(
        child_replay.destination(east, action.effective_tick),
        [10.25, -1.5]
    );
    assert_eq!(child_replay.reroutes.last().unwrap().run, child);
    drop(reconstructed);
    let child_native = std::fs::read(child_path).unwrap();
    let child_store = Store::from_bytes(&child_native).unwrap();
    let projected = project_nexus(
        ArtifactId::new(),
        ArtifactId::new(),
        digest(&child_native),
        None,
        &child_report,
        None,
        &child_native,
    )
    .unwrap();
    assert_eq!(
        projected.recorded_point,
        PointId::from(child_point).to_string()
    );
    assert_eq!(
        projected.ancestors[1],
        PointId::from(selected.point).to_string()
    );
    let engine = Engine::new(child_store.clone()).unwrap();
    assert_eq!(
        engine.ancestor(child_point, selected.point.step).unwrap(),
        selected.point
    );
    assert!(engine.reach(parent_later.point).is_err());
    assert!(
        child_store
            .read()
            .unwrap()
            .reference(&format!("runs/{parent}/head").parse().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(std::fs::read(parent_replay_path).unwrap(), replay);
    assert_eq!(std::fs::read(parent_path).unwrap(), retained);
    if let Some(directory) = std::env::var_os("VEOVEO_NEXUS_TEST_RECORDING_DIRECTORY") {
        use std::io::Write;
        let output = std::path::PathBuf::from(directory).join("nexus-fork-child.json");
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(output)
            .unwrap()
            .write_all(&child_recording)
            .unwrap();
    }
    println!(
        "fork_tick={} unchanged_ticks={} child_command_tick={} parent_delivery_tick={} child_delivery_tick={} parent_recording={} parent_native={}",
        selected.tick,
        UNCHANGED_TICKS,
        action.effective_tick,
        parent_later.tick,
        child_tick,
        digest(&replay).as_str(),
        digest(&retained).as_str()
    );
}
