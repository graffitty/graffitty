//! Graph undo/redo: one step per edit, covering wires, reroutes and pane
//! geometry of the tab it was made in. The server owns the graph, so an
//! edit's result is read back once its requests are answered and the
//! snapshot settles.
use super::*;
use graffitty_protocol::graph::Edge;
use graffitty_workspace_core::graph_history::{self, Entry as Step, TabSnap as Snap};
use graffitty_workspace_core::tiling::{Node as Tiles, TabLayout, Window as Item};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

/// How long a finished edit keeps absorbing its own snapshot updates.
const SETTLE: Duration = Duration::from_millis(400);

type Entry = Step<Item, Option<Tiles>>;

/// An edit whose result is still arriving.
struct Open {
    before: Snap,
    /// Requests that were already pending when the edit began.
    earlier: BTreeSet<u64>,
    sealed: bool,
    /// Began with a pane resize or divider drag.
    geometry: bool,
    deadline: Option<Instant>,
    /// Requests a parked edit still waits for.
    tickets: BTreeSet<u64>,
}

#[derive(Default)]
pub(crate) struct History {
    steps: graph_history::History<Rc<Entry>>,
    /// Unsettled edits of other tabs, oldest first, at most one per tab.
    /// They settle before `open`, so steps keep the order of the edits.
    parked: Vec<Open>,
    restore: Option<Restore>,
    retry: Option<(Rc<Entry>, bool)>,
    /// Undo (true) and Redo presses waiting for the step before them.
    queued: VecDeque<bool>,
    /// The answered restore whose snapshot may still be on its way.
    settling: Option<Settling>,
    open: Option<Open>,
}

struct Settling {
    entry: Rc<Entry>,
    backwards: bool,
    deadline: Option<Instant>,
}

struct Restore {
    entry: Rc<Entry>,
    backwards: bool,
    tickets: BTreeSet<u64>,
    failed: bool,
}

impl History {
    pub(super) fn replace_visual_ticket(&mut self, old: u64, new: u64) {
        for edit in self.open.iter_mut().chain(&mut self.parked) {
            for tickets in [&mut edit.earlier, &mut edit.tickets] {
                if tickets.remove(&old) {
                    tickets.insert(new);
                }
            }
        }
    }

    /// Continue this tab's unsettled edit if its result cannot be told apart
    /// from a new one's. Another tab's edit is parked until it settles.
    fn resume(&mut self, before: &Snap, pending: &[u64], geometry: bool) -> bool {
        if let Some(mut open) = self.open.take_if(|open| open.before.tab != before.tab) {
            open.tickets = pending.iter().copied().filter(|id| !open.earlier.contains(id)).collect();
            self.parked.push(open);
            let same = self.parked.iter().position(|open| open.before.tab == before.tab);
            self.open = same.map(|i| self.parked.remove(i));
        } else if self.parked.is_empty()
            && !self.open.as_ref().is_some_and(|open| {
                open.before == *before && pending.iter().any(|id| !open.earlier.contains(id))
            })
        {
            return false;
        }
        let Some(open) = &mut self.open else { return false };
        open.geometry |= geometry;
        open.sealed = false;
        open.deadline = None;
        true
    }

    /// Record the oldest parked edit. Snapshots hold every tab's wires, so it
    /// takes only its own tab's, and later edits start from that result.
    fn close_parked(&mut self, edges: &[Edge], tabs: &BTreeMap<u64, TabLayout>) {
        if self.parked.is_empty() { return; }
        let before = self.parked.remove(0).before;
        let own = |edge: &Edge| before.items.contains_key(&edge.from) || before.items.contains_key(&edge.to);
        let settled: Vec<Edge> = before.edges.values().filter(|e| !own(e))
            .chain(edges.iter().filter(|e| own(e)))
            .cloned()
            .collect();
        let layout = tabs.get(&before.tab);
        let after = Snap::of_tab(before.tab, &settled, &layout.cloned().unwrap_or_default());
        for later in self.parked.iter_mut().chain(self.open.as_mut()) {
            let later = &mut later.before;
            later.edges.retain(|_, edge| !own(edge));
            later.edges.extend(after.edges.iter().filter(|(_, e)| own(e)).map(|(key, e)| (key.clone(), e.clone())));
            later.visual = graph_history::live_visual(&later.visual, |key| later.edges.contains_key(key));
        }
        if layout.is_some() {
            self.steps.record(before, after);
        }
    }

