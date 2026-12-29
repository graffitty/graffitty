//! View → Multi-Monitor: SubtabArrangement dialog and its SubtabGrid. Turn the
//! mode on or off, choose the number of windows, drag their numbers into an
//! arrangement, then Apply. Dropping one number on another swaps them.
use super::*;
use std::cell::Cell as Shared;

/// One window's place in the arrangement, in whole cells.
pub(super) type Slot = [i32; 2];
const SIDES: [Slot; 4] = [[1, 0], [0, 1], [-1, 0], [0, -1]];
/// The dialog: 490 × 360 asked, grown to fit its content.
const SIZE: (f32, f32) = (490., 368.);
const ACCENT: u32 = 0xc6a0f6;
const PANEL: u32 = 0x242830;

/// `count` cells, keeping `saved` where it can; a gap resets them to one row.
pub(super) fn resized(saved: &[Slot], count: usize) -> Vec<Slot> {
    let mut result: Vec<Slot> = Vec::with_capacity(count);
    let after_last = |result: &[Slot]| {
        let mut cell = *result.last().unwrap();
        while result.contains(&cell) {
            cell[0] += 1;
        }
        cell
    };
    for i in 0..count {
        let mut cell = [0, 0];
        if let Some(saved) = saved.get(i) {
            cell = *saved;
        } else if !result.is_empty() {
            cell = after_last(&result);
        }
        if result.contains(&cell) {
            cell = after_last(&result);
        }
        result.push(cell);
    }
    if !connected(&result) {
        result = (0..count as i32).map(|i| [i, 0]).collect();
    }
    result
}

/// Every cell touches the others through shared edges.
pub(super) fn connected(grid: &[Slot]) -> bool {
    let Some(first) = grid.first() else { return true };
    let mut seen = vec![*first];
    let mut todo = vec![*first];
    while let Some([x, y]) = todo.pop() {
        for [dx, dy] in SIDES {
            let next = [x + dx, y + dy];
            if grid.contains(&next) && !seen.contains(&next) {
                seen.push(next);
                todo.push(next);
            }
        }
    }
    seen.len() == grid.len()
}

/// The arrangement with `held` moved to `target`, swapping with the number
/// there; `None` when the move would split the arrangement.
pub(super) fn dragged(original: &[Slot], held: usize, target: Slot) -> Option<Vec<Slot>> {
    let mut draft = original.to_vec();
    if let Some(other) = draft.iter().position(|c| *c == target) {
        draft[other] = original[held];
    }
    draft[held] = target;
    connected(&draft).then_some(draft)
}

/// The server's slot positions after Apply: the chosen cells, then each slot past
/// `wanted` that still holds a tab OR an active swapped monitor window, where it
/// was or right of the others.
pub(super) fn applied(
    cells: &[Slot],
    previous: &[[i32; 4]],
    wanted: usize,
    families: &[Vec<Option<u64>>],
    active_slots: &[usize],
) -> Vec<[i32; 4]> {
    let mut slots = wanted;
    for &slot in active_slots.iter().take(wanted) {
        slots = slots.max(slot + 1);
    }
    for family in families {
        for (slot, member) in family.iter().enumerate().skip(wanted) {
            if member.is_some() {
                slots = slots.max(slot + 1);
            }
        }
    }
    let mut cells = cells.to_vec();
    for i in wanted..slots {
        let mut cell = previous.get(i).map_or([i as i32, 0], |p| [p[0], p[1]]);
        while cells.contains(&cell) {
            cell[0] += 1;
        }
        cells.push(cell);
    }
    cells.into_iter().map(|[x, y]| [x, y, 1, 1]).collect()
}

/// The board's scale and origin: cells fill it with a cell of margin,
/// at most 64 points each, centered.
fn fit(cells: &[Slot], size: Size<Pixels>) -> (f32, Point<f32>) {
    let (w, h) = (f32::from(size.width), f32::from(size.height));
    let Some(first) = cells.first() else { return (1., point(0., 0.)) };
    let (mut min, mut max) = (*first, *first);
    for [x, y] in cells {
        min = [min[0].min(*x), min[1].min(*y)];
        max = [max[0].max(*x), max[1].max(*y)];
    }
    let extent = [(max[0] - min[0] + 1) as f32, (max[1] - min[1] + 1) as f32];
    let unit = (w / (extent[0] + 2.)).min(h / (extent[1] + 2.)).min(64.).max(1.);
    let center = [min[0] as f32 + extent[0] / 2., min[1] as f32 + extent[1] / 2.];
    (unit, point(w / 2. - center[0] * unit, h / 2. - center[1] * unit))
}

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Apply,
    Count,
    Other,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum DialogKeyOp {
    Close,
    CommitCount,
    Apply,
    IgnoreRepeat,
    StepCount(bool),
    EditCount,
    Unhandled,
}

