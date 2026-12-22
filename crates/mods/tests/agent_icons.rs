use graffitty_mods::{Draw, Mods, MonospaceMeasure, Options};
use serde_json::{Value, json};

fn host() -> Mods {
    let mut mods = Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap();
    mods.set_theme(
        json!({"foreground":"#e4e4e7", "dim":"#8b93a1", "idle":"#8b93a1", "working":"#8ab4f8",
        "hover":"#ffffff0f", "input":"#28282f", "selected":"#12a64f", "blocked":"#ffd078", "done":"#89ddbd"}),
    );
    mods
}

fn folder(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/godot/project/mods")
        .join(name)
}

fn agent(provider: &str, status: &str) -> Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    json!({"provider":provider, "status":status, "name":provider, "label":status,
        "logo":if provider == "codex" { "codex.png" } else { "pi.svg" }, "symbol":"",
        "since":now - 125, "icon":"circle-x.svg", "tint":"#a0a0a0", "spinning":false,
        "tooltip":"Agent status", "session":"", "queued":0, "queued_label":"Queued", "detail":""})
}

fn assert_logo(frame: &graffitty_mods::Frame, provider: &str, offline: bool) {
    let filename = if provider == "codex" {
        "codex.png"
    } else {
        "pi.svg"
    };
    let (gray, alpha) = frame
        .draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Image {
                path,
                grayscale,
                opacity,
                ..
            } if path == filename => Some((*grayscale, *opacity)),
            _ => None,
        })
        .expect("Codex and Pi use original-colour artwork, independent of text tint");
    assert_eq!(gray, offline);
    assert!((alpha - if offline { 0.55 } else { 1.0 }).abs() < 0.001);
}

#[test]
fn retained_badges_desaturate_offline_icons_without_losing_the_elapsed_time() {
    let mut mods = host();
    for provider in ["codex", "pi"] {
        for props in [
            json!({}),
            json!({"compact":true, "row":true}),
            json!({"compact":true, "row":false}),
        ] {
            let copy = mods.load(&folder("pane-status"), props).unwrap();
            for status in ["busy", "offline", "idle"] {
                mods.publish("resources", json!({"pane":"t1", "kind":"terminal", "label":"Pane", "status":"running",
                    "status_label":"Running", "cpu":"0%", "memory":"1M", "metrics":[], "tooltip":"Pane",
                    "agent":agent(provider, status)}));
                let frame = mods
                    .frame(copy, (600.0, 300.0), &mut MonospaceMeasure)
                    .unwrap();
                assert_logo(&frame, provider, status == "offline");
                assert!(
                    mods.texts(copy).iter().any(|text| text == "2m"),
                    "Duration remains visible while offline"
                );
            }
            mods.unload(copy);
        }
        let strip = mods
            .load(&folder("pane-strip"), json!({"pane":"t1"}))
            .unwrap();
        for status in ["busy", "offline", "idle"] {
            mods.publish(
                "pane/t1",
                json!({"label":"Pane", "cpu":"0%", "memory":"1M", "agent":agent(provider, status)}),
            );
            assert_logo(
                &mods
                    .frame(strip, (300.0, 200.0), &mut MonospaceMeasure)
                    .unwrap(),
                provider,
                status == "offline",
            );
        }
        let menu = mods
            .load(
                &folder("tab-menu"),
                json!({"item":{"title":"Tab", "ordinal":1}, "font_size":16,
            "foreground":"#ffffff", "background":"#202126", "badges":[agent(provider, "offline")]}),
            )
            .unwrap();
        assert_logo(
            &mods
                .frame(menu, (600.0, 100.0), &mut MonospaceMeasure)
                .unwrap(),
            provider,
            true,
        );
    }
}

#[test]
fn agents_keep_pi_coloured_and_desaturate_offline_children() {
    let mut mods = host();
    mods.publish("agents", json!([{"id":"parent", "key":"t1", "provider":"pi", "status":"working", "section":"Working",
        "title":"Live Pi", "at":0, "focused":false, "pinned":false, "subs":[
            {"key":"t2", "host_id":1, "kind":"agent", "icon":"codex", "status":"offline", "title":"Offline Codex", "lines":["└"]}
        ]}]));
    let copy = mods.load(&folder("agents"), json!({})).unwrap();
    let frame = mods
        .frame(copy, (300.0, 300.0), &mut MonospaceMeasure)
        .unwrap();
    assert_logo(&frame, "pi", false);
    assert_logo(&frame, "codex", true);
}

#[test]
fn agents_paint_the_selected_row_for_each_source_window() {
    let mut mods = host();
    let selected = "#12a64f";
    let color = graffitty_mods::Color::parse(selected, &Default::default()).unwrap();
    mods.publish(
        "agents",
        json!([{"id":"parent", "key":"t1", "provider":"pi", "status":"idle",
        "section":"Pinned", "title":"Parent", "at":0, "pinned":true, "focused":true, "subs":[
            {"key":"t2", "row_id":"child", "host_id":1, "kind":"agent", "icon":"codex",
             "status":"idle", "focused":false, "title":"Child", "lines":["└"]}
        ]}]),
    );
    for compact in [false, true] {
        mods.publish("agent_selection@1", json!("parent"));
        mods.publish("agent_selection@2", json!("child"));
        let views = [1, 2].map(|window| {
            mods.load(
                &folder("agents"),
                json!({"window":window, "compact":compact}),
            )
            .unwrap()
        });
        let child = if compact {
            "ag-sub-parent|t2"
        } else {
            "sub-parent|t2"
        };
        let check = |mods: &mut Mods, view, key| {
            let frame = mods
                .frame(view, (300.0, 300.0), &mut MonospaceMeasure)
                .unwrap();
            let fills: Vec<_> = frame
                .draws
                .iter()
                .filter_map(|draw| match draw {
                    Draw::Rect {
                        rect, color: fill, ..
                    } if *fill == color => Some(*rect),
                    _ => None,
                })
                .collect();
            let row = frame.hits.iter().find(|hit| hit.key == key).unwrap();
            assert_eq!(fills, [row.rect]);
        };
        check(&mut mods, views[0], "ag-parent");
        check(&mut mods, views[1], child);
        mods.publish("agent_selection@1", json!("child"));
        assert!(mods.needs_frame(views[0]));
        assert!(!mods.needs_frame(views[1]));
        check(&mut mods, views[0], child);
        for view in views {
            mods.unload(view);
        }
    }
}

