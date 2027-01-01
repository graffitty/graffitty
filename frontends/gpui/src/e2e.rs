//! The test app's script connection (feature `e2e`; macOS, Windows and Android).
//!
//! `tests/gpui/e2e/` drives this build: `--e2e-socket=<path>` opens a Unix
//! socket that takes one JSON request per line. Input goes through GPUI's own
//! event dispatch, and windows render offscreen (`e2e_guard.m`), so a run
//! never shows a window, takes focus or moves the person's pointer.
//!
//! On Windows it runs only on a window station that no screen shows. It listens
//! on a loopback port and writes the port and a key to `<path>`; a connection
//! sends the key first.
//!
//! On Android the test app has its own package and listens on the abstract
//! socket `graffitty-e2e`, which `adb forward` reaches. There a script sends
//! real touches and keys with adb, and takes its pictures with it too.
//!
//! A reply is one JSON line. `binary` in it counts the raw bytes that follow.
use crate::{Desktop, flat_world};
use anyhow::{Context as _, Result, anyhow, bail};
use gpui::*;
use graffitty_client_config::bindings::Action;
use serde_json::{Value, json};
use std::{
    io::{BufRead as _, BufReader, Write as _},
    time::Instant,
};
#[cfg(windows)]
use std::net::TcpListener as Listener;
#[cfg(unix)]
use std::os::unix::net::UnixListener as Listener;
#[cfg(any(target_os = "macos", windows))]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::ffi::{CStr, c_char, c_int, c_void};

thread_local! {
    // Hold real work in its queue until the case has switched away.
    pub(crate) static HOLD_FIRST_TAB: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The newest layout that arrived while a case holds a session switch.
    static HOLD_LAYOUT: std::cell::RefCell<Option<Option<Value>>> = const { std::cell::RefCell::new(None) };
    static RELEASED_LAYOUT: std::cell::Cell<Option<Value>> = const { std::cell::Cell::new(None) };
    pub(crate) static HOLD_TERRAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Slow motion: since when, the animation time then, and its speed.
    static CLOCK: std::cell::Cell<Option<(Instant, Instant, f32)>> = const { std::cell::Cell::new(None) };
    /// What a server says about its computer, by its address.
    static IDENTITIES: std::cell::RefCell<std::collections::BTreeMap<String, Value>> = const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

/// Keeps `layout` while a case holds it; true if it did.
pub(crate) fn holds_layout(layout: &Value) -> bool {
    HOLD_LAYOUT.with_borrow_mut(|held| held.as_mut().map(|held| *held = Some(layout.clone())).is_some())
}

/// The layout a case has let go.
pub(crate) fn released_layout() -> Option<crate::Event> {
    RELEASED_LAYOUT.take().map(crate::Event::Topology)
}

/// A store screenshot shows a Mac, a Windows PC and a Linux computer, and never
/// the name or user of the computer it is made on.
pub(crate) fn staged_identity(mut ready: Value, url: Option<&str>) -> Value {
    IDENTITIES.with_borrow(|all| {
        for key in ["hostname", "platform", "username"] {
            if let Some(value) = url.and_then(|url| all.get(url)).and_then(|identity| identity.get(key)) {
                ready[key] = value.clone();
            }
        }
    });
    ready
}

/// Its battery, processor and memory: three computers on one Mac are equally busy.
pub(crate) fn staged_usage(mut usage: Value, url: Option<&str>) -> Value {
    IDENTITIES.with_borrow(|all| {
        let staged = url.and_then(|url| all.get(url)).and_then(|identity| identity["usage"].as_object());
        for (key, value) in staged.into_iter().flatten() {
            usage[key] = value.clone();
        }
    });
    usage
}

/// The time tab, session and camera animations read (`frame_instant`).
pub(crate) fn animation_now() -> Instant {
    let now = Instant::now();
    CLOCK.get().map_or(now, |(since, shown, speed)| shown + now.duration_since(since).mul_f32(speed))
}

#[cfg(any(target_os = "macos", windows))]
const FLAG: &str = "--e2e-socket=";

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn graffitty_e2e_guard();
    fn graffitty_e2e_choose_detach();
    fn graffitty_e2e_blocked() -> *mut c_char;
    fn graffitty_e2e_onscreen() -> c_int;
    fn graffitty_e2e_set_active(active: c_int);
    fn graffitty_e2e_pointer(view: *mut c_void, x: f64, y: f64, button: c_int, down: c_int);
    fn graffitty_e2e_pinch(view: *mut c_void, x: f64, y: f64, amount: f64, phase: c_int);
    fn free(pointer: *mut c_void);
}

