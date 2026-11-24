//! Native caller-bound project navigation, without a source registry or synthetic run.
use crate::{
    admission::{Reader, safe_relative},
    api::{
        InspectScenarioRequest, ListProjectsRequest, ProjectBranch, ProjectListing, ProjectPin,
        ProjectRepository, Revision, ScenarioInspection, SourceAncestry, SourceRunIdentity,
    },
};
use anyhow::{Context, Result, ensure};
use rmcp::{RoleServer, service::RequestContext};
use std::{collections::BTreeMap, time::Duration};
use veoveo_hub_sdk::hosting::{ClientContext, ToolError};
use veoveo_mcp_artifact::client::ArtifactClient;
use veoveo_mcp_repo::contract::{ActivityRequest, BranchName, ListFilesRequest, RepositoryId};

fn refused() -> ToolError {
    ToolError::Rejected("The selected project or simulation source is unavailable or not readable for this request.".into())
}

pub async fn list(
    request: ListProjectsRequest,
    context: RequestContext<RoleServer>,
    reader: Reader,
) -> Result<ProjectListing, ToolError> {
    let client = context.client()?;
    let result = tokio::time::timeout(Duration::from_secs(35), async {
        let mut output = ProjectListing::default();
        let Some(repository) = request.repository else {
            ensure!(request.branch.is_none(), "branch requires repository");
            let listing = client
                .call(ListFilesRequest::default())
                .timeout(Duration::from_secs(15))
                .await?;
            ensure!(listing.repositories.len() <= 4096, "catalog exceeds bound");
            for entry in listing.repositories {
                // Sim's real Lore identities are canonical partition IDs.
                if let Ok(repository) = entry.id.as_str().to_owned().try_into() {
                    output.repositories.push(ProjectRepository {
                        repository,
                        name: entry.name,
                    });
                }
            }
            return Ok::<_, anyhow::Error>(output);
        };
        let activity = client
            .call(ActivityRequest {
                repository: Some(RepositoryId::parse(repository.as_str())?),
                branch: None,
                cursor: None,
                limit: Some(1),
            })
            .timeout(Duration::from_secs(15))
            .await?;
        ensure!(activity.branches.len() <= 4096, "branch list exceeds bound");
        for branch in activity.branches {
            output.branches.push(ProjectBranch {
                name: branch.name.as_str().to_owned(),
                revision: branch
                    .latest
                    .as_ref()
                    .map(|push| Revision::try_from(push.revision.as_str().to_owned()))
                    .transpose()
                    .map_err(anyhow::Error::msg)?,
                forked_at: branch
                    .latest
                    .as_ref()
                    .and_then(|push| push.forked_at.as_ref())
                    .map(|revision| Revision::try_from(revision.as_str().to_owned()))
                    .transpose()
                    .map_err(anyhow::Error::msg)?,
                authored_by_caller: branch.latest.map(|push| push.by.yours),
            });
        }
        if let Some(branch) = request.branch {
            BranchName::parse(&branch)?;
            ensure!(
                output.branches.iter().any(|entry| entry.name == branch),
                "branch is not currently readable"
            );
            let (source, scenarios) = reader.scenario_paths(&repository, &branch).await?;
            output.selected = Some(ProjectPin {
                repository,
                revision: source.revision,
            });
            output.scenarios = scenarios;
        }
        Ok(output)
    })
    .await;
    result.map_err(|_| refused())?.map_err(|_| refused())
}

pub async fn inspect(
    request: InspectScenarioRequest,
    context: RequestContext<RoleServer>,
    reader: Reader,
) -> Result<ScenarioInspection, ToolError> {
    let artifacts = ArtifactClient::new(context.client()?, reqwest::Client::new());
    tokio::time::timeout(
        Duration::from_secs(40),
        inspect_sources(request, &reader, &artifacts),
    )
    .await
    .map_err(|_| refused())?
    .map_err(|_| refused())
}

