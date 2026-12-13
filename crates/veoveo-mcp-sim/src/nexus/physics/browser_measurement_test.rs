//! A synthetic in-process peer exercises the real browser measurement and native ledger path.
use super::{Start, run_at};
use crate::{
    admission::digest,
    api::RunExecution,
    nexus::{InputDigests, Loaded, Rover, Rules, Scenario, browser, live::LiveRuns, rhai_engine},
    physics_kernel::{
        measurements::{ClientMessage, Verifier},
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
use std::{future::pending, io, sync::Arc, time::Duration};
use tokio::{
    io::{DuplexStream, duplex},
    sync::oneshot,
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
    MissingLink,
    UnexpectedReceipt,
}

async fn exercise(guest: &[u8], case: FinalSample) {
    let rover = Rover {
        vehicle_url: "test.wasm".into(),
        entity: ROVER.into(),
        properties: Vec::new(),
        start_xz_m: [0.0, 0.0],
        destination_xz_m: [0.4, 0.0],
        cruise_mps: 1.0,
        arrival_radius_m: 0.7,
        settle_ticks: FINAL_TICK,
    };
    let config = rover.physical_config();
    let vehicle = || Vehicle::admit(model::compile(guest).unwrap(), &[]).unwrap();
    let (verifier, _) =
        Verifier::prepare(std::slice::from_ref(&config), &mut [vehicle()], None).unwrap();
    let mut sample = verifier.initial_sample_for_test();
    assert_eq!(sample.links.len(), 2);
    let module_sha = digest(guest);
    let module = browser::VehicleModule::new(
        config,
        guest.to_vec(),
        module_sha.clone(),
        Vec::new(),
        Default::default(),
    );
    let scenario = Scenario {
        vehicles: vec![rover],
        max_ticks: FINAL_TICK,
        geographic_anchor: None,
        ground: None,
        native_economy: None,
    };
    scenario.validate().unwrap();
    let loaded = Loaded {
        scenario,
        rovers: vec![vehicle()],
        rules: Rules::new(rhai_engine().compile(RULE).unwrap()).unwrap(),
        digests: InputDigests {
            scenario: digest(RULE.as_bytes()),
            vehicles: vec![module_sha],
            setup_data: Vec::new(),
            visuals: Vec::new(),
            ground: None,
        },
        economics: None,
        browser_inputs: vec![module],
    };

    let run = TaskId::new();
    let live = Arc::new(LiveRuns::default());
    let mut lease = live.start_at(run, RunExecution::Browser).unwrap();
    let socket_rx = lease.browser.take().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delivery.redb");
    let worker_path = path.clone();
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
                parent: None,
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
    assert_eq!(open["vehicles"].as_array().unwrap().len(), 1);
    let mut initial_head = None;
    for tick in 0..=FINAL_TICK {
        if tick > 0 {
            let request = receive(&mut peer).await;
            assert_eq!(request["type"], "step");
            assert_eq!(request["tick"], tick);
            assert_eq!(request["controls"][0]["entity"], ROVER);
            assert!(request["controls"][0]["deliveredTick"].is_null());
            assert_eq!(live.window_ticks(run), Some((0, tick - 1)));
            let (published_tick, native) = live.current_native(run).unwrap();
            assert_eq!(published_tick, tick - 1);
            assert_eq!(*initial_head.get_or_insert(native.point), native.point);
            assert_eq!(native.point.step, 0);
        }
        if tick == FINAL_TICK {
            assert!(live.claim_browser(run).is_none());
        }
        sample.tick = if tick == FINAL_TICK && matches!(case, FinalSample::Stale) {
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
    let initial = initial_head.unwrap();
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
        FinalSample::Stale | FinalSample::MissingLink => Some("rejectedMeasurement"),
        FinalSample::UnexpectedReceipt => Some("rejectedMessage"),
    };
    if let Some(code) = diagnostic {
        let Err(error) = result else {
            panic!("a rejected sample returned a recording");
        };
        let failure = error.downcast_ref::<browser::Failure>().unwrap();
        assert_eq!(
            serde_json::to_value(failure).unwrap(),
            json!({"phase":"stepMeasurement","code":code,"expectedTick":FINAL_TICK})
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
        FinalSample::MissingLink,
        FinalSample::UnexpectedReceipt,
    ] {
        tokio::time::timeout(Duration::from_secs(15), exercise(&guest, case))
            .await
            .unwrap_or_else(|_| panic!("the in-process case {case:?} timed out"));
    }
}
