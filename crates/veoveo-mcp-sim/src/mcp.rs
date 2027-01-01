//! One native SDK task route, declared once for dispatch and authorization.
pub(crate) mod app;
mod tasks;
use crate::api::{
    InspectAssetsRequest, InspectRunRequest, InspectScenarioRequest, InspectTimelineRequest,
    ListProjectsRequest, ListRunsRequest, RunCall, RunCompleted, SimPermission, SimProvider,
    SimScope,
};
use rmcp::{
    ErrorData, RoleServer,
    model::{ClientCapabilities, ServerCapabilities, ServerConfig},
    service::RequestContext,
};
use std::sync::{LazyLock, OnceLock};
pub use tasks::SimTasks;
use veoveo_hub_sdk::{
    PublicDeployment,
    apps::UiVisibility,
    calls::ToolCall as _,
    definition::Product,
    docs::ServerDocs,
    hosting::{DomainServer, RoutePolicy, Routes},
    registration::{
        AuthorizationDeclaration, RegistrationDeclaration, ServerEndpoint, ServerVersion,
    },
    server_contract::{McpServerContract, McpServerSetup},
    skills::ServerSkills,
};
use veoveo_types::ResourceScheme;

pub static REGISTRATION: OnceLock<RegistrationDeclaration> = OnceLock::new();
pub static AUTHORIZATION: LazyLock<AuthorizationDeclaration> = LazyLock::new(|| {
    let declaration = ROUTES.authorization();
    declaration
        .check(&crate::server(), &SimContract::scheme())
        .expect("simulation route authorization");
    declaration
});
static DOCUMENTS: LazyLock<ServerDocs> = LazyLock::new(|| veoveo_hub_sdk::server_docs!("sim"));
static SKILLS: LazyLock<ServerSkills> = LazyLock::new(|| veoveo_hub_sdk::server_skills!("sim"));
static SETUP: LazyLock<McpServerSetup<SimContract>> =
    LazyLock::new(|| McpServerSetup::new().expect("simulation MCP setup"));

const DELIVERY_GUIDE: &str = "skill://sim/run-delivery/SKILL.md";
#[cfg(test)]
const ISAAC_GUIDE: &str = "skill://sim/run-mission/SKILL.md";

#[derive(Clone)]
pub struct SimMcp {
    hub: url::Url,
    http: reqwest::Client,
    app_origin: Option<String>,
    browser_execution: bool,
    live: Option<crate::nexus::live::LiveRoutes>,
}
impl SimMcp {
    pub fn new(hub: url::Url, http: reqwest::Client) -> Self {
        Self {
            hub,
            http,
            app_origin: None,
            browser_execution: false,
            live: None,
        }
    }
    pub fn with_app_origin(mut self, origin: Option<String>) -> Self {
        self.app_origin = origin;
        self
    }
    pub(crate) fn with_browser_execution(mut self, available: bool) -> Self {
        self.browser_execution = available;
        self
    }
    pub(crate) fn with_live(mut self, live: crate::nexus::live::LiveRoutes) -> Self {
        self.live = Some(live);
        self
    }
    fn live(&self) -> Result<&crate::nexus::live::LiveRoutes, ErrorData> {
        self.live
            .as_ref()
            .ok_or_else(|| ErrorData::internal_error("live simulation is unavailable", None))
    }
    fn reader(
        &self,
        context: &RequestContext<RoleServer>,
    ) -> Result<crate::admission::Reader, ErrorData> {
        use veoveo_hub_sdk::hosting::ClientContext as _;
        Ok(crate::admission::Reader::new(
            self.hub.clone(),
            self.http.clone(),
            context.client()?,
        ))
    }
}
pub struct SimContract;

