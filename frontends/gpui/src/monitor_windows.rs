//! Present one server subtab slot per work window in the same session.
use super::*;
use graffitty_workspace_core::state::Subtabs;
use std::cell::RefCell;
use std::time::{Duration, Instant};

gpui::actions!(view, [MultiMonitor]);

/// Display identity and usable geometry in platform enumeration order.
pub(super) fn display_layout(displays: &[Rc<dyn gpui::PlatformDisplay>]) -> Vec<(DisplayId, Bounds<Pixels>, Bounds<Pixels>)> {
    displays.iter().map(|display| (display.id(), display.desktop_bounds(), display.visible_bounds())).collect()
}

struct GroupState {
    windows: Vec<WindowHandle<Desktop>>,
    /// Weak entities parallel to `windows`, keyed by `WindowId`, for borrow-safe `try_read`.
    entities: BTreeMap<WindowId, WeakEntity<Desktop>>,
    /// Active slot assignment per window, kept in sync with each `Member.slot`.
    slots: BTreeMap<WindowId, usize>,
    /// Layout when Multi-Monitor started, including same-count monitor changes.
    display_layout: Vec<(DisplayId, Bounds<Pixels>, Bounds<Pixels>)>,
    next_display_check: Instant,
    /// Workspace the group is presenting (or switching to).
    workspace: String,
    /// Previous workspace to fall back to if resizing the destination workspace fails.
    previous_workspace: String,
    /// True while switching sessions and awaiting primary topology / subtab resize.
    switching_session: bool,
    /// Peer windows currently asked to switch to a target workspace.
    following: BTreeMap<WindowId, String>,
    /// In-flight `session_switch` follow tickets per window: `(ticket, target_workspace, attempt)`.
    follow_tickets: BTreeMap<WindowId, (u64, String, (String, u64))>,
    /// Last failed `session_switch` follow attempt per window (`(workspace,
    /// catalog_revision)`):failed_follows`, to retry after disconnect/catalog changes without
    /// spinning on permanent rejections.
    failed_follows: BTreeMap<WindowId, (String, u64)>,
    /// Newly opened or following secondary windows awaiting their initial workspace
    /// topology sync so they adopt `active_family` without pushing `pending_monitor_family_tab`
    /// back to primary.
    pending_initial: std::collections::BTreeSet<WindowId>,
    /// Connected group windows whose workspace was cleared by `session_closed`
    /// and are awaiting primary's `follow_session` switch.
    closed_peers: std::collections::BTreeSet<WindowId>,
    /// Next periodic reconcile / disconnected-peer follow check.
    next_reconcile: Option<std::time::Instant>,
    /// In-flight `subtab_positions` resize on primary during session switch:
    /// `(ticket, target_workspace, expected_revision, needed_slots)`.
    resize_ticket: Option<(u64, String, u64, usize)>,
    /// Last failed session-switch resize attempt, to avoid tight retry loops.
    failed_resize: Option<(String, u64, usize)>,
    /// The index belongs to this session's newest layout. Peers can be behind.
    family_layout: Option<(u64, Subtabs)>,
    active_family: usize,
    /// Last primary snapshot revision used to assign slots.
    last_revision: Option<u64>,
    /// Shared per-tab camera cache preserved across slot swaps (`MonitorSubtabs._store_cameras`).
    cameras: BTreeMap<u64, (framing::FrameMode, framing::Navigation)>,
    /// Workspace `cameras` belongs to.
    camera_workspace: String,
    /// Configured number of windows in the group.
    window_count: usize,
    /// Guards against re-entrant teardown.
    stopping: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SwitchResizeAction {
    WaitInFlight,
    SendResize(usize),
    ReleaseAfterFailure,
    Finalize,
}

impl GroupState {
    /// Whichever window sees a revision first advances the selection once.
    fn observe_family(&mut self, workspace: &str, revision: u64, next: &Subtabs) -> bool {
        if self.stopping || self.switching_session || self.workspace != workspace {
            return false;
        }
        if let Some((seen, previous)) = &mut self.family_layout {
            if revision <= *seen { return true }
            *seen = revision;
            if previous.families == next.families { return true }
            self.active_family = retained_family(self.active_family, previous, next);
            previous.clone_from(next);
        } else {
            self.active_family = self.active_family.min(next.families.len().saturating_sub(1));
            self.family_layout = Some((revision, next.clone()));
        }
        true
    }

    fn family_for(&self, layout: &Subtabs) -> Option<usize> {
        let (_, latest) = self.family_layout.as_ref()?;
        layout.family_from(latest, self.active_family)
    }

    /// A click can come from an older view. Never publish its ordinal into a newer layout.
    fn choose_family(&mut self, workspace: &str, revision: u64, layout: &Subtabs, family: usize) -> bool {
        if !self.observe_family(workspace, revision, layout) { return false }
        let Some((_, latest)) = &self.family_layout else { return false };
        let Some(index) = latest.family_from(layout, family) else { return false };
        self.active_family = index;
        true
    }

    fn on_connection_changed(&mut self, id: WindowId, primary: bool) {
        self.follow_tickets.remove(&id);
        self.following.remove(&id);
        self.failed_follows.remove(&id);
        self.next_reconcile = None;
        if primary {
            // Preserve `switching_session` so automatic reattachment to
            // `self.workspace` still finishes any pending `subtab_positions` resize.
            self.resize_ticket = None;
            self.failed_resize = None;
            self.last_revision = None;
            if let Some((revision, _)) = &mut self.family_layout {
                *revision = 0;
            }
        }
    }

    fn on_window_closed(&mut self, closed_id: WindowId, was_primary: bool, remaining: usize) {
        self.entities.remove(&closed_id);
        self.slots.remove(&closed_id);
        self.following.remove(&closed_id);
        self.follow_tickets.remove(&closed_id);
        self.failed_follows.remove(&closed_id);
        self.pending_initial.remove(&closed_id);
        self.closed_peers.remove(&closed_id);
        self.window_count = remaining;
        if was_primary {
            // The closed primary owned any in-flight `subtab_positions` resize.
            self.resize_ticket = None;
            self.failed_resize = None;
            self.last_revision = None;
            self.next_reconcile = None;
        }
    }

    fn reconcile_after_close(&mut self, order: &[WindowId], slot_count: usize, revision: u64) {
        // A destination awaiting resize can still have just one slot.
        // Preserve surviving assignments until the switch finalizes.
        if self.switching_session {
            return;
        }
        reconcile_slots(order, &mut self.slots, slot_count);
        self.last_revision = Some(revision);
    }

    fn finalize_switch(&mut self, family: usize, revision: u64) -> Option<u64> {
        self.switching_session = false;
        self.family_layout = None;
        self.active_family = family;
        self.last_revision = Some(revision);
        self.failed_resize = None;
        self.resize_ticket.take().map(|(ticket, _, _, _)| ticket)
    }

    fn on_session_closed(&mut self, id: WindowId, closed_workspace: &str) {
        if self.stopping {
            return;
        }
        self.closed_peers.insert(id);
        if !closed_workspace.is_empty() && self.workspace == closed_workspace {
            self.workspace.clear();
            self.switching_session = false;
            self.following.clear();
            self.follow_tickets.clear();
            self.failed_follows.clear();
            self.resize_ticket = None;
            self.failed_resize = None;
        }
    }

    /// Record a failed `session_switch` follow reply and return primary's live
    /// workspace to fall back to when primary failed to reach `target_ws`.
    ///
    /// Does not gate fallback on `workspace_topology_ready`: `follow_session`
    /// only retargets `group.workspace` and peers, while Step 3 waits for
    /// topology before resizing or finalizing. Waiting on topology here would
    /// wedge `switching_session` if primary reconnected to a different session
    /// and the follow error arrived before the first snapshot.
    fn handle_follow_error(
        &mut self,
        window_id: WindowId,
        is_primary: bool,
        target_ws: &str,
        attempt: (String, u64),
        server_lost: bool,
        live_workspace: &str,
    ) -> Option<String> {
        self.failed_follows.insert(window_id, attempt);
        if is_primary
            && self.workspace == target_ws
            && !server_lost
            && !live_workspace.is_empty()
        {
            Some(live_workspace.to_owned())
        } else {
            None
        }
    }

    /// Handle a rejected `subtab_positions` resize on primary during a session switch.
    /// Records `failed_resize` only while workspace, connection, and revision are still
    /// unchanged so stale or disconnected errors never poison `failed_resize` or wedge
    /// `switching_session`.
    fn handle_resize_error(
        &mut self,
        target_ws: &str,
        expected_rev: u64,
        needed_slots: usize,
        server_lost: bool,
        current_rev: u64,
        prev_exists: bool,
    ) -> Option<String> {
        let unchanged =
            self.workspace == target_ws && !server_lost && current_rev == expected_rev;
        if !unchanged {
            return None;
        }
        self.failed_resize = Some((target_ws.to_owned(), expected_rev, needed_slots));
        if prev_exists && !self.previous_workspace.is_empty() {
            // Clear previous_workspace so a rejected fallback won't ping-pong.
            Some(std::mem::take(&mut self.previous_workspace))
        } else {
            self.switching_session = false;
            None
        }
    }

    /// Decide how Step 3 of `poll_monitor_group` should proceed once primary's
    /// topology for `workspace` is ready while `switching_session` is true.
    ///
    /// If `current_slots < needed_slots` and the exact `(workspace, revision, needed_slots)`
    /// attempt already failed (with no resize in flight), release `switching_session`
    /// instead of returning early forever and wedging peer sync.
    fn step3_resize_action(
        &mut self,
        workspace: &str,
        revision: u64,
        current_slots: usize,
    ) -> SwitchResizeAction {
        let mut needed_slots = self.window_count;
        for (i, h) in self.windows.iter().enumerate() {
            let s = self.slots.get(&h.window_id()).copied().unwrap_or(i);
            needed_slots = needed_slots.max(s + 1);
        }
        if current_slots >= needed_slots {
            return SwitchResizeAction::Finalize;
        }
        if self.resize_ticket.is_some() {
            return SwitchResizeAction::WaitInFlight;
        }
        let attempt = (workspace.to_owned(), revision, needed_slots);
        if self.failed_resize.as_ref() == Some(&attempt) {
            self.switching_session = false;
            return SwitchResizeAction::ReleaseAfterFailure;
        }
        SwitchResizeAction::SendResize(needed_slots)
    }
}

type Group = Rc<RefCell<GroupState>>;

#[derive(Clone)]
pub(super) struct Member {
    pub slot: usize,
    group: Group,
}


/// Reconcile window slot assignments so every slot is `< slot_count` and
/// unique:_read_layout` lines 287-298.
fn reconcile_slots(order: &[WindowId], slots: &mut BTreeMap<WindowId, usize>, slot_count: usize) {
    if slot_count == 0 {
        return;
    }
    slots.retain(|id, slot| order.contains(id) && *slot < slot_count);
    let mut used = std::collections::BTreeSet::new();
    let mut assigned = BTreeMap::new();
    for &id in order {
        if let Some(&slot) = slots.get(&id)
            && used.insert(slot)
        {
            assigned.insert(id, slot);
        }
    }
    for (idx, &id) in order.iter().enumerate() {
        if assigned.contains_key(&id) {
            continue;
        }
        let slot = (0..slot_count)
            .find(|c| !used.contains(c))
            .unwrap_or(idx % slot_count);
        assigned.insert(id, slot);
        used.insert(slot);
    }
    *slots = assigned;
}

impl Member {
    fn refresh_slot(&mut self, id: WindowId) -> bool {
        let Some(slot) = self.group.borrow().slots.get(&id).copied() else {
            return false;
        };
        let changed = self.slot != slot;
        self.slot = slot;
        changed
    }

    pub fn primary(&self) -> Option<WindowHandle<Desktop>> {
        self.group.borrow().windows.first().copied()
    }

    pub(super) fn connection_changed(&self, window: AnyWindowHandle) {
        let id = window.window_id();
        let primary = self.is_primary(window);
        self.group.borrow_mut().on_connection_changed(id, primary);
    }

    pub fn is_primary(&self, window: AnyWindowHandle) -> bool {
        self.primary()
            .is_some_and(|p| p.window_id() == window.window_id())
    }

    /// Record that `window` received `session_closed` for `closed_workspace`:
    /// mark it eligible to follow primary's fallback even while `workspace` is
    /// empty, and clear `group.workspace` if it still points at the closed one.
    pub(super) fn note_session_closed(&self, window: AnyWindowHandle, closed_workspace: &str) {
        self.group
            .borrow_mut()
            .on_session_closed(window.window_id(), closed_workspace);
    }