#[test]
fn agent_rows_reveal_immediately_then_fit_once_in_both_layouts() {
    use graffitty_mods::{engine::Button, PointerEvent, Request};
    let mut mods = host();
    mods.publish("agents", json!([{
        "id":"parent", "key":"t1", "provider":"pi", "status":"working",
        "section":"Working", "title":"Parent", "at":0, "pinned":false, "subs":[
            {"key":"t2", "row_id":"child", "kind":"agent", "icon":"codex",
             "status":"idle", "title":"Child", "lines":["└"]}
        ]
    }]));
    for compact in [false, true] {
        let view = mods.load(&folder("agents"), json!({"compact":compact})).unwrap();
        let child = if compact { "ag-sub-parent|t2" } else { "sub-parent|t2" };
        for (key, id) in [("ag-parent", "parent"), (child, "child")] {
            let frame = mods.frame(view, (300., 300.), &mut MonospaceMeasure).unwrap();
            let rect = frame.hits.iter().find(|h| h.key == key).unwrap().rect;
            let (x, y) = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
            let click = |mods: &mut Mods, click_count| {
                mods.pointer(view, PointerEvent::Down { x, y, button: Button::Left, click_count });
                mods.pointer(view, PointerEvent::Up { x, y, button: Button::Left });
                mods.take_requests()
            };
            let check = |requests: Vec<Request>, fit| {
                assert!(matches!(requests.as_slice(), [Request::Run { name, args, .. }]
                    if name == "FocusAgent" && *args == json!({"id": id, "fit": fit})),
                    "{key} fit={fit}: {requests:?}");
            };
            for (first, second) in [(1, 2), (3, 4), (1, 1)] {
                check(click(&mut mods, first), false);
                let due = mods.next_timer_deadline().unwrap();
                mods.tick(due - 100.);
                mods.frame(view, (300., 300.), &mut MonospaceMeasure).unwrap();
                check(click(&mut mods, second), true);
                mods.tick(due + 500.);
                assert!(mods.take_requests().is_empty(), "late reveal after fit");
            }
            check(click(&mut mods, 1), false);
            let due = mods.next_timer_deadline().unwrap();
            mods.pointer(view, PointerEvent::Down { x, y, button: Button::Left, click_count: 2 });
            mods.tick(due + 100.);
            assert!(mods.take_requests().is_empty(), "held second press revealed early");
            mods.pointer(view, PointerEvent::Up { x, y, button: Button::Left });
            check(mods.take_requests(), true);
            // The rest of a native multi-click after that fit does nothing.
            for count in [3, 4] {
                assert!(click(&mut mods, count).is_empty(), "{key} click {count} after fit");
            }
            let due = mods.next_timer_deadline().unwrap();
            mods.tick(due + 500.);
            assert!(mods.take_requests().is_empty(), "late action after a triple click");

            check(click(&mut mods, 1), false);
            let due = mods.next_timer_deadline().unwrap();
            mods.tick(due);
            assert!(mods.take_requests().is_empty(), "timer must never focus");
            mods.tick(due + 500.);
            assert!(mods.take_requests().is_empty(), "repeated single click");

            // Past our window but inside the platform's double-click
            // interval, the second press still fits once, never reveals.
            check(click(&mut mods, 2), true);
            mods.tick(due + 1000.);
            assert!(mods.take_requests().is_empty(), "late double click also revealed");
            // A fresh press after that fit is a single click again.
            check(click(&mut mods, 2), false);
            let due = mods.next_timer_deadline().unwrap();
            mods.tick(due);
            assert!(mods.take_requests().is_empty(), "timer must never focus");
        }
        // A native count of two on a different row must never fit it.
        for (key, click_count) in [("ag-parent", 1), (child, 2)] {
            let frame = mods.frame(view, (300., 300.), &mut MonospaceMeasure).unwrap();
            let rect = frame.hits.iter().find(|h| h.key == key).unwrap().rect;
            let (x, y) = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
            mods.pointer(view, PointerEvent::Down { x, y, button: Button::Left, click_count });
            mods.pointer(view, PointerEvent::Up { x, y, button: Button::Left });
            let id = if key == child { "child" } else { "parent" };
            assert!(matches!(mods.take_requests().as_slice(), [Request::Run { name, args, .. }]
                if name == "FocusAgent" && *args == json!({"id": id, "fit": false})));
        }
        mods.tick(mods.next_timer_deadline().unwrap());
        assert!(mods.take_requests().is_empty());
        mods.unload(view);
    }
}

