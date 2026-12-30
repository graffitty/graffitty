//! Terminal notifications (OSC 9 / 777 / 99): SystemNotifications. Desktop
//! shows them through one `gft --desktop-notification` helper; a phone,
//! which has no helper, drops them.
use super::*;
use graffitty_terminal_core::notification_protocol::{Assembler, Command, Notification, reply};
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, Read, Write},
    process::{Child, ChildStdin, Stdio},
    sync::{Arc, Mutex},
};

/// SystemNotifications.native_supported: the helper is a desktop executable.
const NATIVE: bool = cfg!(not(any(target_os = "android", target_os = "ios")));
/// SystemNotifications.command "?": what the native helper can show.
const CAPABILITIES: &str = "a=focus,report:c=1:o=always,unfocused,invisible:p=title,body,icon,buttons,alive,close,?:s=system,silent,error,warn,warning,info,question:w=1";

#[derive(Default)]
pub struct System {
    /// One OSC 99 assembler per emitting terminal, by (window, session).
    protocols: HashMap<(EntityId, u64), Assembler>,
    /// bind_notification: (window, session, notification id) → focus targets, expiry.
    bindings: HashMap<(EntityId, u64, String), (Vec<String>, Instant)>,
    jobs: Vec<Job>,
    helper: Option<Helper>,
    restarts: Restarts,
    /// SystemNotifications._warned_exits: each helper failure reason warns once.
    warned: WarnedFailures,
    /// Notifications dropped while helper starts were paused; reported once
    /// the next helper starts.
    skipped: u64,
    serial: u64,
}
impl Global for System {}

/// The running helper. Its reader thread reaps the process and reports how it ended.
struct Helper {
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    /// The window told when the helper fails while showing nothing.
    reporter: WeakEntity<Desktop>,
}

/// What the helper's reader thread hands the app.
enum HelperEvent {
    Line(String),
    /// The helper is gone: its program, exit status and last error line.
    Exited(String),
}

/// Why no helper runs for a new notification.
enum StartError {
    /// A failing helper is waiting out its restart pause.
    Paused,
    /// Spawning failed: what failed, and the pause before the next try.
    Failed(String, Duration),
}

/// The first pause after repeated helper failures; it doubles up to the longest.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_LONGEST: Duration = Duration::from_secs(60);
/// How much helper error output is kept for error classification.
const ERROR_TAIL_BYTES: usize = 4096;

/// Crash-loop guard: one failed helper restarts at once; repeated failures
/// with no answer in between pause new helpers, doubling to a minute.
#[derive(Default)]
struct Restarts {
    /// Helper failures since a helper last answered.
    failures: u32,
    retry_at: Option<Instant>,
}

impl Restarts {
    fn may_start(&self, now: Instant) -> bool {
        self.retry_at.is_none_or(|at| now >= at)
    }

    /// A valid answer ends the crash loop.
    fn answered(&mut self) {
        *self = Self::default();
    }

    /// True right after the failure that starts this crash loop's first pause.
    fn pause_began(&self) -> bool {
        self.failures == 2
    }

    /// Records one failure; returns the pause before the next helper.
    fn failed(&mut self, now: Instant) -> Duration {
        self.failures = self.failures.saturating_add(1);
        let wait = match self.failures {
            1 => Duration::ZERO,
            n => RETRY_FIRST.saturating_mul(1 << (n - 2).min(6)).min(RETRY_LONGEST),
        };
        self.retry_at = Some(now + wait);
        wait
    }
}

/// The most helper failure reasons remembered as already warned about.
const WARNED_LIMIT: usize = 32;

/// SystemNotifications._warned_exits: every notification starts a new helper
/// after one fails, so a helper failing the same way would warn once per
/// notification; each distinct reason (program, status, category) warns once.
#[derive(Default)]
struct WarnedFailures(Vec<String>);

impl WarnedFailures {
    /// True the first time `detail` is seen; forgets the oldest past the limit.
    fn first(&mut self, detail: &str) -> bool {
        if self.0.iter().any(|seen| seen == detail) {
            return false;
        }
        if self.0.len() >= WARNED_LIMIT {
            self.0.remove(0);
        }
        self.0.push(detail.to_owned());
        true
    }
}

