//! Read-only browser transport for the shared Bevy live scene.
use super::browser::{begin_canvas, canvas_systems, canvas_window};
use bevy::prelude::*;
use std::cell::RefCell;
use veoveo_mcp_sim::{
    api::live::{ObservationState, RunObservations},
    link_visuals::LinkVisualSource,
    replay_viewer::{Display, ReplayScene},
};
use veoveo_types::TaskId;
use wasm_bindgen::{JsError, prelude::wasm_bindgen};

struct Feed {
    run: TaskId,
    window: Option<RunObservations>,
    refused: bool,
    changed: bool,
}

thread_local! {
    static FEED: RefCell<Option<Feed>> = const { RefCell::new(None) };
}

#[wasm_bindgen]
pub fn start_observer(run: &str) -> Result<(), JsError> {
    let run = TaskId::parse(run)?;
    begin_canvas()?;
    FEED.with_borrow_mut(|feed| {
        *feed = Some(Feed {
            run,
            window: None,
            refused: false,
            changed: false,
        });
    });
    let mut app = App::new();
    LinkVisualSource::register_browser(&mut app);
    app.add_plugins(DefaultPlugins.set(canvas_window()))
        .add_plugins(ReplayScene {
            canvas_hud: false,
            deferred_display: true,
        })
        .add_systems(First, install)
        .add_systems(Update, canvas_systems())
        .run();
    Ok(())
}

#[wasm_bindgen]
pub fn observer_update(input: &str) -> Result<String, JsError> {
    if input.len() > 2 * 1024 * 1024 {
        return Err(invalid());
    }
    let view: RunObservations = serde_json::from_str(input).map_err(|_| invalid())?;
    let status = match view.state {
        ObservationState::Waiting => "waiting",
        ObservationState::Advancing => "advancing",
        ObservationState::Stopped if !view.frames.is_empty() => "retained",
        ObservationState::Stopped => "stopped",
    };
    FEED.with_borrow_mut(|current| {
        let feed = current.as_mut().ok_or_else(invalid)?;
        if feed.refused || view.run != feed.run {
            return Err(invalid());
        }
        let has_samples = !view.frames.is_empty();
        let changed = view.state != ObservationState::Waiting;
        if let Some(window) = &mut feed.window {
            if !window.update_window(view) {
                return Err(invalid());
            }
            feed.changed |= changed;
        } else {
            if !view.valid_window(feed.run) {
                return Err(invalid());
            }
            if has_samples {
                feed.window = Some(view);
                feed.changed = true;
            }
        }
        Ok(status.to_owned())
    })
}

#[wasm_bindgen]
pub fn observer_refuse() {
    FEED.with_borrow_mut(|current| {
        if let Some(feed) = current {
            feed.window = None;
            feed.changed = true;
            feed.refused = true;
        }
    });
}

fn install(mut commands: Commands, display: Option<ResMut<Display>>) {
    FEED.with_borrow_mut(|current| {
        let Some(feed) = current.as_mut() else {
            return;
        };
        if !std::mem::take(&mut feed.changed) {
            return;
        }
        if let Some(mut display) = display {
            display.observe(feed.window.clone(), feed.refused);
        } else if let Some(view) = &feed.window {
            commands.insert_resource(Display::live(view.clone()));
        }
    });
}

fn invalid() -> JsError {
    JsError::new("The live observation does not match this viewer")
}
