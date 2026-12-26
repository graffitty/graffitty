//! TerminalTabBar.present_tabs: with multi-monitor subtabs, the strip shows
//! one tab per family (its last shown member), numbered by family, and
//! dragging it reorders whole families.
use std::collections::BTreeMap;

use graffitty_workspace_core::state::Subtabs;

/// One strip tab: the tab it shows and its number ("3", or "3₂" for a
/// subtab).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StripTab {
    pub(crate) id: u64,
    pub(crate) ordinal: String,
    /// It belongs to a subtab family: its tooltip leads with the number.
    pub(crate) family: bool,
}

/// One slot of the strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum StripSlot {
    Tab(u64),
    /// A family's empty Main View: the family's first tab and the slot.
    Empty(u64, usize),
}

impl StripSlot {
    /// The tab that stands for it: itself, or its family's first tab.
    pub(crate) fn anchor(self) -> u64 {
        match self {
            Self::Tab(id) | Self::Empty(id, _) => id,
        }
    }
}

/// `tabs` with each empty slot in its family's place, after the family's own
/// tabs. Outside families there is no place for them, so they come last.
pub(crate) fn place_empty(tabs: &[u64], empty: &[(u64, usize)], subtabs: Option<&Subtabs>) -> Vec<StripSlot> {
    let family = |id| subtabs.and_then(|layout| layout.address(id)).map(|(family, _)| family);
    let mut slots: Vec<_> = tabs.iter().map(|&id| StripSlot::Tab(id)).collect();
    for &(anchor, slot) in empty {
        let own = family(anchor);
        let at = own.and_then(|own| slots.iter().rposition(|slot| family(slot.anchor()).is_some_and(|other| other <= own)).map(|i| i + 1)
            .or_else(|| slots.iter().all(|slot| family(slot.anchor()).is_some()).then_some(0)));
        slots.insert(at.unwrap_or(slots.len()), StripSlot::Empty(anchor, slot));
    }
    slots
}

/// The first tab at or after strip `index` (None: at the end).
pub(crate) fn tab_from(slots: &[StripSlot], index: usize) -> Option<u64> {
    slots.iter().skip(index).find_map(|slot| match slot {
        StripSlot::Tab(id) => Some(*id),
        StripSlot::Empty(..) => None,
    })
}

/// The slot `step` away from `shown`, around the ends.
pub(crate) fn step(slots: &[StripSlot], shown: Option<StripSlot>, forward: bool) -> Option<StripSlot> {
    let count = slots.len();
    let at = slots.iter().position(|slot| Some(*slot) == shown)?;
    Some(slots[(at + if forward { 1 } else { count - 1 }) % count])
}

/// SubtabView.label: the family number and the slot number in subscript.
pub(crate) fn label(family: usize, slot: usize) -> String {
    let mut label = (family + 1).to_string();
    for digit in (slot + 1).to_string().bytes() {
        label.push(char::from_u32('₀' as u32 + u32::from(digit - b'0')).unwrap());
    }
    label
}

/// TerminalTabBar.present_tabs over `order`: each family shows one tab,
/// the member last active in it (`remembered`, keyed by the family's first
/// member) or else its first listed member. `monitor` windows always number
/// with the slot.
pub(crate) fn present(
    order: &[u64],
    subtabs: Option<&Subtabs>,
    active: Option<u64>,
    monitor: bool,
    remembered: &mut BTreeMap<u64, u64>,
) -> Vec<StripTab> {
    let mut shown: Vec<(StripTab, Option<usize>)> = Vec::new();
    let mut indices = BTreeMap::new();
    for (i, &id) in order.iter().enumerate() {
        let address = subtabs.and_then(|layout| {
            let (family, slot) = layout.address(id)?;
            Some((family, slot, &layout.families[family]))
        });
        let Some((family, slot, row)) = address else {
            shown.push((StripTab { id, ordinal: (i + 1).to_string(), family: false }, None));
            continue;
        };
        let ordinal = if monitor || slot > 0 || row.iter().skip(1).any(Option::is_some) {
            label(family, slot)
        } else {
            (family + 1).to_string()
        };
        let tab = StripTab { id, ordinal, family: true };
        let key = row.iter().copied().flatten().next().unwrap_or(id);
        if active == Some(id) {
            remembered.insert(key, id);
        }
        if let Some(&at) = indices.get(&key) {
            if remembered.get(&key) == Some(&id) {
                shown[at] = (tab, Some(family));
            }
            continue;
        }
        indices.insert(key, shown.len());
        shown.push((tab, Some(family)));
    }
    if !shown.is_empty() && shown.iter().all(|(_, family)| family.is_some()) {
        shown.sort_by_key(|(_, family)| *family);
    }
    shown.into_iter().map(|(tab, _)| tab).collect()
}

