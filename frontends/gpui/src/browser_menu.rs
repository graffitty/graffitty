//! The capture host supplies localized labels and command IDs for one pointer request.
use super::*;

#[derive(Default)]
pub struct State {
    active: Option<Menu>,
    detached_native: Vec<DetachedNative>,
    abandoned: Vec<AbandonedMenu>,
    session_epoch: u64,
}

pub struct Menu {
    pane: u64,
    request: String,
    anchor: Point<Pixels>,
    path: Vec<usize>,
    selected: Option<usize>,
    /// Shown as a native menu (ChromiumContextMenu: `force_native` on desktop).
    native: std::cell::Cell<bool>,
    /// Shared with the native menu's completion task and release guard so
    /// Chromium receives at most one selection or `-1` cancellation.
    native_answered: Rc<std::cell::Cell<bool>>,
    /// Cancels an active in-app menu if the window/entity releases while open.
    _on_release: Option<gpui::Subscription>,
}

struct DetachedNative {
    pane: u64,
    request: String,
    answered: Rc<std::cell::Cell<bool>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AbandonedMenu {
    pane: u64,
    request: String,
    generation: u64,
    workspace: String,
    deadline: std::time::Instant,
}

/// Chromium marks a menu's access key with `&` and writes a real `&` as `&&`.
fn plain_label(label: &str) -> String {
    label.split("&&").map(|part| part.replace('&', "")).collect::<Vec<_>>().join("&")
}

/// ChromiumContextMenu._fill as native rows: separators (4), submenus (5),
/// check (2) and radio (3) items with their checked state; tags are command IDs.
fn native_rows(items: &[Value]) -> Vec<gpui::PopupMenuItem> {
    items
        .iter()
        .map(|item| {
            let label = plain_label(item["label"].as_str().unwrap_or(""));
            let enabled = item["enabled"] != false;
            match item["type"].as_i64().unwrap_or(1) {
                4 => gpui::PopupMenuItem::Separator,
                5 => gpui::PopupMenuItem::Submenu {
                    label,
                    enabled,
                    items: native_rows(item["items"].as_array().map(Vec::as_slice).unwrap_or(&[])),
                },
                kind => gpui::PopupMenuItem::Action {
                    tag: item["id"].as_i64().and_then(|id| usize::try_from(id).ok()).unwrap_or(usize::MAX),
                    label,
                    enabled,
                    checked: matches!(kind, 2 | 3) && item["checked"] == true,
                    icon_svg: None,
                },
            }
        })
        .collect()
}

/// What a native menu's completion may do: `clear` the menu it showed and
/// `send` its choice. Only an unanswered completion on the same connection and
/// session epoch, for a pane that still exists, answers Chromium: while that
/// menu is still shown here, or while Chromium still shows its request after
/// the menu here closed. Anything else is stale: already cancelled, an older
/// menu replaced on this pane, one from before a reconnect/session switch, or
/// one of a pane that is gone.
#[allow(clippy::too_many_arguments)]
fn native_completion(
    menu: Option<&Menu>,
    pane: u64,
    request: &str,
    generation: u64,
    current: u64,
    session_epoch: u64,
    current_session_epoch: u64,
    already_answered: bool,
    host_request: Option<Option<&str>>,
) -> (bool, bool) {
    let ours = menu.is_some_and(|m| m.native.get() && m.pane == pane && m.request == request);
    let send = !already_answered
        && generation == current
        && session_epoch == current_session_epoch
        && host_request.is_some_and(|host| ours || host == Some(request));
    (ours, send)
}

/// Resolves `(pane, owner, menu_id)` when a window releases while an OS native
/// menu is still open (including after a tab switch or replacement cleared
/// `State::active`).
#[allow(clippy::too_many_arguments)]
fn native_release_cancel_target(
    pane: u64,
    request: &str,
    menu_id: u64,
    generation: u64,
    current_generation: u64,
    session_epoch: u64,
    current_session_epoch: u64,
    metadata: &BTreeMap<u64, Value>,
    can_target: impl Fn(u64) -> bool,
) -> Option<(u64, u64, u64)> {
    if generation != current_generation || session_epoch != current_session_epoch {
        return None;
    }
    if !can_target(pane) {
        return None;
    }
    let pane_meta = metadata.get(&pane)?;
    let owner = pane_meta["owner"].as_u64()?;
    if !can_target(owner) {
        return None;
    }
    let state = &pane_meta["state"]["contextMenu"];
    if state["request"].as_str() != Some(request) || state["id"].as_u64() != Some(menu_id) {
        return None;
    }
    let items = state["items"].as_array()?;
    if items.is_empty() {
        return None;
    }
    Some((pane, owner, menu_id))
}

/// Resolves the `(pane, owner, menu_id)` that must receive a `-1` cancellation
/// when closing/releasing a window or leaving an active browser menu.
fn cancel_target(
    menu: Option<&Menu>,
    metadata: &BTreeMap<u64, Value>,
    include_native: bool,
    can_target: impl Fn(u64) -> bool,
) -> Option<(u64, u64, u64)> {
    let menu = menu?;
    if menu.native.get() && (!include_native || menu.native_answered.get()) {
        return None;
    }
    if !can_target(menu.pane) {
        return None;
    }
    let pane_meta = metadata.get(&menu.pane)?;
    let owner = pane_meta["owner"].as_u64()?;
    if !can_target(owner) {
        return None;
    }
    let state = &pane_meta["state"]["contextMenu"];
    if state["request"].as_str() != Some(&menu.request) {
        return None;
    }
    let items = state["items"].as_array()?;
    if items.is_empty() {
        return None;
    }
    Some((menu.pane, owner, state["id"].as_u64()?))
}

fn detached_native_cancel_target(
    detached: &DetachedNative,
    metadata: &BTreeMap<u64, Value>,
    can_target: impl Fn(u64) -> bool,
) -> Option<(u64, u64, u64)> {
    if detached.answered.get() || !can_target(detached.pane) {
        return None;
    }
    let pane_meta = metadata.get(&detached.pane)?;
    let owner = pane_meta["owner"].as_u64()?;
    if !can_target(owner) {
        return None;
    }
    let state = &pane_meta["state"]["contextMenu"];
    if state["request"].as_str() != Some(&detached.request) {
        return None;
    }
    let items = state["items"].as_array()?;
    if items.is_empty() {
        return None;
    }
    Some((detached.pane, owner, state["id"].as_u64()?))
}

fn cancel_command_request(owner: u64, pane: u64, menu_id: u64) -> Value {
    json!({
        "type": "rpc",
        "session": owner,
        "method": "chromium.command",
        "params": {
            "chromium": pane_id::address(pane),
            "action": "context-menu-select",
            "args": {"menu_id": menu_id, "command_id": -1},
        },
    })
}

/// How long to watch for a delayed `state.contextMenu` from an abandoned
/// (overwritten, tab-switched, or blurred-before-arrival) menu request before
/// giving up.
const LATE_CANCEL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Caps abandoned unarrived menu entries during rapid normal clicks.
const MAX_ABANDONED_MENUS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LateCancelDecision {
    Wait,
    Drop,
    Cancel { pane: u64, owner: u64, menu_id: u64 },
}

fn menu_belongs_to_panes(pane: u64, metadata: &BTreeMap<u64, Value>, panes: &[u64]) -> bool {
    panes.contains(&pane)
        || metadata
            .get(&pane)
            .and_then(|m| m["owner"].as_u64())
            .is_some_and(|owner| panes.contains(&owner))
}

/// Returns `(pane, request)` when an in-app menu request is being discarded
/// before `-1` could be sent (either Chromium's matching `state.contextMenu`
/// has not arrived yet, or `workspace_media_ready` was transiently false).
fn pending_late_cancel(
    menu: Option<&Menu>,
    metadata: &BTreeMap<u64, Value>,
    pane_owned: impl Fn(u64) -> bool,
) -> Option<(u64, String)> {
    let menu = menu?;
    if menu.native.get() || !pane_owned(menu.pane) {
        return None;
    }
    let pane_meta = metadata.get(&menu.pane)?;
    let owner = pane_meta["owner"].as_u64()?;
    if !pane_owned(owner) {
        return None;
    }
    let state = &pane_meta["state"]["contextMenu"];
    if state["request"].as_str() == Some(&menu.request)
        && (state["items"].as_array().is_none_or(Vec::is_empty) || state["id"].as_u64().is_none())
    {
        return None;
    }
    Some((menu.pane, menu.request.clone()))
}

fn record_abandoned(
    abandoned: &mut Vec<AbandonedMenu>,
    entry: AbandonedMenu,
    now: std::time::Instant,
) {
    abandoned.retain(|item| {
        now < item.deadline && !(item.pane == entry.pane && item.request == entry.request)
    });
    if abandoned.len() >= MAX_ABANDONED_MENUS {
        let drop_count = abandoned.len() + 1 - MAX_ABANDONED_MENUS;
        abandoned.drain(..drop_count);
    }
    abandoned.push(entry);
}

/// Decides what to do with a previously abandoned in-app browser menu request
/// when workspace `metadata` or request readiness updates. Transient
/// `!media_ready` (e.g., an unrelated in-flight workspace request) waits
/// instead of dropping the entry permanently.
#[allow(clippy::too_many_arguments)]
fn late_cancel_decision(
    abandoned: &AbandonedMenu,
    now: std::time::Instant,
    current_generation: u64,
    current_workspace: &str,
    media_ready: bool,
    active_menu: Option<&Menu>,
    metadata: &BTreeMap<u64, Value>,
    transferred_panes: &std::collections::BTreeSet<u64>,
) -> LateCancelDecision {
    if now >= abandoned.deadline
        || abandoned.generation != current_generation
        || abandoned.workspace != current_workspace
        || transferred_panes.contains(&abandoned.pane)
    {
        return LateCancelDecision::Drop;
    }
    if active_menu.is_some_and(|m| m.pane == abandoned.pane && m.request == abandoned.request) {
        return LateCancelDecision::Drop;
    }
    let Some(pane_meta) = metadata.get(&abandoned.pane) else {
        return LateCancelDecision::Drop;
    };
    let Some(owner) = pane_meta["owner"].as_u64() else {
        return LateCancelDecision::Drop;
    };
    if !metadata.contains_key(&owner) || transferred_panes.contains(&owner) {
        return LateCancelDecision::Drop;
    }
    let state = &pane_meta["state"]["contextMenu"];
    let host_request = state["request"].as_str();
    if host_request == Some(abandoned.request.as_str()) {
        let has_items = state["items"].as_array().is_some_and(|items| !items.is_empty());
        if !has_items {
            return LateCancelDecision::Drop;
        }
        let Some(menu_id) = state["id"].as_u64() else {
            return LateCancelDecision::Drop;
        };
        if !media_ready {
            return LateCancelDecision::Wait;
        }
        return LateCancelDecision::Cancel { pane: abandoned.pane, owner, menu_id };
    }
    if active_menu.is_some_and(|m| m.pane == abandoned.pane && host_request == Some(m.request.as_str())) {
        return LateCancelDecision::Drop;
    }
    LateCancelDecision::Wait
}

#[allow(clippy::too_many_arguments)]
fn poll_abandoned_state(
    state: &mut State,
    now: std::time::Instant,
    current_generation: u64,
    current_workspace: &str,
    media_ready: bool,
    metadata: &BTreeMap<u64, Value>,
    transferred_panes: &std::collections::BTreeSet<u64>,
    requests: &mut Vec<(u64, Option<&'static str>)>,
    mut send: impl FnMut(Value) -> Result<u64>,
) -> Result<()> {
    if state.abandoned.is_empty() {
        return Ok(());
    }
    let mut kept = Vec::with_capacity(state.abandoned.len());
    let mut first_error = None;
    for entry in std::mem::take(&mut state.abandoned) {
        match late_cancel_decision(
            &entry,
            now,
            current_generation,
            current_workspace,
            media_ready,
            state.active.as_ref(),
            metadata,
            transferred_panes,
        ) {
            LateCancelDecision::Wait => kept.push(entry),
            LateCancelDecision::Drop => {}
            LateCancelDecision::Cancel { pane, owner, menu_id } => {
                match send(cancel_command_request(owner, pane, menu_id)) {
                    Ok(ticket) => requests.push((ticket, None)),
                    Err(err) => {
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                    }
                }
            }
        }
    }
    state.abandoned = kept;
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(())
}

fn cancel_menu_state(
    state: &mut State,
    metadata: &BTreeMap<u64, Value>,
    include_native: bool,
    media_ready: bool,
    transferred_panes: &std::collections::BTreeSet<u64>,
    requests: &mut Vec<(u64, Option<&'static str>)>,
    mut send: impl FnMut(Value) -> Result<u64>,
) -> Result<Option<(u64, String)>> {
    let pane_owned = |id: u64| metadata.contains_key(&id) && !transferred_panes.contains(&id);
    let can_target = |id: u64| {
        can_target_pane(media_ready, metadata.contains_key(&id), transferred_panes.contains(&id))
    };
    let target = cancel_target(state.active.as_ref(), metadata, include_native, can_target);
    let pending = if target.is_none() {
        pending_late_cancel(state.active.as_ref(), metadata, pane_owned)
    } else {
        None
    };
    // Always clear the local active slot so leaving a tab/session never leaves
    // a native menu swallowing keys; `include_native` gates sending `-1`, and
    // detached native menus stay tracked for pre-switch/transfer cancellation.
    let previous = state.active.take();
    state.detached_native.retain(|entry| !entry.answered.get());
    let mut first_error = None;
    if let Some((pane, owner, menu_id)) = target {
        match send(cancel_command_request(owner, pane, menu_id)) {
            Ok(ticket) => {
                if let Some(prev) = &previous
                    && prev.native.get()
                {
                    prev.native_answered.set(true);
                }
                requests.push((ticket, None));
            }
            Err(err) => first_error = Some(err),
        }
    } else if !include_native
        && let Some(prev) = previous
        && prev.native.get()
        && !prev.native_answered.get()
    {
        state.detached_native.push(DetachedNative {
            pane: prev.pane,
            request: prev.request,
            answered: prev.native_answered,
        });
    }
    if include_native {
        for detached in std::mem::take(&mut state.detached_native) {
            if let Some((pane, owner, menu_id)) =
                detached_native_cancel_target(&detached, metadata, can_target)
            {
                match send(cancel_command_request(owner, pane, menu_id)) {
                    Ok(ticket) => {
                        detached.answered.set(true);
                        requests.push((ticket, None));
                    }
                    Err(err) => {
                        if first_error.is_none() {
                            first_error = Some(err);
                        }
                    }
                }
            }
        }
    }
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(pending)
}

fn cancel_menu_state_for_panes(
    state: &mut State,
    panes: &[u64],
    metadata: &BTreeMap<u64, Value>,
    media_ready: bool,
    transferred_panes: &std::collections::BTreeSet<u64>,
    requests: &mut Vec<(u64, Option<&'static str>)>,
    mut send: impl FnMut(Value) -> Result<u64>,
) -> Result<()> {
    let can_target = |id: u64| {
        can_target_pane(media_ready, metadata.contains_key(&id), transferred_panes.contains(&id))
    };
    state
        .abandoned
        .retain(|item| !menu_belongs_to_panes(item.pane, metadata, panes));
    let mut first_error = None;
    if state
        .active
        .as_ref()
        .is_some_and(|menu| menu_belongs_to_panes(menu.pane, metadata, panes))
    {
        let target = cancel_target(state.active.as_ref(), metadata, true, can_target);
        let previous = state.active.take();
        if let Some((pane, owner, menu_id)) = target {
            match send(cancel_command_request(owner, pane, menu_id)) {
                Ok(ticket) => {
                    if let Some(prev) = &previous
                        && prev.native.get()
                    {
                        prev.native_answered.set(true);
                    }
                    requests.push((ticket, None));
                }
                Err(err) => first_error = Some(err),
            }
        }
    }
    let mut kept_detached = Vec::with_capacity(state.detached_native.len());
    for detached in std::mem::take(&mut state.detached_native) {
        if detached.answered.get() {
            continue;
        }
        if !menu_belongs_to_panes(detached.pane, metadata, panes) {
            kept_detached.push(detached);
            continue;
        }
        if let Some((pane, owner, menu_id)) =
            detached_native_cancel_target(&detached, metadata, can_target)
        {
            match send(cancel_command_request(owner, pane, menu_id)) {
                Ok(ticket) => {
                    detached.answered.set(true);
                    requests.push((ticket, None));
                }
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
    }
    state.detached_native = kept_detached;
    if let Some(err) = first_error {
        return Err(err);
    }
    Ok(())
}

fn replace_menu_state(
    state: &mut State,
    metadata: &BTreeMap<u64, Value>,
    media_ready: bool,
    transferred_panes: &std::collections::BTreeSet<u64>,
    requests: &mut Vec<(u64, Option<&'static str>)>,
    send: impl FnMut(Value) -> Result<u64>,
    next: Menu,
) -> Result<Option<(u64, String)>> {
    let cancel = cancel_menu_state(
        state,
        metadata,
        false,
        media_ready,
        transferred_panes,
        requests,
        send,
    );
    state.active = Some(next);
    cancel
}

/// PopupMenu's check (type 2) and radio (type 3) marks, as context_menu
/// draws them: an outlined square or ring, filled when checked.
fn marker(item: &Value) -> Option<Div> {
    let checked = item["checked"] == true;
    let ink = rgb(0xfafafa);
    let outline = |mark: Div| {
        mark.size(px(14.))
            .flex_none()
            .border_1()
            .border_color(Hsla::from(ink).opacity(0.5))
            .flex()
            .items_center()
            .justify_center()
    };
    match item["type"].as_i64() {
        Some(2) => Some(outline(div().rounded(px(3.))).when(checked, |square| square.child(div().size(px(8.)).rounded(px(1.)).bg(ink)))),
        Some(3) => Some(outline(div().rounded_full()).when(checked, |ring| ring.child(div().size(px(6.)).rounded_full().bg(ink)))),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowserMenuKeyOp {
    Ignore,
    CloseSubmenu,
    CloseMenu,
    Activate,
    OpenSubmenu,
    Navigate(bool),
}

/// Decides what one keystroke does to an in-app Chromium context menu: Up/Down
/// repeat while held, whereas closing a submenu/menu or activating/opening a
/// row only runs on a fresh `Press`.
fn browser_menu_key_op(
    key: &str,
    action: input::KeyAction,
    in_submenu: bool,
    selected_is_some: bool,
    selected_is_submenu: bool,
) -> BrowserMenuKeyOp {
    match action {
        input::KeyAction::Repeat => match key {
            "up" => BrowserMenuKeyOp::Navigate(true),
            "down" => BrowserMenuKeyOp::Navigate(false),
            _ => BrowserMenuKeyOp::Ignore,
        },
        input::KeyAction::Press => match key {
            "escape" | "left" if in_submenu => BrowserMenuKeyOp::CloseSubmenu,
            "escape" => BrowserMenuKeyOp::CloseMenu,
            "enter" | "space" if selected_is_some => BrowserMenuKeyOp::Activate,
            "right" if selected_is_submenu => BrowserMenuKeyOp::OpenSubmenu,
            "up" => BrowserMenuKeyOp::Navigate(true),
            "down" => BrowserMenuKeyOp::Navigate(false),
            _ => BrowserMenuKeyOp::Ignore,
        },
        _ => BrowserMenuKeyOp::Ignore,
    }
}

impl Desktop {
    fn record_abandoned_browser_menu(&mut self, pane: u64, request: String) {
        if self.workspace.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        record_abandoned(
            &mut self.browser_menu.abandoned,
            AbandonedMenu {
                pane,
                request,
                generation: self.connection_generation,
                workspace: self.workspace.clone(),
                deadline: now + LATE_CANCEL_TIMEOUT,
            },
            now,
        );
    }

    pub(crate) fn clear_browser_menu_state(&mut self) {
        self.browser_menu.active = None;
        self.browser_menu.detached_native.clear();
        self.browser_menu.abandoned.clear();
        self.browser_menu.session_epoch = self.browser_menu.session_epoch.wrapping_add(1);
    }

    pub(crate) fn poll_abandoned_browser_menus(&mut self, cx: &mut Context<Self>) {
        if self.browser_menu.abandoned.is_empty() {
            return;
        }
        let media_ready = self.workspace_media_ready();
        let result = poll_abandoned_state(
            &mut self.browser_menu,
            std::time::Instant::now(),
            self.connection_generation,
            &self.workspace,
            media_ready,
            &self.metadata,
            &self.transferred_panes,
            &mut self.requests,
            |request| self.connection.client.request_async(request),
        );
        self.result(result, cx);
    }

    pub(crate) fn cancel_in_app_browser_menu(&mut self, cx: &mut Context<Self>) -> Result<()> {
        if self.browser_menu.active.as_ref().is_some_and(|m| m.native.get()) {
            return Ok(());
        }
        let can_select = self.menu_items().is_some()
            && self.browser_menu.active.as_ref().is_some_and(|menu| {
                self.can_target_pane(menu.pane)
                    && self
                        .metadata
                        .get(&menu.pane)
                        .and_then(|m| m["owner"].as_u64())
                        .is_some_and(|owner| self.can_target_pane(owner))
            });
        if can_select {
            return self.menu_select(None, cx);
        }
        let had_menu = self.browser_menu.active.is_some();
        let media_ready = self.workspace_media_ready();
        let abandoned = cancel_menu_state(
            &mut self.browser_menu,
            &self.metadata,
            false,
            media_ready,
            &self.transferred_panes,
            &mut self.requests,
            |request| self.connection.client.request_async(request),
        )?;
        if had_menu {
            cx.notify();
        }
        if let Some((pane, request)) = abandoned {
            self.record_abandoned_browser_menu(pane, request);
        }
        Ok(())
    }

    /// Synchronously sends `context-menu-select` (`command_id: -1`) without
    /// requiring a live GPUI `Context`, so window release (`on_release`), tab
    /// switches, and pre-switch workspace changes can cancel Chromium's modal
    /// context menu / `<select>` callback while tracking the request ticket
    /// on live connections.
    pub(crate) fn cancel_browser_menu_now(&mut self, include_native: bool) -> Result<()> {
        let media_ready = self.workspace_media_ready();
        let abandoned = cancel_menu_state(
            &mut self.browser_menu,
            &self.metadata,
            include_native,
            media_ready,
            &self.transferred_panes,
            &mut self.requests,
            |request| self.connection.client.request_async(request),
        )?;
        if let Some((pane, request)) = abandoned {
            self.record_abandoned_browser_menu(pane, request);
        }
        Ok(())
    }

    /// Cancels any active/detached browser menu (and drops abandoned entries)
    /// belonging to panes about to be transferred out of this window.
    pub(crate) fn cancel_browser_menu_for_panes(&mut self, panes: &[u64]) {
        if panes.is_empty() {
            return;
        }
        let media_ready = self.workspace_media_ready();
        if let Err(e) = cancel_menu_state_for_panes(
            &mut self.browser_menu,
            panes,
            &self.metadata,
            media_ready,
            &self.transferred_panes,
            &mut self.requests,
            |request| self.connection.client.request_async(request),
        ) && !ServerError::pane_gone(&e)
        {
            self.messages.record(e.to_string());
        }
    }

    fn cancel_native_menu_on_release(
        &mut self,
        pane: u64,
        request: &str,
        menu_id: u64,
        generation: u64,
        session_epoch: u64,
        answered: &std::cell::Cell<bool>,
    ) -> Result<()> {
        if answered.replace(true) {
            return Ok(());
        }
        let media_ready = self.workspace_media_ready();
        let metadata = &self.metadata;
        let transferred = &self.transferred_panes;
        let target = native_release_cancel_target(
            pane,
            request,
            menu_id,
            generation,
            self.connection_generation,
            session_epoch,
            self.browser_menu.session_epoch,
            metadata,
            |id| can_target_pane(media_ready, metadata.contains_key(&id), transferred.contains(&id)),
        );
        if self
            .browser_menu
            .active
            .as_ref()
            .is_some_and(|m| m.native.get() && m.pane == pane && m.request == request)
        {
            self.browser_menu.active = None;
        }
        self.browser_menu.detached_native.retain(|d| !d.answered.get());
        if let Some((pane, owner, menu_id)) = target {
            let ticket = self
                .connection
                .client
                .request_async(cancel_command_request(owner, pane, menu_id))?;
            self.requests.push((ticket, None));
        }
        Ok(())
    }

    pub fn request_browser_menu(
        &mut self,
        pane: u64,
        anchor: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> String {
        let request = uuid::Uuid::new_v4().to_string();
        // Native menus own their own release guard on the completion task so
        // clearing `active` on tab switch/replacement cannot disarm it.
        let on_release = cx.on_release(|ui: &mut Desktop, _| {
            let _ = ui.cancel_browser_menu_now(false);
        });
        let next = Menu {
            pane,
            request: request.clone(),
            anchor,
            path: Vec::new(),
            selected: None,
            native: Default::default(),
            native_answered: Rc::new(std::cell::Cell::new(false)),
            _on_release: Some(on_release),
        };
        let media_ready = self.workspace_media_ready();
        let cancel = replace_menu_state(
            &mut self.browser_menu,
            &self.metadata,
            media_ready,
            &self.transferred_panes,
            &mut self.requests,
            |request| self.connection.client.request_async(request),
            next,
        );
        match cancel {
            Ok(Some((abandoned_pane, abandoned_request))) => {
                self.record_abandoned_browser_menu(abandoned_pane, abandoned_request);
            }
            Ok(None) => {}
            Err(err) => self.result(Err(err), cx),
        }
        request
    }
    pub(crate) fn menu_items(&self) -> Option<(u64, &[Value])> {
        let menu = self.browser_menu.active.as_ref()?;
        let state = &self.metadata.get(&menu.pane)?["state"]["contextMenu"];
        if state["request"].as_str() != Some(&menu.request) {
            return None;
        }
        let mut items = state["items"].as_array()?;
        if items.is_empty() {
            return None;
        }
        for &i in &menu.path {
            items = items.get(i)?["items"].as_array()?;
        }
        Some((state["id"].as_u64()?, items))
    }
    fn menu_select(&mut self, index: Option<usize>, cx: &mut Context<Self>) -> Result<()> {
        let Some((menu_id, items)) = self.menu_items() else {
            return Ok(());
        };
        let mut command = -1;
        if let Some(index) = index {
            let Some(item) = items.get(index) else {
                return Ok(());
            };
            if item["enabled"] == false || item["type"] == 4 {
                return Ok(());
            }
            if item["type"] == 5 {
                let menu = self.browser_menu.active.as_mut().unwrap();
                menu.path.push(index);
                menu.selected = None;
                cx.notify();
                return Ok(());
            }
            command = item["id"].as_i64().unwrap_or(-1);
        }
        let pane = self.browser_menu.active.take().unwrap().pane;
        cx.notify();
        self.browser_command(
            pane,
            "context-menu-select",
            json!({"menu_id":menu_id,"command_id":command}),
            cx,
        )
    }
    pub fn menu_key(
        &mut self,
        key: &Keystroke,
        action: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let Some((_, items)) = self.menu_items() else {
            return Ok(false);
        };
        if self.browser_menu.active.as_ref().is_some_and(|menu| menu.native.get()) {
            return Ok(true);
        }
        let menu = self.browser_menu.active.as_ref().unwrap();
        let selection = menu.selected;
        let selected_is_submenu = selection
            .and_then(|i| items.get(i))
            .is_some_and(|item| item["type"] == 5);
        let in_submenu = !menu.path.is_empty();
        match browser_menu_key_op(&key.key, action, in_submenu, selection.is_some(), selected_is_submenu) {
            BrowserMenuKeyOp::Ignore => return Ok(true),
            BrowserMenuKeyOp::CloseSubmenu => {
                let menu = self.browser_menu.active.as_mut().unwrap();
                menu.selected = menu.path.pop();
                self.held.insert(key.key.clone());
            }
            BrowserMenuKeyOp::CloseMenu => {
                let result = self.menu_select(None, cx);
                if self.browser_menu.active.is_none() {
                    self.held.insert(key.key.clone());
                }
                result?;
            }
            BrowserMenuKeyOp::Activate | BrowserMenuKeyOp::OpenSubmenu => {
                let result = self.menu_select(selection, cx);
                if self.browser_menu.active.is_none() {
                    self.held.insert(key.key.clone());
                }
                result?;
            }
            BrowserMenuKeyOp::Navigate(previous) => {
                let count = items.len();
                let start = selection.unwrap_or(if previous { 0 } else { count.saturating_sub(1) });
                let next = (1..=count)
                    .map(|n| {
                        if previous {
                            (start + count - n) % count
                        } else {
                            (start + n) % count
                        }
                    })
                    .find(|&i| items[i]["enabled"] != false && items[i]["type"] != 4);
                self.browser_menu.active.as_mut().unwrap().selected = next;
            }
        }
        cx.notify();
        Ok(true)
    }

    pub fn menu_overlay(&self, win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let (menu_id, items) = self.menu_items()?;
        let menu = self.browser_menu.active.as_ref()?;
        if menu.native.get() {
            return None;
        }
        if menu.path.is_empty()
            && !cx.has_global::<context_menu::InAppMenus>()
            && let Some(chosen) = win.popup_native_menu(menu.anchor, native_rows(items))
        {
            menu.native.set(true);
            let (pane, request, generation, session_epoch) = (
                menu.pane,
                menu.request.clone(),
                self.connection_generation,
                self.browser_menu.session_epoch,
            );
            let answered = menu.native_answered.clone();
            let release_request = request.clone();
            let release_answered = answered.clone();
            let release_guard = cx.on_release(move |ui: &mut Desktop, _| {
                let _ = ui.cancel_native_menu_on_release(
                    pane,
                    &release_request,
                    menu_id,
                    generation,
                    session_epoch,
                    &release_answered,
                );
            });
            cx.spawn(async move |ui, cx| {
                // Dismissal cancels the request (command -1).
                let command = chosen.await.ok().flatten().filter(|&tag| tag != usize::MAX).map_or(-1, |tag| tag as i64);
                drop(release_guard);
                let _ = ui.update(cx, |ui, cx| {
                    let already_answered = answered.replace(true);
                    ui.browser_menu.detached_native.retain(|d| !d.answered.get());
                    let host = ui.metadata.get(&pane).map(|m| m["state"]["contextMenu"]["request"].as_str());
                    let (clear, send) = native_completion(
                        ui.browser_menu.active.as_ref(),
                        pane,
                        &request,
                        generation,
                        ui.connection_generation,
                        session_epoch,
                        ui.browser_menu.session_epoch,
                        already_answered,
                        host,
                    );
                    if clear {
                        ui.browser_menu.active = None;
                        cx.notify();
                    }
                    if send {
                        let result = ui.browser_command(pane, "context-menu-select", json!({"menu_id": menu_id, "command_id": command}), cx);
                        ui.result(result, cx);
                    }
                });
            })
            .detach();
            return None;
        }
        // PopupMenu submenus: each level opens beside the row that holds it,
        // its first row level with that row, flipping left at the window edge.
        let size = win.viewport_size();
        let width = px(260.).min(size.width);
        let state = &self.metadata.get(&menu.pane)?["state"]["contextMenu"]["items"];
        let mut levels: Vec<&[Value]> = vec![state.as_array()?];
        for &i in &menu.path {
            levels.push(levels.last()?.get(i)?["items"].as_array()?);
        }
        let row_top = |items: &[Value], index: usize| {
            8. + items[..index].iter().map(|item| if item["type"] == 4 { context_menu::SEPARATOR } else { context_menu::ROW }).sum::<f32>()
        };
        let cancel =
            |ui: &mut Desktop, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Desktop>| {
                cx.stop_propagation();
                let r = ui.menu_select(None, cx);
                ui.result(r, cx);
            };
        let mut backdrop = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(cancel))
            .on_mouse_down(MouseButton::Right, cx.listener(cancel));
        let deepest = levels.len() - 1;
        let mut origin = menu.anchor;
        let mut parent_left: Option<Pixels> = None;
        for (level, items) in levels.iter().enumerate() {
            let height = px(items.iter().map(|item| if item["type"] == 4 { context_menu::SEPARATOR } else { context_menu::ROW }).sum::<f32>() + 18.)
                .min(size.height);
            let mut x = origin.x;
            if x + width > size.width {
                x = parent_left.map_or(size.width - width, |left| left - width + px(8.));
            }
            let at = point(x.max(px(0.)), origin.y.min(size.height - height).max(px(0.)));
            let mut list = div()
                .id(("browser-context-menu", level))
                .absolute()
                .left(at.x)
                .top(at.y)
                .w(width)
                .h(height)
                .overflow_y_scroll()
                .map(context_menu::panel)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            let open = menu.path.get(level).copied();
            for (index, item) in items.iter().enumerate() {
                if item["type"] == 4 {
                    list = list.child(context_menu::separator());
                    continue;
                }
                let enabled = item["enabled"] != false;
                let submenu = item["type"] == 5;
                let label = plain_label(item["label"].as_str().unwrap_or(""));
                let lit = open == Some(index) || (level == deepest && menu.selected == Some(index));
                list = list.child(
                    div()
                        .id(("browser-menu-item", level * 1000 + index))
                        .h(px(context_menu::ROW))
                        .px(px(6.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .when(lit, |d| d.bg(context_menu::hover()))
                        .when(!enabled, |d| d.text_color(context_menu::disabled()))
                        .child(div().w(px(16.)).flex().items_center().children(marker(item)))
                        .child(div().flex_1().truncate().child(label))
                        .when(submenu, |d| d.child("›"))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(context_menu::hover()))
                                // Hovering a row closes deeper levels and opens its submenu.
                                .on_hover(cx.listener(move |ui, hovered: &bool, _, cx| {
                                    if !*hovered { return; }
                                    if let Some(menu) = &mut ui.browser_menu.active {
                                        menu.path.truncate(level);
                                        if submenu {
                                            menu.path.push(index);
                                            menu.selected = None;
                                        } else {
                                            menu.selected = Some(index);
                                        }
                                    }
                                    cx.notify();
                                }))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    if let Some(menu) = &mut ui.browser_menu.active {
                                        menu.path.truncate(level);
                                        if submenu {
                                            menu.path.push(index);
                                            menu.selected = None;
                                            cx.notify();
                                            return;
                                        }
                                    }
                                    let r = ui.menu_select(Some(index), cx);
                                    ui.result(r, cx);
                                }))
                        }),
                );
            }
            backdrop = backdrop.child(list);
            if let Some(index) = open {
                parent_left = Some(at.x);
                origin = point(at.x + width - px(8.), at.y + px(row_top(items, index) - 8.));
            }
        }
        Some(backdrop)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AbandonedMenu, BTreeMap, LATE_CANCEL_TIMEOUT, LateCancelDecision, MAX_ABANDONED_MENUS,
        Menu, Point, Rc, State, cancel_command_request, cancel_menu_state,
        cancel_menu_state_for_panes, cancel_target, late_cancel_decision, marker,
        native_completion, native_release_cancel_target, native_rows, pane_id,
        pending_late_cancel, poll_abandoned_state, record_abandoned, replace_menu_state,
    };
    use gpui::PopupMenuItem;
    use serde_json::json;
    use std::collections::BTreeSet;
    use std::time::{Duration, Instant};

    fn menu(pane: u64, request: &str, native: bool) -> Menu {
        Menu {
            pane,
            request: request.into(),
            anchor: Point::default(),
            path: Vec::new(),
            selected: None,
            native: std::cell::Cell::new(native),
            native_answered: Rc::new(std::cell::Cell::new(false)),
            _on_release: None,
        }
    }

    fn state_with(active: Option<Menu>) -> State {
        State { active, ..Default::default() }
    }

    #[test]
    fn menu_labels_drop_access_keys_and_keep_ampersands() {
        for (label, shown) in [("&Back", "Back"), ("Emoji && Symbols", "Emoji & Symbols"), ("A&&&B", "A&B"), ("", "")] {
            assert_eq!(super::plain_label(label), shown);
        }
    }

    #[test]
    fn the_shown_native_menu_answers_its_choice() {
        let shown = menu(7, "a", true);
        assert_eq!(native_completion(Some(&shown), 7, "a", 3, 3, 1, 1, false, Some(Some("a"))), (true, true));
        // Chromium may already have moved on; the menu shown here still answers.
        assert_eq!(native_completion(Some(&shown), 7, "a", 3, 3, 1, 1, false, Some(None)), (true, true));
    }

    #[test]
    fn a_menu_closed_here_still_answers_while_chromium_shows_it() {
        // A tab switch cleared the menu here; Chromium still waits for this request.
        assert_eq!(native_completion(None, 7, "a", 3, 3, 1, 1, false, Some(Some("a"))), (false, true));
        assert_eq!(native_completion(None, 7, "a", 3, 3, 1, 1, false, Some(Some("b"))), (false, false));
        assert_eq!(native_completion(None, 7, "a", 3, 3, 1, 1, false, Some(None)), (false, false));
    }

    #[test]
    fn a_stale_completion_keeps_the_newer_menu_and_sends_nothing() {
        let newer = menu(7, "b", true);
        assert_eq!(native_completion(Some(&newer), 7, "a", 3, 3, 1, 1, false, Some(Some("b"))), (false, false), "older menu on the same pane");
        let other_pane = menu(8, "a", true);
        assert_eq!(native_completion(Some(&other_pane), 7, "a", 3, 3, 1, 1, false, Some(Some("a"))).0, false);
        let in_app = menu(7, "a", false);
        assert_eq!(native_completion(Some(&in_app), 7, "a", 3, 3, 1, 1, false, None).0, false, "an in-app menu is not this one");
    }

    #[test]
    fn a_reconnect_session_change_already_answered_or_vanished_pane_sends_nothing() {
        let shown = menu(7, "a", true);
        assert_eq!(native_completion(Some(&shown), 7, "a", 3, 4, 1, 1, false, Some(Some("a"))), (true, false), "before a reconnect");
        assert_eq!(native_completion(Some(&shown), 7, "a", 3, 3, 1, 2, false, Some(Some("a"))), (true, false), "before a session switch/close");
        assert_eq!(native_completion(Some(&shown), 7, "a", 3, 3, 1, 1, true, Some(Some("a"))), (true, false), "already cancelled before switch/release");
        assert_eq!(native_completion(Some(&shown), 7, "a", 3, 3, 1, 1, false, None), (true, false), "the pane is gone");
        assert_eq!(native_completion(None, 7, "a", 3, 3, 1, 1, false, None), (false, false));
    }

    #[test]
    fn native_rows_preserves_submenus_disabled_items_markers_and_strips_mnemonics() {
        let items = [
            json!({
                "id": 100,
                "type": 5,
                "label": "&Speech",
                "items": [
                    {"id": 101, "type": 1, "label": "&Start Speaking"},
                    {"id": 102, "type": 1, "label": "Stop Speaking", "enabled": false},
                ],
            }),
            json!({"type": 4}),
            json!({"id": 201, "type": 2, "label": "&Check On", "checked": true}),
            json!({"id": 202, "type": 2, "label": "Check Off", "checked": false}),
            json!({"id": 203, "type": 3, "label": "&Radio On", "checked": true}),
            json!({"id": -1, "type": 1, "label": "&Cancel"}),
            json!({"type": 5, "label": "Empty", "enabled": false}),
            json!({"id": 204, "type": 3, "label": "Radio Off", "checked": false}),
            json!({"id": 205, "type": 1, "label": "&Plain Checked", "checked": true}),
            json!({"type": 1, "label": "No Id"}),
        ];
        let rows = native_rows(&items);
        assert_eq!(rows.len(), 10);

        match &rows[0] {
            PopupMenuItem::Submenu { label, enabled, items: children } => {
                assert_eq!(label, "Speech");
                assert!(*enabled);
                assert_eq!(children.len(), 2);
                assert!(matches!(
                    &children[0],
                    PopupMenuItem::Action { tag: 101, label, enabled: true, checked: false, icon_svg: None }
                        if label == "Start Speaking"
                ));
                assert!(matches!(
                    &children[1],
                    PopupMenuItem::Action { tag: 102, label, enabled: false, checked: false, icon_svg: None }
                        if label == "Stop Speaking"
                ));
            }
            other => panic!("expected Speech submenu, got {other:?}"),
        }
        assert!(matches!(rows[1], PopupMenuItem::Separator));
        assert!(matches!(
            &rows[2],
            PopupMenuItem::Action { tag: 201, label, enabled: true, checked: true, icon_svg: None }
                if label == "Check On"
        ));
        assert!(matches!(
            &rows[3],
            PopupMenuItem::Action { tag: 202, label, enabled: true, checked: false, icon_svg: None }
                if label == "Check Off"
        ));
        assert!(matches!(
            &rows[4],
            PopupMenuItem::Action { tag: 203, label, enabled: true, checked: true, icon_svg: None }
                if label == "Radio On"
        ));
        assert!(matches!(
            &rows[5],
            PopupMenuItem::Action { tag, label, enabled: true, checked: false, icon_svg: None }
                if *tag == usize::MAX && label == "Cancel"
        ));
        assert!(matches!(
            &rows[6],
            PopupMenuItem::Submenu { label, enabled: false, items: children }
                if label == "Empty" && children.is_empty()
        ));
        assert!(matches!(
            &rows[7],
            PopupMenuItem::Action { tag: 204, label, enabled: true, checked: false, icon_svg: None }
                if label == "Radio Off"
        ));
        assert!(matches!(
            &rows[8],
            PopupMenuItem::Action { tag: 205, label, enabled: true, checked: false, icon_svg: None }
                if label == "Plain Checked"
        ));
        assert!(matches!(
            &rows[9],
            PopupMenuItem::Action { tag, label, enabled: true, checked: false, icon_svg: None }
                if *tag == usize::MAX && label == "No Id"
        ));

        assert!(marker(&items[0]).is_none(), "submenu has no marker");
        assert!(marker(&items[1]).is_none(), "separator has no marker");
        assert!(marker(&items[2]).is_some(), "checked check item renders a marker");
        assert!(marker(&items[3]).is_some(), "unchecked check item renders a marker");
        assert!(marker(&items[4]).is_some(), "checked radio item renders a marker");
        assert!(marker(&items[5]).is_none(), "normal action has no marker");
        assert!(marker(&items[7]).is_some(), "unchecked radio item renders a marker");
        assert!(marker(&items[8]).is_none(), "normal action with checked=true has no marker");
    }

    #[test]
    fn browser_menu_key_op_guards_repeat_close_and_activation_while_allowing_arrow_repeat() {
        use super::{BrowserMenuKeyOp, browser_menu_key_op};
        use graffitty_client_core::input::KeyAction;

        assert_eq!(browser_menu_key_op("escape", KeyAction::Press, true, false, false), BrowserMenuKeyOp::CloseSubmenu);
        assert_eq!(browser_menu_key_op("escape", KeyAction::Repeat, true, false, false), BrowserMenuKeyOp::Ignore);
        assert_eq!(browser_menu_key_op("escape", KeyAction::Repeat, false, false, false), BrowserMenuKeyOp::Ignore);
        assert_eq!(browser_menu_key_op("escape", KeyAction::Press, false, false, false), BrowserMenuKeyOp::CloseMenu);
        assert_eq!(browser_menu_key_op("escape", KeyAction::Release, false, false, false), BrowserMenuKeyOp::Ignore);

        assert_eq!(browser_menu_key_op("left", KeyAction::Press, true, false, false), BrowserMenuKeyOp::CloseSubmenu);
        assert_eq!(browser_menu_key_op("left", KeyAction::Repeat, true, false, false), BrowserMenuKeyOp::Ignore);
        assert_eq!(browser_menu_key_op("left", KeyAction::Press, false, false, false), BrowserMenuKeyOp::Ignore);

        for key in ["enter", "space"] {
            assert_eq!(browser_menu_key_op(key, KeyAction::Press, false, true, false), BrowserMenuKeyOp::Activate);
            assert_eq!(browser_menu_key_op(key, KeyAction::Repeat, false, true, false), BrowserMenuKeyOp::Ignore);
            assert_eq!(browser_menu_key_op(key, KeyAction::Release, false, true, false), BrowserMenuKeyOp::Ignore);
            assert_eq!(browser_menu_key_op(key, KeyAction::Press, false, false, false), BrowserMenuKeyOp::Ignore);
        }
        assert_eq!(browser_menu_key_op("right", KeyAction::Press, false, true, true), BrowserMenuKeyOp::OpenSubmenu);
        assert_eq!(browser_menu_key_op("right", KeyAction::Repeat, false, true, true), BrowserMenuKeyOp::Ignore);
        assert_eq!(browser_menu_key_op("right", KeyAction::Press, false, true, false), BrowserMenuKeyOp::Ignore);

        assert_eq!(browser_menu_key_op("up", KeyAction::Press, false, false, false), BrowserMenuKeyOp::Navigate(true));
        assert_eq!(browser_menu_key_op("up", KeyAction::Repeat, false, false, false), BrowserMenuKeyOp::Navigate(true));
        assert_eq!(browser_menu_key_op("up", KeyAction::Release, false, false, false), BrowserMenuKeyOp::Ignore);
        assert_eq!(browser_menu_key_op("down", KeyAction::Press, false, false, false), BrowserMenuKeyOp::Navigate(false));
        assert_eq!(browser_menu_key_op("down", KeyAction::Repeat, false, false, false), BrowserMenuKeyOp::Navigate(false));
        assert_eq!(browser_menu_key_op("down", KeyAction::Release, false, false, false), BrowserMenuKeyOp::Ignore);
    }

    #[test]
    fn cancel_target_resolves_in_app_and_native_menus_and_guards_stale_state() {
        let pane = pane_id::CHROMIUM_BASE + 1;
        let owner = 3;
        let metadata = BTreeMap::from([(
            pane,
            json!({
                "owner": owner,
                "state": {
                    "contextMenu": {
                        "id": 18,
                        "request": "req-1",
                        "items": [{"id": 101, "type": 1, "label": "Start Speaking"}],
                    }
                }
            }),
        )]);

        let mut in_app = menu(pane, "req-1", false);
        in_app.path.push(0);
        assert_eq!(cancel_target(Some(&in_app), &metadata, false, |_| true), Some((pane, owner, 18)));
        assert_eq!(cancel_target(Some(&in_app), &metadata, true, |_| true), Some((pane, owner, 18)));

        let native = menu(pane, "req-1", true);
        assert_eq!(cancel_target(Some(&native), &metadata, false, |_| true), None);
        assert_eq!(cancel_target(Some(&native), &metadata, true, |_| true), Some((pane, owner, 18)));

        let stale_request = menu(pane, "req-old", false);
        assert_eq!(cancel_target(Some(&stale_request), &metadata, true, |_| true), None);
        assert_eq!(cancel_target(None, &metadata, true, |_| true), None);
        assert_eq!(cancel_target(Some(&in_app), &metadata, true, |id| id != pane), None);
        assert_eq!(cancel_target(Some(&in_app), &metadata, true, |id| id != owner), None);

        let empty_items = BTreeMap::from([(
            pane,
            json!({"owner": owner, "state": {"contextMenu": {"id": 18, "request": "req-1", "items": []}}}),
        )]);
        assert_eq!(cancel_target(Some(&in_app), &empty_items, true, |_| true), None);

        let missing_owner = BTreeMap::from([(
            pane,
            json!({"state": {"contextMenu": {"id": 18, "request": "req-1", "items": [{"id": 1}]}}}),
        )]);
        assert_eq!(cancel_target(Some(&in_app), &missing_owner, true, |_| true), None);
    }

    #[test]
    fn cancel_command_request_formats_chromium_context_menu_cancel_rpc() {
        let pane = pane_id::CHROMIUM_BASE + 1;
        assert_eq!(
            cancel_command_request(3, pane, 18),
            json!({
                "type": "rpc",
                "session": 3,
                "method": "chromium.command",
                "params": {
                    "chromium": "c1",
                    "action": "context-menu-select",
                    "args": {"menu_id": 18, "command_id": -1},
                },
            })
        );
    }

    #[test]
    fn cancel_menu_state_tracks_request_ticket_and_respects_native_flag() {
        let pane = pane_id::CHROMIUM_BASE + 1;
        let owner = 3;
        let metadata = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane,
                json!({
                    "owner": owner,
                    "state": {
                        "contextMenu": {
                            "id": 18,
                            "request": "req-1",
                            "items": [{"id": 101, "type": 1, "label": "Start Speaking"}],
                        }
                    }
                }),
            ),
        ]);
        let transferred = BTreeSet::new();

        let mut state = state_with(Some(menu(pane, "req-1", false)));
        let mut requests = Vec::new();
        let mut sent = Vec::new();
        let pending = cancel_menu_state(&mut state, &metadata, false, true, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(77)
        })
        .unwrap();
        assert!(state.active.is_none());
        assert_eq!(pending, None);
        assert_eq!(sent, vec![cancel_command_request(owner, pane, 18)]);
        assert_eq!(requests, vec![(77, None)]);

        // Leaving a tab clears the active native slot (so keys are not swallowed
        // on the new tab) while omitting `-1` and keeping the detached native
        // menu tracked for pre-switch/transfer/release cancellation.
        let native_menu = menu(pane, "req-1", true);
        let native_answered = native_menu.native_answered.clone();
        let mut native_state = state_with(Some(native_menu));
        requests.clear();
        sent.clear();
        let pending = cancel_menu_state(&mut native_state, &metadata, false, true, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(78)
        })
        .unwrap();
        assert!(native_state.active.is_none());
        assert_eq!(native_state.detached_native.len(), 1);
        assert!(!native_answered.get());
        assert_eq!(pending, None);
        assert!(sent.is_empty());
        assert!(requests.is_empty());
        assert_eq!(
            native_completion(native_state.active.as_ref(), pane, "req-1", 3, 3, 1, 1, false, Some(Some("req-1"))),
            (false, true),
        );
        // Window release still resolves the detached native menu target.
        assert_eq!(
            native_release_cancel_target(pane, "req-1", 18, 3, 3, 1, 1, &metadata, |_| true),
            Some((pane, owner, 18)),
        );
        // Pre-session-switch (`include_native = true`) cancels the detached native menu
        // and marks it answered so completion/release guards never double-send.
        let pending = cancel_menu_state(&mut native_state, &metadata, true, true, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(79)
        })
        .unwrap();
        assert!(native_state.detached_native.is_empty());
        assert!(native_answered.get());
        assert_eq!(pending, None);
        assert_eq!(sent, vec![cancel_command_request(owner, pane, 18)]);
        assert_eq!(requests, vec![(79, None)]);

