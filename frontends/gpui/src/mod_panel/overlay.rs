//! In-window (`dialog`, `popup`) and native-window (`window`) mod overlays
//! opened via `openOverlay` / `closeOverlay`.
use super::*;

pub(super) use graffitty_client_core::overlay_layout::{MIN_OVERLAY_SIZE, OverlayKind, place_in_viewport, resolved_size, scaled_size};

/// Effective presentation kind on this platform/input mode.
/// Touch screens and mobile platforms show one GPUI window at a time, so
/// `window` overlays present as in-window dialogs instead.
pub(super) fn effective_overlay_kind(kind: OverlayKind, touch_enabled: bool) -> OverlayKind {
    graffitty_client_core::overlay_layout::effective_kind(kind, cfg!(any(target_os = "ios", target_os = "android")) || touch_enabled)
}

/// `run` actions that act on the workspace's focus or keys: from a native
/// overlay window they bring the desktop forward.
const WORKSPACE_FOCUS_RUNS: [&str; 3] = ["FocusAgent", "FocusPane", "TogglePrefix"];

fn positive_dimension(value: Option<&Value>) -> Option<f32> {
    value
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite() && *v > 0.)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct OverlaySpec {
    pub(super) mod_name: String,
    pub(super) kind: OverlayKind,
    pub(super) props: serde_json::Map<String, Value>,
    pub(super) width: Option<f32>,
    pub(super) height: Option<f32>,
    pub(super) title: Option<String>,
}

impl OverlaySpec {
    pub(super) fn parse(spec: &Value) -> Result<(Self, Option<String>), String> {
        let Some(mod_name) = spec.get("mod").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("openOverlay requires a non-empty `mod` name".into());
        };
        let (kind, warning) = match spec.get("kind").and_then(Value::as_str) {
            None | Some("dialog") => (OverlayKind::Dialog, None),
            Some("popup") => (OverlayKind::Popup, None),
            Some("window") => (OverlayKind::Window, None),
            Some(other) => (
                OverlayKind::Dialog,
                Some(format!("Unknown overlay kind `{other}`, falling back to dialog")),
            ),
        };
        let props = spec
            .get("props")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let width = positive_dimension(spec.get("width"));
        let height = positive_dimension(spec.get("height"));
        let title = props
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| spec.get("title").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        Ok((
            Self {
                mod_name: mod_name.to_owned(),
                kind,
                props,
                width,
                height,
                title,
            },
            warning,
        ))
    }
}

pub(super) struct OverlayEntry<W = WindowHandle<OverlayWindow>> {
    pub(super) id: String,
    /// The mod it shows; its overlays share one magnification.
    pub(super) mod_name: String,
    pub(super) copy: u64,
    pub(super) source: u64,
    pub(super) asset_root: Option<PathBuf>,
    pub(super) kind: OverlayKind,
    pub(super) base_props: serde_json::Map<String, Value>,
    pub(super) caller_width_prop: bool,
    pub(super) caller_height_prop: bool,
    pub(super) last_props: Option<Value>,
    pub(super) size: [f32; 2],
    pub(super) anchor: Option<[f32; 2]>,
    pub(super) bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) window: Option<W>,
    pub(super) window_pending: bool,
    pub(super) dirty: bool,
}

pub(super) struct OverlayStore<W = WindowHandle<OverlayWindow>> {
    entries: Vec<OverlayEntry<W>>,
    retired_windows: Vec<W>,
    last_live_signature: Option<u64>,
}

impl<W> Default for OverlayStore<W> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            retired_windows: Vec::new(),
            last_live_signature: None,
        }
    }
}

impl<W> OverlayStore<W> {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn has_copy(&self, copy: u64) -> bool {
        self.entries.iter().any(|entry| entry.copy == copy)
    }

    pub(super) fn is_window_copy(&self, copy: u64) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.copy == copy && entry.kind == OverlayKind::Window)
    }

    pub(super) fn has_window_overlays(&self) -> bool {
        self.entries.iter().any(|entry| entry.window.is_some())
    }

    pub(super) fn get(&self, id: &str) -> Option<&OverlayEntry<W>> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub(super) fn get_mut(&mut self, id: &str) -> Option<&mut OverlayEntry<W>> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    pub(super) fn is_pending_window(&self, id: &str, copy: u64) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id == id && entry.copy == copy && entry.window_pending)
    }

    pub(super) fn attach_window(&mut self, id: &str, copy: u64, handle: W) -> Result<(), W> {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.copy == copy && entry.kind == OverlayKind::Window)
        {
            if let Some(previous) = entry.window.replace(handle) {
                self.retired_windows.push(previous);
            }
            entry.window_pending = false;
            entry.dirty = false;
            Ok(())
        } else {
            Err(handle)
        }
    }

    pub(super) fn fallback_window_to_dialog(&mut self, id: &str, copy: u64) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.copy == copy)
        else {
            return false;
        };
        entry.kind = OverlayKind::Dialog;
        entry.window_pending = false;
        true
    }

    /// Inserts `entry` on top of the overlay stack. If an overlay with the same
    /// `id` already exists, retires it (and any descendants) first and returns
    /// all copy IDs to unload. When that replacement retired `entry`'s own
    /// source (the overlay itself or one of its descendants reopened its id),
    /// `entry` is retired too: an overlay never outlives its source.
    pub(super) fn insert(&mut self, entry: OverlayEntry<W>) -> Vec<u64> {
        let mut replaced = self.close_by_id(&entry.id);
        if replaced.contains(&entry.source) {
            replaced.push(entry.copy);
            if let Some(window) = entry.window {
                self.retired_windows.push(window);
            }
        } else {
            self.entries.push(entry);
        }
        replaced
    }

    /// Whether a pointer `run(name)` from `copy` returns keyboard focus to the
    /// desktop. A native overlay window keeps its own focus (its Escape closes
    /// it) unless the action needs the workspace's keys.
    pub(super) fn run_focuses_desktop(&self, copy: u64, name: &str) -> bool {
        !self.is_window_copy(copy) || WORKSPACE_FOCUS_RUNS.contains(&name)
    }

    /// Whether `copy` opened a native overlay window (opening or open),
    /// directly or through overlays of its own.
    fn opens_window(&self, copy: u64) -> bool {
        let mut sources = vec![copy];
        let mut cursor = 0;
        while cursor < sources.len() {
            let parent = sources[cursor];
            cursor += 1;
            for entry in &self.entries {
                if entry.source == parent && !sources.contains(&entry.copy) {
                    if entry.kind == OverlayKind::Window {
                        return true;
                    }
                    sources.push(entry.copy);
                }
            }
        }
        false
    }

    /// Removes the overlay matching `id` plus any descendants whose `source`
    /// points to a removed overlay copy. Returns all copy IDs to unload.
    pub(super) fn close_by_id(&mut self, id: &str) -> Vec<u64> {
        let Some(copy) = self.entries.iter().find(|entry| entry.id == id).map(|entry| entry.copy) else {
            return Vec::new();
        };
        self.remove_with_descendants(std::iter::once(copy))
    }

    /// Retires every overlay opened by `source_copy` (transitively). Returns
    /// all overlay copy IDs to unload.
    pub(super) fn retire_source(&mut self, source_copy: u64) -> Vec<u64> {
        let roots: Vec<u64> = self
            .entries
            .iter()
            .filter(|entry| entry.source == source_copy)
            .map(|entry| entry.copy)
            .collect();
        if roots.is_empty() {
            return Vec::new();
        }
        self.remove_with_descendants(roots)
    }

    /// Handles a native overlay window closing on its own (OS close button or
    /// Escape). Verifies `(id, copy)` identity so a stale release callback from
    /// a replaced overlay never closes a newer copy.
    pub(super) fn window_closed(&mut self, id: &str, copy: u64) -> Vec<u64> {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.copy == copy)
        else {
            return Vec::new();
        };
        // The window is already closing/released; do not queue it for remove_window.
        entry.window = None;
        entry.window_pending = false;
        self.remove_with_descendants(std::iter::once(copy))
    }

    /// Closes active `Popup` overlays (and any descendants) when the desktop
    /// loses focus, returning all copy IDs to unload. A popup that opened a
    /// native overlay window stays: on Linux the desktop's blur arrives before
    /// that window becomes active, and closing the popup would retire the
    /// window it just opened. A press outside the popup still closes both.
    pub(super) fn close_popups(&mut self) -> Vec<u64> {
        let roots: Vec<u64> = self
            .entries
            .iter()
            .filter(|entry| entry.kind == OverlayKind::Popup && !self.opens_window(entry.copy))
            .map(|entry| entry.copy)
            .collect();
        if roots.is_empty() {
            return Vec::new();
        }
        self.remove_with_descendants(roots)
    }

    /// Closes every active overlay (used when the parent `Desktop` closes).
    pub(super) fn close_all(&mut self) -> Vec<u64> {
        let mut copies = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            copies.push(entry.copy);
            if let Some(window) = entry.window {
                self.retired_windows.push(window);
            }
        }
        copies
    }

    fn remove_with_descendants(&mut self, roots: impl IntoIterator<Item = u64>) -> Vec<u64> {
        let mut removed_copies: Vec<u64> = roots.into_iter().collect();
        let mut cursor = 0;
        while cursor < removed_copies.len() {
            let parent = removed_copies[cursor];
            cursor += 1;
            for entry in &self.entries {
                if entry.source == parent && !removed_copies.contains(&entry.copy) {
                    removed_copies.push(entry.copy);
                }
            }
        }
        let mut remaining = Vec::with_capacity(self.entries.len());
        let mut unloaded = Vec::with_capacity(removed_copies.len());
        for entry in self.entries.drain(..) {
            if removed_copies.contains(&entry.copy) {
                unloaded.push(entry.copy);
                if let Some(window) = entry.window {
                    self.retired_windows.push(window);
                }
            } else {
                remaining.push(entry);
            }
        }
        self.entries = remaining;
        unloaded
    }

    pub(super) fn take_retired_windows(&mut self) -> Vec<W> {
        std::mem::take(&mut self.retired_windows)
    }

    pub(super) fn topmost_in_window(&self) -> Option<&OverlayEntry<W>> {
        self.entries.iter().rev().find(|entry| entry.kind != OverlayKind::Window)
    }

    pub(super) fn has_in_window_popup(&self) -> bool {
        self.entries.iter().any(|entry| entry.kind == OverlayKind::Popup)
    }

    pub(super) fn has_in_window_dialog(&self) -> bool {
        self.entries.iter().any(|entry| entry.kind == OverlayKind::Dialog)
    }

    /// Each in-window overlay, bottom to top, `scale` being its mod's magnification.
    pub(super) fn in_window_specs(&self, scale: impl Fn(&str) -> f32) -> Vec<(String, u64, OverlayKind, [f32; 2], Option<[f32; 2]>)> {
        self.entries
            .iter()
            .filter(|entry| entry.kind != OverlayKind::Window)
            .map(|entry| (entry.id.clone(), entry.copy, entry.kind, scaled_size(entry.size, scale(&entry.mod_name)), entry.anchor))
            .collect()
    }

    pub(super) fn mark_all_windows_dirty(&mut self) {
        for entry in &mut self.entries {
            if entry.window.is_some() {
                entry.dirty = true;
            }
        }
    }

    /// Marks native overlay windows dirty only when `signature` changed since
    /// the last sync, preventing idle repaint loops across windows.
    pub(super) fn mark_windows_dirty_if_signature_changed(&mut self, signature: u64) -> bool {
        if self.last_live_signature == Some(signature) {
            return false;
        }
        self.last_live_signature = Some(signature);
        if !self.has_window_overlays() {
            return false;
        }
        self.mark_all_windows_dirty();
        true
    }

    pub(super) fn take_windows_to_refresh(&mut self, host: &Mods) -> Vec<W>
    where
        W: Clone,
    {
        let mut out = Vec::new();
        for entry in &mut self.entries {
            let Some(handle) = entry.window.as_ref() else { continue };
            if entry.dirty || host.needs_frame(entry.copy) {
                entry.dirty = false;
                out.push(handle.clone());
            }
        }
        out
    }
}

