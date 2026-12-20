//! Fresh native evidence and semantic relationships. No execution or graph store.
use super::{
    AdmittedNexus,
    live::{LiveRoutes, SIMULATION_RUN_TYPE},
};
use crate::{
    api::{Digest, InspectTimelineRequest, NativeSourceReceipt, evidence::*, live::StatusResource},
    history::{
        EvidenceFailure,
        nexus::origins::{self, HistoryProof},
    },
    relationships::ParentRun,
};
use anyhow::{Context as _, ensure};
use rmcp::{ErrorData, RoleServer, service::RequestContext};
use std::{collections::BTreeSet, time::Duration};
use veoveo_hub_sdk::{
    definition::CollectionRequest,
    hosting::{ClientContext as _, hub_identity},
    hub::HubCallSelection,
    ontology::{
        OntologyDescription, OntologyRelationships, RelatedNode, RelationshipPage, Statement,
        VocabularyIri,
    },
};
use veoveo_mcp_artifact::{
    client::ArtifactClient,
    contract::{ArtifactId, ArtifactResource},
};
use veoveo_mcp_repo::contract::{ReadRepositoryRevision, RepoResource, RepositoryId, Revision};
use veoveo_types::{Collection, LiveKeyset, Pager, ResourceAddress as _, ResourceUri, TaskId};

type Context = RequestContext<RoleServer>;
fn unavailable() -> ErrorData {
    EvidenceFailure::Unavailable.rpc()
}
fn invalid() -> ErrorData {
    ErrorData::invalid_params("invalid or expired evidence selection", None)
}
fn iri(value: &str) -> VocabularyIri {
    VocabularyIri::new(value).expect("declared evidence vocabulary")
}
const ACTIVITY: &str = "http://www.w3.org/ns/prov#Activity";
const ENTITY: &str = "http://www.w3.org/ns/prov#Entity";
const ORIGINATED: &str = "https://veoveo.ai/vocab/originatedIn";
const APPEARS: &str = "https://veoveo.ai/vocab/appearsIn";
const SUBJECT: &str = "http://purl.org/dc/terms/subject";
const REFERENCES: &str = "http://purl.org/dc/terms/references";

fn node(id: ResourceUri, types: Vec<VocabularyIri>) -> RelatedNode {
    RelatedNode {
        id,
        types,
        referenced_by: vec![],
    }
}
fn run_node(run: TaskId) -> RelatedNode {
    node(
        StatusResource::Run(run)
            .to_uri()
            .expect("native run address"),
        vec![iri(ACTIVITY), iri(SIMULATION_RUN_TYPE)],
    )
}
fn member_node(artifact: ArtifactId) -> RelatedNode {
    node(
        ArtifactResource::Artifact(artifact)
            .to_uri()
            .expect("native artifact address"),
        vec![iri(ENTITY)],
    )
}
fn event_node(run: TaskId, point: &str, event_type: &VocabularyIri) -> RelatedNode {
    node(
        EvidenceResource::Event {
            run,
            point: point.into(),
        }
        .to_uri()
        .expect("verified native point"),
        vec![event_type.clone()],
    )
}
fn statement(subject: &RelatedNode, predicate: &str, object: RelatedNode) -> Statement {
    Statement {
        subject: subject.clone(),
        predicate: iri(predicate),
        object,
        citations: vec![],
    }
}
fn describe(subject: RelatedNode, statements: Vec<Statement>) -> OntologyDescription {
    let mut description = OntologyDescription {
        id: subject.id,
        types: subject.types,
        direct: Default::default(),
        reverse: Default::default(),
    };
    for edge in statements {
        description
            .direct
            .entry(edge.predicate)
            .or_default()
            .push(edge.object);
    }
    description
}
fn input_source(sha256: &Digest, source: Option<&NativeSourceReceipt>) -> InputSource {
    InputSource {
        sha256: sha256.clone(),
        source: source.cloned(),
    }
}
fn inputs(admitted: &AdmittedNexus) -> anyhow::Result<EvidenceInputs> {
    admitted.check_interpretation()?;
    let input = &admitted.input;
    let script = &admitted.script;
    let receipt = &script.script;
    Ok(EvidenceInputs {
        scenario: input_source(&input.scenario, script.scenario.as_ref()),
        script_digest: input.script.clone(),
        script: ScriptInstrument {
            engine_revision: receipt.engine_revision.clone(),
            profile: receipt.profile.clone(),
            interface_digest: receipt.interface_digest.clone(),
            source_digest: receipt.source_digest.clone(),
        },
        modules: script.modules.clone(),
        setup: input
            .setup_data
            .iter()
            .zip(&script.setup)
            .map(|(sha, source)| input_source(sha, source.as_ref()))
            .collect(),
        models: input
            .vehicles
            .iter()
            .zip(&script.models)
            .map(|(sha, model)| ModelSource {
                entity: model.entity.clone(),
                input: input_source(sha, model.source.as_ref()),
            })
            .collect(),
        visuals: input
            .visuals
            .iter()
            .zip(&script.visuals)
            .map(|(sha, visual)| VisualSource {
                entity: visual.entity.clone(),
                link: visual.link.clone(),
                input: input_source(sha, visual.source.as_ref()),
            })
            .collect(),
        ground_sha256: input.ground.clone(),
        world: admitted
            .world
            .scope_receipts()
            .map(|(scope, receipt)| (scope.as_str().into(), receipt.clone()))
            .collect(),
        economy: input_source(
            input.setup_data.last().context("missing economy")?,
            Some(&admitted.world.economy),
        ),
    })
}

