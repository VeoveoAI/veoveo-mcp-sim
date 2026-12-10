//! A scenario can use one ordinary Axionomy package for its actor economy.
use super::{Rover, in_arena, ledger};
use crate::api::SimProvider;
use crate::history::nexus::EconomyDescription;
use anyhow::{Context, Result, ensure};
use axionomy::{Quantity, path, paths};
use axionomy_engine::{CandidatesPath, Contents, Engine, HOST_API};
use axionomy_store::{FORMAT_VERSION, Point, RefPath, Store};
use axionomy_studio_api::{Candidate, CandidatesQuery, PointId, Refusal, candidates};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_types::TaskId;

pub(super) const MAX_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_EFFECTS: usize = 32;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Specification {
    pub url: String,
    initial_ref: RefPath,
    candidate_sets: Vec<CandidatesPath>,
    #[serde(default)]
    effects: Vec<Effect>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Effect {
    exchange: paths::Exchange,
    #[serde(rename = "reroute")]
    route: RouteEffect,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RouteEffect {
    entity: String,
    destination_xz_m: [f32; 2],
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = MoveList, name = "inspect_moves")]
pub(crate) struct InspectMoves {
    pub run: TaskId,
    pub set: Option<CandidatesPath>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MoveList {
    sets: Vec<CandidatesPath>,
    set: CandidatesPath,
    point: PointId,
    moves: Vec<Offer>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
struct Offer {
    candidate: Candidate,
    #[serde(skip_serializing_if = "Option::is_none")]
    reroute: Option<RouteEffect>,
}

pub(super) struct Authored {
    store: Store,
    opening: Point,
    description: EconomyDescription,
    effects: Vec<Effect>,
}

impl Authored {
    pub fn admit(spec: &Specification, bytes: &[u8], rovers: &[Rover]) -> Result<Self> {
        ensure!(
            !bytes.is_empty()
                && bytes.len() <= MAX_PACKAGE_BYTES
                && !bytes.starts_with(b"PK\x03\x04"),
            "expected a bounded uncompressed native economy package"
        );
        let engine = Engine::new(Store::from_bytes(bytes)?)?;
        let mut manifests = engine
            .manifests()?
            .into_iter()
            .filter(|item| item.refs.contains(&spec.initial_ref));
        let manifest = manifests
            .next()
            .context("the native package does not publish the selected opening ref")?;
        ensure!(
            manifests.next().is_none()
                && manifest.format == FORMAT_VERSION
                && manifest.host_api <= HOST_API,
            "the native package opening has incompatible or ambiguous provenance"
        );
        let opening = engine.referred(&spec.initial_ref)?;
        ensure!(
            opening.step == 0,
            "the native package opening must be a step-zero economy"
        );
        let reached = engine.reach(opening)?;
        let opening_economy = &reached.state.economy;
        let expected = serde_json::to_vec(&ledger::delivery_rate())?;
        let actual = opening_economy
            .rate(&path!("deliver"))
            .context("the native opening lacks the delivery rate")?;
        ensure!(
            serde_json::to_vec(actual)? == expected,
            "the native opening changed the standard delivery rate"
        );
        for rover in rovers {
            let account = ledger::account(&rover.entity)?;
            ensure!(
                opening_economy.balance(&account, &path!("cargo")) >= Quantity::new(1),
                "the native opening lacks a valid delivery account for a scenario rover"
            );
        }
        let description = EconomyDescription {
            name: manifest.name.clone(),
            candidate_sets: spec.candidate_sets.clone(),
        };
        let definitions = description.definitions()?;
        ensure!(
            definitions
                .iter()
                .all(|name| manifest.definitions.contains(name)),
            "the selected candidate sets must be published by the native opening package"
        );
        ensure!(
            spec.effects.len() <= MAX_EFFECTS,
            "too many native move effects"
        );
        for (index, effect) in spec.effects.iter().enumerate() {
            ensure!(
                effect.exchange.rate() != &path!("deliver")
                    && !spec.effects[..index]
                        .iter()
                        .any(|earlier| earlier.exchange == effect.exchange)
                    && effect.route.destination_xz_m.into_iter().all(in_arena)
                    && rovers
                        .iter()
                        .any(|rover| rover.entity == effect.route.entity),
                "a move effect must name a unique native exchange and bounded route for a scenario rover"
            );
        }
        let store = Store::memory()?;
        let exported = engine.export(
            &manifest.name,
            manifest.version,
            Contents {
                refs: vec![spec.initial_ref.clone()],
                definitions,
            },
            &store,
        )?;
        ensure!(
            exported.refs == [spec.initial_ref.clone()],
            "a candidate definition introduced other native refs"
        );
        Ok(Self {
            store,
            opening,
            description,
            effects: spec.effects.clone(),
        })
    }

    pub fn install(&self, store: &Store) -> Result<Point> {
        Engine::new(store.clone())?.load(&self.store)?;
        Ok(self.opening)
    }

    pub fn description(&self) -> &EconomyDescription {
        &self.description
    }

    fn effect(&self, exchange: &paths::Exchange) -> Option<RouteEffect> {
        self.effects
            .iter()
            .find(|effect| effect.exchange == *exchange)
            .map(|effect| effect.route.clone())
    }

    pub fn offers(
        &self,
        engine: &Engine,
        point: Point,
        set: Option<CandidatesPath>,
        rovers: &[axionomy::AccountPath],
    ) -> Result<MoveList, Refusal> {
        let sets = &self.description.candidate_sets;
        let set = set.unwrap_or_else(|| sets[0].clone());
        if !sets.contains(&set) {
            return Err(Refusal::NotFound(
                "no such candidate set in this scenario".into(),
            ));
        }
        let offered = candidates(engine, point.into(), CandidatesQuery { set: set.clone() })?;
        if offered.candidates.len() > MAX_EFFECTS {
            return Err(Refusal::BadRequest(
                "the candidate set exceeds the live selection limit".into(),
            ));
        }
        let state = engine.reach(point)?.state.clone();
        let moves = offered
            .candidates
            .into_iter()
            .filter_map(|candidate| {
                if candidate.exchange.rate() == &path!("deliver") {
                    return None;
                }
                let receipt = state.clone().apply(candidate.exchange.clone()).ok()?;
                if !delivery_accounts_are_preserved(&receipt, rovers) {
                    return None;
                }
                let reroute = self.effect(&candidate.exchange);
                Some(Offer { candidate, reroute })
            })
            .collect();
        Ok(MoveList {
            sets: sets.clone(),
            set,
            point: offered.point,
            moves,
        })
    }
}

fn delivery_accounts_are_preserved(
    receipt: &paths::Receipt,
    rovers: &[axionomy::AccountPath],
) -> bool {
    let cargo = path!("cargo");
    let delivered = path!("delivered");
    !receipt
        .opened()
        .iter()
        .chain(receipt.closed())
        .any(|account| rovers.contains(account))
        && receipt.deltas().iter().all(|delta| {
            !rovers.contains(delta.account())
                || [delta.consumed(), delta.produced()].iter().all(|assets| {
                    assets.quantity(&cargo) == Quantity::ZERO
                        && assets.quantity(&delivered) == Quantity::ZERO
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axionomy::basket;
    use axionomy_engine::{CandidateSet, Version};
    use serde_json::json;

    #[test]
    fn native_package_keeps_pure_and_routed_offers_and_omits_unselected_refs() {
        let engine = Engine::new(Store::memory().unwrap()).unwrap();
        let opening = engine
            .author(
                paths::EconomyBuilder::new()
                    .account(
                        path!("rover/cart"),
                        paths::Account::from(basket([
                            (path!("cargo"), 3),
                            (path!("delivered"), 2),
                            (path!("permit"), 1),
                        ])),
                    )
                    .rate(path!("deliver"), ledger::delivery_rate())
                    .rate(
                        path!("detour"),
                        paths::Rate::new().consume(path!("rover"), basket([(path!("permit"), 1)])),
                    )
                    .rate(
                        path!("scan"),
                        paths::Rate::new().produce(path!("rover"), basket([(path!("scan"), 1)])),
                    )
                    .rate(
                        path!("false-cargo"),
                        paths::Rate::new().produce(path!("rover"), basket([(path!("cargo"), 1)])),
                    )
                    .build()
                    .unwrap(),
            )
            .unwrap();
        let initial: RefPath = "warehouse/start".parse().unwrap();
        let hidden: RefPath = "warehouse/unselected".parse().unwrap();
        engine.refer(&initial, opening).unwrap();
        engine.refer(&hidden, opening).unwrap();
        let exchange = |rate| {
            paths::Exchange::new(rate, Quantity::new(1)).bind(path!("rover"), path!("rover/cart"))
        };
        let detour = exchange(path!("detour"));
        let set: CandidatesPath = path!("warehouse/dispatch");
        engine
            .keep_candidates(
                &set,
                &CandidateSet::Listed(vec![
                    detour.clone(),
                    exchange(path!("scan")),
                    exchange(path!("deliver")),
                    exchange(path!("false-cargo")),
                ]),
            )
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("authored.redb");
        let store = Store::open(&package).unwrap();
        engine
            .export(
                &path!("warehouse"),
                Version {
                    major: 1,
                    minor: 0,
                    patch: 0,
                },
                Contents {
                    refs: vec![initial, hidden.clone()],
                    definitions: vec!["candidates/warehouse/dispatch".parse().unwrap()],
                },
                &store,
            )
            .unwrap();
        drop(store);
        let specification = serde_json::from_value(json!({
            "url": "authored.redb", "initialRef": "warehouse/start", "candidateSets": [set],
            "effects":[{"exchange":detour,"reroute":{"entity":"cart","destinationXzM":[9.0,1.0]}}]
        }))
        .unwrap();
        let rover = serde_json::from_value(json!({
            "vehicleUrl":"cart.wasm","entity":"cart","startXzM":[0.0,0.0],"destinationXzM":[5.0,0.0],
            "cruiseMps":1.0,"arrivalRadiusM":0.5,"settleTicks":12
        })).unwrap();
        let authored =
            Authored::admit(&specification, &std::fs::read(package).unwrap(), &[rover]).unwrap();
        let run_store = Store::memory().unwrap();
        assert_eq!(authored.install(&run_store).unwrap(), opening);
        let run = Engine::new(run_store).unwrap();
        assert!(run.referred(&hidden).is_err());
        let moves = authored
            .offers(&run, opening, None, &[path!("rover/cart")])
            .unwrap();
        let [detour, scan] = moves.moves.as_slice() else {
            panic!("only two safe authored candidates remain")
        };
        assert_eq!(detour.candidate.exchange.rate(), &path!("detour"));
        let reroute = detour.reroute.as_ref().unwrap();
        assert_eq!(reroute.entity, "cart");
        assert_eq!(reroute.destination_xz_m, [9.0, 1.0]);
        assert_eq!(scan.candidate.exchange.rate(), &path!("scan"));
        assert!(scan.reroute.is_none());
    }
}
