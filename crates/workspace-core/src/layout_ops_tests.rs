use super::*;
use crate::tiling::{Node, Reroute, Window};

fn layout() -> TabLayout {
    TabLayout {
        focused: "t1".into(),
        windows: vec![Window::new("t1", [8., 42., 400., 300.])],
        ..Default::default()
    }
}

fn split(mut layout: TabLayout, key: &str) -> TabLayout {
    layout.windows.push(Window::new(key, [520., 42., 300., 300.]));
    layout
}

fn moved(mut layout: TabLayout, key: &str, x: f32) -> TabLayout {
    layout.window_mut(key).unwrap().rect[0] = x;
    layout
}

/// What the client does: edit the layout it shows and record the change.
fn edit(ops: &mut Vec<LayoutOp>, shown: &TabLayout, change: impl FnOnce(TabLayout) -> TabLayout) {
    ops.extend(diff(shown, &change(shown.clone())).unwrap());
}

fn shown(owner: &TabLayout, ops: &[LayoutOp]) -> TabLayout {
    replay(owner, &[], ops).unwrap().layout
}

#[test]
fn fields_come_from_the_layout_types() {
    let mut after = layout();
    after.gap = Some(16.);
    after.physics = false;
    after.windows[0].stashed = true;
    let ops = diff(&layout(), &after).unwrap();
    assert!(ops.contains(&LayoutOp::Tab { field: "gap".into(), base: Value::Null, value: serde_json::json!(16.0) }));
    assert!(ops.iter().any(|op| matches!(op, LayoutOp::Tab { field, .. } if field == "physics")));
    assert!(ops.iter().any(|op| matches!(op, LayoutOp::Window { pane, field, .. } if pane == "t1" && field == "stashed")));
}

#[test]
fn a_move_then_an_owner_split_then_a_second_move_keeps_both() {
    let owner = layout();
    let mut ops = vec![];
    edit(&mut ops, &owner, |l| moved(l, "t1", 500.));
    let owner = split(owner, "t2"); // Built from the owner's pre-move layout.
    let view = shown(&owner, &ops);
    assert_eq!(view.window("t1").unwrap().rect[0], 500.);
    edit(&mut ops, &view, |l| moved(l, "t1", 740.));
    let result = replay(&owner, &[], &ops).unwrap();
    assert!(result.conflicts.is_empty());
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 740.);
    assert!(result.layout.window("t2").is_some());
}

#[test]
fn a_reversal_builds_on_this_clients_own_move() {
    let owner = layout();
    let mut ops = vec![];
    edit(&mut ops, &owner, |l| moved(l, "t1", 500.));
    let owner = split(owner, "t2");
    let view = shown(&owner, &ops);
    edit(&mut ops, &view, |l| moved(l, "t1", 8.));
    let result = replay(&owner, &[], &ops).unwrap();
    assert!(result.conflicts.is_empty());
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 8.);
}

#[test]
fn an_owner_change_of_one_pane_keeps_a_stash_of_another() {
    let owner = layout();
    let mut ops = vec![];
    edit(&mut ops, &owner, |l| moved(l, "t1", 500.));
    let mut owner = split(owner, "t2");
    owner.window_mut("t1").unwrap().rect[1] = 90.; // Same pane, same field (rect).
    let view = shown(&owner, &ops);
    edit(&mut ops, &view, |mut l| {
        let t2 = l.window_mut("t2").unwrap();
        t2.stashed = true;
        t2.rect = [1300., 80., 320., 200.];
        l
    });
    let result = replay(&owner, &[], &ops).unwrap();
    let t2 = result.layout.window("t2").unwrap();
    assert!(t2.stashed && t2.rect[0] == 1300.);
    // The owner moved t1 after this client last saw it: that move stands.
    assert_eq!(result.layout.window("t1").unwrap().rect, [8., 90., 400., 300.]);
    assert_eq!(result.conflicts.len(), 1);
}

#[test]
fn a_slow_client_does_not_revert_a_newer_move_by_another_client() {
    // The desktop moves t1 on a slow link; the phone's move lands first.
    let owner = layout();
    let mut desktop = vec![];
    edit(&mut desktop, &owner, |l| moved(l, "t1", 500.));
    let owner = moved(owner, "t1", 300.);
    let result = replay(&owner, &[], &desktop).unwrap();
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 300.);
    assert_eq!(result.conflicts.len(), 1, "The desktop is told its move lost");
}

