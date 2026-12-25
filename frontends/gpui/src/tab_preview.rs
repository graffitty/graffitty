//! While a tab is dragged, a borderless window carrying it follows the
//! pointer, also outside the source window. It stays on top, never activates
//! and lets the pointer through. Mobile has no second window, so the
//! in-window chip stays there.
use super::*;

/// Whether a native window replaces the in-window chip: not on mobile, nor
/// on Wayland, where an app cannot place its windows.
pub(crate) fn native() -> bool {
    cfg!(target_os = "macos") || crate::desktop_pointer::can_follow()
}

/// TabDragPreview.configure: the preview is the source window's size, at
/// least this large, in points.
const MINIMUM: [f32; 2] = [480., 300.];
/// The tab chip's height, below the header's top inset.
const CHIP: f32 = 34.;
/// Left padding before the Show-all-tabs button, matching `tab_bar::strip_left_padding`
/// (81 pt for macOS traffic lights, 8 pt elsewhere).
const HEADER_LEFT: f32 = if cfg!(target_os = "macos") { 81. } else { 8. };
/// Room for the Show-all-tabs button (28 pt), its right margin (5 pt) and the bar gap (3 pt).
const MENU_OFFSET: f32 = 36.;
/// Where the one-tab header puts its tab: the pointer's grab is offset by it.
pub(crate) const CHIP_ORIGIN: [f32; 2] = [HEADER_LEFT + MENU_OFFSET, crate::tab_bar::TAB_TOP];

pub(crate) struct TabPreview {
    caption: SharedString,
    width: f32,
    caption_size: f32,
    background: Rgba,
    /// The preview's size (the source window's).
    size: [f32; 2],
    /// The dragging window, which draws its panes here.
    source: WeakEntity<Desktop>,
    carried: pane_carry::Carried,
    /// What the panes showed at the drop, when their window lets them go.
    held: Option<pane_carry::Held>,
}

#[derive(Default)]
struct Native {
    window: Option<WindowHandle<TabPreview>>,
    opening: bool,
    generation: u64,
    wanted: bool,
    /// This platform refused the window once; the drag goes without it.
    failed: bool,
    /// The pointer's offset inside the preview, in points.
    grab: [f64; 2],
    /// Ordered out over a strip or target; the next `follow` shows it again.
    concealed: bool,
}
impl Global for Native {}

impl Desktop {
    /// The dragged tab as its preview draws it: its caption and its panes
    /// scaled and centred from the tab's Main area.
    /// `window` is the source window's size in logical pixels.
    pub(crate) fn tab_preview(&self, drag: &DraggedTab, window: [f32; 2], cx: &Context<Self>) -> TabPreview {
        // A Sessions preview shows another session here: the tab's shape
        // comes from the snapshot taken when that preview began.
        let carried = self.tab_strip.carried.as_ref().filter(|c| c.tab() == drag.id).map(|c| c.shape());
        let (area, mut layout) = dragged_shape(
            self.state.tabs.get(&drag.id).map(|t| t.area),
            self.state.layout.tabs.get(&drag.id),
            carried,
        );
        let mut rects: Vec<_> = layout.arrange(area).into_iter().collect();
        rects.sort_by_key(|(k, _)| pane_id::parse(k) == self.pane);
        let size = [window[0].max(MINIMUM[0]), window[1].max(MINIMUM[1])];
        let workspace = [size[0], size[1] - CHIP_ORIGIN[1] - CHIP];
        let keys: Vec<_> = rects.iter().map(|(key, _)| key.clone()).collect();
        TabPreview {
            caption: drag.caption.clone(),
            width: drag.width,
            caption_size: drag.caption_size,
            background: self.world_background(),
            size,
            source: cx.weak_entity(),
            carried: pane_carry::Carried {
                tab: drag.id,
                graph: Rc::new(self.carried_graph(&keys, &layout.graph_visual)),
                tiles: Some(layout),
                ..fitted(rects, area, workspace)
            },
            held: None,
        }
    }

