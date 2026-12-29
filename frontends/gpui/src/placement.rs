//! Keep normal window geometry in display-relative logical pixels.
use super::*;
use anyhow::Context as _;
use graffitty_client_config::remembered;
use serde::{Deserialize, Serialize};

/// Convert platform window bounds to the coordinate system shared by all displays.
pub(super) fn desktop_window_bounds(win: &Window, cx: &App) -> Bounds<Pixels> {
    let mut bounds = win.bounds();
    if let Some(display) = win.display(cx) {
        bounds.origin = display.desktop_bounds().origin + (bounds.origin - display.bounds().origin);
    }
    bounds
}

/// Furthest reachable origin for a window whose size already fits the display.
pub(super) fn last_origin(display: Bounds<Pixels>, size: Size<Pixels>) -> Point<Pixels> {
    // Subtract the sizes first. Adding a fractional origin to a large width
    // before subtracting can round the upper clamp bound below the origin.
    point(display.left() + (display.size.width - size.width),
          display.top() + (display.size.height - size.height))
}

/// Where a window goes to stay inside a display's `usable` area, shrunk only
/// when it is larger. `None` while the display reports no usable area.
#[cfg(any(test, not(any(target_os = "android", target_os = "ios"))))]
fn reachable(bounds: Bounds<Pixels>, usable: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    if usable.size.width <= px(0.) || usable.size.height <= px(0.) {
        return None;
    }
    let size = bounds.size.min(&usable.size);
    let last = last_origin(usable, size);
    let origin = point(bounds.origin.x.clamp(usable.left(), last.x), bounds.origin.y.clamp(usable.top(), last.y));
    Some(Bounds::new(origin, size))
}

/// Keep surviving desktop windows reachable after a monitor is removed or rearranged.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) fn observe_displays(cx: &App) {
    cx.observe_displays(|event, cx| {
        if matches!(event, gpui::DisplayEvent::Changed { changes, .. } if !changes.contains(gpui::DisplayChanges::BOUNDS)) {
            return;
        }
        cx.defer(|cx| {
            for handle in cx.windows() {
                let _ = handle.update(cx, |_, window, cx| {
                    if !window.is_visible() || window.is_maximized() || window.is_fullscreen() { return }
                    let Some(display) = current_display(window, cx).or_else(|| cx.primary_display()) else { return };
                    let bounds = window.bounds();
                    let Some(fitted) = reachable(bounds, display.visible_bounds()) else { return };
                    if fitted.size != bounds.size { window.resize(fitted.size); }
                    if fitted.origin != bounds.origin { window.move_window_to(fitted.origin); }
                });
            }
        });
    }).detach();
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Placement {
    version: u32,
    rect: [f32; 4],
    workspace: String,
    tab: Option<u64>,
    docks: dock::Preferences,
}
#[derive(Clone)]
pub struct Saved {
    /// A window carried by the pointer opens hidden and leaves focus with its source.
    pub(super) carried: bool,
    drop_origin: Option<Point<Pixels>>,
    display: String,
    placement: Placement,
}

/// Secondary windows attach without owning the isolated server.
pub(super) struct Isolated;
impl gpui::Global for Isolated {}

pub(super) fn layout_path(cx: &App) -> Option<&std::path::Path> {
    if cx.has_global::<Isolated>() {
        return None;
    }
    cx.try_global::<commands::RememberedFile>()?.0.as_deref()
}

/// The app-wide panel layout, as last saved.
pub(super) fn saved_docks(cx: &App) -> Option<crate::dock::Preferences> {
    graffitty_client_config::remembered::Layout::read(layout_path(cx)?).docks?.try_into().ok()
}

/// Tab IDs are server-local. Keep descriptor paths out of the settings file.
fn window_key(descriptor: &std::path::Path, display: &str) -> String {
    use sha2::{Digest, Sha256};
    let server = Sha256::digest(descriptor.as_os_str().as_encoded_bytes());
    let hash: String = server.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{display}-{hash}")
}

impl Saved {
    pub fn load(layout: &remembered::Layout, connection: &Connection, d: &dyn PlatformDisplay) -> Option<Self> {
        let display = d.uuid().ok()?.to_string();
        if connection.owns_server() {
            return None;
        }
        let key = window_key(&connection.descriptor, &display);
        let placement: Placement = layout.windows.get(&key)?.clone().try_into().ok()?;
        if placement.version != 1
            || !placement.rect.iter().all(|v| v.is_finite())
            || placement.rect[2] <= 0.
            || placement.rect[3] <= 0.
        {
            return None;
        }
        Some(Self { display, placement, drop_origin: None, carried: false })
    }
    pub fn restore_controls(&self, ui: &mut Desktop, docks: Option<&dock::Preferences>, win: &Window, cx: &mut Context<Desktop>) {
        ui.restore_docks(docks.unwrap_or(&self.placement.docks), win, cx);
        ui.sync_touch_layout(win, cx);
    }

