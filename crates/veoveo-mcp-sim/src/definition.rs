//! The one native in-memory authoring boundary for ordinary simulation definitions.
use axionomy_authoring::program::{Error, Program};

pub(crate) const MAX_BYTES: usize = 128 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum DefinitionError {
    #[error("simulation definition exceeds the source byte bound")]
    TooLarge,
    #[error("simulation definition must be UTF-8 Rhai source")]
    Utf8(#[from] std::str::Utf8Error),
    #[error(transparent)]
    Native(#[from] Error),
}

pub(crate) fn evaluate(bytes: &[u8]) -> Result<rhai::Dynamic, DefinitionError> {
    if bytes.len() > MAX_BYTES {
        return Err(DefinitionError::TooLarge);
    }
    // The native host supplies its bounded economic API and an empty static
    // resolver. No filesystem resolver, project Python or new host is installed.
    Ok(Program::new().evaluate(std::str::from_utf8(bytes)?)?)
}

pub(crate) fn authored_path(path: &str) -> bool {
    crate::admission::safe_relative(path).is_ok() && path.ends_with(".rhai")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Budget {
        num_envs: u32,
        max_iterations: u64,
    }
    #[test]
    fn native_rhai_expressions_are_evaluated_and_strictly_typed() {
        let value = evaluate(b"let width = 2048 * 2; let updates = 25 * 200; #{ num_envs: width, max_iterations: updates }").unwrap();
        let budget: Budget = axionomy_authoring::program::decode(&value).unwrap();
        assert_eq!(
            budget,
            Budget {
                num_envs: 4096,
                max_iterations: 5000
            }
        );
        let extra =
            evaluate(b"#{ num_envs: 4096, max_iterations: 5000, arbitrary: true }").unwrap();
        assert!(axionomy_authoring::program::decode::<Budget>(&extra).is_err());
        let wrong = evaluate(b"#{ num_envs: false, max_iterations: 5000 }").unwrap();
        assert!(axionomy_authoring::program::decode::<Budget>(&wrong).is_err());
    }
    #[test]
    fn imports_and_unregistered_host_operations_are_confined() {
        for source in [
            r#"import "/etc/passwd" as host; #{}"#,
            r#"import "../private" as host; #{}"#,
            r#"import "https://example.invalid/source" as host; #{}"#,
            r#"read_file("/etc/passwd")"#,
        ] {
            assert!(evaluate(source.as_bytes()).is_err());
        }
        assert!(evaluate(&vec![b' '; MAX_BYTES + 1]).is_err());
        assert!(evaluate(&[0xff]).is_err());
    }
    #[test]
    fn authored_paths_do_not_enable_json_source() {
        assert!(authored_path(crate::DEFAULT_SCENARIO));
        assert!(!authored_path("scenarios/train.json"));
        assert!(authored_path("experiments/training/motion.rhai"));
        assert!(!authored_path("../training/motion.rhai"));
    }
}
