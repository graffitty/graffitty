use gpui::*;
use graffitty_protocol::{Cell, Frame};
use graffitty_terminal_core::screen::{Decorations, Underline};
use std::rc::Rc;

#[cfg(all(wgpu_renderer, retained_ink))]
pub(super) fn capturing_foreground() -> bool {
    FOREGROUND.get()
}

/// Projected terminal layers already travel with the flying glyphs.
pub(crate) const INK_GROUP: &str = "terminal-ink";

pub fn color(s: &str) -> Rgba {
    rgb(u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0))
}

/// A full tile carries its own backing through the title fade and texture filter.
/// Keep blinking cells on the sheet so their background survives the off phase.
pub(super) fn solid_cell(cell: &Cell) -> bool {
    cell.5 & 32 == 0 && match cell.2.as_str() {
        "░" | "▒" | "▓" => true,
        "█" => cell.5 & 4 == 0,
        _ => false,
    }
}

pub fn caret_color(frame: &Frame) -> Rgba {
    color(frame.cursor_color.as_deref().unwrap_or(&frame.foreground))
}

thread_local! {
    static FOREGROUND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// When the blink cycle last restarted: a key press shows the cursor at once.
    static BLINK_EPOCH: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    /// The pending blink redraw per window entity.
    static BLINK_WAKE: std::cell::RefCell<std::collections::HashMap<EntityId, std::time::Instant>> = Default::default();
}

/// Godot's terminal options for the cursor and text
/// (TerminalConfig.compiled_advanced, extension options.rs), plus this
/// frame's blink phases.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The focused cursor's forced shape as a DECSCUSR style (2 block, 4
    /// underline, 6 bar, 8 hollow); None follows the application.
    pub shape: Option<u8>,
    /// Cursor blink on or off; None follows the application (DECSCUSR).
    pub blink: Option<bool>,
    /// Beam and underline widths in terminal pixels; 0 uses the font's
    /// underline thickness.
    pub beam: f32,
    pub underline: f32,
    /// Text outline width in terminal pixels and its colour.
    pub outline: Option<(f32, Rgba)>,
    /// A blinking cursor shows in this phase.
    pub cursor_on: bool,
    /// SGR 5 text shows in this phase.
    pub text_on: bool,
    /// Dim an exited pane in linear light, as Godot's HDR terminal viewport
    /// does. Off by default; turn it on only for panes painted to the window
    /// outside Flat 3D (see `exited_dim`).
    pub linear_dim: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            shape: None,
            blink: None,
            beam: 0.,
            underline: 0.,
            outline: None,
            cursor_on: true,
            text_on: true,
            linear_dim: false,
        }
    }
}

/// The exited pane's 55% black cover. Godot paints it in its HDR terminal
/// viewport, so white keeps 45% of its light (179/255). A Normal quad keeps
/// 45% of the sRGB value instead (115/255). Alpha is `0.55 + 0.45·a` either way.
/// Flat 3D captures panes into transparent wall textures. There a LinearLight
/// quad marks the whole capture linear, and the wall pass would then decode
/// every translucent cell without unpremultiplying. So `linear` stays off.
fn exited_dim(linear: bool) -> Background {
    let dim = Rgba { r: 0., g: 0., b: 0., a: 0.55 };
    if linear { linear_light_fill(dim) } else { dim.into() }
}

/// Whether the exited cover paints over the projected terminal instead of
/// inside its offscreen ink capture (`effects::paint_terminal_viewport`).
/// That capture holds Normal premultiplied glyph edges: a LinearLight cover
/// would blend over them as linear values, and the ink projection would then
/// read its result as Normal sRGB. Painted after, the window pass keeps the
/// two pipelines apart. A Normal cover stays in the capture (Flat 3D).
#[cfg_attr(not(retained_ink), allow(dead_code))]
fn exited_cover_after_capture(exited: bool, linear_dim: bool) -> bool {
    exited && linear_dim
}

/// The exited pane's cover over `bounds` and its centred notice.
#[allow(clippy::too_many_arguments)]
fn paint_exited(
    bounds: Bounds<Pixels>,
    scale: f32,
    linear: bool,
    font_size: f32,
    cell_height: f32,
    fonts: &super::terminal_fonts::FontSet,
    window: &mut Window,
    cx: &mut App,
) {
    window.paint_quad(fill(bounds, exited_dim(linear)));
    let msg = "[process exited]";
    let font_px = px(font_size * scale);
    let run = TextRun {
        len: msg.len(),
        font: fonts.primary(),
        color: Rgba { r: 1., g: 1., b: 1., a: 1. }.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(msg.into(), font_px, &[run], None);
    let line_height = (line.ascent + line.descent).max(px(cell_height * scale));
    let origin = point(
        bounds.left() + (bounds.size.width - line.width) / 2.,
        bounds.top() + (bounds.size.height - line_height) / 2.,
    );
    let _ = line.paint(origin, line_height, gpui::TextAlign::Left, None, window, cx);
}

/// The cursor and text phases `elapsed` seconds into a blink cycle:
/// Godot's terminal turns text every 0.5 s and the cursor every `period`.
pub fn blink_phases(elapsed: f32, period: f32) -> (bool, bool, f32) {
    let cursor_on = elapsed % (period * 2.) < period;
    let text_on = elapsed % 1. < 0.5;
    let next_cursor = period - elapsed % period;
    let next_text = 0.5 - elapsed % 0.5;
    (cursor_on, text_on, next_cursor.min(next_text))
}

impl Look {
    pub fn new(config: Option<&graffitty_client_config::config::TerminalSection>) -> (Self, f32) {
        use graffitty_client_config::config::{CursorBlink, CursorShape};
        let shape = config.and_then(|t| t.cursor_shape).and_then(|shape| match shape {
            CursorShape::Block => Some(2),
            CursorShape::Underline => Some(4),
            CursorShape::Bar | CursorShape::Beam => Some(6),
            CursorShape::Hollow => Some(8),
            CursorShape::Auto => None,
        });
        let blink = match config.and_then(|t| t.cursor_blink) {
            Some(CursorBlink::On) => Some(true),
            Some(CursorBlink::Off) => Some(false),
            _ => None,
        };
        let width = config.filter(|t| t.text_outline == Some(true))
            .and_then(|t| t.text_outline_width).unwrap_or(0.).clamp(0., 32.).round() as f32;
        let outline_color = config.and_then(|t| t.text_outline_color.as_ref())
            .and_then(|c| Rgba::try_from(c.as_str()).ok()).unwrap_or(Rgba { r: 0., g: 0., b: 0., a: 0.75 });
        let period = config.and_then(|t| t.cursor_blink_interval_ms).unwrap_or(500).max(1) as f32 / 1000.;
        (Self {
            shape,
            blink,
            beam: config.and_then(|t| t.cursor_beam_thickness).unwrap_or(0.) as f32,
            underline: config.and_then(|t| t.cursor_underline_thickness).unwrap_or(0.) as f32,
            outline: (width > 0.).then_some((width, outline_color)),
            cursor_on: true,
            text_on: true,
            linear_dim: false,
        }, period)
    }

    /// Whether `frame`'s cursor blinks: the setting, or what the application asked for.
    pub fn cursor_blinks(&self, frame: &Frame) -> bool {
        self.blink.unwrap_or(frame.cursor_style % 2 == 1)
    }
}

/// Horizontal offset and width of the painted cursor quad relative to its cell's
/// left edge, in logical pixels, or `None` when a blinking cursor is hidden.
pub(crate) fn cursor_x_span(
    frame: &Frame,
    focused: bool,
    look: Look,
    underline_thickness: f32,
    scale: f32,
    cell_width: f32,
) -> Option<(f32, f32)> {
    if focused && !look.cursor_on && look.cursor_blinks(frame) {
        return None;
    }
    let style = look.shape.filter(|_| focused).unwrap_or(frame.cursor_style);
    let hollow = !focused || style >= 7;
    if !hollow && matches!(style, 5 | 6) {
        // Godot: a beam uses the configured thickness or the font's underline
        // thickness (at least 1 px), centred on the cell's left edge.
        let beam = (if look.beam > 0. { look.beam } else { underline_thickness.round() }).max(1.);
        let shift = -((beam + 1.) / 2.).floor() * scale;
        Some((shift, beam * scale))
    } else {
        Some((0., cell_width))
    }
}

/// A key press restarts the blink cycle with the cursor shown, as Godot's terminal does.
pub fn restart_blink() {
    BLINK_EPOCH.set(Some(std::time::Instant::now()));
}

/// Seconds into the current blink cycle.
pub fn blink_elapsed() -> f32 {
    let now = std::time::Instant::now();
    let epoch = BLINK_EPOCH.get().unwrap_or_else(|| {
        BLINK_EPOCH.set(Some(now));
        now
    });
    now.duration_since(epoch).as_secs_f32()
}

/// Redraws `cx`'s view when the blink phase next turns, once per pending turn.
pub fn wake_for_blink<V: 'static>(seconds: f32, cx: &mut Context<V>) {
    let id = cx.entity_id();
    let at = std::time::Instant::now() + std::time::Duration::from_secs_f32(seconds.max(0.005) + 0.002);
    let pending = BLINK_WAKE.with_borrow(|wake| wake.get(&id).copied());
    if pending.is_some_and(|pending| pending > std::time::Instant::now() && pending <= at) {
        return;
    }
    BLINK_WAKE.with_borrow_mut(|wake| wake.insert(id, at));
    cx.spawn(async move |view, cx| {
        cx.background_executor().timer(at.saturating_duration_since(std::time::Instant::now())).await;
        let _ = view.update(cx, |_, cx| cx.notify());
    }).detach();
}

