use super::*;
use graffitty_terminal_core::selection_extend::Extend;
use graffitty_terminal_core::vt::{
    selection::gesture::{Autoscroll, AutoscrollTickEvent, DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent},
    terminal::{Point as VtPoint, PointCoordinate, ScrollViewport},
};

/// Mouse positions are in window pixels. Resolve the workspace transform once
/// per pane, then use the owner's cell sizes for both reporting and selection.
#[derive(Clone, Copy)]
pub struct Surface {
    pub id: u64,
    pub origin: Point<Pixels>,
    pub scale: f32,
    pub cell: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureKind {
    /// A local selection drag (a `select` binding or Shift+drag).
    LocalSelection,
    /// A button press a mouse-tracking program received.
    Tracked,
}

/// A terminal drag that owns the pointer until release, even outside its
/// pane.
#[derive(Clone, Copy)]
pub(super) struct Capture {
    pub(super) surface: Surface,
    button: MouseButton,
    kind: CaptureKind,
    /// The last pointer position, in window pixels, for a teardown release.
    at: Point<Pixels>,
}

/// What the window-level capture listener does with a mouse event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureStep {
    /// Not this capture's event; others may handle it.
    Ignore,
    /// The capture is stale: drop it without touching the terminal.
    Forget,
    /// The pane or button went away: tear the terminal pointer down.
    Cancel,
    /// Route the event to the capturing pane.
    Route,
}

/// A motion with `pressed` held. `busy`: another gesture owns the pointer
/// (right-drag pan, pane geometry, graph or platform drag).
fn capture_motion(capture: Capture, local_mouse: Option<(u64, MouseButton, bool)>, alive: bool, pressed: Option<MouseButton>, busy: bool) -> CaptureStep {
    if capture.kind == CaptureKind::LocalSelection && local_mouse != Some((capture.surface.id, capture.button, true)) {
        return CaptureStep::Forget;
    }
    if !alive {
        return CaptureStep::Cancel;
    }
    match pressed {
        Some(button) if button == capture.button => if busy { CaptureStep::Ignore } else { CaptureStep::Route },
        // The release happened where this window could not see it.
        None => CaptureStep::Cancel,
        Some(_) => CaptureStep::Ignore,
    }
}

/// A release of `button`. `file_drag`: a platform drag is ending instead.
fn capture_release(capture: Capture, local_mouse: Option<(u64, MouseButton, bool)>, alive: bool, button: MouseButton, file_drag: bool) -> CaptureStep {
    if capture.button != button {
        return CaptureStep::Ignore;
    }
    if file_drag || (capture.kind == CaptureKind::LocalSelection && local_mouse != Some((capture.surface.id, capture.button, true))) {
        return CaptureStep::Forget;
    }
    if alive { CaptureStep::Route } else { CaptureStep::Cancel }
}

/// The pane and button a tracking program still holds when the pointer is
/// torn down. It gets a release so the program never keeps a held button.
fn held_by_program(capture: Option<Capture>) -> Option<(u64, MouseButton)> {
    capture.filter(|c| c.kind == CaptureKind::Tracked).map(|c| (c.surface.id, c.button))
}

fn content_bit(button: Option<MouseButton>) -> u8 {
    match button {
        Some(MouseButton::Left) => 1,
        Some(MouseButton::Right) => 2,
        Some(MouseButton::Middle) => 4,
        Some(MouseButton::Navigate(_)) => 8,
        None => 0,
    }
}


fn vt_button(button: MouseButton) -> Option<input::MouseButton> {
    match button {
        MouseButton::Left => Some(input::MouseButton::Left),
        MouseButton::Right => Some(input::MouseButton::Right),
        MouseButton::Middle => Some(input::MouseButton::Middle),
        MouseButton::Navigate(NavigationDirection::Back) => Some(input::MouseButton::Eight),
        MouseButton::Navigate(NavigationDirection::Forward) => Some(input::MouseButton::Nine),
    }
}

#[derive(Clone, Copy)]
enum RightTarget {
    Terminal(Surface),
    PaneHeader { id: u64 },
    Browser {
        id: u64,
        press_xy: (f32, f32),
        click_count: usize,
    },
}

#[derive(Clone, Copy)]
pub struct RightPress {
    target: RightTarget,
    at: Point<Pixels>,
    modifiers: Modifiers,
    dragging: bool,
}

thread_local! {
    /// Horizontal wheel columns not yet sent to a mouse-tracking program, per pane.
    static WHEEL_X_PENDING: std::cell::RefCell<BTreeMap<u64, (f32, std::time::Instant)>> =
        std::cell::RefCell::default();
}

fn browser_modifiers(m: Modifiers) -> u8 {
    u8::from(m.alt) + 2 * u8::from(m.control) + 4 * u8::from(m.platform) + 8 * u8::from(m.shift)
}

fn unmodified(m: Modifiers) -> bool {
    !(m.control || m.alt || m.shift || m.platform)
}

/// The action a terminal press runs: its binding, except that Shift+left
/// selects locally whatever it is bound to while no unbypassed program
/// tracks the mouse.
fn pointer_action<'a>(bound: Option<&'a str>, button: MouseButton, mods: Modifiers, tracking: bool) -> Option<&'a str> {
    if !tracking && button == MouseButton::Left && mods.shift {
        return Some("select");
    }
    bound.filter(|action| !action.is_empty())
}

/// Whether a single left click with `mods` opens the link under the pointer,
/// as `Surface::route` decides it: an `open_link` binding always does; the
/// unmodified `select` click does only when no program tracks the mouse.
fn left_click_opens_link(bindings: &[mouse_bindings::MouseBinding], mods: Modifiers, bypass: u32, tracking: bool) -> bool {
    let bound = mouse_bindings::lookup(bindings, 1, modifier_mask(mods), bypass);
    let bypassed = bypass != 0 && modifier_mask(mods) & bypass == bypass;
    match pointer_action(bound, MouseButton::Left, mods, tracking && !bypassed) {
        Some("open_link") => true,
        Some("select") => unmodified(mods) && !tracking,
        _ => false,
    }
}

/// Whether `program` would read a link as part of a command. `&` or `;` in a
/// link from another computer must not start a program on this one.
fn is_shell(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(name, "cmd" | "powershell" | "pwsh" | "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" | "nu")
        || [".bat", ".cmd", ".ps1"].iter().any(|kind| name.ends_with(kind))
}

fn open_hyperlink(ui: &mut Desktop, uri: &str, cx: &mut Context<Desktop>) {
    // `open_hyperlinks = false` stops direct activation;
    // the link menu still opens links explicitly.
    let enabled = ui
        .settings
        .settings
        .terminal
        .as_ref()
        .and_then(|t| t.open_hyperlinks)
        .unwrap_or(true);
    if !enabled
        || (ui.connection.client.is_remote()
            && !graffitty_terminal_core::protocol::web_link(uri))
    {
        return;
    }
    // terminal_config: custom hyperlink_handler runs without a shell, on this
    // computer. A remote session's link got here only as a web address.
    let handler = ui
        .settings
        .settings
        .terminal
        .as_ref()
        .and_then(|t| t.hyperlink_handler.as_ref())
        .filter(|h| !h.is_empty() && (!ui.connection.client.is_remote() || !is_shell(&h[0])) && cfg!(not(any(target_os = "ios", target_os = "android"))));
    if let Some(cmd) = handler {
        let args = cmd.iter().skip(1).map(|a| a.replace("{url}", uri));
        if let Err(error) = graffitty_platform::spawn::quiet_command(&cmd[0]).args(args).spawn() {
            ui.messages.warn(format!("Could not open link: {error}"));
        }
    } else {
        cx.open_url(uri);
    }
}

