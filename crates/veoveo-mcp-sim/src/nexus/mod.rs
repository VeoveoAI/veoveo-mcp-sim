//! Caller-authorized Nexus scenarios and per-vehicle WebAssembly.
pub(crate) mod actions;
pub(crate) mod browser;
pub(crate) mod compare;
pub(crate) mod economy;
pub(crate) mod evidence;
pub(crate) mod family;
mod fetch;
mod fork;
pub(crate) mod ledger;
pub(crate) mod live;
pub(crate) mod metric;
mod model;
mod physics;
pub(crate) mod recording_geography;
pub(crate) mod script;
mod task;
#[cfg(test)]
mod test_world;
mod visuals;
pub(crate) mod world;
pub(crate) use task::{Admitted, AdmittedNexus, run};

use crate::api::{
    Digest, RunCall,
    ground::GroundGrid,
    live::GeographicAnchor,
    vehicle::{PropertyValue, ScenarioVehicle, ScenarioVehicles, VehicleModel},
};
use crate::physics_kernel::vehicle;
use crate::relationships::{ParentRun, ParentUnavailable};
use anyhow::{Context as _, Result, ensure};
use rhai::{AST, Engine, EvalAltResult, Scope};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use veoveo_hub_sdk::client::HubClient;
use veoveo_mcp_artifact::client::ArtifactClient;
use veoveo_task::TaskSnapshot;
use veoveo_types::TaskId;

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
    script: veoveo_types::Sha384Digest,
    pub(crate) world: crate::api::ObservationMeaning,
    vehicles: Vec<Digest>,
    setup_data: Vec<Digest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    visuals: Vec<Digest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ground: Option<Digest>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scenario {
    vehicles: Vec<Rover>,
    max_ticks: u32,
    geographic_anchor: Option<GeographicAnchor>,
    ground: Option<GroundGrid>,
    world: world::Specification,
}

pub(crate) fn ground_digest(ground: &GroundGrid) -> Result<Digest> {
    let normalized = serde_json::to_vec(ground)?;
    Ok(crate::admission::digest(&normalized))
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
        ensure!(
            self.ground.as_ref().is_none_or(GroundGrid::valid),
            "invalid scenario ground grid"
        );
        let mut identities = std::collections::BTreeSet::new();
        for vehicle in &self.vehicles {
            vehicle.validate()?;
            ensure!(
                identities.insert(&vehicle.entity),
                "vehicle identifiers must be distinct"
            );
        }
        ensure!(
            self.geographic_anchor
                .as_ref()
                .is_none_or(GeographicAnchor::valid),
            "geographic anchor is outside the WGS84 coordinate bounds"
        );
        Ok(())
    }
}

use crate::physics_kernel::in_arena;

impl Rover {
    fn physical_config(&self) -> crate::physics_kernel::VehicleConfig {
        crate::physics_kernel::VehicleConfig {
            entity: self.entity.clone(),
            start_xz_m: self.start_xz_m,
            destination_xz_m: self.destination_xz_m,
            cruise_mps: self.cruise_mps,
            arrival_radius_m: self.arrival_radius_m,
            settle_ticks: self.settle_ticks,
        }
    }

    fn validate(&self) -> Result<()> {
        self.physical_config().validate()
    }
}

struct Rules {
    engine: Engine,
    ast: AST,
    step_hook: Option<(StepHook, Engine)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepHook {
    Tick,
    Observation,
}

impl StepHook {
    fn name(self) -> &'static str {
        match self {
            Self::Tick => "on_tick",
            Self::Observation => "on_observation",
        }
    }

    fn from_ast(ast: &AST) -> Option<Self> {
        [Self::Tick, Self::Observation].into_iter().find(|hook| {
            ast.iter_functions()
                .any(|function| function.name == hook.name() && function.params.len() == 2)
        })
    }
}

#[derive(Clone)]
struct TickRover {
    entity: String,
    distance_m: f64,
    speed_mps: f64,
    observed_this_tick: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AuthoredRoute {
    entity: String,
    destination_xz_m: [f32; 2],
}

impl Rules {
    fn new(ast: AST, observation: Engine, after_step: Engine) -> Self {
        let step_hook = StepHook::from_ast(&ast).map(|hook| (hook, after_step));
        Self {
            engine: observation,
            ast,
            step_hook,
        }
    }

    fn after_step(
        &self,
        tick: u32,
        delivered: bool,
        rovers: impl FnOnce() -> Vec<TickRover>,
    ) -> Result<Option<AuthoredRoute>> {
        let Some((hook, engine)) = &self.step_hook else {
            return Ok(None);
        };
        if *hook == StepHook::Observation && !delivered {
            return Ok(None);
        }
        let name = hook.name();
        let observations: rhai::Array = rovers().into_iter().map(rhai::Dynamic::from).collect();
        let value = engine
            .call_fn::<rhai::Dynamic>(
                &mut Scope::new(),
                &self.ast,
                name,
                (i64::from(tick), observations),
            )
            .map_err(|error| script_error(name, error.position()))?;
        if value.is_unit() {
            return Ok(None);
        }
        let route = rhai::serde::from_dynamic::<serde_json::Value>(&value)
            .ok()
            .and_then(|value| serde_json::from_value::<AuthoredRoute>(value).ok())
            .ok_or_else(|| {
                anyhow::anyhow!("Rhai {name} must return () or one valid reroute map")
            })?;
        ensure!(
            route.destination_xz_m.into_iter().all(in_arena),
            "Rhai {name} reroute is outside the simulation arena"
        );
        Ok(Some(route))
    }

    fn qualifies(&self, distance_m: f32, speed_mps: f32, settled_ticks: u32) -> Result<bool> {
        self.engine
            .call_fn(
                &mut Scope::new(),
                &self.ast,
                "qualifies",
                (
                    f64::from(distance_m),
                    f64::from(speed_mps),
                    i64::from(settled_ticks),
                ),
            )
            .map_err(|error| script_error("observation predicate", error.position()))
    }
}

fn register_tick_rover(engine: &mut Engine) {
    engine
        .register_type_with_name::<TickRover>("TickRover")
        .register_get("entity", |rover: &mut TickRover| rover.entity.clone())
        .register_get("distance_m", |rover: &mut TickRover| rover.distance_m)
        .register_get("speed_mps", |rover: &mut TickRover| rover.speed_mps)
        .register_get("observed_this_tick", |rover: &mut TickRover| {
            rover.observed_this_tick
        });
}

fn script_error(phase: &str, position: rhai::Position) -> anyhow::Error {
    anyhow::anyhow!("Rhai {phase} failed at {position}")
}

struct Loaded {
    scenario: Scenario,
    rules: Rules,
    rovers: Vec<vehicle::Vehicle>,
    digests: InputDigests,
    economics: economy::Authored,
    browser_inputs: Vec<browser::VehicleModule>,
}

struct Prepared {
    scenario: Scenario,
    rules: Rules,
    models: Vec<model::Compiled>,
    digests: InputDigests,
    economics: economy::Authored,
    browser_inputs: Vec<browser::VehicleModule>,
    visual_sources: visuals::Sources,
    script: script::Admission,
    world: world::Admission,
    scenario_url: String,
}

type SetupDigest = (Digest, Option<crate::api::NativeSourceReceipt>);

#[derive(Clone)]
struct SetupUrls {
    reader: fetch::Reader,
    base: url::Url,
    handle: tokio::runtime::Handle,
    digest_log: Arc<Mutex<Vec<Option<SetupDigest>>>>,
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
        let receipt = self
            .reader
            .logical_scenario(&source)
            .and_then(|logical| logical.map(|pin| source.receipt(pin)).transpose())
            .map_err(|_| "scenario setup source identity is unavailable")?;
        let output = project(source).map_err(|_| "scenario setup input has invalid content")?;
        *log.last_mut().expect("reserved fetch") = Some((digest, receipt));
        Ok(output)
    }
}

struct Setup {
    scenario: Scenario,
    rules: Rules,
    scenario_sha256: Digest,
    script: script::Admission,
    setup_data: Vec<Digest>,
    urls: SetupUrls,
}

