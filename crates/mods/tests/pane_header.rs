use graffitty_mods::engine::Button;
use graffitty_mods::{Draw, Mods, MonospaceMeasure, Options, PointerEvent, Request};
use serde_json::json;

fn host() -> Mods {
    Mods::new(Options {
        state_dir: None,
        log: Box::new(|level, message| panic!("{level}: {message}")),
        translate: Box::new(str::to_owned),
    })
    .unwrap()
}

fn folder() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../frontends/godot/project/mods/pane-header")
}

fn props(width: f32) -> serde_json::Value {
    json!({"part": "header", "width": width, "terminal": true, "hovered": true,
        "gap": 4, "icon_color": "#ffffff", "tooltips": {"close": "Close pane"}})
}

#[test]
fn compact_close_is_clickable_and_does_not_overlap_title() {
    let mut mods = host();
    for width in [100.0, 170.0, 400.0] {
        let mut p = props(width);
        p["compact"] = json!(true);
        p["compact_close"] = json!(true);
        let copy = mods.load(&folder(), p).unwrap();
        let frame = mods
            .frame(copy, (width, 30.0), &mut MonospaceMeasure)
            .unwrap();
        let close = frame.hits.iter().find(|h| h.key == "close").unwrap().rect;
        let title = frame.hits.iter().find(|h| h.key == "title").unwrap().rect;
        assert_eq!((close.w, close.h), (24.0, 24.0));
        assert!(close.x + close.w <= width);
        assert!(title.x + title.w <= close.x);
        assert!(!frame.hits.iter().any(|h| h.key == "filetree"));
        let (x, y) = (close.x + close.w / 2.0, close.y + close.h / 2.0);
        mods.pointer(copy, PointerEvent::Move { x, y });
        mods.pointer(
            copy,
            PointerEvent::Down {
                x,
                y,
                button: Button::Left,
                click_count: 1,
            },
        );
        mods.pointer(
            copy,
            PointerEvent::Up {
                x,
                y,
                button: Button::Left,
            },
        );
        let requests = mods.take_requests();
        assert_eq!(requests.len(), 1);
        assert!(
            matches!(&requests[0], Request::Run { copy: owner, name, args }
            if *owner == copy && name == "PaneHeaderAction" && args["action"] == "close")
        );
    }
}

#[test]
fn toolbar_preserves_sizes_hover_and_touch_visibility() {
    let mut mods = host();
    for (hover, touch, terminal) in [
        (true, false, true),
        (false, false, true),
        (false, true, true),
        (true, false, false),
    ] {
        let mut p = props(400.0);
        p["hovered"] = json!(hover);
        p["touch"] = json!(touch);
        p["terminal"] = json!(terminal);
        let copy = mods.load(&folder(), p).unwrap();
        let frame = mods
            .frame(copy, (400.0, 30.0), &mut MonospaceMeasure)
            .unwrap();
        for (action, size) in [
            ("close", 24.0),
            ("filetree", 24.0),
            ("chromium", 24.0),
            ("split_right", 28.0),
            ("split_down", 28.0),
        ] {
            let hit = frame.hits.iter().find(|h| h.key == action);
            assert_eq!(
                hit.is_some(),
                (hover || touch) && (terminal || action == "close"),
                "{action}"
            );
            if let Some(hit) = hit {
                assert_eq!((hit.rect.w, hit.rect.h), (size, size));
            }
        }
    }
}

#[test]
fn projected_title_is_mod_text_without_click_handlers() {
    let mut mods = host();
    let copy = mods
        .load(
            &folder(),
            json!({"part": "title", "text": "Terminal title", "font_size": 20, "color": "#ffffff"}),
        )
        .unwrap();
    let frame = mods
        .frame(copy, (160.0, 30.0), &mut MonospaceMeasure)
        .unwrap();
    assert!(
        frame.draws.iter().any(
            |d| matches!(d, Draw::Text { text, truncate: true, .. } if text == "Terminal title")
        )
    );
    mods.pointer(
        copy,
        PointerEvent::Down {
            x: 10.0,
            y: 10.0,
            button: Button::Left,
            click_count: 1,
        },
    );
    mods.pointer(
        copy,
        PointerEvent::Up {
            x: 10.0,
            y: 10.0,
            button: Button::Left,
        },
    );
    assert!(mods.take_requests().is_empty());
}

