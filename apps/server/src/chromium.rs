//! A CEF host process belongs to the server, including its profile and page
//! state. The host pushes GPU frames; terminals remain VT data.
use crate::chromium_region::{self, Region};
use crate::chromium_video::Source;
use base64::{Engine, engine::general_purpose::STANDARD};
use graffitty_protocol::ChromiumRegion;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::Message;
#[cfg(not(windows))]
use std::process::{Child as ChromiumProcess, Stdio};
#[cfg(windows)]
use terminal_resource_monitor::windows::Process as ChromiumProcess;

#[path = "chromium_playwright.rs"]
mod playwright;
#[path = "chromium_last_picture.rs"]
mod last_picture;
#[cfg(target_os = "macos")]
#[path = "chromium_runtime.rs"]
mod runtime;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Waits, when dropped, for dropped chromiums to stop their processes and
/// delete temporary sessions before the server process exits.
pub struct RuntimeCleanup;
impl Drop for RuntimeCleanup {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        runtime::finish_all(Duration::from_secs(5));
    }
}

/// Where a chromium keeps its browser storage.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Profile {
    /// Generated inside the session directory.
    Temporary,
    /// A caller's directory, used in place and never deleted.
    Persistent(PathBuf),
    /// A temporary copy of a caller's profile; the template is never modified.
    Template(PathBuf),
}
impl Profile {
    /// An explicit request overrides the server default; an empty `profile`
    /// requests temporary storage.
    pub fn select(params: &Value, settings: &crate::settings::Chromium) -> Result<Self> {
        let path = |value: &str| (!value.is_empty()).then(|| PathBuf::from(value));
        Ok(match (params["profile"].as_str(), params["profile_template"].as_str()) {
            (Some(_), Some(_)) => return Err("Use either profile or profile_template, not both".into()),
            (Some(profile), None) => path(profile).map_or(Self::Temporary, Self::Persistent),
            (None, Some(template)) => Self::Template(path(template).ok_or("profile_template must name a directory")?),
            (None, None) => Self::configured(settings),
        })
    }
    /// The server default for chromiums created without an explicit profile.
    pub fn configured(settings: &crate::settings::Chromium) -> Self {
        let path = |value: &str| (!value.is_empty()).then(|| PathBuf::from(value));
        match (path(&settings.profile), path(&settings.profile_template)) {
            (Some(profile), _) => Self::Persistent(profile),
            (None, Some(template)) => Self::Template(template),
            (None, None) => Self::Temporary,
        }
    }
}

const PROFILE_LOCK: &str = ".graffitty-server.lock";
/// Process locks, endpoints and regenerable caches stay out of a template copy.
const TEMPLATE_SKIPPED: &[&str] = &[
    "SingletonLock", "SingletonCookie", "SingletonSocket", "lockfile", "DevToolsActivePort", PROFILE_LOCK,
    "Cache", "Code Cache", "GPUCache", "GrShaderCache", "GraphiteDawnCache", "ShaderCache",
    "DawnCache", "DawnGraphiteCache", "DawnWebGPUCache", "Crashpad",
];

/// Copy a template while holding its server lock so no chromium writes it meanwhile.
fn copy_template(template: &Path, target: &Path) -> Result<()> {
    if !template.is_absolute() || !template.is_dir() {
        return Err("Chromium profile template must be an existing absolute directory".into());
    }
    if fs::symlink_metadata(template.join("SingletonLock")).is_ok() {
        return Err("Chromium profile template is in use; close it before cloning".into());
    }
    let lock = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .open(template.join(PROFILE_LOCK))
        .map_err(|e| format!("Cannot open Chromium template lock in {}: {e}", template.display()))?;
    fs2::FileExt::try_lock_exclusive(&lock)
        .map_err(|_| "Chromium profile template is in use; close it before cloning")?;
    fn copy(source: &Path, target: &Path) -> std::io::Result<()> {
        fs::create_dir_all(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            if entry.file_name().to_str().is_some_and(|name| TEMPLATE_SKIPPED.contains(&name)) {
                continue;
            }
            // Symlinks are skipped so a template cannot pull outside files into the copy.
            let kind = entry.file_type()?;
            if kind.is_dir() {
                copy(&entry.path(), &target.join(entry.file_name()))?;
            } else if kind.is_file() {
                fs::copy(entry.path(), target.join(entry.file_name()))?;
            }
        }
        Ok(())
    }
    copy(template, target).map_err(|error| format!("Cannot copy Chromium profile template: {error}").into())
}

