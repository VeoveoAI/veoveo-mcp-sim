//! Introspects the registered scenario engine and validates source without running it.
use rhai::{Engine, OptimizationLevel};
use std::num::NonZeroU32;
use veoveo_hub_sdk::rhai::{
    Diagnostic, DiagnosticPhase, Effect, EntryPoint, ModuleImports, RhaiContext, RhaiConvention,
    ScriptValidation,
};

fn inert_engine() -> Engine {
    let mut engine = super::setup_engine(
        |_| Err("setup data is unavailable during validation".into()),
        |_| Err("vehicle modules are unavailable during validation".into()),
    );
    engine.set_optimization_level(OptimizationLevel::None);
    engine
}

pub(crate) fn context() -> serde_json::Result<RhaiContext> {
    let entry = |name: &str, parameters: &[&str], result: &str, optional| EntryPoint {
        name: name.to_owned(),
        parameters: parameters.iter().map(|value| (*value).to_owned()).collect(),
        result: result.to_owned(),
        optional,
    };
    let effect = |operation: &str, description: &str| Effect {
        phase: "setup".to_owned(),
        operation: operation.to_owned(),
        description: description.to_owned(),
    };
    Ok(RhaiContext {
        convention: RhaiConvention::Rhai,
        context: "sim.scenario".to_owned(),
        entry_points: vec![
            entry("scenario", &[], "Map with vehicles, maxTicks, optional geographicAnchor and nativeEconomy { url, initialRef, candidateSets, effects }", false),
            entry(
                "delivered",
                &[
                    "distance_m: float",
                    "speed_mps: float",
                    "settled_ticks: int",
                ],
                "bool",
                false,
            ),
            entry(
                "on_tick",
                &["tick: int", "rovers: Array<TickRover>"],
                "() or #{entity: string, destination_xz_m: [number, number]}",
                true,
            ),
            entry(
                "on_delivery",
                &["tick: int", "rovers: Array<TickRover>"],
                "() or #{entity: string, destination_xz_m: [number, number]}",
                true,
            ),
        ],
        module_imports: ModuleImports::Disabled,
        max_source_bytes: NonZeroU32::new(super::MAX_SCENARIO_BYTES.try_into().expect("script limit fits contract")).expect("nonzero script limit"),
        effects: vec![
            effect(
                "fetch",
                "Read caller-authorized HTTP(S) UTF-8 data, relative to the scenario URL.",
            ),
            effect(
                "describe_vehicle",
                "Read an admitted vehicle descriptor without instantiating it.",
            ),
            effect(
                "nativeEconomy",
                "Resolve an optional native Axionomy package relative to the scenario URL. Authorized package bytes are checked with the other scenario inputs before execution.",
            ),
            Effect {
                phase: "afterTick".to_owned(),
                operation: "reroute".to_owned(),
                description: "on_tick runs after each measured step and may request a reroute for the next step. Define only one of on_tick and on_delivery. A caller action on the same rover takes precedence. No setup effects are available in either callback.".to_owned(),
            },
            Effect {
                phase: "afterDelivery".to_owned(),
                operation: "reroute".to_owned(),
                description: "on_delivery runs once after all new deliveries in a step are committed, including the terminal step. Use delivered_this_tick to identify the rovers that delivered. The same next-step action and limits apply as for on_tick.".to_owned(),
            },
        ],
        bindings: serde_json::from_str(&inert_engine().gen_fn_metadata_to_json(false)?)?,
    })
}

pub(crate) fn validate(source: &str) -> ScriptValidation {
    let diagnostics = if source.len() > super::MAX_SCENARIO_BYTES {
        vec![diagnostic(
            DiagnosticPhase::Compile,
            "scenario script exceeds 128 KiB".to_owned(),
            rhai::Position::NONE,
        )]
    } else {
        match inert_engine().compile(source) {
            Err(error) => vec![diagnostic(
                DiagnosticPhase::Compile,
                error.to_string(),
                error.position(),
            )],
            Ok(ast) => {
                let entry = |message| {
                    diagnostic(DiagnosticPhase::EntryPoint, message, rhai::Position::NONE)
                };
                let mut diagnostics = [("scenario", 0), ("delivered", 3)]
                    .into_iter()
                    .filter(|(name, arity)| {
                        !ast.iter_functions().any(|function| {
                            function.name == *name && function.params.len() == *arity
                        })
                    })
                    .map(|(name, arity)| entry(format!("expected {name} with {arity} parameters")))
                    .collect::<Vec<_>>();
                if let Err(error) = super::StepHook::from_ast(&ast) {
                    diagnostics.push(entry(error.to_string()));
                }
                diagnostics
            }
        }
    };
    ScriptValidation {
        valid: diagnostics.is_empty(),
        diagnostics,
    }
}

