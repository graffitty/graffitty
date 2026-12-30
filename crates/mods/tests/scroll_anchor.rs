//! Mid-drag and mid-glide scroll anchoring across live panel rerenders.
use std::path::Path;

use graffitty_mods::{Hit, Mods, MonospaceMeasure, Options, PointerEvent};
use graffitty_scene_core::scroll::ScrollGesture;
use serde_json::{Value, json};

fn host() -> Mods {
    let mut mods = Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap();
    mods.set_theme(json!({
        "foreground": "#ffffff",
        "dim": "#888888",
        "idle": "#999999",
        "input": "#444444",
        "selected": "#333333",
        "hover": "#444444",
        "accent": "#aabbcc",
        "connected": "#00ff00",
        "raised": "#555555",
        "blocked": "#ffaa00",
        "working": "#8ab4f8",
        "done": "#44cc88"
    }));
    mods
}

fn phase(began: bool, ended: bool, momentum: bool, time: f64) -> Option<ScrollGesture> {
    Some(ScrollGesture { began, ended, momentum, time: Some(time), hold_end: false })
}

fn layout(mods: &mut Mods, copy: u64, size: (f32, f32)) -> Vec<Hit> {
    mods.frame(copy, size, &mut MonospaceMeasure).unwrap().hits
}

fn row_y(hits: &[Hit], key: &str) -> f32 {
    hits.iter()
        .find(|h| h.key == key)
        .unwrap_or_else(|| panic!("missing hit {key}"))
        .rect
        .y
}

fn list_offset(hits: &[Hit], key: &str) -> f32 {
    hits.iter()
        .find(|h| h.key == key)
        .and_then(|h| h.scroll.as_ref())
        .unwrap_or_else(|| panic!("missing scroller {key}"))
        .offset
}

fn agent_row(id: &str, section: &str, status: &str, session: &str) -> Value {
    json!({
        "id": id,
        "provider": "claude",
        "title": id,
        "section": section,
        "status": status,
        "session": session,
        "remote": "",
        "pinned": false,
        "at": 100,
        "subs": []
    })
}

