//! The shared desktop and WebGPU replay scene.
mod framing;

use crate::api::assembly::{PartGeometry, PartLayout};
use crate::api::ground::GroundGrid;
use crate::api::live::{LiveCursor, ObservationFrame, ObservationState, RunObservations};
use crate::api::replay::Replay;
use crate::link_visuals::{
    self, LinkAppearance, LinkInspector, LinkVisualPlugin, LinkVisualSource, LinkVisualStatus,
};
use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::Aabb,
    core_pipeline::tonemapping::Tonemapping,
    light::CascadeShadowConfigBuilder,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use framing::CourseBounds;
use std::collections::HashMap;

const ROVER_COLORS: [Color; 4] = [
    Color::srgb(0.16, 0.80, 0.71),
    Color::srgb(0.98, 0.58, 0.22),
    Color::srgb(0.55, 0.71, 1.0),
    Color::srgb(0.94, 0.53, 0.73),
];

#[derive(Resource)]
pub struct Display {
    source: Source,
    sample: f64,
    playing: bool,
    live_cursor: LiveCursor,
}

enum Source {
    Recording(Replay),
    Live(LiveDisplay),
}

struct LiveDisplay {
    observation: RunObservations,
    unavailable: bool,
}

/// The same scene and clock on desktop and in the browser's canvas.
pub struct ReplayScene {
    pub canvas_hud: bool,
    pub deferred_display: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SystemSet)]
pub struct ReplayFrame;

impl Plugin for ReplayScene {
    fn build(&self, app: &mut App) {
        app.insert_resource(ClearColor(Color::srgb(0.055, 0.080, 0.10)))
            .init_resource::<ReplayCamera>()
            .add_plugins(LinkVisualPlugin)
            .add_systems(
                Update,
                (advance, draw, fit_camera)
                    .chain()
                    .in_set(ReplayFrame)
                    .run_if(resource_exists::<CourseBounds>),
            );
        if self.deferred_display {
            app.add_systems(
                PreUpdate,
                setup
                    .run_if(resource_exists::<Display>)
                    .run_if(|bounds: Option<Res<CourseBounds>>| bounds.is_none()),
            );
        } else {
            app.add_systems(Startup, setup);
        }
        if self.canvas_hud {
            app.add_systems(Startup, setup_hud)
                .add_systems(Update, desktop_input.before(ReplayFrame));
        }
    }
}

pub enum PlaybackControl {
    Toggle,
    Seek(u32),
    SeekExact(u32),
    Step(i32),
    Second(i32),
    First,
    Last,
    NextObservation,
}

#[derive(PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackStatus {
    tick: u32,
    first_tick: u32,
    last_tick: u32,
    playing: bool,
    stopped: bool,
    dropped_tick: Option<u32>,
    meaning: Option<crate::api::ObservationMeaning>,
    vehicles: Vec<VehicleStatus>,
    pub visuals: LinkVisualStatus,
    pub focused_vehicle: Option<String>,
}

#[derive(PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct VehicleStatus {
    entity: String,
    observed_tick: Option<u32>,
}

struct Layout<'a> {
    entity: &'a str,
    half_extents_m: [f32; 3],
    start_xz_m: [f32; 2],
    destination_xz_m: Option<[f32; 2]>,
    observed_tick: Option<u32>,
    parts: &'a [PartLayout],
}

impl Display {
    pub fn recording(
        replay: Replay,
        tick: u32,
    ) -> Result<Self, crate::api::replay::RecordingError> {
        if tick > replay.last_tick() {
            return Err(crate::api::replay::RecordingError::Contract);
        }
        Ok(Self {
            source: Source::Recording(replay),
            sample: f64::from(tick),
            playing: false,
            live_cursor: LiveCursor::default(),
        })
    }

    pub fn live(observation: RunObservations) -> Self {
        Self {
            source: Source::Live(LiveDisplay {
                observation,
                unavailable: false,
            }),
            sample: 0.0,
            playing: false,
            live_cursor: LiveCursor::default(),
        }
    }

    /// Keep the latest valid window, and clear its visual authority after a refusal.
    pub fn observe(&mut self, update: Option<RunObservations>, unavailable: bool) {
        let Source::Live(live) = &mut self.source else {
            return;
        };
        live.unavailable |= unavailable;
        if !live.unavailable
            && let Some(update) = update
        {
            live.unavailable = !live.observation.update_window(update);
        }
    }

