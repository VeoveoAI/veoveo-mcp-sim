//! Native caller-bound project navigation, without a source registry or synthetic run.
use crate::{
    admission::{Reader, safe_relative},
    api::{
        InspectScenarioRequest, ListProjectsRequest, ProjectListing, ScenarioInspection,
        SourceAncestry, SourceRunIdentity,
    },
};
use anyhow::{Context, Result, ensure};
use rmcp::{RoleServer, service::RequestContext};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::Instant;
use veoveo_hub_sdk::hosting::{ClientContext, ToolError};
use veoveo_mcp_artifact::client::ArtifactClient;

fn refused() -> ToolError {
    ToolError::Rejected("The selected project or simulation source is unavailable or not readable for this request.".into())
}

// Both lists are already ordered, authorized and materialized. Bind the
// position to that exact result before selecting the bounded output.
struct ProjectPositions;
impl veoveo_types::Collection for ProjectPositions {
    type Item = usize;
    type Key = usize;
    type Filters = ();
    type Limit = veoveo_types::PageSize<100>;
    type Policy = veoveo_types::RevisionBound;
    const NAME: &'static str = "sim.projects";
    fn key(at: &usize) -> usize {
        *at
    }
}

fn project_page<T: serde::Serialize>(
    request: &ListProjectsRequest,
    caller: &str,
    selection: impl serde::Serialize,
    items: Vec<T>,
) -> Result<(Vec<T>, Option<String>)> {
    use sha2::{Digest, Sha256};
    use veoveo_types::{CursorToken, PageSize, Pager, RevisionBound, Sha256Digest};
    let limit = request.limit.unwrap_or(30).clamp(1, 100);
    let binding = (
        &request.repository,
        &request.deployment,
        &request.revision,
        selection,
        &items,
    );
    let digest = Sha256Digest::from_bytes(Sha256::digest(serde_json::to_vec(&binding)?).into());
    let cursor = request
        .cursor
        .as_deref()
        .map(|wire| CursorToken::parse(Default::default(), wire))
        .transpose()?;
    let pager = Pager::<ProjectPositions>::new(
        caller,
        (),
        PageSize::new(limit)?,
        RevisionBound::new(digest),
        cursor.as_ref(),
    )?;
    let start = match pager.after() {
        Some(at) => {
            let start = at.checked_add(1).context("invalid project position")?;
            ensure!(start < items.len(), "obsolete project position");
            start
        }
        None => 0,
    };
    let window = (start..items.len())
        .take(pager.fetch_limit() as usize)
        .collect();
    let page = pager.finish(window)?;
    let next_cursor = page.next_cursor().map(|token| token.as_str().to_owned());
    Ok((
        items.into_iter().skip(start).take(limit as usize).collect(),
        next_cursor,
    ))
}

