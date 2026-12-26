//! Pane title gestures and actions target the pane under the pointer.
use super::*;
use graffitty_client_config::bindings::Action;

/// Translate only server-owned titles. A pinned title can spell the same words.
pub(super) fn heading<'a>(
    meta: &'a serde_json::Value,
    key: &'a str,
    translate: impl FnOnce(&str) -> String,
) -> std::borrow::Cow<'a, str> {
    if let Some(pinned) = meta["pinned_title"].as_str().filter(|s| !s.is_empty()) {
        return pinned.into();
    }
    if let Some(name) = meta["builtin_title"].as_str().filter(|s| !s.is_empty()) {
        return translate(name).into();
    }
    meta["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(key).into()
}

impl Desktop {
    pub(super) fn pane_caption<'a>(&self, meta: &'a serde_json::Value, key: &'a str) -> std::borrow::Cow<'a, str> {
        if meta["title_is_fallback"] == true
            && let Some(layout) = meta["tab"].as_u64().and_then(|tab| self.state.layout.tabs.get(&tab))
            && let Some(index) = layout.numbered_keys().iter().position(|k| k == key)
        {
            return format!(".{} ({key})", index + 1).into();
        }
        heading(meta, key, |name| self.label(name))
    }
}

struct TitlePaint(u64);

impl gpu_canvas::Pass for TitlePaint {
    fn paint(&self, _: gpu_canvas::Frame, child: &mut AnyElement, window: &mut Window, cx: &mut App) {
        window.with_snapshot_owner(self.0, |window| child.paint(window, cx));
    }
}

pub(super) const HEIGHT: f32 = 30.;
/// A title line's height, in header units.
pub(super) const TITLE_HEIGHT: f32 = 28.;
pub(super) const TITLE_FONT: &str = "Open Sans";

pub(super) fn title_text(
    window: &Window, heading: SharedString, sheet_scale: f32, header_scale: f32, title_shift: f32,
) -> AnyElement {
    let mut style = window.text_style();
    style.font_family = TITLE_FONT.into();
    style.font_weight = FontWeight::SEMIBOLD;
    let run = style.to_run(heading.len());
    let line = window.text_system().shape_line(heading, px(20.), &[run], None);
    // Project one logical line. Shaping again at the animated font size
    // would change hinted advances and truncate a different last glyph.
    canvas(|_, _, _| (), move |bounds, _, win, _| {
        let origin = bounds.origin + point(
            px(2. * sheet_scale + title_shift),
            px(sheet_scale) + line.ascent.ceil() * header_scale,
        );
        for run in &line.runs {
            for glyph in &run.glyphs {
                let at = origin + glyph.position * header_scale;
                let size = px(20. * header_scale);
                if glyph.is_emoji {
                    let _ = win.paint_emoji(at, run.font_id, glyph.id, size);
                } else {
                    let _ = win.paint_glyph(at, run.font_id, glyph.id, size, rgb(0xffffff).into());
                }
            }
        }
    }).size_full().into_any_element()
}

/// A title in its slot, `budget` wide in header units. The slot clips one
/// shaped line. The ellipsis lives on the moving boundary, independently of
/// the glyphs passing under it.
pub(super) struct TitleInk {
    pub text: SharedString,
    /// The slot's top-left in the window.
    pub origin: [f32; 2],
    pub budget: f32,
    pub wide: f32,
    pub offset: f32,
    pub clipped: bool,
    pub navigation_zoom: f32,
}

impl TitleInk {
    fn element(self, workspace: mod_panel::Workspace, scale: f32, header_scale: f32, window: &Window) -> AnyElement {
        let shift = self.offset * header_scale;
        let paint = |text: SharedString, x: f32, width: f32, inset: f32| {
            let origin = [self.origin[0] + x, self.origin[1]];
            workspace.title(window, origin, text.clone(), width, header_scale)
                .unwrap_or_else(|| title_text(window, text, scale, header_scale, x - inset))
        };
        let line_width = (self.wide + 2. * self.navigation_zoom) * header_scale;
        if !self.clipped {
            return paint(self.text, shift, line_width, 0.);
        }
        let dots = title::ellipsis_width(window) * header_scale;
        let leading = shift < 0.;
        let inset = if leading { dots + 2. * scale } else { 0. };
        let end = if leading { 0. } else { dots };
        let dot_x = if leading { 0. } else { (self.budget * header_scale - dots).max(0.) };
        div().size_full().overflow_hidden()
            .child(div().absolute().top_0().h_full().left(px(inset)).right(px(end)).overflow_hidden()
                .child(paint(self.text, shift, line_width, inset)))
            .child(paint("…".into(), dot_x, dots + 1., 0.))
            .into_any_element()
    }
}

pub(super) fn show_status_strip(scale: f32) -> bool {
    HEIGHT * scale < 24.
}

/// The pane title scale (`title_navigation_scale`): the title is drawn at
/// `1 / navigation_zoom` on a canvas shown at `navigation_zoom`, so on
/// screen it keeps one size whatever the camera or the main area's fit, and
/// only the typing camera magnifies it. `sheet`: the drawn sheet scale;
/// `deliberate`: the same without typing magnification.
pub(super) fn header_scale(sheet: f32, deliberate: f32) -> f32 {
    sheet / deliberate.max(0.01)
}

/// Screen-space title band shared by live terminals and flying letters.
pub(super) fn title_band(scale: f32, header_scale: f32, height: f32, compact: bool) -> f32 {
    let line = scale + (TITLE_HEIGHT + 1.) * header_scale;
    let band = if compact { line } else { line.max(HEIGHT * header_scale) };
    band.min(height * scale)
}

/// Project the shared row origin with the pane, leaving the mod width unscaled.
pub(super) fn row(width: f32, sheet_scale: f32, navigation_zoom: f32) -> [f32; 2] {
    let [left, width] = graffitty_workspace_core::tiling::pane_header_row(width, navigation_zoom.recip(), 8.);
    [left * sheet_scale, width]
}

pub(super) const ICONS: &[(&str, &[u8])] = &[
    (
        "folder-tree.svg",
        include_bytes!("../icons/folder-tree.svg"),
    ),
    (
        "chromium-white.svg",
        include_bytes!("../../../docs/images/pane/chromium.svg"),
    ),
    (
        "split-right.svg",
        include_bytes!("../../../docs/images/pane/split-right.svg"),
    ),
    (
        "split-down.svg",
        include_bytes!("../../../docs/images/pane/split-down.svg"),
    ),
    (
        "x.svg",
        include_bytes!("../icons/x.svg"),
    ),
];

/// WorkspacePane.set_compact_header: hide the compact close button once its
/// 24 pt icon shrinks below 10% of the projected title height.
pub(super) fn show_compact_close(scale: f32, title_height: f32) -> bool {
    24. * scale >= title_height * 0.1
}

fn title_line_height(window: &Window) -> f32 {
    let mut face = font(TITLE_FONT);
    face.weight = FontWeight::SEMIBOLD;
    let system = window.text_system();
    let font_id = system.resolve_font(&face);
    let ascent = f32::from(system.ascent(font_id, px(20.)));
    let descent = f32::from(system.descent(font_id, px(20.))).abs();
    2. * ascent.ceil() - ascent + descent
}

const DEFAULT_GAP: f32 = 4.;
const TITLE_MIN_WIDTH: f32 = 60.;

fn full_header_width(terminal: bool) -> f32 {
    24. + 64. + if terminal { 24. + 24. + 28. + 28. + DEFAULT_GAP * 4. } else { 0. }
}

