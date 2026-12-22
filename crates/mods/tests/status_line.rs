use graffitty_mods::{Draw, Mods, MonospaceMeasure, Options};
use serde_json::json;

/// The theme's `working` yellow, #ffd078.
fn yellow(color: &graffitty_mods::value::Color) -> bool {
    let near = |value: f32, byte: f32| (value * 255.0 - byte).abs() < 1.0;
    near(color.r, 255.0) && near(color.g, 208.0) && near(color.b, 120.0)
}

fn host() -> Mods {
    let mut mods = Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap();
    mods.set_theme(json!({"foreground": "#e4e4e7", "muted": "#a2a4ae", "dim": "#8b93a1",
        "chrome": "#202126", "hover": "#303238", "accent": "#c6a0f6", "working": "#ffd078",
        "blocked": "#ff8080"}));
    mods.publish("agents", json!([]));
    mods.publish("effects", json!({"disabled": []}));
    mods
}

fn session(video: serde_json::Value) -> serde_json::Value {
    json!({"id": "$1", "name": "work", "server": "ws://192.0.2.1:7183", "local": false,
        "connected": true, "video": video})
}

fn folder() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/godot/project/mods/status-line")
}

#[test]
fn websocket_video_warns_in_yellow_with_its_reason_in_the_tooltip() {
    let mut mods = host();
    mods.publish("session", session(json!({"streaming": true, "transport": "websocket",
        "reason": "no_reply", "address": "192.0.2.1:7183"})));
    let copy = mods.load(&folder(), json!({"width": 1400})).unwrap();
    let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
    let warning = frame.hits.iter().find(|h| h.key == "video-transport").expect("a warning");
    assert!(frame.draws.iter().any(|d| matches!(d, Draw::Text { text, color, .. }
        if text == "WebSocket video" && yellow(color))), "{:?}", frame.draws);
    assert!(frame.draws.iter().any(|d| matches!(d, Draw::Svg { path, color, .. }
        if path == "triangle-alert.svg" && yellow(color))));
    let r = warning.rect;
    let tooltip = mods.tooltip(copy, r.x + r.w / 2.0, r.y + r.h / 2.0).unwrap();
    assert!(tooltip.contains("a lost packet delays the whole connection"), "{tooltip}");
    assert!(tooltip.contains("No UDP reply from 192.0.2.1:7183."), "{tooltip}");

    // Narrow lines keep only the mark; its tooltip still explains.
    let narrow = mods.load(&folder(), json!({"width": 240})).unwrap();
    let frame = mods.frame(narrow, (240.0, 28.0), &mut MonospaceMeasure).unwrap();
    assert!(frame.draws.iter().any(|d| matches!(d, Draw::Svg { path, color, .. }
        if path == "triangle-alert.svg" && yellow(color))));
    assert!(!frame.draws.iter().any(|d| matches!(d, Draw::Text { text, .. } if text == "WebSocket video")));
}

#[test]
fn datagram_video_idle_sessions_and_local_sessions_show_no_warning() {
    for video in [
        json!({"streaming": true, "transport": "datagram", "address": "192.0.2.1:7183"}),
        json!({"streaming": false, "transport": "websocket", "reason": "unoffered"}),
        json!({}),
    ] {
        let mut mods = host();
        mods.publish("session", session(video.clone()));
        let copy = mods.load(&folder(), json!({"width": 1400})).unwrap();
        let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
        assert!(!frame.hits.iter().any(|h| h.key == "video-transport"), "{video}");
    }
}

#[test]
fn only_switches_are_interactive_so_a_compact_band_drags_from_the_rest() {
    let mut mods = host();
    mods.publish("session", session(json!({})));
    let copy = mods.load(&folder(), json!({"width": 1400})).unwrap();
    let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
    let switch = frame.hits.iter().find(|h| h.handlers.iter().any(|h| h.0 == "on_click")).expect("a switch");
    let r = switch.rect;
    assert!(mods.interactive_at(copy, r.x + r.w / 2.0, r.y + r.h / 2.0), "{}", switch.key);
    let session = frame.hits.iter().find(|h| h.key == "session").expect("the session label");
    let r = session.rect;
    assert!(!mods.interactive_at(copy, r.x + r.w / 2.0, r.y + r.h / 2.0), "a label is a drag area");
    assert!(!mods.interactive_at(copy, 2.0, 2.0), "the line's padding is a drag area");
}

