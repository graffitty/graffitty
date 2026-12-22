//! Exercise the scrollbar across touch and mouse interactions, layout modes, screen and tab changes.
use super::*;
use graffitty_client_config::bindings::Action;

#[derive(Default)]
pub(crate) struct Trial {
    stage: u8,
    first: Option<u64>,
    started: Option<Instant>,
    timer: Option<Instant>,
    restored: Option<Instant>,
    before: f64,
    scroll: f32,
    original_nav: Option<framing::Navigation>,
    outside_claimed: std::rc::Rc<std::cell::Cell<bool>>,
}

fn repaint(win: &mut Window, cx: &mut Context<Desktop>) {
    win.defer(cx, |w, c| {
        w.refresh();
        w.draw(c).clear(c);
    });
}

fn bar_x(win: &Window) -> f32 {
    f32::from(win.viewport_size().width) - WIDTH * 0.5
}

impl Trial {
    pub(crate) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        anyhow::ensure!(
            self.started.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(25),
            "Scrollbar replay stalled at stage {}",
            self.stage
        );
        let Some(pane) = ui.pane else { return Ok(false) };
        match self.stage {
            0 => {
                self.first = ui.tab;
                ui.perform(Action::NewTab, cx)?;
                self.stage = 1;
            }
            1 if ui.tab != self.first && ui.mirrors.contains_key(&pane) => {
                let command = if cfg!(windows) {
                    b"1..2000 | ForEach-Object { $_ }\r\n".as_slice()
                } else {
                    b"seq 1 2000\n".as_slice()
                };
                ui.connection.client.input(SessionId(pane), command)?;
                self.stage = 2;
            }
            2 if ui.bar_input.bounds.get().1 > 0.
                && ui.scroll_range().is_some_and(|(_, page, total)| total >= page * 5.)
                && self.started.unwrap().elapsed() > Duration::from_secs(1) =>
            {
                let (top, height) = ui.bar_input.bounds.get();
                let view_h = f32::from(win.viewport_size().height);
                let tab_h = ui.tab_bar_height();
                anyhow::ensure!(
                    (top - tab_h).abs() <= 1.0 && (height - (view_h - tab_h)).abs() <= 1.5,
                    "Scrollbar bounds ({top}, {height}) disagreed with tab bar {tab_h} and viewport {view_h}"
                );
                // Fractional scroll synchronization: bar -> terminal and terminal -> bar.
                ui.scroll_to_offset(12.5)?;
                let (offset, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range at 12.5"))?;
                anyhow::ensure!((offset - 12.5).abs() < 0.05, "Expected offset ~12.5, got {offset}");
                let delta_px = -11.5 * PIXELS_PER_ROW / ui.scroll_multiplier;
                ui.precise_scroll(pane, delta_px, TouchPhase::Unphased)?;
                let (offset, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range at 24.0"))?;
                anyhow::ensure!((offset - 24.0).abs() < 0.05, "Expected offset ~24.0, got {offset}");
                // Hidden tab bar + touch controls keep fixed WIDTH and fill full height from top 0.
                ui.touch.compact = true;
                ui.touch.enabled = true;
                cx.notify();
                repaint(win, cx);
                self.stage = 3;
            }
            3 => {
                let (top, height) = ui.bar_input.bounds.get();
                let view_h = f32::from(win.viewport_size().height);
                anyhow::ensure!(
                    top.abs() <= 1.0 && (height - view_h).abs() <= 1.5 && WIDTH == 8.,
                    "Hidden-tab touch scrollbar bounds ({top}, {height}) disagreed with viewport {view_h}"
                );
                self.original_nav = Some(ui.navigation);
                let (_, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?;
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 4;
            }
            4 => {
                // Touch just outside WIDTH must not hit the scrollbar (verifies touch mode did not widen it).
                let (top, height) = ui.bar_input.bounds.get();
                let (before, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range before touch width check"))?;
                let outside = point(
                    px(f32::from(win.viewport_size().width) - WIDTH - 2.),
                    px(top + height * 0.5),
                );
                self.before = before;
                self.outside_claimed.set(false);
                let ui_entity = cx.entity();
                let claimed = self.outside_claimed.clone();
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(1),
                        phase: TouchPhase::Started,
                        position: outside,
                        ..Default::default()
                    }), c);
                    let bar = &ui_entity.read(c).bar_input;
                    claimed.set(bar.touch.is_some() || bar.drag.is_some() || bar.page.is_some());
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(1),
                        phase: TouchPhase::Cancelled,
                        position: outside,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 5;
            }
            5 => {
                anyhow::ensure!(
                    !self.outside_claimed.get()
                        && ui.bar_input.touch.is_none()
                        && ui.bar_input.drag.is_none()
                        && ui.bar_input.page.is_none(),
                    "Touch just outside WIDTH ({WIDTH}) was claimed by scrollbar in touch mode"
                );
                let (after, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after touch width check"))?;
                anyhow::ensure!(
                    (after - self.before).abs() < 0.01,
                    "Touch just outside WIDTH scrolled terminal: {} -> {after}",
                    self.before
                );
                anyhow::ensure!(
                    Some(ui.navigation) == self.original_nav,
                    "Outside touch moved navigation camera: {:?} -> {:?}",
                    self.original_nav,
                    ui.navigation
                );
                // Touch thumb drag upward with off-bar horizontal travel.
                let (top, height) = ui.bar_input.bounds.get();
                let Some((start, length)) = ui.thumb_span() else { return Ok(false) };
                let Some((before, ..)) = ui.scroll_range() else { return Ok(false) };
                let thumb_y = top + (start + length * 0.5) as f32;
                let from = point(px(bar_x(win)), px(thumb_y));
                let to = point(px(bar_x(win) - 80.), px((thumb_y - height * 0.2).max(top + 1.)));
                self.before = before;
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(2),
                        phase: TouchPhase::Started,
                        position: from,
                        ..Default::default()
                    }), c);
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(2),
                        phase: TouchPhase::Moved,
                        position: to,
                        ..Default::default()
                    }), c);
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(2),
                        phase: TouchPhase::Ended,
                        position: to,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 6;
            }
            6 => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after touch thumb drag"))?;
                anyhow::ensure!(
                    after < self.before - 10.,
                    "Touch thumb drag off-bar did not reveal older history: {} -> {after}",
                    self.before
                );
                let expected_scroll = (total - page - after) as f32;
                anyhow::ensure!(
                    (ui.mirrors[&pane].scroll - expected_scroll).abs() < 1.0,
                    "Terminal scroll {} disagreed with touch bar offset {after}",
                    ui.mirrors[&pane].scroll
                );
                anyhow::ensure!(
                    ui.bar_input.touch.is_none()
                        && ui.bar_input.drag.is_none()
                        && ui.bar_input.page.is_none()
                        && !ui.bar_input.hover,
                    "Touch thumb drag left active touch/drag/page or sticky hover"
                );
                anyhow::ensure!(
                    Some(ui.navigation) == self.original_nav,
                    "Touch thumb drag moved navigation camera: {:?} -> {:?}",
                    self.original_nav,
                    ui.navigation
                );
                anyhow::ensure!(
                    ui.mirrors[&pane].selection_gesture.is_none() && ui.local_mouse.is_none(),
                    "Touch thumb drag leaked terminal press"
                );
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 7;
            }
            7 => {
                // Touch track hold above thumb (immediate page + repeat), then cancel.
                let (top, height) = ui.bar_input.bounds.get();
                let (before, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range before touch track hold"))?;
                let target = point(px(bar_x(win)), px(top + height * 0.12));
                self.before = before;
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(3),
                        phase: TouchPhase::Started,
                        position: target,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 8;
            }
            8 => {
                anyhow::ensure!(
                    ui.bar_input.touch == Some(TouchId(3)) && ui.bar_input.page.is_some(),
                    "Touch hold above track did not begin touch-owned paging"
                );
                let after_press = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after touch track press"))?.0;
                anyhow::ensure!(
                    after_press < self.before,
                    "Touch track press did not immediately page upward: {} -> {after_press}",
                    self.before
                );
                self.before = after_press;
                self.timer = Some(Instant::now());
                self.stage = 9;
            }
            9 if self.timer.unwrap().elapsed() >= Duration::from_millis(850) => {
                let after = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after touch track hold"))?.0;
                anyhow::ensure!(
                    after < self.before,
                    "Holding touch above track did not repeat scrolling: {} -> {after}",
                    self.before
                );
                let (top, height) = ui.bar_input.bounds.get();
                let target = point(px(bar_x(win)), px(top + height * 0.12));
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::Touch(TouchEvent {
                        id: TouchId(3),
                        phase: TouchPhase::Cancelled,
                        position: target,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 10;
            }
            10 => {
                anyhow::ensure!(
                    ui.bar_input.touch.is_none()
                        && ui.bar_input.page.is_none()
                        && !ui.bar_input.hover,
                    "Cancelled touch above track did not stop paging"
                );
                self.before = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after touch cancel"))?.0;
                self.timer = Some(Instant::now());
                self.stage = 11;
            }
            11 if self.timer.unwrap().elapsed() >= Duration::from_millis(350) => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after touch cancel settle"))?;
                anyhow::ensure!(
                    (after - self.before).abs() < 0.01,
                    "Scroll continued after cancelled touch hold: {} -> {after}",
                    self.before
                );
                anyhow::ensure!(
                    Some(ui.navigation) == self.original_nav,
                    "Touch track hold moved navigation camera: {:?} -> {:?}",
                    self.original_nav,
                    ui.navigation
                );
                anyhow::ensure!(
                    ui.mirrors[&pane].selection_gesture.is_none() && ui.local_mouse.is_none(),
                    "Touch scrollbar interaction leaked into terminal selection input"
                );
                ui.touch.compact = false;
                ui.touch.enabled = false;
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 12;
            }
            12 if (ui.bar_input.bounds.get().0 - ui.tab_bar_height()).abs() <= 1.0 => {
                // Drag thumb upward via hit-tested GPUI mouse events.
                let (top, height) = ui.bar_input.bounds.get();
                let Some((start, length)) = ui.thumb_span() else { return Ok(false) };
                let Some((before, ..)) = ui.scroll_range() else { return Ok(false) };
                let x = bar_x(win);
                let from = point(px(x), px(top + (start + length * 0.5) as f32));
                let to = point(px(x), px((f32::from(from.y) - height * 0.2).max(top + 1.)));
                self.before = before;
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position: from,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position: to,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Default::default(),
                    }), c);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position: to,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 13;
            }
            13 => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after drag up"))?;
                anyhow::ensure!(after < self.before - 10., "Upward thumb drag did not reveal older history: {} -> {after}", self.before);
                let expected_scroll = (total - page - after) as f32;
                anyhow::ensure!(
                    (ui.mirrors[&pane].scroll - expected_scroll).abs() < 1.0,
                    "Terminal scroll {} disagreed with bar offset {after}",
                    ui.mirrors[&pane].scroll
                );
                anyhow::ensure!(
                    ui.bar_input.drag.is_none()
                        && ui.mirrors[&pane].selection_gesture.is_none()
                        && ui.local_mouse.is_none(),
                    "Thumb drag left active drag or leaked terminal press"
                );
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 14;
            }
            14 => {
                // Drag thumb downward via hit-tested GPUI mouse events.
                let (top, height) = ui.bar_input.bounds.get();
                let Some((start, length)) = ui.thumb_span() else { return Ok(false) };
                let Some((before, ..)) = ui.scroll_range() else { return Ok(false) };
                let x = bar_x(win);
                let from = point(px(x), px(top + (start + length * 0.5) as f32));
                let to = point(px(x), px((f32::from(from.y) + height * 0.2).min(top + height - 1.)));
                self.before = before;
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position: from,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position: to,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Default::default(),
                    }), c);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position: to,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 15;
            }
            15 => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range after drag down"))?;
                anyhow::ensure!(after > self.before + 10., "Downward thumb drag did not reveal newer history: {} -> {after}", self.before);
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 16;
            }
            16 => {
                // Click empty track above thumb.
                let (top, height) = ui.bar_input.bounds.get();
                let (before, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?;
                let target = point(px(bar_x(win)), px(top + height * 0.12));
                self.before = before;
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position: target,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position: target,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 17;
            }
            17 => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?;
                anyhow::ensure!(after < self.before, "Track click above did not move upward: {} -> {after}", self.before);
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 18;
            }
            18 => {
                // Click empty track below thumb.
                let (top, height) = ui.bar_input.bounds.get();
                let (before, ..) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?;
                let target = point(px(bar_x(win)), px(top + height * 0.88));
                self.before = before;
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position: target,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position: target,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 19;
            }
            19 => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?;
                anyhow::ensure!(after > self.before, "Track click below did not move downward: {} -> {after}", self.before);
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 20;
            }
            20 => {
                // Hold empty track above thumb.
                let (top, height) = ui.bar_input.bounds.get();
                let target = point(px(bar_x(win)), px(top + height * 0.12));
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position: target,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 21;
            }
            21 => {
                anyhow::ensure!(ui.bar_input.page.is_some(), "Holding above track did not begin paging");
                self.before = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                self.timer = Some(Instant::now());
                self.stage = 22;
            }
            22 if self.timer.unwrap().elapsed() >= Duration::from_millis(850) => {
                let after = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                anyhow::ensure!(after < self.before, "Holding above track did not repeat scrolling: {} -> {after}", self.before);
                let (top, height) = ui.bar_input.bounds.get();
                let outside = point(px(bar_x(win) - 80.), px(top + height * 0.12));
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position: outside,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Default::default(),
                    }), c);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position: outside,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 23;
            }
            23 => {
                anyhow::ensure!(ui.bar_input.page.is_none(), "Release outside above track did not stop paging");
                self.before = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                self.timer = Some(Instant::now());
                self.stage = 24;
            }
            24 if self.timer.unwrap().elapsed() >= Duration::from_millis(350) => {
                let (after, page, total) = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?;
                anyhow::ensure!((after - self.before).abs() < 0.01, "Scroll continued after release outside above track: {} -> {after}", self.before);
                ui.scroll_to_offset((total - page) * 0.5)?;
                cx.notify();
                repaint(win, cx);
                self.stage = 25;
            }
            25 => {
                // Hold empty track below thumb.
                let (top, height) = ui.bar_input.bounds.get();
                let target = point(px(bar_x(win)), px(top + height * 0.88));
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                        position: target,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 26;
            }
            26 => {
                anyhow::ensure!(ui.bar_input.page.is_some(), "Holding below track did not begin paging");
                self.before = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                self.timer = Some(Instant::now());
                self.stage = 27;
            }
            27 if self.timer.unwrap().elapsed() >= Duration::from_millis(850) => {
                let after = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                anyhow::ensure!(after > self.before, "Holding below track did not repeat scrolling: {} -> {after}", self.before);
                let (top, height) = ui.bar_input.bounds.get();
                let outside = point(px(bar_x(win) - 80.), px(top + height * 0.88));
                win.defer(cx, move |w, c| {
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                        position: outside,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Default::default(),
                    }), c);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                        position: outside,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }), c);
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.stage = 28;
            }
            28 => {
                anyhow::ensure!(ui.bar_input.page.is_none(), "Release outside below track did not stop paging");
                self.before = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                self.timer = Some(Instant::now());
                self.stage = 29;
            }
            29 if self.timer.unwrap().elapsed() >= Duration::from_millis(350) => {
                let after = ui.scroll_range().ok_or_else(|| anyhow::anyhow!("Missing range"))?.0;
                anyhow::ensure!((after - self.before).abs() < 0.01, "Scroll continued after release outside below track: {} -> {after}", self.before);
                anyhow::ensure!(
                    Some(ui.navigation) == self.original_nav,
                    "Scrollbar interaction moved navigation camera: {:?} -> {:?}",
                    self.original_nav,
                    ui.navigation
                );
                anyhow::ensure!(
                    ui.mirrors[&pane].selection_gesture.is_none() && ui.local_mouse.is_none(),
                    "Scrollbar presses leaked into terminal selection input"
                );
                let Some((start, _)) = ui.thumb_span() else { return Ok(false) };
                anyhow::ensure!(start > 1., "Expected track above thumb");
                ui.bar_press(start as f32 / 2., cx);
                anyhow::ensure!(ui.bar_input.page.is_some(), "Track press missed");
                ui.mirrors.get_mut(&pane).unwrap().vt.vt_write(b"\x1b[?1049h");
                cx.notify();
                self.stage = 30;
            }
            30 => {
                anyhow::ensure!(
                    ui.scroll_range().is_none() && ui.bar_input.page.is_none(),
                    "Track hold survived alternate screen"
                );
                let mirror = ui.mirrors.get_mut(&pane).unwrap();
                mirror.vt.vt_write(b"\x1b[?1049l");
                self.scroll = mirror.scroll;
                self.restored = Some(Instant::now());
                cx.notify();
                self.stage = 31;
            }
            31 if self.restored.unwrap().elapsed() >= INITIAL_DELAY + REPEAT_DELAY * 2 => {
                anyhow::ensure!(
                    ui.mirrors[&pane].scroll == self.scroll,
                    "Stale paging timer scrolled the restored screen"
                );
                let (start, length) = ui.thumb_span().ok_or_else(|| anyhow::anyhow!("Missing restored thumb"))?;
                ui.bar_press((start + length / 2.) as f32, cx);
                anyhow::ensure!(ui.bar_input.drag.is_some(), "Thumb press missed");
                let second = ui.tab;
                ui.select(self.first)?;
                anyhow::ensure!(ui.pane != Some(pane), "First tab retained the second pane");
                ui.select(second)?;
                anyhow::ensure!(
                    ui.pane == Some(pane) && ui.bar_input.drag.is_none(),
                    "Switching away and back before repaint revived the thumb drag"
                );
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
