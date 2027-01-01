//! Sessions rows reorder within a server; a row drag never requests a merge.
use graffitty_mods::engine::Button;
use graffitty_mods::Request;
use graffitty_mods::{Color, Draw, Frame, Hit, Mods, MonospaceMeasure, Options, PointerEvent};
use serde_json::json;
use std::collections::HashMap;

fn frame(mods: &mut Mods, copy: u64) -> Vec<Hit> {
    mods.frame(copy, (360.0, 500.0), &mut MonospaceMeasure)
        .unwrap()
        .hits
}
fn point(hits: &[Hit], key: &str) -> (f32, f32) {
    let h = hits.iter().find(|h| h.key == key).unwrap();
    (h.rect.x + h.rect.w / 2.0, h.rect.y + h.rect.h / 2.0)
}
fn order(hits: &[Hit]) -> Vec<String> {
    let mut rows: Vec<_> = hits
        .iter()
        .filter(|h| h.key.starts_with("session-") && !h.key.contains('/'))
        .collect();
    rows.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y));
    rows.into_iter().map(|h| h.key.clone()).collect()
}
fn drag(mods: &mut Mods, copy: u64, from: (f32, f32), to: (f32, f32)) {
    mods.pointer(
        copy,
        PointerEvent::Down {
            x: from.0,
            y: from.1,
            button: Button::Left,
            click_count: 1,
        },
    );
    mods.pointer(copy, PointerEvent::Move { x: to.0, y: to.1 });
    mods.pointer(
        copy,
        PointerEvent::Up {
            x: to.0,
            y: to.1,
            button: Button::Left,
        },
    );
}

#[test]
fn right_click_opens_session_menu_without_renaming_or_switching() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/gpui/mods/sessions");
    for compact in [false, true] {
        let mut mods = Mods::new(Options {
            state_dir: None,
            log: Box::new(|level, message| panic!("{level}: {message}")),
            translate: Box::new(str::to_owned),
        })
        .unwrap();
        mods.set_theme(
            json!({"foreground":"#ffffff", "dim":"#888888", "selected":"#333333",
            "hover":"#444444", "accent":"#aabbcc", "connected":"#00ff00", "raised":"#555555"}),
        );
        mods.publish("sessions", json!([
            {"id":"local", "local":true, "connected":true, "sessions":[{"id":"$1", "name":"Local"}]},
            {"id":"remote", "name":"Remote server", "connected":true, "sessions":[{"id":"$1", "name":"Remote"}]}
        ]));
        let copy = mods.load(&folder, json!({"compact":compact})).unwrap();
        let hits = frame(&mut mods, copy);
        let (x, y) = point(&hits, "session-remote-$1");
        assert_eq!(mods.tooltip(copy, x, y).as_deref(), compact.then_some("Remote"));
        if !compact {
            let narrow = mods.frame(copy, (95.0, 500.0), &mut MonospaceMeasure).unwrap();
            let (label_x, label_y) = point(&narrow.hits, "name-session-remote-$1");
            assert_eq!(mods.tooltip(copy, label_x, label_y).as_deref(), Some("Remote"));
            frame(&mut mods, copy);
        }
        mods.pointer(
            copy,
            PointerEvent::Down {
                x,
                y,
                button: Button::Right,
                click_count: 1,
            },
        );
        mods.pointer(
            copy,
            PointerEvent::Up {
                x,
                y,
                button: Button::Right,
            },
        );
        let requests = mods.take_requests();
        assert!(
            matches!(requests.as_slice(), [Request::Run { name, args, .. }]
            if name == "SessionContextMenu" && *args == json!({"server":"remote", "session":"$1"})),
            "Right-click must target the clicked server/session without any other action"
        );
    }
}

