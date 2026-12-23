//! The server's terminal fonts on every platform.
//!
//! - Each manifest face is ready when bundled (same bytes), already loaded,
//!   installed on this desktop, the local owner's own file (`font_path`),
//!   cached, or downloaded with `font_asset` into the verified cache
//!   (`client_core::font_cache`).
//! - Terminals draw with the bundled font until the regular face is ready;
//!   other faces join as they arrive.
//! - One download per face across all server windows.
//! - Settings shows the cache size and clears it (`status`, `clear`).
use super::*;
use base64::Engine as _;
use graffitty_client_core::font_cache::{CacheStats, FontCache, FontHash};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use terminal_fonts::{FaceSpec, FontSet, STAND_IN};

/// A failed download is tried again on a later topology after this long.
const RETRY: Duration = Duration::from_secs(30);
/// ServerFonts._download: chunks aim at 150 ms, 32–64 KiB on mobile and up
/// to 512 KiB on desktop.
const MIN_CHUNK: usize = 32 * 1024;
const MAX_CHUNK: usize = if cfg!(any(target_os = "ios", target_os = "android")) { 64 * 1024 } else { 512 * 1024 };
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

/// Fonts built into the app. A server face with the same bytes needs no
/// download.
pub(crate) const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../fonts/OpenSansSemiBold.ttf"),
    include_bytes!("../../../fonts/JetBrainsMonoNerdFont-Regular.ttf"),
    include_bytes!("../../../fonts/JetBrainsMonoNerdFont-Bold.ttf"),
    include_bytes!("../../../fonts/JetBrainsMonoNerdFont-Italic.ttf"),
    include_bytes!("../../../fonts/JetBrainsMonoNerdFont-BoldItalic.ttf"),
    include_bytes!("../../../fonts/NotoEmoji-Regular.ttf"),
    include_bytes!("../../../fonts/JuliaMono-Regular.ttf"),
    // Core Text cannot draw Noto Color Emoji's CBDT bitmaps; Apple Color Emoji
    // takes its place on macOS and iOS.
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    include_bytes!("../../../fonts/NotoColorEmoji.ttf"),
];

/// One manifest slot.
#[derive(Clone, Debug, PartialEq)]
struct Face {
    hash: FontHash,
    bytes: u64,
    /// The face's index in a collection file.
    index: u32,
    /// Family names to look for among installed fonts: the configured name
    /// first (an installed face may omit Unicode names), then the face's own.
    names: Vec<String>,
    /// Per-face OpenType features from `faces[slot]["features"]`.
    features: Vec<(String, u32)>,
    /// Per-face variation axes from `faces[slot]["variations"]`.
    variations: Vec<(String, f32)>,
    symbol_range: Option<(u32, u32)>,
    /// The file's weight and style, for a style slot configured by path.
    own: Option<(FontWeight, FontStyle)>,
}

/// The server's font set: slots, OpenType features, variation axes and ligatures.
#[derive(Clone, Debug)]
struct Manifest {
    faces: Vec<Face>,
    features: Vec<(String, u32)>,
    variations: Vec<(String, f32)>,
    ligatures: bool,
}

/// ServerFonts.prepare's manifest errors.
const INVALID: &str = "Invalid server font manifest";
const INVALID_FACE: &str = "Invalid server font face metadata";
const INCOMPLETE: &str = "Server font manifest has no complete font set";

/// The manifest's slots, or the catalog message saying why it is
/// malformed (ServerFonts.prepare's checks).
fn manifest(value: &Value) -> Result<Manifest, &'static str> {
    let (Some(listed), true) = (value["faces"].as_array(), value["config"].is_object()) else { return Err(INVALID) };
    let config = &value["config"];
    let described = |face: &Value| {
        face["features"].is_object()
            && face["variations"].as_object().is_some_and(|m| {
                m.iter().all(|(tag, val)| {
                    tag.len() == 4
                        && tag.bytes().all(|b| (0x20..=0x7e).contains(&b))
                        && val.as_f64().is_some_and(f64::is_finite)
                })
            })
            && face.get("symbol_range").is_some()
    };
    if !listed.iter().all(described) {
        return Err(INVALID_FACE);
    }
    // Regular, bold, italic, bold italic, three bundled fallbacks, then four
    // styles per fallback or symbol-map family.
    if listed.len() < 7 {
        return Err(INCOMPLETE);
    }
    if listed.len() > 167 || (listed.len() - 7) % 4 != 0 {
        return Err(INVALID);
    }
    let text = |v: &Value| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let by_path = config["paths"].as_array().is_some_and(|paths| !paths.is_empty());
    let primary = text(&config["family"]).filter(|_| !by_path);
    let fallbacks: Vec<_> = config["fallbacks"].as_array().into_iter().flatten().filter_map(text).collect();
    let maps: Vec<_> = config["symbol_maps"].as_array().into_iter().flatten().filter_map(|m| text(&m["family"])).collect();
    let mut faces = Vec::new();
    for (slot, face) in listed.iter().enumerate() {
        let hash = face["sha256"].as_str().and_then(|h| FontHash::parse(h).ok()).ok_or(INVALID)?;
        let bytes = face["bytes"].as_u64().filter(|b| (1..=MAX_FONT_BYTES).contains(b)).ok_or(INVALID)?;
        let symbol_range = match &face["symbol_range"] {
            Value::Null => None,
            range => {
                let bound = |v: &Value| v.as_u64().and_then(|v| u32::try_from(v).ok()).ok_or(INVALID_FACE);
                let (first, last) = (bound(&range[0])?, bound(&range[1])?);
                if first > last || last > 0x10ffff || (first <= 0xdfff && last >= 0xd800) {
                    return Err(INVALID_FACE);
                }
                Some((first, last))
            }
        };
        let family = slot.checked_sub(7).map(|i| i / 4);
        let configured = match family {
            None if slot < 4 => primary.clone(),
            // Core Text cannot draw Noto Color Emoji's CBDT bitmaps; the
            // system's colour emoji takes its place on macOS and iOS.
            None if slot == 6 && cfg!(any(target_os = "macos", target_os = "ios")) => Some("Apple Color Emoji".into()),
            None => None,
            Some(i) if symbol_range.is_some() => {
                let first_map = ((listed.len() - 7) / 4).checked_sub(maps.len()).ok_or(INVALID)?;
                maps.get(i.checked_sub(first_map).ok_or(INVALID_FACE)?).cloned()
            }
            Some(i) => fallbacks.get(i).cloned(),
        };
        let mut names: Vec<String> = configured.into_iter().collect();
        names.extend(face["families"].as_array().into_iter().flatten().filter_map(text));
        let index = u32::try_from(face["index"].as_u64().unwrap_or(0)).map_err(|_| INVALID)?;
        let face_features = parse_features(&face["features"]);
        let face_variations = parse_variations(&face["variations"]);
        faces.push(Face {
            hash,
            bytes,
            index,
            names,
            features: face_features,
            variations: face_variations,
            symbol_range,
            own: if by_path && slot < 4 {
                let weight = face["weight"].as_u64().and_then(|w| u16::try_from(w).ok()).ok_or(INVALID_FACE)?;
                let italic = face["italic"].as_bool().ok_or(INVALID_FACE)?;
                Some((FontWeight(f32::from(weight)), if italic { FontStyle::Italic } else { FontStyle::Normal }))
            } else {
                None
            },
        });
    }
    let features = parse_features(&config["features"]);
    let variations = parse_variations(&config["variations"]);
    Ok(Manifest { faces, features, variations, ligatures: config["ligatures"].as_bool().unwrap_or(true) })
}

