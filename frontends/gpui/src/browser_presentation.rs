//! GPUI adapter for the shared Chromium presentation mode policy.
use super::*;
use graffitty_client_core::chromium_presentation::{
    self, PresentationState, Transition,
};
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

/// Outcome of feeding a touch move into presentation mode tracking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TouchMoveOutcome {
    /// Not a presentation reveal gesture; forward to workspace touch arena.
    PassThrough,
    /// Downward drag from top of pane just revealed the exit pill.
    Revealed,
    /// Contact already revealed the exit pill; keep consuming until lift.
    Consumed,
}

/// Per-window presentation state for Chromium panes.
pub(crate) struct BrowserPresentation {
    states: BTreeMap<u64, PresentationState>,
    epoch: Instant,
    esc_exited_pane: Option<u64>,
    wake: Option<(u64, gpui::Task<()>)>,
    /// Window bounds of presenting Chromium panes drawn this frame.
    pub(crate) pane_bounds: Rc<RefCell<BTreeMap<u64, Bounds<Pixels>>>>,
    /// Window bounds of visible exit pills drawn this frame.
    pub(crate) pill_bounds: Rc<RefCell<BTreeMap<u64, Bounds<Pixels>>>>,
    /// Active top-edge touch contact `(pane_id, touch_id)`.
    touch_pane: Option<(u64, i32)>,
    /// Touch contact ID whose drag revealed the pill and is consumed until lift.
    touch_consumed: Option<i32>,
}

impl Default for BrowserPresentation {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
            epoch: Instant::now(),
            esc_exited_pane: None,
            wake: None,
            pane_bounds: Default::default(),
            pill_bounds: Default::default(),
            touch_pane: None,
            touch_consumed: None,
        }
    }
}

