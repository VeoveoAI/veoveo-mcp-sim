//! Exact caller-bound source materialization, using the Hub's native Lore read API.
use crate::{
    api::{Digest, RepositoryId, Revision, RunRequest},
    contract::*,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::io::AsyncReadExt as _;
use veoveo_hub_sdk::{HubProfileId, client::HubClient};
use veoveo_mcp_artifact::client::ArtifactClient;

const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_INPUT_BYTES: usize = 512 * 1024 * 1024;
const MAX_CHECKPOINT_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
#[error("one or more simulation inputs are unavailable or not readable by the caller")]
pub(crate) struct SourceUnavailable;

pub(crate) fn check_read_status(status: reqwest::StatusCode) -> Result<()> {
    if matches!(
        status,
        reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::NOT_FOUND
    ) {
        return Err(SourceUnavailable.into());
    }
    ensure!(
        status.is_success(),
        "caller-bound Lore read failed with HTTP {status}"
    );
    Ok(())
}

#[derive(Clone, Copy)]
enum ReadPhase {
    Tree,
    Links,
    File,
}

impl ReadPhase {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Links => "links",
            Self::File => "file",
        }
    }
}

fn selector_pin(selector: &str) -> Result<Option<Revision>> {
    ensure!(!selector.is_empty(), "empty project revision selector");
    // A branch is passed as one normally percent-encoded URL segment; Lore owns
    // branch-name validation. An explicit pin never falls back to a branch name.
    selector
        .strip_prefix('@')
        .map(|signature| signature.to_owned().try_into().map_err(anyhow::Error::msg))
        .transpose()
}

