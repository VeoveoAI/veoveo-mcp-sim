//! Project the task's native delivery ledger through Studio without changing its Artifact.
use super::*;
use crate::api::{NexusTimelineDelivery, NexusTimelineMove, RunInspection};
use anyhow::{Context as _, ensure};
use axionomy::{Quantity, path, paths};
use axionomy_engine::{CandidatesPath, Contents, PackagePath, Version};
use axionomy_store::{DefinitionPath, RefPath, Target};
use axionomy_studio_api::PointId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use veoveo_types::TaskId;

const MAX_DELIVERIES: usize = 4;
const MAX_MOVES: usize = 32;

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedMove {
    request: MoveRequest,
    point: PointId,
    effective_tick: u32,
    receipt: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveRequest {
    point: PointId,
    command_id: uuid::Uuid,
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
    let move_values = saved.get("nativeMoves").map_or(Ok(&[][..]), |value| {
        value
            .as_array()
            .map(Vec::as_slice)
            .context("invalid retained native moves")
    })?;
    let moves = move_points(
        &engine,
        &reader,
        &package,
        recorded,
        mission.last_tick,
        move_values,
        &mut refs,
    )?;
    let mut cues = deliveries
        .iter()
        .map(|delivery| (&delivery.point, delivery.tick, false))
        .chain(
            moves
                .iter()
                .map(|movement| (&movement.point, movement.tick, true)),
        )
        .map(|(point, tick, is_move)| -> anyhow::Result<_> {
            Ok((point.parse::<PointId>()?.point().step, tick, is_move))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    cues.sort_unstable();
    ensure!(
        cues.windows(2).all(|pair| {
            pair[0].0 < pair[1].0
                && pair[0].1 <= pair[1].1
                && !(pair[0].1 == pair[1].1 && pair[1].2)
        }),
        "native event order differs from the physics clock"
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
    result.nexus_moves = Some(moves);
    validate_projection(&result)?;
    Ok(result)
}

fn move_points(
    engine: &Engine,
    reader: &axionomy_store::Reader,
    package: &PackagePath,
    recorded: Point,
    last_tick: u32,
    values: &[Value],
    refs: &mut Vec<RefPath>,
) -> anyhow::Result<Vec<NexusTimelineMove>> {
    ensure!(values.len() <= MAX_MOVES, "too many retained native moves");
    let mut result = Vec::with_capacity(values.len());
    let mut previous_step = 0;
    for value in values {
        let movement: RecordedMove = serde_json::from_value(value.clone())?;
        let selected = movement.point.point();
        let before = movement.request.point.point();
        let reference: RefPath =
            format!("{package}/move/{}", movement.request.command_id).parse()?;
        ensure!(
            selected.step > previous_step
                && selected.step <= recorded.step
                && movement.effective_tick > 0
                && movement.effective_tick <= last_tick
                && selected == engine.ancestor(recorded, selected.step)?
                && before == engine.ancestor(recorded, selected.step - 1)?
                && !refs.contains(&reference)
                && reader.reference(&reference)? == Some(Target::Step(selected)),
            "a retained move is outside this run's native history"
        );
        let fact: Value = serde_json::from_slice(
            &reader
                .definition(&format!("{reference}/observation").parse()?)?
                .context("missing retained move observation")?,
        )?;
        ensure!(
            fact == *value,
            "the retained move observation differs from the report"
        );
        let mut state = reader
            .state::<paths::Paths>(before)?
            .context("missing native move predecessor")?;
        let receipts = reader.replay(&mut state, selected.run, before.step, selected.step)?;
        let [receipt] = receipts.as_slice() else {
            anyhow::bail!("the native move has no single receipt")
        };
        ensure!(
            receipt.exchange().rate() != &path!("deliver")
                && serde_json::to_value(receipt)? == movement.receipt,
            "a native move changed its receipt"
        );
        previous_step = selected.step;
        refs.push(reference);
        result.push(NexusTimelineMove {
            point: movement.point.to_string(),
            tick: movement.effective_tick,
        });
    }
    ensure!(
        reader
            .refs(&format!("{package}/move/"), MAX_MOVES + 1)?
            .len()
            == result.len(),
        "native task has an unbound move ref"
    );
    Ok(result)
}
