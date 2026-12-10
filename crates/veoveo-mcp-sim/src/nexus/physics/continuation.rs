//! Run the normal solver and router against an uninterrupted parent before
//! turning deterministic reconstruction into a public fork operation.
use super::*;
use crate::{
    admission::digest,
    api::{NexusRunRequest, replay::Replay},
    nexus::{admit, live::LiveRuns, verify},
};
use axionomy_engine::Engine;
use axionomy_store::{Durability, Point, Selection, Store, Target};
use axum::{Router, response::IntoResponse, routing::get};
use serde::Deserialize;
use std::{
    future::Future,
    net::Ipv4Addr,
    sync::Arc,
    task::{Context as PollContext, Poll, Waker},
};
use veoveo_hub_sdk::client::{HubClient, StaticBearer};
use veoveo_types::TaskId;

const FIRST_CONTROL: u32 = 31;
const UNCHANGED_TICKS: u32 = 12;

#[derive(Deserialize)]
struct ObservedDelivery {
    entity: String,
    tick: u32,
    point: Point,
    receipt: serde_json::Value,
}

fn delivery_fields(recording: &Recording) -> Vec<ObservedDelivery> {
    serde_json::from_value(serde_json::to_value(&recording.deliveries).unwrap()).unwrap()
}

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
    let velocities = pollster::block_on(world.state.read_rigid_body_velocities(&world.backend));
    let links = pollster::block_on(world.state.read_multibody_links(&world.backend));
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
        hash.update(vehicle.delivered_tick.unwrap_or(0).to_be_bytes());
        for value in vehicle.rover.destination_xz_m {
            hash.update(value.to_bits().to_be_bytes());
        }
    }
    hash.finalize().into()
}

fn reconstruct_control(recording: &Recording, tick: u32) -> Option<RerouteVehicle> {
    recording
        .reroutes
        .iter()
        .find(|change| {
            change.effective_tick == tick
                && !recording.authored_reroutes.iter().any(|authored| {
                    authored.disposition == AuthoredDisposition::Applied
                        && authored.request.command_id == change.command_id
                })
        })
        .map(|change| RerouteVehicle {
            run: change.run,
            command_id: change.command_id,
            entity: change.entity.clone(),
            destination_xz_m: change.destination_xz_m,
        })
}

fn seed_child(
    parent: TaskId,
    child: TaskId,
    selected: &ObservedDelivery,
    retained: &[u8],
    destination: &Path,
) -> Ledger {
    let parent_store = Store::from_bytes(retained).unwrap();
    let child_store = Store::open(destination).unwrap();
    let event = format!("runs/{parent}/delivery/{}", selected.entity);
    let fact = parent_store
        .read()
        .unwrap()
        .definition(&format!("{event}/observation").parse().unwrap())
        .unwrap()
        .unwrap();
    parent_store
        .export(
            Selection {
                points: vec![selected.point],
                ..Selection::default()
            },
            &child_store,
        )
        .wait()
        .unwrap();
    let head = format!("runs/{child}/head").parse().unwrap();
    let event = format!("runs/{child}/delivery/{}", selected.entity);
    let inherited = event.parse().unwrap();
    let inherited_fact = format!("{event}/observation").parse().unwrap();
    let point = selected.point;
    child_store
        .transact(Durability::Immediate, move |txn| {
            txn.compare_and_set_ref(&head, None, Some(Target::Step(point)))?;
            txn.compare_and_set_ref(&inherited, None, Some(Target::Step(point)))?;
            txn.define(&inherited_fact, Some(&fact))
        })
        .wait()
        .unwrap();
    drop(child_store);
    Ledger::open(destination, child, []).unwrap()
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
        axum::serve(listener, app).await.unwrap();
    });
    let hub = url::Url::parse("http://unused.invalid/").unwrap();
    let caller = HubClient::new(
        hub.join("mcp/testing").unwrap(),
        reqwest::Client::new(),
        StaticBearer::new("unused"),
    );
    let request = NexusRunRequest {
        scenario_url: Some(format!("{origin}/delivery.rhai")),
        parent_report: None,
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
            if !original.recording.deliveries.is_empty()
                && readbacks.len() <= UNCHANGED_TICKS as usize
            {
                readbacks.push(boundary_readback(&original));
            }
        }
        original.recording.native_head = original.ledger.head().unwrap();
        original.recording.mission_outcome = "completed";
        (original.recording, readbacks)
    };
    let events = delivery_fields(&recording);
    let [selected, parent_later] = events.as_slice() else {
        panic!("parent must record both native deliveries")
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

    let mut reconstructed =
        Simulation::new(fresh, parent, &directory.path().join("reconstructed.redb")).unwrap();
    reconstructed.live = Some(live.start(parent).unwrap());
    for tick in 0..=selected.tick {
        if tick != 0 {
            step_at(
                &mut reconstructed,
                &live,
                reconstruct_control(&recording, tick),
            );
        }
        assert_eq!(
            reconstructed.recording.frames.last(),
            recording.frames.get(tick as usize),
            "prefix tick {tick}"
        );
    }
    assert_eq!(reconstructed.recording.reroutes, recording.reroutes);
    let replayed_events = delivery_fields(&reconstructed.recording);
    let [replayed] = replayed_events.as_slice() else {
        panic!("selected point is not an end-of-tick boundary")
    };
    assert_eq!(
        (&replayed.entity, replayed.tick, &replayed.receipt),
        (&selected.entity, selected.tick, &selected.receipt)
    );
    assert_eq!(boundary_readback(&reconstructed), readbacks[0]);

    let child_path = directory.path().join("child.redb");
    reconstructed.ledger = seed_child(parent, child, selected, &retained, &child_path);
    assert_eq!(reconstructed.ledger.head().unwrap(), selected.point);
    let inherited_pose = reconstructed
        .vehicles
        .iter()
        .find(|vehicle| vehicle.rover.entity == selected.entity)
        .unwrap()
        .delivery_observation();
    reconstructed.recording.deliveries[0] = reconstructed
        .ledger
        .post(&selected.entity, selected.tick, &inherited_pose)
        .unwrap();
    reconstructed.live = None;
    reconstructed.live = Some(live.start(child).unwrap());
    reconstructed.recording.invocation = child;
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
    let child_events = delivery_fields(&reconstructed.recording);
    let [child_first, child_later] = child_events.as_slice() else {
        panic!("continued world must measure the second delivery")
    };
    assert_eq!(child_first.point, selected.point);
    assert_eq!(child_first.receipt, selected.receipt);
    assert!(child_later.tick > parent_later.tick);
    assert_ne!(child_later.point, parent_later.point);
    assert_eq!(reconstructed.ledger.head().unwrap(), child_later.point);
    drop(reconstructed);
    let child_store = Store::from_bytes(&std::fs::read(child_path).unwrap()).unwrap();
    let engine = Engine::new(child_store.clone()).unwrap();
    assert_eq!(
        engine
            .ancestor(child_later.point, selected.point.step)
            .unwrap(),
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
    println!(
        "fork_tick={} unchanged_ticks={} child_command_tick={} parent_delivery_tick={} child_delivery_tick={} parent_recording={} parent_native={}",
        selected.tick,
        UNCHANGED_TICKS,
        action.effective_tick,
        parent_later.tick,
        child_later.tick,
        digest(&replay),
        digest(&retained)
    );
}