pub(super) fn accumulate_wheel(
    map: &mut BTreeMap<u64, (f32, std::time::Instant)>,
    id: u64,
    movement: f32,
    precise: bool,
    now: std::time::Instant,
) -> f32 {
    if movement == 0. {
        return 0.;
    }
    let (pending, last) = map.get(&id).copied().unwrap_or((0., now));
    let fresh = !map.contains_key(&id) || now.duration_since(last).as_millis() >= 250;
    let pending = if fresh || movement.signum() != pending.signum() {
        0.
    } else {
        pending
    };
    let total = pending + movement;
    let lines = if precise && fresh && total != 0. && total.abs() < 1. {
        total.signum()
    } else {
        total.trunc()
    };
    let left = if precise && fresh && total.abs() < 1. {
        0.
    } else {
        total - lines
    };
    map.insert(id, (left, now));
    lines
}

/// WorkspaceView._gui_input's navigation press: right-dragging anywhere on the
/// sheet pans, even over a terminal, pane header, or Chromium pane. Called from
/// the window's capture phase.
pub(super) fn right_press_moved(ui: &mut Desktop, pressed: Option<MouseButton>, pos: Point<Pixels>) {
    let Some(press) = ui.right_press.as_mut() else { return };
    if pressed != Some(MouseButton::Right) {
        ui.right_press = None;
        return;
    }
    if !press.dragging && moved(press.at, pos) {
        // The first step pans by the whole travel so far.
        press.dragging = true;
        ui.pan = Some((MouseButton::Right, press.at));
    }
}

/// A right release: a press that never dragged reaches its target now.
pub(super) fn right_press_released(ui: &mut Desktop, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Desktop>) {
    ui.right_release_handled = false;
    if e.button != MouseButton::Right {
        return;
    }
    let Some(press) = ui.right_press.take() else { return };
    ui.right_release_handled = true;
    if press.dragging {
        return;
    }
    // Only plain downs can be deferred for panning. Replay their empty
    // strip chord even if another finger armed a modifier during the hold.
    match press.target {
        RightTarget::Terminal(surface) => {
            ui.touch.deferred_right(surface.id);
            ui.click_pane(surface.id, cx);
            ui.focus.focus(window, cx);
            let r = surface.route(ui, input::MouseAction::Press, Some(MouseButton::Right), press.at, press.modifiers, 1, window, cx);
            ui.result(r, cx);
            let r = surface.route(ui, input::MouseAction::Release, Some(MouseButton::Right), e.position, e.modifiers, 1, window, cx);
            ui.result(r, cx);
            ui.touch.content_packet(surface.id, e.modifiers, 0, 2);
            cx.notify();
        }
        RightTarget::PaneHeader { id } => {
            if !moved(press.at, e.position) {
                ui.title_context = Some((WorkspaceTarget::Pane(id), e.position));
                cx.notify();
            }
        }
        RightTarget::Browser { id, press_xy: (x, y), click_count } => {
            ui.pane = Some(id);
            ui.address = Default::default();
            ui.find.focused = None;
            ui.touch.deferred_right(id);
            ui.browser_input.button(id, 2, true, (x, y));
            let press_mods = browser_modifiers(ui.touch.content_packet(id, press.modifiers, 2, 0));
            let event = json!({
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": "right",
                "buttons": 2,
                "modifiers": press_mods,
                "clickCount": click_count,
                "contextMenuRequest": ui.request_browser_menu(id, press.at, cx),
            });
            let r = ui
                .flush_browser_motion(id)
                .and_then(|_| ui.browser_event(id, "Input.dispatchMouseEvent", event));
            ui.result(r, cx);
            ui.browser_input.button(id, 2, false, (x, y));
            let release_mods = browser_modifiers(ui.touch.content_packet(id, e.modifiers, 0, 2));
            let r = ui.flush_browser_motion(id).and_then(|_| {
                ui.browser_event(
                    id,
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": "mouseReleased",
                        "x": x,
                        "y": y,
                        "button": "right",
                        "buttons": 0,
                        "modifiers": release_mods,
                        "clickCount": click_count,
                    }),
                )
            });
            ui.result(r, cx);
            cx.notify();
        }
    }
}

impl Desktop {
    /// Holds an unmodified right-press on a pane header
    /// so dragging >= 5 px pans the workspace while an in-place release opens
    /// the pane context menu.
    pub(super) fn begin_right_drag_header(&mut self, id: u64, e: &MouseDownEvent) -> bool {
        self.begin_right_press(RightTarget::PaneHeader { id }, e)
    }

    /// Holds an unmodified right-press on a Chromium page so dragging >= 5 px pans
    /// the workspace while an in-place release forwards the right-click to CDP.
    pub(super) fn begin_right_drag_browser(&mut self, id: u64, press_xy: (f32, f32), e: &MouseDownEvent) -> bool {
        self.begin_right_press(RightTarget::Browser { id, press_xy, click_count: e.click_count }, e)
    }

    /// Returns true if the capture-phase right-release handler already processed
    /// this button release (used by surfaces sharing right-drag pan).
    pub(super) fn is_right_release_handled(&self, button: MouseButton) -> bool {
        button == MouseButton::Right && self.right_release_handled
    }

    fn begin_right_press(&mut self, target: RightTarget, e: &MouseDownEvent) -> bool {
        if e.button == MouseButton::Right
            && unmodified(if matches!(target, RightTarget::PaneHeader { .. }) { e.modifiers } else { self.touch.pointer_modifiers(e.modifiers, false) })
            && self.graph.drag.is_none()
            && self.geometry.is_none()
        {
            if self.switching_camera() {
                return true;
            }
            // A right-drag pan takes the right button from a terminal drag.
            if self.pointer_capture.is_some_and(|c| c.button == MouseButton::Right) {
                let r = self.cancel_terminal_pointer();
                if let Err(e) = r && !ServerError::pane_gone(&e) {
                    self.messages.record(e.to_string());
                }
            }
            if self.local_mouse.is_some_and(|(_, held, _)| held == MouseButton::Right) {
                self.local_mouse = None;
            }
            self.right_press = Some(RightPress {
                target,
                at: e.position,
                modifiers: e.modifiers,
                dragging: false,
            });
            return true;
        }
        false
    }
}

/// Terminal selection drags and tracked program drags own the pointer until
/// release. One window-level listener routes their motion and release to the
/// originating pane, also outside it, and stops propagation so no pane sees
/// the event twice.
pub(super) fn capture(cx: &Context<Desktop>) -> impl IntoElement {
    let owner = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let motion = owner.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = motion.update(cx, |ui, cx| {
                    let Some(capture) = ui.pointer_capture else { return };
                    let busy = (capture.button == MouseButton::Right && ui.right_press.is_some())
                        || ui.pan.is_some()
                        || ui.geometry.is_some()
                        || ui.graph.drag.is_some()
                        || cx.has_active_drag();
                    let alive = ui.mirrors.contains_key(&capture.surface.id);
                    match capture_motion(capture, ui.local_mouse, alive, e.pressed_button, busy) {
                        CaptureStep::Ignore => {}
                        CaptureStep::Forget => {
                            ui.pointer_capture = None;
                            ui.touch.cancel_content(capture.surface.id);
                        }
                        CaptureStep::Cancel => {
                            let r = ui.cancel_terminal_pointer();
                            ui.result(r, cx);
                            cx.notify();
                        }
                        CaptureStep::Route => {
                            if let Some(held) = &mut ui.pointer_capture {
                                held.at = e.position;
                            }
                            let r = capture.surface.route(
                                ui, input::MouseAction::Motion, Some(capture.button), e.position, e.modifiers, 0, window, cx,
                            );
                            ui.result(r, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                });
            });
            let release = owner.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = release.update(cx, |ui, cx| {
                    if ui.is_right_release_handled(e.button) {
                        return;
                    }
                    let Some(capture) = ui.pointer_capture else { return };
                    let alive = ui.mirrors.contains_key(&capture.surface.id);
                    match capture_release(capture, ui.local_mouse, alive, e.button, cx.has_active_drag()) {
                        CaptureStep::Ignore => {}
                        CaptureStep::Forget => {
                            ui.pointer_capture = None;
                            ui.touch.cancel_content(capture.surface.id);
                        }
                        CaptureStep::Cancel => {
                            let r = ui.cancel_terminal_pointer();
                            ui.result(r, cx);
                            cx.notify();
                        }
                        CaptureStep::Route => {
                            let r = capture.surface.route(
                                ui, input::MouseAction::Release, Some(e.button), e.position, e.modifiers, 0, window, cx,
                            );
                            ui.pointer_capture = None;
                            if capture.kind == CaptureKind::LocalSelection
                                && ui.local_mouse == Some((capture.surface.id, capture.button, true))
                            {
                                ui.local_mouse = None;
                                ui.selection_scroll = None;
                            }
                            ui.result(r, cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }
                });
            });
        },
    )
    .absolute()
    .size_0()
}