impl BrowserPresentation {
    pub(crate) fn begin_frame(&self) {
        self.pane_bounds.borrow_mut().clear();
        self.pill_bounds.borrow_mut().clear();
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    pub(crate) fn is_presenting(&self, id: u64) -> bool {
        self.states.get(&id).is_some_and(PresentationState::is_active)
    }

    pub(crate) fn pill_progress(&mut self, id: u64, window: &mut Window) -> f32 {
        let now = self.now_ms();
        let Some(state) = self.states.get_mut(&id) else { return 0. };
        let (progress, animating) = state.pill_frame(now);
        if animating { window.request_animation_frame(); }
        progress
    }

    pub(crate) fn is_pill_visible(&self, id: u64) -> bool {
        self.states
            .get(&id)
            .is_some_and(PresentationState::is_pill_visible)
    }

    pub(crate) fn on_pill(&self, at: Point<Pixels>) -> bool {
        self.pill_bounds.borrow().values().any(|b| b.contains(&at))
    }

    pub(crate) fn set(&mut self, id: u64, enabled: bool) -> Transition {
        if enabled {
            let tr = self.states.entry(id).or_default().enter();
            if tr.presentation_changed && self.esc_exited_pane == Some(id) {
                self.esc_exited_pane = None;
            }
            tr
        } else {
            let tr = self
                .states
                .get_mut(&id)
                .map_or_else(Transition::default, PresentationState::exit);
            self.states.remove(&id);
            if self.touch_pane.is_some_and(|(pane, _)| pane == id) {
                self.touch_pane = None;
            }
            tr
        }
    }

    #[cfg(test)]
    pub(crate) fn toggle(&mut self, id: u64) -> Transition {
        let next = !self.is_presenting(id);
        self.set(id, next)
    }

    pub(crate) fn pointer_moved(
        &mut self,
        id: u64,
        local: [f32; 2],
        pane_size: [f32; 2],
        now_ms: u64,
    ) -> Transition {
        self.states
            .get_mut(&id)
            .map_or_else(Transition::default, |state| {
                state.pointer_moved(Some(local), pane_size, now_ms)
            })
    }

    pub(crate) fn pointer_left(&mut self, id: u64, now_ms: u64) -> Transition {
        self.states
            .get_mut(&id)
            .map_or_else(Transition::default, |state| state.pointer_left(now_ms))
    }

    pub(crate) fn touch_down(
        &mut self,
        touch_id: i32,
        at: Point<Pixels>,
        already_active_fingers: bool,
    ) -> bool {
        if already_active_fingers {
            self.touch_cancel();
            return false;
        }
        if self.on_pill(at) {
            self.touch_cancel();
            return false;
        }
        let target = {
            let bounds = self.pane_bounds.borrow();
            bounds.iter().find_map(|(&id, b)| {
                b.contains(&at).then_some((
                    id,
                    [f32::from(at.x - b.origin.x), f32::from(at.y - b.origin.y)],
                    [f32::from(b.size.width), f32::from(b.size.height)],
                ))
            })
        };
        self.touch_cancel();
        let Some((id, local, size)) = target else {
            return false;
        };
        let Some(state) = self.states.get_mut(&id) else {
            return false;
        };
        if state.touch_down(touch_id, local, size) {
            self.touch_pane = Some((id, touch_id));
            true
        } else {
            false
        }
    }

    pub(crate) fn touch_move(
        &mut self,
        touch_id: i32,
        at: Point<Pixels>,
        now_ms: u64,
    ) -> (TouchMoveOutcome, Transition) {
        let Some((id, tracked)) = self.touch_pane else {
            return (TouchMoveOutcome::PassThrough, Transition::default());
        };
        if tracked != touch_id {
            return (TouchMoveOutcome::PassThrough, Transition::default());
        }
        let local = {
            let bounds = self.pane_bounds.borrow();
            bounds
                .get(&id)
                .map(|b| [f32::from(at.x - b.origin.x), f32::from(at.y - b.origin.y)])
        };
        let Some(local) = local else {
            self.touch_cancel();
            return (TouchMoveOutcome::PassThrough, Transition::default());
        };
        let Some(state) = self.states.get_mut(&id) else {
            self.touch_cancel();
            return (TouchMoveOutcome::PassThrough, Transition::default());
        };
        let tr = state.touch_move(touch_id, local, now_ms);
        if self.touch_consumed == Some(touch_id) {
            return (TouchMoveOutcome::Consumed, tr);
        }
        if tr.touch_revealed {
            self.touch_consumed = Some(touch_id);
            return (TouchMoveOutcome::Revealed, tr);
        }
        if !state.is_touch_tracking(touch_id) {
            self.touch_pane = None;
        }
        (TouchMoveOutcome::PassThrough, tr)
    }

    pub(crate) fn touch_up_or_cancel(&mut self, touch_id: i32) -> bool {
        if let Some((id, tracked)) = self.touch_pane
            && tracked == touch_id
        {
            if let Some(state) = self.states.get_mut(&id) {
                state.touch_up_or_cancel(Some(touch_id));
            }
            self.touch_pane = None;
        }
        if self.touch_consumed == Some(touch_id) {
            self.touch_consumed = None;
            return true;
        }
        false
    }

    pub(crate) fn touch_cancel(&mut self) {
        if let Some((id, _)) = self.touch_pane.take()
            && let Some(state) = self.states.get_mut(&id)
        {
            state.touch_up_or_cancel(None);
        }
        self.touch_consumed = None;
    }

    /// Processes an Escape key event for Chromium pane `id`.
    ///
    /// Returns `(consumed, exited)`:
    /// - `consumed`: whether the caller should NOT forward the Escape event to the page.
    /// - `exited`: whether holding Escape for 1500 ms just exited presentation mode.
    pub(crate) fn escape_key(
        &mut self,
        id: u64,
        action: input::KeyAction,
        has_modifiers: bool,
        now_ms: u64,
    ) -> (bool, bool) {
        if !self.is_presenting(id) {
            if self.esc_exited_pane == Some(id) {
                if action == input::KeyAction::Release {
                    self.esc_exited_pane = None;
                }
                return (true, false);
            }
            return (false, false);
        }
        let Some(state) = self.states.get_mut(&id) else {
            return (false, false);
        };
        match action {
            input::KeyAction::Press | input::KeyAction::Repeat => {
                let tr = state.escape_down(action == input::KeyAction::Repeat, has_modifiers, now_ms);
                if tr.exited {
                    self.states.remove(&id);
                    self.esc_exited_pane = Some(id);
                    return (true, true);
                }
                (false, false)
            }
            input::KeyAction::Release => {
                state.escape_up();
                (false, false)
            }
            _ => (false, false),
        }
    }

    pub(crate) fn sync_focus(&mut self, focused: Option<u64>) {
        for (&id, state) in &mut self.states {
            if Some(id) != focused {
                state.focus_lost();
            }
        }
        if self.esc_exited_pane != focused {
            self.esc_exited_pane = None;
        }
    }

    pub(crate) fn focus_lost_all(&mut self) {
        for state in self.states.values_mut() {
            state.focus_lost();
        }
        self.esc_exited_pane = None;
        self.touch_cancel();
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(u64) -> bool) {
        self.states.retain(|&id, _| keep(id));
        if let Some(id) = self.esc_exited_pane
            && !keep(id)
        {
            self.esc_exited_pane = None;
        }
        if self.touch_pane.is_some_and(|(id, _)| !self.states.contains_key(&id)) {
            self.touch_pane = None;
            self.touch_consumed = None;
        }
    }

    pub(crate) fn next_deadline_ms(&self) -> Option<u64> {
        self.states
            .values()
            .filter_map(PresentationState::next_deadline_ms)
            .min()
    }

    /// Advances all presenting panes' timers to `now_ms`.
    /// Returns `(changed, exited_panes)`.
    pub(crate) fn tick(&mut self, focused: Option<u64>, now_ms: u64) -> (bool, Vec<u64>) {
        let mut changed = false;
        let mut exited = Vec::new();
        for (&id, state) in &mut self.states {
            if state.is_esc_held() && Some(id) != focused {
                state.focus_lost();
            }
            let tr = state.tick(now_ms);
            if tr.presentation_changed || tr.pill_changed {
                changed = true;
            }
            if tr.exited {
                exited.push(id);
            }
        }
        for &id in &exited {
            self.states.remove(&id);
            self.esc_exited_pane = Some(id);
            if self.touch_pane.is_some_and(|(pane, _)| pane == id) {
                self.touch_pane = None;
            }
        }
        (changed, exited)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolbarAction {
    Zoom(i8),
    Resolution(Option<u32>),
    Fit,
    Present,
    Info,
}

/// Request video detail separately from CSS layout. A connection can cap
/// the requested height. The center button returns to automatic sizing.
fn resolution_steps(current: u32) -> [Option<u32>; 2] {
    let tiers = [360, 540, 720, 1080, 1440, 2160];
    [tiers.into_iter().rev().find(|&h| h < current),
     tiers.into_iter().find(|&h| h > current)]
}

fn toolbar_menu_entries(info_checked: bool) -> [(ToolbarAction, &'static str, Option<bool>); 2] {
    [
        (ToolbarAction::Present, "Presentation mode", None),
        (ToolbarAction::Info, "Session information", Some(info_checked)),
    ]
}

fn toggle_browser_info_state(info: &mut std::collections::BTreeSet<u64>, pane: u64) -> bool {
    if info.remove(&pane) {
        false
    } else {
        info.insert(pane);
        true
    }
}

impl Desktop {
    pub(crate) fn is_browser_presenting(&self, id: u64) -> bool {
        self.browser_presentation.is_presenting(id)
    }

    pub(crate) fn toggle_browser_presentation(&mut self, id: u64, cx: &mut Context<Self>) {
        let next = !self.is_browser_presenting(id);
        self.set_browser_presentation(id, next, cx);
    }

    pub(crate) fn set_browser_presentation(
        &mut self,
        id: u64,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if id < pane_id::CHROMIUM_BASE || !self.metadata.contains_key(&id) {
            return;
        }
        let tr = self.browser_presentation.set(id, enabled);
        if !tr.presentation_changed {
            return;
        }
        if enabled {
            self.pane = Some(id);
            if self.address.pane == Some(id) {
                self.address = Default::default();
            }
            self.browser_info.remove(&id);
            self.browser_toolbar_menu = None;
            if self.tab_menu.open && self.lists_pages(id) {
                self.tab_menu.open = false;
            }
            if self.hovered_header == Some(id) {
                self.hovered_header = None;
            }
        }
        self.schedule_browser_presentation_timer(cx);
        cx.notify();
    }

    pub(crate) fn open_browser_toolbar_menu(
        &mut self,
        id: u64,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.popup_menus.borrow_mut().reopen("browser-toolbar-menu");
        self.browser_toolbar_menu = Some((id, at));
        cx.notify();
    }

    pub(crate) fn browser_toolbar_menu_overlay(
        &self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (pane, at) = self.browser_toolbar_menu?;
        if !self.metadata.contains_key(&pane) {
            return None;
        }
        let scale = self.browser_scale.get(&pane).copied().unwrap_or_default();
        let mut items = Vec::new();
        if self.metadata[&pane]["state"]["nativeVisible"] != true {
            use context_menu::Item;
            let zoom = |label: String, direction| {
                Item::new(label, ToolbarAction::Zoom(direction))
                    .disabled(direction != 0 && scale.adjusted(direction) == scale)
            };
            items.push(Some(zoom(self.label("Zoom"), 0).buttons(vec![
                zoom("−".into(), -1),
                zoom(format!("{}%", scale.percent()), 0),
                zoom("+".into(), 1),
            ])));
            let requested = self.browser_resolution.get(&pane).copied();
            let current = requested.or_else(|| self.video_viewports.get(&pane).map(|view| view.height))
                .unwrap_or(1080).clamp(360, 2160);
            let [lower, higher] = resolution_steps(current);
            let label = requested.map_or_else(|| self.label("Auto"), |h| format!("{h}p"));
            let resolution = |text: String, height| Item::new(text, ToolbarAction::Resolution(height));
            items.push(Some(resolution(self.label("Resolution"), None).buttons(vec![
                resolution("−".into(), lower).disabled(lower.is_none()),
                resolution(label, None),
                resolution("+".into(), higher).disabled(higher.is_none()),
            ])));
            items.push(Some(Item::new(self.label("Fit to Pane"), ToolbarAction::Fit).check(scale.fit)));
            items.push(None);
        }
        items.extend(toolbar_menu_entries(self.browser_info.contains(&pane))
            .into_iter()
            .map(|(action, label, checked)| {
                let item = context_menu::Item::new(self.label(label), action);
                Some(match (action, checked) {
                    (ToolbarAction::Present, _) => item.icon(context_menu::Icon::Svg(
                        chromium_presentation::FULLSCREEN_ICON_SVG.into(),
                    )),
                    (ToolbarAction::Info, Some(checked)) => item.check(checked),
                    _ => item,
                })
            }));
        let list = context_menu::popup(
            self,
            "browser-toolbar-menu",
            at,
            items,
            cx,
            move |ui, action, _, cx| {
                match action {
                    ToolbarAction::Zoom(direction) => {
                        let scale = ui.browser_scale.entry(pane).or_default();
                        *scale = scale.adjusted(direction);
                        return;
                    }
                    ToolbarAction::Resolution(height) => {
                        if let Some(height) = height {
                            ui.browser_resolution.insert(pane, height);
                        } else {
                            ui.browser_resolution.remove(&pane);
                        }
                        return;
                    }
                    ToolbarAction::Fit => {
                        let scale = ui.browser_scale.entry(pane).or_default();
                        scale.fit = !scale.fit;
                        return;
                    }
                    ToolbarAction::Present => ui.toggle_browser_presentation(pane, cx),
                    ToolbarAction::Info => {
                        toggle_browser_info_state(&mut ui.browser_info, pane);
                        cx.notify();
                    }
                }
                ui.browser_toolbar_menu = None;
            },
        );
        Some(context_menu::overlay(
            self,
            list,
            |ui| ui.browser_toolbar_menu = None,
            cx,
        ))
    }

    pub(crate) fn browser_presentation_bounds_tracker(&self, id: u64) -> AnyElement {
        let bounds = self.browser_presentation.pane_bounds.clone();
        canvas(
            move |rect, _, _| {
                bounds.borrow_mut().insert(id, rect);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(crate) fn browser_presentation_pill(
        &self,
        id: u64,
        pane_width: f32,
        scale: f32,
        progress: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if progress <= 0. { return None; }
        let pill_bounds = self.browser_presentation.pill_bounds.clone();
        let touch = self.touch.enabled;
        let label = self.label(if touch { "Exit presentation mode" } else { "Exit presentation mode (hold Esc)" });
        let height = (if touch { 40. } else { 34. }) * scale;
        let max_width = (pane_width - 16. * scale).max(60. * scale);
        let pill = div()
            .id(("presentation-exit-pill", id))
            .role(Role::Button)
            .aria_label(label.clone())
            .occlude()
            .relative()
            .flex()
            .items_center()
            .gap(px(8. * scale))
            .h(px(height))
            .max_w(px(max_width))
            .px(px(14. * scale))
            .rounded_full()
            .bg(Hsla::from(Rgba {
                r: 0.08,
                g: 0.095,
                b: 0.125,
                a: 0.90,
            }))
            .border_1()
            .border_color(gpui::white().opacity(0.18))
            .shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.35),
                offset: point(px(0.), px(2. * scale)),
                blur_radius: px(8. * scale),
                spread_radius: px(0.),
                inset: false,
            }])
            .cursor_pointer()
            .hover(|d| {
                d.bg(Hsla::from(Rgba {
                    r: 0.14,
                    g: 0.17,
                    b: 0.22,
                    a: 0.95,
                }))
                .border_color(gpui::white().opacity(0.28))
            })
            .active(|d| {
                d.bg(Hsla::from(Rgba {
                    r: 0.19,
                    g: 0.22,
                    b: 0.29,
                    a: 0.98,
                }))
            })
            .font_family(pane_header::TITLE_FONT)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(13. * scale))
            .text_color(rgb(0xf0f4fa))
            .child(
                canvas(
                    move |rect, _, _| {
                        pill_bounds.borrow_mut().insert(id, rect);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                svg()
                    .path(SharedString::from(
                        chromium_presentation::EXIT_FULLSCREEN_ICON_SVG,
                    ))
                    .size(px(14. * scale))
                    .flex_none()
                    .text_color(rgb(0xf0f4fa)),
            )
            .child(div().min_w_0().truncate().child(label))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |ui, _, _, cx| {
                cx.stop_propagation();
                ui.set_browser_presentation(id, false, cx);
            }));
        Some(
            div()
                .absolute()
                .top(px(10. * scale * progress - height * (1. - progress)))
                .opacity(progress)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(pill)
                .into_any_element(),
        )
    }

    pub(crate) fn browser_presentation_pointer_moved(
        &mut self,
        id: u64,
        local: [f32; 2],
        pane_size: [f32; 2],
        cx: &mut Context<Self>,
    ) {
        if crate::direct_touch::is_synthesizing() {
            return;
        }
        let now = self.browser_presentation.now_ms();
        let tr = self
            .browser_presentation
            .pointer_moved(id, local, pane_size, now);
        self.schedule_browser_presentation_timer(cx);
        if tr.pill_changed || tr.presentation_changed {
            cx.notify();
        }
    }

    pub(crate) fn browser_presentation_pointer_left(&mut self, id: u64, cx: &mut Context<Self>) {
        let now = self.browser_presentation.now_ms();
        let tr = self.browser_presentation.pointer_left(id, now);
        self.schedule_browser_presentation_timer(cx);
        if tr.pill_changed || tr.presentation_changed {
            cx.notify();
        }
    }

    pub(crate) fn handle_browser_presentation_escape(
        &mut self,
        id: u64,
        k: &Keystroke,
        action: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        if k.key != "escape" {
            return Ok(false);
        }
        let has_modifiers =
            k.modifiers.control || k.modifiers.alt || k.modifiers.platform || k.modifiers.shift;
        let now = self.browser_presentation.now_ms();
        let shown = self.browser_presentation.is_pill_visible(id);
        let (consumed, exited) =
            self.browser_presentation
                .escape_key(id, action, has_modifiers, now);
        if exited {
            self.release_browser_pane_input(id);
        }
        if exited || shown != self.browser_presentation.is_pill_visible(id) {
            cx.notify();
        }
        self.schedule_browser_presentation_timer(cx);
        Ok(consumed)
    }

    pub(crate) fn browser_presentation_touch_down(
        &mut self,
        touch_id: i32,
        at: Point<Pixels>,
        already_active_fingers: bool,
    ) -> bool {
        self.browser_presentation
            .touch_down(touch_id, at, already_active_fingers)
    }

    pub(crate) fn browser_presentation_touch_move(
        &mut self,
        touch_id: i32,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> TouchMoveOutcome {
        let now = self.browser_presentation.now_ms();
        let tracking = self.browser_presentation.touch_pane.is_some();
        let (outcome, tr) = self.browser_presentation.touch_move(touch_id, at, now);
        self.schedule_browser_presentation_timer(cx);
        if tr.pill_changed || tr.presentation_changed || tracking {
            cx.notify();
        }
        outcome
    }

    pub(crate) fn browser_presentation_touch_up(&mut self, touch_id: i32, cx: &mut Context<Self>) -> bool {
        if self.browser_presentation.touch_pane.is_some() { cx.notify(); }
        self.browser_presentation.touch_up_or_cancel(touch_id)
    }

    pub(crate) fn browser_presentation_touch_cancel(&mut self, cx: &mut Context<Self>) {
        if self.browser_presentation.touch_pane.is_some() { cx.notify(); }
        self.browser_presentation.touch_cancel();
    }

    pub(crate) fn browser_presentation_on_pill(&self, at: Point<Pixels>) -> bool {
        self.browser_presentation.on_pill(at)
    }

    pub(crate) fn sync_browser_presentation_focus(&mut self, focused: Option<u64>) {
        self.browser_presentation
            .retain(|id| self.metadata.contains_key(&id));
        self.browser_presentation.sync_focus(focused);
    }

    pub(crate) fn cancel_browser_presentation_focus(&mut self) {
        self.browser_presentation.focus_lost_all();
    }

    pub(crate) fn schedule_browser_presentation_timer(&mut self, cx: &mut Context<Self>) {
        // Pointer moves and key repeats usually leave the deadline unchanged.
        // Keep one wake-up per window and cancel it when the gesture ends.
        let state = &mut self.browser_presentation;
        let Some(deadline) = state.next_deadline_ms() else {
            state.wake = None;
            return;
        };
        if state.wake.as_ref().is_some_and(|(at, _)| *at == deadline) {
            return;
        }
        let delay = Duration::from_millis(deadline.saturating_sub(state.now_ms()).max(1));
        let task = cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(delay).await;
            let _ = ui.update(cx, |ui, cx| {
                ui.browser_presentation.wake = None;
                ui.tick_browser_presentation(cx);
            });
        });
        state.wake = Some((deadline, task));
    }

    pub(crate) fn tick_browser_presentation(&mut self, cx: &mut Context<Self>) {
        let focused = self.pane.filter(|_| {
            !self.text_field_focused()
                && !self.graph.open
                && !self.palette.open
                && !self.tab_menu.open
                && self.pending_close.is_none()
                && self.editor.is_none()
                && !self.dictation.owns_keyboard()
        });
        let now = self.browser_presentation.now_ms();
        let (changed, exited) = self.browser_presentation.tick(focused, now);
        for id in exited {
            self.release_browser_pane_input(id);
        }
        self.schedule_browser_presentation_timer(cx);
        if changed {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BrowserPresentation, TouchMoveOutcome, input, Bounds, point, px, size};
    use graffitty_client_core::chromium_presentation::{
        DESKTOP_DWELL_MS, ESC_HOLD_MS, PILL_AUTO_HIDE_MS,
    };

    #[test]
    fn panes_toggle_presentation_independently() {
        let mut manager = BrowserPresentation::default();
        assert!(manager.toggle(1001).presentation_changed);
        assert!(manager.is_presenting(1001));
        assert!(!manager.is_presenting(1002));
        assert!(!manager.is_pill_visible(1001));

        assert!(manager.toggle(1002).presentation_changed);
        assert!(manager.is_presenting(1001));
        assert!(manager.is_presenting(1002));

        assert!(manager.set(1001, false).exited);
        assert!(!manager.is_presenting(1001));
        assert!(manager.is_presenting(1002));
    }

    #[test]
    fn timer_exit_releases_only_the_focused_presenting_pane_once() {
        let mut manager = BrowserPresentation::default();
        manager.set(1001, true);
        manager.set(1002, true);
        assert_eq!(manager.escape_key(1001, input::KeyAction::Press, false, 1000), (false, false));
        assert_eq!(manager.tick(Some(1001), 1500), (true, vec![]));
        assert!(manager.is_pill_visible(1001));
        assert!(!manager.is_pill_visible(1002));
        assert!(manager.tick(Some(1001), 2499).1.is_empty());
        assert_eq!(manager.tick(Some(1001), 2500), (true, vec![1001]));
        assert_eq!(manager.tick(Some(1001), 2501), (false, vec![]));
        assert!(!manager.is_presenting(1001));
        assert!(manager.is_presenting(1002));
        assert_eq!(manager.escape_key(1001, input::KeyAction::Release, false, 2510), (true, false));
    }

    #[test]
    fn hold_escape_exits_suppresses_trailing_events_and_cancels_on_focus_loss() {
        let mut manager = BrowserPresentation::default();
        manager.set(1001, true);

        // Short Escape press + release is forwarded to the page and never exits.
        assert_eq!(manager.escape_key(1001, input::KeyAction::Press, false, 100), (false, false));
        assert_eq!(manager.escape_key(1001, input::KeyAction::Release, false, 300), (false, false));
        assert!(manager.is_presenting(1001));

        // Focus loss cancels a held Escape before 1500 ms.
        assert_eq!(manager.escape_key(1001, input::KeyAction::Press, false, 500), (false, false));
        manager.sync_focus(Some(1002));
        assert_eq!(manager.tick(Some(1002), 500 + ESC_HOLD_MS), (false, vec![]));
        assert!(manager.is_presenting(1001));

        // Full 1500 ms hold exits and consumes trailing repeats + release.
        assert_eq!(manager.escape_key(1001, input::KeyAction::Press, false, 1000), (false, false));
        assert_eq!(manager.escape_key(1001, input::KeyAction::Repeat, false, 1400), (false, false));
        assert_eq!(
            manager.escape_key(1001, input::KeyAction::Repeat, false, 1000 + ESC_HOLD_MS),
            (true, true)
        );
        assert!(!manager.is_presenting(1001));
        assert_eq!(
            manager.escape_key(1001, input::KeyAction::Repeat, false, 1000 + ESC_HOLD_MS + 50),
            (true, false)
        );
        assert_eq!(
            manager.escape_key(1001, input::KeyAction::Release, false, 1000 + ESC_HOLD_MS + 100),
            (true, false)
        );
        // Subsequent fresh Escape works normally.
        assert_eq!(
            manager.escape_key(1001, input::KeyAction::Press, false, 4000),
            (false, false)
        );
    }

    #[test]
    fn desktop_dwell_and_touch_downward_drag_reveal_and_auto_hide() {
        let mut manager = BrowserPresentation::default();
        manager.set(1001, true);
        manager.pane_bounds.borrow_mut().insert(
            1001,
            Bounds::new(point(px(100.), px(50.)), size(px(800.), px(600.))),
        );

        // Desktop top-center dwell reveals at 500 ms and auto-hides at 3000 ms.
        manager.pointer_moved(1001, [400., 12.], [800., 600.], 100);
        let (changed, exited) = manager.tick(Some(1001), 100 + DESKTOP_DWELL_MS);
        assert!(changed && exited.is_empty());
        assert!(manager.is_pill_visible(1001));

        let (changed, _) = manager.tick(Some(1001), 100 + DESKTOP_DWELL_MS + PILL_AUTO_HIDE_MS);
        assert!(changed);
        assert!(!manager.is_pill_visible(1001));

        // Touch downward drag from pane top reveals and consumes contact until lift.
        assert!(manager.touch_down(7, point(px(300.), px(62.)), false));
        let (outcome, tr) = manager.touch_move(7, point(px(304.), px(96.)), 5000);
        assert_eq!(outcome, TouchMoveOutcome::Revealed);
        assert!(tr.pill_changed);
        assert!(manager.is_pill_visible(1001));
        assert_eq!(
            manager.touch_move(7, point(px(304.), px(120.)), 5020).0,
            TouchMoveOutcome::Consumed
        );
        assert!(manager.touch_up_or_cancel(7));
        assert!(!manager.touch_up_or_cancel(7));
    }

    #[test]
    fn resolution_steps_stop_at_stream_limits() {
        assert_eq!(super::resolution_steps(360), [None, Some(540)]);
        assert_eq!(super::resolution_steps(1080), [Some(720), Some(1440)]);
        assert_eq!(super::resolution_steps(1440), [Some(1080), Some(2160)]);
        assert_eq!(super::resolution_steps(2160), [Some(1440), None]);
    }

    #[test]
    fn more_menu_places_session_info_under_more_and_toggles_checked_state() {
        let mut info = std::collections::BTreeSet::new();
        assert_eq!(
            super::toolbar_menu_entries(info.contains(&1001)),
            [
                (super::ToolbarAction::Present, "Presentation mode", None),
                (super::ToolbarAction::Info, "Session information", Some(false)),
            ]
        );
        assert!(super::toggle_browser_info_state(&mut info, 1001));
        assert_eq!(
            super::toolbar_menu_entries(info.contains(&1001))[1],
            (super::ToolbarAction::Info, "Session information", Some(true))
        );
        assert!(!super::toggle_browser_info_state(&mut info, 1001));
        assert!(!info.contains(&1001));
    }

    #[test]
    fn touch_downward_exit_works_from_upper_corners_and_56pt_top_band() {
        let mut manager = BrowserPresentation::default();
        manager.set(1001, true);
        manager.pane_bounds.borrow_mut().insert(
            1001,
            Bounds::new(point(px(100.), px(50.)), size(px(400.), px(600.))),
        );
        // Upper-left corner (x=104, y=54) and upper-right corner (x=496, y=106 -> local y=56).
        for (touch_id, start_x, start_y) in [(1, 104., 54.), (2, 496., 106.)] {
            let now = 1000 + (touch_id as u64) * (PILL_AUTO_HIDE_MS + 100);
            assert!(manager.touch_down(touch_id, point(px(start_x), px(start_y)), false));
            let (outcome, _) = manager.touch_move(touch_id, point(px(start_x), px(start_y + 32.)), now);
            assert_eq!(outcome, TouchMoveOutcome::Revealed);
            assert!(manager.touch_up_or_cancel(touch_id));
            // Auto-hide before next corner check.
            manager.tick(Some(1001), now + PILL_AUTO_HIDE_MS);
            assert!(!manager.is_pill_visible(1001));
        }
        // Just below the 56pt top band does not capture the gesture.
        assert!(!manager.touch_down(3, point(px(104.), px(107.)), false));
    }
}
