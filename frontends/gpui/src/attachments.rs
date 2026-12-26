use super::*;
use anyhow::Context as _;
use graffitty_client_core::clipboard_paste::{Attachment, quote_paths, temporary_screenshot};
use std::{
    collections::VecDeque,
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(target_os = "macos")]
fn clipboard_file_paths() -> Result<Vec<PathBuf>> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
    use objc2_foundation::NSURL;

    let mut paths = Vec::new();
    if let Some(items) = NSPasteboard::generalPasteboard().pasteboardItems() {
        for item in items.iter() {
            if let Some(value) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) {
                let url = NSURL::URLWithString(&value).context("Invalid clipboard file URL")?;
                anyhow::ensure!(url.isFileURL(), "Expected a clipboard file URL");
                let path = url.path().context("Clipboard file URL has no path")?;
                paths.push(PathBuf::from(path.to_string()));
            }
        }
    }
    Ok(paths)
}

enum AttachmentSource {
    File(PathBuf),
    Image(Vec<u8>),
}

#[derive(Debug, PartialEq, Eq)]
enum AfterUpload {
    Bytes { data: Vec<u8>, commit: bool },
    Paste(String),
}

struct PendingUpload {
    id: u64,
    queue: VecDeque<AfterUpload>,
}

static NEXT_UPLOAD_ID: AtomicU64 = AtomicU64::new(1);

fn next_upload_id() -> u64 {
    NEXT_UPLOAD_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Default)]
pub(super) struct UploadInput {
    by_pane: BTreeMap<u64, PendingUpload>,
}

impl UploadInput {
    fn begin(&mut self, pane: u64) -> Option<u64> {
        if self.by_pane.contains_key(&pane) {
            return None;
        }
        let id = next_upload_id();
        self.by_pane.insert(pane, PendingUpload { id, queue: VecDeque::new() });
        Some(id)
    }

    fn owns(&self, pane: u64, upload_id: u64) -> bool {
        self.by_pane.get(&pane).is_some_and(|pending| pending.id == upload_id)
    }

    fn take(&mut self, pane: u64, upload_id: u64) -> Option<VecDeque<AfterUpload>> {
        if !self.owns(pane, upload_id) {
            return None;
        }
        self.by_pane.remove(&pane).map(|pending| pending.queue)
    }

    fn queue_bytes(&mut self, pane: u64, bytes: &[u8], commit: bool) -> bool {
        let Some(pending) = self.by_pane.get_mut(&pane) else {
            return false;
        };
        pending.queue.push_back(AfterUpload::Bytes { data: bytes.to_owned(), commit });
        true
    }

    fn queue_paste(&mut self, pane: u64, text: String) -> Option<String> {
        if let Some(pending) = self.by_pane.get_mut(&pane) {
            pending.queue.push_back(AfterUpload::Paste(text));
            return None;
        }
        Some(text)
    }

    pub(super) fn input(
        &mut self,
        client: &mut graffitty_client_core::client::Client,
        pane: u64,
        bytes: &[u8],
    ) -> Result<()> {
        self.input_with_commit(client, pane, bytes, false)
    }

    pub(super) fn input_with_commit(
        &mut self,
        client: &mut graffitty_client_core::client::Client,
        pane: u64,
        bytes: &[u8],
        commit: bool,
    ) -> Result<()> {
        if self.queue_bytes(pane, bytes, commit) {
            return Ok(());
        }
        client.input_with_commit(SessionId(pane), bytes, commit)
    }

    pub(super) fn drop_pane(&mut self, pane: u64) {
        self.by_pane.remove(&pane);
    }
}

struct AttachmentTarget {
    workspace: String,
    generation: u64,
}

impl AttachmentTarget {
    fn matches(&self, workspace: &str, generation: u64) -> bool {
        self.workspace == workspace && self.generation == generation
    }
}

struct UploadGuard {
    target: AttachmentTarget,
    pane: u64,
    upload_id: u64,
}

