//! Gets a window open when a graphics driver fails.
//!
//! A driver that has not drawn here yet is watched by a second process of
//! this app. If the app dies or hangs first, the watcher starts it again with
//! the next renderer. When none works, it says so and offers Retry.
//! `graffitty_client_config::graphics_startup` decides what comes next.
use graffitty_client_config::graphics_startup::{Cause, Renderer, Startup};
use graffitty_client_core::localization;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// This process's first argument when it is the watcher.
const WATCH: &str = "--watch-graphics";
/// A driver that opens no window for this long is stuck.
const LIMIT: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(100);

static STARTUP: Mutex<Option<Startup>> = Mutex::new(None);
static WATCHER: Mutex<Option<ChildStdin>> = Mutex::new(None);
static SOFTWARE: AtomicBool = AtomicBool::new(false);

/// This computer draws with the CPU, as far as this app knows.
pub(crate) fn software() -> bool {
    SOFTWARE.load(Ordering::Relaxed)
}

fn chain() -> &'static [Renderer] {
    Renderer::chain(std::env::consts::OS)
}

fn file() -> Option<PathBuf> {
    Some(crate::commands::state_directory()?.join("graphics.json"))
}

fn load() -> Startup {
    let fingerprint = std::iter::once(env!("GRAFFITTY_VERSION").to_owned()).chain(drivers()).collect::<Vec<_>>().join("\n");
    file().map_or_else(|| Startup::new(&fingerprint, chain()), |path| Startup::load(&path, &fingerprint, chain()))
}

fn save(startup: &Startup) {
    if let Some(Err(error)) = file().map(|path| startup.save(&path)) {
        eprintln!("Cannot save the graphics state: {error}");
    }
}

/// The graphics cards and their drivers: another line, another try.
#[cfg(all(windows, feature = "windows-wgpu"))]
fn drivers() -> Vec<String> {
    gpui_windows::graphics_drivers()
}

#[cfg(target_os = "linux")]
fn drivers() -> Vec<String> {
    let mut lines: Vec<String> = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|card| std::fs::read_to_string(card.path().join("device/uevent")).ok())
        .chain(["/proc/driver/nvidia/version", "/proc/sys/kernel/osrelease"].iter().filter_map(|path| std::fs::read_to_string(path).ok()))
        // Installing Mesa or another driver rewrites it.
        .chain(std::fs::metadata("/etc/ld.so.cache").and_then(|m| m.modified()).ok().map(|time| format!("{time:?}")))
        .collect();
    lines.sort();
    lines
}

#[cfg(not(any(all(windows, feature = "windows-wgpu"), target_os = "linux")))]
fn drivers() -> Vec<String> {
    vec![]
}

/// Runs the watcher when this process is one. Returns in the app itself.
pub(crate) fn enter() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(WATCH) {
        return;
    }
    let app = args.next().and_then(|pid| pid.parse().ok());
    let args: Vec<_> = args.collect();
    if let Some(app) = app {
        watch(app, &args);
    }
    crate::app_log::exit(0)
}

/// Picks the renderer that last worked. Before GPUI starts.
pub(crate) fn choose() {
    let startup = load();
    SOFTWARE.store(startup.software || startup.renderer() == Renderer::Software, Ordering::Relaxed);
    #[cfg(not(target_os = "macos"))]
    gpui_wgpu::choose_renderer(match startup.renderer() {
        Renderer::Vulkan => gpui_wgpu::RendererChoice::Vulkan,
        Renderer::Opengl => gpui_wgpu::RendererChoice::Gl,
        Renderer::Software => gpui_wgpu::RendererChoice::Software,
        Renderer::Direct3d | Renderer::Metal => gpui_wgpu::RendererChoice::Default,
    });
    *STARTUP.lock().unwrap() = Some(startup);
}

