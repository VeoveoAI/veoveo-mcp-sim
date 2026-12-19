//! The parent's active children from native owner-scoped Tasks.
use super::{Admitted, live::LiveRuns};
use crate::{api::SimProvider, relationships::ParentRun, work::RUN};
use axionomy_studio_api::PointId;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rmcp::ErrorData;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use veoveo_mcp_artifact::contract::ArtifactId;
use veoveo_task::{TaskOwner, TaskPageCursor, TaskPageOrder, TaskRuntime, TaskSnapshot};
use veoveo_types::TaskId;

const PAGE: usize = 24;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[veoveo_hub_sdk::tool(provider = SimProvider, output = Listing, name = "list_active_children")]
pub(crate) struct Request {
    pub parent_report: ArtifactId,
    pub cursor: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema, veoveo_hub_sdk::SingleOutput)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Listing {
    pub children: Vec<Child>,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Child {
    task: TaskId,
    status: String,
    tick: Option<u32>,
    native_point: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fork_point: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fork_tick: Option<u32>,
}

pub(super) async fn active(
    runtime: &TaskRuntime,
    owner: &TaskOwner,
    active: &LiveRuns,
    parent: ParentRun,
    cursor: Option<&str>,
) -> Result<Listing, ErrorData> {
    let cursor = cursor
        .map(|cursor| read_cursor(cursor, &parent))
        .transpose()?;
    let page = runtime
        .for_owner(owner)
        .of_type(RUN)
        .page(TaskPageOrder::NewestFirst, cursor.as_ref(), PAGE)
        .await
        .map_err(|_| refused("the current task family could not be read"))?;
    let children = page
        .items
        .into_iter()
        .filter_map(|task| {
            if task.server != *runtime.server() || task.deployment != runtime.deployment() {
                return None;
            }
            child_row(task, &parent, active)
        })
        .collect();
    let next_cursor = page
        .next_cursor
        .map(|after| {
            serde_json::to_vec(&(&parent, after))
                .map(|bytes| URL_SAFE_NO_PAD.encode(bytes))
                .map_err(|_| refused("the task family continuation could not be encoded"))
        })
        .transpose()?;
    Ok(Listing {
        children,
        next_cursor,
    })
}

fn read_cursor(encoded: &str, parent: &ParentRun) -> Result<TaskPageCursor, ErrorData> {
    let invalid = || refused("invalid task family continuation");
    if encoded.len() > 512 {
        return Err(invalid());
    }
    let raw = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| invalid())?;
    let (bound, after) =
        serde_json::from_slice::<(ParentRun, TaskPageCursor)>(&raw).map_err(|_| invalid())?;
    if *parent != bound {
        return Err(invalid());
    }
    Ok(after)
}

fn child_row(task: TaskSnapshot, parent: &ParentRun, active: &LiveRuns) -> Option<Child> {
    if task.is_terminal() {
        return None;
    }
    let admitted = matching_admission(task.request, parent)?;
    let current = active.current_native(task.task_id);
    let fork = admitted.nexus.fork;
    Some(Child {
        task: task.task_id,
        status: task.status.as_str().to_owned(),
        tick: current.as_ref().map(|(tick, _)| *tick),
        native_point: current.map(|(_, point)| PointId::from(point.point).to_string()),
        fork_point: fork.as_ref().map(|fork| fork.point.clone()),
        fork_tick: fork.map(|fork| fork.tick),
    })
}

fn matching_admission(request: serde_json::Value, parent: &ParentRun) -> Option<Admitted> {
    let admitted: Admitted = serde_json::from_value(request).ok()?;
    (admitted.nexus.parent_report.as_ref() == Some(parent)
        && admitted.nexus.request.parent_report == Some(parent.artifact))
    .then_some(admitted)
}

fn refused(reason: &'static str) -> ErrorData {
    ErrorData::invalid_request(reason, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_family_requires_the_admitted_parent_digest_and_requested_report() {
        let artifact = ArtifactId::new();
        let parent = ParentRun {
            artifact,
            sha256: crate::admission::digest(b"retained parent bytes"),
        };
        let (_, script) =
            super::super::script::fixture("fn scenario(){#{} } fn qualifies(d,s,n){false}");
        let (_, world, _) =
            super::super::world::fixture::build(&[super::super::world::fixture::rover("fixture")]);
        let request = serde_json::json!({
            "nexus": {
                "request": {"scenarioUrl": "https://fixture.example/scenario.rhai", "parentReport": artifact},
                "input": {"scenario": "aa".repeat(32),"script":script.digest().unwrap(),"world":world.meaning().unwrap(), "vehicles": ["bb".repeat(32)], "setupData": []},
                "script":script,"world":world,
                "parent_report": parent
            }
        });
        assert!(matching_admission(request.clone(), &parent).is_some());
        assert!(
            matching_admission(
                request.clone(),
                &ParentRun {
                    artifact,
                    sha256: crate::admission::digest(b"another parent document"),
                }
            )
            .is_none()
        );
        let mut different = request;
        different["nexus"]["request"]["parentReport"] = serde_json::json!(ArtifactId::new());
        assert!(matching_admission(different, &parent).is_none());
    }
}
