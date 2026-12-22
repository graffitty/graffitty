//! Godot boundary for JavaScript mods: one engine per process, one Control per copy.
//!
//! The engine (`graffitty-mods`) runs the scripts and lays them out; this file
//! only paints its draw list with RenderingServer primitives and forwards
//! pointer events. Nothing here knows what a mod shows.
use godot::builtin::{Corner, Side};
use godot::classes::control::{CursorShape, MouseFilter};
use godot::classes::notify::ControlNotification;
use godot::classes::text_server::{LineBreakFlag, OverrunBehavior};
use godot::classes::{
    Control, FileAccess, Font, FontVariation, IControl, Image, ImageTexture, InputEvent, InputEventMouseButton, InputEventMouseMotion, InputEventPanGesture, InputEventScreenDrag,
    InputEventScreenTouch, RefCounted,
    RenderingServer, ResourceLoader, StyleBoxFlat, TextParagraph, TextServerManager, Texture2D, ThemeDb, Time, TranslationServer,
};
use godot::global::{HorizontalAlignment, MouseButton};
use godot::prelude::*;
use graffitty_mods::engine::Button;
use graffitty_scene_core::scroll::{ElasticGesture, ScrollGesture, Scroller};
use graffitty_scene_core::fling::ScrollMotion;

use crate::elastic_gesture::PanPhases;
use graffitty_mods::{CopyId, Cursor, Draw, FontSpec, Frame, Mods, Options, PointerEvent, Request, TextAlign, TextMeasure};
use graffitty_workspace_renderer::{Cache, LabelKey};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static HOST: RefCell<Option<Mods>> = const { RefCell::new(None) };
}

fn with_host<R>(f: impl FnOnce(&mut Mods) -> R) -> Option<R> {
    HOST.with(|host| host.borrow_mut().as_mut().map(f))
}

fn color_of(c: graffitty_mods::Color) -> Color {
    Color::from_rgba(c.r, c.g, c.b, c.a)
}

/// `highlight(indices, colour)`: TextParagraph.draw for one left-to-right
/// line, with the marked characters in their own colour. It follows
/// `TextServer::shaped_text_draw` step for step (glyphs up to the trim point,
/// then the ellipsis), so marking a character never moves the line.
fn draw_highlighted_line(
    paragraph: &Gd<TextParagraph>,
    canvas: Rid,
    at: Vector2,
    align: TextAlign,
    color: Color,
    indices: &[usize],
    mark: Color,
) {
    let Some(mut ts) = TextServerManager::singleton().get_primary_interface() else { return };
    let line = paragraph.get_line_rid(0);
    let width = paragraph.get_width();
    let line_width = ts.shaped_text_get_width(line);
    let mut pen = at + Vector2::new(0.0, ts.shaped_text_get_ascent(line) as f32);
    if width > 0.0 {
        pen.x += match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => ((width - line_width as f32) / 2.0).floor(),
            TextAlign::Right => width - line_width as f32,
        };
    }
    let trim = ts.shaped_text_get_trim_pos(line);
    let marked: std::collections::HashSet<i64> = indices.iter().map(|i| *i as i64).collect();
    let mut drawn = 0.0;
    for (i, glyph) in ts.shaped_text_get_glyphs(line).iter_shared().enumerate() {
        if trim >= 0 && i as i64 >= trim {
            break;
        }
        let advance: f32 = glyph.at("advance").to();
        let start: i64 = glyph.at("start").to();
        let tint = if marked.contains(&start) { mark } else { color };
        for _ in 0..glyph.at("repeat").to::<i64>() {
            if width > 0.0 && drawn + advance > width {
                return;
            }
            let font: Rid = glyph.at("font_rid").to();
            if font.is_valid() {
                let offset: Vector2 = glyph.at("offset").to();
                ts.font_draw_glyph_ex(font, canvas, glyph.at("font_size").to(), pen + offset, glyph.at("index").to()).color(tint).done();
            }
            pen.x += advance;
            drawn += advance;
        }
    }
    if ts.shaped_text_get_ellipsis_pos(line) >= 0 {
        for glyph in ts.shaped_text_get_ellipsis_glyphs(line).iter_shared() {
            let advance: f32 = glyph.at("advance").to();
            for _ in 0..glyph.at("repeat").to::<i64>() {
                let offset: Vector2 = glyph.at("offset").to();
                ts.font_draw_glyph_ex(glyph.at("font_rid").to(), canvas, glyph.at("font_size").to(), pen + offset, glyph.at("index").to()).color(color).done();
                pen.x += advance;
            }
        }
    }
}

/// The SVG's own drawing size in its units: the larger root width/height, else
/// the viewBox extent, else Lucide's 24. Rasterizing scales from this, so a
/// 512-unit icon and a 24-unit icon both come out at the requested pixels.
fn svg_intrinsic_size(source: &str) -> f32 {
    let Some(start) = source.find("<svg") else { return 24.0 };
    let Some(end) = source[start..].find('>') else { return 24.0 };
    let header = &source[start..start + end];
    let attr = |name: &str| -> Option<&str> {
        let at = header.find(&format!(" {name}="))? + name.len() + 2;
        let quote = header[at..].chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let rest = &header[at + 1..];
        Some(&rest[..rest.find(quote)?])
    };
    let number = |value: &str| value.trim().trim_end_matches("px").parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0);
    let declared = [attr("width"), attr("height")].into_iter().flatten().filter_map(number).fold(0.0_f32, f32::max);
    if declared > 0.0 { return declared; }
    if let Some(view_box) = attr("viewBox") {
        let parts: Vec<f32> = view_box.split([' ', ',']).filter_map(|part| part.parse().ok()).collect();
        if parts.len() == 4 && parts[2].max(parts[3]) > 0.0 { return parts[2].max(parts[3]); }
    }
    24.0
}

/// The SVG source with the root element's width and height replaced by `px`.
/// Node artwork declares its own size; the badge needs it icon-sized.
fn size_inline_svg(source: &str, px: f32) -> String {
    let Some(start) = source.find("<svg") else { return source.to_owned() };
    let Some(end_rel) = source[start..].find('>') else { return source.to_owned() };
    let end = start + end_rel;
    let header = &source[start..end];
    // Drop existing width/height attributes (quoted values), keep everything else.
    let mut cleaned = String::with_capacity(header.len());
    let mut rest = header;
    loop {
        let next = ["width", "height"]
            .iter()
            .filter_map(|attr| rest.find(&format!(" {attr}")).map(|i| (i, *attr)))
            .min_by_key(|(i, _)| *i);
        let Some((index, attr)) = next else {
            cleaned.push_str(rest);
            break;
        };
        let after = &rest[index + 1 + attr.len()..];
        let trimmed = after.trim_start();
        let Some(value) = trimmed.strip_prefix('=') else {
            cleaned.push_str(&rest[..index + 1 + attr.len()]);
            rest = after;
            continue;
        };
        let value = value.trim_start();
        let Some(quote) = value.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            cleaned.push_str(&rest[..index + 1 + attr.len()]);
            rest = after;
            continue;
        };
        let Some(close) = value[1..].find(quote) else {
            cleaned.push_str(rest);
            break;
        };
        cleaned.push_str(&rest[..index]);
        let consumed = rest.len() - value.len() + 1 + close + 1;
        rest = &rest[consumed..];
    }
    let px = px.round();
    format!("{}{} width=\"{px}\" height=\"{px}\">{}", &source[..start], cleaned.trim_end_matches('/').trim_end(), &source[end + 1..])
}

