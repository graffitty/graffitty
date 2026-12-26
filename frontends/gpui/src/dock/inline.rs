//! Floating panels inside the workspace window, for phones and tablets.
//!
//! A touch screen shows one GPUI window at a time, so a panel in its own
//! window would hide everything. With touch controls an undocked panel
//! floats over the workspace instead:
//! - Drag its title to move it. Near an edge the dock previews it; letting
//!   go there docks it. A tap on the title folds it.
//! - Invisible strips on the left, right and bottom edges and both bottom
//!   corners resize it (MobileDockResize). The top never resizes.
//! - It may hang off the screen, but 44 points of its title stay inside.
//!
//! Its bounds persist with the docks, in the body's points (below the tab bar).
use super::*;

/// MobileDockResize.REACH: how far to each side of an edge a finger resizes.
const REACH: f32 = 16.;
/// DockableWindow.GRAB: how much of the title stays inside the body.
const GRAB: f32 = 44.;
/// The drag threshold: a shorter press on the title is a tap.
const THRESHOLD: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GrabKind {
    Move,
    /// Which edges follow: x -1 left, +1 right; y +1 bottom.
    Resize([i8; 2]),
}

/// A press on an in-window floating panel's title or resize strip.
#[derive(Clone, Copy, Debug)]
pub(super) struct Grab {
    panel: usize,
    /// The raw touch contact that owns it, or `None` for the mouse.
    pub(super) contact: Option<u64>,
    kind: GrabKind,
    /// The pointer at the press, in body points.
    origin: [f32; 2],
    /// The panel as shown at the press.
    initial: [f32; 4],
    /// The saved bounds at the press, restored on cancel.
    saved: [f32; 4],
    moved: bool,
}

impl Desktop {
    /// The body below the tab bar, `[x, y, w, h]` in its own points.
    fn body_area(&self, win: &Window) -> [f32; 4] {
        let view = win.viewport_size();
        [0., 0., f32::from(view.width), (f32::from(view.height) - self.chrome_height()).max(1.)]
    }

    fn body_point(&self, position: Point<Pixels>) -> [f32; 2] {
        [f32::from(position.x), f32::from(position.y) - self.tab_bar_height()]
    }
}

/// DockableWindow._reachable: the origin that keeps [`GRAB`] points of the
/// title inside `area` horizontally and the whole title row vertically.
fn reachable([x, y, w, _]: [f32; 4], [ax, ay, aw, ah]: [f32; 4]) -> [f32; 2] {
    let grab = GRAB.min(w);
    [
        x.min(ax + aw - grab).max(ax - w + grab),
        y.min(ay + ah - FLOATING_TITLE).max(ay),
    ]
}

/// Where saved `bounds` show in `area` (DockableWindow._fit): no larger
/// than the area, the title reachable; folded, only the title row.
fn shown([x, y, w, h]: [f32; 4], area: [f32; 4], folded: bool) -> [f32; 4] {
    let w = w.min(area[2]).max(FLOATING_MIN[0].min(area[2]));
    let h = if folded { FLOATING_TITLE } else { h.min(area[3]).max(FLOATING_TITLE) };
    let [x, y] = reachable([x, y, w, h], area);
    [x, y, w, h]
}

/// MobileDockResize.hit: the edges a press at `[px, py]` resizes, if any.
/// The title row and both top corners never resize.
fn resize_hit([x, y, w, h]: [f32; 4], [px, py]: [f32; 2]) -> Option<[i8; 2]> {
    if py < y + FLOATING_TITLE || px < x - REACH || px > x + w + REACH || py > y + h + REACH {
        return None;
    }
    let horizontal = if (px - x).abs() <= REACH {
        -1
    } else if (px - (x + w)).abs() <= REACH {
        1
    } else {
        0
    };
    let vertical = i8::from((py - (y + h)).abs() <= REACH);
    (horizontal != 0 || vertical != 0).then_some([horizontal, vertical])
}

/// The invisible strips [`resize_hit`] answers for: left, right and bottom,
/// each `[x, y, w, h]` in body points, reaching [`REACH`] outside.
fn resize_strips([x, y, w, h]: [f32; 4]) -> [[f32; 4]; 3] {
    let side = (h - FLOATING_TITLE + REACH).max(0.);
    [
        [x - REACH, y + FLOATING_TITLE, 2. * REACH, side],
        [x + w - REACH, y + FLOATING_TITLE, 2. * REACH, side],
        [x - REACH, y + h - REACH, w + 2. * REACH, 2. * REACH],
    ]
}

