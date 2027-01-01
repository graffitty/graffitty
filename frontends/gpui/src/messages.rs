use crate::elastic::Elastic;
use super::*;
use std::collections::VecDeque;

pub(super) const HISTORY_LIMIT: usize = 200;
/// Identical reports closer together than this extend the newest entry
/// instead of adding another (a request retried every frame).
const REPEAT_WINDOW: std::time::Duration = std::time::Duration::from_secs(2);

/// One Graffitty Diagnostics entry: its kind, text and the code that reported
/// it.
#[derive(Clone)]
pub(super) struct Entry {
    seq: u64,
    warning: bool,
    message: String,
    file: &'static str,
    line: u32,
}

/// App-wide message history, shared across every desktop window via a GPUI
/// `Global`.
#[derive(Default)]
pub(super) struct SharedMessages {
    entries: VecDeque<Entry>,
    next_seq: u64,
    /// Newest entry dismissed in any window: the others close theirs too.
    dismissed_seq: u64,
    /// Counts dismissals: one may close a history without any new entry.
    dismissals: u64,
}
impl Global for SharedMessages {}

#[derive(Default)]
pub(super) struct Messages {
    entries: VecDeque<Entry>,
    /// Entries recorded since the last `sync_shared` into `SharedMessages`.
    pending: VecDeque<Entry>,
    /// Last `SharedMessages.next_seq` mirrored into `entries`.
    synced_seq: u64,
    /// True after this window's first `sync_shared` advanced `dismissed_seq`
    /// past pre-existing `SharedMessages` entries.
    shared_initialized: bool,
    /// Local sequence counter for provisional / unit-test entries.
    local_seq: u64,
    /// Newest entry sequence dismissed in this window (`DiagnosticPanel.dismissed_entry`).
    dismissed_seq: u64,
    /// A dismissal here that `SharedMessages` has yet to learn.
    dismissed: bool,
    /// Last `SharedMessages.dismissals` this window followed.
    seen_dismissals: u64,
    /// `DiagnosticPanel.showing_history`: show all entries until dismissed.
    showing_history: bool,
    /// Newest entry sequence `message-history` already scrolled to (`follow_end`).
    last_scrolled_seq: std::cell::Cell<u64>,
    /// The panel's SelectableText.
    pub(super) view: crate::selectable::Selectable,
    /// The text dialog's SelectableText.
    pub(super) dialog_view: crate::selectable::Selectable,
    /// The notification or delivery text selected last.
    pub(super) recent: crate::selectable::Recent,
    /// The open Copy / Select All menu: its view and window position.
    pub(super) menu: Option<(crate::selectable::TextView, Point<Pixels>)>,
    /// Set once the server connection broke: every later send fails the same
    /// way, so, not per failed request.
    server_lost: bool,
    /// The open text dialog: the Graffitty log or Info.
    pub(super) dialog: Option<TextDialog>,
    /// When this window last reported the newest entry's text. Kept out of
    /// `Entry` so a history merge cannot reset it.
    repeated_at: Option<std::time::Instant>,
}

/// An AcceptDialog of read-only, selectable text (GE-13) with OK.
pub(super) struct TextDialog {
    /// The catalog title.
    title: &'static str,
    text: String,
    /// The log opens 640×360 at its end; Info fits its text.
    log: bool,
    /// Whether the initial scroll-to-bottom (log) or scroll-to-top (info) ran.
    scrolled_initial: std::cell::Cell<bool>,
    /// Where focus returns once the dialog closes.
    restore: Option<FocusHandle>,
}

/// An error that means the server connection itself is gone.
pub(super) fn is_disconnect(error: &anyhow::Error) -> bool {
    // A WebSocket reset or close (a phone dropping a backgrounded app's
    // socket) is a lost link, as a reset TCP connection is.
    graffitty_client_core::transport::interrupted_login(error) || error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|err| {
            matches!(
                err.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::NotConnected
            )
        })
    })
}

impl Messages {
    /// Every recorded message, for test scripts: an unexpected one fails a run.
    #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
    pub(super) fn test_entries(&self) -> Vec<serde_json::Value> {
        self.entries
            .iter()
            .map(|e| serde_json::json!({ "seq": e.seq, "warning": e.warning, "text": e.message, "file": e.file, "line": e.line }))
            .collect()
    }

    pub(super) fn server_lost(&self) -> bool {
        self.server_lost
    }

    /// Records the loss once and drops every later message from dead-socket sends.
    #[track_caller]
    pub(super) fn lose_server(&mut self, message: Option<String>) {
        if !self.server_lost {
            if let Some(message) = message {
                self.record(message);
            }
            self.server_lost = true;
        }
    }

    /// A new connection is up: later failures are news again.
    pub(super) fn restore_server(&mut self) {
        self.server_lost = false;
    }

