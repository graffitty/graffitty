//! Hand gestures across Multi-Monitor windows.
//!
//! - A left V picks a window from equal bands of the camera preview:
//!   Monitor 1 on the left. [`Desktop::hand_monitor`].
//! - A carried pane follows the hand over touching edges of the arrangement
//!   (`monitor_grid::advance`). Over another window it previews the same drop
//!   as a mouse drag there; opening the hand drops it there, and that window
//!   takes keyboard focus and selects the pane. [`Desktop::hand_cross`],
//!   [`Desktop::hand_cross_release`].
//! - Carried back, the pane continues from where the hand re-entered.
//! - The carry follows its windows, not their places in the group. When the
//!   window under it closes, the group stops or the tab changes, it puts the
//!   pane back.
//!
//! The source window keeps focus while the pane is over another window:
//! its blur ends drags, and the hand panel sends `Commit` to a window that
//! loses focus. Focus moves with the drop.
use super::*;
use graffitty_workspace_core::monitor_grid;
use crate::pane_drag::window_drop;

/// Per-window state of hand gestures across the monitor group.
#[derive(Default)]
pub(crate) struct Monitors {
    /// The window the V last selected, so holding it still focuses once.
    selected: Option<usize>,
    carry: Option<Carry>,
}

/// A hand carry of this window's pane through the arrangement.
struct Carry<H = AnyWindowHandle> {
    key: String,
    /// The tab the pane was picked up in.
    tab: Option<u64>,
    /// The window the hand is over (this one, until it crosses).
    over: H,
    /// The hand in that window's canvas, 0..1 on both axes.
    fraction: [f32; 2],
    /// Another window shows the drop preview.
    crossed: bool,
}

/// Where one carry step left the pane ([`Desktop::hand_cross`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cross {
    /// The move stays in this window: the caller moves the pane here.
    Here,
    /// The hand came back over this window at this window point: the pane
    /// continues from there.
    Back(Point<Pixels>),
    /// Another window shows the drop: the pane stays put here.
    Over,
    /// The carry lost its window, group or tab and put the pane back.
    Ended,
}

/// The group index of the window `carry` is over, while the carry still
/// belongs to `key` in `tab`. `None` ends it: the pane, the tab or that
/// window changed. Indexes shift when windows leave; handles do not.
fn carry_window<H: Copy + PartialEq>(carry: &Carry<H>, key: &str, tab: Option<u64>, handles: &[H]) -> Option<usize> {
    if carry.key != key || carry.tab != tab {
        return None;
    }
    handles.iter().position(|&handle| handle == carry.over)
}

/// Where the pane continues in this window's `canvas` after a step to
/// `next`: only when the step brought a crossed carry home to `origin`.
fn returned(crossed: bool, next: usize, origin: usize, canvas: [f32; 4], fraction: [f32; 2]) -> Option<[f32; 2]> {
    (crossed && next == origin).then(|| point_in(canvas, fraction))
}

/// Where a window's canvas is on the desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    /// The window's corner on the desktop, in points.
    desktop: [f32; 2],
    /// Window pixels per point.
    units: f32,
    /// The canvas inside the window (below the tab bar, inside the docks):
    /// x, y, width, height in window pixels.
    canvas: [f32; 4],
}

/// The hand's move in the fraction of the window it is over. Distance
/// counts in heights of the source canvas, so the hand travels
/// the same way over windows of any size.
fn hand_step(delta: [f32; 2], source_height: f32, receiver: [f32; 2]) -> [f32; 2] {
    let [width, height] = receiver;
    if !(source_height > 0. && width > 0. && height > 0.) || !delta.iter().all(|d| d.is_finite()) {
        return [0., 0.];
    }
    [delta[0] / source_height * height / width, delta[1] / source_height]
}

/// `point` (window pixels) as a fraction of `canvas`, clamped to it.
fn fraction_at(canvas: [f32; 4], point: [f32; 2]) -> [f32; 2] {
    let at = |axis: usize| {
        let size = canvas[2 + axis];
        if size > 0. { ((point[axis] - canvas[axis]) / size).clamp(0., 1.) } else { 0.5 }
    };
    [at(0), at(1)]
}

