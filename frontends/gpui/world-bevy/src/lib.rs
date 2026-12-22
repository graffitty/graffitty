//! Bevy ECS mirror of world-core node snapshots.
//!
//! `WorldScene::sync` keeps one persistent entity per node id, updates its
//! `Transform` in place and despawns nodes missing from the latest snapshot.
//! It runs no schedules, threads, windows or GPU work, so it is safe to call
//! from the mobile frame loop.

pub mod mesh;
pub mod render;
pub mod runtime;
pub mod landscape;
pub mod weather;
pub mod landscape_post;
use std::collections::BTreeMap;

#[cfg(test)]
pub(crate) mod test_gpu {
    use std::ffi::OsStr;

    pub(crate) fn is_require_gpu_tests(value: Option<&OsStr>) -> bool {
        value.is_some_and(|v| v == "1")
    }

    fn require_gpu_tests() -> bool {
        is_require_gpu_tests(std::env::var_os("GPUI_REQUIRE_GPU_TESTS").as_deref())
    }

    /// Test `wgpu::InstanceDescriptor` matching GPUI's Windows DX12-only default
    /// (avoiding Intel `igvk64.dll` Vulkan crashes during auto-probing) while
    /// preserving `wgpu`'s default backends on other platforms.
    pub(crate) fn instance_descriptor() -> wgpu::InstanceDescriptor {
        let descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        #[cfg(target_os = "windows")]
        let descriptor = wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..descriptor
        };
        descriptor
    }

    pub(crate) fn instance() -> wgpu::Instance {
        wgpu::Instance::new(instance_descriptor())
    }

    /// Requests a WebGL2 / GLES 3.0-limited device for GPU tests.
    ///
    /// When `GPUI_REQUIRE_GPU_TESTS=1`, a missing adapter or device fails the
    /// test instead of silently skipping.
    pub(crate) fn gles_limited_device(
        label: Option<&'static str>,
    ) -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = instance();
        let adapter = match pollster::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        ) {
            Ok(adapter) => adapter,
            Err(err) if require_gpu_tests() => {
                panic!("GPUI_REQUIRE_GPU_TESTS=1, but no wgpu adapter ({label:?}): {err}");
            }
            Err(err) => {
                eprintln!("Skipping GPU test ({label:?}): no adapter: {err}");
                return None;
            }
        };
        let required_limits =
            wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits());
        match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label,
            required_limits,
            ..Default::default()
        })) {
            Ok(pair) => Some(pair),
            Err(err) if require_gpu_tests() => {
                panic!("GPUI_REQUIRE_GPU_TESTS=1, but no wgpu device ({label:?}): {err}");
            }
            Err(err) => {
                eprintln!("Skipping GPU test ({label:?}): no device: {err}");
                return None;
            }
        }
    }
}

use bevy_ecs::prelude::{Component, Entity, World};
use bevy_math::{EulerRot, Quat, Vec3};
use bevy_transform::components::{GlobalTransform, Transform};
use graffitty_world_core::{Node, Surface};

/// Stable world-core id of a mirrored node.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct WorldNodeId(pub String);

/// Asset key the renderer resolves for a mirrored node.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct WorldAsset(pub String);

/// Stable world-core id of a mirrored moving surface.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub struct WorldSurfaceId(pub String);

/// One mirrored node, read back from the ECS world.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldNodeSnapshot {
    pub id: String,
    pub asset: String,
    pub position: [f32; 3],
}

/// One mirrored moving surface, read back from the ECS world.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldSurfaceSnapshot {
    pub id: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

/// ECS world plus id indexes for O(log n) lookups.
#[derive(Default)]
pub struct WorldScene {
    world: World,
    entities: BTreeMap<String, Entity>,
    surface_entities: BTreeMap<String, Entity>,
}