#[test]
fn reorder_is_shared_by_panel_copies_and_never_merges_sessions() {
    let mut mods = Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap();
    mods.set_theme(
        json!({"foreground":"#ffffff", "dim":"#888888", "selected":"#333333",
        "hover":"#444444", "accent":"#aabbcc", "connected":"#00ff00", "raised":"#555555"}),
    );
    mods.publish("sessions", json!([
        {"id":"local", "local":true, "connected":true, "sessions":[
            {"id":"$1", "name":"one"}, {"id":"$2", "name":"two"}, {"id":"$3", "name":"three"}]},
        {"id":"remote", "name":"Remote", "connected":true, "sessions":[{"id":"$1", "name":"other"}]}
    ]));
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/gpui/mods/sessions");
    let copy = mods.load(&folder, json!({})).unwrap();
    let compact = mods.load(&folder, json!({"compact":true})).unwrap();
    let hits = frame(&mut mods, copy);
    drag(
        &mut mods,
        copy,
        point(&hits, "session-local-$1"),
        point(&hits, "session-local-$3"),
    );
    let expected = vec![
        "session-local-$2",
        "session-local-$3",
        "session-local-$1",
        "session-remote-$1",
    ];
    assert_eq!(order(&frame(&mut mods, copy)), expected);
    assert_eq!(order(&frame(&mut mods, compact)), expected);
    assert!(
        mods.take_requests().is_empty(),
        "reorder must not switch or merge"
    );
    let hits = frame(&mut mods, copy);
    drag(
        &mut mods,
        copy,
        point(&hits, "session-local-$2"),
        point(&hits, "session-remote-$1"),
    );
    assert_eq!(order(&frame(&mut mods, copy)), expected);
    assert!(
        mods.take_requests().is_empty(),
        "cross-server row drop must do nothing"
    );
    let hits = frame(&mut mods, compact);
    drag(
        &mut mods,
        compact,
        point(&hits, "session-local-$1"),
        point(&hits, "session-local-$2"),
    );
    assert_eq!(
        order(&frame(&mut mods, copy)),
        vec![
            "session-local-$1",
            "session-local-$2",
            "session-local-$3",
            "session-remote-$1"
        ]
    );
}

fn render_frame(mods: &mut Mods, copy: u64) -> Frame {
    mods.frame(copy, (360.0, 500.0), &mut MonospaceMeasure)
        .unwrap()
}

fn click(mods: &mut Mods, copy: u64, at: (f32, f32)) {
    mods.pointer(
        copy,
        PointerEvent::Down {
            x: at.0,
            y: at.1,
            button: Button::Left,
            click_count: 1,
        },
    );
    mods.pointer(
        copy,
        PointerEvent::Up {
            x: at.0,
            y: at.1,
            button: Button::Left,
        },
    );
}

fn highlighted(frame: &Frame, key: &str, selected: Color) -> bool {
    let rect = frame.hits.iter().find(|h| h.key == key).unwrap().rect;
    frame.draws.iter().any(|draw| {
        matches!(draw, Draw::Rect { rect: r, color, .. } if *r == rect && *color == selected)
    })
}

fn setup_sessions_mod() -> (Mods, u64, Color) {
    let mut mods = Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap();
    mods.set_theme(json!({
        "foreground": "#ffffff",
        "dim": "#888888",
        "selected": "#333333",
        "hover": "#444444",
        "accent": "#aabbcc",
        "connected": "#00ff00",
        "raised": "#555555"
    }));
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/gpui/mods/sessions");
    let copy = mods.load(&folder, json!({})).unwrap();
    let selected = Color::parse("#333333", &HashMap::new()).unwrap();
    (mods, copy, selected)
}

