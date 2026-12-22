//! Godot's TabStrip open/close motion for workspace tabs.
//!
//! When the tab count changes, every tab's width tweens to the new size over
//! 0.2 s (ease-out quad): a new tab grows from 16 pt and a closed one stays as
//! a collapsing slot after its surviving predecessor. Closing with a tab's ×
//! enters closing mode, which keeps the remaining tabs' widths until the
//! pointer leaves the strip, so the next × lands under the pointer.
use graffitty_scene_core::tab_strip::{
    BOUNDS_DURATION as DURATION, CLOSE_EXIT_DURATION, TOUCH_CLOSE_EXIT_DURATION, bounds_weight,
};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// TabStrip.INSERTION_WIDTH.
const INSERTION: f32 = 16.;
/// TabStrip.maximum_tab_width plus the 3 pt gap.
const MAXIMUM_SLOT: f32 = 243.;
/// The pointer may leave closing mode's area this long before it ends.
pub const CLOSE_EXIT: Duration = CLOSE_EXIT_DURATION;
/// A touch close keeps the widths this long (no pointer to watch).
pub const TOUCH_CLOSE_EXIT: Duration = TOUCH_CLOSE_EXIT_DURATION;

#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
}

impl Tween {
    fn value(&self, now: Instant) -> f32 {
        let weight = bounds_weight(now.saturating_duration_since(self.start).as_secs_f64()) as f32;
        self.from + (self.to - self.from) * weight
    }
    fn done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= DURATION
    }
}

/// A closed tab still collapsing after `after` (None: at the start).
pub struct Closing {
    pub id: u64,
    pub after: Option<u64>,
    pub caption: String,
    tween: Tween,
}

impl Closing {
    /// How far the collapse has run, 0 to 1.
    pub fn collapsed(&self, now: Instant) -> f32 {
        let span = self.tween.from - self.tween.to;
        if span <= 0. { 1. } else { ((self.tween.from - self.tween.value(now)) / span).clamp(0., 1.) }
    }

    pub fn width(&self, now: Instant) -> f32 {
        self.tween.value(now)
    }

    pub fn from_width(&self) -> f32 {
        self.tween.from
    }
}

#[derive(Default)]
pub struct TabMotion {
    known: Vec<u64>,
    captions: BTreeMap<u64, String>,
    widths: BTreeMap<u64, Tween>,
    /// Per-tab horizontal slide offset on same-count reorders (200 ms ease-out quad).
    offsets: BTreeMap<u64, Tween>,
    pub closing: Vec<Closing>,
    /// TabStrip._closing_available: the strip width closing mode keeps.
    closing_available: Option<f32>,
    /// When the pointer left closing mode's area.
    left_area: Option<Instant>,
    /// When a touch closing mode ends.
    touch_exit: Option<Instant>,
}

impl TabMotion {
    /// Active closing-mode width ceiling (`TabStrip._closing_available`).
    pub fn closing_available(&self) -> Option<f32> {
        self.closing_available
    }

    /// TabStrip.constrained_width.
    #[cfg(test)]
    pub fn constrain(&self, available: f32) -> f32 {
        self.closing_available.map_or(available, |limit| available.min(limit))
    }

    /// TabStrip._request_close: a tab's × keeps the current slots; a
    /// finger's for [`TOUCH_CLOSE_EXIT`] after its last close.
    pub fn request_close(&mut self, tab_width: f32, empty_slots: usize, touch: bool, now: Instant) {
        if self.closing_available.is_none() {
            self.closing_available = Some((self.known.len() + empty_slots) as f32 * (tab_width + 3.));
        }
        self.left_area = None;
        self.touch_exit = touch.then(|| now + TOUCH_CLOSE_EXIT);
    }

    pub fn touch_deadline(&self) -> Option<Instant> {
        self.touch_exit
    }

    /// TabStrip._close_exit_timer on touch: once its time is up, closing mode
    /// ends, unless a tab is being dragged (then it waits again). Returns
    /// whether the layout changed.
    pub fn expire_touch(&mut self, dragging: bool, now: Instant) -> bool {
        let Some(at) = self.touch_exit.filter(|_| self.closing_available.is_some()) else {
            self.touch_exit = None;
            return false;
        };
        if now < at {
            return false;
        }
        if dragging {
            self.touch_exit = Some(now + TOUCH_CLOSE_EXIT);
            return false;
        }
        self.exit_closing(now);
        true
    }

