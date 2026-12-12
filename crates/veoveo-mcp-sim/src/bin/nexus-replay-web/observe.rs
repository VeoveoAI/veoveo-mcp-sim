//! Read-only browser transport for the shared Bevy live scene.
use super::browser::{begin_canvas, canvas_systems, canvas_window};
use bevy::prelude::*;
use std::cell::RefCell;
use veoveo_mcp_sim::{
    api::live::{
        LIVE_WINDOW_FRAMES, NEXUS_FRAME, ObservationState, RunObservations, TICKS_PER_SECOND,
    },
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
pub fn observer_update(input: &str) -> Result<(), JsError> {
    if input.len() > 2 * 1024 * 1024 {
        return Err(invalid());
    }
    let view: RunObservations = serde_json::from_str(input).map_err(|_| invalid())?;
    FEED.with_borrow_mut(|current| {
        let feed = current.as_mut().ok_or_else(invalid)?;
        if feed.refused || view.run != feed.run || view.frame != NEXUS_FRAME {
            return Err(invalid());
        }
        match view.state {
            ObservationState::Waiting => Ok(()),
            ObservationState::Stopped => {
                if let Some(window) = &mut feed.window {
                    window.state = ObservationState::Stopped;
                    feed.changed = true;
                }
                Ok(())
            }
            ObservationState::Advancing => {
                if !valid(&view)
                    || feed.window.as_ref().is_some_and(|window| {
                        window.state == ObservationState::Stopped
                            || view.last_tick < window.last_tick
                            || !view.same_part_layout(window)
                    })
                {
                    return Err(invalid());
                }
                feed.window = Some(view);
                feed.changed = true;
                Ok(())
            }
        }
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

fn valid(view: &RunObservations) -> bool {
    let (Some(first), Some(last)) = (view.first_tick, view.last_tick) else {
        return false;
    };
    let count = view.frames.len();
    view.ticks_per_second == TICKS_PER_SECOND
        && (1..=4).contains(&view.vehicles.len())
        && (1..=LIVE_WINDOW_FRAMES).contains(&count)
        && first.checked_add(count as u32 - 1) == Some(last)
        && view.part_frames_are_valid()
        && view.frames.iter().enumerate().all(|(offset, sample)| {
            sample.tick == first + offset as u32
                && sample.poses.len() == view.vehicles.len()
                && sample
                    .poses
                    .iter()
                    .zip(&view.vehicles)
                    .all(|(pose, vehicle)| {
                        let length: f32 = pose.rotation_xyzw.iter().map(|x| x * x).sum();
                        pose.entity == vehicle.entity
                            && (0.999..=1.001).contains(&length)
                            && pose
                                .translation_m
                                .into_iter()
                                .chain(pose.velocity_mps)
                                .all(f32::is_finite)
                    })
        })
}

fn invalid() -> JsError {
    JsError::new("The live observation does not match this viewer")
}