impl WorldScene {
    /// Mirrors `nodes`: spawns new ids, updates changed ones, despawns retired ones.
    ///
    /// Unchanged components are not written, so Bevy change detection only
    /// reports real changes. Rotation and scale on a `Transform` are kept.
    pub fn sync(&mut self, nodes: &BTreeMap<String, Node>) {
        let retired: Vec<String> = self
            .entities
            .keys()
            .filter(|id| !nodes.contains_key(*id))
            .cloned()
            .collect();
        for id in retired {
            if let Some(entity) = self.entities.remove(&id) {
                let _ = self.world.despawn(entity);
            }
        }

        for (id, node) in nodes {
            let translation = Vec3::from_array(node.position);
            match self.entities.get(id) {
                Some(&entity) => self.update(entity, node, translation),
                None => {
                    let transform = Transform::from_translation(translation);
                    let entity = self
                        .world
                        .spawn((
                            WorldNodeId(id.clone()),
                            WorldAsset(node.asset.clone()),
                            transform,
                            GlobalTransform::from(transform),
                        ))
                        .id();
                    self.entities.insert(id.clone(), entity);
                }
            }
        }
    }

    fn update(&mut self, entity: Entity, node: &Node, translation: Vec3) {
        if let Some(mut asset) = self.world.get_mut::<WorldAsset>(entity)
            && asset.0 != node.asset
        {
            asset.0.clone_from(&node.asset);
        }
        let Some(mut transform) = self.world.get_mut::<Transform>(entity) else {
            return;
        };
        if transform.translation == translation {
            return;
        }
        transform.translation = translation;
        let global = GlobalTransform::from(*transform);
        // Nodes are roots, so the global transform equals the local one.
        if let Some(mut current) = self.world.get_mut::<GlobalTransform>(entity) {
            *current = global;
        }
    }

    /// Translation of node `id`, if it is mirrored.
    pub fn position(&self, id: &str) -> Option<[f32; 3]> {
        let entity = *self.entities.get(id)?;
        self.world
            .get::<Transform>(entity)
            .map(|transform| transform.translation.to_array())
    }

    /// Entity mirroring node `id`; stable for the node's lifetime.
    pub fn entity(&self, id: &str) -> Option<Entity> {
        self.entities.get(id).copied()
    }

    /// Number of mirrored nodes.
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    /// True when no nodes are mirrored.
    pub fn is_empty(&self) -> bool {
        self.entities.is_empty()
    }

    /// All mirrored nodes read back from ECS components, sorted by id.
    pub fn snapshot(&self) -> Vec<WorldNodeSnapshot> {
        self.entities
            .iter()
            .filter_map(|(id, &entity)| {
                let asset = self.world.get::<WorldAsset>(entity)?;
                let transform = self.world.get::<Transform>(entity)?;
                Some(WorldNodeSnapshot {
                    id: id.clone(),
                    asset: asset.0.clone(),
                    position: transform.translation.to_array(),
                })
            })
            .collect()
    }

    /// Mirrors `surfaces`: spawns new surface ids, updates changed transforms
    /// in place, and despawns retired ones.
    pub fn sync_surfaces(&mut self, surfaces: &BTreeMap<String, Surface>) {
        let retired: Vec<String> = self
            .surface_entities
            .keys()
            .filter(|id| !surfaces.contains_key(*id))
            .cloned()
            .collect();
        for id in retired {
            if let Some(entity) = self.surface_entities.remove(&id) {
                let _ = self.world.despawn(entity);
            }
        }

        for (id, surface) in surfaces {
            let next = Transform {
                translation: Vec3::from_array(surface.position),
                rotation: Quat::from_euler(
                    EulerRot::XYZ,
                    surface.rotation[0],
                    surface.rotation[1],
                    surface.rotation[2],
                ),
                scale: Vec3::from_array(surface.scale),
            };
            match self.surface_entities.get(id) {
                Some(&entity) => {
                    let Some(mut transform) = self.world.get_mut::<Transform>(entity) else {
                        continue;
                    };
                    if *transform == next {
                        continue;
                    }
                    *transform = next;
                    let global = GlobalTransform::from(next);
                    if let Some(mut current) = self.world.get_mut::<GlobalTransform>(entity) {
                        *current = global;
                    }
                }
                None => {
                    let entity = self
                        .world
                        .spawn((
                            WorldSurfaceId(id.clone()),
                            next,
                            GlobalTransform::from(next),
                        ))
                        .id();
                    self.surface_entities.insert(id.clone(), entity);
                }
            }
        }
    }