#[test]
fn agents_panel_mid_drag_stabilizes_row_across_insertions_shrink_and_transient_empty() {
    let mut mods = host();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontends/gpui/mods/agents");
    let make_agents = |range: std::ops::Range<usize>, extra_working: usize| -> Value {
        let mut rows = Vec::new();
        for i in 0..extra_working {
            rows.push(agent_row(&format!("w{i}"), "Working", "working", "s0"));
        }
        for i in range {
            rows.push(agent_row(&format!("a{i}"), "Idle", "idle", "s1"));
        }
        Value::Array(rows)
    };
    mods.publish("agents", make_agents(0..24, 2));
    let copy = mods.load(&folder, json!({})).unwrap();
    let size = (280.0, 140.0);
    mods.tick(1000.0);
    layout(&mut mods, copy, size);

    // Drag down into the middle of the Idle list.
    mods.pointer(copy, PointerEvent::Wheel { x: 80.0, y: 70.0, dx: 0.0, dy: 340.0, gesture: phase(true, false, false, 1.0) });
    let before = layout(&mut mods, copy, size);
    let anchor_key = "ag-a10";
    let anchor_y = row_y(&before, anchor_key);
    assert!(anchor_y > 0.0 && anchor_y < size.1, "anchor row visible: y={anchor_y}");

    // 1. Insert new Working rows above the viewport mid-drag: the visible row stays put.
    mods.publish("agents", make_agents(0..24, 6));
    let after_insert = layout(&mut mods, copy, size);
    assert!(
        (row_y(&after_insert, anchor_key) - anchor_y).abs() < 0.5,
        "inserting above viewport must not jump {anchor_key}: before={anchor_y}, after={}",
        row_y(&after_insert, anchor_key)
    );

    // 2. Promote the anchor row itself out to Needs you: neighboring visible rows stay put
    // instead of chasing the promoted row back to the top.
    let neighbor_key = "ag-a11";
    let neighbor_y = row_y(&after_insert, neighbor_key);
    let mut promoted = Vec::new();
    promoted.push(agent_row("a10", "Needs you", "blocked", "s1"));
    for i in 0..6 {
        promoted.push(agent_row(&format!("w{i}"), "Working", "working", "s0"));
    }
    for i in 0..24 {
        if i != 10 {
            promoted.push(agent_row(&format!("a{i}"), "Idle", "idle", "s1"));
        }
    }
    mods.publish("agents", Value::Array(promoted));
    let after_promote = layout(&mut mods, copy, size);
    assert!(
        (row_y(&after_promote, neighbor_key) - neighbor_y).abs() < 0.5,
        "promoting one visible row must not chase it to the top: before={neighbor_y}, after={}",
        row_y(&after_promote, neighbor_key)
    );

    // 3. Shrink rows above the viewport mid-drag (dropping Needs you, most Working, and a0..a4
    // while keeping a10 absent so no row is inserted inside the viewport): the visible neighbor stays put.
    let mut shrunk = Vec::new();
    shrunk.push(agent_row("w0", "Working", "working", "s0"));
    for i in 5..24 {
        if i != 10 {
            shrunk.push(agent_row(&format!("a{i}"), "Idle", "idle", "s1"));
        }
    }
    mods.publish("agents", Value::Array(shrunk.clone()));
    let after_shrink = layout(&mut mods, copy, size);
    assert!(
        (row_y(&after_shrink, neighbor_key) - neighbor_y).abs() < 0.5,
        "shrinking rows above must not jump {neighbor_key}: before={neighbor_y}, after={}",
        row_y(&after_shrink, neighbor_key)
    );

    // 4. Transient empty snapshot mid-drag + continued finger movement: rows return at the
    // continued finger position rather than snapping back to offset 0.
    mods.publish("agents", json!([]));
    let empty = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&empty, "ag-list"), 0.0);
    mods.tick(1016.0);
    let drag_during_empty = mods.pointer(copy, PointerEvent::Wheel {
        x: 80.0, y: 70.0, dx: 0.0, dy: 20.0, gesture: phase(false, false, false, 1.016),
    });
    assert!(drag_during_empty.scrolled);

    mods.publish("agents", Value::Array(shrunk));
    let restored = layout(&mut mods, copy, size);
    let expected_y = neighbor_y - 20.0;
    assert!(
        (row_y(&restored, neighbor_key) - expected_y).abs() < 0.5,
        "restoring after transient empty must preserve anchor + drag delta: expected={expected_y}, got={}",
        row_y(&restored, neighbor_key)
    );

    // End gesture cleanly.
    mods.pointer(copy, PointerEvent::Wheel { x: 80.0, y: 70.0, dx: 0.0, dy: 0.0, gesture: phase(false, true, false, 1.032) });
}

#[test]
fn sessions_panel_mid_glide_survives_transient_empty_and_shrinking_rows() {
    let mut mods = host();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontends/gpui/mods/sessions");
    let make_sessions = |ids: std::ops::Range<usize>| -> Value {
        let items: Vec<Value> = ids
            .map(|i| json!({"id": format!("${i}"), "name": format!("Session {i}"), "viewing": i == 0}))
            .collect();
        json!([{"id": "local", "local": true, "connected": true, "sessions": items}])
    };
    mods.publish("sessions", make_sessions(1..25));
    let copy = mods.load(&folder, json!({})).unwrap();
    let size = (280.0, 160.0);
    mods.tick(1000.0);
    layout(&mut mods, copy, size);

    // Start dragging down, then transition into a momentum glide.
    mods.pointer(copy, PointerEvent::Wheel { x: 80.0, y: 80.0, dx: 0.0, dy: 260.0, gesture: phase(true, false, false, 1.0) });
    layout(&mut mods, copy, size);
    mods.tick(1016.0);
    let glide1 = mods.pointer(copy, PointerEvent::Wheel { x: 80.0, y: 80.0, dx: 0.0, dy: 24.0, gesture: phase(false, false, true, 1.016) });
    assert!(glide1.scrolled);
    let before = layout(&mut mods, copy, size);
    let anchor_key = "session-local-$10";
    let anchor_y = row_y(&before, anchor_key);
    assert!(anchor_y > 0.0 && anchor_y < size.1, "anchor session visible: y={anchor_y}");

    // Transient empty snapshot mid-glide: sessions/main.js renders the "connect" placeholder
    // row (max_offset == 0). The glide must stay alive and keep advancing the saved anchor.
    mods.publish("sessions", json!([]));
    let empty = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&empty, "list"), 0.0);
    mods.tick(1032.0);
    let glide_during_empty = mods.pointer(copy, PointerEvent::Wheel {
        x: 80.0, y: 80.0, dx: 0.0, dy: 16.0, gesture: phase(false, false, true, 1.032),
    });
    assert!(glide_during_empty.scrolled, "transient empty frame must not kill an active glide");

    // Sessions return with earlier rows shrunk away (sessions 1..4 gone): anchor keeps gliding
    // forward monotonically from its previous y minus the 16px glide step.
    mods.publish("sessions", make_sessions(5..25));
    let after_restore = layout(&mut mods, copy, size);
    let expected_y = anchor_y - 16.0;
    assert!(
        (row_y(&after_restore, anchor_key) - expected_y).abs() < 0.5,
        "mid-glide restore after transient empty + shrink must not reverse: expected={expected_y}, got={}",
        row_y(&after_restore, anchor_key)
    );

    // Subsequent glide step continues cleanly without spurious rubber-band drag.
    mods.tick(1048.0);
    let glide_next = mods.pointer(copy, PointerEvent::Wheel {
        x: 80.0, y: 80.0, dx: 0.0, dy: 12.0, gesture: phase(false, false, true, 1.048),
    });
    assert!(glide_next.scrolled);
    let after_next = layout(&mut mods, copy, size);
    assert!((row_y(&after_next, anchor_key) - (expected_y - 12.0)).abs() < 0.5);

    mods.pointer(copy, PointerEvent::Wheel { x: 80.0, y: 80.0, dx: 0.0, dy: 0.0, gesture: phase(false, true, true, 1.064) });
}

