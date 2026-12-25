use std::collections::HashMap;
use std::time::Instant;

#[derive(Default)]
pub(crate) struct TabDrag {
    pub(crate) target: Option<u64>,
    /// Where the strip tab was grabbed, from its top-left.
    pub(crate) grab: [f32; 2],
    /// Dragged off the strip: its slot closes and no neighbour makes room.
    pub(crate) away: bool,
    slides: HashMap<u64, Slide>,
    /// The slot stride (tab width plus gap) of the last update.
    stride: f32,
}

struct Slide {
    from: f32,
    to: f32,
    start: Instant,
}

impl Slide {
    fn offset(&self, now: Instant) -> f32 {
        let remaining = (1. - now.duration_since(self.start).as_secs_f32() / 0.2).max(0.);
        self.to + (self.from - self.to) * remaining * remaining
    }
}

impl TabDrag {
    // Compare the pointer with settled slots so a moving tab cannot move its own target.
    pub(crate) fn update(&mut self, order: &[u64], dragged: u64, x: f32, width: f32, now: Instant) {
        let Some(source) = order.iter().position(|&id| id == dragged) else {
            return;
        };
        self.away = false;
        let gap = self
            .target
            .and_then(|id| order.iter().position(|t| *t == id))
            .unwrap_or(source);
        let stride = width + graffitty_scene_core::tab_strip::TAB_GAP;
        self.stride = stride;
        let next = graffitty_scene_core::tab_strip::drop_slot(
            x,
            order.len().saturating_sub(1),
            width,
            Some(gap),
        )
        .index
        .min(order.len() - 1);
        self.target = Some(order[next]);
        for (i, &id) in order.iter().enumerate() {
            let to = if source < i && i <= next {
                -stride
            } else if next <= i && i < source {
                stride
            } else {
                0.
            };
            if self.slides.get(&id).map_or(0., |s| s.to) != to {
                let from = self.offset(id, now);
                self.slides.insert(
                    id,
                    Slide {
                        from,
                        to,
                        start: now,
                    },
                );
            }
        }
    }

    /// The dragged tab left the strip: the others return to their own slots
    /// while its slot closes.
    pub(crate) fn leave(&mut self, now: Instant) {
        if std::mem::replace(&mut self.away, true) {
            return;
        }
        self.target = None;
        let ids: Vec<u64> = self.slides.keys().copied().collect();
        for id in ids {
            let from = self.offset(id, now);
            self.slides.insert(id, Slide { from, to: 0., start: now });
        }
    }

    /// TabStrip.commit_drag: the released tab slides from `lifted` (its
    /// offset under the pointer) into the slot it was dropped on, and every
    /// tab holds the dropped order until the owner reorders the strip.
    pub(crate) fn settle(&mut self, order: &[u64], dropped: u64, lifted: f32, now: Instant) {
        let (Some(source), Some(target)) = (
            order.iter().position(|&id| id == dropped),
            self.target.and_then(|id| order.iter().position(|&t| t == id)),
        ) else {
            return;
        };
        let to = (target as f32 - source as f32) * self.stride;
        self.slides.insert(dropped, Slide { from: lifted, to, start: now });
    }

    pub(crate) fn offset(&self, id: u64, now: Instant) -> f32 {
        self.slides.get(&id).map_or(0., |s| s.offset(now))
    }

    pub(crate) fn animating(&self, now: Instant) -> bool {
        self.slides
            .values()
            .any(|s| now.duration_since(s.start).as_secs_f32() < 0.2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn neighbours_slide_and_reverse_from_their_current_position() {
        let order = [1, 2, 3];
        let mut drag = TabDrag::default();
        let now = Instant::now();
        drag.update(&order, 1, 155., 100., now);
        assert_eq!(drag.target, Some(1));
        drag.update(&order, 1, 183., 100., now);
        let halfway = now + Duration::from_millis(100);
        assert_eq!(drag.offset(2, halfway), -77.25);
        drag.update(&order, 1, 183., 100., halfway);
        assert_eq!(drag.target, Some(2));
        drag.update(&order, 1, 12., 100., halfway);
        assert_eq!(drag.target, Some(1));
        assert_eq!(drag.offset(2, halfway), -77.25);
        assert_eq!(drag.offset(2, halfway + Duration::from_millis(200)), 0.);
    }

    #[test]
    fn a_dropped_tab_slides_into_its_slot_and_stays_there() {
        let order = [1, 2, 3];
        let mut drag = TabDrag::default();
        let now = Instant::now();
        drag.update(&order, 1, 290., 100., now);
        assert_eq!(drag.target, Some(3));
        drag.settle(&order, 1, 230., now);
        assert_eq!(drag.offset(1, now), 230.);
        let later = now + Duration::from_secs(1);
        assert_eq!(drag.offset(1, later), 206.);
        assert_eq!(drag.offset(2, later), -103.);
        assert_eq!(drag.offset(3, later), -103.);
    }

    #[test]
    fn leaving_the_strip_gives_the_neighbours_their_slots_back() {
        let now = Instant::now();
        let mut drag = TabDrag::default();
        drag.update(&[1, 2, 3], 1, 290., 100., now);
        let left = now + Duration::from_secs(1);
        assert_eq!(drag.offset(2, left), -103.);
        drag.leave(left);
        assert!(drag.away && drag.target.is_none());
        assert_eq!(drag.offset(2, left), -103.);
        assert_eq!(drag.offset(2, left + Duration::from_millis(200)), 0.);
        // Back over the strip, they make room again.
        drag.update(&[1, 2, 3], 1, 290., 100., left + Duration::from_secs(1));
        assert!(!drag.away && drag.target.is_some());
    }
}