    /// Mirrored moving surface entity for `id`, stable for the surface's lifetime.
    pub fn surface_entity(&self, id: &str) -> Option<Entity> {
        self.surface_entities.get(id).copied()
    }

    /// Snapshot of mirrored surface `id`, if present.
    pub fn surface(&self, id: &str) -> Option<WorldSurfaceSnapshot> {
        let entity = *self.surface_entities.get(id)?;
        let transform = self.world.get::<Transform>(entity)?;
        let (rx, ry, rz) = transform.rotation.to_euler(EulerRot::XYZ);
        Some(WorldSurfaceSnapshot {
            id: id.to_owned(),
            position: transform.translation.to_array(),
            rotation: [rx, ry, rz],
            scale: transform.scale.to_array(),
        })
    }

    /// All mirrored surfaces sorted by id.
    pub fn surfaces(&self) -> Vec<WorldSurfaceSnapshot> {
        self.surface_entities
            .keys()
            .filter_map(|id| self.surface(id))
            .collect()
    }

    /// Read-only ECS world for render adapters.
    pub fn world(&self) -> &World {
        &self.world
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(asset: &str, position: [f32; 3]) -> Node {
        Node {
            asset: asset.to_owned(),
            position,
        }
    }

    fn nodes(entries: &[(&str, Node)]) -> BTreeMap<String, Node> {
        entries
            .iter()
            .map(|(id, node)| ((*id).to_owned(), node.clone()))
            .collect()
    }

    fn ecs_ids(scene: &mut WorldScene) -> Vec<String> {
        let mut query = scene.world.query::<&WorldNodeId>();
        let mut ids: Vec<String> = query.iter(&scene.world).map(|id| id.0.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn empty_scene_has_no_nodes() {
        let scene = WorldScene::default();
        assert!(scene.is_empty());
        assert_eq!(scene.position("a"), None);
        assert!(scene.snapshot().is_empty());
    }

    #[test]
    fn sync_spawns_nodes_with_transforms() {
        let mut scene = WorldScene::default();
        scene.sync(&nodes(&[
            ("b", node("tree", [4.0, 5.0, 6.0])),
            ("a", node("rock", [1.0, 2.0, 3.0])),
        ]));

        assert_eq!(scene.len(), 2);
        assert_eq!(scene.position("a"), Some([1.0, 2.0, 3.0]));
        assert_eq!(
            scene.snapshot(),
            vec![
                WorldNodeSnapshot {
                    id: "a".into(),
                    asset: "rock".into(),
                    position: [1.0, 2.0, 3.0],
                },
                WorldNodeSnapshot {
                    id: "b".into(),
                    asset: "tree".into(),
                    position: [4.0, 5.0, 6.0],
                },
            ]
        );
        assert_eq!(ecs_ids(&mut scene), vec!["a", "b"]);
    }

    #[test]
    fn sync_keeps_entity_and_updates_transform() {
        let mut scene = WorldScene::default();
        scene.sync(&nodes(&[("a", node("rock", [0.0, 0.0, 0.0]))]));
        let entity = scene.entity("a").unwrap();

        scene.sync(&nodes(&[("a", node("boulder", [7.0, -1.0, 2.5]))]));

        assert_eq!(scene.entity("a"), Some(entity));
        assert_eq!(scene.position("a"), Some([7.0, -1.0, 2.5]));
        assert_eq!(scene.snapshot()[0].asset, "boulder");
        let global = scene.world.get::<GlobalTransform>(entity).unwrap();
        assert_eq!(global.translation().to_array(), [7.0, -1.0, 2.5]);
    }

    #[test]
    fn sync_preserves_rotation_and_scale() {
        let mut scene = WorldScene::default();
        scene.sync(&nodes(&[("a", node("rock", [0.0, 0.0, 0.0]))]));
        let entity = scene.entity("a").unwrap();
        scene.world.get_mut::<Transform>(entity).unwrap().scale = Vec3::splat(2.0);

        scene.sync(&nodes(&[("a", node("rock", [1.0, 0.0, 0.0]))]));

        let transform = scene.world.get::<Transform>(entity).unwrap();
        assert_eq!(transform.scale, Vec3::splat(2.0));
        assert_eq!(transform.translation, Vec3::X);
    }

    #[test]
    fn sync_despawns_retired_nodes() {
        let mut scene = WorldScene::default();
        scene.sync(&nodes(&[
            ("a", node("rock", [0.0, 0.0, 0.0])),
            ("b", node("tree", [1.0, 0.0, 0.0])),
        ]));
        let retired = scene.entity("a").unwrap();

        scene.sync(&nodes(&[("b", node("tree", [1.0, 0.0, 0.0]))]));

        assert_eq!(scene.len(), 1);
        assert_eq!(scene.position("a"), None);
        assert_eq!(scene.entity("a"), None);
        assert!(scene.world.get::<Transform>(retired).is_none());
        assert_eq!(ecs_ids(&mut scene), vec!["b"]);
    }

    #[test]
    fn readded_id_gets_a_fresh_entity() {
        let mut scene = WorldScene::default();
        scene.sync(&nodes(&[("a", node("rock", [0.0, 0.0, 0.0]))]));
        scene.sync(&BTreeMap::new());
        assert!(scene.is_empty());

        scene.sync(&nodes(&[("a", node("rock", [3.0, 0.0, 0.0]))]));

        assert_eq!(scene.position("a"), Some([3.0, 0.0, 0.0]));
        assert_eq!(ecs_ids(&mut scene), vec!["a"]);
    }

    #[test]
    fn sync_surfaces_mirrors_pose_and_matches_core_transform_point() {
        let mut scene = WorldScene::default();
        let initial = Surface {
            position: [2.0, 1.0, -6.0],
            rotation: [0.15, 0.4, -0.2],
            scale: [1.5, 1.0, 0.75],
        };
        let mut map = BTreeMap::from([("ferry".to_owned(), initial.clone())]);
        scene.sync_surfaces(&map);
        let entity = scene.surface_entity("ferry").unwrap();

        let global = scene.world.get::<GlobalTransform>(entity).unwrap();
        let local = [1.2, -0.3, 0.8];
        let ecs_point = global.transform_point(Vec3::from_array(local)).to_array();
        let core_point = initial.transform_point(local);
        for (a, b) in ecs_point.into_iter().zip(core_point) {
            assert!(
                (a - b).abs() < 1e-5,
                "ECS {ecs_point:?} != core {core_point:?}"
            );
        }

        // Updating keeps the same entity; removing despawns it.
        map.get_mut("ferry").unwrap().position = [3.0, 2.0, -5.0];
        scene.sync_surfaces(&map);
        assert_eq!(scene.surface_entity("ferry"), Some(entity));
        assert_eq!(scene.surface("ferry").unwrap().position, [3.0, 2.0, -5.0]);
        scene.sync_surfaces(&BTreeMap::new());
        assert_eq!(scene.surface_entity("ferry"), None);
    }

    #[test]
    fn test_gpu_descriptor_uses_dx12_on_windows_and_preserves_other_defaults() {
        let descriptor = crate::test_gpu::instance_descriptor();
        #[cfg(target_os = "windows")]
        assert_eq!(descriptor.backends, wgpu::Backends::DX12);
        #[cfg(not(target_os = "windows"))]
        assert_eq!(
            descriptor.backends,
            wgpu::InstanceDescriptor::new_without_display_handle().backends
        );
    }

    #[test]
    fn require_gpu_tests_flag_matches_exact_one() {
        use std::ffi::OsStr;
        assert!(crate::test_gpu::is_require_gpu_tests(Some(OsStr::new("1"))));
        assert!(!crate::test_gpu::is_require_gpu_tests(None));
        assert!(!crate::test_gpu::is_require_gpu_tests(Some(OsStr::new(""))));
        assert!(!crate::test_gpu::is_require_gpu_tests(Some(OsStr::new("0"))));
    }
}