/// The 8 directions an outline of `width` pixels is stamped in, ring by ring.
fn outline_offsets(width: f32) -> Vec<(f32, f32)> {
    let rings = width.ceil().max(1.) as usize;
    let mut offsets = Vec::with_capacity(rings * 8);
    for ring in 1..=rings {
        let r = width * ring as f32 / rings as f32;
        let d = r * std::f32::consts::FRAC_1_SQRT_2;
        offsets.extend([(r, 0.), (-r, 0.), (0., r), (0., -r), (d, d), (d, -d), (-d, d), (-d, -d)]);
    }
    offsets
}

/// Capture fresh foreground ink for the session switch. A cached layer would
/// skip the glyph measurements needed to split letters into moving pieces.
pub fn foreground<R>(paint: impl FnOnce() -> R) -> R {
    let previous = FOREGROUND.replace(true);
    let result = paint();
    FOREGROUND.set(previous);
    result
}

/// The Flat comparison's logical glyph grid (`GRAFFITTY_TEST_LOGICAL_GLYPH_GRID`),
/// read once: every pane asks on every frame.
fn logical_glyph_grid() -> bool {
    static GRID: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GRID.get_or_init(|| std::env::var_os("GRAFFITTY_TEST_LOGICAL_GLYPH_GRID").is_some())
}

/// Offline A/B only (`terminal_bench::DirectText`): a macOS terminal-bench
/// build paints terminals on shipped Android's direct path. False elsewhere.
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
pub(crate) fn bench_direct_text() -> bool {
    super::terminal_bench::direct_text() != super::terminal_bench::DirectText::Off
}
#[cfg(not(all(target_os = "macos", feature = "terminal-bench")))]
pub(crate) const fn bench_direct_text() -> bool {
    false
}

/// The direct A/B with Android's motion glyph density (`motion`, not `static`).
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
fn bench_motion_density() -> bool {
    super::terminal_bench::direct_text() == super::terminal_bench::DirectText::Motion
}
#[cfg(not(all(target_os = "macos", feature = "terminal-bench")))]
const fn bench_motion_density() -> bool {
    false
}

// The viewport already chose a half-step strike. Dividing by the zoom
// and multiplying back can land just above that step and make the next
// ceil pick a larger font for a single frame.
fn glyph_density(scale: f32, backing: f32) -> f32 {
    let steps = backing * scale * 2.;
    let nearest = steps.round();
    let steps = if (steps - nearest).abs() <= 2. * f32::EPSILON * steps {
        nearest
    } else {
        steps.ceil()
    };
    steps.max(2.) / (2. * scale)
}

// Round only the moving mask up to a two-device-pixel step. The line
// layout, cell advances and baseline keep the exact projected font size.
fn moving_density(font: f32, backing: f32) -> f32 {
    ((font * backing * 0.5).ceil().max(1.) * 2.) / font
}

/// The text run for one terminal run. `strike` colours its strikethrough;
/// None follows the text colour.
fn text_run(
    fonts: &super::terminal_fonts::FontSet,
    text: &str,
    flags: u8,
    wide: bool,
    color: Rgba,
    strike: Option<Hsla>,
    rule_thick: f32,
) -> TextRun {
    TextRun {
        len: text.len(),
        font: fonts.face(text, wide, flags & 1 != 0, flags & 2 != 0),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: (flags & 16 != 0).then(|| StrikethroughStyle {
            thickness: px(rule_thick),
            color: strike,
        }),
    }
}

/// A sprite glyph's rule in device pixels: the font's underline thickness,
/// whole and at least one pixel.
fn sprite_rule(underline_thickness: f32, backing: f32) -> f32 {
    (underline_thickness * backing).round().max(1.)
}

#[allow(clippy::too_many_arguments)]
pub fn surface_with_decorations(
    workspace: super::mod_panel::Workspace,
    grid_origin: Point<Pixels>,
    shift_rows: f32,
    frame: Rc<Frame>,
    fx: super::effects::Paint,
    graphics: Option<Rc<Vec<super::graphics::Layer>>>,
    graphics_plane: Option<graffitty_scene_core::glam::Mat3>,
    cell: [f32; 2],
    lens: Option<super::adaptive::InkLens>,
    pane_fill: Rgba,
    bell_tint: Option<Rgba>,
    cell_baseline: Option<f32>,
    underline_thickness: f32,
    fonts: Rc<super::terminal_fonts::FontSet>,
    scale: f32,
    focused: bool,
    look: Look,
    decorations: Option<Rc<Decorations>>,
) -> impl IntoElement {
    surface_rows(
        workspace, grid_origin, shift_rows, frame, fx, graphics, graphics_plane, cell, lens,
        pane_fill, bell_tint, cell_baseline, underline_thickness, fonts, scale, focused, look,
        decorations, 0..usize::MAX,
    )
}

