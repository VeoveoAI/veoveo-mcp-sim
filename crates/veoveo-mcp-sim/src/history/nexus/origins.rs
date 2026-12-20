//! Resolve observation identity through verified native fork boundaries.
use super::*;
use crate::{
    api::evidence::{HistoryMember, MemberReceipt},
    api::{EventOriginSource, EventOrigins, InspectTimelineRequest, ObservationEventOrigin},
    nexus::{Admitted, AdmittedNexus, InputDigests, live::LiveRoutes},
    relationships::{NexusForkOrigin, ParentRun},
};
use std::collections::BTreeMap;

#[derive(Clone)]
struct ReportBinding {
    task: TaskId,
    report: ParentRun,
    input: InputDigests,
    parent: Option<ParentRun>,
    fork: Option<NexusForkOrigin>,
    last_tick: u32,
}

impl ReportBinding {
    fn read(report: &RunInspection) -> anyhow::Result<Self> {
        let document = &report.document;
        ensure!(document["backend"] == "nexus", "history is not Nexus");
        let fork: Option<NexusForkOrigin> = serde_json::from_value(document["forkOrigin"].clone())?;
        let parent: Option<ParentRun> = serde_json::from_value(document["parentReport"].clone())?;
        ensure!(
            fork.is_none() || parent.is_some(),
            "fork has no parent binding"
        );
        let last_tick =
            serde_json::from_value(document["physical"]["mission"]["lastTick"].clone())?;
        ensure!(
            last_tick <= crate::api::replay::MAX_TICK,
            "invalid stopped tick"
        );
        Ok(Self {
            task: serde_json::from_value(document["taskId"].clone())?,
            report: ParentRun {
                artifact: report.report,
                sha256: report.sha256.clone(),
            },
            input: serde_json::from_value(document["inputDigests"].clone())?,
            parent,
            fork,
            last_tick,
        })
    }
}

#[derive(Clone)]
struct VerifiedHistory {
    binding: ReportBinding,
    source: EventOriginSource,
    definition_source: crate::api::NativeSourceReceipt,
    tip: Vec<String>,
    observations: Vec<NexusTimelineObservation>,
    moves: Vec<NexusTimelineMove>,
}

impl VerifiedHistory {
    fn new(
        binding: ReportBinding,
        projected: &ProjectedInspection,
        definition_source: crate::api::NativeSourceReceipt,
    ) -> anyhow::Result<Self> {
        let timeline = &projected.timeline;
        ensure!(
            projected.tip_ancestors.last() == Some(&timeline.recorded_point)
                && projected.tip_ancestors.starts_with(&timeline.ancestors),
            "selection is outside the recorded history"
        );
        ensure!(
            timeline.nexus_meaning.as_ref() == Some(&binding.input.world)
                && definition_source.bytes > 0
                && definition_source.digest == binding.input.world.definition,
            "the native world meaning disagrees with the report"
        );
        let source = EventOriginSource {
            task: binding.task,
            report: binding.report.artifact,
            report_sha256: binding.report.sha256.clone(),
            snapshot: timeline.snapshot,
            snapshot_sha256: timeline.snapshot_sha256.clone(),
        };
        Ok(Self {
            binding,
            source,
            definition_source,
            tip: projected.tip_ancestors.clone(),
            observations: timeline
                .nexus_observations
                .clone()
                .context("missing native observations")?,
            moves: timeline
                .nexus_moves
                .clone()
                .context("missing native moves")?,
        })
    }

    fn boundary_tick(&self, step: usize) -> Option<u32> {
        receipt_boundary_tick(
            self.tip.get(step)?,
            self.tip.first()?,
            &self.observations,
            &self.moves,
        )
        .ok()
    }
}

pub(crate) async fn inspect(
    request: InspectTimelineRequest,
    context: &RequestContext<RoleServer>,
    artifacts: &ArtifactClient,
    live: &LiveRoutes,
    hub: &url::Url,
) -> Result<RunTimeline, ToolError> {
    inspect_proof(request, context, artifacts, live, hub)
        .await
        .map(|proof| proof.timeline)
        .map_err(|failure| failure.tool("native event origins are unavailable or inconsistent"))
}

pub(crate) struct HistoryProof {
    pub timeline: RunTimeline,
    pub report: RunInspection,
    pub admitted: AdmittedNexus,
    pub members: Vec<HistoryMember>,
    pub recording_failure: Option<EvidenceFailure>,
}