pub async fn list(
    request: ListProjectsRequest,
    reader: Reader,
    caller: &str,
) -> Result<ProjectListing, ToolError> {
    let result = tokio::time::timeout(Duration::from_secs(35), async {
        let (repositories, incomplete) = reader.project_repositories().await?;
        let mut output = ProjectListing {
            incomplete,
            ..Default::default()
        };
        let Some(repository) = request.repository.as_ref() else {
            ensure!(
                request.deployment.is_none() && request.revision.is_none(),
                "select a repository"
            );
            (output.repositories, output.next_cursor) =
                project_page(&request, caller, ("projects", incomplete), repositories)?;
            return Ok::<_, anyhow::Error>(output);
        };
        let mut matches = repositories.into_iter().filter(|entry| {
            &entry.repository == repository
                && request
                    .deployment
                    .is_none_or(|deployment| deployment == entry.deployment)
                && request
                    .revision
                    .as_ref()
                    .is_none_or(|revision| revision == &entry.revision)
        });
        let project = matches.next().context("no active project")?;
        ensure!(
            matches.next().is_none() && (!incomplete || request.deployment.is_some()),
            "select a serving deployment"
        );
        let (source, scenarios) = reader
            .scenario_paths(repository, &project.revision, &project.roots)
            .await?;
        let (current, partial) = reader.project_repositories().await?;
        ensure!(
            current.contains(&project)
                && (request.deployment.is_some()
                    || (!partial
                        && current
                            .iter()
                            .filter(|entry| &entry.repository == repository)
                            .count()
                            == 1)),
            "project binding changed"
        );
        output.incomplete |= partial;
        ensure!(
            source.revision == project.revision,
            "project revision mismatch"
        );
        (output.scenarios, output.next_cursor) =
            project_page(&request, caller, ("definitions", &project), scenarios)?;
        output.selected = Some(project);
        Ok(output)
    })
    .await;
    let unavailable = || {
        ToolError::Rejected("Simulation project discovery is unavailable or the cursor is obsolete. Refresh projects to retry.".into())
    };
    result
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())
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
    // One source cutoff, not a fresh 35 seconds after catalog/closure reads.
    // The unchanged 40-second outer fuse leaves response assembly headroom.
    let deadline = Instant::now() + Duration::from_secs(35);
    safe_relative(&request.scenario)?;
    let (project, library, files, scenario, launch_contract_compatible) = reader
        .scenario_sources(&request.repository, &request.revision, &request.scenario)
        .await?;
    let control = scenario
        .get("control")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("waypoint_navigation")
        .to_owned();
    let mut selections = BTreeMap::new();
    let mut notices = Vec::new();
    let groups = projection_groups(&scenario, &control)?;
    let projection = crate::assets::SourceProjection::before(reader, artifacts, deadline);
    let project_group = |index: usize| {
        crate::assets::selected_source(
            &files,
            &project,
            &request.scenario,
            None,
            &projection,
            groups[index].participant,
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
    collect_roles(&groups, results, &mut selections, &mut notices);
    ensure!(
        !selections.is_empty(),
        "selected source projection unavailable"
    );
    let ancestry = match crate::assets::bounded_source(
        crate::assets::optional_deadline(deadline),
        "project",
        "ancestry",
        reader.source_ancestry(&project),
    )
    .await
    {
        Ok(target) => {
            let name = crate::assets::bounded_source(
                deadline.min(Instant::now() + Duration::from_secs(5)),
                "project",
                "ancestry-name",
                reader.repository_name(&target.repository),
            )
            .await
            .ok();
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
        launch_contract_compatible,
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

type ProjectedRole = (usize, crate::assets::SelectionResult);

fn collect_roles(
    groups: &[ProjectionGroup],
    results: Vec<ProjectedRole>,
    selections: &mut BTreeMap<String, crate::api::VerifiedRunSelection>,
    notices: &mut Vec<String>,
) {
    let mut issues: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (index, result) in results {
        let group = &groups[index];
        let messages = match result {
            Ok((selection, messages)) => {
                for team in &group.teams {
                    selections.insert((*team).into(), selection.clone());
                }
                messages
            }
            Err(error) => {
                let phase = crate::assets::failure_phase(&error);
                let role = group.participant.unwrap_or("robot");
                tracing::info!(
                    role,
                    phase,
                    failure_class = "unavailable",
                    "source role projection unavailable"
                );
                vec![crate::assets::source_message(phase)]
            }
        };
        for message in messages {
            let roles = issues.entry(message).or_default();
            for role in &group.teams {
                if !roles.contains(role) {
                    roles.push(role);
                }
            }
        }
    }
    for (message, roles) in issues {
        if roles == ["robot"] {
            notices.push(message);
            continue;
        }
        let names = roles
            .iter()
            .map(|role| match *role {
                "red" => "Red",
                "blue" => "Blue",
                _ => "Selected role",
            })
            .collect::<Vec<_>>()
            .join(" and ");
        notices.push(match message.strip_prefix("The ") {
            Some(message) => format!("{names}’s {message}"),
            None => format!("{names}: {message}"),
        });
    }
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
    fn project_cursor_is_bound_to_the_reader_selection_and_ordered_publication() {
        let mut request = ListProjectsRequest {
            limit: Some(1),
            ..Default::default()
        };
        let entries = vec!["a.rhai", "b.rhai"];
        let page = |request: &ListProjectsRequest, caller, revision| {
            project_page(request, caller, ("definitions", revision), entries.clone())
        };
        let (first, cursor) = page(&request, "owner", "revision").unwrap();
        assert_eq!(first, vec!["a.rhai"]);
        request.cursor = Some(cursor.unwrap());
        assert_eq!(
            page(&request, "owner", "revision").unwrap(),
            (vec!["b.rhai"], None)
        );
        assert!(page(&request, "other", "revision").is_err());
        assert!(page(&request, "owner", "replacement").is_err());
        assert!(
            project_page(
                &request,
                "owner",
                ("definitions", "revision"),
                vec!["a.rhai"]
            )
            .is_err()
        );
        request.limit = Some(2);
        assert!(page(&request, "owner", "revision").is_err());
        request.cursor = Some("a".repeat(4097));
        assert!(page(&request, "owner", "revision").is_err());
    }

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
    fn core_fixture() -> crate::api::VerifiedRunSelection {
        serde_json::from_value(serde_json::json!({"scenario":{"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"scenarios/pair.json","name":"Pinned scenario","sha256":"ef".repeat(32),"viewUri":"/source/scenario"},"robot":{"repository":"ab".repeat(16),"revision":"cd".repeat(32),"path":"robots/selected.urdf","name":"Verified model","sha256":"ef".repeat(32),"viewUri":"/source/model"},"missionName":"Verified core"})).unwrap()
    }

    #[tokio::test]
    async fn a_slow_required_sibling_keeps_the_other_verified_role_and_scopes_the_notice() {
        let groups = vec![
            ProjectionGroup {
                teams: vec!["red"],
                participant: Some("red"),
            },
            ProjectionGroup {
                teams: vec!["blue"],
                participant: Some("blue"),
            },
        ];
        let deadline = Instant::now() + Duration::from_millis(20);
        let (red, blue) = tokio::join!(
            async { Ok((core_fixture(), Vec::new())) },
            crate::assets::bounded_source(deadline, "blue", "robot", std::future::pending())
        );
        let mut selected = BTreeMap::new();
        let mut notices = Vec::new();
        collect_roles(
            &groups,
            vec![(0, red), (1, blue)],
            &mut selected,
            &mut notices,
        );
        assert_eq!(selected.len(), 1);
        assert_eq!(selected["red"].robot.name, "Verified model");
        assert!(notices[0].starts_with("Blue’s"));
        assert!(!notices[0].contains("private"));
    }

    #[tokio::test]
    async fn optional_ancestry_uses_only_remaining_time_and_never_discards_completed_roles() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let groups = vec![ProjectionGroup {
            teams: vec!["red", "blue"],
            participant: Some("red"),
        }];
        let mut selected = BTreeMap::new();
        let mut notices = Vec::new();
        collect_roles(
            &groups,
            vec![(0, Ok((core_fixture(), Vec::new())))],
            &mut selected,
            &mut notices,
        );
        let before = serde_json::to_value(&selected).unwrap();
        let deadline = Instant::now() + Duration::from_millis(20);
        let result: Result<()> =
            crate::assets::bounded_source(deadline, "project", "ancestry", std::future::pending())
                .await;
        assert!(result.is_err());
        assert_eq!(serde_json::to_value(&selected).unwrap(), before);
        let reads = AtomicUsize::new(0);
        let result = crate::assets::bounded_source(deadline, "project", "ancestry-name", async {
            reads.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await;
        assert!(result.is_err());
        assert_eq!(reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn shared_optional_failure_is_named_once_and_distinct_role_errors_stay_private() {
        let groups = vec![
            ProjectionGroup {
                teams: vec!["red"],
                participant: Some("red"),
            },
            ProjectionGroup {
                teams: vec!["blue"],
                participant: Some("blue"),
            },
        ];
        let mut selected = BTreeMap::new();
        let mut notices = Vec::new();
        let issue = "The governing mission source did not finish for this request.".to_owned();
        collect_roles(
            &groups,
            vec![
                (0, Ok((core_fixture(), vec![issue.clone()]))),
                (1, Ok((core_fixture(), vec![issue]))),
            ],
            &mut selected,
            &mut notices,
        );
        assert_eq!(selected.len(), 2);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].starts_with("Red and Blue’s governing mission"));
        notices.clear();
        collect_roles(
            &groups,
            vec![(
                1,
                Err(anyhow::anyhow!("private provider body and source ID")),
            )],
            &mut BTreeMap::new(),
            &mut notices,
        );
        assert!(notices[0].starts_with("Blue’s"));
        assert!(!notices[0].contains("private provider"));
    }
}
