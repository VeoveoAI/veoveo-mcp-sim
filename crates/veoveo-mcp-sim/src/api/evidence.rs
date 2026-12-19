//! Caller-authorized native evidence for retained world executions.
use super::{
    Digest, EventOrigins, GitRevision, NativeSourceReceipt, ObservationEventOrigin,
    ObservationMeaning, Revision, RunExecution, SimProvider, live::LiveAddresses,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use veoveo_hub_sdk::{
    ontology::{OntologyDescription, OntologyRelationships},
    rhai::Profile,
};
use veoveo_mcp_artifact::contract::ArtifactId;
use veoveo_types::{ResourceRouteError, Sha384Digest, TaskId};

#[veoveo_types::resource_address(routes(LiveAddresses), schema = derived, wire, parse = borrowed, display)]
pub enum EvidenceResource {
    #[resource(template = "sim://runs/{run}/evidence")]
    Evidence(#[resource(variable = "run",error = |_| ResourceRouteError::Field)] TaskId),
    #[resource(template = "sim://runs/{run}/evidence/description")]
    EvidenceDescription(#[resource(variable = "run",error = |_| ResourceRouteError::Field)] TaskId),
    #[resource(template = "sim://runs/{run}/events/{+point}")]
    Event {
        #[resource(variable = "run",error = |_| ResourceRouteError::Field)]
        run: TaskId,
        #[resource(variable = "point",tail,codec = PointTailCodec,error = |_| ResourceRouteError::Field)]
        point: String,
    },
    #[resource(template = "sim://descriptions/runs/{run}/events/{+point}")]
    EventDescription {
        #[resource(variable = "run",error = |_| ResourceRouteError::Field)]
        run: TaskId,
        #[resource(variable = "point",tail,codec = PointTailCodec,error = |_| ResourceRouteError::Field)]
        point: String,
    },
}

#[doc(hidden)]
pub struct PointCodec;
impl veoveo_types::ResourceFieldCodec<String> for PointCodec {
    type Error = &'static str;
    fn parse(value: &str) -> Result<String, Self::Error> {
        let (run, step) = value.split_once(':').ok_or("invalid native point")?;
        let run = run.strip_prefix("run-").ok_or("invalid native point")?;
        if run.len() != 32
            || !run
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            || step
                .parse::<u64>()
                .ok()
                .is_none_or(|n| n.to_string() != step)
        {
            return Err("invalid native point");
        }
        Ok(value.into())
    }
    fn text(value: &String) -> std::borrow::Cow<'_, str> {
        value.as_str().into()
    }
}

// In the URI template use reserved expansion for the point's literal colon.
// The native point still occupies exactly one path segment.
struct PointTailCodec;

impl veoveo_types::ResourceTailCodec<String> for PointTailCodec {
    type Error = &'static str;
    fn parse(segments: &[std::borrow::Cow<'_, str>]) -> Result<String, Self::Error> {
        let [point] = segments else {
            return Err("invalid native point");
        };
        <PointCodec as veoveo_types::ResourceFieldCodec<String>>::parse(point.as_ref())
    }
    fn segments(value: &String) -> Vec<std::borrow::Cow<'_, str>> {
        vec![value.as_str().into()]
    }
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider=SimProvider,address_type=EvidenceResource,content=RunEvidence,
    template="sim://runs/{run}/evidence",address=EvidenceResource::Evidence(self.run),
    parse=|address|match address{EvidenceResource::Evidence(run)=>Some(Self{run:*run}),_=>None})]
pub struct ReadRunEvidence {
    pub run: TaskId,
}
#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider=SimProvider,address_type=EvidenceResource,content=OntologyDescription,
    template="sim://runs/{run}/evidence/description",address=EvidenceResource::EvidenceDescription(self.run),
    parse=|address|match address{EvidenceResource::EvidenceDescription(run)=>Some(Self{run:*run}),_=>None})]