    /// An error. The log also has the file and line.
    #[track_caller]
    pub(super) fn record(&mut self, message: String) {
        self.push(false, message, std::panic::Location::caller());
    }

    /// A warning.
    #[track_caller]
    pub(super) fn warn(&mut self, message: String) {
        self.push(true, message, std::panic::Location::caller());
    }

    /// Flushes locally recorded messages into the app-wide `SharedMessages`
    /// global and pulls entries recorded by other windows.
    pub(super) fn sync_shared(&mut self, cx: &mut App) {
        if self.merge_history(cx.default_global::<SharedMessages>()) {
            cx.defer(|cx| cx.refresh_windows());
        }
    }

    fn merge_history(&mut self, shared: &mut SharedMessages) -> bool {
        let pending = std::mem::take(&mut self.pending);
        let pushed = !pending.is_empty();
        let (prior_seq, latest_seq, snapshot) = {
            let prior = shared.next_seq;
            for mut entry in pending {
                // Preserve sequence gaps for entries aged out before this flush.
                entry.seq = prior + (entry.seq - self.synced_seq);
                shared.next_seq = entry.seq;
                if shared.entries.len() == HISTORY_LIMIT {
                    shared.entries.pop_front();
                }
                shared.entries.push_back(entry);
            }
            let latest = shared.next_seq;
            let snapshot = (pushed || self.synced_seq != latest).then(|| shared.entries.clone());
            (prior, latest, snapshot)
        };
        if pushed && self.dismissed_seq > self.synced_seq {
            // A local dismissal may fall in the middle of this batch.
            self.dismissed_seq = prior_seq + (self.dismissed_seq - self.synced_seq);
        }
        let dismissed = std::mem::take(&mut self.dismissed);
        if dismissed {
            shared.dismissed_seq = shared.dismissed_seq.max(self.dismissed_seq);
            shared.dismissals += 1;
        }
        if std::mem::replace(&mut self.seen_dismissals, shared.dismissals) != shared.dismissals && !dismissed && self.showing_history {
            self.showing_history = false;
            self.last_scrolled_seq.set(0);
            self.view.clear();
            self.clear_menu_for(|view| view == crate::selectable::TextView::Messages);
        }
        self.dismissed_seq = self.dismissed_seq.max(shared.dismissed_seq);
        if !self.shared_initialized {
            self.shared_initialized = true;
            // New windows start dismissed past historical entries so they do not
            // pop up messages already dismissed in older windows.
            self.dismissed_seq = self.dismissed_seq.max(prior_seq);
        }
        if let Some(entries) = snapshot {
            let grew = latest_seq > self.synced_seq;
            self.entries = entries;
            self.synced_seq = latest_seq;
            self.local_seq = latest_seq;
            if grew {
                self.view.clear();
                if self.menu.is_some_and(|(view, _)| view == crate::selectable::TextView::Messages) {
                    self.menu = None;
                }
            }
        }
        pushed || dismissed
    }

    fn push(&mut self, warning: bool, message: String, at: &'static std::panic::Location<'static>) {
        self.push_at(warning, message, at, std::time::Instant::now());
    }