async fn setup(
    hub: url::Url,
    caller: HubClient,
    scenario_url: &str,
    expected: Option<&Digest>,
) -> Result<Setup> {
    let reader = fetch::Reader::new(hub, caller)?;
    let start =
        url::Url::parse(scenario_url).map_err(|_| anyhow::anyhow!("invalid scenario URL"))?;
    let source = reader.get(start, MAX_SCENARIO_BYTES).await?;
    let scenario_sha256 = source.digest();
    ensure!(
        expected.is_none_or(|digest| *digest == scenario_sha256),
        "scenario bytes do not match the expected input"
    );
    let logical = reader.logical_scenario(&source)?;
    let admitted = logical.clone().map(|pin| source.receipt(pin)).transpose()?;
    let base = logical
        .as_ref()
        .map(|source| reader.lore_url(source))
        .transpose()?
        .unwrap_or(source.url.clone());
    let urls = SetupUrls {
        reader,
        base,
        handle: tokio::runtime::Handle::current(),
        digest_log: Arc::new(Mutex::new(Vec::new())),
    };
    tokio::task::spawn_blocking(move || {
        let source = std::str::from_utf8(&source.bytes)?;
        let fetch = urls.clone();
        let models = urls.clone();
        let (engine, rules, mut script) = script::admit(
            source,
            admitted,
            &urls.reader,
            &urls.handle,
            move |relative| {
                fetch.read(relative.as_str(), MAX_FETCH_BYTES, |source| {
                    Ok(String::from_utf8(source.bytes)?)
                })
            },
            move |relative| {
                models.read(relative.as_str(), vehicle::MAX_MODULE_BYTES, |source| {
                    Ok(model::compile(&source)?.info)
                })
            },
        )?;
        let value = engine
            .call_fn::<rhai::Map>(&mut Scope::new(), &rules.ast, "scenario", ())
            .map_err(|error| script_error("scenario setup", error.position()))?;
        // Rhai floats are f64. Decode the normal numeric representation before
        // narrowing the physical fields to the solver's f32 contract.
        let config =
            rhai::serde::from_dynamic::<serde_json::Value>(&rhai::Dynamic::from_map(value))
                .map_err(|_| anyhow::anyhow!("scenario() returned unsupported value types"))?;
        let scenario: Scenario = serde_json::from_value(config)
            .map_err(|_| anyhow::anyhow!("scenario() returned an invalid configuration"))?;
        scenario.validate()?;
        // Require the callback shape and return type before admitting the run.
        rules.qualifies(0.0, 0.0, 0)?;
        let setup_inputs = urls
            .digest_log
            .lock()
            .expect("setup fetches are serial")
            .iter()
            .cloned()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| anyhow::anyhow!("a scenario setup fetch did not return usable bytes"))?;
        let (setup_data, native_setup) = setup_inputs.into_iter().unzip();
        script.setup = native_setup;
        Ok(Setup {
            scenario,
            rules,
            scenario_sha256,
            script,
            setup_data,
            urls,
        })
    })
    .await?
}

async fn compiled(
    reader: &fetch::Reader,
    url: url::Url,
) -> Result<(model::Compiled, fetch::Source)> {
    let source = reader.get(url, vehicle::MAX_MODULE_BYTES).await?;
    tokio::task::spawn_blocking(move || Ok::<_, anyhow::Error>((model::compile(&source)?, source)))
        .await?
        .map_err(|_| anyhow::anyhow!("vehicle module failed descriptor and WebAssembly validation"))
}

async fn load(
    hub: url::Url,
    caller: HubClient,
    request: &RunCall,
    expected: Option<&InputDigests>,
) -> Result<Prepared> {
    let Setup {
        scenario,
        rules,
        scenario_sha256,
        mut script,
        mut setup_data,
        urls,
    } = setup(
        hub,
        caller,
        request
            .scenario_url
            .as_deref()
            .context("a scenario URL is required")?,
        expected.map(|input| &input.scenario),
    )
    .await?;
    let (world, economics, package_digest) = world::admit(
        &urls.reader,
        script.scenario.as_ref().map(|receipt| &receipt.logical),
        &scenario.world,
        &scenario.vehicles,
    )
    .await?;
    setup_data.push(package_digest);
    let mut models = Vec::with_capacity(scenario.vehicles.len());
    let mut browser_inputs = Vec::new();
    let mut vehicle_digests = Vec::with_capacity(scenario.vehicles.len());
    let mut visual_digests = Vec::new();
    let mut visual_admission = visuals::Admission::default();
    for input in &scenario.vehicles {
        let url = urls
            .base
            .join(&input.vehicle_url)
            .map_err(|_| anyhow::anyhow!("invalid vehicle URL"))?;
        let (mut model, module) = compiled(&urls.reader, url).await?;
        let source = urls
            .reader
            .logical_scenario(&module)?
            .map(|logical| module.receipt(logical))
            .transpose()?;
        script.models.push(script::ModelAdmission {
            entity: input.entity.clone(),
            source,
        });
        let visuals = match &mut model.ground {
            Some(ground) => {
                visual_admission
                    .bind(&urls.reader, &module, &input.entity, ground)
                    .await?
            }
            None => Default::default(),
        };
        visual_digests.extend(visuals.values().cloned());
        vehicle_digests.push(model.info.sha256.clone());
        let properties = model::effective(&model.info.descriptor, &input.properties)?;
        if request.execution == crate::api::RunExecution::Browser {
            browser_inputs.push(browser::VehicleModule::new(
                input.physical_config(),
                module.bytes,
                model.info.sha256.clone(),
                properties,
                visuals,
            ));
        }
        models.push(model);
    }
    let part_count = models
        .iter()
        .filter_map(|model| model.info.assembly.as_ref())
        .map(|assembly| assembly.parts.len())
        .sum::<usize>();
    ensure!(
        crate::api::assembly::recording_fits(scenario.max_ticks, part_count),
        "assembly part samples would exceed the recording byte budget"
    );
    if let Some(ground) = &scenario.ground {
        let assemblies = scenario
            .vehicles
            .iter()
            .zip(&models)
            .filter_map(|(input, model)| Some((input.physical_config(), model.ground.as_ref()?)));
        crate::physics_kernel::validate_assembly_terrain(ground, assemblies)?;
    }
    script.visuals.extend_from_slice(visual_admission.slots());
    let digests = InputDigests {
        scenario: scenario_sha256,
        script: script.digest()?,
        world: world.meaning()?,
        vehicles: vehicle_digests,
        setup_data,
        visuals: visual_digests,
        ground: scenario.ground.as_ref().map(ground_digest).transpose()?,
    };
    ensure!(
        expected.is_none_or(|input| *input == digests),
        "vehicle or setup bytes do not match the expected inputs"
    );
    Ok(Prepared {
        scenario,
        rules,
        models,
        digests,
        economics,
        browser_inputs,
        visual_sources: visual_admission.sources(),
        script,
        world,
        scenario_url: urls.base.to_string(),
    })
}