pub struct ReadEvidenceDescription {
    pub run: TaskId,
}
#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider=SimProvider,address_type=EvidenceResource,content=ObservationEvidence,
    template="sim://runs/{run}/events/{+point}",address=EvidenceResource::Event{run:self.run,point:self.point.clone()},
    parse=|address|match address{EvidenceResource::Event{run,point}=>Some(Self{run:*run,point:point.clone()}),_=>None})]
pub struct ReadObservationEvidence {
    pub run: TaskId,
    pub point: String,
}
#[derive(Clone, Debug)]
#[veoveo_hub_sdk::resource_read(provider=SimProvider,address_type=EvidenceResource,content=OntologyDescription,
    template="sim://descriptions/runs/{run}/events/{+point}",address=EvidenceResource::EventDescription{run:self.run,point:self.point.clone()},
    parse=|address|match address{EvidenceResource::EventDescription{run,point}=>Some(Self{run:*run,point:point.clone()}),_=>None})]
pub struct ReadObservationDescription {
    pub run: TaskId,
    pub point: String,
}

#[derive(Clone, Debug)]
#[veoveo_hub_sdk::collection_tool(provider=SimProvider,collection=OntologyRelationships,name="run_relationships")]
pub struct RunRelationships;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemberReceipt {
    pub artifact: ArtifactId,
    pub sha256: Digest,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryMember {
    pub task: TaskId,
    pub report: MemberReceipt,
    pub snapshot: MemberReceipt,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputSource {
    pub sha256: Digest,
    pub source: Option<NativeSourceReceipt>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelSource {
    pub entity: String,
    pub input: InputSource,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VisualSource {
    pub entity: String,
    pub link: String,
    pub input: InputSource,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptInstrument {
    pub engine_revision: String,
    pub profile: Profile,
    #[schemars(with = "String")]
    pub interface_digest: Sha384Digest,
    #[schemars(with = "String")]
    pub source_digest: Sha384Digest,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceInputs {
    pub scenario: InputSource,
    #[schemars(with = "String")]
    pub script_digest: Sha384Digest,
    pub script: ScriptInstrument,
    pub modules: BTreeMap<String, NativeSourceReceipt>,
    pub setup: Vec<InputSource>,
    pub models: Vec<ModelSource>,
    pub visuals: Vec<VisualSource>,
    pub ground_sha256: Option<Digest>,
    pub world: BTreeMap<String, NativeSourceReceipt>,
    pub economy: InputSource,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceFork {
    pub parent_task: TaskId,
    pub point: String,
    pub tick: u32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceLimit {
    MissingServerSourceRevision,
    MissingContinuationFingerprint,
    MissingPackageVersion,
    MissingNativeSource,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunEvidence {
    pub run: TaskId,
    pub report: MemberReceipt,
    pub recording: MemberReceipt,
    pub snapshot: MemberReceipt,
    pub history_members: Vec<HistoryMember>,
    pub history: EventOrigins,
    pub point: String,
    pub last_tick: u32,
    pub fork: Option<EvidenceFork>,
    pub rerun_predecessor: Option<HistoryPredecessor>,
    pub execution: RunExecution,
    pub sim_package_version: Option<String>,
    /// Native Lore revision of the executable that produced the report.
    #[serde(deserialize_with = "deserialize_server_source_revision")]
    pub server_source_revision: Option<Revision>,
    pub axionomy_revision: GitRevision,
    pub continuation_id: Option<Digest>,
    pub inputs: EvidenceInputs,
    pub limits: Vec<EvidenceLimit>,
}
fn deserialize_server_source_revision<'de, D>(deserializer: D) -> Result<Option<Revision>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Revision>::deserialize(deserializer)?
        .map(Revision::require_nonzero)
        .transpose()
        .map_err(serde::de::Error::custom)
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryPredecessor {
    pub task: TaskId,
    pub report: MemberReceipt,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationEvidence {
    pub origin: ObservationEventOrigin,
    pub meaning: ObservationMeaning,
    pub definition_source: NativeSourceReceipt,
    pub entity: String,
    pub tick: u32,
    /// The actual exchange receipt checked against the native snapshot.
    pub receipt: serde_json::Value,
    pub member: HistoryMember,
}

#[cfg(test)]
mod tests {
    use super::*;
    use veoveo_types::{ResourceAddress as _, ResourceFieldCodec as _};

    #[test]
    fn exact_event_point_addresses_are_canonical_and_bounded() {
        let run = TaskId::new();
        let point = format!("run-{}:{}", "ab".repeat(16), u64::MAX);
        assert_eq!(PointCodec::parse(&point).unwrap(), point);
        for (address, expected) in [
            (
                EvidenceResource::Event {
                    run,
                    point: point.clone(),
                },
                format!("sim://runs/{run}/events/{point}"),
            ),
            (
                EvidenceResource::EventDescription {
                    run,
                    point: point.clone(),
                },
                format!("sim://descriptions/runs/{run}/events/{point}"),
            ),
        ] {
            let uri = address.to_uri().unwrap();
            assert_eq!(uri.as_str(), expected);
            assert_eq!(
                EvidenceResource::parse(uri.as_str())
                    .unwrap()
                    .to_uri()
                    .unwrap(),
                uri
            );
            let prefix = expected.strip_suffix(&point).unwrap();
            for invalid in [
                prefix.trim_end_matches('/').to_owned(),
                prefix.to_owned(),
                format!("{prefix}{point}/extra"),
                format!("{prefix}{point}%2Fextra"),
                format!("{prefix}{}", point.replace(':', "%3A")),
                format!("{prefix}{}", point.replace(':', "%3a")),
                format!("{prefix}{}", point.replace(':', ":0")),
                format!("{prefix}{point}?extra=1"),
                format!("{prefix}{point}#fragment"),
                expected.replacen("sim://", "artifact://", 1),
                expected.replacen("sim://", "sim://other/", 1),
            ] {
                assert!(EvidenceResource::parse(&invalid).is_err(), "{invalid}");
            }
        }
        assert!(
            EvidenceResource::parse(&format!("sim://runs/{run}/events/{point}/description"))
                .is_err()
        );
        for step in ["01", "+1", "18446744073709551616", "-1", "0/1", "1?foo"] {
            assert!(PointCodec::parse(&format!("run-{}:{step}", "ab".repeat(16))).is_err());
        }
        assert!(PointCodec::parse(&point.to_uppercase()).is_err());
    }

    #[test]
    fn reporter_revision_wire_rejects_invalid_and_zero_source() {
        #[derive(Deserialize)]
        struct Reporter {
            #[serde(deserialize_with = "deserialize_server_source_revision")]
            revision: Option<Revision>,
        }
        let value = "ab".repeat(32);
        let reporter: Reporter =
            serde_json::from_value(serde_json::json!({"revision": value})).unwrap();
        assert_eq!(reporter.revision.unwrap().as_str(), value);
        let absent: Reporter =
            serde_json::from_value(serde_json::json!({"revision": null})).unwrap();
        assert!(absent.revision.is_none());
        for invalid in [
            serde_json::json!("0".repeat(64)),
            serde_json::json!("ab".repeat(20)),
            serde_json::json!(false),
        ] {
            assert!(
                serde_json::from_value::<Reporter>(serde_json::json!({"revision": invalid}))
                    .is_err()
            );
        }
        assert!(serde_json::from_value::<Reporter>(serde_json::json!({})).is_err());
    }

    #[test]
    fn model_slots_preserve_an_explicit_missing_native_source() {
        let model = ModelSource {
            entity: "rover".into(),
            input: InputSource {
                sha256: "ab".repeat(32).try_into().unwrap(),
                source: None,
            },
        };
        let bytes = serde_json::to_vec(&model).unwrap();
        let parsed: ModelSource = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed.entity, model.entity);
        assert_eq!(parsed.input.sha256, model.input.sha256);
        assert!(parsed.input.source.is_none());
        assert_eq!(serde_json::to_vec(&parsed).unwrap(), bytes);
    }
}