    /// Record the open edit against the tab it was made in, which may no
    /// longer be the visible one. A closed tab leaves no step.
    fn close(&mut self, edges: &[Edge], tabs: &BTreeMap<u64, TabLayout>) {
        let Some(open) = self.open.take() else { return };
        let tab = open.before.tab;
        if let Some(layout) = tabs.get(&tab) {
            self.steps.record(open.before, Snap::of_tab(tab, edges, layout));
        }
    }

    pub(crate) fn restore_reply(&mut self, ticket: u64, ok: bool) {
        let Some(restore) = self.restore.as_mut() else { return };
        if !restore.tickets.remove(&ticket) { return; }
        restore.failed |= !ok;
        self.finish_restore();
    }

    fn finish_restore(&mut self) {
        let Some(restore) = self.restore.take_if(|r| r.tickets.is_empty()) else { return };
        if restore.failed {
            self.retry = Some((restore.entry, restore.backwards));
            self.queued.clear();
            return;
        }
        self.retry = None;
        self.steps.commit(restore.backwards, |e| Rc::ptr_eq(e, &restore.entry));
        self.settling = Some(Settling { entry: restore.entry, backwards: restore.backwards, deadline: None });
    }

    #[cfg(test)]
    pub(crate) fn depth(&self) -> (usize, usize) {
        self.steps.depth()
    }
}

impl Desktop {
    fn graph_snap(&self) -> Option<Snap> {
        let tab = self.tab?;
        let layout = self.state.layout.tabs.get(&tab)?;
        let edges = self.connection.client.graph().map_or(&[][..], |g| &g.edges[..]);
        Some(Snap::of_tab(tab, edges, layout))
    }

    /// `begin_edit`. A previous edit still settling in this tab closes first;
    /// one in another tab is parked until its result arrives.
    pub(crate) fn begin_graph_edit(&mut self) {
        self.begin_edit(false);
    }

    /// A pane resize or divider drag: one step when the drag ends.
    pub(crate) fn begin_geometry_edit(&mut self) {
        self.begin_edit(true);
    }

    fn begin_edit(&mut self, geometry: bool) {
        self.graph.undo.queued.clear();
        self.graph.undo.settling = None;
        let Some(before) = self.graph_snap() else { return };
        let pending: Vec<u64> = self.requests.iter().map(|(id, _)| *id).collect();
        if self.graph.undo.resume(&before, &pending, geometry) {
            return;
        }
        self.close_graph_edit();
        self.graph.undo.open = Some(Open {
            before,
            earlier: pending.into_iter().collect(),
            sealed: false,
            geometry,
            deadline: None,
            tickets: BTreeSet::new(),
        });
    }

    /// One undo step around `edit`.
    pub(crate) fn graph_step(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.begin_graph_edit();
        let result = edit(self);
        self.finish_graph_edit(cx);
        result
    }

    /// `finish_edit`: the step is recorded once this edit's requests are
    /// answered and its snapshot updates have arrived.
    pub(crate) fn finish_graph_edit(&mut self, cx: &mut Context<Self>) {
        self.seal_graph_edit();
        self.track_graph_edit(cx);
    }

    /// `finish_graph_edit` for callers without a context: the next poll
    /// settles it.
    pub(crate) fn seal_graph_edit(&mut self) {
        if let Some(open) = &mut self.graph.undo.open {
            open.sealed = true;
        }
    }

