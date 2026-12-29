//! What a checkpoint holds, drawn as the workspace seen from afar: a tab row
//! over the shown tab's panes and graph. Agents' marks stand in for terminals.
//! Drag, scroll, pinch and wheel move the map.
use super::super::*;
use gpui::{AnyElement, PinchEvent, Role, SharedString, TouchId};
use graffitty_client_core::programs;
use graffitty_scene_core::{
    checkpoint_camera::{self as camera, Camera, Projection},
    glam::Vec2,
    workspace_outline,
};
use graffitty_workspace_core::checkpoint_preview::{Pane, PaneKind, Preview, Session, Tab};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

const EDGE: u32 = 0x515c6c;
const ACCENT: u32 = 0xc6a0f6;
const DIM: u32 = 0x9aa9b9;
const SHADE: f32 = 0.72;
/// A title is never drawn smaller than this share of the workspace's size.
const TITLE: f32 = 0.62;
/// The same for ports and wires.
const GRAPH: f32 = 0.5;
/// Main View's outline and the height of its name, at every zoom.
const OUTLINE: f32 = 2.5;
const NAME: f32 = 17.;
/// A pinch whose end never arrived stops swallowing scrolls after this long.
const PINCH_STALE: Duration = Duration::from_millis(250);
/// Four corners: show everything.
const FIT_ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"/></svg>"#;

/// The previewed checkpoint, and where the user is in it.
#[derive(Default)]
pub(super) struct PreviewView {
    preview: Option<Rc<Preview>>,
    /// Shared with the painted map's listeners.
    shown: Rc<RefCell<Shown>>,
}

#[derive(Default)]
struct Shown {
    session: String,
    /// The tab last shown in each session.
    tabs: HashMap<String, u64>,
    row: ScrollHandle,
    map: Map,
    /// The graph's routes, kept between frames.
    graph: graph::Editor,
}

/// The map's camera and the gesture that moves it.
#[derive(Default)]
struct Map {
    camera: Camera,
    /// What a fit shows; empty until the tab is drawn.
    content: [f32; 4],
    bounds: Bounds<Pixels>,
    /// The dialog that shows the map: the only view a gesture redraws.
    view: Option<EntityId>,
    /// The last move, or press, on the map.
    moved: Cell<Option<Instant>>,
    /// The mouse button is down, last seen here.
    grab: Option<Point<Pixels>>,
    /// Whether the scroll gesture in progress began on the map.
    scrolling: Option<bool>,
    /// The rest of a coast no longer moves the map: something else did since.
    rested: bool,
    /// The finger that stopped a coast on the Fit button.
    braked: Option<TouchId>,
    pinch: Option<PinchTrack>,
    fingers: Fingers,
    /// The last eased frame.
    ticked: Option<Instant>,
}

struct PinchTrack {
    scale: f32,
    at: Instant,
}

impl PreviewView {
    /// Shows all of `preview`, on the same session and tab if they are still there.
    pub(super) fn set(&mut self, preview: Preview) {
        let mut shown = self.shown.borrow_mut();
        if !preview.sessions.iter().any(|s| s.id == shown.session) {
            shown.session = preview.sessions.first().map(|s| s.id.clone()).unwrap_or_default();
        }
        shown.moved_tab(&preview);
        drop(shown);
        self.preview = Some(Rc::new(preview));
    }

    pub(super) fn show_session(&mut self, id: &str) {
        let Some(preview) = &self.preview else { return };
        let mut shown = self.shown.borrow_mut();
        if shown.session != id && preview.sessions.iter().any(|s| s.id == id) {
            shown.session = id.to_owned();
            shown.moved_tab(preview);
        }
    }

    /// A macOS trackpad pinch that began at `began`; whether the map took it.
    fn pinch(&self, factor: f32, at: Point<Pixels>, delta: [f32; 2], began: Point<Pixels>) -> bool {
        let map = &mut self.shown.borrow_mut().map;
        let took = self.preview.is_some() && map.bounds.contains(&began);
        if took {
            let at = map.local(at);
            map.gesture(factor, at, delta.into());
        }
        took
    }

    /// Whether the map moved this recently.
    pub(super) fn moved_within(&self, time: Duration) -> bool {
        self.shown.borrow().map.moved.get().is_some_and(|at| at.elapsed() < time)
    }

    pub(super) fn session(&self) -> Option<&Session> {
        self.shown.borrow().session_of(self.preview.as_ref()?)
    }
}

impl Shown {
    fn session_of<'a>(&self, preview: &'a Preview) -> Option<&'a Session> {
        preview.sessions.iter().find(|s| s.id == self.session)
    }

    /// The tab chosen here, else the one the session showed, else its first.
    fn tab_of<'a>(&self, preview: &'a Preview) -> Option<(&'a Session, &'a Tab)> {
        let session = self.session_of(preview)?;
        let find = |id: Option<u64>| session.tabs.iter().find(|tab| Some(tab.id) == id);
        let tab = find(self.tabs.get(&session.id).copied())
            .or_else(|| find(session.active))
            .or_else(|| session.tabs.first())?;
        Some((session, tab))
    }

    /// Another tab is on show: all of it, with its button in sight.
    fn moved_tab(&mut self, preview: &Preview) {
        self.map.reset();
        self.graph = Default::default();
        if let Some((session, tab)) = self.tab_of(preview)
            && let Some(at) = session.tabs.iter().position(|t| t.id == tab.id)
        {
            self.row.scroll_to_item(at);
        }
    }
}

