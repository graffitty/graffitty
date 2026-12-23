//! TabStrip motion for a Chromium pane's page tabs (shared through
//! ChromiumTabStrip): widths tween over 0.2 s as tabs open and close, a new
//! tab grows from 16 pt, a closed one collapses in place, a × keeps the
//! widths until the pointer leaves, tabs slide to new slots, and a dragged
//! tab near an end scrolls the strip.
use crate::tab_motion::{Closing, TabMotion};
use graffitty_scene_core::tab_strip::{
    self, AnimatedSlot, AnimatedStripMetrics, BOUNDS_DURATION as SLIDE, bounds_weight, slot_gap,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// TabStrip._process_body: shared drag autoscroll constants and direction.
pub use graffitty_scene_core::tab_strip::{AUTOSCROLL_SPEED, autoscroll_direction};
/// The tab gap.
const GAP: f32 = graffitty_scene_core::tab_strip::TAB_GAP;
/// TabStrip._commit_timer: how long a dropped order waits for the owner.
const COMMIT_HOLD: Duration = Duration::from_secs(6);

/// One page tab as drawn: its row position and width (sheet points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub page: u64,
    pub left: f32,
    pub width: f32,
}

/// Icon displayed on a Chromium page tab.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PageIcon {
    #[default]
    Globe,
    Loading,
    Favicon(Arc<gpui::Image>),
}

/// Visual state captured while a page tab is live so a collapsing slot keeps
/// drawing its old caption and icon while closing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageSnapshot {
    pub caption: String,
    pub icon: PageIcon,
    pub selected: bool,
}

/// One closed page tab collapsing in place (sheet points), carrying its
/// pre-close width and visual snapshot so content clips without refitting.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosingSlot {
    pub page: u64,
    pub left: f32,
    pub width: f32,
    pub from_width: f32,
    pub collapsed: f32,
    pub snapshot: PageSnapshot,
}

thread_local! {
    static STRIPS: std::cell::RefCell<BTreeMap<(gpui::EntityId, u64), PageStrip>> = Default::default();
}

/// Pane `pane`'s strip motion.
pub fn with_strip<R>(owner: gpui::EntityId, pane: u64, f: impl FnOnce(&mut PageStrip) -> R) -> R {
    STRIPS.with_borrow_mut(|strips| f(strips.entry((owner, pane)).or_default()))
}

/// Whether pane `pane`'s strip is currently holding widths in close mode.
pub fn in_close_mode(owner: gpui::EntityId, pane: u64) -> bool {
    STRIPS.with_borrow(|strips| strips.get(&(owner, pane)).is_some_and(PageStrip::in_close_mode))
}

/// Forgets the strips of panes not in `panes`.
pub fn retain(owner: gpui::EntityId, panes: impl Fn(u64) -> bool) {
    STRIPS.with_borrow_mut(|strips| strips.retain(|(id, pane), _| *id != owner || panes(*pane)));
}

/// Runs one scheduled touch deadline. A newer close owns its own timer.
pub fn touch_deadline_elapsed(
    owner: gpui::EntityId,
    pane: u64,
    deadline: Instant,
    dragging: bool,
    now: Instant,
) -> Option<Instant> {
    STRIPS.with_borrow_mut(|strips| {
        let motion = &mut strips.get_mut(&(owner, pane))?.motion;
        if motion.touch_deadline() != Some(deadline) {
            return None;
        }
        motion.expire_touch(dragging, now);
        motion.touch_deadline()
    })
}

fn animated_slots<'a>(
    placed: &'a [Placed],
    closing: &'a [ClosingSlot],
    dragged: Option<u64>,
) -> impl Iterator<Item = AnimatedSlot> + 'a {
    let live = placed.iter().map(move |tab| AnimatedSlot {
        left: tab.left,
        width: tab.width,
        collapsed: 0.0,
        dragged: dragged == Some(tab.page),
    });
    let collapsing = closing.iter().map(|slot| AnimatedSlot {
        left: slot.left,
        width: slot.width,
        collapsed: slot.collapsed,
        dragged: false,
    });
    live.chain(collapsing)
}

