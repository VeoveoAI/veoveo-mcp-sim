//! Project the task's native delivery ledger through Studio without changing its Artifact.
use super::*;
use crate::api::{NexusTimelineMove, NexusTimelineObservation, RunInspection};
use anyhow::{Context as _, ensure};
use axionomy::paths;
#[cfg(test)]
use axionomy::{Quantity, path};
use axionomy_engine::{CandidatesPath, Contents, PackagePath, Version};
use axionomy_store::{DefinitionPath, RefPath, Target};
use axionomy_studio_api::PointId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use veoveo_types::TaskId;

pub(crate) mod origins;

const MAX_OBSERVATIONS: usize = 4;
const MAX_MOVES: usize = 32;

/// A native fork point has an exact physical boundary only at tick zero or
/// after the last receipt committed at its tick.
pub(crate) fn receipt_boundary_tick(
    point: &str,
    initial: &str,
    observations: &[NexusTimelineObservation],
    moves: &[NexusTimelineMove],
) -> anyhow::Result<u32> {
    if point == initial {
        return Ok(0);
    }
    let events = || {
        observations
            .iter()
            .map(|fact| (&fact.point, fact.tick))
            .chain(moves.iter().map(|fact| (&fact.point, fact.tick)))
    };
    let (_, tick) = events()
        .find(|(event, _)| event.as_str() == point)
        .context("the native point has no verified physics boundary")?;
    let selected: PointId = point.parse()?;
    ensure!(
        !events().any(|(point, event_tick)| event_tick == tick
            && point
                .parse::<PointId>()
                .is_ok_and(|other| other.point().step > selected.point().step)),
        "the native point is within several receipts recorded at one physics tick"
    );
    Ok(tick)
}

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
            sets.len() <= 8
                && sets.iter().collect::<BTreeSet<_>>().len() == sets.len()
                && sets.iter().all(|path| path.as_str().starts_with(&prefix)),
            "select up to eight distinct candidate sets from the opening package"
        );
        sets.iter()
            .map(|path| Ok(format!("candidates/{path}").parse()?))
            .collect()
    }
}

#[derive(Deserialize)]
struct RecordedObservation {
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
    observations: Vec<RecordedObservation>,
}

/// Only call after the native projection has checked every observation receipt.
pub(crate) fn observation_receipt(
    report: &RunInspection,
    point: &str,
    entity: &str,
    tick: u32,
) -> anyhow::Result<Value> {
    let mission: Mission = serde_json::from_value(report.document["physical"]["mission"].clone())?;
    mission
        .observations
        .into_iter()
        .find(|fact| {
            fact.entity == entity
                && fact.tick == tick
                && PointId::from(fact.point).to_string() == point
        })
        .map(|fact| fact.receipt)
        .context("missing checked native observation receipt")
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

pub(crate) async fn inspect(
    report: RunInspection,
    selected_point: Option<String>,
    artifacts: &ArtifactClient,
) -> Result<RunTimeline, ToolError> {
    let [history] = project_prepared(
        INSPECTIONS.clone(),
        [prepare(report, selected_point, artifacts).await],
    )
    .await;
    history
}

pub(crate) async fn inspect_comparison(
    parent: RunInspection,
    fork_point: String,
    child: RunInspection,
    artifacts: &ArtifactClient,
) -> [Result<RunTimeline, ToolError>; 2] {
    let (parent, child) = tokio::join!(
        prepare(parent, Some(fork_point), artifacts),
        prepare(child, None, artifacts),
    );
    project_prepared(INSPECTIONS.clone(), [parent, child]).await
}

struct PreparedInspection {
    report: RunInspection,
    snapshot: ArtifactId,
    expected: Digest,
    producer: Option<GitRevision>,
    selected: Option<Point>,
    bytes: Vec<u8>,
}

async fn prepare(
    report: RunInspection,
    selected_point: Option<String>,
    artifacts: &ArtifactClient,
) -> Result<PreparedInspection, ToolError> {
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
    let run: TaskId = serde_json::from_value(report.document["taskId"].clone())
        .map_err(|_| refused("native report task is unavailable"))?;
    let bytes = snapshot_bytes_for(snapshot, &expected, artifacts, Some(run)).await?;
    Ok(PreparedInspection {
        report,
        snapshot,
        expected,
        producer,
        selected,
        bytes,
    })
}

async fn project_prepared<const N: usize>(
    inspections: Arc<Semaphore>,
    prepared: [Result<PreparedInspection, ToolError>; N],
) -> [Result<RunTimeline, ToolError>; N] {
    project_prepared_with(inspections, prepared, PreparedInspection::project)
        .await
        .map(|side| side.map_err(inspection_rejection))
}

async fn project_prepared_with<const N: usize, T: Send + 'static>(
    inspections: Arc<Semaphore>,
    prepared: [Result<PreparedInspection, ToolError>; N],
    project: fn(PreparedInspection) -> Result<T, ToolError>,
) -> [Result<T, ToolError>; N] {
    let acquired = prepared
        .iter()
        .any(Result::is_ok)
        .then(|| inspections.try_acquire_owned());
    let Some(Ok(permit)) = acquired else {
        if acquired.is_some() {
            log_history_failure(
                "nexus_inspection_capacity",
                HistoryFailure::class("busy"),
                None,
            );
        }
        return prepared.map(|side| {
            side.and_then(|_| {
                Err(EvidenceFailure::Indeterminate
                    .tool("native history inspection is busy; retry shortly"))
            })
        });
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        prepared.map(|side| side.and_then(project))
    })
    .await
    {
        Ok(projected) => projected,
        Err(_) => {
            log_history_failure(
                "nexus_blocking_join",
                HistoryFailure::class("blocking_task_failed"),
                None,
            );
            std::array::from_fn(|_| {
                Err(EvidenceFailure::Indeterminate
                    .tool("native snapshot inspection could not complete"))
            })
        }
    }
}

