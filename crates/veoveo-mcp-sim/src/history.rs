//! Read-only native Axionomy projections from one independently authorized retained snapshot.
use crate::api::{Digest, InspectHistoryRequest, InspectRunRequest, RunHistory};
use axionomy_engine::Engine;
use axionomy_store::{Point, Store};
use rmcp::{RoleServer, service::RequestContext};
use serde_json::Value;
use std::sync::{Arc, LazyLock};
use tokio::{io::AsyncReadExt as _, sync::Semaphore};
use veoveo_hub_sdk::hosting::{ClientContext, ToolError};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};

const SNAPSHOT_LIMIT: u64 = 32 * 1024 * 1024;
const MAX_STEPS: u64 = 128;
const RESPONSE_LIMIT: usize = 2 * 1024 * 1024;
static INSPECTIONS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

fn refused(message: &'static str) -> ToolError {
    ToolError::Rejected(message.into())
}

pub async fn inspect(
    request: InspectHistoryRequest,
    context: RequestContext<RoleServer>,
) -> Result<RunHistory, ToolError> {
    let artifacts = ArtifactClient::new(context.client()?, reqwest::Client::new());
    let mut report = crate::runs::inspect(
        InspectRunRequest {
            report: request.report,
        },
        context,
    )
    .await?;
    select_trial(&mut report.document, request.trial.as_deref())?;
    inspect_report(report, request.point, &artifacts).await
}

/// This modifies only a projection copy, choosing an actual recorded trial head.
/// The original report/snapshot are retained together and expose the whole batch.
pub(crate) fn trial_index(
    document: &Value,
    selected: Option<&str>,
) -> Result<Option<usize>, ToolError> {
    let Some(trials) = document["physical"]["mission"]["trials"].as_array() else {
        if selected.is_some() {
            return Err(refused("this simulation has no paired trial"));
        }
        return Ok(None);
    };
    if trials.len() != 4
        || document["physical"]["mission"]["semanticSnapshotVisibility"]
            != "caller_owned_batch_all_four_live_refs"
    {
        return Err(refused("paired semantic binding is incomplete"));
    }
    for (index, trial) in trials.iter().enumerate() {
        if trial["trialId"] != format!("trial-{index:04}") {
            return Err(refused("paired trial identity differs"));
        }
    }
    let selected = selected.unwrap_or("trial-0000");
    let index = trials
        .iter()
        .position(|trial| trial["trialId"] == selected)
        .ok_or_else(|| refused("selected trial is not in this report"))?;
    Ok(Some(index))
}

pub(crate) fn select_trial(document: &mut Value, selected: Option<&str>) -> Result<(), ToolError> {
    let Some(index) = trial_index(document, selected)? else {
        return Ok(());
    };
    let trial = &document["physical"]["mission"]["trials"][index];
    let _: Point = serde_json::from_value(trial["point"].clone())
        .map_err(|_| refused("trial has no recorded native point"))?;
    document["physical"]["mission"]["point"] = trial["point"].clone();
    Ok(())
}

pub(crate) async fn inspect_report(
    report: crate::api::RunInspection,
    selected_point: Option<String>,
    artifacts: &ArtifactClient,
) -> Result<RunHistory, ToolError> {
    let (snapshot, expected, recorded) = binding(&report.document)?;
    let point = match selected_point {
        Some(point) => point
            .parse::<axionomy_studio_api::PointId>()
            .map_err(|_| refused("invalid native semantic point"))?
            .point(),
        None => recorded,
    };
    if point.step > MAX_STEPS {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    let bytes = snapshot_bytes(snapshot, &expected, artifacts).await?;
    let permit = INSPECTIONS
        .clone()
        .try_acquire_owned()
        .map_err(|_| refused("native history inspection is busy; retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        project(report.report, snapshot, expected, recorded, point, &bytes).map_err(|_| {
            refused("native snapshot does not contain the report's inspectable history")
        })
    })
    .await
    .map_err(|_| refused("native snapshot inspection could not complete"))?
}

/// Read a package point and bind media only to a recorded native trajectory.
pub(crate) struct ReviewHistory {
    pub(crate) history: RunHistory,
    pub(crate) trial: Option<String>,
    pub(crate) recorded_trajectory: bool,
}

