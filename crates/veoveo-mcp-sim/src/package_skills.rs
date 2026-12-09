//! Sim's opt-in skills live at their authors' caller-readable native source.
use crate::{
    admission::{Reader, SourceIdentity, SourceUnavailable, safe_relative},
    api::ProjectRepository,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rmcp::ErrorData;
use std::time::Duration;
use veoveo_hub_sdk::skills::{ScopedSkill, ScopedSkillManifest, SkillPackageId, SkillUri};

const PUBLICATION: &str = "veoveo.sim.skills";

pub(crate) async fn list(reader: Reader) -> Result<Vec<ScopedSkillManifest>, ErrorData> {
    tokio::time::timeout(Duration::from_secs(30), list_sources(reader))
        .await
        .map_err(|_| ErrorData::internal_error("scoped skill discovery timed out", None))?
}

async fn list_sources(reader: Reader) -> Result<Vec<ScopedSkillManifest>, ErrorData> {
    let mut repos = publishers(&reader).await.map_err(unavailable)?;
    repos.sort_by(|left, right| left.repository.as_str().cmp(right.repository.as_str()));
    let mut manifests = Vec::new();
    for repo in repos {
        let roots = match reader
            .package_skill_roots(&repo.repository, &repo.default_branch)
            .await
        {
            Ok(roots) => roots,
            Err(error) if error.is::<SourceUnavailable>() => continue,
            Err(error) => return Err(unavailable(error)),
        };
        for (source, name) in roots {
            if let Some(skill) = package(&reader, &source, &name)
                .await
                .map_err(unavailable)?
            {
                manifests.push(skill.manifest());
            }
        }
    }
    Ok(manifests)
}

pub(crate) async fn get(
    reader: Reader,
    address: SkillUri,
) -> Result<Option<ScopedSkill>, ErrorData> {
    let Some(source) = address.package().and_then(|key| parse_key(key).ok()) else {
        return Ok(None);
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        // The canonical package is resolved directly from its source, never from
        // the caller's previous listing or from a link's parent scenario.
        let repos = publishers(&reader).await?;
        if !repos
            .iter()
            .any(|repository| repository.repository == source.repository)
        {
            return Ok(None);
        }
        package(&reader, &source, address.name()).await
    })
    .await
    .map_err(|_| ErrorData::internal_error("scoped skill source read timed out", None))?
    .map_err(unavailable)
}

async fn publishers(reader: &Reader) -> Result<Vec<ProjectRepository>> {
    reader.published_repositories(PUBLICATION).await
}

async fn package(
    reader: &Reader,
    source: &SourceIdentity,
    name: &str,
) -> Result<Option<ScopedSkill>> {
    let Ok(key) = package_key(source) else {
        return Ok(None);
    };
    let files = match reader.package_skill_files(source, name).await {
        Ok(files) => files,
        Err(error) if error.is::<SourceUnavailable>() => return Ok(None),
        Err(error) => return Err(error),
    };
    // An incomplete or malformed authored skill is unavailable as a whole.
    Ok(ScopedSkill::from_files(key, name, files).ok())
}

fn unavailable(_: anyhow::Error) -> ErrorData {
    ErrorData::internal_error("caller-scoped skill sources could not be read", None)
}

pub(crate) fn package_key(source: &SourceIdentity) -> Result<SkillPackageId> {
    if source.path != "/" {
        safe_relative(&source.path)?;
    }
    let path = URL_SAFE_NO_PAD.encode(source.path.as_bytes());
    Ok(SkillPackageId::parse(&format!(
        "lore.{}.{}.{path}",
        source.repository.as_str(),
        source.revision.as_str()
    ))?)
}