#[test]
fn session_id_keeps_its_text_key_with_or_without_a_name() {
    let mut mods = host();
    let copy = mods.load(&folder(), json!({"width": 1400})).unwrap();
    for name in [Some("work"), None] {
        mods.publish("session", json!({"id": "$1", "name": name}));
        let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
        assert!(frame.draws.iter().any(|draw| matches!(draw, Draw::Text { key, text, .. }
            if key == "session-id/0" && text == "$1")));
    }
}

#[test]
fn desktop_mic_precedes_prefix_and_reserves_the_press_even_at_narrow_widths() {
    let mut mods = host();
    mods.publish("prefix", json!({"available":true, "active":false, "key":"Ctrl+B"}));
    mods.publish("session", session(json!({})));
    let copy = mods.load(&folder(), json!({})).unwrap();
    for width in [240., 1400.] {
        for (desktop, active, disabled) in [(false,false,false), (true,false,false), (true,true,false), (true,true,true)] {
            mods.set_props(copy, json!({"width":width, "desktop_mic":desktop, "mic_active":active, "mic_disabled":disabled}));
            let frame = mods.frame(copy, (width, 28.), &mut MonospaceMeasure).unwrap();
            let mic = frame.hits.iter().find(|h| h.key == "status-mic");
            assert_eq!(mic.is_some(), desktop);
            if let Some(hit) = mic {
                let r = hit.rect;
                let prefix = frame.hits.iter().find(|h| h.key == "prefix").unwrap().rect;
                assert!(r.x >= 0. && r.x + r.w <= prefix.x && prefix.x + prefix.w <= width);
                let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
                assert!(mods.interactive_at(copy, x, y));
                let label = if active { "Stop and send" } else { "Dictation" };
                assert_eq!(mods.tooltip(copy, x, y).as_deref(), Some(label));
            }
        }
    }
}

#[test]
fn desktop_mic_tooltip_is_the_short_label_plus_the_configured_shortcut() {
    let mut mods = host();
    mods.publish("prefix", json!({"available":true, "active":false, "key":"Ctrl+B"}));
    mods.publish("session", session(json!({})));
    let copy = mods.load(&folder(), json!({})).unwrap();
    for (shortcut, active, expected) in [
        (json!("⌘D"), false, "Dictation ⌘D"),
        (json!("Ctrl+Shift+D"), false, "Dictation Ctrl+Shift+D"),
        (json!("Ctrl+B, D"), false, "Dictation Ctrl+B, D"),
        (json!(""), false, "Dictation"),
        (json!(null), false, "Dictation"),
        (json!("⌘D"), true, "Stop and send"),
    ] {
        mods.set_props(copy, json!({"width":1400., "desktop_mic":true, "mic_active":active, "mic_disabled":false, "mic_shortcut":shortcut}));
        let frame = mods.frame(copy, (1400., 28.), &mut MonospaceMeasure).unwrap();
        let r = frame.hits.iter().find(|h| h.key == "status-mic").unwrap().rect;
        assert_eq!(mods.tooltip(copy, r.x + r.w / 2., r.y + r.h / 2.).as_deref(), Some(expected));
    }
}

/// Mirrors `status_line_band_touch_smoke.gd` at the shared `status-line` mod
/// boundary: in a compact mobile bar, `camera.zoom` is interactive and toggles
/// via `ToggleEffect`, while the visible `agents` count label is passive
/// (`interactive_at == false`) and emits no action when clicked.
#[test]
fn camera_zoom_switch_toggles_on_click_while_agents_label_stays_passive() {
    use graffitty_mods::{PointerEvent, Request, engine::Button};

    let mut mods = host();
    mods.publish("session", session(json!({})));
    mods.publish("agents", json!([{"id": "a1", "status": "idle"}]));
    let copy = mods.load(&folder(), json!({"width": 390.0})).unwrap();
    let frame = mods.frame(copy, (390.0, 28.0), &mut MonospaceMeasure).unwrap();

    let zoom = frame.hits.iter().find(|h| h.key == "camera.zoom").expect("camera.zoom switch").rect;
    let (zx, zy) = (zoom.x + zoom.w / 2.0, zoom.y + zoom.h / 2.0);
    assert!(mods.interactive_at(copy, zx, zy), "camera.zoom switch must be interactive");

    let agents = frame.hits.iter().find(|h| h.key == "agents").expect("agents label").rect;
    assert!(agents.w > 0.0 && agents.h > 0.0, "agents label has non-zero hit area");
    let (ax, ay) = (agents.x + agents.w / 2.0, agents.y + agents.h / 2.0);
    assert!(!mods.interactive_at(copy, ax, ay), "agents label must remain passive drag target");

    // Clicking the switch requests `ToggleEffect` for `camera.zoom`.
    mods.pointer(copy, PointerEvent::Move { x: zx, y: zy });
    mods.pointer(copy, PointerEvent::Down { x: zx, y: zy, button: Button::Left, click_count: 1 });
    mods.pointer(copy, PointerEvent::Up { x: zx, y: zy, button: Button::Left });
    let requests = mods.take_requests();
    assert!(
        matches!(
            requests.as_slice(),
            [Request::Run { copy: owner, name, args }]
                if *owner == copy && name == "ToggleEffect" && *args == json!({"effect": "camera.zoom"})
        ),
        "unexpected requests: {requests:?}"
    );

    // Clicking the passive `agents` label emits no request.
    mods.pointer(copy, PointerEvent::Move { x: ax, y: ay });
    mods.pointer(copy, PointerEvent::Down { x: ax, y: ay, button: Button::Left, click_count: 1 });
    mods.pointer(copy, PointerEvent::Up { x: ax, y: ay, button: Button::Left });
    assert!(mods.take_requests().is_empty());
}

