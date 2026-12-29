//! Flat workspace framing uses the same logical pane rectangles as input and graph editing.
use super::*;
use graffitty_scene_core::{inspection, workspace_outline};
use std::cell::RefCell;

/// Paint back to front. Hit testing traverses this order in reverse.
/// `raised` lists the panes drawn above the rest, bottom to top (a moved
/// Expand keeps the sheet it leaves under the new one).
pub(super) fn pane_layers(
    panes: &[SessionId], raised: Vec<u64>, carried: Vec<u64>,
) -> impl DoubleEndedIterator<Item = SessionId> {
    let below: Vec<SessionId> = panes.iter().copied().filter(|p| !raised.contains(&p.0)).collect();
    let above: Vec<SessionId> = raised.into_iter().map(SessionId).filter(|p| panes.contains(p)).collect();
    below.into_iter().chain(above).chain(carried.into_iter().map(SessionId))
}

/// Use the same displayed transform for picking and pane attachments.
pub(super) fn pane_layer<K>(key: K, z: i32, rest: [f32; 4], shown: [f32; 4])
    -> Option<graffitty_scene_core::pane_stack::PaneLayer<K>>
{
    use graffitty_scene_core::{glam::{Affine2, Vec2}, pane_stack::PaneLayer};
    let size = Vec2::new(rest[2], rest[3]);
    if size.min_element() <= 0. { return None; }
    let scale = Vec2::new(shown[2], shown[3]) / size;
    let origin = Vec2::new(shown[0], shown[1]);
    PaneLayer::new(key, z, size, Affine2::from_scale_angle_translation(scale, 0., origin))
}

/// The workspace renderer installed in this window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, gpui::Action)]
#[action(namespace = view, no_json)]
pub(super) enum World {
    #[default]
    Flat2D,
    Flat3D,
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    Bistro,
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    Custom(&'static str),
    /// One `presets` entry of a world's `world.json`: (base id, preset id).
    /// Assets and `[worlds.<id>]` settings follow the base world.
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    Preset(&'static str, &'static str),
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
type WorldFolders = std::collections::BTreeMap<String, std::path::PathBuf>;

#[cfg(all(feature = "world-preview", wgpu_renderer))]
static WORLD_FOLDERS: std::sync::OnceLock<WorldFolders> = std::sync::OnceLock::new();

#[cfg(all(feature = "world-preview", wgpu_renderer))]
pub(super) fn configure_world_folders(config: &graffitty_client_config::config::Resolved) -> anyhow::Result<()> {
    let default_root = super::commands::platform_dirs().data.map(|data| data.join("worlds"));
    let folders = world_folders(config, default_root)?;
    WORLD_FOLDERS.set(folders).map_err(|_| anyhow::anyhow!("World folders already initialized"))
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn world_folders(config: &graffitty_client_config::config::Resolved, default_root: Option<std::path::PathBuf>) -> anyhow::Result<WorldFolders> {
    graffitty_client_config::world_folders(config, default_root, "init.lua", |message| {
        eprintln!("{message}");
    }).map_err(anyhow::Error::msg)
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
pub(super) fn configured_world_folder(id: World) -> Option<std::path::PathBuf> {
    WORLD_FOLDERS.get()?.get(id.path())
        .filter(|folder| folder.join("init.lua").is_file())
        .cloned()
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn custom_worlds(folders: &WorldFolders) -> impl Iterator<Item = &str> {
    folders.iter().filter_map(|(id, folder)| {
        let id = id.as_str();
        (!standard_world(id) && folder.join("init.lua").is_file()).then_some(id)
    })
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn standard_world(id: &str) -> bool {
    matches!(id, "flat-2d" | "flat-3d" | "bistro")
}

/// Managed custom worlds after the configured ones: a configured folder
/// keeps its ID, so each ID is listed once.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn managed_customs<'a>(
    managed: impl IntoIterator<Item = &'static str> + 'a,
    configured: Option<&'a WorldFolders>,
) -> impl Iterator<Item = &'static str> + 'a {
    managed.into_iter().filter(move |&id| {
        !standard_world(id) && !configured.is_some_and(|folders| custom_worlds(folders).any(|c| c == id))
    })
}

/// Manifest text fit for one menu row. Palette paths split at `::`, so it
/// keeps a single segment.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn display_name(name: &str) -> Option<gpui::SharedString> {
    let name = name.trim().replace("::", ":");
    (!name.is_empty() && !name.chars().any(char::is_control)).then(|| name.into())
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
type WorldManifest = std::sync::Arc<graffitty_world_installer::Manifest>;

/// `world`'s `world.json`. A configured folder wins, as it does for assets;
/// other worlds use the installer. Both are cached, so menus never read a
/// manifest per frame.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn manifest(world: World) -> Option<WorldManifest> {
    let id = world.path();
    if let Some(folder) = WORLD_FOLDERS.get().and_then(|folders| folders.get(id)) {
        return configured_manifest(id, folder);
    }
    super::world_downloads::installer()?.manifest(id)
}

/// A configured folder's manifest, re-read at most every 2 s. Keys are the
/// configured IDs, so the cache stays as small as [`WORLD_FOLDERS`].
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn configured_manifest(id: &str, folder: &std::path::Path) -> Option<WorldManifest> {
    use std::{collections::BTreeMap, sync::Mutex, time::{Duration, Instant}};
    const REFRESH: Duration = Duration::from_secs(2);
    static CACHE: Mutex<BTreeMap<String, (Instant, Option<WorldManifest>)>> = Mutex::new(BTreeMap::new());
    let mut cache = CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((read, manifest)) = cache.get(id) && read.elapsed() < REFRESH {
        return manifest.clone();
    }
    // A source world without world.json is valid: it shows its ID.
    let manifest = graffitty_world_installer::Manifest::read_for(folder, Some(id)).ok().map(std::sync::Arc::new);
    cache.insert(id.to_owned(), (Instant::now(), manifest.clone()));
    manifest
}

/// The most distinct preset IDs one run keeps. A manifest lists at most 32;
/// beyond this, new presets are left out instead of leaking more.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
const MAX_PRESET_IDS: usize = 256;

/// One `'static` copy per distinct preset ID, as `World::Preset` needs.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn intern_preset(id: &str) -> Option<&'static str> {
    use std::{collections::BTreeSet, sync::Mutex};
    static IDS: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut ids = IDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    intern_bounded(&mut ids, id, MAX_PRESET_IDS)
}

#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn intern_bounded(ids: &mut std::collections::BTreeSet<&'static str>, id: &str, max: usize) -> Option<&'static str> {
    if let Some(&known) = ids.get(id) {
        return Some(known);
    }
    if ids.len() >= max {
        return None;
    }
    let id: &'static str = Box::leak(id.to_owned().into_boxed_str());
    ids.insert(id);
    Some(id)
}

/// [`World::from_path`] over `choices` in menu order. A selection path
/// matches first: `bistro/night` is Bistro's Night, never a folder `night`,
/// even after that preset or world is removed.
pub(crate) fn select_world(choices: &[World], path: &str) -> Option<World> {
    if let Some(&world) = choices.iter().find(|world| world.selection_path() == path) {
        return Some(world);
    }
    if graffitty_client_config::world_selection_base(path).is_some() {
        return None;
    }
    let id = graffitty_client_config::world_folder_id(path).unwrap_or(path);
    choices.iter().copied().find(|world| world.path() == id)
}

/// Resolves a selection saved in `world-startup.json`: exact preset match
/// first, else the same base world's default choice when presets changed.
/// Never treats a saved value as a filesystem path.
fn select_saved_world(choices: &[World], saved: &str) -> Option<World> {
    if let Some(&world) = choices.iter().find(|world| world.selection_path() == saved) {
        return Some(world);
    }
    let base = graffitty_client_config::world_selection_base(saved).or_else(|| {
        (!saved.is_empty()
            && !matches!(saved, "." | "..")
            && !saved.contains(['/', '\\', ':']))
        .then_some(saved)
    })?;
    choices.iter().copied().find(|world| world.path() == base)
}

/// One World menu row.
pub(super) struct WorldChoice {
    pub(super) name: gpui::SharedString,
    pub(super) world: World,
    /// The world's name when this row is one of its presets: the submenu it
    /// sits in (World > Bistro > Night).
    pub(super) group: Option<gpui::SharedString>,
}

/// `world`'s rows: one under its manifest name, or one per preset in a
/// submenu when there are multiple choices.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn world_rows(name: gpui::SharedString, world: World, manifest: Option<&graffitty_world_installer::Manifest>) -> Vec<WorldChoice> {
    let name = manifest.and_then(|m| display_name(&m.name)).unwrap_or(name);
    let presets: Vec<_> = manifest.into_iter().flat_map(|m| &m.presets).filter_map(|preset| {
        let id = intern_preset(&preset.id)?;
        Some((id, display_name(&preset.name).unwrap_or_else(|| gpui::SharedString::new_static(id))))
    }).collect();
    if presets.len() <= 1 {
        // Keep the selection path and checkmark even when the submenu is hidden.
        let world = presets.first().map_or(world, |(id, _)| World::Preset(world.path(), *id));
        return vec![WorldChoice { name, world, group: None }];
    }
    presets.into_iter().map(|(id, title)| WorldChoice {
        name: title,
        world: World::Preset(world.path(), id),
        group: Some(name.clone()),
    }).collect()
}

impl World {
    /// Every World menu row in menu order; a world's presets in manifest
    /// order, its default first. Select by value or [`World::selection_path`],
    /// never by this text: a world shows its manifest name.
    pub(super) fn choices() -> impl Iterator<Item = WorldChoice> {
        Self::worlds().flat_map(|(name, world)| {
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            if !matches!(world, Self::Flat2D | Self::Flat3D) {
                return world_rows(name, world, manifest(world).as_deref());
            }
            vec![WorldChoice { name, world, group: None }]
        })
    }

    /// The installed worlds, before presets.
    fn worlds() -> impl Iterator<Item = (gpui::SharedString, Self)> {
        let standard = [
            ("Flat 2D", Self::Flat2D),
            ("Flat 3D", Self::Flat3D),
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            ("Bistro", Self::Bistro),
        ].into_iter().filter(|(_, world)| {
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            if !matches!(world, Self::Flat2D | Self::Flat3D) {
                return super::world_preview::installed(*world);
            }
            let _ = world;
            true
        }).map(|(name, world)| (gpui::SharedString::new_static(name), world));
        // A folder world without world.json keeps its ID as its name.
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        let standard = standard.chain(WORLD_FOLDERS.get().into_iter()
            .flat_map(custom_worlds).map(|id| (gpui::SharedString::new_static(id), Self::Custom(id))));
        // Data-only zips imported into the app's own world folder.
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        let standard = standard.chain(
            managed_customs(super::world_downloads::custom_worlds(), WORLD_FOLDERS.get())
                .filter(|&id| super::world_preview::installed(Self::Custom(id)))
                .map(|id| (gpui::SharedString::new_static(id), Self::Custom(id))),
        );
        standard
    }

    /// A [`World::selection_path`], or a world ID or folder. A world with
    /// presets opens its default, the first.
    pub(super) fn from_path(path: &str) -> Option<Self> {
        let choices: Vec<_> = Self::choices().map(|choice| choice.world).collect();
        select_world(&choices, path)
    }

    /// Resolves a selection path saved in `world-startup.json`, falling back
    /// from a removed or added preset to the base world's default choice.
    pub(super) fn from_saved_selection(saved: &str) -> Option<Self> {
        let choices: Vec<_> = Self::choices().map(|choice| choice.world).collect();
        select_saved_world(&choices, saved)
    }

    pub(super) fn from_settings(settings: &graffitty_client_config::config::Settings) -> Self {
        settings.world.as_ref().and_then(|w| w.path.as_deref()).and_then(Self::from_path).unwrap_or_default()
    }

    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Flat2D => "flat-2d",
            Self::Flat3D => "flat-3d",
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            Self::Bistro => "bistro",
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            Self::Custom(id) => id,
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            Self::Preset(base, _) => base,
        }
    }

    /// The settings its `world.json` declares.
    pub(super) fn declared_settings(self) -> graffitty_world_core::settings::Settings {
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        if !matches!(self, Self::Flat2D | Self::Flat3D) && let Some(manifest) = manifest(self) {
            return manifest.settings.clone();
        }
        Default::default()
    }

    /// The world whose files and settings a preset uses; itself otherwise.
    pub(super) fn base(self) -> Self {
        match self {
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            Self::Preset("bistro", _) => Self::Bistro,
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            Self::Preset(base, _) => Self::Custom(base),
            world => world,
        }
    }

    /// The selected `presets` entry's ID.
    pub(super) fn preset(self) -> Option<&'static str> {
        match self {
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            Self::Preset(_, preset) => Some(preset),
            _ => None,
        }
    }

    /// What `[world] path` and checkpoints save: the world ID, then
    /// `/<preset>` for a preset. [`World::from_path`] reads it back.
    pub(super) fn selection_path(self) -> String {
        match self.preset() {
            Some(preset) => format!("{}/{preset}", self.path()),
            None => self.path().to_owned(),
        }
    }

    /// Resolve the terminal layer without changing the selected scenery or preset.
    fn terminal_layer(self, flat_override: Option<Self>) -> Self {
        if flat_override == Some(self) && self.is_scenery() { Self::Flat2D } else { self }
    }

    /// Use terminal_world() first to apply the pack's projection choice.
    pub(super) fn has_3d_wall(self) -> bool {
        self != Self::Flat2D
    }

    /// Whether this world is an external 3D scenery world whose backdrop
    /// renders separately beneath the terminal wall.
    pub(super) fn is_scenery(self) -> bool {
        !matches!(self, Self::Flat2D | Self::Flat3D)
    }

    /// Whether this world is a personal 3D landscape (`[worlds.<id>.lighting]`
    /// supplies its lighting strength and brightness bounds).
    pub(super) fn is_personal_landscape(self) -> bool {
        !matches!(self.path(), "flat-2d" | "flat-3d" | "bistro")
    }

    /// The workspace canvas as this world draws it: Flat 3D and external 3D
    /// worlds on a leaning wall. Flat 3D paints `backdrop` behind the wall;
    /// external 3D worlds keep their scenery and backdrop separate beneath it.
    pub(super) fn present(
        self,
        canvas: impl IntoElement,
        backdrop: Rgba,
        wall: super::flat_world::Wall,
        snapshot: super::flat_world::Snapshot,
        flat_surface: std::rc::Rc<std::cell::Cell<Option<(Bounds<Pixels>, super::flat_world::Wall)>>>,
    ) -> AnyElement {
        if !self.has_3d_wall() {
            flat_surface.set(None);
            snapshot.take();
            return canvas.into_any_element();
        }
        gpu_canvas::GpuCanvas::new(canvas, flat_world::Surface {
            backdrop: wall_backdrop(self, backdrop), wall, record: flat_surface, snapshot,
        }).into_any_element()
    }
}

/// Backdrop painted inside [`flat_world::Surface`]: Flat 3D owns its solid
/// ground there; external 3D worlds draw scenery and backdrop separately below
/// the workspace layer so nothing is occluded or double-tinted.
fn wall_backdrop(world: World, backdrop: Rgba) -> Rgba {
    if world.is_scenery() {
        Rgba::default()
    } else {
        backdrop
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum FrameMode {
    #[default]
    Main,
    Pane(u64),
    PaneOverview(u64),
    All,
    Overview,
}

impl FrameMode {
    /// A pane spanning the entire Main area follows the same dock motion as Main.
    pub(super) fn frames_main(self, area: [f32; 4], pane_target: impl FnOnce() -> ([f32; 4], f32)) -> bool {
        match self {
            Self::Main => true,
            Self::Pane(_) => pane_target() == (area, 1.),
            _ => false,
        }
    }
}

pub(super) fn bilinear(p: [f32; 2], sample: impl Fn([f32; 2]) -> f32) -> f32 {
    bilinear_pair(p, |p| [sample(p), 0.])[0]
}

/// Two channels through one set of samples. A zero weight skips its sample.
pub(super) fn bilinear_pair(p: [f32; 2], sample: impl Fn([f32; 2]) -> [f32; 2]) -> [f32; 2] {
    let [x, y] = p.map(|v| v - 0.5);
    let [i, j] = [x.floor(), y.floor()];
    let [u, v] = [x - i, y - j];
    let mix = |a: [f32; 2], b: [f32; 2], t: f32| [a[0] * (1. - t) + b[0] * t, a[1] * (1. - t) + b[1] * t];
    let row = |j| {
        let left = sample([i + 0.5, j]);
        if u == 0. { left } else { mix(left, sample([i + 1.5, j]), u) }
    };
    let top = row(j + 0.5);
    if v == 0. { top } else { mix(top, row(j + 1.5), v) }
}

/// Sample the workspace texture through Flat 2D's world viewport, then the root.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct SheetGrid {
    pub source: f32,
    world: f32,
    anchor: [f32; 2],
    first_world_row: f32,
    raster: [f32; 2],
    local_origin: [f32; 2],
}

impl SheetGrid {
    pub fn new(window: &Window, zoom: f32, anchor: [f32; 2]) -> Self {
        let backing = window.scale_factor();
        Self {
            // The flat world samples at the display's own density.
            world: backing.max(1.),
            source: backing / zoom,
            anchor,
            first_world_row: 0.,
            raster: [backing / zoom; 2],
            local_origin: [0.; 2],
        }
    }

    fn for_workspace(
        window: &Window,
        zoom: f32,
        pane: [f32; 2],
        workspace: mod_panel::Workspace,
        viewport_top: Pixels,
    ) -> Self {
        let anchor = workspace.raster_origin();
        let raster = workspace.raster_per_window_point();
        let grid = Self::new(window, zoom, anchor);
        Self {
            first_world_row: (f32::from(viewport_top) * grid.world).round(),
            raster,
            source: raster[0],
            local_origin: std::array::from_fn(|i| (pane[i] - anchor[i]) * raster[i]),
            ..grid
        }
    }

    pub fn sample(&self, x: i32, y: i32, mask: impl Fn([f32; 2]) -> f32) -> f32 {
        self.sample_source(x, y, self.raster, |texel| {
            // Evaluate distances in isotropic units after locating each allocated texel.
            mask(std::array::from_fn(|i| (texel[i] - self.local_origin[i]) * (self.source / self.raster[i])))
        })
    }

    /// Like `sample`, at any window point, such as a device pixel's center.
    pub fn sample_at(&self, center: [f32; 2], mask: impl Fn([f32; 2]) -> f32) -> f32 {
        self.sample_point(center, self.raster, |texel| {
            mask(std::array::from_fn(|i| (texel[i] - self.local_origin[i]) * (self.source / self.raster[i])))
        })
    }

    /// Fill and stroke coverage from one pass over the samples.
    pub fn sample_pair(&self, x: i32, y: i32, mask: impl Fn([f32; 2]) -> [f32; 2]) -> [f32; 2] {
        let center = [x as f32 + 0.5, y as f32 + 0.5];
        bilinear_pair(center.map(|v| v * self.world), |p| {
            if p[1] < self.first_world_row {
                return [0.; 2];
            }
            bilinear_pair(
                std::array::from_fn(|i| (p[i] / self.world - self.anchor[i]) * self.raster[i]),
                |texel| mask(std::array::from_fn(|i| (texel[i] - self.local_origin[i]) * (self.source / self.raster[i]))),
            )
        })
    }

    pub fn sample_source(&self, x: i32, y: i32, source: [f32; 2], mask: impl Fn([f32; 2]) -> f32) -> f32 {
        self.sample_point([x as f32 + 0.5, y as f32 + 0.5], source, mask)
    }

    /// Like `sample_source`, at any window point, such as a device pixel's center.
    pub fn sample_point(
        &self,
        center: [f32; 2],
        source: [f32; 2],
        mask: impl Fn([f32; 2]) -> f32,
    ) -> f32 {
        bilinear(center.map(|v| v * self.world), |p| {
            if p[1] < self.first_world_row {
                return 0.;
            }
            bilinear(
                std::array::from_fn(|i| (p[i] / self.world - self.anchor[i]) * source[i]),
                &mask,
            )
        })
    }
}

// Split at projected edges; flat spans need just one sample and one paint.
use gpui::rounded_corners::edge_spans;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct StripMask {
    pub bounds: [f32; 4],
    pub snapped: [f32; 2],
    pub radius: f32,
    pub opacity: f32,
}

pub(super) fn rounded_coverage(
    p: [f32; 2],
    origin: [f32; 2],
    extent: [f32; 2],
    radius: f32,
    source: f32,
) -> f32 {
    let [x, y] = std::array::from_fn(|i| {
        ((p[i] - origin[i]) / source - extent[i] * 0.5).abs() - extent[i] * 0.5 + radius
    });
    let distance = x.max(0.).hypot(y.max(0.)) + x.max(y).min(0.) - radius;
    (0.5 - distance * source).clamp(0., 1.)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PaneSurface {
    pub rect: [f32; 4],
    pub radius: f32,
    pub scale: f32,
    pub borders: [bool; 4],
    pub oversampling: f32,
    pub fill: Rgba,
}

// The camera can stay still while terminal output changes every frame.
// Retain only the exact edge spans, independent of text and layer opacity.
#[derive(PartialEq, Eq, Hash)]
struct PanelKey {
    geometry: [u32; 10],
    borders: [bool; 4],
}

#[derive(Clone, Copy, PartialEq)]
struct PanelSamples {
    raster: [f32; 2],
    anchor: [f32; 2],
    backing: f32,
    color: [f32; 4],
}

struct PanelSpan {
    rect: [i32; 4],
    color: Rgba,
}

struct PanelEntry {
    first: std::time::Instant,
    last: std::time::Instant,
    spans: Option<(PanelSamples, Rc<Vec<PanelSpan>>)>,
}

#[derive(Default)]
struct PanelCache {
    entries: std::collections::HashMap<PanelKey, PanelEntry>,
    swept: Option<std::time::Instant>,
}

impl PanelCache {
    fn lookup(&mut self, key: PanelKey, samples: PanelSamples, now: std::time::Instant,
              build: impl FnOnce() -> Vec<PanelSpan>) -> Option<Rc<Vec<PanelSpan>>> {
        if self.swept.is_none_or(|t| now.duration_since(t).as_millis() >= 250) {
            self.entries.retain(|_, entry| now.duration_since(entry.last).as_secs_f32() < 1.);
            self.swept = Some(now);
        }
        let entry = self.entries.entry(key).or_insert(PanelEntry { first: now, last: now, spans: None });
        entry.last = now;
        if now.duration_since(entry.first).as_millis() < 120 { return None; }
        if let Some((stored, spans)) = &entry.spans
            && *stored == samples
        {
            return Some(spans.clone());
        }
        let spans = Rc::new(build());
        // Large, highly magnified corners can cover most of the window.
        entry.spans = (spans.len() <= 2048).then(|| (samples, spans.clone()));
        Some(spans)
    }
}

impl PaneSurface {
    /// `fill` stores the presentation encoding of premultiplied linear RGB;
    /// this is the straight color whose source-over gives the same pixels.
    fn straight_fill(&self) -> Rgba {
        let opacity = self.fill.a;
        let straight = |c: f32| srgb_encode(srgb_decode(c * opacity) / opacity.max(1e-6));
        Rgba { r: straight(self.fill.r), g: straight(self.fill.g), b: straight(self.fill.b), a: opacity }
    }

    /// The panel as one rounded quad: the straight color whose blend over the
    /// workspace matches `fill`'s premultiplied linear encoding, and a
    /// 0x384151 stroke one sheet unit wide on the bordered sides.
    fn paint_quad(&self, win: &mut Window, view: Bounds<Pixels>, [x, y, w, h]: [f32; 4],
                  panel_fill: impl Fn(Rgba) -> gpui::Background) {
        let color = self.straight_fill();
        let [l, t, r, b] = self.borders.map(|on| px(if on { self.scale } else { 0. }));
        let radius = (self.radius * self.scale).min(w * 0.5).min(h * 0.5);
        let pane = gpui::quad(
            Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
            px(radius),
            panel_fill(color),
            Edges { left: l, top: t, right: r, bottom: b },
            rgb(0x384151),
            gpui::BorderStyle::Solid,
        );
        win.with_content_mask(Some(gpui::ContentMask { bounds: view }), |win| {
            // Graffitty draws the sheet's 1-unit StyleBoxFlat border and the
            // camera scales it. wgpu keeps that stroke fractional, so it thins
            // as you zoom out instead of snapping to a whole device pixel.
            if WGPU_RENDERER {
                win.paint_unsnapped_quad(pane);
            } else {
                win.paint_quad(pane);
            }
        });
    }

    // Graffitty leaves a texel centered exactly on the straight top border
    // transparent.
    fn on_straight_top_border(&self, p: [f32; 2], source: f32) -> bool {
        let [_, _, w, h] = self.rect;
        let radius = (self.radius * self.scale).min(w * 0.5).min(h * 0.5) * source;
        self.borders[1] && p[1] == 0. && p[0] >= radius && p[0] <= w * source - radius
    }

    // Return fill and stroke coverage at a workspace texel center.
    fn coverage(&self, p: [f32; 2], source: f32) -> [f32; 2] {
        if self.on_straight_top_border(p, source) {
            return [0.; 2];
        }
        let [_, _, w, h] = self.rect;
        let radius = (self.radius * self.scale).min(w * 0.5).min(h * 0.5);
        let across = w * source - p[0];
        let below = h * source - p[1];
        let x = p[0].min(across);
        let y = p[1].min(below);
        let r = radius * source;
        if r > 0. && x < r + 2. * self.scale * source && y < r + 2. * self.scale * source {
            let vertical = self.borders[if p[0] <= across { 0 } else { 2 }];
            let horizontal = self.borders[if p[1] <= below { 1 } else { 3 }];
            let unit = self.scale * source;
            let feather = unit / self.oversampling;
            let side = [vertical, horizontal].map(|enabled| if enabled { 1. } else { 0. });
            // StyleBoxFlat offsets only stroked sides and reduces each ring radius
            // by the smaller of its two adjacent insets.
            let ring = |left: f32, top: f32| {
                let radius = (r - (left - feather * side[0]).min(top - feather * side[1])).max(0.);
                let dx = left + radius - x;
                let dy = top + radius - y;
                gpui::rounded_corners::corner_distance(dx, dy) - radius
            };
            let ramp = |outer: f32, inner: f32| {
                if outer >= 0. {
                    0.
                } else if inner <= 0. {
                    1.
                } else {
                    -outer / (inner - outer)
                }
            };
            let inset = |distance: f32| ring(side[0] * distance, side[1] * distance);
            let half = feather * 0.5;
            let fill_edge = |margin: f32| {
                ring(
                    side[0] * unit + (1. - side[0]) * margin,
                    side[1] * unit + (1. - side[1]) * margin,
                )
            };
            let fill_area = ramp(fill_edge(-half), fill_edge(half));
            if !vertical && !horizontal {
                return [fill_area, 0.];
            }
            let outer = ramp(inset(-half), inset(half));
            let inner = ramp(inset(unit - half), inset(unit + half));
            return [inner * fill_area.max(outer), (1. - inner) * outer];
        }
        let outer = rounded_coverage(p, [0.; 2], [w, h], radius, source);
        if outer == 0. {
            return [0.; 2];
        }
        let [l, t, r, b] = self.borders.map(|on| if on { self.scale } else { 0. });
        let inner = rounded_coverage(
            p,
            [l * source, t * source],
            [(w - l - r).max(0.), (h - t - b).max(0.)],
            (radius - l.max(t).max(r).max(b)).max(0.),
            source,
        )
        .min(outer);
        [inner, outer - inner]
    }
}

/// Panel fill background for `world`. Worlds with a 3D wall (`Flat3D` and
/// external 3D scenery worlds) composite the same pane directly and through
/// transparent offscreen wall, flight, and scenery captures, so they use
/// source-over. Linear-light framebuffer reads would blend against clear black
/// during capture.
fn pane_panel_fill(world: World, color: Rgba) -> gpui::Background {
    if world.has_3d_wall() {
        color.into()
    } else {
        gpui::linear_light_fill(color)
    }
}

impl PaneSurface {
    pub fn paint(self, workspace: mod_panel::Workspace, world: World) -> impl IntoElement {
        let panel_fill = move |color: Rgba| pane_panel_fill(world, color);
        canvas(
            |_, _, _| (),
            move |view, _, win, _| {
                let [x, y, w, h] = self.rect;
                let (x, y) = (x + f32::from(view.left()), y + f32::from(view.top()));
                // wgpu antialiases the rounded fill and its sheet-scaled stroke
                // on the GPU. Only the Metal compositor needs the CPU raster.
                if WGPU_RENDERER {
                    self.paint_quad(win, view, [x, y, w, h], &panel_fill);
                    return;
                }
                let grid = SheetGrid::for_workspace(win, self.scale, [x, y], workspace, view.top());
                thread_local! {
                    static CACHE: std::cell::RefCell<PanelCache> = Default::default();
                }
                let key = PanelKey {
                    geometry: [x, y, w, h, self.scale, self.radius, f32::from(view.top()),
                        f32::from(view.left()), f32::from(view.size.width), f32::from(view.size.height)]
                        .map(f32::to_bits),
                    borders: self.borders,
                };
                let samples = PanelSamples {
                    raster: grid.raster, anchor: grid.anchor, backing: grid.world,
                    color: [self.fill.r, self.fill.g, self.fill.b, self.fill.a],
                };
                let spans = CACHE.with_borrow_mut(|cache| cache.lookup(key, samples, std::time::Instant::now(), || {
                    let margin = self.radius * self.scale + 3.;
                    let xs = edge_spans(
                        [x, x + w, x, x + w],
                        margin,
                        view.left().into(),
                        view.right().into(),
                    );
                    let mut ys = edge_spans(
                        [y, y + h, y, y + h],
                        margin,
                        view.top().into(),
                        view.bottom().into(),
                    );
                    let viewport_top = f32::from(view.top());
                    ys.push((viewport_top + 1.).ceil().min(f32::from(view.bottom())) as i32);
                    ys.sort_unstable();
                    ys.dedup();
                    let area = |x: i32, y: i32| grid.sample_pair(x, y, |p| self.coverage(p, grid.source));
                    let stroke = rgb(0x384151);
                    let opacity = self.fill.a;
                    // pane_fill stores the presentation encoding of premultiplied linear RGB.
                    let fill_light =
                        [self.fill.r, self.fill.g, self.fill.b].map(|c| srgb_decode(c * opacity));
                    let mut spans: Vec<PanelSpan> = Vec::new();
                    for ys in ys.windows(2) {
                        for xs in xs.windows(2) {
                            let [fill_area, stroke_area] = area(xs[0], ys[0]);
                            let alpha = fill_area * opacity + stroke_area;
                            if alpha <= 0. {
                                continue;
                            }
                            let [r, g, b] = std::array::from_fn(|i| {
                                srgb_encode(
                                    (fill_light[i] * fill_area
                                        + srgb_decode([stroke.r, stroke.g, stroke.b][i])
                                            * stroke_area)
                                        / alpha,
                                )
                            });
                            let color = Rgba { r, g, b, a: alpha };
                            if let Some(last) = spans.last_mut()
                                && last.rect[1] == ys[0] && last.rect[2] == xs[0] && last.color == color
                            {
                                last.rect[2] = xs[1];
                            } else {
                                spans.push(PanelSpan { rect: [xs[0], ys[0], xs[1], ys[1]], color });
                            }
                        }
                    }
                    spans
                }));
                // Keep moving panes on a single GPU quad until they settle.
                let Some(spans) = spans else {
                    self.paint_quad(win, view, [x, y, w, h], &panel_fill);
                    win.request_animation_frame();
                    return;
                };
                win.paint_layer(view, |win| {
                    for span in spans.iter() {
                        let [x, y, right, bottom] = span.rect;
                        win.paint_quad(fill(
                            Bounds::new(point(px(x as f32), px(y as f32)),
                                size(px((right - x) as f32), px((bottom - y) as f32))),
                            panel_fill(span.color),
                        ));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

// Only the most recent raster is retained. Terminal output does not change
// these masks. A moving camera or a fractional scale change invalidates them.
#[derive(PartialEq)]
struct IndicatorRaster {
    grid: SheetGrid,
    view: Bounds<Pixels>,
    main: [f32; 4],
    focus: Option<[f32; 4]>,
    panel: Option<PaneSurface>,
    strips: Vec<StripMask>,
    scale: f32,
    radius: f32,
    backing: f32,
    main_border: f32,
    glow_alpha: f32,
}

/// Signed distance to the nearest side, positive inside the rectangle.
fn edge_inset([x, y]: [f32; 2], [l, t, w, h]: [f32; 4]) -> f32 {
    let (u, v) = (x - l, y - t);
    u.min(w - u).min(v.min(h - v))
}

pub(super) fn sheet_indicators(
    main: [f32; 4],
    focus: Option<[f32; 4]>,
    scale: f32,
    radius: f32,
    workspace: mod_panel::Workspace,
    strips: Vec<StripMask>,
    panel: Option<PaneSurface>,
    main_border: f32,
    glow_alpha: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |view, _, win, _| {
            let screen_rect = |[x, y, w, h]: [f32; 4]| {
                [x + f32::from(view.left()), y + f32::from(view.top()), w, h]
            };
            let main = screen_rect(main);
            let pane = focus.map(screen_rect).unwrap_or(main);
            // A moving camera invalidates the sampled mask every frame.
            // Draw the perimeter directly until the projection settles.
            if workspace.navigating {
                let bounds = |[x, y, w, h]: [f32; 4]| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
                if focus.is_some() && glow_alpha > 0. {
                    win.with_element_opacity(Some(glow_alpha), |win| {
                        paint_selection_glow(win, bounds(pane), px(radius * scale), scale, false);
                    });
                }
                if main_border > 0. {
                    win.paint_transformed_quad(quad(
                        bounds(main), px(0.), transparent_black(), px(workspace_outline::MAIN_VIEW_WIDTH * scale),
                        Rgba { a: main_border, ..rgb(workspace_outline::TINT) }, BorderStyle::Solid,
                    ));
                }
                return;
            }
            let grid = SheetGrid::for_workspace(win, scale, [pane[0], pane[1]], workspace, view.top());
            let texels_per_sheet_point = grid.source * scale;
            let main_min: [f32; 2] =
                std::array::from_fn(|i| ((main[i] - pane[i]) * grid.source).round());
            let main_size = [main[2] * grid.source, main[3] * grid.source];
            let half = [pane[2] * grid.source / 2., pane[3] * grid.source / 2.];
            let radius = (radius * texels_per_sheet_point).min(half[0]).min(half[1]);
            let mask = |p: [f32; 2]| {
                let [x, y] = [p[0] - main_min[0], p[1] - main_min[1]];
                let inset = x.min(y).min(main_size[0] - x).min(main_size[1] - y);
                if main_border > 0. && inset >= 0. && inset < workspace_outline::MAIN_VIEW_WIDTH * texels_per_sheet_point {
                    return main_border;
                }
                if focus.is_none() || panel.is_some_and(|pane| pane.on_straight_top_border(p, grid.source)) {
                    return 0.;
                }
                let [x, y] = std::array::from_fn(|i| (p[i] - half[i]).abs() - half[i] + radius);
                let d = if x > 0. && y > 0. { x.hypot(y) } else { x.max(y) } - radius;
                if d < 0. {
                    0.
                } else {
                    glow_alpha * workspace_outline::glow_alpha(d, workspace_outline::GLOW_WIDTH * texels_per_sheet_point)
                }
            };
            // Spans are device pixels, so the glow fades per pixel, not in
            // one-point steps.
            let d = win.scale_factor();
            thread_local! {
                static LAST: RefCell<Option<(IndicatorRaster, Rc<Vec<PanelSpan>>)>> = const { RefCell::new(None) };
            }
            let key = IndicatorRaster {
                grid, view, main, focus, panel, strips, scale, radius, backing: d, main_border, glow_alpha,
            };
            let spans = LAST.with_borrow_mut(|cache| {
                if let Some((previous, spans)) = cache.as_ref()
                    && previous == &key
                {
                    return spans.clone();
                }
                let mut spans: Vec<PanelSpan> = Vec::new();
                let dev = |v: Pixels| f32::from(v) * d;
                let margin = ((radius / texels_per_sheet_point + 9.) * scale + 3.) * d;
                let mut xs = edge_spans(
                    [main[0], main[0] + main[2], pane[0], pane[0] + pane[2]].map(|v| v * d),
                    margin,
                    dev(view.left()),
                    dev(view.right()),
                );
                let mut ys = edge_spans(
                    [main[1], main[1] + main[3], pane[1], pane[1] + pane[3]].map(|v| v * d),
                    margin,
                    dev(view.top()),
                    dev(view.bottom()),
                );
                ys.push(((f32::from(view.top()) + 1.) * d).ceil().min(dev(view.bottom())) as i32);
                let mut cards = Vec::new();
                for strip in &key.strips {
                    let [x, y, w, h] = screen_rect(strip.bounds);
                    // Only intersecting cards need extra device-pixel spans. Splitting
                    // both axes for every distant badge makes zoom cost quadratic.
                    let touches = |[l, t, width, height]: [f32; 4], pad: f32| {
                        x + w >= l - pad && x <= l + width + pad && y + h >= t - pad && y <= t + height + pad
                            && (x <= l + pad || x + w >= l + width - pad || y <= t + pad || y + h >= t + height - pad)
                    };
                    if !(main_border > 0. && touches(main, workspace_outline::MAIN_VIEW_WIDTH * scale + 3.)
                        || focus.is_some() && touches(pane, margin / d)) {
                        continue;
                    }
                    let origin = std::array::from_fn(|i| {
                        (strip.snapped[i] + [f32::from(view.left()), f32::from(view.top())][i]
                            - pane[i])
                            * grid.source
                    });
                    let margin = (strip.radius.ceil() + 4.) * d;
                    xs.extend(edge_spans(
                        [x, x + w, x, x + w].map(|v| v * d),
                        margin,
                        dev(view.left()),
                        dev(view.right()),
                    ));
                    ys.extend(edge_spans(
                        [y, y + h, y, y + h].map(|v| v * d),
                        margin,
                        dev(view.top()),
                        dev(view.bottom()),
                    ));
                    cards.push(([x, y, w, h], origin, strip));
                }
                xs.sort_unstable();
                xs.dedup();
                ys.sort_unstable();
                ys.dedup();
                // The cross product includes empty space between distant edges.
                // Allow one tap at each sampling stage plus the rounded Main origin.
                let pad = grid.world.recip() + grid.raster[0].min(grid.raster[1]).recip()
                    + 0.5 / grid.source + 0.01;
                let border_band = -pad..=workspace_outline::MAIN_VIEW_WIDTH * scale + pad;
                let glow_band = -(workspace_outline::GLOW_WIDTH * scale + pad)..=radius / grid.source + pad;
                // The spans tile the view without overlapping: one draw order for
                // all of them, instead of an overlap search per quad.
                for y in ys.windows(2) {
                    for x in xs.windows(2) {
                        let center = [(x[0] as f32 + 0.5) / d, (y[0] as f32 + 0.5) / d];
                        let (left, top) = (x[0] as f32 / d, y[0] as f32 / d);
                        let border = main_border > 0. && border_band.contains(&edge_inset(center, main));
                        let glow = focus.is_some() && glow_alpha > 0. && glow_band.contains(&edge_inset(center, pane));
                        if !border && !glow {
                            continue;
                        }
                        let mut alpha = grid.sample_at(center, mask);
                        if alpha > 0. && alpha < 1. {
                            let card = cards.iter().find(|([l, t, w, h], _, _)| {
                                left >= l - 2.
                                    && left <= l + w + 2.
                                    && top >= t - 2.
                                    && top <= t + h + 2.
                            });
                            if panel.is_some() || card.is_some() {
                                let pane_opacity = |p| {
                                    panel.map_or(0., |panel| {
                                        let [fill, stroke] = panel.coverage(p, grid.source);
                                        fill * panel.fill.a + stroke
                                    })
                                };
                                let card_opacity = |p| {
                                    card.map_or(0., |&([_, _, w, h], origin, strip)| {
                                        strip.opacity
                                            * rounded_coverage(
                                                p,
                                                origin,
                                                [w, h],
                                                strip.radius,
                                                grid.source,
                                            )
                                    })
                                };
                                // Later layers apply their individual filtered opacities. Preserve
                                // the indicator light transmitted through both on the workspace.
                                // A clipped world tap has zero opacity and transmits the full backdrop.
                                let remaining = (1. - grid.sample_at(center, pane_opacity))
                                    * (1. - grid.sample_at(center, card_opacity));
                                if remaining > 0. {
                                    alpha = (grid.sample_at(center, |p| {
                                        mask(p) * (1. - pane_opacity(p)) * (1. - card_opacity(p))
                                    }) / remaining)
                                        .min(1.);
                                }
                            }
                        }
                        if alpha <= 0. {
                            continue;
                        }
                        let mut color = rgb(workspace_outline::TINT);
                        color.a = alpha;
                        if let Some(last) = spans.last_mut()
                            && last.rect[1] == y[0] && last.rect[2] == x[0] && last.color == color
                        {
                            last.rect[2] = x[1];
                        } else {
                            spans.push(PanelSpan { rect: [x[0], y[0], x[1], y[1]], color });
                        }
                    }
                }
                let spans = Rc::new(spans);
                *cache = Some((key, spans.clone()));
                spans
            });
            win.paint_layer(view, |win| {
                for span in spans.iter() {
                    let [x, y, right, bottom] = span.rect;
                    win.paint_quad(fill(
                        Bounds::new(
                            point(px(x as f32 / d), px(y as f32 / d)),
                            size(px((right - x) as f32 / d), px((bottom - y) as f32 / d)),
                        ),
                        gpui::linear_light_fill(span.color),
                    ));
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// Paint the translucent sheet and selection shadow together. Graffitty blends
/// the shadow in linear light before encoding the premultiplied canvas for
/// display.
pub(super) fn selection_backdrop(
    rect: Bounds<Pixels>,
    radius: Pixels,
    base: Rgba,
    opacity: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |view, _, window, _| {
            let pane = Bounds::new(view.origin + rect.origin, rect.size);
            let radius = radius.min(pane.size.width / 2.).min(pane.size.height / 2.);
            let extent = px(workspace_outline::GLOW_WIDTH);
            let outer = pane.dilate(extent);
            if !outer.intersects(&view) {
                window.paint_quad(fill(view, base));
                return;
            }

            // The sheet is a quad whose border leaves room for the shadow, so the
            // translucent backdrop is not painted twice. The border's inner edge
            // is concentric with its outer one, so a border as wide as the view
            // covers it and keeps the hole's rounded corners. A quad, not an
            // even-odd path: a path renders through a full-screen multisampled
            // pass, which halved the frame rate on Android phones.
            let r = radius + extent;
            let reach = view.size.width + view.size.height + r;
            window.paint_quad(quad(outer.dilate(reach), r + reach, transparent_black(), reach, base, BorderStyle::Solid));
            window.paint_quad(quad(
                pane,
                radius,
                base,
                px(0.),
                transparent_black(),
                BorderStyle::Solid,
            ));

            // One-pixel bands out to the glow width, sampled at their centres.
            let tint = rgb(workspace_outline::TINT);
            for band in 0..workspace_outline::GLOW_WIDTH as usize {
                let alpha = opacity * workspace_outline::glow_alpha(band as f32 + 0.5, workspace_outline::GLOW_WIDTH);
                let combined = alpha + base.a * (1. - alpha);
                let mix = |bg, fg| {
                    let linear = srgb_decode(bg * base.a) * (1. - alpha) + srgb_decode(fg) * alpha;
                    (srgb_encode(linear) / combined).min(1.)
                };
                let color = Rgba {
                    r: mix(base.r, tint.r),
                    g: mix(base.g, tint.g),
                    b: mix(base.b, tint.b),
                    a: combined,
                };
                let offset = px((band + 1) as f32);
                window.paint_quad(quad(
                    pane.dilate(offset),
                    radius + offset,
                    transparent_black(),
                    px(1.),
                    color,
                    BorderStyle::Solid,
                ));
            }
        },
    )
    .absolute()
    .size_full()
}

/// Just the focused pane's 9-sheet-unit blue glow without a full-screen
/// backdrop fill, so Push/Pull, Fly Away, Chromium, and graph-selection
/// outlines animate with their panes and scale smoothly with zoom.
///
/// `linear`: blend in linear light, on wgpu (Flat 2D, including linear-light
/// transition captures). Leave it off in Flat 3D where pane fills stay in sRGB
/// source-over.
pub(super) fn selection_glow(rect: Bounds<Pixels>, radius: Pixels, scale: f32, linear: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |view, _, window, _| {
            let pane = Bounds::new(view.origin + rect.origin, rect.size);
            paint_selection_glow(window, pane, radius, scale, linear);
        },
    )
    .absolute()
    .size_full()
}

/// Main View's 4-sheet-unit blue outline (`0x8ecaff`), painted unsnapped on
/// wgpu so fractional bounds and zoom-scaled stroke widths keep their
/// antialiasing ramp instead of snapping to whole device pixels.
///
/// `linear`: blend in linear light on wgpu, matching Graffitty and native
/// `sheet_indicators` (Flat 2D, including linear-light transition captures).
/// Leave it off in Flat 3D where pane fills stay in sRGB source-over.
pub(super) fn main_view_outline(rect: Bounds<Pixels>, scale: f32, linear: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |view, _, window, _| {
            let bounds = Bounds::new(view.origin + rect.origin, rect.size);
            paint_main_view_outline(window, bounds, scale, linear);
        },
    )
    .absolute()
    .size_full()
}

fn main_view_outline_quad(bounds: Bounds<Pixels>, scale: f32, linear: bool, wgpu: bool) -> PaintQuad {
    let tint = rgb(workspace_outline::TINT);
    // Keep border RGB at alpha 0 so straight-alpha `mix(bg, border, t)` on the
    // inner AA edge in `fs_quad` never darkens toward black.
    let transparent_tint = Rgba { a: 0., ..tint };
    let background = if wgpu && linear {
        gpui::linear_light_fill(transparent_tint)
    } else {
        transparent_tint.into()
    };
    quad(bounds, px(0.), background, px(workspace_outline::MAIN_VIEW_WIDTH * scale), tint, BorderStyle::Solid)
}

pub(super) fn paint_main_view_outline(window: &mut Window, bounds: Bounds<Pixels>, scale: f32, linear: bool) {
    let outline = main_view_outline_quad(bounds, scale, linear, WGPU_RENDERER);
    if WGPU_RENDERER {
        window.paint_unsnapped_quad(outline);
    } else {
        window.paint_quad(outline);
    }
}

// A drop shadow fills the whole pane and shows through translucent terminals.
// Keep the focus tint on the perimeter, including during camera motion.
pub(super) fn paint_selection_glow(window: &mut Window, pane: Bounds<Pixels>, radius: Pixels, scale: f32, linear: bool) {
    let radius = radius.min(pane.size.width / 2.).min(pane.size.height / 2.);
    let tint = rgb(workspace_outline::TINT);
    let extent = workspace_outline::GLOW_WIDTH * scale;
    let density = window.scale_factor();
    if WGPU_RENDERER {
        let width = px(extent);
        let mut glow = gpui::outer_glow_fill(Rgba { a: workspace_outline::GLOW_ALPHA, ..tint }, extent * density);
        if linear {
            glow.composite = gpui::QuadComposite::LinearLight;
        }
        window.paint_transformed_quad(quad(
            pane.dilate(width),
            radius + width,
            glow,
            px(0.),
            transparent_black(),
            BorderStyle::Solid,
        ));
        return;
    }
    let step = (extent * density / 32.).ceil().max(1.) / density;
    let stroke = px(step);
    for band in 0..(extent / step).ceil() as usize {
        let alpha = workspace_outline::glow_alpha((band as f32 + 0.5) * step, extent);
        let color = Rgba { r: tint.r, g: tint.g, b: tint.b, a: alpha };
        let offset = px((band + 1) as f32 * step);
        window.paint_transformed_quad(quad(
            pane.dilate(offset),
            radius + offset,
            transparent_black(),
            stroke,
            color,
            BorderStyle::Solid,
        ));
    }
}

pub(super) fn srgb_decode(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(super) fn srgb_encode(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    }
}

pub(super) fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x = a[0].min(b[0]);
    let y = a[1].min(b[1]);
    [
        x,
        y,
        (a[0] + a[2]).max(b[0] + b[2]) - x,
        (a[1] + a[3]).max(b[1] + b[3]) - y,
    ]
}

pub(super) struct FollowServer;
impl Global for FollowServer {}

pub(super) fn install_main_view_size(cx: &mut App) {
    if let Some(path) = cx.global::<super::commands::RememberedFile>().0.as_deref()
        && !graffitty_client_config::remembered::fit_to_window(path)
    {
        cx.set_global(FollowServer);
    }
}

pub(super) fn save_main_view_size(fit: bool, cx: &App) -> Result<()> {
    if let Some(path) = cx.global::<super::commands::RememberedFile>().0.as_deref() {
        graffitty_client_config::remembered::save_fit_to_window(path, fit)?;
    }
    Ok(())
}

/// Whether this window may arrange its Main View against its own `area`
/// instead of the server's. A Cmd+B slide that holds a captured frame
/// (`Capture`, `Wait`) keeps the server's area until the reflow is in. A
/// slide over the live workspace (glass or a 3D world, or a navigated view)
/// drives the final area from its first frame: the fit then follows the
/// sliding docks in one motion, instead of jumping when the server's new
/// area lands mid-slide.
fn drives_main_area(fit_main_view: bool, fitting: bool, slide: Option<super::dock::SlideHold>, area: [f32; 4]) -> bool {
    fit_main_view
        && !fitting
        && slide.is_none_or(|hold| hold == super::dock::SlideHold::Off)
        && area[2] >= 1.
        && area[3] >= 1.
}

struct DockFrame {
    viewport: Size<Pixels>,
    insets: [f32; 4],
    tab_bar: f32,
    key_strip: f32,
}

impl DockFrame {
    /// Send the landing size while the renderer still captures the old layout.
    fn offer_area(&self, docks: &crate::dock::DockLayout) -> [f32; 4] {
        if docks.slide.as_ref().is_some_and(|s| s.holding() && s.moves_workspace()) {
            let insets = if docks.hidden { [0.; 4] } else {
                docks.shown_insets(self.viewport.width.into(), f32::from(self.viewport.height) - self.tab_bar - self.key_strip)
            };
            return Self { insets, ..*self }.area();
        }
        self.area()
    }

    fn area(&self) -> [f32; 4] {
        let [left, right, top, bottom] = self.insets;
        [
            left.round(),
            (top + self.tab_bar).round(),
            (f32::from(self.viewport.width) - left - right).floor(),
            (f32::from(self.viewport.height) - self.tab_bar - self.key_strip - top - bottom).floor(),
        ]
    }
}

/// Capture before a pane, browser or inline dock consumes the event.
pub(super) fn activity_listener(owner: gpui::WeakEntity<Desktop>) -> impl IntoElement {
    canvas(|_, _, _| (), move |_, _, window, _| {
        #[cfg(not(target_os = "macos"))]
        let pinch_owner = owner.clone();
        let note = move |phase, claim, cx: &mut App| {
            if phase == gpui::DispatchPhase::Capture {
                let _ = owner.update(cx, |ui, cx| ui.note_main_activity(claim, cx));
            }
        };
        let down = note.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| down(phase, true, cx));
        let scroll = note.clone();
        window.on_mouse_event(move |_event: &ScrollEvent, phase, _window, cx| {
            scroll(phase, false, cx);
            #[cfg(not(target_os = "macos"))]
            if phase == gpui::DispatchPhase::Capture
                && platform_pinch_swallows_scroll(
                    _window.window_handle().window_id(),
                    _event,
                    _window.is_window_active(),
                    std::time::Instant::now(),
                )
            {
                cx.stop_propagation();
            }
        });
        let pinch = note.clone();
        window.on_mouse_event(move |_event: &PinchEvent, phase, _window, cx| {
            pinch(phase, false, cx);
            #[cfg(not(target_os = "macos"))]
            if phase == gpui::DispatchPhase::Bubble {
                let _ = pinch_owner.update(cx, |ui, cx| ui.handle_platform_pinch(_event, _window, cx));
            }
        });
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if event.pressed_button.is_some() { note(phase, false, cx); }
        });
    }).absolute().size_0()
}

pub(super) use graffitty_scene_core::main_follow::SizeOwner;
use graffitty_scene_core::main_follow::{self, ActivityEffect, Follow};
const MAIN_ACTIVITY_INTERVAL: std::time::Duration = std::time::Duration::from_millis(main_follow::ACTIVITY_MS);

#[derive(Default)]
pub(super) struct MainSize {
    dock_frame: Option<DockFrame>,
    pub(super) pending_creates: Vec<serde_json::Value>,
    pub(super) other_owners: std::collections::BTreeSet<u64>,
    pub(super) self_owners: std::collections::BTreeSet<u64>,
    presented: Option<(u64, String)>,
    offered: Option<(u64, [f32; 4])>,
    pub(super) ticket: Option<u64>,
    /// The area edit whose `layout_applied` has not arrived: until then this
    /// client lacks some of the reflowed terminals.
    pub(super) layout: Option<(u64, u64, [f32; 4])>,
    /// `RemoteSessionBackend.content_rect`: while this window drives a tab's
    /// Main area, render and arrange against its live usable area right away
    /// instead of letterboxing the server's stale area during keyboard or
    /// window resizes.
    pub(super) driven: Option<(u64, [f32; 4])>,
    /// The `(tab, area)` last used to arrange `Desktop::pane_rects`.
    pub(super) arranged: Option<(u64, [f32; 4])>,
    /// The `(tab, area)` this client offered while `ticket` awaits its reply:
    /// the server's area is then the one it replaces (`tab_area`). None for a
    /// claim on a tab another client owns.
    offer_area: Option<(u64, [f32; 4])>,
    follow: Follow,
    /// Whether the in-flight offer was an explicit claim (so a stale revision
    /// conflict retries it even while another client still owns the tab).
    pending_explicit: Option<u64>,
    sent: Option<(u64, std::time::Instant)>,
    topology_revision: Option<u64>,
    awaiting_geometry: std::collections::BTreeMap<u64, (u64, std::time::Instant)>,
    /// Last time we sent `main_view { active: true }` (`_main_activity_at`).
    last_activity: Option<std::time::Instant>,
    /// Pre-toggle dock insets held for the shared Main View area while zoomed
    /// out or off centre.
    dock_hold: graffitty_scene_core::main_detent::DockHold,
    /// Temporary Main View pin held across a dock toggle while a pane press or
    /// drag is active (`drag_keeps_view`), released once the press/drag ends.
    drag_pin: Option<DragPin>,
}

impl MainSize {
    pub(super) fn size_owner(&self, tab: u64) -> SizeOwner {
        if self.other_owners.contains(&tab) {
            SizeOwner::Other
        } else if self.self_owners.contains(&tab) {
            SizeOwner::SelfOwned
        } else {
            SizeOwner::None
        }
    }

    /// A handoff takes effect when the server reports the new owner.
    pub(super) fn set_size_owner(&mut self, tab: u64, owner: SizeOwner) {
        self.self_owners.remove(&tab);
        self.other_owners.remove(&tab);
        match owner {
            SizeOwner::SelfOwned => {
                self.self_owners.insert(tab);
                if self.ticket.is_none() && self.offered.is_some_and(|(id, _)| id == tab) {
                    self.offered = None;
                }
            }
            SizeOwner::Other => {
                self.other_owners.insert(tab);
                if self.driven.is_some_and(|(t, _)| t == tab) {
                    self.driven = None;
                }
                if self.offer_area.is_some_and(|(t, _)| t == tab) {
                    self.offer_area = None;
                }
            }
            SizeOwner::None => {}
        }
    }

    fn drives_tab(&self, tab: u64) -> bool {
        match self.size_owner(tab) {
            SizeOwner::SelfOwned => true,
            SizeOwner::Other => false,
            SizeOwner::None => self.claim_pending(tab),
        }
    }

    fn claim_pending(&self, tab: u64) -> bool {
        self.follow.requested(tab) || self.awaiting_claim(tab)
    }

    fn arrival_layout_ready(&self, tab: u64, offer_blocked: bool) -> bool {
        !offer_blocked && !self.awaiting_claim(tab) && !self.layout.is_some_and(|(_, pending, _)| pending == tab)
    }

    fn awaiting_claim(&self, tab: u64) -> bool {
        self.sent.is_some_and(|(t, _)| self.ticket.is_some() && t == tab)
            || self.awaiting_geometry.get(&tab).is_some_and(|&(ack, sent)| {
                !main_follow::claim_settled(Some(ack), self.topology_revision, sent.elapsed().as_millis() as u64)
            })
    }

    pub(super) fn topology_received(&mut self, revision: u64) {
        self.topology_revision = Some(revision);
        self.awaiting_geometry.retain(|_, (ack, sent)| {
            !main_follow::claim_settled(Some(*ack), Some(revision), sent.elapsed().as_millis() as u64)
        });
    }

    pub(super) fn acknowledge_offer(&mut self, revision: u64) {
        if let Some((tab, sent)) = self.sent.take()
            && !main_follow::claim_settled(Some(revision), self.topology_revision, sent.elapsed().as_millis() as u64)
        {
            self.awaiting_geometry.insert(tab, (revision, sent));
        }
        self.settle_offer();
    }

    pub(super) fn can_resize_pane(&self, tab: u64) -> bool {
        match self.size_owner(tab) {
            SizeOwner::SelfOwned => true,
            SizeOwner::Other => false,
            SizeOwner::None => !self.claim_pending(tab),
        }
    }

    /// Marks an explicit user-triggered claim for `tab` (Fit to Main View,
    /// typing return, or Fit to This Window).
    pub(super) fn request_claim(&mut self, tab: Option<u64>) {
        if let Some(tab) = tab {
            self.follow.request(tab);
            self.offered = None;
        }
    }

    /// Wait for the server to confirm ownership before resizing the tab.
    pub(super) fn claim_reassigned(&mut self, tab: u64) -> bool {
        if self.size_owner(tab) != SizeOwner::Other || self.ticket.is_some() || self.awaiting_claim(tab)
            || self.follow.requested(tab)
        {
            return false;
        }
        self.request_claim(Some(tab));
        true
    }

    /// Hold the pre-toggle dock insets for the shared Main View layout area
    /// while navigated, so hiding or showing side panels while zoomed out
    /// never offers a resized area to the server.
    pub(super) fn hold_layout(&mut self, navigated: bool, insets: [f32; 4], tab: Option<u64>) {
        self.dock_hold.hold_layout(navigated, insets, tab);
    }

    pub(super) fn layout_insets(&mut self, current: [f32; 4], navigated: bool, tab: Option<u64>) -> [f32; 4] {
        self.dock_hold.layout_insets(current, navigated, tab)
    }

    pub(super) fn peek_layout_insets(&self, current: [f32; 4], navigated: bool, tab: Option<u64>) -> [f32; 4] {
        self.dock_hold.peek_layout_insets(current, navigated, tab)
    }

    pub(super) fn release_layout(&mut self) {
        self.dock_hold.release_layout();
    }

    pub(super) fn pin_drag_view(&mut self, tab: u64, navigation: Navigation) {
        self.drag_pin = Some(DragPin { tab, navigation });
    }

    pub(super) fn drag_pin_matches(&self, tab: u64, framing: FrameMode, navigation: Navigation) -> bool {
        framing == FrameMode::Main
            && self.drag_pin.is_some_and(|pin| pin.tab == tab && pin.navigation == navigation)
    }

    pub(super) fn take_drag_pin_action(
        &mut self,
        tab: Option<u64>,
        framing: FrameMode,
        navigation: Navigation,
        drag_active: bool,
        nav_busy: bool,
    ) -> DragPinAction {
        let Some(pin) = self.drag_pin else {
            return DragPinAction::Clear;
        };
        let action = drag_pin_action(pin, tab, framing, navigation, drag_active, nav_busy);
        if action != DragPinAction::Wait {
            self.drag_pin = None;
        }
        action
    }

    pub(super) fn clear_drag_pin(&mut self) {
        self.drag_pin = None;
    }

    /// Clears pending claims and local driving when switching to Follow Server.
    pub(super) fn stop_fitting(&mut self) {
        self.follow = Follow::default();
        self.awaiting_geometry.clear();
        self.sent = None;
        self.pending_explicit = None;
        self.driven = None;
        self.offered = None;
        self.last_activity = None;
        self.dock_hold.release_layout();
    }

    /// `RemoteSessionBackend.note_activity` + `RemoteConnection.report_main_activity`:
    /// - Input on the owner refreshes the server's 3 s quiet hold (throttled to 1 s),
    ///   without sending redundant claims.
    /// - Discrete input (`claim = true`) on a non-owner requests a claim (unless one
    ///   is already in flight). Continuous gestures (`claim = false`) never steal.
    /// - Overview (`presented` absent) and Follow Server never hold or claim.
    pub(super) fn note_activity(
        &mut self,
        tab: u64,
        claim: bool,
        fit_main_view: bool,
        now: std::time::Instant,
    ) -> ActivityEffect {
        if !fit_main_view || !self.presented.as_ref().is_some_and(|(id, pane)| *id == tab && !pane.is_empty()) {
            return ActivityEffect::None;
        }
        let effect = main_follow::activity(self.size_owner(tab), claim, self.ticket.is_some() || self.awaiting_claim(tab));
        match effect {
            ActivityEffect::RefreshHold => {
                if self.last_activity.is_some_and(|at| now.saturating_duration_since(at) < MAIN_ACTIVITY_INTERVAL) {
                    return ActivityEffect::None;
                }
                self.last_activity = Some(now);
            }
            ActivityEffect::RequestClaim => self.request_claim(Some(tab)),
            ActivityEffect::None => {}
        }
        effect
    }

    fn should_offer(&mut self, present: Option<u64>, area: [f32; 4], server: Option<[f32; 4]>, fit: bool) -> bool {
        let owner = present.map(|tab| self.size_owner(tab)).unwrap_or_default();
        self.follow.observe(present, owner, area, server, fit, self.ticket.is_some())
    }

    pub(super) fn record_offer(&mut self, tab: u64, area: [f32; 4], ticket: u64) {
        self.ticket = Some(ticket);
        // A claim on another client's tab offers an area this window never
        // drove: the server's area stays until it hands the tab over.
        self.offer_area = (self.size_owner(tab) != SizeOwner::Other).then_some((tab, area));
        self.sent = Some((tab, std::time::Instant::now()));
        self.layout = Some((ticket, tab, area));
        self.offered = Some((tab, area));
        self.pending_explicit = (self.follow.requested(tab)).then_some(tab);
        self.follow.claimed();
    }

    /// Re-arms an offer rejected due to a stale workspace revision so an
    /// explicit claim or attach/resize refit is retried against the new revision.
    pub(super) fn retry_conflict(&mut self) {
        self.sent = None;
        self.offered = None;
        if let Some(tab) = self.pending_explicit.take() {
            self.follow.request(tab);
        } else {
            self.follow.reconnect();
        }
    }

    pub(super) fn settle_offer(&mut self) {
        self.sent = None;
        self.pending_explicit = None;
    }

    pub(super) fn area(&self) -> Option<[f32; 4]> {
        self.dock_frame.as_ref().map(DockFrame::area)
    }

    /// Offering the landing area must not project the captured panes
    /// through that area. Keep their last arrangement for this one frame.
    fn capture_area(&self, tab: u64, slide: Option<&crate::dock::Slide>) -> Option<[f32; 4]> {
        self.arranged_area(tab).filter(|_| slide.is_some_and(|s| s.holding()))
    }

    /// The area the tab's `pane_rects` were last laid out for.
    fn arranged_area(&self, tab: u64) -> Option<[f32; 4]> {
        self.arranged.filter(|(id, _)| *id == tab).map(|(_, area)| area)
    }

    pub(super) fn tab_area(&self, tab: u64, server: Option<[f32; 4]>) -> Option<[f32; 4]> {
        if let Some((driven_tab, area)) = self.driven
            && driven_tab == tab
        {
            return Some(area);
        }
        // Until the server answers this client's offer, its area is the one
        // the offer replaces: a view leaving Main View right after driving
        // the offered area (a detent snap) keeps the panes where they are.
        // The reply carries the server's state, accepted or not.
        if self.ticket.is_some()
            && let Some((offered_tab, area)) = self.offer_area
            && offered_tab == tab
        {
            return Some(area);
        }
        server
    }

    // The keyboard can return to the current server size before the server
    // replies to an intermediate resize. That reply can still move this tab.
    fn pending_resize_away_from(&self, tab: u64, area: [f32; 4]) -> bool {
        let Some(ticket) = self.ticket else { return false };
        // A focus change clears the deduplication cache. Keep using the
        // actual edit, or its displayed area if layout_applied arrived first.
        let pending = match self.layout {
            Some((edit, id, sent)) if edit == ticket => Some((id, sent)),
            _ => self.offer_area,
        };
        pending.is_some_and(|(id, sent)| id == tab && !main_follow::same_area(sent, area))
    }

    /// An earlier keyboard resize may still be pending when a new fit starts.
    pub(super) fn layout_for_fit(&self, tab: u64, area: [f32; 4]) -> Option<u64> {
        let (edit, target, offered) = self.layout?;
        (target == tab && main_follow::same_area(offered, area)).then_some(edit)
    }

    /// The server's acknowledgement of one of this client's edits.
    pub(super) fn applied(&mut self, applied: graffitty_protocol::layout::LayoutApplied) {
        if self.layout.is_some_and(|(edit, _, _)| edit == applied.edit) {
            self.layout = None;
        }
    }

    /// No area offer of this window awaits its reply or its `layout_applied`:
    /// the terminals have reflowed to it, so a sidebar drag may send the next.
    pub(super) fn reflow_settled(&self) -> bool {
        self.ticket.is_none() && self.layout.is_none()
    }

    /// The server has applied the main area `current`, which this client's
    /// docks now leave, terminals included: an offer for it went out after
    /// the docks changed and its `layout_applied` came back, or none was due.
    pub(super) fn settled(&self, current: [f32; 4]) -> bool {
        self.area() == Some(current) && self.ticket.is_none() && self.layout.is_none()
            && self.presented.as_ref().is_none_or(|(tab, _)| !self.awaiting_claim(*tab))
    }
}

pub(super) struct FitMotion {
    start: (f32, f32, f32),
    began: std::time::Instant,
    reflow: Option<Reflow>,
    /// The time this fit samples, from `began`: ticked once per frame
    /// ([`Self::tick`]), so the zoom, status strips, graph and fades of one
    /// frame read one time. A late frame advances it as a dock slide's.
    clock: SlideClock,
    /// Bench evidence: every frame the clock ticked since the bench last
    /// took them, renders it did not draw itself included.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    ticks: Vec<std::time::Instant>,
}

use graffitty_workspace_core::motion::SlideClock;

/// A fit onto Main View that claims a new main area (`fit_reflow`).
enum Reflow {
    /// The view on screen stays until the claim's reflow is in.
    Held(super::fit_reflow::Hold),
    /// The held image fades out over the reflowed workspace.
    Fading(super::fit_reflow::Fading),
    /// The reflow left the main area as it was: nothing to fade.
    Unchanged,
}

/// Start every fit from the opacity actually displayed, including a reversed fit.
/// The fade itself is scene-core's `inspection::fade`.
#[derive(Default)]
pub(super) struct IndicatorFade {
    began: Option<std::time::Instant>,
    from: f32,
    opacity: f32,
}

impl IndicatorFade {
    pub fn sample(&mut self, motion: Option<&FitMotion>, visible: bool) -> f32 {
        self.at(motion.map(FitMotion::began), motion.map_or(1., FitMotion::progress), visible)
    }

    fn at(&mut self, began: Option<std::time::Instant>, progress: f32, visible: bool) -> f32 {
        if self.began != began {
            self.began = began;
            self.from = self.opacity;
        }
        self.opacity = inspection::fade(self.from, f32::from(visible), progress);
        self.opacity
    }
}

/// The fit's clock: the wall clock, which the E2E build can slow down.
pub(super) fn fit_instant() -> std::time::Instant {
    #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
    return crate::e2e::animation_now();
    #[cfg(not(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e")))]
    std::time::Instant::now()
}

impl FitMotion {
    pub(super) fn new(start: (f32, f32, f32)) -> Self {
        Self {
            start,
            began: fit_instant(),
            reflow: None,
            clock: SlideClock::new(0.),
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            ticks: Vec::new(),
        }
    }

    /// Advances the fit to the frame drawn at `now`. Call once per frame,
    /// before anything reads the fit. A held fit waits at its start.
    pub(super) fn tick(&mut self, now: std::time::Instant) {
        if self.hold_ref().is_none() {
            self.clock.tick(now.saturating_duration_since(self.began).as_secs_f64());
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            self.ticks.push(now);
        }
    }

    /// A fit from `start`, which shows `area`, that first waits for this
    /// window's main-area claim to reflow.
    pub(super) fn held(start: (f32, f32, f32), area: [f32; 4]) -> Self {
        Self { reflow: Some(Reflow::Held(super::fit_reflow::Hold::new(area))), ..Self::new(start) }
    }

    pub(super) fn hold_mut(&mut self) -> Option<&mut super::fit_reflow::Hold> {
        match &mut self.reflow {
            Some(Reflow::Held(hold)) => Some(hold),
            _ => None,
        }
    }

    /// Ends the hold: the camera animates from now over the reflowed `area`.
    /// `rect`: where a pane now is.
    pub(super) fn release(&mut self, area: [f32; 4], rect: impl Fn(&str) -> Option<[f32; 4]>) {
        let Some(Reflow::Held(hold)) = &self.reflow else { return };
        let reflow = if hold.area == area {
            Reflow::Unchanged
        } else {
            let (start, fading) = super::fit_reflow::Fading::new(hold, self.start, area, rect);
            self.start = start;
            Reflow::Fading(fading)
        };
        self.began = fit_instant();
        self.clock = SlideClock::new(0.);
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        self.ticks.clear();
        self.reflow = Some(reflow);
    }

    /// The held image to fade out, once released.
    pub(super) fn fading(&self) -> Option<&super::fit_reflow::Fading> {
        match &self.reflow {
            Some(Reflow::Fading(fading)) => Some(fading),
            _ => None,
        }
    }

    /// This fit lands on Main View with this window's own new area: it keeps
    /// presenting Main View throughout.
    pub(super) fn reflows(&self) -> bool {
        self.reflow.is_some()
    }

    pub(super) fn held_area(&self) -> Option<[f32; 4]> {
        self.hold_ref().map(|hold| hold.area)
    }

    pub(super) fn is_held(&self) -> bool {
        self.hold_ref().is_some()
    }

    /// Bench evidence: the time the last tick sampled, in seconds.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn sampled_seconds(&self) -> f32 {
        self.clock.elapsed()
    }

    /// Bench evidence: the frames ticked since the last call, oldest first.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn take_ticks(&mut self) -> Vec<std::time::Instant> {
        std::mem::take(&mut self.ticks)
    }

    /// The last frame sampled the end: the fit's final frame is on screen.
    pub(super) fn finished(&self) -> bool {
        self.hold_ref().is_none() && self.clock.elapsed() >= inspection::SECONDS
    }

    fn hold_ref(&self) -> Option<&super::fit_reflow::Hold> {
        match &self.reflow {
            Some(Reflow::Held(hold)) => Some(hold),
            _ => None,
        }
    }

    /// The projection the fit started from.
    pub(super) fn start(&self) -> (f32, f32, f32) {
        self.start
    }

    /// When this fit started, so status strips detect new or interrupted fits.
    pub(super) fn began(&self) -> std::time::Instant {
        self.began
    }

    /// Opacity follows the frame's time while the camera eases in and out.
    fn progress(&self) -> f32 {
        if self.hold_ref().is_some() {
            return 0.;
        }
        inspection::progress(self.clock.elapsed())
    }

    pub(super) fn weight(&self) -> f32 {
        inspection::ease(self.progress())
    }

    /// `center`: the view centre in the projection's screen coordinates.
    pub(super) fn project(&self, target: (f32, f32, f32), center: [f32; 2]) -> (f32, f32, f32) {
        self.project_at(target, center, self.progress())
    }

    fn project_at(&self, target: (f32, f32, f32), center: [f32; 2], progress: f32) -> (f32, f32, f32) {
        // Keep endpoint offsets exact through a hold and on the final frame.
        if progress <= 0. {
            return self.start;
        }
        if progress >= 1. {
            return target;
        }
        let view = |projection| inspection::View::from_projection(projection, center);
        inspection::sample(view(self.start), view(target), progress).projection(center)
    }
}

/// `WorkspaceView.spans_main_area`: a pane inside the main area that spans
/// its full width or height (one side of a split) fits to Main View.
pub fn spans_main_area([x, y, w, h]: [f32; 4], [ax, ay, aw, ah]: [f32; 4]) -> bool {
    let inside = x >= ax - 1. && y >= ay - 1. && x + w <= ax + aw + 1. && y + h <= ay + ah + 1.;
    inside
        && (((x - ax).abs() <= 1. && (x + w - ax - aw).abs() <= 1.)
            || ((y - ay).abs() <= 1. && (y + h - ay - ah).abs() <= 1.))
}

/// The Main View detent (`WorkspaceView._magnetize_navigation`) backed by
/// `graffitty_scene_core::main_detent::MainDetent`.
pub(super) struct MainMagnet {
    detent: graffitty_scene_core::main_detent::MainDetent,
    epoch: std::time::Instant,
}

impl Default for MainMagnet {
    fn default() -> Self {
        Self {
            detent: Default::default(),
            epoch: std::time::Instant::now(),
        }
    }
}

impl MainMagnet {
    fn now_ms(&self, now: std::time::Instant) -> u64 {
        now.saturating_duration_since(self.epoch).as_millis() as u64
    }

    pub(super) fn release(&mut self) {
        self.detent.release();
    }

    pub(super) fn begin(
        &mut self,
        now: std::time::Instant,
    ) -> Option<(graffitty_scene_core::glam::Vec2, f32)> {
        let ms = self.now_ms(now);
        self.detent.begin(ms)
    }

    pub(super) fn evaluate(
        &mut self,
        center: graffitty_scene_core::glam::Vec2,
        zoom: f32,
        main_center: graffitty_scene_core::glam::Vec2,
        main_zoom: f32,
        viewport: graffitty_scene_core::glam::Vec2,
    ) -> bool {
        self.detent
            .evaluate(center, zoom, main_center, main_zoom, viewport)
    }
}

/// The wheel zoom (`WorkspaceView.wheel_zoom`) backed by
/// `graffitty_scene_core::main_detent::WheelZoomAccumulator`.
#[derive(Default)]
pub(super) struct WheelZoom {
    inner: graffitty_scene_core::main_detent::WheelZoomAccumulator,
    last: Option<std::time::Instant>,
}

impl WheelZoom {
    pub const STEP: f32 = graffitty_scene_core::main_detent::WHEEL_ZOOM_STEP;
    /// Time constant: about 95% of a notch lands within three of these.
    pub const TIME: f32 = graffitty_scene_core::main_detent::WHEEL_ZOOM_TIME;

    /// Queues `notches` and returns the first frame's share, which lands at once.
    #[cfg(test)]
    pub fn add(&mut self, notches: f32, at: Point<Pixels>, now: std::time::Instant) -> f32 {
        self.add_toward(notches, at, now, None)
    }

    /// `add`, where `land` is (the current zoom, Main View's zoom): a notch
    /// ending within 0.05 of Main eases into Main exactly (WorkspaceView.wheel_zoom).
    pub fn add_toward(
        &mut self,
        notches: f32,
        at: Point<Pixels>,
        now: std::time::Instant,
        land: Option<(f32, f32)>,
    ) -> f32 {
        let (current_zoom, main_zoom) = match land {
            Some((zoom, main)) => (zoom, Some(main)),
            None => (1.0, None),
        };
        let step = self.inner.add(
            notches,
            graffitty_scene_core::glam::Vec2::new(f32::from(at.x), f32::from(at.y)),
            current_zoom,
            main_zoom,
        );
        self.last = self.inner.active().then_some(now);
        step.log_delta
    }

    pub fn cancel(&mut self) {
        self.inner.cancel();
        self.last = None;
    }

    pub fn active(&self) -> bool {
        self.inner.active()
    }

    pub fn at(&self) -> Point<Pixels> {
        let anchor = self.inner.anchor();
        point(px(anchor.x), px(anchor.y))
    }

    #[cfg(test)]
    pub fn pending(&self) -> f32 {
        self.inner.pending()
    }

    /// The log-zoom to apply for the time since the last frame.
    pub fn advance(&mut self, now: std::time::Instant) -> f32 {
        let Some(last) = self.last.replace(now) else {
            return 0.;
        };
        let step = self
            .inner
            .advance(now.saturating_duration_since(last).as_secs_f32());
        if !self.inner.active() {
            self.last = None;
        }
        step.log_delta
    }
}

/// The macOS mapping of one scroll event to a workspace zoom: a phased
/// (trackpad) scroll zooms at once like a pan gesture; an unphased one is a
/// wheel notch that eases. Returns `(immediate factor, wheel notches)`.
pub fn scroll_zoom(event: &ScrollEvent) -> (f32, f32) {
    let dy = match event.delta {
        ScrollDelta::Lines(delta) => delta.y,
        ScrollDelta::Pixels(delta) => f32::from(delta.y) * 0.03,
    };
    if dy == 0. {
        return (1., 0.);
    }
    if matches!(event.touch_phase, TouchPhase::Unphased) {
        (1., dy.signum() * (dy.abs() * 0.3).max(1.))
    } else {
        ((dy * 0.08).clamp(-1., 1.).exp(), 0.)
    }
}

impl Desktop {
    /// `WorkspaceView.content_rect`: this window's live Main area while it
    /// drives `tab`, otherwise the server's last reported area.
    pub(super) fn tab_area(&self, tab: u64) -> Option<[f32; 4]> {
        // The offer can change the target before we capture the old frame.
        if self.tab == Some(tab)
            && let Some(area) = self.fit_motion.as_ref().and_then(FitMotion::held_area)
        {
            return Some(area);
        }
        self.main_size.capture_area(tab, self.docks.slide.as_ref())
            .or_else(|| self.landing_tab_area(tab))
    }

    pub(super) fn landing_tab_area(&self, tab: u64) -> Option<[f32; 4]> {
        self.main_size.tab_area(tab, self.state.tabs.get(&tab).map(|t| t.area))
    }

    /// The main area this window offers the server for its current docks and
    /// touch key strip.
    pub(super) fn main_area(&self, win: &Window) -> [f32; 4] {
        let viewport = win.viewport_size();
        let tab_bar = self.tab_bar_height();
        let key_strip = self.key_strip_reserve();
        let current = self.docks.insets(f32::from(viewport.width), f32::from(viewport.height) - tab_bar - key_strip);
        let insets = self.main_size.peek_layout_insets(current, !self.frames_main(), self.tab);
        DockFrame { viewport, insets, tab_bar, key_strip }.area()
    }

    /// Re-arranges `pane_rects` when the active tab's effective area changed
    /// (for example while the soft keyboard slides open or closed).
    pub(super) fn sync_driven_layout(&mut self) {
        let Some(tab) = self.tab else { return };
        let Some(area) = self.tab_area(tab) else { return };
        if self.main_size.arranged == Some((tab, area)) {
            return;
        }
        let landing = self.arriving.as_ref().is_some_and(|arriving| {
            arriving.landing(Some(tab), self.state.layout.tabs.get(&tab))
        });
        if self.geometry.as_ref().is_none_or(|d| d.previewing_session(&self.workspace) && d.target.is_none())
            && self.pending_drop.is_none()
            && !landing
            && let Some(layout) = self.state.layout.tabs.get_mut(&tab)
        {
            self.pane_rects = layout.arrange(area);
            if let Some(motion) = &self.drop_motion {
                motion.advance(&mut self.pane_rects);
            }
            self.main_size.arranged = Some((tab, area));
        }
    }

    // Creation inherits the server's current tab area. A sidebar drag can
    // coalesce the last resize behind an earlier claim on a slow connection.
    pub(super) fn creation_waits_for_resize(&self) -> bool {
        let Some((tab, _)) = self.main_presented() else { return false };
        let Some(frame) = &self.main_size.dock_frame else { return false };
        let area = frame.offer_area(&self.docks);
        self.main_size.pending_resize_away_from(tab, area)
            || (self.main_size.driven.is_some_and(|(id, _)| id == tab)
                && self.offer_due(tab, area)
                && (self.offer_in_flight() || self.main_size.awaiting_claim(tab)))
    }

    pub(super) fn sync_main_size(&mut self, win: &Window, cx: &App) -> Result<()> {
        // Apply any pending saved view before checking `frames_main()` so a tab
        // restored into Overview never claims or offers Main View on its first frame.
        self.restore_saved_view(win);
        let viewport = win.viewport_size();
        let w = f32::from(viewport.width);
        let tab_bar = self.tab_bar_height();
        let key_strip = self.key_strip_reserve();
        let h = f32::from(viewport.height) - tab_bar - key_strip;
        // Arrange panes at the live edge on every frame. Waiting for a PTY
        // resize here would fit stale pane bounds into the moving viewport.
        let current_insets = self.docks.insets(w, h);
        let navigated = !self.frames_main();
        let insets = self.main_size.layout_insets(current_insets, navigated, self.tab);
        let frame = DockFrame { viewport, insets, tab_bar, key_strip };
        let area = frame.area();
        let offer_area = frame.offer_area(&self.docks);
        self.main_size.dock_frame = Some(frame);
        // A reconnected client must select a workspace and receive its layout
        // before publishing Main View or offering a pane size.
        if self.workspace.is_empty()
            || !self.workspace_topology_ready
            || self.session_switching.is_some()
            || !self.workspace_requests.is_empty()
        {
            self.main_size.driven = None;
            return Ok(());
        }
        let present = self.main_presented();
        let fit_main_view = !cx.has_global::<FollowServer>();
        // Match RemoteSessionBackend.content_rect: drive the local Main area
        // immediately while this window owns Main View (outside FitReflow and a
        // Cmd+B slide's held frame, which waits for the reflow).
        self.main_size.driven = present
            .as_ref()
            .filter(|(tab, _)| drives_main_tab(self.drive_gate(win, *tab, area, fit_main_view)))
            .map(|(tab, _)| (*tab, area));
        self.sync_driven_layout();
        // Overview is visible with empty focus. Its owner can still resize floating panes.
        let reported = present.clone().or_else(|| self.tab.map(|tab| (tab, String::new())));
        // A tab moving to another window has left this one without its panes.
        // If it was the last, its session ends and the server refuses a report.
        let leaving = present.is_none()
            && super::TransferClose::closes(self.transfer_close.as_ref(), Some(&self.workspace));
        if self.main_size.presented != reported && !leaving {
            // Passive presentation updates never refresh human-activity hold
            // (`RemoteConnection.report_main_view`); real input does via `note_main_activity`.
            self.request(
                json!({"type":"main_view","tab":reported.as_ref().map(|p|p.0),
                "pane":reported.as_ref().map(|p|&p.1),"active":false}),
            )?;
            self.main_size.presented = reported;
            self.main_size.offered = None;
            self.main_size.last_activity = None;
        }
        let server_area = present
            .as_ref()
            .and_then(|(tab, _)| self.state.tabs.get(tab).map(|settings| settings.area));
        // Coalesce only server offers, for a mouse or finger sidebar drag. A
        // release, lift or cancel stops waiting for layout_applied and uses
        // the normal offer rules immediately.
        let sidebar_drag = self.docks.dragging_sidebar_width();
        if sidebar_drag && !self.main_size.reflow_settled() {
            return Ok(());
        }
        let area = offer_area;
        let want_offer = self.main_size.should_offer(
            present.as_ref().map(|p| p.0),
            area,
            server_area,
            fit_main_view,
        );
        let Some((tab, _)) = present else {
            return Ok(());
        };
        if !self.state.layout.tabs.contains_key(&tab) || server_area.is_none() { return Ok(()); }
        if !want_offer || self.offer_in_flight() || self.main_size.awaiting_claim(tab)
            || self.main_size.offered.is_some_and(|(t, a)| t == tab && main_follow::same_area(a, area)) {
            return Ok(());
        }
        if sidebar_drag && self.docks.slide.is_none() {
            self.capture_reflow_step(std::time::Instant::now());
        }
        let ticket = self.connection.client.request_async(
            json!({"type":"workspace_edit",
            "expected_revision":self.state.revision,"claim":true,"edit":{"op":"tab","tab":tab,
            "layout":self.state.layout.tabs[&tab],"settings":{"area":area}}}),
        )?;
        self.main_size.record_offer(tab, area, ticket);
        Ok(())
    }

    /// `TerminalHost._input` → `RemoteSessionBackend.note_activity`: holds this
    /// client's owned Main View against steals during ongoing input, and claims
    /// another client's Main View on discrete presses/typing.
    pub(super) fn note_main_activity(&mut self, claim: bool, cx: &mut Context<Self>) {
        if claim && self.direct_touch.holds_claim() {
            return;
        }
        if self.workspace.is_empty()
            || !self.workspace_topology_ready
            || self.session_switching.is_some()
            || !self.workspace_requests.is_empty()
            || self.messages.server_lost() || !self.frames_main() || self.graph.open {
            return;
        }
        let Some(tab) = self.tab else { return };
        let fit_main_view = !cx.has_global::<FollowServer>();
        match self
            .main_size
            .note_activity(tab, claim, fit_main_view, std::time::Instant::now())
        {
            ActivityEffect::None => {}
            ActivityEffect::RefreshHold => {
                if let Some((tab, pane)) = self.main_size.presented.clone() {
                    let result = self.request(json!({
                        "type": "main_view",
                        "tab": tab,
                        "pane": pane,
                        "active": true,
                    }));
                    if result.is_err() { self.main_size.last_activity = None; }
                    self.result(result, cx);
                }
            }
            ActivityEffect::RequestClaim => {
                cx.notify();
            }
        }
    }

    /// The tab and focused pane this window presents as Main View, if it does.
    fn main_presented(&self) -> Option<(u64, String)> {
        self.tab
            .zip(self.pane)
            .filter(|_| {
                self.frames_main()
                    && !self.graph.open
                    // A fit that reflows onto Main View presents it from the start.
                    && self.fit_motion.as_ref().is_none_or(FitMotion::reflows)
            })
            .map(|(tab, pane)| (tab, pane_id::address(pane)))
    }

    /// The Main View (`not overview`): Main framing, or a pane fit that
    /// lands on the main area, not navigated.
    pub(super) fn frames_main(&self) -> bool {
        if self.navigation != Navigation::default() {
            return false;
        }
        match self.framing {
            FrameMode::Main => true,
            FrameMode::Pane(_) => self
                .tab
                .and_then(|t| self.tab_area(t))
                .is_some_and(|area| self.framing.frames_main(area, || self.frame_target(self.framing, area))),
            _ => false,
        }
    }

    /// Whether `area` differs from the tab's and can be offered at all.
    fn offer_due(&self, tab: u64, area: [f32; 4]) -> bool {
        area[2] >= 1. && area[3] >= 1. && self.state.tabs.get(&tab).is_some_and(|settings| !main_follow::same_area(settings.area, area))
    }

    pub(super) fn arrival_layout_ready(&self, tab: u64) -> bool {
        // A tiling or focus edit can defer the very first Main View offer.
        self.main_size.arrival_layout_ready(tab, self.offer_in_flight())
    }

    /// Whether another edit in flight (a drop, a drag, or the focus a title
    /// click publishes) would make a claim's revision stale so it must wait.
    fn offer_in_flight(&self) -> bool {
        self.pending_drop.is_some()
            || self.main_size.ticket.is_some()
            || !self.tiling_requests.is_empty()
            || self.pane_focus_ticket.is_some()
            || self.geometry.is_some()
    }

    /// The new main area this window will claim as Main View, now or once
    /// the edit in flight is acknowledged.
    pub(super) fn main_area_claim(&self, win: &Window, cx: &App) -> Option<[f32; 4]> {
        let (tab, _) = self.main_presented()?;
        let area = self.main_area(win);
        (!cx.has_global::<FollowServer>() && (self.offer_due(tab, area) || self.main_size.pending_resize_away_from(tab, area)))
            .then_some(area)
    }

    /// `toggle_fit_pane` for a title double-click: the same framing as
    /// Cmd+Enter, animated from the view on screen.
    pub(super) fn animate_pane_fit(&mut self, id: u64, win: &Window, cx: &App) -> Result<()> {
        // Right after Cmd+B or a soft-keyboard resize the view is rebased on
        // the next frame, which skips that while a fit runs: start from the
        // view on screen.
        self.rebase_dock_change(win);
        let Some((tab, tab_area)) = self
            .tab
            .and_then(|t| Some((t, self.tab_area(t)?)))
        else {
            return Ok(());
        };
        let area = fit_hold_area(tab, tab_area, self.painted_tab, self.painted_area);
        let start = self.sheet_projection(win, area);
        // Graffitty compares its navigation camera: a running fit's sample,
        // never the typing zoom.
        let stable = if self.fit_motion.is_some() { start } else { self.base_projection(win, area) };
        if self.toggle_pane_framing(id)? {
            self.pane_fit_fallback(id, win, area, stable);
        }
        if dock_slide::release_for_fit(
            self.frames_main(),
            self.docks.slide.as_mut(),
            &mut self.docks.freeze,
        ) || (!self.frames_main() && self.resize_anchor.is_none())
        {
            self.record_resize_anchor(win);
        }
        if self.frames_main() {
            self.main_size.release_layout();
            self.main_size.request_claim(self.tab);
            if fit_reflow::deferred_to_dock_slide(true, self.docks.slide.as_ref()) {
                return Ok(());
            }
        }
        // Landing on Main View with a new area for this window holds first.
        let reflows = self.host_window == win.window_handle() && self.main_area_claim(win, cx).is_some();
        self.fit_motion = Some(if reflows { self.held_fit(tab, start, area) } else { FitMotion::new(start) });
        Ok(())
    }

    /// `_toggle_fit_frame` endpoints: a pane fitted through its fallback
    /// returns; otherwise fit the pane (Main View when it spans Main),
    /// or return from it. True for a fresh fit to the pane.
    pub(super) fn toggle_pane_framing(&mut self, id: u64) -> Result<bool> {
        let target = pane_toggle_target(self.framing, self.navigation, self.previous_framing, id);
        if target == FrameMode::PaneOverview(id) {
            self.fit_view(target)?;
            return Ok(false);
        }
        let previous = self.framing;
        self.fit_view(target)?;
        Ok(self.framing == FrameMode::Pane(id) && previous != FrameMode::Pane(id))
    }

    /// Graffitty: a view already at the pane's fit gets a useful return view,
    /// the pane at 30 % coverage, instead of animating to where it is.
    pub(super) fn pane_fit_fallback(&mut self, id: u64, win: &Window, area: [f32; 4], stable: (f32, f32, f32)) {
        if already_fitted(stable, self.base_projection(win, area)) {
            self.framing = FrameMode::PaneOverview(id);
        }
    }
}

/// Only Main fits relative to its area. After a pan, a pending local claim
/// can fall back to the server's area even when no other client owns Main.
fn area_change_keeps_camera(framing: FrameMode) -> bool {
    framing == FrameMode::Main
}

/// `Desktop::resize_anchor`: viewport size, sheet top, tab, Main area, the
/// view, dock insets.
pub(super) type ResizeAnchor = ([f32; 2], f32, u64, [f32; 4], (f32, f32, f32), [f32; 4]);

/// Whether an input event arrived after the viewport size, tab bar top, or
/// dock insets changed since `anchor`, requiring an immediate rebase before
/// reading the view on screen.
fn needs_input_rebase(anchor: ResizeAnchor, size: [f32; 2], top: f32, insets: [f32; 4]) -> bool {
    anchor.0 != size || anchor.1 != top || anchor.5 != insets
}

/// The Main area `animate_pane_fit` holds on its capture frame: the area
/// actually painted for `tab`, falling back to `area` before the first paint.
fn fit_hold_area(
    tab: u64,
    area: [f32; 4],
    painted_tab: Option<(u64, (f32, f32, f32))>,
    painted_area: [f32; 4],
) -> [f32; 4] {
    if painted_tab.is_some_and(|(painted, _)| painted == tab)
        && painted_area[2] >= 1.
        && painted_area[3] >= 1.
    {
        painted_area
    } else {
        area
    }
}

/// Whether the Main area this frame draws for the anchored `tab` differs
/// from the one recorded as the frame began: `sync_main_size` drove a new
/// local area, or a navigated view fell back to the server's while a local
/// layout is pending. Only then is the anchor checked again.
/// Whether a dock change keeps the view on screen in Main View: while a pane
/// drag (title, divider or edge) holds its layout and press, or Cmd+B made
/// with one held left the workspace (`dock_transition_moves_workspace`).
/// Otherwise Main View refits.
pub(super) fn drag_keeps_view(held: bool, old_insets: [f32; 4], insets: [f32; 4]) -> bool {
    held && old_insets != insets
}

/// Temporary Main View pin created when a dock change runs under a held pane
/// press or drag (`drag_keeps_view`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DragPin {
    pub(super) tab: u64,
    pub(super) navigation: Navigation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DragPinAction {
    /// Keep the pin while the drag or its in-flight drop is still active.
    Wait,
    /// The drag ended and the view still matches the pin: glide back to Main View.
    ReturnToMain,
    /// The user navigated, switched tabs, or left Main framing: drop the pin.
    Clear,
}

/// Decides whether a temporary `drag_pin` should keep waiting, glide back to
/// Main View, or clear without overriding user navigation.
pub(super) fn drag_pin_action(
    pin: DragPin,
    tab: Option<u64>,
    framing: FrameMode,
    navigation: Navigation,
    drag_active: bool,
    nav_busy: bool,
) -> DragPinAction {
    if tab != Some(pin.tab) || framing != FrameMode::Main || navigation != pin.navigation || nav_busy {
        return DragPinAction::Clear;
    }
    if drag_active {
        return DragPinAction::Wait;
    }
    DragPinAction::ReturnToMain
}

pub(super) fn area_moved_since_anchor(anchor: Option<ResizeAnchor>, tab: Option<u64>, area: Option<[f32; 4]>) -> bool {
    matches!((anchor, tab, area), (Some(anchor), Some(tab), Some(area)) if anchor.2 == tab && anchor.3 != area)
}

/// Rebase a non-Main `navigation` across viewport, chrome, Main-area, or dock
/// inset changes so the displayed canvas keeps its exact screen position, zoom,
/// and pan (only docked panels move).
#[allow(clippy::too_many_arguments)]
pub(super) fn rebase_navigation_for_frame(
    framing: FrameMode,
    navigation: Navigation,
    touch: bool,
    old_size: [f32; 2],
    size: [f32; 2],
    old_top: f32,
    top: f32,
    old_area: [f32; 4],
    area: [f32; 4],
    old_view: (f32, f32, f32),
    old_insets: [f32; 4],
    insets: [f32; 4],
    new_fit: (f32, f32, f32),
) -> Option<Navigation> {
    let should_rebase = if old_area == area {
        old_size != size || old_top != top || old_insets != insets
    } else {
        area_change_keeps_camera(framing) || old_insets != insets
    };
    if !should_rebase {
        return None;
    }
    let view = graffitty_scene_core::main_detent::rebase_origin(old_view, old_area, area);
    // On a phone only the keyboard and its chrome change the height alone.
    let target = if touch && old_size[0] == size[0] {
        inset_view(view, [old_top, top])
    } else {
        resized_view(view, old_size, size)
    };
    Some(navigation.rebased(framing, target, new_fit))
}

/// The navigation camera across a window resize: the canvas point at the
/// view's centre keeps its place there and the zoom stays. `view` is the
/// projection (screen = scale * sheet + offset) for a workspace of `old`
/// size; the result is the same view for `new`.
pub fn resized_view(view: (f32, f32, f32), old: [f32; 2], new: [f32; 2]) -> (f32, f32, f32) {
    (view.0, view.1 + (new[0] - old[0]) * 0.5, view.2 + (new[1] - old[1]) * 0.5)
}

/// A phone's keyboard, key strip or compact chrome changes only the workspace's
/// height: the view stays where it is on screen, zoom included. `top` is the
/// sheet's screen top before and after.
pub fn inset_view(view: (f32, f32, f32), top: [f32; 2]) -> (f32, f32, f32) {
    (view.0, view.1, view.2 + top[0] - top[1])
}

/// WorkspaceView.keep_screen_position: how far the view's centre moved on
/// screen when its `top` and `height` changed from the first to the second.
pub fn inset_shift(top: [f32; 2], height: [f32; 2]) -> f32 {
    (top[1] + height[1] * 0.5) - (top[0] + height[0] * 0.5)
}

/// Accumulates the vertical centre shift caused by mobile keyboard / chrome
/// height changes (`WorkspaceView.keep_screen_position`) so saved views omit
/// the soft keyboard's shift even when a tab restore coincides with a height change.
pub(super) fn accumulate_mobile_inset_shift(
    shift: &mut [f32; 2],
    previous: Option<ResizeAnchor>,
    touch_enabled: bool,
    size: [f32; 2],
    top: f32,
) {
    if let Some((old, old_top, ..)) = previous
        && touch_enabled
        && old[0] == size[0]
    {
        shift[1] += inset_shift([old_top, top], [old[1], size[1]]);
    }
}

/// WorkspaceView._update_compact_headers: the header drops its controls
/// below 15 px; with touch controls, below half the zoom that fits the pane
/// at 90 % of the visible client viewport (`content_rect`).
pub fn compact_header(touch: bool, shown: f32, viewport: [f32; 2], pane: [f32; 4]) -> bool {
    if !touch {
        return super::pane_header::HEIGHT * shown < 15.;
    }
    let fit = (viewport[0] / pane[2].max(1.)).min(viewport[1] / pane[3].max(1.)) * 0.9;
    shown < fit * 0.5
}

/// `_inspection_target(key)`: a pane spanning Main (`main`, the tiling
/// area) fits the main `area` exactly; any other pane fits at 90 %.
pub fn pane_fit_target(rect: [f32; 4], main: [f32; 4], area: [f32; 4]) -> ([f32; 4], f32) {
    if spans_main_area(rect, main) { (area, 1.) } else { (rect, 0.9) }
}

/// What a title double-click or Cmd+Enter fits. At the 30 % fallback it
/// returns. Once navigated away from it, Graffitty drops both endpoints, so
/// the pane is fitted afresh from the navigated view.
pub(super) fn pane_toggle_target(framing: FrameMode, navigation: Navigation, back: FrameMode, id: u64) -> FrameMode {
    // Graffitty reverses only the same pane's toggle (`previous.key ==
    // key`). A 30 % view whose return is another pane's fit was reached by
    // reversing that pane's toggle, so this pane's double-click fits it
    // afresh.
    let foreign = matches!(back, FrameMode::Pane(other) | FrameMode::PaneOverview(other) if other != id);
    if framing == FrameMode::PaneOverview(id) && navigation == Navigation::default() && !foreign {
        framing
    } else {
        FrameMode::Pane(id)
    }
}

/// A framing and the manual navigation on top of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Framed {
    pub mode: FrameMode,
    pub navigation: Navigation,
}

/// `fit_view`'s endpoints: (shown, return) after fitting `target`. Fitting
/// the shown, unnavigated framing swaps back; anything else keeps the shown
/// view as the return.
pub(super) fn fit_endpoints(shown: Framed, back: Framed, target: FrameMode) -> (Framed, Framed) {
    let manually_zoomed = shown.navigation != Navigation::default();
    if target == FrameMode::Overview && shown.mode == target {
        (Framed { navigation: Navigation::default(), ..shown }, back)
    } else if shown.mode == target && !manually_zoomed {
        (Framed { navigation: back.navigation.as_chosen(), ..back }, shown)
    } else {
        (Framed { mode: target, navigation: Navigation::default() }, shown)
    }
}

/// `_toggle_fit_frame` test: the view is at the fit target.
pub fn already_fitted(view: (f32, f32, f32), target: (f32, f32, f32)) -> bool {
    (view.0 - target.0).abs() < 0.001 && (view.1 - target.1).abs() < 1. && (view.2 - target.2).abs() < 1.
}

impl Desktop {
    pub fn fit_view(&mut self, target: FrameMode) -> Result<()> {
        self.cancel_strip_motion();
        self.fit_motion = None;
        self.adaptive = Default::default();
        let (shown, back) = fit_endpoints(
            Framed { mode: self.framing, navigation: self.navigation },
            Framed { mode: self.previous_framing, navigation: self.previous_navigation },
            target,
        );
        (self.framing, self.navigation) = (shown.mode, shown.navigation);
        (self.previous_framing, self.previous_navigation) = (back.mode, back.navigation);
        if dock_slide::release_for_fit(
            self.frames_main(),
            self.docks.slide.as_mut(),
            &mut self.docks.freeze,
        ) {
            // The view changed intentionally without a window handle to refresh
            // `resize_anchor` (e.g. `Overview`, which sets no `fit_requested`);
            // drop the pre-fit anchor so `anchor_navigation` does not rebase the
            // new view back to Main View after ending `SlideHold::Capture`.
            self.resize_anchor = None;
        }
        self.select(self.tab)
    }

    pub fn frame_target(&self, mode: FrameMode, area: [f32; 4]) -> ([f32; 4], f32) {
        match mode {
            FrameMode::Main => (area, 1.),
            FrameMode::PaneOverview(id) => (
                self.pane_rects
                    .get(&pane_id::address(id))
                    .copied()
                    .unwrap_or(area),
                0.3,
            ),
            FrameMode::Pane(id) => {
                let Some(&rect) = self.pane_rects.get(&pane_id::address(id)) else {
                    return (area, 1.);
                };
                // A new area can arrive a step before the panes are laid out
                // for it (Cmd+B). Compare the pane with the area it was laid
                // out for, or one that fills Main View seems to leave it.
                let laid_out = self.tab.and_then(|t| self.main_size.arranged_area(t)).unwrap_or(area);
                let main = self
                    .tab
                    .and_then(|t| self.state.layout.tabs.get(&t))
                    .filter(|t| t.enabled)
                    .map(|t| t.inner_area(laid_out))
                    .unwrap_or(laid_out);
                pane_fit_target(rect, main, area)
            }
            FrameMode::All => (
                self.pane_rects
                    .values()
                    .copied()
                    .reduce(union)
                    .unwrap_or(area),
                0.92,
            ),
            FrameMode::Overview => {
                let region = [
                    area[0] - area[2] * 1.25,
                    area[1] - area[3] * 1.25,
                    area[2] * 3.5,
                    area[3] * 3.5,
                ];
                (
                    self.pane_rects.values().fold(region, |r, &[x, y, w, h]| {
                        union(r, [x - 80., y - 80., w + 160., h + 160.])
                    }),
                    1.,
                )
            }
        }
    }
}

/// What the 3D world follows this frame (`Desktop::world_views`): the
/// projections `(scale, x, y)` at rest and shown, the running fit's start and
/// eased weight, and where those coordinates start in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WorldViews {
    pub rest: (f32, f32, f32),
    pub shown: (f32, f32, f32),
    /// The clock the world rides to `shown`: a running glide's measured
    /// progress, else a running fit's eased weight, `(started, weight)`.
    pub fit: Option<(std::time::Instant, f32)>,
    pub origin: [f32; 2],
}

/// What the 3D world keeps between frames (`Desktop::world_views`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct WorldHold {
    /// Dock insets at the last rest: the world's reference while navigated.
    insets: Option<[f32; 4]>,
    /// The navigation last seen and the insets it was made for. A dock change
    /// rebases navigation a frame later (or after a running fit): until then
    /// the navigation still describes the view on the old insets.
    based: Option<(Navigation, [f32; 4])>,
}

impl WorldHold {
    /// The insets `navigation` refers to: the live ones once it changes (a
    /// rebase or the user's own move, which rebases first) or at rest; the
    /// earlier ones while it waits for its rebase.
    fn based_insets(&mut self, navigation: Navigation, live: [f32; 4], resting: bool) -> [f32; 4] {
        let insets = match self.based {
            Some((seen, insets)) if seen == navigation && !resting => insets,
            _ => live,
        };
        self.based = Some((navigation, insets));
        insets
    }

    /// The world's reference insets: renewed at rest, kept while navigated.
    fn reference(&mut self, live: [f32; 4], resting: bool) -> [f32; 4] {
        if resting || self.insets.is_none() {
            self.insets = Some(live);
        }
        self.insets.unwrap_or(live)
    }
}

#[cfg(test)]
mod world_hold_tests {
    use super::{Navigation, WorldHold};

    const SHOWN: [f32; 4] = [0., 0., 0., 0.];
    const HIDDEN: [f32; 4] = [280., 0., 0., 24.];

    /// Cmd+B while navigated: the rebase lands later (after a running fit),
    /// and until then the navigation still means the pre-toggle view.
    #[test]
    fn navigation_keeps_its_insets_until_it_is_rebased() {
        let mut hold = WorldHold::default();
        let zoomed = Navigation::at(0.5, [120., 30.], None);
        assert_eq!(hold.based_insets(zoomed, SHOWN, false), SHOWN);
        // Docks hidden; the navigation waits for its rebase.
        assert_eq!(hold.based_insets(zoomed, HIDDEN, false), SHOWN);
        assert_eq!(hold.based_insets(zoomed, HIDDEN, false), SHOWN, "a running fit defers the rebase");
        // The rebase (a new navigation) refers to the live insets.
        let rebased = Navigation::at(0.5, [-20., 18.], None);
        assert_eq!(hold.based_insets(rebased, HIDDEN, false), HIDDEN);
        // At rest the live insets apply at once.
        assert_eq!(hold.based_insets(Navigation::default(), SHOWN, true), SHOWN);
    }

    #[test]
    fn returning_to_main_replaces_both_world_references_even_with_the_same_navigation() {
        use graffitty_scene_core::main_detent::fit_in_insets;
        let area = [0., 0., 1280., 800.];
        let fit = |insets| fit_in_insets([1280., 800.], insets, area, area, 1.);
        let pan = Navigation::default().panned(super::FrameMode::Main, 1., [40., -25.]);
        for (from, to) in [(SHOWN, HIDDEN), (HIDDEN, SHOWN)] {
            let mut hold = WorldHold::default();
            let before = fit(hold.reference(from, true));
            let (s, x, y) = fit(hold.based_insets(pan, from, false));
            let shown = pan.project(s, x, y);
            assert_ne!(before, fit(to));
            for _ in 0..6 {
                assert_eq!(fit(hold.reference(to, false)), before);
                let (s, x, y) = fit(hold.based_insets(pan, to, false));
                assert_eq!(pan.project(s, x, y), shown);
            }
            // A pan can land at the same relative navigation after a fresh Main View.
            let mut fresh = WorldHold::default();
            for state in [&mut hold, &mut fresh] {
                assert_eq!(fit(state.reference(to, true)), fit(to));
                assert_eq!(fit(state.based_insets(Navigation::default(), to, true)), fit(to));
                assert_eq!(fit(state.reference(to, false)), fit(to));
                assert_eq!(fit(state.based_insets(pan, to, false)), fit(to));
            }
            assert_eq!(hold, fresh);
        }
    }

    #[test]
    fn the_reference_is_renewed_at_rest_and_held_while_navigated() {
        let mut hold = WorldHold::default();
        assert_eq!(hold.reference(SHOWN, false), SHOWN, "the first frame takes the live insets");
        assert_eq!(hold.reference(HIDDEN, false), SHOWN, "navigated: Cmd+B keeps the reference");
        assert_eq!(hold.reference(HIDDEN, true), HIDDEN, "at rest it follows the docks");
    }

    const VIEWPORT: [f32; 2] = [1280., 800.];
    const CHROME: f32 = 42.;
    const BODY: [f32; 2] = [1280., 758.];
    const DOCKS: [f32; 4] = [308., 48., 0., 36.];
    const NONE: [f32; 4] = [0., 0., 0., 0.];
    const ZOOM_FRAMES: usize = 18;
    const SLIDE_FRAMES: usize = 12;
    const HANDOFF_SPIKE: f32 = 2.5;
    const STILL_PX: f32 = 0.25;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum LensMode {
        Claim,
        NoClaim,
        Fixed,
    }

    fn dock_area(insets: [f32; 4]) -> [f32; 4] {
        [
            insets[0],
            CHROME + insets[2],
            (BODY[0] - insets[0] - insets[1]).max(1.),
            (BODY[1] - insets[2] - insets[3]).max(1.),
        ]
    }

    /// Projects the 4 wall corners and 2 off-wall scenery points through
    /// `world_follow::follow_eye` and `sheet_projection::window_fraction`.
    fn project_fixed_points(follow: graffitty_scene_core::world_follow::Follow) -> [[f32; 2]; 6] {
        use graffitty_scene_core::{
            glam::{Vec2, Vec3},
            sheet_projection::window_fraction,
            world_follow::{REACH, follow_eye},
        };
        const FIXED: [Vec3; 6] = [
            Vec3::new(-8., 5., -20.),
            Vec3::new(8., 5., -20.),
            Vec3::new(-8., -5., -20.),
            Vec3::new(8., -5., -20.),
            Vec3::new(3., -2., -35.),
            Vec3::new(-6., 1., -12.),
        ];
        const EYE: Vec3 = Vec3::new(0.3, -0.2, 0.);
        const DISTANCE: f32 = 20.;
        const TAN_HALF_Y: f32 = 0.25;
        let aspect = VIEWPORT[0] / VIEWPORT[1];
        let tan_half_x = TAN_HALF_Y * aspect;
        let rect = [-tan_half_x, -TAN_HALF_Y, 2. * tan_half_x, 2. * TAN_HALF_Y];
        let centre = Vec2::new(VIEWPORT[0] * 0.5, VIEWPORT[1] * 0.5);
        let moved_eye = follow_eye(
            EYE,
            Vec3::NEG_Z,
            Vec3::Y,
            DISTANCE,
            TAN_HALF_Y,
            VIEWPORT[1],
            centre,
            follow,
            REACH,
        );
        std::array::from_fn(|i| {
            let delta = FIXED[i] - moved_eye;
            let cam = Vec3::new(delta.x, delta.y, -delta.z);
            let frac = window_fraction(rect, cam, 0.05).expect("fixed point in front of camera");
            [frac.x * VIEWPORT[0], frac.y * VIEWPORT[1]]
        })
    }

    fn max_point_step(a: [[f32; 2]; 6], b: [[f32; 2]; 6]) -> f32 {
        a.into_iter()
            .zip(b)
            .map(|(p, q)| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt())
            .fold(0.0_f32, f32::max)
    }

    fn sample_world_follow(
        hold: &mut WorldHold,
        blend: &mut graffitty_scene_core::world_follow::FollowBlend<usize>,
        area: [f32; 4],
        live: [f32; 4],
        nav: Navigation,
        fit: Option<(usize, f32)>,
    ) -> graffitty_scene_core::world_follow::Follow {
        use graffitty_scene_core::{glam::Vec2, main_detent::fit_in_insets, world_follow::Follow};
        let resting = nav == Navigation::default();
        let rest = fit_in_insets(BODY, hold.reference(live, resting), area, area, 1.);
        let based = hold.based_insets(nav, live, resting);
        let (scale, x, y) = fit_in_insets(BODY, based, area, area, 1.);
        let shown = nav.project(scale, x, y);
        let target = Follow::between(rest, shown, Vec2::new(0., CHROME));
        blend.sample(fit, target)
    }

    fn assert_smooth_world_steps(label: &str, shown: &[[[f32; 2]; 6]], from: usize) {
        let mut steps = vec![0.0_f32; shown.len()];
        for i in 1..shown.len() {
            steps[i] = max_point_step(shown[i - 1], shown[i]);
        }
        for i in (from + 1)..steps.len() {
            let prev = if i - 1 > from { steps[i - 1] } else { 0.0 };
            let next = if i + 1 < steps.len() { steps[i + 1] } else { 0.0 };
            let neighbour = prev.max(next);
            assert!(
                steps[i] <= HANDOFF_SPIKE * neighbour + STILL_PX,
                "{label}: 3D world jumped at frame {} ({:.3} px, neighbours {:.3})",
                i - from,
                steps[i],
                neighbour
            );
        }
        let settled = max_point_step(shown[shown.len() - 2], shown[shown.len() - 1]);
        assert!(settled <= STILL_PX, "{label}: 3D world did not rest ({settled:.3} px)");
    }

    fn run_world_fit_sequence(
        mode: LensMode,
        from: [f32; 4],
        to: [f32; 4],
        toggle_while_zoomed: bool,
        second_toggle_frame: Option<usize>,
        start_zoom: f32,
    ) {
        use super::{FrameMode, rebase_navigation_for_frame};
        use graffitty_scene_core::{
            inspection,
            main_detent::fit_in_insets,
            world_follow::{Follow, FollowBlend},
        };
        let label = format!(
            "{mode:?} {from:?}->{to:?} toggle={toggle_while_zoomed} press={second_toggle_frame:?} zoom={start_zoom}"
        );
        let centre = [BODY[0] * 0.5, BODY[1] * 0.5];
        let mut hold = WorldHold::default();
        let mut blend = FollowBlend::<usize>::default();
        let mut area = dock_area(from);
        let mut live = from;

        // Rest at Main View, then leave Main View with start_zoom and pan offset.
        let rest_follow = sample_world_follow(&mut hold, &mut blend, area, live, Navigation::default(), None);
        assert_eq!(rest_follow, Follow::REST, "{label}: initial rest");
        let main = fit_in_insets(BODY, live, area, area, 1.);
        let mut zoomed = inspection::View::from_projection(main, centre);
        zoomed.center[0] += 40.;
        zoomed.center[1] -= 25.;
        zoomed.zoom *= start_zoom;
        let zoomed_view = zoomed.projection(centre);
        let mut nav = Navigation::preserving(zoomed_view, main);
        let initial_follow = sample_world_follow(&mut hold, &mut blend, area, live, nav, None);
        let mut shown = vec![project_fixed_points(initial_follow)];

        if toggle_while_zoomed {
            live = to;
            // Before rebase arrives, WorldHold keeps both reference and navigation insets.
            let pre_rebase = sample_world_follow(&mut hold, &mut blend, area, live, nav, None);
            shown.push(project_fixed_points(pre_rebase));
            let fit_to = fit_in_insets(BODY, to, area, area, 1.);
            nav = rebase_navigation_for_frame(
                FrameMode::Main,
                nav,
                false,
                BODY,
                BODY,
                CHROME,
                CHROME,
                area,
                area,
                zoomed_view,
                from,
                to,
                fit_to,
            )
            .expect("zoomed-out Cmd+B must rebase");
            for _ in 0..SLIDE_FRAMES {
                let f = sample_world_follow(&mut hold, &mut blend, area, live, nav, None);
                shown.push(project_fixed_points(f));
            }
            let moved = shown[1..]
                .iter()
                .map(|pts| max_point_step(shown[0], *pts))
                .fold(0.0_f32, f32::max);
            assert!(
                moved <= STILL_PX,
                "{label}: Cmd+B while zoomed out moved 3D fixed points by {moved:.3} px"
            );
        }

        // Fit To Main View: CLAIM takes the new area at start, NO_CLAIM at landing, FIXED keeps it.
        let start = shown.len() - 1;
        if mode == LensMode::Claim {
            area = dock_area(live);
        }
        let fit_start = sample_world_follow(
            &mut hold,
            &mut blend,
            area,
            live,
            Navigation::default(),
            Some((1, 0.0)),
        );
        shown.push(project_fixed_points(fit_start));

        let last_frame = second_toggle_frame
            .map_or(ZOOM_FRAMES, |press| ZOOM_FRAMES.max(press + SLIDE_FRAMES + 1))
            + 2;
        for frame in 1..=last_frame {
            if second_toggle_frame == Some(frame) {
                live = from;
                if mode == LensMode::Claim {
                    area = dock_area(live);
                }
            }
            let fit = if frame < ZOOM_FRAMES {
                Some((1, inspection::ease(frame as f32 / ZOOM_FRAMES as f32)))
            } else {
                if mode == LensMode::NoClaim {
                    area = dock_area(live);
                }
                None
            };
            let follow = sample_world_follow(&mut hold, &mut blend, area, live, Navigation::default(), fit);
            shown.push(project_fixed_points(follow));
        }

        assert_smooth_world_steps(&label, &shown, start);
        let final_follow = sample_world_follow(&mut hold, &mut blend, area, live, Navigation::default(), None);
        assert_eq!(final_follow, Follow::REST, "{label}: Main View must land at Follow::REST");
        // Leaving Main View again must carry no stale dock reference from before the fit.
        assert_eq!(hold.reference(live, false), live, "{label}: no stale dock reference held");
    }

    #[test]
    fn world_camera_keeps_fixed_points_through_dock_toggle_and_fit_to_main() {
        for mode in [LensMode::NoClaim, LensMode::Fixed] {
            for (from, to) in [(DOCKS, NONE), (NONE, DOCKS)] {
                for start_zoom in [0.85, 1.3] {
                    run_world_fit_sequence(mode, from, to, false, None, start_zoom);
                }
            }
        }
        for mode in [LensMode::Claim, LensMode::NoClaim, LensMode::Fixed] {
            for (from, to) in [(DOCKS, NONE), (NONE, DOCKS)] {
                for start_zoom in [0.85, 1.3] {
                    run_world_fit_sequence(mode, from, to, true, None, start_zoom);
                }
            }
        }
    }

    #[test]
    fn world_camera_keeps_fixed_points_through_second_and_late_cmd_b_during_fit() {
        for mode in [LensMode::Claim, LensMode::NoClaim, LensMode::Fixed] {
            for (from, to) in [(DOCKS, NONE), (NONE, DOCKS)] {
                for press in [4, 14] {
                    run_world_fit_sequence(mode, from, to, true, Some(press), 0.85);
                }
            }
        }
        for mode in [LensMode::Claim, LensMode::NoClaim] {
            for (from, to) in [(DOCKS, NONE), (NONE, DOCKS)] {
                for press in [16, 17] {
                    for start_zoom in [0.85, 1.3] {
                        run_world_fit_sequence(mode, from, to, true, Some(press), start_zoom);
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Navigation {
    scale: f32,
    offset: [f32; 2],
    /// Relative scale at which a pan-only excursion left Main View
    /// (`WorkspaceView._departure_zoom`). `None` at rest, after any zoom,
    /// or after choosing Overview / restoring a non-pan-only view.
    departure_scale: Option<f32>,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            scale: 1.,
            offset: [0.; 2],
            departure_scale: None,
        }
    }
}

impl Navigation {
    fn at(scale: f32, offset: [f32; 2], departure_scale: Option<f32>) -> Self {
        if scale == 1. && offset == [0.; 2] {
            Self::default()
        } else {
            Self { scale, offset, departure_scale }
        }
    }

    fn preserving(view: (f32, f32, f32), fit: (f32, f32, f32)) -> Self {
        let (scale, offset) = graffitty_scene_core::main_detent::preserve_view_across_fit(view, fit);
        Self::at(scale, offset, None)
    }

    /// Marks an off-Main navigation as a pan-only excursion at its current
    /// scale, preserving typing-return across Main area refits and restores.
    pub fn as_pan_only(self) -> Self {
        Self::at(self.scale, self.offset, Some(self.scale))
    }

    /// Marks a navigated view as user-chosen (`WorkspaceView._zoomed_by_user`).
    pub fn as_chosen(self) -> Self {
        Self::at(self.scale, self.offset, None)
    }

    /// Off Main by panning alone: `WorkspaceView._departure_zoom` kept.
    pub fn is_pan_only(self) -> bool {
        graffitty_scene_core::main_detent::is_pan_only_excursion(
            self != Self::default(),
            self.scale,
            self.departure_scale,
        )
    }

    /// Applies a pure pan (`WorkspaceView.pan_workspace` / one-finger pan /
    /// focus reveal): leaves Main as pan-only, keeps an existing pan-only
    /// excursion, and never turns a chosen or zoomed view into pan-only.
    pub fn panned(self, framing: FrameMode, scale: f32, offset: [f32; 2]) -> Self {
        let departure = if framing == FrameMode::Main {
            graffitty_scene_core::main_detent::pan_departure(
                self == Self::default(), self.scale, self.departure_scale, scale,
            )
        } else {
            None
        };
        Self::at(scale, offset, departure)
    }

    fn interrupted(self, framing: FrameMode, scale: f32, offset: [f32; 2]) -> Self {
        let keep = framing == FrameMode::Main
            && graffitty_scene_core::main_detent::is_pan_only_excursion(true, scale, self.departure_scale);
        Self::at(scale, offset, keep.then_some(scale))
    }

    pub(super) fn rebased(self, framing: FrameMode, view: (f32, f32, f32), fit: (f32, f32, f32)) -> Self {
        let preserved = Self::preserving(view, fit);
        if framing == FrameMode::Main && self.is_pan_only() { preserved.as_pan_only() } else { preserved }
    }

    /// Applies a zoom+pan transform (`WorkspaceView.zoom_workspace` /
    /// `pinch_workspace`): `factor == 1.0` behaves as a pure pan; any actual
    /// zoom clears `departure_scale` until the view returns to Main.
    pub fn transformed(self, framing: FrameMode, factor: f32, scale: f32, offset: [f32; 2]) -> Self {
        if !graffitty_scene_core::main_detent::changes_zoom(factor) {
            self.panned(framing, scale, offset)
        } else {
            Self::at(scale, offset, None)
        }
    }

    pub fn scale(self) -> f32 {
        self.scale
    }

    pub fn offset(self) -> [f32; 2] {
        self.offset
    }

    pub fn project(self, scale: f32, x: f32, y: f32) -> (f32, f32, f32) {
        graffitty_scene_core::main_detent::compose_view(self.scale, self.offset, (scale, x, y))
    }
}

pub fn zoom_modifier(event: &ScrollEvent) -> bool {
    if cfg!(target_os = "macos") {
        event.modifiers.platform
    } else {
        event.modifiers.control
    }
}

/// Strict wall unprojection for hit testing: returns `None` when `position`
/// falls outside the drawn inset page (for example inside `edge_margin`) or
/// past a tilted/curved wall silhouette.
pub(super) fn wall_hit_position(
    surface: Option<(Bounds<Pixels>, flat_world::Wall)>,
    position: Point<Pixels>,
) -> Option<Point<Pixels>> {
    match surface {
        Some((bounds, wall)) => wall.unproject(bounds, position),
        None => Some(position),
    }
}

/// Continuous wall unprojection for drags, pan deltas, and zoom anchors:
/// extrapolates smoothly past the inset page edge instead of snapping back to
/// raw window coordinates.
pub(super) fn wall_continuous_position(
    surface: Option<(Bounds<Pixels>, flat_world::Wall)>,
    position: Point<Pixels>,
) -> Point<Pixels> {
    surface
        .and_then(|(bounds, wall)| wall.unproject_continuous(bounds, position))
        .unwrap_or(position)
}

/// Projects sheet-space bounds (such as the terminal IME caret) through Flat 3D's
/// wall into window coordinates.
pub(super) fn wall_project_bounds(
    surface: Option<(Bounds<Pixels>, flat_world::Wall)>,
    rect: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let Some((bounds, wall)) = surface else {
        return rect;
    };
    if !wall.warps_pointer() {
        return rect;
    }
    let Some(tl) = wall.project(bounds, rect.origin) else {
        return rect;
    };
    let Some(br) = wall.project(bounds, rect.bottom_right()) else {
        return Bounds::new(tl, rect.size);
    };
    Bounds::new(
        point(tl.x.min(br.x), tl.y.min(br.y)),
        size(
            (br.x - tl.x).abs().max(px(1.)),
            (br.y - tl.y).abs().max(px(1.)),
        ),
    )
}

/// Maps a window-space zoom/pan gesture (`at`, `delta`) into sheet-space anchor
/// (relative to `tab_bar`) and pan delta so zooming pins the displayed content
/// under `at` even with `edge_margin`, lean, or saddle distortion.
pub(super) fn wall_gesture_anchor_and_delta(
    surface: Option<(Bounds<Pixels>, flat_world::Wall)>,
    tab_bar: f32,
    at: Point<Pixels>,
    delta: [f32; 2],
) -> (
    graffitty_scene_core::glam::Vec2,
    graffitty_scene_core::glam::Vec2,
) {
    let anchor = wall_continuous_position(surface, at);
    let sheet_delta = if delta == [0., 0.] {
        graffitty_scene_core::glam::Vec2::ZERO
    } else {
        let next = wall_continuous_position(surface, point(at.x + px(delta[0]), at.y + px(delta[1])));
        graffitty_scene_core::glam::Vec2::new(
            f32::from(next.x - anchor.x),
            f32::from(next.y - anchor.y),
        )
    };
    (
        graffitty_scene_core::glam::Vec2::new(f32::from(anchor.x), f32::from(anchor.y) - tab_bar),
        sheet_delta,
    )
}

/// Maps unobscured window corners into visible sheet bounds, clamped to the
/// drawn inset page so drag clamps match the visible page edges.
pub(super) fn wall_visible_bounds(
    surface: Option<(Bounds<Pixels>, flat_world::Wall)>,
    top_left: Point<Pixels>,
    bottom_right: Point<Pixels>,
) -> (Point<Pixels>, Point<Pixels>) {
    let mut start = wall_continuous_position(surface, top_left);
    let mut end = wall_continuous_position(surface, bottom_right);
    if let Some((bounds, wall)) = surface
        && wall.warps_pointer()
    {
        let (min_x, max_x) = (bounds.left().min(bounds.right()), bounds.left().max(bounds.right()));
        let (min_y, max_y) = (bounds.top().min(bounds.bottom()), bounds.top().max(bounds.bottom()));
        let clamp_pt = |p: Point<Pixels>| {
            point(p.x.clamp(min_x, max_x), p.y.clamp(min_y, max_y))
        };
        start = clamp_pt(start);
        end = clamp_pt(end);
    }
    (start, end)
}

impl Desktop {
    pub(super) fn on_canvas(&self, at: Point<Pixels>, win: &Window) -> bool {
        self.on_canvas_within(at, win, crate::dock::DockLayout::insets)
    }

    /// `on_canvas` between the docks' edges on screen: a zoom over the
    /// workspace between docks still sliding in reaches it, as
    /// `dock_slide::slide_scroll` lets it through.
    pub(super) fn on_shown_canvas(&self, at: Point<Pixels>, win: &Window) -> bool {
        self.on_canvas_within(at, win, crate::dock::DockLayout::on_screen_insets)
    }

    fn on_canvas_within(&self, at: Point<Pixels>, win: &Window, insets: fn(&crate::dock::DockLayout, f32, f32) -> [f32; 4]) -> bool {
        let x = f32::from(at.x);
        let y = f32::from(at.y) - self.tab_bar_height();
        let w = f32::from(win.viewport_size().width);
        let h = f32::from(win.viewport_size().height) - self.chrome_height();
        let [left, right, top, bottom] = insets(&self.docks, w, h);
        x >= left && x < w - right && y >= top && y < h - bottom
    }

    // Keep the landscape selected while projecting only the terminal layer.
    pub(super) fn terminal_world(&self) -> World {
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        let flat = self.flat_terminal.filter(|_| self.preview.is_some());
        #[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
        let flat = None;
        self.world.terminal_layer(flat)
    }

    fn active_flat_surface(&self) -> Option<(Bounds<Pixels>, flat_world::Wall)> {
        self.terminal_world()
            .has_3d_wall()
            .then(|| self.flat_surface.get())
            .flatten()
    }

    /// Strict wall unprojection for hit testing (`None` inside `edge_margin` or
    /// outside a leaning/curved sheet).
    pub(super) fn unproject_wall_hit(&self, position: Point<Pixels>) -> Option<Point<Pixels>> {
        wall_hit_position(self.active_flat_surface(), position)
    }

    /// Maps a window pointer position through Flat 3D's leaning/curved/inset
    /// wall back into sheet window coordinates (`TerminalWorld._window_to_terminal`).
    /// Continues smoothly past the sheet border for drags and pan deltas.
    pub(super) fn unproject_wall(&self, position: Point<Pixels>) -> Point<Pixels> {
        wall_continuous_position(self.active_flat_surface(), position)
    }

    /// Projects sheet-space bounds (such as the terminal IME caret) into window
    /// coordinates through the active Flat 3D wall.
    pub(super) fn project_wall_bounds(&self, rect: Bounds<Pixels>) -> Bounds<Pixels> {
        wall_project_bounds(self.active_flat_surface(), rect)
    }

    pub(super) fn canvas_area(&self) -> Option<[f32; 4]> {
        if let Some(tab) = self.tab {
            return self.tab_area(tab);
        }
        self.empty_slot?;
        Some(self.main_size.area()
            .filter(|r| r[2] >= 1. && r[3] >= 1.)
            .unwrap_or(graffitty_workspace_core::tiling::AREA))
    }

    fn sheet_to_canvas_point(&self, position: Point<Pixels>, window: &Window) -> Option<[f32; 2]> {
        let area = self.canvas_area()?;
        let (scale, x, y) = self.sheet_projection(window, area);
        Some([
            area[0] + (f32::from(position.x) - x) / scale,
            area[1] + (f32::from(position.y) - self.tab_bar_height() - y) / scale,
        ])
    }

    pub(super) fn canvas_point_hit(
        &self,
        position: Point<Pixels>,
        window: &Window,
    ) -> Option<[f32; 2]> {
        let position = self.unproject_wall_hit(position)?;
        self.sheet_to_canvas_point(position, window)
    }

    pub(super) fn canvas_point(
        &self,
        position: Point<Pixels>,
        window: &Window,
    ) -> Option<[f32; 2]> {
        let position = self.unproject_wall(position);
        self.sheet_to_canvas_point(position, window)
    }

    /// Visible sheet corners in canvas units, bounded by docks and Flat 3D's
    /// inset page edges.
    pub(super) fn visible_canvas_bounds(
        &self,
        window: &Window,
        bottom_reserve: f32,
    ) -> Option<([f32; 2], [f32; 2])> {
        let view = window.viewport_size();
        let [left, right, top, bottom] = self
            .docks
            .insets(view.width.into(), f32::from(view.height) - self.chrome_height());
        let (start, end) = wall_visible_bounds(
            self.active_flat_surface(),
            point(px(left), px(top + self.tab_bar_height())),
            point(view.width - px(right), view.height - px(bottom + bottom_reserve)),
        );
        self.sheet_to_canvas_point(start, window)
            .zip(self.sheet_to_canvas_point(end, window))
    }

    /// The panes above the rest, bottom to top. With nothing moving, expanded
    /// or typed in, that is the focused pane, so all its edges can be
    /// reached.
    pub(super) fn raised_panes(&self) -> Vec<u64> {
        match self.geometry.as_ref().and_then(pane_drag::Drag::moving_pane) {
            Some(id) => vec![id],
            None if self.expansion.raised().is_some() => self.expansion.sheets(),
            None => self.typing_pane.raised().or(self.pane).into_iter().collect(),
        }
    }

    pub(super) fn displayed_pane_order(&self) -> impl DoubleEndedIterator<Item = SessionId> + '_ {
        let raised = self.raised_panes();
        pane_layers(&self.subscribed, raised, self.carried_panes())
    }

    /// Panes shown here before they belong here: a drag's connected group,
    /// or one arriving from another session. The held pane comes last.
    pub(super) fn carried_panes(&self) -> Vec<u64> {
        let mut carried = self.geometry.as_ref().map_or_else(Vec::new, |drag| drag.carried_panes(self.tab));
        if carried.is_empty() { carried.extend(self.arriving.as_ref().map(|arrival| arrival.pane)); }
        carried.retain(|id| !self.subscribed.contains(&SessionId(*id)));
        carried
    }

    pub(super) fn pane_at(&self, position: Point<Pixels>, window: &Window, cx: &App) -> Option<String> {
        let [x, y] = self.canvas_point_hit(position, window)?;
        let tab = self.tab?;
        let area = self.tab_area(tab)?;
        let carried_out = pane_drag::window_drop::is_carried_out(window, cx);
        let visible = |key: &String| !carried_out.as_ref().is_some_and(|keys| keys.contains(key));
        if self.pane_scene.tab == self.tab && self.pane_scene.area == area && carried_out.is_none() {
            return self.pane_scene.frame.stack().pick(graffitty_scene_core::glam::Vec2::new(x, y))
                .map(|&id| pane_id::address(id));
        }
        self.displayed_pane_order().rev().find_map(|SessionId(id)| {
            let key = pane_id::address(id);
            if !visible(&key) || self.covered_tile(&key) { return None; }
            let rest = *self.pane_rects.get(&key)?;
            let shown = self.displayed_pane_rect(&key, rest, area);
            let layer = pane_layer(key, 0, rest, shown)?;
            layer.contains(graffitty_scene_core::glam::Vec2::new(x, y)).then_some(layer.key)
        })
    }

    fn interrupt_fit(&mut self, win: &Window) {
        if self.fit_motion.is_some()
            && let Some(tab) = self.tab
            && let Some(area) = self.tab_area(tab)
        {
            let previous = self.navigation;
            // The typing camera becomes navigation as a pan takes it over
            // (Flat 3D: the displayed frame matched at the window midpoint),
            // instead of a reset under the view it shaped.
            let (scale, x, y) = self.take_over_adaptive_navigation(win);
            let typed = graffitty_scene_core::main_detent::compose_view(
                scale,
                [x, y],
                self.fit_projection(win, area, self.framing),
            );
            // The view on screen, as `base_projection` measures it.
            let view = self.glide.as_ref().and_then(|glide| glide.shown(area)).unwrap_or_else(|| {
                self.fit_motion.as_ref().map_or(typed, |motion| motion.project(typed, self.view_centre(win)))
            });
            self.cancel_strip_motion();
            self.fit_motion = None;
            self.navigation = Navigation::default();
            let base = self.base_projection(win, area);
            let scale = view.0 / base.0;
            let offset = [view.1 - base.1 * scale, view.2 - base.2 * scale];
            self.navigation = previous.interrupted(self.framing, scale, offset);
        }
    }

    /// The window's visible workspace (clear of docks), in canvas units
    /// under `projection`.
    pub(super) fn visible_canvas(&self, win: &Window, area: [f32; 4], (scale, x, y): (f32, f32, f32)) -> [f32; 4] {
        let w = f32::from(win.viewport_size().width);
        let h = f32::from(win.viewport_size().height) - self.chrome_height();
        let [left, right, top, bottom] = self.docks.insets(w, h);
        [
            area[0] + (left - x) / scale,
            area[1] + (top - y) / scale,
            (w - left - right).max(1.) / scale,
            (h - top - bottom).max(1.) / scale,
        ]
    }

    /// A terminal's cursor cell on the canvas.
    fn cursor_canvas(&self, id: u64, rect: [f32; 4]) -> Option<[f32; 4]> {
        let cursor = self.frames.get(&id)?.cursor.as_slice();
        let (&col, &row) = (cursor.first()?, cursor.get(1)?);
        let cell = self.cell(id);
        let insets = self.metadata.get(&id)?["content_insets"].as_array();
        let inset = |i: usize, default: f64| insets.and_then(|a| a.get(i)).and_then(Value::as_f64).unwrap_or(default) as f32;
        Some([rect[0] + inset(0, 12.) + col as f32 * cell[0], rect[1] + inset(1, 38.) + row as f32 * cell[1], cell[0], cell[1]])
    }

    /// `WorkspaceView.reveal_navigation_target`: after keyboard navigation,
    /// return to Main for a pane inside it when the zoom is near Main's.
    /// Otherwise pan only as needed to reveal the pane and cursor.
    /// Cross-session agent arrivals snap without `FitMotion` so the arrival
    /// flight captures the target already framed.
    pub(super) fn reveal_navigation_target(&mut self, id: u64, win: &Window) {
        let instant = self.view_state.take_instant_reveal(
            self.connection_generation,
            &self.workspace,
            self.tab,
            id,
        );
        self.reveal_navigation_target_with(id, win, instant, false);
    }

    pub(super) fn reveal_navigation_target_with(&mut self, id: u64, win: &Window, instant: bool, keep_adaptive: bool) {
        let key = pane_id::address(id);
        let (Some(rect), Some(area)) = (
            self.pane_rects.get(&key).copied(),
            self.tab.and_then(|t| self.tab_area(t)),
        ) else {
            return;
        };
        // Apply any pending saved view for this tab first so the reveal frames
        // relative to it and the later `restore_saved_view` pass cannot wipe
        // out the revealed camera.
        self.restore_saved_view(win);
        let main = self.fit_projection(win, area, FrameMode::Main);
        // The user's deliberate view, without typing magnification.
        let stable = self.base_projection(win, area);
        let shown = self.sheet_projection(win, area);
        let cursor = self.cursor_canvas(id, rect);
        let shown_viewport = self.visible_canvas(win, area, shown);
        let stable_viewport = self.visible_canvas(win, area, stable);
        match plan_reveal(
            self.framing,
            self.navigation,
            area,
            rect,
            cursor,
            main,
            stable,
            shown,
            shown_viewport,
            stable_viewport,
            instant,
        ) {
            RevealPlan::Keep => {}
            RevealPlan::CancelMotion => {
                // Cancel any prior reveal toward another pane so focus changes
                // never keep sliding toward the old target (WorkspaceView.reveal_navigation_target).
                self.cancel_strip_motion();
                self.fit_motion = None;
                self.record_resize_anchor(win);
            }
            RevealPlan::ReturnToMain { animate_from } => {
                if !keep_adaptive { self.adaptive = Default::default(); }
                self.framing = FrameMode::Main;
                self.navigation = Navigation::default();
                self.main_size.release_layout();
                match animate_from {
                    Some(start) => self.fit_motion = Some(FitMotion::new(start)),
                    None => {
                        self.cancel_strip_motion();
                        self.fit_motion = None;
                    }
                }
                self.record_resize_anchor(win);
            }
            RevealPlan::Pan { navigation, animate_from } => {
                self.wheel.cancel();
                if !keep_adaptive { self.adaptive = Default::default(); }
                self.navigation = navigation;
                match animate_from {
                    Some(start) => self.fit_motion = Some(FitMotion::new(start)),
                    None => {
                        self.cancel_strip_motion();
                        self.fit_motion = None;
                    }
                }
                self.record_resize_anchor(win);
            }
        }
    }

    /// Refreshes `resize_anchor` for the current tab's live camera without
    /// rebasing navigation (used after `restore_saved_view` or
    /// `reveal_navigation_target` intentionally supersedes the prior view).
    pub(super) fn record_resize_anchor(&mut self, win: &Window) {
        let Some((tab, area)) = self.tab.and_then(|t| Some((t, self.tab_area(t)?))) else {
            self.resize_anchor = None;
            return;
        };
        let viewport = win.viewport_size();
        let size = [f32::from(viewport.width), f32::from(viewport.height) - self.chrome_height()];
        let top = self.tab_bar_height();
        let insets = self.docks.insets(size[0], size[1]);
        self.resize_anchor = Some((size, top, tab, area, self.base_projection(win, area), insets));
    }

    /// WorkspaceView._return_to_main_for_typing: typing in a pane inside
    /// Main after an excursion that only panned (Main's zoom kept) glides back
    /// to Main View. A zoom or fit since then makes the view a chosen one.
    pub(super) fn return_to_main_for_typing(&mut self) {
        let pan_only = self.framing == FrameMode::Main && self.navigation.is_pan_only();
        let nav_busy = self.fit_motion.is_some()
            || self.pan.is_some()
            || self.geometry.is_some()
            || self.wheel.active();
        let (Some(id), Some(area)) = (self.pane, self.tab.and_then(|t| self.tab_area(t))) else {
            return;
        };
        let Some(&pane_rect) = self.pane_rects.get(&pane_id::address(id)) else {
            return;
        };
        if !graffitty_scene_core::main_detent::should_return_to_main_on_typing(
            pan_only,
            nav_busy,
            area,
            pane_rect,
        ) {
            return;
        }
        self.magnet.release();
        self.navigation = Navigation::default();
        self.main_size.release_layout();
        self.fit_requested = true;
        self.main_size.request_claim(self.tab);
    }

    /// Away from Main View a window resize keeps the camera: the canvas
    /// point at the view's centre and the zoom stay. Main View refits. Call
    /// before anything projects the sheet.
    pub(super) fn anchor_navigation_on_resize(&mut self, win: &Window) {
        // Restore any pending saved view before anchoring and `sync_main_size`,
        // so the first frame's anchor and Main-View gate both see the restored camera.
        self.restore_saved_view(win);
        self.anchor_navigation(win, true);
    }

    fn anchor_navigation(&mut self, win: &Window, release_pin: bool) {
        let viewport = win.viewport_size();
        let size = [f32::from(viewport.width), f32::from(viewport.height) - self.chrome_height()];
        let top = self.tab_bar_height();
        let insets = self.docks.insets(size[0], size[1]);
        let previous = self.resize_anchor.take();
        let Some((tab, area)) = self.tab.and_then(|t| Some((t, self.tab_area(t)?))) else {
            if release_pin {
                self.main_size.clear_drag_pin();
            }
            return;
        };
        // keep_screen_position: saved views leave the keyboard's shift out.
        accumulate_mobile_inset_shift(&mut self.inset_shift, previous, self.touch.enabled, size, top);
        // Any dock change (Cmd+B / mobile Hide/Show Side Panels, sidebar fold,
        // panel toggle, drag resize, or keyboard band collapse) changes the fit
        // projection without moving the viewport. Away from Main View, or in
        // it while a pane drag holds the workspace through Cmd+B, preserve
        // the exact displayed screen position, zoom, and pan.
        let main = self.frames_main();
        let pinned = self.main_size.drag_pin_matches(tab, self.framing, self.navigation);
        // A drag released before this frame still left the slide without the workspace.
        let held = self.geometry.is_some() || self.docks.slide.as_ref().is_some_and(|slide| !slide.moves_workspace());
        if let Some((old, old_top, old_tab, old_area, view, old_insets)) = previous
            && old_tab == tab
            && (!main || drag_keeps_view(held, old_insets, insets))
            && self.fit_motion.is_none()
            // A fit asked for this frame (Fit to Main View with Cmd+B)
            // animates from the painted view instead (`begin_requested_fit`).
            && !self.fit_requested
        {
            let fit = self.fit_projection_with_insets(win, area, self.framing, insets);
            if let Some(rebased) = rebase_navigation_for_frame(
                self.framing,
                self.navigation,
                self.touch.enabled,
                old,
                size,
                old_top,
                top,
                old_area,
                area,
                view,
                old_insets,
                insets,
                fit,
            ) {
                if old_insets != insets {
                    self.magnet.release();
                    self.adaptive.hold_docks(tab, view, old_insets);
                    self.main_size.hold_layout(true, old_insets, Some(tab));
                }
                // Main View kept for a held drag is a temporary pan-only pin:
                // once the press/drag ends without user navigation, Main View
                // glides back to the new dock reservation.
                self.navigation = if main || pinned { rebased.as_pan_only() } else { rebased };
                if main || pinned {
                    self.main_size.pin_drag_view(tab, self.navigation);
                }
                self.rebase_adaptive_navigation(win);
            }
        }
        if release_pin {
            self.release_drag_pin();
        }
        self.resize_anchor = Some((size, top, tab, area, self.base_projection(win, area), insets));
    }

    fn release_drag_pin(&mut self) {
        let drag_active = self.geometry.is_some() || self.pending_drop.is_some() || self.arriving.is_some();
        let nav_busy = self.fit_motion.is_some()
            || self.fit_requested
            || self.pan.is_some()
            || self.wheel.active();
        if self.main_size.take_drag_pin_action(
            self.tab,
            self.framing,
            self.navigation,
            drag_active,
            nav_busy,
        ) == DragPinAction::ReturnToMain
        {
            self.magnet.release();
            self.navigation = Navigation::default();
            self.main_size.release_layout();
            self.fit_requested = true;
            self.main_size.request_claim(self.tab);
        }
    }

    /// `anchor_navigation_on_resize` again once this frame's Main area is
    /// settled, if `sync_main_size` changed it (`area_moved_since_anchor`):
    /// a navigated view keeps its place on screen in this very frame, and the
    /// next frame compares with the area this one draws. Size, sheet top and
    /// docks are as the frame began, so only the area can rebase.
    pub(super) fn settle_resize_anchor(&mut self, win: &Window) {
        let area = self.tab.and_then(|tab| self.tab_area(tab));
        if area_moved_since_anchor(self.resize_anchor, self.tab, area) {
            self.anchor_navigation_on_resize(win);
        }
    }

    /// The sheet projection of deliberate navigation, a running fit's sample
    /// included, without typing zoom (`adaptive`) or camera glide (`glide`):
    /// `_status_navigation_transform()`.
    pub(super) fn deliberate_projection(&self, win: &Window, area: [f32; 4]) -> (f32, f32, f32) {
        let base = self.base_projection(win, area);
        self.fit_motion
            .as_ref()
            .map_or(base, |motion| motion.project(base, self.view_centre(win)))
    }

    /// The sheet scale of deliberate navigation, a running fit's sample
    /// included, without the typing camera: `navigation_zoom`.
    pub(super) fn deliberate_scale(&self, win: &Window, area: [f32; 4]) -> f32 {
        let base = self.base_projection(win, area);
        // A fit's zoom does not depend on the centre it pivots about.
        self.fit_motion.as_ref().map_or(base.0, |motion| motion.project(base, [0., 0.]).0)
    }

    /// The pane camera the 3D world follows (`world_follow`): deliberate
    /// zoom, pan, Overview and a tab switch's glide. Typing, a pane's fit
    /// (Cmd+Enter) and dock refits move the panes only.
    ///
    /// `held`: the dock insets at the last rest. While navigated the world's
    /// reference keeps them, so Cmd+B (which keeps the view on screen) leaves
    /// the world where it was. At rest both views share the live fit.
    pub(super) fn world_views(&self, win: &Window, hold: &mut WorldHold) -> Option<WorldViews> {
        let area = self.tab.and_then(|tab| self.tab_area(tab))?;
        let viewport = win.viewport_size();
        let w = f32::from(viewport.width).max(1.);
        let h = (f32::from(viewport.height) - self.chrome_height()).max(1.);
        let live = self.dock_view_insets(w, h);
        // A tab glide's own progress; its shown view also carries the typing
        // zoom, which the world never takes.
        let glide = self.glide.as_ref().and_then(|glide| glide.progress(area));
        let overview = self.framing == FrameMode::Overview;
        let resting = glide.is_none() && !overview && self.navigation == Navigation::default();
        let rest = self.fit_projection_with_insets(win, area, FrameMode::Main, hold.reference(live, resting));
        let mode = if overview { FrameMode::Overview } else { FrameMode::Main };
        let based = hold.based_insets(self.navigation, live, resting);
        let (scale, x, y) = self.fit_projection_with_insets(win, area, mode, based);
        let shown = self.navigation.project(scale, x, y);
        let fit = glide.or_else(|| self.fit_motion.as_ref().map(|m| (m.began(), m.weight())));
        Some(WorldViews { rest, shown, fit, origin: [0., self.tab_bar_height()] })
    }

    pub(super) fn anchor_drag_view(&mut self, win: &Window, area: [f32; 4]) {
        let pinned = self
            .tab
            .is_some_and(|tab| self.main_size.drag_pin_matches(tab, self.framing, self.navigation));
        let view = self.sheet_projection(win, area);
        self.keep_view(win, area, view);
        if pinned
            && let Some(tab) = self.tab
        {
            self.main_size.pin_drag_view(tab, self.navigation);
        }
    }

    /// A new tile shrinks the others, but the view stays where the user left
    /// it. Only a view fitted to a pane would follow that pane's new size, so
    /// it becomes a plain view of the same place. Call it before the new
    /// layout is adopted; [`Self::apply_split_view`] finishes next frame.
    pub(super) fn keep_view_through_split(&mut self, tab: u64) {
        if self.frames_main() {
            // Typing just before the split would zoom out to its narrower pane.
            self.adaptive = Default::default();
        }
        if !matches!(self.framing, FrameMode::Pane(_) | FrameMode::PaneOverview(_)) {
            return;
        }
        if self.frames_main() {
            self.framing = FrameMode::Main;
            return;
        }
        self.split_view = self.resize_anchor.filter(|anchor| anchor.2 == tab).map(|anchor| (tab, anchor.4));
    }

    pub(super) fn apply_split_view(&mut self, win: &Window) {
        if win.window_handle() != self.host_window { return; }
        let Some((tab, view)) = self.split_view.take().filter(|(tab, _)| self.tab == Some(*tab)) else { return };
        if let Some(area) = self.tab_area(tab) {
            self.keep_view(win, area, view);
        }
    }

    /// Main framing navigated to show `view` exactly.
    pub(super) fn keep_view(&mut self, win: &Window, area: [f32; 4], view: (f32, f32, f32)) {
        self.keep_base_view(win, area, view);
        self.adaptive = Default::default();
    }

    /// Rebase the deliberate view underneath the moving camera.
    pub(super) fn keep_base_view(&mut self, win: &Window, area: [f32; 4], view: (f32, f32, f32)) {
        self.take_over_dock_slide(win);
        let pan_only = self.framing == FrameMode::Main && self.navigation.is_pan_only();
        self.cancel_strip_motion();
        self.fit_motion = None;
        self.framing = FrameMode::Main;
        let base = self.fit_projection(win, area, FrameMode::Main);
        let kept = Navigation::preserving(view, base);
        self.navigation = if pan_only { kept.as_pan_only() } else { kept };
    }

    /// Transfer the displayed adaptive view into `(scale, offset_x, offset_y)`
    /// for manual navigation and freeze adaptive projection until typing resumes
    /// (`WorkspaceView._take_over_adaptive_navigation`).
    fn take_over_adaptive_navigation(&mut self, win: &Window) -> (f32, f32, f32) {
        let nav = self.navigation;
        let adopted = if self.terminal_world().has_3d_wall() {
            let vp = win.viewport_size();
            let size = graffitty_scene_core::glam::Vec2::new(
                f32::from(vp.width),
                (f32::from(vp.height) - self.chrome_height()).max(1.),
            )
            .max(graffitty_scene_core::glam::Vec2::ONE);
            let dock_shift = graffitty_scene_core::glam::Vec2::ZERO;
            self.adaptive
                .takeover_navigation(size, dock_shift)
                .map(|(scale, offset)| (scale, offset.x, offset.y))
        } else {
            None
        }
        .unwrap_or_else(|| self.adaptive.project(nav.scale, nav.offset[0], nav.offset[1]));
        self.adaptive.take_over_navigation();
        adopted
    }

    /// A dock change (Cmd+B) rebases a navigated view on its next frame
    /// (`anchor_navigation_on_resize`), from the view the anchor holds then.
    /// Input before that frame (a trackpad step right after Cmd+B, or the
    /// wheel's step in the frame that draws it) builds on that rebase, made
    /// now: otherwise the frame's rebase replaces what the input did. A
    /// press (`start_geometry`) or a fit (`animate_pane_fit`) reads the view
    /// on screen from it too.
    pub(super) fn rebase_dock_change(&mut self, win: &Window) {
        let viewport = win.viewport_size();
        let size = [f32::from(viewport.width), f32::from(viewport.height) - self.chrome_height()];
        let top = self.tab_bar_height();
        let insets = self.docks.insets(size[0], size[1]);
        if self.resize_anchor.is_some_and(|anchor| needs_input_rebase(anchor, size, top, insets)) {
            self.anchor_navigation(win, false);
        }
    }

    pub(super) fn pan_by(&mut self, delta: Point<Pixels>, win: &Window) {
        if delta == Point::default() {
            return;
        }
        self.rebase_dock_change(win);
        self.wheel.cancel();
        // The one-finger pan leaves the Main View detent.
        self.magnet.release();
        self.take_over_dock_slide(win);
        self.interrupt_fit(win);
        let (scale, x, y) = self.take_over_adaptive_navigation(win);
        self.navigation = self.navigation.panned(
            self.framing,
            scale,
            [x + f32::from(delta.x), y + f32::from(delta.y)],
        );
    }

    /// WorkspaceView.pan_workspace: a right, middle or margin drag pans
    /// through the Main View detent, as pinch and wheel do.
    pub(super) fn drag_pan(&mut self, delta: Point<Pixels>, win: &Window, cx: &App) {
        if delta == Point::default() || self.canvas_area().is_none() {
            return;
        }
        self.rebase_dock_change(win);
        self.wheel.cancel();
        self.take_over_dock_slide(win);
        self.interrupt_fit(win);
        let held = self.begin_magnetic_navigation(win, cx);
        let (scale, x, y) = self.take_over_adaptive_navigation(win);
        self.navigation = self.navigation.panned(
            self.framing,
            scale,
            [x + f32::from(delta.x), y + f32::from(delta.y)],
        );
        self.magnetize_navigation(held, win, cx);
    }

    /// WorkspaceView._input: Escape ends a navigation press or drag where it
    /// is and is consumed.
    pub(super) fn cancel_navigation_drag(&mut self) -> bool {
        self.pan.take().is_some() | self.right_press.take().is_some()
    }

    /// WorkspaceView._terminal_owns_modified_wheel: a Cmd/Ctrl wheel notch
    /// over a terminal's body goes to the terminal when a mouse binding has
    /// exactly that wheel button and those modifiers.
    pub(super) fn terminal_owns_modified_wheel(&self, event: &ScrollEvent, win: &Window, cx: &App) -> bool {
        // Only a mouse wheel (a notch), never a trackpad scroll.
        let (_, notches) = scroll_zoom(event);
        if notches == 0. {
            return false;
        }
        let Some(key) = self.pane_at(event.position, win, cx) else { return false };
        if !pane_id::parse(&key).is_some_and(|id| id < pane_id::CHROMIUM_BASE && self.mirrors.contains_key(&id)) {
            return false;
        }
        let (Some([_, y]), Some(rect)) = (self.canvas_point_hit(event.position, win), self.pane_rects.get(&key)) else { return false };
        if y < rect[1] + super::pane_header::HEIGHT {
            return false;
        }
        let button = if notches > 0. { 4 } else { 5 };
        let mask = super::pointer::modifier_mask(event.modifiers);
        self.mouse_bindings.iter().any(|b| b.button == button && b.modifiers == mask)
    }

    // The switch camera owns the projection until it lands. A gesture
    // applied to the destination now would move a point outside the fingers.
    pub(super) fn switching_camera(&self) -> bool {
        self.glide.is_some() || self.departure.is_some() || self.session_flight.is_some()
    }

    pub(super) fn canvas_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Zooms a held dock-slide frame kept in this window and has not yet
        // replayed apply first, at once: this zoom lands after them, on time
        // (`dock_slide::HeldZooms`). The same trackpad gesture going on
        // queues behind them instead, at their pace. With none kept, as before.
        if zoom_modifier(event) {
            if self.switching_camera() || self.follow_held_zooms(event, window) {
                cx.stop_propagation();
                return;
            }
            self.flush_held_zooms(window, cx);
        }
        self.scroll_canvas(event, window, cx);
    }

    /// `canvas_scroll`, now.
    pub(super) fn scroll_canvas(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.on_shown_canvas(event.position, window)
            || self.geometry.is_some()
            || self.graph.drag.is_some()
        {
            return;
        }
        if zoom_modifier(event) {
            if self.terminal_owns_modified_wheel(event, window, cx) {
                return;
            }
            if self.switching_camera() {
                cx.stop_propagation();
                return;
            }
            match scroll_zoom(event) {
                (_, notches) if notches != 0. => self.wheel_zoom(notches, event.position, window, cx),
                (factor, _) => {
                    // Direct gestures take over from a wheel zoom still easing out.
                    self.wheel.cancel();
                    self.zoom_workspace(factor, event.position, window, cx);
                }
            }
        } else {
            // WorkspaceView._gui_input: a plain wheel or two-finger scroll
            // never moves the workspace; panes and their contents get it.
            return;
        }
        cx.stop_propagation();
    }

    fn wheel_zoom(&mut self, notches: f32, at: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        // The zoom shown now, which this notch scales, and Main View's at
        // rest: a dock slide's motion stops once the zoom takes over.
        let land = self.canvas_area().map(|area| {
            (self.sheet_projection(win, area).0, self.resting_fit_projection(win, area, FrameMode::Main).0)
        });
        let step = self.wheel.add_toward(notches, at, std::time::Instant::now(), land);
        // zoom_workspace notifies; render keeps requesting frames while it eases.
        self.zoom_workspace(step.exp(), at, win, cx);
    }

    /// Spends the pending wheel zoom for this frame; true while some remains.
    pub(super) fn advance_wheel_zoom(&mut self, win: &Window, cx: &mut Context<Self>) -> bool {
        if !self.wheel.active() {
            return false;
        }
        if self.switching_camera() || self.geometry.is_some() || self.graph.drag.is_some() || self.canvas_area().is_none() {
            self.wheel.cancel();
            return false;
        }
        let at = self.wheel.at();
        let step = self.wheel.advance(std::time::Instant::now());
        if step != 0. {
            self.zoom_workspace(step.exp(), at, win, cx);
        }
        self.wheel.active()
    }

    pub(super) fn zoom_workspace(
        &mut self,
        factor: f32,
        at: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        self.transform_workspace(factor, at, [0., 0.], win, cx);
    }

    pub(super) fn transform_workspace(
        &mut self,
        factor: f32,
        at: Point<Pixels>,
        delta: [f32; 2],
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        self.transform_workspace_from(factor, at, delta, at, win, cx);
    }
}

/// Modal dialogs, popups, and in-window overlays that occlude the workspace
/// and therefore block trackpad pinch zoom/pan gestures delivered outside GPUI's
/// element hit-testing tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WorkspaceGestureOverlays {
    palette: bool,
    sidebar: bool,
    editor: bool,
    tab_menu: bool,
    close: bool,
    checkpoint: bool,
    clipboard_consent: bool,
    text_dialog: bool,
    mod_overlay: bool,
    dictation_key_dialog: bool,
    inline_history: bool,
    graph_menu: bool,
    popup_menu: bool,
    empty_session_failed: bool,
}

impl WorkspaceGestureOverlays {
    fn blocks_workspace_gesture(self) -> bool {
        self.palette
            || self.sidebar
            || self.editor
            || self.tab_menu
            || self.close
            || self.checkpoint
            || self.clipboard_consent
            || self.text_dialog
            || self.mod_overlay
            || self.dictation_key_dialog
            || self.inline_history
            || self.graph_menu
            || self.popup_menu
            || self.empty_session_failed
    }
}

impl Desktop {
    /// Whether an in-window modal dialog, popup menu, or full-window overlay
    /// blocks workspace pinch/pan gestures.
    pub(super) fn blocks_workspace_gesture(&self) -> bool {
        WorkspaceGestureOverlays {
            palette: self.palette.open,
            sidebar: self.sidebar,
            editor: self.editor.is_some(),
            tab_menu: self.tab_menu.open,
            close: self.pending_close.is_some() || self.close_state.failure.is_some(),
            checkpoint: self.checkpoint_embedded(),
            clipboard_consent: self.osc_clipboard.consent.is_some(),
            text_dialog: self.messages.dialog.is_some(),
            mod_overlay: self.has_modal_mod_overlay() || self.mod_popup_over(Bounds::default()),
            dictation_key_dialog: self.dictation.key_form_open(),
            inline_history: self.history_open() && !self.queue_windowed(),
            graph_menu: self.graph.wire_menu.is_some()
                || self.graph.reroute_menu.is_some()
                || self.graph.port_choice.is_some(),
            popup_menu: self.touch.menu.is_some()
                || self.title_context.is_some()
                || self.empty_context.is_some()
                || self.link_menu.is_some()
                || self.menu_items().is_some()
                || self
                    .browser_toolbar_menu
                    .is_some_and(|(pane, _)| self.metadata.contains_key(&pane)),
            empty_session_failed: self.empty_session.is_failed(),
        }
        .blocks_workspace_gesture()
    }
}

impl Desktop {
    /// `began` is where the gesture started. It alone decides whether the gesture
    /// acts on the workspace: the pinch-pan center moves with the fingers and may
    /// leave the window without ending the pan.
    pub(super) fn transform_workspace_from(
        &mut self,
        factor: f32,
        at: Point<Pixels>,
        delta: [f32; 2],
        began: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        // The workspace stays still behind the checkpoint dialog.
        if self.checkpoint_embedded() {
            self.pinch_checkpoint_preview(factor, at, delta, began, cx);
            return;
        }
        if self.switching_camera()
            || !factor.is_finite()
            || factor <= 0.
            || (factor == 1. && delta == [0., 0.])
            || self.geometry.is_some()
            || self.graph.drag.is_some()
            || self.blocks_workspace_gesture()
            || self.canvas_area().is_none()
        {
            return;
        }
        if !self.on_shown_canvas(began, win) {
            return;
        }
        let (anchor, sheet_delta) = wall_gesture_anchor_and_delta(
            self.active_flat_surface(),
            self.tab_bar_height(),
            at,
            delta,
        );

        self.rebase_dock_change(win);
        self.take_over_dock_slide(win);
        self.interrupt_fit(win);
        let held = self.begin_magnetic_navigation(win, cx);
        let (old, ox, oy) = self.take_over_adaptive_navigation(win);
        let (scale, offset) = graffitty_scene_core::main_detent::zoom_offset_about(
            old,
            graffitty_scene_core::glam::Vec2::new(ox, oy),
            factor,
            anchor,
            sheet_delta,
        );
        self.navigation = self
            .navigation
            .transformed(self.framing, factor, scale, [offset.x, offset.y]);
        // A wheel zoom snaps on its landing step only.
        if !self.wheel.active() {
            self.magnetize_navigation(held, win, cx);
        } else {
            self.magnet.release();
        }
        cx.notify();
    }

    /// WorkspaceView._begin_magnetic_navigation: a gesture continuing behind
    /// the detent resumes from the view it made. Returns whether it was held.
    /// The detent kept that view from the corner of the area its snap lands
    /// on (`detent_centers`), drawn yet or not: it resumes over the area shown.
    fn begin_magnetic_navigation(&mut self, win: &Window, cx: &App) -> bool {
        let Some((raw_center, raw_zoom)) = self.magnet.begin(std::time::Instant::now()) else {
            return false;
        };
        if let Some(tab) = self.tab
            && let Some(area) = self.tab_area(tab)
        {
            let size = win.viewport_size();
            let viewport = graffitty_scene_core::glam::Vec2::new(
                f32::from(size.width),
                f32::from(size.height) - self.chrome_height(),
            );
            let landing = self.detent_landing_area(win, tab, area, cx);
            let (scale, offset) = graffitty_scene_core::main_detent::center_to_view(
                raw_center,
                raw_zoom,
                graffitty_scene_core::glam::Vec2::new(landing[0], landing[1]),
                viewport,
            );
            let main_zoom = self.fit_projection(win, landing, FrameMode::Main).0;
            self.keep_view(win, area, (scale, offset.x, offset.y));
            // The detent was showing Main; an excursion that kept Main's zoom
            // stays pan-only, whereas one that zoomed behind the detent is chosen.
            self.navigation = if graffitty_scene_core::main_detent::is_pan_only_excursion(
                true,
                raw_zoom,
                Some(main_zoom),
            ) {
                self.navigation.as_pan_only()
            } else {
                self.navigation.as_chosen()
            };
        }
        true
    }

    /// WorkspaceView._magnetize_navigation: near Main View, show it exactly.
    /// The detent compares with the Main View the snap lands on
    /// (`detent_area`), so a snap never moves the view beyond its band.
    fn magnetize_navigation(&mut self, _held: bool, win: &Window, cx: &App) {
        let Some(tab) = self.tab else { return };
        let Some(area) = self.tab_area(tab) else { return };
        let size = win.viewport_size();
        let viewport = graffitty_scene_core::glam::Vec2::new(
            f32::from(size.width),
            f32::from(size.height) - self.chrome_height(),
        );
        let view = self.base_projection(win, area);
        let landing = self.detent_landing_area(win, tab, area, cx);
        let main = self.fit_projection(win, landing, FrameMode::Main);
        let (view_center, main_center) = detent_centers(view, main, landing, viewport);
        if !self.magnet.evaluate(view_center, view.0, main_center, main.0, viewport) {
            return;
        }
        self.fit_motion = None;
        self.adaptive = Default::default();
        self.framing = FrameMode::Main;
        self.navigation = Navigation::default();
        self.main_size.release_layout();
    }

    /// The Main area the frame after a detent snap draws. Where this window
    /// drives Main View, `sync_main_size` then lays out its current docks'
    /// area, released from a navigated Cmd+B's dock hold; otherwise the
    /// area shown stays.
    fn detent_landing_area(&self, win: &Window, tab: u64, area: [f32; 4], cx: &App) -> [f32; 4] {
        let viewport = win.viewport_size();
        let tab_bar = self.tab_bar_height();
        let key_strip = self.key_strip_reserve();
        let height = f32::from(viewport.height) - tab_bar - key_strip;
        let current = self.docks.insets(f32::from(viewport.width), height);
        // Main View is not navigated: the dock hold no longer applies.
        let insets = self.main_size.peek_layout_insets(current, false, self.tab);
        let driven = DockFrame { viewport, insets, tab_bar, key_strip }.area();
        let now = self.drive_gate(win, tab, driven, !cx.has_global::<FollowServer>());
        let drives = drives_main_tab(after_snap(now, self.pane.is_some(), self.graph.open));
        detent_area(area, driven, drives)
    }

    /// What decides, this frame, whether this window lays out `tab`'s Main
    /// `area` itself (`drives_main_tab`).
    fn drive_gate(&self, win: &Window, tab: u64, area: [f32; 4], fit_main_view: bool) -> DriveGate {
        DriveGate {
            owner_window: self.host_window == win.window_handle(),
            // `sync_main_size` waits for these before it drives at all.
            ready: !self.messages.server_lost()
                && !self.workspace.is_empty()
                && self.workspace_topology_ready
                && self.session_switching.is_none()
                && self.workspace_requests.is_empty(),
            presented: self.main_presented().is_some_and(|(shown, _)| shown == tab),
            owns_tab: self.state.tabs.contains_key(&tab) && self.main_size.drives_tab(tab),
            fit_main_view,
            fitting: self.fit_motion.is_some(),
            hold: self.docks.slide.as_ref().map(super::dock::Slide::hold),
            area,
        }
    }
}

/// Whether a window lays out a tab's Main area itself instead of the
/// server's (`MainSize::driven`). One gate for `sync_main_size` and for the
/// detent's prediction of the frame after its snap (`after_snap`), so the
/// two never disagree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DriveGate {
    /// Only the window hosting the desktop syncs Main's size.
    pub owner_window: bool,
    /// Connected, with a workspace selected, its topology in and no
    /// workspace edit or session switch in flight.
    pub ready: bool,
    /// Main View presents the tab (`main_presented`).
    pub presented: bool,
    /// The tab exists and this client owns its size, or has claimed it.
    pub owns_tab: bool,
    pub fit_main_view: bool,
    pub fitting: bool,
    pub hold: Option<super::dock::SlideHold>,
    pub area: [f32; 4],
}

pub(super) fn drives_main_tab(gate: DriveGate) -> bool {
    gate.owner_window
        && gate.ready
        && gate.presented
        && gate.owns_tab
        && drives_main_area(gate.fit_main_view, gate.fitting, gate.hold, gate.area)
}

/// `now`, as the frame after a detent snap sees it: the snap shows Main View,
/// presented when a pane shows and the graph is closed, and ends any fit.
/// Everything else (readiness, ownership or a claim in flight, Follow
/// Server, a held dock frame) stays as it is.
pub(super) fn after_snap(now: DriveGate, pane_shown: bool, graph_open: bool) -> DriveGate {
    DriveGate { presented: pane_shown && !graph_open, fitting: false, ..now }
}

/// Main View's area on the frame after a detent snap: `driven`, this
/// window's area for its current docks, when it drives Main View then;
/// otherwise `shown`.
pub(super) fn detent_area(shown: [f32; 4], driven: [f32; 4], drives: bool) -> [f32; 4] {
    if drives { driven } else { shown }
}

/// The detent's view and Main View centres: `view` over the area shown and
/// `main` over the `landing` area, each relative to its own area's corner,
/// as the panes keep their place in it when the area changes. Both are
/// measured from `landing`'s origin, where a gesture continued behind the
/// detent resumes (`begin_magnetic_navigation`).
pub(super) fn detent_centers(
    view: (f32, f32, f32),
    main: (f32, f32, f32),
    landing: [f32; 4],
    viewport: graffitty_scene_core::glam::Vec2,
) -> (graffitty_scene_core::glam::Vec2, graffitty_scene_core::glam::Vec2) {
    use graffitty_scene_core::{glam::Vec2, main_detent::view_center};
    let origin = Vec2::new(landing[0], landing[1]);
    (
        view_center(view.0, Vec2::new(view.1, view.2), origin, viewport),
        view_center(main.0, Vec2::new(main.1, main.2), origin, viewport),
    )
}

/// Tracks a platform `PinchEvent` gesture (Windows DirectManipulation, Linux
/// Wayland/X11) so the gesture keeps its starting canvas anchor, maps each
/// backend's `delta` to a multiplicative zoom factor, and suppresses
/// overlapping trackpad scroll events without getting stuck if an end event
/// is dropped.
#[cfg(any(not(target_os = "macos"), test))]
#[derive(Clone, Debug)]
struct PlatformPinch {
    active: bool,
    owned: bool,
    anchor: Option<Point<Pixels>>,
    scale: f32,
    last_at: Option<std::time::Instant>,
}

#[cfg(any(not(target_os = "macos"), test))]
impl Default for PlatformPinch {
    fn default() -> Self {
        Self {
            active: false,
            owned: false,
            anchor: None,
            scale: 1.,
            last_at: None,
        }
    }
}

#[cfg(any(not(target_os = "macos"), test))]
const PLATFORM_PINCH_STALE: std::time::Duration = std::time::Duration::from_millis(250);

#[cfg(any(not(target_os = "macos"), test))]
impl PlatformPinch {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Advances one `PinchEvent`. Returns `(factor, at, began)` when the
    /// workspace should zoom about `at` anchored to `began`.
    ///
    /// `on_canvas` is checked only when acquiring a gesture (pointer drift off
    /// the canvas keeps ownership). `allowed` enforces modal/switch/drag
    /// interruption guards throughout the gesture and drops ownership if it
    /// becomes false mid-pinch.
    ///
    /// `additive_scale` is true on Linux (Wayland/X11), where GPUI reports
    /// `new_absolute_scale - previous_scale` from a `1.0` baseline, and false
    /// on Windows DirectManipulation, where `delta` is `scale / last_scale - 1.0`.
    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        phase: gpui::TouchPhase,
        position: Point<Pixels>,
        delta: f32,
        on_canvas: bool,
        allowed: bool,
        additive_scale: bool,
        now: std::time::Instant,
    ) -> Option<(f32, Point<Pixels>, Point<Pixels>)> {
        match phase {
            gpui::TouchPhase::Started => {
                self.active = true;
                self.owned = on_canvas && allowed;
                self.anchor = Some(position);
                self.scale = 1.;
                self.last_at = Some(now);
                if !self.owned {
                    return None;
                }
                self.factor(delta, additive_scale).map(|factor| (factor, position, position))
            }
            gpui::TouchPhase::Moved => {
                let stale = self
                    .last_at
                    .is_none_or(|at| now.saturating_duration_since(at) > PLATFORM_PINCH_STALE);
                if !self.active || stale {
                    self.active = true;
                    self.owned = on_canvas && allowed;
                    self.anchor = Some(position);
                    self.scale = 1.;
                } else if !allowed {
                    self.owned = false;
                }
                self.last_at = Some(now);
                if !self.owned {
                    return None;
                }
                let began = self.anchor.unwrap_or(position);
                self.factor(delta, additive_scale).map(|factor| (factor, position, began))
            }
            gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => {
                self.reset();
                None
            }
            _ => None,
        }
    }

    fn factor(&mut self, delta: f32, additive_scale: bool) -> Option<f32> {
        if !delta.is_finite() || delta == 0. {
            return None;
        }
        let factor = if additive_scale {
            let prev = self.scale;
            let next = (prev + delta).max(1e-3);
            self.scale = next;
            next / prev
        } else {
            1. + delta
        };
        (factor.is_finite() && factor > 0. && (factor - 1.).abs() > 1e-6).then_some(factor)
    }

    /// Suppresses overlapping trackpad pixel-scroll events while an owned
    /// platform pinch is active and fresh, without blocking discrete wheel
    /// notches or post-lift momentum.
    fn swallows_scroll(
        &mut self,
        event: &ScrollEvent,
        window_active: bool,
        now: std::time::Instant,
    ) -> bool {
        if !self.active {
            return false;
        }
        if !window_active
            || self
                .last_at
                .is_none_or(|at| now.saturating_duration_since(at) > PLATFORM_PINCH_STALE)
        {
            self.reset();
            return false;
        }
        if !self.owned {
            return false;
        }
        matches!(event.delta, gpui::ScrollDelta::Pixels(_))
            && !matches!(
                event.touch_phase,
                gpui::TouchPhase::Unphased
                    | gpui::TouchPhase::Ended
                    | gpui::TouchPhase::Cancelled
                    | gpui::TouchPhase::MomentumStarted
                    | gpui::TouchPhase::MomentumMoved
                    | gpui::TouchPhase::MomentumEnded
            )
    }
}

#[cfg(not(target_os = "macos"))]
thread_local! {
    static PLATFORM_PINCHES: RefCell<std::collections::HashMap<gpui::WindowId, PlatformPinch>> =
        RefCell::new(std::collections::HashMap::new());
}

#[cfg(not(target_os = "macos"))]
fn platform_pinch_swallows_scroll(
    window_id: gpui::WindowId,
    event: &ScrollEvent,
    window_active: bool,
    now: std::time::Instant,
) -> bool {
    PLATFORM_PINCHES.with(|map| {
        map.borrow_mut()
            .get_mut(&window_id)
            .is_some_and(|pinch| pinch.swallows_scroll(event, window_active, now))
    })
}

#[cfg(not(target_os = "macos"))]
pub fn listen_for_pinch(window: &Window, cx: &mut Context<Desktop>) {
    let window_id = window.window_handle().window_id();
    cx.on_release(move |_, _| {
        PLATFORM_PINCHES.with(|map| {
            map.borrow_mut().remove(&window_id);
        });
    })
    .detach();
}

#[cfg(not(target_os = "macos"))]
impl Desktop {
    fn handle_platform_pinch(
        &mut self,
        event: &PinchEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let window_id = win.window_handle().window_id();
        let on_canvas = self.on_shown_canvas(event.position, win);
        let allowed = !self.switching_camera()
            && self.geometry.is_none()
            && self.graph.drag.is_none()
            && !self.blocks_workspace_gesture()
            && self.canvas_area().is_some();
        let now = std::time::Instant::now();
        #[cfg(target_os = "windows")]
        let travel = event.travel;
        #[cfg(not(target_os = "windows"))]
        let travel = [0.; 2];
        let step = PLATFORM_PINCHES.with(|map| {
            let mut map = map.borrow_mut();
            let pinch = map.entry(window_id).or_default();
            let result = pinch.step(
                event.phase,
                event.position,
                event.delta,
                on_canvas,
                allowed,
                cfg!(target_os = "linux"),
                now,
            );
            // A steady finger spacing still moves the midpoint.
            let result = result.or_else(|| {
                (event.phase == TouchPhase::Moved && event.delta == 0. && travel != [0.; 2] && pinch.owned)
                    .then(|| (1., event.position, pinch.anchor.unwrap_or(event.position)))
            });
            if !pinch.active {
                map.remove(&window_id);
            }
            result
        });
        let Some((factor, at, began)) = step else {
            return;
        };
        self.wheel.cancel();
        win.record_native_gesture();
        self.transform_workspace_from(factor, at, travel, began, win, cx);
        cx.stop_propagation();
    }
}

#[cfg(target_os = "macos")]
type PinchSender = async_channel::Sender<(f32, f32, f32, f32, f32, f32, f32)>;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn gft_monitor_pinch(
        view: *mut std::ffi::c_void,
        sender: *const std::ffi::c_void,
        deliver: extern "C" fn(*const std::ffi::c_void, f32, f32, f32, f32, f32, f32, f32),
    ) -> *mut std::ffi::c_void;
    fn gft_remove_pinch_monitor(monitor: *mut std::ffi::c_void);
}

/// A window's trackpad pinches. The first native monitor of a window keeps
/// each pinch, so only the desktop the window shows may hold one.
#[cfg(target_os = "macos")]
pub(super) struct PinchMonitor {
    monitor: *mut std::ffi::c_void,
    /// The native monitor sends through this address until it is removed.
    _sender: Box<PinchSender>,
}

#[cfg(target_os = "macos")]
impl Drop for PinchMonitor {
    fn drop(&mut self) {
        // SAFETY: `monitor` came from `gft_monitor_pinch` and is removed once.
        unsafe { gft_remove_pinch_monitor(self.monitor) };
    }
}

#[cfg(target_os = "macos")]
#[must_use]
pub(super) fn listen_for_pinch(window: &Window, cx: &mut Context<Desktop>) -> Option<PinchMonitor> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::c_void;
    type Sender = PinchSender;
    extern "C" fn deliver(sender: *const c_void, factor: f32, x: f32, y: f32, dx: f32, dy: f32, ax: f32, ay: f32) {
        let _ = unsafe { &*sender.cast::<Sender>() }.try_send((factor, x, y, dx, dy, ax, ay));
    }
    let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(window).ok()?.as_raw() else {
        return None;
    };
    let (sender, receiver) = async_channel::unbounded();
    let sender = Box::new(sender);
    let monitor = unsafe {
        gft_monitor_pinch(
            view.ns_view.as_ptr(),
            (&*sender as *const Sender).cast(),
            deliver,
        )
    };
    cx.spawn_in(window, async move |ui, cx| {
        while let Ok(first) = receiver.recv().await {
            if ui
                .update_in(cx, |ui, win, cx| {
                    ui.note_main_activity(false, cx);
                    ui.wheel.cancel();
                    let units = win.logical_units_per_point();
                    // A pinch delivers pan and magnification separately. Apply
                    // queued deltas in order inside a single window update.
                    for (factor, x, y, dx, dy, ax, ay) in std::iter::once(first)
                        .chain(std::iter::from_fn(|| receiver.try_recv().ok()))
                    {
                        win.record_native_gesture();
                        ui.transform_workspace_from(factor, point(px(x), px(y)) * units,
                            [dx * units, dy * units], point(px(ax), px(ay)) * units, win, cx);
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
    Some(PinchMonitor { monitor, _sender: sender })
}

/// Sidecar contacts share the touchscreen path, including hit testing for docked panels.
#[cfg(target_os = "macos")]
pub(super) fn listen_for_sidecar(window: &Window, cx: &mut Context<Desktop>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::c_void;
    let Ok(RawWindowHandle::AppKit(view)) = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) else {
        return;
    };
    let view: *mut c_void = view.ns_view.as_ptr();
    type Sender = async_channel::Sender<gpui::TouchEvent>;
    extern "C" fn deliver(sender: *const c_void, id: i32, phase: i32, x: f32, y: f32) {
        let phase = match phase {
            0 => gpui::TouchPhase::Started,
            1 => gpui::TouchPhase::Moved,
            2 => gpui::TouchPhase::Ended,
            _ => gpui::TouchPhase::Cancelled,
        };
        let _ = unsafe { &*sender.cast::<Sender>() }.try_send(gpui::TouchEvent {
            id: gpui::TouchId(id as u64), phase, position: point(px(x), px(y)), ..Default::default()
        });
    }
    unsafe extern "C" {
        fn gft_install_sidecar(view: *mut c_void, sender: *const c_void,
            deliver: extern "C" fn(*const c_void, i32, i32, f32, f32)) -> *mut c_void;
        fn gft_remove_sidecar(token: *mut c_void);
    }
    let (sender, receiver) = async_channel::unbounded::<gpui::TouchEvent>();
    let sender = Box::new(sender);
    let token = unsafe { gft_install_sidecar(view, (&*sender as *const Sender).cast(), deliver) };
    if token.is_null() { return; }
    cx.on_release(move |_, _| {
        unsafe { gft_remove_sidecar(token) };
        drop(sender);
    }).detach();
    let handle = window.window_handle();
    cx.spawn(async move |ui, cx| {
        while let Ok(mut touch) = receiver.recv().await {
            // Each desktop of the window listens; only the one shown forwards.
            if ui.read_with(cx, |ui, _| ui.background_server).unwrap_or(true) { continue; }
            if handle.update(cx, |_, win, cx| {
                touch.position = touch.position * win.logical_units_per_point();
                touch.modifiers = win.modifiers();
                win.dispatch_event(gpui::PlatformInput::Touch(touch), cx);
            }).is_err() { break; }
        }
    }).detach();
}

#[cfg(test)]
mod wheel_tests {
    #[test]
    fn panel_quads_blend_the_terminal_color_not_its_encoding() {
        use super::{PaneSurface, srgb_decode, srgb_encode};
        // `terminal_background` stores 0x282c34 at 0.85 as encoded premultiplied light.
        let original = [0x28, 0x2c, 0x34].map(|c| c as f32 / 255.);
        let alpha = 0.85;
        let [r, g, b] = original.map(|c| srgb_encode(srgb_decode(c) * alpha) / alpha);
        let panel = PaneSurface {
            rect: [0.; 4], radius: 0., scale: 1., borders: [true; 4], oversampling: 1.,
            fill: gpui::Rgba { r, g, b, a: alpha },
        };
        let straight = panel.straight_fill();
        for (got, want) in [straight.r, straight.g, straight.b].into_iter().zip(original) {
            assert!((got - want).abs() < 1e-4, "{got} != {want}");
        }
        assert_eq!(straight.a, alpha);
    }

    /// Surface math: `PaneSurface` at `bg_color = (0.1, 0.2, 0.3, 0.35)` and
    /// `radius = 12` keeps exact center alpha `0.35`, leaves outer corners
    /// completely transparent (`0.0`), keeps interior pixel `(14, 585)` fully
    /// covered inside the rounded corner, and routes Flat 2D vs Flat 3D panel
    /// fills without altering opacity.
    #[test]
    fn pane_surface_rounded_coverage_and_alpha_match_pane_alpha_smoke() {
        use super::{PaneSurface, World, pane_panel_fill, rounded_coverage, srgb_decode, srgb_encode};
        let original = [0.1_f32, 0.2, 0.3];
        let alpha = 0.35_f32;
        let [r, g, b] = original.map(|c| srgb_encode(srgb_decode(c) * alpha) / alpha);
        let panel = PaneSurface {
            rect: [0., 0., 800., 600.],
            radius: 12.,
            scale: 1.,
            borders: [true; 4],
            oversampling: 1.,
            fill: gpui::Rgba { r, g, b, a: alpha },
        };

        let straight = panel.straight_fill();
        for (got, want) in [straight.r, straight.g, straight.b].into_iter().zip(original) {
            assert!((got - want).abs() < 1e-4, "straight RGB {got} != {want}");
        }
        assert!((straight.a - 0.35).abs() < 0.02, "alpha {}", straight.a);
        assert_eq!(pane_panel_fill(World::Flat2D, straight), gpui::linear_light_fill(straight));
        assert_eq!(pane_panel_fill(World::Flat3D, straight), straight.into());

        // Center (400, 300): full fill coverage, zero stroke -> effective alpha = 0.35.
        let center = panel.coverage([400., 300.], 1.);
        assert_eq!(center, [1., 0.]);
        assert!((center[0] * panel.fill.a + center[1] - 0.35).abs() < 0.02);

        // Outer corners (0,0), (799,0), (0,599), (799,599) are clipped outside r = 12.
        for corner in [[0.5, 0.5], [799.5, 0.5], [0.5, 599.5], [799.5, 599.5]] {
            let cov = panel.coverage(corner, 1.);
            assert_eq!(cov, [0., 0.], "outer corner {corner:?} must stay transparent");
            assert_eq!(
                rounded_coverage(corner, [0., 0.], [800., 600.], 12., 1.),
                0.,
                "rounded_coverage({corner:?}) must be 0",
            );
        }

        // Interior point (14, 585) just inside bottom-left r = 12 arc is fully covered.
        assert_eq!(panel.coverage([14., 585.], 1.), [1., 0.]);
        assert_eq!(rounded_coverage([14., 585.], [0., 0.], [800., 600.], 12., 1.), 1.);
        assert_eq!(rounded_coverage([400., 300.], [0., 0.], [800., 600.], 12., 1.), 1.);

        // Straight top border texel stays excluded; bottom border strokes.
        assert_eq!(panel.coverage([400., 0.], 1.), [0., 0.]);
        assert_eq!(panel.coverage([400., 599.5], 1.), [0., 1.]);

        // Borderless panel emits pure fill coverage with zero stroke everywhere.
        let borderless = PaneSurface { borders: [false; 4], ..panel };
        assert_eq!(borderless.coverage([0.5, 0.5], 1.), [0., 0.]);
        assert_eq!(borderless.coverage([400., 300.], 1.), [1., 0.]);
        assert_eq!(borderless.coverage([14., 585.], 1.), [1., 0.]);
    }

    /// L14-20: applying shared renderer defaults to empty settings picks
    /// `flat-2d` / `off` for software adapters while preserving normal
    /// hardware/headless defaults and explicit choices when resolved through
    /// `World::from_settings`.
    #[test]
    fn software_and_hardware_renderer_defaults_resolve_world_and_effects_profile() {
        use super::World;
        use graffitty_client_config::{
            bindings::Platform,
            config::resolve_documents,
            rendering::{AdapterType, apply_defaults, is_software},
        };

        let mut software_settings = resolve_documents(vec![], Platform::Linux).unwrap().settings;
        apply_defaults(&mut software_settings, is_software(AdapterType::Cpu, "llvmpipe"));
        assert_eq!(World::from_settings(&software_settings), World::Flat2D);
        assert_eq!(
            software_settings.effects.as_ref().and_then(|e| e.profile.as_deref()),
            Some("off"),
        );

        for (adapter, name) in [
            (AdapterType::Discrete, "NVIDIA GeForce RTX"),
            (AdapterType::Headless, "llvmpipe"),
        ] {
            let mut hw_settings = resolve_documents(vec![], Platform::Linux).unwrap().settings;
            apply_defaults(&mut hw_settings, is_software(adapter, name));
            assert!(hw_settings.world.is_none());
            assert!(hw_settings.effects.is_none());
            assert_eq!(World::from_settings(&hw_settings), World::Flat2D);
        }

        let explicit_doc: toml::Table =
            toml::from_str("[world]\npath = 'flat-3d'\n[effects]\nprofile = 'world'\n").unwrap();
        let mut explicit = resolve_documents(vec![explicit_doc], Platform::Linux).unwrap().settings;
        apply_defaults(&mut explicit, is_software(AdapterType::Cpu, "SwiftShader"));
        assert_eq!(World::from_settings(&explicit), World::Flat3D);
        assert_eq!(explicit.effects.as_ref().and_then(|e| e.profile.as_deref()), Some("world"));
    }

    #[test]
    fn settled_edges_reuse_samples_until_the_raster_or_color_changes() {
        use super::{PanelCache, PanelKey, PanelSamples};
        use std::time::{Duration, Instant};
        let mut cache = PanelCache::default();
        let start = Instant::now();
        let key = || PanelKey { geometry: [0; 10], borders: [true; 4] };
        let mut samples = PanelSamples {
            raster: [2.; 2], anchor: [0.; 2], backing: 2., color: [1.; 4],
        };
        assert!(cache.lookup(key(), samples, start, || panic!("moving pane")).is_none());
        let now = start + Duration::from_millis(121);
        let original = cache.lookup(key(), samples, now, Vec::new).unwrap();
        let same = cache.lookup(key(), samples, now, || panic!("rebuilt unchanged edge")).unwrap();
        assert!(std::rc::Rc::ptr_eq(&original, &same));
        samples.anchor[0] = 0.125;
        let shifted = cache.lookup(key(), samples, now, Vec::new).unwrap();
        assert!(!std::rc::Rc::ptr_eq(&original, &shifted));
        samples.color[3] = 0.8;
        let recolored = cache.lookup(key(), samples, now, Vec::new).unwrap();
        assert!(!std::rc::Rc::ptr_eq(&shifted, &recolored));
        assert!(cache.lookup(key(), samples, now + Duration::from_secs(2), Vec::new).is_none());
    }

    #[test]
    fn hit_order_prioritizes_carried_then_raised_then_last_painted() {
        use super::{pane_layers, SessionId};
        let panes = [SessionId(2), SessionId(10), SessionId(3)];
        assert_eq!(pane_layers(&panes, vec![2], vec![5]).rev().map(|p| p.0).collect::<Vec<_>>(), [5, 2, 3, 10]);
        assert_eq!(pane_layers(&panes, Vec::new(), Vec::new()).rev().map(|p| p.0).collect::<Vec<_>>(), [3, 10, 2]);
        // A moved Expand: the new sheet over the one it leaves, both over the rest.
        assert_eq!(pane_layers(&panes, vec![3, 2], Vec::new()).rev().map(|p| p.0).collect::<Vec<_>>(), [2, 3, 10]);
        assert_eq!(pane_layers(&panes, vec![7], Vec::new()).rev().map(|p| p.0).collect::<Vec<_>>(), [3, 10, 2], "an absent pane is not drawn");
    }

    use super::{Point, ScrollDelta, ScrollEvent, TouchPhase, WheelZoom, point, px, scroll_zoom, spans_main_area};

    fn scroll(dy: f32, precise: bool, touch_phase: TouchPhase) -> ScrollEvent {
        ScrollEvent {
            delta: if precise {
                ScrollDelta::Pixels(point(px(0.), px(dy)))
            } else {
                ScrollDelta::Lines(point(0., dy))
            },
            touch_phase,
            ..Default::default()
        }
    }

    #[test]
    fn fit_motion_preserves_fractional_endpoints() {
        let start = (0.38, 0.1, 0.3);
        let target = (1.25, -300.1, -100.3);
        let motion = super::FitMotion::new(start);
        let at = |progress| motion.project_at(target, [200., 100.], progress);
        assert_eq!(at(0.), start);
        assert_eq!(at(1.), target);
        assert!((at(0.5).0 - (start.0 * target.0).sqrt()).abs() < 1e-6);
    }

    /// Every read in a frame (zoom, status strips, fades) takes the time the
    /// frame's tick sampled, however long the frame's work runs.
    #[test]
    fn a_fit_reads_one_time_per_frame() {
        use std::time::Duration;
        let (start, target) = ((0.4, 10., 20.), (1., 0., 0.));
        let mut motion = super::FitMotion::new(start);
        motion.tick(motion.began() + Duration::from_millis(16));
        motion.tick(motion.began() + Duration::from_millis(33));
        let read = |motion: &super::FitMotion| {
            let fade = super::IndicatorFade::default().sample(Some(motion), true);
            (motion.progress(), motion.weight(), motion.project(target, [100., 50.]), fade, motion.finished())
        };
        let first = read(&motion);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(read(&motion), first, "a read never advances the fit");
        assert!((first.0 - 0.033 / super::inspection::SECONDS).abs() < 1e-4, "the frame's time: {first:?}");
    }

    /// Steady frames, fast or slow, sample exactly the wall time, and the
    /// frame the fit finishes on already shows its target: no jump.
    #[test]
    fn steady_frames_sample_wall_time_and_finish_on_the_target() {
        use std::time::Duration;
        let target = (1.25, -30., 12.);
        for hz in [120., 60., 30.] {
            let mut motion = super::FitMotion::new((0.5, 40., 30.));
            let began = motion.began();
            let mut frame = 0;
            while !motion.finished() {
                frame += 1;
                assert!(frame <= 64, "{hz} Hz: the fit ends");
                let wall = frame as f32 / hz;
                motion.tick(began + Duration::from_secs_f32(wall));
                assert!(
                    (motion.progress() - super::inspection::progress(wall)).abs() < 1e-4,
                    "{hz} Hz frame {frame}: {} vs wall {wall}", motion.progress()
                );
            }
            assert!(frame as f32 / hz >= super::inspection::SECONDS - 1e-4, "{hz} Hz: never ends early");
            assert_eq!(motion.project(target, [100., 50.]), target, "{hz} Hz: the last frame shows the target");
        }
    }

    /// A late frame advances the fit by at most two recent frames; frames
    /// after it keep wall pace, and a long pause never holds the fit back.
    #[test]
    fn a_late_frame_advances_the_fit_at_most_two_frames() {
        use std::time::Duration;
        let frame = 1. / 60.;
        let mut motion = super::FitMotion::new((0.5, 0., 0.));
        let began = motion.began();
        let at = |seconds: f32| began + Duration::from_secs_f32(seconds);
        for k in 1..=6 {
            motion.tick(at(k as f32 * frame));
        }
        let before = motion.progress();
        motion.tick(at(6. * frame + 0.080));
        let step = (motion.progress() - before) * super::inspection::SECONDS;
        assert!(step <= 2. * frame + 1e-4, "an 80 ms frame advances {step} s");
        assert!(step >= 2. * frame - 1e-4, "it still advances its share: {step} s");
        let late = motion.progress();
        motion.tick(at(7. * frame + 0.080));
        let pace = (motion.progress() - late) * super::inspection::SECONDS;
        assert!((pace - frame).abs() < 1e-4, "the next frame keeps wall pace: {pace} s");
        assert!(!motion.finished());
        motion.tick(at(2.));
        assert!(motion.finished(), "a pause never holds the fit back");
    }

    /// A held fit waits at its start, frames or not, and its release starts
    /// the animation over from the reflowed start at time zero.
    #[test]
    fn a_held_fit_waits_and_its_release_restarts_the_clock() {
        use std::time::Duration;
        let area = [0., 32., 800., 600.];
        let mut motion = super::FitMotion::held((0.5, 100., 80.), area);
        for ms in [16, 33, 500] {
            motion.tick(motion.began() + Duration::from_millis(ms));
            assert_eq!(motion.progress(), 0., "held at {ms} ms");
            assert!(!motion.finished());
        }
        motion.release(area, |_| None);
        assert_eq!(motion.progress(), 0., "released: the animation starts here");
        motion.tick(motion.began() + Duration::from_millis(30));
        assert!((motion.progress() - 0.030 / super::inspection::SECONDS).abs() < 1e-4, "from the release: {}", motion.progress());
    }

    #[test]
    fn fit_indicators_fade_both_ways_and_reverse_without_jumping() {
        let mut fade = super::IndicatorFade::default();
        let first = std::time::Instant::now();
        let reverse = first + std::time::Duration::from_millis(150);
        assert_eq!(fade.sample(None, false), 0.);
        assert_eq!(fade.at(Some(first), 0., true), 0.);
        assert_eq!(fade.at(Some(first), 0.25, true), 0.25);
        assert_eq!(fade.at(Some(first), 0.5, true), 0.5);
        assert_eq!(fade.at(Some(reverse), 0., false), 0.5);
        assert_eq!(fade.at(Some(reverse), 0.5, false), 0.25);
        assert_eq!(fade.sample(None, false), 0.);
    }

    /// Main View's outline (`indicator_fade`) and reroute handles (`handle_fade`) stay
    /// locked together linearly during Fit to Pane / Fit to Main View flights
    /// and clear to 0 on landing at Main.
    #[test]
    fn indicator_fade_and_handle_fade_stay_synchronized_across_fit_motion_and_clear_at_main() {
        use std::time::Duration;
        use graffitty_workspace_core::navigation::main_boundary_visible;

        let main = [0., 0., 1000., 700.];
        let overview = [350., 245., 300., 210.];
        assert!(!main_boundary_visible(main, main));
        assert!(main_boundary_visible(overview, main));

        let mut indicator_fade = super::IndicatorFade::default();
        let mut handle_fade = super::IndicatorFade::default();
        assert_eq!((indicator_fade.sample(None, false), handle_fade.sample(None, false)), (0., 0.));

        // Leaving Main View (0.15 s -> 0.5, 0.30 s -> 1.0).
        let mut out = super::FitMotion::new((1., 0., 0.));
        let out_began = out.began();
        for step in 1..=10 {
            out.tick(out_began + Duration::from_millis(step * 15));
        }
        let mid_ind = indicator_fade.sample(Some(&out), true);
        let mid_handle = handle_fade.sample(Some(&out), true);
        assert!((mid_ind - 0.5).abs() < 0.02, "midway outline alpha {mid_ind}");
        assert!((mid_ind - mid_handle).abs() < 1e-6, "outline {mid_ind} != handle {mid_handle}");
        for step in 11..=20 {
            out.tick(out_began + Duration::from_millis(step * 15));
        }
        assert!(out.finished());
        assert_eq!((indicator_fade.sample(Some(&out), true), handle_fade.sample(Some(&out), true)), (1., 1.));

        // Returning to Main View (0.075 s -> 0.75, 0.15 s -> 0.5, landed -> 0.0).
        let mut back = super::FitMotion::new((0.3, 350., 245.));
        back.began = out_began + Duration::from_secs(1);
        let back_began = back.began();
        for step in 1..=5 {
            back.tick(back_began + Duration::from_millis(step * 15));
        }
        let q_ind = indicator_fade.sample(Some(&back), false);
        let q_handle = handle_fade.sample(Some(&back), false);
        assert!((q_ind - 0.75).abs() < 0.02, "quarter return alpha {q_ind}");
        assert!((q_ind - q_handle).abs() < 1e-6, "outline {q_ind} != handle {q_handle}");

        for step in 6..=10 {
            back.tick(back_began + Duration::from_millis(step * 15));
        }
        let half_ind = indicator_fade.sample(Some(&back), false);
        let half_handle = handle_fade.sample(Some(&back), false);
        assert!((half_ind - 0.5).abs() < 0.02, "halfway return alpha {half_ind}");
        assert!((half_ind - half_handle).abs() < 1e-6);

        assert_eq!((indicator_fade.sample(None, false), handle_fade.sample(None, false)), (0., 0.));
    }

    #[test]
    fn sidebar_resize_preserves_navigated_scale_and_origin() {
        let view = (0.625, -97.5, 31.25);
        for fit in [(1., 220., 0.), (0.75, 420., 90.), (0.875, 0., 45.)] {
            let nav = super::Navigation::preserving(view, fit);
            let projected = nav.project(fit.0, fit.1, fit.2);
            assert!((projected.0 - view.0).abs() < 1e-6);
            assert!((projected.1 - view.1).abs() < 0.0001);
            assert!((projected.2 - view.2).abs() < 0.0001);
        }
    }

    /// A resize away from Main View keeps the canvas point at the view's
    /// centre where it was on screen, at the same zoom.
    #[test]
    fn resize_keeps_the_centre_point_and_zoom() {
        use super::resized_view;
        let view = (0.4, -120., 35.);
        let (old, new) = ([1000., 600.], [1400., 500.]);
        let sheet_at = |(s, x, y): (f32, f32, f32), p: [f32; 2]| [(p[0] - x) / s, (p[1] - y) / s];
        let after = resized_view(view, old, new);
        assert_eq!(after.0, view.0, "zoom stays");
        let before = sheet_at(view, [old[0] / 2., old[1] / 2.]);
        let now = sheet_at(after, [new[0] / 2., new[1] / 2.]);
        assert!((before[0] - now[0]).abs() < 1e-3 && (before[1] - now[1]).abs() < 1e-3, "{before:?} vs {now:?}");
        // A point elsewhere keeps its offset from the centre.
        let p = sheet_at(view, [100., 50.]);
        let q = sheet_at(after, [100. + (new[0] - old[0]) / 2., 50. + (new[1] - old[1]) / 2.]);
        assert!((p[0] - q[0]).abs() < 1e-3 && (p[1] - q[1]).abs() < 1e-3);
        assert_eq!(resized_view(view, old, old), view);
    }

    /// Native fullscreen grows the window through animation frames and
    /// shrinks it back on exit. A manually navigated view lands where it
    /// started: the same zoom and the same canvas point at the centre.
    #[test]
    fn a_fullscreen_round_trip_restores_a_navigated_view() {
        use super::{Navigation, resized_view};
        let windowed = [1200., 760.];
        let frames = [[1300., 820.], [1512., 945.], [1728., 1079.], [1512., 945.], [1300., 820.], windowed];
        // The fit projection follows the window: Main View's fit for each size.
        let fit = |size: [f32; 2]| {
            let scale = (size[0] / 2400.).min(size[1] / 1500.);
            (scale, (size[0] - 2400. * scale) * 0.5, (size[1] - 1500. * scale) * 0.5)
        };
        let start = (0.83, -412.5, 96.25);
        let mut navigation = Navigation::preserving(start, fit(windowed));
        let mut old = windowed;
        for size in frames {
            let view = navigation.project(fit(old).0, fit(old).1, fit(old).2);
            navigation = Navigation::preserving(resized_view(view, old, size), fit(size));
            old = size;
        }
        let end = navigation.project(fit(windowed).0, fit(windowed).1, fit(windowed).2);
        assert!((end.0 - start.0).abs() < 1e-5, "zoom {end:?} vs {start:?}");
        assert!((end.1 - start.1).abs() < 1e-2 && (end.2 - start.2).abs() < 1e-2, "pan {end:?} vs {start:?}");
    }

    /// A phone keyboard leaves a zoomed view where it was on screen, even
    /// when compact chrome moves the sheet's top up.
    #[test]
    fn a_keyboard_keeps_the_view_on_screen() {
        use super::inset_view;
        let view = (2., -50., 30.);
        assert_eq!(inset_view(view, [42., 42.]), view);
        // The tab bar folds away: the sheet starts 42 pt higher, the view does not.
        let after = inset_view(view, [42., 0.]);
        assert_eq!(after, (2., -50., 72.));
        // A 300 pt keyboard while a 42 pt bar folds away: the centre rises 171 pt.
        assert_eq!(super::inset_shift([42., 0.], [800., 542.]), -171.);
    }

    /// Cmd+Enter and a title double-click share one target, Graffitty's: a
    /// split pane fits Main View, a stashed or small one fits at 90 %; a view
    /// already there takes the 30 % fallback.
    #[test]
    fn main_view_size_defaults_to_fit_until_changed() {
        use graffitty_client_config::remembered::{fit_to_window, save_fit_to_window};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        assert!(fit_to_window(&path));
        save_fit_to_window(&path, false).unwrap();
        assert!(!fit_to_window(&path));
    }

    #[test]
    fn touch_headers_compact_below_half_their_fitted_zoom() {
        use super::compact_header;
        // Desktop: 30 px header under 15 px.
        assert!(compact_header(false, 0.49, [0.; 2], [0.; 4]));
        assert!(!compact_header(false, 0.5, [0.; 2], [0.; 4]));
        // Touch: a quarter-size pane fits the viewport at 2 x 0.9 = 1.8; compact under 0.9.
        let (viewport, pane) = ([1000., 800.], [0., 0., 500., 400.]);
        assert!(compact_header(true, 0.89, viewport, pane));
        assert!(!compact_header(true, 0.91, viewport, pane));
    }

    #[test]
    fn pane_fit_matches_reference_inspection_target() {
        use super::{already_fitted, pane_fit_target};
        let area = [0., 32., 1000., 600.];
        assert_eq!(pane_fit_target([0., 32., 500., 600.], area, area), (area, 1.));
        assert_eq!(pane_fit_target([1100., 40., 400., 300.], area, area), ([1100., 40., 400., 300.], 0.9));
        assert_eq!(pane_fit_target([100., 100., 300., 200.], area, area), ([100., 100., 300., 200.], 0.9));
        // Graffitty: centre within one pixel and zoom within 0.001.
        assert!(already_fitted((1., 10., 20.), (1.0005, 10.9, 19.2)));
        assert!(!already_fitted((1., 10., 20.), (1.002, 10., 20.)));
        assert!(!already_fitted((1., 10., 20.), (1., 11.5, 20.)));
    }

    #[test]
    fn remote_pane_fit_centers_the_owner_area_below_the_viewers_toolbar() {
        use graffitty_scene_core::main_detent::fit_in_insets;
        let main = [80., 32., 1200., 800.];
        let split = [80., 32., 600., 800.];
        let floating = [200., 160., 420., 300.];
        let insets = [48., 16., 84., 12.];
        for size in [[800., 700.], [1600., 600.], [720., 1000.]] {
            let width = size[0] - 64.;
            let height = size[1] - 96.;
            for (pane, expected, fill) in [(main, main, 1.), (split, main, 1.), (floating, floating, 0.9)] {
                let (target, coverage) = super::pane_fit_target(pane, main, main);
                assert_eq!(target, expected);
                let (zoom, ox, oy) = fit_in_insets(size, insets, main, target, coverage);
                let occupied = (target[2] * zoom / width).max(target[3] * zoom / height);
                assert!((occupied - fill).abs() < 0.01);
                let x = ox + (target[0] + target[2] * 0.5 - main[0]) * zoom;
                let y = oy + (target[1] + target[3] * 0.5 - main[1]) * zoom;
                assert!((x - 48. - width * 0.5).hypot(y - 84. - height * 0.5) < 2.);
            }
        }
    }

    #[test]
    fn split_panes_fit_main_view_like_reference() {
        let main = [0., 0., 800., 600.];
        assert!(spans_main_area([0., 0., 400., 600.], main));
        assert!(spans_main_area([0., 300., 800., 300.], main));
        assert!(spans_main_area(main, main));
        // A quarter spans neither axis; a pane past the edge or stashed outside is not inside.
        assert!(!spans_main_area([0., 0., 400., 300.], main));
        assert!(!spans_main_area([0., 0., 900., 600.], main));
        assert!(!spans_main_area([1400., 0., 400., 600.], main));
        assert!(!spans_main_area([1400., 44., 588., 748.], [8., 44., 1184., 748.]));
    }

    #[test]
    fn scroll_zoom_splits_wheel_and_trackpad_like_reference() {
        // A mouse notch is at least one 1.15x step; accelerated notches count 0.3 each.
        assert_eq!(scroll_zoom(&scroll(1., false, TouchPhase::Unphased)), (1., 1.));
        assert_eq!(scroll_zoom(&scroll(-10., false, TouchPhase::Unphased)), (1., -3.));
        // Trackpad points scale by 0.03 then zoom exp(0.08 dy) at once.
        let (factor, notches) = scroll_zoom(&scroll(10., true, TouchPhase::Moved));
        assert_eq!(notches, 0.);
        assert!((factor - (10. * 0.03 * 0.08_f32).exp()).abs() < 1e-6);
        let (factor, _) = scroll_zoom(&scroll(-1000., true, TouchPhase::MomentumMoved));
        assert!((factor - (-1_f32).exp()).abs() < 1e-6);
    }

    #[test]
    fn wheel_notch_eases_out_like_reference() {
        let start = std::time::Instant::now();
        let mut wheel = WheelZoom::default();
        let total = WheelZoom::STEP.ln();
        let first = wheel.add(1., Point::default(), start);
        assert!((first - total * (1. - (-1. / 60. / WheelZoom::TIME).exp())).abs() < 1e-6);
        let mut spent = first;
        let mut frames = 1;
        while wheel.active() {
            spent += wheel.advance(start + std::time::Duration::from_secs_f32(frames as f32 / 60.));
            frames += 1;
            if frames == 10 {
                // About 95% lands within three time constants (150 ms).
                assert!(spent / total > 0.95);
            }
        }
        assert!((spent - total).abs() < 1e-6);
        assert!(frames < 25, "{frames}");
        // Spinning caps the queue at about 20x.
        assert_eq!(wheel.add(100., Point::default(), start) + wheel.pending(), 3.);
        // A notch landing within 0.05 of Main's zoom lands on it exactly.
        let mut wheel = WheelZoom::default();
        let first = wheel.add_toward(1., Point::default(), start, Some((0.83, 1.)));
        assert!(((first + wheel.pending()).exp() * 0.83 - 1.).abs() < 1e-5);
    }

    #[test]
    fn main_magnet_adapter_shares_hysteresis_and_idle_timeout_with_core() {
        use graffitty_scene_core::glam::Vec2;
        let viewport = Vec2::new(1000., 800.);
        let main_center = Vec2::new(500., 400.);
        let mut magnet = super::MainMagnet::default();
        let t0 = magnet.epoch;
        assert!(magnet.begin(t0).is_none());
        assert!(!magnet.evaluate(main_center, 1.051, main_center, 1.0, viewport));
        assert!(magnet.evaluate(main_center, 1.049, main_center, 1.0, viewport));
        assert_eq!(
            magnet.begin(t0 + std::time::Duration::from_millis(250)),
            Some((main_center, 1.049))
        );
        assert!(magnet.evaluate(main_center, 1.079, main_center, 1.0, viewport));
        assert!(!magnet.evaluate(main_center, 1.081, main_center, 1.0, viewport));
        assert!(magnet.evaluate(main_center, 1.02, main_center, 1.0, viewport));
        assert!(magnet.begin(t0 + std::time::Duration::from_millis(600)).is_none());
    }

    #[test]
    fn flat_edge_margin_rejects_outer_pane_hits_and_picks_inset_panes() {
        use super::{Pixels, flat_world::Wall, pane_layer, wall_continuous_position, wall_hit_position};
        use graffitty_scene_core::glam::Vec2;
        let tab_bar = 40.;
        let bounds = gpui::Bounds::new(point(px(0.), px(tab_bar)), gpui::size(px(1600.), px(900.)));
        let wall = Wall { edge_margin: 70., ..Wall::default() };
        let surface = Some((bounds, wall));
        // Left pane occupies [0, 0, 800, 900] in canvas space (scale 1, offset 0).
        let left_pane = pane_layer("t1", 0, [0., 0., 800., 900.], [0., 0., 800., 900.]).unwrap();
        let right_pane = pane_layer("t2", 0, [800., 0., 800., 900.], [800., 0., 800., 900.]).unwrap();
        let pick = |pos: Point<Pixels>| -> Option<&'static str> {
            let sheet = wall_hit_position(surface, pos)?;
            let canvas = Vec2::new(f32::from(sheet.x), f32::from(sheet.y) - tab_bar);
            [&right_pane, &left_pane]
                .into_iter()
                .find(|layer| layer.contains(canvas))
                .map(|layer| layer.key)
        };
        if cfg!(not(native_metal)) {
            // Clicking inside the transparent outer margin strip must NOT fall back to
            // raw window coordinates and hit the edge pane.
            for margin_pos in [
                point(px(25.), px(tab_bar + 200.)),
                point(px(1575.), px(tab_bar + 200.)),
                point(px(400.), px(tab_bar + 20.)),
                point(px(400.), px(tab_bar + 880.)),
            ] {
                assert_eq!(pick(margin_pos), None, "margin hit {margin_pos:?}");
                // Continuous unprojection extrapolates smoothly outside [0, size] instead of snapping.
                let cont = wall_continuous_position(surface, margin_pos);
                let out_x = f32::from(cont.x) < 0. || f32::from(cont.x) > 1600.;
                let out_y = f32::from(cont.y) < tab_bar || f32::from(cont.y) > tab_bar + 900.;
                assert!(out_x || out_y, "{margin_pos:?} -> {cont:?}");
            }
            // A point drawn inside the inset left/right panes hits the exact pane.
            let left_drawn = wall.project(bounds, point(px(10.), px(tab_bar + 10.))).unwrap();
            assert!(f32::from(left_drawn.x) > 70. && f32::from(left_drawn.y) > tab_bar + 70.);
            assert_eq!(pick(left_drawn), Some("t1"));
            let right_drawn = wall.project(bounds, point(px(1590.), px(tab_bar + 890.))).unwrap();
            assert_eq!(pick(right_drawn), Some("t2"));
        }
    }

    #[test]
    fn flat_edge_margin_pins_wheel_zoom_and_pinch_anchors_under_pointer() {
        use super::{flat_world::Wall, wall_gesture_anchor_and_delta};
        use graffitty_scene_core::{glam::Vec2, main_detent::zoom_offset_about};
        let tab_bar = 40.;
        let bounds = gpui::Bounds::new(point(px(0.), px(tab_bar)), gpui::size(px(1600.), px(900.)));
        let margin_only = Wall { edge_margin: 70., ..Wall::default() };
        let combined = Wall {
            edge_margin: 70.,
            tilt: Vec2::new(6f32.to_radians(), -4f32.to_radians()),
            curvature: 10f32.to_radians(),
            ..Wall::default()
        };
        for wall in [margin_only, combined] {
            let surface = Some((bounds, wall));
            let (old_scale, old_offset) = (1.15_f32, Vec2::new(-80., 30.));
            // Off-center pointer near top-left where edge_margin shift is largest.
            let at = point(px(160.), px(tab_bar + 120.));
            let before_sheet = super::wall_continuous_position(surface, at);
            let canvas_under_cursor = Vec2::new(
                (f32::from(before_sheet.x) - old_offset.x) / old_scale,
                (f32::from(before_sheet.y) - tab_bar - old_offset.y) / old_scale,
            );
            // Wheel zoom (delta = 0): the canvas point under `at` must stay at `at`.
            for factor in [1.5_f32, 0.65_f32] {
                let (anchor, sheet_delta) =
                    wall_gesture_anchor_and_delta(surface, tab_bar, at, [0., 0.]);
                assert_eq!(sheet_delta, Vec2::ZERO);
                let (new_scale, new_offset) =
                    zoom_offset_about(old_scale, old_offset, factor, anchor, sheet_delta);
                let after_sheet = point(
                    px(new_offset.x + canvas_under_cursor.x * new_scale),
                    px(tab_bar + new_offset.y + canvas_under_cursor.y * new_scale),
                );
                let after_window = wall.project(bounds, after_sheet).unwrap();
                assert!(
                    (f32::from(after_window.x) - f32::from(at.x)).abs() < 0.05
                        && (f32::from(after_window.y) - f32::from(at.y)).abs() < 0.05,
                    "wheel zoom drifted: {at:?} -> {after_window:?}"
                );
            }
            // Pinch-zoom + pan: the canvas point under `at` must move to `at + delta`.
            let delta = [48., -32.];
            let (anchor, sheet_delta) =
                wall_gesture_anchor_and_delta(surface, tab_bar, at, delta);
            let (new_scale, new_offset) =
                zoom_offset_about(old_scale, old_offset, 1.35, anchor, sheet_delta);
            let after_sheet = point(
                px(new_offset.x + canvas_under_cursor.x * new_scale),
                px(tab_bar + new_offset.y + canvas_under_cursor.y * new_scale),
            );
            let after_window = wall.project(bounds, after_sheet).unwrap();
            let expected = point(at.x + px(delta[0]), at.y + px(delta[1]));
            assert!(
                (f32::from(after_window.x) - f32::from(expected.x)).abs() < 0.1
                    && (f32::from(after_window.y) - f32::from(expected.y)).abs() < 0.1,
                "pinch-pan drifted: {expected:?} vs {after_window:?}"
            );
        }
    }

    #[test]
    fn flat_edge_margin_projects_ime_cursor_and_clamps_visible_bounds() {
        use super::{flat_world::Wall, wall_project_bounds, wall_visible_bounds};
        let tab_bar = 40.;
        let bounds = gpui::Bounds::new(point(px(0.), px(tab_bar)), gpui::size(px(1600.), px(900.)));
        let wall = Wall { edge_margin: 70., ..Wall::default() };
        let surface = Some((bounds, wall));
        // Terminal caret at top-left cell in sheet coordinates.
        let caret = gpui::Bounds::new(point(px(12.), px(tab_bar + 38.)), gpui::size(px(10.), px(20.)));
        let projected = wall_project_bounds(surface, caret);
        if cfg!(not(native_metal)) {
            let span_x = 1. - 140. / 1600.;
            let span_y = 1. - 140. / 900.;
            assert!((f32::from(projected.origin.x) - (70. + 12. * span_x)).abs() < 0.05, "{projected:?}");
            assert!((f32::from(projected.origin.y) - (tab_bar + 70. + 38. * span_y)).abs() < 0.05, "{projected:?}");
            assert!((f32::from(projected.size.width) - 10. * span_x).abs() < 0.05, "{projected:?}");
            assert!((f32::from(projected.size.height) - 20. * span_y).abs() < 0.05, "{projected:?}");

            // Undocked visible bounds clamp to the drawn inset page [0..W, tab_bar..tab_bar+H].
            let (start, end) = wall_visible_bounds(
                surface,
                point(px(0.), px(tab_bar)),
                point(px(1600.), px(tab_bar + 900.)),
            );
            assert_eq!(start, point(px(0.), px(tab_bar)));
            assert_eq!(end, point(px(1600.), px(tab_bar + 900.)));

            // A left dock at x = 300 projects back to the exact sheet edge under x = 300.
            let (dock_start, _) = wall_visible_bounds(
                surface,
                point(px(300.), px(tab_bar)),
                point(px(1600.), px(tab_bar + 900.)),
            );
            let shown = wall.project(bounds, dock_start).unwrap();
            assert!((f32::from(shown.x) - 300.).abs() < 0.05, "{dock_start:?} -> {shown:?}");
        }
    }

    #[test]
    fn mobile_dock_hide_show_preserves_zoomed_out_off_center_canvas_across_modes() {
        use super::{FrameMode, Navigation, rebase_navigation_for_frame};
        use graffitty_scene_core::{
            glam::Vec2,
            main_detent::{fit_in_insets, view_center},
        };
        let area = [40., 42., 1280., 800.];
        let area_origin = Vec2::new(area[0], area[1]);
        let pane_rect = [area[0] + 160., area[1] + 80., 460., 340.];
        let all_rect = [area[0] - 200., area[1] - 120., 1680., 1040.];
        let viewport = [390., 760.];
        let vp = Vec2::from(viewport);
        let tab_bar = 42.;

        // Hide left sidebar -> show -> fold to rail -> open right sidebar -> hide -> restore.
        let inset_sequence = [
            [200., 0., 0., 36.],
            [0., 0., 0., 0.],
            [200., 0., 0., 36.],
            [48., 0., 0., 36.],
            [48., 160., 0., 36.],
            [0., 0., 0., 0.],
            [200., 0., 0., 36.],
        ];

        let scenarios: &[(FrameMode, [f32; 4], f32, Navigation)] = &[
            (
                FrameMode::Main,
                area,
                1.0,
                Navigation { scale: 0.45, offset: [118., -63.], departure_scale: None },
            ),
            (
                FrameMode::Main,
                area,
                1.0,
                Navigation { scale: 0.72, offset: [-92., 84.], departure_scale: None },
            ),
            (
                FrameMode::Main,
                area,
                1.0,
                Navigation { scale: 1.65, offset: [-140., -75.], departure_scale: None },
            ),
            // Pan-only excursion from Main must also preserve `is_pan_only()` across dock toggle.
            (
                FrameMode::Main,
                area,
                1.0,
                Navigation::default().panned(FrameMode::Main, 1., [64., -28.]),
            ),
            // Non-Main framing modes (`Pane`, `PaneOverview`, `All`) must keep their exact view.
            (FrameMode::Pane(7), pane_rect, 0.9, Navigation::default()),
            (
                FrameMode::Pane(7),
                pane_rect,
                0.9,
                Navigation { scale: 0.6, offset: [85., -44.], departure_scale: None },
            ),
            (FrameMode::PaneOverview(7), pane_rect, 0.3, Navigation::default()),
            (FrameMode::All, all_rect, 0.92, Navigation::default()),
        ];

        for &(mode, target, coverage, initial_nav) in scenarios {
            let was_pan_only = initial_nav.is_pan_only();
            let mut nav = initial_nav;
            let mut prev_insets = inset_sequence[0];
            let first_fit = fit_in_insets(viewport, prev_insets, area, target, coverage);
            let expected_view = nav.project(first_fit.0, first_fit.1, first_fit.2);
            let expected_center = view_center(
                expected_view.0,
                Vec2::new(expected_view.1, expected_view.2),
                area_origin,
                vp,
            );
            let mut prev_view = expected_view;

            for &next_insets in &inset_sequence[1..] {
                let new_fit = fit_in_insets(viewport, next_insets, area, target, coverage);
                nav = rebase_navigation_for_frame(
                    mode,
                    nav,
                    true,
                    viewport,
                    viewport,
                    tab_bar,
                    tab_bar,
                    area,
                    area,
                    prev_view,
                    prev_insets,
                    next_insets,
                    new_fit,
                )
                .expect("dock inset change must rebase non-Main navigation");
                let shown = nav.project(new_fit.0, new_fit.1, new_fit.2);
                assert!(
                    (shown.0 - expected_view.0).abs() < 1e-5
                        && (shown.1 - expected_view.1).abs() < 1e-3
                        && (shown.2 - expected_view.2).abs() < 1e-3,
                    "mode {mode:?} jumped on insets {prev_insets:?} -> {next_insets:?}: {shown:?} vs {expected_view:?}"
                );
                let center_now = view_center(shown.0, Vec2::new(shown.1, shown.2), area_origin, vp);
                assert!(
                    center_now.distance(expected_center) < 1e-3,
                    "canvas center jumped: {center_now:?} vs {expected_center:?}"
                );
                assert_eq!(nav.is_pan_only(), was_pan_only);
                prev_insets = next_insets;
                prev_view = shown;
            }
        }

        // Mobile landscape keyboard opens while compact_keyboard_bands hides the bottom band:
        // screen position (accounting for top bar shift) and zoom stay exact.
        let land_before = [760., 350.];
        let land_after = [760., 180.];
        let insets_before = [200., 0., 0., 36.];
        let insets_after = [200., 0., 0., 0.];
        let fit_before = fit_in_insets(land_before, insets_before, area, area, 1.0);
        let nav_before = Navigation { scale: 0.5, offset: [90., -30.], departure_scale: None };
        let view_before = nav_before.project(fit_before.0, fit_before.1, fit_before.2);
        let fit_after = fit_in_insets(land_after, insets_after, area, area, 1.0);
        let nav_after = rebase_navigation_for_frame(
            FrameMode::Main,
            nav_before,
            true,
            land_before,
            land_after,
            42.,
            0.,
            area,
            area,
            view_before,
            insets_before,
            insets_after,
            fit_after,
        )
        .unwrap();
        let view_after = nav_after.project(fit_after.0, fit_after.1, fit_after.2);
        assert!((view_after.0 - view_before.0).abs() < 1e-5);
        assert!((view_after.1 - view_before.1).abs() < 1e-3);
        // Tab bar folded from 42 to 0, so sheet-local y increases by +42 to keep screen y fixed.
        assert!((view_after.2 - (view_before.2 + 42.)).abs() < 1e-3);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RevealPlan {
    Keep,
    CancelMotion,
    ReturnToMain { animate_from: Option<(f32, f32, f32)> },
    Pan { navigation: Navigation, animate_from: Option<(f32, f32, f32)> },
}

#[allow(clippy::too_many_arguments)]
fn plan_reveal(
    framing: FrameMode,
    navigation: Navigation,
    area: [f32; 4],
    rect: [f32; 4],
    cursor: Option<[f32; 4]>,
    main: (f32, f32, f32),
    stable: (f32, f32, f32),
    shown: (f32, f32, f32),
    shown_viewport: [f32; 4],
    stable_viewport: [f32; 4],
    instant: bool,
) -> RevealPlan {
    let grown = [area[0] - 1., area[1] - 1., area[2] + 2., area[3] + 2.];
    // Compare sheet scales before world projection and before the readable
    // pane shortcut. A temporary typing zoom never changes this decision.
    if graffitty_scene_core::main_detent::near_main_zoom(stable.0, main.0) && encloses(grown, rect) {
        if framing == FrameMode::Main && navigation == Navigation::default() {
            return RevealPlan::Keep;
        }
        return RevealPlan::ReturnToMain { animate_from: (!instant).then_some(shown) };
    }
    if graffitty_workspace_core::navigation::reveal_delta(shown_viewport, rect, cursor, 24. / shown.0) == [0.; 2] {
        return RevealPlan::CancelMotion;
    }
    let delta = graffitty_workspace_core::navigation::reveal_delta(stable_viewport, rect, cursor, 24. / stable.0);
    if delta == [0.; 2] {
        return RevealPlan::CancelMotion;
    }
    let offset = [
        navigation.offset[0] - delta[0] * stable.0,
        navigation.offset[1] - delta[1] * stable.0,
    ];
    let next = navigation.panned(framing, navigation.scale, offset);
    RevealPlan::Pan { navigation: next, animate_from: (!instant).then_some(shown) }
}

fn encloses(outer: [f32; 4], inner: [f32; 4]) -> bool {
    (0..2).all(|a| inner[a] >= outer[a] && inner[a] + inner[a + 2] <= outer[a] + outer[a + 2])
}

#[cfg(test)]
mod layout_applied_tests {
    use super::{DockFrame, MainSize};
    use graffitty_protocol::layout::LayoutApplied;

    fn synced() -> MainSize {
        let mut size = MainSize::default();
        size.dock_frame = Some(DockFrame { viewport: gpui::size(gpui::px(1000.), gpui::px(632.)), insets: [0.; 4], tab_bar: 42., key_strip: 0. });
        size
    }

    #[test]
    fn dock_frame_reserves_touch_key_strip_at_bottom() {
        let frame = DockFrame {
            viewport: gpui::size(gpui::px(411.), gpui::px(490.)),
            insets: [0., 0., 0., 0.],
            tab_bar: 42.,
            key_strip: 36.,
        };
        assert_eq!(frame.area(), [0., 42., 411., 412.]);
    }

    #[test]
    fn driven_area_overrides_stale_server_area_for_its_tab_only() {
        let mut size = MainSize::default();
        let server = [0., 42., 411., 778.];
        let live = [0., 42., 411., 412.];
        assert_eq!(size.tab_area(1, Some(server)), Some(server));
        size.driven = Some((1, live));
        assert_eq!(size.tab_area(1, Some(server)), Some(live));
        assert_eq!(size.tab_area(2, Some(server)), Some(server));
    }

    #[test]
    fn fit_waits_for_a_conflicting_resize_but_accepts_only_the_target_layout() {
        let mut size = synced();
        let area = size.area().unwrap();
        let mut taller = area;
        taller[3] += 80.;
        size.record_offer(1, area, 5);
        size.request_claim(Some(1));
        assert!(size.offered.is_none());
        assert!(size.pending_resize_away_from(1, taller));
        assert!(!size.pending_resize_away_from(2, taller));
        assert!(!size.pending_resize_away_from(1, area));
        size.ticket = None;
        assert!(!size.pending_resize_away_from(1, taller));
        assert_eq!(size.layout_for_fit(2, area), None);
        assert_eq!(size.layout_for_fit(1, taller), None);
        assert_eq!(size.layout_for_fit(1, area), Some(5));
        size.record_offer(1, taller, 6);
        size.applied(LayoutApplied { edit: 5, revision: 9 });
        assert_eq!(size.layout_for_fit(1, taller), Some(6));
        size.applied(LayoutApplied { edit: 6, revision: 10 });
        assert!(size.pending_resize_away_from(1, area), "the resize reply is still outstanding");
        size.ticket = None;
        assert!(!size.pending_resize_away_from(1, area));
    }

    /// The hold ends on the acknowledgement of this window's own area edit,
    /// never on an older or another edit's.
    #[test]
    fn only_the_matching_acknowledgement_settles() {
        let mut size = synced();
        let area = size.area().unwrap();
        size.ticket = Some(5);
        size.layout = Some((5, 1, size.area().unwrap()));
        size.ticket = None; // the reply
        assert!(!size.settled(area), "the reply alone is not the reflow");
        size.applied(LayoutApplied { edit: 4, revision: 9 });
        assert!(!size.settled(area), "a stale acknowledgement");
        size.applied(LayoutApplied { edit: 6, revision: 9 });
        assert!(!size.settled(area), "another edit's acknowledgement");
        size.applied(LayoutApplied { edit: 5, revision: 9 });
        assert!(size.settled(area));
    }

    #[test]
    fn live_main_bounds_follow_both_sidebar_edges_during_a_pending_reflow() {
        let mut size = synced();
        let offered = [220., 42., 1060., 590.];
        size.record_offer(1, offered, 5);
        for side in 0..2 {
            for width in [180., 340., 260.] {
                let mut insets = [0.; 4];
                insets[side] = width;
                let frame = DockFrame {
                    viewport: gpui::size(gpui::px(1280.), gpui::px(632.)),
                    tab_bar: 42., key_strip: 0., insets,
                };
                size.driven = Some((1, frame.area()));
                assert_eq!(size.tab_area(1, Some(offered)), Some([insets[0], 42., 1280. - width, 590.]));
                assert!(!size.reflow_settled());
                assert_eq!(size.offered, Some((1, offered)));
            }
        }
    }

    /// A sidebar drag's next reflow waits for the reply and the
    /// `layout_applied` of the last one; a refused offer (main.rs clears
    /// `layout`) frees it too.
    #[test]
    fn a_drag_reflow_waits_for_the_last_offers_reply_and_layout() {
        let mut size = synced();
        assert!(size.reflow_settled(), "nothing outstanding");
        size.ticket = Some(5);
        size.layout = Some((5, 1, size.area().unwrap()));
        assert!(!size.reflow_settled(), "the offer awaits its reply");
        size.ticket = None;
        assert!(!size.reflow_settled(), "the reply alone is not the reflow");
        size.applied(LayoutApplied { edit: 4, revision: 9 });
        assert!(!size.reflow_settled(), "another edit's acknowledgement");
        size.applied(LayoutApplied { edit: 5, revision: 9 });
        assert!(size.reflow_settled());
        size.ticket = Some(6);
        size.layout = Some((6, 1, size.area().unwrap()));
        size.ticket = None;
        size.layout = None; // refused: no layout_applied follows
        assert!(size.reflow_settled());
    }

    /// Until the docks' new area has been offered, nothing is settled.
    #[test]
    fn an_area_not_yet_offered_is_not_settled() {
        let size = synced();
        let area = size.area().unwrap();
        assert!(!size.settled([area[0] + 200., area[1], area[2] - 200., area[3]]));
        assert!(size.settled(area), "no offer due: nothing to wait for");
        assert!(!MainSize::default().settled(area));
    }
}

#[cfg(test)]
mod pane_toggle_tests {
    use super::{FrameMode, Framed, Navigation, fit_endpoints, pane_toggle_target};

    const ID: u64 = 7;
    const REST: Framed = Framed {
        mode: FrameMode::Main,
        navigation: Navigation { scale: 1., offset: [0.; 2], departure_scale: None },
    };

    /// `toggle_pane_framing`, then `pane_fit_fallback` when the view already
    /// sat at the pane's fit.
    fn click(view: (Framed, Framed), already_fitted: bool) -> (Framed, Framed) {
        click_on(ID, view, already_fitted)
    }

    fn click_on(id: u64, view: (Framed, Framed), already_fitted: bool) -> (Framed, Framed) {
        let (shown, back) = view;
        let target = pane_toggle_target(shown.mode, shown.navigation, back.mode, id);
        let (mut shown, back) = fit_endpoints(shown, back, target);
        let fresh = target == FrameMode::Pane(id) && shown.mode == FrameMode::Pane(id) && view.0.mode != FrameMode::Pane(id);
        if fresh && already_fitted {
            shown.mode = FrameMode::PaneOverview(id);
        }
        (shown, back)
    }

    /// `_toggle_fit_frame` reverses only the same pane's toggle
    /// (`previous.key == key`). Returning from pane B's fit to pane A's 30 %
    /// view must not make A's next double-click show B's fit.
    #[test]
    fn a_fallback_view_left_by_another_panes_toggle_fits_its_own_pane() {
        const OTHER: u64 = 9;
        let fit = |id| Framed { mode: FrameMode::Pane(id), navigation: Navigation::default() };
        let overview = Framed { mode: FrameMode::PaneOverview(ID), ..REST };
        // A's first double-click at Main View lands on A's 30 % view.
        let view = click_on(ID, (REST, REST), true);
        assert_eq!(view, (overview, REST));
        // B's double-click fits B; the next one returns to A's 30 % view.
        let view = click_on(OTHER, view, false);
        assert_eq!(view, (fit(OTHER), overview));
        let view = click_on(OTHER, view, false);
        assert_eq!(view, (overview, fit(OTHER)));
        // Was: A's double-click swapped to B's fit. Graffitty fits A and
        // keeps this view as A's return.
        let view = click_on(ID, view, false);
        assert_eq!(view, (fit(ID), overview));
        let view = click_on(ID, view, false);
        assert_eq!(view.0, overview);
        // A's own fallback still reverses to the view it left (restore when
        // already fit is unchanged).
        let own = click_on(ID, (REST, REST), true);
        assert_eq!(click_on(ID, own, false).0, REST);
    }

    #[test]
    fn a_navigated_fallback_view_fits_the_pane_then_returns_to_it() {
        // Main View already shows the pane: the first click lands on the 30 % return view.
        let view = click((REST, REST), true);
        assert_eq!(view.0, Framed { mode: FrameMode::PaneOverview(ID), ..REST });
        // The user zooms and pans there.
        let custom = Navigation { scale: 0.6, offset: [40., 10.], departure_scale: None };
        let view = (Framed { navigation: custom, ..view.0 }, view.1);
        // Was: back to 30 %, then the custom view, never the pane.
        let view = click(view, false);
        assert_eq!(view.0, Framed { mode: FrameMode::Pane(ID), navigation: Navigation::default() });
        let view = click(view, false);
        assert_eq!(view.0, Framed { mode: FrameMode::PaneOverview(ID), navigation: custom });
        let view = click(view, false);
        assert_eq!(view.0.mode, FrameMode::Pane(ID));
    }

    /// #192: double-clicking a title from a zoomed-out view must reach the
    /// pane's fit (Main View when the pane spans it) on every other click,
    /// never toggle between two zoomed-out views. `_toggle_fit_frame`.
    #[test]
    fn repeated_title_double_clicks_from_a_zoomed_out_view_alternate_with_the_pane_fit() {
        let fit = Framed { mode: FrameMode::Pane(ID), navigation: Navigation::default() };
        let zoomed_out = |mode, scale| Framed { mode, navigation: Navigation { scale, offset: [30., -20.], departure_scale: None } };
        for start in [zoomed_out(FrameMode::Main, 0.5), zoomed_out(FrameMode::Main, 0.25), zoomed_out(FrameMode::Overview, 0.4)] {
            let mut view = (start, REST);
            for click_index in 0..6 {
                view = click(view, false);
                let expected = if click_index % 2 == 0 { fit } else { start };
                assert_eq!(view.0, expected, "click {click_index} from {start:?}");
            }
            // Zooming out by hand from the fit makes that the new return view.
            let view = click(view, false);
            assert_eq!(view.0, fit);
            let by_hand = Framed { navigation: Navigation { scale: 0.4, offset: [12., 8.], departure_scale: None }, ..fit };
            let view = click((by_hand, view.1), false);
            assert_eq!(view.0, fit, "a hand zoom-out from the fit fits again");
            let view = click(view, false);
            assert_eq!(view.0, by_hand);
            assert_eq!(click(view, false).0, fit);
        }
    }

    #[test]
    fn the_untouched_fallback_still_returns_and_reverses() {
        let fallback = click((REST, REST), true);
        assert_eq!(fallback.0.mode, FrameMode::PaneOverview(ID));
        // A second click, mid-flight or settled, returns to Main View.
        let back = click(fallback, false);
        assert_eq!(back.0, REST);
        // And the next one fits the pane again.
        assert_eq!(click(back, true).0.mode, FrameMode::PaneOverview(ID));
    }

    #[test]
    fn a_fresh_fit_returns_to_the_view_it_left() {
        let away = Framed {
            mode: FrameMode::Main,
            navigation: Navigation { scale: 0.5, offset: [0., 0.], departure_scale: None },
        };
        let fitted = click((away, REST), false);
        assert_eq!(fitted.0.mode, FrameMode::Pane(ID));
        assert_eq!(click(fitted, false).0, away);

        let panned = Navigation::default().panned(FrameMode::Main, 1., [40., 10.]);
        let fitted = click((Framed { navigation: panned, ..REST }, REST), false);
        assert_eq!(click(fitted, false).0.navigation, panned.as_chosen());
    }

    #[test]
    fn another_clients_main_claim_keeps_absolute_zoom_and_typing_intent() {
        use graffitty_scene_core::main_detent::{rebase_origin, should_return_to_main_on_typing};

        let old = [0., 0., 1000., 700.];
        let claimed = [0., 34., 480., 860.];
        let pan = Navigation::default().panned(FrameMode::Main, 1., [30., -12.]);
        let view = rebase_origin(pan.project(1., 0., 0.), old, claimed);
        let fit = (0.8, 308., 6.);
        for nav in [pan, pan.as_chosen()] {
            let moved = nav.rebased(FrameMode::Main, view, fit);
            let (zoom, x, y) = moved.project(fit.0, fit.1, fit.2);
            assert_eq!((zoom, x, y - claimed[1] * zoom), (1., 30., -12.));
            assert_eq!(
                should_return_to_main_on_typing(moved.is_pan_only(), false, claimed, [8., 42., 400., 350.]),
                nav.is_pan_only(),
            );
        }
    }

    #[test]
    fn typing_return_tracks_pan_only_departure_across_zoom_resize_and_restore() {
        use graffitty_scene_core::main_detent::should_return_to_main_on_typing;

        let main = [0., 0., 1000., 700.];
        let inside = [40., 40., 400., 300.];
        let outside = [1200., 40., 400., 300.];

        // 1) Pure pan from Main View is pan-only and returns when typing inside Main.
        let panned = Navigation::default().panned(FrameMode::Main, 1., [30., -12.]);
        assert!(panned.is_pan_only());
        assert!(should_return_to_main_on_typing(panned.is_pan_only(), false, main, inside));
        assert!(!should_return_to_main_on_typing(panned.is_pan_only(), false, main, outside));

        // 2) Zooming out then back to Main's exact scale stays a chosen view, even after another
        // pan.
        let zoomed_out = panned.transformed(FrameMode::Main, 0.5, 0.5, [15., -6.]);
        assert!(!zoomed_out.is_pan_only());
        let zoomed_back = zoomed_out.transformed(FrameMode::Main, 2.0, 1.0, [30., -12.]);
        assert_eq!(zoomed_back.scale(), 1.0);
        assert!(!zoomed_back.is_pan_only());
        let panned_after_zoom = zoomed_back.panned(FrameMode::Main, 1.0, [50., -12.]);
        assert!(!panned_after_zoom.is_pan_only());
        assert!(!should_return_to_main_on_typing(panned_after_zoom.is_pan_only(), false, main, inside));

        // 3) Panning inside deliberate Overview stays chosen even at Main's zoom.
        let overview_pan = Navigation::default().panned(FrameMode::Overview, 1.0, [40., 20.]);
        assert!(!overview_pan.is_pan_only());

        // A resize changes relative scale. Interrupting a reveal at that scale keeps the pan.
        let old_fit = (1.0, 0., 0.);
        let new_fit = (0.7, 100., 20.);
        let shown = panned.project(old_fit.0, old_fit.1, old_fit.2);
        let after_resize = panned.rebased(FrameMode::Main, shown, new_fit);
        let scale = after_resize.scale();
        assert!(after_resize.interrupted(FrameMode::Main, scale, [7., 3.]).is_pan_only());
        assert!(!after_resize.interrupted(FrameMode::Main, 1., [7., 3.]).is_pan_only());
        assert!(!Navigation::default().interrupted(FrameMode::Main, 1., [7., 3.]).is_pan_only());
        assert!((after_resize.scale() - 1.0).abs() > 0.1);
        assert!(after_resize.is_pan_only());
        assert!(should_return_to_main_on_typing(after_resize.is_pan_only(), false, main, inside));

        // 5) Restoring a saved Overview at Main's zoom with pan_only=false stays chosen,
        // whereas pan_only=true keeps its exact restored scale and returns on typing.
        let restored_chosen = Navigation::preserving((1.0, 30., 0.), old_fit).as_chosen();
        assert_eq!(restored_chosen.scale(), 1.0);
        assert!(!restored_chosen.is_pan_only());
        let restored_pan = Navigation::preserving((0.75, 30., 0.), old_fit).as_pan_only();
        assert_eq!(restored_pan.scale(), 0.75);
        assert!(restored_pan.is_pan_only());
    }

    /// Lines 41-64: Fit to Main View toggles cleanly between a manually
    /// navigated overview and Main across 6+1+1 rapid presses, and a fresh
    /// manual zoom updates the return endpoint.
    #[test]
    fn rapid_fit_to_main_toggles_preserve_custom_overview_and_main_endpoints() {
        let custom = Framed {
            mode: FrameMode::Main,
            navigation: Navigation { scale: 0.7, offset: [25., -15.], departure_scale: None },
        };
        let (shown, back) = fit_endpoints(custom, REST, FrameMode::Main);
        assert_eq!((shown, back), (REST, custom), "first Fit Main lands on Main");
        let (shown, back) = fit_endpoints(shown, back, FrameMode::Main);
        assert_eq!((shown, back), (custom, REST), "repeating Fit Main restores custom overview");

        let mut pair = (shown, back);
        for press in 1..=6 {
            pair = fit_endpoints(pair.0, pair.1, FrameMode::Main);
            let expected = if press % 2 == 1 { REST } else { custom };
            assert_eq!(pair.0, expected, "rapid Fit Main press {press}");
        }
        // Seventh rapid press reaches Main; eighth reverses back to custom overview.
        pair = fit_endpoints(pair.0, pair.1, FrameMode::Main);
        assert_eq!(pair.0, REST, "seventh rapid press reaches Main");
        pair = fit_endpoints(pair.0, pair.1, FrameMode::Main);
        assert_eq!(pair.0, custom, "eighth press returns to custom overview");

        // Fresh manual navigation becomes the new return endpoint for FitToPane.
        let custom2 = Framed {
            mode: FrameMode::Main,
            navigation: Navigation { scale: 0.7, offset: [-40., 18.], departure_scale: None },
        };
        let to_pane = click((custom2, REST), false);
        assert_eq!(to_pane.0.mode, FrameMode::Pane(ID));
        assert_eq!(click(to_pane, false).0, custom2, "reversing returns to the new manual view");
    }

    /// Lines 29-38 on the keyboard `FitToPane` (`begin_requested_fit`) path:
    /// for a single pane spanning Main, 6 rapid mid-flight toggles (0.07 s
    /// apart) + 7th + 8th preserve the original 30 % `PaneOverview` and `Main`
    /// endpoints without capturing intermediate projections (because `stable`
    /// comes from `previous_framing`).
    #[test]
    fn rapid_keyboard_fit_to_pane_from_single_main_pane_preserves_fallback_and_main_endpoints() {
        use super::{FitMotion, already_fitted};
        use std::time::Duration;

        let main_proj = (1., 0., 0.);
        let fallback_proj = (0.3, 350., 245.);
        let center = [500., 350.];
        let project_mode = |framed: Framed| -> (f32, f32, f32) {
            let base = match framed.mode {
                FrameMode::Main | FrameMode::Pane(ID) => main_proj,
                FrameMode::PaneOverview(ID) => fallback_proj,
                _ => unreachable!(),
            };
            framed.navigation.project(base.0, base.1, base.2)
        };

        let mut pair = (REST, REST);
        let mut motion: Option<FitMotion> = None;
        let press_keyboard = |pair: &mut (Framed, Framed), motion: &mut Option<FitMotion>, dt_ms: u64| {
            let shown_before = match motion.as_mut() {
                Some(m) => {
                    let target = project_mode(pair.0);
                    m.tick(m.began() + Duration::from_millis(dt_ms));
                    m.project(target, center)
                }
                None => project_mode(pair.0),
            };
            let target = pane_toggle_target(pair.0.mode, pair.0.navigation, pair.1.mode, ID);
            let prev_mode = pair.0.mode;
            let (mut next_shown, next_back) = fit_endpoints(pair.0, pair.1, target);
            let fresh = target == FrameMode::Pane(ID) && next_shown.mode == FrameMode::Pane(ID) && prev_mode != FrameMode::Pane(ID);
            if fresh {
                // `begin_requested_fit` computes `stable` from `previous_framing` / `previous_navigation`.
                let stable = project_mode(next_back);
                if already_fitted(stable, project_mode(next_shown)) {
                    next_shown.mode = FrameMode::PaneOverview(ID);
                }
            }
            *pair = (next_shown, next_back);
            *motion = Some(FitMotion::new(shown_before));
        };

        for _ in 0..6 {
            press_keyboard(&mut pair, &mut motion, 70);
        }
        // Seventh rapid press settles on the original 30 % fallback endpoint.
        press_keyboard(&mut pair, &mut motion, 70);
        assert_eq!(pair.0.mode, FrameMode::PaneOverview(ID), "seventh rapid press keeps 30 % fallback");
        assert_eq!(project_mode(pair.0), fallback_proj);
        // Eighth press returns to Main.
        press_keyboard(&mut pair, &mut motion, 400);
        assert_eq!(pair.0, REST, "eighth press returns to Main");
        assert_eq!(project_mode(pair.0), main_proj);
    }
}

#[cfg(test)]
mod area_anchor_tests {
    use super::{FrameMode, MainSize, Navigation, area_change_keeps_camera};
    use graffitty_scene_core::main_detent::rebase_origin;

    const TAB: u64 = 3;
    const VIEWPORT: [f32; 2] = [1200., 760.];

    /// Centre Main in a viewport without docks.
    fn main_fit(area: [f32; 4]) -> (f32, f32, f32) {
        let scale = (VIEWPORT[0] / area[2]).min(VIEWPORT[1] / area[3]);
        (scale, (VIEWPORT[0] - area[2] * scale) / 2., (VIEWPORT[1] - area[3] * scale) / 2.)
    }

    fn screen((scale, x, y): (f32, f32, f32), area: [f32; 4], p: [f32; 2]) -> [f32; 2] {
        [x + (p[0] - area[0]) * scale, y + (p[1] - area[1]) * scale]
    }

    /// A pan ends the local claim before the server acknowledges it.
    #[test]
    fn leaving_main_mid_claim_keeps_the_canvas_on_screen() {
        let server = [0., 0., 1000., 700.];
        let driven = [0., 34., 1200., 726.];
        let mut main_size = MainSize { driven: Some((TAB, driven)), ..Default::default() };
        assert_eq!(main_size.tab_area(TAB, Some(server)), Some(driven));
        main_size.driven = None;
        assert_eq!(main_size.tab_area(TAB, Some(server)), Some(server));
        assert!(!main_size.other_owners.contains(&TAB));
        assert!(area_change_keeps_camera(FrameMode::Main), "an unowned area change must anchor too");

        let pan = Navigation::default().panned(FrameMode::Main, 1., [30., -12.]);
        let (scale, x, y) = main_fit(driven);
        let shown = pan.project(scale, x, y);
        let fit = main_fit(server);
        let rebased = pan.rebased(FrameMode::Main, rebase_origin(shown, driven, server), fit);
        let after = rebased.project(fit.0, fit.1, fit.2);
        let unanchored = pan.project(fit.0, fit.1, fit.2);
        let mut moved = 0.;
        for p in [[0., 0.], [500., 350.], [1180., 740.], [-300., 900.]] {
            let [bx, by] = screen(shown, driven, p);
            let [ax, ay] = screen(after, server, p);
            assert!((ax - bx).abs() < 1e-2 && (ay - by).abs() < 1e-2, "{p:?}: {:?} -> {:?}", [bx, by], [ax, ay]);
            let [ux, uy] = screen(unanchored, server, p);
            moved = f32::max(moved, (ux - bx).abs().max((uy - by).abs()));
        }
        // Without the rebase the whole canvas jumps.
        assert!(moved > 20., "unanchored view moved only {moved}px");
        assert!(rebased.is_pan_only());
        assert!(!pan.as_chosen().rebased(FrameMode::Main, rebase_origin(shown, driven, server), fit).is_pan_only());
    }

    #[test]
    fn only_main_framing_is_relative_to_mains_area() {
        for framing in [FrameMode::Pane(1), FrameMode::PaneOverview(1), FrameMode::All, FrameMode::Overview] {
            assert!(!area_change_keeps_camera(framing), "{framing:?}");
        }
    }
}

#[cfg(test)]
mod main_view_outline_tests {
    use super::main_view_outline_quad;
    use gpui::{BorderStyle, Bounds, QuadComposite, Rgba, point, px, rgb, size};

    #[test]
    fn main_view_outline_keeps_fractional_stroke_and_linear_light_tint() {
        let bounds = Bounds::new(point(px(415.37), px(264.27)), size(px(468.16), px(273.6)));
        let tint = rgb(0x8ecaff);
        let transparent_tint = Rgba { a: 0., ..tint };

        // Live wgpu frame: fractional width (no 1 dp floor) and LinearLight composite.
        for scale in [0.38_f32, 0.18_f32] {
            let live = main_view_outline_quad(bounds, scale, true, true);
            assert_eq!(live.bounds, bounds);
            assert_eq!(live.border_widths.top, px(4. * scale));
            assert_eq!(live.border_widths.left, px(4. * scale));
            assert_eq!(live.border_style, BorderStyle::Solid);
            assert_eq!(live.border_color, tint.into());
            assert_eq!(live.background, gpui::linear_light_fill(transparent_tint));
            assert!(live.background.composite == QuadComposite::LinearLight);
            assert!(live.background.is_transparent());
        }

        // Transition capture (!linear): normal sRGB composite with transparent tint RGB
        // (not transparent_black, which darkens the inner AA edge in fs_quad).
        let transition = main_view_outline_quad(bounds, 0.38, false, true);
        assert_eq!(transition.background, transparent_tint.into());
        assert_ne!(transition.background, gpui::transparent_black().into());
        assert!(transition.background.composite == QuadComposite::Normal);

        // Non-wgpu renderers stay on normal composite.
        let native = main_view_outline_quad(bounds, 0.38, true, false);
        assert!(native.background.composite == QuadComposite::Normal);
    }

    /// Main View boundary visibility across startup Main View, Overview,
    /// return to Main, 1.5x zoomed navigation, same-zoom (+100, 0) panning,
    /// and matching both Main pan and zoom.
    #[test]
    fn main_boundary_visibility_transitions_across_overview_main_zoom_pan_and_exact_navigation_return() {
        use super::{DockFrame, FrameMode, Navigation};
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_workspace_core::navigation::main_boundary_visible;

        let area = DockFrame {
            viewport: size(px(1280.), px(800.)),
            insets: [0.; 4],
            tab_bar: 34.,
            key_strip: 0.,
        }
        .area();
        assert_eq!(area, [0., 34., 1280., 766.]);
        let main = fit_in_insets([1280., 766.], [0.; 4], area, area, 1.);
        let main_rect = [main.1, main.2, area[2] * main.0, area[3] * main.0];
        let boundary_visible = |view: (f32, f32, f32)| {
            main_boundary_visible([view.1, view.2, area[2] * view.0, area[3] * view.0], main_rect)
        };

        // Startup Main View keeps the border hidden.
        let rest = Navigation::default();
        assert!(!boundary_visible(rest.project(main.0, main.1, main.2)));

        // Zooming out to Overview reveals the Main View border.
        let overview = fit_in_insets([1280., 766.], [0.; 4], area, area, 0.8);
        assert!(boundary_visible(overview));

        // Returning to Main View hides the border again.
        assert!(!boundary_visible(rest.project(main.0, main.1, main.2)));

        // Zoomed-in navigation (1.5x Main zoom) shows the border.
        let zoomed = rest.transformed(FrameMode::Main, 1.5, 1.5, [0., 0.]);
        assert!(boundary_visible(zoomed.project(main.0, main.1, main.2)));

        // Same-zoom panning (+100, 0) shows the border.
        let panned = rest.panned(FrameMode::Main, 1.0, [100., 0.]);
        assert!(boundary_visible(panned.project(main.0, main.1, main.2)));

        // Matching both Main pan and zoom hides the border even after navigation.
        let matched = panned.panned(FrameMode::Main, 1.0, [0., 0.]);
        assert!(!boundary_visible(matched.project(main.0, main.1, main.2)));
    }

    #[test]
    fn letterboxed_main_boundary_depends_on_both_pan_and_zoom_with_subpixel_tolerance() {
        use super::Navigation;
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_workspace_core::navigation::main_boundary_visible;

        let area = [0.0_f32, 34., 1280., 766.];
        let main = fit_in_insets([800., 600.], [0.; 4], area, area, 1.);
        assert!(
            (main.0 - 1.0).abs() > 0.01,
            "letterboxed Main uses its actual fitted zoom ({}), not 1.0",
            main.0
        );
        let main_rect = [main.1, main.2, area[2] * main.0, area[3] * main.0];
        let boundary_visible = |view: (f32, f32, f32)| {
            main_boundary_visible([view.1, view.2, area[2] * view.0, area[3] * view.0], main_rect)
        };
        let posed = |zoom: f32, offset: [f32; 2]| {
            let ox = main.1 + area[2] * (main.0 - zoom) * 0.5 - offset[0] * zoom;
            let oy = main.2 + area[3] * (main.0 - zoom) * 0.5 - offset[1] * zoom;
            Navigation::preserving((zoom, ox, oy), main).project(main.0, main.1, main.2)
        };

        for offset in [[0., 0.], [4., 0.], [-4., 0.], [0., 4.], [0., -4.]] {
            for factor in [0.99_f32, 1.0, 1.01, 1.5] {
                let expected = offset != [0., 0.] || factor != 1.0;
                assert_eq!(
                    boundary_visible(posed(main.0 * factor, offset)),
                    expected,
                    "offset={offset:?}, factor={factor}: outline hides only when both pan and zoom match Main"
                );
            }
        }

        // Subpixel pan at the fitted zoom, subpixel scale drift, and FP noise all hide the outline.
        assert!(
            !boundary_visible(posed(main.0, [0.75 / main.0, -0.5 / main.0])),
            "subpixel pan at fitted zoom hides the outline"
        );
        assert!(
            !boundary_visible(posed(main.0 + 0.5 / 1280., [0., 0.])),
            "subpixel scale drift at fitted zoom hides the outline"
        );
        assert!(
            !boundary_visible(posed(main.0 * (1. + 1e-6), [1e-4, 0.])),
            "floating-point noise does not flicker the outline"
        );

        // Rest Main navigation never exposes a stale frame.
        assert_eq!(Navigation::default().project(main.0, main.1, main.2), main);
        assert!(!boundary_visible(Navigation::default().project(main.0, main.1, main.2)));
    }
}

#[cfg(test)]
mod main_claim_tests {
    use super::{ActivityEffect, MAIN_ACTIVITY_INTERVAL, MainSize, SizeOwner};
    use std::time::{Duration, Instant};

    const FIT: [f32; 4] = [0., 34., 1280., 766.];
    const OTHER_AREA: [f32; 4] = [0., 34., 420., 800.];
    const RESIZED: [f32; 4] = [0., 34., 1440., 866.];

    #[test]
    fn pending_tiling_edit_blocks_capture_before_the_first_size_offer() {
        let ms = MainSize::default();
        assert!(!ms.arrival_layout_ready(1, true));
        assert!(ms.arrival_layout_ready(1, false));
    }

    #[test]
    fn arrival_needs_its_own_claim_layout_and_topology_in_either_order() {
        for topology_first in [true, false] {
            let mut ms = MainSize::default();
            ms.topology_received(7);
            ms.record_offer(1, FIT, 41);
            assert!(!ms.arrival_layout_ready(1, false));
            assert!(ms.arrival_layout_ready(2, false));
            if topology_first { ms.topology_received(8); }
            ms.ticket = None;
            ms.acknowledge_offer(8);
            assert!(!ms.arrival_layout_ready(1, false));
            ms.applied(graffitty_protocol::layout::LayoutApplied { edit: 41, revision: 8 });
            assert_eq!(ms.arrival_layout_ready(1, false), topology_first);
            ms.topology_received(8);
            assert!(ms.arrival_layout_ready(1, false));
        }
    }

    #[test]
    fn confirmation_needs_full_geometry_in_either_delivery_order() {
        for topology_first in [true, false] {
            let mut ms = MainSize::default();
            ms.presented = Some((1, "t1".into()));
            ms.topology_received(7);
            ms.record_offer(1, FIT, 41);
            if topology_first { ms.topology_received(8); }
            assert!(!ms.can_resize_pane(1));
            ms.ticket = None;
            ms.acknowledge_offer(8);
            if !topology_first {
                assert!(!ms.can_resize_pane(1));
                assert!(ms.can_resize_pane(2));
                assert_eq!(ms.note_activity(1, true, true, Instant::now()), ActivityEffect::None);
                ms.topology_received(7);
                assert!(!ms.can_resize_pane(1));
                ms.topology_received(8);
            }
            assert!(ms.can_resize_pane(1));
            assert!(ms.awaiting_geometry.is_empty());
        }
    }

    #[test]
    fn an_interrupted_fit_leaves_no_claim_for_a_later_return_to_main_view() {
        // Fit to Main View asks to claim; a pan interrupts the fit, so the
        // next frames present no Main View. Those frames drop the request:
        // a later wheel detent back into Main View claims nothing from the
        // client that owns the area.
        let mut ms = MainSize::default();
        ms.set_size_owner(1, SizeOwner::Other);
        ms.request_claim(Some(1));
        assert!(ms.follow.requested(1));
        assert!(!ms.should_offer(None, FIT, Some(OTHER_AREA), true), "navigated: nothing presented");
        assert!(!ms.follow.requested(1), "the abandoned fit's request is gone");
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true), "the detent's Main View takes nothing");
        // A request made in Main View still claims, as Fit to Main View does.
        ms.request_claim(Some(1));
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
    }

    #[test]
    fn typing_return_claims_once_on_main_arrival_and_never_in_overview() {
        let mut ms = MainSize::default();
        ms.set_size_owner(1, SizeOwner::Other);
        // While in Overview (nothing presented in Main View), input and frames never claim.
        assert_eq!(ms.note_activity(1, true, true, Instant::now()), ActivityEffect::None);
        assert!(!ms.should_offer(None, FIT, Some(OTHER_AREA), true));
        assert!(!ms.follow.requested(1));

        // Typing return requests a single claim; arriving in Main View offers it once.
        ms.request_claim(Some(1));
        assert!(ms.follow.requested(1));
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        ms.record_offer(1, FIT, 42);
        ms.ticket = None;
        ms.acknowledge_offer(8);
        ms.topology_received(8);
        assert!(!ms.follow.requested(1));

        // Repeated arrivals without another explicit claim never re-claim.
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(!ms.should_offer(Some(1), FIT, Some(FIT), true));
    }

    #[test]
    fn monitor_handoff_preserves_the_remote_frame_until_confirmed() {
        let mut ms = MainSize::default();
        assert!(!ms.claim_reassigned(1));
        ms.set_size_owner(1, SizeOwner::Other);
        assert!(ms.claim_reassigned(1));
        assert!(!ms.claim_reassigned(1));
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        ms.record_offer(1, FIT, 42);
        assert!(!ms.drives_tab(1));
        assert!(!ms.can_resize_pane(1));
        assert!(!ms.claim_reassigned(1));
        // Even a refused handoff returns an acknowledgement. Wait for its topology.
        ms.ticket = None;
        ms.acknowledge_offer(8);
        assert!(!ms.claim_reassigned(1));
        ms.topology_received(8);
        ms.set_size_owner(1, SizeOwner::Other);
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));

        // Clearing the peer flag alone must never stand in for a handoff.
        ms.other_owners.remove(&1);
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        ms.set_size_owner(1, SizeOwner::Other);
        assert!(ms.claim_reassigned(1), "the giving window may have left after the first offer");
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        assert!(ms.offered.is_none(), "the previous offer must not suppress the retry");
        ms.record_offer(1, FIT, 43);
        assert!(!ms.drives_tab(1));
        assert!(!ms.can_resize_pane(1));
        ms.ticket = None;
        ms.acknowledge_offer(9);
        ms.topology_received(9);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(ms.drives_tab(1));
        assert!(ms.can_resize_pane(1));
        assert!(!ms.should_offer(Some(1), FIT, Some(FIT), true));
    }

    #[test]
    fn passive_attach_and_resize_never_steal_another_clients_main_view() {
        let mut ms = MainSize::default();
        ms.set_size_owner(1, SizeOwner::Other);
        ms.presented = Some((1, "t1".into()));

        assert!(!ms.drives_tab(1), "never drive locally while another client owns the tab");
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true), "attaching must not steal from another client");
        assert!(!ms.should_offer(Some(1), RESIZED, Some(OTHER_AREA), true), "resizing must not steal from another client");
        assert!(!ms.drives_tab(1));
    }

    /// End-to-end ownership lifecycle: initial attach claims desktop fit;
    /// phone claim letterboxes desktop; active-phone retries stay refused;
    /// idle desktop resize (`1100x760`) retains phone's portrait area;
    /// discrete key input after quiet period reclaims Main View at the
    /// resized window's `window_fit_rect`.
    #[test]
    fn idle_resize_under_other_owner_stays_letterboxed_then_key_reclaims_resized_fit() {
        use super::DockFrame;

        const PORTRAIT: [f32; 4] = [0., 34., 412., 846.];
        let initial_fit = DockFrame {
            viewport: gpui::size(gpui::px(1280.), gpui::px(800.)),
            insets: [0.; 4],
            tab_bar: 34.,
            key_strip: 0.,
        }
        .area();
        let resized_fit = DockFrame {
            viewport: gpui::size(gpui::px(1100.), gpui::px(760.)),
            insets: [0.; 4],
            tab_bar: 34.,
            key_strip: 0.,
        }
        .area();
        assert_eq!(initial_fit, [0., 34., 1280., 766.]);
        assert_eq!(resized_fit, [0., 34., 1100., 726.]);
        assert_ne!(resized_fit, PORTRAIT);

        let t0 = Instant::now();
        let mut ms = MainSize::default();
        ms.presented = Some((1, "t1".into()));

        // 1) Initial attach claims desktop fit.
        assert!(ms.should_offer(Some(1), initial_fit, Some(initial_fit), true));
        ms.record_offer(1, initial_fit, 1);
        ms.ticket = None;
        ms.acknowledge_offer(1);
        ms.topology_received(1);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(ms.drives_tab(1));

        // 2) Phone claims PORTRAIT: desktop clears driven area and letterboxes without pushing back.
        ms.driven = Some((1, initial_fit));
        ms.set_size_owner(1, SizeOwner::Other);
        assert!(ms.driven.is_none());
        assert!(!ms.drives_tab(1));
        assert_eq!(ms.tab_area(1, Some(PORTRAIT)), Some(PORTRAIT));
        assert!(!ms.should_offer(Some(1), initial_fit, Some(PORTRAIT), true));

        // 3) Active phone hold: 3 discrete attempts declined keep owner Other and PORTRAIT.
        for attempt in 0..3_u64 {
            let at = t0 + Duration::from_millis(attempt * 200);
            assert_eq!(ms.note_activity(1, true, true, at), ActivityEffect::RequestClaim);
            assert!(ms.should_offer(Some(1), initial_fit, Some(PORTRAIT), true));
            ms.record_offer(1, initial_fit, 10 + attempt);
            ms.ticket = None;
            ms.settle_offer();
            assert!(!ms.drives_tab(1));
            assert_eq!(ms.tab_area(1, Some(PORTRAIT)), Some(PORTRAIT));
        }

        // 4) Idle desktop resizes to 1100x760 while phone owns the tab: stays letterboxed.
        assert!(
            !ms.should_offer(Some(1), resized_fit, Some(PORTRAIT), true),
            "idle resize must keep the phone's portrait area",
        );
        assert_eq!(ms.tab_area(1, Some(PORTRAIT)), Some(PORTRAIT));

        // 5) After phone's 3.1 s quiet period, discrete input reclaims at the resized window's fit.
        assert_eq!(
            ms.note_activity(1, true, true, t0 + Duration::from_millis(3100)),
            ActivityEffect::RequestClaim,
        );
        assert!(ms.should_offer(Some(1), resized_fit, Some(PORTRAIT), true));
        ms.record_offer(1, resized_fit, 20);
        ms.ticket = None;
        ms.acknowledge_offer(20);
        ms.topology_received(20);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(ms.drives_tab(1));
        assert!(ms.can_resize_pane(1));
        assert!(!ms.should_offer(Some(1), resized_fit, Some(resized_fit), true));
    }

    /// Rapid burst resizes followed by `[800x1100, 1400x700, 1280x800]`
    /// converge to each viewport's full Main area, reflow a single tiled pane
    /// centered within 4 px and filled within 20 px at zoom == 1.0 (no font
    /// scaling), yield more rows and fewer columns in portrait than
    /// landscape, and emit no repeat workspace offers once settled.
    #[test]
    fn burst_resize_and_aspect_ratio_reflow_settle_without_font_scaling_or_repeat_offers() {
        use super::DockFrame;
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_workspace_core::tiling::{TabLayout, Window as TilingWindow};

        let area_for = |w: f32, h: f32| {
            DockFrame {
                viewport: gpui::size(gpui::px(w), gpui::px(h)),
                insets: [0.; 4],
                tab_bar: 34.,
                key_strip: 0.,
            }
            .area()
        };

        let mut ms = MainSize::default();
        ms.presented = Some((1, "t1".into()));
        let mut server_area = area_for(1280., 800.);
        assert!(ms.should_offer(Some(1), server_area, Some(server_area), true));
        ms.record_offer(1, server_area, 1);
        ms.ticket = None;
        ms.acknowledge_offer(1);
        ms.topology_received(1);
        ms.set_size_owner(1, SizeOwner::SelfOwned);

        // 8-step resize burst while an earlier claim is in flight.
        let mut ticket = 10_u64;
        let mut first_burst = server_area;
        let mut last_burst = server_area;
        for step in 0..8_u32 {
            let burst = area_for(850. + step as f32 * 35., 1000. - step as f32 * 40.);
            if step == 0 {
                first_burst = burst;
            }
            last_burst = burst;
            assert!(ms.should_offer(Some(1), burst, Some(server_area), true));
            if ms.ticket.is_none() {
                ticket += 1;
                ms.record_offer(1, burst, ticket);
                // Repeated frames at the same burst size while pending do not re-offer.
                assert!(!ms.should_offer(Some(1), burst, Some(server_area), true));
            }
        }
        ms.ticket = None;
        ms.acknowledge_offer(ticket);
        ms.topology_received(ticket);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        server_area = first_burst;

        // After the in-flight burst offer settles, catch up to the final burst size and stop offering.
        assert!(ms.should_offer(Some(1), last_burst, Some(server_area), true));
        ticket += 1;
        ms.record_offer(1, last_burst, ticket);
        ms.ticket = None;
        ms.acknowledge_offer(ticket);
        ms.topology_received(ticket);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        server_area = last_burst;
        assert!(!ms.should_offer(Some(1), last_burst, Some(server_area), true));

        let mut layout = TabLayout::default();
        layout.enabled = true;
        layout.gap = Some(8.);
        layout.windows.push(TilingWindow::new("t1", server_area));

        let mut grids = Vec::new();
        for (w, h) in [(800., 1100.), (1400., 700.), (1280., 800.)] {
            let area = area_for(w, h);
            assert!(ms.should_offer(Some(1), area, Some(server_area), true));
            ticket += 1;
            ms.record_offer(1, area, ticket);
            ms.ticket = None;
            ms.acknowledge_offer(ticket);
            ms.topology_received(ticket);
            ms.set_size_owner(1, SizeOwner::SelfOwned);
            server_area = area;

            // Settled owner area must not generate repeated workspace edits.
            assert!(!ms.should_offer(Some(1), area, Some(server_area), true));
            assert!(!ms.should_offer(Some(1), area, Some(server_area), true));

            // Single tiled pane reflows from its prior rect, fills the available area within 20 px, and stays centered within 4 px.
            let pane = layout.arrange(area)["t1"];
            assert!(pane[2] >= area[2] - 20. && pane[3] >= area[3] - 20., "pane {pane:?} area {area:?}");
            let center_err = ((pane[0] + pane[2] * 0.5) - (area[0] + area[2] * 0.5))
                .hypot((pane[1] + pane[3] * 0.5) - (area[1] + area[3] * 0.5));
            assert!(center_err < 4., "pane center drifted by {center_err} px");

            // Main View fit stays at 1.0x zoom (text reflows without scaling font metrics).
            let fit = fit_in_insets([w, h - 34.], [0.; 4], area, area, 1.);
            assert!((fit.0 - 1.0).abs() < 1e-5, "expected 1.0x fit zoom, got {}", fit.0);

            // Fixed cell metrics (9x18 logical px) reflow columns and rows with window aspect.
            grids.push(((pane[2] / 9.).floor() as u32, (pane[3] / 18.).floor() as u32));
        }

        // Portrait (800x1100) has more rows and fewer columns than landscape (1400x700).
        assert!(grids[0].1 > grids[1].1 && grids[0].0 < grids[1].0, "grids={grids:?}");
    }

    /// An idle 1260x780 desktop observing an external phone claim `[0, 35,
    /// 412, 290]` keeps the peer's area without re-claiming, centers it
    /// within 6 px of the desktop body, and encloses all four projected
    /// corners inside the viewport.
    #[test]
    fn idle_desktop_centers_and_encloses_external_phone_area_claim_without_reclaiming() {
        use super::DockFrame;
        use graffitty_scene_core::main_detent::fit_in_insets;

        const DESKTOP_W: f32 = 1260.;
        const DESKTOP_H: f32 = 780.;
        const TAB_BAR: f32 = 34.;
        const PHONE: [f32; 4] = [0., 35., 412., 290.];

        let desktop_area = DockFrame {
            viewport: gpui::size(gpui::px(DESKTOP_W), gpui::px(DESKTOP_H)),
            insets: [0.; 4],
            tab_bar: TAB_BAR,
            key_strip: 0.,
        }
        .area();
        let body = [DESKTOP_W, DESKTOP_H - TAB_BAR];

        let mut ms = MainSize::default();
        ms.presented = Some((1, "t1".into()));
        assert!(ms.should_offer(Some(1), desktop_area, Some(desktop_area), true));
        ms.record_offer(1, desktop_area, 1);
        ms.ticket = None;
        ms.acknowledge_offer(1);
        ms.topology_received(1);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        ms.driven = Some((1, desktop_area));

        // External phone peer claims `[0, 35, 412, 290]` while desktop is idle.
        ms.set_size_owner(1, SizeOwner::Other);
        assert!(!ms.drives_tab(1));
        assert_eq!(ms.tab_area(1, Some(PHONE)), Some(PHONE));
        assert!(!ms.should_offer(Some(1), desktop_area, Some(PHONE), true));

        // Project phone area into desktop viewport body and verify centering and non-clipping.
        let fit = fit_in_insets(body, [0.; 4], PHONE, PHONE, 1.);
        let project = |p: [f32; 2]| [fit.1 + (p[0] - PHONE[0]) * fit.0, fit.2 + (p[1] - PHONE[1]) * fit.0];
        let phone_center = project([PHONE[0] + PHONE[2] * 0.5, PHONE[1] + PHONE[3] * 0.5]);
        let expected_center = [body[0] * 0.5, body[1] * 0.5];
        let drift = (phone_center[0] - expected_center[0]).hypot(phone_center[1] - expected_center[1]);
        assert!(drift <= 6., "phone center {phone_center:?} drifted {drift} px from {expected_center:?}");

        let tl = project([PHONE[0], PHONE[1]]);
        let br = project([PHONE[0] + PHONE[2], PHONE[1] + PHONE[3]]);
        assert!(
            tl[0] >= -0.01 && tl[1] >= -0.01 && br[0] <= body[0] + 0.01 && br[1] <= body[1] + 0.01,
            "projected phone rect {tl:?}..{br:?} clipped outside body {body:?}",
        );
    }

    #[test]
    fn discrete_input_claims_and_retries_after_decline_while_continuous_input_only_holds() {
        let mut ms = MainSize::default();
        let t0 = Instant::now();
        ms.set_size_owner(1, SizeOwner::Other);
        ms.presented = Some((1, "t1".into()));
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));

        // Continuous input (scroll/drag/pinch) on a non-owner never steals mid-gesture.
        assert_eq!(ms.note_activity(1, false, true, t0), ActivityEffect::None);
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));

        // Discrete press/key requests a claim even when another client owns the tab.
        assert_eq!(ms.note_activity(1, true, true, t0), ActivityEffect::RequestClaim);
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        ms.record_offer(1, FIT, 41);

        // Further input while the claim is in flight does not duplicate it.
        assert_eq!(ms.note_activity(1, true, true, t0 + Duration::from_millis(50)), ActivityEffect::None);

        // Server declines the claim (other client still active within 3 s): ticket clears,
        // owner stays Other, and subsequent discrete input retries the handoff.
        ms.ticket = None;
        ms.settle_offer();
        assert!(!ms.drives_tab(1), "declined claim keeps the current owner's frame");
        assert!(!ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true), "no passive retry without new input");
        assert_eq!(ms.note_activity(1, true, true, t0 + Duration::from_secs(4)), ActivityEffect::RequestClaim);
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        ms.record_offer(1, FIT, 42);

        // A stale revision conflict re-arms the explicit claim automatically against the new revision.
        ms.ticket = None;
        ms.retry_conflict();
        assert!(ms.should_offer(Some(1), FIT, Some(OTHER_AREA), true), "revision conflict retries explicit claim");
        ms.record_offer(1, FIT, 43);

        // Server accepts: ownership transfers to SelfOwned and stops claiming.
        ms.ticket = None;
        ms.settle_offer();
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(ms.drives_tab(1));
        assert!(!ms.should_offer(Some(1), FIT, Some(FIT), true));
    }

    #[test]
    fn owner_input_refreshes_hold_with_throttle_and_overview_or_follow_server_block() {
        let mut ms = MainSize::default();
        let t0 = Instant::now();
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        ms.presented = Some((1, "t1".into()));

        ms.follow.claimed();
        // Owner refreshes active hold on both discrete and continuous input, throttled to 1 s.
        assert_eq!(ms.note_activity(1, true, true, t0), ActivityEffect::RefreshHold);
        assert_eq!(ms.note_activity(1, false, true, t0 + Duration::from_millis(200)), ActivityEffect::None);
        assert_eq!(ms.note_activity(1, false, true, t0 + MAIN_ACTIVITY_INTERVAL), ActivityEffect::RefreshHold);
        assert!(!ms.should_offer(Some(1), FIT, Some(FIT), true), "owner does not re-claim when area matches");

        // Follow Server blocks both holds and claims.
        assert_eq!(ms.note_activity(1, true, false, t0 + Duration::from_secs(5)), ActivityEffect::None);
        assert!(!ms.should_offer(Some(1), RESIZED, Some(FIT), false));

        // Overview still reports the tab to allow floating pane resizes.
        ms.presented = Some((1, String::new()));
        assert_eq!(ms.note_activity(1, true, true, t0 + Duration::from_secs(5)), ActivityEffect::None);
        assert!(ms.can_resize_pane(1));
        // A hidden tab also blocks holds and claims.
        ms.presented = None;
        assert_eq!(ms.note_activity(1, true, true, t0 + Duration::from_secs(5)), ActivityEffect::None);
        assert!(!ms.should_offer(None, FIT, Some(FIT), true));
    }

    #[test]
    fn own_vacated_claim_reclaims_but_other_clients_departure_does_not() {
        // Own claim vacated (SelfOwned -> None) is resumed via held_claim.
        let mut own = MainSize::default();
        own.presented = Some((1, "t1".into()));
        assert!(own.should_offer(Some(1), FIT, Some(OTHER_AREA), true), "initial attach claims unclaimed tab");
        own.record_offer(1, FIT, 1);
        own.ticket = None;
        own.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(!own.should_offer(Some(1), FIT, Some(FIT), true));
        own.set_size_owner(1, SizeOwner::None);
        assert!(own.should_offer(Some(1), FIT, Some(FIT), true), "vacated own claim is resumed");

        // Another client takes tab (Other), then disconnects (None): stay put until input/resize.
        let mut yielded = MainSize::default();
        yielded.presented = Some((1, "t1".into()));
        assert!(yielded.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        yielded.record_offer(1, FIT, 1);
        yielded.ticket = None;
        yielded.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(!yielded.should_offer(Some(1), FIT, Some(FIT), true));
        yielded.driven = Some((1, FIT));
        yielded.set_size_owner(1, SizeOwner::Other);
        assert!(yielded.driven.is_none(), "newer owner clears local driven area immediately");
        assert!(!yielded.should_offer(Some(1), FIT, Some(OTHER_AREA), true));
        yielded.set_size_owner(1, SizeOwner::None);
        assert!(!yielded.should_offer(Some(1), FIT, Some(OTHER_AREA), true), "other client's departure hands nothing over");

        // Explicit tab switch to a tab owned by another client claims it.
        yielded.set_size_owner(2, SizeOwner::Other);
        assert!(yielded.should_offer(Some(2), FIT, Some(OTHER_AREA), true));
    }

    #[test]
    fn resizing_or_refitting_docks_without_a_hold_offers_each_new_main_area_once() {
        let area = |width, left| super::DockFrame {
            viewport: gpui::size(gpui::px(width), gpui::px(800.)),
            insets: [left, 0., 0., 28.], tab_bar: 32., key_strip: 0.,
        }.area();
        for (old_left, width, left, delta) in [
            (240., 1480., 240., 200.),
            (240., 1280., 0., 240.),
            (0., 1280., 240., -240.),
            (240., 1280., 120., 120.),
        ] {
            let mut ms = MainSize::default();
            let before = area(1280., old_left);
            assert!(ms.should_offer(Some(1), before, Some(before), true));
            ms.record_offer(1, before, 1);
            ms.ticket = None;
            ms.set_size_owner(1, SizeOwner::SelfOwned);
            let next = area(width, left);
            assert_eq!(next, [left, 32., before[2] + delta, before[3]]);
            assert!(ms.should_offer(Some(1), next, Some(before), true));
            ms.record_offer(1, next, 2);
            assert!(!ms.should_offer(Some(1), next, Some(before), true));
            ms.ticket = None;
            assert!(!ms.should_offer(Some(1), next, Some(next), true));
        }
    }

    #[test]
    fn zoomed_out_dock_toggle_does_not_reclaim_shared_layout_until_returning_to_main() {
        use super::DockFrame;
        let viewport = gpui::size(gpui::px(1280.), gpui::px(800.));
        let shown_insets = [240., 0., 0., 28.];
        let hidden_insets = [0.; 4];
        let area_for = |insets: [f32; 4]| DockFrame { viewport, insets, tab_bar: 32., key_strip: 0. }.area();
        let shown = area_for(shown_insets);
        let hidden = area_for(hidden_insets);
        assert_ne!(shown, hidden);

        let mut ms = MainSize::default();
        assert!(ms.should_offer(Some(1), shown, Some(shown), true), "initial Main View attach claims tab");
        ms.record_offer(1, shown, 1);
        ms.ticket = None;
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(!ms.should_offer(Some(1), shown, Some(shown), true));

        // Zoom out and toggle side panels: the held layout keeps offering the
        // pre-toggle Main View area (even across round-trips), so nothing reclaims
        // or reflows the shared layout under the zoomed-out view.
        ms.hold_layout(true, shown_insets, Some(1));
        let held_hidden = area_for(ms.layout_insets(hidden_insets, true, Some(1)));
        assert_eq!(held_hidden, shown, "hiding side panels while zoomed out keeps pre-toggle Main View area");
        assert!(!ms.should_offer(Some(1), held_hidden, Some(shown), true), "pre-toggle area never reclaims");
        assert!(!ms.should_offer(None, held_hidden, None, true));

        // Toggling back keeps the original pre-toggle hold.
        ms.hold_layout(true, hidden_insets, Some(1));
        assert_eq!(area_for(ms.layout_insets(shown_insets, true, Some(1))), shown);
        assert_eq!(area_for(ms.peek_layout_insets(hidden_insets, true, Some(1))), shown);
        assert_eq!(ms.tab_area(1, Some(shown)), Some(shown), "zoomed-out view keeps server area intact");

        // Another tab never inherits the held area.
        let mut other_tab = MainSize::default();
        other_tab.hold_layout(true, shown_insets, Some(1));
        assert_eq!(area_for(other_tab.layout_insets(hidden_insets, true, Some(2))), hidden);

        // Returning to Main View releases the hold and offers the new area.
        let main_area = area_for(ms.layout_insets(hidden_insets, false, Some(1)));
        assert_eq!(main_area, hidden);
        // Follow Server (`fit_to_window = false`) never reclaims even on Main View.
        assert!(!ms.should_offer(Some(1), main_area, Some(shown), false));
        // Fit to This Window (`fit_to_window = true`) claims the new dock-free area.
        assert!(ms.should_offer(Some(1), main_area, Some(shown), true));
    }

    /// Odd pixel sizes (`1501x683` <-> `1387x611`, 2x logical `750.5x341.5` <->
    /// `693.5x305.5`) and zoomed-out Cmd+B + resize cases: whole logical pixel
    /// `DockFrame::area()`, zero claims while zoomed out across resizes, and a
    /// single settled claim on return to Main View with no late correcting claim.
    #[test]
    fn zoomed_out_dock_slide_resize_at_odd_sizes_never_claims_and_settles_to_whole_logical_px() {
        use super::DockFrame;
        use graffitty_scene_core::main_follow;

        let shown_insets = [240., 0., 0., 28.];
        let hidden_insets = [0.; 4];
        let area_for = |w: f32, h: f32, insets: [f32; 4]| {
            DockFrame {
                viewport: gpui::size(gpui::px(w), gpui::px(h)),
                insets,
                tab_bar: 32.,
                key_strip: 0.,
            }
            .area()
        };

        // Both 1x odd sizes and 2x half-pixel logical sizes produce exact integer logical areas.
        for (w, h) in [(1501., 683.), (1387., 611.), (750.5, 341.5), (693.5, 305.5)] {
            for insets in [shown_insets, hidden_insets] {
                let area = area_for(w, h, insets);
                assert!(
                    area.iter().all(|v| v.fract() == 0.),
                    "DockFrame::area({w}x{h}, {insets:?}) must be whole logical px, got {area:?}"
                );
                assert!(area[2] >= 1. && area[3] >= 1., "positive area for {w}x{h}: {area:?}");
                assert!(main_follow::same_area(area, area));
            }
        }

        let initial_area = area_for(750.5, 341.5, shown_insets);
        let mut ms = MainSize::default();
        assert!(ms.should_offer(Some(1), initial_area, Some(initial_area), true));
        ms.record_offer(1, initial_area, 1);
        ms.ticket = None;
        ms.acknowledge_offer(1);
        ms.topology_received(1);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert!(!ms.should_offer(Some(1), initial_area, Some(initial_area), true));

        // Zoomed-out Cmd+B hide + before-capture resize (750.5x341.5 -> 693.5x305.5),
        // then zoomed-out Cmd+B show + mid-slide resize (693.5x305.5 -> 750.5x341.5):
        // zero claims, server area unchanged, held insets preserved.
        ms.hold_layout(true, shown_insets, Some(1));
        let held_after_hide = ms.layout_insets(hidden_insets, true, Some(1));
        assert_eq!(held_after_hide, shown_insets);
        let resized_before_capture = area_for(693.5, 305.5, held_after_hide);
        assert!(!ms.should_offer(None, resized_before_capture, Some(initial_area), true));
        assert_eq!(ms.tab_area(1, Some(initial_area)), Some(initial_area));

        ms.hold_layout(true, hidden_insets, Some(1));
        let held_mid_slide = ms.layout_insets(shown_insets, true, Some(1));
        assert_eq!(held_mid_slide, shown_insets);
        let resized_mid_slide = area_for(750.5, 341.5, held_mid_slide);
        assert!(!ms.should_offer(None, resized_mid_slide, Some(initial_area), true));
        assert_eq!(ms.tab_area(1, Some(initial_area)), Some(initial_area));

        // Returning to Main View at the resized odd size + hidden docks issues one
        // claim to the whole-pixel fit area and stays quiet after server ack.
        let final_insets = ms.layout_insets(hidden_insets, false, Some(1));
        assert_eq!(final_insets, hidden_insets);
        let final_area = area_for(693.5, 305.5, final_insets);
        assert_eq!(final_area, [0., 32., 693., 273.]);
        assert!(ms.should_offer(Some(1), final_area, Some(initial_area), true));
        ms.record_offer(1, final_area, 2);
        ms.ticket = None;
        ms.acknowledge_offer(2);
        ms.topology_received(2);
        assert!(
            !ms.should_offer(Some(1), final_area, Some(final_area), true),
            "settled Main View at odd pixel size must not emit a late correcting claim"
        );
    }

    #[test]
    fn follow_server_shrink_retains_large_owner_area_and_projects_all_corners_without_crop() {
        // With Follow Server (`fit_main_view = false`), shrinking a client window from 2560x1600
        // to 1600x1000 and 1400x900 must keep the owner's larger Main area instead of
        // claiming/shrinking it, and fit_in_insets must project every corner
        // (LEFT_TOP..RIGHT_BOTTOM) inside the smaller viewport without crop.
        use graffitty_scene_core::main_detent::fit_in_insets;

        const OWNER: [f32; 4] = [0., 34., 2560., 1566.];
        let t0 = Instant::now();
        let mut ms = MainSize::default();
        assert!(ms.should_offer(Some(1), OWNER, Some(OWNER), true));
        ms.record_offer(1, OWNER, 1);
        ms.ticket = None;
        ms.acknowledge_offer(1);
        ms.topology_received(1);
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        ms.presented = Some((1, "t1".into()));
        assert!(!ms.should_offer(Some(1), OWNER, Some(OWNER), true));

        let mut remote = MainSize::default();
        remote.set_size_owner(1, SizeOwner::Other);
        remote.presented = Some((1, "t1".into()));

        for [vw, vh] in [[1600., 966.], [1400., 866.]] {
            let client_area = [0., 34., vw, vh];
            assert!(!ms.should_offer(Some(1), client_area, Some(OWNER), false));
            assert_eq!(ms.note_activity(1, true, false, t0), ActivityEffect::None);
            assert_eq!(ms.tab_area(1, Some(OWNER)), Some(OWNER));

            assert!(!remote.should_offer(Some(1), client_area, Some(OWNER), false));
            assert_eq!(remote.note_activity(1, true, false, t0), ActivityEffect::None);
            assert_eq!(remote.tab_area(1, Some(OWNER)), Some(OWNER));

            let (scale, ox, oy) = fit_in_insets([vw, vh], [0.; 4], OWNER, OWNER, 1.);
            assert!(scale > 0. && scale < 1., "smaller viewport [{vw}, {vh}] scales down owner area: {scale}");
            assert!(OWNER[2] > vw && OWNER[3] > vh, "retained owner area stays wider/taller than client");
            let corners = [
                [OWNER[0], OWNER[1]],
                [OWNER[0] + OWNER[2], OWNER[1]],
                [OWNER[0] + OWNER[2], OWNER[1] + OWNER[3]],
                [OWNER[0], OWNER[1] + OWNER[3]],
            ];
            for [cx, cy] in corners {
                let sx = ox + (cx - OWNER[0]) * scale;
                let sy = oy + (cy - OWNER[1]) * scale;
                assert!(
                    sx >= -1e-3 && sx <= vw + 1e-3 && sy >= -1e-3 && sy <= vh + 1e-3,
                    "corner [{cx}, {cy}] projected to [{sx}, {sy}] outside [{vw}, {vh}]"
                );
            }
        }

        // Re-enabling Fit to This Window on the shrunk self-owned tab would claim,
        // confirming Follow Server (`fit = false`) suppressed the shrink offers above.
        assert!(ms.should_offer(Some(1), [0., 34., 1400., 866.], Some(OWNER), true));
    }

    #[test]
    fn cmd_b_slide_and_soft_keyboard_claims_isolate_offers_and_acks() {
        use super::{DockFrame, drives_main_area};
        use crate::dock::{DockLayout, Slide, SlideHold, SlideStart};
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        use graffitty_protocol::layout::LayoutApplied;

        // 1) Cmd+B dock slide keeps the pre-slide reservation during Capture
        //    so no area claim goes out on the capture frame, flips to the
        //    landing reservation during Wait to send one claim while keeping
        //    drives_main_area false until settled, then releases to Off.
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        let shown = docks.insets(1280., 766.);
        assert!(shown[0] > 0. && shown[3] > 0., "default docks reserve sidebar and status line: {shown:?}");
        let frame_for = |insets, key_strip| DockFrame {
            viewport: gpui::size(gpui::px(1280.), gpui::px(800.)),
            insets,
            tab_bar: 34.,
            key_strip,
        };
        let pre_slide = frame_for(shown, 0.).area();
        let landing = frame_for([0.; 4], 0.).area();
        assert_ne!(pre_slide, landing);
        let mut slide_ms = MainSize::default();
        slide_ms.presented = Some((1, "t1".into()));
        slide_ms.set_size_owner(1, SizeOwner::SelfOwned);
        slide_ms.follow.claimed();
        slide_ms.dock_frame = Some(frame_for(shown, 0.));
        assert!(!slide_ms.should_offer(Some(1), pre_slide, Some(pre_slide), true));

        // Capture the old geometry and offer the new one in the same frame.
        docks.hidden = true;
        docks.slide = Some(Slide::new(true, SlideStart::Shown, SlideHold::Capture, true));
        let capture_insets = docks.insets(1280., 766.);
        assert_eq!(capture_insets, shown);
        let capture_area = frame_for(capture_insets, 0.).area();
        assert_eq!(capture_area, pre_slide);
        assert!(!drives_main_area(true, false, docks.slide.as_ref().map(Slide::hold), capture_area));
        let offer = frame_for(capture_insets, 0.).offer_area(&docks);
        assert_eq!(offer, landing);
        assert!(slide_ms.should_offer(Some(1), offer, Some(pre_slide), true));
        slide_ms.arranged = Some((1, pre_slide));
        slide_ms.record_offer(1, offer, 41);
        assert_eq!(slide_ms.tab_area(1, Some(pre_slide)), Some(landing));
        assert_eq!(slide_ms.capture_area(1, docks.slide.as_ref()), Some(pre_slide));

        // Waiting must not duplicate the capture frame's offer.
        docks.slide.as_mut().unwrap().set_hold(SlideHold::Wait);
        assert_eq!(slide_ms.capture_area(1, docks.slide.as_ref()), None);
        let wait_insets = docks.insets(1280., 766.);
        assert_eq!(wait_insets, [0.; 4]);
        let wait_area = frame_for(wait_insets, 0.).area();
        assert_eq!(wait_area, landing);
        assert!(!drives_main_area(true, false, docks.slide.as_ref().map(Slide::hold), wait_area));
        slide_ms.dock_frame = Some(frame_for(wait_insets, 0.));
        assert!(!slide_ms.should_offer(Some(1), wait_area, Some(pre_slide), true));
        assert!(!slide_ms.settled(landing));
        slide_ms.ticket = None;
        slide_ms.acknowledge_offer(2);
        slide_ms.topology_received(2);
        assert!(!slide_ms.settled(landing), "reply and topology alone wait for LayoutApplied");
        slide_ms.applied(LayoutApplied { edit: 41, revision: 2 });
        assert!(slide_ms.settled(landing));

        // Off: once settled, dock_slide_frame releases the slide hold.
        docks.slide.as_mut().unwrap().set_hold(SlideHold::Off);
        assert_eq!(docks.insets(1280., 766.), [0.; 4]);
        assert!(drives_main_area(true, false, docks.slide.as_ref().map(Slide::hold), landing));
        assert!(slide_ms.settled(landing));
        assert!(!slide_ms.should_offer(Some(1), landing, Some(landing), true));

        // 2) Soft keyboard height change on the owning window claims the reduced
        //    usable area above the IME once, then reclaims full height on hide.
        let ime_area = frame_for([0.; 4], 366.).area();
        assert_eq!(ime_area, [0., 34., 1280., 400.]);
        assert!(slide_ms.should_offer(Some(1), ime_area, Some(landing), true));
        slide_ms.dock_frame = Some(frame_for([0.; 4], 366.));
        slide_ms.record_offer(1, ime_area, 42);
        assert!(slide_ms.pending_resize_away_from(1, landing));
        slide_ms.ticket = None;
        slide_ms.acknowledge_offer(3);
        slide_ms.topology_received(3);
        slide_ms.applied(LayoutApplied { edit: 42, revision: 3 });
        assert!(slide_ms.settled(ime_area));
        assert!(!slide_ms.should_offer(Some(1), ime_area, Some(ime_area), true));
        assert!(slide_ms.should_offer(Some(1), landing, Some(ime_area), true));
    }

    /// On GPUI's reactive `MainSize`: `other -> none`, `none -> other`, and `other -> self`
    /// update ownership/drive/resize state on an unchanged area, whereas repeated same-owner
    /// metadata and revision updates leave ownership, driven area, and offer state intact.
    #[test]
    fn size_owner_transitions_update_drive_and_resize_while_same_owner_revisions_preserve_state() {
        let area = [0., 34., 480., 860.];
        let mut ms = MainSize::default();
        ms.presented = Some((1, "t1".into()));

        ms.set_size_owner(1, SizeOwner::Other);
        assert_eq!(ms.size_owner(1), SizeOwner::Other);
        assert!(!ms.can_resize_pane(1));
        assert!(!ms.drives_tab(1));
        assert_eq!(ms.tab_area(1, Some(area)), Some(area));

        // Same owner with a new revision (e.g. title-only update) changes nothing.
        ms.topology_received(4);
        ms.set_size_owner(1, SizeOwner::Other);
        ms.topology_received(5);
        assert_eq!(ms.size_owner(1), SizeOwner::Other);
        assert!(!ms.can_resize_pane(1));
        assert!(!ms.drives_tab(1));
        assert!(!ms.should_offer(Some(1), FIT, Some(area), true));

        // other -> none: another client released the tab while area stayed identical.
        ms.set_size_owner(1, SizeOwner::None);
        assert_eq!(ms.size_owner(1), SizeOwner::None);
        assert!(ms.can_resize_pane(1));
        assert!(!ms.drives_tab(1));
        assert_eq!(ms.tab_area(1, Some(area)), Some(area));

        // none -> other -> self: each transition updates resize/drive immediately.
        ms.set_size_owner(1, SizeOwner::Other);
        assert_eq!(ms.size_owner(1), SizeOwner::Other);
        assert!(!ms.can_resize_pane(1));
        assert!(!ms.drives_tab(1));

        ms.set_size_owner(1, SizeOwner::SelfOwned);
        assert_eq!(ms.size_owner(1), SizeOwner::SelfOwned);
        assert!(ms.can_resize_pane(1));
        assert!(ms.drives_tab(1));

        // Same SelfOwned owner across a revision bump preserves driven and offer state.
        ms.driven = Some((1, area));
        ms.set_size_owner(1, SizeOwner::SelfOwned);
        ms.topology_received(6);
        assert_eq!(ms.size_owner(1), SizeOwner::SelfOwned);
        assert_eq!(ms.driven, Some((1, area)));
        assert!(ms.drives_tab(1));
        assert!(ms.can_resize_pane(1));
    }
}

#[cfg(all(test, feature = "world-preview", wgpu_renderer))]
mod discovery_tests {
    use super::{World, WorldFolders, custom_worlds, managed_customs, world_folders};
    use graffitty_client_config::{bindings::Platform, config::resolve_documents};
    use std::fs;

    fn manifest(presets: serde_json::Value) -> graffitty_world_installer::Manifest {
        serde_json::from_value(serde_json::json!({
            "id": "harbor", "name": "Harbor Town", "version": "1.0.0",
            "engines": {"graffitty": "*"}, "presets": presets,
        })).unwrap()
    }

    #[test]
    fn only_multiple_presets_nest_under_the_manifest_name() {
        let rows = |presets| super::world_rows("harbor".into(), World::Custom("harbor"), Some(&manifest(presets)));
        let single = rows(serde_json::json!([{"id": "night", "name": "Night", "entry": "init.lua"}]));
        assert_eq!(single.len(), 1);
        assert_eq!((single[0].name.as_ref(), single[0].group.as_deref()), ("Harbor Town", None));
        assert_eq!(single[0].world, World::Preset("harbor", "night"));
        let both = rows(serde_json::json!([
            {"id": "night", "name": "Night", "entry": "init.lua"},
            {"id": "dawn", "name": "", "entry": "dawn.lua"},
        ]));
        assert!(both.iter().all(|row| row.group.as_deref() == Some("Harbor Town")));
        let shown: Vec<_> = both.iter().map(|row| (row.name.to_string(), row.world)).collect();
        assert_eq!(shown, [("Night".to_owned(), World::Preset("harbor", "night")), ("dawn".to_owned(), World::Preset("harbor", "dawn"))]);
        let plain = super::world_rows("harbor".into(), World::Custom("harbor"), None);
        assert_eq!((plain[0].name.as_ref(), plain[0].group.is_none(), plain[0].world), ("harbor", true, World::Custom("harbor")));
    }

    #[test]
    fn a_preset_keeps_its_base_world_and_saves_its_selection_path() {
        let night = World::Preset("bistro", "night");
        assert_eq!((night.path(), night.base(), night.preset()), ("bistro", World::Bistro, Some("night")));
        assert_eq!(night.selection_path(), "bistro/night");
        let dawn = World::Preset("harbor", "dawn");
        assert_eq!((dawn.base(), dawn.selection_path()), (World::Custom("harbor"), "harbor/dawn".to_owned()));
        assert_eq!((World::Bistro.base(), World::Bistro.preset(), World::Bistro.selection_path()), (World::Bistro, None, "bistro".to_owned()));
    }

    #[test]
    fn a_selection_path_wins_over_a_folder_id_and_a_plain_id_opens_the_default() {
        let choices = [
            World::Flat2D,
            World::Preset("bistro", "evening"),
            World::Preset("bistro", "night"),
            World::Custom("night"),
        ];
        let select = |path| super::select_world(&choices, path);
        assert_eq!(select("bistro/night"), Some(World::Preset("bistro", "night")));
        assert_eq!(select("bistro"), Some(World::Preset("bistro", "evening")));
        assert_eq!(select("/worlds/night"), Some(World::Custom("night")));
        assert_eq!(select("/worlds/night/"), Some(World::Custom("night")));
        assert_eq!(select("bistro/noon"), None);
        assert_eq!(select("no-such-world"), None);
        assert_eq!(select(""), None);
        assert_eq!(select("flat-2d"), Some(World::Flat2D));
    }

    #[test]
    fn removed_preset_or_world_selection_never_matches_a_custom_world_of_the_preset_name() {
        let preset_removed = [
            World::Flat2D,
            World::Preset("bistro", "evening"),
            World::Custom("night"),
        ];
        assert_eq!(super::select_world(&preset_removed, "bistro/night"), None);
        assert_eq!(super::select_world(&preset_removed, "bistro"), Some(World::Preset("bistro", "evening")));
        assert_eq!(super::select_world(&preset_removed, "/worlds/night"), Some(World::Custom("night")));
        assert_eq!(super::select_world(&preset_removed, "~/night"), Some(World::Custom("night")));

        let world_removed = [World::Flat2D, World::Custom("night")];
        assert_eq!(super::select_world(&world_removed, "bistro/night"), None);
    }

    #[test]
    fn saved_selection_falls_back_to_base_default_without_matching_folder_paths() {
        let with_presets = [
            World::Flat2D,
            World::Preset("bistro", "evening"),
            World::Preset("bistro", "night"),
            World::Custom("night"),
        ];
        assert_eq!(super::select_saved_world(&with_presets, "bistro/night"), Some(World::Preset("bistro", "night")));
        assert_eq!(super::select_saved_world(&with_presets, "bistro"), Some(World::Preset("bistro", "evening")));

        let preset_removed = [
            World::Flat2D,
            World::Preset("bistro", "evening"),
            World::Custom("night"),
        ];
        assert_eq!(super::select_saved_world(&preset_removed, "bistro/night"), Some(World::Preset("bistro", "evening")));

        let presets_removed = [World::Flat2D, World::Bistro, World::Custom("night")];
        assert_eq!(super::select_saved_world(&presets_removed, "bistro/night"), Some(World::Bistro));

        let world_removed = [World::Flat2D, World::Custom("night")];
        assert_eq!(super::select_saved_world(&world_removed, "bistro/night"), None);
        assert_eq!(super::select_saved_world(&world_removed, "/worlds/night"), None);
    }

    #[test]
    fn preset_ids_are_interned_once_and_capped() {
        let mut ids = std::collections::BTreeSet::new();
        let night = super::intern_bounded(&mut ids, "night", 2).unwrap();
        assert!(std::ptr::eq(night, super::intern_bounded(&mut ids, "night", 2).unwrap()));
        assert!(super::intern_bounded(&mut ids, "dawn", 2).is_some());
        assert_eq!(super::intern_bounded(&mut ids, "noon", 2), None);
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn a_manifest_name_is_one_menu_row_and_blank_names_keep_the_id() {
        assert_eq!(super::display_name(" Harbor ").as_deref(), Some("Harbor"));
        assert_eq!(super::display_name("Sea::Side").as_deref(), Some("Sea:Side"));
        assert_eq!(super::display_name("항구").as_deref(), Some("항구"));
        for name in ["", "  ", "Bad\nName"] {
            assert!(super::display_name(name).is_none(), "{name:?}");
        }
    }

    #[test]
    fn configured_roots_populate_the_world_menu_without_running_lua() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let first = temp.path().join("first root");
        let second = temp.path().join("second");
        let installed = temp.path().join("installed");
        for (root, id) in [
            (&first, "moon"), (&second, "moon"), (&second, "ocean"),
            (&installed, "ocean"), (&installed, "forest"), (&installed, "bistro"),
        ] {
            let dir = root.join(id);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join("init.lua"), "error('must not run while listing')")?;
        }
        let mut config = resolve_documents(Vec::new(), Platform::Macos).unwrap();
        config.settings.world.get_or_insert_default().runtime_dirs = Some(
            [&first, &second].map(|p| p.display().to_string()).to_vec()
        );
        let folders = world_folders(&config, Some(installed.clone()))?;
        assert_eq!(folders["moon"], first.join("moon"));
        assert_eq!(folders["ocean"], second.join("ocean"));
        assert_eq!(folders["forest"], installed.join("forest"));
        assert_eq!(custom_worlds(&folders).collect::<Vec<_>>(), ["forest", "moon", "ocean"]);
        assert_eq!(World::Custom("moon").path(), "moon");
        config.settings.world.as_mut().unwrap().path = Some(second.join("moon").display().to_string());
        assert_eq!(world_folders(&config, None)?["moon"], second.join("moon"));
        Ok(())
    }

    /// Spaced folder paths
    /// with trailing `/` or `\` resolve to the same custom world as the bare
    /// folder path, while `.pck`/`.PCK` files, stale folders missing `init.lua`,
    /// and unknown IDs are refused.
    #[test]
    fn spaced_world_folder_paths_normalize_trailing_separators_and_refuse_pck_and_stale_folders()
    -> anyhow::Result<()> {
        let spaced = World::Custom("spaced-folder-packed");
        let choices = [World::Flat2D, World::Flat3D, spaced];
        for path in [
            "/Worlds With Spaces/spaced-folder-packed",
            "/Worlds With Spaces/spaced-folder-packed/",
            "/Worlds With Spaces/spaced-folder-packed///",
            "C:\\Worlds With Spaces\\spaced-folder-packed\\",
        ] {
            assert_eq!(
                super::select_world(&choices, path),
                Some(spaced),
                "spaced folder path must resolve to custom world: {path}"
            );
        }
        for refused in [
            "/Worlds With Spaces/spaced-folder-packed/spaced-folder-packed.pck",
            "/Worlds With Spaces/spaced-folder-packed/spaced-folder-packed.PCK",
            "/Worlds With Spaces/missing-folder-packed/",
            "missing-folder-packed",
        ] {
            assert_eq!(
                super::select_world(&choices, refused),
                None,
                "refused world input must not match: {refused}"
            );
        }

        let temp = tempfile::tempdir()?;
        let parent = temp.path().join("With Spaces");
        let valid_dir = parent.join("spaced-folder-packed");
        let stale_dir = parent.join("missing-folder-packed");
        fs::create_dir_all(&valid_dir)?;
        fs::create_dir_all(&stale_dir)?;
        fs::write(valid_dir.join("init.lua"), "error('must not run while discovering')")?;

        let mut config = resolve_documents(Vec::new(), Platform::Macos).unwrap();
        let world = config.settings.world.get_or_insert_default();
        world.path = Some(format!("{}/", valid_dir.display()));
        world.runtime_dirs = Some(vec![parent.display().to_string()]);
        let folders = world_folders(&config, None)?;
        assert_eq!(folders.get("spaced-folder-packed"), Some(&valid_dir));
        assert!(!folders.contains_key("missing-folder-packed"));
        assert_eq!(
            custom_worlds(&folders).collect::<Vec<_>>(),
            ["spaced-folder-packed"]
        );

        for ext in ["spaced-folder-packed.pck", "spaced-folder-packed.PCK"] {
            config.settings.world.as_mut().unwrap().path =
                Some(valid_dir.join(ext).display().to_string());
            assert!(
                world_folders(&config, None).is_err(),
                "explicit pack file must be refused: {ext}"
            );
        }
        Ok(())
    }

    #[test]
    fn managed_custom_worlds_list_after_configured_ones_without_duplicates() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let moon = temp.path().join("moon");
        fs::create_dir_all(&moon)?;
        fs::write(moon.join("init.lua"), "error('must not run while listing')")?;
        let folders = WorldFolders::from([("moon".to_owned(), moon)]);
        let managed = ["harbor", "moon", "bistro", "flat-3d"];
        // A configured folder keeps its ID; standard IDs never become custom.
        assert_eq!(managed_customs(managed, Some(&folders)).collect::<Vec<_>>(), ["harbor"]);
        assert_eq!(managed_customs(managed, None).collect::<Vec<_>>(), ["harbor", "moon"]);
        // Any personal world lists as custom; only the built-in IDs are reserved.
        assert_eq!(managed_customs(["snowy-hill"], None).collect::<Vec<_>>(), ["snowy-hill"]);
        assert!(super::standard_world("bistro") && !super::standard_world("harbor"));
        Ok(())
    }
}

#[cfg(test)]
mod dock_slide_area_tests {
    /// The anchor the next frame compares with is the area this frame draws.
    /// gpjump11-flat-3d main-scroll-hold: a zoom on the frame after Cmd+B was
    /// undone onto Main View (projection [1, 0, 0], the pane under the
    /// sliding sidebar) by the anchor recorded before that frame drove its new
    /// area. And a navigated view whose area falls back to the server's while
    /// a local layout is pending keeps its place in that same frame.
    #[test]
    fn the_area_a_frame_draws_anchors_the_view() {
        use super::{area_moved_since_anchor, rebase_navigation_for_frame, FrameMode, Navigation, ResizeAnchor};
        use graffitty_scene_core::main_detent::fit_in_insets;
        let (size, top, insets) = ([1281., 759.], 42., [0.; 4]);
        let (server, local) = ([308., 42., 973., 723.], [0., 42., 1281., 759.]);
        let fit = |area: [f32; 4]| fit_in_insets(size, insets, area, area, 1.);
        let rebase = |anchor: ResizeAnchor, navigation: Navigation, area: [f32; 4]| {
            rebase_navigation_for_frame(FrameMode::Main, navigation, false, anchor.0, size, anchor.1, top, anchor.3, area, anchor.4, anchor.5, insets, fit(area))
        };
        // Checked again only when the area changed in the frame, on the same tab.
        let began: ResizeAnchor = (size, top, 7, server, (1., 308., 0.), insets);
        assert!(area_moved_since_anchor(Some(began), Some(7), Some(local)));
        assert!(!area_moved_since_anchor(Some(began), Some(7), Some(server)), "unchanged: no second check");
        assert!(!area_moved_since_anchor(Some(began), Some(8), Some(local)), "another tab");
        assert!(!area_moved_since_anchor(None, Some(7), Some(local)));

        // 1. Main View drives its new area in the Cmd+B frame: no rebase on
        // Main View, but the anchor becomes the area drawn, beside the docks.
        let drawn: ResizeAnchor = (size, top, 7, local, (1., 308., 0.), insets);
        let zoomed = Navigation::at(0.9577, [335.6, 15.2], None);
        assert_eq!(rebase(began, zoomed, local), Some(Navigation::default()), "the anchor as the frame began undoes the zoom");
        assert_eq!(rebase(drawn, zoomed, local), None, "the area drawn: the zoom stays");

        // 2. That zoom left Main View; its next frame falls back to the
        // server's area while the local layout is pending. Checked again in
        // that frame, the canvas keeps its place and zoom on screen.
        let view = zoomed.project(fit(local).0, fit(local).1, fit(local).2);
        let anchored: ResizeAnchor = (size, top, 7, local, view, insets);
        assert!(area_moved_since_anchor(Some(anchored), Some(7), Some(server)));
        let kept = rebase(anchored, zoomed, server).expect("the fallback rebases");
        let after = kept.project(fit(server).0, fit(server).1, fit(server).2);
        assert!((after.0 - view.0).abs() < 1e-4, "zoom kept: {after:?} vs {view:?}");
        // Projections are relative to their area's origin
        // (screen = offset + (canvas - area.xy) * scale): any canvas point
        // lands where it was.
        for [x, y] in [[316., 100.], [900., 400.], [0., 42.]] {
            let before = [view.1 + (x - local[0]) * view.0, view.2 + (y - local[1]) * view.0];
            let now = [after.1 + (x - server[0]) * after.0, after.2 + (y - server[1]) * after.0];
            assert!((before[0] - now[0]).abs() < 1e-2 && (before[1] - now[1]).abs() < 1e-2, "({x}, {y}): {before:?} -> {now:?}");
        }
    }

    use super::super::dock::SlideHold;
    use super::{MainSize, drives_main_area};
    use graffitty_scene_core::main_detent::fit_in_insets;

    const TAB: u64 = 4;
    const VIEWPORT: [f32; 2] = [1600., 900.];
    /// Main beside a 320-point left dock and above a 120-point band, both hiding.
    const OLD: [f32; 4] = [320., 0., 1280., 780.];
    const NEW: [f32; 4] = [0., 0., 1600., 900.];

    #[test]
    fn only_a_held_dock_frame_keeps_the_servers_area() {
        assert!(drives_main_area(true, false, None, NEW));
        assert!(drives_main_area(true, false, Some(SlideHold::Off), NEW), "a live slide drives its final area");
        assert!(!drives_main_area(true, false, Some(SlideHold::Capture), NEW));
        assert!(!drives_main_area(true, false, Some(SlideHold::Wait), NEW));
        assert!(!drives_main_area(true, true, None, NEW), "FitReflow holds its frame");
        assert!(!drives_main_area(false, false, None, NEW), "Follow Server never drives");
        assert!(!drives_main_area(true, false, None, [0., 0., 0., 900.]));
    }

    /// Main View through a live Cmd+B hide, per frame: the tab's area fitted
    /// into the docks' target reservation, with the server's new area
    /// landing at `ack`. Returns every frame's fit.
    fn slide(driven: bool, ack: usize) -> Vec<(f32, f32, f32)> {
        let mut size = MainSize::default();
        (0..=30)
            .map(|frame| {
                size.driven = driven.then_some((TAB, NEW));
                let server = if frame < ack { OLD } else { NEW };
                let area = size.tab_area(TAB, Some(server)).unwrap();
                fit_in_insets(VIEWPORT, [0.; 4], area, area, 1.)
            })
            .collect()
    }

    #[test]
    fn a_live_dock_slide_keeps_glyphs_at_one_to_one_from_the_first_frame() {
        // Main View's fit for the target docks: 1x on every frame, also when
        // the server's area lands mid-slide. `dock_slide.rs` tests how that
        // fit then rides the docks' edge.
        for fit in slide(true, 12) {
            assert!((fit.0 - 1.).abs() < 1e-4 && fit.1.abs() < 1e-3 && fit.2.abs() < 1e-3, "{fit:?}");
        }
        // The server's area alone would zoom the old area in, then snap back.
        let server = slide(false, 12);
        assert!(server[0].0 > 1.1 && (server[30].0 - 1.).abs() < 1e-4, "{:?} {:?}", server[0], server[30]);
    }
}

#[cfg(test)]
mod detent_snap_tests {
    //! Zoomed out, Cmd+B keeps the server's old Main area (the dock hold);
    //! a snap back to Main View releases it and the next frame drives the
    //! area for the new docks. The detent must compare with that landing.
    use super::super::dock::SlideHold;
    use super::{DriveGate, after_snap, detent_area, detent_centers, drives_main_area, drives_main_tab};
    use graffitty_scene_core::glam::Vec2;
    use graffitty_scene_core::main_detent::{
        DETENT_POSITION_BAND, DETENT_ZOOM_BAND, MainDetent, center_to_view, fit_in_insets, view_center,
    };

    const VIEWPORT: [f32; 2] = [1600., 900.];
    /// Main beside a 320-point left dock and above a 120-point band, held
    /// through a zoomed-out Cmd+B that hid both.
    const OLD: [f32; 4] = [320., 0., 1280., 780.];
    const NEW: [f32; 4] = [0., 0., 1600., 900.];
    const HIDDEN: [f32; 4] = [0.; 4];

    fn vp() -> Vec2 {
        Vec2::from(VIEWPORT)
    }

    /// Main View over `area` beside the hidden docks.
    fn main(area: [f32; 4]) -> (f32, f32, f32) {
        fit_in_insets(VIEWPORT, HIDDEN, area, area, 1.)
    }

    /// The step a snap makes, from `view` to Main View over the area it
    /// lands on: zoom, and the centre's move relative to the area's corner.
    fn step(view: (f32, f32, f32), landed: (f32, f32, f32)) -> (f32, f32) {
        let centre = |(s, x, y): (f32, f32, f32)| view_center(s, Vec2::new(x, y), Vec2::ZERO, vp());
        ((view.0 - landed.0).abs(), centre(view).distance(centre(landed)))
    }

    /// Views over the old area around Main View, zoomed 0.9x to 1.25x.
    fn views() -> impl Iterator<Item = (f32, f32, f32)> {
        (0..=70).flat_map(|z| {
            let zoom = 0.9 + z as f32 * 0.005;
            (-8..=8).flat_map(move |dx| (-4..=4).map(move |dy| (zoom, dx as f32 * 10., dy as f32 * 10.)))
        })
    }

    #[test]
    fn a_snap_after_a_zoomed_out_cmd_b_lands_within_its_band() {
        let landed = main(NEW);
        let (zoom_band, position_band) = (DETENT_ZOOM_BAND[0], VIEWPORT[1] * DETENT_POSITION_BAND[0]);
        // Before: the detent compared with the old area beside the hidden
        // docks (1.15x, centred), then Main View drew the new area at 1x.
        let before = main(OLD);
        let (zoom, _) = step(before, landed);
        assert!(MainDetent::default().evaluate(
            view_center(before.0, Vec2::new(before.1, before.2), Vec2::new(OLD[0], OLD[1]), vp()),
            before.0,
            view_center(before.0, Vec2::new(before.1, before.2), Vec2::new(OLD[0], OLD[1]), vp()),
            before.0,
            vp(),
        ));
        assert!(zoom > 0.15, "the old target snapped, then the landing zoomed {zoom}");
        // Now: every view the detent takes lands within the entry band.
        let landing = detent_area(OLD, NEW, true);
        assert_eq!(landing, NEW);
        let mut snapped = 0;
        for view in views() {
            let (centre, main_centre) = detent_centers(view, landed, landing, vp());
            if !MainDetent::default().evaluate(centre, view.0, main_centre, landed.0, vp()) {
                continue;
            }
            snapped += 1;
            let (zoom, moved) = step(view, landed);
            assert!(zoom <= zoom_band + 1e-4 && moved <= position_band + 1e-2, "{view:?}: zoom {zoom}, moved {moved}");
        }
        assert!(snapped > 0, "Main View itself still snaps");
        // The old target is no longer taken for Main View.
        let (centre, main_centre) = detent_centers(before, landed, landing, vp());
        assert!(!MainDetent::default().evaluate(centre, before.0, main_centre, landed.0, vp()));
    }

    #[test]
    fn a_gesture_held_behind_the_detent_resumes_its_view_over_the_new_area() {
        let landed = main(NEW);
        let view = (1.02, 12., -6.);
        let mut detent = MainDetent::default();
        assert!(detent.begin(0).is_none());
        let (centre, main_centre) = detent_centers(view, landed, NEW, vp());
        assert!(detent.evaluate(centre, view.0, main_centre, landed.0, vp()));
        // The next event, before or after the frame that draws the new area:
        // measured from the landing's corner, the view is relative to
        // whichever area shows (`begin_magnetic_navigation`).
        let (raw, raw_zoom) = detent.begin(16).expect("held");
        let (zoom, offset) = center_to_view(raw, raw_zoom, Vec2::new(NEW[0], NEW[1]), vp());
        assert!((zoom - view.0).abs() < 1e-5, "{zoom}");
        assert!(offset.distance(Vec2::new(view.1, view.2)) < 1e-2, "{offset:?}");
        // Measured from the old area's corner it resumed 320 px off.
        let old = view_center(view.0, Vec2::new(view.1, view.2), Vec2::new(OLD[0], OLD[1]), vp());
        let (_, shifted) = center_to_view(old, view.0, Vec2::new(NEW[0], NEW[1]), vp());
        assert!((shifted.x - view.1).abs() > 300., "{shifted:?}");
    }

    /// The owner window over Main View, ready, owning its tab, at rest.
    const DRIVES: DriveGate = DriveGate {
        owner_window: true,
        ready: true,
        presented: true,
        owns_tab: true,
        fit_main_view: true,
        fitting: false,
        hold: None,
        area: NEW,
    };

    #[test]
    fn main_view_drives_its_area_only_when_every_gate_is_open() {
        assert!(drives_main_tab(DRIVES));
        assert!(drives_main_tab(DriveGate { hold: Some(SlideHold::Off), ..DRIVES }), "a live slide");
        for (gate, why) in [
            (DriveGate { owner_window: false, ..DRIVES }, "another window"),
            (DriveGate { ready: false, ..DRIVES }, "a workspace edit in flight, or no server"),
            (DriveGate { presented: false, ..DRIVES }, "zoomed out"),
            (DriveGate { owns_tab: false, ..DRIVES }, "another client owns the size, no claim"),
            (DriveGate { fit_main_view: false, ..DRIVES }, "Follow Server"),
            (DriveGate { fitting: true, ..DRIVES }, "a fit"),
            (DriveGate { hold: Some(SlideHold::Capture), ..DRIVES }, "a held dock frame"),
            (DriveGate { hold: Some(SlideHold::Wait), ..DRIVES }, "a waiting dock frame"),
            (DriveGate { area: [0., 0., 0., 900.], ..DRIVES }, "no area"),
        ] {
            assert!(!drives_main_tab(gate), "{why}");
        }
    }

    #[test]
    fn a_snap_predicts_the_next_frame_s_area_from_the_same_gate() {
        // Intended differences: the snap shows Main View and ends any fit.
        let zoomed_out = DriveGate { presented: false, ..DRIVES };
        assert!(drives_main_tab(after_snap(zoomed_out, true, false)), "zoomed out, then snapped");
        assert!(drives_main_tab(after_snap(DriveGate { fitting: true, ..zoomed_out }, true, false)));
        assert!(!drives_main_tab(after_snap(zoomed_out, false, false)), "no pane shows");
        assert!(!drives_main_tab(after_snap(zoomed_out, true, true)), "the graph is open");
        // Everything else carries over, so a snap never predicts an area the
        // next frame does not draw.
        for gate in [
            DriveGate { owner_window: false, ..zoomed_out },
            DriveGate { ready: false, ..zoomed_out },
            DriveGate { owns_tab: false, ..zoomed_out },
            DriveGate { fit_main_view: false, ..zoomed_out },
            DriveGate { hold: Some(SlideHold::Capture), ..zoomed_out },
            DriveGate { hold: Some(SlideHold::Wait), ..zoomed_out },
        ] {
            let snapped = after_snap(gate, true, false);
            assert_eq!(snapped, DriveGate { presented: true, fitting: false, ..gate });
            assert!(!drives_main_tab(snapped), "{gate:?}");
            assert_eq!(detent_area(OLD, NEW, drives_main_tab(snapped)), OLD);
        }
    }

    #[test]
    fn a_provisional_claim_owns_the_tab_for_both() {
        // `owns_tab` is `MainSize::drives_tab` in both: no owner yet drives
        // only with a claim requested; another owner never does.
        const TAB: u64 = 4;
        let mut size = super::MainSize::default();
        assert!(!size.drives_tab(TAB), "no owner, no claim");
        size.request_claim(Some(TAB));
        assert!(size.drives_tab(TAB), "claim requested");
        size.other_owners.insert(TAB);
        assert!(!size.drives_tab(TAB), "another client owns it");
        size.other_owners.clear();
        size.self_owners.insert(TAB);
        assert!(size.drives_tab(TAB));
    }

    #[test]
    fn a_window_that_does_not_drive_main_view_keeps_the_area_shown() {
        for (drives, why) in [
            (drives_main_area(false, false, None, NEW), "Follow Server"),
            (drives_main_area(true, false, Some(SlideHold::Capture), NEW), "a held dock frame"),
            (drives_main_area(true, false, Some(SlideHold::Wait), NEW), "a waiting dock frame"),
        ] {
            assert_eq!(detent_area(OLD, NEW, drives), OLD, "{why}");
        }
        assert_eq!(detent_area(OLD, NEW, drives_main_area(true, false, Some(SlideHold::Off), NEW)), NEW);
        // Over the area shown, the centres are as before: from its own corner.
        let (view, main) = ((0.97, 330., 4.), main(OLD));
        let (centre, main_centre) = detent_centers(view, main, OLD, vp());
        let origin = Vec2::new(OLD[0], OLD[1]);
        assert_eq!(centre, view_center(view.0, Vec2::new(view.1, view.2), origin, vp()));
        assert_eq!(main_centre, view_center(main.0, Vec2::new(main.1, main.2), origin, vp()));
    }

    #[test]
    fn bidirectional_wheel_and_pinch_snap_once_at_landing_and_skip_held_fit() {
        use super::Navigation;
        use graffitty_scene_core::main_detent::{
            DockHold, WHEEL_ZOOM_STEP, WheelZoomAccumulator, zoom_offset_about,
        };

        const CHROME: f32 = 42.;
        const BODY: [f32; 2] = [1280., 790. - CHROME];
        const DOCKS: [f32; 4] = [308., 48., 0., 36.];
        let body_vp = Vec2::from(BODY);
        let anchor = Vec2::new(900., 500. - CHROME);
        let layout_rect = |insets: [f32; 4]| [
            insets[0],
            CHROME + insets[2],
            BODY[0] - insets[0] - insets[1],
            BODY[1] - insets[2] - insets[3],
        ];
        let on_path = |goal: (f32, f32, f32), ratio: f32| -> (f32, Vec2) {
            (
                goal.0 * ratio,
                anchor + (Vec2::new(goal.1, goal.2) - anchor) * ratio,
            )
        };
        let zoom_band = DETENT_ZOOM_BAND[0];
        let pos_band = body_vp.min_element() * DETENT_POSITION_BAND[0];

        for (from, to) in [(DOCKS, HIDDEN), (HIDDEN, DOCKS)] {
            let held = layout_rect(from);
            let landing = layout_rect(to);
            assert_eq!(detent_area(held, landing, true), landing);
            let landed = fit_in_insets(BODY, to, landing, landing, 1.);

            // 1) One off-center wheel notch eases to `landed`, keeps held layout
            //    until settled, snaps once inside the band, and lands at corner scale 1.
            let mut hold = DockHold::default();
            let (mut scale, mut offset) = on_path(landed, 1.0 / WHEEL_ZOOM_STEP);
            hold.hold_layout(true, from, Some(1));
            let mut wheel = WheelZoomAccumulator::default();
            let first = wheel.add(1.0, anchor, scale, Some(landed.0));
            (scale, offset) = zoom_offset_about(scale, offset, first.factor, first.anchor, Vec2::ZERO);
            let mut settled = first.settled;
            for _ in 0..120 {
                if !wheel.active() {
                    settled = true;
                    break;
                }
                let step = wheel.advance(1.0 / 60.0);
                (scale, offset) = zoom_offset_about(scale, offset, step.factor, step.anchor, Vec2::ZERO);
                settled = step.settled;
            }
            assert!(settled && !wheel.active(), "wheel notch settles within 120 frames");
            assert_eq!(hold.peek_layout_insets(to, true, Some(1)), from, "held until snap");
            let mut detent = MainDetent::default();
            let (centre, main_centre) = detent_centers((scale, offset.x, offset.y), landed, landing, body_vp);
            assert!(detent.evaluate(centre, scale, main_centre, landed.0, body_vp));
            assert!((scale - landed.0).abs() <= zoom_band + 1e-4);
            assert!(centre.distance(main_centre) <= pos_band + 1e-2);
            hold.release_layout();
            assert_eq!(hold.layout_insets(to, false, Some(1)), to);
            let rest = Navigation::default().project(landed.0, landed.1, landed.2);
            assert!((rest.0 - 1.0).abs() < 1e-4);
            assert!((rest.1 - to[0]).abs() < 0.01 && (rest.2 - to[2]).abs() < 0.01);

            // 2) 24-step pinch toward `landed` enters detent once inside the entry band.
            let mut hold = DockHold::default();
            hold.hold_layout(true, from, Some(1));
            let mut detent = MainDetent::default();
            let (mut scale, mut offset) = on_path(landed, 0.6);
            let factor = (1.0_f32 / 0.6).powf(1.0 / 24.0);
            let mut snaps = 0;
            for step in 0..24 {
                detent.begin(step * 16);
                (scale, offset) = zoom_offset_about(scale, offset, factor, anchor, Vec2::ZERO);
                let (centre, main_centre) = detent_centers((scale, offset.x, offset.y), landed, landing, body_vp);
                if detent.evaluate(centre, scale, main_centre, landed.0, body_vp) {
                    assert_eq!(hold.peek_layout_insets(to, true, Some(1)), from);
                    assert!((scale - landed.0).abs() <= zoom_band + 1e-4);
                    assert!(centre.distance(main_centre) <= pos_band + 1e-2);
                    snaps += 1;
                    break;
                }
            }
            assert_eq!(snaps, 1, "pinch snaps once to landing Main View");

            // 3) 24-step pinch toward the stale held area's fit reaches it without snapping.
            let stale = fit_in_insets(BODY, to, held, held, 1.);
            let mut detent = MainDetent::default();
            let (mut scale, mut offset) = on_path(stale, 0.6);
            let mut stale_snaps = 0;
            for step in 0..24 {
                detent.begin(step * 16);
                (scale, offset) = zoom_offset_about(scale, offset, factor, anchor, Vec2::ZERO);
                let (centre, main_centre) = detent_centers((scale, offset.x, offset.y), landed, landing, body_vp);
                if detent.evaluate(centre, scale, main_centre, landed.0, body_vp) {
                    stale_snaps += 1;
                }
            }
            let reached = view_center(scale, offset, Vec2::new(held[0], held[1]), body_vp);
            let stale_center = view_center(stale.0, Vec2::new(stale.1, stale.2), Vec2::new(held[0], held[1]), body_vp);
            assert!(reached.distance(stale_center) < 0.5, "pinch ends on held area's fit");
            assert_eq!(stale_snaps, 0, "pinch to held area's fit must never snap");
        }
    }
}

#[cfg(test)]
mod input_after_dock_change_tests {
    use super::{
        DragPin, DragPinAction, FrameMode, MainSize, Navigation, ResizeAnchor, SizeOwner, drag_pin_action,
        rebase_navigation_for_frame,
    };
    use graffitty_scene_core::main_detent::fit_in_insets;

    const TAB: u64 = 7;
    const SIZE: [f32; 2] = [1281., 759.];
    const TOP: f32 = 42.;
    const AREA: [f32; 4] = [308., 42., 973., 723.];
    const SHOWN: [f32; 4] = [308., 0., 0., 36.];
    const HIDDEN: [f32; 4] = [0.; 4];

    fn fit(insets: [f32; 4]) -> (f32, f32, f32) {
        fit_in_insets(SIZE, insets, AREA, AREA, 1.)
    }

    fn view(navigation: Navigation, insets: [f32; 4]) -> (f32, f32, f32) {
        let (scale, x, y) = fit(insets);
        navigation.project(scale, x, y)
    }

    /// A screen zoom by `factor` about `at`, as a gesture applies it.
    fn zoomed(navigation: Navigation, factor: f32, at: [f32; 2], insets: [f32; 4]) -> Navigation {
        let (scale, x, y) = view(navigation, insets);
        let shown = (scale * factor, at[0] + (x - at[0]) * factor, at[1] + (y - at[1]) * factor);
        Navigation::preserving(shown, fit(insets))
    }

    fn rebase(anchor: ResizeAnchor, navigation: Navigation, insets: [f32; 4]) -> Option<Navigation> {
        rebase_navigation_for_frame(
            FrameMode::Main, navigation, false, anchor.0, SIZE, anchor.1, TOP, anchor.3, AREA, anchor.4, anchor.5, insets,
            fit(insets),
        )
    }

    /// gpjump24 nav-toggle-pad-early and -wheel-early: zoomed out, Cmd+B hid
    /// the docks, and a zoom came before the frame that rebases for it (a
    /// trackpad step, or the wheel's step in that frame). Built on the
    /// stale navigation, the frame's rebase replaced it (1.00x of 1.2x).
    /// Rebased first (`Desktop::rebase_dock_change`), it stays.
    #[test]
    fn a_zoom_right_after_a_dock_change_keeps_its_zoom() {
        let at = [640.5, 358.5];
        let navigation = Navigation::preserving((0.6, 441., 143.4), fit(SHOWN));
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, view(navigation, SHOWN), SHOWN);

        let lost = rebase(anchor, zoomed(navigation, 1.2, at, HIDDEN), HIDDEN).expect("the docks changed");
        assert!((view(lost, HIDDEN).0 - 0.6).abs() < 1e-4, "the frame's rebase drops the zoom: {:?}", view(lost, HIDDEN));

        let now = rebase(anchor, navigation, HIDDEN).expect("the docks changed");
        let (kept, held) = (view(now, HIDDEN), anchor.4);
        assert!((kept.0 - held.0).abs() < 1e-5 && (kept.1 - held.1).abs() < 1e-3 && (kept.2 - held.2).abs() < 1e-3,
                "the view on screen stays through the dock change: {kept:?} vs {held:?}");
        let input = zoomed(now, 1.2, at, HIDDEN);
        let refreshed: ResizeAnchor = (SIZE, TOP, TAB, AREA, view(now, HIDDEN), HIDDEN);
        assert_eq!(rebase(refreshed, input, HIDDEN), None, "nothing left for the frame to rebase");
        let (scale, x, y) = view(input, HIDDEN);
        let want = (0.72, at[0] + (441. - at[0]) * 1.2, at[1] + (143.4 - at[1]) * 1.2);
        assert!((scale - want.0).abs() < 1e-4 && (x - want.1).abs() < 1e-2 && (y - want.2).abs() < 1e-2, "{:?} vs {want:?}", (scale, x, y));
    }

    /// gpjump24 nav-toggle-snap-leave: a detent snap drove and offered the
    /// docks-hidden area; leaving Main View before the server's reply fell
    /// back to the server's old area, and the panes moved 50 px. The area
    /// offered stays until the reply, which carries the server's state.
    #[test]
    fn an_offer_in_flight_keeps_its_area_off_main_view() {
        let (old, offered) = ([308., 42., 973., 723.], [0., 42., 1281., 759.]);
        let mut size = MainSize { driven: Some((TAB, offered)), ..Default::default() };
        size.record_offer(TAB, offered, 9);
        size.driven = None;
        assert_eq!(size.tab_area(TAB, Some(old)), Some(offered), "left Main View before the reply");
        assert_eq!(size.tab_area(TAB + 1, Some(old)), Some(old), "another tab");

        size.ticket = None;
        assert_eq!(size.tab_area(TAB, Some(old)), Some(old), "answered: the server's area, refused or not");

        size.record_offer(TAB, offered, 10);
        size.set_size_owner(TAB, SizeOwner::Other);
        assert_eq!(size.tab_area(TAB, Some(old)), Some(old), "another client's area wins");
    }

    /// For both `wheel-hide` and `pinch-show`: after Cmd+B finishes in
    /// Overview, a wheel or pinch detent snap drives and offers the docks'
    /// landing area, then an immediate zoom out (`0.8x`) leaves Main View
    /// before the server replies. An unrelated refresh while unanswered must
    /// keep the snap's multi-pane layout rects within `0.5 px`, and the server
    /// reply applying `landing` must settle with zero layout movement and
    /// `tab_area == landing`.
    #[test]
    fn detent_snap_then_immediate_leave_keeps_offered_area_until_and_after_reply() {
        use super::{detent_area, detent_centers, drives_main_area};
        use graffitty_scene_core::glam::Vec2;
        use graffitty_scene_core::main_detent::{
            DETENT_POSITION_BAND, DETENT_ZOOM_BAND, DockHold, MainDetent, WHEEL_ZOOM_STEP,
            WheelZoomAccumulator, zoom_offset_about,
        };
        use graffitty_workspace_core::tiling::{Axis, Node};
        use std::collections::BTreeMap;

        let body_vp = Vec2::from(SIZE);
        let anchor = Vec2::new(760., 320.);
        let off_centre = Vec2::new(SIZE[0] * 0.5 + 120., SIZE[1] * 0.5 - 60.);
        let layout_rect = |insets: [f32; 4]| [
            insets[0],
            TOP + insets[2],
            SIZE[0] - insets[0] - insets[1],
            SIZE[1] - insets[2] - insets[3],
        ];
        let tree = Node::branch(Axis::Horizontal, vec![Node::leaf("t1"), Node::leaf("t2")]);
        let pane_rects = |area: [f32; 4]| {
            let mut out = BTreeMap::new();
            tree.rectangles(area, 8., &mut out);
            out
        };
        let rect_drift = |a: &BTreeMap<String, [f32; 4]>, b: &BTreeMap<String, [f32; 4]>| -> f32 {
            assert_eq!(a.len(), b.len());
            a.iter()
                .map(|(k, ra)| {
                    let rb = b[k];
                    let pos = (ra[0] - rb[0]).hypot(ra[1] - rb[1]);
                    let end = ((ra[0] + ra[2]) - (rb[0] + rb[2])).hypot((ra[1] + ra[3]) - (rb[1] + rb[3]));
                    pos.max(end)
                })
                .fold(0.0_f32, f32::max)
        };

        for (round, from, to, use_wheel, ticket) in [
            ("wheel-hide", SHOWN, HIDDEN, true, 101_u64),
            ("pinch-show", HIDDEN, SHOWN, false, 102_u64),
        ] {
            let held = layout_rect(from);
            let landing = layout_rect(to);
            assert_ne!(held, landing, "{round}: Cmd+B changes Main View area");
            assert_eq!(detent_area(held, landing, true), landing, "{round}: detent targets landing area");

            let landed = fit_in_insets(SIZE, to, landing, landing, 1.);
            let mut hold = DockHold::default();
            hold.hold_layout(true, from, Some(TAB));
            assert_eq!(hold.peek_layout_insets(to, true, Some(TAB)), from, "{round}: Overview keeps pre-toggle area");

            let mut detent = MainDetent::default();
            let mut snapped = false;
            let (mut scale, mut offset) = if use_wheel {
                let ratio = 1.0 / WHEEL_ZOOM_STEP;
                (landed.0 * ratio, anchor + (Vec2::new(landed.1, landed.2) - anchor) * ratio)
            } else {
                (landed.0 * 0.7, anchor + (Vec2::new(landed.1, landed.2) - anchor) * 0.7)
            };

            if use_wheel {
                let mut wheel = WheelZoomAccumulator::default();
                let first = wheel.add(1.0, anchor, scale, Some(landed.0));
                (scale, offset) = zoom_offset_about(scale, offset, first.factor, first.anchor, Vec2::ZERO);
                for _ in 0..240 {
                    if !wheel.active() {
                        break;
                    }
                    let step = wheel.advance(1.0 / 60.0);
                    (scale, offset) = zoom_offset_about(scale, offset, step.factor, step.anchor, Vec2::ZERO);
                }
                assert!(!wheel.active(), "{round}: wheel zoom eases to landing");
                let (centre, main_centre) = detent_centers((scale, offset.x, offset.y), landed, landing, body_vp);
                snapped = detent.evaluate(centre, scale, main_centre, landed.0, body_vp);
                assert!((scale - landed.0).abs() <= DETENT_ZOOM_BAND[0] + 1e-4, "{round}: wheel scale inside detent band");
                assert!(centre.distance(main_centre) <= body_vp.min_element() * DETENT_POSITION_BAND[0] + 1e-2);
            } else {
                let factor = (1.0_f32 / 0.7).powf(1.0 / 24.0);
                for step in 0..24 {
                    detent.begin(step * 16);
                    (scale, offset) = zoom_offset_about(scale, offset, factor, anchor, Vec2::ZERO);
                    let (centre, main_centre) = detent_centers((scale, offset.x, offset.y), landed, landing, body_vp);
                    if detent.evaluate(centre, scale, main_centre, landed.0, body_vp) {
                        snapped = true;
                        break;
                    }
                }
            }
            assert!(snapped, "{round}: gesture snaps into Main View");
            hold.release_layout();
            assert_eq!(hold.layout_insets(to, false, Some(TAB)), to);
            assert!(drives_main_area(true, false, None, landing), "{round}: settled Main View drives landing area");

            let mut size = MainSize { driven: Some((TAB, landing)), ..Default::default() };
            size.set_size_owner(TAB, SizeOwner::SelfOwned);
            size.record_offer(TAB, landing, ticket);
            assert!(!size.reflow_settled(), "{round}: snap claims landing area on server");
            let snap_area = size.tab_area(TAB, Some(held)).unwrap();
            assert_eq!(snap_area, landing, "{round}: snap lays out landing area immediately");
            let snap_rects = pane_rects(snap_area);

            // Same step before any server reply: zoom out by 0.8x to leave Main View,
            // then run an unrelated refresh while the claim is still unanswered.
            let (left_scale, left_offset) = zoom_offset_about(landed.0, Vec2::new(landed.1, landed.2), 0.8, off_centre, Vec2::ZERO);
            let left_nav = Navigation::preserving((left_scale, left_offset.x, left_offset.y), landed);
            assert_ne!(left_nav, Navigation::default(), "{round}: 0.8x zoom leaves Main View");
            size.driven = None;
            assert!(!size.reflow_settled(), "{round}: claim remains unanswered after leaving");

            let refreshed_area = size.tab_area(TAB, Some(held)).unwrap();
            assert_eq!(refreshed_area, landing, "{round}: refresh while unanswered must keep snap area, not revert to held");
            let refreshed_rects = pane_rects(refreshed_area);
            assert!(
                rect_drift(&snap_rects, &refreshed_rects) <= 0.5,
                "{round}: pane rects moved before reply",
            );

            // Server answers and applies `landing`: both ticket and layout settle with zero drift.
            size.ticket = None;
            size.applied(graffitty_protocol::layout::LayoutApplied { edit: ticket, revision: 1 });
            size.settle_offer();
            assert!(size.reflow_settled(), "{round}: server reply settles reflow");
            let final_area = size.tab_area(TAB, Some(landing)).unwrap();
            assert_eq!(final_area, landing, "{round}: final server area matches landing");
            let final_rects = pane_rects(final_area);
            assert!(
                rect_drift(&snap_rects, &final_rects) <= 0.5,
                "{round}: pane rects moved when server reply arrived",
            );
        }
    }

    /// Remote-owner Cmd+B: another client owns the tab, the docks hid and a
    /// press claimed Main View. The claim offered the docks-hidden area, and
    /// the panes moved there and back for one round trip while the owner
    /// refused. This window never drove that area: the server's stays until
    /// it hands the tab over.
    #[test]
    fn a_claim_on_another_clients_tab_keeps_the_servers_area() {
        let (server, offered) = ([308., 42., 973., 723.], [0., 42., 1281., 759.]);
        let mut size = MainSize::default();
        size.set_size_owner(TAB, SizeOwner::Other);
        size.request_claim(Some(TAB));
        size.record_offer(TAB, offered, 9);
        assert_eq!(size.tab_area(TAB, Some(server)), Some(server), "claim in flight");
        // Refused: the reply comes back and the owner stays.
        size.ticket = None;
        size.acknowledge_offer(3);
        size.set_size_owner(TAB, SizeOwner::Other);
        assert_eq!(size.tab_area(TAB, Some(server)), Some(server), "refused");

        // Accepted, the handoff reported before the reply: the server's area
        // until this window drives its own (the next sync_main_size).
        size.record_offer(TAB, offered, 10);
        size.set_size_owner(TAB, SizeOwner::SelfOwned);
        assert_eq!(size.tab_area(TAB, Some(server)), Some(server), "handed over, reply pending");
        size.driven = Some((TAB, offered));
        assert_eq!(size.tab_area(TAB, Some(server)), Some(offered), "driven by this window");

        // Accepted, the reply first: its workspace state has the new area.
        size.driven = None;
        size.set_size_owner(TAB, SizeOwner::Other);
        size.record_offer(TAB, offered, 11);
        size.ticket = None;
        assert_eq!(size.tab_area(TAB, Some(offered)), Some(offered), "the reply's area");
    }

    /// The canvas point under window point `at` in `view` (`sheet_to_canvas_point`).
    fn canvas((scale, x, y): (f32, f32, f32), at: [f32; 2]) -> [f32; 2] {
        [AREA[0] + (at[0] - x) / scale, AREA[1] + (at[1] - TOP - y) / scale]
    }

    /// hit1 (tests/gpui/dock_hit_probe.py): zoomed out, Cmd+B hid the docks
    /// and a pane title was pressed before the frame that rebases the view.
    /// The drag aimed 9.7 canvas px off the title under the pointer, and a
    /// double-click's fit started at 0.623x, a view never drawn, not the
    /// 0.6x on screen. Rebased first (`start_geometry`, `animate_pane_fit`),
    /// both read the view on screen.
    #[test]
    fn a_title_pressed_right_after_a_dock_change_aims_at_the_view_on_screen() {
        let at = [888., 200.];
        let navigation = Navigation::preserving((0.6, 285., 143.4), fit(SHOWN));
        let drawn = view(navigation, SHOWN);
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, drawn, SHOWN);

        let undrawn = view(navigation, HIDDEN);
        let off = canvas(undrawn, at);
        let aimed = canvas(drawn, at);
        assert!((off[0] - aimed[0]).hypot(off[1] - aimed[1]) > 1., "the stale view aims elsewhere: {off:?} vs {aimed:?}");
        assert!((undrawn.0 - drawn.0).abs() > 1e-3, "the stale view's zoom was never drawn: {undrawn:?}");

        let rebased = view(rebase(anchor, navigation, HIDDEN).expect("the docks changed"), HIDDEN);
        let now = canvas(rebased, at);
        assert!((now[0] - aimed[0]).abs() < 1e-2 && (now[1] - aimed[1]).abs() < 1e-2, "press: {now:?} vs {aimed:?}");
        assert!((rebased.0 - drawn.0).abs() < 1e-5 && (rebased.1 - drawn.1).abs() < 1e-3 && (rebased.2 - drawn.2).abs() < 1e-3,
                "the fit starts on screen: {rebased:?} vs {drawn:?}");
    }

    /// dragtog3 (tests/gpui/dock_drag_toggle_probe.py): a pane title held
    /// in Main View, then Cmd+B. Main View slid and refitted under the held
    /// drag, whose press and layout stay in the view it started in: the
    /// drop aimed 41-48 canvas px off the pointer. A held drag now keeps
    /// the view on screen, as a navigated one does, as a pan-only excursion.
    #[test]
    fn a_drag_held_through_a_dock_change_keeps_main_view_on_screen() {
        use graffitty_scene_core::main_detent::dock_transition_moves_workspace;
        let (press, pointer) = ([700., 60.], [760., 96.]);
        let drawn = view(Navigation::default(), SHOWN);
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, drawn, SHOWN);
        let sheet_origin = canvas(drawn, press);

        assert!(!dock_transition_moves_workspace(true, true), "Cmd+B leaves the workspace to the held drag");
        assert!(super::drag_keeps_view(true, SHOWN, HIDDEN));
        assert!(!super::drag_keeps_view(false, SHOWN, HIDDEN), "no drag: Main View refits");
        assert!(!super::drag_keeps_view(true, SHOWN, SHOWN), "no dock change: nothing to keep");

        let refit = canvas(view(Navigation::default(), HIDDEN), pointer);
        let stale = [sheet_origin[0] + (pointer[0] - press[0]) / drawn.0, sheet_origin[1] + (pointer[1] - press[1]) / drawn.0];
        assert!((refit[0] - stale[0]).hypot(refit[1] - stale[1]) > 1., "refitted, the drop leaves the pointer: {refit:?} vs {stale:?}");

        let kept = rebase(anchor, Navigation::default(), HIDDEN).expect("the docks changed").as_pan_only();
        assert_ne!(kept, Navigation::default(), "off Main View: the Main area stays held");
        assert!(kept.is_pan_only(), "typing glides back to Main View after the drop");
        let shown = view(kept, HIDDEN);
        assert!((shown.0 - drawn.0).abs() < 1e-5 && (shown.1 - drawn.1).abs() < 1e-3 && (shown.2 - drawn.2).abs() < 1e-3,
                "the view stays on screen: {shown:?} vs {drawn:?}");
        let drop = [sheet_origin[0] + (pointer[0] - press[0]) / shown.0, sheet_origin[1] + (pointer[1] - press[1]) / shown.0];
        let under = canvas(shown, pointer);
        assert!((drop[0] - under[0]).abs() < 1e-2 && (drop[1] - under[1]).abs() < 1e-2, "drop {drop:?} vs pointer {under:?}");
    }

    #[test]
    fn a_drag_held_through_dock_show_keeps_main_view_on_screen_and_restores_on_release() {
        use graffitty_scene_core::main_detent::dock_transition_moves_workspace;
        let (press, pointer) = ([700., 60.], [760., 96.]);
        let drawn = view(Navigation::default(), HIDDEN);
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, drawn, HIDDEN);
        let sheet_origin = canvas(drawn, press);

        assert!(!dock_transition_moves_workspace(true, true));
        assert!(super::drag_keeps_view(true, HIDDEN, SHOWN));
        assert!(!super::drag_keeps_view(false, HIDDEN, SHOWN));

        let kept = rebase(anchor, Navigation::default(), SHOWN).expect("docks shown").as_pan_only();
        assert_ne!(kept, Navigation::default());
        assert!(kept.is_pan_only());
        let shown = view(kept, SHOWN);
        assert!(
            (shown.0 - drawn.0).abs() < 1e-5
                && (shown.1 - drawn.1).abs() < 1e-3
                && (shown.2 - drawn.2).abs() < 1e-3,
            "the view stays on screen while docks show: {shown:?} vs {drawn:?}"
        );
        let drop = [
            sheet_origin[0] + (pointer[0] - press[0]) / shown.0,
            sheet_origin[1] + (pointer[1] - press[1]) / shown.0,
        ];
        let under = canvas(shown, pointer);
        assert!((drop[0] - under[0]).abs() < 1e-2 && (drop[1] - under[1]).abs() < 1e-2, "drop {drop:?} vs pointer {under:?}");

        let mut size = MainSize::default();
        size.hold_layout(true, HIDDEN, Some(TAB));
        size.pin_drag_view(TAB, kept);
        assert_eq!(size.take_drag_pin_action(Some(TAB), FrameMode::Main, kept, true, false), DragPinAction::Wait);
        assert_eq!(size.peek_layout_insets(SHOWN, true, Some(TAB)), HIDDEN);
        assert_eq!(size.take_drag_pin_action(Some(TAB), FrameMode::Main, kept, false, false), DragPinAction::ReturnToMain);
        size.release_layout();
        assert_eq!(size.layout_insets(SHOWN, false, Some(TAB)), SHOWN);
    }

    #[test]
    fn drag_pin_restores_main_view_after_click_or_cancelled_drag_across_dock_toggle() {
        let drawn = view(Navigation::default(), SHOWN);
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, drawn, SHOWN);
        let kept = rebase(anchor, Navigation::default(), HIDDEN).expect("the docks changed").as_pan_only();

        let mut size = MainSize::default();
        size.hold_layout(true, SHOWN, Some(TAB));
        size.pin_drag_view(TAB, kept);

        assert_eq!(
            size.take_drag_pin_action(Some(TAB), FrameMode::Main, kept, true, false),
            DragPinAction::Wait,
            "held press or pending drop keeps the pinned view",
        );
        assert_eq!(size.peek_layout_insets(HIDDEN, true, Some(TAB)), SHOWN);

        assert_eq!(
            size.take_drag_pin_action(Some(TAB), FrameMode::Main, kept, false, false),
            DragPinAction::ReturnToMain,
            "click release or cancelled drag restores Main View",
        );
        size.release_layout();
        assert_eq!(size.layout_insets(HIDDEN, false, Some(TAB)), HIDDEN);
        assert_eq!(
            size.take_drag_pin_action(Some(TAB), FrameMode::Main, kept, false, false),
            DragPinAction::Clear,
            "pin is consumed once released",
        );
    }

    #[test]
    fn drag_pin_keeps_zoomed_out_and_user_navigation_unchanged() {
        let drawn = view(Navigation::default(), SHOWN);
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, drawn, SHOWN);
        let kept = rebase(anchor, Navigation::default(), HIDDEN).expect("the docks changed").as_pan_only();
        let pin = DragPin { tab: TAB, navigation: kept };

        // User panned or zoomed after the pin: drop the pin even while held.
        let panned = kept.panned(FrameMode::Main, kept.scale(), [kept.offset()[0] + 24., kept.offset()[1]]);
        assert_eq!(drag_pin_action(pin, Some(TAB), FrameMode::Main, panned, true, false), DragPinAction::Clear);
        assert_eq!(drag_pin_action(pin, Some(TAB + 1), FrameMode::Main, kept, false, false), DragPinAction::Clear);
        assert_eq!(drag_pin_action(pin, Some(TAB), FrameMode::Overview, kept, false, false), DragPinAction::Clear);
        assert_eq!(drag_pin_action(pin, Some(TAB), FrameMode::Main, kept, false, true), DragPinAction::Clear);

        // Zoomed-out view across Cmd+B never sets a drag pin and keeps its held layout.
        let zoomed_out = Navigation::preserving((0.6, 285., 143.4), fit(SHOWN));
        let zoom_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, view(zoomed_out, SHOWN), SHOWN);
        let rebased_zoom = rebase(zoom_anchor, zoomed_out, HIDDEN).expect("the docks changed");
        let mut size = MainSize::default();
        size.hold_layout(true, SHOWN, Some(TAB));
        assert_eq!(
            size.take_drag_pin_action(Some(TAB), FrameMode::Main, rebased_zoom, false, false),
            DragPinAction::Clear,
        );
        assert_eq!(size.peek_layout_insets(HIDDEN, true, Some(TAB)), SHOWN);
    }

    #[test]
    fn drag_pin_tracks_double_dock_toggle_while_held_then_restores_main_view() {
        let drawn = view(Navigation::default(), SHOWN);
        let first_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, drawn, SHOWN);
        let first = rebase(first_anchor, Navigation::default(), HIDDEN).expect("first toggle").as_pan_only();

        let mut size = MainSize::default();
        size.hold_layout(true, SHOWN, Some(TAB));
        size.pin_drag_view(TAB, first);
        assert!(size.drag_pin_matches(TAB, FrameMode::Main, first));

        // Second Cmd+B while the drag is still held rebases the pinned view again.
        let second_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, view(first, HIDDEN), HIDDEN);
        let second = rebase(second_anchor, first, SHOWN).expect("second toggle").as_pan_only();
        size.pin_drag_view(TAB, second);

        assert_eq!(
            size.take_drag_pin_action(Some(TAB), FrameMode::Main, second, true, false),
            DragPinAction::Wait,
        );
        assert_eq!(
            size.take_drag_pin_action(Some(TAB), FrameMode::Main, second, false, false),
            DragPinAction::ReturnToMain,
        );
    }

    #[test]
    fn platform_pinch_maps_windows_and_linux_deltas_and_pins_anchor() {
        use super::{PLATFORM_PINCH_STALE, PlatformPinch};
        use gpui::{Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};
        let t0 = std::time::Instant::now();
        let start = point(px(240.), px(180.));
        let drifted = point(px(260.), px(190.));

        // Windows DirectManipulation reports multiplicative ratio delta (`scale / last_scale - 1.0`).
        let mut win = PlatformPinch::default();
        assert_eq!(win.step(TouchPhase::Started, start, 0., true, true, false, t0), None);
        let (factor, at, began) = win
            .step(TouchPhase::Moved, drifted, 0.25, true, true, false, t0)
            .expect("Windows pinch zooms");
        assert!((factor - 1.25).abs() < 1e-6);
        assert_eq!((at, began), (drifted, start));

        // Overlapping trackpad scroll is swallowed while active, but discrete wheel passes.
        let trackpad_scroll = ScrollEvent {
            position: start,
            delta: ScrollDelta::Pixels(point(px(0.), px(12.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        };
        let discrete_wheel = ScrollEvent {
            delta: ScrollDelta::Lines(point(0., 1.)),
            touch_phase: TouchPhase::Unphased,
            ..trackpad_scroll.clone()
        };
        assert!(win.swallows_scroll(&trackpad_scroll, true, t0));
        assert!(!win.swallows_scroll(&discrete_wheel, true, t0));
        // Stale pinch without an End event resets so trackpad scrolling never sticks.
        assert!(!win.swallows_scroll(&trackpad_scroll, true, t0 + PLATFORM_PINCH_STALE + std::time::Duration::from_millis(1)));

        // Linux Wayland/X11 reports additive scale deltas (`scale - previous_scale` from 1.0).
        let mut linux = PlatformPinch::default();
        assert_eq!(linux.step(TouchPhase::Started, start, 0., true, true, true, t0), None);
        let f1 = linux.step(TouchPhase::Moved, start, 1.0, true, true, true, t0).unwrap().0;
        let f2 = linux.step(TouchPhase::Moved, start, -1.0, true, true, true, t0).unwrap().0;
        assert!((f1 - 2.0).abs() < 1e-6, "1.0 -> 2.0 doubles scale");
        assert!((f2 - 0.5).abs() < 1e-6, "2.0 -> 1.0 halves scale instead of failing");
        assert!((f1 * f2 - 1.0).abs() < 1e-6);
        assert_eq!(linux.step(TouchPhase::Ended, start, 0., true, true, true, t0), None);
        assert!(!linux.swallows_scroll(&trackpad_scroll, true, t0));

        // A pinch started off-canvas never zooms or swallows scroll.
        let mut sidebar = PlatformPinch::default();
        assert_eq!(sidebar.step(TouchPhase::Started, start, 0., false, true, false, t0), None);
        assert_eq!(sidebar.step(TouchPhase::Moved, start, 0.2, true, true, false, t0), None);
        assert!(!sidebar.swallows_scroll(&trackpad_scroll, true, t0));
    }

    #[test]
    fn platform_pinch_drops_ownership_when_interrupted_mid_gesture() {
        use super::{PLATFORM_PINCH_STALE, PlatformPinch};
        use gpui::{Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};
        let t0 = std::time::Instant::now();
        let start = point(px(240.), px(180.));
        let drifted = point(px(260.), px(190.));
        let trackpad_scroll = ScrollEvent {
            position: start,
            delta: ScrollDelta::Pixels(point(px(0.), px(12.))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        };

        let mut pinch = PlatformPinch::default();
        assert_eq!(pinch.step(TouchPhase::Started, start, 0., true, true, false, t0), None);
        // Drifting off-canvas while still allowed keeps the pinch anchored and active.
        assert_eq!(
            pinch.step(TouchPhase::Moved, drifted, 0.2, false, true, false, t0).map(|(_, at, began)| (at, began)),
            Some((drifted, start)),
        );
        assert!(pinch.swallows_scroll(&trackpad_scroll, true, t0));

        // Opening a modal, sidebar, drag, or camera switch interrupts the active pinch
        // and immediately stops zooming and swallowing scroll until a new gesture starts.
        assert_eq!(pinch.step(TouchPhase::Moved, drifted, 0.2, true, false, false, t0), None);
        assert!(!pinch.swallows_scroll(&trackpad_scroll, true, t0));
        assert_eq!(pinch.step(TouchPhase::Moved, drifted, 0.2, true, true, false, t0), None);
        assert!(!pinch.swallows_scroll(&trackpad_scroll, true, t0));

        // Ending the interrupted gesture lets the next pinch zoom normally.
        assert_eq!(pinch.step(TouchPhase::Ended, drifted, 0., true, true, false, t0), None);
        assert_eq!(pinch.step(TouchPhase::Started, start, 0., true, true, false, t0), None);
        assert!(pinch.step(TouchPhase::Moved, drifted, 0.1, true, true, false, t0).is_some());

        // If an End event is dropped after an interruption, a fresh Moved past the stale
        // window re-anchors cleanly instead of staying permanently disabled.
        assert_eq!(pinch.step(TouchPhase::Moved, drifted, 0.1, true, false, false, t0), None);
        let later = t0 + PLATFORM_PINCH_STALE + std::time::Duration::from_millis(1);
        let (_, at, began) = pinch
            .step(TouchPhase::Moved, start, 0.1, true, true, false, later)
            .expect("stale interrupted pinch re-anchors on next gesture");
        assert_eq!((at, began), (start, start));
    }

    #[test]
    fn workspace_gesture_overlays_block_every_modal_dialog_and_popup_menu() {
        use super::{PlatformPinch, WorkspaceGestureOverlays};
        use gpui::{TouchPhase, point, px};

        let clear = WorkspaceGestureOverlays::default();
        assert!(!clear.blocks_workspace_gesture());

        let blocking = [
            WorkspaceGestureOverlays { palette: true, ..clear },
            WorkspaceGestureOverlays { sidebar: true, ..clear },
            WorkspaceGestureOverlays { editor: true, ..clear },
            WorkspaceGestureOverlays { tab_menu: true, ..clear },
            WorkspaceGestureOverlays { close: true, ..clear },
            WorkspaceGestureOverlays { checkpoint: true, ..clear },
            WorkspaceGestureOverlays { clipboard_consent: true, ..clear },
            WorkspaceGestureOverlays { text_dialog: true, ..clear },
            WorkspaceGestureOverlays { mod_overlay: true, ..clear },
            WorkspaceGestureOverlays { dictation_key_dialog: true, ..clear },
            WorkspaceGestureOverlays { inline_history: true, ..clear },
            WorkspaceGestureOverlays { graph_menu: true, ..clear },
            WorkspaceGestureOverlays { popup_menu: true, ..clear },
            WorkspaceGestureOverlays { empty_session_failed: true, ..clear },
        ];
        let t0 = std::time::Instant::now();
        let start = point(px(240.), px(180.));
        for overlays in blocking {
            assert!(overlays.blocks_workspace_gesture(), "{overlays:?} must block workspace pinch/pan");
            let mut pinch = PlatformPinch::default();
            let allowed = !overlays.blocks_workspace_gesture();
            assert_eq!(pinch.step(TouchPhase::Started, start, 0., true, allowed, false, t0), None);
            assert_eq!(pinch.step(TouchPhase::Moved, start, 0.2, true, allowed, false, t0), None);
        }
    }

    #[test]
    fn pinch_after_adaptive_zoom_keeps_anchor_through_idle_dock_toggle_and_fit() {
        // Adaptive zoom from overview -> trackpad magnify -> idle hold -> dock inset
        // toggle round-trip -> Fit landing with zero residual correction.
        use super::{FitMotion, PlatformPinch};
        use gpui::{TouchPhase, point, px};
        use graffitty_scene_core::adaptive_projection::FlatAdaptiveProjection;
        use graffitty_scene_core::glam::Vec2;

        let sheet = Vec2::from(SIZE);
        let base_fit = fit(HIDDEN);
        // Start from 0.7x overview centred on the sheet.
        let overview_view = (
            base_fit.0 * 0.7,
            SIZE[0] * 0.5 - (SIZE[0] * 0.5 - base_fit.1) * 0.7,
            SIZE[1] * 0.5 - (SIZE[1] * 0.5 - base_fit.2) * 0.7,
        );
        let navigation = Navigation::preserving(overview_view, base_fit);
        let mut adaptive = FlatAdaptiveProjection::default();
        let target_zoom = 3.0_f32;
        let target_off = sheet * 0.5 - sheet * 0.4 * target_zoom;
        let mut pose = Default::default();
        for _ in 0..45 {
            let rel_zoom = target_zoom / navigation.scale();
            let rel_off = target_off - Vec2::from(navigation.offset()) * rel_zoom;
            pose = adaptive.project_2d(sheet, rel_zoom, rel_off, 1. / 60., 0.5, 1.5);
        }
        assert!(pose.zoom > 1.05, "adaptive zoom must engage before pinch");

        let displayed = {
            let (s, x, y) = view(navigation, HIDDEN);
            (s * pose.zoom, x * pose.zoom + pose.offset.x, y * pose.zoom + pose.offset.y)
        };
        let at = [SIZE[0] * 0.53, SIZE[1] * 0.55];
        let anchor_canvas = canvas(displayed, at);
        let initial_scale = displayed.0;

        // Take over adaptive framing and apply a single 1.2x trackpad magnify gesture
        // through production `main_detent::zoom_offset_about` + `Navigation::transformed`.
        assert!(adaptive.take_over_navigation());
        let (old_scale, old_ox, old_oy) = (
            navigation.scale() * pose.zoom,
            navigation.offset()[0] * pose.zoom + pose.offset.x,
            navigation.offset()[1] * pose.zoom + pose.offset.y,
        );
        let t0 = std::time::Instant::now();
        let at_pt = point(px(at[0]), px(at[1]));
        let mut pinch = PlatformPinch::default();
        assert_eq!(pinch.step(TouchPhase::Started, at_pt, 0., true, true, false, t0), None);
        let (factor, _, _) = pinch
            .step(TouchPhase::Moved, at_pt, 0.2, true, true, false, t0)
            .expect("trackpad magnify produces factor");
        assert!((factor - 1.2).abs() < 1e-6);
        let (pinched_scale, pinched_offset) = graffitty_scene_core::main_detent::zoom_offset_about(
            old_scale,
            Vec2::new(old_ox, old_oy),
            factor,
            Vec2::new(at[0], at[1] - TOP),
            Vec2::ZERO,
        );
        let pinched_nav = navigation.transformed(
            FrameMode::Main,
            factor,
            pinched_scale,
            [pinched_offset.x, pinched_offset.y],
        );
        assert!(!pinched_nav.is_pan_only(), "zooming clears pan-only state");
        let pinched_view = view(pinched_nav, HIDDEN);
        assert!(
            (pinched_view.0 / initial_scale - 1.2).abs() < 0.02,
            "trackpad pinch must scale displayed frame once: {} vs {}",
            pinched_view.0,
            initial_scale * 1.2
        );
        let screen_of = |v: (f32, f32, f32), c: [f32; 2]| [
            v.1 + (c[0] - AREA[0]) * v.0,
            TOP + v.2 + (c[1] - AREA[1]) * v.0,
        ];
        let after_at = screen_of(pinched_view, anchor_canvas);
        assert!(
            (after_at[0] - at[0]).hypot(after_at[1] - at[1]) < 2.0,
            "trackpad pinch must keep canvas anchor under pointer: {after_at:?} vs {at:?}"
        );

        // 180 frames of idle leave the interrupted adaptive projection at identity,
        // keeping the composed displayed scale and anchor fixed.
        let mut idle_pose = Default::default();
        for _ in 0..180 {
            idle_pose = adaptive.project_2d(sheet, 1.0, Vec2::ZERO, 1. / 60., 0.5, 1.5);
            assert_eq!((idle_pose.zoom, idle_pose.offset), (1.0, Vec2::ZERO));
        }
        let after_idle = (
            pinched_view.0 * idle_pose.zoom,
            pinched_view.1 * idle_pose.zoom + idle_pose.offset.x,
            pinched_view.2 * idle_pose.zoom + idle_pose.offset.y,
        );
        let idle_at = screen_of(after_idle, anchor_canvas);
        assert!(
            (after_idle.0 / pinched_view.0 - 1.0).abs() < 1e-6
                && (idle_at[0] - after_at[0]).hypot(idle_at[1] - after_at[1]) < 1e-3,
            "idle must keep composed scale and anchor unchanged: {after_idle:?} vs {pinched_view:?}"
        );

        // Dock inset toggle (+120 px left and back) preserves anchor (< 1 px) and zoom (±2%).
        let toggled = [120., 0., 0., 0.];
        let anchor_before_docks = screen_of(pinched_view, anchor_canvas);
        let dock_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, pinched_view, HIDDEN);
        let rebased_shown = rebase(dock_anchor, pinched_nav, toggled).expect("dock added rebases");
        let shown_view = view(rebased_shown, toggled);
        let shown_at = screen_of(shown_view, anchor_canvas);
        assert!(
            (shown_at[0] - anchor_before_docks[0]).hypot(shown_at[1] - anchor_before_docks[1]) < 1.0
                && (shown_view.0 / pinched_view.0 - 1.0).abs() < 0.02,
            "adding dock shifted pinched view: {shown_at:?} vs {anchor_before_docks:?}"
        );
        let back_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, shown_view, toggled);
        let rebased_back = rebase(back_anchor, rebased_shown, HIDDEN).expect("dock removed rebases");
        let back_view = view(rebased_back, HIDDEN);
        let back_at = screen_of(back_view, anchor_canvas);
        assert!(
            (back_at[0] - anchor_before_docks[0]).hypot(back_at[1] - anchor_before_docks[1]) < 1.0
                && (back_view.0 / pinched_view.0 - 1.0).abs() < 0.02,
            "removing dock shifted pinched view: {back_at:?} vs {anchor_before_docks:?}"
        );

        // Fit computes the pane target through production framing helpers, interpolates
        // smoothly through inspection::sample at progress = 0.5, and lands identically to a fresh fit.
        let pane_rect = [AREA[0] + 40., AREA[1] + 40., AREA[2] * 0.45, AREA[3] * 0.5];
        let target_mode = super::pane_toggle_target(FrameMode::Main, rebased_back, FrameMode::Main, 1);
        assert_eq!(target_mode, FrameMode::Pane(1));
        let (shown_fit, _) = super::fit_endpoints(
            super::Framed { mode: FrameMode::Main, navigation: rebased_back },
            super::Framed { mode: FrameMode::Main, navigation: Navigation::default() },
            target_mode,
        );
        assert_eq!(shown_fit.mode, FrameMode::Pane(1));
        assert_eq!(shown_fit.navigation, Navigation::default());
        let (fit_rect, coverage) = super::pane_fit_target(pane_rect, AREA, AREA);
        assert_eq!((fit_rect, coverage), (pane_rect, 0.9));
        let fit_target = fit_in_insets(SIZE, HIDDEN, AREA, fit_rect, coverage);
        let centre = [SIZE[0] * 0.5, SIZE[1] * 0.5];
        let motion = FitMotion::new(back_view);
        assert_eq!(motion.project_at(fit_target, centre, 0.0), back_view);
        let mid = motion.project_at(fit_target, centre, 0.5);
        let expected_mid = graffitty_scene_core::inspection::sample(
            graffitty_scene_core::inspection::View::from_projection(back_view, centre),
            graffitty_scene_core::inspection::View::from_projection(fit_target, centre),
            0.5,
        )
        .projection(centre);
        assert_eq!(mid, expected_mid);
        assert!((mid.0 - (back_view.0 * fit_target.0).sqrt()).abs() < 1e-4);
        assert_eq!(motion.project_at(fit_target, centre, 1.0), fit_target);
    }

    /// Resizing across wide, narrow-portrait, and short-landscape aspect ratios
    /// (`1600x900`, `533x900`, `1200x500`) at both `1.0x` and `2.0x` zoom reflows
    /// both axes without distorting scale or losing the centred canvas anchor.
    #[test]
    fn inactive_window_resize_across_zooms_and_aspect_ratios_reflows_both_axes() {
        use super::DockFrame;

        let extents: [[f32; 2]; 4] = [[1600., 900.], [533., 900.], [1200., 500.], [1600., 900.]];
        let body_size = |[w, h]: [f32; 2]| [w, h - TOP];
        let area_for = |[w, h]: [f32; 2]| {
            DockFrame {
                viewport: gpui::size(gpui::px(w), gpui::px(h)),
                insets: HIDDEN,
                tab_bar: TOP,
                key_strip: 0.,
            }
            .area()
        };

        // Unnavigated Main View fits both axes cleanly at every aspect ratio.
        for extent in extents {
            let body = body_size(extent);
            let area = area_for(extent);
            assert_eq!(area, [0., TOP, body[0], body[1]]);
            let main_fit = fit_in_insets(body, HIDDEN, area, area, 1.);
            assert!(
                (main_fit.0 - 1.0).abs() < 1e-5 && main_fit.1.abs() < 1e-4 && main_fit.2.abs() < 1e-4,
                "Main View fit for {extent:?}: {main_fit:?}"
            );
        }

        // Navigated views at zoom 1.0x and 2.0x preserve zoom and keep the
        // viewport's centred canvas point anchored on both axes across every resize.
        for zoom in [1.0_f32, 2.0_f32] {
            let mut cur_body = body_size(extents[0]);
            let mut cur_area = area_for(extents[0]);
            let mut cur_view = (zoom, cur_body[0] * 0.5 - 320. * zoom, cur_body[1] * 0.5 - 180. * zoom);
            let mut cur_nav = Navigation::preserving(cur_view, fit_in_insets(cur_body, HIDDEN, cur_area, cur_area, 1.));

            for &next_extent in &extents[1..] {
                let next_body = body_size(next_extent);
                let next_area = area_for(next_extent);
                let next_fit = fit_in_insets(next_body, HIDDEN, next_area, next_area, 1.);
                let centre_canvas = [
                    cur_area[0] + (cur_body[0] * 0.5 - cur_view.1) / cur_view.0,
                    cur_area[1] + (cur_body[1] * 0.5 - cur_view.2) / cur_view.0,
                ];
                let rebased = rebase_navigation_for_frame(
                    FrameMode::Main,
                    cur_nav,
                    false,
                    cur_body,
                    next_body,
                    TOP,
                    TOP,
                    cur_area,
                    next_area,
                    cur_view,
                    HIDDEN,
                    HIDDEN,
                    next_fit,
                )
                .expect("aspect-ratio resize must rebase navigation");
                let next_view = rebased.project(next_fit.0, next_fit.1, next_fit.2);
                assert!(
                    (next_view.0 - zoom).abs() < 1e-4,
                    "zoom {zoom} drifted across resize to {next_extent:?}: {next_view:?}"
                );
                let centre_after = [
                    next_view.1 + (centre_canvas[0] - next_area[0]) * next_view.0,
                    next_view.2 + (centre_canvas[1] - next_area[1]) * next_view.0,
                ];
                assert!(
                    (centre_after[0] - next_body[0] * 0.5).abs() < 1e-2
                        && (centre_after[1] - next_body[1] * 0.5).abs() < 1e-2,
                    "resize to {next_extent:?} at zoom {zoom} shifted centre: {centre_after:?} vs {:?}",
                    [next_body[0] * 0.5, next_body[1] * 0.5]
                );
                cur_body = next_body;
                cur_area = next_area;
                cur_view = next_view;
                cur_nav = rebased;
            }
        }
    }

    /// (`interrupt-reference`, `interrupt-pan`, `interrupt-pinch`): from a
    /// zoomed-out Cmd+B hide, an uninterrupted `FitToMainView` establishes
    /// `hidden_main`. Interrupting `FitToMainView` 4 visible frames in with 6 frames
    /// of pan `(14, 9)` or pinch `0.98` takes over the displayed `FitMotion`
    /// projection without a jump, keeps the view off Main, and a second
    /// `FitToMainView` lands on `hidden_main` within 0.25 px with no frame spike
    /// across the combined return.
    #[test]
    fn fit_to_main_interrupted_by_pan_or_pinch_lands_on_uninterrupted_reference_without_jump() {
        use super::{DockFrame, FitMotion};
        use graffitty_scene_core::{glam::Vec2, inspection, main_detent::zoom_offset_about};

        const CAMERA_DRIFT_PX: f32 = 0.25;
        const HANDOFF_SPIKE: f32 = 2.5;
        const INTERRUPT_AFTER: usize = 4;
        const GESTURE_FRAMES: usize = 6;

        let hidden_area = DockFrame {
            viewport: gpui::size(gpui::px(SIZE[0]), gpui::px(SIZE[1] + TOP)),
            insets: HIDDEN,
            tab_bar: TOP,
            key_strip: 0.,
        }
        .area();
        let hidden_main = fit_in_insets(SIZE, HIDDEN, hidden_area, hidden_area, 1.);
        let centre = [SIZE[0] * 0.5, SIZE[1] * 0.5];
        let pane_corners = |proj: (f32, f32, f32)| -> [[f32; 2]; 4] {
            let (s, ox, oy) = proj;
            [
                [ox, oy],
                [ox + hidden_area[2] * s, oy],
                [ox, oy + hidden_area[3] * s],
                [ox + hidden_area[2] * s, oy + hidden_area[3] * s],
            ]
        };
        let corner_step = |a: (f32, f32, f32), b: (f32, f32, f32)| -> f32 {
            pane_corners(a)
                .into_iter()
                .zip(pane_corners(b))
                .map(|(p, q)| ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt())
                .fold(0.0_f32, f32::max)
        };

        // Start zoomed out (FitToAllPanes) and hide docks while zoomed out: zero drift.
        let start_zoomed = (0.55_f32, 310., 160.);
        let zoomed_nav = Navigation::preserving(start_zoomed, fit(SHOWN));
        let anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, start_zoomed, SHOWN);
        let rebased = rebase(anchor, zoomed_nav, HIDDEN).expect("zoomed-out Cmd+B rebases");
        let hidden_zoomed = view(rebased, HIDDEN);
        assert!(corner_step(start_zoomed, hidden_zoomed) <= CAMERA_DRIFT_PX);

        // 1. interrupt-reference: uninterrupted FitToMainView landing.
        let ref_motion = FitMotion::new(hidden_zoomed);
        let reference_landing = ref_motion.project_at(hidden_main, centre, 1.0);
        assert!(corner_step(reference_landing, hidden_main) <= 1e-4);

        // 2. interrupt-pan and interrupt-pinch: 4 frames of FitToMainView,
        //    6 frames of gesture, then a second FitToMainView.
        let total_fit_frames: usize = (inspection::SECONDS * 60.0).round() as usize;
        for gesture in ["pan", "pinch"] {
            let mut frames = vec![hidden_zoomed];
            let first_fit = FitMotion::new(hidden_zoomed);
            for f in 1..=INTERRUPT_AFTER {
                let p = (f as f32 / total_fit_frames as f32).min(1.0);
                frames.push(first_fit.project_at(hidden_main, centre, p));
            }

            // Gesture takes over from the exact displayed frame via Navigation::interrupted.
            let takeover = *frames.last().unwrap();
            let takeover_scale = takeover.0 / hidden_main.0;
            let takeover_offset = [
                takeover.1 - hidden_main.1 * takeover_scale,
                takeover.2 - hidden_main.2 * takeover_scale,
            ];
            let mut nav =
                Navigation::default().interrupted(FrameMode::Main, takeover_scale, takeover_offset);
            let mut current = nav.project(hidden_main.0, hidden_main.1, hidden_main.2);
            assert!(
                corner_step(takeover, current) <= 1e-2,
                "{gesture}: gesture takeover jumped"
            );

            for _ in 0..GESTURE_FRAMES {
                match gesture {
                    "pan" => {
                        nav = nav.panned(
                            FrameMode::Main,
                            nav.scale(),
                            [nav.offset()[0] + 14., nav.offset()[1] + 9.],
                        );
                    }
                    "pinch" => {
                        let (ns, no) = zoom_offset_about(
                            nav.scale(),
                            Vec2::from(nav.offset()),
                            0.98,
                            Vec2::from_array(centre),
                            Vec2::ZERO,
                        );
                        nav = nav.transformed(FrameMode::Main, 0.98, ns, [no.x, no.y]);
                    }
                    _ => unreachable!(),
                }
                assert_ne!(nav, Navigation::default(), "{gesture}: must remain off Main View");
                assert!(
                    !nav.is_pan_only(),
                    "{gesture}: interrupting a zoomed-out fit must not enter pan-only mode"
                );
                current = nav.project(hidden_main.0, hidden_main.1, hidden_main.2);
                frames.push(current);
            }

            // Second FitToMainView starts cleanly from the post-gesture view.
            let second_fit = FitMotion::new(current);
            assert!(
                corner_step(current, second_fit.project_at(hidden_main, centre, 0.0)) <= 1e-4,
                "{gesture}: second FitToMainView jumped on frame 0"
            );
            for f in 1..=total_fit_frames {
                let p = f as f32 / total_fit_frames as f32;
                frames.push(second_fit.project_at(hidden_main, centre, p));
            }

            let landed = *frames.last().unwrap();
            assert!(
                corner_step(landed, reference_landing) <= CAMERA_DRIFT_PX,
                "{gesture}: landed {} px off uninterrupted reference",
                corner_step(landed, reference_landing)
            );

            // Check no frame spike across the entire combined return (first fit, gesture
            // handover, gesture, second-fit handover, second fit), matching
            // `judge_handoff(label + "-main", stopped + back.slice(1))`.
            let steps: Vec<f32> = frames.windows(2).map(|w| corner_step(w[0], w[1])).collect();
            for i in 0..steps.len() {
                let prev = if i > 0 { steps[i - 1] } else { 0.0 };
                let next = if i + 1 < steps.len() { steps[i + 1] } else { 0.0 };
                let neighbour = prev.max(next);
                assert!(
                    steps[i] <= neighbour * HANDOFF_SPIKE + CAMERA_DRIFT_PX,
                    "{gesture} step {i}: spike {} px vs neighbours ({prev}, {next})",
                    steps[i],
                );
            }
        }
    }

    /// Takeover during `SlideHold::Capture`: `leave_workspace` flips `docks.insets()`
    /// immediately from `SHOWN` to `HIDDEN`, so `take_over_dock_slide` refreshes
    /// `resize_anchor` to `HIDDEN` as well. Otherwise the next input or frame
    /// overwrites the pan/pinch with `old_view` or triggers a spurious drag pin.
    #[test]
    fn capture_hold_takeover_refreshes_resize_anchor_and_keeps_pan_pinch_and_detent() {
        use super::{drag_keeps_view, needs_input_rebase};
        use crate::dock::{Slide, SlideHold, SlideStart};
        use crate::dock_slide::{Freeze, leave_workspace};

        let mut slide = Slide::new(true, SlideStart::Shown, SlideHold::Capture, true);
        let mut freeze = Some(Freeze::default());
        let old_view = fit(SHOWN);
        let stale_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, old_view, SHOWN);

        // Before takeover, `SlideHold::Capture` still exposes `SHOWN` insets.
        assert!(slide.holding());
        assert!(!needs_input_rebase(stale_anchor, SIZE, TOP, SHOWN));

        // `take_over_dock_slide` calls `leave_workspace` (insets become `HIDDEN`),
        // rebases navigation onto `HIDDEN`, and refreshes `resize_anchor`.
        leave_workspace(Some(&mut slide), &mut freeze);
        assert!(!slide.holding());
        assert!(!slide.moves_workspace());
        assert!(freeze.is_none());

        let base_nav = Navigation::default().rebased(FrameMode::Main, old_view, fit(HIDDEN)).as_pan_only();
        let refreshed_anchor: ResizeAnchor = (SIZE, TOP, TAB, AREA, view(base_nav, HIDDEN), HIDDEN);

        // Pan delta and pinch zoom built on `base_nav`.
        let panned = base_nav.panned(
            FrameMode::Main,
            base_nav.scale(),
            [base_nav.offset()[0] + 45., base_nav.offset()[1] - 20.],
        );
        let pinched = zoomed(base_nav, 0.85, [640., 360.], HIDDEN);

        // Control: stale `SHOWN` anchor would wipe out the gesture and trigger a spurious drag pin.
        assert!(needs_input_rebase(stale_anchor, SIZE, TOP, HIDDEN));
        let lost_pan = rebase(stale_anchor, panned, HIDDEN).expect("stale anchor rebases");
        assert!((view(lost_pan, HIDDEN).1 - old_view.1).abs() < 1e-2);
        let lost_pinch = rebase(stale_anchor, pinched, HIDDEN).expect("stale anchor rebases");
        assert!((view(lost_pinch, HIDDEN).0 - old_view.0).abs() < 1e-4);
        assert!(drag_keeps_view(!slide.moves_workspace(), stale_anchor.5, HIDDEN));

        // Fixed: refreshed `HIDDEN` anchor keeps pan, pinch, and a magnet detent snap back to Main.
        assert!(!needs_input_rebase(refreshed_anchor, SIZE, TOP, HIDDEN));
        assert_eq!(rebase(refreshed_anchor, panned, HIDDEN), None);
        assert_eq!(rebase(refreshed_anchor, pinched, HIDDEN), None);
        assert!(!drag_keeps_view(!slide.moves_workspace(), refreshed_anchor.5, HIDDEN));
        assert!((view(panned, HIDDEN).1 - (old_view.1 + 45.)).abs() < 1e-2);
        assert!((view(pinched, HIDDEN).0 - old_view.0 * 0.85).abs() < 1e-4);
    }
}

#[cfg(test)]
mod external_world_wall_tests {
    use super::{Rgba, World, pane_panel_fill, wall_backdrop};

    #[test]
    fn flat_3d_uses_wall_backdrop_and_flat_2d_has_no_3d_wall() {
        let bg = Rgba { r: 0.16, g: 0.17, b: 0.2, a: 0.9 };
        assert!(!World::Flat2D.has_3d_wall());
        assert!(!World::Flat2D.is_scenery());
        assert!(!World::Flat2D.is_personal_landscape());
        assert_eq!(pane_panel_fill(World::Flat2D, bg), gpui::linear_light_fill(bg));
        assert!(World::Flat3D.has_3d_wall());
        assert!(!World::Flat3D.is_scenery());
        assert!(!World::Flat3D.is_personal_landscape());
        assert_eq!(wall_backdrop(World::Flat3D, bg), bg);
        assert_eq!(pane_panel_fill(World::Flat3D, bg), bg.into());
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn external_3d_worlds_use_3d_wall_with_transparent_backdrop() {
        let bg = Rgba { r: 0.16, g: 0.17, b: 0.2, a: 1. };
        let pane_bg = Rgba { r: 0.16, g: 0.17, b: 0.2, a: 0.85 };
        for world in [
            World::Bistro,
            World::Preset("bistro", "night"),
            World::Custom("harbor"),
            World::Preset("harbor", "dusk"),
        ] {
            assert!(world.terminal_layer(None).has_3d_wall());
            assert_eq!(world.terminal_layer(Some(world)), World::Flat2D);
            assert_eq!(world.terminal_layer(Some(World::Custom("other"))), world);
            assert!(world.is_scenery(), "{world:?} must be treated as scenery");
            assert_eq!(wall_backdrop(world, bg), Rgba::default(), "{world:?} must keep backdrop separate");
            assert_eq!(
                pane_panel_fill(world, pane_bg),
                pane_bg.into(),
                "{world:?} must use source-over panel fill for 3D wall/scenery captures",
            );
        }
        assert!(!World::Bistro.is_personal_landscape());
        assert!(!World::Preset("bistro", "night").is_personal_landscape());
        assert!(World::Custom("harbor").is_personal_landscape());
        assert!(World::Preset("harbor", "dusk").is_personal_landscape());
    }
}

#[cfg(test)]
mod animate_pane_fit_keyboard_tests {
    use super::{FitMotion, ResizeAnchor, fit_hold_area, needs_input_rebase};

    #[test]
    fn input_rebase_triggers_on_keyboard_height_and_compact_top_changes() {
        let size = [800., 768.];
        let top = 32.;
        let insets = [0.; 4];
        let anchor: ResizeAnchor = (size, top, 1, [0., 32., 800., 768.], (0.5, 10., 20.), insets);
        assert!(!needs_input_rebase(anchor, size, top, insets));
        assert!(needs_input_rebase(anchor, [800., 328.], top, insets), "keyboard height change rebases");
        assert!(needs_input_rebase(anchor, size, 0., insets), "compact tab bar top change rebases");
        assert!(needs_input_rebase(anchor, size, top, [220., 0., 0., 0.]), "dock inset change rebases");
    }

    #[test]
    fn animate_pane_fit_holds_the_painted_area_until_reflow_release() {
        let wide = [0., 32., 800., 328.];
        let square = [0., 32., 800., 768.];
        let start = (0.45, 10., 20.);
        let held = fit_hold_area(1, square, Some((1, start)), wide);
        assert_eq!(held, wide);
        let mut motion = FitMotion::held(start, held);
        assert_eq!(motion.held_area(), Some(wide));
        motion.release(square, |_| None);
        assert_eq!(motion.held_area(), None);
        assert_eq!(motion.start().0, start.0);
        assert!(motion.fading().is_some());

        // Falls back to the live tab area when no matching paint exists yet.
        assert_eq!(fit_hold_area(1, square, None, wide), square);
        assert_eq!(fit_hold_area(1, square, Some((2, start)), wide), square);
        assert_eq!(fit_hold_area(1, square, Some((1, start)), [0.; 4]), square);
    }

    /// (lines 190–221): in Overview/navigated mode, 6-step keyboard opening and
    /// closing — both standard 35% and tall landscape (`200 px < 220 px`
    /// compact chrome where tab bar `top` drops to 0) — keeps all 4 pinned
    /// canvas points stationary on screen, keeps the keyboard-free saved
    /// navigation center invariant across save/restore, and never drives a new
    /// shared Main area claim while `presented == false`.
    #[test]
    fn keyboard_open_close_round_trip_keeps_overview_navigation_and_saved_view_invariant() {
        use super::{DriveGate, FrameMode, Navigation, drives_main_tab, inset_shift, rebase_navigation_for_frame};

        let full_size = [1000., 620.];
        let bar_top = 36.;
        let area = [0., bar_top, full_size[0], full_size[1] - bar_top];
        let pane = [40., 60., 460., 360.];
        let pinned = [
            [0., 0.],
            [pane[0], pane[1]],
            [pane[0] + pane[2] * 0.5, pane[1] + pane[3] * 0.5],
            [pane[0] + pane[2], pane[1] + pane[3]],
        ];
        let fit = |size: [f32; 2], top: f32| {
            let h = size[1] - top;
            let scale = (size[0] / area[2]).min(h / area[3]);
            (scale, (size[0] - area[2] * scale) * 0.5, (h - area[3] * scale) * 0.5)
        };
        let screen_point = |view: (f32, f32, f32), top: f32, p: [f32; 2]| {
            [view.0 * (p[0] - area[0]) + view.1, top + view.0 * (p[1] - area[1]) + view.2]
        };
        let saved_center = |view: (f32, f32, f32), size: [f32; 2], top: f32, shift_y: f32| {
            let h = size[1] - top;
            let scale = view.0;
            [
                area[0] + (size[0] * 0.5 - view.1) / scale,
                area[1] + (h * 0.5 - view.2) / scale - shift_y / scale.max(0.01),
            ]
        };
        let restore_view = |center: [f32; 2], zoom: f32, size: [f32; 2], top: f32, shift_y: f32| {
            let h = size[1] - top;
            let shifted_y = center[1] + shift_y / zoom.max(0.01);
            (
                zoom,
                size[0] * 0.5 - (center[0] - area[0]) * zoom,
                h * 0.5 - (shifted_y - area[1]) * zoom,
            )
        };

        // Start in an intentional zoomed-out view (zoom 0.8, offset from center).
        let start_fit = fit(full_size, bar_top);
        let start_view = (0.8, 70., 38.);
        let start_nav = Navigation::preserving(start_view, start_fit);
        let start_saved = saved_center(start_view, full_size, bar_top, 0.);
        let start_screen: Vec<_> = pinned.iter().map(|&p| screen_point(start_view, bar_top, p)).collect();

        for tall in [false, true] {
            let target_kb = if tall { full_size[1] - 200. } else { full_size[1] * 0.35 };
            let mut nav = start_nav;
            let mut old_size = full_size;
            let mut old_top = bar_top;
            let mut shift_y = 0.;

            // 6 steps opening, then 6 steps closing.
            let fractions: Vec<f32> = (1..=6)
                .map(|s| s as f32 / 6.)
                .chain((0..6).rev().map(|s| s as f32 / 6.))
                .collect();
            for frac in fractions {
                let kb = target_kb * frac;
                let remaining = full_size[1] - kb;
                let new_top = if tall && remaining < 220. { 0. } else { bar_top };
                let new_size = [full_size[0], remaining];
                let old_fit = fit(old_size, old_top);
                let new_fit = fit(new_size, new_top);
                let old_view = nav.project(old_fit.0, old_fit.1, old_fit.2);

                if let Some(rebased) = rebase_navigation_for_frame(
                    FrameMode::Overview,
                    nav,
                    true,
                    old_size,
                    new_size,
                    old_top,
                    new_top,
                    area,
                    area,
                    old_view,
                    [0.; 4],
                    [0.; 4],
                    new_fit,
                ) {
                    nav = rebased;
                }
                shift_y += inset_shift([old_top, new_top], [old_size[1] - old_top, new_size[1] - new_top]);
                old_size = new_size;
                old_top = new_top;

                let live = nav.project(new_fit.0, new_fit.1, new_fit.2);
                for (point, expected) in pinned.iter().zip(&start_screen) {
                    let got = screen_point(live, new_top, *point);
                    let drift = ((got[0] - expected[0]).powi(2) + (got[1] - expected[1]).powi(2)).sqrt();
                    assert!(drift < 0.01, "tall={tall} frac={frac}: pinned point drifted {drift} px");
                }
                let saved = saved_center(live, new_size, new_top, shift_y);
                assert!(
                    (saved[0] - start_saved[0]).abs() < 0.01 && (saved[1] - start_saved[1]).abs() < 0.01,
                    "tall={tall} frac={frac}: saved navigation omits keyboard ({saved:?} vs {start_saved:?})"
                );
                let restored = restore_view(saved, live.0, new_size, new_top, shift_y);
                assert!(
                    (restored.0 - live.0).abs() < 1e-4
                        && (restored.1 - live.1).abs() < 0.01
                        && (restored.2 - live.2).abs() < 0.01,
                    "tall={tall} frac={frac}: restore_navigation matches live view ({restored:?} vs {live:?})"
                );

                // Overview (`presented: false`) never claims a new Main area on keyboard transitions.
                assert!(!drives_main_tab(DriveGate {
                    owner_window: true,
                    ready: true,
                    presented: false,
                    owns_tab: true,
                    fit_main_view: true,
                    fitting: false,
                    hold: None,
                    area: [0., new_top, new_size[0], new_size[1] - new_top],
                }));
            }

            let end_view = nav.project(start_fit.0, start_fit.1, start_fit.2);
            assert!((end_view.0 - start_view.0).abs() < 1e-4);
            assert!((end_view.1 - start_view.1).abs() < 0.01 && (end_view.2 - start_view.2).abs() < 0.01);
            assert!(shift_y.abs() < 0.01, "keyboard inset shift returns to zero on close: {shift_y}");
        }
    }
}

#[cfg(test)]
mod flat_2d_clip_tests {
    use super::{DockFrame, Navigation, wall_gesture_anchor_and_delta};
    use gpui::{point, px, size};
    use graffitty_scene_core::{
        glam::{Vec2, Vec3},
        main_detent::{center_to_view, fit_in_insets, view_center, zoom_offset_about},
        sheet_projection::{Sheet, flat_base_frame, ray_offset, wall_point, window_fraction},
    };

    /// Geometry: chrome top height reserves the tab-bar band above the workspace
    /// body, hiding tabs restores the full canvas, and 2D input/sheet projection
    /// round-trips across both states.
    #[test]
    fn flat_2d_tab_bar_clip_preserves_canvas_area_restore_and_projection() {
        let viewport = size(px(1200.), px(800.));
        let full = DockFrame { viewport, insets: [0.; 4], tab_bar: 0., key_strip: 0. }.area();
        assert_eq!(full, [0., 0., 1200., 800.]);

        for tab_bar in [20.0_f32, 34.0, 280.0] {
            let clipped = DockFrame { viewport, insets: [0.; 4], tab_bar, key_strip: 0. }.area();
            assert_eq!(clipped, [0., tab_bar, 1200., 800. - tab_bar]);
            assert_eq!(clipped[1], tab_bar, "workspace body begins strictly below tab bar");

            // Points in the tab-bar band map above the clipped workspace sheet (y < 0);
            // the body's top-left corner maps to sheet origin (0, 0).
            let (in_bar, bar_delta) =
                wall_gesture_anchor_and_delta(None, tab_bar, point(px(120.), px(tab_bar * 0.5)), [0., 0.]);
            assert!(
                in_bar.y < 0. && (in_bar.y + tab_bar * 0.5).abs() < 1e-4,
                "tab_bar={tab_bar}: pointer inside tab bar must map above clipped sheet, got {in_bar:?}",
            );
            assert_eq!(bar_delta, Vec2::ZERO);

            let (origin, origin_delta) =
                wall_gesture_anchor_and_delta(None, tab_bar, point(px(0.), px(tab_bar)), [12., -8.]);
            assert_eq!(origin, Vec2::ZERO);
            assert_eq!(origin_delta, Vec2::new(12., -8.));

            // Sheet projection round-trip over the clipped Flat 2D workspace body.
            let body = [1200., 800. - tab_bar];
            let body_size = Vec2::new(body[0], body[1]);
            let sheet = Sheet::flat(body_size);
            let frame = flat_base_frame(body_size, Vec2::ZERO);
            let eye = frame.transform.translation;
            let rot = frame.transform.rotation;
            for pt in [Vec2::ZERO, Vec2::new(300., 200.), Vec2::new(1100., 600.)] {
                let local = rot.inverse() * (wall_point(body_size, pt) - eye);
                let screen = window_fraction(frame.rect, local * Vec3::new(1., 1., -1.), 0.05)
                    .expect("flat 2D sheet point projects in front of near plane");
                let ray = rot * ray_offset(frame.rect, screen).extend(-1.);
                let hit = sheet.intersect(eye, ray).expect("ray intersects flat 2D sheet") * body_size;
                let err = hit.distance(pt);
                assert!(err < 0.01, "tab_bar={tab_bar} pt={pt:?}: sheet projection round-trip error {err}");
            }

            // Navigation projection, preservation, center round-trip, and gesture-anchored zoom.
            let fit = fit_in_insets(body, [0.; 4], clipped, clipped, 1.);
            let area_origin = Vec2::new(clipped[0], clipped[1]);
            for nav in [Navigation::default(), Navigation::at(1.5, [-120., -80.], None)] {
                let view = nav.project(fit.0, fit.1, fit.2);
                let preserved = Navigation::preserving(view, fit).project(fit.0, fit.1, fit.2);
                assert!(
                    (preserved.0 - view.0).abs() < 1e-4
                        && (preserved.1 - view.1).abs() < 1e-3
                        && (preserved.2 - view.2).abs() < 1e-3,
                    "tab_bar={tab_bar}: Navigation::preserving drifted {view:?} -> {preserved:?}",
                );

                let offset = Vec2::new(view.1, view.2);
                let center = view_center(view.0, offset, area_origin, body_size);
                let (recovered_scale, recovered_offset) =
                    center_to_view(center, view.0, area_origin, body_size);
                assert!(
                    (recovered_scale - view.0).abs() < 1e-4
                        && recovered_offset.distance(offset) < 1e-2,
                    "tab_bar={tab_bar}: view_center/center_to_view round-trip drifted",
                );

                let at = point(px(300.), px(tab_bar + 200.));
                let (anchor, sheet_delta) = wall_gesture_anchor_and_delta(None, tab_bar, at, [0., 0.]);
                assert_eq!(anchor, Vec2::new(300., 200.));
                assert_eq!(sheet_delta, Vec2::ZERO);
                let (new_scale, new_offset) =
                    zoom_offset_about(view.0, offset, 1.25, anchor, sheet_delta);
                let pinned_before = (anchor - offset) / view.0;
                let pinned_after = (anchor - new_offset) / new_scale;
                assert!(
                    pinned_before.distance(pinned_after) < 1e-3,
                    "tab_bar={tab_bar}: gesture zoom drifted anchor {pinned_before:?} -> {pinned_after:?}",
                );
            }
        }

        let restored = DockFrame { viewport, insets: [0.; 4], tab_bar: 0., key_strip: 0. }.area();
        assert_eq!(restored, full, "hiding tabs restores full canvas area");
        let (restored_origin, _) =
            wall_gesture_anchor_and_delta(None, 0., point(px(0.), px(0.)), [0., 0.]);
        assert_eq!(restored_origin, Vec2::ZERO, "hiding tabs restores sheet origin to (0, 0)");
    }
}

#[cfg(test)]
mod session_reveal_tests {
    use super::{
        FrameMode, Navigation, ResizeAnchor, RevealPlan, encloses, plan_reveal,
        rebase_navigation_for_frame,
    };
    use graffitty_scene_core::main_detent::fit_in_insets;

    #[test]
    fn focus_near_main_fits_before_testing_readability_or_panning() {
        let area = [0., 0., 800., 600.];
        let main = (1., 0., 0.);
        let readable = [100., 100., 200., 160.];
        let edge = [600.5, 100., 200., 160.];
        let outside = [850., 100., 200., 160.];
        for mode in [FrameMode::Main, FrameMode::Pane(7)] {
            for scale in [0.94, 0.97, 1.03, 1.06] {
                let stable = (scale, -60., 0.);
                let nav = if mode == FrameMode::Main {
                    Navigation::preserving(stable, main).as_chosen()
                } else {
                    Navigation::default()
                };
                let viewport = [60. / scale, 0., 800. / scale, 600. / scale];
                let shown = (1.25, -120., -50.);
                let reveal = |rect, instant| plan_reveal(
                    mode, nav, area, rect, None, main, stable, shown,
                    [96., 40., 640., 480.], viewport, instant,
                );
                if scale == 0.97 || scale == 1.03 {
                    assert_eq!(reveal(readable, false), RevealPlan::ReturnToMain { animate_from: Some(shown) });
                    assert_eq!(reveal(edge, true), RevealPlan::ReturnToMain { animate_from: None });
                } else {
                    assert_eq!(reveal(readable, false), RevealPlan::CancelMotion);
                }
                assert!(matches!(reveal(outside, false), RevealPlan::Pan { .. }));
            }
        }
    }

    #[test]
    fn revealing_a_clipped_central_pane_lands_on_main_instead_of_just_recentering() {
        let area = [0., 0., 800., 600.];
        let rect = [300., 200., 200., 200.];
        let main = (1., 0., 0.);
        let shown = (0.97, -485., 9.);
        let viewport = [500., -9. / shown.0, 800. / shown.0, 600. / shown.0];
        let nav = Navigation::preserving(shown, main).as_chosen();
        assert_eq!(
            plan_reveal(FrameMode::Main, nav, area, rect, None, main, shown, shown, viewport, viewport, false),
            RevealPlan::ReturnToMain { animate_from: Some(shown) },
        );
    }

    #[test]
    fn four_way_reveal_returns_to_main_after_keyboard_pan_or_restored_view() {
        let area = [0., 0., 800., 600.];
        let main = (1., 0., 0.);
        let source = [300., 220., 200., 160.];
        for [dx, dy] in [[1000., 0.], [-1000., 0.], [0., 800.], [0., -800.]] {
            let outside = [source[0] + dx, source[1] + dy, source[2], source[3]];
            let plan = plan_reveal(
                FrameMode::Main, Navigation::default(), area, outside, None,
                main, main, main, area, area, false,
            );
            let RevealPlan::Pan { navigation, animate_from } = plan else {
                panic!("expected a pan to {outside:?}, got {plan:?}");
            };
            assert_eq!(animate_from, Some(main));
            let expected = (1., -dx, -dy);
            let [x, y] = navigation.offset();
            let manual = navigation.panned(FrameMode::Main, navigation.scale(), [x + 0.3, y + 0.2]);
            let restored = Navigation::preserving(expected, main).as_chosen();
            for (away, target) in [
                (navigation, expected),
                (manual, (1., -dx + 0.3, -dy + 0.2)),
                (restored, expected),
            ] {
                let shown = away.project(main.0, main.1, main.2);
                assert_eq!(shown, target);
                let viewport = [-shown.1 / shown.0, -shown.2 / shown.0, area[2] / shown.0, area[3] / shown.0];
                assert_eq!(
                    plan_reveal(
                        FrameMode::Main, away, area, source, None, main, shown, shown,
                        viewport, viewport, false,
                    ),
                    RevealPlan::ReturnToMain { animate_from: Some(shown) },
                );
            }
        }
    }

    #[test]
    fn plan_reveal_covers_already_main_readable_reverse_non_unit_zoom_other_zoom_and_partial_outside() {
        let area = [0., 34., 1000., 700.];
        let inside = [100., 100., 400., 350.];
        let partial = [900., 42., 400., 350.];
        let main = (1.0_f32, 0.0_f32, 0.0_f32);
        let vp_full = |(s, ox, oy): (f32, f32, f32)| [area[0] - ox / s, area[1] - oy / s, 1000. / s, 700. / s];

        // Already at rest in Main View: do not restart fit motion.
        assert_eq!(
            plan_reveal(
                FrameMode::Main, Navigation::default(), area, inside, None,
                main, main, main, vp_full(main), vp_full(main), false,
            ),
            RevealPlan::Keep,
        );

        // Quick reverse 10 px into a 4-way reveal still returns to Main even while `inside` is readable;
        // changing zoom to 0.8 on the outside pane keeps 0.8 when revealing `inside`.
        for outside in [
            [8., 850., 400., 350.],
            [8., -500., 400., 350.],
            [1120., 42., 400., 350.],
            [-520., 42., 400., 350.],
        ] {
            let RevealPlan::Pan { navigation: away, .. } = plan_reveal(
                FrameMode::Main, Navigation::default(), area, outside, None,
                main, main, main, vp_full(main), vp_full(main), false,
            ) else {
                panic!("expected outbound reveal pan for {outside:?}");
            };
            let [ox, oy] = away.offset();
            let len = ox.hypot(oy);
            let mid_nav = Navigation::default().panned(FrameMode::Main, 1., [ox / len * 10., oy / len * 10.]);
            let mid = mid_nav.project(main.0, main.1, main.2);
            let mid_vp = vp_full(mid);
            assert!(encloses(mid_vp, inside), "inside pane stays readable 10 px into flight");
            assert_eq!(
                plan_reveal(FrameMode::Main, mid_nav, area, inside, None, main, mid, mid, mid_vp, mid_vp, false),
                RevealPlan::ReturnToMain { animate_from: Some(mid) },
            );

            let zoomed_out = (
                0.8_f32,
                500. - (outside[0] + outside[2] * 0.5 - area[0]) * 0.8,
                350. - (outside[1] + outside[3] * 0.5 - area[1]) * 0.8,
            );
            let zoomed_nav = Navigation::preserving(zoomed_out, main).as_chosen();
            let zoomed_proj = zoomed_nav.project(main.0, main.1, main.2);
            let zoomed_vp = vp_full(zoomed_proj);
            let RevealPlan::Pan { navigation: landed, animate_from } = plan_reveal(
                FrameMode::Main, zoomed_nav, area, inside, None,
                main, zoomed_proj, zoomed_proj, zoomed_vp, zoomed_vp, false,
            ) else {
                panic!("expected 0.8-zoom pan back toward inside from {outside:?}");
            };
            assert_eq!(animate_from, Some(zoomed_proj));
            assert!((landed.project(main.0, main.1, main.2).0 - 0.8).abs() < 1e-4);
        }

        // Small same-zoom manual pans and restored views return to Main even when `inside` is readable.
        for offset in [[10., 0.], [-10., 0.], [0., 10.], [0., -10.]] {
            let nav = Navigation::default().panned(FrameMode::Main, 1., offset);
            let shown = nav.project(main.0, main.1, main.2);
            let vp = vp_full(shown);
            assert!(encloses(vp, inside));
            assert_eq!(
                plan_reveal(FrameMode::Main, nav, area, inside, None, main, shown, shown, vp, vp, false),
                RevealPlan::ReturnToMain { animate_from: Some(shown) },
            );
        }
        let restored = Navigation::preserving((main.0, main.1 - 20., main.2 + 30.), main).as_chosen();
        let restored_shown = restored.project(main.0, main.1, main.2);
        let restored_vp = vp_full(restored_shown);
        assert!(encloses(restored_vp, inside));
        assert_eq!(
            plan_reveal(
                FrameMode::Main, restored, area, inside, None,
                main, restored_shown, restored_shown, restored_vp, restored_vp, false,
            ),
            RevealPlan::ReturnToMain { animate_from: Some(restored_shown) },
        );

        // Non-unit fitted Main zoom compares against `main.0` (not 1.0) within floating-point tolerance.
        let remote_main = fit_in_insets([800., 600.], [0., 0., 72., 0.], area, area, 1.);
        assert!((remote_main.0 - 1.0).abs() > 0.2, "fixture requires a non-unit fitted Main zoom");
        let vp_remote = |(s, ox, oy): (f32, f32, f32)| [area[0] - ox / s, area[1] + (72. - oy) / s, 800. / s, 528. / s];
        let noisy = (remote_main.0 * (1.0 + 1e-6), remote_main.1 - 15., remote_main.2 + 20.);
        let noisy_nav = Navigation::preserving(noisy, remote_main).as_chosen();
        let noisy_shown = noisy_nav.project(remote_main.0, remote_main.1, remote_main.2);
        let noisy_vp = vp_remote(noisy_shown);
        assert!(encloses(noisy_vp, inside));
        assert_eq!(
            plan_reveal(
                FrameMode::Main, noisy_nav, area, inside, None,
                remote_main, noisy_shown, noisy_shown, noisy_vp, noisy_vp, false,
            ),
            RevealPlan::ReturnToMain { animate_from: Some(noisy_shown) },
        );

        // Readable panes at other zooms keep their deliberate framing (no pan, no Main fit).
        for z in [0.8_f32, 1.2_f32] {
            let cx = inside[0] + inside[2] * 0.5 + 20.;
            let cy = inside[1] + inside[3] * 0.5 + 10.;
            let other = (z, 500. - (cx - area[0]) * z, 350. - (cy - area[1]) * z);
            let nav = Navigation::preserving(other, main).as_chosen();
            let shown = nav.project(main.0, main.1, main.2);
            let vp = vp_full(shown);
            assert!(encloses(vp, inside));
            assert_eq!(
                plan_reveal(FrameMode::Main, nav, area, inside, None, main, shown, shown, vp, vp, false),
                RevealPlan::CancelMotion,
            );
        }

        // A pane crossing the Main boundary pans at Main zoom instead of fitting Main View.
        let overview_main = Navigation::preserving((main.0, main.1 + 10., main.2), main).as_chosen();
        let overview_shown = overview_main.project(main.0, main.1, main.2);
        let overview_vp = vp_full(overview_shown);
        let RevealPlan::Pan { navigation: panned, animate_from } = plan_reveal(
            FrameMode::Main, overview_main, area, partial, None,
            main, overview_shown, overview_shown, overview_vp, overview_vp, false,
        ) else {
            panic!("partial outside pane must pan without fitting Main");
        };
        assert_eq!(animate_from, Some(overview_shown));
        assert!((panned.project(main.0, main.1, main.2).0 - main.0).abs() < 1e-5);
    }

    #[test]
    fn side_panel_narrowed_reveal_frames_all_four_survivors_without_clipping() {
        let area = [0., 34., 1000., 700.];
        let main = (1.0_f32, 0.0_f32, 0.0_f32);
        // Right side panel covers the rightmost 360 px, leaving 640 x 700 visible.
        let vp_narrow = |(s, ox, oy): (f32, f32, f32)| [area[0] - ox / s, area[1] - oy / s, 640. / s, 700. / s];

        for survivor in [
            [8., 850., 400., 350.],
            [8., -500., 400., 350.],
            [1120., 42., 400., 350.],
            [-520., 42., 400., 350.],
        ] {
            let RevealPlan::Pan { navigation, animate_from } = plan_reveal(
                FrameMode::Main, Navigation::default(), area, survivor, None,
                main, main, main, vp_narrow(main), vp_narrow(main), false,
            ) else {
                panic!("expected pan toward survivor {survivor:?}");
            };
            assert_eq!(animate_from, Some(main));
            let landed = navigation.project(main.0, main.1, main.2);
            let landed_vp = vp_narrow(landed);
            let grown = [landed_vp[0] - 0.01, landed_vp[1] - 0.01, landed_vp[2] + 0.02, landed_vp[3] + 0.02];
            assert!(
                encloses(grown, survivor),
                "survivor {survivor:?} must not be clipped by the side panel: {landed_vp:?}",
            );
            assert_eq!(
                plan_reveal(
                    FrameMode::Main, navigation, area, survivor, None,
                    main, landed, landed, landed_vp, landed_vp, false,
                ),
                RevealPlan::CancelMotion,
                "survivor {survivor:?} settles in one pan",
            );
        }
    }

    #[test]
    fn saved_overview_then_instant_reveal_frames_offscreen_pane_without_fit_motion() {
        let area = [100.0_f32, 100., 900., 600.];
        let agent = [4000.0_f32, 2500., 400., 300.];
        let main_fit = fit_in_insets([1200., 800.], [0.; 4], area, area, 1.);
        let viewport = |(scale, x, y): (f32, f32, f32)| [area[0] - x / scale, area[1] - y / scale, 1200. / scale, 800. / scale];

        // Beta's saved Overview camera: center (550, 400), zoom 0.8.
        let saved_view = (0.8_f32, 1200. * 0.5 - (550. - area[0]) * 0.8, 800. * 0.5 - (400. - area[1]) * 0.8);
        let restored = Navigation::preserving(saved_view, main_fit).as_chosen();
        let stable = restored.project(main_fit.0, main_fit.1, main_fit.2);
        assert!(!encloses(viewport(stable), agent), "agent pane starts outside beta's saved overview");

        // Cross-session arrival reveal snaps immediately without starting a FitMotion tween.
        let plan = plan_reveal(
            FrameMode::Main,
            restored,
            area,
            agent,
            None,
            main_fit,
            stable,
            stable,
            viewport(stable),
            viewport(stable),
            true,
        );
        let RevealPlan::Pan { navigation, animate_from } = plan else {
            panic!("expected instant pan for offscreen agent, got {plan:?}");
        };
        assert_eq!(animate_from, None, "cross-session arrival must not schedule post-landing FitMotion");
        let landed = navigation.project(main_fit.0, main_fit.1, main_fit.2);
        assert!((landed.0 - 0.8).abs() < 1e-4, "reveal pans without altering overview zoom");
        let landed_vp = viewport(landed);
        let grown = [landed_vp[0] - 1., landed_vp[1] - 1., landed_vp[2] + 2., landed_vp[3] + 2.];
        assert!(encloses(grown, agent), "landed viewport must enclose agent pane: {landed_vp:?} vs {agent:?}");

        // Same-session reveal keeps animated FitMotion from the current view.
        let animated = plan_reveal(
            FrameMode::Main,
            restored,
            area,
            agent,
            None,
            main_fit,
            stable,
            stable,
            viewport(stable),
            viewport(stable),
            false,
        );
        assert!(matches!(animated, RevealPlan::Pan { animate_from: Some(start), .. } if start == stable));

        // Returning to Main at Main zoom also respects `instant`.
        let panned_view = (main_fit.0, main_fit.1 - 500., main_fit.2 - 300.);
        let panned = Navigation::preserving(panned_view, main_fit).as_pan_only();
        let panned_proj = panned.project(main_fit.0, main_fit.1, main_fit.2);
        assert_eq!(
            plan_reveal(
                FrameMode::Main,
                panned,
                area,
                area,
                None,
                main_fit,
                panned_proj,
                panned_proj,
                viewport(panned_proj),
                viewport(panned_proj),
                true,
            ),
            RevealPlan::ReturnToMain { animate_from: None },
        );
        assert_eq!(
            plan_reveal(
                FrameMode::Main,
                panned,
                area,
                area,
                None,
                main_fit,
                panned_proj,
                panned_proj,
                viewport(panned_proj),
                viewport(panned_proj),
                false,
            ),
            RevealPlan::ReturnToMain { animate_from: Some(panned_proj) },
        );
    }

    #[test]
    fn instant_reveal_refreshed_anchor_survives_dock_toggle_and_resize_without_reverting_to_saved_overview() {
        let size = [1200.0_f32, 800.];
        let top = 34.0_f32;
        let area = [100.0_f32, 100., 900., 600.];
        let agent = [4000.0_f32, 2500., 400., 300.];
        let old_insets = [0.0_f32; 4];
        let new_insets = [240.0_f32, 0., 0., 0.];
        let main_fit = fit_in_insets(size, old_insets, area, area, 1.);
        let viewport = |sz: [f32; 2], (scale, x, y): (f32, f32, f32)| {
            [area[0] - x / scale, area[1] - y / scale, sz[0] / scale, sz[1] / scale]
        };

        // Saved Overview at (550, 400) zoom 0.8 leaves the offscreen agent pane out of view.
        let saved_view = (0.8_f32, size[0] * 0.5 - (550. - area[0]) * 0.8, size[1] * 0.5 - (400. - area[1]) * 0.8);
        let restored = Navigation::preserving(saved_view, main_fit).as_chosen();
        let pre_reveal_view = restored.project(main_fit.0, main_fit.1, main_fit.2);
        let stale_anchor: ResizeAnchor = (size, top, 1, area, pre_reveal_view, old_insets);

        // Instant reveal snaps `navigation` to frame `agent` with `fit_motion == None`
        // and refreshes `resize_anchor` to the post-reveal `base_projection`.
        let RevealPlan::Pan { navigation: revealed_nav, animate_from: None } = plan_reveal(
            FrameMode::Main,
            restored,
            area,
            agent,
            None,
            main_fit,
            pre_reveal_view,
            pre_reveal_view,
            viewport(size, pre_reveal_view),
            viewport(size, pre_reveal_view),
            true,
        ) else {
            panic!("expected instant pan for offscreen agent");
        };
        let revealed_view = revealed_nav.project(main_fit.0, main_fit.1, main_fit.2);
        let refreshed_anchor: ResizeAnchor = (size, top, 1, area, revealed_view, old_insets);

        // Next frame dock toggle (`Cmd+B` / sidebar fold): a refreshed anchor preserves
        // the revealed agent on screen, whereas the stale pre-reveal anchor reverts to
        // saved Overview and pushes `agent` back offscreen.
        let dock_fit = fit_in_insets(size, new_insets, area, area, 1.);
        let rebased_dock = rebase_navigation_for_frame(
            FrameMode::Main,
            revealed_nav,
            false,
            refreshed_anchor.0,
            size,
            refreshed_anchor.1,
            top,
            refreshed_anchor.3,
            area,
            refreshed_anchor.4,
            refreshed_anchor.5,
            new_insets,
            dock_fit,
        )
        .expect("dock toggle rebases navigated view");
        let after_dock = rebased_dock.project(dock_fit.0, dock_fit.1, dock_fit.2);
        assert!((after_dock.0 - 0.8).abs() < 1e-4);
        let dock_vp = viewport(size, after_dock);
        assert!(encloses([dock_vp[0] - 1., dock_vp[1] - 1., dock_vp[2] + 2., dock_vp[3] + 2.], agent));

        let stale_rebased = rebase_navigation_for_frame(
            FrameMode::Main,
            revealed_nav,
            false,
            stale_anchor.0,
            size,
            stale_anchor.1,
            top,
            stale_anchor.3,
            area,
            stale_anchor.4,
            stale_anchor.5,
            new_insets,
            dock_fit,
        )
        .expect("stale anchor also rebases on dock toggle");
        let reverted_vp = viewport(size, stale_rebased.project(dock_fit.0, dock_fit.1, dock_fit.2));
        assert!(!encloses(reverted_vp, agent), "stale pre-reveal anchor reverts camera to saved overview");

        // Next frame window resize also keeps `agent` framed when anchored to the revealed view.
        let resized = [1400.0_f32, 900.];
        let resized_fit = fit_in_insets(resized, old_insets, area, area, 1.);
        let rebased_resize = rebase_navigation_for_frame(
            FrameMode::Main,
            revealed_nav,
            false,
            refreshed_anchor.0,
            resized,
            refreshed_anchor.1,
            top,
            refreshed_anchor.3,
            area,
            refreshed_anchor.4,
            old_insets,
            old_insets,
            resized_fit,
        )
        .expect("window resize rebases navigated view");
        let resize_vp = viewport(resized, rebased_resize.project(resized_fit.0, resized_fit.1, resized_fit.2));
        assert!(encloses([resize_vp[0] - 1., resize_vp[1] - 1., resize_vp[2] + 2., resize_vp[3] + 2.], agent));
    }
}

#[cfg(test)]
mod main_view_gaps_tests {
    use super::{
        ActivityEffect, DockFrame, FrameMode, MainSize, Navigation, RevealPlan, SizeOwner,
        encloses, plan_reveal,
    };
    use gpui::{px, size};
    use graffitty_scene_core::main_detent::{
        fit_in_insets, rebase_origin, should_return_to_main_on_typing,
    };
    use graffitty_workspace_core::tiling::{TabLayout, Window as TilingWindow};
    use std::time::{Duration, Instant};

    /// Layout, projection, and phase rules across all 3 window aspect ratios (`16x10`:
    /// 1280x800, `2x1`: 1600x800, `1x1`: 900x900), left/right docked panels,
    /// `tiling_gap = 16`, stashed pane reveal, pan nudge return on typing, deliberate
    /// Overview persistence, and phone-shaped claim letterboxing + reclaim.
    #[test]
    fn three_window_shapes_with_docks_gap_16_stash_reveal_overview_and_phone_claim() {
        const GAP: f32 = 16.;
        const TAB_BAR: f32 = 34.;
        const INSETS: [f32; 4] = [248., 228., 0., 0.];
        const PHONE: [f32; 4] = [0., TAB_BAR, 480., 860.];
        const SHAPES: [(&str, [f32; 2]); 3] = [
            ("16x10", [1280., 800.]),
            ("2x1", [1600., 800.]),
            ("1x1", [900., 900.]),
        ];

        let project = |fit: (f32, f32, f32), area: [f32; 4], p: [f32; 2]| -> [f32; 2] {
            [fit.1 + (p[0] - area[0]) * fit.0, fit.2 + (p[1] - area[1]) * fit.0]
        };

        for (name, [w, h]) in SHAPES {
            let body = [w, h - TAB_BAR];
            let usable = [INSETS[0], 0., body[0] - INSETS[0] - INSETS[1], body[1]];
            let area = DockFrame {
                viewport: size(px(w), px(h)),
                insets: INSETS,
                tab_bar: TAB_BAR,
                key_strip: 0.,
            }
            .area();

            // 1) One tiled pane + one stashed pane right of Main with gap = 16 px.
            let mut layout = TabLayout::default();
            layout.enabled = true;
            layout.gap = Some(GAP);
            layout.windows.push(TilingWindow::new("t1", area));
            let stash_rect = [area[0] + area[2] + 24., area[1] + 40., 320., 200.];
            layout.windows.push(TilingWindow::new("t2", stash_rect));
            layout
                .place("t2", stash_rect, area, "", "right", [stash_rect[0] + 10., stash_rect[1] + 10.])
                .unwrap();
            let rects = layout.arrange(area);
            let tile = rects["t1"];
            let stash = rects["t2"];
            assert!(layout.window("t2").unwrap().stashed, "{name}: stash must stay stashed");
            assert!(stash[0] >= area[0] + area[2], "{name}: stash lies right of Main");
            assert!((tile[0] - (area[0] + GAP)).abs() < 0.5, "{name}: left gap");
            assert!((tile[1] - (area[1] + GAP)).abs() < 0.5, "{name}: top gap");
            assert!(((tile[0] + tile[2]) - (area[0] + area[2] - GAP)).abs() < 0.5, "{name}: right gap");
            assert!(((tile[1] + tile[3]) - (area[1] + area[3] - GAP)).abs() < 0.5, "{name}: bottom gap");

            // 2) Main View fit places Main inside usable region with exact 4-edge zoom*GAP.
            let main_fit = fit_in_insets(body, INSETS, area, area, 1.);
            let area_tl = project(main_fit, area, [area[0], area[1]]);
            let area_br = project(main_fit, area, [area[0] + area[2], area[1] + area[3]]);
            let tile_tl = project(main_fit, area, [tile[0], tile[1]]);
            let tile_br = project(main_fit, area, [tile[0] + tile[2], tile[1] + tile[3]]);
            assert!(
                area_tl[0] >= usable[0] - 0.01
                    && area_tl[1] >= usable[1] - 0.01
                    && area_br[0] <= usable[0] + usable[2] + 0.01
                    && area_br[1] <= usable[1] + usable[3] + 0.01,
                "{name}: Main {area_tl:?}..{area_br:?} outside usable {usable:?}",
            );
            for (side, measured) in [
                ("left", tile_tl[0] - area_tl[0]),
                ("top", tile_tl[1] - area_tl[1]),
                ("right", area_br[0] - tile_br[0]),
                ("bottom", area_br[1] - tile_br[1]),
            ] {
                assert!(
                    (measured - main_fit.0 * GAP).abs() < 0.01,
                    "{name} {side}: shown gap {measured} != {}",
                    main_fit.0 * GAP,
                );
            }

            // 3) Pan nudge (+36, -14) stays pan-only and returns to Main on typing.
            let pan = Navigation::default().panned(FrameMode::Main, 1., [36., -14.]);
            assert!(pan.is_pan_only(), "{name}: pan nudge from Main is pan-only");
            assert!(should_return_to_main_on_typing(pan.is_pan_only(), false, area, tile));

            // 4) Stashed pane focus reveal leaves Main, then typing in tile returns to Main.
            let vp_for = |view: (f32, f32, f32)| {
                [area[0] - view.1 / view.0, area[1] - view.2 / view.0, body[0] / view.0, body[1] / view.0]
            };
            let rest_vp = vp_for(main_fit);
            let reveal = plan_reveal(
                FrameMode::Main,
                Navigation::default(),
                area,
                stash,
                None,
                main_fit,
                main_fit,
                main_fit,
                rest_vp,
                rest_vp,
                false,
            );
            let RevealPlan::Pan { navigation: revealed_nav, .. } = reveal else {
                panic!("{name}: revealing off-Main stash must pan, got {reveal:?}");
            };
            let revealed_view = revealed_nav.project(main_fit.0, main_fit.1, main_fit.2);
            let revealed_vp = vp_for(revealed_view);
            let grown_vp = [revealed_vp[0] - 1., revealed_vp[1] - 1., revealed_vp[2] + 2., revealed_vp[3] + 2.];
            assert!(encloses(grown_vp, stash), "{name}: revealed viewport must enclose stash");
            assert!(revealed_nav.is_pan_only(), "{name}: reveal at Main zoom stays pan-only");
            assert!(should_return_to_main_on_typing(revealed_nav.is_pan_only(), false, area, tile));
            assert_eq!(
                plan_reveal(
                    FrameMode::Main,
                    revealed_nav,
                    area,
                    tile,
                    None,
                    main_fit,
                    revealed_view,
                    revealed_view,
                    revealed_vp,
                    revealed_vp,
                    false,
                ),
                RevealPlan::ReturnToMain { animate_from: Some(revealed_view) },
            );

            // 5) Deliberate Overview stays Overview while typing.
            let deliberate = Navigation::default().panned(FrameMode::Overview, 1., [0., 0.]);
            assert!(!deliberate.is_pan_only(), "{name}: deliberate Overview is not pan-only");
            assert!(!should_return_to_main_on_typing(deliberate.is_pan_only(), false, area, tile));

            // 6) Phone-shaped claim (480x860) letterboxes cleanly inside docked usable region
            // with 4-edge gap == zoom * 16, then pan nudge + keystroke reclaims desktop Main.
            let mut phone_layout = TabLayout::default();
            phone_layout.enabled = true;
            phone_layout.gap = Some(GAP);
            phone_layout.windows.push(TilingWindow::new("t1", PHONE));
            let phone_tile = phone_layout.arrange(PHONE)["t1"];
            let phone_fit = fit_in_insets(body, INSETS, PHONE, PHONE, 1.);
            assert!(phone_fit.0 > 0. && phone_fit.0 < 1., "{name}: phone area letterboxes: {phone_fit:?}");
            let p_area_tl = project(phone_fit, PHONE, [PHONE[0], PHONE[1]]);
            let p_area_br = project(phone_fit, PHONE, [PHONE[0] + PHONE[2], PHONE[1] + PHONE[3]]);
            let p_tile_tl = project(phone_fit, PHONE, [phone_tile[0], phone_tile[1]]);
            let p_tile_br = project(phone_fit, PHONE, [phone_tile[0] + phone_tile[2], phone_tile[1] + phone_tile[3]]);
            assert!(
                p_area_tl[0] >= usable[0] - 0.01
                    && p_area_tl[1] >= usable[1] - 0.01
                    && p_area_br[0] <= usable[0] + usable[2] + 0.01
                    && p_area_br[1] <= usable[1] + usable[3] + 0.01,
                "{name}: letterboxed phone Main outside usable region",
            );
            for (side, measured) in [
                ("left", p_tile_tl[0] - p_area_tl[0]),
                ("top", p_tile_tl[1] - p_area_tl[1]),
                ("right", p_area_br[0] - p_tile_br[0]),
                ("bottom", p_area_br[1] - p_tile_br[1]),
            ] {
                assert!(
                    (measured - phone_fit.0 * GAP).abs() < 0.01,
                    "{name} phone {side}: shown gap {measured} != {}",
                    phone_fit.0 * GAP,
                );
            }

            let nudge = Navigation::default().panned(FrameMode::Main, 1., [-24., 10.]);
            let rebased_nudge = nudge.rebased(
                FrameMode::Main,
                rebase_origin(nudge.project(phone_fit.0, phone_fit.1, phone_fit.2), PHONE, area),
                main_fit,
            );
            assert!(rebased_nudge.is_pan_only(), "{name}: pan nudge across reclaim stays pan-only");
            let mut ms = MainSize::default();
            ms.set_size_owner(1, SizeOwner::Other);
            ms.presented = Some((1, "t1".into()));
            assert!(!ms.should_offer(Some(1), area, Some(PHONE), true));
            let t0 = Instant::now();
            assert_eq!(
                ms.note_activity(1, true, true, t0 + Duration::from_millis(3500)),
                ActivityEffect::RequestClaim,
            );
            assert!(ms.should_offer(Some(1), area, Some(PHONE), true));
        }
    }
}