impl OverlayStore<WindowHandle<OverlayWindow>> {
    pub(super) fn has_focused_window(&self, cx: &App) -> bool {
        let Some(active) = cx.active_window().map(|w| w.window_id()) else {
            return false;
        };
        self.entries
            .iter()
            .filter_map(|entry| entry.window.as_ref())
            .any(|handle| handle.window_id() == active)
    }
}

pub(crate) struct OverlayWindow {
    owner: WeakEntity<Desktop>,
    id: String,
    copy: u64,
    focus: FocusHandle,
}

impl OverlayWindow {
    fn new(
        owner: WeakEntity<Desktop>,
        id: String,
        copy: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.on_release(move |view: &mut Self, cx| {
            let owner = view.owner.clone();
            let id = view.id.clone();
            let copy = view.copy;
            cx.defer(move |cx| {
                let _ = owner.update(cx, |ui, cx| ui.overlay_window_closed(&id, copy, cx));
            });
        })
        .detach();
        Self { owner, id, copy, focus }
    }
}

fn overlay_window_escape_closes(key: &str, is_held: bool) -> bool {
    !is_held && key == "escape"
}

fn record_overlay_window_close_key(
    held: &mut std::collections::HashSet<String>,
    key: &str,
    is_held: bool,
) -> bool {
    overlay_window_escape_closes(key, is_held)
        && crate::palette::track_palette_close_key(held, key, false)
}

impl Render for OverlayWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let dimensions = [f32::from(vp.width).max(1.), f32::from(vp.height).max(1.)];
        let id = self.id.clone();
        let copy = self.copy;
        let owner = self.owner.clone();
        let (zoom_owner, zoom_id) = (owner.clone(), id.clone());
        let body = self.owner.update(cx, |ui, desktop_cx| {
            ui.tick_mods();
            let el = ui
                .render_overlay_window_body(&id, copy, dimensions, window, desktop_cx)
                .unwrap_or_else(|| div().size_full().into_any_element());
            ui.finish_overlay_window_frame(desktop_cx);
            el
        });
        let content = body.unwrap_or_else(|_| div().size_full().into_any_element());
        div()
            .size_full()
            .bg(rgb(0x202126))
            .text_size(px(13.))
            .text_color(rgb(0xe4e7ed))
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .on_key_down(move |e: &KeyDownEvent, window, cx| {
                if overlay_window_escape_closes(&e.keystroke.key, e.is_held) {
                    let _ = owner.update(cx, |ui, _| {
                        record_overlay_window_close_key(&mut ui.held, &e.keystroke.key, e.is_held);
                    });
                    cx.stop_propagation();
                    window.remove_window();
                    return;
                }
                let zoomed = zoom_owner.update(cx, |ui, cx| {
                    let direction = crate::dock::zoom_direction(&e.keystroke, &ui.settings.bindings)?;
                    let name = ui.mod_panels.get_mut().overlays.get(&zoom_id)?.mod_name.clone();
                    ui.zoom_overlays(&name, direction, cx);
                    Some(())
                });
                if matches!(zoomed, Ok(Some(()))) {
                    cx.stop_propagation();
                }
            })
            .child(content)
    }
}

impl Panels {
    /// The mod of the topmost in-window overlay at `at`.
    pub(crate) fn overlay_at(&self, at: Point<Pixels>) -> Option<String> {
        self.overlays.entries.iter().rev()
            .find(|entry| entry.kind != OverlayKind::Window && entry.bounds.get().contains(&at))
            .map(|entry| entry.mod_name.clone())
    }

    /// Every native overlay window with its mod, topmost first.
    pub(crate) fn overlay_windows(&self) -> Vec<(String, WindowHandle<OverlayWindow>)> {
        self.overlays.entries.iter().rev().filter_map(|entry| Some((entry.mod_name.clone(), entry.window?))).collect()
    }

    /// Unloads `copy` and every overlay it opened (transitively), so an
    /// overlay never outlives the view that asked for it.
    pub(super) fn retire_copy(&mut self, copy: u64) {
        let mut copies = vec![copy];
        copies.extend(self.overlays.retire_source(copy));
        self.unload_copies(&copies);
    }

    pub(super) fn unload_copies(&mut self, copies: &[u64]) {
        if let Ok(host) = &mut self.host {
            for &copy in copies {
                host.unload(copy);
            }
        }
        for copy in copies {
            self.cursors.remove(copy);
            self.tooltips.remove(copy);
            self.touches.remove(copy);
        }
    }

