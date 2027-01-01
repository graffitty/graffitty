//! Hand gestures on the selected pane: carry it (`Move`, `Drop`, `Commit`),
//! and resize it (`ResizeBegin`, `Resize`).
//!
//! - A carry is a header drag with a virtual pointer at the pane's centre.
//!   It shows the same tile and Main View drop previews as a mouse drag.
//! - The red bin sits in the bottom-right corner of the visible workspace.
//!   An open palm over it closes the pane without asking. `Commit` (a lost
//!   hand) never closes it.
//! - A resize scales the pane about its centre and commits once the hand
//!   lets go or starts carrying.
use super::*;
use std::f32::consts::PI;
use graffitty_hand_tracking::Action;
use graffitty_workspace_core::tiling::{TabLayout, clamp_window_position};
use std::time::Instant;

/// Window pixels a pane moves per visible workspace height the hand moves,
/// per camera frame height ("fh").
const MOVE_GAIN: f32 = 2.;
/// The largest resize step, ln(scale), either way.
const RESIZE_LIMIT: f32 = 3.;
const MIN_SIZE: [f32; 2] = [320., 200.];
const MAX_SIZE: [f32; 2] = [10000., 10000.];
/// The bin's centre, inset from the visible workspace's bottom-right corner
/// so the grown bin stays on screen.
const BIN_INSET: f32 = 84.;
/// Window distance from the bin's centre at which a dropped pane closes.
const BIN_REACH: f32 = 150.;
const BIN_HOT_SCALE: f32 = 1.7;
/// Half the bin element's side: the hot glow at its overshoot fits.
const BIN_HALF: f32 = 100.;

#[derive(Default)]
pub(crate) struct Carry {
    edit: Option<Edit>,
    bin: Bin,
}

enum Edit {
    /// A header drag of `key` follows `pointer`, in window pixels.
    /// `crossed`: the pane is in another monitor window (`hand_cross`).
    Move { key: String, pointer: Point<Pixels>, crossed: bool },
    /// `base` is the pane's rect at the first resize; `rect` the preview.
    Resize { key: String, tab: u64, base: Option<[f32; 4]>, rect: Option<[f32; 4]> },
}

