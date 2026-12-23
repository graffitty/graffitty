//! Stream tile divider edits while dragging and commit pane drops on release.
use super::*;

pub(crate) mod tab_join;
pub(crate) mod window_drop;
use graffitty_scene_core::edge_pan::EdgePan;
use graffitty_scene_core::glam::Vec2;
use graffitty_scene_core::pane_physics::{self, Movable, PanePhysics, Placement, Rectangles};
use graffitty_scene_core::workspace_outline;
use graffitty_workspace_core::tiling::{Axis, Divider, Kind, Node, Proposal, Rect, TabLayout, clamp_window_position};
use crate::resize_bands::ResizeBands;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub enum Handle {
    Divider(Divider),
    Position(String),
    /// A floating pane's edges: -1 left/top, 1 right/bottom, 0 unmoved.
    Size(String, [i8; 2]),
}

/// How far a canvas point shown this frame is from where it is laid out
/// while a dock slide maps Main View (`Desktop::tile_slide`): among the
/// tiles through the slide's inverse, on a floating window by the area's
/// shift. Zero at rest. Drops, grips and drags add it to the pointer, so a
/// press mid-slide aims where the pointer shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct LaidOffset {
    tiled: [f32; 2],
    floating: [f32; 2],
}

impl LaidOffset {
    pub(crate) fn at(slide: Option<&graffitty_workspace_core::tile_slide::TileSlide>, shown: [f32; 2]) -> Self {
        let Some(slide) = slide else { return Self::default() };
        let from = |[x, y]: [f32; 2]| [x - shown[0], y - shown[1]];
        Self { tiled: from(slide.laid_point(shown)), floating: from(slide.laid_floating(shown)) }
    }

    /// The offset on a floating window, or among Main View's tiles.
    pub(crate) fn get(self, floating: bool) -> [f32; 2] {
        if floating { self.floating } else { self.tiled }
    }
}

/// `piece`, in sheet points of `area` projected by `(scale, ox, oy)`, as
/// `slide` shows Main View's tiles.
fn shown_sheet_rect(slide: &graffitty_workspace_core::tile_slide::TileSlide, piece: Rect, area: Rect,
    (scale, ox, oy): (f32, f32, f32)) -> Rect {
    if !(scale > 0.) {
        return piece;
    }
    let laid = [area[0] + (piece[0] - ox) / scale, area[1] + (piece[1] - oy) / scale, piece[2] / scale, piece[3] / scale];
    let [x, y, w, h] = slide.tile(laid);
    [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale]
}

/// A handle's laid-out move for the pointer's move `raw` on the sheet, the
/// slide's offsets `now` and `then` (at the press) under the pointer.
fn laid_move(raw: [f32; 2], now: LaidOffset, then: LaidOffset, floating: bool) -> [f32; 2] {
    let ([now_x, now_y], [then_x, then_y]) = (now.get(floating), then.get(floating));
    [raw[0] + now_x - then_x, raw[1] + now_y - then_y]
}

fn offset_by([x, y]: [f32; 2], [dx, dy]: [f32; 2]) -> [f32; 2] {
    [x + dx, y + dy]
}

#[derive(Clone, Copy, PartialEq)]
enum DragEnd {
    Tracking,
    Commit,
    Cancel,
    UndoSent,
}

pub(super) struct StripDrop {
    pub ticket: u64,
    pub destination: Option<u64>,
    pane: u64,
    before: Option<u64>,
    source: u64,
    /// Where the carried panes stood on screen, kept in the new tab.
    placed: BTreeMap<String, Rect>,
}

/// A pane released on another session's row (SessionPanelDrag.commit). It
/// moves once that session shows, so the window never returns to the origin.
pub(super) struct SessionDrop {
    pub destination: String,
    key: String,
    origin: String,
    origin_tab: u64,
    carried: Vec<String>,
    size: [f32; 2],
    frame: Option<Rc<Frame>>,
    meta: Value,
    /// SessionPanelDrag.commit gives the destination ten seconds to attach.
    requested: Instant,
}

/// A pane moved in from another session. Its last picture stands in until
/// its first scene in this session.
pub(super) struct Arriving {
    pub pane: u64,
    frame: Rc<Frame>,
    meta: Value,
    pub ticket: u64,
    /// The tab it lands in, and when it was released.
    tab: u64,
    released: Instant,
}

impl Arriving {
    /// The shown `tab` waits for the topology that brings the pane in, briefly.
    pub(super) fn landing(&self, tab: Option<u64>, layout: Option<&TabLayout>) -> bool {
        tab == Some(self.tab)
            && self.released.elapsed() < Duration::from_secs(2)
            && layout.is_some_and(|layout| layout.window(&pane_id::address(self.pane)).is_none())
    }

    pub(super) fn lands_in(&self, tab: Option<u64>) -> bool {
        tab == Some(self.tab)
    }
}

/// Where a released pane goes.
#[derive(Debug, PartialEq)]
pub(super) enum Release {
    /// Not over a session row: the canvas handles it.
    Canvas,
    /// Back over the source session: separate a partial tab locally.
    Origin,
    /// Into this session, switching to it first unless it already shows.
    Session { name: String, switch: bool },
}

pub(super) fn release_target(origin: &str, showing: &str, row: Option<&str>) -> Release {
    match row {
        None => Release::Canvas,
        Some(row) if row == origin => Release::Origin,
        Some(row) => Release::Session { name: row.to_owned(), switch: row != showing },
    }
}

/// The newest picture of a pane that may already have left the subscription:
/// a tab hover moves its frame into the tab previews.
pub(super) fn held_frame(
    frames: &BTreeMap<u64, Rc<Frame>>,
    previews: &BTreeMap<u64, Rc<Frame>>,
    held: Option<&Rc<Frame>>,
    id: u64,
) -> Option<Rc<Frame>> {
    frames.get(&id).or_else(|| previews.get(&id)).or(held).cloned()
}

/// A carried or arriving pane's picture.
pub(super) fn carried_frame<'a>(drag: Option<&'a Drag>, arriving: Option<&'a Arriving>, id: u64) -> Option<&'a Rc<Frame>> {
    drag.and_then(|drag| drag.frame.as_ref().filter(|_| drag.moving_pane() == Some(id))
            .or_else(|| drag.companions.get(&id)?.0.as_ref()))
        .or_else(|| arriving.filter(|a| a.pane == id).map(|a| &a.frame))
}

/// Pane metadata, falling back to what a carried or arriving pane brought along.
pub(super) fn pane_meta<'a>(
    metadata: &'a BTreeMap<u64, Value>,
    drag: Option<&'a Drag>,
    arriving: Option<&'a Arriving>,
    id: u64,
) -> &'a Value {
    static NONE: Value = Value::Null;
    metadata.get(&id)
        .or_else(|| drag.and_then(|drag| drag.meta.as_ref().filter(|_| drag.moving_pane() == Some(id))
            .or_else(|| drag.companions.get(&id)?.1.as_ref())))
        .or_else(|| arriving.filter(|a| a.pane == id).map(|a| &a.meta))
        .unwrap_or(&NONE)
}

fn guarded_move(mut request: Value, source: u64, carried: Option<&[String]>) -> Value {
    if let Some(panes) = carried {
        request["expected_move"] = json!({"tab":source, "panes":panes});
    }
    request
}

fn split_request(key: &str, source: u64, carried: &[String]) -> Value {
    guarded_move(json!({"type":"regroup","pane":key,"tab":null}), source, Some(carried))
}

/// The atomic pane transfer into the shown tab of the attached session.
fn transfer_request(key: &str, carried: &[String], origin: &str, origin_tab: u64, destination: &str, tab: u64,
    revision: u64, area: Rect, size: [f32; 2]) -> Value {
    let point = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5];
    let rect = [point[0] - size[0] * 0.5, point[1] - size[1] * 0.5, size[0], size[1]];
    json!({"type":"session_transfer","pane":key,"source":origin,"tab":origin_tab,
        "expected_move":{"tab":origin_tab, "panes":carried},
        "destination_tab":tab,"destination":destination,"expected_revision":revision,
        "placement":{"point":point,"area":area,"rectangles":{key:rect},"restore_main":false}})
}

pub struct Drag {
    handle: Handle,
    hover: Option<(u64, Instant)>,
    session_hover: Option<(String, Instant)>,
    origin_session: String,
    carried_keys: Vec<String>,
    carried_edges: Vec<(String, String, bool)>,
    destination_session: Option<String>,
    frame: Option<Rc<Frame>>,
    /// The carried pane's metadata: its metrics and insets leave with its session.
    meta: Option<Value>,
    /// The same for the connected panes carried along.
    companions: BTreeMap<u64, (Option<Rc<Frame>>, Option<Value>)>,
    crossing_divider: Option<Divider>,
    tab: u64,
    revision: u64,
    origin: Point<Pixels>,
    scale: f32,
    /// The canvas point under the press, as shown.
    sheet_origin: [f32; 2],
    /// [`LaidOffset`] at the press: nonzero when it came mid-slide.
    press_laid: LaidOffset,
    layout: TabLayout,
    area: Rect,
    physics: PanePhysics,
    clock: Instant,
    dirty: bool,
    changed: bool,
    divider_ticket: Option<u64>,
    queued_layout: Option<TabLayout>,
    end: DragEnd,
    acknowledged_tiles: Option<Node>,
    pub(super) target: Option<Rect>,
    /// Full `WorkspaceDropPreview` rectangles in workspace coordinates:
    /// existing tiles that rearrange (`#a5d9c5`) and incoming slots (`#80bdff`).
    pub(super) rearranged: Vec<Rect>,
    pub(super) incoming: Vec<Rect>,
    /// Whether `incoming` are Main View tiles (else floating windows), for
    /// how a dock slide shows them.
    incoming_tiled: bool,
    /// Whether the drag began on a pane outside Main View (stashed,
    /// graph_floating, or pointer outside `area`).
    pub(super) started_outside_main: bool,
    /// Last live PTY resize sent during a floating edge drag, and when.
    last_resize: Option<([f32; 2], Instant)>,
    /// The pointer's last window position, for the edge pan.
    pointer: Option<Point<Pixels>>,
    /// Dwell in the edge band, and the last frame's time.
    edge: EdgePan,
    edge_clock: Instant,
    /// Shift was held on the title: the pane leaves as a window wherever it drops.
    detach: bool,
    /// Lifetime token shared weakly with cross-window `Hint`s; dropped as soon
    /// as this drag ends or is cancelled (even via `cancel_geometry` without `cx`).
    token: std::sync::Arc<()>,
    /// Closed when `Drag` drops so cross-window `Hints` watchers wake and clear
    /// idle target windows immediately.
    end_rx: async_channel::Receiver<()>,
    _end_tx: async_channel::Sender<()>,
}

/// `terminal_bench` (dock_hit) reads the press behind a drag: the header's
/// pane, the press's window position, the canvas point it aims from and the
/// paint scale. Read only; no behaviour depends on it.
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
impl Drag {
    pub(crate) fn bench_press(&self) -> (Option<&str>, Point<Pixels>, [f32; 2], f32) {
        let key = match &self.handle {
            Handle::Position(key) => Some(key.as_str()),
            _ => None,
        };
        (key, self.origin, self.sheet_origin, self.scale)
    }
}


/// WorkspacePane._input: a header drag starts past 6 sheet px.
const MOVE_SLOP: f32 = 6.;

fn header_moved(origin: Point<Pixels>, pos: Point<Pixels>, scale: f32) -> bool {
    let delta = pos - origin;
    f32::from(delta.x).hypot(f32::from(delta.y)) / scale > MOVE_SLOP
}

fn pane_window_target(outside: bool, shift_on_canvas: bool, touch: bool, monitor: bool) -> bool {
    (outside || shift_on_canvas) && !touch && !monitor
}

/// WorkspaceView.reachable_rect's x: the header's grab handle (the header
/// minus its controls) keeps GRAB_EXTENT inside `[left, right]`.
fn reachable_x(x: f32, width: f32, left: f32, right: f32) -> f32 {
    pane_physics::reachable_x(x, width, pane_physics::DEFAULT_CONTROLS, left, right)
}

pub(super) fn rect_has_point(area: Rect, point: [f32; 2]) -> bool {
    point[0] >= area[0]
        && point[0] < area[0] + area[2]
        && point[1] >= area[1]
        && point[1] < area[1] + area[3]
}

/// Whether a drop at `point` previews Main View's tiles: tiling, inside its area.
fn previews_tiles(plan: &Proposal, area: Rect, point: [f32; 2]) -> bool {
    plan.layout.enabled && rect_has_point(area, point)
}

/// `WorkspaceDropPreview.present`: returns `(anchor_target, rearranged_tiles, incoming_rects)`.
fn drop_preview_from_plan(
    plan: &Proposal,
    area: Rect,
    point: [f32; 2],
    anchor: &str,
    show_incoming: bool,
) -> (Option<Rect>, Vec<Rect>, Vec<Rect>) {
    let tiled_in_main = previews_tiles(plan, area, point);
    let tile_keys = plan
        .layout
        .tiles
        .as_ref()
        .filter(|_| tiled_in_main)
        .map(Node::keys)
        .unwrap_or_default();
    let rearranged: Vec<Rect> = tile_keys
        .iter()
        .filter(|k| !plan.incoming.contains(*k))
        .filter_map(|k| plan.rectangles.get(k).copied())
        .collect();
    let incoming: Vec<Rect> = if show_incoming {
        plan.incoming
            .iter()
            .filter_map(|k| plan.rectangles.get(k).copied())
            .collect()
    } else if tiled_in_main {
        tile_keys
            .iter()
            .filter(|k| plan.incoming.contains(*k))
            .filter_map(|k| plan.rectangles.get(k).copied())
            .collect()
    } else {
        Vec::new()
    };
    let target = if show_incoming {
        plan.rectangles.get(anchor).copied()
    } else if tiled_in_main && tile_keys.iter().any(|k| k == anchor) {
        plan.rectangles.get(anchor).copied()
    } else {
        None
    };
    (target, rearranged, incoming)
}

/// One frame of the shared edge pan for a pointer in window pixels, with
/// `visible` as (left, top, right, bottom). `None` outside the band.
fn advance_edge_pan(edge: &mut EdgePan, pointer: Point<Pixels>, [left, top, right, bottom]: [f32; 4], dt: f32) -> Option<[f32; 2]> {
    let pointer = Vec2::new(pointer.x.into(), pointer.y.into());
    edge.advance(pointer, Vec2::new(left, top), Vec2::new(right, bottom), dt).map(|pixels| pixels.to_array())
}

// Only undo a divider whose two neighbouring subtrees and weights still match our edit.
fn restore_divider(before: &Node, applied: &Node, current: &mut Node, path: &[usize], divider: &Divider) {
    let (Kind::Split { axis: a, children: initial }, Kind::Split { axis: b, children: sent },
        Kind::Split { axis, children: live }) = (&before.kind, &applied.kind, &mut current.kind)
    else { return };
    if a != axis || b != axis { return }
    if let Some((&index, rest)) = path.split_first() {
        if let (Some(first), Some(last), Some(now)) = (initial.get(index), sent.get(index), live.get_mut(index)) {
            restore_divider(first, last, now, rest, divider);
        }
        return;
    }
    let pair = divider.index..divider.index + 2;
    let (Some(initial), Some(sent), Some(live)) =
        (initial.get(pair.clone()), sent.get(pair.clone()), live.get_mut(pair)) else { return };
    if *axis == divider.axis && initial.iter().zip(sent).zip(live.iter()).all(|((first, last), now)| {
        last.keys() == now.keys() && first.keys() == last.keys()
            && now.weight.unwrap_or(1.) == last.weight.unwrap_or(1.)
    }) {
        for (now, first) in live.iter_mut().zip(initial) {
            now.weight = first.weight;
        }
    }
}

const TICK: Duration = Duration::from_nanos(16_666_667);

/// Replay contact positions on the physics clock while the server commits the drop atomically.
pub(super) struct DropMotion {
    tab: u64,
    start: Instant,
    paths: Vec<(String, Vec<Rect>)>,
}

impl DropMotion {
    pub(super) fn matches(&self, tab: Option<u64>, layout: Option<&TabLayout>) -> bool {
        tab == Some(self.tab)
            && layout.is_some_and(|layout| {
                self.paths.iter().all(|(key, path)| {
                    layout
                        .window(key)
                        .is_some_and(|w| w.shown && Some(&w.rect) == path.last())
                })
            })
    }

    pub(super) fn advance(&self, rects: &mut BTreeMap<String, Rect>) -> bool {
        let tick = (self.start.elapsed().as_nanos() / TICK.as_nanos()) as usize;
        let mut running = false;
        for (key, path) in &self.paths {
            running |= tick + 1 < path.len();
            rects.insert(key.clone(), path[tick.min(path.len() - 1)]);
        }
        running
    }
}

impl Drag {
    /// The dragged tab's area and each pane's rectangle when the drag began.
    pub(crate) fn rects(&self) -> ([f32; 4], Vec<(String, [f32; 4])>) {
        (self.area, self.layout.clone().arrange(self.area).into_iter().collect())
    }

    /// The pane this drag carries out of `workspace`'s tab, and that tab:
    /// over the strip it would become a new tab there.
    pub(crate) fn tab_candidate(&self, workspace: &str) -> Option<(u64, u64)> {
        Some((self.moving_pane().filter(|_| self.origin_session == workspace)?, self.tab))
    }

    /// The tab this drag rests on and since when, before it opens (spring-loaded).
    pub(crate) fn spring_hover(&self) -> Option<(u64, Instant)> {
        self.hover
    }

    fn push_neighbours(
        &mut self,
        rects: &mut BTreeMap<String, Rect>,
        steps: usize,
        overview: bool,
        mut motion: Option<&mut DropMotion>,
    ) {
        let (Handle::Position(anchor) | Handle::Size(anchor, _)) = &self.handle else {
            return;
        };
        if !self.layout.physics || !self.changed {
            return;
        }
        let movable: Movable = self
            .layout
            .windows
            .iter()
            .filter(|w| w.shown && w.key != *anchor && (!self.layout.enabled || !w.in_main()))
            .map(|w| {
                (
                    w.key.clone(),
                    if w.stashed {
                        Placement::Stashed
                    } else {
                        Placement::Free
                    },
                )
            })
            .collect();
        if movable.is_empty() {
            return;
        }
        let to_rect = |[x, y, w, h]: Rect| pane_physics::Rect {
            position: [x, y].into(),
            size: [w, h].into(),
        };
        let area = to_rect(self.area);
        let mut world: Rectangles = rects
            .iter()
            .map(|(k, r)| (k.clone(), to_rect(*r)))
            .collect();
        if let Some(motion) = motion.as_mut() {
            motion.paths = movable
                .keys()
                .map(|k| (k.clone(), vec![rects[k]]))
                .collect();
        }
        for _ in 0..steps {
            world = self.physics.step(&world, &movable, area, 1. / 60., |_, r| {
                pane_physics::constrain_floating(r, area, overview, pane_physics::DEFAULT_CONTROLS)
            });
            if let Some(motion) = motion.as_mut() {
                for (key, path) in &mut motion.paths {
                    let r = world[key.as_str()];
                    path.push([r.position.x, r.position.y, r.size.x, r.size.y]);
                }
            }
            if self.physics.sleeping() {
                break;
            }
        }
        for w in &mut self.layout.windows {
            if movable.contains_key(&w.key) {
                let pos = world[&w.key].position.to_array();
                w.rect[..2].copy_from_slice(&pos);
                rects.get_mut(&w.key).unwrap()[..2].copy_from_slice(&pos);
            }
        }
    }

    pub(super) fn previewing_session(&self, session: &str) -> bool {
        self.destination_session.as_deref() == Some(session)
    }

    pub(super) fn carried_pane(&self, tab: Option<u64>) -> Option<u64> {
        self.moving_pane().filter(|_| tab != Some(self.tab))
    }

    /// Every pane carried into another tab, the held one last (on top).
    pub(super) fn carried_panes(&self, tab: Option<u64>) -> Vec<u64> {
        let Some(held) = self.carried_pane(tab) else { return Vec::new() };
        self.carried_keys.iter().filter_map(|key| pane_id::parse(key)).filter(|&id| id != held)
            .chain([held]).collect()
    }

    /// Pressing a header can change focus without starting a drag.
    pub(super) fn has_moved(&self) -> bool {
        self.changed
    }

    pub(super) fn moving_pane(&self) -> Option<u64> {
        match &self.handle {
            Handle::Position(key) if self.changed => pane_id::parse(key),
            _ => None,
        }
    }

    /// Whether the handle moves or sizes a floating window, not Main View's
    /// tiles (as `Desktop::displayed_pose` shows it).
    fn moves_floating(&self) -> bool {
        match &self.handle {
            Handle::Position(key) | Handle::Size(key, _) => {
                !(self.layout.enabled && self.layout.window(key).is_some_and(|w| w.in_main()))
            }
            Handle::Divider(_) => false,
        }
    }

    /// The press as laid out, on a floating window or among the tiles.
    fn laid_origin(&self, floating: bool) -> [f32; 2] {
        offset_by(self.sheet_origin, self.press_laid.get(floating))
    }

    /// The handle's move in layout coordinates: the pointer's move on the
    /// sheet, `raw`, plus how the slide's offset changed since the press,
    /// with `now` the [`LaidOffset`] under the pointer.
    fn laid_delta(&self, raw: [f32; 2], now: LaidOffset) -> [f32; 2] {
        laid_move(raw, now, self.press_laid, self.moves_floating())
    }
}

impl Desktop {
    /// This frame's tile map for the live tab (`tile_slide`), if any. A pan,
    /// zoom or pane move that took the slide over (`take_over_dock_slide`)
    /// shows the tiles as laid out from the next frame on, so none then.
    fn live_tile_slide(&self) -> Option<&graffitty_workspace_core::tile_slide::TileSlide> {
        if !self.docks.slide.as_ref().is_some_and(|slide| slide.moves_workspace() && !slide.holding()) {
            return None;
        }
        self.tile_slide(self.tab.and_then(|tab| self.tab_area(tab))?)
    }

    /// [`LaidOffset`] at `shown`, a canvas point of the live tab this frame.
    pub(crate) fn laid_offset(&self, shown: [f32; 2]) -> LaidOffset {
        LaidOffset::at(self.live_tile_slide(), shown)
    }

    /// The laid-out point among Main View's tiles shown at `shown` (graph
    /// bends map with the tiles); itself at rest.
    pub(crate) fn laid_tile_point(&self, shown: [f32; 2]) -> [f32; 2] {
        self.live_tile_slide().map_or(shown, |slide| slide.laid_point(shown))
    }

    /// A live pane's laid-out rect as a dock slide shows it, for hit tests
    /// against a pointer's `canvas_point`.
    pub(crate) fn shown_pane_rect(&self, key: &str) -> Option<Rect> {
        let rect = *self.pane_rects.get(key)?;
        let tiled = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab))
            .is_some_and(|layout| layout.enabled && layout.window(key).is_some_and(|w| w.in_main()));
        Some(self.shown_planned(rect, tiled))
    }

    /// A divider grip's piece (sheet points from `carve`, laid out) where
    /// this frame shows it: a dock slide maps the gaps with the tiles.
    /// `projection` is the frame's `sheet_projection` of `area`.
    pub(crate) fn shown_grip(&self, piece: Rect, area: Rect, projection: (f32, f32, f32)) -> Rect {
        let Some(slide) = self.tile_slide(area) else { return piece };
        shown_sheet_rect(slide, piece, area, projection)
    }

    /// A laid-out rect of the live tab (a drop preview, an outline) as this
    /// frame shows it: a tile through a dock slide's tile map, a floating
    /// window by its shift.
    pub(crate) fn shown_planned(&self, rect: Rect, tiled: bool) -> Rect {
        match self.live_tile_slide() {
            Some(slide) if tiled => slide.tile(rect),
            Some(slide) => slide.floating(rect),
            None => rect,
        }
    }

    /// `canvas_point` laid out among Main View's tiles: where a drop under
    /// `position` lands while a dock slide maps them. Beyond the area, and
    /// without tiling, a floating window lands there too.
    pub(crate) fn laid_canvas_point(&self, position: Point<Pixels>, win: &Window) -> Option<[f32; 2]> {
        let shown = self.canvas_point(position, win)?;
        Some(offset_by(shown, self.laid_offset(shown).get(false)))
    }
}