#[test]
fn operations_on_a_closed_pane_drop_alone() {
    let owner = split(layout(), "t2");
    let mut ops = vec![];
    edit(&mut ops, &owner, |l| moved(moved(l, "t1", 500.), "t2", 900.));
    let mut owner = owner;
    owner.remove("t2");
    let result = replay(&owner, &[], &ops).unwrap();
    assert_eq!(result.conflicts.len(), 1, "The dropped change is reported");
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 500.);
    assert!(result.layout.window("t2").is_none());
}

#[test]
fn a_route_through_a_deleted_reroute_is_dropped_alone() {
    let mut owner = layout();
    owner.graph_visual.reroutes.insert("a".into(), Reroute { position: [0., 0.] });
    owner.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["a".into()]);
    let mut ops = vec![];
    edit(&mut ops, &owner, |mut l| {
        l.graph_visual.reroutes.insert("b".into(), Reroute { position: [5., 5.] });
        l.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["a".into(), "b".into()]);
        l.windows[0].rect[0] = 500.;
        l
    });
    // The owner deletes reroute a, and the route with it.
    owner.graph_visual.routes.clear();
    owner.graph_visual.reroutes.clear();
    let result = replay(&owner, &[], &ops).unwrap();
    result.layout.validate().unwrap();
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 500.0, "Unrelated edits survive");
    assert!(!result.conflicts.is_empty());
}

#[test]
fn tile_edits_apply_to_the_tiling_the_user_edited() {
    let mut owner = split(layout(), "t2");
    owner.enabled = true;
    owner.tiles = Some(Node::branch(crate::tiling::Axis::Horizontal, vec![Node::leaf("t1"), Node::leaf("t2")]));
    let mut ops = vec![];
    // Stash t2 out of the tiling, as a drag outside Main does.
    edit(&mut ops, &owner, |mut l| {
        l.tiles = Some(Node::leaf("t1"));
        l.window_mut("t2").unwrap().stashed = true;
        l
    });
    let result = replay(&owner, &[], &ops).unwrap();
    assert!(result.conflicts.is_empty());
    assert_eq!(result.layout.tiles, Some(Node::leaf("t1")));
    // The owner re-tiles meanwhile: the tile edit is reported, the stash flag stays.
    let mut retiled = owner.clone();
    retiled.tiles = Some(Node::branch(crate::tiling::Axis::Vertical, vec![Node::leaf("t2"), Node::leaf("t1")]));
    let result = replay(&retiled, &[], &ops).unwrap();
    assert_eq!(result.conflicts.len(), 1);
    assert!(result.layout.window("t2").unwrap().stashed);
    result.layout.validate().unwrap();
}

#[test]
fn stacking_order_survives_the_owner_adding_a_pane() {
    let owner = split(layout(), "t2");
    let mut ops = vec![];
    edit(&mut ops, &owner, |mut l| { l.windows.reverse(); l });
    let owner = split(owner, "t3");
    let result = replay(&owner, &[], &ops).unwrap();
    assert!(result.conflicts.is_empty());
    let keys: Vec<_> = result.layout.windows.iter().map(|w| w.key.as_str()).collect();
    assert_eq!(keys, ["t2", "t1", "t3"]);
}

/// A deterministic generator: the property test is reproducible.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