    pub fn status(&self) -> PlaybackStatus {
        let (first_tick, last_tick, playing, stopped) = match &self.source {
            Source::Recording(replay) => (
                0,
                replay.last_tick(),
                self.playing,
                self.tick() == replay.last_tick(),
            ),
            Source::Live(live) => (
                live.observation.first_tick.unwrap_or(0),
                live.observation.last_tick.unwrap_or(0),
                self.live_cursor == LiveCursor::Following
                    && live.observation.state != ObservationState::Stopped,
                live.observation.state == ObservationState::Stopped,
            ),
        };
        PlaybackStatus {
            tick: self.tick(),
            first_tick,
            last_tick,
            playing,
            stopped,
            dropped_tick: match &self.source {
                Source::Recording(_) => None,
                Source::Live(live) => self
                    .live_cursor
                    .select(&live.observation)
                    .and_then(|sample| sample.dropped_tick),
            },
            meaning: match &self.source {
                Source::Recording(replay) => Some(replay.meaning().clone()),
                Source::Live(live) => live.observation.meaning.clone(),
            },
            vehicles: self
                .layouts()
                .into_iter()
                .map(|vehicle| VehicleStatus {
                    entity: vehicle.entity.to_owned(),
                    observed_tick: vehicle.observed_tick,
                })
                .collect(),
            visuals: LinkVisualStatus::default(),
            focused_vehicle: None,
        }
    }

    pub fn control(&mut self, control: PlaybackControl) {
        use PlaybackControl::*;
        let tick = self.tick();
        match &self.source {
            Source::Recording(replay) => {
                let last = replay.last_tick();
                let target = match control {
                    Toggle => {
                        if tick == last {
                            self.seek(0, last);
                        }
                        self.playing = !self.playing && last > 0;
                        return;
                    }
                    Seek(target) => target,
                    SeekExact(target) if target <= last => target,
                    SeekExact(_) => return,
                    Step(delta) => tick.saturating_add_signed(delta),
                    Second(delta) => tick.saturating_add_signed(
                        delta.saturating_mul(replay.ticks_per_second as i32),
                    ),
                    First => 0,
                    Last => last,
                    NextObservation => {
                        let Some(next) = replay
                            .observations
                            .iter()
                            .map(|delivery| delivery.tick)
                            .filter(|at| *at > tick)
                            .min()
                            .or_else(|| replay.observations.first().map(|delivery| delivery.tick))
                        else {
                            return;
                        };
                        next
                    }
                };
                self.seek(target, last);
            }
            Source::Live(live) => {
                let window = &live.observation;
                let target = match control {
                    Toggle => {
                        self.live_cursor.toggle(window);
                        return;
                    }
                    Seek(target) => target,
                    SeekExact(target) => {
                        if window
                            .frames
                            .binary_search_by_key(&target, |frame| frame.tick)
                            .is_err()
                        {
                            return;
                        }
                        target
                    }
                    Step(delta) => tick.saturating_add_signed(delta),
                    Second(delta) => tick.saturating_add_signed(
                        delta.saturating_mul(window.ticks_per_second as i32),
                    ),
                    First => window.first_tick.unwrap_or(tick),
                    Last => {
                        self.live_cursor = LiveCursor::Following;
                        return;
                    }
                    NextObservation => return,
                };
                self.live_cursor.seek(window, target);
            }
        }
    }

    pub fn held_recording_tick(&self) -> Option<u32> {
        (!self.playing && matches!(self.source, Source::Recording(_))).then(|| self.tick())
    }

    fn ground(&self) -> Option<&GroundGrid> {
        match &self.source {
            Source::Recording(replay) => replay.ground.as_ref(),
            Source::Live(live) => live.observation.ground.as_ref(),
        }
    }

    /// Measurement against the same triangles the local scene draws.
    pub fn ground_gap_m(&self, [x, y, z]: [f32; 3]) -> Option<f32> {
        match self.ground() {
            Some(ground) => ground.height_at([x, z]).map(|height| y - height),
            None => Some(y),
        }
    }