/// TerminalTabBar._move_tab: the order of every tab after moving `source`'s
/// family to `target`'s; None when they share a family or have none.
pub(crate) fn reorder_families(subtabs: &Subtabs, source: u64, target: u64) -> Option<Vec<u64>> {
    let (from, _) = subtabs.address(source)?;
    let (to, _) = subtabs.address(target)?;
    if from == to {
        return None;
    }
    let mut rows = subtabs.families.clone();
    let moving = rows.remove(from);
    rows.insert(to, moving);
    Some(rows.into_iter().flatten().flatten().collect())
}

/// A family reorder in flight: Graffitty retries it up to three times while
/// the server reports a revision conflict and the families stay as they
/// were.
pub(crate) struct FamilyReorder {
    pub(crate) ticket: u64,
    pub(crate) attempt: u8,
    pub(crate) families: Vec<Vec<Option<u64>>>,
    pub(crate) order: Vec<u64>,
}

/// Whether a refused family reorder is sent again (TerminalTabBar._move_tab).
pub(crate) fn retries(error: &str, attempt: u8, families_unchanged: bool) -> bool {
    families_unchanged && attempt < 2 && error.starts_with("Workspace revision conflict:")
}

#[cfg(test)]
mod tests {
    use super::{label, present, reorder_families, retries, StripSlot, place_empty, step, tab_from};
    use graffitty_workspace_core::state::Subtabs;
    use std::collections::BTreeMap;

    fn subtabs(families: Vec<Vec<Option<u64>>>) -> Subtabs {
        Subtabs { positions: vec![[0, 0, 10, 10], [10, 0, 10, 10]], families }
    }

    #[test]
    fn empty_subtabs_keep_their_familys_place() {
        use StripSlot::{Empty, Tab};
        let layout = Subtabs { positions: vec![[0, 0, 1, 1], [1, 0, 1, 1]], families: vec![vec![Some(1), None], vec![Some(2), Some(3)], vec![Some(4), None]] };
        // The second monitor's window: only the middle family has a tab there.
        let slots = place_empty(&[3], &[(1, 1), (4, 1)], Some(&layout));
        assert_eq!(slots, [Empty(1, 1), Tab(3), Empty(4, 1)]);
        assert_eq!(tab_from(&slots, 0), Some(3));
        assert_eq!(tab_from(&slots, 2), None);
        // The keyboard goes through the empty ones, and leaves them again.
        assert_eq!(step(&slots, Some(Tab(3)), true), Some(Empty(4, 1)));
        assert_eq!(step(&slots, Some(Empty(4, 1)), true), Some(Empty(1, 1)));
        assert_eq!(step(&slots, Some(Empty(1, 1)), false), Some(Empty(4, 1)));
        assert_eq!(step(&slots, None, true), None);
        // An ordinary window lists every tab, then its chosen empty subtab.
        assert_eq!(place_empty(&[1, 2, 3, 4], &[(1, 1)], Some(&layout)), [Tab(1), Empty(1, 1), Tab(2), Tab(3), Tab(4)]);
        assert_eq!(place_empty(&[7, 8], &[], None), [Tab(7), Tab(8)]);
    }

