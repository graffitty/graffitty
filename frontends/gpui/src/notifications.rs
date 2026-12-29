//! Shared in-app history. Desktop OSC notifications have a separate protocol.
pub(crate) use graffitty_client_core::localization::NoticeBody;
mod app;
pub(crate) use app::window_closed;
mod system;
use crate::elastic::Elastic;
use super::*;
use graffitty_protocol::file_transfer::{Progress, TransferState};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct History {
    entries: VecDeque<Entry>,
    serial: u64,
    /// AppNotifications._seen: event IDs already posted this app session.
    seen: std::collections::HashSet<&'static str>,
}

/// AppNotifications levels, by their accent colour.
#[derive(Clone, Copy, PartialEq)]
pub enum Level {
    Success,
    Warning,
    Error,
}
impl Level {
    fn accent(self) -> u32 {
        match self {
            Level::Success => 0x9ece6a,
            Level::Warning => 0xe0af68,
            Level::Error => 0xf7768e,
        }
    }
}
impl Global for History {}

#[derive(Clone)]
struct Entry {
    id: u64,
    key: Key,
    progress: Option<Progress>,
    servers: Vec<String>,
    count: u64,
    stamp: String,
    /// A storage notice's faults, as (target, "full" | "quota").
    faults: Vec<(String, String)>,
    /// A storage notice the server has since cleared: Retry does nothing.
    resolved: bool,
    /// How long its toast stays: AppNotifications.post's timeout, 1–60 s.
    timeout: Duration,
}
#[derive(Clone, PartialEq)]
enum Key {
    Upload(PathBuf, String, u64, String),
    Disconnect,
    Message(&'static str, String),
    /// A translated notice at the "error" level (accent #f7768e).
    Error(&'static str, &'static str),
    /// AppNotifications.update_storage: the server cannot save its state.
    Storage(PathBuf),
    /// AppNotifications.post: a catalog-key title, a body translated when
    /// displayed, at a level.
    Notice(Level, &'static str, NoticeBody),
    /// Sessions restored in the background, with the count and the first
    /// one's server and ID, for Open session.
    Restored(usize, String, String),
    /// Agents whose hooks an older Graffitty installed.
    OldHooks(Vec<&'static str>),
    /// A mod's `notify(spec)`: its own title and body, shown as written.
    Plain(String, String),
}
impl History {
    fn push_entry(&mut self, key: Key) -> &mut Entry {
        if self.entries.len() >= 1000 {
            self.entries.pop_front();
        }
        self.serial += 1;
        self.entries.push_back(Entry {
            id: self.serial,
            key,
            progress: None,
            servers: Vec::new(),
            count: 0,
            stamp: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            faults: Vec::new(),
            resolved: false,
            timeout: TOAST_TIMEOUT,
        });
        self.entries.back_mut().unwrap()
    }
    fn entry(&mut self, key: Key, move_to_end: bool) -> &mut Entry {
        let Some(index) = self.entries.iter().rposition(|e| e.key == key) else {
            return self.push_entry(key);
        };
        if !move_to_end {
            return &mut self.entries[index];
        }
        let mut entry = self.entries.remove(index).unwrap();
        entry.stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        self.entries.push_back(entry);
        self.entries.back_mut().unwrap()
    }
    /// Records an upload's progress. Returns its entry when it is new and
    /// needs a toast; later progress shows in the same card.
    fn update_upload(&mut self, key: Key, progress: Progress) -> Option<u64> {
        let entry = self.entry(key, false);
        // Two windows can receive the same transfer at different times.
        if entry.progress.as_ref().is_some_and(|p| {
            !matches!(p.state, TransferState::Receiving) || p.received > progress.received
        }) {
            return None;
        }
        let fresh = entry.progress.is_none();
        entry.progress = Some(progress);
        fresh.then_some(entry.id)
    }
    // Only merge a fresh message into a card still queued in this window.
    // Uploads and retryable storage status have their own identity and actions.
    fn deliver(&mut self, id: u64, toasts: &mut Toasts, text: impl Fn(&Entry) -> (String, String, u32)) {
        let Some(new) = self.entries.back().filter(|e| e.id == id) else { return };
        let display = text(new);
        let same = self.entries.iter().rposition(|e| {
            e.id != id && matches!(e.key, Key::Message(..) | Key::Error(..) | Key::Notice(..) | Key::Plain(..))
                && toasts.cards.iter().any(|card| card.id == e.id && card.leaving.is_none())
                && text(e) == display
        });
        if let Some(index) = same {
            let new = self.entries.pop_back().unwrap();
            let mut prior = self.entries.remove(index).unwrap();
            prior.count = prior.count.max(1).saturating_add(1);
            prior.stamp = new.stamp;
            prior.timeout = new.timeout;
            toasts.show(prior.id);
            self.entries.push_back(prior);
        } else {
            toasts.push(id);
        }
    }

    /// ModService "notify": a mod's notice, untranslated, at the info level.
    pub fn post_mod(&mut self, spec: &Value) -> Option<u64> {
        let text = |key: &str| match &spec[key] {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        spec.is_object().then(|| self.push_entry(Key::Plain(text("title"), text("body").chars().take(16384).collect())).id)
    }
    pub fn post(&mut self, title: &'static str, body: String) -> u64 {
        self.push_entry(Key::Message(title, body.chars().take(16384).collect()))
            .id
    }
    #[cfg(test)]
    pub fn latest_message(&self) -> Option<(&str, &str)> {
        match &self.entries.back()?.key {
            Key::Message(title, body) => Some((title, body)),
            _ => None,
        }
    }
    #[cfg(test)]
    pub fn uploaded(&self, id: &str) -> Option<&Progress> {
        self.entries
            .iter()
            .filter_map(|e| e.progress.as_ref())
            .find(|p| p.id == id)
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.seen.clear();
    }
    pub fn contains(&self, id: u64) -> bool {
        self.entries.iter().any(|entry| entry.id == id)
    }
    /// Marks in-progress uploads for one closed pane as failed and returns
    /// their entry IDs so the caller can refresh their toasts.
    pub fn fail_uploads_for_pane(
        &mut self,
        descriptor: &std::path::Path,
        workspace: &str,
        pane_id: u64,
    ) -> Vec<u64> {
        let mut failed = Vec::new();
        for entry in &mut self.entries {
            if matches!(
                &entry.key,
                Key::Upload(path, ws, id, _) if path == descriptor && ws == workspace && *id == pane_id
            ) && let Some(progress) = &mut entry.progress
                && matches!(progress.state, TransferState::Receiving)
            {
                progress.state = TransferState::Failed;
                failed.push(entry.id);
            }
        }
        failed
    }
    /// Marks in-progress uploads for one workspace on a server as failed and
    /// returns their entry IDs so the caller can refresh their toasts.
    pub fn fail_uploads_for_workspace(
        &mut self,
        descriptor: &std::path::Path,
        workspace: &str,
    ) -> Vec<u64> {
        let mut failed = Vec::new();
        for entry in &mut self.entries {
            if matches!(
                &entry.key,
                Key::Upload(path, ws, _, _) if path == descriptor && ws == workspace
            ) && let Some(progress) = &mut entry.progress
                && matches!(progress.state, TransferState::Receiving)
            {
                progress.state = TransferState::Failed;
                failed.push(entry.id);
            }
        }
        failed
    }
    fn has_open_storage(&self, descriptor: &std::path::Path) -> bool {
        self.entries.iter().any(|e| {
            matches!(&e.key, Key::Storage(path) if path == descriptor) && !e.resolved
        })
    }
    fn resolve_storage_if_unconnected(
        &mut self,
        descriptor: &std::path::Path,
        other_connected: bool,
    ) -> StorageUpdate {
        if other_connected {
            return StorageUpdate::Unchanged;
        }
        self.update_storage(descriptor, "", Vec::new())
    }
    fn update_storage(
        &mut self,
        descriptor: &std::path::Path,
        server: &str,
        faults: Vec<(String, String)>,
    ) -> StorageUpdate {
        let current = self.entries.iter().rposition(|e| {
            matches!(&e.key, Key::Storage(path) if path == descriptor) && !e.resolved
        });
        if faults.is_empty() {
            if let Some(index) = current {
                let id = self.entries[index].id;
                self.entries[index].resolved = true;
                return StorageUpdate::Cleared(id);
            }
            return StorageUpdate::Unchanged;
        }
        if current.is_some_and(|index| self.entries[index].faults == faults) {
            return StorageUpdate::Unchanged;
        }
        let entry = match current {
            Some(index) => &mut self.entries[index],
            None => self.push_entry(Key::Storage(descriptor.to_path_buf())),
        };
        entry.faults = faults;
        entry.servers = vec![server.to_owned()];
        StorageUpdate::Updated(entry.id)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum StorageUpdate {
    Unchanged,
    Cleared(u64),
    Updated(u64),
}
fn has_other_connected_server_window(
    descriptor: &std::path::Path,
    exclude: Option<EntityId>,
    cx: &App,
) -> bool {
    cx.windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Desktop>())
        .any(|handle| {
            handle.try_read(cx).is_some_and(|ui| {
                exclude.is_none_or(|id| ui.strip_owner != id)
                    && ui.connection.descriptor == descriptor
                    && !ui.messages.server_lost()
            })
        })
}

fn resolve_storage_if_unconnected(
    descriptor: &std::path::Path,
    exclude: Option<EntityId>,
    cx: &mut App,
) -> Option<u64> {
    if !cx.try_global::<History>().is_some_and(|h| h.has_open_storage(descriptor)) {
        return None;
    }
    if has_other_connected_server_window(descriptor, exclude, cx) {
        return None;
    }
    match cx
        .global_mut::<History>()
        .resolve_storage_if_unconnected(descriptor, false)
    {
        StorageUpdate::Cleared(id) => Some(id),
        StorageUpdate::Unchanged | StorageUpdate::Updated(_) => None,
    }
}

// A different window can evict the selected notice from shared history.
pub(super) fn prune_menu(messages: &mut crate::messages::Messages, history: Option<&History>) {
    messages.clear_menu_for(|view| {
        matches!(view, crate::selectable::TextView::Notice(id)
            if !history.is_some_and(|h| h.contains(id)))
    });
}

#[cfg(test)]
mod menu_tests {
    use super::{History, Key, prune_menu};

    #[test]
    fn eviction_dismisses_only_the_expired_notice_menu() {
        use crate::selectable::TextView;
        let mut history = History::default();
        let mut messages = crate::messages::Messages::default();
        let first = history.push_entry(Key::Disconnect).id;
        for _ in 1..1000 {
            history.push_entry(Key::Disconnect);
        }
        messages.menu = Some((TextView::Notice(first), gpui::Point::default()));
        prune_menu(&mut messages, Some(&history));
        assert!(messages.menu.is_some());
        history.push_entry(Key::Disconnect);
        prune_menu(&mut messages, Some(&history));
        assert!(messages.menu.is_none());
        for view in [TextView::Notice(first + 1), TextView::Messages] {
            messages.menu = Some((view, gpui::Point::default()));
            prune_menu(&mut messages, Some(&history));
            assert!(messages.menu.is_some());
        }
    }
}

impl Desktop {
    pub fn upload_notice(&mut self, v: &Value, cx: &mut Context<Self>) {
        let (Some(id), Some(upload)) = (v["session"].as_u64(), v.get("upload")) else {
            return;
        };
        let Ok(progress) = serde_json::from_value::<Progress>(upload.clone()) else {
            return;
        };
        let key = Key::Upload(
            self.connection.descriptor.clone(),
            self.workspace.clone(),
            id,
            progress.id.clone(),
        );
        if let Some(id) = cx.default_global::<History>().update_upload(key, progress) {
            self.toasts.push(id);
        }
    }
    /// AppNotifications.update_storage from a `storage_status` message (or a
    /// lost/new connection, `None`): a warning while saving fails, with Retry;
    /// cleared faults resolve the notice and withdraw its toast.
    pub fn storage_notice(&mut self, status: Option<&Value>, cx: &mut Context<Self>) {
        let update = match status {
            Some(status) => cx.default_global::<History>().update_storage(
                &self.connection.descriptor,
                &self.resource_server,
                storage_faults(status),
            ),
            None => match resolve_storage_if_unconnected(
                &self.connection.descriptor,
                Some(self.strip_owner),
                cx,
            ) {
                Some(id) => StorageUpdate::Cleared(id),
                None => StorageUpdate::Unchanged,
            },
        };
        match update {
            StorageUpdate::Unchanged => {}
            StorageUpdate::Cleared(id) => {
                self.toasts.withdraw(id);
            }
            StorageUpdate::Updated(id) => {
                self.toasts.show(id);
            }
        }
    }

    /// Resolves this server's open storage notice once no live window remains
    /// connected to it.
    pub fn storage_disconnected(&mut self, cx: &mut Context<Self>) {
        let descriptor = self.connection.descriptor.clone();
        self.storage_left_server(&descriptor, cx);
    }

    /// Resolves `descriptor`'s open storage notice after switching away from it
    /// if no other connected window still targets that server.
    pub fn storage_left_server(&mut self, descriptor: &std::path::Path, cx: &mut Context<Self>) {
        if let Some(id) = resolve_storage_if_unconnected(descriptor, Some(self.strip_owner), cx) {
            self.toasts.withdraw(id);
        }
    }

    pub(super) fn deliver_notice(&mut self, id: u64, cx: &mut App) {
        let mut cards = std::mem::take(&mut self.toasts);
        cx.default_global::<History>().deliver(id, &mut cards, |entry| self.notice_text(entry));
        self.toasts = cards;
    }

    /// AppNotifications.post(title, body, owner, level, timeout, event_id):
    /// Translate the title and any body template at display time. Named
    /// events post once until the history is cleared.
    pub fn post_notice(&mut self, level: Level, title: &'static str, body: impl Into<NoticeBody>, seconds: f32, event: Option<&'static str>, cx: &mut App) {
        let history = cx.default_global::<History>();
        if let Some(event) = event
            && !history.seen.insert(event)
        {
            return;
        }
        let entry = history.push_entry(Key::Notice(level, title, body.into()));
        entry.timeout = clamp_timeout(seconds);
        let id = entry.id;
        self.deliver_notice(id, cx);
    }

    /// Says that sessions were restored behind what this window shows.
    pub(super) fn restored_notice(&mut self, server: &str, sessions: &Value, cx: &mut App) {
        let sessions: Vec<_> = sessions.as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s| !s.is_empty()).collect();
        let Some(first) = sessions.first() else { return };
        let entry = cx.default_global::<History>().push_entry(Key::Restored(sessions.len(), server.to_owned(), (*first).to_owned()));
        entry.timeout = clamp_timeout(30.);
        let id = entry.id;
        self.deliver_notice(id, cx);
    }

    /// Offers to update the hooks of `agents`; nothing changes before the click.
    pub(super) fn old_hooks_notice(&mut self, agents: Vec<&'static str>, cx: &mut App) {
        let entry = cx.default_global::<History>().push_entry(Key::OldHooks(agents));
        entry.timeout = clamp_timeout(30.);
        let id = entry.id;
        self.deliver_notice(id, cx);
    }

    /// AppNotifications.post(title, body, host, "error", 8.0): an 8 s error
    /// toast; both texts are catalog keys, translated when drawn.
    pub fn error_notice(&mut self, title: &'static str, body: &'static str, cx: &mut App) {
        let entry = cx.default_global::<History>().push_entry(Key::Error(title, body));
        entry.timeout = clamp_timeout(8.);
        let id = entry.id;
        self.deliver_notice(id, cx);
    }

    /// AppNotifications.fail_uploads: marks any in-progress uploads for a
    /// closed pane as failed and updates their toasts.
    pub fn fail_uploads_for_pane(&mut self, pane_id: u64, cx: &mut Context<Self>) {
        if !cx.has_global::<History>() {
            return;
        }
        let failed = cx.global_mut::<History>().fail_uploads_for_pane(
            &self.connection.descriptor,
            &self.workspace,
            pane_id,
        );
        for id in failed {
            self.toasts.show(id);
        }
    }

    /// Marks any in-progress uploads for this window's workspace as failed and
    /// refreshes their toasts so a dropped link never leaves uploads receiving.
    pub fn fail_uploads_for_workspace(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<History>() {
            return;
        }
        let failed = cx
            .global_mut::<History>()
            .fail_uploads_for_workspace(&self.connection.descriptor, &self.workspace);
        for id in failed {
            self.toasts.show(id);
        }
    }

    /// the "Server disconnected" notification, naming the server.
    pub fn disconnected_notice(&mut self, cx: &mut Context<Self>) {
        let _ = cx
            .default_global::<History>()
            .fail_uploads_for_workspace(&self.connection.descriptor, &self.workspace);
        self.toasts.disconnect_pending = true;
    }

    /// Publish the loss once when automatic recovery stops. Retryable attempts stay silent.
    pub(super) fn recovery_stopped(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        if !self.toasts.take_stopped_disconnect(self.reconnecting) { return; }
        self.sessions = json!([]);
        self.go_offline(error, cx);
        let history = cx.default_global::<History>();
        let entry = history.entry(Key::Disconnect, true);
        entry.count += 1;
        if !self.resource_server.is_empty() && !entry.servers.contains(&self.resource_server) {
            entry.servers.push(self.resource_server.clone());
        }
        let id = entry.id;
        self.toasts.disconnect_card = Some(id);
        self.toasts.show(id);
        cx.notify();
    }
    pub fn notice_list(
        &self,
        panel: Stateful<Div>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let clear_button = crate::dock::PressButton::ClearNotifications;
        let clear = div().flex().justify_end().child(
            div()
                .id("clear-notifications")
                .relative()
                .cursor_pointer()
                .px(px(4.))
                .h(px(if self.touch.enabled { 44. } else { 31. }))
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(rgb(0x1f1f21))
                .text_color(rgb(0xdfdfdf))
                .hover(|s| s.bg(rgb(0x38383f)).text_color(gpui::white()))
                // A held finger shows the hover look; GPUI's hover ignores touch.
                .when(self.docks.button_pressed(clear_button), |s| s.bg(rgb(0x38383f)).text_color(gpui::white()))
                .child(self.label("Clear"))
                .child(self.button_touch_target(clear_button, cx))
                .on_click(cx.listener(|ui, _, _, cx| {
                    cx.default_global::<History>().clear();
                    ui.messages
                        .clear_menu_for(|view| matches!(view, crate::selectable::TextView::Notice(_)));
                    cx.notify();
                })),
        );
        let mut list = div()
            .id("notification-history")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .elastic_y(&self.lists.get("notification-history", false))
            .flex()
            .flex_col()
            .gap(px(12.));
        let owner = cx.weak_entity();
        let mut menu = None;
        if let Some(history) = cx.try_global::<History>().filter(|h| !h.entries.is_empty()) {
            for entry in history.entries.iter().rev() {
                list = list.child(self.notice_card(entry, Some(&*cx), owner.clone(), true));
            }
            // The selected card's Copy / Select All, placed once the history is read.
            if let Some((view @ crate::selectable::TextView::Notice(id), _)) = self.messages.menu {
                menu = history.entries.iter().find(|e| e.id == id).map(|entry| (view, self.notice_text(entry).1));
            }
        } else {
            list = list.child(
                div()
                    .whitespace_nowrap()
                    .child(self.label("No notifications yet.")),
            );
        }
        let list = list.child(crate::elastic::bar(self.lists.get("notification-history", false))).children(menu.and_then(|(view, text)| self.text_menu_for(view, &text, cx)));
        panel.overflow_hidden().child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .mx(px(if compact { 8. } else { 16. }))
                .mt(px(if compact { 8. } else { 12. }))
                .mb(px(8.))
                .gap(px(8.))
                .font_family(mod_panel::STRIP_FONT)
                .text_size(px(16.))
                .text_color(rgb(0xffffff))
                .min_w(px(if compact { 150. } else { 0. }))
                .child(clear)
                .child(list),
        )
    }

    /// NotificationCard._refresh_text for faults: the server, then one
    /// "target · reason" line per fault.
    fn storage_text(&self, entry: &Entry) -> String {
        let mut lines: Vec<String> = entry.servers.iter().filter(|s| !s.is_empty()).cloned().collect();
        for (target, fault) in &entry.faults {
            let target = match target.as_str() {
                "recovery" => "Session recovery",
                "layout" => "Workspace layout",
                _ => "Checkpoints",
            };
            let reason = if fault == "quota" { "Storage quota exceeded" } else { "Storage full" };
            lines.push(format!("{} · {}", self.label(target), self.label(reason)));
        }
        lines.join("\n")
    }

    #[cfg(feature = "e2e")]
    pub(crate) fn notice_snapshot(&self, cx: &App) -> Value {
        let entries: Vec<_> = cx.try_global::<History>().into_iter().flat_map(|h| h.entries.iter())
            .map(|entry| (entry.id, self.notice_text(entry))).collect();
        let cards: Vec<_> = self.toasts.cards.iter().map(|card| json!({
            "id":card.id, "shown":card.shown.is_some(), "leaving":card.leaving.is_some()
        })).collect();
        json!({"entries":entries, "cards":cards})
    }

    /// NotificationCard's title, body and level colour.
    fn notice_text(&self, entry: &Entry) -> (String, String, u32) {
        if let Some(p) = &entry.progress {
            let (title, accent) = match p.state {
                TransferState::Receiving => ("Uploading file", 0x7aa2f7),
                TransferState::Complete => ("Upload complete", 0x9ece6a),
                TransferState::Failed => ("Upload failed", 0xf7768e),
            };
            (self.label(title), p.name.clone(), accent)
        } else if let Key::Message(title, body) = &entry.key {
            (self.label(title), body.clone(), 0x7aa2f7)
        } else if let Key::Notice(level, title, body) = &entry.key {
            (self.label(title), body.render(|s| self.label(s)), level.accent())
        } else if let Key::Error(title, body) = &entry.key {
            (self.label(title), self.label(body), 0xf7768e)
        } else if let Key::Plain(title, body) = &entry.key {
            (title.clone(), body.clone(), 0x7aa2f7)
        } else if let Key::Restored(body, ..) = &entry.key {
            (self.label("Checkpoint restored"), self.label("Sessions restored: %d").replace("%d", &body.to_string()), 0x9ece6a)
        } else if let Key::OldHooks(agents) = &entry.key {
            (self.label("Agent setup is outdated"),
                self.label("Update it so that agents report their status: %s").replace("%s", &agents.join(", ")), 0xe0af68)
        } else if matches!(entry.key, Key::Storage(_)) {
            let full = entry.faults.iter().any(|(_, fault)| fault == "full");
            (self.label(if full { "Storage full" } else { "Storage quota exceeded" }), self.storage_text(entry), 0xe0af68)
        } else {
            (self.label("Server disconnected"), entry.servers.join(", "), 0xe0af68)
        }
    }

    /// One card. `history`: the history list's context, whose card body
    /// selects and copies (GE-13); `None` draws a toast.
    fn notice_card(&self, entry: &Entry, history: Option<&Context<Self>>, owner: WeakEntity<Self>, interactive: bool) -> Div {
        let (title, body, accent) = self.notice_text(entry);
        let body = match history {
            Some(cx) => self
                .selectable_element(crate::selectable::TextView::Notice(entry.id), ("notice-text", entry.id), body, cx)
                .into_any_element(),
            None => toast_body(body).into_any_element(),
        };
        let history = history.is_some();
        let heading = div()
            .text_size(px(17.))
            .text_color(rgb(accent))
            .child(title);
        let card = div().rounded(px(9.)).bg(rgb(0x1a1e29));
        // NotificationCard.Mark: a 16 pt ring (1.7 stroke) with a check at
        // the success level, else an "i" (a stroke under a dot).
        let success = accent == 0x9ece6a;
        let mark = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let color = rgb(accent);
                let center = bounds.center();
                let at = |x: f32, y: f32| center + point(px(x), px(y));
                let (radius, width) = (8., 1.7);
                let outer = radius + width / 2.;
                window.paint_quad(quad(
                    Bounds::new(at(-outer, -outer), size(px(outer * 2.), px(outer * 2.))),
                    px(outer),
                    transparent_black(),
                    px(width),
                    color,
                    BorderStyle::Solid,
                ));
                let mut stroke = PathBuilder::stroke(px(width));
                if success {
                    stroke.move_to(at(-4., 0.));
                    stroke.line_to(at(-1., 3.));
                    stroke.line_to(at(4., -3.));
                } else {
                    stroke.move_to(at(0., -1.));
                    stroke.line_to(at(0., 4.));
                    window.paint_quad(fill(Bounds::new(at(-1., -5.), size(px(2.), px(2.))), color).corner_radii(px(1.)));
                }
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .size(px(22.))
        .flex_shrink_0();
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(25.))
            .child(mark)
            .child(heading.min_w_0().flex_1().truncate());
        if entry.count > 1 {
            row = row.child(div().flex_shrink_0().child(format!("×{}", entry.count)));
        }
        if history {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(rgb(0x9aa5bd))
                    .child(
                        entry
                            .stamp
                            .split_once(' ')
                            .map_or(entry.stamp.as_str(), |(_, time)| time)
                            .to_owned(),
                    ),
            );
        } else {
            // The toast's close button sits over this corner.
            row = row.child(div().w(px(30.)).flex_shrink_0());
        }
        // One card for toasts and history: a 1 pt border at 55% of the level
        // colour, 3 pt on the left, no time stamp on a toast.
        let mut card = card
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_1()
            .border_l(px(3.))
            .border_color(Hsla::from(rgb(accent)).opacity(0.55))
            .shadow_md()
            .pl(px(11.))
            .pr(px(13.))
            .py(px(13.))
            .child(row)
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(25.))
                    .text_color(rgb(0xcdd6ed))
                    .child(body),
            );
        if let Key::Storage(descriptor) = &entry.key
            && !entry.resolved
        {
            let entry_id = entry.id;
            let descriptor = descriptor.clone();
            let owner = owner.clone();
            card = card.child(div().flex().child(
                notice_button("storage-retry", entry.id, self.label("Retry"))
                    .on_click(move |_, _, cx| {
                        // NotificationCard: Retry asks the server to save again.
                        cx.stop_propagation();
                        if !interactive { return; }
                        let still_open = cx
                            .try_global::<History>()
                            .is_some_and(|h| h.entries.iter().any(|e| e.id == entry_id && !e.resolved));
                        if !still_open {
                            return;
                        }
                        let owner_matches = owner.upgrade().is_some_and(|desktop| {
                            let ui = desktop.read(cx);
                            ui.connection.descriptor == descriptor && !ui.messages.server_lost()
                        });
                        if owner_matches {
                            let _ = owner.update(cx, |ui, cx| {
                                let result = ui.request(json!({"type": "storage_retry"}));
                                ui.result(result, cx);
                            });
                            return;
                        }
                        let target = cx
                            .windows()
                            .into_iter()
                            .filter_map(|w| w.downcast::<Desktop>())
                            .find(|handle| {
                                handle.try_read(cx).is_some_and(|ui| {
                                    ui.connection.descriptor == descriptor && !ui.messages.server_lost()
                                })
                            });
                        if let Some(handle) = target {
                            let _ = handle.update(cx, |ui, _, cx| {
                                let result = ui.request(json!({"type": "storage_retry"}));
                                ui.result(result, cx);
                            });
                        }
                    }),
            ));
        }
        let id = entry.id;
        match &entry.key {
            Key::Restored(_, server, session) => {
                let (server, session) = (server.clone(), session.clone());
                card = card.child(div().flex().child(notice_button("open-restored", id, self.label("Open session")).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if !interactive { return; }
                    let _ = owner.update(cx, |ui, cx| {
                        ui.toasts.withdraw(id);
                        ui.open_session_here(server.clone(), session.clone(), cx);
                        cx.notify();
                    });
                })));
            }
            Key::OldHooks(agents) if !entry.resolved => {
                let agents = agents.clone();
                card = card.child(div().flex().child(notice_button("update-hooks", id, self.label("Update")).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if !interactive { return; }
                    if let Some(entry) = cx.global_mut::<History>().entries.iter_mut().find(|e| e.id == id) {
                        entry.resolved = true;
                    }
                    let _ = owner.update(cx, |ui, cx| {
                        ui.toasts.withdraw(id);
                        ui.update_agent_hooks(agents.clone(), cx);
                        cx.notify();
                    });
                })));
            }
            _ => {}
        }
        if let Some(p) = &entry.progress {
            let fraction = upload_fraction(p);
            let percent = (fraction * 100.).floor() as u32;
            // The card shows the same bar and humanized sizes in a toast as
            // in the history list.
            let bar = upload_progress_bar(fraction, accent, matches!(p.state, TransferState::Receiving));
            let label = format!(
                "{} / {} · {percent}%",
                upload_size(p.received),
                upload_size(p.total)
            );
            card = card.child(bar).child(
                div().text_size(px(13.)).line_height(px(18.)).child(label),
            );
        }
        card
    }
}