/// GPUI gives every connected row its own `away_id` (mod_panel.rs `agent_rows`),
/// so a terminal, Chromium or file tree under an agent reveals on one click and
/// fits on a double click exactly like an agent row. Only rows without one
/// (the Godot regression host's `host_id` rows) fall back to `FocusPane`.
#[test]
fn connected_resource_rows_reveal_then_fit_like_agent_rows() {
    use graffitty_mods::{engine::Button, PointerEvent, Request};
    let mut mods = host();
    mods.publish("agents", json!([{
        "id":"parent", "key":"t1", "provider":"pi", "status":"working",
        "section":"Working", "title":"Parent", "at":0, "pinned":false, "subs":[
            {"key":"c3", "away_id":"main/c3", "kind":"chromium", "icon":"chromium",
             "status":"", "title":"Docs", "lines":["├"]},
            {"key":"t4", "host_id":7, "kind":"terminal", "icon":"terminal",
             "status":"", "title":"Shell", "lines":["└"]}
        ]
    }]));
    for compact in [false, true] {
        let view = mods.load(&folder("agents"), json!({"compact":compact})).unwrap();
        let (docs, shell) = if compact {
            ("ag-sub-parent|c3", "ag-sub-parent|t4")
        } else {
            ("sub-parent|c3", "sub-parent|t4")
        };
        let click = |mods: &mut Mods, key: &str, click_count| {
            let frame = mods.frame(view, (300., 300.), &mut MonospaceMeasure).unwrap();
            let rect = frame.hits.iter().find(|h| h.key == key).unwrap_or_else(|| panic!("{key}")).rect;
            let (x, y) = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
            mods.pointer(view, PointerEvent::Down { x, y, button: Button::Left, click_count });
            mods.pointer(view, PointerEvent::Up { x, y, button: Button::Left });
            mods.take_requests()
        };
        let focus = |requests: Vec<Request>| match requests.as_slice() {
            [Request::Run { name, args, .. }] => (name.clone(), args.clone()),
            other => panic!("expected one request, got {other:?}"),
        };
        // compact: the non-agent row may not have its own compact row; the
        // expanded layout always lists it.
        let frame = mods.frame(view, (300., 300.), &mut MonospaceMeasure).unwrap();
        if frame.hits.iter().any(|h| h.key == docs) {
            assert_eq!(focus(click(&mut mods, docs, 1)), ("FocusAgent".into(), json!({"id":"main/c3", "fit":false})));
            assert_eq!(focus(click(&mut mods, docs, 2)), ("FocusAgent".into(), json!({"id":"main/c3", "fit":true})));
            let due = mods.next_timer_deadline().unwrap();
            mods.tick(due + 500.);
            assert!(mods.take_requests().is_empty(), "late reveal after fit");
        } else {
            assert!(compact, "the expanded layout lists every connected row");
        }
        if frame.hits.iter().any(|h| h.key == shell) {
            for count in [1, 2] {
                assert_eq!(focus(click(&mut mods, shell, count)), ("FocusPane".into(), json!({"host":7, "key":"t4"})),
                    "a row without away_id keeps the host's own focus (click {count})");
            }
        }
        mods.tick(mods.next_timer_deadline().unwrap_or(0.) + 500.);
        mods.take_requests();
        mods.unload(view);
    }
}

/// Pin and fold sit inside the agent row: they never move the camera, and the
/// row's next click after them is a fresh single click, never a stale fit.
#[test]
fn pin_and_fold_never_focus_and_leave_no_pending_double_click() {
    use graffitty_mods::{engine::Button, PointerEvent, Request};
    let mut mods = host();
    mods.publish("agents", json!([{
        "id":"parent", "key":"t1", "provider":"pi", "status":"working",
        "section":"Working", "title":"Parent", "at":0, "pinned":false, "subs":[
            {"key":"t2", "row_id":"child", "kind":"agent", "icon":"codex",
             "status":"idle", "title":"Child", "lines":["└"]}
        ]
    }]));
    let view = mods.load(&folder("agents"), json!({})).unwrap();
    let centre = |mods: &mut Mods, key: &str| {
        let frame = mods.frame(view, (300., 300.), &mut MonospaceMeasure).unwrap();
        let rect = frame.hits.iter().find(|h| h.key == key).unwrap_or_else(|| panic!("{key}")).rect;
        (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5)
    };
    let press = |mods: &mut Mods, (x, y): (f32, f32), click_count| {
        mods.pointer(view, PointerEvent::Down { x, y, button: Button::Left, click_count });
        mods.pointer(view, PointerEvent::Up { x, y, button: Button::Left });
        mods.take_requests()
    };
    let reveal = |requests: Vec<Request>, fit| {
        assert!(matches!(requests.as_slice(), [Request::Run { name, args, .. }]
            if name == "FocusAgent" && *args == json!({"id": "parent", "fit": fit})), "fit={fit}: {requests:?}");
    };
    for control in ["fold-parent", "pin-parent"] {
        let row = centre(&mut mods, "ag-parent");
        reveal(press(&mut mods, row, 1), false);
        // The pin shows only while the row is hovered.
        mods.pointer(view, PointerEvent::Move { x: row.0, y: row.1 });
        let at = centre(&mut mods, control);
        let requests = press(&mut mods, at, 2);
        assert!(requests.iter().all(|r| !matches!(r, Request::Run { name, .. } if name == "FocusAgent")),
            "{control} moved the camera: {requests:?}");
        // Unfold again so the next round sees the same rows.
        if control == "fold-parent" {
            let at = centre(&mut mods, control);
            press(&mut mods, at, 1);
        }
        let row = centre(&mut mods, "ag-parent");
        reveal(press(&mut mods, row, 1), false);
        mods.tick(mods.next_timer_deadline().unwrap() + 500.);
        assert!(mods.take_requests().is_empty(), "{control}: late action");
    }
    mods.unload(view);
}

