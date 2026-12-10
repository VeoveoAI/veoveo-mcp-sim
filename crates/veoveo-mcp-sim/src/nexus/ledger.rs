//! One native Axionomy transaction records an event, exchange and receipt.
use super::economy::{AppliedMove, ApplyMove, Authored};
use crate::api::live::AppliedReroute;
use anyhow::{Context, Result, ensure};
use axionomy::{Quantity, basket, path, paths};
use axionomy_store::{Checkpoints, Durability, Point, Selection, State, Store, StoreError, Target};
use serde::{Deserialize, Serialize};
use std::path::Path;
use veoveo_types::TaskId;

pub(super) struct Ledger {
    store: Store,
    task: TaskId,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Delivery {
    pub entity: String,
    event: String,
    pub tick: u32,
    pub point: Point,
    pub receipt: paths::Receipt,
}

impl Ledger {
    pub fn engine(&self) -> Result<axionomy_engine::Engine> {
        Ok(axionomy_engine::Engine::new(self.store.clone())?)
    }

    pub fn apply_move(
        &self,
        request: ApplyMove,
        effective_tick: u32,
        reroute: Option<AppliedReroute>,
    ) -> Result<AppliedMove> {
        let from = request.point.point();
        ensure!(
            self.head()? == from,
            "the native move head changed before application"
        );
        let applied = axionomy_studio_api::apply(
            &self.engine()?,
            request.point,
            axionomy_studio_api::ApplyRequest {
                program: axionomy_engine::RhaiInput::Source(format!("[{}]", request.program)),
            },
        )
        .map_err(|refusal| anyhow::anyhow!("{}", refusal.message()))?;
        let point = applied.point.point();
        let receipt = {
            let reader = self.store.read()?;
            let mut before = reader
                .state::<paths::Paths>(from)?
                .context("missing native move predecessor")?;
            let receipts = reader.replay(&mut before, point.run, from.step, point.step)?;
            let [receipt] = receipts.as_slice() else {
                anyhow::bail!("the native move did not record exactly one exchange")
            };
            receipt.clone()
        };
        let accepted = AppliedMove {
            request,
            point: applied.point,
            effective_tick,
            receipt,
            reroute,
        };
        let live = format!("runs/{}/head", self.task).parse()?;
        let event = format!("runs/{}/{}", self.task, accepted.event());
        let reference = event.parse()?;
        let facts = format!("{event}/observation").parse()?;
        let bytes = serde_json::to_vec(&accepted)?;
        self.store
            .transact(Durability::Immediate, move |txn| {
                txn.compare_and_set_ref(
                    &live,
                    Some(Target::Step(from)),
                    Some(Target::Step(point)),
                )?;
                txn.compare_and_set_ref(&reference, None, Some(Target::Step(point)))?;
                txn.define(&facts, Some(&bytes))
            })
            .wait()?;
        Ok(accepted)
    }