/// Top-left, top-right, bottom-right, bottom-left, each no more than half the box.
fn set_corners(style: &mut Gd<StyleBoxFlat>, radius: &[f32; 4], limit: f32) {
    style.set_corner_radius(Corner::TOP_LEFT, radius[0].min(limit).round() as i32);
    style.set_corner_radius(Corner::TOP_RIGHT, radius[1].min(limit).round() as i32);
    style.set_corner_radius(Corner::BOTTOM_RIGHT, radius[2].min(limit).round() as i32);
    style.set_corner_radius(Corner::BOTTOM_LEFT, radius[3].min(limit).round() as i32);
}

fn rect_of(r: graffitty_mods::Rect) -> Rect2 {
    Rect2::new(Vector2::new(r.x, r.y), Vector2::new(r.w, r.h))
}

/// A square box rounded by at least half its side is a circle.
///
/// StyleBoxFlat only takes whole-pixel radii and border widths, which leaves
/// a 7 px status ring with a 1.5 px stroke visibly lopsided; those are drawn
/// as real circles.
fn circle_of(r: Rect2, radius: &[f32; 4]) -> Option<(Vector2, f32)> {
    let half = r.size.x.min(r.size.y) / 2.0;
    let square = (r.size.x - r.size.y).abs() < 0.5 && half > 0.0;
    (square && radius.iter().all(|v| *v + 0.01 >= half)).then(|| (r.position + r.size / 2.0, half))
}

/// A closed ring of `radius` around `center`, as polyline points.
fn ring_points(center: Vector2, radius: f32) -> PackedVector2Array {
    let segments = ((radius * 4.0) as usize).clamp(24, 96);
    (0..=segments)
        .map(|i| {
            let angle = i as f32 / segments as f32 * std::f32::consts::TAU;
            center + Vector2::new(angle.cos(), angle.sin()) * radius
        })
        .collect()
}

/// The process-wide mod engine, driven from GDScript.
#[derive(GodotClass)]
#[class(base=RefCounted, init)]
struct ModHost {
    base: Base<RefCounted>,
}

#[godot_api]
impl ModHost {
    /// Creates the engine once. `state_dir` holds shared state and per-mod storage.
    #[func]
    fn setup(&self, state_dir: GString) -> GString {
        if HOST.with(|host| host.borrow().is_some()) {
            return GString::new();
        }
        let state_dir = state_dir.to_string();
        let options = Options {
            state_dir: if state_dir.is_empty() { None } else { Some(state_dir.into()) },
            log: Box::new(|level, message| match level {
                "error" => godot_error!("mods: {message}"),
                "warn" => godot_warn!("mods: {message}"),
                _ => godot_print!("mods: {message}"),
            }),
            translate: Box::new(|text| TranslationServer::singleton().translate(&StringName::from(text)).to_string()),
        };
        match Mods::new(options) {
            Ok(mods) => {
                HOST.with(|host| *host.borrow_mut() = Some(mods));
                GString::new()
            }
            Err(error) => GString::from(&error),
        }
    }

    #[func]
    fn is_ready(&self) -> bool {
        HOST.with(|host| host.borrow().is_some())
    }

    /// Publishes one live key as JSON text; mods that read it re-render.
    #[func]
    fn publish(&self, key: GString, json: GString) -> bool {
        let value = serde_json::from_str(&json.to_string()).unwrap_or(serde_json::Value::Null);
        with_host(|host| host.publish(&key.to_string(), value)).unwrap_or(false)
    }

    /// The theme colours, `{name: "#rrggbb"}`.
    #[func]
    fn set_theme(&self, json: GString) {
        let value = serde_json::from_str(&json.to_string()).unwrap_or(serde_json::Value::Null);
        with_host(|host| host.set_theme(value));
    }

    /// Re-renders every copy: a locale change.
    #[func]
    fn invalidate(&self) {
        with_host(|host| host.invalidate_all());
    }

    /// Actions and overlays mods asked for since the last call:
    /// `{copy, kind: "run"|"open"|"close"|"notify", name, args, id, spec}` with JSON strings.
    #[func]
    fn take_requests(&self) -> Array<VarDictionary> {
        let mut result = Array::new();
        for request in with_host(|host| host.take_requests()).unwrap_or_default() {
            let mut entry = VarDictionary::new();
            match request {
                Request::Run { copy, name, args } => {
                    entry.set("copy", copy as i64);
                    entry.set("kind", "run");
                    entry.set("name", name);
                    entry.set("args", args.to_string());
                }
                Request::OpenOverlay { copy, id, spec } => {
                    entry.set("copy", copy as i64);
                    entry.set("kind", "open");
                    entry.set("id", id);
                    entry.set("spec", spec.to_string());
                }
                Request::CloseOverlay { copy, id } => {
                    entry.set("copy", copy as i64);
                    entry.set("kind", "close");
                    entry.set("id", id);
                }
                Request::Notify { copy, spec } => {
                    entry.set("copy", copy as i64);
                    entry.set("kind", "notify");
                    entry.set("spec", spec.to_string());
                }
            }
            result.push(&entry);
        }
        result
    }

    /// `graffitty.d.ts`, for writing beside the user's mods.
    #[func]
    fn declarations(&self) -> GString {
        GString::from(graffitty_mods::DECLARATIONS)
    }
}

struct UiFonts {
    regular: Gd<Font>,
    bold: Gd<Font>,
    /// 800 and heavier: the embolden native controls use for a locked state.
    heavy: Gd<Font>,
}

impl UiFonts {
    fn load() -> Option<UiFonts> {
        let regular = ThemeDb::singleton().get_fallback_font()?;
        let emboldened = |strength: f32| {
            let mut font = FontVariation::new_gd();
            font.set_base_font(&regular);
            font.set_variation_embolden(strength);
            font.upcast::<Font>()
        };
        Some(UiFonts { bold: emboldened(0.6), heavy: emboldened(1.0), regular })
    }

    fn for_spec(&self, spec: &FontSpec) -> &Gd<Font> {
        if spec.weight >= 800 {
            &self.heavy
        } else if spec.weight >= 600 {
            &self.bold
        } else {
            &self.regular
        }
    }
}

struct Measurer<'a> {
    fonts: &'a UiFonts,
    paragraph: Gd<TextParagraph>,
    /// Layout runs in logical units; text is shaped at the size it is painted.
    zoom: f32,
    measured: &'a mut HashMap<MeasureKey, (f32, f32)>,
}

/// Everything a measurement depends on: the text, the font it is shaped
/// with, its pixel size, the wrap width and the zoom it is divided by.
#[derive(Clone, PartialEq, Eq, Hash)]
struct MeasureKey {
    text: String,
    weight: u8,
    pixels: i32,
    wrap: Option<u32>,
    zoom: u32,
}

/// Measurements a view keeps before starting over. A panel being resized lays
/// out the same texts every frame; shaping them again gives the same sizes.
const MEASURED_LIMIT: usize = 4096;

