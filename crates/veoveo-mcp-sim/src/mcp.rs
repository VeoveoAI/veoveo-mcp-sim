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
            "Discover caller-readable repositories explicitly marked by native simulation-project text metadata. Open their actual default or an explicitly selected branch and inspect pinned definitions independently of launch compatibility. This does not start physics.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let reader = domain.reader(&context)?;
                crate::projects::list(request, context, reader).await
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
            "Discover one caller-readable page of retained Sim reports through Artifact. Optional parentReport and exact model source filters are reauthorized on every page. An empty page with nextCursor is not exhaustion. A historical Task ID is provenance, not an active handle.",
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
            "Establish this report's selected robot and scene through exact caller-authorized source/digest checks, and independently authorize their source-owned previews. A report alone grants none of its source or preview members.",
            RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
            |domain, request, context| async move {
                let reader = domain.reader(&context)?;
                let report = request.report;
                let mut result = crate::assets::inspect(request, context, reader).await?;
                let query=result.trial.as_ref().map_or_else(String::new,|trial|format!("?trial={trial}"));
                result.review_uri=domain.app_origin.map(|origin| format!("{origin}/review/{report}{query}"));
                Ok::<_,veoveo_hub_sdk::hosting::ToolError>(result)
            },
        )
        .tool::<InspectTimelineRequest, _, _>(
            "Inspect the actual native Axionomy Timeline tree, exchanges and account changes from a report's independently caller-authorized semantic snapshot, verified against its recorded digest and point. Set includeEventOrigins to verify the origins of selected Nexus delivery events through the caller's retained fork chain. Use timelineUri to open the selected native point in Sim Runs.",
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
            "Run a finite Bevy and Nexus delivery simulation as a Task. scenarioUrl selects an authorized HTTP(S) Rhai scenario. parentReport reruns its admitted inputs, and forkPoint selects an authorized native point for physical continuation. Omit scenarioUrl when reusing the source from your retained Task. The optional forkMove requires control permission. Reports are Artifact products. Use native Task methods for progress and cancellation.",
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
            |_, request, _| async move { Ok(crate::nexus::script::validate(&request.script)) },
        )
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
        .ontology::<crate::api::live::ReadRunStatus, crate::api::live::ReadRunDescription, _, _>(
            veoveo_hub_sdk::hosting::ResourceBuilder::new("Owned simulation run description")
                .reader(|domain: SimMcp, request: crate::api::live::ReadRunDescription, context| async move {
                    domain.live()?.read_description(request.run, domain.http.clone(), &context).await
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
            "Compare the actual retained poses, deliveries and native points of a physical child and its bound parent at a shared tick.",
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
    let routes = routes.scoped_skills(
        RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"),
        |domain, context| async move {
            crate::package_skills::list(domain.reader(&context)?).await
        },
        |domain, address, context| async move {
            crate::package_skills::get(domain.reader(&context)?, address).await
        },
    );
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
            "Runs finite Bevy and Nexus delivery simulations as sim__run Tasks with scenarioUrl. Read sim://rhai/scenario for Rhai bindings and use sim__list_scenario_vehicles to inspect a scenario. Use skills/list for package guidance. Read {DELIVERY_GUIDE} for measured replay, native TimelineTree, reruns, forks, live moves and pinned delivery metrics. Use sim__resolve_metric and sim__compute_metric with exact Lore definitions."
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

    #[tokio::test]
    async fn simulation_guides_are_listed_and_read_through_mcp() {
        use axum::{Json, Router, extract::Query, routing::get};
        use rmcp::model::{GetSkillResult, SkillResources, SubscriptionsListenRequestParams};
        use std::collections::HashMap;
        use veoveo_hub_sdk::hosting::testing::TestMesh;

        veoveo_hub_sdk::tls::install().unwrap();
        let mut mesh = TestMesh::bind().await;
        let base = mesh.base().clone();
        let calls = mesh.register(super::AUTHORIZATION.clone());
        // The scoped route follows the caller's ordinary Lore catalog, even
        // when no publishers match. TestMesh authenticates the exchanged token.
        mesh.hub_route(Router::new().route(
            "/lore/repositories",
            get(|Query(query): Query<HashMap<String, String>>| async move {
                assert_eq!(query["metadataKey"], "veoveo.sim.skills");
                assert_eq!(query["metadataText"], "true");
                Json(json!({
                    "repositories": [],
                    "metadataFilter": { "key": "veoveo.sim.skills", "text": "true" }
                }))
            }),
        ));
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
                "arguments": {"script": "fn scenario() { #{} } fn delivered(d, s, n) { false }"}
            })).await;
            assert_eq!(
                validation["result"]["structuredContent"]["valid"] == true,
                reads_context
            );
        }
    }

    #[tokio::test]
    async fn run_description_templates_require_the_native_run_read_permission() {
        let run = veoveo_types::TaskId::new();
        for (permission, visible) in [
            (SimPermission::RunsRead, true),
            (SimPermission::RunsRun, false),
        ] {
            let caller = hosted_sim().granting([permission.name()]);
            let discovery = caller.rpc("server/discover", json!({})).await;
            assert_eq!(
                discovery["result"]["capabilities"]["extensions"]["ai.veoveo/ontology"],
                json!({"revision":1,"roles":["description","metric"]})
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
                        "bindings":{"run":"run"}
                    })
                );
                assert_eq!(description.unwrap()["mimeType"], "application/ld+json");
            }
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
    async fn scenario_script_implements_the_shared_rhai_contract() {
        use veoveo_hub_sdk::rhai::{ModuleImports, RhaiConvention};
        let caller = hosted_sim().granting([
            SimPermission::RunsRead.name(),
            SimPermission::RunsRun.name(),
        ]);
        let context = veoveo_hub_sdk::testing::rhai(
            &caller,
            "run",
            "fn scenario() { fetch(\"https://absent.invalid\"); throw \"never run\"; } fn delivered(d, s, n) { false }",
            "fn scenario() { #{} }",
        )
        .await;
        assert_eq!(context.convention, RhaiConvention::Rhai);
        assert_eq!(context.module_imports, ModuleImports::Disabled);
        assert_eq!(context.max_source_bytes.get(), 128 * 1024);
        assert_eq!(context.context, "sim.scenario");
        assert_eq!(
            context
                .entry_points
                .iter()
                .map(|entry| (entry.name.as_str(), entry.optional))
                .collect::<Vec<_>>(),
            [
                ("scenario", false),
                ("delivered", false),
                ("on_tick", true),
                ("on_delivery", true)
            ]
        );
    }
}
