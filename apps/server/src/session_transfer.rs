//! Move a live tab between local sessions without replacing any PTY.
use crate::{Error, Server, session_management, workspace};
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn apply(server: &mut Server, attached: &str, request: &Value) -> Result<Value, Error> {
    let tab = request["tab"].as_u64().ok_or("Expected source tab ID")?;
    let target = match request.get("destination") {
        None | Some(Value::Null) => {
            if server.workspaces.len() >= 64 { return Err("Session limit reached".into()); }
            session_management::fresh_key()
        }
        Some(Value::String(name)) => server.workspaces.resolve(name)?,
        _ => return Err("Destination session not found".into()),
    };
    let origin;
    let (source, pane) = if let Some(key) = request.get("pane") {
        let anchor = key.as_str().ok_or("Expected pane address")?;
        origin = server.workspaces.resolve(request["source"].as_str().ok_or("Missing source session")?)?;
        let dest = request["destination_tab"].as_u64().ok_or("Missing destination tab")?;
        if target != attached || request["expected_revision"].as_u64() != Some(server.workspace_state.snapshot(attached).revision) {
            return Err("Drop destination changed".into());
        }
        let edges = crate::regroup::connection_edges(server, &origin);
        let keys = graffitty_workspace_core::graph::connected_component(anchor, edges.iter()).into_iter().collect();
        (origin.as_str(), Some(workspace::PaneTransfer { anchor, keys, destination_tab: dest,
            placement: serde_json::from_value(request["placement"].clone())? }))
    } else {
        origin = whole_tab_source(request, attached, |name| Ok(server.workspaces.resolve(name)?))?;
        (origin.as_str(), None)
    };
    if source == target { return Err("Source and destination sessions are identical".into()); }
    let next = server.next.checked_add(1).ok_or("Server identity exhausted")?;
    // A tab identity also guards against a target name being killed and reused
    // while the user was dragging to its old window.
    if let Some(witness) = request["destination_tab"].as_u64() {
        if !server.sessions.values().any(|s| s.workspace == target && s.tab == witness)
            && !server.chromiums.values().any(|b| b.workspace == target && b.tab == witness) {
            return Err("Destination tab is no longer in that session".into());
        }
    }
    let carries = |id| pane.as_ref().is_none_or(|p| p.keys.contains(&graffitty_protocol::pane_id::address(id)));
    let terminals: HashSet<_> = server.sessions.values()
        .filter(|s| s.workspace == source && s.tab == tab && carries(s.id)).map(|s| s.id).collect();
    let chromiums: Vec<_> = server.chromiums.values()
        .filter(|b| b.workspace == source && b.tab == tab && carries(b.id)).map(|b| b.id).collect();
    if terminals.is_empty() && chromiums.is_empty() { return Err("Tab is not in this session".into()); }
    crate::regroup::check_expected_move(
        request.get("expected_move"),
        tab,
        terminals.iter().chain(&chromiums).copied().map(graffitty_protocol::pane_id::address),
    )?;
    // Chromium lifetime follows its owner (a terminal or parent Chromium).
    // Keep a split ownership group intact rather than silently leaving a
    // foreign-session dependency.
    if splits_chromium_ownership(
        server.chromiums.values().filter(|b| b.workspace == source).map(|b| (b.id, b.owner)),
        &terminals,
        &chromiums,
    ) {
        return Err("Move owned chromiums into their terminal's tab before transferring the tab".into());
    }
    workspace::sync(server, source)?;
    if server.workspaces.contains(&target) { workspace::sync(server, &target)?; }
    server.workspace_state.transfer_tab(source, &target, tab, pane.as_ref())?;
    // All validation and disk writes succeeded. The remaining changes cannot
    // fail, and the event loop publishes only the complete new membership.
    let destination_tab = pane.as_ref().map_or(tab, |p| p.destination_tab);
    for id in &terminals {
        let member = server.sessions.get_mut(id).unwrap();
        member.workspace.clone_from(&target);
        member.tab = destination_tab;
        // Viewers of the destination get only what it reports from now on.
        member.moved_session();
    }
    for id in &chromiums {
        let member = server.chromiums.get_mut(id).unwrap();
        member.workspace.clone_from(&target);
        member.tab = destination_tab;
    }
    if server.workspaces.insert(target.clone()) {
        server.workspace_incarnations.insert(target.clone(), server.workspaces.info(&target).id.0);
        server.next = next;
    }
    let mut from_graph = server.graphs.remove(source).unwrap_or_else(|| crate::graph::Graph::with_activity_clock(server.settings.nodes.clone(), server.activity_clock.clone()));
    let destination = server.graphs.entry(target.clone()).or_insert_with(||
        crate::graph::Graph::with_activity_clock(server.settings.nodes.clone(), server.activity_clock.clone()));
    from_graph.transfer_nodes_to(&terminals, destination);
    server.completions.transfer(source, &target, &terminals, destination);
    for submission in server.native_pending.values_mut() { crate::native_delivery::move_record(&mut submission.record, source, &target, &terminals); }
    server.workers.transfer_deliveries(source, &target, &terminals);
    let empty = !server.sessions.values().any(|s| s.workspace == source)
        && !server.chromiums.values().any(|b| b.workspace == source);
    if empty {
        server.workspaces.remove(source);
        server.workspace_incarnations.remove(source);
    } else { server.graphs.insert(source.into(), from_graph); }
    Ok(json!({"workspace":server.workspaces.id(&target),"tab":destination_tab,"source_empty":empty}))
}

