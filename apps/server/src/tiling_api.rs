//! `tiling.*` for the calling terminal's tab, answered by the server.
//!
//! The tab's layout is shared state, so these work with no window attached
//! and every client shows the result. `tiling.view` (Main or Overview) and
//! `tiling.focus` change one window's view; the window answers them.
use crate::{Error, Server, api, terminal_run, workspace};
use graffitty_workspace_core::tiling::{Rect, TabLayout};
use serde_json::{Value, json};

pub fn handles(method: &str) -> bool {
    matches!(
        method,
        "tiling.status" | "tiling.layout" | "tiling.move" | "tiling.join-with"
            | "tiling.split" | "tiling.expand-pane-to-main-view" | "tiling.balance-sizes" | "tiling.new-window"
    )
}

pub fn dispatch(server: &mut Server, caller: u64, method: &str, params: &Value) -> Result<Value, Error> {
    let (workspace, tab) = {
        let session = server.sessions.get(&caller)
            .ok_or_else(|| api::error("workspace_closed", "Terminal no longer exists"))?;
        (session.workspace.clone(), session.tab)
    };
    workspace::sync(server, &workspace)?;
    let state = server.workspace_state.snapshot(&workspace);
    let mut layout = state.layout.tabs.get(&tab).cloned().ok_or("Unknown workspace tab")?;
    let area = state.tabs[&tab].area;
    let verb = method.strip_prefix("tiling.").unwrap_or(method);
    let allowed: &[&str] = match verb {
        "layout" => &["layouts"],
        "move" | "join-with" => &["direction"],
        "split" => &["orientation"],
        _ => &[],
    };
    terminal_run::reject_unknown(params, allowed)?;
    let invalid = |message: &str| api::error("invalid_params", message);
    match verb {
        "status" => return Ok(status(tab, &layout, area)),
        "layout" => {
            let modes: Vec<String> = serde_json::from_value(params["layouts"].clone())
                .map_err(|_| invalid("Expected a nonempty layouts array"))?;
            layout.cycle(&modes, area).map_err(|e| invalid(&e.to_string()))?;
        }
        "move" | "join-with" => {
            let direction = params["direction"].as_str().unwrap_or("");
            apply_direction(&mut layout, verb, direction, area)?;
        }
        "split" => {
            layout.axis = match params["orientation"].as_str() {
                Some("horizontal") => graffitty_workspace_core::tiling::Axis::Horizontal,
                Some("vertical") => graffitty_workspace_core::tiling::Axis::Vertical,
                Some("opposite") => layout.axis.opposite(),
                _ => return Err(invalid("Expected horizontal, vertical or opposite")),
            };
        }
        "expand-pane-to-main-view" => {
            let key = layout.focused.clone();
            if !layout.toggle_expanded(&key) {
                return Err(invalid("Select a Main View tile with at least one other tile"));
            }
        }
        "balance-sizes" => {
            layout.tiles = layout.normalized_tiles();
            if let Some(tiles) = &mut layout.tiles {
                tiles.balance();
            }
        }
        "new-window" => {
            // Beside the pane the user sees focused; the caller if none is.
            let source = graffitty_protocol::pane_id::parse(&layout.focused).unwrap_or(caller);
            let created = workspace::create_pane(server, &workspace, source, &json!({"kind": "pane", "axis": layout.axis}))?;
            let state = server.workspace_state.snapshot(&workspace);
            let layout = state.layout.tabs.get(&tab).cloned().ok_or("Unknown workspace tab")?;
            let mut result = status(tab, &layout, state.tabs[&tab].area);
            result["created"] = json!(format!("t{created}"));
            return Ok(result);
        }
        _ => return Err(api::error("unknown_method", "Unknown tiling command")),
    }
    terminal_run::apply_layout(server, &workspace, tab, layout)?;
    let state = server.workspace_state.snapshot(&workspace);
    let layout = state.layout.tabs.get(&tab).cloned().ok_or("Unknown workspace tab")?;
    Ok(status(tab, &layout, state.tabs[&tab].area))
}