impl LiveRoutes {
    async fn native_proof(
        &self,
        run: TaskId,
        point: Option<String>,
        hub: &url::Url,
        artifacts: &ArtifactClient,
        context: &Context,
    ) -> Result<HistoryProof, ErrorData> {
        let task = self
            .authorize_run(run, context)
            .await
            .map_err(|error| EvidenceFailure::protocol(&error).rpc())?;
        let (report, _) = self
            .evidence_report_candidate(&task, context)
            .await
            .map_err(|error| EvidenceFailure::protocol(&error).rpc())?;
        let report = report.ok_or_else(unavailable)?;
        let proof = origins::inspect_proof(
            InspectTimelineRequest {
                report,
                trial: None,
                point,
                include_event_origins: true,
            },
            context,
            artifacts,
            self,
            hub,
        )
        .await
        .map_err(EvidenceFailure::rpc)?;
        if proof
            .members
            .first()
            .is_none_or(|member| member.task != run || member.report.artifact != report)
        {
            return Err(unavailable());
        }
        Ok(proof)
    }

    pub(crate) async fn read_evidence(
        &self,
        run: TaskId,
        hub: &url::Url,
        http: reqwest::Client,
        context: &Context,
    ) -> Result<RunEvidence, ErrorData> {
        tokio::time::timeout(Duration::from_secs(120), async {
            let artifacts = ArtifactClient::new(
                context
                    .client()
                    .map_err(|error| EvidenceFailure::protocol(&error).rpc())?,
                http,
            );
            let proof = self
                .native_proof(run, None, hub, &artifacts, context)
                .await?;
            if let Some(failure) = proof.recording_failure {
                return Err(failure.rpc());
            }
            let bytes = crate::runs::read_nexus_recording(&proof.report, &artifacts)
                .await
                .map_err(|error| EvidenceFailure::checked(&error).rpc())?;
            let recording = MemberReceipt {
                artifact: proof.report.pose_recording.ok_or_else(unavailable)?,
                sha256: crate::admission::digest(&bytes),
                bytes: bytes.len() as u64,
            };
            let report = proof.report.clone();
            let replay = tokio::task::spawn_blocking(move || {
                crate::runs::parse_nexus_recording(&report, &bytes)
            })
            .await
            .map_err(|_| EvidenceFailure::Indeterminate.rpc())?
            .map_err(|error| EvidenceFailure::checked(&error).rpc())?;
            let rerun_predecessor = if proof.admitted.fork.is_none() {
                if let Some(parent) = &proof.admitted.parent_report {
                    tokio::time::timeout(
                        Duration::from_secs(5),
                        self.rerun_predecessor(parent, &artifacts, context),
                    )
                    .await
                    .ok()
                    .flatten()
                } else {
                    None
                }
            } else {
                None
            };
            let evidence = project_evidence(&proof, recording, &replay, rerun_predecessor)
                .map_err(|_| unavailable())?;
            // Re-admit the private closure and candidate after the potentially large recording.
            proof
                .admitted
                .reauthorize_interpretation(
                    hub.clone(),
                    context
                        .client()
                        .map_err(|error| EvidenceFailure::protocol(&error).rpc())?,
                )
                .await
                .map_err(|error| EvidenceFailure::checked(&error).rpc())?;
            let task = self
                .authorize_run(run, context)
                .await
                .map_err(|error| EvidenceFailure::protocol(&error).rpc())?;
            let (candidate, _) = self
                .evidence_report_candidate(&task, context)
                .await
                .map_err(|error| EvidenceFailure::protocol(&error).rpc())?;
            if candidate != Some(evidence.report.artifact) {
                return Err(unavailable());
            }
            Ok(evidence)
        })
        .await
        .map_err(|_| EvidenceFailure::Indeterminate.rpc())?
    }

