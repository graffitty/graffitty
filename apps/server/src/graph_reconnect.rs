use crate::Error;
use serde_json::Value;

pub fn reconnect(server: &mut crate::Server, workspace: &str, value: &Value) -> Result<(), Error> {
    let tab = value["tab"].as_u64().ok_or("Expected tab")?;
    let revision = value["expected_revision"]
        .as_u64()
        .ok_or("Expected workspace revision")?;
    // Pruning another removed wire's route does not invalidate the drag.
    if !server.workspace_state.accepts(workspace, revision) {
        return Err("Workspace changed during the drag".into());
    }
    let state = server.workspace_state.snapshot(workspace);
    let mut layout = state.layout.tabs.get(&tab).ok_or("Unknown tab")?.clone();
    let output = value["output"]
        .as_bool()
        .ok_or("Expected endpoint direction")?;
    let node = value["node"].as_str().ok_or("Expected node")?;
    let port = value["port"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("Expected port")?;
    let originals: Vec<graffitty_protocol::graph::Edge> =
        serde_json::from_value(value["wires"].clone())?;
    let in_tab = |key: &str| {
        graffitty_workspace_core::pane_id::parse(key)
            .and_then(|id| server.sessions.get(&id))
            .is_some_and(|s| s.workspace == workspace && s.tab == tab)
    };
    if !in_tab(node) || originals.iter().any(|e| !in_tab(&e.from) || !in_tab(&e.to)) {
        return Err("Choose live panes in this tab".into());
    }
    let graph = server
        .graphs
        .get_mut(workspace)
        .ok_or("Unknown workspace graph")?;
    graph.reconnect(&originals, output, node, port, |changes| {
        let visual = &mut layout.graph_visual;
        let mut copies = std::collections::HashMap::new();
        let moving: std::collections::HashSet<_> = changes.iter().map(|(old, _)| old).collect();
        let shared: std::collections::HashSet<_> = visual
            .routes
            .iter()
            .filter(|(k, _)| !moving.contains(k))
            .flat_map(|(_, route)| route.iter().cloned())
            .collect();
        for (old, new) in changes {
            if let Some(mut route) = visual.routes.remove(old) {
                for id in &mut route {
                    if output && shared.contains(id) {
                        let copy = copies.entry(id.clone()).or_insert_with(|| {
                            let key = uuid::Uuid::new_v4().to_string();
                            visual
                                .reroutes
                                .insert(key.clone(), visual.reroutes[id].clone());
                            key
                        });
                        id.clone_from(copy);
                    }
                }
                visual.routes.insert(new.clone(), route);
            }
        }
        server
            .workspace_state
            .edit(
                workspace,
                state.revision,
                graffitty_workspace_core::state::Edit::Tab {
                    tab,
                    layout,
                    settings: None,
                },
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    })?;
    server.save_owner_state()
}