impl PreparedInspection {
    fn project(self) -> Result<RunTimeline, ToolError> {
        project_nexus(
            self.report.report,
            self.snapshot,
            self.expected,
            self.producer,
            &self.report.document,
            self.selected,
            &self.bytes,
        )
        .map_err(|_| {
            log_history_failure(
                "nexus_projection",
                HistoryFailure::class("projection_unavailable"),
                None,
            );
            refused("native snapshot does not contain the report's inspectable history")
        })
    }

    fn project_with_tip(self) -> Result<ProjectedInspection, ToolError> {
        project_native(
            self.report.report,
            self.snapshot,
            self.expected,
            self.producer,
            &self.report.document,
            ProjectionSelection {
                point: self.selected,
                include_tip: true,
            },
            &self.bytes,
        )
        .map_err(|error| {
            EvidenceFailure::checked(&error).tool("native history evidence is unavailable")
        })
    }
}

struct ProjectionSelection {
    point: Option<Point>,
    include_tip: bool,
}

struct ProjectedInspection {
    timeline: RunTimeline,
    tip_ancestors: Vec<String>,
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
    Ok(project_native(
        report,
        snapshot,
        expected,
        producer_revision,
        document,
        ProjectionSelection {
            point: selected,
            include_tip: false,
        },
        bytes,
    )?
    .timeline)
}