fn parse_features(value: &Value) -> Vec<(String, u32)> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(tag, value)| Some((tag.clone(), u32::try_from(value.as_u64()?).ok()?)))
        .collect()
}

fn parse_variations(value: &Value) -> Vec<(String, f32)> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(tag, value)| {
            if tag.len() != 4 || !tag.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                return None;
            }
            let v = value.as_f64()? as f32;
            v.is_finite().then(|| (tag.clone(), v))
        })
        .collect()
}

fn merge_features(base: &[(String, u32)], over: &[(String, u32)]) -> Vec<(String, u32)> {
    let mut out = base.to_vec();
    for (tag, val) in over {
        if let Some(entry) = out.iter_mut().find(|(t, _)| t == tag) {
            entry.1 = *val;
        } else {
            out.push((tag.clone(), *val));
        }
    }
    out
}

fn merge_variations(base: &[(String, f32)], over: &[(String, f32)]) -> Vec<(String, f32)> {
    let mut out = base.to_vec();
    for (tag, val) in over {
        if let Some(entry) = out.iter_mut().find(|(t, _)| t == tag) {
            entry.1 = *val;
        } else {
            out.push((tag.clone(), *val));
        }
    }
    out
}

/// The font set with the slots ready so far: `resolved` holds each slot's
/// family. Until the regular face is ready the stand-in draws; until slot 6
/// (server color emoji) finishes downloading on Android, `emoji_standin` keeps
/// wide emojis colored instead of falling back to monochrome Noto Emoji.
fn font_set_with_standin(manifest: &Manifest, resolved: &[Option<SharedString>], emoji_standin: Option<String>) -> FontSet {
    let at = |slot: usize| resolved.get(slot).cloned().flatten();
    let spec = |slot: usize, family: SharedString| {
        let face = manifest.faces.get(slot);
        FaceSpec {
            family,
            features: merge_features(&manifest.features, face.map_or(&[], |f| f.features.as_slice())),
            variations: merge_variations(&manifest.variations, face.map_or(&[], |f| f.variations.as_slice())),
            own: face.and_then(|f| f.own),
        }
    };
    let mut regular = spec(0, at(0).unwrap_or_else(|| STAND_IN.into()));
    if at(0).is_none() {
        regular.own = None;
    }
    let styles = [
        regular.clone(),
        at(1).map_or_else(|| regular.clone(), |name| spec(1, name)),
        at(2).map_or_else(|| regular.clone(), |name| spec(2, name)),
        at(3).map_or(regular, |name| spec(3, name)),
    ];
    let mut fallbacks = Vec::new();
    let mut symbol_maps = Vec::new();
    for first in (7..manifest.faces.len()).step_by(4) {
        let Some((fallback_slot, fallback_name)) = (first..first + 4).find_map(|s| at(s).map(|n| (s, n))) else {
            continue;
        };
        match manifest.faces[first].symbol_range {
            Some((from, to)) => {
                let fallback_spec = spec(fallback_slot, fallback_name);
                let faces = std::array::from_fn(|offset| {
                    let slot = first + offset;
                    at(slot).map_or_else(|| fallback_spec.clone(), |name| spec(slot, name))
                });
                symbol_maps.push((from, to, faces));
            }
            None => fallbacks.push(fallback_name.to_string()),
        }
    }
    let bundled = [
        at(4).map(|name| name.to_string()),
        at(5).map(|name| name.to_string()),
        at(6).map(|name| name.to_string()).or(emoji_standin),
    ];
    FontSet::with_faces(styles, fallbacks, bundled, symbol_maps, manifest.ligatures)
}

#[cfg(test)]
fn font_set(manifest: &Manifest, resolved: &[Option<SharedString>]) -> FontSet {
    font_set_with_standin(manifest, resolved, None)
}

/// The family name the text system lists a font file under: its English
/// typographic family, else its family (as fontdb and Core Text name it).
fn family_of(bytes: &[u8], index: u32) -> Option<SharedString> {
    let face = ttf_parser::Face::parse(bytes, index).ok()?;
    let pick = |id| {
        let names: Vec<_> = face.names().into_iter().filter(|n| n.name_id == id && n.is_unicode()).collect();
        names.iter().find(|n| n.language() == ttf_parser::Language::English_UnitedStates)
            .or(names.first())
            .and_then(|n| n.to_string())
    };
    pick(ttf_parser::name_id::TYPOGRAPHIC_FAMILY).or_else(|| pick(ttf_parser::name_id::FAMILY)).map(Into::into)
}

/// ServerFonts._download's adaptive chunk: 150 ms per reply.
fn next_chunk(received: usize, elapsed: Duration) -> usize {
    let millis = elapsed.as_millis().max(1) as f64;
    ((received as f64 * 150. / millis) as usize).clamp(MIN_CHUNK, MAX_CHUNK)
}

/// A verified `font_asset` reply's bytes.
fn chunk(reply: &Value, face: &Face, offset: u64) -> Option<Vec<u8>> {
    let asset = &reply["font_asset"];
    let valid = asset["sha256"].as_str() == Some(face.hash.as_str())
        && asset["offset"].as_u64() == Some(offset)
        && asset["total"].as_u64() == Some(face.bytes);
    let data = base64::engine::general_purpose::STANDARD.decode(asset["data"].as_str()?).ok()?;
    (valid && !data.is_empty() && offset + data.len() as u64 <= face.bytes).then_some(data)
}

/// Shared by every window: the cache, and what the text system holds.
#[derive(Default)]
pub(crate) struct Store {
    cache: Option<Arc<Mutex<FontCache>>>,
    /// Faces added to the text system: (hash, face_index) → family so
    /// multi-face `.ttc` collections resolve each face index independently.
    loaded: BTreeMap<(FontHash, u32), SharedString>,
    /// Files whose raw bytes have already been registered with the text system.
    added_files: BTreeSet<FontHash>,
    /// The fonts built into the app: (hash, face_index) → family.
    bundled: Option<Arc<BTreeMap<(FontHash, u32), SharedString>>>,
    /// Installed family names (desktop, plus Android system emoji stand-in check).
    installed: Option<Arc<HashSet<String>>>,
    /// Faces being downloaded, and the window downloading each.
    downloads: BTreeMap<FontHash, (EntityId, u64)>,
    jobs: HashMap<EntityId, Job>,
    /// The Settings tab's last reading, at most once a second.
    stats: StatsReading,
}
impl Global for Store {}

/// How often the Settings tab rescans the font cache.
const STATS_REFRESH: Duration = Duration::from_secs(1);

/// The font cache size the Settings tab shows: one background scan at a
/// time, the last reading kept until the next finishes, and scans started
/// before a clear or a finished download discarded.
#[derive(Debug, Default)]
struct StatsReading {
    /// The last (bytes, files) reading.
    last: Option<(u64, u64)>,
    /// When the last scan of the current cache finished, or failed.
    checked: Option<Instant>,
    /// Bumped when the cache changes under a reading.
    epoch: u64,
    /// The epoch of the scan in flight.
    running: Option<u64>,
}