fn vec(at: Point<Pixels>) -> Vec2 {
    Vec2::new(f32::from(at.x), f32::from(at.y))
}

impl Map {
    fn viewport(&self) -> Vec2 {
        Vec2::new(f32::from(self.bounds.size.width), f32::from(self.bounds.size.height))
    }

    fn local(&self, at: Point<Pixels>) -> Vec2 {
        vec(at - self.bounds.origin)
    }

    fn projection(&self) -> Projection {
        self.camera.projection(self.content, self.viewport())
    }

    fn gesture(&mut self, factor: f32, anchor: Vec2, delta: Vec2) {
        let viewport = self.viewport();
        self.camera.gesture(factor, anchor, delta, self.content, viewport);
    }

    fn redraw(&self, cx: &mut App) {
        self.moved.set(Some(Instant::now()));
        if let Some(view) = self.view {
            cx.notify(view);
        }
    }

    fn pan(&mut self, delta: Vec2) {
        self.gesture(1., Vec2::ZERO, delta);
    }

    /// Another tab: all of it, at once.
    fn reset(&mut self) {
        self.camera = Camera::default();
        self.content = [0.; 4];
        self.rested = true;
    }

    fn fit(&mut self) {
        self.grab = None;
        self.rested = true;
        let viewport = self.viewport();
        self.camera.fit(self.content, viewport);
    }

    /// Whether the map took this scroll.
    fn scroll(&mut self, e: &ScrollEvent, over: bool, line: Pixels) -> bool {
        let owns = match e.touch_phase {
            TouchPhase::Unphased => over,
            TouchPhase::Started => *self.scrolling.insert(over),
            _ => self.scrolling.unwrap_or(over),
        };
        if !owns {
            return false;
        }
        if matches!(e.touch_phase, TouchPhase::MomentumStarted | TouchPhase::MomentumMoved | TouchPhase::MomentumEnded) {
            if self.rested {
                return true;
            }
        } else {
            self.rested = false;
        }
        // A trackpad may report a pinch as scrolling too.
        if self.pinch.as_ref().is_some_and(|p| p.at.elapsed() < PINCH_STALE) || self.fingers.claimed {
            return true;
        }
        let at = self.local(e.position);
        if framing::zoom_modifier(e) {
            match framing::scroll_zoom(e) {
                (_, notches) if notches != 0. => {
                    let viewport = self.viewport();
                    self.camera.notch(notches, at, self.content, viewport);
                }
                (factor, _) => self.gesture(factor, at, Vec2::ZERO),
            }
        } else {
            let delta = vec(e.delta.pixel_delta(line));
            if delta != Vec2::ZERO {
                self.pan(delta);
            }
        }
        true
    }

    /// GPUI drops a tap that stops a coast. On the Fit button it counts:
    /// whether this contact, now lifted from the button, presses it.
    fn fit_tapped(&mut self, id: TouchId, phase: TouchPhase, braking: bool, over: bool) -> bool {
        match phase {
            TouchPhase::Started if braking && over => self.braked = Some(id),
            TouchPhase::Ended if self.braked == Some(id) => {
                self.braked = None;
                return over;
            }
            TouchPhase::Cancelled if self.braked == Some(id) => self.braked = None,
            _ => {}
        }
        false
    }

    /// Whether the map took this trackpad pinch.
    fn pinched(&mut self, e: &PinchEvent, over: bool) -> bool {
        if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            return self.pinch.take().is_some();
        }
        // iOS reports two fingers on the screen here too; `fingers` has them.
        if !self.fingers.down.is_empty() {
            return true;
        }
        if e.phase == TouchPhase::Started || self.pinch.is_none() {
            self.pinch = over.then(|| PinchTrack { scale: 1., at: Instant::now() });
        }
        let Some(track) = &mut self.pinch else { return false };
        track.at = Instant::now();
        // Linux reports steps of the whole gesture's scale, others of the last one.
        let factor = if cfg!(target_os = "linux") {
            let old = track.scale;
            track.scale = (old + e.delta).max(1e-3);
            track.scale / old
        } else {
            1. + e.delta
        };
        let at = self.local(e.position);
        self.gesture(factor, at, Vec2::ZERO);
        true
    }
}

/// Fingers on the map. One finger stays with GPUI, which scrolls, coasts and
/// taps. From the second on, the map owns them all until the last one lifts.
#[derive(Default)]
struct Fingers {
    down: Vec<(TouchId, Vec2)>,
    claimed: bool,
}