impl TextMeasure for Measurer<'_> {
    fn measure(&mut self, _key: &str, text: &str, font: &FontSpec, max_width: Option<f32>) -> (f32, f32) {
        let wrap = max_width.map(|width| width * self.zoom);
        let pixels = (font.size * self.zoom).round() as i32;
        let weight = if font.weight >= 800 { 2 } else if font.weight >= 600 { 1 } else { 0 };
        let key = MeasureKey { text: text.to_owned(), weight, pixels, wrap: wrap.map(f32::to_bits), zoom: self.zoom.to_bits() };
        if let Some(size) = self.measured.get(&key) {
            return *size;
        }
        let size = self.shape(text, font, wrap, pixels);
        if self.measured.len() >= MEASURED_LIMIT {
            self.measured.clear();
        }
        self.measured.insert(key, size);
        size
    }
}

impl Measurer<'_> {
    fn shape(&mut self, text: &str, font: &FontSpec, wrap: Option<f32>, pixels: i32) -> (f32, f32) {
        self.paragraph.clear();
        self.paragraph.set_width(wrap.unwrap_or(-1.0));
        self.paragraph.set_text_overrun_behavior(OverrunBehavior::NO_TRIMMING);
        // Painting shares this paragraph and leaves one-line settings behind
        // after a nowrap label; measuring must wrap freely, or a wrapped line is
        // laid out one line tall and the next line draws over it.
        self.paragraph.set_break_flags(LineBreakFlag::WORD_BOUND | LineBreakFlag::MANDATORY);
        self.paragraph.set_max_lines_visible(-1);
        self.paragraph.add_string(&GString::from(text), self.fonts.for_spec(font), pixels);
        let size = self.paragraph.get_size();
        ((size.x / self.zoom).ceil(), (size.y / self.zoom).ceil())
    }
}

/// One copy of a mod on screen. Load it, then it paints and handles input.
#[derive(GodotClass)]
#[class(base=Control)]
struct ModView {
    base: Base<Control>,
    copy: Option<CopyId>,
    draw_labels: [String; 2],
    /// A mirror paints another view's copy (transition captures) and never unloads it.
    owns: bool,
    /// Wrap the mod's content and report it as the minimum size, instead of
    /// filling this control: a strip the workspace sizes to its mod.
    #[var]
    fit_content: bool,
    /// Magnifies the whole mod: it lays out in `size / zoom` logical units and
    /// paints, and takes input, `zoom` times larger.
    zoom: f32,
    roots: Vec<String>,
    textures: HashMap<String, Gd<Texture2D>>,
    fonts: Option<UiFonts>,
    /// Text sizes from earlier layouts with these fonts.
    measured: HashMap<MeasureKey, (f32, f32)>,
    labels: Cache<(LabelKey, bool, bool, u8), Gd<TextParagraph>>,
    paragraph: Gd<TextParagraph>,
    items: Vec<Rid>,
    spinners: Vec<Spinner>,
    animated_text: bool,
    error: String,
    /// The active finger, if any.
    touch: Option<Finger>,
    /// Momentum after a finger flicks a list, shared with terminal scrolling.
    momentum: ScrollMotion,
    momentum_at: Vector2,
    /// The flicked list is gliding: its rubber band hears momentum phases
    /// and the end when the glide stops.
    flinging: bool,
    /// Trackpad phases. `pan_band` mirrors only whether a pan gesture is
    /// under way, which Wayland's phase reading needs; the list's own band
    /// lives in the mod host.
    pan_phases: PanPhases,
    pan_band: ElasticGesture,
    pan_at: Vector2,
}

/// The texture is drawn around the item's local origin, at its laid-out center.
struct Spinner {
    item: Rid,
    center: Vector2,
    period_ms: f32,
}

impl Spinner {
    fn transform(&self, now_ms: f64) -> Transform2D {
        let period = f64::from(self.period_ms);
        let angle = ((now_ms % period) / period) as f32 * std::f32::consts::TAU;
        Transform2D::from_angle_origin(angle, self.center)
    }
}

/// A rest point for `pan_band`, which never stretches.
const NO_SCROLLER: Scroller = Scroller { offset: 0.0, max: 0.0, bounds: 0.0 };

/// Seconds on the mod host's clock, which phase times must share.
fn host_seconds() -> f64 {
    Time::singleton().get_ticks_msec() as f64 / 1000.0
}

fn touch_phase(began: bool, ended: bool, momentum: bool) -> Option<ScrollGesture> {
    Some(ScrollGesture { began, ended, momentum, time: Some(host_seconds()), hold_end: false })
}

/// How long a still finger rests before it presses like a held mouse button.
const HOLD_MSEC: u64 = 450;

/// A finger on the view. It scrolls once it moves; held still for
/// `HOLD_MSEC` it becomes a pressed mouse button, so press-and-drag
/// gestures (reordering, resizing) work by touch. A held finger that lifts
/// where it rested is a long press: it right-clicks, opening the context menu.
#[derive(Clone, Copy)]
struct Finger {
    index: i32,
    start: Vector2,
    last: Vector2,
    at_msec: u64,
    dragged: bool,
    held: bool,
    /// It landed on a gliding list: it stops the glide, and is not a tap.
    braked: bool,
    /// Held, it then moved past the slop: a press-and-drag, not a long press.
    wandered: bool,
}

#[godot_api]
impl IControl for ModView {
    fn init(base: Base<Control>) -> Self {
        // A default, not a ready-time override: paint-only embedded mods must
        // retain IGNORE or they intercept clicks intended for chrome below.
        base.to_init_gd().set_mouse_filter(MouseFilter::PASS);
        Self { base, copy: None, draw_labels: Default::default(), owns: true, fit_content: false, zoom: 1.0, roots: Vec::new(), textures: HashMap::new(), fonts: None, measured: HashMap::new(), labels: Cache::new(64, 65536), paragraph: TextParagraph::new_gd(), items: Vec::new(), spinners: Vec::new(), animated_text: false, error: String::new(), touch: None, momentum: ScrollMotion::default(), momentum_at: Vector2::ZERO, flinging: false, pan_phases: PanPhases::default(), pan_band: ElasticGesture::default(), pan_at: Vector2::ZERO }
    }

    fn ready(&mut self) {
        self.base_mut().set_process(true);
        self.base_mut().queue_redraw();
    }

    fn exit_tree(&mut self) {
        self.clear_paint_items();
    }

    fn on_notification(&mut self, what: ControlNotification) {
        match what {
            ControlNotification::MOUSE_EXIT => {
                if let Some(copy) = self.copy {
                    with_host(|host| host.pointer(copy, PointerEvent::Leave));
                    self.base_mut().set_default_cursor_shape(CursorShape::ARROW);
                    self.base_mut().queue_redraw();
                }
            }
            ControlNotification::RESIZED => self.base_mut().queue_redraw(),
            ControlNotification::TRANSLATION_CHANGED | ControlNotification::THEME_CHANGED => {
                self.fonts = None;
                self.labels = Cache::new(64, 65536);
                self.measured.clear();
                self.textures.clear();
                with_host(|host| host.invalidate_all());
                self.base_mut().queue_redraw();
            }
            ControlNotification::PREDELETE => {
                if let Some(copy) = self.copy.take() {
                    if self.owns {
                        with_host(|host| host.unload(copy));
                    }
                }
            }
            _ => {}
        }
    }