/// Keeps the last `limit` bytes the helper wrote to its error output.
fn error_tail(mut output: impl Read, limit: usize) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(read) = output.read(&mut chunk) {
        if read == 0 {
            break;
        }
        kept.extend_from_slice(&chunk[..read]);
        if kept.len() > limit {
            kept.drain(..kept.len() - limit);
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// Executable basename only, so warnings never expose local installation paths.
fn program_name(program: &str) -> &str {
    program
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
        .unwrap_or("gft")
}

/// Classify helper stderr into a stable diagnostic token without copying raw
/// stderr into warnings (platform errors can include notification titles,
/// bodies, icon paths, or other user data; matches SystemNotifications._exit_detail).
fn classify_error(error_output: &str) -> &'static str {
    let trimmed = error_output.trim();
    if trimmed.is_empty() {
        return "no-stderr";
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("permission denied") || lower.contains("access is denied") {
        "permission-denied"
    } else if lower.contains("library not loaded")
        || lower.contains("shared libraries")
        || lower.contains("dll was not found")
    {
        "missing-library"
    } else if lower.contains("command not found")
        || lower.contains("not recognized as an internal or external command")
    {
        "executable-unavailable"
    } else if lower.contains("invalid json") || lower.contains("parse error") {
        "invalid-input"
    } else {
        "unclassified"
    }
}

/// One line naming the helper executable, its exit status, and a safe error
/// category without copying raw stderr or filesystem paths into warnings.
fn exit_detail(program: &str, status: Option<String>, error_output: &str) -> String {
    let name = program_name(program);
    let status = status.unwrap_or_else(|| "unknown".to_owned());
    let reason = classify_error(error_output);
    format!("{name} (exit={status}; reason={reason})")
}

/// Waits briefly for a helper whose output ended, then stops it.
fn reap(child: &Mutex<Child>) -> Option<String> {
    for _ in 0..100 {
        match child.lock().ok()?.try_wait() {
            Ok(Some(status)) => return Some(status.to_string()),
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => return None,
        }
    }
    let mut child = child.lock().ok()?;
    let _ = child.kill();
    child.wait().ok().map(|status| format!("{status}, stopped after its output ended"))
}

#[derive(PartialEq, Eq)]
struct NotificationOrigin {
    generation: u64,
    workspace: String,
}

impl NotificationOrigin {
    fn matches(&self, desktop: &Desktop) -> bool {
        self.is_current(desktop.connection_generation, &desktop.workspace)
    }

    fn is_current(&self, generation: u64, workspace: &str) -> bool {
        self.generation == generation && self.workspace == workspace
    }
}

struct Job {
    origin: NotificationOrigin,
    owner: WeakEntity<Desktop>,
    session: u64,
    native_id: String,
    request: Notification,
    focus_targets: Vec<String>,
    closing: bool,
    replacement: Option<Notification>,
    _icon_file: Option<tempfile::TempPath>,
}

/// bind_notification's focus targets: the original sender (when asked), the
/// event's source (unless "this_pane"), then the pane itself; `tN` keys only.
fn focus_targets(session: u64, event: &Value, mode: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    if mode == "original_sender" {
        candidates.push(event["origin"]["source"].as_str().unwrap_or_default().to_owned());
    }
    if mode != "this_pane" {
        candidates.push(event["source"].as_str().unwrap_or_default().to_owned());
    }
    candidates.push(pane_id::address(session));
    let mut targets: Vec<String> = Vec::new();
    for key in candidates {
        if key.starts_with('t') && pane_id::parse(&key).is_some_and(|id| id > 0) && !targets.contains(&key) {
            targets.push(key);
        }
    }
    targets
}

/// SystemNotifications.notify: OSC 9 / 777 as one finished notification.
fn plain(title: &str, body: &str) -> Option<Notification> {
    let clean = |s: &str| -> String {
        s.chars().take(16384).filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).collect()
    };
    let mut n = Notification { title: clean(if title.is_empty() { "Graffitty" } else { title }), body: clean(body), ..Default::default() };
    if n.title.is_empty() {
        n.title = std::mem::take(&mut n.body);
    }
    (!n.title.is_empty()).then_some(n)
}

/// The image type of icon bytes the helper can load.
fn icon_suffix(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        Some("png")
    } else if bytes.starts_with(&[255, 216, 255]) {
        Some("jpg")
    } else if bytes.starts_with(b"GIF") {
        Some("gif")
    } else {
        None
    }
}

/// Rasterizes an SVG document to PNG bytes via `resvg` + `image`.
fn render_svg_png(source: &str) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_str(source, &Default::default()).ok()?;
    let view = tree.size();
    let w = (view.width().round() as u32).clamp(1, 512);
    let h = (view.height().round() as u32).clamp(1, 512);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    let transform = resvg::tiny_skia::Transform::from_scale(
        w as f32 / view.width(),
        h as f32 / view.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut rgba = image::RgbaImage::new(w, h);
    for (out, p) in rgba.pixels_mut().zip(pixmap.pixels()) {
        let p = p.demultiply();
        out.0 = [p.red(), p.green(), p.blue(), p.alpha()];
    }
    let mut png = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut png);
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
fn resolve_freedesktop_icon(name: &str) -> Option<Vec<u8>> {
    let theme_name = match name {
        "error" => "dialog-error",
        "warn" | "warning" => "dialog-warning",
        "info" => "dialog-information",
        "question" => "dialog-question",
        "help" => "help-browser",
        "file-manager" => "system-file-manager",
        "system-monitor" => "utilities-system-monitor",
        "text-editor" => "accessories-text-editor",
        other => other,
    };
    let mut roots = Vec::new();
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        roots.push(PathBuf::from(home).join(".local/share/icons"));
    }
    roots.push(PathBuf::from("/usr/share/icons"));
    roots.push(PathBuf::from("/usr/local/share/icons"));
    for root in roots {
        for theme in ["hicolor", "Adwaita", "gnome"] {
            for size in ["256x256", "128x128", "64x64", "48x48", "scalable"] {
                for group in ["apps", "status", "devices", "mimetypes", "actions"] {
                    for suffix in ["png", "svg"] {
                        let path = root.join(format!("{theme}/{size}/{group}/{theme_name}.{suffix}"));
                        let Ok(meta) = std::fs::metadata(&path) else { continue };
                        if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
                            continue;
                        }
                        let Ok(bytes) = std::fs::read(&path) else { continue };
                        if suffix == "png" {
                            return Some(bytes);
                        }
                        if let Ok(source) = std::str::from_utf8(&bytes)
                            && let Some(png) = render_svg_png(source)
                        {
                            return Some(png);
                        }
                    }
                }
            }
        }
    }
    None
}

