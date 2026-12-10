//! Local metre-space rendering of a retained Nexus recording.
#[path = "nexus-replay/follow.rs"]
mod follow;
#[path = "nexus-replay/framing.rs"]
mod framing;

use bevy::{core_pipeline::tonemapping::Tonemapping, prelude::*};
use clap::Parser;
use follow::Follow;
use framing::CourseBounds;
use std::{fs::File, io::Read, path::PathBuf};
use veoveo_mcp_sim::api::assembly::{PartGeometry, PartLayout};
use veoveo_mcp_sim::api::live::{LiveCursor, ObservationFrame, ObservationState};
use veoveo_mcp_sim::api::replay::{MAX_RECORDING_BYTES, Replay};

const ROVER_COLORS: [Color; 4] = [
    Color::srgb(0.16, 0.80, 0.71),
    Color::srgb(0.98, 0.58, 0.22),
    Color::srgb(0.55, 0.71, 1.0),
    Color::srgb(0.94, 0.53, 0.73),
];

#[derive(Parser)]
#[command(group(clap::ArgGroup::new("source").required(true).args(["recording", "task"])))]
struct Args {
    /// A downloaded Nexus pose recording.
    recording: Option<PathBuf>,
    /// Follow a running canonical Hub Task instead of a downloaded recording.
    #[arg(long)]
    task: Option<String>,
    /// The Hub whose CLI sign-in will be used for live follow.
    #[arg(long, env = "VEOVEO_HUB")]
    hub: Option<url::Url>,
    /// The profile of the stored CLI sign-in.
    #[arg(long, default_value = "local")]
    profile: veoveo_hub_sdk::HubProfileId,
}

#[derive(Resource)]
struct Display {
    source: Source,
    sample: f64,
    playing: bool,
    live_cursor: LiveCursor,
}

enum Source {
    Recording(Replay),
    Live(Follow),
}

struct Layout<'a> {
    entity: &'a str,
    half_extents_m: [f32; 3],
    start_xz_m: [f32; 2],
    destination_xz_m: Option<[f32; 2]>,
    delivered_tick: Option<u32>,
    parts: &'a [PartLayout],
}

impl Display {
    fn tick(&self) -> u32 {
        match &self.source {
            Source::Recording(_) => self.sample.floor() as u32,
            Source::Live(_) => self.frame().tick,
        }
    }

    fn seek(&mut self, tick: u32, last: u32) {
        self.playing = false;
        self.sample = f64::from(tick.min(last));
    }

    fn frame(&self) -> &ObservationFrame {
        match &self.source {
            Source::Recording(replay) => replay.frame(self.tick()),
            Source::Live(follow) => {
                self.live_cursor
                    .select(&follow.observation)
                    .expect("initial live frame")
                    .frame
            }
        }
    }

    fn layouts(&self) -> Vec<Layout<'_>> {
        match &self.source {
            Source::Recording(replay) => replay
                .vehicles
                .iter()
                .map(|vehicle| Layout {
                    entity: &vehicle.entity,
                    half_extents_m: vehicle.half_extents_m,
                    start_xz_m: vehicle.start_xz_m,
                    destination_xz_m: Some(replay.destination(vehicle, self.tick())),
                    delivered_tick: replay
                        .deliveries
                        .iter()
                        .find(|event| event.entity == vehicle.entity)
                        .map(|event| event.tick),
                    parts: &vehicle.parts,
                })
                .collect(),
            Source::Live(follow) => follow
                .observation
                .vehicles
                .iter()
                .map(|vehicle| Layout {
                    entity: &vehicle.entity,
                    half_extents_m: vehicle.half_extents_m,
                    start_xz_m: vehicle.start_xz_m,
                    destination_xz_m: follow.observation.destination(vehicle, self.tick()),
                    delivered_tick: vehicle.delivered_tick,
                    parts: &vehicle.parts,
                })
                .collect(),
        }
    }
}

#[derive(Component)]
enum RenderPose {
    Chassis(usize),
    Link(usize),
}

#[derive(Component)]
struct Status;