#[test]
fn pane_status_agent_tooltip_includes_session_only_in_full_mode() {
    let mut mods = host();
    let sample = json!({
        "pane": "t1",
        "kind": "terminal",
        "label": "Pane t1",
        "status": "running",
        "status_label": "running",
        "message": "",
        "cpu": "4%",
        "memory": "32M",
        "metrics": [],
        "tooltip": "Pane t1 · running\nCPU  4.0%\nMemory  32.0 MiB\n\nClaude · idle\nSession smoke-session\n0 messages awaiting delivery",
        "agent": {
            "provider": "claude",
            "name": "Claude",
            "status": "idle",
            "label": "Done",
            "since": 0,
            "queued": 0,
            "queued_label": "0 messages awaiting delivery",
            "session": "Session smoke-session",
            "detail": ""
        }
    });
    mods.publish("resources", sample);

    let full = mods.load(&folder("pane-status"), json!({})).unwrap();
    let frame = mods.frame(full, (360.0, 260.0), &mut MonospaceMeasure).unwrap();
    let hit = frame.hits.iter().find(|h| h.key == "agent").expect("full monitor exposes agent hit rect");
    let tip = mods
        .tooltip(full, hit.rect.x + hit.rect.w * 0.5, hit.rect.y + hit.rect.h * 0.5)
        .expect("full monitor agent tooltip");
    assert!(tip.contains("Claude · Done"), "full tooltip includes provider and status label: {tip}");
    assert!(tip.contains("smoke-session"), "full monitor agent tooltip shows session identity: {tip}");
    mods.unload(full);

    for props in [json!({"compact": true, "row": true}), json!({"compact": true, "row": false})] {
        let compact = mods.load(&folder("pane-status"), props.clone()).unwrap();
        let frame = mods.frame(compact, (600.0, 300.0), &mut MonospaceMeasure).unwrap();
        let hit = frame.hits.iter().find(|h| h.key == "agent").expect("compact monitor exposes agent hit rect");
        let tip = mods
            .tooltip(compact, hit.rect.x + hit.rect.w * 0.5, hit.rect.y + hit.rect.h * 0.5)
            .expect("compact monitor agent tooltip");
        assert!(tip.contains("Claude · Done"), "{props}: compact agent tooltip shows status label: {tip}");
        assert!(!tip.contains("smoke-session"), "{props}: compact agent tooltip omits session ID: {tip}");
        mods.unload(compact);
    }

    // Pane strip (`pane/<key>`, fed by `agent_badge::badge()`) shows status without session ID.
    let strip = mods.load(&folder("pane-strip"), json!({"pane": "t1"})).unwrap();
    mods.publish(
        "pane/t1",
        json!({
            "label": ".1 (t1)",
            "cpu": "4%",
            "memory": "32M",
            "agent": {
                "provider": "claude",
                "logo": "claude-code.svg",
                "name": "Claude",
                "symbol": "",
                "status": "idle",
                "status_label": "Done",
                "icon": "circle-check.svg",
                "tint": "#89ddbd",
                "spinning": false,
                "since": null,
                "tooltip": "Claude · Done"
            }
        }),
    );
    let frame = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    let hit = frame.hits.iter().find(|h| h.key == "agent").expect("pane strip exposes agent hit rect");
    let tip = mods
        .tooltip(strip, hit.rect.x + hit.rect.w * 0.5, hit.rect.y + hit.rect.h * 0.5)
        .expect("pane strip agent tooltip");
    assert!(tip.contains("Claude · Done"), "pane strip agent tooltip shows status label: {tip}");
    assert!(!tip.contains("smoke-session"), "pane strip agent tooltip omits session ID: {tip}");
    mods.unload(strip);
}

#[test]
fn working_spinner_keeps_spin_without_rerendering_until_status_changes() {
    let mut mods = host();
    let copy = mods
        .load_source(
            "working-spinner",
            r#"
import { View, svg } from 'graffitty-ui';
import { props } from 'graffitty';
export default class extends View {
  render() {
    globalThis.__spinner_renders = (globalThis.__spinner_renders || 0) + 1;
    return svg("loader-circle.svg").size(48).when(props().working, icon => icon.spin(2000));
  }
}
"#,
            json!({"working": true}),
        )
        .unwrap();

    let spinner_state = |frame: &graffitty_mods::Frame| {
        frame
            .draws
            .iter()
            .find_map(|draw| match draw {
                Draw::Svg { path, rect, spin_ms, .. } if path == "loader-circle.svg" => Some((*rect, *spin_ms)),
                _ => None,
            })
            .expect("loader-circle.svg draw present")
    };

    let first = mods.frame(copy, (64.0, 64.0), &mut MonospaceMeasure).unwrap();
    let (rect, spin_ms) = spinner_state(&first);
    assert_eq!((rect.w, rect.h), (48.0, 48.0));
    assert_eq!(spin_ms, Some(2000.0));
    assert_eq!(mods.eval(copy, "globalThis.__spinner_renders").unwrap(), "1");

    // Spinning runs on the frontend clock without dirtying or re-running the mod.
    assert!(!mods.needs_frame(copy));
    assert!(mods.next_timer_deadline().is_none());
    assert!(!mods.tick(240.0));
    assert!(!mods.needs_frame(copy));
    let still_spinning = mods.frame(copy, (64.0, 64.0), &mut MonospaceMeasure).unwrap();
    assert_eq!(spinner_state(&still_spinning).1, Some(2000.0));
    assert_eq!(mods.eval(copy, "globalThis.__spinner_renders").unwrap(), "1");

    // Turning off working invalidates once and clears spin_ms.
    assert!(mods.set_props(copy, json!({"working": false})));
    assert!(mods.needs_frame(copy));
    let stopped = mods.frame(copy, (64.0, 64.0), &mut MonospaceMeasure).unwrap();
    assert_eq!(spinner_state(&stopped).1, None);
    assert_eq!(mods.eval(copy, "globalThis.__spinner_renders").unwrap(), "2");

    assert!(!mods.needs_frame(copy));
    assert!(!mods.tick(480.0));
    let stayed_stopped = mods.frame(copy, (64.0, 64.0), &mut MonospaceMeasure).unwrap();
    assert_eq!(spinner_state(&stayed_stopped).1, None);
    assert_eq!(mods.eval(copy, "globalThis.__spinner_renders").unwrap(), "2");
    mods.unload(copy);
}

