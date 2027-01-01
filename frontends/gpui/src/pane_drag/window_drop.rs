//! Drops on another window, the MERGE drag mode: a pane moves into that
//! window's tab ("Move here"); a tab joins it as its layout preview shows.
use super::*;
use super::tab_join;
use graffitty_workspace_core::tiling::Proposal;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DropTarget {
    Tab(u64),
    Slot { family_member: u64, slot: usize },
}

impl DropTarget {
    pub(super) fn shown(tab: Option<u64>, empty: Option<(u64, usize)>) -> Option<Self> {
        tab.map(Self::Tab).or_else(|| empty.map(|(family_member, slot)| Self::Slot { family_member, slot }))
    }

    fn preview(self, state: &Snapshot) -> Option<(u64, TabLayout)> {
        match self {
            Self::Tab(id) => Some((id, state.layout.tabs.get(&id)?.clone())),
            // The server assigns the ID on regroup. Only the proposed geometry is used.
            Self::Slot { family_member, .. } => Some((family_member, state.layout.new_tab_layout())),
        }
    }

    fn received(self, state: &Snapshot, selected: Option<u64>, acknowledged: u64, key: &str) -> bool {
        if selected != Some(acknowledged)
            || !state.layout.tabs.get(&acknowledged).is_some_and(|layout| layout.window(key).is_some())
        {
            return false;
        }
        match self {
            Self::Tab(tab) => tab == acknowledged,
            Self::Slot { family_member, slot } => state.subtabs.as_ref().is_some_and(|subtabs| {
                subtabs.address(acknowledged).is_some_and(|(family, current_slot)| {
                    current_slot == slot && subtabs.address(family_member).is_none_or(|(origin, _)| origin == family)
                })
            }),
        }
    }
}

fn drop_rect(plan: Option<&Proposal>, key: &str, point: [f32; 2], size: [f32; 2]) -> Rect {
    plan.and_then(|plan| plan.rectangles.get(key).copied())
        .unwrap_or([point[0] - size[0] * 0.5, point[1] - size[1] * 0.5, size[0], size[1]])
}

/// The source tab as it was before a Sessions hover replaced its topology.
pub(crate) struct CarriedTab {
    pub(super) tab: u64,
    origin: String,
    layout: TabLayout,
    area: [f32; 4],
    grab: [f32; 2],
    edges: Vec<(String, String)>,
    components: Vec<Vec<u64>>,
}

impl CarriedTab {
    pub(crate) fn tab(&self) -> u64 {
        self.tab
    }

    /// The tab's Main area and layout, for its drag preview.
    pub(crate) fn shape(&self) -> ([f32; 4], &TabLayout) {
        (self.area, &self.layout)
    }
}

/// The caption a strip slot shows for a dragged tab: its live caption while
/// this window shows the tab's session, else the one the drag carries. A
/// Sessions preview shows another session, which has no caption for it.
fn strip_caption(shown: Option<&str>, carried: &str) -> String {
    shown.filter(|caption| !caption.is_empty()).unwrap_or(carried).to_owned()
}

/// Live panes carried from another window into this window's canvas,
/// rendered inside target `world` at target canvas projection below
/// `WorkspaceDropPreview` tiling outlines.
#[derive(Clone)]
pub(crate) struct LiveCarry {
    pub source: WeakEntity<Desktop>,
    pub source_window: AnyWindowHandle,
    pub anchor: String,
    /// Shown carried panes and their live positions in TARGET canvas units.
    pub placements: BTreeMap<String, [f32; 4]>,
    /// The tab they come from, the graph among them, and how far they moved.
    pub tab: u64,
    pub graph: Rc<graph::diagram::CarriedGraph>,
    pub shift: [f32; 2],
    pub(super) target: DropTarget,
    /// Proposed tiling/floating layout (with `physics_anchor = Some(anchor)`).
    pub plan: Option<Rc<Proposal>>,
    pub restore_main: bool,
}

/// Released source panes waiting for cross-session transfer completion,
/// grouped by the server connected components that move atomically together.
#[derive(Clone)]
struct SourceRollback {
    source: WeakEntity<Desktop>,
    components: Vec<Vec<u64>>,
}

impl SourceRollback {
    fn flat(&self) -> Vec<u64> {
        self.components.iter().flatten().copied().collect()
    }

    fn remaining(&self, metadata: &BTreeMap<u64, Value>, transferred: &std::collections::BTreeSet<u64>) -> Option<Self> {
        let components = remaining_components(&self.components, metadata, transferred);
        (!components.is_empty()).then(|| Self { source: self.source.clone(), components })
    }

    fn for_step(
        self,
        step: ReceiveStep,
        metadata: &BTreeMap<u64, Value>,
        transferred: &std::collections::BTreeSet<u64>,
    ) -> Option<Self> {
        let components = step_rollback_components(step, &self.components, metadata, transferred);
        (!components.is_empty()).then(|| Self { source: self.source, components })
    }
}

/// Whether `receive_panes` is starting a drop or continuing after a confirmed
/// transfer topology update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiveStep {
    /// A pane drag moves exactly one component from the drag start.
    Pane,
    Initial,
    FollowUp,
}

/// One guarded request moves every key of a pane drag. Only a tab merge
/// can leave separate components for a later request.
fn take_drop_anchor(keys: &mut Vec<String>, step: ReceiveStep) -> (String, Option<Vec<String>>) {
    if step == ReceiveStep::Pane {
        (keys[0].clone(), Some(std::mem::take(keys)))
    } else {
        (keys.remove(0), None)
    }
}

/// Outcome of polling a `pane_drop_replies` channel without blocking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AckPoll {
    Pending,
    Acknowledged,
    Closed,
}

/// Outcome of a single `receive_panes` step, determining who owns source rollback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReceiveOutcome {
    /// Same-session drop or drop could not start; caller rolls back all released panes.
    NotTransferred,
    /// Cross-session transfer is in flight; `transfer_sources` / `continue_pane_drop` owns rollback.
    InFlight,
    /// Every requested key was already in the destination tab; caller rolls back only unmoved panes.
    Arrived,
}

/// Identifies which drag owns a `Hint` so stale hints from a cancelled drag
/// expire immediately without re-entrantly borrowing the source `Desktop`.
#[derive(Clone)]
enum HintDrag {
    /// Held weakly against `Drag::token`; drops as soon as `Desktop::geometry` clears.
    /// `ended` closes on the same drop so an idle target window wakes to clear its preview.
    Pane {
        token: std::sync::Weak<()>,
        ended: async_channel::Receiver<()>,
    },
    /// Owned by a tab drag (`Desktop::dragging_tab`).
    Tab,
}

/// Whether `drag` is still active; skips reading `tab_dragging` when the
/// caller is already borrowing the source window.
fn hint_drag_active(drag: &HintDrag, same_window: bool, tab_dragging: impl FnOnce() -> bool) -> bool {
    match drag {
        HintDrag::Pane { token, .. } => token.upgrade().is_some(),
        HintDrag::Tab => same_window || tab_dragging(),
    }
}

/// Whether two hints belong to the same underlying drag so `set_hint` reuses
/// its active watcher instead of spawning one per pointer sample.
fn same_drag_watch(prev: &HintDrag, next: &HintDrag) -> bool {
    match (prev, next) {
        (HintDrag::Pane { token: a, .. }, HintDrag::Pane { token: b, .. }) => std::sync::Weak::ptr_eq(a, b),
        (HintDrag::Tab, HintDrag::Tab) => true,
        _ => false,
    }
}

fn same_watch_target<W: Eq>(
    prev_source: W,
    prev_target: W,
    prev_drag: &HintDrag,
    next_source: W,
    next_target: W,
    next_drag: &HintDrag,
) -> bool {
    prev_source == next_source && prev_target == next_target && same_drag_watch(prev_drag, next_drag)
}

fn same_hint_watch(prev: &Hint, next: &Hint) -> bool {
    same_watch_target(
        prev.source_window,
        prev.window,
        &prev.drag,
        next.source_window,
        next.window,
        &next.drag,
    )
}

/// Whether a cross-window `Hint` is still live: both target and source windows
/// remain open and the owning drag has not ended.
fn hint_live(target_open: bool, source_alive: bool, drag_active: bool) -> bool {
    target_open && source_alive && drag_active
}

/// What another window shows while a drag would land there: a drop box
/// with its label (WorkspaceView.show_drop), the planned layout
/// (WorkspaceDropPreview), or live carried panes (`LivePaneDrag`). Window-local.
#[derive(Clone)]
pub(crate) struct Hint {
    pub window: AnyWindowHandle,
    /// The dragging window that created this hint; once closed, the hint is stale.
    pub source: WeakEntity<Desktop>,
    pub source_window: AnyWindowHandle,
    drag: HintDrag,
    pub zone: Option<(Bounds<Pixels>, String)>,
    /// Each planned pane, incoming or already there, inside `clip`.
    pub layout: Vec<(Bounds<Pixels>, bool)>,
    /// Graph edges connecting incoming panes inside `clip` (WorkspaceDropPreview.connections).
    pub edges: Vec<(Point<Pixels>, Point<Pixels>)>,
    pub clip: Bounds<Pixels>,
    /// The canvas projection's scale, for outline widths.
    pub scale: f32,
    /// TabStrip.set_external_drop_hint: the strip slot a new tab would
    /// take there, and its title.
    pub strip: Option<(usize, String)>,
    /// Live carried panes previewed in `window`'s canvas.
    pub live: Option<LiveCarry>,
}

impl Hint {
    /// Whether this hint still belongs to an open target window and an active
    /// drag in its source window. Skips reading `source` when `borrowed_window`
    /// is already borrowing that `Desktop`.
    fn is_active(&self, borrowed_window: Option<AnyWindowHandle>, cx: &App) -> bool {
        if !cx.windows().contains(&self.window) {
            return false;
        }
        let Some(source) = self.source.upgrade() else {
            return false;
        };
        let drag_active = hint_drag_active(
            &self.drag,
            borrowed_window == Some(self.source_window),
            || source.read(cx).dragging_tab.is_some(),
        );
        hint_live(true, true, drag_active)
    }
}

#[derive(Default)]
pub(crate) struct Hints {
    current: Option<Hint>,
    /// Wakes on `Drag` drop so an idle target window clears its stale preview.
    watcher: Option<gpui::Task<()>>,
    /// Clears stale hints when the source `Desktop` releases (window close).
    source_release: Option<gpui::Subscription>,
    /// Clears stale hints when the target `Desktop` releases (window close).
    target_release: Option<gpui::Subscription>,
}
impl Global for Hints {}

/// What a release over another window does.
#[derive(Clone)]
struct Target {
    window: WindowHandle<Desktop>,
    /// The pointer in that window's coordinates.
    local: Point<Pixels>,
    /// Over its tab bar: the drag becomes a new tab there (DragMode.DOCKED).
    strip: bool,
}

/// TerminalApplication.DOCK_ENTER_MARGIN / DOCK_LEAVE_MARGIN: a drag joins
/// a tab bar within 6 pt of it and leaves once 28 pt away.
const DOCK_ENTER_MARGIN: f32 = 6.;
const DOCK_LEAVE_MARGIN: f32 = 28.;

/// Only windows above the source can cover a point inside it. Without a
/// reliable stacking order, keep the local drop.
fn covered_by_sibling<T: Copy + Eq>(stack: &[T], own: T, mut covers: impl FnMut(T) -> bool) -> bool {
    let Some(index) = stack.iter().position(|&handle| handle == own) else { return false };
    stack[..index].iter().copied().any(&mut covers)
}

pub(crate) fn outside_source(position: Point<Pixels>, win: &Window, source: &Desktop, cx: &mut App) -> bool {
    if !Bounds::new(Point::default(), win.viewport_size()).contains(&position) {
        return true;
    }
    let Some(stack) = cx.window_stack() else { return false };
    let desktop = placement::desktop_window_bounds(win, cx).origin + position * (1. / win.logical_units_per_point());
    covered_by_sibling(&stack, win.window_handle(), |handle| {
        if handle == source.host_window || tab_bar::live_tear::excluded(handle, cx) { return false; }
        let Some(window) = handle.downcast::<Desktop>() else { return false };
        window.update(cx, |_, w, cx| placement::desktop_window_bounds(w, cx).contains(&desktop)).unwrap_or(false)
    })
}

/// The frontmost other window in `member`'s multi-monitor group under
/// `position`. Works even when the target window currently shows an empty
/// subtab slot.
fn subtab_target_at(
    position: Point<Pixels>,
    win: &Window,
    member: &monitor_windows::Member,
    cx: &mut App,
) -> Option<WindowHandle<Desktop>> {
    let units = 1. / win.logical_units_per_point();
    let desktop = placement::desktop_window_bounds(win, cx).origin + position * units;
    let own = win.window_handle();
    let stack = cx.window_stack().unwrap_or_else(|| cx.windows());
    for handle in stack {
        if handle == own || tab_bar::live_tear::excluded(handle, cx) {
            continue;
        }
        let Some(window) = handle.downcast::<Desktop>() else { continue };
        let inside = window
            .update(cx, |ui, w, cx| {
                if !placement::desktop_window_bounds(w, cx).contains(&desktop) {
                    return None;
                }
                Some(ui.workspace_topology_ready && ui.pending_close.is_none() && member.contains(window))
            })
            .ok()
            .flatten();
        match inside {
            Some(true) => return Some(window),
            Some(false) => return None,
            None => continue,
        }
    }
    None
}

/// An empty (or occupied) multi-monitor subtab window's canvas under `position`,
/// using `subtab_target_at` so pane drops work even when the destination slot has
/// `ui.tab.is_none()`.
fn subtab_canvas_target_at(
    position: Point<Pixels>,
    win: &Window,
    member: &monitor_windows::Member,
    source: &Desktop,
    cx: &mut App,
) -> Option<Target> {
    let window = subtab_target_at(position, win, member, cx)?;
    let units = 1. / win.logical_units_per_point();
    let desktop = placement::desktop_window_bounds(win, cx).origin + position * units;
    let local = window
        .update(cx, |ui, w, cx| {
            let local = (desktop - placement::desktop_window_bounds(w, cx).origin) * w.logical_units_per_point();
            (source.shares_drag_server(ui) && ui.on_canvas(local, w)).then_some(local)
        })
        .ok()
        .flatten()?;
    Some(Target { window, local, strip: false })
}

