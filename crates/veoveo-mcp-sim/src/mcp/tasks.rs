use crate::{
    api::{RunCall, RunRequest},
    work::{RUN, Work},
};
use rmcp::{
    ErrorData as McpError, RoleServer,
    model::{
        CallToolRequestParams, CreateTaskResult, GetTaskParams, GetTaskResult, TaskStatus,
        UpdateTaskParams,
    },
    service::RequestContext,
};
use std::sync::Arc;
use veoveo_hub_sdk::{
    HubInternalIdentity, LocalToolName,
    client::HubClient,
    durable_tasks::{
        DurableTaskService, DurableTaskSubscription, authorized_snapshot, cancel_durable_task,
        get_durable_task, retention_pins, subscribe_durable_tasks, task_owner, task_seed,
        update_durable_task,
    },
    hosting::{ClientContext, hub_identity},
    registration::{RequirementTarget, RouteAccess},
};
use veoveo_mcp_artifact::contract::{ArtifactResource, NamePrefix};
use veoveo_task::{CreateTask, RecoveryClass, TaskRuntime};
use veoveo_types::ResourceAddress as _;
use veoveo_types::TaskId;

#[derive(Clone)]
pub struct Caller {
    identity: HubInternalIdentity,
    client: HubClient,
}

#[derive(Clone)]
pub struct SimTasks {
    runtime: TaskRuntime,
    work: Arc<Work>,
}
impl SimTasks {
    pub fn new(runtime: TaskRuntime, work: Arc<Work>) -> Self {
        Self { runtime, work }
    }

    async fn admit_legacy(
        &self,
        run: RunRequest,
        caller: &Caller,
    ) -> Result<serde_json::Value, McpError> {
        self.work
            .legacy_facts()
            .map_err(|error| McpError::invalid_params(error.to_string(), None))?
            .admit(run.expected_runtime.as_ref())
            .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
        serde_json::to_value(
            self.work
                .admit(run, caller.client.clone())
                .await
                .map_err(admission_error)?,
        )
        .map_err(internal)
    }
}

fn internal(error: impl std::fmt::Display) -> McpError {
    tracing::error!(%error, "simulation request failed");
    McpError::internal_error("simulation request could not complete", None)
}

fn admission_error(error: anyhow::Error) -> McpError {
    if error.is::<crate::relationships::ParentUnavailable>() {
        McpError::invalid_params(crate::relationships::ParentUnavailable.to_string(), None)
    } else if error.is::<crate::admission::SourceUnavailable>() {
        McpError::invalid_params(crate::admission::SourceUnavailable.to_string(), None)
    } else if error.is::<crate::admission::UnadmittedInput>() {
        McpError::invalid_params(crate::admission::UnadmittedInput.to_string(), None)
    } else if error.is::<crate::admission::UnsupportedTrainingSetting>() {
        McpError::invalid_params(
            crate::admission::UnsupportedTrainingSetting.to_string(),
            None,
        )
    } else if error.is::<crate::prerequisite::EvidenceUnavailable>() {
        McpError::invalid_params(crate::prerequisite::EvidenceUnavailable.to_string(), None)
    } else if error.is::<crate::work::ExecutionUnavailable>() {
        McpError::internal_error(crate::work::ExecutionUnavailable.to_string(), None)
    } else {
        internal(error)
    }
}

impl DurableTaskService for SimTasks {
    type Caller = Caller;
    fn authenticate(&self, context: &RequestContext<RoleServer>) -> Result<Caller, McpError> {
        Ok(Caller {
            identity: hub_identity(context)?,
            client: context.client()?,
        })
    }