fn notice_button(name: &'static str, id: u64, label: String) -> Stateful<Div> {
    div()
        .id((name, id))
        .px(px(12.))
        .py(px(4.))
        .rounded(px(4.))
        .bg(rgb(0x343b46))
        .border_1()
        .border_color(rgb(0x515c6c))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x3d4552)))
        .child(label)
}

/// A recessed track and lit, brushed fill keep received bytes visually distinct.
fn upload_progress_bar(fraction: f32, accent: u32, active: bool) -> Div {
    let color = rgb(accent);
    let top = gpui::Rgba { r: color.r * 0.6 + 0.4, g: color.g * 0.6 + 0.4, b: color.b * 0.6 + 0.4, a: 1. };
    let bottom = gpui::Rgba { r: color.r * 0.72, g: color.g * 0.72, b: color.b * 0.72, a: 1. };
    div().h(px(10.)).relative().bg(rgb(0x171c28)).rounded_full().overflow_hidden()
        .border_1().border_color(rgb(0x3a4254))
        .child(div().h_full().w(relative(fraction)).relative().rounded_full().overflow_hidden()
            .bg(gpui::linear_gradient(180., gpui::linear_color_stop(top, 0.), gpui::linear_color_stop(bottom, 1.)))
            .border_t_1().border_color(rgba(0xffffff55))
            .child(canvas(|_, _, _| (), move |bounds, _, win, _| {
                let width = f32::from(bounds.size.width);
                let height = f32::from(bounds.size.height);
                for index in 0..(width / 7.).ceil() as usize {
                    let x = index as f32 * 7.;
                    let mut line = PathBuilder::stroke(px(0.5));
                    line.move_to(bounds.origin + point(px(x), px(height)));
                    line.line_to(bounds.origin + point(px(x + height), px(0.)));
                    if let Ok(path) = line.build() { win.paint_path(path, rgba(0xffffff12)); }
                }
                if active && fraction > 0. && fraction < 1. {
                    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
                    let phase = (START.get_or_init(Instant::now).elapsed().as_secs_f32() / 4.).fract();
                    let center = phase * (width + 64.) - 32.;
                    for offset in -24..24 {
                        let alpha = (1. - (offset as f32 / 24.).abs()) * 0.09;
                        let left = center + offset as f32;
                        if left < 0. || left >= width { continue; }
                        win.paint_quad(fill(Bounds::new(bounds.origin + point(px(left), px(0.)), size(px(1.), px(height))), gpui::Rgba { r: 1., g: 1., b: 1., a: alpha }));
                    }
                    win.request_animation_frame();
                }
            }).size_full()))
}