    async fn rerun_predecessor(
        &self,
        parent: &ParentRun,
        artifacts: &ArtifactClient,
        context: &Context,
    ) -> Option<HistoryPredecessor> {
        let read = crate::runs::inspect_history_report_receipt(parent.artifact, artifacts)
            .await
            .ok()?;
        let report = read.inspection;
        if report.sha256 != parent.sha256 || report.document["backend"] != "nexus" {
            return None;
        }
        let run = TaskId::parse(report.document["taskId"].as_str()?).ok()?;
        let task = self.authorize_run(run, context).await.ok()?;
        let (candidate, _) = self.terminal_report_candidate(&task, context).await.ok()?;
        let admitted: super::Admitted = serde_json::from_value(task.request).ok()?;
        if candidate != Some(report.report)
            || !admitted.nexus.matches_report(&report.document).ok()?
        {
            return None;
        }
        Some(HistoryPredecessor {
            task: run,
            report: MemberReceipt {
                artifact: report.report,
                sha256: report.sha256,
                bytes: read.bytes,
            },
        })
    }

    pub(crate) async fn read_event(
        &self,
        run: TaskId,
        point: String,
        hub: &url::Url,
        http: reqwest::Client,
        context: &Context,
    ) -> Result<ObservationEvidence, ErrorData> {
        let artifacts = ArtifactClient::new(
            context
                .client()
                .map_err(|error| EvidenceFailure::protocol(&error).rpc())?,
            http,
        );
        let proof = self
            .native_proof(run, Some(point.clone()), hub, &artifacts, context)
            .await?;
        observation(proof, &point, run).map_err(|_| unavailable())
    }
}

fn report_source_revision(
    document: &serde_json::Value,
) -> anyhow::Result<Option<crate::api::Revision>> {
    let revision: Option<crate::api::Revision> =
        serde_json::from_value(document["executables"]["serverSourceRevision"].clone())?;
    revision
        .map(crate::api::Revision::require_nonzero)
        .transpose()
        .map_err(anyhow::Error::msg)
}