/// NotificationIcons built-in fallback SVGs for universal icon names.
fn builtin_icon_svg(name: &str) -> Option<String> {
    let path = match name {
        "error" => r#"<path d="m80 80 96 96m0-96-96 96"/>"#,
        "warn" | "warning" => r#"<path d="M128 56 216 204H40Z M128 104v44m0 24v4"/>"#,
        "info" => r#"<path d="M128 112v68m0-104v4"/>"#,
        "question" => r#"<path d="M92 96c0-48 88-48 76 0-4 20-40 20-40 52m0 24v4"/>"#,
        "help" => r#"<circle cx="128" cy="128" r="64"/><circle cx="128" cy="128" r="28"/><path d="m84 84 24 24m40 40 24 24m0-88-24 24m-40 40-24 24"/>"#,
        "file-manager" => r#"<path d="M48 88h64l20 20h76v84H48Z"/>"#,
        "system-monitor" => r#"<path d="M44 64h168v116H44Z m64 140h40m-20-24v24 M60 132h24l16-36 24 60 20-40h48"/>"#,
        "text-editor" => r#"<path d="M72 48h112v160H72Z m24 40h64m-64 32h64m-64 32h48"/>"#,
        _ => return None,
    };
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256"><rect x="8" y="8" width="240" height="240" rx="48" fill="#254c75"/><g fill="none" stroke="#ffffff" stroke-width="12" stroke-linecap="round" stroke-linejoin="round">{path}</g></svg>"##
    ))
}