/// What a contact did to the map.
#[derive(Debug, PartialEq)]
enum Touched {
    /// Not the map's: GPUI handles it.
    Pass,
    /// The map's. `Some` also takes this earlier finger from GPUI.
    Took(Option<TouchId>),
    Moved { factor: f32, anchor: Vec2, delta: Vec2 },
}

impl Fingers {
    fn touch(&mut self, id: TouchId, phase: TouchPhase, at: Vec2, over: bool) -> Touched {
        let known = self.down.iter().position(|(finger, _)| *finger == id);
        match (phase, known) {
            (TouchPhase::Started, _) => {
                // A finger that starts again never reported its lift.
                self.down.retain(|(finger, _)| *finger != id);
                if self.down.is_empty() {
                    self.claimed = false;
                }
                if !over {
                    return Touched::Pass;
                }
                self.down.push((id, at));
                if self.down.len() == 1 {
                    return Touched::Pass;
                }
                let first = (!std::mem::replace(&mut self.claimed, true)).then(|| self.down[0].0);
                Touched::Took(first)
            }
            (TouchPhase::Moved, Some(i)) => {
                let old = self.down.clone();
                self.down[i].1 = at;
                if !self.claimed {
                    return Touched::Pass;
                }
                let (factor, anchor, delta) = match (&old[..], &self.down[..]) {
                    ([(_, a), (_, b), ..], [(_, c), (_, d), ..]) => camera::pinch([*a, *b], [*c, *d]),
                    _ => (1., old[i].1, at - old[i].1),
                };
                Touched::Moved { factor, anchor, delta }
            }
            (TouchPhase::Ended | TouchPhase::Cancelled, Some(i)) => {
                self.down.remove(i);
                let claimed = self.claimed;
                self.claimed &= !self.down.is_empty();
                if claimed { Touched::Took(None) } else { Touched::Pass }
            }
            _ => Touched::Pass,
        }
    }
}

/// Shows the whole tab. A coast would carry it away again.
fn fit(shown: &Rc<RefCell<Shown>>, window: &mut Window, cx: &mut App) {
    window.stop_touch_momentum();
    shown.borrow_mut().map.fit();
    ease(shown, window, cx);
}

/// Draws the next frames while the camera eases.
fn ease(shown: &Rc<RefCell<Shown>>, window: &mut Window, cx: &mut App) {
    let mut state = shown.borrow_mut();
    state.map.redraw(cx);
    if !state.map.camera.moving() || state.map.ticked.is_some() {
        return;
    }
    state.map.ticked = Some(Instant::now());
    let shown = shown.clone();
    window.on_next_frame(move |window, cx| {
        {
            let map = &mut shown.borrow_mut().map;
            let dt = map.ticked.take().map_or(0., |at| at.elapsed().as_secs_f32());
            let viewport = map.viewport();
            map.camera.advance(dt, map.content, viewport);
        }
        ease(&shown, window, cx);
    });
}

/// The map's input. The listeners last until the next frame's paint.
fn listen(shown: &Rc<RefCell<Shown>>, hitbox: Hitbox, window: &mut Window) {
    let grabbed = shown.borrow().map.grab.is_some();
    window.set_cursor_style(if grabbed { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }, &hitbox);

    let (state, over) = (shown.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && over.is_hovered(window) {
            if e.click_count == 2 {
                return fit(&state, window, cx);
            }
            window.stop_touch_momentum();
            let map = &mut state.borrow_mut().map;
            map.grab = Some(e.position);
            map.rested = true;
            map.redraw(cx);
        }
    });
    let state = shown.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
        let map = &mut state.borrow_mut().map;
        let Some(grab) = map.grab.filter(|_| phase == DispatchPhase::Capture) else { return };
        // A release outside the window ends the drag at the next move.
        if e.pressed_button == Some(MouseButton::Left) {
            map.pan(vec(e.position - grab));
            map.grab = Some(e.position);
            cx.stop_propagation();
        } else {
            map.grab = None;
        }
        map.redraw(cx);
    });
    let state = shown.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
        let map = &mut state.borrow_mut().map;
        if phase == DispatchPhase::Capture && map.grab.take().is_some() {
            map.redraw(cx);
        }
    });
    let (state, over) = (shown.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let hovered = over.is_hovered(window);
            let took = state.borrow_mut().map.scroll(e, hovered, window.line_height());
            if took {
                cx.stop_propagation();
                ease(&state, window, cx);
            }
        }
    });
    let (state, over) = (shown.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &PinchEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let hovered = over.is_hovered(window);
            let took = state.borrow_mut().map.pinched(e, hovered);
            if took {
                cx.stop_propagation();
                state.borrow().map.redraw(cx);
            }
        }
    });
    let state = shown.clone();
    window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture {
            return;
        }
        let over = hitbox.is_hovered_at(e.position, window);
        let map = &mut state.borrow_mut().map;
        let at = map.local(e.position);
        match map.fingers.touch(e.id, e.phase, at, over) {
            Touched::Pass => return,
            Touched::Took(first) => {
                if let Some(first) = first {
                    window.cancel_touch(first);
                }
            }
            Touched::Moved { factor, anchor, delta } => map.gesture(factor, anchor, delta),
        }
        cx.stop_propagation();
        map.redraw(cx);
    });
}