    #[cfg(feature = "replay-web")]
    pub fn collider_clearance_m(
        &self,
        geometry: &PartGeometry,
        world_from_collider: bevy::math::Affine3A,
    ) -> Option<f32> {
        use parry3d::math::{Pose, Rotation, Vector};

        self.held_recording_tick()?;
        let (scale, rotation, translation) = world_from_collider.to_scale_rotation_translation();
        if !translation.is_finite() || !rotation.is_finite() || !scale.abs_diff_eq(Vec3::ONE, 1e-5)
        {
            return None;
        }
        crate::ground_query::collider_clearance(
            self.ground(),
            geometry,
            Pose::from_parts(
                Vector::from_array(translation.to_array()),
                Rotation::from_array(rotation.normalize().to_array()),
            ),
        )
    }

    pub fn recording_parts(&self) -> impl Iterator<Item = (&str, &PartLayout)> {
        let vehicles = match &self.source {
            Source::Recording(replay) => replay.vehicles.as_slice(),
            Source::Live(_) => &[],
        };
        vehicles.iter().flat_map(|vehicle| {
            vehicle
                .parts
                .iter()
                .map(|part| (vehicle.entity.as_str(), part))
        })
    }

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

    fn unavailable(&self) -> bool {
        matches!(&self.source, Source::Live(follow) if follow.unavailable)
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
                    observed_tick: replay
                        .observations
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
                    observed_tick: vehicle.observed_tick,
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
pub struct ReplayLink {
    pub index: usize,
    pub collider: Entity,
}

impl RenderPose {
    fn transform(&self, frame: &ObservationFrame) -> Option<Transform> {
        let (translation, rotation) = match *self {
            Self::Chassis(index) => frame
                .poses
                .get(index)
                .map(|pose| (pose.translation_m, pose.rotation_xyzw)),
            Self::Link(index) => frame
                .part_poses
                .get(index)
                .map(|pose| (pose.translation_m, pose.rotation_xyzw)),
        }?;
        Some(
            Transform::from_translation(Vec3::from_array(translation))
                .with_rotation(Quat::from_array(rotation)),
        )
    }
}

#[derive(Component)]
struct Status;

#[derive(Component)]
struct ReplayHud;

#[derive(Resource)]
pub struct ReplayCamera {
    azimuth: f32,
    elevation: f32,
    zoom: f32,
    focused_vehicle: Option<String>,
    visual_bounds: HashMap<usize, (LinkAppearance, Aabb)>,
}

impl Default for ReplayCamera {
    fn default() -> Self {
        Self {
            azimuth: 0.0,
            elevation: 0.0,
            zoom: 1.0,
            focused_vehicle: None,
            visual_bounds: HashMap::new(),
        }
    }
}

impl ReplayCamera {
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        if dx.is_finite() && dy.is_finite() {
            self.azimuth = (self.azimuth - 0.008 * dx).rem_euclid(std::f32::consts::TAU);
            self.elevation = (self.elevation + 0.008 * dy).clamp(-0.49, 0.56);
        }
    }

    pub fn zoom(&mut self, delta: f32) {
        if delta.is_finite() {
            self.zoom = (self.zoom * (0.0018 * delta).exp()).clamp(0.35, 3.5);
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn toggle_focus(&mut self, display: &Display, entity: String) {
        if !self.check_access(display)
            || !display
                .frame()
                .poses
                .iter()
                .any(|pose| pose.entity == entity)
        {
            return;
        }
        if self.focused_vehicle.as_ref() == Some(&entity) {
            self.reset();
            return;
        }
        if self.focused_vehicle.is_none() {
            self.zoom = 1.0;
        }
        self.focused_vehicle = Some(entity);
        self.visual_bounds.clear();
    }

    pub fn focused_vehicle(&self) -> Option<&str> {
        self.focused_vehicle.as_deref()
    }

    fn check_access(&mut self, display: &Display) -> bool {
        if !display.unavailable() {
            return true;
        }
        if self.focused_vehicle.is_some() {
            self.reset();
        }
        false
    }

    fn orbit_offset(&self, rotation: Quat) -> Quat {
        Quat::from_rotation_y(self.azimuth)
            * Quat::from_axis_angle(rotation * Vec3::X, self.elevation)
    }

    fn vehicle_bounds(
        &mut self,
        layouts: &[Layout<'_>],
        frame: &ObservationFrame,
        links: &Query<(Entity, &ReplayLink)>,
        inspector: &LinkInspector,
    ) -> Option<CourseBounds> {
        let entity = self.focused_vehicle.as_deref()?;
        let oblique = Transform::from_xyz(0.72, 0.55, 1.0)
            .looking_at(Vec3::ZERO, Vec3::Y)
            .rotation;
        let mut bounds = CourseBounds::new(self.orbit_offset(oblique) * oblique);
        let cache = &mut self.visual_bounds;
        bounds.include_vehicle(layouts, frame, entity, |index| {
            let (entity, link) = links.iter().find(|(_, link)| link.index == index)?;
            let appearance = inspector.appearance(entity, link.collider);
            if let Some((prior, bounds)) = cache.get(&index)
                && *prior == appearance
            {
                return Some(*bounds);
            }
            cache.remove(&index);
            let bounds = inspector.visual_bounds(link.collider, appearance)?;
            cache.insert(index, (appearance, bounds));
            Some(bounds)
        })?;
        Some(bounds)
    }
}

#[derive(Resource)]
struct CourseGrid {
    centre: Vec3,
    spacing: f32,
    lines: i32,
}

#[derive(Component)]
struct TerrainSurface;

fn terrain_mesh(ground: &GroundGrid) -> Mesh {
    let surface = ground.mesh();
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, surface.vertices)
    .with_inserted_indices(Indices::U32(surface.faces.into_iter().flatten().collect()));
    mesh.compute_normals();
    mesh
}

fn setup(
    mut commands: Commands,
    display: Res<Display>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    assets: Option<Res<AssetServer>>,
    visual_source: Option<Res<LinkVisualSource>>,
) {
    let mut minimum = Vec2::splat(f32::INFINITY);
    let mut maximum = Vec2::splat(f32::NEG_INFINITY);
    let layouts = display.layouts();
    let run = match &display.source {
        Source::Recording(replay) => replay.invocation,
        Source::Live(follow) => follow.observation.run,
    };
    let has_visuals = layouts
        .iter()
        .any(|vehicle| vehicle.parts.iter().any(|part| part.visual.is_some()));
    let model_assets = visual_source.and(assets.as_deref());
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
    let mut floor = StandardMaterial::from(Color::srgb(0.12, 0.17, 0.19));
    let (key_position, illuminance) = if has_visuals {
        commands.insert_resource(GlobalAmbientLight {
            color: Color::srgb(0.90, 0.94, 1.0),
            brightness: 540.0,
            ..default()
        });
        floor.perceptual_roughness = 0.95;
        floor.reflectance = 0.32;
        (Vec3::new(6.0, 8.0, 4.0), 11_000.0)
    } else {
        (Vec3::new(-4.0, 9.0, -2.0), 13_000.0)
    };
    commands.spawn((
        DirectionalLight {
            illuminance,
            shadow_maps_enabled: has_visuals,
            ..default()
        },
        CascadeShadowConfigBuilder {
            maximum_distance: (distance * 2.0).max(12.0),
            ..default()
        }
        .build(),
        Transform::from_translation(key_position).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let ground_material = MeshMaterial3d(materials.add(floor));
    if let Some(ground) = display.ground() {
        commands.spawn((
            TerrainSurface,
            Mesh3d(meshes.add(terrain_mesh(ground))),
            ground_material,
        ));
    } else {
        commands.spawn((
            Mesh3d(
                meshes.add(
                    Plane3d::default()
                        .mesh()
                        .size(distance * 3.0, distance * 3.0),
                ),
            ),
            ground_material,
            Transform::from_translation(target),
        ));
    }
    let spacing = 2.0_f32.powf((distance / 20.0).log2().ceil()).max(0.25);
    commands.insert_resource(CourseGrid {
        centre: target,
        spacing,
        lines: (1.5 * distance / spacing).floor().min(30.0) as i32,
    });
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
                let link = commands
                    .spawn((
                        RenderPose::Link(part_index),
                        Transform::default(),
                        Visibility::default(),
                    ))
                    .id();
                let shape = commands
                    .spawn((
                        ChildOf(link),
                        Mesh3d(mesh),
                        MeshMaterial3d(materials.add(color)),
                        Transform::from_translation(Vec3::from_array(
                            part.collider_pose.translation_m,
                        ))
                        .with_rotation(Quat::from_array(part.collider_pose.rotation_xyzw)),
                    ))
                    .id();
                if let Some(visual) = &part.visual {
                    link_visuals::attach(&mut commands, model_assets, run, visual, link, shape);
                }
                commands.entity(link).insert(ReplayLink {
                    index: part_index,
                    collider: shape,
                });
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
}

fn setup_hud(mut commands: Commands, display: Res<Display>) {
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
                Source::Recording(_) => "Space  Play/pause     Left/Right  Step one tick     PgUp / PgDn  Seek one second\nHome / End  Start or end     D  Next observation",
                Source::Live(_) => "Space  Hold/resume live     Left/Right  Step one tick     PgUp / PgDn  Seek one second\nHome  Oldest observed tick     End  Resume live",
            }),
             TextFont::from_font_size(14.0), TextColor(Color::srgb(0.73, 0.81, 0.85))),
        ],
    ));
}