/// Exact `hit("title").rect.w` produced by `graffitty_mods::layout::compute`
/// for the bundled `pane-header/main.js` title-only tree inside `(width.max(1.), HEIGHT)`:
/// Taffy rounds `min_w(60).max(clamped)` and `layout::paint` intersects with `[0, clamped]`.
fn title_only_slot_width(width: f32) -> f32 {
    let clamped = width.max(1.);
    clamped.max(TITLE_MIN_WIDTH).round().min(clamped)
}

/// Whether the bundled `res://mods/pane-header/main.js` produces zero draws,
/// zero action buttons, and zero agent icons (only the host-painted `title` slot).
fn is_bundled_title_only(header: &Header, expanded: bool, touch: bool, has_status: bool) -> bool {
    if expanded {
        return false;
    }
    if header.compact {
        return !header.focused || touch;
    }
    !header.hovered
        && !touch
        && header.width >= full_header_width(header.terminal)
        && (header.status_strip || !has_status)
}

/// Every mod pointer event records a cursor, even an arrow on a press
/// without a prior move. Consume it once when the buttons disappear.
pub(super) fn reset_header_input(
    host: &mut graffitty_mods::Mods,
    copy: u64,
    cursors: &mut BTreeMap<u64, graffitty_mods::Cursor>,
    tooltips: &mut BTreeMap<u64, String>,
) {
    if cursors.remove(&copy).is_some() {
        tooltips.remove(&copy);
        host.pointer(copy, graffitty_mods::PointerEvent::Cancel { x: -1., y: -1. });
    }
}

pub(super) struct HeaderLayout {
    pub(super) title: Option<graffitty_mods::Rect>,
    pub(super) interactive: Option<(u64, graffitty_mods::Frame)>,
}

impl HeaderLayout {
    pub(super) fn title_width(&self) -> f32 {
        self.title.map_or(0., |rect| rect.w)
    }

    fn buttons(frame: &graffitty_mods::Frame) -> impl Iterator<Item = &graffitty_mods::Hit> {
        frame.hits.iter().filter(|hit| {
            matches!(hit.key.as_str(), "expand" | "filetree" | "chromium" | "split_right" | "split_down" | "close" | "agent")
        })
    }

    pub(super) fn button_holes(&self, left: f32, header_scale: f32) -> Vec<[f32; 4]> {
        let Some((_, frame)) = &self.interactive else { return Vec::new() };
        Self::buttons(frame).map(|hit| {
            let r = hit.rect;
            [left + r.x * header_scale, r.y * header_scale, r.w * header_scale, r.h * header_scale]
        }).collect()
    }

    /// Only this existing button may receive input above a covered pane’s blocker.
    pub(super) fn covered_expand(&self, left: f32, header_scale: f32) -> Option<[f32; 4]> {
        let (_, frame) = self.interactive.as_ref()?;
        let r = Self::buttons(frame).find(|hit| hit.key == "expand")?.rect;
        Some([left + r.x * header_scale, r.y * header_scale, r.w * header_scale, r.h * header_scale])
    }
}

/// What the pane-header mod needs from the host.
pub(super) struct Header {
    pub width: f32,
    pub terminal: bool,
    pub compact: bool,
    pub focused: bool,
    pub hovered: bool,
    pub status_strip: bool,
    /// Behind an expanded tile, where only Expand takes input.
    pub covered: bool,
}

impl Desktop {
    pub(super) fn header_hover(&mut self, id: u64, inside: bool, win: &mut Window, cx: &mut Context<Self>) {
        if inside {
            self.hovered_header = Some(id);
        } else if self.hovered_header == Some(id) {
            self.hovered_header = None;
            self.pane_header_leave(id, win, cx);
        } else {
            return;
        }
        cx.notify();
    }