const DYNAMIC_LIST: &str = r##"
import { View, div, v_flex } from "graffitty-ui";
import { live, scrollOffset, scrollTo } from "graffitty";
globalThis.offset = scrollOffset;
globalThis.moveTo = scrollTo;
export default class extends View {
  render() {
    const items = live("items") ?? [];
    return v_flex().id("list").size_full().overflow_y_scrollbar().children(
      items.map((id) => div().id(`row-${id}`).h(30).flex_none().child(String(id)))
    );
  }
}
"##;

#[test]
fn static_panel_and_idle_rerenders_are_unaffected_and_scroll_to_wins() {
    let mut mods = host();
    let rows = |r: std::ops::Range<usize>| Value::Array(r.map(|i| json!(i)).collect());
    mods.publish("items", rows(0..20));
    let copy = mods.load_source("dynamic-list", DYNAMIC_LIST, json!({})).unwrap();
    let size = (200.0, 120.0);
    mods.tick(1000.0);
    layout(&mut mods, copy, size);

    // 1. Plain static panel: drag deltas apply directly with zero drift.
    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: 120.0, gesture: phase(true, false, false, 1.0) });
    let f1 = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&f1, "list"), 120.0);
    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: 30.0, gesture: phase(false, false, false, 1.016) });
    let f2 = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&f2, "list"), 150.0);

    // 2. Explicit scrollTo mid-drag wins and is not pulled back by the prior anchor.
    assert_eq!(mods.eval(copy, "moveTo('list', { y: 30 })").unwrap(), r#"{"x":0,"y":30}"#);
    mods.publish("items", rows(0..20));
    let after_scroll_to = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&after_scroll_to, "list"), 30.0);

    // Explicit scrollTo during a transient empty frame also clears the saved anchor so
    // restoring rows later does not jump back to the pre-scrollTo position.
    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: 150.0, gesture: phase(false, false, false, 1.032) });
    layout(&mut mods, copy, size);
    mods.publish("items", json!([]));
    layout(&mut mods, copy, size);
    assert_eq!(mods.eval(copy, "moveTo('list', { y: 0 })").unwrap(), r#"{"x":0,"y":0}"#);
    mods.publish("items", rows(0..20));
    let after_empty_scroll_to = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&after_empty_scroll_to, "list"), 0.0);

    // End gesture; now idle rerenders do not anchor (plain static/clamping behavior).
    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: 0.0, gesture: phase(false, true, false, 1.048) });
    assert_eq!(mods.eval(copy, "moveTo('list', { y: 180 })").unwrap(), r#"{"x":0,"y":180}"#);
    layout(&mut mods, copy, size);
    mods.publish("items", json!([]));
    let idle_empty = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&idle_empty, "list"), 0.0);
    mods.publish("items", rows(0..20));
    let idle_restored = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&idle_restored, "list"), 0.0, "idle clamp must not restore like an active drag");
}