fn kind_icon(kind: PaneKind) -> &'static str {
    match kind {
        PaneKind::Terminal => "square-terminal.svg",
        PaneKind::Filetree => "folder-tree.svg",
        PaneKind::Chromium => "chromium-white.svg",
        PaneKind::Node => "settings.svg",
    }
}

fn kind_name(kind: PaneKind) -> &'static str {
    match kind {
        PaneKind::Terminal => "Terminal",
        PaneKind::Filetree => "Filetree",
        PaneKind::Chromium => "Chromium",
        PaneKind::Node => "Node",
    }
}

/// An agent's logo in its own colours, as the Agents panel shows it. Rasters
/// step by 16 px, so a zoom does not draw a new one every frame.
fn logo(file: &str, side: f32, window: &Window, cx: &App) -> Option<AnyElement> {
    let raster = (side / 16.).ceil().max(1.) * 16.;
    let own = graffitty_mods::Color { r: 1., g: 1., b: 1., a: 1. };
    let image = mod_panel::svg_icon(file, own, [raster; 2], window.scale_factor(), false, cx)?;
    Some(img(image).flex_none().size(px(side)).into_any_element())
}

/// A pane's words, already localized.
struct Card {
    title: SharedString,
    /// The agent's name and logo file.
    agent: Option<programs::Program>,
    /// Folder or pages.
    detail: Vec<SharedString>,
}

/// The workspace's own pane and world colours.
#[derive(Clone, Copy)]
struct Look {
    background: Rgba,
    fill: Rgba,
    radius: f32,
}

/// A pane header's title at `scale` times its size in the workspace.
fn title(text: &SharedString, width: f32, zoom: f32, scale: f32, window: &Window) -> Div {
    let part = |text: SharedString, left: f32, width: f32| {
        div().absolute().top_0().h_full().left(px(left)).w(px(width.max(0.))).overflow_hidden()
            .child(pane_header::title_text(window, text, zoom, scale, 0.))
    };
    let line = div().absolute().top_0().left(px(8. * zoom)).w(px(width)).h(px(pane_header::HEIGHT * scale));
    if title::line_width(text, window) * scale + 2. * zoom <= width {
        return line.child(part(text.clone(), 0., width));
    }
    let dots = title::ellipsis_width(window) * scale + 2. * zoom;
    line.child(part(text.clone(), 0., width - dots)).child(part("…".into(), (width - dots).max(0.), dots))
}

impl Card {
    fn mark(&self, kind: PaneKind, side: f32, window: &Window, cx: &App) -> AnyElement {
        let agent = self.agent.as_ref().and_then(|agent| logo(agent.logo?, side, window, cx));
        agent.unwrap_or_else(|| {
            svg()
                .path(kind_icon(kind))
                .flex_none()
                .size(px(side))
                .text_color(rgb(if self.agent.is_some() { ACCENT } else { 0x6f7b8b }))
                .into_any_element()
        })
    }

    /// What the pane's surface holds. Small panes drop their details first,
    /// then their title; the mark stays.
    fn draw(&self, index: usize, pane: &Pane, view: Projection, window: &Window, cx: &App) -> AnyElement {
        let [x, y, w, h] = view.rect(pane.rect);
        let text = (13. * view.zoom).clamp(10., 26.);
        let scale = view.zoom.clamp(TITLE, 1.);
        let head = pane_header::title_band(view.zoom, scale, pane.rect[3], true);
        let titled = w >= 44. && h >= head + 6.;
        let body = if titled { h - head } else { h };
        let large = titled && body >= 30.;
        let mark = (body.min(w) * if large { 0.42 } else { 0.6 }).clamp(6., (150. * view.zoom).clamp(72., 180.));
        let mut room = body - mark - 8.;
        let mut lines = Vec::new();
        if large && w >= 64. {
            let agent = self.agent.iter().map(|agent| (SharedString::from(agent.name.clone()), 0xe6dcf7));
            for (line, color) in agent.chain(self.detail.iter().map(|line| (line.clone(), DIM))) {
                room -= text * 1.4;
                if room < 0. {
                    break;
                }
                lines.push((line, color));
            }
        }
        let name = match &self.agent {
            Some(agent) => format!("{} · {}", self.title, agent.name),
            None => self.title.to_string(),
        };
        div()
            .id(("checkpoint-pane", index))
            .role(Role::Group)
            .aria_label(SharedString::from(name))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w.max(2.)))
            .h(px(h.max(2.)))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .text_size(px(text))
            .line_height(px(text * 1.4))
            .when(titled, |card| card.pt(px(head)).child(title(&self.title, w - 16. * view.zoom, view.zoom, scale, window)))
            .child(self.mark(pane.kind, mark, window, cx))
            .children(lines.into_iter().enumerate().map(|(i, (line, color))| {
                div()
                    .max_w_full()
                    .px(px(text * 0.6))
                    .when(i == 0, |d| d.mt(px(4.)))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    // A folder's end says the most.
                    .map(|d| if pane.kind == PaneKind::Chromium { d.text_ellipsis() } else { d.text_ellipsis_start() })
                    .text_color(rgb(color))
                    .child(line)
            }))
            .into_any_element()
    }
}

