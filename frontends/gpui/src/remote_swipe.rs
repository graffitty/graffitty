//! Three-finger server switching on phones (GE-07).
//!
//! - Fingers left: the next connected server; right: the previous one, in
//!   the order they connected. Disconnected servers are skipped.
//! - No wrapping: at either end the desktop resists, then springs back.
//! - A short drag springs back; a deliberate swipe or a flick commits.
//!
//! Each server is its own window and only the top one draws, so there is no
//! outgoing snapshot: the outgoing desktop slides with the fingers, and the
//! incoming server's desktop is drawn live beside it, inert, by the outgoing
//! window ([`Desktop::page_underlay`]). On a commit the incoming window is
//! raised where it was drawn and settles in. The tab bar, workspace and docks
//! slide; floating controls and menus stay put.
//!
//! The same slide carries the phone's page transition (UI-09,
//! `RemotePageTransition`): a workspace opened from the server list slides
//! in from the right over the list, and slides back out on return, with the
//! shared UIKit spring ([`page_transition`]). The list is drawn live beneath
//! it ([`Desktop::page_underlay`]), and the floating touch controls move
//! with the page ([`Desktop::page_offset`]); nothing takes input until the
//! slide ends.
use super::*;
use graffitty_scene_core::page_transition;
use std::time::{Duration, Instant};

/// The settle tween.
const SETTLE: Duration = Duration::from_millis(240);
/// The end-of-list resistance: at most this far, in pixels...
const RESIST: f32 = 40.;
/// ...approached over this much finger travel.
const RESIST_TRAVEL: f32 = 160.;

/// The slide one swipe drives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Track {
    /// 1: toward the next server (fingers left); -1: the previous.
    direction: f32,
    width: f32,
    /// A server waits on that side; otherwise the desktop only resists.
    target: bool,
}

impl Track {
    /// RemoteSwipe._apply: the outgoing desktop's displacement at `progress`
    /// (finger travel over the window width).
    fn outgoing(self, progress: f32) -> f32 {
        let progress = if self.direction > 0. { progress.clamp(-1., 0.) } else { progress.clamp(0., 1.) };
        let distance = progress * self.width;
        if self.target {
            distance
        } else {
            distance.signum() * RESIST * (1. - (-distance.abs() / RESIST_TRAVEL).exp())
        }
    }

    /// The incoming desktop, a window width beside the outgoing one.
    fn incoming(self, progress: f32) -> f32 {
        self.outgoing(progress) + self.direction * self.width
    }
}

/// The desktop easing to rest: the outgoing one springing back, or the
/// incoming one arriving after a commit.
#[derive(Clone, Copy, Debug)]
struct Settle {
    track: Track,
    from: f32,
    to: f32,
    started: Instant,
    arriving: bool,
}

impl Settle {
    /// The swipe's progress at `now`, and whether the settle is over.
    fn progress(&self, now: Instant) -> (f32, bool) {
        let t = (now.saturating_duration_since(self.started).as_secs_f32() / SETTLE.as_secs_f32()).min(1.);
        // TRANS_CUBIC, EASE_OUT.
        let eased = 1. - (1. - t).powi(3);
        (self.from + (self.to - self.from) * eased, t >= 1.)
    }

    /// This window's displacement at `now`, and whether the settle is over.
    fn at(&self, now: Instant) -> (f32, bool) {
        let (progress, done) = self.progress(now);
        let offset = if self.arriving { self.track.incoming(progress) } else { self.track.outgoing(progress) };
        (offset, done)
    }
}

struct Active {
    track: Track,
    target: Option<WindowHandle<Desktop>>,
    progress: f32,
}

#[derive(Default)]
pub(crate) struct RemoteSwipe {
    /// A swipe under the fingers.
    active: Option<Active>,
    /// Graffitty ignores new swipes while its tween runs.
    settle: Option<Settle>,
    /// The page transition to or from the server list.
    page: Option<Page>,
    /// The incoming server, drawn beside this window's desktop.
    beside: Option<Beside>,
    /// This desktop is being drawn beside another server's swipe, by that
    /// server's window.
    guest: Option<gpui::WeakEntity<Desktop>>,
}

