//! Stable per-tab authored view slot assignment for 3D worlds (Snowy Hill, Bistro).
//!
//! Matches Godot's `TerminalWorld` place ownership policy:
//! - Each open tab keeps its assigned slot across tab reorders and unrelated closes.
//! - Closing a tab that owns an authored place returns that place to the free pool;
//!   the next newly opened tab takes the earliest available place.
//! - Tabs opened while every authored place is already owned receive a stable copy
//!   slot (`owned == false`) instead of stealing or freeing another tab's place.

use std::collections::{BTreeMap, BTreeSet};

/// One tab's assigned view slot in a 3D world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewSlot {
    /// Zero-based authored place rank (`0..place_count`).
    pub index: usize,
    /// `true` when this tab owns the authored place exclusively; `false` for
    /// overflow copies created while all authored places were occupied.
    pub owned: bool,
}

/// Framework-independent slot tracker keyed by stable tab identity `Id`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabViewSlots<Id: Ord + Copy> {
    place_count: usize,
    slots: BTreeMap<Id, ViewSlot>,
    next_copy: usize,
}

impl<Id: Ord + Copy> TabViewSlots<Id> {
    /// Create a tracker for a world with `place_count` authored destinations.
    pub fn new(place_count: usize) -> Self {
        Self {
            place_count,
            slots: BTreeMap::new(),
            next_copy: 0,
        }
    }

    /// Reconcile assigned slots against the currently open tab IDs (in tab order).
    ///
    /// Existing open tabs keep their slots even if reordered. Closed tabs are
    /// removed, returning any owned places to the pool. Newly opened tabs claim
    /// the lowest-index unowned place, or a stable overflow copy slot when all
    /// authored places are occupied.
    pub fn sync(&mut self, open_tabs: &[Id]) {
        if self.place_count == 0 {
            self.slots.clear();
            return;
        }
        let open: BTreeSet<Id> = open_tabs.iter().copied().collect();
        self.slots.retain(|id, _| open.contains(id));

        for &id in open_tabs {
            if self.slots.contains_key(&id) {
                continue;
            }
            if let Some(free) = (0..self.place_count)
                .find(|&idx| !self.slots.values().any(|s| s.owned && s.index == idx))
            {
                self.slots.insert(
                    id,
                    ViewSlot {
                        index: free,
                        owned: true,
                    },
                );
            } else {
                let copy_index = self.next_copy % self.place_count;
                self.next_copy = self.next_copy.wrapping_add(1);
                self.slots.insert(
                    id,
                    ViewSlot {
                        index: copy_index,
                        owned: false,
                    },
                );
            }
        }
    }

    /// Assigned slot for `tab`, if open and tracked.
    pub fn slot(&self, tab: Id) -> Option<ViewSlot> {
        self.slots.get(&tab).copied()
    }