impl UploadGuard {
    fn is_active(
        &self,
        workspace: &str,
        generation: u64,
        can_target_pane: bool,
        upload_input: &UploadInput,
    ) -> bool {
        self.target.matches(workspace, generation)
            && can_target_pane
            && upload_input.owns(self.pane, self.upload_id)
    }
}

enum UploadStepError {
    Stale,
    Error(anyhow::Error),
}

enum UploadOutcome {
    Stale,
    Owned {
        error: Option<anyhow::Error>,
        pending_to_flush: Option<VecDeque<AfterUpload>>,
    },
}

fn finish_upload(
    guard: &UploadGuard,
    workspace: &str,
    generation: u64,
    can_target_pane: bool,
    upload_input: &mut UploadInput,
    pasted: bool,
    result: std::result::Result<(), UploadStepError>,
) -> UploadOutcome {
    let owned = guard.is_active(workspace, generation, can_target_pane, upload_input);
    let error = match result {
        Ok(()) => None,
        Err(UploadStepError::Stale) => {
            upload_input.take(guard.pane, guard.upload_id);
            return UploadOutcome::Stale;
        }
        Err(UploadStepError::Error(error)) => Some(error),
    };
    let pending = upload_input.take(guard.pane, guard.upload_id);
    if !owned {
        return UploadOutcome::Stale;
    }
    UploadOutcome::Owned {
        error,
        pending_to_flush: pasted.then_some(pending).flatten(),
    }
}

pub struct StagedDrop {
    target: AttachmentTarget,
    pane: u64,
    source: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolPasteRoute {
    /// Normal pane paste (no terminal modal tool active, or browser pane).
    Pane,
    /// Terminal search prompt owns input: paste text into the query, ignore files/images.
    SearchPrompt,
    /// Another terminal modal tool (`copy_mode`, `quick_select`) owns input: never leak to PTY.
    Block,
}

fn tool_paste_route(pane: u64, tool_mode: Option<&str>) -> ToolPasteRoute {
    if pane >= pane_id::CHROMIUM_BASE {
        return ToolPasteRoute::Pane;
    }
    match tool_mode {
        None => ToolPasteRoute::Pane,
        Some("search") => ToolPasteRoute::SearchPrompt,
        Some(_) => ToolPasteRoute::Block,
    }
}

impl Desktop {
    fn tool_paste_route(&self, pane: u64) -> ToolPasteRoute {
        let mode = self.mirrors.get(&pane).and_then(|m| m.tools.mode());
        tool_paste_route(pane, mode)
    }