    pub fn bounds(&self, display: Bounds<Pixels>) -> Bounds<Pixels> {
        let [x, y, w, h] = self.placement.rect;
        let size = size(px(w), px(h)).min(&display.size);
        let offset = point(
            px(x).max(px(0.)).min(display.size.width - size.width),
            px(y).max(px(0.)).min(display.size.height - size.height),
        );
        Bounds::new(display.origin + self.drop_origin.unwrap_or(offset), size)
    }
    pub fn tab(&self, workspace: &str) -> Option<u64> {
        (self.placement.workspace == workspace)
            .then_some(self.placement.tab)
            .flatten()
    }
    pub fn capture(ui: &Desktop, win: &Window, cx: &App) -> Option<Self> {
        let display = current_display(win, cx)?;
        let display_id = display.uuid().ok()?.to_string();
        let bounds = win.window_bounds().get_bounds();
        let relative = bounds.origin - display.bounds().origin;
        let rect = [
            relative.x.into(),
            relative.y.into(),
            bounds.size.width.into(),
            bounds.size.height.into(),
        ];
        Some(Self {
            carried: false,
            drop_origin: None,
            display: display_id,
            placement: Placement {
                version: 1,
                rect,
                workspace: ui.workspace.clone(),
                tab: ui.tab,
                docks: ui.docks.preferences(),
            },
        })
    }
}

pub(super) fn peer_bounds(area: Bounds<Pixels>) -> Bounds<Pixels> {
    let extent = size(
        (area.size.width * 0.8).max(px(480.)).min(area.size.width),
        (area.size.height * 0.8).max(px(300.)).min(area.size.height),
    );
    Bounds::new(area.origin + point((area.size.width - extent.width) * 0.5, (area.size.height - extent.height) * 0.5), extent)
}

#[core::prelude::v1::test]
fn peer_centers_inside_usable_display() {
    let area = Bounds::new(point(px(-1000.), px(20.)), size(px(1000.), px(800.)));
    assert_eq!(peer_bounds(area), Bounds::new(point(px(-900.), px(100.)), size(px(800.), px(640.))));
    let small = Bounds::new(area.origin, size(px(320.), px(200.)));
    assert_eq!(peer_bounds(small), small);
}

/// A dock edit updates both snapshots together. Closing a different window
/// must not replace the app-wide docks with that window's older layout.
pub(super) fn store(ui: &mut Desktop, cx: &App, docks_changed: bool) -> Result<()> {
    if ui.remote_peer_pending || ui.monitor.as_ref().is_some_and(|m| !m.is_primary(ui.host_window)) {
        return Ok(());
    }
    let Some(path) = layout_path(cx) else {
        return Ok(());
    };
    let prefs = ui.docks.preferences();
    let docks = docks_changed.then(|| toml::Value::try_from(&prefs)).transpose()?;
    let key;
    let window = if let Some(saved) = ui.placement.as_mut() && !ui.connection.owns_server() {
        saved.placement.workspace.clone_from(&ui.workspace);
        saved.placement.tab = ui.tab;
        saved.placement.docks = prefs;
        key = window_key(&ui.connection.descriptor, &saved.display);
        Some((key.as_str(), toml::Value::try_from(&saved.placement)?))
    } else {
        None
    };
    if docks.is_none() && window.is_none() {
        return Ok(());
    }
    remembered::save_layout(path, docks, window).map_err(Into::into)
}

#[derive(Clone)]
pub(super) enum RemoteWindow {
    Monitor(async_channel::Sender<WindowHandle<Desktop>>),
    Detach { saved: Rc<Saved>, panes: Vec<u64>, preview: Option<tab_preview::Handoff> },
}

impl RemoteWindow {
    pub(super) fn placement(&self) -> Option<Saved> {
        match self {
            Self::Monitor(_) => None,
            Self::Detach { saved, .. } => Some((**saved).clone()),
        }
    }

    pub(super) fn current(&self) -> bool {
        match self {
            Self::Monitor(sender) => !sender.is_closed(),
            _ => true,
        }
    }
}

/// Grab offset from the detached window's top-left, in points.
/// A native preview's grab is already in points and matches its window origin.
fn detach_grab_points(
    preview_grab: Option<Point<Pixels>>,
    tab_press_grab: Option<Point<Pixels>>,
    units: f32,
) -> Point<Pixels> {
    preview_grab.unwrap_or_else(|| tab_press_grab.unwrap_or(point(px(20.), px(0.))) * units)
}