    /// The pointer is inside (`true`) or outside the strip plus 60×40 pt; a
    /// press outside ends closing mode at once. Returns whether the layout changed.
    pub fn pointer(&mut self, inside: bool, pressed: bool, now: Instant) -> bool {
        // TabStrip._input: a touch closing mode ignores the pointer.
        if self.closing_available.is_none() || self.touch_exit.is_some() {
            return false;
        }
        if inside {
            self.left_area = None;
            return false;
        }
        let left = *self.left_area.get_or_insert(now);
        if pressed || now.duration_since(left) >= CLOSE_EXIT {
            self.exit_closing(now);
            return true;
        }
        false
    }

    fn exit_closing(&mut self, now: Instant) {
        self.closing_available = None;
        self.left_area = None;
        self.touch_exit = None;
        // The tabs widen to fill the strip again, animated.
        for tween in self.widths.values_mut() {
            *tween = Tween { from: tween.value(now), to: tween.to, start: now };
        }
    }

    /// Update the closing constraint before computing this frame's target widths.
    pub fn prepare_close(&mut self, order: &[u64], empty_slots: usize, now: Instant) {
        let Some(mut limit) = self.closing_available else { return };
        if order == self.known { return; }
        if order.iter().any(|id| !self.known.contains(id)) {
            self.exit_closing(now);
            return;
        }
        // A trailing close can widen the survivors. A placeholder after
        // the last real tab still occupies a slot.
        for (i, id) in self.known.iter().enumerate() {
            if !order.contains(id) && (empty_slots > 0 || i + 1 < self.known.len())
                && let Some(width) = self.widths.get(id)
            {
                limit -= width.value(now) + 3.;
            }
        }
        let count = order.len() + empty_slots;
        if count <= 1 || limit >= count as f32 * MAXIMUM_SLOT {
            self.exit_closing(now);
        } else {
            self.closing_available = Some(limit);
        }
    }

    /// Observes this frame's tabs at their target width; returns each tab's
    /// displayed width in `order`.
    pub fn observe(&mut self, order: &[u64], tab_width: f32, caption: impl Fn(u64) -> String, now: Instant) -> Vec<f32> {
        let changed = !self.known.is_empty() && order != self.known.as_slice()
            && (order.len() != self.known.len() || order.iter().any(|id| !self.known.contains(id)));
        if changed {
            for (position, &id) in self.known.iter().enumerate() {
                if order.contains(&id) {
                    continue;
                }
                let width = self.widths.get(&id).map_or(tab_width, |t| t.value(now));
                let after = self.known[..position].iter().rev().find(|id| order.contains(id)).copied();
                self.closing.push(Closing {
                    id,
                    after,
                    caption: self.captions.get(&id).cloned().unwrap_or_default(),
                    tween: Tween { from: width, to: 0., start: now },
                });
                self.widths.remove(&id);
            }
            // Preserve the displayed order before a departing predecessor
            // and its still-collapsing successors share the same anchor.
            if self.closing.iter().any(|c| c.after.is_some_and(|id| !order.contains(&id))) {
                let position = |id| self.known.iter().position(|&tab| tab == id);
                self.closing.sort_by_key(|c| {
                    if let Some(i) = position(c.id) {
                        2 * i + 1
                    } else {
                        c.after.and_then(position).map_or(0, |i| 2 * i + 2)
                    }
                });
            }
            for &id in order {
                let from = match self.widths.get(&id) {
                    Some(tween) => tween.value(now),
                    None => INSERTION.min(tab_width),
                };
                self.widths.insert(id, Tween { from, to: tab_width, start: now });
            }
        } else {
            // Same-count reorder (e.g. server/family reorder or keyboard move):
            // slide each moved tab smoothly from its previous slot into its new slot.
            if !self.known.is_empty() && order != self.known.as_slice() {
                let slot = tab_width + 3.;
                for (new_idx, &id) in order.iter().enumerate() {
                    if let Some(old_idx) = self.known.iter().position(|&k| k == id)
                        && old_idx != new_idx
                    {
                        let current = self.offsets.get(&id).map_or(0., |t| t.value(now));
                        let dx = (old_idx as f32 - new_idx as f32) * slot;
                        self.offsets.insert(id, Tween { from: current + dx, to: 0., start: now });
                    }
                }
            }
            for &id in order {
                let tween = self.widths.entry(id).or_insert(Tween { from: tab_width, to: tab_width, start: now });
                if tween.done(now) {
                    *tween = Tween { from: tab_width, to: tab_width, start: tween.start };
                } else if (tween.to - tab_width).abs() > 1e-3 {
                    // Retarget from current sampled width so mid-flight resize never snaps.
                    *tween = Tween { from: tween.value(now), to: tab_width, start: now };
                }
            }
        }
        // A closing slot whose predecessor closed too stays with the nearest survivor.
        for closing in &mut self.closing {
            if let Some(after) = closing.after
                && !order.contains(&after)
            {
                let at = self.known.iter().position(|&id| id == after).unwrap_or(0);
                closing.after = self.known[..at].iter().rev().find(|id| order.contains(id)).copied();
            }
        }
        self.closing.retain(|c| !c.tween.done(now));
        self.widths.retain(|id, _| order.contains(id));
        self.offsets.retain(|id, t| order.contains(id) && !t.done(now));
        self.known = order.to_vec();
        self.captions = order.iter().map(|&id| (id, caption(id))).collect();
        order.iter().map(|id| self.widths[id].value(now)).collect()
    }