    /// Take the released preview, with what its panes show now: the server
    /// may move them before the new window draws them.
    pub(crate) fn take_preview(&self, cx: &mut App) -> Option<Handoff> {
        let window = cx.try_global::<Native>()?.window?;
        let _ = window.update(cx, |preview, _, _| preview.held = Some(self.hold_carried(&preview.carried.panes)));
        take(cx)
    }
}

/// `panes` of a tab whose Main area is centred in `room`, as large as fits.
fn fitted(panes: Vec<(String, [f32; 4])>, area: [f32; 4], room: [f32; 2]) -> pane_carry::Carried {
    let scale = (room[0] / area[2].max(1.)).min(room[1] / area[3].max(1.));
    pane_carry::Carried {
        tab: 0,
        panes,
        tiles: None,
        area,
        projection: (scale, (room[0] - area[2] * scale) * 0.5, (room[1] - area[3] * scale) * 0.5),
        navigation_zoom: scale,
        graph: Default::default(),
        wall: false,
        shift: [0.; 2],
    }
}

/// A dragged tab's Main area and layout: as shown here, else as carried
/// from its own session, else an empty 1280 x 800 workspace.
fn dragged_shape<L: Clone + Default>(
    area: Option<[f32; 4]>,
    layout: Option<&L>,
    carried: Option<([f32; 4], &L)>,
) -> ([f32; 4], L) {
    match (area, layout, carried) {
        (Some(area), Some(layout), _) => (area, layout.clone()),
        (_, _, Some((area, layout))) => (area, layout.clone()),
        (area, layout, None) => (area.unwrap_or([0., 0., 1280., 800.]), layout.cloned().unwrap_or_default()),
    }
}

impl Desktop {
    /// TabDragPreview.configure for a pane carried out of every window: a
    /// 280 pt tab titled like the pane over the source window's panes; a
    /// connected group shows only its panes and intra-group wires, fitted
    /// 80 x 160 pt inside the window and centred, titled "Connected group (N panes)".
    pub(crate) fn pane_preview(&self, key: &str, window: [f32; 2], cx: &Context<Self>) -> Option<TabPreview> {
        let drag = self.geometry.as_ref()?;
        let size = [window[0].max(MINIMUM[0]), window[1].max(MINIMUM[1])];
        let header = CHIP_ORIGIN[1] + CHIP;
        let (area, mut rects) = drag.rects();
        rects.sort_by_key(|(k, _)| k.as_str() == key);
        let keys = self.transfer_keys(key);
        let (caption, carried) = if keys.len() > 1 {
            rects.retain(|(k, _)| keys.contains(k));
            let raw: Vec<[f32; 4]> = rects.iter().map(|(_, r)| *r).collect();
            let (scale, x, y) = fit_group(&raw, area, size, header);
            let caption = self.label("Connected group (%d panes)").replace("%d", &keys.len().to_string()).into();
            (caption, pane_carry::Carried {
                tab: drag.tab_id(),
                panes: rects,
                tiles: None,
                area,
                projection: (scale, x, y),
                navigation_zoom: scale,
                graph: self.drag_graph(drag),
                wall: false,
                shift: [0.; 2],
            })
        } else {
            let caption = pane_id::parse(key).map(|id| self.pane_caption(self.pane_meta(id), key))
                .unwrap_or_else(|| key.into()).replace('\n', " ").into();
            let keys: Vec<_> = rects.iter().map(|(key, _)| key.clone()).collect();
            let layout = drag.layout();
            (caption, pane_carry::Carried {
                tab: drag.tab_id(),
                graph: Rc::new(self.carried_graph(&keys, &layout.graph_visual)),
                tiles: Some(layout.clone()),
                ..fitted(rects, area, [size[0], size[1] - header])
            })
        };
        Some(TabPreview {
            caption,
            width: 280.,
            caption_size: 14.,
            background: self.world_background(),
            size,
            source: cx.weak_entity(),
            carried,
            held: None,
        })
    }
}

