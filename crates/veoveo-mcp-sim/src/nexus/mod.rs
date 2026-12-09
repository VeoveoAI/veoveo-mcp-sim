//! Caller-authorized Nexus scenarios and per-vehicle WebAssembly.
mod fetch;
mod ledger;
mod model;
mod physics;
mod task;
pub(crate) use task::{Admitted, AdmittedNexus, run};
mod vehicle;

use crate::api::{
    Digest, NexusRunRequest,
    vehicle::{PropertyValue, ScenarioVehicle, ScenarioVehicles, VehicleModel},
};
use anyhow::{Result, bail, ensure};
use rhai::{
    AST, Engine, EvalAltResult, ImmutableString, Scope, module_resolvers::StaticModuleResolver,
};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use veoveo_hub_sdk::client::HubClient;

const MAX_SCENARIO_BYTES: usize = 128 * 1024;
const MAX_FETCH_BYTES: usize = 64 * 1024;
const MAX_FETCHES: usize = 4;

#[derive(Debug, thiserror::Error)]
#[error("invalid Nexus scenario: {0}")]
pub(crate) struct InvalidScenario(String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InputDigests {
    scenario: Digest,
    vehicles: Vec<Digest>,
    setup_data: Vec<Digest>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GeographicAnchor {
    latitude: f64,
    longitude: f64,
    ellipsoid_height_m: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scenario {
    vehicles: Vec<Rover>,
    max_ticks: u32,
    geographic_anchor: Option<GeographicAnchor>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rover {
    #[serde(skip_serializing)]
    vehicle_url: String,
    entity: String,
    #[serde(default)]
    properties: Vec<PropertyValue>,
    start_xz_m: [f32; 2],
    destination_xz_m: [f32; 2],
    cruise_mps: f32,
    arrival_radius_m: f32,
    settle_ticks: u32,
}

impl Scenario {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=4).contains(&self.vehicles.len()),
            "scenario requires one to four vehicles"
        );
        ensure!(
            (1..=3600).contains(&self.max_ticks),
            "physics tick budget must be in 1..=3600"
        );
        let mut identities = std::collections::BTreeSet::new();
        for vehicle in &self.vehicles {
            vehicle.validate()?;
            ensure!(
                identities.insert(&vehicle.entity),
                "vehicle identifiers must be distinct"
            );
        }
        if let Some(anchor) = &self.geographic_anchor {
            ensure!(
                (-90.0..=90.0).contains(&anchor.latitude)
                    && (-180.0..=180.0).contains(&anchor.longitude)
                    && (-11_000.0..=100_000_000.0).contains(&anchor.ellipsoid_height_m),
                "geographic anchor is outside the WGS84 coordinate bounds"
            );
        }
        Ok(())
    }
}

impl Rover {
    fn validate(&self) -> Result<()> {
        ensure!(
            (1..=64).contains(&self.entity.len())
                && self
                    .entity
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
            "entity must be a short lowercase identifier"
        );
        ensure!(
            self.start_xz_m
                .into_iter()
                .chain(self.destination_xz_m)
                .all(|value| (-100.0..=100.0).contains(&value)),
            "route coordinates must be within 100 metres of the origin"
        );
        ensure!(
            (0.5..=8.0).contains(&self.cruise_mps),
            "cruise speed is outside the supported envelope"
        );
        ensure!(
            (0.10..=2.0).contains(&self.arrival_radius_m),
            "arrival radius is outside the supported envelope"
        );
        ensure!(
            (1..=120).contains(&self.settle_ticks),
            "settling interval must be in 1..=120 ticks"
        );
        Ok(())
    }
}

struct Rules {
    engine: Engine,
    ast: AST,
}

impl Rules {
    fn delivery(&self, distance_m: f32, speed_mps: f32, settled_ticks: u32) -> Result<bool> {
        self.engine
            .call_fn(
                &mut Scope::new(),
                &self.ast,
                "delivered",
                (
                    f64::from(distance_m),
                    f64::from(speed_mps),
                    i64::from(settled_ticks),
                ),
            )
            .map_err(|error| script_error("delivery condition", error.position()))
    }
}

fn script_error(phase: &str, position: rhai::Position) -> anyhow::Error {
    anyhow::anyhow!("Rhai {phase} failed at {position}")
}

struct Loaded {
    scenario: Scenario,
    rules: Rules,
    rovers: Vec<vehicle::Vehicle>,
    digests: InputDigests,
}

#[derive(Clone)]
struct SetupUrls {
    reader: fetch::Reader,
    base: url::Url,
    handle: tokio::runtime::Handle,
    digest_log: Arc<Mutex<Vec<Option<Digest>>>>,
}

impl SetupUrls {
    fn read<T>(
        &self,
        relative: &str,
        limit: usize,
        project: impl FnOnce(fetch::Source) -> Result<T>,
    ) -> Result<T, Box<EvalAltResult>> {
        let mut log = self.digest_log.lock().expect("setup fetches are serial");
        if log.len() >= MAX_FETCHES {
            return Err("scenario setup exceeded its fetch budget".into());
        }
        // Saving an attempted read prevents a caught script error from defeating the budget.
        log.push(None);
        let url = self.base.join(relative).map_err(|_| "invalid setup URL")?;
        let source = self
            .handle
            .block_on(self.reader.get(url, limit))
            .map_err(|_| "scenario setup input is unavailable")?;
        let digest = source.digest();
        let output = project(source).map_err(|_| "scenario setup input has invalid content")?;
        *log.last_mut().expect("reserved fetch") = Some(digest);
        Ok(output)
    }
}

fn rhai_engine() -> Engine {
    let mut engine = Engine::new();
    engine
        .set_module_resolver(StaticModuleResolver::new())
        .set_max_operations(300_000)
        .set_max_expr_depths(64, 32)
        .set_max_call_levels(32)
        .set_max_array_size(4096)
        .set_max_map_size(256)
        .set_max_string_size(MAX_SCENARIO_BYTES)
        .on_print(|_| {})
        .on_debug(|_, _, _| {});
    engine
}

struct Setup {
    scenario: Scenario,
    rules: Rules,
    scenario_sha256: Digest,
    setup_data: Vec<Digest>,
    urls: SetupUrls,
}

async fn setup(hub: url::Url, caller: HubClient, scenario_url: &str) -> Result<Setup> {
    let reader = fetch::Reader::new(hub, caller)?;
    let start =
        url::Url::parse(scenario_url).map_err(|_| anyhow::anyhow!("invalid scenario URL"))?;
    let source = reader.get(start, MAX_SCENARIO_BYTES).await?;
    let scenario_sha256 = source.digest();
    let urls = SetupUrls {
        reader,
        base: source.url,
        handle: tokio::runtime::Handle::current(),
        digest_log: Arc::new(Mutex::new(Vec::new())),
    };
    tokio::task::spawn_blocking(move || {
        let source = std::str::from_utf8(&source.bytes)?;
        let mut engine = rhai_engine();
        model::register(&mut engine);
        let reads = urls.clone();
        engine.register_fn("fetch", move |relative: ImmutableString| {
            reads.read(relative.as_str(), MAX_FETCH_BYTES, |source| {
                Ok(String::from_utf8(source.bytes)?)
            })
        });
        let reads = urls.clone();
        engine.register_fn("describe_vehicle", move |relative: ImmutableString| {
            reads.read(relative.as_str(), vehicle::MAX_MODULE_BYTES, |source| {
                Ok(model::compile(source)?.info)
            })
        });
        let ast = engine
            .compile(source)
            .map_err(|error| script_error("compilation", error.position()))?;
        let value = engine
            .call_fn::<rhai::Map>(&mut Scope::new(), &ast, "scenario", ())
            .map_err(|error| script_error("scenario setup", error.position()))?;
        let scenario: Scenario = rhai::serde::from_dynamic(&rhai::Dynamic::from_map(value))
            .map_err(|_| anyhow::anyhow!("scenario() returned an invalid configuration"))?;
        scenario.validate()?;
        let rules = Rules {
            engine: rhai_engine(),
            ast: ast.clone_functions_only(),
        };
        // Require the callback shape and return type before admitting the run.
        rules.delivery(0.0, 0.0, 0)?;
        let setup_data = urls
            .digest_log
            .lock()
            .expect("setup fetches are serial")
            .iter()
            .cloned()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| anyhow::anyhow!("a scenario setup fetch did not return usable bytes"))?;
        Ok(Setup {
            scenario,
            rules,
            scenario_sha256,
            setup_data,
            urls,
        })
    })
    .await?
}