    /// Lay out a pane's header: either the title-only fast path or the mod's copy and frame.
    /// Covering a tile hides its dead buttons but keeps its ordinary layout.
    pub(super) fn pane_header_layout(
        &self,
        id: u64,
        key: &str,
        header: Header,
        navigation_zoom: f32,
        window: &Window,
    ) -> Option<HeaderLayout> {
        let layout = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab));
        let tiled = layout.is_some_and(|l| l.enabled && l.window(key).is_some_and(|w| w.in_main()));
        let expanded = layout.and_then(|l| l.expanded_tile()) == Some(key);
        let spec = self.settings.mods.get("pane-header");
        let bundled = spec.is_some_and(|spec| {
            spec.enabled != Some(false)
                && spec.entry.as_deref() == Some("res://mods/pane-header/main.js")
        });
        let touch = self.touch.enabled;
        // The bundled compact title slot never shows a status badge.
        let compact_slot = bundled && header.compact && is_bundled_title_only(&header, expanded, touch, false);
        let status = if compact_slot {
            ""
        } else {
            self.connection.client.graph()
                .and_then(|g| g.nodes.iter().find(|n| n.node == key))
                .and_then(|n| n.extra.get("status").and_then(Value::as_str))
                .filter(|s| matches!(*s, "waiting" | "blocked"))
                .unwrap_or("")
        };
        if bundled && spec.is_some_and(|spec| spec.props.is_empty())
            && is_bundled_title_only(&header, expanded, touch, !status.is_empty())
        {
            self.prepare_title_only_header(id)?;
            return Some(HeaderLayout {
                title: Some(graffitty_mods::Rect::new(0., 0., title_only_slot_width(header.width), HEIGHT)),
                interactive: None,
            });
        }
        if compact_slot {
            let props = json!({"part": "header", "compact": true, "compact_close": false,
                "touch": touch, "width": 0., "status": "", "gap": DEFAULT_GAP});
            return self.pane_header_frame(id, props, header.width, window);
        }
        let status_label = match status {
            "" => String::new(),
            other => self.label(&format!("{}{}", other[..1].to_uppercase(), &other[1..])),
        };
        let filetree_open = self
            .metadata
            .get(&id)
            .and_then(|m| m["filetree_open"].as_bool())
            .unwrap_or_else(|| {
                self.metadata.get(&id).is_some_and(|m| {
                    m["filetree"]["owner"].is_u64() || m["filetree_owner"].is_u64()
                }) || self.metadata.values().any(|m| {
                    m["filetree"]["owner"].as_u64() == Some(id)
                        || m["filetree_owner"].as_u64() == Some(id)
                })
            });
        let compact_close =
            header.compact && header.focused && show_compact_close(navigation_zoom, title_line_height(window));
        let props = json!({
            "part": "header", "width": header.width, "terminal": header.terminal,
            "compact": header.compact, "compact_close": compact_close,
            "hovered": header.hovered, "touch": touch, "status": status, "status_label": status_label,
            "status_strip": header.status_strip, "filetree_open": filetree_open, "gap": DEFAULT_GAP,
            "covered": header.covered, "tiled": tiled, "can_expand": tiled && layout.is_some_and(|l| l.can_expand(key)), "expanded": expanded,
            "icon_color": "#ffffff",
            "tooltips": {
                "expand": self.label(if expanded { "Restore pane size" } else { "Expand pane to Main View" }),
                "filetree": self.label(if filetree_open { "Close filetree for this pane" } else { "Open filetree for this pane" }),
                "chromium": self.label("Open a new Chromium for this terminal"),
                "close": self.label("Close pane"),
                "split_right": self.label(if touch { "Tap: new pane right. Press and hold: new pane left." }
                    else { "Left-click: new pane right. Right-click: new pane left." }),
                "split_down": self.label(if touch { "Tap: new pane below. Press and hold: new pane above." }
                    else { "Left-click: new pane below. Right-click: new pane above." }),
            },
        });
        self.pane_header_frame(id, props, header.width, window)
    }

    /// A pane's title: a custom pane-header mod's, else `ink`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn header_title(&self, id: u64, ink: TitleInk, workspace: mod_panel::Workspace, scale: f32, header_scale: f32, window: &Window, cx: &App) -> AnyElement {
        match self.custom_pane_title(id, &ink.text, ink.budget, header_scale, window, cx) {
            Some(title) => div().size_full().overflow_hidden()
                .child(div().absolute().left(px(2. * scale)).top(px(scale)).child(title))
                .into_any_element(),
            None => ink.element(workspace, scale, header_scale, window),
        }
    }

    /// Zoomed out, the title keeps its screen size and covers terminal rows:
    /// they show at half strength under it (`band` px deep), so the title
    /// reads over them. The progress bar sits under the title's cut.
    pub(super) fn title_shade(&self, id: u64, band: f32, border: f32, width: f32, scale: f32, window: &mut Window) -> Vec<Div> {
        let body_top = HEIGHT * scale;
        let shade = (band > body_top).then(|| {
            div().absolute().left_0().right_0().top(px(body_top - border)).h(px(band - body_top))
                .bg(Rgba { a: 0.5, ..self.pane_fill })
        });
        let bar = self.mirrors.get(&id)
            .and_then(|m| title::progress_bar(&m.progress, band.max(body_top) - border, width, scale, window));
        shade.into_iter().chain(bar).collect()
    }

    /// Run a header button for the pane whose header copy sent it.
    pub(super) fn pane_header_action(&mut self, pane: Option<u64>, action: &str, cx: &mut Context<Self>) -> Result<()> {
        use Action::*;
        let Some(id) = pane else { return Ok(()) };
        if action == "expand" {
            // Keep focus on the current pane until the server's expanded
            // layout arrives and expansion begins on screen.
            return self.expand_pane(id);
        }
        let action = match action {
            "filetree" => ToggleFiletreeFocus,
            "chromium" => NewChromium,
            "split_right" => NewPaneRight,
            "split_down" => NewPaneBelow,
            "close" => ClosePane,
            _ => return Ok(()),
        };
        self.retain_navigation_focus(self.tab.map(|tab| (tab, id)));
        self.pane = Some(id);
        self.perform(action, cx)
    }

    pub(super) fn pane_header(
        &self,
        id: u64,
        key: &str,
        title_ink: AnyElement,
        layout: Option<HeaderLayout>,
        sheet_scale: f32,
        header_scale: f32,
        header_left: f32,
        border: [bool; 4],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use Action::*;
        // The mod's title slot: the host paints the projected title there, and it
        // is the drag and context-menu target. It never covers a button.
        let slot = layout.as_ref().and_then(|layout| layout.title);
        let title = self
            .geometry_handle(
                div()
                    .cursor_move()
                    .absolute()
                    .top_0()
                    .h_full()
                    .left(px(slot.map_or(0., |r| r.x) * header_scale))
                    .w(slot.map_or(Length::from(relative(1.)), |r| Length::from(px(r.w * header_scale))))
                    .truncate(),
                pane_drag::Handle::Position(key.to_owned()),
                sheet_scale,
                cx,
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                    ui.begin_right_drag_header(id, e);
                    cx.stop_propagation();
                }),
            )
            .child(gpu_canvas::GpuCanvas::new(title_ink, TitlePaint(id)));
        // The mod lays out against the outer pane width. Anchor the whole
        // header there so losing a split border cannot move icons or hits.
        let [left, top, right, _] = border.map(|edge| px(-f32::from(edge)));
        let hover_area = div()
            .absolute()
            .top(top)
            .left(left)
            .right(right)
            .h(px(HEIGHT * header_scale))
            .id(("pane-header", id))
            .on_hover(cx.listener(move |ui, &inside, win, cx| ui.header_hover(id, inside, win, cx)));
        let mut row = div()
            .absolute()
            .top_0()
            .left(px(header_left))
            .right(px(8. * sheet_scale))
            .h(px(HEIGHT * header_scale));
        if let Some(layout) = layout {
            if let Some((copy, frame)) = layout.interactive {
                let buttons: Vec<_> = HeaderLayout::buttons(&frame).map(|hit| {
                    let r = hit.rect;
                    let tip = self.mod_panels.borrow().tooltip(copy, r.x + r.w / 2., r.y + r.h / 2.);
                    (hit.key.clone(), r, tip)
                }).collect();
                let element = self.pane_header_element(copy, frame, header_scale, cx);
                // Native tooltips and the splits' right-click reverse direction.
                // Zoomed out, the header keeps its size while the body shrinks,
                // so a button can cover terminal rows. These hit areas sit under
                // the mod's element: the mod sees the press first, then the
                // button keeps it from the terminal underneath.
                for (name, rect, tip) in buttons {
                    let reverse = match name.as_str() {
                        "split_right" => Some(NewPaneLeft),
                        "split_down" => Some(NewPaneAbove),
                        _ => None,
                    };
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("pane-header-{id}-{name}")))
                            .absolute()
                            .left(px(rect.x * header_scale))
                            .top(px(rect.y * header_scale))
                            .w(px(rect.w * header_scale))
                            .h(px(rect.h * header_scale))
                            .cursor_pointer()
                            .when(self.touch.enabled, |d| d.child(self.touch_control_surface()))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .when_some(tip.filter(|t| !t.is_empty() && !self.touch.enabled), |d, tip| {
                                d.tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone().into())).into())
                            })
                            .when_some(reverse, |d, reverse| {
                                // Before the mod's element above, which takes every press.
                                d.capture_any_mouse_down(cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                                    if e.button != MouseButton::Right { return; }
                                    ui.retain_navigation_focus(ui.tab.map(|tab| (tab, id)));
                                    ui.pane = Some(id);
                                    ui.focus.focus(win, cx);
                                    let result = ui.perform(reverse, cx);
                                    ui.result(result, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }))
                            }),
                    );
                }
                row = row.child(element);
            }
        }
        hover_area.child(row.child(title))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn zoomed_title_dim_band_extends_into_the_terminal_but_stops_at_the_pane_edge() {
        use super::{HEIGHT, header_scale, title_band};
        let zoom = 0.75;
        let header = header_scale(zoom, zoom);
        assert_eq!(title_band(zoom, header, 300., false) - HEIGHT * zoom, 7.5);
        assert_eq!(title_band(zoom, header, 300., true), 29.75);
        assert_eq!(title_band(zoom, header, 20., false), 15.);
        assert_eq!(title_band(1., 1., 300., false), HEIGHT);
    }

    /// Cmd+B changes the main area's fit (and, once reflowed, possibly the
    /// grid): the title keeps its on-screen size either way.
    #[test]
    fn title_size_ignores_the_main_area_fit() {
        use super::header_scale;
        // Docks shown: the area fits at 0.82; hidden, before and after the
        // reflow, at 1.0 and at an unchanged grid.
        for fit in [0.82, 1.0, 1.17, 0.4] {
            assert!((header_scale(fit, fit) - 1.).abs() < 1e-6, "fit {fit}");
        }
        // Typing magnification still enlarges it, by its own factor only.
        assert!((header_scale(0.82 * 1.1, 0.82) - 1.1).abs() < 1e-6);
        assert!((header_scale(1.1, 1.) - 1.1).abs() < 1e-6);
    }

    use crate::{AssetSource, dock};

    #[test]
    fn compact_close_hides_below_ten_percent_of_title_height() {
        use super::show_compact_close;
        // 28 px title line -> 10% is 2.8 px -> threshold scale is 2.8 / 24 ≈ 0.1167.
        assert!(show_compact_close(1.0, 28.));
        assert!(show_compact_close(0.12, 28.));
        assert!(!show_compact_close(0.1, 28.));
    }

    #[test]
    fn chromium_button_resolves_the_segmented_monochrome_artwork() {
        let icon = dock::Icons.load("chromium-white.svg").unwrap().unwrap();
        assert_eq!(
            icon.as_ref(),
            include_bytes!("../../../docs/images/pane/chromium.svg")
        );
    }

    fn test_mod_host() -> graffitty_mods::Mods {
        graffitty_mods::Mods::new(graffitty_mods::Options {
            state_dir: None,
            log: Box::new(|_, _| {}),
            translate: Box::new(str::to_owned),
        })
        .expect("init graffitty_mods host")
    }

    fn pane_header_props(
        header: &super::Header,
        expanded: bool,
        touch: bool,
        compact_close: bool,
        status: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "part": "header",
            "width": header.width,
            "terminal": header.terminal,
            "compact": header.compact,
            "compact_close": compact_close,
            "hovered": header.hovered,
            "touch": touch,
            "status": status,
            "status_label": status,
            "status_strip": header.status_strip,
            "covered": header.covered,
            "filetree_open": false,
            "gap": 4,
            "tiled": true,
            "can_expand": true,
            "expanded": expanded,
            "icon_color": "#ffffff",
            "tooltips": {
                "expand": "Expand",
                "filetree": "Filetree",
                "chromium": "Chromium",
                "close": "Close",
                "split_right": "Split right",
                "split_down": "Split down",
            },
        })
    }

    #[test]
    fn covered_expand_uses_the_normal_toolbar_slot_without_replacing_close() {
        use super::{HEIGHT, Header, HeaderLayout};
        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host.load_source("pane-header", source, serde_json::json!({})).unwrap();
        for (touch, hovered) in [(true, false), (false, false), (false, true)] {
            let mut lay_out = |covered| {
                let header = Header { width: 400., terminal: true, compact: false, focused: false, hovered, status_strip: false, covered };
                host.set_props(copy, pane_header_props(&header, false, touch, false, ""));
                let frame = host.frame(copy, (header.width, HEIGHT), &mut graffitty_mods::MonospaceMeasure).unwrap();
                HeaderLayout { title: frame.hits.iter().find(|hit| hit.key == "title").map(|hit| hit.rect), interactive: Some((copy, frame)) }
            };
            let layout = lay_out(false);
            let covered = lay_out(true);
            let holes = layout.button_holes(8., 1.);
            assert_eq!(covered.title, layout.title);
            if !touch && !hovered {
                assert!(covered.button_holes(8., 1.).is_empty());
                continue;
            }
            let frame = &layout.interactive.as_ref().unwrap().1;
            let keys: Vec<_> = HeaderLayout::buttons(frame).map(|hit| hit.key.as_str()).collect();
            assert_eq!(keys, ["filetree", "chromium", "split_right", "split_down", "expand", "close"]);
            assert_eq!(covered.button_holes(8., 1.), [holes[4]], "only Expand shows, in its usual slot");
            assert_eq!(covered.covered_expand(8., 1.), Some(holes[4]));
            assert!(holes[4][0] + holes[4][2] <= holes[5][0]);
        }
    }

    #[test]
    fn chromium_header_omits_monitor_and_terminal_only_shortcuts() {
        use super::{HEIGHT, Header, HeaderLayout};
        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host.load_source("pane-header", source, serde_json::json!({})).unwrap();
        for (hovered, touch, tiled, expected) in [
            (true, false, true, &["expand", "close"][..]),
            (false, true, true, &["expand", "close"][..]),
            (true, false, false, &["close"][..]),
            (false, true, false, &["close"][..]),
        ] {
            let header = Header {
                width: 400.,
                terminal: false,
                compact: false,
                focused: true,
                hovered,
                status_strip: false,
                covered: false,
            };
            let mut props = pane_header_props(&header, false, touch, false, "");
            props["tiled"] = serde_json::json!(tiled);
            host.set_props(copy, props);
            let frame = host
                .frame(copy, (header.width, HEIGHT), &mut graffitty_mods::MonospaceMeasure)
                .unwrap();
            assert!(
                frame.hits.iter().all(|hit| !hit.key.eq_ignore_ascii_case("monitor")),
                "Chromium header must not expose a monitor shortcut: {:?}",
                frame.hits.iter().map(|hit| hit.key.as_str()).collect::<Vec<_>>()
            );
            let keys: Vec<_> = HeaderLayout::buttons(&frame).map(|hit| hit.key.as_str()).collect();
            assert_eq!(keys, expected, "hovered={hovered} touch={touch} tiled={tiled}");
        }
    }

    #[test]
    fn expand_and_close_stay_on_the_right_edge_during_motion() {
        use super::{HEIGHT, Header, HeaderLayout, header_scale, row};
        use graffitty_mods::MonospaceMeasure;

        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host.load_source("pane-header", source, serde_json::json!({})).unwrap();
        for zoom in [0.82, 1., 1.17] {
            let scale = zoom * 1.1;
            let mut first = None;
            for x in [828., 771.0454, 663.426, 8., 554.625, 828.] {
                let [left, width] = row(1592. - x, scale, zoom);
                let header = Header {
                    width, terminal: true, compact: false, focused: true, hovered: true, status_strip: false,
                    covered: false,
                };
                host.set_props(copy, pane_header_props(&header, x < 828., false, false, ""));
                let frame = host.frame(copy, (width, HEIGHT), &mut MonospaceMeasure).unwrap();
                let layout = HeaderLayout { title: None, interactive: Some((copy, frame)) };
                let holes = layout.button_holes(left, header_scale(scale, zoom));
                let frame = &layout.interactive.as_ref().unwrap().1;
                let centers = ["expand", "close"].map(|key| {
                    let index = HeaderLayout::buttons(frame).position(|hit| hit.key == key).unwrap();
                    let [dx, _, w, _] = holes[index];
                    x * scale + dx + w / 2.
                });
                let start = first.get_or_insert(centers);
                for i in 0..2 {
                    assert!((centers[i] - start[i]).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn title_only_zoom_cancels_held_close_and_leaves_idle_headers_clean() {
        use super::{HEIGHT, Header, is_bundled_title_only, reset_header_input};
        use graffitty_mods::{MonospaceMeasure, PointerEvent, Request, engine::Button};
        use std::collections::BTreeMap;

        let mut header = Header {
            width: 400., terminal: true, compact: false, focused: false, hovered: true, status_strip: false,
            covered: false,
        };
        let props = pane_header_props(&header, false, false, false, "");
        let size = (header.width, HEIGHT);
        let source = include_str!("../mods/pane-header/main.js");
        // Leave alone clears hover while retaining the press. The control must
        // actually fire Close or a missed hit could make this test pass.
        for (moved, cancel) in [(false, false), (false, true), (true, true)] {
            let mut host = test_mod_host();
            let copy = host.load_source("pane-header", source, props.clone()).unwrap();
            let initial = host.frame(copy, size, &mut MonospaceMeasure).unwrap();
            let rect = initial.hits.iter().find(|h| h.key == "close").unwrap().rect;
            let (x, y) = (rect.x + rect.w / 2., rect.y + rect.h / 2.);
            let mut cursors = BTreeMap::new();
            let mut tooltips = BTreeMap::new();
            if moved {
                host.pointer(copy, PointerEvent::Move { x, y });
                tooltips.insert(copy, host.tooltip(copy, x, y).expect("Close tooltip"));
            }
            let down = PointerEvent::Down { x, y, button: Button::Left, click_count: 1 };
            let up = PointerEvent::Up { x, y, button: Button::Left };
            let press = host.pointer(copy, down);
            assert!(press.handled);
            cursors.insert(copy, press.cursor);
            assert_ne!(host.frame(copy, size, &mut MonospaceMeasure).unwrap().draws, initial.draws);

            // Zoom out skips the JS frame entirely. Zoom back to the same copy.
            header.compact = true;
            assert!(is_bundled_title_only(&header, false, false, false));
            if cancel {
                reset_header_input(&mut host, copy, &mut cursors, &mut tooltips);
                assert!(cursors.is_empty() && tooltips.is_empty());
                // Past the idle deadline an extra pointer event dirties layout.
                host.tick(10_000.);
                host.frame(copy, size, &mut MonospaceMeasure).unwrap();
                assert!(!host.needs_frame(copy));
                reset_header_input(&mut host, copy, &mut cursors, &mut tooltips);
                assert!(!host.needs_frame(copy), "idle frame dispatched another pointer event");
            } else {
                host.pointer(copy, PointerEvent::Leave);
            }
            header.compact = false;
            assert!(!is_bundled_title_only(&header, false, false, false));
            host.set_props(copy, props.clone());
            let restored = host.frame(copy, size, &mut MonospaceMeasure).unwrap();
            if cancel {
                assert_eq!(restored.draws, initial.draws, "Close stayed highlighted");
            }
            host.pointer(copy, up);
            if cancel {
                assert!(host.take_requests().is_empty(), "stale Close click after zoom, moved={moved}");
                host.pointer(copy, down);
                host.pointer(copy, up);
            }
            assert!(matches!(host.take_requests().as_slice(),
                [Request::Run { name, args, .. }] if name == "PaneHeaderAction" && args["action"] == "close"));
        }
    }

    #[test]
    fn title_only_fast_path_matches_real_pane_header_mod_bit_for_bit() {
        use super::{HEIGHT, Header, is_bundled_title_only, title_only_slot_width};
        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host
            .load_source("pane-header", source, serde_json::json!({"part": "header"}))
            .expect("load bundled pane-header mod");
        let mut measure = graffitty_mods::MonospaceMeasure;

        // Compact unfocused & touch headers across sub-60, rounding-boundary, and wide widths.
        let compact_widths = [
            0.0, 1.0, 20.3, 42.1, 59.4, 59.6, 60.0, 60.4, 123.4, 123.6, 207.9, 208.0, 400.5,
        ];
        for &width in &compact_widths {
            for terminal in [true, false] {
                for (focused, touch) in [(false, false), (false, true), (true, true)] {
                    let header = Header {
                        width,
                        terminal,
                        compact: true,
                        focused,
                        hovered: true,
                        status_strip: false,
                        covered: false,
                    };
                    assert!(is_bundled_title_only(&header, false, touch, true));
                    let props = pane_header_props(&header, false, touch, false, "waiting");
                    host.set_props(copy, props);
                    let frame = host
                        .frame(copy, (width.max(1.), HEIGHT), &mut measure)
                        .expect("layout compact header");
                    assert!(frame.draws.is_empty(), "compact width={width} had draws");
                    assert!(!frame.animated_text);
                    for hit in &frame.hits {
                        assert!(hit.handlers.is_empty(), "unexpected handler on {}", hit.key);
                        assert!(hit.tooltip.is_none(), "unexpected tooltip on {}", hit.key);
                        assert!(!hit.cursor_pointer && !hit.hover_style);
                    }
                    let title = frame
                        .hits
                        .iter()
                        .find(|hit| hit.key == "title")
                        .expect("title hit");
                    assert_eq!(
                        title.rect,
                        graffitty_mods::Rect::new(0., 0., title_only_slot_width(width), HEIGHT),
                        "compact width={width} terminal={terminal}"
                    );
                }
            }
        }

        // Resting non-compact desktop headers (wide enough not to be narrow, unhovered, no badge).
        for (terminal, widths) in [
            (true, &[208.0_f32, 250.4, 250.6, 400.0][..]),
            (false, &[88.0_f32, 123.4, 123.6, 300.0][..]),
        ] {
            for &width in widths {
                for (status_strip, status) in [(false, ""), (true, "waiting")] {
                    let header = Header {
                        width,
                        terminal,
                        compact: false,
                        focused: true,
                        hovered: false,
                        status_strip,
                        covered: false,
                    };
                    assert!(is_bundled_title_only(&header, false, false, !status.is_empty()));
                    let props = pane_header_props(&header, false, false, false, status);
                    host.set_props(copy, props);
                    let frame = host
                        .frame(copy, (width.max(1.), HEIGHT), &mut measure)
                        .expect("layout resting header");
                    assert!(frame.draws.is_empty(), "resting width={width} had draws");
                    for hit in &frame.hits {
                        assert!(hit.handlers.is_empty());
                        assert!(hit.tooltip.is_none());
                    }
                    let title = frame
                        .hits
                        .iter()
                        .find(|hit| hit.key == "title")
                        .expect("title hit");
                    assert_eq!(
                        title.rect,
                        graffitty_mods::Rect::new(0., 0., title_only_slot_width(width), HEIGHT),
                        "resting width={width} terminal={terminal}"
                    );
                }
            }
        }
    }

    #[test]
    fn interactive_and_narrow_headers_stay_on_mod_path() {
        use super::{HEIGHT, Header, is_bundled_title_only};
        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host
            .load_source("pane-header", source, serde_json::json!({"part": "header"}))
            .expect("load bundled pane-header mod");
        let mut measure = graffitty_mods::MonospaceMeasure;

        // Narrow headers still run the mod, which decides which controls fit.
        let cases = [
            // (header, expanded, touch, compact_close, status)
            (Header { width: 300., terminal: true, compact: false, focused: true, hovered: true, status_strip: false, covered: false }, false, false, false, ""),
            (Header { width: 300., terminal: true, compact: false, focused: false, hovered: false, status_strip: false, covered: false }, true, false, false, ""),
            (Header { width: 300., terminal: true, compact: true, focused: true, hovered: false, status_strip: false, covered: false }, false, false, true, ""),
            (Header { width: 300., terminal: true, compact: false, focused: false, hovered: false, status_strip: false, covered: false }, false, true, false, ""),
            (Header { width: 207.9, terminal: true, compact: false, focused: false, hovered: false, status_strip: false, covered: false }, false, false, false, ""),
            (Header { width: 87.9, terminal: false, compact: false, focused: false, hovered: false, status_strip: false, covered: false }, false, false, false, ""),
            (Header { width: 300., terminal: true, compact: false, focused: false, hovered: false, status_strip: false, covered: false }, false, false, false, "waiting"),
        ];
        for (idx, (header, expanded, touch, compact_close, status)) in cases.into_iter().enumerate() {
            assert!(
                !is_bundled_title_only(&header, expanded, touch, !status.is_empty()),
                "case {idx} must stay on mod path"
            );
            let props = pane_header_props(&header, expanded, touch, compact_close, status);
            host.set_props(copy, props);
            let frame = host
                .frame(copy, (header.width.max(1.), HEIGHT), &mut measure)
                .expect("layout interactive header");
            // At less than 60 pt of title + 4 pt of gap + 24 pt of button,
            // even the last close action is removed by the mod.
            if header.width < 88. {
                assert!(frame.draws.is_empty());
                assert!(frame.hits.iter().any(|hit| hit.key == "title"));
                assert!(frame.hits.iter().all(|hit| !hit.cursor_pointer && hit.tooltip.is_none()));
            } else {
                assert!(!frame.draws.is_empty(), "case {idx} should draw controls");
            }
        }
    }

    #[test]
    fn compact_focused_close_excludes_title_slot_and_routes_close_once_without_other_actions() {
        use super::{HEIGHT, Header, HeaderLayout, is_bundled_title_only, show_compact_close};
        use graffitty_mods::{Mods, MonospaceMeasure, Options, PointerEvent, Request, engine::Button};

        let mut host = Mods::new(Options {
            state_dir: None,
            log: Box::new(|level, message| panic!("pane-header mod error ({level}): {message}")),
            translate: Box::new(str::to_owned),
        })
        .expect("init graffitty_mods host");
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host.load_source("pane-header", source, serde_json::json!({})).unwrap();
        let mut measure = MonospaceMeasure;

        assert!(show_compact_close(0.45, 28.));
        for width in [100., 170., 400.] {
            let header = Header {
                width,
                terminal: true,
                compact: true,
                focused: true,
                hovered: true,
                status_strip: false,
                covered: false,
            };
            assert!(!is_bundled_title_only(&header, false, false, false));
            host.set_props(copy, pane_header_props(&header, false, false, true, ""));
            let frame = host.frame(copy, (width, HEIGHT), &mut measure).unwrap();
            let keys: Vec<_> = HeaderLayout::buttons(&frame).map(|h| h.key.as_str()).collect();
            assert_eq!(keys, ["close"], "width={width}: compact header keeps only close");
            let title = frame.hits.iter().find(|h| h.key == "title").unwrap().rect;
            let close = frame.hits.iter().find(|h| h.key == "close").unwrap().rect;
            let (cx, cy) = (close.x + close.w / 2., close.y + close.h / 2.);
            assert!(
                title.x + title.w <= close.x && cx >= title.x + title.w,
                "width={width}: title drag slot ({title:?}) must exclude close hit ({close:?})"
            );
            let layout = HeaderLayout { title: Some(title), interactive: Some((copy, frame)) };
            let holes = layout.button_holes(0., 1.);
            assert_eq!(holes.len(), 1);
            assert!(cx >= holes[0][0] && cx <= holes[0][0] + holes[0][2]);

            host.pointer(copy, PointerEvent::Move { x: cx, y: cy });
            host.pointer(copy, PointerEvent::Down { x: cx, y: cy, button: Button::Left, click_count: 1 });
            host.pointer(copy, PointerEvent::Up { x: cx, y: cy, button: Button::Left });
            let requests = host.take_requests();
            assert_eq!(requests.len(), 1, "width={width}: compact close must dispatch once");
            assert!(
                matches!(&requests[0], Request::Run { copy: owner, name, args }
                    if *owner == copy && name == "PaneHeaderAction" && args["action"] == "close"),
                "unexpected request: {requests:?}"
            );
        }

        // Expanding back out of compact routes non-compact actions on the same copy.
        let full = Header {
            width: 400.,
            terminal: true,
            compact: false,
            focused: true,
            hovered: true,
            status_strip: false,
            covered: false,
        };
        host.set_props(copy, pane_header_props(&full, false, false, false, ""));
        let frame = host.frame(copy, (400., HEIGHT), &mut measure).unwrap();
        let split = frame.hits.iter().find(|h| h.key == "split_right").unwrap().rect;
        let (sx, sy) = (split.x + split.w / 2., split.y + split.h / 2.);
        host.pointer(copy, PointerEvent::Down { x: sx, y: sy, button: Button::Left, click_count: 1 });
        host.pointer(copy, PointerEvent::Up { x: sx, y: sy, button: Button::Left });
        let requests = host.take_requests();
        assert!(matches!(
            requests.as_slice(),
            [Request::Run { copy: owner, name, args }]
                if *owner == copy && name == "PaneHeaderAction" && args["action"] == "split_right"
        ));
    }

    #[test]
    fn toolbar_hover_toggles_nonoverlapping_rasterized_icons_clear_of_title() {
        use super::{HEIGHT, Header, HeaderLayout};
        use graffitty_mods::{Draw, MonospaceMeasure};

        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host.load_source("pane-header", source, serde_json::json!({})).unwrap();
        let mut measure = MonospaceMeasure;

        let header = Header {
            width: 400.,
            terminal: true,
            compact: false,
            focused: true,
            hovered: false,
            status_strip: false,
            covered: false,
        };
        let mut props = pane_header_props(&header, false, false, false, "");
        props["tiled"] = serde_json::json!(false);

        // Unhovered: zero toolbar icons, title spans the whole row.
        host.set_props(copy, props.clone());
        let idle = host.frame(copy, (400., HEIGHT), &mut measure).unwrap();
        assert!(idle.draws.is_empty(), "unhovered header should draw no toolbar icons");
        let idle_title = idle.hits.iter().find(|h| h.key == "title").unwrap().rect;
        assert_eq!(idle_title.w, 400.);

        // Hovered: 5 toolbar icons rasterize with non-empty ink in ordered, non-overlapping slots.
        props["hovered"] = serde_json::json!(true);
        host.set_props(copy, props.clone());
        let hovered = host.frame(copy, (400., HEIGHT), &mut measure).unwrap();
        let title = hovered.hits.iter().find(|h| h.key == "title").unwrap().rect;
        let keys: Vec<_> = HeaderLayout::buttons(&hovered).map(|h| h.key.as_str()).collect();
        assert_eq!(keys, ["filetree", "chromium", "split_right", "split_down", "close"]);
        let svgs: Vec<_> = hovered
            .draws
            .iter()
            .filter_map(|d| match d {
                Draw::Svg { rect, path, .. } => Some((*rect, path.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(svgs.len(), 5, "expected 5 toolbar SVG draws");
        let mut prev_right = title.x + title.w;
        for (rect, path) in svgs {
            assert!(rect.x >= prev_right, "icon overlaps title or previous icon: {rect:?} vs {prev_right}");
            prev_right = rect.x + rect.w;
            let bytes = if path.trim_start().starts_with('<') {
                std::borrow::Cow::Borrowed(path.as_bytes())
            } else {
                AssetSource::load(&dock::Icons, path)
                    .expect("load icon asset")
                    .expect("missing icon asset")
            };
            let svg_source = std::str::from_utf8(&bytes)
                .expect("utf8 svg")
                .replace("currentColor", "#ffffff");
            let tree = resvg::usvg::Tree::from_str(&svg_source, &Default::default()).expect("parse svg");
            let w = (rect.w * 2.).round() as u32;
            let h = (rect.h * 2.).round() as u32;
            let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h).expect("pixmap");
            let view = tree.size();
            let transform = resvg::tiny_skia::Transform::from_scale(
                w as f32 / view.width(),
                h as f32 / view.height(),
            );
            resvg::render(&tree, transform, &mut pixmap.as_mut());
            let ink = pixmap.pixels().iter().filter(|p| p.alpha() > 0).count();
            assert!(ink > 100, "icon {path} rasterized with too little ink: {ink}");
        }

        // Hover exit: all 5 icons disappear and the title slot recovers full width.
        props["hovered"] = serde_json::json!(false);
        host.set_props(copy, props);
        let exited = host.frame(copy, (400., HEIGHT), &mut measure).unwrap();
        assert!(exited.draws.is_empty(), "hover exit must clear toolbar icons");
        assert_eq!(exited.hits.iter().find(|h| h.key == "title").unwrap().rect.w, 400.);
    }

    /// (with GPUI's intentional layout-preserving policy, UI-13):
    /// `covered_expand` scales only the normal `expand` slot, stays strictly
    /// disjoint from `title`/`close`/other toolbar buttons, hides when not
    /// expandable or title-only, and tracks desktop hover reveal.
    #[test]
    fn covered_expand_slot_excludes_title_close_and_tracks_hover_and_expandability() {
        use super::{HEIGHT, Header, HeaderLayout};
        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host.load_source("pane-header", source, serde_json::json!({})).unwrap();
        let mut measure = graffitty_mods::MonospaceMeasure;

        let overlaps = |a: [f32; 4], b: [f32; 4]| {
            a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
        };

        // 1. Touch & desktop hovered expandable tiles (terminal and Chromium):
        //    `covered_expand` projects the `expand` slot alone and stays disjoint
        //    from `title`, `close`, and every other toolbar button.
        let (left, scale) = (12.0_f32, 1.5_f32);
        for (terminal, touch, hovered) in [(true, true, false), (false, true, false), (true, false, true)] {
            let header = Header { width: 400., terminal, compact: false, focused: false, hovered, status_strip: false, covered: false };
            host.set_props(copy, pane_header_props(&header, false, touch, false, ""));
            let frame = host.frame(copy, (header.width, HEIGHT), &mut measure).unwrap();
            let title = frame.hits.iter().find(|h| h.key == "title").unwrap().rect;
            let title_box = [left + title.x * scale, title.y * scale, title.w * scale, title.h * scale];
            let layout = HeaderLayout { title: Some(title), interactive: Some((copy, frame)) };
            let expand = layout.covered_expand(left, scale).expect("covered expand slot");
            assert!(expand[2] > 0. && expand[3] > 0.);
            assert!(!overlaps(expand, title_box), "covered_expand must not overlap title");
            let frame = &layout.interactive.as_ref().unwrap().1;
            let holes = layout.button_holes(left, scale);
            for (hit, hole) in HeaderLayout::buttons(frame).zip(&holes) {
                if hit.key == "expand" {
                    assert_eq!(*hole, expand);
                } else {
                    assert!(
                        !overlaps(expand, *hole),
                        "covered_expand must stay disjoint from {} ({expand:?} vs {hole:?})",
                        hit.key
                    );
                }
            }
        }

        // 2. Non-expandable (`can_expand=false`) or non-tiled (`tiled=false`) panes
        //    expose no `covered_expand` target on touch; non-tiled desktop also exposes none.
        for (touch, hovered, tiled, can_expand) in [
            (true, false, true, false),
            (true, false, false, false),
            (false, true, false, false),
        ] {
            let header = Header { width: 400., terminal: true, compact: false, focused: false, hovered, status_strip: false, covered: false };
            let mut props = pane_header_props(&header, false, touch, false, "");
            props["tiled"] = serde_json::json!(tiled);
            props["can_expand"] = serde_json::json!(can_expand);
            host.set_props(copy, props);
            let frame = host.frame(copy, (header.width, HEIGHT), &mut measure).unwrap();
            let layout = HeaderLayout { title: None, interactive: Some((copy, frame)) };
            assert_eq!(
                layout.covered_expand(left, scale),
                None,
                "touch={touch} hovered={hovered} tiled={tiled} can_expand={can_expand}"
            );
        }

        // 3. Desktop hover reveal (`covered-header` on_hover): false -> true -> false.
        for (hovered, expect_some) in [(false, false), (true, true), (false, false)] {
            let header = Header { width: 400., terminal: true, compact: false, focused: false, hovered, status_strip: false, covered: false };
            host.set_props(copy, pane_header_props(&header, false, false, false, ""));
            let frame = host.frame(copy, (header.width, HEIGHT), &mut measure).unwrap();
            let layout = HeaderLayout { title: None, interactive: Some((copy, frame)) };
            assert_eq!(layout.covered_expand(left, scale).is_some(), expect_some, "hovered={hovered}");
        }

        // 4. Control: title-only layout (`interactive: None`) exposes no `covered_expand` or holes.
        let title_only = HeaderLayout {
            title: Some(graffitty_mods::Rect::new(0., 0., 400., HEIGHT)),
            interactive: None,
        };
        assert_eq!(title_only.covered_expand(left, scale), None);
        assert!(title_only.button_holes(left, scale).is_empty());
    }

    #[test]
    fn compact_close_exact_ten_percent_boundary_and_narrow_touch_routing() {
        use super::{Header, is_bundled_title_only, show_compact_close};

        // Exact 10% threshold: 24 pt icon at 1.0x against 240 pt vs 241 pt title height.
        assert!(show_compact_close(1.0, 240.0));
        assert!(!show_compact_close(1.0, 241.0));

        // Unfocused compact desktop pane stays title-only even when hovered.
        let unfocused_compact = Header {
            width: 320.,
            terminal: true,
            compact: true,
            focused: false,
            hovered: true,
            status_strip: false,
            covered: false,
        };
        assert!(is_bundled_title_only(&unfocused_compact, false, false, false));

        // Zoomed-out touch compact pane stays title-only even when focused (no stray close).
        let touch_compact = Header { focused: true, ..unfocused_compact };
        assert!(is_bundled_title_only(&touch_compact, false, true, false));

        // Merely narrow touch panes at normal zoom stay on the mod path to keep close inside bounds.
        for width in [90.0_f32, 170.0] {
            let narrow_touch = Header {
                width,
                terminal: true,
                compact: false,
                focused: false,
                hovered: false,
                status_strip: false,
                covered: false,
            };
            assert!(!is_bundled_title_only(&narrow_touch, false, true, false), "width={width}");
        }
    }

    /// Title-scale checks for GPUI's live Push/Pull layer: during `14 -> 13` arrival
    /// (`0.4 < phase < 0.7`) and departure, header logical layout width stays
    /// identical to settled (no truncation jitter), header scale follows Push/Pull
    /// dolly proportionally without cancelling it, and pre-handoff (`405 ms`) ->
    /// settled (`420 ms`) converges monotonically to the resting non-zero projection
    /// within `< 0.25 px`.
    #[test]
    fn push_pull_arrival_keeps_header_layout_stable_and_lands_within_quarter_pixel() {
        use super::{HEIGHT, header_scale, row, title_band};
        use crate::tab_transition::{Departure, zoom};
        use std::time::{Duration, Instant};

        let area = [0.0_f32, 0.0, 1280.0, 800.0];
        let center = [640.0_f32, 400.0];
        let (pane_w, pane_h) = (640.0_f32, 400.0_f32);

        let arrival = Departure::arrival_only(14, area, -1.0);
        let t0 = Instant::now();
        arrival.prepare(true, t0);
        let mid_phase = arrival.phase_at(t0 + Duration::from_millis(210));
        assert!(mid_phase > 0.4 && mid_phase < 0.7, "mid-arrival phase {mid_phase}");
        let mid_ratio = arrival.scale(mid_phase, false);
        assert!(mid_ratio > 1.0, "backward pull-in arrives from ratio > 1, got {mid_ratio}");
        let depart_ratio = arrival.scale(mid_phase, true);
        assert!(depart_ratio < 1.0, "backward pull-in departing layer recedes < 1, got {depart_ratio}");

        let near_phase = arrival.phase_at(t0 + Duration::from_millis(405));
        assert!(near_phase > mid_phase && near_phase < 1.0, "near-landing phase {near_phase}");
        let near_ratio = arrival.scale(near_phase, false);
        assert!(
            near_ratio > 1.0 && near_ratio < mid_ratio,
            "near-landing ratio {near_ratio} must converge monotonically between 1.0 and {mid_ratio}"
        );

        let done_phase = arrival.phase_at(t0 + Duration::from_millis(420));
        assert_eq!(done_phase, 1.0);
        let done_ratio = arrival.scale(done_phase, false);
        assert_eq!(done_ratio, 1.0);

        for navigation_zoom in [0.6_f32, 1.0, 1.6] {
            let resting = (navigation_zoom, 48.0_f32, 24.0_f32);
            let settled_scale = header_scale(navigation_zoom, navigation_zoom);
            assert!((settled_scale - 1.0).abs() < 1e-6);
            let [settled_left, settled_width] = row(pane_w, navigation_zoom, navigation_zoom);
            let settled_band = title_band(navigation_zoom, settled_scale, pane_h, false);

            // Mid-arrival: logical header row width stays unchanged while scale tracks dolly ratio.
            let (mid_sheet_scale, mid_x, mid_y) = zoom(resting, center, mid_ratio);
            let mid_header_scale = header_scale(mid_sheet_scale, navigation_zoom);
            let mid_band = title_band(mid_sheet_scale, mid_header_scale, pane_h, false);
            let [mid_left, mid_width] = row(pane_w, mid_sheet_scale, navigation_zoom);
            assert!(
                (mid_header_scale - mid_ratio).abs() < 1e-5,
                "nav={navigation_zoom}: header_scale {mid_header_scale} != dolly ratio {mid_ratio}"
            );
            assert!(
                (mid_width - settled_width).abs() < 1e-5,
                "nav={navigation_zoom}: arrival header width {mid_width} != settled {settled_width}"
            );
            assert!(
                (mid_left - settled_left * mid_ratio).abs() < 1e-4,
                "nav={navigation_zoom}: arrival header left {mid_left} != {}",
                settled_left * mid_ratio
            );

            // Departing direction: receding sheet scales header proportionally and preserves logical width.
            let (depart_sheet_scale, _, _) = zoom(resting, center, depart_ratio);
            let depart_header_scale = header_scale(depart_sheet_scale, navigation_zoom);
            let [depart_left, depart_width] = row(pane_w, depart_sheet_scale, navigation_zoom);
            assert!(
                (depart_header_scale - depart_ratio).abs() < 1e-5,
                "nav={navigation_zoom}: departing header_scale {depart_header_scale} != {depart_ratio}"
            );
            assert!(
                (depart_width - settled_width).abs() < 1e-5,
                "nav={navigation_zoom}: departing header width {depart_width} != settled {settled_width}"
            );
            assert!(
                (depart_left - settled_left * depart_ratio).abs() < 1e-4,
                "nav={navigation_zoom}: departing header left {depart_left} != {}",
                settled_left * depart_ratio
            );

            // Near-landing (405 ms, one frame before 420 ms handoff): monotonic convergence within < 0.25 px.
            let (near_sheet_scale, near_x, near_y) = zoom(resting, center, near_ratio);
            let near_header_scale = header_scale(near_sheet_scale, navigation_zoom);
            let near_band = title_band(near_sheet_scale, near_header_scale, pane_h, false);
            assert!(
                mid_header_scale > near_header_scale && near_header_scale > settled_scale,
                "nav={navigation_zoom}: header_scale must converge monotonically ({mid_header_scale} -> {near_header_scale} -> {settled_scale})"
            );
            assert!(
                mid_band > near_band && near_band > settled_band,
                "nav={navigation_zoom}: title_band must converge monotonically ({mid_band} -> {near_band} -> {settled_band})"
            );
            assert!(
                (mid_x - resting.1).abs() > (near_x - resting.1).abs()
                    && (near_x - resting.1).abs() > 0.0
                    && (near_x - resting.1).abs() < 0.25,
                "nav={navigation_zoom}: sheet origin x did not converge within 0.25 px ({mid_x} -> {near_x} -> {})",
                resting.1
            );
            assert!(
                (mid_y - resting.2).abs() > (near_y - resting.2).abs()
                    && (near_y - resting.2).abs() > 0.0
                    && (near_y - resting.2).abs() < 0.25,
                "nav={navigation_zoom}: sheet origin y did not converge within 0.25 px ({mid_y} -> {near_y} -> {})",
                resting.2
            );
            assert!(
                (near_header_scale - settled_scale).abs() * 20.0 < 0.25,
                "nav={navigation_zoom}: pre-handoff title scale diff exceeded 0.25 px"
            );
            assert!(
                (near_band - settled_band).abs() < 0.25,
                "nav={navigation_zoom}: pre-handoff title band {near_band} vs settled {settled_band}"
            );

            // Settled handoff (420 ms): projection returns exactly to resting.
            let done_proj = zoom(resting, center, done_ratio);
            assert_eq!(done_proj, resting, "nav={navigation_zoom}: settled projection drifted");
            let done_header_scale = header_scale(done_proj.0, navigation_zoom);
            let done_band = title_band(done_proj.0, done_header_scale, pane_h, false);
            assert!((done_header_scale - settled_scale).abs() < 1e-6);
            assert!((done_band - settled_band).abs() < 1e-5);
            assert!((HEIGHT * done_header_scale - HEIGHT).abs() < 1e-5);
        }
    }

    /// Width sweep (`1600 -> 533 -> 800`) and narrow floating pane (`350 × 280`):
    /// pane header height and title drag slot remain constant and readable (`>=
    /// 30 pt`) across window widths.
    #[test]
    fn header_height_and_title_slot_stay_readable_across_window_widths() {
        use super::{HEIGHT, Header, header_scale, row, title_band};
        use graffitty_mods::MonospaceMeasure;

        assert!(HEIGHT >= 30.0);
        let mut host = test_mod_host();
        let source = include_str!("../mods/pane-header/main.js");
        let copy = host
            .load_source("pane-header", source, serde_json::json!({"part": "header"}))
            .expect("load bundled pane-header mod");

        for fit in [1.0_f32, 0.8, 0.55] {
            let h_scale = header_scale(fit, fit);
            assert!((h_scale - 1.0).abs() < 1e-6);
            assert_eq!(title_band(fit, h_scale, 900.0, false), HEIGHT);
        }

        let mut baseline_height = None;
        for width in [1600.0_f32, 533.0, 800.0, 350.0] {
            let [left, mod_width] = row(width, 1.0, 1.0);
            assert!(left >= 0.0 && mod_width > 0.0 && mod_width <= width);
            for hovered in [false, true] {
                let header = Header {
                    width: mod_width,
                    terminal: true,
                    compact: false,
                    focused: true,
                    hovered,
                    status_strip: false,
                    covered: false,
                };
                host.set_props(copy, pane_header_props(&header, false, false, false, ""));
                let frame = host
                    .frame(copy, (mod_width, HEIGHT), &mut MonospaceMeasure)
                    .expect("layout pane header");
                let title = frame
                    .hits
                    .iter()
                    .find(|hit| hit.key == "title")
                    .expect("title drag handle");
                let first = *baseline_height.get_or_insert(title.rect.h);
                assert_eq!(title.rect.h, first, "header height changed at width={width} hovered={hovered}");
                assert!(title.rect.h >= 30.0, "header height shrank below 30pt at width={width}");
                assert!(
                    title.rect.w > 0.0 && title.rect.w <= mod_width,
                    "title slot overflowed at width={width} hovered={hovered}: {:?}",
                    title.rect
                );
            }
        }
    }
}
