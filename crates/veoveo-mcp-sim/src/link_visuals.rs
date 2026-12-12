//! Bevy binding for authorized, measured link visuals.
mod inspection;
pub use inspection::{LinkAppearance, LinkInspector, LinkSample, VisibleGeometry};

use crate::api::assembly::PartVisual;
use bevy::{
    asset::{LoadState, RecursiveDependencyLoadState, io::AssetSourceBuilder},
    camera::visibility::{RenderLayers, VisibilitySystems},
    ecs::system::SystemParam,
    gltf::{GltfAssetLabel, GltfLoaderSettings, convert_coordinates::GltfConvertCoordinates},
    prelude::*,
    world_serialization::{InstanceId, WorldInstanceReady},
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
        Self::register(
            app,
            AssetSourceBuilder::new(|| Box::new(browser::Reader::new())),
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
            .add_systems(
                PostUpdate,
                show_available.before(VisibilitySystems::VisibilityPropagate),
            );
    }
}

#[derive(Component)]
struct Binding {
    collider: Entity,
    layers: Option<RenderLayers>,
    instance: Option<InstanceId>,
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
) {
    let mut model = commands.spawn((
        ChildOf(link),
        Transform::from_translation(Vec3::from_array(visual.origin.translation_m))
            .with_rotation(Quat::from_array(visual.origin.rotation_xyzw)),
        Visibility::Hidden,
        Binding {
            collider,
            layers: None,
            instance: None,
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

fn ready(event: On<WorldInstanceReady>, mut bindings: Query<&mut Binding>) {
    if let Ok(mut binding) = bindings.get_mut(event.entity) {
        binding.instance = Some(event.instance_id);
        binding.layers = None;
    }
}

#[derive(SystemParam)]
struct InstanceLayers<'w, 's> {
    spawner: Option<Res<'w, WorldInstanceSpawner>>,
    layers: Query<'w, 's, &'static RenderLayers>,
    meshes: Query<'w, 's, (), With<Mesh3d>>,
}

fn show_available(
    mut status: ResMut<LinkVisualStatus>,
    assets: Res<AssetServer>,
    mut bindings: Query<(Entity, &mut Binding, Option<&WorldAssetRoot>)>,
    mut visibility: Query<&mut Visibility>,
    instances: InstanceLayers,
    mut commands: Commands,
) {
    let mut next = LinkVisualStatus::default();
    for (entity, mut binding, root) in &mut bindings {
        let ready = if let Some(root) = root {
            match assets.get_load_states(root.0.id()) {
                Some((LoadState::Loaded, _, RecursiveDependencyLoadState::Loaded))
                    if binding.instance.is_some() =>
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
        if let (Some(instance), Some(spawner)) = (binding.instance, instances.spawner.as_deref()) {
            let desired = instances.layers.get(binding.collider).ok();
            if binding.layers.as_ref() != desired {
                for mesh in spawner
                    .iter_instance_entities(instance)
                    .filter(|child| instances.meshes.contains(*child))
                {
                    if let Some(layer) = desired {
                        commands.entity(mesh).insert(layer.clone());
                    } else {
                        commands.entity(mesh).remove::<RenderLayers>();
                    }
                }
                binding.layers = desired.cloned();
            }
        }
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

#[cfg(target_arch = "wasm32")]
mod browser {
    use crate::api::live::ReadVehicleVisual;
    use bevy::asset::io::{
        AssetReader, AssetReaderError, PathStream, Reader as Bytes, VecReader,
        wasm::HttpWasmAssetReader,
    };
    use std::path::Path;

    pub(super) struct Reader(HttpWasmAssetReader);

    impl Reader {
        pub(super) fn new() -> Self {
            Self(HttpWasmAssetReader::new("/simulation/visuals"))
        }
    }

    impl AssetReader for Reader {
        async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Bytes + 'a, AssetReaderError> {
            if path
                .to_str()
                .and_then(ReadVehicleVisual::from_asset_path)
                .is_none()
            {
                return Err(AssetReaderError::NotFound(path.to_owned()));
            }
            self.0.read(path).await
        }

        async fn read_meta<'a>(
            &'a self,
            path: &'a Path,
        ) -> Result<impl Bytes + 'a, AssetReaderError> {
            Err::<VecReader, _>(AssetReaderError::NotFound(path.to_owned()))
        }

        async fn read_directory<'a>(
            &'a self,
            path: &'a Path,
        ) -> Result<Box<PathStream>, AssetReaderError> {
            Err(AssetReaderError::NotFound(path.to_owned()))
        }

        async fn is_directory<'a>(&'a self, _: &'a Path) -> Result<bool, AssetReaderError> {
            Ok(false)
        }
    }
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

    #[test]
    fn a_late_instance_and_subsequent_depth_changes_follow_the_colliders_layer() {
        use bevy::world_serialization::WorldSerializationPlugin;

        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            WorldSerializationPlugin,
            LinkVisualPlugin,
        ))
        .register_type::<Mesh3d>()
        .register_type::<Transform>()
        .register_type::<GlobalTransform>()
        .register_type::<Visibility>()
        .register_type::<InheritedVisibility>()
        .register_type::<ViewVisibility>()
        .register_type::<bevy::transform::components::TransformTreeChanged>();
        let world = app.world_mut();
        let collider = world
            .spawn((Visibility::Inherited, RenderLayers::layer(0)))
            .id();
        let visual = world
            .spawn((
                Visibility::Hidden,
                Binding {
                    collider,
                    layers: None,
                    instance: None,
                },
            ))
            .id();
        app.update();
        let world = app.world_mut();
        world.entity_mut(collider).insert(RenderLayers::layer(8));
        let mut asset = World::new();
        asset.spawn(Mesh3d(Handle::default()));
        let asset = world
            .resource_mut::<Assets<WorldAsset>>()
            .add(WorldAsset::new(asset));
        world.entity_mut(visual).insert(WorldAssetRoot(asset));
        app.update();
        let world = app.world_mut();
        let mut meshes = world.query_filtered::<Entity, With<Mesh3d>>();
        let mesh = meshes.single(world).unwrap();
        assert_eq!(
            world.get::<RenderLayers>(mesh),
            Some(&RenderLayers::layer(8))
        );
        world.entity_mut(collider).insert(RenderLayers::layer(0));
        app.update();
        assert_eq!(
            app.world().get::<RenderLayers>(mesh),
            Some(&RenderLayers::layer(0))
        );
    }
}
