//! Eligibility is a read of the actual selected Task and its retained evidence.
//! The native operation still admits its own actual arguments on invocation.
use crate::{
    api::{InspectRunRequest, RunCall, RunExecution, SimPermission, live::StatusResource},
    nexus::{self, live::LiveRoutes},
};
use rmcp::{ErrorData, RoleServer, service::RequestContext};
use std::time::Duration;
use veoveo_hub_sdk::{
    hosting::{ClientContext as _, hub_identity},
    ontology::{
        ActionBinding, ActionChoice, ActionResults, ActionSelection, ArgumentBinding,
        SelectionField, VocabularyIri,
    },
};
use veoveo_mcp_artifact::{client::ArtifactClient, contract::ArtifactId};
use veoveo_types::{ResourceAddress as _, TaskId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunAction {
    ReviewReplay,
    CompareFork,
    Continue,
}
impl RunAction {
    pub(crate) fn binding(self) -> ActionBinding {
        let iri = |value| VocabularyIri::new(value).expect("declared run action IRI");
        let field = |field: &str, value| ArgumentBinding {
            field: field.into(),
            value,
        };
        match self {
            Self::ReviewReplay => ActionBinding::for_tool::<InspectRunRequest>(
                iri("https://veoveo.ai/vocab/ReviewReplay"),
                vec![field("report", SelectionField::Revision)],
            ),
            Self::CompareFork => ActionBinding::for_tool::<nexus::compare::Request>(
                iri("https://veoveo.ai/vocab/CompareNexusFork"),
                vec![field("childReport", SelectionField::Revision)],
            ),
            Self::Continue => ActionBinding::for_tool::<RunCall>(
                iri("https://veoveo.ai/vocab/ContinueSimulation"),
                vec![
                    field("parentReport", SelectionField::Revision),
                    field("forkPoint", SelectionField::Point),
                ],
            ),
        }
        .expect("declared run action binding")
    }
    fn choice(self, selection: &ActionSelection) -> ActionChoice {
        ActionChoice {
            binding: self.binding(),
            selection: selection.clone(),
        }
    }
}
fn selected_run(selection: &ActionSelection) -> Option<(TaskId, ArtifactId)> {
    let StatusResource::Run(run) = StatusResource::parse(selection.subject.as_str()).ok()? else {
        return None;
    };
    if StatusResource::Run(run).to_uri().ok()?.as_str() != selection.subject.as_str() {
        return None;
    }
    Some((
        run,
        ArtifactId::parse(selection.revision.as_ref()?.as_str()).ok()?,
    ))
}
fn continuation_request(report: ArtifactId, selection: &ActionSelection) -> Option<RunCall> {
    Some(RunCall {
        scenario_url: None,
        parent_report: Some(report),
        fork_point: Some(selection.point.as_ref()?.as_str().to_owned()),
        fork_move: None,
        execution: RunExecution::default(),
    })
}
fn replay_available(app_origin: Option<&str>, report: ArtifactId) -> bool {
    crate::playback::canonical_nexus_uri(app_origin, report).is_some()
}
fn empty() -> ActionResults {
    ActionResults { choices: vec![] }
}

impl LiveRoutes {
    pub(crate) async fn actions(
        &self,
        selection: ActionSelection,
        hub: &url::Url,
        http: reqwest::Client,
        app_origin: Option<&str>,
        context: &RequestContext<RoleServer>,
    ) -> Result<ActionResults, ErrorData> {
        let Some((run, report)) = selected_run(&selection) else {
            return Ok(empty());
        };
        let retained = tokio::time::timeout(Duration::from_secs(30), async {
            let task = self.authorize_run(run, context).await.ok()?;
            self.retained_recording(task, Some(report), hub, http.clone(), context)
                .await
        })
        .await
        .ok()
        .flatten();
        let Some(retained) = retained else {
            return Ok(empty());
        };
        let identity = hub_identity(context)?;
        let caller = context.client()?;
        let artifacts = ArtifactClient::new(caller.clone(), http);
        if let Some(point) = &selection.point {
            let inspected = tokio::time::timeout(
                Duration::from_secs(20),
                crate::history::nexus::inspect(
                    retained.report.clone(),
                    Some(point.as_str().into()),
                    &artifacts,
                ),
            )
            .await;
            if !inspected
                .is_ok_and(|result| result.is_ok_and(|history| history.point == point.as_str()))
            {
                return Ok(empty());
            }
        }
        let can_review = replay_available(app_origin, report);
        // A slow optional operation cannot prevent the other from being checked.
        // These operations only read evidence or admit the actual default run
        // request. Neither launches a Task or opens a solver.
        let (comparison, continuation) = tokio::join!(
            async {
                retained.admitted.fork.is_some()
                    && tokio::time::timeout(
                        Duration::from_secs(20),
                        nexus::compare::compare(
                            nexus::compare::Request {
                                child_report: report,
                                tick: None,
                            },
                            &artifacts,
                        ),
                    )
                    .await
                    .is_ok_and(|result| result.is_ok())
            },
            async {
                if !identity.grants(&SimPermission::RunsRun.name()) {
                    return false;
                }
                let Some(request) = continuation_request(report, &selection) else {
                    return false;
                };
                tokio::time::timeout(
                    Duration::from_secs(20),
                    nexus::admit(hub.clone(), caller, request, |task| async move {
                        self.authorize_run(task, context).await.ok()
                    }),
                )
                .await
                .is_ok_and(|result| result.is_ok())
            }
        );
        // Fence an expired Task or changed publication candidate even if an
        // optional native check took its whole allowance.
        let current = tokio::time::timeout(Duration::from_secs(5), async {
            let task = self.authorize_run(run, context).await.ok()?;
            let (candidate, _) = self.terminal_report_candidate(&task, context).await.ok()?;
            (candidate == Some(report)).then_some(())
        })
        .await
        .ok()
        .flatten();
        if current.is_none() {
            return Ok(empty());
        }
        let mut choices = vec![];
        if can_review {
            choices.push(RunAction::ReviewReplay.choice(&selection));
        }
        if comparison {
            choices.push(RunAction::CompareFork.choice(&selection));
        }
        if continuation {
            choices.push(RunAction::Continue.choice(&selection));
        }
        Ok(ActionResults { choices })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veoveo_hub_sdk::ontology::NativeRevision;
    #[test]
    fn exact_selection_and_default_continuation_bind_existing_native_arguments() {
        let run = TaskId::new();
        let report = ArtifactId::new();
        let mut selection = ActionSelection {
            subject: StatusResource::Run(run).to_uri().unwrap(),
            revision: Some(NativeRevision::new(report.to_string()).unwrap()),
            point: None,
        };
        assert_eq!(selected_run(&selection), Some((run, report)));
        assert!(continuation_request(report, &selection).is_none());
        selection.point = Some(NativeRevision::new(format!("run-{}:0", "a".repeat(32))).unwrap());
        let request = continuation_request(report, &selection).unwrap();
        assert_eq!(request.execution, RunExecution::Background);
        assert!(nexus::compatible_fork_placement(
            0,
            RunExecution::Browser,
            request.execution
        ));
        assert!(!nexus::compatible_fork_placement(
            1,
            RunExecution::Browser,
            request.execution
        ));
        assert!(nexus::compatible_fork_placement(
            1,
            RunExecution::Background,
            request.execution
        ));
        assert!(request.scenario_url.is_none() && request.fork_move.is_none());
        assert_eq!(request.parent_report, Some(report));
        assert_eq!(
            request.fork_point.as_deref(),
            selection.point.as_ref().map(NativeRevision::as_str)
        );
        for action in [
            RunAction::ReviewReplay,
            RunAction::CompareFork,
            RunAction::Continue,
        ] {
            let choice = action.choice(&selection);
            assert_eq!(choice.selection, selection);
            assert_eq!(choice.binding, action.binding());
        }
        let missing = ActionSelection {
            revision: None,
            ..selection.clone()
        };
        assert!(selected_run(&missing).is_none());
        let foreign = ActionSelection {
            subject: StatusResource::Description(run).to_uri().unwrap(),
            ..selection
        };
        assert!(selected_run(&foreign).is_none());
        assert!(!replay_available(None, report));
        assert!(replay_available(Some("https://sim.example"), report));
    }
}