/// `surface_with_decorations` drawing cell backgrounds, text and the cursor
/// only on `painted_rows`, for a clipped band of the grid. Graphics and
/// overlays draw as usual. The caller includes every row whose ink can
/// reach the band.
#[allow(clippy::too_many_arguments)]
pub fn surface_rows(
    workspace: super::mod_panel::Workspace,
    grid_origin: Point<Pixels>,
    shift_rows: f32,
    frame: Rc<Frame>,
    fx: super::effects::Paint,
    graphics: Option<Rc<Vec<super::graphics::Layer>>>,
    graphics_plane: Option<graffitty_scene_core::glam::Mat3>,
    cell: [f32; 2],
    lens: Option<super::adaptive::InkLens>,
    pane_fill: Rgba,
    bell_tint: Option<Rgba>,
    cell_baseline: Option<f32>,
    underline_thickness: f32,
    fonts: Rc<super::terminal_fonts::FontSet>,
    scale: f32,
    focused: bool,
    look: Look,
    decorations: Option<Rc<Decorations>>,
    painted_rows: std::ops::Range<usize>,
) -> impl IntoElement {
    #[cfg(not(retained_ink))]
    let _ = (workspace, pane_fill);
    let logical_grid = logical_glyph_grid();
    let moving_masks = (cfg!(all(target_os = "android", not(retained_ink))) || bench_motion_density())
        && workspace.navigating;
    canvas(
        // `grid_origin` is in window coordinates; a sliding page or swipe
        // (`remote_swipe::slid`) moves the whole workspace by this offset.
        |_, window, _| window.element_offset(),
        move |bounds, offset, window, cx| {
            // terminal-bench: this frame reached a terminal paint (Push/Pull evidence).
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            super::terminal_bench::note_terminal_paint(&frame);
            // Paint on the same projected cell grid used for pointer and IME coordinates.
            let bounds = Bounds::new(grid_origin + offset, bounds.size);
            let projected_scale = scale;
            let draw_grid = |rows: std::ops::Range<usize>, fx: &super::effects::Paint, bounds: Bounds<Pixels>, scale: f32, window: &mut Window, cx: &mut App| {
                #[cfg(debug_assertions)]
                if frame.cursor.as_slice() == [24, 7] && std::env::var_os("GRAFFITTY_TEST_TRAIL_MS").is_some() {
                    eprintln!("Trail cell {} {}", f32::from(bounds.left()) + 16. * cell[0] * scale, f32::from(bounds.top()) + 7. * cell[1] * scale);
                }
                let layers = graphics.as_deref().map(Vec::as_slice).unwrap_or_default();
                let graphics_plane = graphics_plane.map(|plane| super::graphics::raster_projection(
                    plane, scale / projected_scale, shift_rows * cell[1] * scale,
                ));
                super::graphics::paint(layers, true, bounds, scale, graphics_plane, window);
                let [cw, ch] = cell.map(|n| n * scale);
                let font_px = px(frame.font_size as f32 * scale);
                let motion_density = (moving_masks && font_px > px(0.) && !logical_grid)
                    .then(|| moving_density(font_px.into(), window.scale_factor()));
                // terminal-bench A/B evidence: only the direct branch reaches here then.
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                if bench_direct_text() {
                    super::terminal_bench::note_direct_paint(motion_density.is_some());
                }
                let primary_id = window.text_system().resolve_font(&fonts.primary());
                let (ascent, descent) = (
                    f32::from(window.text_system().ascent(primary_id, font_px)),
                    f32::from(window.text_system().descent(primary_id, font_px)).abs(),
                );
                let centered_baseline = (ch - ascent - descent) / 2. + ascent;
                let baseline_y = cell_baseline.map_or(centered_baseline, |b| b * scale);
                let rule_thick = if underline_thickness > 0. { underline_thickness } else { 1.0 } * scale;
                let raw_underline_y = baseline_y - f32::from(window.text_system().underline_position(primary_id, font_px));
                let underline_y = raw_underline_y.clamp(0., (ch - rule_thick).max(0.));
                let strike_y = (baseline_y - 0.5 * (0.53 * frame.font_size as f32 * scale + rule_thick))
                    .clamp(0., (ch - rule_thick).max(0.));
                // Box and block sprites share one rule per paint, not a font lookup per cell.
                let sprite_thick = sprite_rule(
                    f32::from(window.text_system().underline_thickness(primary_id, font_px)),
                    window.scale_factor(),
                );
                let retained = if lens.is_none() && !fx.deforms() {
                    super::terminal_runs::retained(&frame, &fonts, decorations.as_ref())
                } else { None };
                let paint_text = |text: SharedString, flags: u8, wide: bool, ink: Rgba, x: Pixels, y: Pixels, window: &mut Window, cx: &mut App, outline: bool| {
                    // Only a shape cache miss needs the run and its face.
                    let run = |color: Rgba, strike: Option<Hsla>| text_run(&fonts, &text, flags, wide, color, strike, rule_thick);
                    #[cfg(debug_assertions)]
                    if focused && text.starts_with("Flat 2D fixture")
                        && std::env::var_os("GRAFFITTY_TEST_STRIP_LABEL").is_some()
                    {
                        let dir = std::path::PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
                        let projected = grid_origin + (point(x, y) - bounds.origin) * (projected_scale / scale);
                        let trace = serde_json::json!({
                            "cell": [f32::from(projected.x), f32::from(projected.y)],
                            "baseline": cell_baseline.map(|b| f32::from(projected.y) + b * projected_scale),
                            "size": frame.font_size, "pitch": cell, "scale": projected_scale, "family": fonts.family.as_ref(),
                        });
                        std::fs::write(dir.join("gpui-first-cell.json"), trace.to_string()).unwrap();
                    }
                    // Godot's text outline: the glyphs in the outline colour
                    // around them, drawn first.
                    let halo = look.outline.filter(|_| outline).map(|(width, color)| {
                        let run = run(color, Some(color.into()));
                        (window.text_system().shape_line(text.clone(), font_px, &[run], Some(px(cw))), width)
                    });
                    let shape = || window.text_system().shape_line(text.clone(), font_px, &[run(ink, None)], Some(px(cw)));
                    let cached;
                    let fresh;
                    let line = if retained.is_some() && text.len() <= 256 {
                        cached = super::terminal_runs::shaped(window.window_handle().window_id(), &fonts, &text,
                            [font_px.into(), cw, rule_thick], ink, flags, wide, moving_masks, shape);
                        cached.as_ref()
                    } else {
                        fresh = shape();
                        &fresh
                    };
                    // ShapedLine adds its own centered baseline to the paint origin.
                    let centered = (px(ch) - line.ascent - line.descent) / 2. + line.ascent;
                    let top = cell_baseline.map_or(y, |b| y + px(b * scale) - centered);
                    let mut paint = |window: &mut Window| {
                        if let Some((halo, width)) = &halo {
                            for (dx, dy) in outline_offsets(*width) {
                                let _ = halo.paint(point(x + px(dx * scale), top + px(dy * scale)), px(ch), gpui::TextAlign::Left, None, window, cx);
                            }
                        }
                        line.paint(point(x, top), px(ch), gpui::TextAlign::Left, None, window, cx)
                    };
                    if let Some(density) = motion_density {
                        let _ = window.with_glyph_mask_density(density, paint);
                    } else if logical_grid || (cfg!(target_os = "macos") && !bench_direct_text()) {
                        // The terminal viewport allocates its glyph strike in half-step sheet densities.
                        let density = glyph_density(scale, if logical_grid { 1. } else { window.scale_factor() });
                        let _ = window.with_glyph_mask_density(density, paint);
                    } else {
                        let _ = paint(window);
                    }
                };
                let paint_sprite = |cp: u32, x: Pixels, y: Pixels, w_cells: u16, ink: Rgba, window: &mut Window, cx: &mut App| {
                    let sf = window.scale_factor();
                    let snap = |v: f32| (v * sf).round();
                    let (left, top) = (snap(f32::from(x)), snap(f32::from(y)));
                    let cell = sprite::Cell {
                        x: left,
                        y: top,
                        w: snap(f32::from(x) + w_cells as f32 * cw) - left,
                        h: snap(f32::from(y) + ch) - top,
                    };
                    let fg = sprite::Color { r: ink.r, g: ink.g, b: ink.b, a: ink.a };
                    sprite::draw(&mut SpriteCanvas { window, sf, cx }, cell, fg, sprite_thick, cp);
                };
                let paint_underline = |style: Underline, x: Pixels, y: Pixels, w_cells: u16, ul_color: Rgba, window: &mut Window, cx: &mut App| {
                    let sf = window.scale_factor();
                    let snap = |v: f32| (v * sf).round();
                    let thick = (rule_thick * sf).round().max(1.);
                    let color = sprite::Color { r: ul_color.r, g: ul_color.g, b: ul_color.b, a: ul_color.a };
                    let top = snap(f32::from(y));
                    let h = snap(f32::from(y) + ch) - top;
                    let ul_y = (underline_y * sf).round().clamp(0., (h - thick).max(0.));
                    if matches!(style, Underline::Curly | Underline::Dotted | Underline::Dashed) {
                        for k in 0..w_cells {
                            let x0 = f32::from(x) + k as f32 * cw;
                            let left = snap(x0);
                            let cell = sprite::Cell {
                                x: left,
                                y: top,
                                w: snap(x0 + cw) - left,
                                h,
                            };
                            sprite::underline(&mut SpriteCanvas { window, sf, cx }, cell, color, thick, ul_y, style);
                        }
                    } else {
                        let left = snap(f32::from(x));
                        let cell = sprite::Cell {
                            x: left,
                            y: top,
                            w: snap(f32::from(x) + w_cells as f32 * cw) - left,
                            h,
                        };
                        sprite::underline(&mut SpriteCanvas { window, sf, cx }, cell, color, thick, ul_y, style);
                    }
                };
                let cursor_pos = match frame.cursor.as_slice() {
                    [cx_col, cy_row] => Some((*cx_col, *cy_row)),
                    _ => None,
                };
                let cell_decoration = |r: u16, c: u16| {
                    decorations.as_deref().and_then(|d| d.get(&(r, c)).copied())
                };
                let rows = rows.start.max(painted_rows.start)..rows.end.min(painted_rows.end);
                for (row, cells) in frame.lines.iter().enumerate().take(rows.end).skip(rows.start) {
                    let prepared = retained.as_ref().map(|rows| &rows[row]);
                    let y = bounds.top() + px(row as f32 * ch);
                    if y >= bounds.bottom() {
                        break;
                    }
                    // Backgrounds before any text: a wide character's second
                    // cell carries its own background, which would otherwise
                    // cover the right half of the character (Korean on a
                    // highlighted row). Contiguous runs of one colour are one quad.
                    let mut run: Option<(Pixels, Pixels, u16, &String, [f32; 2])> = None;
                    let backgrounds = prepared.into_iter().flat_map(|r| r.backgrounds.iter().map(|&i| &cells[i]))
                        .chain(cells.iter().take(if prepared.is_none() { cells.len() } else { 0 })
                            .filter(|c| c.4 != frame.background));
                    let foreground = FOREGROUND.get();
                    for Cell(col, width, _, _, bg, _) in backgrounds.filter(|c| !foreground || solid_cell(c)) {
                        let shift = fx.displacement([(*col as f32 + 0.5) * cell[0], (row as f32 + 0.5) * cell[1]], scale);
                        let joins = run.as_ref().is_some_and(|(_, _, end, shade, first)| {
                            *col <= *end && *shade == bg
                                && (!fx.deforms() || (first[0] - shift[0]).abs().max((first[1] - shift[1]).abs()) * scale <= 0.25)
                        });
                        if joins {
                            let open = run.as_mut().unwrap();
                            let end = (*col + *width).max(open.2);
                            open.1 += px((end - open.2) as f32 * cw);
                            open.2 = end;
                            continue;
                        }
                        if let Some((x, w, _, shade, first)) = run.take() {
                            window.paint_quad(fill(Bounds::new(point(x, y + px(scale * first[1])), size(w, px(ch))), color(shade)));
                        }
                        let x = bounds.left() + px(*col as f32 * cw + scale * shift[0]);
                        if x < bounds.right() {
                            run = Some((x, px(*width as f32 * cw), *col + *width, bg, shift));
                        }
                    }
                    if let Some((x, w, _, shade, first)) = run.take() {
                        window.paint_quad(fill(Bounds::new(point(x, y + px(scale * first[1])), size(w, px(ch))), color(shade)));
                    }
                    let row_u16 = row as u16;
                    let cursor = cursor_pos.filter(|&(_, r)| r == row_u16).map(|(c, _)| c);
                    let mut runs = prepared.map(|r| r.runs.iter());
                    let mut i = 0;
                    while i < cells.len() {
                        let Cell(col, width, glyph, fg, bg, flags) = &cells[i];
                        let cached = runs.as_mut().and_then(Iterator::next);
                        // Kitty Unicode placeholders carry image coordinates, never font glyphs.
                        if glyph.starts_with(graffitty_terminal_core::image_render::PLACEHOLDER) {
                            i += 1;
                            continue;
                        }
                        let shift = fx.displacement(
                            [(*col as f32 + 0.5) * cell[0], (row as f32 + 0.5) * cell[1]],
                            scale,
                        );
                        let x = bounds.left() + px(*col as f32 * cw + scale * shift[0]);
                        let y = y + px(scale * shift[1]);
                        #[cfg(debug_assertions)]
                        if row == 7 && *col == 15 && glyph == "x"
                            && (std::env::var_os("GRAFFITTY_TEST_SAME_FRAME").is_some()
                                || std::env::var_os("GRAFFITTY_TEST_RIPPLE_1100").is_some())
                        {
                            window.request_animation_frame();
                            eprintln!("Same-frame cell {} {} {} {} {}", f32::from(x), f32::from(y),
                                window.scale_factor(), scale, cell_baseline.unwrap_or_default());
                        }
                        if x >= bounds.right() {
                            break;
                        }
                        let dec = cell_decoration(row_u16, *col);
                        let (text, count) = if let Some(run) = cached {
                            i = run.next;
                            (run.text.clone(), run.width)
                        } else {
                            let run = super::terminal_runs::run(cells, &mut i, row_u16, cursor, &fonts,
                                decorations.as_deref(), lens.is_none(), |c| {
                                    if !fx.deforms() { return true; }
                                    let next = fx.displacement(
                                        [(c as f32 + 0.5) * cell[0], (row as f32 + 0.5) * cell[1]], scale,
                                    );
                                    (shift[0] - next[0]).abs().max((shift[1] - next[1]).abs()) * scale <= 0.25
                                });
                            (run.text, run.width)
                        };
                        let blink_off = flags & 32 != 0 && !look.text_on;
                        let has_decoration = flags & (8 | 16 | 64) != 0
                            || dec.is_some_and(|d| d.overline);
                        // SGR 5 text hides in the off half of its blink; empty cells still paint decorations (e.g. hovered link spaces).
                        if (text.is_empty() && !has_decoration) || blink_off {
                            continue;
                        }
                        let mut ink = color(fg);
                        if let Some(lens) = lens {
                            let pos = grid_origin + (point(x + px(cw * 0.5), y + px(ch * 0.5)) - bounds.origin) * (projected_scale / scale);
                            ink = lens.color(ink, pos.x.into(), pos.y.into());
                        }
                        if flags & 4 != 0 {
                            ink.a = 0.55;
                        }
                        // Box drawing, blocks, braille and powerline glyphs are
                        // geometry, as in Godot: font glyphs leave seams between cells.
                        let drew_text = if text.is_empty() {
                            false
                        } else {
                            let mut chars = text.chars();
                            if let (Some(c), None) = (chars.next(), chars.next())
                                && sprite::covers(c as u32)
                            {
                                // Explicit cell colours blend inside the live terminal texture.
                                // Resolve them together before flight separates ink and backing.
                                // Default backgrounds stay translucent over the scene.
                                let (cp, fill) = match sprite::shade_coverage(c as u32) {
                                    Some(coverage) if bg != &frame.background => {
                                        let shade = Rgba { a: ink.a * coverage, ..ink };
                                        ('█' as u32, color(bg).blend(shade))
                                    }
                                    _ => (c as u32, ink),
                                };
                                paint_sprite(cp, x, y, count, fill, window, cx);
                                false
                            } else {
                                paint_text(text, *flags, *width == 2, ink, x, y, window, cx, true);
                                true
                            }
                        };
                        if flags & 8 != 0 {
                            let (ul_style, ul_color) = match dec.filter(|d| d.underline != Underline::None) {
                                Some(d) => (
                                    d.underline,
                                    d.underline_color.map_or(ink, |[r, g, b]| Rgba {
                                        r: r as f32 / 255.,
                                        g: g as f32 / 255.,
                                        b: b as f32 / 255.,
                                        a: 1.,
                                    }),
                                ),
                                None => (Underline::Single, ink),
                            };
                            paint_underline(ul_style, x, y, count, ul_color, window, cx);
                        }
                        if !drew_text && flags & 16 != 0 {
                            window.paint_quad(fill(
                                Bounds::new(point(x, y + px(strike_y)), size(px(count as f32 * cw), px(rule_thick))),
                                ink,
                            ));
                        }
                        if flags & 64 != 0 || dec.is_some_and(|d| d.overline) {
                            window.paint_quad(fill(
                                Bounds::new(point(x, y), size(px(count as f32 * cw), px(rule_thick))),
                                ink,
                            ));
                        }
                    }
                }
                super::graphics::paint(layers, false, bounds, scale, graphics_plane, window);
                fx.draw(bounds, scale, window, cx);
                // A blinking focused cursor hides in its off phase; other panes keep theirs.
                let cursor_hidden = focused && !look.cursor_on && look.cursor_blinks(&frame);
                if let [x, y] = frame.cursor.as_slice() && !cursor_hidden && rows.contains(&usize::from(*y)) {
                    let cell_under_caret = frame.lines.get(*y as usize)
                        .and_then(|row| row.iter().find(|c| c.0 == *x));
                    let cell_width = cw * cell_under_caret.map_or(1., |c| f32::from(c.1));
                    // The focused cursor takes the configured shape; others stay hollow.
                    let style = look.shape.filter(|_| focused).unwrap_or(frame.cursor_style);
                    let hollow = !focused || style >= 7;
                    let (beam_shift, width) = cursor_x_span(&frame, focused, look, underline_thickness, scale, cell_width)
                        .unwrap_or((0., cell_width));
                    // Godot: an underline is the font's underline thickness unless set, at least 1 px.
                    let height = if !hollow && matches!(style, 3 | 4) {
                        ((if look.underline > 0. { look.underline } else { underline_thickness.round() }).max(1.) * scale).min(ch)
                    } else {
                        ch
                    };
                    // One baseline rule for text underlines and the underline cursor,
                    // clamped so the bar stays inside the cell.
                    let cursor_y = if !hollow && matches!(style, 3 | 4) {
                        raw_underline_y.clamp(0., (ch - height).max(0.))
                    } else {
                        0.
                    };
                    let shift = fx.displacement(
                        [(*x as f32 + 0.5) * cell[0], (*y as f32 + 0.5) * cell[1]],
                        scale,
                    );
                    let origin = bounds.origin
                        + point(
                            px(*x as f32 * cw + shift[0] * scale + beam_shift),
                            px(*y as f32 * ch + cursor_y + shift[1] * scale),
                        );
                    let rect = Bounds::new(origin, size(px(width), px(height)));
                    let ink = caret_color(&frame);
                    if !hollow {
                        window.paint_quad(fill(rect, ink));
                        if style <= 2
                            && let Some(cell) = cell_under_caret
                            && !cell.2.is_empty()
                            && !cell.2.starts_with(graffitty_terminal_core::image_render::PLACEHOLDER)
                        {
                            let fg_under = color(&frame.background);
                            let mut chars = cell.2.chars();
                            if let (Some(c), None) = (chars.next(), chars.next())
                                && sprite::covers(c as u32)
                            {
                                paint_sprite(c as u32, origin.x, origin.y, cell.1, fg_under, window, cx);
                            } else {
                                paint_text(cell.2.clone().into(), cell.5, cell.1 == 2, fg_under, origin.x, origin.y, window, cx, false);
                            }
                        }
                    } else {
                        let stroke = (underline_thickness.round().max(1.) * scale)
                            .min(width / 2.).min(height / 2.);
                        for (x, y, w, h) in [
                            (0., 0., width, stroke),
                            (0., height - stroke, width, stroke),
                            (0., stroke, stroke, height - 2. * stroke),
                            (width - stroke, stroke, stroke, height - 2. * stroke),
                        ] {
                            if h > 0. {
                                let at = origin + point(px(x), px(y));
                                window.paint_quad(fill(Bounds::new(at, size(px(w), px(h))), ink));
                            }
                        }
                    }
                }
                if let Some(tint) = bell_tint {
                    window.paint_quad(fill(bounds, tint));
                }
            };
            // Cleared where the cover paints after the ink capture instead.
            let exited_in_draw = std::cell::Cell::new(frame.exited);
            let draw = |rows: std::ops::Range<usize>, fx: &super::effects::Paint, bounds: Bounds<Pixels>, scale: f32, window: &mut Window| {
                if shift_rows == 0. {
                    draw_grid(rows, fx, bounds, scale, window, cx);
                } else {
                    let mut grid = bounds;
                    grid.origin.y += px(shift_rows * cell[1] * scale);
                    grid.size.height += (bounds.bottom() - grid.bottom()).max(px(0.));
                    window.with_content_mask(Some(ContentMask { bounds }), |window| draw_grid(rows.clone(), fx, grid, scale, window, cx));
                }
                if exited_in_draw.get() {
                    paint_exited(bounds, scale, look.linear_dim, frame.font_size as f32, cell[1], &fonts, window, cx);
                }
            };
            #[cfg(retained_ink)]
            if bench_direct_text() {
                // terminal-bench A/B: the `not(retained_ink)` branch below
                // (`Paint::paint_surface` only calls `draw`; it is absent on native Metal).
                let mut draw = draw;
                draw(0..usize::MAX, &fx, bounds, scale, window);
            } else if FOREGROUND.get() && cfg!(target_os = "android") {
                let mut draw = draw;
                draw(0..usize::MAX, &fx, bounds, scale, window);
            } else {
                // Android retains only while the camera moves (`terminal_cache::NAVIGATION_ONLY`).
                let plain = !fx.active && !fx.deforms()
                    && shift_rows == 0. && lens.is_none() && bell_tint.is_none()
                    && graphics.as_ref().is_none_or(|g| g.is_empty()) && !frame.exited;
                let retained = (plain && !FOREGROUND.get() && (workspace.navigating
                    || (!super::terminal_cache::NAVIGATION_ONLY && super::terminal_runs::retain_ink(&frame))))
                    .then(|| super::terminal_cache::Ink {
                        frame: Rc::downgrade(&frame), fonts: Rc::downgrade(&fonts),
                        decorations: decorations.as_ref().map(Rc::downgrade),
                        metrics: (cell, cell_baseline, underline_thickness), look, focused,
                    });
                #[cfg(feature = "terminal-bench")]
                let retained = retained.filter(|_| !super::terminal_bench::TRANSIENT.get());
                // An inactive iOS window holds no ink (released by its activation observer).
                #[cfg(target_os = "ios")]
                let retained = retained.filter(|_| window.is_window_active());
                #[cfg(target_os = "android")]
                let painted = retained.is_some();
                // Native Metal replays its own capture with the sheet; only
                // the wgpu ink projection decodes the capture as Normal.
                let cover_after = cfg!(not(native_metal)) && exited_cover_after_capture(frame.exited, look.linear_dim);
                exited_in_draw.set(frame.exited && !cover_after);
                super::effects::paint_terminal_viewport(
                    workspace, retained, bounds, color(&frame.background), pane_fill,
                    plain.then_some(([frame.columns, frame.rows], cell)),
                    fx, scale, window, draw,
                );
                if cover_after {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        paint_exited(bounds, scale, look.linear_dim, frame.font_size as f32, cell[1], &fonts, window, cx);
                    });
                }
                #[cfg(target_os = "android")]
                if painted {
                    super::terminal_cache::arm_release(cx);
                }
            }
            #[cfg(not(retained_ink))]
            {
                let mut draw = draw;
                fx.paint_surface(bounds, scale, window, |fx, window| draw(0..usize::MAX, &fx, bounds, scale, window));
            }
        },
    )
    .size_full()
}