impl Desktop {
    /// Keep the moving pane's newest picture and metadata on the drag. Call
    /// before a tab or session switch unsubscribes it.
    pub(super) fn hold_carried_pane(&mut self) {
        let Some(drag) = self.geometry.as_mut() else { return };
        let Some(id) = drag.moving_pane() else { return };
        drag.frame = held_frame(&self.frames, &self.tab_previews, drag.frame.as_ref(), id);
        if let Some(meta) = self.metadata.get(&id) {
            drag.meta = Some(meta.clone());
        }
        for other in drag.carried_keys.iter().filter_map(|key| pane_id::parse(key)).filter(|&other| other != id) {
            let (frame, meta) = drag.companions.entry(other).or_default();
            *frame = held_frame(&self.frames, &self.tab_previews, frame.as_ref(), other);
            if let Some(newest) = self.metadata.get(&other) {
                *meta = Some(newest.clone());
            }
        }
    }

    /// Full drop preview rectangles in workspace coordinates:
    /// `(rearranged_existing_tiles, incoming_rects)`.
    #[allow(dead_code)]
    pub(crate) fn pane_drop_preview_rects(&self) -> (Vec<Rect>, Vec<Rect>) {
        let Some(drag) = self.geometry.as_ref() else {
            return (Vec::new(), Vec::new());
        };
        // As shown this frame: a dock slide maps the laid-out previews.
        let rearranged = drag.rearranged.iter().map(|&rect| self.shown_planned(rect, true)).collect();
        let incoming = drag.incoming.iter().map(|&rect| self.shown_planned(rect, drag.incoming_tiled)).collect();
        (rearranged, incoming)
    }

    /// The Sessions panel drop target under `position` (in `win`'s coordinates),
    /// searching docked, inline-floating, native floating, and other-window
    /// Sessions panels in front-to-back window order (`SessionPanelDrag.hit`).
    pub(crate) fn sessions_drop_at(
        &self,
        position: Point<Pixels>,
        ignore_own: bool,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> Option<mod_panel::SessionDropTarget> {
        let groups: Vec<String> = self
            .session_list_rows(cx)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g["id"].as_str().map(str::to_owned))
            .collect();
        let source_server = self.session_group().to_owned();
        let units = 1. / win.logical_units_per_point();
        let desktop = placement::desktop_window_bounds(win, cx).origin + position * units;
        let own = win.window_handle();
        let stack = cx.window_stack().unwrap_or_else(|| cx.windows());
        let visible_hit = |ui: &Desktop, local| {
            ui.docks
                .sessions_visible_in_window()
                .then(|| ui.mod_panels.borrow().session_drop_at(local, &source_server, &groups))
                .flatten()
        };
        let mut saw_own = false;
        for handle in stack {
            if tab_bar::live_tear::excluded(handle, cx) { continue; }
            if handle == own {
                saw_own = true;
                if ignore_own {
                    continue;
                }
                if Bounds::new(Point::default(), win.viewport_size()).contains(&position) {
                    return visible_hit(self, position);
                }
                continue;
            }
            if let Some(floating) = handle.downcast::<dock::FloatingPanel>() {
                let hit = floating
                    .update(cx, |p, w, cx| {
                        let bounds = placement::desktop_window_bounds(w, cx);
                        if !bounds.contains(&desktop) {
                            return None;
                        }
                        let local = (desktop - bounds.origin) * w.logical_units_per_point();
                        Some((local, p.sessions_owner()))
                    })
                    .ok()
                    .flatten();
                if let Some((local, owner)) = hit {
                    let Some((parent, owner)) = owner else { return None };
                    if parent == own || owner.entity_id() == cx.entity_id() {
                        return self.mod_panels.borrow().session_drop_at(local, &source_server, &groups);
                    }
                    return owner
                        .upgrade()
                        .and_then(|entity| entity.read(cx).mod_panels.borrow().session_drop_at(local, &source_server, &groups));
                }
                continue;
            }
            if handle == self.host_window {
                let hit = cx.update_window(handle, |_, w, cx| {
                    let bounds = placement::desktop_window_bounds(w, cx);
                    bounds.contains(&desktop).then(|| visible_hit(self, (desktop - bounds.origin) * w.logical_units_per_point()))
                }).ok().flatten();
                if let Some(target) = hit { return target; }
                continue;
            }
            if let Some(window) = handle.downcast::<Desktop>() {
                let hit = window
                    .update(cx, |ui, w, cx| {
                        let bounds = placement::desktop_window_bounds(w, cx);
                        if !bounds.contains(&desktop) {
                            return None;
                        }
                        let local = (desktop - bounds.origin) * w.logical_units_per_point();
                        Some(
                            ui.docks
                                .sessions_visible_in_window()
                                .then(|| ui.mod_panels.borrow().session_drop_at(local, &source_server, &groups))
                                .flatten(),
                        )
                    })
                    .ok()
                    .flatten();
                if let Some(result) = hit {
                    return result;
                }
            }
        }
        if !saw_own && !ignore_own && Bounds::new(Point::default(), win.viewport_size()).contains(&position) {
            return visible_hit(self, position);
        }
        None
    }

    /// Hovering a dragged pane over a Sessions panel (`SessionPanelDrag.update`).
    /// Returns whether the pointer is inside a Sessions panel.
    fn update_pane_sessions_drop(&mut self, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.geometry.as_ref().and_then(|d| d.moving_pane()).is_none() {
            return false;
        }
        let Some(target) = self.sessions_drop_at(position, false, win, cx) else {
            mod_panel::set_sessions_drop_hint(None, cx);
            if let Some(drag) = self.geometry.as_mut() {
                drag.session_hover = None;
            }
            return false;
        };
        window_drop::clear(cx);
        tab_preview::hide(cx);
        let valid = !target.server.is_empty() && target.server == self.session_group();
        if !valid {
            mod_panel::set_sessions_drop_hint(None, cx);
            if let Some(drag) = self.geometry.as_mut() {
                drag.session_hover = None;
            }
            return true;
        }
        mod_panel::set_sessions_drop_hint(Some(target.clone()), cx);
        let row = (!target.session.is_empty() && target.session != self.workspace).then_some(target.session);
        let Some(drag) = self.geometry.as_mut() else { return true };
        if row.as_ref() != drag.session_hover.as_ref().map(|(id, _)| id) {
            drag.session_hover = row.map(|id| (id, Instant::now()));
            if let Some(hover) = drag.session_hover.clone() {
                cx.spawn_in(win, async move |view, cx| {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let _ = view.update_in(cx, |ui, win, cx| {
                        let Some(drag) = ui.geometry.as_mut() else { return };
                        if drag.session_hover.as_ref() != Some(&hover) { return }
                        drag.destination_session = Some(hover.0.clone());
                        drag.target = None;
                        drag.rearranged.clear();
                        drag.incoming.clear();
                        ui.hold_carried_pane();
                        let result = ui.drag_switch_to(hover.0);
                        ui.result(result, cx);
                        Desktop::request_redraw(win);
                        cx.notify();
                    });
                }).detach();
            }
        }
        true
    }

    /// Releasing a dragged pane over a Sessions panel (`SessionPanelDrag.finish`).
    fn finish_pane_sessions_drop(&mut self, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) -> bool {
        mod_panel::set_sessions_drop_hint(None, cx);
        if self.geometry.as_ref().and_then(|d| d.moving_pane()).is_none() {
            return false;
        }
        let Some(target) = self.sessions_drop_at(position, false, win, cx) else {
            return false;
        };
        let valid = !target.server.is_empty() && target.server == self.session_group();
        if !valid {
            let result = self.escape_geometry();
            self.result(result, cx);
            return true;
        }
        if !target.session.is_empty() {
            let origin = self.geometry.as_ref().unwrap().origin_session.clone();
            match release_target(&origin, &self.workspace, Some(&target.session)) {
                Release::Canvas => return false,
                Release::Origin => self.drop_pane_as_tab(false, win, cx),
                Release::Session { name, switch } => {
                    let result = self.drop_on_session(name, switch);
                    self.result(result, cx);
                }
            }
            return true;
        }
        self.drop_pane_as_tab(true, win, cx);
        true
    }