fn check_pin(expected: Option<&Revision>, actual: &Revision) -> Result<()> {
    ensure!(
        expected.is_none_or(|expected| expected == actual),
        "Lore tree disagrees with the explicitly requested revision"
    );
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceIdentity {
    pub repository: RepositoryId,
    pub revision: Revision,
    /// Native root is `/`; a nonroot subtree is repository-relative.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputFile {
    pub logical_path: String,
    pub source: SourceIdentity,
    pub source_path: String,
    pub address: String,
    pub sha256: Digest,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inputs {
    pub project: SourceIdentity,
    pub library: SourceIdentity,
    pub files: Vec<InputFile>,
    pub controller_size: u64,
}

#[derive(Debug, Deserialize)]
struct Tree {
    entries: Vec<Entry>,
}
#[derive(Debug, Deserialize)]
struct Entry {
    path: String,
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    address: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Directory,
    Link,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    repository: RepositoryId,
    revision: Revision,
    path: String,
    target: SourceIdentity,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    scene: String,
    mission_package: String,
    robot_asset: String,
    robot_prim: String,
    spawn_position_m: [f64; 3],
    spawn_orientation_wxyz: [f64; 4],
    waypoints: Waypoints,
    physics_dt_ns: u64,
    policy_decimation: u32,
    seed: u64,
    max_physics_steps_per_request: u64,
    acceptance: Acceptance,
}

pub struct Materialized {
    pub inputs: Inputs,
    pub world: WorldSpec,
    pub mission_package: PathBuf,
    pub max_physics_steps_per_request: u64,
}

#[derive(Clone)]
pub struct Reader {
    base: url::Url,
    http: reqwest::Client,
    caller: HubClient,
    profile: HubProfileId,
}

impl Reader {
    pub fn new(
        base: url::Url,
        http: reqwest::Client,
        caller: HubClient,
        profile: HubProfileId,
    ) -> Self {
        Self {
            base,
            http,
            caller,
            profile,
        }
    }

    fn route(
        &self,
        repository: &RepositoryId,
        kind: &str,
        revision: &str,
        path: &str,
    ) -> Result<url::Url> {
        let mut url = self.base.clone();
        url.set_query(None);
        url.set_fragment(None);
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Hub origin has no path"))?
            .clear()
            .extend([
                "lore",
                self.profile.as_str(),
                "repositories",
                repository.as_str(),
                kind,
                revision,
            ])
            .extend(path.split('/').filter(|part| !part.is_empty()));
        Ok(url)
    }

    async fn get(
        &self,
        url: url::Url,
        phase: ReadPhase,
        max_bytes: usize,
    ) -> Result<(reqwest::header::HeaderMap, Vec<u8>)> {
        let mut status = None;
        let result = async {
            let bearer = self.caller.hub_bearer().await?;
            let mut response = self
                .http
                .get(url)
                .bearer_auth(bearer.expose())
                .timeout(Duration::from_secs(120))
                .send()
                .await
                .map_err(|e| e.without_url())?;
            status = Some(response.status().as_u16());
            check_read_status(response.status())?;
            let headers = response.headers().clone();
            ensure!(
                response
                    .content_length()
                    .is_none_or(|size| size <= max_bytes as u64),
                "Lore response exceeds bound"
            );
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.without_url())? {
                ensure!(
                    bytes.len().saturating_add(chunk.len()) <= max_bytes,
                    "Lore response exceeds bound"
                );
                bytes.extend_from_slice(&chunk);
            }
            anyhow::Ok((headers, bytes))
        }
        .await;
        result.map_err(|error| {
            tracing::warn!(phase = phase.as_str(), http_status = ?status, "caller-bound Lore read failed");
            error.context(format!("caller-bound Lore {} read failed", phase.as_str()))
        })
    }

    async fn tree(&self, repository: &RepositoryId, revision: &str) -> Result<(Revision, Tree)> {
        let exact = selector_pin(revision)?;
        let (headers, bytes) = self
            .get(
                self.route(repository, "tree", revision, "")?,
                ReadPhase::Tree,
                MAX_FILE_BYTES,
            )
            .await?;
        let pinned: Revision = headers
            .get("lore-revision")
            .context("tree response omitted exact revision")?
            .to_str()?
            .to_owned()
            .try_into()
            .map_err(anyhow::Error::msg)?;
        check_pin(exact.as_ref(), &pinned)?;
        let tree: Tree = serde_json::from_slice(&bytes)?;
        ensure!(
            tree.entries.len() <= MAX_FILES,
            "source tree exceeds file bound"
        );
        Ok((pinned, tree))
    }

    /// Read one retained input at its recorded native address, with current caller authority.
    pub(crate) async fn verified_input(&self, input: &InputFile) -> Result<Vec<u8>> {
        safe_relative(&input.source_path)?;
        let (headers, bytes) = self
            .get(
                self.route(
                    &input.source.repository,
                    "files",
                    &format!("@{}", input.source.revision.as_str()),
                    &input.source_path,
                )?,
                ReadPhase::File,
                MAX_FILE_BYTES,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(input.source.revision.as_str()),
            "input revision mismatch"
        );
        ensure!(
            bytes.len() as u64 == input.size && digest(&bytes) == input.sha256,
            "retained source bytes differ from their recorded digest"
        );
        Ok(bytes)
    }

    pub(crate) async fn presentation_file(
        &self,
        source: &SourceIdentity,
        path: &str,
    ) -> Result<Vec<u8>> {
        safe_relative(path)?;
        let (headers, bytes) = self
            .get(
                self.route(
                    &source.repository,
                    "files",
                    &format!("@{}", source.revision.as_str()),
                    path,
                )?,
                ReadPhase::File,
                128 * 1024,
            )
            .await?;
        ensure!(
            headers
                .get("lore-revision")
                .and_then(|value| value.to_str().ok())
                == Some(source.revision.as_str()),
            "presentation revision mismatch"
        );
        Ok(bytes)
    }

    pub(crate) async fn presentation_head(
        &self,
        source: &SourceIdentity,
    ) -> Result<SourceIdentity> {
        let (revision, _) = self.tree(&source.repository, "main").await?;
        Ok(SourceIdentity {
            repository: source.repository.clone(),
            revision,
            path: source.path.clone(),
        })
    }

    /// Resolve aliases only here. All subsequent reads use exact revisions.
    pub async fn materialize(
        &self,
        request: &RunRequest,
        root: &Path,
        expected: Option<&Inputs>,
    ) -> Result<Materialized> {
        selector_pin(&request.revision)?;
        let selected = expected.map_or_else(
            || request.revision.clone(),
            |inputs| format!("@{}", inputs.project.revision.as_str()),
        );
        let (revision, project_tree) = self.tree(&request.repository, &selected).await?;
        let project = SourceIdentity {
            repository: request.repository.clone(),
            revision,
            path: "/".into(),
        };
        let pinned = format!("@{}", project.revision.as_str());
        let (_, link_bytes) = self
            .get(
                self.route(&request.repository, "links", &pinned, "library")?,
                ReadPhase::Links,
                MAX_FILE_BYTES,
            )
            .await?;
        let link: Link = serde_json::from_slice(&link_bytes)?;
        ensure!(
            link.repository == project.repository
                && link.revision == project.revision
                && link.path == "library",
            "link response disagrees with selected project"
        );
        if link.target.path != "/" {
            safe_relative(&link.target.path)?;
        }
        let library = link.target;
        let (library_revision, library_tree) = self
            .tree(
                &library.repository,
                &format!("@{}", library.revision.as_str()),
            )
            .await?;
        ensure!(
            library_revision == library.revision,
            "library tree changed its pinned revision"
        );
        ensure!(
            project_tree
                .entries
                .iter()
                .any(|entry| entry.kind == Kind::Link && entry.path == "library"),
            "project has no native library link"
        );
        let mut wanted = Vec::new();
        for entry in project_tree.entries {
            safe_relative(&entry.path)?;
            ensure!(
                !entry.path.starts_with(".runtime/") && entry.path != ".runtime",
                "reserved private input namespace in source"
            );
            ensure!(
                entry.kind != Kind::Link || entry.path == "library",
                "this slice admits only the library link"
            );
            if entry.kind == Kind::File {
                ensure!(
                    !entry.path.starts_with("library/"),
                    "project tree crossed a native link"
                );
                wanted.push((entry.path.clone(), project.clone(), entry));
            }
        }
        let prefix = if library.path == "/" {
            String::new()
        } else {
            format!("{}/", library.path)
        };
        for entry in library_tree.entries {
            let Some(relative) = entry.path.strip_prefix(&prefix) else {
                continue;
            };
            if relative.is_empty() {
                continue;
            }
            safe_relative(relative)?;
            ensure!(
                entry.kind != Kind::Link,
                "nested native links need separate admission and are unsupported here"
            );
            if entry.kind == Kind::File {
                wanted.push((format!("library/{relative}"), library.clone(), entry));
            }
        }
        ensure!(
            wanted.len() <= MAX_FILES,
            "composed input closure exceeds file bound"
        );
        wanted.sort_by(|left, right| left.0.cmp(&right.0));
        ensure!(
            wanted.windows(2).all(|pair| pair[0].0 != pair[1].0),
            "duplicate composed input path"
        );
        let mut files = Vec::new();
        let mut total = 0usize;
        for (logical_path, source, entry) in wanted {
            ensure!(
                entry.size.is_none_or(|size| size <= MAX_FILE_BYTES as u64),
                "source file exceeds bound"
            );
            let (headers, bytes) = self
                .get(
                    self.route(
                        &source.repository,
                        "files",
                        &format!("@{}", source.revision.as_str()),
                        &entry.path,
                    )?,
                    ReadPhase::File,
                    MAX_FILE_BYTES,
                )
                .await?;
            ensure!(
                headers.get("lore-revision").and_then(|v| v.to_str().ok())
                    == Some(source.revision.as_str()),
                "file read disagrees with exact source revision"
            );
            let address = headers
                .get("etag")
                .context("source byte read omitted content address")?
                .to_str()?
                .trim_matches('"')
                .to_owned();
            ensure!(
                entry
                    .address
                    .as_ref()
                    .is_none_or(|expected| expected.trim_matches('"') == address),
                "source byte address disagrees with tree"
            );
            total = total
                .checked_add(bytes.len())
                .context("input size overflow")?;
            ensure!(
                total <= MAX_INPUT_BYTES,
                "composed input bytes exceed bound"
            );
            let destination = root.join(&logical_path);
            tokio::fs::create_dir_all(destination.parent().context("input has no parent")?).await?;
            tokio::fs::write(&destination, &bytes).await?;
            files.push(InputFile {
                logical_path,
                source,
                source_path: entry.path,
                address,
                sha256: digest(&bytes),
                size: bytes.len() as u64,
            });
        }
        let scenario: Scenario = serde_json::from_slice(
            &tokio::fs::read(root.join("scenarios/go2-inspection.json")).await?,
        )?;
        let stage_path = root.join(safe_relative(&scenario.scene)?);
        let mission_package = root.join(safe_relative(&scenario.mission_package)?);
        let robot_asset_path = root.join(safe_relative(&scenario.robot_asset)?);
        ensure!(
            scenario.max_physics_steps_per_request >= scenario.acceptance.dwell_physics_steps
                && scenario.max_physics_steps_per_request <= 12_000,
            "mission work budget exceeds native bound"
        );
        let checkpoint_path = root.join(".runtime/controller.pt");
        tokio::fs::create_dir_all(checkpoint_path.parent().expect("checkpoint parent")).await?;
        let downloaded = ArtifactClient::new(self.caller.clone(), self.http.clone())
            .download(request.controller)
            .await?;
        ensure!(
            downloaded
                .length
                .is_none_or(|size| size <= MAX_CHECKPOINT_BYTES),
            "controller exceeds byte bound"
        );
        let mut checkpoint = Vec::new();
        downloaded
            .body
            .into_reader()
            .take(MAX_CHECKPOINT_BYTES + 1)
            .read_to_end(&mut checkpoint)
            .await?;
        ensure!(
            checkpoint.len() as u64 <= MAX_CHECKPOINT_BYTES
                && digest(&checkpoint) == request.controller_sha256,
            "controller digest or size mismatch"
        );
        let inputs = Inputs {
            project,
            library,
            files,
            controller_size: checkpoint.len() as u64,
        };
        ensure!(
            expected.is_none_or(|expected| expected == &inputs),
            "current authorized source closure differs from admitted inputs"
        );
        tokio::fs::write(&checkpoint_path, checkpoint).await?;
        Ok(Materialized {
            inputs,
            mission_package,
            max_physics_steps_per_request: scenario.max_physics_steps_per_request,
            world: WorldSpec {
                control_mode: ControlMode::WaypointNavigation,
                stage_path,
                robot_prim: scenario.robot_prim,
                robot_asset_path,
                spawn_position_m: scenario.spawn_position_m,
                spawn_orientation_wxyz: scenario.spawn_orientation_wxyz,
                waypoints: scenario.waypoints,
                physics_dt_ns: scenario.physics_dt_ns,
                policy_decimation: scenario.policy_decimation,
                seed: scenario.seed,
                controller_checkpoint_path: checkpoint_path,
                acceptance: scenario.acceptance,
            },
        })
    }
}

pub fn digest(bytes: &[u8]) -> Digest {
    hex::encode(Sha256::digest(bytes))
        .try_into()
        .expect("SHA-256 emits canonical hex")
}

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

pub async fn verify_files(
    root: &Path,
    inputs: &Inputs,
    checkpoint: &Path,
    controller_digest: &Digest,
) -> Result<()> {
    for file in &inputs.files {
        ensure!(
            file.size <= MAX_FILE_BYTES as u64,
            "declared source size exceeds original admission bound"
        );
        let found = verify_file(
            root,
            safe_relative(&file.logical_path)?,
            file.size,
            MAX_FILE_BYTES as u64,
        )
        .await?;
        ensure!(
            found == file.sha256,
            "admitted source file changed during execution"
        );
    }
    let relative = checkpoint
        .strip_prefix(root)
        .context("controller escaped materialization root")?;
    let found = verify_file(root, relative, inputs.controller_size, MAX_CHECKPOINT_BYTES).await?;
    ensure!(
        found == *controller_digest,
        "admitted controller changed during execution"
    );
    Ok(())
}

/// Checks inputs before launch and after confirmed owned-leader reap. This checks
/// current bounded files, not whether unenumerated descendants were terminated.
async fn verify_file(root: &Path, relative: &Path, size: u64, bound: u64) -> Result<Digest> {
    ensure!(
        size <= bound,
        "post-run input exceeded its original byte bound"
    );
    let root_meta = tokio::fs::symlink_metadata(root).await?;
    ensure!(
        root_meta.is_dir() && !root_meta.file_type().is_symlink(),
        "materialization root was redirected"
    );
    let mut path = root.to_path_buf();
    let parts: Vec<_> = relative.components().collect();
    ensure!(!parts.is_empty(), "input has no relative file path");
    for (index, component) in parts.iter().enumerate() {
        ensure!(
            matches!(component, Component::Normal(_)),
            "post-run path escaped its input root"
        );
        path.push(component.as_os_str());
        let metadata = tokio::fs::symlink_metadata(&path).await?;
        ensure!(
            !metadata.file_type().is_symlink(),
            "post-run input path was redirected by a symlink"
        );
        if index + 1 == parts.len() {
            ensure!(
                metadata.is_file() && metadata.len() == size,
                "post-run input is not the declared regular file"
            );
        } else {
            ensure!(
                metadata.is_dir(),
                "post-run input parent is not a directory"
            );
        }
    }
    ensure!(
        path.canonicalize()?.starts_with(root.canonicalize()?),
        "post-run input resolved outside its root"
    );
    let mut file = tokio::fs::File::open(path).await?.take(bound + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut read = 0u64;
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        read += count as u64;
        ensure!(
            read <= size && read <= bound,
            "post-run input exceeded its declared size"
        );
        hasher.update(&buffer[..count]);
    }
    ensure!(read == size, "post-run input was truncated");
    Ok(hex::encode(hasher.finalize())
        .try_into()
        .expect("SHA-256 emits canonical hex"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn exact_revision_selectors_never_fall_back_or_accept_a_different_tree() {
        let signature = "ab".repeat(32);
        let pin = super::selector_pin(&format!("@{signature}"))
            .unwrap()
            .unwrap();
        assert!(super::selector_pin("@not-a-signature").is_err());
        assert!(super::selector_pin(&format!("@{}", "z".repeat(64))).is_err());
        assert!(super::selector_pin("feature/warehouse").unwrap().is_none());
        assert!(super::check_pin(Some(&pin), &pin).is_ok());
        let other = "cd".repeat(32).try_into().unwrap();
        assert!(super::check_pin(Some(&pin), &other).is_err());
    }
    #[test]
    fn source_paths_do_not_escape_or_alias_input_names() {
        for path in [
            "../secret",
            "/etc/passwd",
            "a/../b",
            "a\\b",
            "",
            "./scene.usda",
            "a//b",
            "a/./b",
            "a/",
        ] {
            assert!(super::safe_relative(path).is_err(), "{path}");
        }
        assert!(super::safe_relative("library/robots/go2.urdf").is_ok());
    }
}