/// Paint Godot's Quick Select overlay onto `frame`: green bold matches on
/// black across `start..end` (including blank cells omitted from snapshots),
/// and yellow labels on black across `start..(start + label.len())` even when
/// the label extends past `end` or covers spaces or wide cells.
pub(crate) fn paint_quick_select(frame: &mut Frame, labels: &[(u16, u16, u16, String)]) {
    if labels.is_empty() || frame.columns == 0 {
        return;
    }
    let cols = frame.columns;
    for (row, start, end, _) in labels {
        let Some(line) = frame.lines.get_mut(usize::from(*row)) else {
            continue;
        };
        let start = (*start).min(cols);
        let end = (*end).min(cols);
        if start >= end {
            continue;
        }
        let mut missing = Vec::new();
        let mut next = start;
        for cell in line.iter_mut() {
            if cell.0 >= end {
                break;
            }
            if cell.0 >= start {
                for col in next..cell.0 {
                    missing.push(Cell(col, 1, String::new(), "#50dc78".into(), "#000000".into(), 1));
                }
                cell.3 = "#50dc78".into();
                cell.4 = "#000000".into();
                cell.5 = (cell.5 | 1) & !4;
            }
            next = next.max(cell.0.saturating_add(cell.1.max(1)));
        }
        for col in next..end {
            missing.push(Cell(col, 1, String::new(), "#50dc78".into(), "#000000".into(), 1));
        }
        if !missing.is_empty() {
            line.extend(missing);
            line.sort_unstable_by_key(|cell| cell.0);
        }
    }
    for (row, start, _, label) in labels {
        let Some(line) = frame.lines.get_mut(usize::from(*row)) else {
            continue;
        };
        let start = *start;
        if start >= cols || label.is_empty() {
            continue;
        }
        let label_chars: Vec<char> = label.chars().take(usize::from(cols - start)).collect();
        let label_end = start + label_chars.len() as u16;
        let mut tail = None;
        line.retain_mut(|cell| {
            if cell.0 >= start && cell.0 < label_end {
                let cell_end = cell.0.saturating_add(cell.1.max(1));
                if cell_end > label_end {
                    tail = Some(Cell(
                        label_end,
                        cell_end - label_end,
                        String::new(),
                        cell.3.clone(),
                        cell.4.clone(),
                        cell.5,
                    ));
                }
                false
            } else {
                if cell.0 < start && cell.0.saturating_add(cell.1) > start {
                    cell.1 = start - cell.0;
                }
                true
            }
        });
        if let Some(cell) = tail {
            line.push(cell);
        }
        for (offset, ch) in label_chars.into_iter().enumerate() {
            line.push(Cell(
                start + offset as u16,
                1,
                ch.to_string(),
                "#ffcc33".into(),
                "#000000".into(),
                0,
            ));
        }
        line.sort_unstable_by_key(|cell| cell.0);
    }
}