/// RemoteSwipe._begin: the target workspace, live while the fingers move.
struct Beside {
    desktop: Entity<Desktop>,
    /// This frame's displacement, from [`Desktop::remote_slide`].
    x: f32,
}

impl RemoteSwipe {
    /// Drawn by another window beside its swipe: only the tab bar and
    /// workspace, with no window side effects.
    pub(crate) fn guest(&self) -> bool {
        self.guest.is_some()
    }
}

impl Desktop {
    /// The desktops of the other windows that can be read now, then the servers
    /// kept behind any window (`background_server`). A guest is drawn
    /// inside its host's draw, which takes that window out of `cx`: the host's
    /// desktop itself can still be read.
    pub(super) fn other_desktops<'a>(&self, cx: &'a App) -> Vec<(WindowHandle<Desktop>, &'a Desktop)> {
        let host = self.remote_swipe.guest.as_ref().and_then(gpui::WeakEntity::upgrade)
            .and_then(|host| host.try_read(cx));
        cx.windows()
            .into_iter()
            .filter_map(|window| window.downcast::<Desktop>())
            .filter(|handle| handle.window_id() != self.host_window.window_id())
            .filter_map(|handle| {
                let other = handle.try_read(cx)
                    .or_else(|| host.filter(|host| host.host_window.window_id() == handle.window_id()))?;
                Some((handle, other))
            })
            .chain(crate::background_servers::all(cx).filter(|other| !std::ptr::eq(*other, self))
                .filter_map(|other| Some((other.host_window.downcast::<Desktop>()?, other))))
            .collect()
    }
}

/// RemotePageTransition: this workspace sliding over the server list.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
struct Page {
    entering: bool,
    /// Its first drawn frame; the spring starts there.
    started: Option<Instant>,
    created: Instant,
    width: Option<f32>,
    /// Rotation or backgrounding: end at once (`finish`).
    cut: bool,
    /// The server list, drawn beneath.
    list: AnyView,
    /// The list's window, brought forward once returning ends.
    home: AnyWindowHandle,
    /// This frame's surfaces, from [`Desktop::remote_slide`].
    drawn: Option<Drawn>,
}

/// One frame of a page transition, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drawn {
    list_x: f32,
    /// Black over the list, by opacity.
    shade: f32,
    workspace_x: f32,
}

impl Drawn {
    fn new(frame: page_transition::Frame, width: f32) -> Self {
        Self { list_x: frame.list as f32 * width, shade: frame.shade as f32, workspace_x: frame.workspace as f32 * width }
    }
}

/// How long a page waits for its first frame (a backgrounded app draws
/// none) before it ends anyway.
const FIRST_FRAME: Duration = Duration::from_secs(1);

impl Page {
    /// The spring's state at `now`, the displacements in screen widths.
    fn frame(&self, now: Instant) -> page_transition::Frame {
        page_transition::sample(page_elapsed(self.started, self.created, self.cut, now), self.entering)
    }
}

/// Seconds into a page's spring: from its first drawn frame. A cut page, or
/// one never drawn within [`FIRST_FRAME`], is at its end.
fn page_elapsed(started: Option<Instant>, created: Instant, cut: bool, now: Instant) -> f64 {
    match started {
        _ if cut => f64::INFINITY,
        Some(started) => now.saturating_duration_since(started).as_secs_f64(),
        None if now.saturating_duration_since(created) > FIRST_FRAME => f64::INFINITY,
        None => 0.,
    }
}