#[test]
fn sessions_panel_switch_feedback_highlights_pending_supersedes_and_shows_failure() {
    let (mut mods, copy, selected) = setup_sessions_mod();
    let peer = "wss://peer.example";
    mods.publish(
        "sessions",
        json!([{
            "id": peer,
            "name": "Remote fixture",
            "local": false,
            "connected": true,
            "saved": true,
            "platform": "linux",
            "progress": "",
            "sessions": [
                {"id": "$1", "name": "first", "viewing": false},
                {"id": "$2", "name": "second", "viewing": true},
                {"id": "$3", "name": "third", "viewing": false},
                {"id": "$4", "name": "fourth", "viewing": false}
            ]
        }]),
    );
    let initial = render_frame(&mut mods, copy);
    let shown = mods.texts(copy);
    for expected in ["Remote fixture", "first", "fourth", "$2", "+ Add server"] {
        assert!(
            shown.iter().any(|text| text == expected),
            "missing {expected:?} in {shown:?}"
        );
    }
    assert!(initial.hits.iter().any(|h| h.key == "add-server"));
    assert!(highlighted(&initial, "session-wss://peer.example-$2", selected));
    assert!(!highlighted(&initial, "session-wss://peer.example-$3", selected));

    // Clicking "+ Add server" opens the Servers manager.
    click(&mut mods, copy, point(&initial.hits, "add-server"));
    assert!(matches!(
        mods.take_requests().as_slice(),
        [Request::Run { name, .. }] if name == "OpenServers"
    ));

    // Clicking a session row requests SelectSession on that server.
    click(&mut mods, copy, point(&initial.hits, "session-wss://peer.example-$3"));
    assert!(matches!(
        mods.take_requests().as_slice(),
        [Request::Run { name, args, .. }]
            if name == "SelectSession" && *args == json!({"server": peer, "session": "$3"})
    ));

    // A pending switch immediately highlights the target row with no "Opening" status text.
    mods.publish("sessions_pending", json!({"server": peer, "session": "$3"}));
    mods.publish("sessions_status", json!(""));
    let pending = render_frame(&mut mods, copy);
    assert!(highlighted(&pending, "session-wss://peer.example-$3", selected));
    assert!(!highlighted(&pending, "session-wss://peer.example-$2", selected));
    assert!(!mods.texts(copy).iter().any(|t| t.contains("Opening")));
    assert!(!pending.hits.iter().any(|h| h.key == "status"));

    // Superseding the switch moves the highlight to the latest target with no error status.
    mods.publish("sessions_pending", json!({"server": peer, "session": "$2"}));
    mods.publish("sessions_status", json!(""));
    let superseded = render_frame(&mut mods, copy);
    assert!(highlighted(&superseded, "session-wss://peer.example-$2", selected));
    assert!(!highlighted(&superseded, "session-wss://peer.example-$3", selected));
    assert!(!mods.texts(copy).iter().any(|t| t.contains("Could not switch")));

    // Starting another pending switch highlights $3 before failure clears pending back to $2.
    mods.publish("sessions_pending", json!({"server": peer, "session": "$3"}));
    let retrying = render_frame(&mut mods, copy);
    assert!(highlighted(&retrying, "session-wss://peer.example-$3", selected));
    assert!(!highlighted(&retrying, "session-wss://peer.example-$2", selected));

    // Failure clears pending, restores the displayed session highlight, and shows the error text.
    mods.publish("sessions_pending", json!(null));
    mods.publish("sessions_status", json!("Could not switch session"));
    let failed = render_frame(&mut mods, copy);
    assert!(highlighted(&failed, "session-wss://peer.example-$2", selected));
    assert!(!highlighted(&failed, "session-wss://peer.example-$3", selected));
    assert!(failed.hits.iter().any(|h| h.key == "status"));
    assert!(mods.texts(copy).iter().any(|t| t == "Could not switch session"));
}