    /// Whether `copy` is a view this desktop still shows; a request from a
    /// retired copy (a late frame) opens nothing.
    pub(super) fn is_live_copy(&self, copy: u64) -> bool {
        self.copies.iter().any(|c| c.as_ref().ok() == Some(&copy))
            || self.strips.values().any(|&c| c == copy)
            || self.headers.values().any(|&c| c == copy)
            || self.tab_rows.contains(&copy)
            || self.command_rows.contains(&copy)
            || self.touch_faces.contains(&copy)
            || self.overlays.has_copy(copy)
    }

    /// ModView.process: advances `copy`'s finger fling, if any. Whether it is
    /// still gliding.
    pub(super) fn advance_touch_fling(&mut self, copy: u64) -> bool {
        let now_secs = self.began.elapsed().as_secs_f64();
        let now_ms = (now_secs * 1000.) as i64;
        let Ok(host) = self.host.as_mut() else { return false };
        let Some(touch) = self.touches.get_mut(&copy).filter(|t| t.flinging) else { return false };
        let delta = touch.momentum.advance(now_ms);
        let at = touch.momentum_at;
        let outcome = host.pointer(
            copy,
            PointerEvent::Wheel {
                x: at[0],
                y: at[1],
                dx: -delta.x,
                dy: -delta.y,
                gesture: mod_touch_phase(false, false, true, now_secs),
            },
        );
        let pinned = delta != Vec2::ZERO && !outcome.scrolled;
        if delta != Vec2::ZERO && (!outcome.handled || pinned) {
            touch.momentum.stop();
        }
        if touch.momentum.velocity() != Vec2::ZERO {
            return true;
        }
        touch.flinging = false;
        host.pointer(
            copy,
            PointerEvent::Wheel {
                x: at[0],
                y: at[1],
                dx: 0.,
                dy: 0.,
                gesture: mod_touch_phase(false, true, true, now_secs),
            },
        );
        false
    }
}

impl Desktop {
    fn overlay_report(&mut self, warning: bool, message: String) {
        self.mod_panels.get_mut().reports.borrow_mut().push(warning, message);
    }

    /// Opens a mod overlay from `Request::OpenOverlay`. The overlay is its own
    /// copy in `Mods`; `source_copy` retires it.
    pub(super) fn open_overlay(&mut self, source_copy: u64, id: String, spec: Value, win: &Window, cx: &mut Context<Self>) {
        if id.is_empty() {
            return self.overlay_report(true, "openOverlay: missing overlay id".into());
        }
        if !self.mod_panels.get_mut().is_live_copy(source_copy) {
            return;
        }
        let (parsed, warning) = match OverlaySpec::parse(&spec) {
            Ok(parsed) => parsed,
            Err(error) => return self.overlay_report(true, format!("Mod overlay {id}: {error}")),
        };
        if let Some(warning) = warning {
            self.overlay_report(true, format!("Mod overlay {id}: {warning}"));
        }
        let Some(mod_spec) = self.settings.mods.get(&parsed.mod_name).cloned() else {
            return self.overlay_report(false, format!("Mod overlay {id}: unknown mod {}", parsed.mod_name));
        };
        if mod_spec.enabled == Some(false) {
            return self.overlay_report(true, format!("Mod overlay {id}: mod {} is disabled", parsed.mod_name));
        }
        let Some(entry_path) = mod_spec.entry.clone() else {
            return self.overlay_report(false, format!("Mod {}: missing entry", parsed.mod_name));
        };
        let caller_width_prop = parsed.props.contains_key("width");
        let caller_height_prop = parsed.props.contains_key("height");
        // Configured props first; the caller's props override them.
        let mut base_props = match json!(mod_spec.props) {
            Value::Object(map) => map,
            _ => Default::default(),
        };
        base_props.extend(parsed.props);
        let kind = effective_overlay_kind(parsed.kind, self.touch.enabled);
        let desired = resolved_size(kind, parsed.width, parsed.height);
        let initial_props = overlay_props(
            &base_props, &id, kind, self.host_window.window_id().as_u64(), desired, caller_width_prop, caller_height_prop,
        );
        let loaded = {
            let panels = self.mod_panels.get_mut();
            let Ok(host) = panels.host.as_mut() else { return };
            match builtin_mod_source(&parsed.mod_name, &entry_path) {
                Some(source) => host.load_source(&parsed.mod_name, source, initial_props.clone()),
                None => host.load_entry(&parsed.mod_name, &mod_entry_path(&entry_path), initial_props.clone()),
            }
        };
        let copy = match loaded {
            Ok(copy) => copy,
            Err(error) => return self.overlay_report(false, format!("Mod {}: {error}", parsed.mod_name)),
        };
        let anchor = (kind == OverlayKind::Popup && win.window_handle() == self.host_window)
            .then(|| {
                let p = win.mouse_position();
                [f32::from(p.x), f32::from(p.y)]
            })
            .filter(|&[x, y]| {
                let vp = win.viewport_size();
                x > 0. && y > 0. && x < f32::from(vp.width) && y < f32::from(vp.height)
            });
        let window_size = scaled_size(desired, self.docks.overlay_scale(&parsed.mod_name));
        let title = parsed.title.unwrap_or_else(|| self.label(mod_spec.title.as_deref().unwrap_or(&parsed.mod_name)));
        let replaced = self.mod_panels.get_mut().overlays.insert(OverlayEntry {
            id: id.clone(),
            mod_name: parsed.mod_name,
            copy,
            source: source_copy,
            asset_root: mod_asset_root(Some(&entry_path)),
            kind,
            base_props,
            caller_width_prop,
            caller_height_prop,
            last_props: Some(initial_props),
            size: desired,
            anchor,
            bounds: Default::default(),
            window: None,
            window_pending: kind == OverlayKind::Window,
            dirty: false,
        });
        self.mod_panels.get_mut().unload_copies(&replaced);
        self.drain_retired_overlay_windows(cx);
        if kind != OverlayKind::Window {
            if kind == OverlayKind::Dialog {
                self.drop_preedit_under_modal(cx);
            }
            cx.notify();
            return;
        }
        let owner = cx.weak_entity();
        let display = self.monitor_display;
        let (frame_interval, inactive_frame_interval) = frame_limit::intervals(self.settings.settings.window.as_ref());
        cx.defer(move |cx| {
            let pending = owner
                .update(cx, |ui, _| ui.mod_panels.get_mut().overlays.is_pending_window(&id, copy))
                .unwrap_or(false);
            if !pending {
                return;
            }
            let bounds = Bounds::centered(display, gpui::size(px(window_size[0]), px(window_size[1])), cx);
            let options = WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some(crate::DESKTOP_APP_ID.into()),
                #[cfg(target_os = "macos")]
                srgb_window: true,
                frame_interval: Some(frame_interval),
                inactive_frame_interval: Some(inactive_frame_interval),
                display_id: display,
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(gpui::size(px(MIN_OVERLAY_SIZE[0]), px(MIN_OVERLAY_SIZE[1]))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                ..Default::default()
            };
            let opened = cx.open_window(options, {
                let owner = owner.clone();
                let id = id.clone();
                move |window, cx| {
                    crate::dock::keep_dialog_size(window);
                    cx.new(|cx| OverlayWindow::new(owner, id, copy, window, cx))
                }
            });
            match opened {
                Ok(handle) => {
                    let attached = owner
                        .update(cx, |ui, _| ui.mod_panels.get_mut().overlays.attach_window(&id, copy, handle))
                        .unwrap_or(Err(handle));
                    // The overlay closed while its window opened.
                    if let Err(orphan) = attached {
                        let _ = orphan.update(cx, |_, w, _| w.remove_window());
                    }
                }
                Err(error) => {
                    let _ = owner.update(cx, |ui, cx| {
                        ui.overlay_report(true, format!("Mod overlay {id}: could not open window, falling back to dialog: {error}"));
                        if ui.mod_panels.get_mut().overlays.fallback_window_to_dialog(&id, copy) {
                            ui.drop_preedit_under_modal(cx);
                            cx.notify();
                        }
                    });
                }
            }
        });
    }

    pub(super) fn close_overlay(&mut self, id: &str, cx: &mut Context<Self>) {
        let removed = self.mod_panels.get_mut().overlays.close_by_id(id);
        self.unload_overlays(removed, cx);
    }

    pub(crate) fn close_popup_overlays(&mut self, cx: &mut Context<Self>) {
        let removed = self.mod_panels.get_mut().overlays.close_popups();
        self.unload_overlays(removed, cx);
    }

