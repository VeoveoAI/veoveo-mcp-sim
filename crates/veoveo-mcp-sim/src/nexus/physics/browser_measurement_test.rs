//! A synthetic in-process peer exercises the real browser measurement and native ledger path.
use super::{Recording, Start, run_at};
use crate::{
    admission::digest,
    api::{RunExecution, live::RerouteVehicle, replay::Replay},
    nexus::{
        InputDigests, Loaded, Rover, Rules, Scenario, browser, fork, live::LiveRuns, rhai_engine,
    },
    physics_kernel::{
        measurements::{ClientMessage, Sample, Verifier},
        model,
        vehicle::Vehicle,
    },
};
use axionomy::paths::Paths;
use axionomy_store::{Store, Target};
use axum::{
    Router,
    extract::ws::{WebSocket, WebSocketUpgrade},
    routing::get,
    serve::Listener,
};
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    future::{Future, pending},
    io,
    path::Path,
    sync::Arc,
    task::{Context, Waker},
    time::Duration,
};
use tokio::{
    io::{DuplexStream, duplex},
    sync::oneshot,
    task::JoinHandle,
};
use tokio_tungstenite::{WebSocketStream, client_async, tungstenite::Message};
use tokio_util::sync::CancellationToken;
use veoveo_types::TaskId;

const FINAL_TICK: u32 = 8;
const ROVER: &str = "rover";
const RULE: &str = "fn delivered(distance_m, speed_mps, settled_ticks) { settled_ticks >= 8 }";
const DESCRIPTOR: &[u8] = br#"{
    "abiVersion":2, "name":"Test rover", "version":"1", "description":"Stationary test assembly",
    "controls":[], "observations":[], "assembly":{
        "deliveryLink":"base", "observations":[],
        "motors":[{"slot":1,"joint":"axle","maxVelocityRadS":4,"maxEffortNm":2}]
    }
}"#;
const URDF: &[u8] = br#"
<robot name="stationary">
  <link name="base">
    <inertial><mass value="2"/><inertia ixx="0.1" ixy="0" ixz="0" iyy="0.1" iyz="0" izz="0.1"/></inertial>
    <collision><geometry><box size="0.4 0.4 0.4"/></geometry></collision>
  </link>
  <link name="wheel">
    <inertial><mass value="1"/><inertia ixx="0.01" ixy="0" ixz="0" iyy="0.01" iyz="0" izz="0.01"/></inertial>
    <collision><origin rpy="1.57079632679 0 0"/><geometry><cylinder radius="0.2" length="0.1"/></geometry></collision>
  </link>
  <joint name="axle" type="continuous">
    <parent link="base"/><child link="wheel"/><origin xyz="0 0.28 0"/>
    <axis xyz="0 1 0"/><limit effort="3" velocity="5"/>
  </joint>
</robot>
"#;

fn sized(out: &mut Vec<u8>, bytes: &[u8]) {
    let mut size = bytes.len();
    while size >= 128 {
        out.push(u8::try_from(size & 0x7f).unwrap() | 0x80);
        size >>= 7;
    }
    out.push(u8::try_from(size).unwrap());
    out.extend_from_slice(bytes);
}

fn neutral_guest() -> Vec<u8> {
    // Four minimal Wasm functions, in export order. Return ABI 2, accept an
    // observation, accept a step, and command a zero motor target.
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    let types: &[u8] = &[
        3, 0x60, 0, 1, 0x7f, 0x60, 2, 0x7f, 0x7d, 1, 0x7f, 0x60, 1, 0x7f, 1, 0x7d,
    ];
    let functions: &[u8] = &[4, 0, 1, 1, 2];
    let mut exports = vec![4];
    for (name, index) in [
        ("vehicle_abi_version", 0),
        ("vehicle_set_observation", 1),
        ("vehicle_step", 2),
        ("vehicle_motor_target_rad_s", 3),
    ] {
        sized(&mut exports, name.as_bytes());
        exports.extend([0, index]);
    }
    let mut code = vec![4];
    for body in [
        &[0, 0x41, 2, 0x0b][..],
        &[0, 0x41, 1, 0x0b],
        &[0, 0x41, 1, 0x0b],
        &[0, 0x43, 0, 0, 0, 0, 0x0b],
    ] {
        sized(&mut code, body);
    }
    for (id, data) in [(1, types), (3, functions), (7, &exports), (10, &code)] {
        module.push(id);
        sized(&mut module, data);
    }
    for (name, data) in [
        ("ai.veoveo.vehicle", DESCRIPTOR),
        ("ai.veoveo.vehicle.urdf", URDF),
    ] {
        let mut custom = Vec::new();
        sized(&mut custom, name.as_bytes());
        custom.extend_from_slice(data);
        module.push(0);
        sized(&mut module, &custom);
    }
    module
}