/// Random interleavings of local moves, reversals and stashes with owner
/// splits, closes and moves of the same and other panes, delivered at random.
/// Owner moves sometimes land on a value this client only queued.
/// Invariant: every local operation on a surviving pane reaches the owner
/// unless the owner changed that same field in between, and then a conflict is
/// reported. Every replayed layout passes the owner's validation.
#[test]
fn random_interleavings_keep_local_operations_or_report_conflicts() {
    let mut rng = Lcg(20261129);
    let rect_ops = |ops: &[LayoutOp], pane: &str| -> Vec<Value> {
        ops.iter().filter_map(|op| match op {
            LayoutOp::Window { pane: p, field, value, .. } if p == pane && field == "rect" => Some(value.clone()),
            _ => None,
        }).collect()
    };
    for round in 0..400 {
        let mut owner = layout();
        // In flight (the owner already applied them; the acknowledgement is
        // late), and not sent yet.
        let mut sent: Vec<LayoutOp> = vec![];
        let mut queued: Vec<LayoutOp> = vec![];
        // Per (pane, field): the last local value, and whether the owner
        // changed that field while a local edit of it was queued.
        let mut wanted: BTreeMap<(String, &str), Value> = BTreeMap::new();
        let mut contested: BTreeSet<(String, &str)> = BTreeSet::new();
        // Owner moves made while this client's move of that pane was queued:
        // they must stand (no silent revert) unless the user moves it again.
        let mut owner_kept: BTreeMap<(String, &str), Value> = BTreeMap::new();
        let mut reported: Vec<String> = vec![];
        let mut next = 2;
        for _ in 0..16 {
            let view = bounded_replay(&owner, &sent, &queued);
            view.layout.validate().unwrap();
            let keys: Vec<String> = owner.windows.iter().map(|w| w.key.clone()).collect();
            let pane = keys[rng.next(keys.len() as u64) as usize].clone();
            match rng.next(10) {
                0..=2 if view.layout.window(&pane).is_some() => {
                    let x = [8., 300., 500., 740.][rng.next(4) as usize];
                    edit(&mut queued, &view.layout, |l| moved(l, &pane, x));
                    owner_kept.remove(&(pane.clone(), "rect"));
                    let rect = view.layout.window(&pane).unwrap().rect;
                    wanted.insert((pane.clone(), "rect"), serde_json::to_value([x, rect[1], rect[2], rect[3]]).unwrap());
                }
                3 if view.layout.window(&pane).is_some() => {
                    let stashed = !view.layout.window(&pane).unwrap().stashed;
                    edit(&mut queued, &view.layout, |mut l| { l.window_mut(&pane).unwrap().stashed = stashed; l });
                    wanted.insert((pane.clone(), "stashed"), Value::Bool(stashed));
                }
                4 if rng.next(2) == 0 => { owner = split(owner, &format!("t{next}")); next += 1; }
                4 => {
                    // A reorder here, then one by the owner half the time.
                    edit(&mut queued, &view.layout, |mut l| { l.windows.rotate_left(1); l });
                    if rng.next(2) == 0 { owner.windows.reverse(); }
                }
                5 if keys.len() > 1 => {
                    owner.remove(&pane);
                    wanted.retain(|(key, _), _| *key != pane);
                    owner_kept.retain(|(key, _), _| *key != pane);
                }
                6 => {
                    // Half the time onto a value this client only queued (not
                    // the queue's base, its final value or a sent value: those
                    // cannot be told apart from this client's own writes).
                    let merged = coalesce(&[sent.clone(), queued.clone()].concat());
                    let chain = merged.iter().find(|op| op.target() == format!("{pane} rect")).map(|op| (op_base(op), op_value(op)));
                    let sent_values = rect_ops(&sent, &pane);
                    let unsent: Vec<f32> = rect_ops(&queued, &pane).into_iter()
                        .filter(|v| chain.as_ref().is_some_and(|(base, value)| !same(v, base) && !same(v, value)))
                        .filter(|v| !sent_values.iter().any(|s| same(s, v)))
                        .filter_map(|v| Some(v.get(0)?.as_f64()? as f32)).collect();
                    let x = if !unsent.is_empty() && rng.next(2) == 0 { unsent[rng.next(unsent.len() as u64) as usize] } else { rng.next(900) as f32 };
                    if !rect_ops(&queued, &pane).is_empty() {
                        // A queued local move meets a newer owner move.
                        contested.insert((pane.clone(), "rect"));
                    } else {
                        wanted.remove(&(pane.clone(), "rect"));
                    }
                    owner = moved(owner, &pane, x);
                    if contested.contains(&(pane.clone(), "rect")) {
                        owner_kept.insert((pane.clone(), "rect"), serde_json::to_value(owner.window(&pane).unwrap().rect).unwrap());
                    }
                }
                7 => {
                    // The earlier request is acknowledged; the queue is sent and
                    // the owner applies it, but its acknowledgement is late: what
                    // it carried out replays on that layout again as in flight.
                    let applied = bounded_replay(&owner, &[], &queued);
                    owner = applied.layout.clone();
                    sent = applied.applied.clone();
                    queued.clear();
                    let again = bounded_replay(&owner, &sent, &[]);
                    // Only what was already dropped is dropped again; nothing this
                    // client applied reads as someone else's change.
                    assert!(again.conflicts.iter().all(|c| applied.conflicts.contains(c)),
                        "round {round}: this client's own applied values read as a conflict: {:?} (first {:?})", again.conflicts, applied.conflicts);
                    reported.extend(applied.conflicts);
                    assert_eq!(again.layout, owner, "round {round}: replaying an applied edit changes nothing");
                }
                _ => {
                    // Delivery: the in-flight request is acknowledged, and the
                    // owner replays every queued operation.
                    sent.clear();
                    let result = bounded_replay(&owner, &[], &queued);
                    result.layout.validate().unwrap();
                    reported.extend(result.conflicts);
                    owner = result.layout;
                    queued.clear();
                }
            }
        }
        let result = bounded_replay(&owner, &[], &queued);
        result.layout.validate().unwrap();
        reported.extend(result.conflicts);
        owner = result.layout;
        for ((pane, field), value) in &owner_kept {
            let Some(window) = owner.window(pane) else { continue };
            assert!(same(&serde_json::to_value(window).unwrap()[*field], value),
                "round {round}: {pane} {field}: an older local edit reverted the owner's newer change");
        }
        for ((pane, field), value) in &wanted {
            let Some(window) = owner.window(pane) else { continue };
            let actual = serde_json::to_value(window).unwrap()[*field].clone();
            let lost = !same(&actual, value);
            assert!(!lost || contested.contains(&(pane.clone(), *field)),
                "round {round}: {pane} {field} lost without an owner change ({actual} != {value})");
            assert!(!lost || reported.iter().any(|r| r.starts_with(&format!("{pane} {field}"))),
                "round {round}: {pane} {field} lost without a reported conflict");
        }
    }
}