    fn process(&mut self, _delta: f64) {
        let _span = crate::profile::Span::new("ModView");
        let Some(copy) = self.copy else { return };
        let now = Time::singleton().get_ticks_msec() as f64;
        if let Some(finger) = self.touch.as_mut().filter(|f| !f.dragged && !f.held && now as u64 >= f.at_msec + HOLD_MSEC) {
            finger.held = true;
            let at = finger.start;
            with_host(|host| {
                host.pointer(copy, PointerEvent::Move { x: at.x, y: at.y });
                host.pointer(copy, PointerEvent::Down { x: at.x, y: at.y, button: Button::Left, click_count: 1 });
            });
            self.base_mut().queue_redraw();
        }
        if self.flinging {
            // A flicked list keeps gliding from where the finger landed, and
            // bounces if the glide runs into an end.
            let delta = self.momentum.advance(now as i64);
            let at = self.momentum_at;
            let outcome = with_host(|host| host.pointer(copy, PointerEvent::Wheel { x: at.x, y: at.y, dx: -delta.x, dy: -delta.y, gesture: touch_phase(false, false, true) }));
            // The glide ends where nothing takes it, or where a step that
            // moves stopped moving the list: pinned at an end after its bounce.
            let pinned = delta != graffitty_scene_core::glam::Vec2::ZERO && outcome.is_some_and(|o| !o.scrolled);
            if !outcome.is_some_and(|o| o.handled) || pinned {
                self.momentum.stop();
            }
            if self.momentum.velocity() == graffitty_scene_core::glam::Vec2::ZERO {
                self.end_fling(copy);
            }
            self.base_mut().queue_redraw();
        }
        // A trackpad lift without momentum, or a Wayland scroll that stopped,
        // ends the pan gesture.
        let seconds = host_seconds();
        if self.pan_phases.stopped(&self.pan_band) {
            self.pan_band.end(seconds, NO_SCROLLER);
            let at = self.pan_at;
            with_host(|host| host.pointer(copy, PointerEvent::Wheel { x: at.x, y: at.y, dx: 0.0, dy: 0.0, gesture: Some(ScrollGesture { ended: true, time: Some(seconds), ..Default::default() }) }));
        }
        self.pan_band.tick(seconds, NO_SCROLLER, true);
        let dirty = with_host(|host| {
            host.tick(now);
            host.needs_frame(copy)
        })
        .unwrap_or(false);
        if dirty || self.animated_text {
            self.base_mut().queue_redraw();
        } else if !self.spinners.is_empty() && self.base().is_visible_in_tree() {
            let mut rs = RenderingServer::singleton();
            for spinner in &self.spinners {
                rs.canvas_item_set_transform(spinner.item, spinner.transform(now));
            }
        }
    }

    fn get_tooltip(&self, at: Vector2) -> GString {
        let Some(copy) = self.copy else { return GString::new() };
        let at = at / self.zoom;
        with_host(|host| host.tooltip(copy, at.x, at.y)).flatten().map(|text| GString::from(&text)).unwrap_or_default()
    }