/// A normal return must paint the settled list before giving up the workspace
/// window. A cut or suspended display link must still release the page.
fn page_ready(entering: bool, elapsed: f64, drawn: Option<Drawn>) -> bool {
    if !page_transition::sample(elapsed, entering).done {
        return false;
    }
    entering
        || elapsed >= page_transition::DURATION + FIRST_FRAME.as_secs_f64()
        || drawn.is_some_and(|frame| frame.shade == 0. && frame.list_x == 0.)
}

/// RemoteSwipe._begin: the server `direction` away from `index`, if any.
fn neighbour<T: Copy>(order: &[T], index: usize, direction: f32) -> Option<T> {
    let next = index as isize + direction as isize;
    usize::try_from(next).ok().and_then(|next| order.get(next).copied())
}

/// RemoteSwipe.handle: a release commits only toward the target, and only
/// when the recognizer judged it deliberate.
fn accepts(commit: bool, target: bool, progress: f32, direction: f32) -> bool {
    commit && target && progress * direction < 0.
}

impl Desktop {
    /// Counts as one of `federation.connections` with tabs.
    fn switchable(&self) -> bool {
        self.remote_url.is_some() && !self.messages.server_lost() && self.workspace_topology_ready
    }

    /// The connected servers in connection order (when their windows
    /// opened); `None` is this window.
    fn remote_order(&self, window: &Window, cx: &App) -> Vec<Option<WindowHandle<Desktop>>> {
        let this = window.window_handle();
        let mut order: Vec<(Instant, Option<WindowHandle<Desktop>>)> = cx
            .windows()
            .into_iter()
            .filter(|handle| handle.window_id() != this.window_id())
            .filter_map(|handle| handle.downcast::<Desktop>())
            .filter_map(|handle| handle.read(cx).ok().filter(|d| d.switchable()).map(|d| (d.started, Some(handle))))
            .collect();
        if self.switchable() {
            order.push((self.started, None));
        }
        order.sort_by_key(|(started, _)| *started);
        order.into_iter().map(|(_, handle)| handle).collect()
    }

    /// MobilePointer: the swipe's full width, or 0 (off) unless another
    /// server is connected to switch to.
    pub(super) fn remote_swipe_width(&self, window: &Window, cx: &App) -> f32 {
        if self.remote_swipe.page.is_none() && self.remote_order(window, cx).len() > 1 && self.switchable() {
            f32::from(window.viewport_size().width)
        } else {
            0.
        }
    }

    /// RemoteSwipe.handle: one step of the recognizer's swipe.
    pub(super) fn remote_swipe(&mut self, progress: f32, finished: bool, commit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote_swipe.settle.is_some() || self.remote_swipe.page.is_some() {
            return;
        }
        let width = f32::from(window.viewport_size().width);
        if self.remote_swipe.active.is_none() {
            if finished || progress == 0. {
                return;
            }
            let order = self.remote_order(window, cx);
            let Some(index) = order.iter().position(Option::is_none) else { return };
            let direction = if progress < 0. { 1. } else { -1. };
            let target = neighbour(&order, index, direction).flatten();
            let track = Track { direction, width, target: target.is_some() };
            self.remote_swipe.active = Some(Active { track, target, progress: 0. });
            // Graffitty opens the target workspace as the swipe starts.
            if let Some(target) = target {
                // Its panels line up with this window's before both are drawn.
                let _ = target.update(cx, |incoming, window, cx| incoming.follow_docks(window, cx));
            }
            if let Some(desktop) = target.and_then(|t| t.entity(cx).ok()) {
                let host = cx.weak_entity();
                desktop.update(cx, |incoming, _| incoming.remote_swipe.guest = Some(host));
                self.remote_swipe.beside = Some(Beside { desktop, x: track.incoming(0.) });
            }
        }
        let Some(active) = self.remote_swipe.active.as_mut() else { return };
        // RemoteSwipe.cancel: rotation or a lost target ends it in place.
        let lost = active.target.is_some_and(|t| t.read(cx).map_or(true, |d| !d.switchable()));
        if active.track.width != width || lost {
            self.remote_swipe.active = None;
            self.release_beside(cx);
            cx.notify();
            return;
        }
        active.progress = progress;
        cx.notify();
        if !finished {
            return;
        }
        let Some(Active { track, target, .. }) = self.remote_swipe.active.take() else { return };
        let settle = |arriving, to| Settle { track, from: progress, to, started: Instant::now(), arriving };
        match target.filter(|_| accepts(commit, track.target, progress, track.direction)) {
            Some(target) => {
                // The remaining fingers lift on the incoming window, which
                // never saw them go down: they press and scroll nothing.
                self.cancel_direct_touch(window, cx);
                let outgoing = Beside { desktop: cx.entity(), x: track.outgoing(progress) };
                let raised = target.update(cx, |incoming, window, cx| {
                    incoming.remote_swipe = RemoteSwipe {
                        settle: Some(settle(true, -track.direction)),
                        beside: Some(outgoing),
                        ..RemoteSwipe::default()
                    };
                    window.activate_window();
                    cx.notify();
                });
                match raised {
                    Ok(()) => {
                        self.remote_swipe.beside = None;
                        self.remote_swipe.guest = target.entity(cx).ok().map(|host| host.downgrade());
                    }
                    Err(_) => self.remote_swipe.settle = Some(settle(false, 0.)),
                }
            }
            None => self.remote_swipe.settle = Some(settle(false, 0.)),
        }
    }