/// NotificationIcons.resolve: resolve named/theme icons before transmitted
/// icon bytes; universal names always have a built-in SVG fallback.
fn resolve_icon(names: &[String], app_name: &str, fallback: &[u8]) -> Vec<u8> {
    let mut candidates: Vec<&str> = names.iter().map(String::as_str).collect();
    if candidates.is_empty() && !app_name.is_empty() {
        candidates.push(app_name);
    }
    for name in candidates {
        if name.is_empty() || name.contains('/') || name.contains('\\') || matches!(name, "." | "..") {
            continue;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
        if let Some(bytes) = resolve_freedesktop_icon(name) {
            return bytes;
        }
        if let Some(svg) = builtin_icon_svg(name)
            && let Some(png) = render_svg_png(&svg)
        {
            return png;
        }
    }
    fallback.to_vec()
}

impl Drop for System {
    fn drop(&mut self) {
        if let Some(helper) = self.helper.take() {
            drop(helper.stdin);
            if let Ok(mut child) = helper.child.lock() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl System {
    /// SystemNotifications._process: erase OSC 99 assemblers and close pending
    /// jobs for panes no longer open in `window`.
    pub fn prune_closed_panes(&mut self, window: EntityId, live_ids: &HashSet<u64>) {
        self.protocols
            .retain(|&(owner, session), _| owner != window || live_ids.contains(&session));
        self.bindings
            .retain(|&(owner, session, _), _| owner != window || live_ids.contains(&session));
        for index in 0..self.jobs.len() {
            let job = &self.jobs[index];
            if job.owner.entity_id() == window && !live_ids.contains(&job.session) {
                self.jobs[index].replacement = None;
                self.close(index);
            }
        }
    }

    fn send(&mut self, message: &Value) {
        let Some(Helper { stdin, .. }) = &mut self.helper else { return };
        if writeln!(stdin, "{message}").and_then(|_| stdin.flush()).is_err() {
            // The reader reports the exit and ends the jobs.
        }
    }

    fn close(&mut self, index: usize) {
        if self.jobs[index].closing {
            return;
        }
        self.jobs[index].closing = true;
        let id = self.jobs[index].native_id.clone();
        self.send(&json!({"close": id}));
    }

    /// One helper shows every notification; a reader thread hands each
    /// outcome line to the app, then how the helper exited. Returns the
    /// notifications dropped during a pause when this starts a new helper.
    fn start_helper(&mut self, reporter: WeakEntity<Desktop>, now: Instant, cx: &App) -> Result<u64, StartError> {
        if self.helper.is_some() {
            return Ok(0);
        }
        if !self.restarts.may_start(now) {
            return Err(StartError::Paused);
        }
        let mut failed = |error: String| StartError::Failed(error, self.restarts.failed(now));
        let binary = crate::cli_binary().map_err(|err| failed(err.to_string()))?;
        let program = program_name(&binary.display().to_string()).to_owned();
        let mut child = graffitty_platform::spawn::quiet_command(&binary)
            .arg("--desktop-notification")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| failed(format!("{program}: {}", err.kind())))?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed(format!("{program}: no pipes")));
        };
        let child = Arc::new(Mutex::new(child));
        let errors = std::thread::spawn(move || error_tail(stderr, ERROR_TAIL_BYTES));
        let (tx, rx) = async_channel::unbounded::<HelperEvent>();
        let waiter = child.clone();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send_blocking(HelperEvent::Line(line)).is_err() {
                    break;
                }
            }
            let status = reap(&waiter);
            let error_output = errors.join().unwrap_or_default();
            let _ = tx.send_blocking(HelperEvent::Exited(exit_detail(&program, status, &error_output)));
        });
        cx.spawn(async move |cx| {
            let mut detail = None;
            while let Ok(event) = rx.recv().await {
                match event {
                    HelperEvent::Line(line) => {
                        if let Ok(outcome) = serde_json::from_str::<Value>(&line) {
                            cx.update(|cx| Self::outcome(outcome, cx));
                        }
                    }
                    HelperEvent::Exited(exit) => {
                        detail = Some(exit);
                        break;
                    }
                }
            }
            let detail = detail.unwrap_or_else(|| "exit status unknown".to_owned());
            cx.update(|cx| Self::helper_exited(detail, cx));
        })
        .detach();
        self.helper = Some(Helper { child, stdin, reporter });
        Ok(std::mem::take(&mut self.skipped))
    }

    /// _receive: ends the notification the helper reported on.
    fn outcome(mut outcome: Value, cx: &mut App) {
        let system = cx.default_global::<Self>();
        let Some(native_id) = outcome.as_object_mut().and_then(|o| o.remove("native_id")) else { return };
        system.restarts.answered();
        let Some(index) = system.jobs.iter().position(|job| Value::from(job.native_id.as_str()) == native_id) else { return };
        let job = system.jobs.remove(index);
        Self::finished(job, outcome, cx);
    }

    /// Call after `restarts.failed`: warns the first time a reason is seen,
    /// and once more when a crash loop starts pausing new helpers, so the
    /// pause is always reported. Later failures stay quiet; the notifications
    /// dropped meanwhile are counted when the next helper starts.
    fn should_warn(&mut self, reason: &str) -> bool {
        let new = self.warned.first(reason);
        new || self.restarts.pause_began()
    }

    /// _helper_exited: the first exit for each reason warns; each notification it
    /// held still ends with its close report or shows its replacement, and
    /// the next one starts a new helper unless the crash-loop guard pauses it.
    fn helper_exited(detail: String, cx: &mut App) {
        let system = cx.default_global::<Self>();
        let Some(helper) = system.helper.take() else { return };
        let wait = system.restarts.failed(Instant::now());
        let warn = system.should_warn(&format!("exit: {detail}"));
        let jobs = std::mem::take(&mut system.jobs);
        let reporter = jobs.iter().find_map(|job| job.owner.upgrade()).or_else(|| helper.reporter.upgrade());
        drop(helper);
        if warn && let Some(owner) = reporter {
            owner.update(cx, |ui, cx| {
                let ended = ui.label("Native notification helper exited without a valid response: %s").replacen("%s", &detail, 1);
                let message = ui.with_pause(ended, wait);
                ui.messages.warn(format!("System notification: {message}"));
                cx.notify();
            });
        }
        for job in jobs {
            Self::finished(job, json!({"clicked": false}), cx);
        }
    }

    /// _finished: reports how a notification ended, or shows its replacement.
    fn finished(mut job: Job, response: Value, cx: &mut App) {
        let Some(owner) = job.owner.upgrade() else { return };
        // A native click can arrive after this window has switched servers.
        if !job.origin.matches(owner.read(cx)) {
            return;
        }
        if let Some(next) = job.replacement.take() {
            owner.update(cx, |ui, cx| ui.show_system(job.session, next, cx));
            return;
        }
        if let Some(error) = response["error"].as_str() {
            owner.update(cx, |ui, cx| {
                ui.messages.warn(format!("System notification: {error}"));
                cx.notify();
            });
        }
        let request = &job.request;
        if response["clicked"] == true && !job.closing {
            if request.focus {
                focus(&owner, &job.focus_targets, cx);
            }
            if request.report {
                let button = response["button"].as_u64().unwrap_or(0);
                let payload = if button > 0 { button.to_string() } else { String::new() };
                owner.update(cx, |ui, _| ui.terminal_reply(job.session, &reply(&request.id, "", &payload)));
            }
        }
        if request.close_report {
            owner.update(cx, |ui, _| ui.terminal_reply(job.session, &reply(&request.id, "close", "")));
        }
    }
}