    #[test]
    fn a_family_shows_its_last_active_member_under_one_number() {
        let layout = subtabs(vec![vec![Some(1), Some(2)], vec![Some(3)]]);
        let mut remembered = BTreeMap::new();
        let tabs = present(&[1, 2, 3], Some(&layout), Some(1), false, &mut remembered);
        let shown: Vec<_> = tabs.iter().map(|t| (t.id, t.ordinal.as_str())).collect();
        assert_eq!(shown, [(1, "1₁"), (3, "2")]);
        // The second member was shown last: it stays when another family is active.
        present(&[1, 2, 3], Some(&layout), Some(2), false, &mut remembered);
        let tabs = present(&[1, 2, 3], Some(&layout), Some(3), false, &mut remembered);
        assert_eq!(tabs[0].id, 2);
        assert_eq!(tabs[0].ordinal, "1₂");
    }

    #[test]
    fn tabs_without_subtabs_number_in_order() {
        let tabs = present(&[5, 7], None, Some(7), false, &mut BTreeMap::new());
        assert_eq!(tabs.iter().map(|t| t.ordinal.as_str()).collect::<Vec<_>>(), ["1", "2"]);
        assert!(tabs.iter().all(|t| !t.family));
    }

    #[test]
    fn monitor_windows_number_with_the_slot() {
        let layout = subtabs(vec![vec![Some(1), Some(2)], vec![None, Some(3)]]);
        let tabs = present(&[2, 3], Some(&layout), None, true, &mut BTreeMap::new());
        assert_eq!(tabs.iter().map(|t| t.ordinal.as_str()).collect::<Vec<_>>(), ["1₂", "2₂"]);
        assert_eq!(label(9, 10), "10₁₁");
    }

    #[test]
    fn families_move_whole_and_conflicts_retry_twice() {
        let layout = subtabs(vec![vec![Some(1), Some(2)], vec![Some(3)]]);
        assert_eq!(reorder_families(&layout, 3, 2), Some(vec![3, 1, 2]));
        assert_eq!(reorder_families(&layout, 1, 2), None);
        assert!(retries("Workspace revision conflict: 4 != 5", 0, true));
        assert!(!retries("Workspace revision conflict: 4 != 5", 2, true));
        assert!(!retries("Workspace revision conflict: 4 != 5", 0, false));
        assert!(!retries("Unknown tab", 0, true));
    }

    /// Ordinal and family-reorder rules: single-window mode omits subscripts for lone
    /// slot-1 families (`"1"`) while showing subscripts for multi-slot (`"2₁"`) or
    /// slot-2-only (`"3₂"`) families; monitor mode always numbers with slot
    /// subscripts; dragging a secondary-slot tab reorders the whole family and
    /// dragging back restores order.
    #[test]
    fn single_window_vs_monitor_ordinals_and_secondary_family_reorder_round_trip() {
        let layout = subtabs(vec![
            vec![Some(10), None],
            vec![Some(20), Some(21)],
            vec![None, Some(31)],
        ]);
        let mut remembered = BTreeMap::new();
        let single = present(&[10, 20, 21, 31], Some(&layout), Some(10), false, &mut remembered);
        let single_shown: Vec<_> = single.iter().map(|t| (t.id, t.ordinal.as_str(), t.family)).collect();
        assert_eq!(single_shown, [(10, "1", true), (20, "2₁", true), (31, "3₂", true)]);

        let monitor_primary = present(&[10, 20], Some(&layout), Some(10), true, &mut BTreeMap::new());
        assert_eq!(
            monitor_primary.iter().map(|t| (t.id, t.ordinal.as_str())).collect::<Vec<_>>(),
            [(10, "1₁"), (20, "2₁")],
        );

        // Moving family 2 (via its secondary member 21) ahead of family 0 moves both 20 and 21.
        let moved = reorder_families(&layout, 21, 10).unwrap();
        assert_eq!(moved, vec![20, 21, 10, 31]);
        let reordered = subtabs(vec![
            vec![Some(20), Some(21)],
            vec![Some(10), None],
            vec![None, Some(31)],
        ]);
        // Moving family 0 back via primary member 20 restores exact original order.
        assert_eq!(reorder_families(&reordered, 20, 10), Some(vec![10, 20, 21, 31]));
    }
}