    /// RemoteSwipe: focus loss cancels an active swipe and releases any guest.
    pub(super) fn cancel_remote_swipe(&mut self, cx: &mut Context<Self>) {
        if self.remote_swipe.active.take().is_some() {
            self.release_beside(cx);
            cx.notify();
        }
    }

    /// The incoming server stops being drawn beside this one.
    fn release_beside(&mut self, cx: &mut Context<Self>) {
        if let Some(beside) = self.remote_swipe.beside.take() {
            beside.desktop.update(cx, |incoming, _| incoming.remote_swipe.guest = None);
        }
    }

    /// This frame's horizontal displacement of the desktop.
    pub(super) fn remote_slide(&mut self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        let width = f32::from(window.viewport_size().width);
        if let Some(page) = self.remote_swipe.page.as_mut() {
            let now = Instant::now();
            page.started.get_or_insert(now);
            // RemotePageTransition: the window resizing (rotation) ends it.
            if *page.width.get_or_insert(width) != width {
                page.cut = true;
            }
            let drawn = Drawn::new(page.frame(now), width);
            page.drawn = Some(drawn);
            window.request_animation_frame();
            return drawn.workspace_x;
        }
        if let Some(settle) = self.remote_swipe.settle {
            let now = Instant::now();
            let (offset, done) = settle.at(now);
            if done || settle.track.width != width {
                self.remote_swipe.settle = None;
                self.release_beside(cx);
                return 0.;
            }
            if let Some(beside) = self.remote_swipe.beside.as_mut() {
                let p = settle.progress(now).0;
                beside.x = if settle.arriving { settle.track.outgoing(p) } else { settle.track.incoming(p) };
            }
            window.request_animation_frame();
            return offset;
        }
        let Some(active) = self.remote_swipe.active.as_ref() else { return 0. };
        let (outgoing, incoming) = (active.track.outgoing(active.progress), active.track.incoming(active.progress));
        if let Some(beside) = self.remote_swipe.beside.as_mut() {
            beside.x = incoming;
        }
        outgoing
    }

    /// The page transition's displacement this frame, else 0: the floating
    /// touch controls move with the page, not with a three-finger swipe.
    pub(super) fn page_offset(&self) -> f32 {
        self.remote_swipe.page.as_ref().and_then(|page| page.drawn).map_or(0., |drawn| drawn.workspace_x)
    }