    fn overlay_window_closed(&mut self, id: &str, copy: u64, cx: &mut Context<Self>) {
        let removed = self.mod_panels.get_mut().overlays.window_closed(id, copy);
        self.unload_overlays(removed, cx);
    }

    fn unload_overlays(&mut self, removed: Vec<u64>, cx: &mut Context<Self>) {
        if removed.is_empty() {
            return;
        }
        self.mod_panels.get_mut().unload_copies(&removed);
        self.drain_retired_overlay_windows(cx);
        cx.notify();
    }

    /// Closes every overlay and its native window when the desktop closes.
    pub(crate) fn close_all_overlays(&mut self, cx: &mut App) {
        let panels = self.mod_panels.get_mut();
        let removed = panels.overlays.close_all();
        panels.unload_copies(&removed);
        for handle in panels.overlays.take_retired_windows() {
            let _ = handle.update(cx, |_, w, _| w.remove_window());
        }
    }

    /// Closes native windows of retired overlays after the current update.
    pub(crate) fn drain_retired_overlay_windows(&mut self, cx: &mut App) {
        let windows = self.mod_panels.get_mut().overlays.take_retired_windows();
        if windows.is_empty() {
            return;
        }
        cx.defer(move |cx| {
            for handle in windows {
                let _ = handle.update(cx, |_, w, _| w.remove_window());
            }
        });
    }

    /// An in-window dialog is modal: the terminal and workspace keys wait.
    pub(crate) fn has_modal_mod_overlay(&self) -> bool {
        self.mod_panels.borrow().overlays.has_in_window_dialog()
    }

    /// Whether an in-window popup takes taps at `bounds`. Its backdrop fills
    /// the window to close it on an outside press, so any popup does; a
    /// native text field yields its taps (as `covers_native_field`).
    pub(crate) fn mod_popup_over(&self, _bounds: Bounds<Pixels>) -> bool {
        self.mod_panels.borrow().overlays.has_in_window_popup()
    }

    pub(crate) fn has_focused_overlay_window(&self, cx: &App) -> bool {
        self.mod_panels.borrow().overlays.has_focused_window(cx)
    }

    /// Steps the magnification of `name`'s overlays. A native window keeps
    /// its content's extent, as far as its display allows.
    pub(crate) fn zoom_overlays(&mut self, name: &str, direction: i32, cx: &mut Context<Self>) {
        let Some([previous, next]) = self.step_overlay_scale(name, direction) else { return };
        let windows: Vec<_> = self.mod_panels.get_mut().overlay_windows().into_iter()
            .filter(|(owner, _)| owner == name).map(|(_, handle)| handle).collect();
        // The key may come from one of these windows, which is updating now.
        cx.defer(move |cx| {
            for handle in windows {
                let _ = handle.update(cx, |_, window, cx| {
                    let at = window.viewport_size();
                    let mut size = scaled_size([at.width.into(), at.height.into()], next / previous).map(px);
                    if let Some(display) = window.display(cx) {
                        let room = display.visible_bounds().size;
                        size = [size[0].min(room.width), size[1].min(room.height)];
                    }
                    window.resize(gpui::size(size[0], size[1]));
                    window.refresh();
                });
            }
        });
        self.save_docks(cx);
        cx.notify();
    }

    /// Escape closes the topmost in-window overlay, and the font size keys
    /// resize it under a dialog. Whether the key is taken: a dialog keeps
    /// every key from the workspace.
    pub(crate) fn mod_overlay_key(&mut self, k: &Keystroke, action: input::KeyAction, cx: &mut Context<Self>) -> bool {
        if action == input::KeyAction::Press && k.key == "escape"
            && let Some(id) = self.mod_panels.get_mut().overlays.topmost_in_window().map(|entry| entry.id.clone())
        {
            self.close_overlay(&id, cx);
            return true;
        }
        let modal = self.has_modal_mod_overlay();
        if modal && action != input::KeyAction::Release
            && let Some(direction) = crate::dock::zoom_direction(k, &self.settings.bindings)
            && let Some(name) = self.mod_panels.get_mut().overlays.topmost_in_window().map(|entry| entry.mod_name.clone())
        {
            self.zoom_overlays(&name, direction, cx);
        }
        modal
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct OverlayPeerSignature<'a> {
    window: u64,
    entity: u64,
    state_revision: u64,
    resource_revision: u64,
    graph_revision: u64,
    pane: Option<u64>,
    tab: Option<u64>,
    workspace: &'a str,
    server_lost: bool,
}

#[allow(clippy::too_many_arguments)]
fn hash_overlay_live_signature(
    state_revision: u64,
    resource_revision: u64,
    graph_revision: u64,
    pane: Option<u64>,
    tab: Option<u64>,
    workspace: &str,
    session_status: &str,
    session_switching: Option<&str>,
    prefix: bool,
    touch_enabled: bool,
    server_lost: bool,
    language: &str,
    effects_profile: Option<&str>,
    effects_disabled: &[&str],
    drop_hint: Option<(&str, &str, &str)>,
    active_window: Option<u64>,
    peers: &[OverlayPeerSignature<'_>],
) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    state_revision.hash(&mut hasher);
    resource_revision.hash(&mut hasher);
    graph_revision.hash(&mut hasher);
    pane.hash(&mut hasher);
    tab.hash(&mut hasher);
    workspace.hash(&mut hasher);
    session_status.hash(&mut hasher);
    session_switching.hash(&mut hasher);
    prefix.hash(&mut hasher);
    touch_enabled.hash(&mut hasher);
    server_lost.hash(&mut hasher);
    language.hash(&mut hasher);
    effects_profile.hash(&mut hasher);
    effects_disabled.hash(&mut hasher);
    drop_hint.hash(&mut hasher);
    active_window.hash(&mut hasher);
    peers.hash(&mut hasher);
    hasher.finish()
}

impl Desktop {
    fn overlay_live_signature(&self, cx: &App) -> u64 {
        let mut disabled: Vec<&str> = self
            .settings
            .settings
            .effects
            .as_ref()
            .and_then(|fx| fx.disabled.as_deref())
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        disabled.sort_unstable();
        let drop_hint = cx
            .try_global::<SessionsDropHint>()
            .and_then(|h| h.0.as_ref())
            .map(|t| (t.server.as_str(), t.session.as_str(), t.key.as_str()));
        let active_window = cx.active_window().map(|w| w.window_id().as_u64());
        let host = self.host_window.window_id();
        let mut peers: Vec<OverlayPeerSignature<'_>> = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<Desktop>())
            .filter(|w| w.window_id() != host)
            .filter_map(|w| {
                let other = w.try_read(cx)?;
                Some(OverlayPeerSignature {
                    window: w.window_id().as_u64(),
                    entity: other.strip_owner.as_u64(),
                    state_revision: other.state.revision,
                    resource_revision: other.resource_revision,
                    graph_revision: other.attention.graph_revision,
                    pane: other.pane,
                    tab: other.tab,
                    workspace: other.workspace.as_str(),
                    server_lost: other.messages.server_lost(),
                })
            })
            .collect();
        peers.sort_unstable();
        hash_overlay_live_signature(
            self.state.revision,
            self.resource_revision,
            self.attention.graph_revision,
            self.pane,
            self.tab,
            &self.workspace,
            &self.session_status,
            self.session_switching.as_ref().map(|s| s.session.as_str()),
            self.prefix,
            self.touch.enabled,
            self.messages.server_lost(),
            self.mod_panels.borrow().language.get(),
            self.settings.settings.effects.as_ref().and_then(|fx| fx.profile.as_deref()),
            &disabled,
            drop_hint,
            active_window,
            &peers,
        )
    }

    /// Refreshes native overlay windows only when live desktop state changed
    /// or their copy needs a frame, so idle windows never repaint each other.
    pub(super) fn sync_overlay_windows(&mut self, cx: &mut App) {
        if !self.mod_panels.borrow().overlays.has_window_overlays() {
            return;
        }
        let signature = self.overlay_live_signature(cx);
        self.mod_panels.get_mut().overlays.mark_windows_dirty_if_signature_changed(signature);
        self.refresh_dirty_overlay_windows(cx);
    }

    pub(super) fn refresh_dirty_overlay_windows(&mut self, cx: &mut App) {
        let handles = {
            let panels = self.mod_panels.get_mut();
            let Ok(host) = panels.host.as_ref() else { return };
            panels.overlays.take_windows_to_refresh(host)
        };
        if handles.is_empty() {
            return;
        }
        cx.defer(move |cx| {
            for handle in handles {
                let _ = handle.update(cx, |_, w, _| w.refresh());
            }
        });
    }