/// Whether this is a computer of a store screenshot. A phone reaches it over its
/// cable, which carries no UDP: the video warning is about the cable.
pub(crate) fn staged(url: Option<&str>) -> bool {
    IDENTITIES.with_borrow(|all| url.is_some_and(|url| all.contains_key(url)))
}

/// The address on a server's card, instead of a loopback port.
pub(crate) fn staged_address(url: &str) -> Option<String> {
    IDENTITIES.with_borrow(|all| Some(all.get(url)?["address"].as_str()?.to_owned()))
}

type Reply = (Value, Vec<u8>);
struct Request {
    body: Value,
    reply: std::sync::mpsc::Sender<Reply>,
}

#[cfg(any(target_os = "macos", windows))]
fn socket() -> Option<PathBuf> {
    std::env::args().find_map(|arg| arg.strip_prefix(FLAG).map(PathBuf::from))
}

#[cfg(any(target_os = "macos", windows))]
/// Install the guard before AppKit starts. This build cannot show a window,
/// so it runs only for a script with a private server.
pub(crate) fn install() {
    if socket().is_none() || std::env::var_os("GRAFFITTY_SERVER_DESCRIPTOR").is_none() {
        eprintln!("This is the windowless test build. Run it with `mise run gpui:e2e`.");
        std::process::exit(2);
    }
    #[cfg(windows)]
    if gpui_windows::e2e::can_show_windows() {
        eprintln!("The test build does not run on a visible desktop. Run it with tests/gpui/e2e/run.py.");
        std::process::exit(2);
    }
    #[cfg(target_os = "macos")]
    // SAFETY: called once on the main thread, before NSApplication exists.
    unsafe { graffitty_e2e_guard() };
}

#[cfg(target_os = "macos")]
fn listen() -> Listener {
    Listener::bind(socket().expect("checked by install")).expect("bind the test socket")
}

/// The key a connection sends first: every account on the computer can reach
/// a loopback port.
#[cfg(windows)]
static KEY: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string());

#[cfg(windows)]
fn listen() -> Listener {
    let listener = Listener::bind(("127.0.0.1", 0)).expect("bind the test socket");
    let port = listener.local_addr().expect("the test socket's port").port();
    let (path, new) = (socket().expect("checked by install"), socket().unwrap().with_extension("new"));
    std::fs::write(&new, format!("{port} {}", *KEY)).and_then(|()| std::fs::rename(&new, &path)).expect("write the test socket's port");
    listener
}

#[cfg(target_os = "android")]
fn listen() -> Listener {
    use std::os::android::net::SocketAddrExt as _;
    let address = std::os::unix::net::SocketAddr::from_abstract_name("graffitty-e2e").expect("name the test socket");
    Listener::bind_addr(&address).expect("bind the test socket")
}

/// The Simulator shares the Mac's files; a script names the socket at launch.
#[cfg(target_os = "ios")]
fn listen() -> Option<Listener> {
    let path = std::env::var_os("GRAFFITTY_E2E_SOCKET")?;
    Some(Listener::bind(path).expect("bind the test socket"))
}

pub(crate) fn serve(cx: &mut App) {
    #[cfg(not(target_os = "ios"))]
    let listener = listen();
    #[cfg(target_os = "ios")]
    let Some(listener) = listen() else { return };
    let (tx, rx) = async_channel::unbounded::<Request>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                #[cfg(windows)]
                let _ = stream.set_nodelay(true);
                let mut out = stream.try_clone().expect("clone the test socket");
                #[cfg_attr(not(windows), allow(unused_mut))]
                let mut lines = BufReader::new(stream).lines().map_while(Result::ok);
                #[cfg(windows)]
                if lines.next().as_ref() != Some(&*KEY) {
                    return;
                }
                for line in lines {
                    let (reply, answer) = std::sync::mpsc::channel();
                    let body = serde_json::from_str(&line).unwrap_or(Value::Null);
                    if tx.send_blocking(Request { body, reply }).is_err() {
                        return;
                    }
                    let Ok((mut value, bytes)) = answer.recv() else { return };
                    if !bytes.is_empty() {
                        value["binary"] = bytes.len().into();
                    }
                    if writeln!(out, "{value}").and_then(|()| out.write_all(&bytes)).is_err() {
                        return;
                    }
                }
            });
        }
    });
    cx.spawn(async move |cx| {
        while let Ok(Request { body, reply }) = rx.recv().await {
            let answer = cx
                .update(|cx| handle(&body, cx))
                .unwrap_or_else(|error| (json!({ "error": format!("{error:#}") }), vec![]));
            let _ = reply.send(answer);
        }
    })
    .detach();
}

