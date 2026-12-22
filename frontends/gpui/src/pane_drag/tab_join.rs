//! A tab joining another window's tab lands as Godot previews it: its panes
//! keep their arrangement around the pointer, and hover and release share one
//! layout plan (TerminalApplication.preview_canvas_drop for a tab).
use graffitty_workspace_core::tiling::{Node, Proposal, Rect, TabLayout};
use std::collections::BTreeMap;

/// The carried tab's arranged panes, moved so their bounds' top-left sits
/// `grab` up and left of `point` (Godot's `_tab_drop_rectangles`).
pub(crate) fn placements(original: &BTreeMap<String, Rect>, point: [f32; 2], grab: [f32; 2]) -> BTreeMap<String, Rect> {
    let Some(bounds) = original.values().copied().reduce(union) else { return BTreeMap::new() };
    let offset = [point[0] - bounds[0] - grab[0], point[1] - bounds[1] - grab[1]];
    original.iter().map(|(key, r)| (key.clone(), [r[0] + offset[0], r[1] + offset[1], r[2], r[3]])).collect()
}

/// `destination` with every pane of `incoming` placed for a release at
/// `point` (WorkspaceView.preview_window_move with the carried tab's tree).
pub(crate) fn plan(destination: &TabLayout, tab: u64, area: Rect, incoming: &TabLayout, incoming_area: Rect,
    point: [f32; 2], grab: [f32; 2]) -> Option<Proposal> {
    let placed = placements(&incoming.clone().arrange(incoming_area), point, grab);
    let first = incoming.windows.first().and_then(|w| placed.get(&w.key)).copied()?;
    let mut base = destination.clone();
    if base.enabled {
        base.tiles = base.normalized_tiles();
    }
    let mut plan = base.preview_placements(tab, incoming.windows.clone(), first, area, point, &placed).ok()?;
    // The carried tab's focused pane stays focused (Godot's _merge_tab_preview).
    if plan.layout.window(&incoming.focused).is_some() {
        plan.layout.focused = incoming.focused.clone();
    }
    Some(plan)
}

/// Whether `plan` lands in Main View's tiles: a tiling layout, the pointer
/// inside its `area`. Its outlines are tiles then, else floating windows.
pub(crate) fn lands_tiled(plan: &Proposal, area: Rect) -> bool {
    plan.layout.enabled
        && plan.point[0] >= area[0] && plan.point[0] < area[0] + area[2]
        && plan.point[1] >= area[1] && plan.point[1] < area[1] + area[3]
}

/// What WorkspaceDropPreview draws, as (rectangle, incoming): the planned
/// tiles while the pointer is in a tiling Main area, then the incoming panes.
pub(crate) fn outlines(plan: &Proposal, area: Rect) -> Vec<(Rect, bool)> {
    let tiles = plan.layout.tiles.as_ref().filter(|_| lands_tiled(plan, area)).map(Node::keys).unwrap_or_default();
    let mut shown: Vec<_> = tiles.iter().filter(|key| !plan.incoming.contains(key))
        .filter_map(|key| Some((*plan.rectangles.get(key)?, false))).collect();
    shown.extend(plan.incoming.iter().filter_map(|key| Some((*plan.rectangles.get(key)?, true))));
    shown
}

/// The final layout once every carried pane is in the tab: the plan, if the
/// tab still holds exactly its panes (a layout edit cannot change membership).
pub(crate) fn finished(plan: &TabLayout, current: &TabLayout) -> Option<TabLayout> {
    let keys = |layout: &TabLayout| {
        let mut keys: Vec<_> = layout.windows.iter().map(|w| w.key.clone()).collect();
        keys.sort();
        keys
    };
    (keys(plan) == keys(current) && plan != current).then(|| plan.clone())
}

fn union(a: Rect, b: Rect) -> Rect {
    let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
    let (right, bottom) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [left, top, right - left, bottom - top]
}

#[cfg(test)]
mod tests {
    use super::*;
    use graffitty_workspace_core::tiling::Window;

    fn floating(keys: &[(&str, Rect)]) -> TabLayout {
        let mut layout = TabLayout::default();
        layout.enabled = false;
        layout.windows = keys.iter().map(|(key, rect)| Window::new(*key, *rect)).collect();
        layout.focused = keys[0].0.into();
        layout
    }