impl StatsReading {
    /// The epoch a new scan reads for, if one is due and none is running.
    fn begin(&mut self, now: Instant) -> Option<u64> {
        if self.running.is_some() || self.checked.is_some_and(|at| now.saturating_duration_since(at) < STATS_REFRESH) {
            return None;
        }
        self.running = Some(self.epoch);
        self.running
    }

    /// A scan for `epoch` finished with `read` (`None`: the cache was busy or
    /// unreadable). Whether the page should redraw: for a new reading, or
    /// so a scan discarded as stale is started again.
    fn finish(&mut self, epoch: u64, read: Option<(u64, u64)>, now: Instant) -> bool {
        if self.running == Some(epoch) {
            self.running = None;
        }
        if epoch != self.epoch {
            return true;
        }
        self.checked = Some(now);
        let changed = read.is_some_and(|read| self.last != Some(read));
        if read.is_some() {
            self.last = read;
        }
        changed
    }

    /// The cache changed: rescan on the next look and drop any reading in flight.
    fn invalidate(&mut self) {
        self.epoch += 1;
        self.checked = None;
    }
}

/// One window's font set.
#[derive(Default)]
struct Job {
    signature: String,
    generation: u64,
    running: bool,
    complete: bool,
    failed_at: Option<Instant>,
    /// Each slot's family once its face is ready.
    resolved: Vec<Option<SharedString>>,
    progress: Progress,
    /// The window's server and the window itself, so the server list can
    /// find the progress without reading a window that may be drawing.
    url: Option<String>,
    owner: Option<WeakEntity<Desktop>>,
    /// Bytes of the faces still missing once the regular face was ready,
    /// and how many of them arrived (ServerFonts.fetching / fetched).
    fetching: u64,
    fetched: u64,
}

/// What a window's fonts are doing, for its server card and the phone's
/// restore cover (ServerFonts._report / _fail).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Progress {
    #[default]
    Ready,
    /// The regular face is not ready yet: "Loading server fonts…", with
    /// its download's percent once one runs.
    Loading(Option<u32>),
    /// Panes draw; other faces still arrive ("Connected · fetching fonts").
    Fetching(u32),
    /// `ready`: whether the regular face had arrived (ServerFonts.ready).
    Failed { ready: bool, status: crate::servers::Status },
}

impl Progress {
    /// The card's status line (RemoteConnection's state message).
    pub(crate) fn status(&self) -> Option<crate::servers::Status> {
        use crate::servers::Status;
        match self {
            Progress::Ready => None,
            Progress::Loading(None) => Some("Loading server fonts…".into()),
            Progress::Loading(Some(percent)) => Some(Status::with("Loading server fonts… %d%%", [percent.to_string()])),
            Progress::Fetching(percent) => Some(Status::with("Connected · fetching fonts %d%%", [percent.to_string()])),
            Progress::Failed { status, .. } => Some(status.clone()),
        }
    }
}

/// The font progress of an open window connected to `url`; never reads
/// a window, so the server list may ask while that window draws.
pub(crate) fn progress(url: &str, cx: &App) -> Progress {
    let Some(store) = cx.try_global::<Store>() else { return Progress::Ready };
    let live = store.jobs.values().filter(|job| job.url.as_deref() == Some(url) && job.owner.as_ref().is_some_and(|owner| owner.upgrade().is_some()));
    live.map(|job| job.progress.clone()).find(|p| *p != Progress::Ready).unwrap_or_default()
}

/// The bytes of the distinct faces not ready yet.
fn missing_bytes(manifest: &Manifest, resolved: &[Option<SharedString>]) -> u64 {
    let mut seen = BTreeSet::new();
    manifest.faces.iter().zip(resolved).filter(|(face, ready)| ready.is_none() && seen.insert(face.hash.clone())).map(|(face, _)| face.bytes).sum()
}

/// ServerFonts._report: `received` of the face in flight's `length`.
fn report_percent(job: &Job, received: u64, length: u64) -> Progress {
    if job.resolved.first().is_none_or(Option::is_none) {
        return Progress::Loading(Some((100 * received / length.max(1)) as u32));
    }
    Progress::Fetching((100 * (job.fetched + received) / job.fetching.max(1)).min(99) as u32)
}

/// Sets the job's progress and redraws the server cards when it changed.
fn set_progress(id: EntityId, generation: u64, cx: &mut App, progress: impl FnOnce(&Job) -> Progress) {
    let Some(job) = cx.default_global::<Store>().jobs.get_mut(&id).filter(|job| job.generation == generation) else { return };
    let next = progress(job);
    if job.progress != next {
        job.progress = next;
        crate::servers::refresh_cards(cx);
    }
}

impl Store {
    fn cache(&mut self) -> Result<Arc<Mutex<FontCache>>> {
        if self.cache.is_none() {
            let directory = crate::commands::font_cache_directory()
                .ok_or_else(|| anyhow::anyhow!("Missing font cache directory"))?;
            self.cache = Some(Arc::new(Mutex::new(FontCache::new(directory))));
        }
        Ok(self.cache.clone().unwrap())
    }

    /// Android system CBDT color emoji family used ONLY while slot 6 is still
    /// downloading, so wide emojis never flash monochrome white in the meantime.
    fn emoji_standin(&self) -> Option<String> {
        if !cfg!(target_os = "android") {
            return None;
        }
        let installed = self.installed.as_ref()?;
        ["Noto Color Emoji", "SamsungColorEmoji"]
            .into_iter()
            .find(|name| installed.contains(*name))
            .map(str::to_owned)
    }

    /// A face ready without I/O: loaded, bundled or (desktop) installed.
    fn ready(&self, face: &Face) -> Option<SharedString> {
        let key = (face.hash.clone(), face.index);
        if let Some(family) = self.loaded.get(&key).or_else(|| self.bundled.as_ref()?.get(&key)) {
            return Some(family.clone());
        }
        if cfg!(target_os = "ios")
            && face.names.first().map(String::as_str) == Some("Apple Color Emoji")
        {
            return Some("Apple Color Emoji".into());
        }
        if cfg!(any(target_os = "ios", target_os = "android")) {
            return None;
        }
        let installed = self.installed.as_ref()?;
        face.names.iter().find(|name| installed.contains(*name)).map(|name| name.clone().into())
    }
}

/// The Settings tab's font cache line.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) struct Status {
    pub bytes: u64,
    pub files: u64,
    pub downloading: bool,
}

/// The mobile Settings page redraws during downloads. Keep its one-second
/// refresh with the page so closing it also cancels the pending notification.
#[derive(Default)]
pub(crate) struct CacheRefresh(std::cell::RefCell<Option<Task<()>>>);

impl CacheRefresh {
    /// Returns true when this update started a timer.
    pub(crate) fn update<T: 'static>(&self, downloading: bool, cx: &mut Context<T>) -> bool {
        let mut timer = self.0.borrow_mut();
        if !downloading {
            *timer = None;
            return false;
        }
        if timer.as_ref().is_some_and(|task| !task.is_ready()) { return false; }
        *timer = Some(cx.spawn(async |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
        true
    }
}

/// Cache size and whether a download is under way.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn status(cx: &mut App) -> Status {
    refresh_stats(cx);
    let store = cx.default_global::<Store>();
    let (bytes, files) = store.stats.last.unwrap_or_default();
    Status { bytes, files, downloading: !store.downloads.is_empty() }
}

