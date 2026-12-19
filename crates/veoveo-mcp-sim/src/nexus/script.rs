//! One checked profile for the native scenario setup and effect-free callbacks.
use super::{Rules, fetch, model, register_tick_rover};
use crate::api::vehicle::VehicleModel;
use anyhow::{Result, ensure};
use rhai::{Engine, EvalAltResult, ImmutableString, Stmt};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    num::{NonZeroU32, NonZeroU64},
};
use veoveo_hub_sdk::rhai::{
    EntryDescription, PhaseDescription, ReturnedEffect, RhaiContext, ScriptModule, ScriptSource,
    ScriptValidation, rhai_context, script_validation,
};
use veoveo_rhai::{
    Callable, CheckedScript, Diagnostic, DiagnosticStage, DynamicDispatch, Effect, EntryPoint,
    Function, ImportMode, Interface, Limits, ModuleLimits, ModulePin, ModuleSource, Phase,
    PreparedModules, Profile, ScriptReceipt, literal_imports, prepare_modules,
};
use veoveo_types::Sha384Digest;

const SETUP: &str = "setup";
const OBSERVATION: &str = "observation";
const AFTER_STEP: &str = "after_step";
fn positive(value: u32) -> NonZeroU32 {
    NonZeroU32::new(value).expect("nonzero profile bound")
}
fn limits(operations: u64) -> Limits {
    Limits {
        source_bytes: positive(super::MAX_SCENARIO_BYTES as u32),
        operations: NonZeroU64::new(operations).expect("nonzero operations"),
        call_levels: positive(32),
        expression_depth: positive(64),
        function_expression_depth: positive(32),
        array_items: positive(4096),
        map_entries: positive(256),
        string_bytes: positive(super::MAX_SCENARIO_BYTES as u32),
        variables: positive(256),
        functions: positive(128),
        ast_nodes: positive(16_384),
    }
}
fn module_limits() -> ModuleLimits {
    ModuleLimits {
        count: positive(8),
        bytes: positive(512 * 1024),
        depth: positive(8),
    }
}
fn entry(name: &str, arity: usize, optional: bool) -> EntryPoint {
    EntryPoint::Function {
        function: Function::new(name, arity),
        optional,
    }
}
fn phase(operations: u64, entries: Vec<EntryPoint>) -> Phase {
    Phase {
        limits: limits(operations),
        dispatch: DynamicDispatch::Static,
        strict_map_properties: true,
        entries,
    }
}
fn module_phase() -> Phase {
    phase(300_000, vec![EntryPoint::ScriptBody])
}
fn profile() -> Profile {
    Profile {
        name: "sim.scenario".to_owned(),
        imports: ImportMode::Pinned,
        phases: BTreeMap::from([
            (
                SETUP.to_owned(),
                phase(
                    300_000,
                    vec![EntryPoint::ScriptBody, entry("scenario", 0, false)],
                ),
            ),
            (
                OBSERVATION.to_owned(),
                phase(10_000, vec![entry("qualifies", 3, false)]),
            ),
            (
                AFTER_STEP.to_owned(),
                phase(
                    10_000,
                    vec![entry("on_tick", 2, true), entry("on_observation", 2, true)],
                ),
            ),
        ]),
        mutually_exclusive: vec![BTreeSet::from([
            Function::new("on_tick", 2),
            Function::new("on_observation", 2),
        ])],
        effects: ["fetch", "describe_vehicle"]
            .into_iter()
            .map(|name| Effect {
                callable: Callable::global(name, 1),
                phases: BTreeSet::from([SETUP.to_owned()]),
            })
            .collect(),
    }
}

struct Host {
    profile: Profile,
    setup: Engine,
    observation: Engine,
    after_step: Engine,
    interfaces: BTreeMap<String, Interface>,
}
#[cfg(test)]
pub(super) fn test_setup_engine(
    fetch: impl Fn(ImmutableString) -> Result<String, Box<EvalAltResult>> + Send + Sync + 'static,
    describe_vehicle: impl Fn(ImmutableString) -> Result<VehicleModel, Box<EvalAltResult>>
    + Send
    + Sync
    + 'static,
) -> Result<Engine> {
    Ok(Host::new(fetch, describe_vehicle)?.setup)
}