    async fn start_tool_task(
        &self,
        caller: &Caller,
        request: CallToolRequestParams,
    ) -> Result<Option<CreateTaskResult>, McpError> {
        if request.name != "run" {
            return Ok(None);
        }
        let route = LocalToolName::parse("run").expect("simulation run tool");
        match super::AUTHORIZATION.access(RequirementTarget::Tool(&route)) {
            Some(RouteAccess::Permission(permission)) if caller.identity.grants(permission) => {}
            _ => {
                return Err(McpError::invalid_request(
                    "simulation run permission was not granted",
                    None,
                ));
            }
        }
        let pins = retention_pins(request.meta.as_ref())?;
        let run: RunCall = serde_json::from_value(serde_json::Value::Object(
            request.arguments.unwrap_or_default(),
        ))
        .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
        #[cfg(feature = "nexus")]
        let (admitted, idempotency_key) = match run.source {
            crate::api::RunSource::Nexus(request) => {
                if request.fork_move.is_some()
                    && !caller
                        .identity
                        .grants(&crate::api::SimPermission::RunsControl.name())
                {
                    return Err(McpError::invalid_request(
                        "simulation control permission was not granted",
                        None,
                    ));
                }
                let key = request
                    .fork_move
                    .as_ref()
                    .map(|choice| format!("fork-move:{}", choice.command_id));
                let owner = task_owner(&caller.identity)?;
                let nexus = crate::nexus::admit(
                    self.work.hub.clone(),
                    caller.client.clone(),
                    request,
                    |run| async move {
                        crate::nexus::live::owned_run(&self.runtime, &owner, run)
                            .await
                            .ok()
                    },
                )
                .await
                .map_err(|error| McpError::invalid_params(error.to_string(), None))?;
                (
                    serde_json::to_value(crate::nexus::Admitted { nexus }).map_err(internal)?,
                    key,
                )
            }
            crate::api::RunSource::Legacy(request) => {
                (self.admit_legacy(*request, caller).await?, None)
            }
        };
        #[cfg(not(feature = "nexus"))]
        let (admitted, idempotency_key) = (self.admit_legacy(run, caller).await?, None);
        #[cfg(feature = "nexus")]
        let attempted = idempotency_key.as_ref().map(|_| admitted.clone());
        let created = self
            .runtime
            .create(CreateTask {
                task_id: TaskId::new(),
                owner: task_owner(&caller.identity)?,
                server: self.runtime.server().clone(),
                task_type: RUN,
                request: admitted,
                recovery_class: RecoveryClass::InterruptedIndeterminate,
                idempotency_key,
                ttl_ms: None,
                poll_interval_ms: Some(1000),
                retention_pins: pins,
            })
            .await
            .map_err(internal)?;
        #[cfg(feature = "nexus")]
        if !created.created
            && attempted.as_ref().is_some_and(|request| {
                !crate::nexus::same_fork_move(&created.snapshot.request, request)
            })
        {
            return Err(McpError::invalid_request(
                "the command ID already names a different child or move",
                None,
            ));
        }
        Ok(Some(CreateTaskResult::new(task_seed(&created.snapshot))))
    }