/// Mirrors `status_line_smoke.gd` status-bar layout and switch assertions:
/// no resource readout, zero agents hides the chip, only `camera.zoom` has a
/// switch (icon-only at both wide and narrow widths with its tooltip intact),
/// and at 360 px all five desktop items fit left-to-right without overlap.
#[test]
fn zero_agents_hides_chip_and_360px_fits_all_five_items_without_overlap() {
    let mut mods = host();
    let one_blocked = json!([{
        "id": "a", "key": "t1", "title": "One", "provider": "pi",
        "status": "blocked", "section": "Needs you"
    }]);
    mods.publish("agents", one_blocked.clone());
    mods.publish("prefix", json!({"available": true, "active": false, "key": "Ctrl+A"}));
    mods.publish("session", json!({
        "id": "$3", "name": "api", "server": "shared://local", "local": true, "connected": true
    }));

    let copy = mods
        .load(&folder(), json!({"width": 1400.0, "desktop_mic": true, "mic_shortcut": "⌘D"}))
        .unwrap();
    fn texts(frame: &graffitty_mods::Frame) -> Vec<&str> {
        frame.draws.iter().filter_map(|d| match d {
            Draw::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect()
    }

    // Wide bar: session name/id, agent count + needs you, no resource readout,
    // and only `camera.zoom` as an icon-only effect switch.
    let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
    let wide = texts(&frame);
    assert!(!wide.contains(&"12%") && !wide.contains(&"1M"), "no resource readout: {wide:?}");
    assert!(wide.contains(&"api") && wide.contains(&"$3"), "session name and id: {wide:?}");
    assert!(wide.contains(&"1 agent") && wide.contains(&"· 1 needs you"), "agent counts: {wide:?}");
    assert!(!wide.contains(&"Adaptive zoom effect"), "switch stays icon-only at full width: {wide:?}");
    let keys: Vec<&str> = frame.hits.iter().map(|h| h.key.as_str()).collect();
    assert!(keys.contains(&"session") && keys.contains(&"camera.zoom"), "{keys:?}");
    assert!(!keys.contains(&"camera.tilt") && !keys.contains(&"pane_zoom"), "{keys:?}");
    let session_hit = frame.hits.iter().find(|h| h.key == "session").unwrap().rect;
    assert_eq!(
        mods.tooltip(copy, session_hit.x + session_hit.w / 2.0, session_hit.y + session_hit.h / 2.0).as_deref(),
        Some("This Computer"),
    );
    let zoom_hit = frame.hits.iter().find(|h| h.key == "camera.zoom").unwrap().rect;
    assert_eq!(
        mods.tooltip(copy, zoom_hit.x + zoom_hit.w / 2.0, zoom_hit.y + zoom_hit.h / 2.0).as_deref(),
        Some("Adaptive zoom effect"),
    );

    // Disabling `camera.zoom` re-renders cleanly and preserves the concise tooltip.
    mods.publish("effects", json!({"disabled": ["camera.zoom"]}));
    let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
    let zoom_hit = frame.hits.iter().find(|h| h.key == "camera.zoom").expect("zoom switch stays clickable").rect;
    assert_eq!(
        mods.tooltip(copy, zoom_hit.x + zoom_hit.w / 2.0, zoom_hit.y + zoom_hit.h / 2.0).as_deref(),
        Some("Adaptive zoom effect"),
    );
    mods.publish("effects", json!({"disabled": []}));

    // Zero agents hides the entire chip rather than rendering "0 agents".
    mods.publish("agents", json!([]));
    let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
    assert!(!frame.hits.iter().any(|h| h.key == "agents"), "zero agents hides chip");
    assert!(!texts(&frame).contains(&"0 agents"), "zero agents omits label");

    // Phone-width 360 px bar: all five items stay ordered, non-overlapping, and inside 360 px.
    mods.publish("agents", one_blocked);
    mods.publish("session", json!({
        "id": "$1", "name": "graffitty-dev", "server": "shared://local", "local": true, "connected": true
    }));
    mods.set_props(copy, json!({"width": 360.0, "desktop_mic": true, "mic_shortcut": "⌘D"}));
    let frame = mods.frame(copy, (360.0, 28.0), &mut MonospaceMeasure).unwrap();
    let mut previous_end = 0.0_f32;
    for id in ["session", "agents", "status-mic", "prefix", "camera.zoom"] {
        let rect = frame
            .hits
            .iter()
            .find(|h| h.key == id)
            .unwrap_or_else(|| panic!("missing {id} at 360 px"))
            .rect;
        assert!(rect.w > 0.0 && rect.h > 0.0, "{id} must have positive area: {rect:?}");
        assert!(
            rect.x >= previous_end - 0.5 && rect.x + rect.w <= 360.5,
            "{id} overlaps or overflows 360 px (prev_end={previous_end}, rect={rect:?})",
        );
        previous_end = previous_end.max(rect.x + rect.w);
    }
    let narrow = texts(&frame);
    assert!(narrow.contains(&"1") && narrow.contains(&"· 1"), "compact agent counts: {narrow:?}");
    assert!(
        !narrow.contains(&"Adaptive zoom effect") && !narrow.iter().any(|t| t.starts_with("Prefix")),
        "narrow switches stay icon/keycap-only: {narrow:?}",
    );
    let zoom_hit = frame.hits.iter().find(|h| h.key == "camera.zoom").unwrap().rect;
    assert_eq!(
        mods.tooltip(copy, zoom_hit.x + zoom_hit.w / 2.0, zoom_hit.y + zoom_hit.h / 2.0).as_deref(),
        Some("Adaptive zoom effect"),
    );

    // Widening again keeps the effect switch icon-only.
    mods.set_props(copy, json!({"width": 1400.0, "desktop_mic": true, "mic_shortcut": "⌘D"}));
    let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
    assert!(!texts(&frame).contains(&"Adaptive zoom effect"), "wide again remains icon-only");
}

/// Mirrors `status_line_smoke.gd` prefix switch checks: renders only the chord
/// keycap (no "Prefix ..." label text), names the prefix in its tooltip, and
/// emits `TogglePrefix` on arm and cancel without emitting `ToggleEffect`.
#[test]
fn prefix_switch_shows_keycap_tooltip_and_toggles_without_touching_effects() {
    use graffitty_mods::{PointerEvent, Request, engine::Button};

    let mut mods = host();
    mods.publish("session", session(json!({})));
    mods.publish("prefix", json!({"available": true, "active": false, "key": "Ctrl+A"}));
    let copy = mods.load(&folder(), json!({"width": 1400.0})).unwrap();

    for active in [false, true] {
        mods.publish("prefix", json!({"available": true, "active": active, "key": "Ctrl+A"}));
        let frame = mods.frame(copy, (1400.0, 28.0), &mut MonospaceMeasure).unwrap();
        let shown: Vec<&str> = frame.draws.iter().filter_map(|d| match d {
            Draw::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(shown.contains(&"Ctrl+A"), "active={active}: keycap text missing: {shown:?}");
        assert!(!shown.iter().any(|t| t.starts_with("Prefix")), "active={active}: keycap must not show label: {shown:?}");
        let rect = frame.hits.iter().find(|h| h.key == "prefix").expect("prefix hit").rect;
        let (x, y) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        assert!(mods.interactive_at(copy, x, y));
        assert_eq!(mods.tooltip(copy, x, y).as_deref(), Some("Prefix Ctrl+A"));

        mods.pointer(copy, PointerEvent::Move { x, y });
        mods.pointer(copy, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 });
        mods.pointer(copy, PointerEvent::Up { x, y, button: Button::Left });
        let requests = mods.take_requests();
        assert!(
            matches!(
                requests.as_slice(),
                [Request::Run { copy: owner, name, .. }] if *owner == copy && name == "TogglePrefix"
            ),
            "active={active}: expected only TogglePrefix, got {requests:?}",
        );
    }
}
