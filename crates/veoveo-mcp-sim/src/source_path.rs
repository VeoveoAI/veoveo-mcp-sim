use anyhow::{Result, ensure};
use std::path::{Component, Path};

pub fn safe_relative(text: &str) -> Result<&Path> {
    let path = Path::new(text);
    ensure!(
        !text.is_empty()
            && !text.contains(['\\', '\0', '\n', '\r'])
            && text
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "source path is not a canonical safe relative path"
    );
    Ok(path)
}
