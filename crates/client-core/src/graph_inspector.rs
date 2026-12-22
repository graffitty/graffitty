//! Delivery inspection is metadata-only and never takes or acknowledges work.
use crate::localization::text;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Godot's GraphQueueInspector model: Pending and History tabs of one
/// wire's deliveries, checked rows for deletion, expanded timelines, and
/// the selected-run and new-run budgets.
#[derive(Default)]
pub struct Inspector {
    pub open: bool,
    pub edge: String,
    created_revision: Option<u64>,
    /// The Pending tab, else History.
    pub showing_pending: bool,
    choose_initial_tab: bool,
    pub selected: String,
    pub checked: BTreeSet<String>,
    pub expanded: BTreeSet<String>,
    pub new_runs: bool,
    pub limit: String,
    dirty: bool,
    budget_run: String,
    pub stop: crate::graph_stop::Editor,
}

#[derive(Clone, PartialEq, Serialize)]
pub struct Row {
    pub id: String,
    pub status: String,
    /// Failed, unconfirmed or a failed cancellation: drawn in the danger color.
    pub danger: bool,
    /// Queued (Pending tab) or last updated (History tab), `HH:MM:SS`.
    pub time: String,
    pub time_full: String,
    pub checked: bool,
    pub expanded: bool,
    /// Timeline, kind, run and event lines of an expanded row.
    pub details: Vec<String>,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub open: bool,
    pub edge: String,
    pub connected: bool,
    pub summary: String,
    pub showing_pending: bool,
    pub pending_tab: String,
    pub history_tab: String,
    pub selected: String,
    pub rows: Vec<Row>,
    pub empty: String,
    pub bulk: String,
    pub bulk_enabled: bool,
    pub run: String,
    pub new_runs: bool,
    pub limit: String,
    pub usage: String,
    pub usage_tooltip: String,
    pub scope_tooltip: String,
    pub count: u64,
    pub available: bool,
    pub can_apply: bool,
    pub can_reset: bool,
    pub budget_note: String,
    pub stop: crate::graph_stop::Snapshot,
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

pub fn limit(text: &str) -> Option<u64> {
    text.trim().strip_prefix('+').unwrap_or(text.trim()).parse::<u64>().ok()
        .filter(|n| *n > 0 && *n <= i64::MAX as u64)
}

fn clock(value: &Value, full: bool) -> String {
    value.as_f64().filter(|v| v.is_finite() && *v >= 0. && *v < 253402300800.)
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds as i64, 0))
        .map(|time| time.format(if full {"%Y-%m-%d %H:%M:%S UTC"} else {"%H:%M:%S UTC"}).to_string())
        .unwrap_or_else(|| "—".into())
}

fn status(language: &str, source: &str) -> String {
    for prefix in ["failed: ", "cancel failed: ", "cancellation pending: ", "cancelled: ", "waiting: "] {
        if let Some(reason) = source.strip_prefix(prefix) {
            return text(language, &format!("{prefix}%s")).replace("%s", &text(language, reason));
        }
    }
    text(language, source).into_owned()
}

fn history_start(edge: &Value) -> u64 {
    edge["created_revision"].as_u64().unwrap_or(u64::MAX)
}

fn includes_row(row: &Value, start: Option<u64>) -> bool {
    start.is_none_or(|start| row["edge_revision"].as_u64().is_some_and(|revision| revision >= start))
}

fn wire_counts(graph: &Value, key: &str, start: Option<u64>) -> Option<(u64, u64)> {
    let counts = &graph["journal"]["by_edge"][key];
    if let Some(start) = start {
        let revisions = counts["by_revision"].as_object()?;
        let mut pending: u64 = 0;
        let mut total: u64 = 0;
        for (revision, count) in revisions {
            if revision.parse::<u64>().ok().is_some_and(|revision| revision >= start) {
                pending = pending.saturating_add(count["pending"].as_u64()?);
                total = total.saturating_add(count["total"].as_u64()?);
            }
        }
        Some((pending, total))
    } else {
        Some((counts["pending"].as_u64()?, counts["total"].as_u64()?))
    }
}

/// Messages still waiting on the wire `key` since it was last connected:
/// pausing it cancels them, so Godot asks first when there are any.
pub fn pending_messages(graph: &Value, key: &str) -> u64 {
    let Some(edge) = graph["edges"].as_array().into_iter().flatten().find(|edge| {
        format!("{}/{}>{}/{}", string(edge, "from"), string(edge, "from_port"), string(edge, "to"), string(edge, "to_port")) == key
    }) else {
        return 0;
    };
    let revision = Some(history_start(edge));
    wire_counts(graph, key, revision).map_or_else(
        || graph["journal"]["events"].as_array().into_iter().flatten()
            .filter(|row| row["edge"] == key && row["pending"] == true && includes_row(row, revision))
            .count() as u64,
        |(pending, _)| pending,
    )
}

