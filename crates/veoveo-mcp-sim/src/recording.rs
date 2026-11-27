//! Bounded capture of the stopped worker's known output files, never raw pixels.
use crate::{active::MissionEvidence, admission::digest, retention};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs::File, path::Path};

pub(crate) const VIDEO: &str = "recorded-video.mp4";
pub(crate) const FRAMES: &str = "recorded-frame-times.jsonl";
pub(crate) const VIDEO_LIMIT: usize = 96 * 1024 * 1024;
pub(crate) const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const EVERY: u64 = 10;
const FPS: u64 = 20;
const MAX_STEPS: u64 = 240_000;

pub(crate) const TRIAL_OUTPUTS: [(&str, &str, &str); 4] = [
    ("trial-0000", "trial-0000-video", "trial-0000-frame-map"),
    ("trial-0001", "trial-0001-video", "trial-0001-frame-map"),
    ("trial-0002", "trial-0002-video", "trial-0002-frame-map"),
    ("trial-0003", "trial-0003-video", "trial-0003-frame-map"),
];

/// Each independently readable movie must contain only its own native world.
pub(crate) async fn freeze_pairs(
    parent: &Path,
    mission: &crate::game::GameBatchReport,
    stopped: bool,
) -> Value {
    let mut trials = Vec::new();
    for (index, (id, video_kind, map_kind)) in TRIAL_OUTPUTS.iter().enumerate() {
        let result = async {
            ensure!(stopped, "worker cleanup unconfirmed");
            let root = parent.join("worker");
            let capture: Value = serde_json::from_slice(
                &read_worker_file(&root, &format!("recording/{id}/capture.json"), 128 * 1024).await?,
            )?;
            let frames = read_worker_file(&root, &format!("recording/{id}/frames.jsonl"), FRAME_LIMIT).await?;
            validate_pair_map(&capture, &frames, mission, index)?;
            let video = read_worker_file(&root, &format!("recording/{id}/live-camera.mp4"), VIDEO_LIMIT).await?;
            validate_container(&video)?;
            ensure!(capture.pointer("/encoder/compressedBytes").and_then(Value::as_u64)
                .is_some_and(|bytes| bytes > 0 && bytes <= VIDEO_LIMIT as u64), "encoder byte evidence missing");
            retention::atomic(&parent.join(format!("{video_kind}.mp4")), &video).await?;
            retention::atomic(&parent.join(format!("{map_kind}.jsonl")), &frames).await?;
            anyhow::Ok(json!({"trialId":id,"status":if capture["complete"] == true {"finalized"} else {"partial"},
                "capture":capture,"videoSha256":digest(&video),"frameTimeMapSha256":digest(&frames)}))
        }.await;
        trials.push(result.unwrap_or_else(|_| {
            tracing::warn!(phase="paired-recording-capture", trial=index, "native trial recording unavailable or inconsistent");
            json!({"trialId":id,"status":"unavailable","reason":if stopped {"missing_or_inconsistent_native_capture"} else {"worker_cleanup_unconfirmed"}})
        }));
    }
    json!({"status":if trials.iter().all(|trial| trial["status"] == "finalized") {"finalized"} else {"partial"},"trials":trials})
}