    fn gui_input(&mut self, event: Gd<InputEvent>) {
        let Some(copy) = self.copy else { return };
        // The mod sees logical positions and distances, whatever the zoom.
        let zoom = self.zoom;
        let event = if zoom == 1.0 { event } else {
            let logical = Transform2D::IDENTITY.scaled(Vector2::new(1.0 / zoom, 1.0 / zoom));
            event.xformed_by(logical)
        };
        // A finger scrolls the list it is on, either way; a short touch without
        // movement is a click, and a long one presses until it lifts.
        if let Ok(touch) = event.clone().try_cast::<InputEventScreenTouch>() {
            let p = touch.get_position();
            if touch.is_pressed() {
                let at_msec = Time::singleton().get_ticks_msec();
                // A touch that brakes a glide must not also click what is under
                // it. Holding still or dragging on from there works as usual.
                let braked = self.momentum.velocity() != graffitty_scene_core::glam::Vec2::ZERO;
                if self.flinging {
                    self.end_fling(copy);
                }
                self.momentum.begin(at_msec as i64);
                self.touch = Some(Finger { index: touch.get_index(), start: p, last: p, at_msec, dragged: false, held: false, braked, wandered: false });
                // A finger on a control belongs to the mod; elsewhere it passes
                // to the chrome below, such as a compact dock band's drag.
                if with_host(|host| host.interactive_at(copy, p.x, p.y)).unwrap_or(false) {
                    self.base_mut().accept_event();
                }
            } else if let Some(Finger { index, start, last, dragged, held, braked, wandered, .. }) = self.touch.take() {
                if index == touch.get_index() && dragged && !held && !touch.is_canceled() {
                    self.momentum.release(Time::singleton().get_ticks_msec() as i64);
                    self.momentum_at = start;
                    self.flinging = true;
                    if self.momentum.velocity() == graffitty_scene_core::glam::Vec2::ZERO {
                        // No flick: the lift releases the pull.
                        self.end_fling(copy);
                    }
                } else {
                    self.momentum.stop();
                    if dragged && !held {
                        self.momentum_at = start;
                        self.flinging = true;
                        self.end_fling(copy);
                    }
                }
                if index == touch.get_index() && held {
                    let canceled = touch.is_canceled();
                    with_host(|host| {
                        if canceled {
                            host.pointer(copy, PointerEvent::Cancel { x: last.x, y: last.y });
                        } else if !wandered {
                            // A long press lifted where it rested opens the context
                            // menu, as a right click does. The held press it armed
                            // for dragging ends without a click or drop.
                            host.pointer(copy, PointerEvent::Cancel { x: start.x, y: start.y });
                            host.pointer(copy, PointerEvent::Move { x: start.x, y: start.y });
                            host.pointer(copy, PointerEvent::Down { x: start.x, y: start.y, button: Button::Right, click_count: 1 });
                            host.pointer(copy, PointerEvent::Up { x: start.x, y: start.y, button: Button::Right });
                        } else {
                            host.pointer(copy, PointerEvent::Up { x: last.x, y: last.y, button: Button::Left });
                        }
                        host.pointer(copy, PointerEvent::Leave);
                    });
                    self.base_mut().accept_event();
                    self.base_mut().queue_redraw();
                } else if index == touch.get_index() && !dragged && !braked && !touch.is_canceled() {
                    with_host(|host| {
                        host.pointer(copy, PointerEvent::Move { x: start.x, y: start.y });
                        host.pointer(copy, PointerEvent::Down { x: start.x, y: start.y, button: Button::Left, click_count: 1 });
                        host.pointer(copy, PointerEvent::Up { x: start.x, y: start.y, button: Button::Left });
                        host.pointer(copy, PointerEvent::Leave);
                    });
                    self.base_mut().queue_redraw();
                }
            }
            return;
        }
        if let Ok(drag) = event.clone().try_cast::<InputEventScreenDrag>() {
            let Some(mut finger) = self.touch else { return };
            if finger.index != drag.get_index() {
                return;
            }
            let p = drag.get_position();
            finger.last = p;
            if finger.held {
                finger.wandered = finger.wandered || (p - finger.start).length() > 8.0;
                self.touch = Some(finger);
                with_host(|host| host.pointer(copy, PointerEvent::Move { x: p.x, y: p.y }));
                self.base_mut().accept_event();
                self.base_mut().queue_redraw();
                return;
            }
            // Measure the whole swipe, including movement below the click threshold.
            let relative = drag.get_relative();
            self.momentum.track(graffitty_scene_core::glam::Vec2::new(relative.x, relative.y), Time::singleton().get_ticks_msec() as i64);
            let began = !finger.dragged && (p - finger.start).length() > 8.0;
            finger.dragged = finger.dragged || began;
            self.touch = Some(finger);
            if finger.dragged {
                // The list under where the finger landed scrolls, even once
                // the finger has slid past its edge, and stretches past an end.
                let at = finger.start;
                let gesture = touch_phase(began, false, false);
                let outcome = with_host(|host| host.pointer(copy, PointerEvent::Wheel { x: at.x, y: at.y, dx: -relative.x, dy: -relative.y, gesture }));
                if outcome.is_some_and(|o| o.handled) {
                    self.base_mut().accept_event();
                }
                self.base_mut().queue_redraw();
            }
            return;
        }
        let pointer = if let Ok(motion) = event.clone().try_cast::<InputEventMouseMotion>() {
            let p = motion.get_position();
            Some(PointerEvent::Move { x: p.x, y: p.y })
        } else if let Ok(button) = event.clone().try_cast::<InputEventMouseButton>() {
            // A finger already produced its click above; the emulated mouse
            // press that follows must not click a second time.
            if button.get_device() == -1 {
                return;
            }
            let p = button.get_position();
            let pressed = button.is_pressed();
            // A touch recognizer cancels its left press when the finger turns
            // into a long press, pinch or scroll; that release is not a click.
            if button.is_canceled() && !pressed && button.get_button_index() == MouseButton::LEFT {
                with_host(|host| host.pointer(copy, PointerEvent::Cancel { x: p.x, y: p.y }));
                self.base_mut().queue_redraw();
                return;
            }
            // Godot marks only the second press of a double click; a release has no count.
            let click_count = if button.is_double_click() { 2 } else { 1 };
            match button.get_button_index() {
                MouseButton::LEFT => Some(if pressed { PointerEvent::Down { x: p.x, y: p.y, button: Button::Left, click_count } } else { PointerEvent::Up { x: p.x, y: p.y, button: Button::Left } }),
                MouseButton::RIGHT => Some(if pressed { PointerEvent::Down { x: p.x, y: p.y, button: Button::Right, click_count } } else { PointerEvent::Up { x: p.x, y: p.y, button: Button::Right } }),
                MouseButton::MIDDLE => Some(if pressed { PointerEvent::Down { x: p.x, y: p.y, button: Button::Middle, click_count } } else { PointerEvent::Up { x: p.x, y: p.y, button: Button::Middle } }),
                // Shift turns a vertical wheel sideways, as browsers do.
                MouseButton::WHEEL_UP | MouseButton::WHEEL_DOWN | MouseButton::WHEEL_LEFT | MouseButton::WHEEL_RIGHT if pressed => {
                    let step = 48.0 * button.get_factor().max(0.2);
                    let index = button.get_button_index();
                    let sign = if index == MouseButton::WHEEL_UP || index == MouseButton::WHEEL_LEFT { -step } else { step };
                    let sideways = index == MouseButton::WHEEL_LEFT || index == MouseButton::WHEEL_RIGHT || button.is_shift_pressed();
                    let (dx, dy) = if sideways { (sign, 0.0) } else { (0.0, sign) };
                    Some(PointerEvent::Wheel { x: p.x, y: p.y, dx, dy, gesture: None })
                }
                _ => None,
            }
        } else if let Ok(pan) = event.clone().try_cast::<InputEventPanGesture>() {
            // Trackpads scroll by pan gestures in native pixels, not wheel buttons,
            // so a swipe moves the list by the distance the fingers travelled.
            //
            // Phased pans (trackpads, and finger scrolls a touch recognizer
            // turned into pans) pull the list past its ends.
            let p = pan.get_position();
            let d = pan.get_delta() / zoom;
            let gesture = self.pan_phases.read(&pan, &self.pan_band);
            if let Some(gesture) = gesture {
                self.pan_band.began(gesture, true);
                self.pan_band.ended(gesture, host_seconds(), NO_SCROLLER);
            }
            self.pan_at = p;
            Some(PointerEvent::Wheel { x: p.x, y: p.y, dx: d.x, dy: d.y, gesture })
        } else {
            None
        };
        let Some(pointer) = pointer else { return };
        let Some(outcome) = with_host(|host| host.pointer(copy, pointer)) else { return };
        let shape = match outcome.cursor {
            Cursor::Pointer => CursorShape::POINTING_HAND,
            Cursor::Arrow => CursorShape::ARROW,
            Cursor::ResizeHorizontal => CursorShape::HSIZE,
        };
        self.base_mut().set_default_cursor_shape(shape);
        if outcome.handled {
            self.base_mut().accept_event();
        }
        if with_host(|host| host.needs_frame(copy)).unwrap_or(false) {
            self.base_mut().queue_redraw();
        }
    }

    fn draw(&mut self) {
        let Some(copy) = self.copy else {
            self.clear_paint_items();
            return;
        };
        if self.fonts.is_none() {
            self.fonts = UiFonts::load();
        }
        let Some(fonts) = self.fonts.take() else { return };
        let layout_start = std::time::Instant::now();
        let frame = self.compute_frame(copy, &fonts);
        crate::profile::record(&self.draw_labels[0], layout_start.elapsed());
        match frame {
            Some(Ok(frame)) => {
                self.error.clear();
                let paint_start = std::time::Instant::now();
                self.clear_paint_items();
                self.animated_text = frame.animated_text;
                self.paint(&frame, &fonts);
                crate::profile::record(&self.draw_labels[1], paint_start.elapsed());
            }
            Some(Err(error)) => self.error = error,
            None => self.error = "the mod host is not set up".into(),
        }
        self.fonts = Some(fonts);
    }
}

impl ModView {
    /// The glide (or a drag without one) is over: the list's band releases.
    fn end_fling(&mut self, copy: CopyId) {
        if !std::mem::take(&mut self.flinging) {
            return;
        }
        let at = self.momentum_at;
        with_host(|host| host.pointer(copy, PointerEvent::Wheel { x: at.x, y: at.y, dx: 0.0, dy: 0.0, gesture: touch_phase(false, true, true) }));
        self.base_mut().queue_redraw();
    }
}

#[godot_api]
impl ModView {
    /// Loads a registered filesystem entry with stable mod identity.
    #[func]
    fn load_entry(&mut self, name: GString, entry: GString, props: GString) -> GString {
        let props = serde_json::from_str(&props.to_string()).unwrap_or(serde_json::Value::Null);
        let entry = std::path::PathBuf::from(entry.to_string());
        self.finish_load(&name, with_host(|host| host.load_entry(&name.to_string(), &entry, props)))
    }

    /// Loads a mod from its source text (one bundled inside the application).
    #[func]
    fn load_source(&mut self, name: GString, source: GString, props: GString) -> GString {
        let props = serde_json::from_str(&props.to_string()).unwrap_or(serde_json::Value::Null);
        self.finish_load(&name, with_host(|host| host.load_source(&name.to_string(), &source.to_string(), props)))
    }

    /// Replaces `props()` for this copy and re-renders: dock state the window owns.
    #[func]
    fn set_props(&mut self, props: GString) {
        let Some(copy) = self.copy else { return };
        let props = serde_json::from_str(&props.to_string()).unwrap_or(serde_json::Value::Null);
        with_host(|host| host.set_props(copy, props));
        self.base_mut().queue_redraw();
    }