impl Desktop {
    pub(crate) fn hand_carry(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Move(delta) => self.hand_move(delta, window, cx),
            Action::Drop => self.hand_release(true, window, cx),
            Action::Commit => self.hand_release(false, window, cx),
            Action::ResizeBegin => {
                self.finish_hand_edit(window, cx);
                if let Some((key, tab)) = self.hand_target() {
                    self.hand_carry.edit = Some(Edit::Resize { key, tab, base: None, rect: None });
                }
            }
            Action::Resize(amount) => self.hand_resize(amount, window, cx),
            _ => {}
        }
    }

    /// The red bin while a hand carries a pane, and as it animates away.
    pub(crate) fn hand_bin(&self, window: &Window) -> Option<AnyElement> {
        let now = Instant::now();
        let (scale, alpha, tilt) = self.hand_carry.bin.sample(now)?;
        if self.hand_carry.bin.animating(now) {
            window.request_animation_frame();
        }
        let [x, y] = bin_centre(self.hand_visible(window));
        let hot = self.hand_carry.bin.hot;
        Some(
            canvas(|_, _, _| (), move |bounds, _, win, _| {
                paint_bin(win, bounds.origin + point(px(BIN_HALF), px(BIN_HALF)), scale, alpha, tilt, hot);
            })
            .absolute()
            .left(px(x - BIN_HALF))
            .top(px(y - BIN_HALF))
            .w(px(2. * BIN_HALF))
            .h(px(2. * BIN_HALF))
            .into_any_element(),
        )
    }

    /// The selected pane and its tab.
    fn hand_target(&self) -> Option<(String, u64)> {
        let tab = self.tab?;
        let key = pane_id::address(self.pane?);
        self.pane_rects.contains_key(&key).then_some((key, tab))
    }

    /// The visible workspace in window pixels: `[left, top, right, bottom]`
    /// between the docks, below the tab bar, above the key strip.
    fn hand_visible(&self, window: &Window) -> [f32; 4] {
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        let [left, right, top, bottom] = self.docks.insets(w, h - self.chrome_height());
        [left, self.tab_bar_height() + top, w - right, h - bottom - self.key_strip_reserve()]
    }

    /// `canvas` (laid-out canvas units) in window pixels: `canvas_point`'s inverse.
    fn hand_window_point(&self, canvas: [f32; 2], window: &Window) -> Option<Point<Pixels>> {
        let area = self.tab_area(self.tab?)?;
        let (scale, x, y) = self.sheet_projection(window, area);
        let sheet = point(
            px(x + (canvas[0] - area[0]) * scale),
            px(self.tab_bar_height() + y + (canvas[1] - area[1]) * scale),
        );
        Some(self.project_wall_bounds(Bounds::new(sheet, size(px(0.), px(0.)))).origin)
    }

    fn hand_move(&mut self, delta: [f32; 2], window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.hand_carry.edit, Some(Edit::Resize { .. })) {
            self.finish_hand_edit(window, cx);
        }
        // A carry started from the previous server layout would undo the resize.
        if self.pending_drop.is_some() { return; }
        if !matches!(self.hand_carry.edit, Some(Edit::Move { .. })) && !self.begin_hand_move(window) {
            return;
        }
        // A mouse release, blur or Escape ended the drag under the hand.
        if self.geometry.is_none() {
            return self.end_hand_carry(cx);
        }
        let visible = self.hand_visible(window);
        let step = move_pixels(delta, visible);
        let step = match self.hand_cross(step, window, cx) {
            crate::hand_monitor::Cross::Here => step,
            // Carried back from another window: continue where the hand entered.
            crate::hand_monitor::Cross::Back(at) => {
                if let Some(Edit::Move { pointer, .. }) = &mut self.hand_carry.edit {
                    *pointer = at;
                }
                [0., 0.]
            }
            crate::hand_monitor::Cross::Over => {
                if let Some(Edit::Move { crossed, .. }) = &mut self.hand_carry.edit {
                    *crossed = true;
                }
                self.hand_carry.bin.vanish(Instant::now());
                cx.notify();
                return;
            }
            // The window under the pane, the group or the tab went away: put back.
            crate::hand_monitor::Cross::Ended => return self.end_hand_carry(cx),
        };
        let Some(Edit::Move { pointer, crossed, .. }) = &mut self.hand_carry.edit else { return };
        *crossed = false;
        *pointer = clamp_pointer(*pointer + point(px(step[0]), px(step[1])), visible);
        let at = *pointer;
        let result = self.drag_geometry(at, false, window);
        self.result(result, cx);
        let now = Instant::now();
        let bin = &mut self.hand_carry.bin;
        bin.appear(now);
        bin.track(near_bin(at, bin_centre(visible)), now);
        if bin.hot
            && let Some(drag) = self.geometry.as_mut()
        {
            drag.target = None;
            drag.rearranged.clear();
            drag.incoming.clear();
        }
        Self::request_redraw(window);
        cx.notify();
    }

    /// Picks up the selected pane: a header drag pressed at its centre.
    fn begin_hand_move(&mut self, window: &Window) -> bool {
        if self.geometry.is_some() {
            return false;
        }
        let Some((key, tab)) = self.hand_target() else { return false };
        let Some([x, y, w, h]) = self.shown_pane_rect(&key) else { return false };
        let Some(area) = self.tab_area(tab) else { return false };
        let Some(origin) = self.hand_window_point([x + w * 0.5, y + h * 0.5], window) else { return false };
        let (scale, _, _) = self.sheet_projection(window, area);
        let origin = clamp_pointer(origin, self.hand_visible(window));
        self.start_geometry(pane_drag::Handle::Position(key.clone()), origin, scale, window);
        if self.geometry.is_none() {
            return false;
        }
        self.hand_carry.edit = Some(Edit::Move { key, pointer: origin, crossed: false });
        true
    }

    /// `drop`: an open palm, which closes a pane over the hot bin.
    fn hand_release(&mut self, drop: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.hand_cross_release(drop, window, cx) {
            self.hand_carry.edit = None;
            self.hand_carry.bin.vanish(Instant::now());
            cx.notify();
            return;
        }
        let over_bin = drop && self.hand_carry.bin.hot;
        if over_bin && let Some(Edit::Move { key, crossed: false, .. }) = &self.hand_carry.edit {
            let id = pane_id::parse(key);
            self.hand_carry.edit = None;
            let result = self.escape_geometry();
            self.result(result, cx);
            if let Some(id) = id {
                let result = self.close_from_bin(id);
                self.result(result, cx);
            }
            self.hand_carry.bin.swallow(Instant::now());
            Self::request_redraw(window);
            cx.notify();
            return;
        }
        self.finish_hand_edit(window, cx);
    }

    /// Puts the carried pane down at its preview, or commits the resize:
    /// the hand let go, or switched between carrying and resizing.
    fn finish_hand_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.hand_carry.edit.take() {
            Some(Edit::Move { pointer, crossed: false, .. }) if self.geometry.is_some() => {
                let result = self.drag_geometry(pointer, true, window);
                self.result(result, cx);
            }
            Some(Edit::Resize { key, tab, rect: Some(rect), .. }) => {
                let result = self.commit_hand_resize(&key, tab, rect);
                self.result(result, cx);
            }
            _ => {}
        }
        self.hand_carry.bin.vanish(Instant::now());
        Self::request_redraw(window);
        cx.notify();
    }

    /// The drag under the hand ended elsewhere: forget it, keep its result.
    fn end_hand_carry(&mut self, cx: &mut Context<Self>) {
        self.hand_carry.edit = None;
        self.hand_carry.bin.vanish(Instant::now());
        cx.notify();
    }

    fn hand_resize(&mut self, amount: f32, window: &mut Window, cx: &mut Context<Self>) {
        if self.geometry.is_some() {
            return;
        }
        if !matches!(self.hand_carry.edit, Some(Edit::Resize { .. })) {
            self.finish_hand_edit(window, cx);
            let Some((key, tab)) = self.hand_target() else { return };
            self.hand_carry.edit = Some(Edit::Resize { key, tab, base: None, rect: None });
        }
        let Some(Edit::Resize { key, tab, base, rect }) = &mut self.hand_carry.edit else { return };
        if self.tab != Some(*tab) {
            self.hand_carry.edit = None;
            return;
        }
        let Some(&shown) = self.pane_rects.get(key.as_str()) else { return };
        let next = resized_rect(*base.get_or_insert(shown), amount);
        *rect = Some(next);
        let tab = *tab;
        let arranged = self.tab_area(tab).map(|area| (tab, area));
        self.keep_hand_resize(arranged);
        Self::request_redraw(window);
        cx.notify();
    }

    /// The window lost focus: put a carried pane down at its preview and
    /// commit a resize. A pane carried into
    /// another monitor window stays with `hand_monitor`.
    /// Call before `cancel_drag_on_blur`, which would roll the carry back.
    pub(crate) fn hand_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if blur_puts_down(self.hand_carry.edit.as_ref()) {
            self.finish_hand_edit(window, cx);
        }
    }

    /// Main View was just laid out (`arranged`: its tab and area): a hand
    /// resize keeps showing its preview instead of the server's rects.
    pub(crate) fn keep_hand_resize(&mut self, arranged: Option<(u64, [f32; 4])>) {
        let Some(Edit::Resize { key, tab, rect: Some(rect), .. }) = &self.hand_carry.edit else { return };
        let Some((_, area)) = arranged.filter(|(shown, _)| shown == tab) else { return };
        if let Some(rects) = self.state.layout.tabs.get(tab).and_then(|layout| resized_rects(layout, key, *rect, area)) {
            self.pane_rects = rects;
        }
    }

    /// Sends the resized pane's layout (a Main tile floats out)
    /// and the terminal's new pixel size.
    fn commit_hand_resize(&mut self, key: &str, tab: u64, rect: [f32; 4]) -> Result<()> {
        let Some(layout) = self.state.layout.tabs.get(&tab).and_then(|layout| resized_layout(layout, key, rect)) else {
            return Ok(());
        };
        // Keep the last displayed size until the server accepts the layout,
        // including through unrelated revisions, just like a pointer resize.
        let revision = self.state.revision;
        let ticket = self.connection.client.request_async(json!({"type":"workspace_edit","expected_revision":revision,
            "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
        self.pending_drop = Some(pane_drag::PendingDrop::new(tab, revision, ticket, self.state.layout.tabs[&tab].clone(), layout));
        self.requests.push((ticket, None));
        let _ = self.wake_sender.try_send(());
        let Some(id) = pane_id::parse(key).filter(|&id| id < pane_id::CHROMIUM_BASE) else { return Ok(()) };
        if !self.can_target_pane(id) || !self.subscribed.contains(&SessionId(id)) || !self.main_size.can_resize_pane(tab) {
            return Ok(());
        }
        let insets = self.metadata.get(&id).and_then(|m| m["content_insets"].as_array());
        let inset = |i: usize, default: f64| insets.and_then(|a| a.get(i)).and_then(Value::as_f64).unwrap_or(default) as f32;
        let [_, _, w, h] = clamp_window_position(rect);
        self.request(json!({
            "type": "resize_pixels",
            "session": id,
            "width": (w - inset(0, 12.) - inset(2, 12.)).max(1.),
            "height": (h - inset(1, 38.) - inset(3, 12.)).max(1.),
        }))
    }

    /// Closes `id` at once: dropping it in the bin is the confirmation.
    fn close_from_bin(&mut self, id: u64) -> Result<()> {
        let owner = self.metadata.get(&id).and_then(|meta| meta["owner"].as_u64());
        if id >= pane_id::CHROMIUM_BASE {
            let Some(owner) = owner else { return Ok(()) };
            self.request(json!({"type":"rpc","session":owner,"method":"chromium.close","params":{"chromium":pane_id::address(id)}}))
        } else {
            self.request(json!({"type":"close","session":id}))
        }
    }
}

/// A hand move of `delta` frame heights in window pixels.
fn move_pixels(delta: [f32; 2], [_, top, _, bottom]: [f32; 4]) -> [f32; 2] {
    let height = (bottom - top).max(0.) * MOVE_GAIN;
    let step = [delta[0] * height, delta[1] * height];
    if step.iter().all(|v| v.is_finite()) { step } else { [0.; 2] }
}

/// Keeps the virtual pointer over the visible workspace, so it never reaches
/// the tab strip (a mouse drop there makes a new tab).
fn clamp_pointer(at: Point<Pixels>, [left, top, right, bottom]: [f32; 4]) -> Point<Pixels> {
    let clamp = |v: f32, lo: f32, hi: f32| v.clamp(lo, (hi - 1.).max(lo));
    point(px(clamp(f32::from(at.x), left, right)), px(clamp(f32::from(at.y), top, bottom)))
}

fn bin_centre([left, top, right, bottom]: [f32; 4]) -> [f32; 2] {
    [(right - BIN_INSET).max(left), (bottom - BIN_INSET).max(top)]
}

fn near_bin(at: Point<Pixels>, [x, y]: [f32; 2]) -> bool {
    (f32::from(at.x) - x).hypot(f32::from(at.y) - y) <= BIN_REACH
}

/// `base` scaled about its centre by exp(`amount`), within the pane limits.
fn resized_rect([x, y, w, h]: [f32; 4], amount: f32) -> [f32; 4] {
    let factor = if amount.is_finite() { amount.clamp(-RESIZE_LIMIT, RESIZE_LIMIT).exp() } else { 1. };
    let size = [(w * factor).clamp(MIN_SIZE[0], MAX_SIZE[0]), (h * factor).clamp(MIN_SIZE[1], MAX_SIZE[1])];
    let centre = [x + w * 0.5, y + h * 0.5];
    clamp_window_position([centre[0] - size[0] * 0.5, centre[1] - size[1] * 0.5, size[0], size[1]])
}

/// Whether a focus loss puts the hand's edit down: any carry still in this
/// window, or a resize that changed the size. A crossed carry is not ours.
fn blur_puts_down(edit: Option<&Edit>) -> bool {
    match edit {
        Some(Edit::Move { crossed, .. }) => !crossed,
        Some(Edit::Resize { rect, .. }) => rect.is_some(),
        None => false,
    }
}

/// Main View's rects in `area` with `key` resized to `rect`.
fn resized_rects(layout: &TabLayout, key: &str, rect: [f32; 4], area: [f32; 4]) -> Option<BTreeMap<String, [f32; 4]>> {
    Some(resized_layout(layout, key, rect)?.arrange(area))
}

/// `layout` with `key` at `rect`. A Main View tile floats out first.
fn resized_layout(layout: &TabLayout, key: &str, rect: [f32; 4]) -> Option<TabLayout> {
    let mut layout = layout.clone();
    let tiled = layout.enabled;
    let window = layout.window_mut(key)?;
    if tiled && window.in_main() {
        window.graph_floating = true;
    }
    window.rect = clamp_window_position(rect);
    Some(layout)
}

/// The bin's scale and alpha easing towards a target (`HandTrash._animate`),
/// or its swallow: a knock and a shrink (`HandTrash.swallow`).
#[derive(Default)]
struct Bin {
    shown: bool,
    hot: bool,
    tween: Option<Tween>,
    swallowed: Option<(Instant, f32)>,
}

#[derive(Clone, Copy)]
struct Tween {
    from: [f32; 2],
    to: [f32; 2],
    since: Instant,
    secs: f32,
}

const KNOCK: f32 = 14. * PI / 180.;
/// Swallow: knock out, settle back, rest, shrink away (seconds).
const SWALLOW: [f32; 4] = [0.04, 0.06, 0.12, 0.18];

impl Tween {
    fn at(&self, now: Instant) -> ([f32; 2], bool) {
        let p = (now.saturating_duration_since(self.since).as_secs_f32() / self.secs).clamp(0., 1.);
        let e = ease_out_back(p);
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        ([lerp(self.from[0], self.to[0], e).max(0.), lerp(self.from[1], self.to[1], p)], p < 1.)
    }
}

impl Bin {
    fn current(&self, now: Instant) -> [f32; 2] {
        self.tween.map_or([0., 0.], |tween| tween.at(now).0)
    }

    fn animate(&mut self, now: Instant, to: [f32; 2], secs: f32) {
        let from = if self.swallowed.is_some() { [0., 0.] } else { self.current(now) };
        self.swallowed = None;
        self.tween = Some(Tween { from, to, since: now, secs });
    }

    fn appear(&mut self, now: Instant) {
        if self.shown {
            return;
        }
        self.shown = true;
        self.hot = false;
        self.animate(now, [1., 1.], 0.18);
    }

    fn track(&mut self, near: bool, now: Instant) {
        if !self.shown || near == self.hot {
            return;
        }
        self.hot = near;
        self.animate(now, [if near { BIN_HOT_SCALE } else { 1. }, 1.], 0.16);
    }

    fn vanish(&mut self, now: Instant) {
        if !self.shown {
            return;
        }
        self.shown = false;
        self.hot = false;
        self.animate(now, [0., 0.], 0.16);
    }

    fn swallow(&mut self, now: Instant) {
        let scale = self.current(now)[0];
        self.shown = false;
        self.hot = false;
        self.tween = None;
        self.swallowed = Some((now, scale));
    }

    /// Scale, alpha and knock angle now; `None` once hidden.
    fn sample(&self, now: Instant) -> Option<(f32, f32, f32)> {
        if let Some((since, scale)) = self.swallowed {
            let t = now.saturating_duration_since(since).as_secs_f32();
            let [out, back, rest, shrink] = SWALLOW;
            let tilt = if t < out {
                KNOCK * ease_out_quad(t / out)
            } else if t < out + back {
                KNOCK * (1. - ease_out_back((t - out) / back))
            } else {
                0.
            };
            let fade = ((t - out - back - rest) / shrink).clamp(0., 1.);
            if fade >= 1. {
                return None;
            }
            return Some(((scale * (1. - ease_in_back(fade))).max(0.), 1. - fade, tilt));
        }
        let tween = self.tween?;
        let ([scale, alpha], moving) = tween.at(now);
        (self.shown || moving).then_some((scale, alpha, 0.))
    }

    fn animating(&self, now: Instant) -> bool {
        self.swallowed.is_some() || self.tween.is_some_and(|tween| tween.at(now).1)
    }
}

const BACK: f32 = 1.70158;

fn ease_out_back(t: f32) -> f32 {
    let u = t - 1.;
    1. + (BACK + 1.) * u * u * u + BACK * u * u
}

fn ease_in_back(t: f32) -> f32 {
    (BACK + 1.) * t * t * t - BACK * t * t
}

fn ease_out_quad(t: f32) -> f32 {
    t * (2. - t)
}

/// `HandTrash._draw`, about `centre`, scaled by `scale` and knocked by
/// `tilt` about the bin's bottom-right foot.
fn paint_bin(win: &mut Window, centre: Point<Pixels>, scale: f32, alpha: f32, tilt: f32, hot: bool) {
    let colour = |r: f32, g: f32, b: f32, a: f32| Rgba { r, g, b, a: a * alpha };
    let red = colour(0.89, 0.22, 0.21, 1.);
    let dark = colour(0.35, 0.05, 0.05, 1.);
    let foot = [15., 30.];
    let (sin, cos) = tilt.sin_cos();
    let at = |[x, y]: [f32; 2], knocked: bool| {
        let [x, y] = if knocked {
            let (dx, dy) = (x - foot[0], y - foot[1]);
            [foot[0] + dx * cos - dy * sin, foot[1] + dx * sin + dy * cos]
        } else {
            [x, y]
        };
        centre + point(px(x * scale), px(y * scale))
    };
    let shape = |points: &[[f32; 2]], knocked: bool, mut path: PathBuilder| {
        for (i, &p) in points.iter().enumerate() {
            if i == 0 { path.move_to(at(p, knocked)) } else { path.line_to(at(p, knocked)) }
        }
        path.close();
        path.build().ok()
    };
    let stroke = || PathBuilder::stroke(px((2. * scale).max(0.5)));
    if hot {
        let glow: Vec<[f32; 2]> = (0..32)
            .map(|i| {
                let a = i as f32 / 32. * 2. * PI;
                [46. * a.cos(), 46. * a.sin()]
            })
            .collect();
        if let Some(path) = shape(&glow, false, PathBuilder::fill()) {
            win.paint_path(path, colour(0.89, 0.22, 0.21, 0.28));
        }
    }
    let body = [[-19., -16.], [19., -16.], [15., 30.], [-15., 30.]];
    let rect = |x: f32, y: f32, w: f32, h: f32| [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    for points in [body, rect(-25., -25., 50., 7.), rect(-8., -31., 16., 6.)] {
        if let Some(path) = shape(&points, true, PathBuilder::fill()) {
            win.paint_path(path, red);
        }
        if let Some(path) = shape(&points, true, stroke()) {
            win.paint_path(path, dark);
        }
    }
    for x in [-8., 0., 8.] {
        let mut path = stroke();
        path.move_to(at([x, -9.], true));
        path.line_to(at([x * 0.85, 24.], true));
        if let Ok(path) = path.build() {
            win.paint_path(path, dark);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;
    use super::*;
    use graffitty_workspace_core::tiling::Window as Pane;
    use std::time::Duration;

    const VISIBLE: [f32; 4] = [0., 40., 1200., 840.];

    fn pane(key: &str, rect: [f32; 4]) -> Pane {
        Pane { key: key.into(), shown: true, stashed: false, graph_floating: false, rect }
    }

    #[test]
    fn a_frame_height_moves_the_pane_twice_the_visible_height() {
        assert_eq!(move_pixels([0.5, -0.25], VISIBLE), [800., -400.]);
        assert_eq!(move_pixels([f32::NAN, 0.], VISIBLE), [0., 0.]);
    }

    #[test]
    fn the_pointer_stays_below_the_tab_strip_and_inside_the_docks() {
        let at = clamp_pointer(point(px(-50.), px(5.)), VISIBLE);
        assert_eq!((f32::from(at.x), f32::from(at.y)), (0., 40.));
        let at = clamp_pointer(point(px(5000.), px(5000.)), VISIBLE);
        assert_eq!((f32::from(at.x), f32::from(at.y)), (1199., 839.));
    }

    #[test]
    fn the_bin_takes_a_pane_within_its_reach_of_the_corner() {
        let bin = bin_centre(VISIBLE);
        assert_eq!(bin, [1116., 756.]);
        assert!(near_bin(point(px(1116.), px(756. - BIN_REACH)), bin));
        assert!(!near_bin(point(px(1116.), px(756. - BIN_REACH - 1.)), bin));
    }

    #[test]
    fn a_resize_scales_about_the_centre_within_the_pane_limits() {
        let base = [100., 100., 800., 400.];
        let [x, y, w, h] = resized_rect(base, 2f32.ln());
        assert!((w - 1600.).abs() < 0.01 && (h - 800.).abs() < 0.01);
        assert!((x + w * 0.5 - 500.).abs() < 0.01 && (y + h * 0.5 - 300.).abs() < 0.01);
        let [_, _, w, h] = resized_rect(base, -10.);
        assert_eq!([w, h], MIN_SIZE, "no smaller than 320 x 200");
        assert_eq!(resized_rect(base, f32::NAN), clamp_window_position(base));
    }

    #[test]
    fn resizing_a_main_tile_floats_it_and_keeps_floating_panes_floating() {
        let mut layout = TabLayout::default();
        layout.enabled = true;
        layout.windows = vec![pane("t1", [0., 0., 400., 300.]), pane("t2", [500., 0., 400., 300.])];
        let rect = [10., 20., 640., 400.];
        let resized = resized_layout(&layout, "t1", rect).unwrap();
        let t1 = resized.window("t1").unwrap();
        assert!(t1.graph_floating && !t1.in_main());
        assert_eq!(t1.rect, clamp_window_position(rect));
        assert!(resized.window("t2").unwrap().in_main(), "other tiles stay");
        layout.enabled = false;
        assert!(!resized_layout(&layout, "t1", rect).unwrap().window("t1").unwrap().graph_floating);
        assert!(resized_layout(&layout, "t9", rect).is_none());
    }

    #[test]
    fn a_blur_puts_down_local_carries_and_changed_resizes_only() {
        let carry = |crossed| Edit::Move { key: "t1".into(), pointer: point(px(0.), px(0.)), crossed };
        let resize = |rect| Edit::Resize { key: "t1".into(), tab: 1, base: None, rect };
        assert!(blur_puts_down(Some(&carry(false))));
        assert!(!blur_puts_down(Some(&carry(true))), "the receiving window owns a crossed carry");
        assert!(blur_puts_down(Some(&resize(Some([0., 0., 400., 300.])))));
        assert!(!blur_puts_down(Some(&resize(None))), "nothing to commit before the first step");
        assert!(!blur_puts_down(None));
    }

    #[test]
    fn a_layout_update_keeps_the_resize_preview() {
        let mut layout = TabLayout::default();
        layout.enabled = false;
        layout.windows = vec![pane("t1", [0., 0., 400., 300.]), pane("t2", [500., 0., 400., 300.])];
        let rect = [-100., -50., 600., 400.];
        let rects = resized_rects(&layout, "t1", rect, [0., 0., 1200., 800.]).unwrap();
        assert_eq!(rects["t1"], rect, "the preview, not the server's rect");
        assert_eq!(rects["t2"], [500., 0., 400., 300.]);
        assert!(resized_rects(&layout, "t9", rect, [0., 0., 1200., 800.]).is_none());
    }

    #[test]
    fn the_bin_grows_when_hot_and_hides_after_vanishing() {
        let start = Instant::now();
        let mut bin = Bin::default();
        assert!(bin.sample(start).is_none(), "hidden until a carry");
        bin.appear(start);
        let later = start + Duration::from_millis(400);
        assert_eq!(bin.sample(later), Some((1., 1., 0.)));
        bin.track(true, later);
        assert!(bin.hot);
        let (scale, ..) = bin.sample(later + Duration::from_millis(400)).unwrap();
        assert!((scale - BIN_HOT_SCALE).abs() < 1e-4);
        bin.vanish(later + Duration::from_millis(400));
        assert!(!bin.hot);
        assert!(bin.animating(later + Duration::from_millis(450)));
        assert!(bin.sample(later + Duration::from_millis(600)).is_none());
    }

    #[test]
    fn a_swallow_knocks_the_bin_then_shrinks_it_away() {
        let start = Instant::now();
        let mut bin = Bin::default();
        bin.appear(start);
        let at = start + Duration::from_millis(400);
        bin.swallow(at);
        let (_, _, tilt) = bin.sample(at + Duration::from_millis(40)).unwrap();
        assert!((tilt - KNOCK).abs() < 1e-3, "knocked out at 0.04 s");
        let (scale, alpha, tilt) = bin.sample(at + Duration::from_millis(150)).unwrap();
        assert_eq!((scale, alpha, tilt), (1., 1., 0.), "settled, resting");
        assert!(bin.sample(at + Duration::from_millis(410)).is_none(), "gone after 0.4 s");
        assert!(!bin.hot && !bin.shown);
    }
}