    /// What shows beside the sliding desktop, drawn first: the server list
    /// under a page transition, with its shade and the workspace's ground,
    /// holding input until the slide ends; or the incoming server's desktop
    /// beside a three-finger swipe, live but inert.
    pub(super) fn page_underlay(&self) -> Option<AnyElement> {
        if let Some(beside) = self.remote_swipe.beside.as_ref() {
            let view = AnyView::from(beside.desktop.clone()).into_any_element();
            return Some(Incoming { view, x: beside.x }.into_any_element());
        }
        let page = self.remote_swipe.page.as_ref()?;
        let drawn = page.drawn?;
        Some(Under { list: page.list.clone().into_any_element(), drawn, fill: self.world_background() }.into_any_element())
    }

    /// A page transition is under way: this window takes no input.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn page_sliding(&self) -> bool {
        self.remote_swipe.page.is_some()
    }

    /// RemoteNavigation.enter: slide this workspace in over `list`
    /// (`entering`) or out to it, whose window `home` comes forward at the
    /// end. False while a slide already runs: it is never restarted.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn slide_page(&mut self, entering: bool, list: AnyView, home: AnyWindowHandle, cx: &mut Context<Self>) -> bool {
        // RemoteManager._show_chooser: back to the list stops recording.
        if !entering {
            self.dictation.stop();
        }
        if self.remote_swipe.page.is_some() {
            return false;
        }
        // A swipe in progress ends where it is.
        self.release_beside(cx);
        self.remote_swipe = RemoteSwipe {
            page: Some(Page { entering, started: None, created: Instant::now(), width: None, cut: false, list, home, drawn: None }),
            ..RemoteSwipe::default()
        };
        cx.spawn(async move |ui, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                match ui.update(cx, |ui, cx| ui.page_ended(cx)) {
                    Ok(false) => {}
                    _ => return,
                }
            }
        })
        .detach();
        cx.notify();
        true
    }

    /// RemotePageTransition.finish: once the spring settles (or the page
    /// was cut), the surfaces go; returning brings the list forward.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    fn page_ended(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(page) = self.remote_swipe.page.as_ref() else { return true };
        let elapsed = page_elapsed(page.started, page.created, page.cut, Instant::now());
        if !page_ready(page.entering, elapsed, page.drawn) {
            return false;
        }
        if page.entering {
            self.remote_swipe.page = None;
            cx.notify();
        } else {
            // Leave the list underlay in place until activation, even if a
            // workspace redraw runs before this deferred callback.
            let home = page.home;
            let desktop = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = home.update(cx, |_, window, _| {
                    window.refresh();
                    window.activate_window();
                });
                let _ = desktop.update(cx, |ui, cx| {
                    ui.remote_swipe.page = None;
                    cx.notify();
                });
            });
        }
        true
    }
}

/// Draws `child` `offset` pixels to the side; its layout does not change.
pub(super) fn slid(offset: f32, child: impl IntoElement) -> AnyElement {
    if offset == 0. {
        return child.into_any_element();
    }
    Slid { offset: px(offset), child: child.into_any_element() }.into_any_element()
}

struct Slid {
    offset: Pixels,
    child: AnyElement,
}

impl IntoElement for Slid {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Slid {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(w, cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) {
        w.with_element_offset(point(self.offset, px(0.)), |w| self.child.prepaint(w, cx));
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), w: &mut Window, cx: &mut App) {
        self.child.paint(w, cx);
    }
}

/// The incoming server's desktop as drawn beside a swipe: its tab bar and
/// workspace.
pub(super) fn guest(compact: bool, bar: impl IntoElement, body: impl IntoElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .text_size(px(13.))
        .text_color(rgb(0xe4e7ed))
        .when(!compact, |root| root.child(bar))
        .child(body)
        .into_any_element()
}

/// RemoteSwipe's incoming desktop, `x` pixels to the side; it takes no input.
struct Incoming {
    view: AnyElement,
    x: f32,
}