static ROUTES: LazyLock<Routes<SimMcp>> = LazyLock::new(|| {
    use veoveo_mcp_artifact::contract::ArtifactPermission;
    let routes = Routes::<SimMcp>::builder(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"))
        .app_origin(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"))
        .calls_hub()
        .uses(veoveo_mcp_thumb::contract::ThumbPermission::ThumbnailsRead.name())
        .uses(veoveo_mcp_usd::contract::UsdPermission::StagesRead.name())
        .uses(veoveo_mcp_repo::contract::RepoPermission::FilesRead.name())
        .uses(ArtifactPermission::ArtifactsRead.name())
        .uses(ArtifactPermission::ArtifactsWrite.name())
        .tool::<ListProjectsRequest, _, _>(
            "List active scenario providers, or browse a project's exact serving revision. Pass nextCursor unchanged as cursor with the same selection and limit. Refresh projects if the selection changes. Hub selects the branch. This does not start physics.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let reader = domain.reader(&context)?;
                let identity = veoveo_hub_sdk::hosting::hub_identity(&context)?;
                let caller = serde_json::to_string(&(
                    &identity.authority.tenant,
                    &identity.actor.id,
                    &identity.profile,
                    &identity.deployment,
                )).expect("serializable project caller");
                crate::projects::list(request, reader, &caller).await
            },
        )
        .tool::<InspectScenarioRequest, _, _>(
            "Inspect an exact pinned historical simulation definition with its verified selected models, arena and governing Rhai source. Use list_scenario_vehicles for a current scenario URL. Optional linked ancestry and previews require their own current grants.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let reader = domain.reader(&context)?;
                crate::projects::inspect(request, context, reader).await
            },
        )
        .tool::<ListRunsRequest, _, _>(
            "List a page of readable retained Sim reports. Use parentReport for derived runs. The model filter accepts exact URDF sources only. For Nexus vehicles, read sim://runs/{run}/evidence with each native taskId and check inputs.models. Filters reauthorize on every page. Follow nextCursor even on an empty page. A historical taskId identifies provenance only.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let reader = if request.model.is_some() { Some(domain.reader(&context)?) } else { None };
                crate::runs::list(request, context, reader).await
            },
        )
        .tool::<InspectRunRequest, _, _>(
            "Open a caller-readable retained Sim report, validate its producer and pinned replay contract, and inspect actual accepted observations and outcomes. Its canonical authenticated review opens before optional source previews; referenced outputs require their own access.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let identity = veoveo_hub_sdk::hosting::hub_identity(&context).ok();
                let mut report = crate::runs::inspect(request, context).await?;
                if let (Some(live), Some(identity)) = (domain.live.as_ref(), identity.as_ref()) {
                    report.task_input_reuse = live.task_input_reuse(identity, &report).await;
                }
                if report.pose_recording.is_some() {
                    report.review_uri = crate::playback::canonical_nexus_uri(domain.app_origin.as_deref(), report.report);
                } else if report.replay_arguments.is_some() {
                    report.review_uri = crate::playback::canonical_uri(domain.app_origin.as_deref(), report.report);
                }
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(report)
            },
        )
        .tool::<InspectAssetsRequest, _, _>(
            "Inspect authorized source links and previews for a report. Nexus returns the recorded scenario definition when the execution evidence matches. Read the run evidence resource for its individual models and world. A report alone grants no source access.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let report = request.report;
                let inspected = crate::runs::inspect(InspectRunRequest { report }, context.clone()).await?;
                if inspected.document["backend"] == "nexus" {
                    crate::history::trial_index(&inspected.document, request.trial.as_deref())?;
                    let evidence = async {
                        let run = veoveo_types::TaskId::parse(inspected.document["taskId"].as_str()?).ok()?;
                        domain.live.as_ref()?.read_evidence(run, &domain.hub, domain.http.clone(), &context).await.ok()
                    }.await;
                    return Ok(crate::assets::nexus_assets(&inspected, evidence.as_ref(), domain.app_origin.as_deref()));
                }
                let reader = domain.reader(&context)?;
                let mut result = crate::assets::inspect(inspected, request.trial.as_deref(), context, reader).await?;
                let query=result.trial.as_ref().map_or_else(String::new,|trial|format!("?trial={trial}"));
                result.review_uri=domain.app_origin.map(|origin| format!("{origin}/review/{report}{query}"));
                Ok::<_,veoveo_hub_sdk::hosting::ToolError>(result)
            },
        )
        .tool::<InspectTimelineRequest, _, _>(
            "Inspect the actual native Axionomy Timeline tree, exchanges and account changes from a report's independently caller-authorized semantic snapshot, verified against its recorded digest and point. Set includeEventOrigins to verify the origins of the selected world's Nexus observation events through the caller's retained fork chain. Use timelineUri to open the selected native point in Sim Runs.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move { crate::history::inspect(request, context, &domain.hub, domain.live.as_ref()).await },
        )
        .tool::<crate::api::metric::ResolveMetricRequest, _, _>(
            "Read an exact authorized OKF delivery Metric and validate its Ossie definition closure. Returns pinned source identities and the checked expression without reading a run.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move { crate::nexus::metric::resolve(request, context, &domain.hub).await },
        )
        .tool::<crate::api::metric::ComputeMetricRequest, _, _>(
            "Compute a pinned supported delivery Metric over caller-authorized native event origins. Returns a reproducible definition and evidence receipt for the selected report and point.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move { crate::nexus::metric::compute(request, context, &domain.hub, domain.live.as_ref()).await },
        )
        .ontology_metric::<crate::api::metric::ComputeMetricRequest, crate::api::metric::ResolveMetricRequest, InspectTimelineRequest>(
            crate::api::metric::DELIVERY_RUNTIME,
        )
        .task::<RunCall, _, _>(
            "Run a finite Bevy and Nexus world simulation as a Task. scenarioUrl selects an authorized HTTP(S) Rhai scenario. parentReport reruns its admitted inputs, and forkPoint selects an authorized native point for physical continuation. Omit scenarioUrl when reusing the source from your retained Task. The optional forkMove requires control permission. Reports are Artifact products. Use native Task methods for progress and cancellation.",
            RoutePolicy::permission(SimPermission::RunsRun).expect("simulation run permission"),
            |_, _, _: RequestContext<RoleServer>| async move {
                Err::<Product<RunCompleted>, _>(ErrorData::missing_required_client_capability(ClientCapabilities::builder().enable_tasks().build()).into())
            },
        )
        ;
    let routes = routes
        .singleton(
            crate::api::script::ReadScriptContext,
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Nexus scenario Rhai context")
                .reader(|_: SimMcp, _, _| async move {
                    crate::nexus::script::context().map_err(|_| {
                        ErrorData::internal_error("Rhai context is unavailable", None)
                    })
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::Private),
        )
        .tool::<crate::api::script::ValidateScript, _, _>(
            "Compile a Nexus scenario script and check its entry points without evaluating it. The bindings are at sim://rhai/scenario.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"),
            |_, request, _| async move { crate::nexus::script::validate(&request.0).map_err(|_|veoveo_hub_sdk::hosting::ToolError::Rejected("The scenario validator is unavailable.".into())) },
        )
        .publication(veoveo_mcp_ontology::contract::Okf::from_directory("examples/nexus-delivery/knowledge").expect("authored definitions"))
        .publication(crate::api::publication::Scenarios::entry("examples/nexus-delivery/delivery.rhai").expect("delivery scenario"))
        .publication(crate::api::publication::Scenarios::entry("examples/nexus-delivery/delivery-with-moves.rhai").expect("delivery variant"))
        .publication(crate::api::publication::Scenarios::from_directory("examples/nexus-station-inspection").expect("inspection examples"))
        .rhai::<RunCall, _, crate::api::script::ValidateScript>(crate::api::script::ReadScriptContext)
        .tool::<crate::api::vehicle::InspectVehicleRequest, _, _>(
            "Read the descriptor of a vehicle module the caller can access. This does not instantiate a vehicle or allocate a GPU world.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                use veoveo_hub_sdk::hosting::ClientContext as _;
                crate::nexus::inspect_model(domain.hub, context.client()?, &request.model_url)
                    .await.map_err(|error| ErrorData::invalid_params(error.to_string(), None).into())
            },
        )
        .tool::<crate::api::vehicle::ScenarioVehiclesRequest, _, _>(
            "List the models and effective numeric properties in an explicit caller-readable scenario, before starting physics. Read sim://rhai/scenario for its script context.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                use veoveo_hub_sdk::hosting::ClientContext as _;
                crate::nexus::list_models(domain.hub, context.client()?, &request.scenario_url)
                    .await.map_err(|error| ErrorData::invalid_params(error.to_string(), None).into())
            },
        );
    let routes = routes
        .template::<crate::api::live::ReadRunStatus, _, _>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned simulation run status")
                .reader(|domain: SimMcp, request: crate::api::live::ReadRunStatus, context| async move {
                    domain.live()?.read_status(request.run, domain.http.clone(), &context).await
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .ontology_shaped::<crate::api::live::ReadRunStatus, crate::api::live::ReadRunDescription, _, _>(
            crate::nexus::live::run_description_shape(),
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned simulation run description")
                .reader(|domain: SimMcp, request: crate::api::live::ReadRunDescription, context| async move {
                    domain.live()?.read_description(request.run,&domain.hub,domain.http.clone(), &context).await
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .template::<crate::api::evidence::ReadRunEvidence,_,_>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned retained simulation evidence")
                .reader(|domain:SimMcp,request:crate::api::evidence::ReadRunEvidence,context|async move{
                    domain.live()?.read_evidence(request.run,&domain.hub,domain.http.clone(),&context).await
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .ontology::<crate::api::evidence::ReadRunEvidence,crate::api::evidence::ReadEvidenceDescription,_,_>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned retained simulation evidence description")
                .reader(|domain:SimMcp,request:crate::api::evidence::ReadEvidenceDescription,context|async move{
                    let evidence=domain.live()?.read_evidence(request.run,&domain.hub,domain.http.clone(),&context).await?;
                    Ok(crate::nexus::evidence::evidence_description(&evidence))
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .template::<crate::api::evidence::ReadObservationEvidence,_,_>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned native observation receipt")
                .reader(|domain:SimMcp,request:crate::api::evidence::ReadObservationEvidence,context|async move{
                    domain.live()?.read_event(request.run,request.point,&domain.hub,domain.http.clone(),&context).await
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .ontology::<crate::api::evidence::ReadObservationEvidence,crate::api::evidence::ReadObservationDescription,_,_>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned native observation description")
                .reader(|domain:SimMcp,request:crate::api::evidence::ReadObservationDescription,context|async move{
                    let event=domain.live()?.read_event(request.run,request.point,&domain.hub,domain.http.clone(),&context).await?;
                    Ok(crate::nexus::evidence::event_description(&event))
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .template::<crate::api::live::ReadObservations, _, _>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Current simulation observations")
                .reader(|domain: SimMcp, request: crate::api::live::ReadObservations, context| async move {
                    domain.live()?.read(request.run, domain.http.clone(), &context).await
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .template::<crate::api::live::ReadVehicleVisual, _, _>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Admitted simulation link visual")
                .reader(|domain: SimMcp, request: crate::api::live::ReadVehicleVisual, context| async move {
                    domain.live()?.read_visual(domain.hub.clone(), request, &context).await
                })
                .policy(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"))
                .cache(veoveo_hub_sdk::hosting::ReadCache::NoStore),
        )
        .tool::<crate::api::live::RetryRunRetention, _, _>(
            "Retry publication of your stopped Nexus simulation report using its exact retained evidence. This does not start a run or change the original Task outcome.",
            RoutePolicy::permission(SimPermission::RunsRun).expect("simulation run permission"),
            |domain, request, context| async move {
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(domain.live()?.retry_retention(request, domain.http.clone(), &context).await?)
            },
        )
        .tool::<crate::api::live::RerouteVehicle, _, _>(
            "Ask a rover in your active simulation to drive to a new destination. Returns the measured tick that used the new route.",
            RoutePolicy::permission(SimPermission::RunsControl).expect("simulation control permission"),
            |domain, request, context| async move {
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(domain.live()?.reroute(request, &context).await?)
            },
        )
        .tool::<crate::nexus::economy::InspectMoves, _, _>(
            "Read the current native candidate set of your live child simulation.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"),
            |domain, request, context| async move {
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(domain.live()?.inspect_moves(request, &context).await?)
            },
        )
        .tool::<crate::nexus::economy::ApplyMove, _, _>(
            "Apply a still-offered native exchange to your active child at its selected point.",
            RoutePolicy::permission(SimPermission::RunsControl).expect("simulation control permission"),
            |domain, request, context| async move {
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(domain.live()?.apply_move(request, &context).await?)
            },
        )
        .tool::<crate::nexus::economy::InspectForkMoves, _, _>(
            "Read the authored native moves at a retained, authorized physical fork point.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"),
            |domain, request, context| async move {
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(domain.live()?.inspect_fork_moves(domain.hub.clone(), request, &context).await?)
            },
        )
        .tool::<crate::nexus::compare::Request, _, _>(
            "Compare the actual retained poses, observations and native points of a physical child and its bound parent at a shared tick.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"),
            |domain, request, context| async move {
                use veoveo_hub_sdk::hosting::ClientContext as _;
                let artifacts = veoveo_mcp_artifact::client::ArtifactClient::new(context.client()?, domain.http);
                crate::nexus::compare::compare(request, &artifacts).await
            },
        )
        .tool::<crate::nexus::family::Request, _, _>(
            "List your active Simulation Tasks that rerun or fork the selected caller-readable Nexus report.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"),
            |domain, request, context| async move {
                Ok::<_, veoveo_hub_sdk::hosting::ToolError>(domain.live()?.active_children(request, domain.http.clone(), &context).await?)
            },
        );
    let routes=routes
        .collection::<crate::api::evidence::RunRelationships,_,_>(
            "Read typed relationships of authorized retained run evidence and native observations.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation read permission"),
            |domain,selection,context|async move{
                crate::nexus::evidence::relationships(domain.live()?,selection.into_selection(),&domain.hub,domain.http.clone(),&context).await
            },
        )
        .ontology_relationships::<crate::api::evidence::RunRelationships>()
        .tool::<crate::api::actions::RunActions,_,_>("Read current eligible native operations for an exact run, retained report and optional selected point. No operation is invoked.",RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),|domain,request,context|async move{Ok::<_,veoveo_hub_sdk::hosting::ToolError>(domain.live()?.actions(request.0,&domain.hub,domain.http.clone(),domain.app_origin.as_deref(),&context).await?)})
        .ontology_actions::<crate::api::actions::RunActions>()
        .ontology_action::<crate::api::actions::RunActions,InspectRunRequest>(crate::nexus::actions::RunAction::ReviewReplay.binding())
        .ontology_action::<crate::api::actions::RunActions,crate::nexus::compare::Request>(crate::nexus::actions::RunAction::CompareFork.binding())
        .ontology_action::<crate::api::actions::RunActions,RunCall>(crate::nexus::actions::RunAction::Continue.binding());
    app::register(routes)
        .app_tools(
            &app::uri(),
            &[
                ListRunsRequest::TOOL,
                ListProjectsRequest::TOOL,
                InspectScenarioRequest::TOOL,
                InspectRunRequest::TOOL,
                InspectTimelineRequest::TOOL,
                InspectAssetsRequest::TOOL,
                RunCall::TOOL,
                crate::api::vehicle::ScenarioVehiclesRequest::TOOL,
                crate::api::live::RetryRunRetention::TOOL,
                crate::nexus::economy::InspectMoves::TOOL,
                crate::nexus::economy::ApplyMove::TOOL,
                crate::nexus::economy::InspectForkMoves::TOOL,
                crate::nexus::compare::Request::TOOL,
                crate::nexus::family::Request::TOOL,
            ],
            &[UiVisibility::Model, UiVisibility::App],
        )
        .build()
});

impl DomainServer for SimMcp {
    type Contract = SimContract;
    fn setup() -> &'static McpServerSetup<SimContract> {
        &SETUP
    }
    fn routes() -> &'static Routes<Self> {
        &ROUTES
    }
}

impl McpServerContract for SimContract {
    type Scope = SimScope;
    type Server = SimMcp;
    type Provider = SimProvider;
    fn scheme() -> ResourceScheme {
        ResourceScheme::parse("sim").expect("simulation scheme")
    }
    fn scopes() -> &'static [SimScope] {
        <SimScope as veoveo_types::Vocabulary>::ALL
    }
    fn documents() -> &'static ServerDocs {
        &DOCUMENTS
    }
    fn skills() -> &'static ServerSkills {
        &SKILLS
    }
    fn server_config() -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_completions();
        let capabilities = capabilities.enable_resources_subscribe();
        let mut capabilities = capabilities.build();
        veoveo_hub_sdk::apps::extend_capabilities(&mut capabilities);
        capabilities.extensions.get_or_insert_default().insert(
            rmcp::model::TASKS_EXTENSION_ID.to_owned(),
            rmcp::model::JsonObject::new(),
        );
        if let Some(registration) = REGISTRATION.get() {
            veoveo_hub_sdk::registration::mcp::advertise(
                &mut capabilities,
                registration,
                &AUTHORIZATION,
            );
        }
        let mut config = ServerConfig::default();
        config.capabilities = capabilities;
        config.server_info = rmcp::model::Implementation::new("sim", env!("CARGO_PKG_VERSION"));
        let instructions = format!(
            "Runs finite Bevy and Nexus world simulations as sim__run Tasks with scenarioUrl. Read sim://rhai/scenario for Rhai bindings and use sim__list_scenario_vehicles to inspect a scenario. Use skills/list for guidance and skill://sim/field-navigation/SKILL.md for rover controls. Read {DELIVERY_GUIDE} for measured replay, native TimelineTree, reruns, forks, live moves and pinned delivery metrics. Use sim__resolve_metric and sim__compute_metric with exact Lore definitions."
        );
        config.instructions = Some(instructions);
        config
    }
}

pub fn force_setup() {
    LazyLock::force(&SETUP);
}

pub fn registration(
    deployment: &PublicDeployment,
    deployment_id: veoveo_hub_sdk::DeploymentId,
) -> anyhow::Result<RegistrationDeclaration> {
    let endpoint = deployment.server(crate::server().as_str())?;
    Ok(RegistrationDeclaration {
        deployment: deployment_id,
        slug: crate::server(),
        uri_scheme: SimContract::scheme(),
        version: ServerVersion::new(env!("CARGO_PKG_VERSION"))?,
        endpoint: ServerEndpoint::new(url::Url::parse(&format!("{}/mcp", endpoint.public_url()))?)?,
        surfaces: SimMcp::routes().surfaces(),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        DELIVERY_GUIDE, ISAAC_GUIDE, McpServerContract, SimContract, SimMcp, SimPermission,
    };
    use serde_json::json;
    use veoveo_hub_sdk::hosting::{
        Hosted,
        testing::{self, TestHub},
    };

    fn hosted_sim() -> TestHub {
        veoveo_hub_sdk::tls::install().unwrap();
        TestHub::new(
            testing::for_domain::<SimMcp>()
                .handler(|| {
                    Hosted::new(SimMcp::new(
                        "http://unused.invalid".parse().unwrap(),
                        reqwest::Client::new(),
                    ))
                })
                .build(),
        )
    }

    #[test]
    fn task_contract_and_authorization_admit() {
        super::force_setup();
        assert!(super::AUTHORIZATION.calls_hub);
    }

    #[test]
    fn nexus_instructions_name_the_task_and_discovery_routes() {
        let instructions = SimContract::server_config().instructions.unwrap();
        for route in [
            "sim__run",
            "scenarioUrl",
            "sim://rhai/scenario",
            "sim__list_scenario_vehicles",
            "skills/list",
            DELIVERY_GUIDE,
        ] {
            assert!(instructions.contains(route), "missing {route}");
        }
        assert!(!instructions.contains(ISAAC_GUIDE));
    }

    #[test]
    fn publishing_scenario_files_does_not_make_a_rhai_host() {
        use super::{
            DomainServer, McpServerSetup, RoutePolicy, Routes, ServerConfig, ServerDocs,
            SimProvider, SimScope,
        };
        use crate::api::publication::Scenarios;
        use std::sync::LazyLock;

        #[derive(Clone)]
        struct Files;
        impl McpServerContract for Files {
            type Scope = SimScope;
            type Server = Self;
            type Provider = SimProvider;
            fn scheme() -> veoveo_types::ResourceScheme {
                SimContract::scheme()
            }
            fn scopes() -> &'static [SimScope] {
                SimContract::scopes()
            }
            fn documents() -> &'static ServerDocs {
                SimContract::documents()
            }
            fn server_config() -> ServerConfig {
                let mut config = ServerConfig::default();
                config.server_info = rmcp::model::Implementation::new("sim", "1");
                config
            }
        }
        impl DomainServer for Files {
            type Contract = Self;
            fn setup() -> &'static McpServerSetup<Self> {
                static SETUP: LazyLock<McpServerSetup<Files>> =
                    LazyLock::new(|| McpServerSetup::new().unwrap());
                &SETUP
            }
            fn routes() -> &'static Routes<Self> {
                static ROUTES: LazyLock<Routes<Files>> = LazyLock::new(|| {
                    Routes::builder(RoutePolicy::Authenticated)
                        .publication(Scenarios::from_directory("lab/runs").unwrap())
                        .publication(Scenarios::entry("examples/sample.rhai").unwrap())
                        .build()
                });
                &ROUTES
            }
        }
        let publishes_rhai = |config: &ServerConfig| {
            config
                .capabilities
                .extensions
                .as_ref()
                .is_some_and(|extensions| {
                    extensions.contains_key(veoveo_hub_sdk::rhai::EXTENSION_ID)
                })
        };
        let files = Files::setup();
        for source in ["lab/runs", "examples/sample.rhai"] {
            let uri = format!("sim://simulation-scenarios/{source}");
            assert!(
                files
                    .resources()
                    .iter()
                    .any(|r| r.address().as_str() == uri)
            );
        }
        assert!(!publishes_rhai(files.server_config()));
        assert!(publishes_rhai(SimMcp::setup().server_config()));
    }

    #[tokio::test]
    async fn projects_use_only_the_applied_scenario_source_and_recheck_after_the_tree_read() {
        use axum::{
            Json, Router,
            extract::{Path, State},
            routing::get,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicU8, Ordering},
        };
        use veoveo_hub_sdk::hosting::testing::TestMesh;

        const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const BOTH_BRANCHES: u8 = 4;
        const SECOND: &str = "019a5b30-0000-7000-8000-000000000002";
        type Mode = Arc<AtomicU8>;
        async fn tree(
            State(mode): State<Mode>,
            Path((id, selector)): Path<(String, String)>,
        ) -> impl axum::response::IntoResponse {
            assert_eq!(id, ID);
            assert_eq!(selector, format!("@{}", "b".repeat(64)));
            let state = mode.load(Ordering::SeqCst);
            if state == 1 {
                mode.store(2, Ordering::SeqCst);
            }
            (
                [(
                    "lore-revision",
                    if state == 3 { "c" } else { "b" }.repeat(64),
                )],
                Json(
                    json!({"entries":[{"path":"experiments/motion.rhai","type":"file"},{"path":"lab/benchmarks/b.rhai","type":"file"},{"path":"scenarios/other.rhai","type":"file"}]}),
                ),
            )
        }
        veoveo_hub_sdk::tls::install().unwrap();
        let mode = Mode::default();
        let mut mesh = TestMesh::bind().await;
        let base = mesh.base().clone();
        let calls = mesh.register(super::AUTHORIZATION.clone());
        let catalog = mode.clone();
        mesh.resource_catalog(move |_| {
            if catalog.load(Ordering::SeqCst) == 2 {
                return vec![];
            }
            let mut entries: Vec<_> = ["experiments", "lab/benchmarks"]
                .into_iter()
                .map(|root| {
                    serde_json::from_value(json!({
              "uri":format!("lab://simulation-scenarios/{root}"),"name":"Lab","_meta":{
              "ai.veoveo/sim":{"revision":1,"profile":"simulation-scenarios","root":root},
              "ai.veoveo/source":{"repository":ID,"server":"lab","branch":"experiment",
              "deployment":"019a5b30-0000-7000-8000-000000000001","revision":"b".repeat(64)}}}))
                    .unwrap()
                })
                .collect();
            if catalog.load(Ordering::SeqCst) == BOTH_BRANCHES {
                entries.push(serde_json::from_value(json!({
                    "uri":"lab://simulation-scenarios/scenarios","name":"Lab","_meta":{
                        "ai.veoveo/sim":{"revision":1,"profile":"simulation-scenarios","root":"scenarios"},
                        "ai.veoveo/source":{"repository":ID,"server":"lab","branch":"alternative",
                            "deployment":SECOND,"revision":"b".repeat(64)}
                    }
                })).unwrap());
            }
            entries
        });
        mesh.hub_route(
            Router::new()
                .route("/lore/repositories/{repository}/tree/{selector}", get(tree))
                .with_state(mode.clone()),
        );
        mesh.serve(
            testing::for_domain::<SimMcp>()
                .calls(calls)
                .handler(move || Hosted::new(SimMcp::new(base.clone(), reqwest::Client::new())))
                .build(),
        );
        let caller = mesh.granting([SimPermission::RunsRead.name()]).start();
        let listed = caller.call("sim", "list_projects", json!({})).await;
        let item = &listed["result"]["structuredContent"]["repositories"][0];
        assert_eq!(item["activeBranch"], "experiment", "{listed}");
        let selected = caller
            .call("sim", "list_projects", json!({"repository":ID}))
            .await;
        let result = &selected["result"]["structuredContent"];
        assert_eq!(&result["selected"], item, "{selected}");
        assert_eq!(
            result["scenarios"],
            json!(["experiments/motion.rhai", "lab/benchmarks/b.rhai"])
        );
        let ask = |cursor: serde_json::Value| {
            json!({
                "repository":ID,"deployment":item["deployment"],"revision":item["revision"],
                "limit":1,"cursor":cursor
            })
        };
        let first = caller
            .call("sim", "list_projects", ask(serde_json::Value::Null))
            .await;
        let page = &first["result"]["structuredContent"];
        assert_eq!(page["scenarios"], json!(["experiments/motion.rhai"]));
        assert!(page["nextCursor"].is_string());
        let next = ask(page["nextCursor"].clone());
        let last = caller.call("sim", "list_projects", next.clone()).await;
        let end = &last["result"]["structuredContent"];
        assert_eq!(end["scenarios"], json!(["lab/benchmarks/b.rhai"]));
        assert!(end["nextCursor"].is_null());

        mode.store(BOTH_BRANCHES, Ordering::SeqCst);
        let both = caller.call("sim", "list_projects", json!({})).await;
        let projects = &both["result"]["structuredContent"];
        assert_eq!(projects["repositories"].as_array().unwrap().len(), 2);
        assert_ne!(projects["incomplete"], true);
        for selection in [
            json!({"repository":ID}),
            json!({"repository":ID,"revision":item["revision"]}),
        ] {
            let refused = caller.call("sim", "list_projects", selection).await;
            assert!(
                refused["result"]["isError"] == true || refused["error"].is_object(),
                "{refused}"
            );
        }
        let selected = caller.call("sim", "list_projects", next.clone()).await;
        assert_eq!(selected["result"]["structuredContent"], *end);
        let mut other = next.clone();
        other["deployment"] = json!(SECOND);
        let stale = caller.call("sim", "list_projects", other.clone()).await;
        assert!(
            stale["result"]["isError"] == true || stale["error"].is_object(),
            "{stale}"
        );
        other["cursor"] = json!(null);
        let fresh = caller.call("sim", "list_projects", other).await;
        let result = &fresh["result"]["structuredContent"];
        assert_eq!(result["selected"]["activeBranch"], "alternative");
        assert_eq!(result["scenarios"], json!(["scenarios/other.rhai"]));

        for state in [1, 2, 3] {
            mode.store(state, Ordering::SeqCst);
            let stale = caller.call("sim", "list_projects", next.clone()).await;
            assert!(stale["result"]["isError"] == true || stale["error"].is_object());
            assert!(!stale.to_string().contains("benchmarks/b.rhai"));
            let refused = caller
                .call("sim", "list_projects", json!({"repository":ID}))
                .await;
            assert!(
                refused["result"]["isError"] == true || refused["error"].is_object(),
                "{refused}"
            );
            assert!(!refused.to_string().contains("motion.rhai"));
        }
    }

    #[tokio::test]
    async fn simulation_guides_are_listed_and_read_through_mcp() {
        use rmcp::model::{GetSkillResult, SkillResources, SubscriptionsListenRequestParams};
        use veoveo_hub_sdk::hosting::testing::TestMesh;

        veoveo_hub_sdk::tls::install().unwrap();
        let mut mesh = TestMesh::bind().await;
        let base = mesh.base().clone();
        let calls = mesh.register(super::AUTHORIZATION.clone());
        // No Lore endpoint is mounted. Discovery must work with the selected MCP alone.
        mesh.serve(
            testing::for_domain::<SimMcp>()
                .calls(calls)
                .handler(move || Hosted::new(SimMcp::new(base.clone(), reqwest::Client::new())))
                .build(),
        );
        let caller = mesh.granting([SimPermission::RunsRead.name()]).start();
        let listed = caller.request("sim", "skills/list", json!({})).await;
        let skills = listed["result"]["skills"]
            .as_array()
            .unwrap_or_else(|| panic!("guide discovery failed: {listed}"));
        let model = include_str!("../../../examples/nexus-delivery/model.json");
        let mut descriptor: serde_json::Value = serde_json::from_str(model).unwrap();
        let vehicle: crate::api::vehicle::ModelDescriptor =
            serde_json::from_value(descriptor.clone()).unwrap();
        assert_eq!(vehicle.skills.len(), 1);
        let guide = vehicle.skills[0].as_str();
        assert!(skills.iter().any(|skill| skill["uri"] == guide));
        let nested = caller
            .request(
                "sim",
                "resources/read",
                json!({
                    "uri": "skill://sim/field-navigation/references/route.md"
                }),
            )
            .await;
        assert_eq!(
            nested["result"]["contents"][0]["text"],
            include_str!("../skills/field-navigation/references/route.md")
        );
        descriptor["skills"] = json!([{"path":"field-navigation/SKILL.md"}]);
        assert!(
            serde_json::from_value::<crate::api::vehicle::ModelDescriptor>(descriptor).is_err()
        );
        let uri = DELIVERY_GUIDE;
        let source = include_str!("../skills/run-delivery/SKILL.md");
        let entry = skills.iter().find(|skill| skill["uri"] == uri).unwrap();
        let got = caller
            .request("sim", "skills/get", json!({ "uri": uri }))
            .await;
        assert_eq!(&got["result"]["skill"], entry);
        let manifest: GetSkillResult = serde_json::from_value(got["result"].clone()).unwrap();
        let SkillResources::Files(files) = manifest.skill.resources else {
            panic!("expected a complete embedded manifest");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].uri, uri);

        let read = caller
            .request("sim", "resources/read", json!({ "uri": uri }))
            .await;
        let file = &read["result"]["contents"][0];
        assert_eq!(file["mimeType"], "text/markdown");
        let text = file["text"].as_str().unwrap();
        files[0].verify(text.as_bytes()).unwrap();
        assert_eq!(text, source);

        assert!(!skills.iter().any(|skill| skill["uri"] == ISAAC_GUIDE));
        for method in ["skills/get", "resources/read"] {
            let refused = caller
                .request("sim", method, json!({ "uri": ISAAC_GUIDE }))
                .await;
            assert!(refused["error"].is_object(), "{refused}");
        }

        let delivery = include_str!("../skills/run-delivery/SKILL.md");
        for expected in [
            "scenarioUrl",
            "subscriptions/listen",
            "notifications/resources/updated",
            "result.structuredContent.metadata.poseRecording",
            "--task <hub-task-handle>",
            "TimelineTree",
            "sim__apply_move",
            "effectiveTick",
        ] {
            assert!(delivery.contains(expected), "missing {expected}");
        }
        let guidance = delivery
            .replace('`', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        assert!(guidance.contains("repository, deployment and revision together"));
        for expected in [
            "URDF",
            "document.taskId",
            "sim://runs/{run}/evidence",
            "inputs.models",
            "input.source.contributor",
            "input.sha256",
        ] {
            assert!(guidance.contains(expected), "missing {expected}");
        }
        assert!(
            guidance.contains("nextCursor unchanged as cursor with the same selection and limit")
        );
        assert!(!delivery.contains("Supply only `repository`"));
        assert!(!delivery.contains("resources/subscribe"));
        assert!(!delivery.contains("tasks/result"));
        let filter = r#"{"notifications":{"resourceSubscriptions":["<observation-uri>"]}}"#;
        assert!(delivery.contains(filter));
        let request: SubscriptionsListenRequestParams = serde_json::from_str(filter).unwrap();
        assert_eq!(
            request.notifications.resource_subscriptions.unwrap(),
            ["<observation-uri>"]
        );
    }

    #[tokio::test]
    async fn run_advertises_the_scenario_context_only_with_both_permissions() {
        let resource = "sim://rhai/scenario";
        for (permissions, sees_run, reads_context) in [
            (
                vec![SimPermission::RunsRead, SimPermission::RunsRun],
                true,
                true,
            ),
            (vec![SimPermission::RunsRun], true, false),
            (vec![SimPermission::RunsRead], false, true),
        ] {
            let caller =
                hosted_sim().granting(permissions.into_iter().map(|permission| permission.name()));
            let listed = caller.rpc("tools/list", json!({})).await;
            let tools = listed["result"]["tools"].as_array().unwrap();
            for (name, expected_fields) in [
                ("resolve_metric", vec!["definition"]),
                ("compute_metric", vec!["definition", "point", "report"]),
            ] {
                let tool = tools.iter().find(|tool| tool["name"] == name);
                assert_eq!(tool.is_some(), reads_context);
                if let Some(tool) = tool {
                    let schema = &tool["inputSchema"];
                    assert_eq!(schema["additionalProperties"], false);
                    assert_eq!(
                        schema["properties"]
                            .as_object()
                            .unwrap()
                            .keys()
                            .map(String::as_str)
                            .collect::<std::collections::BTreeSet<_>>(),
                        expected_fields.into_iter().collect()
                    );
                }
            }
            if reads_context {
                let marker = veoveo_hub_sdk::testing::ontology_metric(
                    &caller,
                    "compute_metric",
                    crate::api::metric::DELIVERY_RUNTIME,
                )
                .await;
                assert_eq!(marker.definition_tool.as_str(), "resolve_metric");
                assert_eq!(marker.evidence_tool.as_str(), "inspect_timeline");
            }
            let run = tools.iter().find(|tool| tool["name"] == "run");
            assert_eq!(run.is_some(), sees_run);
            if let Some(run) = run {
                let schema = &run["inputSchema"];
                assert_eq!(schema["additionalProperties"], false);
                let fields = schema["properties"].as_object().unwrap();
                assert_eq!(
                    fields
                        .keys()
                        .map(String::as_str)
                        .collect::<std::collections::BTreeSet<_>>(),
                    [
                        "scenarioUrl",
                        "parentReport",
                        "forkPoint",
                        "forkMove",
                        "execution"
                    ]
                    .into_iter()
                    .collect()
                );
            }

            assert_eq!(
                run.and_then(|tool| tool["_meta"]["ai.veoveo/rhai"]["resourceUri"].as_str()),
                (sees_run && reads_context).then_some(resource)
            );
            assert_eq!(
                run.and_then(|tool| tool["_meta"]["ai.veoveo/rhai"]["validationTool"].as_str()),
                (sees_run && reads_context).then_some("validate_scenario_script")
            );
            assert_eq!(
                tools
                    .iter()
                    .any(|tool| tool["name"] == "validate_scenario_script"),
                reads_context
            );
            let vehicles = tools
                .iter()
                .find(|tool| tool["name"] == "list_scenario_vehicles");
            assert_eq!(
                vehicles.map(|tool| &tool["_meta"]["ui"]),
                reads_context
                    .then(|| json!({
                        "resourceUri": super::app::URI,
                        "visibility": ["model", "app"]
                    }))
                    .as_ref(),
            );
            let read = caller
                .rpc("resources/read", json!({ "uri": resource }))
                .await;
            assert_eq!(read["result"].is_object(), reads_context, "{read}");
            let validation = caller.rpc("tools/call", json!({
                "name": "validate_scenario_script",
                "arguments": {"script": "fn scenario() { #{} } fn qualifies(d, s, n) { false }"}
            })).await;
            assert_eq!(
                validation["result"]["structuredContent"]["valid"] == true,
                reads_context
            );
        }
    }

    #[tokio::test]
    async fn run_description_templates_require_the_native_run_read_permission() {
        use crate::api::live::{ReadRunDescription, ReadRunStatus};
        use veoveo_hub_sdk::{
            calls::ResourceRead as _, definition::TemplateRead as _, ontology::OntologyMarker,
        };
        use veoveo_types::ResourceTemplateUri;

        let run = veoveo_types::TaskId::new();
        for (permission, visible) in [
            (SimPermission::RunsRead, true),
            (SimPermission::RunsRun, false),
        ] {
            let caller = hosted_sim().granting([permission.name()]);
            let discovery = caller.rpc("server/discover", json!({})).await;
            assert_eq!(
                discovery["result"]["capabilities"]["extensions"]["ai.veoveo/ontology"],
                json!({"revision":1,"roles":["definitions","description","metric","relationships","actions"]})
            );
            let listed = caller.rpc("resources/templates/list", json!({})).await;
            let templates = listed["result"]["resourceTemplates"].as_array().unwrap();
            let record = templates
                .iter()
                .find(|entry| entry["uriTemplate"] == "sim://runs/{run}");
            let description = templates
                .iter()
                .find(|entry| entry["uriTemplate"] == "sim://runs/{run}/description");
            assert_eq!(record.is_some(), visible);
            assert_eq!(description.is_some(), visible);
            if let Some(record) = record {
                assert_eq!(
                    record["_meta"]["ai.veoveo/ontology"],
                    json!({
                        "revision":1,"descriptionTemplate":"sim://runs/{run}/description",
                        "bindings":{"run":"run"},
                        "shape":{
                            "@type":["http://www.w3.org/ns/shacl#NodeShape"],
                            "http://www.w3.org/ns/shacl#targetClass":[{
                                "@id":"https://veoveo.ai/vocab/SimulationRun"
                            }],
                            "http://www.w3.org/ns/shacl#property":[{
                                "http://www.w3.org/ns/shacl#path":[{
                                    "http://www.w3.org/ns/shacl#inversePath":[{
                                        "@id":"http://www.w3.org/ns/prov#wasGeneratedBy"
                                    }]
                                }],
                                "http://www.w3.org/ns/shacl#class":[{
                                    "@id":"https://veoveo.ai/vocab/PoseRecording"
                                }]
                            }]
                        }
                    })
                );
                let description = description.unwrap();
                assert_eq!(description["mimeType"], "application/ld+json");
                assert!(description["_meta"]["ai.veoveo/ontology"].is_null());
                let marker: OntologyMarker =
                    serde_json::from_value(record["_meta"]["ai.veoveo/ontology"].clone()).unwrap();
                let template = ResourceTemplateUri::new(ReadRunStatus::TEMPLATE).unwrap();
                let record_uri = ReadRunStatus { run }.uri().unwrap();
                let description_uri = ReadRunDescription { run }.uri().unwrap();
                assert_eq!(
                    marker.description_uri(&template, &record_uri).unwrap(),
                    description_uri
                );
                assert_eq!(
                    marker.record_uri(&template, &description_uri).unwrap(),
                    record_uri
                );
            }
            let shaped = templates
                .iter()
                .filter(|entry| !entry["_meta"]["ai.veoveo/ontology"]["shape"].is_null())
                .map(|entry| entry["uriTemplate"].as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                shaped,
                if visible {
                    vec!["sim://runs/{run}"]
                } else {
                    vec![]
                }
            );
            let denied = caller
                .rpc(
                    "resources/read",
                    json!({"uri":format!("sim://runs/{run}/description")}),
                )
                .await;
            // This hosted fixture has no native Task runtime. It must never publish
            // a run node from the address alone, even with the route permission.
            assert!(denied["error"].is_object(), "{denied}");
            if !visible {
                assert!(
                    denied["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("sim.runs.read"),
                    "{denied}"
                );
            }
        }
    }

    #[tokio::test]
    async fn evidence_and_actions_disclose_only_current_native_routes() {
        use crate::api::evidence::EvidenceResource;
        use veoveo_hub_sdk::ontology::OntologyActionsLink;
        use veoveo_types::ResourceAddress as _;
        let run = veoveo_types::TaskId::new();
        let report = veoveo_mcp_artifact::contract::ArtifactId::new();
        let point = format!("run-{}:1", "ab".repeat(16));
        for (read, write) in [(false, true), (true, false), (true, true)] {
            let grants = [
                (read, SimPermission::RunsRead),
                (write, SimPermission::RunsRun),
            ]
            .into_iter()
            .filter(|(granted, _)| *granted)
            .map(|(_, permission)| permission.name())
            .collect::<Vec<_>>();
            let caller = hosted_sim().granting(grants);
            let result = caller.rpc("resources/templates/list", json!({})).await;
            let templates = result["result"]["resourceTemplates"].as_array().unwrap();
            for (source, description, bindings) in [
                (
                    "sim://runs/{run}/evidence",
                    "sim://runs/{run}/evidence/description",
                    json!({"run":"run"}),
                ),
                (
                    "sim://runs/{run}/events/{+point}",
                    "sim://descriptions/runs/{run}/events/{+point}",
                    json!({"run":"run","point":"point"}),
                ),
            ] {
                let record = templates
                    .iter()
                    .find(|entry| entry["uriTemplate"] == source);
                let desc = templates
                    .iter()
                    .find(|entry| entry["uriTemplate"] == description);
                assert_eq!(record.is_some(), read);
                assert_eq!(desc.is_some(), read);
                if let Some(record) = record {
                    assert_eq!(
                        record["_meta"]["ai.veoveo/ontology"],
                        json!({"revision":1,"descriptionTemplate":description,"bindings":bindings})
                    );
                    let desc = desc.unwrap();
                    assert_eq!(desc["mimeType"], "application/ld+json");
                    assert!(desc["_meta"]["ai.veoveo/ontology"].is_null());
                }
            }
            let tools = caller.rpc("tools/list", json!({})).await;
            let tools = tools["result"]["tools"].as_array().unwrap();
            let runs = tools.iter().find(|tool| tool["name"] == "list_runs");
            assert_eq!(runs.is_some(), read);
            if let Some(runs) = runs {
                let description = runs["description"].as_str().unwrap();
                assert!(description.contains("URDF"));
                assert!(description.contains("sim://runs/{run}/evidence"));
            }
            let actions = tools.iter().find(|tool| tool["name"] == "run_actions");
            assert_eq!(actions.is_some(), read);
            if let Some(actions) = actions {
                let marker: OntologyActionsLink =
                    serde_json::from_value(actions["_meta"]["ai.veoveo/ontology"].clone()).unwrap();
                assert_eq!(marker.bindings.len(), if write { 3 } else { 2 });
                assert_eq!(
                    marker
                        .bindings
                        .iter()
                        .any(|binding| binding.target_tool.as_str() == "run"),
                    write
                );
            }
            assert_eq!(
                tools.iter().any(|tool| tool["name"] == "run_relationships"),
                read
            );
            for uri in [
                EvidenceResource::Evidence(run),
                EvidenceResource::Event {
                    run,
                    point: point.clone(),
                },
            ] {
                let result = caller
                    .rpc("resources/read", json!({"uri":uri.to_uri().unwrap()}))
                    .await;
                assert!(result["error"].is_object());
            }
            let result=caller.rpc("tools/call",json!({"name":"run_actions","arguments":{"subject":format!("sim://runs/{run}"),"revision":report,"point":point}})).await;
            assert!(result["error"].is_object() || result["result"]["isError"] == true);
        }
    }

    fn observation_point() -> String {
        // The synthetic store point uses precisely the same native formatter
        // as the retained observation reader; no URI spelling is invented.
        axionomy_studio_api::PointId::from(axionomy_store::Point {
            run: "run-00000000000000000000000000000001".parse().unwrap(),
            step: 1,
        })
        .to_string()
    }

    #[tokio::test]
    async fn observation_ontology_marker_round_trips_typed_native_point() {
        use crate::api::evidence::{
            EvidenceResource, ReadObservationDescription, ReadObservationEvidence,
        };
        use veoveo_hub_sdk::{
            calls::ResourceRead as _, definition::TemplateRead as _, ontology::OntologyMarker,
        };
        use veoveo_types::{ResourceAddress, ResourceTemplateUri};

        let run = veoveo_types::TaskId::new();
        let point = observation_point();
        let record = ReadObservationEvidence {
            run,
            point: point.clone(),
        };
        let description = ReadObservationDescription {
            run,
            point: point.clone(),
        };
        let record_uri = record.uri().unwrap();
        let description_uri = description.uri().unwrap();
        let record_template = ResourceTemplateUri::new(ReadObservationEvidence::TEMPLATE).unwrap();
        let description_template =
            ResourceTemplateUri::new(ReadObservationDescription::TEMPLATE).unwrap();
        let caller = hosted_sim().granting([SimPermission::RunsRead.name()]);
        let listed = caller.rpc("resources/templates/list", json!({})).await;
        let templates = listed["result"]["resourceTemplates"].as_array().unwrap();
        let declared = templates
            .iter()
            .find(|entry| entry["uriTemplate"] == record_template.as_str())
            .unwrap();
        let paired = templates
            .iter()
            .find(|entry| entry["uriTemplate"] == description_template.as_str())
            .unwrap();
        assert_eq!(paired["mimeType"], "application/ld+json");
        let marker: OntologyMarker =
            serde_json::from_value(declared["_meta"]["ai.veoveo/ontology"].clone()).unwrap();
        marker.validate(&record_template).unwrap();

        // Exercise both real advertised pair directions and the ordinary
        // RFC6570 expander, with the native PointId as the decoded value.
        let values = std::collections::BTreeMap::from([
            ("run".to_owned(), run.to_string()),
            ("point".to_owned(), point.clone()),
        ]);
        let expanded_record = record_template.expand_scalars(&values).unwrap();
        let expanded_description = description_template.expand_scalars(&values).unwrap();
        let forward = marker.description_uri(&record_template, &record_uri);
        let reverse = marker.record_uri(&record_template, &description_uri);
        let admitted_record = <EvidenceResource as ResourceAddress>::parse(&expanded_record)
            .ok()
            .and_then(|address| ReadObservationEvidence::from_address(&address));
        let admitted_description =
            <EvidenceResource as ResourceAddress>::parse(&expanded_description)
                .ok()
                .and_then(|address| ReadObservationDescription::from_address(&address));
        assert!(
            expanded_record == record_uri
                && expanded_description == description_uri
                && forward.as_ref().ok() == Some(&description_uri)
                && reverse.as_ref().ok() == Some(&record_uri)
                && admitted_record
                    .as_ref()
                    .is_some_and(|read| read.run == run && read.point == point)
                && admitted_description
                    .as_ref()
                    .is_some_and(|read| read.run == run && read.point == point),
            "typed record={record_uri}; RFC6570 record={expanded_record}; typed description={description_uri}; RFC6570 description={expanded_description}; forward={forward:?}; reverse={reverse:?}; record parsed={admitted_record:?}; description parsed={admitted_description:?}"
        );
    }

    #[tokio::test]
    async fn observation_description_and_record_reach_same_strict_native_dispatch() {
        use crate::api::evidence::{ReadObservationDescription, ReadObservationEvidence};
        use veoveo_hub_sdk::calls::ResourceRead as _;

        let run = veoveo_types::TaskId::new();
        let point = observation_point();
        let record = ReadObservationEvidence {
            run,
            point: point.clone(),
        }
        .uri()
        .unwrap();
        let description = ReadObservationDescription {
            run,
            point: point.clone(),
        }
        .uri()
        .unwrap();
        let caller = hosted_sim().granting([SimPermission::RunsRead.name()]);
        // The actual hosted Sim fixture deliberately lacks a live Task
        // runtime. Both correctly dispatched routes reach the same native
        // handler's unavailable error. A marker or address rejection will
        // occur before that error and must not count as handler admission.
        let record_result = caller.rpc("resources/read", json!({"uri":record})).await;
        let description_result = caller
            .rpc("resources/read", json!({"uri":description}))
            .await;
        let alternate = |uri: &veoveo_types::ResourceUri| {
            if uri.as_str().contains(":1") {
                uri.as_str().replace(":1", "%3A1")
            } else {
                uri.as_str().replace("%3A1", ":1")
            }
        };
        let alternate_record = caller
            .rpc("resources/read", json!({"uri":alternate(&record)}))
            .await;
        let alternate_description = caller
            .rpc("resources/read", json!({"uri":alternate(&description)}))
            .await;
        let native_error = "live simulation is unavailable";
        for result in [&record_result, &description_result] {
            assert_eq!(
                result["error"],
                json!({"code":-32603,"message":native_error})
            );
            assert!(result.get("result").is_none());
        }
        for rejected in [alternate_record, alternate_description] {
            assert!(rejected["error"].is_object(), "{rejected}");
            assert_ne!(rejected["error"]["message"], native_error, "{rejected}");
        }

        // The pair's reserved expansion is structural. The registered typed
        // readers still reject a missing point, multiple segments, encoded
        // separators, alternate step spelling and other origins.
        for uri in [&record, &description] {
            let prefix = uri.as_str().strip_suffix(&point).unwrap();
            for rejected in [
                prefix.to_owned(),
                format!("{uri}/extra"),
                format!("{uri}%2Fextra"),
                format!("{prefix}{}", point.replace(':', ":0")),
                format!("{uri}?unexpected=1"),
                uri.as_str().replacen("sim://", "artifact://", 1),
                uri.as_str().replacen("sim://", "sim://other/", 1),
            ] {
                let result = caller.rpc("resources/read", json!({"uri":rejected})).await;
                assert!(result["error"].is_object(), "{result}");
                assert_ne!(result["error"]["message"], native_error, "{result}");
            }
        }
        let obsolete = caller
            .rpc(
                "resources/read",
                json!({"uri":format!("{record}/description")}),
            )
            .await;
        assert!(obsolete["error"].is_object(), "{obsolete}");
        assert_ne!(obsolete["error"]["message"], native_error, "{obsolete}");

        let denied = hosted_sim().granting(Vec::<veoveo_types::PermissionName>::new());
        for uri in [record, description] {
            let result = denied.rpc("resources/read", json!({"uri":uri})).await;
            assert_eq!(result["error"]["code"], -32600);
            assert!(result["error"].get("data").is_none());
            assert!(result.get("result").is_none());
            assert!(
                result["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("sim.runs.read"),
                "{result}"
            );
        }
    }

    #[tokio::test]
    async fn scenario_script_implements_the_shared_rhai_contract() {
        use veoveo_hub_sdk::rhai::{EntryPoint, ImportMode, RhaiConvention};
        let caller = hosted_sim().granting([
            SimPermission::RunsRead.name(),
            SimPermission::RunsRun.name(),
        ]);
        let context = veoveo_hub_sdk::testing::rhai(
            &caller,
            "run",
            "fn scenario() { fetch(\"https://absent.invalid\"); throw \"never run\"; } fn qualifies(d, s, n) { false }",
            "fn scenario() { #{} }",
        )
        .await;
        assert_eq!(context.convention, RhaiConvention::Rhai);
        assert_eq!(context.profile.imports, ImportMode::Pinned);
        assert_eq!(context.profile.name, "sim.scenario");
        assert!(
            context
                .profile
                .phases
                .values()
                .all(|phase| phase.limits.source_bytes.get() == 128 * 1024)
        );
        let entries = context
            .profile
            .phases
            .values()
            .flat_map(|phase| &phase.entries)
            .filter_map(|entry| match entry {
                EntryPoint::Function { function, optional } => {
                    Some((function.name.as_str(), *optional))
                }
                EntryPoint::ScriptBody => None,
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            entries,
            std::collections::BTreeMap::from([
                ("scenario", false),
                ("qualifies", false),
                ("on_tick", true),
                ("on_observation", true)
            ])
        );
    }
}