/// The session a whole tab leaves: the one the client names, as a pane
/// transfer does, or else the attached one. Naming a source grants nothing
/// new: authentication covers the whole server, so a client could switch
/// there first. `apply` still requires the tab to be in that session.
fn whole_tab_source(
    request: &Value,
    attached: &str,
    resolve: impl FnOnce(&str) -> Result<String, Error>,
) -> Result<String, Error> {
    match request.get("source") {
        None | Some(Value::Null) => Ok(attached.to_owned()),
        Some(Value::String(name)) => resolve(name),
        Some(_) => Err("Expected source session name".into()),
    }
}

/// Whether transferring `moving_terminals` and `moving_chromiums` out of the
/// source workspace would separate any owned Chromium (direct or sibling) from
/// its owner.
fn splits_chromium_ownership(
    source_chromiums: impl IntoIterator<Item = (u64, u64)>,
    moving_terminals: &HashSet<u64>,
    moving_chromiums: &[u64],
) -> bool {
    source_chromiums.into_iter().any(|(id, owner)| {
        owner != id
            && (moving_chromiums.contains(&id)
                != (moving_terminals.contains(&owner) || moving_chromiums.contains(&owner)))
    })
}

#[cfg(test)]
mod tests {
    use super::{splits_chromium_ownership, whole_tab_source};
    use serde_json::json;
    use std::collections::HashSet;

    fn resolve(name: &str) -> Result<String, crate::Error> {
        match name {
            "$1" | "work" => Ok("one".into()),
            "$2" => Ok("two".into()),
            _ => Err(format!("Session not found: {name}").into()),
        }
    }

    /// Without `source` a whole tab leaves the attached session, as before.
    #[test]
    fn a_whole_tab_leaves_the_attached_session_by_default() {
        for request in [json!({"tab": 4}), json!({"tab": 4, "source": null})] {
            assert_eq!(whole_tab_source(&request, "two", resolve).unwrap(), "two");
        }
    }

    /// A window previewing the destination names the tab's own session.
    #[test]
    fn a_named_source_resolves_like_a_destination() {
        assert_eq!(whole_tab_source(&json!({"tab": 4, "source": "$1"}), "two", resolve).unwrap(), "one");
        assert_eq!(whole_tab_source(&json!({"tab": 4, "source": "work"}), "two", resolve).unwrap(), "one");
    }

    /// An unknown or malformed source is refused before anything moves.
    #[test]
    fn an_unknown_or_malformed_source_is_refused() {
        assert!(whole_tab_source(&json!({"tab": 4, "source": "missing"}), "two", resolve).is_err());
        for source in [json!(1), json!(true), json!(["$1"]), json!({"name": "$1"})] {
            let error = whole_tab_source(&json!({"tab": 4, "source": source}), "two", resolve).unwrap_err();
            assert_eq!(error.to_string(), "Expected source session name");
        }
    }

    /// Sibling Chromium windows owned by another Chromium move cleanly with
    /// their chain and are blocked when any link would stay behind.
    #[test]
    fn chromium_ownership_chain_moves_together_and_never_splits_across_sessions() {
        let chain = [(10, 1), (11, 10)];
        // Terminal + main Chromium + sibling Chromium all in the transferred tab.
        assert!(!splits_chromium_ownership(chain, &HashSet::from([1]), &[10, 11]));
        // Standalone Chromium + sibling Chromium in the transferred tab.
        assert!(!splits_chromium_ownership([(10, 10), (11, 10)], &HashSet::new(), &[10, 11]));
        // Sibling left in another tab while terminal + main Chromium transfer.
        assert!(splits_chromium_ownership(chain, &HashSet::from([1]), &[10]));
        // Sibling transferring without its parent Chromium.
        assert!(splits_chromium_ownership(chain, &HashSet::new(), &[11]));
        // Main + sibling transferring without their owning terminal.
        assert!(splits_chromium_ownership(chain, &HashSet::new(), &[10, 11]));
        // Terminal transferring without its owned Chromium chain.
        assert!(splits_chromium_ownership(chain, &HashSet::from([1]), &[]));
        // Unrelated tab transfer does not trip on an intact chain in another tab.
        assert!(!splits_chromium_ownership(chain, &HashSet::from([2]), &[]));
    }
}