        let release_native = menu(pane, "req-1", true);
        let release_answered = release_native.native_answered.clone();
        let mut release_native_state = state_with(Some(release_native));
        requests.clear();
        sent.clear();
        let pending = cancel_menu_state(&mut release_native_state, &metadata, true, true, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(88)
        })
        .unwrap();
        assert!(release_native_state.active.is_none());
        assert!(release_answered.get());
        assert_eq!(pending, None);
        assert_eq!(sent, vec![cancel_command_request(owner, pane, 18)]);
        assert_eq!(requests, vec![(88, None)]);

        // Cancelling an unarrived in-app request clears the slot and returns it for late cancel.
        let mut unarrived_state = state_with(Some(menu(pane, "req-pending", false)));
        requests.clear();
        sent.clear();
        let pending = cancel_menu_state(&mut unarrived_state, &metadata, false, true, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(89)
        })
        .unwrap();
        assert!(unarrived_state.active.is_none());
        assert_eq!(pending, Some((pane, "req-pending".to_owned())));
        assert!(sent.is_empty());
        assert!(requests.is_empty());

        // Transiently blocked arrived in-app menu (`media_ready == false`) also queues for late cancel.
        let mut blocked_state = state_with(Some(menu(pane, "req-1", false)));
        let pending = cancel_menu_state(&mut blocked_state, &metadata, false, false, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(90)
        })
        .unwrap();
        assert!(blocked_state.active.is_none());
        assert_eq!(pending, Some((pane, "req-1".to_owned())));
        assert!(sent.is_empty());
        assert!(requests.is_empty());

        // Transport errors still clear the slot and do not push a phantom ticket.
        let mut failing_state = state_with(Some(menu(pane, "req-1", false)));
        requests.clear();
        let err = cancel_menu_state(&mut failing_state, &metadata, false, true, &transferred, &mut requests, |_| {
            Err(anyhow::anyhow!("disconnected"))
        });
        assert!(err.is_err());
        assert!(failing_state.active.is_none());
        assert!(requests.is_empty());
    }

    #[test]
    fn replace_menu_state_cancels_previous_pane_in_app_menu_before_installing_next() {
        let pane_a = pane_id::CHROMIUM_BASE + 1;
        let pane_b = pane_id::CHROMIUM_BASE + 2;
        let owner = 3;
        let metadata = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane_a,
                json!({
                    "owner": owner,
                    "state": {
                        "contextMenu": {
                            "id": 18,
                            "request": "req-a",
                            "items": [{"id": 101, "type": 1, "label": "Start Speaking"}],
                        }
                    }
                }),
            ),
            (pane_b, json!({"owner": owner, "state": {}})),
        ]);
        let transferred = BTreeSet::new();

        let mut state = state_with(Some(menu(pane_a, "req-a", false)));
        let mut requests = Vec::new();
        let mut sent = None;
        let pending = replace_menu_state(
            &mut state,
            &metadata,
            true,
            &transferred,
            &mut requests,
            |req| {
                sent = Some(req);
                Ok(41)
            },
            menu(pane_b, "req-b", false),
        )
        .unwrap();
        assert_eq!(pending, None);
        assert_eq!(sent, Some(cancel_command_request(owner, pane_a, 18)));
        assert_eq!(requests, vec![(41, None)]);
        assert_eq!(state.active.as_ref().map(|m| (m.pane, m.request.as_str())), Some((pane_b, "req-b")));

        // Replacing an unarrived request sends nothing now but returns it for delayed `-1`.
        sent = None;
        let pending = replace_menu_state(
            &mut state,
            &metadata,
            true,
            &transferred,
            &mut requests,
            |req| {
                sent = Some(req);
                Ok(42)
            },
            menu(pane_a, "req-a2", false),
        )
        .unwrap();
        assert_eq!(pending, Some((pane_b, "req-b".to_owned())));
        assert!(sent.is_none());
        assert_eq!(requests, vec![(41, None)]);
        assert_eq!(state.active.as_ref().map(|m| (m.pane, m.request.as_str())), Some((pane_a, "req-a2")));

        // Replacing a native menu leaves cancellation to its OS completion task / release guard
        // and records it in `detached_native`.
        state = state_with(Some(menu(pane_a, "req-a", true)));
        let pending = replace_menu_state(
            &mut state,
            &metadata,
            true,
            &transferred,
            &mut requests,
            |req| {
                sent = Some(req);
                Ok(43)
            },
            menu(pane_b, "req-b2", false),
        )
        .unwrap();
        assert_eq!(pending, None);
        assert!(sent.is_none());
        assert_eq!(requests, vec![(41, None)]);
        assert_eq!(state.detached_native.len(), 1);
        assert_eq!(state.active.as_ref().map(|m| (m.pane, m.request.as_str())), Some((pane_b, "req-b2")));

        // Even if cancelling the prior pane fails, the replacement request is installed.
        state = state_with(Some(menu(pane_a, "req-a", false)));
        let err = replace_menu_state(
            &mut state,
            &metadata,
            true,
            &transferred,
            &mut requests,
            |_| Err(anyhow::anyhow!("disconnected")),
            menu(pane_b, "req-b3", false),
        );
        assert!(err.is_err());
        assert_eq!(requests, vec![(41, None)]);
        assert_eq!(state.active.as_ref().map(|m| (m.pane, m.request.as_str())), Some((pane_b, "req-b3")));
    }

    #[test]
    fn late_cancel_decision_waits_across_transient_workspace_requests_and_guards_stale_state() {
        let pane_a = pane_id::CHROMIUM_BASE + 1;
        let pane_b = pane_id::CHROMIUM_BASE + 2;
        let owner = 3;
        let now = Instant::now();
        let entry = AbandonedMenu {
            pane: pane_a,
            request: "req-a".into(),
            generation: 5,
            workspace: "ws-1".into(),
            deadline: now + LATE_CANCEL_TIMEOUT,
        };
        let transferred = BTreeSet::new();

        // Still waiting while pane_a has not yet reported req-a (empty or older request).
        let before = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane_a,
                json!({"owner": owner, "state": {"contextMenu": {"id": 17, "request": "req-old", "items": []}}}),
            ),
        ]);
        let other = menu(pane_b, "req-b", false);
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, Some(&other), &before, &transferred),
            LateCancelDecision::Wait,
        );
        // Transient `!media_ready` (e.g., an unrelated in-flight workspace request) must Wait, not Drop.
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", false, Some(&other), &before, &transferred),
            LateCancelDecision::Wait,
        );
        assert_eq!(
            pending_late_cancel(Some(&menu(pane_a, "req-a", false)), &before, |_| true),
            Some((pane_a, "req-a".to_owned())),
        );
        assert_eq!(
            pending_late_cancel(Some(&menu(pane_a, "req-old", false)), &before, |_| true),
            None,
            "already-delivered empty request is not pending",
        );
        assert_eq!(
            pending_late_cancel(Some(&menu(pane_a, "req-a", true)), &before, |_| true),
            None,
        );
        assert_eq!(
            pending_late_cancel(Some(&menu(pane_a, "req-a", false)), &before, |id| id != owner),
            None,
        );

        // Delayed arrival after overwrite (pane_b) or blur (active_menu == None) cancels with `-1`,
        // but waits if `media_ready` is transiently false and cancels once `media_ready` returns.
        let arrived = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane_a,
                json!({
                    "owner": owner,
                    "state": {
                        "contextMenu": {
                            "id": 18,
                            "request": "req-a",
                            "items": [{"id": 101, "type": 1, "label": "Start Speaking"}],
                        }
                    }
                }),
            ),
        ]);
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", false, Some(&other), &arrived, &transferred),
            LateCancelDecision::Wait,
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, Some(&other), &arrived, &transferred),
            LateCancelDecision::Cancel { pane: pane_a, owner, menu_id: 18 },
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, None, &arrived, &transferred),
            LateCancelDecision::Cancel { pane: pane_a, owner, menu_id: 18 },
        );
        let newer_same_pane = menu(pane_a, "req-a2", false);
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, Some(&newer_same_pane), &arrived, &transferred),
            LateCancelDecision::Cancel { pane: pane_a, owner, menu_id: 18 },
        );

        // Superseded on the same pane drops without waiting for timeout.
        let superseded = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane_a,
                json!({
                    "owner": owner,
                    "state": {
                        "contextMenu": {
                            "id": 19,
                            "request": "req-a2",
                            "items": [{"id": 101, "type": 1, "label": "Start Speaking"}],
                        }
                    }
                }),
            ),
        ]);
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, Some(&newer_same_pane), &superseded, &transferred),
            LateCancelDecision::Drop,
        );

        // Empty items, reconnect, workspace switch, expiry, transferred/vanished pane or owner, or active match all drop.
        let dismissed = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane_a,
                json!({"owner": owner, "state": {"contextMenu": {"id": 18, "request": "req-a", "items": []}}}),
            ),
        ]);
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, None, &dismissed, &transferred),
            LateCancelDecision::Drop,
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 6, "ws-1", true, None, &arrived, &transferred),
            LateCancelDecision::Drop,
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-2", true, None, &arrived, &transferred),
            LateCancelDecision::Drop,
        );
        assert_eq!(
            late_cancel_decision(&entry, now + LATE_CANCEL_TIMEOUT, 5, "ws-1", true, None, &arrived, &transferred),
            LateCancelDecision::Drop,
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, None, &arrived, &BTreeSet::from([pane_a])),
            LateCancelDecision::Drop,
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, None, &arrived, &BTreeSet::from([owner])),
            LateCancelDecision::Drop,
        );
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, None, &BTreeMap::new(), &transferred),
            LateCancelDecision::Drop,
        );
        let same_active = menu(pane_a, "req-a", false);
        assert_eq!(
            late_cancel_decision(&entry, now, 5, "ws-1", true, Some(&same_active), &arrived, &transferred),
            LateCancelDecision::Drop,
        );
    }

    #[test]
    fn record_abandoned_caps_and_prunes_normal_click_spam_and_polls_on_arrival() {
        let pane = pane_id::CHROMIUM_BASE + 1;
        let owner = 3;
        let start = Instant::now();
        let mut state = State::default();

        for i in 0..(MAX_ABANDONED_MENUS + 10) {
            record_abandoned(
                &mut state.abandoned,
                AbandonedMenu {
                    pane,
                    request: format!("req-{i}"),
                    generation: 2,
                    workspace: "ws-1".into(),
                    deadline: start + LATE_CANCEL_TIMEOUT,
                },
                start,
            );
        }
        assert_eq!(state.abandoned.len(), MAX_ABANDONED_MENUS);
        assert_eq!(state.abandoned.first().map(|e| e.request.as_str()), Some("req-10"));
        assert_eq!(state.abandoned.last().map(|e| e.request.as_str()), Some("req-25"));

        // Polling while `!media_ready` keeps entries; once `media_ready` returns and `req-25` arrives,
        // it sends `-1` once and removes `req-25`.
        let arrived = BTreeMap::from([
            (owner, json!({"id": owner})),
            (
                pane,
                json!({
                    "owner": owner,
                    "state": {
                        "contextMenu": {
                            "id": 44,
                            "request": "req-25",
                            "items": [{"id": 101, "type": 1, "label": "Inspect"}],
                        }
                    }
                }),
            ),
        ]);
        let transferred = BTreeSet::new();
        let mut requests = Vec::new();
        let mut sent = Vec::new();
        poll_abandoned_state(&mut state, start, 2, "ws-1", false, &arrived, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(1)
        })
        .unwrap();
        assert!(sent.is_empty());
        assert_eq!(state.abandoned.len(), MAX_ABANDONED_MENUS);

        poll_abandoned_state(&mut state, start, 2, "ws-1", true, &arrived, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(99)
        })
        .unwrap();
        assert_eq!(sent, vec![cancel_command_request(owner, pane, 44)]);
        assert_eq!(requests, vec![(99, None)]);
        assert_eq!(state.abandoned.len(), MAX_ABANDONED_MENUS - 1);

        // Expired entries prune on the next poll or insert.
        poll_abandoned_state(
            &mut state,
            start + LATE_CANCEL_TIMEOUT + Duration::from_millis(1),
            2,
            "ws-1",
            true,
            &arrived,
            &transferred,
            &mut requests,
            |_| Ok(100),
        )
        .unwrap();
        assert!(state.abandoned.is_empty());
    }

    #[test]
    fn cancel_menu_state_for_panes_clears_only_transferred_panes_and_guards_native_release() {
        let pane_a = pane_id::CHROMIUM_BASE + 1;
        let pane_b = pane_id::CHROMIUM_BASE + 2;
        let owner_a = 3;
        let owner_b = 4;
        let metadata = BTreeMap::from([
            (owner_a, json!({"id": owner_a})),
            (owner_b, json!({"id": owner_b})),
            (
                pane_a,
                json!({
                    "owner": owner_a,
                    "state": {
                        "contextMenu": {
                            "id": 18,
                            "request": "req-a",
                            "items": [{"id": 101, "type": 1, "label": "Inspect"}],
                        }
                    }
                }),
            ),
            (
                pane_b,
                json!({
                    "owner": owner_b,
                    "state": {
                        "contextMenu": {
                            "id": 22,
                            "request": "req-b",
                            "items": [{"id": 102, "type": 1, "label": "Copy"}],
                        }
                    }
                }),
            ),
        ]);
        let transferred = BTreeSet::new();
        let now = Instant::now();

        let native_a = menu(pane_a, "req-a", true);
        let native_a_answered = native_a.native_answered.clone();
        let mut state = state_with(Some(native_a));
        let mut requests = Vec::new();
        // Detach native_a by replacing with active in-app menu on pane_b.
        replace_menu_state(
            &mut state,
            &metadata,
            true,
            &transferred,
            &mut requests,
            |_| Ok(1),
            menu(pane_b, "req-b", false),
        )
        .unwrap();
        record_abandoned(
            &mut state.abandoned,
            AbandonedMenu {
                pane: pane_a,
                request: "req-a-old".into(),
                generation: 1,
                workspace: "ws-1".into(),
                deadline: now + LATE_CANCEL_TIMEOUT,
            },
            now,
        );
        record_abandoned(
            &mut state.abandoned,
            AbandonedMenu {
                pane: pane_b,
                request: "req-b-old".into(),
                generation: 1,
                workspace: "ws-1".into(),
                deadline: now + LATE_CANCEL_TIMEOUT,
            },
            now,
        );

        // Transferring owner_a cancels pane_a's detached native menu and drops pane_a's abandoned entry,
        // while keeping pane_b's active menu and abandoned entry intact.
        let mut sent = Vec::new();
        cancel_menu_state_for_panes(&mut state, &[owner_a], &metadata, true, &transferred, &mut requests, |req| {
            sent.push(req);
            Ok(55)
        })
        .unwrap();
        assert!(native_a_answered.get());
        assert_eq!(sent, vec![cancel_command_request(owner_a, pane_a, 18)]);
        assert_eq!(requests, vec![(55, None)]);
        assert!(state.detached_native.is_empty());
        assert_eq!(state.active.as_ref().map(|m| m.pane), Some(pane_b));
        assert_eq!(state.abandoned.len(), 1);
        assert_eq!(state.abandoned[0].pane, pane_b);

        // Session epoch or generation mismatch blocks native_release_cancel_target.
        assert_eq!(
            native_release_cancel_target(pane_b, "req-b", 22, 1, 1, 2, 2, &metadata, |_| true),
            Some((pane_b, owner_b, 22)),
        );
        assert_eq!(
            native_release_cancel_target(pane_b, "req-b", 22, 1, 1, 2, 3, &metadata, |_| true),
            None,
        );
        assert_eq!(
            native_release_cancel_target(pane_b, "req-b", 22, 1, 2, 2, 2, &metadata, |_| true),
            None,
        );
        assert_eq!(
            native_release_cancel_target(pane_b, "req-b", 99, 1, 1, 2, 2, &metadata, |_| true),
            None,
        );
    }
}