async fn compiled(reader: &fetch::Reader, url: url::Url) -> Result<model::Compiled> {
    let source = reader.get(url, vehicle::MAX_MODULE_BYTES).await?;
    tokio::task::spawn_blocking(move || model::compile(source))
        .await?
        .map_err(|_| anyhow::anyhow!("vehicle module failed descriptor and WebAssembly validation"))
}

async fn load(hub: url::Url, caller: HubClient, request: &NexusRunRequest) -> Result<Loaded> {
    let Setup {
        scenario,
        rules,
        scenario_sha256,
        setup_data,
        urls,
    } = setup(hub, caller, &request.scenario_url).await?;
    let mut rovers = Vec::with_capacity(scenario.vehicles.len());
    let mut vehicle_digests = Vec::with_capacity(scenario.vehicles.len());
    for input in &scenario.vehicles {
        let url = urls
            .base
            .join(&input.vehicle_url)
            .map_err(|_| anyhow::anyhow!("invalid vehicle URL"))?;
        let model = compiled(&urls.reader, url).await?;
        vehicle_digests.push(model.info.sha256.clone());
        let properties = input.properties.clone();
        let rover =
            tokio::task::spawn_blocking(move || vehicle::Vehicle::admit(model, &properties))
                .await?
                .map_err(|_| {
                    anyhow::anyhow!(
                        "vehicle module failed ABI admission or rejected its properties"
                    )
                })?;
        rovers.push(rover);
    }
    let digests = InputDigests {
        scenario: scenario_sha256,
        vehicles: vehicle_digests,
        setup_data,
    };
    Ok(Loaded {
        scenario,
        rules,
        rovers,
        digests,
    })
}