pub(crate) async fn inspect_proof(
    request: InspectTimelineRequest,
    context: &RequestContext<RoleServer>,
    artifacts: &ArtifactClient,
    live: &LiveRoutes,
    hub: &url::Url,
) -> Result<HistoryProof, EvidenceFailure> {
    tokio::time::timeout(
        std::time::Duration::from_secs(90),
        inspect_chain(request, context, artifacts, live, hub),
    )
    .await
    .map_err(|_| EvidenceFailure::Indeterminate)?
    .map_err(|error| EvidenceFailure::checked(&error))
}

async fn inspect_chain(
    request: InspectTimelineRequest,
    context: &RequestContext<RoleServer>,
    artifacts: &ArtifactClient,
    live: &LiveRoutes,
    hub: &url::Url,
) -> anyhow::Result<HistoryProof> {
    ensure!(request.trial.is_none(), "Nexus has no paired trial");
    let mut chain = Vec::new();
    let mut selected = None;
    let mut next: Option<(TaskId, ParentRun)> = None;
    let mut seen = BTreeSet::new();
    let mut admitted_interpretation = None;
    let mut members = Vec::new();
    let mut selected_report = None;
    let mut recording_failure = None;
    loop {
        ensure!(
            chain.len() <= crate::api::replay::MAX_ROUTE_ANCESTORS,
            "fork ancestry exceeds the continuation limit"
        );
        let id = next
            .as_ref()
            .map_or(request.report, |(_, parent)| parent.artifact);
        let read = crate::runs::inspect_history_report_receipt(id, artifacts)
            .await
            .map_err(|error| EvidenceFailure::tool_error(&error))?;
        let report = read.inspection;
        let binding = ReportBinding::read(&report)?;
        ensure!(
            binding.report.artifact == id
                && next.as_ref().is_none_or(|(task, parent)| {
                    binding.task == *task && binding.report == *parent
                })
                && seen.insert(binding.task),
            "report ancestry binding differs"
        );
        let task = live
            .authorize_run(binding.task, context)
            .await
            .map_err(|error| EvidenceFailure::protocol(&error))?;
        let (candidate, _) = live
            .evidence_report_candidate(&task, context)
            .await
            .map_err(|error| EvidenceFailure::protocol(&error))?;
        let Admitted { nexus } = serde_json::from_value(task.request)?;
        ensure!(
            candidate == Some(id) && nexus.matches_report(&report.document)?,
            "retained history differs from its Task"
        );
        nexus.check_interpretation()?;
        if admitted_interpretation.is_none() {
            admitted_interpretation = Some(nexus.clone());
            selected_report = Some(report.clone());
            recording_failure = read.recording_failure;
        }
        next = binding.fork.as_ref().map(|fork| {
            (
                fork.parent_task,
                binding.parent.clone().expect("checked fork binding"),
            )
        });
        let point = if selected.is_none() {
            request.point.clone()
        } else {
            None
        };
        let [projected] = project_prepared_with(
            INSPECTIONS.clone(),
            [prepare(report, point, artifacts).await],
            PreparedInspection::project_with_tip,
        )
        .await;
        let projected = projected.map_err(|error| EvidenceFailure::tool_error(&error))?;
        members.push(HistoryMember {
            task: binding.task,
            report: MemberReceipt {
                artifact: id,
                sha256: binding.report.sha256.clone(),
                bytes: read.bytes,
            },
            snapshot: MemberReceipt {
                artifact: projected.timeline.snapshot,
                sha256: projected.timeline.snapshot_sha256.clone(),
                bytes: projected.timeline.snapshot_bytes,
            },
        });
        chain.push(VerifiedHistory::new(
            binding,
            &projected,
            nexus.definition_source()?,
        )?);
        if selected.is_none() {
            selected = Some(projected.timeline);
        }
        if next.is_none() {
            break;
        }
    }
    let mut selected = selected.context("no verified history")?;
    selected.event_origins = Some(resolve(&chain, &selected.ancestors)?);
    let admitted = admitted_interpretation.context("missing admitted interpretation")?;
    admitted
        .reauthorize_interpretation(
            hub.clone(),
            context
                .client()
                .map_err(|error| EvidenceFailure::protocol(&error))?,
        )
        .await?;
    validate_projection(&selected)?;
    // Final owner/candidate check for all members after source and history reads.
    for member in &members {
        let task = live
            .authorize_run(member.task, context)
            .await
            .map_err(|error| EvidenceFailure::protocol(&error))?;
        let (candidate, _) = live
            .evidence_report_candidate(&task, context)
            .await
            .map_err(|error| EvidenceFailure::protocol(&error))?;
        ensure!(
            candidate == Some(member.report.artifact),
            "retained candidate changed"
        );
    }
    Ok(HistoryProof {
        timeline: selected,
        report: selected_report.context("missing selected report")?,
        admitted,
        members,
        recording_failure,
    })
}