struct InProcessListener(Option<DuplexStream>);

impl Listener for InProcessListener {
    type Io = DuplexStream;
    type Addr = ();

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        if let Some(stream) = self.0.take() {
            (stream, ())
        } else {
            pending().await
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(())
    }
}

async fn peers(
    live: Arc<LiveRuns>,
    run: TaskId,
    receive: oneshot::Receiver<WebSocket>,
) -> (WebSocket, WebSocketStream<DuplexStream>) {
    let router = Router::new().route(
        "/fixture",
        get(move |upgrade: WebSocketUpgrade| {
            let live = live.clone();
            async move {
                let send = live.claim_browser(run).expect("waiting test executor");
                upgrade.on_upgrade(move |socket| async move {
                    assert!(send.send(socket).is_ok());
                })
            }
        }),
    );
    let (client, server) = duplex(16 * 1024);
    let acceptor = tokio::spawn(async move {
        axum::serve(InProcessListener(Some(server)), router)
            .await
            .unwrap();
    });
    let (peer, _) = client_async("ws://fixture.invalid/fixture", client)
        .await
        .unwrap();
    let socket = receive.await.unwrap();
    acceptor.abort();
    (socket, peer)
}

async fn receive(peer: &mut WebSocketStream<DuplexStream>) -> Value {
    let Message::Text(frame) = peer.next().await.unwrap().unwrap() else {
        panic!("expected a Sim message from the in-process peer");
    };
    serde_json::from_str(&frame).unwrap()
}

#[derive(Clone, Copy, Debug)]
enum FinalSample {
    Valid,
    Stale,
    StaleWithStepsOutstanding,
    MissingLink,
    UnexpectedReceipt,
}

fn rover() -> Rover {
    Rover {
        vehicle_url: "test.wasm".into(),
        entity: ROVER.into(),
        properties: Vec::new(),
        start_xz_m: [0.0, 0.0],
        destination_xz_m: [0.4, 0.0],
        cruise_mps: 1.0,
        arrival_radius_m: 0.7,
        settle_ticks: FINAL_TICK,
    }
}

fn admitted(guest: &[u8], rovers: Vec<Rover>, rule: &str, max_ticks: u32) -> (Loaded, Sample) {
    let configs: Vec<_> = rovers.iter().map(Rover::physical_config).collect();
    let vehicles: Vec<_> = rovers
        .iter()
        .map(|_| Vehicle::admit(model::compile(guest).unwrap(), &[]).unwrap())
        .collect();
    let mut test_vehicles = rovers
        .iter()
        .map(|_| Vehicle::admit(model::compile(guest).unwrap(), &[]).unwrap())
        .collect::<Vec<_>>();
    let (verifier, _) = Verifier::prepare(&configs, &mut test_vehicles, None).unwrap();
    let sample = verifier.initial_sample_for_test();
    assert_eq!(sample.links.len(), 2 * rovers.len());
    let module_sha = digest(guest);
    let modules = configs
        .into_iter()
        .map(|config| {
            browser::VehicleModule::new(
                config,
                guest.to_vec(),
                module_sha.clone(),
                Vec::new(),
                Default::default(),
            )
        })
        .collect();
    let digests = InputDigests {
        scenario: digest(rule.as_bytes()),
        vehicles: vec![module_sha; rovers.len()],
        setup_data: Vec::new(),
        visuals: Vec::new(),
        ground: None,
    };
    let scenario = Scenario {
        vehicles: rovers,
        max_ticks,
        geographic_anchor: None,
        ground: None,
        native_economy: None,
    };
    scenario.validate().unwrap();
    let loaded = Loaded {
        scenario,
        rovers: vehicles,
        rules: Rules::new(rhai_engine().compile(rule).unwrap()).unwrap(),
        digests,
        economics: None,
        browser_inputs: modules,
    };
    (loaded, sample)
}

type Worker = JoinHandle<anyhow::Result<(Recording, Option<browser::Session>)>>;

struct Fixture {
    run: TaskId,
    live: Arc<LiveRuns>,
    peer: WebSocketStream<DuplexStream>,
    worker: Worker,
}

