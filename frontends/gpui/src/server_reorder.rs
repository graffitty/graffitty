//! Drag a saved-server card to reorder the Servers list, as Godot's
//! `ServerReorder.gd` does: the card lifts and follows the pointer while its
//! neighbours slide apart where it will land.
//!
//! This module holds the gesture's geometry; `servers.rs` draws it.
use std::time::Instant;

/// A mouse press becomes a drag past this distance.
pub const MOUSE_SLOP: f32 = 8.;
/// A finger lifts its card after this hold; moving past [`TOUCH_SLOP`]
/// first is a scroll (must not exceed `gpui-mobile`'s 10 pt gesture slop,
/// so a scroll cannot begin while a card is still armed).
pub const HOLD: std::time::Duration = std::time::Duration::from_millis(350);
pub const TOUCH_SLOP: f32 = 10.;
/// Distance from a scroll edge where a held card starts scrolling the list.
pub const EDGE: f32 = 64.;
pub const SCROLL_SPEED: f32 = 900.;
pub const LIFT_SCALE: f32 = 1.03;
pub const LIFT_TIME: f32 = 0.12;
pub const SETTLE_TIME: f32 = 0.18;
/// The card list's spacing.
pub const GAP: f32 = 10.;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Armed,
    Dragging,
    Settling { commit: bool },
}

pub struct Reorder {
    /// The entry being moved.
    pub index: usize,
    /// The finger holding it; None for the mouse.
    pub contact: Option<u64>,
    pub phase: Phase,
    pub origin: (f32, f32),
    pub pointer: (f32, f32),
    /// The pointer's offset inside the card when it lifted.
    pub grab: (f32, f32),
    /// The card's window position when it lifted.
    pub home: (f32, f32),
    pub size: (f32, f32),
    /// The other entries, in list order, and their heights.
    pub others: Vec<usize>,
    pub heights: Vec<f32>,
    /// Where the gap travels to, counted among `others`.
    pub slot: usize,
    pub from_slot: usize,
    /// The card list's top in the window when it is not scrolled.
    pub content: f32,
    pub scroll_carry: f32,
    /// When the current lift or settle tween started.
    pub started: Instant,
    /// The drawn position and scale a settle starts from.
    pub settle_from: ((f32, f32), f32),
}

impl Reorder {
    pub fn armed(index: usize, at: (f32, f32)) -> Self {
        Self {
            index,
            contact: None,
            phase: Phase::Armed,
            origin: at,
            pointer: at,
            grab: (0., 0.),
            home: (0., 0.),
            size: (0., 0.),
            others: Vec::new(),
            heights: Vec::new(),
            slot: 0,
            from_slot: 0,
            content: 0.,
            scroll_carry: 0.,
            started: Instant::now(),
            settle_from: ((0., 0.), 1.),
        }
    }

    /// Where the lifted card is drawn and its scale (about the grab point).
    pub fn drawn(&self, scroll: f32, now: Instant) -> ((f32, f32), f32) {
        let elapsed = now.duration_since(self.started).as_secs_f32();
        match self.phase {
            Phase::Settling { .. } => {
                let p = ease_out_cubic(elapsed / SETTLE_TIME);
                let ((x, y), scale) = self.settle_from;
                let target = self.landing(scroll);
                ((lerp(x, target.0, p), lerp(y, target.1, p)), lerp(scale, 1., p))
            }
            _ => {
                let x = self.pointer.0 - self.grab.0;
                let y = self.pointer.1 - self.grab.1;
                ((follow_x(self.home.0, x), y), 1. + (LIFT_SCALE - 1.) * ease_out_cubic(elapsed / LIFT_TIME))
            }
        }
    }

    /// The gap's window position.
    pub fn landing(&self, scroll: f32) -> (f32, f32) {
        let (_, gap) = tops(&self.heights, self.size.1, self.slot);
        (self.home.0, self.content + scroll + gap)
    }

    /// The slot under the lifted card's centre. Returns the neighbours'
    /// list tops before and after when it moved.
    pub fn retarget(&mut self, scroll: f32, saved_count: usize) -> Option<(Vec<f32>, Vec<f32>)> {
        let centre = self.pointer.1 - self.grab.1 + self.size.1 * 0.5 - self.content - scroll;
        let (laid, _) = tops(&self.heights, self.size.1, self.slot);
        // reload() appends the current unsaved connection after all saved cards.
        let slot = slot_at(centre, &laid, &self.heights).min(saved_count.saturating_sub(1));
        if slot == self.slot {
            return None;
        }
        self.slot = slot;
        Some((laid, tops(&self.heights, self.size.1, slot).0))
    }

    /// The list order the gesture would commit.
    pub fn order(&self) -> Vec<usize> {
        let mut order = self.others.clone();
        order.insert(self.slot.min(order.len()), self.index);
        order
    }
}

/// Neighbours' tops in the list, with the gap of `gap_height` at `slot`,
/// and the gap's own top.
pub fn tops(heights: &[f32], gap_height: f32, slot: usize) -> (Vec<f32>, f32) {
    let mut y = 0.;
    let mut gap = None;
    let mut out = Vec::with_capacity(heights.len());
    for (i, h) in heights.iter().enumerate() {
        if i == slot {
            gap = Some(y);
            y += gap_height + GAP;
        }
        out.push(y);
        y += h + GAP;
    }
    (out, gap.unwrap_or(y))
}

