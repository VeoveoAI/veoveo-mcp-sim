//! One native SDK task route, declared once for dispatch and authorization.
mod tasks;
use crate::api::{RunCompleted, RunRequest, SimPermission, SimProvider, SimScope};
use rmcp::{
    ErrorData, RoleServer,
    model::{ClientCapabilities, ServerCapabilities, ServerConfig},
    service::RequestContext,
};
use std::sync::{LazyLock, OnceLock};
pub use tasks::SimTasks;
use veoveo_hub_sdk::{
    PublicDeployment,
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

#[derive(Clone)]
pub struct SimMcp;
pub struct SimContract;

static ROUTES: LazyLock<Routes<SimMcp>> = LazyLock::new(|| {
    use veoveo_mcp_artifact::contract::ArtifactPermission;
    Routes::<SimMcp>::builder(RoutePolicy::permission(SimPermission::RunsRead).expect("simulation permission"))
        .calls_hub()
        .uses(ArtifactPermission::ArtifactsRead.name())
        .uses(ArtifactPermission::ArtifactsWrite.name())
        .task::<RunRequest, _, _>(
            "Run the finite Go2 mission from an exact caller-authorized project and controller as a Task. Retained reports are Artifact products; use native Task methods for progress and cancellation.",
            RoutePolicy::permission(SimPermission::RunsRun).expect("simulation run permission"),
            |_, _, _: RequestContext<RoleServer>| async move {
                Err::<Product<RunCompleted>, _>(ErrorData::missing_required_client_capability(ClientCapabilities::builder().enable_tasks().build()).into())
            },
        ).build()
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
        let mut capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_resources()
            .enable_completions()
            .build();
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
        config.instructions = Some("Runs finite Go2 missions through native Axionomy semantics and a private Isaac worker. Guidance: skill://sim/run-mission/SKILL.md.".into());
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
    #[test]
    fn task_contract_and_authorization_admit() {
        super::force_setup();
        assert!(super::AUTHORIZATION.calls_hub);
    }
}