impl Fixture {
    async fn start(path: &Path, loaded: Loaded, parent: Option<fork::Evidence>) -> Self {
        let vehicle_count = loaded.scenario.vehicles.len();
        let run = TaskId::new();
        let live = Arc::new(LiveRuns::default());
        let mut lease = live.start_at(run, RunExecution::Browser).unwrap();
        let socket_rx = lease.browser.take().unwrap();
        let worker_path = path.to_owned();
        let (socket, mut peer) = peers(live.clone(), run, socket_rx).await;
        let worker = tokio::task::spawn_blocking(move || {
            let stop = CancellationToken::new();
            let mut session = browser::Session::new(run, socket, stop.clone());
            let compatibility = session.compatibility(&digest(b"offline browser fixture"))?;
            run_at(
                loaded,
                run,
                &worker_path,
                &stop,
                Some(lease),
                Start {
                    parent,
                    starting_move: None,
                    browser: Some((session, compatibility)),
                },
            )
        });
        let device = ClientMessage::Device {
            profile: "in-process".into(),
        };
        peer.send(Message::Text(
            serde_json::to_string(&device).unwrap().into(),
        ))
        .await
        .unwrap();
        let open = receive(&mut peer).await;
        assert_eq!(open["type"], "open");
        assert_eq!(open["run"], json!(run));
        assert_eq!(open["vehicles"].as_array().unwrap().len(), vehicle_count);
        Self {
            run,
            live,
            peer,
            worker,
        }
    }
}

async fn send_sample(peer: &mut WebSocketStream<DuplexStream>, sample: &mut Sample, tick: u32) {
    sample.tick = tick;
    peer.send(Message::Text(json!({"measure":sample}).to_string().into()))
        .await
        .unwrap();
}

async fn read_step(
    peer: &mut WebSocketStream<DuplexStream>,
    tick: u32,
    destination: [f32; 2],
) -> Value {
    let step = receive(peer).await;
    assert_eq!(step["type"], "step");
    assert_eq!(step["tick"], tick);
    assert_eq!(step["controls"][0]["entity"], ROVER);
    let measured: [f32; 2] =
        serde_json::from_value(step["controls"][0]["destinationXzM"].clone()).unwrap();
    assert_eq!(measured, destination);
    step
}

