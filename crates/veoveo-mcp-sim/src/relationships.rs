//! Explicit product lineage and current-caller links, never an execution grant.
use crate::api::{Digest, RelatedRun, RunInspection};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    time::Duration,
};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};
use veoveo_types::TaskId;

#[derive(Debug, thiserror::Error)]
#[error("selected parent simulation report is unavailable or not readable by the caller")]
pub(crate) struct ParentUnavailable;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParentRun {
    pub artifact: ArtifactId,
    pub sha256: Digest,
}

/// The verified physical boundary chosen when a Nexus fork was admitted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NexusForkOrigin {
    pub parent_task: TaskId,
    pub point: String,
    pub tick: u32,
}

pub(crate) async fn admit(
    parent: Option<ArtifactId>,
    artifacts: &ArtifactClient,
) -> Result<Option<ParentRun>> {
    bind(parent, |id| async move {
        crate::runs::inspect_report(id, artifacts)
            .await
            .map(|report| report.sha256)
            .map_err(|_| ParentUnavailable.into())
    })
    .await
}

async fn bind<F, Fut>(parent: Option<ArtifactId>, read: F) -> Result<Option<ParentRun>>
where
    F: FnOnce(ArtifactId) -> Fut,
    Fut: Future<Output = Result<Digest>>,
{
    let Some(artifact) = parent else {
        return Ok(None);
    };
    let sha256 = read(artifact).await.map_err(|_| ParentUnavailable)?;
    Ok(Some(ParentRun { artifact, sha256 }))
}

pub(crate) async fn reauthorize(
    parent: Option<&ParentRun>,
    artifacts: &ArtifactClient,
) -> Result<()> {
    let Some(parent) = parent else { return Ok(()) };
    let current = admit(Some(parent.artifact), artifacts).await?;
    verify_binding(parent, current.as_ref())?;
    Ok(())
}

fn verify_binding(expected: &ParentRun, current: Option<&ParentRun>) -> Result<()> {
    ensure!(current == Some(expected), ParentUnavailable);
    Ok(())
}

/// Exact ordinary product lineage, independently of controller use or semantic ancestry.
pub(crate) fn derived_from(document: &Value, parent: &ParentRun) -> bool {
    serde_json::from_value::<ParentRun>(document["parentReport"].clone())
        .is_ok_and(|retained| retained == *parent)
}

/// Only retained, internally agreeing references are projected. An arbitrary
/// participant pointer or Artifact metadata is not proof of a walking result.
fn targets(document: &Value) -> BTreeMap<String, ParentRun> {
    let mut result = BTreeMap::new();
    if let Ok(parent) = serde_json::from_value::<ParentRun>(document["parentReport"].clone()) {
        result.insert("parent".into(), parent);
    }
    for team in ["red", "blue"] {
        let proof = &document["participantEvidence"][team];
        if document["participants"][team]["evidenceReport"] != proof["report"] {
            continue;
        }
        if let (Ok(artifact), Ok(sha256)) = (
            serde_json::from_value::<ArtifactId>(proof["report"].clone()),
            serde_json::from_value::<Digest>(proof["reportSha256"].clone()),
        ) {
            result.insert(team.into(), ParentRun { artifact, sha256 });
        }
    }
    result
}

pub(crate) async fn inspect(
    document: &Value,
    artifacts: &ArtifactClient,
) -> BTreeMap<String, RelatedRun> {
    project(document, |id| async move {
        crate::runs::inspect_report(id, artifacts)
            .await
            .map_err(|_| ParentUnavailable.into())
    })
    .await
}