#[test]
fn coalescing_keeps_the_latest_value_and_the_earliest_base() {
    let owner = layout();
    let mut ops = vec![];
    let mut view = owner.clone();
    for x in [100., 200., 300., 500.] {
        edit(&mut ops, &view, |l| moved(l, "t1", x));
        view = shown(&owner, &ops);
    }
    let merged = coalesce(&ops);
    assert_eq!(merged.len(), 1);
    let LayoutOp::Window { base, value, .. } = &merged[0] else { panic!("a window operation") };
    assert!(same(base, &serde_json::json!([8.0, 42.0, 400.0, 300.0])));
    assert!(same(value, &serde_json::json!([500.0, 42.0, 400.0, 300.0])));
    assert_eq!(replay(&owner, &[], &ops).unwrap().layout, replay(&owner, &[], &merged).unwrap().layout);
    // The owner moved t1 before the first of them: one conflict, not four.
    assert_eq!(replay(&moved(owner, "t1", 333.), &[], &ops).unwrap().conflicts.len(), 1);
}

#[test]
fn focus_is_presence_and_follows_the_latest_input() {
    let owner = split(layout(), "t2");
    let mut ops = vec![];
    edit(&mut ops, &owner, |mut l| { l.focused = "t2".into(); l });
    let mut elsewhere = owner.clone();
    elsewhere.focused = "t1".into();
    elsewhere.windows.push(Window::new("t3", [0., 0., 10., 10.]));
    elsewhere.focused = "t3".into();
    let result = replay(&elsewhere, &[], &ops).unwrap();
    assert!(result.conflicts.is_empty());
    assert_eq!(result.layout.focused, "t2");
}

#[test]
fn a_change_made_after_losing_a_conflict_starts_a_new_chain() {
    let owner = layout();
    let mut ops = vec![];
    edit(&mut ops, &owner, |l| moved(l, "t1", 500.));
    let owner = moved(owner, "t1", 300.); // Another client wins t1.
    let view = shown(&owner, &ops);
    assert_eq!(view.window("t1").unwrap().rect[0], 300.);
    edit(&mut ops, &view, |l| moved(l, "t1", 600.));
    let merged = coalesce(&ops);
    assert_eq!(merged.len(), 1);
    let result = replay(&owner, &[], &ops).unwrap();
    assert!(result.conflicts.is_empty() && result.changed);
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 600.);
}

#[test]
fn a_reversal_applies_when_the_owner_already_holds_this_clients_earlier_value() {
    // t19: move t1 8 -> 500 (in flight), back to 8 (queued); the owner applies
    // the first move and its update arrives before the acknowledgement.
    let owner = layout();
    let mut sent = vec![];
    edit(&mut sent, &owner, |l| moved(l, "t1", 500.));
    let view = shown(&owner, &sent);
    let mut queued = vec![];
    edit(&mut queued, &view, |l| moved(l, "t1", 8.));
    let owner = moved(owner, "t1", 500.);
    let result = replay(&owner, &sent, &queued).unwrap();
    assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 8.);
}

#[test]
fn a_wire_edit_with_two_new_points_survives_coalescing() {
    let mut owner = layout();
    owner.graph_visual.reroutes.insert("a".into(), Reroute { position: [0., 0.] });
    owner.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["a".into()]);
    let mut ops = vec![];
    // Insert point b, then point c, on the same wire before anything is sent.
    edit(&mut ops, &owner, |mut l| {
        l.graph_visual.reroutes.insert("b".into(), Reroute { position: [5., 5.] });
        l.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["a".into(), "b".into()]);
        l
    });
    let view = shown(&owner, &ops);
    edit(&mut ops, &view, |mut l| {
        l.graph_visual.reroutes.insert("c".into(), Reroute { position: [9., 9.] });
        l.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["a".into(), "b".into(), "c".into()]);
        l
    });
    for ops in [ops.clone(), coalesce(&ops)] {
        let result = replay(&owner, &[], &ops).unwrap();
        assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
        assert_eq!(result.layout.graph_visual.routes["t1/out>t1/in"], ["a", "b", "c"]);
        result.layout.validate().unwrap();
    }
}