fn dialog_key_op(key: &str, is_held: bool, focused: Focus) -> DialogKeyOp {
    match key {
        "escape" if is_held => DialogKeyOp::IgnoreRepeat,
        "escape" => DialogKeyOp::Close,
        "enter" if is_held => DialogKeyOp::IgnoreRepeat,
        "enter" if focused == Focus::Count => DialogKeyOp::CommitCount,
        "enter" => DialogKeyOp::Apply,
        "up" | "down" if focused == Focus::Count => DialogKeyOp::StepCount(key == "up"),
        _ if focused == Focus::Count => DialogKeyOp::EditCount,
        _ => DialogKeyOp::Unhandled,
    }
}

fn dialog_enter_held_on_apply(enter_held: &mut bool, busy: bool) {
    if !busy {
        *enter_held = true;
    }
}

fn dialog_enter_held_on_key_up(enter_held: &mut bool, key: &str) {
    if key == "enter" {
        *enter_held = false;
    }
}

fn track_dialog_close_enter(held: &mut std::collections::HashSet<String>, enter_held: bool) -> bool {
    enter_held && crate::palette::track_palette_close_key(held, "enter", false)
}

fn peer_handles_excluding<T>(
    handles: impl IntoIterator<Item = T>,
    own_id: WindowId,
    window_id: impl Fn(&T) -> WindowId,
) -> Vec<T> {
    handles
        .into_iter()
        .filter(|handle| window_id(handle) != own_id)
        .collect()
}

fn track_dialog_close_key_for_peers<T>(
    owner_held: &mut std::collections::HashSet<String>,
    peers: impl IntoIterator<Item = T>,
    key: &str,
    active: bool,
    mut record_peer: impl FnMut(T, &str),
) -> bool {
    if active && crate::palette::track_palette_close_key(owner_held, key, false) {
        for peer in peers {
            record_peer(peer, key);
        }
        true
    } else {
        false
    }
}

pub(super) struct Dialog {
    owner: WeakEntity<Desktop>,
    focus: FocusHandle,
    focused: Focus,
    enabled: bool,
    count: usize,
    /// The number being typed while the count field has focus.
    typed: address_field::Field,
    history: address_field::History,
    digit_centres: Rc<std::cell::RefCell<Vec<Pixels>>>,
    selecting_count: bool,
    cells: Vec<Slot>,
    previous: Vec<[i32; 4]>,
    held: Option<usize>,
    original: Vec<Slot>,
    grab: Point<f32>,
    /// Scale and origin, kept while a number is held so the board stays still.
    layout: Rc<Shared<(f32, Point<f32>)>>,
    board: Rc<Shared<Bounds<Pixels>>>,
    error: String,
    busy: bool,
    enter_held: bool,
}

/// What Apply asks the owner to do.
pub(super) struct Apply {
    pub wanted: usize,
    pub enabled: bool,
    pub positions: Vec<[i32; 4]>,
    pub previous: Vec<[i32; 4]>,
}

fn dialog_options(title: String) -> WindowOptions {
    WindowOptions {
        #[cfg(target_os = "linux")]
        app_id: Some(crate::DESKTOP_APP_ID.into()),
        #[cfg(target_os = "macos")]
        srgb_window: true,
        titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Opaque,
        ..Default::default()
    }
}