/// The window pixel at `fraction` of `canvas`, a pixel inside its far edge.
fn point_in(canvas: [f32; 4], fraction: [f32; 2]) -> [f32; 2] {
    let at = |axis: usize| {
        let size = canvas[2 + axis];
        canvas[axis] + (fraction[axis] * size).clamp(0., (size - 1.).max(0.))
    };
    [at(0), at(1)]
}

/// A pixel of window `from` in window `to`'s coordinates, through the
/// desktop (as `window_drop` maps a pointer).
fn relocate(local: [f32; 2], from: Place, to: Place) -> [f32; 2] {
    let desktop = [0, 1].map(|axis| from.desktop[axis] + local[axis] / from.units);
    [0, 1].map(|axis| (desktop[axis] - to.desktop[axis]) * to.units)
}

/// The V focuses `index` once, and again after focus went elsewhere.
fn wants_focus(selected: Option<usize>, index: usize, focused: bool) -> bool {
    selected != Some(index) || !focused
}

impl Desktop {
    /// The left V at `position` (normalized mirrored preview, as
    /// `Action::Monitor`) focuses the window of its band. Only `x` counts.
    pub(crate) fn hand_monitor(&mut self, position: [f32; 2], window: &mut Window, cx: &mut Context<Self>) {
        // A drag ends when its window loses focus; a carry moves it on drop.
        if self.hand_monitors.carry.is_some() || self.geometry.is_some() {
            return;
        }
        let Some(member) = self.monitor.clone() else { return };
        let handles = member.handles();
        if handles.len() < 2 {
            return;
        }
        let Some(index) = monitor_grid::monitor_at(handles.len(), position[0]) else { return };
        let target = handles[index];
        let focused = cx.active_window() == Some(target.into());
        if !wants_focus(self.hand_monitors.selected, index, focused) {
            return;
        }
        self.hand_monitors.selected = Some(index);
        if AnyWindowHandle::from(target) == window.window_handle() {
            window.activate_window();
        } else {
            cx.defer(move |cx| {
                let _ = target.update(cx, |_, w, _| w.activate_window());
            });
        }
    }

    /// The carried pane moved by `delta` window pixels: [`Cross::Over`]
    /// while the hand is over another window of the group, which then shows
    /// the drop. Outside Multi-Monitor, or with no pane carried, the move
    /// stays here.
    pub(crate) fn hand_cross(&mut self, delta: [f32; 2], window: &mut Window, cx: &mut Context<Self>) -> Cross {
        let key = self.geometry.as_ref().and_then(|drag| drag.moving_pane()).map(pane_id::address);
        let member = self.monitor.clone().filter(|member| member.count() > 1);
        let (Some(key), Some(member)) = (key, member) else {
            return self.end_hand_crossing(cx);
        };
        let typed = member.handles();
        let handles: Vec<AnyWindowHandle> = typed.iter().map(|&handle| handle.into()).collect();
        let own = window.window_handle();
        let Some(origin) = handles.iter().position(|&handle| handle == own) else {
            return self.end_hand_crossing(cx);
        };
        let cells = member.hand_cells(self.state.subtabs.as_ref().map_or(&[][..], |s| s.positions.as_slice()));
        let places = self.hand_places(&typed, window, cx);
        let Some(places) = places.filter(|places| places.len() == cells.len()) else {
            return self.end_hand_crossing(cx);
        };
        let tab = self.tab;
        let (mut carry, at) = match self.hand_monitors.carry.take() {
            Some(carry) => match carry_window(&carry, &key, tab, &handles) {
                Some(at) => (carry, at),
                None => {
                    self.hand_monitors.carry = Some(carry);
                    return self.end_hand_crossing(cx);
                }
            },
            None => {
                let start = self.hand_pane_point(&key, window).map_or([0.5, 0.5], |p| fraction_at(places[origin].canvas, p));
                (Carry { key, tab, over: own, fraction: start, crossed: false }, origin)
            }
        };
        let here = places[at].canvas;
        let step = hand_step(delta, places[origin].canvas[3], [here[2], here[3]]);
        let (next, fraction) = monitor_grid::advance(&cells, at, carry.fraction, step);
        let back = returned(carry.crossed, next, origin, places[origin].canvas, fraction);
        carry.over = handles[next];
        carry.fraction = fraction;
        if next == origin {
            // Carried back: this window's own drop preview takes over again,
            // from where the hand entered rather than where the pane left.
            carry.crossed = false;
            self.hand_monitors.carry = Some(carry);
            return match back {
                Some([x, y]) => {
                    window_drop::clear(cx);
                    Cross::Back(point(px(x), px(y)))
                }
                None => Cross::Here,
            };
        }
        let local = relocate(point_in(places[next].canvas, fraction), places[next], places[origin]);
        self.cross_window_motion(point(px(local[0]), px(local[1])), true, window, cx);
        // As a mouse drag over another window: no drop preview here.
        if let Some(drag) = &mut self.geometry {
            drag.target = None;
            drag.rearranged.clear();
            drag.incoming.clear();
        }
        tab_preview::hide(cx);
        carry.crossed = true;
        self.hand_monitors.carry = Some(carry);
        cx.notify();
        Cross::Over
    }