/// TabDragPreview's group canvas: the projection of `area` that fits `rects`
/// into a `size` window less 80 x 160, centred in it, below `header`.
fn fit_group(rects: &[[f32; 4]], area: [f32; 4], size: [f32; 2], header: f32) -> (f32, f32, f32) {
    let Some(first) = rects.first() else { return (1., 0., 0.) };
    let mut bounds = [first[0], first[1], first[0] + first[2], first[1] + first[3]];
    for r in rects {
        bounds = [bounds[0].min(r[0]), bounds[1].min(r[1]), bounds[2].max(r[0] + r[2]), bounds[3].max(r[1] + r[3])];
    }
    let extent = [(bounds[2] - bounds[0]).max(1.), (bounds[3] - bounds[1]).max(1.)];
    let scale = ((size[0] - 80.) / extent[0]).min((size[1] - 160.) / extent[1]).max(0.01);
    let at = |i: usize| (size[i] - extent[i] * scale) * 0.5 - (bounds[i] - area[i]) * scale;
    (scale, at(0), at(1) - header)
}

/// Show the preview with the pointer `grab` (logical pixels) inside its
/// chip, opening it the first time. `units` converts to points. Like
/// TabDragPreview's live texture, each move redraws the tab's current frames.
pub(crate) fn follow(grab: Point<Pixels>, units: f32, preview: TabPreview, cx: &mut App) {
    let native = cx.default_global::<Native>();
    native.wanted = true;
    native.grab = [(f32::from(grab.x) * units).into(), (f32::from(grab.y) * units).into()];
    let grab = native.grab;
    let reveal = std::mem::take(&mut native.concealed);
    if let Some(window) = native.window {
        let shown = window.update(cx, |content, w, cx| {
            *content = preview;
            cx.notify();
            place(w, grab);
            if reveal {
                set_shown(w, true);
            }
        });
        if shown.is_err() {
            // The next move opens a new one.
            cx.default_global::<Native>().window = None;
        }
        return;
    }
    let native = cx.default_global::<Native>();
    if native.opening || native.failed {
        return;
    }
    native.opening = true;
    let generation = native.generation;
    cx.defer(move |cx| open(preview, units, generation, cx));
}

/// Whether the preview shows what a drag carries, instead of a window.
pub(crate) fn floating(cx: &App) -> bool {
    cx.try_global::<Native>().is_some_and(|n| n.wanted && !n.concealed && n.window.is_some())
}

/// Draw new terminal or Chromium output of the carried panes.
pub(crate) fn refresh(cx: &mut App) {
    if let Some(window) = cx.try_global::<Native>().filter(|n| !n.concealed).and_then(|n| n.window) {
        let _ = window.update(cx, |_, w, _| w.refresh());
    }
}

/// Move a released preview out of the global drag state. Cancelling a later
/// drag must never close a preview waiting for its own session to arrive.
#[derive(Clone)]
pub(crate) struct Handoff {
    pub(crate) grab: Point<Pixels>,
    // The last owner releases the preview, including on failed/abandoned drops.
    _lease: async_channel::Sender<()>,
}

impl Native {
    fn needs_retirement(&self) -> bool {
        self.wanted || self.window.is_some() || self.opening || self.failed
    }

    fn retire(&mut self) -> Option<WindowHandle<TabPreview>> {
        self.wanted = false;
        self.opening = false;
        self.failed = false;
        self.concealed = false;
        self.generation = self.generation.wrapping_add(1);
        self.window.take()
    }

    /// The window to order out, if one is shown. A pending open is dropped
    /// instead, so it never flashes before the pointer leaves the target.
    fn conceal(&mut self) -> Option<WindowHandle<TabPreview>> {
        self.wanted = false;
        let window = self.window.filter(|_| !self.concealed)?;
        self.concealed = true;
        Some(window)
    }
}