pub(crate) async fn inspect_model(
    hub: url::Url,
    caller: HubClient,
    model_url: &str,
) -> Result<VehicleModel> {
    let url = url::Url::parse(model_url).map_err(|_| anyhow::anyhow!("invalid vehicle URL"))?;
    let reader = fetch::Reader::new(hub, caller)?;
    Ok(compiled(&reader, url).await?.info)
}

pub(crate) async fn list_models(
    hub: url::Url,
    caller: HubClient,
    scenario_url: &str,
) -> Result<ScenarioVehicles> {
    let Setup {
        scenario_sha256,
        scenario,
        urls,
        ..
    } = setup(hub, caller, scenario_url).await?;
    let mut vehicles = Vec::with_capacity(scenario.vehicles.len());
    for input in scenario.vehicles {
        let url = urls
            .base
            .join(&input.vehicle_url)
            .map_err(|_| anyhow::anyhow!("invalid vehicle URL"))?;
        let model = compiled(&urls.reader, url).await?.info;
        let effective_properties = model::effective(&model.descriptor, &input.properties)?;
        vehicles.push(ScenarioVehicle {
            entity: input.entity,
            model,
            effective_properties,
        });
    }
    Ok(ScenarioVehicles {
        scenario_sha256,
        vehicles,
    })
}

pub(crate) async fn admit(
    hub: url::Url,
    caller: HubClient,
    input: &NexusRunRequest,
) -> Result<InputDigests, InvalidScenario> {
    load(hub, caller, input)
        .await
        .map(|loaded| loaded.digests)
        .map_err(|error| InvalidScenario(error.to_string()))
}

async fn verify(
    hub: url::Url,
    caller: HubClient,
    input: &NexusRunRequest,
    admitted: &InputDigests,
) -> Result<Loaded> {
    let loaded = load(hub, caller, input).await?;
    if &loaded.digests != admitted {
        bail!("simulation input bytes changed after admission");
    }
    Ok(loaded)
}