/// The tab's shared layout. Rectangles are in the tab's main area, as the
/// window that sizes it last fitted it.
fn status(tab: u64, layout: &TabLayout, area: Rect) -> Value {
    let mut arranged = layout.clone();
    let rects = arranged.arrange(area);
    let panes: Vec<Value> = layout.windows.iter().map(|window| {
        let rect = rects.get(&window.key).copied().unwrap_or_default();
        json!({
            "pane": window.key,
            "stashed": window.stashed,
            "shown": window.shown,
            "rect": {"x": rect[0], "y": rect[1], "width": rect[2], "height": rect[3]},
        })
    }).collect();
    json!({
        "tab": tab,
        "tab_target": format!("@{tab}"),
        "focused": layout.focused,
        "expanded": layout.expanded_tile(),
        "tiling": layout.enabled,
        "split": layout.axis.name(),
        "tiles": arranged.tiles,
        "panes": panes,
    })
}

fn apply_direction(layout: &mut TabLayout, verb: &str, direction: &str, area: Rect) -> Result<(), Error> {
    if !matches!(direction, "left" | "right" | "up" | "down") {
        return Err(api::error("invalid_params", "Expected left, right, up or down"));
    }
    if !layout.enabled {
        return Err(api::error("not_tiled", "Use tiling layout tiles first"));
    }
    let mut next = layout.clone();
    next.tiles = next.normalized_tiles();
    next.direction(verb, direction, area)
        .map_err(|e| api::error("no_neighbor", &e.to_string()))?;
    *layout = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::apply_direction;
    use graffitty_workspace_core::tiling::{AREA, Axis, Kind, Node, TabLayout, Window};

    fn tiled_tab(keys: &[&str], tiles: Option<Node>) -> TabLayout {
        TabLayout {
            enabled: true,
            focused: keys[0].into(),
            windows: keys.iter().map(|k| Window::new(*k, [0., 0., 300., 200.])).collect(),
            tiles,
            ..Default::default()
        }
    }

    #[test]
    fn move_and_join_work_when_tiles_were_unmaterialized_after_enabling_tiling() {
        let mut layout = TabLayout {
            enabled: false,
            focused: "t1".into(),
            windows: vec![
                Window::new("t1", [0., 0., 300., 200.]),
                Window::new("t2", [320., 0., 300., 200.]),
            ],
            ..Default::default()
        };
        layout.cycle(&["tiles".into()], AREA).unwrap();
        assert!(layout.enabled && layout.tiles.is_none());

        apply_direction(&mut layout, "move", "right", AREA).unwrap();
        assert_eq!(layout.tiles.as_ref().unwrap().keys(), ["t2", "t1"]);

        let mut join_layout = tiled_tab(&["t1", "t2", "t3"], None);
        join_layout.focused = "t3".into();
        apply_direction(&mut join_layout, "join-with", "left", AREA).unwrap();
        assert_eq!(join_layout.tiles.as_ref().unwrap().axis(), Some(Axis::Horizontal));
        let Kind::Split { children, .. } = &join_layout.tiles.as_ref().unwrap().kind else {
            panic!("expected horizontal split");
        };
        assert!(
            children
                .iter()
                .any(|n| n.axis() == Some(Axis::Vertical) && n.keys() == ["t2", "t3"])
        );
    }

    #[test]
    fn move_works_when_tiles_tree_is_missing_newly_added_panes() {
        let mut layout = tiled_tab(&["t1", "t2"], Some(Node::leaf("t1")));
        layout.focused = "t2".into();
        apply_direction(&mut layout, "move", "left", AREA).unwrap();
        assert_eq!(layout.tiles.as_ref().unwrap().keys(), ["t2", "t1"]);
    }

    #[test]
    fn direction_failure_preserves_layout_unchanged() {
        let mut layout = tiled_tab(&["t1", "t2"], None);
        let before = layout.clone();
        assert!(apply_direction(&mut layout, "move", "left", AREA).is_err());
        assert_eq!(layout, before);
        assert!(apply_direction(&mut layout, "move", "diagonal", AREA).is_err());
        assert_eq!(layout, before);
        layout.enabled = false;
        let floating = layout.clone();
        assert!(apply_direction(&mut layout, "move", "right", AREA).is_err());
        assert_eq!(layout, floating);
    }
}