    pub fn open(
        file: &Path,
        task: TaskId,
        entities: impl IntoIterator<Item = String>,
        authored: Option<&Authored>,
    ) -> Result<Self> {
        let store = Store::open(file)?;
        let live = format!("runs/{task}/head").parse()?;
        if store.read()?.reference(&live)?.is_none() {
            if let Some(authored) = authored {
                let opening = authored.install(&store)?;
                axionomy_engine::Engine::new(store.clone())?.refer(&live, opening)?;
                return Ok(Self { store, task });
            }
            let mut economy = paths::EconomyBuilder::new().rate(path!("deliver"), delivery_rate());
            for entity in entities {
                economy = economy.account(
                    account(&entity)?,
                    paths::Account::from(basket([(path!("cargo"), 1)])),
                );
            }
            let state = State::new(economy.build()?);
            let run = store.mint_run();
            let first = Point { run, step: 0 };
            let result = store
                .transact(Durability::Immediate, move |txn| {
                    txn.compare_and_set_ref(&live, None, Some(Target::Step(first)))?;
                    txn.create_run::<paths::Paths>(
                        run,
                        None,
                        0,
                        &state.tree,
                        Checkpoints::EveryStep,
                    )?;
                    txn.finish(first, None)
                })
                .wait();
            match result {
                Ok(()) | Err(StoreError::Moved { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(Self { store, task })
    }

    pub fn head(&self) -> Result<Point> {
        let live = format!("runs/{}/head", self.task).parse()?;
        match self.store.read()?.reference(&live)? {
            Some(Target::Step(point)) => Ok(point),
            _ => anyhow::bail!("delivery run is missing its native head"),
        }
    }

    pub fn fork(
        file: &Path,
        task: TaskId,
        source: &super::fork::Evidence,
        deliveries: &[Delivery],
        moves: &[AppliedMove],
        authored: Option<&Authored>,
    ) -> Result<Self> {
        let parent = source.binding.parent_task;
        let selected = source.point;
        let original = Store::from_bytes(&source.snapshot)?;
        let store = Store::open(file)?;
        let reader = original.read()?;
        ensure!(
            reader.last_step(selected.run)? == Some(selected.step),
            "the selected point is inside a retained native segment"
        );
        let events = deliveries
            .iter()
            .map(|event| (event.event.clone(), event.point))
            .chain(
                moves
                    .iter()
                    .map(|event| (event.event(), event.point.point())),
            );
        let mut inherited = Vec::with_capacity(deliveries.len() + moves.len());
        for (event, point) in events {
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
        if let Some(authored) = authored {
            authored.install(&store)?;
        }
        let head = format!("runs/{task}/head").parse()?;
        store
            .transact(Durability::Immediate, move |txn| {
                txn.compare_and_set_ref(&head, None, Some(Target::Step(selected)))?;
                for (event, fact, point, bytes) in inherited {
                    txn.compare_and_set_ref(&event, None, Some(Target::Step(point)))?;
                    txn.define(&fact, Some(&bytes))?;
                }
                Ok(())
            })
            .wait()?;
        Ok(Self { store, task })
    }

    pub fn post(
        &self,
        entity: &str,
        tick: u32,
        pose_and_velocity: &impl Serialize,
    ) -> Result<Delivery> {
        let event = format!("delivery/{entity}");
        let root = format!("runs/{}", self.task);
        let key: axionomy_store::RefPath = format!("{root}/{event}").parse()?;
        let fact_key = format!("{root}/{event}/observation").parse()?;
        let live = format!("{root}/head").parse()?;
        let facts = serde_json::to_vec(&(tick, pose_and_velocity))?;
        loop {
            let reader = self.store.read()?;
            if let Some(Target::Step(point)) = reader.reference(&key)? {
                ensure!(
                    reader.definition(&fact_key)?.as_deref() == Some(facts.as_slice()),
                    "delivery identity was already used for a different observation"
                );
                let before = Point {
                    run: point.run,
                    step: point.step.checked_sub(1).context("invalid receipt point")?,
                };
                let mut state = reader
                    .state::<paths::Paths>(before)?
                    .context("missing receipt predecessor")?;
                let receipt = reader
                    .replay(&mut state, point.run, before.step, point.step)?
                    .pop()
                    .context("missing delivery receipt")?;
                return Ok(Delivery {
                    entity: entity.to_owned(),
                    event,
                    tick,
                    point,
                    receipt,
                });
            }
            let Some(Target::Step(from)) = reader.reference(&live)? else {
                anyhow::bail!("delivery run is missing its native head");
            };
            let mut state = reader
                .state::<paths::Paths>(from)?
                .context("delivery head lacks its native state")?;
            drop(reader);
            let before = state.tree.clone();
            let receipt = state.apply(
                paths::Exchange::new(path!("deliver"), Quantity::new(1))
                    .bind(path!("rover"), account(entity)?),
            )?;
            let run = self.store.mint_run();
            let point = Point {
                run,
                step: from.step + 1,
            };
            let recorded = receipt.clone();
            let (live, key, fact_key, facts) =
                (live.clone(), key.clone(), fact_key.clone(), facts.clone());
            let result = self
                .store
                .transact(Durability::Immediate, move |txn| {
                    txn.compare_and_set_ref(
                        &live,
                        Some(Target::Step(from)),
                        Some(Target::Step(point)),
                    )?;
                    txn.compare_and_set_ref(&key, None, Some(Target::Step(point)))?;
                    txn.create_run::<paths::Paths>(
                        run,
                        Some(from),
                        from.step,
                        &before,
                        Checkpoints::EveryStep,
                    )?;
                    txn.put_step(point, &recorded, Some(&state.tree))?;
                    txn.define(&fact_key, Some(&facts))?;
                    txn.finish(point, None)
                })
                .wait();
            match result {
                Ok(()) => {
                    return Ok(Delivery {
                        entity: entity.to_owned(),
                        event,
                        tick,
                        point,
                        receipt,
                    });
                }
                Err(StoreError::Moved { .. }) => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }
}

pub(super) fn account(entity: &str) -> Result<axionomy::AccountPath> {
    Ok(format!("rover/{entity}").parse()?)
}

pub(super) fn delivery_rate() -> paths::Rate {
    paths::Rate::new()
        .consume(path!("rover"), basket([(path!("cargo"), 1)]))
        .produce(path!("rover"), basket([(path!("delivered"), 1)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{admission::digest, facts::AXIONOMY_REVISION, history::nexus::project_nexus};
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
        let original = {
            let ledger = Ledger::open(&path, task, ["rover".into()], None).unwrap();
            ledger.post("rover", 42, &[1.0, 2.0, 3.0]).unwrap()
        };
        let ledger = Ledger::open(&path, task, ["rover".into()], None).unwrap();
        let retry = ledger.post("rover", 42, &[1.0, 2.0, 3.0]).unwrap();
        assert_eq!(retry.point, original.point);
        assert_eq!(
            serde_json::to_vec(&retry.receipt).unwrap(),
            serde_json::to_vec(&original.receipt).unwrap()
        );
        assert!(ledger.post("rover", 43, &[1.0, 2.0, 3.0]).is_err());
        assert!(ledger.post("rover", 42, &[1.0, 2.0, 4.0]).is_err());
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
        let (initial, first, action, second) = {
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
            let ledger = Ledger { store, task };
            let first = ledger.post("rover", 3, &position).unwrap();
            let action = engine
                .apply(
                    first.point,
                    &[paths::Exchange::new(path!("scan"), Quantity::new(1))
                        .bind(path!("rover"), path!("rover/cart"))],
                )
                .unwrap();
            engine.advance(&live, first.point, action).unwrap();
            let second = ledger.post("cart", 9, &position).unwrap();
            engine
                .refer(&format!("runs/{task}/unselected").parse().unwrap(), action)
                .unwrap();
            (initial, first, action, second)
        };
        let bytes = std::fs::read(&path).unwrap();
        let report = json!({
            "taskId":task,"executables":{"axionomyRevision":AXIONOMY_REVISION},
            "physical":{"mission":{"lastTick":10,"point":second.point,"deliveries":[first,second]}}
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
        assert_eq!(full.package["refs"].as_array().unwrap().len(), 3);
        let cues = full.nexus_deliveries.unwrap();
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
        wrong_tick["physical"]["mission"]["deliveries"][1]["tick"] = json!(8);
        assert!(inspect_report(&wrong_tick, &bytes, None).is_err());
        let mut wrong_receipt = report.clone();
        wrong_receipt["physical"]["mission"]["deliveries"][0]["receipt"] = json!({});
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
        let ledger = Ledger::open(&path, task, ["rover".into(), "cart".into()], None).unwrap();
        let retry = ledger.post("rover", 3, &position).unwrap();
        assert_eq!(retry.point, first.point);
        assert_eq!(
            serde_json::to_value(retry.receipt).unwrap(),
            serde_json::to_value(first.receipt).unwrap()
        );
        assert!(ledger.post("rover", 4, &position).is_err());
    }

    #[test]
    fn historical_nexus_miss_has_its_own_initial_point_and_no_delivery() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("miss.redb");
        let task = TaskId::new();
        let initial = Ledger::open(&path, task, ["rover".into()], None)
            .unwrap()
            .head()
            .unwrap();
        let bytes = std::fs::read(path).unwrap();
        let report = json!({"taskId":task,"physical":{"mission":{"lastTick":1,"deliveries":[]}}});
        let full = inspect_report(&report, &bytes, None).unwrap();
        assert!(full.producer_engine_revision.is_none());
        assert_eq!(full.point, PointId::from(initial).to_string());
        assert_eq!(full.ancestors, [full.point]);
        assert_eq!(full.document["frames"], json!([]));
        assert_eq!(full.package["refs"].as_array().unwrap().len(), 1);
        assert!(full.nexus_deliveries.unwrap().is_empty());
        let unrelated =
            json!({"taskId":TaskId::new(),"physical":{"mission":{"lastTick":1,"deliveries":[]}}});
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
        let facts = report["physical"]["mission"]["deliveries"]
            .as_array()
            .unwrap();
        let deliveries = full.nexus_deliveries.unwrap();
        assert_eq!(deliveries.len(), facts.len());
        for (cue, fact) in deliveries.iter().zip(facts) {
            let point: Point = serde_json::from_value(fact["point"].clone()).unwrap();
            assert_eq!(cue.point, PointId::from(point).to_string());
            assert_eq!(cue.tick as u64, fact["tick"].as_u64().unwrap());
            let selected = inspect_report(&report, &bytes, Some(point)).unwrap();
            assert_eq!(selected.point, cue.point);
            assert_eq!(selected.recorded_point, full.recorded_point);
        }
    }
}