fn fit_camera(
    display: Res<Display>,
    mut bounds: ResMut<CourseBounds>,
    mut orbit: ResMut<ReplayCamera>,
    mut cameras: Query<(&Camera, &mut Transform, &mut Projection), With<Camera3d>>,
    hud: Query<(&ComputedNode, &UiGlobalTransform), With<ReplayHud>>,
    links: Query<(Entity, &ReplayLink)>,
    inspector: LinkInspector,
) {
    if !orbit.check_access(&display) {
        return;
    }
    let live = matches!(&display.source, Source::Live(_));
    let focused = orbit.focused_vehicle.is_some();
    let layouts = if live || focused {
        display.layouts()
    } else {
        Vec::new()
    };
    if live {
        bounds.include_routes(&layouts);
        bounds.include_frame(&layouts, display.frame());
    }
    let Ok((camera, mut transform, mut projection)) = cameras.single_mut() else {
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
    let hud_top = hud
        .single()
        .ok()
        .filter(|(panel, _)| !panel.is_empty())
        .map_or(size.y, |(panel, transform)| {
            transform.translation.y - 0.5 * panel.size().y
        });
    let vehicle = focused
        .then(|| orbit.vehicle_bounds(&layouts, display.frame(), &links, &inspector))
        .flatten();
    if focused && vehicle.is_none() {
        orbit.reset();
    }
    let (fit, rotation) = if let Some(vehicle) = vehicle {
        (
            vehicle.fit_vehicle(size, hud_top, perspective.fov, perspective.near, orbit.zoom),
            vehicle.rotation(),
        )
    } else {
        let offset = orbit.orbit_offset(bounds.rotation());
        let centre = bounds.centre();
        let fit = bounds.fit(size, hud_top, perspective.fov).map(|mut fit| {
            fit.translation = centre + offset * (fit.translation - centre) * orbit.zoom;
            fit
        });
        (fit, offset * bounds.rotation())
    };
    if let Some(fit) = fit {
        if transform.translation != fit.translation || transform.rotation != rotation {
            *transform = Transform::from_translation(fit.translation).with_rotation(rotation);
        }
        let far = 1000.0_f32.max(fit.far * orbit.zoom.max(1.0));
        if perspective.far != far
            && let Projection::Perspective(perspective) = &mut *projection
        {
            perspective.far = far;
        }
    }
}

fn desktop_input(keys: Res<ButtonInput<KeyCode>>, mut display: ResMut<Display>) {
    let control = [
        (KeyCode::ArrowLeft, PlaybackControl::Step(-1)),
        (KeyCode::ArrowRight, PlaybackControl::Step(1)),
        (KeyCode::PageUp, PlaybackControl::Second(-1)),
        (KeyCode::PageDown, PlaybackControl::Second(1)),
        (KeyCode::Home, PlaybackControl::First),
        (KeyCode::End, PlaybackControl::Last),
        (KeyCode::KeyD, PlaybackControl::NextObservation),
        (KeyCode::Space, PlaybackControl::Toggle),
    ]
    .into_iter()
    .find_map(|(key, control)| keys.just_pressed(key).then_some(control));
    if let Some(control) = control {
        display.control(control);
    }
}

fn advance(time: Res<Time>, mut display: ResMut<Display>) {
    if display.playing
        && let Source::Recording(replay) = &display.source
    {
        let last = replay.last_tick();
        display.sample += time.delta_secs_f64() * f64::from(replay.ticks_per_second);
        if display.sample >= f64::from(last) {
            display.seek(last, last);
        }
    }
}

fn draw(
    display: Res<Display>,
    mut rovers: Query<(&RenderPose, &mut Transform, &mut Visibility)>,
    mut surface: Query<&mut Visibility, (With<TerrainSurface>, Without<RenderPose>)>,
    mut labels: Query<&mut Text, With<Status>>,
    grid: Res<CourseGrid>,
    mut gizmos: Gizmos,
    visuals: Res<LinkVisualStatus>,
) {
    let tick = display.tick();
    let frame = display.frame();
    let unavailable = display.unavailable();
    if let Ok(mut visibility) = surface.single_mut() {
        *visibility = if unavailable {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
    }
    for (rover, mut transform, mut visibility) in &mut rovers {
        *visibility = if unavailable {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if let Some(sample) = rover.transform(frame) {
            *transform = sample;
        } else {
            *visibility = Visibility::Hidden;
        }
    }
    let extent = grid.lines as f32 * grid.spacing;
    let grid_center = (grid.centre / grid.spacing).round() * grid.spacing;
    for i in (-grid.lines..=grid.lines).filter(|_| display.ground().is_none()) {
        let m = i as f32 * grid.spacing;
        let color = Color::srgb(0.20, 0.27, 0.29);
        gizmos.line(
            grid_center + Vec3::new(m, 0.006, -extent),
            grid_center + Vec3::new(m, 0.006, extent),
            color,
        );
        gizmos.line(
            grid_center + Vec3::new(-extent, 0.006, m),
            grid_center + Vec3::new(extent, 0.006, m),
            color,
        );
    }
    let vehicles = display.layouts();
    if !unavailable {
        for (index, vehicle) in vehicles.iter().enumerate() {
            let Some([x, z]) = vehicle.destination_xz_m else {
                continue;
            };
            let [sx, sz] = vehicle.start_xz_m;
            let color = ROVER_COLORS[index];
            let start = Vec2::new(sx, sz);
            let end = Vec2::new(x, z);
            let ground = display.ground();
            let segments = ground.map_or(1, |ground| {
                ((end - start).length() / (ground.spacing_m * 0.25))
                    .ceil()
                    .clamp(1.0, 1024.0) as u32
            });
            let point = |position: Vec2| {
                let height = match ground {
                    Some(ground) => ground.height_at(position.to_array())?,
                    None => 0.0,
                };
                Some(Vec3::new(position.x, height + 0.025, position.y))
            };
            for segment in 0..segments {
                let from = start.lerp(end, segment as f32 / segments as f32);
                let to = start.lerp(end, (segment + 1) as f32 / segments as f32);
                if let (Some(from), Some(to)) = (point(from), point(to)) {
                    gizmos.line(from, to, color);
                }
            }
            if let Some(end) = point(end) {
                gizmos.line(end, end + Vec3::Y * 0.455, color);
            }
        }
    }
    if labels.is_empty() {
        return;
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
    let observations = vehicles
        .iter()
        .map(|vehicle| match vehicle.observed_tick {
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
        let appearance = if visuals.unavailable > 0 {
            "\nSome vehicle visuals are unavailable. Showing collision shapes."
        } else if visuals.pending > 0 {
            "\nLoading vehicle visuals…"
        } else {
            ""
        };
        format!("{span}\nRun {run}\n{observations}{appearance}")
    };
    for mut label in &mut labels {
        if label.0 != status {
            label.0.clone_from(&status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        assembly::{PartTransform, PartVisual},
        live::{NEXUS_FRAME, ObservedVehicle, TICKS_PER_SECOND},
        replay::RECORDING_FORMAT,
    };
    use serde_json::json;
    use veoveo_types::TaskId;

    fn recording() -> Replay {
        let task = TaskId::new();
        let turn = Quat::from_rotation_y(0.5).to_array();
        let frames = (0..=2)
            .map(|tick| {
                json!({
                    "tick": tick, "poses": [{
                        "entity":"cart", "translationM":[tick, 0.3, 1.0],
                        "rotationXyzw": [0., 0., 0., 1.], "velocityMps": [0.0, 0.0, 0.0]
                    }],
                    "partPoses": [{"translationM":[tick, 0.25, 1.5], "rotationXyzw": turn}]
                })
            })
            .collect::<Vec<_>>();
        let input = json!({
            "format": RECORDING_FORMAT, "inputDigests":{"world":crate::api::ObservationMeaning::fixture()}, "frame": NEXUS_FRAME, "invocation": task,
            "ticksPerSecond": 60, "vehicles": [{
                "entity":"cart", "halfExtentsM":[0.4, 0.3, 0.3],
                "startXzM":[0.0, 1.0], "destinationXzM":[1.0, 1.0],
                "observationLink":"wheel", "parts":[{
                    "link":"wheel", "geometry":{"cylinder":{"radiusM":0.2,"halfLengthM":0.1}},
                    "colliderPose":{"translationM":[0.0, 0.0, 0.1], "rotationXyzw":[0.0, 0.0, 0.0, 1.0]}
                }]
            }],
            "frames": frames, "observations":[{"entity":"cart","event":"observation/cart","tick":2}],
            "reroutes":[{
                "origin":"caller","run": task, "commandId": uuid::Uuid::new_v4(), "entity":"cart",
                "destinationXzM":[2.0,1.0], "effectiveTick":1,"sourcePoint":"run-00000000000000000000000000000001:0","requestedTick":0
            }]
        });
        Replay::read(&serde_json::to_vec(&input).unwrap()).unwrap()
    }

    #[test]
    fn glb_layout_uses_a_fixed_shadow_key_and_matte_floor() {
        for has_visuals in [false, true] {
            let mut replay = recording();
            if has_visuals {
                replay.vehicles[0].parts[0].visual = Some(PartVisual {
                    sha256: "aa".repeat(32).try_into().unwrap(),
                    origin: PartTransform {
                        translation_m: [0.0; 3],
                        rotation_xyzw: Quat::IDENTITY.to_array(),
                    },
                });
            }
            let mut app = App::new();
            app.init_resource::<Assets<Mesh>>()
                .init_resource::<Assets<StandardMaterial>>()
                .init_resource::<GlobalAmbientLight>()
                .insert_resource(Display::recording(replay, 1).unwrap())
                .add_systems(Startup, setup);
            app.update();

            let world = app.world_mut();
            let mut lights = world.query::<(Entity, &DirectionalLight, &Transform)>();
            let (entity, light, transform) = lights.single(world).unwrap();
            let (light, transform) = (*light, *transform);
            assert_eq!(light.shadow_maps_enabled, has_visuals);
            assert!(world.get::<ChildOf>(entity).is_none());

            let mut grounds = world.query_filtered::<
                &MeshMaterial3d<StandardMaterial>,
                (With<Mesh3d>, Without<RenderPose>, Without<ChildOf>),
            >();
            let ground = grounds.single(world).unwrap();
            let floor = world
                .resource::<Assets<StandardMaterial>>()
                .get(&ground.0)
                .unwrap();
            let primitive_floor = StandardMaterial::from(Color::srgb(0.12, 0.17, 0.19));
            assert_eq!(floor.base_color, primitive_floor.base_color);
            let fill = world.resource::<GlobalAmbientLight>();
            if has_visuals {
                assert!(transform.translation.cmpgt(Vec3::ZERO).all());
                assert!(floor.perceptual_roughness > primitive_floor.perceptual_roughness);
                assert!(floor.reflectance < primitive_floor.reflectance);
                assert!(fill.brightness > 180.0);
            } else {
                assert_eq!(transform.translation, Vec3::new(-4.0, 9.0, -2.0));
                assert_eq!(light.illuminance, 13_000.0);
                assert_eq!(
                    floor.perceptual_roughness,
                    primitive_floor.perceptual_roughness
                );
                assert_eq!(floor.reflectance, primitive_floor.reflectance);
                let default_fill = GlobalAmbientLight::default();
                assert_eq!(fill.brightness, default_fill.brightness);
                assert_eq!(fill.color, default_fill.color);
            }
        }
    }

    #[test]
    fn retained_exact_seek_uses_original_shared_pose_route_and_delivery() {
        let replay = recording();
        assert!(Display::recording(replay.clone(), 3).is_err());
        let mut display = Display::recording(replay, 2).unwrap();
        assert_eq!(display.status().tick, 2);
        assert!(!display.status().playing);
        assert_eq!(display.status().vehicles[0].observed_tick, Some(2));

        let pose = RenderPose::Link(0).transform(display.frame()).unwrap();
        assert_eq!(pose.translation, Vec3::new(2.0, 0.25, 1.5));
        assert_eq!(pose.rotation, Quat::from_rotation_y(0.5));
        assert_eq!(display.layouts()[0].destination_xz_m, Some([2., 1.]));

        display.control(PlaybackControl::First);
        assert_eq!(display.status().tick, 0);
        assert_eq!(display.layouts()[0].destination_xz_m, Some([1., 1.]));
        assert_eq!(
            RenderPose::Link(0)
                .transform(display.frame())
                .unwrap()
                .translation
                .x,
            0.0
        );
        display.control(PlaybackControl::Toggle);
        assert!(display.status().playing);
        display.control(PlaybackControl::NextObservation);
        assert_eq!(display.status().tick, 2);
        assert!(!display.status().playing);
    }

    #[test]
    fn focused_vehicle_survives_seek_and_toggles_back_to_the_course() {
        let mut display = Display::recording(recording(), 0).unwrap();
        let mut camera = ReplayCamera::default();
        camera.zoom(-200.0);
        camera.toggle_focus(&display, "missing".into());
        assert_eq!(camera.focused_vehicle(), None);
        assert!(camera.zoom < 1.0);
        camera.toggle_focus(&display, "cart".into());
        assert_eq!(camera.focused_vehicle(), Some("cart"));
        assert_eq!(camera.zoom, 1.0);
        display.control(PlaybackControl::Seek(2));
        assert_eq!(camera.focused_vehicle(), Some("cart"));
        camera.zoom(-200.0);
        camera.toggle_focus(&display, "cart".into());
        assert_eq!(camera.focused_vehicle(), None);
        assert_eq!(camera.zoom, 1.0);
        camera.toggle_focus(&display, "cart".into());
        camera.reset();
        assert_eq!(camera.focused_vehicle(), None);
    }

    #[test]
    fn held_live_pose_survives_the_final_window_and_can_seek_to_its_delivery() {
        let replay = recording();
        let vehicle = &replay.vehicles[0];
        let advance = RunObservations {
            run: replay.invocation,
            frame: NEXUS_FRAME.into(),
            state: ObservationState::Advancing,
            ticks_per_second: TICKS_PER_SECOND,
            meaning: None,
            geographic_anchor: None,
            ground: None,
            vehicles: vec![ObservedVehicle {
                entity: vehicle.entity.clone(),
                half_extents_m: vehicle.half_extents_m,
                start_xz_m: vehicle.start_xz_m,
                destination_xz_m: replay.destination(vehicle, 1),
                observed_tick: None,
                parts: vehicle.parts.clone(),
                observation_link: vehicle.observation_link.clone(),
            }],
            first_tick: Some(1),
            last_tick: Some(1),
            frames: vec![replay.frame(1).clone()],
            routes: Vec::new(),
        };
        let mut display = Display::live(advance.clone());
        display.control(PlaybackControl::Seek(1));
        let mut tail = advance;
        tail.state = ObservationState::Stopped;
        tail.last_tick = Some(2);
        tail.frames.push(replay.frame(2).clone());
        tail.vehicles[0].observed_tick = Some(2);
        display.observe(Some(tail.clone()), false);
        let status = display.status();
        assert_eq!((status.tick, status.last_tick), (1, 2));
        assert!(status.stopped);
        assert!(!status.playing);
        assert_eq!(status.vehicles[0].observed_tick, Some(2));
        assert_eq!(
            RenderPose::Link(0)
                .transform(display.frame())
                .unwrap()
                .translation
                .x,
            1.
        );
        display.control(PlaybackControl::SeekExact(2));
        assert_eq!(display.frame(), replay.frame(2));
        // A delivery click can reach Bevy after the rolling window has moved.
        display.control(PlaybackControl::SeekExact(0));
        assert_eq!(display.frame(), replay.frame(2));
        let mut camera = ReplayCamera::default();
        camera.toggle_focus(&display, "cart".into());
        assert_eq!(camera.focused_vehicle(), Some("cart"));
        display.observe(None, true);
        assert!(!camera.check_access(&display));
        camera.toggle_focus(&display, "cart".into());
        assert_eq!(camera.focused_vehicle(), None);

        display.observe(Some(tail), false);
        assert!(matches!(&display.source, Source::Live(live) if live.unavailable));
    }
}
