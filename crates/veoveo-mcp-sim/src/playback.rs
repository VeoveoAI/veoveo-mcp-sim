//! Native app-origin read-only review and current-caller compressed media ranges.
mod nexus_web;
use crate::{
    admission::{Reader, digest},
    api::RunInspection,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Extension, Router,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
pub(crate) use nexus_web::ViewerBuild;
pub(crate) use nexus_web::canonical_nexus_uri;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::io::AsyncReadExt as _;
use veoveo_hub_sdk::{
    HubInternalIdentity,
    hosting::{ForwardedBearer, ServerCalls},
};
use veoveo_mcp_artifact::{
    client::{ArtifactClient, ArtifactClientError},
    contract::{ArtifactId, ArtifactRecord, ArtifactState, ReadArtifact},
};

const MAP_LIMIT: u64 = 16 * 1024 * 1024;
const VIDEO_LIMIT: u64 = 96 * 1024 * 1024;
#[derive(Clone)]
struct Service {
    hub: url::Url,
    http: reqwest::Client,
    replay: Option<Arc<nexus_web::ViewerBuild>>,
    live: crate::nexus::live::LiveRoutes,
}
pub(crate) fn viewer_build() -> Result<Option<Arc<ViewerBuild>>> {
    std::env::var_os("VEOVEO_SIM_REPLAY_DIRECTORY")
        .map(|path| nexus_web::ViewerBuild::read(std::path::Path::new(&path)).map(Arc::new))
        .transpose()
}

pub(crate) fn kernel_digest(build: &ViewerBuild) -> crate::api::Digest {
    build.kernel_digest()
}

pub(crate) fn routes(
    hub: url::Url,
    http: reqwest::Client,
    replay: Option<Arc<ViewerBuild>>,
    live: crate::nexus::live::LiveRoutes,
) -> Router {
    Router::new()
        .route("/review/{report}", get(review))
        .route("/review/{report}/video", get(video))
        .route("/review/{report}/assets", get(selected_assets))
        .merge(nexus_web::routes())
        .with_state(Service {
            hub,
            http,
            replay,
            live,
        })
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    view: Option<ReviewLayout>,
    point: Option<String>,
    trial: Option<String>,
    compare: Option<String>,
    #[serde(rename = "comparePoint")]
    compare_point: Option<String>,
    #[serde(rename = "compareTrial")]
    compare_trial: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReviewLayout {
    Trials,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct MediaSelection {
    trial: Option<String>,
}
fn refused() -> Response {
    (
        StatusCode::FORBIDDEN,
        [(header::CACHE_CONTROL, "private, no-store")],
        "This run or its recording is unavailable or not readable by the current caller.",
    )
        .into_response()
}
fn client(
    calls: &ServerCalls,
    identity: &HubInternalIdentity,
    bearer: &ForwardedBearer,
    http: &reqwest::Client,
) -> Result<ArtifactClient> {
    Ok(ArtifactClient::new(
        calls.for_request(identity, bearer)?,
        http.clone(),
    ))
}
/// Installed origin only; no source/project URL chooses the review destination.
pub(crate) fn canonical_uri(origin: Option<&str>, report: ArtifactId) -> Option<String> {
    let mut url = url::Url::parse(origin?).ok()?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    url.set_path(&format!("/review/{report}"));
    Some(url.into())
}

async fn selected_assets(
    State(service): State<Service>,
    Path(id): Path<String>,
    Query(selection): Query<MediaSelection>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let result = tokio::time::timeout(std::time::Duration::from_secs(40), async {
        let artifacts = client(&calls, &identity, &bearer, &service.http)?;
        let report = crate::runs::inspect_report(ArtifactId::parse(id)?, &artifacts)
            .await
            .map_err(|_| anyhow::anyhow!("report refused"))?;
        let reader = Reader::new(
            service.hub,
            service.http,
            calls.for_request(&identity, &bearer)?,
        );
        let assets = crate::assets::inspect_report_trial(
            report,
            reader,
            &artifacts,
            selection.trial.as_deref(),
        )
        .await
        .map_err(|_| anyhow::anyhow!("selected assets refused"))?;
        let body = serde_json::to_vec(&assets)?;
        ensure!(
            body.len() <= 16 * 1024 * 1024,
            "assets exceed bounded projection"
        );
        Ok::<_, anyhow::Error>(
            (
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CACHE_CONTROL, "private, no-store"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                body,
            )
                .into_response(),
        )
    })
    .await;
    match result {
        Ok(Ok(response)) => response,
        _ => refused(),
    }
}

async fn review(
    State(service): State<Service>,
    Path(id): Path<String>,
    Query(selection): Query<Selection>,
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let result = async {
        let id = ArtifactId::parse(id)?;
        let artifacts = client(&calls, &identity, &bearer, &service.http)?;
        let reader=Reader::new(service.hub.clone(),service.http.clone(),
            calls.for_request(&identity,&bearer)?);
        let other=selection.compare.map(ArtifactId::parse).transpose()?;

        let mut bootstrap = if matches!(selection.view, Some(ReviewLayout::Trials)) {
            ensure!(other.is_none(), "batch grid cannot also select a second report");
            grid_projection(id, selection.point.as_deref(), selection.trial.as_deref(), reader, &artifacts).await?
        } else {
        let (left,right)=tokio::join!(
            review_projection(id,selection.point.as_deref(),selection.trial.as_deref(),reader.clone(),&artifacts,other.is_none()),
            async {
                match other {
                    Some(id)=>Some(review_projection(id,selection.compare_point.as_deref(),selection.compare_trial.as_deref(),reader,&artifacts,false).await),
                    None=>None,
                }
            }
        );
        let mut bootstrap=left?;

        if let Some(right)=right {
            let right = comparison_projection(right);
            distinct_comparison_subjects(&bootstrap, &right)?;
            bootstrap["comparison"] = right;
        }
            bootstrap
        };
        bootstrap["hubOrigin"]=json!(service.hub.origin().ascii_serialization());
        let payload = serde_json::to_string(&bootstrap)?.replace('<', "\\u003c");
        ensure!(payload.len() <= 16 * 1024 * 1024, "review exceeds bounded projection");
        let html = crate::mcp::app::source_document()
            .replace("img-src data:", "img-src data:; media-src 'self'; connect-src 'self'")
            .replacen("<head>", &format!("<head><script id=\"sim-review-data\" type=\"application/json\">{payload}</script>"), 1);
        Ok::<_, anyhow::Error>(([
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "private, no-store"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; media-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'"),
            (header::REFERRER_POLICY, "no-referrer"),
        ], html).into_response())
    }.await;
    result.unwrap_or_else(|_| {
        tracing::warn!(phase = "recording-review", "recording review refused");
        refused()
    })
}

async fn grid_projection(
    id: ArtifactId,
    point: Option<&str>,
    trial: Option<&str>,
    reader: Reader,
    artifacts: &ArtifactClient,
) -> Result<Value> {
    ensure!(
        point.is_none_or(|point| point.len() <= 160),
        "native point exceeds bound"
    );
    let report = crate::runs::inspect_report(id, artifacts)
        .await
        .map_err(|_| anyhow::anyhow!("report refused"))?;
    let mut active = crate::history::trial_index(&report.document, trial)
        .map_err(|_| anyhow::anyhow!("trial refused"))?
        .context("grid requires a paired batch")?;
    let active_trial = format!("trial-{active:04}");
    let (assets, histories, media) = tokio::join!(
        crate::assets::inspect_report_trial(report.clone(), reader, artifacts, Some(&active_trial)),
        crate::history::inspect_batch(report.clone(), artifacts),
        async {
            let (a, b, c, d) = tokio::join!(
                recording(&report, artifacts, Some("trial-0000")),
                recording(&report, artifacts, Some("trial-0001")),
                recording(&report, artifacts, Some("trial-0002")),
                recording(&report, artifacts, Some("trial-0003"))
            );
            [a.ok(), b.ok(), c.ok(), d.ok()]
        }
    );
    let assets = assets.ok();
    let mut histories = histories.unwrap_or_else(|_| vec![None; 4]);
    let mut semantic_only = false;
    let mut point_unavailable = false;
    if let Some(point) = point {
        let contains = |index: usize| {
            histories
                .get(index)
                .and_then(Option::as_ref)
                .is_some_and(|history| history.ancestors.iter().any(|ancestor| ancestor == point))
        };
        if !contains(active) {
            if let Some(sibling) = (0..4).find(|index| contains(*index)) {
                active = sibling;
            } else {
                match crate::history::inspect_review(
                    report.clone(),
                    Some(point.to_owned()),
                    Some(&active_trial),
                    artifacts,
                )
                .await
                {
                    Ok(resolved) => {
                        semantic_only = !resolved.recorded_trajectory;
                        histories[active] = Some(resolved.history);
                    }
                    Err(_) => {
                        tracing::warn!(
                            phase = "native-history",
                            "requested grid point did not open"
                        );
                        point_unavailable = true;
                        histories[active] = None;
                    }
                }
            }
        }
    }
    let mut panels = Vec::new();
    for (index, media) in media.into_iter().enumerate() {
        let media = if index == active && (semantic_only || point_unavailable) {
            None
        } else {
            media
        };
        let trial = format!("trial-{index:04}");
        let history = histories.get(index).cloned().flatten();
        let focus = if index == active {
            point.and_then(|point| {
                history
                    .as_ref()?
                    .ancestors
                    .iter()
                    .position(|ancestor| ancestor == point)
            })
        } else {
            None
        };
        ensure!(
            index != active || point.is_none() || history.is_none() || focus.is_some(),
            "selected point not on recorded trajectory"
        );
        let mut projected_assets = assets.clone();
        if let Some(assets) = projected_assets.as_mut() {
            assets.trial = Some(trial.clone());
            assets.video = media.as_ref().and_then(|media| {
                let artifact: ArtifactId =
                    serde_json::from_value(media["videoArtifact"].clone()).ok()?;
                let name = media["videoName"].as_str()?.to_owned();
                let view_uri =
                    crate::assets::view_uri("artifact", &artifact.to_string(), None, &name).ok()?;
                Some(crate::api::AssetViewLink {
                    artifact,
                    name,
                    view_uri,
                })
            });
        }
        panels.push(json!({"report":report,"trial":trial,"assets":projected_assets,"history":history,"media":media,"focusNativeStep":focus,"semanticOnly":index == active && semantic_only,"pointUnavailable":index == active && point_unavailable}));
    }
    let mut bootstrap = panels[active].clone();
    bootstrap["trialsGrid"] = json!(panels);
    Ok(bootstrap)
}

async fn review_projection(
    id: ArtifactId,
    point: Option<&str>,
    trial: Option<&str>,
    reader: Reader,
    artifacts: &ArtifactClient,
    defer_assets: bool,
) -> Result<Value> {
    ensure!(
        point.is_none_or(|point| point.len() <= 160),
        "native point exceeds bound"
    );
    let report = crate::runs::inspect_report(id, artifacts)
        .await
        .map_err(|_| anyhow::anyhow!("report refused"))?;
    let requested_trial =
        crate::runs::current_review_trial(&report.document, trial, point, artifacts)
            .await
            .map_err(|_| anyhow::anyhow!("trial refused"))?;
    // Native ancestry resolves the point before choosing independently authorized
    // media. A sibling never borrows the previous trial's movie or frame map.
    let (resolved, initial) = tokio::join!(
        crate::history::inspect_review(
            report.clone(),
            point.map(str::to_owned),
            requested_trial.as_deref(),
            artifacts
        ),
        async {
            if point.is_none() {
                Some(tokio::join!(
                    async {
                        if defer_assets {
                            None
                        } else {
                            crate::assets::inspect_report_trial(
                                report.clone(),
                                reader.clone(),
                                artifacts,
                                requested_trial.as_deref(),
                            )
                            .await
                            .ok()
                        }
                    },
                    async {
                        recording(&report, artifacts, requested_trial.as_deref())
                            .await
                            .ok()
                    }
                ))
            } else {
                None
            }
        }
    );
    let (history, trial, recorded_trajectory) = match resolved {
        Ok(resolved) => (
            Some(resolved.history),
            resolved.trial,
            resolved.recorded_trajectory,
        ),
        Err(_) => {
            tracing::warn!(
                phase = "native-history",
                "native history did not load for this request"
            );
            (None, requested_trial, point.is_none())
        }
    };
    let (assets, media) = if let Some(initial) = initial {
        initial
    } else {
        tokio::join!(
            async {
                if defer_assets {
                    None
                } else {
                    crate::assets::inspect_report_trial(
                        report.clone(),
                        reader,
                        artifacts,
                        trial.as_deref(),
                    )
                    .await
                    .ok()
                }
            },
            async {
                if recorded_trajectory {
                    recording(&report, artifacts, trial.as_deref()).await.ok()
                } else {
                    None
                }
            }
        )
    };
    let mut assets = assets;
    if !recorded_trajectory && let Some(assets) = assets.as_mut() {
        assets.video = None;
        assets.review_uri = None;
    }
    let focus_step = point.and_then(|point| {
        history
            .as_ref()?
            .ancestors
            .iter()
            .position(|at| at == point)
    });
    Ok(
        json!({"report":report,"trial":trial,"assets":assets,"assetsDeferred":defer_assets,"history":history,"media":media,"focusNativeStep":focus_step,
        "semanticOnly":point.is_some() && history.is_some() && !recorded_trajectory,"pointUnavailable":point.is_some() && history.is_none()}),
    )
}
fn distinct_comparison_subjects(left: &Value, right: &Value) -> Result<()> {
    if right["unavailable"] == true {
        return Ok(());
    }
    if left["report"]["report"] != right["report"]["report"] {
        return Ok(());
    }
    let (Some(left), Some(right)) = (left["trial"].as_str(), right["trial"].as_str()) else {
        anyhow::bail!("comparison requires distinct recorded runs or trials");
    };
    ensure!(
        left != right
            && [left, right].iter().all(|trial| matches!(
                *trial,
                "trial-0000" | "trial-0001" | "trial-0002" | "trial-0003"
            )),
        "comparison requires distinct recorded trials"
    );
    Ok(())
}

fn comparison_projection(result: Result<Value>) -> Value {
    result.unwrap_or_else(|_| json!({"unavailable":true}))
}

pub(crate) fn media_outputs<'a>(document: &'a Value, trial: Option<&str>) -> Result<&'a Value> {
    let index = crate::history::trial_index(document, trial)
        .map_err(|_| anyhow::anyhow!("trial refused"))?;
    match index {
        Some(index) => {
            let rows = document["outputs"]["trials"]
                .as_array()
                .context("trial recording unavailable")?;
            let mut matches = rows
                .iter()
                .filter(|row| row["trialId"] == format!("trial-{index:04}"));
            let selected = matches.next().context("trial recording unavailable")?;
            ensure!(
                matches.next().is_none(),
                "trial recording identity is ambiguous"
            );
            Ok(selected)
        }
        None => Ok(&document["outputs"]),
    }
}
fn members(report: &RunInspection, trial: Option<&str>) -> Result<(ArtifactId, ArtifactId)> {
    let outputs = media_outputs(&report.document, trial)?;
    Ok((
        serde_json::from_value(outputs["video"]["artifact"].clone())?,
        serde_json::from_value(outputs["frameTimeMap"]["artifact"].clone())?,
    ))
}
async fn member(artifacts: &ArtifactClient, id: ArtifactId, limit: u64) -> Result<ArtifactRecord> {
    let entry = artifacts
        .calls()
        .read(ReadArtifact { artifact: id })
        .await?;
    ensure!(
        entry.artifact.state == ArtifactState::Available
            && entry
                .artifact
                .size
                .as_ref()
                .is_some_and(|size| size.bytes() > 0 && size.bytes() <= limit),
        "recording member unavailable"
    );
    Ok(entry.artifact)
}
async fn recording(
    report: &RunInspection,
    artifacts: &ArtifactClient,
    trial: Option<&str>,
) -> Result<Value> {
    let mut operation = MediaOperation::MemberBinding;
    let result = async {
        let (video, map) = members(report, trial)?;
        operation = MediaOperation::VideoMetadata;
        let video_record = member(artifacts, video, VIDEO_LIMIT).await?;
        operation = MediaOperation::MapMetadata;
        member(artifacts, map, MAP_LIMIT).await?;
        operation = MediaOperation::Download;
        let downloaded = artifacts.download(map).await?;
        ensure!(
            downloaded.length.is_none_or(|size| size <= MAP_LIMIT),
            "frame map exceeds bound"
        );
        let mut bytes = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(MAP_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await?;
        operation = MediaOperation::MediaValidation;
        ensure!(
            bytes.len() as u64 <= MAP_LIMIT
                && media_outputs(&report.document, trial)?["frameTimeMap"]["sha256"]
                    == serde_json::to_value(digest(&bytes))?,
            "frame map binding differs"
        );
        let frames = frame_times(&bytes)?;
        let index = crate::history::trial_index(&report.document, trial)
            .map_err(|_| anyhow::anyhow!("trial refused"))?;
        let mission = index
            .map(|index| &report.document["physical"]["mission"]["trials"][index])
            .unwrap_or(&report.document["physical"]["mission"]);
        let observations = mission
            .get("observations")
            .and_then(Value::as_array)
            .context("physical observations missing")?;
        let dt = report
            .document
            .pointer("/physical/mission/physicsDtNs")
            .and_then(Value::as_u64)
            .context("physics clock missing")?;
        let mut step = 0_u64;
        let mut cues = Vec::new();
        for observation in observations {
            let start = if index.is_some() {
                observation["physical"]["startPhysicsStep"]
                    .as_u64()
                    .context("paired interval start missing")?
            } else {
                step
            };
            step = if index.is_some() {
                observation["physical"]["endPhysicsStep"]
                    .as_u64()
                    .context("paired observation clock missing")?
            } else {
                step.checked_add(
                    observation["completedPhysicsSteps"]
                        .as_u64()
                        .context("observation steps missing")?,
                )
                .context("clock overflow")?
            };
            let frame = frames.iter().find(|frame| frame.0 >= step);
            let observed = if index.is_some() {
                &observation["physical"]
            } else {
                observation
            };
            cues.push(json!({"sequence":observed["sequence"],"round":observed["round"],"waypoint":observed["waypoint"],"outcome":observed["outcome"],
                "observedPhysicsStep":step,"observedTimeSeconds":step as f64*dt as f64/1e9,
                "capturedPhysicsStep":frame.map(|frame|frame.0),"videoTimeSeconds":frame.map(|frame|frame.1),
                "capturedTimeSeconds":frame.map(|frame|frame.0 as f64*dt as f64/1e9),
                "startFrame": clock_frame(start, &frames, dt)}));
    }
    let query = trial.map_or_else(String::new, |trial| format!("?trial={trial}"));
    Ok(
        json!({"video":format!("/review/{}/video{query}",report.report),
        "videoArtifact":video,"videoName":video_record.name.as_str(),"frameTimeMapArtifact":map,"videoBytes":video_record.size.map(|size|size.bytes()),
        "frames":frames,"framePeriodSeconds":frames.windows(2).map(|pair|pair[1].1-pair[0].1).reduce(f64::min),
        "initialFrame":frames.first().filter(|frame|frame.0==0).map(|frame|json!({"observedPhysicsStep":0,"observedTimeSeconds":0.,
            "capturedPhysicsStep":frame.0,"videoTimeSeconds":frame.1,"capturedTimeSeconds":frame.0 as f64*dt as f64/1e9})),
        "cues":cues}),
    )
    }
    .await;
    if let Err(error) = &result {
        let failure = media_failure(error);
        tracing::warn!(
            phase = "recording_projection",
            operation = operation.as_str(),
            failure_class = failure.class,
            http_status = failure.http_status,
            rpc_code = failure.rpc_code,
            "native recording projection unavailable"
        );
    }
    result
}

fn clock_frame(step: u64, frames: &[(u64, f64)], dt: u64) -> Value {
    let frame = frames.iter().find(|frame| frame.0 >= step);
    json!({"observedPhysicsStep":step,"observedTimeSeconds":step as f64*dt as f64/1e9,
        "capturedPhysicsStep":frame.map(|frame| frame.0),"videoTimeSeconds":frame.map(|frame| frame.1),
        "capturedTimeSeconds":frame.map(|frame| frame.0 as f64*dt as f64/1e9)})
}

fn frame_times(bytes: &[u8]) -> Result<Vec<(u64, f64)>> {
    let mut result = Vec::new();
    for (index, line) in std::str::from_utf8(bytes)?.lines().enumerate() {
        ensure!(
            index < 24_001 && line.len() <= 16 * 1024,
            "frame map exceeds bounds"
        );
        let value: Value = serde_json::from_str(line)?;
        let step = value["physicsStep"]
            .as_u64()
            .context("frame step missing")?;
        ensure!(step <= 240_000, "frame step exceeds recording bound");
        let time = value["videoTimeSeconds"]
            .as_f64()
            .filter(|time| time.is_finite() && *time >= 0.)
            .context("frame media time missing")?;
        ensure!(
            value["frame"].as_u64() == Some(index as u64)
                && result
                    .last()
                    .is_none_or(|(previous, prior)| step > *previous && time > *prior),
            "frame map is not monotonic"
        );
        result.push((step, time));
    }
    ensure!(!result.is_empty(), "frame map is empty");
    Ok(result)
}

#[derive(Clone, Copy)]
enum MediaOperation {
    CallerBinding,
    ReportIdentity,
    ReportRead,
    MemberBinding,
    MapMetadata,
    VideoMetadata,
    MediaValidation,
    Download,
    RangeValidation,
    ResponseHeaders,
}
impl MediaOperation {
    fn as_str(self) -> &'static str {
        match self {
            Self::CallerBinding => "caller_binding",
            Self::ReportIdentity => "report_identity",
            Self::ReportRead => "report_read",
            Self::MemberBinding => "member_binding",
            Self::MapMetadata => "frame_map_metadata",
            Self::VideoMetadata => "video_metadata",
            Self::MediaValidation => "media_validation",
            Self::Download => "compressed_download",
            Self::RangeValidation => "download_range_validation",
            Self::ResponseHeaders => "response_headers",
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("report unavailable")]
struct ReportUnavailable;

#[derive(Debug, PartialEq, Eq)]
struct MediaFailure {
    class: &'static str,
    http_status: Option<u16>,
    rpc_code: Option<i32>,
}
impl MediaFailure {
    fn class(class: &'static str) -> Self {
        Self {
            class,
            http_status: None,
            rpc_code: None,
        }
    }
}
fn call_failure(error: &veoveo_hub_sdk::client::CallError) -> MediaFailure {
    use veoveo_hub_sdk::client::CallError;
    match error {
        CallError::Rejected { code, .. } => MediaFailure {
            class: "rpc_rejection",
            http_status: None,
            rpc_code: Some(*code),
        },
        CallError::Refused { .. } | CallError::NoCallerBearer => {
            MediaFailure::class("credential_acquisition")
        }
        CallError::Timeout(_) => MediaFailure::class("request_timeout"),
        CallError::Transport(_) => MediaFailure::class("rpc_transport"),
        CallError::Decode(_) | CallError::Content { .. } => {
            MediaFailure::class("response_validation")
        }
        CallError::Tool { .. } => MediaFailure::class("provider_result"),
        CallError::DeploymentMismatch => MediaFailure::class("deployment_mismatch"),
        _ => MediaFailure::class("provider_contract"),
    }
}
fn media_failure(error: &anyhow::Error) -> MediaFailure {
    if let Some(error) = error.downcast_ref::<ArtifactClientError>() {
        return match error {
            ArtifactClientError::Call(error) => call_failure(error),
            ArtifactClientError::Storage { status, .. } => MediaFailure {
                class: "object_storage",
                http_status: *status,
                rpc_code: None,
            },
            ArtifactClientError::Protocol(_) => MediaFailure::class("artifact_protocol"),
            ArtifactClientError::Body(_) => MediaFailure::class("body_io"),
            ArtifactClientError::SizeMismatch { .. } | ArtifactClientError::TooLarge { .. } => {
                MediaFailure::class("artifact_size")
            }
            ArtifactClientError::UploadFailed { .. } => MediaFailure::class("artifact_state"),
        };
    }
    if let Some(error) = error.downcast_ref::<veoveo_hub_sdk::client::CallError>() {
        return call_failure(error);
    }
    if error.is::<ReportUnavailable>() {
        return MediaFailure::class("report_unavailable");
    }
    if error.is::<serde_json::Error>() {
        return MediaFailure::class("response_validation");
    }
    MediaFailure::class("unclassified")
}

async fn video(
    State(service): State<Service>,
    Path(id): Path<String>,
    Query(selection): Query<MediaSelection>,
    (method, headers): (Method, HeaderMap),
    Extension(identity): Extension<HubInternalIdentity>,
    Extension(bearer): Extension<ForwardedBearer>,
    Extension(calls): Extension<ServerCalls>,
) -> Response {
    let mut operation = MediaOperation::CallerBinding;
    let result = async {
        let artifacts = client(&calls, &identity, &bearer, &service.http)?;
        operation = MediaOperation::ReportIdentity;
        let report_id = ArtifactId::parse(id)?;
        operation = MediaOperation::ReportRead;
        let report = crate::runs::inspect_report(report_id, &artifacts)
            .await
            .map_err(|_| ReportUnavailable)?;
        operation = MediaOperation::MemberBinding;
        let (video, map) = members(&report, selection.trial.as_deref())?;
        // Both linked products require current grants on every media request,
        // including HEAD/ranges after the original review page was rendered.
        operation = MediaOperation::MapMetadata;
        member(&artifacts, map, MAP_LIMIT).await?;
        operation = MediaOperation::VideoMetadata;
        let record = member(&artifacts, video, VIDEO_LIMIT).await?;
        operation = MediaOperation::MediaValidation;
        ensure!(
            record.media_type.as_str() == "video/mp4",
            "recording is not MP4"
        );
        let size = record.size.context("video size missing")?.bytes();
        let range = match byte_range(&headers, size) {
            Ok(range) => range,
            Err(_) => {
                return Ok((
                    StatusCode::RANGE_NOT_SATISFIABLE,
                    [
                        (header::CONTENT_RANGE, format!("bytes */{size}")),
                        (header::CACHE_CONTROL, "private, no-store".into()),
                    ],
                )
                    .into_response());
            }
        };
        let (first, last) = range.unwrap_or((0, size - 1));
        let body = if method == Method::HEAD {
            Body::empty()
        } else {
            let download = artifacts.download(video);
            let download = if range.is_some() {
                download.range(first..=last)
            } else {
                download
            };
            operation = MediaOperation::Download;
            let downloaded = download.await?;
            operation = MediaOperation::RangeValidation;
            ensure!(
                downloaded
                    .length
                    .is_none_or(|length| length == last - first + 1),
                "video range length differs"
            );
            Body::from_stream(downloaded.body)
        };
        let mut response = Response::new(body);
        *response.status_mut() = if range.is_some() {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        };
        operation = MediaOperation::ResponseHeaders;
        let output = response.headers_mut();
        output.insert(header::CONTENT_TYPE, "video/mp4".parse()?);
        output.insert(
            header::CONTENT_LENGTH,
            (last - first + 1).to_string().parse()?,
        );
        output.insert(header::ACCEPT_RANGES, "bytes".parse()?);
        output.insert(header::CACHE_CONTROL, "private, no-store".parse()?);
        output.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse()?);
        if range.is_some() {
            output.insert(
                header::CONTENT_RANGE,
                format!("bytes {first}-{last}/{size}").parse()?,
            );
        }
        Ok::<_, anyhow::Error>(response)
    }
    .await;
    result.unwrap_or_else(|error| {
        let failure = media_failure(&error);
        tracing::warn!(
            phase = "recording-range",
            operation = operation.as_str(),
            failure_class = failure.class,
            http_status = failure.http_status,
            rpc_code = failure.rpc_code,
            "recording range refused"
        );
        refused()
    })
}
fn byte_range(headers: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>> {
    ensure!(size > 0, "empty video");
    let values = headers.get_all(header::RANGE).iter().collect::<Vec<_>>();
    if values.is_empty() {
        return Ok(None);
    }
    ensure!(values.len() == 1, "multiple ranges");
    let range = values[0]
        .to_str()?
        .strip_prefix("bytes=")
        .context("range unit unsupported")?;
    let (first, last) = range.split_once('-').context("range malformed")?;
    ensure!(!range.contains(','), "multiple ranges");
    let result = if first.is_empty() {
        let count = last.parse::<u64>()?;
        ensure!(count > 0, "empty suffix");
        (size.saturating_sub(count), size - 1)
    } else {
        let first = first.parse::<u64>()?;
        let last = if last.is_empty() {
            size - 1
        } else {
            last.parse::<u64>()?.min(size - 1)
        };
        (first, last)
    };
    ensure!(
        result.0 <= result.1 && result.0 < size,
        "unsatisfiable range"
    );
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    #[test]
    fn canonical_review_is_bound_to_installed_https_origin_and_exact_report() {
        let id = ArtifactId::new();
        assert_eq!(
            canonical_uri(Some("https://review.example"), id),
            Some(format!("https://review.example/review/{id}"))
        );
        for origin in [
            None,
            Some("http://review.example"),
            Some("https://user@review.example"),
            Some("https://review.example/path"),
            Some("https://review.example?token=unused"),
            Some("https://review.example/#fragment"),
        ] {
            assert!(canonical_uri(origin, id).is_none());
        }
    }

    #[test]
    fn same_batch_comparison_requires_two_distinct_canonical_recorded_trials() {
        let subject =
            |report: &str, trial: Option<&str>| json!({"report":{"report":report},"trial":trial});
        let left = subject("same", Some("trial-0001"));
        assert!(distinct_comparison_subjects(&left, &subject("same", Some("trial-0003"))).is_ok());
        assert!(distinct_comparison_subjects(&left, &left).is_err());
        assert!(
            distinct_comparison_subjects(&subject("same", None), &subject("same", None)).is_err()
        );
        assert!(distinct_comparison_subjects(&left, &subject("same", Some("trial-0004"))).is_err());
        assert!(distinct_comparison_subjects(&left, &subject("other", None)).is_ok());
        assert!(distinct_comparison_subjects(&left, &json!({"unavailable":true})).is_ok());
    }

    #[test]
    fn paired_interval_start_maps_to_an_actual_next_frame_or_remains_unrecorded() {
        let frames = vec![(0, 0.), (10, 0.05), (20, 0.1)];
        let cue = clock_frame(7, &frames, 5_000_000);
        assert_eq!(cue["observedPhysicsStep"], 7);
        assert_eq!(cue["capturedPhysicsStep"], 10);
        assert_eq!(cue["videoTimeSeconds"], 0.05);
        assert!(clock_frame(21, &frames, 5_000_000)["videoTimeSeconds"].is_null());
    }

    #[test]
    fn trial_media_uses_only_its_recorded_member_and_never_a_parent_or_sibling_fallback() {
        let mut document = serde_json::json!({"physical":{"mission":{"semanticSnapshotVisibility":"caller_owned_batch_all_four_live_refs",
            "trials":(0..4).map(|index|serde_json::json!({"trialId":format!("trial-{index:04}")})).collect::<Vec<_>>() }},
            "outputs":{"video":{"artifact":"unrelated-parent-movie"},"trials":[
                {"trialId":"trial-0000","video":{"artifact":"first-trial-movie"}},
                {"trialId":"trial-0003","video":{"artifact":"selected-trial-movie"}}]}});
        assert_eq!(
            super::media_outputs(&document, Some("trial-0003")).unwrap()["video"]["artifact"],
            "selected-trial-movie"
        );
        assert!(super::media_outputs(&document, Some("trial-0001")).is_err());
        assert!(super::media_outputs(&document, Some("trial-0004")).is_err());
        let duplicate = document["outputs"]["trials"][1].clone();
        document["outputs"]["trials"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(super::media_outputs(&document, Some("trial-0003")).is_err());
    }

    #[test]
    fn refused_comparison_discards_foreign_identifiers_and_provider_errors() {
        let value = super::comparison_projection(Err(anyhow::anyhow!(
            "private report title, foreign-id and provider URL"
        )));
        assert_eq!(value, serde_json::json!({"unavailable":true}));
        assert!(!value.to_string().contains("foreign-id"));
    }

    use super::*;
    #[test]
    fn sampled_clock_uses_first_available_frame_without_interpolation() {
        // Synthetic frame telemetry only, not a rendered video fixture.
        let bytes=b"{\"frame\":0,\"physicsStep\":1290,\"videoTimeSeconds\":6.45}\n{\"frame\":1,\"physicsStep\":1300,\"videoTimeSeconds\":6.5}";
        let frames = frame_times(bytes).unwrap();
        assert_eq!(
            frames.iter().find(|frame| frame.0 >= 1296),
            Some(&(1300, 6.5))
        );
        assert!(frames.iter().find(|frame| frame.0 >= 1301).is_none());
    }
    #[test]
    fn media_diagnostics_keep_native_storage_status_without_error_text() {
        for status in [Some(403), Some(503), None] {
            let error = anyhow::Error::new(ArtifactClientError::Storage {
                status,
                message: "private signed URL, grant and identity".into(),
            })
            .context("private report identity");
            let failure = media_failure(&error);
            assert_eq!(
                failure,
                MediaFailure {
                    class: "object_storage",
                    http_status: status,
                    rpc_code: None
                }
            );
            let rendered = format!("{failure:?}");
            assert!(!rendered.contains("private"));
            assert!(!rendered.contains("grant"));
            assert!(!rendered.contains("URL"));
        }
        let error = anyhow::Error::new(ArtifactClientError::Protocol("private range response"));
        assert_eq!(
            media_failure(&error),
            MediaFailure::class("artifact_protocol")
        );
    }

    #[test]
    fn media_diagnostics_distinguish_rpc_codes_from_http_and_never_parse_messages() {
        use veoveo_hub_sdk::client::CallError;
        let rejected = anyhow::Error::new(ArtifactClientError::Call(CallError::Rejected {
            code: -32603,
            message: "HTTP 403 private provider response".into(),
        }))
        .context("private caller identity");
        assert_eq!(
            media_failure(&rejected),
            MediaFailure {
                class: "rpc_rejection",
                http_status: None,
                rpc_code: Some(-32603)
            }
        );
        let transport =
            anyhow::Error::new(CallError::Transport("HTTP 503 signed URL and token".into()));
        assert_eq!(
            media_failure(&transport),
            MediaFailure::class("rpc_transport")
        );
        assert_eq!(
            media_failure(&anyhow::Error::new(CallError::Timeout(
                std::time::Duration::from_secs(1)
            ))),
            MediaFailure::class("request_timeout")
        );
        assert_eq!(
            media_failure(&anyhow::Error::new(CallError::NoCallerBearer)),
            MediaFailure::class("credential_acquisition")
        );
        assert_eq!(
            media_failure(&anyhow::Error::new(ReportUnavailable)),
            MediaFailure::class("report_unavailable")
        );
        assert_eq!(
            media_failure(&anyhow::anyhow!("arbitrary HTTP 403 token grant identity")),
            MediaFailure::class("unclassified")
        );
    }

    #[tokio::test]
    async fn media_diagnostics_preserve_the_same_private_caller_refusal() {
        let response = refused();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(
            &body[..],
            b"This run or its recording is unavailable or not readable by the current caller."
        );
    }

    #[test]
    fn native_media_ranges_are_bounded_and_single() {
        for (text, expected) in [
            ("bytes=2-4", Some((2, 4))),
            ("bytes=7-", Some((7, 9))),
            ("bytes=-3", Some((7, 9))),
            ("bytes=2-99", Some((2, 9))),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::RANGE, text.parse().unwrap());
            assert_eq!(byte_range(&headers, 10).unwrap(), expected);
        }
        for text in [
            "bytes=10-",
            "bytes=4-2",
            "bytes=-0",
            "bytes=0-1,3-4",
            "items=0-2",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::RANGE, text.parse().unwrap());
            assert!(byte_range(&headers, 10).is_err());
        }
    }
}