    /// Sets the magnification; 1 is the mod's own size.
    #[func]
    fn set_zoom(&mut self, zoom: f32) {
        let zoom = if zoom.is_finite() { zoom.clamp(0.5, 3.0) } else { 1.0 };
        if zoom == self.zoom { return; }
        self.zoom = zoom;
        self.textures.clear();
        self.base_mut().queue_redraw();
    }

    #[func]
    fn get_zoom(&self) -> f32 {
        self.zoom
    }

    /// Moves the pointer to a point, as a hover would. Tests drive hover styles through this.
    #[func]
    fn hover_at(&mut self, at: Vector2) {
        let Some(copy) = self.copy else { return };
        let at = at / self.zoom;
        with_host(|host| host.pointer(copy, PointerEvent::Move { x: at.x, y: at.y }));
        self.base_mut().queue_redraw();
    }

    /// Scrolls the scrollable element under the point by `dy` logical pixels.
    #[func]
    fn scroll_at(&mut self, at: Vector2, dy: f32) -> bool {
        let Some(copy) = self.copy else { return false };
        let at = at / self.zoom;
        let handled = with_host(|host| host.pointer(copy, PointerEvent::Wheel { x: at.x, y: at.y, dx: 0.0, dy, gesture: None })).is_some_and(|o| o.handled);
        self.base_mut().queue_redraw();
        handled
    }

    /// The scroll offset of the element with `id(key)`, or -1 when it does not scroll.
    #[func]
    fn scroll_offset(&self, key: GString) -> f32 {
        let key = key.to_string();
        self.copy
            .and_then(|copy| with_host(|host| host.hits(copy).into_iter().find(|h| h.key == key).and_then(|h| h.scroll.map(|s| s.offset))))
            .flatten()
            .unwrap_or(-1.0)
    }

    /// Where `svg("icons/x.svg")` looks, in order. `res://` and absolute paths skip this.
    #[func]
    fn set_asset_roots(&mut self, roots: PackedStringArray) {
        self.roots = roots.as_slice().iter().map(GString::to_string).collect();
        self.textures.clear();
        self.base_mut().queue_redraw();
    }

    #[func]
    fn copy_id(&self) -> i64 {
        self.copy.map_or(-1, |c| c as i64)
    }

    /// The last script or layout error, or "".
    #[func]
    fn last_error(&self) -> GString {
        if !self.error.is_empty() {
            return GString::from(&self.error);
        }
        self.copy.and_then(|copy| with_host(|host| host.error(copy)).flatten()).map(|text| GString::from(&text)).unwrap_or_default()
    }

    /// Bounds of the element with `id(key)` in the last frame; empty when absent.
    #[func]
    fn hit_rect(&self, key: GString) -> Rect2 {
        let key = key.to_string();
        self.copy
            .and_then(|copy| with_host(|host| host.hits(copy).into_iter().find(|h| h.key == key).map(|h| rect_of(h.rect))))
            .flatten()
            .map(|rect| Rect2::new(rect.position * self.zoom, rect.size * self.zoom))
            .unwrap_or_default()
    }

    /// Every element key in the last frame, in paint order.
    #[func]
    fn hit_keys(&self) -> PackedStringArray {
        self.copy.map(|copy| with_host(|host| host.hits(copy).iter().map(|h| GString::from(&h.key)).collect()).unwrap_or_default()).unwrap_or_default()
    }

    /// Every text run in the last frame, in paint order.
    #[func]
    fn texts(&self) -> PackedStringArray {
        self.copy.map(|copy| with_host(|host| host.texts(copy).iter().map(GString::from).collect()).unwrap_or_default()).unwrap_or_default()
    }

    /// Presses and releases the left button at the element's centre, as a
    /// pointer would. Tests drive mods through this.
    #[func]
    fn click(&mut self, key: GString) -> bool {
        let rect = self.hit_rect(key);
        if rect.size.x <= 0.0 || rect.size.y <= 0.0 {
            return false;
        }
        let Some(copy) = self.copy else { return false };
        let center = rect.position + rect.size / 2.0;
        with_host(|host| {
            host.pointer(copy, PointerEvent::Move { x: center.x, y: center.y });
            host.pointer(copy, PointerEvent::Down { x: center.x, y: center.y, button: Button::Left, click_count: 1 });
            host.pointer(copy, PointerEvent::Up { x: center.x, y: center.y, button: Button::Left });
        });
        self.base_mut().queue_redraw();
        true
    }

    /// Renders now, without waiting for a draw: tests read `texts()` after this.
    #[func]
    fn render_now(&mut self) -> GString {
        if self.fonts.is_none() {
            self.fonts = UiFonts::load();
        }
        let Some(copy) = self.copy else { return GString::from("no mod loaded") };
        let Some(fonts) = self.fonts.take() else { return GString::from("no UI font") };
        let result = self.compute_frame(copy, &fonts);
        self.fonts = Some(fonts);
        match result {
            Some(Ok(_)) => GString::new(),
            Some(Err(error)) => GString::from(&error),
            None => GString::from("the mod host is not set up"),
        }
    }

    /// The current element tree as text, for diagnostics.
    #[func]
    fn describe(&self) -> GString {
        self.copy.and_then(|copy| with_host(|host| host.describe(copy)).flatten()).map(|text| GString::from(&text)).unwrap_or_default()
    }

    /// Paints the same copy as `source`, without owning it: transition
    /// captures duplicate the scene tree, and a duplicate has no script of its own.
    #[func]
    fn mirror(&mut self, source: Gd<ModView>) {
        if let Some(previous) = self.copy.take() {
            if self.owns {
                with_host(|host| host.unload(previous));
            }
        }
        let source = source.bind();
        self.copy = source.copy;
        self.draw_labels.clone_from(&source.draw_labels);
        self.owns = false;
        self.fit_content = source.fit_content;
        self.zoom = source.zoom;
        self.roots = source.roots.clone();
        self.base_mut().set_mouse_filter(MouseFilter::IGNORE);
        self.base_mut().queue_redraw();
    }

    /// Lays the copy out in this control's box, or around its content when
    /// `fit_content` is set, in which case the content size becomes the minimum size.
    fn compute_frame(&mut self, copy: CopyId, fonts: &UiFonts) -> Option<Result<Frame, String>> {
        let zoom = self.zoom;
        let size = self.base().get_size() / zoom;
        let mut measurer = Measurer { fonts, paragraph: self.paragraph.clone(), zoom, measured: &mut self.measured };
        let mut result = if self.fit_content {
            with_host(|host| host.frame_fit(copy, &mut measurer))
        } else {
            with_host(|host| host.frame(copy, (size.x, size.y), &mut measurer))
        };
        if let Some(Ok(frame)) = &mut result {
            frame.scale(zoom);
        }
        if self.fit_content {
            if let Some(Ok(frame)) = &result {
                let wanted = Vector2::new(frame.size.0, frame.size.1);
                if self.base().get_custom_minimum_size() != wanted {
                    self.base_mut().set_custom_minimum_size(wanted);
                }
            }
        }
        result
    }

    fn finish_load(&mut self, name: &GString, result: Option<Result<CopyId, String>>) -> GString {
        if let Some(previous) = self.copy.take() {
            if self.owns {
                with_host(|host| host.unload(previous));
            }
        }
        self.owns = true;
        self.base_mut().queue_redraw();
        match result {
            Some(Ok(copy)) => {
                self.copy = Some(copy);
                self.draw_labels = [format!("ModView.{name}.layout"), format!("ModView.{name}.paint")];
                self.error.clear();
                GString::new()
            }
            Some(Err(error)) => {
                self.error = error.clone();
                GString::from(&error)
            }
            None => GString::from("the mod host is not set up"),
        }
    }