impl IntoElement for Incoming {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Incoming {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = Style { position: Position::Absolute, ..Style::default() };
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) {
        let space = w.viewport_size().map(AvailableSpace::Definite);
        self.view.prepaint_as_root(point(px(self.x), px(0.)), space, w, cx);
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), w: &mut Window, cx: &mut App) {
        w.paint_inert(|w| self.view.paint(w, cx));
    }
}

/// RemotePageTransition's surfaces under the sliding workspace.
struct Under {
    list: AnyElement,
    drawn: Drawn,
    /// The workspace's own ground, so nothing of the list shows through it.
    fill: Rgba,
}

/// Retained pages are input-free: the event goes no further.
fn hold<E: MouseEvent>(window: &mut Window) {
    window.on_mouse_event(|_: &E, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            cx.stop_propagation();
        }
    });
}

impl IntoElement for Under {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Under {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        // Out of the workspace's flow: the list lays itself out over the window.
        let style = Style { position: Position::Absolute, ..Style::default() };
        (w.request_layout(style, [], cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) {
        let space = w.viewport_size().map(AvailableSpace::Definite);
        self.list.prepaint_as_root(point(px(self.drawn.list_x), px(0.)), space, w, cx);
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), w: &mut Window, cx: &mut App) {
        let size = w.viewport_size();
        self.list.paint(w, cx);
        w.paint_quad(fill(Bounds::new(point(px(self.drawn.list_x), px(0.)), size), hsla(0., 0., 0., self.drawn.shade)));
        w.paint_quad(fill(Bounds::new(point(px(self.drawn.workspace_x), px(0.)), size), self.fill));
        hold::<MouseDownEvent>(w);
        hold::<MouseUpEvent>(w);
        hold::<MouseMoveEvent>(w);
        hold::<ScrollEvent>(w);
        hold::<TouchEvent>(w);
    }
}

#[cfg(test)]
mod tests {
    use super::{Drawn, FIRST_FRAME, Instant, RESIST, SETTLE, Settle, Track, accepts, neighbour, page_elapsed, page_transition};
    use std::time::Duration;

    const NEXT: Track = Track { direction: 1., width: 400., target: true };

    #[test]
    fn left_selects_the_next_server_and_right_the_previous() {
        let order = ['a', 'b', 'c'];
        assert_eq!(neighbour(&order, 0, 1.), Some('b'));
        assert_eq!(neighbour(&order, 1, -1.), Some('a'));
    }

    #[test]
    fn neither_end_wraps() {
        let order = ['a', 'b', 'c'];
        assert_eq!(neighbour(&order, 2, 1.), None);
        assert_eq!(neighbour(&order, 0, -1.), None);
    }

    #[test]
    fn the_desktop_follows_the_fingers_toward_a_server() {
        assert_eq!(NEXT.outgoing(-0.25), -100.);
        // Backing past the start does not reveal the other side.
        assert_eq!(NEXT.outgoing(0.3), 0.);
        // The incoming desktop is a window width beside it.
        assert_eq!(NEXT.incoming(-0.25), 300.);
        assert_eq!(NEXT.incoming(-1.), 0.);
    }

    #[test]
    fn an_end_resists_and_never_goes_far() {
        let end = Track { target: false, ..NEXT };
        let small = end.outgoing(-0.05);
        assert!(small < 0. && small > -20., "{small}");
        assert!(end.outgoing(-1.) > -RESIST);
    }

    #[test]
    fn a_release_commits_only_a_deliberate_swipe_toward_a_server() {
        assert!(accepts(true, true, -0.35, 1.));
        // A short drag springs back.
        assert!(!accepts(false, true, -0.04, 1.));
        // The fingers came back past the start.
        assert!(!accepts(true, true, 0.1, 1.));
        // No server on that side.
        assert!(!accepts(true, false, -0.35, 1.));
    }