impl Desktop {
    pub fn detach_tab(
        &mut self,
        tab: u64,
        position: Option<Point<Pixels>>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview = position.and_then(|_| self.take_preview(cx));
        self.detach_tab_with_preview(tab, position, preview, win, cx);
    }

    pub(crate) fn detach_tab_with_preview(
        &mut self,
        tab: u64,
        position: Option<Point<Pixels>>,
        preview: Option<tab_preview::Handoff>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let press = self.tab_press.as_ref().map(|press| press.detached_grab);
        self.detach_released_tab(tab, position, preview, press, win, cx);
    }

    /// [`Self::detach_tab_with_preview`] with the tab press's grab kept from
    /// the release. A tear-off after a Sessions preview runs once this window
    /// shows the tab's own session again, after the press is gone.
    pub(crate) fn detach_released_tab(
        &mut self,
        tab: u64,
        position: Option<Point<Pixels>>,
        preview: Option<tab_preview::Handoff>,
        press: Option<Point<Pixels>>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.tabs.contains_key(&tab) {
            return;
        }
        let units = 1. / win.logical_units_per_point();
        let grab = detach_grab_points(preview.as_ref().map(|handoff| handoff.grab), press, units);
        // TerminalApplication.detach_workspace: the only tab already has its
        // own window, so that window comes forward instead.
        if self.monitor.is_none() && self.visible_tabs().len() < 2 {
            match position {
                // Dropped elsewhere: the window moves so the grabbed point of
                // its tab lands under the pointer.
                Some(pointer) => {
                    let origin = win.bounds().origin + pointer * units - grab;
                    win.move_window_to(origin);
                }
                None => win.activate_window(),
            }
            return;
        }
        let Some((saved, display)) = self.detach_placement(tab, position, Some(grab), win, cx) else {
            return;
        };
        let panes = self.tab_pane_ids(tab);
        let workspace = self.workspace.clone();
        let generation = self.connection_generation;
        let source = cx.weak_entity();
        win.defer(cx, move |_, cx| {
            let _ = source.update(cx, |ui, cx| {
                if generation != ui.connection_generation || workspace != ui.workspace
                    || !ui.state.tabs.contains_key(&tab) || ui.tab_pane_ids(tab) != panes
                {
                    return;
                }
                let result = (|| -> Result<()> {
                    if ui.connection.client.is_remote() {
                        return ui.open_remote_sibling(
                            display,
                            RemoteWindow::Detach { saved: Rc::new(saved), panes, preview },
                            cx,
                        );
                    }
                    let window = ui.new_window_at(Some(display), Some(saved), cx)?;
                    ui.finish_tab_detach(tab, window, preview, cx).inspect_err(|_| {
                        let _ = window.update(cx, |child, win, _| {
                            child.placement = None;
                            win.remove_window();
                        });
                    })
                })();
                ui.result(result, cx);
            });
        });
    }

    /// Where a torn-off tab's window opens: the source window's size with
    /// the grabbed point under `position` (logical pixels in `win`), or a
    /// cascade step from the source without a pointer. `grab` is in points;
    /// without it the tab press decides.
    pub(crate) fn detach_placement(
        &self,
        tab: u64,
        position: Option<Point<Pixels>>,
        grab: Option<Point<Pixels>>,
        win: &Window,
        cx: &App,
    ) -> Option<(Saved, DisplayId)> {
        let mut saved = Saved::capture(self, win, cx)?;
        let source_display = current_display(win, cx)?;
        let display = if let Some(pointer) = position {
            let units = 1. / win.logical_units_per_point();
            let grab = detach_grab_points(grab, self.tab_press.as_ref().map(|press| press.detached_grab), units);
            let local = pointer * units;
            let (display, offset) = drop_display(win, local, cx).unwrap_or_else(|| {
                let desktop = desktop_window_bounds(win, cx).origin + local;
                let display = cx.displays().into_iter().find(|d| d.desktop_bounds().contains(&desktop)).unwrap_or(source_display);
                let offset = desktop - display.desktop_bounds().origin;
                (display, offset)
            });
            saved.drop_origin = Some(offset - grab);
            display
        } else {
            saved.placement.rect[0] += 28.;
            saved.placement.rect[1] += 48.;
            source_display
        };
        saved.placement.tab = Some(tab);
        Some((saved, display.id()))
    }