    async fn get_task(
        &self,
        caller: &Caller,
        request: GetTaskParams,
    ) -> Result<GetTaskResult, McpError> {
        let query = self.runtime.for_owner(&task_owner(&caller.identity)?);
        #[cfg(feature = "nexus")]
        let snapshot = authorized_snapshot(&query, &request.task_id).await?;
        let result =
            cancelled_report_locator(get_durable_task(&self.runtime, &query, request).await);
        #[cfg(not(feature = "nexus"))]
        return result;
        #[cfg(feature = "nexus")]
        {
            let mut result = result?;
            if snapshot.request.get("nexus").is_some()
                && caller
                    .identity
                    .grants(&crate::api::SimPermission::RunsRead.name())
            {
                use crate::api::live::{LIVE_RESOURCE_META, LiveResource};
                let uri = LiveResource::Observations(snapshot.task_id)
                    .to_uri()
                    .map_err(internal)?;
                let mut live = serde_json::json!({"uri":uri});
                if !snapshot.is_terminal()
                    && let Some((tick, native)) = self.work.live.current_native(snapshot.task_id)
                {
                    live["lastTick"] = serde_json::json!(tick);
                    live["point"] =
                        serde_json::json!(axionomy_studio_api::PointId::from(native.point));
                    if native.moves && snapshot.status != veoveo_task::TaskStatus::CancelRequested {
                        live["moves"] = serde_json::json!(true);
                        live["canApply"] = serde_json::json!(
                            caller
                                .identity
                                .grants(&crate::api::SimPermission::RunsControl.name())
                        );
                    }
                }
                result
                    .meta
                    .get_or_insert_with(rmcp::model::MetaObject::new)
                    .insert(LIVE_RESOURCE_META.to_owned(), live);
            }
            Ok(result)
        }
    }
    async fn update_task(
        &self,
        caller: &Caller,
        request: UpdateTaskParams,
    ) -> Result<(), McpError> {
        update_durable_task(
            &self.runtime.for_owner(&task_owner(&caller.identity)?),
            request,
        )
        .await
    }
    async fn cancel_task(&self, caller: &Caller, task_id: String) -> Result<(), McpError> {
        let query = self
            .runtime
            .for_owner(&task_owner(&caller.identity)?)
            .of_type(RUN);
        let original = authorized_snapshot(&query, &task_id).await?;
        // Stop first. Publication never delays issuing native cancellation.
        cancel_durable_task(&query, task_id).await?;
        #[cfg(feature = "nexus")]
        if original.request.get("nexus").is_some()
            && let Some(current) = query.get(original.task_id).await.map_err(internal)?
            && current.is_terminal()
        {
            self.work.live.changed(original.task_id);
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(35),
            self.work
                .retain_cancelled(query, original.task_id, caller.client.clone()),
        )
        .await
        .map_err(anyhow::Error::from)
        .and_then(|result| result)
        .map_err(|error| {
            tracing::warn!(
                phase = "cancelled-evidence-retention",
                failure_class = crate::retention::failure_class(&error),
                "current-authority publication remains pending or unavailable"
            );
            cancelled_retention_error(error)
        })
    }
    async fn subscribe_tasks(
        &self,
        caller: &Caller,
        task_ids: Vec<String>,
    ) -> Result<DurableTaskSubscription, McpError> {
        subscribe_durable_tasks(
            &self.runtime,
            &self.runtime.for_owner(&task_owner(&caller.identity)?),
            task_ids,
        )
        .await
    }
}

fn cancelled_retention_error(error: anyhow::Error) -> McpError {
    if error.is::<crate::work::CancelledRetentionPending>()
        || error.is::<tokio::time::error::Elapsed>()
    {
        McpError::internal_error(
            "cancellation requested; stopped evidence retention is pending",
            Some(serde_json::json!({"reason":"simulation_retention_pending"})),
        )
    } else {
        McpError::internal_error(
            "cancellation requested; evidence retention could not complete with this request's current authority",
            None,
        )
    }
}

