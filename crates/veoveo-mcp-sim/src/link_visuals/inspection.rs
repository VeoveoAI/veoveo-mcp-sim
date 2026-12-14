use super::{Binding, InstanceId};
use crate::api::assembly::PartGeometry;
#[cfg(feature = "replay-render")]
use bevy::camera::primitives::Aabb;
use bevy::{ecs::system::SystemParam, math::Affine3A, mesh::VertexAttributeValues, prelude::*};

// A single visual can instance the same mesh many times. Cap vertex visits
// including repeated indices, even though input assets are already bounded.
const MAX_VERTEX_VISITS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum VisibleGeometry {
    Glb,
    Collider,
    Absent,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkSample {
    pub translation_m: [f32; 3],
    pub rotation_xyzw: [f32; 4],
    pub geometry: VisibleGeometry,
    pub collider_lowest_m: Option<[f32; 3]>,
    pub visual_lowest_m: Option<[f32; 3]>,
}

/// Cheap change key for a held link. Each loaded static visual has its own
/// world instance; the host does not need to watch unrelated assets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkAppearance {
    link_visible: bool,
    collider_visible: bool,
    instance: Option<InstanceId>,
}

/// Inspects an existing Bevy link after transforms and visibility propagate.
/// The caller chooses which link to sample and when to refresh it.
#[derive(SystemParam)]
pub struct LinkInspector<'w, 's> {
    nodes: Query<'w, 's, (&'static GlobalTransform, &'static InheritedVisibility)>,
    children: Query<'w, 's, &'static Children>,
    bindings: Query<'w, 's, &'static Binding>,
    meshes: Query<'w, 's, &'static Mesh3d>,
    #[cfg(feature = "replay-render")]
    bounds: Query<'w, 's, &'static Aabb>,
    assets: Res<'w, Assets<Mesh>>,
    spawner: Option<Res<'w, WorldInstanceSpawner>>,
}

impl LinkInspector<'_, '_> {
    #[cfg(feature = "replay-web")]
    pub fn collider_affine(&self, collider: Entity) -> Option<Affine3A> {
        // A loaded visual can hide the primitive without moving the collider.
        self.nodes.get(collider).ok().map(|(pose, _)| pose.affine())
    }

    pub fn appearance(&self, link: Entity, collider: Entity) -> LinkAppearance {
        let visible = |entity| {
            self.nodes
                .get(entity)
                .is_ok_and(|(_, visible)| visible.get())
        };
        LinkAppearance {
            link_visible: visible(link),
            collider_visible: visible(collider) && self.meshes.get(collider).is_ok(),
            instance: self.children.get(link).ok().and_then(|children| {
                children.iter().find_map(|child| {
                    let binding = self.bindings.get(child).ok()?;
                    if binding.collider == collider && visible(child) {
                        binding.instance
                    } else {
                        None
                    }
                })
            }),
        }
    }

    #[cfg(feature = "replay-render")]
    pub(crate) fn visual_bounds(
        &self,
        collider: Entity,
        appearance: LinkAppearance,
    ) -> Option<Aabb> {
        let instance = appearance.instance.filter(|_| appearance.link_visible)?;
        let collider_from_world = self.nodes.get(collider).ok()?.0.affine().inverse();
        let spawner = self.spawner.as_deref()?;
        let mut minimum = Vec3::splat(f32::INFINITY);
        let mut maximum = Vec3::splat(f32::NEG_INFINITY);
        for entity in spawner.iter_instance_entities(instance) {
            if !self.meshes.contains(entity) {
                continue;
            }
            let (pose, visible) = self.nodes.get(entity).ok()?;
            if !visible.get() {
                continue;
            }
            let bounds = self.bounds.get(entity).ok()?;
            let local = collider_from_world * pose.affine();
            let center = local.transform_point3(bounds.center.into());
            let half = Vec3::from(
                local.matrix3.x_axis.abs() * bounds.half_extents.x
                    + local.matrix3.y_axis.abs() * bounds.half_extents.y
                    + local.matrix3.z_axis.abs() * bounds.half_extents.z,
            );
            if !center.is_finite() || !half.is_finite() {
                return None;
            }
            minimum = minimum.min(center - half);
            maximum = maximum.max(center + half);
        }
        minimum
            .is_finite()
            .then(|| Aabb::from_min_max(minimum, maximum))
    }