/// Apply the terminal options for copy mode and Quick Select to `mirror`:
/// `iskeyword`, `quick_select_patterns`, `quick_select_defaults` and
/// `quick_select_alphabet` (Godot's terminal_config compiled_advanced).
/// Invalid or omitted options restore the defaults, as the config check reports them.
pub fn apply_tools(
    mirror: &mut graffitty_client_core::mirror::Mirror,
    config: Option<&graffitty_client_config::config::TerminalSection>,
) {
    match config.and_then(|t| t.iskeyword.as_deref()) {
        Some(rules) => mirror.tools.set_iskeyword(&rules.join(",")),
        None => mirror.tools.reset_iskeyword(),
    }
    let mut quick = graffitty_client_core::tools::QuickPreferences::default();
    if let Some(t) = config {
        if let Some(patterns) = &t.quick_select_patterns {
            quick.patterns = patterns.clone();
        }
        if let Some(defaults) = t.quick_select_defaults {
            quick.defaults = defaults;
        }
        if let Some(alphabet) = &t.quick_select_alphabet {
            quick.alphabet = alphabet.clone();
        }
    }
    mirror.tools.quick_preferences = if quick.validate().is_ok() {
        quick
    } else {
        Default::default()
    };
}

/// `mirror` with the terminal options for copy mode and Quick Select applied.
pub fn with_tools(
    mut mirror: graffitty_client_core::mirror::Mirror,
    config: Option<&graffitty_client_config::config::TerminalSection>,
) -> graffitty_client_core::mirror::Mirror {
    apply_tools(&mut mirror, config);
    mirror
}

