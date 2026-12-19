//! A synthetic in-process peer exercises the real browser measurement and native ledger path.
use super::{AuthoredDisposition, Recording, Start, authored_reroute_id, run_at};
use crate::{
    admission::digest,
    api::{RunExecution, live::RerouteVehicle, replay::Replay},
    nexus::{InputDigests, Loaded, Rover, Scenario, browser, fork, live::LiveRuns, script},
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
const RULE: &str = "fn qualifies(distance_m, speed_mps, settled_ticks) { settled_ticks >= 8 }";
const DESCRIPTOR: &[u8] = br#"{
    "abiVersion":2, "name":"Test rover", "version":"1", "description":"Stationary test assembly",
    "controls":[], "observations":[], "assembly":{
        "observationLink":"base", "observations":[],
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
    let (rules, script) = script::fixture(&format!("fn scenario() {{ #{{}} }} {rule}"));
    let (world, _, economics) = super::super::world::fixture::build(&rovers);
    let digests = InputDigests {
        script: script.digest().unwrap(),
        world: super::super::world::fixture::meaning(),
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
        world,
    };
    scenario.validate().unwrap();
    let loaded = Loaded {
        scenario,
        rovers: vehicles,
        rules,
        digests,
        economics,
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
        assert!(request["controls"][0]["observedTick"].is_null());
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
    let event = format!("runs/{run}/observation/{ROVER}");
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
        let [delivery] = recording.observations.as_slice() else {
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
    let rule = format!(r#"{RULE} fn on_observation(t, r) {{ throw "no delivery expected"; }}"#);
    let (loaded, mut sample) = admitted(&guest, vec![rover], &rule, last_tick);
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
    assert!(recording.observations.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_browser_waits_for_rhai_tick_decisions_before_issuing_controls() {
    let guest = neutral_guest();
    let rule = format!(
        "{RULE} {}",
        r#"fn on_tick(tick, rovers) {
            if tick == 2 { #{entity: "rover", destination_xz_m: [4.0, 0.0]} }
            else { () }
        }"#
    );
    let (loaded, mut sample) = admitted(&guest, vec![rover()], &rule, 3);
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        mut peer, worker, ..
    } = Fixture::start(&dir.path().join("script.redb"), loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=2 {
        read_step(&mut peer, tick, rover().destination_xz_m).await;
        // Even an on_tick that returned () at the preceding step stays serial.
        assert!(
            tokio::time::timeout(Duration::from_millis(100), receive(&mut peer))
                .await
                .is_err()
        );
        send_sample(&mut peer, &mut sample, tick).await;
    }
    read_step(&mut peer, 3, [4.0, 0.0]).await;
    send_sample(&mut peer, &mut sample, 3).await;
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (recording, _) = worker.await.unwrap().unwrap();
    assert_eq!(recording.reroutes.len(), 1);
    assert_eq!(recording.reroutes[0].effective_tick, 3);
    assert_eq!(recording.authored_reroutes[0].source_tick, 2);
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
            assert_eq!(request["controls"][0]["observedTick"], delivered);
            assert!(request["controls"][1]["observedTick"].is_null());
        }
        for tick in batch {
            send_sample(&mut peer, &mut sample, tick).await;
        }
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (parent, _) = worker.await.unwrap().unwrap();
    let original = std::fs::read(&parent_path).unwrap();
    let selected = &parent.observations[0];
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
        refused: Vec::new(),
        authored: Vec::new(),
        observations: parent.observations.clone(),
        moves: Vec::new(),
        snapshot: original.clone(),
    };
    let (loaded, mut sample) = course();
    let child_path = dir.path().join("child.redb");
    let Fixture {
        run,
        live,
        mut peer,
        worker,
    } = Fixture::start(&child_path, loaded, Some(evidence)).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=8 {
        let request = read_step(&mut peer, tick, rover().destination_xz_m).await;
        assert!(request["controls"][0]["observedTick"].is_null());
    }
    // The live child has no accepted frame until the selected native prefix is verified.
    assert_eq!(live.window_ticks(run), None);
    for tick in 1..=8 {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    for tick in 9..=16 {
        let request = read_step(&mut peer, tick, rover().destination_xz_m).await;
        assert_eq!(request["controls"][0]["observedTick"], 8);
    }
    assert_eq!(live.window_ticks(run), Some((8, 8)));
    for tick in 9..=16 {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (child, _) = worker.await.unwrap().unwrap();
    assert_eq!(child.frames, parent.frames);
    assert_eq!(child.observations[0].point, selected.point);
    assert_eq!(child.observations[1].tick, parent.observations[1].tick);
    assert_ne!(child.observations[1].point, parent.observations[1].point);
    assert_eq!(std::fs::read(&parent_path).unwrap(), original);

    // These are actual accepted Axionomy receipts from the synthetic measurement
    // peer. Resolve them through the native fork prefix, including the parent's
    // later (unshared) delivery at the same tick as the child's independent one.
    use crate::{api::RunInspection, history::nexus::origins::resolve_retained_fixture};
    use veoveo_mcp_artifact::contract::ArtifactId;
    let report = |recording: &Recording, snapshot: &[u8], parent: Value, fork: Value| {
        let snapshot_sha256 = digest(snapshot);
        let document = json!({
            "backend":"nexus","taskId":recording.invocation,
            "inputDigests":recording.input_digests,"parentReport":parent,"forkOrigin":fork,
            "physical":{"semanticSnapshotSha256":snapshot_sha256,
                "mission":{"point":recording.native_head,"lastTick":recording.frames.last().unwrap().tick,
                    "observations":recording.observations,"nativeMoves":recording.native_moves}},
            "outputs":{"semanticSnapshot":{"artifact":ArtifactId::new(),"sha256":snapshot_sha256}}
        });
        RunInspection {
            report: ArtifactId::new(),
            name: "synthetic observations".into(),
            created_at: String::new(),
            sha256: digest(&serde_json::to_vec(&document).unwrap()),
            document,
            replay_arguments: None,
            pose_recording: None,
            recording_geographic: false,
            task_input_reuse: None,
            review_uri: None,
        }
    };
    let parent_report = report(&parent, &original, Value::Null, Value::Null);
    let child_native = std::fs::read(child_path).unwrap();
    let child_report = report(
        &child,
        &child_native,
        json!({"artifact":parent_report.report,"sha256":parent_report.sha256}),
        json!({"parentTask":parent_run,"point":axionomy_studio_api::PointId::from(selected.point).to_string(),"tick":selected.tick}),
    );
    let parent_sources = [(&parent_report, original.as_slice())];
    let child_sources = [
        (&child_report, child_native.as_slice()),
        (&parent_report, original.as_slice()),
    ];
    let parent_origins = resolve_retained_fixture(&parent_sources, None).unwrap();
    let child_origins = resolve_retained_fixture(&child_sources, None).unwrap();
    assert_eq!(parent_origins.events.len(), 2);
    assert_eq!(child_origins.events.len(), 2);
    assert_eq!(child_origins.events[0], parent_origins.events[0]);
    assert_eq!(child_origins.events[0].origin_task, parent_run);
    assert_eq!(child_origins.events[1].origin_task, run);
    assert_ne!(child_origins.events[1], parent_origins.events[1]);
    let selected_origins = resolve_retained_fixture(&child_sources, Some(selected.point)).unwrap();
    assert_eq!(
        selected_origins.events,
        vec![parent_origins.events[0].clone()]
    );
    assert!(resolve_retained_fixture(&child_sources[..1], None).is_err());
    use crate::{api::metric::Operation, nexus::metric::count};
    for (origins, new_count, total_count) in [
        (&parent_origins, 2, 2),
        (&child_origins, 1, 2),
        (&selected_origins, 0, 1),
    ] {
        assert_eq!(count(Operation::DistinctOriginEvents, origins), new_count);
        assert_eq!(count(Operation::AllDistinctEvents, origins), total_count);
    }
    for (label, origins) in [
        ("native-P", parent_origins),
        ("native-C", child_origins),
        ("native-C-early", selected_origins),
    ] {
        println!(
            "event-origins {label} {}",
            serde_json::to_string(&origins).unwrap()
        );
    }
}

const FIRST_DELIVERY: u32 = 8;
const SECOND_DELIVERY: u32 = 24;
const SCRIPT_TARGET: [f32; 2] = [0.5, 3.0];

fn dispatch_course(guest: &[u8], hook: &str, second_settle_ticks: u32) -> (Loaded, Sample) {
    let rule = format!(
        r#"{RULE}
        fn {hook}(tick, rovers) {{
            if rovers[1].observed_this_tick {{
                if tick == 8 && !rovers[0].observed_this_tick {{
                    throw "the simultaneous delivery is missing";
                }}
                #{{entity: "second", destination_xz_m: [0.6, 3.0]}}
            }} else if rovers[0].observed_this_tick {{
                #{{entity: "second", destination_xz_m: [0.5, 3.0]}}
            }} else if "{hook}" == "on_observation" {{
                throw "unexpected callback without delivery";
            }}
        }}"#
    );
    admitted(
        guest,
        vec![
            rover(),
            Rover {
                entity: "second".into(),
                start_xz_m: [0.0, 3.0],
                destination_xz_m: [0.4, 3.0],
                settle_ticks: second_settle_ticks,
                ..rover()
            },
        ],
        &rule,
        30,
    )
}

async fn read_dispatch_step(
    peer: &mut WebSocketStream<DuplexStream>,
    tick: u32,
    target: [f32; 2],
    delivery: Value,
) {
    let step = read_step(peer, tick, rover().destination_xz_m).await;
    assert_eq!(step["controls"][0]["observedTick"], delivery);
    assert_eq!(step["controls"][1]["entity"], "second");
    let destination: [f32; 2] =
        serde_json::from_value(step["controls"][1]["destinationXzM"].clone()).unwrap();
    assert_eq!(destination, target);
    assert!(step["controls"][1]["observedTick"].is_null());
}

async fn complete_dispatch(
    peer: &mut WebSocketStream<DuplexStream>,
    sample: &mut Sample,
    target: [f32; 2],
) {
    let next = FIRST_DELIVERY + 1;
    read_dispatch_step(peer, next, target, json!(FIRST_DELIVERY)).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(100), receive(peer))
            .await
            .is_err()
    );
    send_sample(peer, sample, next).await;
    for batch in [next + 1..=next + 12, next + 13..=SECOND_DELIVERY] {
        for tick in batch.clone() {
            read_dispatch_step(peer, tick, target, json!(FIRST_DELIVERY)).await;
        }
        for tick in batch {
            send_sample(peer, sample, tick).await;
        }
    }
    assert_eq!(receive(peer).await["type"], "retaining");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_delivery_callback_reconstructs_its_prefix_and_rekeys_the_pending_route() {
    let guest = neutral_guest();
    let course = || dispatch_course(&guest, "on_observation", 16);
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
    // The delivery callback permits issuance through its earliest possible event.
    for tick in 1..=FIRST_DELIVERY {
        read_dispatch_step(&mut peer, tick, [0.4, 3.0], Value::Null).await;
    }
    for tick in 1..=FIRST_DELIVERY {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    complete_dispatch(&mut peer, &mut sample, SCRIPT_TARGET).await;
    let (parent, _) = worker.await.unwrap().unwrap();
    assert_eq!(parent.observations.len(), 2);
    assert_eq!(parent.observations[1].tick, SECOND_DELIVERY);
    let [applied, terminal] = parent.authored_reroutes.as_slice() else {
        panic!("expected one applied action and one terminal action");
    };
    assert_eq!(applied.source_tick, FIRST_DELIVERY);
    assert_eq!(applied.disposition, AuthoredDisposition::Applied);
    assert_eq!(terminal.source_tick, SECOND_DELIVERY);
    assert_eq!(terminal.disposition, AuthoredDisposition::RunFinished);
    assert_eq!(parent.reroutes.len(), 1);
    assert_eq!(parent.reroutes[0].effective_tick, FIRST_DELIVERY + 1);

    let (loaded, mut sample) = dispatch_course(&guest, "on_tick", 16);
    let Fixture {
        mut peer, worker, ..
    } = Fixture::start(&dir.path().join("every-tick.redb"), loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=SECOND_DELIVERY {
        let (target, delivered) = if tick <= FIRST_DELIVERY {
            ([0.4, 3.0], Value::Null)
        } else {
            (SCRIPT_TARGET, json!(FIRST_DELIVERY))
        };
        read_dispatch_step(&mut peer, tick, target, delivered).await;
        send_sample(&mut peer, &mut sample, tick).await;
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (serial, _) = worker.await.unwrap().unwrap();
    assert_eq!(serial.frames, parent.frames);
    assert_eq!(serial.observations[0].tick, FIRST_DELIVERY);
    assert_eq!(serial.observations[1].tick, SECOND_DELIVERY);
    assert_eq!(serial.reroutes.len(), 1);
    assert_eq!(
        serial.reroutes[0].effective_tick,
        parent.reroutes[0].effective_tick
    );
    assert_eq!(serial.reroutes[0].destination_xz_m, SCRIPT_TARGET);

    let original = std::fs::read(&parent_path).unwrap();
    let selected = &parent.observations[0];
    assert_eq!(selected.tick, FIRST_DELIVERY);
    let evidence = fork::Evidence {
        binding: fork::Binding {
            parent_task: parent_run,
            point: axionomy_studio_api::PointId::from(selected.point).to_string(),
            tick: selected.tick,
        },
        point: selected.point,
        continuation_id: parent.continuation_id.clone().unwrap(),
        recording: Replay::read(&serde_json::to_vec(&parent).unwrap()).unwrap(),
        refused: Vec::new(),
        authored: serde_json::from_value(serde_json::to_value(&parent.authored_reroutes).unwrap())
            .unwrap(),
        observations: parent.observations.clone(),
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
    for tick in 1..=FIRST_DELIVERY {
        read_dispatch_step(&mut peer, tick, [0.4, 3.0], Value::Null).await;
    }
    // The live child has no accepted frame until the selected native prefix is verified.
    assert_eq!(live.window_ticks(run), None);
    let premature = RerouteVehicle {
        run,
        command_id: uuid::Uuid::from_u128(1),
        entity: "second".into(),
        destination_xz_m: [0.65, 3.0],
    };
    assert!(live.enqueue(premature).await.is_err());
    for tick in 1..=FIRST_DELIVERY {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    complete_dispatch(&mut peer, &mut sample, SCRIPT_TARGET).await;
    let (child, _) = worker.await.unwrap().unwrap();
    assert_eq!(child.frames, parent.frames);
    assert_eq!(child.observations[0].point, selected.point);
    assert_eq!(child.observations[1].tick, parent.observations[1].tick);
    assert_ne!(child.observations[1].point, parent.observations[1].point);
    assert_eq!(child.reroutes.len(), 1);
    let action = &child.authored_reroutes[0];
    assert_eq!(action.run, run);
    assert_eq!(action.command_id, authored_reroute_id(run, FIRST_DELIVERY));
    assert_ne!(action.command_id, applied.command_id);
    assert_eq!(action.disposition, AuthoredDisposition::Applied);
    assert_eq!(child.reroutes[0].effective_tick, FIRST_DELIVERY + 1);
    assert_eq!(std::fs::read(&parent_path).unwrap(), original);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn caller_waiting_at_the_delivery_barrier_supersedes_the_delivery_callback() {
    let (loaded, mut sample) = dispatch_course(&neutral_guest(), "on_observation", 16);
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        run,
        live,
        mut peer,
        worker,
    } = Fixture::start(&dir.path().join("caller.redb"), loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=FIRST_DELIVERY {
        read_dispatch_step(&mut peer, tick, [0.4, 3.0], Value::Null).await;
    }
    assert_eq!(live.window_ticks(run), Some((0, 0)));
    let caller_target = [0.65, 3.0];
    let mut command = std::pin::pin!(live.enqueue(RerouteVehicle {
        run,
        command_id: uuid::Uuid::from_u128(1),
        entity: "second".into(),
        destination_xz_m: caller_target,
    }));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(command.as_mut().poll(&mut cx).is_pending());
    for tick in 1..=FIRST_DELIVERY {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    complete_dispatch(&mut peer, &mut sample, caller_target).await;
    let receipt = command.await.unwrap();
    let (recording, _) = worker.await.unwrap().unwrap();
    assert_eq!(recording.reroutes, vec![receipt]);
    assert_eq!(recording.reroutes[0].effective_tick, FIRST_DELIVERY + 1);
    assert_eq!(recording.observations[0].tick, FIRST_DELIVERY);
    assert_eq!(recording.observations[1].tick, SECOND_DELIVERY);
    assert_eq!(recording.authored_reroutes[0].source_tick, FIRST_DELIVERY);
    assert_eq!(
        recording.authored_reroutes[0].disposition,
        AuthoredDisposition::Superseded
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simultaneous_terminal_deliveries_produce_one_callback_action_after_both_receipts() {
    let (loaded, mut sample) = dispatch_course(&neutral_guest(), "on_observation", FIRST_DELIVERY);
    let dir = tempfile::tempdir().unwrap();
    let Fixture {
        mut peer, worker, ..
    } = Fixture::start(&dir.path().join("simultaneous.redb"), loaded, None).await;
    send_sample(&mut peer, &mut sample, 0).await;
    for tick in 1..=FIRST_DELIVERY {
        read_dispatch_step(&mut peer, tick, [0.4, 3.0], Value::Null).await;
    }
    for tick in 1..=FIRST_DELIVERY {
        send_sample(&mut peer, &mut sample, tick).await;
    }
    assert_eq!(receive(&mut peer).await["type"], "retaining");
    let (recording, _) = worker.await.unwrap().unwrap();
    assert_eq!(recording.mission_outcome, "completed");
    assert_eq!(recording.observations.len(), 2);
    assert!(
        recording
            .observations
            .iter()
            .all(|delivery| delivery.tick == FIRST_DELIVERY)
    );
    assert!(recording.reroutes.is_empty());
    let [terminal] = recording.authored_reroutes.as_slice() else {
        panic!("expected one callback action for both observations");
    };
    assert_eq!(terminal.disposition, AuthoredDisposition::RunFinished);
    assert_eq!(terminal.source_tick, FIRST_DELIVERY);
    assert_eq!(terminal.destination_xz_m, [0.6, 3.0]);
}

// Controlled in-process browser measurements, real fixed-step host and
// native permit law. Both route origins request identical coordinates.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permit_routes_from_caller_and_script_share_one_native_exchange() {
    use crate::nexus::{economy, world};
    use axionomy::{Quantity, path};

    for caller_wins in [true, false] {
        let rule = format!(
            r#"{RULE}
            fn on_tick(tick, rovers) {{
                if tick == 8 || tick == 14 {{
                    #{{entity:"second", destination_xz_m:[0.5,3.0]}}
                }} else if tick == 16 {{
                    #{{entity:"second", destination_xz_m:[0.6,3.0]}}
                }}
            }}"#
        );
        let (mut loaded, mut sample) = admitted(
            &neutral_guest(),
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
            &rule,
            30,
        );
        let (world, admission, law) = world::fixture::build_with_route(
            &loaded.scenario.vehicles,
            Some(economy::RouteEffect {
                entity: "second".into(),
                destination_xz_m: SCRIPT_TARGET,
            }),
        );
        loaded.scenario.world = world;
        loaded.digests.world = admission.meaning().unwrap();
        loaded.economics = law;
        let directory = tempfile::tempdir().unwrap();
        let snapshot = directory.path().join("permit.redb");
        let Fixture {
            run,
            live,
            mut peer,
            worker,
        } = Fixture::start(&snapshot, loaded, None).await;
        let request = RerouteVehicle {
            run,
            command_id: if caller_wins {
                uuid::Uuid::from_u128(1)
            } else {
                authored_reroute_id(run, FIRST_DELIVERY)
            },
            entity: "second".into(),
            destination_xz_m: SCRIPT_TARGET,
        };
        send_sample(&mut peer, &mut sample, 0).await;
        for tick in 1..FIRST_DELIVERY {
            read_dispatch_step(&mut peer, tick, [0.4, 3.0], Value::Null).await;
            send_sample(&mut peer, &mut sample, tick).await;
        }
        read_dispatch_step(&mut peer, FIRST_DELIVERY, [0.4, 3.0], Value::Null).await;
        let mut first = caller_wins.then(|| Box::pin(live.enqueue(request.clone())));
        if let Some(first) = &mut first {
            assert!(
                first
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
        }
        send_sample(&mut peer, &mut sample, FIRST_DELIVERY).await;
        read_dispatch_step(
            &mut peer,
            FIRST_DELIVERY + 1,
            SCRIPT_TARGET,
            json!(FIRST_DELIVERY),
        )
        .await;
        send_sample(&mut peer, &mut sample, FIRST_DELIVERY + 1).await;
        let acknowledged = match first {
            Some(first) => Some(first.await.unwrap()),
            None => None,
        };
        // The accepted command has already been measured and committed. Queue
        // each retry during the next in-flight measurement, before its tick
        // boundary, to exercise the actual idempotency and refusal paths.
        let requests = [
            request.clone(),
            RerouteVehicle {
                destination_xz_m: [0.6, 3.0],
                ..request.clone()
            },
            RerouteVehicle {
                command_id: uuid::Uuid::from_u128(2),
                destination_xz_m: [0.6, 3.0],
                ..request.clone()
            },
            RerouteVehicle {
                command_id: uuid::Uuid::from_u128(3),
                ..request.clone()
            },
        ];
        for (index, attempt) in requests.into_iter().enumerate() {
            let tick = FIRST_DELIVERY + 2 + index as u32;
            read_dispatch_step(&mut peer, tick, SCRIPT_TARGET, json!(FIRST_DELIVERY)).await;
            let mut queued = std::pin::pin!(live.enqueue(attempt));
            assert!(
                queued
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending()
            );
            send_sample(&mut peer, &mut sample, tick).await;
            let reply = queued.await;
            if index == 0 && caller_wins {
                assert_eq!(reply.unwrap(), *acknowledged.as_ref().unwrap());
            } else {
                assert!(reply.is_err(), "route request {index} must be refused");
            }
        }
        for tick in FIRST_DELIVERY + 6..=SECOND_DELIVERY {
            read_dispatch_step(&mut peer, tick, SCRIPT_TARGET, json!(FIRST_DELIVERY)).await;
            send_sample(&mut peer, &mut sample, tick).await;
        }
        assert_eq!(receive(&mut peer).await["type"], "retaining");
        let (recording, _) = worker.await.unwrap().unwrap();
        assert_eq!(recording.mission_outcome, "completed");
        assert_eq!(recording.observations.len(), 2);
        assert_eq!(recording.reroutes.len(), 1);
        assert_eq!(recording.native_moves.len(), 1);
        let route = &recording.reroutes[0];
        let movement = &recording.native_moves[0];
        let origin = if caller_wins {
            economy::RouteOrigin::Caller
        } else {
            economy::RouteOrigin::Script
        };
        assert_eq!(route.origin, origin);
        assert_eq!(movement.origin, origin);
        assert_eq!(movement.request.command_id, request.command_id);
        assert_eq!(movement.reroute.as_ref(), Some(route));
        assert_eq!(movement.effective_tick, FIRST_DELIVERY + 1);
        assert_eq!(movement.receipt.exchange().rate(), &path!("detour"));
        let [first, exhausted, unmatched] = recording.authored_reroutes.as_slice() else {
            panic!("the three script proposals must be retained");
        };
        assert_eq!(
            first.disposition,
            if caller_wins {
                AuthoredDisposition::Superseded
            } else {
                AuthoredDisposition::Applied
            }
        );
        assert_eq!(exhausted.disposition, AuthoredDisposition::Refused);
        assert_eq!(unmatched.disposition, AuthoredDisposition::Refused);
        assert!(exhausted.reason.is_some() && unmatched.reason.is_some());
        // The changed-payload / cross-origin replay never creates an accepted
        // command. Only the fresh unmatched and exhausted requests add refusals.
        assert_eq!(recording.refused_reroutes.len(), 2);
        assert!(
            recording
                .refused_reroutes
                .iter()
                .any(|refusal| refusal.request.command_id == uuid::Uuid::from_u128(2))
        );
        assert!(
            recording
                .refused_reroutes
                .iter()
                .any(|refusal| refusal.request.command_id == uuid::Uuid::from_u128(3))
        );
        let native = axionomy_engine::Engine::new(Store::open(&snapshot).unwrap()).unwrap();
        let before = native.reach(movement.request.point.point()).unwrap();
        let after = native.reach(movement.point.point()).unwrap();
        let final_state = native.reach(recording.native_head).unwrap();
        let permit = path!("permit");
        let account = path!("rover/second");
        assert_eq!(
            before.state.economy.balance(&account, &permit),
            Quantity::new(1)
        );
        assert_eq!(
            after.state.economy.balance(&account, &permit),
            Quantity::new(0)
        );
        assert_eq!(
            final_state.state.economy.balance(&account, &permit),
            Quantity::new(0)
        );
        assert_eq!(
            final_state
                .state
                .economy
                .balance(&account, &path!("delivered")),
            Quantity::new(1)
        );
    }
}