/// How full an upload's bar is. An empty file is full once it is complete.
fn upload_fraction(p: &Progress) -> f32 {
    if p.total == 0 {
        f32::from(matches!(p.state, TransferState::Complete))
    } else {
        (p.received as f32 / p.total as f32).clamp(0., 1.)
    }
}

#[cfg(test)]
mod upload_tests {
    use super::{History, Key, Progress, TOAST_TIMEOUT, Toasts, upload_fraction};
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn progress(received: usize, total: usize, state: &str) -> Progress {
        serde_json::from_value(json!({"id": "u1", "name": "photo.png", "received": received, "total": total, "state": state})).unwrap()
    }

    #[test]
    fn one_toast_follows_an_upload_and_older_progress_never_moves_it_back() {
        let key = || Key::Upload("server.json".into(), "$1".into(), 7, "u1".into());
        let mut history = History::default();
        let mut toasts = Toasts::default();
        let id = history.update_upload(key(), progress(25, 100, "receiving")).expect("a new upload shows a toast");
        toasts.push(id);
        assert_eq!(history.update_upload(key(), progress(60, 100, "receiving")), None, "the same card is updated");
        assert_eq!(history.update_upload(key(), progress(40, 100, "receiving")), None);
        let shown = |history: &History| {
            assert_eq!(history.entries.len(), 1);
            upload_fraction(history.entries[0].progress.as_ref().unwrap())
        };
        assert_eq!(shown(&history), 0.6, "a late, older report is ignored");

        // It stays while bytes arrive, however long that takes.
        let start = Instant::now();
        let card = &mut toasts.cards[0];
        assert_eq!(card.count_down(&history.entries[0], start), None);
        let done = start + Duration::from_secs(300);
        assert_eq!(card.count_down(&history.entries[0], done), None);
        assert_eq!(history.update_upload(key(), progress(100, 100, "complete")), None);
        assert_eq!(card.count_down(&history.entries[0], done), Some(done + TOAST_TIMEOUT), "the full time starts at the end");
        // Another window reports the end later.
        assert_eq!(history.update_upload(key(), progress(80, 100, "receiving")), None);
        assert_eq!(shown(&history), 1.);
        assert_eq!(card.count_down(&history.entries[0], done + Duration::from_secs(1)), Some(done + TOAST_TIMEOUT));

        let other = Key::Upload("server.json".into(), "$1".into(), 8, "u1".into());
        assert!(history.update_upload(other, progress(0, 5, "receiving")).is_some(), "another pane's upload has its own card");
    }