#[test]
fn pane_strip_renders_custom_svg_unknown_provider_history_tooltip_and_spinner_lifecycle() {
    let mut mods = host();
    let strip = mods.load(&folder("pane-strip"), json!({"pane": "t1"})).unwrap();

    // 1. Standard provider badge with pane id, CPU, memory, and UTC history tooltip.
    let history_tip = "Claude · Done\nRecent status changes · Local time (UTC+00:00)\n2030-01-01 00:31:15 · Done (Claude)\n2030-01-01 00:30:15 · Running (Claude)";
    mods.publish(
        "pane/t1",
        json!({
            "label": "t1",
            "cpu": "0%",
            "memory": "10M",
            "agent": {
                "provider": "claude",
                "logo": "claude-code.svg",
                "name": "Claude",
                "symbol": "",
                "status": "idle",
                "status_label": "Done",
                "icon": "circle-check.svg",
                "tint": "#89ddbd",
                "spinning": false,
                "since": null,
                "tooltip": history_tip
            }
        }),
    );
    let frame = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    assert!(mods.error(strip).is_none(), "strip error: {:?}", mods.error(strip));
    let shown = mods.texts(strip);
    assert!(shown.iter().any(|t| t == "t1") && shown.iter().any(|t| t == "0%") && shown.iter().any(|t| t == "10M"),
        "expected pane id, CPU, memory in {shown:?}");
    let hit = frame.hits.iter().find(|h| h.key == "agent").expect("agent hit rect");
    assert!(hit.rect.w > 0.0 && hit.rect.h > 0.0);
    assert!(!frame.hits.iter().any(|h| h.key == "agent-name"), "known provider logo omits agent-name");
    let tip = mods.tooltip(strip, hit.rect.x + hit.rect.w * 0.5, hit.rect.y + hit.rect.h * 0.5).expect("history tooltip");
    assert!(tip.contains("Done (Claude)") && tip.contains("Running (Claude)") && tip.contains("UTC"), "tooltip: {tip}");

    // 2. Custom node inline SVG icon draws Draw::Svg and omits agent-name.
    let inline_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><circle cx="32" cy="32" r="28" fill="#ffd078"/></svg>"##;
    mods.publish(
        "pane/t1",
        json!({
            "label": "t1",
            "cpu": "0%",
            "memory": "10M",
            "agent": {
                "provider": "",
                "logo": inline_svg,
                "name": "Manual Prompt",
                "symbol": "",
                "status": "idle",
                "status_label": "Done",
                "icon": "circle-check.svg",
                "tint": "#89ddbd",
                "spinning": false,
                "since": null,
                "tooltip": "Manual Prompt · Done"
            }
        }),
    );
    let frame = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    assert!(mods.error(strip).is_none(), "inline svg error: {:?}", mods.error(strip));
    assert!(frame.hits.iter().any(|h| h.key == "agent" && h.rect.w > 0.0 && h.rect.h > 0.0));
    assert!(!frame.hits.iter().any(|h| h.key == "agent-name"), "inline SVG icon must not render agent-name");
    assert!(
        frame.draws.iter().any(|d| matches!(d, Draw::Svg { path, spin_ms: None, .. } if path.starts_with("<svg"))),
        "inline SVG must emit Draw::Svg"
    );

    // 3. Unknown provider without logo renders its name label.
    mods.publish(
        "pane/t1",
        json!({
            "label": "t1",
            "cpu": "0%",
            "memory": "10M",
            "agent": {
                "provider": "gemini",
                "logo": null,
                "name": "gemini",
                "symbol": "",
                "status": "waiting",
                "status_label": "Waiting",
                "icon": "circle-pause.svg",
                "tint": "#ffd078",
                "spinning": false,
                "since": null,
                "tooltip": "gemini · Waiting"
            }
        }),
    );
    let frame = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    assert!(frame.hits.iter().any(|h| h.key == "agent-name" && h.rect.w > 0.0 && h.rect.h > 0.0));
    assert!(mods.texts(strip).iter().any(|t| t == "gemini"));

    // 4. Stationary icons never spin, and busy -> shell (null) -> busy restores spin_ms.
    for (status, icon) in [
        ("idle", "circle-check.svg"),
        ("waiting", "circle-pause.svg"),
        ("offline", "circle-x.svg"),
        ("error", "circle-alert.svg"),
        ("unknown", "circle-question-mark.svg"),
    ] {
        mods.publish(
            "pane/t1",
            json!({
                "label": "t1", "cpu": "0%", "memory": "10M",
                "agent": {
                    "provider": "codex", "logo": "codex.png", "name": "Codex", "symbol": "",
                    "status": status, "status_label": status, "icon": icon, "tint": "#a0a0a0",
                    "spinning": false, "since": null, "tooltip": "Codex"
                }
            }),
        );
        let frame = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
        assert!(
            frame.draws.iter().any(|d| matches!(d, Draw::Svg { path, spin_ms: None, .. } if path == icon)),
            "stationary icon {icon} for {status}"
        );
        assert!(
            !frame.draws.iter().any(|d| matches!(d, Draw::Svg { spin_ms: Some(_), .. })),
            "{status} must not spin"
        );
    }

    let busy_payload = json!({
        "label": "t1", "cpu": "0%", "memory": "10M",
        "agent": {
            "provider": "codex", "logo": "codex.png", "name": "Codex", "symbol": "",
            "status": "busy", "status_label": "Running", "icon": "loader-circle.svg", "tint": "#8ab4f8",
            "spinning": true, "since": null, "tooltip": "Codex · Running"
        }
    });
    mods.publish("pane/t1", busy_payload.clone());
    let busy1 = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    assert!(busy1.draws.iter().any(|d| matches!(d, Draw::Svg { path, spin_ms: Some(ms), .. } if path == "loader-circle.svg" && (*ms - 2000.0).abs() < 0.01)));

    mods.publish("pane/t1", json!({"label": "t1", "cpu": "0%", "memory": "10M", "agent": null}));
    let shell = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    assert!(!shell.hits.iter().any(|h| h.key == "agent"), "shell hides agent badge");

    mods.publish("pane/t1", busy_payload);
    let busy2 = mods.frame(strip, (300.0, 200.0), &mut MonospaceMeasure).unwrap();
    assert!(busy2.draws.iter().any(|d| matches!(d, Draw::Svg { path, spin_ms: Some(ms), .. } if path == "loader-circle.svg" && (*ms - 2000.0).abs() < 0.01)));
    mods.unload(strip);
}

