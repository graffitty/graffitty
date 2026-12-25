//! Device-independent scene commands. The host owns time, loading and resource limits.
pub mod scenery;
pub mod landscape;
pub mod scenery_motion;
pub mod settings;
pub mod slots;
pub mod visibility;
pub mod weather;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug, Clone, Serialize)]
pub struct Frame {
    pub time: f32,
    pub dt: f32,
    /// Normalized progress of the current flight.
    pub flight: f32,
    pub mobile: bool,
    pub ready: Vec<String>,
}

fn unit_scale() -> [f32; 3] {
    [1.; 3]
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

fn finite3(v: [f32; 3]) -> bool {
    v.iter().all(|c| c.is_finite())
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Command {
    Load {
        id: String,
        asset: String,
    },
    Place {
        id: String,
        position: [f32; 3],
    },
    Remove {
        id: String,
    },
    /// Create or update a moving surface (anchor frame) that props or the
    /// workspace wall can ride on.
    Surface {
        id: String,
        position: [f32; 3],
        #[serde(default)]
        rotation: [f32; 3],
        #[serde(default = "unit_scale")]
        scale: [f32; 3],
    },
    /// Attach an existing node to a moving surface at a local offset.
    Mount {
        id: String,
        surface: String,
        #[serde(default)]
        offset: [f32; 3],
    },
    /// Author a camera pose along a custom flight path.
    Camera {
        eye: [f32; 3],
        target: [f32; 3],
        #[serde(default)]
        roll: f32,
        #[serde(default)]
        fov_y: Option<f32>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub asset: String,
    pub position: [f32; 3],
}

/// A moving surface in world space (Euler XYZ rotation in radians).
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

impl Surface {
    /// Transforms a surface-local point into world space using scale, intrinsic
    /// XYZ Euler rotation (`R_x * R_y * R_z`, matching `EulerRot::XYZ`), then translation.
    pub fn transform_point(&self, local: [f32; 3]) -> [f32; 3] {
        let [sx, sy, sz] = [
            local[0] * self.scale[0],
            local[1] * self.scale[1],
            local[2] * self.scale[2],
        ];
        let (sin_x, cos_x) = self.rotation[0].sin_cos();
        let (sin_y, cos_y) = self.rotation[1].sin_cos();
        let (sin_z, cos_z) = self.rotation[2].sin_cos();

        let x1 = sx * cos_z - sy * sin_z;
        let y1 = sx * sin_z + sy * cos_z;
        let z1 = sz;

        let x2 = x1 * cos_y + z1 * sin_y;
        let y2 = y1;
        let z2 = -x1 * sin_y + z1 * cos_y;

        let x3 = x2;
        let y3 = y2 * cos_x - z2 * sin_x;
        let z3 = y2 * sin_x + z2 * cos_x;

        [
            self.position[0] + x3,
            self.position[1] + y3,
            self.position[2] + z3,
        ]
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Mount {
    surface: String,
    offset: [f32; 3],
}

/// Script-authored camera pose along a custom flight path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    /// Bank / roll around the forward view axis in radians.
    pub roll: f32,
    /// Optional vertical field of view in radians.
    pub fov_y: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub asset: String,
    generation: u64,
}

/// Requests are tied to one world instance. Drop the instance and its queue together.
#[derive(Clone)]
pub struct World {
    nodes: BTreeMap<String, Node>,
    surfaces: BTreeMap<String, Surface>,
    mounts: BTreeMap<String, Mount>,
    camera: Option<CameraPose>,
    loaded: BTreeSet<String>,
    pending: BTreeMap<String, u64>,
    generation: u64,
    mobile: bool,
}

impl World {
    pub fn new(mobile: bool) -> Self {
        Self {
            mobile,
            nodes: BTreeMap::new(),
            surfaces: BTreeMap::new(),
            mounts: BTreeMap::new(),
            camera: None,
            loaded: BTreeSet::new(),
            pending: BTreeMap::new(),
            generation: 0,
        }
    }

    pub fn frame(&self, time: f32, dt: f32, flight: f32) -> Frame {
        Frame {
            time,
            dt,
            flight: flight.clamp(0., 1.),
            mobile: self.mobile,
            ready: self
                .nodes
                .iter()
                .filter(|(_, n)| self.loaded.contains(&n.asset))
                .map(|(id, _)| id.clone())
                .collect(),
        }
    }

    pub fn visible(&self) -> BTreeMap<String, Node> {
        self.nodes
            .iter()
            .filter(|(_, n)| self.loaded.contains(&n.asset))
            .map(|(id, n)| {
                let position = self
                    .mounts
                    .get(id)
                    .and_then(|mount| {
                        self.surfaces
                            .get(&mount.surface)
                            .map(|surface| surface.transform_point(mount.offset))
                    })
                    .unwrap_or(n.position);
                (
                    id.clone(),
                    Node {
                        asset: n.asset.clone(),
                        position,
                    },
                )
            })
            .collect()
    }

    pub fn surfaces(&self) -> &BTreeMap<String, Surface> {
        &self.surfaces
    }

    pub fn camera(&self) -> Option<CameraPose> {
        self.camera
    }

    /// Commit the entire update or retain the previous scene on invalid input.
    pub fn apply(&mut self, commands: &[Command]) -> Result<(), &'static str> {
        if commands.len() > 1024 {
            return Err("too many world commands");
        }
        let budget = if self.mobile { 128 } else { 512 };
        let mut next = self.nodes.clone();
        let mut next_surfaces = self.surfaces.clone();
        let mut next_mounts = self.mounts.clone();
        let mut next_camera = self.camera;
        for command in commands {
            match command {
                Command::Load { id, asset } => {
                    if !valid_id(id) {
                        return Err("invalid node id");
                    }
                    if asset.len() > 256
                        || !(asset.ends_with(".glb") || asset.ends_with(".mesh"))
                        || !asset.split('/').all(|s| {
                            !s.is_empty()
                                && s != "."
                                && s != ".."
                                && s.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                        })
                    {
                        return Err("invalid package asset");
                    }
                    let node = next.entry(id.clone()).or_insert_with(|| Node {
                        asset: asset.clone(),
                        position: [0.; 3],
                    });
                    node.asset.clone_from(asset);
                    if next.len() + next_surfaces.len() > budget {
                        return Err("world node budget exceeded");
                    }
                }
                Command::Place { id, position } => {
                    if !finite3(*position) {
                        return Err("invalid position");
                    }
                    next.get_mut(id).ok_or("unknown node")?.position = *position;
                    next_mounts.remove(id);
                }
                Command::Surface {
                    id,
                    position,
                    rotation,
                    scale,
                } => {
                    if !valid_id(id) {
                        return Err("invalid surface id");
                    }
                    if !finite3(*position) || !finite3(*rotation) {
                        return Err("invalid surface pose");
                    }
                    if !scale
                        .iter()
                        .all(|s| s.is_finite() && *s > 0. && *s <= 1000.)
                    {
                        return Err("invalid surface scale");
                    }
                    next_surfaces.insert(
                        id.clone(),
                        Surface {
                            position: *position,
                            rotation: *rotation,
                            scale: *scale,
                        },
                    );
                    if next.len() + next_surfaces.len() > budget {
                        return Err("world node budget exceeded");
                    }
                }
                Command::Mount {
                    id,
                    surface,
                    offset,
                } => {
                    if !finite3(*offset) {
                        return Err("invalid mount offset");
                    }
                    if !next.contains_key(id) {
                        return Err("unknown node");
                    }
                    if !next_surfaces.contains_key(surface) {
                        return Err("unknown surface");
                    }
                    next_mounts.insert(
                        id.clone(),
                        Mount {
                            surface: surface.clone(),
                            offset: *offset,
                        },
                    );
                }
                Command::Camera {
                    eye,
                    target,
                    roll,
                    fov_y,
                } => {
                    if !finite3(*eye) || !finite3(*target) {
                        return Err("invalid camera pose");
                    }
                    let dx = target[0] - eye[0];
                    let dy = target[1] - eye[1];
                    let dz = target[2] - eye[2];
                    if dx * dx + dy * dy + dz * dz <= 1e-8 {
                        return Err("camera eye and target coincide");
                    }
                    if !roll.is_finite() || roll.abs() > std::f32::consts::PI {
                        return Err("invalid camera roll");
                    }
                    if let Some(fov) = fov_y
                        && (!fov.is_finite() || !(0.2..=2.2).contains(fov))
                    {
                        return Err("invalid camera fov");
                    }
                    next_camera = Some(CameraPose {
                        eye: *eye,
                        target: *target,
                        roll: *roll,
                        fov_y: *fov_y,
                    });
                }
                Command::Remove { id } => {
                    next.remove(id);
                    next_mounts.remove(id);
                    if let Some(removed) = next_surfaces.remove(id) {
                        // Bake the last resolved world position of detached nodes so
                        // removing a surface never leaves dangling refs or snaps to origin.
                        let detached: Vec<(String, [f32; 3])> = next_mounts
                            .iter()
                            .filter(|(_, mount)| mount.surface == *id)
                            .map(|(node_id, mount)| {
                                (node_id.clone(), removed.transform_point(mount.offset))
                            })
                            .collect();
                        for (node_id, world_pos) in detached {
                            next_mounts.remove(&node_id);
                            if let Some(node) = next.get_mut(&node_id) {
                                node.position = world_pos;
                            }
                        }
                    }
                }
            }
        }
        let wanted: BTreeSet<_> = next.values().map(|n| &n.asset).collect();
        self.loaded.retain(|a| wanted.contains(a));
        self.pending.retain(|a, _| wanted.contains(a));
        self.nodes = next;
        self.surfaces = next_surfaces;
        self.mounts = next_mounts;
        self.camera = next_camera;
        Ok(())
    }

    /// Return one package-relative read at a time. Multiple nodes share one asset.
    pub fn request(&mut self) -> Option<Request> {
        if self.pending.len() >= if self.mobile { 1 } else { 4 } {
            return None;
        }
        let asset = self
            .nodes
            .values()
            .map(|n| &n.asset)
            .find(|a| !self.loaded.contains(*a) && !self.pending.contains_key(*a))?
            .clone();
        self.generation += 1;
        self.pending.insert(asset.clone(), self.generation);
        Some(Request {
            asset,
            generation: self.generation,
        })
    }

    /// Ignore late results after removal or replacement.
    pub fn complete(&mut self, request: Request, success: bool) -> bool {
        if self.pending.get(&request.asset) != Some(&request.generation) {
            return false;
        }
        self.pending.remove(&request.asset);
        if success {
            self.loaded.insert(request.asset);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn load(id: &str, asset: &str) -> Command {
        Command::Load {
            id: id.into(),
            asset: asset.into(),
        }
    }

    #[test]
    fn pending_motion_is_applied_when_the_asset_arrives() {
        let mut w = World::new(true);
        w.apply(&[
            load("a", "sky.glb"),
            load("b", "sky.glb"),
            load("c", "hill.glb"),
        ])
        .unwrap();
        let sky = w.request().unwrap();
        assert!(w.request().is_none());
        w.apply(&[Command::Place {
            id: "b".into(),
            position: [1., 2., 3.],
        }])
        .unwrap();
        assert!(w.visible().is_empty());
        assert!(w.complete(sky, true));
        assert_eq!(w.visible()["b"].position, [1., 2., 3.]);
        assert_eq!(w.frame(1., 0.1, 0.5).ready, ["a", "b"]);
        assert_eq!(w.request().unwrap().asset, "hill.glb");
    }

    #[test]
    fn stale_completion_and_invalid_batches_cannot_change_a_new_scene() {
        let mut w = World::new(false);
        w.apply(&[load("a", "a.glb")]).unwrap();
        let old = w.request().unwrap();
        w.apply(&[Command::Remove { id: "a".into() }]).unwrap();
        w.apply(&[load("a", "a.glb")]).unwrap();
        let new = w.request().unwrap();
        assert!(!w.complete(old, true));
        assert!(w.visible().is_empty());
        assert!(w.complete(new, true));
        for bad in [
            "../a.glb",
            "/a.glb",
            "a/../../b.glb",
            "https://host/a.glb",
            "a%2fb.glb",
            "a.gltf",
        ] {
            assert!(w.apply(&[load("a", "b.glb"), load("b", bad)]).is_err());
            assert_eq!(w.visible()["a"].asset, "a.glb");
        }
    }

    #[test]
    fn moving_surface_transforms_mounted_nodes_and_validates_camera_pose() {
        let mut w = World::new(true);
        w.apply(&[
            Command::Surface {
                id: "deck".into(),
                position: [10., 2., -5.],
                rotation: [0., std::f32::consts::FRAC_PI_2, 0.],
                scale: [2., 1., 1.],
            },
            load("mast", "mast.glb"),
            Command::Mount {
                id: "mast".into(),
                surface: "deck".into(),
                offset: [1., 3., 0.],
            },
            Command::Camera {
                eye: [0., 2., 4.],
                target: [10., 2., -5.],
                roll: 0.1,
                fov_y: Some(0.9),
            },
        ])
        .unwrap();
        let mast = w.request().unwrap();
        assert!(w.complete(mast, true));

        // Local [1, 3, 0] scaled by [2, 1, 1] -> [2, 3, 0], rotated +90 deg around Y -> [0, 3, -2],
        // translated by [10, 2, -5] -> [10, 5, -7].
        let pos = w.visible()["mast"].position;
        for (got, want) in pos.into_iter().zip([10., 5., -7.]) {
            assert!((got - want).abs() < 1e-5, "{pos:?} != [10, 5, -7]");
        }
        assert_eq!(w.camera().unwrap().fov_y, Some(0.9));

        // Moving the surface moves mounted nodes automatically.
        w.apply(&[Command::Surface {
            id: "deck".into(),
            position: [0., 0., -8.],
            rotation: [0.; 3],
            scale: [1.; 3],
        }])
        .unwrap();
        assert_eq!(w.visible()["mast"].position, [1., 3., -8.]);

        // Removing the surface detaches mounted nodes at their last resolved position.
        w.apply(&[Command::Remove { id: "deck".into() }]).unwrap();
        assert!(w.surfaces().is_empty());
        assert_eq!(w.visible()["mast"].position, [1., 3., -8.]);

        // Invalid camera or unknown surface rolls back the entire batch atomically.
        assert!(
            w.apply(&[Command::Camera {
                eye: [1., 1., 1.],
                target: [1., 1., 1.],
                roll: 0.,
                fov_y: None,
            },])
                .is_err()
        );
        assert!(
            w.apply(&[Command::Mount {
                id: "mast".into(),
                surface: "missing".into(),
                offset: [0.; 3],
            }])
            .is_err()
        );
        assert_eq!(w.camera().unwrap().eye, [0., 2., 4.]);
    }
}
