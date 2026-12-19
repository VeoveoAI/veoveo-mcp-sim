//! Run an admitted set of modules on Bevy's device, exchanging only bounded samples.
use super::browser::{begin_canvas, canvas_systems, canvas_window, stop_failed_renderer};
use base64::Engine as _;
use bevy::{
    app::PluginsState,
    prelude::*,
    render::{
        RenderApp, RenderPlugin,
        error_handler::RenderErrorHandler,
        renderer::{RenderAdapter, RenderDevice, RenderInstance, RenderQueue},
    },
};
use khal::backend::GpuBackend;
use serde::Deserialize;
use std::cell::RefCell;
use veoveo_mcp_sim::{
    api::{
        Digest,
        ground::GroundGrid,
        live::{LIVE_WINDOW_FRAMES, NEXUS_FRAME, ObservationState, ObservedRoute, RunObservations},
        vehicle::PropertyValue,
    },
    link_visuals::LinkVisualSource,
    physics_kernel::{
        Control, PhysicalWorld, TICKS_PER_SECOND, VehicleConfig, VehicleInput, browser,
        measurements::ClientMessage,
    },
    replay_viewer::{Display, ReplayScene},
};
use veoveo_types::TaskId;
use wasm_bindgen::{JsError, prelude::wasm_bindgen};

const MAX_CONFIGURATION_BYTES: usize = 3 * 1024 * 1024;

#[derive(Default)]
struct Executor {
    device: Option<(String, GpuBackend)>,
    preparing: Option<App>,
    unavailable: bool,
    physics: Option<App>,
    view: Option<RunObservations>,
    changed: bool,
}