pub(crate) async fn inspect_review(
    mut report: crate::api::RunInspection,
    selected_point: Option<String>,
    selected_trial: Option<&str>,
    artifacts: &ArtifactClient,
) -> Result<ReviewHistory, ToolError> {
    let preferred = trial_index(&report.document, selected_trial)?;
    select_trial(&mut report.document, selected_trial)?;
    let (snapshot, expected, recorded) = binding(&report.document)?;
    let point = selected_point
        .map(|point| {
            point
                .parse::<axionomy_studio_api::PointId>()
                .map(|point| point.point())
                .map_err(|_| refused("invalid native semantic point"))
        })
        .transpose()?
        .unwrap_or(recorded);
    if point.step > MAX_STEPS {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    let heads = if preferred.is_some() {
        (0..4)
            .map(|index| {
                let mut document = report.document.clone();
                select_trial(&mut document, Some(&format!("trial-{index:04}")))?;
                binding(&document).map(|(_, _, point)| point)
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        vec![recorded]
    };
    let bytes = snapshot_bytes(snapshot, &expected, artifacts).await?;
    let permit = INSPECTIONS
        .clone()
        .try_acquire_owned()
        .map_err(|_| refused("native history inspection is busy; retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let result = || -> anyhow::Result<ReviewHistory> {
            let engine = Engine::new(Store::from_bytes(&bytes)?)?;
            let trajectory = recorded_trajectory(&engine, &heads, preferred.unwrap_or(0), point);
            let index = trajectory.unwrap_or(preferred.unwrap_or(0));
            let history = project_engine(
                &engine,
                report.report,
                snapshot,
                expected,
                heads[index],
                point,
                bytes.len(),
            )?;
            Ok(ReviewHistory {
                history,
                trial: preferred.map(|_| format!("trial-{index:04}")),
                recorded_trajectory: trajectory.is_some(),
            })
        };
        result().map_err(|_| {
            refused("native snapshot does not contain the report's inspectable history")
        })
    })
    .await
    .map_err(|_| refused("native snapshot inspection could not complete"))?
}

fn recorded_trajectory(
    engine: &Engine,
    heads: &[Point],
    preferred: usize,
    point: Point,
) -> Option<usize> {
    let contains = |index: usize| {
        heads.get(index).is_some_and(|head| {
            point.step <= head.step
                && engine
                    .ancestor(*head, point.step)
                    .is_ok_and(|ancestor| ancestor == point)
        })
    };
    if contains(preferred) {
        return Some(preferred);
    }
    (0..heads.len()).find(|index| contains(*index))
}

async fn snapshot_bytes(
    snapshot: ArtifactId,
    expected: &Digest,
    artifacts: &ArtifactClient,
) -> Result<Vec<u8>, ToolError> {
    let bytes = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        let downloaded = artifacts.download(snapshot).await.map_err(|_| {
            refused("semantic snapshot is unavailable or not readable by the caller")
        })?;
        if downloaded
            .artifact
            .size
            .is_none_or(|size| size.bytes() > SNAPSHOT_LIMIT)
            || downloaded.length.is_some_and(|size| size > SNAPSHOT_LIMIT)
        {
            return Err(refused("semantic snapshot exceeds the inspection limit"));
        }
        let mut bytes = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(SNAPSHOT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| refused("semantic snapshot bytes could not be read"))?;
        if bytes.len() as u64 > SNAPSHOT_LIMIT {
            return Err(refused("semantic snapshot exceeds the inspection limit"));
        }
        if crate::admission::digest(&bytes) != *expected {
            return Err(refused(
                "semantic snapshot does not match the report's recorded digest",
            ));
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| refused("semantic snapshot read timed out"))??;
    Ok(bytes)
}

/// One current-caller snapshot read and one bounded inspection slot for the four
/// recorded heads. It does not turn the shared store into per-trial visibility.
pub(crate) async fn inspect_batch(
    report: crate::api::RunInspection,
    artifacts: &ArtifactClient,
) -> Result<Vec<Option<RunHistory>>, ToolError> {
    if trial_index(&report.document, None)?.is_none() {
        return Err(refused("this simulation has no paired batch"));
    }
    let mut heads = Vec::new();
    for index in 0..4 {
        let mut document = report.document.clone();
        select_trial(&mut document, Some(&format!("trial-{index:04}")))?;
        heads.push(binding(&document)?);
    }
    let (snapshot, expected, _) = &heads[0];
    if heads
        .iter()
        .any(|(id, sha, _)| id != snapshot || sha != expected)
    {
        return Err(refused("paired snapshot bindings disagree"));
    }
    let bytes = snapshot_bytes(*snapshot, expected, artifacts).await?;
    let permit = INSPECTIONS
        .clone()
        .try_acquire_owned()
        .map_err(|_| refused("native history inspection is busy; retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        project_heads(report.report, heads, &bytes)
    })
    .await
    .map_err(|_| refused("native batch history inspection could not complete"))
}

fn project_heads(
    report: ArtifactId,
    heads: Vec<(ArtifactId, Digest, Point)>,
    bytes: &[u8],
) -> Vec<Option<RunHistory>> {
    heads
        .into_iter()
        .map(|(snapshot, expected, point)| {
            project(report, snapshot, expected, point, point, bytes).ok()
        })
        .collect()
}

fn binding(document: &Value) -> Result<(ArtifactId, Digest, Point), ToolError> {
    if document["executables"]["axionomyRevision"] != crate::facts::AXIONOMY_REVISION {
        return Err(refused(
            "this report requires another pinned Axionomy engine revision",
        ));
    }
    let snapshot: ArtifactId =
        serde_json::from_value(document["outputs"]["semanticSnapshot"]["artifact"].clone())
            .map_err(|_| refused("this report has no retained semantic snapshot"))?;
    let expected: Digest =
        serde_json::from_value(document["outputs"]["semanticSnapshot"]["sha256"].clone())
            .map_err(|_| refused("this report has no semantic snapshot digest"))?;
    if document["physical"]["semanticSnapshotSha256"] != expected.as_str() {
        return Err(refused("report snapshot bindings disagree"));
    }
    let point: Point = serde_json::from_value(document["physical"]["mission"]["point"].clone())
        .map_err(|_| refused("this report has no recorded native semantic point"))?;
    if point.step > MAX_STEPS {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    Ok((snapshot, expected, point))
}

fn project(
    report: ArtifactId,
    snapshot: ArtifactId,
    expected: Digest,
    recorded: Point,
    point: Point,
    bytes: &[u8],
) -> anyhow::Result<RunHistory> {
    let engine = Engine::new(Store::from_bytes(bytes)?)?;
    project_engine(
        &engine,
        report,
        snapshot,
        expected,
        recorded,
        point,
        bytes.len(),
    )
}

fn project_engine(
    engine: &Engine,
    report: ArtifactId,
    snapshot: ArtifactId,
    expected: Digest,
    recorded: Point,
    point: Point,
    snapshot_bytes: usize,
) -> anyhow::Result<RunHistory> {
    engine.reach(point)?;
    let package = axionomy_studio_api::packages(engine)
        .map_err(|_| anyhow::anyhow!("native packages unavailable"))?
        .packages
        .into_iter()
        .find(|package| {
            package
                .refs
                .iter()
                .any(|reference| reference.point.point() == recorded)
        })
        .ok_or_else(|| anyhow::anyhow!("recorded point has no native package ref"))?;
    let histories = axionomy_studio_api::histories(engine, &package.name)
        .map_err(|_| anyhow::anyhow!("native history unavailable"))?;
    anyhow::ensure!(
        histories.segments.len() <= 4 * (MAX_STEPS as usize + 1),
        "native history exceeds segment bound"
    );
    let belongs = histories.segments.iter().any(|segment| {
        let tip = segment.tip.point();
        point.step <= tip.step && engine.ancestor(tip, point.step).is_ok_and(|at| at == point)
    });
    anyhow::ensure!(
        belongs,
        "selected point is not in this native package history"
    );
    let document = engine.draw(point)?;
    anyhow::ensure!(
        document.frames.len() == point.step as usize,
        "native document does not reach the recorded point"
    );
    let ancestors = (0..=point.step)
        .map(|step| {
            engine
                .ancestor(point, step)
                .map(|point| axionomy_studio_api::PointId::from(point).to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let result = RunHistory {
        report,
        snapshot,
        snapshot_sha256: expected,
        snapshot_bytes: snapshot_bytes as u64,
        engine_revision: crate::facts::AXIONOMY_REVISION
            .to_owned()
            .try_into()
            .expect("pinned engine revision"),
        document: serde_json::to_value(document)?,
        package: serde_json::to_value(package)?,
        histories: serde_json::to_value(histories)?,
        point: axionomy_studio_api::PointId::from(point).to_string(),
        recorded_point: axionomy_studio_api::PointId::from(recorded).to_string(),
        ancestors,
    };
    let value = serde_json::to_value(&result)?;
    anyhow::ensure!(
        crate::runs::browser_exact(&value),
        "native projection has a browser-inexact number"
    );
    anyhow::ensure!(
        serde_json::to_vec(&value)?.len() <= RESPONSE_LIMIT,
        "native projection exceeds response bound"
    );
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report() -> Value {
        json!({"executables":{"axionomyRevision":crate::facts::AXIONOMY_REVISION},
            "outputs":{"semanticSnapshot":{"artifact":"019a5b30-0000-7000-8000-000000000001","sha256":"ab".repeat(32)}},
            "physical":{"semanticSnapshotSha256":"ab".repeat(32),"mission":{"point":{"run":"run-00000000000000000000000000000001","step":2}}}})
    }

    #[test]
    fn batch_trial_selection_uses_its_actual_recorded_head_without_hiding_siblings() {
        let mut value = report();
        let original = value["physical"]["mission"]["point"].clone();
        value["physical"]["mission"]["semanticSnapshotVisibility"] =
            json!("caller_owned_batch_all_four_live_refs");
        value["physical"]["mission"]["trials"] = json!(
            (0..4)
                .map(|index| json!({
                    "trialId":format!("trial-{index:04}"),
                    "point":{"run":format!("run-{:032x}",index+1),"step":index+2}
                }))
                .collect::<Vec<_>>()
        );
        select_trial(&mut value, Some("trial-0003")).unwrap();
        let (_, _, point) = binding(&value).unwrap();
        assert_eq!(point.step, 5);
        assert_ne!(value["physical"]["mission"]["point"], original);
        assert_eq!(
            value["physical"]["mission"]["trials"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        assert!(select_trial(&mut value, Some("trial-9999")).is_err());
        let mut single = report();
        assert!(select_trial(&mut single, Some("trial-0000")).is_err());
        select_trial(&mut single, None).unwrap();
    }

    /// Synthetic economic fixture: proves native projection, not a physical simulation.
    #[test]
    fn original_native_store_projects_real_exchanges_receipts_and_account_changes() {
        use axionomy::{Quantity, Rate, basket, path, paths};
        use axionomy_engine::{Contents, Version};
        let engine = Engine::new(Store::memory().unwrap()).unwrap();
        let economy = paths::EconomyBuilder::new()
            .account(path!("source"), basket([(path!("token"), 2)]).into())
            .account(path!("destination"), basket([]).into())
            .rate(
                path!("transfer"),
                Rate::new()
                    .consume(path!("from"), basket([(path!("token"), 1)]))
                    .produce(path!("to"), basket([(path!("token"), 1)])),
            )
            .build()
            .unwrap();
        let initial = engine.author(economy).unwrap();
        let final_point = engine
            .apply(
                initial,
                &[paths::Exchange::new(path!("transfer"), Quantity::new(1))
                    .bind(path!("from"), path!("source"))
                    .bind(path!("to"), path!("destination"))],
            )
            .unwrap();
        engine.refer(&path!("fixture/head"), final_point).unwrap();
        let alternative = engine
            .apply(
                initial,
                &[paths::Exchange::new(path!("transfer"), Quantity::new(2))
                    .bind(path!("from"), path!("source"))
                    .bind(path!("to"), path!("destination"))],
            )
            .unwrap();
        engine
            .refer(&path!("fixture/alternative"), alternative)
            .unwrap();
        // Native sibling selection preserves a shared ancestor in the current
        // trial, resolves an actual sibling, and leaves unrecorded branches semantic-only.
        assert_eq!(
            recorded_trajectory(&engine, &[final_point, alternative], 0, alternative),
            Some(1)
        );
        assert_eq!(
            recorded_trajectory(&engine, &[final_point, alternative], 1, initial),
            Some(1)
        );
        assert_eq!(
            recorded_trajectory(&engine, &[final_point], 0, alternative),
            None
        );
        let mut missing_point = alternative;
        missing_point.step += 100;
        assert_eq!(
            recorded_trajectory(&engine, &[final_point, alternative], 0, missing_point),
            None
        );
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("snapshot.redb");
        let exported = Store::open(&file).unwrap();
        engine
            .export(
                &path!("fixture"),
                Version {
                    major: 0,
                    minor: 1,
                    patch: 0,
                },
                Contents {
                    refs: vec![path!("fixture/head"), path!("fixture/alternative")],
                    definitions: vec![],
                },
                &exported,
            )
            .unwrap();
        drop(exported);
        let bytes = std::fs::read(&file).unwrap();
        let artifact =
            serde_json::from_value(json!("019a5b30-0000-7000-8000-000000000001")).unwrap();
        let projected = project(
            artifact,
            artifact,
            crate::admission::digest(&bytes),
            final_point,
            final_point,
            &bytes,
        )
        .unwrap();
        assert_eq!(projected.ancestors.len(), 2);
        assert_eq!(projected.document["frames"].as_array().unwrap().len(), 1);
        assert!(
            projected.document["frames"][0]["exchange"]["rate"]["key"]
                .as_str()
                .unwrap()
                .ends_with("/rate/transfer")
        );
        assert!(
            !projected.document["frames"][0]["receipt"]["deltas"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(projected.point, projected.ancestors[1]);
        assert_eq!(projected.package["name"], "fixture");
        let alternate = project(
            artifact,
            artifact,
            crate::admission::digest(&bytes),
            final_point,
            alternative,
            &bytes,
        )
        .unwrap();
        assert_ne!(alternate.point, alternate.recorded_point);
        assert_ne!(
            alternate.document["frames"][0]["exchange"],
            projected.document["frames"][0]["exchange"]
        );
        assert_eq!(alternate.recorded_point, projected.point);
        // A batch uses one inspection slot for the actual heads. One unavailable
        // head must not consume the other panels or borrow a sibling's result.
        let mut missing = final_point;
        missing.step += 100;
        let digest = crate::admission::digest(&bytes);
        let views = project_heads(
            artifact,
            vec![
                (artifact, digest.clone(), final_point),
                (artifact, digest.clone(), alternative),
                (artifact, digest.clone(), final_point),
                (artifact, digest, missing),
            ],
            &bytes,
        );
        assert_eq!(views.len(), 4);
        assert_eq!(
            views[0].as_ref().unwrap().recorded_point,
            projected.recorded_point
        );
        assert_eq!(views[1].as_ref().unwrap().recorded_point, alternate.point);
        assert!(views[2].is_some());
        assert!(views[3].is_none());

        assert!(
            project(
                artifact,
                artifact,
                crate::admission::digest(b"bad"),
                final_point,
                final_point,
                b"bad"
            )
            .is_err()
        );
    }

    #[test]
    fn snapshot_digest_point_and_engine_are_bound_before_native_inspection() {
        let mut value = report();
        assert!(binding(&value).is_ok());
        value["physical"]["semanticSnapshotSha256"] = json!("cd".repeat(32));
        assert!(binding(&value).is_err());
        let mut value = report();
        value["physical"]["mission"]["point"]["step"] = json!(129);
        assert!(binding(&value).is_err());
        let mut value = report();
        value["executables"]["axionomyRevision"] = json!("cd".repeat(20));
        assert!(binding(&value).is_err());
    }

    #[test]
    fn missing_member_or_point_does_not_fabricate_a_history() {
        let mut value = report();
        value["outputs"] = json!({});
        assert!(binding(&value).is_err());
        let mut value = report();
        value["physical"]["mission"]["point"] = Value::Null;
        assert!(binding(&value).is_err());
    }
}