/// Orders windows eligible to focus a notification emitted by `owner`:
/// `owner` first, then peers on the same server and workspace (e.g. Multi-Monitor
/// siblings), never unrelated windows on another server or workspace.
fn focus_candidates<T: Copy + PartialEq>(
    owner: T,
    descriptor: &std::path::Path,
    workspace: &str,
    windows: impl IntoIterator<Item = (T, PathBuf, String)>,
) -> Vec<T> {
    let mut same_owner = Vec::new();
    let mut peers = Vec::new();
    for (window, win_descriptor, win_workspace) in windows {
        if window == owner {
            same_owner.push(window);
        } else if win_descriptor == descriptor && !workspace.is_empty() && win_workspace == workspace {
            peers.push(window);
        }
    }
    same_owner.extend(peers);
    same_owner
}

fn presents_target(tab: u64, visible: &[u64], switching: bool) -> bool {
    !switching && visible.contains(&tab)
}

/// _focus_notification: the first target pane shown in the notifying window
/// (or a peer window on the same server and workspace) gets focus.
fn focus(owner: &Entity<Desktop>, targets: &[String], cx: &mut App) {
    if owner.read(cx).background_server {
        crate::background_servers::present(owner.clone(), |_, _, _| Ok(()), cx);
    }
    let (owner_window, descriptor, workspace) = {
        let ui = owner.read(cx);
        (
            ui.host_window.downcast::<Desktop>(),
            ui.connection.descriptor.clone(),
            ui.workspace.clone(),
        )
    };
    let Some(owner_window) = owner_window else { return };
    let windows = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Desktop>())
        .filter_map(|handle| {
            let ui = handle.read(cx).ok()?;
            Some((handle, ui.connection.descriptor.clone(), ui.workspace.clone()))
        })
        .collect::<Vec<_>>();
    let candidates = focus_candidates(owner_window, &descriptor, &workspace, windows);
    for target in targets {
        for &handle in &candidates {
            let shown = handle
                .update(cx, |ui, window, cx| {
                    let id = pane_id::parse(target)?;
                    let tab = ui.tab_of(target)?;
                    if !presents_target(tab, &ui.visible_tabs(), ui.monitor.as_ref().is_some_and(|m| m.switching())) {
                        return None;
                    }
                    ui.reveal(id).ok()?;
                    if ui.tab != Some(tab) || ui.pane != Some(id) {
                        return None;
                    }
                    // Asking for the fit already shown would switch back from it.
                    let fit = crate::framing::FrameMode::Pane(id);
                    if ui.framing != fit || ui.navigation != Default::default() {
                        ui.fit_view(fit).ok()?;
                        ui.fit_requested = true;
                    }
                    window.activate_window();
                    cx.notify();
                    Some(())
                })
                .ok()
                .flatten();
            if shown.is_some() {
                return;
            }
        }
    }
}

impl Desktop {
    pub(crate) fn discard_native_notifications(&self, cx: &mut Context<Self>) {
        if cx.has_global::<System>() {
            let window = cx.entity_id();
            cx.global_mut::<System>().prune_closed_panes(window, &HashSet::new());
        }
    }

    /// Drops OSC 99 state and closes pending notifications for panes no longer
    /// open in this window (SystemNotifications._process).
    pub fn prune_closed_notifications(&self, cx: &mut Context<Self>) {
        if !cx.has_global::<System>() {
            return;
        }
        let window = cx.entity_id();
        let live: HashSet<u64> = self.metadata.keys().copied().collect();
        cx.global_mut::<System>().prune_closed_panes(window, &live);
    }