/// Rescans the font cache on the background executor when a reading is due.
/// The directory walk never runs on the UI thread, and the page redraws only
/// when the reading changes (or a stale one must be retaken), so no loop.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn refresh_stats(cx: &mut App) {
    let store = cx.default_global::<Store>();
    let Some(epoch) = store.stats.begin(Instant::now()) else { return };
    let Ok(cache) = store.cache() else {
        store.stats.finish(epoch, None, Instant::now());
        return;
    };
    cx.spawn(async move |cx| {
        // A download may be hashing or writing a face. Keep the last reading
        // until the worker releases the cache instead of waiting for it.
        let read = cx
            .background_spawn(async move {
                let guard = cache.try_lock().ok()?;
                guard.stats().ok().map(|stats| (stats.bytes, stats.files))
            })
            .await;
        cx.update(|cx| {
            if cx.default_global::<Store>().stats.finish(epoch, read, Instant::now()) {
                crate::servers::refresh_cards(cx);
            }
        });
    })
    .detach();
}

/// ServerFonts.clear_cache: downloaded files go; loaded fonts stay in
/// memory, so open terminals keep drawing with them.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn clear(cx: &mut App) -> Result<CacheStats, String> {
    let store = cx.default_global::<Store>();
    if !store.downloads.is_empty() {
        return Err("Wait for the current font download to finish.".into());
    }
    store.stats.invalidate();
    let cache = store.cache().map_err(|e| e.to_string())?;
    let mut cache = cache.lock().map_err(|e| e.to_string())?;
    cache.clear().map_err(|e| format!("{e:#}"))
}

/// Add the app's fonts to the text system at launch.
pub(crate) fn add_bundled(cx: &mut App) {
    for &bytes in BUNDLED_FONTS {
        cx.text_system().add_fonts(vec![Cow::Borrowed(bytes)]).expect("bundled font");
    }
}

pub(super) fn window_closed(id: EntityId, cx: &mut App) {
    if cx.has_global::<Store>() {
        cx.global_mut::<Store>().jobs.remove(&id);
        // The worker releases its download lock after outstanding file I/O finishes.
    }
}

impl Desktop {
    /// The topology's `terminal_font` arrived: draw with every face that is
    /// ready now and fetch the rest.
    pub(crate) fn server_fonts(&mut self, value: &Value, cx: &mut Context<Self>) {
        let connection = self.connection_generation;
        let signature = format!("{connection}:{value}");
        let id = cx.entity_id();
        let owner = cx.weak_entity();
        let manifest = match manifest(value) {
            Ok(manifest) => manifest,
            Err(message) => {
                let url = self.remote_url.clone();
                let job = cx.default_global::<Store>().jobs.entry(id).or_default();
                if job.signature != signature {
                    *job = Job { signature, generation: job.generation + 1, url, owner: Some(owner), ..Default::default() };
                    self.fonts_failed(false, message.into(), cx);
                }
                return;
            }
        };
        let desktop = !cfg!(any(target_os = "ios", target_os = "android"));
        let store = cx.default_global::<Store>();
        if (desktop || cfg!(target_os = "android")) && store.installed.is_none() {
            store.installed = Some(Arc::new(HashSet::new()));
            let names: HashSet<String> = cx.text_system().all_font_names().into_iter().collect();
            cx.default_global::<Store>().installed = Some(Arc::new(names));
        }
        let store = cx.default_global::<Store>();
        let job = store.jobs.entry(id).or_default();
        if job.signature == signature {
            if job.complete || job.running || job.failed_at.is_some_and(|at| at.elapsed() < RETRY) {
                return;
            }
        } else {
            let generation = job.generation + 1;
            *job = Job { signature, generation, resolved: vec![None; manifest.faces.len()], ..Default::default() };
        }
        let mut resolved = std::mem::take(&mut store.jobs.get_mut(&id).unwrap().resolved);
        for (slot, face) in manifest.faces.iter().enumerate() {
            if resolved[slot].is_none() {
                resolved[slot] = store.ready(face);
            }
        }
        let complete = resolved.iter().all(Option::is_some);
        let fonts = Rc::new(font_set_with_standin(&manifest, &resolved, store.emoji_standin()));
        let job = store.jobs.get_mut(&id).unwrap();
        job.url = self.remote_url.clone();
        job.owner = Some(owner);
        // ServerFonts.prepare: "Loading server fonts…" until the regular
        // face is ready, then the rest count from zero.
        job.progress = match (complete, resolved[0].is_some()) {
            (true, _) => Progress::Ready,
            (false, false) => Progress::Loading(None),
            (false, true) => Progress::Fetching(0),
        };
        job.fetching = missing_bytes(&manifest, &resolved);
        job.fetched = 0;
        job.resolved = resolved;
        job.complete = complete;
        job.running = !complete;
        job.failed_at = None;
        let generation = job.generation;
        crate::servers::refresh_cards(cx);
        if *self.fonts != *fonts {
            self.fonts = fonts;
            cx.notify();
        }
        if complete {
            return;
        }
        cx.spawn(async move |ui, cx| {
            let result = fetch(&ui, id, generation, connection, &manifest, cx).await;
            let still_connected = ui.update(cx, |ui, _| ui.connection_generation == connection).unwrap_or(false);
            let _ = cx.update(|cx| {
                let store = cx.default_global::<Store>();
                store.downloads.retain(|_, owner| *owner != (id, generation));
                store.stats.invalidate();
                if !still_connected { return; }
                let Some(job) = store.jobs.get_mut(&id).filter(|job| job.generation == generation) else { return };
                job.running = false;
                let ready = job.resolved.first().is_some_and(Option::is_some);
                match result {
                    Ok(()) => {
                        job.complete = true;
                        job.progress = Progress::Ready;
                        crate::servers::refresh_cards(cx);
                    }
                    Err(error) => {
                        job.failed_at = Some(Instant::now());
                        let _ = ui.update(cx, |ui, cx| ui.fonts_failed(ready, failure(&error), cx));
                    }
                }
            });
        })
        .detach();
    }
}

impl Desktop {
    /// ServerFonts._fail. Before the regular face is ready a phone drops
    /// the server, whose card reads "Connection error · …"
    /// (RemoteManager._connection_failed); otherwise Messages says why.
    fn fonts_failed(&mut self, ready: bool, status: crate::servers::Status, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        if let Some(job) = cx.default_global::<Store>().jobs.get_mut(&id) {
            job.progress = Progress::Failed { ready, status: status.clone() };
        }
        let text = status.text(graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0));
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if !ready && let Some(url) = self.remote_url.clone() {
            crate::servers::fonts_failed(&url, text, cx);
            return;
        }
        crate::servers::refresh_cards(cx);
        self.messages.warn(text);
        cx.notify();
    }
}

/// The catalog message for a failed fetch (ServerFonts._fail's texts).
fn failure(error: &anyhow::Error) -> crate::servers::Status {
    use crate::servers::Status;
    let text = format!("{error:#}");
    for known in [WRITE_FAILED, LOAD_FAILED] {
        if text.starts_with(known) {
            return known.into();
        }
    }
    Status::with("Server font download failed: %s", [text])
}