    fn settle_later(cx: &mut Context<Self>) -> Option<Instant> {
        cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = ui.update(cx, |ui, cx| ui.track_graph_edit(cx));
        })
        .detach();
        Some(Instant::now() + SETTLE)
    }

    /// Called on every poll: record what has settled, then run the Undo and
    /// Redo presses that waited for it.
    pub(crate) fn track_graph_edit(&mut self, cx: &mut Context<Self>) {
        self.settle_graph_edits(cx);
        self.settle_graph_restore(cx);
        while !self.graph_undo_waits() {
            let Some(backwards) = self.graph.undo.queued.pop_front() else { return };
            let result = self.graph_undo_now(backwards);
            self.result(result, cx);
        }
    }

    /// The next step compares itself with the shown graph, so it waits until
    /// the last one is shown, or as long as an edit's own updates may take.
    fn settle_graph_restore(&mut self, cx: &mut Context<Self>) {
        let Some(settling) = &self.graph.undo.settling else { return };
        let target = if settling.backwards { &settling.entry.before } else { &settling.entry.after };
        let shown = self.graph_snap().is_some_and(|now| now == *target);
        match settling.deadline {
            _ if shown => self.graph.undo.settling = None,
            Some(at) if Instant::now() >= at => self.graph.undo.settling = None,
            Some(_) => {}
            None => {
                let deadline = Self::settle_later(cx);
                if let Some(settling) = &mut self.graph.undo.settling { settling.deadline = deadline; }
            }
        }
    }

    /// Settle parked edits in order, then the open one.
    fn settle_graph_edits(&mut self, cx: &mut Context<Self>) {
        while let Some(parked) = self.graph.undo.parked.first_mut() {
            if self.requests.iter().any(|(id, _)| parked.tickets.contains(id)) {
                return;
            }
            let Some(at) = parked.deadline else {
                parked.deadline = Self::settle_later(cx);
                return;
            };
            if Instant::now() < at {
                return;
            }
            let edges = self.connection.client.graph().map_or(&[][..], |g| &g.edges[..]);
            self.graph.undo.close_parked(edges, &self.state.layout.tabs);
        }
        let busy = self.geometry.is_some();
        let Some(open) = &mut self.graph.undo.open else { return };
        // A pane or divider drag seals its edit when it ends.
        open.sealed |= open.geometry && !busy;
        let waiting = self.requests.iter().any(|(id, _)| !open.earlier.contains(id));
        if !open.sealed || busy || waiting {
            return;
        }
        match open.deadline {
            None => open.deadline = Self::settle_later(cx),
            Some(at) if Instant::now() >= at => self.close_graph_edit(),
            Some(_) => {}
        }
    }

    fn close_graph_edit(&mut self) {
        let edges = self.connection.client.graph().map_or(&[][..], |g| &g.edges[..]);
        self.graph.undo.close(edges, &self.state.layout.tabs);
    }

    pub(crate) fn graph_undo(&mut self, backwards: bool) -> Result<()> {
        if self.graph_undo_waits() || !self.graph.undo.queued.is_empty() {
            self.graph.undo.queued.push_back(backwards);
            return Ok(());
        }
        self.graph_undo_now(backwards)
    }

    /// Whether a restore or an edit is still unsettled.
    fn graph_undo_waits(&self) -> bool {
        let history = &self.graph.undo;
        history.restore.is_some() || history.settling.is_some() || history.open.as_ref().is_some_and(|open| {
            !history.parked.is_empty() || open.deadline.is_some() || !open.sealed
                || self.requests.iter().any(|(id, _)| !open.earlier.contains(id))
        })
    }

    fn graph_undo_now(&mut self, backwards: bool) -> Result<()> {
        self.close_graph_edit();
        let history = &self.graph.undo;
        let Some(entry) = history.steps.next(backwards) else {
            return Ok(());
        };
        let (Some(current), Some(tab)) = (self.graph_snap(), self.tab) else { return Ok(()) };
        let layout = &self.state.layout.tabs[&tab];
        let nodes = self.connection.client.graph().map_or(&[][..], |g| &g.nodes[..]);
        let resume = history.retry.as_ref().is_some_and(|(previous, direction)| *direction == backwards && Rc::ptr_eq(previous, entry));
        let plan = match graph_history::plan(&**entry, backwards, resume, &current, &layout.graph_visual, nodes) {
            Ok(plan) => plan,
            Err(conflict) => {
                // GraphWorkspaceTools.restore_edit: push_warning feeds Messages.
                self.messages.warn(self.label(conflict.message()));
                return Ok(());
            }
        };
        let tab_layout = plan.apply(layout);
        let entry = entry.clone();
        let mut commands = Vec::new();
        for (method, edges) in [("graph.connect", &plan.connect), ("graph.disconnect", &plan.disconnect)] {
            for edge in edges {
                let pane = pane_id::parse(&edge.from).ok_or_else(|| anyhow::anyhow!("Missing graph pane"))?;
                commands.push(json!({"type":"rpc","session":pane,"method":method,"params":super::connect_params(edge)}));
            }
        }
        if let Some(layout) = tab_layout {
            commands.push(json!({"type":"workspace_edit","expected_revision":self.state.revision,
                "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}));
        }
        let mut restore = Restore { entry, backwards, tickets: BTreeSet::new(), failed: false };
        let result = commands.into_iter().try_for_each(|command| -> Result<()> {
            let ticket = self.connection.client.request_async(command)?;
            self.requests.push((ticket, None));
            restore.tickets.insert(ticket);
            Ok(())
        });
        restore.failed = result.is_err();
        self.graph.undo.restore = Some(restore);
        self.graph.undo.finish_restore();
        result
    }

    /// Cmd+Z / Cmd+Shift+Z (Ctrl on other systems), except while a browser
    /// pane or text-entry overlay keeps its own undo. The key's release is
    /// consumed.
    pub(crate) fn graph_undo_key(&mut self, k: &Keystroke, action: input::KeyAction) -> Result<bool> {
        if !should_handle_graph_undo_key(
            k,
            action,
            cfg!(target_os = "macos"),
            self.pane,
            self.palette.open,
            self.tab_menu.open,
        ) {
            return Ok(false);
        }
        self.held.insert(k.key.clone());
        self.graph_undo(!k.modifiers.shift)?;
        Ok(true)
    }
}

fn should_handle_graph_undo_key(
    k: &Keystroke,
    action: input::KeyAction,
    mac: bool,
    pane: Option<u64>,
    palette_open: bool,
    tab_menu_open: bool,
) -> bool {
    let m = k.modifiers;
    let command = if mac {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    action == input::KeyAction::Press
        && k.key == "z"
        && command
        && !m.alt
        && !palette_open
        && !tab_menu_open
        && !pane.is_some_and(|id| id >= pane_id::CHROMIUM_BASE)
}

#[cfg(test)]
mod tests {
    use super::{History, Open, Restore, Snap, should_handle_graph_undo_key};
    use super::input::KeyAction;
    use super::pane_id::CHROMIUM_BASE;
    use graffitty_protocol::graph::Edge;
    use graffitty_workspace_core::tiling::{TabLayout, Window};
    use std::rc::Rc;

    fn edge(from: &str, to: &str) -> Edge {
        Edge { from: from.into(), to: to.into(), from_port: "send".into(), to_port: "in".into(), send: true, ..Default::default() }
    }

    #[test]
    fn an_edit_settling_after_a_tab_switch_is_recorded_for_its_own_tab() {
        let layout = |key: &str| TabLayout { windows: vec![Window::new(key, [0., 0., 100., 100.])], ..Default::default() };
        let before = Snap::of_tab(1, &[edge("t1", "t2")], &layout("t1"));
        let open = || Open { before: before.clone(), earlier: Default::default(), sealed: true, geometry: false, deadline: None, tickets: Default::default() };
        let mut history = History { open: Some(open()), ..Default::default() };
        // Tab 2 is visible by now; the wire cut in tab 1 has been applied.
        history.close(&[], &[(1, layout("t1")), (2, layout("t3"))].into());
        assert!(history.open.is_none());
        let step = history.steps.next(true).expect("the cut in tab 1 is one undo step");
        assert_eq!(step.before, before);
        assert_eq!(step.after, Snap::of_tab(1, &[], &layout("t1")));
        // A tab closed before its edit settled leaves nothing to undo.
        history.open = Some(open());
        history.close(&[], &[(2, layout("t3"))].into());
        assert!(history.open.is_none());
        assert_eq!(history.depth(), (1, 0));
    }

    #[test]
    fn an_edit_in_another_tab_keeps_the_unanswered_one_as_its_own_step() {
        let layout = |key: &str| TabLayout { windows: vec![Window::new(key, [0., 0., 100., 100.])], ..Default::default() };
        let tabs = [(1, layout("t1")), (2, layout("t3"))].into();
        let (first, second) = (edge("t1", "t2"), edge("t3", "t4"));
        let both = [first.clone(), second.clone()];
        let open = |tab, key: &str, earlier: &[u64]| Open {
            before: Snap::of_tab(tab, &both, &layout(key)),
            earlier: earlier.iter().copied().collect(),
            sealed: true,
            geometry: false,
            deadline: None,
            tickets: Default::default(),
        };
        let mut history = History { open: Some(open(1, "t1", &[3])), ..Default::default() };
        // Tab 1's cut (request 4) is unanswered when tab 2 starts an edit.
        let next = open(2, "t3", &[3, 4]);
        assert!(!history.resume(&next.before, &[3, 4], false));
        assert!(history.open.is_none());
        assert_eq!(history.parked[0].tickets, [4].into());
        history.open = Some(next);
        // A retry still belongs to the parked edit, not the newer tab.
        history.replace_visual_ticket(4, 7);
        assert_eq!(history.parked[0].tickets, [7].into());
        assert_eq!(history.open.as_ref().unwrap().earlier, [3, 7].into());
        assert!(history.open.as_ref().unwrap().tickets.is_empty());
        // Both cuts have arrived by the time the first one settles.
        history.close_parked(&[], &tabs);
        history.close(&[], &tabs);
        assert_eq!(history.depth(), (2, 0));
        let step = history.steps.next(true).unwrap().clone();
        assert_eq!(step.before, Snap::of_tab(2, &[second.clone()], &layout("t3")));
        assert_eq!(step.after, Snap::of_tab(2, &[], &layout("t3")));
        history.steps.commit(true, |e| Rc::ptr_eq(e, &step));
        let step = history.steps.next(true).unwrap();
        assert_eq!(step.before, Snap::of_tab(1, &both, &layout("t1")));
        assert_eq!(step.after, Snap::of_tab(1, &[second], &layout("t1")));

        // Returning to a tab with an unsettled edit continues that edit.
        let mut history = History { open: Some(open(2, "t3", &[])), parked: vec![open(1, "t1", &[])], ..Default::default() };
        assert!(history.resume(&open(1, "t1", &[]).before, &[4, 5], false));
        assert_eq!(history.open.as_ref().unwrap().before.tab, 1);
        assert_eq!(history.parked.iter().map(|o| o.before.tab).collect::<Vec<_>>(), [2]);
    }

    // Planning and conflicts are tested in workspace-core graph_history.
    #[test]
    fn restore_waits_for_all_replies_and_keeps_a_failed_step_for_retry() {
        let layout = TabLayout { windows: vec![Window::new("t1", [0., 0., 100., 100.])], ..Default::default() };
        let mut history = History::default();
        history.steps.record(Snap::of_tab(1, &[edge("t1", "t2")], &layout), Snap::of_tab(1, &[], &layout));
        let entry = history.steps.next(true).unwrap().clone();
        let restore = || Restore { entry: entry.clone(), backwards: true, tickets: [4, 5].into(), failed: false };
        history.restore = Some(restore());
        history.restore_reply(4, true);
        history.restore_reply(5, false);
        assert_eq!(history.depth(), (1, 0));
        assert!(history.retry.as_ref().is_some_and(|(e, backwards)| Rc::ptr_eq(e, &entry) && *backwards));
        history.restore = Some(restore());
        history.restore_reply(5, true);
        assert_eq!(history.depth(), (1, 0), "still waiting for ticket 4");
        history.restore_reply(4, true);
        assert_eq!(history.depth(), (0, 1));
        assert!(history.retry.is_none());
    }

    #[test]
    fn graph_undo_defers_to_palette_tab_menu_and_browser_panes() {
        let stroke = |chord: &'static str| gpui::Keystroke::parse(chord).unwrap();
        let terminal = Some(1);
        let browser = Some(CHROMIUM_BASE);
        for (mac, chord) in [(true, "cmd-z"), (true, "cmd-shift-z"), (false, "ctrl-z"), (false, "ctrl-shift-z")] {
            let k = stroke(chord);
            assert!(should_handle_graph_undo_key(&k, KeyAction::Press, mac, terminal, false, false));
            assert!(should_handle_graph_undo_key(&k, KeyAction::Press, mac, None, false, false));
            assert!(!should_handle_graph_undo_key(&k, KeyAction::Release, mac, terminal, false, false));
            assert!(!should_handle_graph_undo_key(&k, KeyAction::Press, mac, terminal, true, false));
            assert!(!should_handle_graph_undo_key(&k, KeyAction::Press, mac, terminal, false, true));
            assert!(!should_handle_graph_undo_key(&k, KeyAction::Press, mac, browser, false, false));
        }
        assert!(!should_handle_graph_undo_key(&stroke("ctrl-z"), KeyAction::Press, true, terminal, false, false));
        assert!(!should_handle_graph_undo_key(&stroke("cmd-z"), KeyAction::Press, false, terminal, false, false));
        assert!(!should_handle_graph_undo_key(&stroke("cmd-alt-z"), KeyAction::Press, true, terminal, false, false));
    }

    #[test]
    fn terminal_editing_keys_never_trigger_graph_undo() {
        for chord in ["backspace", "delete", "f", "ctrl-j", "alt-p", "z"] {
            let stroke = gpui::Keystroke::parse(chord).unwrap();
            for mac in [true, false] {
                for action in [KeyAction::Press, KeyAction::Release] {
                    for pane in [Some(1), None] {
                        assert!(
                            !should_handle_graph_undo_key(&stroke, action, mac, pane, false, false),
                            "{chord} mac={mac} action={action:?} pane={pane:?} must not trigger graph undo"
                        );
                    }
                }
            }
        }
    }
}