    /// A native overlay window's requests run in the desktop window, after
    /// this frame, as `finish_mod_frame` does for docked views.
    fn finish_overlay_window_frame(&mut self, cx: &mut Context<Self>) {
        self.schedule_mod_timer(cx);
        self.drain_retired_overlay_windows(cx);
        let requests = match self.mod_panels.get_mut().host.as_mut() {
            Ok(host) => host.take_requests(),
            Err(_) => return,
        };
        if requests.is_empty() {
            return;
        }
        let Some(host_window) = self.host_window.downcast::<Desktop>() else { return };
        cx.defer(move |cx| {
            let _ = host_window.update(cx, |ui, win, cx| {
                ui.dispatch_mod_requests(requests, None, win, cx);
                cx.notify();
            });
        });
    }

    fn render_overlay_window_body(
        &mut self,
        id: &str,
        copy: u64,
        dimensions: [f32; 2],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let matches = self.mod_panels.borrow().overlays.get(id).is_some_and(|entry| entry.copy == copy);
        matches.then(|| self.render_overlay_content(id, copy, dimensions, Some(self.host_window), window, cx).into_any_element())
    }

    /// Deferred layer priority for in-window mod overlays: above every popup
    /// and dropdown (`context_menu::MODAL_LAYER`), while later `MODAL_LAYER`
    /// system dialogs in `Desktop::render` still layer above them.
    const OVERLAY_LAYER: usize = crate::context_menu::MODAL_LAYER;

    /// Non-deferred form dialogs (`editor_dialog`, `dictation_key_dialog`) mount
    /// after `mod_overlays` in `Desktop::render` and own lower-priority deferred
    /// popups; suppress rendering in-window mod overlays while either is open so
    /// `OVERLAY_LAYER` cannot cover them, keeping overlay state intact until close.
    fn mod_overlays_suppressed(editor_open: bool, dictation_key_open: bool) -> bool {
        editor_open || dictation_key_open
    }

    /// Every in-window overlay (`dialog`, `popup`), bottom to top.
    pub(crate) fn mod_overlays(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if Self::mod_overlays_suppressed(self.editor.is_some(), self.dictation.key_form_open()) {
            return Vec::new();
        }
        let in_window = self.mod_panels.borrow().overlays.in_window_specs(|name| self.docks.overlay_scale(name));
        if in_window.is_empty() {
            return Vec::new();
        }
        let vp = window.viewport_size();
        let viewport = [f32::from(vp.width).max(1.), f32::from(vp.height).max(1.)];
        let mut elements = Vec::with_capacity(in_window.len());
        for (id, copy, kind, desired, anchor) in in_window {
            let [x, y, w, h] = place_in_viewport(kind, desired, anchor, viewport);
            let inner = [(w - 2.).max(1.), (h - 2.).max(1.)];
            let content = self.render_overlay_content(&id, copy, inner, None, window, cx);
            let card = div()
                .id(("mod-overlay-card", copy))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .occlude()
                .overflow_hidden()
                .rounded(px(8.))
                .border(px(1.))
                .border_color(rgb(0x42444d))
                .bg(rgb(0x24262c))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .child(content);
            // A popup closes on a press outside it; a dialog stays modal.
            let dismiss = |id: String| {
                cx.listener(move |ui: &mut Desktop, _: &MouseDownEvent, _, cx| {
                    if kind == OverlayKind::Popup {
                        ui.close_overlay(&id, cx);
                    }
                    cx.stop_propagation();
                })
            };
            let backdrop = div()
                .id(("mod-overlay-backdrop", copy))
                .absolute()
                .inset_0()
                .occlude()
                .when(kind == OverlayKind::Dialog, |d| d.bg(rgba(0x00000066)))
                .on_mouse_down(MouseButton::Left, dismiss(id.clone()))
                .on_mouse_down(MouseButton::Right, dismiss(id));
            elements.push(
                gpui::deferred(div().absolute().inset_0().child(backdrop).child(card))
                    .with_priority(Self::OVERLAY_LAYER)
                    .into_any_element(),
            );
        }
        elements
    }

    /// The live snapshots a configured panel reads (`script_panel` for user
    /// panels), published before an overlay copy draws.
    fn publish_overlay_snapshots(&self, host: &mut Mods, live: OverlayLive) {
        host.publish("resources", live.resources);
        host.publish("pane_resources", live.pane_resources);
        host.publish("panes", live.panes);
        host.publish("focused", json!({"pane": self.pane.map(pane_id::address), "tab": self.tab}));
        host.publish("agents", live.agents);
        host.publish(
            "agent_selection",
            json!(self.pane.map(|p| self.agent_row_id(p))),
        );
        host.publish("sessions", live.sessions);
        host.publish(
            "sessions_pending",
            json!(self.session_switching.as_ref().map(|switching| json!({"server": self.session_group(), "session": switching.session}))),
        );
        host.publish("sessions_status", json!(self.session_status));
        host.publish("sessions_drop", live.drop_hint);
        host.publish("window", json!({"touch": self.touch.enabled, "platform": std::env::consts::OS, "active": live.active}));
        let streaming = self.subscribed.iter().any(|id| id.0 >= pane_id::CHROMIUM_BASE);
        #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
        let streaming = streaming && !crate::e2e::staged(self.remote_url.as_deref());
        let video = self.connection.client.video_transport(streaming).unwrap_or_else(|| json!({}));
        let session = self.sessions.as_array().into_iter().flatten().find(|s| s["id"] == self.workspace);
        host.publish(
            "session",
            json!({
                "name": session.map(session_name),
                "id": self.workspace,
                "local": !self.connection.client.is_remote(),
                "server": self.session_group(),
                "platform": if self.connection.client.is_remote() { self.server_platform.as_str() } else { std::env::consts::OS },
                "connected": !self.messages.server_lost(),
                "video": video,
            }),
        );
        host.publish("effects", live.effects);
        host.publish(
            "prefix",
            json!({"available": !self.settings.bindings.prefix.key.is_empty(), "active": self.prefix, "key": live.prefix_label}),
        );
    }