#[test]
fn focus_on_a_closed_pane_keeps_the_owners_focus() {
    let owner = split(split(layout(), "t2"), "t3");
    let mut ops = vec![];
    edit(&mut ops, &owner, |mut l| { l.focused = "t2".into(); l });
    let mut owner = owner;
    owner.focused = "t3".into();
    owner.remove("t2");
    let result = replay(&owner, &[], &ops).unwrap();
    assert_eq!(result.layout.focused, "t3", "Never an invented t1");
}

#[test]
fn a_forward_chain_applies_when_the_owner_already_holds_this_clients_earlier_value() {
    // t18: 8 -> 500 (in flight), 500 -> 740 (queued); the owner's 500 arrives
    // before the acknowledgement.
    let owner = layout();
    let mut sent = vec![];
    edit(&mut sent, &owner, |l| moved(l, "t1", 500.));
    let view = shown(&owner, &sent);
    let mut queued = vec![];
    edit(&mut queued, &view, |l| moved(l, "t1", 740.));
    let result = replay(&moved(owner.clone(), "t1", 500.), &sent, &queued).unwrap();
    assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 740.);
}

#[test]
fn another_clients_write_equal_to_a_value_only_queued_here_stands() {
    // t24 (300 then 740) and t22 (500 then 600): both moves are queued,
    // nothing sent; another client moves t1 to the first value meanwhile.
    for (first, last) in [(300., 740.), (500., 600.)] {
        let owner = layout();
        let mut queued = vec![];
        edit(&mut queued, &owner, |l| moved(l, "t1", first));
        let view = shown(&owner, &queued);
        edit(&mut queued, &view, |l| moved(l, "t1", last));
        let elsewhere = moved(owner.clone(), "t1", first);
        let result = replay(&elsewhere, &[], &queued).unwrap();
        assert_eq!(result.layout.window("t1").unwrap().rect[0], first, "The other client's move stands");
        assert_eq!(result.conflicts.len(), 1, "This client is told its move lost");
        // The same edit behind an in-flight request on another field.
        let mut sent = vec![];
        edit(&mut sent, &owner, |mut l| { l.gap = Some(12.); l });
        let result = replay(&elsewhere, &sent, &queued).unwrap();
        assert_eq!(result.layout.window("t1").unwrap().rect[0], first);
        assert_eq!(result.conflicts.len(), 1);
    }
}

#[test]
fn a_queued_stash_and_unstash_keeps_another_clients_stash() {
    // t23: stash, then unstash, queued behind another request; another
    // client stashes the pane meanwhile.
    let owner = split(layout(), "t2");
    let mut sent = vec![];
    edit(&mut sent, &owner, |l| moved(l, "t2", 600.));
    let view = shown(&owner, &sent);
    let mut queued = vec![];
    edit(&mut queued, &view, |mut l| { l.window_mut("t1").unwrap().stashed = true; l });
    let view = shown(&owner, &[sent.clone(), queued.clone()].concat());
    edit(&mut queued, &view, |mut l| { l.window_mut("t1").unwrap().stashed = false; l });
    let mut elsewhere = owner.clone();
    elsewhere.window_mut("t1").unwrap().stashed = true;
    let result = replay(&elsewhere, &sent, &queued).unwrap();
    assert!(result.layout.window("t1").unwrap().stashed, "The other client's stash stands");
    assert_eq!(result.conflicts.len(), 1, "{:?}", result.conflicts);
}

#[test]
fn rewiring_through_a_reroute_the_owner_deleted_ends_and_keeps_a_valid_wire() {
    // t17: the user saw E through R with T present; this client rewires E
    // through T and deletes R; the owner deletes T and keeps E through R.
    let mut seen = layout();
    for id in ["R", "T"] { seen.graph_visual.reroutes.insert(id.into(), Reroute { position: [1., 1.] }); }
    seen.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["R".into()]);
    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| {
        l.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["T".into()]);
        l.graph_visual.reroutes.remove("R");
        l
    });
    let mut owner = seen.clone();
    owner.graph_visual.reroutes.remove("T");
    let result = bounded_replay(&owner, &[], &ops);
    result.layout.validate().unwrap();
    assert_eq!(result.layout.graph_visual.routes["t1/out>t1/in"], ["R"], "The owner's wire stands, with its reroute back");
    assert!(result.layout.graph_visual.reroutes.contains_key("R"));
    assert!(!result.conflicts.is_empty());
}

