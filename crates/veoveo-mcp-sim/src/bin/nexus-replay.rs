//! Local metre-space rendering of a retained Nexus recording.
use bevy::prelude::*;
use std::{fs::File, io::Read, path::PathBuf};
use veoveo_mcp_sim::api::replay::{MAX_RECORDING_BYTES, Replay};

const ROVER_COLORS: [Color; 4] = [
    Color::srgb(0.16, 0.80, 0.71),
    Color::srgb(0.98, 0.58, 0.22),
    Color::srgb(0.55, 0.71, 1.0),
    Color::srgb(0.94, 0.53, 0.73),
];

#[derive(Resource)]
struct Playback {
    replay: Replay,
    sample: f64,
    playing: bool,
}

impl Playback {
    fn tick(&self) -> u32 {
        self.sample.floor() as u32
    }

    fn seek(&mut self, tick: u32) {
        self.playing = false;
        self.sample = f64::from(tick.min(self.replay.last_tick()));
    }
}

#[derive(Component)]
struct Rover(usize);

#[derive(Component)]
struct Status;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: nexus-replay <recording.json>")?;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_RECORDING_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let replay = Replay::read(&bytes)?;
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Sim delivery replay".into(),
                resolution: (1140, 760).into(),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(Playback {
            replay,
            sample: 0.0,
            playing: false,
        })
        .insert_resource(ClearColor(Color::srgb(0.055, 0.080, 0.10)))
        .add_systems(Startup, setup)
        .add_systems(Update, (input, advance, draw).chain())
        .run();
    Ok(())
}

fn setup(
    mut commands: Commands,
    playback: Res<Playback>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mut minimum = Vec2::splat(f32::INFINITY);
    let mut maximum = Vec2::splat(f32::NEG_INFINITY);
    for position in playback
        .replay
        .vehicles
        .iter()
        .flat_map(|vehicle| [vehicle.start_xz_m, vehicle.destination_xz_m])
        .chain(
            playback
                .replay
                .reroutes
                .iter()
                .map(|change| change.destination_xz_m),
        )
    {
        let point = Vec2::from_array(position);
        minimum = minimum.min(point);
        maximum = maximum.max(point);
    }
    let centre = (maximum + minimum) * 0.5;
    let distance = (maximum - minimum).max_element().max(8.0);
    let target = Vec3::new(centre.x, 0.0, centre.y);
    commands.spawn((
        Camera3d::default(),
        Transform::from_translation(target + Vec3::new(0.48, 0.95, 0.85) * distance)
            .looking_at(target, Vec3::Y),
    ));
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
    for (index, vehicle) in playback.replay.vehicles.iter().enumerate() {
        let half = Vec3::from_array(vehicle.half_extents_m);
        commands.spawn((
            Rover(index),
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
        Node {
            position_type: PositionType::Absolute,
            bottom: px(20), left: px(20),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(px(16)), row_gap: px(8), ..default()
        },
        BackgroundColor(Color::srgba(0.035, 0.06, 0.08, 0.95)),
        children![
            (Text::new(""), TextFont::from_font_size(18.0), TextColor(Color::WHITE), Status),
            (Text::new("Space  Play/pause     ← / →  Step one tick     PgUp / PgDn  Seek one second\nHome / End  Start or end     D  Next delivery"),
             TextFont::from_font_size(14.0), TextColor(Color::srgb(0.73, 0.81, 0.85))),
        ],
    ));
}

fn input(keys: Res<ButtonInput<KeyCode>>, mut playback: ResMut<Playback>) {
    if keys.just_pressed(KeyCode::Space) {
        if playback.tick() == playback.replay.last_tick() {
            playback.seek(0);
        }
        playback.playing = !playback.playing;
    }
    let tick = playback.tick();
    let second = playback.replay.ticks_per_second;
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
        Some(playback.replay.last_tick())
    } else if keys.just_pressed(KeyCode::KeyD) {
        playback
            .replay
            .deliveries
            .iter()
            .filter(|delivery| delivery.tick > tick)
            .map(|delivery| delivery.tick)
            .min()
            .or_else(|| {
                playback
                    .replay
                    .deliveries
                    .first()
                    .map(|delivery| delivery.tick)
            })
    } else {
        None
    };
    if let Some(tick) = target {
        playback.seek(tick);
    }
}

fn advance(time: Res<Time>, mut playback: ResMut<Playback>) {
    if playback.playing {
        playback.sample += time.delta_secs_f64() * f64::from(playback.replay.ticks_per_second);
        let last = playback.replay.last_tick();
        if playback.sample >= f64::from(last) {
            playback.seek(last);
        }
    }
}

fn draw(
    playback: Res<Playback>,
    mut rovers: Query<(&Rover, &mut Transform)>,
    mut labels: Query<&mut Text, With<Status>>,
    mut gizmos: Gizmos,
) {
    let tick = playback.tick();
    let replay = &playback.replay;
    let frame = replay.frame(tick);
    for (rover, mut transform) in &mut rovers {
        let pose = &frame.poses[rover.0];
        transform.translation = Vec3::from_array(pose.translation_m);
        transform.rotation = Quat::from_array(pose.rotation_xyzw);
    }
    for (index, vehicle) in replay.vehicles.iter().enumerate() {
        let [x, z] = replay.destination(vehicle, tick);
        let [sx, sz] = vehicle.start_xz_m;
        let color = ROVER_COLORS[index];
        gizmos.line(Vec3::new(sx, 0.025, sz), Vec3::new(x, 0.025, z), color);
        gizmos.line(Vec3::new(x, 0.025, z), Vec3::new(x, 0.48, z), color);
    }
    if !playback.is_changed() {
        return;
    }
    let status = if playback.playing {
        "Playing"
    } else {
        "Paused"
    };
    let deliveries = replay
        .vehicles
        .iter()
        .map(|vehicle| {
            match replay
                .deliveries
                .iter()
                .find(|delivery| delivery.entity == vehicle.entity)
            {
                Some(delivery) if delivery.tick <= tick => {
                    format!("{} delivered at {}", delivery.entity, delivery.tick)
                }
                _ if tick == replay.last_tick() => format!("{} stopped", vehicle.entity),
                _ => format!("{} en route", vehicle.entity),
            }
        })
        .collect::<Vec<_>>()
        .join("   ");
    for mut label in &mut labels {
        label.0 = format!(
            "{status}     Tick {tick} / {}\nRun {}\n{deliveries}",
            replay.last_tick(),
            replay.invocation
        );
    }
}
