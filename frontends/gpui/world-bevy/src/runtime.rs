//! One scripted world per window. The host decides when to tick and where to fetch assets.
use crate::{WorldScene, mesh::Mesh};
use graffitty_world_core::World;
pub use graffitty_world_core::{CameraPose, Request, Surface};
use graffitty_world_script::WorldScript;
pub use graffitty_world_script::Device;
use graffitty_world_core::settings::Values;
use std::collections::BTreeMap;

pub struct Runtime {
    script: WorldScript,
    world: World,
    time: f32,
    scene: WorldScene,
    meshes: BTreeMap<String, Mesh>,
}

impl Runtime {
    /// The caller must trust the source before construction. Loading executes Lua.
    pub fn from_trusted_source(source: &str, mobile: bool) -> anyhow::Result<Self> {
        Ok(Self::new(WorldScript::from_trusted_source_on(source, mobile)?, mobile))
    }

    pub fn from_imported_source(source: &str, device: &Device, root: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self::new(WorldScript::from_imported_source(source, root, device)?, device.mobile))
    }

    pub fn from_embedded_source(source: &str, device: &Device, read: fn(&str) -> Option<Vec<u8>>) -> anyhow::Result<Self> {
        Ok(Self::new(WorldScript::from_embedded_source(source, read, device)?, device.mobile))
    }

    pub fn from_trusted_folder(source: &str, device: &Device, root: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self::new(WorldScript::from_trusted_folder(source, root, device)?, device.mobile))
    }

    pub fn config(&self) -> Option<&serde_json::Value> {
        self.script.config()
    }

    /// Changes the world's declared settings at the next tick. Returns whether one is needed.
    pub fn set_settings(&mut self, values: &Values) -> bool {
        self.script.set_settings(values)
    }

    fn new(script: WorldScript, mobile: bool) -> Self {
        Self {
            script,
            world: World::new(mobile),
            time: 0.,
            scene: WorldScene::default(),
            meshes: BTreeMap::new(),
        }
    }

    pub fn tick(&mut self, dt: f32, flight: f32) -> anyhow::Result<()> {
        anyhow::ensure!(
            dt.is_finite() && dt >= 0. && flight.is_finite(),
            "invalid world clock"
        );
        let frame = self.world.frame(self.time, dt, flight);
        let commands = self.script.tick(&frame)?;
        self.world.apply(&commands).map_err(anyhow::Error::msg)?;
        self.time += dt;
        self.sync();
        Ok(())
    }

    fn sync(&mut self) {
        let visible = self.world.visible();
        self.meshes
            .retain(|asset, _| visible.values().any(|node| &node.asset == asset));
        self.scene.sync(&visible);
        self.scene.sync_surfaces(self.world.surfaces());
    }

    pub fn request(&mut self) -> Option<Request> {
        self.world.request()
    }

    /// The host streams landscape batches directly into its GPU cache.
    pub fn complete_stream(&mut self, request: Request, success: bool) {
        if self.world.complete(request, success) {
            self.sync();
        }
    }

    pub fn complete(
        &mut self,
        request: Request,
        result: Result<Mesh, String>,
    ) -> anyhow::Result<()> {
        let asset = request.asset.clone();
        if self.world.complete(request, result.is_ok()) {
            self.meshes
                .insert(asset, result.map_err(anyhow::Error::msg)?);
            self.sync();
        }
        Ok(())
    }

    pub fn scene(&self) -> &WorldScene {
        &self.scene
    }
    pub fn meshes(&self) -> &BTreeMap<String, Mesh> {
        &self.meshes
    }
    pub fn surfaces(&self) -> &BTreeMap<String, Surface> {
        self.world.surfaces()
    }
    pub fn camera(&self) -> Option<CameraPose> {
        self.world.camera()
    }
}

/// Keep the camera stable as roofs finish loading. Portrait windows need a wider vertical field.
/// Test-only: the courtyard and sky ferry worlds stay out of production builds.
#[cfg(test)]
pub fn courtyard_camera(aspect: f32) -> crate::render::Camera {
    crate::render::Camera {
        eye: [0., 0., 0.],
        fov_y: 2. * (0.62 / aspect.clamp(0.2, 1.)).atan(),
        near: 0.1,
        far: 100.,
    }
}

#[cfg(test)]
pub const COURTYARD: &str = include_str!("../examples/courtyard/init.lua");
#[cfg(test)]
pub const SKY_FERRY: &str = include_str!("../examples/sky_ferry/init.lua");