impl Desktop {
    /// Open the dialog, or bring it forward. Another Multi-Monitor window
    /// opens it on the first one, which owns the mode.
    pub(super) fn open_monitor_dialog(&mut self, win: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if let Some(member) = &self.monitor
            && let Some(primary) = member.primary()
            && AnyWindowHandle::from(primary) != self.host_window
        {
            {
                cx.defer(move |cx| {
                    let _ = primary.update(cx, |ui, win, cx| {
                        let result = ui.open_monitor_dialog(win, cx);
                        ui.result(result, cx);
                    });
                });
            }
            return Ok(());
        }
        if let Some(handle) = self.monitor_dialog
            && handle.update(cx, |_, win, _| win.activate_window()).is_ok()
        {
            return Ok(());
        }
        let previous = self.state.subtabs.as_ref().map(|s| s.positions.clone()).unwrap_or_default();
        let count = match &self.monitor {
            Some(member) => member.count(),
            None => self.monitor_window_count.unwrap_or_else(|| {
                2.max(if previous.is_empty() { cx.displays().len() } else { previous.len() })
            }),
        }
        .clamp(1, 64);
        let saved: Vec<Slot> = previous.iter().map(|p| [p[0], p[1]]).collect();
        let owner = cx.weak_entity();
        let enabled = self.monitor.is_some();
        let busy = self.monitor_apply.is_some() || self.monitor_peer.is_some();
        let size = size(px(SIZE.0), px(SIZE.1));
        // Graffitty centers a native dialog on its owner's screen.
        let display = win.display(cx).map(|d| d.id());
        let bounds = Bounds::centered(display, size, cx);
        self.monitor_dialog = Some(cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id: display,
                ..dialog_options(self.label("Multi-Monitor"))
            },
            move |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    crate::dock::keep_dialog_size(window);
                    Dialog {
                        owner,
                        focus,
                        focused: Focus::Apply,
                        enabled,
                        count,
                        typed: Default::default(),
                        history: Default::default(),
                        digit_centres: Default::default(),
                        selecting_count: false,
                        cells: resized(&saved, count),
                        previous,
                        held: None,
                        original: vec![],
                        grab: point(0., 0.),
                        layout: Rc::new(Shared::new((1., point(0., 0.)))),
                        board: Default::default(),
                        error: String::new(),
                        busy,
                        enter_held: false,
                    }
                })
            },
        )?);
        Ok(())
    }

    /// The Apply: store the arrangement, then start, resize or stop the mode.
    fn apply_monitor_dialog(&mut self, apply: Apply, cx: &mut Context<Self>) -> Result<bool> {
        if apply.enabled && self.start_remote_monitor_expansion(&apply, cx)? {
            return Ok(true);
        }
        let Some(ticket) = self.request_monitor_positions(&apply.previous, &apply.positions)? else {
            self.finish_monitor_dialog(apply, cx)?;
            return Ok(false);
        };
        self.monitor_apply = Some((ticket, apply));
        Ok(true)
    }

    pub(super) fn request_monitor_positions(&mut self, previous: &[[i32; 4]], positions: &[[i32; 4]]) -> Result<Option<u64>> {
        if previous == positions { return Ok(None); }
        let ticket = self.connection.client.request_async(json!({"type":"workspace_edit",
            "expected_revision":self.state.revision,
            "edit":{"op":"subtab_positions","previous":previous,"positions":positions}}))?;
        Ok(Some(ticket))
    }

    pub(super) fn cancel_monitor_apply(&mut self, reason: &str, cx: &mut Context<Self>) {
        if let Some(peer) = self.monitor_peer.take() {
            peer.close();
            self.monitor_apply_error(reason, cx);
        }
        if let Some((ticket, _)) = self.monitor_apply.take() {
            self.connection.client.cancel_request(ticket);
            self.monitor_apply_error(reason, cx);
        }
    }

    pub(super) fn monitor_apply_error(&mut self, reason: &str, cx: &mut Context<Self>) {
        let message = self.label(reason);
        if let Some(handle) = self.monitor_dialog
            && handle.update(cx, |dialog, _, cx| {
                dialog.busy = false;
                dialog.error.clone_from(&message);
                cx.notify();
            }).is_ok()
        {
            return;
        }
        self.messages.warn(message);
    }

    pub(super) fn poll_monitor(&mut self, cx: &mut Context<Self>) -> Result<bool> {
        let changed = self.poll_monitor_group(cx)?;
        let Some((ticket, _)) = &self.monitor_apply else {
            return Ok(changed);
        };
        let Some(reply) = self.connection.client.take_reply_message(*ticket) else {
            return Ok(changed);
        };
        let (_, apply) = self.monitor_apply.take().unwrap();
        if reply["type"] == "error" {
            self.monitor_apply_error(reply["message"].as_str().unwrap_or("Monitor arrangement failed"), cx);
            return Ok(true);
        }
        let result = (|| -> Result<()> {
            self.accept_monitor_positions(&reply)?;
            self.finish_monitor_dialog(apply, cx)
        })();
        if let Err(error) = result {
            self.monitor_apply_error(&error.to_string(), cx);
        }
        Ok(true)
    }

    pub(super) fn accept_monitor_positions(&mut self, reply: &Value) -> Result<()> {
        let snapshot: Snapshot = serde_json::from_value(reply["workspace_state"].clone())?;
        if snapshot.revision >= self.state.revision {
            snapshot.validate()?;
            self.state = snapshot;
            self.prune_tab_caches();
        }
        Ok(())
    }

    /// Graffitty keeps an open dialog's Number of Windows in step when a
    /// window closes; at one window its Multi-Monitor switch turns off.
    pub(super) fn monitor_dialog_count(&mut self, count: usize, cx: &mut App) {
        if let Some(handle) = self.monitor_dialog {
            let _ = handle.update(cx, |dialog, _, cx| {
                dialog.focus_on(Focus::Other);
                dialog.set_count(count);
                if count == 1 {
                    dialog.enabled = false;
                }
                cx.notify();
            });
        }
    }

    fn finish_monitor_dialog(&mut self, apply: Apply, cx: &mut Context<Self>) -> Result<()> {
        if let Some(handle) = self.monitor_dialog {
            let previous = self.state.subtabs.as_ref().map(|s| s.positions.clone()).unwrap_or_default();
            let _ = handle.update(cx, |dialog, _, _| dialog.previous = previous);
        }
        if apply.enabled {
            self.show_monitor_windows(apply.wanted, cx)?;
        } else if let Some(member) = &self.monitor {
            member.stop(cx);
        }
        self.monitor_expansion_finished(apply.wanted, cx);
        Ok(())
    }

    fn monitor_peer_handles(&self) -> Vec<WindowHandle<Desktop>> {
        let Some(member) = &self.monitor else {
            return Vec::new();
        };
        peer_handles_excluding(member.handles(), self.host_window.window_id(), |handle| {
            handle.window_id()
        })
    }

    pub(super) fn monitor_expansion_finished(&mut self, count: usize, cx: &mut Context<Self>) {
        self.monitor_window_count = Some(count);
        if let Some(handle) = self.monitor_dialog.take() {
            let enter_held = handle.read(cx).is_ok_and(|dialog| dialog.enter_held);
            let peers = if enter_held {
                self.monitor_peer_handles()
            } else {
                Vec::new()
            };
            track_dialog_close_key_for_peers(
                &mut self.held,
                peers,
                "enter",
                enter_held,
                |peer, _| {
                    let _ = peer.update(cx, |ui, _, _| {
                        track_dialog_close_enter(&mut ui.held, true);
                    });
                },
            );
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, win, _| win.remove_window());
            });
        }
    }
}

