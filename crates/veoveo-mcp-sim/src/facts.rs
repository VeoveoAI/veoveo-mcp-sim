//! Executable identities from the native checkout and installed trusted image.
use crate::{
    admission::{SourceIdentity, digest, safe_relative},
    api::{Digest, ExpectedRuntime, GitRevision, RepositoryId, Revision},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

pub const AXIONOMY_REVISION: &str = "1468c9378416841c94f907f023ef788d00dc3189";

fn reporting_revision(value: Option<&str>) -> Result<Option<Revision>> {
    value
        .map(|value| {
            Revision::try_from(value.to_owned())
                .and_then(Revision::require_nonzero)
                .map_err(anyhow::Error::msg)
        })
        .transpose()
}

/// The reporter's source is captured by rustc from the checked-out Factory
/// revision. A runtime environment value cannot supply a missing build fact.
pub(crate) fn server_source_revision() -> Result<Option<Revision>> {
    reporting_revision(option_env!("VEOVEO_REVISION"))
        .context("invalid compile-time Sim server source revision")
}

fn check_runtime_revision(built: Option<Revision>, current: Option<&str>) -> Result<()> {
    if current.is_some() {
        ensure!(
            reporting_revision(current)? == built,
            "runtime source revision differs from the reporting executable's build revision"
        );
    }
    Ok(())
}

/// Check before registration, including direct invocation of a binary with
/// a Factory revision in its runtime environment. The Factory start script
/// itself requires that setting when it builds and starts the service.
pub(crate) fn validate_server_source_revision() -> Result<()> {
    let current = std::env::var_os("VEOVEO_REVISION");
    let current = current
        .as_ref()
        .map(|value| {
            value
                .to_str()
                .context("invalid runtime Sim server source revision")
        })
        .transpose()?;
    check_runtime_revision(server_source_revision()?, current)
}

pub(crate) fn nexus_executables() -> Result<serde_json::Value> {
    Ok(serde_json::json!({
        "axionomyRevision": AXIONOMY_REVISION,
        "simPackageVersion": env!("CARGO_PKG_VERSION"),
        "serverSourceRevision": server_source_revision()?,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    rename_all(serialize = "camelCase", deserialize = "snake_case"),
    deny_unknown_fields
)]
pub struct WorkerIdentity {
    /// A source label only. Actual copied source bytes are identified below.
    pub worker_revision_label: String,
    pub worker_files_sha256: BTreeMap<String, Digest>,
    pub python: String,
    pub packages: BTreeMap<String, String>,
    pub isaaclab_revision: GitRevision,
    pub robot_lab_revision: GitRevision,
    pub confine_revision: GitRevision,
}

impl WorkerIdentity {
    /// The trusted image includes this implementation in its hash-verified source
    /// inventory. Project declarations and human revision labels grant nothing.
    pub(crate) fn wheel_penalty_training(&self) -> bool {
        self.worker_files_sha256
            .contains_key("veoveo_runtime_sim/wheel_penalty.py")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeFacts {
    pub server_source: SourceIdentity,
    /// Referent of the trusted factory source's immutable FROM instruction.
    pub runtime_image: String,
    pub worker: WorkerIdentity,
    pub axionomy_revision: GitRevision,
}

impl RuntimeFacts {
    pub async fn installed(runtime_root: &Path, identity_file: &Path) -> Result<Self> {
        let output = tokio::process::Command::new("/opt/veoveo/lore/usr/local/bin/lore")
            .args(["--json", "--offline", "revision", "info"])
            .output()
            .await
            .context("reading native server checkout revision")?;
        ensure!(
            output.status.success() && output.stdout.len() <= 1024 * 1024,
            "native server checkout identity is unavailable"
        );
        let mut revisions = Vec::new();
        for line in output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let value: serde_json::Value = serde_json::from_slice(line)?;
            if value.get("tagName").and_then(|value| value.as_str()) != Some("revisionInfo") {
                continue;
            }
            let data = value
                .get("data")
                .context("native revisionInfo omitted data")?;
            let repository: RepositoryId = serde_json::from_value(
                data.get("repository")
                    .context("native revisionInfo omitted repository")?
                    .clone(),
            )?;
            let revision: Revision = serde_json::from_value(
                data.get("revision")
                    .context("native revisionInfo omitted revision")?
                    .clone(),
            )?;
            revisions.push(SourceIdentity {
                repository,
                revision,
                path: "/".into(),
            });
        }
        ensure!(
            revisions.len() == 1,
            "native checkout must emit exactly one revisionInfo event"
        );
        let dockerfile = tokio::fs::read_to_string("openshell/image/Dockerfile").await?;
        let from: Vec<_> = dockerfile
            .lines()
            .filter_map(|line| line.trim().strip_prefix("FROM "))
            .collect();
        ensure!(
            from.len() == 1 && from[0].split_whitespace().count() == 1,
            "factory environment must have one immutable runtime FROM"
        );
        let runtime_image = from[0].to_owned();
        let (_, sha) = runtime_image
            .rsplit_once("@sha256:")
            .context("runtime FROM omitted immutable digest")?;
        let _: Digest = sha.to_owned().try_into().map_err(anyhow::Error::msg)?;
        let bytes = tokio::fs::read(identity_file).await?;
        ensure!(
            bytes.len() <= 128 * 1024,
            "installed runtime identity exceeds bound"
        );
        let worker: WorkerIdentity = serde_json::from_slice(&bytes)?;
        ensure!(
            !worker.worker_files_sha256.is_empty(),
            "installed worker source evidence is empty"
        );
        for (path, expected) in &worker.worker_files_sha256 {
            let file = runtime_root.join(safe_relative(path)?);
            let bytes = tokio::fs::read(file).await?;
            ensure!(
                bytes.len() <= 1024 * 1024 && digest(&bytes) == *expected,
                "installed worker source differs from image evidence"
            );
        }
        Ok(Self {
            server_source: revisions.remove(0),
            runtime_image,
            worker,
            axionomy_revision: AXIONOMY_REVISION
                .to_owned()
                .try_into()
                .expect("pinned Axionomy revision"),
        })
    }

    pub fn expectation(&self) -> ExpectedRuntime {
        ExpectedRuntime {
            server_repository: self.server_source.repository.clone(),
            server_revision: self.server_source.revision.clone(),
            runtime_image: self.runtime_image.clone(),
            worker_files_sha256: self.worker.worker_files_sha256.clone(),
            python: self.worker.python.clone(),
            packages: self.worker.packages.clone(),
        }
    }

    pub fn admit(&self, expected: Option<&ExpectedRuntime>) -> Result<()> {
        ensure!(
            expected.is_none_or(|expected| *expected == self.expectation()),
            "replay executable tuple differs from current admitted runtime"
        );
        Ok(())
    }
}

#[cfg(test)]
mod reporting_tests {
    use super::*;

    #[test]
    fn reporting_revision_is_nonzero_canonical_native_identity() {
        let value = "a".repeat(64);
        let revision = reporting_revision(Some(&value)).unwrap().unwrap();
        assert_eq!(revision.as_str(), value);
        assert!(reporting_revision(None).unwrap().is_none());
        for invalid in [
            String::new(),
            "a".repeat(40),
            "0".repeat(64),
            "A".repeat(64),
            format!("{value}\n"),
        ] {
            assert!(reporting_revision(Some(&invalid)).is_err());
        }
    }

    #[test]
    fn runtime_revision_cannot_fill_or_replace_build_identity() {
        let first = "1".repeat(64);
        let second = "2".repeat(64);
        let built = reporting_revision(Some(&first)).unwrap();
        assert!(check_runtime_revision(None, None).is_ok());
        assert!(check_runtime_revision(None, Some(&first)).is_err());
        assert!(check_runtime_revision(built.clone(), Some(&first)).is_ok());
        assert!(check_runtime_revision(built.clone(), Some(&second)).is_err());
        assert!(check_runtime_revision(built.clone(), Some("")).is_err());
        assert!(check_runtime_revision(built, None).is_ok());
    }

    #[test]
    fn nexus_report_identity_comes_from_this_build() {
        let report = nexus_executables().unwrap();
        assert_eq!(
            report["serverSourceRevision"],
            serde_json::json!(server_source_revision().unwrap())
        );
        assert_eq!(report["simPackageVersion"], env!("CARGO_PKG_VERSION"));
        assert_eq!(report["axionomyRevision"], AXIONOMY_REVISION);
    }
}