/// Before the first window opens. Hold the result until it has opened.
pub(crate) fn opening(args: &[String]) -> impl Sized + use<> {
    let mut startup = STARTUP.lock().unwrap();
    let Some(startup) = startup.as_mut() else { return SoftwareGl(false) };
    let watched = startup.begin();
    save(startup);
    if watched {
        start_watcher(args);
    }
    fail_for_tests(startup.renderer());
    SoftwareGl::new(startup.renderer() == Renderer::Software)
}

/// Makes Mesa draw with the CPU, for this process only: programs started
/// later, such as shells, must not inherit it.
struct SoftwareGl(bool);

const SOFTWARE_GL: &str = "LIBGL_ALWAYS_SOFTWARE";

impl SoftwareGl {
    fn new(wanted: bool) -> Self {
        let wanted = wanted && cfg!(target_os = "linux") && std::env::var_os(SOFTWARE_GL).is_none();
        if wanted {
            // SAFETY: only this thread changes the environment, and glibc
            // keeps the old block for a thread that is reading it.
            unsafe { std::env::set_var(SOFTWARE_GL, "1") };
        }
        Self(wanted)
    }
}

impl Drop for SoftwareGl {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: as above.
            unsafe { std::env::remove_var(SOFTWARE_GL) };
        }
    }
}

/// `GRAFFITTY_E2E_GRAPHICS_CRASH=vulkan,opengl`: those drivers crash the app.
fn fail_for_tests(renderer: Renderer) {
    if cfg!(feature = "e2e")
        && let Ok(broken) = std::env::var("GRAFFITTY_E2E_GRAPHICS_CRASH")
        && let Ok(serde_json::Value::String(name)) = serde_json::to_value(renderer)
        && broken.split(',').any(|broken| broken == name)
    {
        std::process::abort();
    }
}

/// macOS has one renderer, so nothing to move on to.
fn start_watcher(args: &[String]) {
    if cfg!(target_os = "macos") || WATCHER.lock().unwrap().is_some() {
        return;
    }
    let Ok(app) = std::env::current_exe() else { return };
    let watcher = Command::new(app)
        .args([WATCH.to_owned(), std::process::id().to_string()])
        .args(args)
        .stdin(Stdio::piped())
        .spawn();
    match watcher {
        Ok(mut watcher) => {
            *WATCHER.lock().unwrap() = watcher.stdin.take();
            std::thread::spawn(move || watcher.wait());
        }
        Err(error) => eprintln!("Cannot watch the graphics driver: {error}"),
    }
}

fn tell(news: &str) {
    if let Some(watcher) = WATCHER.lock().unwrap().as_mut() {
        let _ = writeln!(watcher, "{news}").and_then(|()| watcher.flush());
    }
}

/// The first window is open and has not drawn yet.
pub(crate) fn opened() {
    tell("opened");
}

/// The first window did not open. False: graphics had no part in it.
pub(crate) fn refused(args: &[String]) -> bool {
    #[cfg(not(target_os = "macos"))]
    let graphics = gpui_wgpu::renderer_failed();
    #[cfg(target_os = "macos")]
    let graphics = false;
    if !graphics || STARTUP.lock().unwrap().is_none() {
        closed();
        return false;
    }
    start_watcher(args);
    // The watcher owns the saved state now: quitting must not write over it.
    STARTUP.lock().unwrap().take();
    tell("refused");
    true
}

/// The first frame is on screen. True: tell the user which renderer it is.
pub(crate) fn drew(specs: Option<gpui::GpuSpecs>) -> Option<String> {
    use graffitty_client_config::rendering::{AdapterType, is_software};
    let software = specs.as_ref().is_some_and(|specs| {
        is_software(if specs.is_software_emulated { AdapterType::Cpu } else { AdapterType::Other }, &specs.device_name)
    });
    SOFTWARE.store(software, Ordering::Relaxed);
    let mut startup = STARTUP.lock().unwrap();
    let startup = startup.as_mut()?;
    startup.drew(software);
    let renderer = startup.renderer();
    let news = !startup.told && (software || renderer != chain()[0]);
    startup.told |= news;
    save(startup);
    tell("drew");
    *WATCHER.lock().unwrap() = None;
    news.then(|| if software { String::new() } else { renderer.name().to_owned() })
}