const WRITE_FAILED: &str = "Cannot write server font cache";
/// RemoteClient: the text system refused the face.
const LOAD_FAILED: &str = "Cannot load server font";

/// Record `family` for every slot holding `(hash, index)` and redraw with it.
fn publish(ui: &WeakEntity<Desktop>, id: EntityId, generation: u64, manifest: &Manifest, hash: &FontHash, index: u32, family: SharedString, cx: &mut AsyncApp) {
    let fonts = cx.update(|cx| {
        let standin = cx.default_global::<Store>().emoji_standin();
        let job = cx.default_global::<Store>().jobs.get_mut(&id).filter(|job| job.generation == generation)?;
        let was_ready = job.resolved[0].is_some();
        let mut changed = false;
        for (slot, face) in manifest.faces.iter().enumerate() {
            if face.hash == *hash && face.index == index && job.resolved[slot].is_none() {
                job.resolved[slot] = Some(family.clone());
                changed = true;
            }
        }
        // ServerFonts.prepare/_download: once the regular face is ready the
        // rest count from zero; each later face adds its bytes.
        if !was_ready && job.resolved[0].is_some() {
            job.fetching = missing_bytes(manifest, &job.resolved);
            job.fetched = 0;
        } else if was_ready && changed {
            let still_missing = manifest
                .faces
                .iter()
                .enumerate()
                .any(|(slot, face)| face.hash == *hash && job.resolved[slot].is_none());
            if !still_missing {
                job.fetched += manifest.faces.iter().find(|face| face.hash == *hash).map_or(0, |face| face.bytes);
            }
        }
        let fonts = changed.then(|| Rc::new(font_set_with_standin(manifest, &job.resolved, standin)));
        let complete = job.resolved.iter().all(Option::is_some);
        set_progress(id, generation, cx, |job| if complete { Progress::Ready } else { report_percent(job, 0, 0) });
        Some(fonts)
    });
    if let Some(Some(fonts)) = fonts {
        let _ = ui.update(cx, |ui, cx| {
            ui.fonts = fonts;
            ui.title_layouts.clear();
            ui.mod_panels.borrow_mut().invalidate_text();
            cx.notify();
        });
    }
}

/// Make every face ready, the regular face first. Stops quietly when the
/// window closes or a newer manifest replaces this one.
async fn fetch(ui: &WeakEntity<Desktop>, id: EntityId, generation: u64, connection: u64, manifest: &Manifest, cx: &mut AsyncApp) -> Result<()> {
    let current = |cx: &mut AsyncApp| -> Result<()> {
        let live = ui.update(cx, |ui, _| ui.connection_generation == connection)?
            && cx.update(|cx| cx.default_global::<Store>().jobs.get(&id).is_some_and(|j| j.generation == generation));
        anyhow::ensure!(live, "Canceled");
        Ok(())
    };
    let cache = cx.update(|cx| cx.default_global::<Store>().cache())?;
    if cx.update(|cx| cx.default_global::<Store>().bundled.is_none()) {
        let bundled = cx.background_spawn(async {
            BUNDLED_FONTS.iter().filter_map(|b| Some(((FontHash::of(b), 0), family_of(b, 0)?))).collect::<BTreeMap<_, _>>()
        }).await;
        cx.update(|cx| cx.default_global::<Store>().bundled = Some(Arc::new(bundled)));
    }
    let local = !ui.update(cx, |ui, _| ui.connection.client.is_remote())?;
    let mut seen = BTreeSet::new();
    for (slot, face) in manifest.faces.iter().enumerate() {
        let already_resolved = cx.update(|cx| {
            cx.default_global::<Store>()
                .jobs
                .get(&id)
                .is_some_and(|j| j.generation == generation && j.resolved.get(slot).is_some_and(Option::is_some))
        });
        if already_resolved || !seen.insert((face.hash.clone(), face.index)) {
            continue;
        }
        // Another window may be downloading this face; wait for it.
        loop {
            current(cx)?;
            let (ready, busy) = cx.update(|cx| {
                let store = cx.default_global::<Store>();
                let ready = store.ready(face);
                let busy = store.downloads.contains_key(&face.hash);
                if ready.is_none() && !busy {
                    store.downloads.insert(face.hash.clone(), (id, generation));
                }
                (ready, busy)
            });
            if let Some(family) = ready {
                publish(ui, id, generation, manifest, &face.hash, face.index, family, cx);
                break;
            }
            if !busy {
                let owned = if local { owner_file(ui, connection, &cache, face, cx).await } else { None };
                let path = match owned {
                    Some(path) => path,
                    None => download(ui, connection, &cache, face, &current, &|offset, cx: &mut AsyncApp| {
                        cx.update(|cx| set_progress(id, generation, cx, |job| report_percent(job, offset, face.bytes)));
                    }, cx).await?,
                };
                let bytes = cx.background_spawn(async move { std::fs::read(path) }).await?;
                current(cx)?;
                let family = family_of(&bytes, face.index).ok_or_else(|| anyhow::anyhow!(LOAD_FAILED))?;
                cx.update(|cx| {
                    let need_add = !cx.default_global::<Store>().added_files.contains(&face.hash);
                    if need_add {
                        cx.text_system().add_fonts(vec![Cow::Owned(bytes)]).map_err(|e| anyhow::anyhow!("{LOAD_FAILED}: {e:#}"))?;
                    }
                    let store = cx.default_global::<Store>();
                    store.added_files.insert(face.hash.clone());
                    store.loaded.insert((face.hash.clone(), face.index), family.clone());
                    store.downloads.remove(&face.hash);
                    anyhow::Ok(())
                })?;
                publish(ui, id, generation, manifest, &face.hash, face.index, family, cx);
                break;
            }
            cx.background_executor().timer(Duration::from_millis(100)).await;
        }
    }
    current(cx)
}

/// The local owner's own file for `face` (`font_path`), if its bytes match.
/// Only a local transport gets a path; remote owners never name files here.
async fn owner_file(ui: &WeakEntity<Desktop>, connection: u64, cache: &Arc<Mutex<FontCache>>, face: &Face, cx: &mut AsyncApp) -> Option<PathBuf> {
    let request = json!({"type": "font_path", "sha256": face.hash.as_str()});
    let sequence = ui.update(cx, |ui, _| ui.connection.client.request_async(request)).ok()?.ok()?;
    let reply = Desktop::await_client_reply(ui, connection, sequence, cx).await?.ok()?;
    let path = PathBuf::from(reply["font_path"].as_str()?);
    let hash = face.hash.clone();
    cx.background_spawn(with_cache(cache, move |cache| Ok((cache.hash(&path)? == hash).then_some(path))))
        .await
        .ok()
        .flatten()
}