    #[test]
    fn a_page_springs_from_its_first_frame_and_a_cut_ends_it() {
        let created = Instant::now();
        // Waiting for the first frame: the workspace has not moved.
        assert_eq!(page_elapsed(None, created, false, created), 0.);
        let entering = page_transition::sample(page_elapsed(None, created, false, created), true);
        assert_eq!((entering.workspace, entering.list), (1., 0.));
        let drawn = created + Duration::from_millis(200);
        let later = drawn + Duration::from_millis(100);
        assert!((page_elapsed(Some(drawn), created, false, later) - 0.1).abs() < 1e-9);
        // Rotation or backgrounding: the page ends at once, settled.
        for (started, now) in [(Some(drawn), later), (None, created + FIRST_FRAME * 2)] {
            let cut = started.is_some();
            let end = page_transition::sample(page_elapsed(started, created, cut, now), false);
            assert!(end.done);
            assert_eq!((end.workspace, end.list), (1., 0.));
        }
    }

    #[test]
    fn a_page_frame_moves_the_workspace_and_its_controls_over_the_list() {
        // Entering: the workspace (tab bar, panes, floating controls) starts
        // a window width to the right; the list ends 30% to the left.
        let first = Drawn::new(page_transition::sample(0., true), 400.);
        assert_eq!((first.workspace_x, first.list_x, first.shade), (400., 0., 0.));
        let last = Drawn::new(page_transition::sample(f64::INFINITY, true), 400.);
        assert_eq!(last.workspace_x, 0.);
        assert!((last.list_x + 120.).abs() < 1e-3, "{}", last.list_x);
    }

    #[test]
    fn both_page_directions_keep_parallax_until_a_rotation_cuts_the_slide() {
        let start = Instant::now();
        let now = start + Duration::from_millis(100);
        for entering in [true, false] {
            let elapsed = page_elapsed(Some(start), start, false, now);
            let drawn = Drawn::new(page_transition::sample(elapsed, entering), 402.);
            assert!(drawn.workspace_x > 0. && drawn.workspace_x < 402.);
            assert!((drawn.list_x + (402. - drawn.workspace_x) * 0.3).abs() < 0.001);
            assert!(drawn.shade > 0. && drawn.shade < 0.1);
            assert!(!super::page_ready(entering, elapsed, Some(drawn)));
            let cut = page_elapsed(Some(start), start, true, now);
            assert!(super::page_ready(entering, cut, Some(drawn)));
            let settled = Drawn::new(page_transition::sample(cut, entering), 874.);
            assert_eq!(settled.workspace_x, if entering { 0. } else { 874. });
            assert!((settled.list_x - if entering { -262.2 } else { 0. }).abs() < 0.001);
        }
    }

    #[test]
    fn return_waits_for_the_unshaded_list_but_a_suspended_page_can_end() {
        let end = page_transition::DURATION;
        let previous = Drawn::new(page_transition::sample(end - 0.016, false), 800.);
        let settled = Drawn::new(page_transition::sample(end, false), 800.);
        assert!(!super::page_ready(false, end, Some(previous)));
        assert!(super::page_ready(false, end, Some(settled)));
        assert!(super::page_ready(false, f64::INFINITY, None));
        assert!(super::page_ready(false, end + FIRST_FRAME.as_secs_f64(), Some(previous)));
        assert!(super::page_ready(true, end, Some(previous)));
    }

    #[test]
    fn settling_eases_to_rest() {
        let start = Instant::now();
        let back = Settle { track: NEXT, from: -0.25, to: 0., started: start, arriving: false };
        let (first, done) = back.at(start);
        assert_eq!((first, done), (-100., false));
        let (middle, _) = back.at(start + SETTLE / 2);
        assert!(middle > -100. && middle < 0., "{middle}");
        assert_eq!(back.at(start + SETTLE), (0., true));
        // An arrival starts beside where the outgoing desktop was.
        let arrive = Settle { arriving: true, to: -1., ..back };
        assert_eq!(arrive.at(start), (300., false));
        assert_eq!(arrive.at(start + SETTLE), (0., true));
    }

