//! Touch selection in a terminal, as Godot's `TouchSelection.gd`: when a
//! selection made by touch ends, a translucent copy pill floats clear of it,
//! beside the end the finger last moved, and teardrop handles sit at both
//! ends.
//!
//! - Tapping the pill copies the selection and clears it. Nothing raises the
//!   keyboard or resizes.
//! - Dragging a handle moves that end; held at the top or bottom edge, it
//!   scrolls. The pill hides during the drag and returns after.
//! - A new touch on the workspace hides the pill; after a scroll it returns
//!   once the selection keeps still for REST. Typing, or a selection that is
//!   gone, hides everything.
//!
//! Only [`crate::direct_touch`] opens it, so a desktop mouse selection is
//! unchanged.
use super::*;
use graffitty_client_core::prompt_controls;
use graffitty_terminal_core::vt::{
    screen::TrackedGridRef,
    selection::{Order, Selection},
    terminal::{Point as VtPoint, PointCoordinate, PointSpace, ScrollViewport},
};

pub(crate) const PILL: [f32; 2] = [52., 40.];
/// Between the pill and the selected rows.
const GAP: f32 = 8.;
/// The handle's drop; its touch target is TARGET square.
pub(super) const RADIUS: f32 = 11.;
pub(super) const TARGET: f32 = 44.;
/// A handle this close to the top or bottom edge scrolls a row every SCROLL_EVERY.
const EDGE: f32 = 24.;
const SCROLL_EVERY: std::time::Duration = std::time::Duration::from_millis(60);
/// UIAccent.ACCENT.
pub(super) const ACCENT: u32 = 0xc6a0f6;
/// The pill's fill, (0.07, 0.09, 0.12) at 0.62: the text behind shows through.
const FILL: u32 = 0x12171f9e;
/// After a scroll lifts, the selection keeps still this long (a fling
/// included) before the pill returns.
const REST: std::time::Duration = std::time::Duration::from_millis(150);
/// TouchSelection.FADE: the pill fades in or out at this pace, linear.
const FADE: f32 = 0.12;
/// The held pill: UIAccent.ACTIVE at 0.9.
const PRESSED: u32 = 0x38264fe6;

/// The pill's fade (TouchSelection._show_pill): toward shown or hidden
/// since `at`, from opacity `from`, drawn at `spot`.
#[derive(Clone, Copy)]
struct Fade {
    shown: bool,
    at: std::time::Instant,
    from: f32,
    spot: [f32; 2],
}

impl Fade {
    fn alpha(&self, now: std::time::Instant) -> f32 {
        let step = now.saturating_duration_since(self.at).as_secs_f32() / FADE;
        if self.shown { (self.from + step).min(1.) } else { (self.from - step).max(0.) }
    }

    /// This frame's fade for a pill `wanted` at `spot`.
    fn next(fade: Option<Self>, wanted: bool, spot: Option<[f32; 2]>, now: std::time::Instant) -> Option<Self> {
        let mut fade = match fade {
            Some(fade) if fade.shown == wanted => fade,
            Some(fade) => Self { shown: wanted, at: now, from: fade.alpha(now), spot: fade.spot },
            None if wanted => Self { shown: true, at: now, from: 0., spot: [0.; 2] },
            None => return None,
        };
        if let Some(spot) = spot.filter(|_| wanted) {
            fade.spot = spot;
        }
        Some(fade).filter(|fade| fade.shown || fade.alpha(now) > 0.)
    }
}

/// The copy pill this frame: its opacity and spot, and whether it takes
/// taps (a fading-out pill does not).
#[derive(Clone, Copy)]
pub(crate) struct PillDraw {
    pub(crate) alpha: f32,
    spot: [f32; 2],
    pub(crate) live: bool,
}

#[derive(Default)]
pub(crate) struct TouchSelection {
    /// The pane whose selection is shown; `None` when nothing is.
    pane: Option<u64>,
    pill: bool,
    drag: Option<Drag>,
    scroll_task: Option<gpui::Task<()>>,
    /// The focused terminal's grid as drawn this frame.
    pub(crate) surface: Option<pointer::Surface>,
    /// Where things go this frame ([`place`]).
    placed: Option<Placed>,
    /// The contact that landed on the pill.
    pill_contact: Option<u64>,
    prompt_rows: graffitty_client_core::tools::prompt_selection::Prompts,
    prompt_motion: Option<gpui::Task<()>>,
    prompt_contact: Option<(u64, bool, bool, Bounds<Pixels>)>,
    prompt_spots: [Option<[f32; 2]>; 2],
    prompts: [[bool; 2]; 2],
    /// The pill goes by the end (else the start): the end the finger last
    /// moved.
    near_end: bool,
    /// Where the selecting finger lifted, until the frame that places the
    /// pill picks the nearer end from it.
    lifted: Option<[f32; 2]>,
    /// A scroll lifted: the pill returns once the handles keep still since then.
    rest_since: Option<std::time::Instant>,
    last_tips: [Option<[f32; 2]>; 2],
    /// The pill's fade, kept across frames.
    fade: std::cell::Cell<Option<Fade>>,
}

struct Drag {
    end: bool,
    contact: u64,
    /// From the finger to the handle's tip.
    offset: Point<Pixels>,
    finger: Point<Pixels>,
    /// The other end, which stays on its text.
    anchor: TrackedGridRef,
    rectangle: bool,
}