    pub fn paste_clipboard(&mut self, pane: u64, cx: &mut Context<Self>) -> Result<()> {
        let route = self.tool_paste_route(pane);
        if route == ToolPasteRoute::Block {
            return Ok(());
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if route == ToolPasteRoute::Pane {
            #[cfg(target_os = "macos")]
            if pane < pane_id::CHROMIUM_BASE {
                let paths = clipboard_file_paths()?;
                if !paths.is_empty() {
                    return self.paste_file_paths(pane, paths, cx);
                }
            }
            #[cfg(target_os = "ios")]
            if pane < pane_id::CHROMIUM_BASE {
                match terminal_paste(gpui_mobile::ios::clipboard_image()) {
                    TerminalPaste::Image(image) => {
                        self.paste_image(pane, image.bytes, cx);
                        return Ok(());
                    }
                    TerminalPaste::Failed(error) => {
                        eprintln!("{error}");
                        self.error_notice("Paste", "Could not paste files", cx);
                        cx.notify();
                        return Ok(());
                    }
                    TerminalPaste::Clipboard => {}
                }
            }
        }
        if let Some(item) = cx.read_from_clipboard() {
            self.paste_item(pane, item, cx)?;
        }
        Ok(())
    }

    pub fn paste_item(&mut self, pane: u64, item: ClipboardItem, cx: &mut Context<Self>) -> Result<()> {
        match self.tool_paste_route(pane) {
            ToolPasteRoute::Block => return Ok(()),
            ToolPasteRoute::SearchPrompt => {
                if self.can_target_pane(pane)
                    && let Some(text) = item.text().filter(|text| !text.is_empty())
                {
                    self.commit_terminal_tool_text(pane, &text, cx)?;
                    cx.notify();
                }
                return Ok(());
            }
            ToolPasteRoute::Pane => {}
        }
        if let Some(text) = item.text().filter(|text| !text.is_empty()) {
            self.paste_text(pane, text.to_string())?;
            cx.notify();
            return Ok(());
        }
        if pane < pane_id::CHROMIUM_BASE
            && let Some(image) = item.into_entries().find_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
        {
            if self.connection.client.is_remote() {
                self.upload_attachments(pane, vec![AttachmentSource::Image(image.bytes)], cx);
            } else {
                self.send_pane_input(pane, &[0x16])?;
                self.show_prompt(pane)?;
                cx.notify();
            }
        }
        Ok(())
    }

    /// Terminal.paste_image_base64: image bytes from the phone's keyboard or
    /// Paste. They exist only on the phone, so they always upload first.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(super) fn paste_image(&mut self, pane: u64, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if self.tool_paste_route(pane) != ToolPasteRoute::Pane {
            return;
        }
        self.upload_attachments(pane, vec![AttachmentSource::Image(bytes)], cx);
    }

    fn owns_upload(&self, guard: &UploadGuard) -> bool {
        guard.is_active(
            &self.workspace,
            self.connection_generation,
            self.can_target_pane(guard.pane),
            &self.upload_input,
        )
    }