/// Child and parent each prove their complete recorded lineage. The exact
/// boundary prefix and receipt-bound cues then determine what was inherited.
fn shared_prefix(parent: &VerifiedHistory, child: &VerifiedHistory) -> anyhow::Result<usize> {
    let fork = child
        .binding
        .fork
        .as_ref()
        .context("missing fork boundary")?;
    ensure!(
        child.binding.parent.as_ref() == Some(&parent.binding.report)
            && fork.parent_task == parent.binding.task
            && child.binding.input == parent.binding.input
            && child.definition_source == parent.definition_source
            && fork.tick < parent.binding.last_tick
            && fork.tick <= child.binding.last_tick,
        "incompatible parent binding"
    );
    let step = parent
        .tip
        .iter()
        .position(|point| point == &fork.point)
        .context("parent boundary absent")?;
    let prefix = &parent.tip[..=step];
    ensure!(
        child.tip.starts_with(prefix)
            && !child.tip[step + 1..]
                .iter()
                .any(|point| parent.tip[step + 1..].contains(point))
            && parent.boundary_tick(step) == Some(fork.tick)
            && child.boundary_tick(step) == Some(fork.tick),
        "native fork boundary differs"
    );
    let parent_deliveries = parent
        .observations
        .iter()
        .filter(|event| prefix.contains(&event.point));
    let child_deliveries = child
        .observations
        .iter()
        .filter(|event| prefix.contains(&event.point));
    let parent_moves = parent
        .moves
        .iter()
        .filter(|event| prefix.contains(&event.point));
    let child_moves = child
        .moves
        .iter()
        .filter(|event| prefix.contains(&event.point));
    ensure!(
        parent_deliveries.eq(child_deliveries) && parent_moves.eq(child_moves),
        "inherited native events differ"
    );
    Ok(step + 1)
}