/// The frontmost other Graffitty window under `position` (in `win`'s
/// coordinates) on the same server, with a tab bar or a tab to land in.
/// `strips`: the drag may become a new tab in another window's strip.
fn target_at(position: Point<Pixels>, win: &Window, source: &Desktop, strips: bool, cx: &mut App) -> Option<Target> {
    let units = 1. / win.logical_units_per_point();
    let desktop = placement::desktop_window_bounds(win, cx).origin + position * units;
    let own = win.window_handle();
    let docked = cx
        .try_global::<Hints>()
        .and_then(|h| h.current.as_ref())
        .filter(|h| h.strip.is_some() && h.is_active(Some(own), cx))
        .map(|h| h.window);
    let stack = cx.window_stack().unwrap_or_else(|| cx.windows());
    for handle in stack {
        if handle == own || handle == source.host_window || tab_bar::live_tear::excluded(handle, cx) {
            continue;
        }
        let Some(window) = handle.downcast::<Desktop>() else { continue };
        let margin = if docked == Some(handle) { DOCK_LEAVE_MARGIN } else { DOCK_ENTER_MARGIN };
        let found = window.update(cx, |ui, w, cx| {
            let bounds = placement::desktop_window_bounds(w, cx);
            if !bounds.contains(&desktop) {
                return None;
            }
            let local = (desktop - bounds.origin) * w.logical_units_per_point();
            let ready = source.shares_drag_server(ui) && ui.workspace_topology_ready && ui.pending_close.is_none();
            let bar = ui.tab_bar_height();
            let peer = ui.monitor.is_some() && source.workspace == ui.workspace
                && source.monitor.as_ref().is_some_and(|m| !m.switching() && m.handles().contains(&window));
            let strip = strips && ready && (ui.monitor.is_none() || peer) && bar > 0. && local.y < px(if peer { bar } else { bar + margin });
            Some((ready && (strip || ui.tab.is_some() && ui.on_canvas(local, w))).then_some((local, strip)))
        }).ok().flatten();
        match found {
            // The frontmost window under the pointer decides, even if it refuses.
            Some(local) => return local.map(|(local, strip)| Target { window, local, strip }),
            None => continue,
        }
    }
    None
}

/// The strip slot this window shows for another window's drag, if any.
pub(crate) fn strip_hint(window: &Window, cx: &mut App) -> Option<(usize, String)> {
    let own = window.window_handle();
    let (alive, strip) = cx
        .try_global::<Hints>()?
        .current
        .as_ref()
        .filter(|h| h.window == own)
        .map(|h| (h.is_active(Some(own), cx), h.strip.clone()))?;
    if !alive {
        window.defer(cx, |_, cx| clear_stale(cx));
        return None;
    }
    strip
}

/// The live carried panes this window should render in its canvas, if any.
pub(crate) fn live_carry(window: &Window, cx: &mut App) -> Option<LiveCarry> {
    let own = window.window_handle();
    let (alive, live) = cx
        .try_global::<Hints>()?
        .current
        .as_ref()
        .filter(|h| h.window == own)
        .map(|h| (h.is_active(Some(own), cx), h.live.clone()))?;
    if !alive {
        window.defer(cx, |_, cx| clear_stale(cx));
        return None;
    }
    live
}

/// Keys currently carried out of `window` into another window's live preview.
pub(crate) fn is_carried_out(window: &Window, cx: &App) -> Option<Vec<String>> {
    let own = window.window_handle();
    let hint = cx.try_global::<Hints>()?.current.as_ref()?;
    if !hint.is_active(Some(own), cx) {
        return None;
    }
    let live = hint.live.as_ref()?;
    (live.source_window == own).then(|| live.placements.keys().cloned().collect())
}

/// Refreshes the target window whenever a source window receives a new terminal,
/// or browser frame while live-carrying panes into it.
pub(crate) fn refresh_receiver(source_window: AnyWindowHandle, cx: &mut App) {
    let target = cx
        .try_global::<Hints>()
        .and_then(|h| h.current.as_ref())
        .filter(|h| h.live.as_ref().is_some_and(|l| l.source_window == source_window))
        .map(|h| h.window);
    if let Some(target) = target
        && target.update(cx, |_, w, _| w.refresh()).is_err()
    {
        cx.defer(|cx| clear_stale(cx));
    }
}

/// The strip hint for a drag titled `title` over `target`'s strip, its
/// slot kept while the pointer stays over its placeholder.
/// The slot `target`'s strip holds open for the drag from `source_window`.
fn strip_gap(target: &Target, source_window: AnyWindowHandle, cx: &App) -> Option<usize> {
    cx.try_global::<Hints>().and_then(|h| h.current.as_ref())
        .filter(|h| h.window == target.window.into() && h.is_active(Some(source_window), cx))
        .and_then(|h| h.strip.as_ref()).map(|(index, _)| *index)
}

/// A departing tab may have siblings that still mark the same gap.
fn surviving_anchor(layout: &graffitty_workspace_core::state::Subtabs, anchor: u64, retiring: Option<u64>) -> Option<u64> {
    if retiring != Some(anchor) {
        return Some(anchor);
    }
    let (family, _) = layout.address(anchor)?;
    layout.families[family].iter().flatten().copied().find(|&tab| tab != anchor)
}

#[core::prelude::v1::test]
fn monitor_gap_stays_before_surviving_sibling() {
    let layout = graffitty_workspace_core::state::Subtabs {
        families: vec![vec![Some(1), Some(2), None], vec![Some(3), None, None]],
        ..Default::default()
    };
    let before = |retiring| [1, 3].into_iter().find_map(|id| surviving_anchor(&layout, id, retiring));
    assert_eq!(before(Some(1)), Some(2));
    assert_eq!(before(None), Some(1));
    assert_eq!(surviving_anchor(&layout, 3, Some(3)), None);
}

/// Only a local move of an entire tab would leave the pane where it started.
pub(crate) fn monitor_insertion(cross_window: bool, whole: bool, label: Option<usize>) -> bool {
    label.is_none() && (cross_window || !whole)
}

#[core::prelude::v1::test]
fn monitor_strip_accepts_whole_groups_only_across_windows() {
    assert!(monitor_insertion(true, true, None));
    assert!(!monitor_insertion(false, true, None));
    assert!(monitor_insertion(false, false, None));
    assert!(!monitor_insertion(true, false, Some(0)));
    assert!(!monitor_insertion(true, true, Some(1)));
}

/// Resolve a label to its family, including empty labels on the receiving strip.
pub(super) fn monitor_hover(position: Point<Pixels>, win: &Window, source: &Desktop, cx: &mut App) -> Option<u64> {
    let member = source.monitor.as_ref()?;
    if member.switching() { return None; }
    let target = target_at(position, win, source, true, cx).filter(|t| t.strip && member.handles().contains(&t.window))?;
    let gap = strip_gap(&target, win.window_handle(), cx);
    let ui = target.window.read(cx).ok()?;
    let index = ui.strip_drop_hint(target.local, gap).hover_index?;
    Some(ui.numbered_slots().get(index)?.anchor())
}

fn strip_hover(target: &Target, source_window: AnyWindowHandle, cx: &mut App) -> Option<u64> {
    let gap = strip_gap(target, source_window, cx);
    target.window.update(cx, |ui, _, _| ui.strip_hovered(target.local, gap)).ok().flatten()
}

fn strip_target(
    source: WeakEntity<Desktop>,
    source_window: AnyWindowHandle,
    drag: HintDrag,
    target: &Target,
    title: String,
    cx: &mut App,
) -> Option<Hint> {
    let gap = strip_gap(target, source_window, cx);
    let hint = target.window.update(cx, |ui, _, _| ui.strip_drop_hint(target.local, gap)).ok()?;
    if !monitor_insertion(true, false, hint.hover_index) && target.window.read(cx).is_ok_and(|ui| ui.monitor.is_some()) {
        return None;
    }
    Some(Hint { window: target.window.into(), source, source_window, drag, zone: None, layout: Vec::new(), edges: Vec::new(), clip: Bounds::default(), scale: 1.,
        strip: Some((hint.index, title)), live: None })
}

fn set_hint(hint: Option<Hint>, cx: &mut App) {
    let (previous, previous_source, keep_watch) = {
        let hints = cx.default_global::<Hints>();
        let prev = hints.current.as_ref();
        let same = prev.zip(hint.as_ref()).is_some_and(|(p, n)| same_hint_watch(p, n));
        (
            prev.map(|h| h.window),
            prev.and_then(|h| h.live.as_ref()).map(|l| l.source_window),
            same && (hints.watcher.is_some() || hints.source_release.is_some() || hints.target_release.is_some()),
        )
    };
    let next = hint.as_ref().map(|h| h.window);
    let next_source = hint.as_ref().and_then(|h| h.live.as_ref()).map(|l| l.source_window);
    let (watcher, source_release, target_release) = if keep_watch {
        (None, None, None)
    } else {
        let watcher = hint.as_ref().and_then(|h| match &h.drag {
            HintDrag::Pane { ended, .. } => {
                let ended = ended.clone();
                Some(cx.spawn(async move |cx| {
                    let _ = ended.recv().await;
                    let _ = cx.update(|cx| clear_stale(cx));
                }))
            }
            HintDrag::Tab => None,
        });
        let source_release = hint.as_ref().and_then(|h| {
            let source = h.source.upgrade()?;
            Some(cx.observe_release(&source, |_, cx| {
                cx.defer(|cx| clear_stale(cx));
            }))
        });
        let target_release = hint.as_ref().and_then(|h| {
            if h.window == h.source_window {
                return None;
            }
            let target = h.window.downcast::<Desktop>()?.entity(cx).ok()?;
            Some(cx.observe_release(&target, |_, cx| {
                cx.defer(|cx| clear_stale(cx));
            }))
        });
        (watcher, source_release, target_release)
    };
    {
        let hints = cx.global_mut::<Hints>();
        hints.current = hint;
        if !keep_watch {
            hints.watcher = watcher;
            hints.source_release = source_release;
            hints.target_release = target_release;
        }
    }
    let mut refreshed = Vec::new();
    for window in [previous, next, previous_source, next_source].into_iter().flatten() {
        if !refreshed.contains(&window) {
            refreshed.push(window);
            let _ = window.update(cx, |_, w, _| w.refresh());
        }
    }
}

/// Builds a live cross-window pane drop preview on `target`: places `keys` in
/// target canvas coordinates using `grab_offset`, clamps to reachable bounds
/// (unless `hand`), computes a tiling proposal when hovering a tiling Main area,
/// and returns `Hint` with `live`.
#[allow(clippy::too_many_arguments)]
fn build_live_pane_hint(
    source: WeakEntity<Desktop>,
    source_window: AnyWindowHandle,
    drag: HintDrag,
    target: WindowHandle<Desktop>,
    local: Point<Pixels>,
    key: String,
    keys: &[String],
    orig: &BTreeMap<String, [f32; 4]>,
    incoming_windows: &[graffitty_workspace_core::tiling::Window],
    tab: u64,
    graph: Rc<graph::diagram::CarriedGraph>,
    grab_offset: [f32; 2],
    started_outside_main: bool,
    hand: bool,
    fallback_label: String,
    cx: &mut App,
) -> Option<Hint> {
    let anchor_orig = orig.get(&key).copied()?;
    let shown_keys: std::collections::BTreeSet<&str> = incoming_windows
        .iter()
        .filter(|w| w.shown)
        .map(|w| w.key.as_str())
        .collect();
    target
        .update(cx, |ui, w, _| {
            let clip = ui.canvas_bounds(w);
            let destination = DropTarget::shown(ui.tab, ui.empty_slot)?;
            let area = ui.canvas_area()?;
            // Laid out among the target's tiles, also while its docks slide.
            let Some(point) = ui.laid_canvas_point(local, w) else { return None };
            let (scale, ..) = ui.sheet_projection(w, area);
            let mut anchor_rect = [
                point[0] - grab_offset[0],
                point[1] - grab_offset[1],
                anchor_orig[2],
                anchor_orig[3],
            ];
            if !hand {
                if let Some((start, end)) = ui.visible_canvas_bounds(w, 0.) {
                    anchor_rect[0] = graffitty_scene_core::pane_physics::held_x(anchor_rect[0], point[0], start[0], end[0]);
                    let max_y = (end[1] - pane_header::HEIGHT).max(start[1]);
                    anchor_rect[1] = anchor_rect[1].clamp(start[1], max_y);
                }
            }
            let delta = [anchor_rect[0] - anchor_orig[0], anchor_rect[1] - anchor_orig[1]];
            let mut all_placements = BTreeMap::new();
            let mut shown_placements = BTreeMap::new();
            for k in keys {
                if let Some(&r) = orig.get(k) {
                    let placed = [r[0] + delta[0], r[1] + delta[1], r[2], r[3]];
                    all_placements.insert(k.clone(), placed);
                    if shown_keys.is_empty() || shown_keys.contains(k.as_str()) {
                        shown_placements.insert(k.clone(), placed);
                    }
                }
            }
            let inside_main = point[0] >= area[0]
                && point[0] < area[0] + area[2]
                && point[1] >= area[1]
                && point[1] < area[1] + area[3];
            let restore_main = started_outside_main && inside_main;
            let plan = destination.preview(&ui.state).and_then(|(target_tab, mut dest)| {
                if dest.enabled {
                    dest.tiles = dest.normalized_tiles();
                }
                dest.preview_pane_drop(
                    target_tab,
                    &key,
                    incoming_windows.to_vec(),
                    area,
                    point,
                    &all_placements,
                    restore_main,
                )
                .ok()
                .map(|mut p| {
                    p.layout.physics_anchor = Some(key.clone());
                    Rc::new(p)
                })
            });
            // WorkspaceDropPreview.present(..., show_incoming = false): show
            // tiling slot outlines ONLY while hovering a tiling Main area.
            let layout: Vec<(Bounds<Pixels>, bool)> = plan
                .as_ref()
                .filter(|p| p.layout.enabled && inside_main)
                .map(|p| {
                    tab_join::outlines(p, area)
                        .into_iter()
                        .map(|(rect, incoming)| (ui.project_rect(ui.shown_planned(rect, true), area, w), incoming))
                        .collect()
                })
                .unwrap_or_default();
            let zone = shown_placements.is_empty().then(|| {
                let sz = size(px(anchor_orig[2] * scale), px(anchor_orig[3] * scale));
                (Bounds::new(local - gpui::point(sz.width / 2., sz.height / 2.), sz), fallback_label)
            });
            Some(Hint {
                window: target.into(),
                source: source.clone(),
                source_window,
                drag,
                zone,
                layout,
                edges: Vec::new(),
                clip,
                scale,
                strip: None,
                live: (!shown_placements.is_empty()).then_some(LiveCarry {
                    source,
                    source_window,
                    anchor: key,
                    placements: shown_placements,
                    tab,
                    graph,
                    shift: delta,
                    target: destination,
                    plan,
                    restore_main,
                }),
            })
        })
        .ok()
        .flatten()
}

