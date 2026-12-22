//! Terminal programs' OSC 52 / OSC 5522 clipboard, routed by the server's
//! clipboard broker to this frontend (Godot's RemoteClient._remote_clipboard
//! and the terminal's remote_clipboard / answer_clipboard_read).
use base64::{Engine as _, engine::general_purpose::STANDARD};
use graffitty_protocol::clipboard::Operation;
use graffitty_terminal_core::clipboard_core::{self, Action, Data, Transfer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// What every server connection advertises (RemoteConnection's auth_start).
pub(crate) const FEATURES: [&str; 4] = ["bell", "session-switch-v1", "clipboard", "video-datagram-v1"];
/// RemoteClient._flush_clipboard_replies: 48 KiB per message.
const CHUNK: usize = 48 * 1024;
/// RemoteClient._clipboard_reply: queued replies past 128 MiB answer EBUSY.
const QUEUE_LIMIT: usize = 128 * 1024 * 1024;
const MAX_REPLIES: usize = 1024;
/// OSC 52 text is at most 1 MiB either way.
const MAX_TEXT: usize = 1024 * 1024;

/// `[terminal] clipboard_read` and `clipboard_write`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Policy {
    pub read: Read,
    pub write: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Read {
    Deny,
    Ask,
    Allow,
}
impl Default for Policy {
    fn default() -> Self {
        Self { read: Read::Ask, write: true }
    }
}

/// The system clipboard. Callers enforce the policy.
pub(crate) trait Native {
    fn primary_supported(&self) -> bool;
    fn text(&mut self, primary: bool) -> Option<String>;
    /// One MIME type; "." lists the available types.
    fn get(&mut self, primary: bool, mime: &str) -> Option<Vec<u8>>;
    fn write(&mut self, primary: bool, data: &Data) -> bool;
}

#[derive(Default)]
struct Pane {
    generation: i64,
    transfer: Transfer,
    /// The read waiting for consent: request id, OSC 52 selector, BEL.
    request: Option<(u64, u8, bool)>,
    /// An OSC 5522 read waiting for consent: primary, MIME types.
    extended_read: Option<(bool, Vec<String>)>,
    ticket: Option<u64>,
}

struct Reply {
    pane: u64,
    generation: i64,
    ticket: u64,
    data: Vec<u8>,
    offset: usize,
}

/// Per-window clipboard state: each pane's transfer and pending read, the
/// open consent dialog and the queue of chunked replies.
#[derive(Default)]
pub(crate) struct Clipboard {
    panes: HashMap<u64, Pane>,
    replies: VecDeque<Reply>,
    reply_bytes: usize,
    next_request: u64,
    /// The "Clipboard access" dialog: pane and request id.
    pub consent: Option<(u64, u64)>,
    /// The dialog's keyboard selection: Allow once, else Deny.
    pub allow_selected: bool,
    /// Whether a task is sending queued chunks.
    pub flushing: bool,
    /// Last measured window viewport size for responsive modal scaling.
    viewport: std::rc::Rc<std::cell::Cell<Option<gpui::Size<gpui::Pixels>>>>,
}

impl Clipboard {
    /// `clipboard_reset`, a generation change or a lost connection
    /// (generation -1): drops transfers, pending reads and their dialog.
    pub fn reset(&mut self, pane: u64, generation: i64) {
        self.remove_replies(|id| id == pane);
        let state = self.panes.entry(pane).or_default();
        *state = Pane { generation, ..Default::default() };
        if self.consent.is_some_and(|(p, _)| p == pane) {
            self.consent = None;
        }
    }

    fn remove_replies(&mut self, remove: impl Fn(u64) -> bool) {
        self.replies.retain(|reply| {
            if remove(reply.pane) {
                self.reply_bytes -= reply.data.len();
                false
            } else {
                true
            }
        });
    }

    pub fn retain_shown(&mut self, shown: impl Fn(u64) -> bool) {
        self.panes.retain(|id, _| shown(*id));
        self.remove_replies(|id| !shown(id));
        if self.consent.is_some_and(|(id, _)| !shown(id)) {
            self.consent = None;
        }
    }

    /// Forgets everything: the connection is gone (RemoteClient on disconnect).
    pub fn clear(&mut self) {
        *self = Self { next_request: self.next_request, flushing: self.flushing, ..Default::default() };
    }

    /// A `clipboard` or `clipboard_reset` message. Returns the pane whose
    /// consent dialog should open.
    pub fn receive(&mut self, message: &Value, policy: Policy, native: &mut dyn Native) -> Option<u64> {
        let pane = message["session"].as_u64()?;
        let generation = message["generation"].as_i64()?;
        if message["type"] == "clipboard_reset" {
            self.reset(pane, generation);
            return None;
        }
        let ticket = message["ticket"].as_u64()?;
        if self.panes.get(&pane).is_none_or(|p| p.generation != generation) {
            self.reset(pane, generation);
        }
        // Malformed operations are dropped, as the terminal's remote_clipboard.
        let operation: Operation = serde_json::from_value(message["operation"].clone()).ok()?;
        let state = self.panes.get_mut(&pane)?;
        let before = state.request.is_some();
        let data = operation_reply(state, operation, policy, native, &mut self.next_request);
        if !before && state.request.is_some() {
            state.ticket = Some(ticket);
            // TerminalIntegrationUI: a second request while a dialog is up is denied.
            if self.consent.is_some() {
                let shown = self.consent.replace((pane, state.request.unwrap().0));
                self.answer(false, native);
                self.consent = shown;
                return None;
            }
            self.consent = Some((pane, state.request.unwrap().0));
            return Some(pane);
        }
        self.queue(pane, generation, ticket, data);
        None
    }

    /// Allow once / Deny. Godot's answer_clipboard_read.
    pub fn answer(&mut self, allow: bool, native: &mut dyn Native) {
        let Some((pane, id)) = self.consent.take() else { return };
        let Some(state) = self.panes.get_mut(&pane) else { return };
        if state.request.is_none_or(|r| r.0 != id) {
            return;
        }
        let (_, selector, bel) = state.request.take().unwrap();
        let Some(ticket) = state.ticket.take() else { return };
        let reply = if let Some((primary, types)) = state.extended_read.take() {
            if allow {
                clipboard_core::read_with(&types, |mime| native.get(primary, mime))
            } else {
                clipboard_core::status("read", "EPERM")
            }
        } else if allow {
            text_reply(selector, bel, native)
        } else {
            String::new()
        };
        let generation = state.generation;
        self.queue(pane, generation, ticket, reply.into_bytes());
    }

    fn queue(&mut self, pane: u64, generation: i64, ticket: u64, mut data: Vec<u8>) {
        if self.panes.get(&pane).is_none_or(|p| p.generation != generation) {
            return;
        }
        // A saturated window also has to bound empty acknowledgments. The
        // broker expires unanswered tickets and resets their generation.
        if self.replies.len() >= MAX_REPLIES {
            return;
        }
        let available = QUEUE_LIMIT - self.reply_bytes;
        if data.len() > available {
            data = clipboard_core::status("read", "EBUSY").into_bytes();
            if data.len() > available { return; }
        }
        self.reply_bytes += data.len();
        self.replies.push_back(Reply { pane, generation, ticket, data, offset: 0 });
    }

    pub fn has_replies(&self) -> bool {
        !self.replies.is_empty()
    }

    /// The next `clipboard_reply` chunk; one goes out per frame. Replies of
    /// a replaced generation or a pane no longer `shown` are dropped.
    pub fn next_chunk(&mut self, shown: impl Fn(u64) -> bool) -> Option<Value> {
        loop {
            let reply = self.replies.front_mut()?;
            let live = self.panes.get(&reply.pane).is_some_and(|p| p.generation == reply.generation)
                && shown(reply.pane);
            if !live {
                let reply = self.replies.pop_front().unwrap();
                self.reply_bytes -= reply.data.len();
                continue;
            }
            let end = (reply.offset + CHUNK).min(reply.data.len());
            let done = end == reply.data.len();
            let message = json!({
                "type": "clipboard_reply",
                "session": reply.pane,
                "generation": reply.generation,
                "ticket": reply.ticket,
                "offset": reply.offset,
                "done": done,
                "data": STANDARD.encode(&reply.data[reply.offset..end]),
            });
            reply.offset = end;
            if done {
                let reply = self.replies.pop_front().unwrap();
                self.reply_bytes -= reply.data.len();
            }
            return Some(message);
        }
    }
}

/// Godot's Integration.clipboard_operation: the reply bytes; a read that
/// needs consent records its request and answers nothing yet.
fn operation_reply(state: &mut Pane, operation: Operation, policy: Policy, native: &mut dyn Native, next: &mut u64) -> Vec<u8> {
    let selectable = |selector: u8, native: &dyn Native| {
        matches!(selector, b'c' | b'p' | b's') && (selector == b'c' || native.primary_supported())
    };
    let mut request = |state: &mut Pane, selector: u8, bel: bool| {
        *next += 1;
        state.request = Some((*next, selector, bel));
    };
    match operation {
        Operation::Rich { packet } => {
            let primary_supported = native.primary_supported();
            match state.transfer.feed(&packet, policy.write, primary_supported) {
                Action::None => String::new(),
                Action::Reply(reply) => reply,
                Action::Write { primary, data } => {
                    clipboard_core::status("write", if native.write(primary, &data) { "DONE" } else { "EIO" })
                }
                Action::Read { primary, types } => {
                    if types == ["."] || policy.read == Read::Allow {
                        clipboard_core::read_with(&types, |mime| native.get(primary, mime))
                    } else if policy.read == Read::Deny {
                        clipboard_core::status("read", "EPERM")
                    } else if state.request.is_some() {
                        clipboard_core::status("read", "EBUSY")
                    } else {
                        request(state, if primary { b'p' } else { b'c' }, false);
                        state.extended_read = Some((primary, types));
                        String::new()
                    }
                }
            }
        }
        Operation::ReadText { selector, bel } => {
            if !selectable(selector, native) {
                String::new()
            } else if policy.read == Read::Allow {
                text_reply(selector, bel, native)
            } else {
                if policy.read == Read::Ask && state.request.is_none() {
                    request(state, selector, bel);
                }
                String::new()
            }
        }
        Operation::WriteText { selector, encoded } => {
            if policy.write && selectable(selector, native)
                && encoded.len() <= MAX_TEXT.div_ceil(3) * 4
                && let Ok(bytes) = STANDARD.decode(encoded)
                && bytes.len() <= MAX_TEXT
                && let Ok(text) = String::from_utf8(bytes)
            {
                let data = BTreeMap::from([("text/plain".to_owned(), std::sync::Arc::new(text.into_bytes()))]);
                native.write(selector != b'c', &data);
            }
            String::new()
        }
    }
    .into_bytes()
}

/// An OSC 52 reply carrying the clipboard's text, or nothing past 1 MiB.
fn text_reply(selector: u8, bel: bool, native: &mut dyn Native) -> String {
    if selector != b'c' && !native.primary_supported() {
        return String::new();
    }
    let text = native.text(selector != b'c').unwrap_or_default();
    if text.len() > MAX_TEXT {
        return String::new();
    }
    format!("\x1b]52;{};{}{}", selector as char, STANDARD.encode(text.as_bytes()), if bel { "\x07" } else { "\x1b\\" })
}

/// GPUI's clipboard; on macOS every MIME type through the shared pasteboard
/// provider, as Godot's clipboard adapter.
pub(crate) struct System<'a>(pub &'a mut gpui::App);
impl Native for System<'_> {
    fn primary_supported(&self) -> bool {
        cfg!(any(target_os = "linux", target_os = "freebsd"))
    }
    fn text(&mut self, primary: bool) -> Option<String> {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if primary {
            return self.0.read_from_primary().and_then(|item| item.text());
        }
        let _ = primary;
        self.0.read_from_clipboard().and_then(|item| item.text())
    }
    fn get(&mut self, primary: bool, mime: &str) -> Option<Vec<u8>> {
        #[cfg(target_os = "macos")]
        if !primary {
            return graffitty_platform::clipboard_macos::get(mime);
        }
        #[cfg(target_os = "windows")]
        if !primary {
            return graffitty_platform::clipboard_windows::get(mime);
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(bytes) = graffitty_platform::clipboard_linux::get(primary, mime) {
            return Some(bytes);
        }
        #[cfg(target_os = "ios")]
        if !primary {
            return graffitty_platform::clipboard_ios::get(mime);
        }
        #[cfg(target_os = "android")]
        if !primary {
            return gpui_mobile::android::graffitty::read_clipboard_mime(mime);
        }
        match mime {
            "." => Some(b"text/plain".to_vec()),
            "text/plain" => self.text(primary).map(String::into_bytes),
            _ => None,
        }
    }
    fn write(&mut self, primary: bool, data: &Data) -> bool {
        #[cfg(target_os = "macos")]
        if !primary {
            return graffitty_platform::clipboard_macos::write(data);
        }
        #[cfg(target_os = "windows")]
        if !primary {
            return graffitty_platform::clipboard_windows::write(data);
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if graffitty_platform::clipboard_linux::write(primary, data) {
            return true;
        }
        #[cfg(target_os = "ios")]
        if !primary {
            return graffitty_platform::clipboard_ios::write(data);
        }
        #[cfg(target_os = "android")]
        if !primary {
            return gpui_mobile::android::graffitty::write_clipboard_rich(data);
        }
        let Some(text) = data.get("text/plain").and_then(|s| std::str::from_utf8(s).ok()) else {
            return false;
        };
        let item = gpui::ClipboardItem::new_string(text.to_owned());
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if primary {
            self.0.write_to_primary(item);
            return true;
        }
        let _ = primary;
        self.0.write_to_clipboard(item);
        true
    }
}

/// The window's side: messages in, the consent dialog, replies out.
mod desktop {
    use super::*;
    use crate::Desktop;
    use gpui::{Context, Div, InteractiveElement, ParentElement, StatefulInteractiveElement, Styled, canvas, div, px, rgba, size};

    impl Desktop {
        fn clipboard_policy(&self) -> Policy {
            use graffitty_client_config::config::ClipboardRead;
            let terminal = self.settings.settings.terminal.as_ref();
            Policy {
                read: match terminal.and_then(|t| t.clipboard_read) {
                    Some(ClipboardRead::Deny) => Read::Deny,
                    Some(ClipboardRead::Allow) => Read::Allow,
                    _ => Read::Ask,
                },
                write: terminal.and_then(|t| t.clipboard_write).unwrap_or(true),
            }
        }

        /// RemoteClient._remote_clipboard, for panes this window shows.
        pub(crate) fn remote_clipboard(&mut self, message: &Value, cx: &mut Context<Self>) {
            if message["session"].as_u64().is_none_or(|id| !self.subscribed.contains(&graffitty_protocol::SessionId(id))) {
                return;
            }
            let policy = self.clipboard_policy();
            if self.osc_clipboard.receive(message, policy, &mut System(cx)).is_some() {
                // AcceptDialog focuses its OK button.
                self.osc_clipboard.allow_selected = true;
            }
            self.flush_clipboard(cx);
        }

        pub(crate) fn answer_clipboard(&mut self, allow: bool, cx: &mut Context<Self>) {
            self.osc_clipboard.answer(allow, &mut System(cx));
            self.flush_clipboard(cx);
            cx.notify();
        }

        /// One `clipboard_reply` chunk per frame until the queue is empty.
        fn flush_clipboard(&mut self, cx: &mut Context<Self>) {
            if self.osc_clipboard.flushing || !self.osc_clipboard.has_replies() {
                return;
            }
            self.osc_clipboard.flushing = true;
            cx.spawn(async move |ui, cx| {
                loop {
                    let more = ui.update(cx, |ui, _| {
                        if ui.workspace_media_ready() {
                            let metadata = &ui.metadata;
                            let transferred = &ui.transferred_panes;
                            if let Some(chunk) = ui
                                .osc_clipboard
                                .next_chunk(|id| metadata.contains_key(&id) && !transferred.contains(&id))
                            {
                                match ui.connection.client.request_async(chunk) {
                                    Ok(ticket) => ui.requests.push((ticket, None)),
                                    Err(error) => ui.messages.record(error.to_string()),
                                }
                            }
                        }
                        let more = ui.osc_clipboard.has_replies();
                        ui.osc_clipboard.flushing = more;
                        more
                    });
                    if !matches!(more, Ok(true)) {
                        break;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                }
            })
            .detach();
        }

        /// Escape denies, Tab and arrows move between the buttons, Enter
        /// presses the selected one.
        pub(crate) fn clipboard_consent_key(&mut self, key: &str, cx: &mut Context<Self>) {
            match key {
                "escape" => self.answer_clipboard(false, cx),
                "tab" | "left" | "right" => self.osc_clipboard.allow_selected = !self.osc_clipboard.allow_selected,
                "enter" | "space" => {
                    let allow = self.osc_clipboard.allow_selected;
                    self.answer_clipboard(allow, cx);
                }
                _ => {}
            }
            cx.notify();
        }

        /// TerminalIntegrationUI._clipboard_read_requested: "Clipboard
        /// access" over a 32 % black shade, Allow once / Deny.
        pub(crate) fn clipboard_consent_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
            let (pane, _) = self.osc_clipboard.consent?;
            let title = self.metadata.get(&pane).and_then(|m| m["title"].as_str()).unwrap_or_default();
            let identity: String = format!("t{pane}: {title}").chars().take(200).collect();
            let message = self.label("%s requests clipboard access.\nAllow this request?").replace("%s", &identity);
            let allow = self.osc_clipboard.allow_selected;
            let viewport = self.osc_clipboard.viewport.get().or_else(|| {
                self.resize_anchor.map(|(dims, ..)| size(px(dims[0]), px(dims[1])))
            });
            let scale = viewport.map_or(1., |v| crate::rename::chrome::fit_scale(v, [460., 220.]));
            let measure = self.osc_clipboard.viewport.clone();
            Some(
                crate::rename::chrome::backdrop()
                    .bg(rgba(0x00000052))
                    .occlude()
                    .child(
                        canvas(
                            move |_, window, _| {
                                let current = window.viewport_size();
                                if measure.replace(Some(current)) != Some(current) {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        crate::rename::chrome::panel_scaled(scale)
                            .id("clipboard-consent")
                            .w(px(460. * scale))
                            .max_w_full()
                            .max_h_full()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(12. * scale))
                            .child(crate::rename::chrome::title(self.label("Clipboard access")))
                            .child(div().whitespace_normal().child(message))
                            .child(
                                crate::rename::chrome::actions()
                                    .child(
                                        crate::rename::chrome::button_scaled("clipboard-deny", self.label("Deny"), true, !allow, scale)
                                            .on_click(cx.listener(|ui, _, _, cx| ui.answer_clipboard(false, cx))),
                                    )
                                    .child(
                                        crate::rename::chrome::button_scaled("clipboard-allow", self.label("Allow once"), true, allow, scale)
                                            .on_click(cx.listener(|ui, _, _, cx| ui.answer_clipboard(true, cx))),
                                    ),
                            ),
                    ),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        text: String,
        data: Data,
    }
    impl Native for Fake {
        fn primary_supported(&self) -> bool {
            false
        }
        fn text(&mut self, _: bool) -> Option<String> {
            Some(self.text.clone())
        }
        fn get(&mut self, _: bool, mime: &str) -> Option<Vec<u8>> {
            match mime {
                "." => Some(b"text/plain".to_vec()),
                "text/plain" => Some(self.text.clone().into_bytes()),
                _ => None,
            }
        }
        fn write(&mut self, _: bool, data: &Data) -> bool {
            self.data = data.clone();
            self.text = String::from_utf8(data["text/plain"].to_vec()).unwrap();
            true
        }
    }
    fn message(ticket: u64, operation: Value) -> Value {
        json!({"type":"clipboard","session":7,"generation":3,"ticket":ticket,"operation":operation})
    }
    fn decoded(chunk: &Value) -> Vec<u8> {
        STANDARD.decode(chunk["data"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn osc52_write_copies_and_answers_with_an_empty_reply() {
        let (mut clip, mut native) = (Clipboard::default(), Fake::default());
        let write = json!({"kind":"write_text","selector":99,"encoded":STANDARD.encode("yank")});
        assert_eq!(clip.receive(&message(1, write.clone()), Policy::default(), &mut native), None);
        assert_eq!(native.text, "yank");
        let chunk = clip.next_chunk(|_| true).unwrap();
        assert_eq!((chunk["ticket"].as_u64(), chunk["done"].as_bool(), chunk["data"].as_str()), (Some(1), Some(true), Some("")));
        assert!(clip.next_chunk(|_| true).is_none());
        // clipboard_write = false ignores the write.
        native.text = "kept".into();
        clip.receive(&message(2, write), Policy { write: false, ..Policy::default() }, &mut native);
        assert_eq!(native.text, "kept");
    }

    #[test]
    fn asked_read_waits_for_consent_and_one_dialog_at_a_time() {
        let (mut clip, mut native) = (Clipboard::default(), Fake { text: "secret".into(), ..Default::default() });
        let read = json!({"kind":"read_text","selector":99,"bel":true});
        assert_eq!(clip.receive(&message(1, read.clone()), Policy::default(), &mut native), Some(7));
        assert!(!clip.has_replies());
        clip.answer(true, &mut native);
        assert_eq!(decoded(&clip.next_chunk(|_| true).unwrap()), format!("\x1b]52;c;{}\x07", STANDARD.encode("secret")).into_bytes());
        // Deny answers an empty reply.
        clip.receive(&message(2, read.clone()), Policy::default(), &mut native);
        clip.answer(false, &mut native);
        assert!(decoded(&clip.next_chunk(|_| true).unwrap()).is_empty());
        // Allowed reads never ask; denied reads answer nothing.
        let allow = Policy { read: Read::Allow, write: true };
        assert_eq!(clip.receive(&message(3, read.clone()), allow, &mut native), None);
        assert!(!decoded(&clip.next_chunk(|_| true).unwrap()).is_empty());
        clip.receive(&message(4, read), Policy { read: Read::Deny, write: true }, &mut native);
        assert!(decoded(&clip.next_chunk(|_| true).unwrap()).is_empty());
    }

    #[test]
    fn reset_closes_the_dialog_and_drops_stale_replies() {
        let (mut clip, mut native) = (Clipboard::default(), Fake::default());
        let read = json!({"kind":"read_text","selector":99,"bel":false});
        clip.receive(&message(1, read), Policy::default(), &mut native);
        assert!(clip.consent.is_some());
        clip.receive(&json!({"type":"clipboard_reset","session":7,"generation":4}), Policy::default(), &mut native);
        assert!(clip.consent.is_none());
        let write = json!({"kind":"write_text","selector":99,"encoded":""});
        clip.receive(&json!({"type":"clipboard","session":7,"generation":4,"ticket":2,"operation":write}), Policy::default(), &mut native);
        clip.reset(7, 5);
        assert!(clip.next_chunk(|_| true).is_none());
    }

    #[test]
    fn unsubscribing_discards_only_the_departing_panes_state() {
        let (mut clip, mut native) = (Clipboard::default(), Fake::default());
        clip.receive(&message(1, json!({"kind":"read_text","selector":99,"bel":true})), Policy::default(), &mut native);
        let generation = clip.panes[&7].generation;
        clip.queue(7, generation, 2, vec![1; 30]);
        clip.reset(8, 4);
        clip.queue(8, 4, 3, vec![2; 20]);
        clip.retain_shown(|id| id == 8);
        assert!(clip.consent.is_none());
        assert!(!clip.panes.contains_key(&7));
        assert_eq!(clip.reply_bytes, 20);
        assert_eq!(decoded(&clip.next_chunk(|_| true).unwrap()), vec![2; 20]);
        assert_eq!(clip.reply_bytes, 0);
    }

    #[test]
    fn empty_acknowledgments_obey_the_reply_count_limit() {
        let mut clip = Clipboard::default();
        clip.reset(7, 4);
        for ticket in 0..MAX_REPLIES as u64 + 1 {
            clip.queue(7, 4, ticket, Vec::new());
        }
        assert_eq!(clip.replies.len(), MAX_REPLIES);
        clip.next_chunk(|_| true).unwrap();
        clip.queue(7, 4, 9999, vec![1]);
        assert_eq!(clip.replies.back().unwrap().ticket, 9999);
    }

    #[test]
    fn large_rich_reads_go_out_in_48_kib_chunks() {
        let (mut clip, mut native) = (Clipboard::default(), Fake { text: "x".repeat(100 * 1024), ..Default::default() });
        let types = STANDARD.encode("text/plain");
        let read = json!({"kind":"rich","packet":format!("type=read;{types}")});
        clip.receive(&message(1, read), Policy { read: Read::Allow, write: true }, &mut native);
        let mut whole = Vec::new();
        let mut offsets = Vec::new();
        while let Some(chunk) = clip.next_chunk(|_| true) {
            offsets.push(chunk["offset"].as_u64().unwrap());
            whole.extend(decoded(&chunk));
        }
        assert_eq!(&offsets[..2], &[0, 48 * 1024]);
        assert!(String::from_utf8(whole).unwrap().starts_with("\x1b]5522;type=read:status=OK"));
    }
}