impl Dialog {
    fn label(&self, source: &str, cx: &App) -> String {
        let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
        graffitty_client_core::localization::text(locale, source).into_owned()
    }

    fn set_count(&mut self, count: usize) {
        let count = count.clamp(1, 64);
        if count != self.count {
            self.count = count;
            self.cells = resized(&self.cells, count);
            self.held = None;
        }
        self.typed = address_field::Field::new(count.to_string());
        self.history.wipe();
    }

    /// The typed number takes effect when the field loses focus or on Enter.
    fn commit_typed(&mut self) {
        if self.focused == Focus::Count {
            match self.typed.text.trim().parse::<usize>() {
                Ok(n) => self.set_count(n),
                Err(_) => self.set_count(self.count),
            }
        }
    }

    fn count_index(&self, x: Pixels) -> usize {
        self.digit_centres.borrow().partition_point(|&middle| middle <= x)
    }

    fn focus_on(&mut self, focus: Focus) {
        if self.focused != focus {
            self.commit_typed();
            self.focused = focus;
            if focus == Focus::Count {
                self.set_count(self.count);
                self.typed.select_all();
            }
        }
    }

    fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if self.enabled && self.count == 1 {
            self.set_count(2);
        }
    }

    fn apply(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_typed();
        if self.busy {
            return;
        }
        let Some(owner) = self.owner.upgrade() else {
            win.remove_window();
            return;
        };
        let wanted = self.count;
        let (enabled, cells, previous) = (self.enabled && wanted > 1, self.cells.clone(), self.previous.clone());
        self.busy = true;
        cx.defer(move |cx| {
            owner.update(cx, |ui, cx| {
                let families = ui.state.subtabs.as_ref().map(|s| s.families.clone()).unwrap_or_default();
                let active_slots = ui.monitor.as_ref().map(|m| m.active_slots()).unwrap_or_else(|| ui.monitor_assignments.clone());
                let positions = applied(&cells, &previous, wanted, &families, &active_slots);
                let result = ui.apply_monitor_dialog(Apply { wanted, enabled, positions, previous }, cx);
                if let Some(handle) = ui.monitor_dialog {
                    let busy = matches!(&result, Ok(true));
                    let _ = handle.update(cx, |dialog, _, cx| {
                        dialog.busy = busy;
                        cx.notify();
                    });
                }
                if let Err(error) = result { ui.monitor_apply_error(&error.to_string(), cx); }
            });
        });
    }

    fn record_owner_close_key(&self, key: &str, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade() {
            let peers = owner.update(cx, |ui, _| {
                crate::palette::track_palette_close_key(&mut ui.held, key, false);
                ui.monitor_peer_handles()
            });
            for peer in peers {
                let _ = peer.update(cx, |ui, _, _| {
                    crate::palette::track_palette_close_key(&mut ui.held, key, false);
                });
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        match dialog_key_op(
            &k.key,
            event.is_held,
            self.focused,
        ) {
            DialogKeyOp::IgnoreRepeat => {
                cx.stop_propagation();
                return;
            }
            DialogKeyOp::Close => {
                self.record_owner_close_key(&k.key, cx);
                cx.stop_propagation();
                win.remove_window();
                return;
            }
            DialogKeyOp::CommitCount => self.commit_typed(),
            DialogKeyOp::Apply => {
                dialog_enter_held_on_apply(&mut self.enter_held, self.busy);
                self.apply(win, cx);
            }
            DialogKeyOp::StepCount(up) => {
                self.commit_typed();
                let next = if up { self.count + 1 } else { self.count.saturating_sub(1) };
                self.set_count(next);
            }
            DialogKeyOp::EditCount => {
                use address_field::KeyEdit;
                let mut field = self.typed.clone();
                let mut history = self.history.clone();
                match address_field::edit_key(&mut field, &mut history, k, cfg!(target_os = "macos")) {
                    KeyEdit::Unhandled => return,
                    KeyEdit::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    KeyEdit::Paste => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            address_field::paste(&mut field, &mut history, text.trim());
                        }
                    }
                    KeyEdit::Done => {}
                }
                if field.text.len() <= 5 && field.text.bytes().all(|b| b.is_ascii_digit()) {
                    self.typed = field;
                    self.history = history;
                }
            }
            DialogKeyOp::Unhandled => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn press(&mut self, position: Point<Pixels>) {
        let bounds = self.board.get();
        let (unit, offset) = self.layout.get();
        let local = position - bounds.origin;
        let at = point((f32::from(local.x) - offset.x) / unit, (f32::from(local.y) - offset.y) / unit);
        self.held = self.cells.iter().position(|c| *c == [at.x.floor() as i32, at.y.floor() as i32]);
        if let Some(held) = self.held {
            self.original = self.cells.clone();
            self.grab = point(at.x - self.cells[held][0] as f32, at.y - self.cells[held][1] as f32);
        }
    }

    fn drag(&mut self, position: Point<Pixels>) {
        let Some(held) = self.held else { return };
        let bounds = self.board.get();
        let (unit, offset) = self.layout.get();
        let local = position - bounds.origin;
        let target = [
            ((f32::from(local.x) - offset.x) / unit - self.grab.x).round() as i32,
            ((f32::from(local.y) - offset.y) / unit - self.grab.y).round() as i32,
        ];
        if let Some(cells) = dragged(&self.original, held, target) {
            self.cells = cells;
        }
    }

    fn board(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let cells = self.cells.clone();
        let held = self.held;
        let shared = self.board.clone();
        let layout = self.layout.clone();
        div()
            .id("monitor-board")
            .flex_1()
            .min_h(px(150.))
            .w_full()
            .child(
                canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, win, cx| {
                        shared.set(bounds);
                        if held.is_none() {
                            layout.set(fit(&cells, bounds.size));
                        }
                        let (unit, offset) = layout.get();
                        let font_size = px((unit * 0.55).clamp(6., 18.).floor());
                        let origin = bounds.origin + point(px(offset.x), px(offset.y));
                        for (i, [x, y]) in cells.iter().enumerate() {
                            let tile = Bounds::new(origin + point(px(*x as f32 * unit), px(*y as f32 * unit)), size(px(unit), px(unit)));
                            // Cells touch; the drawn tiles leave a small gap.
                            let gap = px((unit * 0.04).min(3.));
                            let (color, border) = if held == Some(i) { (0x44546b, ACCENT) } else { (0x343b46, 0x4a5464) };
                            win.paint_quad(quad(tile.inset(gap), px((unit * 0.14).min(8.)), rgb(color), px(1.), rgb(border), BorderStyle::Solid));
                            let text: SharedString = (i + 1).to_string().into();
                            let run = TextRun {
                                len: text.len(),
                                font: font(mod_panel::STRIP_FONT),
                                color: rgb(0xffffff).into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let line = win.text_system().shape_line(text, font_size, &[run], None);
                            let baseline = tile.origin.y + (px(unit) + font_size * 0.7) / 2.;
                            let left = tile.origin.x + (px(unit) - line.width) / 2.;
                            let _ = line.paint(point(left, baseline - line.ascent), line.ascent + line.descent, gpui::TextAlign::Left, None, win, cx);
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(|dialog, e: &MouseDownEvent, _, cx| {
                dialog.press(e.position);
                cx.notify();
            }))
    }
}

/// CheckBox icons: an outlined square, or an accent square with a check.
fn check_icon(checked: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let o = bounds.origin;
            if checked {
                let mut color = rgb(ACCENT);
                color.a = 0.75;
                let square = Bounds::new(o + point(px(1.), px(1.)), size(px(14.), px(14.)));
                win.paint_quad(quad(square, px(2.333), color, px(0.), transparent_black(), BorderStyle::Solid));
                let mut path = PathBuilder::fill();
                for (i, (x, y)) in [(11.5, 3.75), (5.9, 9.35), (4.2, 7.65), (2.7, 9.15), (5.9, 12.35), (13., 5.25)].into_iter().enumerate() {
                    let p = o + point(px(x), px(y));
                    if i == 0 { path.move_to(p) } else { path.line_to(p) }
                }
                path.close();
                if let Ok(path) = path.build() {
                    win.paint_path(path, rgb(0x141019));
                }
            } else {
                let square = Bounds::new(o + point(px(1.), px(1.)), size(px(14.), px(14.)));
                win.paint_quad(quad(square, px(3.), transparent_black(), px(2.), rgb(0x9aa9b9), BorderStyle::Solid));
            }
        },
    )
    .w(px(16.))
    .h(px(16.))
    .flex_none()
}

/// SpinBox's up or down chevron, 16 × 8 points.
fn chevron(up: bool, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let o = bounds.origin;
            let points = if up { [(4., 6.), (8., 2.5), (12., 6.)] } else { [(12., 2.), (8., 5.5), (4., 2.)] };
            let mut path = PathBuilder::stroke(px(2.));
            for (i, (x, y)) in points.into_iter().enumerate() {
                let p = o + point(px(x), px(y));
                if i == 0 { path.move_to(p) } else { path.line_to(p) }
            }
            if let Ok(path) = path.build() {
                win.paint_path(path, color);
            }
        },
    )
    .w(px(16.))
    .h(px(8.))
}

