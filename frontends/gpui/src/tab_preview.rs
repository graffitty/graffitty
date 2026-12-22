//! While a tab is dragged, a borderless window carrying it follows the
//! pointer, also outside the source window (Godot's TabDragPreview). It stays
//! on top, never activates and lets the pointer through. Mobile has no second
//! window, so the in-window chip stays there.
use super::*;

/// Whether a native window replaces the in-window chip.
pub(crate) const NATIVE: bool = cfg!(target_os = "macos");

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

#[derive(Clone)]
enum PreviewContent {
    Terminal {
        frame: Rc<Frame>,
        graphics: Option<Rc<Vec<graphics::Layer>>>,
        decorations: Option<Rc<graffitty_terminal_core::screen::Decorations>>,
        cell: [f32; 2],
        shift_rows: f32,
        insets: [f32; 4],
        baseline: Option<f32>,
        thickness: f32,
        focused: bool,
    },
    Browser {
        picture: Option<video::Picture>,
        url: SharedString,
        chrome_height: f32,
        presenting: bool,
    },
    Empty,
}

#[derive(Clone)]
struct PreviewPane {
    rect: [f32; 4],
    title: SharedString,
    content: PreviewContent,
}

#[derive(Clone)]
pub(crate) struct TabPreview {
    caption: SharedString,
    width: f32,
    caption_size: f32,
    background: Rgba,
    pane_fill: Rgba,
    pane_radius: f32,
    fonts: Rc<terminal_fonts::FontSet>,
    look: terminal::Look,
    /// The preview's size (the source window's) and workspace projection.
    size: [f32; 2],
    scale: f32,
    workspace_origin: [f32; 2],
    panes: Vec<PreviewPane>,
    /// Intra-group graph connection wires `(start, end, color)` in workspace
    /// coordinates below the header (`TabDragPreview.gd:67`, `WorkspaceDropPreview.gd:39-48`).
    wires: Vec<([f32; 2], [f32; 2], Rgba)>,
    group_outline: bool,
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
    fn preview_pane(&self, key: &str, rect: [f32; 4]) -> PreviewPane {
        let id = pane_id::parse(key);
        let meta = id.map(|id| self.pane_meta(id));
        let title: SharedString = meta
            .map(|m| self.pane_caption(m, key))
            .unwrap_or_else(|| key.into())
            .replace('\n', " ")
            .into();
        let content = match (id, meta) {
            (Some(id), Some(meta)) if id < pane_id::CHROMIUM_BASE => {
                match pane_drag::held_frame(
                    &self.frames,
                    &self.tab_previews,
                    pane_drag::carried_frame(self.geometry.as_ref(), self.arriving.as_ref(), id),
                    id,
                ) {
                    Some(frame) => PreviewContent::Terminal {
                        frame,
                        graphics: self.graphics.layers.get(&id).cloned(),
                        decorations: self.terminal_decorations.get(&id).cloned(),
                        cell: self.cell(id),
                        shift_rows: self.mirrors.get(&id).map_or(0., |m| m.scroll - m.scroll.ceil()),
                        insets: self.terminal_content_insets(meta),
                        baseline: meta["font_metrics"]["baseline"].as_f64().map(|b| b as f32),
                        thickness: meta["font_metrics"]["thickness"].as_f64().unwrap_or(1.) as f32,
                        focused: self.pane == Some(id),
                    },
                    None => PreviewContent::Empty,
                }
            }
            (Some(id), Some(meta)) => PreviewContent::Browser {
                picture: self.browsers.get(&id).cloned(),
                url: meta["state"]["url"].as_str().unwrap_or_default().to_owned().into(),
                chrome_height: self.browser_chrome_height(id),
                presenting: self.is_browser_presenting(id),
            },
            _ => PreviewContent::Empty,
        };
        PreviewPane { rect, title, content }
    }