    /// `frame_from_world` is a rigid conversion into the host's metre frame.
    /// Visibility here is inherited ECS visibility, independent of pixels,
    /// frustum culling and the host's terrain pass.
    pub fn sample(
        &self,
        link: Entity,
        collider: Entity,
        geometry: &PartGeometry,
        frame_from_world: Affine3A,
    ) -> Option<LinkSample> {
        let appearance = self.appearance(link, collider);
        if !appearance.link_visible {
            return None;
        }
        let (link_pose, _) = self.nodes.get(link).ok()?;
        let (_, rotation, translation) =
            (frame_from_world * link_pose.affine()).to_scale_rotation_translation();
        if !translation.is_finite() || !rotation.is_finite() {
            return None;
        }
        let (collider_pose, _) = self.nodes.get(collider).ok()?;
        let mut sample = LinkSample {
            translation_m: translation.to_array(),
            rotation_xyzw: rotation.to_array(),
            geometry: if appearance.collider_visible {
                VisibleGeometry::Collider
            } else {
                VisibleGeometry::Absent
            },
            collider_lowest_m: support(frame_from_world * collider_pose.affine(), geometry)
                .map(|point| point.to_array()),
            visual_lowest_m: None,
        };
        let (Some(instance), Some(spawner)) = (appearance.instance, &self.spawner) else {
            return Some(sample);
        };
        let mut lowest = None;
        let mut budget = MAX_VERTEX_VISITS;
        let mut complete = true;
        for entity in spawner.iter_instance_entities(instance) {
            let (Ok(mesh), Ok((pose, visible))) = (self.meshes.get(entity), self.nodes.get(entity))
            else {
                continue;
            };
            if !visible.get() {
                continue;
            }
            let Some(mesh) = self.assets.get(&mesh.0) else {
                complete = false;
                continue;
            };
            sample.geometry = VisibleGeometry::Glb;
            if complete {
                complete = scan_mesh(
                    mesh,
                    frame_from_world * pose.affine(),
                    &mut lowest,
                    &mut budget,
                );
            }
        }
        if complete {
            sample.visual_lowest_m = lowest.map(|point: Vec3| point.to_array());
        }
        Some(sample)
    }
}

fn support(pose: Affine3A, geometry: &PartGeometry) -> Option<Vec3> {
    let down = -Vec3::new(
        pose.matrix3.x_axis.y,
        pose.matrix3.y_axis.y,
        pose.matrix3.z_axis.y,
    );
    // A face perpendicular to the query direction has multiple support points.
    // Choose its centre for components with no contribution to the height.
    let side = down.map(|axis| {
        if axis.abs() > 1e-6 {
            axis.signum()
        } else {
            0.0
        }
    });
    let point = match *geometry {
        PartGeometry::Cuboid { half_extents_m } => side * Vec3::from_array(half_extents_m),
        PartGeometry::Cylinder {
            radius_m,
            half_length_m,
        } => {
            let radial = Vec3::new(down.x, 0.0, down.z);
            let rim = if radial.length_squared() > 1e-12 {
                radial.normalize() * radius_m
            } else {
                Vec3::ZERO
            };
            rim + Vec3::Y * (side.y * half_length_m)
        }
    };
    let point = pose.transform_point3(point);
    point.is_finite().then_some(point)
}