impl Render for Dialog {
    fn render(&mut self, win: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self.label("Multi-Monitor", cx);
        win.set_window_title(&title);
        // The 20-point dialog text sits a point lower in its line than GPUI's.
        let text = |color: u32| div().pt(px(2.)).text_size(px(20.)).text_color(rgb(color)).whitespace_nowrap();
        let button = |id: &'static str, label: String, focused: bool, disabled: bool| {
            div()
                .id(id)
                .relative()
                .h(px(42.))
                .min_w(px(104.))
                .px(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(0x515c6c))
                .bg(rgb(if disabled { 0x292e36 } else { 0x343b46 }))
                .when(!disabled, |b| b.hover(|s| s.bg(rgb(0x424c5b))).active(|s| s.bg(rgb(0x2a313c))))
                .child(text(if disabled { 0x838c99 } else { 0xeef2f8 }).child(label))
                .when(focused, |b| {
                    // The focus box grows 2 points past the button's border.
                    b.child(div().absolute().top(px(-3.)).left(px(-3.)).right(px(-3.)).bottom(px(-3.))
                        .rounded(px(11.)).border_2().border_color(rgb(ACCENT)))
                })
        };
        let count_focused = self.focused == Focus::Count;
        let shown = if count_focused { self.typed.text.clone() } else { self.count.to_string() };
        let selection = if count_focused { self.typed.selection() } else { 0..0 };
        let caret = self.typed.caret;
        let centres = self.digit_centres.clone();
        let field = div()
            .relative()
            .w(px(84.))
            .h(px(36.))
            .pl(px(4.))
            .pt(px(1.))
            .flex()
            .items_center()
            .rounded(px(3.))
            .border_b_2()
            // LineEdit: 60 % black and 60 % dark gray over the panel.
            .border_color(rgb(0x0e1013))
            .bg(rgb(0x1e1f22))
            .cursor(CursorStyle::IBeam)
            .children(shown.chars().enumerate().map(|(index, digit)| {
                text(0xdfdfdf).relative()
                    .when(selection.contains(&index), |d| d.bg(rgb(0x365a80)))
                    .child(digit.to_string())
                    .when(count_focused && caret == index, |d| d.child(
                        div().absolute().left_0().w(px(1.)).h(px(28.)).bg(rgb(ACCENT))
                    ))
            }))
            .on_children_prepainted({
                let count = shown.len();
                move |children, _, _| {
                    let mut x = centres.borrow_mut();
                    x.clear();
                    x.extend(children.iter().take(count).map(|b| b.origin.x + b.size.width * 0.5));
                }
            })
            .id("monitor-count")
            .when(count_focused && caret == shown.len(), |d| d.child(div().w(px(1.)).h(px(28.)).bg(rgb(ACCENT))))
            .when(count_focused, |f| f.child(
                div().absolute().top_0().left_0().right_0().bottom(px(-2.)).rounded(px(6.)).border_2().border_color(rgb(ACCENT))
            ))
            .on_mouse_down(MouseButton::Left, cx.listener(|dialog, e: &MouseDownEvent, _, cx| {
                dialog.focus_on(Focus::Count);
                let index = dialog.count_index(e.position.x);
                dialog.typed.press(index, e.click_count, e.modifiers.shift);
                dialog.selecting_count = e.click_count == 1;
                cx.notify();
            }))
            .on_scroll(cx.listener(|dialog, e: &ScrollEvent, _, cx| {
                let dy = f32::from(e.delta.pixel_delta(px(16.)).y);
                if dy != 0. {
                    dialog.commit_typed();
                    dialog.set_count(if dy > 0. { dialog.count + 1 } else { dialog.count.saturating_sub(1) });
                    cx.notify();
                }
            }));
        let step = |id: &'static str, up: bool| {
            div()
                .id(id)
                .h(px(18.))
                .w(px(16.))
                .flex()
                .items_center()
                .child(chevron(up, rgb(0xdfdfdf)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |dialog, _, _, cx| {
                    dialog.focus_on(Focus::Count);
                    dialog.commit_typed();
                    dialog.set_count(if up { dialog.count + 1 } else { dialog.count.saturating_sub(1) });
                    cx.notify();
                }))
        };
        let busy = self.busy;
        div()
            .size_full()
            .relative()
            .font_family(mod_panel::STRIP_FONT)
            .bg(rgb(PANEL))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|dialog, e: &KeyDownEvent, win, cx| dialog.key(e, win, cx)))
            .on_key_up(cx.listener(|dialog, e: &KeyUpEvent, _, _| {
                dialog_enter_held_on_key_up(&mut dialog.enter_held, &e.keystroke.key);
            }))
            // A held number follows the pointer anywhere in the dialog.
            .on_mouse_move(cx.listener(|dialog, e: &MouseMoveEvent, _, cx| {
                if dialog.selecting_count && e.pressed_button == Some(MouseButton::Left) {
                    let index = dialog.count_index(e.position.x);
                    dialog.typed.drag_to(index);
                    cx.notify();
                } else if dialog.held.is_some() {
                    dialog.drag(e.position);
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|dialog, _, _, cx| {
                dialog.selecting_count = false;
                if dialog.held.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(12.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("monitor-enabled")
                            .h(px(36.))
                            .pl(px(4.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(check_icon(self.enabled))
                            .child(text(0xeef2f8).child(title))
                            .on_click(cx.listener(|dialog, _, _, cx| {
                                dialog.focus_on(Focus::Other);
                                dialog.toggle();
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .mt(px(4.))
                            .h(px(36.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(text(0xd8dde6).child(self.label("Number of Windows", cx)))
                            .child(field)
                            .child(div().ml(px(-2.)).flex().flex_col().child(step("monitor-up", true)).child(step("monitor-down", false))),
                    )
                    .child(div().mt(px(4.)).flex_1().flex().child(self.board(cx)))
                    .child(div().mt(px(4.)).h(px(28.)).flex().items_center().child(text(0xd8dde6).child(self.error.clone())))
                    .child(
                        div()
                            .mt(px(12.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(button("monitor-cancel", self.label("Cancel", cx), false, false).on_click(
                                |_, win, _| win.remove_window(),
                            ))
                            .child(
                                button("monitor-apply", self.label("Apply", cx), self.focused == Focus::Apply, busy)
                                    .on_click(cx.listener(|dialog, _, win, cx| {
                                        dialog.focus_on(Focus::Apply);
                                        dialog.enter_held = false;
                                        dialog.apply(win, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DialogKeyOp, Focus, applied, connected, dialog_enter_held_on_apply,
        dialog_enter_held_on_key_up, dialog_key_op, dragged, fit, peer_handles_excluding,
        resized, track_dialog_close_enter, track_dialog_close_key_for_peers,
    };
    use gpui::{WindowId, point, px, size};
    use std::collections::{BTreeMap, HashSet};

    #[test]
    fn monitor_dialog_has_an_opaque_native_frame() {
        let options = super::dialog_options("Multi-Monitor".into());
        assert!(matches!(options.window_background, gpui::WindowBackgroundAppearance::Opaque));
        assert!(!options.titlebar.unwrap().appears_transparent);
    }

    #[test]
    fn monitor_dialog_ignores_held_escape_or_enter_and_tracks_escape_close() {
        assert_eq!(dialog_key_op("escape", true, Focus::Apply), DialogKeyOp::IgnoreRepeat);
        assert_eq!(dialog_key_op("enter", true, Focus::Apply), DialogKeyOp::IgnoreRepeat);
        assert_eq!(dialog_key_op("enter", true, Focus::Count), DialogKeyOp::IgnoreRepeat);
        assert_eq!(dialog_key_op("escape", false, Focus::Apply), DialogKeyOp::Close);
        assert_eq!(dialog_key_op("enter", false, Focus::Apply), DialogKeyOp::Apply);
        assert_eq!(dialog_key_op("enter", false, Focus::Count), DialogKeyOp::CommitCount);
        assert_eq!(dialog_key_op("up", true, Focus::Count), DialogKeyOp::StepCount(true));
        assert_eq!(dialog_key_op("down", true, Focus::Count), DialogKeyOp::StepCount(false));
        assert_eq!(dialog_key_op("backspace", true, Focus::Count), DialogKeyOp::EditCount);
        assert_eq!(dialog_key_op("3", false, Focus::Count), DialogKeyOp::EditCount);
        assert_eq!(dialog_key_op("a", false, Focus::Count), DialogKeyOp::EditCount);
        assert_eq!(dialog_key_op("3", false, Focus::Apply), DialogKeyOp::Unhandled);

        let mut owner_held = HashSet::new();
        assert!(crate::palette::track_palette_close_key(&mut owner_held, "escape", false));
        assert!(owner_held.contains("escape"));
    }

    #[test]
    fn monitor_dialog_tracks_held_enter_when_apply_closes_window() {
        let mut enter_held = false;
        dialog_enter_held_on_apply(&mut enter_held, true);
        assert!(!enter_held);

        dialog_enter_held_on_apply(&mut enter_held, false);
        assert!(enter_held);
        dialog_enter_held_on_key_up(&mut enter_held, "escape");
        assert!(enter_held);

        let mut owner_held = HashSet::new();
        assert!(track_dialog_close_enter(&mut owner_held, enter_held));
        assert!(owner_held.contains("enter"));

        dialog_enter_held_on_key_up(&mut enter_held, "enter");
        assert!(!enter_held);
        let mut owner_held_after_release = HashSet::new();
        assert!(!track_dialog_close_enter(&mut owner_held_after_release, enter_held));
        assert!(owner_held_after_release.is_empty());
    }

    #[test]
    fn monitor_dialog_propagates_close_keys_to_peer_windows_only() {
        let primary = WindowId::from(1);
        let secondary = WindowId::from(2);
        let newly_opened = WindowId::from(3);

        let peers = peer_handles_excluding(
            [primary, secondary, newly_opened],
            primary,
            |&id| id,
        );
        assert_eq!(peers, vec![secondary, newly_opened]);

        let mut owner_held = HashSet::new();
        let mut peer_held: BTreeMap<WindowId, HashSet<String>> = BTreeMap::from([
            (secondary, HashSet::new()),
            (newly_opened, HashSet::new()),
        ]);

        // Unheld Enter on Apply records nothing on primary or peers.
        assert!(!track_dialog_close_key_for_peers(
            &mut owner_held,
            peers.iter().copied(),
            "enter",
            false,
            |peer, key| {
                crate::palette::track_palette_close_key(peer_held.get_mut(&peer).unwrap(), key, false);
            },
        ));
        assert!(owner_held.is_empty());
        assert!(peer_held[&secondary].is_empty());
        assert!(peer_held[&newly_opened].is_empty());

        // Held Enter on Apply records "enter" on primary and all peer windows.
        assert!(track_dialog_close_key_for_peers(
            &mut owner_held,
            peers.iter().copied(),
            "enter",
            true,
            |peer, _| {
                track_dialog_close_enter(peer_held.get_mut(&peer).unwrap(), true);
            },
        ));
        assert!(owner_held.contains("enter"));
        assert!(peer_held[&secondary].contains("enter"));
        assert!(peer_held[&newly_opened].contains("enter"));

        // Escape close records "escape" on primary and all peer windows.
        assert!(track_dialog_close_key_for_peers(
            &mut owner_held,
            peers.iter().copied(),
            "escape",
            true,
            |peer, key| {
                crate::palette::track_palette_close_key(peer_held.get_mut(&peer).unwrap(), key, false);
            },
        ));
        assert!(owner_held.contains("escape"));
        assert!(peer_held[&secondary].contains("escape"));
        assert!(peer_held[&newly_opened].contains("escape"));
    }

    #[test]
    fn resizing_keeps_saved_cells_and_appends_to_the_right() {
        assert_eq!(resized(&[], 3), [[0, 0], [1, 0], [2, 0]]);
        assert_eq!(resized(&[[0, 0], [0, 1]], 3), [[0, 0], [0, 1], [1, 1]]);
        assert_eq!(resized(&[[0, 0], [0, 1], [1, 1]], 2), [[0, 0], [0, 1]]);
        // A duplicate moves right of the last cell.
        assert_eq!(resized(&[[0, 0], [0, 0]], 2), [[0, 0], [1, 0]]);
    }

    #[test]
    fn a_split_arrangement_resets_to_one_row() {
        assert!(!connected(&[[0, 0], [2, 0]]));
        assert_eq!(resized(&[[0, 0], [2, 0]], 2), [[0, 0], [1, 0]]);
        // Truncating can drop the cell that joined the others.
        assert_eq!(resized(&[[0, 0], [1, 0], [1, 1], [2, 1]], 2), [[0, 0], [1, 0]]);
        assert_eq!(resized(&[[0, 0], [1, 0], [2, 0], [2, 1], [0, 1]], 4), [[0, 0], [1, 0], [2, 0], [2, 1]]);
    }

    #[test]
    fn dropping_on_a_number_swaps_and_a_split_is_refused() {
        let row = [[0, 0], [1, 0], [2, 0]];
        assert_eq!(dragged(&row, 2, [0, 1]), Some(vec![[0, 0], [1, 0], [0, 1]]));
        assert_eq!(dragged(&row, 0, [2, 0]), Some(vec![[2, 0], [1, 0], [0, 0]]));
        assert_eq!(dragged(&row, 1, [1, 1]), None);
        assert_eq!(dragged(&row, 2, [4, 0]), None);
    }

    #[test]
    fn apply_keeps_occupied_slots_past_the_wanted_count() {
        let previous = [[0, 0, 1, 1], [1, 0, 1, 1], [2, 0, 1, 1]];
        let families = vec![vec![Some(1), None, Some(5)]];
        // Slot 3 still shows tab 5: it stays, right of the chosen cells.
        assert_eq!(applied(&[[0, 0], [0, 1]], &previous, 2, &families, &[]), [[0, 0, 1, 1], [0, 1, 1, 1], [2, 0, 1, 1]]);
        let empty = vec![vec![Some(1), None, None]];
        assert_eq!(applied(&[[0, 0], [1, 0]], &previous, 2, &empty, &[]), [[0, 0, 1, 1], [1, 0, 1, 1]]);
        // An active swapped window assigned to slot 3 (index 2) keeps slot 3 even when empty.
        assert_eq!(applied(&[[0, 0], [1, 0]], &previous, 2, &empty, &[2, 0]), [[0, 0, 1, 1], [1, 0, 1, 1], [2, 0, 1, 1]]);
        // A kept slot whose place is taken moves right.
        assert_eq!(applied(&[[0, 0], [1, 0]], &[[0, 0, 1, 1], [1, 0, 1, 1], [1, 0, 1, 1]], 2, &families, &[])[2], [2, 0, 1, 1]);
    }

    #[test]
    fn the_board_fits_cells_with_a_margin_and_at_most_64_points() {
        // The 466 × 150 board: five in a row are 50 points each.
        let (unit, offset) = fit(&[[0, 0], [1, 0], [2, 0], [3, 0], [4, 0]], size(px(466.), px(150.)));
        assert_eq!(unit, 50.);
        assert_eq!(offset, point(108., 50.));
        assert_eq!(fit(&[[0, 0]], size(px(466.), px(300.))).0, 64.);
    }
}
