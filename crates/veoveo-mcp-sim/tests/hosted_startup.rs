use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use std::{net::Ipv4Addr, process::Stdio, time::Duration};
use tokio::{net::TcpListener, process::Command, sync::mpsc, time::timeout};
use veoveo_hub_sdk::{
    LocalToolName,
    registration::{
        AuthorizationServerMetadata, ClientRegistrationRequest, RequirementTarget, RouteAccess,
    },
};
use veoveo_mcp_sim::api::SimPermission;

const DEPLOYMENT: &str = "019a5b30-0000-7000-8000-000000000001";

#[tokio::test]
async fn ordinary_executable_reaches_native_registration_with_no_worker() {
    let fixture = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let issuer = format!("http://{}", listener.local_addr().unwrap())
        .parse::<url::Url>()
        .unwrap();
    let server_metadata = AuthorizationServerMetadata {
        registration_endpoint: Some(issuer.join("/register").unwrap()),
        issuer: issuer.clone(),
        token_endpoint: None,
        jwks_uri: None,
    };
    let (record, mut registered) = mpsc::channel(1);
    let app = Router::new()
        .route(
            "/.well-known/oauth-authorization-server",
            get(move || async move { Json(server_metadata) }),
        )
        .route(
            "/register",
            post(
                move |Json(body): Json<ClientRegistrationRequest>| async move {
                    let _ = record.send(body).await;
                    StatusCode::FORBIDDEN
                },
            ),
        );
    let serving = tokio::spawn(async { axum::serve(listener, app).await.unwrap() });

    let mut child = Command::new(env!("CARGO_BIN_EXE_veoveo-mcp-sim"))
        .current_dir(fixture.path())
        .env_clear()
        .args([
            "--deployment-id",
            DEPLOYMENT,
            "--public-base-url",
            "https://sim.example",
            "--hub-issuer",
            issuer.as_str(),
            "--registration-secret",
            "test-only-admission",
            "--key-directory",
            "keys",
            "--runs-directory",
            "runs",
        ])
        .kill_on_drop(true)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let request = timeout(Duration::from_secs(20), registered.recv())
        .await
        .expect("native registration was never attempted")
        .unwrap();
    assert!(fixture.path().join("runs").is_dir());
    assert!(!request.software_statement.as_str().is_empty());
    assert_eq!(
        request.metadata.registration.deployment.to_string(),
        DEPLOYMENT
    );
    let run = LocalToolName::parse("run").unwrap();
    assert_eq!(
        request
            .metadata
            .authorization
            .access(RequirementTarget::Tool(&run)),
        Some(&RouteAccess::Permission(SimPermission::RunsRun.name()))
    );
    assert!(request.metadata.authorization.calls_hub);
    let status = timeout(Duration::from_secs(10), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(!status.success(), "the fixture denied admission");
    serving.abort();
}