pub(super) fn project_evidence(
    proof: &HistoryProof,
    recording: MemberReceipt,
    replay: &crate::api::replay::Replay,
    rerun_predecessor: Option<HistoryPredecessor>,
) -> anyhow::Result<RunEvidence> {
    let continuation_id: Option<Digest> =
        serde_json::from_value(proof.report.document["executables"]["nexusContinuation"].clone())?;
    ensure!(
        proof.admitted.matches_models(replay)
            && replay.execution == Some(proof.admitted.request.execution)
            && replay.continuation_id == continuation_id,
        "recording interpretation differs"
    );
    let member = proof.members.first().context("missing retained member")?;
    let history = proof
        .timeline
        .event_origins
        .as_ref()
        .context("missing verified history")?;
    ensure!(
        history.history_task == member.task && history.history_task == replay.invocation,
        "recording task differs"
    );
    let inputs = inputs(&proof.admitted)?;
    let sim_package_version: Option<String> =
        serde_json::from_value(proof.report.document["executables"]["simPackageVersion"].clone())?;
    let server_source_revision = report_source_revision(&proof.report.document)?;
    let mut limits = Vec::new();
    if server_source_revision.is_none() {
        limits.push(EvidenceLimit::MissingServerSourceRevision);
    }
    if continuation_id.is_none() {
        limits.push(EvidenceLimit::MissingContinuationFingerprint);
    }
    if sim_package_version.is_none() {
        limits.push(EvidenceLimit::MissingPackageVersion);
    }
    if inputs.scenario.source.is_none()
        || inputs.setup.iter().any(|slot| slot.source.is_none())
        || inputs.models.iter().any(|slot| slot.input.source.is_none())
        || inputs
            .visuals
            .iter()
            .any(|slot| slot.input.source.is_none())
    {
        limits.push(EvidenceLimit::MissingNativeSource);
    }
    let evidence = RunEvidence {
        run: member.task,
        report: member.report.clone(),
        snapshot: member.snapshot.clone(),
        recording,
        history: history.clone(),
        history_members: proof.members.clone(),
        point: proof.timeline.recorded_point.clone(),
        last_tick: replay.last_tick(),
        fork: proof.admitted.fork.as_ref().map(|fork| EvidenceFork {
            parent_task: fork.parent_task,
            point: fork.point.clone(),
            tick: fork.tick,
        }),
        rerun_predecessor,
        execution: proof.admitted.request.execution,
        sim_package_version,
        server_source_revision,
        axionomy_revision: serde_json::from_value(
            proof.report.document["executables"]["axionomyRevision"].clone(),
        )?,
        continuation_id,
        inputs,
        limits,
    };
    ensure!(
        [
            evidence.report.artifact,
            evidence.snapshot.artifact,
            evidence.recording.artifact
        ]
        .into_iter()
        .collect::<BTreeSet<_>>()
        .len()
            == 3,
        "duplicate output member"
    );
    Ok(evidence)
}

pub(super) fn observation(
    proof: HistoryProof,
    point: &str,
    run: TaskId,
) -> anyhow::Result<ObservationEvidence> {
    let history = proof
        .timeline
        .event_origins
        .context("missing event origins")?;
    ensure!(
        history.history_task == run && proof.timeline.point == point,
        "event selection differs"
    );
    let origin = history
        .events
        .into_iter()
        .find(|event| event.point == point && event.origin_task == run)
        .context("event is not native to this run")?;
    let cue = proof
        .timeline
        .nexus_observations
        .as_ref()
        .and_then(|observations| observations.iter().find(|cue| cue.point == point))
        .context("missing verified cue")?;
    let receipt =
        crate::history::nexus::observation_receipt(&proof.report, point, &cue.entity, cue.tick)?;
    Ok(ObservationEvidence {
        origin,
        meaning: history.meaning,
        definition_source: history.definition_source,
        entity: cue.entity.clone(),
        tick: cue.tick,
        receipt,
        member: proof
            .members
            .into_iter()
            .next()
            .context("missing native member")?,
    })
}