impl Surface {
    /// `left_click_opens_link` for this pane, with touch-bar modifiers applied.
    pub(super) fn left_click_opens_link(self, ui: &mut Desktop, mods: Modifiers) -> bool {
        let mods = ui.touch.pointer_modifiers(mods, false);
        let bypass = ui
            .settings
            .settings
            .terminal
            .as_ref()
            .and_then(|t| t.mouse_bypass_modifiers)
            .unwrap_or(mouse_bindings::SHIFT);
        let Some(m) = ui.mirrors.get(&self.id) else {
            return false;
        };
        let tracking = !m.exited && m.vt.is_mouse_tracking().unwrap_or(false);
        left_click_opens_link(&ui.mouse_bindings, mods, bypass, tracking)
    }

    #[allow(clippy::too_many_arguments)]
    fn route(
        &self,
        ui: &mut Desktop,
        action: input::MouseAction,
        button: Option<MouseButton>,
        pos: Point<Pixels>,
        mods: Modifiers,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<()> {
        // GPUI dispatches a file drop as a button release. Let it reach the
        // drop listener instead of starting or finishing a terminal selection.
        if cx.has_active_drag() {
            return Ok(());
        }
        // A graph drag (wire, waypoint, reconnect) owns the button until
        // release; crossing a terminal must not start a selection.
        if ui.graph.drag.is_some() && action != input::MouseAction::Press {
            return Ok(());
        }
        if action == input::MouseAction::Press && ui.pointer_capture.is_some() {
            // The next press replaces the drag, even when it uses another
            // button or pane. Release the old program's button first.
            ui.cancel_terminal_pointer()?;
        }
        let raw_pos = pos;
        let unprojected = ui.unproject_wall(pos);
        let [cw, ch] = self.cell.map(|n| (n as u32).max(1));
        if let Some(m) = ui.mirrors.get_mut(&self.id) {
            if m.tools.copy_active() {
                // Copy mode owns the pointer: a left click moves its cursor;
                // nothing reaches the program or starts a normal selection.
                if action == input::MouseAction::Press && button == Some(MouseButton::Left) {
                    let x = f32::from(unprojected.x - self.origin.x) / self.scale;
                    let y = f32::from(unprojected.y - self.origin.y) / self.scale;
                    let cell = viewport_cell(x, y, [cw, ch], m.columns, m.rows);
                    m.with_tool_viewport(|tools, vt| {
                        tools.copy_place(vt, cell.x, cell.y as u16);
                        Ok(())
                    })?;
                    ui.refresh(self.id)?;
                    if !window.is_window_active() {
                        Desktop::request_redraw(window);
                    }
                }
                cx.stop_propagation();
                return Ok(());
            }
            if m.tools.mode() == Some("quick_select") {
                cx.stop_propagation();
                return Ok(());
            }
        }
        let bit = content_bit(button);
        let mods = ui.touch.content_packet(self.id, mods,
            if action == input::MouseAction::Press { bit } else { 0 },
            if action == input::MouseAction::Release { bit } else { 0 });
        let config = ui.settings.settings.terminal.as_ref();
        // The masks match TerminalConfig.MouseBinding in the Graffitty
        // client.
        let mask = modifier_mask(mods);
        let bypass = config
            .and_then(|t| t.mouse_bypass_modifiers)
            .unwrap_or(mouse_bindings::SHIFT);
        let bypassed = bypass != 0 && mask & bypass == bypass;
        let Some(button_key) = button else {
            // Buttonless hover motion (DECSET 1003 any-event tracking), deduplicated
            // per cell by the mirror's persistent MouseEncoder.
            if action == input::MouseAction::Motion && !bypassed {
                let Some(m) = ui.mirrors.get_mut(&self.id) else {
                    return Ok(());
                };
                if m.exited || !m.vt.is_mouse_tracking()? {
                    return Ok(());
                }
                let x = f32::from(unprojected.x - self.origin.x) / self.scale;
                let y = f32::from(unprojected.y - self.origin.y) / self.scale;
                let geometry = input::MouseGeometry {
                    screen_width: m.columns as u32 * cw,
                    screen_height: m.rows as u32 * ch,
                    cell_width: cw,
                    cell_height: ch,
                    padding_top: 0,
                    padding_bottom: 0,
                    padding_left: 0,
                    padding_right: 0,
                };
                let bytes = m.encode_mouse(&input::MouseInput {
                    action,
                    button: None,
                    position: (x, y),
                    geometry,
                    ctrl: mods.control,
                    alt: mods.alt,
                    shift: mods.shift,
                    meta: mods.platform,
                })?;
                if !bytes.is_empty() {
                    return ui.send_pane_input(self.id, &bytes);
                }
            }
            return Ok(());
        };
        let right = button_key == MouseButton::Right;
        let index = match button_key {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 3,
            MouseButton::Navigate(NavigationDirection::Back) => 8,
            MouseButton::Navigate(NavigationDirection::Forward) => 9,
        };
        let binding =
            mouse_bindings::lookup(&ui.mouse_bindings, index, mask, bypass).map(str::to_owned);
        let tracking = !bypassed
            && ui.mirrors.get(&self.id).is_some_and(|m| !m.exited && m.vt.is_mouse_tracking().unwrap_or(false));
        let mut binding = pointer_action(binding.as_deref(), button_key, mods, tracking);
        // Preserve ownership of a bound press or tracked program drag if
        // modifiers or mouse tracking change before release.
        let local_selection = ui.local_mouse == Some((self.id, button_key, true))
            && action != input::MouseAction::Press;
        let tracked_capture = action != input::MouseAction::Press
            && ui.pointer_capture.is_some_and(|c| {
                c.kind == CaptureKind::Tracked && c.surface.id == self.id && c.button == button_key
            });
        {
            if action == input::MouseAction::Press {
                ui.local_mouse = None;
            } else if let Some((pane, held, selecting)) = ui.local_mouse
                && held == button_key
            {
                if pane != self.id { return Ok(()); }
                if action == input::MouseAction::Release {
                    ui.local_mouse = None;
                    if ui.pointer_capture.is_some_and(|c| {
                        c.kind == CaptureKind::LocalSelection && c.surface.id == self.id && c.button == button_key
                    }) {
                        ui.pointer_capture = None;
                    }
                }
                cx.stop_propagation();
                if !selecting {
                    return Ok(());
                }
                binding = Some("select");
            } else if let Some(capture) = ui.pointer_capture
                && capture.kind == CaptureKind::Tracked
                && capture.button == button_key
            {
                // Another pane's program holds this button.
                if capture.surface.id != self.id {
                    return Ok(());
                }
                if action == input::MouseAction::Release {
                    ui.pointer_capture = None;
                }
            }
        }
        if !local_selection
            && !tracked_capture
            && (right
                || binding == Some("open_link")
                || ui
                    .link_press
                    .as_ref()
                    .is_some_and(|p| p.button == button_key))
        {
            match action {
                input::MouseAction::Press => {
                    ui.link_press = None;
                    if (binding.is_none() || binding == Some("open_link"))
                        && let Some(uri) = self.link(ui, raw_pos)
                    {
                        ui.link_press = Some(link_menu::Press {
                            target: link_menu::Target {
                                pane: self.id,
                                uri,
                                at: raw_pos,
                            },
                            button: button_key,
                            activate: binding.is_some(),
                            dragged: false,
                        });
                        if binding.is_some() {
                            cx.stop_propagation();
                        }
                        return Ok(());
                    }
                }
                input::MouseAction::Motion
                    if ui
                        .link_press
                        .as_ref()
                        .is_some_and(|p| p.button == button_key) =>
                {
                    return Ok(());
                }
                input::MouseAction::Release
                    if ui
                        .link_press
                        .as_ref()
                        .is_some_and(|p| p.button == button_key) =>
                {
                    let press = ui.link_press.take().unwrap();
                    if !press.dragged
                        && press.target.pane == self.id
                        && !moved(press.target.at, raw_pos)
                        && self.link(ui, raw_pos).as_deref() == Some(press.target.uri.as_str())
                    {
                        if press.activate {
                            open_hyperlink(ui, &press.target.uri, cx);
                        } else {
                            ui.open_link_menu(link_menu::Target { at: raw_pos, ..press.target }, window, cx);
                        }
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        let x = f32::from(unprojected.x - self.origin.x) / self.scale;
        let y = f32::from(unprojected.y - self.origin.y) / self.scale;
        let vt_button = vt_button(button_key);
        let geometry = {
            let Some(m) = ui.mirrors.get_mut(&self.id) else {
                return Ok(());
            };
            let geometry = input::MouseGeometry {
                screen_width: m.columns as u32 * cw,
                screen_height: m.rows as u32 * ch,
                cell_width: cw,
                cell_height: ch,
                padding_top: 0,
                padding_bottom: 0,
                padding_left: 0,
                padding_right: 0,
            };
            let bytes = if bypassed || local_selection || m.exited {
                Vec::new()
            } else {
                m.encode_mouse(&input::MouseInput {
                    action,
                    button: vt_button,
                    position: (x, y),
                    geometry,
                    ctrl: mods.control,
                    alt: mods.alt,
                    shift: mods.shift,
                    meta: mods.platform,
                })?
            };
            let tracked = Capture { surface: *self, button: button_key, kind: CaptureKind::Tracked, at: raw_pos };
            if !bytes.is_empty() {
                if right {
                    cx.stop_propagation();
                }
                ui.send_pane_input(self.id, &bytes)?;
                // The program saw the press: it owns the button until release.
                if action == input::MouseAction::Press {
                    ui.pointer_capture = Some(tracked);
                }
                return Ok(());
            }
            if tracked_capture || (!local_selection && !bypassed && !m.exited && m.vt.is_mouse_tracking()?) {
                if action == input::MouseAction::Press {
                    ui.pointer_capture = Some(tracked);
                }
                cx.stop_propagation();
                return Ok(());
            }
            geometry
        };
        let selecting = Capture { surface: *self, button: button_key, kind: CaptureKind::LocalSelection, at: raw_pos };
        if let Some(name) = binding {
            if action == input::MouseAction::Press {
                ui.local_mouse = Some((self.id, button_key, name == "select"));
                if name == "select" {
                    ui.pointer_capture = Some(selecting);
                }
            }
            cx.stop_propagation();
            if name != "select" {
                if matches!(action, input::MouseAction::Press) {
                    ui.run_mouse_binding(self.id, name, cx)?;
                }
                return Ok(());
            }
            // A drag that began on a title or another control selects nothing here.
            if action != input::MouseAction::Press && !local_selection {
                return Ok(());
            }
        } else {
            return Ok(());
        }
        // Plain unmodified single left-click over a hyperlink opens it on release
        // if the pointer stays within 5 px, while still allowing drag-selection.
        if action == input::MouseAction::Press {
            ui.link_press = if button_key == MouseButton::Left && unmodified(mods) && click_count == 1 {
                self.link(ui, raw_pos).map(|uri| link_menu::Press {
                    target: link_menu::Target {
                        pane: self.id,
                        uri,
                        at: raw_pos,
                    },
                    button: button_key,
                    activate: true,
                    dragged: false,
                })
            } else {
                None
            };
        }
        let Some(m) = ui.mirrors.get_mut(&self.id) else {
            return Ok(());
        };
        // MouseGeometry.viewport_coord: a point past the grid takes its
        // nearest cell, so a drag beyond an edge still extends. Scrolled
        // back, the pane also shows rows below the grid's last one.
        let back = m.scroll.ceil();
        let shown = ui.frames.get(&self.id).map_or(0, |frame| frame.lines.len());
        let below = rows_below(y, ch, m.rows, shown, back as usize);
        let viewport = VtPoint::Viewport(viewport_cell(x, y - below as f32 * ch as f32, [cw, ch], m.columns, m.rows));
        m.vt.scroll_viewport(ScrollViewport::Delta(below as isize - back as isize));
        let mut scroll_from = None;
        let result = (|| -> Result<()> {
            if action == input::MouseAction::Release {
                ui.selection_scroll = None;
                // A pinch took the finger: its drag selected nothing.
                if local_selection && raw_pos == crate::direct_touch::abandoned() {
                    m.selection_extend = None;
                    m.selection_gesture = None;
                    m.vt.set_selection(None)?;
                    return Ok(());
                }
                if local_selection && m.selection_extend.take().is_some() {
                    selection::copy(m, ui.copy_on_select, cx)?;
                } else if local_selection && let Some(gesture) = &mut m.selection_gesture {
                    ReleaseEvent::new()?.apply(gesture, &m.vt, m.vt.grid_ref(viewport).ok())?;
                    selection::copy(m, ui.copy_on_select, cx)?;
                }
                return Ok(());
            }
            let Ok(at) = m.vt.grid_ref(viewport) else {
                return Ok(());
            };
            // Shift+press resizes a selection (graffitty_terminal_core::selection_extend).
            if action == input::MouseAction::Press {
                m.selection_extend = None;
                if button_key == MouseButton::Left && mods.shift {
                    let gesture = match m.selection_gesture.take() {
                        Some(gesture) => gesture,
                        None => Gesture::new()?,
                    };
                    m.selection_extend = Extend::press(&m.vt, &gesture, at.clone());
                    m.selection_gesture = Some(gesture);
                    if m.selection_extend.is_some() {
                        return Ok(());
                    }
                }
            } else if let Some(extend) = &m.selection_extend {
                extend.to(&m.vt, at);
                return Ok(());
            }
            if m.selection_gesture.is_none() {
                m.selection_gesture = Some(Gesture::new()?);
            }
            let gesture = m.selection_gesture.as_mut().unwrap();
            let selection = match action {
                input::MouseAction::Press => {
                    let mut press = PressEvent::new()?;
                    if let Some(boundaries) = &ui.selection_word_boundaries {
                        press.set_word_boundary_codepoints(boundaries)?;
                    }
                    press.set_repeat_interval(std::time::Duration::from_millis(500))?
                        .set_repeat_distance(cw as f64)?
                        .set_time(ui.started.elapsed())?
                        .set_position(x as f64, y as f64)?
                        .apply(gesture, &m.vt, at)?
                }
                input::MouseAction::Motion => {
                    let mut drag = DragEvent::new()?;
                    if let Some(boundaries) = &ui.selection_word_boundaries {
                        drag.set_word_boundary_codepoints(boundaries)?;
                    }
                    drag.set_rectangle(mods.alt)?
                        .set_position(x as f64, y as f64)?
                        .apply(
                            gesture,
                            &m.vt,
                            at,
                            Geometry {
                                columns: m.columns as u32,
                                cell_width: cw,
                                padding_left: 0,
                                screen_height: geometry.screen_height,
                            },
                        )?
                }
                _ => return Ok(()),
            };
            m.vt.set_selection(selection.as_ref())?;
            // A drag held past the top or bottom keeps scrolling (Terminal._process).
            if action == input::MouseAction::Motion
                && matches!(gesture.autoscroll(&m.vt)?, Autoscroll::Up | Autoscroll::Down)
            {
                scroll_from = Some(SelectionScroll {
                    id: self.id, x, y, rectangle: mods.alt, cell: [cw, ch], generation: 0,
                });
            }
            Ok(())
        })();
        m.vt.scroll_viewport(ScrollViewport::Bottom);
        result?;
        match scroll_from {
            Some(mut next) => {
                if let Some(current) = ui.selection_scroll.as_mut().filter(|s| s.id == next.id) {
                    next.generation = current.generation;
                    *current = next;
                } else {
                    ui.start_selection_scroll(next, cx);
                }
            }
            None if action == input::MouseAction::Motion && ui.selection_scroll.is_some_and(|s| s.id == self.id) => ui.selection_scroll = None,
            None => {}
        }
        ui.refresh(self.id)?;
        if action == input::MouseAction::Release
            && ui
                .link_press
                .as_ref()
                .is_some_and(|p| p.button == button_key)
        {
            let press = ui.link_press.take().unwrap();
            if !press.dragged
                && press.target.pane == self.id
                && !moved(press.target.at, raw_pos)
                && self.link(ui, raw_pos).as_deref() == Some(press.target.uri.as_str())
            {
                open_hyperlink(ui, &press.target.uri, cx);
            }
        }
        if !window.is_window_active() {
            Desktop::request_redraw(window);
        }
        Ok(())
    }

    /// The wheel routing for programs that own the screen: copy mode scrolls
    /// the frozen screen, a terminal tracking the mouse gets vertical and
    /// horizontal wheel reports, and the alternate screen with alternate
    /// scroll gets arrow keys. Anything else scrolls the local scrollback in
    /// the pane's own handler.
    fn wheel(&self, ui: &mut Desktop, event: &ScrollEvent, cx: &mut Context<Desktop>) -> Result<()> {
        use graffitty_terminal_core::vt::{screen::Screen, terminal::Mode};
        let release = matches!(event.delta, ScrollDelta::Lines(_))
            || matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::MomentumEnded);
        let mods = ui.touch.wheel_modifiers(self.id, event.modifiers, release);
        let mask = modifier_mask(mods);
        let bypass = ui.settings.settings.terminal.as_ref()
            .and_then(|t| t.mouse_bypass_modifiers)
            .unwrap_or(mouse_bindings::SHIFT);
        let bypassed = bypass != 0 && mask & bypass == bypass;
        let pos = ui.unproject_wall(event.position);
        let multiplier = ui.scroll_multiplier as f32;
        let Some(m) = ui.mirrors.get_mut(&self.id) else {
            return Ok(());
        };
        let copy_mode = m.tools.copy_active();
        if m.tools.mode() == Some("quick_select") {
            return Ok(());
        }
        let tracking = !copy_mode && !m.exited && !bypassed && m.vt.is_mouse_tracking()?;
        let alternate = !copy_mode
            && !m.exited
            && !bypassed
            && !tracking
            && m.vt.active_screen()? == Screen::Alternate
            && m.vt.mode(Mode::ALT_SCROLL)?;
        if !copy_mode && !tracking && !alternate {
            return Ok(());
        }
        cx.stop_propagation();
        // Rows toward older output, as in the local scroll and
        // Graffitty.
        let (rows, cols, precise) = match event.delta {
            ScrollDelta::Lines(d) => (
                crate::scroll_bar::wheel_rows(event, d.y, m.rows),
                crate::scroll_bar::wheel_rows(event, d.x, m.columns),
                false,
            ),
            ScrollDelta::Pixels(d) => (
                f32::from(d.y) / graffitty_scene_core::scroll::PIXELS_PER_ROW as f32,
                f32::from(d.x) / graffitty_scene_core::scroll::PIXELS_PER_ROW as f32,
                true,
            ),
        };
        // Graffitty carries the fraction between events, restarts it after 250
        // ms or a reversal, and lets the first small precise step move one
        // line.
        let now = std::time::Instant::now();
        let lines = accumulate_wheel(&mut ui.wheel_pending, self.id, rows * multiplier, precise, now);
        let h_lines = if tracking && cols != 0. {
            WHEEL_X_PENDING.with(|pending| {
                accumulate_wheel(&mut pending.borrow_mut(), self.id, cols * multiplier, precise, now)
            })
        } else {
            0.
        };
        if lines == 0. && h_lines == 0. {
            return Ok(());
        }
        if copy_mode {
            if lines != 0. {
                m.with_tool_viewport(|tools, vt| {
                    tools.copy_scroll(vt, -(lines as i64));
                    Ok(())
                })?;
                ui.refresh(self.id)?;
                cx.notify();
            }
            return Ok(());
        }
        let _ = m.vt.set_selection(None);
        let mut bytes = Vec::new();
        if tracking {
            let [cw, ch] = self.cell.map(|n| (n as u32).max(1));
            let geometry = input::MouseGeometry {
                screen_width: m.columns as u32 * cw,
                screen_height: m.rows as u32 * ch,
                cell_width: cw,
                cell_height: ch,
                padding_top: 0,
                padding_bottom: 0,
                padding_left: 0,
                padding_right: 0,
            };
            let x = (f32::from(pos.x - self.origin.x) / self.scale).max(0.);
            let y = (f32::from(pos.y - self.origin.y) / self.scale).max(0.);
            if lines != 0. {
                let report = m.encode_mouse(&input::MouseInput {
                    action: input::MouseAction::Press,
                    button: Some(if lines > 0. { input::MouseButton::Four } else { input::MouseButton::Five }),
                    position: (x, y),
                    geometry,
                    ctrl: mods.control,
                    alt: mods.alt,
                    shift: mods.shift,
                    meta: mods.platform,
                })?;
                for _ in 0..graffitty_scene_core::scroll::wheel_repeats(lines) {
                    bytes.extend_from_slice(&report);
                }
            }
            if h_lines != 0. {
                let report = m.encode_mouse(&input::MouseInput {
                    action: input::MouseAction::Press,
                    button: Some(if h_lines > 0. { input::MouseButton::Six } else { input::MouseButton::Seven }),
                    position: (x, y),
                    geometry,
                    ctrl: mods.control,
                    alt: mods.alt,
                    shift: mods.shift,
                    meta: mods.platform,
                })?;
                for _ in 0..graffitty_scene_core::scroll::wheel_repeats(h_lines) {
                    bytes.extend_from_slice(&report);
                }
            }
        } else if lines != 0. {
            let seq: &[u8] = match (m.vt.mode(Mode::DECCKM)?, lines > 0.) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1bOB",
                (false, true) => b"\x1b[A",
                (false, false) => b"\x1b[B",
            };
            for _ in 0..graffitty_scene_core::scroll::wheel_repeats(lines) {
                bytes.extend_from_slice(seq);
            }
        }
        if bytes.is_empty() {
            return Ok(());
        }
        ui.send_pane_input(self.id, &bytes)
    }

    pub fn events(self, mut div: Div, cx: &mut Context<Desktop>) -> Stateful<Div> {
        div = div.on_scroll(cx.listener(move |ui, e: &ScrollEvent, window, cx| {
            if framing::zoom_modifier(e) && !ui.terminal_owns_modified_wheel(e, window, cx) {
                return;
            }
            let r = self.wheel(ui, e, cx);
            ui.result(r, cx);
        }));
        for button in MouseButton::all() {
            div = div
                .on_mouse_down(
                    button,
                    cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                        if ui.begin_right_press(RightTarget::Terminal(self), e) {
                            cx.stop_propagation();
                            return;
                        }
                        ui.click_pane(self.id, cx);
                        ui.focus.focus(window, cx);
                        let r = self.route(
                            ui,
                            input::MouseAction::Press,
                            Some(e.button),
                            e.position,
                            e.modifiers,
                            e.click_count,
                            window,
                            cx,
                        );
                        ui.result(r, cx);
                        cx.notify();
                    }),
                )
                .on_mouse_up(
                    button,
                    cx.listener(move |ui, e: &MouseUpEvent, window, cx| {
                        if ui.is_right_release_handled(e.button) {
                            return;
                        }
                        let r = self.route(
                            ui,
                            input::MouseAction::Release,
                            Some(e.button),
                            e.position,
                            e.modifiers,
                            0,
                            window,
                            cx,
                        );
                        ui.result(r, cx);
                        cx.notify();
                    }),
                );
            div = div.on_mouse_up_out(
                button,
                cx.listener(move |ui, e: &MouseUpEvent, window, cx| {
                    if e.button == MouseButton::Right && ui.right_release_handled {
                        return;
                    }
                    if ui.local_mouse == Some((self.id, button, true)) {
                        let result = self.route(ui, input::MouseAction::Release, Some(button), e.position, e.modifiers, 0, window, cx);
                        ui.result(result, cx);
                        cx.notify();
                    } else if ui
                        .local_mouse
                        .is_some_and(|(id, held, _)| id == self.id && held == button)
                    {
                        ui.local_mouse = None;
                    }
                    if !ui.pointer_capture.is_some_and(|capture| capture.surface.id == self.id) {
                        ui.touch.content_packet(self.id, e.modifiers, 0, content_bit(Some(button)));
                    }
                    if ui
                        .link_press
                        .as_ref()
                        .is_some_and(|p| p.target.pane == self.id && p.button == button)
                    {
                        ui.link_press = None;
                    }
                }),
            );
        }
        div.id(("terminal-surface", self.id))
        .on_hover(cx.listener(move |ui, hovered: &bool, _, cx| {
            if !*hovered {
                ui.unhover_terminal(self.id, cx);
            }
        }))
        .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, window, cx| {
            if ui
                .mirrors
                .get(&self.id)
                .is_some_and(|m| m.tools.mode() == Some("quick_select"))
            {
                cx.stop_propagation();
                return;
            }
            if window.allows_hover_tooltips() {
                ui.hover_terminal(self, e.position, e.modifiers, cx);
            }
            if e.pressed_button == Some(MouseButton::Right) && ui.right_press.is_some() {
                return;
            }
            let wants_hover = e.pressed_button.is_none()
                && ui.mirrors.get(&self.id).is_some_and(|m| {
                    !m.exited && !m.tools.frozen() && m.vt.is_mouse_tracking().unwrap_or(false)
                });
            if e.pressed_button.is_some() || wants_hover {
                let r = self.route(
                    ui,
                    input::MouseAction::Motion,
                    e.pressed_button,
                    e.position,
                    e.modifiers,
                    0,
                    window,
                    cx,
                );
                ui.result(r, cx);
                if e.pressed_button.is_some() {
                    cx.notify();
                }
            }
        }))
    }
}