fn resolve(chain: &[VerifiedHistory], selected: &[String]) -> anyhow::Result<EventOrigins> {
    let history = chain.first().context("missing selected history")?;
    ensure!(
        history.tip.starts_with(selected),
        "selection is outside the history"
    );
    let mut parent = None;
    let mut origins = BTreeMap::<String, ObservationEventOrigin>::new();
    for child in chain.iter().rev() {
        let prefix = match parent {
            Some(parent) => shared_prefix(parent, child)?,
            None => {
                ensure!(child.binding.fork.is_none(), "missing ancestor history");
                0
            }
        };
        let mut current = BTreeMap::new();
        for event in &child.observations {
            let origin = if child.tip[..prefix].contains(&event.point) {
                origins
                    .remove(&event.point)
                    .context("missing inherited event origin")?
            } else {
                ObservationEventOrigin {
                    origin_task: child.binding.task,
                    event_ref: format!("runs/{}/observation/{}", child.binding.task, event.entity),
                    point: event.point.clone(),
                }
            };
            ensure!(
                current.insert(event.point.clone(), origin).is_none(),
                "duplicate event point"
            );
        }
        origins = current;
        parent = Some(child);
    }
    let events = history
        .observations
        .iter()
        .filter(|event| selected.contains(&event.point))
        .map(|event| {
            origins
                .remove(&event.point)
                .context("missing selected event origin")
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(EventOrigins {
        meaning: history.binding.input.world.clone(),
        definition_source: history.definition_source.clone(),
        history_task: history.binding.task,
        sources: chain
            .iter()
            .rev()
            .map(|history| history.source.clone())
            .collect(),
        events,
    })
}

#[cfg(test)]
pub(crate) fn resolve_retained_fixture(
    chain: &[(&RunInspection, &[u8])],
    point: Option<Point>,
) -> anyhow::Result<EventOrigins> {
    let mut histories = Vec::new();
    let mut selected = None;
    for (report, bytes) in chain {
        let (snapshot, expected) = snapshot_member(&report.document)
            .map_err(|_| anyhow::anyhow!("missing fixture snapshot binding"))?;
        ensure!(
            crate::admission::digest(bytes) == expected,
            "fixture digest differs"
        );
        let projected = project_native(
            report.report,
            snapshot,
            expected,
            None,
            &report.document,
            ProjectionSelection {
                point: if selected.is_none() { point } else { None },
                include_tip: true,
            },
            bytes,
        )?;
        let binding = ReportBinding::read(report)?;
        histories.push(VerifiedHistory::new(
            binding.clone(),
            &projected,
            fixture_definition(&binding.input.world),
        )?);
        if selected.is_none() {
            selected = Some(projected.timeline.ancestors);
        }
    }
    resolve(
        &histories,
        &selected.context("fixture has no selected history")?,
    )
}

#[cfg(test)]
fn fixture_definition(meaning: &crate::api::ObservationMeaning) -> crate::api::NativeSourceReceipt {
    let logical = crate::api::SourceIdentity {
        repository: "ab".repeat(16).try_into().unwrap(),
        revision: "cd".repeat(32).try_into().unwrap(),
        path: "fixture/definition.jsonld".into(),
    };
    crate::api::NativeSourceReceipt {
        logical: logical.clone(),
        contributor: logical,
        digest: meaning.definition.clone(),
        bytes: 128,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(label: u8) -> TaskId {
        TaskId::parse(format!("019a5b30-0000-7000-8000-{:012x}", label)).unwrap()
    }

    fn artifact(label: u8) -> ArtifactId {
        ArtifactId::parse(format!("019a5b31-0000-7000-8000-{:012x}", label)).unwrap()
    }

    fn point(label: u8, step: u32) -> String {
        format!("run-{:032x}:{step}", label)
    }

    fn event(entity: &str, tick: u32, point: &str) -> NexusTimelineObservation {
        NexusTimelineObservation {
            entity: entity.into(),
            tick,
            point: point.into(),
        }
    }

    // Synthetic already-projected native histories with stable identifiers for
    // exercising the resolver and the independent knowledge-bundle reader.
    fn history(
        label: u8,
        tip: Vec<String>,
        observations: Vec<NexusTimelineObservation>,
    ) -> VerifiedHistory {
        let report = ParentRun {
            artifact: artifact(label),
            sha256: crate::admission::digest(&[label]),
        };
        let input = serde_json::from_value(json!({
            "scenario":crate::admission::digest(b"fixture scenario"),"script":veoveo_types::Sha384Digest::from_bytes([1;48]),"world":crate::nexus::world::fixture::meaning(),"vehicles":[],"setupData":[]
        }))
        .unwrap();
        VerifiedHistory {
            definition_source: fixture_definition(&crate::api::ObservationMeaning::fixture()),
            source: EventOriginSource {
                task: task(label),
                report: report.artifact,
                report_sha256: report.sha256.clone(),
                snapshot: artifact(label + 10),
                snapshot_sha256: crate::admission::digest(&[label + 10]),
            },
            binding: ReportBinding {
                task: task(label),
                report,
                input,
                parent: None,
                fork: None,
                last_tick: 12,
            },
            tip,
            observations,
            moves: Vec::new(),
        }
    }

    fn fork(child: &mut VerifiedHistory, parent: &VerifiedHistory, point: &str, tick: u32) {
        child.binding.parent = Some(parent.binding.report.clone());
        child.binding.fork = Some(NexusForkOrigin {
            parent_task: parent.binding.task,
            point: point.into(),
            tick,
        });
    }

    #[test]
    fn event_origins_resolve_forks_reruns_and_an_early_selection() {
        let opening = point(1, 0);
        let first = point(2, 1);
        let second = point(3, 2);
        let third = point(4, 3);
        let a = event("a", 3, &first);
        let b = event("b", 7, &second);
        let c = event("c", 9, &third);
        let parent = history(1, vec![opening.clone(), first.clone()], vec![a.clone()]);
        let mut child = history(
            2,
            vec![opening.clone(), first.clone(), second.clone()],
            vec![a.clone(), b.clone()],
        );
        fork(&mut child, &parent, &first, 3);
        let mut grandchild = history(
            3,
            vec![opening.clone(), first.clone(), second.clone(), third],
            vec![a, b, c],
        );
        fork(&mut grandchild, &child, &second, 7);
        let rerun_tip = vec![point(10, 0), point(11, 1), point(12, 2), point(13, 3)];
        let mut rerun = history(
            4,
            rerun_tip.clone(),
            vec![
                event("a", 3, &rerun_tip[1]),
                event("b", 7, &rerun_tip[2]),
                event("c", 9, &rerun_tip[3]),
            ],
        );
        rerun.binding.parent = Some(parent.binding.report.clone());

        let chain = vec![grandchild.clone(), child.clone(), parent.clone()];
        for (label, result, expected) in [
            (
                "P",
                resolve(std::slice::from_ref(&parent), &parent.tip),
                vec![task(1)],
            ),
            (
                "C",
                resolve(&[child.clone(), parent.clone()], &child.tip),
                vec![task(1), task(2)],
            ),
            (
                "G",
                resolve(&chain, &grandchild.tip),
                vec![task(1), task(2), task(3)],
            ),
            (
                "R",
                resolve(std::slice::from_ref(&rerun), &rerun.tip),
                vec![task(4); 3],
            ),
            (
                "G-early",
                resolve(&chain, &grandchild.tip[..2]),
                vec![task(1)],
            ),
            ("G-opening", resolve(&chain, &grandchild.tip[..1]), vec![]),
        ] {
            let result = result.unwrap();
            assert_eq!(
                result
                    .events
                    .iter()
                    .map(|event| event.origin_task)
                    .collect::<Vec<_>>(),
                expected
            );
            use crate::{api::metric::Operation, nexus::metric::count};
            let (new_count, total_count) = match label {
                "P" => (1, 1),
                "C" => (1, 2),
                "G" => (1, 3),
                "R" => (3, 3),
                "G-early" => (0, 1),
                "G-opening" => (0, 0),
                _ => unreachable!(),
            };
            assert_eq!(count(Operation::DistinctOriginEvents, &result), new_count);
            assert_eq!(count(Operation::AllDistinctEvents, &result), total_count);
            for event in &result.events {
                assert!(
                    event
                        .event_ref
                        .starts_with(&format!("runs/{}/observation/", event.origin_task))
                );
            }
            if label == "R" {
                assert_eq!(result.sources.len(), 1);
            }
            println!(
                "event-origins {label} {}",
                serde_json::to_string(&result).unwrap()
            );
        }
        let p = resolve(std::slice::from_ref(&parent), &parent.tip).unwrap();
        let g = resolve(&chain, &grandchild.tip).unwrap();
        assert_eq!(p.events[0], g.events[0]);
        let rerun = resolve(std::slice::from_ref(&rerun), &rerun_tip).unwrap();
        assert_ne!(rerun.events[0], p.events[0]);
        assert_eq!(
            g.sources
                .iter()
                .map(|source| source.task)
                .collect::<Vec<_>>(),
            [task(1), task(2), task(3)]
        );

        assert!(resolve(&chain[..2], &grandchild.tip).is_err());
        assert!(
            resolve(
                &[grandchild.clone(), parent.clone(), child.clone()],
                &grandchild.tip
            )
            .is_err()
        );
        let invalid = [
            {
                let mut bad = grandchild.clone();
                bad.binding.parent.as_mut().unwrap().sha256 = crate::admission::digest(b"wrong");
                bad
            },
            {
                let mut bad = grandchild.clone();
                bad.binding.fork.as_mut().unwrap().point = first.clone();
                bad
            },
            {
                let mut bad = grandchild.clone();
                bad.binding.fork.as_mut().unwrap().tick = 8;
                bad
            },
            {
                let mut bad = grandchild.clone();
                bad.observations.remove(0);
                bad
            },
            {
                let mut bad = grandchild.clone();
                bad.tip[1] = point(5, 1);
                bad
            },
        ];
        for bad in invalid {
            assert!(resolve(&[bad, child.clone(), parent.clone()], &grandchild.tip).is_err());
        }
        assert!(resolve(&chain, &[opening, point(99, 1)]).is_err());
    }
}
