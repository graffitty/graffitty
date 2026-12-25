//! TabStrip open/close motion for workspace tabs.
//!
//! When the tab count changes, every tab's width tweens to the new size over
//! 0.2 s (ease-out quad): a new tab grows from 16 pt and a closed one stays as
//! a collapsing slot after its surviving predecessor. Closing with a tab's ×
//! enters closing mode, which keeps the remaining tabs' widths until the
//! pointer leaves the strip, so the next × lands under the pointer.
use graffitty_scene_core::tab_strip::{
    BOUNDS_DURATION as DURATION, CLOSE_EXIT_DURATION, TAB_GAP, TOUCH_CLOSE_EXIT_DURATION, bounds_weight,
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

/// How long a tab dropped elsewhere may take to leave before its slot reopens.
pub const LEAVE_HOLD: Duration = Duration::from_secs(2);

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
    /// How far its gap had already closed: a tab dragged away left early.
    closed: f32,
}

/// The slot a tab or pane from elsewhere would take. It opens where the drag
/// arrives and closes behind it, so the neighbours slide both ways.
struct Gap {
    /// The tab it precedes (None: at the end).
    before: Option<u64>,
    /// 0 closed, 1 open.
    open: Tween,
}

/// The gap a drag points at, with its placeholder tab.
struct Incoming {
    before: Option<u64>,
    /// The placeholder's width, 0 to 1. It stays whole while it changes slots.
    grown: Tween,
    /// The placeholder's distance from its slot, in slots.
    slide: Tween,
}

/// One gap as drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GapSlot {
    /// 0 closed, 1 open.
    pub open: f32,
    /// The placeholder's width (0 to 1) and offset in slots; None behind the drag.
    pub placeholder: Option<(f32, f32)>,
}