#[test]
fn t18_deleting_a_reroute_the_owner_still_routes_through_terminates() {
    // t18 and t24: the owner changes E's route but keeps waypoint A; this
    // client deletes A (and with it A from E's route). Replay ends, and the
    // owner's rewire keeps a valid wire.
    let mut seen = layout();
    for id in ["A", "B"] { seen.graph_visual.reroutes.insert(id.into(), Reroute { position: [1., 1.] }); }
    seen.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["A".into()]);
    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| {
        l.graph_visual.reroutes.remove("A");
        l.graph_visual.routes.insert("t1/out>t1/in".into(), vec![]);
        l
    });
    let mut owner = seen.clone();
    owner.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["A".into(), "B".into()]);
    let result = bounded_replay(&owner, &[], &ops);
    result.layout.validate().unwrap();
    assert_eq!(result.layout.graph_visual.routes["t1/out>t1/in"], ["A", "B"], "The owner's rewire stands");
    assert!(result.layout.graph_visual.reroutes.contains_key("A"), "with the point it uses");
    assert!(!result.conflicts.is_empty());
}

/// `replay` on a worker thread: a case that does not return in time fails
/// instead of hanging the test run. Every result is checked: it validates,
/// and no operation is both carried out and reported.
fn bounded_replay(owner: &TabLayout, sent: &[LayoutOp], queued: &[LayoutOp]) -> Replay {
    let ops = coalesce(&[sent, queued].concat());
    let (owner, sent, queued) = (owner.clone(), sent.to_vec(), queued.to_vec());
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = send.send(replay(&owner, &sent, &queued)); });
    let result = receive.recv_timeout(std::time::Duration::from_secs(5)).expect("replay returns within 5 s").unwrap();
    accounted(&result, &ops);
    result
}

/// Every operation is either in `applied` or reported in `conflicts`,
/// never both and never neither.
fn accounted(result: &Replay, ops: &[LayoutOp]) {
    result.layout.validate().unwrap();
    for op in ops {
        let target = op.target();
        let applied = result.applied.iter().any(|a| a.target() == target);
        let reported = result.conflicts.iter().any(|c| reports(c, &target));
        assert!(applied != reported, "{target}: applied {applied}, reported {reported}: {:?}", result.conflicts);
    }
}

/// Seeded wire edits on both sides: rewires, new and deleted reroutes. Every
/// replay returns in time and validates.
#[test]
fn random_wire_edits_on_both_sides_end_and_validate() {
    let mut rng = Lcg(7);
    let ids = ["A", "B", "C", "D"];
    let edges = ["t1/out>t1/in", "t1/x>t1/y"];
    let random_graph = |rng: &mut Lcg, base: &TabLayout| {
        let mut l = base.clone();
        for _ in 0..3 {
            let id = ids[rng.next(4) as usize];
            match rng.next(3) {
                0 => { l.graph_visual.reroutes.insert(id.into(), Reroute { position: [rng.next(50) as f32, 0.] }); }
                1 => {
                    l.graph_visual.reroutes.remove(id);
                    for route in l.graph_visual.routes.values_mut() { route.retain(|r| r != id); }
                }
                _ => {
                    let edge = edges[rng.next(2) as usize];
                    let route: Vec<String> = ids.iter().filter(|r| l.graph_visual.reroutes.contains_key(**r) && rng.next(2) == 0).map(|r| r.to_string()).collect();
                    l.graph_visual.routes.insert(edge.into(), route);
                }
            }
        }
        l.validate().unwrap();
        l
    };
    for _ in 0..500 {
        let seen = random_graph(&mut rng, &layout());
        let mut ops = vec![];
        let mine = random_graph(&mut rng, &seen);
        ops.extend(diff(&seen, &mine).unwrap());
        let owner = random_graph(&mut rng, &seen);
        let result = bounded_replay(&owner, &[], &ops);
        result.layout.validate().unwrap();
    }
}

