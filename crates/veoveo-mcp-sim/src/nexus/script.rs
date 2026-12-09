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
    let entry = |name: &str, parameters: &[&str], result: &str| EntryPoint {
        name: name.to_owned(),
        parameters: parameters.iter().map(|value| (*value).to_owned()).collect(),
        result: result.to_owned(),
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
            entry("scenario", &[], "Map"),
            entry(
                "delivered",
                &[
                    "distance_m: float",
                    "speed_mps: float",
                    "settled_ticks: int",
                ],
                "bool",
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
            Ok(ast) => [("scenario", 0), ("delivered", 3)]
                .into_iter()
                .filter(|(name, arity)| {
                    !ast.iter_functions()
                        .any(|function| function.name == *name && function.params.len() == *arity)
                })
                .map(|(name, arity)| {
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
    fn discovery_matches_bindings_and_validation_checks_only_source() {
        let context = context().unwrap();
        let bindings = context.bindings.to_string();
        assert!(
            bindings.contains("describe_vehicle")
                && bindings.contains("VehicleModel")
                && bindings.contains("fetch")
        );
        assert!(validate("fn scenario() { fetch(\"https://absent.invalid\"); throw \"never run\"; } fn delivered(d, s, n) { false }").valid);
        let syntax = validate("fn scenario() {\n let = ;\n}");
        assert_eq!(syntax.diagnostics[0].phase, "compile");
        assert!(syntax.diagnostics[0].line.is_some());
        let missing = validate("fn scenario() { #{} }");
        assert_eq!(missing.diagnostics[0].phase, "entryPoint");
        assert!(!missing.valid);
    }
}