/// Resolve a descriptor's relative authored skill in the very same source
/// revision that supplied the model. No grant follows from its parent scenario.
pub(crate) fn reference(model: &SourceIdentity, path: &str) -> Option<veoveo_types::ResourceUri> {
    let authored = path.strip_suffix("/SKILL.md")?;
    let (relative_parent, name) = authored.rsplit_once('/').unwrap_or(("", authored));
    let model_parent = model.path.rsplit_once('/').map_or("", |(parent, _)| parent);
    let parent = [model_parent, relative_parent]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    let source = SourceIdentity {
        repository: model.repository.clone(),
        revision: model.revision.clone(),
        path: if parent.is_empty() {
            "/".into()
        } else {
            parent
        },
    };
    let package = package_key(&source).ok()?;
    let address = SkillUri::of_package(&crate::server(), &package, name, "SKILL.md").ok()?;
    Some(address.resource_uri().clone())
}

fn parse_key(key: &SkillPackageId) -> Result<SourceIdentity> {
    let mut pieces = key.as_str().split('.');
    ensure!(pieces.next() == Some("lore"), "unsupported skill source");
    let repository = pieces
        .next()
        .context("missing skill repository")?
        .to_owned()
        .try_into()
        .map_err(anyhow::Error::msg)?;
    let revision = pieces
        .next()
        .context("missing skill revision")?
        .to_owned()
        .try_into()
        .map_err(anyhow::Error::msg)?;
    let encoded = pieces.next().context("missing skill parent path")?;
    ensure!(pieces.next().is_none(), "unexpected skill key segment");
    let path = String::from_utf8(URL_SAFE_NO_PAD.decode(encoded)?)?;
    let source = SourceIdentity {
        repository,
        revision,
        path,
    };
    ensure!(
        package_key(&source)? == *key,
        "noncanonical skill package key"
    );
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn private_publisher_is_read_as_the_caller_on_every_request() {
        use axum::{
            Json, Router,
            extract::{Path, State},
            http::{HeaderMap, StatusCode},
            response::IntoResponse,
            routing::get as http_get,
        };
        use serde_json::json;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        use veoveo_hub_sdk::client::{HubClient, StaticBearer};

        const PUBLISHER: &str = "42424242424242424242424242424242";
        const SCENARIO: &str = "33333333333333333333333333333333";
        const SOURCE: &str = "vehicles/ground-rover";
        const SKILL: &str = "field-navigation";
        const ROUTE: &str = "# Route\nApproach the loading area from the marked lane.\n";
        const INSTRUCTIONS: &str = "---\nname: field-navigation\ndescription: Route instructions for a ground-delivery rover.\n---\n";

        fn authorized(headers: &HeaderMap, grant: &AtomicBool) -> bool {
            headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                == Some("Bearer team-reader")
                && grant.load(Ordering::Acquire)
        }

        let _ = veoveo_hub_sdk::tls::install();
        let team_grant = Arc::new(AtomicBool::new(true));
        let app = Router::new()
            .route(
                "/lore/repositories",
                http_get(|State(grant): State<Arc<AtomicBool>>, headers: HeaderMap,
                     axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                    assert_eq!(query.get("metadataKey").map(String::as_str), Some(PUBLICATION));
                    assert_eq!(query.get("metadataText").map(String::as_str), Some("true"));
                    let filter = json!({"key": PUBLICATION, "text": "true"});
                    let repository = |id: &str, name: &str| json!({"id": id, "name": name,
                        "defaultBranch": "main", "matchedMetadata": filter.clone()});
                    let mut repositories = vec![repository(SCENARIO, "Shared scenario")];
                    if authorized(&headers, &grant) {
                        repositories.push(repository(PUBLISHER, "Private model publisher"));
                    }
                    Json(json!({"repositories": repositories, "metadataFilter": filter}))
                }),
            )
            .route(
                "/lore/repositories/{repo}/tree/{selector}",
                http_get(|State(grant): State<Arc<AtomicBool>>, headers: HeaderMap,
                     Path((repository, selector)): Path<(String, String)>| async move {
                    let revision = "bc".repeat(32);
                    assert!(selector == "main" || selector == format!("@{revision}"));
                    let entries = match repository.as_str() {
                        SCENARIO => json!([{"path": "rover-link", "type": "link"}]),
                        PUBLISHER if authorized(&headers, &grant) => json!([
                            {"path": format!("{SOURCE}/{SKILL}/SKILL.md"), "type": "file", "address":"doc"},
                            {"path": format!("{SOURCE}/{SKILL}/references/route.md"), "type": "file", "address":"route"},
                            {"path": format!("{}/{}/remote-skill/SKILL.md", "a".repeat(200), "b".repeat(200)), "type": "file"}
                        ]),
                        _ => return StatusCode::FORBIDDEN.into_response(),
                    };
                    ([("lore-revision", revision)], Json(json!({"entries": entries}))).into_response()
                }),
            )
            .route(
                "/lore/repositories/{repo}/files/{selector}/{*path}",
                http_get(|State(grant): State<Arc<AtomicBool>>, headers: HeaderMap,
                     Path((repository, selector, path)): Path<(String, String, String)>| async move {
                    let revision = "bc".repeat(32);
                    assert_eq!(selector, format!("@{revision}"));
                    if repository != PUBLISHER || !authorized(&headers, &grant) {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    let Some((digest, body)) = path.strip_prefix(&format!("{SOURCE}/{SKILL}/"))
                        .and_then(|file| match file {
                            "SKILL.md" => Some(("\"doc\"", INSTRUCTIONS)),
                            "references/route.md" => Some(("\"route\"", ROUTE)),
                            _ => None,
                        }) else {
                            return StatusCode::NOT_FOUND.into_response();
                        };
                    ([("lore-revision", revision), ("etag", digest.to_owned())], body).into_response()
                }),
            )
            .with_state(team_grant.clone());
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let root = url::Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::new();
        let reader = |token| {
            Reader::new(
                root.clone(),
                http.clone(),
                HubClient::new(
                    root.join("mcp/local").unwrap(),
                    http.clone(),
                    StaticBearer::new(token),
                ),
            )
        };
        let team = reader("team-reader");
        let scenario_only = reader("scenario-reader");
        let model = SourceIdentity {
            repository: PUBLISHER.to_owned().try_into().unwrap(),
            revision: "bc".repeat(32).try_into().unwrap(),
            path: format!("{SOURCE}/ground_rover.wasm"),
        };
        let uri = reference(&model, &format!("{SKILL}/SKILL.md")).unwrap();
        let address = SkillUri::parse(uri.as_str()).unwrap();
        let listed = list(team.clone()).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert!(get(team.clone(), address.clone()).await.unwrap().is_some());
        let source = parse_key(address.package().unwrap()).unwrap();
        assert_eq!(source.repository, model.repository);
        assert_eq!(source.path, SOURCE);
        let files = team.package_skill_files(&source, SKILL).await.unwrap();
        assert!(
            files
                .iter()
                .any(|(path, bytes)| path == "references/route.md" && bytes == ROUTE.as_bytes())
        );
        assert!(list(scenario_only.clone()).await.unwrap().is_empty());
        assert!(get(scenario_only, address.clone()).await.unwrap().is_none());
        team_grant.store(false, Ordering::Release);
        assert!(list(team.clone()).await.unwrap().is_empty());
        assert!(get(team, address).await.unwrap().is_none());
        server.abort();
    }

    #[test]
    fn package_key_distinguishes_publisher_revision_and_nested_skill_directory() {
        let source = SourceIdentity {
            repository: "42".repeat(16).try_into().unwrap(),
            revision: "bc".repeat(32).try_into().unwrap(),
            path: "vehicles/ground-rover".into(),
        };
        let key = package_key(&source).unwrap();
        assert_eq!(parse_key(&key).unwrap(), source);
        let mut changed = source.clone();
        changed.path = "../vehicles".into();
        assert!(package_key(&changed).is_err());
        changed.path = source.path.clone();
        changed.repository = "18".repeat(16).try_into().unwrap();
        assert_ne!(package_key(&changed).unwrap(), key);
    }
}