async fn exercise(guest: &[u8], case: FinalSample) {
    let (loaded, mut sample) = admitted(guest, vec![rover()], RULE, FINAL_TICK + 2);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delivery.redb");
    let Fixture {
        run,
        live,
        mut peer,
        worker,
    } = Fixture::start(&path, loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=FINAL_TICK {
        let request = read_step(&mut peer, tick, rover().destination_xz_m).await;
        assert!(request["controls"][0]["deliveredTick"].is_null());
    }
    assert_eq!(live.window_ticks(run), Some((0, 0)));
    let (published_tick, native) = live.current_native(run).unwrap();
    assert_eq!(published_tick, 0);
    let initial = native.point;
    assert_eq!(initial.step, 0);
    assert!(live.claim_browser(run).is_none());
    let sample_end = if matches!(case, FinalSample::StaleWithStepsOutstanding) {
        FINAL_TICK - 2
    } else {
        FINAL_TICK
    };
    for tick in 1..=sample_end {
        sample.tick = if tick == sample_end
            && matches!(
                case,
                FinalSample::Stale | FinalSample::StaleWithStepsOutstanding
            ) {
            tick - 1
        } else {
            tick
        };
        if tick == FINAL_TICK && matches!(case, FinalSample::MissingLink) {
            assert!(sample.links.pop().is_some());
        }
        let mut wire = json!({"measure":sample});
        if tick == FINAL_TICK && matches!(case, FinalSample::UnexpectedReceipt) {
            wire["measure"]["receipt"] = json!({});
        }
        peer.send(Message::Text(wire.to_string().into()))
            .await
            .unwrap();
    }
    if matches!(case, FinalSample::Valid) {
        assert_eq!(receive(&mut peer).await["type"], "retaining");
    }
    let result = worker.await.unwrap();
    assert_eq!(live.window_ticks(run), None);
    let store = Store::open(&path).unwrap();
    let reader = store.read().unwrap();
    let head = reader
        .reference(&format!("runs/{run}/head").parse().unwrap())
        .unwrap();
    let event = format!("runs/{run}/delivery/{ROVER}");
    let reference = reader.reference(&event.parse().unwrap()).unwrap();
    let fact = reader
        .definition(&format!("{event}/observation").parse().unwrap())
        .unwrap();
    assert_eq!(reader.last_step(initial.run).unwrap(), Some(0));
    let diagnostic = match case {
        FinalSample::Valid => None,
        FinalSample::Stale | FinalSample::StaleWithStepsOutstanding | FinalSample::MissingLink => {
            Some("rejectedMeasurement")
        }
        FinalSample::UnexpectedReceipt => Some("rejectedMessage"),
    };
    if let Some(code) = diagnostic {
        let Err(error) = result else {
            panic!("a rejected sample returned a recording");
        };
        let failure = error.downcast_ref::<browser::Failure>().unwrap();
        assert_eq!(
            serde_json::to_value(failure).unwrap(),
            json!({"phase":"stepMeasurement","code":code,"expectedTick":sample_end})
        );
        assert_eq!(head, Some(Target::Step(initial)));
        assert_eq!(reference, None);
        assert!(fact.is_none());
    } else {
        let (recording, _) = result.unwrap();
        assert_eq!(recording.mission_outcome, "completed");
        assert_eq!(
            recording
                .frames
                .iter()
                .map(|frame| frame.tick)
                .collect::<Vec<_>>(),
            (0..=FINAL_TICK).collect::<Vec<_>>()
        );
        let [delivery] = recording.deliveries.as_slice() else {
            panic!("the valid sample must deliver once");
        };
        assert_eq!(delivery.entity, ROVER);
        assert_eq!(delivery.tick, FINAL_TICK);
        let point = delivery.point;
        assert_eq!(head, Some(Target::Step(point)));
        assert_eq!(reference, head);
        assert_eq!(reader.run(point.run).unwrap().unwrap().from, Some(initial));
        assert_eq!(point.step, initial.step + 1);
        assert_eq!(reader.last_step(point.run).unwrap(), Some(point.step));
        let observed: Value = serde_json::from_slice(&fact.unwrap()).unwrap();
        assert_eq!(observed[0], FINAL_TICK);
        let mut before = reader.state::<Paths>(initial).unwrap().unwrap();
        let receipts = reader
            .replay(&mut before, point.run, initial.step, point.step)
            .unwrap();
        let [receipt] = receipts.as_slice() else {
            panic!("a delivery must replay one native receipt");
        };
        assert_eq!(
            serde_json::to_value(receipt).unwrap(),
            serde_json::to_value(&delivery.receipt).unwrap()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_measurement_rejection_precedes_native_delivery_commit() {
    let guest = neutral_guest();
    for case in [
        FinalSample::Valid,
        FinalSample::Stale,
        FinalSample::StaleWithStepsOutstanding,
        FinalSample::MissingLink,
        FinalSample::UnexpectedReceipt,
    ] {
        tokio::time::timeout(Duration::from_secs(15), exercise(&guest, case))
            .await
            .unwrap_or_else(|_| panic!("the in-process case {case:?} timed out"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_window_drains_before_a_waiting_caller_command_and_stops_at_the_tick_limit() {
    let guest = neutral_guest();
    let mut rover = rover();
    rover.settle_ticks = 24;
    let initial = rover.destination_xz_m;
    let changed = [4.0, 0.0];
    let last_tick = 15;
    let (loaded, mut sample) = admitted(&guest, vec![rover], RULE, last_tick);
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        run,
        live,
        mut peer,
        worker,
    } = Fixture::start(&dir.path().join("limit.redb"), loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=12 {
        read_step(&mut peer, tick, initial).await;
    }
    assert_eq!(live.window_ticks(run), Some((0, 0)));
    let mut command = std::pin::pin!(live.enqueue(RerouteVehicle {
        run,
        command_id: uuid::Uuid::from_u128(1),
        entity: ROVER.into(),
        destination_xz_m: changed,
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(command.as_mut().poll(&mut cx).is_pending());
    for tick in 1..=12 {
        send_sample(&mut peer, &mut sample, tick).await;
    }

    read_step(&mut peer, 13, changed).await;
    assert_eq!(live.window_ticks(run), Some((0, 12)));
    assert!(command.as_mut().poll(&mut cx).is_pending());
    send_sample(&mut peer, &mut sample, 13).await;
    let receipt = command.await.unwrap();
    assert_eq!(receipt.effective_tick, 13);
    for tick in 14..=last_tick {
        read_step(&mut peer, tick, changed).await;
    }
    for tick in 14..=last_tick {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (recording, _) = worker.await.unwrap().unwrap();
    assert_eq!(recording.frames.last().unwrap().tick, last_tick);
    assert_eq!(recording.reroutes, vec![receipt]);
    assert!(recording.deliveries.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_browser_waits_for_rhai_tick_decisions_before_issuing_controls() {
    let guest = neutral_guest();
    let rule = format!(
        "{RULE} {}",
        r#"fn on_tick(tick, rovers) {
            if tick == 1 { #{entity: "rover", destination_xz_m: [4.0, 0.0]} }
            else { () }
        }"#
    );
    let (loaded, mut sample) = admitted(&guest, vec![rover()], &rule, 3);
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        mut peer, worker, ..
    } = Fixture::start(&dir.path().join("script.redb"), loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    read_step(&mut peer, 1, rover().destination_xz_m).await;
    for tick in 1..=3 {
        send_sample(&mut peer, &mut sample, tick).await;
        if tick < 3 {
            read_step(&mut peer, tick + 1, [4.0, 0.0]).await;
        }
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (recording, _) = worker.await.unwrap().unwrap();
    assert_eq!(recording.reroutes.len(), 1);
    assert_eq!(recording.reroutes[0].effective_tick, 2);
    assert_eq!(recording.authored_reroutes[0].source_tick, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_fork_reconstructs_an_unchanged_prefix_before_issuing_child_controls() {
    let guest = neutral_guest();
    let course = || {
        admitted(
            &guest,
            vec![
                rover(),
                Rover {
                    entity: "second".into(),
                    start_xz_m: [0.0, 3.0],
                    destination_xz_m: [0.4, 3.0],
                    settle_ticks: 16,
                    ..rover()
                },
            ],
            RULE,
            24,
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let parent_path = dir.path().join("parent.redb");
    let (loaded, mut sample) = course();
    let Fixture {
        run: parent_run,
        mut peer,
        worker,
        ..
    } = Fixture::start(&parent_path, loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for (batch, delivered) in [(1..=8, Value::Null), (9..=16, json!(8))] {
        for tick in batch.clone() {
            let request = read_step(&mut peer, tick, rover().destination_xz_m).await;
            assert_eq!(request["controls"][0]["deliveredTick"], delivered);
            assert!(request["controls"][1]["deliveredTick"].is_null());
        }
        for tick in batch {
            send_sample(&mut peer, &mut sample, tick).await;
        }
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (parent, _) = worker.await.unwrap().unwrap();
    let original = std::fs::read(&parent_path).unwrap();
    let selected = &parent.deliveries[0];
    assert_eq!(selected.tick, 8);
    let evidence = fork::Evidence {
        binding: fork::Binding {
            parent_task: parent_run,
            point: axionomy_studio_api::PointId::from(selected.point).to_string(),
            tick: selected.tick,
        },
        point: selected.point,
        continuation_id: parent.continuation_id.clone().unwrap(),
        recording: Replay::read(&serde_json::to_vec(&parent).unwrap()).unwrap(),
        authored: Vec::new(),
        deliveries: parent.deliveries.clone(),
        moves: Vec::new(),
        snapshot: original.clone(),
    };
    let (loaded, mut sample) = course();
    let Fixture {
        run,
        live,
        mut peer,
        worker,
    } = Fixture::start(&dir.path().join("child.redb"), loaded, Some(evidence)).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=8 {
        let request = read_step(&mut peer, tick, rover().destination_xz_m).await;
        assert!(request["controls"][0]["deliveredTick"].is_null());
    }
    // The live child has no accepted frame until the selected native prefix is verified.
    assert_eq!(live.window_ticks(run), None);
    for tick in 1..=8 {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    for tick in 9..=16 {
        let request = read_step(&mut peer, tick, rover().destination_xz_m).await;
        assert_eq!(request["controls"][0]["deliveredTick"], 8);
    }
    assert_eq!(live.window_ticks(run), Some((8, 8)));
    for tick in 9..=16 {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (child, _) = worker.await.unwrap().unwrap();
    assert_eq!(child.frames, parent.frames);
    assert_eq!(child.deliveries[0].point, selected.point);
    assert_eq!(child.deliveries[1].tick, parent.deliveries[1].tick);
    assert_ne!(child.deliveries[1].point, parent.deliveries[1].point);
    assert_eq!(std::fs::read(&parent_path).unwrap(), original);
}