    #[test]
    fn an_empty_file_is_full_only_when_complete() {
        assert_eq!(upload_fraction(&progress(0, 0, "receiving")), 0.);
        assert_eq!(upload_fraction(&progress(0, 0, "complete")), 1.);
        assert_eq!(upload_fraction(&progress(0, 0, "failed")), 0.);
        assert_eq!(upload_fraction(&progress(9, 4, "receiving")), 1., "never past the end");
    }
}

fn upload_size(bytes: usize) -> String {
    let mut unit = 0;
    let units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut amount = bytes as f64;
    while amount > 1024. && unit + 1 < units.len() {
        amount /= 1024.;
        unit += 1;
    }
    let precision = if unit == 0 || amount >= 1000. {
        0
    } else if amount >= 100. {
        1
    } else {
        2
    };
    format!("{amount:.precision$} {}", units[unit])
}

/// AppNotifications.DEFAULT_TIMEOUT.
const TOAST_TIMEOUT: Duration = Duration::from_secs(8);

/// AppNotifications.post: a toast stays 1–60 s.
fn clamp_timeout(seconds: f32) -> Duration {
    if seconds.is_nan() {
        return TOAST_TIMEOUT;
    }
    Duration::from_secs_f32(seconds.clamp(1., 60.))
}

#[derive(Default)]
struct Toast {
    visual: Option<Entry>,
    // Last painted opacity and horizontal offset. Freeze these on dismissal.
    exit_from: Option<(f32, f32)>,
    release_alpha: Option<f32>,
    id: u64,
    /// When the card first showed, for its entry slide.
    shown: Option<Instant>,
    /// When the card began to leave (timed out or dismissed).
    leaving: Option<Instant>,
    /// A restack: when a card above left, and how far below its new place
    /// this card then was.
    lift: Option<(Instant, f32)>,
    /// Time left on a paused countdown; `None` until the card first shows
    /// (then its notice's timeout).
    remaining: Option<Duration>,
    deadline: Option<Instant>,
    hovered: bool,
    /// A press on the card, which may drag it sideways.
    swipe: Option<Swipe>,
    /// The finger making that press, and whether it has taken the contact
    /// from GPUI's recognizer (it has once the card moves).
    finger: Option<(TouchId, bool)>,
    /// A drag let go short of swiping: (when, offset) it springs back from.
    settle: Option<(Instant, f32)>,
    /// Swiped away: it leaves from this far right.
    flung: f32,
}

/// NotificationCard's drag: right follows the finger, left resists.
#[derive(Clone, Copy, Debug)]
struct Swipe {
    press_x: f32,
    /// How far the card is from its place.
    offset: f32,
    dragging: bool,
    /// Rightward speed of the last move, in pt/s.
    flick: f32,
    last: Instant,
}

/// Movement before a press becomes a drag, so a tap on the text stays a tap.
const DRAG_SLOP: f32 = 8.;
/// A card let go short of swiping springs back over this long (cubic out).
const SETTLE: Duration = Duration::from_millis(220);

impl Swipe {
    fn new(press_x: f32, now: Instant) -> Self {
        Self { press_x, offset: 0., dragging: false, flick: 0., last: now }
    }

    /// NotificationCard._follow: the card moves from the first move past the slop.
    fn follow(&mut self, x: f32, now: Instant) {
        let travel = x - self.press_x;
        if !self.dragging && travel.abs() < DRAG_SLOP {
            return;
        }
        self.dragging = true;
        let offset = if travel > 0. { travel } else { travel * 0.2 };
        if offset == self.offset {
            return;
        }
        self.flick = (offset - self.offset) / now.duration_since(self.last).as_secs_f32().max(0.001);
        self.last = now;
        self.offset = offset;
    }

    /// NotificationCard._release_drag: past 35% of the card's `width`, or
    /// flicked right, the card is swiped away.
    fn swiped(&self, width: f32, now: Instant) -> bool {
        self.dragging
            && (self.offset > width * 0.35
                || (self.offset > DRAG_SLOP && self.flick > 900. && now.duration_since(self.last) < Duration::from_millis(120)))
    }

    /// Dragged right, the card fades toward 40%.
    fn opacity(&self, width: f32) -> f32 {
        1. - 0.6 * (self.offset / width.max(1.)).clamp(0., 1.)
    }
}

impl Toast {
    // Only a card already painted gets an exit. Its actions are disabled.
    fn fade(&mut self, now: Instant) -> bool {
        if self.visual.is_none() { return false; }
        self.leaving.get_or_insert(now);
        self.finger = None;
        self.swipe = None;
        self.deadline = None;
        true
    }

    fn motion(&self, now: Instant, width: f32) -> (f32, f32, bool) {
        if let Some(at) = self.leaving {
            let (alpha, offset, moving) = toast_motion(Duration::ZERO, Some(now - at));
            let (start_alpha, start_x) = self.exit_from.unwrap_or((1., 0.));
            let travel = if self.flung > 0. {
                (width + 32. - start_x).max(0.) * (1. - alpha.powi(3))
            } else {
                offset
            };
            return (start_alpha * alpha, start_x + travel, moving);
        }
        // A drag takes over from the entrance tween as soon as it crosses slop.
        if let Some(swipe) = self.swipe.filter(|s| s.dragging) {
            return (swipe.opacity(width), swipe.offset, false);
        }
        if let Some((at, from)) = self.settle {
            let elapsed = now - at;
            let t = (elapsed.as_secs_f32() / SETTLE.as_secs_f32()).min(1.);
            let start = self.release_alpha.unwrap_or_else(|| 1. - 0.6 * (from / width.max(1.)).clamp(0., 1.));
            return (start + (1. - start) * t, settle_offset(elapsed, from), t < 1.);
        }
        toast_motion(now - self.shown.unwrap(), None)
    }

    /// When a resting card leaves. The countdown waits while its upload runs
    /// and while a pointer holds the card.
    fn count_down(&mut self, entry: &Entry, now: Instant) -> Option<Instant> {
        let remaining = *self.remaining.get_or_insert(entry.timeout);
        let active = entry.progress.as_ref().is_some_and(|p| matches!(p.state, TransferState::Receiving));
        if self.leaving.is_some() {
            self.deadline = None;
        } else if active || self.hovered || self.swipe.is_some() {
            if let Some(d) = self.deadline.take() {
                self.remaining = Some(d.saturating_duration_since(now));
            }
        } else {
            return Some(*self.deadline.get_or_insert(now + remaining));
        }
        None
    }

    /// NotificationCard._release_drag: a swiped card leaves from where it
    /// is; another springs back.
    fn release(&mut self, width: f32, now: Instant) {
        self.finger = None;
        let Some(swipe) = self.swipe.take() else { return };
        self.release_alpha = Some(swipe.opacity(width));
        if swipe.swiped(width, now) {
            self.leaving = Some(now);
            self.flung = swipe.offset;
            self.exit_from = Some((swipe.opacity(width), swipe.offset));
        } else if swipe.dragging {
            self.settle = Some((now, swipe.offset));
        }
    }

    /// Cancels an active pointer or touch swipe without dismissing the card.
    fn cancel(&mut self, now: Instant) {
        self.finger = None;
        self.hovered = false;
        if let Some(swipe) = self.swipe.take().filter(|s| s.dragging) {
            self.release_alpha = None;
            self.settle = Some((now, swipe.offset));
        }
    }
}

/// Where a released card is on its way back.
fn settle_offset(since: Duration, from: f32) -> f32 {
    let t = (since.as_secs_f32() / SETTLE.as_secs_f32()).clamp(0., 1.);
    from * (1. - t).powi(3)
}

#[derive(Default)]
pub struct Toasts {
    disconnect_pending: bool,
    disconnect_card: Option<u64>,
    limit: Option<usize>,
    cards: VecDeque<Toast>,
    /// Each shown card's laid-out height, for restacking.
    heights: Rc<std::cell::RefCell<BTreeMap<u64, f32>>>,
    /// The shown cards' last laid-out extent, in window pixels.
    extent: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    wake: Option<(Instant, Task<()>)>,
}
impl Toasts {
    fn take_stopped_disconnect(&mut self, retrying: bool) -> bool {
        !retrying && std::mem::take(&mut self.disconnect_pending)
    }

    pub(super) fn clear_disconnect(&mut self) {
        self.disconnect_pending = false;
        if let Some(id) = self.disconnect_card.take() {
            self.withdraw(id);
        }
    }


    pub(super) fn awaiting_recovery(&self) -> bool { self.disconnect_pending }

    /// Clears in-progress toast touches/swipes on window blur so cards spring
    /// back, resume auto-dismiss, and stop capturing subsequent contacts.
    pub(super) fn cancel_touches(&mut self) {
        self.cancel_touches_at(Instant::now());
    }

    fn cancel_touches_at(&mut self, now: Instant) {
        for card in &mut self.cards {
            card.cancel(now);
        }
    }

    pub fn active(&self) -> bool {
        !self.cards.is_empty()
    }

    /// NotificationOverlay._updated: a card already showing restarts its
    /// countdown (NotificationCard.refresh); otherwise it joins the queue.
    pub fn show(&mut self, id: u64) {
        // A leaving card is not refreshed: the notice queues again.
        match self.cards.iter_mut().find(|card| card.id == id && card.leaving.is_none()) {
            Some(card) => {
                // The countdown starts again from the notice's timeout.
                card.remaining = None;
                card.deadline = None;
            }
            None => self.push(id),
        }
    }
    pub fn push(&mut self, id: u64) {
        self.cards.push_back(Toast { id, ..Default::default() });
        self.trim_waiting();
    }