#[derive(Component)]
struct ReplayHud;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let source = if let Some(path) = args.recording {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_RECORDING_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Source::Recording(Replay::read(&bytes)?)
    } else {
        let hub = args.hub.ok_or("--task requires --hub or VEOVEO_HUB")?;
        Source::Live(Follow::open(
            hub,
            args.profile,
            args.task.expect("one viewing source"),
        )?)
    };
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Sim delivery replay".into(),
                resolution: (1140, 760).into(),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(Display {
            source,
            sample: 0.0,
            playing: false,
            live_cursor: LiveCursor::default(),
        })
        .insert_resource(ClearColor(Color::srgb(0.055, 0.080, 0.10)))
        .add_systems(Startup, setup)
        .add_systems(Update, (input, advance, draw, fit_camera).chain())
        .run();
    Ok(())
}

fn setup(
    mut commands: Commands,
    display: Res<Display>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mut minimum = Vec2::splat(f32::INFINITY);
    let mut maximum = Vec2::splat(f32::NEG_INFINITY);
    let layouts = display.layouts();
    let reroutes = match &display.source {
        Source::Recording(replay) => replay.reroutes.as_slice(),
        _ => &[],
    };
    for position in layouts
        .iter()
        .flat_map(|vehicle| std::iter::once(vehicle.start_xz_m).chain(vehicle.destination_xz_m))
        .chain(reroutes.iter().map(|change| change.destination_xz_m))
    {
        let point = Vec2::from_array(position);
        minimum = minimum.min(point);
        maximum = maximum.max(point);
    }
    let centre = (maximum + minimum) * 0.5;
    let distance = (maximum - minimum).max_element().max(8.0);
    let target = Vec3::new(centre.x, 0.0, centre.y);
    let camera = Transform::from_translation(target + Vec3::new(0.48, 0.95, 0.85) * distance)
        .looking_at(target, Vec3::Y);
    let mut bounds = CourseBounds::new(camera.rotation);
    bounds.include_routes(&layouts);
    for reroute in reroutes {
        bounds.include_destination(reroute.destination_xz_m);
    }
    match &display.source {
        Source::Recording(replay) => {
            for tick in 0..=replay.last_tick() {
                bounds.include_frame(&layouts, replay.frame(tick));
            }
        }
        Source::Live(_) => bounds.include_frame(&layouts, display.frame()),
    }
    commands.insert_resource(bounds);
    commands.spawn((Camera3d::default(), Tonemapping::ReinhardLuminance, camera));
    commands.spawn((
        DirectionalLight {
            illuminance: 13_000.0,
            ..default()
        },
        Transform::from_xyz(-4.0, 9.0, -2.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Mesh3d(
            meshes.add(
                Plane3d::default()
                    .mesh()
                    .size(distance * 3.0, distance * 3.0),
            ),
        ),
        MeshMaterial3d(materials.add(Color::srgb(0.12, 0.17, 0.19))),
        Transform::from_translation(target),
    ));
    let mut part_index = 0;
    for (index, vehicle) in layouts.iter().enumerate() {
        if !vehicle.parts.is_empty() {
            for part in vehicle.parts {
                let (mesh, color) = match part.geometry {
                    PartGeometry::Cuboid { half_extents_m } => (
                        meshes.add(Cuboid::from_size(Vec3::from_array(half_extents_m) * 2.0)),
                        ROVER_COLORS[index],
                    ),
                    PartGeometry::Cylinder {
                        radius_m,
                        half_length_m,
                    } => (
                        meshes.add(Cylinder::new(radius_m, half_length_m * 2.0)),
                        Color::srgb(0.22, 0.25, 0.29),
                    ),
                };
                commands.spawn((
                    RenderPose::Link(part_index),
                    Transform::default(),
                    Visibility::default(),
                    children![(
                        Mesh3d(mesh),
                        MeshMaterial3d(materials.add(color)),
                        Transform::from_translation(Vec3::from_array(
                            part.collider_pose.translation_m
                        ))
                        .with_rotation(Quat::from_array(part.collider_pose.rotation_xyzw)),
                    )],
                ));
                part_index += 1;
            }
            continue;
        }
        let half = Vec3::from_array(vehicle.half_extents_m);
        commands.spawn((
            RenderPose::Chassis(index),
            Mesh3d(meshes.add(Cuboid::from_size(half * 2.0))),
            MeshMaterial3d(materials.add(ROVER_COLORS[index])),
            Transform::default(),
            children![(
                Mesh3d(meshes.add(Cuboid::new(half.x, half.y * 0.6, half.z * 0.2))),
                MeshMaterial3d(materials.add(Color::srgb(0.97, 0.98, 0.96))),
                Transform::from_xyz(0.0, half.y, -half.z * 0.65),
            )],
        ));
    }
    commands.spawn((
        ReplayHud,
        Node {
            position_type: PositionType::Absolute,
            bottom: px(20), left: px(20),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(px(16)), row_gap: px(8), ..default()
        },
        BackgroundColor(Color::srgba(0.035, 0.06, 0.08, 0.95)),
        children![
            (Text::new(""), TextFont::from_font_size(18.0), TextColor(Color::WHITE), Status),
            (Text::new(match &display.source {
                Source::Recording(_) => "Space  Play/pause     Left/Right  Step one tick     PgUp / PgDn  Seek one second\nHome / End  Start or end     D  Next delivery",
                Source::Live(_) => "Space  Hold/resume live     Left/Right  Step one tick     PgUp / PgDn  Seek one second\nHome  Oldest observed tick     End  Resume live",
            }),
             TextFont::from_font_size(14.0), TextColor(Color::srgb(0.73, 0.81, 0.85))),
        ],
    ));
}

fn fit_camera(
    display: Res<Display>,
    mut bounds: ResMut<CourseBounds>,
    mut cameras: Query<(&Camera, &mut Transform, &mut Projection), With<Camera3d>>,
    hud: Query<(&ComputedNode, &UiGlobalTransform), With<ReplayHud>>,
) {
    if matches!(&display.source, Source::Live(follow) if !follow.unavailable) {
        let layouts = display.layouts();
        bounds.include_routes(&layouts);
        bounds.include_frame(&layouts, display.frame());
    }
    let (Ok((camera, mut transform, mut projection)), Ok((panel, panel_transform))) =
        (cameras.single_mut(), hud.single())
    else {
        return;
    };
    let (Some(size), Projection::Perspective(perspective)) =
        (camera.physical_target_size(), &*projection)
    else {
        return;
    };
    let size = size.as_vec2();
    // The computed UI centre and size are in physical pixels of this target.
    // After startup or a resize Bevy supplies the updated layout on its next frame.
    let hud_top = if panel.is_empty() {
        size.y
    } else {
        panel_transform.translation.y - 0.5 * panel.size().y
    };
    if let Some(fit) = bounds.fit(size, hud_top, perspective.fov) {
        if transform.translation != fit.translation {
            transform.translation = fit.translation;
        }
        let far = 1000.0_f32.max(fit.far);
        if perspective.far != far
            && let Projection::Perspective(perspective) = &mut *projection
        {
            perspective.far = far;
        }
    }
}

fn input(keys: Res<ButtonInput<KeyCode>>, mut display: ResMut<Display>) {
    let display = display.as_mut();
    if let Source::Live(follow) = &display.source {
        let observations = &follow.observation;
        let Some(selection) = display.live_cursor.select(observations) else {
            return;
        };
        let tick = selection.frame.tick;
        let second = observations.ticks_per_second;
        let target = if keys.just_pressed(KeyCode::ArrowLeft) {
            Some(tick.saturating_sub(1))
        } else if keys.just_pressed(KeyCode::ArrowRight) {
            Some(tick + 1)
        } else if keys.just_pressed(KeyCode::PageUp) {
            Some(tick.saturating_sub(second))
        } else if keys.just_pressed(KeyCode::PageDown) {
            Some(tick + second)
        } else if keys.just_pressed(KeyCode::Home) {
            observations.first_tick
        } else {
            None
        };
        if let Some(target) = target {
            display.live_cursor.seek(observations, target);
        } else if keys.just_pressed(KeyCode::Space) {
            display.live_cursor.toggle(observations);
        } else if keys.just_pressed(KeyCode::End) {
            display.live_cursor = LiveCursor::Following;
        }
        return;
    }
    let Source::Recording(replay) = &display.source else {
        return;
    };
    let tick = display.tick();
    let last = replay.last_tick();
    let second = replay.ticks_per_second;
    let target = if keys.just_pressed(KeyCode::ArrowLeft) {
        Some(tick.saturating_sub(1))
    } else if keys.just_pressed(KeyCode::ArrowRight) {
        Some(tick + 1)
    } else if keys.just_pressed(KeyCode::PageUp) {
        Some(tick.saturating_sub(second))
    } else if keys.just_pressed(KeyCode::PageDown) {
        Some(tick + second)
    } else if keys.just_pressed(KeyCode::Home) {
        Some(0)
    } else if keys.just_pressed(KeyCode::End) {
        Some(last)
    } else if keys.just_pressed(KeyCode::KeyD) {
        replay
            .deliveries
            .iter()
            .filter(|event| event.tick > tick)
            .map(|event| event.tick)
            .min()
            .or_else(|| replay.deliveries.first().map(|event| event.tick))
    } else {
        None
    };
    if let Some(target) = target {
        display.seek(target, last);
    } else if keys.just_pressed(KeyCode::Space) {
        if tick == last {
            display.seek(0, last);
        }
        display.playing = !display.playing;
    }
}

fn advance(time: Res<Time>, mut display: ResMut<Display>) {
    let display = display.as_mut();
    match &mut display.source {
        Source::Live(follow) => follow.refresh(),
        Source::Recording(replay) if display.playing => {
            display.sample += time.delta_secs_f64() * f64::from(replay.ticks_per_second);
            let last = replay.last_tick();
            if display.sample >= f64::from(last) {
                display.seek(last, last);
            }
        }
        Source::Recording(_) => {}
    }
}

fn draw(
    display: Res<Display>,
    mut rovers: Query<(&RenderPose, &mut Transform, &mut Visibility)>,
    mut labels: Query<&mut Text, With<Status>>,
    mut gizmos: Gizmos,
) {
    let tick = display.tick();
    let frame = display.frame();
    let unavailable = matches!(&display.source, Source::Live(follow) if follow.unavailable);
    for (rover, mut transform, mut visibility) in &mut rovers {
        *visibility = if unavailable {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        let sample = match *rover {
            RenderPose::Chassis(index) => frame
                .poses
                .get(index)
                .map(|pose| (pose.translation_m, pose.rotation_xyzw)),
            RenderPose::Link(index) => frame
                .part_poses
                .get(index)
                .map(|pose| (pose.translation_m, pose.rotation_xyzw)),
        };
        if let Some((translation, rotation)) = sample {
            transform.translation = Vec3::from_array(translation);
            transform.rotation = Quat::from_array(rotation);
        } else {
            *visibility = Visibility::Hidden;
        }
    }
    let vehicles = display.layouts();
    if !unavailable {
        for (index, vehicle) in vehicles.iter().enumerate() {
            let Some([x, z]) = vehicle.destination_xz_m else {
                continue;
            };
            let [sx, sz] = vehicle.start_xz_m;
            let color = ROVER_COLORS[index];
            gizmos.line(Vec3::new(sx, 0.025, sz), Vec3::new(x, 0.025, z), color);
            gizmos.line(Vec3::new(x, 0.025, z), Vec3::new(x, 0.48, z), color);
        }
    }
    let (run, span, stopped) = match &display.source {
        Source::Recording(replay) => {
            let playing = if display.playing { "Playing" } else { "Paused" };
            (
                replay.invocation,
                format!("{playing}     Tick {tick} / {}", replay.last_tick()),
                tick == replay.last_tick(),
            )
        }
        Source::Live(follow) => {
            let stopped = follow.observation.state == ObservationState::Stopped;
            let state = match (stopped, display.live_cursor) {
                (true, _) => "Stopped",
                (false, LiveCursor::Following) => "Live",
                (false, LiveCursor::Held(_)) => "Held",
            };
            let newest = follow.observation.last_tick.expect("initial live frame");
            let dropped = display
                .live_cursor
                .select(&follow.observation)
                .and_then(|selected| selected.dropped_tick)
                .map_or_else(String::new, |lost| {
                    format!("     Tick {lost} dropped from the window")
                });
            (
                follow.observation.run,
                format!("{state}     Tick {tick} / {newest}{dropped}"),
                stopped,
            )
        }
    };
    let deliveries = vehicles
        .iter()
        .map(|vehicle| match vehicle.delivered_tick {
            Some(delivered) if delivered <= tick => {
                format!("{} delivered at {delivered}", vehicle.entity)
            }
            _ if stopped => format!("{} stopped", vehicle.entity),
            _ => format!("{} en route", vehicle.entity),
        })
        .collect::<Vec<_>>()
        .join("   ");
    let status = if unavailable {
        "Live observations are unavailable".to_owned()
    } else {
        format!("{span}\nRun {run}\n{deliveries}")
    };
    for mut label in &mut labels {
        if label.0 != status {
            label.0.clone_from(&status);
        }
    }
}
