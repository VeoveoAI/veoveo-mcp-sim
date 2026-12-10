//! Compare an independently readable retained child and its exact parent.
use super::{InputDigests, fork};
use crate::{
    api::{
        NexusTimelineDelivery, NexusTimelineMove, RunInspection, SimProvider,
        replay::{Replay, ReplayVehicle},
    },
    relationships::ParentRun,
};
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_hub_sdk::hosting::ToolError;
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};
use veoveo_types::TaskId;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = Comparison, name = "compare_nexus_fork")]
pub(crate) struct Request {
    pub child_report: ArtifactId,
    /// Exact tick contained in both recordings. The last shared tick is the default.
    pub tick: Option<u32>,
}

#[derive(Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comparison {
    fork_tick: u32,
    tick: u32,
    common_last_tick: u32,
    parent: Side,
    child: Side,
    tracks: Vec<Track>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Side {
    report: ArtifactId,
    recording: ArtifactId,
    last_tick: u32,
    geographic: bool,
    deliveries: Vec<Delivery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native: Option<NativePoints>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Delivery {
    entity: String,
    tick: u32,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct NativePoints {
    point: String,
    deliveries: Vec<NexusTimelineDelivery>,
    moves: Vec<NexusTimelineMove>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Track {
    entity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_link: Option<String>,
    parent_xz_m: [f32; 2],
    child_xz_m: [f32; 2],
    separation_m: f64,
    peak_separation_m: f64,
    first_diverging_tick: Option<u32>,
}

pub(crate) async fn compare(
    request: Request,
    artifacts: &ArtifactClient,
) -> Result<Comparison, ToolError> {
    let unavailable = || {
        ToolError::Rejected("the retained fork comparison is unavailable or not readable".into())
    };
    let child = crate::runs::inspect_child_report(request.child_report, artifacts)
        .await
        .map_err(|_| unavailable())?;
    let parent: ParentRun = serde_json::from_value(child.document["parentReport"].clone())
        .map_err(|_| unavailable())?;
    let binding: fork::Binding =
        serde_json::from_value(child.document["forkOrigin"].clone()).map_err(|_| unavailable())?;
    let original = crate::runs::inspect_report(parent.artifact, artifacts)
        .await
        .map_err(|_| unavailable())?;
    let original_input: InputDigests =
        serde_json::from_value(original.document["inputDigests"].clone())
            .map_err(|_| unavailable())?;
    let child_input: InputDigests = serde_json::from_value(child.document["inputDigests"].clone())
        .map_err(|_| unavailable())?;
    if original.sha256 != parent.sha256
        || original.report == child.report
        || original.document["backend"] != "nexus"
        || child.document["backend"] != "nexus"
        || original_input != child_input
        || original.document["taskId"] != binding.parent_task.to_string()
    {
        return Err(unavailable());
    }
    let source = |report: &RunInspection| report.pose_recording.ok_or_else(unavailable);
    let (parent_recording, child_recording) = (source(&original)?, source(&child)?);
    let (original_bytes, child_bytes) = tokio::try_join!(
        fork::read_recording(&original, parent_recording, artifacts),
        fork::read_recording(&child, child_recording, artifacts),
    )
    .map_err(|_| unavailable())?;
    let (native_parent, native_child) = tokio::join!(
        crate::history::nexus::inspect(original.clone(), Some(binding.point.clone()), artifacts),
        crate::history::nexus::inspect(child.clone(), None, artifacts),
    );
    tokio::task::spawn_blocking(move || -> Result<Comparison, ToolError> {
        let original_replay = Replay::read(&original_bytes).map_err(|_| unavailable())?;
        let child_replay = Replay::read(&child_bytes).map_err(|_| unavailable())?;
        if !matches_report(&original, &original_replay) || !matches_report(&child, &child_replay) {
            return Err(unavailable());
        }
        if native_child
            .as_ref()
            .is_ok_and(|native| !native.ancestors.contains(&binding.point))
        {
            return Err(unavailable());
        }
        let common_last_tick = original_replay.last_tick().min(child_replay.last_tick());
        let tick = request.tick.unwrap_or(common_last_tick);
        if tick > common_last_tick {
            return Err(ToolError::Rejected(
                "one recording does not contain the requested tick".into(),
            ));
        }
        let tracks = compare_tracks(&original_replay, &child_replay, binding.tick, tick)
            .map_err(|_| unavailable())?;
        let parent = side(
            &original_replay,
            original.report,
            parent_recording,
            native_parent.ok(),
        );
        let child = side(
            &child_replay,
            child.report,
            child_recording,
            native_child.ok(),
        );
        Ok(Comparison {
            fork_tick: binding.tick,
            tick,
            common_last_tick,
            parent,
            child,
            tracks,
        })
    })
    .await
    .map_err(|_| unavailable())?
}

fn matches_report(report: &RunInspection, replay: &Replay) -> bool {
    serde_json::from_value::<TaskId>(report.document["taskId"].clone()).ok()
        == Some(replay.invocation)
        && report.document["physical"]["mission"]["lastTick"] == replay.last_tick()
}

fn side(
    replay: &Replay,
    report: ArtifactId,
    recording: ArtifactId,
    native: Option<crate::api::RunTimeline>,
) -> Side {
    Side {
        report,
        recording,
        last_tick: replay.last_tick(),
        geographic: replay.geographic_anchor.is_some(),
        deliveries: replay
            .deliveries
            .iter()
            .map(|event| Delivery {
                entity: event.entity.clone(),
                tick: event.tick,
            })
            .collect(),
        native: native.map(|native| NativePoints {
            point: native.point,
            deliveries: native.nexus_deliveries.unwrap_or_default(),
            moves: native.nexus_moves.unwrap_or_default(),
        }),
    }
}

pub(super) fn compare_tracks(
    parent: &Replay,
    child: &Replay,
    fork: u32,
    tick: u32,
) -> Result<Vec<Track>> {
    let common = parent.last_tick().min(child.last_tick());
    ensure!(
        parent.invocation != child.invocation
            && fork <= common
            && tick <= common
            && parent.ticks_per_second == child.ticks_per_second
            && parent.geographic_anchor == child.geographic_anchor
            && parent.vehicles.len() == child.vehicles.len()
            && parent
                .vehicles
                .iter()
                .zip(&child.vehicles)
                .all(|(before, after)| same_vehicle(before, after)),
        "the retained recordings do not share a physical frame"
    );
    ensure!(
        (0..=fork).all(|tick| parent.frame(tick) == child.frame(tick))
            && parent
                .reroutes
                .iter()
                .take_while(|change| change.effective_tick <= fork)
                .eq(child
                    .reroutes
                    .iter()
                    .take_while(|change| change.effective_tick <= fork))
            && parent
                .deliveries
                .iter()
                .take_while(|delivery| delivery.tick <= fork)
                .map(|delivery| (&delivery.entity, delivery.tick))
                .eq(child
                    .deliveries
                    .iter()
                    .take_while(|delivery| delivery.tick <= fork)
                    .map(|delivery| (&delivery.entity, delivery.tick))),
        "the retained physical fork prefix disagrees"
    );
    let mut part_offset = 0;
    let mut tracks = Vec::with_capacity(parent.vehicles.len());
    for (index, vehicle) in parent.vehicles.iter().enumerate() {
        let part = vehicle
            .delivery_link
            .as_ref()
            .and_then(|name| vehicle.parts.iter().position(|part| &part.link == name))
            .map(|part| part_offset + part);
        part_offset += vehicle.parts.len();
        let sample = |replay: &Replay, tick| {
            let frame = replay.frame(tick);
            let [x, _, z] = match part {
                Some(part) => frame.part_poses[part].translation_m,
                None => frame.poses[index].translation_m,
            };
            [x, z]
        };
        let mut peak: f64 = 0.0;
        let mut divergence = None;
        for tick in fork + 1..=common {
            let separation = distance(sample(parent, tick), sample(child, tick));
            peak = peak.max(separation);
            if separation > 0.0 && divergence.is_none() {
                divergence = Some(tick);
            }
        }
        let before = sample(parent, tick);
        let after = sample(child, tick);
        tracks.push(Track {
            entity: vehicle.entity.clone(),
            delivery_link: vehicle.delivery_link.clone(),
            parent_xz_m: before,
            child_xz_m: after,
            separation_m: distance(before, after),
            peak_separation_m: peak,
            first_diverging_tick: divergence,
        });
    }
    Ok(tracks)
}

fn same_vehicle(parent: &ReplayVehicle, child: &ReplayVehicle) -> bool {
    parent.entity == child.entity
        && parent.half_extents_m == child.half_extents_m
        && parent.start_xz_m == child.start_xz_m
        && parent.destination_xz_m == child.destination_xz_m
        && parent.delivery_link == child.delivery_link
        && parent.parts == child.parts
}

fn distance(parent: [f32; 2], child: [f32; 2]) -> f64 {
    (f64::from(child[0]) - f64::from(parent[0])).hypot(f64::from(child[1]) - f64::from(parent[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn observed(run: TaskId, cargo_x: &[f32]) -> Replay {
        let transform = |x| json!({"translationM":[x,0.5,0.0],"rotationXyzw":[0.0,0.0,0.0,1.0]});
        let frames = cargo_x.iter().enumerate().map(|(tick, x)| json!({
            "tick":tick,
            "poses":[{"entity":"cart","translationM":[0.0,0.5,0.0],"rotationXyzw":[0.0,0.0,0.0,1.0],"velocityMps":[0.0,0.0,0.0]}],
            "partPoses":[transform(*x)],
        })).collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&json!({
            "format":crate::api::replay::RECORDING_FORMAT,"frame":crate::api::live::NEXUS_FRAME,
            "invocation":run,"ticksPerSecond":60,
            "vehicles":[{"entity":"cart","halfExtentsM":[0.2,0.2,0.2],"startXzM":[0.0,0.0],"destinationXzM":[8.0,0.0],
                "deliveryLink":"cargo","parts":[{"link":"cargo","geometry":{"cuboid":{"halfExtentsM":[0.2,0.2,0.2]}},
                   "colliderPose":transform(0.0)}]}],
            "frames":frames,"deliveries":[],"reroutes":[],
        })).unwrap();
        Replay::read(&bytes).unwrap()
    }

    #[test]
    fn compares_the_measured_delivery_link_over_only_the_shared_suffix() {
        let parent = observed(TaskId::new(), &[0.0, 0.25, 1.0, 8.0]);
        let child = observed(TaskId::new(), &[0.0, 0.25, 3.0]);
        let result = compare_tracks(&parent, &child, 1, 2).unwrap();
        let [cart] = result.as_slice() else {
            panic!("one vehicle")
        };
        assert_eq!(cart.delivery_link.as_deref(), Some("cargo"));
        assert_eq!(cart.parent_xz_m, [1.0, 0.0]);
        assert_eq!(cart.child_xz_m, [3.0, 0.0]);
        assert_eq!(cart.first_diverging_tick, Some(2));
        assert_eq!(cart.peak_separation_m, 2.0);
        assert_eq!(
            compare_tracks(&parent, &child, 1, 1).unwrap()[0].separation_m,
            0.0
        );
        assert!(compare_tracks(&parent, &child, 1, 3).is_err());
        let altered_prefix = observed(TaskId::new(), &[0.0, 0.5, 3.0]);
        assert!(compare_tracks(&parent, &altered_prefix, 1, 2).is_err());
    }
}