fn handle(body: &Value, cx: &mut App) -> Result<Reply> {
    let plain = |value: Value| Ok((value, vec![]));
    match body["do"].as_str().unwrap_or_default() {
        "windows" => plain(windows(cx)),
        "hold-load" => {
            let hold = body["hold"].as_bool().context("hold-load needs hold")?;
            match body["source"].as_str() {
                Some("terrain") => HOLD_TERRAIN.set(hold),
                Some("first-remote-tab") => HOLD_FIRST_TAB.set(hold),
                Some("layout") if hold => HOLD_LAYOUT.set(Some(None)),
                Some("layout") => RELEASED_LAYOUT.set(HOLD_LAYOUT.take().flatten()),
                _ => bail!("unknown load source"),
            }
            cx.refresh_windows();
            plain(json!({}))
        }
        "state" => {
            let window = desktop(body, cx)?;
            plain(window.update(cx, |ui, win, cx| {
                let mut servers = ui.session_list_rows(cx);
                for server in servers.as_array_mut().into_iter().flatten() {
                    let ready = server["id"].as_str().is_none_or(|url|
                        crate::server_fonts::progress(url, cx) == crate::server_fonts::Progress::Ready);
                    server["fonts_ready"] = json!(ready);
                }
                state(ui, win, servers)
            })?)
        }
        "text" => {
            let pane = body["pane"].as_u64().context("text needs a pane")?;
            let all = body["scrollback"] == true;
            let window = desktop(body, cx)?;
            let text = window.update(cx, |ui, _, _| {
                ui.mirrors.get(&pane).with_context(|| format!("pane {pane} has no terminal"))?.text(all)
            })??;
            plain(json!({ "text": text }))
        }
        "elements" => {
            let window = target(body, cx)?;
            plain(cx.update_window(window, |_, win, _| elements(win))?)
        }
        "input" => {
            let window = target(body, cx)?;
            for event in body["events"].as_array().context("input needs events")? {
                // An event may close the window; the rest have nowhere to go.
                if !cx.windows().iter().any(|open| open.window_id() == window.window_id()) {
                    break;
                }
                cx.update_window(window, |_, win, cx| input(event, win, cx))??;
            }
            plain(json!({}))
        }
        "action" => {
            let name = body["action"].as_str().unwrap_or_default();
            // Only the menu runs it: it has no bindable name.
            if name == "MultiMonitor" {
                // The touch simulator needs desktop setup before exercising
                // a secondary's empty label with native touch contacts.
                desktop(body, cx)?.update(cx, |ui, win, cx| ui.open_monitor_dialog(win, cx))??;
                return plain(json!({}));
            }
            if name == "InstallWorlds" {
                desktop(body, cx)?.update(cx, |ui, _, cx| ui.install_worlds(cx))?;
                return plain(json!({}));
            }
            let action = Action::from_name(name).with_context(|| format!("no action named {name:?}"))?;
            desktop(body, cx)?.update(cx, |ui, _, cx| {
                let done = ui.perform(action, cx);
                cx.notify();
                done
            })??;
            plain(json!({}))
        }
        #[cfg(any(target_os = "macos", windows))]
        "capture" => {
            let window = target(body, cx)?;
            let shrink = body["shrink"].as_u64().unwrap_or(1).clamp(1, 8) as u32;
            let image = cx.update_window(window, |_, win, cx| {
                if body["draw"] == true {
                    win.refresh();
                    win.draw(cx).clear(cx);
                }
                win.render_to_image()
            })??;
            let image = if shrink == 1 { image } else {
                image::imageops::thumbnail(&image, image.width() / shrink, image.height() / shrink)
            };
            Ok((json!({ "width": image.width(), "height": image.height() }), image.into_raw()))
        }
        "notice" => {
            let result = desktop(body, cx)?.update(cx, |ui, _, cx| {
                if let Some(locale) = body["language"].as_str() {
                    ui.settings.settings.language = Some(locale.to_owned());
                }
                if let Some(page) = body["page"].as_str() {
                    ui.chromium_notices(&json!({}), &json!({
                        "chromiumId": 1, "tabs": [{"id":1, "title":page}],
                        "crashed":true, "error":"stopped"
                    }), cx);
                }
                cx.notify();
                ui.notice_snapshot(cx)
            })?;
            plain(result)
        }
        "resize" => {
            let window = target(body, cx)?;
            let size = size(px(number(body, "width")?), px(number(body, "height")?));
            cx.update_window(window, |_, win, _| win.resize(size))?;
            plain(json!({}))
        }
        // Slow motion for the shared animation clock, so a busy Mac still
        // draws enough of a short animation to judge it. 1 is real time.
        "clock" => {
            let speed = number(body, "speed")?;
            anyhow::ensure!(speed > 0. && speed <= 1., "speed must be above 0 and at most 1");
            let shown = animation_now();
            CLOCK.set((speed < 1.).then(|| (Instant::now(), shown, speed)));
            plain(json!({}))
        }
        #[cfg(target_os = "macos")]
        "deactivate" => {
            // SAFETY: a plain flag, set on the main thread.
            unsafe { graffitty_e2e_set_active(0) };
            plain(json!({}))
        }
        #[cfg(any(target_os = "macos", windows))]
        "activate" => {
            let window = target(body, cx)?;
            // SAFETY: as above.
            #[cfg(target_os = "macos")]
            unsafe { graffitty_e2e_set_active(1) };
            cx.update_window(window, |_, win, _| win.activate_window())?;
            plain(json!({}))
        }
        // What the eyedropper picks next; without a color it is cancelled.
        "screen-color" => {
            let color = body["color"].as_str().map(Rgba::try_from).transpose()?;
            *gpui::TEST_SCREEN_COLOR.lock() = color;
            plain(json!({}))
        }
        "clipboard" => {
            if let Some(text) = body["text"].as_str() {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
            }
            plain(json!({ "text": cx.read_from_clipboard().and_then(|item| item.text()) }))
        }
        #[cfg(target_os = "macos")]
        "choose-detach" => {
            // SAFETY: the test handler and the sheet callback run on the AppKit thread.
            unsafe { graffitty_e2e_choose_detach() };
            plain(json!({}))
        }
        #[cfg(target_os = "macos")]
        "guard" => {
            // SAFETY: the guard returns a malloc'd C string and a plain count.
            let (blocked, onscreen) = unsafe {
                let raw = graffitty_e2e_blocked();
                let text = CStr::from_ptr(raw).to_string_lossy().into_owned();
                free(raw.cast());
                (text, graffitty_e2e_onscreen())
            };
            let blocked: Vec<_> = blocked.lines().collect();
            plain(json!({ "blocked": blocked, "onscreen": onscreen }))
        }
        #[cfg(windows)]
        "guard" => {
            let shown = if gpui_windows::e2e::can_show_windows() { cx.windows().len() } else { 0 };
            plain(json!({ "blocked": gpui_windows::e2e::take_skipped(), "onscreen": shown }))
        }
        // An input method: `text` is composed so far, or committed.
        "compose" => {
            let window = target(body, cx)?;
            let text = body["text"].as_str().context("compose needs text")?.to_owned();
            let commit = body["commit"] == true;
            let candidates = cx.update_window(window, |_, win, cx| win.compose(&text, commit, cx))??;
            plain(json!({ "candidates": candidates.map(rect) }))
        }
        "identity" => {
            let url = body["url"].as_str().context("identity needs a url")?.to_owned();
            IDENTITIES.with_borrow_mut(|all| all.insert(url, body.clone()));
            plain(json!({}))
        }
        "quit" => {
            cx.quit();
            plain(json!({}))
        }
        other => bail!("no test request named {other:?}"),
    }
}