    /// Separate the carried pane in its source session. A drop on empty panel
    /// space also transfers the resulting tab to a fresh session.
    fn drop_pane_as_tab(&mut self, new_session: bool, win: &Window, cx: &mut Context<Self>) {
        let Some(drag) = self.geometry.as_ref() else { return };
        let Handle::Position(key) = &drag.handle else { return };
        let key = key.clone();
        let origin = drag.origin_session.clone();
        let origin_tab = drag.tab;
        let carried = self.transfer_keys(&key);
        let whole = drag.layout.windows.len() <= carried.len();
        self.cancel_geometry();
        let generation = self.connection_generation;
        let source = self.connection.descriptor.clone();
        cx.spawn_in(win, async move |ui, cx| {
            let deadline = Instant::now() + Duration::from_secs(10);
            // A Sessions preview may show another session, or its switch may
            // still be in flight: the server moves panes from the session it
            // attached last, so the regroup and transfer wait for the origin.
            let need_wait = ui
                .update(cx, |ui, cx| {
                    if ui.connection_generation != generation || ui.connection.descriptor != source || ui.messages.server_lost() {
                        return false;
                    }
                    let pending = ui.drag_switches.last().map(|(_, ws)| ws.as_str());
                    if origin_switch_needed(&ui.workspace, pending, &origin) {
                        let r = ui.drag_switch_to(origin.clone());
                        ui.result(r, cx);
                    }
                    !origin_settled(&ui.workspace, &origin, ui.workspace_topology_ready, !ui.drag_switches.is_empty())
                })
                .unwrap_or(false);
            if need_wait {
                while Instant::now() < deadline {
                    cx.background_executor().timer(Duration::from_millis(25)).await;
                    let ready = ui
                        .update(cx, |ui, _| {
                            origin_settled(&ui.workspace, &origin, ui.workspace_topology_ready, !ui.drag_switches.is_empty())
                        })
                        .unwrap_or(true);
                    if ready {
                        break;
                    }
                }
            }
            let transfer_tab = if whole {
                origin_tab
            } else {
                let ticket = ui
                    .update(cx, |ui, cx| {
                        if !ui.pane_drop_origin_ready(&source, &origin, generation)
                            || !ui.state.layout.tabs.get(&origin_tab).is_some_and(|layout| layout.window(&key).is_some())
                        {
                            return None;
                        }
                        match ui.connection.client.request_async(split_request(&key, origin_tab, &carried)) {
                            Ok(t) => {
                                if !new_session { ui.requests.push((t, None)); }
                                Some(t)
                            }
                            Err(e) => {
                                ui.result(Err(e), cx);
                                None
                            }
                        }
                    })
                    .ok()
                    .flatten();
                let Some(ticket) = ticket else { return };
                if !new_session { return; }
                // A concurrent move may put the pane on an unrelated tab.
                // Wait for both our own reply and its matching topology.
                let mut acknowledged = None;
                let mut found = None;
                while Instant::now() < deadline {
                    cx.background_executor().timer(Duration::from_millis(25)).await;
                    let waiting = ui.update(cx, |ui, cx| {
                        if !ui.tab_drop_connected(&source, generation) { return false; }
                        if acknowledged.is_none() {
                            let Some(reply) = ui.connection.client.take_reply(ticket) else { return true };
                            match reply {
                                Ok(value) => {
                                    acknowledged = split_destination(&value, &key, origin_tab);
                                    if acknowledged.is_none() { return false; }
                                }
                                Err(e) => {
                                    ui.result(Err(e), cx);
                                    return false;
                                }
                            }
                        }
                        found = acknowledged.filter(|tab| ui.state.layout.tabs.get(tab)
                            .is_some_and(|layout| carries_only(layout, &carried)));
                        found.is_none()
                    });
                    if !matches!(waiting, Ok(true)) { break; }
                }
                if acknowledged.is_none() {
                    let _ = ui.update(cx, |ui, _| {
                        if ui.connection_generation == generation { ui.connection.client.cancel_request(ticket); }
                    });
                }
                let Some(moved) = found else { return };
                moved
            };
            if !new_session { return; }
            let started = ui
                .update(cx, |ui, cx| {
                    if !ui.pane_drop_origin_ready(&source, &origin, generation)
                        || ui.transfer_workspace() != Some(origin.as_str())
                        || !ui.state.layout.tabs.get(&transfer_tab).is_some_and(|layout| carries_only(layout, &carried))
                    {
                        return None;
                    }
                    let released = ui.tab_pane_ids(transfer_tab);
                    if released.len() != carried.len() { return None; }
                    let selection = (ui.tab, ui.pane);
                    if let Err(error) = ui.release_transferred_tab(transfer_tab) {
                        ui.undo_failed_split(&origin, origin_tab, transfer_tab, &key, &released, cx);
                        ui.result(Err(error), cx);
                        return None;
                    }
                    match ui.connection.client.request_async(json!({
                        "type":"session_transfer", "source":origin, "tab":transfer_tab,
                        "expected_move":{"tab":transfer_tab, "panes":carried}
                    })) {
                        Ok(t) => {
                            ui.preview_transfer = None;
                            ui.transfer_close = Some(TransferClose::Pending { origin: origin.clone(), ticket: t });
                            Some((t, released))
                        }
                        Err(e) => {
                            let restored = ui.undo_transfer_release(&released, selection);
                            ui.result(restored, cx);
                            ui.undo_failed_split(&origin, origin_tab, transfer_tab, &key, &released, cx);
                            ui.result(Err(e), cx);
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            let Some((ticket, released)) = started else { return };
            let transfer_deadline = Instant::now() + Duration::from_secs(30);
            let mut replied = false;
            while Instant::now() < transfer_deadline {
                cx.background_executor().timer(Duration::from_millis(25)).await;
                let done = ui.update(cx, |ui, cx| {
                    if ui.connection_generation != generation || ui.connection.descriptor != source { return true; }
                    let Some(reply) = ui.connection.client.take_reply(ticket) else {
                        return false;
                    };
                    replied = true;
                    let view = ui.settle_transfer_close(ticket, reply.as_ref().ok(), cx);
                    // The transfer itself can close the last tab and clear its source workspace.
                    if ui.messages.server_lost() || (!ui.workspace.is_empty() && ui.workspace != origin) { return true; }
                    match reply {
                        Ok(value) => {
                            if let TabDropLanding::Switch(ws) = tab_drop_landing(
                                &origin,
                                view.as_deref(),
                                value["workspace"].as_str(),
                            ) {
                                let r = ui.drag_switch_to(ws);
                                ui.result(r, cx);
                            }
                        }
                        Err(error) => {
                            let restored = ui.restore_transferred_panes(&released);
                            ui.result(restored, cx);
                            ui.undo_failed_split(&origin, origin_tab, transfer_tab, &key, &released, cx);
                            ui.result(Err(error), cx);
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
            if !replied {
                let _ = ui.update(cx, |ui, cx| {
                    if ui.connection_generation == generation && ui.connection.descriptor == source {
                        ui.connection.client.cancel_request(ticket);
                        let _ = ui.restore_transferred_panes(&released);
                        let _ = ui.settle_transfer_close(ticket, None, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// Transfer a dragged tab into an existing session (`Some(dest)`) or a fresh
    /// session (`None`) from `origin`, the session it was dragged from.
    /// SessionPanelDrag.finish: the session shown at release stays on screen.
    /// A window still showing the origin releases the tab and then shows the
    /// destination; one previewing another session (usually the destination)
    /// names `origin` as the transfer's source and never switches back, so
    /// the hidden origin never draws over it.
    pub(crate) fn drop_tab_on_session(
        &mut self,
        tab: u64,
        origin: String,
        destination: Option<String>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        if destination.as_deref() == Some(origin.as_str()) {
            if self.workspace != origin {
                let r = self.drag_switch_to(origin);
                self.result(r, cx);
            }
            return;
        }
        let generation = self.connection_generation;
        let source = self.connection.descriptor.clone();
        cx.spawn_in(win, async move |ui, cx| {
            let deadline = Instant::now() + Duration::from_secs(10);
            // A preview switch still in flight reaches the server first and
            // changes what the window shows: wait until it lands.
            while Instant::now() < deadline {
                let settled = ui
                    .update(cx, |ui, _| {
                        !ui.tab_drop_connected(&source, generation)
                            || tab_drop_settled(!ui.drag_switches.is_empty(), ui.workspace_topology_ready)
                    })
                    .unwrap_or(true);
                if settled {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(25)).await;
            }
            let request = tab_transfer_request(tab, &origin, destination.as_deref());
            let started = ui
                .update(cx, |ui, cx| {
                    if !ui.tab_drop_connected(&source, generation)
                        || !tab_drop_settled(!ui.drag_switches.is_empty(), ui.workspace_topology_ready)
                    {
                        return None;
                    }
                    let route = tab_drop_route(&ui.workspace, &origin, ui.state.layout.tabs.contains_key(&tab))?;
                    let shown = ui.workspace.clone();
                    let source_tab = (route == TabDropRoute::FromShownOrigin).then_some(tab);
                    match ui.submit_tab_transfer(source_tab, request) {
                        Ok((t, released)) => {
                            if route == TabDropRoute::FromShownOrigin {
                                ui.preview_transfer = None;
                                ui.transfer_close = Some(TransferClose::Pending { origin: origin.clone(), ticket: t });
                            } else {
                                ui.preview_transfer = Some(t);
                            }
                            Some((t, released, route, shown))
                        }
                        Err(e) => {
                            ui.result(Err(e), cx);
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            let Some((ticket, released, route, shown)) = started else { return };
            let transfer_deadline = Instant::now() + Duration::from_secs(30);
            let mut replied = false;
            while Instant::now() < transfer_deadline {
                cx.background_executor().timer(Duration::from_millis(25)).await;
                let done = ui.update(cx, |ui, cx| {
                    if ui.connection_generation != generation || ui.connection.descriptor != source { return true; }
                    let Some(reply) = ui.connection.client.take_reply(ticket) else {
                        return false;
                    };
                    replied = true;
                    let view = ui.settle_transfer_close(ticket, reply.as_ref().ok(), cx);
                    if ui.messages.server_lost() { return true; }
                    match reply {
                        Ok(value) => {
                            let arrived = value["workspace"].as_str().map(str::to_owned).or_else(|| destination.clone());
                            let moved = value["tab"].as_u64();
                            if value["source_empty"].as_bool() == Some(true) && route == TabDropRoute::Beside {
                                // The emptied origin is gone; this window never showed it again.
                                ui.session_tabs.remove(&origin);
                            }
                            match tab_drop_landing(&shown, view.as_deref(), arrived.as_deref()) {
                                TabDropLanding::Stay => {
                                    // The destination is on screen: its new tab shows once its topology has it.
                                    if let Some(moved) = moved {
                                        ui.created_tab = CreatedTab::awaiting(moved, None, ui.state.tabs.contains_key(&moved));
                                        if ui.created_tab.is_none() {
                                            let r = ui.select(Some(moved));
                                            ui.result(r, cx);
                                        }
                                    }
                                }
                                TabDropLanding::Switch(ws) => {
                                    if let Some(moved) = moved {
                                        ui.session_tabs.insert(ws.clone(), moved);
                                    }
                                    let r = ui.drag_switch_to(ws);
                                    ui.result(r, cx);
                                }
                                // Another session was chosen meanwhile: it stays.
                                TabDropLanding::Leave => {}
                            }
                        }
                        Err(error) => {
                            let _ = ui.restore_transferred_panes(&released);
                            ui.result(Err(error), cx);
                        }
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
            if !replied {
                let _ = ui.update(cx, |ui, cx| {
                    if ui.connection_generation == generation && ui.connection.descriptor == source {
                        ui.connection.client.cancel_request(ticket);
                        let _ = ui.restore_transferred_panes(&released);
                        let _ = ui.settle_transfer_close(ticket, None, cx);
                    }
                });
            }
        })
        .detach();
    }

    // Only a definite failure can undo a split. A timed-out transfer may
    // already have succeeded on the server.
    fn undo_failed_split(
        &mut self, origin: &str, original: u64, split: u64, key: &str, released: &[u64],
        cx: &mut Context<Self>,
    ) {
        if original == split { return; }
        let source = self.connection.descriptor.clone();
        let generation = self.connection_generation;
        let origin = origin.to_owned();
        let key = key.to_owned();
        let released = released.to_vec();
        cx.spawn(async move |ui, cx| {
            loop {
                let wait = ui.update(cx, |ui, cx| {
                    if !ui.pane_drop_origin_ready(&source, &origin, generation)
                        || ui.transfer_workspace() != Some(origin.as_str())
                        || !ui.state.layout.tabs.contains_key(&original)
                        || !ui.state.layout.tabs.get(&split).is_some_and(|tab| tab.window(&key).is_some())
                        || ui.tab_pane_ids(split) != released
                    {
                        return false;
                    }
                    // A full request queue may have rejected the transfer itself.
                    if !ui.connection.client.has_request_capacity() {
                        return true;
                    }
                    let panes: Vec<_> = released.iter().copied().map(pane_id::address).collect();
                    let result = ui.request(json!({
                        "type":"regroup", "pane":key, "tab":original, "restore":true,
                        "expected_move":{"tab":split, "panes":panes}
                    }));
                    ui.result(result, cx);
                    cx.notify();
                    false
                });
                if !matches!(wait, Ok(true)) { break; }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
        }).detach();
    }

    fn transfer_workspace(&self) -> Option<&str> {
        transfer_workspace(
            &self.workspace,
            self.session_switching.as_ref(),
            self.close_state.creating_session(),
            matches!(self.detach_transfer, Some(DetachRequest::Switch(_))),
        )
    }

    /// Return the session this reply may still act on. A failed transfer
    /// releases only the fallback held for its own close.
    fn settle_transfer_close(&mut self, ticket: u64, moved: Option<&Value>, cx: &mut Context<Self>) -> Option<String> {
        let source_empty = moved.is_some_and(|value| value["source_empty"].as_bool() == Some(true));
        let view = transfer_reply_workspace(
            ticket, self.transfer_workspace(), self.preview_transfer, self.transfer_close.as_ref(), source_empty,
        ).map(str::to_owned);
        if self.preview_transfer == Some(ticket) {
            self.preview_transfer = None;
        }
        let closed_origin = match self.transfer_close.as_ref() {
            Some(TransferClose::Closed { origin, .. }) => Some(origin.clone()),
            _ => None,
        };
        if let Some(target) = TransferClose::replied(&mut self.transfer_close, ticket, moved.is_some(), source_empty)
            && self.should_fallback_on_session_close(closed_origin.as_deref())
        {
            let r = self.request(json!({"type":"session_switch","name":target}));
            self.result(r, cx);
        }
        view
    }

    /// The drop still talks to the server connection it was made on.
    fn tab_drop_connected(&self, source: &std::path::Path, generation: u64) -> bool {
        self.connection_generation == generation && self.connection.descriptor == source && !self.messages.server_lost()
    }

    fn drop_origin_ready(&self, source: &std::path::Path, origin: &str, generation: u64) -> bool {
        self.connection_generation == generation && self.connection.descriptor == source && self.workspace == origin
            && self.workspace_topology_ready && !self.messages.server_lost()
    }

    /// `drop_origin_ready` for a pane dropped as a tab, with no preview
    /// switch still pending: its regroup and transfer act on the session the
    /// server attached last, which must be the origin shown.
    fn pane_drop_origin_ready(&self, source: &std::path::Path, origin: &str, generation: u64) -> bool {
        self.drop_origin_ready(source, origin, generation)
            && origin_settled(&self.workspace, origin, self.workspace_topology_ready, !self.drag_switches.is_empty())
    }

    /// Request a session switch for a pane or tab drag: it swaps in one frame.
    pub(crate) fn drag_switch_to(&mut self, name: String) -> Result<()> {
        let command = json!({"type":"session_switch","name":name});
        let ticket = self.send_workspace_request(command.clone())?;
        self.expect_session_reply(ticket, &command);
        self.requests.push((ticket, None));
        self.drag_switches.push((ticket, name));
        Ok(())
    }

    /// SessionPanelDrag.finish: a pane released on a session row moves into
    /// that session, which stays on screen.
    fn drop_on_session(&mut self, name: String, switch: bool) -> Result<()> {
        self.hold_carried_pane();
        let Some(drag) = self.geometry.as_ref() else { return Ok(()) };
        let Handle::Position(key) = &drag.handle else { return self.escape_geometry() };
        let size = drag.layout.clone().arrange(drag.area).get(key).map_or([640., 400.], |r| [r[2], r[3]]);
        let drop = SessionDrop {
            destination: name.clone(),
            key: key.clone(),
            origin: drag.origin_session.clone(),
            origin_tab: drag.tab,
            carried: drag.carried_keys.clone(),
            size,
            frame: drag.frame.clone(),
            meta: drag.meta.clone().unwrap_or_default(),
            requested: Instant::now(),
        };
        self.cancel_geometry();
        self.session_drop = Some(drop);
        if switch {
            self.drag_switch_to(name)?;
        }
        self.send_session_drop()
    }

    /// Move a released pane once its destination session shows.
    pub(super) fn send_session_drop(&mut self) -> Result<()> {
        let Some(drop) = &self.session_drop else { return Ok(()) };
        if drop.requested.elapsed() > Duration::from_secs(10) {
            self.session_drop = None;
            return Ok(());
        }
        let Some(tab) = self.tab.filter(|_| drop.destination == self.workspace && self.workspace_topology_ready)
        else { return Ok(()) };
        let Some(area) = self.state.tabs.get(&tab).map(|t| t.area) else { return Ok(()) };
        let drop = self.session_drop.take().unwrap();
        let request = transfer_request(&drop.key, &drop.carried, &drop.origin, drop.origin_tab, &self.workspace, tab,
            self.state.revision, area, drop.size);
        let ticket = self.connection.client.request_async(request)?;
        self.requests.push((ticket, None));
        if let Some(pane) = pane_id::parse(&drop.key) {
            self.regroup_focus = Some((ticket, tab, pane));
            if let Some(frame) = drop.frame {
                self.arriving = Some(Arriving { pane, frame, meta: drop.meta, ticket, tab, released: Instant::now() });
            }
        }
        Ok(())
    }

    pub(super) fn advance_drag_physics(&mut self) -> bool {
        if let Some(motion) = &self.drop_motion {
            if motion.advance(&mut self.pane_rects) {
                return true;
            }
            self.drop_motion = None;
        }
        let overview = self.overview_shown();
        let Some(drag) = &mut self.geometry else {
            return false;
        };
        if drag.carried_pane(self.tab).is_some() || (!drag.dirty && drag.physics.sleeping()) {
            return false;
        }
        let ticks = (drag.clock.elapsed().as_nanos() / TICK.as_nanos()).min(120) as u32;
        if ticks > 0 {
            drag.push_neighbours(&mut self.pane_rects, ticks as usize, overview, None);
            drag.clock += TICK * ticks;
            drag.dirty = false;
        }
        drag.dirty || !drag.physics.sleeping()
    }

    pub(super) fn start_geometry(
        &mut self,
        handle: Handle,
        origin: Point<Pixels>,
        scale: f32,
        win: &Window,
    ) {
        if self.geometry.as_ref().is_some_and(|drag| drag.end != DragEnd::Tracking) {
            return;
        }
        let Some(tab) = self.tab else {
            return;
        };
        // Right after Cmd+B, before the frame that rebases the view for it,
        // the press aims from the view on screen.
        self.rebase_dock_change(win);
        let Some(sheet_origin) = self.canvas_point(origin, win) else {
            return;
        };
        // Mid-slide the press shows off its laid-out point; dividers and
        // Main View's area are laid out.
        let press_laid = self.laid_offset(sheet_origin);
        let laid_origin = offset_by(sheet_origin, press_laid.get(false));
        // The graph undo covers pane resizes and divider drags.
        if !matches!(handle, Handle::Position(_)) {
            self.begin_geometry_edit();
        }
        let layout = &self.state.layout.tabs[&tab];
        let area = self.state.tabs[&tab].area;
        let crossing_divider = match &handle {
            Handle::Divider(primary) => {
                // A perpendicular divider can end at the edge of the gap we pressed.
                let dim = if primary.axis == Axis::Horizontal { 1 } else { 0 };
                let distance = |d: &Divider| {
                    (laid_origin[dim] - (d.rect[dim] + d.rect[dim + 2] * 0.5)).abs()
                };
                layout
                    .dividers(area)
                    .into_iter()
                    .filter(|d| d.axis != primary.axis)
                    .filter(|d| {
                        (0..2).all(|i| {
                            let extent = d.rect[i + 2];
                            let padding = if self.touch.enabled {
                                let radius = 22. / scale;
                                if i == dim { (radius - extent * 0.5).max(0.) } else { radius }
                            } else {
                                12.
                            };
                            (d.rect[i] - padding..d.rect[i] + extent + padding)
                                .contains(&laid_origin[i])
                        })
                    })
                    .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            }
            _ => None,
        };
        let started_outside_main = match &handle {
            Handle::Position(key) => {
                layout.window(key).is_some_and(|w| !w.in_main())
                    || !rect_has_point(area, laid_origin)
            }
            _ => false,
        };
        let carried_keys = match &handle {
            Handle::Position(key) => self.source_transfer_keys(layout, key),
            _ => Vec::new(),
        };
        let carried_edges = self.source_carried_edges(&carried_keys);
        let (_end_tx, end_rx) = async_channel::bounded(1);
        self.drop_motion = None;
        self.geometry = Some(Drag {
            handle,
            hover: None,
            session_hover: None,
            origin_session: self.workspace.clone(),
            carried_keys,
            carried_edges,
            destination_session: None,
            frame: None,
            meta: None,
            companions: BTreeMap::new(),
            crossing_divider,
            divider_ticket: None,
            queued_layout: None,
            end: DragEnd::Tracking,
            acknowledged_tiles: None,
            token: std::sync::Arc::new(()),
            end_rx,
            _end_tx,
            tab,
            revision: self.state.revision,
            origin,
            sheet_origin,
            press_laid,
            scale,
            layout: layout.clone(),
            area,
            physics: PanePhysics::default(),
            clock: Instant::now(),
            dirty: false,
            changed: false,
            target: None,
            rearranged: Vec::new(),
            incoming: Vec::new(),
            incoming_tiled: false,
            started_outside_main,
            last_resize: None,
            pointer: None,
            edge: EdgePan::default(),
            edge_clock: Instant::now(),
            detach: false,
        });
    }

    /// `RemoteSessionBackend.resize_pane`: stream logical pixel size to the
    /// server during floating edge resize (throttled ~30 Hz unless `force`).
    fn resize_pane_live(&mut self, key: &str, extent: [f32; 2], force: bool) -> Result<()> {
        let Some(id) = pane_id::parse(key).filter(|&id| id < pane_id::CHROMIUM_BASE) else {
            return Ok(());
        };
        if !self.can_target_pane(id)
            || !self.subscribed.contains(&SessionId(id))
            || !self.connection.client.subscribed().contains(&SessionId(id))
            || !self.tab.is_some_and(|tab| self.main_size.can_resize_pane(tab))
        {
            return Ok(());
        }
        let insets = self.metadata.get(&id).and_then(|m| m["content_insets"].as_array());
        let inset = |i: usize, default: f64| {
            insets.and_then(|a| a.get(i)).and_then(Value::as_f64).unwrap_or(default) as f32
        };
        let wanted = [
            (extent[0] - inset(0, 12.) - inset(2, 12.)).max(1.),
            (extent[1] - inset(1, 38.) - inset(3, 12.)).max(1.),
        ];
        let now = Instant::now();
        if !force
            && let Some(drag) = self.geometry.as_ref()
            && let Some((prev, at)) = drag.last_resize
            && (prev == wanted || now.duration_since(at) < Duration::from_millis(33))
        {
            return Ok(());
        }
        if let Some(drag) = self.geometry.as_mut() {
            drag.last_resize = Some((wanted, now));
        }
        self.request(json!({
            "type": "resize_pixels",
            "session": id,
            "width": wanted[0],
            "height": wanted[1],
        }))
    }

    /// WorkspacePane._process edge pan: while a dragged pane's pointer rests
    /// in the band at the view's edge, the view follows it, after a dwell and
    /// an easing ramp, and the pane stays under the pointer. Stops at the
    /// layout limit (`clamp_window_position`). Returns whether it needs
    /// another frame.
    pub(super) fn edge_pan(&mut self, win: &Window) -> bool {
        let view = win.viewport_size();
        let [left, right, top, bottom] = self.docks.insets(view.width.into(), f32::from(view.height) - self.chrome_height());
        let visible = [
            left,
            self.tab_bar_height() + top,
            f32::from(view.width) - right,
            f32::from(view.height) - bottom - self.key_strip_reserve(),
        ];
        let tab = self.tab;
        let Some(drag) = &mut self.geometry else { return false };
        let active = drag.end == DragEnd::Tracking && drag.changed && matches!(drag.handle, Handle::Position(_))
            && tab == Some(drag.tab) && drag.carried_pane(tab).is_none();
        let now = Instant::now();
        let dt = now.duration_since(drag.edge_clock).as_secs_f32();
        drag.edge_clock = now;
        let Some(pointer) = drag.pointer.filter(|_| active) else {
            drag.edge.reset();
            return false;
        };
        // Dwell, then ease into scrolling; never catch up with a jump after a stall.
        let Some(pixels) = advance_edge_pan(&mut drag.edge, pointer, visible, dt) else { return false };
        if pixels == [0.; 2] {
            return true;
        }
        let Handle::Position(key) = &drag.handle else { return false };
        let key = key.clone();
        let Some(&rect) = self.pane_rects.get(&key) else { return false };
        let Some(at) = self.canvas_point(pointer, win) else { return false };
        let Some(next) = self.canvas_point(point(pointer.x + px(pixels[0]), pointer.y + px(pixels[1])), win) else {
            return false;
        };
        let raw_shift = [next[0] - at[0], next[1] - at[1]];
        let clamped_rect = clamp_window_position([
            rect[0] + raw_shift[0],
            rect[1] + raw_shift[1],
            rect[2],
            rect[3],
        ]);
        let clamped_shift = [clamped_rect[0] - rect[0], clamped_rect[1] - rect[1]];
        if clamped_shift[0].hypot(clamped_shift[1]) < 0.01 {
            // The ramp's first frames move less than this too: only a shift
            // the limit took away ends the pan.
            return raw_shift[0].hypot(raw_shift[1]) < 0.01;
        }
        let shift_x = if raw_shift[0].abs() > 1e-6 { -pixels[0] * (clamped_shift[0] / raw_shift[0]) } else { 0. };
        let shift_y = if raw_shift[1].abs() > 1e-6 { -pixels[1] * (clamped_shift[1] / raw_shift[1]) } else { 0. };
        let shift = point(px(shift_x), px(shift_y));
        if let Some(drag) = &mut self.geometry {
            drag.origin += shift;
        }
        let sheet_shift = self.unproject_wall(pointer + shift) - self.unproject_wall(pointer);
        self.pan_by(sheet_shift, win);
        let result = self.drag_geometry(pointer, false, win);
        if result.is_err() {
            self.cancel_geometry();
        }
        true
    }

    pub fn geometry_handle(
        &self,
        div: Div,
        handle: Handle,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let div = div.when(self.touch.enabled, |d| d.child(self.touch_geometry_surface()));
        div.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ui, e: &MouseDownEvent, win, cx| ui.press_geometry(&handle, e, scale, win, cx)),
        )
    }

    /// A left press on a geometry handle: focus its pane and start the drag
    /// (a double-click on a title fits the pane instead).
    pub(super) fn press_geometry(&mut self, handle: &Handle, e: &MouseDownEvent, scale: f32, win: &mut Window, cx: &mut Context<Self>) {
        if let Handle::Position(key) | Handle::Size(key, _) = handle
            && let Some(id) = pane_id::parse(key)
        {
            self.pane = Some(id);
            self.focus.focus(win, cx);
        }
        if matches!(handle, Handle::Position(_)) && e.click_count == 2 {
            self.cancel_geometry();
            if let Some(id) = self.pane {
                let result = self.animate_pane_fit(id, win, cx);
                self.result(result, cx);
            }
        } else {
            self.start_geometry(handle.clone(), e.position, scale, win);
            self.mark_detach(e.modifiers.shift);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The press ended without a drop (its button lifted unseen, or touch
    /// canceled it): every preview clears and the geometry rolls back.
    fn abandon_geometry(&mut self, cx: &mut Context<Self>) {
        tab_preview::hide(cx);
        mod_panel::set_sessions_drop_hint(None, cx);
        window_drop::clear(cx);
        let result = self.escape_geometry();
        self.result(result, cx);
    }

    pub(super) fn cancel_drag_on_blur(&mut self, cx: &mut Context<Self>) {
        if self.geometry.is_some() {
            self.abandon_geometry(cx);
        }
    }

    // A fast drag may cross a window boundary before the first move, or
    // deliver only a press and a release. Resolve it before routing the drop.
    fn begin_external_pane_drag(&mut self, position: Point<Pixels>, outside: bool, win: &Window) {
        let Some(drag) = &self.geometry else { return };
        if drag.changed || !drag.moves_pane() || drag.end != DragEnd::Tracking
            || !header_moved(drag.origin, position, drag.scale)
            || (!drag.detach && !outside)
        {
            return;
        }
        self.anchor_drag_view(win, drag.area);
        if let Some(drag) = &mut self.geometry {
            drag.changed = true;
        }
    }

    pub fn cancel_geometry(&mut self) {
        if self.geometry.take().is_some()
            && let Some(tab) = self.tab
            && let Some(settings) = self.state.tabs.get(&tab)
            && let Some(layout) = self.state.layout.tabs.get_mut(&tab)
        {
            self.pane_rects = layout.arrange(settings.area);
        }
    }

    // At most one edit awaits acknowledgement. A newer pointer position replaces
    // the queued layout, including a final position received on mouse-up.
    fn send_divider_layout(&mut self) -> Result<()> {
        let Some(drag) = self.geometry.as_mut() else { return Ok(()) };
        if drag.divider_ticket.is_some() { return Ok(()) }
        if drag.end == DragEnd::Cancel {
            let current = self.state.layout.tabs.get(&drag.tab).cloned();
            if let (Some(mut layout), Some(initial), Some(applied), Handle::Divider(primary)) =
                (current, drag.layout.tiles.as_ref(), drag.acknowledged_tiles.as_ref(), &drag.handle)
                && let Some(tiles) = layout.tiles.as_mut()
            {
                for divider in std::iter::once(primary).chain(drag.crossing_divider.as_ref()) {
                    restore_divider(initial, applied, tiles, &divider.path, divider);
                }
                drag.queued_layout = Some(layout);
            }
            drag.revision = self.state.revision;
            drag.end = DragEnd::UndoSent;
        }
        if let Some(layout) = drag.queued_layout.take()
            && self.state.layout.tabs.get(&drag.tab) != Some(&layout)
        {
            let edit = json!({"type":"workspace_edit","expected_revision":drag.revision,
                "edit":{"op":"tab","tab":drag.tab,"layout":layout,"settings":null}});
            match self.connection.client.request_async(edit) {
                Ok(ticket) => {
                    drag.divider_ticket = Some(ticket);
                    self.requests.push((ticket, None));
                }
                Err(error) => {
                    self.cancel_geometry();
                    return Err(error);
                }
            }
        } else if drag.end != DragEnd::Tracking {
            self.cancel_geometry();
        }
        Ok(())
    }

    pub(super) fn divider_reply(&mut self, ticket: u64, reply: Option<&Value>, conflict: bool) -> Result<bool> {
        let Some(drag) = self.geometry.as_mut().filter(|d| d.divider_ticket == Some(ticket))
        else { return Ok(false) };
        drag.divider_ticket = None;
        let Some(value) = reply else {
            if conflict && drag.end != DragEnd::Commit {
                drag.queued_layout = None;
                drag.end = DragEnd::Cancel;
                // poll retries against the broadcast snapshot that superseded this revision.
                return Ok(true);
            }
            self.cancel_geometry();
            return Ok(false);
        };
        let state: Snapshot = serde_json::from_value(value["workspace_state"].clone())?;
        state.validate()?;
        let superseded = state.revision < self.state.revision;
        drag.revision = state.revision;
        drag.acknowledged_tiles = state.layout.tabs.get(&drag.tab).and_then(|layout| layout.tiles.clone());
        if !superseded {
            self.state = state;
        }
        if superseded && drag.end == DragEnd::Tracking {
            drag.queued_layout = None;
            drag.end = DragEnd::Cancel;
        }
        if drag.end == DragEnd::UndoSent || (superseded && drag.end == DragEnd::Commit) {
            self.cancel_geometry();
        } else {
            self.send_divider_layout()?;
        }
        // After the last use of `drag`, which borrows `self.geometry`.
        if !superseded {
            self.prune_tab_caches();
        }
        self.select(self.tab)?;
        Ok(true)
    }

    pub(super) fn retry_divider_cancel(&mut self) -> Result<()> {
        if self.geometry.as_ref().is_some_and(|drag| drag.end == DragEnd::Cancel
            && drag.divider_ticket.is_none() && self.state.revision > drag.revision)
        {
            self.send_divider_layout()?;
        }
        Ok(())
    }

    pub(super) fn escape_geometry(&mut self) -> Result<()> {
        if let Some(drag) = &self.geometry && drag.destination_session.is_some() {
            let origin = drag.origin_session.clone();
            self.cancel_geometry();
            return self.drag_switch_to(origin);
        }
        if let Some(source) = self.geometry.as_ref().filter(|d| d.carried_pane(self.tab).is_some()).map(|d| d.tab) {
            self.cancel_geometry();
            if self.visible_tabs().contains(&source) {
                self.select(Some(source))?;
                self.request(json!({"type":"workspace_edit","expected_revision":self.state.revision,
                    "edit":{"op":"activate","tab":source}}))?;
            }
            return Ok(());
        }
        if let Some(drag) = self.geometry.as_mut() {
            if drag.end != DragEnd::Tracking { return Ok(()) }
            if matches!(drag.handle, Handle::Divider(_)) && drag.changed {
                drag.queued_layout = None;
                drag.end = DragEnd::Cancel;
                return self.send_divider_layout();
            }
        }
        let restore = self.geometry.as_ref().and_then(|drag| {
            drag.last_resize?;
            let Handle::Size(key, _) = &drag.handle else { return None };
            let orig = drag.layout.window(key)?.rect;
            Some((key.clone(), [orig[2], orig[3]]))
        });
        if let Some((key, extent)) = restore {
            let _ = self.resize_pane_live(&key, extent, true);
        }
        self.cancel_geometry();
        Ok(())
    }

    fn track_tab_hover(&mut self, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.geometry.as_mut() else { return };
        if drag.moving_pane().is_none() { return }
        let hit = self.tab_hit_bounds.borrow().iter()
            .find(|(_, bounds)| bounds.contains(&position)).map(|(tab, _)| *tab)
            .filter(|tab| Some(*tab) != self.tab);
        if hit == drag.hover.map(|(tab, _)| tab) { return }
        drag.hover = hit.map(|tab| (tab, Instant::now()));
        let Some(hover) = drag.hover else { return };
        cx.spawn_in(win, async move |view, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = view.update_in(cx, |ui, win, cx| {
                if ui.geometry.as_ref().and_then(|d| d.hover) != Some(hover)
                    || !ui.visible_tabs().contains(&hover.0) { return }
                // select resets ordinary geometry gestures. Keep the original grab across this switch.
                ui.hold_carried_pane();
                let mut drag = ui.geometry.take().unwrap();
                drag.hover = None;
                drag.target = None;
                drag.rearranged.clear();
                drag.incoming.clear();
                drag.dirty = false;
                // A hover is a local preview. Publishing activation here changes
                // the revision against which the original drag must commit.
                let result = ui.select(Some(hover.0));
                ui.geometry = Some(drag);
                ui.result(result, cx);
                Desktop::request_redraw(win);
                cx.notify();
            });
        }).detach();
    }

    /// TerminalApplication.pane_transfer_keys: `key` and the panes of the
    /// dragged tab connected to it by graph wires and owners.
    pub(super) fn transfer_keys(&self, key: &str) -> Vec<String> {
        self.geometry.as_ref()
            .filter(|drag| matches!(&drag.handle, Handle::Position(anchor) if anchor == key))
            .map_or_else(|| vec![key.to_owned()], |drag| drag.carried_keys.clone())
    }

    fn source_transfer_keys(&self, layout: &TabLayout, key: &str) -> Vec<String> {
        let mut edges = Vec::new();
        if let Some(graph) = self.connection.client.graph() {
            for edge in &graph.edges {
                if layout.window(&edge.from).is_some() && layout.window(&edge.to).is_some() {
                    edges.push(json!({"from":edge.from,"to":edge.to}));
                }
            }
        }
        source_transfer_group(layout, key, edges, &self.metadata)
    }

    /// Whether `key`'s connected group is every pane of the dragged tab:
    /// splitting it off would only rename the tab.
    pub(super) fn carries_whole_tab(&self, key: &str) -> bool {
        let Some(drag) = self.geometry.as_ref() else { return false };
        self.transfer_keys(key).len() >= drag.layout.windows.len()
    }

    /// TerminalApplication.begin_pane_drag's title: the pane's, or "Move
    /// connected group (N panes)" when wires carry others along.
    pub(crate) fn pane_drag_title(&self, key: &str) -> String {
        let count = self.transfer_keys(key).len();
        if count > 1 {
            return self.label("Move connected group (%d panes)").replace("%d", &count.to_string());
        }
        pane_id::parse(key).and_then(|id| self.metadata.get(&id)).map(|m| self.pane_caption(m, key))
            .unwrap_or_default().replace('\n', " ")
    }

    fn split_pane_to_strip(&mut self, pane: u64, position: Point<Pixels>) -> Result<()> {
        let key = pane_id::address(pane);
        if self.carries_whole_tab(&key) || self.strip_drop.is_some() {
            return self.escape_geometry();
        }
        let drag = self.geometry.as_ref().unwrap();
        // Where the strip shows the incoming tab, else the slot under the pointer.
        let before = self.incoming_before().unwrap_or_else(|| self.tab_hit_bounds.borrow().iter().find_map(|(id, b)| {
            (position.x < b.left() + b.size.width * 0.25).then_some(*id)
        }));
        let source = drag.tab;
        let carried = drag.carried_keys.clone();
        // As they stood on screen: floating panes settle only here, so the
        // server may still hold where they first landed.
        let mut placed = drag.layout.clone().arrange(drag.area);
        placed.retain(|key, _| carried.contains(key));
        self.cancel_geometry();
        let ticket = self.connection.client.request_async(split_request(&key, source, &carried))?;
        self.strip_drop = Some(StripDrop { ticket, destination: None, pane, before, source, placed });
        self.requests.push((ticket, None));
        Ok(())
    }

    pub(super) fn finish_strip_drop(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.finish_tab_arrival(cx)?;
        let Some(drop) = &self.strip_drop else { return Ok(()) };
        let Some(tab) = drop.destination else { return Ok(()) };
        let key = pane_id::address(drop.pane);
        if self.state.layout.tabs.get(&tab).is_none_or(|layout| layout.window(&key).is_none()) {
            // The acknowledgement can precede topology. Stop waiting if another
            // operation has already closed or moved the pane elsewhere.
            if self.state.layout.tabs.get(&drop.source).is_none_or(|layout| layout.window(&key).is_none()) {
                self.strip_drop = None;
            }
            return Ok(());
        }
        let drop = self.strip_drop.take().unwrap();
        self.claim_created_tab(tab, cx);
        for window in &mut self.state.layout.tabs.get_mut(&tab).unwrap().windows {
            if window.graph_floating && let Some(&rect) = drop.placed.get(&window.key) {
                window.rect = rect;
            }
        }
        self.select(Some(tab))?;
        self.pane = Some(drop.pane);
        let mut state = self.state.clone();
        state.active = Some(tab);
        state.order.retain(|id| *id != tab);
        let index = drop.before.and_then(|next| state.order.iter().position(|id| *id == next))
            .unwrap_or(state.order.len());
        state.order.insert(index, tab);
        state.layout.tabs.get_mut(&tab).unwrap().focused = key;
        if let Some(area) = self.main_size.area().filter(|r| r[2] >= 1. && r[3] >= 1.) {
            state.tabs.get_mut(&tab).unwrap().area = area;
        }
        self.request(json!({"type":"workspace_edit","expected_revision":state.revision,
            "edit":{"op":"replace","state":state}}))
    }

    fn drag_into_tab(&mut self, pos: Point<Pixels>, commit: bool, win: &Window) -> Result<()> {
        let Some(tab) = self.tab else { self.cancel_geometry(); return Ok(()) };
        if !self.on_canvas(pos, win) {
            if commit { return self.escape_geometry() }
            if let Some(drag) = &mut self.geometry {
                drag.target = None;
                drag.rearranged.clear();
                drag.incoming.clear();
            }
            return Ok(());
        }
        // Laid out among this tab's tiles, also mid-slide; beyond them or
        // without tiling a floating window lands there too.
        let Some(point) = self.laid_canvas_point(pos, win) else { return Ok(()) };
        let drag = self.geometry.as_ref().unwrap();
        let Handle::Position(key) = &drag.handle else { self.cancel_geometry(); return Ok(()) };
        let key = key.clone();
        let keys = self.transfer_keys(&key);
        let drag = self.geometry.as_ref().unwrap();
        let mut source_layout = drag.layout.clone();
        let orig = source_layout.arrange(drag.area);
        if !orig.contains_key(&key) {
            self.cancel_geometry();
            return Ok(());
        }
        let grab = drag.laid_origin(drag.moves_floating());
        let delta = [point[0] - grab[0], point[1] - grab[1]];
        let mut rectangles = BTreeMap::new();
        let mut incoming_windows = Vec::new();
        for k in &keys {
            if let Some(w) = drag.layout.window(k)
                && let Some(&r) = orig.get(k)
            {
                let placed = clamp_window_position([
                    r[0] + delta[0],
                    r[1] + delta[1],
                    r[2],
                    r[3],
                ]);
                rectangles.insert(k.clone(), placed);
                incoming_windows.push(w.clone());
            }
        }
        if incoming_windows.is_empty() || !rectangles.contains_key(&key) {
            self.cancel_geometry();
            return Ok(());
        }
        let area = self.state.tabs[&tab].area;
        let restore_main = drag.started_outside_main && rect_has_point(area, point);
        let mut destination = self.state.layout.tabs[&tab].clone();
        if destination.enabled { destination.tiles = destination.normalized_tiles(); }
        let plan = destination.preview_pane_drop(tab, &key, incoming_windows, area, point, &rectangles, restore_main)?;
        if !commit {
            let (target, rearranged, incoming) = drop_preview_from_plan(&plan, area, point, &key, true);
            let drag = self.geometry.as_mut().unwrap();
            drag.target = target;
            drag.rearranged = rearranged;
            drag.incoming = incoming;
            drag.incoming_tiled = previews_tiles(&plan, area, point);
            self.pane_rects = plan.rectangles;
            for (k, r) in &rectangles {
                self.pane_rects.insert(k.clone(), *r);
            }
            return Ok(());
        }
        let drag = self.geometry.as_ref().unwrap();
        let origin_session = drag.origin_session.clone();
        let origin_tab = drag.tab;
        let carried = drag.frame.clone().map(|frame| (frame, drag.meta.clone().unwrap_or_default()));
        let crossing = origin_session != self.workspace;
        if crossing {
            // Hold the landing layout until the topology brings the pane in.
            self.geometry = None;
            self.pane_rects = plan.rectangles;
        } else {
            self.cancel_geometry();
        }
        let placement = json!({"point":point,"area":area,"rectangles":rectangles,"restore_main":restore_main});
        let mut request = if origin_session == self.workspace {
            json!({"type":"regroup","pane":key,"tab":tab})
        } else {
            json!({"type":"session_transfer","pane":key,"source":origin_session,
                "tab":origin_tab,"destination_tab":tab,"destination":self.workspace})
        };
        request["expected_move"] = json!({"tab":origin_tab, "panes":keys});
        request["expected_revision"] = json!(self.state.revision);
        request["placement"] = placement;
        let ticket = self.connection.client.request_async(request)?;
        if let Some(id) = pane_id::parse(&key) {
            self.regroup_focus = Some((ticket, tab, id));
            if crossing && let Some((frame, meta)) = carried {
                self.arriving = Some(Arriving { pane: id, frame, meta, ticket, tab, released: Instant::now() });
            }
        }
        self.requests.push((ticket, None));
        Ok(())
    }

    pub fn drag_geometry(&mut self, pos: Point<Pixels>, commit: bool, win: &Window) -> Result<()> {
        if let Some(drag) = &mut self.geometry {
            drag.pointer = Some(pos);
        }
        let Some(drag) = &self.geometry else {
            return Ok(());
        };
        if drag.end != DragEnd::Tracking { return Ok(()) }
        // Right after Cmd+B, before the frame that keeps the view for the
        // held drag, the move reads the view on screen.
        self.rebase_dock_change(win);
        let Some(drag) = &self.geometry else { return Ok(()) };
        if let Some(target) = &drag.destination_session
            && (target != &self.workspace || !self.workspace_topology_ready || self.tab.is_none()) {
            if commit { return self.escape_geometry(); }
            return Ok(());
        }
        // A divider streams its edits, so a newer revision from elsewhere ends
        // it. A move or resize commits once: `commit_layout` rebases it.
        if matches!(drag.handle, Handle::Divider(_)) && drag.divider_ticket.is_none()
            && self.state.revision != drag.revision && self.tab == Some(drag.tab)
        {
            return self.escape_geometry();
        }
        if let Some(pane) = drag.moving_pane()
            && drag.origin_session == self.workspace
            && pos.y >= px(0.) && pos.y < px(self.tab_bar_height())
            && pos.x >= px(0.) && pos.x < win.viewport_size().width
        {
            if commit { return self.split_pane_to_strip(pane, pos); }
            // Nothing is split: the pane waits where the drag found it, and a
            // tab it was carried into shows only its own panes.
            let home = if self.tab == Some(drag.tab) {
                Some(drag.layout.clone().arrange(drag.area))
            } else {
                self.tab.and_then(|tab| {
                    Some(self.state.layout.tabs.get(&tab)?.clone().arrange(self.state.tabs.get(&tab)?.area))
                })
            };
            if let Some(drag) = &mut self.geometry {
                drag.target = None;
                drag.rearranged.clear();
                drag.incoming.clear();
                drag.dirty = false;
            }
            if let Some(home) = home { self.pane_rects = home; }
            return Ok(());
        }
        if drag.carried_pane(self.tab).is_some() { return self.drag_into_tab(pos, commit, win) }
        if self.tab != Some(drag.tab) {
            self.cancel_geometry();
            return Ok(());
        }
        let delta = pos - drag.origin;
        let moved = match &drag.handle {
            Handle::Divider(divider) => {
                let along_axis = |axis| match axis {
                    Axis::Horizontal => delta.x,
                    Axis::Vertical => delta.y,
                };
                along_axis(divider.axis) != px(0.)
                    || drag.crossing_divider.as_ref().is_some_and(|d| along_axis(d.axis) != px(0.))
            }
            Handle::Position(_) => header_moved(drag.origin, pos, drag.scale),
            Handle::Size(..) => delta != Point::default(),
        };
        if !drag.changed && !moved {
            if commit {
                // A title click can publish focus once it no longer needs the drag's revision.
                let pane = match &drag.handle {
                    Handle::Position(key) => pane_id::parse(key),
                    _ => None,
                };
                self.geometry = None;
                if let Some(id) = pane {
                    self.request_pane_focus(id)?;
                }
            }
            return Ok(());
        }
        if !drag.changed && matches!(drag.handle, Handle::Position(_)) {
            self.anchor_drag_view(win, drag.area);
        }
        // WorkspaceView.visible_canvas_rect, in canvas units.
        let visible = self.visible_canvas_bounds(win, self.key_strip_reserve());
        let visible_y = visible.map(|(start, end)| (start[1], (end[1] - pane_header::HEIGHT).max(start[1])));
        let drag_origin = self.geometry.as_ref().unwrap().origin;
        let sheet_delta = self.unproject_wall(pos) - self.unproject_wall(drag_origin);
        let shown = self.canvas_point(pos, win);
        let now = shown.map_or_else(LaidOffset::default, |shown| self.laid_offset(shown));
        let drag = self.geometry.as_mut().unwrap();
        if drag.layout.physics && matches!(drag.handle, Handle::Position(_) | Handle::Size(_, _)) {
            if !drag.dirty && drag.physics.sleeping() {
                drag.clock = Instant::now();
            }
            drag.dirty = true;
        }
        drag.changed = true;
        let raw = [f32::from(sheet_delta.x) / drag.scale, f32::from(sheet_delta.y) / drag.scale];
        // Mid-slide the handle follows the pointer as shown: its laid-out
        // move, not the sheet's (`LaidOffset`).
        let [dx, dy] = drag.laid_delta(raw, now);
        let mut preview = drag.layout.clone();
        let mut live_resize: Option<(String, [f32; 2])> = None;
        match &drag.handle {
            Handle::Divider(d) => {
                if let Some(tiles) = &mut preview.tiles {
                    for divider in std::iter::once(d).chain(drag.crossing_divider.as_ref()) {
                        let delta = if divider.axis == Axis::Horizontal { dx } else { dy };
                        // WorkspaceLayout.resize_tiles: 160 x 100 minimums on both axes.
                        let minima = tiles.keys().into_iter().map(|key| (key, [160., 100.])).collect();
                        tiles.resize_with_minima(divider, delta, &minima)?;
                    }
                }
            }
            Handle::Position(key) => {
                let window = preview
                    .window(key)
                    .ok_or_else(|| anyhow::anyhow!("Missing dragged pane"))?
                    .clone();
                let arranged = preview.arrange(drag.area);
                let mut rect = arranged.get(key).copied().unwrap_or(window.rect);
                if !preview.enabled {
                    rect[2] = rect[2].max(320.);
                    rect[3] = rect[3].max(200.);
                }
                let raw_x = rect[0] + dx;
                let raw_y = rect[1] + dy;
                rect[0] = visible.map_or(raw_x, |(start, end)| reachable_x(raw_x, rect[2], start[0], end[0]));
                rect[1] = visible_y.map_or(raw_y, |(top, bottom)| raw_y.clamp(top, bottom));
                rect = clamp_window_position(rect);
                // The drop aims among the tiles laid out under the pointer.
                let point = offset_by(offset_by(drag.sheet_origin, raw), now.get(false));
                let restore_main = drag.started_outside_main && rect_has_point(drag.area, point);
                let plan = drag.layout.preview_pane_drop(
                    drag.tab,
                    key,
                    vec![window],
                    drag.area,
                    point,
                    &BTreeMap::from([(key.clone(), rect)]),
                    restore_main,
                )?;
                if !commit {
                    let (target, rearranged, incoming) =
                        drop_preview_from_plan(&plan, drag.area, point, key, false);
                    drag.target = target;
                    drag.rearranged = rearranged;
                    drag.incoming = incoming;
                    drag.incoming_tiled = previews_tiles(&plan, drag.area, point);
                    self.pane_rects.insert(key.clone(), rect);
                    return Ok(());
                }
                preview = plan.layout;
            }
            Handle::Size(key, edges) => {
                let rect = drag
                    .layout
                    .window(key)
                    .ok_or_else(|| anyhow::anyhow!("Missing dragged pane"))?
                    .rect;
                let [x, y, w, h] = resize_rect(rect, *edges, [dx, dy]);
                preview.set_rect(key, Some([x, y]), Some([w, h]), drag.area)?;
                live_resize = Some((key.clone(), [w, h]));
            }
        }
        self.pane_rects = preview.arrange(drag.area);
        if let Some((key, extent)) = live_resize {
            self.resize_pane_live(&key, extent, commit)?;
        }
        let overview = self.overview_shown();
        let drag = self.geometry.as_mut().unwrap();
        if matches!(drag.handle, Handle::Divider(_)) {
            drag.queued_layout = Some(preview);
            if commit { drag.end = DragEnd::Commit; }
            return self.send_divider_layout();
        }
        // Resolve residual velocity before committing the single revision-checked drop.
        if commit {
            let mut motion = DropMotion {
                tab: drag.tab,
                start: drag.clock,
                paths: Vec::new(),
            };
            drag.push_neighbours(&mut self.pane_rects, 120, overview, Some(&mut motion));
            motion
                .paths
                .retain(|(_, path)| path.windows(2).any(|pair| pair[0] != pair[1]));
            if let Handle::Position(anchor) | Handle::Size(anchor, _) = &drag.handle
                && preview.physics
            {
                preview.physics_anchor = Some(anchor.clone());
                for w in &mut preview.windows {
                    if w.key != *anchor && w.shown && (!preview.enabled || !w.in_main()) {
                        w.rect = self.pane_rects[&w.key];
                    }
                }
            }
            let current = self.state.layout.tabs.get(&drag.tab);
            let dropped = preview.clone();
            let Some((revision, layout)) = commit_layout(&drag.layout, preview, drag.revision, self.state.revision, current)
            else {
                // Someone else changed what this drop changes: theirs stands.
                return self.escape_geometry();
            };
            let request = json!({"type":"workspace_edit","expected_revision":revision,
                "edit":{"op":"tab","tab":drag.tab,"layout":layout,"settings":null}});
            let tab = drag.tab;
            match self.connection.client.request_async(request) {
                Ok(ticket) => {
                    if !motion.paths.is_empty() {
                        motion.advance(&mut self.pane_rects);
                        self.drop_motion = Some(motion);
                    }
                    let seen = self.geometry.take().map(|drag| drag.layout).unwrap_or_default();
                    self.pending_drop = Some(PendingDrop {
                        tab, revision, ticket: Some(ticket), seen, dropped, retries: 0, sent: Instant::now(),
                    });
                    self.requests.push((ticket, None));
                }
                Err(e) => {
                    self.cancel_geometry();
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}

/// The layout a move or resize drop sends, with the revision it expects.
/// Changes that landed during the drag (a focus change, another pane's
/// move) stay: the drop is rebased onto them. `None` when one of them
/// touched what the drop changes; the drag then rolls back.
fn commit_layout(
    seen: &TabLayout, dropped: TabLayout, seen_revision: u64, revision: u64, current: Option<&TabLayout>,
) -> Option<(u64, TabLayout)> {
    if seen_revision == revision { return Some((revision, dropped)) }
    let rebased = graffitty_workspace_core::layout_ops::rebase(seen, &dropped, current?).ok()??;
    Some((revision, rebased))
}

/// Retries of a drop the owner refused as stale. Each retry needs a newer
/// layout than the last attempt, so this also bounds a busy owner.
const DROP_RETRIES: u8 = 2;
/// A drop whose reply (or the newer layout a retry waits for) never comes
/// rolls back after this, so the canvas never stays frozen on its preview.
const DROP_REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// A committed move or resize waiting for the owner (`Desktop::pending_drop`).
/// The canvas keeps showing the drop meanwhile.
pub(super) struct PendingDrop {
    pub(super) tab: u64,
    /// The revision the edit in flight expects.
    pub(super) revision: u64,
    /// The edit in flight; `None` while a refused drop waits for the newer layout.
    ticket: Option<u64>,
    /// The layout the drag started from, and the drop made on it.
    seen: TabLayout,
    dropped: TabLayout,
    retries: u8,
    sent: Instant,
}

impl PendingDrop {
    pub(super) fn waits_for(&self, ticket: u64) -> bool {
        self.ticket == Some(ticket)
    }

    /// Whether `current` already carries the whole drop.
    pub(super) fn landed(&self, current: Option<&TabLayout>) -> bool {
        drop_retry(&self.seen, &self.dropped, 0, current) == DropRetry::Landed
    }
}

/// What a drop refused as stale does once a newer layout arrived.
#[derive(Debug, PartialEq)]
enum DropRetry {
    /// The newer layout already carries the drop.
    Landed,
    /// Resend, rebased onto the newer layout.
    Send(TabLayout),
    /// Someone else changed what the drop changes, the tab closed, or the
    /// retries ran out: theirs stands.
    Rollback,
}

fn drop_retry(seen: &TabLayout, dropped: &TabLayout, retries: u8, current: Option<&TabLayout>) -> DropRetry {
    let Some(current) = current else { return DropRetry::Rollback };
    match graffitty_workspace_core::layout_ops::rebase(seen, dropped, current) {
        Ok(Some(layout)) if &layout == current => DropRetry::Landed,
        Ok(Some(layout)) if retries < DROP_RETRIES => DropRetry::Send(layout),
        _ => DropRetry::Rollback,
    }
}

impl Desktop {
    /// The owner refused the drop `ticket`. A stale revision waits for the
    /// newer layout and retries (true); any other refusal rolls back (false).
    pub(super) fn drop_refused(&mut self, ticket: u64, stale: bool) -> bool {
        let Some(pending) = self.pending_drop.as_mut().filter(|p| p.waits_for(ticket)) else { return false };
        if !stale { return false }
        pending.ticket = None;
        true
    }

    /// Each poll: resend a refused drop once the newer layout is here, and
    /// roll back a drop whose reply or newer layout never came.
    pub(super) fn retry_pending_drop(&mut self) -> Result<()> {
        let Some(pending) = &self.pending_drop else { return Ok(()) };
        if let Some(ticket) = pending.ticket {
            if pending.sent.elapsed() < DROP_REPLY_TIMEOUT { return Ok(()) }
            self.connection.client.cancel_request(ticket);
            self.requests.retain(|(id, _)| *id != ticket);
            return self.roll_back_drop();
        }
        if self.state.revision <= pending.revision {
            if pending.sent.elapsed() < DROP_REPLY_TIMEOUT { return Ok(()) }
            return self.roll_back_drop();
        }
        let retry = drop_retry(&pending.seen, &pending.dropped, pending.retries, self.state.layout.tabs.get(&pending.tab));
        let layout = match retry {
            DropRetry::Send(layout) => layout,
            DropRetry::Landed => {
                self.pending_drop = None;
                return self.select(self.tab);
            }
            DropRetry::Rollback => return self.roll_back_drop(),
        };
        let revision = self.state.revision;
        let request = json!({"type":"workspace_edit","expected_revision":revision,
            "edit":{"op":"tab","tab":pending.tab,"layout":layout,"settings":null}});
        let ticket = match self.connection.client.request_async(request) {
            Ok(ticket) => ticket,
            Err(error) => {
                self.roll_back_drop()?;
                return Err(error);
            }
        };
        if let Some(pending) = &mut self.pending_drop {
            pending.ticket = Some(ticket);
            pending.revision = revision;
            pending.retries += 1;
            pending.sent = Instant::now();
        }
        self.requests.push((ticket, None));
        Ok(())
    }

    fn roll_back_drop(&mut self) -> Result<()> {
        self.pending_drop = None;
        self.select(self.tab)
    }
}

/// What a left release does to a pane, resize or divider drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LeftRelease {
    /// Drop or commit at the release point.
    Commit,
    /// Touch canceled the press (long press, pinch, focus loss) and released it
    /// off the window: roll back, as Escape does.
    Abandon,
}

pub(super) fn left_release(position: Point<Pixels>, clicks: usize, macos: bool) -> LeftRelease {
    // AppKit synthesizes a zero-count release on the next hover after a lost up.
    if (macos && clicks == 0) || position == crate::direct_touch::abandoned() {
        LeftRelease::Abandon
    } else {
        LeftRelease::Commit
    }
}

/// What a captured move does to the pan held by `button`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PanMove {
    /// A buttonless sample: AppKit interleaves hover/enter events with a
    /// captured drag. It neither moves nor ends the pan.
    Skip,
    /// A drag sample of the pan's own button.
    Advance,
    /// Another button took over: the pan ends.
    End,
}

pub(super) fn pan_move(button: MouseButton, pressed: Option<MouseButton>) -> PanMove {
    match pressed {
        None => PanMove::Skip,
        Some(pressed) if pressed == button => PanMove::Advance,
        Some(_) => PanMove::End,
    }
}

/// Whether a release ends the pan held by `button`, and if so whether it
/// moves the view to the release point. A lost or canceled release ends the
/// pan where the last drag sample left it.
pub(super) fn pan_release(button: MouseButton, released: MouseButton, release: LeftRelease) -> Option<bool> {
    (released == button).then_some(release == LeftRelease::Commit)
}

/// What a captured move does to a pane, divider or edge drag still tracking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TrackingMove {
    /// A left drag sample: the drag follows the pointer.
    Follow,
    /// A buttonless macOS sample during a pane move. AppKit sends hover
    /// events while the held pane crosses windows; the drag waits, unmoved.
    Keep,
    /// The left button is not driving this drag any more.
    Abandon,
}

pub(super) fn tracking_move(pressed: Option<MouseButton>, macos: bool, moves_pane: bool) -> TrackingMove {
    match pressed {
        Some(MouseButton::Left) => TrackingMove::Follow,
        None if macos && moves_pane => TrackingMove::Keep,
        _ => TrackingMove::Abandon,
    }
}

/// Whether a left press ends a drag that still tracks. A mouse presses its
/// left button again only after releasing it, so that drag's release was
/// lost: a menu, the system or another view took it before the window saw
/// a left drag sample, and the platform reported no lost release. Kept
/// (`TrackingMove::Keep`), the next left drag anywhere, such as a text
/// selection in another pane, would move the untouched pane and drop it.
/// macOS only, where buttonless samples keep a pane move alive.
pub(super) fn press_ends_stale_drag(tracking: bool, button: MouseButton, macos: bool) -> bool {
    macos && tracking && button == MouseButton::Left
}

// Keep tracking a gesture when the pointer crosses an occluding graph, pane, or dock.
pub fn capture(cx: &Context<Desktop>) -> impl IntoElement {
    let ui = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, _, win, cx| {
            // WorkspacePane.resize_cursor stays while a resize leaves its band.
            if let Some(Handle::Size(_, edges)) = ui.upgrade().and_then(|ui| ui.read(cx).geometry.as_ref().map(|d| d.handle.clone())) {
                win.set_window_cursor_style(resize_cursor(edges));
            }
            let press = ui.clone();
            win.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = press.update(cx, |ui, cx| {
                    if e.button == MouseButton::Right {
                        // A menu may have consumed the previous release.
                        ui.right_press = None;
                        if matches!(ui.pan, Some((MouseButton::Right, _))) {
                            ui.pan = None;
                            ui.graph.wire_press = None;
                        }
                    }
                    if e.button == MouseButton::Left {
                        ui.finish_browser_page(LeftRelease::Abandon, cx);
                    }
                    // Before any handler takes the press: a drag whose release
                    // was lost must not follow this new press's motion.
                    let tracking = ui.geometry.as_ref().is_some_and(|drag| drag.end == DragEnd::Tracking);
                    if press_ends_stale_drag(tracking, e.button, cfg!(target_os = "macos")) {
                        ui.abandon_geometry(cx);
                        cx.notify();
                    }
                });
            });
            let motion = ui.clone();
            win.on_mouse_event(move |e: &MouseMoveEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = motion.update(cx, |ui, cx| {
                    if let Some(press) = ui.link_press.as_mut() {
                        press.dragged |= pointer::moved(press.target.at, e.position);
                    }
                    // AppKit interleaves buttonless hover/enter events with a
                    // captured drag. Only real drag samples advance its anchor.
                    // Every pan skips them (`pan_move`), not only a right-button one.
                    if e.pressed_button.is_none() && (ui.right_press.is_some() || ui.pan.is_some()) {
                        return;
                    }
                    ui.move_browser_page(e, cx);
                    pointer::right_press_moved(ui, e.pressed_button, e.position);
                    if let Some((_, start)) = &ui.graph.wire_press {
                        if e.pressed_button == Some(MouseButton::Right) && !pointer::moved(*start, e.position) { return; }
                        ui.graph.wire_press = None;
                    }
                    if let Some((button, last)) = ui.pan.take() {
                        if pan_move(button, e.pressed_button) == PanMove::Advance {
                            let delta = ui.unproject_wall(e.position) - ui.unproject_wall(last);
                            ui.drag_pan(delta, win, cx);
                            ui.pan = Some((button, e.position));
                            cx.notify();
                        }
                    } else if ui.geometry.as_ref().is_some_and(|drag| drag.end == DragEnd::Tracking) {
                        let moves_pane = ui.geometry.as_ref().is_some_and(Drag::moves_pane);
                        let step = tracking_move(e.pressed_button, cfg!(target_os = "macos"), moves_pane);
                        if step == TrackingMove::Follow {
                            let outside = window_drop::outside_source(e.position, win, ui, cx);
                            ui.begin_external_pane_drag(e.position, outside, win);
                            if !ui.update_pane_sessions_drop(e.position, win, cx) {
                                let taken = ui.cross_window_motion(e.position, outside, win, cx);
                                let floating = ui.follow_pane_preview(e.position, taken, win, cx);
                                if taken || floating {
                                    if let Some(drag) = &mut ui.geometry {
                                        drag.hover = None;
                                        drag.pointer = None;
                                        drag.target = None;
                                        drag.rearranged.clear();
                                        drag.incoming.clear();
                                    }
                                } else {
                                    let result = ui.drag_geometry(e.position, false, win);
                                    ui.result(result, cx);
                                    ui.track_tab_hover(e.position, win, cx);
                                }
                            }
                            Desktop::request_redraw(win);
                        } else if step == TrackingMove::Abandon {
                            ui.abandon_geometry(cx);
                        }
                        cx.notify();
                    }
                });
            });
            win.on_mouse_event(move |e: &MouseUpEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let mut check_stale = false;
                let _ = ui.update(cx, |ui, cx| {
                    pointer::right_press_released(ui, e, win, cx);
                    let release = left_release(e.position, e.click_count, cfg!(target_os = "macos"));
                    if e.button == MouseButton::Left {
                        ui.finish_browser_page(release, cx);
                    }
                    if let Some((button, last)) = ui.pan
                        && let Some(commit) = pan_release(button, e.button, release)
                    {
                        ui.pan = None;
                        if ui.graph.wire_press.as_ref().is_none_or(|(_, start)| pointer::moved(*start, e.position)) {
                            ui.graph.wire_press = None;
                            if commit {
                                let delta = ui.unproject_wall(e.position) - ui.unproject_wall(last);
                                ui.drag_pan(delta, win, cx);
                            }
                        }
                        cx.notify();
                    }
                    if ui.geometry.is_some() && e.button == MouseButton::Left {
                        // Checked before any drop: a canceled touch is off the window.
                        if release == LeftRelease::Abandon {
                            ui.abandon_geometry(cx);
                            cx.notify();
                            return;
                        }
                        let outside = window_drop::outside_source(e.position, win, ui, cx);
                        ui.begin_external_pane_drag(e.position, outside, win);
                        let handled = ui.finish_pane_sessions_drop(e.position, win, cx)
                            || ui.cross_window_drop(e.position, outside, win, cx)
                            || ui.detach_pane_drop(e.position, win, cx);
                        // A detach takes ownership of its preview before cleanup.
                        tab_preview::hide(cx);
                        if handled {
                            cx.notify();
                            return;
                        }
                        let result = ui.drag_geometry(e.position, true, win);
                        ui.result(result, cx);
                        cx.notify();
                    } else if e.button == MouseButton::Left {
                        check_stale = true;
                    }
                });
                if check_stale {
                    cx.defer(|cx| window_drop::clear_stale(cx));
                }
            });
        },
    )
    .absolute()
}

impl Drag {
    /// A pane is being moved (WorkspaceView.moving).
    pub fn moves_pane(&self) -> bool {
        matches!(self.handle, Handle::Position(_))
    }

    pub(crate) fn arranged_and_windows(
        &self,
        keys: &[String],
    ) -> (BTreeMap<String, Rect>, Vec<graffitty_workspace_core::tiling::Window>) {
        let orig = self.layout.clone().arrange(self.area);
        let windows = keys
            .iter()
            .filter_map(|k| self.layout.window(k).cloned())
            .collect();
        (orig, windows)
    }
}

/// WorkspaceView.dividers_at's grip: the divider grown 12 canvas units on
/// every side, or, for a finger, 22 screen pixels (less half the divider's
/// own width across it).
pub fn divider_hit(divider: &Divider, scale: f32, touch: bool) -> Rect {
    let [x, y, w, h] = divider.rect;
    let pad = |across: bool, extent: f32| {
        if !touch {
            12.
        } else if across {
            (22. / scale - extent * 0.5).max(0.)
        } else {
            22. / scale
        }
    };
    let horizontal = divider.axis == Axis::Horizontal;
    let (px, py) = (pad(horizontal, w), pad(!horizontal, h));
    [x - px, y - py, w + 2. * px, h + 2. * py]
}

/// WorkspacePane._edge_at as hit bands over a floating pane `size` screen
/// px big, in pane-local screen px; later bands win. Desktop: 7 sheet px
/// sides (6 on top) and a 16 px bottom-right corner, reaching `glow` px
/// further out over a graph selection's glow. Touch (touch_resize_edges):
/// 36 px outside, 8 inside, 22 px corners.
pub(super) fn resize_bands([w, h]: [f32; 2], scale: f32, touch: bool, glow: f32) -> Vec<(Rect, [i8; 2])> {
    if !touch {
        let (side, top, corner, g) = (7. * scale, 6. * scale, 16. * scale, glow);
        return vec![
            ([-g, -g, side + g, h + 2. * g], [-1, 0]),
            ([w - side, -g, side + g, h + 2. * g], [1, 0]),
            ([-g, -g, w + 2. * g, top + g], [0, -1]),
            ([-g, h - side, w + 2. * g, side + g], [0, 1]),
            ([-g, -g, side + g, top + g], [-1, -1]),
            ([w - side, -g, side + g, top + g], [1, -1]),
            ([-g, h - side, side + g, side + g], [-1, 1]),
            ([w - corner, h - corner, corner + g, corner + g], [1, 1]),
        ];
    }
    let out = 36.;
    let (ix, iy) = (8f32.min(w * 0.2), 8f32.min(h * 0.2));
    let (cx, cy) = (22f32.min(w * 0.25), 22f32.min(h * 0.25));
    vec![
        ([-out, -out, out + ix, h + 2. * out], [-1, 0]),
        ([w - ix, -out, out + ix, h + 2. * out], [1, 0]),
        ([-out, -out, w + 2. * out, out + iy], [0, -1]),
        ([-out, h - iy, w + 2. * out, out + iy], [0, 1]),
        ([-out, -out, out + cx, out + cy], [-1, -1]),
        ([w - cx, -out, out + cx, out + cy], [1, -1]),
        ([-out, h - cy, out + cx, out + cy], [-1, 1]),
        ([w - cx, h - cy, out + cx, out + cy], [1, 1]),
    ]
}

/// Leave the top edge and corners to Chromium's presentation exit gesture.
/// Side handles normally extend above the pane, so trim those too.
pub(super) fn reserve_presentation_top(
    pieces: &mut Vec<(Rect, [i8; 2])>, top: f32, height: f32, touch: bool,
) {
    let end = top + graffitty_client_core::chromium_presentation::reserved_top_height(height, touch);
    pieces.retain_mut(|([_, y, _, h], edges)| {
        if edges[1] < 0 { return false; }
        if *y < end {
            *h -= end - *y;
            *y = end;
        }
        *h > 0.
    });
}

/// A floating pane's resize band pieces in its layer at `origin`, front-most
/// last: `resize_bands` carved around the header's buttons.
pub(super) fn band_pieces(origin: [f32; 2], size: [f32; 2], scale: f32, touch: bool, glow: f32, holes: &[Rect]) -> Vec<(Rect, [i8; 2])> {
    resize_bands(size, scale, touch, glow)
        .into_iter()
        .flat_map(|(band, edges)| {
            carve(band, holes).into_iter().map(move |[x, y, w, h]| ([origin[0] + x, origin[1] + y, w, h], edges))
        })
        .collect()
}

impl Desktop {
    /// One element for a floating pane's desktop resize `pieces` (see
    /// `band_pieces`): each band presses `Handle::Size` with its edges.
    pub(super) fn resize_band_element(&self, pieces: Vec<(Rect, [i8; 2])>, key: String, scale: f32, cx: &Context<Self>) -> ResizeBands<Self> {
        let edges: Vec<[i8; 2]> = pieces.iter().map(|(_, edges)| *edges).collect();
        let bands = pieces.into_iter().map(|(rect, edges)| (rect, resize_cursor(edges))).collect();
        ResizeBands::new(bands, cx.entity().downgrade(), std::rc::Rc::new(move |ui: &mut Self, band, e, win, cx| {
            ui.press_geometry(&Handle::Size(key.clone(), edges[band]), e, scale, win, cx);
        }))
    }
}

impl Desktop {
    /// Live carried panes preview inside this target window's canvas, rendered
    /// at this window's canvas projection below `WorkspaceDropPreview` tiling
    /// outlines (`window_drop::hint`).
    pub(super) fn live_carried_panes(
        &self,
        area: [f32; 4],
        (scale, ox, oy): (f32, f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let carry = window_drop::live_carry(window, cx)?;
        let Some(source_entity) = carry.source.upgrade() else {
            window.defer(cx, |_, cx| window_drop::clear_stale(cx));
            return None;
        };
        if source_entity.entity_id() == cx.entity_id() {
            return None;
        }
        let src = source_entity.read(cx);
        if src.geometry.is_none() {
            window.defer(cx, |_, cx| window_drop::clear_stale(cx));
            return None;
        }
        if self.tab != Some(carry.target_tab) {
            return None;
        }
        let sheet_origin = [ox - area[0] * scale, self.tab_bar_height() + oy - area[1] * scale];
        let workspace = mod_panel::Workspace::new(window, scale, sheet_origin, self.tab_bar_height());
        let navigation_zoom = self.deliberate_scale(window, area).max(0.01);
        let header_scale = pane_header::header_scale(scale, navigation_zoom);
        let mut container = div().absolute().inset_0();
        // z = 0: intra-group graph & ownership wires between carried panes.
        if !carry.edges.is_empty() {
            let mut segments: Vec<(Point<Pixels>, Point<Pixels>, bool)> = Vec::new();
            for (from, to, muted) in &carry.edges {
                let (Some(&a), Some(&b)) = (carry.placements.get(from), carry.placements.get(to)) else {
                    continue;
                };
                let center = |[x, y, w, h]: [f32; 4]| {
                    point(
                        px(ox + (x + w * 0.5 - area[0]) * scale),
                        px(oy + (y + h * 0.5 - area[1]) * scale),
                    )
                };
                segments.push((center(a), center(b), *muted));
            }
            if !segments.is_empty() {
                let stroke = (2. * scale).max(1.);
                container = container.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, win, _| {
                            for &(a, b, muted) in &segments {
                                let mut path = gpui::PathBuilder::stroke(px(stroke));
                                path.move_to(bounds.origin + a);
                                path.line_to(bounds.origin + b);
                                if let Ok(path) = path.build() {
                                    let color = if muted {
                                        Rgba { r: 0.50, g: 0.56, b: 0.62, a: 0.75 }
                                    } else {
                                        Rgba { r: 0.54, g: 0.87, b: 0.74, a: 0.90 }
                                    };
                                    win.paint_path(path, color);
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                );
            }
        }
        // z = 1: live carried panes (non-interactive) at target canvas projection.
        let mut keys: Vec<&String> = carry.placements.keys().collect();
        keys.sort_by_key(|k| (*k == &carry.anchor) as u8);
        for key in keys {
            let Some(&[x, y, w, h]) = carry.placements.get(key) else { continue };
            let Some(id) = pane_id::parse(key) else { continue };
            let left = ox + (x - area[0]) * scale;
            let top = oy + (y - area[1]) * scale;
            let width = w * scale;
            let height = h * scale;
            let radius = px(src.pane_radius * scale);
            let meta = pane_meta(&src.metadata, src.geometry.as_ref(), src.arriving.as_ref(), id);
            let title = src.pane_caption(meta, &key).into_owned();
            let mut pane = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .rounded(radius)
                        .bg(src.pane_fill)
                        .border_1()
                        .border_color(rgb(0x384151))
                .overflow_hidden()
                .flex()
                .flex_col();
            if id < pane_id::CHROMIUM_BASE {
                if let Some(frame) = held_frame(
                    &src.frames,
                    &src.tab_previews,
                    carried_frame(src.geometry.as_ref(), src.arriving.as_ref(), id),
                    id,
                ) {
                    let cell = src.cell(id);
                    let shift_rows = src.mirrors.get(&id).map_or(0., |m| m.scroll - m.scroll.ceil());
                    let insets = meta["content_insets"].as_array();
                    let inset = |i: usize, default: f64| {
                        px(insets
                            .and_then(|a| a.get(i))
                            .and_then(Value::as_f64)
                            .unwrap_or(default) as f32
                            * scale)
                    };
                    let layout_inset = |i: usize, fallback| inset(i, fallback) - px(1.);
                    let origin = point(
                        px(left) + inset(0, 12.),
                        px(self.tab_bar_height() + top) + inset(1, 38.),
                    );
                    let (look, _) = terminal::Look::new(src.settings.settings.terminal.as_ref());
                    let cell_decorations = src
                        .terminal_decorations
                        .get(&id)
                        .cloned()
                        .or_else(|| self.terminal_decorations.get(&id).cloned());
                    pane = pane.child(
                        div()
                            .absolute()
                            .left(layout_inset(0, 12.))
                            .top(layout_inset(1, 38.))
                            .right(layout_inset(2, 12.))
                            .bottom(layout_inset(3, 12.))
                            .overflow_hidden()
                            .child(terminal::surface_with_decorations(
                                workspace,
                                origin,
                                shift_rows,
                                frame,
                                effects::Paint::default(),
                                src.graphics.layers.get(&id).cloned(),
                                None,
                                cell,
                                None,
                                src.pane_fill,
                                None,
                                meta["font_metrics"]["baseline"].as_f64().map(|b| b as f32),
                                meta["font_metrics"]["thickness"].as_f64().unwrap_or(1.) as f32,
                                src.fonts.clone(),
                                scale,
                                false,
                                look,
                                cell_decorations,
                            )),
                    );
                }
            } else {
                let presenting = src.is_browser_presenting(id);
                let (header_h, bar_h) = graffitty_client_core::chromium_presentation::effective_chrome_heights(
                    presenting,
                    pane_header::HEIGHT,
                    src.browser_chrome_height(id),
                );
                let chrome_h = (header_h + bar_h) * scale;
                let inset = graffitty_client_core::chromium_presentation::effective_page_inset(presenting, PAGE_INSET) * scale;
                let clip = (
                    Bounds::new(point(px(left), px(self.tab_bar_height() + top)), size(px(width), px(height))),
                    radius,
                );
                let url = meta["state"]["url"].as_str().unwrap_or_default().to_owned();
                if !presenting {
                    pane = pane
                        .child(div().h(px(pane_header::HEIGHT * scale)))
                        .child(
                            div()
                                .h(px((src.browser_chrome_height(id) * scale).max(0.)))
                                .px(px(8. * scale))
                                .flex()
                                .items_center()
                                .text_size(px((11. * scale).clamp(8., 15.)))
                                .text_color(rgb(0x9fb0c4))
                                .overflow_hidden()
                                .child(url),
                        );
                }
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                let gpu = src.gpu.preview_picture(id, clip);
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let _ = clip;
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                let gpu: Option<(f32, f32, AnyElement)> = None;
                let picture = gpu.map(|(_, _, el)| el).or_else(|| {
                    src.browsers.get(&id).map(|image| match image {
                        video::Picture::Png(image) => img(image.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .into_any_element(),
                        video::Picture::Decoded { image, .. } => {
                            let image = image.clone();
                            canvas(
                                |_, _, _| (),
                                move |rect, _, win, _| {
                                    let _ = win.paint_image(rect, rect, Default::default(), image.clone(), 0, false);
                                },
                            )
                            .size_full()
                            .into_any_element()
                        }
                    })
                });
                if let Some(picture) = picture {
                    pane = pane.child(
                        div()
                            .flex_1()
                            .w(px((width - 2. * inset).max(1.)))
                            .h(px((height - chrome_h).max(1.)))
                            .ml(px((inset - 1.).max(0.)))
                            .overflow_hidden()
                            .child(picture),
                    );
                }
            }
            // Non-interactive pane header title matching target header scale.
                let header_h = (pane_header::HEIGHT * scale).max(12.);
                pane = pane.child(
                    div()
                        .absolute()
                        .left(px(8. * scale))
                        .top(px(0.))
                        .right(px(8. * scale))
                        .h(px(header_h))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .text_size(px((12. * header_scale).clamp(9., 18.)))
                        .text_color(rgb(0xd7e3ea))
                        .child(title),
                );
            
            container = container.child(pane);
        }
        Some(container)
    }

    /// TerminalApplication.update_drag's FLOATING mode: a pane carried out of
    /// every window brings its preview along (desktop windows only).
    fn follow_pane_preview(&mut self, position: Point<Pixels>, taken: bool, win: &Window, cx: &mut Context<Self>) -> bool {
        let outside = !Bounds::new(Point::default(), win.viewport_size()).contains(&position);
        let key = self.geometry.as_ref().and_then(|d| match &d.handle {
            Handle::Position(key) if d.changed && d.origin_session == self.workspace
                && pane_window_target(outside, d.detach && self.tab == Some(d.tab) && self.on_canvas(position, win),
                    self.touch.enabled, self.monitor.is_some()) => Some(key.clone()),
            _ => None,
        });
        let Some(key) = key.filter(|_| !taken) else {
            tab_preview::hide(cx);
            return false;
        };
        // TabDragPreview.configure: a pane is held 20 x 16 pt into its tab.
        let [x, y] = tab_preview::CHIP_ORIGIN;
        let viewport = win.viewport_size();
        let window = [f32::from(viewport.width), f32::from(viewport.height)];
        if let Some(preview) = self.pane_preview(&key, window) {
            tab_preview::follow(point(px(x + 20.), px(y + 16.)), 1. / win.logical_units_per_point(), || preview, cx);
        }
        true
    }

    /// WorkspacePane._edge_at: while the graph is edited, the focused pane's
    /// selection glow (scene-core `workspace_outline::whole_glow_width`, the
    /// StyleBoxFlat shadow size) also resizes it. Screen px at `scale`.
    pub(super) fn resize_glow(&self, id: u64, scale: f32, window: &Window) -> f32 {
        if self.pane != Some(id) || !self.graph_editable(window) {
            return 0.;
        }
        let key = pane_id::address(id);
        // GraphWorkspaceTools.selection: the selected nodes, else the focused node.
        let selected = match self.graph.selected_reroutes.as_ref().filter(|(tab, ids)| Some(*tab) == self.tab && !ids.is_empty()) {
            Some((_, ids)) => ids.contains(&key),
            None => self.connection.client.graph().is_some_and(|g| g.nodes.iter().any(|n| n.node == key)),
        };
        if selected { workspace_outline::whole_glow_width(scale) } else { 0. }
    }
}

/// WorkspacePane.resize_cursor for a band's edges.
pub(super) fn resize_cursor(edges: [i8; 2]) -> CursorStyle {
    match edges {
        [0, _] => CursorStyle::ResizeUpDown,
        [_, 0] => CursorStyle::ResizeLeftRight,
        [x, y] if x == y => CursorStyle::ResizeUpLeftDownRight,
        _ => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// WorkspacePane._resize_rect: the dragged edges follow the pointer; a
/// left or top edge keeps the opposite one fixed. At least 320 x 200.
fn resize_rect(start: Rect, edges: [i8; 2], delta: [f32; 2]) -> Rect {
    let mut rect = start;
    for (axis, min) in [(0, 320.), (1, 200.)] {
        let end = start[axis] + start[axis + 2];
        if edges[axis] < 0 {
            rect[axis] = (start[axis] + delta[axis]).min(end - min);
            rect[axis + 2] = end - rect[axis];
        } else if edges[axis] > 0 {
            rect[axis + 2] = (start[axis + 2] + delta[axis]).max(min);
        }
    }
    rect
}

/// `rect` without the parts under `holes`, as up to four pieces per hole.
pub fn carve(rect: Rect, holes: &[Rect]) -> Vec<Rect> {
    let mut pieces = vec![rect];
    for &[hx, hy, hw, hh] in holes {
        pieces = pieces.into_iter().flat_map(|[x, y, w, h]| {
            let (right, bottom, hole_right, hole_bottom) = (x + w, y + h, hx + hw, hy + hh);
            if hx >= right || hole_right <= x || hy >= bottom || hole_bottom <= y {
                return vec![[x, y, w, h]];
            }
            let (top, low) = (hy.max(y), hole_bottom.min(bottom));
            let (left, end) = (hx.max(x), hole_right.min(right));
            [[x, y, w, top - y], [x, low, w, bottom - low], [x, top, left - x, low - top], [end, top, right - end, low - top]]
                .into_iter().filter(|p| p[2] > 0. && p[3] > 0.).collect()
        }).collect();
    }
    pieces
}

/// Where a column and a row grip overlap, WorkspaceView.divider_cursor
/// shows a diagonal: ↘↖ over the panes up-left and down-right of the
/// crossing, ↗↙ over the other two. Returns each quarter of the overlap,
/// whether it is ↘↖, and the column divider a press there drags.
pub fn divider_crossings(dividers: &[Divider], scale: f32, touch: bool) -> Vec<(Rect, bool, Divider)> {
    let mut pieces = Vec::new();
    for column in dividers.iter().filter(|d| d.axis == Axis::Horizontal) {
        for row in dividers.iter().filter(|d| d.axis != Axis::Horizontal) {
            let (a, b) = (divider_hit(column, scale, touch), divider_hit(row, scale, touch));
            let (left, top) = (a[0].max(b[0]), a[1].max(b[1]));
            let (right, bottom) = ((a[0] + a[2]).min(b[0] + b[2]), (a[1] + a[3]).min(b[1] + b[3]));
            if right <= left || bottom <= top {
                continue;
            }
            let cx = (column.rect[0] + column.rect[2] * 0.5).clamp(left, right);
            let cy = (row.rect[1] + row.rect[3] * 0.5).clamp(top, bottom);
            for (x0, x1, y0, y1, nwse) in [
                (left, cx, top, cy, true),
                (cx, right, cy, bottom, true),
                (cx, right, top, cy, false),
                (left, cx, cy, bottom, false),
            ] {
                if x1 > x0 && y1 > y0 {
                    pieces.push(([x0, y0, x1 - x0, y1 - y0], nwse, column.clone()));
                }
            }
        }
    }
    pieces
}

#[cfg(test)]
mod pan_tests {
    use super::{LeftRelease, PanMove, pan_move, pan_release};
    use gpui::MouseButton;

    #[test]
    fn page_and_pane_drags_abandon_a_lost_release_but_keep_real_off_strip_drops() {
        let outside = gpui::point(gpui::px(110.), gpui::px(170.));
        assert_eq!(super::left_release(outside, 0, true), LeftRelease::Abandon);
        assert_eq!(super::left_release(outside, 1, true), LeftRelease::Commit);
        assert_eq!(super::left_release(outside, 0, false), LeftRelease::Commit);
        assert_eq!(super::left_release(crate::direct_touch::abandoned(), 1, false), LeftRelease::Abandon);
    }

    /// Replays captured moves and one release against a pan, as `capture`
    /// does: returns the drag samples applied, whether the pan survived the
    /// moves, and whether the release moved the view.
    fn replay(button: MouseButton, moves: &[Option<MouseButton>], release: Option<(MouseButton, LeftRelease)>) -> (usize, bool, Option<bool>) {
        let mut held = true;
        let mut applied = 0;
        for &pressed in moves {
            if !held { break; }
            match pan_move(button, pressed) {
                PanMove::Skip => {}
                PanMove::Advance => applied += 1,
                PanMove::End => held = false,
            }
        }
        let released = release.filter(|_| held).and_then(|(up, release)| pan_release(button, up, release));
        (applied, held, released)
    }

    #[test]
    fn buttonless_hover_samples_never_end_a_middle_or_right_pan() {
        for button in [MouseButton::Middle, MouseButton::Right] {
            // AppKit interleaves hover/enter events during a long captured drag.
            let moves = [Some(button), None, Some(button), None, None, Some(button)];
            let (applied, held, released) = replay(button, &moves, Some((button, LeftRelease::Commit)));
            assert_eq!((applied, held), (3, true), "{button:?} pan keeps following the pointer");
            assert_eq!(released, Some(true), "{button:?} release lands at the release point");
        }
    }

    #[test]
    fn only_the_pans_own_release_ends_it_and_a_canceled_release_does_not_move() {
        let button = MouseButton::Middle;
        // Another button's release leaves the pan running.
        assert_eq!(pan_release(button, MouseButton::Right, LeftRelease::Commit), None);
        assert_eq!(pan_release(button, MouseButton::Left, LeftRelease::Commit), None);
        // A lost (AppKit click_count 0) or touch-canceled release ends it in place.
        assert_eq!(replay(button, &[Some(button), None], Some((button, LeftRelease::Abandon))), (1, true, Some(false)));
    }

    #[test]
    fn another_button_taking_over_ends_the_pan() {
        let (applied, held, released) = replay(
            MouseButton::Middle,
            &[Some(MouseButton::Middle), Some(MouseButton::Left), Some(MouseButton::Middle)],
            Some((MouseButton::Middle, LeftRelease::Commit)),
        );
        assert_eq!((applied, held, released), (1, false, None));
        // A touch pan on a phone follows its own (left) samples the same way.
        assert_eq!(pan_move(MouseButton::Left, Some(MouseButton::Left)), PanMove::Advance);
        assert_eq!(pan_move(MouseButton::Left, None), PanMove::Skip);
    }
}

#[cfg(test)]
mod stale_drag_tests {
    use super::{TrackingMove, press_ends_stale_drag, tracking_move};
    use gpui::MouseButton;

    /// A captured input the window sees.
    #[derive(Clone, Copy)]
    enum Input {
        Move(Option<MouseButton>),
        Press(MouseButton),
    }

    /// Replays `inputs` against a pane move started by a header press, as
    /// `capture` routes them: the drag samples the pane followed, and whether
    /// the drag still tracks at the end.
    fn replay(macos: bool, inputs: &[Input]) -> (usize, bool) {
        let mut tracking = true;
        let mut followed = 0;
        for &input in inputs {
            match input {
                Input::Press(button) => tracking &= !press_ends_stale_drag(tracking, button, macos),
                Input::Move(pressed) if tracking => match tracking_move(pressed, macos, true) {
                    TrackingMove::Follow => followed += 1,
                    TrackingMove::Keep => {}
                    TrackingMove::Abandon => tracking = false,
                },
                Input::Move(_) => {}
            }
        }
        (followed, tracking)
    }

    /// ID557: the header press's release never arrived. Hover leaves the pane
    /// where it is, and a later left press elsewhere (a text selection)
    /// abandons the drag first, so its drag samples never move the pane.
    #[test]
    fn a_lost_release_never_lets_a_later_left_drag_move_the_untouched_pane() {
        use Input::{Move, Press};
        let left = Some(MouseButton::Left);
        let hover = [Move(None), Move(None), Move(None)];
        assert_eq!(replay(true, &hover), (0, true), "passive hover keeps the drag but never moves the pane");
        let selection = [Move(None), Press(MouseButton::Left), Move(left), Move(left), Move(left)];
        assert_eq!(replay(true, &selection), (0, false), "the new press ends the stale drag before it can follow");
    }

    /// A real held move still follows across AppKit's buttonless hover
    /// samples, and other buttons never end it.
    #[test]
    fn a_held_pane_move_follows_across_hover_and_other_buttons() {
        use Input::{Move, Press};
        let left = Some(MouseButton::Left);
        let held = [Move(left), Move(None), Move(left), Press(MouseButton::Right), Press(MouseButton::Middle), Move(left)];
        assert_eq!(replay(true, &held), (3, true));
        assert!(!press_ends_stale_drag(false, MouseButton::Left, true), "no drag tracking: a press starts as usual");
        assert!(!press_ends_stale_drag(true, MouseButton::Left, false), "other platforms keep their own handling");
    }

    /// Divider and edge drags, and every drag off macOS, end on a
    /// buttonless sample or another button's drag sample, as before.
    #[test]
    fn non_pane_drags_and_other_platforms_end_on_a_buttonless_sample() {
        assert_eq!(tracking_move(None, true, false), TrackingMove::Abandon);
        assert_eq!(tracking_move(None, false, true), TrackingMove::Abandon);
        assert_eq!(tracking_move(Some(MouseButton::Right), true, true), TrackingMove::Abandon);
        assert_eq!(tracking_move(Some(MouseButton::Left), false, false), TrackingMove::Follow);
    }
}

#[cfg(test)]
mod reachable_tests {
    use super::reachable_x;

    #[test]
    fn a_dragged_pane_keeps_80_px_of_its_handle_in_view() {
        // 600 wide: a 420 px handle. Left edge: 80 px of it stay right of 0.
        assert_eq!(reachable_x(-1000., 600., 0., 1000.), 80. - 420.);
        // Right edge: 80 px stay left of 1000.
        assert_eq!(reachable_x(5000., 600., 0., 1000.), 920.);
        assert_eq!(reachable_x(300., 600., 0., 1000.), 300.);
        // A narrow pane's whole handle is the grab.
        assert_eq!(reachable_x(-50., 230., 0., 1000.), 0.);
    }
}

#[cfg(test)]
mod resize_tests {
    use super::{band_pieces, carve, resize_bands, resize_rect};

    #[test]
    fn presentation_reserves_top_and_corners_but_keeps_side_and_bottom_handles() {
        for touch in [true, false] {
            let mut pieces = band_pieces([40., 70.], [400., 300.], 1., touch, 9., &[]);
            super::reserve_presentation_top(&mut pieces, 70., 300., touch);
            let reserved = graffitty_client_core::chromium_presentation::reserved_top_height(300., touch);
            assert!(pieces.iter().all(|(rect, edge)| edge[1] >= 0 && rect[1] >= 70. + reserved));
            for edge in [[-1, 0], [1, 0], [0, 1], [-1, 1], [1, 1]] {
                assert!(pieces.iter().any(|(_, e)| e == &edge));
            }
            // Small panes clamp the reserved band consistently with client-core.
            let mut small = band_pieces([40., 70.], [200., 80.], 1., touch, 0., &[]);
            super::reserve_presentation_top(&mut small, 70., 80., touch);
            let small_reserved = graffitty_client_core::chromium_presentation::reserved_top_height(80., touch);
            assert!(small.iter().all(|(rect, edge)| edge[1] >= 0 && rect[1] >= 70. + small_reserved));
            assert!(small.iter().any(|(_, e)| e == &[-1, 0]));
        }
        // Tiled divider grips carved by the same reserved band leave the top 56pt + upper corners clear.
        let band = [40., 70., 400., graffitty_client_core::chromium_presentation::reserved_top_height(300., true)];
        let left_divider = [20., 40., 44., 340.];
        let carved = carve(left_divider, &[band]);
        assert!(carved.iter().all(|&[x, y, w, h]| {
            x + w <= band[0] || x >= band[0] + band[2] || y + h <= band[1] || y >= band[1] + band[3]
        }));
    }

    #[test]
    fn band_pieces_keep_each_divs_rect_and_paint_order() {
        let holes = [[300., 0., 24., 6.]];
        for (touch, glow) in [(false, 0.), (false, 9.), (true, 0.)] {
            let pieces = band_pieces([12.5, 40.25], [400., 300.], 0.18, touch, glow, &holes);
            // The loop the band divs were built from, in the same order.
            let mut expected = Vec::new();
            for (band, edges) in resize_bands([400., 300.], 0.18, touch, glow) {
                for [bx, by, bw, bh] in carve(band, &holes) {
                    expected.push(([12.5 + bx, 40.25 + by, bw, bh], edges));
                }
            }
            assert_eq!(pieces, expected);
        }
        // A header button splits the top band and the top corners around it.
        assert!(band_pieces([0., 0.], [400., 300.], 1., false, 0., &holes).len() > 8);
    }

    #[test]
    fn every_edge_resizes_down_to_320_by_200() {
        let start = [100., 50., 600., 400.];
        assert_eq!(resize_rect(start, [1, 1], [40., -20.]), [100., 50., 640., 380.]);
        // A left or top edge moves the origin and keeps the far edge.
        assert_eq!(resize_rect(start, [-1, -1], [-30., 10.]), [70., 60., 630., 390.]);
        assert_eq!(resize_rect(start, [-1, 0], [500., 0.]), [380., 50., 320., 400.]);
        assert_eq!(resize_rect(start, [0, 1], [0., -900.]), [100., 50., 600., 200.]);
    }

    fn hit(bands: &[([f32; 4], [i8; 2])], [x, y]: [f32; 2]) -> [i8; 2] {
        bands.iter().rev()
            .find(|([bx, by, bw, bh], _)| x >= *bx && x < bx + bw && y >= *by && y < by + bh)
            .map_or([0, 0], |(_, edges)| *edges)
    }

    #[test]
    fn bands_match_references_edge_at() {
        let desk = resize_bands([400., 300.], 1., false, 0.);
        assert_eq!(hit(&desk, [3., 150.]), [-1, 0]);
        assert_eq!(hit(&desk, [200., 2.]), [0, -1]);
        assert_eq!(hit(&desk, [390., 290.]), [1, 1]);
        assert_eq!(hit(&desk, [3., 2.]), [-1, -1]);
        assert_eq!(hit(&desk, [200., 150.]), [0, 0]);
        let glow = resize_bands([400., 300.], 1., false, 9.);
        assert_eq!(hit(&glow, [-5., 150.]), [-1, 0], "the selection glow resizes");
        assert_eq!(hit(&glow, [405., 305.]), [1, 1]);
        assert_eq!(hit(&desk, [-5., 150.]), [0, 0]);
        let touch = resize_bands([400., 300.], 1., true, 0.);
        assert_eq!(hit(&touch, [-30., 150.]), [-1, 0]);
        assert_eq!(hit(&touch, [415., 310.]), [1, 1]);
        assert_eq!(hit(&touch, [200., 295.]), [0, 1]);
        assert_eq!(hit(&touch, [200., 150.]), [0, 0]);
    }

    #[test]
    fn touch_and_mouse_bands_preserve_screen_bounds_across_scales_glow_and_tiny_panes() {
        let all_dirs: [[i8; 2]; 8] = [[-1, 0], [1, 0], [0, -1], [0, 1], [-1, -1], [1, -1], [-1, 1], [1, 1]];
        let cardinals: [[i8; 2]; 4] = [[-1, 0], [1, 0], [0, -1], [0, 1]];
        for scale in [0.25_f32, 0.5, 1.0, 2.0] {
            let size = [400. * scale, 300. * scale];
            let touch = resize_bands(size, scale, true, 0.);
            for dir in all_dirs {
                let edge = [size[0] * (1. + f32::from(dir[0])) * 0.5, size[1] * (1. + f32::from(dir[1])) * 0.5];
                assert_eq!(
                    hit(&touch, [edge[0] + f32::from(dir[0]) * 30., edge[1] + f32::from(dir[1]) * 30.]),
                    dir,
                    "scale {scale} dir {dir:?}: outer 30 screen px must hit",
                );
                assert_eq!(
                    hit(&touch, [edge[0] + f32::from(dir[0]) * 37., edge[1] + f32::from(dir[1]) * 37.]),
                    [0, 0],
                    "scale {scale} dir {dir:?}: outer 37 screen px must miss",
                );
                assert_eq!(
                    hit(&touch, [edge[0] - f32::from(dir[0]) * 5., edge[1] - f32::from(dir[1]) * 5.]),
                    dir,
                    "scale {scale} dir {dir:?}: inner 5 screen px must hit",
                );
            }
            for dir in cardinals {
                let edge = [size[0] * (1. + f32::from(dir[0])) * 0.5, size[1] * (1. + f32::from(dir[1])) * 0.5];
                assert_eq!(
                    hit(&touch, [edge[0] - f32::from(dir[0]) * 9., edge[1] - f32::from(dir[1]) * 9.]),
                    [0, 0],
                    "scale {scale} dir {dir:?}: 9 screen px inside belongs to content",
                );
            }
            assert_eq!(hit(&touch, [size[0] * 0.5, size[1] * 0.5]), [0, 0]);

            // Mouse never acquires the touch-only exterior band, and keeps scaled side/corner grips.
            let mouse = resize_bands(size, scale, false, 0.);
            for dir in cardinals {
                let edge = [size[0] * (1. + f32::from(dir[0])) * 0.5, size[1] * (1. + f32::from(dir[1])) * 0.5];
                assert_eq!(
                    hit(&mouse, [edge[0] + f32::from(dir[0]) * 30., edge[1] + f32::from(dir[1]) * 30.]),
                    [0, 0],
                );
            }
            assert_eq!(hit(&mouse, [3. * scale, 100. * scale]), [-1, 0]);
            assert_eq!(hit(&mouse, [size[0] - 10. * scale, size[1] - 10. * scale]), [1, 1]);
        }

        // Tiny pane interior stays interactive.
        let tiny = resize_bands([30., 20.], 1., true, 0.);
        assert_eq!(hit(&tiny, [15., 10.]), [0, 0]);

        // Focused graph selection glow extends mouse resize handles on all 8 directions, bounded by glow width.
        let scale = 1.2_f32;
        let size = [400. * scale, 300. * scale];
        let glow = graffitty_scene_core::workspace_outline::whole_glow_width(scale);
        let glowing = resize_bands(size, scale, false, glow);
        let plain = resize_bands(size, scale, false, 0.);
        for dir in all_dirs {
            let edge = [size[0] * (1. + f32::from(dir[0])) * 0.5, size[1] * (1. + f32::from(dir[1])) * 0.5];
            let inside_glow = [edge[0] + f32::from(dir[0]) * 8. * scale, edge[1] + f32::from(dir[1]) * 8. * scale];
            let outside_glow = [edge[0] + f32::from(dir[0]) * 12. * scale, edge[1] + f32::from(dir[1]) * 12. * scale];
            assert_eq!(hit(&glowing, inside_glow), dir, "glow accepts mouse drag on {dir:?}");
            assert_eq!(hit(&glowing, outside_glow), [0, 0], "canvas beyond glow stays free on {dir:?}");
            assert_eq!(hit(&plain, inside_glow), [0, 0], "without glow, exterior stays free on {dir:?}");
        }
    }

    #[test]
    fn presentation_top_strip_scales_at_2x_zoom_and_keeps_neighbor_divider_side() {
        use graffitty_client_core::chromium_presentation::reserved_top_height;
        use graffitty_workspace_core::tiling::{Axis, Divider};

        // At 2x zoom a 400x300 pane is 800x600 screen px; 56 screen pt == 28 pane units.
        let origin = [100., 100.];
        let size = [800., 600.];
        let full = band_pieces(origin, size, 2., true, 0., &[]);
        assert_eq!(hit(&full, [origin[0] - 10., origin[1] + 40.]), [-1, 0]);

        let mut presenting = full.clone();
        super::reserve_presentation_top(&mut presenting, origin[1], size[1], true);
        assert_eq!(hit(&presenting, [origin[0] - 10., origin[1] + 40.]), [0, 0], "within 56 screen pt");
        assert_eq!(hit(&presenting, [origin[0] - 10., origin[1] + 80.]), [-1, 0], "below 56 screen pt");
        assert_eq!(hit(&presenting, [origin[0] + 400., origin[1] + 620.]), [0, 1]);
        assert_eq!(hit(&presenting, [origin[0] + 820., origin[1] + 620.]), [1, 1]);
        // Leaving presentation restores the upper side grip.
        assert_eq!(hit(&full, [origin[0] - 10., origin[1] + 40.]), [-1, 0]);

        // Tiled divider between neighbor t1 (0..496) and presenting t2 (504..1000).
        let divider = Divider {
            path: Vec::new(),
            index: 0,
            rect: [496., 0., 8., 600.],
            area: [0., 0., 1000., 600.],
            gap: 8.,
            axis: Axis::Horizontal,
        };
        let contains = |rects: &[[f32; 4]], [x, y]: [f32; 2]| {
            rects.iter().any(|[rx, ry, rw, rh]| x >= *rx && x < rx + rw && y >= *ry && y < ry + rh)
        };
        for touch in [true, false] {
            let grip = super::divider_hit(&divider, 1., touch);
            let band = [504., 0., 496., reserved_top_height(600., touch)];
            let carved = carve(grip, &[band]);
            let t2_top = [510., 10.];
            let t2_lower = [510., 120.];
            let t1_top = [490., 10.];
            assert!(contains(&[grip], t2_top), "touch={touch}: grip reaches t2 top outside presentation");
            assert!(!contains(&carved, t2_top), "touch={touch}: presenting t2 top strip excludes divider grip");
            assert!(contains(&carved, t2_lower), "touch={touch}: below strip divider grip stays active");
            assert!(contains(&carved, t1_top), "touch={touch}: neighboring tile keeps its side of the grip");
        }
    }
}

#[cfg(test)]
mod divider_grip_tests {
    use super::{carve, divider_crossings, divider_hit};

    #[test]
    fn pane_headers_cut_holes_in_a_divider_grip() {
        let grip = [90., 0., 30., 200.];
        // A header over the grip's top: the grip keeps its sides and the rest.
        let pieces = carve(grip, &[[100., 4., 10., 10.]]);
        assert_eq!(pieces, vec![[90., 0., 30., 4.], [90., 14., 30., 186.], [90., 4., 10., 10.], [110., 4., 10., 10.]]);
        assert_eq!(carve(grip, &[[0., 0., 10., 10.]]), vec![grip], "A header elsewhere leaves the grip whole");
        assert!(carve(grip, &[[80., -5., 50., 300.]]).is_empty(), "A grip fully under headers is gone");
    }
    use graffitty_workspace_core::tiling::{Axis, Divider};

    fn divider(axis: Axis, rect: [f32; 4]) -> Divider {
        Divider { path: Vec::new(), index: 0, rect, area: [0., 0., 200., 200.], gap: 8., axis }
    }

    #[test]
    fn grips_grow_like_reference() {
        let column = divider(Axis::Horizontal, [96., 0., 8., 200.]);
        assert_eq!(divider_hit(&column, 1., false), [84., -12., 32., 224.]);
        // A finger: 22 screen px at half zoom is 44 units, less half of 8 across.
        assert_eq!(divider_hit(&column, 0.5, true), [56., -44., 88., 288.]);
    }

    #[test]
    fn touch_divider_grips_stay_screen_sized_across_zooms_and_mouse_stays_bounded() {
        let column = divider(Axis::Horizontal, [496., 0., 8., 600.]);
        let contains = |[rx, ry, rw, rh]: [f32; 4], [x, y]: [f32; 2]| {
            x >= rx && x < rx + rw && y >= ry && y < ry + rh
        };
        let middle = [500., 300.];
        for zoom in [0.25_f32, 0.5, 1.0, 2.0] {
            let touch = divider_hit(&column, zoom, true);
            for side in [-1.0_f32, 1.0] {
                assert!(
                    contains(touch, [middle[0] + side * 20. / zoom, middle[1]]),
                    "zoom {zoom} side {side}: 20 screen px from center must hit",
                );
                assert!(
                    !contains(touch, [middle[0] + side * 24. / zoom, middle[1]]),
                    "zoom {zoom} side {side}: 24 screen px from center must miss",
                );
            }
        }
        let mouse = divider_hit(&column, 1., false);
        assert!(contains(mouse, [middle[0] + 10., middle[1]]));
        assert!(!contains(mouse, [middle[0] + 20., middle[1]]));
    }

    #[test]
    fn crossings_split_into_diagonal_quarters() {
        let column = divider(Axis::Horizontal, [96., 0., 8., 200.]);
        let row = divider(Axis::Vertical, [0., 96., 200., 8.]);
        let pieces = divider_crossings(&[column, row], 1., false);
        assert_eq!(pieces.len(), 4);
        assert_eq!((pieces[0].0, pieces[0].1), ([84., 84., 16., 16.], true));
        assert_eq!((pieces[2].0, pieces[2].1), ([100., 84., 16., 16.], false));
    }
}

fn split_destination(reply: &Value, pane: &str, original: u64) -> Option<u64> {
    if reply["pane"].as_str() != Some(pane) || reply["previous_tab"].as_u64() != Some(original) {
        return None;
    }
    reply["tab"].as_u64().filter(|&tab| tab != original)
}

fn source_transfer_group(
    layout: &TabLayout, key: &str, mut edges: Vec<Value>, metadata: &BTreeMap<u64, Value>,
) -> Vec<String> {
    let windows = &layout.windows;
    for window in windows {
        if let Some(meta) = pane_id::parse(&window.key).and_then(|id| metadata.get(&id)) {
            for parent in ["owner", "filetree_owner", "spawned_by"] {
                if let Some(id) = meta[parent].as_u64() {
                    // Detached browsers may share an owner outside this tab.
                    if parent == "owner" && layout.window(&pane_id::address(id)).is_none() {
                        continue;
                    }
                    edges.push(json!({"from":pane_id::address(id),"to":window.key}));
                }
            }
        }
    }
    let group = graffitty_workspace_core::graph::connected_component(key, &edges);
    // The receiver places the first pane at the grab point.
    std::iter::once(key.to_owned()).chain(
        windows.iter().filter(|w| w.key != key && group.contains(&w.key)).map(|w| w.key.clone())
    ).collect()
}

fn carries_only(layout: &TabLayout, carried: &[String]) -> bool {
    layout.windows.len() == carried.len() && carried.iter().all(|key| layout.window(key).is_some())
}

/// Whether a pane-as-tab drop must switch back to `origin`: the window will
/// end on another session once its last pending preview switch (`pending`)
/// lands, or already shows one. A pending switch to the origin is enough.
fn origin_switch_needed(workspace: &str, pending: Option<&str>, origin: &str) -> bool {
    pending.unwrap_or(workspace) != origin
}

/// Whether a pane-as-tab drop may act on `origin`: shown with its topology,
/// and every preview switch arrived (`Desktop::pane_drop_origin_ready`).
fn origin_settled(workspace: &str, origin: &str, topology_ready: bool, switches_pending: bool) -> bool {
    workspace == origin && topology_ready && !switches_pending
}

/// How a whole tab dropped on a Sessions row leaves its origin.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TabDropRoute {
    /// The window shows the origin: it releases the tab's panes first.
    FromShownOrigin,
    /// The window previews another session: the transfer names its source
    /// and the window stays where it is.
    Beside,
}

/// The route for a drop of `tab` from `origin` while `shown` is on screen.
/// None when nothing should move: no session is shown, or the shown state
/// says the tab is no longer in the origin (`shown_has_tab` while it shows
/// the origin) or is already in the shown session. Tab IDs are unique on a
/// server; the server checks the origin still holds the tab either way.
fn tab_drop_route(shown: &str, origin: &str, shown_has_tab: bool) -> Option<TabDropRoute> {
    if shown.is_empty() || origin.is_empty() {
        return None;
    }
    match (shown == origin, shown_has_tab) {
        (true, true) => Some(TabDropRoute::FromShownOrigin),
        (false, false) => Some(TabDropRoute::Beside),
        _ => None,
    }
}

/// Whether a tab drop may decide its route: no preview switch in flight and
/// the shown session's topology in.
fn tab_drop_settled(switches_pending: bool, topology_ready: bool) -> bool {
    !switches_pending && topology_ready
}

/// The whole-tab `session_transfer` from `origin` (the server's explicit
/// `source`), into `destination` or a fresh session.
fn tab_transfer_request(tab: u64, origin: &str, destination: Option<&str>) -> Value {
    let mut request = json!({"type":"session_transfer","tab":tab,"source":origin});
    if let Some(destination) = destination {
        request["destination"] = json!(destination);
    }
    request
}

/// What the window does once the transfer succeeded.
#[derive(Debug, PartialEq)]
enum TabDropLanding {
    /// The destination is on screen: select the moved tab there.
    Stay,
    /// Show the destination (a fresh session, or the origin was shown).
    Switch(String),
    /// The user went elsewhere meanwhile: leave the window there.
    Leave,
}

/// A pending return to the shown session also takes priority over a late transfer.
fn transfer_workspace<'a>(
    workspace: &'a str,
    switching: Option<&sessions_panel::Switching>,
    creating: bool,
    detached_switch: bool,
) -> Option<&'a str> {
    (switching.is_none() && !creating && !detached_switch).then_some(workspace)
}

/// A switch invalidates both tickets even when it returns to the same
/// session before the drop task wakes. Only this transfer's own close can
/// stand in for its origin while the workspace is empty.
fn transfer_reply_workspace<'a>(
    ticket: u64, now: Option<&'a str>, preview: Option<u64>, close: Option<&'a TransferClose>, source_empty: bool,
) -> Option<&'a str> {
    let now = now?;
    if preview == Some(ticket) && !now.is_empty() {
        return Some(now);
    }
    match close {
        Some(TransferClose::Pending { origin, ticket: owner }) if *owner == ticket && now == origin => Some(now),
        Some(TransferClose::Closed { origin, ticket: owner, .. }) if *owner == ticket && source_empty && now.is_empty() => Some(origin),
        _ => None,
    }
}

fn tab_drop_landing(shown: &str, now: Option<&str>, arrived: Option<&str>) -> TabDropLanding {
    let Some(now) = now else { return TabDropLanding::Leave };
    match arrived {
        _ if now != shown || now.is_empty() => TabDropLanding::Leave,
        Some(arrived) if arrived == now => TabDropLanding::Stay,
        Some(arrived) => TabDropLanding::Switch(arrived.to_owned()),
        None => TabDropLanding::Leave,
    }
}

#[cfg(test)]
mod tab_drop_on_session_tests {
    use super::{
        TabDropLanding, TabDropRoute, sessions_panel, tab_drop_landing, tab_drop_route,
        tab_drop_settled, tab_transfer_request, transfer_workspace,
    };
    use serde_json::json;

    #[test]
    fn a_previewed_destination_takes_the_tab_from_its_named_origin_without_switching_back() {
        // Previewing $2 at release: the tab leaves $1 by name.
        assert_eq!(tab_drop_route("$2", "$1", false), Some(TabDropRoute::Beside));
        assert_eq!(
            tab_transfer_request(7, "$1", Some("$2")),
            json!({"type":"session_transfer","tab":7,"source":"$1","destination":"$2"}),
        );
        // It stays on $2 and selects the moved tab there.
        assert_eq!(tab_drop_landing("$2", Some("$2"), Some("$2")), TabDropLanding::Stay);
    }

    #[test]
    fn the_origin_on_screen_releases_the_tab_then_shows_the_destination() {
        assert_eq!(tab_drop_route("$1", "$1", true), Some(TabDropRoute::FromShownOrigin));
        assert_eq!(
            tab_drop_landing("$1", Some("$1"), Some("$2")),
            TabDropLanding::Switch("$2".into()),
        );
        // Its last tab gone, the origin closed and cleared the workspace.
        let closed = super::TransferClose::Closed { origin: "$1".into(), ticket: 7, fallback: None };
        assert_eq!(
            tab_drop_landing("$1", super::transfer_reply_workspace(7, Some(""), None, Some(&closed), true), Some("$2")),
            TabDropLanding::Switch("$2".into()),
        );
    }

    #[test]
    fn a_fresh_session_is_shown_once_it_exists() {
        assert_eq!(
            tab_transfer_request(7, "$1", None),
            json!({"type":"session_transfer","tab":7,"source":"$1"}),
            "no destination makes a fresh session",
        );
        assert_eq!(
            tab_drop_landing("$2", Some("$2"), Some("$5")),
            TabDropLanding::Switch("$5".into()),
        );
    }

    #[test]
    fn stale_or_moved_drops_send_nothing_and_never_pull_the_window_back() {
        // The origin shown no longer has the tab; or the tab already sits in the preview.
        assert_eq!(tab_drop_route("$1", "$1", false), None);
        assert_eq!(tab_drop_route("$2", "$1", true), None);
        assert_eq!(tab_drop_route("", "$1", false), None, "no session shown");
        // A preview switch in flight or a topology not yet in: the drop waits.
        assert!(!tab_drop_settled(true, true));
        assert!(!tab_drop_settled(false, false));
        assert!(tab_drop_settled(false, true));
        // The user chose another session before the reply: it stays.
        assert_eq!(tab_drop_landing("$2", Some("$3"), Some("$2")), TabDropLanding::Leave);
        assert_eq!(tab_drop_landing("$2", Some(""), Some("$2")), TabDropLanding::Leave);
        assert_eq!(tab_drop_landing("$1", Some("$3"), Some("$2")), TabDropLanding::Leave);
    }

    #[test]
    fn round_trip_before_the_transfer_reply_preserves_the_users_session_and_tab() {
        use super::{TransferClose, transfer_reply_workspace};
        for beside in [false, true] {
            let mut preview = beside.then_some(7);
            let mut state = (!beside).then(|| TransferClose::Pending { origin: "$1".into(), ticket: 7 });
            assert_eq!(transfer_reply_workspace(7, Some("$1"), preview, state.as_ref(), false), Some("$1"));
            for session in ["$2", "$1"] {
                TransferClose::session_event(&mut state, &mut preview, true, Some(session));
            }
            let view = transfer_reply_workspace(7, Some("$1"), preview, state.as_ref(), false);
            for destination in ["$1", "$3"] {
                assert_eq!(tab_drop_landing("$1", view, Some(destination)), TabDropLanding::Leave);
            }
        }
    }

    #[test]
    fn an_empty_window_must_have_closed_for_this_exact_transfer() {
        use super::{TransferClose, transfer_reply_workspace};
        let closed = TransferClose::Closed { origin: "$2".into(), ticket: 9, fallback: None };
        for (ticket, state, emptied) in [(7, None, false), (7, Some(&closed), true), (9, Some(&closed), false)] {
            let view = transfer_reply_workspace(ticket, Some(""), None, state, emptied);
            assert_eq!(tab_drop_landing("$2", view, Some("$3")), TabDropLanding::Leave);
        }
    }

    #[test]
    fn in_flight_manual_selection_or_creation_prevents_transfer_landing_override() {
        for workspace in ["$1", "", "$3"] {
            for target in ["$3", "$1"] {
                let pending = sessions_panel::Switching::menu(target, 21);
                let now = transfer_workspace(workspace, Some(&pending), false, false);
                assert_eq!(
                    tab_drop_landing("$1", now, Some("$2")),
                    TabDropLanding::Leave,
                );
                // Neither select on the wrong screen nor switch to a fresh session.
                for arrived in ["$1", "$5"] {
                    assert_eq!(tab_drop_landing("$1", now, Some(arrived)), TabDropLanding::Leave);
                }
            }
        }
        assert_eq!(transfer_workspace("$1", None, true, false), None);
        assert_eq!(transfer_workspace("$1", None, false, true), None);
        assert_eq!(
            tab_drop_landing("$1", transfer_workspace("", None, false, false), Some("$2")),
            TabDropLanding::Leave,
        );
    }
}

#[cfg(test)]
mod pane_as_tab_origin_tests {
    use super::{origin_settled, origin_switch_needed};

    #[test]
    fn a_pane_as_tab_drop_switches_back_unless_the_last_pending_switch_is_the_origin() {
        // No preview: the origin is shown and nothing is sent.
        assert!(!origin_switch_needed("$1", None, "$1"));
        // A shown preview switches back.
        assert!(origin_switch_needed("$2", None, "$1"));
        // A preview switch still in flight: the window still shows the
        // origin, but the server attaches $2 first, so it switches back.
        assert!(origin_switch_needed("$1", Some("$2"), "$1"));
        // A switch back already pending is not sent twice.
        assert!(!origin_switch_needed("$2", Some("$1"), "$1"));
    }

    #[test]
    fn a_split_for_a_fresh_session_requires_its_own_regroup_reply() {
        let reply = serde_json::json!({"pane":"t4","previous_tab":30,"tab":99});
        assert_eq!(super::split_destination(&reply, "t4", 30), Some(99));
        assert_eq!(super::split_destination(&reply, "t4", 77), None);
        assert_eq!(super::split_destination(&reply, "t8", 30), None);
        assert_eq!(super::split_destination(&reply, "t4", 99), None);
        let unchanged = serde_json::json!({"pane":"t4","previous_tab":30,"tab":30});
        assert_eq!(super::split_destination(&unchanged, "t4", 30), None);
    }

    #[test]
    fn a_pane_as_tab_drop_waits_until_every_preview_switch_lands_on_the_origin() {
        assert!(origin_settled("$1", "$1", true, false));
        // The in-flight race: origin shown, a preview switch to $2 pending.
        assert!(!origin_settled("$1", "$1", true, true), "a pending switch moves the attached session");
        assert!(!origin_settled("$2", "$1", true, false), "the preview still shows");
        assert!(!origin_settled("$1", "$1", false, false), "the origin topology has not arrived");
    }
}

#[cfg(test)]
mod session_drop_tests {
    use super::{Release, held_frame, release_target, transfer_request};
    use graffitty_protocol::{Cell, Frame};
    use std::{collections::BTreeMap, rc::Rc};

    fn frame(text: &str) -> Rc<Frame> {
        Rc::new(Frame {
            columns: 80, rows: 24, foreground: "#ffffff".into(), background: "#000000".into(),
            title: String::new(), exited: false, font_size: 18, cursor: vec![0, 0], cursor_color: None,
            cursor_style: 0, input_modes: Vec::new(), kitty_keys: 0,
            lines: vec![vec![Cell(0, 1, text.into(), "#ffffff".into(), "#000000".into(), 0)]],
        })
    }

    #[test]
    fn releasing_on_the_previewed_session_stays_there() {
        // Held over "work" from "main": the window already shows "work".
        assert_eq!(release_target("main", "work", Some("work")),
            Release::Session { name: "work".into(), switch: false });
        // A quick drop on a row switches once, to the destination only.
        assert_eq!(release_target("main", "main", Some("work")),
            Release::Session { name: "work".into(), switch: true });
        // The source row handles a local split; empty canvas keeps its own drop path.
        assert_eq!(release_target("main", "work", Some("main")), Release::Origin);
        assert_eq!(release_target("main", "work", None), Release::Canvas);
    }

    #[test]
    fn the_drop_moves_the_pane_into_the_shown_session_without_switching_back() {
        let request = transfer_request("t7", &["t7".into(), "c1".into()], "main", 3, "work", 9, 41, [0., 0., 1000., 600.], [400., 200.]);
        assert_eq!(request["type"], "session_transfer");
        assert_eq!(request["destination"], "work");
        assert_eq!(request["source"], "main");
        assert_eq!(request["destination_tab"], 9);
        assert_eq!(request["expected_revision"], 41);
        assert_eq!(request["expected_move"], serde_json::json!({"tab":3,"panes":["t7","c1"]}));
        assert_eq!(request["placement"]["point"], serde_json::json!([500., 300.]));
        assert_eq!(request["placement"]["rectangles"]["t7"], serde_json::json!([300., 200., 400., 200.]));
    }

    #[test]
    fn an_arriving_pane_holds_only_its_landing_tab() {
        let arriving = super::Arriving {
            pane: 7, frame: frame("moved"), meta: serde_json::Value::Null, ticket: 1, tab: 9,
            released: std::time::Instant::now(),
        };
        let layout = graffitty_workspace_core::tiling::TabLayout::default();
        // Until the topology brings the pane in, the landing tab keeps its drop layout.
        assert!(arriving.landing(Some(9), Some(&layout)));
        // Any other tab lays out from the server's state at once.
        assert!(!arriving.landing(Some(4), Some(&layout)));
        assert!(!arriving.lands_in(None));
        // Its last picture stands in until its first scene here.
        let shown = super::carried_frame(None, Some(&arriving), 7).unwrap();
        assert_eq!(shown.lines[0][0].2, "moved");
    }

    /// Single-window session-row `Arriving` carry-over: keeps carried frame and
    /// metadata only for the arriving pane ID until topology lands and live
    /// metadata arrives (cross-window drops use `window_drop::receive_panes`).
    #[test]
    fn arriving_pane_releases_hold_and_yields_metadata_when_landed() {
        let arriving = super::Arriving {
            pane: 7,
            frame: frame("moved"),
            meta: serde_json::json!({"title": "carried"}),
            ticket: 1,
            tab: 9,
            released: std::time::Instant::now(),
        };
        let mut layout = graffitty_workspace_core::tiling::TabLayout::default();
        let mut metadata = BTreeMap::new();
        assert!(arriving.landing(Some(9), Some(&layout)));
        let carried = super::carried_frame(None, Some(&arriving), 7).unwrap();
        assert_eq!(carried.lines[0][0].2, "moved");
        assert!(super::carried_frame(None, Some(&arriving), 8).is_none());
        assert_eq!(super::pane_meta(&metadata, None, Some(&arriving), 7)["title"], "carried");
        assert!(super::pane_meta(&metadata, None, Some(&arriving), 8).is_null());
        // Once the server topology brings t7 into the landing tab, the hold releases.
        layout.windows.push(graffitty_workspace_core::tiling::Window::new(
            "t7",
            graffitty_workspace_core::tiling::AREA,
        ));
        assert!(!arriving.landing(Some(9), Some(&layout)));
        // Live session metadata replaces the carried fallback, while non-matching IDs stay null.
        metadata.insert(7, serde_json::json!({"title": "live"}));
        assert_eq!(super::pane_meta(&metadata, None, Some(&arriving), 7)["title"], "live");
        assert!(super::pane_meta(&metadata, None, Some(&arriving), 8).is_null());
        assert!(super::carried_frame(None, None, 7).is_none());
        assert_eq!(super::pane_meta(&metadata, None, None, 7)["title"], "live");
    }

    #[test]
    fn a_carried_pane_keeps_its_terminal_picture() {
        let live = frame("live");
        let preview = frame("preview");
        let mut frames = BTreeMap::from([(7, live.clone())]);
        let mut previews = BTreeMap::new();
        // Subscribed: the newest live frame.
        let held = held_frame(&frames, &previews, None, 7).unwrap();
        assert!(Rc::ptr_eq(&held, &live));
        // A tab hover unsubscribed it: its frame moved into the tab previews.
        frames.clear();
        previews.insert(7, preview.clone());
        let held = held_frame(&frames, &previews, Some(&held), 7).unwrap();
        assert!(Rc::ptr_eq(&held, &preview));
        // The session switch dropped both: the drag still has its picture.
        previews.clear();
        let kept = held_frame(&frames, &previews, Some(&held), 7).unwrap();
        assert_eq!(kept.lines[0][0].2, "preview");
        // During the hover, another terminal may be the first one to reconnect.
        frames.insert(8, frame("other pane"));
        assert!(Rc::ptr_eq(&held_frame(&frames, &previews, Some(&kept), 7).unwrap(), &kept));
        previews.insert(7, preview);
        let mut carried = kept;
        for text in ["live update one", "live update two"] {
            frames.insert(7, frame(text));
            carried = held_frame(&frames, &previews, Some(&carried), 7).unwrap();
            assert_eq!(carried.lines[0][0].2, text);
        }
        frames.clear();
        previews.clear();
        let retained = held_frame(&frames, &previews, Some(&carried), 7).unwrap();
        assert_eq!(retained.lines[0][0].2, "live update two");
    }

    #[test]
    fn the_edge_pan_uses_the_shared_core_in_window_pixels() {
        // The math is tested in graffitty_scene_core::edge_pan; this checks
        // the (left, top, right, bottom) conversion and the frame loop.
        use super::advance_edge_pan;
        use gpui::{point, px};
        use graffitty_scene_core::edge_pan::EdgePan;
        let visible = [0., 30., 800., 600.];
        let mut edge = EdgePan::default();
        let at = |x: f32, y: f32| point(px(x), px(y));
        assert_eq!(advance_edge_pan(&mut edge, at(400., 300.), visible, 0.016), None, "interior");
        assert_eq!(advance_edge_pan(&mut edge, at(400., 10.), visible, 0.016), None, "tab bar");
        assert_eq!(advance_edge_pan(&mut edge, at(800., 300.), visible, 0.016), None, "right of the view");
        // A quarter-second dwell, then a 0.8 s ease up to 800 px/s.
        // A stalled frame contributes at most 50 ms to the dwell.
        assert_eq!(advance_edge_pan(&mut edge, at(0., 30.), visible, 0.2), Some([0., 0.]), "dwelling");
        assert_eq!(edge.held(), 0.05);
        for _ in 0..3 {
            assert_eq!(advance_edge_pan(&mut edge, at(0., 30.), visible, 0.05), Some([0., 0.]));
        }
        let mut travelled = [0f32; 2];
        for _ in 0..37 {
            let [x, y] = advance_edge_pan(&mut edge, at(0., 30.), visible, 0.05).unwrap();
            travelled = [travelled[0] + x, travelled[1] + y];
        }
        // 2.05 s held: 0.8 s × 400 px/s average, then 1 s at full speed, along the diagonal.
        let distance = travelled[0].hypot(travelled[1]);
        assert!(travelled[0] < 0. && travelled[1] < 0., "the top-left corner pans up and left");
        assert!((distance - 800. * (0.8 * 0.5 + 1.)).abs() < 0.1, "{distance}");
        assert_eq!(advance_edge_pan(&mut edge, at(400., 300.), visible, 0.016), None);
        assert_eq!(edge.held(), 0., "leaving the band restarts the dwell");
    }

    #[test]
    fn drop_preview_collects_rearranged_tiles_and_incoming_rects() {
        use super::{drop_preview_from_plan, rect_has_point};
        use graffitty_workspace_core::tiling::{TabLayout, Window};
        let area = [0., 0., 1000., 600.];
        assert!(rect_has_point(area, [500., 300.]));
        assert!(!rect_has_point(area, [1200., 300.]));
        let mut layout = TabLayout::default();
        layout.enabled = true;
        layout.windows = vec![
            Window::new("t1", [0., 0., 400., 300.]),
            Window::new("t2", [400., 0., 400., 300.]),
        ];
        layout.focused = "t1".into();
        layout.tiles = layout.normalized_tiles();
        let incoming = Window::new("t3", [100., 100., 300., 200.]);
        let placements = BTreeMap::from([("t3".to_owned(), incoming.rect)]);
        let plan = layout
            .preview_pane_drop(1, "t3", vec![incoming], area, [900., 300.], &placements, false)
            .unwrap();
        let (target, rearranged, incoming_rects) =
            drop_preview_from_plan(&plan, area, [900., 300.], "t3", false);
        assert!(target.is_some());
        assert_eq!(rearranged.len(), 2);
        assert_eq!(incoming_rects.len(), 1);
        // Outside Main View, local drag shows no tiling preview.
        let (target, rearranged, incoming_rects) =
            drop_preview_from_plan(&plan, area, [1400., 300.], "t3", false);
        assert!(target.is_none());
        assert!(rearranged.is_empty());
        assert!(incoming_rects.is_empty());
    }

    /// Dragging one member (`t2`) of a floating 2-pane group onto a tiled tab splits Main evenly,
    /// translates its companion (`t1`) keeping size and relative offset, and
    /// `drop_preview_from_plan(..., show_incoming = false)` highlights only the two tiled panes.
    #[test]
    fn dragged_group_member_splits_main_carries_companion_and_preview_highlights_tiles_only() {
        use super::drop_preview_from_plan;
        use graffitty_workspace_core::tiling::{Node, TabLayout, Window};

        let area = [0., 0., 1600., 1000.];
        let dest = TabLayout {
            enabled: true,
            focused: "t9".into(),
            tiles: Some(Node::leaf("t9")),
            windows: vec![Window::new("t9", area)],
            ..Default::default()
        };
        let mut w1 = Window::new("t1", [100., 200., 400., 300.]);
        w1.graph_floating = true;
        let mut w2 = Window::new("t2", [750., 300., 500., 350.]);
        w2.graph_floating = true;
        let placed = BTreeMap::from([("t1".into(), w1.rect), ("t2".into(), w2.rect)]);

        let plan = dest
            .preview_pane_drop(1, "t2", vec![w1, w2], area, [1200., 500.], &placed, false)
            .unwrap();
        let anchor = plan.rectangles["t2"];
        let neighbor = plan.rectangles["t9"];
        let companion = plan.rectangles["t1"];
        assert!((anchor[2] - neighbor[2]).abs() < 1.0 && anchor[0] >= neighbor[0] + neighbor[2]);
        assert_eq!([companion[2], companion[3]], [400., 300.]);
        assert!(((companion[0] - anchor[0]) - (100. - 750.)).abs() < 1e-3);
        assert!(((companion[1] - anchor[1]) - (200. - 300.)).abs() < 1e-3);

        let (target, rearranged, incoming) =
            drop_preview_from_plan(&plan, area, [1200., 500.], "t2", false);
        assert_eq!(target, Some(anchor));
        assert_eq!(rearranged, vec![neighbor]);
        assert_eq!(incoming, vec![anchor]);
    }

    /// Whole-tab group detection, incoming/muted/transitive edge inclusion, and
    /// bidirectional multi-kind (`owner` + `filetree_owner` + muted graph edge) transfer
    /// components.
    #[test]
    fn connected_group_filling_tab_and_all_connection_kinds_form_one_component() {
        use super::{carries_only, pane_id, source_transfer_group};
        use graffitty_workspace_core::tiling::{TabLayout, Window};
        use serde_json::json;

        let rect = [0., 0., 300., 200.];

        // 1. Sole pane or connected pair filling the whole tab vs leaving a third pane behind.
        let mut layout = TabLayout::default();
        layout.windows.push(Window::new("t1", rect));
        let sole = source_transfer_group(&layout, "t1", vec![], &BTreeMap::new());
        assert_eq!(sole, ["t1"]);
        assert!(carries_only(&layout, &sole));

        layout.windows.push(Window::new("c2", rect));
        let owned = BTreeMap::from([(pane_id::parse("c2").unwrap(), json!({"owner": 1}))]);
        for start in ["t1", "c2"] {
            let group = source_transfer_group(&layout, start, vec![], &owned);
            assert!(carries_only(&layout, &group), "{start} carries whole tab");
        }

        let mut graph_pair = TabLayout::default();
        graph_pair.windows = vec![Window::new("t1", rect), Window::new("t2", rect)];
        let pair_edges = vec![json!({"from": "t1", "to": "t2"})];
        let carried = source_transfer_group(&graph_pair, "t2", pair_edges.clone(), &BTreeMap::new());
        assert!(carries_only(&graph_pair, &carried));
        graph_pair.windows.push(Window::new("t3", rect));
        let group_with_peer = source_transfer_group(&graph_pair, "t1", pair_edges.clone(), &BTreeMap::new());
        assert!(!carries_only(&graph_pair, &group_with_peer));
        let lone_third = source_transfer_group(&graph_pair, "t3", pair_edges, &BTreeMap::new());
        assert_eq!(lone_third, ["t3"]);
        assert!(!carries_only(&graph_pair, &lone_third));

        // 2. Incoming, muted, and transitive graph edges pull the whole component without unrelated panes.
        let mut quad = TabLayout::default();
        for key in ["t1", "t2", "t3", "t4"] {
            quad.windows.push(Window::new(key, rect));
        }
        let muted_edges = vec![
            json!({"from": "t1", "to": "t2"}),
            json!({"from": "t3", "to": "t2", "muted": true}),
            json!({"from": "t3", "to": "t1"}),
        ];
        let mut component = source_transfer_group(&quad, "t2", muted_edges, &BTreeMap::new());
        assert_eq!(component[0], "t2");
        component.sort();
        assert_eq!(component, ["t1", "t2", "t3"]);

        // 3. Chromium owners, chained filetree_owners, and muted graph wires form one bidirectional component.
        let mut mixed = TabLayout::default();
        for key in ["t1", "t2", "t3", "c4", "c5", "t6", "t7"] {
            mixed.windows.push(Window::new(key, rect));
        }
        let meta = BTreeMap::from([
            (pane_id::parse("c4").unwrap(), json!({"owner": 1})),
            (pane_id::parse("c5").unwrap(), json!({"owner": 2})),
            (2, json!({"filetree_owner": 1})),
            (3, json!({"filetree_owner": 2})),
        ]);
        let mixed_edges = vec![json!({"from": "t6", "to": "t3", "muted": true})];
        for start in ["t1", "t2", "t3", "c4", "c5", "t6"] {
            let mut members = source_transfer_group(&mixed, start, mixed_edges.clone(), &meta);
            assert_eq!(members[0], start, "dragged pane stays first for {start}");
            members.sort();
            assert_eq!(members, ["c4", "c5", "t1", "t2", "t3", "t6"], "start={start}");
        }
        assert_eq!(source_transfer_group(&mixed, "t7", mixed_edges, &meta), ["t7"]);
    }
}

#[cfg(test)]
mod pane_window_tests {
    use super::{header_moved, pane_window_target};
    use gpui::{point, px};

    #[test]
    fn quick_header_release_obeys_the_same_sheet_slop_as_motion() {
        let start = point(px(8.), px(40.));
        assert!(!header_moved(start, point(px(-4.), px(40.)), 2.));
        assert!(header_moved(start, point(px(-5.), px(40.)), 2.));
        assert!(header_moved(start, point(px(8.), px(-1.)), 1.));
    }

    #[test]
    fn pane_preview_and_detachment_share_the_desktop_policy() {
        assert!(pane_window_target(true, false, false, false));
        assert!(pane_window_target(false, true, false, false));
        assert!(!pane_window_target(false, false, false, false));
        assert!(!pane_window_target(true, true, true, false));
        assert!(!pane_window_target(true, true, false, true));
    }
}

#[cfg(test)]
mod drop_commit_tests {
    use super::{DROP_RETRIES, DropRetry, commit_layout, drop_retry};
    use graffitty_workspace_core::tiling::{Axis, Node, TabLayout, Window};

    /// The reported tab: physics on, t310 the sole Main tile, the other nine
    /// panes shown and stashed beside it, t311 the physics anchor.
    fn reported() -> TabLayout {
        let mut layout = TabLayout {
            enabled: true,
            physics: true,
            physics_anchor: Some("t311".into()),
            focused: "t310".into(),
            tiles: Some(Node::leaf("t310")),
            ..Default::default()
        };
        layout.windows.push(Window::new("t310", [0., 34., 1280., 766.]));
        for (index, id) in (311..320).enumerate() {
            let mut window = Window::new(format!("t{id}"), [1380. + 450. * index as f32, 40., 400., 300.]);
            window.stashed = true;
            layout.windows.push(window);
        }
        layout
    }

    #[test]
    fn detached_browsers_do_not_drag_each_other_through_an_owner_in_another_tab() {
        let mut layout = TabLayout::default();
        let rect = [0., 0., 300., 200.];
        let mut metadata = std::collections::BTreeMap::new();
        for key in ["c1", "c2"] {
            layout.windows.push(Window::new(key, rect));
            metadata.insert(super::pane_id::parse(key).unwrap(), serde_json::json!({"owner":1}));
        }
        let group = |layout: &TabLayout| super::source_transfer_group(layout, "c1", vec![], &metadata);
        assert_eq!(group(&layout), ["c1"]);
        layout.windows.push(Window::new("t1", rect));
        assert_eq!(group(&layout), ["c1", "c2", "t1"]);
        assert_eq!(super::source_transfer_group(&layout, "t1", vec![], &metadata), ["t1", "c1", "c2"]);
    }

    #[test]
    fn a_session_drop_never_takes_a_tab_that_gained_a_foreign_pane() {
        let mut split = TabLayout::default();
        let carried = ["t4".to_owned(), "t5".to_owned()];
        let rect = [0., 0., 300., 200.];
        split.windows.push(Window::new("t5", rect));
        assert!(!super::carries_only(&split, &carried));
        split.windows.push(Window::new("t4", rect));
        assert!(super::carries_only(&split, &carried));
        split.windows.push(Window::new("t8", rect));
        assert!(!super::carries_only(&split, &carried));
        split.windows.remove(0);
        assert!(!super::carries_only(&split, &carried));
    }

    #[test]
    fn an_off_main_drop_commits_across_a_focus_change_made_during_the_drag() {
        let seen = reported();
        let held = [1480., 1200., 400., 300.];
        let window = seen.window("t311").unwrap().clone();
        let area = [0., 34., 1280., 766.];
        let plan = seen.preview_pane_drop(1, "t311", vec![window], area, [1520., 1212.],
            &std::collections::BTreeMap::from([("t311".to_owned(), held)]), false).unwrap();
        let dropped = plan.layout;

        // Unchanged revision: the drop goes as made.
        assert_eq!(commit_layout(&seen, dropped.clone(), 4833, 4833, Some(&seen)), Some((4833, dropped.clone())));

        // A focus change landed meanwhile (4833 -> 4834): the drop used to roll back.
        let mut current = seen.clone();
        current.focused = "t311".into();
        let (revision, layout) = commit_layout(&seen, dropped.clone(), 4833, 4834, Some(&current))
            .expect("focus does not conflict with a move");
        assert_eq!(revision, 4834);
        assert_eq!(layout.window("t311").unwrap().rect, held);
        assert!(layout.window("t311").unwrap().stashed);
        assert_eq!(layout.focused, "t311");
        assert_eq!(layout.tiles, Some(Node::leaf("t310")));

        // Another client moved t311 meanwhile, or the tab closed: the drag rolls back.
        let mut moved = seen.clone();
        moved.window_mut("t311").unwrap().rect[0] += 900.;
        assert_eq!(commit_layout(&seen, dropped.clone(), 4833, 4834, Some(&moved)), None);
        assert_eq!(commit_layout(&seen, dropped, 4833, 4834, None), None);
    }

    /// t311 dropped off Main at `HELD` on the reported tab.
    const HELD: [f32; 4] = [1480., 1200., 400., 300.];
    fn dropped(seen: &TabLayout) -> TabLayout {
        let window = seen.window("t311").unwrap().clone();
        seen.preview_pane_drop(1, "t311", vec![window], [0., 34., 1280., 766.], [1520., 1212.],
            &std::collections::BTreeMap::from([("t311".to_owned(), HELD)]), false).unwrap().layout
    }

    #[test]
    fn a_drop_refused_as_stale_resends_over_an_unrelated_edit() {
        // The owner took a focus change the client had not seen yet, and refused the drop.
        let seen = reported();
        let dropped = dropped(&seen);
        let mut current = seen.clone();
        current.focused = "t311".into();
        let DropRetry::Send(layout) = drop_retry(&seen, &dropped, 0, Some(&current)) else {
            panic!("an unrelated edit must not roll the drop back");
        };
        assert_eq!(layout.window("t311").unwrap().rect, HELD);
        assert!(layout.window("t311").unwrap().stashed);
        assert_eq!(layout.focused, "t311", "the owner's focus stays");
    }

    #[test]
    fn a_refused_drop_rolls_back_when_its_pane_was_moved_or_its_tab_closed() {
        let seen = reported();
        let dropped = dropped(&seen);
        let mut moved = seen.clone();
        moved.window_mut("t311").unwrap().rect[1] -= 500.;
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&moved)), DropRetry::Rollback);
        assert_eq!(drop_retry(&seen, &dropped, 0, None), DropRetry::Rollback);
    }

    #[test]
    fn retries_stop_after_the_bound_but_a_landed_drop_still_counts() {
        let seen = reported();
        let dropped = dropped(&seen);
        let mut current = seen.clone();
        current.focused = "t311".into();
        assert!(matches!(drop_retry(&seen, &dropped, DROP_RETRIES - 1, Some(&current)), DropRetry::Send(_)));
        assert_eq!(drop_retry(&seen, &dropped, DROP_RETRIES, Some(&current)), DropRetry::Rollback);
        // The owner already holds the drop (its own broadcast, or the same move elsewhere).
        let mut landed = dropped.clone();
        landed.focused = "t311".into();
        assert_eq!(drop_retry(&seen, &dropped, DROP_RETRIES, Some(&landed)), DropRetry::Landed);
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&dropped)), DropRetry::Landed);
        // An unrelated edit alone does not end the pending drop.
        assert_ne!(drop_retry(&seen, &dropped, 0, Some(&current)), DropRetry::Landed);
    }

    #[test]
    fn overview_physics_keeps_partially_crossed_floating_pane_above_top_border() {
        use super::clamp_window_position;
        use super::pane_physics::{self, Movable, PanePhysics, Placement, Rectangles};
        use std::collections::BTreeMap;

        let area = [0., 0., 1280., 720.];
        let layout = TabLayout {
            enabled: false,
            physics: true,
            focused: "t1".into(),
            windows: vec![Window::new("t1", [180., 100., 460., 300.])],
            ..Default::default()
        };
        let moved = clamp_window_position([180., -60., 460., 300.]);
        let center = [moved[0] + moved[2] * 0.5, moved[1] + moved[3] * 0.5];
        let plan = layout
            .preview_pane_drop(
                1,
                "t1",
                vec![layout.window("t1").unwrap().clone()],
                area,
                center,
                &BTreeMap::from([("t1".to_owned(), moved)]),
                false,
            )
            .unwrap();
        let w = plan.layout.window("t1").unwrap();
        assert!(w.rect[1] < 0.0);
        assert!(!w.stashed, "partial crossing must not stash while pane center stays inside Main");
        assert_eq!(plan.layout.clone().arrange(area)["t1"], moved);

        let to_rect = |[x, y, w, h]: [f32; 4]| pane_physics::Rect {
            position: [x, y].into(),
            size: [w, h].into(),
        };
        let area_r = to_rect(area);
        let peer = [180., 180., 460., 300.];
        let run = |overview: bool| {
            let mut world: Rectangles = [
                ("t1".to_owned(), to_rect(moved)),
                ("t2".to_owned(), to_rect(peer)),
            ]
            .into_iter()
            .collect();
            let movable: Movable = [("t1".to_owned(), Placement::Free)].into_iter().collect();
            let mut physics = PanePhysics::default();
            let mut constrained = 0usize;
            for _ in 0..30 {
                world = physics.step(&world, &movable, area_r, 1. / 60., |_, r| {
                    constrained += 1;
                    pane_physics::constrain_floating(r, area_r, overview, pane_physics::DEFAULT_CONTROLS)
                });
            }
            (world, constrained)
        };

        let (overview_world, overview_constrained) = run(true);
        assert!(overview_constrained > 0, "Overview physics must invoke constrain_floating");
        assert_eq!(overview_world["t1"].position.x, moved[0]);
        assert!(
            overview_world["t1"].position.y <= moved[1] && overview_world["t1"].position.y < area[1],
            "Overview physics must keep the partially crossed pane above the top border: {:?}",
            overview_world["t1"].position
        );
        assert_eq!(overview_world["t1"].size.to_array(), [moved[2], moved[3]]);

        let (main_world, main_constrained) = run(false);
        assert!(main_constrained > 0, "Main View physics must invoke constrain_floating");
        assert!(
            main_world["t1"].position.y >= area[1],
            "Main View physics must clamp the floating pane back inside the top border: {:?}",
            main_world["t1"].position
        );
    }

    #[test]
    fn held_rect_commit_and_retry_do_not_clobber_other_fields_or_other_panes() {
        let mut seen = TabLayout::default();
        seen.windows.push(Window::new("t1", [8., 42., 400., 300.]));
        seen.windows.push(Window::new("t2", [520., 42., 300., 300.]));
        let mut dropped = seen.clone();
        dropped.window_mut("t1").unwrap().rect = [450., 42., 700., 300.];

        let mut current = seen.clone();
        current.window_mut("t1").unwrap().graph_floating = true;
        current.window_mut("t1").unwrap().stashed = true;
        current.window_mut("t2").unwrap().rect[0] = 600.;

        let (revision, sent) = commit_layout(&seen, dropped.clone(), 1, 2, Some(&current))
            .expect("rect-only drop rebases over other fields and other panes");
        assert_eq!(revision, 2);
        assert_eq!(sent.window("t1").unwrap().rect, [450., 42., 700., 300.]);
        assert!(sent.window("t1").unwrap().graph_floating);
        assert!(sent.window("t1").unwrap().stashed);
        assert_eq!(sent.window("t2").unwrap().rect[0], 600.);

        // Before the drop lands, the owner toggles t1's flags back off and moves t2 back to 520.
        let mut later = seen.clone();
        later.window_mut("t2").unwrap().rect[0] = 520.;
        let DropRetry::Send(rebased) = drop_retry(&seen, &dropped, 0, Some(&later)) else {
            panic!("retry must rebase only t1's rect onto the owner's latest state");
        };
        assert_eq!(rebased.window("t1").unwrap().rect, [450., 42., 700., 300.]);
        assert!(!rebased.window("t1").unwrap().graph_floating);
        assert!(!rebased.window("t1").unwrap().stashed);
        assert_eq!(rebased.window("t2").unwrap().rect[0], 520.);
    }

    #[test]
    fn a_drag_spanning_an_owner_split_commits_at_preview_or_new_position() {
        let mut seen = TabLayout::default();
        seen.windows.push(Window::new("t1", [8., 42., 400., 300.]));
        let mut current = seen.clone();
        current.windows.push(Window::new("t2", [900., 42., 300., 300.]));

        for release_x in [300., 450.] {
            let mut dropped = seen.clone();
            dropped.window_mut("t1").unwrap().rect[0] = release_x;
            let (revision, merged) = commit_layout(&seen, dropped.clone(), 1, 2, Some(&current))
                .expect("owner split during drag must not drop release");
            assert_eq!(revision, 2);
            assert_eq!(merged.window("t1").unwrap().rect[0], release_x);
            assert_eq!(merged.window("t2").unwrap().rect[0], 900.);

            let DropRetry::Send(rebased) = drop_retry(&seen, &dropped, 0, Some(&current)) else {
                panic!("stale drop retry must preserve both t1 release and owner's split t2");
            };
            assert_eq!(rebased.window("t1").unwrap().rect[0], release_x);
            assert_eq!(rebased.window("t2").unwrap().rect[0], 900.);
        }
    }

    #[test]
    fn divider_commit_keeps_owner_gap_and_rolls_back_on_owner_split_or_new_pane() {
        let seen = TabLayout {
            enabled: true,
            focused: "t1".into(),
            windows: vec![
                Window::new("t1", [0., 0., 500., 700.]),
                Window::new("t2", [508., 0., 500., 700.]),
            ],
            tiles: Some(Node::branch(Axis::Horizontal, vec![Node::leaf("t1"), Node::leaf("t2")])),
            ..Default::default()
        };
        let mut dropped = seen.clone();
        dropped.tiles = Some(Node::branch(
            Axis::Horizontal,
            vec![
                Node { weight: Some(0.8), ..Node::leaf("t1") },
                Node { weight: Some(1.2), ..Node::leaf("t2") },
            ],
        ));

        let mut with_gap = seen.clone();
        with_gap.gap = Some(12.);
        let (revision, merged) = commit_layout(&seen, dropped.clone(), 1, 2, Some(&with_gap))
            .expect("unrelated gap edit must not reject a divider resize");
        assert_eq!(revision, 2);
        assert_eq!(merged.gap, Some(12.));
        assert_eq!(merged.tiles, dropped.tiles);
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&with_gap)), DropRetry::Send(merged));

        let mut flipped_axis = seen.clone();
        flipped_axis.tiles = Some(Node::branch(Axis::Vertical, vec![Node::leaf("t1"), Node::leaf("t2")]));
        assert_eq!(commit_layout(&seen, dropped.clone(), 1, 2, Some(&flipped_axis)), None);
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&flipped_axis)), DropRetry::Rollback);

        let mut retiled_weights = seen.clone();
        retiled_weights.tiles = Some(Node::branch(
            Axis::Horizontal,
            vec![
                Node { weight: Some(1.6), ..Node::leaf("t1") },
                Node { weight: Some(0.4), ..Node::leaf("t2") },
            ],
        ));
        assert_eq!(commit_layout(&seen, dropped.clone(), 1, 2, Some(&retiled_weights)), None);
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&retiled_weights)), DropRetry::Rollback);

        let mut added_pane = seen.clone();
        added_pane.windows.push(Window::new("t3", [900., 0., 300., 700.]));
        added_pane.tiles = Some(Node::branch(
            Axis::Horizontal,
            vec![Node::leaf("t1"), Node::leaf("t2"), Node::leaf("t3")],
        ));
        assert_eq!(commit_layout(&seen, dropped.clone(), 1, 2, Some(&added_pane)), None);
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&added_pane)), DropRetry::Rollback);

        // Removing a pane referenced by the held divider tiles also rolls back.
        let mut closed_pane = seen.clone();
        closed_pane.remove("t2");
        assert_eq!(commit_layout(&seen, dropped.clone(), 1, 2, Some(&closed_pane)), None);
        assert_eq!(drop_retry(&seen, &dropped, 0, Some(&closed_pane)), DropRetry::Rollback);
    }
}

#[cfg(test)]
mod laid_offset_tests {
    use super::{LaidOffset, laid_move, offset_by, rect_has_point, shown_sheet_rect};
    use graffitty_workspace_core::tile_slide::TileSlide;
    use graffitty_workspace_core::tiling::Rect;

    /// Main View laid out for the docks hidden, shown where they still are
    /// (a Cmd+B slide's first frames): two columns, 8 pt padding, 16 pt gap.
    const LAID: Rect = [8., 50., 1264., 738.];
    const SHOWN: Rect = [316., 50., 908., 738.];
    const TILES: [Rect; 2] = [[16., 58., 616., 722.], [648., 58., 616., 722.]];

    fn slide() -> TileSlide {
        TileSlide::new(LAID, SHOWN, TILES)
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-2 && (a[1] - b[1]).abs() < 1e-2
    }

    #[test]
    fn at_rest_nothing_moves() {
        let p = [700., 300.];
        assert_eq!(LaidOffset::at(None, p), LaidOffset::default());
        assert_eq!(LaidOffset::at(Some(&TileSlide::none()), p), LaidOffset::default());
        assert_eq!(laid_move([5., -3.], LaidOffset::default(), LaidOffset::default(), false), [5., -3.]);
    }

    /// A drop mid-slide aims at the tile the pointer shows over, not the one
    /// laid out under its shown coordinates.
    #[test]
    fn a_drop_lands_in_the_tile_under_the_pointer() {
        let slide = slide();
        let left = slide.tile(TILES[0]);
        let shown = [left[0] + left[2] * 0.9, left[1] + left[3] * 0.5];
        assert!(rect_has_point(left, shown));
        assert!(rect_has_point(TILES[1], shown), "unmapped, the point is in the other tile");
        let laid = offset_by(shown, LaidOffset::at(Some(&slide), shown).get(false));
        assert!(rect_has_point(TILES[0], laid), "{laid:?}");
        assert!(near(slide.point(laid), shown));
    }

    /// Pressed mid-slide, a pane keeps its grab when a move takes the slide
    /// over and the tiles show as laid out.
    #[test]
    fn a_pane_pressed_mid_slide_keeps_its_grab() {
        let slide = slide();
        for (floating, laid_rect) in [(false, TILES[1]), (true, [500., 200., 320., 200.])] {
            let shown_rect = if floating { slide.floating(laid_rect) } else { slide.tile(laid_rect) };
            let grab = [shown_rect[2] * 0.25, 19.];
            let press = [shown_rect[0] + grab[0], shown_rect[1] + grab[1]];
            let then = LaidOffset::at(Some(&slide), press);
            let laid_press = offset_by(press, then.get(floating));
            let raw = [-40., 25.];
            let delta = laid_move(raw, LaidOffset::default(), then, floating);
            let pointer = offset_by(press, raw);
            let moved = [laid_rect[0] + delta[0], laid_rect[1] + delta[1]];
            let kept = [pointer[0] - moved[0], pointer[1] - moved[1]];
            assert!(near(kept, [laid_press[0] - laid_rect[0], laid_press[1] - laid_rect[1]]), "{floating}: {kept:?}");
            if floating {
                assert!(near(kept, grab), "a floating pane keeps the grab as shown: {kept:?}");
            }
            // While the slide still shows, the handle sits under the pointer.
            let still = laid_move([0., 0.], then, then, floating);
            assert_eq!(still, [0., 0.]);
        }
    }

    /// Grips sit over the gaps as shown: a laid-out gap's piece maps where
    /// the slide draws it, in sheet points.
    #[test]
    fn a_grip_follows_its_gap() {
        let slide = slide();
        let (scale, ox, oy) = (0.8, 40., 12.);
        let project = |[x, y, w, h]: Rect| [ox + (x - LAID[0]) * scale, oy + (y - LAID[1]) * scale, w * scale, h * scale];
        let gap = [632., 58., 16., 722.];
        let shown = shown_sheet_rect(&slide, project(gap), LAID, (scale, ox, oy));
        let want = project(slide.tile(gap));
        for i in 0..4 {
            assert!((shown[i] - want[i]).abs() < 1e-2, "{shown:?} vs {want:?}");
        }
        assert!((shown[0] - project(gap)[0]).abs() > 10., "the slide moves the gap");
        assert!((shown[2] - 16. * scale).abs() < 1e-2, "gaps keep their width");
    }

    /// A floating window released halfway through a dock hide or show slide
    /// appears where dropped, follows only the remaining dock shift each frame,
    /// and rests at `dropped - remaining_shift` with no secondary jump.
    #[test]
    fn floating_mid_slide_drop_cancels_remaining_shift_for_hide_and_show() {
        let lerp = |a: Rect, b: Rect, t: f32| -> Rect {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
                a[3] + (b[3] - a[3]) * t,
            ]
        };
        for (label, start_area, end_area) in [("hide", SHOWN, LAID), ("show", LAID, SHOWN)] {
            let mid_area = lerp(start_area, end_area, 0.5);
            let mid_slide = TileSlide::new(end_area, mid_area, []);
            let initial: Rect = [500., 200., 460., 300.];
            let press = [initial[0] + 120., initial[1] + 15.];
            let raw = [40., 20.];
            let release_pointer = offset_by(press, raw);
            let now = LaidOffset::at(Some(&mid_slide), release_pointer);
            let delta = laid_move(raw, now, LaidOffset::default(), true);
            let dropped_laid: Rect = [initial[0] + delta[0], initial[1] + delta[1], initial[2], initial[3]];

            let at_release_shown = mid_slide.floating(dropped_laid);
            assert!(
                near([at_release_shown[0], at_release_shown[1]], [initial[0] + raw[0], initial[1] + raw[1]]),
                "{label}: release frame must stay at dropped corner: {at_release_shown:?}"
            );

            let remaining_shift = [mid_area[0] - end_area[0], mid_area[1] - end_area[1]];
            assert!(remaining_shift[0].hypot(remaining_shift[1]) > 4.0, "{label}: mid-slide still travels");
            for step in 1..=8 {
                let prev_area = lerp(mid_area, end_area, (step - 1) as f32 / 8.);
                let next_area = lerp(mid_area, end_area, step as f32 / 8.);
                let prev_shown = TileSlide::new(end_area, prev_area, []).floating(dropped_laid);
                let next_shown = TileSlide::new(end_area, next_area, []).floating(dropped_laid);
                let corner_step = [next_shown[0] - prev_shown[0], next_shown[1] - prev_shown[1]];
                let area_step = [next_area[0] - prev_area[0], next_area[1] - prev_area[1]];
                assert!(
                    near(corner_step, area_step),
                    "{label} step {step}: window must move only with dock area: {corner_step:?} vs {area_step:?}"
                );
            }

            let rested = TileSlide::none().floating(dropped_laid);
            assert!(
                near(
                    [rested[0], rested[1]],
                    [at_release_shown[0] - remaining_shift[0], at_release_shown[1] - remaining_shift[1]],
                ),
                "{label}: rest must equal dropped less remaining shift: {rested:?}"
            );
            assert_eq!(rested, dropped_laid, "{label}: rested rect matches layout rect");
        }
    }

    /// Tiled mid-slide drop & grab continuity in the `show` direction (docks
    /// appearing, tiles shrinking from `LAID` into `SHOWN`), plus stationary
    /// floating mid-slide release (`raw = [0, 0]`) for both `hide` and `show`.
    #[test]
    fn tiled_mid_slide_drop_and_grab_hold_for_show_direction_and_stationary_floating_release() {
        // `show` direction: laid-out tiles sit inside `SHOWN`, initially displayed across `LAID`.
        let shown_tiles: [Rect; 2] = [[324., 58., 438., 722.], [778., 58., 438., 722.]];
        let show_slide = TileSlide::new(SHOWN, LAID, shown_tiles);
        let right_shown = show_slide.tile(shown_tiles[1]);
        let shown_pt = [right_shown[0] + right_shown[2] * 0.1, right_shown[1] + right_shown[3] * 0.5];
        assert!(rect_has_point(right_shown, shown_pt));
        assert!(
            rect_has_point(shown_tiles[0], shown_pt),
            "unmapped, the shown point over the right tile falls inside the left laid-out tile"
        );
        let laid = offset_by(shown_pt, LaidOffset::at(Some(&show_slide), shown_pt).get(false));
        assert!(rect_has_point(shown_tiles[1], laid), "mapped drop lands in right laid-out tile: {laid:?}");
        assert!(near(show_slide.point(laid), shown_pt));

        // Held and moving tiled header grab during `show` keeps its grab offset after slide takeover.
        let grab = [right_shown[2] * 0.25, 19.];
        let press = [right_shown[0] + grab[0], right_shown[1] + grab[1]];
        let then = LaidOffset::at(Some(&show_slide), press);
        let laid_press = offset_by(press, then.get(false));
        assert_eq!(laid_move([0., 0.], then, then, false), [0., 0.]);
        let raw = [24., -12.];
        let delta = laid_move(raw, LaidOffset::default(), then, false);
        let pointer = offset_by(press, raw);
        let moved = [shown_tiles[1][0] + delta[0], shown_tiles[1][1] + delta[1]];
        let kept = [pointer[0] - moved[0], pointer[1] - moved[1]];
        assert!(
            near(kept, [laid_press[0] - shown_tiles[1][0], laid_press[1] - shown_tiles[1][1]]),
            "show takeover grab drift: {kept:?}"
        );

        // Stationary (`raw = [0, 0]`) floating mid-slide release cancels remaining shift in both directions.
        let lerp = |a: Rect, b: Rect, t: f32| -> Rect {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
                a[3] + (b[3] - a[3]) * t,
            ]
        };
        for (label, start_area, end_area) in [("hide-held", SHOWN, LAID), ("show-held", LAID, SHOWN)] {
            let mid_area = lerp(start_area, end_area, 0.5);
            let mid_slide = TileSlide::new(end_area, mid_area, []);
            let initial: Rect = [500., 200., 460., 300.];
            let press = [initial[0] + 120., initial[1] + 15.];
            let now = LaidOffset::at(Some(&mid_slide), press);
            let delta = laid_move([0., 0.], now, LaidOffset::default(), true);
            let dropped_laid: Rect = [initial[0] + delta[0], initial[1] + delta[1], initial[2], initial[3]];
            let at_release_shown = mid_slide.floating(dropped_laid);
            assert!(
                near([at_release_shown[0], at_release_shown[1]], [initial[0], initial[1]]),
                "{label}: stationary release must stay at dropped corner: {at_release_shown:?}"
            );
            let remaining_shift = [mid_area[0] - end_area[0], mid_area[1] - end_area[1]];
            let rested = TileSlide::none().floating(dropped_laid);
            assert!(
                near(
                    [rested[0], rested[1]],
                    [at_release_shown[0] - remaining_shift[0], at_release_shown[1] - remaining_shift[1]],
                ),
                "{label}: stationary rest must equal dropped less remaining shift: {rested:?}"
            );
            assert_eq!(rested, dropped_laid);
        }
    }
}