/// A touch long press cancels the left press before it right-clicks the
/// reverse split; the canceled release must not also run the tap split.
#[test]
fn canceled_press_does_not_click_and_next_tap_still_does() {
    let mut mods = host();
    let mut p = props(400.0);
    p["touch"] = json!(true);
    let copy = mods.load(&folder(), p).unwrap();
    let frame = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    let split = frame.hits.iter().find(|h| h.key == "split_right").unwrap().rect;
    let (x, y) = (split.x + split.w / 2.0, split.y + split.h / 2.0);
    mods.pointer(copy, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 });
    mods.pointer(copy, PointerEvent::Cancel { x, y });
    assert!(mods.take_requests().is_empty(), "canceled press must not split");
    mods.pointer(copy, PointerEvent::Up { x, y, button: Button::Left });
    assert!(mods.take_requests().is_empty(), "a stray release after cancel must not split");
    mods.pointer(copy, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 });
    mods.pointer(copy, PointerEvent::Up { x, y, button: Button::Left });
    let requests = mods.take_requests();
    assert!(matches!(requests.as_slice(), [Request::Run { name, args, .. }]
        if name == "PaneHeaderAction" && args["action"] == "split_right"));
}

#[test]
fn expanded_panes_pin_restore_and_close_across_hover() {
    let mut mods = host();
    for terminal in [true, false] {
        for width in [48., 100., 150., 400.] {
            let mut p = props(width);
            p["terminal"] = json!(terminal);
            p["tiled"] = json!(true);
            p["can_expand"] = json!(true);
            p["expanded"] = json!(true);
            p["tooltips"]["expand"] = json!("Restore pane size");
            let copy = mods.load(&folder(), p.clone()).unwrap();
            let mut positions = None;
            for hover in [false, true, false] {
                p["hovered"] = json!(hover);
                mods.set_props(copy, p.clone());
                let frame = mods.frame(copy, (width, 30.), &mut MonospaceMeasure).unwrap();
                let at = |key: &str| {
                    frame.hits.iter().find(|h| h.key == key).map(|h| (h.rect.x, h.rect.y))
                };
                let pinned = (at("expand").unwrap(), at("close"));
                assert_eq!(pinned.1.is_some(), width >= 116.);
                assert_eq!(at("split_right").is_some(), hover && terminal && width == 400.);
                assert_eq!(*positions.get_or_insert(pinned), pinned);
            }
        }
    }
}

#[test]
fn touch_header_reserves_space_for_expand_only_when_available() {
    let mut mods = host();
    for can_expand in [false, true] {
        let mut p = props(400.);
        p["tiled"] = json!(true);
        p["touch"] = json!(true);
        p["hovered"] = json!(false);
        p["can_expand"] = json!(can_expand);
        let copy = mods.load(&folder(), p).unwrap();
        let frame = mods.frame(copy, (400., 30.), &mut MonospaceMeasure).unwrap();
        let at = |key| frame.hits.iter().find(|h| h.key == key).map(|h| h.rect);
        let split = at("split_down").unwrap();
        let close = at("close").unwrap();
        assert_eq!(at("expand").is_some(), can_expand);
        assert_eq!(close.x - split.x - split.w, if can_expand { 32. } else { 4. });
    }
}