pub(crate) async fn inspect_model(
    hub: url::Url,
    caller: HubClient,
    model_url: &str,
) -> Result<VehicleModel> {
    let url = url::Url::parse(model_url).map_err(|_| anyhow::anyhow!("invalid vehicle URL"))?;
    let reader = fetch::Reader::new(hub, caller)?;
    Ok(compiled(&reader, url).await?.0.info)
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
    } = setup(hub, caller, scenario_url, None).await?;
    let mut vehicles = Vec::with_capacity(scenario.vehicles.len());
    for input in scenario.vehicles {
        let url = urls
            .base
            .join(&input.vehicle_url)
            .map_err(|_| anyhow::anyhow!("invalid vehicle URL"))?;
        let model = compiled(&urls.reader, url).await?.0.info;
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

fn compatible_fork_placement(
    tick: u32,
    parent: crate::api::RunExecution,
    child: crate::api::RunExecution,
) -> bool {
    tick == 0 || parent == child
}

pub(crate) async fn admit<F, Fut>(
    hub: url::Url,
    caller: HubClient,
    mut request: RunCall,
    owned_task: F,
) -> Result<AdmittedNexus, InvalidScenario>
where
    F: FnOnce(TaskId) -> Fut + Send,
    Fut: Future<Output = Option<TaskSnapshot>> + Send,
{
    let prepare = async {
        if let Some(choice) = &mut request.fork_move {
            choice.set = choice
                .set
                .parse::<axionomy_engine::CandidatesPath>()?
                .to_string();
        }
        ensure!(
            request.fork_move.is_none() || request.fork_point.is_some(),
            "a starting move requires a native fork point"
        );
        let parent = if let Some(artifact) = request.parent_report {
            let artifacts = ArtifactClient::new(caller.clone(), reqwest::Client::new());
            let report = crate::runs::inspect_report(artifact, &artifacts)
                .await
                .map_err(|_| ParentUnavailable)?;
            ensure!(
                report.report == artifact && report.document["backend"] == "nexus",
                ParentUnavailable
            );
            let required: InputDigests =
                serde_json::from_value(report.document["inputDigests"].clone())
                    .map_err(|_| ParentUnavailable)?;
            let run: TaskId = serde_json::from_value(report.document["taskId"].clone())
                .map_err(|_| ParentUnavailable)?;
            if request.scenario_url.is_none() || request.fork_point.is_some() {
                let saved = owned_task(run)
                    .await
                    .and_then(|task| retained_scenario(task, &required));
                if request.fork_point.is_some() {
                    ensure!(saved.is_some(), ParentUnavailable);
                }
                if request.scenario_url.is_none() {
                    request.scenario_url = saved;
                    ensure!(
                        request.scenario_url.is_some(),
                        "the original Task source is unavailable; supply a fresh scenario URL"
                    );
                }
            }
            let fork = match request.fork_point.as_deref() {
                Some(point) => {
                    let evidence = fork::read(&report, run, point, &artifacts).await?;
                    ensure!(
                        compatible_fork_placement(
                            evidence.binding.tick,
                            task::execution(&report.document)?,
                            request.execution
                        ),
                        "a stepped fork needs the parent's execution location; use Run again to choose another location"
                    );
                    Some(evidence)
                }
                None => None,
            };
            Some((
                ParentRun {
                    artifact,
                    sha256: report.sha256,
                },
                required,
                fork,
            ))
        } else {
            ensure!(
                request.fork_point.is_none(),
                "a fork point requires a parent report"
            );
            ensure!(
                request.scenario_url.is_some(),
                "a scenario URL or parent report is required"
            );
            None
        };
        let prepared = load(
            hub,
            caller,
            &request,
            parent.as_ref().map(|(_, input, _)| input),
        )
        .await?;
        if let Some((_, _, Some(fork))) = &parent {
            ensure!(
                fork.recording.ground == prepared.scenario.ground,
                "the retained parent ground differs from the scenario"
            );
        }
        if let Some(choice) = &request.fork_move {
            let evidence = parent
                .as_ref()
                .and_then(|(_, _, fork)| fork.as_ref())
                .context("missing native fork evidence")?;
            let economy = &prepared.economics;
            let engine = axionomy_engine::Engine::new(axionomy_store::Store::from_bytes(
                &evidence.snapshot,
            )?)?;
            let command = choice.request(evidence.binding.parent_task, evidence.point)?;
            let remaining = evidence.remaining_vehicles(&engine, &prepared.scenario.vehicles)?;
            let checked = economy
                .check(&engine, &command, &remaining)
                .map_err(|error| anyhow::anyhow!("{}", error.message()))?;
            ensure!(
                checked.reroute.is_none() || economy.route_policy.native,
                "native route proposals are not admitted by this world"
            );
        }
        request.scenario_url = Some(prepared.scenario_url.clone());
        Ok::<_, anyhow::Error>(AdmittedNexus {
            request,
            input: prepared.digests,
            script: prepared.script,
            world: prepared.world,
            visual_sources: prepared.visual_sources,
            fork: parent
                .as_ref()
                .and_then(|(_, _, fork)| fork.as_ref().map(|fork| fork.binding.clone())),
            parent_report: parent.map(|(binding, _, _)| binding),
        })
    };
    prepare
        .await
        .map_err(|error| InvalidScenario(error.to_string()))
}

pub(crate) async fn inspect_fork_moves<F, Fut>(
    hub: url::Url,
    caller: HubClient,
    input: economy::InspectForkMoves,
    owned_task: F,
) -> Result<economy::MoveList, InvalidScenario>
where
    F: FnOnce(TaskId) -> Fut + Send,
    Fut: Future<Output = Option<TaskSnapshot>> + Send,
{
    let inspect = async {
        let artifacts = ArtifactClient::new(caller.clone(), reqwest::Client::new());
        let report = crate::runs::inspect_report(input.report, &artifacts)
            .await
            .map_err(|_| ParentUnavailable)?;
        ensure!(report.document["backend"] == "nexus", ParentUnavailable);
        let required: InputDigests =
            serde_json::from_value(report.document["inputDigests"].clone())
                .map_err(|_| ParentUnavailable)?;
        let task: TaskId = serde_json::from_value(report.document["taskId"].clone())
            .map_err(|_| ParentUnavailable)?;
        let scenario_url = owned_task(task)
            .await
            .and_then(|task| retained_scenario(task, &required))
            .context(ParentUnavailable)?;
        let point = input.point.to_string();
        let evidence = fork::read(&report, task, &point, &artifacts).await?;
        let prepared = load(
            hub,
            caller,
            &RunCall {
                execution: crate::api::RunExecution::Background,
                scenario_url: Some(scenario_url),
                parent_report: Some(input.report),
                fork_point: Some(point),
                fork_move: None,
            },
            Some(&required),
        )
        .await?;
        let economy = &prepared.economics;
        let engine =
            axionomy_engine::Engine::new(axionomy_store::Store::from_bytes(&evidence.snapshot)?)?;
        let remaining = evidence.remaining_vehicles(&engine, &prepared.scenario.vehicles)?;
        economy
            .offers_native(&engine, evidence.point, input.set, &remaining)
            .map_err(|error| anyhow::anyhow!("{}", error.message()))
    };
    inspect
        .await
        .map_err(|error| InvalidScenario(error.to_string()))
}

fn retained_scenario(task: TaskSnapshot, expected: &InputDigests) -> Option<String> {
    if !task.is_terminal() {
        return None;
    }
    saved_scenario(task.request, expected)
}

fn saved_scenario(request: serde_json::Value, expected: &InputDigests) -> Option<String> {
    let saved: Admitted = serde_json::from_value(request).ok()?;
    if saved.nexus.input != *expected
        || saved.nexus.script.digest().ok()? != expected.script
        || saved.nexus.world.meaning().ok()? != expected.world
    {
        return None;
    }
    saved.nexus.request.scenario_url
}

pub(crate) fn same_fork_move(original: &serde_json::Value, retry: &serde_json::Value) -> bool {
    let open = |request: &serde_json::Value| {
        serde_json::from_value::<Admitted>(request.clone()).map(|admitted| admitted.nexus)
    };
    let (Ok(original), Ok(retry)) = (open(original), open(retry)) else {
        return false;
    };
    original.request.fork_move.is_some()
        && original.request.fork_move == retry.request.fork_move
        && original.request.execution == retry.request.execution
        && original.request.parent_report == retry.request.parent_report
        && original.request.fork_point == retry.request.fork_point
        && original.parent_report == retry.parent_report
        && original.fork == retry.fork
        && original.input == retry.input
}

async fn verify(
    hub: url::Url,
    caller: HubClient,
    input: &RunCall,
    admitted: &InputDigests,
) -> Result<Loaded> {
    let Prepared {
        scenario,
        rules,
        models,
        digests,
        economics,
        browser_inputs,
        ..
    } = load(hub, caller, input, Some(admitted)).await?;
    tokio::task::spawn_blocking(move || {
        let rovers = models
            .into_iter()
            .zip(&scenario.vehicles)
            .map(|(model, input)| vehicle::Vehicle::admit(model, &input.properties))
            .collect::<Result<Vec<_>>>()
            .map_err(|_| {
                anyhow::anyhow!("vehicle module failed ABI admission or rejected its properties")
            })?;
        Ok(Loaded {
            scenario,
            rules,
            rovers,
            digests,
            economics,
            browser_inputs,
        })
    })
    .await?
}

#[cfg(test)]
mod rerun_tests {
    use super::*;
    use veoveo_hub_sdk::client::StaticBearer;

    #[test]
    fn a_task_key_retries_only_the_same_bound_fork_move() {
        let point = format!("run-{}:0", "ab".repeat(16));
        let artifact = veoveo_mcp_artifact::contract::ArtifactId::new();
        let task = TaskId::new();
        let command = uuid::Uuid::new_v4();
        let (_, script) = script::fixture("fn scenario(){#{} } fn qualifies(d,s,n){false}");
        let (_, world, _) = world::fixture::build(&[world::fixture::rover("fixture")]);
        let admitted = serde_json::json!({
            "nexus": {
                "request":{"scenarioUrl":"https://fixture.example/a.rhai",
                    "parentReport":artifact,"forkPoint":point,
                    "forkMove":{"set":"warehouse/dispatch","program":"chosen program","commandId":command}},
                "input":{"scenario":"aa".repeat(32),"script":script.digest().unwrap(),"world":world.meaning().unwrap(),"vehicles":["bb".repeat(32)],"setupData":["cc".repeat(32)]},
                "script":script,"world":world,
                "parent_report":{"artifact":artifact,"sha256":"ff".repeat(32)},
                "fork":{"parentTask":task,"point":point,"tick":0}
            }
        });
        let decoded: Admitted = serde_json::from_value(admitted.clone()).unwrap();
        let choice = decoded.nexus.request.fork_move.as_ref().unwrap();
        let set = choice
            .set
            .parse::<axionomy_engine::CandidatesPath>()
            .unwrap();
        assert_eq!(
            serde_json::to_value(set).unwrap(),
            admitted["nexus"]["request"]["forkMove"]["set"]
        );
        assert_eq!(serde_json::to_value(decoded).unwrap(), admitted);
        assert!(same_fork_move(&admitted, &admitted));
        let mut replaced = admitted.clone();
        replaced["nexus"]["request"]["scenarioUrl"] = "https://fixture.example/b.rhai".into();
        assert!(
            same_fork_move(&admitted, &replaced),
            "a reauthorized URL can name the same admitted bytes"
        );
        for (path, value) in [
            (
                "/nexus/request/forkMove/program",
                "different program".into(),
            ),
            (
                "/nexus/request/forkPoint",
                format!("run-{}:1", "ab".repeat(16)).into(),
            ),
            (
                "/nexus/parent_report/artifact",
                serde_json::json!(veoveo_mcp_artifact::contract::ArtifactId::new()),
            ),
            ("/nexus/fork/tick", 1.into()),
            ("/nexus/input/setupData/0", "dd".repeat(32).into()),
        ] {
            let mut conflict = admitted.clone();
            *conflict.pointer_mut(path).unwrap() = value;
            assert!(!same_fork_move(&admitted, &conflict), "{path}");
        }
    }

    #[tokio::test]
    async fn malformed_candidate_set_is_refused_before_parent_read() {
        veoveo_hub_sdk::tls::install().unwrap();
        let hub = url::Url::parse("http://unused.invalid/").unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("unused"),
        );
        let parent = veoveo_mcp_artifact::contract::ArtifactId::new();
        let request = serde_json::from_value(serde_json::json!({
            "parentReport":parent,
            "forkPoint":format!("run-{}:0", "ab".repeat(16)),
            "forkMove":{"set":"warehouse//dispatch","program":"detour()","commandId":uuid::Uuid::new_v4()},
        }))
        .unwrap();
        let mut looked_up = false;
        let rejected = admit(hub, caller, request, |_| {
            looked_up = true;
            std::future::ready(None)
        })
        .await
        .unwrap_err();
        assert!(!looked_up);
        assert!(
            rejected
                .to_string()
                .contains("segment 1 of a path is empty")
        );
    }

    #[test]
    fn owner_task_source_is_usably_bound_only_to_the_exact_report_inputs() {
        let (_, script) = script::fixture("fn scenario(){#{} } fn qualifies(d,s,n){false}");
        let (_, world, _) = world::fixture::build(&[world::fixture::rover("fixture")]);
        let expected = InputDigests {
            scenario: crate::admission::digest(b"scenario"),
            script: script.digest().unwrap(),
            world: world.meaning().unwrap(),
            vehicles: vec![
                crate::admission::digest(b"first"),
                crate::admission::digest(b"second"),
            ],
            setup_data: vec![crate::admission::digest(b"setup data")],
            visuals: Vec::new(),
            ground: None,
        };
        let stored = Admitted {
            nexus: AdmittedNexus {
                request: RunCall {
                    execution: crate::api::RunExecution::Background,
                    scenario_url: Some("https://scenario.example/original.rhai".into()),
                    parent_report: None,
                    fork_point: None,
                    fork_move: None,
                },
                input: expected.clone(),
                script,
                world,
                visual_sources: Default::default(),
                parent_report: None,
                fork: None,
            },
        };
        let value = serde_json::to_value(stored).unwrap();
        assert_eq!(
            saved_scenario(value.clone(), &expected).as_deref(),
            Some("https://scenario.example/original.rhai")
        );
        let mut without_url = value.clone();
        without_url["nexus"]["request"]
            .as_object_mut()
            .unwrap()
            .remove("scenarioUrl");
        assert!(saved_scenario(without_url, &expected).is_none());
        assert!(saved_scenario(serde_json::Value::Null, &expected).is_none());
        let mut reordered = expected.clone();
        reordered.vehicles.reverse();
        assert!(saved_scenario(value.clone(), &reordered).is_none());
        let mut other_setup = expected.clone();
        other_setup.setup_data[0] = crate::admission::digest(b"changed setup");
        assert!(saved_scenario(value.clone(), &other_setup).is_none());
        let mut other_scenario = expected;
        other_scenario.scenario = crate::admission::digest(b"changed scenario");
        assert!(saved_scenario(value, &other_scenario).is_none());
    }

    #[tokio::test]
    async fn changed_rerun_scenario_is_refused_before_rhai_setup_reads_data() {
        use axum::{Router, routing::get};
        use std::sync::atomic::{AtomicBool, Ordering};

        veoveo_hub_sdk::tls::install().unwrap();
        let touched = Arc::new(AtomicBool::new(false));
        let probe = touched.clone();
        let app = Router::new()
            .route(
                "/scenario.rhai",
                get(|| async { r#"fn scenario() { fetch("data.txt"); #{} }"# }),
            )
            .route(
                "/data.txt",
                get(move || async move {
                    probe.store(true, Ordering::Relaxed);
                    "data"
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let hub = url::Url::parse("http://unused.invalid/").unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("unused"),
        );
        let rejected = setup(
            hub,
            caller,
            &format!("http://{origin}/scenario.rhai"),
            Some(&crate::admission::digest(b"original scenario")),
        )
        .await
        .err()
        .unwrap();
        assert_eq!(
            rejected.to_string(),
            "scenario bytes do not match the expected input"
        );
        assert!(!touched.load(Ordering::Relaxed));
        server.abort();
    }
}

#[cfg(test)]
mod gpu_integration {
    use super::*;
    use crate::api::live::RerouteVehicle;
    use axum::{Router, response::IntoResponse, routing::get};
    use serde_json::Value;
    use std::{net::Ipv4Addr, time::Duration};
    use tokio_util::sync::CancellationToken;
    use veoveo_hub_sdk::client::StaticBearer;
    use veoveo_types::TaskId;

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires native WebGPU and a built Husky controller and warehouse package"]
    async fn independently_published_huskies_deliver_on_four_measured_wheels() {
        check_independently_published_huskies(
            include_str!("../../../../examples/nexus-husky/delivery-with-moves.rhai"),
            Surface::Flat,
        )
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires native WebGPU and a built Husky controller and warehouse package"]
    async fn independently_published_huskies_cross_an_authored_crown_and_deliver() {
        check_independently_published_huskies(
            include_str!("../../../../examples/nexus-husky/delivery-on-elevation.rhai"),
            Surface::Crown,
        )
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires native WebGPU and a built Husky controller and warehouse package"]
    async fn independently_published_huskies_start_on_grade_and_deliver() {
        check_independently_published_huskies(
            include_str!("../../../../examples/nexus-husky/delivery-on-grade.rhai"),
            Surface::Grade,
        )
        .await;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Surface {
        Flat,
        Crown,
        Grade,
    }

    async fn check_independently_published_huskies(scenario: &'static str, surface: Surface) {
        use nexus3d::rbd::glamx::Quat;

        veoveo_hub_sdk::tls::install().unwrap();
        let package = std::env::var_os("VEOVEO_HUSKY_TEST_PACKAGE")
            .map(std::path::PathBuf::from)
            .expect("build the Husky controller and warehouse package in this directory");
        let guest = std::fs::read(package.join("husky_drive.wasm")).unwrap();
        let warehouse = std::fs::read(package.join("warehouse.zip")).unwrap();
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = tokio::spawn(async move {
            let app = Router::new()
                .route(
                    "/delivery-with-moves.rhai",
                    get(move || async move { scenario }),
                )
                .route(
                    "/husky_drive.wasm",
                    get(move || {
                        let guest = guest.clone();
                        async move { guest }
                    }),
                )
                .route(
                    "/warehouse.zip",
                    get(move || {
                        let warehouse = warehouse.clone();
                        async move { warehouse }
                    }),
                )
                .route(
                    "/visual/body.glb",
                    get(|| async {
                        include_bytes!("../../../../examples/nexus-husky/visual/body.glb")
                            .as_slice()
                    }),
                )
                .route(
                    "/visual/wheel.glb",
                    get(|| async {
                        include_bytes!("../../../../examples/nexus-husky/visual/wheel.glb")
                            .as_slice()
                    }),
                );
            axum::serve(listener, test_world::publisher(app, None))
                .await
                .unwrap();
        });
        let hub = url::Url::parse(&origin).unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("unused"),
        );
        let request = RunCall {
            execution: crate::api::RunExecution::Background,
            scenario_url: Some(test_world::source(&origin, "delivery-with-moves.rhai")),
            parent_report: None,
            fork_point: None,
            fork_move: None,
        };
        let admitted = admit(hub.clone(), caller.clone(), request.clone(), |_| {
            std::future::ready(None)
        })
        .await
        .unwrap();
        let graded_verifier = if surface == Surface::Grade {
            use crate::physics_kernel::measurements::Verifier;
            let mut browser_request = request.clone();
            browser_request.execution = crate::api::RunExecution::Browser;
            let mut browser = verify(
                hub.clone(),
                caller.clone(),
                &browser_request,
                &admitted.input,
            )
            .await
            .unwrap();
            let configs = browser
                .scenario
                .vehicles
                .iter()
                .map(Rover::physical_config)
                .collect::<Vec<_>>();
            let (verifier, _) = Verifier::prepare(
                &configs,
                &mut browser.rovers,
                browser.scenario.ground.take(),
            )
            .unwrap();
            Some(verifier)
        } else {
            None
        };
        let loaded = verify(hub, caller, &request, &admitted.input)
            .await
            .unwrap();
        assert_eq!(admitted.input.visuals.len(), 10);
        let vehicles = loaded.scenario.vehicles.clone();
        let directory = tempfile::tempdir().unwrap();
        let store = directory.path().join("husky.redb");
        let solver_store = store.clone();
        let result = tokio::task::spawn_blocking(move || {
            physics::run(
                loaded,
                TaskId::new(),
                &solver_store,
                &CancellationToken::new(),
                None,
            )
        })
        .await
        .unwrap()
        .unwrap();
        endpoint.abort();
        let bytes = serde_json::to_vec(&result).unwrap();
        if let Some(file) = std::env::var_os("VEOVEO_HUSKY_TEST_RECORDING") {
            std::fs::write(file, &bytes).unwrap();
        }
        let replay = crate::api::replay::Replay::read(&bytes).unwrap();
        assert_eq!(replay.ground.is_some(), surface != Surface::Flat);
        assert_eq!(replay.vehicles.len(), 2);
        assert_eq!(replay.frame(0).part_poses.len(), 10);
        let first = replay.frame(0);
        let final_frame = replay.frame(replay.last_tick());
        for (index, rover) in replay.vehicles.iter().enumerate() {
            assert_eq!(rover.parts.len(), 5);
            assert!(rover.parts.iter().all(|part| part.visual.is_some()));
            let root = rover
                .parts
                .iter()
                .position(|part| part.link == "base_link")
                .unwrap();
            for (part, layout) in rover.parts.iter().enumerate() {
                if layout.link.ends_with("_wheel_link") {
                    let relative_rotation = |frame: &crate::api::live::ObservationFrame| {
                        let body =
                            Quat::from_array(frame.part_poses[index * 5 + root].rotation_xyzw);
                        let wheel =
                            Quat::from_array(frame.part_poses[index * 5 + part].rotation_xyzw);
                        body.inverse() * wheel
                    };
                    let initial = relative_rotation(first);
                    assert!(
                        (1..=replay.last_tick()).any(|tick| {
                            relative_rotation(replay.frame(tick)).dot(initial).abs() < 0.999
                        }),
                        "{} {} did not turn",
                        rover.entity,
                        layout.link
                    );
                    if surface == Surface::Crown {
                        let wheel = index * 5 + part;
                        let settled = final_frame.part_poses[wheel].translation_m;
                        assert!(settled[0] > 6.5);
                        let peak = (1..=replay.last_tick())
                            .map(|tick| replay.frame(tick).part_poses[wheel].translation_m)
                            .filter(|[x, _, _]| (3.5..=4.5).contains(x))
                            .map(|[_, y, _]| y)
                            .reduce(f32::max)
                            .expect("the wheel did not cross the raised part of the course");
                        assert!(
                            peak - settled[1] > 0.03,
                            "{} {} rose only {} m above its settled height",
                            rover.entity,
                            layout.link,
                            peak - settled[1],
                        );
                    }
                }
            }
            println!(
                "vehicle={} final_position_m={:?} tick={}",
                rover.entity, final_frame.poses[index].translation_m, final_frame.tick
            );
        }
        assert_eq!(result.mission_outcome, "completed");
        assert_eq!(replay.observations.len(), 2);
        assert_ne!(replay.observations[0].tick, replay.observations[1].tick);
        assert_husky_native_deliveries(&store, &result, &replay, &vehicles);
        if let Some(verifier) = graded_verifier {
            check_graded_browser_verifier(verifier, &replay);
        }
        println!(
            "recorded_bytes={} delivery_ticks={:?}",
            bytes.len(),
            replay
                .observations
                .iter()
                .map(|delivery| delivery.tick)
                .collect::<Vec<_>>()
        );
    }

    fn check_graded_browser_verifier(
        mut verifier: crate::physics_kernel::measurements::Verifier,
        replay: &crate::api::replay::Replay,
    ) {
        use crate::physics_kernel::measurements::Sample;
        let first = replay.frame(0);
        assert!(replay.geographic_anchor.is_some());
        assert!(first.poses[1].translation_m[1] - first.poses[0].translation_m[1] > 0.04);
        for rover in &first.poses {
            let up = nexus3d::rbd::glamx::Quat::from_array(rover.rotation_xyzw)
                * nexus3d::rbd::math::Vec3::Z;
            assert!(up.y > 0.99999);
        }
        let mut incorrect = Sample::from(first.clone());
        for root in &mut incorrect.roots {
            root.pose.translation_m[1] += 0.06;
        }
        for link in &mut incorrect.links {
            link.translation_m[1] += 0.06;
        }
        assert!(verifier.accept(incorrect, 0).is_err());

        let mut support_streak = [0; 2];
        for tick in 0..=replay.last_tick() {
            let frame = replay.frame(tick);
            let evidence = verifier.accept(Sample::from(frame.clone()), tick).unwrap();
            assert_eq!(evidence.frame, *frame);
            if tick == 0 {
                continue;
            }
            for (index, vehicle) in replay.vehicles.iter().enumerate() {
                support_streak[index] = if evidence.grounded[index] {
                    support_streak[index] + 1
                } else {
                    0
                };
                if replay
                    .observations
                    .iter()
                    .any(|delivery| delivery.entity == vehicle.entity && delivery.tick == tick)
                {
                    assert!(
                        support_streak[index] >= 12,
                        "browser verifier lost support before {}",
                        vehicle.entity
                    );
                }
            }
        }
    }

    fn assert_husky_native_deliveries(
        path: &std::path::Path,
        result: &physics::Recording,
        replay: &crate::api::replay::Replay,
        vehicles: &[Rover],
    ) {
        use crate::api::live::PoseObservation;
        use axionomy::paths::{Exchange, Paths};
        use axionomy_store::{Store, Target};

        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Arrival {
            pose: PoseObservation,
            distance_m: f32,
            speed_mps: f32,
            settled_ticks: u32,
            grounded: bool,
        }

        let store = Store::open(path).unwrap();
        let mut previous = axionomy_engine::Engine::new(store.clone())
            .unwrap()
            .referred(&"warehouse/start".parse().unwrap())
            .unwrap();
        assert_eq!(previous.step, 0);
        let reader = store.read().unwrap();
        let root = format!("runs/{}", result.invocation);
        assert_eq!(result.observations.len(), replay.observations.len());
        for (delivery, recorded) in result.observations.iter().zip(&replay.observations) {
            let point = delivery.point;
            let segment = reader.run(point.run).unwrap().unwrap();
            assert_eq!(segment.from, Some(previous));
            assert_eq!(segment.first, previous.step);
            assert_ne!(point.run, previous.run);
            assert_eq!(point.step, previous.step + 1);
            assert_eq!(reader.last_step(point.run).unwrap(), Some(point.step));
            reader.verify::<Paths>(point.run).unwrap();

            let mut state = reader.state::<Paths>(previous).unwrap().unwrap();
            let receipts = reader
                .replay(&mut state, point.run, previous.step, point.step)
                .unwrap();
            let [receipt] = receipts.as_slice() else {
                panic!("each delivery must record exactly one native exchange");
            };
            assert_eq!(
                serde_json::to_value(receipt).unwrap(),
                serde_json::to_value(&delivery.receipt).unwrap()
            );

            assert_eq!(recorded.entity, delivery.entity);
            assert_eq!(recorded.tick, delivery.tick);
            assert_eq!(recorded.event, format!("observation/{}", delivery.entity));
            let event = format!("{root}/{}", recorded.event);
            assert_eq!(
                reader.reference(&event.parse().unwrap()).unwrap(),
                Some(Target::Step(point))
            );
            let bytes = reader
                .definition(&format!("{event}/observation").parse().unwrap())
                .unwrap()
                .unwrap();
            let (tick, arrival, exchange): (u32, Arrival, Exchange) =
                serde_json::from_slice(&bytes).unwrap();
            assert_eq!(tick, delivery.tick);
            assert_eq!(&exchange, receipt.exchange());
            let observed = arrival.pose;
            assert_eq!(observed.entity, delivery.entity);
            let config = vehicles
                .iter()
                .find(|v| v.entity == observed.entity)
                .unwrap();
            assert!(arrival.grounded);
            assert!(arrival.settled_ticks >= config.settle_ticks);
            assert!((0.0..=config.arrival_radius_m).contains(&arrival.distance_m));
            assert!(
                (0.0..=crate::physics_kernel::MAX_SETTLED_SPEED_MPS).contains(&arrival.speed_mps)
            );
            let index = replay
                .vehicles
                .iter()
                .position(|vehicle| vehicle.entity == delivery.entity)
                .unwrap();
            let (predecessors, selected) = replay.vehicles.split_at(index);
            let vehicle = &selected[0];
            let link = vehicle
                .parts
                .iter()
                .position(|part| Some(part.link.as_str()) == vehicle.observation_link.as_deref())
                .unwrap();
            let offset = predecessors
                .iter()
                .map(|vehicle| vehicle.parts.len())
                .sum::<usize>();
            let measured = replay.frame(tick).part_poses[offset + link];
            assert_eq!(observed.translation_m, measured.translation_m);
            assert_eq!(observed.rotation_xyzw, measured.rotation_xyzw);

            previous = point;
        }
        assert_eq!(previous, result.native_head);
        assert_eq!(
            reader
                .reference(&format!("{root}/head").parse().unwrap())
                .unwrap(),
            Some(Target::Step(previous))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires native WebGPU and the independently built ABI 2 Rust guest"]
    async fn independently_published_cart_tows_and_delivers_the_measured_cargo_link() {
        veoveo_hub_sdk::tls::install().expect("install the test HTTP crypto provider");
        let guest = tokio::fs::read(
            std::env::var_os("VEOVEO_ASSEMBLY_TEST_MODULE")
                .expect("build the independent cart guest"),
        )
        .await
        .unwrap();
        let scenario = include_str!("../../../../examples/nexus-assembly/delivery.rhai");
        let motor_trial = std::env::var("VEOVEO_ASSEMBLY_MOTOR_TRIAL").ok();
        assert!(
            motor_trial
                .as_deref()
                .is_none_or(|side| matches!(side, "left" | "right"))
        );
        let motor_scenario = scenario.replace("maxTicks: 1400", "maxTicks: 120");
        let idle_scenario = scenario.replace("maxTicks: 1400", "maxTicks: 200").replace(
            "cruiseMps: 1.1,",
            "cruiseMps: 1.1, properties: [#{key: \"drive_scale\", value: 0.0}],",
        );
        let turned_scenario = format!(
            r#"{scenario}
            fn on_tick(tick, rovers) {{
                if tick == 120 {{
                    return #{{entity: rovers[0].entity, destination_xz_m: [6.0, 1.2]}};
                }}
                ()
            }}"#
        );
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let endpoint = tokio::spawn(async move {
            let app =
                Router::new()
                    .route("/delivery.rhai", get(move || async move { scenario }))
                    .route(
                        "/motor.rhai",
                        get(move || {
                            let source = motor_scenario.clone();
                            async move { source }
                        }),
                    )
                    .route(
                        "/idle.rhai",
                        get(move || {
                            let source = idle_scenario.clone();
                            async move { source }
                        }),
                    )
                    .route(
                        "/turned.rhai",
                        get(move || {
                            let source = turned_scenario.clone();
                            async move { source }
                        }),
                    )
                    .route(
                        "/warehouse_cart.wasm",
                        get(move || {
                            let guest = guest.clone();
                            async move {
                                ([("content-type", "application/wasm")], guest).into_response()
                            }
                        }),
                    );
            axum::serve(
                listener,
                test_world::publisher(
                    app,
                    Some(test_world::package("nexus-delivery/warehouse-economy")),
                ),
            )
            .await
            .unwrap();
        });
        let hub = url::Url::parse(&origin).unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            reqwest::Client::new(),
            StaticBearer::new("unused"),
        );
        let request = RunCall {
            execution: crate::api::RunExecution::Background,
            scenario_url: Some(test_world::source(&origin, "delivery.rhai")),
            parent_report: None,
            fork_point: None,
            fork_move: None,
        };
        let models = list_models(
            hub.clone(),
            caller.clone(),
            request.scenario_url.as_deref().unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            models.vehicles[0]
                .model
                .assembly
                .as_ref()
                .unwrap()
                .parts
                .len(),
            9
        );
        let directory = tempfile::tempdir().unwrap();
        let run = async |name: &str| {
            let request = RunCall {
                execution: crate::api::RunExecution::Background,
                scenario_url: Some(test_world::source(&origin, &format!("{name}.rhai"))),
                parent_report: None,
                fork_point: None,
                fork_move: None,
            };
            let admitted = admit(hub.clone(), caller.clone(), request.clone(), |_| {
                std::future::ready(None)
            })
            .await
            .unwrap();
            let loaded = verify(hub.clone(), caller.clone(), &request, &admitted.input)
                .await
                .unwrap();
            let store = directory.path().join(format!("{name}.redb"));
            tokio::task::spawn_blocking(move || {
                physics::run(
                    loaded,
                    TaskId::new(),
                    &store,
                    &CancellationToken::new(),
                    None,
                )
            })
            .await
            .unwrap()
            .unwrap()
        };
        let recording = run(if motor_trial.is_some() {
            "motor"
        } else {
            "delivery"
        })
        .await;
        let bytes = serde_json::to_vec(&recording).unwrap();
        if let Some(file) = std::env::var_os("VEOVEO_ASSEMBLY_TEST_RECORDING") {
            std::fs::write(file, &bytes).unwrap();
        }
        let replay = crate::api::replay::Replay::read(&bytes).unwrap();
        let vehicle = &replay.vehicles[0];
        let part = |name| {
            vehicle
                .parts
                .iter()
                .position(|part| part.link == name)
                .unwrap()
        };
        let first = replay.frame(0);
        let moving = replay.frame(90);
        let wheel = part("left-wheel");
        if let Some(side) = motor_trial {
            use nexus3d::rbd::{glamx::Quat, math::Vec3};
            let yaw = |pose: crate::api::assembly::PartTransform| {
                let f = Quat::from_array(pose.rotation_xyzw) * Vec3::X;
                (-f.x).atan2(-f.z)
            };
            let cart = part("cart");
            let initial = yaw(first.part_poses[cart]);
            for tick in [30, 60, 90, 120] {
                let measured = replay.frame(tick);
                let pose = measured.part_poses[cart];
                let diff = yaw(pose) - initial;
                println!(
                    "motor_trial={side} tick={tick} yaw_delta_rad={:.6} cart_m={:?}",
                    diff.sin().atan2(diff.cos()),
                    pose.translation_m,
                );
            }
            assert_eq!(replay.last_tick(), 120);
            assert!(replay.observations.is_empty());
            endpoint.abort();
            return;
        }
        assert!(
            moving.part_poses[wheel].translation_m[0]
                > first.part_poses[wheel].translation_m[0] + 0.10,
            "powered wheel did not move its assembly forward"
        );
        assert_ne!(
            moving.part_poses[wheel].rotation_xyzw,
            first.part_poses[wheel].rotation_xyzw
        );
        assert_eq!(vehicle.observation_link.as_deref(), Some("cargo"));
        let [delivery] = replay.observations.as_slice() else {
            let end = replay.frame(replay.last_tick());
            panic!(
                "expected a cargo receipt after {} ticks; final root {:?}, cargo {:?}",
                end.tick,
                end.poses[0].translation_m,
                end.part_poses[part("cargo")].translation_m
            );
        };
        let delivered = replay.frame(delivery.tick);
        let cargo = delivered.part_poses[part("cargo")].translation_m;
        assert!((cargo[0] - 5.0).hypot(cargo[2]) <= 0.55, "{cargo:?}");
        assert!(
            (delivered.poses[0].translation_m[0] - cargo[0]).abs() > 0.5,
            "the cargo's measured pose must remain distinct from the chassis"
        );
        assert_eq!(recording.mission_outcome, "completed");
        println!(
            "warehouse cart recorded {} frames, cargo delivery tick {}, cargo {cargo:?}",
            replay.last_tick() + 1,
            delivery.tick
        );

        let idle = run("idle").await;
        let idle_start = idle.frames[0].part_poses[wheel].translation_m;
        let idle_end = idle.frames.last().unwrap().part_poses[wheel].translation_m;
        let idle_distance = (idle_end[0] - idle_start[0]).hypot(idle_end[2] - idle_start[2]);
        let powered_distance =
            moving.part_poses[wheel].translation_m[0] - first.part_poses[wheel].translation_m[0];
        assert!(
            powered_distance > idle_distance + 0.10,
            "{powered_distance} versus idle {idle_distance} m"
        );
        assert!(idle.observations.is_empty());

        let turn = run("turned").await;
        let turn_bytes = serde_json::to_vec(&turn).unwrap();
        if let Some(file) = std::env::var_os("VEOVEO_ASSEMBLY_TURN_RECORDING") {
            std::fs::write(file, &turn_bytes).unwrap();
        }
        endpoint.abort();
        let turn_replay = crate::api::replay::Replay::read(&turn_bytes).unwrap();
        assert!(
            turn_replay
                .reroutes
                .iter()
                .any(|route| route.effective_tick == 121)
        );
        let (root, trailer, cargo) = (part("cart"), part("trailer"), part("cargo"));
        let mut largest_hitch: f32 = 0.0;
        let mut crossed_with_cargo_behind = false;
        for tick in 121..=turn_replay.last_tick() {
            let frame = turn_replay.frame(tick);
            let cart = frame.part_poses[root];
            let trailer = frame.part_poses[trailer];
            let cargo = frame.part_poses[cargo];
            let dot: f32 = cart
                .rotation_xyzw
                .into_iter()
                .zip(trailer.rotation_xyzw)
                .map(|(a, b)| a * b)
                .sum();
            largest_hitch = largest_hitch.max(2.0 * dot.abs().clamp(0.0, 1.0).acos());
            crossed_with_cargo_behind |= cart.translation_m[0] >= 6.0
                && (cargo.translation_m[0] - 6.0).hypot(cargo.translation_m[2] - 1.2) > 0.55;
        }
        assert!(
            (0.03..0.95).contains(&largest_hitch),
            "observed hitch excursion {largest_hitch} radians"
        );
        assert!(
            crossed_with_cargo_behind,
            "the off-axis run did not exercise the chassis passing the cargo target"
        );
        let [delivered] = turn_replay.observations.as_slice() else {
            panic!("turned cargo did not deliver at its own measured pose");
        };
        let cargo = turn_replay.frame(delivered.tick).part_poses[cargo].translation_m;
        assert!((cargo[0] - 6.0).hypot(cargo[2] - 1.2) <= 0.55, "{cargo:?}");
        println!(
            "powered {powered_distance:.3} m by tick 90; idle {idle_distance:.3} m by tick 200; turned hitch {largest_hitch:.3} rad and delivered at tick {}",
            delivered.tick
        );
    }

    /// Build the guest in examples/nexus-delivery with the documented rustc
    /// command and pass its path as VEOVEO_NEXUS_TEST_MODULE.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires a native WebGPU device and the independently built Rust vehicle"]
    async fn production_url_loader_runs_two_isolated_models_and_a_bounded_miss() {
        veoveo_hub_sdk::tls::install().expect("install the test HTTP crypto provider");
        let bytes = tokio::fs::read(
            std::env::var_os("VEOVEO_NEXUS_TEST_MODULE")
                .expect("an independently built wasm fixture"),
        )
        .await
        .unwrap();
        let source = include_str!("../../../../examples/nexus-delivery/delivery.rhai");
        let hook = r#"
            fn on_tick(tick, rovers) {
                #{entity: rovers[0].entity, destination_xz_m: [32.0, -1.5]}
            }
        "#;
        let too_short = source.replace("maxTicks: 900", "maxTicks: 1") + hook;
        let long = source.replace("maxTicks: 900", "maxTicks: 3600").replace(
            "distance_m <= 0.7 && speed_mps <= 0.18 && settled_ticks >= 12",
            "false",
        );
        let scripted = long.clone() + hook;
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let publisher = tokio::spawn(async move {
            let app =
                Router::new()
                    .route("/delivery.rhai", get(move || async move { source }))
                    .route(
                        "/short.rhai",
                        get(move || {
                            let body = too_short.clone();
                            async move { body }
                        }),
                    )
                    .route(
                        "/long.rhai",
                        get(move || {
                            let body = long.clone();
                            async move { body }
                        }),
                    )
                    .route(
                        "/scripted.rhai",
                        get(move || {
                            let body = scripted.clone();
                            async move { body }
                        }),
                    )
                    .route(
                        "/ground_rover.wasm",
                        get(move || {
                            let bytes = bytes.clone();
                            async move {
                                ([("content-type", "application/wasm")], bytes).into_response()
                            }
                        }),
                    );
            axum::serve(
                listener,
                test_world::publisher(
                    app,
                    Some(test_world::package("nexus-delivery/warehouse-economy")),
                ),
            )
            .await
            .unwrap();
        });
        let http = reqwest::Client::new();
        let hub = url::Url::parse(&origin).unwrap();
        let caller = HubClient::new(
            hub.join("mcp/testing").unwrap(),
            http,
            StaticBearer::new("unused"),
        );
        let directory = tempfile::tempdir().unwrap();
        let run = async |name: &str| {
            let request = RunCall {
                execution: crate::api::RunExecution::Background,
                scenario_url: Some(test_world::source(&origin, &format!("{name}.rhai"))),
                parent_report: None,
                fork_point: None,
                fork_move: None,
            };
            let admitted = admit(hub.clone(), caller.clone(), request.clone(), |_| {
                std::future::ready(None)
            })
            .await
            .unwrap();
            let loaded = verify(hub.clone(), caller.clone(), &request, &admitted.input)
                .await
                .unwrap();
            let store = directory.path().join(format!("{name}.redb"));
            let recording = tokio::task::spawn_blocking(move || {
                physics::run(
                    loaded,
                    TaskId::new(),
                    &store,
                    &CancellationToken::new(),
                    None,
                )
            })
            .await
            .unwrap()
            .unwrap();
            let bytes = serde_json::to_vec(&recording).unwrap();
            let replay = crate::api::replay::Replay::read(&bytes).unwrap();
            assert_eq!(replay.last_tick(), recording.frames.last().unwrap().tick);
            if let Some(path) = std::env::var_os("VEOVEO_NEXUS_TEST_RECORDING_DIRECTORY") {
                let path = std::path::PathBuf::from(path).join(format!("{name}.json"));
                tokio::fs::write(path, &bytes).await.unwrap();
            }
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let completed = run("delivery").await;
        assert_eq!(completed["missionOutcome"], "completed");
        let frames = completed["frames"].as_array().unwrap();
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!(frame["tick"].as_u64(), Some(index as u64));
        }
        let east = frames[60]["poses"][0]["translationM"][0].as_f64().unwrap();
        let west = frames[60]["poses"][1]["translationM"][0].as_f64().unwrap();
        assert!(
            west > east + 0.1,
            "gain alters the measured trajectory, {east} vs {west}"
        );
        let observations = completed["observations"].as_array().unwrap();
        assert_eq!(observations.len(), 2);
        assert_eq!(observations[0]["entity"], "rover-west");
        assert_eq!(observations[1]["entity"], "rover-east");
        for (index, delivery) in observations.iter().enumerate() {
            assert_eq!(delivery["point"]["step"].as_u64(), Some(index as u64 + 1));
            assert_eq!(delivery["receipt"]["exchange"]["rate"], "deliver");
        }
        assert!(!completed.to_string().contains(&origin));
        let miss: Value = run("short").await;
        assert_eq!(miss["missionOutcome"], "failed");
        assert_eq!(miss["frames"].as_array().unwrap().len(), 2);
        assert!(miss["observations"].as_array().unwrap().is_empty());
        assert!(miss["reroutes"].as_array().unwrap().is_empty());
        assert_eq!(miss["authoredReroutes"][0]["sourceTick"], 1);
        assert_eq!(miss["authoredReroutes"][0]["disposition"], "runFinished");
        eprintln!(
            "delivery run {} measured {} frames; x positions at tick 60 are {east:.6} m and {west:.6} m; delivery ticks {} and {}",
            completed["invocation"],
            frames.len(),
            observations[0]["tick"],
            observations[1]["tick"]
        );
        tokio::time::timeout(
            Duration::from_secs(180),
            overlapping_worlds(&origin, hub, caller, directory.path()),
        )
        .await
        .unwrap();
        publisher.abort();
    }

    async fn overlapping_worlds(
        origin: &str,
        hub: url::Url,
        caller: HubClient,
        directory: &std::path::Path,
    ) {
        let request = RunCall {
            execution: crate::api::RunExecution::Background,
            scenario_url: Some(test_world::source(origin, "long.rhai")),
            parent_report: None,
            fork_point: None,
            fork_move: None,
        };
        let scripted = RunCall {
            execution: crate::api::RunExecution::Background,
            scenario_url: Some(test_world::source(origin, "scripted.rhai")),
            parent_report: None,
            fork_point: None,
            fork_move: None,
        };
        let input = admit(hub.clone(), caller.clone(), request.clone(), |_| {
            std::future::ready(None)
        })
        .await
        .unwrap();
        let script_input = admit(hub.clone(), caller.clone(), scripted.clone(), |_| {
            std::future::ready(None)
        })
        .await
        .unwrap();
        let (left, right) = tokio::join!(
            verify(hub.clone(), caller.clone(), &scripted, &script_input.input),
            verify(hub, caller, &request, &input.input),
        );
        let runs = Arc::new(live::LiveRuns::default());
        let a = TaskId::new();
        let b = TaskId::new();
        let stop_a = CancellationToken::new();
        let stop_b = CancellationToken::new();
        let launch = |run, loaded, stop: CancellationToken| {
            let lease = runs.start(run).unwrap();
            let path = directory.join(format!("{run}.redb"));
            tokio::task::spawn_blocking(move || {
                physics::run(loaded, run, &path, &stop, Some(lease))
            })
        };
        let left = launch(a, left.unwrap(), stop_a.clone());
        let right = launch(b, right.unwrap(), stop_b.clone());
        let (overlap_a, overlap_b) = loop {
            assert!(
                !left.is_finished() && !right.is_finished(),
                "both runs must stay active"
            );
            if let Some((_, a_tick)) = runs.window_ticks(a)
                && let Some((_, b_tick)) = runs.window_ticks(b)
                && a_tick >= 10
                && b_tick >= 10
            {
                break (a_tick, b_tick);
            }
            tokio::time::sleep(Duration::from_millis(16)).await;
        };
        let request = RerouteVehicle {
            run: a,
            command_id: uuid::Uuid::new_v4(),
            entity: "rover-east".to_owned(),
            destination_xz_m: [30.0, -1.5],
        };
        let receipt = runs.enqueue(request.clone()).await.unwrap();
        assert_eq!(receipt.run, a);
        assert!(receipt.effective_tick > overlap_a);
        assert_eq!(runs.enqueue(request.clone()).await.unwrap(), receipt);
        let conflict = RerouteVehicle {
            destination_xz_m: [31.0, -1.5],
            ..request
        };
        assert!(runs.enqueue(conflict).await.is_err());
        let independent = runs
            .enqueue(RerouteVehicle {
                run: a,
                command_id: uuid::Uuid::new_v4(),
                entity: "rover-west".to_owned(),
                destination_xz_m: [28.0, 1.5],
            })
            .await
            .unwrap();
        stop_b.cancel();
        let left_tick = runs.window_ticks(a).unwrap().1;
        let right = serde_json::to_value(right.await.unwrap().unwrap()).unwrap();
        assert_eq!(right["missionOutcome"], "cancelled");
        assert!(right["reroutes"].as_array().unwrap().is_empty());
        assert_eq!(runs.window_ticks(b), None);
        let (first, last) = loop {
            assert!(!left.is_finished());
            let (first, last) = runs.window_ticks(a).unwrap();
            if first > 0 && last > left_tick {
                break (first, last);
            }
            tokio::time::sleep(Duration::from_millis(16)).await;
        };
        assert_eq!(last - first + 1, 120);
        stop_a.cancel();
        let left = serde_json::to_value(left.await.unwrap().unwrap()).unwrap();
        assert_eq!(left["missionOutcome"], "cancelled");
        let authored = left["authoredReroutes"].as_array().unwrap();
        let reroutes = left["reroutes"].as_array().unwrap();
        assert_eq!(
            reroutes
                .iter()
                .find(|entry| entry["effectiveTick"] == receipt.effective_tick),
            Some(&serde_json::json!(receipt))
        );
        let superseded = authored
            .iter()
            .find(|entry| entry["sourceTick"] == receipt.effective_tick - 1)
            .unwrap();
        assert_eq!(superseded["disposition"], "superseded");
        assert!(
            !reroutes
                .iter()
                .any(|entry| entry["commandId"] == superseded["commandId"])
        );
        let joint: Vec<_> = reroutes
            .iter()
            .filter(|entry| entry["effectiveTick"] == independent.effective_tick)
            .collect();
        assert_eq!(joint.len(), 2);
        assert_eq!(*joint[0], serde_json::json!(independent));
        assert_eq!(joint[1]["entity"], "rover-east");
        let bytes = serde_json::to_vec(&left).unwrap();
        assert!(crate::api::replay::Replay::read(&bytes).is_ok());
        assert_eq!(runs.window_ticks(a), None);
        eprintln!(
            "overlapping runs {a} and {b} reached ticks {overlap_a} and {overlap_b}; reroute used tick {}; surviving window was {first}..={last}",
            receipt.effective_tick
        );
    }
}