fn validate_pair_map(
    capture: &Value,
    bytes: &[u8],
    mission: &crate::game::GameBatchReport,
    index: usize,
) -> Result<()> {
    let ready = mission
        .worker_inputs
        .as_ref()
        .context("paired readiness missing")?;
    let trial = mission.trials.get(index).context("trial missing")?;
    let native = &ready["membership"][index]["nativeWorld"];
    let mut normalized = Vec::new();
    let mut endpoint = None;
    let mut accepted_boundaries = std::collections::BTreeSet::new();
    for line in std::str::from_utf8(bytes)?.lines() {
        ensure!(line.len() <= 16 * 1024, "trial frame exceeds bound");
        let mut row: Value = serde_json::from_str(line)?;
        ensure!(
            row["trialId"] == trial.trial_id
                && &row["nativeWorld"] == native
                && row["trialInitialization"] == ready["initial_conditions"][index]
                && row["viewerAdditionalWorldOffsetM"] == json!([0.0, 0.0, 0.0]),
            "trial frame identity differs"
        );
        let selection = &row["nativeRenderSelection"];
        ensure!(
            selection["visibleNativeWorlds"] == json!([native])
                && integer(selection, "submittedOwnWorldShapes")? > 0
                && integer(selection, "submittedForeignWorldShapes")? == 0
                && integer(selection, "submittedGlobalShapes")? == 0,
            "trial camera contains unselected geometry"
        );
        let members = row["participants"]
            .as_array()
            .filter(|rows| rows.len() == 2)
            .context("trial frame participants missing")?;
        let mut positions = [[0.; 3]; 2];
        for (member, name) in ["red", "blue"].iter().enumerate() {
            let body = &members[member];
            ensure!(
                body["name"] == *name
                    && body["nativePrim"]
                        == ready["initial_measurements"][index]["participants"][member]["nativePrim"]
                    && body["robotUrdfSha256"] == ready["controllers"][name]["robotUrdfSha256"]
                    && body["controllerSha256"] == ready["controllers"][name]["controllerSha256"],
                "trial frame selected body differs"
            );
            positions[member] = vector(body, "positionTrialM")?;
            vector::<3>(body, "positionWorldM")?;
            vector::<3>(body, "linearVelocityMps")?;
            let orientation = vector::<4>(body, "orientationWxyz")?;
            ensure!(
                (orientation.iter().map(|value| value * value).sum::<f64>() - 1.).abs() < 0.02,
                "trial frame quaternion differs"
            );
        }
        endpoint = Some(positions);
        let indicators = &row["renderOnlyGameIndicators"];
        ensure!(
            indicators["trialId"] == trial.trial_id
                && indicators["roles"] == json!(["red", "blue"])
                && indicators["foreignTrialIndicators"] == 0,
            "game indicator belongs to another trial"
        );
        let event = &row["acceptedGameEvent"];
        let mut active = [false; 2];
        if !event.is_null() {
            let sequence = integer(event, "sequence")?;
            let observed_step = integer(event, "observed_physics_step")?;
            let recorded = trial
                .observations
                .iter()
                .find(|observation| {
                    observation.physical.sequence.0 == sequence
                        && observation.physical.end_physics_step == observed_step
                })
                .context("camera cue has no accepted native observation")?;
            ensure!(
                event["trial_id"] == trial.trial_id
                    && event["round"].as_u64() == Some(recorded.physical.round)
                    && event["accepted_point"]
                        == axionomy_studio_api::PointId::from(recorded.accepted_point).to_string()
                    && event["red_semantic_rate"] == recorded.red_semantic_rate
                    && event["blue_semantic_rate"] == recorded.blue_semantic_rate
                    && event["red_scored"] == recorded.red_scored
                    && event["blue_scored"] == recorded.blue_scored,
                "camera cue differs from native accepted score event"
            );
            let step = integer(&row, "physicsStep")?;
            if step == observed_step {
                accepted_boundaries.insert(sequence);
            }
            ensure!(
                step >= observed_step,
                "camera cue predates its native observation"
            );
            if step - observed_step <= 200 {
                active = [recorded.red_scored, recorded.blue_scored];
            }
        }
        ensure!(
            indicators["activeScoreIndicators"]["red"] == active[0]
                && indicators["activeScoreIndicators"]["blue"] == active[1],
            "camera indicator activation differs from accepted event clock"
        );
        // Reuse the ordinary cadence/container telemetry contract. These are
        // JSON subject coordinates only, never a pixel or regenerated image.
        row["rootPositionM"] = serde_json::to_value(vector::<3>(&row, "cameraAnchorM")?)?;
        row["rootOrientationWxyz"] = json!([1, 0, 0, 0]);
        normalized.extend(serde_json::to_vec(&row)?);
        normalized.push(b'\n');
    }
    validate_map(capture, &normalized, mission.physics_dt_ns, &[])?;
    let actual = integer(capture, "actualPhysicsSteps")?;
    let accepted = trial.completed_physics_steps.to_string().parse::<u64>()?;
    let captured = integer(capture, "lastCapturedPhysicsStep")?;
    for observation in &trial.observations {
        let physical = &observation.physical;
        if physical.end_physics_step > physical.start_physics_step
            && (capture["complete"] == true || physical.end_physics_step <= captured)
        {
            ensure!(
                accepted_boundaries.contains(&physical.sequence.0),
                "retained native boundary lacks its exact accepted observation cue"
            );
        }
    }
    if trial.terminal.is_some()
        || trial.observations.last().is_some_and(|observation| {
            matches!(
                observation.physical.outcome,
                crate::game::IntervalOutcome::Cancelled | crate::game::IntervalOutcome::Interrupted
            )
        })
    {
        ensure!(
            actual == accepted,
            "ended trial recording advanced beyond its retained terminal boundary"
        );
    }
    ensure!(
        accepted <= actual && actual <= 4800,
        "trial capture contradicts accepted clock"
    );
    if actual == accepted
        && integer(capture, "lastCapturedPhysicsStep")? == accepted
        && let Some(last) = trial.observations.last()
    {
        let poses = endpoint.context("trial endpoint missing")?;
        for (pose, body) in poses.iter().zip([&last.physical.red, &last.physical.blue]) {
            ensure!(
                pose.iter()
                    .zip(body.position_m)
                    .all(|(a, b)| (a - b).abs() < 1e-5),
                "trial capture contradicts accepted body pose"
            );
        }
    }
    Ok(())
}

