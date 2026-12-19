//! One native Axionomy transaction binds a checked event or command to its receipt.
use super::economy::{AppliedMove, ApplyMove, Authored, RouteOrigin};
use crate::api::{ObservationMeaning, live::AppliedReroute};
use anyhow::{Context, Result, ensure};
use axionomy::paths;
use axionomy_store::{Checkpoints, Durability, Point, Selection, State, Store, Target};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
use veoveo_types::TaskId;

pub(super) struct Ledger {
    store: Store,
    task: TaskId,
}

/// Public native interpretation recorded at opening. No Lore locators or
/// private graph participants are part of this record or its exported snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NativeWorld {
    pub meaning: ObservationMeaning,
    pub exchanges: BTreeMap<String, paths::Exchange>,
}
impl NativeWorld {
    fn path(task: TaskId) -> Result<axionomy_store::DefinitionPath> {
        Ok(format!("runs/{task}/world").parse()?)
    }
    pub(crate) fn read(store: &Store, task: TaskId) -> Result<Self> {
        let bytes = store
            .read()?
            .definition(&Self::path(task)?)?
            .context("native world declaration is missing")?;
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ObservationEvent {
    pub entity: String,
    pub event: String,
    pub tick: u32,
    pub point: Point,
    pub receipt: paths::Receipt,
}

impl Ledger {
    pub fn engine(&self) -> Result<axionomy_engine::Engine> {
        Ok(axionomy_engine::Engine::new(self.store.clone())?)
    }
    pub fn open(
        file: &Path,
        task: TaskId,
        authored: &Authored,
        world: &NativeWorld,
    ) -> Result<Self> {
        let store = Store::open(file)?;
        let head = format!("runs/{task}/head").parse()?;
        if store.read()?.reference(&head)?.is_none() {
            let opening = authored.install(&store)?;
            let definition = NativeWorld::path(task)?;
            let bytes = serde_json::to_vec(world)?;
            store
                .transact(Durability::Immediate, move |txn| {
                    txn.compare_and_set_ref(&head, None, Some(Target::Step(opening)))?;
                    txn.define(&definition, Some(&bytes))
                })
                .wait()?;
        }
        ensure!(
            NativeWorld::read(&store, task)? == *world,
            "retained native world differs from the admitted world"
        );
        Ok(Self { store, task })
    }
    pub fn head(&self) -> Result<Point> {
        let live = format!("runs/{}/head", self.task).parse()?;
        match self.store.read()?.reference(&live)? {
            Some(Target::Step(point)) => Ok(point),
            _ => anyhow::bail!("run is missing its native head"),
        }
    }
    pub fn fork(
        file: &Path,
        task: TaskId,
        source: &super::fork::Evidence,
        events: &[ObservationEvent],
        moves: &[AppliedMove],
        authored: &Authored,
        world: &NativeWorld,
    ) -> Result<Self> {
        let parent = source.binding.parent_task;
        let selected = source.point;
        let original = Store::from_bytes(&source.snapshot)?;
        ensure!(
            NativeWorld::read(&original, parent)? == *world,
            "the inherited world interpretation differs"
        );
        let store = Store::open(file)?;
        let reader = original.read()?;
        ensure!(
            reader.last_step(selected.run)? == Some(selected.step),
            "the selected point is inside a retained native segment"
        );
        let mut inherited = Vec::with_capacity(events.len() + moves.len());
        for (event, point) in events
            .iter()
            .map(|event| (event.event.clone(), event.point))
            .chain(
                moves
                    .iter()
                    .map(|event| (event.event(), event.point.point())),
            )
        {
            let parent_fact = format!("runs/{parent}/{event}/observation").parse()?;
            let fact = reader
                .definition(&parent_fact)?
                .context("missing inherited observation")?;
            let event = format!("runs/{task}/{event}");
            inherited.push((
                event.parse()?,
                format!("{event}/observation").parse()?,
                point,
                fact,
            ));
        }
        drop(reader);
        original
            .export(
                Selection {
                    points: vec![selected],
                    ..Selection::default()
                },
                &store,
            )
            .wait()?;
        authored.install(&store)?;
        let head = format!("runs/{task}/head").parse()?;
        let definition = NativeWorld::path(task)?;
        let bytes = serde_json::to_vec(world)?;
        store
            .transact(Durability::Immediate, move |txn| {
                txn.compare_and_set_ref(&head, None, Some(Target::Step(selected)))?;
                txn.define(&definition, Some(&bytes))?;
                for (event, fact, point, bytes) in inherited {
                    txn.compare_and_set_ref(&event, None, Some(Target::Step(point)))?;
                    txn.define(&fact, Some(&bytes))?;
                }
                Ok(())
            })
            .wait()?;
        Ok(Self { store, task })
    }
    fn existing(&self, event: &str) -> Result<Option<(Point, Vec<u8>)>> {
        let reader = self.store.read()?;
        let reference = format!("runs/{}/{event}", self.task);
        match reader.reference(&reference.parse()?)? {
            None => Ok(None),
            Some(Target::Step(point)) => Ok(Some((
                point,
                reader
                    .definition(&format!("{reference}/observation").parse()?)?
                    .context("missing native command observation")?,
            ))),
            _ => anyhow::bail!("native event has an invalid ref"),
        }
    }
    fn commit<T>(
        &self,
        event: &str,
        from: Point,
        exchange: paths::Exchange,
        record: impl FnOnce(Point, paths::Receipt) -> Result<(T, Vec<u8>)>,
    ) -> Result<T> {
        ensure!(
            self.head()? == from,
            "the native head changed before application"
        );
        let mut state: State<paths::Paths> = self
            .store
            .read()?
            .state(from)?
            .context("native head lacks state")?;
        let before = state.tree.clone();
        let receipt = state.apply(exchange)?;
        let point = Point {
            run: self.store.mint_run(),
            step: from.step.checked_add(1).context("native point overflow")?,
        };
        let (result, facts) = record(point, receipt.clone())?;
        let root = format!("runs/{}", self.task);
        let live = format!("{root}/head").parse()?;
        let key = format!("{root}/{event}").parse()?;
        let fact_key = format!("{root}/{event}/observation").parse()?;
        self.store
            .transact(Durability::Immediate, move |txn| {
                txn.compare_and_set_ref(
                    &live,
                    Some(Target::Step(from)),
                    Some(Target::Step(point)),
                )?;
                txn.compare_and_set_ref(&key, None, Some(Target::Step(point)))?;
                txn.create_run::<paths::Paths>(
                    point.run,
                    Some(from),
                    from.step,
                    &before,
                    Checkpoints::EveryStep,
                )?;
                txn.put_step(point, &receipt, Some(&state.tree))?;
                txn.define(&fact_key, Some(&facts))?;
                txn.finish(point, None)
            })
            .wait()?;
        Ok(result)
    }
    pub fn post(
        &self,
        entity: &str,
        tick: u32,
        measurement: &impl Serialize,
        exchange: &paths::Exchange,
    ) -> Result<ObservationEvent> {
        let event = format!("observation/{entity}");
        let facts = serde_json::to_vec(&(tick, measurement, exchange))?;
        if let Some((point, recorded)) = self.existing(&event)? {
            ensure!(
                recorded == facts,
                "observation identity was already used for different inputs"
            );
            let before = Point {
                run: point.run,
                step: point.step.checked_sub(1).context("invalid receipt point")?,
            };
            let reader = self.store.read()?;
            let mut state = reader
                .state::<paths::Paths>(before)?
                .context("missing receipt predecessor")?;
            let mut receipts = reader.replay(&mut state, point.run, before.step, point.step)?;
            ensure!(receipts.len() == 1, "missing observation receipt");
            return Ok(ObservationEvent {
                entity: entity.into(),
                event,
                tick,
                point,
                receipt: receipts.pop().expect("single receipt"),
            });
        }
        self.commit(&event, self.head()?, exchange.clone(), |point, receipt| {
            Ok((
                ObservationEvent {
                    entity: entity.into(),
                    event: event.clone(),
                    tick,
                    point,
                    receipt,
                },
                facts,
            ))
        })
    }
    pub fn apply_move(
        &self,
        request: ApplyMove,
        exchange: paths::Exchange,
        origin: RouteOrigin,
        effective_tick: u32,
        reroute: Option<AppliedReroute>,
    ) -> Result<AppliedMove> {
        let event = format!("move/{}", request.command_id);
        if let Some((point, bytes)) = self.existing(&event)? {
            let accepted: AppliedMove = serde_json::from_slice(&bytes)?;
            ensure!(
                accepted.request == request
                    && accepted.receipt.exchange() == &exchange
                    && accepted.origin == origin
                    && accepted.effective_tick == effective_tick
                    && accepted.reroute == reroute
                    && accepted.point.point() == point,
                "move identity was already used for different inputs"
            );
            return Ok(accepted);
        }
        self.commit(&event, request.point.point(), exchange, |point, receipt| {
            let accepted = AppliedMove {
                request,
                point: point.into(),
                origin,
                effective_tick,
                receipt,
                reroute,
            };
            let facts = serde_json::to_vec(&accepted)?;
            Ok((accepted, facts))
        })
    }
}

#[cfg(test)]
pub(crate) fn fixture_world(store: &Store, task: TaskId, world: &NativeWorld) -> Result<()> {
    let path = NativeWorld::path(task)?;
    let bytes = serde_json::to_vec(world)?;
    store
        .transact(Durability::Immediate, move |txn| {
            txn.define(&path, Some(&bytes))
        })
        .wait()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::{economy::fixture::exchange, world::fixture};
    use crate::{admission::digest, facts::AXIONOMY_REVISION, history::nexus::project_nexus};
    use axionomy::{Quantity, basket, path};
    use axionomy_studio_api::PointId;
    use serde_json::{Value, json};
    use veoveo_mcp_artifact::contract::ArtifactId;

    fn inspect_report(
        report: &Value,
        snapshot: &[u8],
        selected: Option<Point>,
    ) -> anyhow::Result<crate::api::RunTimeline> {
        project_nexus(
            ArtifactId::new(),
            ArtifactId::new(),
            digest(snapshot),
            report
                .pointer("/executables/axionomyRevision")
                .and_then(Value::as_str)
                .map(|revision| revision.to_owned().try_into().unwrap()),
            report,
            selected,
            snapshot,
        )
    }

    #[test]
    fn reopening_returns_the_original_point_and_receipt_and_refuses_conflicting_facts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("delivery.redb");
        let task = TaskId::new();
        let (_, _, authored) = fixture::build(&[fixture::rover("rover")]);
        let world = authored.native_world(fixture::meaning());
        let original = {
            let ledger = Ledger::open(&path, task, &authored, &world).unwrap();
            ledger
                .post("rover", 42, &[1.0, 2.0, 3.0], &exchange("rover"))
                .unwrap()
        };
        let ledger = Ledger::open(&path, task, &authored, &world).unwrap();
        let retry = ledger
            .post("rover", 42, &[1.0, 2.0, 3.0], &exchange("rover"))
            .unwrap();
        assert_eq!(retry.point, original.point);
        assert_eq!(
            serde_json::to_vec(&retry.receipt).unwrap(),
            serde_json::to_vec(&original.receipt).unwrap()
        );
        assert!(
            ledger
                .post("rover", 43, &[1.0, 2.0, 3.0], &exchange("rover"))
                .is_err()
        );
        assert!(
            ledger
                .post("rover", 42, &[1.0, 2.0, 4.0], &exchange("rover"))
                .is_err()
        );
        let reader = ledger.store.read().unwrap();
        assert_eq!(reader.last_step(retry.point.run).unwrap(), Some(1));
        reader.verify::<paths::Paths>(retry.point.run).unwrap();
    }

    #[test]
    fn retained_nexus_timeline_preserves_delivery_points_and_native_receipts() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("delivery.redb");
        let task = TaskId::new();
        let position = [1.0, 2.0, 3.0];
        let (_, _, authored) = fixture::build(&[fixture::rover("rover"), fixture::rover("cart")]);
        let world = authored.native_world(fixture::meaning());
        let (initial, first, movement, second) = {
            let store = Store::open(&path).unwrap();
            let engine = axionomy_engine::Engine::new(store.clone()).unwrap();
            let economy = paths::EconomyBuilder::new()
                .rate(
                    path!("deliver"),
                    paths::Rate::new()
                        .consume(path!("rover"), basket([(path!("cargo"), 1)]))
                        .produce(path!("rover"), basket([(path!("delivered"), 1)])),
                )
                .rate(
                    path!("scan"),
                    paths::Rate::new().produce(path!("rover"), basket([(path!("scan"), 1)])),
                )
                .account(
                    path!("rover/rover"),
                    paths::Account::from(basket([(path!("cargo"), 1)])),
                )
                .account(
                    path!("rover/cart"),
                    paths::Account::from(basket([(path!("cargo"), 1)])),
                )
                .build()
                .unwrap();
            let initial = engine.author(economy).unwrap();
            let live = format!("runs/{task}/head").parse().unwrap();
            engine.refer(&live, initial).unwrap();
            fixture_world(&store, task, &world).unwrap();
            let ledger = Ledger { store, task };
            let first = ledger
                .post("rover", 3, &position, &exchange("rover"))
                .unwrap();
            let request = ApplyMove {
                run: task,
                point: first.point.into(),
                set: "fixture/scan".parse().unwrap(),
                program: "scan".into(),
                command_id: uuid::Uuid::new_v4(),
            };
            let movement = ledger
                .apply_move(
                    request,
                    paths::Exchange::new(path!("scan"), Quantity::new(1))
                        .bind(path!("rover"), path!("rover/cart")),
                    RouteOrigin::Native,
                    5,
                    None,
                )
                .unwrap();
            let second = ledger
                .post("cart", 9, &position, &exchange("cart"))
                .unwrap();
            engine
                .refer(
                    &format!("runs/{task}/unselected").parse().unwrap(),
                    movement.point.point(),
                )
                .unwrap();
            (initial, first, movement, second)
        };
        let action = movement.point.point();
        let bytes = std::fs::read(&path).unwrap();
        let report = json!({
            "taskId":task,"executables":{"axionomyRevision":AXIONOMY_REVISION},"inputDigests":{"world":world.meaning},
            "physical":{"mission":{"lastTick":10,"point":second.point,"observations":[first,second],"nativeMoves":[movement]}}
        });
        let full = inspect_report(&report, &bytes, None).unwrap();
        assert_eq!(full.point, PointId::from(second.point).to_string());
        assert_eq!(full.point, full.recorded_point);
        assert_eq!(
            full.ancestors,
            [initial, first.point, action, second.point]
                .map(|point| PointId::from(point).to_string())
        );
        assert_eq!(full.document["frames"].as_array().unwrap().len(), 3);
        assert_eq!(
            full.document["frames"][1]["exchange"]["rate"]["key"],
            "paths/rate/scan"
        );
        assert_eq!(full.package["refs"].as_array().unwrap().len(), 4);
        let cues = full.nexus_observations.unwrap();
        assert_eq!(
            (cues[0].tick, cues[0].point.as_str()),
            (3, full.ancestors[1].as_str())
        );
        assert_eq!(
            (cues[1].tick, cues[1].point.as_str()),
            (9, full.ancestors[3].as_str())
        );
        let selected = inspect_report(&report, &bytes, Some(first.point)).unwrap();
        assert_eq!(selected.point, full.ancestors[1]);
        assert_eq!(selected.recorded_point, full.recorded_point);
        assert_eq!(selected.document["frames"].as_array().unwrap().len(), 1);
        let selected = inspect_report(&report, &bytes, Some(action)).unwrap();
        assert_eq!(selected.point, full.ancestors[2]);
        assert_eq!(selected.document["frames"].as_array().unwrap().len(), 2);
        let mut wrong_tick = report.clone();
        wrong_tick["physical"]["mission"]["observations"][1]["tick"] = json!(8);
        assert!(inspect_report(&wrong_tick, &bytes, None).is_err());
        let mut wrong_receipt = report.clone();
        wrong_receipt["physical"]["mission"]["observations"][0]["receipt"] = json!({});
        assert!(inspect_report(&wrong_receipt, &bytes, None).is_err());
        let mut wrong_head = report.clone();
        wrong_head["physical"]["mission"]["point"] = json!(first.point);
        assert!(inspect_report(&wrong_head, &bytes, None).is_err());
        assert!(
            inspect_report(
                &report,
                &bytes,
                Some(Point {
                    run: initial.run,
                    step: 2
                })
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let ledger = Ledger::open(&path, task, &authored, &world).unwrap();
        let retry = ledger
            .post("rover", 3, &position, &exchange("rover"))
            .unwrap();
        assert_eq!(retry.point, first.point);
        assert_eq!(
            serde_json::to_value(retry.receipt).unwrap(),
            serde_json::to_value(first.receipt).unwrap()
        );
        assert!(
            ledger
                .post("rover", 4, &position, &exchange("rover"))
                .is_err()
        );
    }

    #[test]
    fn historical_nexus_miss_has_its_own_initial_point_and_no_delivery() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("miss.redb");
        let task = TaskId::new();
        let (_, _, authored) = fixture::build(&[fixture::rover("rover")]);
        let world = authored.native_world(fixture::meaning());
        let initial = Ledger::open(&path, task, &authored, &world)
            .unwrap()
            .head()
            .unwrap();
        let bytes = std::fs::read(path).unwrap();
        let report = json!({"taskId":task,"inputDigests":{"world":world.meaning},"physical":{"mission":{"lastTick":1,"observations":[]}}});
        let full = inspect_report(&report, &bytes, None).unwrap();
        assert!(full.producer_engine_revision.is_none());
        assert_eq!(full.point, PointId::from(initial).to_string());
        assert_eq!(full.ancestors, [full.point]);
        assert_eq!(full.document["frames"], json!([]));
        assert_eq!(full.package["refs"].as_array().unwrap().len(), 1);
        assert!(full.nexus_observations.unwrap().is_empty());
        let unrelated =
            json!({"taskId":TaskId::new(),"physical":{"mission":{"lastTick":1,"observations":[]}}});
        assert!(inspect_report(&unrelated, &bytes, None).is_err());
    }

    #[test]
    #[ignore = "requires an authorized retained report and native store"]
    fn actual_retained_nexus_snapshot_uses_its_original_points() {
        let report = std::env::var_os("SIM_NEXUS_TIMELINE_REPORT").expect("retained report path");
        let snapshot =
            std::env::var_os("SIM_NEXUS_TIMELINE_SNAPSHOT").expect("authorized snapshot path");
        let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
        let bytes = std::fs::read(snapshot).unwrap();
        assert_eq!(
            report["physical"]["semanticSnapshotSha256"],
            digest(&bytes).as_str()
        );
        let full = inspect_report(&report, &bytes, None).unwrap();
        let facts = report["physical"]["mission"]["observations"]
            .as_array()
            .unwrap();
        let observations = full.nexus_observations.unwrap();
        assert_eq!(observations.len(), facts.len());
        for (cue, fact) in observations.iter().zip(facts) {
            let point: Point = serde_json::from_value(fact["point"].clone()).unwrap();
            assert_eq!(cue.point, PointId::from(point).to_string());
            assert_eq!(cue.tick as u64, fact["tick"].as_u64().unwrap());
            let selected = inspect_report(&report, &bytes, Some(point)).unwrap();
            assert_eq!(selected.point, cue.point);
            assert_eq!(selected.recorded_point, full.recorded_point);
        }
    }
}