    fn resolve(&self, path: &str) -> String {
        if path.starts_with("res://") || path.starts_with("user://") || path.starts_with('/') {
            return path.to_owned();
        }
        for root in &self.roots {
            let candidate = format!("{}/{}", root.trim_end_matches('/'), path);
            if FileAccess::file_exists(&GString::from(&candidate)) || ResourceLoader::singleton().exists(&GString::from(&candidate)) {
                return candidate;
            }
        }
        path.to_owned()
    }

    /// Device pixels per layout unit where this view draws: its canvas
    /// transform (pane zoom, readable scaling) times its viewport's pixel
    /// stretch. At least 2 (HiDPI), rounded up to a power of two so zooming
    /// re-rasterizes in a few steps rather than on every frame.
    fn raster_density(&self) -> f32 {
        let base = self.base();
        let mut scale = base.get_global_transform_with_canvas().scale().abs();
        if let Some(viewport) = base.get_viewport() {
            scale *= viewport.get_final_transform().scale().abs();
        }
        let density = scale.x.max(scale.y);
        if !density.is_finite() || density <= 0.0 { return 2.0; }
        density.max(2.0).log2().ceil().exp2().min(16.0)
    }

    fn texture(&mut self, path: &str, px: f32, tinted: bool, grayscale: bool) -> Option<Gd<Texture2D>> {
        let pixels = (px * self.raster_density()).max(1.0);
        let source = self.source_texture(path, pixels, tinted)?;
        if !grayscale { return Some(source); }
        let key = format!("grayscale:{}", source.instance_id());
        if let Some(texture) = self.textures.get(&key) { return Some(texture.clone()); }
        // Keep the live artwork intact: offline copies share only a cached
        // desaturated texture, including PNGs and multicolour inline SVGs.
        let mut image = source.get_image()?.duplicate()?.try_cast::<Image>().ok()?;
        if image.is_compressed() && image.decompress() != godot::global::Error::OK { return None; }
        image.adjust_bcs(1.0, 1.0, 0.0);
        let texture: Gd<Texture2D> = ImageTexture::create_from_image(&image)?.upcast();
        self.textures.insert(key, texture.clone());
        Some(texture)
    }

    /// `pixels`: the raster's larger side, in device pixels.
    fn source_texture(&mut self, path: &str, pixels: f32, tinted: bool) -> Option<Gd<Texture2D>> {
        let key = format!("{path}@{}", pixels.round());
        if let Some(texture) = self.textures.get(&key) {
            return Some(texture.clone());
        }
        let mut texture: Option<Gd<Texture2D>> = None;
        // Inline artwork: `svg("<svg …>…</svg>")`, as a graph node's manifest
        // icon arrives. Its own width/height are replaced so it rasterizes at
        // the drawn device size, as NodeIcon.gd does for native badges.
        if path.trim_start().starts_with("<svg") {
            let sized = size_inline_svg(path, pixels);
            let mut image = Image::new_gd();
            if image.load_svg_from_string(&GString::from(&sized)) == godot::global::Error::OK {
                texture = ImageTexture::create_from_image(&image).map(|t| t.upcast());
            }
            if let Some(texture) = &texture {
                self.textures.insert(key, texture.clone());
            } else {
                godot_warn!("mods: cannot rasterize inline svg");
            }
            return texture;
        }
        let resolved = self.resolve(path);
        let resolved_g = GString::from(&resolved);
        if resolved.ends_with(".svg") {
            // Rasterize at the drawn device size, scaled from the artwork's
            // own size: Lucide is 24 units, Font Awesome 512.
            let source = if FileAccess::file_exists(&resolved_g) { FileAccess::get_file_as_string(&resolved_g).to_string() } else { String::new() };
            if !source.is_empty() {
                // Tinting multiplies the rasterized pixels, so the artwork has to
                // be white: `currentColor` (which the rasterizer paints black)
                // becomes white here, as a CSS `color: white` would make it.
                let source = source.replace("currentColor", "#ffffff");
                let mut image = Image::new_gd();
                let scale = (pixels / svg_intrinsic_size(&source)).max(0.01);
                if image.load_svg_from_string_ex(&GString::from(&source)).scale(scale).done() == godot::global::Error::OK {
                    texture = ImageTexture::create_from_image(&image).map(|t| t.upcast());
                }
            }
        } else if FileAccess::file_exists(&resolved_g) && !resolved.starts_with("res://") {
            let bytes = FileAccess::get_file_as_bytes(&resolved_g);
            let mut image = Image::new_gd();
            if image.load_png_from_buffer(&bytes) == godot::global::Error::OK {
                texture = ImageTexture::create_from_image(&image).map(|t| t.upcast());
            }
        }
        if texture.is_none() && ResourceLoader::singleton().exists(&resolved_g) {
            texture = ResourceLoader::singleton().load(&resolved_g).and_then(|r| r.try_cast::<Texture2D>().ok());
        }
        if texture.is_none() {
            godot_warn!("mods: cannot load {} ({})", path, if tinted { "svg" } else { "image" });
        }
        if let Some(texture) = &texture {
            self.textures.insert(key, texture.clone());
        }
        texture
    }

    fn clear_paint_items(&mut self) {
        self.spinners.clear();
        self.animated_text = false;
        let mut rs = RenderingServer::singleton();
        for item in self.items.drain(..).rev() {
            rs.free_rid(item);
        }
    }

    /// Use unique sibling indices so overlapping commands keep their draw-list order.
    fn paint_child(&mut self, rs: &mut Gd<RenderingServer>, parent: Rid) -> Rid {
        let item = rs.canvas_item_create();
        rs.canvas_item_set_parent(item, parent);
        rs.canvas_item_set_draw_index(item, self.items.len() as i32);
        self.items.push(item);
        item
    }