/// Mirrors `pane_header_covered_input_smoke.gd` at the shared `pane-header` mod
/// boundary: tapping `expand` emits `PaneHeaderAction("expand")` once while
/// tapping `title` emits nothing; under `covered: true`, only `expand` remains
/// live and other actions (`close`, `split_right`, `split_down`, `filetree`,
/// `chromium`) are absent; without `can_expand`, covered mode exposes nothing.
#[test]
fn covered_header_exposes_only_expand_and_blocks_other_actions_on_pointer_input() {
    let mut mods = host();
    let tap = |mods: &mut Mods, copy: u64, rect: graffitty_mods::Rect| {
        let (x, y) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        mods.pointer(copy, PointerEvent::Move { x, y });
        mods.pointer(copy, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 });
        mods.pointer(copy, PointerEvent::Up { x, y, button: Button::Left });
    };

    let mut p = props(400.0);
    p["touch"] = json!(true);
    p["hovered"] = json!(false);
    p["tiled"] = json!(true);
    p["can_expand"] = json!(true);
    p["expanded"] = json!(false);
    let copy = mods.load(&folder(), p.clone()).unwrap();
    let uncovered = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(uncovered.hits.iter().any(|h| h.key == "close"));
    assert!(uncovered.hits.iter().any(|h| h.key == "split_right"));
    let normal_expand = uncovered.hits.iter().find(|h| h.key == "expand").unwrap().rect;
    let normal_close = uncovered.hits.iter().find(|h| h.key == "close").unwrap().rect;
    let normal_title = uncovered.hits.iter().find(|h| h.key == "title").unwrap().rect;

    tap(&mut mods, copy, normal_expand);
    let requests = mods.take_requests();
    assert!(matches!(
        requests.as_slice(),
        [Request::Run { copy: owner, name, args }]
            if *owner == copy && name == "PaneHeaderAction" && args["action"] == "expand"
    ));
    tap(&mut mods, copy, normal_title);
    assert!(mods.take_requests().is_empty(), "tapping title emits no header action");

    // Mod-level covered state: only `expand` survives; no other action exists.
    p["covered"] = json!(true);
    mods.set_props(copy, p.clone());
    let covered = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    let covered_expand = covered.hits.iter().find(|h| h.key == "expand").expect("covered expand").rect;
    for forbidden in ["close", "split_right", "split_down", "filetree", "chromium"] {
        assert!(!covered.hits.iter().any(|h| h.key == forbidden), "covered header must omit {forbidden}");
    }
    tap(&mut mods, copy, covered_expand);
    let requests = mods.take_requests();
    assert!(matches!(
        requests.as_slice(),
        [Request::Run { copy: owner, name, args }]
            if *owner == copy && name == "PaneHeaderAction" && args["action"] == "expand"
    ));
    // Tapping where Close used to be can never emit Close.
    tap(&mut mods, copy, normal_close);
    assert!(mods.take_requests().iter().all(|req| matches!(
        req,
        Request::Run { name, args, .. } if name == "PaneHeaderAction" && args["action"] == "expand"
    )));
    let covered_title = covered.hits.iter().find(|h| h.key == "title").unwrap().rect;
    tap(&mut mods, copy, covered_title);
    assert!(mods.take_requests().is_empty(), "covered title emits no action");

    // Non-expandable covered pane exposes no action at all.
    p["can_expand"] = json!(false);
    mods.set_props(copy, p);
    let disabled = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!disabled.hits.iter().any(|h| h.key == "expand"));
    tap(&mut mods, copy, covered_expand);
    assert!(mods.take_requests().is_empty());
}

#[test]
fn compact_toggle_expands_title_slot_and_restores_actions_immediately() {
    let mut mods = host();
    let mut p = props(400.0);
    let copy = mods.load(&folder(), p.clone()).unwrap();
    let full = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    let full_title_w = full.hits.iter().find(|h| h.key == "title").unwrap().rect.w;
    assert!(full.hits.iter().any(|h| h.key == "filetree"));

    p["compact"] = json!(true);
    p["compact_close"] = json!(true);
    mods.set_props(copy, p.clone());
    let compact = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!compact.hits.iter().any(|h| h.key == "filetree"));
    assert!(compact.hits.iter().any(|h| h.key == "close"));
    assert!(compact.hits.iter().find(|h| h.key == "title").unwrap().rect.w > full_title_w);

    p["compact"] = json!(false);
    p["compact_close"] = json!(false);
    mods.set_props(copy, p);
    let restored = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(restored.hits.iter().any(|h| h.key == "filetree"));
    assert_eq!(restored.hits.iter().find(|h| h.key == "title").unwrap().rect.w, full_title_w);
}