/// Shared animated viewport, `+`-edge, and scroll-limit metrics computed in one
/// pass over live and collapsing slots.
pub fn animated_metrics(
    placed: &[Placed],
    closing: &[ClosingSlot],
    dragged: Option<u64>,
    strip_width: f32,
    strip_available: f32,
    settled_content: f32,
) -> AnimatedStripMetrics {
    tab_strip::animated_strip_metrics(
        animated_slots(placed, closing, dragged),
        strip_width,
        strip_available,
        settled_content,
    )
}

#[derive(Default)]
pub struct PageStrip {
    /// The tab row in window pixels (left, width), its scroll limit, and its
    /// target tab width (sheet points), as last laid out.
    pub viewport: (f32, f32),
    pub limit: f32,
    pub tab_width: f32,
    /// An edge autoscroll is ticking.
    pub autoscrolling: bool,
    motion: TabMotion,
    /// Last live visual snapshot of each page tab.
    live_snapshots: BTreeMap<u64, PageSnapshot>,
    /// Preserved visual snapshot of each currently collapsing tab.
    closing_snapshots: BTreeMap<u64, PageSnapshot>,
    /// A tab sliding to a new slot: where it started and when.
    slides: BTreeMap<u64, (f32, Instant)>,
    /// Each tab's slot and drawn position last frame.
    last: BTreeMap<u64, (usize, f32)>,
    /// The tab dragged last frame: released, it slides from where it was.
    dragging: Option<u64>,
    /// TabStrip.commit_drag: the dropped order, shown until Chromium's
    /// order matches it, at most [`COMMIT_HOLD`].
    held: Option<(Vec<u64>, Instant)>,
}

impl PageStrip {
    #[cfg(test)]
    pub(super) fn drawn_order_matches(&self, order: &[u64]) -> bool {
        self.last.len() == order.len() && order.iter().enumerate().all(|(slot, page)| {
            self.last.get(page).is_some_and(|(index, _)| *index == slot)
        })
    }

    /// Whether closing mode is currently constraining tab widths.
    pub fn in_close_mode(&self) -> bool {
        self.motion.closing_available().is_some()
    }

    /// Whether the pointer left the close-mode area and the 300 ms exit timer is counting down.
    pub fn waiting(&self) -> bool {
        self.motion.waiting()
    }

    /// Active closing-mode width ceiling (`TabStrip._closing_available`).
    pub fn closing_available(&self) -> Option<f32> {
        self.motion.closing_available()
    }

    /// Advance any pending close-mode exit timer and update the close-mode
    /// width ceiling before computing this frame's target tab widths.
    pub fn prepare_close(&mut self, order: &[u64], now: Instant) {
        if self.motion.waiting() {
            self.motion.pointer(false, false, now);
        }
        self.motion.prepare_close(order, 0, now);
    }

    /// TabStrip.constrained_width: closing mode keeps the strip's width.
    #[cfg(test)]
    pub fn constrain(&mut self, available: f32, order: &[u64], now: Instant) -> f32 {
        self.prepare_close(order, now);
        self.motion.constrain(available)
    }

    /// A tab's × or middle press (`TabStrip._request_close`).
    pub fn request_close(&mut self, tab_width: f32, touch: bool, now: Instant) -> Option<Instant> {
        self.motion.request_close(tab_width, 0, touch, now);
        self.motion.touch_deadline()
    }

    /// The pointer is inside (`true`) or outside the strip plus 60×40 pt; a
    /// press outside ends closing mode at once (`TabStrip._input`).
    pub fn pointer(&mut self, inside: bool, pressed: bool, now: Instant) -> bool {
        self.motion.pointer(inside, pressed, now)
    }

    /// A dragged tab dropped, leaving the strip in `order`.
    pub fn hold(&mut self, order: Vec<u64>, now: Instant) {
        self.held = Some((order, now));
    }