/// One frame's layout, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    /// Where each handle's corner touches the text: the start cell's bottom
    /// left, the end cell's bottom right. `None` while off screen.
    pub tips: [Option<[f32; 2]>; 2],
    /// The pill's top left.
    pub pill: [f32; 2],
    /// The terminal's rows on screen: x, y, width, height.
    pub clip: [f32; 4],
}

impl TouchSelection {
    /// A new touch began on the workspace: it may scroll, tap or select anew.
    pub(crate) fn workspace_touched(&mut self) {
        self.prompt_motion = None;
        self.pill = false;
        self.rest_since = None;
    }

    /// A scroll of `pane` takes over from a prompt arrow's easing there.
    pub(crate) fn stop_prompt_motion(&mut self, pane: u64) {
        if self.pane == Some(pane) {
            self.prompt_motion = None;
        }
    }

    /// A scroll or pan of the workspace lifted; a fling may still be moving it.
    pub(crate) fn view_released(&mut self) {
        if self.pane.is_some() {
            self.rest_since = Some(std::time::Instant::now());
        }
    }

    /// Hides everything until the next touch selection; the selection stays.
    pub(crate) fn close(&mut self) {
        self.prompt_rows = Default::default();
        self.pane = None;
        self.pill = false;
        self.cancel_contacts();
        self.placed = None;
        self.lifted = None;
        self.rest_since = None;
    }

    pub(super) fn cancel_contacts(&mut self) {
        self.prompt_motion = None;
        self.scroll_task = None;
        self.drag = None;
        self.pill_contact = None;
        self.prompt_contact = None;
    }

    /// Whether a visible handle needs another frame to detect the end of a scroll.
    pub(crate) fn resting(&self) -> bool {
        self.rest_since.is_some() && self.last_tips.iter().any(Option::is_some)
    }

    /// One frame's tips: a scroll's lift brings the pill back once they kept
    /// still for REST and one still shows.
    fn settle(&mut self, tips: [Option<[f32; 2]>; 2], now: std::time::Instant) {
        if let Some(since) = self.rest_since {
            if tips != self.last_tips {
                self.rest_since = Some(now);
            } else if now.duration_since(since) >= REST && tips.iter().any(Option::is_some) {
                self.rest_since = None;
                self.pill = true;
            }
        }
        self.last_tips = tips;
    }
}

/// The selection's ends as viewport cells `[column, row]` of the rows on
/// screen (`m.scroll` rows back), in reading order; each `None` while off
/// screen. `None` without a selection.
pub(crate) fn ends(m: &mut Mirror) -> Option<[Option<[u16; 2]>; 2]> {
    let back = m.scroll.ceil() as isize;
    m.vt.scroll_viewport(ScrollViewport::Delta(-back));
    let found = (|| {
        let selection = m.vt.selection().ok()??;
        let ordered = selection.to_ordered(&m.vt, Order::Forward).ok()?;
        let cell = |end| {
            m.vt.point_from_grid_ref(&end, PointSpace::Viewport).ok().flatten().map(|p| [p.x, p.y as u16])
        };
        Some([cell(ordered.start()), cell(ordered.end())])
    })();
    m.vt.scroll_viewport(ScrollViewport::Bottom);
    found
}

/// Starts dragging the end's handle (`end`) or the start's: the other end
/// is kept as a tracked reference, so it stays on its text.
fn grab(m: &Mirror, end: bool) -> Option<(TrackedGridRef, bool)> {
    let selection = m.vt.selection().ok()??;
    let ordered = selection.to_ordered(&m.vt, Order::Forward).ok()?;
    let fixed = if end { ordered.start() } else { ordered.end() };
    let at = m.vt.point_from_grid_ref(&fixed, PointSpace::Screen).ok()??;
    Some((m.vt.track_grid_ref(VtPoint::Screen(at)).ok()?, ordered.is_rectangle()))
}

/// Moves the dragged end to the cell whose corner is at `tip` (terminal
/// pixels of `cell` size): the start's bottom left, the end's bottom right.
/// `scroll` -1 or 1 first scrolls a row toward older or newer rows.
fn drag(m: &mut Mirror, anchor: &TrackedGridRef, end: bool, rectangle: bool, tip: [f32; 2], cell: [f32; 2], scroll: i8) -> Result<()> {
    let back = m.scroll.ceil();
    m.vt.scroll_viewport(ScrollViewport::Delta(-(back as isize)));
    let result = (|| -> Result<f32> {
        let before = m.vt.scrollbar()?.offset;
        if scroll != 0 {
            m.vt.scroll_viewport(ScrollViewport::Delta(isize::from(scroll)));
        }
        let moved = before as f32 - m.vt.scrollbar()?.offset as f32;
        let column = ((tip[0] / cell[0].max(1.)).round() as i32 - i32::from(end))
            .clamp(0, i32::from(m.columns.max(1)) - 1);
        let row = (tip[1] / cell[1].max(1.) - 0.5).floor().clamp(0., f32::from(m.rows.max(1)) - 1.);
        let Some(fixed) = anchor.snapshot(&m.vt)? else { return Ok(moved) };
        let moving = m.vt.grid_ref(VtPoint::Viewport(PointCoordinate { x: column as u16, y: row as u32 }))?;
        let selection = if end {
            Selection::new(fixed, moving, rectangle)
        } else {
            Selection::new(moving, fixed, rectangle)
        };
        m.vt.set_selection(Some(&selection))?;
        Ok(moved)
    })();
    m.vt.scroll_viewport(ScrollViewport::Bottom);
    // Only an edge tick's whole rows move the view; a smooth scroll's
    // fraction stays, so the row under the finger stays put (Godot keeps
    // `scroll_fraction`).
    m.scroll = (m.scroll + result?).max(0.);
    Ok(())
}

