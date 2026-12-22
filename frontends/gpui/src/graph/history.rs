use super::*;
use graffitty_client_core::graph_inspector::Inspector;

/// GraphQueueInspector's colours over DialogTheme. The standalone window has
/// no inherited text colour, so the frame sets `TEXT` for every child.
mod theme {
    pub(super) const SURFACE: u32 = 0x20242d;
    /// DialogTheme AcceptDialog panel, as `rename::chrome::panel_scaled` draws it.
    pub(super) const FRAME: u32 = 0x242830;
    /// GraphQueueInspector's read-only message and payload TextEdit.
    pub(super) const READONLY: u32 = 0x151820;
    /// DialogTheme Label font_color.
    pub(super) const TEXT: u32 = 0xd8dde6;
    /// DialogTheme Window title_color.
    pub(super) const TITLE: u32 = 0xedf0f5;
    pub(super) const SECONDARY: u32 = 0xaeb7c6;
    pub(super) const OUTLINE: u32 = 0x393f4a;
    /// Pressed tab.
    pub(super) const PRESSED: u32 = 0x414059;
    /// Selected row.
    pub(super) const SELECTED: u32 = 0x303442;
    /// DialogTheme Button: face, hover, text, and disabled face and text.
    pub(super) const BUTTON: u32 = 0x343b46;
    pub(super) const BUTTON_HOVER: u32 = 0x424c5b;
    pub(super) const BUTTON_ACTIVE: u32 = 0x485467;
    pub(super) const BUTTON_TEXT: u32 = 0xeef2f8;
    pub(super) const DISABLED: u32 = 0x292e36;
    pub(super) const DISABLED_TEXT: u32 = 0x838c99;
    /// Flat controls' hover (bulk delete, rows, settings toggle).
    pub(super) const FLAT_HOVER: u32 = 0x30343b;
    /// Godot's destructive red, for icons.
    pub(super) const DANGER: u32 = 0xff625c;
    /// The same red lightened just enough for 4.5:1 text on hovered and
    /// selected rows.
    pub(super) const DANGER_TEXT: u32 = 0xff6f69;
    /// UIAccent's unchecked CheckBox outline.
    pub(super) const CHECK_OUTLINE: u32 = 0x9aa9b9;
}

/// The in-content title only where the host draws none: a desktop window
/// shows "Queue Inspector" in its native title bar instead.
fn shows_heading(windowed: bool) -> bool {
    !windowed
}

/// Keep the server's count and wire revision checks tied to the question on screen.
struct DeleteConfirmation {
    generation: u64,
    question: String,
    owner: String,
    params: Value,
}

#[derive(Default)]
pub(super) struct History {
    inspector: Inspector,
    field: Option<Field>,
    request: Option<(u64, bool)>,
    budget_error: Option<String>,
    error: Option<String>,
    graph: Value,
    pending: Option<(String, std::time::Instant)>,
    /// Pausing a wire with queued messages waits for this confirmation,
    /// as in Godot: the wire, how many messages it would cancel, and the
    /// wire's `created_revision` when asked (`pause_revision`).
    confirm_pause: Option<(graffitty_protocol::graph::Edge, u64, u64)>,
    confirm_delete: Option<DeleteConfirmation>,
    /// The `graph.queue.delete` request in flight.
    delete: Option<u64>,
    /// On-demand `graph.queue.message` state for expanded rows.
    messages: MessageCache,
    /// Connection settings are folded until opened.
    settings_open: bool,
    /// An open Godot OptionButton list: its command, (value, label, enabled)
    /// items, and where it drops down.
    choice: Option<(&'static str, Vec<(&'static str, &'static str, bool)>, Point<Pixels>)>,
    /// Set by `inspect_wire` so `sync_queue_window` raises an existing window.
    raise: std::cell::Cell<bool>,
    /// Last measured window viewport size for responsive modal scaling.
    viewport: Rc<std::cell::Cell<Option<Size<Pixels>>>>,
}

impl History {
    fn has_overlay(&self) -> bool {
        self.choice.is_some() || self.confirm_pause.is_some() || self.confirm_delete.is_some()
    }

    fn deletion_ready(&self) -> bool {
        self.delete.is_none()
    }

    fn finish_delete(&mut self, id: u64) -> bool {
        self.delete.take_if(|ticket| *ticket == id).is_some()
    }

    fn open_confirm_delete(&mut self, generation: u64, language: &str) {
        if !self.deletion_ready() {
            return;
        }
        let ids: Vec<_> = self.inspector.checked.iter().cloned().collect();
        let Some((owner, params)) = self.inspector.delete_request(&self.graph, &ids) else { return };
        self.field = None;
        self.confirm_delete = Some(DeleteConfirmation {
            generation,
            question: self.inspector.delete_question(&self.graph, language),
            owner,
            params,
        });
    }

    fn take_confirmed_delete(&mut self, generation: u64) -> Option<(String, Value)> {
        let request = self.confirm_delete.take()?;
        (request.generation == generation).then_some((request.owner, request.params))
    }

    fn open_confirm_pause(
        &mut self,
        edge: graffitty_protocol::graph::Edge,
        pending: u64,
        pause_revision: u64,
    ) {
        self.field = None;
        self.confirm_pause = Some((edge, pending, pause_revision));
    }