fn number(value: &Value, key: &str) -> Result<f32> {
    value[key].as_f64().map(|n| n as f32).with_context(|| format!("{key} must be a number"))
}

/// The window named by its ID, or the active one.
fn target(body: &Value, cx: &App) -> Result<AnyWindowHandle> {
    match body["window"].as_u64() {
        Some(id) => cx.windows().into_iter().find(|w| w.window_id().as_u64() == id)
            .with_context(|| format!("no window {id}")),
        None => cx.active_window().or_else(|| cx.windows().first().copied()).context("no window is open"),
    }
}

/// The named or active workspace window; a dialog in front leaves the first.
fn desktop(body: &Value, cx: &App) -> Result<WindowHandle<Desktop>> {
    if let Some(window) = target(body, cx)?.downcast::<Desktop>() {
        return Ok(window);
    }
    if body["window"].is_u64() {
        bail!("window {} is not a workspace window", body["window"]);
    }
    cx.windows().into_iter().find_map(|w| w.downcast::<Desktop>()).ok_or_else(|| anyhow!("no workspace window is open"))
}

fn rect(bounds: Bounds<Pixels>) -> Value {
    json!([bounds.origin.x.as_f32(), bounds.origin.y.as_f32(), bounds.size.width.as_f32(), bounds.size.height.as_f32()])
}