    fn push_at(&mut self, warning: bool, message: String, at: &'static std::panic::Location<'static>, now: std::time::Instant) {
        if self.server_lost {
            return;
        }
        // A rapid repeat of the newest visible entry (same kind, text and
        // reporting line) is already on screen. Any other entry in between,
        // a dismissal or a pause longer than REPEAT_WINDOW shows it again.
        let repeat = self.entries.back().is_some_and(|last| {
            last.warning == warning && last.message == message && last.file == at.file() && last.line == at.line()
                && (self.showing_history || last.seq > self.dismissed_seq)
        }) && self.repeated_at.is_some_and(|then| now.saturating_duration_since(then) < REPEAT_WINDOW);
        self.repeated_at = Some(now);
        if repeat {
            return;
        }
        // Open log shows what Messages shows.
        eprintln!("{}: {message} ({}:{})", if warning { "Warning" } else { "Error" }, at.file(), at.line());
        self.local_seq = self.local_seq.max(self.synced_seq) + 1;
        let entry = Entry {
            seq: self.local_seq,
            warning,
            message,
            file: at.file(),
            line: at.line(),
        };
        if self.entries.len() == HISTORY_LIMIT {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        if self.pending.len() == HISTORY_LIMIT {
            self.pending.pop_front();
        }
        self.pending.push_back(entry);
        // New text replaces the view's text, which drops its selection.
        self.view.clear();
        if self.menu.is_some_and(|(view, _)| view == crate::selectable::TextView::Messages) {
            self.menu = None;
        }
    }

    fn visible(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        let show_all = self.showing_history;
        let dismissed = self.dismissed_seq;
        self.entries
            .iter()
            .filter(move |entry| show_all || entry.seq > dismissed)
    }

    #[cfg(test)]
    pub(super) fn latest(&self) -> Option<&String> {
        self.entries.back().map(|entry| &entry.message)
    }

    pub(super) fn clear_menu_for(
        &mut self,
        predicate: impl FnOnce(crate::selectable::TextView) -> bool,
    ) {
        if self.menu.is_some_and(|(view, _)| predicate(view)) {
            self.menu = None;
        }
    }

    pub(super) fn dismiss(&mut self) {
        self.dismissed_seq = self.entries.back().map_or(self.synced_seq, |entry| entry.seq);
        self.dismissed = true;
        self.showing_history = false;
        self.last_scrolled_seq.set(0);
        self.view.clear();
        self.clear_menu_for(|view| view == crate::selectable::TextView::Messages);
    }

    pub(super) fn is_open(&self) -> bool {
        self.showing_history || self.visible().next().is_some()
    }

    pub(super) fn toggle(&mut self) {
        if self.is_open() {
            self.dismiss();
        } else {
            self.showing_history = true;
            self.last_scrolled_seq.set(0);
        }
    }
}

/// DiagnosticPanel text: each entry as "Error: message" (or "Warning: …"),
/// entries separated by a blank line, oldest first. Translates catalog
/// messages on render.
fn panel_text<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    error: &str,
    warning: &str,
    translate: &dyn Fn(&str) -> String,
) -> String {
    entries
        .map(|entry| {
            let kind = if entry.warning { warning } else { error };
            format!("{kind}: {}", localized(&entry.message, translate))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A catalog message, or the server's terminal limit, whose numbers and
/// session names the catalog cannot hold.
fn localized(message: &str, translate: &dyn Fn(&str) -> String) -> String {
    const LIMIT: &str = "Terminal limit reached (%s). Close terminals or sessions you no longer need. Most used: %s";
    let mut parts = LIMIT.split("%s");
    let mut part = || parts.next().unwrap_or_default();
    let values = message.strip_prefix(part()).and_then(|rest| rest.split_once(part()));
    match values {
        Some((used, sessions)) => translate(LIMIT).replacen("%s", used, 1).replacen("%s", sessions, 1),
        None => translate(message),
    }
}

impl Desktop {
    /// Visible messages formatted as displayed in the Messages panel.
    pub(super) fn messages_panel_text(&self) -> String {
        panel_text(
            self.messages.visible(),
            &self.label("Error"),
            &self.label("Warning"),
            &|source| self.label(source),
        )
    }

    /// Copies the Messages selection, or all visible messages when none is selected.
    pub(super) fn copy_messages(&self, cx: &mut Context<Self>) {
        let text = self.messages_panel_text();
        self.copy_selectable(crate::selectable::TextView::Messages, &text, cx);
    }

    /// Selects all visible messages in the Messages panel.
    pub(super) fn select_all_messages(&mut self, cx: &mut Context<Self>) {
        let text = self.messages_panel_text();
        self.messages.view.select_all(&text);
        cx.notify();
    }

    /// DiagnosticPanel inside the "Graffitty messages" dock panel: #ffd6d6
    /// text beside the stacked "Open log" and "Dismiss" actions; a compact
    /// dock keeps only the text (DiagnosticPanel.set_compact).
    pub(super) fn messages_body(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let newest = self.messages.visible().next_back().map(|entry| entry.seq).unwrap_or(0);
        if newest != 0 && self.messages.last_scrolled_seq.replace(newest) != newest {
            // DiagnosticPanel._ready: messages.follow_end = true.
            self.lists.get("message-history", false).handle().scroll_to_bottom();
        }
        let text = self.messages_panel_text();
        let rows = div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(
                self.selectable_text(crate::selectable::TextView::Messages, "message-history", text, cx)
                    .size_full()
                    .overflow_y_scroll()
                    .elastic_y(&self.lists.get("message-history", false))
                    .text_color(rgb(0xffd6d6))
                    .whitespace_normal(),
            )
            .child(crate::elastic::bar(self.lists.get("message-history", false)));
        let action = |id: &'static str, label: &str, button: crate::dock::PressButton, cx: &mut Context<Self>| {
            div()
                .id(id)
                .relative()
                .cursor_pointer()
                .px_2()
                .py_0p5()
                .rounded(px(4.))
                .bg(rgb(0x2a2d35))
                .hover(|s| s.bg(rgb(0x363a44)))
                // A held finger shows the hover look; GPUI's hover ignores touch.
                .when(self.docks.button_pressed(button), |s| s.bg(rgb(0x363a44)))
                .text_center()
                // The touch layout: 80×48 action buttons.
                .when(self.touch.enabled, |d| d.min_w(px(80.)).h(px(48.)).flex().items_center().justify_center())
                .child(self.label(label))
                .child(self.button_touch_target(button, cx))
        };
        let open_log = action("open-log", "Open log", crate::dock::PressButton::OpenLog, cx).on_click(cx.listener(|ui, _, window, cx| {
            ui.open_text_dialog("Graffitty log", crate::app_log::read(1 << 20), true, window, cx);
        }));
        let dismiss = action("dismiss-messages", "Dismiss", crate::dock::PressButton::DismissMessages, cx).on_click(cx.listener(|ui, _, window, cx| {
            ui.messages.dismiss();
            if window.window_handle() == ui.host_window {
                ui.focus.focus(window, cx);
            }
            cx.notify();
        }));
        div()
            .flex()
            .items_stretch()
            .size_full()
            .flex_1()
            .min_h_0()
            .px(px(6.))
            .py(px(2.))
            .gap(px(8.))
            .when(!compact, |body| {
                body.on_mouse_down(MouseButton::Left, cx.listener(|ui, _, win, cx| {
                    win.focus(&ui.message_focus, cx);
                }))
            })
            .child(rows)
            .when(!compact, |body| body.child(div().flex().flex_col().justify_start().gap(px(4.)).child(open_log).child(dismiss)))
    }

    /// Opens a text dialog over the window, focused so the copy shortcut,
    /// Escape and Enter reach it.
    pub(super) fn open_text_dialog(&mut self, title: &'static str, text: String, log: bool, window: &mut Window, cx: &mut Context<Self>) {
        let restore = match self.messages.dialog.take() {
            Some(dialog) => dialog.restore,
            None => window.focused(cx),
        };
        self.messages.menu = None;
        self.messages.dialog = Some(TextDialog {
            title,
            text,
            log,
            scrolled_initial: std::cell::Cell::new(false),
            restore,
        });
        self.messages.dialog_view.clear();
        window.focus(&self.log_focus, cx);
        cx.notify();
    }

    pub(super) fn close_text_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.messages.dialog.take() else { return };
        if let Some(restore) = dialog.restore {
            window.focus(&restore, cx);
        } else {
            window.blur(cx);
        }
        self.messages.dialog_view.clear();
        self.messages.menu = None;
        cx.notify();
    }

    /// Info: AboutDialog's build report, selectable, with OK.
    pub(super) fn show_about(&mut self, cx: &mut Context<Self>) {
        let report = self.about_report();
        let (owner, ui) = (self.host_window, cx.entity());
        // The command runs inside the window's update; the dialog takes focus after it.
        cx.defer(move |cx| {
            let _ = owner.update(cx, |_, window, cx| {
                ui.update(cx, |ui, cx| ui.open_text_dialog("About Graffitty", report, false, window, cx));
            });
        });
    }

    fn about_report(&self) -> String {
        about_report(&|source| self.label(source))
    }

    /// The open text dialog: DiagnosticPanel.open_log (an
    /// AcceptDialog titled "Graffitty log", 640×360 but at most three
    /// quarters of the window, scrolled to the end) or Info's narrow
    /// AboutDialog.
    pub(super) fn log_viewer(&self, win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let dialog = self.messages.dialog.as_ref()?;
        let viewport = win.viewport_size();
        let (w, h) = if dialog.log {
            (px(640.).min(viewport.width * 0.75), px(360.).min(viewport.height * 0.75))
        } else {
            let (w, h) = about_size(f32::from(viewport.width), f32::from(viewport.height));
            (px(w), px(h))
        };
        let scroll = if dialog.log { "graffitty-log" } else { "about-text" };
        let list = self.lists.get(scroll, false);
        if !dialog.scrolled_initial.replace(true) {
            if dialog.log {
                list.handle().scroll_to_bottom();
            } else {
                list.rest_at_start();
            }
        }
        if !dialog.log {
            list.dialog_frame(win);
        }
        let scale = crate::rename::chrome::fit_scale(viewport, [f32::from(w) + 24., f32::from(h) + 100.]);
        let text = div()
            .relative()
            .w(w * scale)
            .h(h * scale)
            .child(
                self.selectable_text(crate::selectable::TextView::Dialog, scroll, dialog.text.clone(), cx)
                    .size_full()
                    .when(dialog.log, |text| text.font_family(crate::pane_header::TITLE_FONT))
                    .overflow_y_scroll()
                    .elastic_y(&list)
                    .text_color(rgb(0xeeeeee))
                    .whitespace_normal(),
            )
            .child(crate::elastic::bar(list));
        Some(
            crate::rename::chrome::backdrop()
                .occlude()
                .bg(rgba(0x00000060))
                .on_key_down(cx.listener(|ui, e: &KeyDownEvent, window, cx| {
                    // AcceptDialog: Escape, Enter and Android Back close it like OK.
                    if log_viewer_close_key(&e.keystroke.key, e.is_held, &mut ui.held) {
                        ui.close_text_dialog(window, cx);
                    }
                    cx.stop_propagation();
                }))
                .on_key_up(cx.listener(|ui, e: &KeyUpEvent, _, cx| {
                    ui.held.remove(&e.keystroke.key);
                    cx.stop_propagation();
                }))
                .child(
                    crate::rename::chrome::panel_scaled(scale)
                        .flex()
                        .flex_col()
                        .gap(px(12. * scale))
                        .child(crate::rename::chrome::title(self.label(dialog.title)))
                        .child(text)
                        .child(
                            crate::rename::chrome::actions().child(
                                crate::rename::chrome::button_scaled("close-log", self.label("OK"), true, false, scale)
                                    .on_click(cx.listener(|ui, _, window, cx| ui.close_text_dialog(window, cx))),
                            ),
                        ),
                ),
        )
    }
}

/// AcceptDialog closes on a fresh Escape, Enter or Android Back press;
/// repeats are ignored so holding Enter in the command palette does not
/// dismiss About immediately, and desktop close keys are recorded in `held`
/// so trailing repeats do not leak to the restored workspace pane.
fn log_viewer_close_key(
    key: &str,
    is_held: bool,
    held: &mut std::collections::HashSet<String>,
) -> bool {
    if is_held {
        return false;
    }
    if matches!(key, "escape" | "enter") {
        held.insert(key.to_owned());
        true
    } else {
        key == gpui::MOBILE_BACK_KEY
    }
}

/// AboutDialog.present: the report area, narrow like a system About box
/// (hashes wrap at any width): 320×240 inside 85% of the window, less the
/// dialog's 40×100 chrome, never under 120×80.
pub(crate) fn about_size(width: f32, height: f32) -> (f32, f32) {
    let room = (width * 0.85, height * 0.85);
    (320f32.min((room.0 - 40.).max(120.)), 240f32.min((room.1 - 100.).max(80.)))
}

/// BuildInfo.report's catalog templates for this frontend; phones bundle no
/// Chromium, so theirs has no CEF line.
const ABOUT_REPORT: &str = "Graffitty: %s\nGit revision: %s\n\nFrontend: %s\n\nChromium: %s\nCEF build: %s\n\nPlatform: %s (%s)";
const PHONE_REPORT: &str = "Graffitty: %s\nGit revision: %s\n\nFrontend: %s\n\nChromium: %s\n\nPlatform: %s (%s)";

/// BuildInfo.report: versions, the Chromium build beside the app, and the
/// platform. A phone's pages run in the connected computer's Chromium.
pub(crate) fn about_report(label: &dyn Fn(&str) -> String) -> String {
    let unknown = label("Unknown");
    let phone = cfg!(any(target_os = "android", target_os = "ios"));
    // Only the Mac app bundles Chromium with its build metadata.
    #[cfg(target_os = "macos")]
    let metadata: Option<Value> = graffitty_platform::chromium_host::executable()
        .ok()
        .and_then(|host| std::fs::read(host.parent()?.join("../Resources/build-info.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    // BuildInfo.report elsewhere: build-info.json beside the host.
    #[cfg(not(target_os = "macos"))]
    let metadata: Option<Value> = (!phone)
        .then(chromium_host)
        .flatten()
        .and_then(|host| std::fs::read(host.parent()?.join("build-info.json")).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let field = |key: &str| metadata.as_ref().and_then(|info| info[key].as_str()).filter(|text| !text.is_empty()).map(str::to_owned);
    let platform = match std::env::consts::OS {
        "macos" => "macOS",
        "ios" => "iOS",
        "android" => "Android",
        "windows" => "Windows",
        _ => "Linux",
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    let revision = option_env!("GRAFFITTY_GIT_REVISION").map_or_else(|| unknown.clone(), str::to_owned);
    let mut values = vec![env!("GRAFFITTY_VERSION").to_owned(), revision, "GPUI".to_owned()];
    if phone {
        values.push(label("Not included (runs on the connected computer)"));
    } else {
        values.push(field("chromium").unwrap_or_else(|| label("Unknown (chromium build metadata unavailable)")));
        values.push(field("cef").unwrap_or_else(|| unknown.clone()));
    }
    values.extend([platform.to_owned(), arch.to_owned()]);
    let template = label(if phone { PHONE_REPORT } else { ABOUT_REPORT });
    let mut parts = template.split("%s");
    let mut report = parts.next().unwrap_or_default().to_string();
    for (value, suffix) in values.iter().zip(parts) {
        report.push_str(value);
        report.push_str(suffix);
    }
    report
}

/// executables.chromium off macOS: GRAFFITTY_CHROMIUM_HOST, else the host
/// a `chromium-host-path.txt` (in `dist/` or the folder itself) names, in
/// the folders above this executable.
#[cfg(not(target_os = "macos"))]
fn chromium_host() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("GRAFFITTY_CHROMIUM_HOST") {
        return Some(path.into());
    }
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).take(5).flat_map(|root| [root.join("dist"), root.to_path_buf()]).find_map(|dir| {
        let relative = std::fs::read_to_string(dir.join("chromium-host-path.txt")).ok()?;
        let relative = std::path::Path::new(relative.trim());
        let safe = relative.is_relative() && !relative.components().any(|c| c == std::path::Component::ParentDir);
        let host = dir.join(relative);
        (safe && host.is_file()).then_some(host)
    })
}

#[cfg(test)]
mod lost_server_tests {
    use super::Messages;

    #[test]
    fn empty_history_opens_only_on_request() {
        let mut messages = Messages::default();
        assert!(!messages.is_open());
        messages.toggle();
        assert!(messages.is_open());
        assert_eq!(super::panel_text(messages.visible(), "", "", &str::to_owned), "");
        messages.toggle();
        assert!(!messages.is_open());
        messages.record("old".into());
        messages.dismiss();
        messages.record("new".into());
        assert_eq!(messages.visible().count(), 1);
        messages.toggle();
        assert!(!messages.is_open());
        messages.toggle();
        assert_eq!(messages.visible().count(), 2);
        messages.toggle();
        assert!(!messages.is_open());
        messages.toggle();
        assert_eq!(messages.visible().next().unwrap().message, "old");
    }

    #[test]
    fn deferred_history_keeps_the_tail_and_preserves_dismissal_across_windows() {
        let mut shared = super::SharedMessages::default();
        let mut background = Messages::default();
        for n in 0..1000 {
            background.record(n.to_string());
        }
        background.dismiss();
        background.record("new".into());
        assert_eq!(background.pending.len(), super::HISTORY_LIMIT);

        let mut foreground = Messages::default();
        foreground.record("other window".into());
        foreground.merge_history(&mut shared);
        background.merge_history(&mut shared);
        assert_eq!(shared.entries.len(), super::HISTORY_LIMIT);
        assert_eq!(shared.entries.front().unwrap().message, "801");
        assert_eq!(background.visible().count(), 1);
        assert_eq!(background.visible().next().unwrap().message, "new");
        foreground.merge_history(&mut shared);
        assert_eq!(foreground.latest().unwrap(), "new");
    }

    #[test]
    fn a_lost_server_is_reported_once() {
        let mut messages = Messages::default();
        messages.record("first".into());
        messages.lose_server(Some("Bad frame".into()));
        for _ in 0..50 {
            messages.record("Broken pipe (os error 32)".into());
            messages.lose_server(Some("Broken pipe (os error 32)".into()));
        }
        assert_eq!(messages.entries.len(), 2);
        assert!(messages.server_lost());
    }

    #[test]
    fn rapid_identical_reports_keep_one_entry_and_later_distinct_ones() {
        use std::time::{Duration, Instant};
        let (mut messages, mut shared) = (Messages::default(), super::SharedMessages::default());
        let (at, start) = (std::panic::Location::caller(), Instant::now());
        let flood = "Session is not in this workspace";
        for n in 0..50 {
            messages.push_at(false, flood.into(), at, start + Duration::from_millis(100 * n));
            if n == 10 {
                messages.merge_history(&mut shared);
            }
        }
        messages.merge_history(&mut shared);
        assert_eq!(shared.entries.len(), 1, "a steady flood stays one entry across flushes");
        let first = messages.visible().next().unwrap();
        assert!(!first.warning && first.message == flood && first.line == at.line());

        // Severity, text and reporting line each keep entries apart.
        let later = start + Duration::from_secs(5);
        messages.push_at(true, flood.into(), at, later);
        messages.record(flood.into());
        messages.push_at(false, "Unknown pane".into(), at, later);
        messages.push_at(false, flood.into(), at, later);
        assert_eq!(messages.visible().count(), 5);

        // A pause or a dismissal shows the same report again.
        messages.push_at(false, flood.into(), at, later + Duration::from_secs(2));
        assert_eq!(messages.visible().count(), 6);
        messages.dismiss();
        messages.push_at(false, flood.into(), at, later + Duration::from_millis(2100));
        assert_eq!(messages.visible().map(|e| e.message.as_str()).collect::<Vec<_>>(), [flood]);
        messages.merge_history(&mut shared);
        assert_eq!(shared.entries.len(), 7);
    }

    #[test]
    fn broken_pipes_count_as_a_lost_server() {
        let pipe = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
        assert!(super::is_disconnect(&pipe));
        assert!(super::is_disconnect(&pipe.context("sending a resize")));
        assert!(!super::is_disconnect(&anyhow::anyhow!("Unknown pane")));
    }

    #[test]
    fn disconnect_classification_covers_all_transport_resets_and_keeps_other_errors() {
        use std::io::{Error, ErrorKind};

        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::UnexpectedEof,
            ErrorKind::BrokenPipe,
            ErrorKind::ConnectionAborted,
            ErrorKind::NotConnected,
            ErrorKind::ConnectionRefused,
            ErrorKind::TimedOut,
            ErrorKind::WouldBlock,
        ] {
            let err = anyhow::Error::from(Error::from(kind));
            assert!(super::is_disconnect(&err), "{kind:?} should count as disconnect");
            assert!(
                super::is_disconnect(&err.context("polling session socket")),
                "wrapped {kind:?} should count as disconnect"
            );
        }

        for kind in [
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidInput,
            ErrorKind::NotFound,
            ErrorKind::AlreadyExists,
        ] {
            let err = anyhow::Error::from(Error::from(kind));
            assert!(!super::is_disconnect(&err), "{kind:?} must not be suppressed as disconnect");
            assert!(
                !super::is_disconnect(&err.context("updating socket option")),
                "wrapped {kind:?} must not be suppressed as disconnect"
            );
        }

        let incompatible = anyhow::Error::from(
            graffitty_client_core::transport::IncompatibleProtocol {
                server: "1".into(),
                app: 2,
            },
        );
        assert!(!super::is_disconnect(&incompatible));

        // Once a ConnectionReset marks the server lost, further reset chatter does not pile up.
        let mut messages = Messages::default();
        messages.lose_server(Some("Connection reset by peer".into()));
        for _ in 0..10 {
            messages.record("Connection reset by peer".into());
            messages.warn("set_tcp_no_delay_enabled failed".into());
        }
        assert_eq!(messages.entries.len(), 1);
    }

    #[test]
    fn new_windows_start_dismissed_past_prior_history_and_trimming_keeps_new_entries_open() {
        let mut shared = super::SharedMessages::default();
        let mut primary = Messages::default();
        primary.record("pre-existing error".into());
        primary.merge_history(&mut shared);
        primary.dismiss();
        assert!(!primary.is_open());
        // Shared history retains entries even after immediate dismissal in the reporting window.
        assert_eq!(shared.entries.len(), 1);
        assert_eq!(shared.entries.back().unwrap().message, "pre-existing error");

        // A freshly opened second window starts dismissed past pre-existing history,
        // but can still inspect the full history via toggle.
        let mut secondary = Messages::default();
        secondary.merge_history(&mut shared);
        assert!(!secondary.is_open());
        assert_eq!(secondary.visible().count(), 0);
        secondary.toggle();
        assert!(secondary.is_open());
        assert_eq!(
            secondary.visible().map(|e| e.message.as_str()).collect::<Vec<_>>(),
            ["pre-existing error"]
        );
        secondary.toggle();
        assert!(!secondary.is_open());

        // A subsequent report opens the second window with only the new entry.
        primary.record("later error".into());
        primary.merge_history(&mut shared);
        secondary.merge_history(&mut shared);
        assert!(secondary.is_open());
        assert_eq!(
            secondary.visible().map(|e| e.message.as_str()).collect::<Vec<_>>(),
            ["later error"]
        );

        // Trimming past HISTORY_LIMIT after a dismissal still leaves post-trim entries open.
        primary.dismiss();
        for n in 0..(super::HISTORY_LIMIT + 5) {
            secondary.record(format!("after-trim-{n}"));
        }
        secondary.merge_history(&mut shared);
        primary.merge_history(&mut shared);
        assert!(primary.is_open());
        assert_eq!(primary.visible().count(), super::HISTORY_LIMIT);
        assert_eq!(
            primary.visible().next_back().unwrap().message,
            format!("after-trim-{}", super::HISTORY_LIMIT + 4)
        );
    }

    #[test]
    fn dismissing_in_one_window_dismisses_in_every_window_until_something_new() {
        let mut shared = super::SharedMessages::default();
        let (mut first, mut second) = (Messages::default(), Messages::default());
        first.merge_history(&mut shared);
        second.merge_history(&mut shared);
        first.record("one".into());
        first.merge_history(&mut shared);
        second.merge_history(&mut shared);
        assert!(first.is_open() && second.is_open());
        second.dismiss();
        assert!(second.merge_history(&mut shared), "the other windows draw again");
        first.merge_history(&mut shared);
        assert!(!first.is_open() && !second.is_open());
        // A window that opens later must not dismiss what the others show.
        second.record("two".into());
        second.merge_history(&mut shared);
        Messages::default().merge_history(&mut shared);
        first.merge_history(&mut shared);
        assert!(first.is_open() && second.is_open());
        assert_eq!(first.visible().count(), 1);
        // The history closes too, though no entry is newly dismissed.
        first.dismiss();
        first.merge_history(&mut shared);
        second.merge_history(&mut shared);
        first.toggle();
        second.toggle();
        assert!(first.is_open() && second.is_open());
        second.dismiss();
        second.merge_history(&mut shared);
        first.merge_history(&mut shared);
        assert!(!first.is_open() && !second.is_open());
        // An earlier dismissal does not close a history opened after it.
        first.toggle();
        first.merge_history(&mut shared);
        assert!(first.is_open());
    }

    #[test]
    fn a_new_connection_reports_failures_again() {
        let mut messages = Messages::default();
        messages.lose_server(None);
        assert!(messages.entries.is_empty());
        messages.restore_server();
        assert!(!messages.server_lost());
        messages.lose_server(Some("Bad frame".into()));
        assert_eq!(messages.entries.len(), 1);
    }

    #[test]
    fn panel_text_groups_entries_like_reference() {
        let mut messages = Messages::default();
        messages.record("first".into());
        messages.warn("second".into());
        assert_eq!(
            super::panel_text(messages.visible(), "Error", "Warning", &|s| s.to_owned()),
            "Error: first\n\nWarning: second"
        );
    }

    #[test]
    fn the_terminal_limit_keeps_its_numbers_and_sessions_when_translated() {
        let korean = |text: &str| if text.starts_with("Terminal limit") { "한도(%s) 가장 많은 세션: %s".into() } else { text.to_owned() };
        let message = "Terminal limit reached (9/9). Close terminals or sessions you no longer need. Most used: work $3: 5 (detached)";
        assert_eq!(super::localized(message, &korean), "한도(9/9) 가장 많은 세션: work $3: 5 (detached)");
        assert_eq!(super::localized("Other", &korean), "Other");
    }

    #[test]
    fn visible_korean_warning_text_excludes_dismissed_entries() {
        let mut messages = Messages::default();
        messages.record("이전 오류".into());
        messages.dismiss();
        messages.warn("설정 경고".into());
        let text = super::panel_text(messages.visible(), "오류", "경고", &|s| s.to_owned());
        assert_eq!(text, "경고: 설정 경고");
        assert_eq!(messages.view.copy_text(&text), text);
    }

    #[test]
    fn dismiss_clears_messages_text_menu_without_clearing_other_views() {
        use crate::selectable::TextView;
        use gpui::{point, px};

        let at = point(px(12.), px(24.));
        let mut messages = Messages::default();
        messages.record("error".into());
        messages.menu = Some((TextView::Messages, at));
        messages.dismiss();
        assert_eq!(messages.menu, None);

        messages.toggle();
        messages.menu = Some((TextView::Messages, at));
        messages.toggle();
        assert!(!messages.is_open());
        assert_eq!(messages.menu, None);

        messages.menu = Some((TextView::Notice(42), at));
        messages.dismiss();
        assert_eq!(messages.menu, Some((TextView::Notice(42), at)));
    }

    #[test]
    fn local_dismiss_stays_closed_until_new_or_trimmed_entries_arrive() {
        let mut messages = Messages::default();
        messages.record("Old failure".into());
        assert!(messages.is_open());
        messages.dismiss();
        assert!(!messages.is_open() && messages.visible().count() == 0);

        for i in 0..=super::HISTORY_LIMIT {
            messages.record(format!("After trimming {i}"));
        }
        assert!(messages.is_open());
        assert_eq!(messages.visible().count(), super::HISTORY_LIMIT);
        assert_eq!(messages.visible().next().unwrap().message, "After trimming 1");
        assert_eq!(
            messages.visible().next_back().unwrap().message,
            format!("After trimming {}", super::HISTORY_LIMIT)
        );
    }
}

#[cfg(test)]
mod about_tests {
    use super::about_size;

    #[test]
    fn about_is_narrow_and_shrinks_to_the_window() {
        assert_eq!(about_size(1600., 1000.), (320., 240.));
        assert_eq!(about_size(360., 300.), (266., 155.));
        assert_eq!(about_size(100., 100.), (120., 80.));
    }

    #[test]
    fn log_viewer_ignores_held_repeats_and_records_desktop_close_keys() {
        use super::log_viewer_close_key;
        use std::collections::HashSet;

        let mut held = HashSet::new();
        for key in ["enter", "escape", gpui::MOBILE_BACK_KEY] {
            assert!(!log_viewer_close_key(key, true, &mut held));
            assert!(held.is_empty());
        }
        assert!(!log_viewer_close_key("a", false, &mut held));
        assert!(held.is_empty());

        for key in ["enter", "escape"] {
            let mut held = HashSet::new();
            assert!(log_viewer_close_key(key, false, &mut held));
            assert!(held.contains(key));
        }

        let mut held = HashSet::new();
        assert!(log_viewer_close_key(gpui::MOBILE_BACK_KEY, false, &mut held));
        assert!(held.is_empty());
    }
}