#[test]
fn agents_mod_sections_fold_pin_captions_compact_tooltips_and_empty_state() {
    use graffitty_mods::{PointerEvent, Request, engine::Button};

    let mut mods = host();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let titles = [
        "Review the release",
        "Permission needed",
        "Tests complete",
        "Implement the agent list",
        "Ready for a task",
    ];
    let providers = ["claude", "pi", "codex", "pi", "opencode"];
    let statuses = ["idle", "blocked", "done", "working", "idle"];
    let sections = ["Pinned", "Needs you", "Done", "Working", "Idle"];

    let mut rows: Vec<Value> = (0..5)
        .map(|i| {
            let mut row = json!({
                "id": format!("test-{i}"),
                "key": format!("t{}", i + 1),
                "title": titles[i],
                "provider": providers[i],
                "status": statuses[i],
                "section": sections[i],
                "at": now - (i as u64) * 70,
                "focused": false,
                "pinned": i == 0,
                "remote": "",
                "session": ""
            });
            if i == 3 {
                row["subs"] = json!([{
                    "key": "t9",
                    "kind": "chromium",
                    "title": "Docs",
                    "status": "",
                    "icon": "chromium",
                    "lines": ["└"],
                    "host_id": 1
                }]);
            }
            row
        })
        .collect();
    mods.publish("agents", Value::Array(rows.clone()));

    let view = mods.load(&folder("agents"), json!({})).unwrap();
    let render = |mods: &mut Mods, size: (f32, f32)| {
        let frame = mods.frame(view, size, &mut MonospaceMeasure).unwrap();
        assert!(mods.error(view).is_none(), "agents mod error: {:?}", mods.error(view));
        frame
    };
    let hit_rect = |frame: &graffitty_mods::Frame, key: &str| {
        frame.hits.iter().find(|h| h.key == key).unwrap_or_else(|| panic!("missing hit {key}")).rect
    };
    let click_key = |mods: &mut Mods, key: &str, size: (f32, f32)| {
        let frame = mods.frame(view, size, &mut MonospaceMeasure).unwrap();
        let r = frame.hits.iter().find(|h| h.key == key).unwrap_or_else(|| panic!("missing hit {key}")).rect;
        let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        mods.pointer(view, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 });
        mods.pointer(view, PointerEvent::Up { x, y, button: Button::Left });
        mods.take_requests()
    };

    // 1. Five section headers with counts, row titles, connected pane, and elapsed times.
    let frame = render(&mut mods, (300.0, 500.0));
    let shown = mods.texts(view);
    for expected in [
        "Pinned  1", "Needs you  1", "Done  1", "Working  1", "Idle  1",
        "Review the release", "Docs", "<1m", "2m",
    ] {
        assert!(shown.iter().any(|t| t == expected), "missing {expected:?} in {shown:?}");
    }
    assert!(frame.hits.iter().any(|h| h.key == "sub-test-3|t9"));
    assert!(frame.hits.iter().any(|h| h.key == "fold-test-3"));

    // 2. Folding connected panes hides sub-row and displays the folded count.
    assert!(click_key(&mut mods, "fold-test-3", (300.0, 500.0)).is_empty());
    let frame = render(&mut mods, (300.0, 500.0));
    assert!(!frame.hits.iter().any(|h| h.key == "sub-test-3|t9"));
    assert!(mods.texts(view).iter().any(|t| t == "1"), "folded count missing");

    // 3. Section header folds and unfolds its members.
    assert!(click_key(&mut mods, "sec-Done", (300.0, 500.0)).is_empty());
    render(&mut mods, (300.0, 500.0));
    let folded_texts = mods.texts(view);
    assert!(!folded_texts.iter().any(|t| t == "Tests complete"));
    assert!(folded_texts.iter().any(|t| t == "›"));
    assert!(click_key(&mut mods, "sec-Done", (300.0, 500.0)).is_empty());
    render(&mut mods, (300.0, 500.0));
    assert!(mods.texts(view).iter().any(|t| t == "Tests complete"));

    // 4. Hovering a row replaces elapsed time with the pin control; clicking emits PinAgent without focusing.
    let frame = render(&mut mods, (300.0, 500.0));
    assert!(frame.hits.iter().any(|h| h.key == "time-test-0"));
    assert!(!frame.hits.iter().any(|h| h.key == "pin-test-0"));
    let row0 = hit_rect(&frame, "ag-test-0");
    mods.pointer(view, PointerEvent::Move { x: row0.x + row0.w * 0.5, y: row0.y + row0.h * 0.5 });
    let hovered = render(&mut mods, (300.0, 500.0));
    assert!(hovered.hits.iter().any(|h| h.key == "pin-test-0"));
    assert!(!hovered.hits.iter().any(|h| h.key == "time-test-0"));
    let pin_requests = click_key(&mut mods, "pin-test-0", (300.0, 500.0));
    assert!(
        matches!(pin_requests.as_slice(), [Request::Run { name, args, .. }]
            if name == "PinAgent" && *args == json!({"id": "test-0", "pinned": false})),
        "unexpected pin requests: {pin_requests:?}"
    );

    // 5. Title-only updates keep folded connected panes hidden.
    rows[0]["title"] = json!("Retitled");
    mods.publish("agents", Value::Array(rows.clone()));
    let frame = render(&mut mods, (300.0, 500.0));
    assert!(mods.texts(view).iter().any(|t| t == "Retitled"));
    assert!(!frame.hits.iter().any(|h| h.key == "sub-test-3|t9"), "fold state lost on title update");

    // 6. Server/session captions deduplicate consecutive identical groups, omit local server, and resist height shrink.
    let contexts = [("", "work"), ("", "work"), ("build", "api"), ("build", "api"), ("build", "web")];
    for (i, (remote, session)) in contexts.iter().enumerate() {
        rows[i]["section"] = json!("Idle");
        rows[i]["status"] = json!("idle");
        rows[i]["remote"] = json!(remote);
        rows[i]["session"] = json!(session);
    }
    mods.publish("agents", Value::Array(rows.clone()));
    let frame = render(&mut mods, (300.0, 500.0));
    let shown = mods.texts(view);
    assert_eq!(shown.iter().filter(|t| *t == "work").count(), 1, "local session caption: {shown:?}");
    assert_eq!(shown.iter().filter(|t| *t == "build · api").count(), 1, "deduped remote caption: {shown:?}");
    assert_eq!(shown.iter().filter(|t| *t == "build · web").count(), 1, "second remote caption: {shown:?}");
    for i in [0, 2, 4] {
        let cap = hit_rect(&frame, &format!("ctx-test-{i}"));
        let row = hit_rect(&frame, &format!("ag-test-{i}"));
        assert!(cap.w > 0.0 && cap.h > 0.0 && cap.y + cap.h <= row.y, "caption {i} above row: {cap:?} vs {row:?}");
    }
    let full_caption_h = hit_rect(&frame, "ctx-test-0").h;
    assert!(full_caption_h > 8.0);
    let short = render(&mut mods, (300.0, 120.0));
    assert_eq!(hit_rect(&short, "ctx-test-0").h, full_caption_h, "overflowing list must scroll, not squash captions");
    assert!(
        short.hits.iter().find(|h| h.key == "ag-list").and_then(|h| h.scroll.as_ref()).is_some_and(|s| s.overflows()),
        "ag-list must overflow and scroll at 120 px height"
    );

    // 7. Compact mode numbers rows, hides headers, exposes computer/session/title tooltips, and routes background children.
    assert!(mods.set_props(view, json!({"compact": true})));
    let compact = render(&mut mods, (44.0, 500.0));
    let shown = mods.texts(view);
    for n in ["1", "2", "3", "4", "5"] {
        assert!(shown.iter().any(|t| t == n), "compact number {n} missing in {shown:?}");
    }
    assert!(!shown.iter().any(|t| t == "Idle  5"), "compact mode omits section headers");
    let r2 = hit_rect(&compact, "ag-test-2");
    assert_eq!(
        mods.tooltip(view, r2.x + r2.w * 0.5, r2.y + r2.h * 0.5).as_deref(),
        Some("build · api · Tests complete")
    );
    let r0 = hit_rect(&compact, "ag-test-0");
    assert_eq!(
        mods.tooltip(view, r0.x + r0.w * 0.5, r0.y + r0.h * 0.5).as_deref(),
        Some("This Computer · work · Retitled")
    );

    rows[3]["subs"].as_array_mut().unwrap().push(json!({
        "key": "t17",
        "kind": "agent",
        "title": "Remote child",
        "provider": "pi",
        "icon": "pi",
        "status": "idle",
        "lines": ["└"],
        "row_id": "child",
        "away_id": "child"
    }));
    mods.publish("agents", Value::Array(rows));
    let child_reqs = click_key(&mut mods, "ag-sub-test-3|t17", (44.0, 500.0));
    assert!(matches!(child_reqs.as_slice(), [Request::Run { name, args, .. }]
        if name == "FocusAgent" && *args == json!({"id": "child", "fit": false})));

    // Expanding back restores grouped header and routes the unfolded child identically.
    assert!(mods.set_props(view, json!({"compact": false})));
    render(&mut mods, (300.0, 500.0));
    assert!(mods.texts(view).iter().any(|t| t == "Idle  5"));
    assert!(click_key(&mut mods, "fold-test-3", (300.0, 500.0)).is_empty());
    let expanded_child_reqs = click_key(&mut mods, "sub-test-3|t17", (300.0, 500.0));
    assert!(matches!(expanded_child_reqs.as_slice(), [Request::Run { name, args, .. }]
        if name == "FocusAgent" && *args == json!({"id": "child", "fit": false})));

    // 8. Empty list explains itself.
    mods.publish("agents", json!([]));
    render(&mut mods, (300.0, 300.0));
    assert!(mods.texts(view).iter().any(|t| t.contains("No agent status yet")));
    mods.unload(view);
}

