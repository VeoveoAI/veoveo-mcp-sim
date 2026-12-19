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
    use bevy::{
        camera::visibility::VisibilitySystems,
        core_pipeline::core_3d::Opaque3d,
        math::Affine3A,
        prelude::*,
        render::{
            Render, RenderApp, RenderSystems,
            camera::ExtractedCamera,
            error_handler::{ErrorType, RenderError, RenderErrorHandler, RenderErrorPolicy},
            render_phase::ViewBinnedRenderPhases,
            render_resource::{CachedPipelineState, PipelineCache},
            view::{ExtractedView, RenderVisibleEntities, ViewTarget},
        },
        shader::ShaderCacheError,
        transform::TransformSystems,
    };
    use std::{cell::RefCell, collections::VecDeque};
    use veoveo_mcp_sim::{
        api::replay::Replay,
        link_visuals::{
            LinkAppearance, LinkInspector, LinkSample, LinkVisualSource, LinkVisualStatus,
        },
        replay_viewer::{
            Display, PlaybackControl, PlaybackStatus, ReplayCamera, ReplayFrame, ReplayLink,
            ReplayScene,
        },
    };
    use wasm_bindgen::{JsError, prelude::wasm_bindgen};

    enum Control {
        Playback(PlaybackControl),
        Orbit(f32, f32),
        Zoom(f32),
        FocusVehicle(String),
        ResetCamera,
    }

    #[derive(Default)]
    struct Canvas {
        started: bool,
        replay_frame_ready: bool,
        replay_failure: Option<&'static str>,
        controls: VecDeque<Control>,
        status: Option<PlaybackStatus>,
        pending_status: Option<String>,
        inspection_parts: Option<String>,
        inspection_request: Option<InspectionRequest>,
        inspection_epoch: u32,
        inspection_update: Option<String>,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct InspectionRequest {
        index: u32,
        tick: u32,
        epoch: u32,
    }

    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct InspectionUpdate<'a> {
        index: u32,
        tick: u32,
        sample: Option<LinkSample>,
        collider_gap_m: Option<f32>,
        visual_gap_m: Option<f32>,
        collider_clearances_m: Option<&'a [Option<f32>]>,
    }

    struct VehicleClearance {
        tick: u32,
        entity: String,
        links_m: Vec<Option<f32>>,
    }

    thread_local! {
        static CANVAS: RefCell<Canvas> = RefCell::new(Canvas::default());
    }

    #[wasm_bindgen]
    pub fn start_replay(bytes: &[u8], tick: u32) -> Result<(), JsError> {
        let display = Display::recording(Replay::read(bytes)?, tick)?;
        begin_canvas()?;
        let parts: Vec<_> = display
            .recording_parts()
            .map(|(vehicle, part)| (vehicle, part.link.as_str()))
            .collect();
        CANVAS
            .with_borrow_mut(|canvas| canvas.inspection_parts = serde_json::to_string(&parts).ok());
        let mut app = App::new();
        LinkVisualSource::register_browser(&mut app);
        app.add_plugins(DefaultPlugins.set(canvas_window()))
            .insert_resource(display)
            .add_plugins(ReplayScene {
                canvas_hud: false,
                deferred_display: false,
            })
            .add_systems(Update, canvas_systems())
            .add_systems(
                PostUpdate,
                inspect_link
                    .after(TransformSystems::Propagate)
                    .after(VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(Last, stop_failed_pipeline)
            .insert_resource(RenderErrorHandler(stop_failed_renderer));
        app.sub_app_mut(RenderApp).add_systems(
            Render,
            observe_replay_frame
                .after(RenderSystems::Render)
                .before(RenderSystems::Cleanup),
        );
        app.run();
        Ok(())
    }

    #[wasm_bindgen]
    pub fn replay_frame_ready() -> bool {
        CANVAS.with_borrow(|canvas| canvas.replay_frame_ready)
    }

    #[wasm_bindgen]
    pub fn replay_render_failure() -> Option<String> {
        CANVAS.with_borrow(|canvas| canvas.replay_failure.map(str::to_owned))
    }

    pub(super) fn stop_failed_renderer(
        error: &RenderError,
        main: &mut World,
        _: &mut World,
    ) -> RenderErrorPolicy {
        let code = match error.ty {
            ErrorType::DeviceLost => "device-lost",
            ErrorType::OutOfMemory => "out-of-memory",
            ErrorType::Validation => "validation",
            _ => "renderer",
        };
        CANVAS.with_borrow_mut(|canvas| {
            canvas.replay_failure.get_or_insert(code);
        });
        main.write_message(AppExit::error());
        RenderErrorPolicy::StopRendering
    }

    fn stop_failed_pipeline(mut exit: MessageWriter<AppExit>) {
        if CANVAS.with_borrow(|canvas| canvas.replay_failure == Some("pipeline")) {
            exit.write(AppExit::error());
        }
    }

    fn observe_replay_frame(
        camera: Single<
            (&ExtractedView, &ViewTarget, &RenderVisibleEntities),
            With<ExtractedCamera>,
        >,
        phases: Res<ViewBinnedRenderPhases<Opaque3d>>,
        pipelines: Res<PipelineCache>,
    ) {
        if CANVAS.with_borrow(|canvas| canvas.replay_frame_ready || canvas.replay_failure.is_some())
        {
            return;
        }
        let (view, target, visible) = camera.into_inner();
        let Some(opaque) = phases.get(&view.retained_view_entity) else {
            return;
        };
        let draws = opaque
            .multidrawable_meshes
            .keys()
            .chain(opaque.batchable_meshes.keys().map(|(batch, _)| batch))
            .chain(opaque.unbatchable_meshes.keys().map(|(batch, _)| batch));
        let mut all_draws_ready = true;
        for batch in draws {
            match pipelines.get_render_pipeline_state(batch.pipeline) {
                CachedPipelineState::Ok(_) => {}
                CachedPipelineState::Err(
                    ShaderCacheError::ProcessShaderError(_)
                    | ShaderCacheError::CreateShaderModule(_),
                ) => {
                    CANVAS.with_borrow_mut(|canvas| canvas.replay_failure = Some("pipeline"));
                    return;
                }
                _ => all_draws_ready = false,
            }
        }
        let direct_draws = opaque.batchable_meshes.len() + opaque.unbatchable_meshes.len();
        let has_course_and_vehicle = direct_draws >= 2
            || (!opaque.multidrawable_meshes.is_empty()
                && visible
                    .get::<Mesh3d>()
                    .is_some_and(|meshes| meshes.iter_visible().take(2).count() == 2));
        // The window attachment is also acquired by the output blit. Wait for
        // that pipeline as well as the opaque draws before announcing the frame.
        if all_draws_ready
            && has_course_and_vehicle
            && pipelines.waiting_pipelines().next().is_none()
            && target.needs_present()
        {
            CANVAS.with_borrow_mut(|canvas| canvas.replay_frame_ready = true);
        }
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
            "seek-exact" => PlaybackControl::SeekExact(value),
            "previous" => PlaybackControl::Step(-1),
            "next" => PlaybackControl::Step(1),
            "previous-second" => PlaybackControl::Second(-1),
            "next-second" => PlaybackControl::Second(1),
            "first" => PlaybackControl::First,
            "last" => PlaybackControl::Last,
            "next-observation" => PlaybackControl::NextObservation,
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
    pub fn replay_focus_vehicle(entity: String) {
        enqueue(Control::FocusVehicle(entity));
    }

    #[wasm_bindgen]
    pub fn replay_reset_camera() {
        enqueue(Control::ResetCamera);
    }

    #[wasm_bindgen]
    pub fn replay_status() -> Option<String> {
        CANVAS.with_borrow_mut(|canvas| canvas.pending_status.take())
    }

    #[wasm_bindgen]
    pub fn replay_inspection_parts() -> Option<String> {
        CANVAS.with_borrow_mut(|canvas| canvas.inspection_parts.take())
    }

    #[wasm_bindgen]
    pub fn replay_inspect(index: Option<u32>, tick: u32) {
        CANVAS.with_borrow_mut(|canvas| {
            canvas.inspection_epoch = canvas.inspection_epoch.wrapping_add(1);
            canvas.inspection_request = index.map(|index| InspectionRequest {
                index,
                tick,
                epoch: canvas.inspection_epoch,
            });
            canvas.inspection_update = None;
        });
    }

    #[wasm_bindgen]
    pub fn replay_inspection() -> Option<String> {
        CANVAS.with_borrow_mut(|canvas| canvas.inspection_update.take())
    }

    fn inspect_link(
        display: Res<Display>,
        links: Query<(Entity, &ReplayLink)>,
        inspector: LinkInspector,
        mut last: Local<Option<(InspectionRequest, LinkAppearance)>>,
        mut clearance: Local<Option<VehicleClearance>>,
    ) {
        let request = CANVAS.with_borrow(|canvas| canvas.inspection_request);
        let Some(request) =
            request.filter(|request| display.held_recording_tick() == Some(request.tick))
        else {
            *last = None;
            *clearance = None;
            CANVAS.with_borrow_mut(|canvas| canvas.inspection_update = None);
            return;
        };
        let index = request.index as usize;
        let binding = links.iter().find(|(_, link)| link.index == index);
        let appearance = binding
            .map(|(link, binding)| inspector.appearance(link, binding.collider))
            .unwrap_or_default();
        let key = (request, appearance);
        if *last == Some(key) {
            return;
        }
        *last = Some(key);
        let part = display.recording_parts().nth(index);
        let sample = part.and_then(|(_, part)| {
            let (link, binding) = binding?;
            inspector.sample(link, binding.collider, &part.geometry, Affine3A::IDENTITY)
        });
        if let Some((entity, _)) = part
            && clearance
                .as_ref()
                .is_none_or(|prior| prior.tick != request.tick || prior.entity != entity)
        {
            let links_m = display
                .recording_parts()
                .enumerate()
                .filter(|(_, (vehicle, _))| *vehicle == entity)
                .map(|(index, (_, part))| {
                    let (_, binding) = links.iter().find(|(_, link)| link.index == index)?;
                    let pose = inspector.collider_affine(binding.collider)?;
                    display.collider_clearance_m(&part.geometry, pose)
                })
                .collect();
            *clearance = Some(VehicleClearance {
                tick: request.tick,
                entity: entity.to_owned(),
                links_m,
            });
        }
        let update = InspectionUpdate {
            index: request.index,
            tick: request.tick,
            collider_gap_m: sample
                .as_ref()
                .and_then(|sample| sample.collider_lowest_m)
                .and_then(|point| display.ground_gap_m(point)),
            visual_gap_m: sample
                .as_ref()
                .and_then(|sample| sample.visual_lowest_m)
                .and_then(|point| display.ground_gap_m(point)),
            sample,
            collider_clearances_m: part
                .and(clearance.as_ref())
                .map(|vehicle| vehicle.links_m.as_slice()),
        };
        CANVAS.with_borrow_mut(|canvas| {
            canvas.inspection_update = serde_json::to_string(&update).ok()
        });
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
                    Control::FocusVehicle(entity) => camera.toggle_focus(&display, entity),
                    Control::ResetCamera => camera.reset(),
                }
            }
        });
    }

    fn read_status(
        display: Res<Display>,
        camera: Res<ReplayCamera>,
        visuals: Res<LinkVisualStatus>,
    ) {
        CANVAS.with_borrow_mut(|canvas| {
            let mut status = display.status();
            status.visuals = *visuals;
            status.focused_vehicle = camera.focused_vehicle().map(str::to_owned);
            if canvas.status.as_ref() != Some(&status) {
                canvas.pending_status = serde_json::to_string(&status).ok();
                canvas.status = Some(status);
            }
        });
    }
}