    #[test]
    fn springing_back_takes_the_incoming_desktop_with_it() {
        let start = Instant::now();
        let back = Settle { track: NEXT, from: -0.25, to: 0., started: start, arriving: false };
        // Drawn beside the outgoing one: a window width to its right.
        assert_eq!(NEXT.incoming(back.progress(start).0), 300.);
        let (progress, done) = back.progress(start + SETTLE);
        assert!(done);
        assert_eq!(NEXT.incoming(progress), 400.);
    }

    #[test]
    fn three_server_swipe_sequence_switches_cancels_resists_and_settles_to_zero() {
        let order = ['a', 'b', 'c'];
        let width = 400.;
        let start = Instant::now();

        // From 'a', deliberate left swipe (-0.35) selects 'b' and settles to 0.
        let next_from_a = neighbour(&order, 0, 1.);
        assert_eq!(next_from_a, Some('b'));
        assert!(accepts(true, next_from_a.is_some(), -0.35, 1.));
        let arrive_b = Settle {
            track: Track { direction: 1., width, target: true },
            from: -0.35,
            to: -1.,
            started: start,
            arriving: true,
        };
        assert_eq!(arrive_b.at(start + SETTLE), (0., true));

        // From 'b', deliberate right swipe (+0.35) returns to 'a' and settles to 0.
        let prev_from_b = neighbour(&order, 1, -1.);
        assert_eq!(prev_from_b, Some('a'));
        assert!(accepts(true, prev_from_b.is_some(), 0.35, -1.));
        let arrive_a = Settle {
            track: Track { direction: -1., width, target: true },
            from: 0.35,
            to: 1.,
            started: start,
            arriving: true,
        };
        assert_eq!(arrive_a.at(start + SETTLE), (0., true));

        // Short swipe (-0.04, commit = false) springs back to 'a' at offset 0.
        assert!(!accepts(false, true, -0.04, 1.));
        let cancel_a = Settle {
            track: Track { direction: 1., width, target: true },
            from: -0.04,
            to: 0.,
            started: start,
            arriving: false,
        };
        assert_eq!(cancel_a.at(start + SETTLE), (0., true));

        // From last server 'c', left swipe (-0.35) has no neighbour, resists without wrapping,
        // does not commit, and settles back to 0.
        let past_c = neighbour(&order, 2, 1.);
        assert_eq!(past_c, None);
        assert!(!accepts(true, past_c.is_some(), -0.35, 1.));
        let resist_track = Track { direction: 1., width, target: false };
        let resisted = resist_track.outgoing(-0.35);
        assert!(resisted < 0. && resisted > -RESIST, "resisted={resisted}");
        let settle_c = Settle {
            track: resist_track,
            from: -0.35,
            to: 0.,
            started: start,
            arriving: false,
        };
        assert_eq!(settle_c.at(start + SETTLE), (0., true));
    }

    #[test]
    fn previous_edge_resists_symmetrically_clamps_reversal_and_settles_to_zero() {
        const PREV: Track = Track { direction: -1., width: 400., target: true };
        assert_eq!(PREV.outgoing(0.25), 100.);
        assert_eq!(PREV.incoming(0.25), -300.);
        assert_eq!(PREV.incoming(1.), 0.);
        assert_eq!(PREV.outgoing(-0.2), 0.);

        let prev_end = Track { target: false, ..PREV };
        let resisted = prev_end.outgoing(0.8);
        assert!(resisted > 0. && resisted < RESIST, "{resisted}");
        assert!(prev_end.outgoing(1.) < RESIST);
        assert_eq!(prev_end.outgoing(-0.2), 0.);
        assert!(!accepts(true, false, 0.8, -1.));

        let start = Instant::now();
        let settle = Settle { track: prev_end, from: 0.8, to: 0., started: start, arriving: false };
        assert_eq!(settle.at(start), (resisted, false));
        assert_eq!(settle.at(start + SETTLE), (0., true));
        assert!(!super::RemoteSwipe::default().guest());
    }
}