impl Closing {
    /// How far the collapse has run, 0 to 1.
    pub fn collapsed(&self, now: Instant) -> f32 {
        let span = self.tween.from - self.tween.to;
        let run = if span <= 0. { 1. } else { ((self.tween.from - self.tween.value(now)) / span).clamp(0., 1.) };
        self.closed + (1. - self.closed) * run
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
    /// How far a tab opened between others still lies under its successor:
    /// the successor starts from where it was instead of jumping aside.
    overlaps: BTreeMap<u64, Tween>,
    /// A tab dragged off the strip: its slot closes until it returns.
    away: Option<u64>,
    /// The tab whose closed slot opens again.
    reopening: Option<u64>,
    /// The target tab width last observed.
    slot_width: f32,
    /// The dropped tab whose slot stays closed until it leaves, and until when.
    leaving: Option<(u64, Instant)>,
    gaps: Vec<Gap>,
    incoming: Option<Incoming>,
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

    /// The tab dragged off the strip, or dropped elsewhere and about to leave.
    pub fn away(&self) -> Option<u64> {
        self.away
    }

    /// `tab` was dropped elsewhere: its slot stays closed until the tab
    /// leaves the strip, at most [`LEAVE_HOLD`].
    pub fn hold_away(&mut self, tab: u64, now: Instant) {
        self.leaving = Some((tab, now + LEAVE_HOLD));
    }

    /// Before [`Self::observe`]: closes the slot of `dragged`, a tab dragged
    /// off the strip, and reopens the slot of one that came back.
    pub fn set_away(&mut self, dragged: Option<u64>, now: Instant) {
        if self.leaving.is_some_and(|(tab, until)| now >= until || (!self.known.is_empty() && !self.known.contains(&tab))) {
            self.leaving = None;
        }
        let away = dragged.or(self.leaving.map(|(tab, _)| tab));
        if away == self.away {
            return;
        }
        for id in [self.away, away].into_iter().flatten() {
            // `observe` turns this toward the slot's new width.
            if let Some(tween) = self.widths.get_mut(&id) {
                *tween = Tween { from: tween.value(now), to: tween.to, start: now };
            }
        }
        self.reopening = self.away;
        self.away = away;
    }

    /// After [`Self::observe`]: a drag from elsewhere points at the slot
    /// before `at` (Some(None): at the end; None: no drag).
    pub fn set_incoming(&mut self, at: Option<Option<u64>>, tab_width: f32, now: Instant) {
        self.gaps.retain(|gap| gap.before.is_none_or(|id| self.known.contains(&id)));
        if at != self.incoming.as_ref().map(|i| i.before) {
            let stride = tab_width + TAB_GAP;
            let from = self.incoming.take().map(|old| {
                (self.gap_left(old.before, tab_width, now) + old.slide.value(now) * stride, old.grown)
            });
            for gap in &mut self.gaps {
                gap.open = Tween { from: gap.open.value(now), to: 0., start: now };
            }
            if let Some(before) = at {
                match self.gaps.iter_mut().find(|gap| gap.before == before) {
                    Some(gap) => gap.open.to = 1.,
                    None => self.gaps.push(Gap { before, open: Tween { from: 0., to: 1., start: now } }),
                }
                let left = self.gap_left(before, tab_width, now);
                self.incoming = Some(match from {
                    Some((drawn, grown)) => {
                        Incoming { before, grown, slide: Tween { from: (drawn - left) / stride, to: 0., start: now } }
                    }
                    None => Incoming { before, grown: Tween { from: 0., to: 1., start: now }, slide: Tween { from: 0., to: 0., start: now } },
                });
            }
        }
        self.gaps.retain(|gap| gap.open.to > 0. || !gap.open.done(now));
    }

    /// Where the gap before `before` starts, from the tabs and gaps ahead of it.
    fn gap_left(&self, before: Option<u64>, tab_width: f32, now: Instant) -> f32 {
        let gap = |at: Option<u64>| {
            self.gaps.iter().filter(|gap| gap.before == at).map(|gap| gap.open.value(now)).sum::<f32>() * (tab_width + TAB_GAP)
        };
        self.known.iter().take_while(|id| Some(**id) != before)
            .map(|&id| gap(Some(id)) + self.widths.get(&id).map_or(tab_width, |t| t.value(now)) + self.trailing(id, now))
            .sum()
    }

    /// The gap before `before` (None: at the end), if any is open.
    pub fn gap(&self, before: Option<u64>, now: Instant) -> Option<GapSlot> {
        let gap = self.gaps.iter().find(|gap| gap.before == before)?;
        Some(GapSlot {
            open: gap.open.value(now),
            placeholder: self.incoming.as_ref().filter(|i| i.before == before).map(|i| (i.grown.value(now), i.slide.value(now))),
        })
    }

    /// The space from `id`'s slot to the next one: the tab gap, less while a
    /// slot opens between others or closes behind a tab dragged away.
    pub fn trailing(&self, id: u64, now: Instant) -> f32 {
        TAB_GAP * (1. - self.closed(id, now)) - self.overlaps.get(&id).map_or(0., |t| t.value(now))
    }

    /// How far the slot of a tab dragged away has closed (0 for any other).
    fn closed(&self, id: u64, now: Instant) -> f32 {
        match self.widths.get(&id) {
            // Returning, its slot's gap reopens with it.
            Some(slot) if self.reopening == Some(id) || self.away == Some(id) => {
                (1. - slot.value(now) / self.slot_width.max(1.)).clamp(0., 1.)
            }
            _ => 0.,
        }
    }

    /// Observes this frame's tabs at their target width; returns each tab's
    /// displayed width in `order`.
    pub fn observe(&mut self, order: &[u64], tab_width: f32, caption: impl Fn(u64) -> String, now: Instant) -> Vec<f32> {
        let away = self.away;
        let target = |id| if away == Some(id) { 0. } else { tab_width };
        let changed = !self.known.is_empty() && order != self.known.as_slice()
            && (order.len() != self.known.len() || order.iter().any(|id| !self.known.contains(id)));
        if changed {
            for (position, &id) in self.known.iter().enumerate() {
                if order.contains(&id) {
                    continue;
                }
                let width = self.widths.get(&id).map_or(tab_width, |t| t.value(now));
                let closed = self.closed(id, now);
                let after = self.known[..position].iter().rev().find(|id| order.contains(id)).copied();
                self.closing.push(Closing {
                    id,
                    after,
                    caption: self.captions.get(&id).cloned().unwrap_or_default(),
                    tween: Tween { from: width, to: 0., start: now },
                    closed,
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
            // New tabs next to each other open side by side; the last one
            // covers the start of the tab after them.
            let mut opened = 0.;
            let mut last = None;
            for &id in order {
                let from = match self.widths.get(&id) {
                    Some(tween) => {
                        if let Some(new) = last.take() {
                            self.overlaps.insert(new, Tween { from: opened, to: 0., start: now });
                        }
                        opened = 0.;
                        tween.value(now)
                    }
                    None => {
                        let width = INSERTION.min(tab_width);
                        opened += width + TAB_GAP;
                        last = Some(id);
                        width
                    }
                };
                self.widths.insert(id, Tween { from, to: target(id), start: now });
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
                let to = target(id);
                let tween = self.widths.entry(id).or_insert(Tween { from: to, to, start: now });
                if tween.done(now) {
                    *tween = Tween { from: to, to, start: tween.start };
                } else if (tween.to - to).abs() > 1e-3 {
                    // Retarget from current sampled width so mid-flight resize never snaps.
                    *tween = Tween { from: tween.value(now), to, start: now };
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
        self.overlaps.retain(|id, t| order.contains(id) && !t.done(now));
        self.slot_width = tab_width;
        if self.reopening.is_some_and(|id| self.widths.get(&id).is_none_or(|t| t.done(now))) {
            self.reopening = None;
        }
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
            || self.gaps.iter().any(|gap| !gap.open.done(now))
            || self.incoming.as_ref().is_some_and(|i| !i.slide.done(now) || !i.grown.done(now))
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
        let closing = Closing { id: 1, after: None, caption: String::new(), tween: Tween { from: 120., to: 0., start }, closed: 0. };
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

    /// Each tab's left edge, laid out as the strip does: gap, tab, spacing.
    fn lefts(motion: &TabMotion, widths: &[f32], now: Instant) -> Vec<f32> {
        let stride = widths.iter().copied().fold(0., f32::max) + 3.;
        let mut x = 0.;
        motion.known.iter().zip(widths).map(|(&id, width)| {
            x += motion.gap(Some(id), now).map_or(0., |gap| gap.open * stride);
            let left = x;
            x += width + motion.trailing(id, now);
            left
        }).collect()
    }

    #[test]
    fn a_tab_opened_between_others_pushes_them_from_where_they_were() {
        for new in [vec![9], vec![8, 9]] {
            let mut motion = TabMotion::default();
            let now = Instant::now();
            motion.observe(&[1, 2, 3], 100., |_| String::new(), now);
            let order: Vec<u64> = [1].into_iter().chain(new.iter().copied()).chain([2, 3]).collect();
            let widths = motion.observe(&order, 100., |_| String::new(), now);
            let first = lefts(&motion, &widths, now);
            assert_eq!(&first[order.len() - 2..], [103., 206.], "The first frame moves nothing");
            let half = now + DURATION / 2;
            let widths = motion.observe(&order, 100., |_| String::new(), half);
            let moved = lefts(&motion, &widths, half)[order.len() - 2] - 103.;
            assert!((moved - 0.75 * 103. * new.len() as f32).abs() < 0.01);
            let end = now + DURATION;
            let widths = motion.observe(&order, 100., |_| String::new(), end);
            assert_eq!(lefts(&motion, &widths, end), (0..order.len()).map(|i| i as f32 * 103.).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_new_last_tab_stays_beside_the_previous_one() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        motion.observe(&[1], 100., |_| String::new(), now);
        motion.observe(&[1, 2], 100., |_| String::new(), now);
        assert_eq!(motion.trailing(2, now), 3., "Plus stays outside the growing tab");
    }

    #[test]
    fn a_tab_dragged_away_closes_its_slot_and_reopens_it() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        let order = [1, 2, 3];
        motion.observe(&order, 100., |_| String::new(), now);
        motion.set_away(Some(2), now);
        let widths = motion.observe(&order, 100., |_| String::new(), now);
        assert_eq!(lefts(&motion, &widths, now), [0., 103., 206.]);
        let half = now + DURATION / 2;
        let widths = motion.observe(&order, 100., |_| String::new(), half);
        assert!((lefts(&motion, &widths, half)[2] - (206. - 0.75 * 103.)).abs() < 0.01);
        let gone = now + DURATION;
        let widths = motion.observe(&order, 100., |_| String::new(), gone);
        assert_eq!(lefts(&motion, &widths, gone)[2], 103.);
        // Back over the strip.
        motion.set_away(None, gone);
        let widths = motion.observe(&order, 100., |_| String::new(), gone);
        assert_eq!(lefts(&motion, &widths, gone)[2], 103.);
        let back = gone + DURATION;
        let widths = motion.observe(&order, 100., |_| String::new(), back);
        assert_eq!(lefts(&motion, &widths, back)[2], 206.);
        assert!(!motion.active(back));
    }

    #[test]
    fn a_tab_dropped_elsewhere_leaves_without_reopening_its_slot() {
        let mut motion = TabMotion::default();
        let now = Instant::now();
        motion.observe(&[1, 2, 3], 100., |_| String::new(), now);
        motion.set_away(Some(2), now);
        motion.observe(&[1, 2, 3], 100., |_| String::new(), now);
        let released = now + DURATION;
        motion.hold_away(2, released);
        motion.set_away(None, released);
        let waiting = released + Duration::from_millis(300);
        motion.set_away(None, waiting);
        assert_eq!(motion.observe(&[1, 2, 3], 100., |_| String::new(), waiting)[1], 0.);
        motion.observe(&[1, 3], 100., |_| String::new(), waiting);
        assert_eq!((motion.closing[0].width(waiting), motion.closing[0].collapsed(waiting)), (0., 1.));
        motion.set_away(None, waiting);
        assert_eq!(motion.away(), None);

        // A move that never happens gives the tab back.
        motion.hold_away(3, waiting);
        motion.set_away(None, waiting);
        assert_eq!(motion.away(), Some(3));
        motion.set_away(None, waiting + super::LEAVE_HOLD);
        assert_eq!(motion.away(), None);
    }

    #[test]
    fn an_incoming_tab_slides_its_neighbours_apart_and_back() {
        let mut motion = TabMotion::default();
        let start = Instant::now();
        let order = [1, 2, 3];
        let widths = motion.observe(&order, 100., |_| String::new(), start);
        let at = |motion: &TabMotion, now| lefts(motion, &widths, now);
        let shown = |motion: &TabMotion, before, now| {
            let (_, slide) = motion.gap(before, now).unwrap().placeholder.unwrap();
            motion.gap_left(before, 100., now) + slide * 103.
        };
        motion.set_incoming(Some(Some(2)), 100., start);
        assert_eq!(at(&motion, start), [0., 103., 206.], "The first frame moves nothing");
        assert!((at(&motion, start + DURATION / 2)[1] - (103. + 0.75 * 103.)).abs() < 0.01);
        let open = start + DURATION;
        assert_eq!(at(&motion, open), [0., 206., 309.]);
        assert_eq!(shown(&motion, Some(2), open), 103.);
        // Past tab 2: that tab and the placeholder trade places.
        motion.set_incoming(Some(Some(3)), 100., open);
        assert_eq!(at(&motion, open), [0., 206., 309.]);
        assert!((shown(&motion, Some(3), open) - 103.).abs() < 0.01);
        let moved = open + DURATION;
        motion.set_incoming(Some(Some(3)), 100., moved);
        assert_eq!(at(&motion, moved), [0., 103., 309.]);
        assert!((shown(&motion, Some(3), moved) - 206.).abs() < 0.01);
        assert!(!motion.active(moved));
        // The drag leaves.
        motion.set_incoming(None, 100., moved);
        assert_eq!(at(&motion, moved), [0., 103., 309.]);
        assert!(motion.gap(Some(3), moved).unwrap().placeholder.is_none());
        let closed = moved + DURATION;
        motion.set_incoming(None, 100., closed);
        assert_eq!(at(&motion, closed), [0., 103., 206.]);
        assert!(motion.gap(Some(3), closed).is_none());
    }
}