/// The tab as the workspace draws it, then Main View's outline and name.
fn scene(tab: &Tab, name: &SharedString, cards: &[Card], graph: &graph::Editor, look: Look, view: Projection, bounds: Bounds<Pixels>, window: &Window, cx: &App) -> AnyElement {
    let size = vec(bounds.bottom_right() - bounds.origin);
    let seen = |rect: [f32; 4]| {
        let [x, y, w, h] = view.rect(rect);
        x < size.x && y < size.y && x + w > 0. && y + h > 0.
    };
    let [x, y, w, h] = view.rect(tab.area);
    // Around the panes, so that it hides none of them.
    let main = |edge: f32| div().absolute().left(px(x - edge)).top(px(y - edge)).w(px(w + 2. * edge)).h(px(h + 2. * edge));
    let origin = vec(bounds.origin) + view.offset;
    let workspace = mod_panel::Workspace::new(window, view.zoom, origin.to_array(), bounds.top().into());
    let surface = |pane: &Pane| {
        framing::PaneSurface {
            rect: view.rect(pane.rect),
            radius: look.radius,
            scale: view.zoom,
            borders: pane.borders,
            oversampling: workspace.oversampling(),
            fill: look.fill,
        }
        .paint(workspace, framing::World::Flat2D)
    };
    let glow = tab.panes.iter().find(|pane| pane.key == tab.focused).map(|pane| {
        let [x, y, w, h] = view.rect(pane.rect);
        let bounds = Bounds::new(point(px(x), px(y)), gpui::size(px(w), px(h)));
        framing::selection_glow(bounds, px(look.radius * view.zoom), view.zoom, true)
    });
    let [wires, reroutes] = graph::diagram::saved_tab(graph, tab, (view.zoom, x, y), view.zoom.clamp(GRAPH, 1.));
    div()
        .size_full()
        .relative()
        .bg(look.background)
        .children(glow)
        .child(wires)
        .children(tab.panes.iter().zip(cards).enumerate().filter(|(_, (pane, _))| seen(pane.rect)).flat_map(|(i, (pane, card))| {
            [surface(pane).into_any_element(), card.draw(i, pane, view, window, cx)]
        }))
        .child(reroutes)
        .child(
            main(OUTLINE)
                .id("checkpoint-main-view")
                .role(Role::Group)
                .aria_label(name.clone())
                .border(px(OUTLINE))
                .border_color(rgb(workspace_outline::TINT)),
        )
        .when(seen(tab.area), |map| {
            map.child(
                // Above the outline, or inside it once that is out of sight.
                div()
                    .absolute()
                    .left(px((x - OUTLINE).max(0.)))
                    .top(px((y - OUTLINE - NAME).max(0.)))
                    .h(px(NAME))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded_t(px(4.))
                    .bg(rgb(workspace_outline::TINT))
                    .text_color(rgb(0x10202e))
                    .text_size(px(11.))
                    .whitespace_nowrap()
                    .child(name.clone()),
            )
        })
        .into_any_element()
}

impl Desktop {
    /// The main window's native monitor takes its trackpad pinches from GPUI:
    /// `framing` hands them over while the dialog is open in that window.
    pub(crate) fn pinch_checkpoint_preview(&mut self, factor: f32, at: Point<Pixels>, delta: [f32; 2], began: Point<Pixels>, cx: &mut Context<Self>) {
        if self.checkpoints.preview.pinch(factor, at, delta, began) {
            cx.notify();
        }
    }

    /// Fills its parent: the shown session's tabs, the map and its Fit button.
    pub(super) fn checkpoint_preview(&self, view: &PreviewView, scale: f32, _: &mut Context<Self>) -> impl IntoElement + use<> {
        let frame = div().size_full().min_w_0().min_h_0().flex().flex_col().gap(px(8. * scale));
        let Some(preview) = &view.preview else { return frame };
        let found = view.shown.borrow().tab_of(preview);
        let Some((session, tab)) = found else {
            return frame.items_center().justify_center().text_color(rgb(DIM)).child(self.label("No panes."));
        };
        frame.child(self.checkpoint_tabs(view, session, tab.id, scale)).child(self.checkpoint_map(view, preview, tab, scale))
    }

