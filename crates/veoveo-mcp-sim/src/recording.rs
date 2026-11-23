//! Bounded capture of the stopped worker's known output files, never raw pixels.
use crate::{MissionReport, admission::digest, retention};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs::File, path::Path};

pub(crate) const VIDEO: &str = "recorded-video.mp4";
pub(crate) const FRAMES: &str = "recorded-frame-times.jsonl";
pub(crate) const VIDEO_LIMIT: usize = 96 * 1024 * 1024;
pub(crate) const FRAME_LIMIT: usize = 16 * 1024 * 1024;
const EVERY: u64 = 10;
const FPS: u64 = 20;
const MAX_STEPS: u64 = 36_000;

/// The child cannot reach this parent. Atomic copies precede READY and all upload.
pub(crate) async fn freeze(parent: &Path, mission: &MissionReport, stopped: bool) -> Value {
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

async fn freeze_inner(parent: &Path, mission: &MissionReport) -> Result<Value> {
    let root = parent.join("worker");
    let metadata = read_worker_file(&root, "recording/capture.json", 128 * 1024).await?;
    let capture: Value = serde_json::from_slice(&metadata)?;
    let frames = read_worker_file(&root, "recording/frames.jsonl", FRAME_LIMIT).await?;
    validate_map(
        &capture,
        &frames,
        mission.physics_dt_ns,
        &mission.observations,
    )?;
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
    observations: &[crate::mission::ReportObservation],
) -> Result<()> {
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
            && integer(capture, "fps")? == FPS
            && integer(capture, "physicsDtNs")? == physics_dt_ns
            && physics_dt_ns == 5_000_000,
        "native capture timing/dimensions differ"
    );
    let actual = integer(capture, "actualPhysicsSteps")?;
    let known: u64 = observations.iter().map(|o| o.completed_physics_steps).sum();
    ensure!(
        known <= actual && actual <= MAX_STEPS,
        "capture clock contradicts accepted work"
    );
    let lines = std::str::from_utf8(bytes)?.lines().collect::<Vec<_>>();
    ensure!(
        !lines.is_empty() && lines.len() <= (MAX_STEPS / EVERY + 2) as usize,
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
                    && (step == previous + EVERY
                        || (index + 1 == lines.len() && step == actual && step < previous + EVERY)),
                "capture steps are not the native sampling cadence"
            );
        } else {
            ensure!(step == 0, "capture does not start at initial world");
        }
        ensure!(
            row["terminalOffCadenceSample"] == (!step.is_multiple_of(EVERY)),
            "terminal sample flag differs"
        );
        ensure!(
            (number(&row, "simulationTimeSeconds")? - step as f64 * physics_dt_ns as f64 / 1e9)
                .abs()
                < 1e-8
                && (number(&row, "videoTimeSeconds")? - index as f64 / FPS as f64).abs() < 1e-8,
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
                    == actual / EVERY + 1 + u64::from(!actual.is_multiple_of(EVERY)),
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
                .zip(observation.position_m)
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
}