    fn upload_attachments(&mut self, pane: u64, sources: Vec<AttachmentSource>, cx: &mut Context<Self>) {
        if !self.can_target_pane(pane) {
            return;
        }
        // Terminal.paste_files: a drop during an upload is ignored.
        let Some(upload_id) = self.upload_input.begin(pane) else {
            return;
        };
        let guard = UploadGuard {
            target: AttachmentTarget {
                workspace: self.workspace.clone(),
                generation: self.connection_generation,
            },
            pane,
            upload_id,
        };
        cx.spawn(async move |ui, cx| {
            let mut pasted = false;
            let result: std::result::Result<(), UploadStepError> = async {
                let mut destinations = Vec::with_capacity(sources.len());
                let mut failures = Vec::new();
                for source in sources {
                    let active = ui
                        .update(cx, |ui, _| ui.owns_upload(&guard))
                        .unwrap_or(false);
                    if !active {
                        return Err(UploadStepError::Stale);
                    }
                    let saved: std::result::Result<String, UploadStepError> = async {
                        let file = cx
                            .background_spawn(async move {
                                match source {
                                    AttachmentSource::File(path) => Attachment::file(&path),
                                    AttachmentSource::Image(bytes) => Attachment::image(bytes),
                                }
                            })
                            .await
                            .map_err(UploadStepError::Error)?;
                        let mut upload = graffitty_client_core::file_transfer::Upload::new(
                            file.name,
                            file.bytes,
                            false,
                        )
                        .map_err(UploadStepError::Error)?;
                        loop {
                            let params = upload
                                .next()
                                .context("Missing attachment chunk")
                                .map_err(UploadStepError::Error)?;
                            let receiver = match ui.update(cx, |ui, _| {
                                if !ui.owns_upload(&guard) {
                                    return Ok(None);
                                }
                                ui.upload_request(json!({
                                    "type":"rpc", "session":pane, "method":"terminal.put", "params":params
                                }))
                                .map(Some)
                            }) {
                                Ok(Ok(Some(receiver))) => receiver,
                                Ok(Ok(None)) | Err(_) => return Err(UploadStepError::Stale),
                                Ok(Err(error)) => return Err(UploadStepError::Error(error)),
                            };
                            let reply = match receiver.recv().await {
                                Ok(Ok(reply)) => reply,
                                Ok(Err(error)) => return Err(UploadStepError::Error(error)),
                                Err(_) => return Err(UploadStepError::Stale),
                            };
                            if let Some(destination) =
                                upload.accept(&reply).map_err(UploadStepError::Error)?
                            {
                                return Ok(destination);
                            }
                        }
                    }
                    .await;
                    match saved {
                        Ok(destination) => destinations.push(destination),
                        Err(UploadStepError::Stale) => return Err(UploadStepError::Stale),
                        Err(UploadStepError::Error(error)) if messages::is_disconnect(&error) => {
                            return Err(UploadStepError::Error(error));
                        }
                        Err(UploadStepError::Error(error)) => failures.push(error.to_string()),
                    }
                }
                if !destinations.is_empty() {
                    let receiver = match ui.update(cx, |ui, cx| {
                        if !ui.owns_upload(&guard) {
                            return Ok(None);
                        }
                        let paste = ui.path_paste_request(pane, &destinations)?;
                        let receiver = ui.upload_request(paste)?;
                        ui.show_prompt(pane)?;
                        cx.notify();
                        Ok(Some(receiver))
                    }) {
                        Ok(Ok(Some(receiver))) => receiver,
                        Ok(Ok(None)) | Err(_) => return Err(UploadStepError::Stale),
                        Ok(Err(error)) => return Err(UploadStepError::Error(error)),
                    };
                    match receiver.recv().await {
                        Ok(Ok(_)) => pasted = true,
                        Ok(Err(error)) => return Err(UploadStepError::Error(error)),
                        Err(_) => return Err(UploadStepError::Stale),
                    }
                }
                if !failures.is_empty() {
                    return Err(UploadStepError::Error(anyhow::anyhow!(
                        "{}",
                        failures.join("\n")
                    )));
                }
                Ok(())
            }
            .await;
            let _ = ui.update(cx, |ui, cx| {
                let can_target = ui.can_target_pane(pane);
                let outcome = finish_upload(
                    &guard,
                    &ui.workspace,
                    ui.connection_generation,
                    can_target,
                    &mut ui.upload_input,
                    pasted,
                    result,
                );
                let UploadOutcome::Owned {
                    error,
                    pending_to_flush,
                } = outcome
                else {
                    return;
                };
                // RemoteClient: an error notice, the detail only in the log.
                if let Some(error) = error {
                    if messages::is_disconnect(&error) {
                        ui.result(Err(error), cx);
                    } else {
                        eprintln!("{error}");
                        ui.error_notice("Paste", "Could not paste files", cx);
                        cx.notify();
                    }
                }
                if let Some(pending) = pending_to_flush {
                    let result = ui.flush_upload_input(pane, pending);
                    ui.result(result, cx);
                }
            });
        })
        .detach();
    }

    fn upload_request(&mut self, request: Value) -> Result<async_channel::Receiver<Result<Value>>> {
        let (sender, receiver) = async_channel::bounded(1);
        let ticket = self.connection.client.request_async(request)?;
        self.upload_replies.push((ticket, sender));
        Ok(receiver)
    }

    fn flush_upload_input(
        &mut self,
        pane: u64,
        mut pending: VecDeque<AfterUpload>,
    ) -> Result<()> {
        if !self.can_target_pane(pane) {
            return Ok(());
        }
        while let Some(input) = pending.pop_front() {
            match input {
                AfterUpload::Bytes { data, commit } => self.connection.client.input_with_commit(SessionId(pane), &data, commit)?,
                AfterUpload::Paste(text) => self.paste_text(pane, text)?,
            }
        }
        Ok(())
    }