thread_local! {
    static EXECUTOR: RefCell<Executor> = RefCell::new(Executor::default());
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Module {
    config: VehicleConfig,
    module: String,
    module_sha256: Digest,
    properties: Vec<PropertyValue>,
    #[serde(default)]
    visuals: std::collections::BTreeMap<String, Digest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldInput {
    ground: Option<GroundGrid>,
    vehicles: Vec<Module>,
}

#[derive(Resource)]
struct PendingStep {
    tick: u32,
    controls: Vec<Control>,
    submitted: Option<anyhow::Result<()>>,
}

fn submit_fixed(mut world: NonSendMut<PhysicalWorld>, mut step: ResMut<PendingStep>) {
    step.submitted = Some(
        world
            .apply_controls(&step.controls)
            .and_then(|()| world.submit_step(step.tick)),
    );
}

#[wasm_bindgen]
pub fn start_executor() -> Result<(), JsError> {
    begin_canvas()?;
    let mut app = App::new();
    LinkVisualSource::register_browser(&mut app);
    app.add_plugins(DefaultPlugins.set(canvas_window()).set(RenderPlugin {
        render_creation: browser::settings().into(),
        ..default()
    }))
    .add_plugins(ReplayScene {
        canvas_hud: false,
        deferred_display: true,
    })
    .add_systems(First, install_display)
    .add_systems(Update, canvas_systems())
    .insert_resource(RenderErrorHandler(stop_failed_renderer));
    EXECUTOR.with_borrow_mut(|executor| executor.preparing = Some(app));
    Ok(())
}

fn acquire_device(app: &App) -> Option<(String, GpuBackend)> {
    let render = app.get_sub_app(RenderApp)?.world();
    let instance = render.get_resource::<RenderInstance>()?;
    let adapter = render.get_resource::<RenderAdapter>()?;
    let device = render.get_resource::<RenderDevice>()?;
    let queue = render.get_resource::<RenderQueue>()?;
    let backend = browser::backend(instance, adapter, device, queue).ok()?;
    let info = adapter.get_info();
    let limits = device.wgpu_device().limits();
    let tag = format!(
        "{}:{}:{}:{}:{}",
        info.vendor,
        info.device,
        info.name,
        limits.max_compute_workgroup_storage_size,
        limits.max_storage_buffers_per_shader_stage
    );
    Some((tag, backend))
}

#[wasm_bindgen]
pub fn executor_device() -> Result<Option<String>, JsError> {
    let unavailable = || JsError::new("The executing WebGPU device is unavailable");
    let preparing = EXECUTOR.with_borrow_mut(|executor| executor.preparing.take());
    let Some(mut app) = preparing else {
        return EXECUTOR.with_borrow(|executor| {
            if executor.unavailable {
                return Err(unavailable());
            }
            Ok(executor.device.as_ref().map(|(tag, _)| tag.clone()))
        });
    };
    // Bevy completes the automatic renderer future on the JS event loop. Finish
    // the same App here so the handshake is independent of winit's first update.
    if app.plugins_state() != PluginsState::Ready {
        EXECUTOR.with_borrow_mut(|executor| executor.preparing = Some(app));
        return Ok(None);
    }
    app.finish();
    let Some(device) = acquire_device(&app) else {
        EXECUTOR.with_borrow_mut(|executor| executor.unavailable = true);
        return Err(unavailable());
    };
    let tag = device.0.clone();
    app.cleanup();
    EXECUTOR.with_borrow_mut(|executor| executor.device = Some(device));
    app.run();
    Ok(Some(tag))
}

#[wasm_bindgen]
pub fn executor_cancel_startup() {
    let pending = EXECUTOR.with_borrow_mut(|executor| executor.preparing.take());
    drop(pending);
}

#[wasm_bindgen]
pub async fn executor_open(run: String, input: String) -> Result<String, JsError> {
    let run = TaskId::parse(&run)?;
    if input.len() > MAX_CONFIGURATION_BYTES {
        return Err(JsError::new(
            "The admitted world exceeds its browser input limit",
        ));
    }
    let WorldInput {
        ground,
        vehicles: modules,
    } = serde_json::from_str(&input)?;
    if !(1..=4).contains(&modules.len()) {
        return Err(JsError::new("Invalid admitted vehicle count"));
    }
    let bytes = modules
        .iter()
        .map(|entry| base64::engine::general_purpose::STANDARD.decode(&entry.module))
        .collect::<Result<Vec<_>, _>>()?;
    let inputs = modules
        .iter()
        .zip(&bytes)
        .map(|(entry, bytes)| VehicleInput {
            config: entry.config.clone(),
            module: bytes,
            module_sha256: &entry.module_sha256,
            properties: &entry.properties,
            visuals: &entry.visuals,
        })
        .collect();
    let backend = EXECUTOR
        .with_borrow_mut(|executor| executor.device.take().map(|(_, backend)| backend))
        .ok_or_else(|| JsError::new("The browser does not have an available WebGPU device"))?;
    let world = PhysicalWorld::from_modules(backend, inputs, ground.clone())
        .await
        .map_err(js_failure)?;
    let frame = world.observation();
    let text = serde_json::to_string(&ClientMessage::Measure(frame.clone().into()))?;
    let vehicles = world.observed_vehicles();
    let routes = vehicles
        .iter()
        .map(|vehicle| ObservedRoute {
            entity: vehicle.entity.clone(),
            effective_tick: 0,
            destination_xz_m: vehicle.destination_xz_m,
        })
        .collect();
    let mut physics = App::new();
    physics
        .insert_non_send(world)
        .add_systems(FixedUpdate, submit_fixed);
    EXECUTOR.with_borrow_mut(|executor| {
        executor.view = Some(RunObservations {
            run,
            frame: NEXUS_FRAME.to_owned(),
            state: ObservationState::Advancing,
            ticks_per_second: TICKS_PER_SECOND,
            meaning: None,
            geographic_anchor: None,
            ground,
            vehicles,
            first_tick: Some(0),
            last_tick: Some(0),
            frames: vec![frame],
            routes,
        });
        executor.physics = Some(physics);
        executor.changed = true;
    });
    Ok(text)
}

#[wasm_bindgen]
pub async fn executor_step(tick: u32, input: String) -> Result<String, JsError> {
    if input.len() > 4096 {
        return Err(JsError::new(
            "The next physics command exceeds its input limit",
        ));
    }
    let controls: Vec<Control> = serde_json::from_str(&input)?;
    let mut physics = EXECUTOR
        .with_borrow_mut(|executor| {
            (!executor.unavailable)
                .then(|| executor.physics.take())
                .flatten()
        })
        .ok_or_else(|| JsError::new("The executing world is unavailable"))?;
    physics.insert_resource(PendingStep {
        tick,
        controls,
        submitted: None,
    });
    physics.world_mut().run_schedule(FixedUpdate);
    let step = physics
        .world_mut()
        .remove_resource::<PendingStep>()
        .expect("the executing step is installed");
    step.submitted
        .expect("Bevy ran the fixed step")
        .map_err(js_failure)?;
    let mut world = physics
        .world_mut()
        .remove_non_send::<PhysicalWorld>()
        .expect("the world is installed");
    let frame = world.collect_step().await.map_err(js_failure)?;
    physics.insert_non_send(world);
    let text = serde_json::to_string(&ClientMessage::Measure(frame.clone().into()))?;
    EXECUTOR.with_borrow_mut(|executor| {
        if let Some(view) = &mut executor.view {
            update_controls(view, tick, &step.controls);
            view.frames.push(frame);
            if view.frames.len() > LIVE_WINDOW_FRAMES {
                view.frames.remove(0);
            }
            view.first_tick = view.frames.first().map(|frame| frame.tick);
            view.last_tick = Some(tick);
        }
        executor.physics = Some(physics);
        executor.changed = true;
    });
    Ok(text)
}

#[wasm_bindgen]
pub fn executor_finish(input: &str) -> Result<(), JsError> {
    let controls: Vec<Control> = serde_json::from_str(input)?;
    EXECUTOR.with_borrow_mut(|executor| {
        if let Some(view) = &mut executor.view {
            update_controls(view, view.last_tick.unwrap_or(0), &controls);
            view.state = ObservationState::Stopped;
        }
        executor.physics = None;
        executor.changed = true;
    });
    Ok(())
}

fn update_controls(view: &mut RunObservations, tick: u32, controls: &[Control]) {
    for (vehicle, control) in view.vehicles.iter_mut().zip(controls) {
        if vehicle.entity != control.entity {
            continue;
        }
        if vehicle.destination_xz_m != control.destination_xz_m {
            view.routes.push(ObservedRoute {
                entity: vehicle.entity.clone(),
                effective_tick: tick,
                destination_xz_m: control.destination_xz_m,
            });
            vehicle.destination_xz_m = control.destination_xz_m;
        }
        vehicle.observed_tick = control.observed_tick;
    }
}

fn install_display(mut commands: Commands, display: Option<ResMut<Display>>) {
    EXECUTOR.with_borrow_mut(|executor| {
        if !std::mem::take(&mut executor.changed) {
            return;
        }
        let Some(view) = executor.view.clone() else {
            return;
        };
        if let Some(mut display) = display {
            display.observe(Some(view), executor.unavailable);
        } else {
            commands.insert_resource(Display::live(view));
        }
    });
}

fn js_failure(_: anyhow::Error) -> JsError {
    JsError::new("Nexus could not execute this browser world")
}
