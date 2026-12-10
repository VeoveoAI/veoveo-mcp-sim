//! Project the task's native delivery ledger through Studio without changing its Artifact.
use super::*;
use crate::api::{NexusTimelineDelivery, RunInspection};
use anyhow::{Context as _, ensure};
use axionomy::{Quantity, path, paths};
use axionomy_engine::{CandidatesPath, Contents, PackagePath, Version};
use axionomy_store::{DefinitionPath, RefPath, Target};
use axionomy_studio_api::PointId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use veoveo_types::TaskId;

const MAX_DELIVERIES: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EconomyDescription {
    pub name: PackagePath,
    pub candidate_sets: Vec<CandidatesPath>,
}

impl EconomyDescription {
    pub fn definitions(&self) -> anyhow::Result<Vec<DefinitionPath>> {
        let prefix = format!("{}/", self.name);
        let sets = &self.candidate_sets;
        ensure!(
            !sets.is_empty()
                && sets.len() <= 8
                && sets.iter().collect::<BTreeSet<_>>().len() == sets.len()
                && sets.iter().all(|path| path.as_str().starts_with(&prefix)),
            "select one to eight distinct candidate sets from the opening package"
        );
        sets.iter()
            .map(|path| Ok(format!("candidates/{path}").parse()?))
            .collect()
    }
}

#[derive(Deserialize)]
struct RecordedDelivery {
    entity: String,
    event: String,
    tick: u32,
    point: Point,
    receipt: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mission {
    last_tick: u32,
    deliveries: Vec<RecordedDelivery>,
}

pub(super) async fn inspect(
    report: RunInspection,
    selected_point: Option<String>,
    artifacts: &ArtifactClient,
) -> Result<RunTimeline, ToolError> {
    let (snapshot, expected) = snapshot_member(&report.document)?;
    let producer = producer_revision(&report.document)?;
    let selected = selected_point
        .map(|point| {
            point
                .parse::<PointId>()
                .map(|point| point.point())
                .map_err(|_| refused("invalid native semantic point"))
        })
        .transpose()?;
    if selected.is_some_and(|point| point.step > MAX_STEPS) {
        return Err(refused("native history exceeds this viewer's step limit"));
    }
    let bytes = snapshot_bytes(snapshot, &expected, artifacts).await?;
    let permit = INSPECTIONS
        .clone()
        .try_acquire_owned()
        .map_err(|_| refused("native history inspection is busy; retry shortly"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        project_nexus(
            report.report,
            snapshot,
            expected,
            producer,
            &report.document,
            selected,
            &bytes,
        )
        .map_err(|_| refused("native snapshot does not contain the report's inspectable history"))
    })
    .await
    .map_err(|_| refused("native snapshot inspection could not complete"))?
}

pub(crate) fn project_nexus(
    report: ArtifactId,
    snapshot: ArtifactId,
    expected: Digest,
    producer_revision: Option<GitRevision>,
    document: &Value,
    selected: Option<Point>,
    bytes: &[u8],
) -> anyhow::Result<RunTimeline> {
    let task: TaskId = serde_json::from_value(document["taskId"].clone())?;
    let saved = &document["physical"]["mission"];
    let mission: Mission = serde_json::from_value(saved.clone())?;
    ensure!(
        mission.deliveries.len() <= MAX_DELIVERIES,
        "too many delivery facts"
    );
    let store = Store::from_bytes(bytes)?;
    let engine = Engine::new(store.clone())?;
    let reader = store.read()?;
    let package: PackagePath = format!("runs/{task}").parse()?;
    let head: RefPath = format!("{package}/head").parse()?;
    let recorded = engine.referred(&head)?;
    ensure!(
        recorded.step <= MAX_STEPS,
        "native history exceeds this viewer's step limit"
    );
    if let Some(recorded_in_report) = saved.get("point") {
        let point: Point = serde_json::from_value(recorded_in_report.clone())?;
        ensure!(point == recorded, "native head differs from report");
    }
    engine.reach(recorded)?;

    let mut refs = vec![head];
    let mut deliveries = Vec::new();
    let (mut previous_tick, mut previous_step) = (0, 0);
    for fact in mission.deliveries {
        let step = fact.point.step;
        ensure!(
            step > previous_step
                && step <= recorded.step
                && fact.tick >= previous_tick
                && fact.tick <= mission.last_tick
                && fact.tick > 0
                && fact.event == format!("delivery/{}", fact.entity),
            "invalid observed delivery"
        );
        let account: axionomy::AccountPath = format!("rover/{}", fact.entity).parse()?;
        let path: RefPath = format!("{package}/{}", fact.event).parse()?;
        ensure!(
            !refs.contains(&path)
                && fact.point == engine.ancestor(recorded, step)?
                && reader.reference(&path)? == Some(Target::Step(fact.point)),
            "delivery ref does not name this run's point"
        );
        let observation = reader
            .definition(&format!("{path}/observation").parse()?)?
            .context("missing delivery observation")?;
        let (tick, _physical_fact): (u32, Value) = serde_json::from_slice(&observation)?;
        ensure!(
            tick == fact.tick,
            "native observation has another physical tick"
        );

        let mut state = reader
            .state::<paths::Paths>(engine.ancestor(recorded, step - 1)?)?
            .context("missing receipt predecessor")?;
        let receipts = reader.replay(&mut state, fact.point.run, step - 1, step)?;
        let [receipt] = receipts.as_slice() else {
            anyhow::bail!("native point has no single delivery receipt");
        };
        let exchange =
            paths::Exchange::new(path!("deliver"), Quantity::new(1)).bind(path!("rover"), account);
        ensure!(
            receipt.exchange() == &exchange && serde_json::to_value(receipt)? == fact.receipt,
            "native receipt differs from the observed delivery"
        );
        previous_tick = fact.tick;
        previous_step = step;
        refs.push(path);
        deliveries.push(NexusTimelineDelivery {
            entity: fact.entity,
            tick,
            point: PointId::from(fact.point).to_string(),
        });
    }
    ensure!(
        reader
            .refs(&format!("{package}/delivery/"), MAX_DELIVERIES + 1)?
            .len()
            == deliveries.len(),
        "native task has an unbound delivery ref"
    );
    drop(reader);
    let copy = Store::memory()?;
    let definitions = match saved.get("nativeEconomy") {
        Some(description) => {
            serde_json::from_value::<EconomyDescription>(description.clone())?.definitions()?
        }
        None => Vec::new(),
    };
    engine.export(
        &package,
        Version {
            major: 1,
            minor: 0,
            patch: 0,
        },
        Contents { refs, definitions },
        &copy,
    )?;
    let mut result = project_engine(
        &Engine::new(copy)?,
        report,
        SnapshotBinding {
            snapshot,
            expected,
            recorded,
            producer_revision,
        },
        selected.unwrap_or(recorded),
        bytes.len(),
        ProjectionExtent::Selected,
    )?;
    result.nexus_deliveries = Some(deliveries);
    validate_projection(&result)?;
    Ok(result)
}
