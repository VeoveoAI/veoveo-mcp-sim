//! One executing WebSocket for an already admitted browser Task.
use super::{live::LiveRoutes, task::Admitted};
use crate::{
    api::{Digest, RunExecution, vehicle::PropertyValue},
    physics_kernel::{
        VehicleConfig,
        measurements::{ClientMessage, Evidence, Verifier},
    },
};
use anyhow::Result;
use axum::{
    Extension, Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, time::Duration};
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::HubInternalIdentity;
use veoveo_task::{TaskSnapshot, TaskStatus};
use veoveo_types::TaskId;

const MAX_MEASUREMENT_BYTES: usize = 64 * 1024;
pub(super) const ATTACH_TIMEOUT: Duration = Duration::from_secs(90);
const FRAME_TIMEOUT: Duration = Duration::from_secs(15);
const WORLD_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn placement(task: &TaskSnapshot) -> Option<RunExecution> {
    Some(
        serde_json::from_value::<Admitted>(task.request.clone())
            .ok()?
            .nexus
            .request
            .execution,
    )
}

pub(crate) fn routes(live: LiveRoutes) -> Router {
    Router::new()
        .route("/execute/{run}/socket", get(join))
        .with_state(live)
}

async fn join(
    State(live): State<LiveRoutes>,
    Path(id): Path<String>,
    Extension(identity): Extension<HubInternalIdentity>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let Ok(run) = TaskId::parse(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(task) = live.browser_task(&identity, run).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if task.status != TaskStatus::Running {
        return StatusCode::CONFLICT.into_response();
    }
    let Some(claim) = live.claim_browser(run) else {
        return StatusCode::CONFLICT.into_response();
    };
    upgrade
        .max_message_size(MAX_MEASUREMENT_BYTES)
        .max_frame_size(MAX_MEASUREMENT_BYTES)
        .on_upgrade(move |socket| async move {
            let _ = claim.send(socket);
        })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Phase {
    Attach,
    Device,
    World,
    InitialMeasurement,
    StepMeasurement,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Code {
    Timeout,
    Disconnected,
    DeviceUnavailable,
    DeviceLost,
    RejectedMessage,
    RejectedMeasurement,
    ExecutionFailed,
    Stopped,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, thiserror::Error)]
#[error("browser execution failed in {phase:?} ({code:?})")]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Failure {
    phase: Phase,
    code: Code,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_tick: Option<u32>,
}

impl Failure {
    pub(super) fn new(phase: Phase, code: Code, expected_tick: Option<u32>) -> Self {
        Self {
            phase,
            code,
            expected_tick,
        }
    }

    fn measurement(tick: u32, code: Code) -> Self {
        let phase = if tick == 0 {
            Phase::InitialMeasurement
        } else {
            Phase::StepMeasurement
        };
        Self::new(phase, code, Some(tick))
    }
}

fn reply_failure(message: ClientMessage) -> Code {
    match message {
        ClientMessage::DeviceUnavailable {} => Code::DeviceUnavailable,
        ClientMessage::DeviceLost {} => Code::DeviceLost,
        ClientMessage::ExecutionFailed {} => Code::ExecutionFailed,
        _ => Code::RejectedMessage,
    }
}

fn compatibility_profile(message: ClientMessage) -> Result<String, Code> {
    match message {
        ClientMessage::Device { profile }
            if (1..=512).contains(&profile.len()) && !profile.chars().any(char::is_control) =>
        {
            Ok(profile)
        }
        ClientMessage::DeviceTimeout {} => Err(Code::Timeout),
        message => Err(reply_failure(message)),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VehicleModule {
    config: VehicleConfig,
    module: String,
    module_sha256: Digest,
    properties: Vec<PropertyValue>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    visuals: BTreeMap<String, Digest>,
}

impl VehicleModule {
    pub(super) fn new(
        config: VehicleConfig,
        bytes: Vec<u8>,
        module_sha256: Digest,
        properties: Vec<PropertyValue>,
        visuals: BTreeMap<String, Digest>,
    ) -> Self {
        Self {
            config,
            module: base64::engine::general_purpose::STANDARD.encode(bytes),
            module_sha256,
            properties,
            visuals,
        }
    }
}

pub(super) struct Session {
    run: TaskId,
    socket: WebSocket,
    runtime: tokio::runtime::Handle,
    stop: CancellationToken,
}

impl Session {
    pub(super) fn new(run: TaskId, socket: WebSocket, stop: CancellationToken) -> Self {
        Self {
            run,
            socket,
            stop,
            runtime: tokio::runtime::Handle::current(),
        }
    }

    pub(super) fn run(&self) -> TaskId {
        self.run
    }

    /// The Task owns the connection. The server advances its ledger after the acknowledged step.
    pub(super) fn send(&mut self, message: &impl serde::Serialize) -> Result<(), Code> {
        let data = serde_json::to_string(message).map_err(|_| Code::ExecutionFailed)?;
        let socket = &mut self.socket;
        self.runtime.block_on(async {
            tokio::select! {
                () = self.stop.cancelled() => Err(Code::Stopped),
                result = tokio::time::timeout(FRAME_TIMEOUT, socket.send(Message::Text(data.into()))) => {
                    result.map_err(|_| Code::Timeout)?.map_err(|_| Code::Disconnected)
                }
            }
        })
    }

    fn receive(&mut self, timeout: Duration) -> Result<ClientMessage, Code> {
        let socket = &mut self.socket;
        self.runtime.block_on(async {
            let receive = async {
                loop {
                    match socket.recv().await {
                        Some(Ok(Message::Text(data))) => return decode_reply(&data),
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                        Some(Ok(Message::Binary(_))) => return Err(Code::RejectedMessage),
                        Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(Code::Disconnected),
                    }
                }
            };
            tokio::select! {
                () = self.stop.cancelled() => Err(Code::Stopped),
                result = tokio::time::timeout(timeout, receive) => result.map_err(|_| Code::Timeout)?,
            }
        })
    }

    pub(super) fn compatibility(&mut self, wasm_sha256: &Digest) -> Result<Digest> {
        let failure = |code| Failure::new(Phase::Device, code, None);
        let message = self.receive(FRAME_TIMEOUT).map_err(failure)?;
        let profile = compatibility_profile(message).map_err(failure)?;
        let mut hash = Sha256::new();
        hash.update(b"veoveo-browser-physics-device\0");
        hash.update(wasm_sha256.as_str());
        hash.update(profile);
        Ok(hex::encode(hash.finalize()).try_into().expect("SHA-256"))
    }

    pub(super) fn measured(&mut self, tick: u32, verifier: &mut Verifier) -> Result<Evidence> {
        let failure = |code| Failure::measurement(tick, code);
        let message = self
            .receive(if tick == 0 {
                WORLD_TIMEOUT
            } else {
                FRAME_TIMEOUT
            })
            .map_err(failure)?;
        match message {
            ClientMessage::Measure(sample) => verifier
                .accept(sample, tick)
                .map_err(|_| failure(Code::RejectedMeasurement).into()),
            ClientMessage::ExecutionFailed {} if tick == 0 => {
                Err(Failure::new(Phase::World, Code::ExecutionFailed, Some(tick)).into())
            }
            message => Err(failure(reply_failure(message)).into()),
        }
    }
}

fn decode_reply(text: &str) -> Result<ClientMessage, Code> {
    serde_json::from_str(text).map_err(|_| Code::RejectedMessage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        assembly::PartTransform,
        live::{ObservationFrame, PoseObservation},
    };
    use serde_json::json;

    #[test]
    fn decimal_articulated_measurement_crosses_the_browser_wire() {
        let root = PartTransform {
            translation_m: [0.0, 0.15727997, -1.5],
            rotation_xyzw: [0.70710677, 0.0, 0.0, -0.70710677],
        };
        let wheel = PartTransform {
            translation_m: [0.25599998, 0.19009997, -1.7774999],
            rotation_xyzw: root.rotation_xyzw,
        };
        let frame = ObservationFrame {
            tick: 0,
            poses: vec![PoseObservation {
                entity: "rover-east".into(),
                translation_m: root.translation_m,
                rotation_xyzw: root.rotation_xyzw,
                velocity_mps: [0.0; 3],
            }],
            part_poses: vec![root, wheel],
        };
        let encoded = serde_json::to_string(&ClientMessage::Measure(frame.into())).unwrap();
        let ClientMessage::Measure(decoded) = decode_reply(&encoded).unwrap() else {
            panic!("measurement was not decoded");
        };
        assert_eq!(decoded.tick, 0);
        assert_eq!(decoded.roots[0].entity, "rover-east");
        assert_eq!(decoded.roots[0].pose, root);
        assert_eq!(decoded.links, [root, wheel]);

        let valid = serde_json::from_str::<serde_json::Value>(&encoded).unwrap();
        for (pointer, field) in [
            ("", "executionFailed"),
            ("/measure", "observations"),
            ("/measure/roots/0/pose", "velocityMps"),
            ("/measure/links/1", "grounded"),
        ] {
            let mut changed = valid.clone();
            changed.pointer_mut(pointer).unwrap()[field] = json!({});
            assert!(matches!(
                decode_reply(&changed.to_string()),
                Err(Code::RejectedMessage)
            ));
        }
    }

    #[test]
    fn a_closed_device_timeout_applies_only_before_the_world() {
        let encoded = serde_json::to_string(&ClientMessage::DeviceTimeout {}).unwrap();
        assert_eq!(encoded, r#"{"deviceTimeout":{}}"#);
        let timeout = compatibility_profile(decode_reply(&encoded).unwrap()).unwrap_err();
        assert_eq!(
            serde_json::to_value(Failure::new(Phase::Device, timeout, None)).unwrap(),
            json!({"phase":"device","code":"timeout"})
        );
        let measurement = Failure::measurement(0, reply_failure(decode_reply(&encoded).unwrap()));
        assert_eq!(
            serde_json::to_value(measurement).unwrap(),
            json!({"phase":"initialMeasurement","code":"rejectedMessage","expectedTick":0})
        );
        for invalid in [
            r#"{"deviceTimeout":{"details":"private"}}"#,
            r#"{"deviceTimeout":null}"#,
            r#"{"deviceTimeout":{},"deviceUnavailable":{}}"#,
        ] {
            assert!(matches!(decode_reply(invalid), Err(Code::RejectedMessage)));
        }
        assert!(matches!(
            compatibility_profile(decode_reply(r#"{"deviceUnavailable":{}}"#).unwrap()),
            Err(Code::DeviceUnavailable)
        ));
    }

    #[test]
    fn diagnostics_report_the_expected_tick_without_exposing_peer_inputs() {
        let message = decode_reply(r#"{"deviceLost":{}}"#).unwrap();
        let failure = Failure::measurement(17, reply_failure(message));
        assert_eq!(
            serde_json::to_value(failure).unwrap(),
            json!({"phase":"stepMeasurement","code":"deviceLost","expectedTick":17})
        );
        let Err(refused) = decode_reply(r#"{"deviceLost":{"error":"a peer supplied string"}}"#)
        else {
            panic!("unexpected browser message accepted");
        };
        let failure = Failure::measurement(0, refused);
        assert_eq!(
            serde_json::to_value(failure).unwrap(),
            json!({"phase":"initialMeasurement","code":"rejectedMessage","expectedTick":0})
        );
        assert_eq!(
            serde_json::to_value(Failure::new(Phase::Attach, Code::Timeout, None)).unwrap(),
            json!({"phase":"attach","code":"timeout"})
        );
    }
}