#[test]
fn agents_status_ring_and_done_dot_layout_geometry() {
    let mut mods = host();
    mods.publish(
        "agents",
        json!([
            {"id": "test-0", "key": "t1", "title": "Idle agent", "provider": "claude", "status": "idle", "section": "Idle", "at": 0, "focused": false, "pinned": false, "remote": "", "session": ""},
            {"id": "test-1", "key": "t2", "title": "Done agent", "provider": "claude", "status": "done", "section": "Done", "at": 0, "focused": false, "pinned": false, "remote": "", "session": ""},
            {"id": "test-2", "key": "t3", "title": "Working agent", "provider": "claude", "status": "working", "section": "Working", "at": 0, "focused": false, "pinned": false, "remote": "", "session": ""}
        ]),
    );
    let view = mods.load(&folder("agents"), json!({})).unwrap();
    let mut frame = mods.frame(view, (300.0, 300.0), &mut MonospaceMeasure).unwrap();
    assert!(mods.error(view).is_none());

    let within = |outer: graffitty_mods::Rect, inner: graffitty_mods::Rect| {
        inner.x >= outer.x - 0.5
            && inner.y >= outer.y - 0.5
            && inner.x + inner.w <= outer.x + outer.w + 0.5
            && inner.y + inner.h <= outer.y + outer.h + 0.5
    };

    let idle_hit = frame.hits.iter().find(|h| h.key == "status-test-0").expect("status-test-0 hit").rect;
    let done_hit = frame.hits.iter().find(|h| h.key == "status-test-1").expect("status-test-1 hit").rect;
    let working_hit = frame.hits.iter().find(|h| h.key == "status-test-2").expect("status-test-2 hit").rect;
    assert!(idle_hit.w > 0.0 && idle_hit.h > 0.0);
    assert!(done_hit.w > 0.0 && done_hit.h > 0.0);

    let (ring_rect, ring_width, ring_radius) = frame
        .draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Border { rect, width, radius, .. } if within(idle_hit, *rect) => Some((*rect, *width, *radius)),
            _ => None,
        })
        .expect("idle status draws a circular border ring");
    assert!((ring_rect.w - 7.0).abs() < 0.01 && (ring_rect.h - 7.0).abs() < 0.01, "ring rect: {ring_rect:?}");
    assert_eq!(ring_radius, [4.0; 4]);
    let mean = ring_width.iter().sum::<f32>() / 4.0;
    assert!((mean - 1.5).abs() < 0.01, "ring mean stroke: {ring_width:?}");
    assert!(ring_width.iter().all(|w| (*w - mean).abs() <= 0.5), "1x ring edges within 0.5 px of mean: {ring_width:?}");

    let (dot_rect, dot_radius) = frame
        .draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Rect { rect, radius, .. } if within(done_hit, *rect) => Some((*rect, *radius)),
            _ => None,
        })
        .expect("done status draws a filled dot");
    assert!((dot_rect.w - 7.0).abs() < 0.01 && (dot_rect.h - 7.0).abs() < 0.01, "dot rect: {dot_rect:?}");
    assert_eq!(dot_radius, [4.0; 4]);

    assert!(
        frame.draws.iter().any(|draw| matches!(
            draw,
            Draw::Svg { rect, path, spin_ms: Some(ms), .. }
            if within(working_hit, *rect) && path == "loader-circle.svg" && (*ms - 2000.0).abs() < 0.01
        )),
        "working status draws spinning loader"
    );

    // Panel zoom scales border widths proportionally; renderers must scale their rounding tolerance with zoom.
    frame.scale(1.5);
    let (scaled_rect, scaled_width, scaled_radius) = frame
        .draws
        .iter()
        .find_map(|draw| match draw {
            Draw::Border { rect, width, radius, .. }
                if (rect.w - 10.5).abs() < 0.01 && (rect.h - 10.5).abs() < 0.01 =>
            {
                Some((*rect, *width, *radius))
            }
            _ => None,
        })
        .expect("scaled idle status ring");
    assert_eq!(scaled_radius, [6.0; 4]);
    let scaled_mean = scaled_width.iter().sum::<f32>() / 4.0;
    assert!((scaled_mean - 2.25).abs() < 0.01, "scaled ring mean: {scaled_width:?} ({scaled_rect:?})");
    assert!(
        scaled_width.iter().all(|w| (*w - scaled_mean).abs() <= 0.5 * 1.5 + 1e-4),
        "scaled edges stay within 0.5 * zoom of scaled mean: {scaled_width:?}"
    );
    mods.unload(view);
}
