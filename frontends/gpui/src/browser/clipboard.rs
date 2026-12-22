//! Copy, cut and paste in a server's Chromium use this computer's clipboard
//! (Godot's RemoteChromiumSession._clipboard_shortcut). A server on this
//! computer shares the OS clipboard, so its Chromium keeps native editing.
use super::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

/// RemoteChromiumSession: at most 16 queued shortcuts.
const QUEUE: usize = 16;
/// Input.insertText's message limit.
const INPUT_LIMIT: usize = 64 * 1024;
/// Monotonic request tokens so stale cancel/done callbacks cannot clear newer work.
static NEXT_CLIPBOARD_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(crate) struct Queue {
    busy: bool,
    workspace: String,
    active: Option<u64>,
    requests: VecDeque<Shortcut>,
    /// The failure shown in the info line until the next shortcut.
    error: Option<String>,
}

impl Queue {
    /// Resets queued/in-flight work when the active workspace changes.
    fn reset_if_workspace_changed(&mut self, workspace: &str) -> Option<String> {
        if self.workspace == workspace {
            return None;
        }
        self.workspace.clear();
        self.workspace.push_str(workspace);
        self.busy = false;
        self.active = None;
        self.requests.clear();
        self.error.take()
    }

    fn enqueue(&mut self, shortcut: Shortcut) -> bool {
        self.requests.push_back(shortcut);
        !std::mem::replace(&mut self.busy, true)
    }

    fn start_next(&mut self) -> Option<(Shortcut, u64)> {
        let next = self.requests.pop_front();
        self.busy = next.is_some();
        if let Some(shortcut) = next {
            let token = NEXT_CLIPBOARD_TOKEN.fetch_add(1, Ordering::Relaxed);
            self.active = Some(token);
            Some((shortcut, token))
        } else {
            self.active = None;
            None
        }
    }

    fn finish(&mut self, token: u64) -> bool {
        if self.active != Some(token) {
            return false;
        }
        self.active = None;
        true
    }

    fn cancel(&mut self, token: u64) -> bool {
        if self.active != Some(token) {
            return false;
        }
        self.busy = false;
        self.active = None;
        self.requests.clear();
        true
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shortcut {
    Copy,
    Cut,
    Paste,
}

/// Cmd (macOS) or Ctrl with C, X or V, without Alt or Shift.
fn shortcut(k: &Keystroke) -> Option<Shortcut> {
    let m = k.modifiers;
    let primary = if cfg!(target_os = "macos") { m.platform } else { m.control };
    if !primary || m.alt || m.shift {
        return None;
    }
    match k.key.as_str() {
        "c" => Some(Shortcut::Copy),
        "x" => Some(Shortcut::Cut),
        "v" => Some(Shortcut::Paste),
        _ => None,
    }
}

/// Reads (and for Cut deletes) one selection in the same renderer task.
/// Password fields are never copied; plain text only.
fn selection_expression(cut: bool) -> String {
    format!(
        r#"(() => {{
	let el = document.activeElement;
	while (el?.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
	if (el?.type === 'password') return null;
	const field = el && typeof el.selectionStart === 'number';
	const text = field ? el.value.slice(el.selectionStart, el.selectionEnd) : String(document.getSelection() || '');
	if (!text || new TextEncoder().encode(text).length > 65536) return null;
	if ({cut} && ((field && !el.readOnly && !el.disabled) || el?.isContentEditable)) {{
		if (!document.execCommand('delete')) return null;
	}}
	return text;
}})()"#
    )
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum PageKey {
    /// The pane is gone: a transition can still draw it after its input ends.
    Gone,
    /// A bridged shortcut's repeat or release: nothing to send.
    Held,
    Clipboard(Shortcut),
    Page,
}

/// Where a page key goes. A pane without metadata takes nothing, so no
/// clipboard request or key event is sent for it.
fn page_key(known: bool, remote: bool, k: &Keystroke, action: input::KeyAction) -> PageKey {
    if !known {
        return PageKey::Gone;
    }
    match shortcut(k).filter(|_| remote) {
        Some(shortcut) if action == input::KeyAction::Press => PageKey::Clipboard(shortcut),
        Some(_) => PageKey::Held,
        None => PageKey::Page,
    }
}

/// Whether the paste message fits the browser's input limit.
fn paste_fits(text: &str) -> bool {
    json!({"method":"Input.insertText","params":{"text":text}}).to_string().len() <= INPUT_LIMIT
}

impl Desktop {
    /// A page key: clipboard shortcuts of a server's Chromium are bridged,
    /// everything else goes to the page.
    pub fn browser_page_key(&mut self, id: u64, k: &Keystroke, action: input::KeyAction, cx: &mut Context<Self>) -> Result<()> {
        match page_key(self.metadata.contains_key(&id), self.connection.client.is_remote(), k, action) {
            PageKey::Gone | PageKey::Held => Ok(()),
            PageKey::Clipboard(shortcut) => {
                self.browser_clipboard_shortcut(id, shortcut, cx);
                Ok(())
            }
            PageKey::Page => self.browser_key(id, k, action),
        }
    }

