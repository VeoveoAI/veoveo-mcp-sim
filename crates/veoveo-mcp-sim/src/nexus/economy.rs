//! Native authored economy for a checked world.
use super::{
    Rover, in_arena,
    world::{ResolvedBinding, RouteMode, RoutePolicy},
};
use crate::api::live::AppliedReroute;
use crate::api::{ForkMove, SimProvider};
use crate::history::nexus::EconomyDescription;
use anyhow::{Context, Result, ensure};
use axionomy::paths;
#[cfg(test)]
use axionomy::{Quantity, path};
use axionomy_engine::{CandidatesPath, Contents, Engine, HOST_API, RhaiInput};
use axionomy_store::{FORMAT_VERSION, Point, RefPath, Store};
use axionomy_studio_api::{
    AssessRequest, Candidate, CandidatesQuery, PointId, Refusal, assess, candidates,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
};
use veoveo_types::TaskId;

pub(super) const MAX_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_EFFECTS: usize = 32;
pub(crate) const MAX_APPLIED_MOVES: usize = 32;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Specification {
    pub url: String,
    initial_ref: RefPath,
    candidate_sets: Vec<CandidatesPath>,
    #[serde(default)]
    effects: Vec<Effect>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Effect {
    set: CandidatesPath,
    exchange: paths::Exchange,
    #[serde(rename = "reroute")]
    route: RouteEffect,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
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

impl ForkMove {
    pub(crate) fn request(&self, run: TaskId, point: Point) -> Result<ApplyMove> {
        Ok(ApplyMove {
            run,
            point: point.into(),
            set: self.set.parse()?,
            program: self.program.clone(),
            command_id: self.command_id,
        })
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

pub(crate) use crate::api::live::RouteOrigin;

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AppliedMove {
    pub request: ApplyMove,
    pub origin: RouteOrigin,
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
    exchanges: BTreeMap<String, paths::Exchange>,
    protected: Protection,
    pub route_policy: RoutePolicy,
}

impl Authored {
    pub fn admit(
        spec: &Specification,
        bytes: &[u8],
        rovers: &[Rover],
        bindings: &BTreeMap<String, ResolvedBinding>,
        route_policy: RoutePolicy,
    ) -> Result<Self> {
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
        let exchanges = bindings
            .iter()
            .map(|(entity, binding)| (entity.clone(), binding.exchange.clone()))
            .collect::<BTreeMap<_, _>>();
        let protected = Protection::admit(&reached.state, &exchanges)?;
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
                !protected.rates.contains(effect.exchange.rate())
                    && spec.candidate_sets.contains(&effect.set)
                    && !spec.effects[..index]
                        .iter()
                        .any(|earlier| earlier.exchange == effect.exchange
                            || earlier.route == effect.route)
                    && effect.route.destination_xz_m.into_iter().all(in_arena)
                    && rovers
                        .iter()
                        .any(|rover| rover.entity == effect.route.entity),
                "a move effect must name a unique native exchange and bounded route for a scenario rover"
            );
            let offered = candidates(
                &engine,
                opening.into(),
                CandidatesQuery {
                    set: effect.set.clone(),
                },
            )
            .map_err(|error| {
                anyhow::anyhow!(
                    "the authored candidate set could not be read: {}",
                    error.message()
                )
            })?;
            ensure!(
                offered.candidates.len() <= MAX_EFFECTS
                    && offered
                        .candidates
                        .iter()
                        .filter(|candidate| candidate.exchange == effect.exchange)
                        .count()
                        == 1,
                "a route effect must name one exact native opening candidate"
            );
        }
        ensure!(
            route_policy.mode != RouteMode::PermitRequired || !spec.effects.is_empty(),
            "a permit-backed route policy requires authored exchange effects"
        );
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
            exchanges,
            protected,
            route_policy,
        })
    }

    pub fn install(&self, store: &Store) -> Result<Point> {
        Engine::new(store.clone())?.load(&self.store)?;
        Ok(self.opening)
    }

    pub fn description(&self) -> &EconomyDescription {
        &self.description
    }

    pub fn native_world(
        &self,
        meaning: crate::api::ObservationMeaning,
    ) -> super::ledger::NativeWorld {
        super::ledger::NativeWorld {
            meaning,
            exchanges: self.exchanges.clone(),
        }
    }
    pub fn exchange(&self, entity: &str) -> Result<&paths::Exchange> {
        self.exchanges
            .get(entity)
            .context("the vehicle has no checked observation exchange")
    }
    fn effect(&self, set: &CandidatesPath, exchange: &paths::Exchange) -> Option<RouteEffect> {
        self.effects
            .iter()
            .find(|effect| &effect.set == set && effect.exchange == *exchange)
            .map(|effect| effect.route.clone())
    }
    fn preserves_observations(
        &self,
        receipt: &paths::Receipt,
        remaining: &[String],
        state: &axionomy_store::State<paths::Paths>,
    ) -> bool {
        if !self.protected.preserves(receipt) {
            return false;
        }
        let exchanges = remaining
            .iter()
            .map(|entity| self.exchanges.get(entity))
            .collect::<Option<Vec<_>>>();
        exchanges.is_some_and(|exchanges| {
            check_orders(state, &exchanges, &mut Protection::default()).is_ok()
        })
    }

    pub fn offers(
        &self,
        engine: &Engine,
        point: Point,
        set: Option<CandidatesPath>,
        remaining: &[String],
    ) -> Result<MoveList, Refusal> {
        let sets = &self.description.candidate_sets;
        let set = set
            .or_else(|| sets.first().cloned())
            .ok_or_else(|| Refusal::NotFound("no candidate sets in this world".into()))?;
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
                if self.protected.rates.contains(candidate.exchange.rate()) {
                    return None;
                }
                let mut after = state.clone();
                if let Ok(receipt) = after.apply(candidate.exchange.clone())
                    && !self.preserves_observations(&receipt, remaining, &after)
                {
                    return None;
                }
                let reroute = self.effect(&set, &candidate.exchange);
                if reroute
                    .as_ref()
                    .is_some_and(|route| !remaining.contains(&route.entity))
                {
                    return None;
                }
                // An exchange with a declared physical effect cannot be
                // selected under another candidate set as an independent move.
                if reroute.is_none()
                    && self
                        .effects
                        .iter()
                        .any(|effect| effect.exchange == candidate.exchange)
                {
                    return None;
                }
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

    pub fn offers_native(
        &self,
        engine: &Engine,
        point: Point,
        set: Option<CandidatesPath>,
        remaining: &[String],
    ) -> Result<MoveList, Refusal> {
        let mut offered = self.offers(engine, point, set, remaining)?;
        if !self.route_policy.native {
            offered.moves.retain(|offer| offer.reroute.is_none());
        }
        Ok(offered)
    }

    pub fn check(
        &self,
        engine: &Engine,
        command: &ApplyMove,
        remaining: &[String],
    ) -> Result<CheckedMove, Refusal> {
        if command.program.is_empty() || command.program.len() > 4096 {
            return Err(Refusal::BadRequest(
                "the native candidate program is outside its bounds".into(),
            ));
        }
        let offers = self.offers(
            engine,
            command.point.point(),
            Some(command.set.clone()),
            remaining,
        )?;
        let mut matching = offers
            .moves
            .into_iter()
            .filter(|offer| offer.candidate.program == command.program);
        let selected = matching.next().ok_or_else(|| {
            Refusal::BadRequest("the move is no longer offered at the selected point".into())
        })?;
        if matching.next().is_some() {
            return Err(Refusal::BadRequest(
                "the native candidate program is ambiguous".into(),
            ));
        }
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
            .apply(assessed.exchange.clone())
            .map_err(|error| Refusal::BadRequest(error.to_string()))?;
        if !self.preserves_observations(&receipt, remaining, &state) {
            return Err(Refusal::Forbidden(
                "the move would change the reserved observation accounts or laws".into(),
            ));
        }
        Ok(CheckedMove {
            exchange: assessed.exchange,
            reroute: selected.reroute,
        })
    }
    pub fn permit(
        &self,
        engine: &Engine,
        point: Point,
        route: &RouteEffect,
        run: TaskId,
        command_id: uuid::Uuid,
        remaining: &[String],
    ) -> Result<(ApplyMove, CheckedMove), Refusal> {
        let effect = self
            .effects
            .iter()
            .find(|effect| effect.route == *route)
            .ok_or_else(|| Refusal::Forbidden("the world has no exchange for this route".into()))?;
        let offers = self.offers(engine, point, Some(effect.set.clone()), remaining)?;
        let mut candidates = offers
            .moves
            .into_iter()
            .filter(|offer| offer.candidate.exchange == effect.exchange);
        let candidate = candidates.next().ok_or_else(|| {
            Refusal::Forbidden("the route's permit is unavailable at this point".into())
        })?;
        if candidates.next().is_some() {
            return Err(Refusal::BadRequest(
                "the route has ambiguous native candidates".into(),
            ));
        }
        let request = ApplyMove {
            run,
            point: point.into(),
            set: effect.set.clone(),
            program: candidate.candidate.program,
            command_id,
        };
        let checked = self.check(engine, &request, remaining)?;
        if checked.reroute.as_ref() != Some(route) {
            return Err(Refusal::BadRequest(
                "native permit names another route".into(),
            ));
        }
        Ok((request, checked))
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

#[derive(Debug)]
pub(super) struct CheckedMove {
    pub exchange: paths::Exchange,
    pub reroute: Option<RouteEffect>,
}

#[derive(Default)]
struct Protection {
    rates: BTreeSet<axionomy::RatePath>,
    accounts: BTreeMap<axionomy::AccountPath, BTreeSet<axionomy::AssetPath>>,
}
impl Protection {
    fn admit(
        state: &axionomy_store::State<paths::Paths>,
        exchanges: &BTreeMap<String, paths::Exchange>,
    ) -> Result<Self> {
        let mut result = Self::default();
        let values = exchanges.values().collect::<Vec<_>>();
        ensure!(
            !values.is_empty() && values.len() <= 4,
            "invalid observation exchange count"
        );
        for exchange in &values {
            ensure!(
                !exchange.bindings().is_empty()
                    && exchange
                        .bindings()
                        .values()
                        .all(|account| state.economy.account(account).is_some()),
                "observation exchange requires existing opening accounts"
            );
            result.rates.insert(exchange.rate().clone());
            for account in exchange.bindings().values() {
                result.accounts.entry(account.clone()).or_default();
            }
        }
        check_orders(state, &values, &mut result)?;
        Ok(result)
    }
    fn preserves(&self, receipt: &paths::Receipt) -> bool {
        !self.rates.contains(receipt.exchange().rate())
            && !receipt
                .opened()
                .iter()
                .chain(receipt.closed())
                .any(|account| self.accounts.contains_key(account))
            && receipt.deltas().iter().all(|delta| {
                self.accounts.get(delta.account()).is_none_or(|assets| {
                    [delta.consumed(), delta.produced()]
                        .iter()
                        .all(|basket| basket.iter().all(|(asset, _)| !assets.contains(asset)))
                })
            })
    }
}

// The physical host has at most four observations. Check every possible
// order at the native opening (including shared balances). The same check
// after a proposed independent move preserves all remaining observations.
fn check_orders(
    state: &axionomy_store::State<paths::Paths>,
    exchanges: &[&paths::Exchange],
    protected: &mut Protection,
) -> Result<()> {
    for (index, exchange) in exchanges.iter().enumerate() {
        let mut state = state.clone();
        let receipt = state
            .apply((*exchange).clone())
            .context("observation exchanges are not jointly feasible")?;
        ensure!(
            receipt.opened().is_empty() && receipt.closed().is_empty(),
            "an observation exchange must preserve its account identities"
        );
        for delta in receipt.deltas() {
            let assets = protected
                .accounts
                .entry(delta.account().clone())
                .or_default();
            assets.extend(
                delta
                    .consumed()
                    .iter()
                    .chain(delta.produced().iter())
                    .chain(delta.preserved().iter())
                    .map(|(asset, _)| asset.clone()),
            );
        }
        let remaining = exchanges
            .iter()
            .enumerate()
            .filter_map(|(i, exchange)| (i != index).then_some(*exchange))
            .collect::<Vec<_>>();
        check_orders(&state, &remaining, protected)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nexus::{ledger, world};
    use axionomy::basket;
    use axionomy_engine::{CandidateSet, Version};
    use serde_json::json;

    #[test]
    fn individually_affordable_observations_cannot_share_the_last_native_unit() {
        let economy = paths::EconomyBuilder::new()
            .account(path!("rover/shared"), basket([(path!("cargo"), 1)]).into())
            .rate(path!("deliver"), fixture::delivery_rate())
            .build()
            .unwrap();
        let opening = axionomy_store::State::new(economy);
        let exchange = fixture::exchange("shared");
        assert!(opening.clone().apply(exchange.clone()).is_ok());
        assert!(
            Protection::admit(
                &opening,
                &BTreeMap::from([
                    ("first".into(), exchange.clone()),
                    ("second".into(), exchange)
                ])
            )
            .is_err()
        );
    }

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
                    .rate(path!("deliver"), fixture::delivery_rate())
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
            "effects":[{"set":set,"exchange":detour,"reroute":{"entity":"cart","destinationXzM":[9.0,1.0]}}]
        }))
        .unwrap();
        let rover = serde_json::from_value(json!({
            "vehicleUrl":"cart.wasm","entity":"cart","startXzM":[0.0,0.0],"destinationXzM":[5.0,0.0],
            "cruiseMps":1.0,"arrivalRadiusM":0.5,"settleTicks":12
        })).unwrap();
        let bytes = std::fs::read(package).unwrap();
        let bindings = BTreeMap::from([(
            "cart".into(),
            ResolvedBinding {
                entity: veoveo_ontology::EntityId::new("https://example.invalid/cart").unwrap(),
                instance: None,
                exchange: fixture::exchange("cart"),
            },
        )]);
        let policy = RoutePolicy {
            mode: RouteMode::PermitRequired,
            caller: true,
            script: true,
            native: true,
        };
        let authored = Authored::admit(
            &specification,
            &bytes,
            std::slice::from_ref(&rover),
            &bindings,
            policy,
        )
        .unwrap();
        let native_world = authored.native_world(world::fixture::meaning());
        let normal_zip = axionomy_engine::zipped(&bytes).unwrap();
        assert_eq!(
            Authored::admit(&specification, &normal_zip, &[rover], &bindings, policy)
                .unwrap()
                .opening,
            opening
        );
        let run_store = Store::memory().unwrap();
        assert_eq!(authored.install(&run_store).unwrap(), opening);
        let run = Engine::new(run_store).unwrap();
        assert!(run.referred(&hidden).is_err());
        let moves = authored
            .offers(&run, opening, None, &["cart".into()])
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
        let ledger = ledger::Ledger::open(&path, task, &authored, &native_world).unwrap();
        let native = ledger.engine().unwrap();
        let accounts = [path!("rover/cart")];
        let remaining = ["cart".into()];
        let offers = authored
            .offers(&native, opening, Some(fees.clone()), &remaining)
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
                .check(&native, &refused, &remaining)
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
        let checked = authored.check(&native, &command, &remaining).unwrap();
        assert!(checked.reroute.is_none());
        let applied = ledger
            .apply_move(
                command.clone(),
                checked.exchange.clone(),
                RouteOrigin::Native,
                5,
                None,
            )
            .unwrap();
        let retry = ledger
            .apply_move(
                command.clone(),
                checked.exchange.clone(),
                RouteOrigin::Native,
                5,
                None,
            )
            .unwrap();
        assert_eq!(retry.point, applied.point);
        assert_eq!(
            serde_json::to_value(&retry.receipt).unwrap(),
            serde_json::to_value(&applied.receipt).unwrap()
        );
        assert!(
            ledger
                .apply_move(command, checked.exchange, RouteOrigin::Caller, 5, None)
                .is_err()
        );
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
        let report = json!({"taskId":task,"inputDigests":{"world":native_world.meaning},"physical":{"mission":{"lastTick":5,"point":applied.point.point(),
            "observations":[],"nativeMoves":[applied],"nativeEconomy":authored.description()}}});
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

#[cfg(test)]
pub(super) mod fixture {
    use super::*;
    use axionomy::{Quantity, basket, path};

    pub fn delivery_rate() -> paths::Rate {
        paths::Rate::new()
            .consume(path!("rover"), basket([(path!("cargo"), 1)]))
            .produce(path!("rover"), basket([(path!("delivered"), 1)]))
    }
    pub fn exchange(entity: &str) -> paths::Exchange {
        paths::Exchange::new(path!("deliver"), Quantity::new(1))
            .bind(path!("rover"), format!("rover/{entity}").parse().unwrap())
    }
    pub fn package_with_route(
        entities: &[String],
        route: Option<RouteEffect>,
    ) -> (Specification, Vec<u8>) {
        let mut model = paths::EconomyBuilder::new().rate(path!("deliver"), delivery_rate());
        let mut candidate_sets = Vec::new();
        let mut effects = Vec::new();
        let mut definitions = Vec::new();
        if let Some(route) = route {
            model = model.rate(
                path!("detour"),
                paths::Rate::new().consume(path!("rover"), basket([(path!("permit"), 1)])),
            );
            let set: CandidatesPath = path!("fixture/dispatch");
            let exchange = paths::Exchange::new(path!("detour"), Quantity::new(1)).bind(
                path!("rover"),
                format!("rover/{}", route.entity).parse().unwrap(),
            );
            effects.push(Effect {
                set: set.clone(),
                exchange,
                route,
            });
            candidate_sets.push(set);
            definitions.push("candidates/fixture/dispatch".parse().unwrap());
        }
        for entity in entities {
            let account = if effects.iter().any(|effect| &effect.route.entity == entity) {
                basket([(path!("cargo"), 1), (path!("permit"), 1)])
            } else {
                basket([(path!("cargo"), 1)])
            };
            model = model.account(
                format!("rover/{entity}").parse().unwrap(),
                paths::Account::from(account),
            );
        }
        let native = Engine::new(Store::memory().unwrap()).unwrap();
        let opening = native.author(model.build().unwrap()).unwrap();
        let initial_ref: RefPath = "fixture/start".parse().unwrap();
        native.refer(&initial_ref, opening).unwrap();
        for effect in &effects {
            native
                .keep_candidates(
                    &effect.set,
                    &axionomy_engine::CandidateSet::Listed(vec![effect.exchange.clone()]),
                )
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package.redb");
        let store = Store::open(&path).unwrap();
        native
            .export(
                &"fixture".parse().unwrap(),
                axionomy_engine::Version {
                    major: 1,
                    minor: 0,
                    patch: 0,
                },
                Contents {
                    refs: vec![initial_ref.clone()],
                    definitions,
                },
                &store,
            )
            .unwrap();
        drop(store);
        (
            Specification {
                url: "fixture.redb".into(),
                initial_ref,
                candidate_sets,
                effects,
            },
            std::fs::read(path).unwrap(),
        )
    }
}