pub(super) fn moved(start: Point<Pixels>, end: Point<Pixels>) -> bool {
    f32::from(end.x - start.x).hypot(f32::from(end.y - start.y)) >= 5.
}

pub fn modifier_mask(m: Modifiers) -> u32 {
    u32::from(m.shift) * mouse_bindings::SHIFT
        | u32::from(m.alt) * mouse_bindings::ALT
        | u32::from(m.platform) * mouse_bindings::META
        | u32::from(m.control) * mouse_bindings::CTRL
}

fn mouse_key_table_action(
    key_bindings: &mut graffitty_client_core::key_bindings::KeyBindings,
    id: u64,
    name: &str,
) -> bool {
    key_bindings.action(name, Some(id))
}

impl Desktop {
    /// A turn of a wheel direction bound to an action. A trackpad acts once
    /// for each whole row of travel. A wheel notch acts once, and scrolls as
    /// far as an unbound notch.
    pub(super) fn run_wheel_binding(&mut self, id: u64, name: &str, event: &ScrollEvent, cx: &mut Context<Self>) -> Result<()> {
        let scrolls = matches!(name, "scroll_up" | "scroll_down");
        let times = match event.delta {
            ScrollDelta::Pixels(d) => {
                let vertical = d.y != px(0.);
                let rows = f32::from(if vertical { d.y } else { d.x }) / graffitty_scene_core::scroll::PIXELS_PER_ROW as f32
                    * self.scroll_multiplier as f32;
                let now = std::time::Instant::now();
                if vertical {
                    accumulate_wheel(&mut self.wheel_pending, id, rows, false, now)
                } else {
                    WHEEL_X_PENDING.with(|pending| accumulate_wheel(&mut pending.borrow_mut(), id, rows, false, now))
                }.abs()
            }
            ScrollDelta::Lines(d) if scrolls => {
                let lines = if d.y != 0. { d.y.abs() } else { d.x.abs() };
                let Some(m) = self.mirrors.get(&id) else { return Ok(()) };
                let rows = crate::scroll_bar::wheel_rows(event, lines, m.rows);
                rows * self.scroll_multiplier as f32
            }
            ScrollDelta::Lines(_) => 1.,
        };
        if scrolls {
            if times > 0. && let Some(m) = self.mirrors.get_mut(&id) {
                m.scroll += if name == "scroll_up" { times } else { -times };
                self.refresh(id)?;
            }
            return Ok(());
        }
        for _ in 0..times as usize {
            self.run_mouse_binding(id, name, cx)?;
        }
        Ok(())
    }

