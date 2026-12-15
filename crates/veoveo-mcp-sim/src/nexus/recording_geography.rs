//! Geographic link eligibility for the selected, caller-admitted recording.
use super::InputDigests;
use crate::api::{
    Digest, RunExecution, RunInspection,
    live::{GeographicAnchor, NEXUS_FRAME, TICKS_PER_SECOND},
    replay::{MAX_RECORDING_BYTES, RECORDING_FORMAT},
};
use serde::{Deserialize, Deserializer as _, de};
use serde_json::{Map, Value};
use std::{fmt, time::Duration};
use tokio::io::AsyncReadExt as _;
use veoveo_mcp_artifact::{
    client::ArtifactClient,
    contract::{ArtifactId, ArtifactRecord, ArtifactState},
};
use veoveo_types::TaskId;

// Four vehicles with at most twelve visual digests each, plus package and setup
// input digests, fit comfortably before the first large field of the writer.
pub(super) const HEADER_LIMIT: u64 = 16 * 1024;

struct Member {
    artifact: ArtifactId,
    run: TaskId,
    length: u64,
    digest: Digest,
}

impl Member {
    fn admitted(report: &RunInspection) -> Option<Self> {
        if report.document["backend"] != "nexus" {
            return None;
        }
        let artifact = report.pose_recording?;
        let run = TaskId::parse(report.document["taskId"].as_str()?).ok()?;
        let recording = &report.document["outputs"]["recording"];
        let length = recording["size"].as_u64()?;
        let digest = serde_json::from_value(recording["sha256"].clone()).ok()?;
        (recording["artifact"].as_str()? == artifact.to_string()
            && (1..=MAX_RECORDING_BYTES as u64).contains(&length))
        .then_some(Self {
            artifact,
            run,
            length,
            digest,
        })
    }

    fn matches_bytes(&self, bytes: &[u8], report: &RunInspection) -> bool {
        bytes.len() as u64 == self.length.min(HEADER_LIMIT)
            && matches_header(bytes, self.run, &report.document)
            && (bytes.len() as u64 != self.length
                || (crate::admission::digest(bytes) == self.digest
                    && crate::runs::parse_nexus_recording(report, bytes).is_ok()))
    }
}

pub(crate) async fn authorized(report: &RunInspection, artifacts: &ArtifactClient) -> bool {
    let candidate = async {
        let member = Member::admitted(report)?;
        let count = member.length.min(HEADER_LIMIT);
        let download = artifacts
            .download(member.artifact)
            .range(0..=count - 1)
            .await
            .ok()?;
        if !matches_member(
            &download.artifact,
            member.artifact,
            member.run,
            member.length,
        ) || download.length.is_some_and(|size| size != count)
        {
            return None;
        }
        let mut bytes = Vec::new();
        download
            .body
            .into_reader()
            .take(count + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        member.matches_bytes(&bytes, report).then_some(())
    };
    matches!(
        tokio::time::timeout(Duration::from_secs(5), candidate).await,
        Ok(Some(()))
    )
}

fn matches_member(record: &ArtifactRecord, artifact: ArtifactId, run: TaskId, length: u64) -> bool {
    let run = run.to_string();
    let metadata = record.metadata.as_object();
    record.artifact_id == artifact
        && record.state == ArtifactState::Available
        && record.media_type.as_str() == "application/json"
        && record
            .size
            .as_ref()
            .is_some_and(|size| size.bytes() == length)
        && record
            .provenance
            .acting_server
            .as_ref()
            .is_some_and(|server| server.as_str() == "sim")
        && record
            .provenance
            .task
            .as_ref()
            .is_none_or(|task| task.as_str() == run)
        && metadata.get("kind").and_then(Value::as_str) == Some("simulation")
        && metadata.get("product").and_then(Value::as_str) == Some("recording")
        && metadata.get("taskId").and_then(Value::as_str) == Some(run.as_str())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Header {
    format: String,
    frame: String,
    invocation: TaskId,
    execution: Option<RunExecution>,
    ticks_per_second: u32,
    input_digests: InputDigests,
    geographic_anchor: GeographicAnchor,
}

struct ReadHeader<'a>(&'a mut Option<Header>);

impl<'de> de::Visitor<'de> for ReadHeader<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the header of a Nexus recording")
    }

    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut fields = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "format" | "frame" | "invocation" | "execution" | "ticksPerSecond"
                | "inputDigests" | "geographicAnchor" => {
                    if fields.insert(key, map.next_value()?).is_some() {
                        return Err(de::Error::custom("duplicate recording header field"));
                    }
                }
                // Large fields follow the header in the retained writer. Their contents
                // are checked by the viewer's independent full recording read.
                "ground" | "routeAncestors" | "continuationId" | "nativeEconomy" | "vehicles" => {
                    *self.0 = serde_json::from_value(Value::Object(fields)).ok();
                    return Err(de::Error::custom("end of recording header"));
                }
                _ => return Err(de::Error::custom("unexpected recording header field")),
            }
        }
        Ok(())
    }
}

