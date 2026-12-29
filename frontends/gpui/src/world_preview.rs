//! Selected Bevy world behind the workspace. GPUI owns the window and GPU device.
use graffitty_world_core::visibility::{Terrain, View as Visibility};
use gpui::{App, Bounds, IntoElement, Pixels, Styled, canvas, px};
use gpui_wgpu::{LayerCommands, wgpu};
use graffitty_world_bevy::{
    landscape_post::{DofParams, LandscapePost, LandscapePostParams},
    landscape::{self, Landscape, Part},
    mesh::{self, Mesh},
    render::{AUTO_FOV_Y, Camera, Renderer},
    runtime::{CameraPose, Device, Request, Runtime},
    weather::Weather,
};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc},
    time::Instant,
};

use super::framing::World;
use graffitty_world_installer::Manifest;
use graffitty_scene_core::{
    Pose,
    camera_motion::{CameraMotion, Frame},
    glam::{Quat, Vec2, Vec3},
    navigation::NavigationGraph,
    scatter_motion,
    world_follow::{self, Follow, FollowBlend, SwitchDolly},
};
use graffitty_world_core::{
    scenery::{LandscapeSettings, vertical_fov},
    settings::{Settings, Values},
    slots::TabViewSlots,
    weather::SnowAtlas,
};

fn post_params(id: World) -> Option<LandscapePostParams> {
    // A preset is its base world's look: Bistro's presets keep Bistro's grade.
    match id.base() {
        // The authored environment leaves glow and color adjustments disabled.
        World::Bistro => Some(LandscapePostParams::bistro_ldr()),
        _ => None,
    }
}

/// Optional per-world or per-view post-processing choice from `world.configure`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PostSetting {
    /// Inherit the parent default (world setting for a view, or `post_params(id)` for a world).
    #[default]
    Inherit,
    /// Explicitly disabled (`post = "none"` or `post = false`); keep original output.
    Disabled,
    /// Explicit supported post-processing parameters.
    Custom(LandscapePostParams),
}

impl PostSetting {
    fn parse_opt(value: Option<&serde_json::Value>) -> anyhow::Result<Self> {
        let Some(value) = value else {
            return Ok(Self::Inherit);
        };
        if value.is_null() {
            return Ok(Self::Inherit);
        }
        match LandscapePostParams::from_json(value).map_err(anyhow::Error::msg)? {
            Some(params) => Ok(Self::Custom(params)),
            None => Ok(Self::Disabled),
        }
    }
}

/// Resolves the effective post-processing for a scene/view: view-level override,
/// then world-level `post` from `world.configure`, then the built-in default
/// (`Bistro` only; unconfigured personal worlds stay `None`).
fn resolve_post_params(
    id: World,
    world_post: PostSetting,
    view_post: PostSetting,
) -> Option<LandscapePostParams> {
    match view_post {
        PostSetting::Custom(params) => Some(params),
        PostSetting::Disabled => None,
        PostSetting::Inherit => match world_post {
            PostSetting::Custom(params) => Some(params),
            PostSetting::Disabled => None,
            PostSetting::Inherit => post_params(id),
        },
    }
}

const BISTRO_VIEWS: usize = 9;
/// The most authored destinations a personal world may list.
const MAX_PERSONAL_VIEWS: usize = 64;

#[derive(serde::Deserialize, Clone, Copy, Debug, PartialEq)]
struct AuthoredView {
    eye: [f32; 3],
    target: [f32; 3],
    fov_x: f32,
    near: f32,
    far: f32,
}

#[derive(serde::Deserialize)]
struct RawAuthoredView {
    #[serde(flatten)]
    view: AuthoredView,
    #[serde(default)]
    post: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct RawAuthoredScene {
    views: Vec<RawAuthoredView>,
    #[serde(default)]
    routes: Vec<Route>,
}

/// Directed navigation graph reconstructed from authored views and exported
/// traversal routes for mid-flight third-destination routing
/// (`SpatialTerminalWorld._navigation_route`).
struct RouteGraph {
    nodes: Vec<Vec3>,
    graph: NavigationGraph,
}

impl RouteGraph {
    const MERGE_EPSILON: f32 = 1e-3;

    fn build(views: &[AuthoredView], routes: &[Route]) -> Option<Self> {
        if routes.is_empty() || views.is_empty() {
            return None;
        }
        let mut nodes: Vec<Vec3> = views.iter().map(|v| Vec3::from(v.eye)).collect();
        let mut edges: Vec<Vec<(usize, f64)>> = vec![Vec::new(); nodes.len()];
        let mut routed_pairs = std::collections::BTreeSet::new();

        let intern =
            |point: Vec3, nodes: &mut Vec<Vec3>, edges: &mut Vec<Vec<(usize, f64)>>| -> usize {
                if let Some(existing) = nodes
                    .iter()
                    .position(|node| node.distance(point) <= Self::MERGE_EPSILON)
                {
                    return existing;
                }
                nodes.push(point);
                edges.push(Vec::new());
                nodes.len() - 1
            };
        let add_edge =
            |edges: &mut [Vec<(usize, f64)>], nodes: &[Vec3], from: usize, to: usize| {
                if from == to || edges[from].iter().any(|&(dst, _)| dst == to) {
                    return;
                }
                edges[from].push((to, f64::from(nodes[from].distance(nodes[to]))));
            };

        for route in routes {
            routed_pairs.insert((route.from, route.to));
            let mut prev = route.from;
            for &raw in &route.points {
                let next = intern(Vec3::from(raw), &mut nodes, &mut edges);
                add_edge(&mut edges, &nodes, prev, next);
                prev = next;
            }
            add_edge(&mut edges, &nodes, prev, route.to);
        }
        // Exported camera.json omits pairs with direct line of sight.
        for from in 0..views.len() {
            for to in 0..views.len() {
                if from != to && !routed_pairs.contains(&(from, to)) {
                    add_edge(&mut edges, &nodes, from, to);
                }
            }
        }
        let mut graph = NavigationGraph::default();
        graph.replace(edges);
        Some(Self { nodes, graph })
    }

    fn nearest(&self, origin: Vec3) -> Option<usize> {
        let mut best = None;
        let mut best_sq = f32::INFINITY;
        for (idx, &node) in self.nodes.iter().enumerate() {
            let d2 = node.distance_squared(origin);
            if d2 < best_sq {
                best_sq = d2;
                best = Some(idx);
            }
        }
        best
    }

    fn route_from(&self, origin: Vec3, destination: usize) -> Option<Vec<Vec3>> {
        let from_node = self.nearest(origin)?;
        let &dest_eye = self.nodes.get(destination)?;
        let path = self.graph.route(from_node, destination);
        if path.is_empty() {
            return None;
        }
        let mut points: Vec<Vec3> = path.into_iter().map(|idx| self.nodes[idx]).collect();
        // SpatialTerminalWorld._navigation_route: drop waypoints already behind
        // the current camera so interrupted flights never double back.
        while points.len() >= 2 && (origin - points[0]).dot(points[1] - points[0]) > 0. {
            points.remove(0);
        }
        // TerminalWorld._begin_navigation: strip the destination eye itself.
        while points.last().is_some_and(|p| p.distance(dest_eye) < 0.001) {
            points.pop();
        }
        Some(points)
    }
}

#[derive(Clone)]
struct AuthoredScene {
    views: Vec<AuthoredView>,
    view_posts: Vec<PostSetting>,
    routes: Vec<Route>,
    nav: Option<Arc<RouteGraph>>,
}

impl AuthoredScene {
    fn route_from(&self, origin: Vec3, destination: usize) -> Option<Vec<Vec3>> {
        self.nav.as_ref()?.route_from(origin, destination)
    }
}

#[derive(serde::Deserialize, Clone, Debug, PartialEq)]
struct Route {
    from: usize,
    to: usize,
    points: Vec<[f32; 3]>,
}

impl AuthoredView {
    fn focus_distance(self) -> f32 {
        Vec3::from(self.eye)
            .distance(Vec3::from(self.target))
            .max(0.1)
    }

    fn frame(self) -> Frame {
        let eye = Vec3::from(self.eye);
        let direction = Vec3::from(self.target) - eye;
        let up = if direction.normalize_or(Vec3::NEG_Z).y.abs() > 0.999 {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let half = (self.fov_x * 0.5).tan();
        Frame {
            transform: Pose::from_translation(eye).looking_to(direction, up),
            // Square reference frustum. The viewport aspect is applied at draw time.
            rect: [-half, -half, 2. * half, 2. * half],
        }
    }
}

/// Camera flight duration for a 3D world session switch, matching
/// `SpatialTerminalWorld._navigation_duration()` (`max(landing, departure)`):
/// `FlyAway` runs 1.5 s (never outrunning departing scatter) and
/// `FlyAwayAndIn` runs 2.1 s (sharing arrival landing).
fn spatial_navigation_duration(mode: super::session_transition::Mode) -> f32 {
    match mode {
        super::session_transition::Mode::None => 0.,
        super::session_transition::Mode::FlyAway
        | super::session_transition::Mode::FlyAwayAndIn => {
            super::session_transition::landing(mode).max(scatter_motion::DEPARTURE)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionSwitchState {
    /// Rest, instant/cut swap, restore/detach, `Mode::None`, effects off,
    /// or a tab switch that retired a session arrival.
    Idle,
    /// A session switch is waiting for the destination's topology and
    /// terminal frames to bind; hold the displayed camera pose.
    WaitingForBind,
    /// The arriving session is bound and its switch clock is running.
    Running(super::session_transition::Mode),
}

fn resolve_session_switch_state(
    allows_switch: bool,
    has_flight: bool,
    cut: bool,
    preparing: bool,
    bound: bool,
    arrival_ready: bool,
    empty_destination: bool,
    mode: super::session_transition::Mode,
) -> SessionSwitchState {
    if !allows_switch || !has_flight {
        return SessionSwitchState::Idle;
    }
    if bound {
        if cut {
            SessionSwitchState::Idle
        } else if preparing || !arrival_ready {
            // Keep the departing 3D camera held during the rest-capture frame
            // and until the arrival geometry settles so the world flight starts
            // on the same frame as `flight.start_at`.
            SessionSwitchState::WaitingForBind
        } else {
            SessionSwitchState::Running(mode)
        }
    } else if empty_destination {
        // TerminalWorld._session_capture_held: an empty destination has no
        // arrival layers; cut directly to its resting place.
        SessionSwitchState::Idle
    } else {
        SessionSwitchState::WaitingForBind
    }
}

fn session_switch_state(desktop: &super::Desktop, now: Instant) -> SessionSwitchState {
    let Some(flight) = desktop.session_flight.as_ref() else {
        return SessionSwitchState::Idle;
    };
    let bound = desktop.workspace_topology_ready
        && desktop
            .tab
            .is_some_and(|id| desktop.state.tabs.contains_key(&id))
        && desktop.subscribed.iter().all(|id| {
            id.0 >= graffitty_protocol::pane_id::CHROMIUM_BASE
                || desktop.frames.contains_key(&id.0)
        });
    resolve_session_switch_state(
        desktop.effect_allows("session_switch"),
        true,
        flight.is_cut(),
        flight.preparing(),
        bound,
        desktop.session_flight_arrival_ready(now),
        desktop.workspace_topology_ready && desktop.visible_tabs().is_empty(),
        flight.mode(),
    )
}

struct Travel {
    motion: CameraMotion,
    destination: usize,
    /// Endpoint pair `(from, to)` of an uninterrupted resting route. Only
    /// destinations matching one of these endpoints may reverse along the
    /// existing curve.
    flight_endpoints: Option<(usize, usize)>,
    /// Smoothstepped wall focus distances (metres) for snow thin-lens
    /// DoF during flight, matching `SpatialTerminalWorld._wall_distance`.
    from_distance: f32,
    to_distance: f32,
    /// Hold the displayed pose while the next session binds its topology/frames.
    held: bool,
    last: Instant,
}

impl Travel {
    fn new(view: AuthoredView, space: usize, now: Instant) -> Self {
        let distance = view.focus_distance();
        Self {
            motion: CameraMotion::new(view.frame()),
            destination: space,
            flight_endpoints: None,
            from_distance: distance,
            to_distance: distance,
            held: false,
            last: now,
        }
    }

    fn active(&self) -> bool {
        self.motion.moving() && !self.held
    }

    fn focus_distance(&self) -> f32 {
        if !self.motion.moving() {
            return self.to_distance;
        }
        let duration = self.motion.duration();
        let t = if duration > 0. {
            (self.motion.elapsed() / duration).clamp(0., 1.)
        } else {
            1.
        };
        let smooth = t * t * (3. - 2. * t);
        self.from_distance + (self.to_distance - self.from_distance) * smooth
    }

    fn hold(&mut self, now: Instant) {
        self.held = true;
        self.last = now;
    }

    fn settle(&mut self, scene: &AuthoredScene) {
        if let Some(&view) = scene.views.get(self.destination)
            && (self.motion.moving() || self.held)
        {
            let distance = view.focus_distance();
            self.motion.reset(view.frame());
            self.flight_endpoints = None;
            self.from_distance = distance;
            self.to_distance = distance;
            self.held = false;
        }
    }

    fn select(&mut self, scene: &AuthoredScene, space: usize, seconds: f32, now: Instant) {
        self.held = false;
        if space == self.destination {
            return;
        }
        let target_view = scene.views[space];
        let target = target_view.frame();
        let next_distance = target_view.focus_distance();
        if seconds <= 0. {
            self.motion.reset(target);
            self.flight_endpoints = None;
            self.from_distance = next_distance;
            self.to_distance = next_distance;
        } else {
            // Advance an in-flight motion to `now` before retargeting so mid-flight
            // reversals/interruptions branch from the actual displayed pose.
            if self.motion.moving() {
                let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
                if elapsed > 0. {
                    self.motion.advance_seconds(elapsed);
                }
            }
            let current_distance = self.focus_distance();
            let can_resume = self.motion.moving()
                && self
                    .flight_endpoints
                    .is_some_and(|(from, to)| space == from || space == to);
            if can_resume && self.motion.retarget_on_path(target, seconds) {
                self.from_distance = current_distance;
                self.to_distance = next_distance;
            } else {
                let origin = self.motion.frame().transform.translation;
                let departure_eye = Vec3::from(scene.views[self.destination].eye);
                if !self.motion.moving() && origin.distance(departure_eye) < 0.5 {
                    self.flight_endpoints = Some((self.destination, space));
                    let points: Vec<Vec3> = scene
                        .routes
                        .iter()
                        .find(|r| r.from == self.destination && r.to == space)
                        .map(|route| route.points.iter().copied().map(Vec3::from).collect())
                        .unwrap_or_default();
                    self.motion.retarget(target, seconds, &points);
                    self.from_distance = current_distance;
                    self.to_distance = next_distance;
                } else if let Some(points) = scene.route_from(origin, space) {
                    self.flight_endpoints = None;
                    self.motion.retarget(target, seconds, &points);
                    self.from_distance = current_distance;
                    self.to_distance = next_distance;
                } else {
                    // No obstacle-avoiding route from mid-air origin: cut safely
                    // instead of flying straight through walls.
                    self.motion.reset(target);
                    self.flight_endpoints = None;
                    self.from_distance = next_distance;
                    self.to_distance = next_distance;
                }
            }
        }
        self.destination = space;
        self.last = now;
    }

    fn advance(&mut self, now: Instant) -> Option<Frame> {
        if !self.motion.moving() {
            return None;
        }
        if self.held {
            self.last = now;
            return Some(self.motion.frame());
        }
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        let frame = self.motion.advance_seconds(elapsed);
        if !self.motion.moving() {
            self.flight_endpoints = None;
            self.from_distance = self.to_distance;
            return None;
        }
        Some(frame)
    }

    fn apply(frame: Frame, focus_distance: f32, pose: &mut CameraPose, aspect: f32) {
        let eye = frame.transform.translation;
        let direction = frame.transform.rotation * Vec3::NEG_Z;
        let up = frame.transform.rotation * Vec3::Y;
        let base = if direction.y.abs() > 0.999 {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let distance = focus_distance.max(0.1);
        pose.eye = eye.to_array();
        pose.target = (eye + direction * distance).to_array();
        pose.roll = direction.dot(base.cross(up)).atan2(base.dot(up));
        pose.fov_y = Some(2. * (frame.rect[2] * 0.5 / aspect.max(1e-6)).atan());
    }
}

#[allow(clippy::too_many_arguments)]
fn step_space_traversal(
    authored: Option<&AuthoredScene>,
    travel: &mut Option<Travel>,
    session_anchored: &mut bool,
    pending_mobile_blend: &mut Option<usize>,
    session_space: Option<usize>,
    fallback_space: impl FnOnce() -> usize,
    switch: SessionSwitchState,
    mobile: bool,
    now: Instant,
) -> usize {
    let freshly_anchored = session_space.is_some() && !*session_anchored;
    if session_space.is_some() {
        *session_anchored = true;
    }
    let space = match session_space {
        Some(space) => space,
        None if *session_anchored && travel.is_some() => travel.as_ref().unwrap().destination,
        None => fallback_space(),
    };
    let Some(scene) = authored else {
        *pending_mobile_blend = None;
        return space;
    };
    let travel = travel.get_or_insert_with(|| Travel::new(scene.views[space], space, now));
    if freshly_anchored {
        // Initial server session bind settles straight onto its place
        // without flying or blending from the pre-Ready fallback view.
        *pending_mobile_blend = None;
        travel.select(scene, space, 0., now);
        return space;
    }
    if space == travel.destination {
        // Keep any in-flight camera moving (e.g. a tab switch inside the
        // arriving session); clear bind hold once back on the same place.
        // Only preserve an unconsumed mobile blend authorization while the
        // switch is still actively running with a non-zero mode duration.
        let keep_pending = mobile
            && *pending_mobile_blend == Some(space)
            && matches!(
                switch,
                SessionSwitchState::Running(mode) if spatial_navigation_duration(mode) > 0.
            );
        if !keep_pending {
            *pending_mobile_blend = None;
        }
        travel.held = false;
        return space;
    }
    match switch {
        SessionSwitchState::WaitingForBind => {
            *pending_mobile_blend = None;
            travel.hold(now);
            travel.destination
        }
        SessionSwitchState::Idle => {
            *pending_mobile_blend = None;
            travel.select(scene, space, 0., now);
            space
        }
        SessionSwitchState::Running(mode) => {
            let duration = spatial_navigation_duration(mode);
            *pending_mobile_blend = (mobile && duration > 0.).then_some(space);
            // Mobile incremental streaming retires batches per frame and requires
            // a fixed camera pose per stream; unrouted scenes cut safely instead
            // of clipping straight through authored world geometry.
            let seconds = if mobile || scene.routes.is_empty() {
                0.
            } else {
                duration
            };
            travel.select(scene, space, seconds, now);
            space
        }
    }
}

fn valid_authored_view(v: &AuthoredView) -> bool {
    v.eye.iter().chain(&v.target).all(|c| c.is_finite())
        && v.eye != v.target
        && v.near.is_finite()
        && v.near > 0.
        && v.far.is_finite()
        && v.far > v.near
        && v.fov_x.is_finite()
        && (0.2..=2.5).contains(&v.fov_x)
}

#[cfg(test)]
fn parse_authored_scene(id: World, bytes: impl Read) -> Option<AuthoredScene> {
    authored_scene(id, serde_json::from_reader(bytes).ok()?)
}

fn authored_scene(id: World, raw: RawAuthoredScene) -> Option<AuthoredScene> {
    let count = match id.base() {
        World::Custom(_) if raw.views.len() <= MAX_PERSONAL_VIEWS => raw.views.len(),
        _ => authored_view_count(id),
    };
    let mut views = Vec::with_capacity(raw.views.len());
    let mut view_posts = Vec::with_capacity(raw.views.len());
    for entry in raw.views {
        views.push(entry.view);
        view_posts.push(PostSetting::parse_opt(entry.post.as_ref()).ok()?);
    }
    if !(count > 0 && views.len() == count && views.iter().all(valid_authored_view)) {
        return None;
    }
    let mut seen_pairs = std::collections::BTreeSet::new();
    if !raw.routes.iter().all(|route| {
        route.from < count
            && route.to < count
            && route.from != route.to
            && !route.points.is_empty()
            && seen_pairs.insert((route.from, route.to))
            && route.points.iter().flatten().all(|v| v.is_finite())
    }) {
        return None;
    }
    let nav = RouteGraph::build(&views, &raw.routes).map(Arc::new);
    Some(AuthoredScene {
        views,
        view_posts,
        routes: raw.routes,
        nav,
    })
}

fn authored_view_count(id: World) -> usize {
    match id.base() {
        World::Bistro => BISTRO_VIEWS,
        _ => 0,
    }
}

/// Destinations a world's tabs and sessions cycle through: Bistro's fixed
/// nine, or however many views a personal world configures.
fn view_count(id: World, authored: Option<&AuthoredScene>) -> usize {
    match id.base() {
        World::Custom(_) => authored.map_or(0, |scene| scene.views.len()),
        _ => authored_view_count(id),
    }
}

/// Destination order for `count` views. Personal worlds follow the user's
/// `surface_order`; Bistro keeps its authored order.
fn space_order(id: World, count: usize, settings: &LandscapeSettings) -> Vec<usize> {
    match id.base() {
        World::Custom(_) => settings.ordered_space_indices(count),
        _ => (0..count).collect(),
    }
}

fn resolve_tab_space(
    order: &[usize],
    slots: &mut TabViewSlots<u64>,
    visible_tabs: &[u64],
    active_tab: Option<u64>,
) -> usize {
    // Keep existing assignments across transient empty-tab reconnect frames.
    if !visible_tabs.is_empty() {
        slots.sync(visible_tabs);
    }
    slots.space_for(active_tab, order)
}

fn apply_authored_view(
    pose: &mut CameraPose,
    view_clip: &mut View,
    authored: AuthoredView,
    aspect: f32,
) {
    view_clip.near = authored.near;
    view_clip.far = authored.far;
    pose.target = authored.target;
    pose.eye = authored.eye;
    pose.roll = 0.;
    pose.fov_y = Some(vertical_fov(authored.fov_x, aspect.max(1e-6)));
}

fn texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: [u32; 2],
    usage: wgpu::TextureUsages,
) -> Rc<wgpu::Texture> {
    Rc::new(device.create_texture(&wgpu::TextureDescriptor {
        label: Some("World scenery"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: usage
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    }))
}

use std::{io::Read, sync::OnceLock};

#[derive(serde::Deserialize, Clone, Copy, Debug, PartialEq)]
struct View {
    eye: [f32; 3],
    target: [f32; 3],
    fov_y: f32,
    near: f32,
    far: f32,
}

impl View {
    fn pose(self) -> CameraPose {
        CameraPose {
            eye: self.eye,
            target: self.target,
            fov_y: Some(self.fov_y),
            roll: 0.,
        }
    }
}

// Custom scripts may supply their own camera and omit camera.json.
const DEFAULT_VIEW: View = View {
    eye: [0.; 3],
    target: [0., 0., -1.],
    fov_y: std::f32::consts::FRAC_PI_3,
    near: 0.05,
    far: 2000.,
};

fn asset(path: &str) -> anyhow::Result<impl Read + use<>> {
    #[cfg(target_os = "android")]
    {
        let app = gpui_mobile::android::jni::android_app()
            .ok_or_else(|| anyhow::anyhow!("missing activity"))?;
        let manager = app.asset_manager();
        let path = std::ffi::CString::new(format!("worlds/{path}"))?;
        let file = manager
            .open(&path)
            .ok_or_else(|| anyhow::anyhow!("missing world asset"))?;
        Ok(file)
    }
    #[cfg(not(target_os = "android"))]
    {
        let exe = std::env::current_exe()?;
        let dir = exe
            .parent()
            .ok_or_else(|| anyhow::anyhow!("missing executable directory"))?;
        #[cfg(target_os = "macos")]
        let dir = dir.join("../Resources");
        Ok(std::fs::File::open(dir.join("worlds").join(path))?)
    }
}

fn download(id: World) -> Option<std::path::PathBuf> {
    if matches!(id, World::Flat2D | World::Flat3D) {
        return None;
    }
    if let Some(folder) = super::framing::configured_world_folder(id)
        && installed_at(id, &folder)
    {
        return Some(folder);
    }
    if managed_world(id, managed_custom) {
        let folder = managed_folder(&crate::world_downloads::directory()?, id);
        return data_world_at(id, &folder).then_some(folder);
    }
    None
}

/// Where the installer puts `id` in the managed folder `dir`: catalog
/// worlds at `<dir>/<id>`, custom imports at `<dir>/custom/<id>`.
fn managed_folder(dir: &std::path::Path, id: World) -> std::path::PathBuf {
    match id.base() {
        World::Custom(name) => dir.join("custom").join(name),
        _ => dir.join(id.path()),
    }
}

fn managed_custom(id: &str) -> bool {
    graffitty_world_installer::custom_id(id)
}

/// A world the managed folder may hold: a catalog world, or a custom ID that
/// `custom` accepts. The generated script quotes the ID as a Lua string, so
/// it also never holds a quote, backslash or control character.
fn managed_world(id: World, custom: fn(&str) -> bool) -> bool {
    match id.base() {
        World::Custom(name) => managed_custom_id(name, custom),
        base => catalog_world(id.path()) == Some(base),
    }
}

/// A personal world's `world.json` beside `init.lua`: it must name `id` and
/// accept this app version. Checked before the script runs, so an app upgrade
/// never executes a world it no longer supports.
fn check_manifest(id: &str, folder: &std::path::Path) -> std::io::Result<Manifest> {
    use std::io::{Error, ErrorKind};
    let invalid = |error: anyhow::Error| Error::new(ErrorKind::InvalidData, format!("{error:#}"));
    require_world_file(folder, "world.json").map_err(invalid)?;
    let manifest = Manifest::read(folder)?;
    if manifest.id != id {
        let error = format!("world.json names {:?}, not {id:?}", manifest.id);
        return Err(Error::new(ErrorKind::InvalidData, error));
    }
    manifest.check_compatibility()?;
    Ok(manifest)
}

/// An official or configured folder's optional `world.json`, read for
/// `id`. A folder without one still loads its `init.lua`.
fn folder_manifest(id: &str, folder: &std::path::Path) -> anyhow::Result<Option<Manifest>> {
    match folder.join("world.json").symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    require_world_file(folder, "world.json")?;
    Ok(Some(Manifest::read_for(folder, Some(id))?))
}

/// A preset entry, as `tools/pack_world.py` and the installer accept it: a
/// lowercase `.lua` file name beside `init.lua` of at most 255 bytes,
/// starting with a letter or digit. Never a path or a hidden file.
fn safe_entry(entry: &str) -> bool {
    entry.len() <= 255
        && entry.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && entry.strip_suffix(".lua").is_some_and(|stem| {
            !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
        })
}

/// The script `id` runs from `root`: its preset's entry, the manifest's
/// first preset for the base world, or `init.lua` (`init`) when the world
/// lists no presets. A missing preset or unsafe entry fails the load.
fn entry_script(
    id: World,
    root: &std::path::Path,
    init: &std::path::Path,
    manifest: Option<&Manifest>,
) -> anyhow::Result<std::path::PathBuf> {
    let mut presets = manifest.into_iter().flat_map(|manifest| manifest.presets.iter());
    let preset = match id.preset() {
        Some(name) => Some(
            presets
                .find(|preset| preset.id == name)
                .ok_or_else(|| anyhow::anyhow!("{} has no preset {name:?}", id.path()))?,
        ),
        None => presets.next(),
    };
    let Some(preset) = preset else { return Ok(init.to_path_buf()) };
    anyhow::ensure!(safe_entry(&preset.entry), "unsafe preset entry {:?}", preset.entry);
    require_world_file(root, &preset.entry)
}

fn managed_custom_id(id: &str, custom: fn(&str) -> bool) -> bool {
    catalog_world(id).is_none()
        && !matches!(id, "flat-2d" | "flat-3d")
        && custom(id)
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn terrain_config(world: &Runtime, root: &std::path::Path, id: &str) -> anyhow::Result<Terrain> {
    let Some(config) = world.config().and_then(|v| v.get("terrain")) else {
        return Ok(Terrain::default());
    };
    let terrain: Terrain = serde::Deserialize::deserialize(config)?;
    terrain.validate(&format!("{id}.mesh")).map_err(anyhow::Error::msg)?;
    for level in terrain.zones.iter().flat_map(|zone| &zone.lod) {
        let mut magic = [0; 4];
        std::fs::File::open(require_world_file(root, &level.mesh)?)?.read_exact(&mut magic)?;
        anyhow::ensure!(&magic == b"GFT1", "invalid zone mesh {}", level.mesh);
    }
    Ok(terrain)
}

struct FolderAssets {
    terrain: Terrain,
    view: View,
    authored: Option<AuthoredScene>,
    world: Runtime,
    /// What `world.json` declares.
    settings: Settings,
    landscape: bool,
    baked_lighting: bool,
    post: PostSetting,
}

const MAX_SCRIPT_BYTES: u64 = 1 << 20;

fn read_imported_script(path: &std::path::Path) -> anyhow::Result<String> {
    let mut source = String::new();
    std::fs::File::open(path)?.take(MAX_SCRIPT_BYTES + 1).read_to_string(&mut source)?;
    anyhow::ensure!(source.len() as u64 <= MAX_SCRIPT_BYTES, "init.lua exceeds {MAX_SCRIPT_BYTES} bytes");
    Ok(source)
}

fn require_world_file(root: &std::path::Path, name: &str) -> anyhow::Result<std::path::PathBuf> {
    let path = root.join(name);
    let meta = std::fs::metadata(&path)
        .map_err(|error| anyhow::anyhow!("missing world file {}: {error}", path.display()))?;
    anyhow::ensure!(
        meta.is_file(),
        "world file is not a regular file: {}",
        path.display()
    );
    let resolved = path.canonicalize()?;
    anyhow::ensure!(
        resolved.starts_with(root.canonicalize()?),
        "world file escapes its folder: {}",
        path.display()
    );
    Ok(resolved)
}

struct FolderFiles {
    script: std::path::PathBuf,
    landscape: bool,
}

fn world_files(id: World, root: &std::path::Path) -> anyhow::Result<FolderFiles> {
    let meta = std::fs::metadata(root)
        .map_err(|error| anyhow::anyhow!("missing world folder {}: {error}", root.display()))?;
    anyhow::ensure!(
        meta.is_dir(),
        "world path is not a folder: {}",
        root.display()
    );
    let script = require_world_file(root, "init.lua")?;
    let optional = matches!(id.base(), World::Custom(_));
    let mesh = format!("{}.mesh", id.path());
    let landscape = !optional || root.join(&mesh).try_exists()?;
    if landscape {
        require_world_file(root, &mesh)?;
    }
    Ok(FolderFiles {
        script,
        landscape,
    })
}

#[cfg(test)]
fn parse_camera(bytes: impl Read) -> anyhow::Result<View> {
    let v: View = serde_json::from_reader(bytes)
        .map_err(|error| anyhow::anyhow!("invalid camera.json: {error}"))?;
    checked_camera(v)
}

fn checked_camera(v: View) -> anyhow::Result<View> {
    // serde narrows JSON numbers such as 1e39 to an infinite f32.
    anyhow::ensure!(
        v.eye.iter().chain(&v.target).all(|c| c.is_finite()) && v.eye != v.target,
        "world camera needs a finite eye and target at different points"
    );
    anyhow::ensure!(
        v.near.is_finite()
            && v.near > 0.
            && v.far.is_finite()
            && v.far > v.near
            && (0.2..=2.2).contains(&v.fov_y),
        "world camera values out of range (near={}, far={}, fov_y={})",
        v.near,
        v.far,
        v.fov_y
    );
    Ok(v)
}

fn baked_lighting(config: &serde_json::Value) -> anyhow::Result<bool> {
    match config.get("baked_lighting") {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(|| anyhow::anyhow!("baked_lighting must be a boolean")),
    }
}

/// Folder scripts opt into a camera, lighting, post-processing and routes through world.configure.
fn folder_config(runtime: &Runtime) -> anyhow::Result<(View, bool, PostSetting)> {
    let Some(config) = runtime.config() else {
        return Ok((DEFAULT_VIEW, false, PostSetting::Inherit));
    };
    let view = if config.get("eye").is_some() || config.get("target").is_some() {
        checked_camera(serde::Deserialize::deserialize(config)?)?
    } else {
        DEFAULT_VIEW
    };
    let post = PostSetting::parse_opt(config.get("post"))?;
    if let Some(views) = config.get("views").and_then(serde_json::Value::as_array) {
        for (idx, entry) in views.iter().enumerate() {
            if let Some(view_post) = entry.get("post") {
                PostSetting::parse_opt(Some(view_post))
                    .map_err(|error| anyhow::anyhow!("views[{idx}].post: {error}"))?;
            }
        }
    }
    Ok((view, baked_lighting(config)?, post))
}

#[cfg(test)]
fn load_folder_view(id: World, root: &std::path::Path) -> anyhow::Result<View> {
    Ok(load_folder_assets(id, root)?.view)
}

fn load_folder_assets(id: World, root: &std::path::Path) -> anyhow::Result<FolderAssets> {
    let downloads = crate::world_downloads::directory();
    folder_assets(id, root, downloads.as_deref())
}

fn folder_assets(
    id: World,
    root: &std::path::Path,
    catalog: Option<&std::path::Path>,
) -> anyhow::Result<FolderAssets> {
    folder_assets_with(id, root, catalog, managed_custom)
}

/// `folder_assets` with `custom` naming the custom IDs the managed folder may hold.
fn folder_assets_with(
    id: World,
    root: &std::path::Path,
    catalog: Option<&std::path::Path>,
    custom: fn(&str) -> bool,
) -> anyhow::Result<FolderAssets> {
    folder_on_device(id, root, catalog, custom, &device_profile())
}

fn device_profile() -> Device {
    #[allow(unused_mut)]
    let mut device = Device::new(cfg!(any(target_os = "ios", target_os = "android")));
    #[cfg(target_os = "android")]
    {
        unsafe extern "C" {
            fn __system_property_get(name: *const libc::c_char, value: *mut libc::c_char) -> libc::c_int;
        }
        // ro.product.model is a product name shared by the model, never a device ID.
        let mut buf = [0u8; 128];
        let len = unsafe { __system_property_get(c"ro.product.model".as_ptr(), buf.as_mut_ptr().cast()) };
        if len > 0 {
            device.model = String::from_utf8(buf[..len as usize].to_vec()).ok();
        }
        device.tablet = gpui_mobile::android::jni::android_app()
            .and_then(|app| app.config().copy().smallest_screen_width_dp())
            .filter(|dp| *dp > 0)
            .map(|dp| dp >= 600);
    }
    #[cfg(target_os = "ios")]
    {
        let mut info = std::mem::MaybeUninit::<libc::utsname>::uninit();
        // uname writes a terminated machine identifier on success.
        if unsafe { libc::uname(info.as_mut_ptr()) } == 0 {
            let info = unsafe { info.assume_init() };
            let model = unsafe { std::ffi::CStr::from_ptr(info.machine.as_ptr()) }.to_string_lossy();
            if model.starts_with("iPad") || model.starts_with("iPhone") || model.starts_with("iPod") {
                device.tablet = Some(model.starts_with("iPad"));
                device.model = Some(model.into_owned());
            }
        }
    }
    device
}

fn folder_on_device(
    id: World,
    root: &std::path::Path,
    catalog: Option<&std::path::Path>,
    custom: fn(&str) -> bool,
    device: &Device,
) -> anyhow::Result<FolderAssets> {
    let files = world_files(id, root)?;
    // Resolve both paths so an alias into the installer cannot gain desktop trust.
    let mut imported = false;
    if let Some(dir) = catalog && dir.try_exists()? {
        let resolved = dir.canonicalize()?;
        if root.starts_with(dir) || files.script.starts_with(&resolved) {
            anyhow::ensure!(
                managed_world(id, custom)
                    && files.landscape
                    && files.script == managed_folder(&resolved, id).join("init.lua"),
                "unknown catalog world"
            );
            imported = true;
        }
    }
    // A personal world's manifest is required; an official or configured one
    // is optional. Either may choose the entry this load runs.
    let manifest = match id.base() {
        World::Custom(name) if imported => Some(check_manifest(name, &root.canonicalize()?)?),
        _ => folder_manifest(id.path(), root)?,
    };
    let script = entry_script(id, root, &files.script, manifest.as_ref())?;
    let settings = manifest.map(|manifest| manifest.settings).unwrap_or_default();
    let device = &Device { settings: settings.resolve(&device.settings), ..device.clone() };
    let world = if imported || device.mobile {
        Runtime::from_imported_source(&read_imported_script(&script)?, device, root)?
    } else {
        let source = std::fs::read_to_string(&script)
            .map_err(|error| anyhow::anyhow!("failed to read {}: {error}", script.display()))?;
        Runtime::from_trusted_folder(&source, device, root)?
    };
    let (view, baked, post) = folder_config(&world)?;
    let authored = world.config().and_then(|config| {
        authored_scene(id, serde::Deserialize::deserialize(config).ok()?)
    });
    Ok(FolderAssets {
        terrain: terrain_config(&world, root, id.path())?,
        view,
        authored,
        world,
        settings,
        landscape: files.landscape,
        baked_lighting: baked,
        post,
    })
}

/// The catalog world the managed download folder may hold: Bistro alone.
/// Every other world there is a custom import.
fn catalog_world(id: &str) -> Option<World> {
    (id == World::Bistro.path()).then_some(World::Bistro)
}

/// Whether a world draws snow: only a folder world that brings its own
/// `snow-sprites.bin`.
fn snowy(folder: Option<&std::path::Path>) -> bool {
    folder.is_some_and(|folder| folder.join("snow-sprites.bin").is_file())
}

/// Checks a staged download or zip import before it replaces the installed
/// copy. Initialize the bounded script in the same sandbox used for playback.
pub(crate) fn validate_import(id: &str, folder: &std::path::Path) -> std::io::Result<()> {
    validate_import_with(id, folder, managed_custom)
}

/// `validate_import` with `custom` naming the custom IDs it accepts.
fn validate_import_with(id: &str, folder: &std::path::Path, custom: fn(&str) -> bool) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let invalid = |error: anyhow::Error| Error::new(ErrorKind::InvalidData, format!("{error:#}"));
    let world = catalog_world(id);
    if world.is_none() && !managed_custom_id(id, custom) {
        return Err(Error::new(ErrorKind::InvalidInput, format!("unknown catalog world: {id}")));
    }
    if !std::fs::metadata(folder)?.is_dir() {
        return Err(Error::new(ErrorKind::InvalidData, "world path is not a folder"));
    }
    let manifest = match world {
        None => Some(check_manifest(id, folder)?),
        Some(_) => folder_manifest(id, folder).map_err(invalid)?,
    };
    let script = require_world_file(folder, "init.lua").map_err(invalid)?;
    let source = read_imported_script(&script).map_err(invalid)?;
    let mesh = require_world_file(folder, &format!("{id}.mesh")).map_err(invalid)?;
    let mut magic = [0; 4];
    std::fs::File::open(mesh)?.read_exact(&mut magic)?;
    if &magic != b"GFT1" {
        let error = format!("{id}.mesh is not a GFT1 landscape");
        return Err(Error::new(ErrorKind::InvalidData, error));
    }
    if folder.join("snow-sprites.bin").try_exists()? {
        snow_atlas(folder).map_err(invalid)?;
    }
    let settings = manifest.as_ref().map(|manifest| manifest.settings.resolve(&Values::new())).unwrap_or_default();
    validate_entry(&source, folder, id, &settings).map_err(invalid)?;
    // Every preset's entry, as a later load would run it.
    for preset in manifest.iter().flat_map(|manifest| &manifest.presets) {
        if preset.entry == "init.lua" {
            continue;
        }
        let check = || -> anyhow::Result<()> {
            anyhow::ensure!(safe_entry(&preset.entry), "unsafe preset entry {:?}", preset.entry);
            let source = read_imported_script(&require_world_file(folder, &preset.entry)?)?;
            validate_entry(&source, folder, id, &settings)
        };
        check().map_err(|error| invalid(error.context(format!("preset {:?}", preset.id))))?;
    }
    Ok(())
}

/// One entry script, initialized in the import sandbox: its camera,
/// lighting and terrain must be valid.
fn validate_entry(source: &str, folder: &std::path::Path, id: &str, settings: &Values) -> anyhow::Result<()> {
    let device = Device { settings: settings.clone(), ..device_profile() };
    let runtime = Runtime::from_imported_source(source, &device, folder)?;
    folder_config(&runtime)?;
    terrain_config(&runtime, folder, id)?;
    Ok(())
}

fn installed_at(id: World, root: &std::path::Path) -> bool {
    if matches!(id.base(), World::Custom(_)) {
        root.join("init.lua").is_file()
    } else {
        data_world_at(id, root)
    }
}

/// A personal landscape may set the entire camera in Lua.
fn data_world_at(id: World, root: &std::path::Path) -> bool {
    root.join("init.lua").is_file()
        && root.join(format!("{}.mesh", id.path())).is_file()
}

pub(super) fn installed(id: World) -> bool {
    if download(id).is_some() {
        return true;
    }
    static BISTRO: OnceLock<bool> = OnceLock::new();
    let slot = match id {
        World::Bistro => &BISTRO,
        _ => return false,
    };
    *slot.get_or_init(|| {
        let name = id.path();
        asset(&format!("{name}/init.lua")).is_ok()
            && asset(&format!("{name}/{name}.mesh")).is_ok()
    })
}

#[cfg(test)]
fn script(id: World, v: View) -> String {
    let [x, y, z] = v.eye;
    let [tx, ty, tz] = v.target;
    format!(
        r#"
local eye = {{ {x}, {y}, {z} }}
local target = {{ {tx}, {ty}, {tz} }}
function update(frame, scene)
    scene:load("landscape", "{}.mesh")
    local t = 1 - frame.flight
    local position = {{}}
    for i = 1, 3 do
        position[i] = eye[i] + (eye[i] - target[i]) * 0.12 * t * t
    end
    scene:camera({{eye = position, target = target, fov_y = {} }})
end
"#,
        id.path(),
        v.fov_y
    )
}

fn snow_atlas(folder: &std::path::Path) -> anyhow::Result<SnowAtlas> {
    let file = std::fs::File::open(require_world_file(folder, "snow-sprites.bin")?)?;
    Ok(SnowAtlas::decode_reader(file)?)
}

/// Retained snow atlas owned by [`Preview`] so GPU resets, device
/// replacements, format changes, and mobile tab switches re-upload the single
/// decoded `Arc<SnowAtlas>` without re-reading disk or duplicating memory.
#[derive(Default)]
enum SnowAtlasCache {
    #[default]
    Pending,
    Loaded(Arc<SnowAtlas>),
    Unavailable,
}

impl SnowAtlasCache {
    fn needs_load(&self) -> bool {
        matches!(self, Self::Pending)
    }

    fn record(&mut self, result: Result<Arc<SnowAtlas>, String>) {
        match result {
            Ok(atlas) => *self = Self::Loaded(atlas),
            Err(error) => {
                eprintln!("snow atlas unavailable: {error}");
                *self = Self::Unavailable;
            }
        }
    }

    fn as_loaded(&self) -> Option<&SnowAtlas> {
        match self {
            Self::Loaded(atlas) => Some(atlas),
            Self::Pending | Self::Unavailable => None,
        }
    }
}

/// Monotonic weather animation clock surviving GPU resets/resizes and clamping
/// per-frame `dt <= 0.1 s` so snow does not jump after idle.
#[derive(Default)]
struct WeatherClock {
    paused: bool,
    pointer: Option<Instant>,
    elapsed: f32,
    last: Option<Instant>,
}

impl WeatherClock {
    fn update_activity(&mut self, animate: bool, focused: bool, flying: bool, keep_awake: bool, now: Instant) {
        let age = self.pointer.map(|at| now.saturating_duration_since(at));
        self.set_awake(animate && graffitty_world_core::weather::weather_awake(focused || keep_awake, flying, age));
    }

    fn set_awake(&mut self, awake: bool) {
        if !awake {
            self.last = None;
        }
        self.paused = !awake;
    }

    fn advance(&mut self, now: Instant) -> f32 {
        // Movie frames use their exact timestamp. Ignore warm-up, repeated
        // draws at frame zero and time spent reading pixels back from the GPU.
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if let Some((_, elapsed)) = crate::session_transition::bench::SIM_NOW.get() {
            return elapsed.as_secs_f32();
        }
        if self.paused {
            return self.elapsed;
        }
        if let Some(prev) = self.last {
            self.elapsed += now.duration_since(prev).as_secs_f32().min(0.1);
        }
        self.last = Some(now);
        self.elapsed
    }
}

// Weather uses vertical field of view. A held texture may have the previous
// resolution and a streamed world enlarges its image for camera movement.
fn weather_scale(texture_height: u32, displayed_height: f32) -> f32 {
    texture_height as f32 / displayed_height.max(1.)
}

/// When the scenery uses `motion_render_scale` (`TerminalWorld._update_scenery_scale`).
/// One camera nudge per keystroke keeps the resting scale. Sustained motion keeps
/// the motion scale through 200 ms pauses. Reads `frame_instant`, so the world
/// flight bench steps it on its simulated clock.
#[derive(Default)]
struct SceneryClock {
    motion: graffitty_world_core::scenery_motion::SceneryMotion,
    epoch: Option<Instant>,
    wake: Option<gpui::Task<()>>,
}

impl SceneryClock {
    /// Seconds since this clock's first frame. Earlier instants are negative,
    /// so a simulated clock that starts before the epoch still orders frames.
    fn seconds(&mut self, now: Instant) -> f64 {
        let epoch = *self.epoch.get_or_insert(now);
        match now.checked_duration_since(epoch) {
            Some(after) => after.as_secs_f64(),
            None => -epoch.duration_since(now).as_secs_f64(),
        }
    }

    /// Advance one rendered frame; whether this frame uses the motion scale.
    fn step(&mut self, camera_moved: bool, now: Instant) -> bool {
        let seconds = self.seconds(now);
        let reduced = self.motion.step(camera_moved, seconds);
        if camera_moved || !reduced {
            // Dropping the task cancels the previous deadline.
            self.wake = None;
        }
        reduced
    }

    fn restore_at(&self, rendered: f32, still: f32) -> Option<Instant> {
        if rendered >= still {
            return None;
        }
        let end = self.motion.hold_until()?;
        let offset = std::time::Duration::from_secs_f64(end.abs());
        let epoch = self.epoch?;
        Some(if end < 0. { epoch - offset } else { epoch + offset })
    }

    #[cfg(test)]
    fn holding(&mut self, now: Instant) -> bool {
        let seconds = self.seconds(now);
        self.motion.holding(seconds)
    }
}

/// Resolves the external-world lens matching text DoF.
///
/// Uses `resolved` directly when `flat_lens` already carries a positive blur
/// radius; otherwise computes the equivalent thin-lens blur radius from camera
/// DoF settings while stationary, and suppresses aperture blur when `camera.dof`
/// is disabled or during active transitions.
pub(super) fn scenery_lens(
    resolved: super::flat_world::ResolvedLens,
    dof_allowed: bool,
    dof_weight: f32,
    dof_blur_amount: Option<f64>,
    zoom: f32,
    typing_weight: f32,
    moving: bool,
) -> super::flat_world::ResolvedLens {
    if !dof_allowed {
        return super::flat_world::ResolvedLens {
            blur_radius: 0.,
            ..resolved
        };
    }
    if resolved.blur_radius.is_finite() && resolved.blur_radius > 0. {
        return resolved;
    }
    let amount = dof_blur_amount.unwrap_or(0.125).clamp(0., 10.) as f32;
    let weight = if dof_weight.is_finite() { dof_weight.clamp(0., 1.) } else { 0. };
    let typing = if typing_weight.is_finite() { typing_weight.clamp(0., 1.) } else { 0. };
    let zoom = if zoom.is_finite() { zoom.max(1.) } else { 1. };
    let blur_radius = if moving { 0. } else { amount * 64. * zoom * typing * weight };
    super::flat_world::ResolvedLens {
        blur_radius,
        ..resolved
    }
}

/// Streamed mobile devices alias `target == output` when post-processing is
/// absent and retire each batch before a depth pass could run, so terrain DoF
/// stays limited to retained/desktop renderers.
fn allows_backdrop_dof(materials: Materials, backdrop_dof: bool) -> bool {
    backdrop_dof && materials != Materials::Streamed
}

/// Resolves terrain depth-of-field parameters sharing `weather_lens_for_pose`'s
/// focal plane and blur strength, disabled when `backdrop_dof` is off or while
/// the camera is travelling between authored spaces.
fn dof_params_for_pose(
    pose: Option<CameraPose>,
    near: f32,
    far: f32,
    lens: super::flat_world::ResolvedLens,
    render_scale: f32,
    backdrop_dof: bool,
    travelling: bool,
) -> DofParams {
    if !backdrop_dof || travelling {
        return DofParams::default();
    }
    let Some((focus_distance, blur_radius)) = weather_lens_for_pose(pose, lens) else {
        return DofParams::default();
    };
    let scale = if render_scale.is_finite() && render_scale > 0. { render_scale } else { 1. };
    let scaled_blur = blur_radius * scale;
    if scaled_blur <= 0. {
        return DofParams::default();
    }
    DofParams {
        enabled: true,
        focus_distance,
        blur_radius: scaled_blur,
        near,
        far,
    }
}

/// Resolves snow thin-lens `(focus_distance, blur_radius)` in world metres.
/// Flat 3D's `ResolvedLens::default()` carries unit sheet depth (`1.0`),
/// which would cull most of a world-scale snow volume; the focal plane sits
/// at the world distance from `pose.eye` to `pose.target`.
fn weather_lens_for_pose(
    pose: Option<CameraPose>,
    lens: super::flat_world::ResolvedLens,
) -> Option<(f32, f32)> {
    let pose = pose?;
    let dist = Vec3::from_array(pose.target).distance(Vec3::from_array(pose.eye));
    if !dist.is_finite() || dist <= 0.05 {
        return None;
    }
    let blur = if lens.blur_radius.is_finite() && lens.blur_radius > 0. {
        lens.blur_radius
    } else {
        0.
    };
    Some((dist, blur))
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Materials {
    #[default]
    Desktop,
    Retained(u64),
    Streamed,
}

impl Materials {
    fn for_device() -> Self {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            // sysconf returns -1 when the device cannot report memory.
            let bytes = unsafe {
                let pages = libc::sysconf(libc::_SC_PHYS_PAGES).max(0) as u64;
                let size = libc::sysconf(libc::_SC_PAGESIZE).max(0) as u64;
                pages.saturating_mul(size)
            };
            Self::mobile(bytes)
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            #[cfg(feature = "terminal-bench")]
            if let Ok(mib) = std::env::var("GRAFFITTY_TEST_WORLD_MEMORY_MIB") {
                return Self::mobile(mib.parse::<u64>().unwrap().saturating_mul(1 << 20));
            }
            Self::Desktop
        }
    }

    #[cfg(any(test, feature = "terminal-bench", target_os = "android", target_os = "ios"))]
    fn mobile(bytes: u64) -> Self {
        match graffitty_world_core::landscape::mobile_material_budget(bytes) {
            0 => Self::Streamed,
            limit => Self::Retained(limit),
        }
    }
}

/// Maximum material texture edge for `materials` and `terrain`, clamped to the
/// GPU's `max_texture_dimension_2d` when narrower than [`landscape::MAX_MATERIAL_DIMENSION`].
fn material_texture_side(
    materials: Materials,
    terrain: &Terrain,
    max_texture_dimension_2d: Option<u32>,
) -> Option<u32> {
    let side = match materials {
        Materials::Desktop => terrain.texture_size,
        Materials::Retained(_) | Materials::Streamed => Some(
            terrain
                .mobile_texture_size
                .or(terrain.texture_size)
                .unwrap_or(512)
                .min(512),
        ),
    };
    match (side, max_texture_dimension_2d) {
        (Some(side), Some(limit)) => Some(side.min(limit.max(1))),
        // Keep `None` when the device already accepts `MAX_MATERIAL_DIMENSION`
        // so desktop quality and existing texture cache keys stay unchanged.
        (None, Some(limit)) if limit < landscape::MAX_MATERIAL_DIMENSION => Some(limit.max(1)),
        (side, _) => side,
    }
}

enum Completion {
    Snow(Result<Arc<SnowAtlas>, String>),
    Batch(Option<Arc<str>>, Part, u64),
    OverBudget,
    /// The stream's result and, on failure, the zone mesh it was reading
    /// (`None`: the base mesh).
    Finished(anyhow::Result<()>, Option<Arc<str>>),
}

/// How a finished terrain stream settles its zones.
#[derive(Debug, PartialEq, Eq)]
enum ZoneSettle {
    /// The base mesh failed: the world stops.
    Fail,
    /// An optional detail upgrade failed: free the staged parts, keep the
    /// resident detail and skip the broken mesh from now on.
    Discard,
    /// Swap the staged detail in for the new `resident` set.
    Publish,
    /// Nothing changed.
    Keep,
}

/// `failure`: `Err(zone)` when the stream failed while reading `zone`
/// (`None`: the base mesh). Only a zone-only stream (`base == false`) on
/// retained or desktop materials may fail without stopping the world.
fn settle_zone_stream(
    base: bool,
    streamed: bool,
    failure: Result<(), Option<&str>>,
    resident: &mut Vec<String>,
    loading: &mut Vec<String>,
    broken: &mut Vec<String>,
) -> ZoneSettle {
    match failure {
        Err(Some(zone)) if !base && !streamed => {
            if !broken.iter().any(|b| b == zone) {
                broken.push(zone.to_owned());
            }
            loading.clear();
            ZoneSettle::Discard
        }
        Err(_) => {
            loading.clear();
            ZoneSettle::Fail
        }
        Ok(()) if !streamed && loading != resident => {
            *resident = std::mem::take(loading);
            ZoneSettle::Publish
        }
        Ok(()) => {
            loading.clear();
            ZoneSettle::Keep
        }
    }
}

/// The eye's zone selection. A zone whose chosen detail failed to load
/// stays at its resident level, or shows no detail, so a broken file is
/// read once per renderer, not once per frame.
///
/// `view`: the view that draws the selection, when the caller selects again
/// after every change (or the view is fixed). It lets bounded zones wait
/// until they can be seen. `None` selects by distance alone.
fn usable_zones(
    terrain: &Terrain,
    eye: [f32; 3],
    resident: &[String],
    broken: &[String],
    view: Option<&Visibility>,
) -> Vec<String> {
    let names = match view {
        Some(view) => terrain.select_visible(eye, resident, view),
        None => terrain.select(eye, resident),
    };
    if broken.is_empty() {
        return names;
    }
    names
        .into_iter()
        .filter_map(|name| {
            if !broken.contains(&name) {
                return Some(name);
            }
            let zone = terrain.zones.iter().find(|z| z.lod.iter().any(|l| l.mesh == name))?;
            zone.lod.iter().map(|l| &l.mesh).find(|m| resident.contains(*m) && !broken.contains(*m)).cloned()
        })
        .collect()
}

/// Settles the Lua landscape request when the finished stream carried the
/// base mesh, its only asset. Returns whether it did (`stream_base`).
fn settle_landscape_request(stream_base: &mut bool, request: &mut Option<Request>, world: &mut Runtime, ok: bool) -> bool {
    let base = std::mem::take(stream_base);
    if base && let Some(request) = request.take() {
        world.complete_stream(request, ok);
    }
    base
}


/// Duration of the smooth crossfade from the cached previous background to a
/// completed incremental mobile destination stream.
const MOBILE_BLEND_SECONDS: f32 = 0.30;

const SCENERY_WGSL: &str = r#"
struct BlendUniforms {
    blend: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: BlendUniforms;
@group(0) @binding(1) var from_tex: texture_2d<f32>;
@group(0) @binding(2) var to_tex: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn layer_vertex(@builtin(vertex_index) corner: u32) -> VertexOut {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    var out: VertexOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn layer_ink(in: VertexOut) -> @location(0) vec4<f32> {
    let from_color = textureSampleLevel(from_tex, linear_sampler, in.uv, 0.0);
    if (u.blend.x == 0.0) { return from_color; }
    let to_color = textureSampleLevel(to_tex, linear_sampler, in.uv, 0.0);
    return mix(from_color, to_color, clamp(u.blend.x, 0.0, 1.0));
}
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
struct MobileBlendStep {
    blend: f32,
    show_from_only: bool,
    finished: bool,
}

/// Bounded crossfade clock for mobile space switches. Holds the cached
/// previous frame (`blend == 0`) while the incremental destination stream runs,
/// then smoothsteps `0 -> 1` over [`MOBILE_BLEND_SECONDS`] once complete.
#[derive(Clone, Copy, Debug, Default)]
struct MobileBlendClock {
    started_at: Option<Instant>,
    blend: f32,
}

impl MobileBlendClock {
    fn step(&mut self, dest_ready: bool, now: Instant) -> MobileBlendStep {
        if !dest_ready {
            self.started_at = None;
            self.blend = 0.;
            return MobileBlendStep {
                blend: 0.,
                show_from_only: true,
                finished: false,
            };
        }
        let start = *self.started_at.get_or_insert(now);
        let u = (now.saturating_duration_since(start).as_secs_f32() / MOBILE_BLEND_SECONDS)
            .clamp(0., 1.);
        let blend = u * u * (3. - 2. * u);
        self.blend = blend;
        MobileBlendStep {
            blend,
            show_from_only: false,
            finished: u >= 1.,
        }
    }
}

fn lerp_camera_pose(from: Option<CameraPose>, to: Option<CameraPose>, t: f32) -> Option<CameraPose> {
    let t = t.clamp(0., 1.);
    match (from, to) {
        (Some(a), Some(b)) => {
            let lerp3 = |u: [f32; 3], v: [f32; 3]| {
                [
                    u[0] + (v[0] - u[0]) * t,
                    u[1] + (v[1] - u[1]) * t,
                    u[2] + (v[2] - u[2]) * t,
                ]
            };
            let fov_y = match (a.fov_y, b.fov_y) {
                (Some(fa), Some(fb)) => Some(fa + (fb - fa) * t),
                (fa, fb) => fb.or(fa),
            };
            Some(CameraPose {
                eye: lerp3(a.eye, b.eye),
                target: lerp3(a.target, b.target),
                fov_y,
                roll: a.roll + (b.roll - a.roll) * t,
            })
        }
        (a, b) => {
            if t >= 0.5 {
                b.or(a)
            } else {
                a.or(b)
            }
        }
    }
}

struct SceneryPass {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
}

impl SceneryPass {
    fn prepare<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> &'a Self {
        if slot.as_ref().is_some_and(|p| p.device != *device || p.format != format) {
            *slot = None;
        }
        slot.get_or_insert_with(|| Self::new(device, format))
    }

    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let label = "World scenery composite";
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(SCENERY_WGSL.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("layer_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("layer_ink"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some(label),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            device: device.clone(),
            format,
            pipeline,
            layout,
            sampler,
            uniform,
        }
    }

    fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        from: &wgpu::Texture,
        to: &wgpu::Texture,
        target: &wgpu::Texture,
        blend: f32,
    ) {
        let mut bytes = [0u8; 16];
        bytes[..4].copy_from_slice(&blend.clamp(0., 1.).to_ne_bytes());
        queue.write_buffer(&self.uniform, 0, &bytes);
        let from_view = from.create_view(&Default::default());
        let to_view = to.create_view(&Default::default());
        let target_view = target.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("World scenery composite"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&from_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&to_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("World scenery composite"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("World scenery composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..4, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}

/// Bounded per-switch mobile transition state. Holds at most one cached
/// previous resolved background texture while the destination streams, plus at
/// most one reusable composite texture during the final crossfade.
struct MobileTransition {
    device: wgpu::Device,
    from_texture: Rc<wgpu::Texture>,
    from_layer: gpui::LayerTexture,
    from_pose: Option<CameraPose>,
    composite: Option<(Rc<wgpu::Texture>, gpui::LayerTexture)>,
    composited: bool,
    last_pose: Option<CameraPose>,
    clock: MobileBlendClock,
    // A retained frame already follows the camera. Apply the streamed
    // image's overscan only as the replacement takes over.
    from_overscan: f32,
}

impl MobileTransition {
    fn overscan(&self) -> f32 {
        self.from_overscan + (1. - self.from_overscan) * self.clock.blend
    }
}

struct Gpu {
    device: wgpu::Device,
    /// Raw scenery rendered by `Landscape`; kept untouched across progressive
    /// `LoadOp::Load` batches so post-processing never compounds.
    target: Option<Rc<wgpu::Texture>>,
    /// Post-processed scenery presented to GPUI (and copied under weather).
    output: Rc<wgpu::Texture>,
    post: Option<LandscapePost>,
    last_post: Option<LandscapePostParams>,
    last_dof: DofParams,
    renderer: Option<Landscape>,
    layer: gpui::LayerTexture,
    painted: bool,
    camera: Option<CameraPose>,
}

// A landing sample may be replaced before paint. Compare with the last draw.
fn retained_redraw(
    materials: Materials,
    painted: bool,
    invalidated: bool,
    drawn: Option<CameraPose>,
    pose: CameraPose,
) -> bool {
    materials != Materials::Streamed && painted && (invalidated || drawn != Some(pose))
}

// Weather also draws over held images while the scene renderer is absent.
struct WeatherGpu {
    device: wgpu::Device,
    weather: Weather,
    output: Rc<wgpu::Texture>,
    snow_uploaded: bool,
}

impl WeatherGpu {
    fn prepare<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: [u32; 2],
    ) -> &'a mut Self {
        if slot.as_ref().is_some_and(|gpu| gpu.device != *device || gpu.output.format() != format) {
            *slot = None;
        }
        let output = || {
            let usage = wgpu::TextureUsages::COPY_DST;
            #[cfg(test)]
            let usage = usage | wgpu::TextureUsages::COPY_SRC;
            texture(device, format, size, usage)
        };
        let gpu = slot.get_or_insert_with(|| Self {
            device: device.clone(),
            weather: Weather::new(device, format),
            output: output(),
            snow_uploaded: false,
        });
        if [gpu.output.width(), gpu.output.height()] != size {
            gpu.output = output();
        }
        gpu
    }
}

fn load_prop(root: &std::path::Path, asset: &str) -> anyhow::Result<Mesh> {
    anyhow::ensure!(asset.ends_with(".glb"), "Expected a GLB prop, got {asset}");
    let file = std::fs::File::open(require_world_file(root, asset)?)?;
    let mut bytes = Vec::new();
    file.take(mesh::MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    mesh::decode(&bytes).map_err(anyhow::Error::msg)
}

struct PropGpu {
    device: wgpu::Device,
    output: Rc<wgpu::Texture>,
    renderer: Renderer,
}

impl PropGpu {
    fn prepare<'a>(
        slot: &'a mut Option<Self>,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: [u32; 2],
    ) -> &'a mut Self {
        if slot.as_ref().is_some_and(|gpu| {
            gpu.device != *device || gpu.output.format() != format
        }) {
            *slot = None;
        }
        let gpu = slot.get_or_insert_with(|| Self {
            device: device.clone(),
            output: texture(device, format, size, wgpu::TextureUsages::COPY_SRC),
            renderer: Renderer::new(device, format),
        });
        if [gpu.output.width(), gpu.output.height()] != size {
            gpu.output = texture(device, format, size, wgpu::TextureUsages::COPY_SRC);
        }
        gpu
    }
}

#[derive(Default)]
struct Props {
    gpu: Option<PropGpu>,
    pending: Option<mpsc::Receiver<(Request, Result<Mesh, String>)>>,
}

impl Props {
    fn paint(
        &mut self,
        world: &mut Runtime,
        root: &std::path::Path,
        view: View,
        commands: &LayerCommands,
        size: [u32; 2],
        cx: &App,
    ) -> anyhow::Result<gpui::LayerTexture> {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((request, result)) => {
                    self.pending = None;
                    world.complete(request, result)?;
                }
                Err(mpsc::TryRecvError::Empty) => (),
                Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("world prop loader stopped"),
            }
        }
        if self.pending.is_none()
            && let Some(request) = world.request()
        {
            let (tx, rx) = mpsc::sync_channel(1);
            self.pending = Some(rx);
            let root = root.to_owned();
            cx.background_executor()
                .spawn(async move {
                    let result = load_prop(&root, &request.asset)
                        .map_err(|error| format!("{}: {error}", request.asset));
                    let _ = tx.send((request, result));
                })
                .detach();
        }
        let device = commands.device();
        let gpu = PropGpu::prepare(&mut self.gpu, device, commands.target_format, size);
        gpu.renderer.pose = Some(world.camera().unwrap_or_else(|| view.pose()));
        gpu.renderer.camera = Some(Camera {
            eye: view.eye,
            fov_y: view.fov_y,
            near: view.near,
            far: view.far,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        gpu.renderer.draw(
            device,
            &mut encoder,
            &gpu.output,
            world.scene(),
            world.meshes(),
        );
        commands.queue().submit([encoder.finish()]);
        Ok(commands.shared_layer(gpu.output.clone()))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FollowMotion {
    Session(Instant),
    Fit(Instant),
    Tab(usize),
}

/// The world camera following the pane camera (`world_follow`), sampled in
/// render once per frame (`Preview::sample_camera`) and drawn by paint.
#[derive(Default)]
struct CameraFollow {
    materials: Materials,
    /// The dock insets the world refers to (`Desktop::world_views`).
    hold: super::framing::WorldHold,
    blend: FollowBlend<FollowMotion>,
    dolly: SwitchDolly,
    epoch: Option<Instant>,
    /// This frame's follow: deliberate view, fit and Push/Pull dolly.
    follow: Follow,
    /// Saved destination view, independent of the camera between sessions.
    landing: Option<Follow>,
    /// The follow last drawn with retained materials.
    drawn: Option<Follow>,
    /// This frame's travel sample `(frame, focus distance)`, advanced once.
    sample: Option<(Frame, f32)>,
    /// The canvas painted last, in window pixels.
    bounds: Option<[f32; 4]>,
    /// The follow changed this frame or the dolly is still moving.
    moving: bool,
    /// The travel moved into this frame (its landing frame included).
    travelled: bool,
}

impl CameraFollow {
    /// The next tab already owns navigation while its panes bind. Follow the
    /// visible Push/Pull layers from phase zero, including that first wait.
    fn fitted_view(
        &mut self,
        target: Follow,
        fit: Option<(Instant, f32)>,
        switch: Option<(usize, f32, f32)>,
    ) -> Follow {
        let motion = switch
            .map(|(id, t, _)| (FollowMotion::Tab(id), crate::tab_transition::smooth(t)))
            .or_else(|| fit.map(|(at, weight)| (FollowMotion::Fit(at), weight)));
        if switch.is_some() {
            self.blend.sample_about(motion, target, self.canvas().2)
        } else {
            self.blend.sample(motion, target)
        }
    }

    fn session_view(&mut self, target: Follow, request: Instant, weight: f32) -> Follow {
        self.blend.sample_about(Some((FollowMotion::Session(request), weight)), target, self.canvas().2)
    }

    /// The canvas this frame's follow is measured in: `(width, height, centre)`.
    fn canvas(&self) -> (f32, f32, Vec2) {
        let [x, y, w, h] = self.bounds.unwrap_or([0., 0., 1., 1.]);
        (w.max(1.), h.max(1.), Vec2::new(x + w * 0.5, y + h * 0.5))
    }

    /// Streamed worlds move their whole image instead (`world_follow::image_rect`).
    fn reach(&self) -> world_follow::Reach {
        if self.materials == Materials::Streamed {
            world_follow::IMAGE_REACH
        } else {
            world_follow::REACH
        }
    }

    /// `frame` (a square authored frustum, keep-width) moved by this frame's
    /// follow, and how far in front of it the followed wall now stands.
    fn wall(&self, frame: Frame, distance: f32) -> super::session_transition::WorldWall {
        let (width, height, centre) = self.canvas();
        // Travel::apply: the horizontal field is kept, the vertical follows the aspect.
        let tan_half_y = frame.rect[2] * 0.5 * height / width;
        let rotation = frame.transform.rotation;
        let mut transform = frame.transform;
        transform.translation = world_follow::follow_eye(
            transform.translation,
            rotation * Vec3::NEG_Z,
            rotation * Vec3::Y,
            distance,
            tan_half_y,
            height,
            centre,
            self.follow,
            self.reach(),
        );
        super::session_transition::WorldWall {
            frame: Frame { transform, rect: frame.rect },
            distance: distance / world_follow::bounded_zoom(self.follow.zoom, self.reach()),
            // Where this canvas draws the world (window logical pixels).
            area: self.bounds.unwrap_or([0., 0., width, height]),
        }
    }

    /// Only the streamed fallback moves a fixed image with limited overscan.
    fn terminal_wall(&self, frame: Frame, distance: f32, view: Follow) -> super::session_transition::WorldWall {
        if self.materials == Materials::Streamed {
            return self.wall(frame, distance);
        }
        let area = self.bounds.unwrap_or([0., 0., 1., 1.]);
        let (frame, distance) = world_follow::terminal_camera(frame, distance, area, view);
        super::session_transition::WorldWall { frame, distance, area }
    }

    /// `pose` (as the renderer reads it) moved by this frame's follow: eye
    /// and target translate together, so direction, roll and field stay.
    fn pose(&self, mut pose: CameraPose, distance: f32) -> CameraPose {
        let (_, height, centre) = self.canvas();
        let eye = Vec3::from_array(pose.eye);
        let target = Vec3::from_array(pose.target);
        let forward = (target - eye).normalize_or(Vec3::NEG_Z);
        let base = if forward.dot(Vec3::Y).abs() > 0.999 { Vec3::NEG_Z } else { Vec3::Y };
        let up = Quat::from_axis_angle(forward, pose.roll) * base;
        let tan_half_y = (pose.fov_y.unwrap_or(AUTO_FOV_Y) * 0.5).tan();
        let moved = world_follow::follow_eye(
            eye, forward, up, distance, tan_half_y, height, centre, self.follow, world_follow::REACH,
        ) - eye;
        pose.eye = (eye + moved).to_array();
        pose.target = (target + moved).to_array();
        pose
    }
}

#[cfg(test)]
mod follow_tests {
    use super::*;

    fn pose_at(frame: Frame, distance: f32, aspect: f32) -> CameraPose {
        let mut pose = CameraPose { eye: [0.; 3], target: [0., 0., -1.], roll: 0., fov_y: None };
        Travel::apply(frame, distance, &mut pose, aspect);
        pose
    }

    fn authored() -> AuthoredView {
        AuthoredView { eye: [-14.12, 2.62, -7.16], target: [-10.0, 3.1, -4.0], fov_x: 65f32.to_radians(), near: 0.05, far: 500. }
    }

    fn following(bounds: [f32; 4], follow: Follow) -> CameraFollow {
        CameraFollow { bounds: Some(bounds), follow, ..Default::default() }
    }

    #[test]
    fn at_rest_the_world_keeps_its_pose_and_wall() {
        let view = authored();
        let camera = following([0., 0., 1600., 900.], Follow::REST);
        let pose = pose_at(view.frame(), view.focus_distance(), 16. / 9.);
        let kept = camera.pose(pose, view.focus_distance());
        for i in 0..3 {
            assert!((kept.eye[i] - pose.eye[i]).abs() < 1e-5 && (kept.target[i] - pose.target[i]).abs() < 1e-5);
        }
        let wall = camera.wall(view.frame(), view.focus_distance());
        assert!((wall.frame.transform.translation - Vec3::from(view.eye)).length() < 1e-5);
        assert_eq!(wall.distance, view.focus_distance());
    }

    /// A pure camera move: direction, roll and field of view stay; zooming
    /// out pulls the eye back along the view.
    #[test]
    fn the_follow_translates_eye_and_target_together() {
        let view = authored();
        let camera = following([0., 0., 1600., 900.], Follow { zoom: 0.5, offset: Vec2::new(400., 225.) });
        let mut pose = pose_at(view.frame(), view.focus_distance(), 16. / 9.);
        pose.roll = 0.3;
        let moved = camera.pose(pose, view.focus_distance());
        let (eye, target) = (Vec3::from(pose.eye), Vec3::from(pose.target));
        let (eye2, target2) = (Vec3::from(moved.eye), Vec3::from(moved.target));
        assert!(((target2 - eye2) - (target - eye)).length() < 1e-4);
        assert_eq!((moved.roll, moved.fov_y), (pose.roll, pose.fov_y));
        assert!((eye2 - eye).dot(target - eye) < 0., "zooming out pulls back");
    }

    /// Paint and the scenery camera agree on tall and wide canvases:
    /// the keep-width field (Travel::apply) gives one camera either way.
    #[test]
    fn retained_phone_pinch_keeps_the_visible_wall_with_the_terminal() {
        let view = authored();
        let d = view.focus_distance();
        let bounds = [0., 40., 390., 844.];
        for zoom in [1., 0.5, 0.25, 0.1, 0.05] {
            let follow = Follow::REST.dolly(zoom, Vec2::new(110., 320.));
            let mut camera = following(bounds, follow);
            camera.materials = Materials::mobile(11 << 30);
            let pose = camera.pose(pose_at(view.frame(), d, bounds[2] / bounds[3]), d);
            let terminal = camera.terminal_wall(view.frame(), d, follow);
            assert!((terminal.distance * zoom - d).abs() < 1e-4);
            assert!(Vec3::from(pose.eye).distance(terminal.frame.transform.translation) < 1e-3);
            let far = world_follow::follow_far(d + 1., d, zoom);
            assert!((far - terminal.distance - 1.).abs() < 1e-4);
        }
    }

    #[test]
    fn paint_and_the_scenery_wall_place_one_camera_on_tall_and_wide_screens() {
        let view = authored();
        let distance = view.focus_distance();
        for bounds in [[0., 0., 390., 844.], [0., 0., 1600., 900.], [0., 40., 1170., 2492.]] {
            let follow = Follow::between((1., 0., 0.), (0.7, 120., -40.), Vec2::new(0., 40.));
            let camera = following(bounds, follow);
            let pose = camera.pose(pose_at(view.frame(), distance, bounds[2] / bounds[3]), distance);
            let wall = camera.wall(view.frame(), distance);
            let eye = Vec3::from(pose.eye);
            assert!((eye - wall.frame.transform.translation).length() < 1e-4, "{bounds:?}");
        }
    }

    #[test]
    fn applying_a_tiny_eye_and_frustum_correction_preserves_the_exact_new_pose() {
        let view = authored();
        let distance = view.focus_distance();
        let aspect = 16. / 9.;
        let mut frame = view.frame();
        let mut pose = pose_at(frame, distance, aspect);
        let previous_eye = pose.eye;
        let previous_fov = pose.fov_y;
        frame.transform.translation.x += 0.000002;
        frame.rect[2] += 0.000001;
        Travel::apply(frame, distance, &mut pose, aspect);
        assert_ne!(pose.eye, previous_eye);
        assert_ne!(pose.fov_y, previous_fov);
        assert_eq!(pose.eye, frame.transform.translation.to_array());
        let projection = Camera::view_proj_pose(pose, aspect, view.near, view.far);
        for _ in 0..3 {
            Travel::apply(frame, distance, &mut pose, aspect);
            assert_eq!(Camera::view_proj_pose(pose, aspect, view.near, view.far), projection);
        }
    }

    #[test]
    fn sub_epsilon_follow_and_pose_corrections_dirty_camera_and_unchanged_frame_skips_redraw() {
        // The retained scenery dirty gate (`drawn != Some(follow)`) and
        // `Camera::view_proj_pose`.
        let bounds = [0., 0., 1600., 900.];
        let aspect = bounds[2] / bounds[3];
        let view = authored();
        let d = view.focus_distance();
        let base_pose = pose_at(view.frame(), d, aspect);
        let mut camera = following(bounds, Follow { zoom: 1.0, offset: Vec2::new(12.0, -8.0) });
        camera.materials = Materials::Desktop;

        let needs_redraw = |cam: &CameraFollow| {
            cam.materials != Materials::Streamed && cam.drawn != Some(cam.follow)
        };
        assert!(needs_redraw(&camera), "first frame must render");
        camera.drawn = Some(camera.follow);
        let vp0 = Camera::view_proj_pose(camera.pose(base_pose, d), aspect, view.near, view.far);

        for repeat in 0..3 {
            assert!(!needs_redraw(&camera), "repeat {repeat} of an identical follow must skip redraw");
            assert_eq!(
                Camera::view_proj_pose(camera.pose(base_pose, d), aspect, view.near, view.far),
                vp0
            );
        }

        // Sub-epsilon zoom correction dirties and updates view_proj.
        camera.follow.zoom += 1e-6;
        assert!(needs_redraw(&camera), "sub-epsilon zoom correction must dirty retained camera");
        let vp_zoom = Camera::view_proj_pose(camera.pose(base_pose, d), aspect, view.near, view.far);
        assert_ne!(vp_zoom, vp0, "sub-epsilon zoom correction must change view_proj_pose");
        camera.drawn = Some(camera.follow);
        assert!(!needs_redraw(&camera));

        // Sub-epsilon offset correction never gets filtered by the dirty gate, and
        // a sub-1e-5 world-unit lateral nudge updates view_proj_pose.
        camera.follow.offset.x += 2e-6;
        assert!(needs_redraw(&camera), "sub-epsilon offset correction must dirty retained camera");
        camera.follow.offset.x += 2e-3;
        let vp_pan = Camera::view_proj_pose(camera.pose(base_pose, d), aspect, view.near, view.far);
        assert_ne!(vp_pan, vp_zoom, "sub-1e-5 world lateral nudge must change view_proj_pose");
        camera.drawn = Some(camera.follow);
        assert!(!needs_redraw(&camera));

        // Non-axis-aligned pose matching camera_apply_test: 2e-6 eye and 1e-6 fov nudges reach
        // view_proj.
        let exact_pose = CameraPose {
            eye: [0.38763258, 1.0966077, 43.84208],
            target: [0.0, 1.0, 0.0],
            fov_y: Some(0.9),
            roll: 0.19,
        };
        let m0 = Camera::view_proj_pose(exact_pose, aspect, 0.05, 500.0);
        assert_eq!(Camera::view_proj_pose(exact_pose, aspect, 0.05, 500.0), m0);
        let mut nudged_eye = exact_pose;
        nudged_eye.eye[0] += 2e-6;
        assert_ne!(Camera::view_proj_pose(nudged_eye, aspect, 0.05, 500.0), m0);
        let mut nudged_fov = exact_pose;
        nudged_fov.fov_y = Some(0.9 + 1e-6);
        assert_ne!(Camera::view_proj_pose(nudged_fov, aspect, 0.05, 500.0), m0);
    }

    /// For GPUI's `CameraFollow` + `Travel` adapter: after deep zoom-out and
    /// long horizontal pan beyond `world_follow::REACH`, a session flight to a
    /// second wall departs from the scenery camera's own bounded eye (not the
    /// terminal's eye), keeps matching orientation and lens in flight, lands
    /// both passes on the second wall's rest eye, and holds scenery during a
    /// session capture until released.
    #[test]
    fn scenery_flight_departs_from_bounded_eye_and_holds_during_session_capture() {
        let bounds = [0., 0., 1600., 900.];
        let centre = Vec2::new(800., 450.);
        let a = AuthoredView { eye: [0., 0., 10.], target: [0., 0., 0.], fov_x: 65f32.to_radians(), near: 0.05, far: 500. };
        let b = AuthoredView { eye: [30., 0., 10.], target: [30., 0., 0.], fov_x: 65f32.to_radians(), near: 0.05, far: 500. };
        let d = a.focus_distance();
        let forward = Vec3::NEG_Z;
        let a_eye = Vec3::from(a.eye);
        let b_eye = Vec3::from(b.eye);

        // Deep zoom-out past REACH.back (39 * d): terminal backs off 79 * d, scenery stays within REACH.back * d.
        let deep = Follow::REST.dolly(1. / 80., centre);
        let mut camera = following(bounds, Follow::REST);
        camera.follow = camera.fitted_view(deep, None, None);
        let scenery_deep = camera.wall(a.frame(), d);
        let terminal_deep = camera.terminal_wall(a.frame(), d, deep);
        let back = (a_eye - scenery_deep.frame.transform.translation).dot(forward);
        let term_back = (a_eye - terminal_deep.frame.transform.translation).dot(forward);
        let off_axis = (scenery_deep.frame.transform.translation - (a_eye - forward * back)).length();
        assert!(back > 0. && back < world_follow::REACH.back * d + 1e-3, "deep zoom pullback {back} stays within REACH.back");
        assert!(back < term_back - 1e-3, "scenery stops short of terminal zoom-out ({back} vs {term_back})");
        assert!(off_axis < 1e-3, "centred zoom-out stays on wall axis (off_axis={off_axis})");
        assert_eq!(scenery_deep.frame.transform.rotation, terminal_deep.frame.transform.rotation);
        assert_eq!(scenery_deep.frame.rect, terminal_deep.frame.rect);

        // Long horizontal pan on top of deep zoom-out: sideways travel stays within REACH.side.
        let panned = Follow { zoom: deep.zoom, offset: deep.offset - Vec2::new(40_000., 0.) };
        camera.follow = camera.fitted_view(panned, None, None);
        let scenery_panned = camera.wall(a.frame(), d);
        let terminal_panned = camera.terminal_wall(a.frame(), d, panned);
        let start = scenery_panned.frame.transform.translation;
        let bounded = world_follow::bounded_zoom(panned.zoom, world_follow::REACH);
        let side = (start - a_eye).dot(Vec3::X);
        let side_limit = world_follow::REACH.side * d / bounded.min(1.);
        assert!(side > 0. && side < side_limit + 1e-3, "long pan sideways travel {side} stays within {side_limit}");
        assert!(
            start.distance(terminal_panned.frame.transform.translation) > d,
            "after zoom and pan the two passes start from distinct eyes"
        );

        // Session flight from wall `a` to wall `b` departs from scenery's bounded eye and converges on `b`'s rest eye.
        let scene = AuthoredScene {
            views: vec![a, b],
            view_posts: vec![PostSetting::Inherit; 2],
            routes: Vec::new(),
            nav: None,
        };
        let t0 = Instant::now();
        let mut travel = Travel::new(a, 0, t0);
        travel.select(&scene, 1, 1.0, t0);
        assert!(travel.active());

        camera.follow = camera.session_view(Follow::REST, t0, 0.0);
        let depart = camera.wall(travel.motion.frame(), travel.focus_distance());
        assert!(
            depart.frame.transform.translation.distance(start) < 1e-3,
            "scenery flight departs from its own bounded eye, not the terminal's"
        );
        assert!(depart.frame.transform.translation.distance(terminal_panned.frame.transform.translation) > d);

        let mut mid_checked = false;
        for step in 1..=120 {
            let elapsed = (step as f64) / 60.;
            let now = t0 + std::time::Duration::from_secs_f64(elapsed);
            let weight = crate::tab_transition::smooth((elapsed as f32).clamp(0., 1.));
            camera.follow = camera.session_view(Follow::REST, t0, weight);
            if let Some(frame) = travel.advance(now) {
                if !mid_checked {
                    mid_checked = true;
                    let scenery_mid = camera.wall(frame, travel.focus_distance());
                    let terminal_mid = camera.terminal_wall(frame, travel.focus_distance(), camera.follow);
                    assert_eq!(scenery_mid.frame.transform.rotation, terminal_mid.frame.transform.rotation);
                    assert_eq!(scenery_mid.frame.rect, terminal_mid.frame.rect);
                }
            } else {
                break;
            }
        }
        assert!(mid_checked, "the flight took more than one frame");
        assert!(!travel.active(), "the flight landed");

        let landed = travel.motion.frame();
        let distance = travel.focus_distance();
        let landed_scenery = camera.wall(landed, distance);
        let landed_terminal = camera.terminal_wall(landed, distance, camera.follow);
        assert!(landed_scenery.frame.transform.translation.distance(b_eye) < 1e-3);
        assert!(landed_terminal.frame.transform.translation.distance(b_eye) < 1e-3);
        assert_eq!(landed_scenery.frame.transform.rotation, landed_terminal.frame.transform.rotation);
        assert_eq!(landed_scenery.frame.rect, landed_terminal.frame.rect);

        // Session capture hold (`weight = 0`) freezes scenery even if target follow moves 3 * d; release resumes following.
        let held_eye = landed_scenery.frame.transform.translation;
        let held_pose = camera.pose(pose_at(b.frame(), d, bounds[2] / bounds[3]), d);
        let nudged = Follow::REST.dolly(0.25, centre);
        let req2 = t0 + std::time::Duration::from_secs(2);
        camera.follow = camera.session_view(nudged, req2, 0.0);
        let during_hold = camera.wall(b.frame(), d);
        let during_hold_pose = camera.pose(pose_at(b.frame(), d, bounds[2] / bounds[3]), d);
        assert!(during_hold.frame.transform.translation.distance(held_eye) < 1e-5);
        assert!((Vec3::from(during_hold_pose.eye) - Vec3::from(held_pose.eye)).length() < 1e-5);

        camera.follow = camera.fitted_view(nudged, None, None);
        let resumed = camera.wall(b.frame(), d);
        let resumed_back = (b_eye - resumed.frame.transform.translation).dot(forward);
        assert!((resumed_back - 3. * d).abs() < 1e-3, "ending capture lets scenery follow again ({resumed_back})");
    }
}

pub(super) struct Preview {
    terrain: Terrain,
    resident_zones: Vec<String>,
    loading_zones: Vec<String>,
    base_bytes: u64,
    recheck_zones: bool,
    detail_suspended: bool,
    /// Zone meshes that failed to load into the current renderer.
    broken_zones: Vec<String>,
    /// The open stream carries the base mesh, which serves the Lua
    /// landscape request. Zone-only streams never settle it.
    stream_base: bool,
    pub(super) id: World,
    camera: CameraFollow,
    view: View,
    authored: Option<AuthoredScene>,
    slots: TabViewSlots<u64>,
    places: graffitty_world_core::slots::SessionPlaces,
    session_anchored: bool,
    travel: Option<Travel>,
    world: Runtime,
    /// What `world.json` declares.
    settings: Settings,
    props: Option<Props>,
    gpu: Option<Gpu>,
    pending_mobile_blend: Option<usize>,
    mobile_transition: Option<MobileTransition>,
    scenery_pass: Option<SceneryPass>,
    display_camera: Option<CameraPose>,
    snow: SnowAtlasCache,
    /// [`snowy`]: whether this world loads and draws snow.
    snowy: bool,
    /// The script requested baked lighting.
    baked_lighting: bool,
    /// World-level post-processing choice from `world.configure({ post = ... })`.
    post: PostSetting,
    weather_clock: WeatherClock,
    weather_gpu: Option<WeatherGpu>,
    scenery_motion: SceneryClock,
    #[cfg(feature = "terminal-bench")]
    mesh_opens: usize,
    stream: Option<mpsc::Receiver<Completion>>,
    request: Option<Request>,
    last: Option<(Instant, f32)>,
    failure: Option<String>,
    space: usize,
    folder: Option<std::path::PathBuf>,
}

impl Preview {
    pub(super) fn flat_terminal(&self) -> bool {
        self.world.config().and_then(|v| v.get("terminal")).and_then(|v| v.as_str()) == Some("2d")
    }

    fn from_folder(id: World, folder: std::path::PathBuf) -> anyhow::Result<Self> {
        Self::folder_for(id, folder, &device_profile())
    }

    fn folder_for(id: World, folder: std::path::PathBuf, device: &Device) -> anyhow::Result<Self> {
        let downloads = crate::world_downloads::directory();
        let assets = folder_on_device(id, &folder, downloads.as_deref(), managed_custom, device)?;
        let slots = TabViewSlots::new(view_count(id, assets.authored.as_ref()));
        let props = (!assets.landscape).then(Props::default);
        let world = assets.world;
        Ok(Self {
            id,
            terrain: assets.terrain,
            resident_zones: Vec::new(),
            loading_zones: Vec::new(),
            base_bytes: 0,
            recheck_zones: false,
            detail_suspended: false,
            broken_zones: Vec::new(),
            stream_base: false,
            view: assets.view,
            authored: assets.authored,
            props,
            slots,
            world,
            settings: assets.settings,
            gpu: None,
            pending_mobile_blend: None,
            mobile_transition: None,
            scenery_pass: None,
            display_camera: None,
            snow: SnowAtlasCache::Pending,
            snowy: snowy(Some(&folder)),
            baked_lighting: assets.baked_lighting,
            post: assets.post,
            weather_clock: WeatherClock::default(),
            weather_gpu: None,
            scenery_motion: SceneryClock::default(),
            #[cfg(feature = "terminal-bench")]
            mesh_opens: 0,
            stream: None,
            request: None,
            last: None,
            failure: None,
            space: 0,
            places: Default::default(),
            session_anchored: false,
            travel: None,
            camera: CameraFollow { materials: Materials::for_device(), ..Default::default() },
            folder: Some(folder),
        })
    }

    pub fn new(id: World) -> anyhow::Result<Option<Rc<RefCell<Self>>>> {
        Self::on_device(id, &device_profile())
    }

    /// `settings`: the values chosen for what the world declares.
    pub(super) fn for_window(id: World, settings: &Values, window: &gpui::Window, cx: &gpui::App) -> anyhow::Result<Option<Rc<RefCell<Self>>>> {
        let scale = window.scale_factor();
        let physical = |size: gpui::Size<gpui::Pixels>| {
            let w = (f32::from(size.width) * scale).round() as u32;
            let h = (f32::from(size.height) * scale).round() as u32;
            (w > 0 && h > 0).then_some([w, h])
        };
        let mut device = device_profile();
        device.scale = Some(scale);
        device.settings = settings.clone();
        device.viewport = physical(window.viewport_size());
        device.display = window.display(cx).and_then(|display| physical(display.bounds().size));
        Self::on_device(id, &device)
    }

    fn on_device(id: World, device: &Device) -> anyhow::Result<Option<Rc<RefCell<Self>>>> {
        if let Some(folder) = download(id) {
            let preview = Self::folder_for(id, folder, device)?;
            return Ok(Some(Rc::new(RefCell::new(preview))));
        }
        if matches!(id, World::Flat2D | World::Flat3D) {
            return Ok(None);
        }
        anyhow::ensure!(id.base() == World::Bistro, "missing personal world folder");
        // The bundled copy has no folder to read presets from: only its init.lua runs.
        anyhow::ensure!(id.preset().is_none(), "world presets need an installed world folder");
        let mut source = String::new();
        asset("bistro/init.lua")?.read_to_string(&mut source)?;
        let world = Runtime::from_embedded_source(
            &source,
            device,
            |name| {
                if name != "camera.json" { return None; }
                let mut bytes = Vec::new();
                asset(&format!("bistro/{name}")).ok()?.read_to_end(&mut bytes).ok()?;
                Some(bytes)
            },
        )?;
        let (view, baked_lighting, post) = folder_config(&world)?;
        let authored = world.config().and_then(|config| {
            authored_scene(id, serde::Deserialize::deserialize(config).ok()?)
        });
        let slots = TabViewSlots::new(authored_view_count(id));
        Ok(Some(Rc::new(RefCell::new(Self {
            id,
            view,
            authored,
            terrain: Terrain::default(),
            resident_zones: Vec::new(),
            loading_zones: Vec::new(),
            base_bytes: 0,
            recheck_zones: false,
            detail_suspended: false,
            broken_zones: Vec::new(),
            stream_base: false,
            props: None,
            slots,
            world,
            settings: Settings::default(),
            gpu: None,
            pending_mobile_blend: None,
            mobile_transition: None,
            scenery_pass: None,
            display_camera: None,
            snow: SnowAtlasCache::Pending,
            snowy: snowy(None),
            baked_lighting,
            post,
            weather_clock: WeatherClock::default(),
            weather_gpu: None,
            scenery_motion: SceneryClock::default(),
            #[cfg(feature = "terminal-bench")]
            mesh_opens: 0,
            stream: None,
            request: None,
            last: None,
            failure: None,
            space: 0,
            places: Default::default(),
            session_anchored: false,
            travel: None,
            camera: CameraFollow { materials: Materials::for_device(), ..Default::default() },
            folder: None,
        }))))
    }

    fn stop(&mut self, error: anyhow::Error) {
        self.release_gpu();
        self.failure = Some(error.to_string());
    }

    // Drop the stopped scene on the next render. Keep preview_selection
    // intact so only an explicit world switch or reinstall retries it.
    pub(super) fn remove_failed(scene: &mut Option<Rc<RefCell<Self>>>) -> Option<String> {
        let message = scene.as_ref()?.borrow().failure.clone()?;
        *scene = None;
        Some(message)
    }

    pub(super) fn resolve_space(&mut self, desktop: &super::Desktop, now: Instant) -> usize {
        let sessions = desktop
            .sessions
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["id"].as_str());
        let count = view_count(self.id, self.authored.as_ref());
        let order = space_order(self.id, count, &desktop.world_settings.landscape);
        let session_space = self
            .places
            .resolve(
                &desktop.connection.descriptor,
                sessions,
                &desktop.workspace,
                count,
            )
            .map(|rank| order[rank % order.len()]);
        let switch = session_switch_state(desktop, now);
        let slots = &mut self.slots;
        step_space_traversal(
            self.authored.as_ref(),
            &mut self.travel,
            &mut self.session_anchored,
            &mut self.pending_mobile_blend,
            session_space,
            || resolve_tab_space(&order, slots, &desktop.visible_tabs(), desktop.tab),
            switch,
            self.camera.materials == Materials::Streamed,
            now,
        )
    }

    #[cfg(feature = "terminal-bench")]
    pub(crate) fn bench_materials(&self) -> (&'static str, usize) {
        let mode = match self.camera.materials {
            Materials::Desktop => "desktop",
            Materials::Retained(_) => "retained",
            Materials::Streamed => "streamed",
        };
        (mode, self.mesh_opens)
    }

    #[cfg(feature = "terminal-bench")]
    pub(crate) fn bench_follow(&self) -> [f32; 3] {
        let view = self.camera.follow;
        [view.zoom, view.offset.x, view.offset.y]
    }

    // The first camera pose was sampled before readback and glyph capture.
    // Count the next frame's movement from the same start as the terminal layers.
    pub(super) fn finish_session_capture(&mut self, start: Instant) {
        if let Some(travel) = self.travel.as_mut().filter(|travel| travel.active()) {
            travel.last = start;
        }
    }

    pub(super) fn travelling(&self) -> bool {
        self.travel.as_ref().is_some_and(Travel::active) || self.mobile_transition.is_some()
    }

    /// The last sample can land before paint. Keep one wakeup even if
    /// the window skips that paint and its animation request.
    pub(super) fn travel_frame(&self) -> bool {
        self.camera.travelled || self.travelling()
    }

    fn sample_travel(&mut self, now: Instant) {
        // A landing frame still draws: it moved since the last one.
        self.camera.travelled = self.travel.as_ref().is_some_and(Travel::active);
        self.camera.sample = self.travel.as_mut().and_then(|travel| {
            let frame = travel.advance(now)?;
            Some((frame, travel.focus_distance()))
        });
    }

    /// Render, once per frame and before the session flight frame: advance
    /// the travel and take the pane camera the world follows. Paint draws
    /// exactly this sample. `switch`: the tab Push/Pull drawn at `now`,
    /// `(identity, phase, direction)`.
    pub(super) fn sample_camera(
        &mut self,
        desktop: &super::Desktop,
        window: &gpui::Window,
        now: Instant,
        switch: Option<(usize, f32, f32)>,
    ) {
        self.sample_travel(now);
        // Push/Pull adds no dolly when its tab lives at another place: the flight moves the world.
        let flying = self.travel.as_ref().is_some_and(Travel::active);
        let camera = &mut self.camera;
        let views = desktop.world_views(window, &mut camera.hold);
        let target = views.map_or(Follow::REST, |v| Follow::between(v.rest, v.shown, Vec2::from(v.origin)));
        let session = desktop.session_flight.as_ref().and_then(|f| f.follow_phase(now));
        camera.landing = session.map(|_| target);
        let fitted = match session {
            Some((request, weight)) => camera.session_view(target, request, weight),
            None => camera.fitted_view(target, views.and_then(|v| v.fit), switch),
        };
        let [x, y, w, h] = camera.bounds.unwrap_or_else(|| {
            let size = window.viewport_size();
            [0., 0., f32::from(size.width), f32::from(size.height)]
        });
        let epoch = *camera.epoch.get_or_insert(now);
        let dolly = camera.dolly.sample(switch, flying, now.saturating_duration_since(epoch).as_secs_f64());
        let follow = fitted.dolly(dolly, Vec2::new(x + w * 0.5, y + h * 0.5));
        camera.moving = follow != camera.follow || camera.dolly.moving();
        camera.follow = follow;
    }

    /// The terminal pass shares travel with the background but has no
    /// scenery depth buffer. Size the arrival from the final view even
    /// when the route ends before the session animation does.
    pub(super) fn terminal_cameras(&self) -> Option<super::session_transition::WorldCameras> {
        let scene = self.authored.as_ref()?;
        let travel = self.travel.as_ref()?;
        let place = scene.views.get(travel.destination)?.frame();
        let (frame, distance) = self.camera.sample.unwrap_or((place, travel.focus_distance()));
        Some(super::session_transition::WorldCameras {
            drawn: self.camera.terminal_wall(frame, distance, self.camera.follow),
            destination: self.camera.landing.map(|target| self.camera.terminal_wall(place, travel.to_distance, target)),
        })
    }

    /// The camera the last frame was drawn with: its place, its direction and
    /// its vertical field of view in radians.
    #[cfg(feature = "e2e")]
    pub(super) fn test_camera(&self) -> Option<([f32; 3], [f32; 3], f32)> {
        // A world of props alone draws through its own renderer.
        let pose = self.display_camera.or_else(|| self.props.as_ref()?.gpu.as_ref()?.renderer.pose)?;
        let forward = (Vec3::from_array(pose.target) - Vec3::from_array(pose.eye)).normalize_or_zero();
        Some((pose.eye, forward.to_array(), pose.fov_y.unwrap_or(self.view.fov_y)))
    }

    #[cfg(feature = "terminal-bench")]
    pub(super) fn scenery_camera(&self) -> Option<super::session_transition::WorldWall> {
        let travel = self.travel.as_ref()?;
        let place = self.authored.as_ref()?.views.get(travel.destination)?.frame();
        let (frame, distance) = self.camera.sample.unwrap_or((place, travel.focus_distance()));
        Some(self.camera.wall(frame, distance))
    }

    // Read after paint advances or finishes the blend. A static world may
    // never repaint after landing, so this frame needs the final overscan.
    fn image_bounds(&self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        if self.camera.materials != Materials::Streamed {
            return bounds;
        }
        let canvas = [
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height),
        ];
        let target = world_follow::image_rect(canvas, self.camera.follow);
        let amount = self.mobile_transition.as_ref().map_or(1., MobileTransition::overscan);
        let [x, y, w, h] = std::array::from_fn(|i| canvas[i] + amount * (target[i] - canvas[i]));
        Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h)))
    }

    /// The follow changes the world this frame (motion render scale, redraw).
    pub(super) fn following(&self) -> bool {
        self.camera.moving
    }

    /// The window went inactive. Phones free the world's GPU memory when the
    /// app leaves the screen. Desktops keep the loaded world:
    /// `TerminalApplication` only lowers its frame cap on focus out. A
    /// replaced device still restarts the stream in `paint`.
    pub fn release_inactive_gpu(&mut self) {
        if cfg!(any(target_os = "ios", target_os = "android")) {
            self.release_gpu();
        }
    }

    /// Retain the displayed base under pressure. Cancel only optional uploads.
    /// Wait for a fresh renderer before requesting detail again.
    #[cfg(any(test, target_os = "android", target_os = "ios"))]
    pub fn trim_visible_gpu(&mut self) {
        if let Some(gpu) = self.gpu.as_mut() {
            if let Some(post) = gpu.post.as_mut() {
                post.release_intermediates();
            }
            if let Some(renderer) = gpu.renderer.as_mut() {
                renderer.release_depth_pass();
            }
        }
        if self.detail_suspended || self.camera.materials == Materials::Streamed {
            return;
        }
        self.detail_suspended = true;
        self.recheck_zones = false;
        if !self.stream_base {
            self.stream = None;
        }
        self.loading_zones.clear();
        self.resident_zones.clear();
        if let Some(renderer) = self.gpu.as_mut().and_then(|gpu| gpu.renderer.as_mut()) {
            renderer.discard_staged_zones();
            renderer.publish_zones(&[]);
        }
    }

    /// Drops weather GPU targets, bridge scratch and uploaded crystal atlas when
    /// weather is hidden while keeping the decoded CPU snow atlas ready to
    /// re-upload if weather turns back on.
    fn sync_weather_gpu(&mut self, visible: bool) {
        if !visible {
            self.weather_gpu = None;
        }
    }

    pub fn release_gpu(&mut self) {
        self.detail_suspended = false;
        if let Some(props) = &mut self.props {
            props.gpu = None;
        }
        self.gpu = None;
        self.weather_gpu = None;
        self.pending_mobile_blend = None;
        self.mobile_transition = None;
        self.scenery_pass = None;
        self.display_camera = None;
        self.stream = None;
        if let (Some(scene), Some(travel)) = (&self.authored, &mut self.travel) {
            travel.settle(scene);
        }
    }

    /// Captures the currently presented mobile background (either the previous
    /// resolved `gpu.output` or the in-progress blend composite on an
    /// interrupted switch) and drops the obsolete GPU stream so the destination
    /// streams once with bounded memory.
    fn hold_mobile_frame(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        let from_overscan = self.mobile_transition.as_ref().map_or_else(
            || if self.camera.materials == Materials::Streamed { 1. } else { 0. },
            MobileTransition::overscan,
        );
        let snapshot = if let Some(prev) = self.mobile_transition.take() {
            if prev.device == *device && prev.from_texture.format() == format {
                if prev.composited
                    && let Some((composite, composite_layer)) = prev.composite
                    && composite.format() == format
                {
                    Some((composite, composite_layer, prev.last_pose.or(prev.from_pose)))
                } else {
                    Some((prev.from_texture, prev.from_layer, prev.from_pose))
                }
            } else {
                None
            }
        } else if let Some(gpu) = self.gpu.as_ref()
            && gpu.painted
            && gpu.device == *device
            && gpu.output.format() == format
        {
            Some((gpu.output.clone(), gpu.layer.clone(), gpu.camera))
        } else {
            None
        };
        // Cancel the previous stream and free its renderer/target/post without
        // dropping the cached blend pipeline or settling desktop traversal.
        self.gpu = None;
        self.stream = None;
        self.mobile_transition = snapshot.map(|(from_texture, from_layer, from_pose)| {
            MobileTransition {
                device: device.clone(),
                from_texture,
                from_layer,
                from_pose,
                composite: None,
                composited: false,
                last_pose: from_pose,
                clock: MobileBlendClock::default(),
                from_overscan,
            }
        });
    }

    /// `view_proj`: the matrix that draws this stream, when the first
    /// selection may skip bounded zones out of view. Pass it only when every
    /// batch draws with it (a streamed pose) or the paint gate selects again
    /// on each frame; `None` selects by distance.
    fn active_post_params(&self, space: usize) -> Option<LandscapePostParams> {
        let view_post = self
            .authored
            .as_ref()
            .and_then(|scene| scene.view_posts.get(space).copied())
            .unwrap_or_default();
        resolve_post_params(self.id, self.post, view_post)
    }

    fn has_any_post(&self) -> bool {
        if resolve_post_params(self.id, self.post, PostSetting::Inherit).is_some() {
            return true;
        }
        self.authored.as_ref().is_some_and(|scene| {
            scene
                .view_posts
                .iter()
                .any(|&vp| resolve_post_params(self.id, self.post, vp).is_some())
        })
    }

    fn start(&mut self, cx: &App, commands: &LayerCommands, size: [u32; 2], eye: [f32; 3], view_proj: Option<[f32; 16]>) {
        let device = commands.device();
        let output = texture(
            device,
            commands.target_format,
            size,
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        );
        // Retained materials can replay into a resized target without reopening
        // the mesh or interrupting a stream already in progress.
        if self.camera.materials != Materials::Streamed
            && let Some(gpu) = self.gpu.as_mut()
            && gpu.device == *device
            && gpu.output.format() == commands.target_format
        {
            gpu.target = Some(texture(
                device,
                commands.target_format,
                size,
                wgpu::TextureUsages::COPY_SRC,
            ));
            if let Some(post) = gpu.post.as_mut() {
                post.release_intermediates();
            }
            if let Some(renderer) = gpu.renderer.as_mut() {
                renderer.release_depth_pass();
            }
            gpu.last_post = None;
            gpu.last_dof = DofParams::default();
            gpu.layer = commands.shared_layer(output.clone());
            gpu.output = output;
            return;
        }
        let has_post = self.has_any_post();
        let post = has_post.then(|| {
            LandscapePost::with_half_float_bloom(
                device,
                commands.target_format,
                commands.filterable_rgba16float_target,
            )
        });
        // Keep a separate raw scenery target on non-streamed devices so
        // dynamic DoF and per-view post-processing can toggle without redrawing.
        let target = if self.camera.materials != Materials::Streamed || post.is_some() {
            texture(
                device,
                commands.target_format,
                size,
                wgpu::TextureUsages::COPY_SRC,
            )
        } else {
            output.clone()
        };
        let mut renderer = Landscape::new(device, &target);
        renderer.set_terrain(self.terrain.clone());
        if self.baked_lighting {
            renderer.set_baked_lighting();
        }
        self.gpu = Some(Gpu {
            device: device.clone(),
            target: Some(target),
            post,
            last_post: None,
            last_dof: DofParams::default(),
            renderer: Some(renderer),
            camera: None,
            layer: commands.shared_layer(output.clone()),
            output,
            painted: false,
        });
        self.resident_zones.clear();
        self.broken_zones.clear();
        self.base_bytes = 0;
        let names = if self.detail_suspended {
            Vec::new()
        } else {
            let view = view_proj.map(|vp| Visibility::new(vp, Some(eye), &self.terrain));
            usable_zones(&self.terrain, eye, &[], &[], view.as_ref())
        };
        self.load_terrain(cx, names, true);
    }

    fn load_terrain(&mut self, cx: &App, names: Vec<String>, base: bool) {
        let mut wanted = Vec::new();
        if base {
            wanted.push(None);
        }
        for name in &names {
            if !self.resident_zones.contains(name) {
                wanted.push(Some(Arc::<str>::from(name.as_str())));
            }
        }
        self.loading_zones = names;
        let mut used = self.base_bytes + self.gpu.as_ref()
            .and_then(|g| g.renderer.as_ref()).map_or(0, Landscape::zone_bytes);
        let max_dim = self
            .gpu
            .as_ref()
            .map(|gpu| gpu.device.limits().max_texture_dimension_2d);
        let side = material_texture_side(self.camera.materials, &self.terrain, max_dim);
        let (tx, rx) = mpsc::sync_channel(1);
        self.stream = Some(rx);
        self.stream_base = base;
        let id = self.id.path();
        let folder = self.folder.clone();
        #[cfg(feature = "terminal-bench")]
        {
            self.mesh_opens += 1;
        }
        let materials = self.camera.materials;
        let features = self.gpu.as_ref()
            .filter(|_| self.terrain.texture_compression)
            .map_or_else(wgpu::Features::empty, |gpu| gpu.device.features());
        let texture_cache = crate::commands::platform_dirs().cache.map(|path| path.join("world-textures"));
        let load_snow = base && self.snowy && self.snow.needs_load();
        // Dropping the receiver cancels the producer at the next material.
        cx.background_executor()
            .spawn(async move {
                let mut reading: Option<Arc<str>> = None;
                let result = (|| {
                    if load_snow {
                        let loaded = folder
                            .as_deref()
                            .ok_or_else(|| anyhow::anyhow!("no world folder"))
                            .and_then(snow_atlas)
                            .map(Arc::new)
                            .map_err(|error| error.to_string());
                        tx.send(Completion::Snow(loaded))
                            .map_err(|_| anyhow::anyhow!("world closed"))?;
                    }
                    for zone in wanted {
                        reading = zone.clone();
                        let base_name = format!("{id}.mesh");
                        let name = zone.as_deref().unwrap_or(&base_name);
                        let file: Box<dyn Read> = match &folder {
                            Some(root) => Box::new(std::fs::File::open(require_world_file(root, name)?)?),
                            None => Box::new(asset(&format!("{id}/{name}"))?),
                        };
                        let mut first = true;
                        landscape::stream_for_device(file, side, features, texture_cache.as_deref(), |part| {
                            let bytes = part.resident_bytes(first);
                            first = false;
                            if let Materials::Retained(limit) = materials {
                                used = used.saturating_add(bytes);
                                if used > limit {
                                    let _ = tx.send(Completion::OverBudget);
                                    anyhow::bail!("landscape exceeds the mobile material budget");
                                }
                            }
                            tx.send(Completion::Batch(zone.clone(), part, bytes))
                                .map_err(|_| anyhow::anyhow!("world closed"))
                        })?;
                    }
                    Ok(())
                })();
                let failed = result.is_err().then_some(reading).flatten();
                let _ = tx.send(Completion::Finished(result, failed));
            })
            .detach();
    }

    fn weather_layer(
        &mut self,
        commands: &LayerCommands,
        source_layer: &gpui::LayerTexture,
        settings: &LandscapeSettings,
        lens: super::flat_world::ResolvedLens,
        display: [f32; 2],
    ) -> Option<gpui::LayerTexture> {
        let source = commands.texture(source_layer)?;
        let output = self.draw_weather(
            commands.device(), commands.queue(), source, settings, lens,
            display,
        );
        Some(commands.shared_layer(output))
    }

    fn draw_weather(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        source: &wgpu::Texture,
        settings: &LandscapeSettings,
        lens: super::flat_world::ResolvedLens,
        display: [f32; 2],
    ) -> Rc<wgpu::Texture> {
        let source_size = [source.width(), source.height()];
        // Upscale the scenery before drawing flakes. Filtering them with the
        // moving scene softens fine crystals until the first resting frame.
        // Keep phone memory bounded by the original scene allocation.
        // Limit the enlarged RGBA8 output to 36 MiB.
        const MAX_SNOW_PIXELS: u64 = 4096 * 2304;
        let mut size = source_size;
        if cfg!(target_os = "macos")
            && settings.weather.kind == "snow"
            && let Some(target) = crate::layer_pass_wgpu::bounded_extent(
                display, 1., device.limits().max_texture_dimension_2d,
            )
            && target[0] >= source.width() && target[1] >= source.height()
            && u64::from(target[0]) * u64::from(target[1]) <= MAX_SNOW_PIXELS
        {
            size = target;
        }
        let render_scale = weather_scale(size[1], display[1]);
        let camera = self.display_camera.or_else(|| self.gpu.as_ref()?.camera);
        let WeatherGpu { weather, output, snow_uploaded, .. } =
            WeatherGpu::prepare(&mut self.weather_gpu, device, source.format(), size);
        if !*snow_uploaded
            && let Some(atlas) = self.snow.as_loaded()
        {
            weather.set_snow_atlas(device, queue, atlas);
            *snow_uploaded = true;
        }
        if let Some(pose) = camera {
            weather.set_camera(pose.eye, pose.target, pose.fov_y.unwrap_or(self.view.fov_y));
        }
        match weather_lens_for_pose(camera, lens) {
            Some((focus, blur)) => weather.set_lens(focus, blur),
            None => weather.clear_lens(),
        }
        if size == source_size && source.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_texture(
                source.as_image_copy(),
                output.as_image_copy(),
                source.size(),
            );
            queue.submit([encoder.finish()]);
        } else {
            SceneryPass::prepare(&mut self.scenery_pass, device, source.format())
                .draw(device, queue, source, source, output, 0.);
        }
        let w = &settings.weather;
        let time = self.weather_clock.advance(Instant::now());
        weather.draw(device, queue, output, &w.kind, w.intensity, w.opacity, time, render_scale);
        output.clone()
    }

    #[allow(clippy::too_many_arguments)]
    fn paint(
        &mut self,
        commands: &LayerCommands,
        size: [u32; 2],
        arrival: Option<f32>,
        space: usize,
        lens: super::flat_world::ResolvedLens,
        render_scale: f32,
        backdrop_dof: bool,
        declared: &Values,
        cx: &App,
    ) -> anyhow::Result<Option<gpui::LayerTexture>> {
        let device = commands.device();
        let mobile = self.camera.materials == Materials::Streamed;
        let now = Instant::now();
        // Incremental streams retire each material, so all batches need the
        // same pose. Authored worlds drive camera motion via
        // `Travel`, not the fallback Lua pullback script.
        let flight = if (mobile || self.authored.is_some()) && self.props.is_none() {
            1.
        } else {
            arrival.unwrap_or(1.)
        };
        // Render advanced the travel once (`sample_camera`); draw that sample.
        let travel_active = self.camera.travelled;
        let sample = self.camera.sample;
        let allow_mobile_blend = self.pending_mobile_blend.take() == Some(space);
        let space_changed = self.space != space;
        // Retained scenes redraw for a new follow. A stream moves its image.
        let followed = !mobile && self.camera.drawn != Some(self.camera.follow);
        let moved = space_changed || travel_active || followed;
        self.space = space;
        if mobile && space_changed {
            if allow_mobile_blend {
                self.hold_mobile_frame(device, commands.target_format);
            } else {
                self.release_gpu();
            }
        }
        let set = self.world.set_settings(&self.settings.resolve(declared));
        let changed = self.props.is_some() || set || self.last.is_none_or(|(_, f)| f != flight);
        if changed {
            let dt = self.last.map_or(0., |(then, _)| {
                now.duration_since(then).as_secs_f32().min(0.1)
            });
            let camera = self.world.camera();
            self.world.tick(dt, flight)?;
            self.last = Some((now, flight));
            // A stream draws every batch from one pose, so a new one starts over.
            if mobile && set && self.world.camera() != camera {
                self.hold_mobile_frame(device, commands.target_format);
            }
            if let Some(props) = &mut self.props {
                let root = self
                    .folder
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing world folder"))?;
                return props
                    .paint(&mut self.world, root, self.view, commands, size, cx)
                    .map(Some);
            }
            if let Some(request) = self.world.request() {
                anyhow::ensure!(
                    request.asset == format!("{}.mesh", self.id.path()),
                    "Unexpected landscape asset"
                );
                self.request = Some(request);
            }
        }
        let mut pose = self.world.camera().unwrap_or_else(|| self.view.pose());
        if let Some(&authored) = self.authored.as_ref().and_then(|s| s.views.get(space)) {
            apply_authored_view(
                &mut pose,
                &mut self.view,
                authored,
                size[0] as f32 / size[1] as f32,
            );
        }
        if let Some((frame, focus_distance)) = sample {
            Travel::apply(
                frame,
                focus_distance,
                &mut pose,
                size[0] as f32 / size[1] as f32,
            );
        }
        // The wall the follow keeps with the panes: the travel's focus, else the target's.
        let wall = sample.map(|(_, d)| d)
            .or_else(|| self.travel.as_ref().map(Travel::focus_distance))
            .unwrap_or_else(|| Vec3::from_array(pose.target).distance(Vec3::from_array(pose.eye)));
        if mobile {
            // Every chunk of a stream keeps this one pose; the image
            // overscans so a follow moves it without showing an edge.
            let fov_y = pose.fov_y.unwrap_or(AUTO_FOV_Y);
            pose.fov_y = Some(2. * world_follow::overscan_tan((fov_y * 0.5).tan()).atan());
        } else {
            pose = self.camera.pose(pose, wall);
        }
        // The matrix this frame draws with. A stream keeps it for every batch;
        // retained scenes select zones again on each frame through the gate.
        let far = if mobile {
            self.view.far
        } else {
            world_follow::follow_far(self.view.far, wall, self.camera.follow.zoom)
        };
        let view_proj = Camera::view_proj_pose(
            pose,
            size[0] as f32 / size[1] as f32,
            self.view.near,
            far,
        );
        let effective_post = self.active_post_params(space);
        let dof = dof_params_for_pose(
            Some(pose),
            self.view.near,
            far,
            lens,
            render_scale,
            allows_backdrop_dof(self.camera.materials, backdrop_dof),
            travel_active,
        );
        let resized = self.gpu.as_ref().is_none_or(|g| {
            g.device != *device
                || g.output.format() != commands.target_format
                || [g.output.width(), g.output.height()] != size
        });
        if resized {
            // Rotation or a keyboard resize restarts an incremental stream.
            // Keep its last presented frame, including any interrupted blend.
            if mobile && self.gpu.is_some() {
                self.hold_mobile_frame(device, commands.target_format);
            }
            self.start(cx, commands, size, pose.eye, Some(view_proj));
        }
        self.recheck_zones = false;
        if !mobile && !self.detail_suspended && self.stream.is_none() && !self.terrain.zones.is_empty() {
            let view = Visibility::new(view_proj, Some(pose.eye), &self.terrain);
            let names = usable_zones(&self.terrain, pose.eye, &self.resident_zones, &self.broken_zones, Some(&view));
            if names != self.resident_zones {
                self.load_terrain(cx, names, false);
            }
        }
        let gpu = self.gpu.as_mut().unwrap();
        if let Some(renderer) = gpu.renderer.as_mut() {
            let mut dirty = retained_redraw(
                self.camera.materials, gpu.painted, changed || moved || resized, gpu.camera, pose,
            );
            let stream = self.stream.as_ref();
            #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
            let stream = stream.filter(|_| !crate::e2e::HOLD_TERRAIN.get());
            if let Some(rx) = stream {
                match rx.try_recv() {
                    Ok(Completion::Snow(result)) => {
                        self.snow.record(result);
                        if let Some(gpu) = &mut self.weather_gpu {
                            gpu.snow_uploaded = false;
                        }
                    }
                    Ok(Completion::OverBudget) => {
                        // Discard partial geometry once. The replacement stream
                        // must use a single fixed pose from its very first batch.
                        self.hold_mobile_frame(device, commands.target_format);
                        self.camera.materials = Materials::Streamed;
                        if let (Some(scene), Some(travel)) = (&self.authored, &mut self.travel) {
                            travel.settle(scene);
                        }
                        // With a painted frame the blend keeps requesting draws.
                        // Start next frame at the streamed world's still scale.
                        if let Some(tr) = &self.mobile_transition {
                            self.display_camera = tr.from_pose;
                            return Ok(Some(tr.from_layer.clone()));
                        }
                        // This frame's pose is not the streamed one: select by distance.
                        self.start(cx, commands, size, pose.eye, None);
                        return Ok(None);
                    }
                    Ok(Completion::Batch(zone, part, bytes)) => {
                        if let Some(zone) = zone.filter(|_| !mobile) {
                            if !self.detail_suspended {
                                renderer.stage_zone(device, commands.queue(), zone, part, bytes)?;
                            }
                        } else {
                            renderer.upload(device, commands.queue(), part)?;
                            self.base_bytes += bytes;
                            dirty = true;
                        }
                    }
                    Ok(Completion::Finished(result, failed)) => {
                        self.stream = None;
                        let base = settle_landscape_request(
                            &mut self.stream_base,
                            &mut self.request,
                            &mut self.world,
                            result.is_ok(),
                        );
                        let failure = result.as_ref().map(|_| ()).map_err(|_| failed.as_deref());
                        match settle_zone_stream(
                            base,
                            mobile,
                            failure,
                            &mut self.resident_zones,
                            &mut self.loading_zones,
                            &mut self.broken_zones,
                        ) {
                            ZoneSettle::Fail => result?,
                            ZoneSettle::Discard => {
                                if let Err(error) = &result {
                                    eprintln!("terrain detail unavailable: {error:#}");
                                }
                                renderer.discard_staged_zones();
                                // Reload the zones that did not fail, without the broken one.
                                self.recheck_zones = true;
                            }
                            ZoneSettle::Publish => {
                                renderer.publish_zones(&self.resident_zones);
                                dirty = true;
                                // The eye may have moved during the asynchronous load.
                                self.recheck_zones = true;
                            }
                            // The camera may have turned toward a bounded zone during
                            // the load; one more frame lets the gate see it.
                            ZoneSettle::Keep => self.recheck_zones = !mobile && !self.terrain.zones.is_empty(),
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => (),
                    Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("world loader stopped"),
                }
            }
            if dirty {
                if !mobile {
                    self.camera.drawn = Some(self.camera.follow);
                }
                renderer.set_eye(pose.eye);
                gpu.camera = Some(pose);
                let vp = view_proj;
                if let Some(target) = gpu.target.as_ref() {
                    renderer.draw(device, commands.queue(), target, vp, mobile);
                    gpu.painted = true;
                }
            }
            let post_dirty =
                gpu.painted && (dirty || gpu.last_post != effective_post || gpu.last_dof != dof);
            if post_dirty && let Some(target) = gpu.target.as_ref() {
                if !dof.is_active() {
                    renderer.release_depth_pass();
                }
                if effective_post.is_some() || dof.is_active() {
                    let post = gpu.post.get_or_insert_with(|| {
                        LandscapePost::with_half_float_bloom(
                            device,
                            commands.target_format,
                            commands.filterable_rgba16float_target,
                        )
                    });
                    let mut params = effective_post.unwrap_or_else(LandscapePostParams::identity);
                    params.dof = dof;
                    let depth = dof
                        .is_active()
                        .then(|| renderer.depth_view(device, commands.queue(), target, view_proj))
                        .flatten();
                    // The raw target can change in place. Reuse its grade only
                    // across consecutive lens updates on the same painted scene.
                    let lens_only = !dirty && gpu.last_post == effective_post && gpu.last_dof.is_active();
                    if !lens_only || !post.redraw_dof(device, commands.queue(), depth, &gpu.output, dof) {
                        post.draw_with_depth(device, commands.queue(), target, depth, &gpu.output, &params);
                    }
                } else {
                    if let Some(post) = gpu.post.as_mut() {
                        post.release_intermediates();
                    }
                    if !Rc::ptr_eq(target, &gpu.output) {
                        let mut encoder = device.create_command_encoder(&Default::default());
                        encoder.copy_texture_to_texture(
                            target.as_image_copy(),
                            gpu.output.as_image_copy(),
                            target.size(),
                        );
                        commands.queue().submit([encoder.finish()]);
                    }
                }
                gpu.last_post = effective_post;
                gpu.last_dof = dof;
            }
            if mobile && self.stream.is_none() && gpu.painted {
                // Drop the light atlas, depth, MSAA, bloom pyramid and raw scenery
                // buffer. A resize or device replacement starts a new stream before
                // this layer can be reused.
                gpu.renderer = None;
                gpu.post = None;
                gpu.target = None;
            }
        }
        if mobile && self.mobile_transition.is_some() {
            let dest_ready = self.stream.is_none() && gpu.painted;
            let incompatible = self.mobile_transition.as_ref().is_some_and(|tr| {
                tr.device != *device || tr.from_texture.format() != commands.target_format
            });
            if incompatible || (self.stream.is_none() && !gpu.painted) {
                self.mobile_transition = None;
            } else {
                let step = self
                    .mobile_transition
                    .as_mut()
                    .unwrap()
                    .clock
                    .step(dest_ready, now);
                if step.finished {
                    self.mobile_transition = None;
                } else if step.show_from_only {
                    let tr = self.mobile_transition.as_ref().unwrap();
                    self.display_camera = tr.from_pose;
                    return Ok(Some(tr.from_layer.clone()));
                } else {
                    let pass = SceneryPass::prepare(
                        &mut self.scenery_pass, device, commands.target_format,
                    );
                    let tr = self.mobile_transition.as_mut().unwrap();
                    let needs_composite = tr.composite.as_ref().is_none_or(|(tex, _)| {
                        tex.format() != commands.target_format
                            || [tex.width(), tex.height()] != size
                    });
                    if needs_composite {
                        let tex = texture(
                            device,
                            commands.target_format,
                            size,
                            wgpu::TextureUsages::COPY_SRC,
                        );
                        let layer = commands.shared_layer(tex.clone());
                        tr.composite = Some((tex, layer));
                    }
                    let (composite, composite_layer) = tr.composite.as_ref().unwrap();
                    pass.draw(
                        device,
                        commands.queue(),
                        &tr.from_texture,
                        &gpu.output,
                        composite,
                        step.blend,
                    );
                    tr.composited = true;
                    let blended_pose = lerp_camera_pose(tr.from_pose, gpu.camera, step.blend);
                    tr.last_pose = blended_pose;
                    self.display_camera = blended_pose;
                    return Ok(Some(composite_layer.clone()));
                }
            }
        }
        self.display_camera = gpu.camera;
        Ok(gpu.painted.then(|| gpu.layer.clone()))
    }
}

fn traversal_requests_frame(
    was_travelling: bool,
    is_travelling: bool,
    motion_scale: f32,
    still_scale: f32,
) -> bool {
    is_travelling || (was_travelling && !is_travelling && motion_scale < still_scale)
}

fn weather_visible(snowy: bool, settings: &LandscapeSettings, profile: Option<&str>) -> bool {
    snowy
        && profile != Some("off")
        && settings.weather.kind != "none"
        && settings.weather.intensity > 0.
        && settings.weather.opacity > 0.
}

#[allow(clippy::too_many_arguments)]
pub(super) fn canvas_layer(
    state: Rc<RefCell<Preview>>,
    arrival: Option<f32>,
    settings: LandscapeSettings,
    declared: Values,
    profile: Option<&str>,
    lens: super::flat_world::ResolvedLens,
    space: usize,
    still_scale: f32,
    motion_scale: f32,
    backdrop_dof: bool,
    no_focus_skip: bool,
) -> impl IntoElement + use<> {
    // Incremental mobile streams keep the camera fixed for every batch.
    let mobile = state.borrow().camera.materials == Materials::Streamed;
    let moving = !mobile && {
        let preview = state.borrow();
        preview.travel_frame()
            || preview.following()
            || (preview.authored.is_none() && arrival.is_some_and(|progress| progress < 1.))
    };
    // The hysteresis: a lone nudge does not resize (and re-bloom) the scenery twice.
    let frame_time = crate::session_transition::frame_instant();
    let moving = state.borrow_mut().scenery_motion.step(moving, frame_time);
    let render_scale =
        graffitty_world_core::landscape::render_scale(still_scale, motion_scale, moving);
    let animate = weather_visible(state.borrow().snowy, &settings, profile);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, win, cx| {
            let mut preview = state.borrow_mut();
            if preview.failure.is_some() {
                return;
            }
            preview.sync_weather_gpu(animate);
            let focused = win.is_window_active();
            let flying = preview.travelling() || arrival.is_some_and(|t| t < 1.);
            preview.weather_clock.update_activity(animate, focused, flying, no_focus_skip, frame_time);
            let awake = !preview.weather_clock.paused;
            if animate && !focused && !no_focus_skip {
                let weak = Rc::downgrade(&state);
                let wake = move |phase, window: &mut gpui::Window| {
                    if phase == gpui::DispatchPhase::Capture && let Some(scene) = weak.upgrade() {
                        let mut scene = scene.borrow_mut();
                        scene.weather_clock.pointer = Some(Instant::now());
                        if scene.weather_clock.paused {
                            window.refresh();
                        }
                    }
                };
                let hover = wake.clone();
                win.on_mouse_event(move |_: &gpui::MouseMoveEvent, phase, w, _| hover(phase, w));
                win.on_mouse_event(move |_: &gpui::ScrollEvent, phase, w, _| wake(phase, w));
            }
            let was_travelling = preview.camera.travelled || preview.following();
            let backing = win.scale_factor();
            let scale = backing * render_scale;
            let logical = [f32::from(bounds.size.width), f32::from(bounds.size.height)];
            let canvas_rect = [
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                logical[0],
                logical[1],
            ];
            // The next frame's follow is measured on this canvas.
            preview.camera.bounds = Some(canvas_rect);
            win.paint_imported_layer(bounds, px(0.), |commands| {
                let commands = commands.downcast_ref::<LayerCommands>()?;
                let size = crate::layer_pass_wgpu::bounded_extent(
                    logical,
                    scale,
                    commands.device().limits().max_texture_dimension_2d,
                )?;
                let mut layer = match preview.paint(
                    commands,
                    size,
                    arrival,
                    space,
                    lens,
                    render_scale,
                    backdrop_dof,
                    &declared,
                    cx,
                ) {
                    Ok(layer) => layer,
                    Err(error) => {
                        preview.stop(error);
                        None
                    }
                }?;
                let shown = preview.image_bounds(bounds);
                if animate {
                    let display = [
                        f32::from(shown.size.width) * backing,
                        f32::from(shown.size.height) * backing,
                    ];
                    let weather_lens = if preview.travel_frame() {
                        super::flat_world::ResolvedLens { blur_radius: 0., ..lens }
                    } else {
                        lens
                    };
                    layer = preview
                        .weather_layer(commands, &layer, &settings, weather_lens, display)
                        .unwrap_or(layer);
                }
                Some((shown, layer))
            });
            // When a flight lands at reduced motion_render_scale, request one
            // resting frame so the final image returns to still_scale.
            if preview.failure.is_some()
                || traversal_requests_frame(
                    was_travelling,
                    preview.travelling(),
                    motion_scale,
                    still_scale,
                )
                || preview.stream.is_some()
                || preview.recheck_zones
                // One more frame after the follow settles: back to still_scale.
                || preview.following()
                || (animate && awake)
                || (preview.props.is_some() && focused)
            {
                win.request_animation_frame();
            } else if preview.scenery_motion.wake.is_none()
                && let Some(end) = preview.scenery_motion.restore_at(render_scale, still_scale)
            {
                // A quiet scene needs just the return to full resolution. Use the
                // animation clock here too, including slow motion and a slow paint.
                preview.scenery_motion.wake = Some(win.spawn(cx, async move |cx| {
                    let deadline = end + std::time::Duration::from_millis(1);
                    while let Some(delay) = deadline.checked_duration_since(crate::session_transition::frame_instant()) {
                        cx.background_executor().timer(delay).await;
                    }
                    let _ = cx.update(|win, _| win.refresh());
                }));
            }
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_scales_reach_the_scenery_texture_size() {
        let size = |args: &[&str], moving| {
            let options = crate::launch::Launch::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
            let (still, motion) = options.scales(0.8, 0.5);
            let scale = graffitty_world_core::landscape::render_scale(still, motion, moving);
            crate::layer_pass_wgpu::bounded_extent([800., 600.], scale, 4096).unwrap()
        };
        for moving in [false, true] {
            assert_eq!(size(&["--render-scale=1", "--motion-render-scale=1"], moving), [800, 600]);
            assert_eq!(size(&["--render-scale=0.5", "--motion-render-scale=1"], moving), [400, 300]);
        }
        assert_eq!(size(&["--motion-render-scale=1"], true), [640, 480]);
        assert_eq!(size(&[], true), [400, 300]);
        assert_eq!(size(&[], false), [640, 480]);
    }

    #[test]
    fn launch_can_keep_background_weather_awake_after_pointer_grace() {
        for (args, keep) in [(vec![], false), (vec!["--no-focus-skip".to_string()], true)] {
            let launch = crate::launch::Launch::parse(&args);
            for ms in [749, 750] {
                let start = Instant::now();
                let now = start + std::time::Duration::from_millis(ms);
                let mut clock = WeatherClock { pointer: Some(start), ..Default::default() };
                clock.advance(start);
                clock.update_activity(true, false, false, launch.no_focus_skip, now);
                assert_eq!(clock.advance(now) > 0., keep || ms < 750);
                clock.update_activity(false, false, false, launch.no_focus_skip, now);
                assert!(clock.paused);
            }
        }
    }

    #[test]
    fn skipped_landing_paint_redraws_the_retained_camera_once() {
        let landed = CameraPose {
            eye: [0., 0., 3.], target: [0.; 3], roll: 0., fov_y: None,
        };
        let prior = Some(CameraPose { eye: [0., 0., 3.000002], ..landed });
        for mode in [Materials::Desktop, Materials::Retained(512 << 20)] {
            assert!(retained_redraw(mode, true, false, prior, landed));
            assert!(!retained_redraw(mode, true, false, Some(landed), landed));
            assert!(!retained_redraw(mode, false, false, prior, landed));
        }
        assert!(!retained_redraw(Materials::Streamed, true, false, prior, landed));
    }

    #[test]
    fn only_incremental_worlds_move_the_image_instead_of_the_camera() {
        let mut camera = CameraFollow { materials: Materials::mobile(8 << 30), ..Default::default() };
        assert_eq!(camera.materials, Materials::Retained(512 << 20));
        assert_eq!(camera.reach().back, world_follow::REACH.back);
        camera.materials = Materials::mobile(0);
        assert_eq!(camera.materials, Materials::Streamed);
        assert_eq!(camera.reach().back, world_follow::IMAGE_REACH.back);
    }

    #[test]
    fn material_texture_side_keeps_mobile_cap_on_streamed_and_clamps_device_limit() {
        let default = Terrain::default();
        assert_eq!(material_texture_side(Materials::Desktop, &default, Some(16384)), None);
        assert_eq!(material_texture_side(Materials::Desktop, &default, Some(8192)), None);
        assert_eq!(material_texture_side(Materials::Desktop, &default, Some(4096)), Some(4096));

        assert_eq!(
            material_texture_side(Materials::Retained(384 << 20), &default, Some(8192)),
            Some(512)
        );
        assert_eq!(
            material_texture_side(Materials::Streamed, &default, Some(8192)),
            Some(512)
        );
        assert_eq!(
            material_texture_side(Materials::Streamed, &default, Some(256)),
            Some(256)
        );

        let custom = Terrain {
            texture_size: Some(2048),
            mobile_texture_size: Some(256),
            ..Default::default()
        };
        assert_eq!(material_texture_side(Materials::Desktop, &custom, Some(8192)), Some(2048));
        assert_eq!(material_texture_side(Materials::Desktop, &custom, Some(1024)), Some(1024));
        assert_eq!(material_texture_side(Materials::Streamed, &custom, Some(8192)), Some(256));

        let oversized_mobile = Terrain {
            mobile_texture_size: Some(1024),
            ..Default::default()
        };
        assert_eq!(
            material_texture_side(Materials::Streamed, &oversized_mobile, Some(8192)),
            Some(512)
        );
    }


    #[test]
    fn switching_sessions_keeps_the_visible_zoom_through_bind_and_retarget() {
        let mut camera = CameraFollow::default();
        let from = Follow { zoom: 0.075, offset: Vec2::new(317., 150.) };
        let to = Follow::REST;
        let request = Instant::now();
        camera.fitted_view(from, None, None);
        assert_eq!(camera.session_view(to, request, 0.), from);
        assert_eq!(camera.session_view(to, request, 0.), from);
        let mid = camera.session_view(to, request, 0.5);
        assert!(from.zoom < mid.zoom && mid.zoom < to.zoom);
        let next = request + std::time::Duration::from_millis(300);
        assert_eq!(camera.session_view(from, next, 0.), mid);
        assert_eq!(camera.session_view(from, next, 1.), from);
        assert_eq!(camera.fitted_view(from, None, None), from);
    }

    #[test]
    fn tab_zoom_tracks_the_saved_pan_without_an_arc() {
        let mut camera = CameraFollow { bounds: Some([20., 40., 1600., 900.]), ..Default::default() };
        let centre = camera.canvas().2;
        for pan in [Vec2::ZERO, Vec2::new(100., -60.)] {
            camera.fitted_view(Follow::REST, None, None);
            let to = Follow { zoom: 0.25, offset: centre * 0.75 + pan };
            for i in 0..=20 {
                let t = i as f32 / 20.;
                let view = camera.fitted_view(to, None, Some((1, t, 1.)));
                let expected = centre + pan * crate::tab_transition::smooth(t);
                assert!((view.apply(centre) - expected).length() < 0.001);
            }
        }
    }

    #[test]
    fn tab_follow_holds_the_painted_camera_until_the_panes_move() {
        let mut camera = CameraFollow::default();
        let from = Follow { zoom: 2., offset: Vec2::new(-150., 24.) };
        let to = Follow::REST;
        camera.fitted_view(from, None, None);
        let fit = Some((Instant::now(), 1.));
        for motion in [None, fit, None] {
            assert_eq!(camera.fitted_view(to, motion, Some((1, 0., 1.))), from);
        }
        let quarter = camera.fitted_view(to, fit, Some((1, 0.25, 1.)));
        assert_eq!(quarter.zoom, from.blend(to, crate::tab_transition::smooth(0.25)).zoom);
        let mid = camera.fitted_view(to, fit, Some((1, 0.5, 1.)));
        assert_eq!(mid.zoom, from.blend(to, 0.5).zoom);
        assert_eq!(camera.fitted_view(from, None, Some((2, 0., -1.))), mid);
        assert_eq!(camera.fitted_view(from, None, Some((2, 1., -1.))), from);
        assert_eq!(camera.fitted_view(from, None, None), from);
    }

    #[test]
    fn packaged_landscapes_load_once_and_land_at_the_authored_pose() -> anyhow::Result<()> {
        let view = View {
            eye: [1., 4., 9.],
            target: [0., 2., 1.],
            fov_y: 1.1,
            near: 0.1,
            far: 100.,
        };
        for id in [World::Custom("snowy-hill"), World::Bistro] {
            for mobile in [false, true] {
                let mut runtime = Runtime::from_trusted_source(&script(id, view), mobile)?;
                runtime.tick(0., 0.)?;
                let request = runtime.request().unwrap();
                assert_eq!(request.asset, format!("{}.mesh", id.path()));
                runtime.complete_stream(request, true);
                runtime.tick(0.1, 1.)?;
                assert!(runtime.request().is_none());
                assert_eq!(runtime.scene().len(), 1);
                let pose = runtime.camera().unwrap();
                assert_eq!(pose.eye, view.eye);
                assert_eq!(pose.target, view.target);
            }
        }
        Ok(())
    }

    #[test]
    fn post_presets_cover_bistro_without_double_tonemap() {
        use graffitty_world_bevy::landscape_post::{GlowBlendMode, TonemapMode};

        assert!(post_params(World::Custom("snowy-hill")).is_none());

        let bistro = post_params(World::Bistro).expect("bistro post params");
        assert!(bistro.glow.enabled);
        assert_eq!(bistro.glow.intensity, 0.12);
        assert_eq!(bistro.glow.blend_mode, GlowBlendMode::SoftLight);
        assert_eq!(bistro.grading.exposure_ev, 0.);
        assert_eq!(bistro.grading.tonemap, TonemapMode::Linear);

        assert!(post_params(World::Flat2D).is_none());
        assert!(post_params(World::Flat3D).is_none());
    }

    fn sample_views_json(count: usize, fov_x: f32) -> String {
        let views: Vec<String> = (0..count)
            .map(|i| {
                let x = i as f32 * 3.0;
                format!(
                    r#"{{"eye":[{x},2.0,-5.0],"target":[{x},2.0,0.0],"fov_x":{fov_x},"near":0.05,"far":400.0}}"#
                )
            })
            .collect();
        views.join(",")
    }

    #[test]
    fn authored_views_parse_bistro_without_lights() {
        let fov_x = 65f32.to_radians();
        let bistro_views = sample_views_json(BISTRO_VIEWS, fov_x);
        let bistro_json = format!(r#"{{"views":[{bistro_views}]}}"#);
        let bistro =
            parse_authored_scene(World::Bistro, bistro_json.as_bytes()).expect("valid bistro");
        assert_eq!(bistro.views.len(), BISTRO_VIEWS);
        for i in 0..BISTRO_VIEWS {
            assert_eq!(bistro.views[i].eye[0], i as f32 * 3.0);
            assert!((bistro.views[i].fov_x - fov_x).abs() < 1e-5);
        }

        // Rejects wrong view counts or legacy single-pose camera.json without views.
        let eight_views = format!(r#"{{"views":[{}]}}"#, sample_views_json(8, fov_x));
        assert!(parse_authored_scene(World::Bistro, eight_views.as_bytes()).is_none());

        let single_pose =
            r#"{"eye":[-14.12,2.62,-7.16],"target":[0,2,0],"fov_y":1.047,"near":0.1,"far":200}"#;
        assert!(parse_authored_scene(World::Bistro, single_pose.as_bytes()).is_none());

        // Personal worlds bring their own view count, within bounds.
        let hill = World::Custom("snowy-hill");
        let ten = format!(r#"{{"views":[{}]}}"#, sample_views_json(10, fov_x));
        assert_eq!(parse_authored_scene(hill, ten.as_bytes()).expect("ten views").views.len(), 10);
        assert_eq!(parse_authored_scene(hill, bistro_json.as_bytes()).unwrap().views.len(), 9);
        let too_many = format!(
            r#"{{"views":[{}]}}"#,
            sample_views_json(MAX_PERSONAL_VIEWS + 1, fov_x)
        );
        assert!(parse_authored_scene(hill, too_many.as_bytes()).is_none());
        assert!(parse_authored_scene(hill, br#"{"views":[]}"#.as_slice()).is_none());
        assert!(parse_authored_scene(hill, single_pose.as_bytes()).is_none());
    }

    /// Tab order with default settings for a world's built-in view count.
    fn tab_order(id: World) -> Vec<usize> {
        space_order(id, authored_view_count(id), &LandscapeSettings::default())
    }

    #[test]
    fn bistro_tabs_use_authored_destinations() {
        // Bistro visits all 9 authored destinations in order.
        let mut bistro = TabViewSlots::new(authored_view_count(World::Bistro));
        let tabs: Vec<u64> = (100..100 + BISTRO_VIEWS as u64).collect();
        let bistro_spaces: Vec<usize> = tabs
            .iter()
            .map(|&id| resolve_tab_space(&tab_order(World::Bistro), &mut bistro, &tabs, Some(id)))
            .collect();
        assert_eq!(bistro_spaces, vec![0, 1, 2, 3, 4, 5, 6, 7, 8]);

        // Flat worlds and personal worlds without views stay at 0.
        let mut flat = TabViewSlots::new(authored_view_count(World::Flat2D));
        assert_eq!(
            resolve_tab_space(&tab_order(World::Flat2D), &mut flat, &[1, 2, 3], Some(3)),
            0
        );
        assert_eq!(
            resolve_tab_space(&tab_order(World::Flat3D), &mut flat, &[1, 2, 3], Some(3)),
            0
        );
        let mut custom = TabViewSlots::new(authored_view_count(World::Custom("snowy-hill")));
        assert_eq!(
            resolve_tab_space(&tab_order(World::Custom("snowy-hill")), &mut custom, &[1, 2], Some(2)),
            0
        );
    }

    #[test]
    fn multi_view_personal_worlds_give_each_tab_its_own_view_in_surface_order() {
        let hill = World::Custom("snowy-hill");
        let doc = format!(r#"{{"views":[{}]}}"#, sample_views_json(10, 1.36));
        let scene = parse_authored_scene(hill, doc.as_bytes()).expect("ten views");
        let count = view_count(hill, Some(&scene));
        assert_eq!(count, 10);
        assert_eq!(view_count(hill, None), 0);
        // Bistro keeps its own count and authored order.
        assert_eq!(view_count(World::Bistro, None), BISTRO_VIEWS);
        let mut settings = LandscapeSettings::default();
        settings.surface_order = vec![3, 1];
        assert_eq!(space_order(World::Bistro, BISTRO_VIEWS, &settings), (0..BISTRO_VIEWS).collect::<Vec<_>>());

        let order = space_order(hill, count, &settings);
        assert_eq!(order, [2, 0, 1, 3, 4, 5, 6, 7, 8, 9]);
        let mut slots = TabViewSlots::new(count);
        let tabs: Vec<u64> = (1..=10).collect();
        let spaces: Vec<usize> = tabs
            .iter()
            .map(|&id| resolve_tab_space(&order, &mut slots, &tabs, Some(id)))
            .collect();
        assert_eq!(spaces, order);
        // An eleventh tab shares a view instead of leaving the world.
        let more: Vec<u64> = (1..=11).collect();
        assert!(resolve_tab_space(&order, &mut slots, &more, Some(11)) < count);
    }

    #[test]
    fn baked_lighting_comes_only_from_an_explicit_camera_flag() -> anyhow::Result<()> {
        assert!(!baked_lighting(&serde_json::json!({}))?);
        assert!(baked_lighting(&serde_json::json!({"baked_lighting":true}))?);
        assert!(!baked_lighting(&serde_json::json!({"baked_lighting":false}))?);
        assert!(baked_lighting(&serde_json::json!({"baked_lighting":"yes"})).is_err());
        assert!(baked_lighting(&serde_json::json!({"baked_lighting":1})).is_err());

        let hill = World::Custom("snowy-hill");
        let dir = TempDir::new("baked-hill");
        write_sample_world_folder(&dir.0, hill, DEFAULT_VIEW);
        assert!(!Preview::from_folder(hill, dir.0.clone())?.baked_lighting);
        let camera = dir.0.join("camera.json");
        let lit = std::fs::read_to_string(&camera)?.replacen('{', r#"{"baked_lighting":true,"#, 1);
        std::fs::write(&camera, &lit)?;
        assert!(Preview::from_folder(hill, dir.0.clone())?.baked_lighting);
        validate_import_with("snowy-hill", &dir.0, |id| id == "snowy-hill")?;
        let bad = lit.replacen("true", "\"true\"", 1);
        std::fs::write(&camera, bad)?;
        assert!(Preview::from_folder(hill, dir.0.clone()).is_err());
        assert!(validate_import_with("snowy-hill", &dir.0, |id| id == "snowy-hill").is_err());
        Ok(())
    }

    #[test]
    fn tab_keeps_its_place_after_close_and_reorder() {
        {
            let world = World::Bistro;
            let mut slots = TabViewSlots::new(authored_view_count(world));
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[10, 20, 30], Some(10)),
                0
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[10, 20, 30], Some(20)),
                1
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[10, 20, 30], Some(30)),
                2
            );

            // Reordering [10, 20, 30] -> [30, 10, 20] leaves every tab at its place.
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 10, 20], Some(30)),
                2
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 10, 20], Some(10)),
                0
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 10, 20], Some(20)),
                1
            );

            // Closing tab 10 keeps 20 on 1 and 30 on 2; transient empty tabs preserve them.
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 20], Some(20)),
                1
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 20], Some(30)),
                2
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[], Some(20)),
                1
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 20], Some(30)),
                2
            );

            // Next new tab 40 reuses the freed place 0 without moving 20 or 30.
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 20, 40], Some(40)),
                0
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 20, 40], Some(20)),
                1
            );
            assert_eq!(
                resolve_tab_space(&tab_order(world), &mut slots, &[30, 20, 40], Some(30)),
                2
            );
        }
    }

    #[test]
    fn traversal_follows_the_route_and_can_reverse_mid_flight() {
        let views = sample_views_json(BISTRO_VIEWS, 1.1);
        let doc = format!(
            r#"{{"views":[{views}],"routes":[{{"from":0,"to":1,"points":[[1.5,4,-5]]}}]}}"#
        );
        let scene = parse_authored_scene(World::Bistro, doc.as_bytes()).unwrap();
        let now = Instant::now();
        let at = |ms| now + std::time::Duration::from_millis(ms);
        let start = scene.views[0].frame();
        let mut travel = Travel::new(scene.views[0], 0, now);
        travel.select(&scene, 1, 2., now);
        assert_eq!(travel.motion.frame(), start);
        travel.select(&scene, 1, 2., at(700));
        let halfway = travel.advance(at(1000)).unwrap();
        assert!(halfway.transform.translation.y > 3.9);
        travel.select(&scene, 0, 2., at(1000));
        assert_eq!(travel.motion.frame(), halfway);
        assert!(travel.advance(at(3500)).is_none());
        assert_eq!(travel.motion.frame(), start);
        travel.select(&scene, 1, 0., at(3500));
        assert_eq!(travel.motion.frame(), scene.views[1].frame());
        assert!(!travel.motion.moving());
    }

    #[test]
    fn interrupted_traversal_to_third_destination_routes_around_obstacles_and_prunes_passed_waypoints() {
        // Tests/unit/hybrid_routes_test: 0 <-> 1 has an authored arc via (10, 6, 0); 0/1 <-> 2
        // route via courtyard hub (10, 2, 10).
        let mut views = vec![
            r#"{"eye":[0,2,0],"target":[0,2,-5],"fov_x":1.1,"near":0.05,"far":400}"#.to_owned(),
            r#"{"eye":[20,2,0],"target":[20,2,-5],"fov_x":1.1,"near":0.05,"far":400}"#.to_owned(),
            r#"{"eye":[20,2,20],"target":[20,2,15],"fov_x":1.1,"near":0.05,"far":400}"#.to_owned(),
        ];
        for i in 3..BISTRO_VIEWS {
            let x = 100.0 + i as f32 * 10.0;
            views.push(format!(
                r#"{{"eye":[{x},2,-100],"target":[{x},2,-105],"fov_x":1.1,"near":0.05,"far":400}}"#
            ));
        }
        let doc = format!(
            r#"{{"views":[{}],"routes":[
                {{"from":0,"to":1,"points":[[10,6,0]]}},
                {{"from":1,"to":0,"points":[[10,6,0]]}},
                {{"from":0,"to":2,"points":[[10,2,10]]}},
                {{"from":2,"to":0,"points":[[10,2,10]]}},
                {{"from":1,"to":2,"points":[[10,2,10]]}},
                {{"from":2,"to":1,"points":[[10,2,10]]}}
            ]}}"#,
            views.join(",")
        );
        let scene = parse_authored_scene(World::Bistro, doc.as_bytes()).expect("routed bistro");
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        // Start 0 -> 1 on the authored arc; verify repeated A -> B -> A -> B stays on path.
        let mut travel = Travel::new(scene.views[0], 0, t0);
        travel.select(&scene, 1, 2.0, t0);
        assert_eq!(travel.flight_endpoints, Some((0, 1)));
        let _ = travel.advance(at(800)).unwrap();
        travel.select(&scene, 0, 2.0, at(800));
        assert_eq!(travel.flight_endpoints, Some((0, 1)));
        travel.select(&scene, 1, 2.0, at(900));
        assert_eq!(travel.flight_endpoints, Some((0, 1)));

        // Start fresh 0 -> 1 and advance past the apex (10, 6, 0) toward view 1.
        let mut travel = Travel::new(scene.views[0], 0, t0);
        travel.select(&scene, 1, 2.0, t0);
        let passed = travel.advance(at(1150)).unwrap();
        assert!(passed.transform.translation.x > 10.5);
        let incoming_velocity = travel.motion.velocity();
        assert!(incoming_velocity.length() > 1.0);

        // Interrupting mid-flight to third destination 2 clears flight_endpoints,
        // routes through the courtyard hub (10, 2, 10) instead of a straight line,
        // and prunes the already-passed apex (10, 6, 0).
        travel.select(&scene, 2, 2.0, at(1150));
        assert_eq!(travel.flight_endpoints, None);
        let routed = travel.motion.route_points();
        assert!(
            routed.iter().any(|p| p.distance(Vec3::new(10., 2., 10.)) < 0.01),
            "third-destination interruption must route via hub, got {routed:?}"
        );
        assert!(
            !routed.iter().any(|p| p.distance(Vec3::new(10., 6., 0.)) < 0.01),
            "already-passed apex must be pruned, got {routed:?}"
        );
        let _ = travel.advance(at(1151)).unwrap();
        assert!(
            travel.motion.velocity().distance(incoming_velocity) < 1.0,
            "interruption must preserve incoming velocity"
        );
        assert!(travel.advance(at(3500)).is_none());
        assert_eq!(travel.motion.frame(), scene.views[2].frame());
        assert!(!travel.motion.moving());
    }

    #[test]
    fn one_way_authored_route_applies_only_in_its_declared_direction() -> anyhow::Result<()> {
        let doc = r#"{
            "views": [
                {"eye":[0,2,0],"target":[0,2,-5],"fov_x":1.1,"near":0.05,"far":400},
                {"eye":[20,2,0],"target":[20,2,-5],"fov_x":1.1,"near":0.05,"far":400}
            ],
            "routes": [
                {"from":1,"to":0,"points":[[10,6,0]]}
            ]
        }"#;
        let scene = parse_authored_scene(World::Custom("harbor"), doc.as_bytes())
            .expect("one-way route scene");
        let apex = Vec3::new(10., 6., 0.);
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        // Declared direction (1 -> 0) follows the waypoint arc in both direct and graph routing.
        let mut forward = Travel::new(scene.views[1], 1, t0);
        forward.select(&scene, 0, 2.0, t0);
        assert!(
            forward.motion.route_points().iter().any(|p| p.distance(apex) < 0.01),
            "1 -> 0 must include declared waypoint"
        );
        let mid_forward = forward.advance(at(1000)).expect("in flight 1 -> 0");
        assert!(mid_forward.transform.translation.y > 4.0, "1 -> 0 should arc over apex");
        assert!(
            scene
                .route_from(Vec3::from(scene.views[1].eye), 0)
                .expect("graph route 1 -> 0")
                .iter()
                .any(|p| p.distance(apex) < 0.01)
        );

        // Undeclared reverse direction (0 -> 1) flies straight and does not reuse 1 -> 0's detour.
        let mut reverse = Travel::new(scene.views[0], 0, t0);
        reverse.select(&scene, 1, 2.0, t0);
        assert!(
            !reverse.motion.route_points().iter().any(|p| p.distance(apex) < 0.01),
            "0 -> 1 must not inherit 1 -> 0 waypoint"
        );
        let mid_reverse = reverse.advance(at(1000)).expect("in flight 0 -> 1");
        assert!(
            (mid_reverse.transform.translation.y - 2.0).abs() < 0.1,
            "0 -> 1 should fly directly without lifting to apex ({})",
            mid_reverse.transform.translation.y
        );
        assert!(
            !scene
                .route_from(Vec3::from(scene.views[0].eye), 1)
                .expect("direct graph edge 0 -> 1")
                .iter()
                .any(|p| p.distance(apex) < 0.01)
        );

        // Lua world.configure without routes keeps default lighting and straight flights;
        // adding a one-way route table produces the same directional routing.
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let id = World::Custom("harbor");
        let dir = TempDir::new("lua-one-way-route");
        let views_lua = "\
            views = { \
                { eye = {0, 2, 0}, target = {0, 2, -5}, fov_x = 1.1, near = 0.05, far = 400 }, \
                { eye = {20, 2, 0}, target = {20, 2, -5}, fov_x = 1.1, near = 0.05, far = 400 } \
            }";
        std::fs::write(
            dir.0.join("init.lua"),
            format!("world.configure({{ {views_lua} }})\nfunction update() end\n"),
        )?;
        let plain = folder_assets_with(id, &dir.0, None, allow)?;
        assert!(!plain.baked_lighting);
        let plain_scene = plain.authored.expect("views configured from Lua");
        assert_eq!(plain_scene.views.len(), 2);
        assert!(plain_scene.routes.is_empty() && plain_scene.nav.is_none());

        std::fs::write(
            dir.0.join("init.lua"),
            format!(
                "world.configure({{ {views_lua}, routes = {{ {{ from = 1, to = 0, points = {{ {{10, 6, 0}} }} }} }} }})\nfunction update() end\n"
            ),
        )?;
        let routed = folder_assets_with(id, &dir.0, None, allow)?
            .authored
            .expect("one-way route configured from Lua");
        assert_eq!(routed.routes.len(), 1);
        assert!(
            routed
                .route_from(Vec3::new(20., 2., 0.), 0)
                .expect("Lua 1 -> 0 route")
                .iter()
                .any(|p| p.distance(apex) < 0.01)
        );
        assert!(
            !routed
                .route_from(Vec3::new(0., 2., 0.), 1)
                .expect("Lua 0 -> 1 direct route")
                .iter()
                .any(|p| p.distance(apex) < 0.01)
        );
        Ok(())
    }

    #[test]
    fn spatial_navigation_duration_matches_reference_for_all_session_switch_modes() {
        use super::super::session_transition::Mode;
        assert_eq!(spatial_navigation_duration(Mode::None), 0.0);
        assert!(
            (spatial_navigation_duration(Mode::FlyAway) - scatter_motion::DEPARTURE).abs() < 1e-6,
            "FlyAway camera must not outrun 1.5 s departing scatter"
        );
        assert!(
            (spatial_navigation_duration(Mode::FlyAwayAndIn) - 2.1).abs() < 1e-6,
            "FlyAwayAndIn camera must share the 2.1 s landing deadline"
        );
    }

    #[test]
    fn session_traversal_holds_during_bind_snaps_on_startup_cut_and_keeps_flight_across_tab_switches() {
        use super::super::session_transition::Mode;

        let views = sample_views_json(BISTRO_VIEWS, 1.1);
        let doc = format!(
            r#"{{"views":[{views}],"routes":[{{"from":0,"to":1,"points":[[1.5,4,-5]]}},{{"from":1,"to":2,"points":[[4.5,4,-5]]}}]}}"#
        );
        let scene = parse_authored_scene(World::Bistro, doc.as_bytes()).unwrap();
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;

        // Pre-Ready frame falls back to tab space 0 without locking out initial session snap.
        let s0 = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            None,
            || 0,
            SessionSwitchState::Idle,
            false,
            t0,
        );
        assert_eq!(s0, 0);
        assert!(!anchored);
        assert_eq!(pending_mobile_blend, None);

        // First server session resolution snaps directly to that session's place (no startup flight),
        // even when it differs from the pre-Ready fallback space 0.
        let s1 = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(3),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            false,
            at(10),
        );
        assert_eq!(s1, 3);
        assert!(anchored);
        assert_eq!(pending_mobile_blend, None);
        assert!(!travel.as_ref().unwrap().active());
        assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[3].frame());

        // Snap back to space 0 via Idle (e.g. restore/detach/surface_order change).
        let s0_restored = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(0),
            || 0,
            SessionSwitchState::Idle,
            false,
            at(15),
        );
        assert_eq!(s0_restored, 0);
        assert_eq!(pending_mobile_blend, None);
        assert!(!travel.as_ref().unwrap().active());

        // Switching sessions holds the departing camera while waiting for topology/frames to bind.
        let held = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(1),
            || 0,
            SessionSwitchState::WaitingForBind,
            false,
            at(20),
        );
        assert_eq!(held, 0, "camera must stay on departing surface during bind wait");
        assert_eq!(pending_mobile_blend, None);
        assert!(!travel.as_ref().unwrap().active());

        // Once bound, camera starts flying on the exact bind frame over FlyAway's 1.5 s duration.
        let started = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(1),
            || 0,
            SessionSwitchState::Running(Mode::FlyAway),
            false,
            at(100),
        );
        assert_eq!(started, 1);
        assert_eq!(pending_mobile_blend, None);
        assert!(travel.as_ref().unwrap().active());
        assert!((travel.as_ref().unwrap().motion.duration() - 1.5).abs() < 1e-5);

        // Switching tabs within the arriving session (same space, Idle) leaves the flight running.
        let mid = travel.as_mut().unwrap().advance(at(500)).unwrap();
        let same = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(1),
            || 4,
            SessionSwitchState::Idle,
            false,
            at(500),
        );
        assert_eq!(same, 1);
        assert_eq!(pending_mobile_blend, None);
        assert!(travel.as_ref().unwrap().active());

        // A mid-flight session switch holds the exact mid-flight pose while waiting to bind
        // without consuming flight time, then branches cleanly once bound.
        let held_mid = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(2),
            || 0,
            SessionSwitchState::WaitingForBind,
            false,
            at(500),
        );
        assert_eq!(held_mid, 1);
        assert_eq!(pending_mobile_blend, None);
        assert!(!travel.as_ref().unwrap().active());
        let frozen = travel.as_mut().unwrap().advance(at(900)).unwrap();
        assert_eq!(frozen, mid, "bind wait must freeze mid-flight camera pose");

        // Pane-drag cut finishes (WaitingForBind -> Idle) and snaps immediately to space 2.
        let cut = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(2),
            || 0,
            SessionSwitchState::Idle,
            false,
            at(900),
        );
        assert_eq!(cut, 2);
        assert_eq!(pending_mobile_blend, None);
        assert!(!travel.as_ref().unwrap().active());
        assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[2].frame());

        // Transient empty workspace on session_closed preserves current destination.
        let closed = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            None,
            || 0,
            SessionSwitchState::Idle,
            false,
            at(950),
        );
        assert_eq!(closed, 2);
        assert_eq!(pending_mobile_blend, None);

        // Mobile keeps camera pose fixed per stream (no 3D flight), while authorizing
        // a bounded crossfade blend for an animated Running session switch.
        let mobile_snap = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(0),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            true,
            at(1000),
        );
        assert_eq!(mobile_snap, 0);
        assert_eq!(pending_mobile_blend, Some(0));
        assert!(!travel.as_ref().unwrap().active());
        assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[0].frame());
    }

    #[test]
    fn travel_interpolates_snow_focus_distance_smoothly_during_flight() {
        let mut views = vec![
            r#"{"eye":[0,2,10],"target":[0,2,0],"fov_x":1.36,"near":0.05,"far":4000}"#.to_owned(),
            r#"{"eye":[30,2,30],"target":[30,2,0],"fov_x":1.36,"near":0.05,"far":4000}"#.to_owned(),
        ];
        for i in 2..BISTRO_VIEWS {
            let x = i as f32 * 20.0;
            views.push(format!(
                r#"{{"eye":[{x},2,15],"target":[{x},2,0],"fov_x":1.36,"near":0.05,"far":4000}}"#
            ));
        }
        let doc = format!(r#"{{"views":[{}]}}"#, views.join(","));
        let scene = parse_authored_scene(World::Bistro, doc.as_bytes()).unwrap();
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        let mut travel = Travel::new(scene.views[0], 0, t0);
        travel.select(&scene, 1, 2.0, t0);
        let mid = travel.advance(at(1000)).unwrap();
        let dist = travel.focus_distance();
        assert!((dist - 20.0).abs() < 1e-3, "expected 20 m midpoint focus, got {dist}");

        let mut pose = CameraPose {
            eye: [0.; 3],
            target: [0.; 3],
            fov_y: Some(1.0),
            roll: 0.,
        };
        Travel::apply(mid, dist, &mut pose, 16. / 9.);
        let (focus, _) = weather_lens_for_pose(
            Some(pose),
            super::super::flat_world::ResolvedLens::default(),
        )
        .expect("flight lens");
        assert!(
            (focus - 20.0).abs() < 1e-2,
            "weather lens must preserve interpolated wall distance ~20 m, got {focus}"
        );
    }

    #[test]
    fn terminal_destination_stays_put_during_zoom_even_when_the_route_is_done() -> anyhow::Result<()> {
        let dir = TempDir::new("terminal-camera");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
        let scene = preview.authored.clone().unwrap();
        let now = Instant::now();
        let mut travel = Travel::new(scene.views[0], 0, now);
        travel.select(&scene, 1, 2.1, now);
        preview.travel = Some(travel);
        preview.camera.bounds = Some([0., 40., 1600., 900.]);
        preview.camera.materials = Materials::Desktop;
        let target = Follow { zoom: 1.5, offset: Vec2::new(-220., -130.) };
        preview.camera.landing = Some(target);
        let from = Follow { zoom: 0.25, offset: Vec2::new(480., 310.) };
        preview.camera.fitted_view(from, None, None);
        let destination = preview.terminal_cameras().unwrap().destination.unwrap();
        for ms in [0, 800, 1800, 2100, 2400] {
            let travel = preview.travel.as_mut().unwrap();
            let frame = travel.advance(now + std::time::Duration::from_millis(ms));
            let distance = travel.focus_distance();
            preview.camera.sample = frame.map(|frame| (frame, distance));
            preview.camera.follow = preview.camera.session_view(target, now, ms as f32 / 2400.);
            let cameras = preview.terminal_cameras().unwrap();
            assert_eq!(cameras.destination, Some(destination));
            assert!((cameras.drawn.distance * preview.camera.follow.zoom - distance).abs() < 1e-4);
            if ms == 0 {
                let scenery = preview.camera.wall(frame.unwrap(), distance);
                assert!((cameras.drawn.distance - scenery.distance).abs() < 1e-4);
            }
            if ms == 2400 {
                assert_eq!(cameras.drawn, destination);
            }
        }
        Ok(())
    }

    #[test]
    fn snapshot_latency_does_not_advance_the_world_ahead_of_the_terminals() -> anyhow::Result<()> {
        let dir = TempDir::new("capture-clock");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
        let scene = preview.authored.clone().expect("bistro authored scene");
        let at = Instant::now();
        let mut travel = Travel::new(scene.views[0], 0, at);
        travel.select(&scene, 1, 2.1, at);
        let first = travel.advance(at).unwrap();
        preview.travel = Some(travel);
        let start = at + std::time::Duration::from_millis(125);
        preview.finish_session_capture(start);
        let travel = preview.travel.as_mut().unwrap();
        assert_eq!(travel.advance(start), Some(first));
        travel.advance(start + std::time::Duration::from_millis(16));
        assert!((travel.motion.elapsed() - 0.016).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn visible_memory_pressure_cancels_detail_but_keeps_the_base_stream() -> anyhow::Result<()> {
        let dir = TempDir::new("detail-pressure");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        for base in [false, true] {
            let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
            preview.camera.materials = Materials::Retained(1 << 24);
            preview.stream_base = base;
            let (tx, rx) = mpsc::sync_channel(1);
            preview.stream = Some(rx);
            preview.loading_zones.push("near.mesh".into());
            preview.resident_zones.push("far.mesh".into());
            preview.trim_visible_gpu();
            preview.trim_visible_gpu();
            assert!(preview.detail_suspended);
            assert!(preview.loading_zones.is_empty() && preview.resident_zones.is_empty());
            assert_eq!(tx.try_send(Completion::Finished(Ok(()), None)).is_ok(), base);
            preview.release_gpu();
            assert!(!preview.detail_suspended);
        }
        Ok(())
    }

    #[test]
    fn release_gpu_settles_in_flight_travel_to_destination() -> anyhow::Result<()> {
        let dir = TempDir::new("travel-blur");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
        let scene = preview.authored.clone().expect("bistro authored scene");
        let t0 = Instant::now();
        let mut travel = Travel::new(scene.views[0], 0, t0);
        travel.select(&scene, 1, 2.1, t0);
        preview.travel = Some(travel);
        assert!(preview.travelling());

        preview.release_gpu();
        assert!(!preview.travelling());
        assert_eq!(
            preview.travel.as_ref().unwrap().motion.frame(),
            scene.views[1].frame()
        );
        Ok(())
    }

    #[test]
    fn desktop_blur_keeps_the_loaded_world_and_its_flight() -> anyhow::Result<()> {
        // Graffitty only lowers the frame cap on focus out. A desktop blur
        // must not drop an authored world and stream it again.
        let dir = TempDir::new("inactive-world");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
        let scene = preview.authored.clone().expect("bistro authored scene");
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let (device, _) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let output = texture(&device, wgpu::TextureFormat::Rgba8Unorm, [4, 4], wgpu::TextureUsages::COPY_SRC);
        preview.gpu = Some(Gpu {
            last_post: None,
            last_dof: DofParams::default(),
            device: device.clone(), output: output.clone(), layer: gpui::LayerTexture::new(output.clone()),
            painted: true, target: None, post: None, renderer: None, camera: None,
        });
        let t0 = Instant::now();
        let mut travel = Travel::new(scene.views[0], 0, t0);
        travel.select(&scene, 1, 2.1, t0);
        preview.travel = Some(travel);

        preview.release_inactive_gpu();
        if cfg!(any(target_os = "ios", target_os = "android")) {
            // A phone leaving the screen frees the world and settles the flight.
            assert!(preview.gpu.is_none() && !preview.travelling());
        } else {
            let gpu = preview.gpu.as_ref().expect("desktop keeps the world's GPU state");
            assert!(gpu.painted && Rc::ptr_eq(&gpu.output, &output));
            assert!(preview.travelling(), "the flight continues behind another window");
        }
        Ok(())
    }

    #[test]
    fn unrouted_scene_cuts_safely_and_malformed_routes_are_rejected() {
        use super::super::session_transition::Mode;

        let views = sample_views_json(BISTRO_VIEWS, 1.1);
        let unrouted_doc = format!(r#"{{"views":[{views}]}}"#);
        let unrouted = parse_authored_scene(World::Bistro, unrouted_doc.as_bytes())
            .expect("unrouted views still parse");
        assert!(unrouted.routes.is_empty());
        assert!(unrouted.nav.is_none());

        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);
        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;
        let _ = step_space_traversal(
            Some(&unrouted),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(0),
            || 0,
            SessionSwitchState::Idle,
            false,
            t0,
        );
        // Without exported routes, session traversal cuts safely instead of clipping walls.
        let cut = step_space_traversal(
            Some(&unrouted),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(1),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            false,
            at(100),
        );
        assert_eq!(cut, 1);
        assert!(!travel.as_ref().unwrap().active());
        assert_eq!(travel.as_ref().unwrap().motion.frame(), unrouted.views[1].frame());

        // Reject empty route points, self-loops, and duplicate directed pairs.
        for bad_routes in [
            r#"[{"from":0,"to":1,"points":[]}]"#,
            r#"[{"from":0,"to":0,"points":[[1,2,3]]}]"#,
            r#"[{"from":0,"to":1,"points":[[1,2,3]]},{"from":0,"to":1,"points":[[4,5,6]]}]"#,
        ] {
            let doc = format!(r#"{{"views":[{views}],"routes":{bad_routes}}}"#);
            assert!(
                parse_authored_scene(World::Bistro, doc.as_bytes()).is_none(),
                "expected invalid routes to be rejected: {bad_routes}"
            );
        }
    }

    #[test]
    fn authored_traversal_keeps_scheduling_when_terminal_idle_and_stops_at_rest()
    -> anyhow::Result<()> {
        use super::super::needs_animation_frame_fallback;
        use super::super::session_transition::Mode;

        for (id, views_count) in [
            (World::Bistro, authored_view_count(World::Bistro)),
            (World::Custom("snowy-hill"), 10),
        ] {
            let dir = TempDir::new(&format!("idle-schedule-{}", id.path()));
            let views = sample_views_json(views_count, 1.15);
            let camera_json = format!(
                r#"{{"eye":{:?},"target":{:?},"fov_y":{},"near":{},"far":{},"views":[{views}],"routes":[{{"from":0,"to":1,"points":[[1.5,4,-5]]}},{{"from":1,"to":0,"points":[[1.5,4,-5]]}}]}}"#,
                DEFAULT_VIEW.eye,
                DEFAULT_VIEW.target,
                DEFAULT_VIEW.fov_y,
                DEFAULT_VIEW.near,
                DEFAULT_VIEW.far,
            );
            std::fs::write(dir.0.join("camera.json"), camera_json)?;
            std::fs::write(dir.0.join("init.lua"), folder_script(id, DEFAULT_VIEW))?;
            std::fs::write(dir.0.join(format!("{}.mesh", id.path())), b"GFT1")?;

            let mut preview = Preview::from_folder(id, dir.0.clone())?;
            assert_eq!(
                preview.authored.as_ref().expect("authored scene").views.len(),
                views_count,
            );
            assert_eq!(view_count(id, preview.authored.as_ref()), views_count);
            let t0 = Instant::now();
            let at = |ms| t0 + std::time::Duration::from_millis(ms);

            // Initial session bind snaps at rest: idle terminal schedules nothing.
            let _ = step_space_traversal(
                preview.authored.as_ref(),
                &mut preview.travel,
                &mut preview.session_anchored,
                &mut preview.pending_mobile_blend,
                Some(0),
                || 0,
                SessionSwitchState::Idle,
                false,
                t0,
            );
            assert!(!preview.travelling(), "{id:?}: anchored world must start at rest");
            assert!(!needs_animation_frame_fallback(false, false, false, preview.travelling(), false));
            assert!(!traversal_requests_frame(false, preview.travelling(), 0.5, 1.0));

            // Bind wait holds on departing view without spinning traversal scheduling.
            let _ = step_space_traversal(
                preview.authored.as_ref(),
                &mut preview.travel,
                &mut preview.session_anchored,
                &mut preview.pending_mobile_blend,
                Some(1),
                || 0,
                SessionSwitchState::WaitingForBind,
                false,
                at(20),
            );
            assert!(!preview.travelling(), "{id:?}: bind wait must stay held");
            assert!(!needs_animation_frame_fallback(false, false, false, preview.travelling(), false));

            // Session switch binds -> traversal starts; even with idle terminal and no active
            // session/tab transition overlay, fallback + canvas frame scheduling stay armed.
            let _ = step_space_traversal(
                preview.authored.as_ref(),
                &mut preview.travel,
                &mut preview.session_anchored,
                &mut preview.pending_mobile_blend,
                Some(1),
                || 0,
                SessionSwitchState::Running(Mode::FlyAwayAndIn),
                false,
                at(100),
            );
            assert!(preview.travelling(), "{id:?}: flight must start on bind");
            assert!(needs_animation_frame_fallback(false, false, false, preview.travelling(), false));

            // Mid-flight after session flight retired (e.g. tab switch finished): still armed.
            let _ = step_space_traversal(
                preview.authored.as_ref(),
                &mut preview.travel,
                &mut preview.session_anchored,
                &mut preview.pending_mobile_blend,
                Some(1),
                || 2,
                SessionSwitchState::Idle,
                false,
                at(900),
            );
            let was_travelling = preview.travelling();
            assert!(was_travelling);
            assert!(preview.travel.as_mut().unwrap().advance(at(900)).is_some());
            assert!(preview.travelling());
            assert!(needs_animation_frame_fallback(false, false, false, preview.travelling(), false));
            assert!(traversal_requests_frame(was_travelling, preview.travelling(), 0.5, 1.0));

            // Render advances first. A skipped paint cannot request its own settle frame.
            preview.sample_travel(at(2300));
            assert!(preview.camera.sample.is_none());
            assert!(!preview.travelling(), "{id:?}: flight must be at rest after landing");
            assert!(needs_animation_frame_fallback(false, false, false, preview.travel_frame(), false));
            assert!(traversal_requests_frame(preview.camera.travelled, preview.travelling(), 0.5, 1.0));
            assert!(!traversal_requests_frame(preview.camera.travelled, preview.travelling(), 1.0, 1.0));

            // No paint between samples. The fallback retires on the next render.
            preview.sample_travel(at(2320));
            let was_travelling = preview.camera.travelled;
            assert!(!needs_animation_frame_fallback(false, false, false, preview.travel_frame(), false));
            assert!(!traversal_requests_frame(was_travelling, preview.travelling(), 0.5, 1.0));
        }
        Ok(())
    }

    #[test]
    fn keep_width_fov_matches_reference_on_portrait_and_landscape() {
        let bistro_fov_x = 65f32.to_radians();
        let authored = AuthoredView {
            eye: [-14.12, 2.62, -7.16],
            target: [-10.0, 2.62, -4.0],
            fov_x: bistro_fov_x,
            near: 0.05,
            far: 500.0,
        };
        for aspect in [9.0 / 19.5, 16.0 / 9.0] {
            let mut pose = CameraPose {
                eye: [0.; 3],
                target: [0.; 3],
                fov_y: Some(1.0),
                roll: 0.,
            };
            let mut clip = View {
                eye: [0.; 3],
                target: [0.; 3],
                fov_y: 1.0,
                near: 0.1,
                far: 100.0,
            };
            apply_authored_view(&mut pose, &mut clip, authored, aspect);
            assert_eq!(pose.eye, authored.eye);
            assert_eq!(pose.target, authored.target);
            assert_eq!(clip.near, authored.near);
            assert_eq!(clip.far, authored.far);
            let fov_y = pose.fov_y.expect("fov_y set");
            let recovered_fov_x = 2.0 * ((fov_y * 0.5).tan() * aspect).atan();
            assert!(
                (recovered_fov_x - bistro_fov_x).abs() < 1e-4,
                "aspect {aspect}: recovered {recovered_fov_x} vs authored {bistro_fov_x}"
            );
        }
    }

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "gft-world-preview-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp world folder");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder_script(id: World, view: View) -> String {
        format!("world.configure(world.read_json('camera.json'))\n{}", script(id, view))
    }

    fn write_sample_world_folder(dir: &std::path::Path, id: World, view: View) {
        let views = sample_views_json(authored_view_count(id), 1.15);
        let camera_json = format!(
            r#"{{"eye":{:?},"target":{:?},"fov_y":{},"near":{},"far":{},"views":[{views}]}}"#,
            view.eye, view.target, view.fov_y, view.near, view.far
        );
        std::fs::write(dir.join("camera.json"), camera_json).expect("write camera.json");
        std::fs::write(dir.join("init.lua"), folder_script(id, view)).expect("write init.lua");
        std::fs::write(dir.join(format!("{}.mesh", id.path())), b"GFT1")
            .expect("write mesh placeholder");
        if let World::Custom(name) = id {
            write_manifest(dir, name, "*");
        }
    }

    /// A personal world's `world.json`: `name` is display text only.
    fn write_manifest(dir: &std::path::Path, id: &str, engines: &str) {
        let manifest = serde_json::json!({"id": id, "name": "Sample World", "version": "1.0.0",
            "engines": {"graffitty": engines}});
        std::fs::write(dir.join("world.json"), manifest.to_string()).expect("write world.json");
    }

    /// A `world.json` listing `presets` (`[(id, entry)]`); the first is the default.
    fn write_preset_manifest(dir: &std::path::Path, id: &str, presets: &[(&str, &str)]) {
        let presets: Vec<_> = presets
            .iter()
            .map(|(preset, entry)| serde_json::json!({"id": preset, "name": preset.to_uppercase(), "entry": entry}))
            .collect();
        let manifest = serde_json::json!({"id": id, "name": "Sample World", "version": "1.0.0",
            "engines": {"graffitty": "*"}, "presets": presets});
        std::fs::write(dir.join("world.json"), manifest.to_string()).expect("write world.json");
    }

    /// The eye a loaded world's script sets on its first tick.
    fn loaded_eye(assets: FolderAssets) -> anyhow::Result<[f32; 3]> {
        let mut runtime = assets.world;
        runtime.tick(0., 1.)?;
        Ok(runtime.camera().expect("a scripted camera").eye)
    }

    #[test]
    fn preset_entries_are_plain_lowercase_lua_names() {
        let long = format!("{}.lua", "n".repeat(251));
        for entry in ["init.lua", "night.lua", "snow-2_b.lua", "2night.v2.lua", long.as_str()] {
            assert!(safe_entry(entry), "{entry}");
        }
        assert!(!safe_entry(&format!("{}.lua", "n".repeat(252))), "over 255 bytes");
        for entry in ["", ".lua", ".night.lua", "-night.lua", "_night.lua", "Night.lua", "night.LUA", "night", "../night.lua", "a/night.lua",
            "a\\night.lua", "/night.lua", "night.lua.txt", "night .lua"] {
            assert!(!safe_entry(entry), "{entry:?}");
        }
    }

    /// A preset runs its own entry; the base world runs the first preset;
    /// an unknown preset or unsafe entry never runs anything.
    #[test]
    fn a_managed_world_loads_the_chosen_preset_entry() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let base = World::Custom("harbor");
        let dir = TempDir::new("managed-presets");
        let folder = dir.0.join("custom/harbor");
        std::fs::create_dir_all(&folder)?;
        write_sample_world_folder(&folder, base, DEFAULT_VIEW);
        let (day, night) = (View { eye: [1., 2., 3.], ..DEFAULT_VIEW }, View { eye: [7., 8., 9.], ..DEFAULT_VIEW });
        std::fs::write(folder.join("init.lua"), script(base, day))?;
        std::fs::write(folder.join("night.lua"), script(base, night))?;
        write_preset_manifest(&folder, "harbor", &[("day", "init.lua"), ("night", "night.lua")]);
        let load = |id| folder_assets_with(id, &folder, Some(&dir.0), allow);
        assert_eq!(loaded_eye(load(base)?)?, day.eye, "the first preset is the default");
        assert_eq!(loaded_eye(load(World::Preset("harbor", "day"))?)?, day.eye);
        assert_eq!(loaded_eye(load(World::Preset("harbor", "night"))?)?, night.eye);
        assert!(load(World::Preset("harbor", "dusk")).is_err(), "an unlisted preset never loads");
        // The default can be a preset's own entry too.
        write_preset_manifest(&folder, "harbor", &[("night", "night.lua"), ("day", "init.lua")]);
        assert_eq!(loaded_eye(load(base)?)?, night.eye);
        // Unsafe or missing entries fail before any script runs.
        std::fs::write(folder.join("init.lua"), "error('archive code executed')")?;
        for entry in ["../night.lua", "missing.lua", "Night.lua"] {
            write_preset_manifest(&folder, "harbor", &[("night", entry)]);
            let error = format!("{:#}", load(base).err().expect("refused"));
            assert!(!error.contains("archive code executed"), "{entry}: {error}");
        }
        #[cfg(unix)]
        {
            let other = TempDir::new("managed-presets-outside");
            std::fs::write(other.0.join("night.lua"), script(base, night))?;
            std::fs::remove_file(folder.join("night.lua"))?;
            std::os::unix::fs::symlink(other.0.join("night.lua"), folder.join("night.lua"))?;
            write_preset_manifest(&folder, "harbor", &[("night", "night.lua")]);
            assert!(load(base).is_err(), "an entry linking outside its folder never runs");
        }
        Ok(())
    }

    /// A configured desktop folder needs no `world.json`; with one, its
    /// presets choose the entry the same way.
    #[test]
    fn a_configured_folder_loads_without_a_manifest_and_honours_presets() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let base = World::Custom("harbor");
        let dir = TempDir::new("configured-presets");
        write_sample_world_folder(&dir.0, base, DEFAULT_VIEW);
        std::fs::remove_file(dir.0.join("world.json"))?;
        let (day, night) = (View { eye: [1., 2., 3.], ..DEFAULT_VIEW }, View { eye: [7., 8., 9.], ..DEFAULT_VIEW });
        std::fs::write(dir.0.join("init.lua"), script(base, day))?;
        std::fs::write(dir.0.join("night.lua"), script(base, night))?;
        assert_eq!(loaded_eye(folder_assets_with(base, &dir.0, None, allow)?)?, day.eye);
        assert!(folder_assets_with(World::Preset("harbor", "night"), &dir.0, None, allow).is_err(), "no manifest, no presets");
        write_preset_manifest(&dir.0, "harbor", &[("day", "init.lua"), ("night", "night.lua")]);
        assert_eq!(loaded_eye(folder_assets_with(World::Preset("harbor", "night"), &dir.0, None, allow)?)?, night.eye);
        assert_eq!(loaded_eye(folder_assets_with(base, &dir.0, None, allow)?)?, day.eye);
        Ok(())
    }

    /// A personal import checks every preset entry in the import sandbox.
    #[test]
    fn a_personal_import_validates_every_preset_entry() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let base = World::Custom("harbor");
        let dir = TempDir::new("import-presets");
        write_sample_world_folder(&dir.0, base, DEFAULT_VIEW);
        std::fs::write(dir.0.join("night.lua"), script(base, DEFAULT_VIEW))?;
        write_preset_manifest(&dir.0, "harbor", &[("day", "init.lua"), ("night", "night.lua")]);
        validate_import_with("harbor", &dir.0, allow)?;
        std::fs::write(dir.0.join("night.lua"), "function update( broken")?;
        assert!(validate_import_with("harbor", &dir.0, allow).is_err(), "a broken preset fails the import");
        std::fs::write(dir.0.join("night.lua"), "local f = io.open\nfunction update() end")?;
        assert!(validate_import_with("harbor", &dir.0, allow).is_err(), "a preset gets no host globals");
        std::fs::remove_file(dir.0.join("night.lua"))?;
        assert!(validate_import_with("harbor", &dir.0, allow).is_err(), "a missing entry fails the import");
        // Root init.lua stays required even when no preset names it.
        std::fs::write(dir.0.join("night.lua"), script(base, DEFAULT_VIEW))?;
        write_preset_manifest(&dir.0, "harbor", &[("night", "night.lua")]);
        validate_import_with("harbor", &dir.0, allow)?;
        std::fs::remove_file(dir.0.join("init.lua"))?;
        assert!(validate_import_with("harbor", &dir.0, allow).is_err());
        Ok(())
    }

    /// A preset is its base world everywhere but its entry: Bistro's
    /// presets keep Bistro's grade and nine views, and a preset is its own
    /// world for every per-world cache.
    #[test]
    fn a_preset_uses_its_base_world_but_is_a_distinct_world() {
        let night = World::Preset("bistro", "night");
        assert_eq!(night.base(), World::Bistro);
        assert_eq!(night.path(), "bistro");
        assert_ne!(night, World::Bistro);
        assert!(post_params(night).is_some());
        assert_eq!(authored_view_count(night), BISTRO_VIEWS);
        assert_eq!(view_count(night, None), BISTRO_VIEWS);
        assert!(managed_world(night, |_| false));
        let dir = std::path::Path::new("/managed");
        assert_eq!(managed_folder(dir, night), dir.join("bistro"));
        assert_eq!(managed_folder(dir, World::Preset("harbor", "night")), dir.join("custom").join("harbor"));
    }

    /// After an app upgrade a managed personal world whose `world.json` is
    /// missing, names another world or needs another app version never runs.
    #[test]
    fn managed_custom_worlds_check_world_json_before_running() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let id = World::Custom("harbor");
        let dir = TempDir::new("managed-manifest");
        let folder = dir.0.join("custom/harbor");
        std::fs::create_dir_all(&folder)?;
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        folder_assets_with(id, &folder, Some(&dir.0), allow)?;
        validate_import_with("harbor", &folder, allow)?;
        let script = folder.join("init.lua");
        let ran = "error('archive code executed')";
        std::fs::write(&script, ran)?;
        let refused = |dir: &std::path::Path| -> anyhow::Result<()> {
            for error in [
                folder_assets_with(id, &folder, Some(dir), allow).err().map(|e| format!("{e:#}")),
                validate_import_with("harbor", &folder, allow).err().map(|e| e.to_string()),
            ] {
                let error = error.expect("refused");
                assert!(!error.contains("archive code executed"), "{error}");
            }
            Ok(())
        };
        std::fs::remove_file(folder.join("world.json"))?;
        refused(&dir.0)?;
        write_manifest(&folder, "pier", "*");
        refused(&dir.0)?;
        write_manifest(&folder, "harbor", ">=999.0.0");
        refused(&dir.0)?;
        std::fs::write(folder.join("world.json"), "{")?;
        refused(&dir.0)?;
        // The display name never replaces the id.
        write_manifest(&folder, "Harbor", "*");
        refused(&dir.0)?;
        #[cfg(unix)]
        {
            let other = TempDir::new("managed-manifest-outside");
            write_manifest(&other.0, "harbor", "*");
            std::fs::remove_file(folder.join("world.json"))?;
            std::os::unix::fs::symlink(other.0.join("world.json"), folder.join("world.json"))?;
            refused(&dir.0)?;
            std::fs::remove_file(folder.join("world.json"))?;
        }
        // A configured desktop folder outside the managed folder needs none.
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        std::fs::remove_file(folder.join("world.json"))?;
        folder_assets_with(id, &folder, None, allow)?;
        Ok(())
    }

    #[test]
    fn running_preview_survives_manifest_edit_or_removal_after_load() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let id = World::Custom("harbor");
        let dir = TempDir::new("preview-survives-disk-edit");
        let folder = dir.0.join("custom/harbor");
        std::fs::create_dir_all(&folder)?;
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(id, folder.clone())?;
        preview.world.tick(0., 1.)?;
        assert_eq!(preview.id, id);
        assert_eq!(preview.world.camera().expect("initial camera").eye, DEFAULT_VIEW.eye);

        // Editing world.json on disk cannot rename or break the running preview,
        // while a fresh managed load refuses the tampered manifest.
        std::fs::write(folder.join("world.json"), r#"{"id":"replacement"}"#)?;
        assert_eq!(preview.id, id);
        preview.world.tick(0.016, 1.)?;
        assert_eq!(
            preview.world.camera().expect("camera after manifest edit").eye,
            DEFAULT_VIEW.eye
        );
        assert!(
            folder_assets_with(id, &folder, Some(&dir.0), allow).is_err(),
            "reloading a managed world with a tampered manifest must fail"
        );

        // Removing world.json, camera.json and init.lua on disk still lets the loaded
        // runtime tick cleanly, while reloading fails.
        std::fs::remove_file(folder.join("world.json"))?;
        std::fs::remove_file(folder.join("camera.json"))?;
        std::fs::remove_file(folder.join("init.lua"))?;
        preview.world.tick(0.032, 1.)?;
        assert_eq!(
            preview.world.camera().expect("camera after file removal").eye,
            DEFAULT_VIEW.eye
        );
        assert!(
            folder_assets_with(id, &folder, Some(&dir.0), allow).is_err(),
            "reloading after manifest and script removal must fail"
        );
        Ok(())
    }

    #[test]
    fn camera_rejects_non_finite_or_degenerate_poses() {
        let pose = |eye: &str, target: &str, far: &str| {
            format!(r#"{{"eye":{eye},"target":{target},"fov_y":1.0,"near":0.1,"far":{far}}}"#)
        };
        assert!(parse_camera(pose("[1,2,3]", "[0,0,0]", "100").as_bytes()).is_ok());
        for json in [
            // 1e39 narrows to an infinite f32.
            pose("[1e39,2,3]", "[0,0,0]", "100"),
            pose("[1,2,3]", "[0,-1e39,0]", "100"),
            pose("[1,2,3]", "[0,0,0]", "1e39"),
            pose("[1,2,3]", "[1,2,3]", "100"),
        ] {
            assert!(parse_camera(json.as_bytes()).is_err(), "{json}");
        }
    }

    #[test]
    fn malformed_config_from_catalog_lua_fails_selection() -> anyhow::Result<()>
    {
        let dir = TempDir::new("catalog-camera");
        let folder = dir.0.join("bistro");
        std::fs::create_dir(&folder)?;
        write_sample_world_folder(&folder, World::Bistro, DEFAULT_VIEW);
        assert!(folder_assets(World::Bistro, &folder, Some(&dir.0)).is_ok());
        // Listed, so the settings card can still remove it, but never selected.
        std::fs::write(
            folder.join("camera.json"),
            r#"{"eye":[1e39,0,0],"target":[0,0,0],"fov_y":1.0,"near":0.1,"far":100}"#,
        )?;
        assert!(installed_at(World::Bistro, &folder));
        let error = folder_assets(World::Bistro, &folder, Some(&dir.0))
            .err()
            .expect("non-finite eye");
        assert!(error.to_string().contains("finite eye"), "{error}");
        // Oversized JSON is rejected only when Lua actually asks to read it.
        let mut oversized = vec![b' '; (1 << 20) + 1];
        oversized[..2].copy_from_slice(b"{}");
        std::fs::write(folder.join("camera.json"), &oversized)?;
        assert!(installed_at(World::Bistro, &folder));
        let error = folder_assets(World::Bistro, &folder, Some(&dir.0))
            .err()
            .expect("oversized camera.json read by Lua");
        assert!(format!("{error:#}").contains("1 MiB"), "{error:#}");
        let import_error = validate_import("bistro", &folder)
            .expect_err("oversized camera.json read during import validation");
        assert!(import_error.to_string().contains("1 MiB"), "{import_error}");
        // camera.json is optional: a script that never reads it still loads and validates.
        std::fs::write(folder.join("init.lua"), script(World::Bistro, DEFAULT_VIEW))?;
        assert!(folder_assets(World::Bistro, &folder, Some(&dir.0)).is_ok());
        validate_import("bistro", &folder)?;
        std::fs::remove_file(folder.join("camera.json"))?;
        assert!(installed_at(World::Bistro, &folder));
        assert!(folder_assets(World::Bistro, &folder, Some(&dir.0)).is_ok());
        validate_import("bistro", &folder)?;
        Ok(())
    }

    #[test]
    fn listing_checks_presence_and_leaves_validation_to_selection() -> anyhow::Result<()> {
        let dir = TempDir::new("listing");
        let id = World::Bistro;
        std::fs::write(dir.0.join("init.lua"), "error('listing ran the script')")?;
        assert!(installed_at(World::Custom("moon"), &dir.0));
        assert!(!installed_at(id, &dir.0));
        std::fs::write(dir.0.join("camera.json"), "invalid")?;
        std::fs::write(dir.0.join("bistro.mesh"), b"GFT1")?;
        assert!(installed_at(id, &dir.0));
        assert!(load_folder_assets(id, &dir.0).is_err());
        std::fs::remove_file(dir.0.join("bistro.mesh"))?;
        assert!(!installed_at(id, &dir.0));
        Ok(())
    }

    #[test]
    fn a_runaway_update_stops_only_its_scene_and_reports_once() -> anyhow::Result<()> {
        let dir = TempDir::new("runaway");
        let init = dir.0.join("init.lua");
        let id = World::Custom("runaway");
        std::fs::write(&init, "function update() while true do end end")?;
        let mut preview = Preview::from_folder(id, dir.0.clone())?;
        let error = preview.world.tick(0., 1.).unwrap_err();
        preview.stop(error.into());
        let mut scene = Some(Rc::new(RefCell::new(preview)));
        let message = Preview::remove_failed(&mut scene).unwrap();
        assert!(message.contains("update budget"), "{message}");
        assert!(scene.is_none());
        assert!(Preview::remove_failed(&mut scene).is_none());
        std::fs::write(&init, "function update() end")?;
        Preview::from_folder(id, dir.0.clone())?.world.tick(0., 1.)?;
        Ok(())
    }

    /// `world.json` declares a setting; the script reads it and hears changes.
    #[test]
    fn a_folder_world_reads_its_declared_settings_and_follows_changes() -> anyhow::Result<()> {
        use graffitty_world_core::settings::Value;
        let dir = TempDir::new("declared-settings");
        write_manifest(&dir.0, "garden", "*");
        let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.0.join("world.json"))?)?;
        manifest["settings"] = serde_json::json!({"deck.height": {"type": "number", "default": 1, "max": 5}});
        std::fs::write(dir.0.join("world.json"), manifest.to_string())?;
        std::fs::write(dir.0.join("init.lua"), "local height = world.settings.deck.height\n\
            function settings_changed(key) if key == 'deck.height' then height = world.settings.deck.height end end\n\
            function update(frame, scene) scene:surface('deck', {0, height, -5}) end")?;
        let id = World::Custom("garden");
        let chosen = |height: f64| Values::from([("deck.height".to_owned(), Value::Number(height))]);
        let height = |preview: &mut Preview| -> anyhow::Result<f32> {
            preview.world.tick(0., 1.)?;
            Ok(preview.world.surfaces()["deck"].position[1])
        };
        assert_eq!(height(&mut Preview::from_folder(id, dir.0.clone())?)?, 1.);
        let device = Device { settings: chosen(3.), ..device_profile() };
        let mut preview = Preview::folder_for(id, dir.0.clone(), &device)?;
        assert_eq!(height(&mut preview)?, 3.);
        assert!(preview.world.set_settings(&preview.settings.resolve(&chosen(4.))));
        assert_eq!(height(&mut preview)?, 4.);
        // A value the world refuses falls back to the default.
        assert!(preview.world.set_settings(&preview.settings.resolve(&chosen(9.))));
        assert_eq!(height(&mut preview)?, 1.);
        Ok(())
    }

    #[test]
    fn custom_folder_discovers_only_init_and_executes_on_selection() -> anyhow::Result<()> {
        let dir = TempDir::new("custom");
        let id = World::Custom("evening");
        std::fs::write(dir.0.join("world.lua"), "function update() end")?;
        assert!(load_folder_view(id, &dir.0).is_err());
        let init = dir.0.join("init.lua");
        std::fs::write(&init, "error('executed')")?;
        assert!(installed_at(id, &dir.0));
        assert!(Preview::from_folder(id, dir.0.clone()).is_err());
        std::fs::write(
            &init,
            "function update(frame, scene) scene:surface('deck',{0,1,-5}) end",
        )?;
        let mut preview = Preview::from_folder(id, dir.0.clone())?;
        assert!(preview.props.is_some());
        preview.world.tick(0., 1.)?;
        assert_eq!(preview.world.surfaces()["deck"].position, [0., 1., -5.]);
        assert!(preview.world.request().is_none());
        Ok(())
    }

    #[test]
    fn custom_folder_loads_a_local_glb_without_a_landscape() -> anyhow::Result<()> {
        let dir = TempDir::new("props");
        let id = World::Custom("harbor");
        std::fs::create_dir(dir.0.join("props"))?;
        std::fs::write(
            dir.0.join("props/tower.glb"),
            include_bytes!("../world-bevy/examples/courtyard/tower.glb"),
        )?;
        std::fs::write(
            dir.0.join("init.lua"),
            "function update(frame, scene) scene:prop('spire','props/tower.glb',{1,2,-5}) end",
        )?;
        let mut preview = Preview::from_folder(id, dir.0.clone())?;
        assert!(preview.props.is_some());
        preview.world.tick(0., 1.)?;
        let request = preview.world.request().expect("prop requested");
        let prop = load_prop(&dir.0, &request.asset)?;
        preview.world.complete(request, Ok(prop))?;
        assert_eq!(preview.world.scene().position("spire"), Some([1., 2., -5.]));
        Ok(())
    }

    #[test]
    fn custom_landscape_accepts_optional_camera() -> anyhow::Result<()> {
        let dir = TempDir::new("landscape");
        let id = World::Custom("coast");
        write_sample_world_folder(&dir.0, id, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(id, dir.0.clone())?;
        assert!(preview.props.is_none());
        preview.world.tick(0., 1.)?;
        assert_eq!(preview.world.request().unwrap().asset, "coast.mesh");
        std::fs::remove_file(dir.0.join("camera.json"))?;
        std::fs::write(dir.0.join("init.lua"), script(id, DEFAULT_VIEW))?;
        assert_eq!(Preview::from_folder(id, dir.0.clone())?.view, DEFAULT_VIEW);
        Ok(())
    }

    #[test]
    fn load_prop_rejects_parent_and_absolute_paths() -> anyhow::Result<()> {
        let dir = TempDir::new("prop-paths");
        let root = dir.0.join("world");
        std::fs::create_dir_all(root.join("props"))?;
        let outside = dir.0.join("outside.glb");
        std::fs::write(&outside, "outside")?;
        for path in ["../outside.glb", "props/../../outside.glb", outside.to_str().unwrap()] {
            let error = load_prop(&root, path).unwrap_err();
            assert!(error.to_string().contains("escapes its folder"), "{error}");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn world_files_reject_symlink_escapes() -> anyhow::Result<()> {
        let dir = TempDir::new("symlink");
        let other = TempDir::new("outside");
        std::fs::write(other.0.join("init.lua"), "function update() end")?;
        std::os::unix::fs::symlink(other.0.join("init.lua"), dir.0.join("init.lua"))?;
        assert!(Preview::from_folder(World::Custom("alias"), dir.0.clone()).is_err());
        std::fs::write(other.0.join("mesh.glb"), "outside")?;
        std::os::unix::fs::symlink(&other.0, dir.0.join("props"))?;
        let error = load_prop(&dir.0, "props/mesh.glb").unwrap_err();
        assert!(error.to_string().contains("escapes its folder"));
        Ok(())
    }

    #[test]
    fn catalog_world_uses_the_bounded_package_script() -> anyhow::Result<()> {
        let dir = TempDir::new("catalog");
        let folder = dir.0.join("bistro");
        std::fs::create_dir(&folder)?;
        write_sample_world_folder(&folder, World::Bistro, DEFAULT_VIEW);
        // Verify the bounded sandbox at startup and update without external fixtures.
        let sandbox_check = "assert(io == nil and os == nil and require == nil)\n";
        let sandboxed = format!(
            "{sandbox_check}{}",
            folder_script(World::Bistro, DEFAULT_VIEW).replace(
                "function update(frame, scene)\n",
                &format!("function update(frame, scene)\n    {sandbox_check}"),
            ),
        );
        std::fs::write(folder.join("init.lua"), sandboxed)?;
        let assets = folder_assets(World::Bistro, &folder, Some(&dir.0))?;
        let mut runtime = assets.world;
        runtime.tick(0., 1.)?;
        assert_eq!(runtime.request().unwrap().asset, "bistro.mesh");
        assert!(folder_assets(World::Custom("alias"), &folder, Some(&dir.0)).is_err());
        #[cfg(unix)]
        {
            let other = TempDir::new("catalog-alias");
            let alias = other.0.join("bistro");
            std::os::unix::fs::symlink(&folder, &alias)?;
            let mut alias_assets = folder_assets(World::Bistro, &alias, Some(&dir.0))?;
            assert_eq!(alias_assets.view, assets.view);
            alias_assets.world.tick(0., 1.)?;
            assert_eq!(alias_assets.world.request().unwrap().asset, "bistro.mesh");
        }
        // Host globals stay unavailable under the catalog sandbox for both the folder and its alias.
        std::fs::write(folder.join("init.lua"), "local f = io.open\nfunction update() end")?;
        assert!(folder_assets(World::Bistro, &folder, Some(&dir.0)).is_err());
        #[cfg(unix)]
        {
            let other = TempDir::new("catalog-alias-host");
            let alias = other.0.join("bistro");
            std::os::unix::fs::symlink(&folder, &alias)?;
            assert!(folder_assets(World::Bistro, &alias, Some(&dir.0)).is_err());
        }
        Ok(())
    }

    #[test]
    fn an_imported_world_is_a_custom_world_with_snow_from_its_own_files() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "snowy-hill";
        let id = World::Custom("snowy-hill");
        let dir = TempDir::new("managed-snowy-hill");
        let folder = dir.0.join("custom/snowy-hill");
        std::fs::create_dir_all(&folder)?;
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        let assets = folder_assets_with(id, &folder, Some(&dir.0), allow)?;
        let mut runtime = assets.world;
        runtime.tick(0., 1.)?;
        assert_eq!(runtime.request().unwrap().asset, "snowy-hill.mesh");
        // Snow only when the package brings its atlas, never by name.
        assert!(!snowy(Some(&folder)));
        std::fs::write(folder.join("snow-sprites.bin"), sample_snow_atlas())?;
        assert!(snowy(Some(&folder)));
        assert!(!snowy(None));
        // Bistro is the only catalog world.
        assert_eq!(catalog_world("bistro"), Some(World::Bistro));
        assert_eq!(catalog_world("snowy-hill"), None);
        assert_eq!(catalog_world("moon"), None);
        Ok(())
    }

    /// A custom world never loads from the catalog layout, `<dir>/<id>`.
    #[test]
    fn a_custom_world_never_loads_from_the_catalog_layout() -> anyhow::Result<()> {
        let id = World::Custom("snowy-hill");
        let dir = TempDir::new("managed-catalog-layout");
        let folder = dir.0.join("snowy-hill");
        std::fs::create_dir(&folder)?;
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        std::fs::write(folder.join("init.lua"), "error('archive code executed')")?;
        let error = folder_assets_with(id, &folder, Some(&dir.0), |_| true)
            .err()
            .expect("a custom world outside custom/ is not managed");
        assert!(error.to_string().contains("unknown catalog world"), "{error}");
        Ok(())
    }

    #[test]
    fn external_world_terminal_mode_keeps_landscape_and_uses_device_budget() -> anyhow::Result<()> {
        let dir = TempDir::new("terminal-mode");
        let id = World::Custom("harbor");
        write_sample_world_folder(&dir.0, id, DEFAULT_VIEW);
        for (mode, flat) in [("nil", false), ("'2d'", true), ("'3d'", false)] {
            let source = format!(r#"
                local config = world.read_json("camera.json")
                config.terminal = {mode}
                config.terrain = {{mobile_texture_size=256, texture_compression=world.device.mobile}}
                world.configure(config)
                function update(frame, scene) scene:load("landscape", "harbor.mesh") end
            "#);
            std::fs::write(dir.0.join("init.lua"), source)?;
            let preview = Preview::from_folder(id, dir.0.clone())?;
            assert_eq!(preview.flat_terminal(), flat);
            assert!(preview.id.is_scenery());
            assert_eq!(preview.terrain.texture_compression, cfg!(any(target_os="ios", target_os="android")));
            assert_eq!(material_texture_side(Materials::Streamed, &preview.terrain, None), Some(256));
            assert_eq!(material_texture_side(Materials::Desktop, &preview.terrain, None), None);
        }
        Ok(())
    }

    #[test]
    fn imported_terrain_selects_only_local_detail_files() -> anyhow::Result<()> {
        let dir = TempDir::new("detail");
        let id = World::Custom("harbor");
        let allow: fn(&str) -> bool = |id| id == "harbor";
        write_sample_world_folder(&dir.0, id, DEFAULT_VIEW);
        let source = r#"
            world.configure({terrain={
                mobile_texture_size=256, texture_compression=false, max_distance=90,
                occluders={{min={1,2,3}, max={2,3,4}}},
                zones={{center={0,0,0}, bounds={min={-2,-1,-3}, max={2,1,3}}, lod={
                    {distance=10, mesh="near.mesh"},
                    {distance=40, mesh="far.mesh"},
                }}}
            }})
            function update(frame, scene) scene:load("landscape","harbor.mesh") end
        "#;
        std::fs::write(dir.0.join("init.lua"), source)?;
        assert!(validate_import_with("harbor", &dir.0, allow).is_err());
        for name in ["near.mesh", "far.mesh"] {
            std::fs::write(dir.0.join(name), b"GFT1")?;
        }
        validate_import_with("harbor", &dir.0, allow)?;
        let world = Runtime::from_imported_source(source, &Device::new(true), &dir.0)?;
        let policy = terrain_config(&world, &dir.0, "harbor")?;
        assert!(Terrain::default().texture_compression);
        assert!(!policy.texture_compression);
        assert_eq!(policy.zones[0].bounds.unwrap().max, [2., 1., 3.]);
        let inverted = source.replace("max={2,1,3}", "max={-3,1,3}");
        std::fs::write(dir.0.join("init.lua"), inverted)?;
        assert!(validate_import_with("harbor", &dir.0, allow).is_err());
        assert_eq!(policy.select([0.;3], &[]), ["near.mesh"]);
        assert_eq!(policy.select([20.,0.,0.], &[]), ["far.mesh"]);
        assert!(policy.select([50.,0.,0.], &[]).is_empty());
        for bad in ["../x.mesh", "/x.mesh", "harbor.mesh", "far.mesh"] {
            std::fs::write(dir.0.join("init.lua"), source.replace("near.mesh", bad))?;
            assert!(validate_import_with("harbor", &dir.0, allow).is_err());
        }
        Ok(())
    }

    fn two_zone_terrain() -> Terrain {
        serde_json::from_value(serde_json::json!({"zones": [
            {"center": [0., 0., 0.], "lod": [
                {"mesh": "near.mesh", "distance": 10.},
                {"mesh": "far.mesh", "distance": 40.},
            ]},
            {"center": [100., 0., 0.], "lod": [{"mesh": "east.mesh", "distance": 100.}]},
        ]}))
        .unwrap()
    }

    #[test]
    fn bounded_zones_wait_for_the_view_that_draws_them() {
        let zones = |min: [f32; 3]| serde_json::json!({"zones": [
            {"center": [3.5, 0., 0.5], "lod": [{"mesh": "east.mesh", "distance": 100.}],
             "bounds": {"min": min, "max": [4., 0.5, 0.8]}},
            {"center": [0., 0., 0.5], "lod": [{"mesh": "open.mesh", "distance": 100.}]},
        ]});
        let terrain: Terrain = serde_json::from_value(zones([3., -0.5, 0.2])).unwrap();
        terrain.validate("base.mesh").unwrap();
        let unordered: Terrain = serde_json::from_value(zones([5., -0.5, 0.2])).unwrap();
        assert!(unordered.validate("base.mesh").is_err());
        let identity = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        let mut toward = identity;
        toward[12] = -3.5;
        let eye = [0., 0., -10.];
        // Out of view: only the bounded zone waits; distance alone loads both.
        let away = Visibility::new(identity, Some(eye), &terrain);
        assert_eq!(usable_zones(&terrain, eye, &[], &[], Some(&away)), ["open.mesh"]);
        assert_eq!(usable_zones(&terrain, eye, &[], &[], None), ["east.mesh", "open.mesh"]);
        // The gate's next selection for a view that shows it loads it.
        let toward = Visibility::new(toward, Some(eye), &terrain);
        assert_eq!(usable_zones(&terrain, eye, &[], &[], Some(&toward)), ["east.mesh", "open.mesh"]);
    }

    #[test]
    fn a_failed_zone_upgrade_keeps_resident_detail_and_is_not_retried() {
        let terrain = two_zone_terrain();
        let strings = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let mut resident = strings(&["far.mesh", "east.mesh"]);
        let mut broken = Vec::new();
        let eye = [1., 0., 0.];
        let (mut loads, mut publishes) = (0, 0);
        for _frame in 0..100 {
            // The paint gate: stream only when the usable selection differs.
            let names = usable_zones(&terrain, eye, &resident, &broken, None);
            if names == resident {
                continue;
            }
            loads += 1;
            let mut loading = names;
            // near.mesh is unreadable; every other file loads.
            let failure = if loading.iter().any(|n| n == "near.mesh") { Err(Some("near.mesh")) } else { Ok(()) };
            match settle_zone_stream(false, false, failure, &mut resident, &mut loading, &mut broken) {
                ZoneSettle::Discard => assert!(loading.is_empty()),
                ZoneSettle::Publish => publishes += 1,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!((loads, publishes), (1, 0), "one attempt, no retry loop");
        assert_eq!(resident, strings(&["far.mesh", "east.mesh"]), "valid detail kept");
        assert_eq!(broken, strings(&["near.mesh"]));
        // The other zone still follows the eye; the broken zone shows nothing
        // once it has no resident level to keep.
        assert_eq!(usable_zones(&terrain, [1., 0., 0.], &[], &broken, None), strings(&["east.mesh"]));
        assert_eq!(usable_zones(&terrain, [20., 0., 0.], &resident, &broken, None), strings(&["far.mesh", "east.mesh"]));
        // A second report of the same mesh does not grow the list.
        let mut loading = strings(&["near.mesh"]);
        settle_zone_stream(false, false, Err(Some("near.mesh")), &mut resident, &mut loading, &mut broken);
        assert_eq!(broken.len(), 1);
    }

    #[test]
    fn base_and_streamed_failures_still_stop_the_world() {
        for (base, streamed, failure) in [
            (true, false, Err(None)),
            (true, false, Err(Some("near.mesh"))),
            (false, true, Err(Some("near.mesh"))),
            (true, true, Err(None)),
            (false, false, Err(None)),
        ] {
            let (mut resident, mut broken) = (vec!["far.mesh".to_string()], Vec::new());
            let mut loading = vec!["near.mesh".to_string()];
            assert_eq!(
                settle_zone_stream(base, streamed, failure, &mut resident, &mut loading, &mut broken),
                ZoneSettle::Fail,
                "base={base} streamed={streamed} {failure:?}"
            );
            assert!(broken.is_empty() && loading.is_empty());
            assert_eq!(resident, ["far.mesh"]);
        }
        let (mut resident, mut broken) = (Vec::new(), Vec::new());
        let mut loading = vec!["near.mesh".to_string()];
        assert_eq!(settle_zone_stream(true, false, Ok(()), &mut resident, &mut loading, &mut broken), ZoneSettle::Publish);
        assert_eq!(resident, ["near.mesh"]);
        let mut loading = resident.clone();
        assert_eq!(settle_zone_stream(false, false, Ok(()), &mut resident, &mut loading, &mut broken), ZoneSettle::Keep);
        // Streamed materials draw zone parts as base geometry, never publish.
        let mut loading = vec!["far.mesh".to_string()];
        assert_eq!(settle_zone_stream(true, true, Ok(()), &mut resident, &mut loading, &mut broken), ZoneSettle::Keep);
        assert!(loading.is_empty());
    }

    #[test]
    fn only_the_base_stream_settles_the_lua_landscape_request() -> anyhow::Result<()> {
        let dir = TempDir::new("zone-request");
        let id = World::Custom("coast");
        write_sample_world_folder(&dir.0, id, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(id, dir.0.clone())?;
        preview.world.tick(0., 1.)?;
        preview.request = preview.world.request();
        assert_eq!(preview.request.as_ref().unwrap().asset, "coast.mesh");
        for ok in [true, false] {
            preview.stream_base = false;
            assert!(!settle_landscape_request(&mut preview.stream_base, &mut preview.request, &mut preview.world, ok));
            assert!(preview.request.is_some(), "a zone stream (ok={ok}) settled the request");
        }
        preview.stream_base = true;
        assert!(settle_landscape_request(&mut preview.stream_base, &mut preview.request, &mut preview.world, true));
        assert!(preview.request.is_none() && !preview.stream_base);
        assert!(preview.world.request().is_none(), "the landscape mesh is loaded");
        Ok(())
    }

    #[test]
    fn managed_custom_zip_uses_its_lua_camera_without_json() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "harbor";
        let id = World::Custom("harbor");
        let dir = TempDir::new("managed-custom");
        let folder = dir.0.join("custom/harbor");
        std::fs::create_dir_all(&folder)?;
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        std::fs::remove_file(folder.join("camera.json"))?;
        let pose = View { eye: [1., 2., 3.], ..DEFAULT_VIEW };
        std::fs::write(folder.join("init.lua"), script(id, pose))?;
        assert!(data_world_at(id, &folder));
        let assets = folder_assets_with(id, &folder, Some(&dir.0), allow)?;
        assert_eq!(assets.view, DEFAULT_VIEW);
        assert!(assets.landscape);
        let mut runtime = assets.world;
        runtime.tick(0., 1.)?;
        assert_eq!(runtime.camera().unwrap().eye, pose.eye);
        assert_eq!(runtime.request().unwrap().asset, "harbor.mesh");
        validate_import_with("harbor", &folder, allow)?;
        // An ID the installer does not accept never loads from its folder.
        assert!(folder_assets_with(id, &folder, Some(&dir.0), |_| false).is_err());
        let error = validate_import_with("harbor", &folder, |_| false).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        // A managed landscape still needs its own mesh.
        std::fs::rename(folder.join("harbor.mesh"), folder.join("other.mesh"))?;
        assert!(!data_world_at(id, &folder));
        assert!(folder_assets_with(id, &folder, Some(&dir.0), allow).is_err());
        assert!(validate_import_with("harbor", &folder, allow).is_err());
        std::fs::rename(folder.join("other.mesh"), folder.join("harbor.mesh"))?;
        std::fs::write(folder.join("init.lua"), vec![b' '; MAX_SCRIPT_BYTES as usize + 1])?;
        assert!(folder_assets_with(id, &folder, Some(&dir.0), allow).is_err());
        assert!(validate_import_with("harbor", &folder, allow).is_err());
        // Outside the managed folder a custom world stays trusted local Lua.
        write_sample_world_folder(&folder, id, DEFAULT_VIEW);
        let local = folder_assets_with(id, &folder, None, allow)?;
        assert_eq!(local.view, DEFAULT_VIEW);
        // A script can ignore an unrelated camera.json and configure lighting inline.
        std::fs::write(folder.join("camera.json"), "invalid")?;
        std::fs::write(folder.join("init.lua"), "world.configure({baked_lighting=true})\nfunction update() end")?;
        let inline = folder_assets_with(id, &folder, Some(&dir.0), allow)?;
        assert_eq!(inline.view, DEFAULT_VIEW);
        assert!(inline.baked_lighting);
        validate_import_with("harbor", &folder, allow)?;
        Ok(())
    }

    #[test]
    fn managed_folders_match_the_installer_layout() {
        let dir = TempDir::new("managed-layout");
        let installer = graffitty_world_installer::Installer::new(dir.0.clone());
        assert_eq!(installer.custom_folder("harbor"), Some(managed_folder(&dir.0, World::Custom("harbor"))));
        assert_eq!(managed_folder(&dir.0, World::Custom("harbor")), dir.0.join("custom").join("harbor"));
        assert_eq!(managed_folder(&dir.0, World::Bistro), dir.0.join("bistro"));
        assert_eq!(
            managed_folder(&dir.0, World::Custom("snowy-hill")),
            dir.0.join("custom").join("snowy-hill")
        );
        assert!(managed_custom("harbor") && !managed_custom("bistro") && !managed_custom("Harbor"));
    }

    #[cfg(unix)]
    #[test]
    fn configured_aliases_into_the_managed_folder_keep_the_sandbox() -> anyhow::Result<()> {
        let dir = TempDir::new("managed-configured");
        let id = World::Custom("harbor");
        let managed = dir.0.join("custom/harbor");
        std::fs::create_dir_all(&managed)?;
        write_sample_world_folder(&managed, id, DEFAULT_VIEW);
        std::fs::write(managed.join("init.lua"), "function update() assert(io == nil and os == nil) end")?;
        let other = TempDir::new("managed-configured-alias");
        let alias = other.0.join("harbor");
        std::os::unix::fs::symlink(&managed, &alias)?;
        let mut assets = folder_assets(id, &alias, Some(&dir.0))?;
        assets.world.tick(0., 1.)?;
        // Under another name, or outside custom/, it is refused, never run.
        assert!(folder_assets(World::Custom("pier"), &alias, Some(&dir.0)).is_err());
        let stray = dir.0.join("harbor");
        std::fs::create_dir(&stray)?;
        write_sample_world_folder(&stray, id, DEFAULT_VIEW);
        std::fs::write(stray.join("init.lua"), "error('archive code executed')")?;
        let error = folder_assets(id, &stray, Some(&dir.0)).err().expect("custom world outside custom/");
        assert!(error.to_string().contains("unknown catalog world"), "{error}");
        Ok(())
    }

    #[test]
    fn managed_custom_ids_are_plain_and_never_standard() {
        let any: fn(&str) -> bool = |_| true;
        assert!(managed_world(World::Custom("harbor-2_b"), any));
        assert!(!managed_world(World::Custom("harbor"), |_| false));
        for id in ["", "a\"b", "a\\b", "a b", "a\nb", "../a", "bistro", "flat-2d", "flat-3d"] {
            assert!(!managed_world(World::Custom(id), any), "{id:?}");
        }
        // Bistro is the sole catalog world; every other world is a custom import.
        assert!(managed_world(World::Bistro, |_| false));
        assert!(managed_world(World::Custom("snowy-hill"), any));
        assert!(!managed_world(World::Flat3D, any));
    }

    /// A one-crystal `KSPA` atlas of transparent texels.
    fn sample_snow_atlas() -> Vec<u8> {
        use graffitty_world_core::weather::{
            SNOW_ATLAS_LEVELS, SNOW_ATLAS_MAGIC, SNOW_ATLAS_SIZE, SNOW_BLUR_SLICES,
        };
        let mut blob = SNOW_ATLAS_MAGIC.to_vec();
        for word in [SNOW_ATLAS_SIZE, 1, SNOW_ATLAS_LEVELS] {
            blob.extend(word.to_le_bytes());
        }
        let texels: u32 = (0..SNOW_ATLAS_LEVELS)
            .map(|level| (SNOW_ATLAS_SIZE >> level).max(1).pow(2))
            .sum();
        blob.resize(blob.len() + (texels * SNOW_BLUR_SLICES * 8) as usize, 0);
        blob
    }

    #[test]
    #[ignore = "set GRAFFITTY_PERSONAL_ZIP to a personal world archive"]
    fn personal_zip_installs_offline_and_loads_its_script() -> anyhow::Result<()> {
        let path = std::path::PathBuf::from(std::env::var("GRAFFITTY_PERSONAL_ZIP")?);
        let dir = TempDir::new("personal");
        let installer = graffitty_world_installer::Installer::new(dir.0.clone());
        let name = installer.import_zip(&path, validate_import)?;
        assert!(installer.status(&name).installed);
        let folder = dir.0.join("custom").join(&name);
        let id = World::Custom(Box::leak(name.into_boxed_str()));
        assert!(installed_at(id, &folder));
        let mut assets = folder_assets_with(id, &folder, Some(&dir.0), graffitty_world_installer::custom_id)?;
        assets.world.tick(0., 1.)?;
        assert!(path.is_file());
        Ok(())
    }

    #[test]
    fn staged_imports_accept_only_complete_catalog_worlds() -> anyhow::Result<()> {
        use std::io::ErrorKind;
        let dir = TempDir::new("import");
        for id in ["", "Bistro", "../bistro", "flat-3d", "custom/moon"] {
            let error = validate_import(id, &dir.0).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput, "{id}");
        }

        let bistro = dir.0.join("bistro-stage");
        std::fs::create_dir(&bistro)?;
        write_sample_world_folder(&bistro, World::Bistro, DEFAULT_VIEW);
        validate_import("bistro", &bistro)?;
        // The folder must hold the named world's mesh, not another's.
        assert!(validate_import("snowy-hill", &bistro).is_err());
        std::fs::write(bistro.join("bistro.mesh"), b"GLB2")?;
        let error = validate_import("bistro", &bistro).unwrap_err();
        assert!(error.to_string().contains("GFT1"), "{error}");
        std::fs::write(bistro.join("bistro.mesh"), b"GF")?;
        assert!(validate_import("bistro", &bistro).is_err());
        std::fs::write(bistro.join("bistro.mesh"), b"GFT1")?;
        std::fs::write(
            bistro.join("camera.json"),
            r#"{"eye":[1e39,0,0],"target":[0,0,0],"fov_y":1.0,"near":0.1,"far":100}"#,
        )?;
        let error = validate_import("bistro", &bistro).unwrap_err();
        assert!(error.to_string().contains("finite eye"), "{error}");
        std::fs::remove_file(bistro.join("camera.json"))?;
        assert!(validate_import("bistro", &bistro).is_err());

        // A custom import: its snow atlas is optional, but checked when present.
        let allow: fn(&str) -> bool = |id| id == "snowy-hill";
        let hill = dir.0.join("snowy-stage");
        std::fs::create_dir(&hill)?;
        write_sample_world_folder(&hill, World::Custom("snowy-hill"), DEFAULT_VIEW);
        validate_import_with("snowy-hill", &hill, allow)?;
        std::fs::write(hill.join("snow-sprites.bin"), b"KSPA")?;
        assert!(validate_import_with("snowy-hill", &hill, allow).is_err());
        let mut atlas = sample_snow_atlas();
        atlas.pop();
        std::fs::write(hill.join("snow-sprites.bin"), &atlas)?;
        assert!(validate_import_with("snowy-hill", &hill, allow).is_err());
        std::fs::write(hill.join("snow-sprites.bin"), sample_snow_atlas())?;
        validate_import_with("snowy-hill", &hill, allow)?;
        std::fs::remove_file(hill.join("init.lua"))?;
        assert!(validate_import_with("snowy-hill", &hill, allow).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn staged_imports_reject_invalid_lua_and_links_out() -> anyhow::Result<()> {
        let allow: fn(&str) -> bool = |id| id == "snowy-hill";
        let dir = TempDir::new("import-lua");
        let id = World::Custom("snowy-hill");
        write_sample_world_folder(&dir.0, id, DEFAULT_VIEW);
        std::fs::write(dir.0.join("snow-sprites.bin"), sample_snow_atlas())?;
        std::fs::write(dir.0.join("init.lua"), "function update( broken")?;
        assert!(validate_import_with("snowy-hill", &dir.0, allow).is_err());
        write_sample_world_folder(&dir.0, id, DEFAULT_VIEW);

        let other = TempDir::new("import-outside");
        std::fs::write(other.0.join("snow-sprites.bin"), sample_snow_atlas())?;
        std::fs::remove_file(dir.0.join("snow-sprites.bin"))?;
        let atlas = dir.0.join("snow-sprites.bin");
        std::os::unix::fs::symlink(other.0.join("snow-sprites.bin"), &atlas)?;
        let error = validate_import_with("snowy-hill", &dir.0, allow).unwrap_err();
        assert!(error.to_string().contains("escapes its folder"), "{error}");
        Ok(())
    }

    #[test]
    fn folder_world_validates_files_and_loads_trusted_lua() -> anyhow::Result<()> {
        let view = View {
            eye: [2., 5., 8.],
            target: [0., 2., 0.],
            fov_y: 1.05,
            near: 0.1,
            far: 300.,
        };
        // A configured personal world runs its own trusted init.lua.
        for id in [World::Custom("snowy-hill"), World::Bistro] {
            let dir = TempDir::new(id.path());
            write_sample_world_folder(&dir.0, id, view);

            assert_eq!(load_folder_view(id, &dir.0)?, view);

            let mut preview = Preview::from_folder(id, dir.0.clone())?;
            assert_eq!(preview.folder.as_deref(), Some(dir.0.as_path()));
            assert_eq!(
                preview.authored.as_ref().map_or(0, |s| s.views.len()),
                authored_view_count(id)
            );
            preview.world.tick(0., 0.)?;
            let request = preview.world.request().expect("mesh request");
            assert_eq!(request.asset, format!("{}.mesh", id.path()));
            preview.world.complete_stream(request, true);
            preview.world.tick(0.1, 1.)?;
            let pose = preview.world.camera().expect("camera pose");
            assert_eq!(pose.eye, view.eye);
            assert_eq!(pose.target, view.target);
        }
        Ok(())
    }

    #[test]
    fn folder_world_surfaces_missing_and_invalid_file_errors() {
        let view = View {
            eye: [1., 2., 3.],
            target: [0., 1., 0.],
            fov_y: 1.0,
            near: 0.1,
            far: 200.,
        };

        let missing_root = std::env::temp_dir().join(format!(
            "gft-world-preview-missing-root-{}",
            std::process::id()
        ));
        let err = load_folder_view(World::Custom("snowy-hill"), &missing_root).unwrap_err();
        assert!(err.to_string().contains("missing world folder"), "{err}");

        for required in ["init.lua", "camera.json", "bistro.mesh"] {
            let dir = TempDir::new("missing-file");
            write_sample_world_folder(&dir.0, World::Bistro, view);
            std::fs::remove_file(dir.0.join(required)).expect("remove required file");

            let view_err = load_folder_view(World::Bistro, &dir.0).unwrap_err();
            assert!(view_err.to_string().contains(required), "{view_err}");

            let preview_err = Preview::from_folder(World::Bistro, dir.0.clone())
                .err()
                .expect("expected missing file error");
            assert!(preview_err.to_string().contains(required), "{preview_err}");
        }

        let dir_for_file = TempDir::new("dir-as-script");
        write_sample_world_folder(&dir_for_file.0, World::Bistro, view);
        std::fs::remove_file(dir_for_file.0.join("init.lua")).unwrap();
        std::fs::create_dir(dir_for_file.0.join("init.lua")).unwrap();
        let err = load_folder_view(World::Bistro, &dir_for_file.0).unwrap_err();
        assert!(err.to_string().contains("not a regular file"), "{err}");

        let bad_camera = TempDir::new("bad-camera");
        write_sample_world_folder(&bad_camera.0, World::Bistro, view);
        std::fs::write(
            bad_camera.0.join("camera.json"),
            r#"{"eye":[0,0,0],"target":[0,0,1],"fov_y":9.0,"near":0.1,"far":100}"#,
        )
        .unwrap();
        let err = load_folder_view(World::Bistro, &bad_camera.0).unwrap_err();
        assert!(err.to_string().contains("world camera values out of range"), "{err}");

        let bad_lua = TempDir::new("bad-lua");
        write_sample_world_folder(&bad_lua.0, World::Bistro, view);
        std::fs::write(bad_lua.0.join("init.lua"), "function update( broken").unwrap();
        assert!(load_folder_view(World::Bistro, &bad_lua.0).is_err());
        assert!(
            Preview::from_folder(World::Bistro, bad_lua.0.clone()).is_err(),
            "syntax error in init.lua must surface as a load error"
        );
    }

    #[test]
    fn authored_snow_atlas_survives_gpu_reset_without_duplicate_copy_or_disk_reload() {
        let dir = TempDir::new("snow-reset");
        let view = View {
            eye: [0., 2., 20.],
            target: [0., 0., 0.],
            fov_y: 0.86,
            near: 0.05,
            far: 4000.,
        };
        write_sample_world_folder(&dir.0, World::Custom("snowy-hill"), view);
        let mut preview =
            Preview::from_folder(World::Custom("snowy-hill"), dir.0.clone()).expect("preview");

        // Initially pending: first stream loads from disk once.
        assert!(preview.snow.needs_load());
        assert!(preview.snow.as_loaded().is_none());

        // Retain a single Arc<SnowAtlas> on Preview.
        let retained = Arc::new(SnowAtlas::procedural());
        let ptr = Arc::as_ptr(&retained);
        preview.snow.record(Ok(retained));
        assert!(!preview.snow.needs_load());
        assert_eq!(Arc::strong_count(match &preview.snow {
            SnowAtlasCache::Loaded(arc) => arc,
            _ => panic!("expected loaded atlas"),
        }), 1);

        // GPU reset (`release_gpu`) drops GPU state but keeps the exact retained atlas
        // so the next stream does not re-read disk and the next Weather pass re-uploads it.
        preview.release_gpu();
        assert!(!preview.snow.needs_load());
        let after_reset = preview.snow.as_loaded().expect("atlas must survive GPU reset");
        assert_eq!(std::ptr::from_ref(after_reset), ptr);

        // Missing/unavailable atlas also avoids retrying disk on every GPU reset.
        let mut missing = SnowAtlasCache::Pending;
        assert!(missing.needs_load());
        missing.record(Err("missing snow-sprites.bin".into()));
        assert!(!missing.needs_load());
        assert!(missing.as_loaded().is_none());
    }

    #[test]
    fn weather_lens_uses_world_camera_distance_not_flat_unit_depth() {
        let pose = CameraPose {
            eye: [0., 2., 20.],
            target: [0., 0., 0.],
            roll: 0.,
            fov_y: Some(0.86),
        };
        let flat_default = super::super::flat_world::ResolvedLens::default();
        assert_eq!(flat_default.focus_depth, 1.0);

        let (focus, blur) = weather_lens_for_pose(Some(pose), flat_default).expect("world lens");
        assert!(
            (focus - (20.0_f32.hypot(2.0))).abs() < 1e-4,
            "focus must match world distance ~20.1 m, got {focus}"
        );
        assert_eq!(blur, 0.);

        let with_blur = super::super::flat_world::ResolvedLens {
            blur_radius: 8.,
            ..flat_default
        };
        assert_eq!(weather_lens_for_pose(Some(pose), with_blur), Some((focus, 8.)));
        assert_eq!(weather_lens_for_pose(None, with_blur), None);

        let degenerate = CameraPose { target: pose.eye, ..pose };
        assert_eq!(weather_lens_for_pose(Some(degenerate), with_blur), None);
    }

    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    #[test]
    fn movie_weather_uses_frame_time_even_when_readback_stalls() {
        use crate::session_transition::bench::SimClock;
        use std::time::Duration;

        let mut weather = WeatherClock::default();
        let start = Instant::now();
        weather.advance(start);
        assert!(weather.advance(start + Duration::from_millis(50)) > 0.);
        let mut clock = SimClock::start(start + Duration::from_secs(1));
        for frame in 0..=126 {
            let readback = start + Duration::from_millis(1000 + frame * 200);
            let expected = frame as f32 / 60.;
            assert!((weather.advance(readback) - expected).abs() < 1e-6);
            assert!((weather.advance(readback + Duration::from_millis(150)) - expected).abs() < 1e-6);
            clock.step();
        }
        drop(clock);
        assert!((weather.advance(start + Duration::from_secs(30)) - 0.15).abs() < 1e-6);
    }

    #[test]
    fn snow_pixel_limits_follow_the_displayed_texture_even_during_a_resize() {
        let screen = [0., 0., 960., 540.];
        let backing = 2.;
        let height = screen[3] * backing;
        assert_eq!(weather_scale(540, height), 0.5);
        let enlarged = world_follow::image_rect(screen, Follow::REST)[3] * backing;
        assert!(enlarged > height);
        for texture in [540, 1080, 1440] {
            for displayed in [height, enlarged, enlarged * 0.75] {
                let scale = weather_scale(texture, displayed);
                let displayed_radius = (8. * scale) * displayed / texture as f32;
                assert!((displayed_radius - 8.).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn effects_off_hides_weather_without_losing_the_selected_kind() {
        let dir = TempDir::new("snowy-weather");
        write_sample_world_folder(&dir.0, World::Custom("snowy-hill"), DEFAULT_VIEW);
        std::fs::write(dir.0.join("snow-sprites.bin"), sample_snow_atlas()).unwrap();
        let mut settings = LandscapeSettings::default();
        for kind in ["snow", "rain"] {
            settings.weather.kind = kind.into();
            let hill = snowy(Some(&dir.0));
            assert!(weather_visible(hill, &settings, None));
            assert!(!weather_visible(hill, &settings, Some("off")));
            assert!(weather_visible(hill, &settings, Some("default")));
            assert!(!weather_visible(snowy(None), &settings, None));
        }
    }

    #[test]
    fn terminal_repaints_do_not_advance_sleeping_snow() {
        use std::time::Duration;
        let mut clock = WeatherClock::default();
        let start = Instant::now();
        clock.advance(start);
        let t = clock.advance(start + Duration::from_millis(20));
        clock.set_awake(false);
        for i in 1..=30 {
            assert_eq!(clock.advance(start + Duration::from_secs(i)), t);
        }
        clock.set_awake(true);
        assert_eq!(clock.advance(start + Duration::from_secs(31)), t);
        assert!((clock.advance(start + Duration::from_millis(31020)) - 0.04).abs() < 1e-6);
    }

    #[test]
    fn weather_clock_clamps_idle_jumps_and_survives_resets() {
        let mut clock = WeatherClock::default();
        let t0 = Instant::now();
        assert_eq!(clock.advance(t0), 0.);
        let t1 = t0 + std::time::Duration::from_millis(16);
        assert!((clock.advance(t1) - 0.016).abs() < 1e-4);
        // Long idle pause (30 s) clamps to 0.1 s so snow does not teleport.
        let t2 = t1 + std::time::Duration::from_secs(30);
        assert!((clock.advance(t2) - 0.116).abs() < 1e-4);
    }

    #[test]
    fn typing_nudges_keep_still_scale_and_the_hold_repaints_full_resolution() {
        use std::time::Duration;
        let (still, motion) = (0.8, 0.5);
        let scale = |moving| graffitty_world_core::landscape::render_scale(still, motion, moving);
        let mut clock = SceneryClock::default();
        let t0 = Instant::now() + Duration::from_secs(1);
        let frame = |n: u64| t0 + Duration::from_nanos(n * 1_000_000_000 / 60);
        // One follow change per keystroke never resizes the scenery.
        assert_eq!(scale(clock.step(true, frame(0))), still);
        assert_eq!(scale(clock.step(false, frame(1))), still);
        assert!(!clock.holding(frame(1)), "an idle terminal needs no extra frame");
        // Sustained motion drops to the motion scale on its third frame.
        assert_eq!(scale(clock.step(true, frame(2))), still);
        assert_eq!(scale(clock.step(true, frame(3))), still);
        assert_eq!(scale(clock.step(true, frame(4))), motion);
        assert_eq!(clock.restore_at(still, still), None);
        assert_eq!(clock.restore_at(motion, still), Some(frame(16)));
        // Other paints during the hold keep the reduced scale.
        let mut n = 5;
        while clock.holding(frame(n)) {
            assert_eq!(scale(clock.step(false, frame(n))), motion);
            n += 1;
        }
        // 12 frames of 1/60 s reach the 200 ms hold (one more for rounding).
        assert!((16..=17).contains(&n), "hold ended at frame {n}");
        assert_eq!(scale(clock.step(false, frame(n))), still);
        // A simulated clock earlier than the first frame still orders frames.
        let mut early = SceneryClock::default();
        early.step(false, t0);
        let before = t0 - Duration::from_secs(1);
        assert!((early.seconds(before) + 1.).abs() < 1e-9);
    }

    #[test]
    fn resumed_motion_extends_the_frame_request_until_the_new_hold_expires() {
        let mut clock = SceneryClock::default();
        let start = Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        for ms in [0, 16, 32] {
            assert_eq!(clock.step(true, at(ms)), ms == 32);
        }
        assert!(clock.step(false, at(120)));
        assert_eq!(clock.restore_at(0.5, 1.), Some(at(232)));
        assert!(clock.step(true, at(200)));
        assert_eq!(clock.restore_at(0.5, 1.), Some(at(400)));
        // Past the first deadline (232 ms), the resumed motion still owns the hold.
        for ms in [233, 300, 399] {
            assert!(clock.holding(at(ms)));
            assert!(clock.step(false, at(ms)));
        }
        for ms in [401, 600, 1200] {
            assert!(!clock.holding(at(ms)));
            assert!(!clock.step(false, at(ms)));
        }
        assert!(!clock.step(true, at(1300)), "a new isolated nudge stays at full resolution");
    }

    #[test]
    fn mobile_blend_clock_holds_previous_while_streaming_then_smoothsteps_to_destination() {
        let mut clock = MobileBlendClock::default();
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        // While destination batches stream, keep showing cached previous frame only.
        for ms in [0, 50, 400] {
            let step = clock.step(false, at(ms));
            assert_eq!(
                step,
                MobileBlendStep {
                    blend: 0.,
                    show_from_only: true,
                    finished: false,
                }
            );
        }

        // Destination finishes streaming at t=400ms: starts smoothly at blend=0 (no pop).
        let start = clock.step(true, at(400));
        assert_eq!(start.blend, 0.);
        assert!(!start.show_from_only);
        assert!(!start.finished);

        // Halfway through MOBILE_BLEND_SECONDS (150ms later): smoothstep(0.5) == 0.5.
        let mid = clock.step(true, at(550));
        assert!((mid.blend - 0.5).abs() < 1e-4, "expected 0.5 midpoint blend, got {}", mid.blend);
        assert!(!mid.show_from_only);
        assert!(!mid.finished);

        // If a resize restarts the stream mid-blend, hold previous frame cleanly again.
        let restarted = clock.step(false, at(600));
        assert!(restarted.show_from_only);
        assert_eq!(restarted.blend, 0.);
        assert!(!restarted.finished);

        // Re-completing at t=700ms runs a full fresh blend and finishes at t=1000ms.
        assert_eq!(clock.step(true, at(700)).blend, 0.);
        let done = clock.step(true, at(1000));
        assert_eq!(done.blend, 1.);
        assert!(!done.show_from_only);
        assert!(done.finished);
    }

    #[test]
    fn mobile_blend_interpolates_camera_pose_for_weather() {
        let from = CameraPose {
            eye: [0., 2., 10.],
            target: [0., 2., 0.],
            fov_y: Some(0.8),
            roll: 0.,
        };
        let to = CameraPose {
            eye: [10., 6., 30.],
            target: [10., 2., 0.],
            fov_y: Some(1.2),
            roll: 0.2,
        };
        assert_eq!(lerp_camera_pose(Some(from), Some(to), 0.), Some(from));
        assert_eq!(lerp_camera_pose(Some(from), Some(to), 1.), Some(to));

        let mid = lerp_camera_pose(Some(from), Some(to), 0.5).expect("midpoint pose");
        assert_eq!(mid.eye, [5., 4., 20.]);
        assert_eq!(mid.target, [5., 2., 0.]);
        assert!((mid.fov_y.unwrap() - 1.0).abs() < 1e-5);
        assert!((mid.roll - 0.1).abs() < 1e-5);

        assert_eq!(lerp_camera_pose(Some(from), None, 0.2), Some(from));
        assert_eq!(lerp_camera_pose(None, Some(to), 0.8), Some(to));
        assert_eq!(lerp_camera_pose(None, None, 0.5), None);
    }

    #[test]
    fn mobile_blend_gating_blocks_startup_restore_drag_effects_off_mode_none_and_never_leaks()
    -> anyhow::Result<()> {
        use super::super::session_transition::Mode;

        let dir = TempDir::new("mobile-blend-gating");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        // Pre-Ready fallback never authorizes a blend.
        let s0 = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            None,
            || 0,
            SessionSwitchState::Idle,
            true,
            t0,
        );
        assert_eq!(s0, 0);
        assert_eq!(preview.pending_mobile_blend, None);

        // Startup / initial server bind (`freshly_anchored`) never blends even if Running.
        let startup = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(3),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            true,
            at(10),
        );
        assert_eq!(startup, 3);
        assert_eq!(preview.pending_mobile_blend, None);

        // Restore / detach / explicit effects off (`SessionSwitchState::Idle`) never blends.
        let restore = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(0),
            || 0,
            SessionSwitchState::Idle,
            true,
            at(20),
        );
        assert_eq!(restore, 0);
        assert_eq!(preview.pending_mobile_blend, None);

        // `Mode::None` never blends.
        let mode_none = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(1),
            || 0,
            SessionSwitchState::Running(Mode::None),
            true,
            at(30),
        );
        assert_eq!(mode_none, 1);
        assert_eq!(preview.pending_mobile_blend, None);

        // Pane drag cut (`WaitingForBind -> Idle`) never blends.
        let drag_wait = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(2),
            || 0,
            SessionSwitchState::WaitingForBind,
            true,
            at(40),
        );
        assert_eq!(drag_wait, 1);
        assert_eq!(preview.pending_mobile_blend, None);
        let drag_cut = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(2),
            || 0,
            SessionSwitchState::Idle,
            true,
            at(50),
        );
        assert_eq!(drag_cut, 2);
        assert_eq!(preview.pending_mobile_blend, None);

        // Animated session switch (`FlyAway`) authorizes a blend bound to destination space 3.
        let fly = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(3),
            || 0,
            SessionSwitchState::Running(Mode::FlyAway),
            true,
            at(60),
        );
        assert_eq!(fly, 3);
        assert_eq!(preview.pending_mobile_blend, Some(3));

        // Same-space resolve while still Running preserves unconsumed authorization.
        let same_running = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(3),
            || 0,
            SessionSwitchState::Running(Mode::FlyAway),
            true,
            at(70),
        );
        assert_eq!(same_running, 3);
        assert_eq!(preview.pending_mobile_blend, Some(3));

        // If effects turn off (Idle) before paint consumes it, the flag clears immediately (no leak).
        let effects_off_same = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(3),
            || 0,
            SessionSwitchState::Idle,
            true,
            at(80),
        );
        assert_eq!(effects_off_same, 3);
        assert_eq!(preview.pending_mobile_blend, None);

        // Authorizing space 4 then hitting `WaitingForBind` or `release_gpu` clears it (no leak).
        let _ = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(4),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            true,
            at(90),
        );
        assert_eq!(preview.pending_mobile_blend, Some(4));
        let _ = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(5),
            || 0,
            SessionSwitchState::WaitingForBind,
            true,
            at(100),
        );
        assert_eq!(preview.pending_mobile_blend, None);

        let _ = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(5),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            true,
            at(110),
        );
        assert_eq!(preview.pending_mobile_blend, Some(5));
        preview.release_gpu();
        assert_eq!(preview.pending_mobile_blend, None);
        assert!(!preview.travelling());

        // Desktop never sets `pending_mobile_blend`.
        let _ = step_space_traversal(
            preview.authored.as_ref(),
            &mut preview.travel,
            &mut preview.session_anchored,
            &mut preview.pending_mobile_blend,
            Some(6),
            || 0,
            SessionSwitchState::Running(Mode::FlyAwayAndIn),
            false,
            at(120),
        );
        assert_eq!(preview.pending_mobile_blend, None);
        Ok(())
    }

    #[test]
    fn budget_fallback_and_resize_hold_the_last_painted_frame() -> anyhow::Result<()> {
        let dir = TempDir::new("mobile-hold");
        write_sample_world_folder(&dir.0, World::Bistro, DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Bistro, dir.0.clone())?;
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let (device, _) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let image = || texture(&device, format, [4, 4], wgpu::TextureUsages::COPY_SRC);
        let first = image();
        preview.camera.materials = Materials::Retained(1);
        preview.gpu = Some(Gpu {
            last_post: None,
            last_dof: DofParams::default(),
            device: device.clone(), output: first.clone(), layer: gpui::LayerTexture::new(first.clone()),
            painted: true, target: None, post: None, renderer: None, camera: None,
        });
        let weather = WeatherGpu::prepare(&mut preview.weather_gpu, &device, format, [4, 4]);
        let before = weather.output.clone();
        preview.hold_mobile_frame(&device, format);
        let weather = WeatherGpu::prepare(&mut preview.weather_gpu, &device, format, [4, 4]);
        assert!(Rc::ptr_eq(&before, &weather.output));
        preview.camera.materials = Materials::Streamed;
        assert!(preview.gpu.is_none() && preview.travelling());
        let bounds = Bounds::new(gpui::point(px(10.), px(20.)), gpui::size(px(800.), px(600.)));
        assert_eq!(preview.image_bounds(bounds), bounds);
        let held = preview.mobile_transition.as_mut().unwrap();
        assert!(Rc::ptr_eq(&held.from_texture, &first));
        assert_eq!(held.overscan(), 0.);
        let now = Instant::now();
        held.clock.step(true, now);
        held.clock.step(true, now + std::time::Duration::from_millis(150));
        assert!((held.overscan() - 0.5).abs() < 1e-5);
        let mixed = image();
        held.composite = Some((mixed.clone(), gpui::LayerTexture::new(mixed.clone())));
        held.composited = true;
        preview.hold_mobile_frame(&device, format);
        let held = preview.mobile_transition.as_ref().unwrap();
        assert!(Rc::ptr_eq(&held.from_texture, &mixed));
        assert!((held.overscan() - 0.5).abs() < 1e-5);
        let halfway = preview.image_bounds(bounds);
        preview.hold_mobile_frame(&device, wgpu::TextureFormat::Bgra8Unorm);
        let landed = preview.image_bounds(bounds);
        assert!(landed.size.width > bounds.size.width);
        assert_eq!(halfway.size.width, (bounds.size.width + landed.size.width) * 0.5);
        assert!(preview.mobile_transition.is_none());
        preview.release_gpu();
        assert!(preview.weather_gpu.is_none());
        Ok(())
    }

    fn read_frame(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> Vec<u8> {
        let size = [tex.width(), tex.height()];
        let row = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mobile blend test readback"),
            size: u64::from(row * size[1]),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(row),
                    ..Default::default()
                },
            },
            tex.size(),
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
        let timeout = std::time::Duration::from_secs(10);
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(timeout),
            })
            .unwrap();
        rx.recv_timeout(timeout).unwrap().unwrap();
        let mapped = buffer.slice(..).get_mapped_range().unwrap();
        mapped.to_vec()
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn snow_matches_display_pixels_across_motion_scales() -> anyhow::Result<()> {
        let dir = TempDir::new("motion-snow");
        write_sample_world_folder(&dir.0, World::Custom("snowy-hill"), DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Custom("snowy-hill"), dir.0.clone())?;
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let sky = [23, 39, 55, 255];
        let mut render = |size: [u32; 2]| {
            let source = texture(
                &device, format, size, wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            );
            queue.write_texture(
                source.as_image_copy(),
                &sky.repeat((size[0] * size[1]) as usize),
                wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(size[0] * 4),
                    ..Default::default()
                },
                source.size(),
            );
            preview.weather_clock = WeatherClock::default();
            let frame = preview.draw_weather(
                &device, &queue, &source, &LandscapeSettings::default(), Default::default(),
                [640., 400.],
            );
            assert_eq!([frame.width(), frame.height()], [640, 400]);
            read_frame(&device, &queue, &frame)
        };
        let still = render([640, 400]);
        assert!(still.chunks_exact(4).any(|pixel| pixel == sky));
        assert!(still.chunks_exact(4).any(|pixel| pixel[0] > sky[0] + 8));
        for size in [[320, 200], [512, 320], [640, 400]] {
            assert!(render(size) == still, "snow changed at {size:?}");
        }
        Ok(())
    }

    #[test]
    fn snow_stays_visible_on_the_held_frame_without_a_scene_renderer() -> anyhow::Result<()> {
        let dir = TempDir::new("held-snow");
        write_sample_world_folder(&dir.0, World::Custom("snowy-hill"), DEFAULT_VIEW);
        let mut preview = Preview::from_folder(World::Custom("snowy-hill"), dir.0.clone())?;
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let source = texture(&device, format, [512, 512], wgpu::TextureUsages::COPY_SRC);
        preview.gpu = Some(Gpu {
            last_post: None,
            last_dof: DofParams::default(),
            device: device.clone(), output: source.clone(), layer: gpui::LayerTexture::new(source.clone()),
            painted: true, target: None, post: None, renderer: None, camera: None,
        });
        let render = |preview: &mut Preview| {
            // Replay the same instant over a black background.
            preview.weather_clock = WeatherClock::default();
            let frame = preview.draw_weather(
                &device, &queue, &source, &LandscapeSettings::default(), Default::default(), [512.; 2],
            );
            read_frame(&device, &queue, &frame)
        };
        let before = render(&mut preview);
        assert!(before.chunks_exact(4).any(|pixel| pixel[0] > 8));
        preview.hold_mobile_frame(&device, format);
        assert!(preview.gpu.is_none() && preview.mobile_transition.is_some());
        let held = render(&mut preview);
        assert!(before == held, "snow changed when the scene renderer was released");
        Ok(())
    }

    #[test]
    fn hiding_weather_releases_weather_gpu_and_reuploads_retained_snow_atlas() -> anyhow::Result<()> {
        let dir = TempDir::new("hidden-weather-gpu");
        write_sample_world_folder(&dir.0, World::Custom("snowy-hill"), DEFAULT_VIEW);
        std::fs::write(dir.0.join("snow-sprites.bin"), sample_snow_atlas())?;
        let mut preview = Preview::from_folder(World::Custom("snowy-hill"), dir.0.clone())?;
        let retained = Arc::new(SnowAtlas::procedural());
        let ptr = Arc::as_ptr(&retained);
        preview.snow.record(Ok(retained));

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let source = texture(&device, format, [64, 64], wgpu::TextureUsages::COPY_SRC);
        let mut settings = LandscapeSettings::default();
        settings.weather.kind = "snow".into();

        let visible = weather_visible(preview.snowy, &settings, None);
        assert!(visible);
        let _ = preview.draw_weather(&device, &queue, &source, &settings, Default::default(), [64.; 2]);
        assert!(preview.weather_gpu.as_ref().is_some_and(|gpu| gpu.snow_uploaded));

        // Staying visible keeps the allocated weather pass intact.
        preview.sync_weather_gpu(visible);
        assert!(preview.weather_gpu.is_some());

        // Disabling effects frees WeatherGpu while retaining the decoded CPU snow atlas.
        preview.sync_weather_gpu(weather_visible(preview.snowy, &settings, Some("off")));
        assert!(preview.weather_gpu.is_none());
        let after = preview.snow.as_loaded().expect("retained snow atlas");
        assert_eq!(std::ptr::from_ref(after), ptr);

        // Re-enabling weather recreates WeatherGpu and re-uploads from the retained atlas.
        let _ = preview.draw_weather(&device, &queue, &source, &settings, Default::default(), [64.; 2]);
        assert!(preview.weather_gpu.as_ref().is_some_and(|gpu| gpu.snow_uploaded));

        // Turning weather kind to "none" frees WeatherGpu again.
        settings.weather.kind = "none".into();
        preview.sync_weather_gpu(weather_visible(preview.snowy, &settings, None));
        assert!(preview.weather_gpu.is_none());
        Ok(())
    }

    #[test]
    fn prop_world_weather_copies_prop_output_and_falls_back_without_copy_src() -> anyhow::Result<()> {
        let dir = TempDir::new("props-snow-weather");
        let id = World::Custom("snowy-props");
        std::fs::write(dir.0.join("init.lua"), "function update(frame, scene) end")?;
        std::fs::write(dir.0.join("snow-sprites.bin"), sample_snow_atlas())?;
        let mut preview = Preview::from_folder(id, dir.0.clone())?;
        assert!(preview.props.is_some());
        assert!(preview.snowy);

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut settings = LandscapeSettings::default();
        settings.weather.kind = "snow".into();
        assert!(weather_visible(preview.snowy, &settings, None));

        let mut prop_gpu = None;
        let initial = PropGpu::prepare(&mut prop_gpu, &device, format, [64, 64]).output.clone();
        assert!(initial.usage().contains(wgpu::TextureUsages::COPY_SRC));
        let frame = preview.draw_weather(&device, &queue, &initial, &settings, Default::default(), [64.; 2]);
        assert_eq!([frame.width(), frame.height()], [64, 64]);
        let _ = read_frame(&device, &queue, &frame);

        let resized = PropGpu::prepare(&mut prop_gpu, &device, format, [128, 128]).output.clone();
        assert!(resized.usage().contains(wgpu::TextureUsages::COPY_SRC));
        let frame = preview.draw_weather(&device, &queue, &resized, &settings, Default::default(), [128.; 2]);
        assert_eq!([frame.width(), frame.height()], [128, 128]);
        let _ = read_frame(&device, &queue, &frame);

        let no_copy = texture(&device, format, [64, 64], wgpu::TextureUsages::empty());
        assert!(!no_copy.usage().contains(wgpu::TextureUsages::COPY_SRC));
        let frame = preview.draw_weather(&device, &queue, &no_copy, &settings, Default::default(), [64.; 2]);
        assert_eq!([frame.width(), frame.height()], [64, 64]);
        let _ = read_frame(&device, &queue, &frame);
        Ok(())
    }

    #[test]
    fn mobile_blend_pass_mixes_solid_textures_at_endpoints_and_midpoint() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))
            .expect("host wgpu adapter");
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default()))
            .expect("host wgpu device");

        let format = wgpu::TextureFormat::Rgba8Unorm;
        let size = [4u32, 4u32];
        let row = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);

        let upload_solid = |color: [u8; 4]| -> wgpu::Texture {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("mobile blend test input"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let mut data = vec![0u8; (row * size[1]) as usize];
            for y in 0..size[1] {
                for x in 0..size[0] {
                    data[(y * row + x * 4) as usize..][..4].copy_from_slice(&color);
                }
            }
            queue.write_texture(
                tex.as_image_copy(),
                &data,
                wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(row),
                    ..Default::default()
                },
                tex.size(),
            );
            tex
        };

        let read_pixel = |tex: &wgpu::Texture| -> [u8; 4] {
            let mapped = read_frame(&device, &queue, tex);
            let center: [u8; 4] = mapped[(2 * row + 2 * 4) as usize..][..4]
                .try_into()
                .unwrap();
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let px: [u8; 4] = mapped[(y * row + x * 4) as usize..][..4]
                        .try_into()
                        .unwrap();
                    assert_eq!(px, center, "expected uniform solid output at ({x}, {y})");
                }
            }
            center
        };

        let from = upload_solid([200, 40, 20, 255]);
        let to = upload_solid([40, 200, 180, 255]);
        let target = texture(&device, format, size, wgpu::TextureUsages::COPY_SRC);
        let pass = SceneryPass::new(&device, format);

        pass.draw(&device, &queue, &from, &to, &target, 0.0);
        assert_eq!(read_pixel(&target), [200, 40, 20, 255]);

        pass.draw(&device, &queue, &from, &to, &target, 0.5);
        let mid = read_pixel(&target);
        for (ch, expected) in mid.into_iter().zip([120u8, 120, 100, 255]) {
            assert!(
                ch.abs_diff(expected) <= 1,
                "expected midpoint channel ~{expected}, got {ch} (full pixel {mid:?})"
            );
        }

        pass.draw(&device, &queue, &from, &to, &target, 1.0);
        assert_eq!(read_pixel(&target), [40, 200, 180, 255]);
    }

    #[test]
    fn scenery_lens_and_backdrop_dof_link_weather_and_terrain_focus() {
        let flat_zero = super::super::flat_world::ResolvedLens::default();
        // External world with camera.dof enabled computes non-zero blur when stationary & typing.
        let active = scenery_lens(flat_zero, true, 1.0, Some(0.25), 1.5, 1.0, false);
        assert!((active.blur_radius - 24.0).abs() < 1e-4);

        // Moving transition suppresses live aperture blur; camera.dof off always yields 0.
        assert_eq!(scenery_lens(flat_zero, true, 1.0, Some(0.25), 1.5, 1.0, true).blur_radius, 0.);
        assert_eq!(scenery_lens(active, false, 1.0, Some(0.25), 1.5, 1.0, false).blur_radius, 0.);

        // Pre-populated flat_lens blur takes precedence when camera.dof is allowed.
        let pre = super::super::flat_world::ResolvedLens { blur_radius: 10., ..flat_zero };
        assert_eq!(scenery_lens(pre, true, 0.5, Some(0.25), 1.0, 0.0, false).blur_radius, 10.);

        // Terrain DoF shares weather focus distance and blur, respects render_scale,
        // can be toggled off via backdrop_dof, and suppresses while camera is travelling.
        let pose = CameraPose {
            eye: [0., 2., 10.],
            target: [0., 2., 0.],
            fov_y: Some(1.0),
            roll: 0.,
        };
        let (weather_focus, weather_blur) = weather_lens_for_pose(Some(pose), active).unwrap();
        let terrain_dof = dof_params_for_pose(Some(pose), 0.05, 500., active, 0.5, true, false);
        assert!(terrain_dof.is_active());
        assert_eq!(terrain_dof.focus_distance, weather_focus);
        assert!((terrain_dof.blur_radius - weather_blur * 0.5).abs() < 1e-4);

        // Turning off backdrop_dof disables terrain blur while weather_lens_for_pose still keeps focus.
        assert!(!dof_params_for_pose(Some(pose), 0.05, 500., active, 1.0, false, false).is_active());
        // Travelling camera suppresses terrain blur.
        assert!(!dof_params_for_pose(Some(pose), 0.05, 500., active, 1.0, true, true).is_active());
        // Streamed mobile mode suppresses terrain DoF so incremental batches never compound in-place.
        assert!(allows_backdrop_dof(Materials::Desktop, true));
        assert!(allows_backdrop_dof(Materials::Retained(512 << 20), true));
        assert!(!allows_backdrop_dof(Materials::Streamed, true));
        assert!(!allows_backdrop_dof(Materials::Desktop, false));
        assert!(!dof_params_for_pose(
            Some(pose),
            0.05,
            500.,
            active,
            1.0,
            allows_backdrop_dof(Materials::Streamed, true),
            false,
        )
        .is_active());
    }

    #[test]
    fn previewed_lens_clears_scenery_dof_on_first_session_flight_frame() {
        use super::super::flat_world::{LensState, SWITCH_LENS_DURATION};
        let t0 = Instant::now();
        let t1 = t0 + std::time::Duration::from_millis(50);
        let mut lens = LensState::default();
        let active = lens.advance(t0, false, false, 20., 0.12, 10., 1.0, 1.2);
        assert_eq!(active.blur_radius, 10.);

        // Session bind freezes optics, then finish_session_bind arms a zero-blur
        // arrival blend without mutating `lens.resolved()` until the next advance.
        lens.begin_session_bind();
        lens.finish_session_bind(t1, SWITCH_LENS_DURATION);
        assert_eq!(lens.resolved().blur_radius, 10.);

        // Previewing this frame's lens (as `Desktop::preview_flat_lens` does before
        // `flat_wall` runs) resolves blur_radius = 0 without mutating `lens`.
        let mut copy = lens;
        let previewed = copy.advance(t1, true, true, 20., 0.12, 10., 1.0, 1.2);
        assert_eq!(lens.resolved().blur_radius, 10., "preview must not advance live lens");
        assert_eq!(previewed.blur_radius, 0.);

        let resolved = scenery_lens(previewed, true, 1.0, Some(0.25), 1.2, 1.0, true);
        assert_eq!(resolved.blur_radius, 0.);
        let pose = CameraPose {
            eye: [0., 2., 10.],
            target: [0., 2., 0.],
            fov_y: Some(1.0),
            roll: 0.,
        };
        assert!(!dof_params_for_pose(Some(pose), 0.05, 500., resolved, 1.0, true, false).is_active());
    }

    #[test]
    fn personal_world_selects_per_scene_postprocess_or_keeps_original() -> anyhow::Result<()> {
        let id = World::Custom("harbor");
        // Unset keeps original screen (None).
        assert_eq!(resolve_post_params(id, PostSetting::Inherit, PostSetting::Inherit), None);

        // World-level preset applies to personal worlds; explicit "none" disables even on Bistro.
        let warm = PostSetting::parse_opt(Some(&serde_json::json!("snowy_hill_ldr")))?;
        assert_eq!(
            resolve_post_params(id, warm, PostSetting::Inherit),
            Some(LandscapePostParams::snowy_hill_ldr()),
        );
        let disabled = PostSetting::parse_opt(Some(&serde_json::json!("none")))?;
        assert_eq!(resolve_post_params(World::Bistro, disabled, PostSetting::Inherit), None);

        // Per-view override supersedes world-level post, and "none" turns it off for that view only.
        let filmic = PostSetting::parse_opt(Some(&serde_json::json!({
            "preset": "filmic",
            "grading": { "contrast": 1.15 }
        })))?;
        let view_out = resolve_post_params(id, warm, filmic).expect("view filmic");
        assert_eq!(view_out.grading.contrast, 1.15);
        assert_eq!(resolve_post_params(id, warm, disabled), None);

        // AuthoredScene parses per-view post and validate_entry rejects invalid post configs.
        let scene_json = serde_json::json!({
            "views": [
                { "eye": [0., 2., -5.], "target": [0., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400., "post": "filmic" },
                { "eye": [3., 2., -5.], "target": [3., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400., "post": "none" },
                { "eye": [6., 2., -5.], "target": [6., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. }
            ]
        });
        let scene = parse_authored_scene(id, scene_json.to_string().as_bytes()).expect("valid scene");
        assert!(resolve_post_params(id, PostSetting::Inherit, scene.view_posts[0]).is_some());
        assert_eq!(resolve_post_params(id, warm, scene.view_posts[1]), None);
        assert_eq!(resolve_post_params(id, warm, scene.view_posts[2]), Some(LandscapePostParams::snowy_hill_ldr()));

        let dir = tempfile::tempdir()?;
        assert!(validate_entry(
            "world.configure({post={preset='snowy_hill_ldr', grading={contrast=1.1}}})\nfunction update() end",
            dir.path(),
            "harbor",
            &Values::new(),
        ).is_ok());
        assert!(validate_entry(
            "world.configure({post='no_such_preset'})\nfunction update() end",
            dir.path(),
            "harbor",
            &Values::new(),
        ).is_err());
        Ok(())
    }

    #[test]
    fn preparing_frame_holds_3d_camera_before_starting_session_flight() {
        use super::super::session_transition::Mode;
        let mode = Mode::FlyAwayAndIn;
        assert_eq!(
            resolve_session_switch_state(true, true, false, true, true, true, false, mode),
            SessionSwitchState::WaitingForBind,
            "preparing frame must hold the 3D camera even when the destination is already bound",
        );
        assert_eq!(
            resolve_session_switch_state(true, true, false, false, true, false, false, mode),
            SessionSwitchState::WaitingForBind,
            "unsettled arrival geometry must keep holding the 3D camera after capture finishes",
        );
        assert_eq!(
            resolve_session_switch_state(true, true, false, false, true, true, false, mode),
            SessionSwitchState::Running(mode),
            "next frame after rest capture and arrival settle starts the 3D camera flight",
        );
        assert_eq!(
            resolve_session_switch_state(true, true, false, true, false, false, true, mode),
            SessionSwitchState::Idle,
            "empty destination still cuts directly to its resting place",
        );
        assert_eq!(
            resolve_session_switch_state(false, true, false, false, true, true, false, mode),
            SessionSwitchState::Idle,
        );
        assert_eq!(
            resolve_session_switch_state(true, false, false, false, true, true, false, mode),
            SessionSwitchState::Idle,
        );

        let scene_json = serde_json::json!({
            "views": [
                { "eye": [0., 2., 10.], "target": [0., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. },
                { "eye": [10., 2., 10.], "target": [10., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. }
            ]
        });
        let scene = parse_authored_scene(World::Custom("harbor"), scene_json.to_string().as_bytes()).unwrap();
        let t0 = Instant::now();
        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;
        assert_eq!(
            step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(0), || 0, SessionSwitchState::Idle, true, t0),
            0,
        );
        // Frame 1 (preparing): bound session must hold view 0 without cutting or arming mobile blend.
        let prep_switch = resolve_session_switch_state(true, true, false, true, true, true, false, mode);
        assert_eq!(
            step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, prep_switch, true, t0),
            0,
        );
        assert_eq!(pending_mobile_blend, None);
        // Frame 2 (capture done, arrival settled): transitions cleanly to view 1 and arms mobile blend.
        let run_switch = resolve_session_switch_state(true, true, false, false, true, true, false, mode);
        assert_eq!(
            step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, run_switch, true, t0),
            1,
        );
        assert_eq!(pending_mobile_blend, Some(1));
    }

    #[test]
    fn unsettled_arrival_holds_3d_camera_until_second_matching_geometry_frame() {
        use super::super::session_transition::Mode;
        use graffitty_scene_core::transition_arrival::{Arrival, Geometry, Pane};

        let geometry = |width: f32, resizes: u64| {
            let area = [0., 0., width, 600.];
            Geometry {
                sampled_at: std::time::Instant::now(),
                full_screen: false,
                tab: 1,
                area,
                panes: vec![Pane { id: 7, rect: area, grid: [100, 30], resizes }],
            }
        };
        let scene_json = serde_json::json!({
            "views": [
                { "eye": [0., 2., 10.], "target": [0., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. },
                { "eye": [10., 2., 10.], "target": [10., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. }
            ],
            "routes": [
                { "from": 0, "to": 1, "points": [[5., 2., 12.]] }
            ]
        });
        let scene = parse_authored_scene(World::Custom("harbor"), scene_json.to_string().as_bytes()).unwrap();
        let mode = Mode::FlyAwayAndIn;
        let t0 = Instant::now();

        for mobile in [false, true] {
            let mut travel = None;
            let mut anchored = false;
            let mut pending_mobile_blend = None;
            let mut destination = Arrival::default();
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(0), || 0, SessionSwitchState::Idle, mobile, t0),
                0,
            );

            // Frame 1: departure capture runs before topology/frames arrive.
            let switch_1 = resolve_session_switch_state(true, true, false, true, false, destination.settled_with(None), false, mode);
            assert_eq!(switch_1, SessionSwitchState::WaitingForBind);
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, switch_1, mobile, t0),
                0,
            );
            assert!(!destination.observe(None));

            // Frame 2: topology + first frame arrive after capture (`preparing == false`),
            // but arrival geometry has not settled for two frames yet.
            let t1 = t0 + std::time::Duration::from_millis(16);
            let sample_a = geometry(800., 0);
            let switch_2 = resolve_session_switch_state(true, true, false, false, true, destination.settled_with(Some(&sample_a)), false, mode);
            assert_eq!(switch_2, SessionSwitchState::WaitingForBind);
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, switch_2, mobile, t1),
                0,
            );
            assert!(!travel.as_ref().unwrap().active());
            assert_eq!(pending_mobile_blend, None);
            assert!(!destination.observe(Some(sample_a)));

            // Frame 3: layout changes before settling, keeping the 3D camera held.
            let t2 = t1 + std::time::Duration::from_millis(16);
            let sample_b = geometry(820., 1);
            let switch_3 = resolve_session_switch_state(true, true, false, false, true, destination.settled_with(Some(&sample_b)), false, mode);
            assert_eq!(switch_3, SessionSwitchState::WaitingForBind);
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, switch_3, mobile, t2),
                0,
            );
            assert!(!travel.as_ref().unwrap().active());
            assert_eq!(pending_mobile_blend, None);
            assert!(!destination.observe(Some(sample_b)));

            // Frame 4: second consecutive matching geometry starts the 3D flight
            // on the same frame `destination.observe` settles.
            let t3 = t2 + std::time::Duration::from_millis(16);
            let sample_b2 = geometry(820., 1);
            let switch_4 = resolve_session_switch_state(true, true, false, false, true, destination.settled_with(Some(&sample_b2)), false, mode);
            assert_eq!(switch_4, SessionSwitchState::Running(mode));
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, switch_4, mobile, t3),
                1,
            );
            assert!(destination.observe(Some(sample_b2)));
            if mobile {
                assert_eq!(pending_mobile_blend, Some(1));
            } else {
                assert!(travel.as_ref().unwrap().active());
                assert_eq!(travel.as_ref().unwrap().motion.elapsed(), 0.);
            }
        }
    }

    #[test]
    fn cut_flight_holds_until_bind_then_cuts_3d_camera_without_flight_or_mobile_blend() {
        use super::super::session_transition::Mode;
        let scene_json = serde_json::json!({
            "views": [
                { "eye": [0., 2., 10.], "target": [0., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. },
                { "eye": [10., 2., 10.], "target": [10., 2., 0.], "fov_x": 1.1, "near": 0.05, "far": 400. }
            ],
            "routes": [
                { "from": 0, "to": 1, "points": [[5., 2., 12.]] }
            ]
        });
        let scene = parse_authored_scene(World::Custom("harbor"), scene_json.to_string().as_bytes()).unwrap();
        let mode = Mode::FlyAwayAndIn;
        let t0 = Instant::now();

        assert_eq!(
            resolve_session_switch_state(true, true, true, false, false, true, true, mode),
            SessionSwitchState::Idle,
            "empty destination on a cut flight cuts immediately",
        );

        for mobile in [false, true] {
            let mut travel = None;
            let mut anchored = false;
            let mut pending_mobile_blend = None;
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(0), || 0, SessionSwitchState::Idle, mobile, t0),
                0,
            );

            // While unbound, a drag-preview cut flight holds view 0.
            let wait_switch = resolve_session_switch_state(true, true, true, false, false, true, false, mode);
            assert_eq!(wait_switch, SessionSwitchState::WaitingForBind);
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, wait_switch, mobile, t0),
                0,
            );
            assert!(!travel.as_ref().unwrap().active());
            assert_eq!(pending_mobile_blend, None);

            // Once bound, a cut flight resolves to Idle and cuts immediately to view 1
            // without starting a 2.1s desktop camera flight or arming mobile blend.
            let t1 = t0 + std::time::Duration::from_millis(16);
            let cut_switch = resolve_session_switch_state(true, true, true, false, true, true, false, mode);
            assert_eq!(cut_switch, SessionSwitchState::Idle);
            assert_eq!(
                step_space_traversal(Some(&scene), &mut travel, &mut anchored, &mut pending_mobile_blend, Some(1), || 0, cut_switch, mobile, t1),
                1,
            );
            assert!(!travel.as_ref().unwrap().active());
            assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[1].frame());
            assert_eq!(pending_mobile_blend, None);
        }
    }

    #[test]
    fn bistro_consecutive_nine_view_flights_stay_within_turn_rate_and_detour_bounds() {
        // Flights stay smooth across the 9-view session-flight pipeline
        // (`MAX_TURN_RATE = 250 deg/s`, `MAX_DETOUR = 1.6`).
        use super::super::session_transition::Mode;

        const MAX_TURN_RATE: f32 = 250.0;
        const MAX_DETOUR: f32 = 1.6;
        let doc = serde_json::json!({
            "views": [
                {"eye": [0.0, 2.6, 0.0],  "target": [0.0, 2.6, -5.0],  "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [10.0, 2.6, 2.0], "target": [10.0, 2.6, -3.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [20.0, 2.6, 0.0], "target": [20.0, 2.6, -5.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [30.0, 2.6, 2.0], "target": [30.0, 2.6, -3.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [40.0, 2.6, 4.0], "target": [40.0, 2.6, -1.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [48.0, 2.6, 10.0],"target": [43.0, 2.6, 10.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [48.0, 2.6, 20.0],"target": [43.0, 2.6, 20.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [40.0, 2.6, 28.0],"target": [40.0, 2.6, 23.0], "fov_x": 1.13, "near": 0.05, "far": 400.0},
                {"eye": [30.0, 2.6, 30.0],"target": [30.0, 2.6, 25.0], "fov_x": 1.13, "near": 0.05, "far": 400.0}
            ],
            "routes": [
                {"from": 0, "to": 1, "points": [[5.0, 2.9, 1.4]]},
                {"from": 1, "to": 2, "points": [[13.5, 2.8, 1.8], [16.5, 2.8, 0.8]]},
                {"from": 3, "to": 4, "points": [[35.0, 3.0, 3.5]]},
                {"from": 4, "to": 5, "points": [[44.5, 2.9, 6.2]]},
                {"from": 5, "to": 6, "points": [[49.2, 2.8, 15.0]]},
                {"from": 6, "to": 7, "points": [[45.5, 2.8, 23.0], [42.5, 2.8, 26.0]]},
                {"from": 7, "to": 8, "points": [[35.0, 2.9, 29.8]]}
            ]
        });
        let scene = parse_authored_scene(World::Bistro, doc.to_string().as_bytes()).expect("9-view bistro");
        assert_eq!(scene.views.len(), BISTRO_VIEWS);

        let dt = std::time::Duration::from_secs_f64(1.0 / 60.0);
        let mut now = Instant::now();
        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;
        assert_eq!(
            step_space_traversal(
                Some(&scene),
                &mut travel,
                &mut anchored,
                &mut pending_mobile_blend,
                Some(0),
                || 0,
                SessionSwitchState::Idle,
                false,
                now,
            ),
            0,
        );

        for i in 0..(BISTRO_VIEWS - 1) {
            assert_eq!(
                step_space_traversal(
                    Some(&scene),
                    &mut travel,
                    &mut anchored,
                    &mut pending_mobile_blend,
                    Some(i + 1),
                    || 0,
                    SessionSwitchState::Running(Mode::FlyAwayAndIn),
                    false,
                    now,
                ),
                i + 1,
            );
            let travel = travel.as_mut().expect("step_space_traversal initializes travel");
            assert!(travel.active(), "leg {i}->{} must start a desktop flight", i + 1);
            let mut samples: Vec<(Vec3, Vec3, f32)> = vec![(
                travel.motion.frame().transform.translation,
                travel.motion.velocity(),
                travel.motion.elapsed(),
            )];
            let mut guard = 0usize;
            while travel.motion.moving() && guard < 2000 {
                now += dt;
                let _ = travel.advance(now);
                samples.push((
                    travel.motion.frame().transform.translation,
                    travel.motion.velocity(),
                    travel.motion.elapsed(),
                ));
                guard += 1;
            }
            assert!(!travel.motion.moving(), "leg {i}->{} did not finish within 2000 frames", i + 1);
            assert_eq!(travel.motion.frame(), scene.views[i + 1].frame(), "leg {i}->{} landing frame", i + 1);

            let peak = samples.iter().map(|s| s.1.length()).fold(0.0_f32, f32::max);
            assert!(peak > 0.1, "leg {i}->{} had no motion", i + 1);
            let mut max_turn = 0.0_f32;
            let mut length = 0.0_f32;
            for pair in samples.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                length += a.0.distance(b.0);
                if b.2 > a.2 && a.1.length().min(b.1.length()) > 0.15 * peak {
                    let rate = a.1.angle_between(b.1).to_degrees() / (b.2 - a.2);
                    max_turn = max_turn.max(rate);
                }
            }
            let straight = samples.first().unwrap().0.distance(samples.last().unwrap().0);
            assert!(
                max_turn <= MAX_TURN_RATE,
                "leg {}->{}: turn rate {max_turn:.1} deg/s exceeded {MAX_TURN_RATE}",
                i + 1,
                i + 2
            );
            assert!(
                length <= straight * MAX_DETOUR,
                "leg {}->{}: arc length {length:.2} exceeded {MAX_DETOUR}x straight {straight:.2}",
                i + 1,
                i + 2
            );
        }
    }

    #[test]
    #[ignore = "requires GRAFFITTY_BISTRO_CAMERA_JSON pointing to a local Bistro camera.json pack"]
    fn local_bistro_camera_json_consecutive_flights_stay_within_turn_rate_and_detour_bounds() {
        // Env-gated validation against a real installed Bistro `camera.json` pack
        // (kept out of default tests per AGENTS.md external-world separation).
        use super::super::session_transition::Mode;

        const MAX_TURN_RATE: f32 = 250.0;
        const MAX_DETOUR: f32 = 1.6;
        let path = std::env::var("GRAFFITTY_BISTRO_CAMERA_JSON")
            .expect("set GRAFFITTY_BISTRO_CAMERA_JSON to a local Bistro camera.json path");
        let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("failed to read {path}: {err}"));
        let scene = parse_authored_scene(World::Bistro, bytes.as_slice()).expect("valid Bistro camera.json");
        assert_eq!(scene.views.len(), BISTRO_VIEWS);

        for (hz, mode) in [(60, Mode::FlyAwayAndIn), (120, Mode::FlyAwayAndIn), (60, Mode::FlyAway), (120, Mode::FlyAway)] {
            let dt = std::time::Duration::from_secs_f64(1.0 / f64::from(hz));
            let mut now = Instant::now();
            let mut travel = None;
            let mut anchored = false;
            let mut pending_mobile_blend = None;
            assert_eq!(
                step_space_traversal(
                    Some(&scene),
                    &mut travel,
                    &mut anchored,
                    &mut pending_mobile_blend,
                    Some(0),
                    || 0,
                    SessionSwitchState::Idle,
                    false,
                    now,
                ),
                0,
            );

            let mut i = 0;
            for next in (1..BISTRO_VIEWS).chain((0..BISTRO_VIEWS - 1).rev()) {
                assert_eq!(
                    step_space_traversal(
                        Some(&scene),
                        &mut travel,
                        &mut anchored,
                        &mut pending_mobile_blend,
                        Some(next),
                        || 0,
                        SessionSwitchState::Running(mode),
                        false,
                        now,
                    ),
                    next,
                );
                let travel = travel.as_mut().expect("travel initialized");
                assert!(travel.active(), "bistro pack leg {i}->{} must start a flight", next);
                let mut samples: Vec<(Vec3, Vec3, f32)> = vec![(
                    travel.motion.frame().transform.translation,
                    travel.motion.velocity(),
                    travel.motion.elapsed(),
                )];
                let mut guard = 0usize;
                while travel.motion.moving() && guard < 2000 {
                    now += dt;
                    let _ = travel.advance(now);
                    samples.push((
                        travel.motion.frame().transform.translation,
                        travel.motion.velocity(),
                        travel.motion.elapsed(),
                    ));
                    guard += 1;
                }
                assert!(!travel.motion.moving(), "bistro pack leg {i}->{} did not finish", next);
                assert_eq!(travel.motion.frame(), scene.views[next].frame());

                let peak = samples.iter().map(|s| s.1.length()).fold(0.0_f32, f32::max);
                assert!(peak > 0.1, "bistro pack leg {i}->{} had no motion", next);
                let mut max_turn = 0.0_f32;
                let mut length = 0.0_f32;
                for pair in samples.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    length += a.0.distance(b.0);
                    if b.2 > a.2 && a.1.length().min(b.1.length()) > 0.15 * peak {
                        max_turn = max_turn.max(a.1.angle_between(b.1).to_degrees() / (b.2 - a.2));
                    }
                }
                let straight = samples.first().unwrap().0.distance(samples.last().unwrap().0);
                eprintln!("{mode:?} {hz} Hz leg {i}->{} peak {max_turn:.1} deg/s, length {length:.2}/{straight:.2}", next);
                assert!(max_turn <= MAX_TURN_RATE, "bistro pack leg {i}->{}: turn {max_turn:.1} deg/s", next);
                assert!(length <= straight * MAX_DETOUR, "bistro pack leg {i}->{}: detour {length:.2}/{straight:.2}", next);
                i = next;
            }
        }
    }

    #[test]
    fn fourteen_bistro_tabs_in_one_session_keep_the_same_authored_surface_without_flight() {
        // 14 tabs (more than the 9 views) in one session: switching between tabs
        // 14 and 13 keeps the same authored surface with no 3D session flight,
        // while TabViewSlots keeps all 14 tabs within 0..9.
        let views = sample_views_json(BISTRO_VIEWS, 1.13);
        let doc = format!(
            r#"{{"views":[{views}],"routes":[{{"from":0,"to":1,"points":[[1.5,4,-5]]}}]}}"#
        );
        let scene = parse_authored_scene(World::Bistro, doc.as_bytes()).expect("bistro scene");
        let order = tab_order(World::Bistro);
        let mut slots = TabViewSlots::new(authored_view_count(World::Bistro));
        let tabs: Vec<u64> = (1..=14).collect();
        for &tab in &tabs {
            assert!(resolve_tab_space(&order, &mut slots, &tabs, Some(tab)) < BISTRO_VIEWS);
        }

        let t0 = Instant::now();
        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;
        let initial = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(4),
            || resolve_tab_space(&order, &mut slots, &tabs, Some(14)),
            SessionSwitchState::Idle,
            false,
            t0,
        );
        assert_eq!(initial, 4);
        assert!(!travel.as_ref().unwrap().active());

        // Rapidly switching tabs 14 -> 13 -> 14 -> 13 within the same session never starts a flight.
        for (idx, active_tab) in [13u64, 14, 13].into_iter().enumerate() {
            let at = t0 + std::time::Duration::from_millis((idx as u64 + 1) * 180);
            let space = step_space_traversal(
                Some(&scene),
                &mut travel,
                &mut anchored,
                &mut pending_mobile_blend,
                Some(4),
                || resolve_tab_space(&order, &mut slots, &tabs, Some(active_tab)),
                SessionSwitchState::Idle,
                false,
                at,
            );
            assert_eq!(space, 4, "same-session tab {active_tab} must keep its authored surface");
            assert!(!travel.as_ref().unwrap().active(), "tab switch must not trigger session flight");
            assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[4].frame());
        }
    }

    #[test]
    fn personal_landscape_surface_order_flights_stay_within_turn_rate_and_detour_bounds() {
        // Extends Bistro flight-smoothness bounds (turn <= 250 deg/s, arc <= 1.6x straight)
        // to multi-view personal landscapes following custom `surface_order` and presets.
        use super::super::session_transition::Mode;

        const MAX_TURN_RATE: f32 = 250.0;
        const MAX_DETOUR: f32 = 1.6;
        let hill = World::Custom("snowy-hill");
        let preset = World::Preset("snowy-hill", "dusk");
        let doc = serde_json::json!({
            "views": [
                {"eye": [0.0,  3.0,  0.0], "target": [0.0,  3.0, -5.0], "fov_x": 1.25, "near": 0.05, "far": 1000.0},
                {"eye": [14.0, 3.5,  4.0], "target": [14.0, 3.5, -1.0], "fov_x": 1.25, "near": 0.05, "far": 1000.0},
                {"eye": [28.0, 4.0,  2.0], "target": [28.0, 4.0, -3.0], "fov_x": 1.25, "near": 0.05, "far": 1000.0},
                {"eye": [40.0, 3.2, 10.0], "target": [35.0, 3.2, 10.0], "fov_x": 1.25, "near": 0.05, "far": 1000.0},
                {"eye": [42.0, 3.8, 22.0], "target": [37.0, 3.8, 22.0], "fov_x": 1.25, "near": 0.05, "far": 1000.0},
                {"eye": [30.0, 3.0, 30.0], "target": [30.0, 3.0, 25.0], "fov_x": 1.25, "near": 0.05, "far": 1000.0}
            ],
            "routes": [
                {"from": 2, "to": 0, "points": [[14.0, 4.0, 1.5]]},
                {"from": 0, "to": 4, "points": [[20.0, 4.2, 11.5]]},
                {"from": 4, "to": 1, "points": [[28.0, 4.1, 13.5]]},
                {"from": 1, "to": 3, "points": [[27.0, 3.8, 7.5]]},
                {"from": 3, "to": 5, "points": [[35.5, 3.6, 20.5]]}
            ]
        });
        let scene = parse_authored_scene(hill, doc.to_string().as_bytes()).expect("6-view landscape");
        assert_eq!(view_count(hill, Some(&scene)), 6);
        assert_eq!(view_count(preset, Some(&scene)), 6);

        let mut settings = LandscapeSettings::default();
        settings.surface_order = vec![3, 1, 5, 2, 4, 6];
        let order = space_order(hill, scene.views.len(), &settings);
        assert_eq!(order, vec![2, 0, 4, 1, 3, 5]);
        assert_eq!(space_order(preset, scene.views.len(), &settings), order);

        let dt = std::time::Duration::from_secs_f64(1.0 / 60.0);
        let mut now = Instant::now();
        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;
        assert_eq!(
            step_space_traversal(
                Some(&scene),
                &mut travel,
                &mut anchored,
                &mut pending_mobile_blend,
                Some(order[0]),
                || order[0],
                SessionSwitchState::Idle,
                false,
                now,
            ),
            order[0],
        );

        for pair in order.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            assert_eq!(
                step_space_traversal(
                    Some(&scene),
                    &mut travel,
                    &mut anchored,
                    &mut pending_mobile_blend,
                    Some(to),
                    || to,
                    SessionSwitchState::Running(Mode::FlyAwayAndIn),
                    false,
                    now,
                ),
                to,
            );
            let travel = travel.as_mut().expect("travel initialized");
            assert!(travel.active(), "landscape leg {from}->{to} must start a flight");
            let mut samples: Vec<(Vec3, Vec3, f32)> = vec![(
                travel.motion.frame().transform.translation,
                travel.motion.velocity(),
                travel.motion.elapsed(),
            )];
            let mut guard = 0usize;
            while travel.motion.moving() && guard < 2000 {
                now += dt;
                let _ = travel.advance(now);
                samples.push((
                    travel.motion.frame().transform.translation,
                    travel.motion.velocity(),
                    travel.motion.elapsed(),
                ));
                guard += 1;
            }
            assert!(!travel.motion.moving(), "landscape leg {from}->{to} did not finish");
            assert_eq!(travel.motion.frame(), scene.views[to].frame());

            let peak = samples.iter().map(|s| s.1.length()).fold(0.0_f32, f32::max);
            let mut max_turn = 0.0_f32;
            let mut length = 0.0_f32;
            for step in samples.windows(2) {
                let (a, b) = (step[0], step[1]);
                length += a.0.distance(b.0);
                if b.2 > a.2 && a.1.length().min(b.1.length()) > 0.15 * peak {
                    max_turn = max_turn.max(a.1.angle_between(b.1).to_degrees() / (b.2 - a.2));
                }
            }
            let straight = samples.first().unwrap().0.distance(samples.last().unwrap().0);
            assert!(max_turn <= MAX_TURN_RATE, "landscape leg {from}->{to}: turn {max_turn:.1} deg/s");
            assert!(length <= straight * MAX_DETOUR, "landscape leg {from}->{to}: detour {length:.2}/{straight:.2}");
        }
    }

    #[test]
    fn external_landscape_tab_arrival_and_interrupted_reversal_keep_camera_continuous() {
        // Camera continuity across both Bistro and personal landscapes: holding during
        // wait, smooth Push/Pull dolly, 180 ms reversal with zero camera jump, and exact
        // rest landing on the same place.
        let bounds = [0., 40., 1280., 760.];
        let centre = Vec2::new(bounds[0] + bounds[2] * 0.5, bounds[1] + bounds[3] * 0.5);
        for (world, view_cnt) in [(World::Bistro, BISTRO_VIEWS), (World::Custom("snowy-hill"), 6)] {
            let views = sample_views_json(view_cnt, 1.15);
            let doc = format!(r#"{{"views":[{views}]}}"#);
            let scene = parse_authored_scene(world, doc.as_bytes()).expect("external landscape");
            let view = scene.views[0];
            let distance = view.focus_distance();

            let mut camera = CameraFollow { bounds: Some(bounds), ..Default::default() };
            let from = Follow::REST.dolly(1.6, Vec2::new(540., 380.));
            let to = Follow::REST;
            camera.fitted_view(from, None, None);

            // Waiting for arriving tab panes (`Departure::camera_switch` before `prepare` yields fraction 0):
            // follow and dolly stay pinned at departure.
            let t0 = Instant::now();
            let forward = crate::tab_transition::Departure::arrival_only(13, bounds, 1.);
            let wait_switch = forward.camera_switch(t0);
            assert_eq!((wait_switch.1, wait_switch.2), (0., 1.));
            let wait_fitted = camera.fitted_view(to, None, Some(wait_switch));
            let wait_dolly = camera.dolly.sample(Some(wait_switch), false, 0.0);
            assert_eq!(wait_fitted, from, "{world:?}: camera must not drift while waiting");
            assert_eq!(wait_dolly, 1.0, "{world:?}: dolly stays at 1.0 before phase advances");

            // 180 ms into 420 ms forward switch: both follow and dolly moved continuously.
            forward.prepare(true, t0);
            let t_180 = t0 + std::time::Duration::from_millis(180);
            let mid_switch = forward.camera_switch(t_180);
            assert!(mid_switch.1 > 0.4 && mid_switch.1 < 0.45, "{world:?}: 180ms fraction {}", mid_switch.1);
            let mid_fitted = camera.fitted_view(to, None, Some(mid_switch));
            let mid_dolly = camera.dolly.sample(Some(mid_switch), false, 0.18);
            camera.follow = mid_fitted.dolly(mid_dolly, centre);
            let wall_at_interrupt = camera.wall(view.frame(), distance);
            assert!(mid_dolly > 1.0, "{world:?}: forward Push/Pull dollies in");

            // Interrupt at 180 ms and reverse back (`direction = -1.0`, waiting before `prepare`):
            // displayed camera eye and wall distance must not jump.
            let reverse = crate::tab_transition::Departure::arrival_only(14, bounds, -1.);
            let rev_wait_switch = reverse.camera_switch(t_180);
            assert_ne!(rev_wait_switch.0, mid_switch.0, "{world:?}: reversal gets a fresh switch identity");
            assert_eq!((rev_wait_switch.1, rev_wait_switch.2), (0., -1.));
            let rev_wait_fitted = camera.fitted_view(from, None, Some(rev_wait_switch));
            let rev_wait_dolly = camera.dolly.sample(Some(rev_wait_switch), false, 0.18);
            camera.follow = rev_wait_fitted.dolly(rev_wait_dolly, centre);
            let wall_after_interrupt = camera.wall(view.frame(), distance);
            assert_eq!(rev_wait_fitted, mid_fitted, "{world:?}: reversal wait must keep displayed follow");
            assert_eq!(rev_wait_dolly, mid_dolly, "{world:?}: reversal wait must keep displayed dolly");
            assert!(
                wall_after_interrupt
                    .frame
                    .transform
                    .translation
                    .distance(wall_at_interrupt.frame.transform.translation)
                    < 1e-5,
                "{world:?}: interrupted reversal must not jump world eye"
            );

            // Complete reverse switch (0 -> 1 over 420 ms via `Departure::camera_switch`):
            // lands smoothly back at departure follow & dolly 1.0.
            reverse.prepare(true, t_180);
            let mut prev_eye = wall_after_interrupt.frame.transform.translation;
            for step in 1..=26 {
                let elapsed = (step as f64 / 26.0) * f64::from(crate::tab_transition::DURATION);
                let at = if step == 26 {
                    t_180 + std::time::Duration::from_millis(420)
                } else {
                    t_180 + std::time::Duration::from_secs_f64(elapsed)
                };
                let rev_switch = reverse.camera_switch(at);
                let fitted = camera.fitted_view(from, None, Some(rev_switch));
                let dolly = camera.dolly.sample(Some(rev_switch), false, 0.18 + elapsed);
                camera.follow = fitted.dolly(dolly, centre);
                let eye = camera.wall(view.frame(), distance).frame.transform.translation;
                assert!(eye.is_finite());
                prev_eye = eye;
            }
            assert!((camera.follow.zoom - from.zoom).abs() < 1e-4, "{world:?}: landed zoom");
            assert!((camera.follow.offset - from.offset).length() < 1e-2, "{world:?}: landed offset");
            let rest_eye = CameraFollow { bounds: Some(bounds), follow: from, ..Default::default() }
                .wall(view.frame(), distance)
                .frame
                .transform
                .translation;
            assert!(prev_eye.distance(rest_eye) < 1e-3, "{world:?}: reversed switch must restore destination eye");
        }
    }

    /// Resizing an unfocused window across `1600x900`, `533x900`, and
    /// `1200x500` at `1.0x` and `2.0x` zoom updates both render/camera axes
    /// while keeping background weather animations asleep with zero clock
    /// advance.
    #[test]
    fn inactive_resize_updates_both_canvas_axes_while_weather_clock_stays_asleep() {
        use graffitty_scene_core::world_sheet::{Wall, sheet_point, sheet_to_screen};

        let t0 = Instant::now();
        let mut clock = WeatherClock::default();
        clock.set_awake(true);
        assert_eq!(clock.advance(t0), 0.);
        let frozen_time = clock.advance(t0 + std::time::Duration::from_millis(50));
        assert!((frozen_time - 0.05).abs() < 1e-4);

        let initial_awake = graffitty_world_core::weather::weather_awake(false, false, None);
        assert!(!initial_awake, "unfocused idle window must keep weather asleep");
        clock.set_awake(initial_awake);
        assert!(clock.paused && clock.last.is_none());

        let mut camera = CameraFollow::default();
        let mut now = t0 + std::time::Duration::from_millis(50);
        let mut projected_spans: Vec<[f32; 2]> = Vec::new();
        for zoom in [1.0_f32, 2.0_f32] {
            for extent in [[1600., 900.], [533., 900.], [1200., 500.]] {
                for backing in [1.0_f32, 2.0_f32] {
                    let expected = [
                        (extent[0] * backing).round() as u32,
                        (extent[1] * backing).round() as u32,
                    ];
                    assert_eq!(
                        crate::layer_pass_wgpu::bounded_extent(extent, backing, 8192),
                        Some(expected),
                        "inactive resize {extent:?} @ {backing}x updates both GPU texture axes"
                    );
                }

                camera.bounds = Some([0., 0., extent[0], extent[1]]);
                camera.follow = Follow { zoom, offset: Vec2::new(40., -20.) };
                let (w, h, centre) = camera.canvas();
                assert_eq!((w, h), (extent[0], extent[1]));
                assert_eq!(centre, Vec2::new(extent[0] * 0.5, extent[1] * 0.5));

                let view = AuthoredView {
                    eye: [0.; 3],
                    target: [0., 0., -6.],
                    fov_x: std::f32::consts::FRAC_PI_3,
                    near: 0.05,
                    far: 2000.,
                };
                let wall = camera.wall(view.frame(), view.focus_distance());
                assert!(wall.frame.transform.translation.is_finite());
                assert!(wall.frame.rect[2] > 0. && wall.frame.rect[3] > 0.);
                assert_eq!(wall.area, [0., 0., extent[0], extent[1]]);
                let expected_zoom = world_follow::bounded_zoom(zoom, camera.reach());
                let expected_distance = view.focus_distance() / expected_zoom;
                assert!(
                    (wall.distance - expected_distance).abs() < 1e-4,
                    "inactive resize {extent:?} at zoom {zoom}: wall distance {} != {expected_distance}",
                    wall.distance
                );
                let map = sheet_to_screen(
                    Wall::resting(view.frame(), view.focus_distance(), extent[0] / extent[1]),
                    wall.frame,
                    extent,
                )
                .expect("resized inactive wall homography");
                let top_left = sheet_point(map, [0., 0.], view.near).expect("top-left in front of near plane");
                let bottom_right =
                    sheet_point(map, [1., 1.], view.near).expect("bottom-right in front of near plane");
                assert!(
                    top_left[0].is_finite()
                        && top_left[1].is_finite()
                        && bottom_right[0].is_finite()
                        && bottom_right[1].is_finite(),
                    "projected corners must stay finite for {extent:?} at zoom {zoom}: {top_left:?}, {bottom_right:?}"
                );
                let span = [bottom_right[0] - top_left[0], bottom_right[1] - top_left[1]];
                assert!(
                    (span[0] - extent[0] * expected_zoom).abs() < 1e-2
                        && (span[1] - extent[1] * expected_zoom).abs() < 1e-2,
                    "projected wall span {span:?} must scale with extent {extent:?} and zoom {expected_zoom}"
                );
                assert!(
                    projected_spans
                        .iter()
                        .all(|prev| (prev[0] - span[0]).abs() > 1. || (prev[1] - span[1]).abs() > 1.),
                    "projected wall span {span:?} must change across zooms and aspect ratios"
                );
                projected_spans.push(span);

                now += std::time::Duration::from_millis(300);
                let awake = graffitty_world_core::weather::weather_awake(false, false, None);
                assert!(!awake, "resizing without focus must not wake background weather");
                clock.set_awake(awake);
                let elapsed = clock.advance(now);
                assert!(
                    clock.paused && clock.last.is_none() && (elapsed - frozen_time).abs() < 1e-6,
                    "inactive resize {extent:?} at zoom {zoom} advanced weather clock: {elapsed} vs {frozen_time}"
                );
            }
        }
    }

    #[test]
    fn follow_server_window_resize_preserves_authored_wall_attachment_and_camera_eye() {
        // Wall-attachment & camera-eye invariants: shrinking the render window (2560x1600 ->
        // 1600x1000 -> 1400x900) under Follow Server keeps the resting page attached to the
        // authored 3D surface center (< 0.001 drift), keeps the resting camera eye fixed (<
        // 0.001), and projects all 4 sheet corners cleanly.
        use graffitty_scene_core::world_sheet::{Wall, sheet_point, sheet_to_screen, visible_outline};

        let views = sample_views_json(BISTRO_VIEWS, 1.15);
        let doc = format!(r#"{{"views":[{views}]}}"#);
        let scene = parse_authored_scene(World::Bistro, doc.as_bytes()).expect("bistro scene");
        let view = scene.views[0];
        let authored = view.frame();
        let distance = view.focus_distance();
        let expected_centre = authored.transform.translation + distance * (authored.transform.rotation * Vec3::NEG_Z);

        let mut initial_attached: Option<Vec3> = None;
        for bounds in [
            [0., 34., 2560., 1566.],
            [0., 34., 1600., 966.],
            [0., 34., 1400., 866.],
        ] {
            let [_, _, w, h] = bounds;
            let camera = CameraFollow { bounds: Some(bounds), follow: Follow::REST, ..Default::default() };
            let wall = camera.wall(authored, distance);
            let eye_error = wall.frame.transform.translation.distance(authored.transform.translation);
            assert!(eye_error < 1e-5, "bounds {bounds:?}: resting eye drifted by {eye_error}");

            let world_wall = Wall::resting(wall.frame, wall.distance, w / h);
            let attached = world_wall.point([0.5, 0.5]);
            assert!(
                attached.distance(expected_centre) < 1e-4,
                "bounds {bounds:?}: wall centre deviated from authored surface"
            );
            if let Some(first) = initial_attached {
                assert!(
                    attached.distance(first) < 1e-4,
                    "bounds {bounds:?}: wall attachment drifted on window resize"
                );
            } else {
                initial_attached = Some(attached);
            }

            let map = sheet_to_screen(world_wall, wall.frame, [w, h]).expect("resting wall homography");
            for (uv, expected) in [
                ([0., 0.], [0., 0.]),
                ([1., 0.], [w, 0.]),
                ([1., 1.], [w, h]),
                ([0., 1.], [0., h]),
            ] {
                let pt = sheet_point(map, uv, 0.05).expect("sheet corner in front of near plane");
                assert!(
                    (pt[0] - expected[0]).abs() < 1e-2 && (pt[1] - expected[1]).abs() < 1e-2,
                    "bounds {bounds:?} uv {uv:?}: {pt:?} != {expected:?}"
                );
            }
            assert_eq!(visible_outline(world_wall, wall.frame, [w, h], 0.05).len(), 4);
        }

        // Zooming (0.75) + panning (60, 30) moves the eye away; returning to Main (Follow::REST)
        // restores the exact authored eye and wall attachment.
        let bounds = [0., 34., 1400., 866.];
        let centre = Vec2::new(bounds[0] + bounds[2] * 0.5, bounds[1] + bounds[3] * 0.5);
        let dolly = Follow::REST.dolly(0.75, centre);
        let navigated_follow = Follow { offset: dolly.offset + Vec2::new(60., 30.), ..dolly };
        let navigated = CameraFollow { bounds: Some(bounds), follow: navigated_follow, ..Default::default() }
            .wall(authored, distance);
        assert!(navigated.frame.transform.translation.distance(authored.transform.translation) > 0.01);
        let returned = CameraFollow { bounds: Some(bounds), follow: Follow::REST, ..Default::default() }
            .wall(authored, distance);
        assert!(returned.frame.transform.translation.distance(authored.transform.translation) < 1e-5);
        let returned_wall = Wall::resting(returned.frame, returned.distance, bounds[2] / bounds[3]);
        assert!(returned_wall.point([0.5, 0.5]).distance(initial_attached.unwrap()) < 1e-4);
    }

    #[test]
    fn empty_subtab_frames_initial_view_tracks_deep_zoom_and_transitions_session_wall() {
        use super::super::session_transition::Mode;
        use graffitty_scene_core::world_sheet::{Wall, screen_to_sheet, sheet_at};

        // Two authored 3D walls placed away from the origin, connected by a route.
        let doc = serde_json::json!({
            "views": [
                { "eye": [4.0, 2.5, -3.6], "target": [4.0, 2.5, -6.0], "fov_x": 1.1, "near": 0.05, "far": 400.0 },
                { "eye": [-5.0, 3.0, -1.6], "target": [-5.0, 3.0, -4.0], "fov_x": 1.1, "near": 0.05, "far": 400.0 }
            ],
            "routes": [
                { "from": 0, "to": 1, "points": [[0.0, 2.8, -2.0]] }
            ]
        });
        let scene = parse_authored_scene(World::Custom("harbor"), doc.to_string().as_bytes()).unwrap();
        let t0 = Instant::now();
        let at = |ms| t0 + std::time::Duration::from_millis(ms);

        // 1. Entering an empty 0-pane subtab immediately frames authored view 0 (never Vec3::ZERO).
        let mut travel = None;
        let mut anchored = false;
        let mut pending_mobile_blend = None;
        let space = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(0),
            || 0,
            SessionSwitchState::Idle,
            false,
            t0,
        );
        assert_eq!(space, 0);
        assert!(anchored);
        let rest = travel.as_ref().unwrap().motion.frame();
        assert_eq!(rest, scene.views[0].frame());
        assert!(rest.transform.translation.length() > 1.0, "must frame authored wall, not origin");
        assert!(!travel.as_ref().unwrap().active());

        // 2. Deep zoom on an empty 3D subtab (0.65 -> 0.25): ink pulls back to 4x sheet depth,
        //    scenery follows within the pinch range and softens beyond it.
        let area = [0.0_f32, 34.0, 800.0, 566.0];
        let viewport = [800.0_f32, 566.0];
        let distance = scene.views[0].focus_distance();
        let forward = rest.transform.rotation * Vec3::NEG_Z;
        let sheet_centre = rest.transform.translation + forward * distance;
        let wall = Wall::resting(rest, distance, viewport[0] / viewport[1]);

        let (zoom_65, _) = world_follow::terminal_camera(
            rest,
            distance,
            area,
            Follow { zoom: 0.65, offset: Vec2::new(140.0, 111.0) },
        );
        assert!(zoom_65.transform.translation.distance(rest.transform.translation) > 0.1);

        let centre_offset = Vec2::new(area[0] + area[2] * 0.5, area[1] + area[3] * 0.5) * (1.0 - 0.25);
        let (zoom_25, ink_depth) = world_follow::terminal_camera(
            rest,
            distance,
            area,
            Follow { zoom: 0.25, offset: centre_offset },
        );
        let scene_eye = world_follow::scenery_eye(rest.transform.translation, forward, zoom_25.transform.translation, distance);
        let scene_depth = (sheet_centre - scene_eye).dot(forward);
        assert!((ink_depth / distance - 4.0).abs() < 1e-4, "ink depth ratio {}", ink_depth / distance);
        assert!((scene_depth - ink_depth).abs() < distance * 1e-4);
        let deep = graffitty_scene_core::main_detent::MIN_ZOOM * 0.5;
        let far_eye = sheet_centre - forward * (distance / deep);
        let limited = world_follow::scenery_eye(rest.transform.translation, forward, far_eye, distance);
        let ratio = (sheet_centre - limited).dot(forward) / distance;
        assert!((ratio - world_follow::bounded_zoom(deep, world_follow::REACH).recip()).abs() < 1e-3);
        assert!(ratio > 4. && ratio < deep.recip());
        assert_eq!(zoom_25.transform.rotation, rest.transform.rotation);
        let inv = screen_to_sheet(wall, zoom_25, viewport).expect("sheet UV inverse on empty subtab");
        let uv = sheet_at(inv, [viewport[0] * 0.5, viewport[1] * 0.5], 0.05).expect("centre ray hits wall");
        assert!((uv[0] - 0.5).abs() < 1e-3 && (uv[1] - 0.5).abs() < 1e-3, "centre UV {uv:?}");

        // 3. Session switch on a 0-pane subtab tab (`bound=true, empty_destination=false`) flies to wall 1.
        let running = resolve_session_switch_state(true, true, false, false, true, true, false, Mode::FlyAwayAndIn);
        assert_eq!(running, SessionSwitchState::Running(Mode::FlyAwayAndIn));
        let dest = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(1),
            || 0,
            running,
            false,
            at(100),
        );
        assert_eq!(dest, 1);
        assert!(travel.as_ref().unwrap().active(), "0-pane subtab session switch must fly to wall 1");
        let mid = travel.as_mut().unwrap().advance(at(1150)).expect("mid-flight pose");
        assert!(mid.transform.translation.distance(scene.views[0].frame().transform.translation) > 0.5);
        assert!(travel.as_mut().unwrap().advance(at(2300)).is_none());
        assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[1].frame());
        assert!(!travel.as_ref().unwrap().active());

        // 4. Empty destination without any visible tabs (`empty_destination=true`) cuts cleanly to wall 0
        //    rather than staying stuck on wall 1.
        let cut_empty = resolve_session_switch_state(true, true, false, false, false, true, true, Mode::FlyAwayAndIn);
        assert_eq!(cut_empty, SessionSwitchState::Idle);
        let back = step_space_traversal(
            Some(&scene),
            &mut travel,
            &mut anchored,
            &mut pending_mobile_blend,
            Some(0),
            || 0,
            cut_empty,
            false,
            at(2400),
        );
        assert_eq!(back, 0);
        assert_eq!(travel.as_ref().unwrap().motion.frame(), scene.views[0].frame());
    }

    /// At the world-pack/runtime boundary: sequential switches across a 2-view
    /// custom pack (with a turned second view), a custom-lighting pack, a
    /// stale/broken pack refusal that leaves the previous loaded world intact, and
    /// return to Flat 3D.
    #[test]
    fn custom_world_switch_sequence_discovers_turned_views_adopts_lighting_and_refuses_stale_pack()
    -> anyhow::Result<()> {
        let dir = TempDir::new("pack-switch-sequence");
        let allow: fn(&str) -> bool = |id| matches!(id, "starter-a" | "custom-b" | "stale-c");

        // 1. Starter pack with 2 authored views where the second view is turned 90°.
        let starter_id = World::Custom("starter-a");
        let starter_dir = dir.0.join("custom/starter-a");
        std::fs::create_dir_all(&starter_dir)?;
        let starter_camera = serde_json::json!({
            "eye": DEFAULT_VIEW.eye,
            "target": DEFAULT_VIEW.target,
            "fov_y": DEFAULT_VIEW.fov_y,
            "near": DEFAULT_VIEW.near,
            "far": DEFAULT_VIEW.far,
            "views": [
                {"eye": [0.0, 2.0, 5.0], "target": [0.0, 2.0, 0.0], "fov_x": 1.15, "near": 0.05, "far": 400.0},
                {"eye": [8.0, 2.0, 4.0], "target": [2.0, 2.0, 4.0], "fov_x": 1.15, "near": 0.05, "far": 400.0}
            ]
        });
        std::fs::write(starter_dir.join("camera.json"), starter_camera.to_string())?;
        std::fs::write(starter_dir.join("init.lua"), folder_script(starter_id, DEFAULT_VIEW))?;
        std::fs::write(starter_dir.join("starter-a.mesh"), b"GFT1")?;
        write_manifest(&starter_dir, "starter-a", "*");

        let starter_assets = folder_assets_with(starter_id, &starter_dir, Some(&dir.0), allow)?;
        assert!(!starter_assets.baked_lighting);
        let starter = Preview::from_folder(starter_id, starter_dir.clone())?;
        assert_eq!(starter.id, starter_id);
        let starter_scene = starter.authored.as_ref().expect("starter authored views");
        assert_eq!(starter_scene.views.len(), 2);
        assert_eq!(view_count(starter_id, Some(starter_scene)), 2);
        let turned = starter_scene.views[1];
        let turned_forward = turned.frame().transform.rotation * Vec3::NEG_Z;
        let expected_forward = (Vec3::from(turned.target) - Vec3::from(turned.eye)).normalize();
        assert!(
            turned_forward.distance(expected_forward) < 1e-5,
            "turned second view forward {turned_forward:?} != {expected_forward:?}"
        );

        // 2. Second custom pack replaces lighting and camera pose.
        let custom_id = World::Custom("custom-b");
        let custom_dir = dir.0.join("custom/custom-b");
        std::fs::create_dir_all(&custom_dir)?;
        let custom_view = View {
            eye: [12.0, 5.0, -3.0],
            target: [12.0, 5.0, -8.0],
            ..DEFAULT_VIEW
        };
        let custom_camera = serde_json::json!({
            "baked_lighting": true,
            "eye": custom_view.eye,
            "target": custom_view.target,
            "fov_y": custom_view.fov_y,
            "near": custom_view.near,
            "far": custom_view.far,
            "views": [
                {"eye": custom_view.eye, "target": custom_view.target, "fov_x": 1.15, "near": 0.05, "far": 400.0}
            ]
        });
        std::fs::write(custom_dir.join("camera.json"), custom_camera.to_string())?;
        std::fs::write(custom_dir.join("init.lua"), folder_script(custom_id, custom_view))?;
        std::fs::write(custom_dir.join("custom-b.mesh"), b"GFT1")?;
        write_manifest(&custom_dir, "custom-b", "*");

        let custom_assets = folder_assets_with(custom_id, &custom_dir, Some(&dir.0), allow)?;
        assert!(custom_assets.baked_lighting);
        let mut custom = Preview::from_folder(custom_id, custom_dir.clone())?;
        assert_eq!(custom.id, custom_id);
        assert!(custom.baked_lighting);
        custom.world.tick(0., 1.)?;
        assert_eq!(custom.world.camera().expect("custom-b camera").eye, custom_view.eye);

        // 3. Stale/incompatible pack is refused before Lua runs; broken Lua also fails,
        //    leaving the active `custom-b` preview unaffected.
        let stale_id = World::Custom("stale-c");
        let stale_dir = dir.0.join("custom/stale-c");
        std::fs::create_dir_all(&stale_dir)?;
        write_sample_world_folder(&stale_dir, stale_id, DEFAULT_VIEW);
        write_manifest(&stale_dir, "stale-c", ">=999.0.0");
        std::fs::write(stale_dir.join("init.lua"), "error('stale pack executed')")?;
        let stale_err = folder_assets_with(stale_id, &stale_dir, Some(&dir.0), allow)
            .err()
            .expect("incompatible pack must be refused");
        assert!(!format!("{stale_err:#}").contains("stale pack executed"), "{stale_err:#}");

        write_manifest(&stale_dir, "stale-c", "*");
        std::fs::write(stale_dir.join("init.lua"), "function update( broken")?;
        assert!(folder_assets_with(stale_id, &stale_dir, Some(&dir.0), allow).is_err());

        custom.world.tick(0.016, 1.)?;
        assert_eq!(custom.id, custom_id);
        assert_eq!(custom.world.camera().expect("kept custom-b camera").eye, custom_view.eye);

        // 4. Flat 3D and Flat 2D require no external preview runtime.
        assert!(Preview::new(World::Flat3D)?.is_none());
        assert!(Preview::new(World::Flat2D)?.is_none());
        Ok(())
    }

    /// (unit scope): verifies a 1024-capped wgpu device never allocates past
    /// `max_texture_dimension_2d`, `WeatherGpu::prepare` reuses its output
    /// texture when unchanged and reallocates across `1x -> 2x -> 1x`
    /// backing-scale changes, and `retained_redraw` gates idle vs invalidated
    /// frames. Note: end-to-end scenery `Gpu` resize detection in
    /// `Preview::paint` remains under the `LayerCommands`/`App`
    /// (`gpui/test-support`) gap.
    #[test]
    fn viewport_limit_respects_1024_device_cap_and_weather_target_reallocates_on_scale_change()
    -> anyhow::Result<()> {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default()))?;
        let mut limits = wgpu::Limits::downlevel_defaults()
            .using_resolution(adapter.limits())
            .using_alignment(adapter.limits());
        let cap = 1024u32.min(adapter.limits().max_texture_dimension_2d);
        limits.max_texture_dimension_2d = cap;
        let (capped_device, _capped_queue) = gpui::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("world_viewport_limit_test"),
                required_limits: limits,
                ..Default::default()
            },
        ))?;
        assert_eq!(capped_device.limits().max_texture_dimension_2d, cap);

        let format = wgpu::TextureFormat::Rgba8Unorm;
        for logical in [
            [800., 500.],
            [1024., 1024.],
            [1025., 1024.],
            [1500., 900.],
            [3200., 100.],
            [100., 3200.],
            [800., 500.],
        ] {
            match crate::layer_pass_wgpu::bounded_extent(
                logical,
                1.0,
                capped_device.limits().max_texture_dimension_2d,
            ) {
                Some(extent) => {
                    assert!(extent[0] <= cap && extent[1] <= cap, "{logical:?} -> {extent:?}");
                    let tex = texture(&capped_device, format, extent, wgpu::TextureUsages::COPY_SRC);
                    assert_eq!([tex.width(), tex.height()], extent);
                }
                None => {
                    assert!(
                        logical[0].max(logical[1]) > cap as f32,
                        "in-bounds {logical:?} must not be rejected under cap {cap}"
                    );
                }
            }
        }

        // Fixed logical viewport moving across displays (1.0x -> 2.0x -> 1.0x):
        // unchanged idle draws reuse the weather output texture; backing scale changes
        // reallocate it to the new extent.
        let (device, _queue) = gpui::block_on(adapter.request_device(&Default::default()))?;
        let max_dim = device.limits().max_texture_dimension_2d;
        let s1 = crate::layer_pass_wgpu::bounded_extent([400., 250.], 1.0, max_dim)
            .expect("1x extent fits");
        let s2 = crate::layer_pass_wgpu::bounded_extent([400., 250.], 2.0, max_dim)
            .expect("2x extent fits");
        assert_eq!((s1, s2), ([400, 250], [800, 500]));

        let mut weather_gpu = None;
        let first = WeatherGpu::prepare(&mut weather_gpu, &device, format, s1).output.clone();
        let reused_1x = WeatherGpu::prepare(&mut weather_gpu, &device, format, s1).output.clone();
        assert!(Rc::ptr_eq(&first, &reused_1x), "unchanged 1x idle frame must reuse output texture");

        let moved_2x = WeatherGpu::prepare(&mut weather_gpu, &device, format, s2).output.clone();
        assert!(!Rc::ptr_eq(&first, &moved_2x));
        assert_eq!([moved_2x.width(), moved_2x.height()], s2);
        let reused_2x = WeatherGpu::prepare(&mut weather_gpu, &device, format, s2).output.clone();
        assert!(Rc::ptr_eq(&moved_2x, &reused_2x), "unchanged 2x idle frame must reuse output texture");

        let back_1x = WeatherGpu::prepare(&mut weather_gpu, &device, format, s1).output.clone();
        assert!(!Rc::ptr_eq(&moved_2x, &back_1x));
        assert_eq!([back_1x.width(), back_1x.height()], s1);

        let pose = DEFAULT_VIEW.pose();
        for mode in [Materials::Desktop, Materials::Retained(512 << 20)] {
            assert!(!retained_redraw(mode, true, false, Some(pose), pose), "idle unchanged skips redraw");
            assert!(retained_redraw(mode, true, true, Some(pose), pose), "invalidation requests redraw");
        }
        Ok(())
    }

    /// A folder under a
    /// parent path with spaces loads cleanly, while a folder whose name
    /// disagrees with `world.json`'s `id`, a stale folder missing `init.lua`,
    /// and an uninstalled world ID are refused before running Lua without
    /// disturbing the active preview.
    #[test]
    fn spaced_world_folder_loads_and_mismatched_or_stale_folders_are_refused() -> anyhow::Result<()> {
        let dir = TempDir::new("spaced-folder-switch");
        let parent = dir.0.join("With Spaces");
        let allow: fn(&str) -> bool = |id| {
            matches!(
                id,
                "spaced-folder-packed" | "Renamed Folder" | "renamed-folder-packed"
            )
        };

        // 1. Valid world folder under a parent path containing spaces loads and ticks.
        let spaced_id = World::Custom("spaced-folder-packed");
        let spaced_dir = parent.join("spaced-folder-packed");
        std::fs::create_dir_all(&spaced_dir)?;
        write_sample_world_folder(&spaced_dir, spaced_id, DEFAULT_VIEW);
        let assets = folder_assets_with(spaced_id, &spaced_dir, None, allow)?;
        assert!(!assets.baked_lighting);
        let mut active = Preview::from_folder(spaced_id, spaced_dir.clone())?;
        assert_eq!(active.id, spaced_id);
        active.world.tick(0., 1.)?;
        assert_eq!(
            active.world.camera().expect("spaced folder camera").eye,
            DEFAULT_VIEW.eye
        );

        // 2. Folder name != world.json id is refused before init.lua executes.
        let renamed_id = World::Custom("Renamed Folder");
        let renamed_dir = parent.join("Renamed Folder");
        std::fs::create_dir_all(&renamed_dir)?;
        write_sample_world_folder(&renamed_dir, renamed_id, DEFAULT_VIEW);
        write_manifest(&renamed_dir, "renamed-folder-packed", "*");
        std::fs::write(renamed_dir.join("init.lua"), "error('renamed folder executed')")?;

        let mismatch_err = folder_assets_with(renamed_id, &renamed_dir, None, allow)
            .err()
            .expect("folder named apart from its world.json id must be refused");
        let mismatch_msg = format!("{mismatch_err:#}");
        assert!(
            mismatch_msg.contains("world.json id does not match"),
            "expected manifest id mismatch error, got: {mismatch_msg}"
        );
        assert!(
            !mismatch_msg.contains("renamed folder executed"),
            "mismatched folder script must not run: {mismatch_msg}"
        );
        let from_folder_err = Preview::from_folder(renamed_id, renamed_dir)
            .err()
            .expect("Preview::from_folder must refuse mismatched manifest id");
        assert!(
            !format!("{from_folder_err:#}").contains("renamed folder executed"),
            "{from_folder_err:#}"
        );

        // 3. Stale folder without init.lua and uninstalled ID are both refused.
        let stale_id = World::Custom("missing-folder-packed");
        let stale_dir = parent.join("missing-folder-packed");
        std::fs::create_dir_all(&stale_dir)?;
        assert!(folder_assets_with(stale_id, &stale_dir, None, allow).is_err());
        assert!(Preview::from_folder(stale_id, stale_dir).is_err());
        let missing_err = Preview::new(stale_id)
            .err()
            .expect("uninstalled world id must be refused");
        assert!(
            format!("{missing_err:#}").contains("missing personal world folder"),
            "{missing_err:#}"
        );

        // 4. Previously loaded spaced-folder preview stays intact after all refusals.
        active.world.tick(0.016, 1.)?;
        assert_eq!(active.id, spaced_id);
        assert_eq!(
            active.world.camera().expect("kept spaced folder camera").eye,
            DEFAULT_VIEW.eye
        );
        Ok(())
    }
}

impl Preview {
    /// The scenery has streamed in and drawn once: no stream or mesh request
    /// is open and the target has painted; a props world has no load pending.
    /// `Err` once the world stopped.
    pub(super) fn scenery_ready(&self) -> Result<bool, String> {
        if let Some(failure) = &self.failure {
            return Err(failure.clone());
        }
        if let Some(props) = &self.props {
            return Ok(props.pending.is_none() && props.gpu.is_some());
        }
        Ok(self.stream.is_none() && self.request.is_none() && self.gpu.as_ref().is_some_and(|gpu| gpu.painted))
    }
}
