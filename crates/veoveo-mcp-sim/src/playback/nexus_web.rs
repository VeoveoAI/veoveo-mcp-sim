//! Authenticated local-metre replay of one report's verified recording member.
use super::{Service, client, refused};
use crate::api::{RunInspection, replay::Replay};
use anyhow::{Context as _, Result, ensure};
use axum::{
    Extension, Router,
    body::Bytes,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::io::Read as _;
use veoveo_hub_sdk::{
    HubInternalIdentity,
    hosting::{ForwardedBearer, ServerCalls},
};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};
use veoveo_types::TaskId;

const PAGE: &str = include_str!("../../assets/nexus-replay.html");
const STYLES: &str = include_str!("../../assets/nexus-replay.css");
const SCRIPT: &str = include_str!("../../assets/nexus-replay.js");
const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'";

pub(super) struct ViewerBuild {
    id: String,
    glue: Bytes,
    wasm: Bytes,
}

impl ViewerBuild {
    pub(super) fn read(directory: &std::path::Path) -> Result<Self> {
        fn read(directory: &std::path::Path, name: &str, limit: u64) -> Result<Bytes> {
            let mut bytes = Vec::new();
            std::fs::File::open(directory.join(name))
                .with_context(|| format!("opening Sim viewer asset {name}"))?
                .take(limit + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                !bytes.is_empty() && bytes.len() as u64 <= limit,
                "invalid Sim viewer asset size for {name}"
            );
            Ok(bytes.into())
        }
        let glue = read(directory, "nexus_replay.js", 1024 * 1024)?;
        let wasm = read(directory, "nexus_replay_bg.wasm", 96 * 1024 * 1024)?;
        ensure!(
            wasm.starts_with(b"\0asm\x01\0\0\0"),
            "Sim viewer asset is not a Wasm module"
        );
        let mut digest = Sha256::new();
        for part in [
            PAGE.as_bytes(),
            SCRIPT.as_bytes(),
            STYLES.as_bytes(),
            &glue,
            &wasm,
        ] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part);
        }
        Ok(Self {
            id: hex::encode(digest.finalize()),
            glue,
            wasm,
        })
    }

    fn asset(&self, build: &str, file: &str) -> Response {
        if build != self.id {
            return StatusCode::NOT_FOUND.into_response();
        }
        match file {
            "viewer.css" => private_bytes("text/css; charset=utf-8", STYLES),
            "viewer.js" => private_bytes("text/javascript; charset=utf-8", SCRIPT),
            "nexus_replay.js" => private_bytes("text/javascript; charset=utf-8", self.glue.clone()),
            "nexus_replay_bg.wasm" => private_bytes("application/wasm", self.wasm.clone()),
            _ => StatusCode::NOT_FOUND.into_response(),
        }
    }
}

pub(super) fn routes() -> Router<Service> {
    Router::new()
        .route("/review/{report}/3d", get(page))
        .route("/review/{report}/3d/recording", get(recording))
        .route("/review/replay/{build}/{file}", get(asset))
}

pub(crate) fn canonical_nexus_uri(origin: Option<&str>, report: ArtifactId) -> Option<String> {
    super::canonical_uri(origin, report).map(|url| format!("{url}/3d"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    tick: Option<String>,
}

impl Selection {
    fn tick(self) -> Result<u32> {
        let Some(tick) = self.tick else { return Ok(0) };
        let value = tick.parse::<u32>()?;
        ensure!(tick == value.to_string(), "invalid replay tick");
        Ok(value)
    }
}

async fn authorized_report(id: String, artifacts: &ArtifactClient) -> Result<RunInspection> {
    let report = crate::runs::inspect_report(ArtifactId::parse(id)?, artifacts)
        .await
        .map_err(|_| anyhow::anyhow!("report is unavailable"))?;
    require_member(&report)?;
    Ok(report)
}

fn require_member(report: &RunInspection) -> Result<()> {
    ensure!(
        report.document["backend"] == "nexus" && report.pose_recording.is_some(),
        "Nexus recording is unavailable"
    );
    Ok(())
}

fn validate_replay(report: &RunInspection, bytes: &[u8], tick: u32) -> Result<()> {
    let replay = Replay::read(bytes)?;
    let task = report.document["taskId"]
        .as_str()
        .context("missing run ID")?;
    ensure!(
        replay.invocation == TaskId::parse(task)?
            && report.document["physical"]["mission"]["lastTick"] == replay.last_tick()
            && tick <= replay.last_tick(),
        "recording differs from the report or requested tick"
    );
    Ok(())
}

async fn page(
    State(service): State<Service>,
    Path(id): Path<String>,
    selection: Result<Query<Selection>, QueryRejection>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let result = async {
        selection?.0.tick()?;
        let artifacts = client(&calls, &identity, &bearer, &service.http)?;
        authorized_report(id, &artifacts).await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    if result.is_err() {
        return refused();
    }
    let Some(build) = service.replay else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CACHE_CONTROL, "private, no-store")],
            "The Bevy WebGPU viewer is unavailable on this service.",
        )
            .into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        PAGE.replace("__BUILD__", &build.id),
    )
        .into_response()
}