/// The child cannot reach this parent. Atomic copies precede READY and all upload.
pub(crate) async fn freeze(parent: &Path, mission: &MissionEvidence, stopped: bool) -> Value {
    if !stopped {
        return json!({"status":"unavailable","reason":"worker_cleanup_unconfirmed"});
    }
    match freeze_inner(parent, mission).await {
        Ok(value) => value,
        Err(_) => {
            tracing::warn!(
                phase = "recording-capture",
                "native recording unavailable or inconsistent"
            );
            json!({"status":"unavailable","reason":"missing_or_inconsistent_native_capture"})
        }
    }
}

async fn freeze_inner(parent: &Path, mission: &MissionEvidence) -> Result<Value> {
    let root = parent.join("worker");
    let metadata = read_worker_file(&root, "recording/capture.json", 128 * 1024).await?;
    let capture: Value = serde_json::from_slice(&metadata)?;
    let frames = read_worker_file(&root, "recording/frames.jsonl", FRAME_LIMIT).await?;
    let (physics_dt_ns, observations) = mission.recording();
    if let MissionEvidence::Episode(report) = mission {
        let every = u64::from(report.policy_decimation)
            .checked_mul(2)
            .context("episode cadence overflow")?;
        let frame_ns = physics_dt_ns
            .checked_mul(every)
            .context("episode frame clock overflow")?;
        ensure!(
            frame_ns > 0 && 1_000_000_000u64.is_multiple_of(frame_ns),
            "nonintegral episode recording FPS"
        );
        validate_map_cadence(
            &capture,
            &frames,
            physics_dt_ns,
            &observations,
            every,
            1_000_000_000 / frame_ns,
        )?;
    } else {
        validate_map(&capture, &frames, physics_dt_ns, &observations)?;
    }
    let video = read_worker_file(&root, "recording/live-camera.mp4", VIDEO_LIMIT).await?;
    validate_container(&video)?;
    ensure!(
        capture
            .pointer("/encoder/compressedBytes")
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0 && count <= VIDEO_LIMIT as u64),
        "encoder byte evidence missing"
    );
    retention::atomic(&parent.join(VIDEO), &video).await?;
    retention::atomic(&parent.join(FRAMES), &frames).await?;
    Ok(json!({
        "status":if capture["complete"] == true {"finalized"} else {"partial"},
        "capture":capture,
        "videoSha256":digest(&video), "frameTimeMapSha256":digest(&frames),
        "containerValidation":"bounded MP4 box structure only; no software decode or pixel processing",
    }))
}

/// Open each component relative to a held directory FD. A worker-created link,
/// including a directory redirect or FIFO, cannot redirect/block the parent read.
async fn read_worker_file(root: &Path, relative: &str, limit: usize) -> Result<Vec<u8>> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use tokio::io::AsyncReadExt as _;
    crate::admission::safe_relative(relative)?;
    let directories = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = open(root, directories, Mode::empty())?;
    let mut components = relative.split('/').peekable();
    let mut file = None;
    while let Some(component) = components.next() {
        if components.peek().is_some() {
            directory = openat(&directory, component, directories, Mode::empty())?;
        } else {
            file = Some(File::from(openat(
                &directory,
                component,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
            )?));
        }
    }
    let file = file.context("worker output path is empty")?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= limit as u64,
        "worker output is not a bounded regular file"
    );
    let declared = metadata.len();
    let mut bytes = Vec::new();
    tokio::fs::File::from_std(file)
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() as u64 == declared && bytes.len() <= limit,
        "worker output size changed"
    );
    Ok(bytes)
}

