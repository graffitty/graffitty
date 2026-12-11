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
            | "tiling.split" | "tiling.balance-sizes" | "tiling.new-window"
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
            if !matches!(direction, "left" | "right" | "up" | "down") {
                return Err(invalid("Expected left, right, up or down"));
            }
            if !layout.enabled {
                return Err(api::error("not_tiled", "Use tiling layout tiles first"));
            }
            layout.direction(verb, direction, area).map_err(|e| api::error("no_neighbor", &e.to_string()))?;
        }
        "split" => {
            layout.axis = match params["orientation"].as_str() {
                Some("horizontal") => graffitty_workspace_core::tiling::Axis::Horizontal,
                Some("vertical") => graffitty_workspace_core::tiling::Axis::Vertical,
                Some("opposite") => layout.axis.opposite(),
                _ => return Err(invalid("Expected horizontal, vertical or opposite")),
            };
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
        "tiling": layout.enabled,
        "split": layout.axis.name(),
        "tiles": arranged.tiles,
        "panes": panes,
    })
}