/// MobileDockResize.handle: `initial` with `edges` moved by `delta`; the
/// other edges stay, the size keeps [`FLOATING_MIN`], and moving edges
/// stop at `area`.
fn resized([x, y, w, h]: [f32; 4], [ex, ey]: [i8; 2], [dx, dy]: [f32; 2], [ax, ay, aw, ah]: [f32; 4]) -> [f32; 4] {
    let [min_w, min_h] = FLOATING_MIN;
    let (mut left, mut right, mut bottom) = (x, x + w, y + h);
    if ex < 0 {
        left = (x + dx).max(ax).min(right - min_w);
    }
    if ex > 0 {
        right = (right + dx).min(ax + aw).max(left + min_w);
    }
    if ey > 0 {
        bottom = (bottom + dy).min(ay + ah).max(y + min_h);
    }
    [left, y, right - left, bottom - y]
}

impl DockLayout {
    /// Draws an in-window floating panel above the others.
    pub(super) fn raise(&mut self, panel: usize) {
        self.raised.retain(|&p| p != panel);
        self.raised.push(panel);
    }

    /// Forgets an in-window floating panel that docked or closed.
    pub(super) fn release_inline(&mut self, panel: usize) {
        self.raised.retain(|&p| p != panel);
        if self.grab.is_some_and(|g| g.panel == panel) {
            self.grab = None;
        }
    }

    /// Floats a docked panel at `rect` (body points). False if it was not docked.
    fn float_docked(&mut self, panel: usize, rect: [f32; 4]) -> bool {
        let Some(side) = self.columns.iter().position(|c| c.contains(&panel)) else { return false };
        self.columns[side].retain(|&id| id != panel);
        self.floating[panel] = Some(Detached {
            window: None,
            home: side,
            bounds: Rc::new(std::cell::Cell::new(rect)),
        });
        self.raise(panel);
        true
    }

    /// A preview keeps the floating bounds for cancellation but owns the only visible copy.
    fn visible_inline(&self, panel: usize) -> bool {
        self.floating[panel].as_ref().is_some_and(|f| f.window.is_none()) && !self.previewing(panel)
    }

    /// The panels floating inside this window, bottom to top.
    pub(super) fn inline_order(&self) -> Vec<usize> {
        (0..self.panel_count())
            .filter(|p| !self.raised.contains(p))
            .chain(self.raised.iter().copied())
            .filter(|&p| self.visible_inline(p))
            .collect()
    }

    /// Ends `contact`'s grab. A moved title over a previewing dock docks
    /// there; any other end restores the docks. Either way the panel is in
    /// exactly one place. Returns whether a grab ended.
    fn release_grab(&mut self, contact: Option<u64>) -> bool {
        let Some(grab) = self.grab.take_if(|g| g.contact == contact) else { return false };
        if !grab.moved && grab.kind == GrabKind::Move {
            self.folded[grab.panel] = !self.folded[grab.panel];
        }
        // `commit_preview` ends the preview, so ask whether it docks first.
        if grab.moved && grab.kind == GrabKind::Move && self.previewing(grab.panel) {
            self.commit_preview(grab.panel);
            self.take_floating(grab.panel);
            self.release_inline(grab.panel);
        } else {
            self.clear_preview(grab.panel);
        }
        true
    }

    /// The system took `contact`: the docks and the panel go back as they were.
    fn cancel_grab(&mut self, contact: Option<u64>) -> bool {
        let Some(grab) = self.grab.take_if(|g| g.contact == contact) else { return false };
        self.clear_preview(grab.panel);
        if let Some(f) = &self.floating[grab.panel] {
            f.bounds.set(grab.saved);
        }
        true
    }
}

impl Desktop {
    /// Floats a docked panel over the workspace at `rect` (body points).
    pub(super) fn float_inline(&mut self, panel: usize, rect: [f32; 4], cx: &mut Context<Self>) {
        if self.docks.float_docked(panel, rect) {
            cx.notify();
        }
    }

    /// DockableWindow.float_from_drag on a touch screen: the panel floats
    /// with its title under `pointer` and the rest of the drag moves it.
    pub(super) fn detach_inline(
        &mut self,
        panel: usize,
        ratio: f32,
        contact: Option<u64>,
        pointer: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        // DockableWindow.present: the preferred size inside the usable area,
        // the title held at the share of its width it was pressed at.
        let area = self.body_area(win);
        let ([w, h], _) = self.floating_rect(panel, 1.);
        let (width, height) = (w.min(area[2]), h.min(area[3]));
        let grab = [super::grab_x(width, ratio), super::FLOATING_TITLE / 2.];
        let at = self.body_point(pointer);
        let rect = shown([at[0] - grab[0], at[1] - grab[1], width, height], area, false);
        // Only a panel that left its dock follows the finger.
        if !self.docks.float_docked(panel, rect) {
            return;
        }
        self.docks.grab = Some(Grab {
            panel,
            contact,
            kind: GrabKind::Move,
            origin: at,
            initial: rect,
            saved: rect,
            moved: true,
        });
        cx.notify();
        if contact.is_none() {
            self.docks.drag = Some(Drag::Inline);
        }
    }

