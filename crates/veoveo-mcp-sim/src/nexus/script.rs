//! Introspects the registered scenario engine and validates source without running it.
use crate::api::script::{Diagnostic, Effect, EntryPoint, RhaiContext, ScriptValidation};
use rhai::{Engine, OptimizationLevel};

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
        convention: "ai.veoveo/rhai".to_owned(),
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
        ],
        module_imports: "disabled".to_owned(),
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
                description: "Return an action in on_tick for the next solver step. A caller action on the same rover takes precedence. No network effects are available in this phase.".to_owned(),
            },
        ],
        bindings: serde_json::from_str(&inert_engine().gen_fn_metadata_to_json(false)?)?,
        validation_tool: "sim__validate_scenario_script".to_owned(),
    })
}

pub(crate) fn validate(source: &str) -> ScriptValidation {
    let diagnostics = if source.len() > super::MAX_SCENARIO_BYTES {
        vec![diagnostic(
            "compile",
            "scenario script exceeds 128 KiB".to_owned(),
            rhai::Position::NONE,
        )]
    } else {
        match inert_engine().compile(source) {
            Err(error) => vec![diagnostic("compile", error.to_string(), error.position())],
            Ok(ast) => [
                ("scenario", 0, false),
                ("delivered", 3, false),
                ("on_tick", 2, true),
            ]
            .into_iter()
            .filter(|(name, arity, optional)| {
                (!optional || ast.iter_functions().any(|function| function.name == *name))
                    && !ast
                        .iter_functions()
                        .any(|function| function.name == *name && function.params.len() == *arity)
            })
            .map(|(name, arity, _)| {
                diagnostic(
                    "entryPoint",
                    format!("expected {name} with {arity} parameters"),
                    rhai::Position::NONE,
                )
            })
            .collect(),
        }
    };
    ScriptValidation {
        valid: diagnostics.is_empty(),
        diagnostics,
    }
}

fn diagnostic(phase: &str, message: String, position: rhai::Position) -> Diagnostic {
    Diagnostic {
        phase: phase.to_owned(),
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
        assert!(validate("fn scenario() { fetch(\"https://absent.invalid\"); throw \"never run\"; } fn delivered(d, s, n) { false }").valid);
        let syntax = validate("fn scenario() {\n let = ;\n}");
        assert_eq!(syntax.diagnostics[0].phase, "compile");
        assert!(syntax.diagnostics[0].line.is_some());
        let missing = validate("fn scenario() { #{} }");
        assert_eq!(missing.diagnostics[0].phase, "entryPoint");
        assert!(!missing.valid);
        let wrong_hook =
            validate("fn scenario() { #{} } fn delivered(d, s, n) { false } fn on_tick(t) { () }");
        assert_eq!(
            wrong_hook.diagnostics[0].message,
            "expected on_tick with 2 parameters"
        );
    }

    #[test]
    fn tick_hook_reads_measured_delivery_and_has_no_setup_effects() {
        let rules = super::super::Rules::new(
            inert_engine()
                .compile(
                    r#"
            fn on_tick(tick, rovers) {
                if tick == 19 && rovers[0].delivered_this_tick {
                    #{entity: rovers[1].entity, destination_xz_m: [7.0, 4.0]}
                }
            }
        "#,
                )
                .unwrap(),
        )
        .unwrap();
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
        assert!(rules.on_tick(18, rovers).unwrap().is_none());
        let next = rules.on_tick(19, rovers).unwrap().unwrap();
        assert_eq!(next.entity, "yard");
        assert_eq!(next.destination_xz_m, [7.0, 4.0]);
        let disallowed = super::super::Rules::new(
            inert_engine()
                .compile(
                    r#"
            fn on_tick(tick, rovers) { fetch("https://absent.invalid/") }
        "#,
                )
                .unwrap(),
        )
        .unwrap();
        assert!(disallowed.on_tick(19, rovers).is_err());
    }
}