    fn render_overlay_content(
        &self,
        id: &str,
        copy: u64,
        dimensions: [f32; 2],
        parent: Option<AnyWindowHandle>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut el = div()
            .id(("mod-overlay-panel", copy))
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        // A native overlay window reports the desktop's active state, so it
        // never flips the shared `window` snapshot against the desktop's.
        let active = if parent.is_some() {
            cx.active_window().map(|w| w.window_id()) == Some(self.host_window.window_id())
        } else {
            window.is_window_active()
        };
        let sources = agent_sources(self, cx);
        let live = OverlayLive {
            agents: with_agents(|model| agent_rows(model, &sources)),
            sessions: self.session_list_rows(cx),
            resources: self.pane_status_resources(),
            pane_resources: self.pane_resource_groups(cx),
            panes: self.mod_panes(),
            effects: self.mod_effects(),
            prefix_label: self.prefix_label(),
            drop_hint: cx
                .try_global::<SessionsDropHint>()
                .and_then(|h| h.0.as_ref())
                .map_or_else(|| json!({}), |t| json!({"server": t.server, "session": t.session, "key": t.key})),
            active,
        };
        let mut panels = self.mod_panels.borrow_mut();
        let window_id = self.host_window.window_id().as_u64();
        // As a panel, it lays out in its own units and draws `zoom` times larger.
        let zoom = panels.overlays.get(id).map_or(1., |entry| self.docks.overlay_scale(&entry.mod_name));
        let dimensions = dimensions.map(|v| v / zoom);
        let Some((bounds, asset_root, next_props)) = panels.overlays.get_mut(id).filter(|entry| entry.copy == copy).map(|entry| {
            let props = overlay_props(
                &entry.base_props, &entry.id, entry.kind, window_id, dimensions, entry.caller_width_prop, entry.caller_height_prop,
            );
            let changed = (entry.last_props.as_ref() != Some(&props)).then(|| {
                entry.last_props = Some(props.clone());
                props
            });
            (entry.bounds.clone(), entry.asset_root.clone(), changed)
        }) else {
            return el;
        };
        let cursor = mod_cursor_style(panels.cursors.get(&copy).copied().unwrap_or(graffitty_mods::Cursor::Arrow));
        let hovered_tip = (!self.touch.enabled)
            .then(|| panels.tooltips.get(&copy).cloned())
            .flatten()
            .filter(|t| !t.is_empty());
        let flinging = panels.advance_touch_fling(copy);
        let Ok(host) = panels.host.as_mut() else {
            return el;
        };
        self.publish_overlay_snapshots(host, live);
        if let Some(props) = next_props {
            host.set_props(copy, props);
        }
        let mut animated_text = false;
        let mut measure = Measure(window.text_system(), None);
        match host.frame(copy, (dimensions[0], dimensions[1]), &mut measure) {
            Ok(mut frame) => {
                animated_text = frame.animated_text;
                frame.scale(zoom);
                el = el.child(painted(&mut frame.draws.into_iter(), Rect::default(), None, None, None, asset_root.as_deref(), cx));
            }
            Err(err) => el = el.child(err),
        }
        mod_animation(window, host.needs_frame(copy) || animated_text || flinging);
        el = el.cursor(cursor);
        if let Some(tip) = hovered_tip {
            el = el.child(
                div()
                    .id(("mod-overlay-tip", tip_id(copy as usize, &tip)))
                    .absolute()
                    .inset_0()
                    .tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()),
            );
        }
        let measured = bounds.clone();
        let touch_bounds = bounds.clone();
        let touch_owner = cx.weak_entity();
        el = el.child(
            canvas(
                move |b, w, _| {
                    if measured.replace(b).size != b.size {
                        w.request_animation_frame();
                    }
                    w.insert_hitbox(b, HitboxBehavior::Normal)
                },
                move |_, hitbox, window, _| {
                    let owner = touch_owner.clone();
                    let bounds = touch_bounds.clone();
                    window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                        let claimed = owner
                            .update(cx, |ui, cx| ui.mod_touch(copy, e, over, zoom, &bounds, parent, window, cx))
                            .unwrap_or(false);
                        if claimed {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        );
        let local = move |p: Point<Pixels>| {
            let p = p - bounds.get().origin;
            (f32::from(p.x) / zoom, f32::from(p.y) / zoom)
        };
        drop(panels);
        el = self
            .mod_mouse_handlers(el, copy, local.clone(), parent, cx)
            .on_hover(cx.listener(move |ui, on: &bool, w, cx| {
                if !on {
                    ui.mod_event(copy, PointerEvent::Leave, parent, w, cx);
                }
            }));
        el.on_scroll(cx.listener(move |ui, e: &ScrollEvent, w, cx| {
            if ui.mod_panels.get_mut().touches.get_mut(&copy).is_some_and(|t| !t.passes_recognizer(e.touch_phase)) {
                return;
            }
            let (x, y) = local(e.position);
            let d = e.delta.pixel_delta(px(24.));
            let (mut dx, mut dy) = (-f32::from(d.x), -f32::from(d.y));
            if e.modifiers.shift && dx == 0. && dy != 0. {
                dx = dy;
                dy = 0.;
            }
            let now = ui.mod_panels.get_mut().began.elapsed().as_secs_f64();
            ui.mod_event(
                copy,
                PointerEvent::Wheel { x, y, dx, dy, gesture: crate::scroll_bar::scroll_gesture(e.touch_phase, now) },
                parent,
                w,
                cx,
            );
        }))
    }
}

/// The live desktop state an overlay copy reads, gathered before the
/// panels borrow.
struct OverlayLive {
    agents: Value,
    sessions: Value,
    resources: Value,
    pane_resources: Value,
    panes: Value,
    effects: Value,
    prefix_label: String,
    drop_hint: Value,
    active: bool,
}

/// An overlay copy's props: configured and caller props, then its handle,
/// kind, host window and drawn size unless the caller set a size prop.
fn overlay_props(
    base: &serde_json::Map<String, Value>,
    id: &str,
    kind: OverlayKind,
    window: u64,
    size: [f32; 2],
    caller_width: bool,
    caller_height: bool,
) -> Value {
    let mut props = base.clone();
    props.entry("overlay").or_insert_with(|| json!(id));
    props.entry("kind").or_insert_with(|| json!(kind.as_str()));
    props.entry("window").or_insert_with(|| json!(window));
    if !caller_width {
        props.insert("width".into(), json!(size[0]));
    }
    if !caller_height {
        props.insert("height".into(), json!(size[1]));
    }
    Value::Object(props)
}

#[cfg(test)]
mod tests {
    use super::{
        OverlayEntry, OverlayKind, OverlaySpec, OverlayStore, effective_overlay_kind, overlay_props, resolved_size,
    };
    use graffitty_mods::{Mods, MonospaceMeasure, Options, PointerEvent, Request};
    use serde_json::{Value, json};
    use std::rc::Rc;

    fn test_mods() -> Mods {
        let store = Rc::new(std::cell::RefCell::new(graffitty_mods::host::SharedStore::load(None)));
        Mods::with_shared_store(
            Options {
                state_dir: None,
                log: Box::new(|_, _| {}),
                translate: Box::new(|s| s.to_owned()),
            },
            store,
        )
        .expect("start test Mods host")
    }

    fn make_entry(id: &str, copy: u64, source: u64, kind: OverlayKind) -> OverlayEntry<u64> {
        OverlayEntry {
            id: id.into(),
            mod_name: "child".into(),
            copy,
            source,
            asset_root: None,
            kind,
            base_props: Default::default(),
            caller_width_prop: false,
            caller_height_prop: false,
            last_props: None,
            size: resolved_size(kind, None, None),
            anchor: None,
            bounds: Default::default(),
            window: None,
            window_pending: kind == OverlayKind::Window,
            dirty: false,
        }
    }

    #[test]
    fn spec_parsing_covers_dialog_popup_and_window() {
        let (default_spec, warn) = OverlaySpec::parse(&json!({"mod": "settings"})).unwrap();
        assert_eq!(default_spec.kind, OverlayKind::Dialog);
        assert!(warn.is_none());

        let (popup_spec, warn) = OverlaySpec::parse(&json!({
            "mod": "picker",
            "kind": "popup",
            "width": 260,
            "height": 180,
            "props": {"title": "Pick one", "item": 3}
        }))
        .unwrap();
        assert_eq!(popup_spec.kind, OverlayKind::Popup);
        assert_eq!(popup_spec.width, Some(260.));
        assert_eq!(popup_spec.height, Some(180.));
        assert_eq!(popup_spec.title.as_deref(), Some("Pick one"));
        assert_eq!(popup_spec.props.get("item"), Some(&json!(3)));
        assert!(warn.is_none());

        let (win_spec, warn) = OverlaySpec::parse(&json!({"mod": "inspector", "kind": "window"})).unwrap();
        assert_eq!(win_spec.kind, OverlayKind::Window);
        assert!(warn.is_none());
        assert_eq!(effective_overlay_kind(OverlayKind::Window, true), OverlayKind::Dialog);

        let (fallback, warn) = OverlaySpec::parse(&json!({"mod": "x", "kind": "drawer", "width": -5})).unwrap();
        assert_eq!(fallback.kind, OverlayKind::Dialog);
        assert_eq!(fallback.width, None);
        assert!(warn.is_some());
        assert!(OverlaySpec::parse(&json!({"mod": "  "})).is_err());
        // Placement math: graffitty_client_core::overlay_layout tests.
    }

    #[test]
    fn overlay_props_layer_the_handle_kind_window_and_drawn_size_under_caller_props() {
        let base = json!({"tag": "alpha", "overlay": "caller", "height": 50}).as_object().unwrap().clone();
        let props = overlay_props(&base, "o3", OverlayKind::Popup, 7, [320., 240.], false, true);
        // A caller's own `overlay` and `height` win; the drawn width is filled in.
        assert_eq!(props, json!({"tag": "alpha", "overlay": "caller", "kind": "popup", "window": 7, "width": 320., "height": 50}));
        let props = overlay_props(&Default::default(), "o4", OverlayKind::Dialog, 7, [480., 360.], false, false);
        assert_eq!(props, json!({"overlay": "o4", "kind": "dialog", "window": 7, "width": 480., "height": 360.}));
    }

    #[test]
    fn builtin_panels_load_their_bundled_source_only_at_their_res_entry() {
        use super::super::builtin_mod_source;
        assert!(builtin_mod_source("agents", "res://mods/agents/main.js").is_some());
        assert!(builtin_mod_source("agents", "/home/demo/agents/main.js").is_none());
        assert!(builtin_mod_source("help", "res://mods/help/main.js").is_none());
    }

    #[test]
    fn overlay_lifecycle_preserves_copy_identity_and_forwards_requests_through_mods() {
        let mut host = test_mods();
        let mut store: OverlayStore<u64> = OverlayStore::default();

        let parent_src = r#"import {View, div} from 'graffitty-ui';
            import {openOverlay} from 'graffitty';
            export default class extends View {
                render(cx) {
                    if (!this.opened) {
                        this.opened = true;
                        openOverlay({ mod: "child", kind: "dialog", width: 300, height: 200, props: { tag: "alpha" } });
                    }
                    return div();
                }
            }"#;
        let child_src = r#"import {View, div} from 'graffitty-ui';
            import {props, run, closeOverlay} from 'graffitty';
            export default class extends View {
                render(cx) {
                    if (!this.sent) {
                        this.sent = true;
                        const p = props();
                        run("TogglePrefix", { tag: p.tag, overlay: p.overlay });
                        closeOverlay(p.overlay);
                    }
                    return div();
                }
            }"#;

        let parent_copy = host.load_source("parent", parent_src, json!({})).unwrap();
        host.frame(parent_copy, (200., 200.), &mut MonospaceMeasure).unwrap();

        let requests = host.take_requests();
        let Some(Request::OpenOverlay { copy: requester, id, spec }) = requests.into_iter().next() else {
            panic!("expected OpenOverlay request from parent mod");
        };
        assert_eq!(requester, parent_copy);

        let (parsed, _) = OverlaySpec::parse(&spec).unwrap();
        let mut child_props = parsed.props.clone();
        child_props.insert("overlay".into(), json!(id));
        let overlay_copy = host
            .load_source(&parsed.mod_name, child_src, Value::Object(child_props))
            .unwrap();
        assert_ne!(overlay_copy, parent_copy);
        assert!(store.insert(make_entry(&id, overlay_copy, requester, parsed.kind)).is_empty());

        host.frame(overlay_copy, (300., 200.), &mut MonospaceMeasure).unwrap();
        let _ = host.pointer(overlay_copy, PointerEvent::Move { x: 10., y: 10. });
        let _ = host.pointer(overlay_copy, PointerEvent::Leave);

        let forwarded = host.take_requests();
        assert_eq!(
            forwarded,
            vec![
                Request::Run {
                    copy: overlay_copy,
                    name: "TogglePrefix".into(),
                    args: json!({"tag": "alpha", "overlay": id}),
                },
                Request::CloseOverlay {
                    copy: overlay_copy,
                    id: id.clone(),
                },
            ]
        );

        let removed = store.close_by_id(&id);
        assert_eq!(removed, vec![overlay_copy]);
        for copy in removed {
            host.unload(copy);
        }
        assert!(store.is_empty());
    }

    #[test]
    fn source_and_parent_retirement_cascade_close_and_unload_nested_overlays() {
        let mut host = test_mods();
        let mut store: OverlayStore<u64> = OverlayStore::default();
        let minimal = "import {View, div} from 'graffitty-ui'; export default class extends View { render() { return div(); } }";

        let source_a = host.load_source("source-a", minimal, json!({})).unwrap();
        let source_b = host.load_source("source-b", minimal, json!({})).unwrap();
        let overlay_a = host.load_source("ov-a", minimal, json!({})).unwrap();
        let nested_b = host.load_source("ov-nested", minimal, json!({})).unwrap();
        let unrelated_c = host.load_source("ov-c", minimal, json!({})).unwrap();

        assert!(store.insert(make_entry("a", overlay_a, source_a, OverlayKind::Dialog)).is_empty());
        assert!(store.insert(make_entry("nested", nested_b, overlay_a, OverlayKind::Window)).is_empty());
        assert!(store.attach_window("nested", nested_b, 101).is_ok());
        assert!(store.insert(make_entry("c", unrelated_c, source_b, OverlayKind::Window)).is_empty());
        assert!(store.attach_window("c", unrelated_c, 202).is_ok());

        // Retiring source_a must cascade through overlay_a to nested_b, leaving unrelated_c intact.
        let retired = store.retire_source(source_a);
        assert_eq!(retired, vec![overlay_a, nested_b]);
        assert_eq!(store.take_retired_windows(), vec![101]);
        for copy in retired {
            host.unload(copy);
        }
        assert!(!store.has_copy(overlay_a));
        assert!(!store.has_copy(nested_b));
        assert!(store.has_copy(unrelated_c));

        // Closing the parent desktop retires all remaining overlays and native windows.
        let all = store.close_all();
        assert_eq!(all, vec![unrelated_c]);
        assert_eq!(store.take_retired_windows(), vec![202]);
        for copy in all {
            host.unload(copy);
        }
        assert!(store.is_empty());
    }

    #[test]
    fn reopening_same_id_and_stale_window_callbacks_respect_copy_identity() {
        let mut store: OverlayStore<u64> = OverlayStore::default();
        assert!(store.insert(make_entry("dup", 10, 1, OverlayKind::Window)).is_empty());
        assert!(store.attach_window("dup", 10, 500).is_ok());

        // Reopening the same overlay id replaces and retires copy 10 and window 500.
        let replaced = store.insert(make_entry("dup", 11, 1, OverlayKind::Window));
        assert_eq!(replaced, vec![10]);
        assert_eq!(store.take_retired_windows(), vec![500]);
        assert!(store.attach_window("dup", 11, 501).is_ok());

        // A late release callback for old copy 10 must not close replacement copy 11.
        assert!(store.window_closed("dup", 10).is_empty());
        assert!(store.has_copy(11));

        // Attaching a deferred window to an already-closed overlay returns Err so the orphan closes.
        assert_eq!(store.attach_window("missing", 99, 777), Err(777));

        // Closing the replacement window itself unloads copy 11 without re-queuing window 501.
        assert_eq!(store.window_closed("dup", 11), vec![11]);
        assert!(store.take_retired_windows().is_empty());
        assert!(store.is_empty());
    }

    #[test]
    fn window_refresh_tracking_avoids_endless_repaint_when_idle() {
        let mut host = test_mods();
        let mut store: OverlayStore<u64> = OverlayStore::default();
        let minimal = "import {View, div} from 'graffitty-ui'; export default class extends View { render() { return div(); } }";

        let copy = host.load_source("idle-ov", minimal, json!({})).unwrap();
        host.frame(copy, (320., 240.), &mut MonospaceMeasure).unwrap();

        store.insert(make_entry("win-1", copy, 1, OverlayKind::Window));
        assert!(store.attach_window("win-1", copy, 88).is_ok());
        assert!(store.take_windows_to_refresh(&host).is_empty());

        // First live-state signature marks dirty once, then stays silent while signature is unchanged.
        assert!(store.mark_windows_dirty_if_signature_changed(42));
        assert_eq!(store.take_windows_to_refresh(&host), vec![88]);
        assert!(!store.mark_windows_dirty_if_signature_changed(42));
        assert!(store.take_windows_to_refresh(&host).is_empty());

        // Next real state change schedules one refresh, then returns to idle.
        assert!(store.mark_windows_dirty_if_signature_changed(43));
        assert_eq!(store.take_windows_to_refresh(&host), vec![88]);
        assert!(store.take_windows_to_refresh(&host).is_empty());
    }

    #[test]
    fn desktop_blur_keeps_a_popup_whose_native_window_is_opening_or_open() {
        let mut store: OverlayStore<u64> = OverlayStore::default();
        // Popup 2 opened window 3 (still opening); popup 6 opened dialog 7,
        // which opened window 8; popups 4 and 5 opened no window.
        store.insert(make_entry("popup", 2, 1, OverlayKind::Popup));
        store.insert(make_entry("child", 3, 2, OverlayKind::Window));
        store.insert(make_entry("other", 4, 1, OverlayKind::Popup));
        store.insert(make_entry("nested", 5, 2, OverlayKind::Popup));
        store.insert(make_entry("outer", 6, 1, OverlayKind::Popup));
        store.insert(make_entry("dialog", 7, 6, OverlayKind::Dialog));
        store.insert(make_entry("deep", 8, 7, OverlayKind::Window));
        assert!(store.attach_window("deep", 8, 801).is_ok());
        // Linux blurs the desktop before the new window is active.
        assert_eq!(store.close_popups(), vec![4, 5]);
        assert!(store.take_retired_windows().is_empty());
        // The opening window still attaches instead of closing as an orphan.
        assert!(store.attach_window("child", 3, 300).is_ok());
        assert!(store.has_copy(2) && store.has_copy(6) && store.has_copy(7));
        // A press outside the popup (closeOverlay) still closes it and its window.
        assert_eq!(store.close_by_id("popup"), vec![2, 3]);
        assert_eq!(store.take_retired_windows(), vec![300]);
        // With its window closed, the next blur closes the popup.
        assert_eq!(store.window_closed("deep", 8), vec![8]);
        assert_eq!(store.close_popups(), vec![6, 7]);
        assert!(store.is_empty());
    }

    #[test]
    fn a_pointer_run_in_a_native_overlay_window_keeps_its_focus_unless_it_targets_the_workspace() {
        let mut store: OverlayStore<u64> = OverlayStore::default();
        store.insert(make_entry("win", 3, 1, OverlayKind::Window));
        store.insert(make_entry("dialog", 4, 1, OverlayKind::Dialog));
        for name in ["ToggleEffect", "PinAgent", "SelectSession", "my-mod-action"] {
            assert!(!store.run_focuses_desktop(3, name), "{name} pulled focus from the overlay window");
        }
        for name in ["FocusAgent", "FocusPane", "TogglePrefix"] {
            assert!(store.run_focuses_desktop(3, name), "{name} must reach the workspace");
        }
        // In-window overlays and docked views keep returning focus to the desktop.
        assert!(store.run_focuses_desktop(4, "ToggleEffect"));
        assert!(store.run_focuses_desktop(99, "ToggleEffect"));
    }

    #[test]
    fn reopening_an_id_from_the_overlay_or_its_descendant_retires_the_new_overlay_too() {
        let mut store: OverlayStore<u64> = OverlayStore::default();
        store.insert(make_entry("a", 10, 1, OverlayKind::Dialog));
        store.insert(make_entry("b", 11, 10, OverlayKind::Popup));
        // Descendant 11 reopens id "a": its own source closes, so copy 12 goes too.
        assert_eq!(store.insert(make_entry("a", 12, 11, OverlayKind::Window)), vec![10, 11, 12]);
        assert!(store.is_empty());
        // The overlay reopens its own id.
        store.insert(make_entry("a", 13, 1, OverlayKind::Dialog));
        let mut reopened = make_entry("a", 14, 13, OverlayKind::Window);
        reopened.window = Some(1400);
        assert_eq!(store.insert(reopened), vec![13, 14]);
        assert_eq!(store.take_retired_windows(), vec![1400]);
        assert!(store.is_empty());
        // A plain replacement from a live source still stays.
        store.insert(make_entry("a", 15, 1, OverlayKind::Dialog));
        assert_eq!(store.insert(make_entry("a", 16, 1, OverlayKind::Dialog)), vec![15]);
        assert!(store.has_copy(16));
    }

    #[test]
    fn overlay_live_signature_tracks_graph_effects_drop_hint_and_peer_windows() {
        use super::{OverlayPeerSignature, hash_overlay_live_signature};
        let peer = OverlayPeerSignature {
            window: 2,
            entity: 20,
            state_revision: 1,
            resource_revision: 3,
            graph_revision: 4,
            pane: Some(1),
            tab: Some(1),
            workspace: "$1",
            server_lost: false,
        };
        let base = hash_overlay_live_signature(
            1, 2, 3, Some(1), Some(1), "$1", "", None, false, false, false, "en", Some("world"),
            &["sparks"], None, Some(1), &[peer],
        );
        // Changing graph_revision, disabled effects, drop hint, active window, or peer state changes the signature.
        let graph_changed = hash_overlay_live_signature(
            1, 2, 4, Some(1), Some(1), "$1", "", None, false, false, false, "en", Some("world"),
            &["sparks"], None, Some(1), &[peer],
        );
        let effect_toggled = hash_overlay_live_signature(
            1, 2, 3, Some(1), Some(1), "$1", "", None, false, false, false, "en", Some("world"),
            &["camera.tilt", "sparks"], None, Some(1), &[peer],
        );
        let drop_changed = hash_overlay_live_signature(
            1, 2, 3, Some(1), Some(1), "$1", "", None, false, false, false, "en", Some("world"),
            &["sparks"], Some(("shared://local", "$1", "session-shared://local-$1")), Some(1), &[peer],
        );
        let active_changed = hash_overlay_live_signature(
            1, 2, 3, Some(1), Some(1), "$1", "", None, false, false, false, "en", Some("world"),
            &["sparks"], None, Some(2), &[peer],
        );
        let peer_changed = hash_overlay_live_signature(
            1, 2, 3, Some(1), Some(1), "$1", "", None, false, false, false, "en", Some("world"),
            &["sparks"], None, Some(1), &[OverlayPeerSignature { resource_revision: 4, ..peer }],
        );
        for variant in [graph_changed, effect_toggled, drop_changed, active_changed, peer_changed] {
            assert_ne!(variant, base);
        }
    }

    #[test]
    fn in_window_mod_overlays_share_the_modal_deferred_layer_in_stack_order() {
        assert_eq!(super::Desktop::OVERLAY_LAYER, crate::context_menu::MODAL_LAYER);
        let mut store: OverlayStore<u64> = OverlayStore::default();
        store.insert(make_entry("dialog", 10, 1, OverlayKind::Dialog));
        store.insert(make_entry("win", 11, 10, OverlayKind::Window));
        store.insert(make_entry("popup", 12, 10, OverlayKind::Popup));
        let stacked: Vec<(String, u64, OverlayKind)> = store
            .in_window_specs(|_| 1.)
            .into_iter()
            .map(|(id, copy, kind, _, _)| (id, copy, kind))
            .collect();
        // Both in-window kinds mount on `OVERLAY_LAYER` in insertion order, so a
        // popup opened from a dialog still paints above its parent dialog.
        assert_eq!(
            stacked,
            vec![
                ("dialog".into(), 10, OverlayKind::Dialog),
                ("popup".into(), 12, OverlayKind::Popup),
            ]
        );
    }

    #[test]
    fn editor_and_dictation_key_dialogs_suppress_mod_overlay_rendering_without_dropping_state() {
        assert!(!super::Desktop::mod_overlays_suppressed(false, false));
        assert!(super::Desktop::mod_overlays_suppressed(true, false));
        assert!(super::Desktop::mod_overlays_suppressed(false, true));
        assert!(super::Desktop::mod_overlays_suppressed(true, true));
        // Suppression skips rendering only; stored in-window overlays remain intact for when the dialog closes.
        let mut store: OverlayStore<u64> = OverlayStore::default();
        store.insert(make_entry("dialog", 10, 1, OverlayKind::Dialog));
        store.insert(make_entry("popup", 12, 10, OverlayKind::Popup));
        assert_eq!(store.in_window_specs(|_| 1.).len(), 2);
    }

    #[test]
    fn overlay_window_escape_press_closes_and_records_parent_held_key() {
        use super::{overlay_window_escape_closes, record_overlay_window_close_key};
        use std::collections::HashSet;

        let mut owner_held = HashSet::new();
        assert!(!overlay_window_escape_closes("escape", true));
        assert!(!record_overlay_window_close_key(&mut owner_held, "escape", true));
        assert!(!overlay_window_escape_closes("enter", false));
        assert!(!record_overlay_window_close_key(&mut owner_held, "enter", false));
        assert!(owner_held.is_empty());

        assert!(overlay_window_escape_closes("escape", false));
        assert!(record_overlay_window_close_key(&mut owner_held, "escape", false));
        assert!(owner_held.contains("escape"));
    }

    #[test]
    fn overlays_of_one_mod_share_its_magnification() {
        let mut store: OverlayStore<u64> = OverlayStore::default();
        store.insert(make_entry("dialog", 1, 0, OverlayKind::Dialog));
        let mut other = make_entry("popup", 2, 0, OverlayKind::Popup);
        other.mod_name = "picker".into();
        store.insert(other);
        let sizes: Vec<_> = store.in_window_specs(|name| if name == "picker" { 1.5 } else { 1. }).into_iter().map(|spec| spec.3).collect();
        assert_eq!(sizes, [resolved_size(OverlayKind::Dialog, None, None), [480., 360.]]);
        assert_eq!(store.topmost_in_window().unwrap().mod_name, "picker");
    }
}
