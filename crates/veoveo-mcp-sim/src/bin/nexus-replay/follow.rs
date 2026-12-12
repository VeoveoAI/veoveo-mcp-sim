//! A desktop run follows Hub observations using the SDK command line's existing sign-in.
use futures::StreamExt;
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::watch;
use url::Url;
use veoveo_hub_sdk::HubProfileId;
use veoveo_hub_sdk_cli::{
    grant::GrantStore,
    hub::{HubAccess, HubAuthentication},
};
use veoveo_mcp_sim::api::live::{
    LIVE_RESOURCE_META, LiveResource, ObservationState, ReadObservations, RunObservations,
};
use veoveo_mcp_sim::replay_viewer::Display;

#[derive(bevy::prelude::Resource)]
pub(super) struct Follow {
    inbox: Arc<Mutex<Option<RunObservations>>>,
    stop: watch::Sender<bool>,
    failed: Arc<AtomicBool>,
}

impl Follow {
    pub(super) fn open(
        access: HubAccess,
        task: String,
    ) -> Result<(Self, RunObservations), Box<dyn std::error::Error>> {
        let (started, first) = mpsc::sync_channel(1);
        let (stop, stopped) = watch::channel(false);
        let inbox = Arc::new(Mutex::new(None));
        let on_update = inbox.clone();
        let failed = Arc::new(AtomicBool::new(false));
        let on_failure = failed.clone();
        std::thread::Builder::new()
            .name("sim-hub-observations".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = started.send(Err(error.to_string()));
                        return;
                    }
                };
                if let Err(error) =
                    runtime.block_on(watch_run(access, task, &started, on_update, stopped))
                {
                    on_failure.store(true, Ordering::Release);
                    let _ = started.try_send(Err(error.to_string()));
                }
            })?;
        let observation = first.recv_timeout(Duration::from_secs(90))??;
        Ok((
            Self {
                inbox,
                stop,
                failed,
            },
            observation,
        ))
    }

    pub(super) fn refresh(&self, display: &mut Display) {
        display.observe(
            self.inbox.lock().expect("desktop observation inbox").take(),
            self.failed.load(Ordering::Acquire),
        );
    }
}

pub(super) fn access(hub: Url, profile: HubProfileId) -> anyhow::Result<HubAccess> {
    veoveo_hub_sdk::tls::install()?;
    let grants = GrantStore::new(grant_directory(
        std::env::var_os("VEOVEO_CLI_GRANT_DIRECTORY"),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )?);
    Ok(HubAccess {
        hub,
        connect: None,
        profile,
        authentication: HubAuthentication::StoredGrant { grants },
    })
}

fn grant_directory(
    configured: Option<OsString>,
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
) -> anyhow::Result<PathBuf> {
    match configured {
        Some(path) => Ok(path.into()),
        None => GrantStore::default_directory(xdg_config_home, home),
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

async fn watch_run(
    access: HubAccess,
    task: String,
    started: &mpsc::SyncSender<Result<RunObservations, String>>,
    inbox: Arc<Mutex<Option<RunObservations>>>,
    mut stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let client = access.client().await?;
    let task = client.get_task(&task).await?;
    let uri = task
        .meta
        .as_ref()
        .and_then(|meta| meta.get(LIVE_RESOURCE_META))
        .and_then(|live| live.get("uri"))
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            anyhow::anyhow!("the Task has no caller-readable live simulation resource")
        })?;
    let LiveResource::Observations(run) = LiveResource::parse(uri)?;
    let mut updates = client.read(ReadObservations { run }).updates();
    let mut initialized = false;
    loop {
        let next = tokio::select! {
            next = updates.next() => next,
            _ = stop.changed() => return Ok(()),
        };
        let Some(next) = next else {
            break;
        };
        let observation = next?;
        if !observation.valid_window(run) {
            anyhow::bail!("the live view has unsupported simulation observations");
        }
        let stopped = observation.state == ObservationState::Stopped;
        if observation.frames.is_empty() {
            if !stopped {
                continue;
            }
            if !initialized {
                anyhow::bail!("the stopped simulation has no readable observation window");
            }
        }
        if initialized {
            let mut pending = inbox.lock().expect("desktop observation inbox");
            if let Some(window) = &mut *pending {
                if !window.update_window(observation) {
                    anyhow::bail!("the live view changed its simulation observations");
                }
            } else {
                *pending = Some(observation);
            }
        } else {
            started
                .send(Ok(observation))
                .map_err(|_| anyhow::anyhow!("the desktop viewer closed"))?;
            initialized = true;
        }
        if stopped {
            return Ok(());
        }
    }
    anyhow::bail!("the simulation observation subscription ended")
}

#[cfg(test)]
mod tests {
    use super::grant_directory;
    use std::path::Path;

    #[test]
    fn viewer_uses_the_cli_grant_directory_before_the_default() {
        assert_eq!(
            grant_directory(Some("/grants".into()), Some("/xdg".into()), None).unwrap(),
            Path::new("/grants"),
        );
        assert_eq!(
            grant_directory(None, Some("/xdg".into()), None).unwrap(),
            Path::new("/xdg/veoveo-hub-sdk-cli/grants"),
        );
        assert_eq!(
            grant_directory(None, Some("relative".into()), Some("/home/example".into())).unwrap(),
            Path::new("/home/example/.config/veoveo-hub-sdk-cli/grants"),
        );
    }
}