    pub(super) fn delivery_text_visible(&self, key: u64) -> bool {
        if !self.inspector.open || self.inspector.expanded.is_empty() {
            return false;
        }
        let state = self.inspector.snapshot(&self.graph, "en");
        state.rows.iter().any(|row| {
            row.expanded
                && (delivery_key(&row.id) == key
                    || (message_key(&row.id) == key
                        && matches!(self.messages.entry(&row.id), Some(MessageEntry::Loaded(_)))))
        })
    }
}

/// A delivery row's id as a selectable text's key.
fn delivery_key(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// A delivery row's on-demand message body as a distinct selectable text key.
fn message_key(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "message".hash(&mut hasher);
    id.hash(&mut hasher);
    hasher.finish()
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

/// Validate a `graph.queue.message` RPC reply against the requested event id
/// and ensure it carries at least a non-empty text, payload, or content body.
fn parse_message_result(expected_event_id: &str, reply: &Value) -> Option<Value> {
    let result = reply.get("result")?.as_object()?;
    if result.get("event_id").and_then(Value::as_str) != Some(expected_event_id) {
        return None;
    }
    let text = result.get("text").and_then(Value::as_str).unwrap_or("");
    let has_payload = result.get("payload").is_some_and(|v| !is_empty_json(v));
    let has_content = result.get("content").is_some_and(|v| !is_empty_json(v));
    if text.is_empty() && !has_payload && !has_content && result.get("truncated") != Some(&Value::Bool(true)) {
        return None;
    }
    Some(Value::Object(result.clone()))
}

/// On-demand `graph.queue.message` state for expanded rows of the inspected wire.
#[derive(Clone, Debug, PartialEq, Eq)]
enum MessageEntry {
    Loading { ticket: u64 },
    Loaded(Value),
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingMessage {
    edge: String,
    created_revision: u64,
    event_id: String,
}

#[derive(Default)]
struct MessageCache {
    edge: String,
    created_revision: Option<u64>,
    entries: BTreeMap<String, MessageEntry>,
    in_flight: BTreeMap<u64, PendingMessage>,
}

impl MessageCache {
    fn entry(&self, event_id: &str) -> Option<&MessageEntry> {
        self.entries.get(event_id)
    }

    fn has_entry(&self, event_id: &str) -> bool {
        self.entries.contains_key(event_id)
    }

    fn prune_loaded(&mut self, inspector: &Inspector, graph: &Value) {
        if self.entries.is_empty() { return; }
        let ids = inspector.event_ids(graph);
        self.entries.retain(|id, entry| !matches!(entry, MessageEntry::Loaded(_)) || ids.contains(id.as_str()));
    }

    /// Drop everything and return every in-flight ticket to cancel.
    fn cancel_all(&mut self) -> Vec<u64> {
        let tickets: Vec<u64> = self.in_flight.keys().copied().collect();
        self.in_flight.clear();
        self.entries.clear();
        self.edge.clear();
        self.created_revision = None;
        tickets
    }

    /// Align cached and in-flight messages with the inspector's current wire,
    /// revision, and expanded rows. Returns any obsolete tickets to cancel.
    fn sync_scope(
        &mut self,
        edge: &str,
        created_revision: Option<u64>,
        expanded: &std::collections::BTreeSet<String>,
    ) -> Vec<u64> {
        let revision_changed = created_revision.is_some()
            && self.created_revision.is_some()
            && self.created_revision != created_revision;
        if self.edge != edge || revision_changed {
            let tickets = self.cancel_all();
            self.edge = edge.to_owned();
            self.created_revision = created_revision;
            return tickets;
        }
        if self.created_revision.is_none() {
            self.created_revision = created_revision;
        }
        // Collapse cancels pending requests and allows failed reads to retry.
        self.entries.retain(|id, entry| expanded.contains(id) || matches!(entry, MessageEntry::Loaded(_)));
        let mut cancel = Vec::new();
        self.in_flight.retain(|&ticket, pending| {
            let keep = expanded.contains(&pending.event_id)
                && matches!(
                    self.entries.get(&pending.event_id),
                    Some(MessageEntry::Loading { ticket: current }) if *current == ticket
                );
            if !keep {
                cancel.push(ticket);
            }
            keep
        });
        cancel
    }

    /// Track an in-flight `graph.queue.message` request for `event_id`.
    /// Returns a superseded ticket for the same row, if any.
    fn begin_loading(
        &mut self,
        edge: String,
        created_revision: u64,
        event_id: String,
        ticket: u64,
    ) -> Option<u64> {
        let superseded = match self.entries.get(&event_id) {
            Some(MessageEntry::Loading { ticket: old }) if *old != ticket => {
                let old = *old;
                self.in_flight.remove(&old);
                Some(old)
            }
            _ => None,
        };
        self.edge = edge.clone();
        self.created_revision = Some(created_revision);
        self.in_flight.insert(
            ticket,
            PendingMessage {
                edge,
                created_revision,
                event_id: event_id.clone(),
            },
        );
        self.entries.insert(event_id, MessageEntry::Loading { ticket });
        superseded
    }

    fn mark_unavailable(&mut self, event_id: &str) -> Option<u64> {
        let superseded = match self.entries.get(event_id) {
            Some(MessageEntry::Loading { ticket: old }) => {
                let old = *old;
                self.in_flight.remove(&old);
                Some(old)
            }
            _ => None,
        };
        self.entries.insert(event_id.to_owned(), MessageEntry::Unavailable);
        superseded
    }

    /// Consume an async RPC reply if `ticket` belonged to a message fetch.
    /// Ignores stale replies when closed, switched, reconnected, collapsed,
    /// or superseded, while still returning `true` so callers consume them.
    fn finish_reply(
        &mut self,
        ticket: u64,
        open: bool,
        current_edge: &str,
        current_revision: Option<u64>,
        expanded: &std::collections::BTreeSet<String>,
        reply: &Result<Value>,
    ) -> bool {
        let Some(pending) = self.in_flight.remove(&ticket) else {
            return false;
        };
        if !open
            || pending.edge != current_edge
            || current_revision.is_some_and(|rev| rev != pending.created_revision)
            || !expanded.contains(&pending.event_id)
            || !matches!(
                self.entries.get(&pending.event_id),
                Some(MessageEntry::Loading { ticket: current }) if *current == ticket
            )
        {
            return true;
        }
        let entry = match reply {
            Ok(value) => parse_message_result(&pending.event_id, value)
                .map_or(MessageEntry::Unavailable, MessageEntry::Loaded),
            Err(_) => MessageEntry::Unavailable,
        };
        self.entries.insert(pending.event_id, entry);
        true
    }
}

/// What a field takes: printable ASCII, up to 19 characters for the limit
/// and 64 for the stop fields.
fn accepts(command: &str, text: &str) -> bool {
    let max = if command == "limit" { 19 } else { 64 };
    text.is_ascii() && !text.bytes().any(|c| c.is_ascii_control()) && text.len() <= max
}

struct Field {
    command: &'static str,
    edit: crate::address_field::Field,
}

impl Desktop {
    pub(crate) fn history_open(&self) -> bool {
        self.graph.history.inspector.open
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn history_pending(&self) -> bool {
        self.graph.history.request.is_some()
    }

    fn cancel_history_tickets(&mut self, tickets: &[u64]) {
        if tickets.is_empty() {
            return;
        }
        for &ticket in tickets {
            self.connection.client.cancel_request(ticket);
        }
        self.requests.retain(|(ticket, _)| !tickets.contains(ticket));
    }

    pub(crate) fn has_visible_delivery_text(&self, key: u64) -> bool {
        !self.queue_windowed() && self.graph.history.delivery_text_visible(key)
    }

    fn sync_history_messages(&mut self) {
        let tickets = {
            let h = &mut self.graph.history;
            let revision = h
                .inspector
                .connection(&h.graph)
                .and_then(|edge| edge["created_revision"].as_u64());
            h.messages
                .sync_scope(&h.inspector.edge, revision, &h.inspector.expanded)
        };
        self.cancel_history_tickets(&tickets);
        if let Some((crate::selectable::TextView::Delivery(key), _)) = self.messages.menu
            && !self.graph.history.delivery_text_visible(key)
        {
            self.messages.menu = None;
        }
    }

    fn mark_history_message_unavailable(&mut self, event_id: &str) {
        if let Some(ticket) = self.graph.history.messages.mark_unavailable(event_id) {
            self.cancel_history_tickets(&[ticket]);
        }
    }

    pub(crate) fn close_history(&mut self) {
        let mut tickets = self.graph.history.messages.cancel_all();
        if let Some((ticket, _)) = self.graph.history.request { tickets.push(ticket); }
        if let Some(ticket) = self.graph.history.delete { tickets.push(ticket); }
        self.cancel_history_tickets(&tickets);
        self.graph.history = Default::default();
        self.messages
            .clear_menu_for(|view| matches!(view, crate::selectable::TextView::Delivery(_)));
    }

    pub(crate) fn refresh_history(&mut self, graph: &Value) {
        if self.history_open() && graph.is_object() {
            let h = &mut self.graph.history;
            h.inspector.refresh(graph);
            h.messages.prune_loaded(&h.inspector, graph);
            self.graph.history.graph = graph.clone();
            self.sync_history_messages();
        }
    }

    pub(super) fn cancel_history_click(&mut self) {
        self.graph.history.pending = None;
    }

    pub(super) fn schedule_history(&mut self, key: String, cx: &mut Context<Self>) {
        let token = std::time::Instant::now();
        self.graph.history.pending = Some((key.clone(), token));
        cx.spawn(async move |ui, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(500))
                .await;
            let _ = ui.update(cx, |ui, cx| {
                if ui
                        .graph
                        .history
                        .pending
                        .as_ref()
                        .is_none_or(|(_, t)| *t != token)
                {
                    return;
                }
                ui.cancel_history_click();
                ui.inspect_wire(key);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn take_history_raise(&self) -> bool {
        self.graph.history.raise.replace(false)
    }

    pub(super) fn set_history_viewport(&self, size: Size<Pixels>) {
        self.graph.history.viewport.set(Some(size));
    }

    pub(super) fn inspect_wire(&mut self, key: String) {
        let Some(graph) = self.connection.client.graph() else { return };
        if graph.edges.iter().any(|e| e.key() == key) {
            let graph = serde_json::to_value(graph).expect("typed graph snapshot");
            if self.graph.history.inspector.edge != key {
                self.close_history();
            }
            self.graph.history.inspector.inspect(key);
            self.graph.history.raise.set(true);
            self.refresh_history(&graph);
        }
    }

    pub(crate) fn inspected_wire(&self) -> Option<&str> {
        self.history_open().then_some(self.graph.history.inspector.edge.as_str())
    }

    fn history_error_text(&self, error: &anyhow::Error, disconnected: bool) -> String {
        if messages::is_disconnect(error) || self.connection.client.graph().is_none() {
            if disconnected {
                "Graph server disconnected".into()
            } else {
                "Graph server is not connected".into()
            }
        } else {
            error.to_string()
        }
    }

    fn record_history_command_error(&mut self, command: &str, error: &anyhow::Error) {
        let msg = self.history_error_text(error, false);
        if command.starts_with("stop") {
            self.graph.history.inspector.stop.failed(msg);
        } else if matches!(command, "apply" | "reset" | "limit" | "scope") {
            self.graph.history.budget_error = Some(msg);
        } else {
            self.graph.history.error = Some(msg);
        }
    }

    pub(crate) fn history_command(&mut self, command: &str, value: &str) -> Result<()> {
        let rpc = {
            let h = &mut self.graph.history;
            if h.request.is_some() {
                return Ok(());
            }
            h.error = None;
            if matches!(command, "apply" | "reset" | "limit" | "scope") {
                h.budget_error = None;
            }
            h.inspector.command(&h.graph, command, value)?
        };
        let Some((method, params)) = rpc else {
            if !self.graph.history.inspector.open {
                self.close_history();
            } else {
                self.sync_history_messages();
                if command == "expand" && self.graph.history.inspector.expanded.contains(value) {
                    self.history_fetch_message(value);
                }
            }
            return Ok(());
        };
        if self.connection.client.graph().is_none() {
            anyhow::bail!("Graph server is not connected");
        }
        let owner = self
            .graph
            .history
            .inspector
            .edge
            .split('/')
            .next()
            .and_then(pane_id::parse)
            .filter(|id| self.metadata.contains_key(id))
            .or_else(|| {
                self.subscribed
                    .iter()
                    .map(|s| s.0)
                    .find(|id| *id < pane_id::CHROMIUM_BASE)
            })
            .ok_or_else(|| anyhow::anyhow!("Graph server is not connected"))?;
        let id = self
            .connection
            .client
            .request_async(json!({"type":"rpc","session":owner,"method":method,"params":params}))?;
        self.graph.history.request = Some((id, method == "graph.connect"));
        self.requests.push((id, None));
        Ok(())
    }

    pub(crate) fn history_reply(&mut self, id: u64, reply: &Result<Value>) -> bool {
        let revision = self
            .graph
            .history
            .inspector
            .connection(&self.graph.history.graph)
            .and_then(|edge| edge["created_revision"].as_u64());
        {
            let h = &mut self.graph.history;
            if h.messages.finish_reply(
                id,
                h.inspector.open,
                &h.inspector.edge,
                revision,
                &h.inspector.expanded,
                reply,
            ) {
                return true;
            }
        }
        if self.graph.history.finish_delete(id) {
            self.graph.history.error = reply
                .as_ref()
                .err()
                .map(|e| self.history_error_text(e, true));
            return true;
        }
        let Some((ticket, stop)) = self.graph.history.request else {
            return false;
        };
        if ticket != id {
            return false;
        }
        self.graph.history.request = None;
        match reply {
            Err(e) => {
                let msg = self.history_error_text(e, true);
                if stop {
                    self.graph.history.inspector.stop.failed(msg);
                } else {
                    self.graph.history.budget_error = Some(msg);
                }
            }
            Ok(value) => {
                let result = &value["result"];
                let h = &mut self.graph.history;
                if stop {
                    h.inspector.stop.applied(Some(result));
                } else {
                    h.budget_error = None;
                    for key in ["limits", "runs"] {
                        if result[key].is_object() {
                            h.graph[key] = result[key].clone();
                        }
                    }
                    h.inspector.applied(&h.graph);
                }
            }
        }
        true
    }

    pub(crate) fn edit_history_field(&mut self, command: &'static str, value: String) {
        let mut edit = crate::address_field::Field::new(value);
        edit.anchor = 0;
        self.graph.history.field = Some(Field { command, edit });
    }

    pub(crate) fn history_key(
        &mut self,
        k: &Keystroke,
        action: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !history_key_allows_action(&k.key, action) {
            return Ok(());
        }
        if k.key == "escape" {
            if self.graph.history.choice.take().is_some()
                || self.graph.history.confirm_pause.take().is_some()
                || self.graph.history.confirm_delete.take().is_some()
            {
                return Ok(());
            }
            self.close_history();
            return Ok(());
        }
        if self.graph.history.has_overlay() || self.graph.history.request.is_some() {
            return Ok(());
        }
        let Some(f) = &mut self.graph.history.field else {
            return Ok(());
        };
        let primary = if cfg!(target_os = "macos") {
            k.modifiers.platform
        } else {
            k.modifiers.control
        };
        let before = f.edit.clone();
        match k.key.as_str() {
            "enter" => {
                let command = if f.command == "limit" {
                    "apply"
                } else {
                    "stop-apply"
                };
                if let Err(error) = self.history_command(command, "") {
                    self.record_history_command_error(command, &error);
                }
                return Ok(());
            }
            "a" if primary => {
                f.edit.select_all();
                return Ok(());
            }
            "c" if primary => {
                let text = f.edit.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                }
                return Ok(());
            }
            "x" if primary => {
                let text = f.edit.selected_text();
                if text.is_empty() {
                    return Ok(());
                }
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                f.edit.insert("");
            }
            "left" | "right" | "home" | "end" => {
                f.edit.move_caret(&k.key, false, k.modifiers.shift);
                return Ok(());
            }
            "backspace" => f.edit.delete(false),
            "delete" => f.edit.delete(true),
            "v" if primary => f.edit.insert(&cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default()),
            _ if !primary && !k.modifiers.alt => {
                let text = k.key_char.clone().unwrap_or_else(|| if k.key.len() == 1 { k.key.clone() } else { String::new() });
                if text.is_empty() {
                    return Ok(());
                }
                f.edit.insert(&text);
            }
            _ => return Ok(()),
        }
        let command = f.command;
        if let Err(error) = self.history_edited(before) {
            self.record_history_command_error(command, &error);
        }
        Ok(())
    }

    /// The field after an edit: printable ASCII up to 19 characters (the
    /// limit) or 64 (stop fields), else the edit is undone. A changed value
    /// goes to the inspector once nothing is being composed.
    fn history_edited(&mut self, before: crate::address_field::Field) -> Result<()> {
        let Some(f) = &mut self.graph.history.field else { return Ok(()) };
        if !accepts(f.command, &f.edit.text) {
            f.edit = before;
            return Ok(());
        }
        if f.edit.text == before.text || f.edit.marked.is_some() {
            return Ok(());
        }
        let (command, value) = (f.command, f.edit.text.clone());
        self.history_command(command, &value)
    }

    /// The focused Queue Inspector field while it owns typing: input
    /// methods and phone keyboards compose into it (Godot's LineEdit).
    pub(crate) fn history_ime(&self) -> Option<&crate::address_field::Field> {
        let free = self.editor.is_none()
            && !self.palette.open
            && !self.tab_menu.open
            && !self.graph.history.has_overlay()
            && self.graph.history.request.is_none();
        self.graph.history.field.as_ref().filter(|_| free && self.history_open()).map(|f| &f.edit)
    }

    /// Edits the focused field for the input method.
    pub(crate) fn history_ime_edit(&mut self, edit: impl FnOnce(&mut crate::address_field::Field), cx: &mut Context<Self>) {
        let Some(f) = &mut self.graph.history.field else { return };
        let command = f.command;
        let before = f.edit.clone();
        edit(&mut f.edit);
        if let Err(error) = self.history_edited(before) {
            self.record_history_command_error(command, &error);
        }
        cx.notify();
    }

    fn history_action(
        &self,
        command: &'static str,
        value: &'static str,
        label: &str,
        active: bool,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(SharedString::from(format!("history-{command}-{value}")))
            .px(px(8.))
            .py(px(4.))
            .rounded_md()
            .when(!enabled, |d| d.bg(rgb(theme::DISABLED)).text_color(rgb(theme::DISABLED_TEXT)))
            .when(enabled, |d| {
                d.bg(rgb(if active { theme::BUTTON_ACTIVE } else { theme::BUTTON }))
                    .text_color(rgb(theme::BUTTON_TEXT))
                    .hover(|s| s.bg(rgb(theme::BUTTON_HOVER)))
            })
            .child(self.label(label))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        ui.graph.history.field = None;
                        if let Err(e) = ui.history_command(command, value) {
                            ui.record_history_command_error(command, &e);
                        }
                        cx.notify();
                    }))
            })
    }

    /// Godot's OptionButton: the chosen item with an arrow; a click drops
    /// down the items.
    fn history_choice(
        &self,
        command: &'static str,
        items: Vec<(&'static str, &'static str, bool)>,
        current: &'static str,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let label = items.iter().find(|(value, ..)| *value == current).map_or("", |item| item.1);
        div()
            .id(SharedString::from(format!("history-{command}")))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .py(px(4.))
            .rounded_md()
            .when(!enabled, |d| d.bg(rgb(theme::DISABLED)).text_color(rgb(theme::DISABLED_TEXT)))
            .when(enabled, |d| {
                d.bg(rgb(theme::BUTTON))
                    .text_color(rgb(theme::BUTTON_TEXT))
                    .hover(|s| s.bg(rgb(theme::BUTTON_HOVER)))
            })
            .child(self.label(label))
            .child(div().text_size(px(10.)).child("▼"))
            .when(enabled, |d| {
                d.cursor_pointer().on_click(cx.listener(move |ui, e: &ClickEvent, _, cx| {
                    ui.graph.history.field = None;
                    let at = point(e.position().x - px(12.), e.position().y + px(14.));
                    ui.graph.history.choice = Some((command, items.clone(), at));
                    cx.notify();
                }))
            })
    }

    /// The dropdown of a history OptionButton: a PopupChrome menu.
    pub(crate) fn history_choice_overlay(&self, _win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let (command, items, at) = self.graph.history.choice.clone()?;
        let items = items.into_iter()
            .map(|(value, label, enabled)| Some(context_menu::Item::new(self.label(label), value).disabled(!enabled)))
            .collect();
        let list = context_menu::popup(self, "history-choice", at, items, cx, move |ui, value, _, _| {
            ui.graph.history.choice = None;
            if let Err(e) = ui.history_command(command, value) {
                ui.record_history_command_error(command, &e);
            }
        });
        Some(context_menu::overlay(self, list, |ui| ui.graph.history.choice = None, cx))
    }

    fn history_field(
        &self,
        command: &'static str,
        value: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.history_field_sized(command, value, "", 80., cx)
    }

    /// A field at least `min_width` wide, showing `placeholder` while empty.
    fn history_field_sized(
        &self,
        command: &'static str,
        value: &str,
        placeholder: &str,
        min_width: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let field = self
            .graph
            .history
            .field
            .as_ref()
            .filter(|f| f.command == command);
        let value = field.map_or(value, |f| f.edit.text.as_str()).to_owned();
        let mut text = value.clone();
        if let Some(f) = field
            && f.edit.caret == f.edit.anchor
        {
            text.insert(f.edit.caret, '│');
        }
        let placeholder = (value.is_empty() && !placeholder.is_empty()).then(|| self.label(placeholder));
        let focus = self.history_field_focus(cx);
        let click_focus = focus.clone();
        let entity = cx.entity();
        let active = field.is_some();
        div()
            .id(command)
            .relative()
            .min_w(px(min_width))
            .px(px(8.))
            .py(px(4.))
            .rounded_sm()
            .border_1()
            .border_color(rgb(if active { 0xeed18a } else { 0x485467 }))
            .when(field.is_some_and(|f| f.edit.caret != f.edit.anchor), |d| {
                d.bg(rgb(0x485467))
            })
            .child(text)
            .when_some(placeholder, |d, hint| d.child(div().text_color(rgb(0x7f8794)).child(hint)))
            .when(active, |d| {
                d.child(
                    canvas(|_, _, _| (), move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                    })
                    .absolute()
                    .inset_0(),
                )
            })
            .cursor_text()
            .on_click(cx.listener(move |ui, _, w, cx| {
                ui.edit_history_field(command, value.clone());
                click_focus.focus(w, cx);
                // GraphQueueInspector's LineEdit raises a phone's keyboard.
                #[cfg(any(target_os = "ios", target_os = "android"))]
                w.set_soft_keyboard_visible(true);
                cx.notify();
            }))
    }

    fn history_delete_rows(&mut self, ids: &[String]) -> Result<()> {
        let h = &self.graph.history;
        let Some((owner, params)) = h.inspector.delete_request(&h.graph, ids) else {
            return Ok(());
        };
        self.submit_history_delete(owner, params)
    }

    fn submit_history_delete(&mut self, owner: String, params: Value) -> Result<()> {
        // A queued click can outlive its enabled button. Keep the first reply.
        if !self.graph.history.deletion_ready() {
            return Ok(());
        }
        if self.connection.client.graph().is_none() {
            anyhow::bail!("Graph server is not connected");
        }
        let session = pane_id::parse(&owner).ok_or_else(|| anyhow::anyhow!("Graph server is not connected"))?;
        let id = self.connection.client.request_async(
            json!({"type":"rpc","session":session,"method":"graph.queue.delete","params":params}),
        )?;
        self.graph.history.delete = Some(id);
        self.requests.push((id, None));
        Ok(())
    }

    /// Fetch one expanded row's full message and payload on demand (read-only).
    pub(crate) fn history_fetch_message(&mut self, event_id: &str) {
        if !self.history_open() || !self.graph.history.inspector.expanded.contains(event_id) {
            return;
        }
        if self.graph.history.messages.has_entry(event_id) {
            return;
        }
        let request = {
            let h = &self.graph.history;
            h.inspector.message_request(&h.graph, event_id).and_then(|(owner, params)| {
                let revision = params["created_revision"].as_u64()?;
                Some((h.inspector.edge.clone(), owner, revision, params))
            })
        };
        let Some((edge, owner, revision, params)) = request else {
            self.mark_history_message_unavailable(event_id);
            return;
        };
        if self.connection.client.graph().is_none() {
            self.mark_history_message_unavailable(event_id);
            return;
        }
        let Some(session) = pane_id::parse(&owner) else {
            self.mark_history_message_unavailable(event_id);
            return;
        };
        let ticket = match self.connection.client.request_async(json!({
            "type": "rpc",
            "session": session,
            "method": "graph.queue.message",
            "params": params,
        })) {
            Ok(ticket) => ticket,
            Err(_) => {
                self.mark_history_message_unavailable(event_id);
                return;
            }
        };
        if let Some(old) = self
            .graph
            .history
            .messages
            .begin_loading(edge, revision, event_id.to_owned(), ticket)
        {
            self.cancel_history_tickets(&[old]);
        }
        self.requests.push((ticket, None));
    }

    pub(crate) fn history_toggle_expand(&mut self, event_id: &str) {
        {
            let h = &mut self.graph.history;
            let _ = h.inspector.command(&h.graph, "expand", event_id);
        }
        self.sync_history_messages();
        if self.graph.history.inspector.expanded.contains(event_id) {
            self.history_fetch_message(event_id);
        }
    }

    /// Godot's GraphQueueInspector dialog: the wire, a card with Pending and
    /// History tabs over its rows, and folded Connection settings.
    pub(crate) fn history_panel(&self, cx: &mut Context<Self>) -> Div {
        self.history_dialog(false, cx)
    }

    /// The inspector, `windowed` filling its own desktop window (queue_window.rs).
    pub(crate) fn history_dialog(&self, windowed: bool, cx: &mut Context<Self>) -> Div {
        use theme::{DANGER, DANGER_TEXT, FLAT_HOVER, OUTLINE, PRESSED, SECONDARY, SELECTED, SURFACE};
        let history = &self.graph.history;
        let lang = graffitty_client_core::localization::effective(
            None,
            self.settings.settings.language.as_deref().unwrap_or("auto"),
        );
        let state = history.inspector.snapshot(&history.graph, lang);
        let ready = history.request.is_none();
        let surface = |padding: f32, outline: bool| {
            div()
                .bg(rgb(SURFACE))
                .rounded(px(12.))
                .p(px(padding))
                .when(outline, |d| d.border_1().border_color(rgb(OUTLINE)))
        };
        let checkbox = |checked: bool| {
            div()
                .size(px(16.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if checked { 0x8ecaff } else { theme::CHECK_OUTLINE }))
                .when(checked, |d| {
                    d.bg(rgb(0x8ecaff))
                        .child(svg().path("check.svg").size(px(12.)).text_color(rgb(SURFACE)))
                })
        };
        // Toolbar: Pending / History, then the bulk delete.
        let tab = |pending: bool, label: String| {
            let pressed = state.showing_pending == pending;
            div()
                .id(if pending { "history-pending" } else { "history-finished" })
                .h(px(40.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(12.))
                .text_color(rgb(theme::BUTTON_TEXT))
                .bg(rgb(if pressed { PRESSED } else { SURFACE }))
                // Godot keeps DialogTheme's hover for an unpressed tab.
                .when(!pressed, |d| d.hover(|s| s.bg(rgb(theme::BUTTON_HOVER))))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |ui, _, _, cx| {
                    ui.graph.history.field = None;
                    {
                        let h = &mut ui.graph.history;
                        let _ = h.inspector.command(&h.graph, "tab", if pending { "pending" } else { "history" });
                    }
                    ui.sync_history_messages();
                    cx.notify();
                }))
        };
        let row_delete_enabled = state.connected && history.deletion_ready();
        let bulk_enabled = state.bulk_enabled && history.deletion_ready();
        let toolbar = div()
            .flex()
            .items_center()
            .child(tab(true, state.pending_tab.clone()))
            .child(tab(false, state.history_tab.clone()))
            .child(div().flex_1())
            .child(
                div()
                    .id("history-delete")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded_md()
                    .text_color(rgb(DANGER_TEXT))
                    .child(svg().path("trash-2.svg").size(px(16.)).text_color(rgb(DANGER)))
                    .child(state.bulk.clone())
                    .when(!bulk_enabled, |d| d.opacity(0.5))
                    .when(bulk_enabled, |d| {
                        d.cursor_pointer().hover(|s| s.bg(rgb(FLAT_HOVER))).on_click(cx.listener(|ui, _, _, cx| {
                            let lang = graffitty_client_core::localization::effective(
                                None,
                                ui.settings.settings.language.as_deref().unwrap_or("auto"),
                            );
                            ui.graph.history.open_confirm_delete(ui.connection_generation, lang);
                            cx.notify();
                        }))
                    }),
            );
        let mut rows = div()
            .id("history-rows")
            .flex_1()
            .min_h(px(80.))
            .overflow_y_scroll()
            .elastic_y(&self.lists.get("graph-history-rows", false))
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(4.));
        let empty = state.rows.is_empty();
        for row in state.rows {
            let (id, check, expand) = (row.id.clone(), row.id.clone(), row.id.clone());
            let remove = row.id.clone();
            let selected = state.selected == row.id;
            let item = div()
                .id(SharedString::from(format!("history-row-{}", row.id)))
                .min_h(px(38.))
                .px(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded_sm()
                .when(selected, |d| d.bg(rgb(SELECTED)))
                .when(!selected, |d| d.hover(|s| s.bg(rgb(FLAT_HOVER))))
                .cursor_pointer()
                .on_click(cx.listener(move |ui, _, _, cx| {
                    ui.graph.history.field = None;
                    let h = &mut ui.graph.history;
                    let _ = h.inspector.command(&h.graph, "select", &id);
                    cx.notify();
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("history-expand-{}", row.id)))
                        .flex_none()
                        .child(svg().path(if row.expanded { "chevron-down.svg" } else { "chevron-right.svg" })
                            .size(px(14.)).text_color(rgb(SECONDARY)))
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            ui.history_toggle_expand(&expand);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("history-check-{}", row.id)))
                        .child(checkbox(row.checked))
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            let h = &mut ui.graph.history;
                            let _ = h.inspector.command(&h.graph, "check", &check);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(row.danger, |d| d.text_color(rgb(DANGER_TEXT)))
                        .child(row.status),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("history-time-{}", row.id)))
                        .w(px(148.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_color(rgb(SECONDARY))
                        .child(row.time)
                        .tooltip({
                            let full = row.time_full.clone();
                            move |_, cx| cx.new(|_| status::Hint(full.clone())).into()
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("history-trash-{}", row.id)))
                                .mx(px(10.))
                                .child(svg().path("trash-2.svg").size(px(16.)).text_color(rgb(DANGER)))
                                .when(!row_delete_enabled, |d| d.opacity(0.5))
                                .when(row_delete_enabled, |d| {
                                    d.cursor_pointer().tooltip({
                                        let label = self.label("Delete");
                                        move |_, cx| cx.new(|_| status::Hint(label.clone())).into()
                                    })
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        let result = ui.history_delete_rows(std::slice::from_ref(&remove));
                                        ui.result(result, cx);
                                        cx.stop_propagation();
                                        cx.notify();
                                    }))
                                }),
                        ),
                );
            rows = rows.child(item);
            if row.expanded {
                // The timeline Godot shows under an expanded row, selectable (GE-13).
                let view = crate::selectable::TextView::Delivery(delivery_key(&row.id));
                let id = SharedString::from(format!("history-details-{}", row.id));
                let (message_value, message_loading) = match history.messages.entry(&row.id) {
                    Some(MessageEntry::Loading { .. }) => (None, true),
                    Some(MessageEntry::Loaded(value)) => (Some(value), false),
                    Some(MessageEntry::Unavailable) | None => (None, false),
                };
                let message_text = graffitty_client_core::graph_inspector::message_details(
                    message_value,
                    message_loading,
                    lang,
                )
                .join("\n");
                let message_el: AnyElement = if message_value.is_some() {
                    let message_view = crate::selectable::TextView::Delivery(message_key(&row.id));
                    let message_id = SharedString::from(format!("history-message-{}", row.id));
                    self.selectable_text(message_view, message_id, message_text, cx)
                        .w_full()
                        .min_w_0()
                        .max_h(px(240.))
                        .overflow_y_scroll()
                        .whitespace_normal()
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(rgb(theme::READONLY))
                        .border_1()
                        .border_color(rgb(OUTLINE))
                        .text_color(rgb(theme::TEXT))
                        .line_height(rems(1.5))
                        .into_any_element()
                } else {
                    div()
                        .id(SharedString::from(format!("history-message-{}", row.id)))
                        .text_color(rgb(SECONDARY))
                        .line_height(rems(1.5))
                        .child(message_text)
                        .into_any_element()
                };
                rows = rows.child(
                    div()
                        .pl(px(44.))
                        .pr(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(self.selectable_text(view, id, row.details.join("\n"), cx).line_height(rems(1.75)))
                        .child(message_el),
                );
            }
        }
        let card = surface(8., true)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(toolbar)
            .child(div().h(px(1.)).bg(rgb(OUTLINE)))
            .when(empty, |d| {
                d.child(div().flex().justify_center().child(state.empty.clone()))
            })
            .child(rows.child(crate::elastic::bar(self.lists.get("graph-history-rows", false))));
        // Connection settings: pause, run budget, stop time.
        let row_controls = || div().flex().flex_wrap().items_center().gap(px(10.));
        let mut settings = surface(12., true).flex().flex_col().gap(px(6.)).child(
            div()
                .id("history-settings")
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(4.))
                .rounded(px(4.))
                .when(history.settings_open, |d| d.bg(rgb(SURFACE)))
                .hover(|s| s.bg(rgb(FLAT_HOVER)))
                .cursor_pointer()
                .child(svg().path(if history.settings_open { "chevron-down.svg" } else { "chevron-right.svg" })
                    .size(px(14.)).text_color(rgb(SECONDARY)))
                .child(self.label("Connection settings"))
                .on_click(cx.listener(|ui, _, _, cx| {
                    ui.graph.history.settings_open = !ui.graph.history.settings_open;
                    cx.notify();
                })),
        );
        if history.settings_open {
            let edge = self
                .connection
                .client
                .graph()
                .and_then(|g| g.edges.iter().find(|e| e.key() == state.edge))
                .cloned();
            let muted = edge.as_ref().is_some_and(|e| e.muted);
            let pause = div()
                .id("history-pause")
                .flex()
                .items_center()
                .gap(px(8.))
                .child(self.label("Pause connection"))
                .child(
                    div()
                        .w(px(34.))
                        .h(px(18.))
                        .rounded_full()
                        .bg(rgb(if muted { 0x8ecaff } else { 0x41454d }))
                        .child(div().size(px(14.)).m(px(2.)).rounded_full().bg(rgb(0xe6e9ef))
                            .when(muted, |d| d.ml(px(18.)))),
                )
                .tooltip({
                    let tip = self.label("Paused connections do not read, send, or report turn completions. Pausing cancels pending messages; resuming applies to future messages.");
                    move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                })
                .when(edge.is_none(), |d| d.opacity(0.5))
                .when_some(edge, |d, edge| {
                    d.cursor_pointer().on_click(cx.listener(move |ui, _, _, cx| {
                        let pending = graffitty_client_core::graph_inspector::pending_messages(
                            &ui.graph.history.graph,
                            &edge.key(),
                        );
                        if !edge.muted && pending > 0 {
                            let pause_revision = edge.created_revision.unwrap_or(u64::MAX);
                            ui.graph.history.open_confirm_pause(edge.clone(), pending, pause_revision);
                        } else if let Err(e) = ui.toggle_edge_mute(&edge) {
                            ui.graph.history.budget_error = Some(ui.history_error_text(&e, false));
                        }
                        cx.notify();
                    }))
                });
            let budget = row_controls()
                .child(div().id("history-usage").child(state.usage.clone()).tooltip({
                    let tip = state.usage_tooltip.clone();
                    move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                }))
                .child(
                    div()
                        .id("history-scope")
                        .child(self.history_choice(
                            "scope",
                            vec![("selected", "Selected run", !state.run.is_empty()), ("new", "New runs", true)],
                            if state.new_runs { "new" } else { "selected" },
                            ready,
                            cx,
                        ))
                        .tooltip({
                            let tip = state.scope_tooltip.clone();
                            move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                        }),
                )
                .child(self.label("Limit"))
                .child(self.history_field("limit", &state.limit, cx))
                .child(self.history_action("apply", "", "Apply", false, ready && state.can_apply, cx))
                .child(
                    self.history_action("reset", "", "Reset count", false, ready && state.can_reset, cx)
                        .tooltip({
                            let tip = self.label("Reset only this run's count. Queued messages and delivery history are preserved.");
                            move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                        }),
                );
            let mode = ["never", "after", "at"].into_iter().find(|m| *m == state.stop.mode).unwrap_or("never");
            let mut stop = row_controls().child(self.label("Stop")).child(
                div()
                    .id("history-stop-mode")
                    .child(self.history_choice(
                        "stop-mode",
                        vec![("never", "Never", true), ("after", "After", true), ("at", "At", true)],
                        mode,
                        ready && state.stop.available,
                        cx,
                    ))
                    .tooltip({
                        let tip = self.label("Never stops automatically; After counts from Apply; At uses the displayed UTC offset.");
                        move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                    }),
            );
            // GraphConnectionStopEditor._ready: the fields' placeholders,
            // minimum widths and the duration's tooltip.
            if state.stop.mode == "after" {
                stop = stop.child(
                    self.history_field_sized("stop-duration", &state.stop.duration, "30s, 5m, 1h", 180., cx).tooltip({
                        let tip = self.label("Duration from Apply: 100ms to 365d, using ms, s, m, h or d.");
                        move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                    }),
                );
            }
            if state.stop.mode == "at" {
                stop = stop
                    .child(self.history_field_sized("stop-time", &state.stop.date_time, "HH:MM or YYYY-MM-DD HH:MM[:SS]", 270., cx))
                    .child(state.stop.zone.clone());
            }
            stop = stop.child(self.history_action("stop-apply", "", "Apply stop time", false, ready && state.stop.can_apply, cx));
            let budget_note = history
                .budget_error
                .as_ref()
                .map(|msg| self.label(msg))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| state.budget_note.clone());
            settings = settings
                .child(div().h(px(1.)).bg(rgb(OUTLINE)))
                .child(pause)
                .child(budget)
                .when(!budget_note.is_empty(), |d| d.child(budget_note))
                .child(stop)
                .when(!state.stop.status.is_empty(), |d| d.child(state.stop.status.clone()));
        }
        let viewport = history.viewport.get();
        let scale = if !windowed && self.touch.enabled {
            viewport.map_or(1., |v| crate::rename::chrome::fit_scale(v, [640., 480.]))
        } else {
            1.
        };
        let confirm_scale = if self.touch.enabled {
            viewport.map_or(1., |v| crate::rename::chrome::fit_scale(v, [460., 220.]))
        } else {
            1.
        };
        // GraphQueueInspector's ConfirmationDialog, in DialogTheme's chrome.
        let confirm = |text: String, cancel: &'static str, ok: &'static str, label: String, accept: fn(&mut Self, &mut Context<Self>), dismiss: fn(&mut Self)| {
            use crate::rename::chrome;
            chrome::backdrop().occlude().child(
                chrome::panel_scaled(confirm_scale)
                    .id("graph-confirm")
                    .max_w(px(460. * confirm_scale))
                    .max_h_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(12. * confirm_scale))
                    .child(div().whitespace_normal().child(text))
                    .child(
                        chrome::actions()
                            .child(chrome::button_scaled(cancel, self.label("Cancel"), true, false, confirm_scale).on_click(cx.listener(move |ui, _, _, cx| {
                                dismiss(ui);
                                cx.notify();
                            })))
                            .child(chrome::button_scaled(ok, label, true, true, confirm_scale).on_click(cx.listener(move |ui, _, _, cx| {
                                accept(ui, cx);
                                cx.notify();
                            }))),
                    ),
            )
        };
        let confirm_pause = history.confirm_pause.as_ref().map(|(_, pending, _)| {
            let text = self
                .label("Pause connection and cancel %d pending messages?")
                .replacen("%d", &pending.to_string(), 1);
            confirm(text, "confirm-pause-cancel", "confirm-pause", self.label("Pause connection"), |ui, _cx| {
                // Like Godot (GraphQueueInspector.gd), check created_revision == pause_revision
                // so a recreated wire is never paused by a stale confirmation.
                if let Some((edge, _, pause_revision)) = ui.graph.history.confirm_pause.take()
                    && let Some(current) = ui.connection.client.graph().and_then(|g| {
                        g.edges.iter().find(|e| e.key() == edge.key())
                    }).cloned()
                    && current.created_revision.unwrap_or(u64::MAX) == pause_revision
                    && !current.muted
                    && let Err(e) = ui.toggle_edge_mute(&current)
                {
                    ui.graph.history.budget_error = Some(ui.history_error_text(&e, false));
                }
            }, |ui| ui.graph.history.confirm_pause = None)
        });
        let confirm_delete = history.confirm_delete.as_ref().map(|request| {
            confirm(request.question.clone(), "confirm-delete-cancel", "confirm-delete", self.label("Delete"), |ui, cx| {
                if let Some((owner, params)) = ui.graph.history.take_confirmed_delete(ui.connection_generation) {
                    let r = ui.submit_history_delete(owner, params);
                    ui.result(r, cx);
                }
            }, |ui| ui.graph.history.confirm_delete = None)
        });
        let measure = history.viewport.clone();
        let frame = if windowed {
            div()
                .id("queue-inspector")
                .occlude()
                .size_full()
                .bg(rgb(theme::FRAME))
                .text_color(rgb(theme::TEXT))
        } else {
            crate::rename::chrome::panel_scaled(scale)
                .id("queue-inspector")
                .occlude()
                .w(relative(0.9))
                .max_w(px(1100.))
                .h(relative(0.9))
                .max_h(px(720.))
                .p_0()
                .bg(rgb(theme::FRAME))
                .text_color(rgb(theme::TEXT))
                .text_size(px(14. * scale))
        };
        // A non-exclusive dialog, 1100 x 720 at most 90% of the window.
        let container = if windowed {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
        } else {
            crate::rename::chrome::backdrop().child(
                canvas(
                    move |b, w, _| {
                        if measure.replace(Some(b.size)) != Some(b.size) {
                            w.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
        };
        container
            .child(
                frame
                    .flex()
                    .flex_col()
                    .when(shows_heading(windowed), |d| {
                        d.child(div().px(px(18. * scale)).pt(px(12. * scale)).text_color(rgb(theme::TITLE)).child(self.label("Queue Inspector")))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .p(px(18. * scale))
                            .flex()
                            .flex_col()
                            .gap(px(10. * scale))
                            .child(div().text_color(rgb(SECONDARY)).child(state.summary.clone()))
                            .child(card)
                            .child(settings)
                            .when_some(history.error.clone(), |d, msg| d.child(self.label(&msg))),
                    )
                    .child(
                        div().flex().justify_center().pb(px(12. * scale)).child(
                            crate::rename::chrome::button_scaled("history-close", self.label("Close"), true, false, scale)
                                .on_click(cx.listener(|ui, _, _, cx| {
                                    ui.close_history();
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            // Last, so the confirmations paint above the dialog.
            .children(confirm_pause)
            .children(confirm_delete)
    }
}

#[cfg(test)]
mod tests {
    use super::theme::*;

    /// WCAG 2 contrast ratio of two sRGB colours.
    fn contrast(a: u32, b: u32) -> f32 {
        let lum = |c: u32| {
            let ch = |v: u32| {
                let v = v as f32 / 255.;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch((c >> 16) & 0xff) + 0.7152 * ch((c >> 8) & 0xff) + 0.0722 * ch(c & 0xff)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Godot paints the inspector with DialogTheme's #242830 panel and its
    /// message text in a #151820 read-only field (GraphQueueInspector.gd:626).
    /// GPUI's frame was #20242c, darker than every other GPUI dialog.
    #[test]
    fn inspector_surfaces_match_godots_dialog_and_message_field() {
        assert_eq!(FRAME, 0x242830);
        assert_eq!(READONLY, 0x151820);
        assert_eq!(SURFACE, 0x20242d, "GraphQueueInspector.SURFACE");
        assert_eq!(OUTLINE, 0x393f4a, "GraphQueueInspector._surface outline");
    }

    /// The standalone window once drew black text on #20242c: each text
    /// colour must stay readable (AA, 4.5:1) where the inspector draws it.
    #[test]
    fn inspector_text_is_readable_on_its_backgrounds() {
        let aa = |text: u32, backgrounds: &[u32]| {
            for &bg in backgrounds {
                assert!(contrast(text, bg) >= 4.5, "{text:06x} on {bg:06x}: {}", contrast(text, bg));
            }
        };
        // Labels, rows, timestamps and chevrons: idle, selected and hovered.
        aa(TEXT, &[FRAME, READONLY, SURFACE, SELECTED, FLAT_HOVER]);
        aa(SECONDARY, &[FRAME, SURFACE, SELECTED, FLAT_HOVER]);
        aa(TITLE, &[FRAME]);
        // Tabs and buttons in every enabled state.
        aa(BUTTON_TEXT, &[SURFACE, PRESSED, BUTTON, BUTTON_HOVER, BUTTON_ACTIVE]);
        // Red text (Delete All, failed rows), idle, hovered and selected.
        aa(DANGER_TEXT, &[FRAME, SURFACE, SELECTED, FLAT_HOVER]);
        // Godot's red trash icons: 3:1 for graphics.
        for bg in [SURFACE, SELECTED, FLAT_HOVER] {
            assert!(contrast(DANGER, bg) >= 3., "danger icon on {bg:06x}");
        }
        assert!(contrast(DISABLED_TEXT, DISABLED) >= 3., "disabled text");
        assert!(contrast(CHECK_OUTLINE, SURFACE) >= 3., "checkbox outline");
    }

    #[test]
    fn only_the_embedded_inspector_repeats_its_title() {
        assert!(!super::shows_heading(true), "the native title bar names the window");
        assert!(super::shows_heading(false));
    }

    #[test]
    fn fields_take_short_printable_ascii() {
        assert!(super::accepts("limit", "1000"));
        assert!(!super::accepts("limit", &"9".repeat(20)));
        assert!(super::accepts("stop-duration", &"5".repeat(64)));
        assert!(!super::accepts("stop-time", "１２"));
        assert!(!super::accepts("stop-time", "1\t2"));
    }

    #[test]
    fn delivery_and_message_keys_are_distinct() {
        assert_ne!(super::delivery_key("evt-1"), super::message_key("evt-1"));
        assert_ne!(super::message_key("evt-1"), super::message_key("evt-2"));
    }

    #[test]
    fn parse_message_result_validates_event_id_and_body() {
        use serde_json::json;

        let ok = json!({
            "result": {
                "event_id": "e1",
                "text": "Hello world",
                "payload": {"k": 1},
                "content": [],
                "truncated": false,
            }
        });
        assert_eq!(super::parse_message_result("e1", &ok), Some(ok["result"].clone()));

        // Mismatched or missing event_id is rejected.
        assert!(super::parse_message_result("e2", &ok).is_none());
        assert!(super::parse_message_result("e1", &json!({"result": {"text": "no id"}})).is_none());

        // Empty body is treated as unavailable; falsy JSON payloads and content blocks are valid.
        assert!(
            super::parse_message_result(
                "e1",
                &json!({"result": {"event_id": "e1", "text": "", "payload": null, "content": [], "truncated": false}}),
            )
            .is_none()
        );
        assert!(
            super::parse_message_result(
                "e1",
                &json!({"result": {"event_id": "e1", "text": "", "payload": false, "content": [], "truncated": false}}),
            )
            .is_some()
        );
        assert!(
            super::parse_message_result(
                "e1",
                &json!({"result": {"event_id": "e1", "text": "", "payload": null, "content": [{"type": "text", "text": "hi"}], "truncated": false}}),
            )
            .is_some()
        );
        // A body the server trimmed to nothing still reports truncation.
        assert!(
            super::parse_message_result(
                "e1",
                &json!({"result": {"event_id": "e1", "text": "", "payload": null, "content": [], "truncated": true}}),
            )
            .is_some()
        );
    }

    #[test]
    fn message_cache_rejects_stale_and_error_replies() {
        use super::{MessageCache, MessageEntry};
        use serde_json::json;
        use std::collections::BTreeSet;

        let edge = "t1/send>t2/in";
        let expanded = BTreeSet::from(["e1".to_owned()]);
        let reply = Ok(json!({
            "result": {
                "event_id": "e1",
                "text": "Full message",
                "payload": {"a": 1},
                "content": [],
                "truncated": true,
            }
        }));

        // Unrelated tickets are not consumed.
        let mut cache = MessageCache::default();
        assert!(!cache.finish_reply(99, true, edge, Some(4), &expanded, &reply));

        // Happy path transitions Loading -> Loaded.
        assert_eq!(cache.begin_loading(edge.into(), 4, "e1".into(), 10), None);
        assert!(cache.finish_reply(10, true, edge, Some(4), &expanded, &reply));
        assert_eq!(
            cache.entry("e1"),
            Some(&MessageEntry::Loaded(reply.as_ref().unwrap()["result"].clone()))
        );

        // Stale when closed, switched edge, changed revision, or collapsed: consumed without mutating entries.
        for (open, cur_edge, cur_rev, cur_expanded) in [
            (false, edge, Some(4), expanded.clone()),
            (true, "t1/send>t3/in", Some(4), expanded.clone()),
            (true, edge, Some(7), expanded.clone()),
            (true, edge, Some(4), BTreeSet::new()),
        ] {
            let mut cache = MessageCache::default();
            cache.begin_loading(edge.into(), 4, "e1".into(), 20);
            assert!(cache.finish_reply(20, open, cur_edge, cur_rev, &cur_expanded, &reply));
            assert_eq!(cache.entry("e1"), Some(&MessageEntry::Loading { ticket: 20 }));
        }

        // Superseded ticket is returned for cancellation and its late reply is ignored.
        let mut cache = MessageCache::default();
        assert_eq!(cache.begin_loading(edge.into(), 4, "e1".into(), 30), None);
        assert_eq!(cache.begin_loading(edge.into(), 4, "e1".into(), 31), Some(30));
        assert!(!cache.finish_reply(30, true, edge, Some(4), &expanded, &reply));
        assert_eq!(cache.entry("e1"), Some(&MessageEntry::Loading { ticket: 31 }));

        // RPC errors and mismatched event_id replies land on Unavailable.
        let mut cache = MessageCache::default();
        cache.begin_loading(edge.into(), 4, "e1".into(), 40);
        let err = Err(anyhow::anyhow!("unavailable"));
        assert!(cache.finish_reply(40, true, edge, Some(4), &expanded, &err));
        assert_eq!(cache.entry("e1"), Some(&MessageEntry::Unavailable));

        let mut cache = MessageCache::default();
        cache.begin_loading(edge.into(), 4, "e1".into(), 41);
        let wrong_id = Ok(json!({"result": {"event_id": "other", "text": "wrong"}}));
        assert!(cache.finish_reply(41, true, edge, Some(4), &expanded, &wrong_id));
        assert_eq!(cache.entry("e1"), Some(&MessageEntry::Unavailable));
    }

    #[test]
    fn collapsed_body_expires_when_the_delivery_leaves_the_wire_journal() {
        use super::{Inspector, MessageCache, MessageEntry};
        use serde_json::json;
        let mut inspector = Inspector::default();
        inspector.inspect("t1/send>t2/in".into());
        let mut cache = MessageCache::default();
        cache.entries.insert("e1".into(), MessageEntry::Loaded(json!({"text":"hello"})));
        let mut graph = json!({"journal":{"events":[{"edge":inspector.edge, "event_id":"e1"}]}});
        cache.prune_loaded(&inspector, &graph);
        assert!(cache.has_entry("e1"));
        graph["journal"]["events"] = json!([]);
        cache.prune_loaded(&inspector, &graph);
        assert!(!cache.has_entry("e1"));
    }

    #[test]
    fn message_cache_sync_scope_cancels_collapsed_switched_and_reconnected_fetches() {
        use super::{MessageCache, MessageEntry};
        use serde_json::json;
        use std::collections::BTreeSet;

        let edge = "t1/send>t2/in";
        let mut cache = MessageCache::default();
        cache.begin_loading(edge.into(), 4, "e1".into(), 10);
        cache.begin_loading(edge.into(), 4, "e2".into(), 11);
        let ok = Ok(json!({"result": {"event_id": "e1", "text": "Body 1", "payload": null, "content": [], "truncated": false}}));
        let both = BTreeSet::from(["e1".to_owned(), "e2".to_owned()]);
        assert!(cache.finish_reply(10, true, edge, Some(4), &both, &ok));

        // Collapsing e2 cancels ticket 11 while keeping loaded e1.
        let only_e1 = BTreeSet::from(["e1".to_owned()]);
        assert_eq!(cache.sync_scope(edge, Some(4), &only_e1), vec![11]);
        assert!(matches!(cache.entry("e1"), Some(MessageEntry::Loaded(_))));
        assert!(cache.entry("e2").is_none());

        // Reopening a loaded row does not fetch it again. A failed row can retry.
        cache.mark_unavailable("e2");
        assert!(cache.sync_scope(edge, Some(4), &BTreeSet::new()).is_empty());
        assert!(cache.sync_scope(edge, Some(4), &both).is_empty());
        assert!(cache.has_entry("e1"));
        assert!(!cache.has_entry("e2"));

        // Temporary disconnect on the same wire keeps expanded loaded rows intact.
        assert!(cache.sync_scope(edge, None, &only_e1).is_empty());
        assert!(matches!(cache.entry("e1"), Some(MessageEntry::Loaded(_))));

        // Reconnecting at a new created_revision clears old bodies and cancels in-flight tickets.
        cache.begin_loading(edge.into(), 4, "e2".into(), 12);
        assert_eq!(cache.sync_scope(edge, Some(9), &both), vec![12]);
        assert!(cache.entry("e1").is_none());
        assert!(cache.entry("e2").is_none());

        // Switching edges cancels all in-flight fetches and clears entries.
        cache.begin_loading(edge.into(), 9, "e3".into(), 13);
        assert_eq!(cache.sync_scope("t1/send>t3/in", Some(2), &BTreeSet::new()), vec![13]);
        assert!(cache.entry("e3").is_none());

        // cancel_all drains everything on close.
        cache.begin_loading("t1/send>t3/in".into(), 2, "e4".into(), 14);
        assert_eq!(cache.cancel_all(), vec![14]);
        assert!(cache.entry("e4").is_none());
    }

    #[test]
    fn message_request_and_reply_format_with_shared_inspector_core() {
        use graffitty_client_core::graph_inspector::{Inspector, message_details};
        use serde_json::json;

        let edge = "t1/send>t2/in";
        let graph = json!({
            "edges": [{"from": "t1", "from_port": "send", "to": "t2", "to_port": "in", "created_revision": 4}],
            "journal": {
                "events": [
                    {"event_id": "e1", "edge": edge, "edge_revision": 4, "pending": true, "queued_at": 10, "updated_at": 10, "status": "queued in Graffitty"}
                ]
            }
        });
        let mut inspector = Inspector::default();
        inspector.inspect(edge.into());
        inspector.refresh(&graph);
        inspector.command(&graph, "expand", "e1").unwrap();

        let (owner, params) = inspector.message_request(&graph, "e1").unwrap();
        assert_eq!(owner, "t1");
        assert_eq!(graffitty_protocol::pane_id::parse(&owner), Some(1));
        assert_eq!(
            params,
            json!({
                "from": "t1",
                "from_port": "send",
                "to": "t2",
                "to_port": "in",
                "created_revision": 4,
                "event_id": "e1",
            })
        );

        let reply = json!({
            "result": {
                "event_id": "e1",
                "text": "Line 1\nLine 2",
                "payload": {"alpha": "012345678901234567890123456789", "beta": "012345678901234567890123456789"},
                "content": [],
                "truncated": true,
            }
        });
        let parsed = super::parse_message_result("e1", &reply).unwrap();
        let lines = message_details(Some(&parsed), false, "en-US");
        assert_eq!(lines[0], "Message");
        assert_eq!(lines[1], "Line 1");
        assert_eq!(lines[2], "Line 2");
        assert_eq!(lines[3], "Payload");
        assert_eq!(lines.last().map(String::as_str), Some("Message truncated"));
        assert_eq!(message_details(None, true, "en-US"), vec!["Loading…"]);
        assert_eq!(message_details(None, false, "en-US"), vec!["Message unavailable"]);
    }

    #[test]
    fn history_key_blocks_escape_and_enter_repeats_and_tracks_close_key() {
        use super::history_key_allows_action;
        use super::input::KeyAction;
        use std::collections::HashSet;

        assert!(history_key_allows_action("escape", KeyAction::Press));
        assert!(!history_key_allows_action("escape", KeyAction::Repeat));
        assert!(!history_key_allows_action("escape", KeyAction::Release));

        assert!(history_key_allows_action("enter", KeyAction::Press));
        assert!(!history_key_allows_action("enter", KeyAction::Repeat));
        assert!(!history_key_allows_action("enter", KeyAction::Release));

        for key in ["backspace", "delete", "left", "right", "a"] {
            assert!(history_key_allows_action(key, KeyAction::Press));
            assert!(history_key_allows_action(key, KeyAction::Repeat));
            assert!(!history_key_allows_action(key, KeyAction::Release));
        }

        let mut held = HashSet::new();
        assert!(!crate::palette::track_palette_close_key(&mut held, "escape", true));
        assert!(held.is_empty());
        assert!(crate::palette::track_palette_close_key(&mut held, "escape", false));
        assert!(held.contains("escape"));
        assert!(!crate::palette::modal_handles_key(&held, "escape", KeyAction::Repeat));
        assert!(!crate::palette::modal_handles_key(&held, "escape", KeyAction::Release));
    }

    #[test]
    fn bulk_delete_keeps_the_confirmed_count_and_wire_across_refreshes() {
        use serde_json::json;
        let edge = "t1/send>t2/in";
        let graph = |revision: u64, count: u64, token: &str| json!({
            "edges": [{"from":"t1", "from_port":"send", "to":"t2", "to_port":"in", "created_revision":revision}],
            "journal": {"by_edge": {edge: {"pending":count, "total":count,
                "delete_scope":{"created_revision":revision,"pending_token":token,"history_token":"finished"},
                "by_revision": {(revision.to_string()): {"pending":count, "total":count}}}}, "events":[]}
        });
        for (revision, count) in [(4, 64), (5, 63), (4, 63)] {
            let mut h = super::History::default();
            h.inspector.inspect(edge.into());
            h.graph = graph(4, 63, "before");
            h.inspector.refresh(&h.graph);
            h.open_confirm_delete(1, "en-US");
            h.graph = graph(revision, count, "after");
            h.inspector.refresh(&h.graph);
            assert_eq!(h.confirm_delete.as_ref().unwrap().question, "Delete 63 pending messages?");
            let (owner, params) = h.take_confirmed_delete(1).unwrap();
            assert_eq!(owner, "t1");
            assert_eq!(params, json!({
                "from":"t1", "from_port":"send", "to":"t2", "to_port":"in",
                "created_revision":4, "pending":true, "all_count":63, "all_token":"before"
            }));
            assert!(h.take_confirmed_delete(1).is_none());
            h.delete = Some(42);
            assert!(!h.finish_delete(43));
            h.open_confirm_delete(1, "en-US");
            assert!(h.confirm_delete.is_none());
            assert!(!h.deletion_ready());
            assert!(h.finish_delete(42));
            assert!(h.deletion_ready());
        }
    }

    #[test]
    fn checked_delete_keeps_its_ids_and_cannot_cross_connections() {
        use serde_json::json;
        let mut h = super::History::default();
        let edge = "t1/send>t2/in";
        h.inspector.inspect(edge.into());
        h.graph = json!({
            "edges": [{"from":"t1", "from_port":"send", "to":"t2", "to_port":"in", "created_revision":4}],
            "journal": {"events":[{"event_id":"a","edge":edge,"edge_revision":4,"pending":true,"queued_at":1}]}
        });
        h.inspector.refresh(&h.graph);
        h.inspector.command(&h.graph, "check", "a").unwrap();
        h.open_confirm_delete(7, "en-US");
        h.inspector.command(&h.graph, "tab", "history").unwrap();
        let (_, params) = h.take_confirmed_delete(7).unwrap();
        assert_eq!(params["event_ids"], json!(["a"]));
        assert_eq!(params["pending"], true);
        assert!(params.get("all_count").is_none());
        h.inspector.command(&h.graph, "tab", "pending").unwrap();
        h.inspector.command(&h.graph, "check", "a").unwrap();
        h.open_confirm_delete(7, "en-US");
        assert!(h.confirm_delete.is_some());
        assert!(h.take_confirmed_delete(8).is_none());
        assert!(h.confirm_delete.is_none());
    }

    #[test]
    fn history_overlays_clear_and_block_field_editing() {
        use super::{Field, History};

        let mut h = History::default();
        assert!(!h.has_overlay());

        h.field = Some(Field { command: "limit", edit: crate::address_field::Field::new("10".into()) });
        h.inspector.inspect("t1/send>t2/in".into());
        h.graph = serde_json::json!({"edges":[{"from":"t1","from_port":"send","to":"t2","to_port":"in","created_revision":4}]});
        h.inspector.checked.insert("e1".into());
        h.open_confirm_delete(1, "en-US");
        assert!(h.field.is_none());
        assert!(h.has_overlay());
        h.confirm_delete = None;
        assert!(!h.has_overlay());

        h.field = Some(Field { command: "stop-duration", edit: crate::address_field::Field::new("5".into()) });
        h.open_confirm_pause(graffitty_protocol::graph::Edge::default(), 2, 4);
        assert!(h.field.is_none());
        assert!(h.has_overlay());
        h.confirm_pause = None;
        assert!(!h.has_overlay());

        h.choice = Some(("scope", vec![("new", "New runs", true)], gpui::point(gpui::px(0.), gpui::px(0.))));
        assert!(h.has_overlay());
        h.choice = None;
        assert!(!h.has_overlay());
    }

    #[test]
    fn delivery_text_visibility_tracks_open_expanded_rows_and_loaded_messages() {
        use super::{History, MessageEntry, delivery_key, message_key};
        use serde_json::json;

        let edge = "t1/out>t2/in";
        let graph = json!({
            "edges": [{
                "from": "t1",
                "from_port": "out",
                "to": "t2",
                "to_port": "in",
                "created_revision": 1,
            }],
            "journal": {
                "events": [{
                    "event_id": "e1",
                    "edge": edge,
                    "pending": true,
                    "status": "queued",
                    "kind": "message",
                    "run_id": "r1",
                    "queued_at": 1.0,
                    "updated_at": 1.0,
                    "edge_revision": 1,
                    "transitions": [],
                }]
            }
        });
        let detail = delivery_key("e1");
        let message = message_key("e1");
        let mut h = History::default();
        assert!(!h.delivery_text_visible(detail));

        h.inspector.inspect(edge.into());
        h.graph = graph;
        h.inspector.refresh(&h.graph);
        assert!(!h.delivery_text_visible(detail));

        h.inspector.expanded.insert("e1".into());
        assert!(h.delivery_text_visible(detail));
        assert!(!h.delivery_text_visible(message));

        h.messages
            .entries
            .insert("e1".into(), MessageEntry::Loaded(json!({"event_id": "e1", "text": "hi"})));
        assert!(h.delivery_text_visible(message));

        // Switching to History hides the pending row's selectable text.
        h.inspector.showing_pending = false;
        assert!(!h.delivery_text_visible(detail));
        assert!(!h.delivery_text_visible(message));

        h.inspector.showing_pending = true;
        h.inspector.expanded.clear();
        assert!(!h.delivery_text_visible(detail));

        h.inspector.expanded.insert("e1".into());
        h.inspector.open = false;
        assert!(!h.delivery_text_visible(detail));
    }
}

fn history_key_allows_action(key: &str, action: input::KeyAction) -> bool {
    match action {
        input::KeyAction::Repeat => !matches!(key, "escape" | "enter"),
        input::KeyAction::Press => true,
        _ => false,
    }
}