async fn inspect_sources(
    request: InspectScenarioRequest,
    reader: &Reader,
    artifacts: &ArtifactClient,
) -> Result<ScenarioInspection> {
    safe_relative(&request.scenario)?;
    let (project, library, files, bytes) = reader
        .scenario_sources(&request.repository, &request.revision, &request.scenario)
        .await?;
    let scenario: serde_json::Value = serde_json::from_slice(&bytes)?;
    let control = scenario
        .get("control")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("waypoint_navigation")
        .to_owned();
    let mut selections = BTreeMap::new();
    let mut notices = Vec::new();
    let groups = projection_groups(&scenario, &control)?;
    let projection = crate::assets::SourceProjection::new(reader, artifacts);
    let project_group = |index: usize| {
        tokio::time::timeout(
            Duration::from_secs(35),
            crate::assets::selected_source(
                &files,
                &project,
                &request.scenario,
                None,
                &projection,
                groups[index].participant,
            ),
        )
    };
    let (first, second) = tokio::join!(project_group(0), async {
        if groups.len() > 1 {
            Some(project_group(1).await)
        } else {
            None
        }
    });
    let mut results = vec![(0, first)];
    if let Some(second) = second {
        results.push((1, second));
    }
    for (index, result) in results {
        match result {
            Ok(Ok((selection, issues))) => {
                for team in &groups[index].teams { selections.insert((*team).to_owned(), selection.clone()); }
                notices.extend(issues);
            }
            _ => notices.push("A selected asset could not be projected for this request. Retry the same pinned definition to check current access.".into()),
        }
    }
    ensure!(
        !selections.is_empty(),
        "selected source projection unavailable"
    );
    let ancestry = match tokio::time::timeout(
        Duration::from_secs(8),
        reader.source_ancestry(&project),
    )
    .await
    {
        Ok(Ok(target)) => {
            let name = tokio::time::timeout(
                Duration::from_secs(5),
                reader.repository_name(&target.repository),
            )
            .await
            .ok()
            .and_then(Result::ok);
            let view_uri = crate::assets::view_uri(
                "lore",
                target.repository.as_str(),
                Some(&format!("@{}", target.revision.as_str())),
                target.path.trim_start_matches('/'),
            )?;
            Some(SourceAncestry {
                mount: "upstream-mission".into(),
                repository: target.repository,
                revision: target.revision,
                path: target.path,
                name,
                view_uri,
            })
        }
        _ => None,
    };
    ensure!(project.revision == request.revision, "source pin changed");
    let selected = selections
        .values()
        .next()
        .context("selected source missing")?;
    ensure!(
        selected.scenario.repository == project.repository
            && selected.scenario.revision == request.revision,
        "scenario source differs"
    );
    Ok(ScenarioInspection {
        source: SourceRunIdentity {
            repository: request.repository,
            revision: request.revision,
            scenario: request.scenario,
        },
        control,
        selections,
        ancestry,
        notices,
        library: Some(crate::assets::library_link(&library)?),
    })
}

struct ProjectionGroup {
    teams: Vec<&'static str>,
    participant: Option<&'static str>,
}
fn projection_groups(scenario: &serde_json::Value, control: &str) -> Result<Vec<ProjectionGroup>> {
    if control != "virtual_tag" {
        return Ok(vec![ProjectionGroup {
            teams: vec!["robot"],
            participant: None,
        }]);
    }
    let participants = scenario["participants"]
        .as_array()
        .context("paired participants missing")?;
    let model = |team: &str| -> Result<&str> {
        let mut matches = participants.iter().filter(|member| member["team"] == team);
        let path = matches
            .next()
            .and_then(|member| member["robot_asset"].as_str())
            .context("paired model missing")?;
        ensure!(matches.next().is_none(), "paired team ambiguous");
        Ok(path)
    };
    let red = model("red")?;
    let blue = model("blue")?;
    if red == blue {
        // The logical model and frozen file set are identical. Preserve both
        // team keys while checking geometry and optional previews once.
        Ok(vec![ProjectionGroup {
            teams: vec!["red", "blue"],
            participant: Some("red"),
        }])
    } else {
        Ok(vec![
            ProjectionGroup {
                teams: vec!["red"],
                participant: Some("red"),
            },
            ProjectionGroup {
                teams: vec!["blue"],
                participant: Some("blue"),
            },
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_pinned_models_share_projection_without_merging_team_identity() {
        let mut source = serde_json::json!({"participants":[{"team":"red","robot_asset":"library/robots/model/urdf/model.urdf"},{"team":"blue","robot_asset":"library/robots/model/urdf/model.urdf"}]});
        let groups = projection_groups(&source, "virtual_tag").unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].teams, vec!["red", "blue"]);
        source["participants"][1]["robot_asset"] = "library/robots/other/urdf/model.urdf".into();
        let groups = projection_groups(&source, "virtual_tag").unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1].participant, Some("blue"));
        source["participants"][1]["team"] = "red".into();
        assert!(projection_groups(&source, "virtual_tag").is_err());
    }
}