    fn paint(&mut self, frame: &Frame, fonts: &UiFonts) {
        let mut rs = RenderingServer::singleton();
        let root = self.base().get_canvas_item();
        let mut stack = vec![root];
        let mut current = root;
        let now = Time::singleton().get_ticks_msec() as f64;
        let mut fill = StyleBoxFlat::new_gd();
        fill.set_anti_aliased(true);
        fill.set_corner_detail(8);
        let mut stroke = StyleBoxFlat::new_gd();
        stroke.set_anti_aliased(true);
        stroke.set_corner_detail(8);
        stroke.set_draw_center(false);
        for draw in &frame.draws {
            match draw {
                Draw::Rect { rect, color, radius } => {
                    let r = rect_of(*rect);
                    if radius.iter().all(|v| *v <= 0.0) {
                        rs.canvas_item_add_rect(current, r, color_of(*color));
                    } else if let Some((center, half)) = circle_of(r, radius) {
                        rs.canvas_item_add_circle_ex(current, center, half, color_of(*color)).antialiased(true).done();
                    } else {
                        fill.set_bg_color(color_of(*color));
                        let limit = (r.size.x.min(r.size.y) / 2.0).max(0.0);
                        set_corners(&mut fill, radius, limit);
                        fill.set_border_width_all(0);
                        fill.draw(current, r);
                    }
                }
                Draw::Border { rect, width, color, radius } => {
                    let r = rect_of(*rect);
                    // Layout rounds each edge to whole pixels, so one 1.5 px
                    // border arrives as 2 px on one side and 1 px on the
                    // other.
                    //
                    // Sides within a pixel of each other are one stroke; their
                    // mean restores the width.
                    let mean = width.iter().sum::<f32>() / 4.0;
                    let uniform = mean > 0.0 && width.iter().all(|w| (*w - mean).abs() <= 0.5);
                    if let Some((center, half)) = circle_of(r, radius).filter(|_| uniform) {
                        // Stroke centred on the ring, inside the box, at its exact width.
                        let stroke_width = mean.min(half);
                        let points = ring_points(center, half - stroke_width / 2.0);
                        let colors = PackedColorArray::from(&[color_of(*color)][..]);
                        rs.canvas_item_add_polyline_ex(current, &points, &colors).width(stroke_width).antialiased(true).done();
                        continue;
                    }
                    stroke.set_border_color(color_of(*color));
                    stroke.set_border_width(Side::TOP, width[0].round() as i32);
                    stroke.set_border_width(Side::RIGHT, width[1].round() as i32);
                    stroke.set_border_width(Side::BOTTOM, width[2].round() as i32);
                    stroke.set_border_width(Side::LEFT, width[3].round() as i32);
                    let limit = (r.size.x.min(r.size.y) / 2.0).max(0.0);
                    set_corners(&mut stroke, radius, limit);
                    stroke.draw(current, r);
                }
                Draw::Text { rect, text, font, color, truncate, nowrap, align, frames, highlight, .. } => {
                    let shown: &str = match frames {
                        Some((list, step)) if !list.is_empty() => {
                            let index = ((now / f64::from(*step)) as usize) % list.len();
                            &list[index]
                        }
                        _ => text,
                    };
                    // Godot retains the glyphs. Position, tint and highlights are applied at draw time.
                    let key = (LabelKey::new(shown, font.size.round(), font.weight, rect.w), *truncate, *nowrap, *align as u8);
                    let paragraph = if let Some(line) = self.labels.get(&key) {
                        line.clone()
                    } else {
                        let mut line = TextParagraph::new_gd();
                        line.set_width(rect.w.max(0.0));
                        line.set_text_overrun_behavior(if *truncate { OverrunBehavior::TRIM_ELLIPSIS } else { OverrunBehavior::NO_TRIMMING });
                        // Layout measured a single line for nowrap text; painting must not
                        // wrap it into several, or the extra lines spill over the neighbours.
                        line.set_break_flags(if *nowrap { LineBreakFlag::NONE } else { LineBreakFlag::WORD_BOUND | LineBreakFlag::MANDATORY });
                        line.set_max_lines_visible(if *nowrap { 1 } else { -1 });
                        line.set_alignment(match align {
                            TextAlign::Left => HorizontalAlignment::LEFT,
                            TextAlign::Center => HorizontalAlignment::CENTER,
                            TextAlign::Right => HorizontalAlignment::RIGHT,
                        });
                        line.add_string(&GString::from(shown), fonts.for_spec(font), font.size.round() as i32);
                        self.labels.insert(key, line.clone(), shown.len());
                        line
                    };
                    let at = Vector2::new(rect.x, rect.y);
                    match highlight {
                        Some((indices, mark)) if paragraph.get_line_count() == 1 => {
                            draw_highlighted_line(&paragraph, current, at, *align, color_of(*color), indices, color_of(*mark));
                        }
                        _ => {
                            paragraph.draw_ex(current, at).color(color_of(*color)).done();
                        }
                    }
                }
                Draw::Svg { rect, path, color, spin_ms, grayscale } => {
                    let r = rect_of(*rect);
                    let Some(texture) = self.texture(path, rect.w.max(rect.h), true, *grayscale) else { continue };
                    if let Some(period_ms) = spin_ms.filter(|period| *period != 0.0) {
                        let parent = *stack.last().unwrap();
                        let item = self.paint_child(&mut rs, parent);
                        let spinner = Spinner { item, center: r.position + r.size / 2.0, period_ms };
                        rs.canvas_item_set_transform(item, spinner.transform(now));
                        rs.canvas_item_add_texture_rect_ex(item, Rect2::new(-r.size / 2.0, r.size), texture.get_rid()).modulate(color_of(*color)).done();
                        self.spinners.push(spinner);
                        // Commands after the spinner must draw above it, inside the same clip.
                        current = self.paint_child(&mut rs, parent);
                    } else {
                        rs.canvas_item_add_texture_rect_ex(current, r, texture.get_rid()).modulate(color_of(*color)).done();
                    }
                }
                Draw::Image { rect, path, opacity, grayscale } => {
                    let r = rect_of(*rect);
                    let Some(texture) = self.texture(path, rect.w.max(rect.h), false, *grayscale) else { continue };
                    rs.canvas_item_add_texture_rect_ex(current, r, texture.get_rid()).modulate(Color::from_rgba(1.0, 1.0, 1.0, *opacity)).done();
                }
                Draw::Clip { rect } => {
                    // Clip a canvas item's children to the item's drawn rectangle.
                    // Give the clip item one invisible draw command for the clip bounds,
                    // then put the content in a child item.
                    let clip = self.paint_child(&mut rs, *stack.last().unwrap());
                    rs.canvas_item_set_clip(clip, true);
                    rs.canvas_item_add_rect(clip, rect_of(*rect), Color::from_rgba(0.0, 0.0, 0.0, 0.0));
                    stack.push(clip);
                    current = self.paint_child(&mut rs, clip);
                }
                Draw::Unclip => {
                    stack.pop();
                    current = self.paint_child(&mut rs, *stack.last().unwrap());
                }
                Draw::Scrollbar { track: _, thumb, color } => {
                    fill.set_bg_color(color_of(*color));
                    fill.set_corner_radius_all(2);
                    fill.set_border_width_all(0);
                    fill.draw(current, rect_of(*thumb));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repositioned_spinner_keeps_its_clock_phase() {
        let mut spinner = Spinner { item: Rid::Invalid, center: Vector2::new(52.0, 34.0), period_ms: 2000.0 };
        let right_edge = Vector2::new(6.0, 0.0);
        assert_eq!(spinner.transform(0.0) * right_edge, spinner.center + right_edge);
        for (center_y, now_ms) in [(34.0, 500.0), (14.0, 2500.0)] {
            spinner.center.y = center_y;
            let transform = spinner.transform(now_ms);
            assert_eq!(transform * Vector2::ZERO, spinner.center);
            assert!((transform * right_edge).distance_to(spinner.center + Vector2::new(0.0, 6.0)) < 1e-5);
        }
    }

    #[test]
    fn rasterizing_scales_from_the_artworks_own_size() {
        assert_eq!(svg_intrinsic_size(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" stroke-width="2">"#), 24.0);
        assert_eq!(svg_intrinsic_size(r#"<svg width="512" height="512" viewBox="0 0 512 512"><path/></svg>"#), 512.0);
        assert_eq!(svg_intrinsic_size(r#"<svg viewBox="0 0 640 480"><path/></svg>"#), 640.0);
        assert_eq!(svg_intrinsic_size(r#"<svg stroke-width="2"><path/></svg>"#), 24.0, "stroke-width is not the width");
        assert_eq!(svg_intrinsic_size("not svg"), 24.0);
    }
}