async fn recording(
    State(service): State<Service>,
    Path(id): Path<String>,
    selection: Result<Query<Selection>, QueryRejection>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let result = async {
        let tick = selection?.0.tick()?;
        let artifacts = client(&calls, &identity, &bearer, &service.http)?;
        let report = authorized_report(id, &artifacts).await?;
        let bytes = crate::runs::read_nexus_recording(&report, &artifacts).await?;
        tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            validate_replay(&report, &bytes, tick)?;
            Ok(bytes)
        })
        .await?
    }
    .await;
    match result {
        Ok(bytes) => private_bytes("application/json", bytes),
        Err(_) => refused(),
    }
}

async fn asset(
    State(service): State<Service>,
    Path((build, file)): Path<(String, String)>,
) -> Response {
    match service.replay {
        Some(viewer) => viewer.asset(&build, &file),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn private_bytes(content_type: &'static str, body: impl IntoResponse) -> Response {
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn current_member_and_exact_retained_tick_are_required_independently_of_snapshot() {
        let task = TaskId::new();
        let bytes = serde_json::to_vec(&json!({
            "format": crate::api::replay::RECORDING_FORMAT,
            "frame": crate::api::live::NEXUS_FRAME,
            "invocation": task, "ticksPerSecond": 60,
            "vehicles": [{"entity":"rover", "halfExtentsM":[0.2,0.2,0.2],
                "startXzM":[0.0,0.0], "destinationXzM":[0.5,0.0]}],
            "frames": (0..=1).map(|tick| json!({"tick":tick,"poses":[{
                "entity":"rover","translationM":[tick as f32 / 2.0,0.2,0.0],
                "rotationXyzw":[0.0,0.0,0.0,1.0],"velocityMps":[0.0,0.0,0.0]
            }]})).collect::<Vec<_>>(),
            "deliveries":[{"tick":1,"entity":"rover","event":"delivery/rover"}], "reroutes":[]
        }))
        .unwrap();
        let member = ArtifactId::new();
        let mut report = RunInspection {
            report: ArtifactId::new(),
            name: "fixture".into(),
            created_at: String::new(),
            sha256: crate::admission::digest(b"report"),
            document: json!({"backend":"nexus","taskId":task,"physical":{"mission":{"lastTick":1}},
                "outputs":{"recording":{"artifact":member}}}),
            replay_arguments: None,
            pose_recording: None,
            review_uri: None,
        };
        assert!(require_member(&report).is_err());
        report.pose_recording = Some(member);
        assert!(require_member(&report).is_ok());
        assert!(validate_replay(&report, &bytes, 0).is_ok());
        assert!(validate_replay(&report, &bytes, 1).is_ok());
        assert!(validate_replay(&report, &bytes, 2).is_err());
        report.document["taskId"] = json!(TaskId::new());
        assert!(validate_replay(&report, &bytes, 1).is_err());
    }

    #[test]
    fn report_url_has_a_fixed_origin_and_tick_and_data_are_private() {
        let id = ArtifactId::new();
        assert_eq!(
            canonical_nexus_uri(Some("https://sim.apps.example"), id),
            Some(format!("https://sim.apps.example/review/{id}/3d"))
        );
        assert!(canonical_nexus_uri(Some("https://sim.apps.example/?other=1"), id).is_none());
        assert_eq!(Selection { tick: None }.tick().unwrap(), 0);
        for tick in ["00", "-1", "+1", "4294967296", "1.0"] {
            assert!(
                Selection {
                    tick: Some(tick.into())
                }
                .tick()
                .is_err()
            );
        }
        let data = private_bytes("application/json", b"{}".to_vec());
        assert_eq!(data.headers()[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(data.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(
            refused().headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert!(!PAGE.contains("http://") && !PAGE.contains("https://"));
    }

    #[test]
    fn viewer_only_serves_a_matched_same_origin_build() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("nexus_replay.js"), b"export {};").unwrap();
        let wasm = directory.path().join("nexus_replay_bg.wasm");
        std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
        let build = ViewerBuild::read(directory.path()).unwrap();
        let page = PAGE.replace("__BUILD__", &build.id);
        assert!(page.contains(&format!("/review/replay/{}/viewer.js", build.id)));
        let response = build.asset(&build.id, "nexus_replay_bg.wasm");
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/wasm");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert_eq!(
            build.asset("stale", "nexus_replay_bg.wasm").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            build.asset(&build.id, "recording").status(),
            StatusCode::NOT_FOUND
        );
        std::fs::write(&wasm, b"invalid").unwrap();
        assert!(ViewerBuild::read(directory.path()).is_err());
    }
}