/// The user or the system ended the app: no crash to act on.
pub(crate) fn closed() {
    if let Some(startup) = STARTUP.lock().unwrap().as_mut()
        && startup.closed()
    {
        save(startup);
        tell("closed");
    }
}

/// What the watcher learned about the app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Fine,
    Failed(Cause),
}

/// Follows the app's messages. `None` from `next` is a tick without news;
/// `Some(None)` means the app is gone.
fn follow(mut next: impl FnMut() -> Option<Option<String>>, mut kill: impl FnMut()) -> End {
    let (mut waited, mut opened) = (Duration::ZERO, false);
    loop {
        match next() {
            Some(Some(news)) => match news.as_str() {
                "opened" => opened = true,
                "refused" => return End::Failed(Cause::Refused),
                _ => return End::Fine,
            },
            Some(None) => return End::Failed(Cause::Exited),
            // Counting ticks, not the clock: a sleeping computer is not stuck.
            None if !opened => {
                waited += TICK;
                if waited >= LIMIT {
                    kill();
                    return End::Failed(Cause::Timeout);
                }
            }
            None => {}
        }
    }
}

fn watch(app: u32, args: &[String]) {
    let (sender, news) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(Some(line)).is_err() {
                return;
            }
        }
        let _ = sender.send(None);
    });
    let End::Failed(cause) = follow(|| news.recv_timeout(TICK).ok(), || stop(app)) else { return };
    let mut startup = load();
    let failed = startup.renderer();
    let another = startup.fail(cause, chain());
    eprintln!("Graphics: {} failed ({})", failed.name(), cause.text());
    if !another {
        let message = report(&startup);
        startup.start_over(chain());
        save(&startup);
        eprintln!("{message}");
        if !ask_retry(&message) {
            return;
        }
    }
    save(&startup);
    let app = std::env::current_exe().and_then(|app| Command::new(app).args(args).stdin(Stdio::null()).spawn());
    if let Err(error) = app {
        eprintln!("Cannot start Graffitty again: {error}");
    }
}

fn stop(app: u32) {
    #[cfg(unix)]
    // SAFETY: the app holds our stdin open, so the number is still its own.
    unsafe {
        libc::kill(app as libc::pid_t, libc::SIGKILL);
    }
    #[cfg(windows)]
    // SAFETY: as above; the handle is ours and closed once.
    unsafe {
        use windows_sys::Win32::{Foundation::CloseHandle, System::Threading};
        let process = Threading::OpenProcess(Threading::PROCESS_TERMINATE, 0, app);
        if !process.is_null() {
            Threading::TerminateProcess(process, 1);
            CloseHandle(process);
        }
    }
}

pub(crate) fn text(key: &str) -> String {
    let choice = crate::commands::configuration().ok().and_then(|(resolved, _, _)| resolved.settings.language);
    let locale = localization::effective(None, choice.as_deref().unwrap_or("auto"));
    localization::text(locale, key).into_owned()
}

/// Every renderer that failed, and where the details are.
fn report(startup: &Startup) -> String {
    let mut lines = vec![text("Graphics startup failed")];
    lines.extend(startup.failures().iter().map(|failure| format!("{} — {}", failure.renderer.name(), text(failure.cause.text()))));
    if let Some(log) = crate::commands::state_directory() {
        lines.push(format!("\n{}\n{}", text("Diagnostic log"), log.join("graffitty-gpui.log").display()));
    }
    lines.join("\n")
}

#[cfg(windows)]
fn ask_retry(message: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDRETRY, MB_ICONERROR, MB_RETRYCANCEL, MB_SETFOREGROUND, MessageBoxW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (message, title) = (wide(message), wide("Graffitty"));
    // SAFETY: both strings end with a zero and outlive the call.
    let answer = unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_RETRYCANCEL | MB_ICONERROR | MB_SETFOREGROUND) };
    answer == IDRETRY
}

