//! Bevy binding for authorized, measured link visuals.
use crate::api::assembly::PartVisual;
use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState, io::AssetSourceBuilder},
    camera::visibility::RenderLayers,
    gltf::{GltfAssetLabel, GltfLoaderSettings, convert_coordinates::GltfConvertCoordinates},
    prelude::*,
    world_serialization::WorldInstanceReady,
};
use veoveo_types::TaskId;

const SOURCE: &str = "sim-link-visuals";

#[derive(Resource)]
pub struct LinkVisualSource;

impl LinkVisualSource {
    /// Register before Bevy's AssetPlugin so it can build this source.
    pub fn register(app: &mut App, builder: AssetSourceBuilder) {
        app.register_asset_source(SOURCE, builder)
            .insert_resource(Self);
    }

    /// Mount a relative HTTP path under this page's own app origin.
    #[cfg(target_arch = "wasm32")]
    pub fn register_browser(app: &mut App) {
        use bevy::asset::io::wasm::HttpWasmAssetReader;
        Self::register(
            app,
            AssetSourceBuilder::new(|| Box::new(HttpWasmAssetReader::new("/simulation/visuals"))),
        );
    }
}

#[derive(Resource, Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkVisualStatus {
    pub pending: u32,
    pub unavailable: u32,
}

/// Add after Bevy's default render plugins. A renderer can share this binding even
/// when it manages poses, cameras, and terrain on its own.
pub struct LinkVisualPlugin;

impl Plugin for LinkVisualPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LinkVisualStatus>()
            .add_observer(ready)
            .add_systems(PreUpdate, show_available);
    }
}

#[derive(Component)]
struct Binding {
    collider: Entity,
    layers: Option<RenderLayers>,
    instantiated: bool,
}

/// Attach the visual to the same measured parent as the primitive. An unavailable
/// source still produces a binding so the host can show the limitation.
pub fn attach(
    commands: &mut Commands,
    assets: Option<&AssetServer>,
    run: TaskId,
    visual: &PartVisual,
    link: Entity,
    collider: Entity,
    layers: Option<RenderLayers>,
) {
    let mut model = commands.spawn((
        ChildOf(link),
        Transform::from_translation(Vec3::from_array(visual.origin.translation_m))
            .with_rotation(Quat::from_array(visual.origin.rotation_xyzw)),
        Visibility::Hidden,
        Binding {
            collider,
            layers,
            instantiated: false,
        },
    ));
    if let Some(assets) = assets {
        let file = format!("{SOURCE}://{run}/{}.glb", visual.sha256.as_str());
        let scene = assets
            .load_builder()
            .with_settings(|settings: &mut GltfLoaderSettings| {
                settings.convert_coordinates = Some(GltfConvertCoordinates::default());
                settings.load_cameras = false;
                settings.load_lights = false;
                settings.load_animations = false;
            })
            .load(GltfAssetLabel::Scene(0).from_asset(file));
        model.insert(WorldAssetRoot(scene));
    }
}

fn ready(
    event: On<WorldInstanceReady>,
    mut bindings: Query<&mut Binding>,
    spawner: Res<WorldInstanceSpawner>,
    meshes: Query<(), With<Mesh3d>>,
    mut commands: Commands,
) {
    let Ok(mut binding) = bindings.get_mut(event.entity) else {
        return;
    };
    // RenderLayers are per mesh. Apply them before the instance becomes visible.
    if let Some(layers) = &binding.layers {
        for entity in spawner.iter_instance_entities(event.instance_id) {
            if meshes.contains(entity) {
                commands.entity(entity).insert(layers.clone());
            }
        }
    }
    binding.instantiated = true;
}

fn show_available(
    mut status: ResMut<LinkVisualStatus>,
    assets: Res<AssetServer>,
    bindings: Query<(Entity, &Binding, Option<&WorldAssetRoot>)>,
    mut visibility: Query<&mut Visibility>,
) {
    let mut next = LinkVisualStatus::default();
    for (entity, binding, root) in &bindings {
        let ready = if let Some(root) = root {
            match assets.get_load_states(root.0.id()) {
                Some((LoadState::Loaded, _, RecursiveDependencyLoadState::Loaded))
                    if binding.instantiated =>
                {
                    true
                }
                Some((LoadState::Failed(_), _, _))
                | Some((_, _, RecursiveDependencyLoadState::Failed(_))) => {
                    next.unavailable += 1;
                    false
                }
                _ => {
                    next.pending += 1;
                    false
                }
            }
        } else {
            next.unavailable += 1;
            false
        };
        if let Ok(mut model) = visibility.get_mut(entity) {
            model.set_if_neq(if ready {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
        if let Ok(mut shape) = visibility.get_mut(binding.collider) {
            shape.set_if_neq(if ready {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            });
        }
    }
    status.set_if_neq(next);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{assembly::PartTransform, live::ReadVehicleVisual};

    #[test]
    fn visual_addresses_are_only_a_canonical_run_and_admitted_digest() {
        let run = TaskId::new();
        let digest = "0a".repeat(32);
        let name = format!("{run}/{digest}.glb");
        assert_eq!(ReadVehicleVisual::from_asset_path(&name).unwrap().run, run);
        for rejected in [
            format!("/{name}"),
            format!("{run}/nested/{digest}.glb"),
            format!("{run}/{}.glb", digest.to_uppercase()),
            format!("{name}.meta"),
            format!("{name}?x=1"),
        ] {
            assert!(
                ReadVehicleVisual::from_asset_path(&rejected).is_none(),
                "{rejected}"
            );
        }
    }

    #[test]
    fn a_refused_visual_preserves_its_link_origin_and_the_collision_shape() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), LinkVisualPlugin));
        let world = app.world_mut();
        let parent = world
            .spawn((Transform::from_xyz(1.0, 3.0, 2.0), Visibility::Visible))
            .id();
        let shape = world.spawn((ChildOf(parent), Visibility::Inherited)).id();
        let appearance = PartVisual {
            sha256: "aa".repeat(32).try_into().unwrap(),
            origin: PartTransform {
                translation_m: [0.0, 0.3, 0.1],
                rotation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
        };
        attach(
            &mut world.commands(),
            None,
            TaskId::new(),
            &appearance,
            parent,
            shape,
            None,
        );
        world.flush();
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<Visibility>(shape), Some(&Visibility::Inherited));
        let mut query =
            world.query_filtered::<(&ChildOf, &Transform, &Visibility), With<Binding>>();
        let (relation, transform, visibility) = query.single(world).unwrap();
        assert_eq!(relation.parent(), parent);
        assert_eq!(transform.translation, Vec3::new(0.0, 0.3, 0.1));
        assert_eq!(*visibility, Visibility::Hidden);
        assert_eq!(world.resource::<LinkVisualStatus>().unavailable, 1);
    }
}