/// Choosing another agent moves the one you leave from Done to Idle.
#[test]
fn a_resting_list_keeps_its_rows_when_others_move() {
    let mut mods = host();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontends/gpui/mods/agents");
    let done = |ids: &[&str]| ids.iter().map(|id| agent_row(id, "Done", "done", "")).collect::<Vec<_>>();
    let idle: Vec<Value> = (0..40).map(|i| agent_row(&format!("idle-{i}"), "Idle", "idle", "")).collect();
    let publish = |mods: &mut Mods, first: Vec<Value>, last: &[Value]| {
        mods.publish("agents", Value::Array(first.into_iter().chain(idle.iter().cloned()).chain(last.iter().cloned()).collect()));
    };
    publish(&mut mods, done(&["left", "other"]), &[]);
    let copy = mods.load(&folder, json!({})).unwrap();
    let size = (300.0, 300.0);
    mods.tick(1000.0);
    layout(&mut mods, copy, size);
    // At the top, news above shows.
    publish(&mut mods, done(&["new", "left", "other"]), &[]);
    assert_eq!(list_offset(&layout(&mut mods, copy, size), "ag-list"), 0.0);

    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: 500.0, gesture: None });
    let before = layout(&mut mods, copy, size);
    let row = before.iter().find(|h| h.key.starts_with("ag-idle-") && h.rect.y > 60.0).unwrap().key.clone();
    let y = row_y(&before, &row);
    // It leaves from above, then a whole group goes with its header.
    for first in [done(&["left"]), vec![], done(&["left", "other", "new"])] {
        publish(&mut mods, first, &[agent_row("away", "Idle", "idle", "")]);
        assert_eq!(row_y(&layout(&mut mods, copy, size), &row), y);
    }
    // Another server's copy takes the view over while the list changes.
    let next = mods.load(&folder, json!({})).unwrap();
    layout(&mut mods, next, size);
    mods.restore_scroll(next, mods.scroll_view(copy).unwrap());
    publish(&mut mods, done(&["left"]), &[]);
    assert_eq!(row_y(&layout(&mut mods, next, size), &row), y);
}

#[test]
fn transient_shrink_restores_unless_user_scrolls_replacement_rows() {
    let mut mods = host();
    let rows = |r: std::ops::Range<usize>| Value::Array(r.map(|i| json!(i)).collect());
    mods.publish("items", rows(0..20));
    let copy = mods.load_source("shrink-list", DYNAMIC_LIST, json!({})).unwrap();
    let size = (200.0, 120.0);
    mods.tick(1000.0);
    layout(&mut mods, copy, size);

    // Drag to row-10 (offset 300).
    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: 300.0, gesture: phase(true, false, false, 1.0) });
    let at_300 = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&at_300, "list"), 300.0);
    let y10 = row_y(&at_300, "row-10");

    // Transiently shrink to rows 0..6 (max_offset = 60, row-10 absent), then restore without
    // scrolling the replacement rows: row-10 returns to its anchored position.
    mods.publish("items", rows(0..6));
    let shrunk = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&shrunk, "list"), 60.0);
    mods.publish("items", rows(0..20));
    let restored = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&restored, "list"), 300.0);
    assert!((row_y(&restored, "row-10") - y10).abs() < 0.5);

    // Now shrink to rows 0..6 again, and actively scroll the replacement rows up (60 -> 30):
    // the stale unmatched anchor is dropped, so restoring 0..20 stays at 30 instead of snapping back.
    mods.publish("items", rows(0..6));
    layout(&mut mods, copy, size);
    mods.pointer(copy, PointerEvent::Wheel { x: 50.0, y: 50.0, dx: 0.0, dy: -30.0, gesture: phase(false, false, false, 1.016) });
    let scrolled_replacement = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&scrolled_replacement, "list"), 30.0);
    mods.publish("items", rows(0..20));
    let stayed = layout(&mut mods, copy, size);
    assert_eq!(list_offset(&stayed, "list"), 30.0);
}