/// End a cross-window drag's hint at once.
pub(crate) fn clear(cx: &mut App) {
    if cx.try_global::<Hints>().is_some_and(|h| h.current.is_some()) {
        set_hint(None, cx);
    }
}

/// Clears `Hints` when its target window has closed or its owning drag has ended.
pub(super) fn clear_stale(cx: &mut App) {
    if cx
        .try_global::<Hints>()
        .and_then(|h| h.current.as_ref())
        .is_some_and(|h| !h.is_active(None, cx))
    {
        set_hint(None, cx);
    }
}

/// The hint this window shows, if a drag in another window targets it.
pub(crate) fn hint(window: &Window, cx: &mut App) -> Option<Div> {
    let own = window.window_handle();
    let (alive, hint) = cx
        .try_global::<Hints>()?
        .current
        .as_ref()
        .filter(|h| h.window == own)
        .map(|h| (h.is_active(Some(own), cx), h.clone()))?;
    if !alive {
        window.defer(cx, |_, cx| clear_stale(cx));
        return None;
    }
    if hint.strip.is_some() {
        return None;
    }
    if let Some((bounds, label)) = &hint.zone {
        return Some(div().absolute().left(bounds.left()).top(bounds.top()).w(bounds.size.width).h(bounds.size.height)
            .rounded(px(8.)).border_2().border_color(rgb(0x88baff)).bg(Rgba { r: 0.25, g: 0.49, b: 0.8, a: 0.25 })
            .flex().items_center().justify_center().p(px(16.)).text_color(rgb(0xffffff)).child(label.clone()));
    }
    // WorkspaceDropPreview._draw: arrivals blue and bold, the tiles they
    // join faint green; line widths are canvas units.
    let clip = hint.clip;
    let edges = hint.edges.clone();
    let edge_width = (2.5 * hint.scale).max(1.);
    let edge_layer = (!edges.is_empty()).then(|| {
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                for &(from, to) in &edges {
                    let mut path = gpui::PathBuilder::stroke(px(edge_width));
                    path.move_to(bounds.origin + (from - clip.origin));
                    path.line_to(bounds.origin + (to - clip.origin));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, Rgba { r: 0.50, g: 0.74, b: 1.0, a: 0.85 });
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    });
    let outlines = hint.layout.iter().map(|(bounds, incoming)| {
        let (color, fill, width) = if *incoming { (0x80bdff, 0.24, 4.) } else { (0xa5d9c5, 0.10, 2.) };
        let mut fill_color = rgb(color);
        fill_color.a = fill;
        div().absolute().left(bounds.left() - clip.left()).top(bounds.top() - clip.top())
            .w(bounds.size.width).h(bounds.size.height).bg(fill_color)
            .border(px((width * hint.scale).max(1.))).border_color(rgb(color))
    });
    Some(div().absolute().left(clip.left()).top(clip.top()).w(clip.size.width).h(clip.size.height)
        .overflow_hidden().children(edge_layer).children(outlines))
}

impl Desktop {
    /// The dragged pane's key and size, while a pane (not a divider or a
    /// resize) is being moved.
    fn moving_key(&self) -> Option<(String, [f32; 2], f32)> {
        let drag = self.geometry.as_ref().filter(|d| d.changed)?;
        let Handle::Position(key) = &drag.handle else { return None };
        let size = drag.layout.clone().arrange(drag.area).get(key).map_or([640., 400.], |r| [r[2], r[3]]);
        Some((key.clone(), size, drag.scale))
    }

    fn shares_drag_server(&self, other: &Desktop) -> bool {
        self.connection.descriptor == other.connection.descriptor && self.session_group() == other.session_group()
    }

    /// The graph among the dragged panes: live, or as it was at the press
    /// while a Sessions hover shows another session.
    pub(crate) fn drag_graph(&self, drag: &Drag) -> Rc<graph::diagram::CarriedGraph> {
        if self.workspace != drag.origin_session {
            return drag.carried_graph.clone();
        }
        let visual = self.state.layout.tabs.get(&drag.tab).map_or(&drag.layout.graph_visual, |layout| &layout.graph_visual);
        Rc::new(self.carried_graph(&drag.carried_keys, visual))
    }

    /// Groups released source pane IDs into server connected components
    /// (graph wires plus `owner`, `filetree_owner`, and `spawned_by`), matching
    /// `apps/server/src/regroup.rs::connection_edges`.
    fn released_components(&self, panes: &[u64]) -> Vec<Vec<u64>> {
        let mut edges = Vec::new();
        if let Some(graph) = self.connection.client.graph() {
            for edge in &graph.edges {
                if let (Some(from), Some(to)) = (pane_id::parse(&edge.from), pane_id::parse(&edge.to)) {
                    edges.push((from, to));
                }
            }
        }
        for (&id, meta) in &self.metadata {
            for parent in ["owner", "filetree_owner", "spawned_by"] {
                if let Some(owner) = meta[parent].as_u64() {
                    edges.push((owner, id));
                }
            }
        }
        pane_components(panes, &edges)
    }

    /// A pane drag outside this window: previews live carried panes and tiling snap
    /// outlines on the window under the pointer, or its new tab in that window's strip.
    /// Returns whether another window takes the drag.
    pub(crate) fn cross_window_motion(&mut self, position: Point<Pixels>, outside: bool, win: &Window, cx: &mut Context<Self>) -> bool {
        if self.monitor.is_some() && self.geometry.as_ref().is_some_and(|d| d.detach) {
            set_hint(None, cx);
            return false;
        }
        let strips = self.strip_pane().is_some();
        let target = self.moving_key().filter(|_| outside).and_then(|(key, extent, scale)| {
            let target = target_at(position, win, self, strips, cx).or_else(|| {
                let member = self.monitor.as_ref()?;
                subtab_canvas_target_at(position, win, member, self, cx)
            })?;
            Some((target, key, extent, scale))
        });
        let source = cx.weak_entity();
        let source_window = win.window_handle();
        let hint = target.and_then(|(target, key, extent, scale)| {
            let drag_ref = self.geometry.as_ref()?;
            let hint_drag = HintDrag::Pane {
                token: std::sync::Arc::downgrade(&drag_ref.token),
                ended: drag_ref.end_rx.clone(),
            };
            if target.strip {
                return strip_target(source, source_window, hint_drag, &target, self.pane_drag_title(&key), cx);
            }
            let keys = self.transfer_keys(&key);
            let label = if keys.len() > 1 { self.pane_drag_title(&key) } else { self.label("Move here") };
            let drag = self.geometry.as_ref()?;
            let orig = drag.layout.clone().arrange(drag.area);
            let grab_offset = drag.grab;
            let incoming_windows: Vec<_> = keys
                .iter()
                .filter_map(|k| drag.layout.window(k).cloned())
                .collect();
            let started_outside_main = drag.started_outside_main;
            let (tab, graph) = (drag.tab, self.drag_graph(drag));
            build_live_pane_hint(
                source.clone(),
                source_window,
                hint_drag.clone(),
                target.window,
                target.local,
                key,
                &keys,
                &orig,
                &incoming_windows,
                tab,
                graph,
                grab_offset,
                started_outside_main,
                false,
                label.clone(),
                cx,
            )
            .or_else(|| {
                let extent = size(px(extent[0] * scale), px(extent[1] * scale));
                Some(Hint {
                    window: target.window.into(),
                    source,
                    source_window,
                    drag: hint_drag,
                    zone: Some((Bounds::new(target.local - point(extent.width / 2., extent.height / 2.), extent), label)),
                    layout: Vec::new(),
                    edges: Vec::new(),
                    clip: Bounds::default(),
                    scale: 1.,
                    strip: None,
                    live: None,
                })
            })
        });
        let taken = hint.is_some();
        set_hint(hint, cx);
        taken
    }

    /// Releasing a pane over another window moves it (and its connected group)
    /// into that window's shown tab using the live-previewed layout plan, or
    /// into a new tab where its strip showed one. Returns whether it did.
    pub(crate) fn cross_window_drop(&mut self, position: Point<Pixels>, outside: bool, win: &Window, cx: &mut Context<Self>) -> bool {
        if self.monitor.is_some() && self.geometry.as_ref().is_some_and(|d| d.detach) {
            set_hint(None, cx);
            return false;
        }
        if !outside && self.monitor.is_some()
            && position.y >= px(0.) && position.y < px(self.tab_bar_height())
            && let Some((key, tab, whole)) = self.strip_pane()
        {
            let hint = self.local_pane_hint(position);
            if !monitor_insertion(false, whole, hint.hover_index) {
                self.abandon_geometry(cx);
            } else {
                self.insert_monitor_pane(key, tab, self.host_window.downcast::<Desktop>().unwrap(), hint.index, win, cx);
            }
            return true;
        }
        let strips = self.strip_pane().is_some();
        let target = outside
            .then(|| {
                target_at(position, win, self, strips, cx).or_else(|| {
                    let member = self.monitor.as_ref()?;
                    subtab_canvas_target_at(position, win, member, self, cx)
                })
            })
            .flatten();
        let drag_source = cx.weak_entity();
        let source_window = win.window_handle();
        let drag_hint = self.geometry.as_ref().map(|d| HintDrag::Pane {
            token: std::sync::Arc::downgrade(&d.token),
            ended: d.end_rx.clone(),
        });
        let slot = target
            .as_ref()
            .filter(|t| t.strip)
            .zip(drag_hint)
            .and_then(|(t, hint_drag)| {
                strip_target(drag_source, source_window, hint_drag, t, String::new(), cx)
            })
            .and_then(|h| h.strip);
        let active_live = target
            .as_ref()
            .filter(|t| !t.strip)
            .and_then(|t| {
                cx.try_global::<Hints>()
                    .and_then(|h| h.current.as_ref())
                    .filter(|h| h.window == t.window.into() && h.is_active(Some(source_window), cx))
                    .and_then(|h| h.live.clone())
            });
        set_hint(None, cx);
        let Some(target) = target else { return false };
        if target.strip {
            let (Some((index, _)), Some((key, tab, whole))) = (slot, self.strip_pane()) else { return false };
            if target.window.read(cx).is_ok_and(|ui| ui.monitor.is_some()) {
                self.insert_monitor_pane(key, tab, target.window, index, win, cx);
                return true;
            }
            let carried = self.transfer_keys(&key);
            self.cancel_geometry();
            self.move_pane_to_strip(key, tab, whole, carried, target.window, index, win, cx);
            return true;
        }
        let Some((key, size, _)) = self.moving_key() else { return false };
        let keys = self.transfer_keys(&key);
        let drag = self.geometry.as_ref().unwrap();
        let (origin, origin_tab) = (drag.origin_session.clone(), drag.tab);
        self.cancel_geometry();
        let cross_session = target
            .window
            .update(cx, |ui, _, _| ui.workspace != origin)
            .unwrap_or(false);
        let selection = (self.tab, self.pane);
        let released = if cross_session && origin == self.workspace {
            let ids: Vec<u64> = keys.iter().filter_map(|k| pane_id::parse(k)).collect();
            let whole = self.state.layout.tabs.get(&origin_tab).is_some_and(|layout| carries_only(layout, &keys))
                && self.tab_pane_ids(origin_tab).len() == ids.len();
            let result = if whole {
                self.release_transferred_tab(origin_tab).map(|_| ())
            } else {
                self.release_transferred_panes(&ids)
            };
            if let Err(error) = result {
                if !whole {
                    let restored = self.undo_transfer_release(&ids, selection);
                    self.result(restored, cx);
                }
                self.result(Err(error), cx);
                return true;
            }
            ids
        } else {
            Vec::new()
        };
        let arriving_components = if cross_session {
            carried_pane_components(&keys)
        } else {
            Vec::new()
        };
        let rollback = (!released.is_empty()).then(|| SourceRollback {
            source: cx.weak_entity(),
            components: arriving_components.clone(),
        });
        let result = target.window.update(cx, |ui, w, cx| {
            w.activate_window();
            let live = active_live.filter(|carry| DropTarget::shown(ui.tab, ui.empty_slot) == Some(carry.target));
            let restore_main = live.as_ref().is_some_and(|carry| carry.restore_main);
            let plan = live.and_then(|carry| carry.plan);
            ui.receive_panes(keys, &origin, origin_tab, target.local, size, plan, restore_main, rollback, arriving_components, ReceiveStep::Pane, w, cx)
        });
        let restore = match &result {
            Ok(outcome) => initial_drop_rollback(outcome, &released),
            Err(_) => released,
        };
        let _ = self.undo_transfer_release(&restore, selection);
        if let Ok(Err(error)) = result {
            self.result(Err(error), cx);
        }
        true
    }

    /// The pane this window drags that may become a tab in another
    /// window's strip: its key, its tab, and whether its connected group
    /// is that whole tab.
    fn strip_pane(&self) -> Option<(String, u64, bool)> {
        let drag = self.geometry.as_ref().filter(|d| d.changed && d.origin_session == self.workspace)?;
        let Handle::Position(key) = &drag.handle else { return None };
        Some((key.clone(), drag.tab, self.carries_whole_tab(key)))
    }

    pub(super) fn drop_into_empty_preview(&mut self, position: Point<Pixels>, win: &Window, cx: &mut Context<Self>) -> bool {
        if self.empty_slot.is_none() || self.monitor.is_none() || !self.on_canvas(position, win) {
            return false;
        }
        let Some((key, size, _)) = self.moving_key() else { return false };
        let Some(drag) = self.geometry.as_ref().filter(|d| d.origin_session == self.workspace) else { return false };
        let (source, origin) = (drag.tab, drag.origin_session.clone());
        let keys = self.transfer_keys(&key);
        self.cancel_geometry();
        let result = self.receive_panes(keys, &origin, source, position, size, None, false, None,
            Vec::new(), ReceiveStep::Pane, win, cx);
        self.result(result.map(|_| ()), cx);
        true
    }