    /// The dragged tab as its preview draws it: its caption and its panes
    /// scaled and centred from the tab's Main area, retaining live frames.
    /// `window` is the source window's size in logical pixels.
    pub(crate) fn tab_preview(&self, drag: &DraggedTab, window: [f32; 2]) -> TabPreview {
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
        let scale = (workspace[0] / area[2].max(1.)).min(workspace[1] / area[3].max(1.));
        let (fitted, scaled) = thumbnail(area, workspace, &rects.iter().map(|(_, r)| *r).collect::<Vec<_>>());
        let offset = [(workspace[0] - fitted[0]) * 0.5, (workspace[1] - fitted[1]) * 0.5];
        let panes = rects
            .iter()
            .zip(scaled)
            .map(|((key, _), [x, y, w, h])| self.preview_pane(key, [x + offset[0], y + offset[1], w, h]))
            .collect();
        let (look, _) = terminal::Look::new(self.settings.settings.terminal.as_ref());
        TabPreview {
            caption: drag.caption.clone(),
            width: drag.width,
            caption_size: drag.caption_size,
            background: self.world_background(),
            pane_fill: self.pane_fill,
            pane_radius: self.pane_radius,
            fonts: self.fonts.clone(),
            look,
            size,
            scale,
            workspace_origin: [offset[0] - area[0] * scale, offset[1] - area[1] * scale],
            panes,
            wires: Vec::new(),
            group_outline: false,
        }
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
    pub(crate) fn pane_preview(&self, key: &str, window: [f32; 2]) -> Option<TabPreview> {
        let drag = self.geometry.as_ref()?;
        let size = [window[0].max(MINIMUM[0]), window[1].max(MINIMUM[1])];
        let header = CHIP_ORIGIN[1] + CHIP;
        let (area, mut rects) = drag.rects();
        rects.sort_by_key(|(k, _)| k.as_str() == key);
        let keys = self.transfer_keys(key);
        let title = |key: &str| -> SharedString {
            pane_id::parse(key).map(|id| self.pane_caption(self.pane_meta(id), key))
                .unwrap_or_else(|| key.into()).replace('\n', " ").into()
        };
        let (caption, scale, workspace_origin, panes, wires, group_outline) = if keys.len() > 1 {
            let group: Vec<_> = rects.iter().filter(|(k, _)| keys.contains(k)).cloned().collect();
            let raw: Vec<[f32; 4]> = group.iter().map(|(_, r)| *r).collect();
            let (scale, placed) = fit_group_scaled(&raw, size, header);
            let placed_by_key: Vec<(&str, [f32; 4])> = group.iter().map(|(k, _)| k.as_str()).zip(placed.iter().copied()).collect();
            let wires = group_wires(&placed_by_key, &self.carried_edges(&keys));
            let panes = group.iter().zip(placed).map(|((k, _), r)| self.preview_pane(k, r)).collect();
            (
                self.label("Connected group (%d panes)").replace("%d", &keys.len().to_string()).into(),
                scale,
                [0., 0.],
                panes,
                wires,
                true,
            )
        } else {
            let workspace = [size[0], size[1] - header];
            let scale = (workspace[0] / area[2].max(1.)).min(workspace[1] / area[3].max(1.));
            let (fitted, scaled) = thumbnail(area, workspace, &rects.iter().map(|(_, r)| *r).collect::<Vec<_>>());
            let offset = [(workspace[0] - fitted[0]) * 0.5, (workspace[1] - fitted[1]) * 0.5];
            let panes = rects
                .iter()
                .zip(scaled)
                .map(|((k, _), [x, y, w, h])| self.preview_pane(k, [x + offset[0], y + offset[1], w, h]))
                .collect();
            (title(key), scale, [offset[0] - area[0] * scale, offset[1] - area[1] * scale], panes, Vec::new(), false)
        };
        let (look, _) = terminal::Look::new(self.settings.settings.terminal.as_ref());
        Some(TabPreview {
            caption,
            width: 280.,
            caption_size: 14.,
            background: self.world_background(),
            pane_fill: self.pane_fill,
            pane_radius: self.pane_radius,
            fonts: self.fonts.clone(),
            look,
            size,
            scale,
            workspace_origin,
            panes,
            wires,
            group_outline,
        })
    }
}

/// Wire segments and colors for a connected group preview (`WorkspaceDropPreview.gd:39-48`).
fn group_wires(placed: &[(&str, [f32; 4])], edges: &[(String, String, bool)]) -> Vec<([f32; 2], [f32; 2], Rgba)> {
    let by_key: std::collections::HashMap<&str, [f32; 4]> = placed.iter().copied().collect();
    let mut out = Vec::new();
    for (from, to, muted) in edges {
        let (Some(&a), Some(&b)) = (by_key.get(from.as_str()), by_key.get(to.as_str())) else {
            continue;
        };
        let start = [a[0] + a[2], a[1] + a[3] * 0.5];
        let end = [b[0], b[1] + b[3] * 0.5];
        let color = if *muted { rgb(0x89939f) } else { rgb(0x80bdff) };
        out.push((start, end, color));
    }
    out
}

/// TabDragPreview's group canvas: `rects` fitted into a `size` window less
/// 80 x 160, centred in it; returns `(scale, placed)` in workspace coordinates under `header`.
fn fit_group_scaled(rects: &[[f32; 4]], size: [f32; 2], header: f32) -> (f32, Vec<[f32; 4]>) {
    let Some(first) = rects.first() else { return (1., Vec::new()) };
    let mut bounds = [first[0], first[1], first[0] + first[2], first[1] + first[3]];
    for r in rects {
        bounds = [bounds[0].min(r[0]), bounds[1].min(r[1]), bounds[2].max(r[0] + r[2]), bounds[3].max(r[1] + r[3])];
    }
    let extent = [(bounds[2] - bounds[0]).max(1.), (bounds[3] - bounds[1]).max(1.)];
    let scale = ((size[0] - 80.) / extent[0]).min((size[1] - 160.) / extent[1]).max(0.);
    let origin = [(size[0] - extent[0] * scale) * 0.5, (size[1] - extent[1] * scale) * 0.5 - header];
    let placed = rects
        .iter()
        .map(|r| [origin[0] + (r[0] - bounds[0]) * scale, origin[1] + (r[1] - bounds[1]) * scale, r[2] * scale, r[3] * scale])
        .collect();
    (scale, placed)
}

#[cfg_attr(not(test), allow(dead_code))]
fn fit_group(rects: &[[f32; 4]], size: [f32; 2], header: f32) -> Vec<[f32; 4]> {
    fit_group_scaled(rects, size, header).1
}

/// The tab's Main area fitted into `room`: its size and each pane.
pub(crate) fn thumbnail(area: [f32; 4], room: [f32; 2], rects: &[[f32; 4]]) -> ([f32; 2], Vec<[f32; 4]>) {
    let scale = (room[0] / area[2].max(1.)).min(room[1] / area[3].max(1.));
    let scaled = rects.iter().map(|r| [(r[0] - area[0]) * scale, (r[1] - area[1]) * scale, r[2] * scale, r[3] * scale]);
    ([area[2] * scale, area[3] * scale], scaled.collect())
}

/// Show the preview with the pointer `grab` (logical pixels) inside its
/// chip, opening it the first time. `units` converts to points. Like
/// TabDragPreview's live texture, each move redraws the tab's current frames.
pub(crate) fn follow(grab: Point<Pixels>, units: f32, make: impl FnOnce() -> TabPreview, cx: &mut App) {
    if !NATIVE {
        return;
    }
    let native = cx.default_global::<Native>();
    native.wanted = true;
    native.grab = [(f32::from(grab.x) * units).into(), (f32::from(grab.y) * units).into()];
    let grab = native.grab;
    let reveal = std::mem::take(&mut native.concealed);
    if let Some(window) = native.window {
        let fresh = make();
        let shown = window.update(cx, |content, w, cx| {
            *content = fresh;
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
    let preview = make();
    cx.defer(move |cx| open(preview, units, generation, cx));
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

pub(crate) fn take(cx: &mut App) -> Option<Handoff> {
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
        show: false,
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
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        #[cfg(retained_ink)]
        terminal_cache::begin_frame();
        terminal_runs::begin_frame();

        let header_h = CHIP_ORIGIN[1] + CHIP;
        let chip_width = self.width.min((self.size[0] - CHIP_ORIGIN[0] - 40.).max(48.));
        let caption_px = self.caption_size.round().clamp(10., 24.) as u8;
        let scale = if self.scale.is_finite() && self.scale > 0. { self.scale } else { 1. };
        let workspace = mod_panel::Workspace::new(
            window,
            scale,
            [self.workspace_origin[0], header_h + self.workspace_origin[1]],
            header_h,
        );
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
        let pane_radius = px((self.pane_radius * scale).max(2.));
        let pane_fill = self.pane_fill;
        let fonts = self.fonts.clone();
        let look = self.look;
        let group_outline = self.group_outline;
        let panes = self.panes.iter().map(|entry| {
            let [left, top, width, height] = entry.rect;
            let focused = matches!(entry.content, PreviewContent::Terminal { focused: true, .. });
            let border_color = if group_outline {
                rgb(0x80bdff)
            } else if focused {
                rgb(0x5a687d)
            } else {
                rgb(0x384151)
            };
            let mut pane = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                .rounded(pane_radius)
                .bg(pane_fill)
                .border_1()
                .border_color(border_color)
                .overflow_hidden()
                .flex()
                .flex_col();
            let mut show_header = true;
            match &entry.content {
                PreviewContent::Terminal {
                    frame,
                    graphics,
                    decorations,
                    cell,
                    shift_rows,
                    insets,
                    baseline,
                    thickness,
                    focused,
                } => {
                    let inset = |i: usize| px(insets[i] * scale);
                    let layout_inset = |i: usize| inset(i) - px(1.);
                    let origin = point(px(left) + inset(0), px(header_h + top) + inset(1));
                    pane = pane.child(
                        div()
                            .absolute()
                            .left(layout_inset(0))
                            .top(layout_inset(1))
                            .right(layout_inset(2))
                            .bottom(layout_inset(3))
                            .overflow_hidden()
                            .child(terminal::surface_with_decorations(
                                workspace,
                                origin,
                                *shift_rows,
                                frame.clone(),
                                effects::Paint::default(),
                                graphics.clone(),
                                None,
                                *cell,
                                None,
                                pane_fill,
                                None,
                                *baseline,
                                *thickness,
                                fonts.clone(),
                                scale,
                                *focused,
                                look,
                                decorations.clone(),
                            )),
                    );
                }
                PreviewContent::Browser {
                    picture,
                    url,
                    chrome_height,
                    presenting,
                } => {
                    show_header = !presenting;
                    let (hdr_h, bar_h) = graffitty_client_core::chromium_presentation::effective_chrome_heights(
                        *presenting,
                        pane_header::HEIGHT,
                        *chrome_height,
                    );
                    let total_chrome = (hdr_h + bar_h) * scale;
                    let inset = graffitty_client_core::chromium_presentation::effective_page_inset(*presenting, PAGE_INSET) * scale;
                    if !presenting {
                        pane = pane
                            .child(div().h(px(pane_header::HEIGHT * scale)))
                            .child(
                                div()
                                    .h(px((*chrome_height * scale).max(0.)))
                                    .px(px(8. * scale))
                                    .flex()
                                    .items_center()
                                    .text_size(px((11. * scale).clamp(8., 15.)))
                                    .text_color(rgb(0x9fb0c4))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(url.clone()),
                            );
                    }
                    if let Some(picture) = picture {
                        let picture_el = match picture {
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
                        };
                        pane = pane.child(
                            div()
                                .flex_1()
                                .w(px((width - 2. * inset).max(1.)))
                                .h(px((height - total_chrome).max(1.)))
                                .ml(px((inset - 1.).max(0.)))
                                .overflow_hidden()
                                .child(picture_el),
                        );
                    }
                }
                PreviewContent::Empty => {}
            }
            if show_header {
                let title_h = (pane_header::HEIGHT * scale).max(12.);
                pane = pane.child(
                    div()
                        .absolute()
                        .left(px((8. * scale).max(4.)))
                        .top(px(0.))
                        .right(px((8. * scale).max(4.)))
                        .h(px(title_h))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .font_family(pane_header::TITLE_FONT)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px((12. * scale).clamp(9., 15.)))
                        .text_color(rgb(0xd7e3ea))
                        .child(div().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().child(entry.title.clone())),
                );
            }
            pane
        });
        let wires_layer = (!self.wires.is_empty()).then(|| {
            let wires = self.wires.clone();
            canvas(
                |_, _, _| (),
                move |bounds, _, win, _| {
                    for &(start, end, color) in &wires {
                        let a = bounds.origin + point(px(start[0]), px(start[1]));
                        let b = bounds.origin + point(px(end[0]), px(end[1]));
                        let mut stroke = PathBuilder::stroke(px(3.));
                        stroke.move_to(a);
                        stroke.line_to(b);
                        if let Ok(path) = stroke.build() {
                            win.paint_path(path, color);
                        }
                        // Arrowhead matching `WorkspaceDropPreview.gd:47-48`.
                        let dx = end[0] - start[0];
                        let dy = end[1] - start[1];
                        let len = dx.hypot(dy);
                        if len > 1e-3 {
                            let (ux, uy) = (dx / len, dy / len);
                            let (ox, oy) = (-uy, ux);
                            let mut head = PathBuilder::fill();
                            head.move_to(b);
                            head.line_to(bounds.origin + point(px(end[0] - ux * 14. + ox * 7.), px(end[1] - uy * 14. + oy * 7.)));
                            head.line_to(bounds.origin + point(px(end[0] - ux * 14. - ox * 7.), px(end[1] - uy * 14. - oy * 7.)));
                            head.close();
                            if let Ok(path) = head.build() {
                                win.paint_path(path, color);
                            }
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
        });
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
            div().relative().flex_1().w_full().overflow_hidden().bg(self.background).children(wires_layer).children(panes),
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

/// Borderless, out of the Window menu, and transparent to the pointer
/// (Godot's FLAG_MOUSE_PASSTHROUGH).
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
pub(crate) fn place(_: &Window, _: [f64; 2]) {}

/// Order a window in or out without closing it or changing the key window.
#[cfg(target_os = "macos")]
pub(crate) fn set_shown(win: &Window, shown: bool) {
    if let Some(window) = ns_window(win) {
        if shown { window.orderFront(None) } else { window.orderOut(None) }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn set_shown(_: &Window, _: bool) {}

/// While it follows a drag, a window lets the pointer through to the
/// window it covers and stays out of the Window menu.
#[cfg(target_os = "macos")]
pub(crate) fn pass_pointer(win: &Window, through: bool) {
    if let Some(window) = ns_window(win) {
        window.setIgnoresMouseEvents(through);
        window.setExcludedFromWindowsMenu(through);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn pass_pointer(_: &Window, _: bool) {}

#[cfg(test)]
mod tests {
    use super::{dragged_shape, fit_group, group_wires, rgb, thumbnail};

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

    #[test]
    fn group_wires_connect_right_to_left_edges_with_muted_color() {
        let placed = [("t1", [40., 100., 200., 120.]), ("t2", [300., 140., 200., 120.])];
        let edges = vec![
            ("t1".into(), "t2".into(), false),
            ("t2".into(), "t1".into(), true),
            ("t1".into(), "t9".into(), false),
        ];
        let wires = group_wires(&placed, &edges);
        assert_eq!(wires.len(), 2);
        assert_eq!(wires[0], ([240., 160.], [300., 200.], rgb(0x80bdff)));
        assert_eq!(wires[1], ([500., 200.], [40., 160.], rgb(0x89939f)));
    }

    #[test]
    fn a_group_is_fitted_and_centred_in_the_window() {
        // Two 400 x 300 panes side by side in a 1080 x 760 window, 42 pt header.
        let placed = fit_group(&[[100., 100., 400., 300.], [500., 100., 400., 300.]], [1080., 760.], 42.);
        assert_eq!(placed, [[40., 150.5, 500., 375.], [540., 150.5, 500., 375.]]);
    }

    #[test]
    fn the_thumbnail_fits_the_main_area() {
        let (size, panes) = thumbnail([0., 34., 1280., 640.], [320., 200.], &[[0., 34., 640., 640.], [640., 354., 640., 320.]]);
        assert_eq!(size, [320., 160.]);
        assert_eq!(panes, [[0., 0., 160., 160.], [160., 80., 160., 80.]]);
        let (size, _) = thumbnail([0., 0., 400., 800.], [320., 200.], &[]);
        assert_eq!(size, [100., 200.]);
    }

    /// Mirrors `retained_handoff_smoke.gd`: a terminal frame captured into
    /// `PreviewContent::Terminal` via `held_frame` remains intact after the
    /// source terminal clears or its live subscription is removed.
    #[test]
    fn retained_terminal_frame_survives_source_clear_and_removal() {
        use super::{PreviewContent, PreviewPane, pane_drag::held_frame};
        use graffitty_protocol::{Cell, Frame};
        use std::{collections::BTreeMap, rc::Rc};

        let make_frame = |text: &str| {
            Rc::new(Frame {
                columns: 80,
                rows: 24,
                foreground: "#ffffff".into(),
                background: "#000000".into(),
                title: String::new(),
                exited: false,
                font_size: 18,
                cursor: vec![0, 0],
                cursor_color: None,
                cursor_style: 0,
                input_modes: Vec::new(),
                kitty_keys: 0,
                lines: vec![vec![Cell(0, 1, text.into(), "#d8a0ff".into(), "#000000".into(), 0)]],
            })
        };

        let mut frames = BTreeMap::from([(1_u64, make_frame("RETAINED HANDOFF TEXT 0123456789"))]);
        let mut previews = BTreeMap::new();
        let captured = held_frame(&frames, &previews, None, 1).expect("live terminal frame");
        let pane = PreviewPane {
            rect: [0., 0., 640., 400.],
            title: "t1".into(),
            content: PreviewContent::Terminal {
                frame: captured.clone(),
                graphics: None,
                decorations: None,
                cell: [9., 18.],
                shift_rows: 0.,
                insets: [0.; 4],
                baseline: None,
                thickness: 1.,
                focused: true,
            },
        };

        // Clearing the source terminal and destroying its live entry cannot mutate the preview snapshot.
        frames.insert(1, make_frame(""));
        frames.remove(&1);
        previews.clear();
        match &pane.content {
            PreviewContent::Terminal { frame, .. } => {
                assert_eq!(frame.lines[0][0].2, "RETAINED HANDOFF TEXT 0123456789");
            }
            _ => panic!("expected terminal preview content"),
        }

        // Fallback precedence preserves retained frames across previews and carried drag state,
        // while live frames take precedence over both previews and carried drag state.
        assert_eq!(
            held_frame(&frames, &previews, Some(&captured), 1).unwrap().lines[0][0].2,
            "RETAINED HANDOFF TEXT 0123456789"
        );
        previews.insert(1, make_frame("PREVIEW SNAPSHOT"));
        assert_eq!(
            held_frame(&frames, &previews, Some(&captured), 1).unwrap().lines[0][0].2,
            "PREVIEW SNAPSHOT"
        );
        frames.insert(1, make_frame("LIVE FRAME"));
        assert_eq!(
            held_frame(&frames, &previews, Some(&captured), 1).unwrap().lines[0][0].2,
            "LIVE FRAME"
        );
    }

    /// Mirrors `retained_handoff_smoke.gd` header clearance: the preview header
    /// strip reserves `CHIP_ORIGIN[1] + CHIP` above both fitted workspace and
    /// connected-group panes.
    #[test]
    fn preview_header_strip_stays_above_fitted_workspace_and_group_panes() {
        use super::{CHIP, CHIP_ORIGIN, MINIMUM, fit_group_scaled};

        // Header strip reserves CHIP_ORIGIN[1] + CHIP above the workspace body.
        let header_h = CHIP_ORIGIN[1] + CHIP;
        assert!(header_h > CHIP);
        let workspace = [MINIMUM[0], MINIMUM[1] - header_h];
        let (fitted, panes) = thumbnail([0., 0., 1280., 800.], workspace, &[[0., 0., 1280., 800.]]);
        assert!(fitted[0] <= workspace[0] + 1e-3 && fitted[1] <= workspace[1] + 1e-3);
        assert!(panes[0][1] >= 0. && panes[0][1] + panes[0][3] <= workspace[1] + 1e-3);

        let (scale, placed) = fit_group_scaled(&[[0., 0., 400., 300.]], MINIMUM, header_h);
        assert!(scale > 0. && placed[0][1] >= 0. && placed[0][1] + placed[0][3] <= workspace[1] + 1e-3);
    }
}
