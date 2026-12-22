//! Replay raw touches on the touch `⋯` menu (`--touch-controls`): a held row
//! shows its pressed background through a long press and opens on release; a
//! release just past its edge, a drag out, a cancel and a second finger open
//! nothing; a fresh tap then opens it exactly once. A swipe past the tap
//! slop on a row clears its press and opens nothing, and a press on a
//! separator or disabled row highlights no row.
use super::*;
use crate::main_menu::{LEVELS, Row, groups, rows};

/// Two adjacent submenu rows of one menu level, so a wrong activation only
/// opens a submenu.
#[derive(Clone)]
struct Target {
    path: Vec<usize>,
    /// Item indices of the upper and lower rows.
    upper: usize,
    lower: usize,
    /// The upper row's entry index: activating it appends this to the path.
    entry: usize,
}

/// The popup item index of `row` at a level: a submenu's Back row is followed
/// by a separator item.
fn item(nested: bool, row: usize) -> usize {
    if nested && row > 0 { row + 1 } else { row }
}

fn check_view_panels(ui: &Desktop, menus: &[gpui::OwnedMenu]) -> anyhow::Result<()> {
    use gpui::OwnedMenuItem;
    use graffitty_client_config::bindings::Action;
    let view = menus.iter().find(|menu| menu.name.as_ref() == ui.label("View"))
        .ok_or_else(|| anyhow::anyhow!("Missing View menu"))?;
    let action_for = |item: &OwnedMenuItem| match item {
        OwnedMenuItem::Action { action, .. } => crate::main_menu::bindable_menu_action(action.as_ref()),
        _ => None,
    };
    let start = view.items.iter().position(|item| action_for(item) == Some(Action::ShowAllTabs))
        .ok_or_else(|| anyhow::anyhow!("Missing Show All Tabs in View"))?;
    let expected = [
        Some(Action::ShowAllTabs), None, Some(Action::Agents), Some(Action::AllSessions),
        Some(Action::PaneStatus), Some(Action::ResourceMonitor), Some(Action::Messages),
        Some(Action::Notifications), Some(Action::StatusLine), None, Some(Action::FitToPane),
    ];
    for (offset, wanted) in expected.into_iter().enumerate() {
        let item = view.items.get(start + offset);
        if let Some(command) = wanted {
            anyhow::ensure!(item.and_then(action_for) == Some(command), "Expected {command:?} at View offset {offset}");
            anyhow::ensure!(view.items.iter().filter(|row| action_for(row) == Some(command)).count() == 1,
                "Duplicate View command {command:?}");
        } else {
            anyhow::ensure!(matches!(item, Some(OwnedMenuItem::Separator)), "Expected View separator at offset {offset}");
        }
    }
    Ok(())
}

fn find(menus: &[gpui::OwnedMenu]) -> Option<Target> {
    let mut paths: Vec<Vec<usize>> = groups(menus).into_iter().map(|(index, _)| vec![index]).collect();
    while let Some(path) = paths.first().cloned() {
        paths.remove(0);
        let level = rows(menus, &path)?;
        let nested = path.len() > 1;
        for (index, pair) in level.windows(2).enumerate() {
            if let [Row::Submenu { index: entry, .. }, Row::Submenu { .. }] = pair {
                return Some(Target { upper: item(nested, index), lower: item(nested, index + 1), entry: *entry, path });
            }
        }
        if path.len() < 3 {
            paths.extend(level.iter().filter_map(|row| match row {
                Row::Submenu { index, .. } => Some([path.as_slice(), &[*index]].concat()),
                _ => None,
            }));
        }
    }
    None
}

/// The first menu level, `prefer` first, with a separator between two rows.
fn gap_level(menus: &[gpui::OwnedMenu], prefer: &[usize]) -> Option<Vec<usize>> {
    let has_gap = |path: &[usize]| rows(menus, path).is_some_and(|level| level.contains(&Row::Separator));
    if has_gap(prefer) {
        return Some(prefer.to_vec());
    }
    let mut paths: Vec<Vec<usize>> = groups(menus).into_iter().map(|(index, _)| vec![index]).collect();
    while !paths.is_empty() {
        let path = paths.remove(0);
        if has_gap(&path) {
            return Some(path);
        }
        if path.len() < 3 {
            paths.extend(rows(menus, &path)?.iter().filter_map(|row| match row {
                Row::Submenu { index, .. } => Some([path.as_slice(), &[*index]].concat()),
                _ => None,
            }));
        }
    }
    None
}