fn evidence_edges(evidence: &RunEvidence) -> (RelatedNode, Vec<Statement>) {
    let subject = node(
        EvidenceResource::Evidence(evidence.run)
            .to_uri()
            .expect("native evidence address"),
        vec![iri(ENTITY)],
    );
    let mut edges = vec![statement(&subject, SUBJECT, run_node(evidence.run))];
    for product in [&evidence.report, &evidence.recording, &evidence.snapshot] {
        edges.push(statement(
            &subject,
            REFERENCES,
            member_node(product.artifact),
        ));
    }
    for origin in &evidence.history.events {
        edges.push(statement(
            &subject,
            REFERENCES,
            event_node(
                origin.origin_task,
                &origin.point,
                &evidence.history.meaning.event_type,
            ),
        ));
    }
    (subject, edges)
}
pub(crate) fn evidence_description(evidence: &RunEvidence) -> OntologyDescription {
    let (subject, edges) = evidence_edges(evidence);
    describe(subject, edges)
}
fn event_edges(event: &ObservationEvidence) -> (RelatedNode, Vec<Statement>) {
    let subject = event_node(
        event.origin.origin_task,
        &event.origin.point,
        &event.meaning.event_type,
    );
    let run = run_node(event.origin.origin_task);
    let edges = vec![
        statement(&subject, ORIGINATED, run.clone()),
        statement(&subject, APPEARS, run),
    ];
    (subject, edges)
}
pub(crate) fn event_description(event: &ObservationEvidence) -> OntologyDescription {
    let (subject, edges) = event_edges(event);
    describe(subject, edges)
}

pub(super) fn run_edges(evidence: &RunEvidence) -> Vec<Statement> {
    let run = run_node(evidence.run);
    let mut edges = vec![];
    for event in &evidence.history.events {
        let subject = event_node(
            event.origin_task,
            &event.point,
            &evidence.history.meaning.event_type,
        );
        edges.push(statement(&subject, APPEARS, run.clone()));
        if event.origin_task == evidence.run {
            edges.push(statement(&subject, ORIGINATED, run.clone()));
        }
    }
    if let Some(fork) = &evidence.fork {
        edges.push(statement(
            &run,
            "http://www.w3.org/ns/prov#wasInformedBy",
            run_node(fork.parent_task),
        ));
    }
    for product in [&evidence.report, &evidence.recording, &evidence.snapshot] {
        edges.push(statement(
            &run,
            "http://www.w3.org/ns/prov#generated",
            member_node(product.artifact),
        ));
    }
    edges
}

fn source_receipts(inputs: &EvidenceInputs) -> impl Iterator<Item = &NativeSourceReceipt> {
    inputs
        .scenario
        .source
        .iter()
        .chain(inputs.modules.values())
        .chain(
            inputs
                .setup
                .iter()
                .filter_map(|input| input.source.as_ref()),
        )
        .chain(
            inputs
                .models
                .iter()
                .filter_map(|model| model.input.source.as_ref()),
        )
        .chain(
            inputs
                .visuals
                .iter()
                .filter_map(|visual| visual.input.source.as_ref()),
        )
        .chain(inputs.world.values())
        .chain(inputs.economy.source.iter())
}
async fn revision_edges(evidence: &RunEvidence, context: &Context) -> Vec<Statement> {
    let Ok(client) = context.client() else {
        return vec![];
    };
    let mut keys = BTreeSet::new();
    for receipt in source_receipts(&evidence.inputs) {
        for identity in [&receipt.logical, &receipt.contributor] {
            keys.insert((identity.repository.as_str(), identity.revision.as_str()));
        }
    }
    // Optional owner lookups have one shared allowance; no inventory scan.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut edges = vec![];
    let run = run_node(evidence.run);
    for (repository, revision) in keys.into_iter().take(64) {
        let (Ok(repository), Ok(revision)) =
            (RepositoryId::parse(repository), Revision::parse(revision))
        else {
            continue;
        };
        let call = client.read(ReadRepositoryRevision {
            repository: repository.clone(),
            revision: revision.clone(),
        });
        let Ok(result) = tokio::time::timeout_at(deadline, async { call.await }).await else {
            break;
        };
        let Ok(summary) = result else {
            continue;
        };
        if summary.repository == repository && summary.revision == revision {
            let uri = RepoResource::RepositoryRevision {
                repository,
                revision,
            }
            .to_uri()
            .expect("native revision address");
            edges.push(statement(
                &run,
                "http://www.w3.org/ns/prov#used",
                node(uri, vec![veoveo_mcp_repo::contract::revision_type()]),
            ));
        }
    }
    edges
}