    /// The drag drew these tabs relative to the old slots. Start the
    /// authoritative layout from their on-screen positions when it arrives.
    pub fn finish_drag(&mut self, order: &[u64], drag: &super::tab_drag::TabDrag, now: Instant) {
        if self.known != order { return; }
        for &id in order {
            let from = drag.offset(id, now);
            if from != 0. {
                self.offsets.insert(id, Tween { from, to: 0., start: now });
            }
        }
    }

    /// Horizontal slide offset for `id` after a reorder, or 0 at rest.
    pub fn offset(&self, id: u64, now: Instant) -> f32 {
        self.offsets.get(&id).map_or(0., |t| t.value(now))
    }

    /// The pointer left closing mode's area; it ends unless it returns.
    pub fn waiting(&self) -> bool {
        self.left_area.is_some()
    }

    /// Something still moves, or closing mode waits for the pointer.
    pub fn active(&self, now: Instant) -> bool {
        !self.closing.is_empty()
            || self.widths.values().any(|t| !t.done(now))
            || self.offsets.values().any(|t| !t.done(now))
            || self.left_area.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{Closing, TabMotion, Tween, DURATION};
    use std::time::{Duration, Instant};

    #[test]
    fn reorder_confirmation_continues_from_each_dragged_position() {
        let old = [1, 2, 3];
        for delay in [80, 300] {
            let now = Instant::now();
            let mut motion = TabMotion::default();
            motion.observe(&old, 100., |_| String::new(), now);
            let mut drag = super::super::tab_drag::TabDrag::default();
            drag.update(&old, 1, 290., 100., now);
            drag.settle(&old, 1, 230., now);
            let ack = now + std::time::Duration::from_millis(delay);
            motion.finish_drag(&old, &drag, ack);
            let new = [2, 3, 1];
            motion.observe(&new, 100., |_| String::new(), ack);
            for (i, id) in new.into_iter().enumerate() {
                let before = old.iter().position(|&tab| tab == id).unwrap() as f32 * 103. + drag.offset(id, ack);
                assert!((before - (i as f32 * 103. + motion.offset(id, ack))).abs() < 0.001);
            }
        }
    }

    #[test]
    fn collapse_runs_from_zero_to_one() {
        let start = Instant::now();
        let closing = Closing { id: 1, after: None, caption: String::new(), tween: Tween { from: 120., to: 0., start } };
        assert_eq!(closing.collapsed(start), 0.);
        assert!((closing.collapsed(start + DURATION / 2) - 0.75).abs() < 1e-4);
        assert_eq!(closing.collapsed(start + DURATION), 1.);
    }

    #[test]
    fn a_new_tab_grows_and_a_closed_one_collapses() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        assert_eq!(motion.observe(&[1, 2], 200., |_| String::new(), now), [200., 200.]);
        // A third tab: it grows from 16 while the others narrow, ease-out quad.
        assert_eq!(motion.observe(&[1, 2, 3], 150., |_| String::new(), now), [200., 200., 16.]);
        let half = motion.observe(&[1, 2, 3], 150., |_| String::new(), now + DURATION / 2);
        assert_eq!(half[0], 200. - 50. * 0.75);
        assert_eq!(motion.observe(&[1, 2, 3], 150., |_| String::new(), now + DURATION), [150., 150., 150.]);
        // Closing tab 2 leaves a slot after tab 1 that collapses to nothing.
        let later = now + Duration::from_secs(1);
        motion.observe(&[1, 3], 200., |_| String::new(), later);
        assert_eq!(motion.closing.len(), 1);
        assert_eq!(motion.closing[0].after, Some(1));
        assert_eq!(motion.closing[0].width(later), 150.);
        motion.observe(&[1, 3], 200., |_| String::new(), later + DURATION);
        assert!(motion.closing.is_empty());
        assert!(!motion.active(later + DURATION));
    }