/// Reference graph hover text: connection and delivery metadata only. Reading
/// a tooltip must never take queued work or expand transcript/message payloads.
pub fn edge_hint(graph:&Value,key:&str,language:&str)->String {
    let Some(edge)=graph["edges"].as_array().into_iter().flatten().find(|edge|
        format!("{}/{}>{}/{}",string(edge,"from"),string(edge,"from_port"),string(edge,"to"),string(edge,"to_port"))==key) else {return String::new();};
    let tr=|source:&str|text(language,source).into_owned();
    // AgentGraphOverlay._endpoint_description: the node's title (else its
    // manifest name, else "pane tN"), then its port's name; a built-in
    // agent's port names are translated.
    let endpoint=|output:bool| {
        let id=string(edge,if output {"from"} else {"to"});
        let node=graph["nodes"].as_array().into_iter().flatten().find(|node|node["node"]==id);
        let port=string(edge,if output {"from_port"} else {"to_port"});
        let pane=if graffitty_protocol::pane_id::parse(id).is_some() {format!("pane {id}")} else {id.to_owned()};
        let title=node.and_then(|node|node["title"].as_str().filter(|title|!title.is_empty())
            .or_else(||node["manifest"]["name"].as_str())).map_or(pane,str::to_owned);
        let manifest=node.is_some_and(|node|node.get("manifest").is_some_and(|m|!m.is_null()));
        let ports:Vec<Value>=match node {
            Some(node) if manifest => node["manifest"][if output {"outputs"} else {"inputs"}].as_array().cloned().unwrap_or_default(),
            Some(node) => graffitty_protocol::graph::builtin_ports(node["provider"].as_str().unwrap_or_default(),output)
                .into_iter().filter_map(|port|serde_json::to_value(port).ok()).collect(),
            None => vec![],
        };
        match ports.iter().find(|entry|entry["id"]==port) {
            Some(entry) => {
                let name=entry["name"].as_str().unwrap_or_default();
                let name=if manifest {name.to_owned()} else {tr(name)};
                format!("{title} · {}",if name.is_empty() {port} else {&name})
            }
            None if port.is_empty() => title,
            None => format!("{title} · {port}"),
        }
    };
    let revision = Some(history_start(edge));
    let counts = wire_counts(graph, key, revision);
    let (pending,total)=counts.unwrap_or_else(||(0,graph["journal"]["events"].as_array().into_iter().flatten().filter(|row|row["edge"]==key && includes_row(row,revision)).count() as u64));
    let mut lines=vec![endpoint(true),format!("→ {}",endpoint(false)),
        tr("%d pending · %d recorded deliveries").replacen("%d",&pending.to_string(),1).replacen("%d",&total.to_string(),1),
        tr("Click this wire for delivery history · Double-click to add a reroute.")];
    if edge["muted"]==true {lines.push(tr("Paused"));}
    if let Some(stop)=edge["stop_at"].as_f64().filter(|at|*at>0.) {
        if stop<=crate::graph_stop::now() {lines.push(tr("Stopped: stop time reached"));}
        else if let Some(date)=chrono::DateTime::from_timestamp(stop as i64,0) {
            lines.push(tr("Stops at %s (local time)").replace("%s",&date.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()));
        }
    }
    for (field,label) in [("contains","Contains: %s"),("outcome","Outcome: %s")] {
        let value=string(edge,field);
        if !value.is_empty() {lines.push(tr(label).replace("%s",&if field=="outcome" {tr(value)}else{value.to_owned()}));}
    }
    if let Some(receipt)=graph["receipts"].as_array().into_iter().flatten().rev().find(|row|row["edge"]==key && includes_row(row,revision)) {
        lines.push(tr("Last delivery: %s").replace("%s",&status(language,string(receipt,"status"))));
        let message=string(receipt,"message");
        if !message.is_empty() {lines.push(message.into());}
    }
    lines.join("\n")
}

/// Godot's danger rows.
fn danger(status: &str) -> bool {
    status.starts_with("failed") || status.contains("unconfirmed") || status.starts_with("cancel failed")
}