#[cfg(not(windows))]
fn ask_retry(message: &str) -> bool {
    let (retry, close) = (text("Retry"), text("Close"));
    // kdialog reads markup.
    let escaped = message.replace('&', "&amp;").replace('<', "&lt;").replace('\n', "<br>");
    let dialogs: [(&str, Vec<&str>); 2] = [
        ("zenity", vec!["--question", "--title=Graffitty", "--no-markup", "--text", message, "--ok-label", &retry, "--cancel-label", &close]),
        ("kdialog", vec!["--title", "Graffitty", "--warningyesno", &escaped, "--yes-label", &retry, "--no-label", &close]),
    ];
    for (program, args) in dialogs {
        // 1 is the user's no. Others mean that no dialog came up.
        if let Some(code @ (0 | 1)) = Command::new(program).args(args).status().ok().and_then(|status| status.code()) {
            return code == 0;
        }
    }
    let _ = Command::new("notify-send").args(["--app-name=Graffitty", "--urgency=critical", "Graffitty", message]).status();
    false
}

impl crate::Desktop {
    /// The first window just opened: wait for its first frame, then settle
    /// the renderer and say so when it is not the usual one.
    pub(crate) fn settle_graphics(window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        cx.on_next_frame(window, |_, window, cx| {
            // Called at the start of a frame, so the one before is on screen.
            cx.on_next_frame(window, |ui, window, cx| {
                let Some(renderer) = drew(window.gpu_specs()) else { return };
                graffitty_client_config::rendering::apply_defaults(&mut ui.settings.settings, software());
                let body = if software() {
                    crate::notifications::NoticeBody::key("Graffitty is rendering with the CPU, so effects are off by default.")
                } else {
                    crate::notifications::NoticeBody::Template("Using %s for graphics. Updating your GPU driver may restore all effects.", vec![renderer.to_string().into()])
                };
                ui.post_notice(crate::notifications::Level::Warning, "Graphics", body, 12., Some("graphics-renderer"), cx);
                cx.notify();
            });
            cx.notify();
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Cause, End, LIMIT, TICK, follow, report};
    use graffitty_client_config::graphics_startup::{Renderer, Startup};

    fn end(news: &[Option<Option<&str>>], then: Option<Option<&str>>) -> (End, bool) {
        let (mut news, mut killed) = (news.iter(), false);
        let end = follow(|| news.next().copied().unwrap_or(then).map(|line| line.map(str::to_owned)), || killed = true);
        (end, killed)
    }

    #[test]
    fn the_watcher_tells_a_crash_from_a_closed_window() {
        const GONE: Option<Option<&str>> = Some(None);
        assert_eq!(end(&[None], GONE), (End::Failed(Cause::Exited), false));
        assert_eq!(end(&[None, Some(Some("opened"))], GONE), (End::Failed(Cause::Exited), false));
        assert_eq!(end(&[Some(Some("refused"))], GONE), (End::Failed(Cause::Refused), false));
        assert_eq!(end(&[Some(Some("opened")), Some(Some("drew"))], GONE), (End::Fine, false));
        assert_eq!(end(&[Some(Some("closed"))], GONE), (End::Fine, false));
        assert_eq!(end(&[], None), (End::Failed(Cause::Timeout), true));
    }

    #[test]
    fn an_open_window_may_take_its_time_to_draw() {
        // A window that opens minimized draws much later.
        let mut news = vec![Some(Some("opened"))];
        news.extend(vec![None; 2 * (LIMIT.as_millis() / TICK.as_millis()) as usize]);
        assert_eq!(end(&news, Some(Some("drew"))), (End::Fine, false));
    }

    #[test]
    fn the_message_names_every_renderer_that_failed() {
        let chain = Renderer::chain("linux");
        let mut startup = Startup::new("driver", chain);
        while startup.fail(Cause::Exited, chain) {}
        let message = report(&startup);
        assert!(["Vulkan — ", "OpenGL — ", "CPU — "].iter().all(|name| message.contains(name)), "{message}");
    }
}
