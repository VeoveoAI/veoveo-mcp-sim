//! One executing WebSocket for an already admitted browser Task.
use super::{live::LiveRoutes, task::Admitted};
use crate::{
    api::{Digest, RunExecution, vehicle::PropertyValue},
    physics_kernel::{VehicleConfig, measurements::Sample},
};
use anyhow::{Context, Result, bail, ensure};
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

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum ClientMessage {
    Device { profile: String },
    Measure { sample: Sample },
    DeviceUnavailable,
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
    pub(super) fn send(&mut self, message: &impl serde::Serialize) -> Result<()> {
        let data = serde_json::to_string(message)?;
        let socket = &mut self.socket;
        self.runtime.block_on(async {
            tokio::select! {
                () = self.stop.cancelled() => bail!("the browser Task stopped"),
                result = tokio::time::timeout(FRAME_TIMEOUT, socket.send(Message::Text(data.into()))) => {
                    result.context("browser send timed out")?.context("browser disconnected")
                }
            }
        })
    }

    fn receive(&mut self, timeout: Duration) -> Result<ClientMessage> {
        let socket = &mut self.socket;
        self.runtime.block_on(async {
            let receive = async {
                loop {
                    match socket.recv().await.context("browser disconnected")?? {
                        Message::Text(data) => return serde_json::from_str(&data).map_err(|_| anyhow::anyhow!("invalid browser measurement message")),
                        Message::Ping(_) | Message::Pong(_) => continue,
                        _ => bail!("browser disconnected or sent an unsupported message"),
                    }
                }
            };
            tokio::select! {
                () = self.stop.cancelled() => bail!("the browser Task stopped"),
                result = tokio::time::timeout(timeout, receive) => result.context("browser measurement timed out")?,
            }
        })
    }

    pub(super) fn compatibility(&mut self, wasm_sha256: &Digest) -> Result<Digest> {
        let ClientMessage::Device { profile } = self.receive(FRAME_TIMEOUT)? else {
            bail!("the selected browser WebGPU device is unavailable");
        };
        ensure!(
            (1..=512).contains(&profile.len()) && !profile.chars().any(char::is_control),
            "invalid browser WebGPU device profile"
        );
        let mut hash = Sha256::new();
        hash.update(b"veoveo-browser-physics-device\0");
        hash.update(wasm_sha256.as_str());
        hash.update(profile);
        Ok(hex::encode(hash.finalize()).try_into().expect("SHA-256"))
    }

    pub(super) fn measured(&mut self, tick: u32) -> Result<Sample> {
        match self.receive(if tick == 0 {
            WORLD_TIMEOUT
        } else {
            FRAME_TIMEOUT
        })? {
            ClientMessage::Measure { sample } => Ok(sample),
            ClientMessage::DeviceUnavailable => {
                bail!("the browser WebGPU device was lost or unavailable")
            }
            ClientMessage::Device { .. } => bail!("unexpected browser device handshake"),
        }
    }
}