    pub(super) fn attach_remote_sibling(
        &mut self, workspace: String, plan: RemoteWindow, source: WeakEntity<Desktop>, source_generation: u64,
        cx: &mut Context<Self>,
    ) {
        let window = self.host_window.downcast::<Desktop>().expect("desktop root");
        self.remote_peer_pending = matches!(plan, RemoteWindow::Monitor(_));
        let generation = self.connection_generation;
        let ticket = self.send_workspace_request(json!({"type":"session_switch", "name":workspace}));
        cx.spawn(async move |child, cx| {
            let reply = match ticket {
                Ok(ticket) => Desktop::await_client_reply(&child, generation, ticket, cx).await,
                Err(error) => Some(Err(error)),
            };
            cx.update(|cx| {
                let Some(child) = child.upgrade() else { return };
                if child.read(cx).connection_generation != generation { return; }
                let result = (|| -> Result<()> {
                    let reply = reply.ok_or_else(|| anyhow::anyhow!("Timed out attaching the remote window"))??;
                    anyhow::ensure!(reply["id"].as_str() == Some(&workspace) && child.read(cx).workspace == workspace,
                        "Remote window did not attach to its source session");
                    let owner = source.upgrade().ok_or_else(|| anyhow::anyhow!("Source window closed"))?;
                    owner.update(cx, |ui, cx| {
                        anyhow::ensure!(ui.connection_generation == source_generation && ui.workspace == workspace && plan.current(),
                            "Source session or arrangement changed");
                        match plan {
                            RemoteWindow::Detach { saved, panes, preview } => {
                                let tab = saved.tab(&workspace).context("Missing detached tab")?;
                                let visible = ui.visible_tabs();
                                anyhow::ensure!(visible.len() >= 2 && visible.contains(&tab) && ui.tab_pane_ids(tab) == panes, "Detached tab is no longer in its source window");
                                ui.finish_tab_detach(tab, window, preview, cx)
                            }
                            RemoteWindow::Monitor(sender) => sender.try_send(window)
                                .map_err(|_| anyhow::anyhow!("Monitor arrangement was cancelled")),
                        }
                    })
                })();
                if let Err(error) = result {
                    let _ = window.update(cx, |_, win, _| win.remove_window());
                    let _ = source.update(cx, |ui, cx| ui.result(Err(error), cx));
                }
            });
        }).detach();
    }

    /// Move the detached tab's session into `window`, which already shows
    /// the source session (a fresh window, or the live tear-off window).
    pub(crate) fn finish_tab_detach(
        &mut self,
        tab: u64,
        window: WindowHandle<Desktop>,
        preview: Option<tab_preview::Handoff>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.linked_chromium(tab) {
            self.split_presentation(tab, window, cx)?;
            window.update(cx, |child, _, _| child.tab_strip.tear_tab = None)?;
            if let Some(preview) = preview {
                preview.until_ready(window, tab, cx);
            }
            return Ok(());
        }
        let selection = (self.tab, self.pane);
        let released = self.release_transferred_tab(tab)?;
        let source = cx.weak_entity();
        let started = window.update(cx, |child, _, _| -> Result<()> {
            child.select(None)?;
            child.browser_input.clear();
            child.pending_pane_focus = None;
            for &id in &released {
                child.connection.client.drop_ime_input(SessionId(id));
            }
            let panes: Vec<_> = released.iter().copied().map(pane_id::address).collect();
            let ticket = child.send_workspace_request(json!({
                "type":"session_transfer", "tab":tab, "source":self.workspace,
                "expected_move":{"tab":tab, "panes":panes}
            }))?;
            child.detach_transfer = Some(DetachRequest::Transfer {
                ticket,
                source: Some((source, released.clone())),
            });
            Ok(())
        });
        if let Err(error) = started.and_then(|result| result) {
            self.undo_transfer_release(&released, selection)?;
            return Err(error);
        }
        if let Some(preview) = preview {
            preview.until_ready(window, tab, cx);
        }
        Ok(())
    }
}

/// A checkpoint window's frame, ready for `WindowOptions`: the display it
/// opens on and its `window_bounds` in GPUI's global logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CheckpointFrame<D> {
    pub display: D,
    pub window: WindowBounds,
}

#[derive(Clone, Copy)]
pub(crate) struct CheckpointDisplay<D> {
    pub id: D,
    pub visible: Bounds<Pixels>,
    /// macOS windows use local points even when their screen has a global origin.
    pub offset: Point<Pixels>,
    /// Windows needs device pixels to disambiguate overlapping logical screens.
    pub dpi: Option<f32>,
}