/// The handles' visible box (window pixels): the pane's rows as laid out,
/// not as drawn. `shift_rows` (a smooth scroll's fraction and the elastic
/// pull) moves the drawn rows and `origin` with them, but not the pane, as
/// Godot's `_visible_rect` uses the fixed terminal box.
fn visible_clip(origin: [f32; 2], shift_rows: f32, cell: [f32; 2], [columns, rows]: [u16; 2], tab_bar: f32, screen: [f32; 2]) -> [f32; 4] {
    let pane_top = origin[1] - shift_rows * cell[1];
    let left = origin[0].max(0.);
    let top = pane_top.max(tab_bar);
    let right = (origin[0] + f32::from(columns) * cell[0]).min(screen[0]);
    let bottom = (pane_top + f32::from(rows) * cell[1]).min(screen[1]);
    [left, top, (right - left).max(0.), (bottom - top).max(0.)]
}

/// Copy mode and Quick Select keep their own selection: no touch handles or
/// pill over them (Godot's `touch_selection` is empty then).
fn tools_own_selection(m: &Mirror) -> bool {
    m.tools.frozen() || m.tools.mode() == Some("quick_select")
}

/// The pill's text, then no selection, as Android clears it after Copy.
fn take_selection(m: &mut Mirror) -> Result<String> {
    let text = graffitty_client_core::tools::selected(&m.vt)?;
    m.vt.set_selection(None)?;
    Ok(text)
}

/// Where the handles and pill go for `ends` on a grid drawn at `origin` with
/// `cell` (window pixels), shown within `clip`, on a `screen` this size.
///
/// The pill stays clear of the selected text, on the side of `near_end`'s
/// end (the end the finger last moved): below the last row and its handles
/// for the end, above the first row for the start. The other side when the
/// screen has no room there; the middle of what shows of the selection when
/// neither has, as Android's toolbar does. Across, it is centered on that end.
pub(crate) fn place(ends: [Option<[u16; 2]>; 2], origin: [f32; 2], cell: [f32; 2], clip: [f32; 4], screen: [f32; 2], near_end: bool, project: impl Fn([f32; 2]) -> Option<[f32; 2]>) -> Placed {
    let corner = |[column, row]: [u16; 2], right: bool| {
        [origin[0] + (f32::from(column) + if right { 1. } else { 0. }) * cell[0], origin[1] + f32::from(row + 1) * cell[1]]
    };
    let inside = |[x, y]: [f32; 2]| {
        x >= clip[0] - 1. && x <= clip[0] + clip[2] + 1. && y >= clip[1] - 1. && y <= clip[1] + clip[3] + 1.
    };
    let corners = [ends[0].map(|c| corner(c, false)), ends[1].map(|c| corner(c, true))];
    let tips = corners.map(|corner| corner.filter(|&at| inside(at)).and_then(&project)
        .filter(|[x, y]| *x >= 0. && *x <= screen[0] && *y >= 0. && *y <= screen[1]));
    // Position the toolbar in window space, including the top edge of the
    // first selected row, which can lean independently of its bottom edge.
    let top = corners[0].and_then(|[x, y]| project([x, y - cell[1]])).map_or(clip[1], |at| at[1]);
    let bottom = corners[1].and_then(&project).map_or(clip[1] + clip[3], |at| at[1]);
    let by_end = match ends {
        [_, Some(_)] if near_end => true,
        [Some(_), _] => false,
        _ => true,
    };
    let center = corners[usize::from(by_end)].and_then(&project).map_or(clip[0] + clip[2] / 2., |at| at[0]);
    // The pill may leave the terminal: a short pane still has the screen.
    let below = bottom + 2. * RADIUS + GAP;
    let above = top - GAP - PILL[1];
    let fits_below = below + PILL[1] <= screen[1];
    let fits_above = above >= 0.;
    let y = match (by_end, fits_below, fits_above) {
        (true, true, _) | (false, true, false) => below,
        (_, false, false) => (top.max(clip[1]) + bottom.min(clip[1] + clip[3]) - PILL[1]) / 2.,
        _ => above,
    };
    let x = (center - PILL[0] / 2.).min(screen[0] - GAP - PILL[0]).max(GAP);
    let y = y.min(screen[1] - PILL[1]).max(0.);
    Placed { tips, pill: [x.round(), y.round()], clip }
}

impl Desktop {
    fn selection_prompts(&mut self) -> [[bool; 2]; 2] {
        let Some(id) = self.touch_selection.pane else { return Default::default() };
        let Some(m) = self.mirrors.get(&id) else { return Default::default() };
        self.touch_selection.prompt_rows.available(id, m)
    }