/// List touch scroll against the real `agents` mod and
/// shared `ScrollMotion`: 120-row drag & glide, brake-without-tap, 50 ms
/// sparse-move flick, visible-row tap focusing once, return to top without
/// overshoot, and short flick gliding through an agent status refresh.
#[test]
fn agents_list_drag_flick_brake_sparse_tap_top_and_status_refresh() {
    use graffitty_mods::{Request, engine::Button};
    use graffitty_scene_core::{fling::ScrollMotion, glam::Vec2};

    let mut mods = host();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontends/gpui/mods/agents");
    let mut rows: Vec<Value> = (0..120)
        .map(|i| agent_row(&format!("test-{i}"), "Idle", "idle", ""))
        .collect();
    mods.publish("agents", Value::Array(rows.clone()));
    let copy = mods.load(&folder, json!({})).unwrap();
    let size = (280.0, 300.0);
    let mut now_ms: i64 = 1000;
    mods.tick(now_ms as f64);
    let initial = layout(&mut mods, copy, size);
    let list_rect = initial
        .iter()
        .find(|h| h.key == "ag-list")
        .expect("missing ag-list")
        .rect;
    assert!(list_rect.h > 0.0 && list_offset(&initial, "ag-list") == 0.0);
    let cx = list_rect.x + list_rect.w * 0.5;
    let cy = list_rect.y + list_rect.h * 0.5;
    let mut motion = ScrollMotion::default();

    // 1. 120 px finger drag upward across rows + inertial glide past 125 px, zero row focus.
    motion.begin(now_ms);
    for step in 1..=6 {
        now_ms += 16;
        motion.track(Vec2::new(0.0, -20.0), now_ms);
        mods.tick(now_ms as f64);
        mods.pointer(copy, PointerEvent::Wheel {
            x: cx, y: cy, dx: 0.0, dy: 20.0,
            gesture: phase(step == 1, false, false, now_ms as f64 / 1000.0),
        });
    }
    motion.release(now_ms);
    assert!(motion.velocity().y < 0.0, "fast drag launches glide");
    for _ in 0..4 {
        now_ms += 16;
        let delta = motion.advance(now_ms);
        mods.tick(now_ms as f64);
        mods.pointer(copy, PointerEvent::Wheel {
            x: cx, y: cy, dx: 0.0, dy: -delta.y,
            gesture: phase(false, false, true, now_ms as f64 / 1000.0),
        });
    }
    let after_glide = layout(&mut mods, copy, size);
    assert!(list_offset(&after_glide, "ag-list") > 125.0, "flick glides past lift offset");

    // 2. Touch braking stops the glide without focusing any row.
    motion.stop();
    now_ms += 16;
    mods.tick(now_ms as f64);
    mods.pointer(copy, PointerEvent::Wheel {
        x: cx, y: cy, dx: 0.0, dy: 0.0,
        gesture: phase(false, true, true, now_ms as f64 / 1000.0),
    });
    let rested = list_offset(&layout(&mut mods, copy, size), "ag-list");
    mods.tick((now_ms + 32) as f64);
    assert_eq!(list_offset(&layout(&mut mods, copy, size), "ag-list"), rested);
    assert!(mods.take_requests().is_empty(), "scroll and brake focus no row");

    // 3. Sparse moves 50 ms apart (25 px × 2) still launch a mid-list flick.
    now_ms += 100;
    motion.begin(now_ms);
    for step in 0..2 {
        now_ms += 50;
        motion.track(Vec2::new(0.0, -25.0), now_ms);
        mods.tick(now_ms as f64);
        mods.pointer(copy, PointerEvent::Wheel {
            x: cx, y: cy, dx: 0.0, dy: 25.0,
            gesture: phase(step == 0, false, false, now_ms as f64 / 1000.0),
        });
    }
    motion.release(now_ms);
    let sparse_lift = list_offset(&layout(&mut mods, copy, size), "ag-list");
    assert!(motion.velocity().y < 0.0, "50 ms sparse moves launch a flick");
    for _ in 0..10 {
        now_ms += 16;
        let delta = motion.advance(now_ms);
        if delta == Vec2::ZERO {
            break;
        }
        mods.tick(now_ms as f64);
        mods.pointer(copy, PointerEvent::Wheel {
            x: cx, y: cy, dx: 0.0, dy: -delta.y,
            gesture: phase(false, false, true, now_ms as f64 / 1000.0),
        });
    }
    let sparse_after = list_offset(&layout(&mut mods, copy, size), "ag-list");
    assert!(sparse_after > sparse_lift + 5.0, "sparse flick glided: {sparse_lift} -> {sparse_after}");
    motion.stop();
    mods.pointer(copy, PointerEvent::Wheel {
        x: cx, y: cy, dx: 0.0, dy: 0.0,
        gesture: phase(false, true, true, now_ms as f64 / 1000.0),
    });

    // 4. Clean tap on the first fully visible row focuses it once.
    let visible = layout(&mut mods, copy, size);
    let (row_id, row_rect) = (0..120)
        .find_map(|i| {
            let key = format!("ag-test-{i}");
            let hit = visible.iter().find(|h| h.key == key)?;
            let r = hit.rect;
            (r.h > 0.0 && r.y >= list_rect.y && r.y + r.h <= list_rect.y + list_rect.h)
                .then(|| (format!("test-{i}"), r))
        })
        .expect("a row must be fully visible after scrolling");
    let tx = row_rect.x + row_rect.w * 0.5;
    let ty = row_rect.y + row_rect.h * 0.5;
    mods.pointer(copy, PointerEvent::Move { x: tx, y: ty });
    mods.pointer(copy, PointerEvent::Down { x: tx, y: ty, button: Button::Left, click_count: 1 });
    mods.pointer(copy, PointerEvent::Up { x: tx, y: ty, button: Button::Left });
    mods.pointer(copy, PointerEvent::Leave);
    let requests = mods.take_requests();
    assert_eq!(requests.len(), 1);
    assert!(
        matches!(&requests[0], Request::Run { name, args, .. } if name == "FocusAgent" && args["id"] == row_id),
        "expected FocusAgent for {row_id}, got {requests:?}"
    );

    // 5. Dragging 400 px back down returns to the top without residual overshoot.
    let before_top = list_offset(&layout(&mut mods, copy, size), "ag-list");
    assert!(before_top > 0.0);
    now_ms += 100;
    mods.pointer(copy, PointerEvent::Wheel {
        x: cx, y: cy, dx: 0.0, dy: -400.0,
        gesture: phase(true, false, false, now_ms as f64 / 1000.0),
    });
    now_ms += 16;
    mods.pointer(copy, PointerEvent::Wheel {
        x: cx, y: cy, dx: 0.0, dy: 0.0,
        gesture: phase(false, true, false, now_ms as f64 / 1000.0),
    });
    now_ms += 800;
    mods.tick(now_ms as f64);
    assert_eq!(list_offset(&layout(&mut mods, copy, size), "ag-list"), 0.0);

    // 6. Short flick (50 ms pause + 6 px + 12 ms + 64 px) keeps gliding through
    //    an agent status refresh (`rows[0].status = "working"`).
    motion.begin(now_ms);
    now_ms += 50;
    motion.track(Vec2::new(0.0, -6.0), now_ms);
    now_ms += 12;
    motion.track(Vec2::new(0.0, -64.0), now_ms);
    mods.tick(now_ms as f64);
    mods.pointer(copy, PointerEvent::Wheel {
        x: cx, y: cy, dx: 0.0, dy: 70.0,
        gesture: phase(true, false, false, now_ms as f64 / 1000.0),
    });
    motion.release(now_ms);
    let lifted = list_offset(&layout(&mut mods, copy, size), "ag-list");
    assert!(motion.velocity().y < 0.0, "short flick launches a glide");
    rows[0]["status"] = json!("working");
    rows[0]["section"] = json!("Working");
    mods.publish("agents", Value::Array(rows));
    let after_publish = list_offset(&layout(&mut mods, copy, size), "ag-list");
    for _ in 0..10 {
        now_ms += 16;
        let delta = motion.advance(now_ms);
        if delta == Vec2::ZERO {
            break;
        }
        mods.tick(now_ms as f64);
        mods.pointer(copy, PointerEvent::Wheel {
            x: cx, y: cy, dx: 0.0, dy: -delta.y,
            gesture: phase(false, false, true, now_ms as f64 / 1000.0),
        });
        layout(&mut mods, copy, size);
    }
    let after_refresh = list_offset(&layout(&mut mods, copy, size), "ag-list");
    assert!(
        after_refresh > after_publish + 5.0 && after_refresh > lifted + 5.0,
        "glide survives status refresh: {lifted} -> {after_publish} -> {after_refresh}"
    );
}