impl Host {
    fn new(
        fetch: impl Fn(ImmutableString) -> Result<String, Box<EvalAltResult>> + Send + Sync + 'static,
        describe_vehicle: impl Fn(ImmutableString) -> Result<VehicleModel, Box<EvalAltResult>>
        + Send
        + Sync
        + 'static,
    ) -> Result<Self> {
        let profile = profile();
        let mut setup = profile.phases[SETUP].engine(profile.imports)?;
        model::register(&mut setup);
        setup
            .register_fn("fetch", fetch)
            .register_fn("describe_vehicle", describe_vehicle);
        let observation = profile.phases[OBSERVATION].engine(profile.imports)?;
        let mut after_step = profile.phases[AFTER_STEP].engine(profile.imports)?;
        register_tick_rover(&mut after_step);
        let interfaces = [
            (SETUP, &setup),
            (OBSERVATION, &observation),
            (AFTER_STEP, &after_step),
        ]
        .into_iter()
        .map(|(name, engine)| {
            Ok((
                name.to_owned(),
                Interface::capture(&profile.phases[name], engine)?,
            ))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
        Ok(Self {
            profile,
            setup,
            observation,
            after_step,
            interfaces,
        })
    }
    fn inert() -> Result<Self> {
        Self::new(
            |_| Err("setup data is unavailable during validation".into()),
            |_| Err("model data is unavailable during validation".into()),
        )
    }
    fn context(&self) -> Result<RhaiContext> {
        let phases=self.profile.phases.iter().map(|(name,phase)|{
            let entries=phase.entries.iter().map(|entry|{
                let (parameters,result,effect)=match entry{
                    EntryPoint::ScriptBody=>(vec![],"Literal imports only",None),
                    EntryPoint::Function{function,..}=>match function.name.as_str(){
                        "scenario"=>(vec![],"Map with vehicles, maxTicks, world, optional geographicAnchor and ground",Some(("setup","Resolve the checked world sources, native economy and physical inputs as the caller."))),
                        "qualifies"=>(vec!["distance_m: float","speed_mps: float","settled_ticks: int"],"bool",None),
                        "on_tick"|"on_observation"=>(vec!["tick: int","vehicles: Array<TickRover>"],"() or #{entity: string, destination_xz_m: [number, number]}",Some(("reroute","Request one route for the next step under the world's native command policy."))),
                        _=>unreachable!("declared profile entry"),
                    },
                };
                let mut description=EntryDescription::new(entry,parameters.into_iter().map(str::to_owned).collect(),result);
                if let Some((operation,text))=effect{description.returned_effects.push(ReturnedEffect{operation:operation.into(),description:text.into()});}
                description
            }).collect();
            (name.clone(),PhaseDescription{entries,bindings:self.interfaces[name].metadata().clone()})
        }).collect();
        Ok(rhai_context(
            self.profile.clone(),
            Some(module_limits()),
            phases,
        )?)
    }
    fn checked(
        &mut self,
        source: &ScriptSource,
        roots: &BTreeSet<String>,
    ) -> Result<(CheckedScript, PreparedModules), Diagnostic> {
        let context = self
            .context()
            .map_err(|_| diagnostic(DiagnosticStage::Profile, "invalid scenario profile"))?;
        source.check(&context)?;
        let module_phase = module_phase();
        let compiler = module_phase
            .engine(ImportMode::Pinned)
            .map_err(|_| diagnostic(DiagnosticStage::Profile, "invalid module profile"))?;
        let modules = source
            .modules
            .iter()
            .map(|module| ModuleSource {
                pin: module.pin.clone(),
                bytes: module.source.as_bytes(),
            })
            .collect::<Vec<_>>();
        let prepared = prepare_modules(&module_phase, compiler, roots, &modules, module_limits())
            .map_err(|error| diagnostic(DiagnosticStage::Import, error.to_string()))?;
        let checked = veoveo_rhai::validate(
            &self.profile,
            &mut self.setup,
            &self.interfaces,
            prepared.interfaces(),
            &source.script,
        )?;
        // Rhai evaluates an AST's top level before each function call. Only
        // static imports from the admitted resolver may be repeated there.
        if checked
            .ast()
            .statements()
            .iter()
            .any(|statement| !matches!(statement, Stmt::Import(..) | Stmt::Noop(..)))
        {
            return Err(diagnostic(
                DiagnosticStage::Static,
                "scenario top level permits only literal imports and function declarations",
            ));
        }
        Ok((checked, prepared))
    }
    fn roots(&mut self, source: &str) -> Result<BTreeSet<String>, Diagnostic> {
        literal_imports(&mut self.setup, &self.profile.phases[SETUP], source)
    }
    fn admit(
        mut self,
        source: &ScriptSource,
        roots: &BTreeSet<String>,
    ) -> Result<(Engine, Rules, ScriptReceipt)> {
        let (script, modules) = self.checked(source, roots)?;
        let receipt = script.receipt(veoveo_rhai::QUALIFIED_ENGINE_REVISION)?;
        let modules = modules.admit(&script)?;
        modules.install(&mut self.setup)?;
        modules.install(&mut self.observation)?;
        modules.install(&mut self.after_step)?;
        let rules = Rules::new(script.into_ast(), self.observation, self.after_step);
        Ok((self.setup, rules, receipt))
    }
}
fn diagnostic(stage: DiagnosticStage, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        stage,
        phase: None,
        message: message.into(),
        line: None,
        column: None,
    }
}

/// One explicit vehicle slot, even for an ordinary HTTP model whose native
/// source identity is unavailable. This ordering follows InputDigests.vehicles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ModelAdmission {
    pub entity: String,
    pub source: Option<crate::api::NativeSourceReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct VisualAdmission {
    pub entity: String,
    pub link: String,
    pub source: Option<crate::api::NativeSourceReceipt>,
}

/// The private, replayable script closure is bound into the public input token
/// by its canonical SHA-384 digest. Source identities are never put in a pose recording.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Admission {
    pub script: ScriptReceipt,
    pub scenario: Option<crate::api::NativeSourceReceipt>,
    pub modules: BTreeMap<String, crate::api::NativeSourceReceipt>,
    pub setup: Vec<Option<crate::api::NativeSourceReceipt>>,
    pub models: Vec<ModelAdmission>,
    pub visuals: Vec<VisualAdmission>,
}
impl Admission {
    pub fn digest(&self) -> Result<Sha384Digest> {
        Ok(fetch::sha384(&serde_json::to_vec(self)?))
    }
}