/// The visible title bar buttons, and whether there is one for full screen.
#[cfg(target_os = "macos")]
fn title_buttons(win: &Window) -> Value {
    json!(crate::dock::title_buttons(win))
}

#[cfg(not(target_os = "macos"))]
fn title_buttons(_: &Window) -> Value {
    Value::Null
}

/// Every window, front first.
fn windows(cx: &mut App) -> Value {
    let active = cx.active_window();
    // Windows does not tell its order: there every window counts as shown.
    let order = cx.window_stack();
    let mut all = cx.windows();
    all.sort_by_key(|w| order.iter().flatten().position(|o| o == w).unwrap_or(if Some(*w) == active { 0 } else { usize::MAX }));
    let list: Vec<_> = all.into_iter().filter_map(|window| {
        cx.update_window(window, |_, win, _| json!({
            "id": window.window_id().as_u64(),
            "bounds": rect(win.bounds()),
            "active": Some(window) == active,
            "shown": order.as_ref().is_none_or(|order| order.contains(&window)),
            "desktop": window.downcast::<Desktop>().is_some(),
            "frames": win.frames_drawn(),
            "title_buttons": title_buttons(win),
        })).ok()
    }).collect();
    // Real touches need the display's own pixels: its bars are not in the window.
    #[cfg(target_os = "android")]
    if let Some(insets) = gpui_mobile::android::jni::platform()
        .and_then(|platform| platform.primary_window()).map(|window| window.safe_area_insets()) {
        let scale = cx.windows().first().and_then(|w| cx.update_window(*w, |_, win, _| win.scale_factor()).ok());
        return json!({ "windows": list, "insets": [insets.left, insets.top, insets.right, insets.bottom], "scale": scale });
    }
    json!({ "windows": list })
}

/// Painted elements with an id, back to front: path, bounds and visible part.
fn elements(win: &Window) -> Value {
    let list: Vec<_> = win.painted_elements().iter().map(|(id, bounds, clip)| {
        let path: Vec<_> = id.iter().map(|part| part.to_string()).collect();
        json!([path, rect(*bounds), rect(bounds.intersect(clip))])
    }).collect();
    json!({ "elements": list })
}