    pub fn run_mouse_binding(&mut self, id: u64, name: &str, cx: &mut Context<Self>) -> Result<()> {
        use graffitty_client_config::bindings::Action::*;
        if mouse_key_table_action(&mut self.key_bindings, id, name) {
            return Ok(());
        }
        match name {
            "paste_primary" =>
            {
                #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                if let Some(item) = cx.read_from_primary() {
                    self.paste_item(id, item, cx)?;
                }
            }
            "scroll_up" | "scroll_down" => {
                let Some(m) = self.mirrors.get_mut(&id) else {
                    return Ok(());
                };
                m.scroll += if name == "scroll_up" { 1. } else { -1. };
                self.refresh(id)?;
            }
            "open_link" | "ignore" => {}
            s if s.starts_with("send_text:") => self.send_pane_input(id, s["send_text:".len()..].as_bytes())?,
            s => {
                let action = match s {
                    "search" => Find,
                    "quick_select" => QuickSelect,
                    "copy_mode" => CopyMode,
                    "copy_last_output" => CopyLastOutput,
                    "copy" => Copy,
                    "paste" => Paste,
                    "previous_prompt" => PreviousPrompt,
                    "next_prompt" => NextPrompt,
                    "scroll_page_up" => ScrollPageUp,
                    "scroll_page_down" => ScrollPageDown,
                    "scroll_top" => ScrollTop,
                    "scroll_bottom" => ScrollBottom,
                    "increase_font_size" => IncreaseFontSize,
                    "decrease_font_size" => DecreaseFontSize,
                    "reset_font_size" => ResetFontSize,
                    _ => return Ok(()),
                };
                self.perform(action, cx)?;
            }
        }
        Ok(())
    }
}