fn scan_mesh(mesh: &Mesh, pose: Affine3A, lowest: &mut Option<Vec3>, budget: &mut usize) -> bool {
    let Ok(VertexAttributeValues::Float32x3(positions)) =
        mesh.try_attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return false;
    };
    let Ok(indices) = mesh.try_indices_option() else {
        return false;
    };
    let visit = |index: usize| {
        let Some(position) = positions.get(index) else {
            return false;
        };
        let point = pose.transform_point3(Vec3::from_array(*position));
        if !point.is_finite() {
            return false;
        }
        let ordered = |v: Vec3| [v.y, v.x, v.z];
        if lowest.is_none_or(|old| ordered(point) < ordered(old)) {
            *lowest = Some(point);
        }
        true
    };
    let visits = indices.map_or(positions.len(), |indices| indices.len());
    if visits > *budget {
        return false;
    }
    *budget -= visits;
    if let Some(indices) = indices {
        indices.iter().all(visit)
    } else {
        (0..positions.len()).all(visit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        asset::RenderAssetUsages,
        camera::visibility::{VisibilityClass, VisibilityPlugin},
        ecs::system::RunSystemOnce,
        mesh::{Indices, MeshPlugin, PrimitiveTopology},
        transform::{TransformPlugin, components::TransformTreeChanged},
        world_serialization::WorldSerializationPlugin,
    };

    #[test]
    fn samples_a_propagated_mesh_in_the_hosts_frame_and_clears_hidden_geometry() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            AssetPlugin::default(),
            MeshPlugin,
            TransformPlugin,
            VisibilityPlugin,
            WorldSerializationPlugin,
        ))
        .add_observer(super::super::ready)
        .register_type::<ChildOf>()
        .register_type::<Children>()
        .register_type::<Mesh3d>()
        .register_type::<Transform>()
        .register_type::<GlobalTransform>()
        .register_type::<TransformTreeChanged>()
        .register_type::<Visibility>()
        .register_type::<InheritedVisibility>()
        .register_type::<ViewVisibility>()
        .register_type::<VisibilityClass>();

        let world = app.world_mut();
        let anchor = Transform::from_xyz(16.0, 8.0, -3.0)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
        let origin = world.spawn((anchor, Visibility::Inherited)).id();
        let link_pose = Transform::from_xyz(1.0, 3.0, 2.0).with_rotation(anchor.rotation);
        let link = world
            .spawn((ChildOf(origin), link_pose, Visibility::Inherited))
            .id();
        let collider_mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(0.8, 1.0, 0.8));
        let collider = world
            .spawn((
                ChildOf(link),
                Transform::from_xyz(0.0, 0.2, 0.0),
                Mesh3d(collider_mesh),
                Visibility::Hidden,
            ))
            .id();
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::MAIN_WORLD,
        )
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![
                [0.0_f32, -0.6, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, -9.0, 0.0],
            ],
        )
        .with_inserted_indices(Indices::U16(vec![0, 1, 2]));
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let mut asset = World::new();
        let node = asset
            .spawn((Transform::from_xyz(0.0, -0.2, 0.0), Visibility::Inherited))
            .id();
        asset.spawn((
            ChildOf(node),
            Mesh3d(mesh),
            Transform::IDENTITY,
            Visibility::Inherited,
        ));
        let asset = world
            .resource_mut::<Assets<WorldAsset>>()
            .add(WorldAsset::new(asset));
        let visual = world
            .spawn((
                ChildOf(link),
                WorldAssetRoot(asset),
                Transform::from_xyz(0.0, -0.1, 0.5),
                Visibility::Inherited,
                Binding {
                    collider,
                    instance: None,
                    layers: None,
                },
            ))
            .id();
        let geometry = PartGeometry::Cuboid {
            half_extents_m: [0.4, 0.5, 0.4],
        };
        let frame = GlobalTransform::from(anchor).affine().inverse();
        let read = |world: &mut World| {
            let geometry = geometry.clone();
            world
                .run_system_once(move |inspector: LinkInspector| {
                    inspector.sample(link, collider, &geometry, frame)
                })
                .unwrap()
        };

        app.update();
        let sample = read(app.world_mut()).unwrap();
        assert_eq!(sample.geometry, VisibleGeometry::Glb);
        assert!(Vec3::from_array(sample.translation_m).abs_diff_eq(link_pose.translation, 1e-4));
        assert!(
            Quat::from_array(sample.rotation_xyzw)
                .dot(link_pose.rotation)
                .abs()
                > 0.9999
        );
        assert!(
            Vec3::from_array(sample.collider_lowest_m.unwrap())
                .abs_diff_eq(Vec3::new(1.0, 2.7, 2.0), 1e-4)
        );
        assert!(
            Vec3::from_array(sample.visual_lowest_m.unwrap())
                .abs_diff_eq(Vec3::new(1.5, 2.1, 2.0), 1e-4)
        );
        #[cfg(feature = "replay-render")]
        {
            app.update();
            let bounds = app
                .world_mut()
                .run_system_once(move |inspector: LinkInspector| {
                    inspector.visual_bounds(collider, inspector.appearance(link, collider))
                })
                .unwrap()
                .unwrap();
            assert!(Vec3::from(bounds.max()).abs_diff_eq(Vec3::new(1.0, -0.5, 1.5), 1e-4));
        }

        app.world_mut()
            .entity_mut(visual)
            .insert(Visibility::Hidden);
        app.world_mut()
            .entity_mut(collider)
            .insert(Visibility::Inherited);
        app.update();
        let fallback = read(app.world_mut()).unwrap();
        assert_eq!(fallback.geometry, VisibleGeometry::Collider);
        assert_eq!(fallback.collider_lowest_m, sample.collider_lowest_m);
        assert_eq!(fallback.visual_lowest_m, None);
        app.world_mut().entity_mut(link).insert(Visibility::Hidden);
        app.update();
        assert!(read(app.world_mut()).is_none());
    }

    #[test]
    fn a_rotated_wheel_support_uses_its_axis_and_radius() {
        let centre = Vec3::new(1.0, 0.5, 2.0);
        let pose = Affine3A::from_rotation_translation(
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            centre,
        );
        let wheel = PartGeometry::Cylinder {
            radius_m: 0.25,
            half_length_m: 0.05,
        };
        let bottom = support(pose, &wheel).unwrap();
        assert!(bottom.abs_diff_eq(Vec3::new(1.0, 0.25, 2.0), 1e-6));
    }
}