    fn move_selection_prompt(&mut self, end: bool, next: bool, cx: &mut Context<Self>) {
        let Some(id) = self.touch_selection.pane.filter(|id| Some(*id) == self.pane) else { return };
        // A fling still coasting must not carry the view off the prompt.
        self.end_scroll_motion(id);
        let Some(m) = self.mirrors.get_mut(&id) else { return };
        let motion = match self.touch_selection.prompt_rows.jump(id, m, end, next) {
            Ok(Some(motion)) => motion,
            Ok(None) => return,
            Err(error) => {
                self.result(Err(error), cx);
                return;
            }
        };
        self.touch_selection.near_end = end;
        self.touch_selection.fade.set(None);
        let result = self.refresh(id);
        self.result(result, cx);
        cx.notify();
        let started = std::time::Instant::now();
        self.touch_selection.prompt_motion = Some(cx.spawn(async move |ui, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            let moving = ui.update(cx, |ui, cx| {
                if ui.touch_selection.pane != Some(id) || ui.pane != Some(id) { return false; }
                let Some(m) = ui.mirrors.get_mut(&id) else { return false };
                let more = motion.advance(m, started.elapsed());
                let result = ui.refresh(id);
                ui.result(result, cx);
                cx.notify();
                more
            }).unwrap_or(false);
            if !moving { break; }
        }));
    }

    /// A touch ended on the workspace: if it left a selection in the focused
    /// terminal, show the pill and handles.
    /// `lifted`: where the finger lifted, which puts the pill by the nearer
    /// end (a drag upward ends at the start).
    pub(super) fn touch_selection_released(&mut self, lifted: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.touch_selection.drag.is_some() {
            return;
        }
        let Some(pane) = self.pane.filter(|&id| id < pane_id::CHROMIUM_BASE) else { return };
        let Some(m) = self.mirrors.get_mut(&pane) else { return };
        if ends(m).is_none() {
            return;
        }
        self.touch_selection.pane = Some(pane);
        self.touch_selection.pill = true;
        self.touch_selection.near_end = true;
        self.touch_selection.lifted = lifted.map(|p| [f32::from(p.x), f32::from(p.y)]);
        self.touch_selection.rest_since = None;
        cx.notify();
    }

    /// Lays out this frame's handles and pill, before the touch layer draws
    /// them; closes when the selection, its pane or the pane's focus is gone.
    pub(super) fn sync_touch_selection(&mut self, window: &Window, wall: flat_world::Wall) {
        let tab_bar = self.tab_bar_height();
        let key_strip = self.key_strip_reserve();
        let Some(pane) = self.touch_selection.pane else { return };
        let surface = self.touch_selection.surface.filter(|s| s.id == pane && self.pane == Some(pane));
        let pull = self.pull_rows(pane);
        let (Some(surface), Some(m)) = (surface, self.mirrors.get_mut(&pane)) else {
            self.touch_selection.close();
            return;
        };
        if tools_own_selection(m) {
            self.touch_selection.close();
            return;
        }
        let Some(found) = ends(m) else {
            self.touch_selection.close();
            return;
        };
        let cell = surface.cell.map(|n| n * surface.scale);
        let origin = [f32::from(surface.origin.x), f32::from(surface.origin.y)];
        let viewport = window.viewport_size();
        let screen = [f32::from(viewport.width), (f32::from(viewport.height) - key_strip).max(0.)];
        // `surface.origin` carries main.rs's `shift_rows`.
        let shift_rows = (m.scroll - m.scroll.ceil()) - pull;
        let clip = visible_clip(origin, shift_rows, cell, [m.columns, m.rows], tab_bar, screen);
        let bounds = self.flat_surface.get().map(|(bounds, _)| bounds);
        let project = |[x, y]: [f32; 2]| match bounds {
            Some(bounds) => wall.project(bounds, point(px(x), px(y)))
                .filter(|p| f32::from(p.y) >= tab_bar)
                .map(|p| [f32::from(p.x), f32::from(p.y)]),
            None => Some([x, y]),
        };
        let mut placed = place(found, origin, cell, clip, screen, self.touch_selection.near_end, project);
        if let Some(at) = self.touch_selection.lifted.take() {
            let distance = |tip: Option<[f32; 2]>| tip.map(|[x, y]| (x - at[0]).hypot(y - at[1]));
            if let Some(start) = distance(placed.tips[0])
                && distance(placed.tips[1]).is_none_or(|end| start < end)
            {
                self.touch_selection.near_end = false;
                placed = place(found, origin, cell, clip, screen, false, project);
            }
        }
        self.touch_selection.settle(placed.tips, std::time::Instant::now());
        if self.touch_selection.resting() {
            // Keeps checking for the rest while nothing else redraws.
            window.request_animation_frame();
        }
        self.touch_selection.placed = Some(placed);
        if self.touch_selection.pill && self.touch_selection.drag.is_none() {
            let prompts = self.selection_prompts();
            self.touch_selection.prompts = prompts;
            self.touch_selection.prompt_spots = if prompts.iter().flatten().any(|&enabled| enabled) {
                let [x, y] = placed.pill;
                prompt_controls::place(placed.tips, screen, tab_bar, cell[1], [x, y, PILL[0], PILL[1]])
            } else {
                [None; 2]
            };
        }
    }

    /// The handles and pill, in touch-layer (window) coordinates.
    pub(super) fn touch_selection_layer(&self, pill: Option<PillDraw>, pill_face: Option<AnyElement>, cx: &mut Context<Self>) -> Option<Div> {
        let placed = self.touch_selection.placed.filter(|_| self.touch_selection.pane.is_some());
        if placed.is_none() && pill.is_none() {
            return None;
        }
        let mut layer = div().absolute().inset_0();
        let tips = placed.map_or([None; 2], |placed| placed.tips);
        for (end, tip) in tips.iter().enumerate() {
            let Some([x, y]) = *tip else { continue };
            let end = end == 1;
            let left = (TARGET - 2. * RADIUS) / 2.;
            // The circle, and the square corner that points at the text.
            let corner = if end { left } else { left + RADIUS };
            let tip_x = if end { left } else { left + 2. * RADIUS };
            layer = layer.child(
                div()
                    .id(("touch-selection-handle", usize::from(end)))
                    .absolute()
                    .occlude()
                    .left(px((x - tip_x).round()))
                    .top(px(y.round()))
                    .size(px(TARGET))
                    .child(div().absolute().left(px(left)).top_0().size(px(2. * RADIUS)).rounded_full().bg(rgb(ACCENT)))
                    .child(div().absolute().left(px(corner)).top_0().size(px(RADIUS)).bg(rgb(ACCENT)))
                    .child(self.raw_touch(touch::RawTarget::SelectionHandle { end }, cx)),
            );
        }
        if let Some(PillDraw { alpha, spot: [x, y], live }) = pill {
            let held = live && self.touch_selection_held();
            layer = layer.child(
                div()
                    .id("touch-selection-copy")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(PILL[0]))
                    .h(px(PILL[1]))
                    .opacity(alpha)
                    .rounded_full()
                    .bg(rgba(if held { PRESSED } else { FILL }))
                    .border_1()
                    .border_color(rgba(0xffffff29))
                    .shadow_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(pill_face)
                    // A fading-out pill ignores taps (MOUSE_FILTER_IGNORE).
                    .when(live, |pill| {
                        pill.occlude()
                            .role(Role::Button)
                            .aria_label(self.label("Copy"))
                            .tooltip(crate::browser::hint(self.label("Copy")))
                            .child(self.raw_touch(touch::RawTarget::CopyPill, cx))
                            .on_a11y_action(gpui::accesskit::Action::Click, {
                                let entity = cx.entity().downgrade();
                                move |_, _, cx| {
                                    let _ = entity.update(cx, |ui, cx| {
                                        ui.copy_touch_selection(cx);
                                        cx.notify();
                                    });
                                }
                            })
                    }),
            );
        }
        if let Some(PillDraw { alpha, live: true, .. }) = pill {
            for (i, spot) in self.touch_selection.prompt_spots.iter().enumerate() {
                let Some([x, y]) = *spot else { continue };
                let end = i == 1;
                let mut pair = div().absolute().left(px(x)).top(px(y)).opacity(alpha)
                    .flex().rounded_full().bg(rgba(0x12171fe6)).shadow_md();
                for (j, next) in [false, true].into_iter().enumerate() {
                    let enabled = self.touch_selection.prompts[i][j];
                    let label = self.label(if next { "Next prompt" } else { "Previous prompt" });
                    let held = self.touch_selection.prompt_contact.is_some_and(|(_, e, n, _)| e == end && n == next);
                    let button = div().id(("selection-prompt", i * 2 + j)).occlude()
                        .size(px(prompt_controls::BUTTON)).flex().items_center().justify_center()
                        .rounded_full().when(enabled && held, |b| b.bg(rgba(PRESSED)))
                        .child(svg().path(if next { "chevron-down.svg" } else { "chevron-up.svg" })
                            .size(px(22.)).text_color(rgb(if enabled { ACCENT } else { 0x626472 })))
                        .child(self.raw_touch(touch::RawTarget::SelectionPrompt { end, next }, cx))
                        .when(enabled, |b| {
                            let owner = cx.weak_entity();
                            b.role(Role::Button).aria_label(label.clone()).tooltip(crate::browser::hint(label))
                                .on_a11y_action(gpui::accesskit::Action::Click, move |_, _, cx| {
                                    let _ = owner.update(cx, |ui, cx| ui.move_selection_prompt(end, next, cx));
                                })
                        });
                    pair = pair.child(button);
                }
                layer = layer.child(pair);
            }
        }
        Some(layer)
    }

    /// A finger holds the pill down.
    pub(super) fn touch_selection_held(&self) -> bool {
        self.touch_selection.pill_contact.is_some()
    }

    /// The pill this frame, fading in or out over [`FADE`]; None once it is
    /// gone. Its face is drawn by the touch-controls mod.
    pub(super) fn touch_selection_pill(&self, now: std::time::Instant) -> Option<PillDraw> {
        let selection = &self.touch_selection;
        let wanted = selection.pill && selection.drag.is_none() && selection.placed.is_some();
        let fade = Fade::next(selection.fade.get(), wanted, selection.placed.map(|placed| placed.pill), now);
        selection.fade.set(fade);
        fade.map(|fade| PillDraw { alpha: fade.alpha(now), spot: fade.spot, live: fade.shown })
    }

    /// A raw contact landed on a handle or the pill.
    pub(super) fn touch_selection_began(&mut self, target: &touch::RawTarget, id: u64, at: Point<Pixels>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.touch_selection.drag.is_some() || self.touch_selection.pill_contact.is_some() || self.touch_selection.prompt_contact.is_some() {
            return true;
        }
        match *target {
            touch::RawTarget::SelectionPrompt { end, next } => {
                self.touch_selection.prompt_contact = Some((id, end, next, bounds));
                cx.notify();
                true
            }
            touch::RawTarget::CopyPill => {
                self.touch_selection.pill_contact = Some(id);
                // The held pill tints.
                cx.notify();
                true
            }
            touch::RawTarget::SelectionHandle { end } => {
                let Some(pane) = self.touch_selection.pane else { return false };
                let Some(placed) = self.touch_selection.placed else { return false };
                let Some([x, y]) = placed.tips[usize::from(end)] else { return false };
                let Some((anchor, rectangle)) = self.mirrors.get(&pane).and_then(|m| grab(m, end)) else { return false };
                self.touch_selection.prompt_motion = None;
                self.touch_selection.drag = Some(Drag { end, contact: id, offset: point(px(x), px(y)) - at, finger: at, anchor, rectangle });
                self.touch_selection_scroll(window, cx);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Follows a handle's or the pill's contact; returns whether it was one.
    pub(super) fn touch_selection_contact(&mut self, e: &TouchEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((id, end, next, bounds)) = self.touch_selection.prompt_contact
            && id == e.id.0
        {
            if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                self.touch_selection.prompt_contact = None;
                if e.phase == TouchPhase::Ended && bounds.contains(&e.position)
                    && self.touch_selection.pill && self.touch_selection.prompts[end as usize][next as usize]
                {
                    self.move_selection_prompt(end, next, cx);
                }
                cx.notify();
            }
            return true;
        }
        if self.touch_selection.pill_contact == Some(e.id.0) {
            if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                self.touch_selection.pill_contact = None;
                cx.notify();
                let [x, y] = self.touch_selection.placed.map_or([f32::NAN; 2], |p| p.pill);
                let [px_, py] = [f32::from(e.position.x), f32::from(e.position.y)];
                let inside = px_ >= x && px_ <= x + PILL[0] && py >= y && py <= y + PILL[1];
                if e.phase == TouchPhase::Ended && inside {
                    self.copy_touch_selection(cx);
                }
            }
            return true;
        }
        if !self.touch_selection.drag.as_ref().is_some_and(|d| d.contact == e.id.0) {
            return false;
        }
        match e.phase {
            TouchPhase::Started => {}
            TouchPhase::Moved => {
                if let Some(drag) = self.touch_selection.drag.as_mut() {
                    drag.finger = e.position;
                }
                let result = self.drag_touch_handle(0, window);
                self.result(result, cx);
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.touch_selection.scroll_task = None;
                if let Some(drag) = self.touch_selection.drag.take() {
                    self.touch_selection.near_end = drag.end;
                }
                self.touch_selection.pill = true;
            }
            // Touchscreen contacts never take trackpad phases.
            _ => {}
        }
        cx.notify();
        true
    }

    /// The pill: copy the selection, clear it and hide everything.
    pub(super) fn copy_touch_selection(&mut self, cx: &mut Context<Self>) {
        let Some(pane) = self.touch_selection.pane else { return };
        self.touch_selection.close();
        let Some(m) = self.mirrors.get_mut(&pane) else { return };
        match take_selection(m) {
            Ok(text) if !text.is_empty() => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Ok(_) => {}
            Err(error) => self.messages.record(error.to_string()),
        }
        let result = self.refresh(pane);
        self.result(result, cx);
        cx.notify();
    }

    /// Moves the dragged end under its finger, first scrolling `scroll` rows.
    fn drag_touch_handle(&mut self, scroll: i8, _window: &Window) -> Result<()> {
        let Some(pane) = self.touch_selection.pane else { return Ok(()) };
        let Some(surface) = self.touch_selection.surface.filter(|s| s.id == pane) else { return Ok(()) };
        let Some(held) = self.touch_selection.drag.as_ref() else { return Ok(()) };
        let tip = self.unproject_wall(held.finger + held.offset);
        let at = [
            f32::from(tip.x - surface.origin.x) / surface.scale,
            f32::from(tip.y - surface.origin.y) / surface.scale,
        ];
        let Some(m) = self.mirrors.get_mut(&pane) else { return Ok(()) };
        drag(m, &held.anchor, held.end, held.rectangle, at, surface.cell, scroll)?;
        self.refresh(pane)
    }

    /// While a handle is held, one row every SCROLL_EVERY when it is at the
    /// top or bottom edge.
    fn touch_selection_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.touch_selection.scroll_task = Some(cx.spawn_in(window, async move |ui, cx| loop {
            cx.background_executor().timer(SCROLL_EVERY).await;
            let going = ui
                .update_in(cx, |ui, window, cx| {
                    let Some(drag) = ui.touch_selection.drag.as_ref() else { return false };
                    let Some(placed) = ui.touch_selection.placed else { return true };
                    let row = ui.touch_selection.surface.map_or(0., |s| s.cell[1] * s.scale);
                    let tip = f32::from(ui.unproject_wall(drag.finger + drag.offset).y);
                    let clip = placed.clip;
                    let direction = if tip < clip[1] + row + EDGE / 2. {
                        -1
                    } else if tip > clip[1] + clip[3] - EDGE {
                        1
                    } else {
                        0
                    };
                    if direction != 0 {
                        let result = ui.drag_touch_handle(direction, window);
                        ui.result(result, cx);
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !going {
                return;
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::{GAP, Mirror, PILL, PointCoordinate, RADIUS, REST, Selection, TouchSelection, VtPoint, drag, ends, grab, place, take_selection, tools_own_selection, visible_clip};

    #[test]
    fn the_pill_fades_in_and_out_over_its_fade_and_ignores_taps_while_fading_out() {
        use super::{FADE, Fade};
        use std::time::Duration;
        let start = std::time::Instant::now();
        let at = |s: f32| start + Duration::from_secs_f32(s);
        assert!(Fade::next(None, false, None, start).is_none());
        let shown = Fade::next(None, true, Some([5., 6.]), start).unwrap();
        assert_eq!((shown.alpha(start), shown.spot), (0., [5., 6.]));
        assert!((shown.alpha(at(FADE / 2.)) - 0.5).abs() < 1e-4);
        assert_eq!(shown.alpha(at(FADE)), 1.);
        // Hidden halfway in: it fades out from there, at the same pace, where it was.
        let hiding = Fade::next(Some(shown), false, None, at(FADE / 2.)).unwrap();
        assert!(!hiding.shown && hiding.spot == [5., 6.]);
        assert!(hiding.alpha(at(FADE * 0.75)) > 0.2);
        assert!(Fade::next(Some(hiding), false, None, at(FADE)).is_none());
    }

    fn mirror() -> Mirror {
        let mut m = Mirror::new(40, 10, (10, 20), Default::default()).unwrap();
        let lines: Vec<String> = (0..60).map(|i| format!("line {i:02} alpha beta")).collect();
        m.vt.vt_write(lines.join("\r\n").as_bytes());
        m
    }

    fn select(m: &mut Mirror, from: [u16; 2], to: [u16; 2]) {
        let a = m.vt.grid_ref(VtPoint::Viewport(PointCoordinate { x: from[0], y: u32::from(from[1]) })).unwrap();
        let b = m.vt.grid_ref(VtPoint::Viewport(PointCoordinate { x: to[0], y: u32::from(to[1]) })).unwrap();
        let selection = Selection::new(a, b, false);
        m.vt.set_selection(Some(&selection)).unwrap();
    }

    #[test]
    fn ends_are_reported_in_reading_order() {
        let mut m = mirror();
        assert_eq!(ends(&mut m), None, "no selection, no ends");
        select(&mut m, [9, 4], [2, 3]);
        assert_eq!(ends(&mut m), Some([Some([2, 3]), Some([9, 4])]));
    }

    #[test]
    fn dragging_a_handle_moves_only_its_end() {
        let mut m = mirror();
        select(&mut m, [2, 3], [9, 3]);
        let (anchor, rectangle) = grab(&m, true).unwrap();
        // The end's tip is a cell's bottom right corner.
        drag(&mut m, &anchor, true, rectangle, [13. * 10., 5. * 20.], [10., 20.], 0).unwrap();
        assert_eq!(ends(&mut m), Some([Some([2, 3]), Some([12, 4])]));
        // Past the start, the selection runs the other way and stays whole.
        drag(&mut m, &anchor, true, rectangle, [1. * 10., 2. * 20.], [10., 20.], 0).unwrap();
        assert_eq!(ends(&mut m), Some([Some([0, 1]), Some([2, 3])]));
        let (anchor, rectangle) = grab(&m, false).unwrap();
        drag(&mut m, &anchor, false, rectangle, [5. * 10., 3. * 20.], [10., 20.], 0).unwrap();
        assert_eq!(ends(&mut m), Some([Some([5, 2]), Some([2, 3])]), "the start's tip is a cell's bottom left corner");
    }

    #[test]
    fn a_handle_held_at_the_top_scrolls_into_history() {
        let mut m = mirror();
        select(&mut m, [2, 3], [9, 3]);
        let (anchor, rectangle) = grab(&m, false).unwrap();
        for _ in 0..4 {
            drag(&mut m, &anchor, false, rectangle, [20., 0.], [10., 20.], -1).unwrap();
        }
        assert_eq!(m.scroll, 4., "four rows back");
        // The end stayed on its text, now four rows lower; the start is on the top row.
        assert_eq!(ends(&mut m), Some([Some([2, 0]), Some([9, 7])]));
    }

    /// r74 #1: a drag mid smooth scroll keeps the fraction; an edge tick
    /// moves exactly one row (Godot `touch_selection_drag`).
    #[test]
    fn dragging_a_handle_mid_scroll_keeps_the_row_under_it() {
        let mut m = mirror();
        m.scroll = 2.25;
        select(&mut m, [2, 3], [9, 3]);
        let (anchor, rectangle) = grab(&m, true).unwrap();
        drag(&mut m, &anchor, true, rectangle, [13. * 10., 5. * 20.], [10., 20.], 0).unwrap();
        assert_eq!(m.scroll, 2.25, "no snap to the next whole row");
        drag(&mut m, &anchor, true, rectangle, [13. * 10., 5. * 20.], [10., 20.], -1).unwrap();
        assert_eq!(m.scroll, 3.25, "one row back, same fraction");
        drag(&mut m, &anchor, true, rectangle, [13. * 10., 5. * 20.], [10., 20.], 1).unwrap();
        assert_eq!(m.scroll, 2.25);
    }

    /// r74 #2: the clip is the pane, whatever the drawn rows' shift.
    #[test]
    fn the_handle_clip_stays_on_the_pane_while_rows_shift() {
        // A 40x10 pane at y 40, 10x20 cells, on a 400x300 screen.
        let pane = [0., 40., 400., 200.];
        let clip = |origin_y: f32, shift: f32| visible_clip([0., origin_y], shift, [10., 20.], [40, 10], 30., [400., 300.]);
        assert_eq!(clip(40., 0.), pane);
        assert_eq!(clip(40. - 15., -0.75), pane, "a smooth scroll's fraction");
        assert_eq!(clip(40. - 50., -2.5), pane, "an upward elastic pull");
        assert_eq!(clip(40. + 30., 1.5), pane, "a downward pull");
        // A corner pulled above the pane top gets no handle.
        let placed = place([Some([2, 0]), Some([9, 4])], [0., -10.], [10., 20.], clip(-10., -2.5), [400., 300.], true, Some);
        assert_eq!(placed.tips[0], None, "its row is drawn above the pane");
        assert!(placed.tips[1].is_some());
    }

    /// r74 #3: Copy Mode keeps its own selection, so the touch handles close.
    #[test]
    fn copy_mode_takes_over_from_the_touch_selection() {
        let mut m = mirror();
        select(&mut m, [2, 3], [9, 3]);
        assert!(!tools_own_selection(&m));
        m.with_tool_viewport(|tools, vt| tools.start(vt, "copy_mode", "")).unwrap();
        assert!(tools_own_selection(&m));
    }

    #[test]
    fn copying_after_crossing_a_handle_takes_the_reversed_range_once() {
        let mut m = mirror();
        select(&mut m, [6, 9], [12, 9]);
        let (anchor, rectangle) = grab(&m, true).unwrap();
        drag(&mut m, &anchor, true, rectangle, [10., 200.], [10., 20.], 0).unwrap();
        assert_eq!(ends(&mut m), Some([Some([0, 9]), Some([6, 9])]));
        assert_eq!(take_selection(&mut m).unwrap(), "line 59");
        assert!(take_selection(&mut m).unwrap().is_empty());
        assert_eq!(ends(&mut m), None);
    }

    #[test]
    fn copying_takes_the_text_and_clears_the_selection() {
        let mut m = mirror();
        select(&mut m, [0, 9], [6, 9]);
        let text = take_selection(&mut m).unwrap();
        assert_eq!(text, "line 59");
        assert_eq!(ends(&mut m), None);
    }

    #[test]
    fn the_pill_stays_clear_of_the_selection_beside_the_end_last_moved() {
        // A terminal at y 40..240 on a 400x300 screen, 10x20 cells.
        let clip = [0., 40., 400., 200.];
        let at = |ends, near_end| place(ends, [0., 40.], [10., 20.], clip, [400., 300.], near_end, Some);
        let placed = at([Some([2, 5]), Some([9, 5])], true);
        assert_eq!(placed.tips, [Some([20., 160.]), Some([100., 160.])], "handles sit on the outer corners");
        let below = 160. + 2. * RADIUS + GAP;
        let above = 140. - GAP - PILL[1];
        assert_eq!(placed.pill, [(100. - PILL[0] / 2.).round(), below], "by the end: below its row and handles, centered on it");
        assert_eq!(at([Some([2, 5]), Some([9, 5])], false).pill, [(20f32 - PILL[0] / 2.).max(GAP).round(), above], "by the start: above");
        // No room above on the screen: the start's pill goes below instead.
        assert_eq!(at([Some([2, 0]), Some([9, 0])], false).pill[1], 60. + 2. * RADIUS + GAP);
        // No room below the end: above.
        assert_eq!(at([Some([2, 9]), Some([9, 9])], true).pill[1], 220. - GAP - PILL[1]);
        // Neither side of the screen has room: the middle of the visible selection.
        let tall = place([Some([2, 0]), Some([9, 9])], [0., 40.], [10., 20.], clip, [400., 260.], true, Some);
        assert_eq!(tall.pill[1], ((40. + 240. - PILL[1]) / 2f32).round());
        // An end scrolled off has no handle; the pill goes by the other.
        let scrolled = at([None, Some([9, 0])], false);
        assert_eq!(scrolled.tips[0], None);
        assert_eq!(scrolled.pill[0], (100. - PILL[0] / 2.).round());
    }

    #[test]
    fn curved_wall_handle_returns_to_its_terminal_cell_corner() {
        use gpui::{Bounds, point, px, size};
        let wall = crate::flat_world::Wall {
            tilt: [-0.10, 0.06].into(),
            curvature: 0.12,
            ..Default::default()
        };
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(800.), px(600.)));
        let project = |[x, y]: [f32; 2]| wall.project(bounds, point(px(x), px(y)))
            .map(|at| [f32::from(at.x), f32::from(at.y)]);
        let placed = place([Some([4, 3]), Some([17, 10])], [80., 100.], [12., 20.],
            [80., 100., 500., 400.], [800., 640.], true, project);
        for (tip, expected) in placed.tips.into_iter().zip([[128., 180.], [296., 320.]]) {
            let [x, y] = tip.unwrap();
            assert!((x - expected[0]).hypot(y - expected[1]) > 1.);
            let back = wall.unproject(bounds, point(px(x), px(y))).unwrap();
            assert!((f32::from(back.x) - expected[0]).hypot(f32::from(back.y) - expected[1]) < 0.05);
        }
    }

    #[test]
    fn the_pill_returns_once_a_scroll_settles() {
        let mut selection = TouchSelection { pane: Some(1), ..Default::default() };
        let t = std::time::Instant::now();
        let tips = |y: f32| [Some([20., y]), Some([100., y])];
        selection.view_released();
        let since = selection.rest_since.unwrap();
        selection.settle(tips(160.), since);
        selection.settle(tips(150.), since + REST);
        assert!(!selection.pill, "a fling still moving keeps it hidden");
        selection.settle(tips(150.), since + REST + REST / 2);
        assert!(!selection.pill, "not yet still for REST");
        selection.settle(tips(150.), since + REST * 2);
        assert!(selection.pill && !selection.resting(), "back once still");
        // Scrolled off entirely, it waits until a handle is back on screen.
        selection.pill = false;
        selection.view_released();
        let since = selection.rest_since.unwrap();
        selection.settle([None, None], since);
        selection.settle([None, None], since + REST * 3);
        assert!(!selection.pill && !selection.resting(), "offscreen handles need no animation frames");
        selection.settle(tips(40.), since + REST * 4);
        selection.settle(tips(40.), since + REST * 6);
        assert!(selection.pill);
        // A new touch cancels the wait.
        let mut selection = TouchSelection { pane: Some(1), ..Default::default() };
        selection.view_released();
        selection.workspace_touched();
        selection.settle(tips(40.), t + REST * 9);
        assert!(!selection.pill && !selection.resting());
        // Nothing shown, nothing to bring back.
        let mut idle = TouchSelection::default();
        idle.view_released();
        assert!(!idle.resting());
    }
}