fn take(cx: &mut App) -> Option<Handoff> {
    cx.try_global::<Native>()?.window?;
    let native = cx.global_mut::<Native>();
    let [x, y] = native.grab;
    let window = native.retire()?;
    let (lease, released) = async_channel::bounded::<()>(1);
    cx.spawn(async move |cx| {
        let _ = released.recv().await;
        let _ = window.update(cx, |_, win, _| win.remove_window());
    }).detach();
    Some(Handoff { grab: point(px(x as f32), px(y as f32)), _lease: lease })
}

impl Handoff {
    /// Leave the preview in place while the session switches and the first
    /// terminal frames arrive. A disconnected server cannot hold it forever.
    pub(crate) fn until_ready(self, child: WindowHandle<Desktop>, tab: u64, cx: &mut App) {
        cx.spawn(async move |cx| {
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_secs(10) {
                let ready = child.update(cx, |ui, _, _| {
                    ui.messages.server_lost()
                        || (ui.detach_transfer.is_none()
                            && ui.workspace_topology_ready
                            && (ui.tab != Some(tab)
                                || (!ui.subscribed.is_empty() && ui.subscribed.iter().all(|id| {
                                    id.0 >= pane_id::CHROMIUM_BASE || ui.frames.contains_key(&id.0)
                                }))))
                });
                if !matches!(ready, Ok(false)) { break; }
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            }
            drop(self);
        }).detach();
    }
}

/// Order the preview out while the pointer is over a strip, band or target
/// that shows where the tab lands (TabDragPreview's `hide`). The same window
/// returns at the next `follow`, without reopening.
pub(crate) fn conceal(cx: &mut App) {
    if !cx.try_global::<Native>().is_some_and(|n| n.wanted || n.window.is_some()) {
        return;
    }
    if let Some(window) = cx.global_mut::<Native>().conceal() {
        let _ = window.update(cx, |_, w, _| set_shown(w, false));
    }
}

/// Close the preview: the drag ended or was cancelled.
pub(crate) fn hide(cx: &mut App) {
    if !cx.try_global::<Native>().is_some_and(Native::needs_retirement) {
        return;
    }
    if let Some(window) = cx.global_mut::<Native>().retire() {
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, _| w.remove_window());
        });
    }
}

fn open(preview: TabPreview, units: f32, generation: u64, cx: &mut App) {
    let native = cx.default_global::<Native>();
    if native.generation != generation { return; }
    native.opening = false;
    if !native.wanted {
        return;
    }
    let extent = size(px(preview.size[0] * units), px(preview.size[1] * units));
    let options = WindowOptions {
        #[cfg(target_os = "linux")]
        app_id: Some(crate::DESKTOP_APP_ID.into()),
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(Point::default(), extent))),
        titlebar: None,
        focus: false,
        // Shown once under the pointer, never first at the screen origin.
        // Elsewhere it has no picture before `place`, and Windows sizes
        // only a shown window.
        show: !cfg!(target_os = "macos"),
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        prepare(window);
        place(window, cx.global::<Native>().grab);
        set_shown(window, true);
        cx.new(|_| preview)
    });
    let native = cx.global_mut::<Native>();
    match opened {
        Ok(window) if native.wanted => native.window = Some(window),
        Ok(window) => {
            let _ = window.update(cx, |_, w, _| w.remove_window());
        }
        Err(error) => {
            native.failed = true;
            eprintln!("Cannot open the tab drag preview: {error:#}");
        }
    }
}