    fn grab_begin(&mut self, panel: usize, kind: GrabKind, contact: Option<u64>, position: Point<Pixels>, win: &Window, cx: &mut Context<Self>) {
        let Some(saved) = self.docks.floating[panel].as_ref().map(|f| f.bounds.get()) else { return };
        let initial = shown(saved, self.body_area(win), self.docks.folded[panel]);
        self.docks.raise(panel);
        self.docks.grab = Some(Grab { panel, contact, kind, origin: self.body_point(position), initial, saved, moved: false });
        cx.notify();
    }

    /// The grabbing pointer moved: past the threshold the title moves the
    /// panel and previews the dock under the pointer; a strip resizes it.
    pub(super) fn grab_motion(&mut self, contact: Option<u64>, position: Point<Pixels>, win: &Window, cx: &mut Context<Self>) {
        let at = self.body_point(position);
        let Some(grab) = self.docks.grab.as_mut().filter(|g| g.contact == contact) else { return };
        let delta = [at[0] - grab.origin[0], at[1] - grab.origin[1]];
        if !grab.moved && delta[0].hypot(delta[1]) < THRESHOLD {
            return;
        }
        grab.moved = true;
        let grab = *grab;
        let Some(bounds) = self.docks.floating[grab.panel].as_ref().map(|f| f.bounds.clone()) else { return };
        let area = self.body_area(win);
        match grab.kind {
            GrabKind::Move => {
                let [x, y, w, h] = grab.initial;
                let [x, y] = reachable([x + delta[0], y + delta[1], w, h], area);
                let [_, _, saved_w, saved_h] = bounds.get();
                bounds.set([x, y, saved_w, saved_h]);
                self.preview_floating(grab.panel, position, win, cx);
            }
            GrabKind::Resize(edges) => bounds.set(resized(grab.initial, edges, delta, area)),
        }
        cx.notify();
    }

    /// Let go: a title tap folds; a move over a previewing dock docks there.
    pub(super) fn grab_release(&mut self, contact: Option<u64>, cx: &mut Context<Self>) {
        let panel = self.docks.grab.as_ref().map(|g| g.panel);
        if self.docks.release_grab(contact) {
            if let Some(panel) = panel
                && self.docks.folded[panel]
            {
                self.clear_panel_text_menu(panel);
            }
            self.save_docks(cx);
            cx.notify();
        }
    }

    /// The system took the contact: the panel goes back where it was.
    pub(super) fn grab_cancel(&mut self, contact: Option<u64>, cx: &mut Context<Self>) {
        if self.docks.cancel_grab(contact) {
            cx.notify();
        }
    }

    /// A finger landing on a title or resize strip owns the panel until it
    /// lifts; GPUI's recognizer never sees it. Returns whether it is claimed.
    fn touch_grab(&mut self, panel: usize, title: bool, e: &TouchEvent, win: &Window, cx: &mut Context<Self>) -> bool {
        if let Some(grab) = self.docks.grab {
            // A second finger puts a touch-owned panel back (MobileDockResize),
            // and claims the event so an overlapping resize strip cannot
            // immediately start a new grab on the same finger.
            if grab.contact.is_some() {
                self.grab_cancel(grab.contact, cx);
                return true;
            }
            return false;
        }
        let kind = if title {
            GrabKind::Move
        } else {
            let Some(saved) = self.docks.floating[panel].as_ref().map(|f| f.bounds.get()) else { return false };
            let rect = shown(saved, self.body_area(win), self.docks.folded[panel]);
            match resize_hit(rect, self.body_point(e.position)) {
                Some(edges) => GrabKind::Resize(edges),
                None => return false,
            }
        };
        self.grab_begin(panel, kind, Some(e.id.0), e.position, win, cx);
        true
    }

    /// The mouse pressed a title or resize strip (touch controls on a desktop).
    fn mouse_grab(&mut self, panel: usize, title: bool, e: &MouseDownEvent, win: &Window, cx: &mut Context<Self>) {
        if self.docks.grab.is_some() || self.docks.touch_owns_pointer() {
            return;
        }
        let kind = if title {
            GrabKind::Move
        } else {
            let Some(saved) = self.docks.floating[panel].as_ref().map(|f| f.bounds.get()) else { return };
            let rect = shown(saved, self.body_area(win), self.docks.folded[panel]);
            match resize_hit(rect, self.body_point(e.position)) {
                Some(edges) => GrabKind::Resize(edges),
                None => return,
            }
        };
        self.grab_begin(panel, kind, None, e.position, win, cx);
        self.docks.drag = Some(Drag::Inline);
    }

