//! A stashed pane dropped on a free stashed spot stays there while zoomed out.
//!
//! Fixture on the smoke's own server: physics tiling, one Main
//! View pane ringed by nine stashed panes, the physics anchor stashed and no
//! pane graph-floating, then Fit to All Panes. Two drags move a stashed
//! header to an empty spot:
//!
//! 1. A plain drag with real mouse events.
//! 2. A drag held while an unrelated focus change commits a newer revision.
//!    It runs through the app's drag calls: AppKit ends a synthetic press
//!    that stays down across frames when the real pointer hovers.
//! 3. The current physics anchor moved with real mouse events; it stays the
//!    anchor.
//! 4. A drag held while the server moves the same pane elsewhere. The drop
//!    must not overwrite that move: the server's place and anchor stand.
//! 5. A long real drag (many native `LeftMouseDragged` samples) whose native
//!    `LeftMouseUp` has `clickCount` 0, as AppKit reports a release after a
//!    drag. The event goes through `platform_input_from_native`, so a real
//!    release must drop. Only the window's own lost-release replay may report
//!    no clicks. All samples go in one batch: these posted events never press
//!    the physical button, so a pause longer than the replay's wait (6 ticks
//!    of 16 ms) would rightly end the drag as a lost release.
//!
//! After each drop settles, the server layout and the painted pane under the
//! expected place must hold for `HOLD`.
use super::*;
use graffitty_workspace_core::tiling::{Rect, TabLayout};
use std::collections::BTreeMap;
use objc2_app_kit::NSEventType as Event;

const PANES: usize = 10;
/// Sheet units between stashed panes and Main View.
const MARGIN: f32 = 100.;
/// How far a landing may sit from its target, in sheet units.
const TOLERANCE: f32 = 6.;
/// How long a settled drop must keep its place.
const HOLD: Duration = Duration::from_millis(1500);
/// Header press point below a pane's top edge, in sheet units.
const HEADER: f32 = 10.;
/// Native drag samples in case 5's long drag.
const LONG_DRAG_SAMPLES: usize = 40;
/// Longest wait in one phase; creating the panes is the slowest.
const PHASE_LIMIT: Duration = Duration::from_secs(30);

struct Case {
    key: String,
    target: [f32; 2],
    to: Point<Pixels>,
    revision: u64,
    focus: Option<String>,
    /// The physics anchor the settled layout must have, when checked.
    anchor: Option<String>,
    /// Case 4: the place the server moved the pane to during the drag.
    concurrent: Option<[f32; 2]>,
    settled: Option<(Instant, Rect)>,
}

#[derive(Default)]
pub(super) struct Trial {
    pub phase: usize,
    created: usize,
    main: String,
    /// Planned stashed rectangles, by role.
    slots: BTreeMap<&'static str, (String, Rect)>,
    size: [f32; 2],
    case: Option<Case>,
    /// The phase being waited on and since when.
    entered: Option<(usize, Instant)>,
}