    #[test]
    fn placements_put_the_group_corner_at_the_grab() {
        let original = BTreeMap::from([("t1".into(), [100., 50., 200., 100.]), ("t2".into(), [320., 80., 100., 100.])]);
        let placed = placements(&original, [500., 400.], [20., 10.]);
        assert_eq!(placed["t1"], [480., 390., 200., 100.]);
        assert_eq!(placed["t2"], [700., 420., 100., 100.]);
        assert!(placements(&BTreeMap::new(), [0., 0.], [0., 0.]).is_empty());
    }

    #[test]
    fn a_floating_destination_keeps_the_carried_arrangement() {
        let destination = floating(&[("t1", [0., 0., 400., 300.])]);
        let incoming = floating(&[("t5", [10., 10., 300., 200.]), ("t6", [320., 10., 300., 200.])]);
        let area = [0., 0., 1280., 800.];
        let plan = plan(&destination, 1, area, &incoming, area, [600., 500.], [20., 16.]).unwrap();
        let keys: Vec<_> = plan.layout.windows.iter().map(|w| w.key.as_str()).collect();
        assert_eq!(keys, ["t1", "t5", "t6"]);
        assert_eq!(plan.layout.focused, "t5");
        let (a, b) = (plan.rectangles["t5"], plan.rectangles["t6"]);
        // The pair keeps its spacing and sizes.
        assert_eq!([b[0] - a[0], b[1] - a[1], a[2], b[2]], [310., 0., 300., 300.]);
        let outlines = outlines(&plan, area);
        assert_eq!(outlines.len(), 2);
        assert!(outlines.iter().all(|(_, incoming)| *incoming));
    }

    #[test]
    fn a_tiling_destination_shows_its_tiles_and_the_arrivals() {
        let mut destination = floating(&[("t1", [0., 0., 400., 300.])]);
        destination.enabled = true;
        let incoming = floating(&[("t5", [10., 10., 300., 200.])]);
        let area = [0., 0., 1280., 800.];
        let plan = plan(&destination, 1, area, &incoming, area, [1000., 400.], [20., 16.]).unwrap();
        let outlines = outlines(&plan, area);
        assert_eq!(outlines.iter().filter(|(_, incoming)| *incoming).count(), 1);
        assert_eq!(outlines.iter().filter(|(_, incoming)| !*incoming).count(), 1);
        // Outside the Main area only the arrivals are outlined.
        let outside = super::plan(&destination, 1, area, &incoming, area, [1400., 400.], [20., 16.]).unwrap();
        assert!(super::outlines(&outside, area).iter().all(|(_, incoming)| *incoming));
    }

    #[test]
    fn stashing_a_group_commits_the_preview_without_resizing_the_destination() {
        let mut destination = floating(&[("t1", [0., 0., 400., 300.])]);
        destination.enabled = true;
        let area = [0., 0., 1280., 800.];
        let previous = destination.arrange(area);
        let mut incoming = floating(&[("t5", [10., 10., 300., 200.]), ("t6", [320., 40., 240., 160.])]);
        incoming.focused = "t6".into();
        let preview = plan(&destination, 1, area, &incoming, area, [1400., 400.], [20., 16.]).unwrap();
        assert!(!lands_tiled(&preview, area));
        assert_eq!(outlines(&preview, area), vec![
            ([1380., 384., 300., 200.], true),
            ([1690., 414., 240., 160.], true),
        ]);
        assert_eq!(preview.rectangles["t1"], previous["t1"]);
        let mut arrivals = incoming.windows.into_iter();
        destination.windows.push(arrivals.next().unwrap());
        assert!(finished(&preview.layout, &destination).is_none());
        destination.windows.extend(arrivals);
        let mut committed = finished(&preview.layout, &destination).unwrap();
        assert_eq!(committed.focused, "t6");
        for key in ["t5", "t6"] {
            assert!(committed.window(key).unwrap().stashed);
        }
        assert_eq!(committed.arrange(area), preview.rectangles);
    }

    #[test]
    fn the_plan_finishes_only_on_the_same_panes() {
        let plan = floating(&[("t1", [0., 0., 400., 300.]), ("t5", [500., 0., 300., 200.])]);
        let current = floating(&[("t5", [0., 0., 300., 200.]), ("t1", [0., 0., 400., 300.])]);
        assert_eq!(finished(&plan, &current), Some(plan.clone()));
        assert_eq!(finished(&plan, &plan), None);
        assert_eq!(finished(&plan, &floating(&[("t1", [0., 0., 400., 300.])])), None);
    }
}