    /// RemoteClient._remote_notification: upload progress, or a terminal's
    /// desktop notification (OSC 9 / 777 / 99, or a graph binding for one).
    pub fn notification_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        if v.get("upload").is_some() {
            return self.upload_notice(v, cx);
        }
        let Some(id) = v["session"].as_u64().filter(|id| self.metadata.contains_key(id)) else { return };
        let window = cx.entity_id();
        let system = cx.default_global::<System>();
        if let Some(binding) = v.get("binding") {
            let notification = binding["notification_id"].as_str().map_or_else(|| binding["notification_id"].to_string(), str::to_owned);
            let mode = binding["focus_target"].as_str().unwrap_or("original");
            let targets = focus_targets(id, &binding["event"], mode);
            let now = Instant::now();
            system.bindings.retain(|_, (_, expires)| *expires > now);
            if system.bindings.len() >= 256 {
                let oldest = system.bindings.iter().min_by_key(|(_, (_, e))| *e).map(|(k, _)| k.clone());
                oldest.map(|k| system.bindings.remove(&k));
            }
            system.bindings.insert((window, id, notification), (targets, now + Duration::from_secs(30)));
        } else if let Some(packet) = v["packet"].as_str() {
            let command = system.protocols.entry((window, id)).or_default().receive(packet);
            match command {
                Some(Command::Query(key)) => {
                    // macOS has no urgency levels.
                    let capabilities = if !NATIVE { String::new() } else if cfg!(target_os = "macos") { CAPABILITIES.into() } else { format!("{CAPABILITIES}:u=0,1,2") };
                    self.terminal_reply(id, &reply(&key, "?", &capabilities));
                }
                Some(Command::Alive(key)) => {
                    let me = cx.entity_id();
                    let alive: Vec<_> = cx.default_global::<System>().jobs.iter()
                        .filter(|j| j.owner.entity_id() == me && j.session == id && j.origin.matches(self) && !j.request.id.is_empty() && !j.closing)
                        .map(|j| j.request.id.clone())
                        .collect();
                    self.terminal_reply(id, &reply(&key, "alive", &alive.join(",")));
                }
                Some(Command::Close(key)) => {
                    if key.is_empty() {
                        return;
                    }
                    let me = cx.entity_id();
                    let system = cx.default_global::<System>();
                    for index in 0..system.jobs.len() {
                        let job = &mut system.jobs[index];
                        if job.owner.entity_id() == me && job.session == id && job.origin.matches(self) && job.request.id == key {
                            job.replacement = None;
                            system.close(index);
                        }
                    }
                }
                Some(Command::Show(n)) => {
                    let focused = self.looked_at(cx);
                    let visible = focused && self.tab_of(&pane_id::address(id)) == self.tab;
                    let focused = focused && self.pane == Some(id);
                    if (n.occasion == "unfocused" && focused) || (n.occasion == "invisible" && visible) {
                        return;
                    }
                    self.show_system(id, n, cx);
                }
                None => {}
            }
        } else if let Some(n) = plain(v["title"].as_str().unwrap_or("Graffitty"), v["body"].as_str().unwrap_or_default()) {
            self.show_system(id, n, cx);
        }
    }

    /// A helper failure report, telling how long new notifications wait.
    fn with_pause(&self, message: String, wait: Duration) -> String {
        if wait.is_zero() {
            return message;
        }
        let seconds = wait.as_secs_f32().ceil().to_string();
        let pause = self.label("New system notifications are paused for %d s.").replacen("%d", &seconds, 1);
        format!("{message}. {pause}")
    }

    /// Writes an OSC 99 reply to the terminal's program.
    fn terminal_reply(&mut self, id: u64, bytes: &[u8]) {
        if let Err(err) = self.send_pane_input(id, bytes) {
            self.messages.record(err.to_string());
        }
    }

    /// SystemNotifications._show: natively, replacing a showing one with
    /// the same identifier.
    fn show_system(&mut self, id: u64, request: Notification, cx: &mut Context<Self>) {
        let window = cx.entity_id();
        let owner = cx.weak_entity();
        let system = cx.default_global::<System>();
        let focus_targets = system
            .bindings
            .remove(&(window, id, request.id.clone()))
            .filter(|(_, expires)| *expires > Instant::now())
            .map_or_else(|| vec![pane_id::address(id)], |(targets, _)| targets);
        // SystemNotifications._show: a phone has no native adapter, so the
        // notification is dropped; only a requested close report answers.
        if !NATIVE {
            if request.close_report {
                self.terminal_reply(id, &reply(&request.id, "close", ""));
            }
            return;
        }
        if !request.id.is_empty()
            && let Some(index) = system.jobs.iter().position(|j| j.owner.entity_id() == window && j.session == id && j.origin.matches(self) && j.request.id == request.id)
        {
            system.jobs[index].replacement = Some(request);
            system.close(index);
            return;
        }
        match cx.update_global::<System, _>(|system, cx| system.start_helper(owner.clone(), Instant::now(), cx)) {
            Ok(0) => {}
            Ok(skipped) => {
                let note = self.label("%d system notifications were not shown while the native helper was paused");
                self.messages.warn(format!("System notification: {}", note.replacen("%d", &skipped.to_string(), 1)));
                cx.notify();
            }
            // Already reported when the pause began; the program still gets its close report.
            Err(StartError::Paused) => {
                cx.default_global::<System>().skipped += 1;
                if request.close_report {
                    self.terminal_reply(id, &reply(&request.id, "close", ""));
                }
                return;
            }
            Err(StartError::Failed(error, wait)) => {
                if !cx.default_global::<System>().should_warn(&format!("start: {error}")) {
                    if request.close_report {
                        self.terminal_reply(id, &reply(&request.id, "close", ""));
                    }
                    return;
                }
                let failed = self.label("Could not start the native notification helper: %s").replacen("%s", &error, 1);
                let message = self.with_pause(failed, wait);
                self.messages.warn(format!("System notification: {message}"));
                cx.notify();
                if request.close_report {
                    self.terminal_reply(id, &reply(&request.id, "close", ""));
                }
                return;
            }
        }
        let system = cx.default_global::<System>();
        system.serial += 1;
        let native_id = format!("graffitty-{}-{}", std::process::id(), system.serial);
        let icon_bytes = resolve_icon(&request.icon_names, &request.app_name, &request.icon);
        let icon_path = icon_suffix(&icon_bytes).and_then(|suffix| {
            let mut file = tempfile::Builder::new().prefix("graffitty-icon-").suffix(&format!(".{suffix}")).tempfile().ok()?;
            file.write_all(&icon_bytes).ok()?;
            Some(file.into_temp_path())
        });
        let mut wire = serde_json::to_value(&request).unwrap_or_default();
        wire["native_id"] = json!(native_id);
        wire["icon_path"] = json!(icon_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
        system.jobs.push(Job {
            origin: NotificationOrigin {
                generation: self.connection_generation,
                workspace: self.workspace.clone(),
            },
            owner,
            session: id,
            native_id,
            request,
            focus_targets,
            closing: false,
            replacement: None,
            _icon_file: icon_path,
        });
        system.send(&json!({"show": wire}));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn late_notification_reply_requires_the_original_connection_and_workspace() {
        let origin = super::NotificationOrigin { generation: 1, workspace: "$1".into() };
        assert!(origin.is_current(1, "$1"));
        assert!(!origin.is_current(2, "$1"));
        assert!(!origin.is_current(1, "$2"));
    }

    use serde_json::json;

    #[test]
    fn bindings_focus_the_sender_then_the_pane() {
        let event = json!({"source": "t7", "origin": {"source": "t3"}});
        assert_eq!(super::focus_targets(5, &event, "original_sender"), ["t3", "t7", "t5"]);
        assert_eq!(super::focus_targets(5, &event, "original"), ["t7", "t5"]);
        assert_eq!(super::focus_targets(5, &event, "this_pane"), ["t5"]);
        assert_eq!(super::focus_targets(7, &json!({"source": "c2"}), "original"), ["t7"]);
    }

    #[test]
    fn osc_9_and_777_become_one_notification() {
        let n = super::plain("", "hello\u{7}\nworld").unwrap();
        assert_eq!((n.title.as_str(), n.body.as_str()), ("Graffitty", "hello\nworld"));
        assert!(super::plain("", "").is_some(), "an empty title shows the app name");
        assert_eq!(super::icon_suffix(b"GIF89a"), Some("gif"));
        assert_eq!(super::icon_suffix(b"text"), None);
    }

    #[test]
    fn a_repeated_helper_failure_reason_warns_once() {
        use super::{WARNED_LIMIT, WarnedFailures};
        let mut warned = WarnedFailures::default();
        assert!(warned.first("exit=1; reason=platform"));
        assert!(!warned.first("exit=1; reason=platform"), "the same failure does not warn again");
        assert!(warned.first("exit=2; reason=platform"), "a different failure still warns");
        for n in 0..WARNED_LIMIT {
            warned.first(&format!("exit={n}; reason=other"));
        }
        assert!(warned.first("exit=1; reason=platform"), "the oldest reason is forgotten past the limit");
    }

    #[test]
    fn a_crash_loop_reports_its_pause_once_even_for_a_known_reason() {
        use std::time::Instant;
        let now = Instant::now();
        let mut system = super::System::default();
        let mut warns = Vec::new();
        for _ in 0..6 {
            let wait = system.restarts.failed(now);
            warns.push((system.should_warn("exit: same"), wait.as_secs()));
        }
        assert_eq!(warns, [(true, 0), (true, 1), (false, 2), (false, 4), (false, 8), (false, 16)]);
        system.restarts.answered();
        let mut warns = Vec::new();
        for _ in 0..3 {
            let wait = system.restarts.failed(now);
            warns.push((system.should_warn("exit: same"), wait.as_secs()));
            system.restarts.answered();
        }
        assert_eq!(warns, [(false, 0); 3], "a helper that answers and then exits does not repeat its warning");
        system.restarts.failed(now);
        assert!(system.should_warn("start: other"), "a new reason still warns");
        assert!(system.restarts.failed(now) > std::time::Duration::ZERO);
        assert!(system.should_warn("start: other"), "its pause is reported");
    }

    #[test]
    fn one_failure_restarts_at_once_and_a_crash_loop_backs_off_to_a_minute() {
        use super::{RETRY_LONGEST, Restarts};
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut restarts = Restarts::default();
        assert!(restarts.may_start(now));
        assert_eq!(restarts.failed(now), Duration::ZERO, "one crash restarts for its replacements");
        assert!(restarts.may_start(now));
        let waits: Vec<u64> = (0..9).map(|_| restarts.failed(now).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert!(!restarts.may_start(now + Duration::from_secs(59)), "paused helpers stay down");
        assert!(restarts.may_start(now + RETRY_LONGEST));
        restarts.answered();
        assert!(restarts.may_start(now));
        assert_eq!(restarts.failed(now), Duration::ZERO, "an answer ends the crash loop");
    }

    #[test]
    fn a_failure_classifies_stderr_without_leaking_paths_or_raw_output() {
        let sensitive = "failed to display notification 'Secret OTP 123456' /Users/alice/icon.png\n";
        let detail = super::exit_detail("/Users/alice/Applications/Graffitty.app/Contents/MacOS/gft", Some("exit status: 1".into()), sensitive);
        assert_eq!(detail, "gft (exit=exit status: 1; reason=unclassified)");
        assert!(!detail.contains("Secret OTP") && !detail.contains("/Users/alice"));
        assert_eq!(
            super::exit_detail(r"C:\Program Files\Graffitty\tools\gft.exe", None, " \n"),
            "gft.exe (exit=unknown; reason=no-stderr)"
        );
        assert_eq!(
            super::exit_detail("/bin/gft", Some("126".into()), "os error: Permission denied for /tmp/icon.png"),
            "gft (exit=126; reason=permission-denied)"
        );
        assert_eq!(
            super::exit_detail("/bin/gft", Some("127".into()), "dyld: Library not loaded: @rpath/libfoo.dylib"),
            "gft (exit=127; reason=missing-library)"
        );
        assert_eq!(
            super::exit_detail("/bin/gft", Some("127".into()), "sh: gft: command not found"),
            "gft (exit=127; reason=executable-unavailable)"
        );
        assert_eq!(
            super::exit_detail("/bin/gft", Some("2".into()), "invalid JSON payload: {\"body\":\"private\"}"),
            "gft (exit=2; reason=invalid-input)"
        );
    }

    #[test]
    fn error_output_keeps_only_its_tail() {
        let output = format!("{}last line", "a".repeat(10_000));
        let tail = super::error_tail(output.as_bytes(), 16);
        assert_eq!(tail, "aaaaaaalast line");
        assert_eq!(super::error_tail(&b""[..], 16), "");
    }

    #[test]
    fn named_icons_render_builtin_fallback_png_and_reject_paths() {
        let png = super::resolve_icon(&["error".into()], "", b"");
        assert_eq!(super::icon_suffix(&png), Some("png"));
        // Falls back to app_name when icon_names is empty.
        let warn = super::resolve_icon(&[], "warning", b"");
        assert_eq!(super::icon_suffix(&warn), Some("png"));
        // Rejects path traversal and falls back to transmitted bytes.
        let fallback = super::resolve_icon(&["../error".into(), "a/b".into()], "", b"GIF89a");
        assert_eq!(fallback, b"GIF89a");
    }

    #[test]
    fn notification_focus_skips_replicas_and_switching_peers() {
        assert!(!super::presents_target(2, &[1, 3], false));
        assert!(!super::presents_target(2, &[2, 4], true));
        assert!(super::presents_target(2, &[2, 4], false));
    }

    #[test]
    fn notification_focus_prefers_owner_and_excludes_other_servers_or_workspaces() {
        use std::path::PathBuf;
        let local = PathBuf::from("/tmp/local/server.json");
        let remote = PathBuf::from("/tmp/remote/server.json");
        let windows = vec![
            (1_u64, local.clone(), "$1".to_owned()),
            (2_u64, remote.clone(), "$1".to_owned()),
            (3_u64, remote.clone(), "$2".to_owned()),
            (4_u64, remote.clone(), "$1".to_owned()),
        ];
        // Notification from remote window 4 focuses owner 4 first, then same-server/workspace peer 2,
        // never local window 1 (colliding pane IDs) or remote window 3 (different workspace).
        assert_eq!(
            super::focus_candidates(4, &remote, "$1", windows.clone()),
            vec![4, 2]
        );
        // Empty workspace restricts focus strictly to the owner window.
        assert_eq!(super::focus_candidates(4, &remote, "", windows), vec![4]);
    }

    #[test]
    fn prune_closed_panes_drops_closed_pane_protocols_and_bindings_for_that_window_only() {
        use graffitty_terminal_core::notification_protocol::{Assembler, Command};
        use std::collections::HashSet;
        use std::time::{Duration, Instant};

        let win_a = gpui::EntityId::from(10);
        let win_b = gpui::EntityId::from(11);
        let mut system = super::System::default();
        let expires = Instant::now() + Duration::from_secs(30);

        let mut assembler = Assembler::default();
        match assembler.receive("i=done;Ready") {
            Some(Command::Show(n)) => {
                assert_eq!(n.id, "done");
                assert_eq!(n.title, "Ready");
            }
            other => panic!("expected Command::Show from OSC 99 packet, got {other:?}"),
        }
        system.protocols.insert((win_a, 7), assembler);
        system.protocols.insert((win_a, 99), Assembler::default());
        system.protocols.insert((win_b, 99), Assembler::default());

        let targets = super::focus_targets(7, &json!({}), "this_pane");
        assert_eq!(targets, ["t7"]);
        system.bindings.insert((win_a, 7, "done".into()), (targets.clone(), expires));
        system.bindings.insert((win_a, 99, "done".into()), (vec!["t99".into()], expires));
        system.bindings.insert((win_b, 99, "done".into()), (vec!["t99".into()], expires));

        let live = HashSet::from([7_u64]);
        system.prune_closed_panes(win_a, &live);

        assert!(system.protocols.contains_key(&(win_a, 7)));
        assert!(!system.protocols.contains_key(&(win_a, 99)), "closed pane assembler must be pruned");
        assert!(system.protocols.contains_key(&(win_b, 99)), "other window's assembler must stay");
        assert!(system.bindings.contains_key(&(win_a, 7, "done".into())));
        assert!(!system.bindings.contains_key(&(win_a, 99, "done".into())), "closed pane binding must be pruned");
        assert!(system.bindings.contains_key(&(win_b, 99, "done".into())), "other window's binding must stay");

        let plain = super::plain("Codex", "Task completed").expect("message-bearing notification");
        assert_eq!((plain.title.as_str(), plain.body.as_str()), ("Codex", "Task completed"));
    }
}