fn state(ui: &mut Desktop, win: &Window, servers: Value) -> Value {
    let moving = [
        ("fit", ui.fit_motion.is_some()),
        ("glide", ui.glide.is_some()),
        ("drop", ui.drop_motion.is_some()),
        ("tab", ui.departure.is_some()),
        ("session", ui.session_flight.is_some() || ui.session_switching.is_some()),
        ("drag", ui.geometry.is_some()),
        ("tabs", ui.tab_motion.active(std::time::Instant::now())),
        ("slide", ui.tile_slide.is_some()),
    ];
    let panes: serde_json::Map<_, _> = ui.frames.iter().map(|(id, frame)| {
        let mirror = ui.mirrors.get(id);
        (id.to_string(), json!({ "columns": frame.columns, "rows": frame.rows, "pull": ui.pull_rows(*id),
            "scroll": mirror.map(|m| m.scroll), "full_screen": mirror.is_some_and(|m| m.full_screen()),
            "history": mirror.and_then(|m| m.vt.scrollbar().ok()).map(|bar| bar.total.saturating_sub(bar.len)) }))
    }).collect();
    let wall = (ui.world.path() == "flat-3d").then(|| ui.flat_surface.get()).flatten()
        .map(|(area, wall): (_, flat_world::Wall)| {
            // Corners of a 9 x 9 grid over the sheet, as the camera shows them.
            let point = |x: usize, y: usize| {
                let at = area.origin + gpui::point(area.size.width * (x as f32 / 8.), area.size.height * (y as f32 / 8.));
                wall.project(area, at).map(|p| json!([p.x.as_f32(), p.y.as_f32()]))
            };
            let frame = crate::gpu_canvas::Frame { bounds: area, backing: win.scale_factor() };
            let capture_scale = wall.zoom * wall.page_raster(frame).map_or(1., |(r, _)| r.scale);
            json!({ "area": rect(area), "capture_scale": capture_scale, "grid": (0..9).map(|y| (0..9).map(|x| point(x, y)).collect()).collect::<Vec<Vec<_>>>() })
        });
    #[cfg(windows)]
    let imported: serde_json::Map<_, _> = ui.metadata.keys().filter_map(|id| Some((id.to_string(), json!(ui.gpu.imported(*id)?)))).collect();
    #[cfg(windows)]
    let pictures = crate::chromium_gpu::IMPORTED.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(windows))]
    let (imported, pictures) = (Value::Null, Value::Null);
    let mut state = json!({
        "ready": ui.workspace_topology_ready && ui.pane.is_some_and(|id| ui.frames.contains_key(&id)),
        "server": ui.session_group(),
        "world_loading": ui.loading_world.is_some(),
        "workspace": ui.workspace,
        "world": ui.world.path(),
        "tab": ui.tab,
        "empty_slot": ui.empty_slot,
        "pane": ui.pane,
        "titles": ui.state.order.iter().map(|&id| (id.to_string(), json!(ui.tab_caption(id)))).collect::<serde_json::Map<_, _>>(),
        "headings": ui.metadata.iter().map(|(id, value)| (id.to_string(), json!(ui.pane_caption(value, &crate::pane_id::address(*id))))).collect::<serde_json::Map<_, _>>(),
        "panes": panes,
        "metadata": ui.metadata.iter().map(|(id, value)| (id.to_string(), value.clone())).collect::<serde_json::Map<_, _>>(),
        "layout": serde_json::to_value(&ui.state).unwrap_or_default(),
        "rects": ui.pane_rects.iter().map(|(key, r)| (key.clone(), serde_json::to_value(r).unwrap_or_default())).collect::<serde_json::Map<_, _>>(),
        "sessions": ui.sessions,
        "framing": format!("{:?}", ui.framing),
        "navigation": format!("{:?}", ui.navigation),
        "zoom": ui.painted_navigation_zoom,
        "indicators": ui.painted_indicators,
        "view": ui.painted_tab.map(|(tab, (scale, x, y))| json!({ "tab": tab, "scale": scale, "x": x, "y": y }))
            .or_else(|| {
                ui.empty_slot?;
                let (scale, x, y) = ui.sheet_projection(win, ui.canvas_area()?);
                Some(json!({ "tab": null, "scale": scale, "x": x, "y": y }))
            }),
        "area": ui.painted_area,
        "wall": wall,
        "camera": ui.preview.as_ref().and_then(|preview| preview.borrow().test_camera())
            .map(|(eye, forward, fov_y)| json!({ "eye": eye, "forward": forward, "lens": fov_y })),
        "prefix": ui.prefix,
        "frames": win.frames_drawn(),
        "pointer": format!("{:?}", win.pointer_style()),
        "hits": ui.test_hits(),
        "servers": servers,
        "command": { "open": ui.palette.open, "text": ui.palette.text, "status": ui.palette.status, "selected": ui.palette.selected,
            "rows": ui.palette.rows.iter().map(|row| json!({ "label": row.candidate.label, "title": row.candidate.title, "tier": row.tier })).collect::<Vec<_>>() },
        "closing": ui.pending_close.is_some(),
        "close_failure": ui.close_state.failure,
        // As drawn on the flat sheet; a world projects it like the panes.
        "strips": ui.painted_strips.iter().map(|(pane, frame, bounds, alpha)| json!({ "pane": pane, "box": bounds, "alpha": alpha,
            "text": frame.draws.iter().filter_map(|draw| match draw {
                graffitty_mods::Draw::Text { text, .. } => Some(text.as_str()),
                _ => None,
            }).collect::<Vec<_>>().join(" ") })).collect::<Vec<_>>(),
        "editor": ui.editor.as_ref().map(|editor| json!({ "text": editor.text, "message": editor.shown_message() })),
        "raised": ui.typing_pane.raised().or(ui.expansion.raised()),
        "moving": moving.iter().filter(|m| m.1).map(|m| m.0).collect::<Vec<_>>(),
        "messages": ui.messages.test_entries(),
        "pictures": pictures, // How many of them came from Chromium.
        "imported": imported, // The last shared Chromium picture's number and size, by pane.
        "scale": win.scale_factor(),
        "size": [win.viewport_size().width.as_f32(), win.viewport_size().height.as_f32()],
    });
    state["drawn_strips"] = json!(&*ui.mod_panels.borrow().drawn_strips.borrow());
    let scenery = &ui.world_settings.scenery;
    state["no_focus_skip"] = json!(ui.launch_options.no_focus_skip);
    state["tab_effect"] = json!(ui.tab_effect.name());
    state["scenery_scales"] = json!(ui.launch_options.scales(scenery.render_scale, scenery.motion_render_scale));
    state
}