#[test]
fn all_five_non_expand_header_actions_emit_in_order_and_chromium_hides_terminal_actions() {
    let mut mods = host();
    let mut p = props(400.0);
    p["tiled"] = json!(false);
    let copy = mods.load(&folder(), p.clone()).unwrap();
    let frame = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();

    let rect_of = |key: &str| frame.hits.iter().find(|h| h.key == key).unwrap().rect;
    assert!(rect_of("filetree").x < rect_of("chromium").x, "filetree precedes chromium");
    assert!(rect_of("close").x > rect_of("split_down").x, "close stays rightmost");

    let mut emitted = Vec::new();
    for action in ["filetree", "chromium", "split_right", "split_down", "close"] {
        let r = rect_of(action);
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        mods.pointer(copy, PointerEvent::Move { x, y });
        mods.pointer(copy, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 });
        mods.pointer(copy, PointerEvent::Up { x, y, button: Button::Left });
        for req in mods.take_requests() {
            match req {
                Request::Run { copy: owner, name, args } if owner == copy && name == "PaneHeaderAction" => {
                    emitted.push(args["action"].as_str().unwrap().to_owned());
                }
                other => panic!("unexpected request: {other:?}"),
            }
        }
    }
    assert_eq!(emitted, ["filetree", "chromium", "split_right", "split_down", "close"]);

    // Non-terminal (Chromium) pane omits terminal-only shortcuts across compact toggles.
    p["terminal"] = json!(false);
    p["compact"] = json!(true);
    mods.set_props(copy, p.clone());
    mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    p["compact"] = json!(false);
    mods.set_props(copy, p);
    let chromium = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    for forbidden in ["filetree", "chromium", "split_right", "split_down"] {
        assert!(!chromium.hits.iter().any(|h| h.key == forbidden), "Chromium must omit {forbidden}");
    }
    assert!(chromium.hits.iter().any(|h| h.key == "close"));
}