    /// Resolve `tab` to a concrete authored destination index using `order`
    /// (for example `LandscapeSettings::ordered_space_indices(10)` or `0..9`).
    pub fn space_for(&self, tab: Option<Id>, order: &[usize]) -> usize {
        if order.is_empty() {
            return 0;
        }
        let rank = tab
            .and_then(|id| self.slots.get(&id))
            .map_or(0, |slot| slot.index);
        order[rank % order.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_keep_places_across_close_and_reorder_and_reuse_freed_slot() {
        let mut slots = TabViewSlots::new(10);
        let order: Vec<usize> = (0..10).collect();

        // Open [a, b, c] -> owned places [0, 1, 2].
        slots.sync(&[10u64, 20, 30]);
        assert_eq!(slots.slot(10), Some(ViewSlot { index: 0, owned: true }));
        assert_eq!(slots.slot(20), Some(ViewSlot { index: 1, owned: true }));
        assert_eq!(slots.slot(30), Some(ViewSlot { index: 2, owned: true }));

        // Reordering tabs must not move any tab's destination.
        slots.sync(&[30, 10, 20]);
        assert_eq!(slots.space_for(Some(10), &order), 0);
        assert_eq!(slots.space_for(Some(20), &order), 1);
        assert_eq!(slots.space_for(Some(30), &order), 2);

        // Closing the first tab keeps remaining tabs fixed on 1 and 2.
        slots.sync(&[30, 20]);
        assert_eq!(slots.slot(10), None);
        assert_eq!(slots.space_for(Some(20), &order), 1);
        assert_eq!(slots.space_for(Some(30), &order), 2);

        // The next newly opened tab claims the freed place 0.
        slots.sync(&[30, 20, 40]);
        assert_eq!(slots.slot(40), Some(ViewSlot { index: 0, owned: true }));
        assert_eq!(slots.space_for(Some(20), &order), 1);
        assert_eq!(slots.space_for(Some(30), &order), 2);
        assert_eq!(slots.space_for(Some(40), &order), 0);
    }

    #[test]
    fn freed_places_are_reassigned_in_ascending_order() {
        let mut slots = TabViewSlots::new(9);
        slots.sync(&[1u64, 2, 3, 4]);
        // Close tabs on places 1 and 3.
        slots.sync(&[1, 3]);
        assert_eq!(slots.slot(1), Some(ViewSlot { index: 0, owned: true }));
        assert_eq!(slots.slot(3), Some(ViewSlot { index: 2, owned: true }));

        // New tabs take place 1, then 3, then 4.
        slots.sync(&[1, 3, 5, 6, 7]);
        assert_eq!(slots.slot(5), Some(ViewSlot { index: 1, owned: true }));
        assert_eq!(slots.slot(6), Some(ViewSlot { index: 3, owned: true }));
        assert_eq!(slots.slot(7), Some(ViewSlot { index: 4, owned: true }));
    }

    #[test]
    fn overflow_tabs_receive_copy_slots_without_stealing_or_freeing_owned_places() {
        let mut slots = TabViewSlots::new(10);
        let initial: Vec<u64> = (1..=10).collect();
        slots.sync(&initial);
        for i in 0..10 {
            assert_eq!(
                slots.slot((i + 1) as u64),
                Some(ViewSlot {
                    index: i,
                    owned: true
                })
            );
        }

        // 11th tab gets an unowned copy slot rather than claiming ownership of place 0.
        let mut with_eleventh = initial.clone();
        with_eleventh.push(11);
        slots.sync(&with_eleventh);
        assert_eq!(slots.slot(11), Some(ViewSlot { index: 0, owned: false }));
        assert_eq!(slots.slot(1), Some(ViewSlot { index: 0, owned: true }));

        // Closing the 11th copy tab must not free place 0; a 12th tab also gets a copy.
        slots.sync(&initial);
        let mut with_twelfth = initial.clone();
        with_twelfth.push(12);
        slots.sync(&with_twelfth);
        assert_eq!(slots.slot(12), Some(ViewSlot { index: 1, owned: false }));
        assert_eq!(slots.slot(1), Some(ViewSlot { index: 0, owned: true }));

        // Closing tab 1 frees owned place 0 while tab 12 keeps its copy slot;
        // tab 13 then claims owned place 0.
        let mut without_first: Vec<u64> = (2..=10).collect();
        without_first.push(12);
        slots.sync(&without_first);
        assert_eq!(slots.slot(12), Some(ViewSlot { index: 1, owned: false }));
        without_first.push(13);
        slots.sync(&without_first);
        assert_eq!(slots.slot(13), Some(ViewSlot { index: 0, owned: true }));
        assert_eq!(slots.slot(12), Some(ViewSlot { index: 1, owned: false }));
    }

    #[test]
    fn custom_surface_order_maps_stable_slot_ranks() {
        let mut slots = TabViewSlots::new(4);
        slots.sync(&[100u64, 200, 300]);
        let order = [2, 0, 1, 3];
        assert_eq!(slots.space_for(Some(100), &order), 2);
        assert_eq!(slots.space_for(Some(200), &order), 0);
        assert_eq!(slots.space_for(Some(300), &order), 1);
        // Closing tab 100 leaves 200 on space 0 and 300 on space 1.
        slots.sync(&[300, 200]);
        assert_eq!(slots.space_for(Some(200), &order), 0);
        assert_eq!(slots.space_for(Some(300), &order), 1);
        // Unknown or missing active tab falls back cleanly to order[0].
        assert_eq!(slots.space_for(None, &order), 2);
        assert_eq!(slots.space_for(Some(999), &order), 2);
    }
}

/// A server session keeps its authored place across tab changes and reconnects.
/// Godot assigns places in the order each server first lists its sessions.
#[derive(Default)]
pub struct SessionPlaces {
    servers: BTreeMap<std::path::PathBuf, BTreeMap<String, usize>>,
    count: usize,
}

impl SessionPlaces {
    pub fn resolve<'a>(
        &mut self,
        server: &std::path::Path,
        sessions: impl Iterator<Item = &'a str>,
        current: &str,
        places: usize,
    ) -> Option<usize> {
        if places == 0 {
            return None;
        }
        if !self.servers.contains_key(server) {
            self.servers.insert(server.to_owned(), BTreeMap::new());
        }
        let ids = self.servers.get_mut(server)?;
        for id in sessions.filter(|s| !s.is_empty()) {
            if !ids.contains_key(id) {
                ids.insert(id.to_owned(), self.count % places);
                self.count += 1;
            }
        }
        ids.get(current).copied()
    }
}

#[test]
fn session_places_survive_reordering_and_scope_ids_by_server() {
    let mut seats = SessionPlaces::default();
    let mut resolve = |server: &str, ids: &[&str], current: &str| {
        seats.resolve(server.as_ref(), ids.iter().copied(), current, 3)
    };
    assert_eq!(resolve("a", &["one", "two"], "two"), Some(1));
    assert_eq!(resolve("a", &["two", "one"], "one"), Some(0));
    assert_eq!(resolve("a", &[], "two"), Some(1));
    assert_eq!(resolve("b", &["one"], "one"), Some(2));
    assert_eq!(resolve("a", &["three"], "three"), Some(0));
    assert_eq!(resolve("a", &[], "missing"), None);
}
