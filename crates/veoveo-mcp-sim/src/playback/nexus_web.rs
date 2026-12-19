//! Authenticated local-metre replay of one report's verified recording member.
use super::{Service, client, refused};
use crate::api::{
    RunInspection,
    live::{ObservationState, ReadVehicleVisual, RunObservations},
};
use anyhow::{Context as _, Result, ensure};
use axum::{
    Extension, Router,
    body::Bytes,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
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

pub(crate) struct ViewerBuild {
    id: String,
    glue: Bytes,
    wasm: Bytes,
    gzip_glue: Option<Bytes>,
    gzip_wasm: Option<Bytes>,
}

impl ViewerBuild {
    pub(super) fn kernel_digest(&self) -> crate::api::Digest {
        hex::encode(Sha256::digest(&self.wasm))
            .try_into()
            .expect("SHA-256")
    }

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
        let gzip = |name, limit| -> Result<Option<Bytes>> {
            if !directory.join(name).try_exists()? {
                return Ok(None);
            }
            let bytes = read(directory, name, limit)?;
            ensure!(
                bytes.starts_with(b"\x1f\x8b"),
                "invalid compressed viewer asset"
            );
            Ok(Some(bytes))
        };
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
            gzip_glue: gzip("nexus_replay.js.gz", 1024 * 1024)?,
            gzip_wasm: gzip("nexus_replay_bg.wasm.gz", 96 * 1024 * 1024)?,
        })
    }

    fn asset(&self, build: &str, file: &str, accepts_gzip: bool) -> Response {
        if build != self.id {
            return StatusCode::NOT_FOUND.into_response();
        }
        let (mime, bytes, compressed) = match file {
            "viewer.css" => (
                "text/css; charset=utf-8",
                Bytes::from_static(STYLES.as_bytes()),
                None,
            ),
            "viewer.js" => (
                "text/javascript; charset=utf-8",
                Bytes::from_static(SCRIPT.as_bytes()),
                None,
            ),
            "nexus_replay.js" => (
                "text/javascript; charset=utf-8",
                self.glue.clone(),
                self.gzip_glue.as_ref(),
            ),
            "nexus_replay_bg.wasm" => (
                "application/wasm",
                self.wasm.clone(),
                self.gzip_wasm.as_ref(),
            ),
            _ => return StatusCode::NOT_FOUND.into_response(),
        };
        let use_gzip = compressed.filter(|_| accepts_gzip);
        let mut response = (
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "private, no-cache"),
                (header::VARY, "Accept-Encoding"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            use_gzip.cloned().unwrap_or(bytes),
        )
            .into_response();
        if use_gzip.is_some() {
            response.headers_mut().insert(
                header::CONTENT_ENCODING,
                header::HeaderValue::from_static("gzip"),
            );
        }
        response
    }
}

pub(super) fn routes() -> Router<Service> {
    Router::new()
        .route("/review/{report}/3d", get(page))
        .route("/review/{report}/3d/recording", get(recording))
        .route("/review/replay/{build}/{file}", get(asset))
        .route("/live/{run}/3d", get(live_page))
        .route("/live/{run}/3d/observations", get(live_observations))
        .route("/execute/{run}", get(execute))
        .route("/execute/{run}/status", get(execution_status))
        .route("/simulation/visuals/{run}/{file}", get(visual))
}