/// How many neighbours, as laid out now, sit above `centre`.
pub fn slot_at(centre: f32, tops: &[f32], heights: &[f32]) -> usize {
    tops.iter().zip(heights).filter(|(top, h)| centre > *top + *h * 0.5).count()
}

/// Mostly a vertical move; a little sideways give keeps it under the pointer.
pub fn follow_x(home: f32, x: f32) -> f32 {
    home + (x - home) * 0.25
}

/// A glide offset after `dt`; zero once it is under half a point.
pub fn decay(offset: f32, dt: f32) -> f32 {
    let next = offset * (-dt * 16.).exp();
    if next.abs() < 0.5 { 0. } else { next }
}

/// Whole points to scroll near a list edge, and the remainder to carry.
pub fn autoscroll(pointer: f32, top: f32, bottom: f32, carry: f32, dt: f32) -> (i32, f32) {
    let push = if pointer < top + EDGE {
        pointer - (top + EDGE)
    } else if pointer > bottom - EDGE {
        pointer - (bottom - EDGE)
    } else {
        return (0, 0.);
    };
    let carry = carry + (push / EDGE).clamp(-1., 1.) * SCROLL_SPEED * dt;
    let whole = carry.trunc();
    (whole as i32, carry - whole)
}

/// Saved order is expressed against the nearest neighbour: the next one,
/// placed before, else the previous one, placed after.
pub fn neighbour<'a>(order: &[&'a str], at: usize, endpoint: &str) -> Option<(&'a str, bool)> {
    let other = |i: &usize| Some(order[*i]).filter(|url| *url != endpoint);
    (at + 1..order.len())
        .find_map(|i| other(&i))
        .map(|url| (url, true))
        .or_else(|| (0..at).rev().find_map(|i| other(&i)).map(|url| (url, false)))
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t.clamp(0., 1.)).powi(3)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gap_pushes_later_neighbours_down() {
        let (laid, gap) = tops(&[80., 80., 80.], 100., 1);
        assert_eq!(laid, vec![0., 200., 290.]);
        assert_eq!(gap, 90.);
        assert_eq!(tops(&[80.], 100., 1), (vec![0.], 90.));
    }

    #[test]
    fn the_slot_counts_neighbour_midpoints_above_the_card() {
        let heights = [80., 80., 80.];
        let (laid, _) = tops(&heights, 80., 0);
        assert_eq!(slot_at(40., &laid, &heights), 0);
        assert_eq!(slot_at(140., &laid, &heights), 1);
        assert_eq!(slot_at(1000., &laid, &heights), 3);
    }

    #[test]
    fn dragging_down_moves_the_gap_and_reports_the_glide() {
        let mut r = Reorder::armed(0, (10., 10.));
        r.phase = Phase::Dragging;
        r.others = vec![1, 2];
        r.heights = vec![80., 80.];
        r.size = (300., 80.);
        r.grab = (10., 10.);
        r.pointer = (10., 10. + 130.);
        let (before, after) = r.retarget(0., 3).expect("moved");
        assert_eq!(r.slot, 1);
        assert_eq!(before, vec![90., 180.]);
        assert_eq!(after, vec![0., 180.]);
        assert_eq!(r.order(), vec![1, 0, 2]);
        assert!(r.retarget(0., 3).is_none());
        // With only two saved cards, dragging below the transient third card
        // keeps the gap at the last persistable position.
        r.pointer.1 = 1000.;
        assert!(r.retarget(0., 2).is_none());
        let urls = ["a", "b", "current"];
        let saved: Vec<_> = r.order().into_iter().take(2).map(|i| urls[i]).collect();
        assert_eq!(neighbour(&saved, r.slot, "a"), Some(("b", false)));
    }

    #[test]
    fn the_nearest_neighbour_anchors_the_saved_order() {
        let order = ["a", "b", "c"];
        assert_eq!(neighbour(&order, 0, "a"), Some(("b", true)));
        assert_eq!(neighbour(&order, 2, "c"), Some(("b", false)));
        assert_eq!(neighbour(&["a"], 0, "a"), None);
    }

    #[test]
    fn edges_scroll_proportionally_and_carry_fractions() {
        assert_eq!(autoscroll(300., 0., 600., 0., 0.016), (0, 0.));
        let (whole, carry) = autoscroll(0., 0., 600., 0., 0.1);
        assert_eq!(whole, -90);
        assert!(carry.abs() < 1e-3);
        let (whole, carry) = autoscroll(568., 0., 600., 0., 0.001);
        assert_eq!(whole, 0);
        assert!(carry > 0.);
    }

    #[test]
    fn glides_fade_out_and_the_card_follows_mostly_vertically() {
        assert_eq!(decay(0.6, 1.), 0.);
        assert!(decay(100., 0.016) < 100.);
        assert_eq!(follow_x(100., 140.), 110.);
    }
}