/// Called only on the SDK's owner-scoped result, before Hub projects the local ID.
fn cancelled_report_locator(
    authorized: Result<GetTaskResult, McpError>,
) -> Result<GetTaskResult, McpError> {
    let mut result = authorized?;
    if result.task.status() == TaskStatus::Cancelled {
        let local = veoveo_task::parse_task_id(&result.task.task.task_id).map_err(internal)?;
        let name = crate::work::output_name(local, "report").map_err(internal)?;
        let uri = ArtifactResource::Artifacts {
            owner: None,
            media_type: None,
            name: Some(NamePrefix::parse(name.as_str()).map_err(internal)?),
            release_state: None,
        }
        .to_uri()
        .map_err(internal)?;
        let locator = format!(
            "If published, read the retained report collection {uri} (exact Artifact name: {}). A queued cancellation may have published no report.",
            name.as_str()
        );
        result.task.task.status_message = Some(match result.task.task.status_message.take() {
            Some(message) if !message.is_empty() => format!("{message} {locator}"),
            _ => locator,
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_stopped_evidence_wait_expiry_has_the_bounded_retry_reason() {
        let pending = serde_json::to_value(super::cancelled_retention_error(
            crate::work::CancelledRetentionPending.into(),
        ))
        .unwrap();
        assert_eq!(pending["data"]["reason"], "simulation_retention_pending");
        for error in [
            crate::retention::AuthorityUnavailable.into(),
            anyhow::anyhow!("private provider credentials"),
        ] {
            let refused = serde_json::to_value(super::cancelled_retention_error(error)).unwrap();
            assert!(refused["data"].is_null());
            assert!(!refused.to_string().contains("private provider"));
        }
    }

    #[test]
    fn selected_unadmitted_reference_is_a_normal_non_disclosing_input_error() {
        let wire = serde_json::to_value(admission_error(crate::admission::UnadmittedInput.into()))
            .unwrap();
        assert_eq!(wire["code"], -32602);
        assert_eq!(
            wire["message"],
            "a selected simulation reference is outside the admitted source inputs"
        );
        assert!(!wire.to_string().contains("upstream-mission"));
    }

    #[test]
    fn unsupported_training_is_a_static_input_refusal_before_a_task_is_created() {
        let wire = serde_json::to_value(admission_error(
            crate::admission::UnsupportedTrainingSetting.into(),
        ))
        .unwrap();
        assert_eq!(wire["code"], -32602);
        assert_eq!(
            wire["message"],
            crate::admission::UnsupportedTrainingSetting.to_string()
        );
        assert!(wire["data"].is_null());
    }

    #[test]
    fn inaccessible_parent_is_a_normal_input_error_without_provider_details() {
        let wire = serde_json::to_value(admission_error(
            crate::relationships::ParentUnavailable.into(),
        ))
        .unwrap();
        assert_eq!(wire["code"], -32602);
        assert_eq!(
            wire["message"],
            crate::relationships::ParentUnavailable.to_string()
        );
    }

    use super::*;
    use rmcp::model::{DetailedTask, Task, TaskPayload};

    #[test]
    fn forbidden_and_missing_source_reads_are_the_same_non_disclosing_input_error() {
        for status in [
            reqwest::StatusCode::FORBIDDEN,
            reqwest::StatusCode::NOT_FOUND,
        ] {
            let failure = crate::admission::check_read_status(status)
                .unwrap_err()
                .context("caller-bound Lore links read failed");
            let wire = serde_json::to_value(admission_error(failure)).unwrap();
            assert_eq!(wire["code"], -32602);
            assert_eq!(
                wire["message"],
                "one or more simulation inputs are unavailable or not readable by the caller"
            );
            assert!(wire.get("data").is_none_or(serde_json::Value::is_null));
            assert!(!wire.to_string().contains(&status.as_u16().to_string()));
        }
    }

    #[test]
    fn upstream_and_transport_source_failures_remain_internal() {
        let upstream =
            crate::admission::check_read_status(reqwest::StatusCode::SERVICE_UNAVAILABLE)
                .unwrap_err()
                .context("caller-bound Lore tree read failed");
        let transport = anyhow::anyhow!("caller-bound Lore file read failed");
        for failure in [upstream, transport] {
            let wire = serde_json::to_value(admission_error(failure)).unwrap();
            assert_eq!(wire["code"], -32603);
            assert_eq!(wire["message"], "simulation request could not complete");
            assert!(wire.get("data").is_none_or(serde_json::Value::is_null));
        }
    }

    #[test]
    fn owner_authorized_cancelled_locator_survives_opaque_hub_id_projection() {
        let local = "019a5b30-0000-7000-8000-000000000001";
        let task = Task::new(
            local,
            TaskStatus::Cancelled,
            "2026-11-22T00:00:00Z",
            "2026-11-22T00:00:01Z",
        );
        let mut result = cancelled_report_locator(Ok(GetTaskResult::new(DetailedTask::new(
            task,
            TaskPayload::Cancelled,
        ))))
        .unwrap();
        // Hub rewrites this standard ID after the server's authorized projection.
        result.task.task.task_id = "gtr_opaque-owner-handle".into();
        let message = result.task.task.status_message.as_ref().unwrap();
        assert!(message.contains(&format!(
            "artifact://artifacts?name=simulation-{local}-report.json"
        )));
        assert!(!message.contains("gtr_opaque-owner-handle"));
        assert!(message.contains("If published"));
        assert!(message.contains("queued cancellation may have published no report"));
    }

    #[test]
    fn denied_owner_lookup_cannot_disclose_a_report_locator() {
        let denied = McpError::invalid_params("unknown task id", None);
        let expected = serde_json::to_value(&denied).unwrap();
        let error = cancelled_report_locator(Err(denied)).unwrap_err();
        assert_eq!(serde_json::to_value(error).unwrap(), expected);
        assert!(!expected.to_string().contains("artifact://"));
    }
}