pub(super) fn matches_header(bytes: &[u8], run: TaskId, report: &Value) -> bool {
    let mut header = None;
    let _ = serde_json::Deserializer::from_slice(bytes).deserialize_map(ReadHeader(&mut header));
    header.is_some_and(|header| {
        header.format == RECORDING_FORMAT
            && header.frame == NEXUS_FRAME
            && header.invocation == run
            && header.ticks_per_second == TICKS_PER_SECOND
            && header.geographic_anchor.valid()
            && serde_json::from_value(report["execution"].clone()).ok() == Some(header.execution)
            && serde_json::from_value(report["inputDigests"].clone()).ok()
                == Some(header.input_digests)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refused_and_unbound_members_cannot_be_probed_and_a_short_invalid_recording_is_refused() {
        let run = TaskId::new();
        let artifact = ArtifactId::new();
        let digest = crate::admission::digest(b"scenario");
        let input = json!({"scenario":digest,"vehicles":[],"setupData":[]});
        // Empty vehicle and measurement arrays are invalid in a complete Replay.
        let bytes = format!(
            concat!(
                "{{\"format\":\"{}\",\"frame\":\"{}\",\"invocation\":\"{}\",",
                "\"ticksPerSecond\":60,\"inputDigests\":{},",
                "\"geographicAnchor\":{{\"latitude\":0,\"longitude\":0,\"ellipsoidHeightM\":0}},",
                "\"vehicles\":[],\"frames\":[],\"deliveries\":[],\"reroutes\":[]}}"
            ),
            RECORDING_FORMAT, NEXUS_FRAME, run, input
        )
        .into_bytes();
        let mut report = RunInspection {
            report: ArtifactId::new(),
            name: "test".into(),
            created_at: String::new(),
            sha256: digest,
            document: json!({"backend":"nexus","taskId":run,"inputDigests":input,
                "outputs":{"recording":{"artifact":artifact,"size":bytes.len(),"sha256":crate::admission::digest(&bytes)}}}),
            replay_arguments: None,
            pose_recording: None,
            review_uri: None,
            recording_geographic: false,
            task_input_reuse: None,
        };
        assert!(Member::admitted(&report).is_none());
        report.pose_recording = Some(ArtifactId::new());
        assert!(Member::admitted(&report).is_none());
        report.pose_recording = Some(artifact);
        let member = Member::admitted(&report).unwrap();
        assert!(matches_header(&bytes, run, &report.document));
        assert!(!member.matches_bytes(&bytes, &report));
        let provenance = |product| {
            serde_json::from_value(json!({
            "artifactId":artifact,"name":"recording.json","mediaType":"application/json","size":bytes.len(),
            "owner":"side@example.com","labels":[],"releaseState":"private","state":"available",
            "provenance":{"caller":"side@example.com","actingServer":"sim","task":run},
            "metadata":{"kind":"simulation","product":product,"taskId":run},"createdAt":"2026-01-01T00:00:00Z"
        })).unwrap()
        };
        assert!(matches_member(
            &provenance("recording"),
            artifact,
            run,
            bytes.len() as u64
        ));
        assert!(!matches_member(
            &provenance("report"),
            artifact,
            run,
            bytes.len() as u64
        ));
        assert!(!matches_member(
            &provenance("recording"),
            artifact,
            run,
            bytes.len() as u64 + 1
        ));
    }
}