async fn project<F, Fut>(document: &Value, read: F) -> BTreeMap<String, RelatedRun>
where
    F: Fn(ArtifactId) -> Fut,
    Fut: Future<Output = Result<RunInspection>>,
{
    let targets = targets(document);
    let unique = targets
        .values()
        .map(|binding| binding.artifact)
        .collect::<BTreeSet<_>>();
    let mut ids = unique.into_iter();
    // There are only three roles: parent, red and blue. Fetch each distinct ID
    // once, concurrently, so a slow optional relation cannot consume its sibling's bound.
    let resolve = |id: Option<ArtifactId>| {
        let read = &read;
        async move {
            let id = id?;
            let report = tokio::time::timeout(Duration::from_secs(10), read(id))
                .await
                .ok()?
                .ok()?;
            Some((id, report))
        }
    };
    let (first, second, third) = tokio::join!(
        resolve(ids.next()),
        resolve(ids.next()),
        resolve(ids.next())
    );
    let reports = [first, second, third]
        .into_iter()
        .flatten()
        .collect::<BTreeMap<_, _>>();
    let mut result = BTreeMap::new();
    for (role, binding) in targets {
        let Some(report) = reports.get(&binding.artifact) else {
            continue;
        };
        if report.report != binding.artifact || report.sha256 != binding.sha256 {
            continue;
        }
        let mission = report
            .document
            .pointer("/selection/missionName")
            .and_then(Value::as_str)
            .filter(|name| {
                !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
            })
            .map(str::to_owned)
            .unwrap_or_else(|| {
                crate::assets::human_name(
                    report
                        .replay_arguments
                        .as_ref()
                        .and_then(|replay| replay.scenario_path().rsplit('/').next())
                        .unwrap_or("Simulation"),
                )
            });
        let title = crate::runs::participant(&report.document)
            .map(|name| format!("{name} · {mission}"))
            .unwrap_or(mission);
        result.insert(
            role,
            RelatedRun {
                report: report.report,
                title,
                outcome: report
                    .document
                    .pointer("/physical/mission/status")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                created_at: report.created_at.clone(),
                review_uri: format!("/apps/sim/runs?report={}", report.report),
            },
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn digest() -> Digest {
        Digest::try_from("ab".repeat(32)).unwrap()
    }

    fn inspection(artifact: ArtifactId) -> RunInspection {
        // Synthetic authorized-reader DTO. Real producer validation is owned by runs::inspect_report.
        RunInspection {
            review_uri: None,
            report: artifact,
            name: "synthetic report.json".into(),
            created_at: "2026-11-24T00:00:00Z".into(),
            sha256: digest(),
            document: json!({"selection":{"robot":{"name":"Selected test robot"}},
                "physical":{"mission":{"status":"completed"}}}),
            pose_recording: None,
            recording_geographic: false,
            task_input_reuse: None,
            replay_arguments: serde_json::from_value(json!({
                "repository":"ab".repeat(16),"revision":format!("@{}","cd".repeat(32)),
                "scenario":"scenarios/walk.json"
            }))
            .unwrap(),
        }
    }

    #[test]
    fn reverse_relationship_requires_exact_parent_id_and_digest_not_matching_inputs() {
        let parent = ParentRun {
            artifact: ArtifactId::new(),
            sha256: digest(),
        };
        let mut report = json!({"parentReport": parent, "controller":{"artifact":parent.artifact},
            "seed":17,"physical":{"mission":{"status":"failed"}}});
        assert!(derived_from(&report, &parent));
        report["parentReport"]["sha256"] = json!("cd".repeat(32));
        assert!(!derived_from(&report, &parent));
        report["parentReport"] = json!({"artifact":ArtifactId::new(),"sha256":digest()});
        assert!(!derived_from(&report, &parent));
        report["parentReport"] = Value::Null;
        assert!(!derived_from(&report, &parent));
        report["participantEvidence"] =
            json!({"red":{"report":parent.artifact,"reportSha256":digest()}});
        assert!(!derived_from(&report, &parent));
        report["parentReport"] =
            json!({"artifact":parent.artifact,"sha256":digest(),"untrusted":"extra"});
        assert!(!derived_from(&report, &parent));
    }

    #[test]
    fn a_revoked_or_changed_binding_cannot_reuse_an_earlier_admission() {
        let original = ParentRun {
            artifact: ArtifactId::new(),
            sha256: digest(),
        };
        assert!(verify_binding(&original, Some(&original)).is_ok());
        assert!(verify_binding(&original, None).is_err());
        let changed = ParentRun {
            sha256: Digest::try_from("cd".repeat(32)).unwrap(),
            ..original.clone()
        };
        assert!(verify_binding(&original, Some(&changed)).is_err());
    }

    #[tokio::test]
    async fn links_use_only_the_actual_readable_report_and_exact_retained_digest() {
        let artifact = ArtifactId::new();
        let doc = json!({"participants":{"red":{"evidenceReport":artifact}},
            "participantEvidence":{"red":{"report":artifact,"reportSha256":digest()}}});
        let linked = project(&doc, |id| async move { Ok(inspection(id)) }).await;
        assert_eq!(linked.len(), 1);
        assert_eq!(linked["red"].report, artifact);
        assert_eq!(linked["red"].title, "Selected test robot · Walk");
        assert_eq!(linked["red"].outcome.as_deref(), Some("completed"));
        assert!(
            project(&doc, |id| async move {
                let mut changed = inspection(id);
                changed.sha256 = Digest::try_from("cd".repeat(32)).unwrap();
                Ok(changed)
            })
            .await
            .is_empty()
        );
        assert!(
            project(&doc, |_| async move { Ok(inspection(ArtifactId::new())) })
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn one_shared_report_read_preserves_each_roles_own_sha_and_human_title() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let artifact = ArtifactId::new();
        let calls = AtomicUsize::new(0);
        let doc = json!({"participants":{"red":{"evidenceReport":artifact},"blue":{"evidenceReport":artifact}},
            "participantEvidence":{"red":{"report":artifact,"reportSha256":digest()},
                "blue":{"report":artifact,"reportSha256":"cd".repeat(32)}}});
        let result = project(&doc, |id| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move {
                let mut report = inspection(id);
                report.document["selection"]["missionName"] = json!("Locomotion / Open Court");
                Ok(report)
            }
        })
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(result.len(), 1);
        assert_eq!(
            result["red"].title,
            "Selected test robot · Locomotion / Open Court"
        );
        assert!(!result.contains_key("blue"));
    }

    #[tokio::test]
    async fn distinct_optional_relations_start_concurrently_and_fail_independently() {
        let parent = ArtifactId::new();
        let walking = ArtifactId::new();
        let barrier = tokio::sync::Barrier::new(2);
        let doc = json!({"parentReport":{"artifact":parent,"sha256":digest()},
            "participants":{"red":{"evidenceReport":walking}},
            "participantEvidence":{"red":{"report":walking,"reportSha256":digest()}}});
        let projected = tokio::time::timeout(
            Duration::from_secs(1),
            project(&doc, |id| {
                let barrier = &barrier;
                async move {
                    barrier.wait().await;
                    if id == parent {
                        anyhow::bail!("synthetic unavailable optional parent");
                    }
                    Ok(inspection(id))
                }
            }),
        )
        .await
        .expect("both distinct reads must start before either completes");
        assert!(!projected.contains_key("parent"));
        assert_eq!(projected["red"].report, walking);
    }

    #[tokio::test]
    async fn independent_requests_do_not_acquire_a_parent_from_matching_inputs() {
        assert_eq!(
            bind(None, |_| async {
                panic!("independent request must not read a parent")
            })
            .await
            .unwrap(),
            None
        );
        let artifact = ArtifactId::new();
        assert_eq!(
            bind(Some(artifact), |_| async { Ok(digest()) })
                .await
                .unwrap(),
            Some(ParentRun {
                artifact,
                sha256: digest()
            })
        );
    }

    #[tokio::test]
    async fn denied_parent_is_an_admission_error_without_foreign_details() {
        let error = bind(Some(ArtifactId::new()), |_| async {
            anyhow::bail!("private provider URL and title")
        })
        .await
        .unwrap_err();
        assert!(error.is::<ParentUnavailable>());
        assert!(!format!("{error:#}").contains("private provider"));
    }

    #[tokio::test]
    async fn refused_relations_never_disclose_a_title_or_substitute_a_neighbor() {
        let artifact = ArtifactId::new();
        let doc = json!({"parentReport":{"artifact":artifact,"sha256":digest()},
            "participants":{"red":{"evidenceReport":artifact}},
            "participantEvidence":{"red":{"report":artifact,"reportSha256":digest()}}});
        let result = project(&doc, |_| async { anyhow::bail!("private title") }).await;
        assert!(result.is_empty());
        let mut wrong = doc;
        wrong["participants"]["red"]["evidenceReport"] = json!(ArtifactId::new());
        assert!(!targets(&wrong).contains_key("red"));
        assert!(targets(&json!({"inputs":wrong["inputs"]})).is_empty());
    }
}
