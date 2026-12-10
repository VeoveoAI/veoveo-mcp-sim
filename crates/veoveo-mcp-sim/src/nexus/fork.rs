//! Revalidate a retained native point and its physical prefix as the caller.
use super::{InputDigests, economy::AppliedMove, ledger::Delivery, physics::AuthoredReroute};
use crate::{
    admission::digest,
    api::{
        Digest, RunInspection,
        replay::{MAX_RECORDING_BYTES, MAX_ROUTE_ANCESTORS, Replay, route_run},
    },
    history::{nexus::project_nexus, producer_revision, snapshot_bytes, snapshot_member},
};
use anyhow::{Context, Result, ensure};
use axionomy_store::Point;
use axionomy_studio_api::PointId;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, time::Duration};
use tokio::io::AsyncReadExt as _;
use veoveo_mcp_artifact::client::ArtifactClient;
use veoveo_types::TaskId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Binding {
    pub parent_task: TaskId,
    pub point: String,
    pub tick: u32,
}

pub(super) struct Evidence {
    pub binding: Binding,
    pub point: Point,
    pub continuation_id: Digest,
    pub recording: Replay,
    pub authored: Vec<AuthoredReroute>,
    pub deliveries: Vec<Delivery>,
    pub moves: Vec<AppliedMove>,
    pub snapshot: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordingFacts {
    input_digests: InputDigests,
    continuation_id: Digest,
    #[serde(default)]
    authored_reroutes: Vec<AuthoredReroute>,
    deliveries: Vec<Delivery>,
    #[serde(default)]
    native_moves: Vec<AppliedMove>,
}

pub(super) async fn read(
    report: &RunInspection,
    parent_task: TaskId,
    selected: &str,
    artifacts: &ArtifactClient,
) -> Result<Evidence> {
    let point: PointId = selected
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid native fork point"))?;
    ensure!(
        point.to_string() == selected && selected.len() <= 42,
        "invalid native fork point"
    );
    let continuation_id: Digest =
        serde_json::from_value(report.document["executables"]["nexusContinuation"].clone())
            .map_err(|_| {
                anyhow::anyhow!(
                    "the retained run has no compatible physical continuation provenance"
                )
            })?;
    let (snapshot_id, hash) = snapshot_member(&report.document)
        .map_err(|_| anyhow::anyhow!("the parent snapshot binding is unavailable"))?;
    let producer = producer_revision(&report.document)
        .map_err(|_| anyhow::anyhow!("the parent snapshot producer is unavailable"))?;
    let id = report
        .pose_recording
        .context("the parent recording is unavailable")?;
    let (snapshot, bytes) = tokio::try_join!(
        async {
            snapshot_bytes(snapshot_id, &hash, artifacts)
                .await
                .map_err(|_| anyhow::anyhow!("the retained parent snapshot is unavailable"))
        },
        read_recording(report, id, artifacts),
    )?;
    let report = report.clone();
    tokio::task::spawn_blocking(move || -> Result<_> {
        let recording = Replay::read(&bytes)?;
        let facts: RecordingFacts = serde_json::from_slice(&bytes)?;
        ensure!(
            facts.input_digests
                == serde_json::from_value::<InputDigests>(report.document["inputDigests"].clone())?
                && facts.continuation_id == continuation_id
                && recording.invocation == parent_task
                && report.document["taskId"] == parent_task.to_string()
                && report.document["physical"]["mission"]["lastTick"] == recording.last_tick(),
            "the retained parent inputs or physical clock disagree"
        );
        let deliveries: Vec<Delivery> =
            serde_json::from_value(report.document["physical"]["mission"]["deliveries"].clone())?;
        ensure!(
            serde_json::to_vec(&deliveries)? == serde_json::to_vec(&facts.deliveries)?,
            "the retained parent delivery facts disagree"
        );
        let moves: Vec<AppliedMove> = report.document["physical"]["mission"]
            .get("nativeMoves")
            .map_or(Ok(Vec::new()), |value| {
                serde_json::from_value(value.clone())
            })?;
        ensure!(
            serde_json::to_vec(&moves)? == serde_json::to_vec(&facts.native_moves)?,
            "the retained parent native moves disagree"
        );
        let mut commands = BTreeSet::new();
        ensure!(
            moves
                .windows(2)
                .all(|pair| pair[0].effective_tick < pair[1].effective_tick)
                && moves.iter().all(|event| {
                    let tick = event.effective_tick;
                    let run = route_run(&recording.route_ancestors, recording.invocation, tick);
                    let command = event.request.command_id;
                    commands.insert(command)
                        && event.request.run == run
                        && event.reroute.as_ref()
                            == recording
                                .reroutes
                                .iter()
                                .find(|route| route.command_id == command)
                        && event
                            .reroute
                            .as_ref()
                            .is_none_or(|route| route.effective_tick == tick)
                }),
            "a native move disagrees with its acknowledged physical route"
        );
        let projected = project_nexus(
            report.report,
            snapshot_id,
            hash,
            producer,
            &report.document,
            Some(point.point()),
            &snapshot,
        )?;
        let tick = boundary_tick(&projected, &recording)?;
        ensure!(
            recording
                .route_ancestors
                .iter()
                .filter(|ancestor| ancestor.through_tick <= tick)
                .count()
                < MAX_ROUTE_ANCESTORS,
            "the physical continuation depth limit was reached"
        );
        Ok(Evidence {
            binding: Binding {
                parent_task,
                point: projected.point,
                tick,
            },
            point: point.point(),
            continuation_id,
            recording,
            authored: facts.authored_reroutes,
            deliveries,
            moves,
            snapshot,
        })
    })
    .await?
}

fn boundary_tick(projected: &crate::api::RunTimeline, recording: &Replay) -> Result<u32> {
    let tick = if projected.ancestors.first() == Some(&projected.point) {
        0
    } else {
        let events = projected
            .nexus_deliveries
            .iter()
            .flatten()
            .map(|fact| (&fact.point, fact.tick))
            .chain(
                projected
                    .nexus_moves
                    .iter()
                    .flatten()
                    .map(|fact| (&fact.point, fact.tick)),
            )
            .collect::<Vec<_>>();
        let (_, tick) = events
            .iter()
            .find(|(point, _)| point.as_str() == projected.point)
            .context("the native point has no verified physics boundary")?;
        let selected: PointId = projected.point.parse()?;
        ensure!(
            !events.iter().any(|(point, event_tick)| event_tick == tick
                && point
                    .parse::<PointId>()
                    .is_ok_and(|other| other.point().step > selected.point().step)),
            "the native point is within several receipts recorded at one physics tick"
        );
        *tick
    };
    ensure!(
        tick < recording.last_tick(),
        "the native point is at the end of the physical run"
    );
    Ok(tick)
}

pub(super) async fn read_recording(
    report: &RunInspection,
    artifact: veoveo_mcp_artifact::contract::ArtifactId,
    artifacts: &ArtifactClient,
) -> Result<Vec<u8>> {
    let expected = &report.document["outputs"]["recording"];
    let length = expected["size"]
        .as_u64()
        .filter(|size| (1..=MAX_RECORDING_BYTES as u64).contains(size))
        .context("invalid retained recording size")?;
    let hash: Digest = serde_json::from_value(expected["sha256"].clone())?;
    tokio::time::timeout(Duration::from_secs(30), async {
        let download = artifacts
            .download(artifact)
            .await
            .map_err(|_| anyhow::anyhow!("the parent recording is unavailable"))?;
        ensure!(
            download.length.is_none_or(|reported| reported == length),
            "the retained recording length disagrees"
        );
        let mut bytes = Vec::new();
        download
            .body
            .into_reader()
            .take(length + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| anyhow::anyhow!("the retained recording bytes are unavailable"))?;
        ensure!(
            bytes.len() as u64 == length && digest(&bytes) == hash,
            "the retained recording bytes disagree"
        );
        Ok(bytes)
    })
    .await
    .context("reading the retained recording timed out")?
}