#[cfg(test)]
pub fn courtyard_mesh(asset: &str) -> Result<Mesh, String> {
    crate::mesh::decode(match asset {
        "tower.glb" => include_bytes!("../examples/courtyard/tower.glb").as_slice(),
        "roof.glb" => include_bytes!("../examples/courtyard/roof.glb").as_slice(),
        _ => return Err("asset missing from courtyard".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coroutine_waits_for_both_the_asset_and_flight_without_blocking() -> anyhow::Result<()> {
        for ready_first in [true, false] {
            let mut world = Runtime::from_trusted_source(
                include_str!("../examples/streaming/init.lua"),
                true,
            )?;
            world.tick(0., 0.)?;
            let tower = world.request().unwrap();
            assert_eq!(tower.asset, "tower.glb");
            if ready_first {
                world.complete(tower, courtyard_mesh("tower.glb"))?;
                world.tick(0.1, 0.4)?;
            } else {
                world.tick(0.1, 0.8)?;
                world.complete(tower, courtyard_mesh("tower.glb"))?;
            }
            assert!(world.request().is_none());
            world.tick(0.1, 0.8)?;
            let roof = world.request().unwrap();
            assert_eq!(roof.asset, "roof.glb");
            world.complete(roof, courtyard_mesh("roof.glb"))?;
            world.tick(0.1, 1.)?;
            assert_eq!(world.scene().len(), 2);
            assert!(world.request().is_none());
        }
        Ok(())
    }

    #[test]
    fn flight_streams_shared_meshes_and_retires_them_on_departure() -> anyhow::Result<()> {
        for mobile in [true, false] {
            let mut world = Runtime::from_trusted_source(COURTYARD, mobile)?;
            world.tick(0., 0.)?;
            let tower = world.request().unwrap();
            assert_eq!(tower.asset, "tower.glb");
            assert!(world.request().is_none());
            world.tick(0.1, 0.4)?;
            world.complete(tower, courtyard_mesh("tower.glb"))?;
            assert_eq!(world.scene().len(), 2);
            let first = world.scene().entity("west");
            let roof = world.request();
            assert_eq!(roof.is_none(), mobile);
            world.tick(0.1, 0.75)?;
            let roof = roof.or_else(|| world.request()).unwrap();
            world.complete(roof, courtyard_mesh("roof.glb"))?;
            assert_eq!(world.meshes().len(), 2);
            assert_eq!(world.scene().len(), 4);
            assert_eq!(world.scene().entity("west"), first);
            assert_eq!(world.scene().position("east").unwrap()[2], -6.);
            world.tick(0.1, 0.)?;
            assert_eq!(world.meshes().len(), 1);
            assert_eq!(world.scene().len(), 2);
        }
        Ok(())
    }

    #[test]
    fn sky_ferry_moving_surface_and_custom_flight_respect_mobile_budget() -> anyhow::Result<()> {
        for mobile in [true, false] {
            let mut world = Runtime::from_trusted_source(SKY_FERRY, mobile)?;
            world.tick(0., 0.)?;

            // Custom flight camera is authored from tick 0, with gentler roll and wider FOV on mobile.
            let start_cam = world.camera().expect("flight camera pose");
            assert_eq!(start_cam.fov_y, Some(if mobile { 0.92 } else { 0.78 }));
            assert!((start_cam.roll - if mobile { 0.04 } else { 0.08 }).abs() < 1e-5);

            // Moving surface entity is mirrored in Bevy ECS even while meshes stream in.
            let ferry_entity = world
                .scene()
                .surface_entity("ferry")
                .expect("ferry surface");
            let tower = world.request().unwrap();
            assert_eq!(tower.asset, "tower.glb");
            assert!(
                world.request().is_none(),
                "only tower.glb requested at flight=0"
            );
            world.complete(tower, courtyard_mesh("tower.glb"))?;
            assert_eq!(world.scene().len(), 2);
            let west_start = world.scene().position("hull-west").unwrap();

            // Mid-flight: moving surface advances along deckPath and carries mounted props.
            world.tick(0.5, 0.5)?;
            assert_eq!(world.scene().surface_entity("ferry"), Some(ferry_entity));
            let west_mid = world.scene().position("hull-west").unwrap();
            assert_ne!(
                west_mid, west_start,
                "mounted prop rides the moving surface"
            );
            let mid_cam = world.camera().unwrap();
            assert_ne!(mid_cam.eye, start_cam.eye);
            // Mobile defers roof detail until flight >= 0.6; desktop requests it at 0.3.
            let early_roof = world.request();
            assert_eq!(early_roof.is_none(), mobile);

            // Arrival: detail streams in (1 cabin on mobile, 2 on desktop).
            world.tick(0.5, 0.8)?;
            let roof = early_roof.or_else(|| world.request()).unwrap();
            assert_eq!(roof.asset, "roof.glb");
            world.complete(roof, courtyard_mesh("roof.glb"))?;
            assert_eq!(world.meshes().len(), 2);
            assert_eq!(world.scene().len(), if mobile { 3 } else { 4 });

            // Departure retires the detail mesh cleanly.
            world.tick(0.1, 0.0)?;
            assert_eq!(world.meshes().len(), 1);
            assert_eq!(world.scene().len(), 2);
        }
        Ok(())
    }
}
