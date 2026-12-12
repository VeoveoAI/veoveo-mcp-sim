//! Native file and authenticated Hub observation inputs for the Bevy viewer.
#[path = "nexus-replay/follow.rs"]
mod follow;
#[path = "nexus-replay/visuals.rs"]
mod visuals;

use bevy::prelude::*;
use clap::Parser;
use follow::Follow;
use std::{fs::File, io::Read, path::PathBuf};
use veoveo_mcp_sim::{
    api::replay::{MAX_RECORDING_BYTES, Replay},
    replay_viewer::{Display, ReplayScene},
};

#[derive(Parser)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["recording", "task"])))]
struct Args {
    /// A downloaded Nexus pose recording.
    recording: Option<PathBuf>,
    /// Follow a running canonical Hub Task instead of a downloaded recording.
    #[arg(long)]
    task: Option<String>,
    /// The Hub whose CLI sign-in is used for live follow and vehicle visuals.
    #[arg(long, env = "VEOVEO_HUB")]
    hub: Option<url::Url>,
    /// The profile of the stored CLI sign-in.
    #[arg(long, default_value = "local")]
    profile: veoveo_hub_sdk::HubProfileId,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let mut app = App::new();
    let access = args
        .hub
        .map(|hub| follow::access(hub, args.profile))
        .transpose()?;
    if let Some(access) = access.clone() {
        visuals::register(&mut app, access)?;
    }
    app.add_plugins(DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: "Sim delivery replay".into(),
            resolution: (1140, 760).into(),
            ..default()
        }),
        ..default()
    }));
    if let Some(path) = args.recording {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_RECORDING_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        let replay = Replay::read(&bytes)?;
        app.insert_resource(Display::recording(replay, 0)?);
    } else {
        let access = access.ok_or("--task requires --hub or VEOVEO_HUB")?;
        let (follow, initial) = Follow::open(access, args.task.expect("one viewing source"))?;
        app.insert_resource(follow)
            .insert_resource(Display::live(initial))
            .add_systems(PreUpdate, read_observations);
    };
    app.add_plugins(ReplayScene {
        canvas_hud: true,
        deferred_display: false,
    })
    .run();
    Ok(())
}

fn read_observations(follow: Res<Follow>, mut display: ResMut<Display>) {
    follow.refresh(&mut display);
}