    /// A split creates a fresh family in slot zero. Move only that new
    /// component to the receiver's slot, then reorder its whole family.
    fn insert_monitor_pane(&mut self, key: String, tab: u64, target: WindowHandle<Desktop>,
        index: usize, win: &Window, cx: &mut Context<Self>) {
        let carried = self.transfer_keys(&key);
        self.cancel_geometry();
        let peer = if target.window_id() == self.host_window.window_id() {
            &*self
        } else {
            let Ok(peer) = target.read(cx) else { return };
            peer
        };
        let Some(slot) = peer.monitor.as_ref().filter(|m| !m.switching()).map(|m| m.slot) else { return };
        // Moving a whole group can remove its original family. Anchor the
        // gap to the first surviving family after it.
        let Some(layout) = peer.state.subtabs.as_ref() else { return };
        let retiring = self.state.layout.tabs.get(&tab).is_some_and(|l| carries_only(l, &carried)).then_some(tab);
        let before = peer.numbered_slots().into_iter().skip(index)
            .find_map(|s| surviving_anchor(layout, s.anchor(), retiring));
        let generation = self.connection_generation;
        let workspace = self.workspace.clone();
        let mut request = split_request(&key, tab, &carried);
        cx.spawn_in(win, async move |source, cx| {
            for phase in 0..2 {
                let (tx, rx) = async_channel::bounded(1);
                let Ok(Some(ticket)) = source.update(cx, |ui, cx| {
                    if ui.connection_generation != generation || ui.workspace != workspace
                        || !ui.monitor.as_ref().is_some_and(|m| !m.switching() && m.handles().contains(&target))
                    { return None; }
                    match ui.connection.client.request_async(request.clone()) {
                        Ok(ticket) => {
                            ui.requests.push((ticket, None));
                            ui.pane_drop_replies.insert(ticket, tx);
                            Some(ticket)
                        }
                        Err(e) => { ui.result(Err(e), cx); None }
                    }
                }) else { return };
                let started = Instant::now();
                let mut acknowledged = None;
                let mut next = None;
                while started.elapsed() < Duration::from_secs(10) {
                    cx.background_executor().timer(Duration::from_millis(25)).await;
                    match poll_drop_ack(&mut acknowledged, &rx) {
                        AckPoll::Pending => continue,
                        AckPoll::Closed => break,
                        AckPoll::Acknowledged => {}
                    }
                    let moved = acknowledged.unwrap();
                    let done = target.update(cx, |ui, w, cx| {
                        if ui.workspace != workspace || !ui.monitor.as_ref().is_some_and(|m| m.slot == slot && !m.switching()) {
                            return true;
                        }
                        let Some(layout) = ui.state.subtabs.as_ref() else { return true };
                        let Some((family, current)) = layout.address(moved) else { return false };
                        if !ui.state.layout.tabs.get(&moved).is_some_and(|l| carries_only(l, &carried)) { return true; }
                        if current != slot {
                            if phase == 0 && layout.families[family].get(slot).copied().flatten().is_none() {
                                next = Some(guarded_move(json!({"type":"regroup","pane":key,"subtab":slot+1,"expected_revision":ui.state.revision}), moved, Some(&carried)));
                            }
                            return true;
                        }
                        let result = ui.select(Some(moved)).and_then(|_| {
                            if let Some(anchor) = before { ui.reorder_tab(moved, anchor)?; }
                            Ok(())
                        });
                        ui.result(result, cx);
                        if let Some(member) = ui.monitor.clone() { member.sync_family_for_tab(moved, ui, cx); }
                        w.activate_window();
                        cx.notify();
                        true
                    });
                    if !matches!(done, Ok(false)) { break; }
                }
                let _ = source.update(cx, |ui, _| ui.pane_drop_replies.remove(&ticket));
                let Some(regroup) = next else { return };
                request = regroup;
            }
        }).detach();
    }