    fn browser_clipboard_shortcut(&mut self, id: u64, shortcut: Shortcut, cx: &mut Context<Self>) {
        if let Some(q) = self.browser_clipboards.get_mut(&id)
            && let Some(error) = q.reset_if_workspace_changed(&self.workspace)
            && self.browser_notice.get(&id) == Some(&error)
        {
            self.browser_notice.remove(&id);
        }
        if self.browser_clipboards.get(&id).map_or(0, |q| q.requests.len()) >= QUEUE {
            self.browser_clipboard_failed(id, "Browser clipboard queue is full", cx);
            return;
        }
        if let Some(error) = self.browser_clipboards.get_mut(&id).and_then(|q| q.error.take())
            && self.browser_notice.get(&id) == Some(&error)
        {
            self.browser_notice.remove(&id);
        }
        let start = {
            let q = self.browser_clipboards.entry(id).or_default();
            q.reset_if_workspace_changed(&self.workspace);
            q.enqueue(shortcut)
        };
        if start {
            self.next_browser_clipboard(id, cx);
        }
        cx.notify();
    }

    /// Runs the queue's next shortcut; its completion runs the one after.
    fn next_browser_clipboard(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some((shortcut, token)) = self.browser_clipboards.get_mut(&id).and_then(Queue::start_next) else {
            return;
        };
        let timeout = std::time::Duration::from_secs(20);
        let started = if shortcut == Shortcut::Paste {
            let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
            if !paste_fits(&text) {
                self.browser_clipboard_failed(id, "Clipboard text exceeds the browser input limit", cx);
                return self.next_browser_clipboard(id, cx);
            }
            self.browser_request_tracked(
                id,
                "cdp",
                json!({"method":"Input.insertText","params":{"text":text}}),
                timeout,
                cx,
                move |ui, result, cx| {
                    if !ui.finish_browser_clipboard(id, token) {
                        return;
                    }
                    if result.is_err() {
                        ui.browser_clipboard_failed(id, "Chromium paste failed", cx);
                    }
                    ui.next_browser_clipboard(id, cx);
                },
                move |ui, _| ui.cancel_browser_clipboard(id, token),
            )
        } else {
            let params = json!({"expression":selection_expression(shortcut == Shortcut::Cut),"returnByValue":true,"userGesture":true});
            self.browser_request_tracked(
                id,
                "cdp",
                json!({"method":"Runtime.evaluate","params":params}),
                timeout,
                cx,
                move |ui, result, cx| {
                    if !ui.finish_browser_clipboard(id, token) {
                        return;
                    }
                    match result {
                        Ok(value) => {
                            if let Some(text) = value["result"]["value"].as_str() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                            }
                        }
                        Err(_) => ui.browser_clipboard_failed(id, "Chromium clipboard failed", cx),
                    }
                    ui.next_browser_clipboard(id, cx);
                },
                move |ui, _| ui.cancel_browser_clipboard(id, token),
            )
        };
        if !matches!(started, Ok(true)) {
            self.cancel_browser_clipboard(id, token);
        }
    }

    fn finish_browser_clipboard(&mut self, id: u64, token: u64) -> bool {
        self.browser_clipboards.get_mut(&id).is_some_and(|q| q.finish(token))
    }

    fn cancel_browser_clipboard(&mut self, id: u64, token: u64) {
        let remove = if let Some(q) = self.browser_clipboards.get_mut(&id) {
            if !q.cancel(token) {
                return;
            }
            q.error.is_none() || q.workspace != self.workspace || !self.metadata.contains_key(&id)
        } else {
            return;
        };
        if remove {
            self.browser_clipboards.remove(&id);
        }
    }