    pub(super) fn paste_text(&mut self, pane: u64, text: String) -> Result<()> {
        if !self.can_target_pane(pane) {
            return Ok(());
        }
        let Some(text) = self.upload_input.queue_paste(pane, text) else {
            return Ok(());
        };
        self.request(json!({"type":"paste","session":pane,"text":text}))?;
        self.show_prompt(pane)
    }

    /// Pasted text follows typed keys: clear the selection and show the
    /// prompt again, unless copy mode or quick select froze the screen.
    fn show_prompt(&mut self, pane: u64) -> Result<()> {
        let Some(mirror) = self.mirrors.get_mut(&pane).filter(|m| !m.tools.frozen()) else { return Ok(()) };
        let selected = mirror.vt.selection().ok().flatten().is_some();
        if selected {
            let _ = mirror.vt.set_selection(None);
        }
        let scrolled = std::mem::replace(&mut mirror.scroll, 0.) != 0.;
        if scrolled {
            self.end_scroll_motion(pane);
        }
        if selected || scrolled {
            self.refresh(pane)?;
        }
        Ok(())
    }

    /// TerminalHost._files_dropped: paste into the focused terminal unless
    /// the tab list, the command line, a dialog or menu, a text field, or a
    /// terminal mode (copy mode, quick select) has the input.
    pub(super) fn drop_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.tab_menu.open
            || self.palette.open
            || self.editor.is_some()
            || self.pending_close.is_some()
            || self.checkpoints.is_open()
            || self.text_field_focused()
        {
            return;
        }
        let Some(active) = self.pane.filter(|&pane| pane < pane_id::CHROMIUM_BASE) else { return };
        let Some(mirror) = self.mirrors.get(&active) else { return };
        if mirror.tools.mode().is_some() {
            return;
        }
        let result = self.paste_file_paths(active, paths, cx);
        self.result(result, cx);
        cx.stop_propagation();
    }

    pub fn paste_file_paths(&mut self, pane: u64, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> Result<()> {
        if self.tool_paste_route(pane) != ToolPasteRoute::Pane {
            return Ok(());
        }
        if self.connection.client.is_remote() {
            let sources = paths.into_iter().map(AttachmentSource::File).collect();
            self.upload_attachments(pane, sources, cx);
            return Ok(());
        }
        let paths = paths
            .iter()
            .map(|p| p.to_str().map(str::to_owned).context("Invalid filename"))
            .collect::<Result<Vec<_>>>()?;
        if !temporary_screenshot(&paths) {
            return self.paste_paths(pane, &paths);
        }
        let source = PathBuf::from(&paths[0]);
        let name = source
            .file_name()
            .and_then(|s| s.to_str())
            .context("Invalid filename")?;
        let ticket = self
            .connection
            .client
            .request_async(json!({"type":"local_attachment","session":pane,"name":name}))?;
        self.staged_drops.push((
            ticket,
            StagedDrop {
                target: AttachmentTarget { workspace: self.workspace.clone(), generation: self.connection_generation },
                pane,
                source,
            },
        ));
        Ok(())
    }

    fn paste_paths(&mut self, pane: u64, paths: &[String]) -> Result<()> {
        self.request(self.path_paste_request(pane, paths)?)?;
        self.show_prompt(pane)
    }

    fn path_paste_request(&self, pane: u64, paths: &[String]) -> Result<Value> {
        let shell = self
            .metadata
            .get(&pane)
            .and_then(|m| m["shell"].as_str())
            .unwrap_or_default();
        let shell = shell
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let powershell = matches!(shell.trim_end_matches(".exe"), "pwsh" | "powershell");
        let text = quote_paths(paths, powershell)?;
        Ok(json!({"type":"paste","session":pane,"text":text}))
    }

    pub fn poll_staged_drops(&mut self, cx: &mut Context<Self>) {
        for (ticket, drop) in std::mem::take(&mut self.staged_drops) {
            let Some(reply) = self.connection.client.take_reply(ticket) else {
                self.staged_drops.push((ticket, drop));
                continue;
            };
            if !drop.target.matches(&self.workspace, self.connection_generation)
                || !self.can_target_pane(drop.pane)
            {
                continue;
            }
            let task = cx.background_spawn(async move {
                let reply = reply?;
                let path = reply["path"]
                    .as_str()
                    .context("Missing attachment destination")?;
                let file = Attachment::file(&drop.source)?;
                let parent = Path::new(path)
                    .parent()
                    .context("Missing attachment directory")?;
                let mut staged = tempfile::NamedTempFile::new_in(parent)?;
                staged.write_all(&file.bytes)?;
                staged.persist_noclobber(path)?;
                Ok::<_, anyhow::Error>(path.to_owned())
            });
            cx.spawn(async move |ui, cx| {
                let path = task.await;
                let _ = ui.update(cx, |ui, cx| {
                    if drop.target.matches(&ui.workspace, ui.connection_generation)
                        && ui.can_target_pane(drop.pane)
                    {
                        let result = path.and_then(|path| ui.paste_paths(drop.pane, &[path]));
                        ui.result(result, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
}

/// What a terminal paste takes from an iOS pasteboard: its image uploads
/// once, without the text beside it. An image it cannot read or that
/// exceeds 32 MiB fails the paste instead of pasting that text. Without an
/// image the clipboard pastes as usual.
#[derive(Debug, PartialEq)]
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
enum TerminalPaste<I> {
    Image(I),
    Failed(String),
    Clipboard,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn terminal_paste<I, E: std::fmt::Display>(image: Option<Result<I, E>>) -> TerminalPaste<I> {
    match image {
        Some(Ok(image)) => TerminalPaste::Image(image),
        Some(Err(error)) => TerminalPaste::Failed(error.to_string()),
        None => TerminalPaste::Clipboard,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AfterUpload, AttachmentTarget, TerminalPaste, ToolPasteRoute, UploadGuard, UploadInput,
        UploadOutcome, UploadStepError, finish_upload, pane_id, terminal_paste, tool_paste_route,
    };
    use graffitty_client_core::mirror::Mirror;
    use std::collections::VecDeque;

    #[test]
    fn terminal_modal_tools_route_search_paste_and_block_hidden_pty_paste() {
        let mut mirror = Mirror::new(80, 20, (8, 16), Default::default()).unwrap();
        mirror.vt.vt_write(b"https://example.com\r\n");

        assert_eq!(tool_paste_route(1, mirror.tools.mode()), ToolPasteRoute::Pane);

        mirror.start_tool("search", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("search"));
        assert_eq!(tool_paste_route(1, mirror.tools.mode()), ToolPasteRoute::SearchPrompt);

        mirror.start_tool("cancel", "").unwrap();
        mirror.start_tool("copy_mode", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("copy_mode"));
        assert_eq!(tool_paste_route(1, mirror.tools.mode()), ToolPasteRoute::Block);

        mirror.start_tool("quick_select", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("quick_select"));
        assert_eq!(tool_paste_route(1, mirror.tools.mode()), ToolPasteRoute::Block);

        mirror.start_tool("cancel", "").unwrap();
        assert_eq!(tool_paste_route(1, mirror.tools.mode()), ToolPasteRoute::Pane);

        // Browser panes keep normal paste routing regardless of tool mode.
        assert_eq!(
            tool_paste_route(pane_id::CHROMIUM_BASE, Some("search")),
            ToolPasteRoute::Pane
        );
        assert_eq!(
            tool_paste_route(pane_id::CHROMIUM_BASE, Some("copy_mode")),
            ToolPasteRoute::Pane
        );
    }

    #[test]
    fn an_unreadable_or_oversized_pasteboard_image_fails_instead_of_pasting_its_text() {
        let unreadable: Option<Result<u8, &str>> = Some(Err("Cannot read clipboard image (maximum 32 MiB)"));
        assert_eq!(terminal_paste(unreadable), TerminalPaste::Failed("Cannot read clipboard image (maximum 32 MiB)".into()));
        // A readable image uploads alone; no image leaves text to the clipboard.
        assert_eq!(terminal_paste(Some(Ok::<_, &str>(7))), TerminalPaste::Image(7));
        assert_eq!(terminal_paste(None::<Result<u8, &str>>), TerminalPaste::Clipboard);
    }

    #[test]
    fn a_staged_attachment_belongs_to_one_connection_even_when_workspace_names_match() {
        let target = AttachmentTarget { workspace: "$1".into(), generation: 8 };
        assert!(target.matches("$1", 8));
        assert!(!target.matches("$1", 9));
        assert!(!target.matches("$2", 8));
    }

    #[test]
    fn session_switch_and_reattach_invalidates_prior_upload_and_protects_new_queue() {
        let mut upload_input = UploadInput::default();
        let upload_a = upload_input.begin(1).expect("first upload starts");
        assert!(upload_input.begin(1).is_none(), "concurrent drop on same pane is ignored");
        assert!(upload_input.queue_bytes(1, b"stale-A\n", false));
        let guard_a = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 8 },
            pane: 1,
            upload_id: upload_a,
        };
        assert!(guard_a.is_active("$1", 8, true, &upload_input));

        // Session switch ($1 -> $2 -> $1) resets UploadInput without bumping connection_generation.
        upload_input = UploadInput::default();
        assert!(!guard_a.is_active("$2", 8, true, &upload_input));
        assert!(!guard_a.is_active("$1", 8, true, &upload_input));
        assert!(matches!(
            finish_upload(&guard_a, "$1", 8, true, &mut upload_input, true, Ok(())),
            UploadOutcome::Stale
        ));

        // Starting a fresh upload after returning to $1 gets a distinct token.
        let upload_b = upload_input.begin(1).expect("new upload starts after reattach");
        assert_ne!(upload_a, upload_b);
        assert!(upload_input.queue_bytes(1, b"run-B\n", false));
        assert!(upload_input.queue_paste(1, "arg-B".into()).is_none());
        let guard_b = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 8 },
            pane: 1,
            upload_id: upload_b,
        };

        assert!(!guard_a.is_active("$1", 8, true, &upload_input));
        assert!(guard_b.is_active("$1", 8, true, &upload_input));

        // Late completion or failure of upload A must stay silent and keep upload B's queue intact.
        assert!(matches!(
            finish_upload(&guard_a, "$1", 8, true, &mut upload_input, true, Ok(())),
            UploadOutcome::Stale
        ));
        assert!(matches!(
            finish_upload(
                &guard_a,
                "$1",
                8,
                true,
                &mut upload_input,
                false,
                Err(UploadStepError::Error(anyhow::anyhow!("stale failure"))),
            ),
            UploadOutcome::Stale
        ));
        assert!(upload_input.owns(1, upload_b));

        let UploadOutcome::Owned { error, pending_to_flush } =
            finish_upload(&guard_b, "$1", 8, true, &mut upload_input, true, Ok(()))
        else {
            panic!("upload B must remain owned");
        };
        assert!(error.is_none());
        assert_eq!(
            pending_to_flush,
            Some(VecDeque::from([
                AfterUpload::Bytes { data: b"run-B\n".to_vec(), commit: false },
                AfterUpload::Paste("arg-B".into()),
            ]))
        );
        assert!(!upload_input.owns(1, upload_b));
    }

    #[test]
    fn one_way_session_switch_suppresses_error_notice_and_preserves_target_session_upload() {
        let mut upload_input = UploadInput::default();
        let upload_a = upload_input.begin(1).expect("upload A starts in $1");
        let guard_a = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 8 },
            pane: 1,
            upload_id: upload_a,
        };

        // Switch $1 -> $2 and start an upload on the same numeric pane id in $2.
        upload_input = UploadInput::default();
        let upload_b = upload_input.begin(1).expect("upload B starts in $2");
        assert!(upload_input.queue_bytes(1, b"in-session-2\n", false));

        assert!(matches!(
            finish_upload(
                &guard_a,
                "$2",
                8,
                true,
                &mut upload_input,
                false,
                Err(UploadStepError::Error(anyhow::anyhow!("Upload connection changed"))),
            ),
            UploadOutcome::Stale
        ));
        assert!(upload_input.owns(1, upload_b));
    }

    #[test]
    fn pane_transfer_and_close_revoke_upload_ownership_and_clean_stale_entry() {
        let mut upload_input = UploadInput::default();
        let transferred = upload_input.begin(3).expect("upload starts on pane 3");
        assert!(upload_input.queue_bytes(3, b"after-transfer\n", false));
        let transferred_guard = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 4 },
            pane: 3,
            upload_id: transferred,
        };
        upload_input.drop_pane(3);
        assert!(!transferred_guard.is_active("$1", 4, false, &upload_input));
        assert!(!transferred_guard.is_active("$1", 4, true, &upload_input));
        assert!(matches!(
            finish_upload(&transferred_guard, "$1", 4, true, &mut upload_input, true, Ok(())),
            UploadOutcome::Stale
        ));

        let closed = upload_input.begin(4).expect("upload starts on pane 4");
        assert!(upload_input.queue_bytes(4, b"after-close\n", false));
        let closed_guard = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 4 },
            pane: 4,
            upload_id: closed,
        };
        assert!(!closed_guard.is_active("$1", 4, false, &upload_input));
        assert!(matches!(
            finish_upload(
                &closed_guard,
                "$1",
                4,
                false,
                &mut upload_input,
                false,
                Err(UploadStepError::Error(anyhow::anyhow!("Unknown session"))),
            ),
            UploadOutcome::Stale
        ));
        assert!(!upload_input.owns(4, closed));
        assert!(upload_input.begin(4).is_some(), "closed pane entry was cleaned up");
    }

    #[test]
    fn owned_upload_flushes_on_partial_success_and_discards_on_total_failure() {
        let mut upload_input = UploadInput::default();
        let partial = upload_input.begin(5).expect("partial upload starts");
        assert!(upload_input.queue_paste(5, "queued-paste".into()).is_none());
        assert!(upload_input.queue_bytes(5, b"queued-input\n", false));
        let partial_guard = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 2 },
            pane: 5,
            upload_id: partial,
        };
        let UploadOutcome::Owned { error, pending_to_flush } = finish_upload(
            &partial_guard,
            "$1",
            2,
            true,
            &mut upload_input,
            true,
            Err(UploadStepError::Error(anyhow::anyhow!("missing file"))),
        ) else {
            panic!("partial upload remains owned");
        };
        assert!(error.is_some());
        assert_eq!(
            pending_to_flush,
            Some(VecDeque::from([
                AfterUpload::Paste("queued-paste".into()),
                AfterUpload::Bytes { data: b"queued-input\n".to_vec(), commit: false },
            ]))
        );

        let failed = upload_input.begin(5).expect("failed upload starts");
        assert!(upload_input.queue_bytes(5, b"DO_NOT_SUBMIT\n", false));
        let failed_guard = UploadGuard {
            target: AttachmentTarget { workspace: "$1".into(), generation: 2 },
            pane: 5,
            upload_id: failed,
        };
        let UploadOutcome::Owned { error, pending_to_flush } = finish_upload(
            &failed_guard,
            "$1",
            2,
            true,
            &mut upload_input,
            false,
            Err(UploadStepError::Error(anyhow::anyhow!("missing file"))),
        ) else {
            panic!("failed upload remains owned");
        };
        assert!(error.is_some());
        assert!(pending_to_flush.is_none());
        assert!(!upload_input.owns(5, failed));
    }
}