fn diagnostic(phase: DiagnosticPhase, message: String, position: rhai::Position) -> Diagnostic {
    Diagnostic {
        phase,
        message,
        line: position.line(),
        column: position.position(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_husky_scenarios_validate_without_fetching() {
        for (name, source) in [
            (
                "delivery.rhai",
                include_str!("../../../../examples/nexus-husky/delivery.rhai"),
            ),
            (
                "delivery-with-moves.rhai",
                include_str!("../../../../examples/nexus-husky/delivery-with-moves.rhai"),
            ),
        ] {
            let result = validate(source);
            assert!(result.valid, "{name}: {:?}", result.diagnostics);
        }
    }

    #[test]
    fn discovery_matches_bindings_and_validation_checks_only_source() {
        let context = context().unwrap();
        let bindings = context.bindings.to_string();
        assert!(
            bindings.contains("describe_vehicle")
                && bindings.contains("VehicleModel")
                && bindings.contains("delivered_this_tick")
                && bindings.contains("fetch")
        );
        let entry_points: Vec<_> = context
            .entry_points
            .iter()
            .map(|entry| (entry.name.as_str(), entry.parameters.len(), entry.optional))
            .collect();
        assert_eq!(
            entry_points,
            [
                ("scenario", 0, false),
                ("delivered", 3, false),
                ("on_tick", 2, true),
                ("on_delivery", 2, true),
            ]
        );
        assert!(validate("fn scenario() { fetch(\"https://absent.invalid\"); throw \"never run\"; } fn delivered(d, s, n) { false }").valid);
        let syntax = validate("fn scenario() {\n let = ;\n}");
        assert_eq!(syntax.diagnostics[0].phase, DiagnosticPhase::Compile);
        assert!(syntax.diagnostics[0].line.is_some());
        let missing = validate("fn scenario() { #{} }");
        assert_eq!(missing.diagnostics[0].phase, DiagnosticPhase::EntryPoint);
        assert!(!missing.valid);
    }

    #[test]
    fn validates_the_same_callback_names_and_arities_as_admission() {
        let scenario = "fn scenario() { #{} } fn delivered(d, s, n) { false }";
        for (hooks, message) in [
            ("fn on_tick(t) { () }", "expected on_tick with 2 parameters"),
            (
                "fn on_delivery(t, r, n) { () }",
                "expected on_delivery with 2 parameters",
            ),
            (
                "fn on_tick(t, r) { () } fn on_delivery(t, r) { () }",
                "define only one of on_tick and on_delivery",
            ),
        ] {
            let source = format!("{scenario} {hooks}");
            let outcome = validate(&source);
            assert!(!outcome.valid);
            assert_eq!(outcome.diagnostics.len(), 1);
            assert_eq!(outcome.diagnostics[0].phase, DiagnosticPhase::EntryPoint);
            assert_eq!(outcome.diagnostics[0].message, message);
            let ast = inert_engine().compile(&source).unwrap();
            let error = super::super::Rules::new(&ast).err().unwrap();
            assert_eq!(error.to_string(), message);
        }
        for name in ["on_tick", "on_delivery"] {
            let source =
                format!("{scenario} fn {name}(t) {{ throw \"helper\"; }} fn {name}(t, r) {{ () }}");
            assert!(validate(&source).valid);
            let ast = inert_engine().compile(&source).unwrap();
            let rules = super::super::Rules::new(&ast).unwrap();
            assert!(rules.after_step(1, true, Vec::new).unwrap().is_none());
        }
    }

    #[test]
    fn callbacks_share_the_delivery_observation_and_restricted_engine() {
        let rovers = || {
            vec![
                super::super::TickRover {
                    entity: "ground".into(),
                    distance_m: 0.15,
                    speed_mps: 0.10,
                    delivered_this_tick: true,
                },
                super::super::TickRover {
                    entity: "yard".into(),
                    distance_m: 4.0,
                    speed_mps: 1.0,
                    delivered_this_tick: false,
                },
            ]
        };
        for name in ["on_tick", "on_delivery"] {
            let source = format!(
                r#"fn {name}(tick, rovers) {{
                    if tick == 19 && rovers[0].delivered_this_tick {{
                        #{{entity: rovers[1].entity, destination_xz_m: [7.0, 4.0]}}
                    }}
                }}"#
            );
            let ast = inert_engine().compile(&source).unwrap();
            let rules = super::super::Rules::new(&ast).unwrap();
            if name == "on_delivery" {
                assert!(
                    rules
                        .after_step(18, false, || panic!("no delivery observation needed"))
                        .unwrap()
                        .is_none()
                );
            } else {
                assert!(rules.after_step(18, false, rovers).unwrap().is_none());
            }
            let next = rules.after_step(19, true, rovers).unwrap().unwrap();
            assert_eq!(next.entity, "yard");
            assert_eq!(next.destination_xz_m, [7.0, 4.0]);

            for operation in ["fetch", "describe_vehicle"] {
                let source = format!(
                    r#"fn {name}(tick, rovers) {{ {operation}("https://absent.invalid/") }}"#
                );
                let ast = inert_engine().compile(&source).unwrap();
                let disallowed = super::super::Rules::new(&ast).unwrap();
                let error = disallowed.after_step(19, true, rovers).unwrap_err();
                assert!(
                    error
                        .to_string()
                        .starts_with(&format!("Rhai {name} failed"))
                );
            }
        }
    }
}