/// Choose the screen in the saved coordinate space, then fit the restore
/// bounds in that screen's window coordinates. The primary screen comes first.
pub(crate) fn checkpoint_frame<D: Copy>(saved: &serde_json::Value, displays: &[CheckpointDisplay<D>]) -> Option<CheckpointFrame<D>> {
    let number = |key: &str, i: usize| saved[key].get(i)?.as_f64().map(|v| v as f32).filter(|v| v.is_finite());
    let scale = saved["scale_factor"].as_f64().unwrap_or(1.) as f32;
    if !scale.is_finite() || scale <= 0. { return None; }
    let (w, h) = (number("size", 0)? / scale, number("size", 1)? / scale);
    if w <= 0. || h <= 0. {
        return None;
    }
    let (x, y) = (number("position", 0).unwrap_or(0.) / scale, number("position", 1).unwrap_or(0.) / scale);
    if ![x, y, w, h].into_iter().all(f32::is_finite) { return None; }
    let frame = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let desktop = |screen: &CheckpointDisplay<D>| {
        let mut area = screen.visible;
        area.origin += screen.offset;
        area.map(|value| value * (screen.dpi.unwrap_or(scale) / scale))
    };
    let overlap = |screen: &CheckpointDisplay<D>| {
        let shared = desktop(screen).intersect(&frame);
        f32::from(shared.size.width).max(0.) * f32::from(shared.size.height).max(0.)
    };
    let screen = displays.iter().find(|screen| desktop(screen).contains(&frame.center()))
        .or_else(|| displays.iter().filter(|d| overlap(d) > 0.).max_by(|a, b| overlap(a).total_cmp(&overlap(b))))
        .or_else(|| displays.first())?;
    let display = screen.id;
    let area = screen.visible;
    let mut frame = frame;
    frame.origin = frame.origin * (scale / screen.dpi.unwrap_or(scale)) - screen.offset;
    let fitted = frame.size.min(&area.size);
    let last = last_origin(area, fitted);
    let origin = point(frame.origin.x.clamp(area.left(), last.x), frame.origin.y.clamp(area.top(), last.y));
    let bounds = Bounds::new(origin, fitted);
    let window = match saved["mode"].as_i64().unwrap_or(0) {
        2 => WindowBounds::Maximized(bounds),
        3 | 4 => WindowBounds::Fullscreen(bounds),
        _ => WindowBounds::Windowed(bounds),
    };
    Some(CheckpointFrame { display, window })
}

/// CoreGraphics reports a connected display before AppKit can place windows on it.
#[cfg(target_os = "macos")]
pub fn finish_open(
    handle: WindowHandle<Desktop>,
    display: DisplayId,
    bounds: Bounds<Pixels>,
    cx: &mut App,
) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "C" {
        fn gft_place_on_display(
            view: *mut std::ffi::c_void,
            id: u32,
            x: f64,
            y: f64,
            width: f64,
            height: f64,
        );
    }
    cx.spawn(async move |cx| {
        for _ in 0..20 {
            let done = handle.update(cx, |_, win, cx| {
                if current_display(win, cx).is_some_and(|d| d.id() == display)
                    || cx.find_display(display).is_none()
                {
                    return true;
                }
                let Ok(handle) = HasWindowHandle::window_handle(win) else {
                    return true;
                };
                let RawWindowHandle::AppKit(view) = handle.as_raw() else {
                    return true;
                };
                // macOS display ids are 32-bit CGDirectDisplayIDs.
                let Ok(display_id) = u32::try_from(u64::from(display)) else {
                    return true;
                };
                unsafe {
                    gft_place_on_display(
                        view.ns_view.as_ptr(),
                        display_id,
                        f32::from(bounds.origin.x).into(),
                        f32::from(bounds.origin.y).into(),
                        f32::from(bounds.size.width).into(),
                        f32::from(bounds.size.height).into(),
                    );
                }
                // AppKit can move the window asynchronously. Check its actual
                // screen on the next tick, even when setFrame succeeded.
                false
            });
            if !matches!(done, Ok(false)) {
                break;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
        }
    })
    .detach();
}

/// Resolve the display used to load saved placement: an explicit target or
/// sibling display (when still connected), else the replaced window's current
/// display, else the primary display.
pub(super) fn placement_display<D: Copy, S>(
    explicit: Option<D>,
    sibling: Option<D>,
    replaced: Option<(D, S)>,
    mut find: impl FnMut(D) -> Option<S>,
    primary: impl FnOnce() -> Option<S>,
) -> (Option<D>, Option<S>) {
    let replaced_id = replaced.as_ref().map(|(id, _)| *id);
    if let Some(id) = explicit.or(sibling).or(replaced_id)
        && let Some(screen) = find(id)
    {
        return (Some(id), Some(screen));
    }
    (None, replaced.map(|(_, screen)| screen).or_else(primary))
}