fn is_empty_json(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

fn push_json(lines: &mut Vec<String>, label: Option<String>, value: &Value) {
    let compact = serde_json::to_string(value).unwrap_or_default();
    let inline = !matches!(value, Value::Array(_) | Value::Object(_)) || compact.len() <= 80;
    if let Some(label) = label {
        if inline {
            lines.push(format!("{label} · {compact}"));
            return;
        }
        lines.push(label);
    }
    let formatted = if inline {
        compact
    } else {
        serde_json::to_string_pretty(value).unwrap_or(compact)
    };
    lines.extend(formatted.split('\n').map(str::to_owned));
}

/// Format an on-demand `graph.queue.message` reply (or its loading/unavailable
/// state) into localized detail lines for an expanded inspector row.
pub fn message_details(message: Option<&Value>, loading: bool, language: &str) -> Vec<String> {
    let tr = |source: &str| text(language, source).into_owned();
    if loading {
        return vec![tr("Loading…")];
    }
    let Some(value) = message.filter(|value| value.is_object()) else {
        return vec![tr("Message unavailable")];
    };
    let mut lines = Vec::new();
    let raw_text = string(value, "text");
    let body = raw_text.replace("\r\n", "\n");
    if !body.is_empty() {
        if !body.contains('\n') {
            lines.push(format!("{} · {body}", tr("Message")));
        } else {
            lines.push(tr("Message"));
            lines.extend(body.split('\n').map(str::to_owned));
        }
    }
    let payload = value
        .get("payload")
        .filter(|v| !is_empty_json(v) && !(!raw_text.is_empty() && v.as_str() == Some(raw_text)));
    let content = value
        .get("content")
        .filter(|v| !is_empty_json(v) && Some(*v) != payload);
    if let Some(payload) = payload {
        push_json(&mut lines, Some(tr("Payload")), payload);
    }
    if let Some(content) = content {
        push_json(&mut lines, payload.is_none().then(|| tr("Payload")), content);
    }
    if lines.is_empty() && value["truncated"] != true {
        return vec![tr("Message unavailable")];
    }
    // A body trimmed to nothing (for example, nesting past the depth limit) still says why.
    if value["truncated"] == true {
        lines.push(tr("Message truncated"));
    }
    lines
}

impl Inspector {
    pub fn inspect(&mut self, edge: String) {
        *self = Self {open: true, edge, choose_initial_tab: true, ..Default::default()};
    }

    fn revision(&self, graph: &Value) -> Option<u64> {
        self.connection(graph).map(history_start).or(self.created_revision)
    }

    fn wire_events<'a>(&self, graph: &'a Value) -> impl Iterator<Item = &'a Value> {
        let revision = self.revision(graph);
        graph["journal"]["events"].as_array().into_iter().flatten()
            .filter(move |row| row["edge"] == self.edge && includes_row(row, revision))
    }

    /// This wire's deliveries since it was connected, newest first (the
    /// shared journal's `scoped_snapshot` order).
    fn events<'a>(&self, graph: &'a Value) -> Vec<&'a Value> {
        let mut rows: Vec<_> = self.wire_events(graph).collect();
        rows.sort_by(|a, b| b["queued_at"].as_f64().unwrap_or(0.).total_cmp(&a["queued_at"].as_f64().unwrap_or(0.)));
        rows
    }

    /// Bound cached message bodies to deliveries still in this wire's journal.
    pub fn event_ids<'a>(&self, graph: &'a Value) -> BTreeSet<&'a str> {
        self.wire_events(graph).map(|row| string(row, "event_id")).collect()
    }

    fn rows<'a>(&self, graph: &'a Value) -> Vec<&'a Value> {
        self.events(graph).into_iter().filter(|row| (row["pending"] == true) == self.showing_pending).collect()
    }

    /// Pending and finished counts, including deliveries the journal omits.
    fn counts(&self, graph: &Value) -> (u64, u64) {
        let events = self.events(graph);
        let (pending, total) = wire_counts(graph, &self.edge, self.revision(graph)).unwrap_or_else(|| {
            (events.iter().filter(|row| row["pending"] == true).count() as u64, events.len() as u64)
        });
        let total = total.max(events.len() as u64);
        (pending, total.saturating_sub(pending))
    }

    fn tab_count(&self, graph: &Value) -> u64 {
        let (pending, finished) = self.counts(graph);
        if self.showing_pending {pending} else {finished}
    }

    fn selected_run<'a>(&self, graph: &'a Value) -> &'a str {
        self.rows(graph).iter().find(|row| row["event_id"] == self.selected)
            .map_or("", |row| string(row, "run_id"))
    }

    pub fn connection<'a>(&self, graph: &'a Value) -> Option<&'a Value> {
        graph["edges"].as_array().into_iter().flatten().find(|edge|
            format!("{}/{}>{}/{}",string(edge,"from"),string(edge,"from_port"),string(edge,"to"),string(edge,"to_port")) == self.edge)
    }

    pub fn refresh(&mut self, graph: &Value) {
        if !self.open {return;}
        let connection=self.connection(graph);
        if let Some(edge) = connection { self.created_revision = Some(history_start(edge)); }
        self.stop.refresh(connection);
        if self.choose_initial_tab {
            let (pending, _) = self.counts(graph);
            self.showing_pending = pending > 0 || self.events(graph).is_empty();
            self.choose_initial_tab = false;
        }
        let rows = self.rows(graph);
        let ids: BTreeSet<&str> = rows.iter().map(|row| string(row, "event_id")).collect();
        self.checked.retain(|id| ids.contains(id.as_str()));
        self.expanded.retain(|id| ids.contains(id.as_str()));
        if !rows.iter().any(|row| row["event_id"] == self.selected) {
            self.selected = rows.first().map_or("", |row| string(row, "event_id")).into();
        }
        let run = if self.new_runs {""} else {self.selected_run(graph)};
        let available = run.is_empty() || graph["runs"][run]["available"] == true;
        if !self.dirty || self.budget_run != run || !available {
            self.limit = if run.is_empty() {&graph["limits"]["run_messages"]} else {&graph["runs"][run]["limit"]}
                .as_u64().unwrap_or(0).to_string();
            self.dirty = false;
        }
        self.budget_run = run.into();
    }

    /// Returns an optional owner RPC, keeping all validation and scope rules
    /// identical in both UI toolkits. Owner errors leave the user's draft intact.
    pub fn command(&mut self, graph: &Value, command: &str, value: &str) -> Result<Option<(&'static str, Value)>> {
        self.refresh(graph);
        if command.starts_with("stop-") {
            let connection=self.connection(graph);
            return Ok(self.stop.command(connection,command,value,crate::graph_stop::now()).map(|request|("graph.connect",request)));
        }
        let run = self.selected_run(graph).to_owned();
        match command {
            "close" => self.open = false,
            "tab" => {self.showing_pending = value == "pending"; self.checked.clear();}
            "select" => {
                ensure!(self.rows(graph).iter().any(|row| row["event_id"] == value), "Delivery is no longer available");
                self.selected = value.into();
            }
            "check" => if !self.checked.remove(value) {self.checked.insert(value.into());},
            "expand" => if !self.expanded.remove(value) {
                self.expanded.insert(value.into());
                self.selected = value.into();
            },
            "scope" => {self.new_runs = value == "new"; self.dirty = false;}
            "limit" => {
                // The first delivery must not silently retarget an in-flight
                // edit of the default to the newly selected run.
                if run.is_empty() {self.new_runs = true;}
                self.limit = value.into(); self.dirty = true;
            }
            "apply" => {
                let limit = limit(&self.limit).context("Enter a positive whole-number limit.")?;
                return Ok(Some(if self.new_runs || run.is_empty() {
                    ("graph.run.default", json!({"limit":limit}))
                } else {("graph.run.limit", json!({"run_id":run,"limit":limit}))}));
            }
            "reset" => {
                ensure!(!self.new_runs && !run.is_empty(), "Select a run first");
                return Ok(Some(("graph.run.reset", json!({"run_id":run}))));
            }
            _ => bail!("Unknown queue inspector command"),
        }
        self.refresh(graph);
        Ok(None)
    }

    pub fn applied(&mut self, graph: &Value) {self.dirty = false; self.refresh(graph);}

    fn delete_token<'a>(&self, graph: &'a Value) -> Option<&'a str> {
        let revision = self.connection(graph)?["created_revision"].as_u64()?;
        let scope = &graph["journal"]["by_edge"][&self.edge]["delete_scope"];
        if scope["created_revision"].as_u64()? != revision {
            return None;
        }
        let key = if self.showing_pending { "pending_token" } else { "history_token" };
        scope[key].as_str().filter(|token| !token.is_empty())
    }

    /// Godot's `_prepare_delete`: the listed events of the open tab, or all
    /// of it when `ids` is empty. Returns the source pane and its
    /// `graph.queue.delete` parameters, or nothing once the wire is gone.
    pub fn delete_request(&self, graph: &Value, ids: &[String]) -> Option<(String, Value)> {
        let edge = self.connection(graph)?;
        let mut params = json!({"from":edge["from"],"to":edge["to"],"from_port":string(edge,"from_port"),
            "to_port":string(edge,"to_port"),"created_revision":history_start(edge),"pending":self.showing_pending});
        if ids.is_empty() {
            params["all_count"] = json!(self.tab_count(graph));
            params["all_token"] = json!(self.delete_token(graph)?);
        } else {
            params["event_ids"] = json!(ids);
        }
        Some((string(edge, "from").to_owned(), params))
    }

    /// Build a read-only `graph.queue.message` request for one expanded row on
    /// the inspected connection. Returns the source owner (same type as
    /// `delete_request`) and exact edge/revision/`event_id` parameters, or
    /// `None` if the wire, revision or event does not match.
    pub fn message_request(&self, graph: &Value, id: &str) -> Option<(String, Value)> {
        if id.is_empty() {
            return None;
        }
        let edge = self.connection(graph)?;
        let owner = string(edge, "from");
        if owner.is_empty() {
            return None;
        }
        let revision = edge["created_revision"].as_u64()?;
        if self.created_revision.is_some_and(|saved| saved != revision) {
            return None;
        }
        let exists = graph["journal"]["events"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|row| {
                string(row, "event_id") == id
                    && row["edge"] == self.edge
                    && includes_row(row, Some(revision))
            });
        if !exists {
            return None;
        }
        Some((
            owner.to_owned(),
            json!({
                "from": edge["from"],
                "from_port": string(edge, "from_port"),
                "to": edge["to"],
                "to_port": string(edge, "to_port"),
                "created_revision": revision,
                "event_id": id,
            }),
        ))
    }

    /// The question Godot asks before deleting the checked rows, or the
    /// whole tab when none are checked.
    pub fn delete_question(&self, graph: &Value, language: &str) -> String {
        let count = if self.checked.is_empty() {self.tab_count(graph)} else {self.checked.len() as u64};
        let source = if self.showing_pending {"Delete %d pending messages?"} else {"Delete %d history entries?"};
        text(language, source).replacen("%d", &count.to_string(), 1)
    }

    pub fn snapshot(&self, graph: &Value, language: &str) -> Snapshot {
        let tr = |source: &str| text(language, source).into_owned();
        let rows = self.rows(graph);
        let selected = rows.iter().find(|row| row["event_id"] == self.selected);
        let run = selected.map_or("", |row| string(row, "run_id"));
        let defaults = self.new_runs || run.is_empty();
        let usage = &graph["runs"][run];
        let available = if defaults {graph["limits"]["run_messages"].as_u64().is_some()} else {usage["available"] == true};
        let count = if defaults {0} else {usage["count"].as_u64().unwrap_or(0)};
        let stored = if defaults {&graph["limits"]["run_messages"]} else {&usage["limit"]}.as_u64().unwrap_or(0);
        let connected = self.connection(graph).is_some();
        let (pending, finished) = self.counts(graph);
        let visible = self.events(graph).len() as u64;
        let omitted = (pending + finished).saturating_sub(visible);
        // Godot's `_update_summary`.
        let (from, to) = self.edge.split_once('>').unwrap_or((&self.edge, ""));
        let target = |socket: &str| {
            let (node, port) = socket.split_once('/').unwrap_or((socket, ""));
            let node = if graffitty_protocol::pane_id::parse(node).is_some() {format!("pane {node}")} else {node.to_owned()};
            (node, port.to_owned())
        };
        let ((from_node, from_port), (to_node, to_port)) = (target(from), target(to));
        let mut summary = format!("{from_node} / {from_port} → {to_node} / {to_port}");
        if !connected {summary += &tr(" · connection removed");}
        if omitted > 0 {summary += &tr(" · %d omitted").replace("%d", &omitted.to_string());}
        let tab_count = if self.showing_pending {pending} else {finished};
        let budget_note = if !available {
            tr("This run is no longer available. Choose New runs to set the default.")
        } else if limit(&self.limit).is_none() {tr("Enter a positive whole-number limit.")}
        else {String::new()};
        Snapshot {
            open:self.open,edge:self.edge.clone(),connected,summary,showing_pending:self.showing_pending,
            pending_tab:tr("Pending (%d)").replacen("%d",&pending.to_string(),1),
            history_tab:tr("History (%d)").replacen("%d",&finished.to_string(),1),
            selected:self.selected.clone(),
            rows:rows.iter().map(|row| {
                let id=string(row,"event_id");
                let source=string(row,"status");
                let at=if self.showing_pending {&row["queued_at"]} else {&row["updated_at"]};
                let expanded=self.expanded.contains(id);
                let mut details=Vec::new();
                if expanded {
                    for change in row["transitions"].as_array().into_iter().flatten() {
                        details.push(format!("{}   {}",clock(&change["at"],true),status(language,string(change,"status"))));
                    }
                    details.push(string(row,"kind").to_owned());
                    details.push(format!("{} · {}",tr("Run"),string(row,"run_id")));
                    details.push(format!("{} · {}",tr("Event"),id));
                }
                Row {
                    id:id.into(),status:status(language,source),danger:danger(source),
                    time:clock(at,false).trim_end_matches(" UTC").into(),time_full:clock(at,true),
                    checked:self.checked.contains(id),expanded,details,
                }
            }).collect(),
            empty:tr(if self.showing_pending {"No pending messages."} else {"No history."}),
            bulk:if self.checked.is_empty() {tr("Delete all")} else {tr("Delete selected (%d)").replacen("%d",&self.checked.len().to_string(),1)},
            bulk_enabled:tab_count>0 && connected && (!self.checked.is_empty() || self.delete_token(graph).is_some()),
            run:run.into(),new_runs:defaults,limit:self.limit.clone(),
            usage:tr("Messages queued %d/%d").replacen("%d",&count.to_string(),1).replacen("%d",&stored.to_string(),1),
            usage_tooltip:tr(if defaults {"Starting budget for new runs across all connections."} else {"Total accepted messages across every connection in the selected run."}),
            scope_tooltip:if run.is_empty() {tr("Set the default before the first message is queued.")}
                else {tr("New runs sets the default across all connections. Selected run: %s").replace("%s",run)},
            count,available,
            can_apply:available && limit(&self.limit).is_some(),can_reset:available && !defaults && count>0,budget_note,
            stop:self.stop.snapshot(self.connection(graph),language,crate::graph_stop::now()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pausing_counts_only_messages_from_the_current_connection() {
        let key = "a/out>b/in";
        let graph = serde_json::json!({
            "edges": [{"from": "a", "from_port": "out", "to": "b", "to_port": "in", "created_revision": 5}],
            "journal": {"by_edge": {key: {"pending": 9, "total": 12, "by_revision": {
                "4": {"pending": 6, "total": 6},
                "5": {"pending": 2, "total": 3},
                "7": {"pending": 1, "total": 3},
            }}}},
        });
        assert_eq!(super::pending_messages(&graph, key), 3);
        assert_eq!(super::pending_messages(&graph, "a/out>c/in"), 0);
    }

    use super::*;
    #[test]
    fn hover_uses_authoritative_metadata_without_expanding_queued_content() {
        let mut graph=json!({"nodes":[{"node":"t1","title":"Source","manifest":{"outputs":[{"id":"out","name":"Answer"}]}},
            {"node":"t2","manifest":{"name":"Reviewer","inputs":[{"id":"in","name":"Prompt"}]}}],
            "edges":[{"from":"t1","from_port":"out","to":"t2","to_port":"in","revision":5,"created_revision":3,"muted":true,"stop_at":1,"contains":"APPROVED"}],
            "journal":{"by_edge":{"t1/out>t2/in":{"pending":3,"total":9,"by_revision":{"1":{"pending":1,"total":2},"3":{"pending":1,"total":3},"5":{"pending":1,"total":4}}}},"events":[{"edge":"t1/out>t2/in","text":"PRIVATE_MESSAGE"}]},
            "queues":{"t2":[{"text":"PRIVATE_MESSAGE"}]},"receipts":[{"edge":"t1/out>t2/in","edge_revision":3,"status":"submitted","message":"Native transport accepted"},{"edge":"t1/out>t2/in","edge_revision":1,"status":"old receipt"}]});
        let before=graph.clone();let hint=edge_hint(&graph,"t1/out>t2/in","en-US");
        for expected in ["Source · Answer","→ Reviewer · Prompt","2 pending · 7 recorded deliveries","Paused","Stopped: stop time reached","Contains: APPROVED","Last delivery: submitted","Native transport accepted"] {
            assert!(hint.contains(expected),"Missing {expected}: {hint}");
        }
        assert!(!hint.contains("PRIVATE_MESSAGE"));assert_eq!(graph,before);
        assert!(edge_hint(&graph,"t1/out>t2/in","ko").contains("대기"));
        graph["receipts"][0]["status"] = json!("cancellation pending: Provider %s detail");
        assert!(edge_hint(&graph, "t1/out>t2/in", "ko").contains("취소 대기 중: Provider %s detail"));
        graph["edges"]=json!([]);assert!(edge_hint(&graph,"t1/out>t2/in","en-US").is_empty());
    }

    /// AgentGraphOverlay._endpoint_description: a built-in agent's ports are
    /// named and translated; an unknown pane reads "pane tN".
    #[test]
    fn hover_names_built_in_ports_and_bare_panes() {
        let graph=json!({"nodes":[{"node":"t3","provider":"claude"}],
            "edges":[{"from":"t3","from_port":"turn_completed","to":"t4","to_port":"in"}]});
        let hint=edge_hint(&graph,"t3/turn_completed>t4/in","en-US");
        assert!(hint.starts_with("pane t3 · Turn completed\n→ pane t4 · in"),"{hint}");
        let korean=edge_hint(&graph,"t3/turn_completed>t4/in","ko");
        assert!(!korean.contains("Turn completed"),"{korean}");
    }
    fn graph() -> Value {json!({"limits":{"run_messages":100},"runs":{"r":{"count":3,"limit":10,"available":true}},
        "journal":{"events":[{"event_id":"a","edge":"wire","run_id":"r","pending":true,"queued_at":0,"status":"queued in Graffitty"},
                             {"event_id":"b","edge":"other","run_id":"s","pending":true}]}})}
    #[test]
    fn unconfirmed_cancel_is_a_localized_terminal_warning_with_retry_history() {
        let mut graph = graph();
        let event = &mut graph["journal"]["events"][0];
        event["pending"] = json!(false);
        event["status"] = json!("cancellation unconfirmed: original Codex process ended");
        event["transitions"] = json!([{"at":1.0,"status":"cancellation pending: unconfirmed queue response"}]);
        let mut inspector = Inspector::default();
        inspector.inspect("wire".into());
        inspector.refresh(&graph);
        let snapshot = inspector.snapshot(&graph, "ko");
        assert!(!snapshot.showing_pending, "a wire with only finished deliveries opens on History");
        assert_eq!(snapshot.rows[0].status, "취소 확인 불가: 원래 Codex 프로세스가 종료됨");
        assert!(snapshot.rows[0].danger && snapshot.rows[0].details.is_empty());
        inspector.command(&graph, "expand", "a").unwrap();
        let details = inspector.snapshot(&graph, "ko").rows[0].details.clone();
        assert!(details[0].ends_with("   취소 대기 중: 대기열 응답이 확인되지 않음"), "{details:?}");
        assert_eq!(details[1..], ["", "실행 · r", "이벤트 · a"]);
        graph["journal"]["events"][0]["status"] = json!("delivery unconfirmed: original Codex process ended");
        assert_eq!(inspector.snapshot(&graph, "ko").rows[0].status, "전달 확인 불가: 원래 Codex 프로세스가 종료됨");
    }
    #[test]
    fn empty_wire_budget_reset_expiry_and_disconnect_follow_owner_updates() {
        let key = "t1/out>t2/in";
        let mut graph = json!({
            "edges":[{"from":"t1","from_port":"out","to":"t2","to_port":"in","created_revision":1}],
            "limits":{"run_messages":100},"runs":{},"journal":{"events":[]}
        });
        let mut model = Inspector::default();
        model.inspect(key.into());
        model.refresh(&graph);
        let empty = model.snapshot(&graph, "en-US");
        assert!(empty.connected && empty.new_runs && empty.available && empty.rows.is_empty());
        assert!(empty.budget_note.is_empty() && !empty.can_reset);
        assert_eq!(empty.stop.mode, "never");
        model.command(&graph, "limit", "50").unwrap();
        assert_eq!(model.command(&graph, "apply", "").unwrap(), Some(("graph.run.default", json!({"limit":50}))));
        graph["limits"]["run_messages"] = json!(50);
        model.applied(&graph);
        assert_eq!(model.snapshot(&graph, "en-US").usage, "Messages queued 0/50");

        graph["journal"]["events"] = Value::Array((1..=3).map(|i| json!({
            "event_id":format!("e{i}"),"run_id":"r","edge":key,"edge_revision":1,
            "pending":true,"queued_at":i,"status":"queued in Graffitty"
        })).collect());
        graph["runs"]["r"] = json!({"available":true,"count":3,"limit":50});
        model.command(&graph, "scope", "selected").unwrap();
        assert_eq!(model.snapshot(&graph, "en-US").usage, "Messages queued 3/50");
        model.command(&graph, "limit", "25").unwrap();
        assert_eq!(model.command(&graph, "apply", "").unwrap(),
            Some(("graph.run.limit", json!({"run_id":"r","limit":25}))));
        graph["runs"]["r"]["limit"] = json!(25);
        model.applied(&graph);
        let before = model.snapshot(&graph, "en-US");
        assert_eq!(before.usage, "Messages queued 3/25");
        assert!(before.can_reset && before.rows.len() == 3);
        assert_eq!(model.command(&graph, "reset", "").unwrap(), Some(("graph.run.reset", json!({"run_id":"r"}))));
        graph["runs"]["r"]["count"] = json!(0);
        model.applied(&graph);
        let reset = model.snapshot(&graph, "en-US");
        assert_eq!(reset.usage, "Messages queued 0/25");
        assert!(!reset.can_reset && reset.rows == before.rows);

        graph["edges"][0]["stop_at"] = json!(100.);
        graph["journal"]["events"] = json!([]);
        model.refresh(&graph);
        assert_eq!(model.snapshot(&graph, "en-US").stop.status,
            "Stop time reached. Clear it or choose a later time.");
        model.command(&graph, "stop-mode", "never").unwrap();
        let (method, edge) = model.command(&graph, "stop-apply", "").unwrap().unwrap();
        assert_eq!(method, "graph.connect");
        assert_eq!(edge["stop_at"], 0.);
        graph["edges"][0] = edge;
        model.stop.applied(model.connection(&graph));
        assert!(model.snapshot(&graph, "en-US").stop.status.is_empty());
        graph["edges"] = json!([]);
        model.refresh(&graph);
        let removed = model.snapshot(&graph, "en-US");
        assert!(!removed.connected && !removed.stop.available && !removed.bulk_enabled);
    }

    #[test]
    fn reconnect_replaces_an_open_inspectors_rows_and_receipt_without_erasing_the_journal() {
        let key = "t1/out>t2/in";
        let mut graph = json!({
            "edges":[{"from":"t1","from_port":"out","to":"t2","to_port":"in","created_revision":1}],
            "receipts":[{"edge":key,"edge_revision":1,"message":"old delivery"}],
            "journal":{"events":[{"edge":key,"edge_revision":1,"event_id":"old","pending":true}],
                       "by_edge":{key:{"pending":1,"total":1,"by_revision":{"1":{"pending":1,"total":1}}}}}
        });
        let mut model = Inspector::default();
        model.inspect(key.into());
        model.command(&graph, "check", "old").unwrap();
        model.command(&graph, "expand", "old").unwrap();
        graph["edges"][0]["muted"] = json!(true);
        model.refresh(&graph);
        assert!(model.checked.contains("old") && model.expanded.contains("old"));
        assert!(edge_hint(&graph, key, "en-US").contains("old delivery"));
        graph["edges"][0]["created_revision"] = json!(2);
        model.refresh(&graph);
        let empty = model.snapshot(&graph, "en-US");
        assert!(empty.connected && empty.rows.is_empty() && empty.selected.is_empty());
        assert!(model.checked.is_empty() && model.expanded.is_empty());
        let hint = edge_hint(&graph, key, "en-US");
        assert!(hint.contains("0 pending · 0 recorded deliveries") && !hint.contains("old delivery"));

        graph["edges"][0]["muted"] = json!(false);
        graph["journal"]["events"].as_array_mut().unwrap().push(json!({
            "edge":key,"edge_revision":2,"event_id":"current","pending":true
        }));
        let counts = &mut graph["journal"]["by_edge"][key];
        counts["pending"] = json!(2);
        counts["total"] = json!(2);
        counts["by_revision"]["2"] = json!({"pending":1,"total":1});
        model.refresh(&graph);
        let current = model.snapshot(&graph, "en-US");
        assert_eq!(current.rows.len(), 1);
        assert_eq!(current.selected, "current");
        assert_eq!(model.counts(&graph), (1, 0));
        assert_eq!(wire_counts(&graph, key, None), Some((2, 2)));
    }

    #[test]
    fn inspector_without_a_graph_has_no_editable_budget() {
        let mut model = Inspector::default();
        for draft in ["", "12"] {
            model.limit = draft.into();
            let snapshot = model.snapshot(&json!({}), "en-US");
            assert!(!snapshot.available);
            assert!(!snapshot.can_apply);
            assert!(!snapshot.can_reset);
        }
    }

    #[test]
    fn shared_run_usage_refreshes_without_retargeting_a_limit_draft() {
        let mut graph = graph();
        let mut model = Inspector::default();
        model.inspect("wire".into());
        model.command(&graph, "limit", "4").unwrap();
        graph["journal"]["events"][1]["run_id"] = json!("r");
        graph["runs"]["r"]["count"] = json!(4);
        model.refresh(&graph);
        let updated = model.snapshot(&graph, "en-US");
        assert_eq!(updated.rows.len(), 1);
        assert_eq!(updated.usage, "Messages queued 4/10");
        assert_eq!(updated.limit, "4");
        assert_eq!(model.command(&graph, "apply", "").unwrap(),
            Some(("graph.run.limit", json!({"run_id":"r","limit":4}))));
        graph["journal"]["events"].as_array_mut().unwrap().push(json!({
            "event_id":"c","edge":"wire","run_id":"s","pending":true
        }));
        graph["runs"]["s"] = json!({"count":1,"limit":12,"available":true});
        model.command(&graph, "select", "c").unwrap();
        assert_eq!(model.limit, "12");
        assert!(!model.dirty);
        model.command(&graph, "select", "a").unwrap();
        assert_eq!(model.limit, "10");
        model.command(&graph, "scope", "new").unwrap();
        graph["limits"]["run_messages"] = json!(120);
        model.refresh(&graph);
        assert_eq!(model.snapshot(&graph, "en-US").usage, "Messages queued 0/120");
        model.command(&graph, "close", "").unwrap();
        graph["limits"]["run_messages"] = json!(130);
        model.refresh(&graph);
        assert!(!model.open);
        assert_eq!(model.limit, "120");
    }

    #[test]
    fn scopes_preserve_drafts_and_exact_integer_limits() {
        let mut model=Inspector::default();model.inspect("wire".into());let mut graph=graph();
        let entries=graph["journal"]["events"].take();graph["journal"]["events"]=json!([]);
        model.command(&graph,"limit","9223372036854775807").unwrap();
        graph["journal"]["events"]=entries;model.refresh(&graph);
        assert_eq!(model.command(&graph,"apply","").unwrap(),Some(("graph.run.default",json!({"limit":i64::MAX}))));
        model.command(&graph,"scope","selected").unwrap();assert_eq!(model.limit,"10");
        model.command(&graph,"limit","9223372036854775808").unwrap();assert!(model.command(&graph,"apply","").is_err());
        assert!(!model.snapshot(&graph,"en-US").can_apply);
        assert_eq!(model.command(&graph,"reset","").unwrap(),Some(("graph.run.reset",json!({"run_id":"r"}))));
        for invalid in ["0","-1","NaN","1.5","1e3",""] {assert!(limit(invalid).is_none());}
        assert_eq!(limit(" +00012 "),Some(12));
    }
    #[test]
    fn tabs_split_pending_from_history_without_consuming_work() {
        let mut graph=graph();let before=graph.clone();let mut model=Inspector::default();model.inspect("wire".into());model.refresh(&graph);
        let snapshot=model.snapshot(&graph,"en-US");
        assert!(snapshot.showing_pending);assert_eq!(snapshot.rows.len(),1);assert_eq!(model.selected,"a");
        assert_eq!((snapshot.pending_tab.as_str(),snapshot.history_tab.as_str()),("Pending (1)","History (0)"));
        assert_eq!(snapshot.summary,"wire /  →  /  · connection removed");
        model.command(&graph,"tab","history").unwrap();assert_eq!(graph,before);
        let snapshot=model.snapshot(&graph,"en-US");
        assert!(snapshot.rows.is_empty());assert_eq!(snapshot.empty,"No history.");assert!(!snapshot.bulk_enabled);
        graph["runs"]=json!({});model.command(&graph,"tab","pending").unwrap();assert!(!model.snapshot(&graph,"en-US").available);
        graph["journal"]["events"][0]["pending"]=json!(false);model.refresh(&graph);
        assert!(model.snapshot(&graph,"en-US").rows.is_empty());
        assert_eq!(clock(&json!(0),true),"1970-01-01 00:00:00 UTC");
    }
    #[test]
    fn delete_requests_name_the_checked_rows_or_the_whole_tab() {
        let key="t1/send>t2/in";
        let graph=json!({"edges":[{"from":"t1","from_port":"send","to":"t2","to_port":"in","created_revision":4}],
            "journal":{"by_edge":{key:{"pending":2,"total":3,"by_revision":{"4":{"pending":2,"total":3}},
                "delete_scope":{"created_revision":4,"pending_token":"queued","history_token":"finished"}}},"events":[
                {"event_id":"a","edge":key,"edge_revision":4,"pending":true,"queued_at":1,"updated_at":1,"status":"queued in Graffitty"},
                {"event_id":"b","edge":key,"edge_revision":4,"pending":true,"queued_at":2,"updated_at":2,"status":"queued in Graffitty"},
                {"event_id":"c","edge":key,"edge_revision":4,"pending":false,"queued_at":3,"updated_at":3,"status":"delivered"}]}});
        let mut model=Inspector::default();model.inspect(key.into());model.refresh(&graph);
        let snapshot=model.snapshot(&graph,"en-US");
        assert_eq!(snapshot.rows.iter().map(|r|r.id.as_str()).collect::<Vec<_>>(),["b","a"],"newest first");
        assert_eq!(snapshot.summary,"pane t1 / send → pane t2 / in");
        assert_eq!((snapshot.bulk.as_str(),snapshot.bulk_enabled),("Delete all",true));
        assert_eq!(model.delete_question(&graph,"en-US"),"Delete 2 pending messages?");
        assert_eq!(model.delete_request(&graph,&[]),Some(("t1".into(),json!({"from":"t1","to":"t2","from_port":"send","to_port":"in","created_revision":4,"pending":true,"all_count":2,"all_token":"queued"}))));
        let mut stale = graph.clone();
        stale["journal"]["by_edge"][key]["delete_scope"]["created_revision"] = json!(3);
        assert!(model.delete_request(&stale, &[]).is_none());
        assert!(!model.snapshot(&stale, "en-US").bulk_enabled);
        model.command(&graph,"check","a").unwrap();
        assert_eq!(model.snapshot(&graph,"en-US").bulk,"Delete selected (1)");
        assert_eq!(model.delete_question(&graph,"en-US"),"Delete 1 pending messages?");
        let ids:Vec<String>=model.checked.iter().cloned().collect();
        assert_eq!(model.delete_request(&graph,&ids).unwrap().1["event_ids"],json!(["a"]));
        assert!(model.delete_request(&graph,&ids).unwrap().1.get("all_token").is_none());
        model.command(&graph,"tab","history").unwrap();
        assert!(model.checked.is_empty());
        assert_eq!(model.delete_question(&graph,"en-US"),"Delete 1 history entries?");
        assert_eq!(model.delete_request(&graph,&[]).unwrap().1["all_token"], "finished");
        assert_eq!(model.snapshot(&graph,"en-US").rows[0].time,"00:00:03");
        let mut removed=graph.clone();removed["edges"]=json!([]);
        assert!(model.delete_request(&removed,&[]).is_none());
        assert!(model.snapshot(&removed,"en-US").summary.ends_with(" · connection removed"));
    }

    #[test]
    fn message_request_enforces_selected_edge_and_revision() {
        let key = "t1/send>t2/in";
        let other = "t1/send>t3/in";
        let graph = json!({
            "edges": [
                {"from": "t1", "from_port": "send", "to": "t2", "to_port": "in", "created_revision": 4},
                {"from": "t1", "from_port": "send", "to": "t3", "to_port": "in", "created_revision": 4}
            ],
            "journal": {
                "events": [
                    {"event_id": "old", "edge": key, "edge_revision": 3, "pending": false, "queued_at": 1, "updated_at": 1, "status": "delivered"},
                    {"event_id": "a", "edge": key, "edge_revision": 4, "pending": true, "queued_at": 2, "updated_at": 2, "status": "queued in Graffitty", "text": "PRIVATE_BODY"},
                    {"event_id": "c", "edge": key, "edge_revision": 5, "pending": false, "queued_at": 3, "updated_at": 3, "status": "delivered"},
                    {"event_id": "other_evt", "edge": other, "edge_revision": 4, "pending": true, "queued_at": 4, "updated_at": 4, "status": "queued in Graffitty"}
                ]
            }
        });
        let mut model = Inspector::default();
        model.inspect(key.into());
        model.refresh(&graph);

        let expected_a = json!({
            "from": "t1",
            "from_port": "send",
            "to": "t2",
            "to_port": "in",
            "created_revision": 4,
            "event_id": "a",
        });
        let (owner, params) = model.message_request(&graph, "a").unwrap();
        assert_eq!(owner, "t1");
        assert_eq!(params, expected_a);
        assert_eq!(params.as_object().unwrap().len(), 6);
        assert!(params.get("pending").is_none());
        assert!(params.get("event_ids").is_none());
        assert!(params.get("all_count").is_none());

        // Works for history events on the same edge/revision regardless of active tab.
        assert_eq!(
            model.message_request(&graph, "c"),
            Some((
                "t1".into(),
                json!({
                    "from": "t1",
                    "from_port": "send",
                    "to": "t2",
                    "to_port": "in",
                    "created_revision": 4,
                    "event_id": "c",
                })
            ))
        );

        // Rejects empty/unknown IDs, other edges, and older revisions.
        assert!(model.message_request(&graph, "").is_none());
        assert!(model.message_request(&graph, "missing").is_none());
        assert!(model.message_request(&graph, "other_evt").is_none());
        assert!(model.message_request(&graph, "old").is_none());

        // Rejects missing created_revision and disconnected wires.
        let mut missing_rev = graph.clone();
        missing_rev["edges"][0].as_object_mut().unwrap().remove("created_revision");
        assert!(model.message_request(&missing_rev, "a").is_none());
        let mut removed = graph.clone();
        removed["edges"] = json!([]);
        assert!(model.message_request(&removed, "a").is_none());

        // Rejects stale inspector revision when wire reconnects before refresh,
        // then accepts only new-revision events after refresh.
        let mut reconnected = graph.clone();
        reconnected["edges"][0]["created_revision"] = json!(7);
        reconnected["journal"]["events"].as_array_mut().unwrap().push(json!({
            "event_id": "d", "edge": key, "edge_revision": 7, "pending": true, "queued_at": 5, "updated_at": 5, "status": "queued in Graffitty"
        }));
        assert!(model.message_request(&reconnected, "a").is_none());
        assert!(model.message_request(&reconnected, "d").is_none());
        model.refresh(&reconnected);
        assert!(model.message_request(&reconnected, "a").is_none());
        assert_eq!(
            model.message_request(&reconnected, "d").unwrap().1["created_revision"],
            json!(7)
        );

        // Snapshot details remain metadata-only and never leak broadcast body text.
        model.inspect(key.into());
        model.refresh(&graph);
        model.command(&graph, "expand", "a").unwrap();
        let details = model.snapshot(&graph, "en-US").rows[0].details.join("\n");
        assert!(!details.contains("PRIVATE_BODY"), "{details}");
    }

    #[test]
    fn message_details_formats_states_and_uses_only_contracted_labels() {
        assert_eq!(message_details(None, true, "en-US"), vec!["Loading…"]);
        assert_eq!(
            message_details(Some(&json!({"text": "ignored while loading"})), true, "en-US"),
            vec!["Loading…"]
        );
        assert_eq!(message_details(None, false, "en-US"), vec!["Message unavailable"]);
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "", "payload": null, "content": [], "truncated": false})),
                false,
                "en-US",
            ),
            vec!["Message unavailable"]
        );
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "Hello", "payload": null, "content": [], "truncated": false})),
                false,
                "en-US",
            ),
            vec!["Message · Hello"]
        );
        // Matching string payload is not duplicated under Payload.
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "Hello", "payload": "Hello", "content": [], "truncated": false})),
                false,
                "en-US",
            ),
            vec!["Message · Hello"]
        );
        // Multiline text splits cleanly and appends truncation notice when truncated.
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "Line 1\r\nLine 2", "payload": {"k": 1}, "content": [], "truncated": true})),
                false,
                "en-US",
            ),
            vec!["Message", "Line 1", "Line 2", "Payload · {\"k\":1}", "Message truncated"]
        );
        // Structured content without payload renders under Payload (no extra label).
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "", "payload": null, "content": [{"text": "hi", "type": "text"}], "truncated": false})),
                false,
                "en-US",
            ),
            vec!["Payload · [{\"text\":\"hi\",\"type\":\"text\"}]"]
        );
        // Falsy/zero JSON scalars are valid payloads, not unavailable.
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "", "payload": false, "content": [], "truncated": false})),
                false,
                "en-US",
            ),
            vec!["Payload · false"]
        );
        // Large payloads pretty-print under the Payload header.
        let large = json!({
            "event_id": "e1",
            "text": "",
            "payload": {"alpha": "012345678901234567890123456789", "beta": "012345678901234567890123456789"},
            "content": [],
            "truncated": false,
        });
        let lines = message_details(Some(&large), false, "en-US");
        assert_eq!(lines[0], "Payload");
        assert!(lines.len() > 3, "{lines:?}");
        // The server trimmed the whole body away: say so instead of "unavailable".
        assert_eq!(
            message_details(
                Some(&json!({"event_id": "e1", "text": "", "payload": null, "content": [], "truncated": true})),
                false,
                "en-US",
            ),
            vec!["Message truncated"]
        );
    }
}