    /// RemoteChromiumSession._clipboard_failed: the info line keeps the
    /// error until the next clipboard shortcut.
    fn browser_clipboard_failed(&mut self, id: u64, message: &str, cx: &mut Context<Self>) {
        let text = self.label(message);
        let q = self.browser_clipboards.entry(id).or_default();
        if q.workspace.is_empty() {
            q.workspace = self.workspace.clone();
        }
        q.error = Some(text.clone());
        self.browser_notice.insert(id, text);
        self.browser_info.insert(id);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{INPUT_LIMIT, Keystroke, PageKey, Shortcut, page_key, paste_fits, selection_expression, shortcut};
    use crate::input::KeyAction;

    #[test]
    fn a_vanished_pane_takes_no_key_or_clipboard_request() {
        let copy = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" }).unwrap();
        let plain = Keystroke::parse("a").unwrap();
        for key in [&copy, &plain] {
            for remote in [false, true] {
                for action in [KeyAction::Press, KeyAction::Repeat, KeyAction::Release] {
                    assert_eq!(page_key(false, remote, key, action), PageKey::Gone);
                }
            }
        }
    }

    #[test]
    fn a_live_pane_keeps_its_keys_and_shortcuts() {
        let copy = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" }).unwrap();
        let plain = Keystroke::parse("a").unwrap();
        assert_eq!(page_key(true, true, &copy, KeyAction::Press), PageKey::Clipboard(Shortcut::Copy));
        assert_eq!(page_key(true, true, &copy, KeyAction::Release), PageKey::Held);
        assert_eq!(page_key(true, false, &copy, KeyAction::Press), PageKey::Page, "a local Chromium edits natively");
        for remote in [false, true] {
            assert_eq!(page_key(true, remote, &plain, KeyAction::Press), PageKey::Page);
            assert_eq!(page_key(true, remote, &plain, KeyAction::Release), PageKey::Page);
        }
    }

    #[test]
    fn only_plain_primary_c_x_v_are_bridged() {
        let key = |s: &'static str| shortcut(&Keystroke::parse(s).unwrap());
        let [c, x, v, shift, alt]: [&'static str; 5] = if cfg!(target_os = "macos") {
            ["cmd-c", "cmd-x", "cmd-v", "cmd-shift-v", "cmd-alt-c"]
        } else {
            ["ctrl-c", "ctrl-x", "ctrl-v", "ctrl-shift-v", "ctrl-alt-c"]
        };
        assert_eq!(key(c), Some(Shortcut::Copy));
        assert_eq!(key(x), Some(Shortcut::Cut));
        assert_eq!(key(v), Some(Shortcut::Paste));
        assert_eq!(key(shift), None);
        assert_eq!(key(alt), None);
        assert_eq!(key("c"), None);
    }

    #[test]
    fn paste_limit_counts_the_whole_message() {
        assert!(paste_fits("hello"));
        assert!(!paste_fits(&"x".repeat(INPUT_LIMIT)));
        assert!(selection_expression(true).contains("if (true &&"));
        assert!(selection_expression(false).contains("if (false &&"));
    }

    #[test]
    fn paste_limit_enforces_70kb_multibyte_rejection_and_repeats_stay_held() {
        let seventy_kb = "x".repeat(70 * 1024);
        assert!(!paste_fits(&seventy_kb), "70 KiB paste must be rejected");
        // Multibyte Korean/emoji payloads count UTF-8 bytes inside the JSON envelope.
        let small_unicode = "한글😀\n".repeat(100);
        assert!(paste_fits(&small_unicode));
        let oversized_unicode = "한".repeat(INPUT_LIMIT / 3);
        assert!(!paste_fits(&oversized_unicode), "UTF-8 byte length plus JSON envelope exceeds 64 KiB");

        let [copy, cut, paste]: [&'static str; 3] = if cfg!(target_os = "macos") {
            ["cmd-c", "cmd-x", "cmd-v"]
        } else {
            ["ctrl-c", "ctrl-x", "ctrl-v"]
        };
        for (raw, expected) in [(copy, Shortcut::Copy), (cut, Shortcut::Cut), (paste, Shortcut::Paste)] {
            let ks = Keystroke::parse(raw).unwrap();
            assert_eq!(page_key(true, true, &ks, KeyAction::Press), PageKey::Clipboard(expected));
            assert_eq!(page_key(true, true, &ks, KeyAction::Repeat), PageKey::Held);
            assert_eq!(page_key(true, true, &ks, KeyAction::Release), PageKey::Held);
        }
        assert_eq!(super::QUEUE, 16);
    }

    #[test]
    fn cancelled_or_workspace_switched_clipboard_queue_recovers_without_deadlock() {
        let mut q = super::Queue::default();
        assert_eq!(q.reset_if_workspace_changed("$1"), None);
        assert!(q.enqueue(Shortcut::Copy), "first shortcut starts immediately");
        assert!(!q.enqueue(Shortcut::Paste), "second shortcut queues behind busy");
        let (first, token1) = q.start_next().expect("queued Copy starts");
        assert_eq!(first, Shortcut::Copy);

        // Synchronous skip (!can_target_pane) or async cancel releases busy and clears backlog.
        assert!(q.cancel(token1));
        assert!(!q.finish(token1), "stale completion after cancel is ignored");
        assert!(q.enqueue(Shortcut::Cut), "queue accepts and starts new shortcuts after cancel");
        let (second, token2) = q.start_next().expect("Cut starts");
        assert_eq!(second, Shortcut::Cut);
        assert_ne!(token1, token2);

        // Switching workspaces resets stale busy state without allowing the older token to cancel new work.
        q.error = Some("stale".into());
        assert_eq!(q.reset_if_workspace_changed("$2").as_deref(), Some("stale"));
        assert!(q.enqueue(Shortcut::Paste));
        let (third, token3) = q.start_next().expect("Paste starts in new workspace");
        assert_eq!(third, Shortcut::Paste);
        assert!(!q.cancel(token2), "stale cancel from previous workspace must not abort active work");
        assert!(q.finish(token3));
        assert!(q.start_next().is_none(), "queue returns to idle once drained");
    }
}