    /// The order to show for Chromium's `live` order: a dropped order
    /// holds until Chromium reports it, its tabs change, or 6 s pass.
    pub fn shown_order(&mut self, live: &[u64], now: Instant) -> Vec<u64> {
        if let Some((held, since)) = &self.held {
            let same_tabs =
                held.len() == live.len() && live.iter().all(|page| held.contains(page));
            if same_tabs && held != live && now.saturating_duration_since(*since) < COMMIT_HOLD {
                return held.clone();
            }
            self.held = None;
        }
        live.to_vec()
    }

    /// Lays out the tabs in `order` (the visual order, a dragged tab at its
    /// drop slot): widths from the open/close motion, positions one after
    /// another with the collapsing slots, and a tab whose slot changed
    /// sliding there. `dragged` is the dragged tab and its row position.
    /// Returns the live tabs and the collapsing slots with their preserved
    /// pre-close snapshots (caption, icon, selected state).
    pub fn layout(
        &mut self,
        order: &[u64],
        dragged: Option<(u64, f32)>,
        tab_width: f32,
        snapshot: impl Fn(u64) -> PageSnapshot,
        now: Instant,
    ) -> (Vec<Placed>, Vec<ClosingSlot>) {
        if self.motion.waiting() {
            self.motion.pointer(false, false, now);
        }
        let live: BTreeMap<u64, PageSnapshot> =
            order.iter().map(|&page| (page, snapshot(page))).collect();
        let widths = self.motion.observe(
            order,
            tab_width,
            |page| live.get(&page).map(|snap| snap.caption.clone()).unwrap_or_default(),
            now,
        );
        for closing in &self.motion.closing {
            self.closing_snapshots.entry(closing.id).or_insert_with(|| {
                self.live_snapshots.get(&closing.id).cloned().unwrap_or_else(|| PageSnapshot {
                    caption: closing.caption.clone(),
                    ..Default::default()
                })
            });
        }
        self.closing_snapshots
            .retain(|id, _| self.motion.closing.iter().any(|closing| closing.id == *id));
        self.live_snapshots = live;

        let collapsing = |after: Option<u64>| -> Vec<ClosingSlot> {
            self.motion
                .closing
                .iter()
                .filter(|c: &&Closing| c.after == after)
                .map(|c| ClosingSlot {
                    page: c.id,
                    left: 0.,
                    width: c.width(now),
                    from_width: c.from_width(),
                    collapsed: c.collapsed(now),
                    snapshot: self.closing_snapshots.get(&c.id).cloned().unwrap_or_else(|| {
                        PageSnapshot {
                            caption: c.caption.clone(),
                            ..Default::default()
                        }
                    }),
                })
                .collect()
        };
        let mut x = 0.;
        let mut slots = Vec::new();
        for mut slot in collapsing(None) {
            slot.left = x;
            x += slot.width + slot_gap(slot.collapsed);
            slots.push(slot);
        }
        let mut placed = Vec::with_capacity(order.len());
        for (index, (&page, &width)) in order.iter().zip(&widths).enumerate() {
            let target = x;
            let left = match dragged.filter(|(d, _)| *d == page) {
                Some((_, left)) => {
                    self.slides.remove(&page);
                    left
                }
                None => {
                    if let Some(&(slot, drawn)) = self.last.get(&page)
                        && (slot != index || self.dragging == Some(page))
                        && (drawn - target).abs() > 1e-3
                    {
                        self.slides.insert(page, (drawn, now));
                    }
                    match self.slides.get(&page) {
                        Some(&(from, start)) => {
                            let elapsed = now.saturating_duration_since(start).as_secs_f64();
                            let weight = bounds_weight(elapsed) as f32;
                            from + (target - from) * weight
                        }
                        None => target,
                    }
                }
            };
            self.last.insert(page, (index, left));
            placed.push(Placed { page, left, width });
            x += width + GAP;
            for mut slot in collapsing(Some(page)) {
                slot.left = x;
                x += slot.width + slot_gap(slot.collapsed);
                slots.push(slot);
            }
        }
        self.dragging = dragged.map(|(page, _)| page);
        self.slides.retain(|_, (_, start)| now.saturating_duration_since(*start) < SLIDE);
        self.last.retain(|page, _| order.contains(page));
        (placed, slots)
    }

