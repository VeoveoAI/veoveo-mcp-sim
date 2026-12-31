//! The Sim contract describes entry points. A host registers execution separately.
use serde::{Deserialize, Serialize};
use veoveo_hub_sdk::publication::Publication;

#[derive(Debug, Serialize, Deserialize)]
#[serde(try_from = "Declaration")]
pub struct Scenarios {
    revision: u8,
    profile: Kind,
    root: String,
}
#[derive(Debug, Serialize, Deserialize)]
enum Kind {
    #[serde(rename = "simulation-scenarios")]
    Scenarios,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    revision: u8,
    profile: Kind,
    root: String,
}
impl TryFrom<Declaration> for Scenarios {
    type Error = &'static str;
    fn try_from(value: Declaration) -> Result<Self, Self::Error> {
        let Declaration {
            revision: 1,
            profile: Kind::Scenarios,
            root,
        } = value
        else {
            return Err("unsupported scenario declaration");
        };
        Self::new(root)
    }
}

impl Scenarios {
    pub fn from_directory(root: impl Into<String>) -> Result<Self, &'static str> {
        let source = Self::new(root.into())?;
        if source.root.ends_with(".rhai") {
            return Err("expected a scenario directory");
        }
        Ok(source)
    }
    pub fn entry(path: impl Into<String>) -> Result<Self, &'static str> {
        let source = Self::new(path.into())?;
        if !source.root.ends_with(".rhai") {
            return Err("expected a scenario entry");
        }
        Ok(source)
    }
    fn new(root: String) -> Result<Self, &'static str> {
        if root.len() > 512
            || root.split('/').any(|part| {
                matches!(part, "" | "." | "..")
                    || part.len() > 128
                    || !part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
        {
            return Err("invalid scenario directory");
        }
        Ok(Self {
            revision: 1,
            profile: Kind::Scenarios,
            root,
        })
    }
    pub fn into_root(self) -> String {
        self.root
    }
}

impl Publication for Scenarios {
    const EXTENSION: &'static str = "ai.veoveo/sim";
    const AUTHORITY: &'static str = "simulation-scenarios";
    fn path(&self) -> &str {
        &self.root
    }
}