fn project_native(
    report: ArtifactId,
    snapshot: ArtifactId,
    expected: Digest,
    producer_revision: Option<GitRevision>,
    document: &Value,
    selection: ProjectionSelection,
    bytes: &[u8],
) -> anyhow::Result<ProjectedInspection> {
    let task: TaskId = serde_json::from_value(document["taskId"].clone())?;
    let saved = &document["physical"]["mission"];
    let mission: Mission = serde_json::from_value(saved.clone())?;
    ensure!(
        mission.observations.len() <= MAX_OBSERVATIONS,
        "too many delivery facts"
    );
    let store = Store::from_bytes(bytes)?;
    let world = crate::nexus::ledger::NativeWorld::read(&store, task)?;
    let expected_meaning: crate::api::ObservationMeaning =
        serde_json::from_value(document["inputDigests"]["world"].clone())?;
    ensure!(
        world.meaning == expected_meaning
            && world.exchanges.len() <= MAX_OBSERVATIONS
            && !world.exchanges.is_empty(),
        "native event interpretation differs from the report"
    );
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
    let tip_ancestors = if selection.include_tip {
        ancestor_ids(&engine, recorded)?
    } else {
        Vec::new()
    };

    let mut refs = vec![head];
    let mut observations = Vec::new();
    let (mut previous_tick, mut previous_step) = (0, 0);
    for fact in mission.observations {
        let step = fact.point.step;
        ensure!(
            step > previous_step
                && step <= recorded.step
                && fact.tick >= previous_tick
                && fact.tick <= mission.last_tick
                && fact.tick > 0
                && fact.event == format!("observation/{}", fact.entity),
            "invalid native observation"
        );
        let exchange = world
            .exchanges
            .get(&fact.entity)
            .context("native observation has no admitted binding")?;
        let path: RefPath = format!("{package}/{}", fact.event).parse()?;
        ensure!(
            !refs.contains(&path)
                && fact.point == engine.ancestor(recorded, step)?
                && reader.reference(&path)? == Some(Target::Step(fact.point)),
            "observation ref does not name this run's point"
        );
        let observation = reader
            .definition(&format!("{path}/observation").parse()?)?
            .context("missing native observation")?;
        let (tick, _physical_fact, measured_exchange): (u32, Value, paths::Exchange) =
            serde_json::from_slice(&observation)?;
        ensure!(
            tick == fact.tick && &measured_exchange == exchange,
            "native observation has another physical tick"
        );

        let mut state = reader
            .state::<paths::Paths>(engine.ancestor(recorded, step - 1)?)?
            .context("missing receipt predecessor")?;
        let receipts = reader.replay(&mut state, fact.point.run, step - 1, step)?;
        let [receipt] = receipts.as_slice() else {
            anyhow::bail!("native point has no single observation receipt");
        };
        ensure!(
            receipt.exchange() == exchange && serde_json::to_value(receipt)? == fact.receipt,
            "native receipt differs from the observation"
        );
        previous_tick = fact.tick;
        previous_step = step;
        refs.push(path);
        observations.push(NexusTimelineObservation {
            entity: fact.entity,
            tick,
            point: PointId::from(fact.point).to_string(),
        });
    }
    ensure!(
        reader
            .refs(&format!("{package}/observation/"), MAX_OBSERVATIONS + 1)?
            .len()
            == observations.len(),
        "native task has an unbound observation ref"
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
        (recorded, mission.last_tick),
        move_values,
        &world,
        &mut refs,
    )?;
    let mut cues = observations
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
        cues.len() == recorded.step as usize
            && cues.windows(2).all(|pair| {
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
        selection.point.unwrap_or(recorded),
        bytes.len(),
        ProjectionExtent::Selected,
    )?;
    result.nexus_meaning = Some(world.meaning);
    result.nexus_observations = Some(observations);
    result.nexus_moves = Some(moves);
    validate_projection(&result)?;
    Ok(ProjectedInspection {
        timeline: result,
        tip_ancestors,
    })
}

fn move_points(
    engine: &Engine,
    reader: &axionomy_store::Reader,
    package: &PackagePath,
    tip: (Point, u32),
    values: &[Value],
    world: &crate::nexus::ledger::NativeWorld,
    refs: &mut Vec<RefPath>,
) -> anyhow::Result<Vec<NexusTimelineMove>> {
    let (recorded, last_tick) = tip;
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
            !world
                .exchanges
                .values()
                .any(|exchange| exchange.rate() == receipt.exchange().rate())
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

#[cfg(test)]
mod tests {
    use super::*;
    use axionomy::{Rate, basket};
    use serde_json::json;

    fn retained_history() -> (PreparedInspection, Point, Point) {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("snapshot.redb");
        let store = Store::open(&file).unwrap();
        let engine = Engine::new(store.clone()).unwrap();
        let economy = paths::EconomyBuilder::new()
            .account(path!("source"), basket([(path!("token"), 1)]).into())
            .account(path!("destination"), basket([]).into())
            .rate(
                path!("transfer"),
                Rate::new()
                    .consume(path!("from"), basket([(path!("token"), 1)]))
                    .produce(path!("to"), basket([(path!("token"), 1)])),
            )
            .build()
            .unwrap();
        let root = engine.author(economy).unwrap();
        let exchange = paths::Exchange::new(path!("transfer"), Quantity::new(1))
            .bind(path!("from"), path!("source"))
            .bind(path!("to"), path!("destination"));
        let head = engine.apply(root, std::slice::from_ref(&exchange)).unwrap();
        let task = TaskId::new();
        engine
            .refer(&format!("runs/{task}/head").parse().unwrap(), head)
            .unwrap();
        engine
            .refer(
                &format!("runs/{task}/observation/actor").parse().unwrap(),
                head,
            )
            .unwrap();
        let world = crate::nexus::ledger::NativeWorld {
            meaning: crate::nexus::world::fixture::meaning(),
            exchanges: std::collections::BTreeMap::from([("actor".into(), exchange.clone())]),
        };
        crate::nexus::ledger::fixture_world(&store, task, &world).unwrap();
        let fact: DefinitionPath = format!("runs/{task}/observation/actor/observation")
            .parse()
            .unwrap();
        let bytes = serde_json::to_vec(&(1, json!({"fixture":true}), exchange)).unwrap();
        store
            .transact(axionomy_store::Durability::Immediate, move |txn| {
                txn.define(&fact, Some(&bytes))
            })
            .wait()
            .unwrap();
        let reader = store.read().unwrap();
        let mut state = reader.state::<paths::Paths>(root).unwrap().unwrap();
        let receipt = reader
            .replay(&mut state, head.run, root.step, head.step)
            .unwrap()
            .pop()
            .unwrap();
        drop(reader);
        drop(engine);
        drop(store);
        let bytes = std::fs::read(file).unwrap();
        let snapshot = ArtifactId::new();
        let expected = crate::admission::digest(&bytes);
        let document = json!({
            "backend": "nexus", "taskId": task,"inputDigests":{"world":world.meaning},
            "physical": {
                "semanticSnapshotSha256": expected,
                "mission": {"point": head, "lastTick": 1, "observations": [{"entity":"actor","event":"observation/actor","tick":1,"point":head,"receipt":receipt}]},
            },
            "outputs": {"semanticSnapshot": {"artifact": snapshot, "sha256": expected}},
        });
        let report = RunInspection {
            report: ArtifactId::new(),
            name: String::new(),
            created_at: String::new(),
            sha256: crate::admission::digest(&serde_json::to_vec(&document).unwrap()),
            document,
            replay_arguments: None,
            pose_recording: None,
            recording_geographic: false,
            task_input_reuse: None,
            review_uri: None,
        };
        let (snapshot, expected) = snapshot_member(&report.document).unwrap();
        let producer = producer_revision(&report.document).unwrap();
        (
            PreparedInspection {
                report,
                snapshot,
                expected,
                producer,
                selected: None,
                bytes,
            },
            root,
            head,
        )
    }

    #[tokio::test]
    async fn comparison_projects_both_snapshots_with_one_free_inspection_slot() {
        let slots = Arc::new(Semaphore::new(2));
        let _selected_timeline = slots.clone().try_acquire_owned().unwrap();
        let (mut parent, fork_point, parent_head) = retained_history();
        let (child, _, child_head) = retained_history();
        parent.selected = Some(fork_point);
        let [parent, child] = project_prepared(slots.clone(), [Ok(parent), Ok(child)]).await;
        let parent = parent.unwrap();
        let child = child.unwrap();
        assert_eq!(parent.point, PointId::from(fork_point).to_string());
        assert_eq!(
            parent.recorded_point,
            PointId::from(parent_head).to_string()
        );
        assert_eq!(child.point, PointId::from(child_head).to_string());
        assert_eq!(child.recorded_point, child.point);
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn comparison_refuses_prepared_snapshots_when_no_inspection_slot_is_free() {
        let slots = Arc::new(Semaphore::new(2));
        let _both = slots.clone().try_acquire_many_owned(2).unwrap();
        let (parent, _, _) = retained_history();
        let (child, _, _) = retained_history();
        for side in project_prepared(slots.clone(), [Ok(parent), Ok(child)]).await {
            assert!(matches!(side, Err(ToolError::Rejected(message))
                if message == "native history inspection is busy; retry shortly"));
        }
        assert_eq!(slots.available_permits(), 0);
    }

    #[tokio::test]
    async fn required_native_evidence_preserves_denial_during_saturation_and_recovers() {
        let slots = Arc::new(Semaphore::new(2));
        let both = slots.clone().try_acquire_many_owned(2).unwrap();
        let (prepared, _, _) = retained_history();
        let [denied, busy] = project_prepared_with(
            slots.clone(),
            [Err(refused("private fixture denial")), Ok(prepared)],
            PreparedInspection::project_with_tip,
        )
        .await;
        let class = |result: Result<ProjectedInspection, ToolError>| match result {
            Err(error) => EvidenceFailure::tool_error(&error),
            Ok(_) => panic!("no projection can proceed during saturation"),
        };
        assert_eq!(class(denied), EvidenceFailure::Unavailable);
        assert_eq!(class(busy), EvidenceFailure::Indeterminate);
        assert_eq!(slots.available_permits(), 0);
        drop(both);

        let (prepared, _, head) = retained_history();
        let [recovered] = project_prepared_with(
            slots.clone(),
            [Ok(prepared)],
            PreparedInspection::project_with_tip,
        )
        .await;
        assert_eq!(
            recovered.unwrap().timeline.point,
            PointId::from(head).to_string()
        );
        assert_eq!(slots.available_permits(), 2);
    }

    #[tokio::test]
    async fn comparison_preserves_independent_snapshot_admission_and_projection_failures() {
        let slots = Arc::new(Semaphore::new(1));
        let (child, _, child_head) = retained_history();
        let [denied, child] = project_prepared(
            slots.clone(),
            [
                Err(refused(
                    "semantic snapshot is unavailable or not readable by the caller",
                )),
                Ok(child),
            ],
        )
        .await;
        assert!(matches!(denied, Err(ToolError::Rejected(message))
            if message == "semantic snapshot is unavailable or not readable by the caller"));
        assert_eq!(child.unwrap().point, PointId::from(child_head).to_string());

        let (parent, _, parent_head) = retained_history();
        let (mut invalid, _, _) = retained_history();
        invalid.bytes = b"not a native snapshot".to_vec();
        let [invalid, parent] = project_prepared(slots.clone(), [Ok(invalid), Ok(parent)]).await;
        assert!(matches!(invalid, Err(ToolError::Rejected(message))
            if message == "native snapshot does not contain the report's inspectable history"));
        assert_eq!(
            parent.unwrap().point,
            PointId::from(parent_head).to_string()
        );
        assert_eq!(slots.available_permits(), 1);
    }
}