async fn visual(
    State(service): State<Service>,
    Path((run, file)): Path<(String, String)>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let Some(request) = ReadVehicleVisual::from_asset_path(&format!("{run}/{file}")) else {
        return refused();
    };
    let Ok(caller) = calls.for_request(&identity, &bearer) else {
        return refused();
    };
    match service
        .live
        .visual_bytes(service.hub, &identity, caller, &request)
        .await
    {
        Ok(bytes) => private_bytes("model/gltf-binary", bytes),
        Err(_) => refused(),
    }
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
    let replay = crate::runs::parse_nexus_recording(report, bytes)?;
    ensure!(
        tick <= replay.last_tick(),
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

async fn live_page(
    State(service): State<Service>,
    Path(id): Path<String>,
    Extension(identity): Extension<HubInternalIdentity>,
) -> Response {
    let (Ok(run), Some(build)) = (TaskId::parse(&id), service.replay.as_deref()) else {
        return refused();
    };
    if service.live.observer_task(&identity, run).await.is_err() {
        return refused();
    }
    viewer_page(PAGE.replace("__BUILD__", &build.id).replace(
        "__TASK_URL__",
        &safe_attribute(task_url(service.hub, run).as_str()),
    ))
}

async fn live_observations(
    State(service): State<Service>,
    Path(id): Path<String>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let Ok(run) = TaskId::parse(&id) else {
        return refused();
    };
    let Ok(task) = service.live.observer_task(&identity, run).await else {
        return refused();
    };
    let (view, report) = service
        .live
        .observations(&task, || {
            client(&calls, &identity, &bearer, &service.http).ok()
        })
        .await;
    observation_response(view, report)
}

fn observation_response(view: RunObservations, report: Option<ArtifactId>) -> Response {
    let link = report
        .filter(|_| view.state == ObservationState::Stopped && !view.frames.is_empty())
        .map(|report| {
            HeaderValue::from_str(&format!(
                "</review/{report}/3d>; rel=related; type=\"text/html\""
            ))
            .expect("a report UUID forms a valid replay link")
        });
    let mut response = private_bytes("application/json", axum::Json(view));
    if let Some(link) = link {
        response.headers_mut().insert(header::LINK, link);
    }
    response
}

fn task_url(mut hub: url::Url, run: TaskId) -> url::Url {
    hub.set_path("/apps/sim/runs");
    hub.set_query(None);
    hub.query_pairs_mut()
        .append_pair("view", "runs")
        .append_pair("task", &run.to_string());
    hub
}

async fn execute(
    State(service): State<Service>,
    Path(id): Path<String>,
    Extension(identity): Extension<HubInternalIdentity>,
) -> Response {
    let (Ok(run), Some(build)) = (TaskId::parse(&id), service.replay) else {
        return refused();
    };
    if service.live.browser_task(&identity, run).await.is_err() {
        return refused();
    }
    let task_url = task_url(service.hub.clone(), run);
    let mut app = service.hub.clone();
    app.set_path("/apps/sim/runs");
    app.set_query(None);
    let page = PAGE
        .replace("__BUILD__", &build.id)
        .replace("__TASK_URL__", &safe_attribute(task_url.as_str()))
        .replace("__APP_URL__", &safe_attribute(app.as_str()));
    viewer_page(page)
}

fn viewer_page(page: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        page,
    )
        .into_response()
}

async fn execution_status(
    State(service): State<Service>,
    Path(id): Path<String>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let (Ok(run), Ok(artifacts)) = (
        TaskId::parse(&id),
        client(&calls, &identity, &bearer, &service.http),
    ) else {
        return refused();
    };
    let Ok(task) = service.live.browser_task(&identity, run).await else {
        return refused();
    };
    let status = service.live.browser_status(&task, &artifacts).await;
    private_bytes("application/json", axum::Json(status))
}

fn safe_attribute(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn asset(
    State(service): State<Service>,
    Path((build, file)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match service.replay {
        Some(viewer) => viewer.asset(&build, &file, accepts_gzip(&headers)),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|field| field.split(','))
        .any(|value| {
            let mut parts = value.split(';');
            parts
                .next()
                .is_some_and(|part| part.trim().eq_ignore_ascii_case("gzip"))
                && parts.all(|part| {
                    part.trim()
                        .strip_prefix("q=")
                        .and_then(|q| q.parse::<f32>().ok())
                        .is_some_and(|q| q > 0.0 && q <= 1.0)
                })
        })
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
            "format": crate::api::replay::RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()},
            "frame": crate::api::live::NEXUS_FRAME,
            "invocation": task, "ticksPerSecond": 60,
            "vehicles": [{"entity":"rover", "halfExtentsM":[0.2,0.2,0.2],
                "startXzM":[0.0,0.0], "destinationXzM":[0.5,0.0]}],
            "frames": (0..=1).map(|tick| json!({"tick":tick,"poses":[{
                "entity":"rover","translationM":[tick as f32 / 2.0,0.2,0.0],
                "rotationXyzw":[0.0,0.0,0.0,1.0],"velocityMps":[0.0,0.0,0.0]
            }]})).collect::<Vec<_>>(),
            "observations":[{"tick":1,"entity":"rover","event":"observation/rover"}], "reroutes":[]
        }))
        .unwrap();
        let member = ArtifactId::new();
        let mut report = RunInspection {
            report: ArtifactId::new(),
            name: "fixture".into(),
            created_at: String::new(),
            sha256: crate::admission::digest(b"report"),
            document: json!({"backend":"nexus","taskId":task,"inputDigests":{"world":crate::api::ObservationMeaning::fixture()},"physical":{"mission":{"lastTick":1}},
                "outputs":{"recording":{"artifact":member}}}),
            replay_arguments: None,
            pose_recording: None,
            recording_geographic: false,
            task_input_reuse: None,
            review_uri: None,
        };
        assert!(require_member(&report).is_err());
        report.pose_recording = Some(member);
        assert!(require_member(&report).is_ok());
        assert!(validate_replay(&report, &bytes, 0).is_ok());
        assert!(validate_replay(&report, &bytes, 1).is_ok());
        assert!(validate_replay(&report, &bytes, 2).is_err());
        let meaning = report.document["inputDigests"]["world"].clone();
        report.document["inputDigests"]["world"]["eventType"] =
            json!("https://veoveo.ai/vocab/StationInspection");
        assert!(validate_replay(&report, &bytes, 1).is_err());
        report.document["inputDigests"]["world"] = meaning;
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

    #[tokio::test]
    async fn observation_link_requires_an_admitted_nonempty_stopped_window() {
        use crate::api::live::{NEXUS_FRAME, ObservationFrame};

        let report = ArtifactId::new();
        let link = format!("</review/{report}/3d>; rel=related; type=\"text/html\"");
        for (state, admitted, empty, linked) in [
            (ObservationState::Waiting, Some(report), true, false),
            (ObservationState::Advancing, Some(report), false, false),
            (ObservationState::Stopped, Some(report), true, false),
            (ObservationState::Stopped, None, false, false),
            (ObservationState::Stopped, Some(report), false, true),
        ] {
            let view = RunObservations {
                run: TaskId::new(),
                frame: NEXUS_FRAME.into(),
                state,
                ticks_per_second: 60,
                meaning: None,
                geographic_anchor: None,
                ground: None,
                vehicles: Vec::new(),
                first_tick: (!empty).then_some(1),
                last_tick: (!empty).then_some(1),
                frames: if empty {
                    Vec::new()
                } else {
                    vec![ObservationFrame {
                        tick: 1,
                        poses: Vec::new(),
                        part_poses: Vec::new(),
                    }]
                },
                routes: Vec::new(),
            };
            let expected = serde_json::to_vec(&view).unwrap();
            let response = observation_response(view, admitted);
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-store"
            );
            let actual = response.headers().get(header::LINK);
            assert_eq!(
                actual.map(|value| value.to_str().unwrap()),
                linked.then_some(link.as_str())
            );
            let body = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            assert_eq!(body.as_ref(), expected.as_slice());
        }
        assert!(!refused().headers().contains_key(header::LINK));
    }

    #[test]
    fn viewer_only_serves_a_matched_same_origin_build() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("nexus_replay.js"), b"export {};").unwrap();
        let wasm = directory.path().join("nexus_replay_bg.wasm");
        std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
        std::fs::write(
            directory.path().join("nexus_replay_bg.wasm.gz"),
            b"\x1f\x8b",
        )
        .unwrap();
        let build = ViewerBuild::read(directory.path()).unwrap();
        let compressed = build.asset(&build.id, "nexus_replay_bg.wasm", true);
        assert_eq!(compressed.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(compressed.headers()[header::VARY], "Accept-Encoding");
        let page = PAGE.replace("__BUILD__", &build.id);
        assert!(page.contains(&format!("/review/replay/{}/viewer.js", build.id)));
        let response = build.asset(&build.id, "nexus_replay_bg.wasm", false);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "application/wasm");
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-cache"
        );
        assert_eq!(
            build.asset("stale", "nexus_replay_bg.wasm", false).status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            build.asset(&build.id, "recording", false).status(),
            StatusCode::NOT_FOUND
        );
        std::fs::write(&wasm, b"invalid").unwrap();
        assert!(ViewerBuild::read(directory.path()).is_err());
    }
}