    pub(super) fn clear_session_closed(&self, window: AnyWindowHandle) {
        self.group.borrow_mut().closed_peers.remove(&window.window_id());
    }

    pub fn count(&self) -> usize {
        self.group.borrow().windows.len()
    }

    /// The group is switching sessions; its slots and family are not final.
    pub(super) fn switching(&self) -> bool {
        self.group.borrow().switching_session
    }

    fn allows_selection(&self, workspace: &str, revision: u64) -> bool {
        let group = self.group.borrow();
        !group.stopping && !group.switching_session && group.workspace == workspace
            && group.last_revision.is_none_or(|latest| latest <= revision)
            && group.family_layout.as_ref().is_none_or(|(latest, _)| *latest <= revision)
    }

    pub fn handles(&self) -> Vec<WindowHandle<Desktop>> {
        self.group.borrow().windows.clone()
    }

    /// Active slot assignments in window order, for `monitor_dialog::applied`.
    pub(super) fn active_slots(&self) -> Vec<usize> {
        let group = self.group.borrow();
        group
            .windows
            .iter()
            .enumerate()
            .map(|(i, h)| group.slots.get(&h.window_id()).copied().unwrap_or(i))
            .collect()
    }



    /// Each window's square in the arrangement, in window order (Monitor
    /// 1, 2, …), for carrying a pane over touching edges by hand.
    pub(super) fn hand_cells(&self, positions: &[[i32; 4]]) -> Vec<[i32; 2]> {
        hand_cells(&self.active_slots(), positions)
    }

    pub fn contains(&self, window: WindowHandle<Desktop>) -> bool {
        self.group.borrow().windows.contains(&window)
    }

    fn window_index(&self, handle: AnyWindowHandle) -> Option<usize> {
        self.group
            .borrow()
            .windows
            .iter()
            .position(|&w| AnyWindowHandle::from(w) == handle)
    }

    /// Currently focused peer window in this Multi-Monitor group, if any.
    pub(super) fn focused_peer(&self, cx: &App) -> Option<WindowHandle<Desktop>> {
        let active = cx.active_window()?;
        self.group
            .borrow()
            .windows
            .iter()
            .copied()
            .find(|&h| AnyWindowHandle::from(h) == active)
    }




    /// Stop Multi-Monitor cleanly if the OS display layout changed
    /// (`MonitorSubtabs._process` hotplug check).
    pub(super) fn check_display_hotplug(&self, cx: &mut App) -> bool {
        let changed = {
            let mut group = self.group.borrow_mut();
            let now = Instant::now();
            if now < group.next_display_check { return false }
            group.next_display_check = now + Duration::from_millis(500);
            group.display_layout != display_layout(&cx.displays())
        };
        if changed {
            self.stop(cx);
            return true;
        }
        false
    }

    /// Synchronize every window in the Multi-Monitor group to `family`
    /// (`MonitorSubtabs.select_family` / `_refresh_slots`).
    fn sync_family(&self, family: usize, source: &Desktop, cx: &mut App) {
        let Some(layout) = &source.state.subtabs else { return };
        let handles = {
            let mut group = self.group.borrow_mut();
            if !group.choose_family(&source.workspace, source.state.revision, layout, family) {
                return;
            }
            group.windows.clone()
        };
        let group = self.group.clone();
        cx.defer(move |cx| {
            for handle in handles {
                let _ = handle.update(cx, |ui, _, cx| {
                    let Some(member) = ui.monitor.as_mut() else {
                        return;
                    };
                    if !Rc::ptr_eq(&member.group, &group) || member.switching() {
                        return;
                    }
                    if member.refresh_slot(handle.window_id()) {
                        ui.title_state = None;
                        cx.notify();
                    }
                    ui.show_monitor_family(cx);
                });
            }
        });
    }

    /// Synchronize every window in the Multi-Monitor group to the family
    /// containing `tab`.
    pub(super) fn sync_family_for_tab(
        &self,
        tab: u64,
        source: &Desktop,
        cx: &mut App,
    ) {
        if let Some((family, _)) = source.state.subtabs.as_ref().and_then(|layout| layout.address(tab)) {
            self.sync_family(family, source, cx);
        }
    }