    #[test]
    fn closing_mode_keeps_widths_until_the_pointer_leaves() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        motion.observe(&[1, 2, 3, 4], 100., |_| String::new(), now);
        motion.request_close(100., 0, false, now);
        assert_eq!(motion.constrain(1000.), 412.);
        // A middle tab closes: its slot leaves the constraint.
        motion.prepare_close(&[1, 3, 4], 0, now);
        motion.observe(&[1, 3, 4], 100., |_| String::new(), now);
        assert_eq!(motion.constrain(1000.), 309.);
        assert!(!motion.pointer(true, false, now));
        assert!(!motion.pointer(false, false, now));
        assert!(motion.pointer(false, false, now + super::CLOSE_EXIT));
        assert_eq!(motion.constrain(1000.), 1000.);
        // A press outside ends it at once.
        motion.request_close(100., 0, false, now);
        assert!(motion.pointer(false, true, now));
    }

    #[test]
    fn closing_deadline_and_tab_insertion_both_stop_idle_frames() {
        for insert_tab in [false, true] {
            let mut motion = TabMotion::default();
            let now = Instant::now();
            motion.observe(&[1, 2], 100., |_| String::new(), now);
            motion.request_close(100., 0, false, now);
            motion.pointer(false, false, now);
            assert!(motion.waiting());
            if insert_tab {
                motion.prepare_close(&[1, 2, 3], 0, now);
                motion.observe(&[1, 2, 3], 100., |_| String::new(), now);
            } else {
                assert!(motion.pointer(false, false, now + super::CLOSE_EXIT));
            }
            assert!(!motion.waiting());
            assert_eq!(motion.constrain(1000.), 1000.);
            assert!(!motion.active(now + super::CLOSE_EXIT + DURATION));
        }
    }

    #[test]
    fn closing_with_a_placeholder_keeps_the_first_frame_at_the_old_width() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        motion.observe(&[1, 2, 3], 100., |_| String::new(), now);
        motion.request_close(100., 1, false, now);
        assert_eq!(motion.constrain(1000.), 412.);
        motion.prepare_close(&[1, 2], 1, now);
        let width = motion.constrain(1000.) / 3. - 3.;
        assert_eq!(width, 100.);
        motion.observe(&[1, 2], width, |_| String::new(), now);
        assert_eq!(motion.widths[&1].to, 100.);
    }

    #[test]
    fn a_touch_close_keeps_widths_for_two_seconds() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        motion.observe(&[1, 2, 3], 100., |_| String::new(), now);
        motion.request_close(100., 0, true, now);
        motion.prepare_close(&[1, 3], 0, now);
        motion.observe(&[1, 3], 100., |_| String::new(), now);
        // No pointer leaves on touch: only the time ends it.
        assert!(!motion.pointer(false, true, now));
        assert!(!motion.expire_touch(false, now + Duration::from_secs(1)));
        assert_eq!(motion.constrain(1000.), 206.);
        // A drag in progress waits another two seconds.
        assert!(!motion.expire_touch(true, now + super::TOUCH_CLOSE_EXIT));
        assert!(motion.expire_touch(false, now + super::TOUCH_CLOSE_EXIT * 2));
        assert_eq!(motion.constrain(1000.), 1000.);
    }

    #[test]
    fn same_count_reorder_slides_tabs_and_retargeting_starts_from_current_width() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        assert_eq!(motion.observe(&[1, 2, 3], 100., |_| String::new(), now), [100., 100., 100.]);
        // Same-count reorder [1, 2, 3] -> [2, 1, 3]: tab 1 moved right (+1 slot), tab 2 moved left (-1 slot).
        motion.observe(&[2, 1, 3], 100., |_| String::new(), now);
        assert_eq!(motion.offset(1, now), -103.);
        assert_eq!(motion.offset(2, now), 103.);
        assert_eq!(motion.offset(3, now), 0.);
        assert!((motion.offset(1, now + DURATION / 2) - (-103. * 0.25)).abs() < 1e-3);
        assert_eq!(motion.offset(1, now + DURATION), 0.);

        // Mid-flight width retarget restarts cleanly from the currently sampled width (no jump).
        let t0 = now + Duration::from_secs(2);
        motion.observe(&[2, 1, 3, 4], 80., |_| String::new(), t0);
        let mid = t0 + DURATION / 2;
        let sampled = motion.observe(&[2, 1, 3, 4], 80., |_| String::new(), mid)[0];
        let retargeted = motion.observe(&[2, 1, 3, 4], 120., |_| String::new(), mid)[0];
        assert!((retargeted - sampled).abs() < 1e-4, "retarget must start from current width");
    }

    #[test]
    fn successive_insertions_continue_from_the_sampled_width_at_fifty_ms() {
        use graffitty_scene_core::tab_strip::tab_width;
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let caption = |id: u64| id.to_string();
        let width = tab_width(1400., 4, 32., 240., None);
        assert_eq!(width, 240.);
        motion.observe(&[1, 2], width, caption, now);
        let first = motion.observe(&[1, 2, 3], width, caption, now);
        assert_eq!(first, [width, width, super::INSERTION]);
        let next = now + Duration::from_millis(50);
        let sampled = motion.observe(&[1, 2, 3], width, caption, next);
        assert!(first[2] < sampled[2] && sampled[2] < width);
        let ids = [1, 2, 3, 4];
        let mut prev = motion.observe(&ids, width, caption, next);
        assert_eq!(prev[..3], sampled[..]);
        assert_eq!(prev[3], super::INSERTION);
        for i in 1..=10 {
            let widths = motion.observe(&ids, width, caption, next + Duration::from_millis(i * 20));
            assert_eq!(widths[..2], [width; 2]);
            assert!(widths[2] > prev[2] && widths[3] > prev[3]);
            assert!(widths[3] <= widths[2] && widths[2] <= width);
            prev = widths;
        }
        assert_eq!(prev, [width; 4]);
    }

    #[test]
    fn refreshing_seven_tabs_preserves_the_clock_before_an_eighth_retargets_it() {
        use graffitty_scene_core::tab_strip::tab_width;
        let ids = [1, 2, 3, 4, 5, 6, 7, 8];
        let width = |count| tab_width(800., count, 32., 240., None);
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let mut sample = |count, ms| {
            motion.observe(&ids[..count], width(count), |id| id.to_string(), now + Duration::from_millis(ms))
        };
        let initial = sample(6, 0);
        assert_eq!(sample(7, 0)[..6], initial[..]);
        let early = sample(7, 50);
        assert!(width(7) < early[0] && early[0] < initial[0]);
        assert_eq!(sample(7, 50), early);
        let midway = sample(7, 100);
        let expected = width(7) + 0.25 * (width(6) - width(7));
        assert!((midway[0] - expected).abs() < 1e-4);
        assert_eq!(sample(8, 100)[..7], midway[..]);
        let later = sample(8, 200);
        assert!(width(8) < later[0] && later[0] < midway[0]);
        assert_eq!(sample(8, 300), [width(8); 8]);
    }

    #[test]
    fn crowded_insertion_shrinks_survivors_while_the_new_tab_grows() {
        use graffitty_scene_core::tab_strip::tab_width;
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let caption = |id: u64| id.to_string();
        let before = tab_width(600., 6, 32., 240., None);
        let after = tab_width(600., 7, 32., 240., None);
        let ids = [1, 2, 3, 4, 5, 6, 7];
        motion.observe(&ids[..6], before, caption, now);
        let mut prev = motion.observe(&ids, after, caption, now);
        assert_eq!(prev[..6], [before; 6]);
        assert_eq!(prev[6], super::INSERTION);
        for i in 1..=10 {
            let widths = motion.observe(&ids, after, caption, now + Duration::from_millis(i * 20));
            assert!(widths[..6].iter().all(|&w| w < prev[0] && w == widths[0]));
            assert!(widths[6] > prev[6]);
            prev = widths;
        }
        assert_eq!(prev, [after; 7]);
    }

    #[test]
    fn closing_during_insertion_preserves_the_sampled_width_until_collapse() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let caption = |id: u64| id.to_string();
        motion.observe(&[1, 2], 240., caption, now);
        motion.observe(&[1, 2, 3], 240., caption, now);
        let close = now + Duration::from_millis(50);
        let shown = motion.observe(&[1, 2, 3], 240., caption, close)[2];
        assert!(shown > super::INSERTION && shown < 240.);
        assert_eq!(motion.observe(&[1, 2], 240., caption, close), [240., 240.]);
        assert_eq!(motion.closing[0].width(close), shown);
        let mid = close + DURATION / 2;
        motion.observe(&[1, 2, 4], 240., caption, mid);
        assert_eq!(motion.closing.len(), 1);
        let slot = &motion.closing[0];
        assert_eq!((slot.id, slot.after, slot.caption.as_str()), (3, Some(2), "3"));
        assert_eq!(slot.width(mid), shown / 4.);
        motion.observe(&[1, 2, 4], 240., caption, close + DURATION);
        assert!(motion.closing.is_empty());
        assert_eq!(motion.observe(&[1, 2, 4], 240., caption, mid + DURATION), [240.; 3]);
    }

    #[test]
    fn simultaneous_middle_closes_keep_order_while_crowded_survivors_expand() {
        use graffitty_scene_core::tab_strip::tab_width;
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let before = tab_width(600., 6, 32., 240., None);
        let after = tab_width(600., 4, 32., 240., None);
        let caption = |id: u64| id.to_string();
        motion.observe(&[1, 2, 3, 4, 5, 6], before, caption, now);
        let live = [1, 4, 5, 6];
        assert_eq!(motion.observe(&live, after, caption, now), [before; 4]);
        let mid = now + DURATION / 2;
        let widths = motion.observe(&live, after, caption, mid);
        assert!(widths.iter().all(|&w| before < w && w < after));
        let anchors: Vec<_> = motion.closing.iter().map(|slot| (slot.id, slot.after)).collect();
        assert_eq!(anchors, [(2, Some(1)), (3, Some(1))]);
        assert_eq!(motion.observe(&live, after, caption, now + DURATION), [after; 4]);
        assert!(motion.closing.is_empty());
    }

    #[test]
    fn closing_slots_retain_id_caption_and_reanchor_on_consecutive_closes() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let label = |id| match id {
            1 => "Alpha",
            2 => "Beta",
            3 => "Gamma",
            _ => "",
        }
        .to_owned();
        motion.observe(&[1, 2, 3], 120., label, now);
        let t1 = now + Duration::from_millis(50);
        motion.observe(&[1, 3], 120., label, t1);
        assert_eq!(motion.closing.len(), 1);
        assert_eq!(motion.closing[0].id, 2);
        assert_eq!(motion.closing[0].after, Some(1));
        assert_eq!(motion.closing[0].caption, "Beta");
        let t2 = t1 + Duration::from_millis(50);
        motion.observe(&[3], 120., label, t2);
        assert_eq!(motion.closing.len(), 2);
        assert_eq!(motion.closing[1].id, 2);
        assert_eq!(motion.closing[1].after, None);
        assert_eq!(motion.closing[1].caption, "Beta");
        assert_eq!(motion.closing[0].id, 1);
        assert_eq!(motion.closing[0].after, None);
        assert_eq!(motion.closing[0].caption, "Alpha");
    }
}
