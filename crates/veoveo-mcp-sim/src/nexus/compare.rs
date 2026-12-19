//! Compare an independently readable retained child and its exact parent.
mod routes;

use super::{InputDigests, fork};
use crate::{
    api::{
        NexusTimelineMove, NexusTimelineObservation, RunExecution, RunInspection, SimProvider,
        replay::{Replay, ReplayVehicle},
    },
    relationships::ParentRun,
};
use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_hub_sdk::hosting::ToolError;
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    first_route_difference_tick: Option<u32>,
    parent: Side,
    child: Side,
    tracks: Vec<Track>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct Side {
    report: ArtifactId,
    recording: ArtifactId,
    execution: RunExecution,
    last_tick: u32,
    geographic: bool,
    observations: Vec<ObservationCue>,
    meaning: crate::api::ObservationMeaning,
    route_decisions: routes::Window,
    #[serde(skip_serializing_if = "Option::is_none")]
    native: Option<NativePoints>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct ObservationCue {
    entity: String,
    tick: u32,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
struct NativePoints {
    point: String,
    observations: Vec<NexusTimelineObservation>,
    moves: Vec<NexusTimelineMove>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Track {
    entity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation_link: Option<String>,
    initial_destination_xz_m: [f32; 2],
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
        || original.pose_recording.is_none()
        || child.pose_recording.is_none()
    {
        return Err(unavailable());
    }
    let (original_bytes, child_bytes) = tokio::try_join!(
        crate::runs::read_nexus_recording(&original, artifacts),
        crate::runs::read_nexus_recording(&child, artifacts),
    )
    .map_err(|_| unavailable())?;
    let [native_parent, native_child] = crate::history::nexus::inspect_comparison(
        original.clone(),
        binding.point.clone(),
        child.clone(),
        artifacts,
    )
    .await;
    tokio::task::spawn_blocking(move || -> Result<Comparison, ToolError> {
        if native_child
            .as_ref()
            .is_ok_and(|native| !native.ancestors.contains(&binding.point))
        {
            return Err(unavailable());
        }
        let (original_replay, mut parent) =
            side(&original, &original_bytes, native_parent.ok()).map_err(|_| unavailable())?;
        let (child_replay, mut derived) =
            side(&child, &child_bytes, native_child.ok()).map_err(|_| unavailable())?;
        let common_last_tick = original_replay.last_tick().min(child_replay.last_tick());
        let tick = request.tick.unwrap_or(common_last_tick);
        if tick > common_last_tick {
            return Err(ToolError::Rejected(
                "one recording does not contain the requested tick".into(),
            ));
        }
        let tracks = compare_tracks(&original_replay, &child_replay, binding.tick, tick)
            .map_err(|_| unavailable())?;
        let parent_routes = routes::History::read(&original, &original_replay, &original_bytes)
            .map_err(|_| unavailable())?;
        let child_routes = routes::History::read(&child, &child_replay, &child_bytes)
            .map_err(|_| unavailable())?;
        parent_routes
            .verify_prefix(&child_routes, &original_replay, &child_replay, binding.tick)
            .map_err(|_| unavailable())?;
        let first_route_difference_tick =
            parent_routes.first_difference(&child_routes, binding.tick, common_last_tick);
        parent.route_decisions = parent_routes.window(tick);
        derived.route_decisions = child_routes.window(tick);
        Ok(Comparison {
            fork_tick: binding.tick,
            tick,
            common_last_tick,
            first_route_difference_tick,
            parent,
            child: derived,
            tracks,
        })
    })
    .await
    .map_err(|_| unavailable())?
}

fn side(
    report: &RunInspection,
    bytes: &[u8],
    native: Option<crate::api::RunTimeline>,
) -> Result<(Replay, Side)> {
    let replay = crate::runs::parse_nexus_recording(report, bytes)?;
    let execution = replay
        .execution
        .context("the recording has no execution location")?;
    let reported: RunExecution = serde_json::from_value(report.document["execution"].clone())?;
    ensure!(
        execution == reported,
        "the recording execution differs from the report"
    );
    let side = Side {
        report: report.report,
        recording: report
            .pose_recording
            .context("the recording is unavailable")?,
        execution,
        last_tick: replay.last_tick(),
        geographic: replay.geographic_anchor.is_some(),
        meaning: replay.meaning().clone(),
        observations: replay
            .observations
            .iter()
            .map(|event| ObservationCue {
                entity: event.entity.clone(),
                tick: event.tick,
            })
            .collect(),
        route_decisions: routes::Window::default(),
        native: native.map(|native| NativePoints {
            point: native.point,
            observations: native.nexus_observations.unwrap_or_default(),
            moves: native.nexus_moves.unwrap_or_default(),
        }),
    };
    Ok((replay, side))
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
                .observations
                .iter()
                .take_while(|delivery| delivery.tick <= fork)
                .map(|delivery| (&delivery.entity, delivery.tick))
                .eq(child
                    .observations
                    .iter()
                    .take_while(|delivery| delivery.tick <= fork)
                    .map(|delivery| (&delivery.entity, delivery.tick))),
        "the retained physical fork prefix disagrees"
    );
    let mut part_offset = 0;
    let mut tracks = Vec::with_capacity(parent.vehicles.len());
    for (index, vehicle) in parent.vehicles.iter().enumerate() {
        let part = vehicle
            .observation_link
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
            observation_link: vehicle.observation_link.clone(),
            initial_destination_xz_m: vehicle.destination_xz_m,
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
        && parent.observation_link == child.observation_link
        && parent.parts == child.parts
}

fn distance(parent: [f32; 2], child: [f32; 2]) -> f64 {
    (f64::from(child[0]) - f64::from(parent[0])).hypot(f64::from(child[1]) - f64::from(parent[1]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use veoveo_types::TaskId;

    fn recording(run: TaskId, cargo_x: &[f32]) -> Value {
        let transform = |x| json!({"translationM":[x,0.5,0.0],"rotationXyzw":[0.0,0.0,0.0,1.0]});
        let frames = cargo_x.iter().enumerate().map(|(tick, x)| json!({
            "tick":tick,
            "poses":[{"entity":"cart","translationM":[0.0,0.5,0.0],"rotationXyzw":[0.0,0.0,0.0,1.0],"velocityMps":[0.0,0.0,0.0]}],
            "partPoses":[transform(*x)],
        })).collect::<Vec<_>>();
        json!({
            "format":crate::api::replay::RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()},"frame":crate::api::live::NEXUS_FRAME,
            "invocation":run,"ticksPerSecond":60,
            "vehicles":[{"entity":"cart","halfExtentsM":[0.2,0.2,0.2],"startXzM":[0.0,0.0],"destinationXzM":[8.0,0.0],
                "observationLink":"cargo","parts":[{"link":"cargo","geometry":{"cuboid":{"halfExtentsM":[0.2,0.2,0.2]}},
                   "colliderPose":transform(0.0)}]}],
            "frames":frames,"observations":[],"reroutes":[],
        })
    }

    fn observed(run: TaskId, cargo_x: &[f32]) -> Replay {
        Replay::read(&serde_json::to_vec(&recording(run, cargo_x)).unwrap()).unwrap()
    }

    fn report(run: TaskId) -> RunInspection {
        RunInspection {
            report: ArtifactId::new(),
            name: String::new(),
            created_at: String::new(),
            sha256: crate::admission::digest(b"retained report"),
            document: json!({"backend":"nexus","taskId":run,"inputDigests":{"world":crate::api::ObservationMeaning::fixture()},"physical":{"mission":{"lastTick":1}}}),
            replay_arguments: None,
            pose_recording: Some(ArtifactId::new()),
            recording_geographic: false,
            task_input_reuse: None,
            review_uri: None,
        }
    }

    #[test]
    fn retains_each_verified_execution_location_in_the_comparison() {
        use RunExecution::{Background, Browser};

        for (parent, child) in [
            (Background, Browser),
            (Browser, Background),
            (Background, Background),
            (Browser, Browser),
        ] {
            let checked = |execution| {
                let run = TaskId::new();
                let mut recording = recording(run, &[0.0, 0.25]);
                recording["execution"] = json!(execution);
                let mut report = report(run);
                report.document["execution"] = json!(execution);
                let bytes = serde_json::to_vec(&recording).unwrap();
                side(&report, &bytes, None).unwrap()
            };
            let (parent_replay, parent_side) = checked(parent);
            let (child_replay, child_side) = checked(child);
            assert!(compare_tracks(&parent_replay, &child_replay, 0, 1).is_ok());
            assert_eq!(
                serde_json::to_value(parent_side).unwrap()["execution"],
                json!(parent)
            );
            assert_eq!(
                serde_json::to_value(child_side).unwrap()["execution"],
                json!(child)
            );
        }
    }

    #[test]
    fn refuses_missing_invalid_or_mismatched_comparison_locations() {
        let run = TaskId::new();
        for (in_recording, in_report) in [
            (None, None),
            (None, Some("browser")),
            (Some("browser"), None),
            (Some("browser"), Some("background")),
            (Some("background"), Some("browser")),
            (Some("browser"), Some("unknown")),
            (Some("unknown"), Some("background")),
        ] {
            let mut recording = recording(run, &[0.0, 0.25]);
            if let Some(execution) = in_recording {
                recording["execution"] = json!(execution);
            }
            let bytes = serde_json::to_vec(&recording).unwrap();
            let mut report = report(run);
            if let Some(execution) = in_report {
                report.document["execution"] = json!(execution);
            }
            assert!(side(&report, &bytes, None).is_err());
            if in_recording.is_none() {
                assert_eq!(Replay::read(&bytes).unwrap().execution, None);
            }
        }
    }

    #[test]
    fn compares_the_measured_observation_link_over_only_the_shared_suffix() {
        let parent = observed(TaskId::new(), &[0.0, 0.25, 1.0, 8.0]);
        let child = observed(TaskId::new(), &[0.0, 0.25, 3.0]);
        let result = compare_tracks(&parent, &child, 1, 2).unwrap();
        let [cart] = result.as_slice() else {
            panic!("one vehicle")
        };
        assert_eq!(cart.observation_link.as_deref(), Some("cargo"));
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

    fn read_decisions(value: &Value) -> Result<(Replay, routes::History)> {
        let bytes = serde_json::to_vec(value)?;
        let replay = Replay::read(&bytes)?;
        let mut inspection = report(replay.invocation);
        if let Some(moves) = value.get("nativeMoves") {
            inspection.document["physical"]["mission"]["nativeMoves"] = moves.clone();
        }
        let decisions = routes::History::read(&inspection, &replay, &bytes)?;
        Ok((replay, decisions))
    }

    fn route_event(run: TaskId, id: uuid::Uuid, tick: u32, x: f32) -> Value {
        json!({"origin":"script","sourcePoint":format!("run-00000000000000000000000000000001:{}",tick-1),"requestedTick":tick-1,"run":run,"commandId":id,"entity":"cart","effectiveTick":tick,
            "destinationXzM":[x,-1.5]})
    }

    fn authored_event(run: TaskId, tick: u32, disposition: &str) -> Value {
        json!({"run":run,"commandId":super::super::physics::authored_reroute_id(run,tick),
            "entity":"cart","sourceTick":tick,"sourcePoint":format!("run-00000000000000000000000000000001:{tick}"),"destinationXzM":[8.0,-1.5],"disposition":disposition})
    }

    #[test]
    fn projects_rebound_dispatch_and_the_exact_winning_native_route_without_snapshots() {
        let (parent, child) = (TaskId::new(), TaskId::new());
        let script = super::super::physics::authored_reroute_id(parent, 1);
        let command = uuid::Uuid::new_v4();
        let mut root = recording(parent, &[0.0, 0.25, 1.0]);
        root["authoredReroutes"] = json!([authored_event(parent, 1, "applied")]);
        root["reroutes"] = json!([route_event(parent, script, 2, 8.0)]);
        let mut fork = recording(child, &[0.0, 0.25, 2.0]);
        fork["routeAncestors"] = json!([{"run":parent,"throughTick":1}]);
        fork["authoredReroutes"] = json!([authored_event(child, 1, "superseded")]);
        let mut reroute = route_event(child, command, 2, 10.25);
        reroute["origin"] = json!("native");
        fork["reroutes"] = json!([reroute]);
        let point = "run-00000000000000000000000000000001";
        fork["nativeMoves"] = json!([{
            "request":{"run":child,"commandId":command,"point":format!("{point}:1"),
                "set":"warehouse/dispatch","program":"ordinary fixture"},
            "point":format!("{point}:2"),"effectiveTick":2,"origin":"native",
            "receipt":{"exchange":{"rate":"warehouse/rate/detour","units":"1","bindings":{}},"deltas":[]},
            "reroute":reroute
        }]);
        let (parent_replay, parent_routes) = read_decisions(&root).unwrap();
        let (child_replay, child_routes) = read_decisions(&fork).unwrap();
        assert!(
            parent_routes
                .verify_prefix(&child_routes, &parent_replay, &child_replay, 1)
                .is_ok()
        );
        assert_eq!(parent_routes.first_difference(&child_routes, 1, 2), Some(2));
        assert_eq!(
            serde_json::to_value(parent_routes.window(2)).unwrap()["decisions"],
            json!([{"tick":2,"entity":"cart","destinationXzM":[8.0,-1.5],"source":"rhai",
                "sourceTick":1,"effectiveTick":2,"outcome":"applied"}])
        );
        assert_eq!(
            serde_json::to_value(child_routes.window(2)).unwrap()["decisions"],
            json!([
                {"tick":2,"entity":"cart","destinationXzM":[8.0,-1.5],"source":"rhai",
                    "sourceTick":1,"outcome":"superseded"},
                {"tick":2,"entity":"cart","destinationXzM":[10.25,-1.5],"source":"nativeMove",
                    "effectiveTick":2,"outcome":"applied"}
            ])
        );
        let mut other_move = fork.clone();
        let unrelated = other_move["nativeMoves"][0].as_object_mut().unwrap();
        unrelated.remove("reroute");
        unrelated.get_mut("request").unwrap()["commandId"] = json!(uuid::Uuid::new_v4());
        other_move["reroutes"][0]["origin"] = json!("caller");
        let (_, other_routes) = read_decisions(&other_move).unwrap();
        assert_eq!(
            serde_json::to_value(other_routes.window(2)).unwrap()["decisions"][1]["source"],
            "caller"
        );

        let mut wrong = fork.clone();
        wrong["nativeMoves"][0]["reroute"]["destinationXzM"] = json!([10.5, -1.5]);
        assert!(read_decisions(&wrong).is_err());
        let mut wrong = fork.clone();
        wrong["authoredReroutes"][0] = authored_event(parent, 1, "superseded");
        assert!(read_decisions(&wrong).is_err());
        let mut wrong = fork;
        wrong["authoredReroutes"][0]["destinationXzM"] = json!([7.0, -1.5]);
        let (wrong_replay, wrong_routes) = read_decisions(&wrong).unwrap();
        assert!(
            parent_routes
                .verify_prefix(&wrong_routes, &parent_replay, &wrong_replay, 1)
                .is_err()
        );
    }

    #[test]
    fn bounds_route_windows_without_dropping_repeated_limit_and_terminal_decisions() {
        use crate::api::live::REROUTES_PER_SOURCE;

        let run = TaskId::new();
        let last = REROUTES_PER_SOURCE as u32 + 12;
        let mut value = recording(run, &vec![0.0; last as usize + 1]);
        value["reroutes"] = json!(
            (1..=REROUTES_PER_SOURCE as u32)
                .map(|tick| route_event(
                    run,
                    super::super::physics::authored_reroute_id(run, tick),
                    tick + 1,
                    8.0
                ))
                .collect::<Vec<_>>()
        );
        value["authoredReroutes"] = json!(
            (1..=last)
                .map(|tick| authored_event(
                    run,
                    tick,
                    if tick <= REROUTES_PER_SOURCE as u32 {
                        "applied"
                    } else if tick == last {
                        "runFinished"
                    } else {
                        "limitReached"
                    }
                ))
                .collect::<Vec<_>>()
        );
        let (_, routes) = read_decisions(&value).unwrap();
        let window = serde_json::to_value(routes.window(last - 1)).unwrap();
        let decisions = window["decisions"].as_array().unwrap();
        let omitted =
            window["omittedBefore"].as_u64().unwrap() + window["omittedAfter"].as_u64().unwrap();
        assert_eq!(decisions.len() as u64 + omitted, u64::from(last));
        assert!(decisions.len() <= 8);
        assert!(
            decisions
                .iter()
                .any(|event| event["outcome"] == "limitReached")
        );
        assert_eq!(decisions.last().unwrap()["outcome"], "runFinished");
        value["authoredReroutes"][1]["disposition"] = json!("limitReached");
        assert!(read_decisions(&value).is_err());
    }
}