/// How many rows below the grid's last one `y` is on, among the `shown` rows
/// of a pane scrolled `back` rows.
fn rows_below(y: f32, cell: u32, rows: u16, shown: usize, back: usize) -> usize {
    let row = (y / cell.max(1) as f32).max(0.) as usize;
    (row + 1).saturating_sub(rows.into()).min(shown.saturating_sub(rows.into())).min(back)
}

/// The viewport cell under (`x`, `y`) in terminal pixels, clamped to the
/// grid.
fn viewport_cell(x: f32, y: f32, cell: [u32; 2], columns: u16, rows: u16) -> PointCoordinate {
    PointCoordinate {
        x: (x / cell[0].max(1) as f32).clamp(0., f32::from(columns.saturating_sub(1))) as u16,
        y: (y / cell[1].max(1) as f32).clamp(0., f32::from(rows.saturating_sub(1))) as u32,
    }
}

/// A selection drag waiting past the viewport edge.
#[derive(Clone, Copy)]
pub struct SelectionScroll {
    id: u64,
    x: f32,
    y: f32,
    rectangle: bool,
    cell: [u32; 2],
    generation: u64,
}

/// Terminal.SELECTION_SCROLL_SECS: one row per 15 ms tick.
const SELECTION_SCROLL: std::time::Duration = std::time::Duration::from_millis(15);