#[test]
fn sessions_panel_header_actions_fold_disconnect_progress_and_compact_ids() {
    let (mut mods, copy, _selected) = setup_sessions_mod();
    let peer = "wss://peer.example";
    let connected_peer = json!({
        "id": peer,
        "name": "Remote fixture",
        "local": false,
        "connected": true,
        "saved": true,
        "platform": "linux",
        "progress": "",
        "sessions": [
            {"id": "$1", "name": "first", "viewing": true},
            {"id": "$2", "name": "second", "viewing": false},
            {"id": "$3", "name": "third", "viewing": false},
            {"id": "$4", "name": "fourth", "viewing": false}
        ]
    });
    mods.publish("sessions", json!([connected_peer.clone()]));
    let hits = render_frame(&mut mods, copy).hits;

    // Header '+' emits NewSession without folding the group.
    click(&mut mods, copy, point(&hits, "new-wss://peer.example"));
    assert!(matches!(
        mods.take_requests().as_slice(),
        [Request::Run { name, args, .. }]
            if name == "NewSession" && *args == json!({"server": peer})
    ));
    let _ = render_frame(&mut mods, copy);
    assert!(mods.texts(copy).iter().any(|t| t == "first"));

    // Clicking the header folds its sessions, and clicking again unfolds them.
    let header_rect = hits
        .iter()
        .find(|h| h.key == "server-wss://peer.example")
        .unwrap()
        .rect;
    let header_click = (header_rect.x + 12.0, header_rect.y + header_rect.h / 2.0);
    click(&mut mods, copy, header_click);
    assert!(mods.take_requests().is_empty());
    let _ = render_frame(&mut mods, copy);
    let folded_texts = mods.texts(copy);
    assert!(folded_texts.iter().any(|t| t == "Remote fixture"));
    assert!(!folded_texts.iter().any(|t| t == "first"));

    click(&mut mods, copy, header_click);
    let _ = render_frame(&mut mods, copy);
    assert!(mods.texts(copy).iter().any(|t| t == "first"));

    // Adding a saved server immediately exposes it with a Connect action.
    mods.publish(
        "sessions",
        json!([
            connected_peer.clone(),
            {
                "id": "wss://saved.example",
                "name": "Saved fixture",
                "local": false,
                "connected": false,
                "saved": true,
                "platform": "linux",
                "progress": "",
                "sessions": []
            }
        ]),
    );
    let hits = render_frame(&mut mods, copy).hits;
    let shown = mods.texts(copy);
    assert!(shown.iter().any(|t| t == "Saved fixture"));
    assert!(shown.iter().any(|t| t == "Connect"));
    click(&mut mods, copy, point(&hits, "connect-wss://saved.example"));
    assert!(matches!(
        mods.take_requests().as_slice(),
        [Request::Run { name, args, .. }]
            if name == "ConnectServer" && *args == json!({"server": "wss://saved.example"})
    ));

    // Disconnecting a server replaces stale sessions with Connect, while SSH startup progress
    // replaces Connect with a non-clickable progress row.
    mods.publish(
        "sessions",
        json!([
            {
                "id": peer,
                "name": "Remote fixture",
                "local": false,
                "connected": false,
                "saved": true,
                "platform": "linux",
                "progress": "",
                "sessions": []
            },
            {
                "id": "ssh://fixture",
                "name": "Development server",
                "local": false,
                "connected": false,
                "saved": true,
                "platform": "linux",
                "progress": "Checking SSH connection…",
                "sessions": []
            }
        ]),
    );
    let hits = render_frame(&mut mods, copy).hits;
    let shown = mods.texts(copy);
    assert!(hits.iter().any(|h| h.key == "connect-wss://peer.example"));
    assert!(shown.iter().any(|t| t == "Connect"));
    assert!(!shown.iter().any(|t| t == "first"));
    assert!(shown.iter().any(|t| t == "Checking SSH connection…"));
    click(&mut mods, copy, point(&hits, "connect-ssh://fixture"));
    assert!(
        mods.take_requests().is_empty(),
        "SSH start-up progress row must not fire ConnectServer"
    );

    // Compact mode shows numeric session IDs without names or the Add server footer.
    mods.publish("sessions", json!([connected_peer]));
    mods.set_props(copy, json!({"compact": true}));
    let compact = render_frame(&mut mods, copy);
    let shown = mods.texts(copy);
    assert!(shown.iter().any(|t| t == "1"));
    assert!(shown.iter().any(|t| t == "4"));
    assert!(!shown.iter().any(|t| t == "first"));
    assert!(!compact.hits.iter().any(|h| h.key == "add-server"));
}