pub(super) fn admit(
    source: &str,
    scenario: Option<crate::api::NativeSourceReceipt>,
    reader: &fetch::Reader,
    handle: &tokio::runtime::Handle,
    fetch: impl Fn(ImmutableString) -> Result<String, Box<EvalAltResult>> + Send + Sync + 'static,
    describe: impl Fn(ImmutableString) -> Result<VehicleModel, Box<EvalAltResult>>
    + Send
    + Sync
    + 'static,
) -> Result<(Engine, Rules, Admission)> {
    let mut host = Host::new(fetch, describe)?;
    let roots = host.roots(source)?;
    let bounds = module_limits();
    let module_phase = module_phase();
    let mut compiler = module_phase.engine(ImportMode::Pinned)?;
    let mut pending = roots.iter().cloned().collect::<VecDeque<_>>();
    let mut receipts = BTreeMap::new();
    let mut modules = Vec::new();
    let mut total = 0usize;
    while let Some(path) = pending.pop_front() {
        if receipts.contains_key(&path) {
            continue;
        }
        ensure!(
            receipts.len() < bounds.count.get() as usize,
            "scenario module count exceeds its bound"
        );
        let logical =
            reader.source_path(scenario.as_ref().map(|receipt| &receipt.logical), &path)?;
        let input =
            handle.block_on(reader.get_lore(&logical, &logical.path, super::MAX_SCENARIO_BYTES))?;
        let receipt = input.receipt(logical)?;
        total = total
            .checked_add(input.bytes.len())
            .filter(|total| *total <= bounds.bytes.get() as usize)
            .ok_or_else(|| anyhow::anyhow!("scenario module bytes exceed their bound"))?;
        let text = String::from_utf8(input.bytes)?;
        pending.extend(literal_imports(&mut compiler, &module_phase, &text)?);
        let pin = ModulePin {
            import_path: path.clone(),
            identity: reader.lore_url(&receipt.contributor)?.to_string(),
            revision: receipt.contributor.revision.as_str().to_owned(),
            digest: receipt.digest.clone(),
        };
        modules.push(ScriptModule { pin, source: text });
        receipts.insert(path, receipt);
    }
    let (setup, rules, script) = host.admit(
        &ScriptSource {
            script: source.to_owned(),
            modules,
        },
        &roots,
    )?;
    Ok((
        setup,
        rules,
        Admission {
            script,
            scenario,
            modules: receipts,
            setup: vec![],
            models: vec![],
            visuals: vec![],
        },
    ))
}