/// Own only a fresh UUID directory; never remove a caller's persistent profile.
struct SessionDirectory {
    path: PathBuf,
    delete_on_close: bool,
    /// Held for the session's lifetime; an unlocked directory has no owner.
    lock: Option<fs::File>,
}
const SESSION_LOCK: &str = ".graffitty-session.lock";
/// A session this new may still be acquiring its lock.
const NEW_SESSION_AGE: Duration = Duration::from_secs(60);
/// Without any lock to test, only a day-old session is assumed abandoned.
const UNLOCKED_SESSION_AGE: Duration = Duration::from_secs(24 * 60 * 60);
impl SessionDirectory {
    fn new(settings: &crate::settings::Chromium) -> Result<Self> {
        let root = settings.sessions_path()?;
        fs::create_dir_all(&root)
            .map_err(|e| format!("Cannot create Chromium sessions directory {}: {e}", root.display()))?;
        if settings.delete_session_on_close {
            sweep_orphaned_sessions(&root);
        }
        let path = root.join(uuid::Uuid::new_v4().simple().to_string());
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)
            .map_err(|e| format!("Cannot create Chromium session in {}: {e}", root.display()))?;
        let lock = fs::OpenOptions::new().write(true).create_new(true).open(path.join(SESSION_LOCK))
            .map_err(|e| format!("Cannot create Chromium session lock in {}: {e}", path.display()))?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .map_err(|e| format!("Cannot lock Chromium session {}: {e}", path.display()))?;
        Ok(Self { path, delete_on_close: settings.delete_session_on_close, lock: Some(lock) })
    }
}
impl Drop for SessionDirectory {
    fn drop(&mut self) {
        // Windows cannot remove the directory while its lock file is open.
        self.lock.take();
        if self.delete_on_close {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
/// A killed or crashed server cannot delete its temporary sessions. Remove
/// those whose owner no longer holds the lock, so profiles cannot accumulate.
fn sweep_orphaned_sessions(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(|name| name.len() == 32 && name.bytes().all(|b| b.is_ascii_hexdigit())) {
            continue;
        }
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let path = entry.path();
        let age = entry.metadata().and_then(|metadata| metadata.modified()).ok()
            .and_then(|modified| modified.elapsed().ok()).unwrap_or_default();
        if age < NEW_SESSION_AGE {
            continue;
        }
        // A running Chrome also holds its profile's lock.
        let unowned = |lock: PathBuf| fs::OpenOptions::new().write(true).open(lock)
            .ok().map(|lock| fs2::FileExt::try_lock_exclusive(&lock).is_ok());
        let orphaned = unowned(path.join(SESSION_LOCK))
            .or_else(|| unowned(path.join("cef-profile").join(PROFILE_LOCK)))
            .unwrap_or(age > UNLOCKED_SESSION_AGE);
        if orphaned {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod session_storage_tests {
    use super::*;

    #[test]
    fn chromium_sessions_cleanup_only_owned_directory_and_can_be_retained() {
        // Never sweep the real default sessions directory from a test.
        let root = std::env::temp_dir().join(format!("graffitty-sessions-{}", uuid::Uuid::new_v4().simple()));
        let defaults = crate::settings::Chromium {
            sessions_directory: root.to_string_lossy().into_owned(), ..Default::default()
        };
        let parent = SessionDirectory::new(&defaults).unwrap();
        let profile = parent.path.join("persistent-profile");
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("cookies"), "keep").unwrap();
        let settings = crate::settings::Chromium {
            profile: profile.to_string_lossy().into_owned(),
            sessions_directory: parent.path.to_string_lossy().into_owned(),
            ..defaults
        };
        let session = SessionDirectory::new(&settings).unwrap();
        let removed = session.path.clone();
        fs::create_dir(removed.join("cef-profile")).unwrap();
        fs::write(removed.join("cef-profile/cookies"), "temporary").unwrap();
        drop(session);
        assert!(!removed.exists());
        assert_eq!(fs::read_to_string(profile.join("cookies")).unwrap(), "keep");

        let retained = SessionDirectory::new(&crate::settings::Chromium {
            delete_session_on_close: false, ..settings
        }).unwrap();
        let saved = retained.path.clone();
        fs::write(saved.join("diagnostics"), "retain").unwrap();
        drop(retained);
        assert_eq!(fs::read_to_string(saved.join("diagnostics")).unwrap(), "retain");
        assert_ne!(saved, removed);
        drop(parent);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn orphaned_sessions_are_swept_but_live_and_unrelated_directories_remain() {
        let root = std::env::temp_dir().join(format!("graffitty-sweep-{}", uuid::Uuid::new_v4().simple()));
        let settings = crate::settings::Chromium {
            sessions_directory: root.to_string_lossy().into_owned(), ..Default::default()
        };
        let aged = |path: &Path| {
            let old = std::time::SystemTime::now() - NEW_SESSION_AGE * 2;
            let mut options = fs::OpenOptions::new();
            options.read(true);
            // Windows opens a directory only with backup semantics, and
            // changing its time needs write-attributes access.
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
                const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
                options.access_mode(FILE_WRITE_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
            }
            options.open(path).unwrap().set_modified(old).unwrap();
        };
        let live = SessionDirectory::new(&settings).unwrap();
        aged(&live.path);
        let orphan = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir_all(orphan.join("cef-profile")).unwrap();
        fs::write(orphan.join(SESSION_LOCK), "").unwrap();
        aged(&orphan);
        // A live session of a server that predates session locks.
        let older = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir_all(older.join("cef-profile")).unwrap();
        let profile = fs::OpenOptions::new().write(true).create(true).truncate(false)
            .open(older.join("cef-profile").join(PROFILE_LOCK)).unwrap();
        fs2::FileExt::try_lock_exclusive(&profile).unwrap();
        aged(&older);
        let starting = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir(&starting).unwrap();
        let unlocked = root.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir(&unlocked).unwrap();
        aged(&unlocked);
        let unrelated = root.join("persistent-profile");
        fs::create_dir(&unrelated).unwrap();
        aged(&unrelated);
        let next = SessionDirectory::new(&settings).unwrap();
        assert!(!orphan.exists(), "An unlocked session has no owner");
        assert!(live.path.exists() && next.path.exists(), "Live sessions keep their lock");
        assert!(older.exists(), "A locked temporary profile keeps an older server's session");
        assert!(starting.exists(), "A new directory may still be acquiring its lock");
        assert!(unlocked.exists(), "Without a lock to test, only day-old sessions are removed");
        assert!(unrelated.exists(), "Only session directories are swept");
        drop((live, next, profile));
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod profile_template_tests {
    use super::*;

    #[test]
    fn explicit_requests_override_the_configured_profile_or_template() {
        let template = crate::settings::Chromium { profile_template: "/profiles/work".into(), ..Default::default() };
        let select = |params: Value, settings| Profile::select(&params, settings).unwrap();
        assert!(matches!(select(json!({}), &template), Profile::Template(p) if p == Path::new("/profiles/work")));
        assert!(matches!(select(json!({"profile":""}), &template), Profile::Temporary));
        assert!(matches!(select(json!({"profile":"/profiles/own"}), &template), Profile::Persistent(_)));
        let persistent = crate::settings::Chromium { profile: "/profiles/own".into(), ..Default::default() };
        assert!(matches!(select(json!({"profile_template":"/profiles/work"}), &persistent), Profile::Template(_)));
        assert!(matches!(select(json!({}), &crate::settings::Chromium::default()), Profile::Temporary));
        assert!(Profile::select(&json!({"profile":"/a","profile_template":"/b"}), &template).is_err());
        assert!(Profile::select(&json!({"profile_template":""}), &template).is_err());
    }

    #[test]
    fn template_copy_keeps_storage_and_skips_locks_and_caches() {
        let root = std::env::temp_dir().join(format!("graffitty-template-{}", uuid::Uuid::new_v4().simple()));
        let template = root.join("template");
        fs::create_dir_all(template.join("Default/Cache")).unwrap();
        fs::create_dir_all(template.join("Default/Local Storage/leveldb")).unwrap();
        fs::write(template.join("Local State"), "{}").unwrap();
        fs::write(template.join("Default/Cookies"), "session").unwrap();
        fs::write(template.join("Default/Local Storage/leveldb/000003.log"), "storage").unwrap();
        fs::write(template.join("Default/Cache/data_0"), "cache").unwrap();
        fs::write(template.join("DevToolsActivePort"), "9222").unwrap();
        let copy = root.join("copy");
        copy_template(&template, &copy).unwrap();
        assert_eq!(fs::read_to_string(copy.join("Default/Cookies")).unwrap(), "session");
        assert_eq!(fs::read_to_string(copy.join("Default/Local Storage/leveldb/000003.log")).unwrap(), "storage");
        assert!(copy.join("Local State").is_file());
        for skipped in ["Default/Cache", "DevToolsActivePort", PROFILE_LOCK] {
            assert!(!copy.join(skipped).exists(), "{skipped}");
        }

        let held = fs::OpenOptions::new().write(true).open(template.join(PROFILE_LOCK)).unwrap();
        fs2::FileExt::try_lock_exclusive(&held).unwrap();
        assert!(copy_template(&template, &root.join("locked")).is_err());
        drop(held);
        assert!(copy_template(&root.join("missing"), &root.join("missing-copy")).is_err());
        assert!(copy_template(Path::new("relative"), &root.join("relative-copy")).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

/// Liveness probe interval, and how long an unanswered probe means a stuck
/// page. Pages legitimately block for seconds (parsing, WASM start-up);
/// Chrome itself waits 15 s before calling one unresponsive.
///
/// Eight seconds still catches a page that never yields without flagging
/// ordinary heavy work.
const PAGE_HEARTBEAT: Duration = Duration::from_secs(2);
const UNRESPONSIVE_PAGE: Duration = Duration::from_secs(8);
const MIN_RENDER_SCALE: f64 = 0.125;
/// Zooming in renders the page sharper up to this many times its CSS size.
const MAX_RENDER_SCALE: f64 = 3.0;
/// Longest side of a rendered page; captures and encoders accept no more.
const MAX_RENDER_SIDE: f64 = 4096.0;
/// Without a GPU, drawing, reading back and encoding all cost CPU time per
/// pixel. This much keeps zoomed text readable and the page usable.
#[cfg(any(windows, target_os = "linux", test))]
const SOFTWARE_PIXELS: f64 = 1920.0 * 1200.0;
/// Larger software frames travel as JPEG: compressing them as PNG is slow and
/// can exceed the control channel's frame budget.
#[cfg(any(windows, target_os = "linux"))]
const PNG_PIXELS: u32 = 1280 * 900;

/// Size of a software frame: the rendered page, shrunk only when the page
/// itself is larger than the software budget.
#[cfg(any(windows, target_os = "linux"))]
fn software_frame((width, height): (u32, u32)) -> (u32, u32) {
    let shrink = (SOFTWARE_PIXELS / (f64::from(width) * f64::from(height))).sqrt().min(1.0);
    ((f64::from(width) * shrink) as u32, (f64::from(height) * shrink) as u32)
}

/// Chromium renders at the largest client's displayed size while its CSS
/// layout stays width x height: smaller for a pane shown small, sharper for
/// one zoomed in.
///
/// Near 1:1 stays exact for crisp text; the view keeps at least 64 pixels.
/// `pixels` limits enlarging for software rendering.
fn render_scale(width: u32, height: u32, demand: Option<u32>, pixels: f64) -> f64 {
    let Some(demand) = demand else { return 1.0 };
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let scale = f64::from(demand) / height;
    let scale = if scale > 1.2 {
        let largest = (MAX_RENDER_SIDE / width.max(height)).min((pixels / (width * height)).sqrt());
        scale.min(MAX_RENDER_SCALE).min(largest).max(1.0)
    } else if scale >= 0.85 {
        1.0
    } else {
        scale.max(MIN_RENDER_SCALE).max(64.0 / width.min(height)).min(1.0)
    };
    // Round down so an enlarged page never passes its limits.
    if scale > 1.0 { (scale * 1000.0).floor() / 1000.0 } else { (scale * 1000.0).round() / 1000.0 }
}

#[cfg(test)]
mod render_scale_tests {
    use super::{SOFTWARE_PIXELS, render_scale};

    #[test]
    fn displayed_height_sets_resolution_without_unknown_or_extreme_views() {
        let scale = |width, height, demand| render_scale(width, height, demand, f64::INFINITY);
        assert_eq!(scale(1280, 800, None), 1.0, "Unknown displays keep CSS resolution");
        assert_eq!(scale(1280, 800, Some(720)), 1.0, "Nearby tiers stay exact");
        assert_eq!(scale(1000, 700, Some(720)), 1.0, "Nearby tiers stay exact");
        assert_eq!(scale(1280, 800, Some(360)), 0.45);
        assert_eq!(scale(1280, 800, Some(144)), 0.18);
        assert_eq!(scale(1280, 2000, Some(144)), 0.125, "Tiny panes keep a legible floor");
        assert_eq!(scale(64, 4096, Some(144)), 1.0, "Views keep at least 64 pixels");
        assert_eq!(scale(1280, 800, Some(1440)), 1.8, "Magnified panes render sharper");
        assert_eq!(scale(600, 400, Some(2160)), 3.0, "Magnification is bounded");
        assert_eq!(scale(3000, 800, Some(2160)), 1.365, "No side exceeds the capture limit");
    }

    #[test]
    fn software_rendering_enlarges_within_its_pixel_budget() {
        assert_eq!(render_scale(600, 400, Some(1080), SOFTWARE_PIXELS), 2.7);
        assert_eq!(render_scale(1000, 700, Some(2160), SOFTWARE_PIXELS), 1.814);
        assert_eq!(render_scale(2560, 1440, Some(2160), SOFTWARE_PIXELS), 1.0, "Never below CSS resolution");
    }
}

/// Web page URLs permitted for client/API navigation (`http://`, `https://`,
/// or `about:blank` with optional fragment/query).
pub(crate) fn is_allowed_web_url(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://")
        || url == "about:blank"
        || url.starts_with("about:blank#")
        || url.starts_with("about:blank?")
}

/// Validate URL policy on external `chromium.command` RPCs before queuing.
/// Trusted browser control methods remain permitted; navigation and tab-creation
/// URLs enforce the same web-URL policy as `chromium.create` and `tab-navigate`.
pub(crate) fn validate_rpc_command(action: &str, args: &Value) -> Result<()> {
    match action {
        "tab-new" => {
            if let Some(url) = args.get("url").filter(|v| !v.is_null())
                && !url.as_str().is_some_and(is_allowed_web_url)
            {
                return Err(crate::api::error("invalid_url", "Use http(s) or about:blank"));
            }
        }
        "cdp" => {
            let method = args["method"].as_str().unwrap_or("");
            if matches!(method, "Page.navigate" | "Graffitty.createTab" | "Target.createTarget")
                && let Some(url) = args["params"].get("url").filter(|v| !v.is_null())
                && !url.as_str().is_some_and(is_allowed_web_url)
            {
                return Err(crate::api::error("invalid_url", "Use http(s) or about:blank"));
            }
        }
        _ => {}
    }
    Ok(())
}

fn command_error(error: &Box<dyn std::error::Error>) -> Value {
    if let Some(error) = error.downcast_ref::<crate::DispatchError>() {
        return error.0.clone();
    }
    json!({"code":error.downcast_ref::<playwright::AttachError>().map_or("chromium_error", |e| e.0),
        "message":error.to_string()})
}

fn evaluated_value(value: Value) -> Result<Value> {
    if let Some(error) = value.get("error") {
        if error["code"].is_string() && error["message"].is_string() {
            return Err(Box::new(crate::DispatchError(error.clone())));
        }
        return Err(error.to_string().into());
    }
    Ok(value)
}
/// Browser processes end with the server. Reopen their panes before the
/// workspace reconciles membership, leaving placement to the saved layout.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Handover {
    pub id: u64,
    pub owner: u64,
    pub workspace: String,
    pub tab: u64,
    title: String,
    urls: Vec<String>,
    profile: Profile,
    adapter_luid: Option<i64>,
}

impl Handover {
    pub fn uses_persistent_profile(&self) -> bool {
        matches!(self.profile, Profile::Persistent(_))
    }

    #[cfg(test)]
    pub(crate) fn test_handover(
        id: u64,
        owner: u64,
        workspace: impl Into<String>,
        tab: u64,
        profile: Profile,
    ) -> Self {
        Self {
            id,
            owner,
            workspace: workspace.into(),
            tab,
            title: format!("Browser {id}"),
            urls: vec!["https://example.org".into()],
            profile,
            adapter_luid: None,
        }
    }

    /// Keep even an unavailable browser in its original tile. Its Restart
    /// action retries the same pages and profile after the problem is fixed.
    fn stopped(self, error: String) -> Chromium {
        let state = json!({"error":error,"crashed":true,"restartable":true,"lastUrls":self.urls,
            "tabs":[],"chromiumId":-1,"sessionId":self.id,"mainWindow":true});
        Chromium {
            video: crate::chromium_video::Pipeline::new(),
            id: self.id, owner: self.owner, session_id: self.id, main_window: true,
            #[cfg(target_os = "macos")]
            runtime: None,
            #[cfg(target_os = "macos")]
            wake: None,
            workspace: self.workspace, tab: self.tab, state, pinned_title: self.title,
            revision: 0, results: HashMap::new(), tx: mpsc::sync_channel(0).0,
            rx: mpsc::channel().1, input: mpsc::sync_channel(0).0,
            latest_frame: Arc::new(Mutex::new(None)), capture: Arc::new(AtomicBool::new(false)),
            stop: Arc::new(AtomicBool::new(true)), worker: None, render_demand: None,
            restart_profile: Some(self.profile), adapter_luid: self.adapter_luid, last_urls: self.urls,
        }
    }

    pub fn reopen(self, settings: &crate::settings::Chromium,
        resources: Arc<terminal_resource_monitor::Service>) -> Chromium {
        self.launch(settings, resources).unwrap_or_else(|error| self.stopped(error.to_string()))
    }

    fn launch(&self, settings: &crate::settings::Chromium,
        resources: Arc<terminal_resource_monitor::Service>) -> Result<Chromium> {
        let mut urls = self.urls.iter().filter(|url| graffitty_workspace_core::checkpoint::chromium_page(url)).take(32);
        let first = urls.next().cloned().unwrap_or_else(|| "about:blank".into());
        let mut chromium = Chromium::new(self.id, self.owner, self.workspace.clone(), self.tab,
            first, self.profile.clone(), self.adapter_luid, settings, resources)?;
        chromium.pinned_title.clone_from(&self.title);
        for url in urls {
            chromium.command(0, "tab-new".into(), json!({"url": url}))?;
            chromium.last_urls.push(url.clone());
        }
        if chromium.last_urls.len() > 1 {
            chromium.command(0, "tab-select".into(), json!({"chromium_id": 1}))?;
        }
        Ok(chromium)
    }
}

#[cfg(test)]
mod handover_tests {
    use super::*;
    use crate::{owner_state, workspace};
    use graffitty_protocol::pane_id::{CHROMIUM_BASE, address};
    use graffitty_workspace_core::{state::Edit, tiling::{Side, Window}};

    fn browser(n: u64, owner: u64) -> Handover {
        Handover { id: CHROMIUM_BASE + n, owner, workspace: "main".into(), tab: 7,
            title: format!("Browser {n}"), urls: vec!["https://example.org".into()],
            profile: Profile::Temporary, adapter_luid: None }
    }

    #[test]
    fn handover_retains_browser_tiles_and_stash_even_when_launch_fails() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut state = owner_state::OwnerState::new("epoch", dir.path(), 8, CHROMIUM_BASE + 3, &HashMap::new());
        state.workspaces.insert("main".into());
        state.chromiums = vec![browser(1, 1), browser(2, CHROMIUM_BASE + 2)];
        let mut store = workspace::Store::new(&descriptor, &state.epoch).unwrap();
        let window = |key: &str| (7, Window::new(key, [0., 0., 500., 400.]));
        store.sync("main", &[window("t1"), window("c1"), window("c2")]).unwrap();
        let current = store.snapshot("main");
        let mut layout = current.layout.tabs[&7].clone();
        layout.enabled = true;
        let area = [0., 0., 2000., 1200.];
        layout.move_beside("c1", "t1", Side::Below, area).unwrap();
        layout.set_rect("c2", Some([2500., -300.]), Some([600., 520.]), area).unwrap();
        layout.focused = "c2".into();
        let saved = store.edit("main", current.revision, Edit::Tab { tab: 7, layout, settings: None }).unwrap();
        owner_state::save(&descriptor, &state).unwrap();

        let loaded = owner_state::load(&descriptor).unwrap();
        let mut reopened = workspace::Store::new(&descriptor, &loaded.epoch).unwrap();
        let mut live = vec![window("t1")];
        for (saved, pane) in state.chromiums.iter().zip(loaded.chromiums) {
            let pane = pane.stopped("host unavailable".into());
            assert!(pane.state["restartable"] == true && pane.handover() == *saved);
            live.push((pane.tab, Window::new(address(pane.id), [1050., 60., 1000., 750.])));
        }
        reopened.sync("main", &live).unwrap();
        assert_eq!(reopened.snapshot("main"), saved);
    }

    #[test]
    fn handover_keeps_selected_web_page_first_and_omits_browser_runtime_data() {
        let mut pane = browser(1, 1).stopped("unavailable".into());
        pane.state = json!({"runtimeDirectory":"private", "tabs":[
            {"url":"https://example.org"}, {"url":"file:///private"},
            {"url":"https://example.com","selected":true}
        ]});
        let handover = pane.handover();
        assert_eq!(handover.urls, ["https://example.com", "https://example.org"]);
        assert!(!serde_json::to_string(&handover).unwrap().contains("private"));
    }
}

pub struct Chromium {
    pub video: crate::chromium_video::Pipeline,
    pub id: u64,
    // RPC controller; equals id for an independent, detached chromium.
    pub owner: u64,
    pub session_id: u64,
    pub main_window: bool,
    #[cfg(target_os = "macos")]
    runtime: Option<Arc<runtime::Runtime>>,
    #[cfg(target_os = "macos")]
    wake: Option<Arc<graffitty_chromium_video::surface::SurfaceWait>>,
    pub workspace: String,
    pub tab: u64,
    pub state: Value,
    pub pinned_title: String,
    pub revision: u64,
    pub results: HashMap<u64, Value>,
    tx: mpsc::SyncSender<(u64, String, Value)>,
    rx: mpsc::Receiver<Update>,
    input: mpsc::SyncSender<Value>,
    latest_frame: LatestFrame,
    capture: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    /// Last displayed height delivered to the worker; None means unknown.
    render_demand: Option<(Option<u32>, Option<chromium_region::Wanted>)>,
    /// How a main window was created; a stopped one is relaunched from it.
    restart_profile: Option<Profile>,
    adapter_luid: Option<i64>,
    /// Tab URLs of the last running state, selected tab first.
    last_urls: Vec<String>,
}
enum Update {
    State(Value),
    Result(u64, Value),
}
impl Chromium {
    pub fn new(
        id: u64,
        owner: u64,
        workspace: String,
        tab: u64,
        url: String,
        profile: Profile,
        adapter_luid: Option<i64>,
        settings: &crate::settings::Chromium,
        resources: Arc<terminal_resource_monitor::Service>,
    ) -> Result<Self> {
        let executable = crate::chromium_capture::executable()?;
        let session_directory = SessionDirectory::new(settings)?;
        let restart_profile = profile.clone();
        let (directory, template) = match profile {
            Profile::Persistent(path) => (path, None),
            Profile::Temporary => (session_directory.path.join("cef-profile"), None),
            Profile::Template(path) => (session_directory.path.join("cef-profile"), Some(path)),
        };
        let temporary = directory.starts_with(&session_directory.path);
        fs::create_dir_all(&directory)
            .map_err(|e| format!("Cannot create Chromium profile {}: {e}", directory.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if temporary {
                fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
            }
        }
        if let Some(template) = template {
            copy_template(&template, &directory)?;
        }
        if fs::symlink_metadata(directory.join("SingletonLock")).is_ok() {
            return Err("Chromium profile is already in use".into());
        }
        let profile_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(PROFILE_LOCK))
            .map_err(|e| format!("Cannot open Chromium profile lock in {}: {e}", directory.display()))?;
        fs2::FileExt::try_lock_exclusive(&profile_lock)
            .map_err(|_| "Chromium profile is already owned by another server")?;
        let _ = fs::remove_file(directory.join("DevToolsActivePort"));
        let gpu_capture = crate::chromium_capture::Capture::new(&session_directory.path)
            .map_err(|e| format!("Cannot initialize Chromium capture: {e}"))?;
        let mut command = Command::new(&executable);
        command
            .arg("--backend")
            .arg(settings.backend.name())
            .arg("--artifacts")
            .arg(&gpu_capture.artifacts)
            .arg("--profile")
            .arg(&directory)
            .arg("--server-control")
            .arg(&gpu_capture.control)
            .arg("--url")
            .arg(&url);
        #[cfg(windows)]
        if let Some(luid) = adapter_luid {
            command.arg("--use-adapter-luid").arg(format!("{},{}", luid >> 32, luid as u32));
        }
        command.arg("--gpu-endpoint").arg(&gpu_capture.endpoint);
        #[cfg(not(target_os = "macos"))]
        command.arg("--server-pid").arg(std::process::id().to_string());
        #[cfg(target_os = "linux")]
        let resource_boundary = terminal_resource_monitor::linux::Boundary::prepare().ok();
        #[cfg(target_os = "linux")]
        if let Some(boundary) = &resource_boundary {
            boundary.configure_command(&mut command)?;
        }
        #[cfg(windows)]
        let child = ChromiumProcess::spawn_detached(command.get_program(), command.get_args())
            .map_err(|e| format!("Cannot launch Chromium host {}: {e}", executable.display()))?;
        #[cfg(not(windows))]
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Cannot launch Chromium host {}: {e}", executable.display()))?;
        #[cfg(not(target_os = "macos"))]
        let mut child = child;
        #[cfg(not(target_os = "macos"))]
        let chromium_pid = child.id();
        #[cfg(target_os = "macos")]
        {
            let mut gpu_capture = gpu_capture;
            gpu_capture.keep_control_directory = true;
            let runtime = runtime::Runtime::new(child, gpu_capture.listener.try_clone()?, directory, temporary, profile_lock, gpu_capture.control_directory.clone(), session_directory);
            let mut chromium = Self::window(id, owner, workspace, tab, id, runtime, gpu_capture, None, resources)?;
            chromium.restart_profile = Some(restart_profile);
            chromium.adapter_luid = adapter_luid;
            chromium.last_urls = vec![url];
            return Ok(chromium);
        }
        #[cfg(not(target_os = "macos"))]
        {
        let resource_monitor = crate::resources::ChromiumMonitor::new(resources, id, chromium_pid);
        let (tx, commands) = mpsc::sync_channel::<(u64, String, Value)>(128);
        let (updates, rx) = mpsc::sync_channel(256);
        let (input, inputs) = mpsc::sync_channel(512);
        let latest_frame = Arc::new(Mutex::new(None));
        let frame_sink = latest_frame.clone();
        let capture = Arc::new(AtomicBool::new(false));
        let capturing = capture.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        // Creation replies have always exposed profile ownership immediately;
        // page discovery remains asynchronous and updates this same state later.
        let initial_state = json!({"tabs":[],"chromiumId":-1,"pid":chromium_pid,
            "profile":directory.to_string_lossy(),"temporaryProfile":temporary,"nativeVisible":false,
            "runtimeDirectory":session_directory.path.to_string_lossy()});
        let worker = thread::spawn(move || {
            let _profile_lock = profile_lock;
            let run = (|| -> Result<()> {
                let socket = Transport::Native(gpu_capture.accept(&mut child)?);
                let mut cdp = Cdp {
                    resources: resource_monitor,
                    playwright: playwright::Broker::default(),
                    trace_cdp: std::env::var("RUST_LOG").is_ok_and(|v| v.contains("graffitty_cdp")),
                    chromium_id: id,
                    window_id: None,
                    session_id: id,
                    chromium_pid,
                    profile: directory.to_string_lossy().into_owned(),
                    temporary_profile: temporary,
                    runtime_directory: session_directory.path.to_string_lossy().into_owned(),
                    socket,
                    sequence: 0,
                    targets: vec![],
                    selected: 0,
                    session: String::new(),
                    width: 1000,
                    height: 700,
                    render_demand: None,
                    render_scale: 1.0,
                    parts: Default::default(),
                    inputs,
                    latest_frame: frame_sink,
                    streaming: false,
                    #[cfg(any(windows, target_os = "linux"))]
                    screencast_size: None,
                    #[cfg(any(windows, target_os = "linux"))]
                    software: false,
                    #[cfg(not(target_os = "macos"))]
                    native_visible: false,
                    #[cfg(not(target_os = "macos"))]
                    frame_size: None,
                    #[cfg(not(target_os = "macos"))]
                    resizing: None,
                    density: 1.0,
                    last_picture: Default::default(),
                    context_menu: Value::Null,
                    find_result: Value::Null,
                    finding: false,
                    context_dirty: false,
                    tab_ids: HashMap::new(),
                    next_tab_id: 1,
                    page_crashed: false,
                    heartbeat: None,
                    heartbeat_at: Instant::now(),
                    page_unresponsive: false,
                    capture: Some(gpu_capture),
                };
                if !cdp.wait_for_first_page(&stopping)? {
                    return Ok(());
                }
                let mut last_state = Value::Null;
                if !cdp.wait_for_initial_state(&stopping, &updates, &mut last_state)? {
                    return Ok(());
                }
                let mut last_state_check = Instant::now();
                while !stopping.load(Ordering::Relaxed) {
                    cdp.resources.expire_idle();
                    cdp.flush_input()?;
                    let mut budget = 4;
                    while budget > 0 {
                        match commands.try_recv() {
                            Ok((ticket, action, args)) => {
                                // A moving view sends many; only the newest is applied, below.
                                if action != "render-demand" { budget -= 1; }
                                let result = match cdp.command(&action, &args) {
                                    Ok(value) => json!({"result":value}),
                                    Err(e) => {
                                        json!({"error":command_error(&e)})
                                    }
                                };
                                if ticket != 0
                                    && updates.send(Update::Result(ticket, result)).is_err()
                                {
                                    return Ok(());
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    if cdp.context_dirty || last_state_check.elapsed() > Duration::from_millis(250)
                    {
                        let state = cdp.state()?;
                        if state != last_state {
                            last_state = state.clone();
                            if updates.send(Update::State(state)).is_err() {
                                return Ok(());
                            }
                        }
                        last_state_check = Instant::now();
                    }
                    cdp.heartbeat()?;
                    cdp.sync_render_scale()?;
                    #[cfg(not(target_os = "macos"))]
                    cdp.settle_resize()?;
                    cdp.set_streaming(capturing.load(Ordering::Relaxed))?;
                    cdp.settle_picture()?;
                    cdp.receive()?;
                }
                let _ = cdp.call("Browser.close", json!({}), false);
                Ok(())
            })();
            if let Err(error) = run {
                eprintln!("Chromium {id} worker stopped: {error}");
                let _ = updates.try_send(Update::State(
                    json!({"error":error.to_string(),"tabs":[],"chromiumId":-1}),
                ));
            }
            // The CDP/socket shutdown above asks Chromium to close. Give its
            // profile database and singleton lock time to shut down before
            // killing an unresponsive process.
            //
            // Immediate kill leaves saved profiles locked and can discard
            // their last storage writes.
            finish_chromium(&mut child, Duration::from_secs(2));
            #[cfg(target_os = "linux")]
            drop(resource_boundary);
            drop(_profile_lock);
            drop(session_directory);
        });
        Ok(Self {
            video: crate::chromium_video::Pipeline::new(),
            id,
            owner,
            session_id: id,
            main_window: true,
            workspace,
            tab,
            state: initial_state,
            pinned_title: String::new(),
            revision: 0,
            results: HashMap::new(),
            tx,
            rx,
            input,
            latest_frame,
            capture,
            stop,
            worker: Some(worker),
            render_demand: None,
            restart_profile: Some(restart_profile),
            adapter_luid,
            // Until its first tab list, it has the page it opened with.
            last_urls: vec![url],
        })
    }
    }
    #[cfg(target_os = "macos")]
    pub fn sibling(&self, id: u64, window: i64, resources: Arc<terminal_resource_monitor::Service>) -> Result<Self> {
        let runtime = self.runtime.as_ref().ok_or("Chromium is stopped")?;
        let capture = crate::chromium_capture::Capture::new(&runtime.directory)?;
        Self::window(id, self.id, self.workspace.clone(), self.tab, self.session_id,
            runtime.clone(), capture, Some(window), resources)
    }
    #[cfg(target_os = "macos")]
    fn window(id:u64, owner:u64, workspace:String, tab:u64, session_id:u64,
        runtime:Arc<runtime::Runtime>, capture_receiver:crate::chromium_capture::Capture,
        window_id:Option<i64>, resources:Arc<terminal_resource_monitor::Service>) -> Result<Self> {
        let (tx, commands) = mpsc::sync_channel::<(u64,String,Value)>(128);
        let (updates,rx) = mpsc::sync_channel(256);
        let (input,inputs) = mpsc::sync_channel(512);
        let latest_frame = Arc::new(Mutex::new(None));
        let capture = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let wake = capture_receiver.receiver.waiter().map(Arc::new);
        let wait = wake.clone();
        let mut cdp = Cdp {
            registered: false, command_state: None,
            resources:crate::resources::ChromiumMonitor::new(resources,id,runtime.pid),
            playwright:playwright::Broker::default(),
            trace_cdp:std::env::var("RUST_LOG").is_ok_and(|v|v.contains("graffitty_cdp")),
            chromium_id:id, session_id, window_id, chromium_pid:runtime.pid,
            profile:runtime.profile.to_string_lossy().into_owned(), temporary_profile:runtime.temporary,
            runtime_directory:runtime.directory.to_string_lossy().into_owned(),
            socket:Transport::Shared(runtime.connect(wake.clone())?), sequence:0,targets:vec![],selected:0,
            session:String::new(),width:1000,height:700,render_demand:None,render_scale:1.0,parts:Default::default(),density:1.0,last_picture:Default::default(),inputs,latest_frame:latest_frame.clone(),
            streaming:false,context_menu:Value::Null,find_result:Value::Null,finding:false,context_dirty:false,tab_ids:HashMap::new(),next_tab_id:1,page_crashed:false,heartbeat:None,heartbeat_at:Instant::now(),page_unresponsive:false,capture:Some(capture_receiver),
        };
        let main_window=window_id.is_none();
        let state = json!({"tabs":[],"chromiumId":-1,"pid":runtime.pid,"sessionId":session_id,"mainWindow":main_window,
            "windowId":window_id,"profile":cdp.profile,"temporaryProfile":runtime.temporary,"nativeVisible":false});
        let stopping = stop.clone();
        let capturing = capture.clone();
        let worker = thread::spawn(move || {
            let mut run = || -> Result<()> {
                if let Transport::Shared(peer) = &cdp.socket {
                    peer.wait_ready()?;
                }
                let ready_deadline = Instant::now() + Duration::from_secs(30);
                let mut last_state = loop {
                    let state = cdp.read_state()?;
                    updates.send(Update::State(state.clone()))?;
                    if !cdp.targets.is_empty() || state["closed"] == true { break state; }
                    if stopping.load(Ordering::Relaxed) { return Ok(()); }
                    if Instant::now() > ready_deadline { return Err("Chromium window did not become ready".into()); }
                    thread::sleep(Duration::from_millis(25));
                };
                let mut poll = StatePoll::new(Instant::now());
                while !stopping.load(Ordering::Relaxed) {
                    cdp.resources.expire_idle();
                    cdp.flush_input()?;
                    let mut batch = 0;
                    for (ticket,action,args) in commands.try_iter().take(4) {
                        batch += 1;
                        let result = match cdp.command(&action,&args) {
                            Ok(value)=>json!({"result":value}), Err(error)=>json!({"error":command_error(&error)}),
                        };
                        if ticket != 0 { updates.send(Update::Result(ticket,result))?; }
                    }
                    if batch != 0 || cdp.context_dirty {
                        poll.active_until = Instant::now() + Duration::from_secs(1);
                    }
                    let mut snapshot = cdp.command_state.take();
                    if cdp.context_dirty || (snapshot.is_none() && Instant::now() >= cdp.state_deadline(&poll, &last_state)) {
                        snapshot = Some(cdp.read_state()?);
                    }
                    if let Some(state) = snapshot {
                        if state != last_state {
                            updates.send(Update::State(state.clone()))?;
                            last_state = state;
                        }
                        poll.checked = Instant::now();
                    }
                    cdp.heartbeat()?;
                    cdp.sync_render_scale()?;
                    cdp.set_streaming(capturing.load(Ordering::Relaxed))?;
                    cdp.settle_picture()?;
                    // The automation socket has its own short polling budget.
                    // Otherwise frames, CDP replies, input and commands all signal
                    // this wait. Never sleep on queued work after a full batch.
                    let mut deadline = cdp.state_deadline(&poll, &last_state);
                    if batch < 4 && !cdp.context_dirty && !cdp.playwright.is_active()
                        && let Some(wait) = &wait
                        && let Transport::Shared(peer) = &mut cdp.socket
                    {
                        let heartbeat = cdp.heartbeat.map_or(cdp.heartbeat_at + PAGE_HEARTBEAT,
                            |(_, sent)| sent + UNRESPONSIVE_PAGE);
                        if heartbeat > Instant::now() { deadline = deadline.min(heartbeat); }
                        if let Some(since) = cdp.parts.awaited
                            && since.elapsed() < PART_DEADLINE {
                            deadline = deadline.min(since + PART_DEADLINE);
                        }
                        if let Some(at) = cdp.last_picture.deadline() {
                            deadline = deadline.min(at);
                        }
                        peer.idle = Some((wait.clone(), deadline));
                    }
                    cdp.receive()?;
                }
                if cdp.window_id.is_some() { let _=cdp.call("Graffitty.closeWindow",json!({}),false); }
                Ok(())
            };
            if let Err(error)=run() {
                eprintln!("Chromium window {id} stopped: {error}");
                // Frontends show this to the user: drop the transport's "IO error:" wrapper.
                let reason = match error.downcast_ref::<tungstenite::Error>() {
                    Some(tungstenite::Error::Io(io)) => io.to_string(),
                    _ => error.to_string(),
                };
                let _=updates.try_send(Update::State(json!({"error":reason,"tabs":[],"chromiumId":-1,"sessionId":session_id,"windowId":cdp.window_id})));
            }
        });
        Ok(Self{video:crate::chromium_video::Pipeline::new(),id,owner,session_id,main_window,runtime:Some(runtime),wake,workspace,tab,state,
            pinned_title:String::new(),revision:0,results:HashMap::new(),tx,rx,input,latest_frame,capture,stop,worker:Some(worker),render_demand:None,restart_profile:None,adapter_luid:None,last_urls:Vec::new()})
    }
    fn wake_worker(&self) {
        #[cfg(target_os = "macos")]
        if let Some(w) = &self.wake { w.signal(); }
    }
    pub fn command(&self, ticket: u64, action: String, args: Value) -> Result<()> {
        self.tx
            .try_send((ticket, action, args))
            .inspect(|_| self.wake_worker())
            .map_err(|_| "Chromium command queue unavailable".into())
    }
    pub fn input(&self, value: Value) -> Result<()> {
        if !value["params"].is_object() || value.to_string().len() > 64 * 1024 {
            return Err("Invalid or oversized chromium input event".into());
        }
        let method = value["method"].as_str().ok_or("Missing input method")?;
        if !matches!(
            method,
            "Input.dispatchMouseEvent" | "Input.dispatchKeyEvent" | "Input.insertText"
        ) {
            return Err("Unsupported chromium input method".into());
        }
        self.input
            .try_send(value)
            .inspect(|_| self.wake_worker())
            .map_err(|_| "Chromium input queue full".into())
    }
    pub fn capture(&self, enabled: bool) {
        if self.capture.swap(enabled, Ordering::Relaxed) != enabled {
            self.wake_worker();
        }
    }
    /// Report the largest physical height at which clients display this
    /// pane, and the part of the page its only viewer sees. A full command
    /// queue retries on the next server tick.
    pub fn render_demand(&mut self, height: Option<u32>, region: Option<chromium_region::Wanted>) {
        let demand = (height, region);
        if self.render_demand != Some(demand)
            && self.tx.try_send((0, "render-demand".into(), json!({"height": height,
                "region": region.map(|region| json!({"part": region.part, "height": region.height}))}))).is_ok()
        {
            self.wake_worker();
            self.render_demand = Some(demand);
        }
    }
    pub fn poll(&mut self) {
        if let Some((bytes, region)) = self.latest_frame.lock().unwrap().take() {
            self.revision += 1;
            // Captured frames are the input to every rendition: a stalled page
            // and a stalled stream look identical to a client without this.
            if std::env::var("RUST_LOG").is_ok_and(|v| v.contains("graffitty_video")) {
                eprintln!("Chromium {} capture revision {}", self.id, self.revision);
            }
            self.video.source_part(self.revision, bytes, region);
        }
        while let Ok(update) = self.rx.try_recv() {
            match update {
                Update::State(mut state) => {
                    state["mainWindow"]=json!(self.main_window);
                    if state["error"].as_str().is_some_and(|error| !error.is_empty()) {
                        // The browser stopped unexpectedly: its frontends alert
                        // the user and can relaunch it with the pages it had open.
                        state["crashed"] = json!(true);
                        state["restartable"] = json!(self.restart_profile.is_some());
                        state["lastUrls"] = json!(self.last_urls);
                    } else if let Some(tabs) = state["tabs"].as_array().filter(|tabs| !tabs.is_empty()) {
                        let url = |tab: &Value| tab["url"].as_str().map(str::to_owned);
                        self.last_urls = tabs.iter().filter(|tab| tab["selected"] == true).filter_map(url)
                            .chain(tabs.iter().filter(|tab| tab["selected"] != true).filter_map(url))
                            .collect();
                    }
                    self.state = state;
                },
                Update::Result(id, value) => {
                    if id == 0 {
                        if value.get("error").is_some() { eprintln!("Chromium {}: {value}", self.id); }
                        continue;
                    }
                    if self.results.len() >= 256
                        && let Some(first) = self.results.keys().min().copied()
                    {
                        self.results.remove(&first);
                    }
                    self.results.insert(id, value);
                }
            }
        }
    }
    /// Save the data needed to reopen a browser session:
    ///
    /// - Reopenable pages, with the selected page first.
    /// - The pinned title.
    /// - Profile fields for `chromium.create`.
    ///
    /// Restored pages start fresh. A detached window uses a copy of the
    /// session profile because only one window can lock it.
    pub fn snapshot(&self) -> Value {
        let saved = self.handover();
        let mut entry = json!({"id": saved.id, "urls": saved.urls, "title": saved.title});
        match saved.profile {
            Profile::Persistent(path) => entry["profile"] = json!(path),
            Profile::Template(path) => entry["profile_template"] = json!(path),
            Profile::Temporary => entry["profile"] = json!(""),
        }
        entry
    }

    pub fn handover(&self) -> Handover {
        let tabs = self.state["tabs"].as_array().filter(|tabs| !tabs.is_empty());
        let mut urls: Vec<String> = match tabs {
            Some(tabs) => {
                let url = |tab: &Value| tab["url"].as_str().map(str::to_owned);
                tabs.iter().filter(|tab| tab["selected"] == true).filter_map(url)
                    .chain(tabs.iter().filter(|tab| tab["selected"] != true).filter_map(url))
                    .collect()
            }
            None => self.last_urls.clone(),
        };
        urls.retain(|url| graffitty_workspace_core::checkpoint::chromium_page(url));
        urls.truncate(32);
        if urls.is_empty() {
            urls.push("about:blank".into());
        }
        let profile = self.restart_profile.clone().unwrap_or_else(|| {
            match self.state["profile"].as_str().filter(|p| !p.is_empty()) {
                Some(path) if self.state["temporaryProfile"] == false => Profile::Template(path.into()),
                _ => Profile::Temporary,
            }
        });
        Handover { id: self.id, owner: self.owner, workspace: self.workspace.clone(), tab: self.tab,
            title: self.pinned_title.clone(), urls, profile, adapter_luid: self.adapter_luid }
    }
    /// Relaunch a stopped main window in place from its profile and last pages.
    /// The replacement keeps this id, so frontends recover the same pane.
    pub fn restart(&self, settings: &crate::settings::Chromium,
        resources: Arc<terminal_resource_monitor::Service>) -> Result<Self> {
        if !self.state["error"].as_str().is_some_and(|error| !error.is_empty()) {
            // Typed: when two viewers press Restart, the second one finds the
            // browser already relaunched, which is not a failure to report.
            return Err(crate::api::error("chromium_running", "Chromium is running; only a stopped chromium can be restarted"));
        }
        if self.restart_profile.is_none() {
            return Err("Restart the session's main Chromium window to reopen this window".into());
        }
        self.handover().launch(settings, resources)
    }
    #[cfg(target_os = "macos")]
    pub fn window_is_closing(&self, window: i64) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| runtime.closing.lock().unwrap().contains(&window))
    }
    pub fn stop(&self) {
        #[cfg(target_os = "macos")]
        if let (Some(runtime), Some(window)) = (&self.runtime, self.state["windowId"].as_i64()) {
            runtime.closing.lock().unwrap().insert(window);
        }
        self.stop.store(true, Ordering::Relaxed);
        self.wake_worker();
    }
    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(|w| w.is_finished())
    }
    pub fn title(&self) -> String {
        if !self.pinned_title.is_empty() {
            return self.pinned_title.clone();
        }
        self.automatic_title()
    }
    pub fn automatic_title(&self) -> String {
        self.state["tabs"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["selected"] == true))
            .and_then(|t| t["title"].as_str())
            .unwrap_or("Chromium")
            .into()
    }
}
fn finish_chromium(child: &mut ChromiumProcess, grace: Duration) {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
mod shutdown_tests {
    use super::*;

    #[test]
    fn chromium_shutdown_allows_cleanup_and_reaps_unresponsive_children() {
        let mut graceful = Command::new("/bin/sh")
            .args(["-c", "sleep 0.05; exit 23"])
            .spawn()
            .unwrap();
        finish_chromium(&mut graceful, Duration::from_secs(2));
        assert_eq!(graceful.wait().unwrap().code(), Some(23));

        let mut unresponsive = Command::new("/bin/sh")
            .args(["-c", "exec sleep 60"])
            .spawn()
            .unwrap();
        finish_chromium(&mut unresponsive, Duration::from_millis(20));
        assert!(!unresponsive.wait().unwrap().success());
    }
}
impl Drop for Chromium {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake_worker();
        if let Some(worker) = self.worker.take() {
            while !worker.is_finished() {
                while self.rx.try_recv().is_ok() {}
                thread::sleep(Duration::from_millis(8));
            }
            let _ = worker.join();
        }
    }
}
enum Transport {
    #[cfg(target_os = "macos")]
    Shared(runtime::Peer),
    #[cfg(not(target_os = "macos"))]
    Native(crate::chromium_capture::Control),
    #[cfg(test)]
    Mock(
        Box<dyn FnMut(Value) -> Option<Value> + Send>,
        std::collections::VecDeque<Message>,
    ),
}
impl Transport {
    fn send(&mut self, message: Message) -> std::result::Result<(), tungstenite::Error> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Shared(s) => s.send(message),
            #[cfg(not(target_os = "macos"))]
            Self::Native(s) => s.send(message),
            #[cfg(test)]
            Self::Mock(handler, incoming) => {
                if let Message::Text(text) = message {
                    let request: Value = serde_json::from_str(&text).expect("valid CDP JSON");
                    if let Some(reply) = handler(request) {
                        incoming.push_back(Message::Text(reply.to_string().into()));
                    }
                }
                Ok(())
            }
        }
    }
    fn read(&mut self) -> std::result::Result<Message, tungstenite::Error> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Shared(s) => s.read(),
            #[cfg(not(target_os = "macos"))]
            Self::Native(s) => s.read(),
            #[cfg(test)]
            Self::Mock(_, incoming) => incoming.pop_front().ok_or_else(|| {
                tungstenite::Error::Io(std::io::Error::from(std::io::ErrorKind::WouldBlock))
            }),
        }
    }
}
/// The newest captured frame, and the part of the page it shows.
type LatestFrame = Arc<Mutex<Option<(Source, Option<ChromiumRegion>)>>>;
/// How long a new part may take to appear before the whole page returns.
const PART_DEADLINE: Duration = Duration::from_millis(1500);
/// Drawing only the visible part of a zoomed page; see `chromium_region`.
#[derive(Default)]
struct Parts {
    /// What the page's only viewer shows of it.
    wanted: Option<chromium_region::Wanted>,
    /// The request already answered, by `drawn` or by the whole page.
    request: Option<chromium_region::Request>,
    drawn: Option<Region>,
    /// `drawn` is only a step to another scale of the whole page.
    between: bool,
    /// When `drawn` was requested, until its first frame arrives.
    awaited: Option<Instant>,
    /// The rendered size last requested from Chromium.
    applied: Option<(u32, u32)>,
    /// The size before that, and since when: its late frames can already show
    /// the new scale or part, cut off.
    left: Option<((u32, u32), Instant)>,
}
#[cfg(target_os = "macos")]
struct StatePoll {
    checked: Instant,
    active_until: Instant,
}

#[cfg(target_os = "macos")]
impl StatePoll {
    fn new(now: Instant) -> Self {
        Self { checked: now, active_until: now + Duration::from_secs(1) }
    }

    fn deadline(&self, state: &Value, settling: bool, automation: bool) -> Instant {
        // CEF signals page changes. Keep checking promptly until the capture
        // and native window have settled, then only reconcile occasionally.
        let fast = self.checked < self.active_until || settling || automation
            || state["nativeVisible"] == true || state["tabs"].as_array().is_none_or(Vec::is_empty)
            || state["tabs"].as_array().is_some_and(|tabs| tabs.iter().any(|tab| tab["loading"] == true));
        self.checked + if fast { Duration::from_millis(250) } else { Duration::from_secs(2) }
    }
}

struct Cdp {
    #[cfg(target_os = "macos")]
    registered: bool,
    #[cfg(target_os = "macos")]
    command_state: Option<Value>,
    playwright: playwright::Broker,
    trace_cdp: bool,
    chromium_id: u64,
    window_id: Option<i64>,
    session_id: u64,
    chromium_pid: u32,
    profile: String,
    temporary_profile: bool,
    runtime_directory: String,
    resources: crate::resources::ChromiumMonitor,
    socket: Transport,
    capture: Option<crate::chromium_capture::Capture>,
    sequence: u64,
    targets: Vec<String>,
    selected: usize,
    session: String,
    width: u32,
    height: u32,
    /// Largest physical height at which clients display this page.
    render_demand: Option<u32>,
    /// Applied render scale; CSS layout stays width x height.
    render_scale: f64,
    parts: Parts,
    inputs: mpsc::Receiver<Value>,
    latest_frame: LatestFrame,
    streaming: bool,
    #[cfg(any(windows, target_os = "linux"))]
    screencast_size: Option<(u32, u32)>,
    /// Pages are drawn and captured on the CPU: no usable GPU.
    #[cfg(any(windows, target_os = "linux"))]
    software: bool,
    /// The page is shown in its own desktop window, at that window's size.
    #[cfg(not(target_os = "macos"))]
    native_visible: bool,
    /// Pixels of the newest GPU frame, and the wait for one of the new size:
    /// when it was last requested, and how often.
    #[cfg(not(target_os = "macos"))]
    frame_size: Option<(u32, u32)>,
    #[cfg(not(target_os = "macos"))]
    resizing: Option<(Instant, u32)>,
    last_picture: last_picture::LastPicture,
    /// Captured pixels per rendered pixel: the display scale of Chrome's window.
    density: f64,
    context_menu: Value,
    /// Latest find-in-page result for the selected page; cleared when the
    /// selection changes, because Chromium's find state is per page.
    find_result: Value,
    finding: bool,
    context_dirty: bool,
    /// Stable ids for this window's pages. A position changes when a tab
    /// moves, so frontends could not follow a dragged tab or the primary page.
    tab_ids: HashMap<String, u64>,
    next_tab_id: u64,
    /// The attached page's renderer died; its last frame stays until a reload.
    page_crashed: bool,
    /// Outstanding liveness probe, and whether the page stopped answering it.
    heartbeat: Option<(u64, Instant)>,
    heartbeat_at: Instant,
    page_unresponsive: bool,
}
impl Cdp {
    fn send(&mut self, method: &str, mut params: Value, session: Option<String>) -> Result<u64> {
        #[cfg(target_os = "macos")]
        if method.starts_with("Graffitty.") || method.starts_with("Input.") {
            params["windowId"] = json!(self.window_id);
        }
        // Callers use CSS pixels; Chromium hit-tests in the rendered view. The
        // macOS host converts for itself. Wheel distances already are CSS.
        #[cfg(not(target_os = "macos"))]
        if method == "Input.dispatchMouseEvent" && self.render_scale != 1.0 {
            for axis in ["x", "y"] {
                if let Some(value) = params[axis].as_f64() {
                    params[axis] = json!(value * self.render_scale);
                }
            }
        }
        self.sequence += 1;
        let id = self.sequence;
        let mut message = json!({"id":id,"method":method,"params":params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        if self.trace_cdp {
            eprintln!(
                "CDP owner send {} {} session={}",
                id, method, message["sessionId"]
            );
        }
        self.socket
            .send(Message::Text(message.to_string().into()))?;
        Ok(id)
    }
    // Input never waits for an automation command or a frame acknowledgement.
    fn flush_input(&mut self) -> Result<()> {
        if self.session.is_empty() {
            return Ok(());
        }
        for _ in 0..128 {
            let Ok(input) = self.inputs.try_recv() else {
                return Ok(());
            };
            self.last_picture.input(Instant::now(), input["params"]["type"] == "mouseMoved");
            self.send(
                input["method"].as_str().unwrap(),
                input["params"].clone(),
                Some(self.session.clone()),
            )?;
        }
        // A coalesced signal can represent more than one batch.
        #[cfg(target_os = "macos")]
        if let Transport::Shared(peer) = &mut self.socket {
            peer.idle = None;
        }
        Ok(())
    }
    fn service_playwright(&mut self) -> Result<()> {
        for command in self.playwright.poll() {
            self.sequence += 1;
            let id = self.sequence;
            if command.borrowed {
                self.playwright.sent(id, &command.message);
            }
            let mut message = command.message;
            message["id"] = json!(id);
            if self.trace_cdp {
                eprintln!(
                    "CDP borrowed={} send {} {} session={}",
                    command.borrowed, id, message["method"], message["sessionId"]
                );
                if message["method"] == "Page.captureScreenshot" {
                    eprintln!("CDP screenshot options {}", message["params"]);
                }
            }
            self.socket
                .send(Message::Text(message.to_string().into()))?;
        }
        Ok(())
    }
    fn receive(&mut self) -> Result<Option<Value>> {
        self.service_playwright()?;
        self.flush_input()?;
        if let Some(capture) = &mut self.capture {
            if let Some(surface) = capture.receiver.receive() {
                if self.streaming {
                    #[cfg(not(target_os = "macos"))]
                    { self.frame_size = Some((surface.width, surface.height)); }
                    if let Some(part) = self.shown_part((surface.width, surface.height)) {
                        self.last_picture.frame(Instant::now());
                        *self.latest_frame.lock().unwrap() = Some((Source::Surface(Arc::new(surface)), part));
                    }
                }
            }
        }
        let message = match self.socket.read() {
            Ok(message) => message,
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        if let Message::Text(text) = message {
            let value: Value = serde_json::from_str(&text)?;
            if self.trace_cdp {
                eprintln!(
                    "CDP receive id={} method={} session={} error={}",
                    value["id"], value["method"], value["sessionId"], value["error"]
                );
            }
            if self.playwright.receive(&value) {
                return Ok(None);
            }
            if self.heartbeat.is_some_and(|(id, _)| value["id"] == id) {
                self.heartbeat = None;
                // A teardown error answers the probe without the page running
                // again; only a real answer means it is back.
                if self.page_unresponsive && value.get("error").is_none() {
                    self.page_unresponsive = false;
                    self.context_dirty = true;
                }
            }
            if value["method"] == "Graffitty.stateChanged" {
                self.context_dirty = true;
            }
            // A renderer crash leaves the capture on the page's last frame;
            // only a reload replaces the renderer.
            if value["sessionId"].as_str() == Some(self.session.as_str()) {
                match value["method"].as_str() {
                    // A crashed page is reported as crashed, not as a page
                    // that never answered the probe it can no longer answer.
                    Some("Inspector.targetCrashed") => {
                        (self.page_crashed, self.context_dirty) = (true, true);
                        (self.heartbeat, self.page_unresponsive) = (None, false);
                    }
                    Some("Inspector.targetReloadedAfterCrash") => {
                        (self.page_crashed, self.context_dirty) = (false, true);
                        (self.heartbeat, self.page_unresponsive) = (None, false);
                    }
                    _ => {}
                }
            }
            if value["method"] == "Graffitty.contextMenu" && value["params"]["windowId"]==json!(self.window_id) {
                self.context_menu = value["params"].clone();
                self.context_dirty = true;
            }
            // Chromium can still report a stopped search; it is not shown again.
            if value["method"] == "Graffitty.findResult" && self.finding && value["params"]["windowId"]==json!(self.window_id) {
                let params = &value["params"];
                self.find_result = json!({"identifier":params["identifier"],"count":params["count"],"active":params["active"],"final":params["final"]});
                self.context_dirty = true;
            }
            if value["method"] == "Page.screencastFrame" {
                let session = value["sessionId"].as_str().unwrap_or("").to_owned();
                #[cfg(any(windows, target_os = "linux"))]
                let accepting = self.screencast_size.is_some();
                #[cfg(not(any(windows, target_os = "linux")))]
                let accepting = true;
                if accepting && session == self.session && self.streaming {
                    if let Some(data) = value["params"]["data"].as_str() {
                        if data.len() <= 6 * 1024 * 1024 {
                            let bytes = STANDARD.decode(data)?;
                            // Keep only the newest frame if the client/network is slower.
                            // Whole pages need no size check, which parses the image.
                            let part = if self.parts.drawn.is_none() && self.parts.left.is_none() { Some(None) } else {
                                image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok()
                                    .and_then(|image| image.into_dimensions().ok()).and_then(|size| self.shown_part(size))
                            };
                            if let Some(part) = part {
                                *self.latest_frame.lock().unwrap() = Some((Source::Image(Arc::new(bytes)), part));
                            }
                        }
                    }
                }
                self.send(
                    "Page.screencastFrameAck",
                    json!({"sessionId":value["params"]["sessionId"]}),
                    Some(session),
                )?;
            }
            return Ok(Some(value));
        }
        Ok(None)
    }
    /// Linux and Windows hosts connect their control channel before initializing
    /// CEF. Wait until the first page exists before forwarding browser-level CDP.
    #[cfg(any(not(target_os = "macos"), test))]
    fn wait_for_first_page(&mut self, stopping: &AtomicBool) -> Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut request = self.send("Graffitty.diagnostics", json!({}), None)?;
        while !stopping.load(Ordering::Relaxed) {
            if Instant::now() >= deadline {
                return Err("Chromium did not publish its first page within 90 seconds".into());
            }
            let Some(reply) = self.receive()? else { continue };
            if reply["id"] != request { continue; }
            if let Some(error) = reply.get("error").or_else(|| reply["result"].get("error")) {
                return Err(error.to_string().into());
            }
            if reply["result"]["pageTargets"].as_array().is_some_and(|pages| !pages.is_empty()) {
                return Ok(true);
            }
            thread::sleep(Duration::from_millis(25));
            request = self.send("Graffitty.diagnostics", json!({}), None)?;
        }
        Ok(false)
    }

    /// Discover and attach the first page before draining queued commands.
    #[cfg(any(not(target_os = "macos"), test))]
    fn wait_for_initial_state(
        &mut self,
        stopping: &AtomicBool,
        updates: &mpsc::SyncSender<Update>,
        last_state: &mut Value,
    ) -> Result<bool> {
        let ready_deadline = Instant::now() + Duration::from_secs(30);
        while !stopping.load(Ordering::Relaxed) {
            let state = self.state()?;
            if state != *last_state {
                *last_state = state.clone();
                if updates.send(Update::State(state)).is_err() {
                    return Ok(false);
                }
            }
            if !self.targets.is_empty() {
                return Ok(true);
            }
            if Instant::now() >= ready_deadline {
                return Err("Chromium window did not become ready".into());
            }
            thread::sleep(Duration::from_millis(25));
        }
        Ok(false)
    }

    fn call(&mut self, method: &str, params: Value, page: bool) -> Result<Value> {
        let id = self.send(method, params, page.then(|| self.session.clone()))?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(value) = self.receive()? {
                if value["id"] == id {
                    if value.get("error").is_some() {
                        return Err(value["error"].to_string().into());
                    }
                    return Ok(value["result"].clone());
                }
            }
            if Instant::now() >= deadline {
                return Err(format!("Chromium command timed out: {method}").into());
            }
        }
    }
    /// A page stuck in script keeps its renderer, paints nothing and answers
    /// nothing, which is indistinguishable from a still page until something
    /// asks it a question.
    ///
    /// Ask a trivial one; Chromium's own hang monitor watches native input
    /// this hidden window never receives.
    fn heartbeat(&mut self) -> Result<()> {
        if self.session.is_empty() || self.page_crashed || self.playwright.is_active() {
            self.heartbeat = None;
            self.page_unresponsive = false;
            return Ok(());
        }
        match self.heartbeat {
            Some((_, sent)) => {
                if sent.elapsed() > UNRESPONSIVE_PAGE && !self.page_unresponsive {
                    self.page_unresponsive = true;
                    self.context_dirty = true;
                }
            }
            None if self.heartbeat_at.elapsed() > PAGE_HEARTBEAT => {
                let id = self.send("Runtime.evaluate", json!({"expression":"0","returnByValue":true}),
                    Some(self.session.clone()))?;
                self.heartbeat = Some((id, Instant::now()));
                self.heartbeat_at = Instant::now();
            }
            None => {}
        }
        Ok(())
    }
    /// Leased automation keeps exact CSS-pixel screenshots and coordinates.
    fn render_target(&self) -> f64 {
        if self.playwright.is_active() { return 1.0; }
        #[cfg(not(target_os = "macos"))]
        if self.native_visible { return 1.0; }
        #[cfg(any(windows, target_os = "linux"))]
        let pixels = if self.software { SOFTWARE_PIXELS } else { f64::INFINITY };
        #[cfg(not(any(windows, target_os = "linux")))]
        let pixels = f64::INFINITY;
        let scale = render_scale(self.width, self.height, self.render_demand, pixels);
        // A scaled display already captures several pixels per CSS pixel. The
        // macOS host accounts for its own.
        #[cfg(not(target_os = "macos"))]
        if scale > 1.0 { return ((scale / self.density).max(1.0) * 1000.0).floor() / 1000.0; }
        scale
    }
    /// Whether a captured frame shows the rendered size `pixels`.
    fn captured(&self, pixels: (u32, u32), frame: (u32, u32)) -> bool {
        [(pixels.0, frame.0), (pixels.1, frame.1)].into_iter()
            .all(|(side, frame)| (f64::from(side) * self.density - f64::from(frame)).abs() < 2.0)
    }
    /// The part of the page a captured frame shows, `Some(None)` for all of
    /// it, or `None` for a late frame of an earlier part.
    fn shown_part(&mut self, frame: (u32, u32)) -> Option<Option<ChromiumRegion>> {
        if let Some(region) = self.parts.drawn {
            if !self.captured(region.pixels, frame) { return None; }
            self.parts.awaited = None;
            return Some((!self.parts.between).then_some(region.css));
        }
        if self.parts.left.is_some_and(|(size, since)| since.elapsed() < PART_DEADLINE && self.captured(size, frame))
            && !self.captured(self.rendered_size(), frame)
        {
            return None;
        }
        self.parts.left = None;
        Some(None)
    }
    /// Forget the drawn part; the caller applies the whole page.
    fn leave_part(&mut self) {
        (self.parts.request, self.parts.drawn, self.parts.awaited, self.parts.between) = (None, None, None, false);
    }
    /// Choose between the whole page and a part of it. True when that changed.
    fn choose_size(&mut self) -> bool {
        let whole = self.render_target();
        let before = (self.parts.drawn, self.render_scale);
        let late = self.streaming && self.parts.awaited.is_some_and(|since| since.elapsed() > PART_DEADLINE);
        #[cfg(any(windows, target_os = "linux"))]
        let pixels = if self.software { SOFTWARE_PIXELS } else { chromium_region::PIXELS };
        #[cfg(not(any(windows, target_os = "linux")))]
        let pixels = chromium_region::PIXELS;
        #[cfg(not(target_os = "macos"))]
        let native = self.native_visible;
        #[cfg(target_os = "macos")]
        let native = false;
        let request = self.parts.wanted.filter(|_| !native && !self.playwright.is_active()).map(|wanted| {
            chromium_region::Request { wanted, page: (self.width, self.height), whole: self.host_scale(whole),
                whole_pixels: self.scaled_size(whole), density: self.density, pixels }
        });
        let was_between = std::mem::take(&mut self.parts.between) && self.parts.drawn.is_some();
        let drawn = if was_between && self.parts.awaited.is_some() && !late && self.streaming && !native {
            self.parts.between = true;
            self.parts.drawn
        } else if late {
            // This part never appeared. Keep the whole page until the next request.
            self.parts.request = request;
            None
        } else if !was_between && (request == self.parts.request || (request.is_some() && self.parts.awaited.is_some())) {
            // One change at a time: frames are told apart by the size before.
            self.parts.drawn
        } else {
            self.parts.request = request;
            request.and_then(|request| request.region(self.parts.applied))
        };
        let drawn = drawn.or_else(|| {
            let previous = self.parts.applied.filter(|_| self.streaming && !native && before.0.is_none() && before.1 != whole)?;
            let step = chromium_region::between_scales((self.width, self.height), self.host_scale(whole), self.scaled_size(whole), previous);
            self.parts.between = step.is_some();
            step
        });
        if drawn != self.parts.drawn {
            self.parts.awaited = drawn.map(|_| Instant::now());
            self.parts.drawn = drawn;
        }
        // Input stays in CSS pixels while a part is drawn.
        self.render_scale = if drawn.is_some() { 1.0 } else { whole };
        before != (self.parts.drawn, self.render_scale)
    }
    /// Pixels Chromium renders for the page.
    fn rendered_size(&self) -> (u32, u32) {
        if let Some(region) = &self.parts.drawn { return region.pixels; }
        self.scaled_size(self.render_scale)
    }
    /// The macOS host divides a magnified page's scale by its density itself.
    fn host_scale(&self, scale: f64) -> f64 {
        if cfg!(target_os = "macos") && scale > 1.0 { (scale / self.density).max(1.0) } else { scale }
    }
    fn scaled_size(&self, scale: f64) -> (u32, u32) {
        let scale = self.host_scale(scale);
        let pixels = |css: u32| (f64::from(css) * scale).round().clamp(64.0, MAX_RENDER_SIDE) as u32;
        (pixels(self.width), pixels(self.height))
    }
    /// Pins the CSS layout while the page renders at its scale times `nudge`.
    #[cfg(not(target_os = "macos"))]
    fn metrics(&self, nudge: f64) -> Value {
        let mut metrics = json!({"width":self.width,"height":self.height,"deviceScaleFactor":1,"mobile":false});
        let scale = self.render_scale * nudge;
        if let Some(Region { css, scale, .. }) = &self.parts.drawn {
            // Chromium offsets the part in captured, not rendered, pixels, and
            // divides its scale by the display's when the page's is set to 1.
            let scale = scale * self.density * nudge;
            metrics["viewport"] = json!({"x":css.x * self.density,"y":css.y * self.density,"width":css.width,"height":css.height,"scale":scale});
            metrics["dontSetVisibleSize"] = json!(true);
        } else if scale != 1.0 {
            metrics["scale"] = json!(scale);
            metrics["dontSetVisibleSize"] = json!(true);
        }
        metrics
    }
    /// A still page draws one frame after a resize, and Chromium can hand it
    /// to the capturer of the previous size; the new one then waits forever.
    /// A 0.01% scale change draws another frame without changing the layout.
    #[cfg(not(target_os = "macos"))]
    fn settle_resize(&mut self) -> Result<()> {
        let Some((requested, tries)) = self.resizing else { return Ok(()) };
        if requested.elapsed() < Duration::from_millis(120) { return Ok(()); }
        // CDP screencasts resend by themselves.
        let settled = !self.streaming || self.native_visible || self.screencast_size.is_some()
            || self.session.is_empty() || self.frame_size.is_some_and(|frame| self.captured(self.rendered_size(), frame));
        if settled || tries >= 6 {
            self.resizing = None;
            if tries > 0 && !self.session.is_empty() {
                let exact = self.metrics(1.0);
                self.page("Emulation.setDeviceMetricsOverride", exact)?;
            }
            return Ok(());
        }
        self.resizing = Some((Instant::now(), tries + 1));
        let nudged = self.metrics(if tries % 2 == 0 { 1.0 - 1e-4 } else { 1.0 + 1e-4 });
        self.page("Emulation.setDeviceMetricsOverride", nudged)?;
        Ok(())
    }
    /// For another page or a fresh capture: its first picture can be withheld too.
    fn expect_first_picture(&mut self) {
        self.last_picture = Default::default();
        self.last_picture.input(Instant::now(), false);
    }
    /// Draw a page that stopped changing once more. The scale changes by 0.01%
    /// for one frame, which the page cannot notice.
    fn settle_picture(&mut self) -> Result<()> {
        let mut skip = !self.streaming || self.session.is_empty() || self.page_crashed
            || self.page_unresponsive || self.playwright.is_active();
        #[cfg(not(target_os = "macos"))]
        { skip |= self.native_visible; }
        // CDP screencasts resend by themselves.
        #[cfg(any(windows, target_os = "linux"))]
        { skip |= self.screencast_size.is_some(); }
        if skip {
            self.last_picture = Default::default();
            return Ok(());
        }
        // Remember changes meanwhile: a resize settles on the size alone.
        #[cfg(not(target_os = "macos"))]
        if self.resizing.is_some() { return Ok(()); }
        let Some(tries) = self.last_picture.due(Instant::now()) else { return Ok(()) };
        let nudge = if tries % 2 == 0 { 1.0 - 1e-4 } else { 1.0 + 1e-4 };
        // Never wait for a reply: input comes first.
        #[cfg(target_os = "macos")]
        self.send("Graffitty.redraw", json!({"nudge":nudge}), None)?;
        #[cfg(not(target_os = "macos"))]
        for nudge in [nudge, 1.0] {
            let metrics = self.metrics(nudge);
            self.send("Emulation.setDeviceMetricsOverride", metrics, Some(self.session.clone()))?;
        }
        Ok(())
    }
    fn sync_render_scale(&mut self) -> Result<()> {
        if !self.session.is_empty() && self.choose_size() {
            self.context_dirty = true;
            self.apply_size()?;
        }
        Ok(())
    }
    /// Give the page its CSS size and its rendered size.
    fn apply_size(&mut self) -> Result<()> {
        let rendered = self.rendered_size();
        if let Some(previous) = self.parts.applied.replace(rendered) && previous != rendered {
            self.parts.left = Some((previous, Instant::now()));
        }
        #[cfg(target_os = "macos")]
        {
            let mut size = json!({"width":self.width,"height":self.height,"scale":self.render_scale});
            if let Some(Region { css, scale, pixels }) = &self.parts.drawn {
                // Offsets as in `metrics`.
                size["region"] = json!({"x":css.x * self.density,"y":css.y * self.density,"width":css.width,"height":css.height,"scale":scale,
                    "renderedWidth":pixels.0,"renderedHeight":pixels.1});
            }
            self.call("Graffitty.resize", size, false)?;
            self.context_dirty = true;
        }
        #[cfg(not(target_os = "macos"))]
        {
            (self.frame_size, self.resizing) = (None, Some((Instant::now(), 0)));
            let metrics = self.metrics(1.0);
            let (width, height) = rendered;
            let size = json!({"width":self.width,"height":self.height,"renderedWidth":width,"renderedHeight":height});
            if self.render_scale == 1.0 && self.parts.drawn.is_none() {
                if self.parts.left.is_some() {
                    // Leave the old scale or part before changing the size, or a
                    // frame of the new size could still show it.
                    let mut whole = metrics.clone();
                    whole["dontSetVisibleSize"] = json!(true);
                    self.page("Emulation.setDeviceMetricsOverride", whole)?;
                }
                self.call("Graffitty.resize", size, false)?;
                self.page("Emulation.setDeviceMetricsOverride", metrics)?;
            } else {
                // Pin the layout first, so the page never sees the rendered
                // size. Set that size last: resizing a window lays out its page.
                self.page("Emulation.setDeviceMetricsOverride", metrics)?;
                self.call("Graffitty.resize", size, false)?;
                self.page("Emulation.setVisibleSize", json!({"width":width,"height":height}))?;
            }
        }
        #[cfg(any(windows, target_os = "linux"))]
        if self.screencast_size.is_some() { self.sync_screencast(true)?; }
        Ok(())
    }
    fn set_streaming(&mut self, enabled: bool) -> Result<()> {
        // Keep the compositor live while CDP borrows a page in a hidden tab.
        // Screenshots need a frame even when the frontend has stopped subscribing.
        //
        // Release the lease to return to frontend subscription demand.
        let enabled = enabled || self.playwright.is_active();
        if self.session.is_empty() || enabled == self.streaming {
            return Ok(());
        }
        let _capture = self.call("Graffitty.capture", json!({"enabled":enabled}), false)?;
        self.streaming = enabled;
        #[cfg(target_os = "macos")]
        { self.context_dirty = true; }
        self.expect_first_picture();
        // Frames only arrive from now on.
        if self.parts.awaited.is_some() { self.parts.awaited = Some(Instant::now()); }
        #[cfg(any(windows, target_os = "linux"))]
        self.sync_screencast(_capture["softwareScreencast"] == true && _capture["nativeVisible"] != true)?;
        Ok(())
    }
    #[cfg(any(windows, target_os = "linux"))]
    fn sync_screencast(&mut self, embedded_software: bool) -> Result<()> {
        // Every repaint matters: sampling every Nth update can miss a static page.
        if self.session.is_empty() {
            // Chromium already destroyed the old target and its screencast.
            self.screencast_size = None;
            return Ok(());
        }
        let wanted = (self.streaming && embedded_software)
            .then(|| software_frame(self.rendered_size()));
        if wanted == self.screencast_size { return Ok(()); }
        if self.screencast_size.is_some() {
            self.page("Page.stopScreencast", json!({}))?;
            self.screencast_size = None;
        }
        if let Some((width, height)) = wanted {
            // receive() may see the first static frame while waiting for the reply.
            self.screencast_size = wanted;
            // A smaller limit would shrink a late frame of the previous size,
            // which then passes for one of the new size.
            let limit = if (width, height) == self.rendered_size() { (4096, 4096) } else { (width, height) };
            if let Err(error) = self.page("Page.startScreencast", json!({
                "format":if width * height > PNG_PIXELS { "jpeg" } else { "png" },"quality":92,
                "maxWidth":limit.0,"maxHeight":limit.1,"everyNthFrame":1})) {
                self.screencast_size = None;
                return Err(error);
            }
        }
        Ok(())
    }
    fn tab_id(&mut self, target: &str) -> u64 {
        if let Some(&id) = self.tab_ids.get(target) {
            return id;
        }
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tab_ids.insert(target.to_owned(), id);
        id
    }
    fn tab_index(&self, args: &Value) -> Result<usize> {
        let id = args["chromium_id"].as_u64().ok_or("Expected chromium_id")?;
        self.targets.iter().position(|target| self.tab_ids.get(target) == Some(&id))
            .ok_or_else(|| "Unknown page".into())
    }
    fn page(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call(method, params, true)
    }
    fn attach(&mut self, index: usize) -> Result<()> {
        let target = self
            .targets
            .get(index)
            .ok_or("Unknown chromium tab")?
            .clone();
        let streaming = self.streaming;
        (self.find_result, self.finding) = (Value::Null, false);
        self.set_streaming(false)?;
        #[cfg(any(windows, target_os = "linux"))]
        self.sync_screencast(false)?;
        // Detaching drops the pinned layout; the page left behind must already
        // be back at its CSS size.
        #[cfg(not(target_os = "macos"))]
        if !self.session.is_empty() && (self.render_scale != 1.0 || self.parts.drawn.is_some()) {
            self.render_scale = 1.0;
            self.leave_part();
            if let Err(error) = self.apply_size() && error.downcast_ref::<tungstenite::Error>().is_some() {
                self.context_dirty = true;
                return Err(error);
            }
        }
        if !self.session.is_empty() {
            let session = std::mem::take(&mut self.session);
            // Clear before detaching so a later failure cannot leave a dead
            // session id behind; ignore CDP errors when Chromium already closed it.
            if let Err(error) = self.call(
                "Target.detachFromTarget",
                json!({"sessionId": session}),
                false,
            ) && error.downcast_ref::<tungstenite::Error>().is_some()
            {
                self.context_dirty = true;
                return Err(error);
            }
        }
        // The CEF target mapping appears asynchronously after tab creation.
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Err(error) = self.call("Graffitty.select", json!({"targetId":target}), false) {
            if error.downcast_ref::<tungstenite::Error>().is_some() {
                self.context_dirty = true;
                return Err(error);
            }
            if Instant::now() > deadline {
                self.context_dirty = true;
                return Err("Capture tab mapping timed out".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
        self.selected = index;
        let session = match self
            .call(
                "Target.attachToTarget",
                json!({"targetId":target,"flatten":true}),
                false,
            )
            .and_then(|reply| {
                reply["sessionId"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "Missing page session".into())
            }) {
            Ok(session) => session,
            Err(error) => {
                self.context_dirty = true;
                return Err(error);
            }
        };
        self.session = session;
        // Capture goes on when Chromium itself closed the previous page.
        self.expect_first_picture();
        // Reports this page's renderer crashes and reloads.
        self.page_crashed = false;
        self.heartbeat = None;
        self.page_unresponsive = false;
        self.page("Inspector.enable", json!({}))?;
        // A new page starts whole; the next tick may draw a part of it.
        self.leave_part();
        self.render_scale = self.render_target();
        self.apply_size()?;
        self.set_streaming(streaming)?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    fn state_deadline(&self, poll: &StatePoll, state: &Value) -> Instant {
        let settling = self.streaming && (self.parts.awaited.is_some()
            || self.last_picture.deadline().is_some() || state["captureFrames"] == 0);
        poll.deadline(state, settling, self.playwright.is_active())
    }

    fn state(&mut self) -> Result<Value> {
        let state = self.read_state()?;
        // A tab command can consume a stateChanged event while reading its
        // reply. Publish the same snapshot to viewers on this pass.
        #[cfg(target_os = "macos")]
        { self.command_state = Some(state.clone()); }
        Ok(state)
    }

    fn read_state(&mut self) -> Result<Value> {
        self.context_dirty = false;
        let inventory = self.call("Target.getTargets", json!({}), false)?;
        let mut pages: Vec<_> = inventory["targetInfos"]
            .as_array()
            .ok_or("Missing chromium tabs")?
            .iter()
            .filter(|t| t["type"] == "page")
            .cloned()
            .collect();
        #[cfg(target_os = "macos")]
        let diagnostics = {
            let diagnostics = self.call("Graffitty.diagnostics", json!({}), false)?;
            if let Some(error) = diagnostics["error"].as_str().filter(|error| !error.is_empty()) {
                return Err(error.to_owned().into());
            }
            let windows = diagnostics["windows"].as_array().ok_or("Missing Chromium windows")?;
            if self.window_id.is_none() {
                self.window_id = windows.first().and_then(|window|window["id"].as_i64());
            }
            let Some(window_id) = self.window_id else {
                return Ok(json!({"tabs":[],"chromiumId":-1,"sessionId":self.session_id,"windows":[]}));
            };
            let Some(window) = windows.iter().find(|window|window["id"]==window_id) else {
                return Ok(json!({"tabs":[],"chromiumId":-1,"sessionId":self.session_id,"windowId":window_id,"closed":true,"windows":windows}));
            };
            let tabs=window["tabs"].as_array().ok_or("Missing window tabs")?;
            pages.retain(|page|tabs.iter().any(|tab|tab["target"]==page["targetId"]));
            pages.sort_by_key(|page|tabs.iter().position(|tab|tab["target"]==page["targetId"]).unwrap_or(usize::MAX));
            if !self.registered && let Some(capture) = &self.capture {
                self.call("Graffitty.registerWindow", json!({"endpoint":capture.endpoint}),false)?;
                self.registered = true;
            }
            diagnostics
        };
        #[cfg(not(target_os = "macos"))]
        let diagnostics = {
            let diagnostics = self.call("Graffitty.diagnostics", json!({}), false)?;
            if let Some(error) = diagnostics["error"].as_str().filter(|error| !error.is_empty()) {
                return Err(error.to_owned().into());
            }
            let targets = diagnostics["pageTargets"].as_array().ok_or("Missing CEF page inventory")?;
            pages.retain(|page| targets.contains(&page["targetId"]));
            pages.sort_by_key(|page| targets.iter().position(|target| target == &page["targetId"]).unwrap());
            diagnostics
        };
        let selected_target = self.targets.get(self.selected).cloned();
        self.targets = pages.iter().filter_map(|p|p["targetId"].as_str().map(str::to_owned)).collect();
        let mut selection = selected_target.as_ref().and_then(|target|self.targets.iter().position(|id|id==target)).unwrap_or(0);
        #[cfg(target_os = "macos")]
        if let Some(tab) = diagnostics["windows"].as_array().and_then(|windows|windows.iter().find(|w|w["id"].as_i64()==self.window_id))
            .and_then(|w|w["tabs"].as_array()).and_then(|tabs|tabs.iter().find(|t|t["selected"]==true))
            && let Some(index) = self.targets.iter().position(|id|tab["target"]==*id) { selection=index; }
        #[cfg(not(target_os = "macos"))]
        if let Some(index) = self.targets.iter().position(|id| diagnostics["nativeSelectedTargetId"] == *id) {
            selection = index;
        }
        let selection_changed = self.targets.get(selection) != selected_target.as_ref();
        if selected_target.as_ref().is_some_and(|target|!inventory["targetInfos"].as_array().unwrap().iter().any(|p|p["targetId"]==*target)) {
            // Chromium automatically destroys the flattened session with a
            // closed target. A moved target still exists and must be detached.
            self.session.clear();
        }
        if self.targets.is_empty() {
            // The native host creates the first hidden window itself. A CDP
            // createTarget during startup would create/show another window.
            return Ok(json!({"tabs":[],"chromiumId":-1}));
        }
        if self.session.is_empty() || selection_changed {
            // A detached target can still exist in another window; explicitly
            // detach this pane's CDP session before choosing its survivor.
            self.attach(selection)?;
        } else { self.selected=selection; }
        #[cfg(not(target_os = "macos"))]
        { self.native_visible = diagnostics["nativeVisible"] == true; }
        self.density = diagnostics["backingScale"].as_f64().filter(|scale| (0.5..=8.0).contains(scale)).unwrap_or(1.0);
        #[cfg(any(windows, target_os = "linux"))]
        {
            let transport = diagnostics["captureTransport"].as_str();
            self.software = matches!(transport, Some("cdp-screencast" | "sealed-memfd"));
            self.sync_render_scale()?;
            self.sync_screencast(transport == Some("cdp-screencast") && !self.native_visible)?;
        }
        let targets = self.targets.clone();
        self.tab_ids.retain(|target, _| targets.contains(target));
        let ids: Vec<u64> = targets.iter().map(|target| self.tab_id(target)).collect();
        let tabs: Vec<_> = targets.iter().enumerate().map(|(index, id)| {
            let page = pages.iter().find(|page| page["targetId"] == *id).unwrap();
            let mut tab = json!({"id":ids[index], "title":page["title"], "url":page["url"],
                "selected":index == self.selected, "loading":false});
            if let Some(details) = diagnostics["pageDetails"][id].as_object() {
                tab.as_object_mut().unwrap().extend(details.clone());
            }
            tab
        }).collect();
        let selected_id = ids[self.selected];
        let mut state = json!({"tabs":tabs,"chromiumId":selected_id,"capturedPageId":selected_id,"nativeVisible":false,"contextMenu":self.context_menu,"findResult":self.find_result,"captureTransport":if cfg!(target_os="macos"){"iosurface"}else if cfg!(windows){"d3d-shared-texture"}else{"vulkan-opaque-fd"}, "pid":self.chromium_pid, "profile":self.profile, "temporaryProfile":self.temporary_profile, "primaryTargetId":self.targets[self.selected], "runtimeDirectory":self.runtime_directory(),"sessionId":self.session_id,"windowId":self.window_id});
        // Back/Forward availability for the attached page, which clients read as
        // can_go_back/can_go_forward. History is chromium-side state; a page
        // between sessions simply reports neither.
        if self.page_crashed && let Some(tab) = state["tabs"].get_mut(self.selected) {
            tab["crashed"] = json!(true);
        }
        if self.page_unresponsive && let Some(tab) = state["tabs"].get_mut(self.selected) {
            tab["notResponding"] = json!(true);
        }
        // Native close/quit controls can also hide the window. Query the
        // host instead of caching the last requested mode in the owner.
        state.as_object_mut().unwrap().extend(
            diagnostics.as_object().ok_or("Invalid chromium diagnostics")?.clone());
        // Clients map pointers through these; the macOS host reports its own.
        #[cfg(not(target_os = "macos"))]
        {
            let (width, height) = self.scaled_size(self.render_scale);
            state["renderScale"] = json!(self.render_scale);
            state["previewSize"] = json!([width, height]);
        }
        Ok(state)
    }
    fn runtime_directory(&self) -> String {
        self.runtime_directory.clone()
    }
    fn evaluate(&mut self, expression: String) -> Result<Value> {
        // A crashed or stuck renderer cannot answer; fail now rather than
        // holding this pane's command channel until the timeout.
        if self.page_crashed {
            return Err("The page crashed; reload it to continue".into());
        }
        if self.page_unresponsive {
            return Err("The page is not responding; reload it to continue".into());
        }
        let value=self.page("Runtime.evaluate",json!({"expression":expression,"returnByValue":true,"awaitPromise":true,"timeout":10000}))?;
        if value.get("exceptionDetails").is_some() {
            return Err(value["exceptionDetails"].to_string().into());
        }
        evaluated_value(value["result"]["value"].clone())
    }
    fn dom(&mut self, action: &str, args: &Value) -> Result<Value> {
        let mut params = args.clone();
        if action == "snapshot" {
            params["generation"] = json!(uuid::Uuid::new_v4().simple().to_string());
        }
        self.evaluate(format!(
            "({})({})",
            // The shared asset is a complete function-expression statement.
            // Its trailing separator cannot appear inside this call expression.
            include_str!("../chromium/automation.js").trim().trim_end_matches(';'),
            json!({"action":action,"params":params})
        ))
    }
    fn command(&mut self, action: &str, args: &Value) -> Result<Value> {
        match action {
            "chromium.attach" => {
                self.service_playwright()?;
                if self.session.is_empty() {
                    self.state()?;
                }
                let target = self
                    .targets
                    .get(self.selected)
                    .ok_or("Chromium page is not ready")?;
                self.playwright.open(self.chromium_id, target)
            }
            "chromium.detach" => {
                let token = args["lease"].as_str().ok_or("Expected attachment lease")?;
                self.playwright.release(Some(token));
                self.service_playwright()?;
                Ok(json!({"detached":true}))
            }
            "resources" => self.resources.request(args).map_err(Into::into),
            "chromium.eval" => self.evaluate(
                args["expression"]
                    .as_str()
                    .ok_or("Expected expression")?
                    .into(),
            ),
            "chromium.snapshot" => self.dom("snapshot", args),
            "chromium.fill" => self.dom("fill", args),
            "chromium.scroll" => self.dom("scroll", args),
            "chromium.navigate" => {
                let url = args["url"]
                    .as_str()
                    .filter(|url| is_allowed_web_url(url))
                    .ok_or_else(|| crate::api::error("invalid_url", "Use http(s) or about:blank"))?;
                self.page("Page.navigate", json!({"url": url}))
            }
            "chromium.click" => {
                let point = self.dom("locate", args)?;
                for kind in ["mousePressed", "mouseReleased"] {
                    self.page("Input.dispatchMouseEvent",json!({"type":kind,"x":point["x"],"y":point["y"],"button":"left","clickCount":1}))?;
                }
                Ok(json!({"clicked":true}))
            }
            "chromium.press" => {
                let key = args["key"].as_str().ok_or("Expected key")?;
                let code = match key {
                    "Enter" => 13,
                    "Tab" => 9,
                    "Escape" => 27,
                    "Backspace" => 8,
                    "Delete" => 46,
                    "ArrowLeft" => 37,
                    "ArrowUp" => 38,
                    "ArrowRight" => 39,
                    "ArrowDown" => 40,
                    "Space" => 32,
                    _ => return Err("Unsupported key".into()),
                };
                for kind in ["keyDown", "keyUp"] {
                    let mut params = json!({"type":kind,"key":if key=="Space"{" "}else{key},"windowsVirtualKeyCode":code});
                    if kind == "keyDown" && ["Enter", "Space"].contains(&key) {
                        params["text"] = json!(if key == "Enter" { "\r" } else { " " });
                    }
                    self.page("Input.dispatchKeyEvent", params)?;
                }
                Ok(json!({"pressed":key}))
            }
            "chromium.wait" => {
                let deadline = Instant::now()
                    + Duration::from_millis(
                        args["timeout_ms"].as_u64().unwrap_or(10000).clamp(1, 30000),
                    );
                loop {
                    let value = self.dom("wait", args)?;
                    if value["ready"] == true {
                        return Ok(value);
                    }
                    if Instant::now() >= deadline {
                        return Err("Page condition not reached".into());
                    }
                    let next = Instant::now() + Duration::from_millis(25);
                    while Instant::now() < next {
                        self.receive()?;
                    }
                }
            }
            "context-menu-select" => self.call("Graffitty.contextMenuSelect", args.clone(), false),
            // Chromium's find-in-page engine on the selected page. A new query
            // restarts the count; `find_next` steps through the current one.
            "find" => {
                let text = args["text"].as_str().filter(|text| !text.is_empty() && text.len() <= 4096)
                    .ok_or("Find text is empty or too long")?;
                let find_next = args["find_next"] == true;
                let params = |find_next: bool| json!({"text":text,"backward":args["backward"] == true,
                    "matchCase":args["match_case"] == true,"findNext":find_next});
                self.finding = true;
                if find_next {
                    return self.page("Graffitty.find", params(true));
                }
                // A new CEF find session only highlights its matches. Like
                // Chrome, also make the first (or, backward, the last)
                // active.
                //
                // The previous query's active match must not be the starting
                // point: stepping on from it drifts one match per keystroke,
                // and Chromium then reports the wrong ordinal.
                self.find_result = Value::Null;
                self.page("Graffitty.stopFinding", json!({"clearSelection":true}))?;
                self.page("Graffitty.find", params(false))?;
                self.page("Graffitty.find", params(true))
            }
            "find-stop" => {
                self.finding = false;
                self.find_result = Value::Null;
                self.context_dirty = true;
                self.page("Graffitty.stopFinding", json!({"clearSelection":args["clear_selection"] == true}))
            }
            "render-demand" => {
                self.render_demand = args["height"].as_u64().map(|height| height.clamp(1, 8192) as u32);
                let region = &args["region"];
                self.parts.wanted = serde_json::from_value(region["part"].clone()).ok().zip(region["height"].as_u64())
                    .map(|(part, height)| chromium_region::Wanted { part, height: height as u32 });
                Ok(json!({}))
            }
            "chrome-state" => self.state(),
            "cdp" => self.page(
                args["method"].as_str().ok_or("Missing CDP method")?,
                args.get("params").cloned().unwrap_or(json!({})),
            ),
            "resize" => {
                self.width = args["width"].as_u64().unwrap_or(1000).clamp(64, 4096) as u32;
                self.height = args["height"].as_u64().unwrap_or(700).clamp(64, 4096) as u32;
                self.parts.awaited = None; // The awaited part belongs to the old size.
                self.choose_size();
                self.context_dirty = true;
                self.apply_size()?;
                Ok(json!({}))
            }
            "tab-select" => {
                let index = self.tab_index(args)?;
                self.attach(index)?;
                self.state()
            }
            "tab-move" => {
                // Chromium chrome drag-reorder. Page ids are stable, so the
                // selected page keeps its id; only positions change.
                let from = self.tab_index(args)?;
                let index = args["index"].as_u64().ok_or("Expected tab index")? as usize;
                if from >= self.targets.len() || index >= self.targets.len() {
                    return Err("Invalid tab index".into());
                }
                self.call("Graffitty.moveTab", json!({"targetId":self.targets[from],"index":index}),false)?;
                let selected = self.targets.get(self.selected).cloned();
                let target = self.targets.remove(from);
                self.targets.insert(index, target);
                if let Some(selected) = selected {
                    self.selected = self.targets.iter().position(|id| *id == selected).unwrap_or(0);
                }
                self.state()
            }
            "tab-new" => {
                let value = self.call(
                    "Graffitty.createTab",
                    // On macOS create inside the existing hidden window via
                    // the tab bridge. CDP createTarget shows the native window
                    // even when background is true in the Chrome runtime.
                    json!({"url":args.get("url").cloned().unwrap_or(json!("about:blank")),"background":true}),
                    false,
                )?;
                self.state()?;
                let id = value["targetId"].as_str().unwrap_or("");
                if let Some(index) = self.targets.iter().position(|t| t == id) {
                    self.attach(index)?;
                }
                self.state()
            }
            "tab-close" => {
                let index = self.tab_index(args)?;
                let id = self.targets.get(index).ok_or("Unknown page")?.clone();
                // Select the surviving neighbor before destroying the active page.
                // If the active page closes first, Chromium can select the first page
                // and briefly show its pixels under the neighbor's tab.
                if index == self.selected && self.targets.len() > 1 {
                    let neighbour = if index + 1 < self.targets.len() { index + 1 } else { index - 1 };
                    self.attach(neighbour)?;
                }
                let selected = self.targets.get(self.selected).cloned();
                self.call("Target.closeTarget", json!({"targetId":id}), false)?;
                // Target removal is asynchronous. Wait briefly so the closed
                // page is neither kept nor appended again by state().
                let deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < deadline
                    && self.call("Target.getTargets", json!({}), false)?["targetInfos"]
                        .as_array()
                        .is_some_and(|targets| targets.iter().any(|t| t["targetId"] == id.as_str()))
                {
                    let next = Instant::now() + Duration::from_millis(20);
                    while Instant::now() < next {
                        self.receive()?;
                    }
                }
                self.targets.retain(|target| *target != id);
                if selected.as_ref() == Some(&id) {
                    // Like Chrome, closing the selected page selects its
                    // neighbour; its session ended with the page.
                    self.session.clear();
                    self.streaming = false;
                    if !self.targets.is_empty() {
                        self.attach(index.min(self.targets.len() - 1))?;
                    }
                } else if let Some(selected) = selected {
                    // Closing another page keeps the selected page and session.
                    self.selected = self.targets.iter().position(|target| *target == selected).unwrap_or(0);
                }
                self.state()
            }
            "tab-navigate" => {
                if args.get("chromium_id").is_some() && self.tab_index(args)? != self.selected {
                    return Err("The selected Chromium page changed".into());
                }
                // Typed address-bar text: Chrome's omnibox picks the URL or a
                // search with the profile's default engine, as a real window would.
                let text = args["text"].as_str().map(str::trim).filter(|t| !t.is_empty())
                    .ok_or("Enter a chromium address")?;
                let resolved = self.call("Graffitty.classify", json!({"text":text}), false).map_err(|error| {
                    let error = error.to_string();
                    serde_json::from_str::<Value>(&error).ok()
                        .and_then(|e| e["message"].as_str().map(str::to_owned)).unwrap_or(error)
                })?;
                let url = resolved["url"].as_str().ok_or("Chrome did not resolve the address")?;
                // Clients may be remote: never let them open host files or browser internals.
                if !is_allowed_web_url(url) {
                    return Err("Use an http:// or https:// URL".into());
                }
                self.page("Page.navigate", json!({"url":url}))
            }
            "history-query" => {
                // Address-bar suggestions ranked by Chrome's omnibox from the
                // profile's local history; typing never reaches a search service.
                let text = args["text"].as_str().ok_or("Expected history text")?;
                if text.len() > 2048 {
                    return Err("History text is limited to 2048 bytes".into());
                }
                let limit = args.get("limit").map_or(Some(8), Value::as_u64).filter(|l| (1..=20).contains(l))
                    .ok_or("History limit must be 1-20")?;
                if text.trim().is_empty() {
                    return Ok(json!({"matches":[]}));
                }
                history_matches(&self.call("Graffitty.historyQuery", json!({"text":text,"limit":limit}), false)?)
            }
            "tab-reload" if self.page_unresponsive => {
                // A stuck renderer never runs Page.reload, and a same-site
                // load would reuse it.
                //
                // A different document commits in a new renderer and Chromium
                // ends the stuck one, which leaves no crash report
                // (Page.crash would, and macOS shows each as a "quit
                // unexpectedly" dialog).
                //
                // It then replaces itself with the page, so history gains no
                // extra entry.
                let history = self.page("Page.getNavigationHistory", json!({}))?;
                let url = history["entries"].get(history["currentIndex"].as_u64().unwrap_or(0) as usize)
                    .and_then(|entry| entry["url"].as_str()).unwrap_or("about:blank").to_owned();
                let script = format!("<script>location.replace({})</script>", serde_json::to_string(&url)?);
                self.page("Page.navigate", json!({"url": format!("data:text/html;base64,{}", STANDARD.encode(script))}))
            }
            "tab-reload" => self.page("Page.reload", json!({})),
            "tab-stop" => self.page("Page.stopLoading", json!({})),
            "tab-back" | "tab-forward" => {
                let h = self.page("Page.getNavigationHistory", json!({}))?;
                let index = h["currentIndex"].as_i64().unwrap_or(0)
                    + if action == "tab-back" { -1 } else { 1 };
                let entry = h["entries"]
                    .as_array()
                    .and_then(|a| usize::try_from(index).ok().and_then(|i| a.get(i)))
                    .ok_or("No history entry")?;
                self.page(
                    "Page.navigateToHistoryEntry",
                    json!({"entryId":entry["id"]}),
                )
            }
            "chrome-native" | "chrome-world" => {
                self.context_dirty = true;
                #[cfg(not(target_os = "macos"))]
                if action == "chrome-native" {
                    self.native_visible = true;
                    self.sync_render_scale()?;
                }
                self.call("Graffitty.present", json!({"mode":if action == "chrome-native" {"native"} else {"embedded"}}), false)
            }
            "capture-enabled" => Ok(json!({"ok":true})),
            _ => Err(format!("Unsupported chromium action: {action}").into()),
        }
    }
}

/// Chrome's version 1 history reply, reduced to entries `tab-navigate` accepts.
fn history_matches(result: &Value) -> Result<Value> {
    if result["version"] != 1 {
        return Err("Unexpected Chrome history protocol version".into());
    }
    let matches = result["matches"].as_array().ok_or("Chrome history reply has no matches")?;
    let matches: Vec<Value> = matches
        .iter()
        .filter_map(|entry| {
            let url = entry["url"].as_str()?;
            (url.starts_with("https://") || url.starts_with("http://"))
                .then(|| json!({"url":url,"title":entry["title"].as_str().unwrap_or("")}))
        })
        .collect();
    Ok(json!({ "matches": matches }))
}

#[cfg(test)]
mod error_tests {
    use super::*;

    #[test]
    fn history_keeps_only_navigable_entries_of_the_current_version() {
        let reply = json!({"version":1,"matches":[
            {"url":"https://github.com/","title":"GitHub","type":"history-url"},
            {"url":"file:///etc/hosts","title":"hosts"},
            {"url":"http://example.com/"}]});
        assert_eq!(history_matches(&reply).unwrap(), json!({"matches":[
            {"url":"https://github.com/","title":"GitHub"},
            {"url":"http://example.com/","title":""}]}));
        assert!(history_matches(&json!({"version":2,"matches":[]})).is_err());
    }

    #[test]
    fn stale_dom_reference_survives_the_chromium_command_reply() {
        let value = json!({"error":{"code":"stale_ref","message":"Take a fresh snapshot and use its element reference"}});
        let error = evaluated_value(value.clone()).unwrap_err();
        assert_eq!(command_error(&error), value["error"]);
        assert_eq!(evaluated_value(json!({"clicked":true})).unwrap(), json!({"clicked":true}));
        let unexpected = evaluated_value(json!({"error":"page failed"})).unwrap_err();
        assert_eq!(command_error(&unexpected)["code"], "chromium_error");
    }

    #[test]
    fn browser_url_policy_stays_consistent_across_navigation_commands() {
        for allowed in [
            "https://example.com",
            "http://127.0.0.1:8080/page",
            "about:blank",
            "about:blank#section",
            "about:blank?q=1",
        ] {
            assert!(is_allowed_web_url(allowed), "should allow {allowed}");
            assert!(validate_rpc_command("tab-new", &json!({"url": allowed})).is_ok());
            for method in ["Page.navigate", "Graffitty.createTab", "Target.createTarget"] {
                assert!(
                    validate_rpc_command("cdp", &json!({"method": method, "params": {"url": allowed}}))
                        .is_ok(),
                    "should allow {method} -> {allowed}"
                );
            }
        }
        assert!(validate_rpc_command("tab-new", &json!({})).is_ok());
        assert!(validate_rpc_command("tab-new", &json!({"url": null})).is_ok());

        for blocked in [
            "",
            "file:///etc/passwd",
            "chrome://settings",
            "javascript:alert(1)",
            "data:text/html,hi",
        ] {
            assert!(!is_allowed_web_url(blocked), "should reject {blocked}");
            let tab_err = validate_rpc_command("tab-new", &json!({"url": blocked})).unwrap_err();
            assert_eq!(command_error(&tab_err)["code"], "invalid_url");
            for method in ["Page.navigate", "Graffitty.createTab", "Target.createTarget"] {
                let cdp_err = validate_rpc_command(
                    "cdp",
                    &json!({"method": method, "params": {"url": blocked}}),
                )
                .unwrap_err();
                assert_eq!(command_error(&cdp_err)["code"], "invalid_url");
            }
        }
        let non_str = validate_rpc_command("tab-new", &json!({"url": 123})).unwrap_err();
        assert_eq!(command_error(&non_str)["code"], "invalid_url");

        // Trusted CDP browser control methods remain unaffected.
        for (method, params) in [
            ("Runtime.evaluate", json!({"expression": "1+1", "returnByValue": true})),
            ("Input.insertText", json!({"text": "hello"})),
            ("Graffitty.zoom", json!({"direction": 1})),
            ("Graffitty.diagnostics", json!({})),
            ("Browser.getWindowForTarget", json!({"targetId": "t"})),
        ] {
            assert!(
                validate_rpc_command("cdp", &json!({"method": method, "params": params})).is_ok(),
                "trusted CDP method {method} must stay allowed"
            );
        }
    }
}

#[cfg(test)]
mod cdp_tests {
    use super::*;
    use std::collections::BTreeSet;

    #[cfg(target_os = "macos")]
    #[test]
    fn only_settled_embedded_pages_slow_the_state_poll() {
        let start = Instant::now();
        let mut poll = StatePoll::new(start);
        let mut state = json!({"tabs":[{"loading":false}],"nativeVisible":false});
        let fast = Duration::from_millis(250);
        assert_eq!(poll.deadline(&state, false, false), start + fast);
        poll.checked = start + Duration::from_secs(1);
        assert_eq!(poll.deadline(&state, false, false), poll.checked + Duration::from_secs(2));
        assert_eq!(poll.deadline(&state, true, false), poll.checked + fast);
        assert_eq!(poll.deadline(&state, false, true), poll.checked + fast);
        state["nativeVisible"] = json!(true);
        assert_eq!(poll.deadline(&state, false, false), poll.checked + fast);
        state["nativeVisible"] = json!(false);
        state["tabs"][0]["loading"] = json!(true);
        assert_eq!(poll.deadline(&state, false, false), poll.checked + fast);
    }

    fn mock_cdp(handler: impl FnMut(Value) -> Option<Value> + Send + 'static) -> Cdp {
        let (_input_tx, inputs) = mpsc::sync_channel(16);
        let resources = Arc::new(terminal_resource_monitor::Service::new().unwrap());
        Cdp {
            playwright: playwright::Broker::default(),
            #[cfg(target_os = "macos")]
            registered: false,
            #[cfg(target_os = "macos")]
            command_state: None,
            trace_cdp: false,
            chromium_id: 1,
            window_id: None,
            session_id: 1,
            chromium_pid: 1,
            profile: String::new(),
            temporary_profile: true,
            runtime_directory: String::new(),
            resources: crate::resources::ChromiumMonitor::new(resources, 1, 1),
            socket: Transport::Mock(Box::new(handler), std::collections::VecDeque::new()),
            capture: None,
            sequence: 0,
            targets: vec![],
            selected: 0,
            session: String::new(),
            width: 1000,
            height: 700,
            render_demand: None,
            render_scale: 1.0,
            parts: Default::default(),
            inputs,
            latest_frame: Arc::new(Mutex::new(None)),
            streaming: false,
            #[cfg(any(windows, target_os = "linux"))]
            screencast_size: None,
            #[cfg(any(windows, target_os = "linux"))]
            software: false,
            #[cfg(not(target_os = "macos"))]
            native_visible: false,
            #[cfg(not(target_os = "macos"))]
            frame_size: None,
            #[cfg(not(target_os = "macos"))]
            resizing: None,
            density: 1.0,
            last_picture: Default::default(),
            context_menu: Value::Null,
            find_result: Value::Null,
            finding: false,
            context_dirty: false,
            tab_ids: HashMap::new(),
            next_tab_id: 1,
            page_crashed: false,
            heartbeat: None,
            heartbeat_at: Instant::now(),
            page_unresponsive: false,
        }
    }

    #[test]
    fn wait_for_first_page_and_initial_state_attach_before_commands() {
        let diag_calls = Arc::new(Mutex::new(0usize));
        let diag_calls_mock = Arc::clone(&diag_calls);
        let mut cdp = mock_cdp(move |req| {
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let result = match method {
                "Graffitty.diagnostics" => {
                    let mut calls = diag_calls_mock.lock().unwrap();
                    *calls += 1;
                    if *calls == 1 {
                        json!({"pageTargets": [], "windows": [], "pageDetails": {}})
                    } else {
                        json!({
                            "pageTargets": ["target-1"],
                            "windows": [{"id": 1, "tabs": [{"target": "target-1", "selected": true}]}],
                            "pageDetails": {},
                        })
                    }
                }
                "Target.getTargets" => json!({
                    "targetInfos": [{"targetId": "target-1", "type": "page", "title": "Home", "url": "https://example.com"}]
                }),
                "Target.attachToTarget" => json!({"sessionId": "session-1"}),
                "Page.navigate" => {
                    assert_eq!(req["sessionId"], "session-1");
                    json!({"frameId": "frame-1"})
                }
                _ => json!({}),
            };
            Some(json!({"id": id, "result": result}))
        });

        let stopping = AtomicBool::new(false);
        assert!(cdp.wait_for_first_page(&stopping).unwrap());
        assert_eq!(*diag_calls.lock().unwrap(), 2);

        let (updates, rx) = mpsc::sync_channel(8);
        let mut last_state = Value::Null;
        assert!(cdp.wait_for_initial_state(&stopping, &updates, &mut last_state).unwrap());
        assert_eq!(cdp.targets, vec!["target-1".to_owned()]);
        assert_eq!(cdp.session, "session-1");
        assert_eq!(cdp.tab_ids.get("target-1"), Some(&1));
        assert!(matches!(rx.try_recv(), Ok(Update::State(state)) if state["chromiumId"] == 1));
        #[cfg(target_os = "macos")]
        {
            cdp.command_state = None;
            cdp.context_dirty = true;
            let reply = cdp.command("chrome-state", &json!({})).unwrap();
            assert!(!cdp.context_dirty);
            assert_eq!(cdp.command_state.take(), Some(reply));
        }
        assert!(cdp.command("chromium.navigate", &json!({"url": "https://example.org"})).is_ok());
    }

    #[test]
    fn attach_clears_detached_session_on_failure_and_recovers_in_state() {
        let active_sessions = Arc::new(Mutex::new(BTreeSet::from(["session-1".to_owned()])));
        let targets_live = Arc::new(Mutex::new(vec!["target-a".to_owned(), "target-b".to_owned()]));
        let next_session = Arc::new(Mutex::new(1u64));
        let detached_ids = Arc::new(Mutex::new(Vec::<String>::new()));

        let active_sessions_mock = Arc::clone(&active_sessions);
        let targets_live_mock = Arc::clone(&targets_live);
        let next_session_mock = Arc::clone(&next_session);
        let detached_ids_mock = Arc::clone(&detached_ids);

        let mut cdp = mock_cdp(move |req| {
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            match method {
                "Target.detachFromTarget" => {
                    let sid = req["params"]["sessionId"].as_str().unwrap_or("").to_owned();
                    detached_ids_mock.lock().unwrap().push(sid.clone());
                    if active_sessions_mock.lock().unwrap().remove(&sid) {
                        Some(json!({"id": id, "result": {}}))
                    } else {
                        Some(json!({"id": id, "error": {"code": -32602, "message": "No session with given id"}}))
                    }
                }
                "Target.attachToTarget" => {
                    let target = req["params"]["targetId"].as_str().unwrap_or("");
                    if target == "target-b" {
                        return Some(json!({"id": id, "error": {"code": -32000, "message": "No target with given id found"}}));
                    }
                    let mut n = next_session_mock.lock().unwrap();
                    *n += 1;
                    let sid = format!("session-{}", *n);
                    active_sessions_mock.lock().unwrap().insert(sid.clone());
                    Some(json!({"id": id, "result": {"sessionId": sid}}))
                }
                "Target.getTargets" => {
                    let infos: Vec<Value> = targets_live_mock
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|t| json!({"targetId": t, "type": "page", "title": t, "url": "https://example.com"}))
                        .collect();
                    Some(json!({"id": id, "result": {"targetInfos": infos}}))
                }
                "Graffitty.diagnostics" => {
                    let live = targets_live_mock.lock().unwrap().clone();
                    let tabs: Vec<Value> = live
                        .iter()
                        .enumerate()
                        .map(|(i, t)| json!({"target": t, "selected": i == 0}))
                        .collect();
                    Some(json!({"id": id, "result": {
                        "pageTargets": live,
                        "windows": [{"id": 1, "tabs": tabs}],
                        "pageDetails": {},
                    }}))
                }
                _ => Some(json!({"id": id, "result": {}})),
            }
        });
        cdp.targets = vec!["target-a".into(), "target-b".into()];
        cdp.tab_ids.insert("target-a".into(), 1);
        cdp.tab_ids.insert("target-b".into(), 2);
        cdp.selected = 0;
        cdp.session = "session-1".into();

        // Failing to attach target-b after detaching session-1 must clear the dead session.
        assert!(cdp.command("tab-select", &json!({"chromium_id": 2})).is_err());
        assert!(cdp.session.is_empty());
        assert!(cdp.context_dirty);

        // Next state() tick must recover on surviving target-a without re-detaching session-1.
        targets_live.lock().unwrap().retain(|t| t != "target-b");
        let state = cdp.state().unwrap();
        assert_eq!(state["chromiumId"], 1);
        assert_eq!(cdp.session, "session-2");
        assert_eq!(detached_ids.lock().unwrap().as_slice(), &["session-1"]);

        // An already-closed session returning a CDP detach error must not block re-attaching.
        active_sessions.lock().unwrap().clear();
        assert!(cdp.attach(0).is_ok());
        assert_eq!(cdp.session, "session-3");
    }
}