/// Resolve the same defaults used by the Flat world. Applications retain their OSC overrides.
pub fn apply_theme(
    mirror: &mut graffitty_client_core::mirror::Mirror,
    config: &Option<graffitty_client_config::config::TerminalSection>,
) -> anyhow::Result<graffitty_protocol::terminal_theme::Theme> {
    use graffitty_terminal_core::theme;
    let mut theme = theme::defaults(&mirror.vt).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let config = serde_json::to_value(config)?;
    let parse = |v: &serde_json::Value| {
        v.as_str()
            .and_then(|s| Rgba::try_from(s).ok())
            .map(|c| [c.r, c.g, c.b].map(|n| (n * 255.).round() as u8))
    };
    theme.foreground = parse(&config["foreground"]).unwrap_or([255; 3]);
    theme.cursor = parse(&config["cursor_color"]).unwrap_or(theme.foreground);
    theme.background = parse(&config["background"]["color"]).unwrap_or([40, 44, 52]);
    theme.scheme = theme::scheme(theme.background);
    for (i, default) in [
        0x1d1f21u32,
        0xcc6666,
        0xb5bd68,
        0xf0c674,
        0x81a2be,
        0xb294bb,
        0x8abeb7,
        0xc5c8c6,
        0x666666,
        0xd54e53,
        0xb9ca4a,
        0xe7c547,
        0x7aa6da,
        0xc397d8,
        0x70c0b1,
        0xeaeaea,
    ]
    .into_iter()
    .enumerate()
    {
        let [_, r, g, b] = default.to_be_bytes();
        theme.palette[i] = parse(&config["palette"][i]).unwrap_or([r, g, b]);
    }
    for (key, value) in config["palette_overrides"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if let (Ok(index), Some(color)) = (key.parse::<u8>(), parse(value)) {
            theme.palette[index as usize] = color;
        }
    }
    theme::apply(&mut mirror.vt, &theme).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    Ok(theme)
}

use graffitty_terminal_core::sprite;

/// Paints the shared sprite glyphs, given in device pixels.
struct SpriteCanvas<'a> {
    window: &'a mut Window,
    sf: f32,
    cx: &'a mut App,
}

impl SpriteCanvas<'_> {
    fn point(&self, (x, y): (f32, f32)) -> Point<Pixels> {
        point(px(x / self.sf), px(y / self.sf))
    }

    /// Rasterize small glyphs at device resolution and reuse their images.
    fn shape(&mut self, points: &[(f32, f32)], stroke: Option<f32>, c: sprite::Color) {
        let Some(&first) = points.first() else { return };
        let pad = stroke.map_or(1., |w| w / 2. + 1.);
        let (mut min, mut max) = (first, first);
        for &(x, y) in points {
            min = (min.0.min(x), min.1.min(y));
            max = (max.0.max(x), max.1.max(y));
        }
        // Whole device pixels, so a glyph repeated along a row keeps one atlas entry.
        let origin = ((min.0 - pad).floor(), (min.1 - pad).floor());
        let extent = ((max.0 + pad).ceil() - origin.0, (max.1 + pad).ceil() - origin.1);
        use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
        use std::{num::NonZeroUsize, sync::Arc};
        type Key = ([u32; 2], Vec<[i32; 2]>, Option<u32>, [u8; 4]);
        thread_local! {
            static GLYPHS: std::cell::RefCell<lru::LruCache<Key, Arc<RenderImage>>> =
                std::cell::RefCell::new(lru::LruCache::new(NonZeroUsize::new(256).unwrap()));
        }
        let dims = [extent.0 as u32, extent.1 as u32];
        if dims.contains(&0) || dims.iter().any(|&n| n > 4096) { return; }
        let local = points.iter().map(|&(x, y)| [((x - origin.0) * 100.).round() as i32, ((y - origin.1) * 100.).round() as i32]).collect();
        let rgba = [c.r, c.g, c.b, c.a].map(|v| (v * 255.).round() as u8);
        let key = (dims, local, stroke.map(f32::to_bits), rgba);
        let image = GLYPHS.with_borrow_mut(|cache| {
            if let Some(image) = cache.get(&key) { return Some(image.clone()); }
            let mut builder = PathBuilder::new();
            for (i, &[x, y]) in key.1.iter().enumerate() {
                let (x, y) = (x as f32 / 100., y as f32 / 100.);
                if i == 0 { builder.move_to(x, y); } else { builder.line_to(x, y); }
            }
            if stroke.is_none() { builder.close(); }
            let path = builder.finish()?;
            let mut bitmap = Pixmap::new(dims[0], dims[1])?;
            let mut paint = Paint::default();
            paint.set_color_rgba8(255, 255, 255, rgba[3]);
            if let Some(width) = stroke {
                bitmap.stroke_path(&path, &paint, &Stroke { width, ..Default::default() }, Transform::identity(), None);
            } else {
                bitmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
            let [r, g, b, _] = rgba;
            let mut raster = image::RgbaImage::new(dims[0], dims[1]);
            for (out, source) in raster.pixels_mut().zip(bitmap.pixels()) { out.0 = [b, g, r, source.alpha()]; }
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(raster)]));
            if let Some((_, old)) = cache.push(key, image.clone()) {
                self.cx.defer(move |cx| cx.drop_image(old, None));
            }
            Some(image)
        });
        if let Some(image) = image {
            let bounds = Bounds::new(self.point(origin), size(px(extent.0 / self.sf), px(extent.1 / self.sf)));
            let _ = self.window.paint_image(bounds, bounds, Default::default(), image, 0, false);
        }
    }
}

impl sprite::Canvas for SpriteCanvas<'_> {
    fn rect(&mut self, [x, y, w, h]: [f32; 4], c: sprite::Color) {
        let bounds = Bounds::new(self.point((x, y)), size(px(w / self.sf), px(h / self.sf)));
        self.window.paint_quad(fill(bounds, Rgba { r: c.r, g: c.g, b: c.b, a: c.a }));
    }
    fn polygon(&mut self, points: &[(f32, f32)], c: sprite::Color) {
        self.shape(points, None, c);
    }
    fn stroke(&mut self, points: &[(f32, f32)], c: sprite::Color, width: f32) {
        self.shape(points, Some(width), c);
    }
}

#[cfg(test)]
mod look_tests {
    use super::{blink_phases, outline_offsets, Look};

    #[test]
    fn only_full_tiles_take_their_cell_background_into_flight() {
        let tile = |text: &str, flags| super::solid_cell(&super::Cell(
            0, 1, text.into(), "#be5f28".into(), "#263c5b".into(), flags,
        ));
        for text in ["░", "▒", "▓", "█"] {
            assert!(tile(text, 0));
            assert!(!tile(text, 32));
        }
        assert!(!tile("█", 4));
        assert!(!tile("▀", 0));
        assert!(!tile(" ", 0));
    }

    #[test]
    fn the_logical_glyph_grid_is_read_once_from_the_environment() {
        let first = super::logical_glyph_grid();
        assert_eq!(first, std::env::var_os("GRAFFITTY_TEST_LOGICAL_GLYPH_GRID").is_some());
        assert_eq!(super::logical_glyph_grid(), first);
    }

    #[test]
    fn zoom_round_trip_keeps_the_viewport_glyph_strike() {
        for backing in [1., 1.5, 2., 2.625, 3.] {
            for step in 1000..=40000 {
                let zoom = step as f32 / 10000.;
                let native = ((backing * zoom * 2.).ceil() * 0.5).max(1.);
                let local = native / zoom * zoom / backing;
                let strike = super::glyph_density(local, backing) * local;
                assert!((strike - native).abs() < 1e-5, "{backing}x at {zoom}");
            }
        }
        // Genuine zoom changes still cross to the next strike.
        let zoom = 1.0001;
        assert!((super::glyph_density(zoom, 2.) * zoom - 2.5).abs() < 1e-5);
    }

    #[test]
    fn the_cursor_blinks_at_its_interval_and_text_every_half_second() {
        assert_eq!(blink_phases(0.1, 0.5), (true, true, 0.4));
        let (cursor, text, _) = blink_phases(0.6, 0.5);
        assert!(!cursor && !text);
        let (cursor, text, next) = blink_phases(0.3, 0.2);
        assert!(!cursor && text);
        assert!((next - 0.1).abs() < 1e-5);
    }