/// The face's verified cache file: already there, or fetched in chunks.
async fn download(
    ui: &WeakEntity<Desktop>,
    connection: u64,
    cache: &Arc<Mutex<FontCache>>,
    face: &Face,
    current: &impl Fn(&mut AsyncApp) -> Result<()>,
    report: &impl Fn(u64, &mut AsyncApp),
    cx: &mut AsyncApp,
) -> Result<PathBuf> {
    let (hash, total) = (face.hash.clone(), face.bytes);
    let cached = {
        let hash = hash.clone();
        cx.background_spawn(with_cache(cache, move |cache| {
            let path = cache.path(&hash);
            Ok((path.is_file() && cache.hash(&path)? == hash).then_some(path))
        }))
        .await
        .ok()
        .flatten()
    };
    if let Some(path) = cached {
        return Ok(path);
    }
    let start = {
        let hash = hash.clone();
        cx.background_spawn(with_cache(cache, move |cache| cache.begin(&hash, total, cfg!(any(target_os = "ios", target_os = "android"))))).await
    };
    let mut offset = start.map_err(|e| anyhow::anyhow!("{WRITE_FAILED}: {e:#}"))?;
    let mut size = MIN_CHUNK;
    while offset < total {
        current(cx)?;
        let started = Instant::now();
        let request = json!({"type":"font_asset","sha256":hash.as_str(),"offset":offset,"max_bytes":size});
        let sequence = ui.update(cx, |ui, _| ui.connection.client.request_async(request))??;
        let reply = loop {
            cx.background_executor().timer(Duration::from_millis(8)).await;
            if let Err(error) = current(cx) {
                let _ = ui.update(cx, |ui, _| {
                    if ui.connection_generation == connection {
                        ui.connection.client.cancel_request(sequence);
                    }
                });
                return Err(error);
            }
            if let Some(reply) = ui.update(cx, |ui, _| ui.connection.client.take_reply(sequence))? {
                break reply?;
            }
            if started.elapsed() > Duration::from_secs(60) {
                let _ = ui.update(cx, |ui, _| ui.connection.client.cancel_request(sequence));
                anyhow::bail!("Font reply timed out");
            }
        };
        let data = chunk(&reply, face, offset).ok_or_else(|| anyhow::anyhow!("Invalid font chunk"))?;
        let received = data.len();
        let hash = hash.clone();
        offset = cx
            .background_spawn(with_cache(cache, move |cache| cache.append(&hash, total, offset, &data)))
            .await
            .map_err(|e| anyhow::anyhow!("{WRITE_FAILED}: {e:#}"))?;
        size = next_chunk(received, started.elapsed());
        report(offset, cx);
    }
    cx.background_spawn(with_cache(cache, move |cache| cache.finish(&hash, total))).await
}

/// Cache file work for a background thread.
fn with_cache<T: Send + 'static>(
    cache: &Arc<Mutex<FontCache>>,
    work: impl FnOnce(&mut FontCache) -> Result<T> + Send + 'static,
) -> impl std::future::Future<Output = Result<T>> + Send + 'static {
    let cache = cache.clone();
    async move { work(&mut *cache.lock().map_err(|e| anyhow::anyhow!("{e}"))?) }
}

#[cfg(test)]
mod tests {
    use super::{
        BUNDLED_FONTS, Duration, Face, FontHash, Job, MAX_CHUNK, MAX_FONT_BYTES, MIN_CHUNK, Progress, STAND_IN, Value, WRITE_FAILED, chunk,
        failure, family_of, font_set, json, manifest, missing_bytes, next_chunk, report_percent,
    };
    use base64::Engine as _;

    /// The Settings tab's cache scan runs off the UI thread, one at a time,
    /// keeps showing the last reading meanwhile, and never redraws in a loop.
    #[test]
    fn cache_stats_scan_once_at_a_time_and_keep_the_last_reading() {
        use super::{STATS_REFRESH, StatsReading};
        let t0 = std::time::Instant::now();
        let mut stats = StatsReading::default();
        let first = stats.begin(t0).expect("the first look scans");
        assert_eq!(stats.begin(t0), None, "single flight");
        assert_eq!(stats.last, None);
        assert!(stats.finish(first, Some((10, 2)), t0), "a new reading redraws");
        assert_eq!(stats.last, Some((10, 2)));
        // The redraw that shows it does not scan again: no refresh loop.
        assert_eq!(stats.begin(t0), None);
        assert_eq!(stats.begin(t0 + STATS_REFRESH / 2), None);
        // A due rescan keeps the last reading until it finishes.
        let again = stats.begin(t0 + STATS_REFRESH).expect("due after the refresh interval");
        assert_eq!(stats.last, Some((10, 2)));
        assert!(!stats.finish(again, Some((10, 2)), t0 + STATS_REFRESH), "an unchanged reading does not redraw");
        // A busy cache (a download holds it) keeps the reading and waits a full interval.
        let busy = stats.begin(t0 + STATS_REFRESH * 2).unwrap();
        assert!(!stats.finish(busy, None, t0 + STATS_REFRESH * 2));
        assert_eq!(stats.last, Some((10, 2)));
        assert_eq!(stats.begin(t0 + STATS_REFRESH * 2), None);
    }

    /// A scan started before Clear font cache or a finished download is
    /// discarded, and a fresh one starts on the next look.
    #[test]
    fn cache_stats_discard_a_scan_from_before_a_clear() {
        use super::StatsReading;
        let t0 = std::time::Instant::now();
        let mut stats = StatsReading::default();
        let first = stats.begin(t0).unwrap();
        stats.finish(first, Some((10, 2)), t0);
        let before_clear = stats.begin(t0 + super::STATS_REFRESH).unwrap();
        stats.invalidate();
        // Still one scan at a time: the stale one must end first.
        assert_eq!(stats.begin(t0 + super::STATS_REFRESH), None);
        assert!(stats.finish(before_clear, Some((10, 2)), t0 + super::STATS_REFRESH), "redraw to scan again");
        assert_eq!(stats.last, Some((10, 2)), "the stale result is dropped, the shown one kept");
        let after_clear = stats.begin(t0 + super::STATS_REFRESH).expect("rescans at once after the clear");
        assert!(stats.finish(after_clear, Some((0, 0)), t0 + super::STATS_REFRESH));
        assert_eq!(stats.last, Some((0, 0)));
        // Invalidation with nothing in flight rescans on the next look too.
        stats.invalidate();
        assert!(stats.begin(t0 + super::STATS_REFRESH).is_some());
    }

    /// The Settings page's `status` never walks the cache directory or waits
    /// for its lock on the UI thread.
    #[test]
    fn cache_status_does_not_scan_inline() {
        let source = include_str!("server_fonts.rs");
        let body = &source[source.find("pub(crate) fn status(cx: &mut App) -> Status {").unwrap()..];
        let body = &body[..body.find("\n}").unwrap()];
        assert!(body.contains("refresh_stats(cx);"));
        assert!(!body.contains(".stats()") && !body.contains("lock()"), "{body}");
        let refresh = &source[source.find("fn refresh_stats(cx: &mut App) {").unwrap()..];
        let refresh = &refresh[..refresh.find("\n}").unwrap()];
        let scan = refresh.find(".stats()").unwrap();
        assert!(refresh[..scan].contains("background_spawn"), "the scan runs on the background executor");
        assert!(refresh.contains("try_lock()") && !refresh.contains(".lock()"));
    }

    fn listing(hashes: &[&str]) -> Value {
        json!({"faces": hashes.iter().map(|h| json!({"sha256": h, "bytes": 10, "families": ["Face"], "features": {}, "variations": {}, "symbol_range": null})).collect::<Vec<_>>(),
            "config": {"family": "Server Mono", "paths": [], "fallbacks": ["CJK"], "symbol_maps": [{"first": 57344, "last": 63743, "family": "Icons"}],
                "ligatures": false, "features": {"ss01": 1}}})
    }