    fn checkpoint_tabs(&self, view: &PreviewView, session: &Session, current: u64, scale: f32) -> impl IntoElement + use<> {
        // Large enough for a finger, however small the dialog is drawn.
        let (height, text) = ((32. * scale).max(28.), (13. * scale).max(11.));
        div()
            .id("checkpoint-preview-tabs")
            .role(Role::TabList)
            .aria_label(SharedString::from(session.name.clone()))
            .flex_none()
            .w_full()
            .flex()
            .gap(px(4.))
            .overflow_x_scroll()
            .track_scroll(&view.shown.borrow().row)
            .children(session.tabs.iter().enumerate().map(|(i, tab)| {
                let chosen = tab.id == current;
                let title = SharedString::from(if tab.title.trim().is_empty() {
                    format!("{} {}", self.label("Tab"), i + 1)
                } else {
                    tab.title.clone()
                });
                let mut agents: Vec<_> = tab.panes.iter().filter_map(|pane| pane.agent.as_deref()).collect();
                agents.sort_unstable();
                agents.dedup();
                let logos = agents.into_iter().filter_map(|agent| programs::shown(agent).logo).take(3);
                let (shown, session, id) = (view.shown.clone(), session.id.clone(), tab.id);
                div()
                    .id(("checkpoint-preview-tab", i))
                    .role(Role::Tab)
                    .aria_label(title.clone())
                    .aria_selected(chosen)
                    .flex_none()
                    .h(px(height))
                    .max_w(px(200.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(7.))
                    .border_1()
                    .text_size(px(text))
                    .cursor_pointer()
                    .map(|d| {
                        if chosen {
                            d.bg(rgb(0x38264f)).border_color(rgb(ACCENT)).text_color(rgb(0xfaf5ff))
                        } else {
                            d.border_color(gpui::transparent_black()).text_color(rgb(0xb9c3d0)).hover(|s| s.bg(rgb(0x343b46)))
                        }
                    })
                    .child(div().min_w_0().truncate().child(title))
                    .children(logos.map(|file| {
                        img(ImageSource::Resource(gpui::Resource::Embedded(file.into()))).flex_none().size(px(text + 1.))
                    }))
                    .on_click(move |_, _, cx| {
                        let mut state = shown.borrow_mut();
                        if !chosen {
                            state.tabs.insert(session.clone(), id);
                            state.map.reset();
                            state.row.scroll_to_item(i);
                            state.map.redraw(cx);
                        }
                    })
            }))
    }

    fn checkpoint_map(&self, view: &PreviewView, preview: &Rc<Preview>, tab: &Tab, scale: f32) -> impl IntoElement + use<> {
        let cards: Vec<_> = tab
            .panes
            .iter()
            .map(|pane| Card {
                title: if pane.title.trim().is_empty() { self.label(kind_name(pane.kind)) } else { pane.title.clone() }.into(),
                agent: pane.agent.as_deref().map(programs::shown),
                detail: pane.folder.iter().chain(&pane.pages).take(4).map(|line| line.clone().into()).collect(),
            })
            .collect();
        let name = SharedString::from(self.label("Main View"));
        let fitted = {
            let map = &mut view.shown.borrow_mut().map;
            if map.content == [0.; 4] {
                let panes = camera::content(tab.area, tab.panes.iter().map(|pane| pane.rect));
                map.content = camera::with_wires(panes, graph::diagram::saved_wires(tab));
            }
            map.camera.is_fitted()
        };
        let (shown, listening, clicked, tapped) = (view.shown.clone(), view.shown.clone(), view.shown.clone(), view.shown.clone());
        let side = (34. * scale).max(30.);
        // The dialog hides the desktop behind a translucent world. A shade of
        // the world's colour keeps the panes as distinct as they are there.
        let world = self.world_background();
        let background = Rgba { r: world.r * SHADE, g: world.g * SHADE, b: world.b * SHADE, a: 1. };
        let look = Look { background, fill: self.pane_fill, radius: self.pane_radius };
        let preview = preview.clone();
        div()
            .id("checkpoint-preview-map")
            .relative()
            .flex_1()
            // Usable even where the parent's height is not settled.
            .min_h(px(140. * scale))
            .w_full()
            .overflow_hidden()
            .rounded(px(8. * scale))
            .border_1()
            .border_color(rgb(0x414853))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                        let mut scene = {
                            let mut shown = shown.borrow_mut();
                            shown.map.bounds = bounds;
                            shown.map.view = Some(window.current_view());
                            match shown.tab_of(&preview) {
                                Some((_, tab)) => scene(tab, &name, &cards, &shown.graph, look, shown.map.projection(), bounds, window, cx),
                                None => gpui::Empty.into_any_element(),
                            }
                        };
                        scene.prepaint_as_root(bounds.origin, bounds.size.map(gpui::AvailableSpace::Definite), window, cx);
                        (hitbox, scene)
                    },
                    move |_, (hitbox, mut scene), window, cx| {
                        scene.paint(window, cx);
                        listen(&listening, hitbox, window);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .id("checkpoint-preview-fit")
                    .role(Role::Button)
                    .aria_label(SharedString::from(self.label("Fit to All Panes")))
                    .absolute()
                    .right(px(8.))
                    .bottom(px(8.))
                    .size(px(side))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(EDGE))
                    .bg(rgb(0x343b46))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x424c5b)))
                    .active(|s| s.bg(rgb(0x2a313c)))
                    .child(svg().path(FIT_ICON).size(px(side * 0.5)).text_color(rgb(if fitted { DIM } else { 0xeef2f8 })))
                    .child(
                        canvas(
                            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                            move |_, hitbox, window, _| {
                                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                                    if phase == DispatchPhase::Capture {
                                        let over = hitbox.is_hovered_at(e.position, window);
                                        let pressed = tapped.borrow_mut().map.fit_tapped(e.id, e.phase, e.braking, over);
                                        if pressed {
                                            fit(&tapped, window, cx);
                                        }
                                    }
                                })
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .on_click(move |_, window, cx| fit(&clicked, window, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings in `gpui::test`.
    use super::{Fingers, PreviewView, Touched, Vec2};
    use gpui::{Bounds, PinchEvent, ScrollDelta, ScrollEvent, TouchId, TouchPhase, point, px, size};
    use graffitty_workspace_core::checkpoint_preview::{Preview, Session, Tab};

    fn preview(sessions: &[(&str, u64, &[u64])]) -> Preview {
        let sessions = sessions.iter().map(|(id, active, tabs)| Session {
            id: (*id).into(),
            active: Some(*active),
            tabs: tabs.iter().map(|&id| Tab { id, area: [0., 0., 800., 600.], ..Default::default() }).collect(),
            ..Default::default()
        });
        Preview { name: None, sessions: sessions.collect() }
    }

    fn at(view: &PreviewView) -> Option<(String, u64)> {
        let shown = view.shown.borrow();
        shown.tab_of(view.preview.as_ref()?).map(|(s, t)| (s.id.clone(), t.id))
    }

    fn zoomed(view: &PreviewView) -> bool {
        !view.shown.borrow().map.camera.is_fitted()
    }

    fn zoom(view: &PreviewView) {
        let map = &mut view.shown.borrow_mut().map;
        map.camera.gesture(2., Vec2::ZERO, Vec2::ZERO, [0., 0., 800., 600.], Vec2::new(400., 300.));
    }

    #[test]
    fn a_reload_shows_all_of_the_same_session_and_tab_while_they_exist() {
        let mut view = PreviewView::default();
        assert!(view.session().is_none());
        view.set(preview(&[("a", 2, &[1, 2]), ("b", 4, &[3, 4])]));
        assert_eq!(at(&view), Some(("a".into(), 2)));

        view.show_session("b");
        view.shown.borrow_mut().tabs.insert("b".into(), 3);
        zoom(&view);
        view.set(preview(&[("a", 2, &[1, 2]), ("b", 4, &[3, 4, 5])]));
        assert_eq!(at(&view), Some(("b".into(), 3)));
        assert!(!zoomed(&view), "another checkpoint starts with every pane in sight");

        // The tab closed: the session's own tab, all of it.
        zoom(&view);
        view.set(preview(&[("a", 2, &[1, 2]), ("b", 4, &[4])]));
        assert_eq!(at(&view), Some(("b".into(), 4)));
        assert!(!zoomed(&view));

        // The session closed: the first one.
        view.set(preview(&[("a", 9, &[1, 2])]));
        assert_eq!(at(&view), Some(("a".into(), 1)));
        view.set(preview(&[]));
        assert!(at(&view).is_none() && view.session().is_none());
    }

    #[test]
    fn choosing_a_session_fits_it_and_returns_to_its_last_tab() {
        let mut view = PreviewView::default();
        view.set(preview(&[("a", 1, &[1, 2]), ("b", 3, &[3])]));
        view.shown.borrow_mut().tabs.insert("a".into(), 2);
        zoom(&view);
        view.show_session("a");
        view.show_session("gone");
        assert!(zoomed(&view), "nothing changed");
        view.show_session("b");
        assert!(!zoomed(&view));
        assert_eq!(view.session().unwrap().id, "b");
        view.show_session("a");
        assert_eq!(at(&view), Some(("a".into(), 2)));
    }

    #[test]
    fn one_finger_is_gpuis_and_two_are_the_maps_until_both_lift() {
        use TouchPhase::{Ended, Moved, Started};
        let (one, two) = (TouchId(1), TouchId(2));
        let mut fingers = Fingers::default();
        assert_eq!(fingers.touch(one, Started, Vec2::ZERO, false), Touched::Pass);
        assert_eq!(fingers.touch(two, Started, Vec2::ZERO, true), Touched::Pass, "the first is elsewhere");
        fingers.touch(two, Ended, Vec2::ZERO, true);

        assert_eq!(fingers.touch(one, Started, Vec2::ZERO, true), Touched::Pass);
        assert_eq!(fingers.touch(one, Moved, Vec2::new(10., 0.), true), Touched::Pass);
        assert_eq!(fingers.touch(two, Started, Vec2::new(110., 0.), true), Touched::Took(Some(one)));
        let Touched::Moved { factor, anchor, .. } = fingers.touch(two, Moved, Vec2::new(210., 0.), false) else {
            panic!("two fingers pinch, also outside the map");
        };
        assert_eq!((factor, anchor), (2., Vec2::new(60., 0.)));
        assert_eq!(fingers.touch(one, Ended, Vec2::ZERO, true), Touched::Took(None));
        assert_eq!(
            fingers.touch(two, Moved, Vec2::new(215., 5.), true),
            Touched::Moved { factor: 1., anchor: Vec2::new(210., 0.), delta: Vec2::splat(5.) },
        );
        assert_eq!(fingers.touch(two, Ended, Vec2::ZERO, true), Touched::Took(None));
        assert_eq!(fingers.touch(one, Started, Vec2::ZERO, true), Touched::Pass);
    }

    fn over_a_map() -> PreviewView {
        let mut view = PreviewView::default();
        view.set(preview(&[("a", 1, &[1])]));
        {
            let map = &mut view.shown.borrow_mut().map;
            map.bounds = Bounds::new(point(px(100.), px(50.)), size(px(400.), px(300.)));
            map.content = [0., 0., 800., 600.];
        }
        view
    }

    #[test]
    fn a_native_pinch_counts_where_it_began() {
        let view = over_a_map();
        let (inside, outside) = (point(px(300.), px(200.)), point(px(20.), px(20.)));
        assert!(!view.pinch(2., inside, [0.; 2], outside));
        assert!(!zoomed(&view));
        let before = view.shown.borrow().map.projection();
        assert!(view.pinch(2., inside, [5., 0.], inside));
        let after = view.shown.borrow().map.projection();
        assert!((after.zoom / before.zoom - 2.).abs() < 1e-3);
        assert!(!PreviewView::default().pinch(2., inside, [0.; 2], inside), "nothing is shown");
    }

    #[test]
    fn fingers_on_the_screen_are_not_also_a_trackpad_pinch() {
        let view = over_a_map();
        let map = &mut view.shown.borrow_mut().map;
        let pinch = |phase, delta| PinchEvent { #[cfg(target_os = "windows")] travel: [0.; 2], position: point(px(300.), px(200.)), delta, modifiers: Default::default(), phase };
        map.fingers.touch(TouchId(1), TouchPhase::Started, Vec2::ZERO, true);
        assert!(map.pinched(&pinch(TouchPhase::Started, 0.), true) && map.pinched(&pinch(TouchPhase::Moved, 0.5), true));
        assert!(map.camera.is_fitted());

        map.fingers.touch(TouchId(1), TouchPhase::Ended, Vec2::ZERO, true);
        assert!(map.pinched(&pinch(TouchPhase::Started, 0.), true) && map.pinched(&pinch(TouchPhase::Moved, 0.5), false));
        assert!(!map.camera.is_fitted(), "a trackpad pinch zooms, also after it leaves the map");
    }

    #[test]
    fn a_coast_moves_the_map_until_a_fit_or_another_tab() {
        let view = over_a_map();
        let scroll = |phase| {
            let e = ScrollEvent { position: point(px(300.), px(200.)), delta: ScrollDelta::Pixels(point(px(-20.), px(0.))), touch_phase: phase, ..Default::default() };
            let map = &mut view.shown.borrow_mut().map;
            assert!(map.scroll(&e, true, px(16.)), "never the dialog's own scroll");
            map.projection().offset.x
        };
        let begun = scroll(TouchPhase::Started);
        assert!(scroll(TouchPhase::MomentumMoved) < begun, "it coasts");
        for stop in [super::Map::fit, super::Map::reset] {
            stop(&mut view.shown.borrow_mut().map);
            for phase in [TouchPhase::MomentumStarted, TouchPhase::MomentumMoved, TouchPhase::MomentumEnded] {
                scroll(phase);
                assert!(!zoomed(&view), "{phase:?} undid it");
            }
            scroll(TouchPhase::Started);
            assert!(zoomed(&view), "the next scroll moves it");
        }
    }

    #[test]
    fn one_tap_on_fit_counts_also_while_the_map_coasts() {
        use TouchPhase::{Cancelled, Ended, Started};
        let mut map = super::Map::default();
        let (one, two) = (TouchId(1), TouchId(2));
        // At rest GPUI makes the click; it must not count twice.
        assert!(!map.fit_tapped(one, Started, false, true) && !map.fit_tapped(one, Ended, false, true));
        assert!(!map.fit_tapped(one, Started, true, true) && !map.fit_tapped(two, Ended, false, true));
        assert!(map.fit_tapped(one, Ended, false, true));
        assert!(!map.fit_tapped(one, Ended, false, true));
        assert!(!map.fit_tapped(one, Started, true, true) && !map.fit_tapped(one, Ended, false, false), "slid off");
        assert!(!map.fit_tapped(one, Started, true, true) && !map.fit_tapped(one, Cancelled, false, true) && !map.fit_tapped(one, Ended, false, true));
        assert!(!map.fit_tapped(one, Started, true, false) && !map.fit_tapped(one, Ended, false, true), "began elsewhere");
    }
}