#[test]
fn sessions_panel_draws_platform_icons_with_monitor_fallback() {
    let (mut mods, copy, _selected) = setup_sessions_mod();
    let expected = [
        ("wss://mac.example", "macos", "os-macos.svg"),
        ("wss://win.example", "windows", "os-windows.svg"),
        ("wss://lin.example", "linux", "os-linux.svg"),
        ("wss://empty.example", "", "monitor.svg"),
        ("wss://unknown.example", "freebsd", "monitor.svg"),
    ];
    let groups: Vec<_> = expected
        .iter()
        .map(|(id, platform, _)| {
            json!({
                "id": id,
                "name": id,
                "local": false,
                "connected": false,
                "saved": true,
                "platform": platform,
                "progress": "",
                "sessions": []
            })
        })
        .collect();
    mods.publish("sessions", json!(groups));

    for compact in [false, true] {
        mods.set_props(copy, json!({"compact": compact}));
        let rendered = render_frame(&mut mods, copy);
        for (id, platform, icon) in expected {
            let key = format!("server-{id}");
            let header = rendered
                .hits
                .iter()
                .find(|h| h.key == key)
                .unwrap_or_else(|| panic!("missing header hit {key} (compact={compact})"))
                .rect;
            let icons: Vec<&str> = rendered
                .draws
                .iter()
                .filter_map(|draw| match draw {
                    Draw::Svg { rect, path, .. }
                        if rect.x >= header.x - 0.5
                            && rect.y >= header.y - 0.5
                            && rect.x + rect.w <= header.x + header.w + 0.5
                            && rect.y + rect.h <= header.y + header.h + 0.5
                            && path != "chevron-down.svg"
                            && path != "chevron-right.svg" =>
                    {
                        Some(path.as_str())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                icons,
                vec![icon],
                "platform {platform:?} (compact={compact}) should draw {icon}"
            );
        }
    }
}

#[test]
fn a_connected_servers_header_shows_its_system_usage_on_a_second_line_and_folds_from_it() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/gpui/mods/sessions");
    let mut mods = Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap();
    mods.set_theme(
        json!({"foreground":"#ffffff", "dim":"#888888", "selected":"#333333",
        "hover":"#444444", "accent":"#aabbcc", "connected":"#00ff00", "raised":"#555555",
        "ansi1":"#ff0000", "ansi2":"#00aa00", "ansi3":"#ffff00"}),
    );
    let gib = 1_u64 << 30;
    mods.publish("sessions", json!([
        {"id":"laptop", "name":"Laptop", "connected":true, "sessions":[{"id":"$1", "name":"one"}], "system_usage":{
            "system_cpu_percent":19.4, "system_gpu_percent":4.0, "system_memory_used":47 * gib, "system_memory_total":64 * gib,
            "system_battery_percent":15.0, "system_ac_power":false}},
        {"id":"desktop", "name":"Desktop", "connected":true, "sessions":[], "system_usage":{
            "system_cpu_percent":80.0, "system_gpu_percent":null, "system_memory_used":gib, "system_memory_total":8 * gib,
            "system_battery_percent":null, "system_ac_power":true}},
        {"id":"new", "name":"New", "connected":true, "sessions":[], "system_usage":null},
        {"id":"away", "name":"Away", "connected":false, "sessions":[], "system_usage":null}
    ]));
    let copy = mods.load(&folder, json!({})).unwrap();
    let shown = mods.frame(copy, (260.0, 500.0), &mut MonospaceMeasure).unwrap();
    let text = |id: &str| -> Vec<String> {
        let header = shown.hits.iter().find(|h| h.key == format!("server-{id}")).unwrap().rect;
        shown.draws.iter().filter_map(|draw| match draw {
            Draw::Text { rect, text, .. } if rect.y >= header.y + 28.0 && rect.y < header.y + header.h => Some(text.clone()),
            _ => None,
        }).collect()
    };
    assert_eq!(text("laptop"), ["15%", "19%", "4%", "47/64G"]);
    assert_eq!(text("desktop"), ["AC", "80%", "–", "1/8G"]);
    assert_eq!(text("new"), ["–", "–", "–", "–"]);
    // Yellow from 60 %, red from 80 %, as a share of the memory for memory.
    let color = |text: &str| shown.draws.iter().find_map(|draw| match draw {
        Draw::Text { text: shown, color, .. } if shown == text => Some(*color),
        _ => None,
    }).unwrap();
    let theme = |name: &str| graffitty_mods::value::Color::parse(name, &Default::default()).unwrap();
    assert_eq!([color("19%"), color("47/64G"), color("80%"), color("1/8G")],
        [theme("#888888"), theme("#ffff00"), theme("#ff0000"), theme("#888888")]);
    // The battery's bar is as wide as its level, and red when nearly empty.
    let fill = shown.draws.iter().find_map(|draw| match draw {
        Draw::Rect { rect, color, .. } if *color == theme("#ff0000") && rect.h == 7.0 => Some(rect.w),
        _ => None,
    });
    assert!(fill.is_some_and(|width| (width - 16.0 * 0.15).abs() < 0.6), "{fill:?}");
    let height = |id: &str| shown.hits.iter().find(|h| h.key == format!("server-{id}")).unwrap().rect.h;
    assert_eq!((height("laptop"), height("new"), height("away")), (46.0, 46.0, 28.0));
    for (key, tip) in [("battery", "Server battery"), ("cpu", "Server system CPU usage"), ("gpu", "Server system GPU usage"),
        ("memory", "Server system memory usage: 73%")] {
        let (x, y) = point(&shown.hits, &format!("system-{key}-laptop"));
        assert_eq!(mods.tooltip(copy, x, y).as_deref(), Some(tip));
    }
    let (x, y) = point(&shown.hits, "system-memory-new");
    assert_eq!(mods.tooltip(copy, x, y).as_deref(), Some("Server system memory usage"), "No reading, no share");
    let at = point(&shown.hits, "system-cpu-laptop");
    assert!(shown.hits.iter().any(|h| h.key == "session-laptop-$1"));
    drag(&mut mods, copy, at, at);
    assert!(!frame(&mut mods, copy).iter().any(|h| h.key == "session-laptop-$1"), "The second line folds the server too");
}

#[test]
fn folds_update_an_already_painted_sessions_copy_in_both_directions() {
    let (mut mods, a, _) = setup_sessions_mod();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/gpui/mods/sessions");
    let b = mods.load(&folder, json!({})).unwrap();
    mods.publish("sessions", json!([{
        "id":"local", "local":true, "connected":true, "sessions":[{"id":"$1"}]
    }]));
    let header = point(&frame(&mut mods, a), "server-local");
    assert_eq!(order(&frame(&mut mods, b)), ["session-local-$1"]);
    click(&mut mods, a, header);
    assert!(order(&frame(&mut mods, b)).is_empty());
    click(&mut mods, b, header);
    assert_eq!(order(&frame(&mut mods, a)), ["session-local-$1"]);
}

#[test]
fn restoring_scroll_repositions_cached_rows_and_can_return_to_the_top() {
    let (mut mods, a, _) = setup_sessions_mod();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/gpui/mods/sessions");
    let b = mods.load(&folder, json!({})).unwrap();
    let rows: Vec<_> = (1..40).map(|n| json!({"id":format!("${n}")})).collect();
    mods.publish("sessions", json!([{
        "id":"local", "local":true, "connected":true, "sessions":rows
    }]));
    let key = "session-local-$10";
    let (x, y) = point(&frame(&mut mods, a), key);
    let top = mods.scroll_view(b).unwrap();
    assert_eq!(point(&frame(&mut mods, b), key), (x, y));
    mods.pointer(a, PointerEvent::Wheel { x, y, dx: 0., dy: 80., gesture: None });
    let scrolled = point(&frame(&mut mods, a), key);
    assert!(scrolled.1 < y);
    mods.restore_scroll(b, mods.scroll_view(a).unwrap());
    assert_eq!(point(&frame(&mut mods, b), key), scrolled);
    mods.restore_scroll(b, top);
    assert_eq!(point(&frame(&mut mods, b), key), (x, y));
}

/// A panel carried by its title and docked again lets go over its own list. Only a press on a
/// server's header may fold it.
#[test]
fn a_release_from_another_drag_folds_no_server() {
    let (mut mods, copy, _) = setup_sessions_mod();
    mods.publish("sessions", json!([
        {"id":"local", "local":true, "connected":true, "sessions":[{"id":"$1", "name":"one"}]},
        {"id":"remote", "name":"Remote", "saved":true, "connected":true, "sessions":[{"id":"$2", "name":"two"}]}
    ]));
    let all = vec!["session-local-$1", "session-remote-$2"];
    let hits = frame(&mut mods, copy);
    for key in ["server-local", "server-remote", "session-local-$1"] {
        let (x, y) = point(&hits, key);
        mods.pointer(copy, PointerEvent::Up { x, y, button: Button::Left });
        assert_eq!(order(&frame(&mut mods, copy)), all, "a release over {key}");
    }
    // Pressed on a session, let go on the header.
    drag(&mut mods, copy, point(&hits, "session-local-$1"), point(&hits, "server-local"));
    assert_eq!(order(&frame(&mut mods, copy)), all);
    // A click still folds and unfolds each kind of server.
    for (key, left) in [("server-local", "session-remote-$2"), ("server-remote", "session-local-$1")] {
        let at = point(&frame(&mut mods, copy), key);
        click(&mut mods, copy, at);
        assert_eq!(order(&frame(&mut mods, copy)), vec![left]);
        let at = point(&frame(&mut mods, copy), key);
        click(&mut mods, copy, at);
        assert_eq!(order(&frame(&mut mods, copy)), all);
    }
    assert!(mods.take_requests().is_empty());
}

/// A server's header dragged away is no click, wherever the button comes up: outside the panel, on
/// empty space, or back over the header.
#[test]
fn dragging_a_server_out_folds_nothing() {
    let (mut mods, copy, _) = setup_sessions_mod();
    mods.publish("sessions", json!([
        {"id":"local", "local":true, "connected":true, "sessions":[{"id":"$1", "name":"one"}]},
        {"id":"remote", "name":"Remote", "saved":true, "connected":true, "sessions":[{"id":"$2", "name":"two"}]}
    ]));
    let all = vec!["session-local-$1", "session-remote-$2"];
    for key in ["server-local", "server-remote"] {
        for folded in [false, true] {
            let at = point(&frame(&mut mods, copy), key);
            if folded {
                click(&mut mods, copy, at);
            }
            let before = order(&frame(&mut mods, copy));
            assert_eq!(before == all, !folded);
            for away in [(900.0, 250.0), (-200.0, at.1), (180.0, 400.0)] {
                let at = point(&frame(&mut mods, copy), key);
                drag(&mut mods, copy, at, away);
                assert_eq!(order(&frame(&mut mods, copy)), before, "{key} let go at {away:?}");
                // Out and back again.
                mods.pointer(copy, PointerEvent::Down { x: at.0, y: at.1, button: Button::Left, click_count: 1 });
                for (x, y) in [away, at] {
                    mods.pointer(copy, PointerEvent::Move { x, y });
                    frame(&mut mods, copy);
                }
                mods.pointer(copy, PointerEvent::Up { x: at.0, y: at.1, button: Button::Left });
                assert_eq!(order(&frame(&mut mods, copy)), before, "{key} back from {away:?}");
            }
            if folded {
                let at = point(&frame(&mut mods, copy), key);
                click(&mut mods, copy, at);
                assert_eq!(order(&frame(&mut mods, copy)), all, "the next click still unfolds {key}");
            }
        }
    }
    assert!(mods.take_requests().is_empty());
}

/// Saved servers change places when one is dropped on the other. This computer keeps its place.
#[test]
fn dropping_a_server_on_another_moves_it() {
    let (mut mods, copy, _) = setup_sessions_mod();
    let server = |id: &str| json!({"id":id, "name":id, "saved":true, "connected":true, "sessions":[{"id":"$1", "name":"one"}]});
    mods.publish("sessions", json!([{"id":"local", "local":true, "connected":true, "sessions":[]}, server("a"), server("b")]));
    for (from, to, moved) in [("a", "b", Some(false)), ("b", "a", Some(true)), ("a", "local", None), ("local", "a", None)] {
        let hits = frame(&mut mods, copy);
        let (start, end) = (point(&hits, &format!("server-{from}")), point(&hits, &format!("server-{to}")));
        mods.pointer(copy, PointerEvent::Down { x: start.0, y: start.1, button: Button::Left, click_count: 1 });
        mods.pointer(copy, PointerEvent::Move { x: end.0, y: end.1 });
        frame(&mut mods, copy);
        mods.pointer(copy, PointerEvent::Up { x: end.0, y: end.1, button: Button::Left });
        let asked: Vec<_> = mods.take_requests().into_iter().map(|r| format!("{r:?}")).collect();
        match moved {
            None => assert!(asked.is_empty(), "{from} on {to}: {asked:?}"),
            Some(before) => {
                assert_eq!(asked.len(), 1, "{from} on {to}: {asked:?}");
                assert!(asked[0].contains("MoveServer") && asked[0].contains(&format!("{before}")), "{asked:?}");
            }
        }
        assert_eq!(order(&frame(&mut mods, copy)).len(), 2, "no list folded");
    }
}