    #[test]
    fn options_reach_copy_mode_and_quick_select() {
        let section = |value| -> graffitty_client_config::config::TerminalSection {
            serde_json::from_value(value).unwrap()
        };
        let yank_word = |mirror: &mut graffitty_client_core::mirror::Mirror| -> Option<String> {
            let mut copied = None;
            for key in ["g", "g", "y", "i", "w"] {
                let (_, effect) = mirror
                    .tools
                    .key(&mut mirror.vt, &serde_json::json!({"action": "key", "key": key}))
                    .unwrap();
                if effect.copy.is_some() {
                    copied = effect.copy;
                }
            }
            copied
        };
        let config = section(serde_json::json!({
            "iskeyword": ["@", "48-57", "_", "192-255", "-"],
            "quick_select_patterns": ["ISSUE-\\d+"],
            "quick_select_defaults": false,
            "quick_select_alphabet": "xy",
        }));
        let mut mirror = super::with_tools(
            graffitty_client_core::mirror::Mirror::new(20, 4, (10, 20), Default::default()).unwrap(),
            Some(&config),
        );
        mirror.vt.vt_write(b"foo-bar\r\n");
        let quick = &mirror.tools.quick_preferences;
        assert_eq!(
            (quick.patterns.as_slice(), quick.defaults, quick.alphabet.as_str()),
            (&["ISSUE-\\d+".to_owned()][..], false, "xy"),
        );
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        assert_eq!(yank_word(&mut mirror).as_deref(), Some("foo-bar"));

        // Live updates reach an already open copy mode and refresh Quick Select preferences.
        let exclude = section(serde_json::json!({
            "iskeyword": ["@", "48-57", "_", "192-255", "-", "^-"],
            "quick_select_alphabet": "ab",
        }));
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        super::apply_tools(&mut mirror, Some(&exclude));
        assert_eq!(yank_word(&mut mirror).as_deref(), Some("foo"));
        let quick = &mirror.tools.quick_preferences;
        assert_eq!(
            (quick.patterns.as_slice(), quick.defaults, quick.alphabet.as_str()),
            (&[] as &[String], true, "ab"),
        );

        // Removing the terminal section restores default keyword and Quick Select rules.
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        super::apply_tools(&mut mirror, Some(&config));
        super::apply_tools(&mut mirror, None);
        assert_eq!(yank_word(&mut mirror).as_deref(), Some("foo"));
        assert_eq!(mirror.tools.quick_preferences, Default::default());

        // Invalid options restore defaults on an already customized mirror.
        super::apply_tools(&mut mirror, Some(&config));
        let bad = section(serde_json::json!({
            "iskeyword": ["256"],
            "quick_select_alphabet": "aa",
        }));
        super::apply_tools(&mut mirror, Some(&bad));
        assert_eq!(mirror.tools.quick_preferences, Default::default());
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        assert_eq!(yank_word(&mut mirror).as_deref(), Some("foo"));
    }

    #[test]
    fn settings_choose_shape_blink_and_outline() {
        let config: graffitty_client_config::config::TerminalSection = serde_json::from_value(serde_json::json!({
            "cursor_shape": "beam", "cursor_blink": "off", "cursor_blink_interval_ms": 250,
            "text_outline": true, "text_outline_width": 2.4,
        })).unwrap();
        let (look, period) = Look::new(Some(&config));
        assert_eq!((look.shape, look.blink, period), (Some(6), Some(false), 0.25));
        assert_eq!(look.outline.map(|o| o.0), Some(2.));
        let (plain, _) = Look::new(None);
        assert_eq!((plain.shape, plain.blink, plain.outline), (None, None, None));
        assert_eq!(outline_offsets(2.).len(), 16);
    }

    #[test]
    fn replacing_the_remote_mirror_immediately_paints_the_focused_beam() {
        use graffitty_client_core::mirror::Mirror;
        let new_mirror = || Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        let mut mirror = new_mirror();
        for style in [6, 2, 5, 1, 4, 3] {
            mirror.vt.vt_write(format!("\x1b[{style} q").as_bytes());
            let (frame, _) = mirror.frame(14).unwrap();
            assert_eq!(frame.cursor_style, style);
        }
        mirror = new_mirror();
        mirror.vt.vt_write(b"\x1b[6 q");
        let (frame, _) = mirror.frame(14).unwrap();
        assert_eq!(super::cursor_x_span(&frame, true, Look::default(), 1., 1., 10.), Some((-1., 1.)));
        assert_eq!(super::cursor_x_span(&frame, false, Look::default(), 1., 1., 10.), Some((0., 10.)));
    }

    #[test]
    fn the_beam_follows_focus_between_two_live_terminal_frames() {
        use graffitty_client_core::mirror::Mirror;
        let frames = ["first", "second"].map(|text| {
            let mut terminal = Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
            terminal.vt.vt_write(text.as_bytes());
            terminal.vt.vt_write(b"\x1b[6 q");
            terminal.frame(14).unwrap().0
        });
        let look = Look::default();
        for selected in [0, 1, 0] {
            for (index, frame) in frames.iter().enumerate() {
                assert_eq!(frame.cursor_style, 6);
                assert!(!look.cursor_blinks(frame));
                let (start, width) = super::cursor_x_span(frame, index == selected, look, 1., 1., 10.).unwrap();
                if index == selected {
                    assert!(start < 0. && width > 0. && width < 5.);
                } else {
                    assert_eq!((start, width), (0., 10.));
                }
            }
        }
    }

    #[test]
    fn beam_cursor_span_shifts_left_only_when_focused_and_visible() {
        let mut frame = super::Frame {
            columns: 80,
            rows: 24,
            foreground: "#ffffff".into(),
            background: "#000000".into(),
            title: String::new(),
            exited: false,
            font_size: 14,
            cursor: vec![2, 0],
            cursor_color: None,
            cursor_style: 6,
            input_modes: Vec::new(),
            kitty_keys: 0,
            lines: Vec::new(),
        };
        let mut look = Look::default();
        // Default 1 px beam sits entirely left of the cell boundary; 2 px straddles it.
        assert_eq!(super::cursor_x_span(&frame, true, look, 1., 1., 10.), Some((-1., 1.)));
        look.beam = 2.;
        assert_eq!(super::cursor_x_span(&frame, true, look, 1., 1.5, 15.), Some((-1.5, 3.)));
        // Unfocused panes stay hollow inside the cell.
        assert_eq!(super::cursor_x_span(&frame, false, look, 1., 1., 10.), Some((0., 10.)));
        // Blinking beam (style 5) hides in its off phase.
        frame.cursor_style = 5;
        look.cursor_on = false;
        assert_eq!(super::cursor_x_span(&frame, true, look, 1., 1., 10.), None);
        // Forced non-blink keeps the beam visible; forced shape overrides block style.
        look.blink = Some(false);
        frame.cursor_style = 2;
        look.shape = Some(6);
        look.beam = 3.;
        assert_eq!(super::cursor_x_span(&frame, true, look, 1., 1., 10.), Some((-2., 3.)));
    }

    #[test]
    fn cursor_blink_policy_and_fast_interval_flip_phases_like_terminal_frame_events() {
        let mut frame = super::Frame {
            columns: 40,
            rows: 8,
            foreground: "#ffffff".into(),
            background: "#000000".into(),
            title: String::new(),
            exited: false,
            font_size: 14,
            cursor: vec![1, 0],
            cursor_color: None,
            cursor_style: 2,
            input_modes: Vec::new(),
            kitty_keys: 0,
            lines: vec![vec![super::Cell(0, 1, "a".into(), "#ffffff".into(), "#000000".into(), 0)]],
        };

        // Explicit `cursor_blink = off` suppresses cursor blinking regardless of DECSCUSR style.
        let off_cfg: graffitty_client_config::config::TerminalSection =
            serde_json::from_value(serde_json::json!({"cursor_blink": "off"})).unwrap();
        let (mut off_look, _) = Look::new(Some(&off_cfg));
        off_look.cursor_on = false;
        for style in [0, 1, 2, 3, 4, 5, 6] {
            frame.cursor_style = style;
            assert!(!off_look.cursor_blinks(&frame), "cursor_blink=off must not blink for style {style}");
            assert!(super::cursor_x_span(&frame, true, off_look, 1., 1., 10.).is_some());
        }

        // Auto follows DECSCUSR parity (odd styles blink, even styles stay steady).
        let (auto_look, default_period) = Look::new(None);
        assert_eq!(auto_look.blink, None);
        assert!((default_period - 0.5).abs() < 1e-6);
        for style in [1, 3, 5] {
            frame.cursor_style = style;
            assert!(auto_look.cursor_blinks(&frame), "odd DECSCUSR style {style} should blink");
        }
        for style in [0, 2, 4, 6] {
            frame.cursor_style = style;
            assert!(!auto_look.cursor_blinks(&frame), "even DECSCUSR style {style} should stay steady");
        }

        // Explicit `cursor_blink = on` with a 60 ms interval flips multiple times within 300 ms.
        let fast_cfg: graffitty_client_config::config::TerminalSection = serde_json::from_value(
            serde_json::json!({"cursor_blink": "on", "cursor_blink_interval_ms": 60}),
        )
        .unwrap();
        let (mut fast_look, period) = Look::new(Some(&fast_cfg));
        assert_eq!(fast_look.blink, Some(true));
        assert!((period - 0.06).abs() < 1e-6);
        frame.cursor_style = 2;
        assert!(fast_look.cursor_blinks(&frame));
        let samples = [0.01_f32, 0.07, 0.13, 0.19, 0.25];
        let mut phases = Vec::with_capacity(samples.len());
        for elapsed in samples {
            let (cursor_on, _text_on, next) = blink_phases(elapsed, period);
            assert!(next > 0. && next <= period + 1e-6, "wake delay {next} exceeded {period} at {elapsed}");
            phases.push(cursor_on);
        }
        assert_eq!(phases, vec![true, false, true, false, true]);
        let flips = phases.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert!(flips >= 2, "expected at least 2 blink transitions in 300 ms, got {flips}");
        fast_look.cursor_on = false;
        assert_eq!(super::cursor_x_span(&frame, true, fast_look, 1., 1., 10.), None);
        assert_eq!(super::cursor_x_span(&frame, false, fast_look, 1., 1., 10.), Some((0., 10.)));

        // SGR 5 text-blink detection stays false on plain output and turns true when flag 32 appears.
        let steady_frame = super::Rc::new(frame.clone());
        assert!(!crate::terminal_runs::blinking(&steady_frame));
        frame.lines[0][0].5 = 32;
        let blinking_frame = super::Rc::new(frame);
        assert!(crate::terminal_runs::blinking(&blinking_frame));
    }