    /// Keep Multi-Monitor alive across session/workspace switches
    /// (`MonitorSubtabs._session_changed` / `_select_workspace` / `_follow_windows`):
    /// switch all peer windows to follow `workspace` instead of tearing down.
    pub(super) fn follow_session(&self, workspace: &str, cx: &mut App) {
        if workspace.is_empty() {
            return;
        }
        let target = workspace.to_owned();
        let (handles, stale_tickets) = {
            let mut group = self.group.borrow_mut();
            if group.stopping {
                return;
            }
            let stale_tickets = if group.workspace != target {
                group.previous_workspace = std::mem::replace(&mut group.workspace, target.clone());
                group.switching_session = true;
                group.following.clear();
                let stale = std::mem::take(&mut group.follow_tickets);
                group.failed_follows.clear();
                group.pending_initial.clear();
                group.next_reconcile = None;
                group.resize_ticket = None;
                group.failed_resize = None;
                group.last_revision = None;
                group.family_layout = None;
                group.active_family = 0;
                group.cameras.clear();
                group.camera_workspace = target.clone();
                let peer_ids: Vec<WindowId> = group
                    .windows
                    .iter()
                    .skip(1)
                    .map(|h| h.window_id())
                    .collect();
                group.pending_initial.extend(peer_ids);
                stale
            } else {
                BTreeMap::new()
            };
            (group.windows.clone(), stale_tickets)
        };
        let group_ref = self.group.clone();
        cx.defer(move |cx| {
            for handle in handles {
                let id = handle.window_id();
                let _ = handle.update(cx, |ui, _, cx| {
                    if let Some((stale, _, _)) = stale_tickets.get(&id) {
                        ui.workspace_requests.remove(stale);
                        ui.connection.client.cancel_request(*stale);
                    }
                    if ui.workspace == target {
                        let mut group = group_ref.borrow_mut();
                        group.closed_peers.remove(&id);
                        if group.following.get(&id).is_some_and(|w| w == &target) {
                            group.following.remove(&id);
                        }
                        if group.follow_tickets.get(&id).is_some_and(|(_, w, _)| w == &target)
                            && let Some((ticket, _, _)) = group.follow_tickets.remove(&id)
                        {
                            ui.workspace_requests.remove(&ticket);
                            ui.connection.client.cancel_request(ticket);
                        }
                        return;
                    }
                    let closed_peer = group_ref.borrow().closed_peers.contains(&id);
                    if ui.messages.server_lost() || (ui.workspace.is_empty() && !closed_peer) {
                        return;
                    }
                    let attempt = (target.clone(), ui.attention.catalog_revision);
                    {
                        let group = group_ref.borrow();
                        if group.stopping || group.workspace != target {
                            return;
                        }
                        if group.following.get(&id).is_some_and(|w| w == &target)
                            || group.failed_follows.get(&id) == Some(&attempt)
                        {
                            return;
                        }
                    }
                    match ui.send_workspace_request(json!({"type": "session_switch", "name": target}))
                    {
                        Ok(ticket) => {
                            let mut group = group_ref.borrow_mut();
                            group.following.insert(id, target.clone());
                            if let Some((prev, _, _)) = group
                                .follow_tickets
                                .insert(id, (ticket, target.clone(), attempt))
                            {
                                ui.workspace_requests.remove(&prev);
                                ui.connection.client.cancel_request(prev);
                            }
                            let _ = ui.wake_sender.try_send(());
                        }
                        Err(error) => {
                            ui.messages.warn(format!("Multi-Monitor session switch failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            }
        });
    }

    /// `close_view`: a closed window leaves the mode and the surviving windows keep
    /// their assigned subtab slots; if the primary closed, the first surviving
    /// window is promoted to primary; with one window left the mode stops.
    pub fn close_view(&self, closed: AnyWindowHandle, cx: &mut App) {
        let closed_id = closed.window_id();
        let (remaining, was_primary, handles) = {
            let mut group = self.group.borrow_mut();
            if group.stopping {
                return;
            }
            let Some(index) = group
                .windows
                .iter()
                .position(|w| AnyWindowHandle::from(*w) == closed)
            else {
                return;
            };
            group.windows.remove(index);
            let remaining = group.windows.len();
            let was_primary = index == 0;
            group.on_window_closed(closed_id, was_primary, remaining);
            (remaining, was_primary, group.windows.clone())
        };
        let Some(&primary) = handles.first() else {
            return;
        };
        let member = self.clone();
        let group_ref = self.group.clone();
        cx.defer(move |cx| {
            // Save cameras from all surviving windows before updating / stopping.
            for &handle in &handles {
                let _ = handle.update(cx, |ui, _, _| {
                    let mut group = group_ref.borrow_mut();
                    if ui.workspace == group.camera_workspace && ui.workspace_topology_ready {
                        collect_window_cameras(ui, &mut group.cameras);
                    }
                });
            }
            if remaining == 1 {
                let _ = primary.update(cx, |ui, _, cx| {
                    if was_primary {
                        ui.main_work_window = true;
                        ui.title_state = None;
                    }
                    ui.monitor_window_count = Some(1);
                    ui.monitor_dialog_count(1, cx);
                    member.stop(cx);
                });
                return;
            }
            // Preserve each surviving window's assigned
            // slot in `group.slots` (reconciling only if out-of-range/colliding).
            let _ = primary.update(cx, |ui, _, cx| {
                if was_primary {
                    ui.main_work_window = true;
                }
                ui.monitor_window_count = Some(remaining);
                ui.monitor_dialog_count(remaining, cx);
                let mut group = group_ref.borrow_mut();
                let slot_count = ui.state.subtabs.as_ref().map_or(0, |s| s.positions.len());
                let order: Vec<WindowId> = handles.iter().map(|h| h.window_id()).collect();
                group.reconcile_after_close(&order, slot_count, ui.state.revision);
            });
            let (cameras, preserved_slots) = {
                let group = group_ref.borrow();
                if group.switching_session {
                    return;
                }
                (group.cameras.clone(), group.slots.clone())
            };
            for &handle in &handles {
                let kept_slot = preserved_slots.get(&handle.window_id()).copied();
                let _ = handle.update(cx, |ui, window, cx| {
                    if let (Some(m), Some(slot)) = (ui.monitor.as_mut(), kept_slot) {
                        m.slot = slot;
                    }
                    ui.title_state = None;
                    for (&tab_id, &view) in &cameras {
                        ui.tab_views.insert(tab_id, view);
                    }
                    ui.show_monitor_family(cx);
                    if let Some(tab) = ui.tab {
                        ui.main_size.request_claim(Some(tab));
                    }
                    ui.sync_active_view_menu(window, cx);
                    cx.notify();
                });
            }
        });
    }

    pub fn stop(&self, cx: &mut App) {
        let assignments = self.active_slots();
        let (windows, stale_tickets) = {
            let mut group = self.group.borrow_mut();
            if group.stopping {
                return;
            }
            group.stopping = true;
            group.entities.clear();
            group.slots.clear();
            group.following.clear();
            let stale_tickets = std::mem::take(&mut group.follow_tickets);
            group.failed_follows.clear();
            group.pending_initial.clear();
            group.closed_peers.clear();
            group.next_reconcile = None;
            group.resize_ticket = None;
            (std::mem::take(&mut group.windows), stale_tickets)
        };
        let group_ref = self.group.clone();
        cx.defer(move |cx| {
            // Preserve per-tab cameras from secondary windows onto primary before closing.
            let mut cameras = group_ref.borrow().cameras.clone();
            let mut empty = BTreeMap::new();
            for &handle in &windows {
                let _ = handle.update(cx, |ui, _, _| {
                    if let Some((stale, _, _)) = stale_tickets.get(&handle.window_id()) {
                        ui.workspace_requests.remove(stale);
                        ui.connection.client.cancel_request(*stale);
                    }
                    if ui.workspace == group_ref.borrow().camera_workspace && ui.workspace_topology_ready {
                        collect_window_cameras(ui, &mut cameras);
                        collect_empty_cameras(ui, &mut empty);
                    }
                });
            }
            let primary = windows.first().copied();
            for (slot, handle) in windows.into_iter().enumerate() {
                let _ = handle.update(cx, |ui, window, cx| {
                    if slot != 0 { ui.placement = None; }
                    ui.monitor = None;
                    ui.title_state = None;
                    if slot == 0 {
                        if ui.workspace == group_ref.borrow().workspace {
                            ui.monitor_assignments = assignments.clone();
                            if ui.workspace == group_ref.borrow().camera_workspace {
                                ui.tab_views.extend(cameras.iter().map(|(&tab, &view)| (tab, view)));
                                ui.empty_views.extend(empty.iter().map(|(&key, &view)| (key, view)));
                            }
                        }
                        let result = ui.select(ui.tab.or_else(|| ui.empty_slot.map(|(anchor, _)| anchor)).or(ui.state.active));
                        ui.result(result, cx);
                        ui.sync_active_view_menu(window, cx);
                        cx.notify();
                    } else {
                        if let Some(primary) = primary {
                            ui.return_panels_to(primary, cx);
                        }
                        window.remove_window();
                    }
                });
            }
        });
    }
}

fn collect_empty_cameras(
    ui: &Desktop,
    empty: &mut BTreeMap<(u64, usize), (framing::FrameMode, framing::Navigation)>,
) {
    let Some(peer) = &ui.monitor else { return };
    empty.extend(ui.empty_views.iter().filter(|((_, slot), _)| *slot == peer.slot).map(|(&k, &v)| (k, v)));
    if let Some(key) = ui.empty_slot { empty.insert(key, (ui.framing, ui.navigation)); }
}

/// The square of the slot each window shows. With a slot missing from the
/// server's positions (mid-apply), one row in window order: carrying then
/// still reaches every window, as `monitor_dialog::resized` lays them out.
fn hand_cells(slots: &[usize], positions: &[[i32; 4]]) -> Vec<[i32; 2]> {
    let cells: Option<Vec<[i32; 2]>> = slots.iter().map(|&slot| positions.get(slot).map(|p| [p[0], p[1]])).collect();
    cells
        .filter(|cells| cells.iter().enumerate().all(|(i, cell)| !cells[..i].contains(cell)))
        .unwrap_or_else(|| monitor_dialog::resized(&[], slots.len()))
}

/// Snapshot a window's active tab camera and stored `tab_views` into `cameras`.
fn collect_window_cameras(
    ui: &Desktop,
    cameras: &mut BTreeMap<u64, (framing::FrameMode, framing::Navigation)>,
) {
    // Each peer holds replicas. Only the current presenter can publish a view.
    merge_cameras(&ui.visible_tabs(), ui.tab, (ui.framing, ui.navigation), &ui.tab_views, cameras);
}

fn merge_cameras<T: Copy>(visible: &[u64], active: Option<u64>, live: T,
    cached: &BTreeMap<u64, T>, cameras: &mut BTreeMap<u64, T>) {
    for &tab in visible {
        if active == Some(tab) {
            cameras.insert(tab, live);
        } else if let Some(&view) = cached.get(&tab) {
            cameras.insert(tab, view);
        }
    }
}

/// Drop the closed window from the mode's windows; the windows left, or
/// `None` when it was not one of them.
#[cfg_attr(not(test), allow(dead_code))]
fn close_view<T>(windows: &mut Vec<T>, closed: impl Fn(&T) -> bool) -> Option<usize> {
    let index = windows.iter().position(closed)?;
    windows.remove(index);
    Some(windows.len())
}

#[derive(PartialEq)]
pub(super) struct TitleState {
    display: Option<DisplayId>,
    window_index: Option<usize>,
    subtab: Option<(usize, usize)>,
}

/// SubtabView.titled_label: "1₂  title".
pub(super) fn titled_label(family: usize, slot: usize, title: &str) -> String {
    let mut label = (family + 1).to_string();
    for digit in (slot + 1).to_string().bytes() {
        label.push(char::from_u32('₀' as u32 + u32::from(digit - b'0')).unwrap());
    }
    format!("{label}\u{a0}\u{a0}{title}")
}

/// Only a newly populated slot inherits the preview camera. If the last
/// pane moved, the old anchor can disappear in the same update.
fn newly_filled_slot(previous: &Subtabs, next: &Subtabs, anchor: u64, slot: usize) -> Option<u64> {
    let (family, _) = next.address(anchor).or_else(|| previous.address(anchor))?;
    let tab = next.families.get(family)?.get(slot).copied().flatten()?;
    previous.address(tab).is_none().then_some(tab)
}

/// Follow a surviving member through a reorder or closure of an earlier family.
fn retained_family(active: usize, previous: &Subtabs, next: &Subtabs) -> usize {
    next.family_from(previous, active)
        .unwrap_or_else(|| active.min(next.families.len().saturating_sub(1)))
}

fn workspace_selection(
    row: &[Option<u64>], slot: usize, local: Option<u64>, visible: &[u64],
) -> (Option<u64>, Option<u64>) {
    if let Some(id) = local.filter(|id| visible.contains(id)) {
        (Some(id), Some(id))
    } else {
        (row.get(slot).copied().flatten(), None)
    }
}

impl Desktop {
    /// Save all windows' per-tab cameras into the shared group cache and merge
    /// back so slot swaps preserve every tab's camera (`MonitorSubtabs._store_cameras`).
    fn store_monitor_cameras(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.monitor.clone() else {
            return;
        };
        let me = self.host_window.downcast::<Desktop>();
        let handles = member.handles();
        let mut empty = self.empty_views.clone();
        if let Some(key) = self.empty_slot { empty.insert(key, (self.framing, self.navigation)); }
        let mut cameras = {
            let mut group = member.group.borrow_mut();
            if group.camera_workspace != self.workspace {
                group.cameras.clear();
                group.camera_workspace = self.workspace.clone();
            }
            collect_window_cameras(self, &mut group.cameras);
            group.cameras.clone()
        };
        for handle in &handles {
            if Some(*handle) == me {
                continue;
            }
            let _ = handle.update(cx, |ui, _, _| {
                if ui.workspace != self.workspace || !ui.workspace_topology_ready { return; }
                collect_window_cameras(ui, &mut cameras);
                collect_empty_cameras(ui, &mut empty);
            });
        }
        self.empty_views.clone_from(&empty);
        member.group.borrow_mut().cameras = cameras.clone();
        for (&tab_id, &view) in &cameras {
            self.tab_views.insert(tab_id, view);
        }
        for handle in handles {
            if Some(handle) == me {
                continue;
            }
            let _ = handle.update(cx, |ui, _, _| {
                if ui.workspace != self.workspace || !ui.workspace_topology_ready { return; }
                ui.empty_views.clone_from(&empty);
                for (&tab_id, &view) in &cameras {
                    ui.tab_views.insert(tab_id, view);
                }
            });
        }
    }

    /// Returns docked panels from a closing Multi-Monitor window to a surviving
    /// peer (primary, or the next survivor if primary is closing) while `self`
    /// is still alive, before window removal / `on_release`.
    pub(super) fn prepare_monitor_close(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.monitor.clone() else {
            return;
        };
        let my_id = self.host_window.window_id();
        let destination = {
            let group = member.group.borrow();
            if group.stopping {
                return;
            }
            group
                .windows
                .iter()
                .copied()
                .find(|h| h.window_id() != my_id)
        };
        if let Some(dest) = destination {
            {
                let mut group = member.group.borrow_mut();
                collect_window_cameras(self, &mut group.cameras);
            }
            self.return_panels_to(dest, cx);
        }
    }

    pub(super) fn retain_monitor_view(&mut self, next: &Snapshot) {
        let (Some(previous), Some(next)) = (&self.state.subtabs, &next.subtabs) else { return };
        self.empty_views.retain(|&(anchor, slot), _| next.address(anchor).is_some_and(|(family, _)| {
            slot < next.positions.len() && next.families[family].get(slot).copied().flatten().is_none()
        }));
        if let Some((anchor, slot)) = self.empty_slot
            && let Some(tab) = newly_filled_slot(previous, next, anchor, slot)
        {
            self.tab_views.entry(tab).or_insert((self.framing, self.navigation));
        }
    }

    /// Refresh geometry and subscriptions even when this slot keeps its tab.
    /// Only a local selection should change the family in other windows.
    pub(super) fn apply_monitor_workspace_sync(&mut self, created: Option<u64>) -> Result<bool> {
        let Some(member) = &self.monitor else { return Ok(false) };
        let Some(layout) = &self.state.subtabs else { return Ok(false) };
        if layout.families.is_empty() { return Ok(false) }
        let active = {
            let mut group = member.group.borrow_mut();
            if !group.observe_family(&self.workspace, self.state.revision, layout) {
                self.pending_monitor_family_tab = None;
                return Ok(false);
            }
            group.family_for(layout)
        };
        let slot = member.slot;
        let local = created.or(self.pending_monitor_family_tab);
        // A lagging window may not have the newly selected family yet.
        let row = active.map_or(&[][..], |index| layout.families[index].as_slice());
        let (tab, publish) = workspace_selection(row, slot, local, &self.visible_tabs());
        if active.is_none() && tab.is_none() {
            self.select_for_app(self.tab.filter(|id| self.state.tabs.contains_key(id)))?;
            self.pending_monitor_family_tab = None;
            return Ok(true);
        }
        let empty = row.iter().flatten().next().map(|&anchor| (anchor, slot));
        let creations = std::mem::take(&mut self.creations);
        let result = self.select_view(tab, empty);
        self.creations = creations;
        result?;
        self.pending_monitor_family_tab = publish;
        Ok(true)
    }

    /// Handle `session_switched` / reconnect restore on a Multi-Monitor
    /// window, preventing stale or reconnecting secondaries from hijacking the
    /// group away from primary.
    pub(super) fn monitor_session_switched(&mut self, restored: bool, cx: &mut Context<Self>) {
        let Some(member) = self.monitor.clone() else {
            return;
        };
        let session = self.workspace.clone();
        if session.is_empty() {
            return;
        }
        let my_id = self.host_window.window_id();
        let is_primary = member.is_primary(self.host_window);
        let mut completed_ticket = None;
        let should_switch = {
            let mut group = member.group.borrow_mut();
            if group.stopping {
                return;
            }
            group.closed_peers.remove(&my_id);
            if group.following.get(&my_id).is_some_and(|w| w == &session) {
                group.following.remove(&my_id);
                if group.follow_tickets.get(&my_id).is_some_and(|(_, w, _)| w == &session) {
                    completed_ticket = group.follow_tickets.remove(&my_id).map(|(ticket, _, _)| ticket);
                }
                if session != group.workspace {
                    group.switching_session = true;
                } else if !group.switching_session && !is_primary {
                    group.pending_initial.insert(my_id);
                }
                false
            } else if session == group.workspace {
                false
            } else if restored {
                // Only primary chooses a fallback on reconnect, and only when
                // the group's own session no longer exists.
                let group_exists = self.sessions.as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row["id"].as_str() == Some(group.workspace.as_str()))
                });
                is_primary && !group_exists
            } else {
                is_primary || !self.last_session.is_empty()
            }
        };
        if let Some(ticket) = completed_ticket {
            self.workspace_requests.remove(&ticket);
            self.connection.client.cancel_request(ticket);
        }
        if should_switch {
            member.follow_session(&session, cx);
        }
    }

    /// Deferred callbacks resolve the latest selection against this window's snapshot.
    pub(super) fn show_monitor_family(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.monitor.clone() else {
            return;
        };
        let Some(layout) = self.state.subtabs.clone() else {
            return;
        };
        if !self.workspace_topology_ready || self.pending_monitor_family_tab.is_some() { return }
        let family = {
            let mut group = member.group.borrow_mut();
            if !group.observe_family(&self.workspace, self.state.revision, &layout) { return }
            group.family_for(&layout)
        };
        let Some(family) = family else { return };
        let row = &layout.families[family];
        let slot = member.slot;
        match row.get(slot).copied().flatten() {
            Some(id) => {
                if self.tab != Some(id) || self.empty_slot.is_some() {
                    let result = self.select(Some(id));
                    self.empty_slot = None;
                    self.pending_monitor_family_tab = None;
                    self.result(result, cx);
                    cx.notify();
                }
            }
            None => {
                if let Some(anchor) = row.iter().copied().flatten().next()
                    && (self.tab.is_some() || self.empty_slot != Some((anchor, slot)))
                {
                    let result = self.select_view(None, Some((anchor, slot)));
                    self.pending_monitor_family_tab = None;
                    self.result(result, cx);
                    cx.notify();
                }
            }
        }
    }

    /// Retry temporarily disconnected or lagging peers during
    /// `follow_session`.
    fn follow_monitor_peers(&mut self, cx: &mut Context<Self>) {
        let Some(member) = self.monitor.clone() else {
            return;
        };
        let (target, handles, entities, following, failed_follows, closed_peers) = {
            let group = member.group.borrow();
            if group.stopping || group.workspace.is_empty() {
                return;
            }
            (
                group.workspace.clone(),
                group.windows.clone(),
                group.entities.clone(),
                group.following.clone(),
                group.failed_follows.clone(),
                group.closed_peers.clone(),
            )
        };
        let my_id = self.host_window.window_id();
        let mut to_follow = Vec::new();
        for handle in handles {
            let wid = handle.window_id();
            if following.get(&wid).is_some_and(|w| w == &target) {
                continue;
            }
            if wid == my_id {
                if self.workspace != target
                    && !self.messages.server_lost()
                    && (!self.workspace.is_empty() || closed_peers.contains(&wid))
                {
                    let attempt = (target.clone(), self.attention.catalog_revision);
                    if failed_follows.get(&wid) != Some(&attempt) {
                        to_follow.push((handle, attempt));
                    }
                }
            } else if let Some(weak) = entities.get(&wid)
                && let Some(entity) = weak.upgrade()
                && let Some(ui) = entity.try_read(cx)
                && ui.workspace != target
                && !ui.messages.server_lost()
                && (!ui.workspace.is_empty() || closed_peers.contains(&wid))
            {
                let attempt = (target.clone(), ui.attention.catalog_revision);
                if failed_follows.get(&wid) != Some(&attempt) {
                    to_follow.push((handle, attempt));
                }
            }
        }
        let group_ref = member.group.clone();
        for (handle, attempt) in to_follow {
            let wid = handle.window_id();
            if wid == my_id {
                match self.send_workspace_request(json!({"type": "session_switch", "name": target}))
                {
                    Ok(ticket) => {
                        let mut group = group_ref.borrow_mut();
                        group.following.insert(wid, target.clone());
                        if let Some((prev, _, _)) = group
                            .follow_tickets
                            .insert(wid, (ticket, target.clone(), attempt))
                        {
                            self.workspace_requests.remove(&prev);
                            self.connection.client.cancel_request(prev);
                        }
                        let _ = self.wake_sender.try_send(());
                    }
                    Err(error) => {
                        self.messages
                            .warn(format!("Multi-Monitor session switch failed: {error}"));
                    }
                }
            } else {
                let target = target.clone();
                let group_ref = group_ref.clone();
                let _ = handle.update(cx, |ui, _, cx| {
                    let closed_peer = group_ref.borrow().closed_peers.contains(&wid);
                    if ui.workspace == target
                        || ui.messages.server_lost()
                        || (ui.workspace.is_empty() && !closed_peer)
                    {
                        return;
                    }
                    match ui.send_workspace_request(json!({"type": "session_switch", "name": target}))
                    {
                        Ok(ticket) => {
                            let mut group = group_ref.borrow_mut();
                            group.following.insert(wid, target.clone());
                            if let Some((prev, _, _)) = group
                                .follow_tickets
                                .insert(wid, (ticket, target.clone(), attempt))
                            {
                                ui.workspace_requests.remove(&prev);
                                ui.connection.client.cancel_request(prev);
                            }
                            let _ = ui.wake_sender.try_send(());
                        }
                        Err(error) => {
                            ui.messages
                                .warn(format!("Multi-Monitor session switch failed: {error}"));
                        }
                    }
                    cx.notify();
                });
            }
        }
    }

    /// Reconcile any peer window whose displayed tab/empty_slot drifted away
    /// from `(group.active_family, slot)`.
    fn reconcile_monitor_peers(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(member) = self.monitor.clone() else {
            return false;
        };
        let (group_ws, handles, entities, slots) = {
            let group = member.group.borrow();
            if group.stopping || group.switching_session || group.workspace != self.workspace {
                return false;
            }
            (group.workspace.clone(), group.windows.clone(), group.entities.clone(), group.slots.clone())
        };
        let my_id = self.host_window.window_id();
        let mut stale = Vec::new();
        for (idx, handle) in handles.into_iter().enumerate() {
            let wid = handle.window_id();
            if wid == my_id {
                continue;
            }
            let slot = slots.get(&wid).copied().unwrap_or(idx);
            let Some(weak) = entities.get(&wid) else {
                continue;
            };
            let Some(entity) = weak.upgrade() else {
                continue;
            };
            let Some(ui) = entity.try_read(cx) else {
                continue;
            };
            if ui.workspace != group_ws
                || !ui.workspace_topology_ready
                || ui.pending_monitor_family_tab.is_some()
            {
                continue;
            }
            let Some(layout) = &ui.state.subtabs else { continue };
            let Some(family) = member.group.borrow().family_for(layout) else { continue };
            let row = &layout.families[family];
            let anchor = row.iter().copied().flatten().next();
            let out_of_sync = match row.get(slot).copied().flatten() {
                Some(id) => ui.tab != Some(id) || ui.empty_slot.is_some(),
                None => anchor.is_some_and(|a| ui.tab.is_some() || ui.empty_slot != Some((a, slot))),
            };
            if out_of_sync {
                stale.push(handle);
            }
        }
        if stale.is_empty() {
            return false;
        }
        for handle in stale {
            let _ = handle.update(cx, |ui, _, cx| {
                ui.show_monitor_family(cx);
            });
        }
        true
    }

    /// Poll Multi-Monitor group state: display hotplug, initial secondary sync,
    /// session-switch follow replies, destination-workspace subtab resizing
    /// (with fallback), layout grid sync, periodic peer reconciliation, and
    /// reassigned-tab area-size claim transfer.
    pub(super) fn poll_monitor_group(&mut self, cx: &mut Context<Self>) -> Result<bool> {
        let Some(member) = self.monitor.clone() else {
            return Ok(false);
        };
        if member.check_display_hotplug(cx) {
            return Ok(true);
        }
        let mut changed = false;
        let my_id = self.host_window.window_id();
        let is_primary = member.is_primary(self.host_window);

        // 0. Newly opened / following secondary windows adopt `group.active_family`
        // for their slot once topology is ready, without pushing `pending_monitor_family_tab`
        // back to primary.
        let awaiting_initial = member.group.borrow().pending_initial.contains(&my_id);
        if awaiting_initial {
            self.pending_monitor_family_tab = None;
            let ready_to_sync = {
                let group = member.group.borrow();
                !group.switching_session
                    && self.workspace_topology_ready
                    && self.workspace == group.workspace
                    && self.state.subtabs.is_some()
            };
            if ready_to_sync {
                member.group.borrow_mut().pending_initial.remove(&my_id);
                changed |= self.apply_monitor_workspace_sync(None)?;
            }
        }

        // 1. Poll any in-flight `session_switch` follow reply for this window.
        let follow_ticket = member.group.borrow().follow_tickets.get(&my_id).cloned();
        if let Some((ticket, target_ws, attempt)) = follow_ticket
            && let Some(reply) = self.connection.client.take_reply_message(ticket)
        {
            self.workspace_requests.remove(&ticket);
            {
                let mut group = member.group.borrow_mut();
                group.follow_tickets.remove(&my_id);
                if group.following.get(&my_id).is_some_and(|w| w == &target_ws) {
                    group.following.remove(&my_id);
                }
            }
            if reply["type"] == "error" {
                let message = reply["message"].as_str().unwrap_or("Session switch failed");
                self.messages.warn(self.label(message));
                // Match MonitorSubtabs._follow_session: if primary failed to switch,
                // bring the group back to primary's live workspace.
                let fallback = member.group.borrow_mut().handle_follow_error(
                    my_id,
                    is_primary,
                    &target_ws,
                    attempt,
                    self.messages.server_lost(),
                    &self.workspace,
                );
                if let Some(current) = fallback {
                    member.follow_session(&current, cx);
                }
            }
            changed = true;
        }

        if !is_primary {
            return Ok(changed);
        }

        // 1b. Periodically retry temporarily disconnected peers during `follow_session`.
        let now = std::time::Instant::now();
        let due_reconcile = member
            .group
            .borrow()
            .next_reconcile
            .is_none_or(|at| now >= at);
        if due_reconcile {
            member.group.borrow_mut().next_reconcile =
                Some(now + std::time::Duration::from_millis(150));
            self.follow_monitor_peers(cx);
        }

        // 2. Poll any in-flight destination-workspace `subtab_positions` resize on primary.
        let resize_in_flight = member.group.borrow().resize_ticket.clone();
        if let Some((ticket, target_ws, expected_rev, needed_slots)) = resize_in_flight
            && let Some(reply) = self.connection.client.take_reply_message(ticket)
        {
            member.group.borrow_mut().resize_ticket = None;
            changed = true;
            if reply["type"] == "error" {
                let message = reply["message"].as_str().unwrap_or("Could not resize subtabs");
                self.messages.warn(self.label(message));
                let fallback = {
                    let mut group = member.group.borrow_mut();
                    let prev_exists = !group.previous_workspace.is_empty()
                        && self.sessions.as_array().is_some_and(|rows| {
                            rows.iter().any(|row| {
                                row["id"].as_str() == Some(group.previous_workspace.as_str())
                            })
                        });
                    group.handle_resize_error(
                        &target_ws,
                        expected_rev,
                        needed_slots,
                        self.messages.server_lost(),
                        self.state.revision,
                        prev_exists,
                    )
                };
                if let Some(prev) = fallback {
                    member.follow_session(&prev, cx);
                }
                return Ok(true);
            }
            if let Ok(snapshot) = serde_json::from_value::<Snapshot>(reply["workspace_state"].clone())
                && snapshot.revision >= self.state.revision
                && snapshot.validate().is_ok()
            {
                self.state = snapshot;
                self.prune_tab_caches();
            }
        }

        // 3. Complete session switch once primary's topology for target workspace is ready.
        let mut switching = {
            let group = member.group.borrow();
            group.switching_session && group.workspace == self.workspace
        };
        if switching && !self.messages.server_lost() && self.workspace_topology_ready {
            let current_slots = self
                .state
                .subtabs
                .as_ref()
                .map_or(0, |s| s.positions.len());
            let action = member.group.borrow_mut().step3_resize_action(
                &self.workspace,
                self.state.revision,
                current_slots,
            );
            match action {
                SwitchResizeAction::WaitInFlight => return Ok(changed),
                SwitchResizeAction::SendResize(needed_slots) => {
                    let previous = self
                        .state
                        .subtabs
                        .as_ref()
                        .map(|s| s.positions.clone())
                        .unwrap_or_default();
                    let saved: Vec<[i32; 2]> = previous.iter().map(|p| [p[0], p[1]]).collect();
                    let positions: Vec<[i32; 4]> = monitor_dialog::resized(&saved, needed_slots)
                        .into_iter()
                        .map(|[x, y]| [x, y, 1, 1])
                        .collect();
                    let ticket = self.connection.client.request_async(json!({
                        "type": "workspace_edit",
                        "expected_revision": self.state.revision,
                        "edit": {
                            "op": "subtab_positions",
                            "previous": previous,
                            "positions": positions,
                        }
                    }))?;
                    member.group.borrow_mut().resize_ticket =
                        Some((ticket, self.workspace.clone(), self.state.revision, needed_slots));
                    let _ = self.wake_sender.try_send(());
                    return Ok(true);
                }
                SwitchResizeAction::ReleaseAfterFailure => {
                    switching = false;
                    changed = true;
                }
                SwitchResizeAction::Finalize => {
                    // Destination workspace has enough subtab slots: finalize switch.
                    let family = self
                        .tab
                        .or(self.state.active)
                        .and_then(|t| self.state.subtabs.as_ref()?.address(t))
                        .map_or(0, |(f, _)| f);
                    let stale_resize = {
                        let mut group = member.group.borrow_mut();
                        let stale_resize = group.finalize_switch(family, self.state.revision);

                        let order: Vec<WindowId> =
                            group.windows.iter().map(|w| w.window_id()).collect();
                        reconcile_slots(&order, &mut group.slots, current_slots);
                        if let Some(&slot) = group.slots.get(&my_id)
                            && let Some(mine) = self.monitor.as_mut()
                        {
                            mine.slot = slot;
                        }
                        stale_resize
                    };
                    if let Some(ticket) = stale_resize {
                        self.connection.client.cancel_request(ticket);
                    }
                    self.title_state = None;
                    member.sync_family(family, self, cx);
                    self.show_monitor_family(cx);
                    changed = true;
                }
            }
        }
        if !switching && self.workspace_topology_ready {
            // 4. Keep slot assignments synchronized with snapshot revisions.
            let rev_changed = member.group.borrow().last_revision != Some(self.state.revision);
            if rev_changed {
                let slot_count = self.state.subtabs.as_ref().map_or(0, |s| s.positions.len());
                let mut reassigned = Vec::new();
                {
                    let mut group = member.group.borrow_mut();
                    group.last_revision = Some(self.state.revision);

                    if slot_count > 0 {
                        let order: Vec<WindowId> =
                            group.windows.iter().map(|w| w.window_id()).collect();
                        let before = group.slots.clone();
                        reconcile_slots(&order, &mut group.slots, slot_count);
                        for &handle in &group.windows {
                            let wid = handle.window_id();
                            if before.get(&wid) != group.slots.get(&wid) {
                                reassigned.push((handle, group.slots[&wid]));
                            }
                        }
                    }
                }
                for (handle, new_slot) in reassigned {
                    if handle.window_id() == my_id {
                        if let Some(mine) = self.monitor.as_mut() {
                            mine.slot = new_slot;
                        }
                        self.title_state = None;
                    } else {
                        let _ = handle.update(cx, |ui, _, cx| {
                            if let Some(m) = ui.monitor.as_mut() {
                                m.slot = new_slot;
                            }
                            ui.title_state = None;
                            cx.notify();
                        });
                    }
                }
            }
            // 5. Periodically reconcile any out-of-sync peers.
            if due_reconcile {
                changed |= self.reconcile_monitor_peers(cx);
            }
            // 6. Transfer area-size claim for reassigned tabs (`MonitorSubtabs._fit_reassigned_tab`).
            self.fit_reassigned_monitor_tabs(cx);
        }

        Ok(changed)
    }

    /// Transfer a tab only from a confirmed owner in this monitor group.
    fn fit_reassigned_monitor_tabs(&mut self, cx: &mut Context<Self>) {
        if cx.has_global::<framing::FollowServer>() { return; }
        let Some(member) = self.monitor.clone() else {
            return;
        };
        let handles = member.handles();
        if handles.len() < 2 {
            return;
        }
        let my_id = self.host_window.window_id();
        let mut peer_states = Vec::with_capacity(handles.len());
        let entities = member.group.borrow().entities.clone();
        for &handle in &handles {
            if handle.window_id() == my_id {
                peer_states.push((handle, self.tab, self.main_size.self_owners.clone()));
            } else if let Some(weak) = entities.get(&handle.window_id())
                && let Some(entity) = weak.upgrade()
                && let Some(ui) = entity.try_read(cx)
                && ui.workspace == self.workspace
                && ui.workspace_topology_ready
            {
                peer_states.push((handle, ui.tab, ui.main_size.self_owners.clone()));
            }
        }
        let mut claims: Vec<(WindowHandle<Desktop>, u64)> = Vec::new();
        for (receiver, recv_tab, _) in &peer_states {
            let Some(tab) = *recv_tab else { continue };
            let owned_by_group_peer = peer_states.iter().any(|(giver, giver_tab, giver_owned)| {
                giver.window_id() != receiver.window_id()
                    && *giver_tab != Some(tab)
                    && giver_owned.contains(&tab)
            });
            if owned_by_group_peer {
                claims.push((*receiver, tab));
            }
        }
        for (receiver, tab) in claims {
            if receiver.window_id() == my_id {
                if self.main_size.claim_reassigned(tab) { cx.notify(); }
            } else {
                let _ = receiver.update(cx, |ui, _, cx| {
                    if ui.main_size.claim_reassigned(tab) { cx.notify(); }
                });
            }
        }
    }

    /// TerminalTabBar._slot_entries: every slot of `tab`'s family, titled,
    /// with the tab's own slot checked. Empty when the tab has no family.
    pub(super) fn subtab_slots(&self, tab: u64) -> Vec<(usize, String, bool)> {
        let Some(layout) = &self.state.subtabs else {
            return vec![];
        };
        let Some((family, current)) = layout.address(tab) else {
            return vec![];
        };
        let row = &layout.families[family];
        (0..layout.positions.len())
            .map(|slot| {
                let title = match row.get(slot).copied().flatten() {
                    Some(id) => self.tab_caption(id),
                    None => "-".to_owned(),
                };
                (slot, titled_label(family, slot, &title), slot == current)
            })
            .collect()
    }

    /// TerminalTabBar._choose_slot. In monitor windows this window takes the
    /// slot (swapping with the window that showed it, MonitorSubtabs.select_subtab),
    /// preserves per-tab cameras, transfers area-size ownership, and syncs all
    /// peer windows to `family`; otherwise the slot's tab is selected.
    pub(super) fn choose_subtab_slot(&mut self, tab: u64, slot: usize, cx: &mut Context<Self>) {
        if !self.workspace_topology_ready || !self.workspace_requests.is_empty()
            || self.monitor.as_ref().is_some_and(|m| !m.allows_selection(&self.workspace, self.state.revision))
        {
            return;
        }
        let Some(layout) = self.state.subtabs.clone() else {
            return;
        };
        let Some((family, _)) = layout.address(tab) else {
            return;
        };
        if slot >= layout.positions.len() {
            return;
        }
        let member_tab = layout.families[family].get(slot).copied().flatten();
        if let Some(member) = self.monitor.clone() {
            let old = member.slot;
            if old != slot {
                // Save cameras from all windows before swapping slots so every
                // tab keeps its framing & navigation across the swap.
                self.store_monitor_cameras(cx);
                let my_old_tab = self.tab;
                let my_owned_old_tab =
                    my_old_tab.filter(|t| self.main_size.self_owners.contains(t));
                let me = self.host_window.downcast::<Desktop>();
                let mut peer_owned_new_tab = None;
                for handle in member.handles() {
                    if Some(handle) == me {
                        continue;
                    }
                    let _ = handle.update(cx, |ui, _, cx| {
                        if let Some(other) = ui.monitor.as_mut().filter(|m| m.slot == slot) {
                            if let Some(mt) = member_tab
                                && ui.main_size.self_owners.contains(&mt)
                            {
                                peer_owned_new_tab = Some(mt);
                            }
                            other.slot = old;
                            member.group.borrow_mut().slots.insert(handle.window_id(), old);
                            ui.title_state = None;
                            // Transfer area-size ownership of `old`'s tab from `self` to `other`.
                            let peer_next = layout.families[family].get(old).copied().flatten();
                            if let Some(id) = peer_next {
                                if my_owned_old_tab == Some(id) {
                                    ui.main_size.request_claim(Some(id));
                                }
                                let result = ui.select(Some(id));
                                ui.result(result, cx);
                                cx.notify();
                            } else {
                                let anchor = layout.families[family]
                                    .iter()
                                    .copied()
                                    .flatten()
                                    .next()
                                    .unwrap_or(tab);
                                let result = ui.select_view(None, Some((anchor, old)));
                                ui.result(result, cx);
                                cx.notify();
                            }
                        }
                    });
                }
                if let Some(mt) = peer_owned_new_tab {
                    self.main_size.request_claim(Some(mt));
                }
                if let Some(mine) = self.monitor.as_mut() {
                    mine.slot = slot;
                }
                member
                    .group
                    .borrow_mut()
                    .slots
                    .insert(self.host_window.window_id(), slot);
                self.title_state = None;
            }
            match member_tab {
                Some(id) => {
                    let result = self.select(Some(id));
                    self.result(result, cx);
                }
                None => {
                    let anchor = layout.families[family]
                        .iter()
                        .copied()
                        .flatten()
                        .next()
                        .unwrap_or(tab);
                    let result = self.select_view(None, Some((anchor, slot)));
                    self.result(result, cx);
                }
            }
            // Synchronize every peer window in the group to `family`.
            member.sync_family(family, self, cx);
            cx.notify();
            return;
        }
        match member_tab {
            Some(id) => {
                let result = self.select(Some(id));
                self.result(result, cx);
            }
            // RemoteClient.show_empty, keyed by the family's first tab.
            None => {
                let anchor = layout.families[family]
                    .iter()
                    .copied()
                    .flatten()
                    .next()
                    .unwrap_or(tab);
                self.show_empty_slot(anchor, slot, cx);
            }
        }
        cx.notify();
    }

    /// The menu of an empty subtab tab: the family's slots, this one checked.
    pub(super) fn empty_slot_menu(
        &self,
        anchor: u64,
        slot: usize,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let items = self
            .subtab_slots(anchor)
            .into_iter()
            .map(|(index, title, _)| Some(context_menu::Item::new(title, index).radio(index == slot)))
            .collect();
        let list = context_menu::popup(self, "empty-slot-menu", at, items, cx, move |ui, chosen, _, cx| {
            ui.empty_context = None;
            ui.choose_subtab_slot(anchor, chosen, cx);
        });
        context_menu::overlay(self, list, |ui| ui.empty_context = None, cx)
    }

    /// RemoteClient.show_empty: show `slot`'s empty Main View for the family
    /// whose first tab is `anchor`, synchronizing peer Multi-Monitor windows
    /// to that family.
    pub(super) fn show_empty_slot(&mut self, anchor: u64, slot: usize, cx: &mut Context<Self>) {
        let result = self.select_view(None, Some((anchor, slot)));
        self.result(result, cx);
        if let Some(member) = self.monitor.clone() {
            member.sync_family_for_tab(anchor, self, cx);
        }
        cx.notify();
    }

    /// The empty slots the strip lists after its tabs: in a monitor window,
    /// each family without a tab in this window's slot; elsewhere, the chosen
    /// empty slot while it stays empty.
    pub(super) fn empty_slots(&self) -> Vec<(u64, usize)> {
        let Some(layout) = &self.state.subtabs else {
            return vec![];
        };
        let anchor = |row: &Vec<Option<u64>>| row.iter().copied().flatten().next();
        if let Some(member) = &self.monitor {
            return layout
                .families
                .iter()
                .filter(|row| row.get(member.slot).copied().flatten().is_none())
                .filter_map(|row| Some((anchor(row)?, member.slot)))
                .collect();
        }
        self.empty_slot
            .into_iter()
            .filter(|(key, slot)| {
                *slot < layout.positions.len()
                    && layout.families.iter().any(|row| {
                        anchor(row) == Some(*key) && row.get(*slot).copied().flatten().is_none()
                    })
            })
            .collect()
    }

    /// RemoteClient._with_chosen_empty after a workspace update: a tab that
    /// now fills the chosen slot is returned for selection; a slot that no
    /// longer exists is dropped.
    pub(super) fn settle_empty_slot(&mut self) -> Option<Option<u64>> {
        let (key, slot) = self.empty_slot?;
        if self.tab.is_some() {
            self.empty_slot = None;
            return None;
        }
        let filled = self.state.subtabs.as_ref().and_then(|layout| {
            let row = layout
                .families
                .iter()
                .find(|row| row.iter().copied().flatten().next() == Some(key))?;
            (slot < layout.positions.len()).then(|| row.get(slot).copied().flatten())
        });
        match filled {
            Some(None) => Some(None),
            Some(Some(tab)) => {
                self.empty_slot = None;
                Some(Some(tab))
            }
            None => {
                self.empty_slot = None;
                None
            }
        }
    }

    pub(super) fn sync_work_window_title(&mut self, window: &mut Window, cx: &App) {
        self.monitor_display = window.display(cx).map(|d| d.id());
        let window_index = self
            .monitor
            .as_ref()
            .and_then(|m| m.window_index(self.host_window));
        let subtab = self.monitor.as_ref().map(|member| {
            let family = self
                .tab
                .or(self.empty_slot.map(|(anchor, _)| anchor))
                .or(self.state.active)
                .and_then(|tab| self.state.subtabs.as_ref()?.address(tab))
                .map_or_else(|| member.group.borrow().active_family, |(family, _)| family);
            (family, member.slot)
        });
        let state = TitleState {
            display: self.monitor_display,
            window_index,
            subtab,
        };
        if self.title_state.as_ref() == Some(&state) {
            return;
        }

        let index = window_index
            .or_else(|| subtab.map(|(_, slot)| slot))
            .unwrap_or_else(|| {
                cx.displays()
                    .iter()
                    .position(|d| Some(d.id()) == state.display)
                    .unwrap_or(0)
            });
        let choice = self.settings.settings.language.as_deref().unwrap_or("auto");
        let language = graffitty_client_core::localization::effective(None, choice);
        let monitor = graffitty_client_core::localization::text(language, "Monitor %d")
            .replace("%d", &(index + 1).to_string());
        let mut title = format!("Graffitty — {monitor}");
        if let Some((family, slot)) = subtab {
            title.push_str(&format!(" — {}", family + 1));
            for digit in (slot + 1).to_string().bytes() {
                title.push(char::from_u32('₀' as u32 + u32::from(digit - b'0')).unwrap());
            }
        }
        if cfg!(debug_assertions) && self.main_work_window {
            title.push_str(" (DEBUG)");
        }
        window.set_window_title(&title);
        self.title_state = Some(state);
    }

    pub(super) fn show_monitor_windows(
        &mut self,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.show_monitor_windows_using(count, cx, |ui, display, cx| {
            let (connection, settings) = ui.prepare_workspace_window(ui.workspace.clone())?;
            open_monitor_peer(connection, settings, display, cx)
        })
    }

    pub(super) fn start_remote_monitor_expansion(&mut self, apply: &monitor_dialog::Apply, cx: &mut Context<Self>) -> Result<bool> {
        let primary = self.host_window.downcast::<Desktop>().unwrap();
        let original = self.monitor.as_ref().map_or_else(|| vec![primary], Member::handles);
        let count = apply.wanted;
        if !self.connection.client.is_remote() || count <= original.len() {
            return Ok(false);
        }
        anyhow::ensure!(self.monitor_peer.is_none(), "Monitor arrangement is in progress");
        let displays = cx.displays();
        let topology = display_layout(&displays);
        let primary_display = self.monitor_display.or_else(|| cx.primary_display().map(|d| d.id()))
            .ok_or_else(|| anyhow::anyhow!("No display available"))?;
        let others: Vec<_> = displays.iter().map(|d| d.id()).filter(|id| *id != primary_display).collect();
        let previous = apply.previous.clone();
        let positions = apply.positions.clone();
        let targets: Vec<_> = (original.len()..count)
            .map(|index| others.get(index - 1).copied().unwrap_or(primary_display)).collect();
        let generation = self.connection_generation;
        let workspace = self.workspace.clone();
        // Each sign-in may need its own interactive prompt. Stage peers serially and
        // publish their slots together after every session switch has been acknowledged.
        let (send, mut receive) = async_channel::bounded(1);
        self.open_remote_sibling(targets[0], placement::RemoteWindow::Monitor(send), cx)?;
        self.monitor_peer = Some(receive.clone());
        cx.spawn(async move |owner, cx| {
            let mut opened = Vec::new();
            let result = async {
                for index in 0..targets.len() {
                    if index > 0 {
                        let (send, next) = async_channel::bounded(1);
                        owner.update(cx, |ui, cx| {
                            anyhow::ensure!(ui.monitor_peer.as_ref().is_some_and(|r| r.same_channel(&receive)), "Monitor arrangement was cancelled");
                            ui.monitor_peer = Some(next.clone());
                            receive = next;
                            ui.open_remote_sibling(targets[index], placement::RemoteWindow::Monitor(send), cx)
                        })??;
                    }
                    opened.push(receive.recv().await.map_err(|_| anyhow::anyhow!("Monitor window did not connect"))?);
                }
                let validate = |ui: &Desktop, cx: &mut Context<Desktop>| -> Result<()> {
                    anyhow::ensure!(ui.monitor_peer.as_ref().is_some_and(|r| r.same_channel(&receive))
                        && ui.workspace == workspace && ui.connection_generation == generation
                        && ui.monitor.as_ref().map_or_else(|| vec![primary], Member::handles) == original
                        && display_layout(&cx.displays()) == topology, "Monitor arrangement changed");
                    for handle in &opened {
                        anyhow::ensure!(handle.update(cx, |peer, _, _| peer.workspace == workspace && peer.remote_peer_pending
                            && peer.monitor.is_none())?, "Monitor window changed before attachment");
                    }
                    Ok(())
                };
                // A failed sign-in must also leave the server's saved positions intact.
                let ticket = owner.update(cx, |ui, cx| {
                    validate(ui, cx)?;
                    ui.request_monitor_positions(&previous, &positions)
                })??;
                let reply = if let Some(ticket) = ticket {
                    Some(Desktop::await_client_reply(&owner, generation, ticket, cx).await
                        .ok_or_else(|| anyhow::anyhow!("Timed out applying monitor positions"))??)
                } else { None };
                owner.update(cx, |ui, cx| {
                    validate(ui, cx)?;
                    if let Some(reply) = reply { ui.accept_monitor_positions(&reply)?; }
                    anyhow::ensure!(ui.state.subtabs.as_ref().map_or(&[][..], |s| s.positions.as_slice()) == positions,
                        "Monitor positions changed. Reopen the arrangement.");
                    let mut peers = opened.iter().copied();
                    ui.show_monitor_windows_using(count, cx, |_, _, _| peers.next().ok_or_else(|| anyhow::anyhow!("Missing monitor window")))?;
                    ui.monitor_expansion_finished(count, cx);
                    Ok::<_, anyhow::Error>(())
                })??;
                Ok::<_, anyhow::Error>(())
            }.await;
            if result.is_err() {
                cx.update(|cx| for handle in opened {
                    let _ = handle.update(cx, |peer, win, _| {
                        if peer.remote_peer_pending { win.remove_window(); }
                    });
                });
            }
            let _ = owner.update(cx, |ui, cx| {
                if ui.monitor_peer.as_ref().is_some_and(|r| r.same_channel(&receive)) {
                    ui.monitor_peer = None;
                    if let Err(error) = result { ui.monitor_apply_error(&error.to_string(), cx); }
                }
            });
        }).detach();
        Ok(true)
    }

    fn show_monitor_windows_using(
        &mut self,
        count: usize,
        cx: &mut Context<Self>,
        mut open: impl FnMut(&Desktop, Option<DisplayId>, &mut App) -> Result<WindowHandle<Desktop>>,
    ) -> Result<()> {
        let primary_handle = self.host_window.downcast::<Desktop>().unwrap();
        let primary_id = primary_handle.window_id();
        let displays = cx.displays();
        let topology = display_layout(&displays);
        let was_active = self.monitor.is_some();
        if was_active {
            self.store_monitor_cameras(cx);
        }
        // Preserve primary's existing swapped slot on Apply instead of resetting to 0.
        let saved = if was_active { Vec::new() } else { self.monitor_assignments.clone() };
        let primary_slot = self.monitor.as_ref().map_or_else(|| saved.first().copied().unwrap_or(0), |m| m.slot);
        let group = self
            .monitor
            .as_ref()
            .map(|m| m.group.clone())
            .unwrap_or_else(|| {
                let active_family = self
                    .tab
                    .or(self.state.active)
                    .and_then(|t| self.state.subtabs.as_ref()?.address(t))
                    .map_or(0, |(f, _)| f);
                Rc::new(RefCell::new(GroupState {
                    windows: vec![primary_handle],
                    entities: BTreeMap::from([(primary_id, cx.weak_entity())]),
                    slots: BTreeMap::from([(primary_id, primary_slot)]),
                    display_layout: topology.clone(),
                    next_display_check: Instant::now(),
                    workspace: self.workspace.clone(),
                    previous_workspace: String::new(),
                    switching_session: false,
                    following: BTreeMap::new(),
                    follow_tickets: BTreeMap::new(),
                    failed_follows: BTreeMap::new(),
                    pending_initial: std::collections::BTreeSet::new(),
                    closed_peers: std::collections::BTreeSet::new(),
                    next_reconcile: None,
                    resize_ticket: None,
                    failed_resize: None,
                    active_family,
                    family_layout: self.state.subtabs.clone().map(|layout| (self.state.revision, layout)),
                    last_revision: Some(self.state.revision),
                    cameras: BTreeMap::new(),
                    camera_workspace: self.workspace.clone(),
                    window_count: count,
                    stopping: false,
                }))
            });
        let existing = group.borrow().windows.len();
        let mut opened = Vec::new();
        let primary_display = self.monitor_display;
        let others: Vec<_> = displays
            .iter()
            .map(|d| d.id())
            .filter(|id| Some(*id) != primary_display)
            .collect();
        let mut cameras = {
            let g = group.borrow();
            if g.camera_workspace == self.workspace { g.cameras.clone() } else { BTreeMap::new() }
        };
        collect_window_cameras(self, &mut cameras);
        let slot_count = self
            .state
            .subtabs
            .as_ref()
            .map_or(count, |s| s.positions.len())
            .max(count);
        let mut peers = Vec::new();
        let staged = (|| -> Result<()> {
            for index in existing..count {
                let display = others.get(index.saturating_sub(1)).copied().or(primary_display);
                opened.push(open(self, display, cx)?);
            }
            for &handle in &opened {
                let entity = handle.update(cx, |_, window, cx| {
                    #[cfg(windows)]
                    window_frame::round_corners(window);
                    let _ = window;
                    cx.entity()
                })?;
                peers.push((handle, entity));
            }
            Ok(())
        })();
        if let Err(error) = staged {
            for handle in opened {
                let _ = AnyWindowHandle::from(handle).update(cx, |_, window, _| window.remove_window());
            }
            return Err(error);
        }
        let removed = {
            let mut g = group.borrow_mut();
            g.entities.insert(primary_id, cx.weak_entity());
            g.slots.insert(primary_id, primary_slot);
            g.display_layout = topology;
            g.window_count = count;
            g.camera_workspace = self.workspace.clone();
            g.cameras = cameras.clone();
            for (handle, entity) in &peers {
                let wid = handle.window_id();
                let slot = saved.get(g.windows.len()).copied().filter(|&slot| slot < slot_count)
                    .into_iter().chain(0..slot_count)
                    .find(|candidate| !g.slots.values().any(|s| s == candidate))
                    .unwrap_or(g.windows.len());
                g.windows.push(*handle);
                g.entities.insert(wid, entity.downgrade());
                g.slots.insert(wid, slot);
                g.pending_initial.insert(wid);
            }
            let keep = count.min(g.windows.len());
            let removed = g.windows.split_off(keep);
            for handle in &removed {
                let wid = handle.window_id();
                g.entities.remove(&wid);
                g.slots.remove(&wid);
                g.following.remove(&wid);
                g.follow_tickets.remove(&wid);
                g.failed_follows.remove(&wid);
                g.pending_initial.remove(&wid);
                g.closed_peers.remove(&wid);
            }
            let order: Vec<WindowId> = g.windows.iter().map(|w| w.window_id()).collect();
            let actual_slots = self
                .state
                .subtabs
                .as_ref()
                .map_or(count, |s| s.positions.len());
            if actual_slots > 0 {
                reconcile_slots(&order, &mut g.slots, actual_slots);
            }
            g.last_revision = Some(self.state.revision);
            removed
        };
        for (handle, entity) in peers {
            let slot = group.borrow().slots[&handle.window_id()];
            entity.update(cx, |ui, cx| {
                ui.remote_peer_pending = false;
                ui.empty_views.clone_from(&self.empty_views);
                ui.monitor = Some(Member { slot, group: group.clone() });
                ui.tab_views.extend(cameras.iter().map(|(&tab, &view)| (tab, view)));
                ui.title_state = None;
                ui.pending_monitor_family_tab = None;
                if ui.workspace_topology_ready && ui.state.subtabs.is_some() {
                    ui.show_monitor_family(cx);
                }
                cx.notify();
            });
        }
        for handle in removed {
            let _ = handle.update(cx, |ui, w, cx| {
                ui.placement = None;
                ui.monitor = None;
                ui.return_panels_to(primary_handle, cx);
                w.remove_window();
            });
        }
        let reconciled_primary_slot = group
            .borrow()
            .slots
            .get(&primary_id)
            .copied()
            .unwrap_or(primary_slot);
        let member = Member {
            slot: reconciled_primary_slot,
            group: group.clone(),
        };
        self.monitor = Some(member.clone());
        self.title_state = None;
        // Propagate any reconciled slot updates to peer windows.
        let peer_slots: Vec<(WindowHandle<Desktop>, usize)> = {
            let g = group.borrow();
            g.windows
                .iter()
                .filter(|h| h.window_id() != primary_id)
                .map(|&h| (h, g.slots.get(&h.window_id()).copied().unwrap_or(0)))
                .collect()
        };
        for (handle, slot) in peer_slots {
            let _ = handle.update(cx, |ui, _, cx| {
                if let Some(m) = ui.monitor.as_mut()
                    && m.slot != slot
                {
                    m.slot = slot;
                    ui.title_state = None;
                }
                cx.notify();
            });
        }
        // Start a lightweight hotplug watcher when Multi-Monitor turns on so
        // display connect/disconnect stops the mode even while idle.
        if !was_active {
            let watch_member = member.clone();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    let keep_watching = cx.update(|cx| {
                        let primary = {
                            let g = watch_member.group.borrow();
                            if g.stopping || g.windows.is_empty() {
                                None
                            } else {
                                g.windows.first().copied()
                            }
                        };
                        let Some(primary) = primary else {
                            return false;
                        };
                        if watch_member.check_display_hotplug(cx) {
                            return false;
                        }
                        let _ = primary.update(cx, |ui, _, cx| {
                            let _ = ui.poll_monitor_group(cx);
                        });
                        true
                    });
                    if !keep_watching {
                        break;
                    }
                }
            })
            .detach();
        }
        if self.state.subtabs.is_some() {
            self.show_monitor_family(cx);
        } else {
            self.select(self.tab.or(self.state.active))?;
        }
        self.sync_view_menu(cx);
        cx.notify();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{GroupState, SwitchResizeAction, close_view, reconcile_slots, titled_label};
    use gpui::WindowId;
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::Instant;

    #[test]
    fn stale_replicas_cannot_replace_either_presenters_camera() {
        let stale = BTreeMap::from([(1, 10), (2, 20), (3, 30)]);
        let mut cameras = BTreeMap::new();
        super::merge_cameras(&[1, 3], Some(1), 71, &stale, &mut cameras);
        super::merge_cameras(&[2], Some(2), 82, &stale, &mut cameras);
        assert_eq!(cameras, BTreeMap::from([(1, 71), (2, 82), (3, 30)]));
        super::merge_cameras(&[2], Some(2), 62, &stale, &mut cameras);
        super::merge_cameras(&[1, 3], Some(1), 91, &stale, &mut cameras);
        assert_eq!(cameras, BTreeMap::from([(1, 91), (2, 62), (3, 30)]));
    }

    #[test]
    fn monitor_camera_follows_only_the_filled_slot() {
        let layout = |families| super::Subtabs { families, ..Default::default() };
        let before = layout(vec![vec![Some(1), Some(2)], vec![Some(3)]]);
        let closed = layout(vec![vec![Some(1), Some(2)]]);
        let moved = layout(vec![vec![Some(1), Some(2)], vec![None, Some(4)]]);
        let split = layout(vec![vec![Some(1), Some(2)], vec![Some(3), Some(4)]]);
        assert_eq!(super::newly_filled_slot(&before, &closed, 3, 1), None);
        assert_eq!(super::newly_filled_slot(&before, &moved, 3, 1), Some(4));
        assert_eq!(super::newly_filled_slot(&before, &split, 3, 1), Some(4));
        assert_eq!(super::newly_filled_slot(&before, &split, 1, 1), None);
        let earlier = layout(vec![vec![Some(3)], vec![Some(1), Some(2)]]);
        assert_eq!(super::newly_filled_slot(&earlier, &closed, 3, 1), None);
    }

    #[test]
    fn monitor_snapshot_arrival_orders() {
        let layout = |families| super::Subtabs { families, ..Default::default() };
        let a = vec![Some(1), Some(2)];
        let b = vec![Some(3)];
        let c = vec![None, Some(4)];
        let before = layout(vec![a.clone(), b.clone(), c.clone()]);
        let reordered = layout(vec![c.clone(), a.clone(), b.clone()]);
        let closed = layout(vec![a.clone(), c.clone()]);
        for first in [0, 1] {
            for after in [&reordered, &closed] {
                let mut group = test_group("session", 2);
                assert!(group.choose_family("session", 1, &before, 2));
                let mut windows = [&before, &before];
                for index in [first, 1 - first] {
                    group.observe_family("session", 2, after);
                    windows[index] = after;
                    for (window, snapshot) in windows.iter().enumerate() {
                        let shown = &snapshot.families[group.family_for(snapshot).unwrap()];
                        assert_eq!(shown, &c, "first {first}, after {index}, window {window}");
                    }
                }
            }
        }
    }

    #[test]
    fn monitor_selection_between_snapshots_uses_the_senders_layout() {
        let a = vec![Some(1), Some(2)];
        let b = vec![Some(3)];
        let c = vec![None, Some(4)];
        let before = super::Subtabs {
            families: vec![a.clone(), b.clone(), c.clone()], ..Default::default()
        };
        let reordered = super::Subtabs {
            families: vec![c.clone(), a.clone(), b.clone()], ..Default::default()
        };
        let closed = super::Subtabs {
            families: vec![a.clone(), c.clone()], ..Default::default()
        };
        for next in [&reordered, &closed] {
            for first in [0, 1] {
                for sender in [0, 1] {
                    let mut group = test_group("session", 2);
                    // Spring-hover selected A. Release restores C while snapshots differ.
                    assert!(group.choose_family("session", 27, &before, 0));
                    let mut windows = [(27, &before); 2];
                    windows[first] = (28, next);
                    group.observe_family("session", 28, next);
                    let (revision, layout) = windows[sender];
                    let (index, _) = layout.address(4).unwrap();
                    assert!(group.choose_family("session", revision, layout, index));
                    for (_, layout) in windows {
                        assert_eq!(layout.families[group.family_for(layout).unwrap()], c);
                    }
                    group.observe_family("session", 28, next);
                    assert_eq!(next.families[group.active_family], c);
                }
            }
        }
    }

    #[test]
    fn monitor_selection_skips_missing_families_and_late_session_updates() {
        let before = super::Subtabs {
            families: vec![vec![Some(1)], vec![Some(2)]], ..Default::default()
        };
        let after = super::Subtabs {
            families: vec![vec![Some(3)], vec![Some(1)]], ..Default::default()
        };
        let mut group = test_group("old", 3);
        assert!(group.choose_family("old", 25, &before, 1));
        group.observe_family("old", 26, &after);
        assert_eq!(group.family_for(&after), Some(1));
        assert!(!group.choose_family("old", 25, &before, 1), "the chosen family closed");
        assert!(group.choose_family("old", 26, &after, 0));
        assert_eq!(group.family_for(&before), None, "a delayed peer cannot show the new tab yet");
        group.switching_session = true;
        group.workspace = "new".to_owned();
        assert!(!group.choose_family("new", 1, &after, 0));
        group.finalize_switch(1, 1);
        assert!(group.observe_family("new", 1, &before));
        assert!(!group.choose_family("old", 27, &after, 0));
        assert!(!group.observe_family("old", 28, &after));
        assert_eq!(group.family_for(&before), Some(1));
    }

    #[test]
    fn monitor_families_follow_reorder_and_close() {
        let mut before = super::Subtabs::default();
        before.families = vec![vec![Some(1)], vec![Some(2), Some(3)], vec![Some(4)]];
        let mut after = before.clone();
        after.families.swap(0, 1);
        assert_eq!(super::retained_family(1, &before, &after), 0);
        after.families[0][0] = None;
        assert_eq!(super::retained_family(1, &before, &after), 0);
        after.families.pop();
        assert_eq!(super::retained_family(2, &before, &after), 1);
    }

    #[test]
    fn monitor_workspace_refresh_and_local_creation() {
        let row = [Some(7), None];
        assert_eq!(super::workspace_selection(&row, 0, None, &[7]), (Some(7), None));
        assert_eq!(super::workspace_selection(&row, 1, None, &[9]), (None, None));
        assert_eq!(super::workspace_selection(&row, 0, Some(9), &[7]), (Some(7), None));
        assert_eq!(super::workspace_selection(&row, 1, Some(9), &[9]), (Some(9), Some(9)));
        assert_eq!(super::workspace_selection(&row, 0, Some(8), &[7, 8]), (Some(8), Some(8)));
    }

    fn test_group(workspace: &str, window_count: usize) -> GroupState {
        GroupState {
            windows: Vec::new(),
            entities: BTreeMap::new(),
            slots: BTreeMap::new(),
            display_layout: Vec::new(),
            next_display_check: Instant::now(),
            workspace: workspace.to_owned(),
            previous_workspace: String::new(),
            switching_session: false,
            following: BTreeMap::new(),
            follow_tickets: BTreeMap::new(),
            failed_follows: BTreeMap::new(),
            pending_initial: BTreeSet::new(),
            closed_peers: BTreeSet::new(),
            next_reconcile: None,
            resize_ticket: None,
            failed_resize: None,
            active_family: 0,
            family_layout: None,
            last_revision: None,
            cameras: BTreeMap::new(),
            camera_workspace: workspace.to_owned(),
            window_count,
            stopping: false,
        }
    }

    #[test]
    fn hand_cells_follow_each_windows_slot_and_fall_back_to_one_row() {
        let positions = [[0, 0, 1, 1], [1, 0, 1, 1], [1, -1, 1, 1]];
        // Window 1 shows slot 2 and window 2 slot 0: their squares swap too.
        assert_eq!(super::hand_cells(&[0, 2, 1], &positions), vec![[0, 0], [1, -1], [1, 0]]);
        // A slot the server has not reported yet, or two windows on one square.
        assert_eq!(super::hand_cells(&[0, 5], &positions), vec![[0, 0], [1, 0]]);
        assert_eq!(super::hand_cells(&[1, 1], &positions), vec![[0, 0], [1, 0]]);
        assert!(super::hand_cells(&[], &positions).is_empty());
    }

    #[test]
    fn a_closed_window_leaves_the_others_in_order() {
        // Slots 0, 1, 2: closing the middle one keeps 0 and 2, first still first.
        let mut windows = vec![0, 1, 2];
        assert_eq!(close_view(&mut windows, |w| *w == 1), Some(2));
        assert_eq!(windows, [0, 2]);
        // Closing the first makes the next one own the mode; one left stops it.
        assert_eq!(close_view(&mut windows, |w| *w == 0), Some(1));
        assert_eq!(windows, [2]);
        assert_eq!(close_view(&mut windows, |w| *w == 7), None);
    }


    #[test]
    fn reconciling_slots_preserves_swapped_assignments_and_resolves_collisions() {
        let (w0, w1, w2) = (WindowId::from(1), WindowId::from(2), WindowId::from(3));
        let mut slots = BTreeMap::from([(w0, 2), (w1, 0), (w2, 1)]);
        reconcile_slots(&[w0, w1, w2], &mut slots, 3);
        assert_eq!((slots[&w0], slots[&w1], slots[&w2]), (2, 0, 1));

        // Shrinking to 2 slots drops out-of-range slot 2 and picks free slot 1.
        let mut shrunk = BTreeMap::from([(w0, 2), (w1, 0)]);
        reconcile_slots(&[w0, w1], &mut shrunk, 2);
        assert_eq!((shrunk[&w0], shrunk[&w1]), (1, 0));
    }

    #[test]
    fn a_member_reports_its_group_switching_sessions() {
        let group = std::rc::Rc::new(std::cell::RefCell::new(test_group("target", 2)));
        let member = super::Member { slot: 1, group: group.clone() };
        assert!(!member.switching());
        group.borrow_mut().last_revision = Some(4);
        assert!(member.allows_selection("target", 4));
        assert!(!member.allows_selection("previous", 4));
        assert!(!member.allows_selection("target", 3));
        group.borrow_mut().switching_session = true;
        assert!(!member.allows_selection("target", 4));
        assert!(member.switching());
    }

    #[test]
    fn primary_reconnect_preserves_pending_switch_and_reissues_resize() {
        let (primary, secondary) = (WindowId::from(1), WindowId::from(2));
        let mut group = test_group("target", 2);
        group.switching_session = true;
        group.following.insert(primary, "target".into());
        group.following.insert(secondary, "target".into());
        group
            .follow_tickets
            .insert(primary, (10, "target".into(), ("target".into(), 1)));
        group
            .follow_tickets
            .insert(secondary, (11, "target".into(), ("target".into(), 1)));
        group.failed_follows.insert(primary, ("target".into(), 1));
        group.resize_ticket = Some((12, "target".into(), 4, 2));
        group.failed_resize = Some(("target".into(), 4, 2));
        group.last_revision = Some(4);
        group.next_reconcile = Some(Instant::now());

        group.on_connection_changed(primary, true);

        // Primary's connection-scoped tickets clear, secondary's stay intact, and
        // `switching_session` remains active so reattachment still resizes slots.
        assert!(!group.following.contains_key(&primary));
        assert!(!group.follow_tickets.contains_key(&primary));
        assert!(!group.failed_follows.contains_key(&primary));
        assert_eq!(group.following.get(&secondary).map(String::as_str), Some("target"));
        assert!(group.follow_tickets.contains_key(&secondary));
        assert!(group.resize_ticket.is_none());
        assert!(group.failed_resize.is_none());
        assert!(group.last_revision.is_none());
        assert!(group.next_reconcile.is_none());
        assert!(group.switching_session);
        assert_eq!(
            group.step3_resize_action("target", 4, 1),
            SwitchResizeAction::SendResize(2)
        );
        assert_eq!(
            group.step3_resize_action("target", 5, 2),
            SwitchResizeAction::Finalize
        );
    }

    #[test]
    fn primary_follow_error_falls_back_before_topology_ready_and_close_clears_switch() {
        let (primary, secondary) = (WindowId::from(1), WindowId::from(2));
        let mut group = test_group("missing", 2);
        group.switching_session = true;

        // Secondary errors never hijack the group.
        assert_eq!(
            group.handle_follow_error(secondary, false, "missing", ("missing".into(), 1), false, "fallback"),
            None
        );
        // Disconnected primary or empty live workspace cannot fall back yet.
        assert_eq!(
            group.handle_follow_error(primary, true, "missing", ("missing".into(), 1), true, "fallback"),
            None
        );
        assert_eq!(
            group.handle_follow_error(primary, true, "missing", ("missing".into(), 1), false, ""),
            None
        );
        // Connected primary on a live workspace immediately falls back even
        // before its first topology snapshot arrives.
        assert_eq!(
            group.handle_follow_error(primary, true, "missing", ("missing".into(), 2), false, "fallback"),
            Some("fallback".into())
        );
        assert_eq!(
            group.failed_follows.get(&primary),
            Some(&("missing".into(), 2))
        );

        // Closing the group's active workspace clears stale switch and resize state.
        group.resize_ticket = Some((3, "missing".into(), 1, 2));
        group.failed_resize = Some(("missing".into(), 1, 2));
        group.on_session_closed(primary, "missing");
        assert!(group.workspace.is_empty());
        assert!(!group.switching_session);
        assert!(group.resize_ticket.is_none());
        assert!(group.failed_resize.is_none());
        assert!(group.closed_peers.contains(&primary));
    }

    #[test]
    fn refused_resize_keeps_the_single_destination_slot_and_retries_after_reconnect() {
        use graffitty_workspace_core::state::Subtabs;
        let primary = WindowId::from(1);
        let mut group = test_group("destination", 2);
        group.previous_workspace = "closed".into();
        group.switching_session = true;
        group.slots.insert(primary, 1);
        let layout = Subtabs {
            positions: vec![[0, 0, 1, 1]],
            families: vec![vec![Some(42)]],
        };
        assert_eq!(group.step3_resize_action("destination", 8, 1), SwitchResizeAction::SendResize(2));
        assert_eq!(group.handle_resize_error("destination", 8, 2, false, 8, false), None);
        assert!(!group.switching_session);
        assert_eq!(group.workspace, "destination");
        reconcile_slots(&[primary], &mut group.slots, layout.positions.len());
        assert_eq!(layout.families[group.active_family][group.slots[&primary]], Some(42));

        // Reconnecting to the same revision must clear the rejected attempt.
        group.switching_session = true;
        group.on_connection_changed(primary, true);
        assert!(group.switching_session);
        assert_eq!(group.step3_resize_action("destination", 8, 1), SwitchResizeAction::SendResize(2));
        group.previous_workspace = "previous".into();
        assert_eq!(group.handle_resize_error("destination", 8, 2, false, 8, true), Some("previous".into()));
        assert!(group.switching_session && group.previous_workspace.is_empty());
    }

    #[test]
    fn failed_resize_avoids_stale_poisoning_and_releases_wedged_switch() {
        let mut group = test_group("beta", 2);
        group.previous_workspace = "alpha".into();
        group.switching_session = true;

        // Disconnected or stale-revision replies must not poison `failed_resize`.
        assert_eq!(
            group.handle_resize_error("beta", 7, 2, true, 7, false),
            None
        );
        assert!(group.failed_resize.is_none());
        assert!(group.switching_session);

        assert_eq!(
            group.handle_resize_error("beta", 7, 2, false, 8, false),
            None
        );
        assert!(group.failed_resize.is_none());
        assert!(group.switching_session);

        // Unchanged error with an existing previous workspace falls back once and
        // clears `previous_workspace` to prevent ping-pong.
        assert_eq!(
            group.handle_resize_error("beta", 7, 2, false, 7, true),
            Some("alpha".into())
        );
        assert_eq!(group.failed_resize, Some(("beta".into(), 7, 2)));
        assert!(group.previous_workspace.is_empty());
        assert!(group.switching_session);

        // Without a valid fallback, release `switching_session`.
        assert_eq!(
            group.handle_resize_error("beta", 7, 2, false, 7, false),
            None
        );
        assert!(!group.switching_session);

        // Even if `switching_session` is re-entered against the already-failed
        // `(workspace, revision, needed_slots)`, Step 3 releases it instead of wedging.
        group.switching_session = true;
        assert_eq!(
            group.step3_resize_action("beta", 7, 1),
            SwitchResizeAction::ReleaseAfterFailure
        );
        assert!(!group.switching_session);

        // A new workspace revision retries cleanly.
        group.switching_session = true;
        assert_eq!(
            group.step3_resize_action("beta", 8, 1),
            SwitchResizeAction::SendResize(2)
        );
    }

    /// Slot swap preservation, 3-window middle close (remaining windows keep
    /// slots 0 and 2), duplicate slot collision repair, and subscript title
    /// formatting (`1₁`, `1₂`, `5₂`).
    #[test]
    fn swapped_slots_survive_reconcile_toggle_and_middle_or_primary_close() {
        let (w0, w1, w2) = (WindowId::from(10), WindowId::from(20), WindowId::from(30));

        // Swapped 2-window assignment survives repeated reconciles.
        let mut swapped = BTreeMap::from([(w0, 1), (w1, 0)]);
        reconcile_slots(&[w0, w1], &mut swapped, 2);
        assert_eq!((swapped[&w0], swapped[&w1]), (1, 0));

        // Middle window (w1, slot 1) closes in a 3-slot workspace: w0 keeps 0, w2 keeps 2.
        let mut three = BTreeMap::from([(w0, 0), (w1, 1), (w2, 2)]);
        three.remove(&w1);
        reconcile_slots(&[w0, w2], &mut three, 3);
        assert_eq!((three[&w0], three[&w2]), (0, 2));

        // Duplicate slot claims resolve deterministically in window order.
        let mut duplicate = BTreeMap::from([(w0, 1), (w1, 1), (w2, 0)]);
        reconcile_slots(&[w0, w1, w2], &mut duplicate, 3);
        assert_eq!((duplicate[&w0], duplicate[&w1], duplicate[&w2]), (1, 2, 0));

        // Subscript title formatting matches `SubtabView.titled_label`.
        assert_eq!(titled_label(0, 0, "shell"), "1₁\u{a0}\u{a0}shell");
        assert_eq!(titled_label(0, 1, "shell"), "1₂\u{a0}\u{a0}shell");
        assert_eq!(titled_label(4, 1, "agent"), "5₂\u{a0}\u{a0}agent");
    }

    /// `verify_session_switch` / `verify_remote_reattach`: secondary disconnect clears
    /// only secondary follow state while preserving primary's in-flight resize; closing
    /// an unrelated session marks the peer without clearing the group's active session;
    /// closing during teardown is a no-op.
    #[test]
    fn session_switch_close_and_offline_peer_reattach_state_machine() {
        let (primary, secondary) = (WindowId::from(1), WindowId::from(2));
        let mut group = test_group("beta", 2);
        group.switching_session = true;
        group.following.insert(primary, "beta".into());
        group.following.insert(secondary, "beta".into());
        group.follow_tickets.insert(primary, (1, "beta".into(), ("beta".into(), 1)));
        group.follow_tickets.insert(secondary, (2, "beta".into(), ("beta".into(), 1)));
        group.failed_follows.insert(secondary, ("beta".into(), 1));
        group.resize_ticket = Some((3, "beta".into(), 5, 2));

        // Secondary disconnect clears only secondary's tickets; primary's switch stays live.
        group.on_connection_changed(secondary, false);
        assert!(!group.following.contains_key(&secondary));
        assert!(!group.follow_tickets.contains_key(&secondary));
        assert!(!group.failed_follows.contains_key(&secondary));
        assert!(group.following.contains_key(&primary));
        assert!(group.follow_tickets.contains_key(&primary));
        assert_eq!(group.resize_ticket, Some((3, "beta".into(), 5, 2)));
        assert!(group.switching_session);
        assert_eq!(group.step3_resize_action("beta", 5, 1), SwitchResizeAction::WaitInFlight);

        // Closing an unrelated workspace marks the peer eligible without clearing active "beta".
        group.on_session_closed(secondary, "stale_temp");
        assert!(group.closed_peers.contains(&secondary));
        assert_eq!(group.workspace, "beta");
        assert!(group.switching_session);

        // Closing while `stopping` is a no-op.
        group.stopping = true;
        group.on_session_closed(primary, "beta");
        assert!(!group.closed_peers.contains(&primary));
        assert_eq!(group.workspace, "beta");
    }

    #[test]
    fn closing_primary_during_resize_preserves_then_refreshes_surviving_slots() {
        let (w0, w1, w2) = (WindowId::from(1), WindowId::from(2), WindowId::from(3));
        let mut state = test_group("beta", 3);
        state.switching_session = true;
        state.slots = BTreeMap::from([(w0, 0), (w1, 1), (w2, 2)]);
        state.on_window_closed(w0, true, 2);
        state.reconcile_after_close(&[w1, w2], 1, 5);
        assert_eq!(state.slots, BTreeMap::from([(w1, 1), (w2, 2)]));
        assert_eq!(state.last_revision, None);

        let group = std::rc::Rc::new(std::cell::RefCell::new(state));
        let mut primary = super::Member { slot: 1, group: group.clone() };
        let mut peer = super::Member { slot: 2, group: group.clone() };
        {
            let mut state = group.borrow_mut();
            state.finalize_switch(0, 6);
            reconcile_slots(&[w1, w2], &mut state.slots, 2);
        }
        assert!(!primary.refresh_slot(w1));
        assert!(peer.refresh_slot(w2));
        assert_eq!((primary.slot, peer.slot), (1, 0));
        assert!(!peer.refresh_slot(w2));
    }

    #[test]
    fn closing_primary_or_finalizing_clears_orphaned_resize_ticket() {
        let (w0, w1, w2) = (WindowId::from(1), WindowId::from(2), WindowId::from(3));
        let mut group = test_group("beta", 3);
        group.switching_session = true;
        group.slots.insert(w0, 0);
        group.slots.insert(w1, 1);
        group.slots.insert(w2, 2);
        group.resize_ticket = Some((7, "beta".into(), 5, 3));
        group.failed_resize = Some(("beta".into(), 5, 3));
        group.last_revision = Some(5);
        group.next_reconcile = Some(Instant::now());

        // Closing a secondary keeps the primary's in-flight resize intact.
        group.on_window_closed(w2, false, 2);
        assert_eq!(group.window_count, 2);
        assert_eq!(group.resize_ticket, Some((7, "beta".into(), 5, 3)));
        assert_eq!(group.step3_resize_action("beta", 5, 1), SwitchResizeAction::WaitInFlight);

        // Closing the primary clears its orphaned ticket so the promoted primary can reissue.
        group.on_window_closed(w0, true, 2);
        assert!(group.resize_ticket.is_none());
        assert!(group.failed_resize.is_none());
        assert!(group.last_revision.is_none());
        assert!(group.next_reconcile.is_none());
        assert!(group.switching_session);
        assert_eq!(group.step3_resize_action("beta", 5, 1), SwitchResizeAction::SendResize(2));

        // Reaching Finalize while a resize is still in flight drops and returns that stale ticket.
        group.resize_ticket = Some((9, "beta".into(), 5, 2));
        group.failed_resize = Some(("beta".into(), 5, 2));
        assert_eq!(group.step3_resize_action("beta", 6, 2), SwitchResizeAction::Finalize);
        assert_eq!(group.finalize_switch(1, 6), Some(9));
        assert!(!group.switching_session);
        assert!(group.resize_ticket.is_none());
        assert!(group.failed_resize.is_none());
        assert_eq!(group.active_family, 1);
        assert_eq!(group.last_revision, Some(6));
    }
}