#[test]
fn additions_that_meet_past_the_route_limit_drop_only_the_newest() {
    // t24: both clients start at 4,095 routes; each validly adds one.
    let mut seen = layout();
    for i in 0..4095 { seen.graph_visual.routes.insert(format!("t1/out{i}>t1/in"), vec![]); }
    let mut owner = seen.clone();
    owner.graph_visual.routes.insert("t1/theirs>t1/in".into(), vec![]);
    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| {
        l.graph_visual.routes.insert("t1/mine>t1/in".into(), vec![]);
        l.windows[0].rect[0] = 500.;
        l
    });
    let result = bounded_replay(&owner, &[], &ops);
    assert_eq!(result.layout.graph_visual.routes.len(), 4096, "The owner's addition stands");
    assert!(!result.layout.graph_visual.routes.contains_key("t1/mine>t1/in"));
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 500., "The rest of the edit applies");
    assert!(result.conflicts.iter().any(|c| c.starts_with("routes t1/mine>t1/in no longer fits")), "{:?}", result.conflicts);
    // A route edit past the limit only once route repair is done: the
    // newest applied operation goes, never the whole edit.
    let mut seen = layout();
    for i in 0..4096 { seen.graph_visual.reroutes.insert(format!("r{i}"), Reroute { position: [0., 0.] }); }
    seen.graph_visual.routes.insert("t1/a>t1/in".into(), vec!["r0".into()]);
    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| {
        l.graph_visual.reroutes.remove("r0");
        l.graph_visual.routes.insert("t1/a>t1/in".into(), vec![]);
        l.graph_visual.reroutes.insert("mine".into(), Reroute { position: [1., 1.] });
        l
    });
    let mut owner = seen.clone();
    owner.graph_visual.routes.insert("t1/a>t1/in".into(), vec!["r0".into(), "r1".into()]);
    let result = bounded_replay(&owner, &[], &ops);
    assert!(result.layout.graph_visual.reroutes.len() <= 4096);
    assert!(!result.conflicts.is_empty());
}

#[test]
fn a_reorder_that_lost_is_reported_and_not_sent() {
    // t24: a stash and a reorder; the owner reordered meanwhile.
    let owner = split(split(layout(), "t2"), "t3");
    let mut ops = vec![];
    edit(&mut ops, &owner, |mut l| {
        l.window_mut("t1").unwrap().stashed = true;
        l.windows.rotate_left(1);
        l
    });
    let mut elsewhere = owner.clone();
    elsewhere.windows.reverse();
    let result = bounded_replay(&elsewhere, &[], &ops);
    assert!(result.conflicts.iter().any(|c| c.starts_with("window order")), "{:?}", result.conflicts);
    assert!(!result.applied.iter().any(|op| matches!(op, LayoutOp::Order { .. })), "The lost order is not sent");
    assert!(result.applied.iter().any(|op| matches!(op, LayoutOp::Window { field, .. } if field == "stashed")));
}

#[test]
fn replacing_a_route_at_the_limit_is_not_a_transient_overshoot() {
    // t23: 4,096 routes; this client replaces z0 with a. Its insertion is
    // applied before its deletion; the net count stays 4,096.
    let mut seen = layout();
    for i in 0..4096 { seen.graph_visual.routes.insert(format!("z{i}"), vec![]); }
    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| {
        l.graph_visual.routes.remove("z0");
        l.graph_visual.routes.insert("a".into(), vec![]);
        l
    });
    for queued in [ops.clone(), coalesce(&ops)] {
        let result = bounded_replay(&seen, &[], &queued);
        assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
        assert_eq!(result.layout.graph_visual.routes.len(), 4096);
        assert!(result.layout.graph_visual.routes.contains_key("a") && !result.layout.graph_visual.routes.contains_key("z0"));
    }
}

#[test]
fn an_anchor_on_a_pane_the_owner_closed_is_reported() {
    // t24: the anchor names t2; the owner closes t2 meanwhile.
    let seen = split(layout(), "t2");
    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| { l.physics_anchor = Some("t2".into()); l });
    let mut owner = seen.clone();
    owner.remove("t2");
    let result = bounded_replay(&owner, &[], &ops);
    assert!(result.applied.is_empty());
    assert!(result.conflicts.iter().any(|c| c.starts_with("physics_anchor")), "{:?}", result.conflicts);
}

#[test]
fn balance_sizes_after_an_in_flight_gap_edit_reaches_the_owner() {
    use crate::tiling::{Axis, Kind};

    let mut owner = split(layout(), "t2");
    owner.enabled = true;
    owner.tiles = Some(Node::branch(
        Axis::Horizontal,
        vec![
            Node { weight: Some(1.6), ..Node::leaf("t1") },
            Node { weight: Some(0.4), ..Node::leaf("t2") },
        ],
    ));
    let mut sent = vec![];
    edit(&mut sent, &owner, |mut l| { l.gap = Some(16.); l });
    let view = shown(&owner, &sent);
    let mut queued = vec![];
    edit(&mut queued, &view, |mut l| {
        l.tiles.as_mut().unwrap().balance();
        l
    });
    owner.gap = Some(16.);
    let result = bounded_replay(&owner, &[], &queued);
    assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
    assert_eq!(result.layout.gap, Some(16.));
    let Some(Node { kind: Kind::Split { children, .. }, .. }) = &result.layout.tiles else {
        panic!("expected split tiles");
    };
    assert!(children.iter().all(|c| c.weight.unwrap_or(1.0) == 1.0), "{children:?}");
}