fn modifiers(event: &Value) -> Modifiers {
    let held = |name| event["mods"].as_array().is_some_and(|m| m.iter().any(|v| v == name));
    Modifiers { control: held("ctrl"), alt: held("alt"), shift: held("shift"), platform: held("cmd"), function: held("fn") }
}

fn button(event: &Value) -> Result<Option<MouseButton>> {
    Ok(match event["button"].as_str() {
        None => None,
        Some("left") => Some(MouseButton::Left),
        Some("right") => Some(MouseButton::Right),
        Some("middle") => Some(MouseButton::Middle),
        Some("back") => Some(MouseButton::Navigate(NavigationDirection::Back)),
        Some("forward") => Some(MouseButton::Navigate(NavigationDirection::Forward)),
        Some(other) => bail!("no mouse button named {other:?}"),
    })
}

fn phase(event: &Value) -> Result<TouchPhase> {
    Ok(match event["phase"].as_str().unwrap_or("moved") {
        "started" => TouchPhase::Started,
        "moved" => TouchPhase::Moved,
        "ended" => TouchPhase::Ended,
        "cancelled" => TouchPhase::Cancelled,
        "wheel" => TouchPhase::Unphased,
        "momentum-started" => TouchPhase::MomentumStarted,
        "momentum" => TouchPhase::MomentumMoved,
        "momentum-ended" => TouchPhase::MomentumEnded,
        other => bail!("no phase named {other:?}"),
    })
}