pub(crate) async fn relationships(
    live: &LiveRoutes,
    selection: CollectionRequest<OntologyRelationships>,
    hub: &url::Url,
    http: reqwest::Client,
    context: &Context,
) -> Result<RelationshipPage, ErrorData> {
    let filters = selection.filters();
    let subject = filters.subject.as_str();
    let mut edges;
    let stamp;
    if let Ok(StatusResource::Run(run)) = StatusResource::parse(subject) {
        if run_node(run).id != filters.subject {
            return Err(invalid());
        }
        let evidence = live.read_evidence(run, hub, http, context).await?;
        edges = run_edges(&evidence);
        edges.extend(revision_edges(&evidence, context).await);
        stamp = serde_json::to_vec(&evidence);
    } else {
        match EvidenceResource::parse(subject).map_err(|_| invalid())? {
            EvidenceResource::Evidence(run) => {
                let evidence = live.read_evidence(run, hub, http, context).await?;
                let (node, statements) = evidence_edges(&evidence);
                if node.id != filters.subject {
                    return Err(invalid());
                }
                edges = statements;
                stamp = serde_json::to_vec(&evidence);
            }
            EvidenceResource::Event { run, point } => {
                let event = live.read_event(run, point, hub, http, context).await?;
                let (node, statements) = event_edges(&event);
                if node.id != filters.subject {
                    return Err(invalid());
                }
                edges = statements;
                stamp = serde_json::to_vec(&event);
            }
            _ => return Err(invalid()),
        }
    }
    for edge in &edges {
        edge.validate().map_err(|_| invalid())?;
    }
    edges.retain(|edge| edge.check(filters).is_ok());
    edges.sort_by_key(OntologyRelationships::key);
    if edges
        .windows(2)
        .any(|pair| OntologyRelationships::key(&pair[0]) == OntologyRelationships::key(&pair[1]))
    {
        return Err(invalid());
    }
    let identity = hub_identity(context)?;
    let link = context
        .extensions
        .get::<HubCallSelection>()
        .map(|selection| selection.link.as_str());
    let evidence_digest = super::fetch::sha384(&stamp.map_err(|_| invalid())?);
    let edges_digest = super::fetch::sha384(&serde_json::to_vec(&edges).map_err(|_| invalid())?);
    let scope = serde_json::to_string(&(
        &identity.authority.tenant,
        &identity.actor.id,
        &identity.profile,
        &identity.deployment,
        link,
        evidence_digest,
        edges_digest,
    ))
    .map_err(|_| invalid())?;
    let pager = Pager::<OntologyRelationships>::new(
        scope,
        filters.clone(),
        selection.limit(),
        LiveKeyset,
        selection.cursor(),
    )
    .map_err(|_| invalid())?;
    pager.select(edges).map_err(|_| invalid())
}

#[cfg(test)]
mod reporting_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_report_supplies_only_its_own_source_revision() {
        let parent = "a".repeat(64);
        let child = "b".repeat(64);
        let parent_report = json!({"executables": {"serverSourceRevision": parent}});
        let child_report =
            json!({"executables": {"serverSourceRevision": child}, "parentReport": parent_report});
        assert_eq!(
            report_source_revision(&parent_report)
                .unwrap()
                .unwrap()
                .as_str(),
            parent
        );
        assert_eq!(
            report_source_revision(&child_report)
                .unwrap()
                .unwrap()
                .as_str(),
            child
        );
        let absent = json!({"executables": {}, "parentReport": parent_report});
        assert!(report_source_revision(&absent).unwrap().is_none());
        assert!(
            report_source_revision(&json!({"executables":{"serverSourceRevision":null}}))
                .unwrap()
                .is_none()
        );
        for invalid in [
            json!("0".repeat(64)),
            json!("A".repeat(64)),
            json!("a".repeat(40)),
            json!(42),
        ] {
            assert!(
                report_source_revision(&json!({"executables":{"serverSourceRevision":invalid}}))
                    .is_err()
            );
        }
    }
}