    /// The hand let go of the carried pane: `drop` for an open hand, else a
    /// lost hand or a stopped camera. Over another window a drop moves the
    /// pane there (that window takes focus and selects it); anything else
    /// puts it back. True when this handled the end; false leaves it to the
    /// local carry (the hand is over this window, or nothing crossed).
    pub(crate) fn hand_cross_release(&mut self, drop: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(carry) = self.hand_monitors.carry.take() else { return false };
        if !carry.crossed {
            return false;
        }
        let mut handled = false;
        let key = self.geometry.as_ref().and_then(|drag| drag.moving_pane()).map(pane_id::address);
        if drop && let (Some(member), Some(key)) = (self.monitor.clone(), key) {
            let typed = member.handles();
            let handles: Vec<AnyWindowHandle> = typed.iter().map(|&handle| handle.into()).collect();
            let own = window.window_handle();
            let ends = carry_window(&carry, &key, self.tab, &handles).zip(handles.iter().position(|&handle| handle == own));
            let places = self.hand_places(&typed, window, cx);
            if let Some((to, from)) = ends.and_then(|(to, from)| Some((*places.as_ref()?.get(to)?, *places.as_ref()?.get(from)?))) {
                let local = relocate(point_in(to.canvas, carry.fraction), to, from);
                handled = self.cross_window_drop(point(px(local[0]), px(local[1])), true, window, cx);
            }
        }
        if !handled {
            window_drop::clear(cx);
            let result = self.escape_geometry();
            self.result(result, cx);
        }
        tab_preview::hide(cx);
        cx.notify();
        true
    }

    /// Forget a carry, removing its preview from another window. A carry
    /// over another window puts the pane back ([`Cross::Ended`]); one still
    /// here leaves the move to this window ([`Cross::Here`]).
    fn end_hand_crossing(&mut self, cx: &mut Context<Self>) -> Cross {
        if !self.hand_monitors.carry.take().is_some_and(|carry| carry.crossed) {
            return Cross::Here;
        }
        window_drop::clear(cx);
        tab_preview::hide(cx);
        let result = self.escape_geometry();
        self.result(result, cx);
        cx.notify();
        Cross::Ended
    }

    /// Each group window's canvas on the desktop, in group order.
    fn hand_places(&self, handles: &[WindowHandle<Desktop>], window: &Window, cx: &mut App) -> Option<Vec<Place>> {
        let own = window.window_handle();
        handles
            .iter()
            .map(|&handle| {
                if AnyWindowHandle::from(handle) == own {
                    Some(self.hand_place(window, cx))
                } else {
                    handle.update(cx, |ui, w, cx| ui.hand_place(w, cx)).ok()
                }
            })
            .collect()
    }

    fn hand_place(&self, window: &Window, cx: &App) -> Place {
        let bounds = placement::desktop_window_bounds(window, cx);
        let view = window.viewport_size();
        let (width, height) = (f32::from(view.width), f32::from(view.height));
        let bar = self.tab_bar_height();
        let [left, right, top, bottom] = self.docks.insets(width, height - bar);
        Place {
            desktop: [f32::from(bounds.origin.x), f32::from(bounds.origin.y)],
            units: window.logical_units_per_point(),
            canvas: [left, bar + top, width - left - right, height - bar - top - bottom],
        }
    }