#[test]
fn switching_split_axis_during_an_in_flight_move_survives_conflict_rebase() {
    use crate::tiling::Axis;

    let mut owner = split(layout(), "t2");
    owner.enabled = true;
    owner.tiles = Some(Node::branch(Axis::Horizontal, vec![Node::leaf("t1"), Node::leaf("t2")]));
    let mut sent = vec![];
    edit(&mut sent, &owner, |l| moved(l, "t1", 500.));
    let view = shown(&owner, &sent);
    let mut queued = vec![];
    edit(&mut queued, &view, |mut l| {
        l.tiles = Some(Node::branch(Axis::Vertical, vec![Node::leaf("t1"), Node::leaf("t2")]));
        l
    });
    // An unrelated owner update causes a revision conflict before either op lands.
    owner.gap = Some(12.);
    let result = bounded_replay(&owner, &sent, &queued);
    assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
    assert_eq!(result.layout.tiles.as_ref().and_then(Node::axis), Some(Axis::Vertical));
    assert_eq!(result.layout.window("t1").unwrap().rect[0], 500.);
    assert_eq!(result.layout.gap, Some(12.));
}

#[test]
fn final_graph_commit_preserves_other_clients_different_node_move() {
    let mut seen = layout();
    seen.graph_visual.reroutes.insert("a".into(), Reroute { position: [0., 0.] });
    seen.graph_visual.reroutes.insert("b".into(), Reroute { position: [0., 0.] });
    seen.graph_visual.routes.insert("t1/out>t1/in".into(), vec!["a".into(), "b".into()]);

    let mut owner = seen.clone();
    owner.graph_visual.reroutes.insert("b".into(), Reroute { position: [300., 400.] });

    let mut ops = vec![];
    edit(&mut ops, &seen, |mut l| {
        l.graph_visual.reroutes.insert("a".into(), Reroute { position: [100., 200.] });
        l
    });
    let result = bounded_replay(&owner, &[], &ops);
    assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
    assert_eq!(result.layout.graph_visual.reroutes["a"].position, [100., 200.]);
    assert_eq!(result.layout.graph_visual.reroutes["b"].position, [300., 400.]);
}

#[test]
fn cancelled_geometry_reverses_in_flight_and_queued_resizes_and_tile_conflict_names_tiles() {
    use crate::tiling::Axis;

    let mut owner = layout();
    owner.windows[0].rect = [8., 42., 1000., 700.];
    let mut sent = vec![];
    edit(&mut sent, &owner, |mut l| { l.windows[0].rect[2] = 640.; l });
    let view1 = shown(&owner, &sent);
    let mut queued = vec![];
    edit(&mut queued, &view1, |mut l| { l.windows[0].rect[2] = 500.; l });
    let view2 = shown(&owner, &[sent.clone(), queued.clone()].concat());
    edit(&mut queued, &view2, |mut l| { l.windows[0].rect = [8., 42., 1000., 700.]; l });

    let mut accepted = owner.clone();
    accepted.windows[0].rect[2] = 640.;
    for replay_ops in [queued.clone(), coalesce(&queued)] {
        let result = bounded_replay(&accepted, &[], &replay_ops);
        assert!(result.conflicts.is_empty(), "{:?}", result.conflicts);
        assert!(result.changed, "cancelling back to the original rect must not collapse to a no-op");
        assert_eq!(result.layout.window("t1").unwrap().rect, [8., 42., 1000., 700.]);
    }

    // A concurrent owner re-tile drops the local weight resize and names "tiles" in the conflict.
    let mut tiled = split(layout(), "t2");
    tiled.enabled = true;
    tiled.tiles = Some(Node::branch(Axis::Horizontal, vec![Node::leaf("t1"), Node::leaf("t2")]));
    let mut resize_ops = vec![];
    edit(&mut resize_ops, &tiled, |mut l| {
        l.tiles = Some(Node::branch(
            Axis::Horizontal,
            vec![
                Node { weight: Some(1.5), ..Node::leaf("t1") },
                Node { weight: Some(0.5), ..Node::leaf("t2") },
            ],
        ));
        l
    });
    let mut retiled = tiled.clone();
    retiled.tiles = Some(Node::branch(Axis::Vertical, vec![Node::leaf("t2"), Node::leaf("t1")]));
    let result = bounded_replay(&retiled, &[], &resize_ops);
    assert_eq!(result.layout.tiles, retiled.tiles);
    assert!(result.conflicts.iter().any(|c| c.contains("tiles")), "{:?}", result.conflicts);
}