/// Centers of the painted items that take no press: each separator,
/// heading or disabled row between two enabled rows.
fn gaps(bounds: &[Option<Bounds<Pixels>>]) -> Vec<Point<Pixels>> {
    (1..bounds.len().saturating_sub(1))
        .filter_map(|i| match (bounds[i - 1], bounds[i], bounds[i + 1]) {
            (Some(above), None, Some(below)) if below.top() > above.bottom() => {
                Some(point(above.center().x, above.bottom() + (below.top() - above.bottom()) / 2.))
            }
            _ => None,
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Trial {
    stage: u8,
    began: Option<Instant>,
    held: Option<Instant>,
    /// How long after the long-held press its row was first seen pressed.
    press_seen: Option<Duration>,
    touch: u64,
    target: Option<Target>,
    upper: Bounds<Pixels>,
    lower: Bounds<Pixels>,
    /// The level open under test: the target's, then the gap level's.
    path: Vec<usize>,
    /// The swipe's end point, inside the pressed row.
    swiped: Point<Pixels>,
    /// Separator and disabled row centers still to press.
    gaps: Vec<Point<Pixels>>,
    /// An enabled row of the gap level, pressed last to show presses land there.
    control: usize,
    /// Last observed window viewport size and when it stabilized, so startup
    /// OS/WM window resizes settle before any touches are injected.
    viewport: Option<(Size<Pixels>, Instant)>,
}

impl Trial {
    fn id(&self) -> &'static str {
        LEVELS[self.path.len().max(1).min(LEVELS.len()) - 1]
    }

    /// Opens the target's level.
    fn open(&mut self, ui: &mut Desktop, cx: &mut Context<Desktop>) {
        let path = self.target.as_ref().unwrap().path.clone();
        self.open_path(path, ui, cx);
    }

    fn open_path(&mut self, path: Vec<usize>, ui: &mut Desktop, cx: &mut Context<Desktop>) {
        self.path = path.clone();
        ui.touch.menu = Some(path);
        ui.popup_menus.borrow_mut().reopen(self.id());
        cx.notify();
    }

    fn pressed(&self, ui: &Desktop) -> Option<usize> {
        context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).0
    }

    /// Still at the level under test: nothing was activated.
    fn unopened(&self, ui: &Desktop) -> bool {
        ui.touch.menu.as_ref() == Some(&self.path)
    }

    pub(super) fn step(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> anyhow::Result<bool> {
        anyhow::ensure!(ui.touch.enabled, "Run the touch menu press replay with --touch-controls");
        // macOS keeps its menu bar and draws no `⋯` menu; float the same one
        // for this replay only, so its rows paint and can be pressed.
        ui.touch.smoke_menu = true;
        anyhow::ensure!(self.began.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(30),
            "Touch menu press replay stalled in stage {}: menu {:?}, pressed {:?}, painted rows {:?}, compact {}",
            self.stage, ui.touch.menu, self.pressed(ui),
            context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1, ui.touch.compact);
        let window = win.window_handle();
        let next = |touch: &mut u64| { *touch += 1; *touch };
        let dispatch = |events: Vec<(u64, TouchPhase, Point<Pixels>)>, cx: &mut Context<Desktop>| {
            cx.defer(move |cx| {
                window.update(cx, |_, win, cx| {
                    for (id, phase, position) in events {
                        win.dispatch_event(gpui::PlatformInput::Touch(TouchEvent {
                            id: gpui::TouchId(id), phase, position, ..Default::default()
                        }), cx);
                    }
                }).unwrap();
            });
        };
        let unopened = self.unopened(ui);
        let pressed = self.pressed(ui);
        let (upper, lower) = (self.upper.center(), self.lower.center());
        match self.stage {
            0 if ui.tab.is_some() => {
                // Wait for startup OS/window-manager resizing to settle before
                // opening the menu or injecting any scripted touch contacts.
                let size = win.viewport_size();
                match self.viewport {
                    Some((prev, since)) if prev == size && since.elapsed() >= Duration::from_secs(1) => {}
                    Some((prev, _)) if prev == size => return Ok(false),
                    _ => {
                        self.viewport = Some((size, Instant::now()));
                        return Ok(false);
                    }
                }
                let menus = cx.get_menus().unwrap_or_default();
                check_view_panels(ui, &menus)?;
                let target = find(&menus);
                self.target = Some(target.ok_or_else(|| anyhow::anyhow!("No menu level has two adjacent submenus"))?);
                self.open(ui, cx);
                self.stage = 1;
            }
            // Wait for both rows to paint, then press near the upper row's
            // bottom edge and lift 2 pt into the lower row, inside the slop.
            1 | 3 => {
                let target = self.target.clone().unwrap();
                let bounds = context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1;
                let (Some(Some(upper)), Some(Some(lower))) = (bounds.get(target.upper), bounds.get(target.lower)) else {
                    if bounds.len() > target.lower {
                        ui.lists.get(self.id(), false).handle().scroll_to_item(target.lower + 2);
                        cx.notify();
                    }
                    return Ok(false);
                };
                (self.upper, self.lower) = (*upper, *lower);
                if self.stage == 3 {
                    // Long-held tap on the upper row.
                    let id = next(&mut self.touch);
                    dispatch(vec![(id, TouchPhase::Started, self.upper.center())], cx);
                    self.held = Some(Instant::now());
                    self.stage = 4;
                    return Ok(false);
                }
                let id = next(&mut self.touch);
                let edge = self.upper.bottom();
                dispatch(vec![(id, TouchPhase::Started, point(upper.center().x, edge - px(3.)))], cx);
                self.stage = 2;
            }
            2 if pressed == Some(self.target.as_ref().unwrap().upper) => {
                let id = self.touch;
                dispatch(vec![(id, TouchPhase::Ended, point(upper.x, self.upper.bottom() + px(2.)))], cx);
                self.stage = 3;
                return Ok(false);
            }
            4 => {
                let target = self.target.as_ref().unwrap();
                anyhow::ensure!(unopened, "Releasing 2 pt past the row edge opened a submenu: {:?}", ui.touch.menu);
                let held = self.held.unwrap().elapsed();
                if pressed == Some(target.upper) && self.press_seen.is_none() {
                    self.press_seen = Some(held);
                }
                if held < Duration::from_millis(50) {
                    return Ok(false);
                }
                // Never seen pressed: the contact was ignored or braked. Seen,
                // then cleared: a resize, reopen or cancel dropped it.
                anyhow::ensure!(
                    pressed == Some(target.upper),
                    "The held row lost its pressed state: {pressed:?} after {held:?} (first pressed at {:?}); touch {}, viewport {:?}, painted rows {:?}",
                    self.press_seen,
                    context_menu::touch_debug(&ui.popup_menus.borrow()),
                    win.viewport_size(),
                    context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1,
                );
                // Past the long-press delay, the row is still pressed.
                if self.held.unwrap().elapsed() < Duration::from_millis(800) {
                    return Ok(false);
                }
                dispatch(vec![(self.touch, TouchPhase::Ended, upper)], cx);
                self.stage = 5;
            }
            5 => {
                let target = self.target.as_ref().unwrap();
                let opened = [target.path.as_slice(), &[target.entry]].concat();
                if ui.touch.menu.as_ref() != Some(&opened) {
                    anyhow::ensure!(unopened, "A long-held release opened {:?}, not {opened:?}", ui.touch.menu);
                    return Ok(false);
                }
                anyhow::ensure!(self.pressed(ui).is_none(), "The pressed state outlived the release");
                self.open(ui, cx);
                self.stage = 6;
            }
            // Drag off the row and back, then hold still and lift: the
            // highlight clears, stays clear, and nothing activates. Moves land
            // on separate frames and the finger rests before lifting, so no
            // fling brakes the next contact.
            6 if pressed.is_none() && unopened => {
                let target = self.target.clone().unwrap();
                let bounds = context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1;
                let (Some(Some(upper_b)), Some(Some(lower_b))) = (bounds.get(target.upper), bounds.get(target.lower)) else {
                    if bounds.len() > target.lower {
                        ui.lists.get(self.id(), false).handle().scroll_to_item(target.lower + 2);
                        cx.notify();
                    }
                    return Ok(false);
                };
                (self.upper, self.lower) = (*upper_b, *lower_b);
                let id = next(&mut self.touch);
                dispatch(vec![(id, TouchPhase::Started, self.upper.center())], cx);
                self.stage = 7;
            }
            7 => {
                anyhow::ensure!(pressed == self.target.as_ref().map(|t| t.upper), "The drag-out press missed: {pressed:?}");
                dispatch(vec![(self.touch, TouchPhase::Moved, lower)], cx);
                self.stage = 8;
            }
            8 => {
                anyhow::ensure!(pressed.is_none(), "Dragging off the row kept it pressed");
                dispatch(vec![(self.touch, TouchPhase::Moved, upper)], cx);
                self.held = Some(Instant::now());
                self.stage = 9;
            }
            9 if self.held.unwrap().elapsed() >= Duration::from_millis(250) => {
                anyhow::ensure!(pressed.is_none(), "Sliding back onto the row re-armed it");
                dispatch(vec![(self.touch, TouchPhase::Ended, upper)], cx);
                self.held = Some(Instant::now());
                self.stage = 10;
            }
            // A cancelled touch.
            10 if self.held.unwrap().elapsed() >= Duration::from_millis(150) => {
                anyhow::ensure!(unopened && pressed.is_none(), "A drag out and back activated the row: {:?}", ui.touch.menu);
                let id = next(&mut self.touch);
                dispatch(vec![(id, TouchPhase::Started, upper)], cx);
                self.stage = 11;
            }
            11 => {
                anyhow::ensure!(pressed.is_some(), "The cancel press missed");
                dispatch(vec![(self.touch, TouchPhase::Cancelled, upper)], cx);
                self.stage = 12;
            }
            // A second finger beside the first.
            12 => {
                anyhow::ensure!(unopened && pressed.is_none(), "A cancelled touch left the row pressed or activated it");
                let first = next(&mut self.touch);
                let second = next(&mut self.touch);
                dispatch(vec![(first, TouchPhase::Started, upper), (second, TouchPhase::Started, lower)], cx);
                self.stage = 13;
            }
            13 => {
                anyhow::ensure!(pressed.is_none(), "A second finger left a row pressed");
                let second = self.touch;
                dispatch(vec![(second, TouchPhase::Ended, lower), (second - 1, TouchPhase::Ended, upper)], cx);
                self.held = Some(Instant::now());
                self.stage = 14;
            }
            // A fresh tap, past the double-tap interval, opens the row once.
            14 if self.held.unwrap().elapsed() >= Duration::from_millis(500) => {
                anyhow::ensure!(unopened, "Two fingers activated a row: {:?}", ui.touch.menu);
                let id = next(&mut self.touch);
                dispatch(vec![(id, TouchPhase::Started, upper), (id, TouchPhase::Ended, upper)], cx);
                self.stage = 15;
            }
            15 => {
                let target = self.target.as_ref().unwrap();
                let opened = [target.path.as_slice(), &[target.entry]].concat();
                if ui.touch.menu.as_ref() == Some(&opened) {
                    self.open(ui, cx);
                    self.held = Some(Instant::now());
                    self.stage = 16;
                    return Ok(false);
                }
                anyhow::ensure!(unopened, "A fresh tap opened {:?}, not {opened:?}", ui.touch.menu);
            }
            // A swipe that stays on the row but passes the tap slop scrolls:
            // the highlight clears and the lift opens nothing.
            16 if pressed.is_none() && unopened && self.held.unwrap().elapsed() >= Duration::from_millis(500) => {
                let target = self.target.clone().unwrap();
                let bounds = context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1;
                let (Some(Some(upper_b)), Some(Some(lower_b))) = (bounds.get(target.upper), bounds.get(target.lower)) else {
                    if bounds.len() > target.lower {
                        ui.lists.get(self.id(), false).handle().scroll_to_item(target.lower + 2);
                        cx.notify();
                    }
                    return Ok(false);
                };
                (self.upper, self.lower) = (*upper_b, *lower_b);
                let id = next(&mut self.touch);
                dispatch(vec![(id, TouchPhase::Started, self.upper.center())], cx);
                self.stage = 17;
            }
            17 => {
                anyhow::ensure!(pressed == self.target.as_ref().map(|t| t.upper), "The swipe press missed: {pressed:?}");
                let slop = gpui::GestureTuning::default().touch_slop;
                self.swiped = point(upper.x, upper.y + slop + px(2.));
                anyhow::ensure!(self.upper.contains(&self.swiped), "Row {:?} is too short to swipe past the slop inside it", self.upper);
                dispatch(vec![(self.touch, TouchPhase::Moved, self.swiped)], cx);
                self.stage = 18;
            }
            18 => {
                anyhow::ensure!(pressed.is_none(), "A swipe past the tap slop kept the row pressed");
                self.held = Some(Instant::now());
                self.stage = 24;
            }
            // Rest before lifting: no fling may brake (and so silence) the
            // presses that follow.
            24 if self.held.unwrap().elapsed() >= Duration::from_millis(250) => {
                anyhow::ensure!(pressed.is_none(), "A resting swipe re-armed the row");
                dispatch(vec![(self.touch, TouchPhase::Ended, self.swiped)], cx);
                self.held = Some(Instant::now());
                self.stage = 19;
            }
            // Separators and disabled rows take no press.
            19 if self.held.unwrap().elapsed() >= Duration::from_millis(300) => {
                anyhow::ensure!(unopened && pressed.is_none(), "A swipe activated the row: {:?}", ui.touch.menu);
                let menus = cx.get_menus().unwrap_or_default();
                let level = gap_level(&menus, &self.path).ok_or_else(|| anyhow::anyhow!("No menu level has a separator"))?;
                self.open_path(level, ui, cx);
                self.held = Some(Instant::now());
                self.stage = 20;
            }
            20 if self.held.unwrap().elapsed() >= Duration::from_millis(500) => {
                let bounds = context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1;
                if bounds.iter().flatten().count() < 2 {
                    return Ok(false);
                }
                self.gaps = gaps(&bounds);
                anyhow::ensure!(!self.gaps.is_empty(), "Level {:?} painted no separator or disabled row between rows: {bounds:?}", self.path);
                self.stage = 21;
            }
            21 => {
                if self.gaps.is_empty() {
                    // Control: an enabled row on this level does press.
                    let bounds = context_menu::touch_probe(&ui.popup_menus.borrow(), self.id()).1;
                    let (index, row) = bounds.iter().enumerate().find_map(|(i, b)| b.map(|b| (i, b)))
                        .ok_or_else(|| anyhow::anyhow!("Level {:?} lost its painted rows", self.path))?;
                    self.control = index;
                    let id = next(&mut self.touch);
                    dispatch(vec![(id, TouchPhase::Started, row.center())], cx);
                    self.stage = 25;
                    return Ok(false);
                }
                self.swiped = self.gaps.remove(0);
                let id = next(&mut self.touch);
                dispatch(vec![(id, TouchPhase::Started, self.swiped)], cx);
                self.stage = 22;
            }
            22 => {
                anyhow::ensure!(pressed.is_none(), "A press at {:?}, between rows, highlighted row {pressed:?}", self.swiped);
                dispatch(vec![(self.touch, TouchPhase::Ended, self.swiped)], cx);
                self.held = Some(Instant::now());
                self.stage = 23;
            }
            23 if self.held.unwrap().elapsed() >= Duration::from_millis(500) => {
                anyhow::ensure!(unopened && pressed.is_none(), "A tap at {:?}, between rows, activated {:?}", self.swiped, ui.touch.menu);
                self.stage = 21;
            }
            25 => {
                anyhow::ensure!(pressed == Some(self.control), "The control press on row {} missed: {pressed:?}", self.control);
                dispatch(vec![(self.touch, TouchPhase::Cancelled, Point::default())], cx);
                self.stage = 26;
            }
            26 => {
                anyhow::ensure!(unopened && pressed.is_none(), "The cancelled control press left a row pressed or activated it");
                ui.touch.menu = None;
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