fn input(event: &Value, win: &mut Window, cx: &mut App) -> Result<()> {
    let at = || -> Result<Point<Pixels>> { Ok(point(px(number(event, "x")?), px(number(event, "y")?))) };
    let modifiers = modifiers(event);
    let clicks = event["clicks"].as_u64().unwrap_or(1) as usize;
    // Native code asks AppKit where the pointer is while a window follows it.
    #[cfg(target_os = "macos")]
    if let Some(down) = match event["type"].as_str() { Some("move") => Some(-1), Some("down") => Some(1), Some("up") => Some(0), _ => None } {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let (at, points) = (at()?, 1. / win.logical_units_per_point());
        let held = match button(event)? { None => -1, Some(MouseButton::Left) => 0, Some(MouseButton::Right) => 1, Some(MouseButton::Middle) => 2,
            Some(MouseButton::Navigate(NavigationDirection::Back)) => 3, Some(MouseButton::Navigate(_)) => 4 };
        if let Ok(RawWindowHandle::AppKit(handle)) = HasWindowHandle::window_handle(win).map(|h| h.as_raw()) {
            // SAFETY: the handle's view is alive for this call, on the main thread.
            unsafe { graffitty_e2e_pointer(handle.ns_view.as_ptr().cast(), f64::from(at.x.as_f32() * points), f64::from(at.y.as_f32() * points), held, down) };
        }
    }
    #[cfg(windows)]
    if let Some(down) = match event["type"].as_str() { Some("move") => Some(None), Some("down") => Some(Some(true)), Some("up") => Some(Some(false)), _ => None }
        && matches!(button(event)?, None | Some(MouseButton::Left))
    {
        crate::desktop_pointer::pretend(win, at()?, down);
    }
    // macOS delivers a pinch to the workspace through its own event monitor
    // (`framing::listen_for_pinch`), not GPUI. A zoom goes through that monitor.
    #[cfg(target_os = "macos")]
    if event["type"] == "pinch" && ["dx", "dy", "ax", "ay"].iter().all(|key| event[key].is_null()) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let (at, points) = (at()?, 1. / win.logical_units_per_point());
        let phase = match phase(event)? { TouchPhase::Started => 0, TouchPhase::Moved => 1, TouchPhase::Ended => 2, _ => 3 };
        if let Ok(RawWindowHandle::AppKit(handle)) = HasWindowHandle::window_handle(win).map(|h| h.as_raw()) {
            // SAFETY: the handle's view is alive for this call, on the main thread.
            unsafe { graffitty_e2e_pinch(handle.ns_view.as_ptr().cast(), f64::from(at.x.as_f32() * points), f64::from(at.y.as_f32() * points), f64::from(number(event, "delta")?), phase) };
        }
        return Ok(());
    }
    // The pan of two fingers needs real contacts: it is applied the same way here.
    if event["type"] == "pinch" && let Some(ui) = win.root::<Desktop>().flatten() {
        let at = at()?;
        let or = |key: &str, other: f32| event[key].as_f64().map_or(other, |n| n as f32);
        let began = point(px(or("ax", at.x.as_f32())), px(or("ay", at.y.as_f32())));
        let (factor, pan) = (1. + number(event, "delta")?, [or("dx", 0.), or("dy", 0.)]);
        ui.update(cx, |ui, cx| {
            ui.note_main_activity(false, cx);
            ui.wheel.cancel();
            win.record_native_gesture();
            ui.transform_workspace_from(factor, at, pan, began, win, cx);
        });
        return Ok(());
    }
    let sent = match event["type"].as_str().unwrap_or_default() {
        "exit" => PlatformInput::MouseExited(MouseExitEvent { position: at()?, pressed_button: button(event)?, modifiers }),
        "move" => PlatformInput::MouseMove(MouseMoveEvent { position: at()?, pressed_button: button(event)?, modifiers }),
        "down" => PlatformInput::MouseDown(MouseDownEvent {
            position: at()?, button: button(event)?.context("down needs a button")?, click_count: clicks, modifiers, ..Default::default()
        }),
        "up" => PlatformInput::MouseUp(MouseUpEvent {
            position: at()?, button: button(event)?.context("up needs a button")?, click_count: clicks, modifiers, ..Default::default()
        }),
        "scroll" => {
            let (x, y) = (number(event, "dx")?, number(event, "dy")?);
            let delta = if event["lines"] == true { ScrollDelta::Lines(point(x, y)) } else { ScrollDelta::Pixels(point(px(x), px(y))) };
            let source = if event["page"] == true { ScrollSource::PageWheel } else { ScrollSource::Pointer };
            PlatformInput::Scroll(ScrollEvent { position: at()?, delta, modifiers, touch_phase: phase(event)?, source })
        }
        "pinch" => PlatformInput::Pinch(PinchEvent { #[cfg(target_os = "windows")] travel: [0.; 2], position: at()?, delta: number(event, "delta")?, modifiers, phase: phase(event)? }),
        // Files dragged in from another app: "enter" with paths, "over", "drop", "leave".
        "files" => PlatformInput::FileDrop(match event["phase"].as_str() {
            Some("enter") => FileDropEvent::Entered {
                position: at()?,
                paths: ExternalPaths(event["paths"].as_array().context("enter needs paths")?.iter().filter_map(|p| p.as_str().map(Into::into)).collect()),
            },
            Some("over") => FileDropEvent::Pending { position: at()? },
            Some("drop") => FileDropEvent::Submit { position: at()? },
            Some("leave") => FileDropEvent::Exited,
            _ => anyhow::bail!("files needs a phase: enter, over, drop or leave"),
        }),
        "touch" => PlatformInput::Touch(TouchEvent {
            id: TouchId(event["id"].as_u64().unwrap_or(1)), phase: phase(event)?, position: at()?,
            predicted_position: None, force: None, modifiers, braking: false,
        }),
        "mods" => PlatformInput::ModifiersChanged(ModifiersChangedEvent { modifiers, capslock: Default::default() }),
        "key" => {
            let keystroke = Keystroke {
                modifiers,
                key: event["key"].as_str().context("key needs a name")?.to_owned(),
                key_char: event["char"].as_str().map(str::to_owned),
                ..Default::default()
            };
            win.dispatch_keystroke(keystroke.clone(), cx);
            PlatformInput::KeyUp(KeyUpEvent { keystroke })
        }
        other => bail!("no input named {other:?}"),
    };
    // Most cases send logical GPUI buttons, including Ctrl-left on links.
    if event["macos_control_click"] == true {
        win.dispatch_test_input(sent, cx);
    } else {
        win.dispatch_event(sent, cx);
    }
    Ok(())
}
