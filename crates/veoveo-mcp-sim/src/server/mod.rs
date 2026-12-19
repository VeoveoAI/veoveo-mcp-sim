//! Native hosted registration, core Tasks and finite Nexus simulations.
mod config;
mod registration;
use crate::{
    mcp::{self, SimMcp, SimTasks},
    work::Work,
};
use anyhow::{Context, Result};
use clap::Parser;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
use veoveo_hub_sdk::{
    PublicDeployment,
    durable_tasks::{DurableTasks, TaskWorker},
    hosting::{Hosted, HostedServer, ServerCalls},
    init_server_telemetry,
};
use veoveo_task::{TaskRuntime, TaskRuntimeConfig};

pub async fn run() -> Result<()> {
    veoveo_hub_sdk::tls::install().context("installing the Veoveo TLS profile")?;
    let args = config::Args::parse();
    crate::facts::validate_server_source_revision()?;
    let deployment = args.public_deployment()?;
    let declaration = mcp::registration(&deployment, args.deployment_id)?;
    mcp::REGISTRATION
        .set(declaration.clone())
        .map_err(|_| anyhow::anyhow!("simulation registration declared twice"))?;
    mcp::force_setup();
    if args.describe_registration {
        serde_json::to_writer_pretty(
            std::io::stdout().lock(),
            &registration::prepare(&args, declaration)?,
        )?;
        println!();
        return Ok(());
    }
    let _telemetry = init_server_telemetry("veoveo-mcp-sim", "info,veoveo_mcp_sim=debug")?;
    anyhow::ensure!(
        (10..=7200).contains(&args.wall_timeout_secs),
        "simulation wall timeout must be 10..7200 seconds"
    );
    tokio::fs::create_dir_all(&args.runs_directory).await?;
    let registered = registration::register(&args, declaration).await?;
    let registration::Registered {
        client,
        registration,
        metadata,
        key,
        http,
    } = registered;
    let issued = registration.clone();
    let mut served = None;
    let maintained = client
        .maintain(registration, async {
            served = Some(serve(&args, &deployment, &issued, &metadata, &key, http).await);
        })
        .await;
    if let Err(error) = maintained {
        tracing::warn!(%error, "simulation registration lifecycle failed");
    }
    served.context("registration ended before simulation serving finished")?
}

async fn serve(
    args: &config::Args,
    deployment: &PublicDeployment,
    registration: &veoveo_hub_sdk::registration::client::Registration,
    metadata: &veoveo_hub_sdk::registration::ClientMetadata,
    key: &veoveo_hub_sdk::registration::statement::ServerKeyPair,
    http: reqwest::Client,
) -> Result<()> {
    let grant = registration
        .database()
        .context("Hub issued no simulation database grant")?;
    let runtime = TaskRuntime::connect(
        TaskRuntimeConfig::new(
            grant.url.as_str(),
            grant.username.as_str(),
            grant.password.clone(),
        )?,
        crate::server(),
        registration.access_tokens().deployment,
    )
    .await?;
    let instance = runtime.instance().clone();
    let calls = ServerCalls::discover(registration, metadata, key, http.clone()).await?;
    let viewer = crate::playback::viewer_build()?;
    let work = Arc::new(Work {
        hub: args.hub_issuer.clone().context("Hub issuer is required")?,
        http: http.clone(),
        wall_timeout: Duration::from_secs(args.wall_timeout_secs),
        root: args.runs_directory.clone(),
        nexus_gpu: Arc::new(tokio::sync::Semaphore::new(args.nexus_gpu_jobs.into())),
        browser_kernel: viewer.as_deref().map(crate::playback::kernel_digest),
        app_origin: registration
            .app_origin()
            .map(|origin| origin.as_str().to_owned()),
        live: Arc::default(),
    });
    let browser_execution = work.browser_kernel.is_some();
    let tasks = SimTasks::new(runtime.clone(), work.clone());
    let live =
        crate::nexus::live::LiveRoutes::new(runtime.clone(), work.live.clone(), work.root.clone());
    let stop = CancellationToken::new();
    let mut working = {
        let stop = stop.clone();
        tokio::spawn(
            TaskWorker::new(runtime.clone())
                .calls(calls.clone())
                .run(move |ctx| work.clone().run(ctx), stop),
        )
    };
    let ready_instance = instance.clone();
    let domain = SimMcp::new(
        args.hub_issuer.clone().context("Hub issuer is required")?,
        http.clone(),
    )
    .with_app_origin(
        registration
            .app_origin()
            .map(|origin| origin.as_str().to_owned()),
    )
    .with_browser_execution(browser_execution);
    let domain = domain.with_live(live.clone());
    let playback = crate::playback::routes(
        args.hub_issuer.clone().context("Hub issuer is required")?,
        http.clone(),
        viewer,
        live.clone(),
    );
    let browser_execution = crate::nexus::browser::routes(live.clone());
    let hosted = HostedServer::for_domain::<SimMcp>()
        .deployment(deployment, args.allow_loopback_hosts)?
        .allowed_hosts(args.allowed_hosts.iter().cloned())
        .internal_trust(registration.access_tokens(), http)?
        .handler(move || {
            let task_support = DurableTasks::with_resources(tasks.clone(), live.clone());
            Hosted::new(domain.clone()).with_tasks(task_support)
        })
        .calls(calls)
        .app_origin(registration.app_origin().cloned())
        .authenticated_routes(playback)
        .authenticated_routes(browser_execution)
        .readiness(move || {
            let instance = ready_instance.clone();
            async move { !instance.is_lost() }
        })
        .build();
    let served = tokio::select! {
        result = hosted.serve(SocketAddr::from(([0,0,0,0],args.port))) => result,
        () = instance.lost() => Err(anyhow::anyhow!("simulation process instance lost its lock")),
        result = &mut working => match result {
            Ok(Ok(())) => Err(anyhow::anyhow!("simulation Task worker stopped")),
            Ok(Err(error)) => Err(error.into()), Err(error) => Err(error.into()),
        },
    };
    stop.cancel();
    if !working.is_finished() {
        let _ = working.await;
    }
    if let Err(error) = instance.shutdown().await {
        tracing::warn!(%error, "simulation instance did not stop cleanly");
    }
    runtime.platform_store().close().await;
    served
}