    // Every caller keeps today's Normal cover until it opts in for a pane
    // painted to the window outside Flat 3D.
    #[test]
    fn exited_panes_keep_the_normal_cover_unless_linear_dimming_is_asked_for() {
        assert!(!Look::default().linear_dim);
        assert!(!Look::new(None).0.linear_dim);
        let dim = gpui::Rgba { r: 0., g: 0., b: 0., a: 0.55 };
        let normal = super::exited_dim(false);
        assert_eq!(normal, gpui::Background::from(dim));
        assert!(normal.composite == gpui::QuadComposite::Normal);
    }

    // The renderers pick the pipeline from `composite`: wgpu `fs_linear_quad`
    // (or its sampled copy) and Metal `linear_quad_pipeline`.
    #[test]
    fn linear_dimming_selects_the_linear_light_pipeline_with_the_same_cover() {
        let dim = gpui::Rgba { r: 0., g: 0., b: 0., a: 0.55 };
        let linear = super::exited_dim(true);
        assert_eq!(linear, gpui::linear_light_fill(dim));
        assert!(linear.composite == gpui::QuadComposite::LinearLight);
        assert!(!linear.is_transparent());
    }

    // A LinearLight cover inside the wgpu ink capture would blend over its
    // Normal premultiplied glyph edges and be read back as Normal: it paints
    // after the projection instead. The Normal cover (Flat 3D) and live
    // panes keep today's single capture.
    #[test]
    fn only_a_linear_exited_cover_leaves_the_ink_capture() {
        use super::exited_cover_after_capture as after;
        assert!(after(true, true), "Flat 2D exited pane");
        assert!(!after(true, false), "Flat 3D keeps the Normal cover in its capture");
        assert!(!after(false, true) && !after(false, false), "a live pane has no cover");
    }

    // Each composite's blend over an opaque window pixel, against Godot's HDR
    // viewport: `Color(0, 0, 0, 0.55)` over the ink in linear light.
    #[test]
    fn linear_dimming_matches_godot_where_the_normal_cover_is_darker() {
        fn lin(c: f32) -> f32 {
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        }
        fn srgb(l: f32) -> f32 {
            if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
        }
        let byte = |c: f32| (c * 255.).round() as u8;
        let a = 0.55_f32;
        assert_eq!(super::exited_dim(true), gpui::linear_light_fill(gpui::Rgba { r: 0., g: 0., b: 0., a }));
        // White text and the default `#282c34` background's red channel.
        for (under, godot, normal) in [(1.0_f32, 179_u8, 115_u8), (40. / 255., 25, 18)] {
            let godot_light = srgb(lin(under) * (1. - 0.55));
            // fs_linear_quad: decode the target, add premultiplied linear black, encode.
            let linear_light = srgb(lin(under) * (1. - a));
            // fs_quad on the non-sRGB surface: blend the encoded bytes.
            let normal_quad = under * (1. - a);
            assert_eq!(byte(godot_light), godot, "{under}");
            assert_eq!(byte(linear_light), godot, "{under}");
            assert_eq!(byte(normal_quad), normal, "{under}");
        }
    }
}

#[cfg(test)]
mod run_tests {
    #[test]
    fn moving_masks_reuse_strikes_and_preserve_the_projected_baseline() {
        for backing in [1., 2., 2.625, 3.] {
            let mut strikes = std::collections::HashSet::new();
            for step in 0..=120 {
                let font = 14. * (0.8 + step as f32 / 600.);
                let density = super::moving_density(font, backing);
                let strike = (font * density).round();
                strikes.insert(strike as u32);
                assert!(strike >= font * backing && strike - font * backing < 2.001);
                let pen = 17.3 * density;
                assert!((pen * (backing / density) - 17.3 * backing).abs() < 1e-5);
            }
            assert!(strikes.len() <= 6);
        }
    }

    use super::{sprite_rule, text_run};
    use crate::terminal_fonts::FontSet;
    use gpui::{Rgba, StrikethroughStyle, px};

    #[test]
    fn a_text_run_keeps_the_cell_face_and_colours_only_its_own_strike() {
        let fonts = FontSet::default();
        let ink = Rgba { r: 0.9, g: 0.8, b: 0.7, a: 1. };
        let halo = Rgba { r: 0., g: 0., b: 0., a: 0.75 };
        for (text, flags, wide) in [("ab", 0u8, false), ("가", 1 | 16, true), ("❯ x", 2 | 16, false)] {
            let face = fonts.face(text, wide, flags & 1 != 0, flags & 2 != 0);
            let main = text_run(&fonts, text, flags, wide, ink, None, 1.5);
            assert_eq!((main.len, &main.font, main.color), (text.len(), &face, ink.into()));
            assert_eq!((main.background_color, main.underline), (None, None));
            let outline = text_run(&fonts, text, flags, wide, halo, Some(halo.into()), 1.5);
            assert_eq!((&outline.font, outline.color), (&face, halo.into()));
            if flags & 16 == 0 {
                assert!(main.strikethrough.is_none() && outline.strikethrough.is_none());
            } else {
                assert_eq!(main.strikethrough, Some(StrikethroughStyle { thickness: px(1.5), color: None }));
                let colored = StrikethroughStyle { thickness: px(1.5), color: Some(halo.into()) };
                assert_eq!(outline.strikethrough, Some(colored));
            }
        }
    }

    #[test]
    fn sprite_rules_are_whole_device_pixels_and_never_vanish() {
        assert_eq!(sprite_rule(1.2, 2.), 2.);
        assert_eq!(sprite_rule(1.3, 2.625), 3.);
        assert_eq!(sprite_rule(0.2, 1.), 1.);
        assert_eq!(sprite_rule(0., 3.), 1.);
    }

    #[test]
    fn quick_select_fills_blank_cells_and_draws_multi_char_labels_past_short_matches() {
        use graffitty_protocol::{Cell, Frame};
        let mut frame = Frame {
            columns: 8, rows: 1, foreground: "#fff".into(), background: "#111".into(),
            title: String::new(), exited: false, font_size: 14, cursor: vec![], cursor_color: None,
            cursor_style: 0, input_modes: vec![], kitty_keys: 0,
            // Cols 1 and 2 are omitted default spaces; col 3 is faint; col 6 is a 1-cell match.
            lines: vec![vec![
                Cell(0, 1, "a".into(), "#fff".into(), "#111".into(), 0),
                Cell(3, 1, "b".into(), "#fff".into(), "#111".into(), 4),
                Cell(6, 1, "x".into(), "#fff".into(), "#111".into(), 0),
            ]],
        };
        super::paint_quick_select(&mut frame, &[
            (0, 0, 4, "ab".into()),
            (0, 6, 7, "cd".into()),
        ]);
        let row = &frame.lines[0];
        let at = |col| row.iter().find(|c| c.0 == col).unwrap();
        // Label "ab" covers col 0 ("a") and omitted blank col 1 ("b").
        assert_eq!((at(0).2.as_str(), at(0).3.as_str(), at(0).4.as_str()), ("a", "#ffcc33", "#000000"));
        assert_eq!((at(1).2.as_str(), at(1).3.as_str(), at(1).4.as_str()), ("b", "#ffcc33", "#000000"));
        // Omitted blank col 2 inside match gets green-on-black match backing; col 3 becomes bold & un-faint.
        assert_eq!((at(2).2.as_str(), at(2).3.as_str(), at(2).4.as_str(), at(2).5), ("", "#50dc78", "#000000", 1));
        assert_eq!((at(3).2.as_str(), at(3).3.as_str(), at(3).4.as_str(), at(3).5), ("b", "#50dc78", "#000000", 1));
        // 2-char label "cd" on 1-cell match (6..7) still paints both 'c' at col 6 and 'd' at col 7.
        assert_eq!((at(6).2.as_str(), at(6).3.as_str(), at(6).4.as_str()), ("c", "#ffcc33", "#000000"));
        assert_eq!((at(7).2.as_str(), at(7).3.as_str(), at(7).4.as_str()), ("d", "#ffcc33", "#000000"));
    }
}