impl Desktop {
    /// Ends every terminal pointer gesture: selection autoscroll, a local
    /// selection, a pending link click and a captured drag. A program that
    /// received the press gets its release, so no button stays held.
    /// The state is cleared before anything can fail.
    pub(super) fn cancel_terminal_pointer(&mut self) -> Result<()> {
        self.selection_scroll = None;
        self.local_mouse = None;
        self.link_press = None;
        let capture = self.pointer_capture.take();
        let chord = capture.map(|c| self.touch.cancel_content(c.surface.id)).unwrap_or_default();
        let Some((id, button)) = held_by_program(capture) else { return Ok(()) };
        let capture = capture.unwrap();
        let unprojected = self.unproject_wall(capture.at);
        let x = f32::from(unprojected.x - capture.surface.origin.x) / capture.surface.scale;
        let y = f32::from(unprojected.y - capture.surface.origin.y) / capture.surface.scale;
        let [cw, ch] = capture.surface.cell.map(|n| (n as u32).max(1));
        let Some(m) = self.mirrors.get_mut(&id) else { return Ok(()) };
        if m.exited {
            return Ok(());
        }
        let bytes = m.encode_mouse(&input::MouseInput {
            action: input::MouseAction::Release,
            button: vt_button(button),
            position: (x, y),
            geometry: input::MouseGeometry {
                screen_width: m.columns as u32 * cw,
                screen_height: m.rows as u32 * ch,
                cell_width: cw,
                cell_height: ch,
                padding_top: 0,
                padding_bottom: 0,
                padding_left: 0,
                padding_right: 0,
            },
            ctrl: chord.control,
            alt: chord.alt,
            shift: chord.shift,
            meta: false,
        })?;
        if bytes.is_empty() {
            return Ok(());
        }
        self.send_pane_input(id, &bytes)
    }

    fn start_selection_scroll(&mut self, mut scroll: SelectionScroll, cx: &mut Context<Self>) {
        self.selection_generation += 1;
        scroll.generation = self.selection_generation;
        self.selection_scroll = Some(scroll);
        let generation = scroll.generation;
        cx.spawn(async move |ui, cx| loop {
            cx.background_executor().timer(SELECTION_SCROLL).await;
            let going = ui.update(cx, |ui, cx| {
                let Some(scroll) = ui.selection_scroll.filter(|s| s.generation == generation) else { return false };
                let ticked = ui.selection_scroll_tick(scroll);
                if !matches!(ticked, Ok(true)) {
                    ui.selection_scroll = None;
                }
                let refreshed = ui.refresh(scroll.id);
                ui.result(ticked.map(|_| ()).and(refreshed), cx);
                cx.notify();
                ui.selection_scroll.is_some()
            }).unwrap_or(false);
            if !going { return; }
        }).detach();
    }

    /// One autoscroll tick: scroll a row and extend the selection. Returns
    /// whether the drag still asks to scroll.
    fn selection_scroll_tick(&mut self, scroll: SelectionScroll) -> Result<bool> {
        let boundaries = self.selection_word_boundaries.clone();
        let Some(m) = self.mirrors.get_mut(&scroll.id) else { return Ok(false) };
        let Some(gesture) = m.selection_gesture.as_mut() else { return Ok(false) };
        if !matches!(gesture.autoscroll(&m.vt)?, Autoscroll::Up | Autoscroll::Down) {
            return Ok(false);
        }
        let back = m.scroll.ceil();
        m.vt.scroll_viewport(ScrollViewport::Delta(-(back as isize)));
        let result = (|| -> Result<f32> {
            let before = m.vt.scrollbar()?.offset;
            let mut tick = AutoscrollTickEvent::new()?;
            if let Some(boundaries) = &boundaries {
                tick.set_word_boundary_codepoints(boundaries)?;
            }
            let [cw, ch] = scroll.cell;
            let selection = tick
                .set_rectangle(scroll.rectangle)?
                .set_position(f64::from(scroll.x), f64::from(scroll.y))?
                .apply(
                    gesture,
                    &m.vt,
                    viewport_cell(scroll.x, scroll.y, scroll.cell, m.columns, m.rows),
                    Geometry { columns: m.columns as u32, cell_width: cw, padding_left: 0, screen_height: m.rows as u32 * ch },
                )?;
            m.vt.set_selection(selection.as_ref())?;
            Ok(before as f32 - m.vt.scrollbar()?.offset as f32)
        })();
        m.vt.scroll_viewport(ScrollViewport::Bottom);
        // The viewport moved toward older rows when the offset fell.
        m.scroll = (back + result?).max(0.);
        Ok(true)
    }
}

#[cfg(test)]
mod capture_tests {
    use super::{
        Capture, CaptureKind, CaptureStep, MouseButton, Surface, capture_motion, capture_release,
        held_by_program, input, point, px, vt_button,
    };

    fn capture(kind: CaptureKind) -> Capture {
        let surface = Surface { id: 7, origin: point(px(0.), px(0.)), scale: 1., cell: [8., 16.] };
        Capture { surface, button: MouseButton::Left, kind, at: point(px(4.), px(4.)) }
    }

    #[test]
    fn a_shell_never_gets_a_remote_link() {
        for shell in ["cmd", r"C:\Windows\System32\CMD.EXE", "/bin/sh", "pwsh", "open-link.bat"] {
            assert!(super::is_shell(shell), "{shell}");
        }
        for program in ["open", "/usr/bin/firefox", "xdg-open", r"C:\Program Files\Browser\browser.exe"] {
            assert!(!super::is_shell(program), "{program}");
        }
    }

    #[test]
    fn rows_below_the_grid_are_selectable_only_while_shown() {
        use super::rows_below;
        let below = |y, shown, back| rows_below(y, 20, 10, shown, back);
        assert_eq!(below(199., 12, 5), 0, "the grid's own last row");
        assert_eq!(below(201., 12, 5), 1);
        assert_eq!(below(221., 12, 5), 2);
        assert_eq!(below(900., 12, 5), 2, "a drag past the pane keeps the last shown row");
        assert_eq!(below(221., 12, 0), 0, "at the bottom nothing follows the grid");
        assert_eq!(below(-5., 12, 5), 0);
    }

    #[test]
    fn a_held_drag_routes_outside_its_pane_until_the_button_is_gone() {
        let selecting = Some((7, MouseButton::Left, true));
        for (kind, local) in [(CaptureKind::LocalSelection, selecting), (CaptureKind::Tracked, None)] {
            let c = capture(kind);
            // Motion anywhere in the window with the button held, e.g. above the top row.
            assert_eq!(capture_motion(c, local, true, Some(MouseButton::Left), false), CaptureStep::Route);
            // Another gesture owns the pointer, or another button moves.
            assert_eq!(capture_motion(c, local, true, Some(MouseButton::Left), true), CaptureStep::Ignore);
            assert_eq!(capture_motion(c, local, true, Some(MouseButton::Right), false), CaptureStep::Ignore);
            // The release was lost outside the window, or the pane closed.
            assert_eq!(capture_motion(c, local, true, None, false), CaptureStep::Cancel);
            assert_eq!(capture_motion(c, local, false, Some(MouseButton::Left), false), CaptureStep::Cancel);
            // The release anywhere ends it on the originating pane.
            assert_eq!(capture_release(c, local, true, MouseButton::Left, false), CaptureStep::Route);
            assert_eq!(capture_release(c, local, true, MouseButton::Right, false), CaptureStep::Ignore);
            assert_eq!(capture_release(c, local, false, MouseButton::Left, false), CaptureStep::Cancel);
            // A file drop arrives as a release and keeps the drop target's.
            assert_eq!(capture_release(c, local, true, MouseButton::Left, true), CaptureStep::Forget);
        }
    }

