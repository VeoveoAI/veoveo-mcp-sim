//! A scenario can use one ordinary Axionomy package for its actor economy.
use super::{Rover, in_arena, ledger};
use crate::api::SimProvider;
use crate::api::live::AppliedReroute;
use crate::history::nexus::EconomyDescription;
use anyhow::{Context, Result, ensure};
use axionomy::{Quantity, path, paths};
use axionomy_engine::{CandidatesPath, Contents, Engine, HOST_API, RhaiInput};
use axionomy_store::{FORMAT_VERSION, Point, RefPath, Store};
use axionomy_studio_api::{
    AssessRequest, Candidate, CandidatesQuery, PointId, Refusal, assess, candidates,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    io::{Cursor, Read},
};
use veoveo_types::TaskId;

pub(super) const MAX_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_EFFECTS: usize = 32;
pub(crate) const MAX_APPLIED_MOVES: usize = 32;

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
    pub entity: String,
    pub destination_xz_m: [f32; 2],
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = MoveList, name = "inspect_moves")]
pub(crate) struct InspectMoves {
    pub run: TaskId,
    pub set: Option<CandidatesPath>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = MoveList, name = "inspect_fork_moves")]
pub(crate) struct InspectForkMoves {
    pub report: veoveo_mcp_artifact::contract::ArtifactId,
    pub point: PointId,
    pub set: Option<CandidatesPath>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ForkMove {
    pub set: CandidatesPath,
    pub program: String,
    pub command_id: uuid::Uuid,
}

impl ForkMove {
    pub fn request(&self, run: TaskId, point: Point) -> ApplyMove {
        ApplyMove {
            run,
            point: point.into(),
            set: self.set.clone(),
            program: self.program.clone(),
            command_id: self.command_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = AppliedMove, name = "apply_move")]
pub(crate) struct ApplyMove {
    pub run: TaskId,
    pub point: PointId,
    pub set: CandidatesPath,
    pub program: String,
    pub command_id: uuid::Uuid,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AppliedMove {
    pub request: ApplyMove,
    pub point: PointId,
    pub effective_tick: u32,
    pub receipt: paths::Receipt,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reroute: Option<AppliedReroute>,
}

impl AppliedMove {
    pub fn event(&self) -> String {
        format!("move/{}", self.request.command_id)
    }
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
        let bytes = native_package_bytes(bytes)?;
        let engine = Engine::new(Store::from_bytes(&bytes)?)?;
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
                if let Ok(receipt) = state.clone().apply(candidate.exchange.clone())
                    && !delivery_accounts_are_preserved(&receipt, rovers)
                {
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

    pub fn check(
        &self,
        engine: &Engine,
        command: &ApplyMove,
        rovers: &[axionomy::AccountPath],
    ) -> Result<Option<RouteEffect>, Refusal> {
        if command.program.is_empty() || command.program.len() > 4096 {
            return Err(Refusal::BadRequest(
                "the native candidate program is outside its bounds".into(),
            ));
        }
        let offers = self.offers(
            engine,
            command.point.point(),
            Some(command.set.clone()),
            rovers,
        )?;
        let selected = offers
            .moves
            .into_iter()
            .find(|offer| offer.candidate.program == command.program)
            .ok_or_else(|| {
                Refusal::BadRequest("the move is no longer offered at the selected point".into())
            })?;
        let assessed = assess(
            engine,
            command.point,
            AssessRequest {
                program: RhaiInput::Source(command.program.clone()),
            },
        )?;
        if assessed.exchange != selected.candidate.exchange {
            return Err(Refusal::BadRequest(
                "the assessment names a different native exchange".into(),
            ));
        }
        let mut state = engine.reach(command.point.point())?.state.clone();
        let receipt = state
            .apply(assessed.exchange)
            .map_err(|error| Refusal::BadRequest(error.to_string()))?;
        if !delivery_accounts_are_preserved(&receipt, rovers) {
            return Err(Refusal::Forbidden(
                "the move would change the measured delivery accounts".into(),
            ));
        }
        Ok(selected.reroute)
    }
}

fn native_package_bytes(bytes: &[u8]) -> Result<Cow<'_, [u8]>> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_PACKAGE_BYTES,
        "the native economy package exceeds its byte limit"
    );
    if !bytes.starts_with(b"PK\x03\x04") {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(
        archive.len() == 1,
        "expected a native Studio ZIP with one redb entry"
    );
    let store = archive.by_name("package.redb")?;
    let size = store.size();
    let limit = MAX_PACKAGE_BYTES as u64;
    ensure!(
        (1..=limit).contains(&size),
        "the expanded native economy package exceeds its byte limit"
    );
    let mut output = Vec::new();
    store.take(limit + 1).read_to_end(&mut output)?;
    ensure!(
        output.len() as u64 == size,
        "the native package ZIP length differs"
    );
    Ok(Cow::Owned(output))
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
                    .rate(
                        path!("storage-fee"),
                        paths::Rate::new().consume(path!("rover"), basket([(path!("cash"), 1)])),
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
        let fees: CandidatesPath = path!("warehouse/fees");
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
        engine
            .keep_script(
                &path!("warehouse/policy"),
                r#"
            fn fees(state) { [exchange("storage-fee", #{rover: "rover/cart"}, 1)] }
        "#,
            )
            .unwrap();
        engine
            .keep_candidates(
                &fees,
                &CandidateSet::Script(axionomy_engine::ScriptCall::new(
                    path!("warehouse/policy"),
                    "fees".parse().unwrap(),
                )),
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
                    definitions: vec![
                        "candidates/warehouse/dispatch".parse().unwrap(),
                        "candidates/warehouse/fees".parse().unwrap(),
                    ],
                },
                &store,
            )
            .unwrap();
        drop(store);
        let specification = serde_json::from_value(json!({
            "url": "authored.redb", "initialRef": "warehouse/start", "candidateSets": [set, fees],
            "effects":[{"exchange":detour,"reroute":{"entity":"cart","destinationXzM":[9.0,1.0]}}]
        }))
        .unwrap();
        let rover = serde_json::from_value(json!({
            "vehicleUrl":"cart.wasm","entity":"cart","startXzM":[0.0,0.0],"destinationXzM":[5.0,0.0],
            "cruiseMps":1.0,"arrivalRadiusM":0.5,"settleTicks":12
        })).unwrap();
        let bytes = std::fs::read(package).unwrap();
        let authored =
            Authored::admit(&specification, &bytes, std::slice::from_ref(&rover)).unwrap();
        let normal_zip = axionomy_engine::zipped(&bytes).unwrap();
        assert_eq!(
            Authored::admit(&specification, &normal_zip, &[rover])
                .unwrap()
                .opening,
            opening
        );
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

        let task = TaskId::new();
        let path = dir.path().join("child.redb");
        let ledger = ledger::Ledger::open(&path, task, ["cart".into()], Some(&authored)).unwrap();
        let native = ledger.engine().unwrap();
        let accounts = [path!("rover/cart")];
        let offers = authored
            .offers(&native, opening, Some(fees.clone()), &accounts)
            .unwrap();
        let [declined] = offers.moves.as_slice() else {
            panic!("the native script's declined choice stays visible")
        };
        assert_eq!(
            serde_json::to_value(&declined.candidate.proposal).unwrap()["assessment"]["status"],
            "infeasible"
        );
        let refused = ApplyMove {
            run: task,
            point: opening.into(),
            set: fees,
            program: declined.candidate.program.clone(),
            command_id: uuid::Uuid::new_v4(),
        };
        assert!(
            !authored
                .check(&native, &refused, &accounts)
                .unwrap_err()
                .message()
                .is_empty()
        );
        assert_eq!(ledger.head().unwrap(), opening);
        let command = ApplyMove {
            set,
            program: scan.candidate.program.clone(),
            ..refused
        };
        assert!(
            authored
                .check(&native, &command, &accounts)
                .unwrap()
                .is_none()
        );
        let applied = ledger.apply_move(command, 5, None).unwrap();
        assert_eq!(ledger.head().unwrap(), applied.point.point());
        assert_eq!(applied.receipt.exchange().rate(), &path!("scan"));
        assert!(applied.reroute.is_none());
        let reached = native.reach(applied.point.point()).unwrap();
        assert_eq!(
            reached.state.economy.balance(&accounts[0], &path!("cargo")),
            Quantity::new(3)
        );
        assert_eq!(
            reached
                .state
                .economy
                .balance(&accounts[0], &path!("delivered")),
            Quantity::new(2)
        );
        drop(native);
        drop(ledger);
        let snapshot = std::fs::read(path).unwrap();
        let report = json!({"taskId":task,"physical":{"mission":{"lastTick":5,"point":applied.point.point(),
            "deliveries":[],"nativeMoves":[applied],"nativeEconomy":authored.description()}}});
        let projection = crate::history::nexus::project_nexus(
            veoveo_mcp_artifact::contract::ArtifactId::new(),
            veoveo_mcp_artifact::contract::ArtifactId::new(),
            crate::admission::digest(&snapshot),
            None,
            &report,
            None,
            &snapshot,
        )
        .unwrap();
        assert_eq!(projection.nexus_moves.unwrap()[0].tick, 5);
    }

    #[test]
    fn rejects_a_native_zip_whose_expanded_entry_exceeds_the_limit() {
        let compressed = axionomy_engine::zipped(&vec![0; MAX_PACKAGE_BYTES + 1]).unwrap();
        assert!(compressed.len() < MAX_PACKAGE_BYTES);
        assert!(native_package_bytes(&compressed).is_err());
    }
}