impl Render for TabPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(retained_ink)]
        terminal_cache::begin_frame();
        terminal_runs::begin_frame();

        let header_h = CHIP_ORIGIN[1] + CHIP;
        let chip_width = self.width.min((self.size[0] - CHIP_ORIGIN[0] - 40.).max(48.));
        let caption_px = self.caption_size.round().clamp(10., 24.) as u8;
        let header_bg = canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let tab = Bounds::new(
                    b.origin + point(px(CHIP_ORIGIN[0]), px(CHIP_ORIGIN[1])),
                    size(px(chip_width), px(CHIP)),
                );
                let viewport = (b.left() + px(CHIP_ORIGIN[0]))..(b.left() + px(CHIP_ORIGIN[0] + chip_width + 3.));
                tab_frame::paint(b, tab, viewport, rgb(0x20242c), 1., win);
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        let commands = div()
            .flex_none()
            .size(px(28.))
            .mt(px(CHIP_ORIGIN[1]))
            .mr(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .child(tab_menu::TabIcon::Chevron.element());
        let chip = div()
            .flex_none()
            .w(px(chip_width))
            .h(px(CHIP))
            .mt(px(CHIP_ORIGIN[1]))
            .pl(px(10.))
            .pr(px(12.))
            .flex()
            .items_center()
            .overflow_hidden()
            .child(title::tab_caption(self.caption.clone(), caption_px, rgb(0xffffff).into(), window));
        let new_tab = div()
            .flex_none()
            .size(px(28.))
            .mt(px(CHIP_ORIGIN[1]))
            .ml(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(14.))
            .child(tab_menu::TabIcon::Plus.element());
        let panes = self.source.update(cx, |source, cx| source.carried_layer(&self.carried, self.held.as_ref(), window, cx)).ok();
        // TabDragPreview: a one-tab header matching TerminalTabBar over the carried workspace.
        let header = div()
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .h(px(header_h))
            .w_full()
            .bg(self.background)
            .gap(px(3.))
            .pl(px(HEADER_LEFT))
            .overflow_hidden()
            .child(header_bg)
            .child(commands)
            .child(chip)
            .child(new_tab);
        div().size_full().flex().flex_col().opacity(0.92).rounded_md().overflow_hidden().child(header).child(
            div().relative().flex_1().w_full().overflow_hidden().bg(self.background).children(panes),
        )
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn ns_window(win: &Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(win).ok()?.as_raw() else {
        return None;
    };
    // The handle borrows GPUI's NSView for the lifetime of this call.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    view.window()
}

/// Borderless, out of the Window menu, and transparent to the
/// pointer.
#[cfg(target_os = "macos")]
fn prepare(win: &Window) {
    if let Some(window) = ns_window(win) {
        window.setStyleMask(objc2_app_kit::NSWindowStyleMask::Borderless);
        window.setExcludedFromWindowsMenu(true);
        window.setIgnoresMouseEvents(true);
        window.setHasShadow(true);
    }
}

#[cfg(not(target_os = "macos"))]
fn prepare(_: &Window) {}

/// Keep the grabbed point under the pointer, on any display. No easing: lag
/// between pointer and window feels like friction (TabDragPreview.follow).
/// `grab` is in points from the window's top-left.
#[cfg(target_os = "macos")]
pub(crate) fn place(win: &Window, grab: [f64; 2]) {
    if let Some(window) = ns_window(win) {
        let at = objc2_app_kit::NSEvent::mouseLocation();
        window.setFrameTopLeftPoint(objc2_foundation::NSPoint::new(at.x - grab[0], at.y + grab[1]));
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn place(win: &Window, grab: [f64; 2]) {
    if let Some((cursor, _)) = crate::desktop_pointer::global_cursor() {
        crate::desktop_pointer::place_at(win, cursor, point(px(grab[0] as f32), px(grab[1] as f32)));
    }
}

/// Order a window in or out without closing it or changing the key window.
#[cfg(target_os = "macos")]
pub(crate) fn set_shown(win: &Window, shown: bool) {
    if let Some(window) = ns_window(win) {
        if shown { window.orderFront(None) } else { window.orderOut(None) }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set_shown(win: &Window, shown: bool) {
    crate::desktop_pointer::set_shown(win, shown);
}

/// While it follows a drag, a window lets the pointer through to the
/// window it covers and stays out of the Window menu.
#[cfg(target_os = "macos")]
pub(crate) fn pass_pointer(win: &Window, through: bool) {
    if let Some(window) = ns_window(win) {
        window.setIgnoresMouseEvents(through);
        window.setExcludedFromWindowsMenu(through);
    }
}

/// The pressed button keeps the pointer with the source window there.
#[cfg(not(target_os = "macos"))]
pub(crate) fn pass_pointer(_: &Window, _: bool) {}

#[cfg(test)]
mod tests {
    use super::{dragged_shape, fit_group, fitted};

    /// Hovering Sessions shows another session, which lacks
    /// the dragged tab; its preview keeps the carried panes instead of none.
    #[test]
    fn a_tab_preview_keeps_the_carried_shape_while_a_session_preview_hides_it() {
        let carried = "t1|t2".to_owned();
        let area = [0., 0., 900., 600.];
        assert_eq!(dragged_shape(None, None, Some((area, &carried))), (area, carried.clone()), "previewing another session");
        let shown = "t1".to_owned();
        assert_eq!(
            dragged_shape(Some([0., 0., 640., 400.]), Some(&shown), Some((area, &carried))),
            ([0., 0., 640., 400.], shown),
            "the shown tab is current",
        );
        assert_eq!(dragged_shape::<String>(None, None, None), ([0., 0., 1280., 800.], String::new()));
    }

    #[test]
    fn concealing_keeps_the_window_and_drops_only_a_pending_open() {
        // Opening: the deferred open is no longer wanted and closes its window.
        let mut native = super::Native { wanted: true, opening: true, ..Default::default() };
        assert!(native.conceal().is_none());
        assert!(!native.wanted && native.opening && !native.concealed);
        // Retiring after a conceal clears it, so the next drag starts shown.
        native.concealed = true;
        assert!(native.retire().is_none());
        assert!(!native.concealed);
    }

    #[test]
    fn ending_a_concealed_drag_retires_pending_and_failed_opens() {
        for opening in [true, false] {
            let mut native = super::Native {
                wanted: true,
                opening,
                failed: !opening,
                ..Default::default()
            };
            let pending = native.generation;
            assert!(native.conceal().is_none());
            assert!(native.needs_retirement());
            assert!(native.retire().is_none());
            assert_ne!(native.generation, pending);
            assert!(!native.needs_retirement());
        }
    }

    #[test]
    fn retiring_a_preview_invalidates_a_deferred_open() {
        let mut native = super::Native { wanted: true, opening: true, ..Default::default() };
        let pending = native.generation;
        assert!(native.retire().is_none());
        assert!(!native.wanted && !native.opening);
        assert_ne!(native.generation, pending);
    }

    /// Where a pane shows below the header: [x, y, width, height].
    fn shown([x, y, w, h]: [f32; 4], area: [f32; 4], (scale, ox, oy): (f32, f32, f32)) -> [f32; 4] {
        [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale]
    }

    #[test]
    fn a_group_is_fitted_and_centred_in_the_window() {
        // Two 400 x 300 panes side by side in a 1080 x 760 window, 42 pt header.
        let (area, panes) = ([0., 34., 1280., 640.], [[100., 100., 400., 300.], [500., 100., 400., 300.]]);
        let projection = fit_group(&panes, area, [1080., 760.], 42.);
        assert_eq!(panes.map(|pane| shown(pane, area, projection)), [[40., 150.5, 500., 375.], [540., 150.5, 500., 375.]]);
    }

    #[test]
    fn a_tab_is_fitted_from_its_main_area() {
        let area = [0., 34., 1280., 640.];
        let at = |pane| shown(pane, area, fitted(Vec::new(), area, [320., 200.]).projection);
        assert_eq!(at([0., 34., 640., 640.]), [0., 20., 160., 160.]);
        assert_eq!(at([640., 354., 640., 320.]), [160., 100., 160., 80.]);
        let tall = fitted(Vec::new(), [0., 0., 400., 800.], [320., 200.]);
        assert_eq!(tall.projection, (0.25, 110., 0.));
    }

    /// The source window draws the panes below its own tab bar, so the
    /// preview's one-tab header must be as tall.
    #[test]
    fn the_preview_header_is_as_tall_as_the_tab_bar() {
        assert_eq!(super::CHIP_ORIGIN[1] + super::CHIP, if cfg!(windows) { 40. } else { 42. });
    }
}