#[test]
fn narrow_touch_header_keeps_only_close_inside_bounds_and_compact_title_tracks_resize() {
    let mut mods = host();
    let mut p = props(400.0);
    p["touch"] = json!(true);
    p["hovered"] = json!(false);
    p["compact"] = json!(true);
    p["compact_close"] = json!(true);
    let copy = mods.load(&folder(), p.clone()).unwrap();

    // Zoomed-out touch header keeps only title (no stray-tap close).
    let zoomed_out = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(zoomed_out.hits.iter().any(|h| h.key == "title"));
    assert!(!zoomed_out.hits.iter().any(|h| h.key == "close"));

    // Normal zoom at narrow widths (90 px, 170 px) keeps only close inside bounds, not a partial toolbar.
    p["compact"] = json!(false);
    p["compact_close"] = json!(false);
    for width in [90.0_f32, 170.0] {
        p["width"] = json!(width);
        mods.set_props(copy, p.clone());
        let narrow = mods.frame(copy, (width, 30.0), &mut MonospaceMeasure).unwrap();
        let close = narrow.hits.iter().find(|h| h.key == "close").expect("narrow touch keeps close").rect;
        assert!(close.x + close.w <= width, "width={width}: close {close:?} overflows pane");
        for hidden in ["filetree", "chromium", "split_right", "split_down"] {
            assert!(!narrow.hits.iter().any(|h| h.key == hidden), "width={width}: must hide {hidden}");
        }
    }

    // Widening restores full touch shortcuts.
    p["width"] = json!(400.0);
    mods.set_props(copy, p.clone());
    let widened = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    for action in ["filetree", "chromium", "split_right", "split_down", "close"] {
        assert!(widened.hits.iter().any(|h| h.key == action), "widened header restores {action}");
    }

    // Desktop compact unfocused title tracks resize 320 -> 180 (delta 140), then focus restores close.
    p["touch"] = json!(false);
    p["hovered"] = json!(true);
    p["compact"] = json!(true);
    p["compact_close"] = json!(false);
    p["width"] = json!(320.0);
    mods.set_props(copy, p.clone());
    let wide_w = mods.frame(copy, (320.0, 30.0), &mut MonospaceMeasure).unwrap()
        .hits.iter().find(|h| h.key == "title").unwrap().rect.w;
    p["width"] = json!(180.0);
    mods.set_props(copy, p.clone());
    let narrow_w = mods.frame(copy, (180.0, 30.0), &mut MonospaceMeasure).unwrap()
        .hits.iter().find(|h| h.key == "title").unwrap().rect.w;
    assert!((wide_w - narrow_w - 140.0).abs() < 1e-3, "wide={wide_w} narrow={narrow_w}");

    p["compact_close"] = json!(true);
    mods.set_props(copy, p);
    let focused_narrow = mods.frame(copy, (180.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(focused_narrow.hits.iter().any(|h| h.key == "close"));
    assert!(focused_narrow.hits.iter().find(|h| h.key == "title").unwrap().rect.w < narrow_w);
}

#[test]
fn agent_waiting_icon_precedes_actions_without_spinning_and_hides_in_strip_or_compact() {
    let mut mods = host();
    let mut p = props(400.0);
    p["hovered"] = json!(false);
    p["status"] = json!("");
    p["status_strip"] = json!(false);
    let copy = mods.load(&folder(), p.clone()).unwrap();

    let none_frame = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!none_frame.hits.iter().any(|h| h.key == "agent"));

    // Waiting shows a still icon without hover.
    p["status"] = json!("waiting");
    p["status_label"] = json!("Waiting");
    mods.set_props(copy, p.clone());
    let waiting = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(waiting.hits.iter().any(|h| h.key == "agent"));
    assert!(waiting.draws.iter().any(|d| matches!(
        d,
        Draw::Svg { path, spin_ms: None, .. } if path == "circle-pause.svg"
    )));

    // On hover, the agent status icon sits to the left of the action group.
    p["hovered"] = json!(true);
    mods.set_props(copy, p.clone());
    let hovered = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    let agent = hovered.hits.iter().find(|h| h.key == "agent").expect("agent hit on hover").rect;
    let filetree = hovered.hits.iter().find(|h| h.key == "filetree").expect("filetree hit on hover").rect;
    assert!(agent.x < filetree.x, "agent ({agent:?}) must precede filetree ({filetree:?})");

    // Showing the status strip hides the duplicate header status icon even while hovered.
    p["status_strip"] = json!(true);
    mods.set_props(copy, p.clone());
    let stripped = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!stripped.hits.iter().any(|h| h.key == "agent"));

    // Compact headers hide the status icon as well.
    p["status_strip"] = json!(false);
    p["compact"] = json!(true);
    p["compact_close"] = json!(true);
    mods.set_props(copy, p);
    let compact = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!compact.hits.iter().any(|h| h.key == "agent"));
}