    #[test]
    fn manifest_slots_name_their_configured_families() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let mut set = listing(&[&a, &a, &a, &a, &b, &b, &a, &b, &b, &b, &b, &a, &a, &a, &a]);
        for slot in 11..15 {
            set["faces"][slot]["symbol_range"] = json!([57344, 63743]);
        }
        let listed = manifest(&set).unwrap();
        assert_eq!(listed.faces[0].names, ["Server Mono", "Face"]);
        assert_eq!(listed.faces[4].names, ["Face"]);
        assert_eq!(listed.faces[8].names, ["CJK", "Face"]);
        assert_eq!(listed.faces[12].names, ["Icons", "Face"]);
        assert_eq!(listed.faces[12].symbol_range, Some((57344, 63743)));
        assert_eq!(listed.faces[1].hash.as_str(), a);
        assert_eq!(listed.faces[5].hash.as_str(), "b".repeat(64));
        // Too few faces, a partial family, bad hashes and impossible sizes are rejected.
        assert_eq!(manifest(&listing(&[a.as_str(); 6])).err(), Some("Server font manifest has no complete font set"));
        assert_eq!(manifest(&listing(&[a.as_str(); 9])).err(), Some("Invalid server font manifest"));
        assert_eq!(manifest(&listing(&["../escape"; 7])).err(), Some("Invalid server font manifest"));
        let mut huge = listing(&[a.as_str(); 7]);
        huge["faces"][3]["bytes"] = json!(MAX_FONT_BYTES + 1);
        assert_eq!(manifest(&huge).err(), Some("Invalid server font manifest"));
        // ServerFonts.prepare's metadata check runs first.
        let mut bare = listing(&[a.as_str(); 7]);
        bare["faces"][2].as_object_mut().unwrap().remove("variations");
        assert_eq!(manifest(&bare).err(), Some("Invalid server font face metadata"));
        assert_eq!(manifest(&json!({})).err(), Some("Invalid server font manifest"));
    }

    #[test]
    fn progress_reads_like_server_fonts_report() {
        let a = "a".repeat(64);
        let listed = manifest(&listing(&[a.as_str(); 7])).unwrap();
        let mut job = Job { resolved: vec![None; 7], ..Default::default() };
        assert_eq!(report_percent(&job, 5, 10), Progress::Loading(Some(50)));
        job.resolved[0] = Some("Server Mono".into());
        // Slots sharing a file count once.
        assert_eq!(missing_bytes(&listed, &job.resolved), 10);
        job.fetching = 200;
        job.fetched = 100;
        assert_eq!(report_percent(&job, 50, 100), Progress::Fetching(75));
        assert_eq!(report_percent(&job, 100, 100), Progress::Fetching(99));
        assert_eq!(Progress::Loading(None).status().unwrap().text("en-US"), "Loading server fonts…");
        assert_eq!(Progress::Fetching(7).status().unwrap().text("en-US"), "Connected · fetching fonts 7%");
        assert_eq!(failure(&anyhow::anyhow!("{WRITE_FAILED}: disk full")).text("en-US"), WRITE_FAILED);
        assert_eq!(failure(&anyhow::anyhow!("Font reply timed out")).text("en-US"), "Server font download failed: Font reply timed out");
    }

    #[test]
    fn a_late_cjk_face_updates_wide_cell_fallbacks_without_replacing_the_primary_styles() {
        // Only the four CJK slots share a file and face index.
        let files: Vec<_> = (0..8u8).map(|slot| FontHash::of(&[slot; 10])).collect();
        let mut hashes: Vec<_> = files[..7].iter().map(FontHash::as_str).collect();
        hashes.extend([files[7].as_str(); 4]);
        let listed = manifest(&listing(&hashes)).unwrap();
        let mut resolved = vec![None; 11];
        for (slot, name) in ["Mono", "Bold", "Italic", "Bold Italic", "Emoji", "Symbols", "Color"].into_iter().enumerate() {
            resolved[slot] = Some(name.into());
        }
        let pending = font_set(&listed, &resolved);
        assert_eq!(missing_bytes(&listed, &resolved), 10);
        for slot in &mut resolved[7..] {
            *slot = Some("CJK".into());
        }
        assert_eq!(missing_bytes(&listed, &resolved), 0);
        let ready = font_set(&listed, &resolved);
        for (text, wide, bold, italic, family) in [
            ("A", false, false, false, "Mono"),
            ("한", true, true, false, "Bold"),
            ("글", true, false, true, "Italic"),
            ("🚀", true, false, false, "Mono"),
        ] {
            let before = pending.face(text, wide, bold, italic);
            let after = ready.face(text, wide, bold, italic);
            assert_eq!(before.family.as_ref(), family);
            assert_eq!(after.family, before.family);
            if wide {
                assert_eq!(before.fallbacks.unwrap().0.to_vec(), ["Color", "Emoji", "Symbols"]);
                assert_eq!(after.fallbacks.unwrap().0.to_vec(), ["CJK", "Color", "Emoji", "Symbols"]);
            }
        }
    }

    #[test]
    fn ready_slots_make_the_font_set() {
        let a = "a".repeat(64);
        let mut set = listing(&[a.as_str(); 15]);
        for slot in 11..15 {
            set["faces"][slot]["symbol_range"] = json!([57344, 63743]);
        }
        let listed = manifest(&set).unwrap();
        let mut resolved = vec![None; 15];
        assert_eq!(font_set(&listed, &resolved).family.as_ref(), STAND_IN);
        resolved[0] = Some("Server Mono".into());
        resolved[6] = Some("Noto Color Emoji".into());
        resolved[9] = Some("CJK".into());
        resolved[12] = Some("Icons".into());
        let fonts = font_set(&listed, &resolved);
        assert_eq!(fonts.family.as_ref(), "Server Mono");
        let face = fonts.face("가", true, false, false);
        assert_eq!(face.fallbacks.unwrap().0.to_vec(), ["CJK", "Noto Color Emoji"]);
        assert_eq!(fonts.face("\u{e0b0}", false, false, false).family.as_ref(), "Icons");
        assert!(fonts.primary().features.0.contains(&("liga".into(), 0)));
    }

    /// `paths` picks files, not styles of a family: a bold file in the regular
    /// slot draws bold, and a regular file in the bold slot does not.
    #[test]
    fn a_file_in_a_style_slot_keeps_its_own_weight_and_style() {
        use gpui::{FontStyle, FontWeight};
        let a = "a".repeat(64);
        let mut set = listing(&[a.as_str(); 15]);
        for slot in 11..15 {
            set["faces"][slot]["symbol_range"] = json!([57344, 63743]);
        }
        for (slot, weight, italic) in [(0, 700, false), (1, 400, false), (2, 400, false), (3, 400, true)] {
            set["faces"][slot]["weight"] = json!(weight);
            set["faces"][slot]["italic"] = json!(italic);
        }
        let look = |set: &Value, bold, italic| {
            let face = font_set(&manifest(set).unwrap(), &vec![Some("Mono".into()); 15]).face("a", false, bold, italic);
            (face.weight, face.style)
        };
        assert_eq!(look(&set, true, false), (FontWeight::BOLD, FontStyle::Normal), "a family still picks by style");
        set["config"]["paths"] = json!(["bold.ttf", "regular.ttf", "regular.ttf", "italic.ttf"]);
        assert_eq!(look(&set, false, false), (FontWeight::BOLD, FontStyle::Normal));
        assert_eq!(look(&set, true, false), (FontWeight::NORMAL, FontStyle::Normal));
        assert_eq!(look(&set, false, true), (FontWeight::NORMAL, FontStyle::Normal));
        assert_eq!(look(&set, true, true), (FontWeight::NORMAL, FontStyle::Italic));
        let fonts = font_set(&manifest(&set).unwrap(), &vec![Some("Mono".into()); 15]);
        assert_eq!(fonts.primary().weight, FontWeight::BOLD);
        assert_eq!(font_set(&manifest(&set).unwrap(), &vec![None; 15]).primary().weight, FontWeight::NORMAL, "the stand-in");
        set["faces"][0]["weight"] = Value::Null;
        assert!(manifest(&set).is_err());
    }

    #[test]
    fn bundled_files_name_the_stand_in() {
        assert_eq!(family_of(BUNDLED_FONTS[1], 0).as_deref(), Some(STAND_IN));
        assert_eq!(family_of(BUNDLED_FONTS[2], 0).as_deref(), Some(STAND_IN));
        assert_eq!(family_of(BUNDLED_FONTS[5], 0).as_deref(), Some("Noto Emoji"));
        assert_eq!(family_of(BUNDLED_FONTS[6], 0).as_deref(), Some("JuliaMono"));
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        assert_eq!(family_of(BUNDLED_FONTS[7], 0).as_deref(), Some("Noto Color Emoji"));
    }

    #[test]
    fn bundled_juliamono_covers_text_spinner_dingbats_without_stand_in_intercept() {
        let regular = ttf_parser::Face::parse(BUNDLED_FONTS[1], 0).unwrap();
        let julia = ttf_parser::Face::parse(BUNDLED_FONTS[6], 0).unwrap();
        for ch in ['\u{2722}', '\u{2733}', '\u{273b}', '\u{273d}'] {
            assert!(
                regular.glyph_index(ch).is_none_or(|g| g.0 == 0),
                "stand-in JetBrainsMono must not intercept text dingbat U+{:04X}",
                u32::from(ch),
            );
            assert!(
                julia.glyph_index(ch).is_some_and(|g| g.0 != 0),
                "bundled JuliaMono must contain text dingbat U+{:04X}",
                u32::from(ch),
            );
        }
        assert!(
            regular.glyph_index('\u{23f0}').is_none_or(|g| g.0 == 0),
            "stand-in JetBrainsMono must not intercept clock emoji U+23F0",
        );
        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            let color = ttf_parser::Face::parse(BUNDLED_FONTS[7], 0).unwrap();
            assert!(
                color.glyph_index('\u{23f0}').is_some_and(|g| g.0 != 0),
                "bundled Noto Color Emoji must contain clock emoji U+23F0",
            );
        }
    }

    #[test]
    fn per_face_features_and_variations_are_preserved_per_slot() {
        let a = "a".repeat(64);
        let mut set = listing(&[a.as_str(); 15]);
        set["config"]["ligatures"] = json!(true);
        set["config"]["features"] = json!({"ss01": 1});
        set["config"]["variations"] = json!({"wght": 400.0});
        set["faces"][0]["features"] = json!({"ss01": 1, "cv01": 1});
        set["faces"][1]["features"] = json!({"ss01": 0, "ss02": 1});
        set["faces"][1]["variations"] = json!({"wght": 700.0});
        for slot in 11..15 {
            set["faces"][slot]["symbol_range"] = json!([57344, 63743]);
            set["faces"][slot]["features"] = json!({"ss05": 1});
            set["faces"][slot]["variations"] = json!({"opsz": 14.0});
        }
        let listed = manifest(&set).unwrap();
        let mut resolved = vec![None; 15];
        resolved[0] = Some("Regular Mono".into());
        resolved[1] = Some("Bold Mono".into());
        resolved[11] = Some("Icons".into());
        let fonts = font_set(&listed, &resolved);
        let regular = fonts.face("a", false, false, false);
        assert!(regular.features.0.contains(&("ss01".into(), 1)));
        assert!(regular.features.0.contains(&("cv01".into(), 1)));
        assert_eq!(regular.variations.tag_value_list(), &[("wght".to_owned(), 400.)]);
        let bold = fonts.face("a", false, true, false);
        assert!(bold.features.0.contains(&("ss01".into(), 0)));
        assert!(bold.features.0.contains(&("ss02".into(), 1)));
        assert_eq!(bold.variations.tag_value_list(), &[("wght".to_owned(), 700.)]);
        let icon = fonts.face("\u{e0b0}", false, false, false);
        assert_eq!(icon.family.as_ref(), "Icons");
        assert!(icon.features.0.contains(&("ss05".into(), 1)));
        assert!(icon.variations.tag_value_list().contains(&("opsz".to_owned(), 14.)));
    }

    #[test]
    fn chunks_must_match_the_request() {
        let face = Face { hash: FontHash::of(b"0123456789"), bytes: 10, index: 0, names: vec![], features: vec![], variations: vec![], symbol_range: None, own: None };
        let data = base64::engine::general_purpose::STANDARD.encode(b"01234");
        let reply = |offset: u64, total: u64| json!({"font_asset": {"sha256": face.hash.as_str(), "offset": offset, "total": total, "data": data}});
        assert_eq!(chunk(&reply(0, 10), &face, 0).as_deref(), Some(&b"01234"[..]));
        assert_eq!(chunk(&reply(5, 10), &face, 5).as_deref(), Some(&b"01234"[..]));
        assert!(chunk(&reply(0, 10), &face, 5).is_none());
        assert!(chunk(&reply(0, 11), &face, 0).is_none());
        assert!(chunk(&reply(6, 10), &face, 6).is_none());
    }

    #[test]
    fn chunks_aim_at_150_ms() {
        assert_eq!(next_chunk(32 * 1024, Duration::from_millis(300)), MIN_CHUNK);
        assert_eq!(next_chunk(32 * 1024, Duration::from_millis(100)), 48 * 1024);
        assert_eq!(next_chunk(64 * 1024, Duration::from_millis(1)), MAX_CHUNK);
    }

    #[test]
    fn multi_face_collection_tracks_each_face_index_independently() {
        let hash = FontHash::of(b"fake-ttc-bytes");
        let mut store = super::Store::default();
        store.added_files.insert(hash.clone());
        store.loaded.insert((hash.clone(), 0), "Family Zero".into());
        store.loaded.insert((hash.clone(), 1), "Family One".into());
        let f0 = Face { hash: hash.clone(), bytes: 14, index: 0, names: vec![], features: vec![], variations: vec![], symbol_range: None, own: None };
        let f1 = Face { hash: hash.clone(), bytes: 14, index: 1, names: vec![], features: vec![], variations: vec![], symbol_range: None, own: None };
        let f2 = Face { hash, bytes: 14, index: 2, names: vec![], features: vec![], variations: vec![], symbol_range: None, own: None };
        assert_eq!(store.ready(&f0).as_deref(), Some("Family Zero"));
        assert_eq!(store.ready(&f1).as_deref(), Some("Family One"));
        assert!(store.ready(&f2).is_none());
    }
}