pub(crate) fn context() -> Result<RhaiContext> {
    Host::inert()?.context()
}
pub(crate) fn validate(source: &ScriptSource) -> Result<ScriptValidation> {
    let mut host = Host::inert()?;
    let result = host
        .roots(&source.script)
        .and_then(|roots| host.checked(source, &roots));
    Ok(script_validation(result.err().into_iter().collect())?)
}

#[cfg(test)]
pub(super) fn fixture(source: &str) -> (Rules, Admission) {
    let mut host = Host::inert().unwrap();
    let source = ScriptSource::new(source);
    let roots = host.roots(&source.script).unwrap();
    let (_, rules, script) = host.admit(&source, &roots).unwrap();
    (
        rules,
        Admission {
            script,
            scenario: None,
            modules: BTreeMap::new(),
            setup: vec![],
            models: vec![],
            visuals: vec![],
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const BASE: &str = "fn scenario() { #{} } fn qualifies(d, s, n) { false }";
    #[test]
    fn structural_checks_are_shared_and_do_not_evaluate_setup() {
        let valid = ScriptSource::new(
            "fn scenario() { fetch(\"https://absent.invalid\"); throw \"never run\"; } fn qualifies(d,s,n){false}",
        );
        assert!(validate(&valid).unwrap().valid);
        let context = context().unwrap();
        assert_eq!(context.profile, profile());
        assert_eq!(context.module_limits, Some(module_limits()));
        assert!(
            context.phases[SETUP]
                .bindings
                .to_string()
                .contains("describe_vehicle")
        );
        assert!(
            !context.phases[AFTER_STEP]
                .bindings
                .to_string()
                .contains("describe_vehicle")
        );
        for addition in [
            "fn on_tick(t) { () }",
            "fn on_tick(t,r) { () } fn on_observation(t,r) { () }",
            "fn helper() { fetch(\"a\") } fn on_tick(t,r) { helper() }",
            "fn helper() { describe_vehicle(\"b\") } fn on_observation(t,r) { helper() }",
            "let x = 1;",
        ] {
            assert!(
                !validate(&ScriptSource::new(format!("{BASE} {addition}")))
                    .unwrap()
                    .valid,
                "{addition}"
            );
        }
    }
    #[test]
    fn literal_modules_checked_and_installed_in_pure_callbacks() {
        let text = "fn accepts(n) { n >= 4 }";
        let pin = ModulePin {
            import_path: "rule.rhai".into(),
            identity: "https://fixture.invalid/rules/rule.rhai".into(),
            revision: "fixture-revision".into(),
            digest: fetch::sha384(text.as_bytes()),
        };
        let source=ScriptSource{script:"import \"rule.rhai\" as rule; fn scenario(){#{} } fn qualifies(d,s,n){rule::accepts(n)}".into(),modules:vec![ScriptModule{pin,source:text.into()}]};
        assert!(validate(&source).unwrap().valid);
        let mut host = Host::inert().unwrap();
        let roots = host.roots(&source.script).unwrap();
        let (_, rules, receipt) = host.admit(&source, &roots).unwrap();
        assert_eq!(receipt.modules.len(), 1);
        assert!(!rules.qualifies(0.0, 0.0, 3).unwrap());
        assert!(rules.qualifies(0.0, 0.0, 4).unwrap());
        let mut changed = source;
        changed.modules[0].source = "fn accepts(n) { true }".into();
        assert!(!validate(&changed).unwrap().valid);
    }
}