    #[test]
    fn a_selection_capture_whose_local_press_ended_is_forgotten() {
        let c = capture(CaptureKind::LocalSelection);
        for local in [None, Some((7, MouseButton::Left, false)), Some((8, MouseButton::Left, true))] {
            assert_eq!(capture_motion(c, local, true, Some(MouseButton::Left), false), CaptureStep::Forget);
            assert_eq!(capture_release(c, local, true, MouseButton::Left, false), CaptureStep::Forget);
        }
    }

    #[test]
    fn teardown_releases_only_a_button_a_program_received() {
        assert_eq!(held_by_program(Some(capture(CaptureKind::Tracked))), Some((7, MouseButton::Left)));
        // A local selection never reached the program; nothing was held there.
        assert_eq!(held_by_program(Some(capture(CaptureKind::LocalSelection))), None);
        assert_eq!(held_by_program(None), None);
        assert!(matches!(vt_button(MouseButton::Left), Some(input::MouseButton::Left)));
        assert!(matches!(vt_button(MouseButton::Middle), Some(input::MouseButton::Middle)));
    }
}

#[cfg(test)]
mod viewport_cell_tests {
    use super::viewport_cell;

    #[test]
    fn points_past_the_grid_take_the_nearest_cell() {
        let at = |x, y| { let c = viewport_cell(x, y, [10, 20], 80, 24); (c.x, c.y) };
        assert_eq!(at(15., 45.), (1, 2));
        assert_eq!(at(-30., -100.), (0, 0));
        assert_eq!(at(5000., 5000.), (79, 23));
    }
}

#[cfg(test)]
mod link_click_tests {
    use super::{left_click_opens_link, mouse_bindings, Modifiers};

    #[test]
    fn hover_offers_a_link_only_when_the_left_click_would_open_it() {
        let defaults = mouse_bindings::initial(None);
        let plain = Modifiers::default();
        let cmd = Modifiers { platform: true, ..Default::default() };
        let shift = Modifiers { shift: true, ..Default::default() };
        let alt = Modifiers { alt: true, ..Default::default() };
        let bypass = mouse_bindings::SHIFT;
        assert!(left_click_opens_link(&defaults, plain, bypass, false));
        // A mouse-tracking program receives the plain click.
        assert!(!left_click_opens_link(&defaults, plain, bypass, true));
        assert!(left_click_opens_link(&defaults, cmd, bypass, true));
        // Shift bypasses tracking but only selects; Alt selects too.
        assert!(!left_click_opens_link(&defaults, shift, bypass, true));
        assert!(!left_click_opens_link(&defaults, alt, bypass, false));

        let custom = vec![mouse_bindings::MouseBinding { button: 1, modifiers: 0, action: "open_link".into() }];
        assert!(left_click_opens_link(&custom, plain, bypass, true));
        assert!(!left_click_opens_link(&custom, cmd, bypass, false));
        let unbound = vec![mouse_bindings::MouseBinding { button: 1, modifiers: 0, action: String::new() }];
        assert!(!left_click_opens_link(&unbound, plain, bypass, false));
        // Ctrl+Shift selects, as the click itself does: no link hover.
        let ctrl_shift = Modifiers { control: true, shift: true, ..Default::default() };
        assert!(!left_click_opens_link(&defaults, ctrl_shift, bypass, false));
    }

    /// `force_selection`: with no unbypassed tracking program,
    /// Shift+left selects whatever it is bound to; other buttons, and a
    /// tracking program's Shift+left, keep their bindings.
    #[test]
    fn shift_left_selects_over_any_binding() {
        use super::{MouseButton, pointer_action};
        let shift = Modifiers { shift: true, ..Default::default() };
        let ctrl_shift = Modifiers { control: true, shift: true, ..Default::default() };
        assert_eq!(pointer_action(Some("paste_primary"), MouseButton::Left, shift, false), Some("select"));
        assert_eq!(pointer_action(Some("open_link"), MouseButton::Left, ctrl_shift, false), Some("select"));
        assert_eq!(pointer_action(None, MouseButton::Left, shift, false), Some("select"), "unbound Shift+left selects");
        assert_eq!(pointer_action(Some("open_link"), MouseButton::Left, ctrl_shift, true), Some("open_link"));
        assert_eq!(pointer_action(Some("paste_primary"), MouseButton::Middle, shift, false), Some("paste_primary"));
        assert_eq!(pointer_action(Some("open_link"), MouseButton::Left, Modifiers::default(), false), Some("open_link"));
        assert_eq!(pointer_action(Some(""), MouseButton::Left, Modifiers::default(), false), None, "an empty binding is unbound");
    }

    #[test]
    fn ctrl_click_opens_links_and_shift_right_leaves_link_menu_unbound_until_overridden() {
        use super::{MouseButton, modifier_mask, moved, point, pointer_action, px};
        let defaults = mouse_bindings::initial(None);
        let bypass = mouse_bindings::SHIFT;
        let ctrl = Modifiers { control: true, ..Default::default() };
        let cmd = Modifiers { platform: true, ..Default::default() };
        let shift = Modifiers { shift: true, ..Default::default() };

        // Both Ctrl-click and Cmd-click activate links with and without mouse tracking.
        assert!(left_click_opens_link(&defaults, ctrl, bypass, false));
        assert!(left_click_opens_link(&defaults, ctrl, bypass, true));
        assert!(left_click_opens_link(&defaults, cmd, bypass, false));
        // Shift-click always keeps selection rather than opening links.
        assert!(!left_click_opens_link(&defaults, shift, bypass, false));

        // Plain and Shift+right-click stay unbound by default so Surface::route opens the link menu
        // even when mouse tracking is active (Shift bypasses tracking).
        for mods in [Modifiers::default(), shift] {
            let bound = mouse_bindings::lookup(&defaults, 2, modifier_mask(mods), bypass);
            assert_eq!(bound, None);
            assert_eq!(pointer_action(bound, MouseButton::Right, mods, false), None);
        }

        // An explicit right-button binding takes precedence over the link menu.
        let mut custom = defaults.clone();
        custom.insert(0, mouse_bindings::MouseBinding {
            button: 2,
            modifiers: 0,
            action: "select".into(),
        });
        let bound = mouse_bindings::lookup(&custom, 2, 0, bypass);
        assert_eq!(pointer_action(bound, MouseButton::Right, Modifiers::default(), false), Some("select"));

        // Dragging from col 1 to col 4 and back to col 1 latches the drag flag via pointer::moved.
        let col1 = point(px(15.), px(10.));
        let col4 = point(px(45.), px(10.));
        let mut dragged = false;
        dragged |= moved(col1, col4);
        assert!(dragged, "moving across cells must latch drag");
        dragged |= moved(col1, col1);
        assert!(dragged && !moved(col1, col1), "returning to press origin keeps drag latched");
    }
}

#[cfg(test)]
mod mouse_key_table_tests {
    use super::mouse_key_table_action;
    use graffitty_client_core::key_bindings::{KeyBindings, KeyChord, KeySequenceBinding, KeyTableSpec, SequenceKey};
    use std::collections::BTreeMap;
    use std::time::Duration;

    #[test]
    fn mouse_binding_activates_and_pops_key_tables() {
        let mut kb = KeyBindings::new();
        let tables = BTreeMap::from([(
            "nav".into(),
            KeyTableSpec {
                bindings: vec![KeySequenceBinding {
                    keys: vec![SequenceKey::Chord(KeyChord::new("J", false, false, false, false))],
                    action: "scroll_page_down".into(),
                }],
                one_shot: false,
                timeout: Duration::from_secs(1),
            },
        )]);
        kb.configure(Vec::new(), tables, None, Duration::from_secs(1));

        assert!(mouse_key_table_action(&mut kb, 7, "activate_key_table:nav"));
        assert_eq!(kb.active_table(), Some("nav"));
        assert!(mouse_key_table_action(&mut kb, 7, "pop_key_table"));
        assert_eq!(kb.active_table(), None);
        assert!(!mouse_key_table_action(&mut kb, 7, "activate_key_table:missing"));
        assert!(!mouse_key_table_action(&mut kb, 7, "copy"));
    }
}