    fn trim_waiting(&mut self) {
        let visible = self.limit.unwrap_or(3);
        while self.cards.len() > visible + 100 {
            self.cards.remove(visible);
        }
    }

    fn set_limit(&mut self, limit: usize) {
        if self.limit.replace(limit) == Some(limit) { return; }
        let mut index = 0;
        self.cards.retain_mut(|card| {
            index += 1;
            if index <= limit { return true; }
            if card.leaving.is_some() { return false; }
            if card.shown.is_some() {
                *card = Toast { id: card.id, ..Default::default() };
            }
            true
        });
        self.trim_waiting();
    }

    fn withdraw(&mut self, id: u64) {
        let now = Instant::now();
        self.cards.retain_mut(|card| card.id != id || card.fade(now));
    }
}

/// NotificationOverlay's tweens: a card fades in over 0.22 s while sliding
/// 32 pt in from the right over 0.28 s (cubic out), and leaves fading over
/// 0.2 s while sliding 36 pt out (cubic in). Returns (opacity, x offset)
/// and whether the card is still moving.
fn toast_motion(shown: Duration, leaving: Option<Duration>) -> (f32, f32, bool) {
    let out = |t: f32| 1. - (1. - t.clamp(0., 1.)).powi(3);
    if let Some(gone) = leaving {
        let t = (gone.as_secs_f32() / LEAVE.as_secs_f32()).clamp(0., 1.);
        let eased = t.powi(3);
        return (1. - t, 36. * eased, t < 1.);
    }
    let s = shown.as_secs_f32();
    (out(s / 0.22), 32. * (1. - out(s / 0.28)), s < 0.28)
}

const LEAVE: Duration = Duration::from_millis(200);
/// NotificationOverlay's restack tween (cubic out).
const RESTACK: Duration = Duration::from_millis(240);

/// How far below its place a lifted card still is, `since` into the tween.
fn lift_offset(since: Duration, distance: f32) -> f32 {
    let t = (since.as_secs_f32() / RESTACK.as_secs_f32()).clamp(0., 1.);
    distance * (1. - t).powi(3)
}

impl Toasts {
    /// Removes the cards that finished leaving; the cards below each one
    /// slide up into its room.
    fn drop_left(&mut self, now: Instant) {
        let heights = self.heights.borrow();
        let mut room = 0.;
        for card in &mut self.cards {
            if card.leaving.is_some_and(|l| now.duration_since(l) >= LEAVE) {
                room += heights.get(&card.id).copied().unwrap_or(0.) + 12.;
            } else if room > 0. {
                let remaining = card.lift.map_or(0., |(at, d)| lift_offset(now.duration_since(at), d));
                card.lift = Some((now, remaining + room));
            }
        }
        drop(heights);
        self.cards.retain(|c| c.leaving.is_none_or(|l| now.duration_since(l) < LEAVE));
    }

    /// Drops toasts whose history entry was cleared, evicted, or resolved
    /// (for instance when another window received an empty `storage_status`).
    fn retain_active_entries(&mut self, history: &History) {
        let now = Instant::now();
        self.cards.retain_mut(|card| {
            history
                .entries
                .iter()
                .rev()
                .find(|entry| entry.id == card.id)
                .is_some_and(|entry| !entry.resolved) || card.fade(now)
        });
    }
}

impl Desktop {
    pub fn notice_overlay(&mut self, win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let limit = (((f32::from(win.viewport_size().height) - 40.) / 200.) as usize).clamp(1, 3);
        self.toasts.set_limit(limit);
        if self.toasts.cards.is_empty() {
            self.toasts.wake = None;
            self.toasts.extent.set(None);
            return None;
        }
        let owner = cx.weak_entity();
        let history = cx.try_global::<History>()?;
        let now = Instant::now();
        // A timed-out card leaves first; it goes once its exit has played.
        for card in &mut self.toasts.cards {
            if card.leaving.is_none() && card.deadline.is_some_and(|d| d <= now) {
                card.leaving = card.deadline;
            }
        }
        self.toasts.drop_left(now);
        self.toasts.retain_active_entries(history);
        if self.toasts.cards.is_empty() {
            self.toasts.wake = None;
            self.toasts.extent.set(None);
            return None;
        }
        let card_width = f32::from((win.viewport_size().width - px(32.)).max(px(1.)).min(px(440.)));
        let mut shown_ids = Vec::new();
        let mut layer = div()
            .absolute()
            .top(px(24.))
            .right(px(16.))
            .w((win.viewport_size().width - px(32.))
                .max(px(1.))
                .min(px(440.)))
            .flex()
            .flex_col()
            .gap(px(12.));
        let mut next = None;
        let mut index = 0;
        while index < self.toasts.cards.len() {
            let toast = &mut self.toasts.cards[index];
            let id = toast.id;
            if index >= limit { break; }
            let leaving = toast.leaving.is_some();
            if !leaving || toast.visual.is_none() {
                toast.visual = history.entries.iter().rev().find(|e| e.id == id && !e.resolved).cloned();
            }
            let Some(entry) = toast.visual.take() else {
                self.toasts.cards.remove(index);
                continue;
            };
            toast.shown.get_or_insert(now);
            let (opacity, offset, moving) = toast.motion(now, card_width);
            if !leaving { toast.exit_from = Some((opacity, offset)); }
            let lift = toast.lift.map_or(0., |(at, distance)| lift_offset(now - at, distance));
            // Do not resume an entrance interrupted by a quick gesture.
            if toast.settle.is_some_and(|(at, _)| now - at >= SETTLE)
                && toast.shown.is_some_and(|at| now - at >= Duration::from_millis(280))
            {
                toast.settle = None;
            }
            if toast.lift.is_some_and(|(at, _)| now - at >= RESTACK) {
                toast.lift = None;
            }
            let moving = moving || lift > 0.;
            // A leaving card keeps frames coming until it is removed.
            if moving || toast.leaving.is_some() {
                win.request_animation_frame();
            }
            if let Some(deadline) = toast.count_down(&entry, now) {
                next = Some(next.map_or(deadline, |d: Instant| d.min(deadline)));
            }
            let card = self.notice_card(&entry, None, owner.clone(), !leaving);
            self.toasts.cards[index].visual = Some(entry);
            let card = card
                .relative()
                .left(px(offset))
                .top(px(lift))
                .opacity(opacity)
                .pr(px(46.))
                .id(("toast", id))
                .occlude()
                .on_hover(cx.listener(move |ui, &hover, _, cx| {
                    if let Some(t) = ui.toasts.cards.iter_mut().find(|t| t.id == id) {
                        t.hovered = hover;
                        cx.notify();
                    }
                }))
                // NotificationCard._gui_input: a press may drag the card away.
                .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                    if let Some(t) = ui.toasts.cards.iter_mut().find(|t| t.id == id && t.leaving.is_none() && t.finger.is_none()) {
                        t.swipe = Some(Swipe::new(f32::from(e.position.x), Instant::now()));
                        t.settle = None;
                        cx.notify();
                    }
                }))
                .child(toast_touch_target(id, card_width, owner.clone()))
                .child(
                    div()
                        .id(("dismiss-notice", id))
                        .role(Role::Button)
                        .aria_label(self.label("Dismiss"))
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .size(px(if self.touch.enabled { 44. } else { 30. }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child("×")
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            if let Some(t) = ui.toasts.cards.iter_mut().find(|t| t.id == id) {
                                t.leaving.get_or_insert_with(Instant::now);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        })),
                );
            shown_ids.push(id);
            layer = layer.child(card);
            index += 1;
        }
        if self.toasts.wake.as_ref().map(|(d, _)| *d) != next {
            self.toasts.wake = next.map(|d| {
                (
                    d,
                    cx.spawn(async move |ui, cx| {
                        cx.background_executor()
                            .timer(d.saturating_duration_since(Instant::now()))
                            .await;
                        let _ = ui.update(cx, |_, cx| cx.notify());
                    }),
                )
            });
        }
        // While a card is pressed, the pointer anywhere moves it and its
        // release ends the drag.
        if self.toasts.cards.iter().any(|t| t.swipe.is_some() && t.finger.is_none()) {
            let owner = owner.clone();
            layer = layer.child(
                canvas(|_, _, _| (), move |_, _, window, _| {
                    let moved = owner.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture { return; }
                        let _ = moved.update(cx, |ui, cx| ui.toast_swipe_moved(f32::from(e.position.x), e.pressed_button == Some(MouseButton::Left), card_width, cx));
                    });
                    let released = owner.clone();
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture || e.button != MouseButton::Left { return; }
                        let _ = released.update(cx, |ui, cx| ui.toast_swipe_released(card_width, cx));
                    });
                })
                .absolute()
                .size_0(),
            );
        }
        let heights = self.toasts.heights.clone();
        let extent = self.toasts.extent.clone();
        let layer = layer.on_children_prepainted(move |bounds, _, _| {
            let mut heights = heights.borrow_mut();
            heights.clear();
            let mut cards: Option<Bounds<Pixels>> = None;
            for (id, b) in shown_ids.iter().zip(bounds) {
                heights.insert(*id, f32::from(b.size.height));
                cards = Some(cards.map_or(b, |c| c.union(&b)));
            }
            extent.set(cards);
        });
        self.toasts.active().then_some(layer)
    }

    /// Whether a shown toast overlaps `bounds` (window pixels): a native text
    /// field there would take the toast's taps, so it yields them.
    pub(crate) fn notice_over(&self, bounds: Bounds<Pixels>) -> bool {
        self.toasts.active()
            && self.toasts.extent.get().is_some_and(|cards| !cards.intersect(&bounds).is_empty())
    }

    fn toast_swipe_moved(&mut self, x: f32, pressed: bool, width: f32, cx: &mut Context<Self>) {
        if !pressed {
            // The release went elsewhere.
            self.toast_swipe_released(width, cx);
            return;
        }
        let now = Instant::now();
        for card in self.toasts.cards.iter_mut().filter(|card| card.finger.is_none()) {
            if let Some(swipe) = card.swipe.as_mut() {
                let was = swipe.offset;
                swipe.follow(x, now);
                if swipe.offset != was {
                    cx.notify();
                }
            }
        }
    }

    /// NotificationCard._release_drag: swiped cards leave from where they
    /// are; the others spring back.
    fn toast_swipe_released(&mut self, width: f32, cx: &mut Context<Self>) {
        let now = Instant::now();
        for card in self.toasts.cards.iter_mut().filter(|card| card.finger.is_none()) {
            card.release(width, now);
        }
        cx.notify();
    }

    /// A finger on toast `id`: it drags the card like the mouse does. The
    /// first move past the slop takes the contact from GPUI's recognizer;
    /// until then a tap stays a click (the close button, Retry). Returns
    /// whether the contact is the card's.
    fn toast_touch(&mut self, id: u64, e: &TouchEvent, over: bool, width: f32, win: &Window, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let x = f32::from(e.position.x);
        let Some(card) = self.toasts.cards.iter_mut().find(|t| t.id == id) else { return false };
        if e.phase == TouchPhase::Started {
            if over && card.leaving.is_none() && card.swipe.is_none() {
                card.swipe = Some(Swipe::new(x, now));
                card.finger = Some((e.id, false));
                card.settle = None;
                cx.notify();
            }
            return false;
        }
        let Some((finger, claimed)) = card.finger.filter(|(finger, _)| *finger == e.id) else { return false };
        match e.phase {
            TouchPhase::Moved => {
                let Some(swipe) = card.swipe.as_mut() else { return false };
                let was = swipe.offset;
                swipe.follow(x, now);
                if swipe.offset != was {
                    cx.notify();
                }
                if swipe.dragging && !claimed {
                    card.finger = Some((finger, true));
                    win.cancel_touch(finger);
                }
                swipe.dragging
            }
            TouchPhase::Ended => {
                card.release(width, now);
                cx.notify();
                claimed
            }
            _ => {
                // Cancelled: the card goes back to its place.
                card.finger = None;
                if let Some(swipe) = card.swipe.take().filter(|s| s.dragging) {
                    card.settle = Some((now, swipe.offset));
                }
                cx.notify();
                claimed
            }
        }
    }
}