fn integer(value: &Value, key: &str) -> Result<u64> {
    value[key]
        .as_u64()
        .context("native capture integer missing")
}
fn number(value: &Value, key: &str) -> Result<f64> {
    value[key]
        .as_f64()
        .filter(|n| n.is_finite())
        .context("native capture finite number missing")
}
fn vector<const N: usize>(value: &Value, key: &str) -> Result<[f64; N]> {
    let values = value[key]
        .as_array()
        .context("native capture vector missing")?;
    ensure!(values.len() == N, "native capture vector length differs");
    let mut result = [0.0; N];
    for (index, value) in values.iter().enumerate() {
        result[index] = value
            .as_f64()
            .filter(|v| v.is_finite())
            .context("nonfinite capture vector")?;
    }
    Ok(result)
}

fn validate_map(
    capture: &Value,
    bytes: &[u8],
    physics_dt_ns: u64,
    observations: &[(u64, [f64; 3])],
) -> Result<()> {
    validate_map_cadence(capture, bytes, physics_dt_ns, observations, EVERY, FPS)
}

fn validate_map_cadence(
    capture: &Value,
    bytes: &[u8],
    physics_dt_ns: u64,
    observations: &[(u64, [f64; 3])],
    every: u64,
    fps: u64,
) -> Result<()> {
    ensure!(
        every > 0 && fps > 0 && fps <= 60,
        "capture cadence outside bounds"
    );
    ensure!(
        capture["kind"] == "same-invocation-native-camera"
            && capture["nativeLiveModelState"] == true
            && capture["visualShapeLoading"] == true
            && capture["renderer"] == "Newton ViewerGL headless EGL"
            && capture["geometryCudaInterop"] == "ALL"
            && capture["rawPixelHostTransfers"] == false
            && capture["cpuVideoProcessing"] == false
            && capture["offlinePoseReanimation"] == false,
        "native capture contract differs"
    );
    ensure!(
        capture["complete"].is_boolean(),
        "capture completion missing"
    );
    ensure!(
        integer(capture, "width")? == 1280
            && integer(capture, "height")? == 720
            && integer(capture, "fps")? == fps
            && integer(capture, "physicsDtNs")? == physics_dt_ns
            && physics_dt_ns == 5_000_000,
        "native capture timing/dimensions differ"
    );
    let actual = integer(capture, "actualPhysicsSteps")?;
    let known: u64 = observations.iter().map(|o| o.0).sum();
    ensure!(
        known <= actual && actual <= MAX_STEPS,
        "capture clock contradicts accepted work"
    );
    let lines = std::str::from_utf8(bytes)?.lines().collect::<Vec<_>>();
    ensure!(
        !lines.is_empty() && lines.len() <= (MAX_STEPS / every + 2) as usize,
        "capture frame count outside bound"
    );
    ensure!(
        integer(capture, "frames")? == lines.len() as u64
            && capture.pointer("/encoder/frames").and_then(Value::as_u64)
                == Some(lines.len() as u64),
        "encoder/frame-map count differs"
    );
    let mut last_step = None;
    let mut last_pose = [0.0; 3];
    for (index, line) in lines.iter().enumerate() {
        ensure!(line.len() <= 16 * 1024, "capture frame entry exceeds bound");
        let row: Value = serde_json::from_str(line)?;
        let step = integer(&row, "physicsStep")?;
        ensure!(
            integer(&row, "frame")? == index as u64 && step <= actual,
            "capture frame identity differs"
        );
        if let Some(previous) = last_step {
            ensure!(
                step > previous
                    && (step == previous + every
                        || (index + 1 == lines.len() && step == actual && step < previous + every)),
                "capture steps are not the native sampling cadence"
            );
        } else {
            ensure!(step == 0, "capture does not start at initial world");
        }
        ensure!(
            row["terminalOffCadenceSample"] == (!step.is_multiple_of(every)),
            "terminal sample flag differs"
        );
        ensure!(
            (number(&row, "simulationTimeSeconds")? - step as f64 * physics_dt_ns as f64 / 1e9)
                .abs()
                < 1e-8
                && (number(&row, "videoTimeSeconds")? - index as f64 / fps as f64).abs() < 1e-8,
            "capture frame clock differs"
        );
        last_pose = vector::<3>(&row, "rootPositionM")?;
        let orientation = vector::<4>(&row, "rootOrientationWxyz")?;
        ensure!(
            (orientation.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() < 0.02,
            "capture quaternion is not normalized"
        );
        vector::<3>(&row, "cameraPositionM")?;
        vector::<3>(&row, "cameraTargetM")?;
        ensure!(
            number(&row, "cameraAndEncodeApiWallSeconds")? >= 0.0,
            "negative capture wall duration"
        );
        last_step = Some(step);
    }
    ensure!(
        last_step == Some(integer(capture, "lastCapturedPhysicsStep")?),
        "capture endpoint differs"
    );
    if capture["complete"] == true {
        ensure!(
            last_step == Some(actual)
                && lines.len() as u64
                    == actual / every + 1 + u64::from(!actual.is_multiple_of(every)),
            "finalized capture omits native terminal sample"
        );
    }
    if actual == known
        && last_step == Some(known)
        && let Some(observation) = observations.last()
    {
        ensure!(
            last_pose
                .iter()
                .zip(observation.1)
                .all(|(a, b)| (a - b).abs() < 1e-5),
            "capture endpoint contradicts accepted pose"
        );
    }
    Ok(())
}

/// Inspect only container headers and skip compressed payloads. This does not
/// establish H.264 correctness; native NVDEC and browser playback qualify that.
fn validate_container(bytes: &[u8]) -> Result<()> {
    let mut offset = 0;
    let mut kinds = std::collections::BTreeSet::new();
    while offset < bytes.len() {
        ensure!(bytes.len() - offset >= 8, "truncated MP4 box");
        let short = u32::from_be_bytes(bytes[offset..offset + 4].try_into()?) as usize;
        let kind: [u8; 4] = bytes[offset + 4..offset + 8].try_into()?;
        let (size, header) = if short == 1 {
            ensure!(bytes.len() - offset >= 16, "truncated large MP4 box");
            (
                usize::try_from(u64::from_be_bytes(
                    bytes[offset + 8..offset + 16].try_into()?,
                ))?,
                16,
            )
        } else if short == 0 {
            (bytes.len() - offset, 8)
        } else {
            (short, 8)
        };
        ensure!(
            size >= header && size <= bytes.len() - offset,
            "invalid MP4 box size"
        );
        kinds.insert(kind);
        offset += size;
    }
    ensure!(
        [*b"ftyp", *b"moov", *b"mdat"]
            .iter()
            .all(|kind| kinds.contains(kind)),
        "MP4 container not finalized"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paired_map_fixture() -> (Value, Value, crate::game::GameBatchReport) {
        use crate::game::{GameBatchReport, GameReport};
        use axionomy::Quantity;
        let point =
            serde_json::from_value(json!({"run":"run-00000000000000000000000000000001","step":0}))
                .unwrap();
        let invocation = crate::InvocationId(uuid::Uuid::new_v4());
        let init = json!({"trialId":"trial-0000","seed":17});
        let contract =
            json!({"robotUrdfSha256":"ab".repeat(32),"controllerSha256":"cd".repeat(32)});
        let body = |name: &str| {
            json!({"name":name,"nativePrim":format!("/World/envs/env_0/{name}"),
            "positionTrialM":[0,0,0.32],"positionWorldM":[0,0,0.32],"orientationWxyz":[1,0,0,0],"linearVelocityMps":[0,0,0],
            "robotUrdfSha256":"ab".repeat(32),"controllerSha256":"cd".repeat(32)})
        };
        let bodies = json!([body("red"), body("blue")]);
        let mission = GameBatchReport {
            invocation_id: invocation,
            point,
            status: crate::MissionStatus::Ready,
            physics_dt_ns: 5_000_000,
            completed_physics_steps: Quantity::ZERO,
            trials: vec![GameReport {
                invocation,
                trial: 0,
                trial_id: "trial-0000".into(),
                seed: 17,
                physics_dt_ns: 5_000_000,
                point,
                status: crate::MissionStatus::Ready,
                red_score: Quantity::ZERO,
                blue_score: Quantity::ZERO,
                red_label: "Red".into(),
                blue_label: "Blue".into(),
                played_rounds: Quantity::ZERO,
                completed_physics_steps: Quantity::ZERO,
                observations: vec![],
                terminal: None,
            }],
            worker_inputs: Some(
                json!({"membership":[{"nativeWorld":0}],"initial_conditions":[init],"initial_measurements":[{"participants":bodies}],"controllers":{"red":contract,"blue":contract}}),
            ),
            semantic_snapshot_visibility: "caller_owned_batch_all_four_live_refs",
            shared_adverse_policy: "stop_all_trials_on_any_physical_adverse_outcome",
            interruption_reason: None,
            unreported_physical_tail_known: true,
            last_measured_interval: None,
        };
        let capture = json!({"kind":"same-invocation-native-camera","nativeLiveModelState":true,"visualShapeLoading":true,
            "renderer":"Newton ViewerGL headless EGL","geometryCudaInterop":"ALL","rawPixelHostTransfers":false,
            "cpuVideoProcessing":false,"offlinePoseReanimation":false,"complete":true,"width":1280,"height":720,"fps":20,
            "physicsDtNs":5000000,"actualPhysicsSteps":0,"lastCapturedPhysicsStep":0,"frames":1,"encoder":{"frames":1}});
        let row = json!({"trialId":"trial-0000","nativeWorld":0,"trialInitialization":init,"participants":bodies,
            "acceptedGameEvent":null,"renderOnlyGameIndicators":{"trialId":"trial-0000","roles":["red","blue"],"foreignTrialIndicators":0,"activeScoreIndicators":{"red":false,"blue":false}},
            "viewerAdditionalWorldOffsetM":[0.0,0.0,0.0],"nativeRenderSelection":{"visibleNativeWorlds":[0],"submittedOwnWorldShapes":128,"submittedForeignWorldShapes":0,"submittedGlobalShapes":0},
            "frame":0,"physicsStep":0,"simulationTimeSeconds":0,"videoTimeSeconds":0,"terminalOffCadenceSample":false,
            "cameraAnchorM":[0,0,0.32],"cameraPositionM":[5,-7,5],"cameraTargetM":[0,0,0.42],"cameraAndEncodeApiWallSeconds":0.1});
        (capture, row, mission)
    }

    #[test]
    fn paired_frame_map_binds_native_world_geometry_seed_and_both_selected_bodies() {
        let (capture, row, mission) = paired_map_fixture();
        validate_pair_map(&capture, &serde_json::to_vec(&row).unwrap(), &mission, 0).unwrap();
        for pointer in [
            "/nativeRenderSelection/submittedForeignWorldShapes",
            "/nativeRenderSelection/submittedGlobalShapes",
            "/nativeWorld",
            "/trialInitialization/seed",
        ] {
            let mut invalid = row.clone();
            *invalid.pointer_mut(pointer).unwrap() = json!(1);
            assert!(
                validate_pair_map(
                    &capture,
                    &serde_json::to_vec(&invalid).unwrap(),
                    &mission,
                    0
                )
                .is_err(),
                "{pointer}"
            );
        }
        let mut invalid = row;
        invalid["participants"][1]["controllerSha256"] = json!("ef".repeat(32));
        assert!(
            validate_pair_map(
                &capture,
                &serde_json::to_vec(&invalid).unwrap(),
                &mission,
                0
            )
            .is_err()
        );
    }

    #[test]
    fn paired_map_requires_every_recorded_native_boundary_and_rejects_an_older_valid_cue() {
        use crate::{
            Sequence,
            game::{
                IntervalOutcome, PairObservation, PairReportObservation, ParticipantObservation,
            },
        };
        use axionomy::Quantity;
        let (mut capture, initial, mut mission) = paired_map_fixture();
        let body = ParticipantObservation {
            start_position_m: [0., 0., 0.32],
            start_orientation_wxyz: [1., 0., 0., 0.],
            position_m: [0., 0., 0.32],
            orientation_wxyz: [1., 0., 0., 0.],
            linear_velocity_mps: [0.; 3],
            fell: false,
            out_of_bounds: false,
        };
        let mut rows = vec![initial.clone()];
        for sequence in 1..=2 {
            let step = sequence * 10;
            let point = serde_json::from_value(
                json!({"run":format!("run-{:032x}",sequence+1),"step":sequence*4}),
            )
            .unwrap();
            let observation = PairReportObservation {
                physical: PairObservation {
                    invocation: mission.invocation_id,
                    trial: 0,
                    sequence: Sequence(sequence),
                    round: sequence - 1,
                    start_physics_step: step - 10,
                    end_physics_step: step,
                    outcome: IntervalOutcome::Completed,
                    red: body.clone(),
                    blue: body.clone(),
                },
                red_semantic_rate: "tag/rate/observe/red/hold/done".into(),
                blue_semantic_rate: "tag/rate/observe/blue/hold/done".into(),
                separation_m: 0.,
                accepted_point: point,
                red_point: axionomy_studio_api::PointId::from(point).to_string(),
                blue_point: axionomy_studio_api::PointId::from(point).to_string(),
                request_points: vec![],
                red_scored: false,
                blue_scored: false,
            };
            let mut row = initial.clone();
            row["frame"] = json!(sequence);
            row["physicsStep"] = json!(step);
            row["simulationTimeSeconds"] = json!(step as f64 * 0.005);
            row["videoTimeSeconds"] = json!(sequence as f64 / 20.);
            row["acceptedGameEvent"] = json!({"trial_id":"trial-0000","sequence":sequence,"round":sequence-1,
                "observed_physics_step":step,"accepted_point":axionomy_studio_api::PointId::from(point).to_string(),
                "red_semantic_rate":observation.red_semantic_rate,"blue_semantic_rate":observation.blue_semantic_rate,
                "red_scored":false,"blue_scored":false});
            rows.push(row);
            mission.trials[0].observations.push(observation);
        }
        mission.trials[0].completed_physics_steps = Quantity::new(20);
        capture["actualPhysicsSteps"] = json!(20);
        capture["lastCapturedPhysicsStep"] = json!(20);
        capture["frames"] = json!(3);
        capture["encoder"]["frames"] = json!(3);
        let encode = |rows: &[Value]| {
            rows.iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        validate_pair_map(&capture, encode(&rows).as_bytes(), &mission, 0).unwrap();
        for missing in [Value::Null, rows[1]["acceptedGameEvent"].clone()] {
            let mut changed = rows.clone();
            changed[2]["acceptedGameEvent"] = missing;
            assert!(validate_pair_map(&capture, encode(&changed).as_bytes(), &mission, 0).is_err());
        }
        // A zero-work cancellation at the existing boundary does not rewrite its frame.
        let mut zero = mission.trials[0].observations.last().unwrap().clone();
        zero.physical.sequence = Sequence(3);
        zero.physical.start_physics_step = 20;
        zero.physical.outcome = IntervalOutcome::Cancelled;
        mission.trials[0].observations.push(zero);
        validate_pair_map(&capture, encode(&rows).as_bytes(), &mission, 0).unwrap();
        // No footage of a terminal trial may advance while healthy siblings keep stepping.
        let mut later = rows[2].clone();
        later["frame"] = json!(3);
        later["physicsStep"] = json!(30);
        later["simulationTimeSeconds"] = json!(0.15);
        later["videoTimeSeconds"] = json!(0.15);
        rows.push(later);
        capture["actualPhysicsSteps"] = json!(30);
        capture["lastCapturedPhysicsStep"] = json!(30);
        capture["frames"] = json!(4);
        capture["encoder"]["frames"] = json!(4);
        assert!(validate_pair_map(&capture, encode(&rows).as_bytes(), &mission, 0).is_err());
        // A disclosed partial capture may end before a later accepted observation.
        mission.trials[0].observations.pop();
        capture["complete"] = json!(false);
        capture["actualPhysicsSteps"] = json!(20);
        capture["lastCapturedPhysicsStep"] = json!(10);
        capture["frames"] = json!(2);
        capture["encoder"]["frames"] = json!(2);
        validate_pair_map(&capture, encode(&rows[..2]).as_bytes(), &mission, 0).unwrap();
    }

    #[tokio::test]
    async fn known_output_reads_reject_links_directories_and_oversize_files() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"not worker bytes").unwrap();
        std::fs::create_dir(root.path().join("recording")).unwrap();
        symlink(
            outside.path().join("secret"),
            root.path().join("recording/frame"),
        )
        .unwrap();
        assert!(
            read_worker_file(root.path(), "recording/frame", 100)
                .await
                .is_err()
        );
        symlink(outside.path(), root.path().join("redirect")).unwrap();
        assert!(
            read_worker_file(root.path(), "redirect/secret", 100)
                .await
                .is_err()
        );
        assert!(
            read_worker_file(root.path(), "recording", 100)
                .await
                .is_err()
        );
        std::fs::write(root.path().join("recording/big"), b"12345").unwrap();
        assert!(
            read_worker_file(root.path(), "recording/big", 4)
                .await
                .is_err()
        );
        assert_eq!(
            read_worker_file(root.path(), "recording/big", 5)
                .await
                .unwrap(),
            b"12345"
        );
    }

    #[test]
    fn compressed_container_headers_are_not_a_decode_qualification() {
        // Synthetic box headers only, not encoded media or a playable fixture.
        let mut bytes = Vec::new();
        for kind in [b"ftyp", b"moov", b"mdat"] {
            bytes.extend_from_slice(&8_u32.to_be_bytes());
            bytes.extend_from_slice(kind);
        }
        validate_container(&bytes).unwrap();
        bytes.pop();
        assert!(validate_container(&bytes).is_err());
    }

    #[test]
    fn frame_map_checks_actual_clock_terminal_sample_and_counts() {
        // Synthetic telemetry only, not a rendered/encoded video fixture.
        let mut capture = json!({"kind":"same-invocation-native-camera",
            "nativeLiveModelState":true,"visualShapeLoading":true,
            "renderer":"Newton ViewerGL headless EGL","geometryCudaInterop":"ALL",
            "rawPixelHostTransfers":false,"cpuVideoProcessing":false,"offlinePoseReanimation":false,
            "complete":true,"width":1280,"height":720,"fps":20,"physicsDtNs":5_000_000,
            "actualPhysicsSteps":17,"lastCapturedPhysicsStep":17,"frames":3,"encoder":{"frames":3}});
        let frames = [0_u64,10,17].iter().enumerate().map(|(index,step)| {
            json!({"frame":index,"physicsStep":step,"simulationTimeSeconds":*step as f64 * 0.005,
                "videoTimeSeconds":index as f64 / 20.0,"terminalOffCadenceSample":!step.is_multiple_of(10),
                "rootPositionM":[0,0,0.3],"rootOrientationWxyz":[1,0,0,0],
                "cameraPositionM":[1,-1,1],"cameraTargetM":[0,0,0.3],
                "cameraAndEncodeApiWallSeconds":0.01}).to_string()
        }).collect::<Vec<_>>().join("\n");
        validate_map(&capture, frames.as_bytes(), 5_000_000, &[]).unwrap();
        assert!(validate_map(&capture, frames.as_bytes(), 10_000_000, &[]).is_err());
        capture["actualPhysicsSteps"] = json!(20);
        assert!(validate_map(&capture, frames.as_bytes(), 5_000_000, &[]).is_err());
        capture["complete"] = json!(false);
        // A finalized MP4 with capture failure may still expose valid sampled partial work.
        validate_map(&capture, frames.as_bytes(), 5_000_000, &[]).unwrap_err();
        capture["actualPhysicsSteps"] = json!(17);
        validate_map(&capture, frames.as_bytes(), 5_000_000, &[]).unwrap();
        capture["encoder"]["frames"] = json!(4);
        assert!(validate_map(&capture, frames.as_bytes(), 5_000_000, &[]).is_err());
    }
    #[test]
    fn native_episode_fused_decisions_keep_real_25fps_eight_tick_mapping() {
        let capture = json!({"kind":"same-invocation-native-camera","nativeLiveModelState":true,"visualShapeLoading":true,
            "renderer":"Newton ViewerGL headless EGL","geometryCudaInterop":"ALL","rawPixelHostTransfers":false,
            "cpuVideoProcessing":false,"offlinePoseReanimation":false,"complete":true,"width":1280,"height":720,
            "fps":25,"physicsDtNs":5000000,"actualPhysicsSteps":20,"lastCapturedPhysicsStep":20,"frames":4,"encoder":{"frames":4}});
        let frames=[0_u64,8,16,20].iter().enumerate().map(|(i,step)|json!({"frame":i,"physicsStep":step,
            "simulationTimeSeconds":*step as f64*0.005,"videoTimeSeconds":i as f64/25.,"terminalOffCadenceSample":!step.is_multiple_of(8),
            "rootPositionM":[0,0,0.3],"rootOrientationWxyz":[1,0,0,0],"cameraPositionM":[1,-1,1],"cameraTargetM":[0,0,0.3],
            "cameraAndEncodeApiWallSeconds":0.01}).to_string()).collect::<Vec<_>>().join("\n");
        validate_map_cadence(
            &capture,
            frames.as_bytes(),
            5000000,
            &[(20, [0., 0., 0.3])],
            8,
            25,
        )
        .unwrap();
        assert!(validate_map(&capture, frames.as_bytes(), 5000000, &[]).is_err());
        let false_clock = frames.replace("0.04", "0.05");
        assert!(
            validate_map_cadence(&capture, false_clock.as_bytes(), 5000000, &[], 8, 25).is_err()
        );
    }
}