/// AppKit can change the associated screen without moving or resizing the
/// window. GPUI refreshes its cached display ID on geometry notifications.
pub fn current_display(win: &Window, cx: &App) -> Option<Rc<dyn PlatformDisplay>> {
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        unsafe extern "C" {
            fn gft_window_display(view: *mut std::ffi::c_void) -> u32;
        }
        if let Ok(handle) = HasWindowHandle::window_handle(win)
            && let RawWindowHandle::AppKit(view) = handle.as_raw()
        {
            let id = unsafe { gft_window_display(view.ns_view.as_ptr()) };
            return cx.displays().into_iter().find(|d| u64::from(d.id()) == u64::from(id));
        }
    }
    win.display(cx)
}

/// Return the screen containing the release point and its top-left-relative position.
fn drop_display(win: &Window, local: Point<Pixels>, cx: &App) -> Option<(Rc<dyn PlatformDisplay>, Point<Pixels>)> {
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(win).ok()?.as_raw() else { return None };
        unsafe extern "C" {
            fn gft_tab_drop_display(view: *mut std::ffi::c_void, x: f64, y: f64, dx: *mut f64, dy: *mut f64) -> u32;
        }
        let (mut x, mut y) = (0., 0.);
        let id = unsafe { gft_tab_drop_display(view.ns_view.as_ptr(), f32::from(local.x).into(), f32::from(local.y).into(), &mut x, &mut y) };
        let display = cx.displays().into_iter().find(|d| u64::from(d.id()) == u64::from(id))?;
        Some((display, point(px(x as f32), px(y as f32))))
    }
    #[cfg(not(target_os = "macos"))]
    { let _ = (win, local, cx); None }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, CheckpointFrame, WindowBounds, checkpoint_frame, detach_grab_points, last_origin, point, px, size};
    use serde_json::json;

    /// A second display goes away: its windows come back onto the one left.
    #[test]
    fn a_window_from_a_removed_display_comes_back_whole() {
        let area = |x: f32, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        // The menu bar takes 25 points of the display that is left.
        let left = area(0., 25., 1440., 875.);
        for (window, expected) in [
            // It was on a display to the right, to the left, above and below.
            (area(2000., 200., 900., 600.), area(540., 200., 900., 600.)),
            (area(-1500., 200., 900., 600.), area(0., 200., 900., 600.)),
            (area(100., -900., 900., 600.), area(100., 25., 900., 600.)),
            (area(100., 1400., 900., 600.), area(100., 300., 900., 600.)),
            // Larger than the display: it shrinks to fit.
            (area(1600., 0., 2560., 1400.), left),
            (area(1600., 100., 2560., 600.), area(0., 100., 1440., 600.)),
            // Already in reach: nothing moves.
            (area(200., 100., 900., 600.), area(200., 100., 900., 600.)),
        ] {
            let fitted = super::reachable(window, left).unwrap();
            assert_eq!(fitted, expected, "{window:?}");
            assert_eq!(super::reachable(fitted, left), Some(fitted), "a second notice moves nothing");
        }
        // A display that is still waking reports no area. Windows stay put.
        assert_eq!(super::reachable(area(2000., 0., 900., 600.), area(0., 0., 0., 0.)), None);
    }

    #[test]
    fn one_display_separates_local_and_remote_tabs() {
        let local = super::window_key("local/server.json".as_ref(), "display");
        let remote = super::window_key("remote/server.json".as_ref(), "display");
        assert_ne!(local, remote);
        assert!(!remote.contains("server.json"));
    }

    #[test]
    fn remembered_layout_round_trips_real_docks_and_window() {
        use super::{Placement, dock, remembered};
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let docks = dock::DockLayout::new(&settings, false).preferences();
        let placement = Placement {
            version: 1, workspace: "workspace".into(), rect: [5., 12.5, 720., 520.],
            tab: Some(42), docks,
        };
        remembered::save_layout(
            &path, Some(toml::Value::try_from(&placement.docks).unwrap()),
            Some(("display", toml::Value::try_from(&placement).unwrap())),
        ).unwrap();
        remembered::remember_effects_profile(&path, "off").unwrap();
        let layout = remembered::Layout::read(&path);
        let restored: Placement = layout.windows["display"].clone().try_into().unwrap();
        let global: dock::Preferences = layout.docks.unwrap().try_into().unwrap();
        assert_eq!(json!(restored), json!(placement));
        assert_eq!(json!(global), json!(placement.docks));
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<gpui::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// Two displays side by side: a Retina primary and one to its right.
    const LEFT: u8 = 1;
    const RIGHT: u8 = 2;
    fn displays() -> [super::CheckpointDisplay<u8>; 2] {
        [super::CheckpointDisplay { id: LEFT, visible: rect(0., 25., 1440., 875.), offset: Default::default(), dpi: None },
         super::CheckpointDisplay { id: RIGHT, visible: rect(1440., 0., 1920., 1080.), offset: Default::default(), dpi: None }]
    }

    #[test]
    fn a_secondary_screen_opens_in_its_own_coordinates() {
        let mut screens = displays();
        screens[1].visible.origin = Default::default();
        screens[1].offset = point(px(1440.), px(0.));
        let saved = json!({"position":[3000,100], "size":[1600,1000], "scale_factor":2});
        let frame = checkpoint_frame(&saved, &screens).unwrap();
        assert_eq!(frame.display, RIGHT);
        assert_eq!(frame.window.get_bounds(), rect(60.,50.,800.,500.));
    }

    #[test]
    fn differing_windows_dpi_does_not_overlap_displays() {
        let mut screens = displays();
        screens[0].visible = rect(0.,0.,1920.,1080.);
        screens[0].dpi = Some(1.);
        screens[1].visible = rect(960.,0.,1920.,1080.);
        screens[1].dpi = Some(2.);
        let saved = json!({"position":[2200,100], "size":[1600,1000], "scale_factor":2});
        let frame = checkpoint_frame(&saved, &screens).unwrap();
        assert_eq!(frame.display, RIGHT);
        assert_eq!(frame.window.get_bounds(), rect(1100.,50.,800.,500.));
    }

    /// `checkpoint_window` saved logical bounds times the scale; they come back as logical bounds.
    #[test]
    fn a_saved_frame_returns_in_logical_pixels_on_its_display() {
        let saved = json!({"position": [200., 100.], "size": [1600., 1000.], "scale_factor": 2., "mode": 0});
        assert_eq!(
            checkpoint_frame(&saved, &displays()),
            Some(CheckpointFrame { display: LEFT, window: WindowBounds::Windowed(rect(100., 50., 800., 500.)) })
        );
        // Its centre on the second display picks that display.
        let saved = json!({"position": [3200., 400.], "size": [1600., 1000.], "scale_factor": 2., "mode": 0});
        assert_eq!(checkpoint_frame(&saved, &displays()).unwrap().display, RIGHT);
        // A Graffitty checkpoint at scale 1 reads the same way.
        let saved = json!({"position": [1500., 100.], "size": [800., 600.], "mode": 0});
        assert_eq!(
            checkpoint_frame(&saved, &displays()),
            Some(CheckpointFrame { display: RIGHT, window: WindowBounds::Windowed(rect(1500., 100., 800., 600.)) })
        );
    }

    #[test]
    fn modes_follow_reference_window_mode() {
        let frame = |mode| checkpoint_frame(&json!({"position": [0, 50], "size": [800, 600], "mode": mode}), &displays()).unwrap().window;
        let bounds = rect(0., 50., 800., 600.);
        assert_eq!(frame(json!(0)), WindowBounds::Windowed(bounds));
        assert_eq!(frame(json!(1)), WindowBounds::Windowed(bounds), "minimized reopens windowed");
        assert_eq!(frame(json!(2)), WindowBounds::Maximized(bounds));
        assert_eq!(frame(json!(3)), WindowBounds::Fullscreen(bounds));
        assert_eq!(frame(json!(4)), WindowBounds::Fullscreen(bounds));
        assert_eq!(frame(json!("2")), WindowBounds::Windowed(bounds), "not a number: windowed");
    }

    /// A frame off every display, or too large, opens whole on a display.
    #[test]
    fn an_unreachable_frame_is_clamped_onto_a_display() {
        let off = json!({"position": [-5000., -5000.], "size": [800., 600.], "mode": 0});
        assert_eq!(
            checkpoint_frame(&off, &displays()),
            Some(CheckpointFrame { display: LEFT, window: WindowBounds::Windowed(rect(0., 25., 800., 600.)) })
        );
        // Mostly on the right display, centre in neither: the larger overlap wins.
        let wide = json!({"position": [1400., -900.], "size": [1000., 1000.], "mode": 0});
        assert_eq!(checkpoint_frame(&wide, &displays()).unwrap().display, RIGHT);
        // Larger than every display: the most covered one, filled.
        let huge = json!({"position": [0., 0.], "size": [9000., 9000.], "mode": 2});
        assert_eq!(
            checkpoint_frame(&huge, &displays()),
            Some(CheckpointFrame { display: RIGHT, window: WindowBounds::Maximized(rect(1440., 0., 1920., 1080.)) })
        );
    }

    #[test]
    fn an_unusable_frame_is_skipped() {
        for saved in [json!({}), json!({"size":[800,600],"scale_factor":1e-40}), json!({"size": [0, 600]}), json!({"size": [800]}), json!({"size": ["800", 600]})] {
            assert_eq!(checkpoint_frame(&saved, &displays()), None, "{saved}");
        }
        assert_eq!(checkpoint_frame::<u8>(&json!({"size": [800, 600]}), &[]), None, "no display");
        // A missing position starts at the display's corner.
        assert_eq!(
            checkpoint_frame(&json!({"size": [800, 600]}), &displays()).unwrap().window,
            WindowBounds::Windowed(rect(0., 25., 800., 600.))
        );
    }

    #[test]
    fn full_size_window_can_land_on_a_fractional_display_origin() {
        let display = Bounds::new(point(px(0.1), px(0.2)), size(px(1000.), px(700.)));
        assert_eq!(last_origin(display, display.size), display.origin);
    }

    #[test]
    fn detach_grab_uses_preview_points_directly_and_scales_logical_fallbacks() {
        // Preview grab is already in points: must not be scaled by `units` again.
        assert_eq!(
            detach_grab_points(Some(point(px(36.), px(18.))), Some(point(px(120.), px(16.))), 0.5),
            point(px(36.), px(18.)),
        );
        // Without a preview, logical tab press grab scales into points.
        assert_eq!(
            detach_grab_points(None, Some(point(px(120.), px(16.))), 0.5),
            point(px(60.), px(8.)),
        );
        // Without either (e.g. pane detach on a platform without native preview), default fallback scales.
        assert_eq!(
            detach_grab_points(None, None, 0.5),
            point(px(10.), px(0.)),
        );
    }

    #[test]
    fn in_place_swap_uses_replaced_window_display_before_primary() {
        let find = |id| match id {
            LEFT => Some("primary"),
            RIGHT => Some("secondary"),
            _ => None,
        };
        assert_eq!(
            super::placement_display(None, None, Some((RIGHT, "secondary")), find, || Some("primary")),
            (Some(RIGHT), Some("secondary")),
        );
        // Even if display lookup misses the replaced screen, keep its handle over primary.
        assert_eq!(
            super::placement_display(None, None, Some((3u8, "detached")), find, || Some("primary")),
            (None, Some("detached")),
        );
        // Explicit and sibling displays still take precedence; absent all, fall back to primary.
        assert_eq!(
            super::placement_display(Some(LEFT), Some(RIGHT), Some((RIGHT, "secondary")), find, || Some("primary")),
            (Some(LEFT), Some("primary")),
        );
        assert_eq!(
            super::placement_display(None, Some(RIGHT), None, find, || Some("primary")),
            (Some(RIGHT), Some("secondary")),
        );
        assert_eq!(
            super::placement_display::<u8, _>(None, None, None, find, || Some("primary")),
            (None, Some("primary")),
        );
    }

    /// Negative-origin fractional-DPI monitors (`1.25`, `1.5`, `1.75` at `(-1920,
    /// -90)`): restoring a saved frame picks the negative-origin display and
    /// preserves logical dimensions without drift.
    #[test]
    fn negative_origin_display_preserves_fractional_dpi_geometry() {
        for scale in [1.25_f32, 1.5, 1.75] {
            let pos_x = -1920. + 7. * scale;
            let pos_y = -90. + 3. * scale;
            let saved = json!({
                "position": [pos_x, pos_y],
                "size": [533. * scale, 900. * scale],
                "scale_factor": scale,
                "mode": 0
            });
            for (left_dpi, right_dpi) in [(None, None), (Some(scale), Some(1.))] {
                let screens = [
                    super::CheckpointDisplay {
                        id: LEFT,
                        visible: rect(-1920. / scale, -90. / scale, 2560. / scale, 1800. / scale),
                        offset: Default::default(),
                        dpi: left_dpi,
                    },
                    super::CheckpointDisplay {
                        id: RIGHT,
                        visible: rect(0., 0., 1920., 1080.),
                        offset: Default::default(),
                        dpi: right_dpi,
                    },
                ];
                let frame = checkpoint_frame(&saved, &screens)
                    .expect("restore on negative-origin fractional display");
                assert_eq!(frame.display, LEFT, "scale={scale} left_dpi={left_dpi:?}");
                let bounds = frame.window.get_bounds();
                assert_eq!(bounds.size, size(px(533.), px(900.)), "scale={scale}");
                assert!(
                    (f32::from(bounds.origin.x) * scale - pos_x).abs() < 1e-3,
                    "x drift at scale={scale}: got {} vs {pos_x}",
                    f32::from(bounds.origin.x) * scale
                );
                assert!(
                    (f32::from(bounds.origin.y) * scale - pos_y).abs() < 1e-3,
                    "y drift at scale={scale}: got {} vs {pos_y}",
                    f32::from(bounds.origin.y) * scale
                );
            }
        }
    }
}