#[test]
fn touch_suppresses_tooltips_filetree_toggle_emits_nothing_and_sole_tile_reserves_expand() {
    let mut mods = host();
    let mut p = props(400.0);
    p["touch"] = json!(true);
    p["hovered"] = json!(false);
    p["tiled"] = json!(true);
    p["can_expand"] = json!(true);
    p["filetree_open"] = json!(true);
    p["tooltips"] = json!({
        "expand": "Expand pane to Main View",
        "filetree": "Close filetree for this pane",
        "chromium": "Open a new Chromium for this terminal",
        "split_right": "Left-click: new pane right. Right-click: new pane left.",
        "split_down": "Left-click: new pane below. Right-click: new pane above.",
        "close": "Close pane",
    });
    let copy = mods.load(&folder(), p.clone()).unwrap();
    let touch_frame = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    for action in ["filetree", "chromium", "split_right", "split_down", "expand", "close"] {
        let r = touch_frame.hits.iter().find(|h| h.key == action).expect(action).rect;
        let tip = mods.tooltip(copy, r.x + r.w / 2.0, r.y + r.h / 2.0);
        assert!(
            tip.as_deref().unwrap_or("").is_empty(),
            "touch mode must suppress tooltip for {action}, got {tip:?}"
        );
    }

    // Desktop hover retains the Right-click split hint.
    p["touch"] = json!(false);
    p["hovered"] = json!(true);
    mods.set_props(copy, p.clone());
    let desktop_frame = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    let split = desktop_frame.hits.iter().find(|h| h.key == "split_right").unwrap().rect;
    let split_tip = mods.tooltip(copy, split.x + split.w / 2.0, split.y + split.h / 2.0).unwrap_or_default();
    assert!(split_tip.contains("Right-click"), "desktop split_right tooltip: {split_tip:?}");

    // Topology filetree_open state toggles highlight without synthesizing actions.
    let filetree_color = |frame: &graffitty_mods::Frame| {
        frame.draws.iter().find_map(|d| match d {
            Draw::Svg { path, color, .. } if path == "folder-tree.svg" => Some(*color),
            _ => None,
        }).expect("filetree svg draw")
    };
    let open_color = filetree_color(&desktop_frame);
    assert!(open_color.b > 0.95 && open_color.r < 0.35, "open filetree icon is highlighted blue: {open_color:?}");
    p["filetree_open"] = json!(false);
    mods.set_props(copy, p.clone());
    let closed_frame = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    let closed_color = filetree_color(&closed_frame);
    assert!(closed_color.r > 0.99 && closed_color.g > 0.99 && closed_color.b > 0.99);
    assert!(mods.take_requests().is_empty(), "filetree_open state updates must never synthesize actions");

    // Floating pane reserves no expand slot; desktop sole tile reserves a disabled expand slot.
    p["tiled"] = json!(false);
    p["can_expand"] = json!(false);
    mods.set_props(copy, p.clone());
    let floating = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!floating.hits.iter().any(|h| h.key == "expand"));
    let floating_title_w = floating.hits.iter().find(|h| h.key == "title").unwrap().rect.w;

    p["tiled"] = json!(true);
    p["can_expand"] = json!(false);
    mods.set_props(copy, p.clone());
    let sole_tile = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert!(!sole_tile.hits.iter().any(|h| h.key == "expand"), "sole tile expand is non-interactive");
    let sole_title_w = sole_tile.hits.iter().find(|h| h.key == "title").unwrap().rect.w;
    assert!((floating_title_w - sole_title_w - 28.0).abs() < 1e-3, "disabled expand reserves 24px + 4px gap");
    let split_down = sole_tile.hits.iter().find(|h| h.key == "split_down").unwrap().rect;
    let disabled_x = split_down.x + split_down.w + 4.0 + 12.0;
    mods.pointer(copy, PointerEvent::Down { x: disabled_x, y: 15.0, button: Button::Left, click_count: 1 });
    mods.pointer(copy, PointerEvent::Up { x: disabled_x, y: 15.0, button: Button::Left });
    assert!(mods.take_requests().is_empty(), "clicking disabled expand emits nothing");

    // Returning to floating recovers the full title width.
    p["tiled"] = json!(false);
    mods.set_props(copy, p);
    let back_floating = mods.frame(copy, (400.0, 30.0), &mut MonospaceMeasure).unwrap();
    assert_eq!(back_floating.hits.iter().find(|h| h.key == "title").unwrap().rect.w, floating_title_w);
}