/// Raw contacts landing on toast `id`, for [`Desktop::toast_touch`].
fn toast_touch_target(id: u64, width: f32, owner: WeakEntity<Desktop>) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                let claimed = owner.update(cx, |ui, cx| ui.toast_touch(id, e, over, width, window, cx)).unwrap_or(false);
                if claimed {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

#[cfg(test)]
mod toast_tests {
    use super::{TOAST_TIMEOUT, Toasts};
    use std::time::{Duration, Instant};

    #[test]
    fn resize_requeues_with_full_timeout_and_preserves_the_hovered_card() {
        let mut cards = Toasts::default();
        let now = Instant::now();
        for id in 1..=3 {
            cards.push(id);
            let card = cards.cards.back_mut().unwrap();
            card.shown = Some(now);
            card.hovered = true;
            card.remaining = Some(Duration::from_secs(1));
        }
        cards.set_limit(1);
        assert!(cards.cards[0].hovered && cards.cards[0].remaining.is_some());
        cards.set_limit(3);
        for card in cards.cards.iter().skip(1) {
            assert!(!card.hovered && card.remaining.is_none() && card.shown.is_none());
        }
        cards.cards[1].leaving = Some(now);
        cards.set_limit(1);
        cards.set_limit(3);
        assert_eq!(cards.cards.iter().map(|card| card.id).collect::<Vec<_>>(), [1, 3]);
        for limit in 1..=3 {
            let mut cards = Toasts::default();
            cards.set_limit(limit);
            for id in 1..=104 { cards.push(id); }
            assert_eq!(cards.cards.len(), limit + 100);
            assert_eq!(cards.cards[limit - 1].id, limit as u64);
            assert_eq!(cards.cards[limit].id, 5);
        }
    }

    #[test]
    fn clearing_and_resolving_fade_only_the_visible_copy() {
        let mut history = super::History::default();
        let mut cards = Toasts::default();
        for id in 1..=3 {
            history.post("Notice", id.to_string());
            cards.push(id);
        }
        for (card, entry) in cards.cards.iter_mut().zip(&history.entries).take(2) {
            card.shown = Some(Instant::now());
            card.visual = Some(entry.clone());
        }
        history.entries[0].resolved = true;
        cards.retain_active_entries(&history);
        let started = cards.cards[0].leaving.unwrap();
        history.clear();
        cards.retain_active_entries(&history);
        assert_eq!(cards.cards.len(), 2);
        assert_eq!(cards.cards[0].leaving, Some(started));
        assert!(cards.cards.iter().all(|c| c.leaving.is_some() && c.visual.is_some()));
        cards.drop_left(Instant::now() + super::LEAVE);
        assert!(!cards.active());
    }

    #[test]
    fn clearing_the_history_removes_every_card_in_a_five_notice_burst() {
        use super::{History, Key};
        let mut history = History::default();
        let mut cards = Toasts::default();
        let mut ids = Vec::new();
        for n in 1..=5 {
            let id = history.post("Rename Pane", format!("pane {n}"));
            history.deliver(id, &mut cards, |entry| match &entry.key {
                Key::Message(title, body) => (title.to_string(), body.clone(), 0),
                _ => unreachable!(),
            });
            ids.push(id);
        }
        cards.retain_active_entries(&history);
        assert_eq!(history.entries.len(), 5);
        assert_eq!(cards.cards.iter().map(|c| c.id).collect::<Vec<_>>(), ids);
        history.clear();
        cards.retain_active_entries(&history);
        assert!(history.entries.is_empty() && !cards.active());
    }

    #[test]
    fn fifteen_disconnect_updates_keep_one_history_entry_and_card() {
        use super::{History, Key};
        let mut history = History::default();
        let mut cards = Toasts::default();
        let first = history.entry(Key::Disconnect, true).id;
        cards.show(first);
        for _ in 1..15 {
            let id = history.entry(Key::Disconnect, true).id;
            assert_eq!(id, first);
            cards.show(id);
        }
        assert_eq!(history.entries.len(), 1);
        assert_eq!(cards.cards.len(), 1);
        assert_eq!(cards.cards[0].id, first);
    }

    #[test]
    fn identical_active_toasts_share_a_count_until_dismissal() {
        use super::{History, Key, Level};
        let mut history = History::default();
        let mut cards = Toasts::default();
        let post = |history: &mut History, cards: &mut Toasts, level, body: &str| {
            let id = history.push_entry(Key::Notice(level, "Storage full", body.into())).id;
            history.deliver(id, cards, |e| match &e.key {
                Key::Notice(level, title, body) => (title.to_string(), body.render(str::to_owned), level.accent()),
                _ => unreachable!(),
            });
        };
        for _ in 0..4 { post(&mut history, &mut cards, Level::Warning, "space"); }
        assert_eq!(cards.cards.len(), 1);
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].count, 4);
        post(&mut history, &mut cards, Level::Warning, "quota");
        post(&mut history, &mut cards, Level::Error, "space");
        assert_eq!(cards.cards.len(), 3);
        cards.cards[0].leaving = Some(Instant::now());
        post(&mut history, &mut cards, Level::Warning, "space");
        assert_eq!(cards.cards.len(), 4);
    }

    #[test]
    fn retries_stay_quiet_and_recovery_clears_only_its_own_disconnect_notice() {
        let mut toasts = Toasts::default();
        toasts.disconnect_pending = true;
        for _ in 0..3 {
            assert!(!toasts.take_stopped_disconnect(true));
            assert!(toasts.awaiting_recovery());
            assert!(!toasts.active());
        }
        toasts.clear_disconnect();
        assert!(!toasts.take_stopped_disconnect(false));

        toasts.disconnect_pending = true;
        assert!(toasts.take_stopped_disconnect(false));
        assert!(!toasts.take_stopped_disconnect(false));
        toasts.show(1);
        toasts.show(2);
        toasts.disconnect_card = Some(2);
        toasts.clear_disconnect();
        assert_eq!(toasts.cards.iter().map(|card| card.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn cards_below_a_leaving_card_slide_up() {
        let mut toasts = Toasts::default();
        for id in [1, 2, 3] {
            toasts.push(id);
        }
        toasts.heights.borrow_mut().extend([(1, 100.), (2, 80.), (3, 60.)]);
        let now = Instant::now();
        toasts.cards[0].leaving = Some(now - Duration::from_millis(250));
        toasts.drop_left(now);
        assert_eq!(toasts.cards.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(toasts.cards[0].lift.map(|l| l.1), Some(112.));
        assert_eq!(super::lift_offset(Duration::from_millis(240), 112.), 0.);
        assert_eq!(super::lift_offset(Duration::ZERO, 112.), 112.);
    }

    #[test]
    fn early_swipes_and_mid_drag_clear_leave_from_the_current_pose() {
        let start = Instant::now();
        let at = start + Duration::from_millis(55);
        let mut history = super::History::default();
        history.post("Notice", "page".into());
        let mut card = super::Toast { shown: Some(start), visual: history.entries.pop_back(), ..Default::default() };
        let mut drag = super::Swipe::new(0., start);
        drag.follow(200., at);
        card.swipe = Some(drag);
        let (alpha, x, _) = card.motion(at, 440.);
        card.exit_from = Some((alpha, x));
        card.fade(at);
        let pose = card.motion(at, 440.);
        assert_eq!((pose.0, pose.1), (alpha, x));
        card.leaving = None;
        card.swipe = Some(drag);
        card.release(440., at);
        let pose = card.motion(at, 440.);
        assert_eq!((pose.0, pose.1), (alpha, x));
        let mid = card.motion(at + super::LEAVE / 2, 440.);
        assert!((mid.0 - alpha / 2.).abs() < 1e-5 && (mid.1 - 438.).abs() < 1e-5);
        let mut drag = super::Swipe::new(0., start);
        drag.follow(132., at);
        let mut card = super::Toast { shown: Some(start), swipe: Some(drag), ..Default::default() };
        let release = at + Duration::from_millis(150);
        card.release(440., release);
        let mid = card.motion(release + super::SETTLE / 2, 440.);
        assert!((mid.0 - 0.91).abs() < 1e-5 && (mid.1 - 16.5).abs() < 1e-5);
    }

    #[test]
    fn a_released_finger_tosses_the_card_or_puts_it_back() {
        let mut toasts = Toasts::default();
        toasts.push(1);
        toasts.push(2);
        let t = Instant::now();
        let mut far = super::Swipe::new(100., t);
        far.follow(300., t + Duration::from_millis(200));
        toasts.cards[0].swipe = Some(far);
        toasts.cards[0].finger = Some((gpui::TouchId(7), true));
        let mut short = super::Swipe::new(100., t);
        short.follow(130., t + Duration::from_millis(200));
        toasts.cards[1].swipe = Some(short);
        let later = t + Duration::from_millis(400);
        for card in &mut toasts.cards { card.shown = Some(t); }
        let held = [toasts.cards[0].motion(later, 440.), toasts.cards[1].motion(later, 440.)];
        toasts.cards[0].release(440., later);
        toasts.cards[1].release(440., later);
        for (card, (alpha, offset, _)) in toasts.cards.iter().zip(held) {
            let (released, start, _) = card.motion(later, 440.);
            assert!((alpha - released).abs() < 1e-5);
            assert_eq!(offset, start);
        }
        assert!(toasts.cards[0].motion(later + super::LEAVE, 440.).1 > 440.);
        let tossed = &toasts.cards[0];
        assert!(tossed.leaving == Some(later) && tossed.flung == 200. && tossed.finger.is_none() && tossed.swipe.is_none());
        let kept = &toasts.cards[1];
        assert!(kept.leaving.is_none() && kept.settle == Some((later, 30.)));
    }

    #[test]
    fn toasts_slide_in_and_out_like_reference() {
        let (opacity, offset, moving) = super::toast_motion(Duration::ZERO, None);
        assert_eq!((opacity, offset, moving), (0., 32., true));
        let (opacity, offset, moving) = super::toast_motion(Duration::from_millis(300), None);
        assert_eq!((opacity, offset, moving), (1., 0., false));
        let (opacity, offset, _) = super::toast_motion(Duration::from_secs(5), Some(Duration::from_millis(100)));
        assert!((opacity - 0.5).abs() < 1e-4 && (offset - 4.5).abs() < 1e-4);
        assert!(!super::toast_motion(Duration::from_secs(5), Some(Duration::from_millis(200))).2);
    }

    #[test]
    fn a_toast_swipes_away_right_and_springs_back_otherwise() {
        use super::{Swipe, settle_offset};
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut swipe = Swipe::new(100., t);
        swipe.follow(105., ms(10));
        assert!(!swipe.dragging, "a tap on the text stays a tap");
        swipe.follow(160., ms(400));
        assert_eq!(swipe.offset, 60.);
        assert!(!swipe.swiped(400., ms(700)), "short of 35% and slow: back");
        swipe.follow(260., ms(1000));
        assert!(swipe.swiped(400., ms(1500)), "past 35% of the card");
        assert!((swipe.opacity(400.) - 0.76).abs() < 1e-4);
        // A quick flick right swipes it from a short distance.
        let mut flick = Swipe::new(100., t);
        flick.follow(110., ms(5));
        flick.follow(130., ms(20));
        assert!(flick.flick > 900. && flick.swiped(400., ms(60)));
        assert!(!flick.swiped(400., ms(300)), "a flick that stopped is a hold");
        // Left resists.
        let mut left = Swipe::new(100., t);
        left.follow(0., ms(50));
        assert_eq!(left.offset, -20.);
        assert!(!left.swiped(400., ms(60)));
        assert_eq!(settle_offset(Duration::ZERO, 60.), 60.);
        assert_eq!(settle_offset(Duration::from_millis(220), 60.), 0.);
    }

    #[test]
    fn a_repeated_notice_restarts_its_countdown() {
        let mut toasts = Toasts::default();
        toasts.show(7);
        toasts.cards[0].deadline = Some(Instant::now() + Duration::from_secs(1));
        toasts.cards[0].remaining = Some(Duration::from_secs(1));
        toasts.show(7);
        assert_eq!(toasts.cards.len(), 1);
        assert!(toasts.cards[0].remaining.is_none() && toasts.cards[0].deadline.is_none());
    }

    #[test]
    fn notice_timeouts_are_clamped_like_reference() {
        assert_eq!(super::clamp_timeout(0.2), Duration::from_secs(1));
        assert_eq!(super::clamp_timeout(20.), Duration::from_secs(20));
        assert_eq!(super::clamp_timeout(600.), Duration::from_secs(60));
        assert_eq!(super::clamp_timeout(f32::NAN), TOAST_TIMEOUT);
    }

    #[test]
    fn unlock_outage_keeps_cleared_history_until_recovery_and_records_storage_immediately() {
        use super::{History, Key, PathBuf, StorageUpdate, storage_faults};
        use serde_json::json;

        let mut history = History::default();
        let mut toasts = Toasts::default();
        let server = PathBuf::from("/tmp/office/server.json");

        // During reconnect grace, a pending disconnect stays quiet.
        toasts.disconnect_pending = true;
        assert!(!toasts.take_stopped_disconnect(true));
        assert!(history.entries.is_empty());

        // A connected peer records a storage fault immediately, then resolves it.
        let StorageUpdate::Updated(storage_id) = history.update_storage(
            &server,
            "Office",
            storage_faults(&json!({"recovery": "full"})),
        ) else {
            panic!("storage fault must record immediately");
        };
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.update_storage(&server, "Office", vec![]), StorageUpdate::Cleared(storage_id));
        assert!(history.entries[0].resolved);

        // Recovery before grace expires leaves no disconnect row.
        toasts.clear_disconnect();
        assert!(!toasts.take_stopped_disconnect(false));
        assert_eq!(history.entries.len(), 1);

        // A persistent outage records once across refreshes and stays cleared after Clear.
        toasts.disconnect_pending = true;
        assert!(toasts.take_stopped_disconnect(false));
        let entry = history.entry(Key::Disconnect, true);
        entry.count += 1;
        assert_eq!(history.entries.len(), 2);
        assert_eq!(history.entries[1].count, 1);
        assert!(!toasts.take_stopped_disconnect(false));

        history.clear();
        assert!(history.entries.is_empty());
        assert!(!toasts.take_stopped_disconnect(false), "clearing history during an outage keeps it cleared");
        assert!(history.entries.is_empty());

        // A later disconnect after recovery records a new event.
        toasts.clear_disconnect();
        toasts.disconnect_pending = true;
        assert!(toasts.take_stopped_disconnect(false));
        let fresh = history.entry(Key::Disconnect, true);
        fresh.count += 1;
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].count, 1);
    }

    #[test]
    fn history_keeps_dismissed_literal_notices_and_rolls_over_at_1000() {
        use super::{History, Key, Level};
        use serde_json::json;

        let mut history = History::default();
        let mut cards = Toasts::default();
        let literal = "Server font download failed: ~/.config/nvim Ω %s [b]/init.lua";

        let id = history.post("Rename Pane", literal.into());
        assert_eq!(id, 1);
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.latest_message(), Some(("Rename Pane", literal)));
        history.deliver(id, &mut cards, |entry| match &entry.key {
            Key::Message(title, body) => (title.to_string(), body.clone(), 0x7aa2f7),
            _ => unreachable!(),
        });
        assert_eq!(cards.cards.len(), 1);
        // Dismissing the toast card leaves the literal notice in history.
        cards.cards.clear();
        assert_eq!(history.entries.len(), 1);
        assert!(history.contains(id));
        assert_eq!(history.latest_message(), Some(("Rename Pane", literal)));

        let notice_id = history
            .push_entry(Key::Notice(Level::Warning, "Rename Pane", literal.into()))
            .id;
        assert!(matches!(
            &history.entries.back().unwrap().key,
            Key::Notice(Level::Warning, "Rename Pane", body) if body.render(str::to_owned) == literal
        ));
        let mod_id = history
            .post_mod(&json!({"title": "Mod", "body": literal}))
            .expect("object mod notice should record");
        assert!(matches!(
            &history.entries.back().unwrap().key,
            Key::Plain(title, body) if title == "Mod" && body == literal
        ));
        assert_eq!((notice_id, mod_id), (2, 3));

        // Clearing history drops both entries and recorded event IDs.
        history.seen.insert("same-server-event");
        history.clear();
        assert!(history.entries.is_empty());
        assert!(history.seen.is_empty());

        // Bounded history retains the latest 1000 entries with monotonically increasing IDs.
        let mut bounded = History::default();
        bounded.seen.insert("startup");
        for index in 0..1002u64 {
            let posted = bounded.post("Notice", index.to_string());
            assert_eq!(posted, index + 1);
        }
        assert_eq!(bounded.entries.len(), 1000);
        assert!(!bounded.seen.insert("startup"));
        assert!(!bounded.contains(1) && !bounded.contains(2));
        assert!(bounded.contains(3) && bounded.contains(1002));
        assert_eq!(bounded.entries.front().unwrap().id, 3);
        assert!(matches!(
            &bounded.entries.front().unwrap().key,
            Key::Message("Notice", body) if body == "2"
        ));
        assert_eq!(bounded.entries.back().unwrap().id, 1002);
        assert!(matches!(
            &bounded.entries.back().unwrap().key,
            Key::Message("Notice", body) if body == "1001"
        ));
        assert_eq!(bounded.serial, 1002);

        let next = bounded.post("Notice", "1002".into());
        assert_eq!(next, 1003);
        assert_eq!(bounded.entries.len(), 1000);
        assert_eq!(bounded.entries.front().unwrap().id, 4);
        assert!(matches!(
            &bounded.entries.front().unwrap().key,
            Key::Message("Notice", body) if body == "3"
        ));
    }
}