    /// Raw contacts landing on `target` (a title, or a resize strip).
    fn grab_target(&self, panel: usize, title: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || e.phase != TouchPhase::Started
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    let claimed = owner.update(cx, |ui, cx| ui.touch_grab(panel, title, e, window, cx)).unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// The in-window floating panels, bottom to top, each with
    /// DockableWindow chrome: a 24-point title (tap folds, drag moves or
    /// docks), a close button, and invisible resize strips. A panel the dock
    /// is previewing shows there only.
    pub(super) fn inline_panels(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let area = self.body_area(window);
        let mut elements = Vec::new();
        for panel in self.docks.inline_order() {
            let Some(saved) = self.docks.floating[panel].as_ref().map(|f| f.bounds.get()) else { continue };
            let folded = self.docks.folded[panel];
            let [x, y, w, h] = shown(saved, area, folded);
            let name = self.docks.name(panel);
            let title = div()
                .id(("inline-title", panel))
                .role(Role::Button)
                .aria_label(self.label("Click to fold or unfold; drag to move or undock"))
                .on_a11y_action(gpui::accesskit::Action::Click, {
                    let owner = cx.weak_entity();
                    move |_, _, cx| {
                        let _ = owner.update(cx, |ui, cx| {
                            ui.docks.folded[panel] = !ui.docks.folded[panel];
                            if ui.docks.folded[panel] {
                                ui.clear_panel_text_menu(panel);
                            }
                            ui.save_docks(cx);
                            cx.notify();
                        });
                    }
                })
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .pl(px(6.))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .cursor_move()
                .font_family(mod_panel::STRIP_FONT)
                .text_size(px(11.))
                .text_color(rgb(0xa2a4ae))
                .child(self.panel_title(panel))
                .child(self.grab_target(panel, true, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                        ui.mouse_grab(panel, true, e, win, cx);
                        cx.stop_propagation();
                    }),
                );
            let close = div()
                .id(("inline-close", panel))
                .role(Role::Button)
                .aria_label(self.label("Close"))
                .size(px(FLOATING_TITLE))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .relative()
                .text_size(px(11.))
                .text_color(rgb(0xe4e7ed))
                .hover(|close| close.bg(rgb(0xc42b1c)).text_color(gpui::white()))
                .when(self.docks.button_pressed(super::PressButton::Inline(panel)), |close| {
                    close.bg(rgb(0xc42b1c)).text_color(gpui::white())
                })
                .child("×")
                .child(self.button_touch_target(super::PressButton::Inline(panel), cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |ui, _, _, cx| {
                    ui.close_floating(panel, cx);
                    cx.stop_propagation();
                }));
            // DockableWindow.geometry_changed: a narrow panel is compact.
            let compact = w / self.docks.scales[panel] < super::COMPACT;
            let body = (!folded).then(|| self.list_panel(panel, compact, false, Some(self.host_window), window, cx));
            // TranslucentPanelWindow._update_embedded_backdrop: what is behind
            // blurs under the panel's tint.
            let color = self.panel_surface(name);
            let blur = if BACKDROP_BLUR { self.panel_blur(name, color, window.scale_factor()) } else { 0. };
            elements.push(
                div()
                    .id(("inline-panel", panel))
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(w))
                    .h(px(h))
                    // Touches here belong to the panel, never the workspace.
                    .occlude()
                    .rounded(px(DOCK_RADIUS))
                    .when_else(blur > 0., |p| p.child(super::floating_surface(color, blur)), |p| p.bg(color))
                    .text_color(rgb(0xe4e7ed))
                    .flex()
                    .flex_col()
                    .child(div().h(px(FLOATING_TITLE)).flex_shrink_0().flex().child(title).child(close))
                    .children(body.map(|body| div().flex_1().min_h_0().flex().flex_col().child(body)))
                    .child(super::measured(&self.docks.areas[panel]))
                    .into_any_element(),
            );
            if folded {
                continue;
            }
            for (strip, [sx, sy, sw, sh]) in resize_strips([x, y, w, h]).into_iter().enumerate() {
                elements.push(
                    div()
                        .id(("inline-resize", panel * 3 + strip))
                        .role(Role::Splitter)
                        .aria_label(self.label("Drag to resize width and height"))
                        .on_a11y_action(gpui::accesskit::Action::Increment, {
                            let owner = cx.weak_entity();
                            move |_, window, cx| {
                                let _ = owner.update(cx, |ui, cx| {
                                    ui.step_inline_resize(panel, strip, super::SPLITTER_STEP, window, cx);
                                });
                            }
                        })
                        .on_a11y_action(gpui::accesskit::Action::Decrement, {
                            let owner = cx.weak_entity();
                            move |_, window, cx| {
                                let _ = owner.update(cx, |ui, cx| {
                                    ui.step_inline_resize(panel, strip, -super::SPLITTER_STEP, window, cx);
                                });
                            }
                        })
                        .absolute()
                        .left(px(sx))
                        .top(px(sy))
                        .w(px(sw))
                        .h(px(sh))
                        .occlude()
                        .cursor(if strip < 2 { CursorStyle::ResizeLeftRight } else { CursorStyle::ResizeUpDown })
                        .child(self.grab_target(panel, false, cx))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                                ui.mouse_grab(panel, false, e, win, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        elements
    }

    fn step_inline_resize(&mut self, panel: usize, strip: usize, delta: f32, window: &Window, cx: &mut Context<Self>) {
        let Some(detached) = self.docks.floating[panel].as_ref() else { return };
        let area = self.body_area(window);
        let [mut x, mut y, mut w, mut h] = detached.bounds.get();
        match strip {
            0 => {
                let right = x + w;
                w = (w + delta).clamp(FLOATING_MIN[0], area[2].max(FLOATING_MIN[0]));
                x = (right - w).clamp(0., (area[2] - w).max(0.));
            }
            1 => {
                w = (w + delta).clamp(FLOATING_MIN[0], (area[2] - x).max(FLOATING_MIN[0]));
            }
            _ => {
                h = (h + delta).clamp(FLOATING_MIN[1], (area[3] - y).max(FLOATING_MIN[1]));
            }
        }
        y = y.clamp(0., (area[3] - h).max(0.));
        detached.bounds.set([x, y, w, h]);
        self.save_docks(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{FLOATING_MIN, FLOATING_TITLE, Placement, REACH, Room, drop_reach, drop_slot, resize_hit, resize_strips, resized, shown};

    const AREA: [f32; 4] = [0., 0., 390., 760.];

    #[test]
    fn a_floating_panel_keeps_its_title_reachable() {
        // Pushed off the right: 44 points of the title stay.
        assert_eq!(shown([600., 100., 300., 400.], AREA, false), [346., 100., 300., 400.]);
        // Off the left, likewise.
        assert_eq!(shown([-500., 100., 300., 400.], AREA, false), [-256., 100., 300., 400.]);
        // The title row never leaves vertically; the body may.
        assert_eq!(shown([10., -40., 300., 400.], AREA, false)[1], 0.);
        assert_eq!(shown([10., 900., 300., 400.], AREA, false)[1], 760. - FLOATING_TITLE);
        // Inside, nothing moves.
        assert_eq!(shown([20., 30., 300., 400.], AREA, false), [20., 30., 300., 400.]);
    }

    #[test]
    fn a_floating_panel_fits_a_small_screen() {
        // Wider and taller than a phone: shown at the body's size.
        assert_eq!(shown([0., 0., 900., 2000.], AREA, false), [0., 0., 390., 760.]);
        // Folded, only the title row shows; the saved height stays elsewhere.
        assert_eq!(shown([10., 20., 300., 400.], AREA, true), [10., 20., 300., FLOATING_TITLE]);
    }

    #[test]
    fn the_title_row_never_resizes() {
        let rect = [50., 100., 200., 300.];
        // Top edge, top corners and the title itself.
        for at in [[50., 100.], [150., 90.], [250., 110.], [40., 100. + FLOATING_TITLE - 1.]] {
            assert_eq!(resize_hit(rect, at), None, "{at:?}");
        }
        // The body away from its edges is the list's.
        assert_eq!(resize_hit(rect, [150., 250.]), None);
        // Beyond the reach is the workspace's.
        assert_eq!(resize_hit(rect, [50. - REACH - 1., 250.]), None);
    }

    #[test]
    fn edges_and_bottom_corners_resize_with_touch_reach() {
        let rect = [50., 100., 200., 300.];
        assert_eq!(resize_hit(rect, [50. - REACH, 250.]), Some([-1, 0]));
        assert_eq!(resize_hit(rect, [50. + REACH, 250.]), Some([-1, 0]));
        assert_eq!(resize_hit(rect, [250. + 10., 250.]), Some([1, 0]));
        assert_eq!(resize_hit(rect, [150., 400. + REACH]), Some([0, 1]));
        assert_eq!(resize_hit(rect, [45., 405.]), Some([-1, 1]));
        assert_eq!(resize_hit(rect, [255., 395.]), Some([1, 1]));
    }

    #[test]
    fn resize_strips_cover_every_resizing_point() {
        let rect = [50., 100., 200., 300.];
        let strips = resize_strips(rect);
        for y in (60..460).step_by(3) {
            for x in (10..290).step_by(3) {
                let at = [x as f32 + 0.5, y as f32 + 0.5];
                let inside = strips.iter().any(|&[sx, sy, sw, sh]| at[0] >= sx && at[0] < sx + sw && at[1] >= sy && at[1] < sy + sh);
                assert_eq!(resize_hit(rect, at).is_some(), inside, "{at:?}");
            }
        }
    }

    #[test]
    fn resizing_keeps_the_other_edges_and_the_minimum() {
        let rect = [50., 100., 200., 300.];
        // The right edge grows; left, top and bottom stay.
        assert_eq!(resized(rect, [1, 0], [30., 99.], AREA), [50., 100., 230., 300.]);
        // The left edge shrinks to the minimum width, the right edge stays.
        assert_eq!(resized(rect, [-1, 0], [500., 0.], AREA), [250. - FLOATING_MIN[0], 100., FLOATING_MIN[0], 300.]);
        // The bottom-left corner: both axes, the top never.
        assert_eq!(resized(rect, [-1, 1], [-20., 40.], AREA), [30., 100., 220., 340.]);
        // Up to the minimum height.
        assert_eq!(resized(rect, [0, 1], [0., -900.], AREA)[3], FLOATING_MIN[1]);
        // Moving edges stop at the body.
        assert_eq!(resized(rect, [1, 1], [900., 900.], AREA), [50., 100., 340., 660.]);
        assert_eq!(resized(rect, [-1, 0], [-900., 0.], AREA)[0], 0.);
    }

    #[test]
    fn empty_edges_take_a_touch_drop_56_points_out() {
        let mut settled = Placement {
            columns: [vec![], vec![], vec![], vec![]],
            widths: [120., 44., 220., 28.],
            rows: vec![0; 6],
            band_rows: [vec![], vec![]],
            weights: vec![1.; 6],
        };
        let room = Room { gap: 8., center: 120. };
        let allowed = [true, true, false, false];
        let view = [390., 760.];
        let at = [45., 300.];
        assert_eq!(drop_slot(allowed, [0.; 4], &settled, 1, at, view, drop_reach(false), room), None);
        assert_eq!(drop_slot(allowed, [0.; 4], &settled, 1, at, view, drop_reach(true), room), Some((0, 0)));
        assert_eq!(drop_slot(allowed, [0.; 4], &settled, 1, [390. - 50., 300.], view, drop_reach(true), room), Some((1, 0)));
        assert_eq!(drop_slot(allowed, [0.; 4], &settled, 1, [390. - 60., 300.], view, drop_reach(true), room), None);
        // An occupied edge reaches as far as its dock.
        settled.columns[0] = vec![0];
        assert_eq!(drop_slot(allowed, [120., 0., 0., 0.], &settled, 1, [100., 300.], view, drop_reach(true), room), Some((0, 0)));
    }
}

/// The production grab release on [`DockLayout`]: a continuous drag from a
/// dock, through another dock's preview, ends with exactly one copy.
#[cfg(test)]
mod grab_tests {
    use super::super::{DockLayout, SESSIONS};
    use super::{Grab, GrabKind, Slot};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    const RECT: [f32; 4] = [40., 80., 260., 360.];
    const FINGER: Option<u64> = Some(7);

    /// Sessions pulled off the left dock (beside Agents) and held floating;
    /// another panel docked on the right.
    fn detached() -> DockLayout {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, true);
        docks.columns = [vec![0, SESSIONS], vec![2], vec![], vec![]];
        assert!(docks.float_docked(SESSIONS, RECT));
        docks.grab = Some(Grab { panel: SESSIONS, contact: FINGER, kind: GrabKind::Move, origin: [60., 90.], initial: RECT, saved: RECT, moved: true });
        docks
    }

    /// `update_floating_preview` for a slot already hit-tested.
    fn preview(docks: &mut DockLayout, slot: Option<Slot>) {
        if docks.settled.is_none() {
            docks.settled = Some(docks.placement());
        }
        let settled = docks.settled.clone().unwrap();
        docks.show_slot(SESSIONS, slot, &settled);
        if slot.is_none() {
            docks.settled = None;
        }
    }

    fn right(index: usize) -> Option<Slot> {
        Some(Slot { side: 1, index, row: None })
    }

    /// Docked sides, and whether it floats.
    fn copies(docks: &DockLayout) -> (Vec<usize>, bool) {
        ((0..4).filter(|&s| docks.columns[s].contains(&SESSIONS)).collect(), docks.floating[SESSIONS].is_some())
    }

    #[test]
    fn moving_across_preview_slots_shows_one_panel_before_lift() {
        let mut docks = detached();
        for slot in [right(0), right(1), right(1), None, right(0), None] {
            let docked = slot.is_some();
            preview(&mut docks, slot);
            assert!(docks.grab.is_some());
            assert_eq!(docks.visible_inline(SESSIONS), !docked);
            let copies = docks.columns.iter().flatten().filter(|&&p| p == SESSIONS).count();
            assert_eq!(copies, usize::from(docked));
        }
    }

    #[test]
    fn releasing_over_a_preview_docks_exactly_one_copy() {
        let mut docks = detached();
        preview(&mut docks, right(0));
        preview(&mut docks, right(1));
        assert_eq!(docks.columns[1], [2, SESSIONS], "further right moves the one preview");
        assert!(!docks.release_grab(Some(8)), "another finger's lift is not this grab's");
        assert!(docks.release_grab(FINGER));
        assert_eq!(copies(&docks), (vec![1], false));
        assert!(docks.settled.is_none() && docks.grab.is_none() && !docks.raised.contains(&SESSIONS));
    }

    #[test]
    fn canceling_a_preview_leaves_only_the_floating_panel() {
        let mut docks = detached();
        preview(&mut docks, right(0));
        docks.floating[SESSIONS].as_ref().unwrap().bounds.set([300., 300., 260., 360.]);
        assert!(docks.cancel_grab(FINGER));
        assert_eq!(copies(&docks), (vec![], true));
        assert_eq!(docks.columns[1], [2]);
        assert_eq!(docks.floating[SESSIONS].as_ref().unwrap().bounds.get(), RECT);
    }

    #[test]
    fn releasing_away_from_any_dock_keeps_it_floating() {
        // Into the preview and back out, or never near a dock.
        for visit in [true, false] {
            let mut docks = detached();
            if visit {
                preview(&mut docks, right(0));
                preview(&mut docks, None);
            }
            assert!(docks.release_grab(FINGER));
            assert_eq!(copies(&docks), (vec![], true));
            assert_eq!(docks.columns[1], [2]);
            assert!(docks.settled.is_none());
        }
    }

    #[test]
    fn folded_title_survives_cancellation_preview_exit_and_redocking() {
        let mut docks = detached();
        let drag = docks.grab.unwrap();
        docks.grab = Some(Grab { moved: false, ..drag });
        assert!(docks.release_grab(FINGER));
        assert!(docks.folded[SESSIONS]);
        for contact in [FINGER, None] {
            docks.grab = Some(Grab { contact, moved: false, ..drag });
            assert!(docks.cancel_grab(contact));
            assert!(!docks.release_grab(contact));
            assert!(docks.folded[SESSIONS]);
        }
        docks.grab = Some(drag);
        preview(&mut docks, right(0));
        preview(&mut docks, None);
        assert!(docks.release_grab(FINGER));
        assert!(docks.folded[SESSIONS] && docks.visible_inline(SESSIONS));
        assert_eq!(docks.floating[SESSIONS].as_ref().unwrap().bounds.get(), RECT);
        docks.grab = Some(drag);
        preview(&mut docks, right(0));
        assert!(docks.release_grab(FINGER));
        assert_eq!(copies(&docks), (vec![1], false));
        assert!(docks.folded[SESSIONS]);
        assert!(docks.float_docked(SESSIONS, RECT));
        assert!(docks.folded[SESSIONS] && docks.visible_inline(SESSIONS));
    }

    #[test]
    fn title_tap_without_move_toggles_fold_and_restores_expanded_height() {
        const AREA: [f32; 4] = [0., 0., 390., 760.];
        let mut docks = detached();
        assert_eq!(super::FLOATING_TITLE, 24.);
        assert!(!docks.folded[SESSIONS]);

        docks.grab = Some(Grab {
            panel: SESSIONS,
            contact: FINGER,
            kind: GrabKind::Move,
            origin: [60., 90.],
            initial: RECT,
            saved: RECT,
            moved: false,
        });
        assert!(docks.release_grab(FINGER));
        assert!(docks.folded[SESSIONS]);
        assert_eq!(copies(&docks), (vec![], true));
        let saved = docks.floating[SESSIONS].as_ref().unwrap().bounds.get();
        assert_eq!(saved, RECT);
        assert_eq!(
            super::shown(saved, AREA, docks.folded[SESSIONS]),
            [RECT[0], RECT[1], RECT[2], super::FLOATING_TITLE]
        );

        // A second unmoved title tap restores the expanded floating panel height.
        docks.grab = Some(Grab {
            panel: SESSIONS,
            contact: FINGER,
            kind: GrabKind::Move,
            origin: [60., 90.],
            initial: [RECT[0], RECT[1], RECT[2], super::FLOATING_TITLE],
            saved: RECT,
            moved: false,
        });
        assert!(docks.release_grab(FINGER));
        assert!(!docks.folded[SESSIONS]);
        assert_eq!(super::shown(saved, AREA, docks.folded[SESSIONS]), RECT);

        // An unmoved resize touch never toggles fold.
        docks.grab = Some(Grab {
            panel: SESSIONS,
            contact: FINGER,
            kind: GrabKind::Resize([1, 1]),
            origin: [300., 440.],
            initial: RECT,
            saved: RECT,
            moved: false,
        });
        assert!(docks.release_grab(FINGER));
        assert!(!docks.folded[SESSIONS]);
    }

    #[test]
    fn canceled_resize_restores_saved_rect_without_docking_preview() {
        const AREA: [f32; 4] = [0., 0., 390., 760.];
        let mut docks = detached();
        docks.grab = Some(Grab {
            panel: SESSIONS,
            contact: FINGER,
            kind: GrabKind::Resize([1, 1]),
            origin: [300., 440.],
            initial: RECT,
            saved: RECT,
            moved: true,
        });
        let grown = super::resized(RECT, [1, 1], [20., 20.], AREA);
        assert_eq!(grown, [40., 80., 280., 380.]);
        docks.floating[SESSIONS].as_ref().unwrap().bounds.set(grown);
        assert_eq!(copies(&docks), (vec![], true));

        assert!(!docks.cancel_grab(Some(8)), "another finger's cancel is not this grab's");
        assert!(docks.grab.is_some());
        assert_eq!(docks.floating[SESSIONS].as_ref().unwrap().bounds.get(), grown);

        assert!(docks.cancel_grab(FINGER));
        assert!(docks.grab.is_none());
        assert_eq!(copies(&docks), (vec![], true));
        assert_eq!(docks.floating[SESSIONS].as_ref().unwrap().bounds.get(), RECT);

        // Releasing a resize grab never commits a dock preview even if one is active.
        docks.grab = Some(Grab {
            panel: SESSIONS,
            contact: FINGER,
            kind: GrabKind::Resize([1, 0]),
            origin: [300., 200.],
            initial: RECT,
            saved: RECT,
            moved: true,
        });
        preview(&mut docks, right(0));
        assert!(docks.previewing(SESSIONS));
        assert!(docks.release_grab(FINGER));
        assert!(!docks.previewing(SESSIONS));
        assert_eq!(copies(&docks), (vec![], true));
        assert_eq!(docks.columns[1], [2]);
        assert!(docks.settled.is_none());
    }

    /// Lifecycle on GPUI's inline floating panels: float at `(100, 120)`, move
    /// `(+30, +20)` and resize both axes `(+40, +30)` (with `FLOATING_TITLE` inside
    /// the panel bounds), hide/show via `docks.hidden`, dock back via preview
    /// commit, and close cleanly.
    #[test]
    fn inline_floating_panel_move_resize_hide_dock_and_close_lifecycle() {
        const AREA: [f32; 4] = [0., 0., 900., 700.];
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, true);
        docks.columns = [vec![0, SESSIONS], vec![2], vec![], vec![]];

        let initial = [100., 120., 300., 400.];
        assert!(docks.float_docked(SESSIONS, initial));
        assert!(docks.visible_inline(SESSIONS));
        assert_eq!(super::shown(initial, AREA, false), initial);

        // Move (+30, +20) and resize both axes (+40, +30): title bar stays inside
        // the panel rectangle that `floating_surface` fills with `.inset_0()`.
        let moved = [initial[0] + 30., initial[1] + 20., initial[2], initial[3]];
        let grown = super::resized(moved, [1, 1], [40., 30.], AREA);
        assert_eq!(grown, [130., 140., 340., 430.]);
        assert!(grown[3] > super::FLOATING_TITLE);
        docks.floating[SESSIONS].as_ref().unwrap().bounds.set(grown);
        assert_eq!(super::shown(docks.floating[SESSIONS].as_ref().unwrap().bounds.get(), AREA, false), grown);

        // Hiding docks hides inline panels in `dock.rs:2648`, and showing restores
        // the exact floating bounds without losing the inline panel.
        docks.hidden = true;
        assert!(docks.panel_open(SESSIONS));
        assert!(!docks.panel_visible(SESSIONS));
        assert!(!docks.sessions_visible_in_window());
        docks.hidden = false;
        assert!(docks.panel_visible(SESSIONS));
        assert!(docks.sessions_visible_in_window());
        assert!(docks.visible_inline(SESSIONS));
        assert_eq!(docks.floating[SESSIONS].as_ref().unwrap().bounds.get(), grown);

        // Docking via preview commit removes the inline floating state cleanly.
        docks.grab = Some(Grab {
            panel: SESSIONS,
            contact: FINGER,
            kind: GrabKind::Move,
            origin: [150., 150.],
            initial: grown,
            saved: grown,
            moved: true,
        });
        preview(&mut docks, right(0));
        assert!(!docks.visible_inline(SESSIONS), "preview hides the floating copy");
        assert!(docks.release_grab(FINGER));
        assert!(!docks.visible_inline(SESSIONS));
        assert_eq!(copies(&docks), (vec![1], false));
        assert!(!docks.raised.contains(&SESSIONS));

        // Re-floating and closing removes floating state, raised order, and grabs.
        assert!(docks.float_docked(SESSIONS, grown));
        assert!(docks.visible_inline(SESSIONS));
        assert!(docks.panel_open(SESSIONS));
        assert!(docks.panel_visible(SESSIONS));
        assert!(docks.sessions_visible_in_window());
        assert!(docks.close_floating_panel(SESSIONS).is_some());
        docks.release_inline(SESSIONS);
        assert!(!docks.visible_inline(SESSIONS));
        assert!(!docks.panel_open(SESSIONS));
        assert!(!docks.panel_visible(SESSIONS));
        assert!(!docks.sessions_visible_in_window());
        assert_eq!(copies(&docks), (vec![], false));
        assert!(!docks.raised.contains(&SESSIONS));
        assert!(docks.grab.is_none());
    }
}