    /// TerminalApplication._dock_pane: a pane sharing its tab first splits
    /// into a tab of its own (with its connected group); that tab then moves
    /// to `target`'s strip slot `index`.
    #[allow(clippy::too_many_arguments)]
    fn move_pane_to_strip(&mut self, key: String, tab: u64, whole: bool, carried: Vec<String>, target: WindowHandle<Desktop>, index: usize,
        win: &Window, cx: &mut Context<Self>) {
        if whole {
            self.move_tab_to_strip(tab, target, index, Some(&carried), cx);
            return;
        }
        let ticket = match self.connection.client.request_async(split_request(&key, tab, &carried)) {
            Ok(ticket) => ticket,
            Err(error) => return self.result(Err(error), cx),
        };
        self.requests.push((ticket, None));
        let (sender, receiver) = async_channel::bounded(1);
        self.pane_drop_replies.insert(ticket, sender);
        let generation = self.connection_generation;
        let workspace = self.workspace.clone();
        cx.spawn_in(win, async move |ui, cx| {
            let started = std::time::Instant::now();
            let mut acknowledged = None;
            while started.elapsed() < std::time::Duration::from_secs(10) {
                cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                let done = ui.update(cx, |ui, cx| {
                    if ui.connection_generation != generation || ui.workspace != workspace { return true; }
                    match poll_drop_ack(&mut acknowledged, &receiver) {
                        AckPoll::Closed => return true,
                        AckPoll::Pending => return false,
                        AckPoll::Acknowledged => {}
                    }
                    let moved = acknowledged.unwrap();
                    if !ui.state.layout.tabs.get(&moved).is_some_and(|layout| carries_only(layout, &carried)) {
                        return false;
                    }
                    ui.move_tab_to_strip(moved, target, index, Some(&carried), cx);
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
            let _ = ui.update(cx, |ui, _| ui.pane_drop_replies.remove(&ticket));
        }).detach();
    }

    /// TerminalApplication.move_workspace: `tab` leaves for `target`'s strip
    /// slot `index` and shows there; within one session its presentation
    /// changes, otherwise the server moves it, and a window left empty closes.
    fn move_tab_to_strip(&mut self, tab: u64, target: WindowHandle<Desktop>, index: usize, expected: Option<&[String]>, cx: &mut Context<Self>) {
        if let Some(keys) = expected
            && !self.state.layout.tabs.get(&tab).is_some_and(|layout| carries_only(layout, keys))
        {
            return;
        }
        let carried = self.carried_tab(tab);
        let origin = carried.as_ref().map(|s| s.origin.clone()).unwrap_or_else(|| self.workspace.clone());
        let from_shown_origin = origin == self.workspace;
        let destination = target.update(cx, |ui, w, cx| {
            if !self.shares_drag_server(ui) {
                return None;
            }
            w.activate_window();
            let before = ui.strip_before(index);
            if ui.workspace != origin {
                ui.expect_tab(tab, before);
                return Some((ui.workspace.clone(), ui.tab_strip.arrival, ui.connection_generation));
            }
            ui.claim_tab(tab, cx);
            let result = ui.place_tab_before(tab, before).and_then(|()| ui.select(Some(tab)));
            ui.result(result, cx);
            ui.reveal_tab = Some(tab);
            cx.notify();
            None
        });
        let Ok(Some((destination, arrival, target_generation))) = destination else { return };
        let clear_arrival = move |t: &mut Desktop| {
            if t.tab_strip.arrival == arrival {
                t.tab_strip.arrival = None;
            }
        };
        let request = guarded_move(strip_transfer_request(tab, &origin, &destination), tab, expected);
        let (ticket, released) = match self.submit_tab_transfer(from_shown_origin.then_some(tab), request) {
            Ok(started) => started,
            Err(error) => {
                let _ = target.update(cx, |t, _, _| clear_arrival(t));
                return self.result(Err(error), cx);
            }
        };
        if from_shown_origin {
            self.preview_transfer = None;
            self.transfer_close = Some(crate::TransferClose::Pending { origin: origin.clone(), ticket });
        }
        let mut arrived_panes = released.clone();
        if let Some(source) = &carried {
            for &id in source.components.iter().flatten() {
                if !arrived_panes.contains(&id) {
                    arrived_panes.push(id);
                }
            }
        }
        let generation = self.connection_generation;
        cx.spawn(async move |ui, cx| {
            let started = std::time::Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                let done = ui.update(cx, |ui, cx| {
                    if ui.connection_generation != generation { return Some(false); }
                    let Some(reply) = ui.connection.client.take_reply(ticket) else {
                        if started.elapsed() < std::time::Duration::from_secs(30) { return None; }
                        ui.connection.client.cancel_request(ticket);
                        let _ = ui.restore_transferred_panes(&released);
                        if from_shown_origin {
                            let _ = ui.settle_transfer_close(ticket, None, cx);
                        }
                        return Some(false);
                    };
                    let view = ui.settle_transfer_close(ticket, reply.as_ref().ok(), cx);
                    match reply {
                        // TerminalApplication.retire_empty_host.
                        Ok(value) => {
                            if value["source_empty"].as_bool() == Some(true) {
                                if retire_strip_origin(from_shown_origin, view.as_deref(), &origin) {
                                    ui.detach_window(cx);
                                } else {
                                    ui.session_tabs.remove(&origin);
                                }
                            }
                            Some(true)
                        }
                        Err(error) => {
                            let _ = ui.restore_transferred_panes(&released);
                            ui.result(Err(error), cx);
                            Some(false)
                        }
                    }
                });
                match done {
                    Ok(None) => continue,
                    Ok(Some(true)) => {
                        let _ = target.update(cx, |t, _, cx| {
                            if t.connection_generation == target_generation && t.workspace == destination {
                                let stuck = stuck_arrived_panes(&arrived_panes, &t.transferred_panes);
                                if !stuck.is_empty() {
                                    let r = t.restore_transferred_panes(&stuck);
                                    t.result(r, cx);
                                    cx.notify();
                                }
                            }
                        });
                        return;
                    }
                    _ => {
                        let _ = target.update(cx, |t, _, _| clear_arrival(t));
                        return;
                    }
                }
            }
        }).detach();
    }

    /// A tab dragged outside this window (anywhere, while it carries this
    /// moving window), or down onto its own canvas after spring-hovering a
    /// sibling tab: previews `SUBTAB` on another monitor-group window, joined
    /// layout (or "Join “X”") on a canvas, or the tab's slot in another
    /// window's strip. Returns whether a target or block took the drag (so
    /// `tab_preview` stays hidden).
    pub(crate) fn cross_window_tab_motion(
        &mut self,
        tab: u64,
        empty_slot: Option<(u64, usize)>,
        title: &str,
        position: Point<Pixels>,
        outside: bool,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let inside = !outside;
        // TerminalApplication.update_drag: in multi-monitor mode, dragging a
        // tab or empty slot onto another window of the same group enters SUBTAB.
        if !inside && let Some(member) = self.monitor.clone() {
            if let Some(target) = subtab_target_at(position, win, &member, cx) {
                let label = title.to_owned();
                let source = cx.weak_entity();
                let source_window = win.window_handle();
                let hint = target
                    .update(cx, |ui, w, _| Hint {
                        window: target.into(),
                        source,
                        source_window,
                        drag: HintDrag::Tab,
                        zone: Some((ui.canvas_bounds(w), label)),
                        layout: Vec::new(),
                        edges: Vec::new(),
                        clip: Bounds::default(),
                        scale: 1.,
                        strip: None,
                        live: None,
                    })
                    .ok();
                let taken = hint.is_some();
                set_hint(hint, cx);
                return taken;
            }
            // Empty subtab slots are BLOCKED outside their own bar when not over a group window.
            if empty_slot.is_some() {
                set_hint(None, cx);
                return true;
            }
        }
        if empty_slot.is_some() {
            set_hint(None, cx);
            return !in_tab_bar(win, self.tab_bar_height());
        }
        // Spring-hover merge over this window's canvas: when a tab drag paused over a
        // sibling tab in its own bar, moving onto that canvas previews
        // joining that sibling tab instead of detaching.
        let carried = self.carried_tab(tab);
        if inside && self.tab.is_some_and(|shown| shown != tab) && self.on_canvas(position, win) {
            let Some(source) = carried.as_ref() else {
                set_hint(None, cx);
                return false;
            };
            let clip = self.canvas_bounds(win);
            let plan = self.join_plan(&source.layout, source.area, position, source.grab, win);
            let (layout, edges, scale): (Vec<_>, Vec<_>, f32) = plan
                .as_ref()
                .zip(self.tab.and_then(|t| self.state.tabs.get(&t)))
                .map(|(plan, settings)| {
                    let (scale, ..) = self.sheet_projection(win, settings.area);
                    // As shown: a dock slide maps the laid-out plan.
                    let tiled = tab_join::lands_tiled(plan, settings.area);
                    let project = |rect| self.project_rect(self.shown_planned(rect, tiled), settings.area, win);
                    let shown = tab_join::outlines(plan, settings.area)
                        .into_iter()
                        .map(|(rect, incoming)| (project(rect), incoming))
                        .collect();
                    let edges = source.edges
                        .iter()
                        .filter_map(|(from, to)| {
                            if !plan.incoming.contains(from) || !plan.incoming.contains(to) {
                                return None;
                            }
                            let a = project(*plan.rectangles.get(from)?).center();
                            let b = project(*plan.rectangles.get(to)?).center();
                            Some((a, b))
                        })
                        .collect();
                    (shown, edges, scale)
                })
                .unwrap_or_default();
            let shown_title = self.tab.and_then(|t| self.titles.get(&t)).cloned().unwrap_or_default();
            let drag_source = cx.weak_entity();
            let own = win.window_handle();
            set_hint(
                Some(Hint {
                    window: own,
                    source: drag_source,
                    source_window: own,
                    drag: HintDrag::Tab,
                    zone: layout.is_empty().then(|| (clip, self.label("Join “%s”").replace("%s", &shown_title))),
                    layout,
                    edges,
                    clip,
                    scale,
                    strip: None,
                    live: None,
                }),
                cx,
            );
            return true;
        }
        let target = (!inside).then(|| target_at(position, win, self, self.monitor.is_none(), cx)).flatten();
        let over = target.as_ref().map(|t| (t.window, t.strip.then(|| strip_hover(t, win.window_handle(), cx)).flatten()));
        self.track_far_tab_spring(tab, over, win, cx);
        if let Some(target) = target.as_ref().filter(|t| t.strip) {
            let shown = self.state.tabs.contains_key(&tab).then(|| self.tab_caption(tab));
            let title = strip_caption(shown.as_deref(), title);
            let drag_source = cx.weak_entity();
            let hint = strip_target(drag_source, win.window_handle(), HintDrag::Tab, target, title, cx);
            let taken = hint.is_some();
            set_hint(hint, cx);
            return taken;
        }
        let drag_source = cx.weak_entity();
        let source_window = win.window_handle();
        let hint = target.zip(carried).and_then(|(target, source)| target.window.update(cx, |ui, w, _| {
            let clip = ui.canvas_bounds(w);
            let plan = ui.join_plan(&source.layout, source.area, target.local, source.grab, w);
            let (layout, edges, scale): (Vec<_>, Vec<_>, f32) = plan.as_ref().zip(ui.tab.and_then(|t| ui.state.tabs.get(&t)))
                .map(|(plan, settings)| {
                    let (scale, ..) = ui.sheet_projection(w, settings.area);
                    // As shown: a dock slide maps the laid-out plan.
                    let tiled = tab_join::lands_tiled(plan, settings.area);
                    let project = |rect| ui.project_rect(ui.shown_planned(rect, tiled), settings.area, w);
                    let shown = tab_join::outlines(plan, settings.area).into_iter()
                        .map(|(rect, incoming)| (project(rect), incoming)).collect();
                    let edges = source.edges
                        .iter()
                        .filter_map(|(from, to)| {
                            if !plan.incoming.contains(from) || !plan.incoming.contains(to) {
                                return None;
                            }
                            let a = project(*plan.rectangles.get(from)?).center();
                            let b = project(*plan.rectangles.get(to)?).center();
                            Some((a, b))
                        })
                        .collect();
                    (shown, edges, scale)
                })
                .unwrap_or_default();
            let title = ui.tab.and_then(|tab| ui.titles.get(&tab)).cloned().unwrap_or_default();
            Hint {
                window: target.window.into(),
                source: drag_source,
                source_window,
                drag: HintDrag::Tab,
                // WorkspaceView: the drop box shows only without a layout preview.
                zone: layout.is_empty().then(|| (clip, ui.label("Join “%s”").replace("%s", &title))),
                layout,
                edges,
                clip,
                scale,
                strip: None,
                live: None,
            }
        }).ok());
        let taken = hint.is_some();
        set_hint(hint, cx);
        taken
    }

    /// Releasing a dragged tab onto this window's own canvas while a sibling
    /// tab is shown (via spring-hover): merges the dragged tab's panes into
    /// the shown tab. Returns whether it merged.
    pub(crate) fn merge_tab_into_own_canvas(
        &mut self,
        tab: u64,
        position: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        set_hint(None, cx);
        if !self.tab.is_some_and(|shown| shown != tab) || !self.on_canvas(position, win) {
            return false;
        }
        let Some(source) = self.carried_tab(tab) else { return false };
        let plan = self.join_plan(&source.layout, source.area, position, source.grab, win);
        let arriving_components = if source.origin != self.workspace {
            source.components.clone()
        } else {
            Vec::new()
        };
        let result = self.receive_panes(source.layout.numbered_keys(), &source.origin, tab, position,
            [source.area[2], source.area[3]], plan.map(Rc::new), false, None, arriving_components, ReceiveStep::Initial, win, cx).map(|_| ());
        self.result(result, cx);
        true
    }

    /// Releasing a tab over another window assigns its subtab slot in a
    /// monitor group, merges its panes into that window's shown tab as
    /// previewed, or moves it into that window's strip. Returns whether it did
    /// (or was blocked, e.g. an empty subtab slot outside a monitor group).
    pub(crate) fn cross_window_tab_drop(
        &mut self,
        tab: u64,
        empty_slot: Option<(u64, usize)>,
        position: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(member) = self.monitor.clone() {
            let source_slot = member.slot;
            if let Some(target) = subtab_target_at(position, win, &member, cx) {
                set_hint(None, cx);
                let anchor = empty_slot.map_or(tab, |(anchor, _)| anchor);
                // The swap updates this window too, which fails while its own
                // mouse-up is still running.
                cx.defer(move |cx| {
                    let _ = target.update(cx, |ui, w, cx| {
                        w.activate_window();
                        ui.choose_subtab_slot(anchor, source_slot, cx);
                    });
                });
                return true;
            }
            if empty_slot.is_some() {
                set_hint(None, cx);
                return true;
            }
        }
        if empty_slot.is_some() {
            set_hint(None, cx);
            return true;
        }
        let target = target_at(position, win, self, self.monitor.is_none(), cx);
        let drag_source = cx.weak_entity();
        let slot = target
            .as_ref()
            .filter(|t| t.strip)
            .and_then(|t| strip_target(drag_source, win.window_handle(), HintDrag::Tab, t, String::new(), cx))
            .and_then(|h| h.strip);
        set_hint(None, cx);
        let Some(target) = target else { return false };
        if target.strip {
            let Some((index, _)) = slot else { return false };
            self.move_tab_to_strip(tab, target.window, index, None, cx);
            return true;
        }
        let Some(source) = self.carried_tab(tab) else { return false };
        let cross_session = target
            .window
            .update(cx, |ui, _, _| ui.workspace != source.origin)
            .unwrap_or(false);
        let selection = (self.tab, self.pane);
        let released = if cross_session && source.origin == self.workspace {
            match self.release_transferred_tab(tab) {
                Ok(ids) => ids,
                Err(error) => {
                    self.result(Err(error), cx);
                    return true;
                }
            }
        } else {
            Vec::new()
        };
        let arriving_components = if !released.is_empty() {
            self.released_components(&released)
        } else if cross_session {
            source.components.clone()
        } else {
            Vec::new()
        };
        let rollback = (!released.is_empty()).then(|| SourceRollback {
            source: cx.weak_entity(),
            components: arriving_components.clone(),
        });
        let result = target.window.update(cx, |ui, w, cx| {
            w.activate_window();
            let plan = ui.join_plan(&source.layout, source.area, target.local, source.grab, w);
            ui.receive_panes(source.layout.numbered_keys(), &source.origin, tab, target.local,
                [source.area[2], source.area[3]], plan.map(Rc::new), false, rollback, arriving_components, ReceiveStep::Initial, w, cx)
        });
        let restore = match &result {
            Ok(outcome) => initial_drop_rollback(outcome, &released),
            Err(_) => released,
        };
        let _ = self.undo_transfer_release(&restore, selection);
        if let Ok(Err(error)) = result {
            self.result(Err(error), cx);
        }
        true
    }

    /// The dragged tab's layout, its area and where its strip tab was grabbed.
    /// While this window still shows the origin session, refreshes from live
    /// topology so panes added mid-drag match the released tab set, while
    /// preserving `grab`.
    fn carried_tab(&self, tab: u64) -> Option<Rc<CarriedTab>> {
        match self.tab_strip.carried.as_ref().filter(|s| s.tab == tab) {
            Some(saved) if !prefer_live_carried_tab(&saved.origin, &self.workspace) => Some(saved.clone()),
            Some(saved) => self.snapshot_tab_with_grab(tab, saved.grab).or_else(|| Some(saved.clone())),
            None => self.snapshot_tab(tab),
        }
    }

    pub(crate) fn snapshot_tab(&self, tab: u64) -> Option<Rc<CarriedTab>> {
        self.snapshot_tab_with_grab(tab, self.tab_drag.grab)
    }

    fn snapshot_tab_with_grab(&self, tab: u64, grab: [f32; 2]) -> Option<Rc<CarriedTab>> {
        let layout = self.state.layout.tabs.get(&tab)?;
        let area = self.state.tabs.get(&tab)?.area;
        let edges = self.connection.client.graph().into_iter().flat_map(|g| &g.edges)
            .filter(|e| layout.window(&e.from).is_some() && layout.window(&e.to).is_some())
            .map(|e| (e.from.clone(), e.to.clone())).collect();
        let components = self.released_components(&self.tab_pane_ids(tab));
        Some(Rc::new(CarriedTab {
            tab, origin: self.workspace.clone(), layout: layout.clone(), area, grab, edges, components,
        }))
    }

    /// This window's shown tab with a carried tab's panes placed for a
    /// release at `at`.
    fn join_plan(&self, incoming: &TabLayout, incoming_area: [f32; 4], at: Point<Pixels>, grab: [f32; 2], win: &Window) -> Option<Proposal> {
        let tab = self.tab?;
        let point = self.laid_canvas_point(at, win)?;
        tab_join::plan(self.state.layout.tabs.get(&tab)?, tab, self.state.tabs.get(&tab)?.area, incoming, incoming_area, point, grab)
    }

    /// The canvas clear of the tab bar and docks, window-local.
    fn canvas_bounds(&self, win: &Window) -> Bounds<Pixels> {
        let view = win.viewport_size();
        let bar = self.tab_bar_height();
        let [left, right, top, bottom] = self.docks.insets(view.width.into(), f32::from(view.height) - bar);
        Bounds::new(point(px(left), px(bar + top)), size(view.width - px(left + right), view.height - px(bar + top + bottom)))
    }

    /// A canvas rectangle in window coordinates.
    fn project_rect(&self, rect: [f32; 4], area: [f32; 4], win: &Window) -> Bounds<Pixels> {
        let (scale, x, y) = self.sheet_projection(win, area);
        Bounds::new(point(px(x + (rect[0] - area[0]) * scale), px(self.tab_bar_height() + y + (rect[1] - area[1]) * scale)),
            size(px(rect[2] * scale), px(rect[3] * scale)))
    }

    /// Move `keys` from `origin`'s tab into this window's shown tab, around
    /// `at`, one revision-checked transfer after another. With a `plan`,
    /// each pane goes to its planned place and the plan's layout follows the
    /// last one.
    #[allow(clippy::too_many_arguments)]
    fn receive_panes(&mut self, mut keys: Vec<String>, origin: &str, origin_tab: u64, at: Point<Pixels>, size: [f32; 2],
        plan: Option<Rc<Proposal>>, restore_main: bool, source_rollback: Option<SourceRollback>,
        arriving_components: Vec<Vec<u64>>, step: ReceiveStep,
        win: &Window, cx: &mut Context<Self>) -> Result<ReceiveOutcome> {
        if self.tab.is_none() {
            // Empty Multi-Monitor subtab slot (MonitorSubtabs.move_group):
            // send `regroup` with `"subtab": slot + 1` so the server creates
            // the slot's tab in this family and places the connected group.
            let Some(slot) = self
                .empty_slot
                .map(|(_, s)| s)
                .or_else(|| self.monitor.as_ref().map(|m| m.slot))
            else {
                return Ok(ReceiveOutcome::NotTransferred);
            };
            if origin != self.workspace || keys.is_empty() {
                return Ok(ReceiveOutcome::NotTransferred);
            }
            let anchor = self.empty_slot.map(|(a, _)| a).unwrap_or(origin_tab);
            let (key, expected) = take_drop_anchor(&mut keys, step);
            let Some(area) = self.canvas_area() else { return Ok(ReceiveOutcome::NotTransferred) };
            let Some(point) = self.laid_canvas_point(at, win) else { return Ok(ReceiveOutcome::NotTransferred) };
            let rect = drop_rect(plan.as_deref(), &key, point, size);
            let placement = json!({
                "point": point,
                "area": area,
                "rectangles": {&key: rect},
                "restore_main": restore_main,
            });
            let request = json!({
                "type": "regroup",
                "pane": key,
                "tab": anchor,
                "subtab": slot + 1,
                "expected_revision": self.state.revision,
                "placement": placement,
            });
            let ticket = self.connection.client.request_async(guarded_move(request, origin_tab, expected.as_deref()))?;
            self.requests.push((ticket, None));
            if !keys.is_empty() || plan.is_some() {
                self.continue_pane_drop(ticket, DropTarget::Slot { family_member: anchor, slot }, key,
                    keys, origin.to_owned(), origin_tab, at, size, plan, restore_main, None, Vec::new(), win, cx);
            }
            return Ok(ReceiveOutcome::NotTransferred);
        }
        let Some(tab) = self.tab else { return Ok(ReceiveOutcome::NotTransferred) };
        let Some(point) = self.laid_canvas_point(at, win) else { return Ok(ReceiveOutcome::NotTransferred) };
        let cross_session = origin != self.workspace;
        // Skip panes already in `tab` for same-session drops and post-transfer
        // follow-ups (where a connected group arrived together). An initial
        // cross-session drop must never skip keys against potentially stale
        // destination topology; let the server validate `expected_revision`.
        if should_filter_present_keys(step, cross_session) {
            let layout = self.state.layout.tabs.get(&tab);
            let count = keys.len();
            keys.retain(|key| pane_missing_from_tab(layout, &self.transferred_panes, key));
            if step == ReceiveStep::Pane && !keys.is_empty() && keys.len() != count {
                return Ok(ReceiveOutcome::NotTransferred);
            }
        }
        if keys.is_empty() {
            if should_filter_present_keys(step, cross_session) {
                let finished = plan.as_ref().zip(self.state.layout.tabs.get(&tab))
                    .and_then(|(plan, current)| {
                        // This follow-up installs geometry after the server has
                        // transferred the panes and chosen focus for the slot.
                        let mut layout = plan.layout.clone();
                        layout.focused.clone_from(&current.focused);
                        tab_join::finished(&layout, current)
                    });
                if let Some(layout) = finished {
                    self.request(json!({"type":"workspace_edit","expected_revision":self.state.revision,
                        "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
                }
            }
            return Ok(if arrived(origin, &self.workspace, step) {
                ReceiveOutcome::Arrived
            } else {
                ReceiveOutcome::NotTransferred
            });
        }
        let (key, expected) = take_drop_anchor(&mut keys, step);
        let area = self.state.tabs[&tab].area;
        let rect = drop_rect(plan.as_deref(), &key, point, size);
        // The authority moves the anchor's connected component in this request.
        // Other components follow after their topology acknowledgement.
        let placement = json!({"point": point, "area": area, "rectangles": { &key: rect }, "restore_main": restore_main});
        let mut request = if !cross_session {
            if let Some(member) = &self.monitor
                && self.state.subtabs.as_ref().is_some_and(|s| s.address(tab).is_some())
            {
                json!({"type":"regroup","pane":key,"tab":tab,"subtab":member.slot + 1})
            } else {
                json!({"type":"regroup","pane":key,"tab":tab})
            }
        } else {
            json!({"type":"session_transfer","pane":key,"source":origin,"tab":origin_tab,
                "destination_tab":tab,"destination":self.workspace})
        };
        request["expected_revision"] = json!(self.state.revision);
        request["placement"] = placement;
        let source_rollback = cross_session
            .then_some(source_rollback)
            .flatten()
            .and_then(|rollback| rollback.for_step(step, &self.metadata, &self.transferred_panes));
        let ticket = self.connection.client.request_async(guarded_move(request, origin_tab, expected.as_deref()))?;
        if let Some(rollback) = source_rollback.as_ref() {
            self.transfer_sources.insert(ticket, (rollback.source.clone(), rollback.flat()));
        }
        if let Some(id) = pane_id::parse(&key) {
            self.regroup_focus = Some((ticket, tab, id));
        }
        self.requests.push((ticket, None));
        let unblock_arrived = cross_session && !self.transferred_panes.is_empty();
        if !keys.is_empty() || plan.is_some() || source_rollback.is_some() || unblock_arrived {
            self.continue_pane_drop(ticket, DropTarget::Tab(tab), key, keys, origin.to_owned(),
                origin_tab, at, size, plan, restore_main, source_rollback, arriving_components, win, cx);
        }
        Ok(if cross_session { ReceiveOutcome::InFlight } else { ReceiveOutcome::NotTransferred })
    }

    #[allow(clippy::too_many_arguments)]
    fn continue_pane_drop(&mut self, ticket: u64, target: DropTarget, key: String, keys: Vec<String>,
        origin: String, origin_tab: u64, at: Point<Pixels>, size: [f32; 2], plan: Option<Rc<Proposal>>,
        restore_main: bool, source_rollback: Option<SourceRollback>, arriving_components: Vec<Vec<u64>>,
        win: &Window, cx: &mut Context<Self>) {
        let revision = self.state.revision;
        let generation = self.connection_generation;
        let destination = self.workspace.clone();
        let (sender, receiver) = async_channel::bounded(1);
        self.pane_drop_replies.insert(ticket, sender);
        cx.spawn_in(win, async move |ui, cx| {
            let started = std::time::Instant::now();
            let mut acknowledged = None;
            let mut unblocked = false;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                let next = ui.update_in(cx, |ui, w, cx| {
                    let ack = poll_drop_ack(&mut acknowledged, &receiver);
                    if ui.connection_generation != generation {
                        // `discard_connection_requests` already restored unacknowledged `transfer_sources`.
                        let rollback = acknowledged.and_then(|_| {
                            source_rollback.as_ref().map(|rollback| {
                                let panes = continuation_rollback(&rollback.components, Some(&key));
                                let panes = if ui.workspace == destination {
                                    remaining_rollback(&panes, &ui.metadata, &ui.transferred_panes)
                                } else {
                                    panes
                                };
                                (rollback.source.clone(), panes)
                            })
                        });
                        return Some((Ok(ReceiveOutcome::InFlight), rollback));
                    }
                    match ack {
                        AckPoll::Acknowledged => {
                            if !unblocked && origin != destination && ui.workspace == destination {
                                unblocked = true;
                                let arrived = acknowledged_component(&arriving_components, &key);
                                let stuck = stuck_arrived_panes(&arrived, &ui.transferred_panes);
                                if !stuck.is_empty() {
                                    let r = ui.restore_transferred_panes(&stuck);
                                    ui.result(r, cx);
                                    cx.notify();
                                }
                            }
                            let has_unmoved = source_rollback
                                .as_ref()
                                .is_some_and(|r| !continuation_rollback(&r.components, Some(&key)).is_empty());
                            if finish_drop_on_ack(
                                keys.is_empty(),
                                plan.is_some(),
                                has_unmoved,
                                origin != destination,
                                !ui.transferred_panes.is_empty(),
                            ) {
                                return Some((Ok(ReceiveOutcome::Arrived), None));
                            }
                        }
                        AckPoll::Pending => {
                            if started.elapsed() > std::time::Duration::from_secs(10) {
                                ui.pane_drop_replies.remove(&ticket);
                                ui.transfer_sources.remove(&ticket);
                                ui.requests.retain(|(id, _)| *id != ticket);
                                ui.connection.client.cancel_request(ticket);
                                let rollback = source_rollback.as_ref().map(|r| (r.source.clone(), r.flat()));
                                return Some((Ok(ReceiveOutcome::NotTransferred), rollback));
                            }
                            return None;
                        }
                        // Reply failed or connection discarded: `transfer_sources` already restored source.
                        AckPoll::Closed => return Some((Ok(ReceiveOutcome::InFlight), None)),
                    }
                    if started.elapsed() > std::time::Duration::from_secs(10)
                        || ui.workspace != destination
                        || matches!(target, DropTarget::Tab(tab) if ui.tab != Some(tab))
                    {
                        ui.pane_drop_replies.remove(&ticket);
                        let rollback = source_rollback.as_ref().map(|rollback| {
                            let panes = continuation_rollback(&rollback.components, Some(&key));
                            let panes = if ui.workspace == destination {
                                remaining_rollback(&panes, &ui.metadata, &ui.transferred_panes)
                            } else {
                                panes
                            };
                            (rollback.source.clone(), panes)
                        });
                        return Some((Ok(ReceiveOutcome::NotTransferred), rollback));
                    }
                    (ui.state.revision != revision && acknowledged.is_some_and(|tab| target.received(&ui.state, ui.tab, tab, &key)))
                        .then(|| {
                            if origin != destination && !ui.transferred_panes.is_empty() {
                                let candidates = live_unblock_candidates(&key, &ui.transferred_panes);
                                let live_components = ui.released_components(&candidates);
                                let live_arrived = acknowledged_component(&live_components, &key);
                                let live_stuck = stuck_arrived_panes(&live_arrived, &ui.transferred_panes);
                                if !live_stuck.is_empty() {
                                    let r = ui.restore_transferred_panes(&live_stuck);
                                    ui.result(r, cx);
                                    cx.notify();
                                }
                            }
                            let next_rollback = (!keys.is_empty())
                                .then(|| {
                                    source_rollback
                                        .as_ref()
                                        .and_then(|r| r.remaining(&ui.metadata, &ui.transferred_panes))
                                })
                                .flatten();
                            let result = ui.receive_panes(keys.clone(), &origin, origin_tab, at, size, plan.clone(), restore_main, next_rollback, arriving_components.clone(), ReceiveStep::FollowUp, w, cx);
                            let rollback = source_rollback.as_ref().and_then(|r| {
                                let panes = continuation_step_rollback(
                                    &result,
                                    &r.components,
                                    &key,
                                    &ui.metadata,
                                    &ui.transferred_panes,
                                );
                                (!panes.is_empty()).then(|| (r.source.clone(), panes))
                            });
                            (result, rollback)
                        })
                });
                match next {
                    Ok(None) => continue,
                    Ok(Some((result, rollback))) => {
                        if let Some((source, panes)) = rollback
                            && !panes.is_empty()
                        {
                            let _ = source.update(cx, |ui, cx| {
                                let r = ui.restore_transferred_panes(&panes);
                                ui.result(r, cx);
                                cx.notify();
                            });
                        }
                        let _ = ui.update(cx, |ui, cx| ui.result(result.map(|_| ()), cx));
                        break;
                    }
                    Err(_) => {
                        let _ = poll_drop_ack(&mut acknowledged, &receiver);
                        if let Some(rollback) = &source_rollback {
                            let panes = continuation_rollback(
                                &rollback.components,
                                acknowledged.map(|_| key.as_str()),
                            );
                            if !panes.is_empty() {
                                let _ = rollback.source.update(cx, |ui, cx| {
                                    let r = ui.restore_transferred_panes(&panes);
                                    ui.result(r, cx);
                                    cx.notify();
                                });
                            }
                        }
                        break;
                    }
                }
            }
        }).detach();
    }
}

impl Desktop {
    /// A Shift-press on a title drags the pane off as its own window, even
    /// within this one.
    pub(crate) fn mark_detach(&mut self, shift: bool) {
        if let Some(drag) = &mut self.geometry {
            drag.detach = shift && matches!(drag.handle, Handle::Position(_));
        }
    }

    /// A pane released outside every window, or Shift-dragged, becomes a
    /// window of its own at the pointer (TerminalApplication.detach_pane):
    /// a pane alone in its tab takes the tab along; otherwise it first
    /// moves into a new tab. Returns whether it did.
    pub(super) fn detach_pane_drop(&mut self, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(drag) = &self.geometry else { return false };
        let Handle::Position(key) = &drag.handle else { return false };
        let outside = !Bounds::new(Point::default(), win.viewport_size()).contains(&position);
        // The same policy as the floating preview: what it showed is what lands.
        let shift_on_canvas = drag.detach && self.tab == Some(drag.tab) && (outside || self.on_canvas(position, win));
        if !drag.changed
            || !super::pane_window_target(outside, shift_on_canvas, self.touch.enabled, self.monitor.is_some())
            || drag.origin_session != self.workspace || self.tab != Some(drag.tab)
        {
            return false;
        }
        let (key, tab) = (key.clone(), drag.tab);
        let whole = self.carries_whole_tab(&key);
        let carried = drag.carried_keys.clone();
        // The regroup acknowledgement can arrive well after the mouse-up.
        let preview = self.take_preview(cx);
        self.cancel_geometry();
        if whole {
            if self.tab_pane_ids(tab).len() != carried.len()
                || !self.state.layout.tabs.get(&tab).is_some_and(|layout| carries_only(layout, &carried))
            {
                return true;
            }
            self.detach_tab_with_preview(tab, Some(position), preview, win, cx);
            return true;
        }
        let ticket = match self.connection.client.request_async(split_request(&key, tab, &carried)) {
            Ok(ticket) => ticket,
            Err(error) => {
                self.result(Err(error), cx);
                return true;
            }
        };
        self.requests.push((ticket, None));
        // The regroup reply names the new tab; a failed regroup closes the channel.
        let (sender, receiver) = async_channel::bounded(1);
        self.pane_drop_replies.insert(ticket, sender);
        if preview.is_some() {
            self.leaving_panes.clone_from(&carried);
        }
        let generation = self.connection_generation;
        cx.spawn_in(win, async move |ui, cx| {
            let started = std::time::Instant::now();
            let mut destination = None;
            while started.elapsed() < std::time::Duration::from_secs(10) {
                cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                let done = ui.update_in(cx, |ui, w, cx| {
                    if ui.connection_generation != generation { return true; }
                    let tab = match destination {
                        Some(tab) => tab,
                        None => match receiver.try_recv() {
                            Ok(tab) => *destination.insert(tab),
                            Err(async_channel::TryRecvError::Empty) => return false,
                            Err(async_channel::TryRecvError::Closed) => return true,
                        },
                    };
                    let visible = ui.visible_tabs();
                    let eligible = if ui.monitor.is_some() { ui.state.order.as_slice() } else { &visible };
                    if !detached_tab_ready(&ui.state, eligible, tab, &key)
                        || ui.tab_pane_ids(tab).len() != carried.len()
                        || !ui.state.layout.tabs.get(&tab).is_some_and(|layout| carries_only(layout, &carried))
                    {
                        return false;
                    }
                    ui.detach_tab_with_preview(tab, Some(position), preview.clone(), w, cx);
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
            let _ = ui.update(cx, |ui, cx| {
                ui.pane_drop_replies.remove(&ticket);
                ui.leaving_panes.clear();
                cx.notify();
            });
        }).detach();
        true
    }
}

/// The reply can arrive before the topology that shows the pane in its new
/// tab. `detach_tab` with one visible tab would move this window instead, so
/// wait until the new tab is shown here too.
fn detached_tab_ready(state: &Snapshot, visible: &[u64], tab: u64, key: &str) -> bool {
    visible.contains(&tab) && state.layout.tabs.get(&tab).is_some_and(|layout| layout.window(key).is_some())
}

/// Whether `receive_panes` may skip keys already present in the destination
/// tab: same-session drops and post-transfer follow-ups use fresh topology,
/// whereas an initial cross-session drop may hold stale topology from before a
/// pane left this session and must let the server check `expected_revision`.
fn should_filter_present_keys(step: ReceiveStep, cross_session: bool) -> bool {
    !cross_session || step == ReceiveStep::FollowUp
}

/// Components kept in `source_rollback` for a `receive_panes` step: an initial
/// cross-session drop preserves every released component regardless of
/// destination `metadata` (which may be stale before the server checks
/// `expected_revision`), while follow-up steps filter out panes that arrived
/// in the confirmed post-transfer topology.
fn step_rollback_components(
    step: ReceiveStep,
    components: &[Vec<u64>],
    metadata: &BTreeMap<u64, Value>,
    transferred: &std::collections::BTreeSet<u64>,
) -> Vec<Vec<u64>> {
    match step {
        ReceiveStep::Pane | ReceiveStep::Initial => components.to_vec(),
        ReceiveStep::FollowUp => remaining_components(components, metadata, transferred),
    }
}

/// Whether `continue_pane_drop` may exit immediately on server acknowledgement
/// without waiting for the post-transfer topology: only when no remaining keys,
/// layout plan, unmoved source components, or still-blocked destination
/// `transferred_panes` (which need post-topology `live_unblock_candidates` to
/// discover edges added mid-drag) remain.
fn finish_drop_on_ack(
    keys_empty: bool,
    has_plan: bool,
    has_unmoved: bool,
    cross_session: bool,
    has_transferred_panes: bool,
) -> bool {
    keys_empty && !has_plan && !has_unmoved && (!cross_session || !has_transferred_panes)
}

/// `receive_panes` once every carried pane is already in the tab on a
/// post-transfer follow-up. Across sessions the server moved them, usually all
/// with the anchor's connected component, so the drop succeeded. An initial
/// cross-session call never reports `Arrived` without having sent a transfer.
fn arrived(origin: &str, workspace: &str, step: ReceiveStep) -> bool {
    step == ReceiveStep::FollowUp && origin != workspace
}

/// Whether `carried_tab` should refresh from live topology instead of keeping
/// the drag-start snapshot: only while this window still shows the tab's origin
/// session (not during a Sessions hover preview of another session).
fn prefer_live_carried_tab(saved_origin: &str, workspace: &str) -> bool {
    saved_origin == workspace
}

/// Released source panes to restore immediately after `receive_panes` returns
/// from the initial cross-window drop call: only `InFlight` hands rollback
/// ownership to `transfer_sources` and `continue_pane_drop`. Any other outcome
/// sent no transfer, so every released pane must be restored without trusting
/// potentially stale destination metadata.
fn initial_drop_rollback(outcome: &Result<ReceiveOutcome>, released: &[u64]) -> Vec<u64> {
    match outcome {
        Ok(ReceiveOutcome::InFlight) => Vec::new(),
        Ok(ReceiveOutcome::Arrived | ReceiveOutcome::NotTransferred) | Err(_) => released.to_vec(),
    }
}

/// Released source panes to restore after a `continue_pane_drop` step calls
/// `receive_panes`: never rolls back while a follow-up transfer is `InFlight`,
/// and otherwise restores any unmoved component outside the acknowledged key's
/// component that did not arrive in destination live metadata.
fn continuation_step_rollback(
    outcome: &Result<ReceiveOutcome>,
    components: &[Vec<u64>],
    acknowledged_key: &str,
    metadata: &BTreeMap<u64, Value>,
    transferred: &std::collections::BTreeSet<u64>,
) -> Vec<u64> {
    if matches!(outcome, Ok(ReceiveOutcome::InFlight)) {
        return Vec::new();
    }
    let panes = continuation_rollback(components, Some(acknowledged_key));
    remaining_rollback(&panes, metadata, transferred)
}

/// Whether `key` still needs to be transferred into `layout`: either it is not
/// in `layout`, or this window previously released it in `transferred` and has
/// not yet applied the topology that removed it.
fn pane_missing_from_tab(
    layout: Option<&TabLayout>,
    transferred: &std::collections::BTreeSet<u64>,
    key: &str,
) -> bool {
    pane_id::parse(key).is_some_and(|id| transferred.contains(&id))
        || layout.is_none_or(|layout| layout.window(key).is_none())
}

/// Panes from `panes` that have not yet arrived in the destination's live
/// metadata (so only unmoved panes remain eligible for source rollback).
fn remaining_rollback(
    panes: &[u64],
    metadata: &BTreeMap<u64, Value>,
    transferred: &std::collections::BTreeSet<u64>,
) -> Vec<u64> {
    panes
        .iter()
        .copied()
        .filter(|id| !metadata.contains_key(id) || transferred.contains(id))
        .collect()
}

/// Updates `acknowledged` from `receiver` before handling a disconnect, close,
/// or timeout so a buffered `Ok(tab)` reply is never missed.
fn poll_drop_ack(acknowledged: &mut Option<u64>, receiver: &async_channel::Receiver<u64>) -> AckPoll {
    if acknowledged.is_some() {
        return AckPoll::Acknowledged;
    }
    match receiver.try_recv() {
        Ok(tab) => {
            *acknowledged = Some(tab);
            AckPoll::Acknowledged
        }
        Err(async_channel::TryRecvError::Empty) => AckPoll::Pending,
        Err(async_channel::TryRecvError::Closed) => AckPoll::Closed,
    }
}

/// Partitions `panes` into undirected connected components over `edges`,
/// preserving `panes` order within and across components.
fn pane_components(panes: &[u64], edges: &[(u64, u64)]) -> Vec<Vec<u64>> {
    let mut visited = std::collections::BTreeSet::new();
    let mut components = Vec::new();
    for &start in panes {
        if !visited.insert(start) {
            continue;
        }
        let mut stack = vec![start];
        let mut member = std::collections::BTreeSet::from([start]);
        while let Some(node) = stack.pop() {
            for &(a, b) in edges {
                let next = if a == node {
                    b
                } else if b == node {
                    a
                } else {
                    continue;
                };
                if visited.insert(next) {
                    member.insert(next);
                    stack.push(next);
                }
            }
        }
        components.push(panes.iter().copied().filter(|id| member.contains(id)).collect());
    }
    components
}

/// Filters each component to panes that have not yet arrived in the
/// destination's live metadata (or remain marked transferred-out).
fn remaining_components(
    components: &[Vec<u64>],
    metadata: &BTreeMap<u64, Value>,
    transferred: &std::collections::BTreeSet<u64>,
) -> Vec<Vec<u64>> {
    components
        .iter()
        .map(|component| remaining_rollback(component, metadata, transferred))
        .filter(|component| !component.is_empty())
        .collect()
}

/// Which released source panes a continuation rolls back when it ends early:
/// before acknowledgement, every released pane; after acknowledgement, every
/// component except the one containing the acknowledged anchor (moved
/// atomically by the server).
fn continuation_rollback(components: &[Vec<u64>], acknowledged_key: Option<&str>) -> Vec<u64> {
    let Some(key) = acknowledged_key else {
        return components.iter().flatten().copied().collect();
    };
    let anchor = pane_id::parse(key);
    components
        .iter()
        .filter(|component| anchor.is_none_or(|id| !component.contains(&id)))
        .flatten()
        .copied()
        .collect()
}

/// The `session_transfer` request for moving a tab to another window's strip,
/// naming `origin` explicitly so a Sessions preview does not target the wrong
/// session.
fn strip_transfer_request(tab: u64, origin: &str, destination: &str) -> Value {
    json!({"type":"session_transfer","tab":tab,"source":origin,"destination":destination})
}

/// Whether an emptied origin tab transfer should close this window: only if
/// the transfer started from the session shown here and this window did not
/// switch away to another session before the reply arrived.
fn retire_strip_origin(
    from_shown_origin: bool,
    workspace: Option<&str>,
    origin: &str,
) -> bool {
    from_shown_origin && !origin.is_empty() && workspace == Some(origin)
}

/// Panes moved atomically by the server when `key`'s transfer is acknowledged:
/// its full connected component if known, else `key` itself.
fn acknowledged_component(components: &[Vec<u64>], key: &str) -> Vec<u64> {
    let Some(anchor) = pane_id::parse(key) else {
        return Vec::new();
    };
    components
        .iter()
        .find(|component| component.contains(&anchor))
        .cloned()
        .unwrap_or_else(|| vec![anchor])
}

/// Single connected component for a pane drag's carried keys when the source
/// window is previewing another session and has no local `SourceRollback`.
fn carried_pane_components(keys: &[String]) -> Vec<Vec<u64>> {
    let ids: Vec<u64> = keys.iter().filter_map(|k| pane_id::parse(k)).collect();
    if ids.is_empty() { Vec::new() } else { vec![ids] }
}

/// Candidate pane IDs for live post-topology component lookup on arrival:
/// the acknowledged anchor plus any panes still blocked in `transferred`.
fn live_unblock_candidates(
    key: &str,
    transferred: &std::collections::BTreeSet<u64>,
) -> Vec<u64> {
    let mut ids: Vec<u64> = transferred.iter().copied().collect();
    if let Some(anchor) = pane_id::parse(key) && !ids.contains(&anchor) {
        ids.push(anchor);
    }
    ids
}

/// Panes that just arrived via a confirmed transfer but are still blocked
/// in the destination's `transferred_panes` (e.g. a fast round-trip whose
/// intermediate topology was coalesced).
fn stuck_arrived_panes(arrived: &[u64], transferred: &std::collections::BTreeSet<u64>) -> Vec<u64> {
    arrived.iter().copied().filter(|id| transferred.contains(id)).collect()
}

#[cfg(test)]
mod continuation_tests {
    use super::{
        AckPoll, DropTarget, HintDrag, ReceiveOutcome, ReceiveStep, Snapshot,
        acknowledged_component, arrived, carried_pane_components, continuation_rollback,
        continuation_step_rollback, detached_tab_ready, finish_drop_on_ack, hint_drag_active,
        hint_live, initial_drop_rollback, live_unblock_candidates, pane_components,
        pane_missing_from_tab, poll_drop_ack, prefer_live_carried_tab, remaining_components,
        remaining_rollback, retire_strip_origin, same_drag_watch, same_watch_target,
        should_filter_present_keys, step_rollback_components, strip_caption,
        strip_transfer_request, stuck_arrived_panes, guarded_move, split_request, take_drop_anchor,
    };
    use graffitty_workspace_core::{state::Subtabs, tiling};
    use serde_json::{Value, json};
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn monitor_empty_slot_previews_and_lands_with_the_workspace_tiling_default() {
        let target = DropTarget::shown(None, Some((7, 1))).unwrap();
        assert_ne!(Some(target), DropTarget::shown(None, Some((8, 1))));
        assert_ne!(Some(target), DropTarget::shown(Some(7), None));
        let held = [140., 200., 300., 250.];
        let point = [160., 205.];
        for enabled in [true, false] {
            let mut state = Snapshot::default();
            state.layout.default_enabled = enabled;
            let (id, layout) = target.preview(&state).unwrap();
            let plan = layout.preview_pane_drop(id, "t1", vec![tiling::Window::new("t1", held)],
                tiling::AREA, point, &BTreeMap::from([("t1".into(), held)]), false).unwrap();
            let rect = super::drop_rect(Some(&plan), "t1", point, [300., 250.]);
            assert_eq!(rect, plan.rectangles["t1"]);
            assert_eq!(rect, if enabled { layout.inner_area(tiling::AREA) } else { held });
        }
    }

    /// Over another window's strip after a Sessions preview,
    /// the slot keeps the dragged tab's caption instead of going blank.
    #[test]
    fn a_strip_slot_keeps_the_carried_caption_while_a_preview_hides_the_tab() {
        assert_eq!(strip_caption(None, "build"), "build", "the previewed session has no such tab");
        assert_eq!(strip_caption(Some(""), "build"), "build");
        assert_eq!(strip_caption(Some("vim"), "build"), "vim", "a shown tab keeps its live caption");
    }

    /// Swapping during the source window's mouse-up skips the source, so both
    /// monitor windows show one tab. GPUI's test windows are unavailable here,
    /// so this checks the order in the source.
    #[test]
    fn a_monitor_slot_swap_waits_for_the_source_window_update() {
        let source = include_str!("window_drop.rs");
        let (_, body) = source.split_once("fn cross_window_tab_drop(").unwrap();
        let (_, branch) = body.split_once("subtab_target_at(").unwrap();
        let (before_swap, _) = branch.split_once("ui.choose_subtab_slot(").unwrap();
        let defer = before_swap.find("cx.defer(").expect("the swap must be deferred");
        let update = before_swap.find("target.update(").unwrap();
        assert!(defer < update, "the target update must run inside the deferred callback");
    }

    #[test]
    fn a_group_that_arrived_with_its_anchor_stays_released_in_the_source() {
        let components = vec![vec![1, 2]];
        let arrived_meta = BTreeMap::from([(1, Value::Null), (2, Value::Null)]);
        let empty = BTreeSet::new();
        assert!(arrived("$1", "$2", ReceiveStep::FollowUp));
        assert!(!arrived("$1", "$2", ReceiveStep::Initial));
        assert!(!arrived("$2", "$2", ReceiveStep::FollowUp));
        // The continuation finds the rest of the connected group already here.
        assert!(continuation_step_rollback(&Ok(ReceiveOutcome::Arrived), &components, "t1", &arrived_meta, &empty).is_empty());
        // Follow-up transfer owns rollback while in flight.
        assert!(initial_drop_rollback(&Ok(ReceiveOutcome::InFlight), &[1, 2]).is_empty());
        assert!(continuation_step_rollback(&Ok(ReceiveOutcome::InFlight), &vec![vec![1], vec![2]], "t1", &BTreeMap::from([(1, Value::Null)]), &empty).is_empty());
        // Failures or non-transferred drops restore all released panes.
        assert_eq!(
            initial_drop_rollback(&Err(anyhow::anyhow!("Session is not in this workspace")), &[1, 2]),
            vec![1, 2],
        );
        assert_eq!(
            initial_drop_rollback(&Ok(ReceiveOutcome::NotTransferred), &[1, 2]),
            vec![1, 2],
        );
        assert_eq!(
            initial_drop_rollback(&Ok(ReceiveOutcome::Arrived), &[1, 2]),
            vec![1, 2],
        );
    }

    #[test]
    fn unmoved_components_roll_back_when_drop_finishes_without_sending_them() {
        let two_groups = vec![vec![1], vec![2]];
        let only_first = BTreeMap::from([(1, Value::Null)]);
        let both = BTreeMap::from([(1, Value::Null), (2, Value::Null)]);
        let empty = BTreeSet::new();

        // Tab drop refreshes live topology on the origin session, but keeps the snapshot during Sessions preview.
        assert!(prefer_live_carried_tab("$1", "$1"));
        assert!(!prefer_live_carried_tab("$1", "$2"));

        // When keys finish (e.g. empty after t1 ack or remaining keys already present),
        // an unmoved released component [2] is rolled back while acknowledged [1] stays released.
        assert_eq!(
            continuation_step_rollback(&Ok(ReceiveOutcome::Arrived), &two_groups, "t1", &only_first, &empty),
            vec![2],
        );
        assert_eq!(
            continuation_step_rollback(&Err(anyhow::anyhow!("failed")), &two_groups, "t1", &only_first, &empty),
            vec![2],
        );
        // If [2] actually arrived in destination metadata, it must not be rolled back.
        assert!(continuation_step_rollback(&Ok(ReceiveOutcome::Arrived), &two_groups, "t1", &both, &empty).is_empty());
    }

    #[test]
    fn initial_cross_session_drop_ignores_stale_destination_topology_and_preserves_rollback() {
        // Initial cross-session drops never skip keys against potentially stale destination layout.
        assert!(!should_filter_present_keys(ReceiveStep::Initial, true));
        assert!(should_filter_present_keys(ReceiveStep::FollowUp, true));
        assert!(should_filter_present_keys(ReceiveStep::Initial, false));
        assert!(should_filter_present_keys(ReceiveStep::FollowUp, false));
        assert!(!arrived("$1", "$2", ReceiveStep::Initial));
        assert!(arrived("$1", "$2", ReceiveStep::FollowUp));

        // Stale destination metadata containing pane 7 must not strip source_rollback on initial drop.
        let components = vec![vec![7], vec![8]];
        let stale_meta = BTreeMap::from([(7, Value::Null)]);
        let empty = BTreeSet::new();
        assert_eq!(
            step_rollback_components(ReceiveStep::Initial, &components, &stale_meta, &empty),
            vec![vec![7], vec![8]],
        );
        // Follow-up steps run after confirmed post-transfer topology and exclude genuinely arrived panes,
        // while keeping panes still marked transferred-out.
        assert_eq!(
            step_rollback_components(ReceiveStep::FollowUp, &components, &stale_meta, &empty),
            vec![vec![8]],
        );
        assert_eq!(
            step_rollback_components(ReceiveStep::FollowUp, &components, &stale_meta, &BTreeSet::from([7])),
            vec![vec![7], vec![8]],
        );
        // Initial drops only skip immediate rollback when a transfer is actually in flight.
        assert!(initial_drop_rollback(&Ok(ReceiveOutcome::InFlight), &[7, 8]).is_empty());
        assert_eq!(initial_drop_rollback(&Ok(ReceiveOutcome::NotTransferred), &[7, 8]), vec![7, 8]);
        assert_eq!(initial_drop_rollback(&Ok(ReceiveOutcome::Arrived), &[7, 8]), vec![7, 8]);
    }

    #[test]
    fn ack_early_exit_waits_for_topology_when_destination_still_has_transferred_panes() {
        // Cross-session ack with remaining destination `transferred_panes` must wait for
        // post-topology `live_unblock_candidates` (e.g. edges added mid-drag).
        assert!(!finish_drop_on_ack(true, false, false, true, true));
        // Once destination `transferred_panes` is empty, early exit is safe.
        assert!(finish_drop_on_ack(true, false, false, true, false));
        // Same-session drops do not need cross-session post-topology unblocking.
        assert!(finish_drop_on_ack(true, false, false, false, true));
        // Remaining keys, layout plans, or unmoved source components always wait.
        assert!(!finish_drop_on_ack(false, false, false, true, false));
        assert!(!finish_drop_on_ack(true, true, false, true, false));
        assert!(!finish_drop_on_ack(true, false, true, true, false));
    }

    #[test]
    fn overlapping_drop_stops_at_the_source_in_front_to_back_order() {
        let above = |stack: &[u8]| super::covered_by_sibling(stack, 2, |id| id == 1);
        assert!(above(&[3, 1, 2]));
        assert!(!above(&[3, 2, 1]));
        assert!(!above(&[3, 1]));
        assert!(!above(&[]));
    }

    #[test]
    fn detach_waits_for_the_acknowledged_tab_to_show_the_pane_here() {
        let mut state = Snapshot::default();
        state.layout.tabs.entry(7).or_default().windows.push(tiling::Window::new("t1", tiling::AREA));
        assert!(!detached_tab_ready(&state, &[3], 7, "t1"), "the new tab is not shown here yet");
        assert!(!detached_tab_ready(&state, &[3, 7], 7, "t2"), "the topology has not moved the pane yet");
        assert!(!detached_tab_ready(&state, &[3, 8], 8, "t1"), "an unknown tab");
        assert!(detached_tab_ready(&state, &[3, 7], 7, "t1"));
    }

    #[test]
    fn continuation_requires_acknowledged_tab_and_transferred_anchor() {
        let mut state = Snapshot::default();
        let layout = state.layout.tabs.entry(7).or_default();
        layout.windows.push(tiling::Window::new("t1", tiling::AREA));
        let target = DropTarget::Tab(7);
        assert!(!target.received(&state, Some(7), 8, "t1"));
        assert!(!target.received(&state, Some(8), 7, "t1"));
        assert!(!target.received(&state, Some(7), 7, "t2"));
        assert!(target.received(&state, Some(7), 7, "t1"));
    }

    #[test]
    fn empty_slot_continuation_checks_monitor_and_surviving_family_member() {
        let mut state = Snapshot::default();
        state.layout.tabs.entry(7).or_default().windows.push(tiling::Window::new("t1", tiling::AREA));
        state.subtabs = Some(Subtabs {
            families: vec![vec![Some(3), Some(7)], vec![Some(8)]],
            ..Subtabs::default()
        });
        let received = |member, slot| DropTarget::Slot { family_member: member, slot }
            .received(&state, Some(7), 7, "t1");
        assert!(received(3, 1));
        assert!(!received(8, 1));
        assert!(!received(3, 0));
        // Moving the last pane out of the original tab can retire that tab.
        assert!(received(9, 1));
    }

    #[test]
    fn round_trip_pane_marked_transferred_is_not_treated_as_already_present() {
        let mut layout = tiling::TabLayout::default();
        layout.windows.push(tiling::Window::new("t7", tiling::AREA));
        layout.windows.push(tiling::Window::new("t8", tiling::AREA));
        let transferred = BTreeSet::from([7]);
        // t7 is still in the stale layout, but was released out: must not be skipped.
        assert!(pane_missing_from_tab(Some(&layout), &transferred, "t7"));
        // t8 is genuinely live here; t9 is absent.
        assert!(!pane_missing_from_tab(Some(&layout), &transferred, "t8"));
        assert!(pane_missing_from_tab(Some(&layout), &transferred, "t9"));
        assert!(pane_missing_from_tab(None, &transferred, "t8"));
    }

    #[test]
    fn continuation_rollback_protects_acknowledged_components_and_restores_unacknowledged_on_close() {
        let single = vec![vec![7]];
        let connected = pane_components(&[1, 2, 3], &[(1, 2), (1, 3)]);
        assert_eq!(connected, vec![vec![1, 2, 3]]);
        let two_groups = pane_components(&[1, 2, 3, 4, 5], &[(1, 2), (1, 3), (4, 5)]);
        assert_eq!(two_groups, vec![vec![1, 2, 3], vec![4, 5]]);

        // Before server ack (e.g. target window closes in flight): restore everything.
        assert_eq!(continuation_rollback(&single, None), vec![7]);
        assert_eq!(continuation_rollback(&connected, None), vec![1, 2, 3]);
        assert_eq!(continuation_rollback(&two_groups, None), vec![1, 2, 3, 4, 5]);
        // After server ack: exclude the whole acknowledged connected component (including peers/owned chromiums).
        assert!(continuation_rollback(&single, Some("t7")).is_empty());
        assert!(continuation_rollback(&connected, Some("t1")).is_empty());
        assert_eq!(continuation_rollback(&two_groups, Some("t1")), vec![4, 5]);
        assert_eq!(continuation_rollback(&two_groups, Some("t2")), vec![4, 5]);
        assert_eq!(continuation_rollback(&two_groups, Some("t4")), vec![1, 2, 3]);

        // Once panes arrive in destination metadata (and are not transferred out), exclude them.
        let metadata = BTreeMap::from([(1, Value::Null), (4, Value::Null)]);
        let transferred = BTreeSet::from([4]);
        assert_eq!(remaining_rollback(&[1, 2, 4], &metadata, &transferred), vec![2, 4]);
        assert_eq!(
            remaining_components(&two_groups, &metadata, &transferred),
            vec![vec![2, 3], vec![4, 5]],
        );
    }

    #[test]
    fn poll_drop_ack_drains_buffered_reply_even_after_sender_drops() {
        let (sender, receiver) = async_channel::bounded(1);
        let mut ack = None;
        assert_eq!(poll_drop_ack(&mut ack, &receiver), AckPoll::Pending);
        assert_eq!(ack, None);

        // Server reply buffered then sender dropped (as on disconnect or target close).
        sender.try_send(7).unwrap();
        drop(sender);
        assert_eq!(poll_drop_ack(&mut ack, &receiver), AckPoll::Acknowledged);
        assert_eq!(ack, Some(7));
        // Subsequent polls remain acknowledged without re-reading the closed channel.
        assert_eq!(poll_drop_ack(&mut ack, &receiver), AckPoll::Acknowledged);

        // Sender dropped without reply (failed reply or cancelled before ack).
        let (sender, receiver) = async_channel::bounded(1);
        drop(sender);
        let mut failed_ack = None;
        assert_eq!(poll_drop_ack(&mut failed_ack, &receiver), AckPoll::Closed);
        assert_eq!(failed_ack, None);
    }

    #[test]
    fn pane_drop_guards_the_entire_component_across_split_and_window_transfer() {
        let carried = vec!["t7".to_owned(), "c1".to_owned(), "t9".to_owned()];
        assert_eq!(split_request("t9", 5, &carried), json!({
            "type":"regroup", "pane":"t9", "tab":null,
            "expected_move":{"tab":5, "panes":["t7","c1","t9"]}
        }));
        let transfer = strip_transfer_request(8, "$1", "$2");
        assert_eq!(guarded_move(transfer.clone(), 8, None), transfer);
        assert_eq!(guarded_move(transfer, 8, Some(&carried)), json!({
            "type":"session_transfer", "tab":8, "source":"$1", "destination":"$2",
            "expected_move":{"tab":8, "panes":["t7","c1","t9"]}
        }));
        let mut keys = carried.clone();
        let (anchor, group) = take_drop_anchor(&mut keys, ReceiveStep::Pane);
        assert_eq!(anchor, "t7");
        assert!(keys.is_empty(), "a companion must not be regrouped again");
        for request in [
            json!({"type":"regroup", "pane":anchor, "tab":20, "subtab":2}),
            json!({"type":"session_transfer", "pane":anchor, "tab":5, "destination_tab":20}),
        ] {
            let guarded = guarded_move(request.clone(), 5, group.as_deref());
            assert_eq!(guarded["expected_move"], json!({"tab":5, "panes":carried}));
            assert_eq!(guarded["tab"], request["tab"]);
        }
        let mut tab = carried;
        for step in [ReceiveStep::Initial, ReceiveStep::FollowUp] {
            let (_, expected) = take_drop_anchor(&mut tab, step);
            assert!(expected.is_none(), "ordinary tab merges allow other components");
        }
        assert_eq!(tab, ["t9"]);
    }

    #[test]
    fn strip_transfer_names_origin_guards_session_switch_and_unblocks_round_trip_panes() {
        assert_eq!(
            strip_transfer_request(5, "$1", "$2"),
            json!({"type":"session_transfer","tab":5,"source":"$1","destination":"$2"}),
        );
        // Only retire the window if it still shows the emptied origin (or cleared via its own transfer_close).
        // A switch or creation keeps the source window alive even after its origin closed.
        assert!(!retire_strip_origin(true, None, "$1"));
        assert!(retire_strip_origin(true, Some("$1"), "$1"));
        assert!(!retire_strip_origin(true, Some("$3"), "$1"));
        assert!(!retire_strip_origin(true, Some(""), "$1"));
        assert!(!retire_strip_origin(false, Some("$1"), "$1"));
        let close = crate::TransferClose::Closed { origin: "$1".into(), ticket: 12, fallback: None };
        let view = |ticket| super::super::transfer_reply_workspace(ticket, Some(""), None, Some(&close), true);
        assert!(retire_strip_origin(true, view(12), "$1"));
        assert!(!retire_strip_origin(true, view(11), "$1"));

        let transferred = BTreeSet::from([7, 9]);
        assert_eq!(stuck_arrived_panes(&[7, 8], &transferred), vec![7]);
        assert!(stuck_arrived_panes(&[8], &transferred).is_empty());
    }

    #[test]
    fn stale_cross_window_hint_expires_on_cancel_or_target_close() {
        let token = std::sync::Arc::new(());
        let (end_tx, end_rx) = async_channel::bounded::<()>(1);
        let pane_drag = HintDrag::Pane {
            token: std::sync::Arc::downgrade(&token),
            ended: end_rx.clone(),
        };
        let same_pane_drag = HintDrag::Pane {
            token: std::sync::Arc::downgrade(&token),
            ended: end_rx.clone(),
        };
        let other_token = std::sync::Arc::new(());
        let (_other_tx, other_rx) = async_channel::bounded::<()>(1);
        let other_pane_drag = HintDrag::Pane {
            token: std::sync::Arc::downgrade(&other_token),
            ended: other_rx,
        };
        // Watch deduplication reuses the watcher within one drag and target, and replaces it
        // when switching target windows or starting a new drag.
        assert!(same_drag_watch(&pane_drag, &same_pane_drag));
        assert!(!same_drag_watch(&pane_drag, &other_pane_drag));
        assert!(!same_drag_watch(&pane_drag, &HintDrag::Tab));
        assert!(same_drag_watch(&HintDrag::Tab, &HintDrag::Tab));
        assert!(same_watch_target(1u8, 2u8, &pane_drag, 1u8, 2u8, &same_pane_drag));
        assert!(!same_watch_target(1u8, 2u8, &pane_drag, 1u8, 3u8, &same_pane_drag));
        assert!(!same_watch_target(1u8, 2u8, &pane_drag, 4u8, 2u8, &same_pane_drag));
        assert_eq!(end_rx.try_recv(), Err(async_channel::TryRecvError::Empty));

        // Active pane drag never reads the tab-drag flag (borrow-safe for both windows).
        assert!(hint_drag_active(&pane_drag, false, || panic!("pane hint must not read tab state")));
        assert!(hint_drag_active(&pane_drag, true, || panic!("pane hint must not read tab state")));
        assert!(hint_live(true, true, true));
        // Closing the target window expires the hint (e.g. `is_carried_out` stops hiding panes).
        assert!(!hint_live(false, true, true));
        // Closing the source window expires the hint.
        assert!(!hint_live(true, false, true));

        // Cancelling the pane drag (disconnect/session switch/tab close drops `Drag::token` and `_end_tx`)
        // expires the hint and closes the wake channel immediately even while both windows remain open.
        drop(token);
        drop(end_tx);
        assert_eq!(end_rx.try_recv(), Err(async_channel::TryRecvError::Closed));
        assert!(!hint_drag_active(&pane_drag, false, || true));
        assert!(!hint_drag_active(&pane_drag, true, || true));
        assert!(!hint_live(true, true, false));

        // Tab drag skips re-entrant source reads on same-window callers, and checks
        // `dragging_tab` from target windows or deferred cleanup.
        assert!(hint_drag_active(&HintDrag::Tab, true, || panic!("same-window tab hint must not borrow source")));
        assert!(hint_drag_active(&HintDrag::Tab, false, || true));
        assert!(!hint_drag_active(&HintDrag::Tab, false, || false));
    }

    #[test]
    fn round_trip_acknowledged_component_unblocks_only_arrived_stuck_panes() {
        let components = vec![vec![7, 8], vec![9]];
        let transferred = BTreeSet::from([7, 8, 9]);
        // Server moves [7, 8] atomically on t7's ack; unblock both while keeping unmoved [9] blocked.
        let arrived = acknowledged_component(&components, "t7");
        assert_eq!(arrived, vec![7, 8]);
        assert_eq!(stuck_arrived_panes(&arrived, &transferred), vec![7, 8]);
        // Without rollback metadata (e.g. Sessions-preview drop), still unblock the acknowledged anchor.
        let fallback = acknowledged_component(&[], "t7");
        assert_eq!(fallback, vec![7]);
        assert_eq!(stuck_arrived_panes(&fallback, &transferred), vec![7]);
        assert!(acknowledged_component(&components, "invalid").is_empty());
    }

    #[test]
    fn round_trip_without_source_rollback_unblocks_connected_peers_and_avoids_duplicate_transfer() {
        // Sessions-preview pane drop (`source_rollback == None`) still passes the carried connected group.
        let carried = carried_pane_components(&["t7".into(), "t8".into(), "invalid".into()]);
        assert_eq!(carried, vec![vec![7, 8]]);
        assert!(carried_pane_components(&[]).is_empty());
        assert!(carried_pane_components(&["invalid".into()]).is_empty());

        let mut layout = tiling::TabLayout::default();
        layout.windows.push(tiling::Window::new("t7", tiling::AREA));
        layout.windows.push(tiling::Window::new("t8", tiling::AREA));
        let mut transferred = BTreeSet::from([7u64, 8, 9]);

        // On t7 ack, both t7 and its connected peer t8 are unblocked while unrelated t9 stays blocked.
        let arrived = acknowledged_component(&carried, "t7");
        let stuck = stuck_arrived_panes(&arrived, &transferred);
        assert_eq!(stuck, vec![7, 8]);
        for id in stuck {
            transferred.remove(&id);
        }
        assert_eq!(transferred, BTreeSet::from([9]));
        // Follow-up `receive_panes` skips already-arrived peer t8 instead of sending a duplicate transfer.
        assert!(!pane_missing_from_tab(Some(&layout), &transferred, "t8"));
        assert!(pane_missing_from_tab(Some(&layout), &transferred, "t9"));

        // Post-topology live component lookup also discovers peers connected by edges added mid-drag.
        let mut live_transferred = BTreeSet::from([8u64, 9]);
        let candidates = live_unblock_candidates("t7", &live_transferred);
        assert_eq!(candidates, vec![8, 9, 7]);
        let live_components = pane_components(&candidates, &[(7, 8)]);
        let live_arrived = acknowledged_component(&live_components, "t7");
        let live_stuck = stuck_arrived_panes(&live_arrived, &live_transferred);
        assert_eq!(live_stuck, vec![8]);
        for id in live_stuck {
            live_transferred.remove(&id);
        }
        assert_eq!(live_transferred, BTreeSet::from([9]));
    }
}
