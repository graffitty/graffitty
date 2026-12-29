//! Remote-client policies independent of a scene tree or transport API.
use std::collections::BTreeMap;

/// A remote login initially presents a catalog. A switch can still change
/// the input destination after its caller cancels, so wait for the newest
/// reply in wire order even when no one is awaiting it.
#[derive(Default)]
pub struct InputTarget {
    selected: bool,
    pending: Option<u64>,
}

impl InputTarget {
    pub fn new(selected: bool) -> Self {
        Self { selected, pending: None }
    }

    pub fn select(&mut self, selected: bool) {
        self.selected = selected;
    }

    pub fn switching(&mut self, request: u64) {
        self.pending = Some(request);
    }

    pub fn replied(&mut self, request: u64) {
        if self.pending == Some(request) {
            self.pending = None;
        }
    }

    pub fn accepts_input(&self) -> bool {
        self.selected && self.pending.is_none()
    }

    /// The server has a workspace selected for this connection, as of the
    /// last `ready`, `session_switched` or `session_closed` read.
    pub fn selected(&self) -> bool {
        self.selected
    }
}

/// Commit the device-local view only after its contents have reached disk.
pub fn save_view(path: &std::path::Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    let directory = path.parent().ok_or_else(|| Error::from(ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    file.write_all(content)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// Reuse an open session only for its ID or exact target name.
/// Leave prefix and pattern resolution to the live server.
pub fn matches_session(sessions: &serde_json::Value, current: &str, target: &str) -> bool {
    let target = target.strip_suffix(':').unwrap_or(target);
    if current.is_empty() || target.is_empty() { return false; }
    if target.starts_with('$') { return target == current; }
    let name = target.strip_prefix('=').unwrap_or(target);
    sessions.as_array().into_iter().flatten().any(|row| {
        row["id"].as_str() == Some(current)
            && row["name"].as_str().or_else(|| current.strip_prefix('$')) == Some(name)
    })
}

/// Preserve a pending first attachment across a redial. With no preference,
/// an empty string asks restore_session to choose the first live session.
pub fn reconnect_preference<'a>(
    current: &'a str,
    restoring: Option<&'a str>,
    initial: Option<&'a str>,
    last: &'a str,
) -> &'a str {
    if !current.is_empty() {
        return current;
    }
    // A named session can be recreated under a different ID while offline.
    // An automatic choice has no name, so keep its in-flight ID if available.
    initial.filter(|name| !name.is_empty()).or(restoring).or(initial).unwrap_or(last)
}

/// View restoration chooses only from the server's current inventory. An
/// empty server stays connected without creating or inventing a session.
pub fn restore_session(sessions: &serde_json::Value, preferred: &str) -> Option<String> {
    let entries = sessions.as_array()?;
    let selected = entries.iter().find(|entry| entry["id"].as_str() == Some(preferred))
        .or_else(|| entries.iter().find(|entry| !preferred.is_empty() && entry["name"].as_str() == Some(preferred)))
        .or_else(|| entries.first())?;
    selected["id"].as_str().map(str::to_owned)
}

/// Keep the original session name until attachment. A fresh catalog can
/// resolve that name to a different ID after the first target disappears.
pub fn restore_switch(
    sessions: &serde_json::Value,
    preferred: &mut Option<String>,
    current: &str,
    refused: Option<&str>,
) -> Option<String> {
    let target = restore_session(sessions, preferred.as_deref()?)?;
    if target == current {
        // A no-op switch would never emit session_switched.
        *preferred = None;
        return None;
    }
    (Some(target.as_str()) != refused).then_some(target)
}

/// The session `step` places from `current` in server order, wrapping at
/// both ends. None when there is no other session to step to.
pub fn adjacent_session(sessions: &serde_json::Value, current: &str, step: i64) -> Option<String> {
    let ids: Vec<_> = sessions.as_array()?.iter().filter_map(|entry| entry["id"].as_str()).collect();
    let Some(index) = ids.iter().position(|id| *id == current) else {
        return ids.first().map(|id| (*id).to_owned());
    };
    let target = ids[(index as i64 + step).rem_euclid(ids.len() as i64) as usize];
    (target != current).then(|| target.to_owned())
}

/// Number shortcuts count from one in server order. Nine selects the final entry.
pub fn numbered_session(sessions: &serde_json::Value, number: u8) -> Option<String> {
    let entries = sessions.as_array()?;
    let target = match number {
        1..=8 => entries.get(usize::from(number - 1)),
        9 => entries.last(),
        _ => None,
    }?;
    target["id"].as_str().map(str::to_owned)
}

/// The previously viewed session, while the server still lists it.
pub fn last_session(sessions: &serde_json::Value, last: &str, current: &str) -> Option<String> {
    let listed = sessions.as_array()?.iter().any(|entry| entry["id"].as_str() == Some(last));
    (listed && last != current).then(|| last.to_owned())
}

/// Where a window goes when its own session `closed` ends: the session it
/// viewed before (`last`), else the first in server order.
///
/// Sessions in `shown` are already held by another window and are skipped.
/// None when nothing is left to show.
pub fn fallback_session(sessions: &serde_json::Value, closed: &str, last: &str, shown: &[String]) -> Option<String> {
    let ids: Vec<_> = sessions.as_array()?.iter().filter_map(|entry| entry["id"].as_str())
        .filter(|id| *id != closed && !shown.iter().any(|other| other == id)).collect();
    ids.iter().copied().find(|id| *id == last).or_else(|| ids.first().copied()).map(str::to_owned)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct WireId(pub i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalId(pub i64);
#[derive(Default)]
pub struct Namespace {
    forward: BTreeMap<WireId, LocalId>,
    reverse: BTreeMap<LocalId, WireId>,
}
impl Namespace {
    pub fn bind(&mut self, wire: WireId, local: LocalId) {
        if let Some(old) = self.forward.insert(wire, local) {
            self.reverse.remove(&old);
        }
        if let Some(old) = self.reverse.insert(local, wire) {
            if old != wire {
                self.forward.remove(&old);
            }
        }
    }
    pub fn local(&self, wire: WireId) -> Option<LocalId> {
        self.forward.get(&wire).copied()
    }
    pub fn wire(&self, local: LocalId) -> WireId {
        self.reverse.get(&local).copied().unwrap_or(WireId(local.0))
    }
    pub fn pairs(&self) -> impl Iterator<Item = (WireId, LocalId)> + '_ {
        self.forward.iter().map(|(a, b)| (*a, *b))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Literal,
    Pane,
    Target,
    Tab,
    Node,
    Edge,
    Queues,
    ByEdge,
}
impl Field {
    pub fn from_key(key: &str) -> Self {
        match key {
            "pane" => Self::Pane,
            "target" => Self::Target,
            "tab" => Self::Tab,
            "edge" => Self::Edge,
            "queues" => Self::Queues,
            "by_edge" => Self::ByEdge,
            "node" | "from" | "to" | "source" | "self" | "chromium" | "id" | "owner" | "focus"
            | "closed" => Self::Node,
            _ => Self::Literal,
        }
    }
    pub fn map(self, text: &str, mut id: impl FnMut(i64) -> i64) -> String {
        self.map_with(text, &mut id)
    }
    fn map_with(self, text: &str, id: &mut dyn FnMut(i64) -> i64) -> String {
        if self == Self::Edge {
            return text
                .split('>')
                .map(|end| Self::Node.map_with(end, id))
                .collect::<Vec<_>>()
                .join(">");
        }
        if matches!(self, Self::Literal | Self::Queues | Self::ByEdge) {
            return text.into();
        }
        let (key, suffix) = text.split_once('/').unwrap_or((text, ""));
        if let Some(surface) = graffitty_protocol::pane_id::parse(key) {
            let mapped = graffitty_protocol::pane_id::address(id(surface as i64) as u64);
            return if suffix.is_empty() { mapped } else { format!("{mapped}/{suffix}") };
        }
        if matches!(self, Self::Target | Self::Tab) {
            if let Some(rest) = text.strip_prefix('@') {
                let (number, suffix) = rest
                    .split_once('.')
                    .map(|(n, s)| (n, format!(".{s}")))
                    .unwrap_or((rest, String::new()));
                if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(number) = number.parse::<i64>() {
                        return format!("@{}{suffix}", id(number));
                    }
                }
            }
        }
        text.into()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseAction {
    Retry,
    Authentication,
    Protocol,
}
pub fn close_action(code: i64, password_verified: bool) -> CloseAction {
    match code {
        1008 if !password_verified => CloseAction::Authentication,
        1008 => CloseAction::Protocol,
        1002 | 1003 | 1007 | 1009 | 1010 | 1011 => CloseAction::Protocol,
        _ => CloseAction::Retry,
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SocketState {
    Absent,
    Connecting,
    Open,
    Closing,
    Closed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollAction {
    Wait,
    Connect,
    Read,
    Closed,
    Timeout,
}
pub fn poll_action(
    enabled: bool,
    state: SocketState,
    buffered: bool,
    now: u64,
    deadline: u64,
    retry: u64,
) -> PollAction {
    if !enabled {
        return PollAction::Wait;
    }
    match state {
        SocketState::Absent => {
            if now >= retry {
                PollAction::Connect
            } else {
                PollAction::Wait
            }
        }
        SocketState::Closed if !buffered => PollAction::Closed,
        SocketState::Connecting if now >= deadline => PollAction::Timeout,
        SocketState::Open => PollAction::Read,
        _ if buffered => PollAction::Read,
        _ => PollAction::Wait,
    }
}
/// Field-aware graph/RPC namespace translation shared by native frontends.
/// Message text, paths, and node-defined payloads remain opaque.
pub fn map_value(value: &serde_json::Value, field: Field, id: &mut dyn FnMut(i64) -> i64) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(text) => Value::String(field.map_with(text,id)),
        Value::Array(items) => Value::Array(items.iter().map(|value| map_value(value,field,id)).collect()),
        Value::Object(object) => Value::Object(object.iter().map(|(key,value)| {
            let mapped = match field {Field::Queues=>Field::Node,Field::ByEdge=>Field::Edge,_=>Field::Literal}.map_with(key,id);
            let value = if matches!(key.as_str(),"payload" | "content" | "renderings" | "manifest" | "inputs" | "outputs") {value.clone()}
                else {map_value(value,Field::from_key(key),id)};
            (mapped,value)
        }).collect()),
        _ => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_open_window_matches_only_the_requested_session() {
        let sessions = serde_json::json!([{"id":"$1","name":"work"}, {"id":"$2","automatic_name":"workbench"}]);
        for target in ["work", "=work", "work:", "$1"] {
            assert!(super::matches_session(&sessions, "$1", target));
        }
        for target in ["wor", "workbench", "$2", "1", ""] {
            assert!(!super::matches_session(&sessions, "$1", target));
        }
        assert!(super::matches_session(&sessions, "$2", "2"));
        assert!(!super::matches_session(&sessions, "$2", "workbench"));
    }

    #[test]
    fn redial_before_the_first_attachment_still_selects_a_session() {
        use super::reconnect_preference;
        let sessions = serde_json::json!([{"id":"$3"},{"id":"$8","name":"build"}]);
        for (pending, initial, expected) in [
            (None, None, "$3"),
            (None, Some("build"), "$8"),
            (Some("$8"), None, "$8"),
            (Some("$8"), Some(""), "$8"),
            (Some("$2"), Some("build"), "$8"),
        ] {
            let preferred = reconnect_preference("", pending, initial, "");
            assert_eq!(restore_session(&sessions, preferred).as_deref(), Some(expected));
        }
        assert_eq!(reconnect_preference("$3", Some("$8"), None, "$9"), "$3");
        assert_eq!(reconnect_preference("", None, None, "$9"), "$9");
    }

    #[test]
    fn a_vanished_restore_target_resolves_again_in_either_reply_order() {
        use serde_json::json;
        let original = json!([{"id":"$1"}, {"id":"$2","name":"work"}]);
        let replaced = json!([{"id":"$1"}, {"id":"$5","name":"work"}]);
        let mut preference = Some("work".to_owned());
        assert_eq!(restore_switch(&json!([]), &mut preference, "", None), None);
        assert_eq!(restore_switch(&original, &mut preference, "", None).as_deref(), Some("$2"));
        // Reply first. Wait for a changed catalog instead of repeating the failed request.
        assert_eq!(restore_switch(&original, &mut preference, "", Some("$2")), None);
        assert_eq!(restore_switch(&replaced, &mut preference, "", None).as_deref(), Some("$5"));
        // Catalog first. The refusal can resolve the replacement immediately.
        assert_eq!(restore_switch(&replaced, &mut preference, "", Some("$2")).as_deref(), Some("$5"));
        assert_eq!(restore_switch(&replaced, &mut preference, "$5", None), None);
        assert!(preference.is_none());
    }

    #[test]
    fn view_restore_uses_only_live_sessions_and_does_not_create_one() {
        let sessions = serde_json::json!([{"id":"$3"},{"id":"$8","name":"build"}]);
        assert_eq!(restore_session(&sessions, "build").as_deref(), Some("$8"));
        assert_eq!(restore_session(&sessions, "$8").as_deref(), Some("$8"));
        assert_eq!(restore_session(&sessions, "$0").as_deref(), Some("$3"));
        assert_eq!(restore_session(&serde_json::json!([]), "$8"), None);
    }

    #[test]
    fn session_stepping_wraps_and_last_session_must_still_be_listed() {
        let sessions = serde_json::json!([{"id":"$1"},{"id":"$2"},{"id":"$3"}]);
        assert_eq!(adjacent_session(&sessions, "$3", 1).as_deref(), Some("$1"));
        assert_eq!(adjacent_session(&sessions, "$1", -1).as_deref(), Some("$3"));
        assert_eq!(adjacent_session(&sessions, "$2", 1).as_deref(), Some("$3"));
        assert_eq!(adjacent_session(&sessions, "", 1).as_deref(), Some("$1"));
        assert_eq!(adjacent_session(&serde_json::json!([{"id":"$1"}]), "$1", 1), None);
        assert_eq!(adjacent_session(&serde_json::json!([]), "$1", 1), None);
        assert_eq!(numbered_session(&sessions, 2).as_deref(), Some("$2"));
        assert_eq!(numbered_session(&sessions, 9).as_deref(), Some("$3"));
        assert_eq!(numbered_session(&sessions, 4), None);
        let many = serde_json::json!((1..=12).map(|id| serde_json::json!({"id": id.to_string()})).collect::<Vec<_>>());
        assert_eq!(numbered_session(&many, 8).as_deref(), Some("8"));
        assert_eq!(numbered_session(&many, 9).as_deref(), Some("12"));
        assert_eq!(last_session(&sessions, "$2", "$3").as_deref(), Some("$2"));
        assert_eq!(last_session(&sessions, "$9", "$3"), None);
        assert_eq!(last_session(&sessions, "$3", "$3"), None);
        assert_eq!(last_session(&sessions, "", "$3"), None);
    }

    #[test]
    fn closed_session_falls_back_to_one_no_other_window_shows() {
        let sessions = serde_json::json!([{"id":"$1"},{"id":"$2"},{"id":"$3"}]);
        let none: &[String] = &[];
        assert_eq!(fallback_session(&sessions, "$1", "$3", none).as_deref(), Some("$3"));
        assert_eq!(fallback_session(&sessions, "$1", "", none).as_deref(), Some("$2"));
        // The closed session is never a target, even when still listed or last.
        assert_eq!(fallback_session(&sessions, "$2", "$2", none).as_deref(), Some("$1"));
        assert_eq!(fallback_session(&sessions, "$1", "$2", &["$2".into()]).as_deref(), Some("$3"));
        assert_eq!(fallback_session(&sessions, "$1", "", &["$2".into(), "$3".into()]), None);
        assert_eq!(fallback_session(&serde_json::json!([{"id":"$1"}]), "$1", "", none), None);
        assert_eq!(fallback_session(&serde_json::json!([]), "$1", "", none), None);
    }

    #[test]
    fn identities_roundtrip_without_remapping_titles_or_pids() {
        let mut ns = Namespace::default();
        ns.bind(WireId(7), LocalId(70));
        ns.bind(WireId(8), LocalId(80));
        let edge = Field::Edge.map("t7/out>t8/in", |n| ns.local(WireId(n)).unwrap().0);
        assert_eq!(edge, "t70/out>t80/in");
        assert_eq!(
            Field::Edge.map(&edge, |n| ns.wire(LocalId(n)).0),
            "t7/out>t8/in"
        );
        assert_eq!(Field::Literal.map("t0", |_| 999), "t0");
        assert_eq!(Field::Tab.map("@8.1", |_| 80), "@80.1");
        assert_eq!(Field::Node.map("%oops", |_| 999), "%oops");
    }
    #[test]
    fn custom_port_names_survive_federation() {
        let ports = serde_json::json!([{"id":"t1"},{"id":"c1"}]);
        let graph = serde_json::json!({
            "nodes":[{"node":"t1","manifest":{"outputs":ports},"inputs":ports}],
            "edges":[{"from":"t1","from_port":"c1","to":"t2","to_port":"t1"}],
        });
        let mapped = map_value(&graph, Field::Literal, &mut |id| id + 8);
        assert_eq!(mapped["nodes"][0]["node"], "t9");
        assert_eq!(mapped["nodes"][0]["manifest"], graph["nodes"][0]["manifest"]);
        assert_eq!(mapped["nodes"][0]["inputs"], ports);
        assert_eq!(mapped["edges"][0], serde_json::json!({"from":"t9","from_port":"c1","to":"t10","to_port":"t1"}));
    }

    #[test]
    fn final_packets_drain_and_only_transient_failures_retry() {
        assert_eq!(
            poll_action(true, SocketState::Closed, true, 20, 10, 0),
            PollAction::Read
        );
        assert_eq!(
            poll_action(true, SocketState::Closed, false, 20, 10, 0),
            PollAction::Closed
        );
        assert_eq!(
            poll_action(false, SocketState::Absent, false, 100, 0, 0),
            PollAction::Wait
        );
        assert_eq!(
            poll_action(true, SocketState::Absent, false, 99, 0, 100),
            PollAction::Wait
        );
        assert_eq!(
            poll_action(true, SocketState::Absent, false, 100, 0, 100),
            PollAction::Connect
        );
        assert_eq!(
            poll_action(true, SocketState::Connecting, false, 100, 100, 0),
            PollAction::Timeout
        );
        assert_eq!(close_action(1008, false), CloseAction::Authentication);
        assert_eq!(close_action(1008, true), CloseAction::Protocol);
        assert_eq!(close_action(1002, false), CloseAction::Protocol);
        assert_eq!(close_action(1002, true), CloseAction::Protocol);
        assert_eq!(close_action(1011, false), CloseAction::Protocol);
        assert_eq!(close_action(1011, true), CloseAction::Protocol);
        assert_eq!(close_action(1006, true), CloseAction::Retry);
    }

    #[test]
    fn three_servers_with_colliding_wire_ids_keep_distinct_identities_across_detach() {
        let chromium = graffitty_protocol::pane_id::CHROMIUM_BASE as i64;
        let mut server_a = Namespace::default();
        let mut server_b = Namespace::default();
        let mut server_c = Namespace::default();
        for (ns, base) in [(&mut server_a, 100), (&mut server_b, 200), (&mut server_c, 300)] {
            ns.bind(WireId(1), LocalId(base + 1));
            ns.bind(WireId(chromium + 2), LocalId(chromium + base + 2));
        }

        let locals = [
            server_a.local(WireId(1)).unwrap(),
            server_b.local(WireId(1)).unwrap(),
            server_c.local(WireId(1)).unwrap(),
        ];
        assert!(locals[0] != locals[1] && locals[0] != locals[2] && locals[1] != locals[2]);

        let edge_a = Field::Edge.map("t1/out>c2/in", |n| server_a.local(WireId(n)).unwrap().0);
        let edge_b = Field::Edge.map("t1/out>c2/in", |n| server_b.local(WireId(n)).unwrap().0);
        assert_eq!(edge_a, "t101/out>c102/in");
        assert_eq!(edge_b, "t201/out>c202/in");
        assert_eq!(Field::Edge.map(&edge_a, |n| server_a.wire(LocalId(n)).0), "t1/out>c2/in");
        assert_eq!(Field::Edge.map(&edge_b, |n| server_b.wire(LocalId(n)).0), "t1/out>c2/in");

        // Detach and reattach server A with fresh local IDs: B and C remain unaffected
        // and A's restored Chromium ID resolves independently.
        let mut restored_a = Namespace::default();
        restored_a.bind(WireId(1), LocalId(401));
        restored_a.bind(WireId(chromium + 2), LocalId(chromium + 402));
        assert_eq!(restored_a.wire(LocalId(chromium + 402)), WireId(chromium + 2));
        assert_eq!(server_b.local(WireId(1)), Some(LocalId(201)));
        assert_eq!(server_c.local(WireId(chromium + 2)), Some(LocalId(chromium + 302)));
    }

    #[test]
    fn remote_input_target_blocks_unselected_and_in_flight_switches_until_latest_reply() {
        let mut target = InputTarget::new(false);
        assert!(!target.selected() && !target.accepts_input());
        target.select(true);
        assert!(target.selected() && target.accepts_input());

        // Switching sessions blocks input until the newest switch request replies.
        target.switching(10);
        assert!(!target.accepts_input());
        target.switching(11);
        target.replied(10);
        assert!(!target.accepts_input(), "stale reply must not unlock input before newer switch");
        target.replied(11);
        assert!(target.accepts_input());

        // Disconnecting/closing the session blocks input until re-selected.
        target.select(false);
        assert!(!target.selected() && !target.accepts_input());
    }

    #[test]
    fn graph_connections_targets_pid_rows_and_null_regroup_roundtrip_through_map_value() {
        use serde_json::json;

        let mut ns = Namespace::default();
        ns.bind(WireId(7), LocalId(70));
        ns.bind(WireId(8), LocalId(80));

        let graph = json!({
            "nodes": [{"node": "t7", "pane": "t7"}, {"node": "t8"}],
            "edges": [{"from": "t7", "to": "t8", "from_port": "out", "to_port": "in", "edge": "t7/out>t8/in"}],
            "queues": {"t8": [{"source": "t7", "target": "t8", "edge": "t7/out>t8/in"}]},
            "by_edge": {"t7/out>t8/in": {"count": 1}}
        });
        let mapped = map_value(&graph, Field::Literal, &mut |id| ns.local(WireId(id)).unwrap().0);
        assert_eq!(mapped["nodes"][0]["node"], "t70");
        assert_eq!(mapped["nodes"][0]["pane"], "t70");
        assert_eq!(mapped["edges"][0]["from"], "t70");
        assert_eq!(mapped["edges"][0]["to"], "t80");
        assert_eq!(mapped["edges"][0]["edge"], "t70/out>t80/in");
        assert_eq!(mapped["queues"]["t80"][0]["source"], "t70");
        assert!(mapped["by_edge"].get("t70/out>t80/in").is_some());
        let restored = map_value(&mapped, Field::Literal, &mut |id| ns.wire(LocalId(id)).0);
        assert_eq!(restored, graph);

        let target_alias = map_value(&json!({"target": "@80.1"}), Field::Literal, &mut |id| ns.wire(LocalId(id)).0);
        assert_eq!(target_alias["target"], "@8.1");
        let pid_row = map_value(
            &json!({"pane": "t7", "id": "t7", "tab": "@8", "root_pid": 123}),
            Field::Literal,
            &mut |id| ns.local(WireId(id)).unwrap().0,
        );
        assert_eq!(pid_row, json!({"pane": "t70", "id": "t70", "tab": "@80", "root_pid": 123}));

        // Regroup targeting a new tab keeps `tab: null` intact while mapping the pane address.
        let regroup_new = map_value(
            &json!({"pane": "t70", "tab": null}),
            Field::Literal,
            &mut |id| ns.wire(LocalId(id)).0,
        );
        assert_eq!(regroup_new, json!({"pane": "t7", "tab": null}));
    }

    #[test]
    fn repeated_catalog_still_resolves_an_unattached_restore_preference() {
        use serde_json::json;

        let catalog = json!([{"id": "$4", "agents": []}]);
        let mut preferred = Some("$4".to_owned());
        assert_eq!(restore_switch(&catalog, &mut preferred, "", None).as_deref(), Some("$4"));
        assert_eq!(preferred.as_deref(), Some("$4"));
        // Receiving the identical catalog again while still unattached still yields the switch target.
        assert_eq!(restore_switch(&catalog, &mut preferred, "", None).as_deref(), Some("$4"));
    }

    #[test]
    fn graph_snapshot_map_value_preserves_manifest_journal_revisions_and_limits() {
        use serde_json::json;

        let manifest = json!({
            "inputs": [],
            "outputs": [{"id": "send", "name": "Send", "color": "#89ddbd"}]
        });
        let counts = json!({
            "total": 2,
            "pending": 1,
            "delete_scope": {
                "created_revision": 2,
                "pending_token": "queued",
                "history_token": "finished"
            },
            "by_revision": {
                "1": {"total": 1, "pending": 0},
                "2": {"total": 1, "pending": 1}
            }
        });
        let graph = json!({
            "nodes": [{"node": "t1", "manifest": manifest}],
            "edges": [{"from": "t1", "to": "t2", "from_port": "send", "to_port": "in"}],
            "journal": {
                "events": [{"source": "t1", "target": "t2", "edge": "t1/send>t2/in", "edge_revision": 2}],
                "by_edge": {"t1/send>t2/in": counts}
            },
            "limits": {"pending_per_node": 17, "run_messages": 23}
        });

        let mapped = map_value(&graph, Field::Literal, &mut |id| id + 100);
        assert_eq!(mapped["edges"][0]["from"], "t101");
        assert_eq!(mapped["edges"][0]["to"], "t102");
        assert_eq!(mapped["edges"][0]["from_port"], "send");
        assert_eq!(mapped["edges"][0]["to_port"], "in");
        assert_eq!(mapped["nodes"][0]["node"], "t101");
        assert_eq!(mapped["nodes"][0]["manifest"], graph["nodes"][0]["manifest"]);
        assert_eq!(mapped["journal"]["events"][0]["source"], "t101");
        assert_eq!(mapped["journal"]["events"][0]["target"], "t102");
        assert_eq!(mapped["journal"]["events"][0]["edge"], "t101/send>t102/in");
        assert_eq!(mapped["journal"]["events"][0]["edge_revision"], 2);
        assert_eq!(mapped["journal"]["by_edge"]["t101/send>t102/in"], graph["journal"]["by_edge"]["t1/send>t2/in"]);
        assert_eq!(mapped["limits"], json!({"pending_per_node": 17, "run_messages": 23}));
        // Source snapshot stays immutable.
        assert_eq!(graph["nodes"][0]["node"], "t1");
        assert_eq!(graph["edges"][0]["from"], "t1");
    }
}

/// Changes to one remote-views file, shared by all its windows. Only
/// discard them after replacement succeeds. Recent operations must retain
/// their order because the list is capped even between two forgets.
#[derive(Default)]
pub struct PendingViews {
    connections: BTreeMap<String, serde_json::Value>,
    sessions: BTreeMap<String, String>,
    recent: Vec<(String, bool)>,
    warned: std::collections::BTreeSet<&'static str>,
}

impl PendingViews {
    pub fn view(&mut self, key: String, view: serde_json::Value, server: String, workspace: String) {
        let view = Self::merged(self.connections.get(&key), view);
        self.connections.insert(key, view);
        self.sessions.insert(server, workspace);
    }

    fn merged(previous: Option<&serde_json::Value>, mut view: serde_json::Value) -> serde_json::Value {
        if let Some(previous) = previous.filter(|v| v["epoch"] == view["epoch"])
            && let Some(tabs) = previous["tabs"].as_object()
            && let Some(next) = view["tabs"].as_object_mut()
        {
            for (id, tab) in tabs {
                next.entry(id.clone()).or_insert_with(|| tab.clone());
            }
        }
        view
    }

    pub fn recent(&mut self, url: &str, remember: bool) {
        self.recent.push((url.to_owned(), remember));
    }

    pub fn dirty(&self) -> bool {
        !self.connections.is_empty() || !self.recent.is_empty()
    }

    pub fn warn_once(&mut self, cause: &'static str) -> bool {
        self.warned.insert(cause)
    }

    pub fn flush(&mut self, path: &std::path::Path) -> std::io::Result<()> {
        use std::{fs, io::ErrorKind};
        use serde_json::{Value, json};
        if !self.dirty() { return Ok(()); }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut doc = serde_json::from_slice::<Value>(&bytes).ok()
            .filter(|v| v["version"].as_f64() == Some(1.) && v["connections"].is_object())
            .unwrap_or_else(|| json!({"version":1,"connections":{},"sessions":{},"recent_connections":[]}));
        if !doc["sessions"].is_object() { doc["sessions"] = json!({}); }
        for (key, view) in &self.connections {
            doc["connections"][key] = Self::merged(doc["connections"].get(key), view.clone());
        }
        for (server, workspace) in &self.sessions {
            doc["sessions"][server] = json!(workspace);
        }
        if !self.recent.is_empty() {
            let raw: Vec<_> = doc["recent_connections"].as_array().into_iter().flatten()
                .filter_map(|v| v.as_str().map(str::to_owned)).collect();
            let mut recent = crate::server_directory::normalize_recent_connections(&raw);
            for (url, remember) in &self.recent {
                recent = crate::server_directory::update_recent_connections(&recent, url, *remember);
            }
            doc["recent_connections"] = json!(recent);
        }
        if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, doc.to_string())?;
        fs::rename(tmp, path)?;
        *self = Self::default();
        Ok(())
    }
}

#[test]
fn failed_views_retry_unchanged_and_merge_ordered_recents_across_windows() {
    use serde_json::json;
    use std::fs;
    let dir = std::env::temp_dir().join(format!("gft-views-{}", std::process::id()));
    let path = dir.join("remote-views.json");
    fs::create_dir_all(&path).unwrap();
    let mut pending = PendingViews::default();
    pending.view("a".into(), json!({"epoch":"e","tabs":{"1":1}}), "server".into(), "session".into());
    assert!(pending.flush(&path).is_err());
    assert!(pending.warn_once("full"));
    pending.recent("a", true);
    pending.recent("b", true);
    pending.recent("a", false);
    assert!(pending.flush(&path).is_err());
    assert!(!pending.warn_once("full"));
    assert!(pending.warn_once("quota"));
    fs::remove_dir(&path).unwrap();
    fs::write(&path, json!({"version":1,"connections":{"a":{"epoch":"e","tabs":{"2":2}}},"recent_connections":["a","c"]}).to_string()).unwrap();
    pending.flush(&path).unwrap();
    assert!(!pending.dirty());
    assert!(pending.warn_once("full"));
    let doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(doc["connections"]["a"]["tabs"], json!({"1":1,"2":2}));
    assert_eq!(doc["sessions"]["server"], "session");
    assert_eq!(doc["recent_connections"], json!(["b","c"]));
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