    /// Something still moves, closing mode waits for the pointer, or a
    /// dropped order waits for Chromium.
    pub fn active(&self, now: Instant) -> bool {
        self.motion.active(now) || !self.slides.is_empty() || self.held.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        COMMIT_HOLD, ClosingSlot, PageIcon, PageSnapshot, PageStrip, Placed, SLIDE,
        animated_metrics, autoscroll_direction,
    };
    use graffitty_scene_core::tab_strip::animated_scroll_limit;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn animated_width(placed: &[Placed], closing: &[ClosingSlot], dragged: Option<u64>) -> f32 {
        animated_metrics(placed, closing, dragged, 0., 10_000., 0.).animated_width
    }

    fn row_width(placed: &[Placed], closing: &[ClosingSlot]) -> f32 {
        animated_metrics(placed, closing, None, 0., 10_000., 0.).row_width
    }

    fn lefts(placed: &[Placed]) -> Vec<f32> {
        placed.iter().map(|p| p.left).collect()
    }

    fn blank(_: u64) -> PageSnapshot {
        PageSnapshot::default()
    }

    #[test]
    fn a_close_waits_for_the_new_page_order_to_be_drawn() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        strip.layout(&[1, 2], None, 100., blank, now);
        assert!(!strip.drawn_order_matches(&[1, 2, 3]));
        strip.layout(&[1, 2, 3], None, 100., blank, now);
        assert!(strip.drawn_order_matches(&[1, 2, 3]));
        assert!(!strip.drawn_order_matches(&[1, 3, 2]));
        assert!(!strip.drawn_order_matches(&[1, 2]));
    }

    #[test]
    fn tabs_grow_collapse_and_slide_like_reference() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        let (placed, _) = strip.layout(&[1, 2], None, 100., blank, now);
        assert_eq!(lefts(&placed), [0., 103.]);
        // A new tab grows from 16 pt after the others.
        let (placed, _) = strip.layout(&[1, 2, 3], None, 100., blank, now);
        assert_eq!(placed[2], Placed { page: 3, left: 206., width: 16. });
        let (placed, _) = strip.layout(&[1, 2, 3], None, 100., blank, now + SLIDE);
        assert_eq!(placed[2].width, 100.);
        // Tab 3 moves first: it slides there, as tab 1 and 2 do.
        let later = now + SLIDE * 2;
        let (placed, _) = strip.layout(&[3, 1, 2], None, 100., blank, later);
        assert_eq!(lefts(&placed), [206., 0., 103.]);
        let (placed, _) = strip.layout(&[3, 1, 2], None, 100., blank, later + SLIDE / 2);
        assert_eq!(placed[0].left, 206. * 0.25);
        let (placed, _) = strip.layout(&[3, 1, 2], None, 100., blank, later + SLIDE);
        assert_eq!(lefts(&placed), [0., 103., 206.]);
        assert!(!strip.active(later + SLIDE));
        // Closing tab 1 leaves a slot after tab 3 that collapses smoothly without a gap jump.
        let close = later + SLIDE * 2;
        let (placed, slots) = strip.layout(&[3, 2], None, 100., blank, close);
        assert_eq!(slots.len(), 1);
        assert_eq!((slots[0].left, slots[0].width, slots[0].from_width), (103., 100., 100.));
        assert_eq!(placed[1].left, 206.);
        let (placed, slots) = strip.layout(&[3, 2], None, 100., blank, close + SLIDE / 2);
        assert_eq!(slots.len(), 1);
        assert_eq!((slots[0].left, slots[0].width, slots[0].collapsed), (103., 25., 0.75));
        assert_eq!(placed[1].left, 103. + 25. + 3. * 0.25);
        let (placed, slots) = strip.layout(&[3, 2], None, 100., blank, close + SLIDE);
        assert!(slots.is_empty());
        assert_eq!(placed[1].left, 103.);
    }

    #[test]
    fn closing_slots_preserve_caption_icon_and_selected_state_through_collapse() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        let favicon = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            b"\x89PNG\r\n\x1a\n".to_vec(),
        ));
        let initial = |page| match page {
            1 => PageSnapshot { caption: "Home".into(), icon: PageIcon::Globe, selected: false },
            2 => PageSnapshot {
                caption: "Docs".into(),
                icon: PageIcon::Favicon(favicon.clone()),
                selected: true,
            },
            3 => PageSnapshot {
                caption: "Build".into(),
                icon: PageIcon::Loading,
                selected: false,
            },
            _ => PageSnapshot::default(),
        };
        strip.layout(&[1, 2, 3], None, 140., initial, now);

        // Close selected tab 2; tab 3 becomes the new live selected tab.
        let close2 = now + SLIDE;
        let after_close2 = |page| match page {
            1 => initial(1),
            3 => PageSnapshot {
                caption: "Build".into(),
                icon: PageIcon::Loading,
                selected: true,
            },
            _ => PageSnapshot::default(),
        };
        let (_, slots) = strip.layout(&[1, 3], None, 140., after_close2, close2);
        assert_eq!(
            slots,
            vec![ClosingSlot {
                page: 2,
                left: 143.,
                width: 140.,
                from_width: 140.,
                collapsed: 0.,
                snapshot: PageSnapshot {
                    caption: "Docs".into(),
                    icon: PageIcon::Favicon(favicon.clone()),
                    selected: true,
                },
            }]
        );
        // TabMotion itself also received the real caption (not empty).
        assert_eq!(strip.motion.closing[0].caption, "Docs");

        // Halfway through collapse, close unselected tab 1 as well; both collapsing
        // slots retain their own saved captions, icons, and selected flags.
        let close1 = close2 + SLIDE / 2;
        let (_, slots) = strip.layout(&[3], None, 140., after_close2, close1);
        assert_eq!(slots.len(), 2);
        // Closing the predecessor must not swap the two visible captions.
        assert_eq!((slots[0].left, slots[1].left), (0., 143.));
        assert_eq!(slots[0].page, 1);
        assert_eq!(slots[0].width, 140.);
        assert_eq!(slots[0].from_width, 140.);
        assert_eq!(slots[0].snapshot.caption, "Home");
        assert_eq!(slots[0].snapshot.icon, PageIcon::Globe);
        assert!(!slots[0].snapshot.selected);
        assert_eq!(slots[1].page, 2);
        assert_eq!(slots[1].width, 35.);
        assert_eq!(slots[1].from_width, 140.);
        assert_eq!(slots[1].snapshot.caption, "Docs");
        assert_eq!(slots[1].snapshot.icon, PageIcon::Favicon(favicon.clone()));
        assert!(slots[1].snapshot.selected);

        // Once both collapses finish, snapshots are reclaimed and idle stops.
        let done = close1 + SLIDE;
        let (_, slots) = strip.layout(&[3], None, 140., after_close2, done);
        assert!(slots.is_empty());
        assert!(strip.closing_snapshots.is_empty());
        assert!(!strip.active(done));
    }

    #[test]
    fn a_dragged_tab_follows_the_pointer_and_settles_from_there() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        strip.layout(&[1, 2], None, 100., blank, now);
        let (placed, _) = strip.layout(&[2, 1], Some((1, 80.)), 100., blank, now);
        assert_eq!(placed[1].left, 80.);
        let (placed, _) = strip.layout(&[1, 2], None, 100., blank, now);
        assert_eq!(placed[0].left, 80., "slides back from where it was dropped");
        let (placed, _) = strip.layout(&[1, 2], None, 100., blank, now + SLIDE / 2);
        assert_eq!(placed[0].left, 80. * 0.25);
    }

    #[test]
    fn a_dropped_order_holds_until_chromium_reports_it() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        strip.layout(&[1, 2], None, 100., blank, now);
        strip.layout(&[2, 1], Some((1, 80.)), 100., blank, now);
        strip.hold(vec![2, 1], now);
        assert_eq!(strip.shown_order(&[1, 2], now), [2, 1]);
        // Released in its drop slot, the tab slides there from the pointer.
        let (placed, _) = strip.layout(&[2, 1], None, 100., blank, now);
        assert_eq!(placed[1].left, 80.);
        let (placed, _) = strip.layout(&[2, 1], None, 100., blank, now + SLIDE);
        assert_eq!(placed[1].left, 103.);
        assert_eq!(strip.shown_order(&[2, 1], now), [2, 1]);
        assert!(strip.held.is_none(), "Chromium's order arrived");
        strip.hold(vec![2, 1], now);
        assert_eq!(strip.shown_order(&[1, 2], now + COMMIT_HOLD), [1, 2]);
        strip.hold(vec![2, 1], now);
        assert_eq!(strip.shown_order(&[1, 2, 3], now), [1, 2, 3], "a new tab ends the hold");
    }

    #[test]
    fn an_older_touch_deadline_preserves_the_new_close_and_cannot_restore_a_removed_strip() {
        let owner = gpui::EntityId::from(101);
        let pane = 9;
        let now = Instant::now();
        let close = |at| {
            super::with_strip(owner, pane, |strip| {
                strip.layout(&[1, 2, 3], None, 100., blank, at);
                strip.request_close(100., true, at).unwrap()
            })
        };
        let old = close(now);
        let new = close(now + SLIDE);
        assert!(super::touch_deadline_elapsed(owner, pane, old, false, old).is_none());
        assert_eq!(super::with_strip(owner, pane, |s| s.motion.touch_deadline()), Some(new));
        super::retain(owner, |_| false);
        assert!(super::touch_deadline_elapsed(owner, pane, new, false, new).is_none());
        assert!(super::STRIPS.with_borrow(|strips| !strips.contains_key(&(owner, pane))));
    }

    #[test]
    fn pointer_close_mode_holds_within_margin_waits_on_exit_and_ends_on_outside_press() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        let pages = [1, 2, 3, 4];
        strip.layout(&pages, None, 100., blank, now);
        assert!(!strip.in_close_mode());
        assert!(strip.request_close(100., false, now).is_none());
        assert!(strip.in_close_mode());
        // Closing middle tab 2 keeps the remaining 3 tabs at 100 pt so tab 3's ×
        // slides under the stationary pointer.
        let remaining = [1, 3, 4];
        assert_eq!(strip.constrain(600., &remaining, now), 309.);
        strip.layout(&remaining, None, 100., blank, now);
        let settled = now + SLIDE;
        strip.layout(&remaining, None, 100., blank, settled);
        assert_eq!(strip.constrain(600., &remaining, settled), 309.);

        // Pointer stays inside strip + 60×40 margin: widths remain held.
        assert!(!strip.pointer(true, false, settled));
        assert!(!strip.waiting());
        assert_eq!(strip.constrain(600., &remaining, settled + Duration::from_secs(5)), 309.);

        // Leaving the margin starts the 300 ms countdown and keeps active() true.
        let left_at = settled + Duration::from_secs(5);
        assert!(!strip.pointer(false, false, left_at));
        assert!(strip.waiting());
        assert!(strip.active(left_at));
        // Returning inside before 300 ms cancels exit.
        assert!(!strip.pointer(true, false, left_at + Duration::from_millis(150)));
        assert!(!strip.waiting());
        assert_eq!(strip.constrain(600., &remaining, left_at + Duration::from_millis(500)), 309.);

        // Leaving again and waiting 300 ms releases widths on constrain without extra frame delay.
        let left_again = left_at + Duration::from_millis(600);
        assert!(!strip.pointer(false, false, left_again));
        let exit = left_again + crate::tab_motion::CLOSE_EXIT;
        assert_eq!(strip.constrain(600., &remaining, exit), 600.);
        assert!(!strip.in_close_mode());
        strip.layout(&remaining, None, 197., blank, exit);
        strip.layout(&remaining, None, 197., blank, exit + SLIDE);
        assert!(!strip.active(exit + SLIDE));

        // Pressing outside the margin exits close mode immediately (0 ms).
        let restart = exit + SLIDE * 2;
        assert!(strip.request_close(197., false, restart).is_none());
        assert!(strip.in_close_mode());
        assert!(strip.pointer(false, true, restart));
        assert!(!strip.in_close_mode());
        assert_eq!(strip.constrain(800., &remaining, restart), 800.);
    }

    #[test]
    fn animated_width_keeps_collapsing_tabs_visible_and_ignores_dragged_tab() {
        let placed = vec![
            Placed { page: 1, left: 0., width: 100. },
            Placed { page: 2, left: 260., width: 100. },
        ];
        let closing = vec![ClosingSlot {
            page: 3,
            left: 206.,
            width: 80.,
            from_width: 100.,
            collapsed: 0.2,
            snapshot: PageSnapshot::default(),
        }];
        assert_eq!(animated_width(&placed, &closing, None), 363.);
        assert!((animated_width(&placed, &closing, Some(2)) - (206. + 80. + 3. * 0.8)).abs() < 1e-4);
    }

    #[test]
    fn trailing_close_shrinks_row_and_animated_width_without_gap_snap() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        strip.layout(&[1, 2], None, 100., blank, now);

        let close = now + SLIDE;
        let (placed0, closing0) = strip.layout(&[1], None, 100., blank, close);
        assert_eq!(animated_width(&placed0, &closing0, None), 206.);
        assert_eq!(row_width(&placed0, &closing0), 206.);

        let (placed_mid, closing_mid) = strip.layout(&[1], None, 100., blank, close + SLIDE / 2);
        let expected_mid = 103. + 25. + 3. * 0.25;
        assert!((animated_width(&placed_mid, &closing_mid, None) - expected_mid).abs() < 1e-4);
        assert!((row_width(&placed_mid, &closing_mid) - expected_mid).abs() < 1e-4);

        let near_end = close + SLIDE - Duration::from_millis(1);
        let (placed_end, closing_end) = strip.layout(&[1], None, 100., blank, near_end);
        let (placed_done, closing_done) = strip.layout(&[1], None, 100., blank, close + SLIDE);
        assert!(closing_done.is_empty());
        assert_eq!(animated_width(&placed_done, &closing_done, None), 103.);
        assert_eq!(row_width(&placed_done, &closing_done), 103.);
        // Trailing gap collapses smoothly with the slot rather than snapping 3 pt on the final frame.
        assert!((animated_width(&placed_end, &closing_end, None) - 103.).abs() < 0.05);
        assert!((row_width(&placed_end, &closing_end) - 103.).abs() < 0.05);
    }

    #[test]
    fn row_width_tracks_open_and_close_mode_exit_and_ignores_drag_slide() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        let (placed, closing) = strip.layout(&[1, 2], None, 240., blank, now);
        assert_eq!(row_width(&placed, &closing), 486.);

        // Opening a third tab grows row_width from 16 pt rather than teleporting to 600 pt.
        let open = now + SLIDE;
        let (placed_open0, closing_open0) = strip.layout(&[1, 2, 3], None, 197., blank, open);
        assert_eq!(row_width(&placed_open0, &closing_open0), 243. + 243. + 19.);
        let (placed_open1, closing_open1) =
            strip.layout(&[1, 2, 3], None, 197., blank, open + SLIDE);
        assert_eq!(row_width(&placed_open1, &closing_open1), 600.);

        // Dragging the rightmost tab left or releasing it mid-slide keeps row_width steady.
        let drag = open + SLIDE * 2;
        let (placed_drag, closing_drag) =
            strip.layout(&[1, 2, 3], Some((3, 120.)), 197., blank, drag);
        assert_eq!(row_width(&placed_drag, &closing_drag), 600.);
        let (placed_release, closing_release) = strip.layout(&[1, 2, 3], None, 197., blank, drag);
        assert_eq!(placed_release[2].left, 120.);
        assert_eq!(row_width(&placed_release, &closing_release), 600.);

        // Close-mode exit widens tabs gradually instead of jumping `+` immediately.
        let mut narrow = PageStrip::default();
        narrow.layout(&[1, 2, 3, 4], None, 100., blank, now);
        narrow.request_close(100., false, now);
        let close_middle = now + SLIDE;
        narrow.prepare_close(&[1, 3, 4], close_middle);
        narrow.layout(&[1, 3, 4], None, 100., blank, close_middle);
        let settled = close_middle + SLIDE;
        narrow.layout(&[1, 3, 4], None, 100., blank, settled);
        assert!(narrow.pointer(false, true, settled));
        let (placed_w0, closing_w0) = narrow.layout(&[1, 3, 4], None, 197., blank, settled);
        assert_eq!(row_width(&placed_w0, &closing_w0), 309.);
        let (placed_wmid, closing_wmid) =
            narrow.layout(&[1, 3, 4], None, 197., blank, settled + SLIDE / 2);
        let expected_mid = 3. * (100. + (197. - 100.) * 0.75 + 3.);
        assert!((row_width(&placed_wmid, &closing_wmid) - expected_mid).abs() < 1e-3);
        let (placed_w1, closing_w1) =
            narrow.layout(&[1, 3, 4], None, 197., blank, settled + SLIDE);
        assert_eq!(row_width(&placed_w1, &closing_w1), 600.);

        // A settled container resize outside close mode updates immediately without 200 ms lag.
        let (placed_resized, closing_resized) =
            narrow.layout(&[1, 3, 4], None, 150., blank, settled + SLIDE * 2);
        assert_eq!(row_width(&placed_resized, &closing_resized), 3. * 153.);
    }

    #[test]
    fn animated_scroll_limit_keeps_scrolled_overflow_close_visible() {
        let mut strip = PageStrip::default();
        let now = Instant::now();
        let ten: Vec<u64> = (1..=10).collect();
        let nine: Vec<u64> = (1..=9).collect();
        let viewport = 544.;
        strip.layout(&ten, None, 64., blank, now);

        // Settled 10 tabs: content = 667, limit = 123. Closing tab 10 settles to 9 tabs (content = 600, limit = 56).
        let settled_nine_content = 9. * 67. - 3.;
        let close = now + SLIDE;
        let (placed0, closing0) = strip.layout(&nine, None, 64., blank, close);
        let limit0 = animated_scroll_limit(
            settled_nine_content,
            row_width(&placed0, &closing0),
            viewport,
        );
        assert_eq!(limit0, 123., "frame 0 must not snap scroll left and hide the closing tab");
        assert!(closing0[0].left - limit0 < viewport);

        let (placed_mid, closing_mid) = strip.layout(&nine, None, 64., blank, close + SLIDE / 2);
        let limit_mid = animated_scroll_limit(
            settled_nine_content,
            row_width(&placed_mid, &closing_mid),
            viewport,
        );
        assert_eq!(limit_mid, 72.75);
        assert!(closing_mid[0].left - limit_mid < viewport);

        let near_end = close + SLIDE - Duration::from_millis(1);
        let (placed_end, closing_end) = strip.layout(&nine, None, 64., blank, near_end);
        let limit_end = animated_scroll_limit(
            settled_nine_content,
            row_width(&placed_end, &closing_end),
            viewport,
        );
        assert!((limit_end - 56.).abs() < 0.05);

        let (placed_done, closing_done) = strip.layout(&nine, None, 64., blank, close + SLIDE);
        let limit_done = animated_scroll_limit(
            settled_nine_content,
            row_width(&placed_done, &closing_done),
            viewport,
        );
        assert_eq!(limit_done, 56.);
    }

    #[test]
    fn a_dragged_tab_near_an_end_scrolls_that_way() {
        assert_eq!(autoscroll_direction(10., 400.), -1.);
        assert_eq!(autoscroll_direction(200., 400.), 0.);
        assert_eq!(autoscroll_direction(390., 400.), 1.);
    }
}
