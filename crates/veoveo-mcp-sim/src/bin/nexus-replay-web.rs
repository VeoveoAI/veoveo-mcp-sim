//! Browser canvas and controls for the shared Bevy replay scene.

fn main() {}

#[cfg(all(target_arch = "wasm32", feature = "browser-physics"))]
#[path = "nexus-replay-web/execute.rs"]
mod execution;

#[cfg(target_arch = "wasm32")]
#[path = "nexus-replay-web/observe.rs"]
mod observe;

#[cfg(target_arch = "wasm32")]
mod browser {
    use bevy::prelude::*;
    use std::{cell::RefCell, collections::VecDeque};
    use veoveo_mcp_sim::{
        api::replay::Replay,
        replay_viewer::{
            Display, PlaybackControl, PlaybackStatus, ReplayCamera, ReplayFrame, ReplayScene,
        },
    };
    use wasm_bindgen::{JsError, prelude::wasm_bindgen};

    enum Control {
        Playback(PlaybackControl),
        Orbit(f32, f32),
        Zoom(f32),
        ResetCamera,
    }

    #[derive(Default)]
    struct Canvas {
        started: bool,
        controls: VecDeque<Control>,
        status: Option<PlaybackStatus>,
        pending_status: Option<String>,
    }

    thread_local! {
        static CANVAS: RefCell<Canvas> = RefCell::new(Canvas::default());
    }

    #[wasm_bindgen]
    pub fn start_replay(bytes: &[u8], tick: u32) -> Result<(), JsError> {
        let display = Display::recording(Replay::read(bytes)?, tick)?;
        begin_canvas()?;
        App::new()
            .add_plugins(DefaultPlugins.set(canvas_window()))
            .insert_resource(display)
            .add_plugins(ReplayScene {
                canvas_hud: false,
                deferred_display: false,
            })
            .add_systems(Update, canvas_systems())
            .run();
        Ok(())
    }

    pub(super) fn begin_canvas() -> Result<(), JsError> {
        if CANVAS.with_borrow_mut(|canvas| std::mem::replace(&mut canvas.started, true)) {
            return Err(JsError::new("A replay is already running"));
        }
        Ok(())
    }

    pub(super) fn canvas_window() -> WindowPlugin {
        WindowPlugin {
            primary_window: Some(Window {
                canvas: Some("#view".into()),
                fit_canvas_to_parent: true,
                ..default()
            }),
            ..default()
        }
    }

    pub(super) fn canvas_systems()
    -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem> {
        (
            apply_controls
                .before(ReplayFrame)
                .run_if(resource_exists::<Display>),
            read_status
                .after(ReplayFrame)
                .run_if(resource_exists::<Display>),
        )
            .into_configs()
    }

    #[wasm_bindgen]
    pub fn replay_control(action: &str, value: u32) {
        let control = match action {
            "toggle" => PlaybackControl::Toggle,
            "seek" => PlaybackControl::Seek(value),
            "previous" => PlaybackControl::Step(-1),
            "next" => PlaybackControl::Step(1),
            "previous-second" => PlaybackControl::Second(-1),
            "next-second" => PlaybackControl::Second(1),
            "first" => PlaybackControl::First,
            "last" => PlaybackControl::Last,
            "next-delivery" => PlaybackControl::NextDelivery,
            _ => return,
        };
        enqueue(Control::Playback(control));
    }

    #[wasm_bindgen]
    pub fn replay_orbit(dx: f32, dy: f32) {
        enqueue(Control::Orbit(dx, dy));
    }

    #[wasm_bindgen]
    pub fn replay_zoom(delta: f32) {
        enqueue(Control::Zoom(delta));
    }

    #[wasm_bindgen]
    pub fn replay_reset_camera() {
        enqueue(Control::ResetCamera);
    }

    #[wasm_bindgen]
    pub fn replay_status() -> Option<String> {
        CANVAS.with_borrow_mut(|canvas| canvas.pending_status.take())
    }

    fn enqueue(control: Control) {
        CANVAS.with_borrow_mut(|canvas| {
            if canvas.controls.len() == 64 {
                canvas.controls.pop_front();
            }
            canvas.controls.push_back(control);
        });
    }

    fn apply_controls(mut display: ResMut<Display>, mut camera: ResMut<ReplayCamera>) {
        CANVAS.with_borrow_mut(|canvas| {
            for control in canvas.controls.drain(..) {
                match control {
                    Control::Playback(control) => display.control(control),
                    Control::Orbit(dx, dy) => camera.orbit(dx, dy),
                    Control::Zoom(delta) => camera.zoom(delta),
                    Control::ResetCamera => camera.reset(),
                }
            }
        });
    }

    fn read_status(display: Res<Display>) {
        CANVAS.with_borrow_mut(|canvas| {
            let status = display.status();
            if canvas.status.as_ref() != Some(&status) {
                canvas.pending_status = serde_json::to_string(&status).ok();
                canvas.status = Some(status);
            }
        });
    }
}