    /// The carried pane's centre in window pixels, as the canvas shows it.
    fn hand_pane_point(&self, key: &str, window: &Window) -> Option<[f32; 2]> {
        let area = self.state.tabs.get(&self.tab?)?.area;
        let rect = self.pane_rects.get(key)?;
        let (scale, x, y) = self.sheet_projection(window, area);
        Some([
            x + (rect[0] + rect[2] / 2. - area[0]) * scale,
            self.tab_bar_height() + y + (rect[1] + rect[3] / 2. - area[1]) * scale,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::{Carry, Place, carry_window, fraction_at, hand_step, point_in, relocate, returned, wants_focus};

    fn carry(over: u32) -> Carry<u32> {
        Carry { key: "t3".into(), tab: Some(1), over, fraction: [0.5, 0.5], crossed: true }
    }

    #[test]
    fn a_carry_follows_its_window_when_others_leave_the_group() {
        // Over Monitor 3; Monitor 2 closes and the window becomes index 1.
        assert_eq!(carry_window(&carry(30), "t3", Some(1), &[10, 20, 30]), Some(2));
        assert_eq!(carry_window(&carry(30), "t3", Some(1), &[10, 30]), Some(1));
    }

    #[test]
    fn a_carry_ends_when_its_window_pane_or_tab_changes() {
        // The window under the pane closed.
        assert_eq!(carry_window(&carry(30), "t3", Some(1), &[10, 20]), None);
        // The source switched tabs, or now carries another pane.
        assert_eq!(carry_window(&carry(30), "t3", Some(2), &[10, 20, 30]), None);
        assert_eq!(carry_window(&carry(30), "t4", Some(1), &[10, 20, 30]), None);
    }

    #[test]
    fn carried_back_the_pane_continues_where_the_hand_entered() {
        let canvas = [0., 40., 800., 600.];
        // Back over the left edge from Monitor 2, near the top.
        assert_eq!(returned(true, 0, 0, canvas, [1., 0.25]), Some([799., 190.]));
        // Still over the other window, or never crossed: nothing to resume.
        assert_eq!(returned(true, 1, 0, canvas, [0., 0.25]), None);
        assert_eq!(returned(false, 0, 0, canvas, [1., 0.25]), None);
    }

    #[test]
    fn the_hand_moves_in_source_heights_over_any_window() {
        // 100 px on an 800 px tall source canvas is 1/8 of any window's height;
        // sideways it covers the same distance on a wider window.
        assert_eq!(hand_step([100., 100.], 800., [1600., 800.]), [0.0625, 0.125]);
        assert_eq!(hand_step([100., 0.], 800., [800., 400.]), [0.0625, 0.]);
        // A window without a canvas, or a broken sample, moves nothing.
        assert_eq!(hand_step([100., 0.], 0., [800., 400.]), [0., 0.]);
        assert_eq!(hand_step([100., 0.], 800., [0., 400.]), [0., 0.]);
        assert_eq!(hand_step([f32::NAN, 0.], 800., [800., 400.]), [0., 0.]);
    }

    #[test]
    fn a_fraction_maps_inside_the_canvas_and_back() {
        let canvas = [10., 40., 200., 100.];
        assert_eq!(fraction_at(canvas, [110., 90.]), [0.5, 0.5]);
        assert_eq!(fraction_at(canvas, [-50., 500.]), [0., 1.]);
        assert_eq!(point_in(canvas, [0.5, 0.5]), [110., 90.]);
        // The far edge stays a pixel inside, where the window still takes a drop.
        assert_eq!(point_in(canvas, [1., 1.]), [209., 139.]);
        assert_eq!(point_in(canvas, [0., 0.]), [10., 40.]);
    }

    #[test]
    fn a_point_on_another_window_is_found_through_the_desktop() {
        let source = Place { desktop: [0., 0.], units: 1., canvas: [0., 0., 100., 100.] };
        // A window on a display to the right, drawn at two pixels per point.
        let receiver = Place { desktop: [1440., 100.], units: 2., canvas: [0., 0., 100., 100.] };
        assert_eq!(relocate([200., 100.], receiver, source), [1540., 150.]);
        assert_eq!(relocate([1540., 150.], source, receiver), [200., 100.]);
    }

    #[test]
    fn holding_the_v_focuses_its_window_once() {
        assert!(wants_focus(None, 1, true));
        assert!(wants_focus(Some(0), 1, false));
        assert!(!wants_focus(Some(1), 1, true));
        // Focus went elsewhere (a click): the V takes it back.
        assert!(wants_focus(Some(1), 1, false));
    }
}