/// NotificationCard._refresh_text: a toast shows at most 500 characters and
/// an ellipsis; the history card keeps the whole text.
fn toast_body(body: String) -> String {
    match body.char_indices().nth(500) {
        Some((cut, _)) => format!("{}…", &body[..cut]),
        None => body,
    }
}

#[cfg(test)]
mod toast_body_tests {
    #[test]
    fn long_toasts_are_cut_like_reference() {
        assert_eq!(super::toast_body("short".into()), "short");
        let long = "é".repeat(501);
        let cut = super::toast_body(long);
        assert_eq!(cut.chars().count(), 501);
        assert!(cut.ends_with('…'));
    }
}

/// The storage faults RemoteConnection keeps from `storage_status`.
fn storage_faults(status: &Value) -> Vec<(String, String)> {
    ["recovery", "layout", "checkpoint"]
        .into_iter()
        .filter_map(|key| {
            let fault = status[key].as_str().filter(|f| matches!(*f, "full" | "quota"))?;
            Some((key.to_owned(), fault.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod storage_tests {
    use serde_json::json;

    #[test]
    fn only_full_and_quota_faults_count() {
        let faults = super::storage_faults(&json!({"recovery": "full", "layout": "ok", "checkpoint": "quota", "other": "full"}));
        assert_eq!(faults, [("recovery".to_owned(), "full".to_owned()), ("checkpoint".to_owned(), "quota".to_owned())]);
        assert!(super::storage_faults(&json!(null)).is_empty());
    }

    #[test]
    fn closing_a_pane_fails_only_its_active_uploads() {
        use super::{History, Key, PathBuf, Progress, TransferState};
        let mut history = History::default();
        let desc = PathBuf::from("/tmp/server.json");
        let add = |history: &mut History, pane: u64, id: &str, state: TransferState| {
            let entry = history.push_entry(Key::Upload(desc.clone(), "$1".into(), pane, id.into()));
            entry.progress = Some(Progress {
                id: id.into(),
                name: "file.bin".into(),
                received: 10,
                total: 100,
                state,
            });
            entry.id
        };
        let active = add(&mut history, 7, "u1", TransferState::Receiving);
        let done = add(&mut history, 7, "u2", TransferState::Complete);
        let other = add(&mut history, 8, "u3", TransferState::Receiving);
        let failed = history.fail_uploads_for_pane(&desc, "$1", 7);
        assert_eq!(failed, vec![active]);
        assert!(matches!(history.uploaded("u1").unwrap().state, TransferState::Failed));
        assert!(matches!(history.uploaded("u2").unwrap().state, TransferState::Complete));
        assert!(matches!(history.uploaded("u3").unwrap().state, TransferState::Receiving));
        let _ = (done, other);
    }

    #[test]
    fn storage_faults_are_isolated_per_server_descriptor() {
        use super::{History, PathBuf, StorageUpdate};
        let mut history = History::default();
        let server_a = PathBuf::from("/tmp/a/server.json");
        let server_b = PathBuf::from("/tmp/b/server.json");
        let fault = vec![("recovery".into(), "full".into())];

        let StorageUpdate::Updated(id_a) = history.update_storage(&server_a, "host-a", fault.clone()) else {
            panic!("server A fault should create an entry");
        };
        // Server B connecting (empty faults) must not clear server A's fault.
        assert_eq!(history.update_storage(&server_b, "host-b", vec![]), StorageUpdate::Unchanged);
        assert!(!history.entries.iter().find(|e| e.id == id_a).unwrap().resolved);

        // Server B reporting the same fault creates its own distinct entry.
        let StorageUpdate::Updated(id_b) = history.update_storage(&server_b, "host-b", fault.clone()) else {
            panic!("server B fault should create its own entry");
        };
        assert_ne!(id_a, id_b);
        // Unchanged fault on server B is deduplicated.
        assert_eq!(history.update_storage(&server_b, "host-b", fault), StorageUpdate::Unchanged);

        // Clearing server B resolves only server B; server A stays open.
        assert_eq!(history.update_storage(&server_b, "host-b", vec![]), StorageUpdate::Cleared(id_b));
        assert!(!history.entries.iter().find(|e| e.id == id_a).unwrap().resolved);
        assert!(history.entries.iter().find(|e| e.id == id_b).unwrap().resolved);
    }

    #[test]
    fn failing_workspace_uploads_scopes_to_server_and_workspace() {
        use super::{History, Key, PathBuf, Progress, TransferState};
        let mut history = History::default();
        let ssh_a = PathBuf::from("/tmp/remote-a/server.json");
        let ssh_b = PathBuf::from("/tmp/remote-b/server.json");
        let add = |history: &mut History, path: &PathBuf, ws: &str, pane: u64, id: &str, state: TransferState| {
            let entry = history.push_entry(Key::Upload(path.clone(), ws.into(), pane, id.into()));
            entry.progress = Some(Progress {
                id: id.into(),
                name: "file.bin".into(),
                received: 5,
                total: 10,
                state,
            });
            entry.id
        };
        let target_a = add(&mut history, &ssh_a, "$1", 1, "u1", TransferState::Receiving);
        let done_a = add(&mut history, &ssh_a, "$1", 2, "u2", TransferState::Complete);
        let other_ws = add(&mut history, &ssh_a, "$2", 1, "u3", TransferState::Receiving);
        let other_srv = add(&mut history, &ssh_b, "$1", 1, "u4", TransferState::Receiving);
        let failed = history.fail_uploads_for_workspace(&ssh_a, "$1");
        assert_eq!(failed, vec![target_a]);
        assert!(matches!(history.uploaded("u1").unwrap().state, TransferState::Failed));
        assert!(matches!(history.uploaded("u2").unwrap().state, TransferState::Complete));
        assert!(matches!(history.uploaded("u3").unwrap().state, TransferState::Receiving));
        assert!(matches!(history.uploaded("u4").unwrap().state, TransferState::Receiving));
        let _ = (done_a, other_ws, other_srv);
    }

    #[test]
    fn storage_clearance_withdraws_toasts_across_windows_without_breaking_active_peers() {
        use super::{History, PathBuf, StorageUpdate, Toasts};
        let mut history = History::default();
        let mut window_a = Toasts::default();
        let server_a = PathBuf::from("/tmp/a/server.json");
        let fault = vec![("recovery".into(), "full".into())];

        let StorageUpdate::Updated(storage_id) = history.update_storage(&server_a, "host-a", fault.clone()) else {
            panic!("server A fault should create an entry");
        };
        window_a.show(storage_id);
        let msg_id = history.post("Servers", "other".into());
        window_a.push(msg_id);

        // A second window attaching to the same server must not clear the open notice.
        assert_eq!(history.resolve_storage_if_unconnected(&server_a, true), StorageUpdate::Unchanged);
        assert!(history.has_open_storage(&server_a));
        assert_eq!(history.update_storage(&server_a, "host-a", fault), StorageUpdate::Unchanged);
        window_a.retain_active_entries(&history);
        assert_eq!(window_a.cards.iter().map(|c| c.id).collect::<Vec<_>>(), [storage_id, msg_id]);

        // Another window receiving empty faults resolves the shared entry; window A withdraws its toast.
        assert_eq!(history.update_storage(&server_a, "host-a", vec![]), StorageUpdate::Cleared(storage_id));
        assert_eq!(history.update_storage(&server_a, "host-a", vec![]), StorageUpdate::Unchanged);
        window_a.retain_active_entries(&history);
        assert_eq!(window_a.cards.iter().map(|c| c.id).collect::<Vec<_>>(), [msg_id]);
    }

    #[test]
    fn disconnecting_last_window_resolves_only_its_server_storage_notice() {
        use super::{History, PathBuf, StorageUpdate, Toasts};
        let mut history = History::default();
        let mut window_a = Toasts::default();
        let server_a = PathBuf::from("/tmp/a/server.json");
        let server_b = PathBuf::from("/tmp/b/server.json");
        let fault = vec![("layout".into(), "quota".into())];

        let StorageUpdate::Updated(id_a) = history.update_storage(&server_a, "host-a", fault.clone()) else {
            panic!("server A fault should create an entry");
        };
        let StorageUpdate::Updated(id_b) = history.update_storage(&server_b, "host-b", fault) else {
            panic!("server B fault should create an entry");
        };
        window_a.show(id_a);
        let mut window_b = Toasts::default();
        window_b.show(id_b);

        // While another window remains connected to server A, keep Retry open.
        assert_eq!(history.resolve_storage_if_unconnected(&server_a, true), StorageUpdate::Unchanged);
        assert!(history.has_open_storage(&server_a));

        // Once no window remains connected to server A, resolve only server A and withdraw its toast.
        assert_eq!(history.resolve_storage_if_unconnected(&server_a, false), StorageUpdate::Cleared(id_a));
        assert!(!history.has_open_storage(&server_a));
        assert!(history.has_open_storage(&server_b));
        window_a.retain_active_entries(&history);
        assert!(window_a.cards.is_empty());
        window_b.retain_active_entries(&history);
        assert_eq!(window_b.cards.len(), 1);
        assert_eq!(window_b.cards[0].id, id_b);
    }

    #[test]
    fn storage_fault_partial_recovery_replacement_and_reopen_track_the_same_server() {
        use super::{History, Key, PathBuf, StorageUpdate, storage_faults};

        let mut history = History::default();
        let server = PathBuf::from("/tmp/office/server.json");

        let both = storage_faults(&json!({"checkpoint": "quota", "recovery": "full", "layout": null}));
        let StorageUpdate::Updated(id1) = history.update_storage(&server, "Office", both.clone()) else {
            panic!("initial storage fault should create an entry");
        };
        assert_eq!(history.update_storage(&server, "Office", both), StorageUpdate::Unchanged);
        assert_eq!(history.entries.len(), 1);
        assert!(history.entries[0].key == Key::Storage(server.clone()));
        assert_eq!(history.entries[0].servers, ["Office"]);
        assert_eq!(
            history.entries[0].faults,
            [("recovery".to_owned(), "full".to_owned()), ("checkpoint".to_owned(), "quota".to_owned())]
        );
        assert!(history.has_open_storage(&server));

        // Partial recovery clears only recovery and keeps checkpoint quota on the same entry.
        let remaining = storage_faults(&json!({"checkpoint": "quota", "recovery": null}));
        let StorageUpdate::Updated(id2) = history.update_storage(&server, "Office", remaining) else {
            panic!("partial recovery should update the existing entry");
        };
        assert_eq!(id2, id1);
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].faults, [("checkpoint".to_owned(), "quota".to_owned())]);
        assert!(!history.entries[0].resolved);

        // Switching to a different fault updates the same open notice in place.
        let replaced = storage_faults(&json!({"recovery": "full"}));
        let StorageUpdate::Updated(id3) = history.update_storage(&server, "Office", replaced) else {
            panic!("fault replacement should update the same entry");
        };
        assert_eq!(id3, id1);
        assert_eq!(history.entries.len(), 1);
        assert_eq!(history.entries[0].faults, [("recovery".to_owned(), "full".to_owned())]);
        assert!(history.has_open_storage(&server));

        // Full clearance resolves the notice and disables the open-storage retry state.
        assert_eq!(history.update_storage(&server, "Office", vec![]), StorageUpdate::Cleared(id1));
        assert!(history.entries[0].resolved);
        assert!(!history.has_open_storage(&server));

        // A later fault after resolution opens a fresh history entry.
        let StorageUpdate::Updated(id4) = history.update_storage(
            &server,
            "Office",
            storage_faults(&json!({"checkpoint": "quota"})),
        ) else {
            panic!("fault after clearance should open a new entry");
        };
        assert_ne!(id4, id1);
        assert_eq!(history.entries.len(), 2);
    }

    #[test]
    fn window_blur_cancels_toast_touches_and_springs_dragged_cards_back() {
        use super::Toasts;
        use std::time::{Duration, Instant};
        let mut toasts = Toasts::default();
        toasts.push(1);
        toasts.push(2);
        toasts.push(3);
        let t = Instant::now();

        // Card 1: dragged past slop with a claimed touch contact and hover set.
        let mut dragged = super::Swipe::new(100., t);
        dragged.follow(140., t + Duration::from_millis(80));
        assert!(dragged.dragging);
        toasts.cards[0].swipe = Some(dragged);
        toasts.cards[0].finger = Some((gpui::TouchId(0), true));
        toasts.cards[0].hovered = true;

        // Card 2: touched below slop, not yet dragging.
        toasts.cards[1].swipe = Some(super::Swipe::new(100., t));
        toasts.cards[1].finger = Some((gpui::TouchId(1), false));

        // Card 3: already dismissing.
        toasts.cards[2].leaving = Some(t);
        toasts.cards[2].flung = 200.;

        let blur_at = t + Duration::from_millis(120);
        toasts.cancel_touches_at(blur_at);

        let c0 = &toasts.cards[0];
        assert!(c0.finger.is_none() && c0.swipe.is_none() && !c0.hovered && c0.leaving.is_none());
        assert_eq!(c0.settle, Some((blur_at, 40.)));

        let c1 = &toasts.cards[1];
        assert!(c1.finger.is_none() && c1.swipe.is_none() && !c1.hovered && c1.leaving.is_none());
        assert!(c1.settle.is_none());

        let c2 = &toasts.cards[2];
        assert_eq!(c2.leaving, Some(t));
        assert_eq!(c2.flung, 200.);
        assert!(c2.settle.is_none());
    }
}