impl Trial {
    pub fn step(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> Result<bool> {
        let Some(tab) = ui.tab else { return Ok(false) };
        let Some(area) = ui.tab_area(tab) else { return Ok(false) };
        win.defer(cx, |w, c| { w.refresh(); w.draw(c).clear(c); });
        if self.entered.is_none_or(|(phase, _)| phase != self.phase) {
            println!("Stash drop phase {}.", self.phase);
            self.entered = Some((self.phase, Instant::now()));
        }
        let waited = self.entered.unwrap().1.elapsed();
        anyhow::ensure!(waited < PHASE_LIMIT, "Stash drop phase {} stalled for {waited:?}: {}", self.phase, self.describe(ui, tab));
        match self.phase {
            0 => {
                if ui.frames.len() >= PANES {
                    self.phase = 1;
                } else if ui.frames.len() == self.created + 1 && !ui.workspace_edit_pending() {
                    self.created += 1;
                    ui.perform(Action::NewPaneRight, cx)?;
                }
            }
            1 if !ui.workspace_edit_pending() && ui.pending_drop.is_none() => {
                ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,
                    "edit":{"op":"tab","tab":tab,"layout":self.fixture(ui, tab, area)?,"settings":null}}))?;
                self.phase = 2;
            }
            2 if self.fixture_applied(ui, tab) => {
                println!("Fixture: physics tiling, Main {} and 9 stashed panes, anchor {}.", self.main, self.slots["left-top"].0);
                ui.perform(Action::FitToAllPanes, cx)?;
                self.phase = 3;
            }
            3 if self.camera_still(ui) => {
                // Case 1: top-middle slides left to the empty top-left corner.
                let (key, rect) = self.slots["top"].clone();
                let target = [area[0] - self.size[0] - MARGIN, rect[1]];
                self.begin(ui, win, cx, area, key, rect, target, false)?;
                self.phase = 4;
            }
            4 => {
                if self.judge(ui, win, cx, tab, area)? {
                    println!("Case 1: a plain drop kept its stashed spot.");
                    self.phase = 5;
                }
            }
            5 if self.camera_still(ui) => {
                // Case 2: right-top lifts to the empty top-right corner; the
                // release waits for an unrelated focus change.
                let (key, rect) = self.slots["right-top"].clone();
                let target = [rect[0], area[1] - self.size[1] - MARGIN];
                self.begin(ui, win, cx, area, key, rect, target, true)?;
                self.phase = 6;
            }
            6 => {
                anyhow::ensure!(ui.geometry.as_ref().is_some_and(|drag| drag.has_moved()),
                    "The held drag ended before the focus change: {}", self.describe(ui, tab));
                let case = self.case.as_mut().unwrap();
                let focus = self.slots["bottom-left"].0.clone();
                let mut layout = ui.state.layout.tabs[&tab].clone();
                anyhow::ensure!(layout.focused != focus, "The focus change must change the layout");
                layout.focused = focus.clone();
                case.revision = ui.state.revision;
                case.focus = Some(focus);
                ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,
                    "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
                self.phase = 7;
            }
            7 => {
                let case = self.case.as_ref().unwrap();
                if ui.state.revision > case.revision && ui.state.layout.tabs[&tab].focused == *case.focus.as_ref().unwrap() {
                    println!("Focus moved to {} at revision {}; drag still held: {}.", case.focus.as_ref().unwrap(),
                        ui.state.revision, ui.geometry.is_some());
                    // Release as the mouse-up handler does.
                    let to = case.to;
                    ui.drag_geometry(to, true, win)?;
                    self.phase = 8;
                }
            }
            8 => {
                if self.judge(ui, win, cx, tab, area)? {
                    println!("Case 2: a drop released after a newer revision kept its stashed spot and the focus change.");
                    self.phase = 9;
                }
            }
            9 if self.camera_still(ui) => {
                // Case 3: the anchor (case 2's pane) moves to the spot case 1 emptied.
                let layout = &ui.state.layout.tabs[&tab];
                let key = layout.physics_anchor.clone().ok_or_else(|| anyhow::anyhow!("Case 3 needs a physics anchor"))?;
                anyhow::ensure!(key == self.slots["right-top"].0, "Case 2 did not make {} the anchor: {key}", self.slots["right-top"].0);
                let rect = layout.window(&key).unwrap().rect;
                let target: [f32; 2] = self.slots["top"].1[..2].try_into().unwrap();
                self.begin(ui, win, cx, area, key.clone(), rect, target, false)?;
                self.case.as_mut().unwrap().anchor = Some(key);
                self.phase = 10;
            }
            10 => {
                if self.judge(ui, win, cx, tab, area)? {
                    println!("Case 3: the moved physics anchor kept its new spot and stayed the anchor.");
                    self.phase = 11;
                }
            }
            11 if self.camera_still(ui) => {
                // Case 4: bottom-right heads for the empty bottom middle while
                // the server moves it to the top-right corner case 3 emptied.
                let layout = &ui.state.layout.tabs[&tab];
                let anchor = layout.physics_anchor.clone();
                let key = self.slots["bottom-right"].0.clone();
                let rect = layout.window(&key).unwrap().rect;
                let target = [area[0] + (area[2] - self.size[0]) / 2., rect[1]];
                self.begin(ui, win, cx, area, key, rect, target, true)?;
                self.case.as_mut().unwrap().anchor = anchor;
                self.phase = 12;
            }
            12 => {
                anyhow::ensure!(ui.geometry.as_ref().is_some_and(|drag| drag.has_moved()),
                    "The held drag ended before the concurrent move: {}", self.describe(ui, tab));
                let moved = [self.slots["right-top"].1[0], self.slots["top"].1[1]];
                let case = self.case.as_mut().unwrap();
                let mut layout = ui.state.layout.tabs[&tab].clone();
                let window = layout.window_mut(&case.key).unwrap();
                window.rect[..2].copy_from_slice(&moved);
                case.revision = ui.state.revision;
                case.concurrent = Some(moved);
                ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,
                    "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
                self.phase = 13;
            }
            13 => {
                let case = self.case.as_ref().unwrap();
                let moved = case.concurrent.unwrap();
                if ui.state.revision > case.revision
                    && ui.state.layout.tabs[&tab].window(&case.key)
                        .is_some_and(|w| (w.rect[0] - moved[0]).abs() < 0.5 && (w.rect[1] - moved[1]).abs() < 0.5)
                {
                    println!("The server moved {} to {moved:?} at revision {}; drag still held: {}.", case.key,
                        ui.state.revision, ui.geometry.is_some());
                    let to = case.to;
                    ui.drag_geometry(to, true, win)?;
                    self.phase = 14;
                }
            }
            14 => {
                if self.judge(ui, win, cx, tab, area)? {
                    println!("Case 4: the conflicting drop left the server's move and anchor in place.");
                    self.phase = 15;
                }
            }
            15 if self.camera_still(ui) => {
                // Case 5: case 4's pane, now in the top-right corner, takes a
                // long wavering drag down to the right-top spot case 2 emptied.
                let key = self.slots["bottom-right"].0.clone();
                let rect = ui.state.layout.tabs[&tab].window(&key).unwrap().rect;
                let target: [f32; 2] = self.slots["right-top"].1[..2].try_into().unwrap();
                self.begin_native(ui, win, cx, area, key.clone(), rect, target)?;
                self.case.as_mut().unwrap().anchor = Some(key);
                self.phase = 16;
            }
            16 => {
                if self.judge(ui, win, cx, tab, area)? {
                    println!("Case 5: a native mouse-up without clicks after a long drag dropped the pane.");
                    return Ok(true);
                }
            }
            _ => {}
        }
        Ok(false)
    }

    /// Main View holds the lowest pane; nine stashed panes ring it.
    fn fixture(&mut self, ui: &Desktop, tab: u64, area: Rect) -> Result<TabLayout> {
        let mut layout = ui.state.layout.tabs[&tab].clone();
        let mut keys: Vec<String> = layout.windows.iter().map(|w| w.key.clone()).collect();
        keys.sort_by_key(|k| pane_id::parse(k).unwrap_or(u64::MAX));
        anyhow::ensure!(keys.len() == PANES, "Expected {PANES} panes, got {}", keys.len());
        let [ax, ay, aw, ah] = area;
        let [w, h] = [aw * 0.25, ah * 0.25];
        self.size = [w, h];
        let (left, right) = (ax - w - MARGIN, ax + aw + MARGIN);
        let (top, bottom) = (ay - h - MARGIN, ay + ah + MARGIN);
        // The top-left and top-right corners and the bottom middle stay empty.
        let places = [
            ("left-top", [left, ay]), ("left-middle", [left, ay + (ah - h) / 2.]), ("left-bottom", [left, ay + ah - h]),
            ("right-top", [right, ay]), ("right-middle", [right, ay + (ah - h) / 2.]), ("right-bottom", [right, ay + ah - h]),
            ("top", [ax + (aw - w) / 2., top]), ("bottom-left", [ax, bottom]), ("bottom-right", [ax + aw - w, bottom]),
        ];
        self.main = keys[0].clone();
        for (key, (role, [x, y])) in keys[1..].iter().zip(places) {
            self.slots.insert(role, (key.clone(), [x, y, w, h]));
        }
        for window in &mut layout.windows {
            window.shown = true;
            window.graph_floating = false;
            match self.slots.values().find(|(key, _)| *key == window.key) {
                Some((_, rect)) => { window.stashed = true; window.rect = *rect; }
                None => window.stashed = false,
            }
        }
        layout.enabled = true;
        layout.physics = true;
        layout.physics_anchor = Some(self.slots["left-top"].0.clone());
        layout.expanded = None;
        layout.focused = self.main.clone();
        layout.tiles = layout.normalized_tiles();
        Ok(layout)
    }

    fn fixture_applied(&self, ui: &Desktop, tab: u64) -> bool {
        let layout = &ui.state.layout.tabs[&tab];
        layout.enabled && layout.physics
            && layout.physics_anchor.as_ref() == Some(&self.slots["left-top"].0)
            && layout.window(&self.main).is_some_and(|w| w.in_main())
            && self.slots.values().all(|(key, rect)| layout.window(key).is_some_and(|w| {
                w.shown && w.stashed && !w.graph_floating && w.rect == *rect
            }) && ui.pane_rects.get(key) == Some(rect))
    }

    fn camera_still(&self, ui: &Desktop) -> bool {
        ui.fit_motion.is_none() && ui.glide.is_none() && ui.geometry.is_none()
            && ui.pending_drop.is_none() && ui.drop_motion.is_none() && !ui.workspace_edit_pending()
    }

    /// Screen point of a sheet point, checked against the app's own inverse.
    fn screen(ui: &Desktop, win: &Window, area: Rect, p: [f32; 2]) -> Result<Point<Pixels>> {
        let (scale, x, y) = ui.sheet_projection(win, area);
        let s = point(px(x + (p[0] - area[0]) * scale), px(ui.tab_bar_height() + y + (p[1] - area[1]) * scale));
        let back = ui.canvas_point(s, win).ok_or_else(|| anyhow::anyhow!("{p:?} is off the canvas at {s:?}"))?;
        anyhow::ensure!((back[0] - p[0]).abs() < 1.5 && (back[1] - p[1]).abs() < 1.5,
            "Projection mismatch: {p:?} -> {s:?} -> {back:?}");
        let view = win.viewport_size();
        anyhow::ensure!(s.x > px(0.) && s.x < view.width && s.y > px(ui.tab_bar_height()) && s.y < view.height,
            "{p:?} is not on screen when zoomed out: {s:?} in {view:?}");
        Ok(s)
    }

    /// Press the header and drag it to `target`; release now unless `hold`.
    #[allow(clippy::too_many_arguments)]
    fn begin(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>, area: Rect,
        key: String, rect: Rect, target: [f32; 2], hold: bool) -> Result<()> {
        let (scale, ..) = ui.sheet_projection(win, area);
        let main = ui.fit_projection(win, area, crate::framing::FrameMode::Main).0;
        anyhow::ensure!(scale < 0.95 * main, "Fit to All Panes did not zoom out: {scale} vs Main {main}");
        let from = Self::screen(ui, win, area, [rect[0] + rect[2] / 2., rect[1] + HEADER])?;
        let to = Self::screen(ui, win, area, [target[0] + rect[2] / 2., target[1] + HEADER])?;
        anyhow::ensure!(ui.pane_at(from, win, cx).as_ref() == Some(&key), "{key}'s header is not painted at {from:?}");
        anyhow::ensure!(ui.pane_at(to, win, cx).is_none(), "The target spot is not free at {to:?}");
        println!("Dragging stashed {key} from {:?} to {target:?} at scale {scale:.3}.", &rect[..2]);
        self.case = Some(Case { key, target, to, revision: ui.state.revision, focus: None, anchor: None, concurrent: None, settled: None });
        if hold {
            let key = self.case.as_ref().unwrap().key.clone();
            ui.start_geometry(crate::pane_drag::Handle::Position(key), from, scale, win);
            ui.drag_geometry(to, false, win)?;
        } else {
            mouse_gesture(from, to, 1, false, win, cx);
        }
        Ok(())
    }

    /// Case 5: post one batch of native events: a press, `LONG_DRAG_SAMPLES`
    /// drags that sway sideways by half the pane, and a release with
    /// `clickCount` 0 at the target.
    #[allow(clippy::too_many_arguments)]
    fn begin_native(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>, area: Rect,
        key: String, rect: Rect, target: [f32; 2]) -> Result<()> {
        let point_at = |t: f32| {
            let sway = (t * std::f32::consts::PI * 3.).sin() * rect[2] * 0.4;
            [rect[0] + (target[0] - rect[0]) * t - sway.abs() + rect[2] / 2., rect[1] + (target[1] - rect[1]) * t + HEADER]
        };
        let path = (0..=LONG_DRAG_SAMPLES)
            .map(|i| Self::screen(ui, win, area, point_at(i as f32 / LONG_DRAG_SAMPLES as f32)))
            .collect::<Result<Vec<_>>>()?;
        let (from, to) = (path[0], *path.last().unwrap());
        anyhow::ensure!(ui.pane_at(from, win, cx).as_ref() == Some(&key), "{key}'s header is not painted at {from:?}");
        anyhow::ensure!(ui.pane_at(to, win, cx).is_none(), "The target spot is not free at {to:?}");
        println!("Long native drag of {key} from {:?} to {target:?}: {} samples, release clickCount 0.", &rect[..2], path.len() - 1);
        self.case = Some(Case { key, target, to, revision: ui.state.revision, focus: None, anchor: None, concurrent: None, settled: None });
        win.defer(cx, move |w, c| {
            w.refresh();
            w.draw(c).clear(c);
            post_mac_mouse(w, Event::LeftMouseDown, from, 1, false, false);
            for &p in &path[1..] {
                post_mac_mouse(w, Event::LeftMouseDragged, p, 1, false, false);
            }
            post_mac_mouse(w, Event::LeftMouseUp, to, 0, false, false);
        });
        Ok(())
    }

    fn describe(&self, ui: &Desktop, tab: u64) -> String {
        let layout = ui.state.layout.tabs.get(&tab);
        format!("revision {}, focused {:?}, drag {:?}, pending drop {}, drop motion {}, edits pending {}, fit motion {}, glide {}, case {:?}",
            ui.state.revision, layout.map(|l| &l.focused),
            ui.geometry.as_ref().map(|drag| drag.has_moved()), ui.pending_drop.is_some(), ui.drop_motion.is_some(),
            ui.workspace_edit_pending(), ui.fit_motion.is_some(), ui.glide.is_some(),
            self.case.as_ref().map(|case| (&case.key, case.revision, &case.focus,
                layout.and_then(|l| l.window(&case.key)).map(|w| w.rect))))
    }

    /// The drop committed, settled and held its place on the server and on screen.
    fn judge(&mut self, ui: &Desktop, win: &Window, cx: &App, tab: u64, area: Rect) -> Result<bool> {
        let case = self.case.as_mut().unwrap();
        if ui.geometry.is_some() || ui.pending_drop.is_some() || ui.drop_motion.is_some()
            || ui.workspace_edit_pending() || ui.state.revision <= case.revision {
            case.settled = None;
            return Ok(false);
        }
        let layout = &ui.state.layout.tabs[&tab];
        let window = layout.window(&case.key).ok_or_else(|| anyhow::anyhow!("{} left the tab", case.key))?;
        let rect = window.rect;
        let want = case.concurrent.unwrap_or(case.target);
        let off = ((rect[0] - want[0]).abs()).max((rect[1] - want[1]).abs());
        anyhow::ensure!(window.shown && window.stashed && !window.graph_floating,
            "{} is no longer a shown stashed pane: {window:?}", case.key);
        if case.concurrent.is_some() {
            anyhow::ensure!(off <= TOLERANCE, "The drop overwrote the server's move of {}: server rect {rect:?}, server move {want:?}, drop {:?}",
                case.key, case.target);
            anyhow::ensure!(ui.pane_at(case.to, win, cx).as_ref() != Some(&case.key),
                "{} still shows at the rejected drop point {:?}", case.key, case.to);
        } else {
            anyhow::ensure!(off <= TOLERANCE, "{} snapped back: server rect {rect:?}, target {:?}", case.key, case.target);
        }
        if let Some(anchor) = &case.anchor {
            anyhow::ensure!(layout.physics_anchor.as_ref() == Some(anchor),
                "Physics anchor is {:?}, expected {anchor}", layout.physics_anchor);
        }
        anyhow::ensure!(ui.pane_rects.get(&case.key) == Some(&rect),
            "Screen and server disagree for {}: drawn {:?}, server {rect:?}", case.key, ui.pane_rects.get(&case.key));
        anyhow::ensure!(layout.window(&self.main).is_some_and(|w| w.in_main()), "Main View lost {}", self.main);
        if let Some(focus) = &case.focus {
            anyhow::ensure!(layout.focused == *focus, "The drop overwrote the focus change: focused {}", layout.focused);
        }
        let header = Self::screen(ui, win, area, [rect[0] + rect[2] / 2., rect[1] + HEADER])?;
        anyhow::ensure!(ui.pane_at(header, win, cx).as_ref() == Some(&case.key),
            "{} is not painted at its server place {header:?}: {:?}", case.key, ui.pane_at(header, win, cx));
        match case.settled {
            Some((since, held)) => {
                anyhow::ensure!(held == rect, "{} moved after settling: {held:?} -> {rect:?}", case.key);
                Ok(since.elapsed() >= HOLD)
            }
            None => {
                case.settled = Some((Instant::now(), rect));
                Ok(false)
            }
        }
    }
}
