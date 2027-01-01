//! Terminal-local effects are computed in logical pixels and follow the pane's projection.
use super::*;
use graffitty_client_config::config::{ParticlePreset, Settings};
use graffitty_scene_core::effects::{Cursor, Quad, Trail, TrailConfig, TrailStyle};
use std::time::Instant;
use graffitty_client_config::config::TrailStyle as ConfigTrailStyle;

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = view, no_json)]
pub(super) struct CursorTrailMode(pub Option<ConfigTrailStyle>);

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = view, no_json)]
pub(super) struct SetEffectsProfile(pub String);

/// The scene renderer consumes full-length hex. Client settings also accept
/// short hex and the transparent color named `none`.
fn trail_color(color: &graffitty_client_config::config::Color) -> String {
    let text = color.as_str();
    if text == "none" { return "#00000000".into(); }
    if matches!(text.len(), 4 | 5) {
        let mut expanded = String::from("#");
        for digit in text[1..].chars() {
            expanded.push(digit);
            expanded.push(digit);
        }
        return expanded;
    }
    text.to_owned()
}

impl Desktop {
    /// SettleEffects (the typing group): pane zoom, the typing camera and the
    /// sheet's wave return to rest now; the next key starts them again.
    pub(super) fn settle_typing_effects(&mut self) {
        let mut expire = control::Expire::default();
        self.decorations.gate.settle(&control::resolve(Some(&["typing".into()]), None), &mut expire);
        self.expire_effect_triggers(expire);
    }

    /// TerminalHost._expire_effect_triggers: a settle or hold that covers
    /// pane zoom or the whole typing group ends that activity now.
    fn expire_effect_triggers(&mut self, expire: control::Expire) {
        if expire.pane_zoom {
            self.typing_pane.cancel();
        }
        if expire.typing {
            self.adaptive.cancel_typing();
            self.decorations.cancel_typing();
        }
    }

    pub(super) fn sync_effect_profile(&mut self) {
        // Mirror EffectProfiles.apply: `profile = "off"` holds every effect in the
        // gate so weights ease out over `leave_duration` instead of snapping.
        let profile_off = self.settings.settings.effects.as_ref().and_then(|e| e.profile.as_deref()) == Some("off");
        let profile_expire = self.decorations.sync_profile_off_hold(profile_off);
        self.expire_effect_triggers(profile_expire);
    }

    /// refresh_app_context and EffectControl.advance, each frame: the focused
    /// pane's effect holds and `[[rules]]` reach the gate, and every effect's
    /// weight eases toward it.
    pub(super) fn sync_effect_context(&mut self, window: &mut Window) {
        let meta = self.pane.filter(|id| *id < pane_id::CHROMIUM_BASE).and_then(|id| self.metadata.get(&id));
        let context = control::AppContext::new(
            self.pane.map(pane_id::address).unwrap_or_default(),
            meta.map_or(&Value::Null, |m| &m["app"]),
        );
        let holds = meta.map_or(&Value::Null, |m| &m["effect_holds"]);
        let expire = self.decorations.gate.update(self.settings.rules.as_deref().unwrap_or_default(), context, holds);
        self.expire_effect_triggers(expire);
        self.sync_effect_profile();
        let settings = &self.settings.settings;
        let behavior = settings.effects.as_ref().and_then(|e| e.behavior.as_ref());
        let enter = behavior.and_then(|b| b.enter_duration).unwrap_or(0.8) as f32;
        let leave = behavior.and_then(|b| b.leave_duration).unwrap_or(2.5) as f32;
        if self.decorations.gate.advance(Instant::now(), enter, leave, |name| allowed(settings, name)) {
            window.request_animation_frame();
        }
    }

    /// Flat 3D spark depth of field for this frame. Sparks bake it as the
    /// panes advance them, before `flat_wall` advances the lens, so pass
    /// `Desktop::preview_flat_lens`: the lens the wall draws this frame.
    pub(super) fn sync_spark_lens(&mut self, window: &Window, dock_shift: graffitty_scene_core::glam::Vec2) {
        self.decorations.spark_lens = if self.terminal_world().has_3d_wall() && self.effect_allows("camera.dof") {
            let vp = window.viewport_size();
            let canvas = [f32::from(vp.width), f32::from(vp.height) - self.chrome_height()];
            spark_lens(self.preview_flat_lens(window, dock_shift), canvas)
        } else {
            None
        };
    }

    /// The user's switch, the profile, settles and holds all allow `name`.
    pub(super) fn effect_allows(&self, name: &str) -> bool {
        allowed(&self.settings.settings, name)
            && self.decorations.gate.allows(name)
            && self.settings.settings.effects.as_ref().is_none_or(|e| e.profile.as_deref() != Some("off"))
    }

    /// EffectControl.weight: `name` eased on (1) or off (0) over the
    /// behavior's enter and leave durations.
    pub(super) fn effect_weight(&self, name: &str) -> f32 {
        self.decorations.gate.weight(name)
    }

    pub(super) fn select_effects_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let fx = self.settings.settings.effects.get_or_insert_default();
        let profiles = fx.named_profiles();
        if !matches!(name, "off" | "world") && !profiles.contains_key(name) { return }
        fx.select_profile(&mut self.profile_overlay, profiles.get(name));
        fx.profile = Some(name.to_owned());
        if let Some(path) = &cx.global::<commands::RememberedFile>().0
            && let Err(error) = graffitty_client_config::remembered::remember_effects_profile(path, name)
        {
            self.messages.warn(error);
        }
        // EffectProfiles.apply: selecting `"off"` holds every effect so
        // sheet/lens/camera weights ease out smoothly over `leave_duration`;
        // leaving `"off"` releases that hold without snapping state.
        let expire = self.decorations.sync_profile_off_hold(name == "off");
        self.expire_effect_triggers(expire);
        self.sync_view_menu(cx);
        cx.notify();
    }
}

impl CursorTrailMode {
    pub(super) const MENU: [(&'static str, Self); 4] = [
        ("Off", Self(None)),
        ("Smear", Self(Some(ConfigTrailStyle::Smear))),
        ("Blaze", Self(Some(ConfigTrailStyle::Blaze))),
        ("Lightning", Self(Some(ConfigTrailStyle::Lightning))),
    ];

    pub(super) fn current(settings: &Settings) -> Self {
        let trail = settings.effects.as_ref().and_then(|t| t.terminal.as_ref()?.cursor_trail.as_ref());
        if trail.and_then(|t| t.delay_ms) == Some(0) {
            Self(None)
        } else {
            Self(Some(trail.and_then(|t| t.style).unwrap_or(ConfigTrailStyle::Lightning)))
        }
    }
}

fn apply_cursor_trail_mode(
    settings: &mut Settings,
    saved_delay: &mut i64,
    mode: &CursorTrailMode,
) -> graffitty_client_config::config::CursorTrailSection {
    let trail = settings.effects.get_or_insert_default()
        .terminal.get_or_insert_default().cursor_trail.get_or_insert_default();
    let delay = trail.delay_ms.unwrap_or(3);
    if delay > 0 {
        *saved_delay = delay;
    }
    let next_delay = if let Some(style) = mode.0 {
        trail.style = Some(style);
        *saved_delay
    } else {
        0
    };
    trail.delay_ms = Some(next_delay);
    graffitty_client_config::config::CursorTrailSection {
        style: mode.0,
        delay_ms: Some(next_delay),
        ..Default::default()
    }
}

fn remember_cursor_trail(
    path: &std::path::Path,
    trail: graffitty_client_config::config::CursorTrailSection,
) -> Result<(), String> {
    graffitty_client_config::remembered::remember_effect_settings(
        path, None, None, None, None, Some(trail), None, None,
    )
}

impl Desktop {
    pub(super) fn set_cursor_trail(&mut self, mode: &CursorTrailMode, cx: &mut Context<Self>) {
        let remembered = apply_cursor_trail_mode(
            &mut self.settings.settings,
            &mut self.cursor_trail_delay,
            mode,
        );
        if let Some(path) = &cx.global::<commands::RememberedFile>().0
            && let Err(error) = remember_cursor_trail(path, remembered)
        {
            self.messages.warn(error);
        }
        self.refresh_cursor_trail_mode(cx);
        cx.notify();
    }

    pub(super) fn refresh_cursor_trail_mode(&mut self, cx: &mut Context<Self>) {
        self.decorations.trail = Trail::default();
        self.sync_view_menu(cx);
    }
}

fn write_color(mirror: &Mirror, frame: &Frame) -> Option<Rgba> {
    use graffitty_terminal_core::vt::style::StyleColor;
    let style = mirror.vt.cursor_style().ok()?;
    let color = match if style.inverse {
        style.bg_color
    } else {
        style.fg_color
    } {
        StyleColor::Rgb(rgb) => rgb,
        StyleColor::Palette(i) => mirror.vt.color_palette().ok()?.get(i),
        StyleColor::None => {
            return Some(terminal::color(if style.inverse {
                &frame.background
            } else {
                &frame.foreground
            }));
        }
    };
    Some(rgb(u32::from_be_bytes([0, color.r, color.g, color.b])))
}

#[derive(Default)]
pub struct TerminalFx {
    owner: Option<u64>,
    trail: Trail,
    last: Option<Instant>,
    burst: Vec<Spark>,
    fireworks: Vec<fireworks::Particle>,
    firework_frame: Option<Instant>,
    embers: Vec<sparks::Ember>,
    spark_lens: Option<sparks::Lens>,
    tints: tints::Tints,
    pub projection: Option<([f32; 2], f32)>,
    ripple: Ripple,
    splashes: Vec<(Instant, [f32; 2])>,
    seed: u32,
    /// Outlives pane and profile changes.
    pub gate: control::Gate,
    /// Active gate hold for the `"off"` effects profile (`EffectProfiles._release`).
    profile_off_hold: Option<u64>,
}
#[derive(Default)]
struct Ripple {
    last_key: Option<Instant>,
    /// SettleEffects ended the typing trigger: the wave only fades out.
    settled: bool,
    sampled: Option<Instant>,
    weight: f32,
    phase: f32,
}
impl Ripple {
    fn pulse(&mut self, now: Instant, settings: &Settings) {
        self.sample(now, settings);
        self.sampled = Some(now);
        self.last_key = Some(now);
        self.settled = false;
    }

    fn sample(&mut self, now: Instant, settings: &Settings) -> f32 {
        let (Some(key), Some(previous)) = (self.last_key, self.sampled) else {
            return 0.;
        };
        self.sampled = Some(now);
        let effects = settings.effects.as_ref();
        let behavior = effects.and_then(|e| e.behavior.as_ref());
        let sheet = effects.and_then(|e| e.sheet.as_ref());
        let idle = behavior.and_then(|b| b.idle_after).unwrap_or(1.5) as f32;
        let enter = behavior
            .and_then(|b| b.enter_duration)
            .unwrap_or(0.8)
            .max(0.001) as f32;
        let leave = behavior
            .and_then(|b| b.leave_duration)
            .unwrap_or(2.5)
            .max(0.001) as f32;
        let dt = now.duration_since(previous).as_secs_f32();
        let age = if self.settled { f32::INFINITY } else { previous.duration_since(key).as_secs_f32() };
        let rising = (idle - age).clamp(0., dt);
        self.weight += (1. - self.weight) * (1. - (-10. * rising / enter).exp2());
        self.weight *= (-10. * (dt - rising) / leave).exp2();
        let amplitude = self.weight * sheet.and_then(|s| s.ripple).unwrap_or(0.04) as f32;
        if amplitude > 0.01 {
            self.phase += dt * sheet.and_then(|s| s.ripple_speed).unwrap_or(2.5) as f32;
        }
        if age + dt >= idle && self.weight < 0.0001 {
            self.last_key = None;
            self.settled = false;
            self.weight = 0.;
            return 0.;
        }
        amplitude
    }
}
struct Spark {
    start: Instant,
    source: [f32; 2],
    position: [f32; 2],
    velocity: [f32; 2],
    preset: ParticlePreset,
    variation: f32,
    spin: f32,
    gravity: f32,
    unit: f32,
    integrated: f32,
    flicker_seed: u32,
    life: f32,
    size: f32,
    color: Rgba,
    /// The key's burst, whose rendered glyph recolors it (ParticleTints).
    tint_source: Option<u64>,
    /// Per-channel color variation (dots), or the white glint (glitter).
    jitter: [f32; 3],
    glint: f32,
}

/// Deterministic horizontal turbulence for Flames: uniform jitter in `[-45, 45]`
/// px/s².
fn flame_jitter(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    let u = (*seed >> 8) as f32 / 16777216.;
    (u * 2. - 1.) * 45.
}

impl Spark {
    /// Step a Flames particle up to age `t` in 120 Hz substeps:154-170`.
    fn advance_flame(&mut self, t: f32) {
        let mut remaining = (t - self.integrated).clamp(0., 0.25);
        self.integrated = t;
        while remaining > 0. {
            let step = remaining.min(1. / 120.);
            remaining -= step;
            self.velocity[1] += self.gravity * step;
            self.velocity[0] += flame_jitter(&mut self.flicker_seed) * self.unit * step;
            self.position[0] += self.velocity[0] * step;
            self.position[1] += self.velocity[1] * step;
            self.size *= 1. - 0.9 * step;
        }
    }

    /// TerminalParticles2D.varied_color.
    fn varied(&self, tint: Rgba) -> Rgba {
        if self.preset == ParticlePreset::Glitter {
            let lift = |c: f32| c + (1. - c) * self.glint;
            Rgba { r: lift(tint.r), g: lift(tint.g), b: lift(tint.b), a: tint.a }
        } else {
            vary(tint, self.jitter)
        }
    }
}
struct ParticleDot {
    center: [f32; 2],
    diameter: f32,
    color: Rgba,
}

impl ParticleDot {
    fn bounds(&self, pane: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
        let diameter = px(self.diameter * scale);
        let center = pane.origin + point(px(self.center[0] * scale), px(self.center[1] * scale));
        let radius = diameter * 0.5;
        Bounds::new(center - point(radius, radius), size(diameter, diameter))
    }

    /// terminal_particle_light's soft round sprite, 1 − smoothstep(0.15, 1, r),
    /// as nested discs.
    fn draw(&self, pane: Bounds<Pixels>, scale: f32, window: &mut Window) {
        let bounds = self.bounds(pane, scale);
        let center = bounds.center();
        for (fraction, alpha) in soft_layers(self.color.a) {
            let radius = bounds.size.width * 0.5 * fraction;
            let disc = Bounds::new(center - point(radius, radius), size(radius * 2., radius * 2.));
            window.paint_quad(fill(disc, Rgba { a: alpha, ..self.color }).corner_radii(radius));
        }
    }
}

/// Bands of a soft dot, outermost first: (radius fraction, disc alpha) so the
/// stacked discs reach `alpha`·(1 − smoothstep(0.15, 1, r)) at each band's middle.
fn soft_layers(alpha: f32) -> [(f32, f32); 4] {
    let profile = |r: f32| {
        let t = ((r - 0.15) / 0.85).clamp(0., 1.);
        1. - t * t * (3. - 2. * t)
    };
    let mut covered = 0.;
    std::array::from_fn(|k| {
        let outer = 1. - k as f32 * 0.25;
        let target = alpha * profile(outer - 0.125);
        let layer = if covered >= 1. { 0. } else { (1. - (1. - target) / (1. - covered)).max(0.) };
        covered = target.max(covered);
        (outer, layer)
    })
}

/// TerminalParticles2D's color jitter for dots, fireworks and flames: each
/// channel scaled by 0.8–1.15.
fn jitter(mut random: impl FnMut() -> f32) -> [f32; 3] {
    std::array::from_fn(|_| 0.8 + 0.35 * random())
}

/// TerminalParticles2D.varied_color with a particle's jitter.
fn vary(tint: Rgba, jitter: [f32; 3]) -> Rgba {
    Rgba { r: (tint.r * jitter[0]).clamp(0., 1.), g: (tint.g * jitter[1]).clamp(0., 1.), b: (tint.b * jitter[2]).clamp(0., 1.), a: tint.a }
}

#[derive(Default)]
pub struct Paint {
    lightning: Option<Lightning>,
    quads: Vec<Quad>,
    particle_dots: Vec<ParticleDot>,
    glitter: Vec<ParticleDot>,
    sparks: Vec<sparks::Instance>,
    wave: Option<SheetWave>,
    pub active: bool,
}
#[derive(Clone, Copy)]
#[repr(C)]
struct Lightning {
    centers: [f32; 4],
    cursor: [f32; 2],
    seed: f32,
    age: f32,
    shape: [f32; 4],
    live_rect: [f32; 4],
    core: [f32; 4],
    glow: [f32; 4],
}

struct SheetWave {
    center: [f32; 2],
    source: [f32; 2],
    phase: f32,
    amplitude: f32,
    wavelength: f32,
    falloff: f32,
    // Source, radius travelled, decayed amplitude in degrees.
    rings: Vec<([f32; 2], f32, f32)>,
}
/// The focused cursor's drawn size and horizontal shift, as terminal.rs
/// paints it: a configured shape wins, a beam or underline is the font's
/// underline thickness unless set, and a beam straddles the cell's left
/// edge.
fn rendered_cursor(frame: &Frame, settings: &Settings, cell: [f32; 2], underline_thickness: f32) -> ([f32; 2], f32) {
    let (look, _) = terminal::Look::new(settings.terminal.as_ref());
    let style = look.shape.unwrap_or(frame.cursor_style);
    let wide = match frame.cursor.as_slice() {
        [x, y] => frame.lines.get(*y as usize).and_then(|row| row.iter().find(|c| c.0 == *x)).map_or(1., |c| f32::from(c.1)),
        _ => 1.,
    };
    let width = cell[0] * wide;
    let thick = |set: f32| if set > 0. { set } else { underline_thickness.round() }.max(1.);
    match style {
        _ if style >= 7 => ([width, cell[1]], 0.),
        3 | 4 => ([width, thick(look.underline).min(cell[1])], 0.),
        5 | 6 => {
            let beam = thick(look.beam);
            ([beam, cell[1]], -((beam + 1.) / 2.).floor())
        }
        _ => ([width, cell[1]], 0.),
    }
}

pub(super) fn allowed(cfg: &Settings, name: &str) -> bool {
    cfg.effects.as_ref().is_none_or(|e| {
        !e.disabled
            .as_ref()
            .is_some_and(|list| list.iter().any(|s| s == name))
    })
}
impl TerminalFx {
    /// ParticleTints every 50 ms: in-flight particles take their glyph's color.
    fn refresh_tints(&mut self, now: Instant, frame: &Frame) {
        let live: Vec<u64> = self.burst.iter().filter_map(|p| p.tint_source)
            .chain(self.fireworks.iter().filter_map(fireworks::Particle::tint_source))
            .chain(self.embers.iter().filter_map(sparks::Ember::tint_source))
            .collect();
        if live.is_empty() || !self.tints.poll(now, &live, frame) {
            return;
        }
        let tints = &self.tints;
        let color = |source| tints.foreground(source).map(terminal::color);
        for p in &mut self.burst {
            if let Some(tint) = color(p.tint_source) {
                p.color = p.varied(tint);
            }
        }
        for p in &mut self.fireworks {
            if let Some(tint) = color(p.tint_source()) {
                p.retint(tint);
            }
        }
        for ember in &mut self.embers {
            if let Some(tint) = color(ember.tint_source()) {
                ember.retint(tint);
            }
        }
    }
    fn allows(&self, settings: &Settings, name: &str) -> bool {
        allowed(settings, name)
            && self.gate.allows(name)
            && settings.effects.as_ref().is_none_or(|e| e.profile.as_deref() != Some("off"))
    }
    /// Install or release the gate hold for `effects.profile == "off"`.
    pub(super) fn sync_profile_off_hold(&mut self, off: bool) -> control::Expire {
        let mut expire = control::Expire::default();
        if off {
            if self.profile_off_hold.is_none() {
                self.profile_off_hold = Some(self.gate.hold(&control::resolve(None, None), &mut expire));
            }
        } else if let Some(id) = self.profile_off_hold.take() {
            self.gate.release(id);
        }
        expire
    }
    fn random(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.seed >> 8) as f32 / 16777216.
    }
    fn select(&mut self, id: u64) {
        if self.owner != Some(id) {
            *self = Self {
                owner: Some(id),
                gate: std::mem::take(&mut self.gate),
                profile_off_hold: self.profile_off_hold,
                spark_lens: self.spark_lens,
                ..Default::default()
            };
        }
    }
    /// SettleEffects: end typing activity now; the next key starts it again.
    pub fn cancel_typing(&mut self) {
        self.ripple.settled = self.ripple.last_key.is_some();
    }

    pub fn pulse(
        &mut self,
        id: u64,
        frame: Option<&Rc<Frame>>,
        cell: [f32; 2],
        settings: &Settings,
        key: Option<char>,
        mirror: Option<&Mirror>,
    ) {
        self.pulse_after(id, frame, cell, settings, key, mirror, 0);
    }

    /// set_preedit burst: at the character an input method is
    /// composing, `advance` cells after the cursor, on every change.
    pub fn pulse_after(
        &mut self,
        id: u64,
        frame: Option<&Rc<Frame>>,
        cell: [f32; 2],
        settings: &Settings,
        key: Option<char>,
        mirror: Option<&Mirror>,
        advance: u16,
    ) {
        // Graffitty bursts at the keystroke's pre-input cursor cell, shown or not.
        // Claude Code and other TUIs hide the terminal cursor and draw their own.
        let at = frame.and_then(|frame| {
            mirror.and_then(|m| m.logical_cursor).or_else(|| match frame.cursor.as_slice() {
                [x, y] => Some([*x, *y]),
                _ => None,
            })
        });
        self.pulse_at(id, frame, cell, settings, key, mirror, at.map(|[x, y]| [x.saturating_add(advance), y]));
    }

    /// A keystroke at grid cell `at` (column, row) before its input: the
    /// gate always pulses, the effects burst there (TerminalEffects._on_keystroke).
    #[allow(clippy::too_many_arguments)]
    pub fn pulse_at(
        &mut self,
        id: u64,
        frame: Option<&Rc<Frame>>,
        cell: [f32; 2],
        settings: &Settings,
        key: Option<char>,
        mirror: Option<&Mirror>,
        at: Option<[u16; 2]>,
    ) {
        self.gate.pulse();
        let (Some(frame), Some([x, y])) = (frame, at) else { return };
        if frame.columns == 0 || y >= frame.rows {
            return;
        }
        let (col, glyph) = graffitty_scene_core::effects::burst_source(x, key, |col| {
            frame.lines.get(y as usize)?.iter()
                .find(|c| c.0 <= col && col < c.0.saturating_add(c.1))
                .map(|c| (c.0, c))
        });
        let col = col.min(frame.columns - 1);
        self.select(id);
        let now = Instant::now();
        let source = [(col as f32 + 0.5) * cell[0], (y as f32 + 0.5) * cell[1]];
        // The ripple's weight, not its trigger, follows the gate (EffectControl.frame).
        self.ripple.pulse(now, settings);
        if self.allows(settings, "sheet.splash") {
            if self.splashes.len() == 8 {
                self.splashes.remove(0);
            }
            self.splashes.push((now, source));
        }
        if !self.allows(settings, "sparks") {
            return;
        }
        let config = settings
            .effects
            .as_ref()
            .and_then(|t| t.terminal.as_ref()?.typing_particles.as_ref());
        let preset = config
            .and_then(|c| c.preset.as_ref())
            .unwrap_or(&ParticlePreset::Sparks);
        let unit = cell[1] / 26.;
        let tint = glyph.map(|c| terminal::color(&c.3))
            .or_else(|| mirror.and_then(|m| write_color(m, frame)))
            .unwrap_or_else(|| terminal::color(&frame.foreground));
        // Flames keep their own color.
        let tint_source = (*preset != ParticlePreset::Flames).then(|| self.tints.add([col as usize, y as usize], key)).flatten();
        if matches!(preset, ParticlePreset::Sparks) {
            if self.seed == 0 {
                self.seed = uuid::Uuid::new_v4().as_u128() as u32;
            }
            let count = config.and_then(|c| c.amount).unwrap_or(6).max(1) as usize;
            let scale = config.and_then(|c| c.scale).unwrap_or(1.).max(0.01) as f32;
            // Sparks fly in pane coordinates. `take_world_light` puts them on the
            // world overlay, where pane bounds never clip them.
            for _ in 0..count.min(2048usize.saturating_sub(self.embers.len())) {
                let ember = sparks::Ember::new(
                    now,
                    source,
                    tint_source,
                    unit,
                    scale,
                    tint,
                    || self.random(),
                );
                self.embers.push(ember);
            }
            return;
        }
        let (angle, spread, slow, fast, gravity) = match preset {
            ParticlePreset::None | ParticlePreset::Sparks => return,
            ParticlePreset::Dots => (0., 360., 60., 260., 620.),
            ParticlePreset::Fireworks => {
                let count = config.and_then(|p| p.amount).unwrap_or(6).clamp(1, 2048) as usize;
                let scale = config.and_then(|p| p.scale).unwrap_or(1.) as f32;
                self.launch_fireworks(now, source, unit, scale, tint, count, tint_source);
                return;
            }
            ParticlePreset::Flames => (90., 37., 60., 155., -40.),
            ParticlePreset::Glitter => (0., 360., 40., 130., 0.),
        };
        for _ in
            0..(config.and_then(|c| c.amount).unwrap_or(6) as usize).min(2048 - self.burst.len())
        {
            let a = (angle + (self.random() - 0.5) * spread).to_radians();
            let speed = (slow + (fast - slow) * self.random()) * unit;
            let mut jitter = [1.; 3];
            let mut glint = 0.;
            let (source, color, size, life) = if *preset == ParticlePreset::Flames {
                let offset = [(self.random() - 0.5) * 10. * unit, (self.random() - 0.5) * 10. * unit];
                let mut flame = rgb(0xffbf14);
                flame.r *= (0.8 + 0.35 * self.random()).min(1.);
                flame.g *= 0.8 + 0.35 * self.random();
                flame.b *= 0.8 + 0.35 * self.random();
                ([source[0] + offset[0], source[1] + offset[1]], flame,
                    4. + 4. * self.random(), 0.45 + 0.55 * self.random())
            } else if *preset == ParticlePreset::Dots {
                // PROFILES["dots"]: ±3 px origin jitter, size 2–5, life 0.35–0.9.
                let offset = [(2. * self.random() - 1.) * 3. * unit, (2. * self.random() - 1.) * 3. * unit];
                jitter = self::jitter(|| self.random());
                ([source[0] + offset[0], source[1] + offset[1]], vary(tint, jitter),
                    2. + 3. * self.random(), 0.35 + 0.55 * self.random())
            } else {
                glint = 0.0875 + self.random() * 0.1625;
                let color = Rgba {
                    r: tint.r + (1. - tint.r) * glint,
                    g: tint.g + (1. - tint.g) * glint,
                    b: tint.b + (1. - tint.b) * glint,
                    a: tint.a,
                };
                (source, color, 1.5 + 2. * self.random(), 0.6 + 0.7 * self.random())
            };
            let variation = self.random();
            let spin = if *preset == ParticlePreset::Glitter {
                (2. * self.random() - 1.) * std::f32::consts::TAU
            } else { 0. };
            let _ = self.random();
            let flicker_seed = self.seed.max(1);
            self.burst.push(Spark {
                start: now,
                source,
                position: source,
                velocity: [a.cos() * speed, -a.sin() * speed],
                preset: *preset,
                variation,
                spin,
                gravity: gravity * unit,
                unit,
                integrated: 0.,
                flicker_seed,
                life,
                size: size * unit * config.and_then(|c| c.scale).unwrap_or(1.) as f32,
                color,
                tint_source,
                jitter,
                glint,
            });
        }
    }
    pub fn frame(
        &mut self,
        id: u64,
        frame: &Frame,
        cell: [f32; 2],
        sheet_rect: [f32; 4],
        settings: &Settings,
        // The font's underline thickness (the pane's font_metrics), for beam and underline cursors.
        underline_thickness: f32,
    ) -> Paint {
        self.select(id);
        let now = Instant::now();
        let previous = self.last.replace(now);
        let dt = previous.map_or(0., |t| now.duration_since(t).as_secs_f32());
        let mut paint = Paint::default();
        {
            let emit_trail = self.allows(settings, "cursor_trail");
            let t = settings
                .effects
                .as_ref()
                .and_then(|t| t.terminal.as_ref()?.cursor_trail.as_ref());
            let mut cfg = TrailConfig {
                style: TrailStyle::Lightning,
                delay_ms: 3,
                ..Default::default()
            };
            cfg.lightning.duration_ms = Some(140);
            if let Some(t) = t {
                if let Some(style) = &t.style {
                    cfg.style = serde_json::from_value(json!(style)).unwrap_or(cfg.style);
                }
                if let Some(ms) = t.delay_ms {
                    cfg.delay_ms = ms as u32;
                }
                if let Some(d) = t.decay {
                    cfg.decay = d.map(|x| x as f32);
                }
                if let Some(v) = t.start_threshold {
                    cfg.threshold = v.map(|x| x as f32);
                }
                if let Some(v) = &t.blaze {
                    cfg.blaze.duration_ms = v.duration.map(TrailConfig::style_duration_ms);
                    if let Some(c) = &v.color {
                        cfg.blaze.color = trail_color(c);
                    }
                    if let Some(c) = &v.accent_color {
                        cfg.blaze.accent_color = trail_color(c);
                    }
                }
                if let Some(v) = &t.lightning {
                    if let Some(s) = v.duration {
                        cfg.lightning.duration_ms = Some(TrailConfig::style_duration_ms(s));
                    }
                    if let Some(c) = &v.color {
                        cfg.lightning.color = trail_color(c);
                    }
                    if let Some(c) = &v.glow_color {
                        cfg.lightning.glow_color = trail_color(c);
                    }
                    if let Some(n) = v.core_width {
                        cfg.lightning.core_width = TrailConfig::lightning_width(n);
                    }
                    if let Some(n) = v.glow_width {
                        cfg.lightning.glow_width = TrailConfig::lightning_width(n);
                    }
                    if let Some(n) = v.jaggedness {
                        cfg.lightning.jaggedness = TrailConfig::lightning_jaggedness(n);
                    }
                }
                if let Some(c) = t.smear.as_ref().and_then(|s| s.color.as_ref()) {
                    cfg.color = trail_color(c);
                }
            }
            let cursor = match frame.cursor.as_slice() {
                [x, y] => {
                    let ink = terminal::caret_color(frame);
                    let (size, shift) = rendered_cursor(frame, settings, cell, underline_thickness);
                    Some(Cursor {
                        owner: id,
                        grid: [frame.columns, frame.rows],
                        position: [*x, *y],
                        cell,
                        size,
                        center: [
                            *x as f32 * cell[0] + shift + size[0] / 2.,
                            (*y as f32 + 1.) * cell[1] - size[1] / 2.,
                        ],
                        color: [ink.r, ink.g, ink.b, ink.a],
                    })
                }
                _ => None,
            };
            if cfg.style == TrailStyle::Lightning {
                paint.lightning = self.trail.update_lightning(&cfg, cursor, dt, emit_trail).map(|(old, new, seed, age)| {
                    let live = cursor.unwrap_or(new);
                    let rgb = |value: &str| Rgba::try_from(value)
                        .map(|color| [color.r, color.g, color.b, color.a]).unwrap_or([1.; 4]);
                    Lightning {
                        centers: [old.center[0], old.center[1], new.center[0], new.center[1]],
                        cursor: new.size,
                        seed: seed as f32 * 0.013,
                        age,
                        shape: [cfg.lightning.jaggedness, cfg.lightning.core_width, cfg.lightning.glow_width, 0.],
                        live_rect: [live.center[0], live.center[1], live.size[0], live.size[1]],
                        core: rgb(&cfg.lightning.color),
                        glow: rgb(&cfg.lightning.glow_color),
                    }
                });
            } else {
                paint.quads = self.trail.update(&cfg, cursor, dt, emit_trail);
            }
            paint.active = self.trail.needs_frame();
        }
        self.refresh_tints(now, frame);
        self.paint_fireworks(now, &mut paint);
        self.burst.retain_mut(|p| {
            // Bound age as well as motion, even on the first draw after emission.
            let from = previous.unwrap_or(p.start).max(p.start);
            p.start += now.duration_since(from).saturating_sub(std::time::Duration::from_millis(250));
            now.duration_since(p.start).as_secs_f32() < p.life
        });
        for p in &mut self.burst {
            let t = now.duration_since(p.start).as_secs_f32();
            if p.preset == ParticlePreset::Glitter {
                // Integrate velocity after drag, as in the 120 Hz Graffitty particle
                // steps.
                let steps = (t * 120.).floor();
                let remainder = t - steps / 120.;
                let decay = 0.99_f32.powf(steps);
                let travel = 0.99 * (1. - decay) / 1.2 + remainder * decay * (1. - 1.2 * remainder);
                let phase = p.variation * std::f32::consts::TAU + p.spin * t;
                let mut color = p.color;
                color.a *= (1. - t / p.life) * (0.65 + 0.35 * (3. * phase).sin());
                paint.glitter.push(ParticleDot {
                    center: [p.source[0] + p.velocity[0] * travel, p.source[1] + p.velocity[1] * travel],
                    diameter: p.size,
                    color,
                });
                continue;
            }
            let age = t / p.life;
            let mut color = p.color;
            let (center, diameter) = if p.preset == ParticlePreset::Flames {
                p.advance_flame(t);
                color.r += (1. - color.r) * age;
                color.g *= 1. - age;
                color.b *= 1. - age;
                (p.position, p.size)
            } else {
                // Dots' velocity decays by drag 1.1 while gravity pulls.
                let damping = 1.1;
                let travel = (1. - (-damping * t).exp()) / damping;
                let fall = (t - travel) / damping;
                let x = p.source[0] + p.velocity[0] * travel;
                let y = p.source[1] + p.velocity[1] * travel + p.gravity * fall;
                ([x, y], p.size)
            };
            color.a *= 1. - age;
            paint.particle_dots.push(ParticleDot { center, diameter, color });
        }
        let (spark_lens, zoom) = (self.spark_lens, self.projection.map_or(1., |(_, zoom)| zoom));
        self.embers.retain_mut(|ember| {
            if let Some(instance) = ember.advance(now, spark_lens, zoom) {
                paint.sparks.push(instance);
                true
            } else {
                false
            }
        });
        paint.active |= !paint.sparks.is_empty();
        let sheet = settings.effects.as_ref().and_then(|e| e.sheet.as_ref());
        let splash = settings.effects.as_ref().and_then(|e| e.splash.as_ref());
        let life = splash.and_then(|s| s.life).unwrap_or(0.45).max(0.001) as f32;
        self.splashes
            .retain(|(start, _)| start.elapsed().as_secs_f32() < life);
        let amplitude = self.ripple.sample(now, settings) * self.gate.weight("sheet.ripple");
        if (self.ripple.last_key.is_some() && self.gate.weight("sheet.ripple") > 0.) || !self.splashes.is_empty() {
            let [left, top, width, height] = sheet_rect;
            let side = width.min(height).max(1.);
            let speed = splash.and_then(|s| s.speed).unwrap_or(300.) as f32;
            let strength = splash.and_then(|s| s.scale).unwrap_or(0.2) as f32;
            paint.wave = Some(SheetWave {
                center: [left + width * 0.5, top + height * 0.5],
                source: match frame.cursor.as_slice() {
                    [x, y] => [*x as f32 * cell[0], (*y as f32 + 1.) * cell[1]],
                    _ => [left + width * 0.5, top + height * 0.5],
                },
                phase: self.ripple.phase,
                amplitude,
                wavelength: (side * sheet.and_then(|s| s.ripple_wavelength).unwrap_or(0.35) as f32)
                    .max(0.001),
                falloff: (side * sheet.and_then(|s| s.ripple_falloff).unwrap_or(0.3) as f32)
                    .max(1.),
                rings: self
                    .splashes
                    .iter()
                    .map(|(start, pos)| {
                        let age = start.elapsed().as_secs_f32();
                        (
                            *pos,
                            speed * age,
                            (strength * (-3. * age / life).exp()).min(45.),
                        )
                    })
                    .collect(),
            });
        }
        paint.active |= !self.burst.is_empty() || paint.wave.is_some();
        paint
    }
}
/// The typing ripple and splashes warping the whole Flat 2D workspace
/// canvas: other panes, headers, borders and backgrounds bend with
/// the focused terminal.
pub(crate) struct SheetWarp {
    wave: SheetWave,
    /// The focused grid's origin in the window, and its zoom.
    grid: Point<Pixels>,
    scale: f32,
}

/// Wave parameters in canvas-local logical pixels for Flat 3D (`flat_world.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FlatWave {
    pub center: [f32; 2],
    pub cursor: [f32; 2],
    pub amplitude: f32,
    pub phase: f32,
    pub wavelength: f32,
    pub falloff: f32,
    pub rings: [[f32; 4]; 8],
    pub count: u32,
}

impl SheetWarp {
    /// Converts this sheet warp into canvas-local logical pixels relative to `canvas_origin`.
    pub(crate) fn to_flat_wave(&self, canvas_origin: Point<Pixels>) -> FlatWave {
        let scale = self.scale;
        let position = |p: [f32; 2]| {
            [
                f32::from(self.grid.x - canvas_origin.x) + p[0] * scale,
                f32::from(self.grid.y - canvas_origin.y) + p[1] * scale,
            ]
        };
        let mut rings = [[0.; 4]; 8];
        for (slot, &(pos, radius, amplitude)) in rings.iter_mut().zip(&self.wave.rings) {
            let [x, y] = position(pos);
            *slot = [
                x,
                y,
                radius * scale,
                0.375 * amplitude.to_radians().tan() / scale.max(0.001),
            ];
        }
        FlatWave {
            center: position(self.wave.center),
            cursor: position(self.wave.source),
            amplitude: 0.375 * (self.wave.amplitude / scale.max(1.)).to_radians().tan(),
            phase: self.wave.phase,
            wavelength: (self.wave.wavelength * scale).max(0.001),
            falloff: (self.wave.falloff * scale).max(1.),
            rings,
            count: self.wave.rings.len().min(8) as u32,
        }
    }
}

/// World-space light composited over the workspace canvas in linear light:
/// needle sparks and, off native Metal, the focused pane's cursor bolt.
#[derive(Default)]
pub(crate) struct WorldLight {
    sparks: Vec<sparks::Instance>,
    #[cfg(not(native_metal))]
    bolt: Option<WorldBolt>,
}

impl WorldLight {
    fn is_empty(&self) -> bool {
        #[cfg(not(native_metal))]
        let bolt = self.bolt.is_some();
        #[cfg(native_metal)]
        let bolt = false;
        self.sparks.is_empty() && !bolt
    }

    /// Logical bounds `[left, top, right, bottom]` relative to the canvas.
    fn logical_bounds(&self) -> impl Iterator<Item = [f32; 4]> {
        #[cfg(not(native_metal))]
        let bolt = self.bolt.as_ref().map(WorldBolt::bounds);
        #[cfg(native_metal)]
        let bolt = None;
        spark_logical_bounds(&self.sparks).into_iter().chain(bolt)
    }
}

/// The focused pane's cursor bolt: `origin` is the pane's terminal origin in
/// canvas logical pixels and `zoom` its scale (the world projection).
#[cfg(not(native_metal))]
#[derive(Clone, Copy)]
struct WorldBolt {
    bolt: Lightning,
    origin: [f32; 2],
    zoom: f32,
}

#[cfg(not(native_metal))]
impl WorldBolt {
    /// Canvas logical bounds of `bolt_vertex`'s quad.
    fn bounds(&self) -> [f32; 4] {
        let local = bolt_bounds(&self.bolt);
        std::array::from_fn(|i| self.origin[i % 2] + local[i] * self.zoom)
    }
}

/// Pane logical bounds `[left, top, right, bottom]` of `bolt_vertex`'s quad
/// around both ends (`lightning.wgsl`).
#[cfg(not(native_metal))]
fn bolt_bounds(bolt: &Lightning) -> [f32; 4] {
    let [ax, ay, bx, by] = bolt.centers;
    let margin = (bx - ax).hypot(by - ay) * (bolt.shape[0] + 0.1) + bolt.shape[2] * 4. + 4.;
    let pad = bolt.cursor.map(|v| v * 0.5 + margin);
    [ax.min(bx) - pad[0], ay.min(by) - pad[1], ax.max(bx) + pad[0], ay.max(by) + pad[1]]
}

impl Paint {
    /// Moves the wave from the focused terminal to the whole canvas.
    pub fn take_sheet_warp(&mut self, grid: Point<Pixels>, scale: f32) -> Option<SheetWarp> {
        self.wave.take().map(|wave| SheetWarp { wave, grid, scale })
    }

    /// Moves needle sparks, placed by this frame's world `projection`, and off
    /// native Metal the cursor bolt to the workspace canvas pass so they blend over the
    /// rendered panes in linear light instead of as sRGB layers. Native Metal
    /// draws the bolt in the pane's own linear pass (`sheet_filter.rs`).
    pub fn take_world_light(&mut self, projection: Option<([f32; 2], f32)>) -> Option<WorldLight> {
        let mut sparks = std::mem::take(&mut self.sparks);
        if let Some((origin, zoom)) = projection {
            for spark in &mut sparks { spark.project(origin, zoom); }
        }
        let light = WorldLight {
            sparks,
            #[cfg(not(native_metal))]
            bolt: projection.and_then(|(origin, zoom)| {
                self.lightning.take().map(|bolt| WorldBolt { bolt, origin, zoom })
            }),
        };
        (!light.is_empty()).then_some(light)
    }
}

/// The workspace canvas, warped by the focused terminal's wave and/or
/// composited with needle sparks and the cursor bolt in linear light.
pub(crate) fn warp_canvas(
    canvas: AnyElement,
    warp: Option<SheetWarp>,
    light: Option<WorldLight>,
    wall: Option<crate::flat_world::Wall>,
) -> AnyElement {
    let light = light.unwrap_or_default();
    if warp.is_none() && light.is_empty() {
        return canvas;
    }
    WarpedCanvas(canvas, warp, light, None, wall).into_any_element()
}

/// Scenery worlds: [`warp_canvas`] that also shades the sheet's own ink
/// (edge shadow, content gloss) in the same single pass, so the landscape
/// beneath stays untouched. `kept` receives the pre-filter scene for session
/// departures, which need the individual panes.
pub(crate) fn warp_scenery_canvas(
    canvas: AnyElement,
    warp: Option<SheetWarp>,
    light: Option<WorldLight>,
    shade: sheet_shade::SceneryShade,
    kept: crate::flat_world::Snapshot,
) -> AnyElement {
    WarpedCanvas(canvas, warp, light.unwrap_or_default(), Some((shade, kept)), None).into_any_element()
}

struct WarpedCanvas(AnyElement, Option<SheetWarp>, WorldLight, Option<(sheet_shade::SceneryShade, crate::flat_world::Snapshot)>, Option<crate::flat_world::Wall>);

fn spark_logical_bounds(instances: &[sparks::Instance]) -> Option<[f32; 4]> {
    graffitty_scene_core::effects::spark_bounds(instances.iter().map(|instance| {
        (
            [instance.position_velocity[0], instance.position_velocity[1]],
            [instance.position_velocity[2], instance.position_velocity[3]],
            instance.size_age_seed_unit[0],
            sparks::unpack_blur(instance.size_age_seed_unit[2]),
            instance.size_age_seed_unit[3],
        )
    }))
}

impl IntoElement for WarpedCanvas {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for WarpedCanvas {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.0.request_layout(w, cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) {
        self.0.prepaint(w, cx);
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), w: &mut Window, cx: &mut App) {
        let Self(child, warp, light, shade, wall) = self;
        let target = bounds.intersect(&w.content_mask().bounds);
        if target.is_empty() {
            return child.paint(w, cx);
        }
        // Skip the offscreen pass when there is no wave, no shade and no light reaches the visible target.
        if warp.is_none() && shade.is_none() {
            let visible = light.logical_bounds().any(|b| {
                let extent = Bounds::from_corners(
                    bounds.origin + point(px(b[0].floor()), px(b[1].floor())),
                    bounds.origin + point(px(b[2].ceil()), px(b[3].ceil())),
                );
                !extent.intersect(&target).is_empty()
            });
            if !visible {
                return child.paint(w, cx);
            }
        }
        let backing = w.scale_factor();
        let (wave, grid, scale) = match warp {
            Some(warp) => (Some(&warp.wave), Bounds::new(warp.grid, bounds.size), warp.scale),
            None => (None, bounds, 1.),
        };
        let mut uniforms = sheet_warp::Uniforms::new(wave, grid, target, backing, scale);
        // Composite lights on the same grid as the final page. Map the
        // padded image back to logical bounds for the parent and snapshots.
        let raster = wall.as_ref().and_then(|wall| {
            wall.page_raster(crate::gpu_canvas::Frame { bounds, backing }).map(|(r, _)| r)
        });
        let (target, bounds, backing) = if let Some(r) = raster {
            let [width, height] = r.extent.map(|n| n as f32);
            uniforms.output = [0., 0., width, height];
            let density = backing * r.scale;
            let origin = r.offset.map(|v| px(-v.0 / density));
            let output = Bounds::new(origin, size(px(width / density), px(height / density)));
            (output, Bounds::new(bounds.origin - origin, bounds.size), density)
        } else {
            (target, bounds, backing)
        };
        #[cfg(native_metal)]
        let filter = crate::objc2_bridge::filter(|texture, commands| {
            uniforms.filter(texture, commands, &light.sparks, bounds, backing, 1.)
        });
        #[cfg(not(native_metal))]
        let filter = {
            let world_origin = [f32::from(bounds.left()) * backing, f32::from(bounds.top()) * backing];
            let shading = shade.as_ref().map_or([[0.; 4]; 2], |(shade, _)| shade.uniforms(bounds, backing));
            move |texture: &gpui::LayerTexture, commands: &mut dyn std::any::Any| {
                sheet_warp::filter(
                    &uniforms,
                    commands.downcast_mut::<gpui_wgpu::LayerCommands>()?,
                    texture,
                    &light.sparks,
                    light.bolt.as_ref(),
                    world_origin,
                    backing,
                    shading,
                )
            }
        };
        match shade {
            // One surface on screen: keep its source for session departures.
            Some((_, kept)) => kept.keep(w.paint_projected_layer(target, None, |_, w| child.paint(w, cx), filter)),
            None if raster.is_some() => {
                w.paint_projected_layer(target, raster, |_, w| child.paint(w, cx), filter);
            }
            None => w.paint_filtered_layer(target, None, |_, w| child.paint(w, cx), filter),
        }
    }
}

impl Paint {
    /// The world overlay over every pane for non-needle effects: dots, glitter
    /// and cursor trail quads. Needle sparks and (off native Metal) the cursor
    /// bolt are composited in linear light by [`warp_canvas`] via
    /// [`Self::take_world_light`].
    pub fn spark_overlay(&mut self, projection: Option<([f32; 2], f32)>) -> Option<impl IntoElement + use<>> {
        let loose = projection.map(|projection| (projection, Paint {
            quads: std::mem::take(&mut self.quads),
            particle_dots: std::mem::take(&mut self.particle_dots),
            glitter: std::mem::take(&mut self.glitter),
            ..Default::default()
        })).filter(|(_, p)| !p.quads.is_empty() || !p.particle_dots.is_empty() || !p.glitter.is_empty())?;
        Some(
            canvas(
                |_, _, _| (),
                move |world, (), window, cx| {
                    let ((origin, scale), paint) = &loose;
                    let pane = Bounds::new(world.origin + point(px(origin[0]), px(origin[1])), world.size);
                    paint.draw(pane, *scale, window, cx);
                },
            )
            .absolute()
            .size_full(),
        )
    }
    #[cfg(not(native_metal))]
    pub fn paint_surface(
        self,
        _: Bounds<Pixels>,
        _: f32,
        window: &mut Window,
        draw: impl FnOnce(Self, &mut Window),
    ) {
        draw(self, window);
    }
    pub fn displacement(&self, p: [f32; 2], zoom: f32) -> [f32; 2] {
        let Some(wave) = &self.wave else {
            return [0.; 2];
        };
        let distance = |origin: [f32; 2]| (p[0] - origin[0]).hypot(p[1] - origin[1]);
        let radius = distance(wave.source);
        let mut depth = 0.375
            * (wave.amplitude / zoom.max(1.)).to_radians().tan()
            * (radius * std::f32::consts::TAU / wave.wavelength - wave.phase).sin()
            * (-radius / wave.falloff).exp();
        for &(source, travel, amplitude) in &wave.rings {
            let u = (distance(source) - travel) / (0.25 * wave.wavelength);
            depth += 0.375 * amplitude.to_radians().tan() / zoom.max(0.001)
                * (2. * u).sin()
                * (-u * u).exp();
        }
        let factor = 1. / (1. + depth).max(0.001) - 1.;
        [
            (p[0] - wave.center[0]) * factor,
            (p[1] - wave.center[1]) * factor,
        ]
    }
    pub fn deforms(&self) -> bool {
        self.wave.is_some()
    }
    pub fn draw(&self, bounds: Bounds<Pixels>, scale: f32, win: &mut Window, cx: &App) {
        for dot in &self.glitter {
            let _ = win.paint_svg(dot.bounds(bounds, scale), "effects/glitter-dot.svg".into(), None,
                Default::default(), dot.color.into(), cx);
        }
        for dot in &self.particle_dots {
            dot.draw(bounds, scale, win);
        }
        for q in &self.quads {
            let mut path = PathBuilder::fill();
            for (i, p) in q.points.iter().enumerate() {
                let pos = bounds.origin + point(px(p[0] * scale), px(p[1] * scale));
                if i == 0 {
                    path.move_to(pos)
                } else {
                    path.line_to(pos)
                }
            }
            path.close();
            let [r, g, b, a] = q.color;
            if let Ok(path) = path.build() {
                win.paint_path(path, Rgba { r, g, b, a });
            }
        }
        #[cfg(not(native_metal))]
        self.draw_light(bounds, scale, win);
    }

    /// Off macOS, the needle sparks and the shader lightning in their own
    /// wgpu passes (spark_pass_wgpu), over the pane at `bounds`.
    #[cfg(not(native_metal))]
    fn draw_light(&self, bounds: Bounds<Pixels>, scale: f32, win: &mut Window) {
        let backing = win.scale_factor();
        // `rect` in pane pixels, [left, top, right, bottom].
        let layer = |rect: [f32; 4], win: &mut Window, run: &mut dyn FnMut(&gpui_wgpu::LayerCommands, &gpui::LayerTexture, [f32; 2], [u32; 2]) -> Option<gpui::LayerTexture>| {
            let corner = |x: f32, y: f32| bounds.origin + point(px(x * scale), px(y * scale));
            let target = Bounds::from_corners(corner(rect[0], rect[1]), corner(rect[2], rect[3])).intersect(&win.content_mask().bounds);
            let device = [target.left(), target.top(), target.size.width, target.size.height].map(|v| (f32::from(v) * backing).round());
            if target.is_empty() || device[2] < 1. || device[3] < 1. {
                return;
            }
            let origin = [f32::from(bounds.left()) * backing - device[0], f32::from(bounds.top()) * backing - device[1]];
            let size = [device[2] as u32, device[3] as u32];
            win.paint_filtered_layer(target, Some([1, 1]), |_, _| {}, |texture, commands| {
                run(commands.downcast_mut::<gpui_wgpu::LayerCommands>()?, texture, origin, size)
            });
        };
        if let Some(rect) = spark_logical_bounds(&self.sparks) {
            let sparks = &self.sparks;
            layer(rect, win, &mut |commands, texture, origin, size| {
                let view = [origin[0], origin[1], size[0] as f32, size[1] as f32, scale * backing, 0., 0., 0.];
                spark_pass_wgpu::sparks(commands, texture, sparks, view, size)
            });
        }
        // Pane-local fallback without a world projection; see `take_world_light`.
        if let Some(bolt) = self.lightning {
            layer(bolt_bounds(&bolt), win, &mut |commands, texture, origin, size| {
                let view = [origin[0], origin[1], scale * backing, scale * backing, size[0] as f32, size[1] as f32, 0., 0.];
                spark_pass_wgpu::lightning(commands, texture, &bolt, view, size)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, Instant, Mirror, Rc, Settings, TerminalFx, json};

    #[test]
    fn spark_lens_uses_the_lens_it_is_given() {
        let mut lens = crate::flat_world::ResolvedLens::default();
        assert!(super::spark_lens(lens, [800., 600.]).is_none(), "no blur, no spark lens");
        lens.blur_radius = 6.;
        lens.focus_depth = 0.01;
        let spark = super::spark_lens(lens, [800., 600.]).unwrap();
        assert_eq!(spark.blur_radius, 6.);
        assert_eq!(spark.focus_depth, 0.051);
        let (extent, _) = crate::flat_world::wall_extent(graffitty_scene_core::glam::Vec2::new(800., 600.));
        assert_eq!(spark.world_per_px, extent.y / 600.);
        // A collapsed canvas still yields finite optics.
        assert!(super::spark_lens(lens, [0., -40.]).unwrap().world_per_px.is_finite());
    }

    #[cfg(retained_ink)]
    #[test]
    fn transient_text_uses_the_retained_grid_only_at_native_density() {
        let grid = Some(([80, 24], [8., 16.]));
        let (extent, local) = super::plain_raster(grid, 1., 2., 0.25, 4.).unwrap();
        assert_eq!(extent, [640, 384]);
        assert_eq!(local.origin, gpui::Point::default());
        assert_eq!(local.size, gpui::size(gpui::px(320.), gpui::px(192.)));
        assert!(super::plain_raster(grid, 1., 2., 0.25, 3.5).is_none());
        assert!(super::plain_raster(None, 1., 2., 0.25, 4.).is_none());
    }

    /// (plain-raster unit scope): across a 1x -> 2x -> 4x -> 6x -> 1x zoom
    /// sweep, `plain_raster` scales retained texel extent proportionally with
    /// native density, refuses stretched `source_scale` or grids exceeding the
    /// 4M px budget / platform `MAX_SIDE`, and restores the exact rest raster at
    /// 1x. Note: production `viewport_raster` (`&Window`) and live terminal
    /// grid/font invariance remain in the live-window E2E gap.
    #[cfg(retained_ink)]
    #[test]
    fn zoom_sweep_plain_raster_scales_within_layer_budget_and_side_limit() {
        let max_side: u64 = if crate::terminal_cache::NAVIGATION_ONLY { 4096 } else { 8189 };

        // 1. Compact pane (40x12, 360x216 logical) at 1x backing fits inside 4M px across 1x..6x:
        //    texel extent scales proportionally with zoom and returns to rest at 1x.
        let compact = Some(([40u16, 12], [9.0_f32, 18.0]));
        let mut compact_extents = Vec::new();
        for zoom in [1.0_f32, 2.0, 4.0, 6.0, 1.0] {
            let native = ((1.0_f32 * zoom * 2.).ceil() * 0.5).max(1.);
            let (extent, local) = super::plain_raster(compact, native, 1.0, zoom, native / zoom)
                .expect("compact pane fits retained budget across 1x..6x");
            assert!(extent[0] * extent[1] <= 4_000_000, "{zoom}x exceeded 4M px: {extent:?}");
            assert!(extent[0] <= max_side && extent[1] <= max_side, "{zoom}x exceeded max_side: {extent:?}");
            assert_eq!(local, crate::terminal_cache::grid_bounds(extent, 1.0));
            compact_extents.push(extent);

            // Clamping source_scale below native/zoom rejects stretched full-grid reuse.
            assert!(super::plain_raster(compact, native, 1.0, zoom, (native / zoom) * 0.5).is_none());
        }
        assert_eq!(compact_extents[0], [360, 216]);
        assert_eq!(compact_extents[1], [720, 432]);
        assert_eq!(compact_extents[2], [1440, 864]);
        assert_eq!(compact_extents[3], [2160, 1296]);
        assert_eq!(compact_extents[4], compact_extents[0], "1x restores exact rest raster");

        // 2. Standard 80x24 pane (720x432 logical) across 1x, 1.5x, 2x backing:
        //    rest matches ceil(backing*2)/2, in-budget zoom scales up within 4M px,
        //    and oversized 4x/6x refuses retained allocation instead of breaching the budget.
        let standard = Some(([80u16, 24], [9.0_f32, 18.0]));
        for backing in [1.0_f32, 1.5, 2.0] {
            let base_density = ((backing * 2.).ceil() * 0.5).max(1.);
            let (rest_extent, rest_bounds) =
                super::plain_raster(standard, base_density, backing, 1.0, base_density)
                    .expect("rest 1x pane fits budget");
            assert_eq!(
                rest_extent,
                crate::terminal_cache::grid_extent([80, 24], [9., 18.], base_density).unwrap()
            );
            assert_eq!(rest_bounds, crate::terminal_cache::grid_bounds(rest_extent, backing));

            let mut saw_oversized_rejection = false;
            for zoom in [1.0_f32, 2.0, 4.0, 6.0, 1.0] {
                let native = ((backing * zoom * 2.).ceil() * 0.5).max(1.);
                let got = super::plain_raster(standard, native, backing, zoom, native / zoom);
                if let Some((extent, bounds)) = got {
                    assert!(
                        extent[0] * extent[1] <= 4_000_000,
                        "backing={backing} zoom={zoom} exceeded 4M px: {extent:?}"
                    );
                    assert!(
                        extent[0] <= max_side && extent[1] <= max_side,
                        "backing={backing} zoom={zoom} exceeded max_side {max_side}: {extent:?}"
                    );
                    assert_eq!(bounds, crate::terminal_cache::grid_bounds(extent, backing));
                    if zoom == 1.0 {
                        assert_eq!(extent, rest_extent);
                    } else {
                        assert!(extent[0] > rest_extent[0] && extent[1] > rest_extent[1]);
                    }
                } else {
                    saw_oversized_rejection = true;
                    // Only oversized (>4M px or >MAX_SIDE) grids are refused.
                    let w = (720.0 * native).ceil() as u64;
                    let h = (432.0 * native).ceil() as u64;
                    assert!(
                        w * h > 4_000_000 || w > max_side || h > max_side,
                        "backing={backing} zoom={zoom} unexpectedly rejected {w}x{h} (max_side={max_side})"
                    );
                }
            }
            assert!(saw_oversized_rejection, "backing={backing} should hit budget rejection at 4x/6x");
        }

        // 3. Platform MAX_SIDE boundary while total area stays well under 4M px:
        //    exact max_side (8189 desktop / 4096 Android) fits; max_side + 1 is rejected.
        let wide_fit = Some(([max_side as u16, 10], [1.0_f32, 10.0]));
        let (wide_extent, wide_bounds) =
            super::plain_raster(wide_fit, 1.0, 1.0, 1.0, 1.0).expect("exact max_side width fits");
        assert_eq!(wide_extent, [max_side, 100]);
        assert_eq!(wide_bounds, crate::terminal_cache::grid_bounds([max_side, 100], 1.0));
        let wide_over = Some(([(max_side + 1) as u16, 10], [1.0_f32, 10.0]));
        assert!(super::plain_raster(wide_over, 1.0, 1.0, 1.0, 1.0).is_none());

        let tall_fit = Some(([10, max_side as u16], [10.0_f32, 1.0]));
        let (tall_extent, tall_bounds) =
            super::plain_raster(tall_fit, 1.0, 1.0, 1.0, 1.0).expect("exact max_side height fits");
        assert_eq!(tall_extent, [100, max_side]);
        assert_eq!(tall_bounds, crate::terminal_cache::grid_bounds([100, max_side], 1.0));
        let tall_over = Some(([10, (max_side + 1) as u16], [10.0_f32, 1.0]));
        assert!(super::plain_raster(tall_over, 1.0, 1.0, 1.0, 1.0).is_none());
    }

    #[test]
    fn extreme_legacy_settings_produce_bounded_lightning_uniforms() {
        let mut settings = Settings::default();
        settings.effects = serde_json::from_value(json!({
            "terminal": {"cursor_trail": {"lightning": {
                "duration": 1e300, "jaggedness": 1e300, "core_width": 1e300, "glow_width": 1e-300
            }}}
        })).unwrap();
        let mut frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [0, 0], "input_modes": [], "kitty_keys": 0, "lines": []
        })).unwrap();
        let mut effects = TerminalFx::default();
        let mut draw = |frame: &Frame| {
            effects.last = Some(Instant::now() - std::time::Duration::from_millis(8));
            effects.frame(1, frame, [9., 18.], [0., 0., 720., 432.], &settings, 1.)
        };
        draw(&frame);
        frame.cursor = vec![12, 0];
        draw(&frame);
        let bolt = draw(&frame).lightning.unwrap();
        assert_eq!(bolt.shape, [1., 100., 0.001, 0.]);
    }

    #[test]
    fn cursor_trail_hold_allows_an_existing_bolt_to_expire_without_replaying_motion() {
        let settings = Settings::default();
        let mut frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [0, 0], "input_modes": [], "kitty_keys": 0, "lines": []
        })).unwrap();
        let mut fx = TerminalFx::default();
        let draw = |fx: &mut TerminalFx, frame: &Frame, ms| {
            fx.last = Some(Instant::now() - std::time::Duration::from_millis(ms));
            fx.frame(1, frame, [9., 18.], [0., 0., 720., 432.], &settings, 1.)
        };
        draw(&mut fx, &frame, 0);
        frame.cursor = vec![12, 0];
        assert!(draw(&mut fx, &frame, 0).active);
        let bolt = draw(&mut fx, &frame, 8).lightning.unwrap();
        fx.sync_profile_off_hold(true);
        frame.cursor = vec![24, 0];
        let fading = draw(&mut fx, &frame, 8).lightning.unwrap();
        assert_eq!(fading.centers, bolt.centers);
        assert!(fading.age > bolt.age);
        assert!(draw(&mut fx, &frame, 200).active);
        assert!(!draw(&mut fx, &frame, 8).active);
        fx.sync_profile_off_hold(false);
        assert!(draw(&mut fx, &frame, 8).lightning.is_none());
    }

    #[test]
    fn trail_color_preserves_client_colors_in_scene_and_gpu_renderers() {
        for (text, expected) in [("none", 0), ("#2af", 0x22aaffff), ("#f0c8", 0xff00cc88), ("#01020304", 0x01020304)] {
            let color = serde_json::from_value(json!(text)).unwrap();
            let hex = super::trail_color(&color);
            assert_eq!(u32::from_be_bytes(graffitty_scene_core::color::rgba(&hex).unwrap()), expected);
            assert_eq!(u32::from(super::Rgba::try_from(hex.as_str()).unwrap()), expected);
        }
    }

    /// terminal_particle_light: solid at the centre, nothing at the rim.
    #[test]
    fn soft_dots_fade_from_a_solid_core() {
        let mut covered = 0.;
        let bands: Vec<f32> = super::soft_layers(1.).iter().map(|(_, a)| {
            covered = 1. - (1. - covered) * (1. - a);
            covered
        }).collect();
        assert!(bands[0] < 0.1 && bands[3] > 0.97, "{bands:?}");
        assert!(bands.windows(2).all(|pair| pair[1] >= pair[0]));
        let brightest = super::vary(super::rgb(0x808080), super::jitter(|| 1.));
        assert!((brightest.r - 1.15 * 128. / 255.).abs() < 1e-4 && brightest.a == 1.);
    }

    #[test]
    fn ripple_keeps_phase_across_keys_and_settles_after_idle() {
        let mut ripple = super::Ripple::default();
        let cfg = Settings::default();
        let start = Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        ripple.pulse(start, &cfg);
        assert_eq!(ripple.sample(start, &cfg), 0.);
        let rising = ripple.sample(at(300), &cfg);
        assert!((rising - 0.037).abs() < 0.001);
        let phase = ripple.phase;
        ripple.pulse(at(300), &cfg);
        assert_eq!(phase, ripple.phase);
        assert!(ripple.sample(at(1500), &cfg) > 0.039);
        assert!(ripple.phase > phase);
        assert!((ripple.sample(at(2050), &cfg) - 0.02).abs() < 0.001);
        assert_eq!(ripple.sample(at(6000), &cfg), 0.);
        assert!(ripple.last_key.is_none());
    }

    /// SettleEffects: the wave stops rising and fades out, and the next key restarts it.
    #[test]
    fn a_settled_ripple_fades_until_the_next_key() {
        let mut fx = TerminalFx::default();
        let cfg = Settings::default();
        let start = Instant::now();
        let at = |ms| start + std::time::Duration::from_millis(ms);
        fx.ripple.pulse(start, &cfg);
        let rising = fx.ripple.sample(at(300), &cfg);
        let displayed = (fx.ripple.weight, fx.ripple.phase);
        fx.cancel_typing();
        assert_eq!((fx.ripple.weight, fx.ripple.phase), displayed);
        let mut previous = rising;
        for ms in (316..600).step_by(16) {
            let current = fx.ripple.sample(at(ms), &cfg);
            assert!(current < previous);
            previous = current;
        }
        let fading = fx.ripple.sample(at(600), &cfg);
        assert!(fading < rising);
        assert!(fx.ripple.sample(at(900), &cfg) < fading);
        let low = fx.ripple.sample(at(900), &cfg);
        fx.ripple.pulse(at(900), &cfg);
        assert!(!fx.ripple.settled);
        assert!(fx.ripple.sample(at(1200), &cfg) > low);
        assert_eq!(fx.ripple.sample(at(9000), &cfg), 0.);
        fx.ripple.pulse(at(9000), &cfg);
        assert!(fx.ripple.sample(at(9300), &cfg) > 0.);
    }

    #[test]
    fn wide_glyph_splash_uses_the_pre_input_cell_for_text_and_leading_cell_for_delete() {
        let frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [3, 0], "input_modes": [],
            "kitty_keys": 0, "lines": [[[2, 2, "界", "#ff0000", "#121212", 0]]]
        })).unwrap();
        let frame = Rc::new(frame);
        let mut fx = TerminalFx::default();
        for (key, expected_x) in [('x', 35.), ('\x7f', 25.)] {
            fx.pulse(1, Some(&frame), [10., 20.], &Settings::default(), Some(key), None);
            assert_eq!(fx.splashes.last().unwrap().1, [expected_x, 10.]);
        }
    }

    #[test]
    fn typing_paints_sparks_and_a_wave_and_cursor_motion_adds_trail_geometry() {
        let frame:Frame=serde_json::from_value(json!({"columns":80,"rows":24,"foreground":"#ffffff","background":"#121212",
            "title":"","exited":false,"font_size":14,"cursor":[0,0],"input_modes":[],"kitty_keys":0,"lines":[]})).unwrap();
        let frame = Rc::new(frame);
        let cfg = Settings::default();
        let cell = [9., 18.];
        let mut effects = TerminalFx::default();
        effects.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
        let paint = effects.frame(1, &frame, cell, [0., 0., 720., 432.], &cfg, 1.);
        assert_eq!(paint.sparks.len(), 6);
        assert_ne!(paint.displacement([15., 25.], 1.), [0.; 2]);
        effects.burst.clear();
        effects.embers.clear();
        let mut moved = (*frame).clone();
        moved.cursor = vec![12, 0];
        effects.frame(1, &moved, cell, [0., 0., 720., 432.], &cfg, 1.);
        effects.last = Some(Instant::now() - std::time::Duration::from_millis(8));
        let moving = effects.frame(1, &moved, cell, [0., 0., 720., 432.], &cfg, 1.);
        assert!(moving.lightning.is_some());
        moved.columns = 40;
        moved.cursor = vec![3, 1];
        let reflow = effects.frame(1, &moved, cell, [0., 0., 360., 432.], &cfg, 1.);
        assert!(reflow.lightning.is_none() && !effects.trail.needs_frame());
        let reset = effects.frame(2, &frame, cell, [0., 0., 720., 432.], &cfg, 1.);
        assert!(reset.quads.is_empty() && reset.wave.is_none());
    }

    #[test]
    fn a_missing_frame_emits_nothing_then_the_live_cursor_sparks_at_projected_scale() {
        let mut m = Mirror::new(80, 24, (10, 26), Default::default()).unwrap();
        m.vt.vt_write(b"\x1b[4;5H");
        let frame = Rc::new(m.frame(14).unwrap().0);
        let cfg = Settings::default();
        let mut fx = TerminalFx::default();
        fx.pulse(1, None, [10., 26.], &cfg, Some(' '), Some(&m));
        assert!(fx.embers.is_empty() && fx.splashes.is_empty());
        fx.frame(1, &frame, [10., 26.], [0., 0., 800., 624.], &cfg, 1.);
        let zoom = 1.5;
        fx.projection = Some(([20., 80.], zoom));
        fx.pulse(1, Some(&frame), [10., 26.], &cfg, Some(' '), Some(&m));
        let birth = fx.ripple.last_key.unwrap();
        assert_eq!(fx.embers.len(), 6);
        for ember in &mut fx.embers {
            let mut spark = ember.advance(birth, None, zoom).unwrap();
            spark.project([20., 80.], zoom);
            let [x, y, ..] = spark.position_velocity;
            let distance = (x - (20. + 45. * zoom)).hypot(y - (80. + 91. * zoom));
            assert!(distance <= 3. * zoom, "birth distance {distance}");
        }
    }

    #[test]
    fn typing_in_the_lower_pane_sparks_at_its_hidden_cursor() {
        // Claude Code hides the hardware cursor and draws its own. Graffitty
        // still bursts at the keystroke's cursor cell; so must the lower pane
        // here.
        let cfg = Settings::default();
        let cell = [9., 18.];
        let mut lower = Mirror::new(80, 24, (9, 18), Default::default()).unwrap();
        lower.vt.vt_write(b"\x1b[?25l\x1b[4;5H");
        let frame = Rc::new(lower.frame(14).unwrap().0);
        assert!(frame.cursor.is_empty());
        let mut effects = TerminalFx::default();
        // The upper pane typed first, then focus moved down a stacked split.
        effects.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
        effects.frame(2, &frame, cell, [0., 0., 720., 432.], &cfg, 1.);
        // Render records the focused pane's terminal origin in world pixels.
        let origin = [20., 480.];
        effects.projection = Some((origin, 1.));
        effects.pulse(2, Some(&frame), cell, &cfg, Some('x'), Some(&lower));
        let source = [origin[0] + 4.5 * cell[0], origin[1] + 3.5 * cell[1]];
        let mut paint = effects.frame(2, &frame, cell, [0., 0., 720., 432.], &cfg, 1.);
        let light = paint.take_world_light(effects.projection).unwrap();
        assert_eq!(light.sparks.len(), 6);
        for spark in &light.sparks {
            let [x, y, ..] = spark.position_velocity;
            assert!((x - source[0]).abs() < 12. && (y - source[1]).abs() < 12., "{x},{y} vs {source:?}");
        }
    }

    #[test]
    fn overlapping_typing_bursts_add_six_sparks_per_key_and_changed_preedit() {
        let mut mirror = Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"prompt> ");
        let frame = Rc::new(mirror.frame(14).unwrap().0);
        let settings = Settings::default();
        let mut fx = TerminalFx::default();
        // Count new embers before any frame advances their lifetimes.
        for n in 1..=10 {
            fx.pulse(1, Some(&frame), [10., 20.], &settings, Some('x'), Some(&mirror));
            assert_eq!(fx.embers.len(), n * 6);
        }
        let mut composition = crate::ime::Composition::default();
        for (text, expected) in [("ㅎ", 6), ("하", 6), ("한", 6), ("한", 0)] {
            let before = fx.embers.len();
            if let Some((ch, advance)) = composition.mark_typed(None, text, None) {
                fx.pulse_after(1, Some(&frame), [10., 20.], &settings, Some(ch), Some(&mirror), advance);
            }
            assert_eq!(fx.embers.len() - before, expected, "{text}");
        }
    }

    #[test]
    fn hangul_preedit_moves_the_next_splash_two_cells_without_writing_to_the_terminal() {
        let mut mirror = Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"prompt> ");
        let frame = Rc::new(mirror.frame(14).unwrap().0);
        let before = mirror.text(false).unwrap();
        let mut fx = TerminalFx::default();
        let mut composition = crate::ime::Composition::default();
        let settings = Settings::default();
        let mut changes = Vec::new();
        for text in ["ㅎ", "ㅎ", "하", "한", "한글", "한글", ""] {
            if let Some((ch, advance)) = composition.mark_typed(None, text, None) {
                changes.push((ch, advance));
                fx.pulse_after(1, Some(&frame), [10., 20.], &settings, Some(ch), Some(&mirror), advance);
            }
        }
        assert_eq!(changes, [('ㅎ', 0), ('하', 0), ('한', 0), ('글', 2)]);
        let centers: Vec<_> = fx.splashes.iter().map(|s| s.1).collect();
        assert_eq!(centers, [[85., 10.], [85., 10.], [85., 10.], [105., 10.]]);
        assert_eq!(mirror.text(false).unwrap(), before);
    }

    #[test]
    fn hidden_cursor_moves_drive_typing_and_ime_preedit_effects() {
        let cfg = Settings::default();
        let cell = [10., 20.];
        let mut mirror = Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"\x1b[?25h\x1b[2;3H");
        let initial = Rc::new(mirror.frame(14).unwrap().0);
        assert_eq!(initial.cursor, [2, 1]);
        assert_eq!(crate::frame_view::caret(&initial, mirror.logical_cursor), Some([2, 1]));

        let mut fx = TerminalFx::default();
        let mut composition = crate::ime::Composition::default();
        for [col, row] in [[9u16, 7], [20, 12]] {
            mirror.vt.vt_write(format!("\x1b[?25l\x1b[{};{}H", row + 1, col + 1).as_bytes());
            let hidden = Rc::new(mirror.frame(14).unwrap().0);
            assert!(hidden.cursor.is_empty(), "hidden hardware cursor must stay hidden");
            assert_eq!(mirror.logical_cursor, Some([col, row]));
            assert_eq!(crate::frame_view::caret(&hidden, mirror.logical_cursor), Some([col, row]));

            let expected_center = [(col as f32 + 0.5) * cell[0], (row as f32 + 0.5) * cell[1]];
            let splashes_before = fx.splashes.len();
            let embers_before = fx.embers.len();
            fx.pulse(1, Some(&hidden), cell, &cfg, Some('a'), Some(&mirror));
            assert_eq!(fx.splashes.len(), splashes_before + 1);
            assert_eq!(fx.splashes.last().unwrap().1, expected_center);
            assert_eq!(fx.embers.len(), embers_before + 6);

            let typed = composition.mark_typed(None, "한", None);
            assert_eq!(typed, Some(('한', 0)));
            let (ch, advance) = typed.unwrap();
            fx.pulse_after(1, Some(&hidden), cell, &cfg, Some(ch), Some(&mirror), advance);
            assert_eq!(fx.splashes.len(), splashes_before + 2);
            assert_eq!(fx.splashes.last().unwrap().1, expected_center);
            assert_eq!(fx.embers.len(), embers_before + 12);

            // Clearing preedit emits no additional effect.
            assert_eq!(composition.mark_typed(None, "", None), None);
            assert_eq!(fx.splashes.len(), splashes_before + 2);
            assert_eq!(fx.embers.len(), embers_before + 12);
        }

        mirror.vt.vt_write(b"\x1b[?25h");
        let restored = Rc::new(mirror.frame(14).unwrap().0);
        assert_eq!(restored.cursor, [20, 12]);
        assert_eq!(crate::frame_view::caret(&restored, mirror.logical_cursor), Some([20, 12]));
    }

    #[test]
    fn flames_flicker_laterally_and_shrink_each_step() {
        let mut spark = super::Spark {
            start: Instant::now(),
            source: [100., 200.],
            position: [100., 200.],
            velocity: [0., -100.],
            preset: super::ParticlePreset::Flames,
            variation: 0.5,
            spin: 0.,
            gravity: -40.,
            unit: 1.,
            integrated: 0.,
            flicker_seed: 12345,
            life: 0.8,
            size: 6.,
            color: super::rgb(0xffbf14),
            tint_source: None,
            jitter: [1.; 3],
            glint: 0.,
        };
        spark.advance_flame(0.2);
        // Horizontal flicker shifts both velocity.x and position.x off the vertical line.
        assert_ne!(spark.velocity[0], 0.);
        assert!((spark.position[0] - 100.).abs() > 1e-4);
        // Upward velocity accelerates with negative gravity and size shrinks over time.
        assert!(spark.position[1] < 200. - 20.);
        assert!(spark.size < 6. && spark.size > 4.5);
    }

    #[test]
    fn off_profile_hold_eases_weights_out_over_leave_duration() {
        let mut fx = TerminalFx::default();
        assert!(fx.gate.allows("session_switch"));
        let start = Instant::now();
        // Prime the gate at 1.0.
        assert!(!fx.gate.advance(start, 0.8, 2.5, |_| true));
        assert_eq!(fx.gate.weight("sheet.ripple"), 1.);
        // Entering `"off"` installs a hold and expires typing triggers without snapping weights to 0.
        let expire = fx.sync_profile_off_hold(true);
        assert!(expire.pane_zoom && expire.typing);
        assert!(!fx.gate.allows("session_switch"));
        assert!(!fx.gate.allows("sheet.ripple"));
        assert!(fx.gate.advance(start + std::time::Duration::from_millis(250), 0.8, 2.5, |_| true));
        let mid = fx.gate.weight("sheet.ripple");
        assert!(mid > 0.1 && mid < 0.9, "expected smooth ease-out, got {mid}");
        // Switching pane preserves the hold id so leaving `"off"` still releases it.
        fx.select(42);
        assert!(!fx.gate.allows("sheet.ripple"));
        assert!(!fx.gate.allows("session_switch"));
        fx.sync_profile_off_hold(false);
        assert!(fx.gate.allows("session_switch"));
        assert!(fx.gate.allows("sheet.ripple"));
    }

    #[cfg(not(native_metal))]
    #[test]
    fn world_projection_moves_the_bolt_to_the_linear_canvas_pass() {
        let bolt = super::Lightning {
            centers: [10., 20., 50., 20.],
            cursor: [8., 16.],
            seed: 0.091,
            age: 0.,
            shape: [0.085, 1.15, 5.5, 0.],
            live_rect: [50., 20., 8., 16.],
            core: [1.; 4],
            glow: [1.; 4],
        };
        let mut paint = super::Paint { lightning: Some(bolt), ..Default::default() };
        // Without a projection the pane keeps its sRGB layer fallback.
        assert!(paint.take_world_light(None).is_none());
        assert!(paint.lightning.is_some());
        let light = paint.take_world_light(Some(([100., 200.], 2.))).expect("bolt moves to the canvas");
        assert!(paint.lightning.is_none());
        assert!(paint.spark_overlay(Some(([100., 200.], 2.))).is_none(), "the overlay no longer draws the bolt");
        let [l, t, r, b] = super::bolt_bounds(&bolt);
        let world = light.bolt.expect("bolt");
        assert_eq!(world.bolt.live_rect, bolt.live_rect, "caret masks travel with the bolt");
        assert_eq!(world.bounds(), [100. + l * 2., 200. + t * 2., 100. + r * 2., 200. + b * 2.]);
        assert_eq!(light.logical_bounds().collect::<Vec<_>>(), vec![world.bounds()]);
    }

    /// Effect selectors:
    /// `active` rule excluding `sparks` still emits sparks, blocks splashes, fades the
    /// sheet ripple under repeated typing, preserves an overlapping all-effects hold when
    /// removed, and restores sparks when released.
    #[test]
    fn while_active_exclude_sparks_emits_sparks_blocks_splashes_fades_ripple_and_keeps_overlapping_hold() {
        use super::control::{self, AppContext};
        use graffitty_client_config::config::{Names, Rule, RuleAction, RuleEvent};
        use std::time::Duration;

        let frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [4, 2],
            "input_modes": [], "kitty_keys": 0, "lines": []
        }))
        .unwrap();
        let frame = Rc::new(frame);
        let cfg = Settings::default();
        let cell = [9., 18.];
        let mut fx = TerminalFx::default();
        let start = Instant::now();
        assert!(!fx.gate.advance(start, 0.8, 2.5, |_| true));

        let scoped = [Rule {
            event: RuleEvent::Active,
            app: Some(Names::One("nvim".into())),
            pane: None,
            action: RuleAction::DisableEffects,
            include: None,
            exclude: Some(vec!["sparks".into()]),
        }];
        let ctx = AppContext::new("t1".into(), &json!({"id": "nvim", "pid": 7, "started": "s"}));
        let prior_tab_weight = fx.gate.weight("tab_switch");
        fx.gate.update(&scoped, ctx.clone(), &json!([]));

        fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
        assert!(!fx.embers.is_empty(), "excluded sparks still emit while the app rule holds");
        assert!(fx.splashes.is_empty(), "held splashes do not emit");
        assert_eq!(fx.gate.weight("tab_switch"), prior_tab_weight, "holding effects does not jump displayed weight");

        // Prime an active non-zero ripple before advancing the held gate so the
        // fade-out check below exercises gate attenuation instead of a 0-weight wave.
        fx.ripple.pulse(Instant::now() - Duration::from_millis(600), &cfg);
        let initial_paint = fx.frame(1, &frame, cell, [0., 0., 720., 432.], &cfg, 1.);
        let initial_amp = initial_paint.wave.as_ref().map_or(0., |w| w.amplitude);
        assert_eq!(fx.gate.weight("sheet.ripple"), 1., "held gate starts at full weight");
        assert!(initial_amp > 0.01, "primed ripple must be active before advancing held gate, got {initial_amp}");

        // Advance 60 × 50 ms (3 s) under repeated typing: the held ripple fades out.
        for step in 1..=60 {
            if step % 10 == 0 {
                fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
            }
            fx.gate.advance(start + Duration::from_millis(step * 50), 0.8, 2.5, |_| true);
        }
        let paint = fx.frame(1, &frame, cell, [0., 0., 720., 432.], &cfg, 1.);
        let ripple_amp = paint.wave.as_ref().map_or(0., |w| w.amplitude);
        assert!(fx.ripple.weight > 0.5, "underlying ripple stays active under repeated typing, got {}", fx.ripple.weight);
        assert!(fx.gate.weight("sheet.ripple") < 0.001, "held sheet.ripple gate weight must fade out, got {}", fx.gate.weight("sheet.ripple"));
        assert!(ripple_amp < 0.001, "held ripple must fade out under repeated typing, got {ripple_amp}");
        assert!(fx.splashes.is_empty(), "splashes remain blocked during repeated typing");

        // Overlapping all-effects hold also stops sparks and persists after removing the app rule.
        fx.sync_profile_off_hold(true);
        let embers_before = fx.embers.len();
        fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
        assert_eq!(fx.embers.len(), embers_before, "all-effects hold stops sparks");

        fx.gate.update(&[], ctx, &json!([]));
        assert!(!fx.gate.allows("sparks"), "removing app rule preserves overlapping hold");

        fx.sync_profile_off_hold(false);
        fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
        assert!(fx.embers.len() > embers_before, "releasing last hold restores particle bursts");

        // One-shot settle with exclude keeps sparks allowed and releases on the next key.
        fx.gate.settle(&control::resolve(None, Some(&["sparks".into()])), &mut control::Expire::default());
        assert!(fx.gate.allows("sparks") && !fx.gate.allows("camera.zoom"));
        fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
        assert!(fx.gate.allows("camera.zoom"));
    }

    #[test]
    fn live_particles_recolor_from_rendered_glyphs_across_presets() {
        use std::time::Duration;

        let empty_frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [4, 0],
            "input_modes": [], "kitty_keys": 0, "lines": []
        }))
        .unwrap();
        let initial = Rc::new(empty_frame);
        let red_frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [5, 0],
            "input_modes": [], "kitty_keys": 0,
            "lines": [[[4, 1, "a", "#ff0000", "#121212", 0]]]
        }))
        .unwrap();

        for preset in ["sparks", "dots", "fireworks"] {
            let mut cfg = Settings::default();
            cfg.effects = serde_json::from_value(json!({
                "terminal": {"typing_particles": {"preset": preset}}
            }))
            .unwrap();
            let mut fx = TerminalFx::default();
            fx.pulse(1, Some(&initial), [10., 20.], &cfg, Some('a'), None);
            let birth = fx.ripple.last_key.unwrap();
            let later = birth + Duration::from_millis(350);

            match preset {
                "sparks" => {
                    assert!(!fx.embers.is_empty());
                    assert!(fx.embers.iter().all(|e| e.tint_source().is_some()));
                    let before = fx.embers[0].advance(birth, None, 1.).unwrap().tint;
                    assert!((before[0] - before[1]).abs() < 1e-4 && (before[0] - before[2]).abs() < 1e-4);
                    fx.refresh_tints(later, &red_frame);
                    let after = fx.embers[0].advance(birth, None, 1.).unwrap().tint;
                    assert!(after[0] > after[1] + 0.3 && after[0] > after[2] + 0.3, "sparks did not recolor: {after:?}");
                }
                "dots" => {
                    assert!(!fx.burst.is_empty());
                    assert!(fx.burst.iter().all(|p| p.tint_source.is_some()));
                    fx.refresh_tints(later, &red_frame);
                    assert!(fx.burst.iter().all(|p| p.color.r >= 0.8 && p.color.g == 0. && p.color.b == 0.));
                }
                "fireworks" => {
                    assert!(!fx.fireworks.is_empty());
                    assert!(fx.fireworks.iter().all(|p| p.tint_source().is_some()));
                    fx.refresh_tints(later, &red_frame);
                    let mut paint = super::Paint::default();
                    fx.paint_fireworks(birth, &mut paint);
                    assert!(!paint.particle_dots.is_empty());
                    assert!(paint.particle_dots.iter().all(|d| d.color.r >= 0.8 && d.color.g == 0. && d.color.b == 0.));
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn deletion_snapshots_korean_color_and_leading_cell_without_resampling() {
        use std::time::Duration;

        let before: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [5, 0],
            "input_modes": [], "kitty_keys": 0,
            "lines": [
                [
                    [2, 1, "a", "#0000ff", "#121212", 0],
                    [3, 2, "한", "#ff0000", "#121212", 0],
                    [5, 1, "b", "#00ff00", "#121212", 0]
                ],
                []
            ]
        }))
        .unwrap();
        let before = Rc::new(before);
        let after: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [3, 0],
            "input_modes": [], "kitty_keys": 0,
            "lines": [[[3, 1, "x", "#00ff00", "#121212", 0]], []]
        }))
        .unwrap();

        for preset in ["sparks", "dots"] {
            let mut cfg = Settings::default();
            cfg.effects = serde_json::from_value(json!({
                "terminal": {"typing_particles": {"preset": preset}}
            }))
            .unwrap();
            for (cursor, key) in [([5, 0], '\x08'), ([3, 0], '\x7f')] {
                let mut fx = TerminalFx::default();
                fx.pulse_at(1, Some(&before), [10., 20.], &cfg, Some(key), None, Some(cursor));
                let birth = fx.ripple.last_key.unwrap();
                assert_eq!(fx.splashes.last().unwrap().1, [35., 10.], "deletion belongs to the leading cell of the wide glyph");

                if preset == "sparks" {
                    assert!(!fx.embers.is_empty());
                    assert!(fx.embers.iter().all(|e| e.tint_source().is_none()));
                    let initial_tint = fx.embers[0].advance(birth, None, 1.).unwrap().tint;
                    assert!(initial_tint[0] > initial_tint[1] + 0.3 && initial_tint[0] > initial_tint[2] + 0.3);
                    fx.refresh_tints(birth + Duration::from_millis(100), &after);
                    let post_tint = fx.embers[0].advance(birth, None, 1.).unwrap().tint;
                    assert_eq!(post_tint, initial_tint, "deleted glyph color must not be resampled");
                } else {
                    assert!(!fx.burst.is_empty());
                    assert!(fx.burst.iter().all(|p| p.tint_source.is_none()));
                    let initial_colors: Vec<_> = fx.burst.iter().map(|p| p.color).collect();
                    assert!(initial_colors.iter().all(|c| c.r >= 0.8 && c.g == 0. && c.b == 0.));
                    fx.refresh_tints(birth + Duration::from_millis(100), &after);
                    let post_colors: Vec<_> = fx.burst.iter().map(|p| p.color).collect();
                    assert_eq!(post_colors, initial_colors, "deleted glyph color must not be resampled");
                }
            }
        }

        // Adjacent cells and other rows keep their own colors instead of borrowing the wide glyph.
        let mut dots_cfg = Settings::default();
        dots_cfg.effects = serde_json::from_value(json!({
            "terminal": {"typing_particles": {"preset": "dots"}}
        }))
        .unwrap();
        let mut fx = TerminalFx::default();
        fx.pulse_at(1, Some(&before), [10., 20.], &dots_cfg, Some('\x08'), None, Some([3, 0]));
        assert_eq!(fx.splashes.last().unwrap().1, [25., 10.]);
        assert!(fx.burst.iter().all(|p| p.color.b >= 0.8 && p.color.r == 0. && p.color.g == 0.));

        fx.burst.clear();
        fx.pulse_at(1, Some(&before), [10., 20.], &dots_cfg, Some('\x7f'), None, Some([5, 0]));
        assert_eq!(fx.splashes.last().unwrap().1, [55., 10.]);
        assert!(fx.burst.iter().all(|p| p.color.g >= 0.8 && p.color.r == 0. && p.color.b == 0.));

        fx.burst.clear();
        fx.pulse_at(1, Some(&before), [10., 20.], &dots_cfg, Some('\x08'), None, Some([5, 1]));
        assert_eq!(fx.splashes.last().unwrap().1, [45., 30.]);
        assert!(fx.burst.iter().all(|p| p.color.r >= 0.8 && p.color.g >= 0.8 && p.color.b >= 0.8));
    }

    /// L173-188: every particle preset caps 100×64 bursts at 2048, expires back
    /// to empty/idle as time advances, and clears immediately when ownership
    /// switches to another pane.
    #[test]
    fn all_particle_presets_stay_bounded_expire_to_idle_and_cancel_on_owner_switch() {
        use std::time::Duration;

        let frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [4, 2],
            "input_modes": [], "kitty_keys": 0, "lines": []
        }))
        .unwrap();
        let frame = Rc::new(frame);
        let cell = [10., 20.];
        let sheet = [0., 0., 800., 480.];
        let preset_settings = |preset: &str, amount: i64| {
            let mut cfg = Settings::default();
            cfg.effects = serde_json::from_value(json!({
                "terminal": {"typing_particles": {"preset": preset, "amount": amount, "scale": 1.0}}
            }))
            .unwrap();
            cfg
        };

        // 1. Sparks (`embers`): 100 × 64 capped at 2048, emit active sparks, then 20 × 250 ms steps expire to idle.
        {
            let cfg = preset_settings("sparks", 64);
            let mut fx = TerminalFx::default();
            for _ in 0..100 {
                fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
            }
            assert_eq!(fx.embers.len(), 2048, "sparks stay bounded at 2048");
            let active = fx.frame(1, &frame, cell, sheet, &cfg, 1.);
            assert!(
                !active.sparks.is_empty() && active.active,
                "sparks emit active instances before expiring"
            );
            let mut now = fx.last.unwrap();
            for _ in 0..20 {
                now += Duration::from_millis(250);
                fx.embers.retain_mut(|ember| ember.advance(now, None, 1.).is_some());
            }
            assert!(fx.embers.is_empty(), "sparks expire completely after 5 s");
            fx.ripple.last_key = None;
            fx.splashes.clear();
            let idle = fx.frame(1, &frame, cell, sheet, &cfg, 1.);
            assert!(
                idle.sparks.is_empty() && !idle.active,
                "sparks settle idle once expired"
            );
        }

        // 2. Fireworks (`fireworks`): 100 × 64 stays <= 2048 through shell split and expires to idle.
        {
            let cfg = preset_settings("fireworks", 64);
            let mut fx = TerminalFx::default();
            for _ in 0..100 {
                fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
            }
            assert!(!fx.fireworks.is_empty() && fx.fireworks.len() <= 2048);
            let mut now = fx.ripple.last_key.unwrap();
            let mut saw_dots = false;
            let mut last_paint = super::Paint::default();
            for _ in 0..20 {
                now += Duration::from_millis(250);
                let mut paint = super::Paint::default();
                fx.paint_fireworks(now, &mut paint);
                assert!(fx.fireworks.len() <= 2048, "fireworks fragments stay bounded at 2048");
                saw_dots |= !paint.particle_dots.is_empty();
                last_paint = paint;
            }
            assert!(saw_dots, "fireworks emitted visible dots before expiring");
            assert!(fx.fireworks.is_empty() && last_paint.particle_dots.is_empty() && !last_paint.active);
        }

        // 3. Dots, Flames, Glitter (`burst`): 100 × 64 capped at 2048, emit active particles, and settle idle once expired.
        for preset in ["dots", "flames", "glitter"] {
            let cfg = preset_settings(preset, 64);
            let mut fx = TerminalFx::default();
            for _ in 0..100 {
                fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
            }
            assert_eq!(fx.burst.len(), 2048, "{preset} stays bounded at 2048");
            let active = fx.frame(1, &frame, cell, sheet, &cfg, 1.);
            assert!(active.active, "{preset} is active before expiring");
            if preset == "glitter" {
                assert!(
                    !active.glitter.is_empty() && active.particle_dots.is_empty(),
                    "{preset} emits visible glitter before expiring"
                );
            } else {
                assert!(
                    !active.particle_dots.is_empty() && active.glitter.is_empty(),
                    "{preset} emits visible dots before expiring"
                );
            }
            // A frame stall advances even a newly emitted particle by at most 250 ms.
            let past = std::time::Instant::now() - Duration::from_secs(1);
            fx.last = None;
            for spark in &mut fx.burst {
                spark.start = past;
                spark.life = 0.5;
            }
            let stalled = fx.frame(1, &frame, cell, sheet, &cfg, 1.);
            assert_eq!(stalled.particle_dots.len() + stalled.glitter.len(), 2048, "{preset}");
            let now = fx.last.unwrap();
            assert_eq!(now.duration_since(fx.burst[0].start), Duration::from_millis(250));
            for spark in &mut fx.burst {
                if let Some(past) = spark.start.checked_sub(Duration::from_secs(2)) {
                    spark.start = past;
                } else {
                    spark.life = 0.;
                }
            }
            fx.ripple.last_key = None;
            fx.splashes.clear();
            let paint = fx.frame(1, &frame, cell, sheet, &cfg, 1.);
            assert!(fx.burst.is_empty(), "{preset} burst expires cleanly");
            assert!(
                paint.particle_dots.is_empty() && paint.glitter.is_empty() && !paint.active,
                "{preset} paints nothing and settles idle once expired"
            );
        }

        // 4. None emits zero particles.
        {
            let cfg = preset_settings("none", 64);
            let mut fx = TerminalFx::default();
            for _ in 0..10 {
                fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
            }
            assert!(fx.embers.is_empty() && fx.burst.is_empty() && fx.fireworks.is_empty());
        }

        // 5. Switching pane ownership cancels active particles immediately and leaves frame idle.
        for preset in ["sparks", "dots", "fireworks"] {
            let cfg = preset_settings(preset, 6);
            let mut fx = TerminalFx::default();
            fx.pulse(1, Some(&frame), cell, &cfg, Some('x'), None);
            assert!(!fx.embers.is_empty() || !fx.burst.is_empty() || !fx.fireworks.is_empty());
            let paint = fx.frame(2, &frame, cell, sheet, &cfg, 1.);
            assert!(fx.embers.is_empty() && fx.burst.is_empty() && fx.fireworks.is_empty());
            assert!(fx.splashes.is_empty() && paint.sparks.is_empty() && paint.particle_dots.is_empty());
            assert!(paint.glitter.is_empty() && paint.wave.is_none() && !paint.active);
        }
    }

    #[test]
    fn cursor_trail_defaults_to_lightning_three_ms_and_bridges_style_options() {
        use super::{ConfigTrailStyle, CursorTrailMode, Quad};
        use std::time::Duration;

        let defaults = Settings::default();
        assert_eq!(CursorTrailMode::current(&defaults), CursorTrailMode(Some(ConfigTrailStyle::Lightning)));

        let mut off = Settings::default();
        off.effects = serde_json::from_value(json!({
            "terminal": {"cursor_trail": {"delay_ms": 0}}
        }))
        .unwrap();
        assert_eq!(CursorTrailMode::current(&off), CursorTrailMode(None));

        let mut frame: Frame = serde_json::from_value(json!({
            "columns": 80, "rows": 24, "foreground": "#ffffff", "background": "#121212",
            "title": "", "exited": false, "font_size": 14, "cursor": [0, 0],
            "input_modes": [], "kitty_keys": 0, "lines": []
        }))
        .unwrap();
        let cell = [10., 20.];
        let sheet = [0., 0., 800., 480.];

        // Explicit Off (`delay_ms = 0`) emits no trail geometry.
        let mut off_fx = TerminalFx::default();
        off_fx.frame(1, &frame, cell, sheet, &off, 1.);
        frame.cursor = vec![20, 0];
        off_fx.frame(1, &frame, cell, sheet, &off, 1.);
        off_fx.last = Some(Instant::now() - Duration::from_millis(10));
        let off_paint = off_fx.frame(1, &frame, cell, sheet, &off, 1.);
        assert!(off_paint.lightning.is_none() && off_paint.quads.is_empty());

        // Default config uses Lightning with 3 ms stability delay.
        frame.cursor = vec![0, 0];
        let mut default_fx = TerminalFx::default();
        default_fx.frame(1, &frame, cell, sheet, &defaults, 1.);
        frame.cursor = vec![20, 0];
        default_fx.last = Some(Instant::now());
        default_fx.frame(1, &frame, cell, sheet, &defaults, 1.);
        default_fx.last = Some(Instant::now() - Duration::from_millis(2));
        assert!(default_fx.frame(1, &frame, cell, sheet, &defaults, 1.).lightning.is_none());
        default_fx.last = Some(Instant::now() - Duration::from_micros(1500));
        assert!(default_fx.frame(1, &frame, cell, sheet, &defaults, 1.).lightning.is_some());

        // Configured Lightning duration (0.8 s) and glow_width (12.0) bridge into uniforms.
        let mut custom = Settings::default();
        custom.effects = serde_json::from_value(json!({
            "terminal": {"cursor_trail": {
                "style": "lightning",
                "delay_ms": 1,
                "lightning": {"duration": 0.8, "glow_width": 12.0}
            }}
        }))
        .unwrap();
        frame.cursor = vec![0, 0];
        let mut custom_fx = TerminalFx::default();
        custom_fx.frame(1, &frame, cell, sheet, &custom, 1.);
        frame.cursor = vec![20, 0];
        custom_fx.last = Some(Instant::now());
        custom_fx.frame(1, &frame, cell, sheet, &custom, 1.);
        custom_fx.last = Some(Instant::now() - Duration::from_millis(5));
        let start_bolt = custom_fx.frame(1, &frame, cell, sheet, &custom, 1.).lightning.unwrap();
        assert_eq!(start_bolt.shape[2], 12.0);
        // Past the 140 ms default duration, an 800 ms Lightning bolt remains active.
        custom_fx.last = Some(Instant::now() - Duration::from_millis(200));
        let mid_bolt = custom_fx.frame(1, &frame, cell, sheet, &custom, 1.).lightning.unwrap();
        assert!(mid_bolt.age > 0.2 && mid_bolt.age < 0.5, "unexpected lightning age {}", mid_bolt.age);

        // Smear decay [0.2, 0.8] bridges without scaling and lags further behind [0.1, 0.4].
        let run_smear = |decay: [f64; 2]| -> Quad {
            let mut cfg = Settings::default();
            cfg.effects = serde_json::from_value(json!({
                "terminal": {"cursor_trail": {"style": "smear", "delay_ms": 1, "decay": decay}}
            }))
            .unwrap();
            let mut f = frame.clone();
            f.cursor = vec![0, 0];
            let mut fx = TerminalFx::default();
            fx.frame(1, &f, cell, sheet, &cfg, 1.);
            f.cursor = vec![20, 0];
            fx.last = Some(Instant::now());
            fx.frame(1, &f, cell, sheet, &cfg, 1.);
            fx.last = Some(Instant::now() - Duration::from_millis(20));
            fx.frame(1, &f, cell, sheet, &cfg, 1.).quads.pop().unwrap()
        };
        let min_x = |q: &Quad| q.points.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let slow = min_x(&run_smear([0.2, 0.8]));
        let fast = min_x(&run_smear([0.1, 0.4]));
        assert!(slow < fast, "expected slower decay {slow} < faster decay {fast}");
        assert!(
            (25.0..40.0).contains(&slow),
            "expected unscaled [0.2, 0.8] smear trailing x near 31.8 px, got {slow}",
        );
    }

    #[test]
    fn cursor_trail_menu_persists_selection_and_preserves_other_trail_fields() {
        use super::{
            ConfigTrailStyle, CursorTrailMode, apply_cursor_trail_mode, remember_cursor_trail,
        };
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::{config, remembered};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        std::fs::write(
            &path,
            "[effects.terminal.cursor_trail]\ndecay = [0.2, 0.8]\n",
        )
        .unwrap();

        let mut settings = Settings::default();
        let mut saved_delay = 1;

        let patch = apply_cursor_trail_mode(
            &mut settings,
            &mut saved_delay,
            &CursorTrailMode(Some(ConfigTrailStyle::Smear)),
        );
        remember_cursor_trail(&path, patch).unwrap();
        let reloaded = remembered::load(
            &[],
            Some(path.as_path()),
            Platform::Macos,
            &config::Dirs::default(),
        )
        .unwrap()
        .settings;
        assert_eq!(
            CursorTrailMode::current(&reloaded),
            CursorTrailMode(Some(ConfigTrailStyle::Smear))
        );
        let trail = reloaded
            .effects
            .as_ref()
            .unwrap()
            .terminal
            .as_ref()
            .unwrap()
            .cursor_trail
            .as_ref()
            .unwrap();
        assert_eq!(trail.delay_ms, Some(3));
        assert_eq!(trail.decay, Some([0.2, 0.8]));

        // Switching Off persists delay_ms = 0 without erasing the remembered style or decay.
        let off_patch =
            apply_cursor_trail_mode(&mut settings, &mut saved_delay, &CursorTrailMode(None));
        assert_eq!(off_patch.style, None);
        assert_eq!(off_patch.delay_ms, Some(0));
        remember_cursor_trail(&path, off_patch).unwrap();
        let reloaded = remembered::load(
            &[],
            Some(path.as_path()),
            Platform::Macos,
            &config::Dirs::default(),
        )
        .unwrap()
        .settings;
        assert_eq!(CursorTrailMode::current(&reloaded), CursorTrailMode(None));
        let trail = reloaded
            .effects
            .as_ref()
            .unwrap()
            .terminal
            .as_ref()
            .unwrap()
            .cursor_trail
            .as_ref()
            .unwrap();
        assert_eq!(trail.style, Some(ConfigTrailStyle::Smear));
        assert_eq!(trail.delay_ms, Some(0));
        assert_eq!(trail.decay, Some([0.2, 0.8]));
    }
}

#[cfg(native_metal)]
mod sheet_filter;
#[cfg(not(native_metal))]
mod spark_pass_wgpu;

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) use spark_pass_wgpu::sweep_targets;

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn clear_wgpu_targets() {
    spark_pass_wgpu::clear_targets();
}

#[cfg(target_os = "android")]
pub(crate) fn clear_wgpu_cache() {
    spark_pass_wgpu::clear_cache();
}
#[cfg(test)]
mod lightning_parity;
mod sheet_warp;

pub(super) mod control;
mod tints;
mod sheet_shade;

mod fireworks;
mod sparks;

/// The spark optics for a resolved Flat 3D lens on a `canvas` (logical px):
/// none without blur.
fn spark_lens(resolved: flat_world::ResolvedLens, canvas: [f32; 2]) -> Option<sparks::Lens> {
    let canvas_w = canvas[0].max(1.);
    let canvas_h = canvas[1].max(1.);
    let (extent, _) = flat_world::wall_extent(graffitty_scene_core::glam::Vec2::new(canvas_w, canvas_h));
    (resolved.blur_radius > 0.).then_some(sparks::Lens {
        focus_depth: resolved.focus_depth.max(0.051),
        blur_radius: resolved.blur_radius,
        world_per_px: extent.y / canvas_h,
    })
}
mod remote_input;

#[cfg(all(retained_ink, not(native_metal)))]
mod ink_wgpu;
#[cfg(all(retained_ink, not(native_metal)))]
pub(crate) use ink_wgpu::paint_terminal_viewport;

#[cfg(retained_ink)]
struct ViewportRaster {
    backing: f32,
    clip: Bounds<Pixels>,
    grid: Bounds<Pixels>,
    native: f32,
    source_scale: f32,
}

/// A padded crop changes interpolation across the entire quad. Match the
/// retained texel grid when active output stops or the camera starts moving.
#[cfg(retained_ink)]
fn plain_raster(
    grid: Option<([u16; 2], [f32; 2])>,
    native: f32,
    backing: f32,
    scale: f32,
    source_scale: f32,
) -> Option<([u64; 2], Bounds<Pixels>)> {
    let (size, cell) = grid?;
    if source_scale != native / scale {
        return None;
    }
    let extent = super::terminal_cache::grid_extent(size, cell, native)?;
    Some((extent, super::terminal_cache::grid_bounds(extent, backing)))
}

/// The largest source scale up to `scale` whose rows, `pitch` points apart,
/// start on whole texels. This scale follows the camera, so fractional rows
/// would each round their own way in every frame of a zoom, and shake.
#[cfg(any(retained_ink, test))]
fn whole_rows(scale: f32, pitch: f32) -> f32 {
    let rows = (scale * pitch).floor();
    if rows >= 1. { rows / pitch } else { scale }
}

#[cfg(test)]
mod whole_rows_tests {
    use super::whole_rows;

    #[test]
    fn a_size_limited_terminal_keeps_every_row_on_whole_texels_through_a_zoom() {
        for step in 0..400 {
            let (pitch, budget) = (18.5 * (1. + step as f32 * 0.002), 2.37 - step as f32 * 0.001);
            let scale = whole_rows(budget, pitch);
            assert!(scale <= budget && scale > budget * 0.95, "{scale} of {budget}");
            for row in 0..60 {
                let top = row as f32 * pitch * scale;
                assert!((top - top.round()).abs() < 0.01, "row {row} starts at {top}");
            }
        }
        assert_eq!(whole_rows(0.01, 18.), 0.01, "rows under one texel keep their scale");
    }
}

#[cfg(retained_ink)]
fn viewport_raster(bounds: Bounds<Pixels>, scale: f32, pitch: f32, window: &Window) -> Option<ViewportRaster> {
    let backing = window.scale_factor();
    let view = window.viewport_size();
    let clip = window.content_mask().bounds.intersect(&Bounds::new(point(px(0.), px(0.)), view));
    let grid = bounds.intersect(&clip);
    // The grid itself can be just outside the clip while its filter still reaches inside.
    if clip.is_empty() || grid.size.height <= px(0.) || bounds.right() <= clip.left() {
        return None;
    }

    // Budget the source including any visible left gutter and the bilinear tap padding.
    let width = f32::from(grid.right() - clip.left()).ceil();
    let height = f32::from(grid.size.height).ceil();
    let native = super::terminal::glyph_strike(backing * scale);
    let budget = (8189. / width.max(height))
        .min((4_000_000. / ((width + 3.) * (height + 3.))).sqrt());
    let source_scale = if budget < native / scale { whole_rows(budget, pitch) } else { native / scale };
    Some(ViewportRaster { backing, clip, grid, native, source_scale })
}

#[cfg(retained_ink)]
fn first_ink_pixel(edge: f32, backing: f32, source_scale: f32, local: bool) -> f32 {
    let density = backing.max(1.);
    // Invert the two bilinear lookups in sheet.metal. The first ink texel
    // contributes up to one source texel left of its center. The first world
    // texel it reaches contributes up to one world texel left of its center.
    let source_support = if local {
        edge - 0.5 / source_scale
    } else {
        ((edge * backing).floor() - 0.5) / backing
    };
    let first_world = (source_support * density - 0.5).floor() + 1.;
    ((first_world - 0.5) / density + 0.5).floor()
}

#[cfg(native_metal)]
pub(crate) fn paint_terminal_viewport(
    workspace: super::mod_panel::Workspace,
    retained: Option<super::terminal_cache::Ink>,
    bounds: Bounds<Pixels>,
    bg: Rgba,
    pane_fill: Rgba,
    plain_grid: Option<([u16; 2], [f32; 2])>,
    mut fx: Paint,
    scale: f32,
    pitch: f32,
    window: &mut Window,
    mut paint: impl FnMut(std::ops::Range<usize>, &Paint, Bounds<Pixels>, f32, &mut Window),
) {
    let Some(ViewportRaster { backing, clip, grid, native, source_scale }) =
        viewport_raster(bounds, scale, pitch, window) else { return };
    // A matching density still needs a pane-local texture if the two texel
    // grids have different origins. Preserve its phase through the world pass.
    let fractional_origin = [bounds.left(), bounds.top()].into_iter().any(|edge| {
        let device = f32::from(edge) * backing;
        (device - device.round()).abs() > 0.001
    });
    let local = (source_scale - backing).abs() > 0.001 || fractional_origin;
    // The flat world draws the terminal at the display's own density.
    let density = backing.max(1.);

    let first_pixel = first_ink_pixel(f32::from(bounds.left()), backing, source_scale, local);
    let left = grid.left().min(px(first_pixel)).max(clip.left());
    let visible = Bounds::from_corners(point(left, grid.top()), grid.bottom_right());
    if visible.is_empty() { return; }
    let target = visible.map(|v| px((f32::from(v) * backing).round() / backing));
    if target.is_empty() { return; }
    let ratio = [density; 2];
    // Sample in the window's world-viewport grid, including when the pane is clipped.
    let origin = [0.; 2];
    let world_offset = [target.left(), target.top()].map(|v| {
        let texel = (f32::from(v) * density).floor() - 1.;
        texel - texel.rem_euclid(2.)
    });
    let world_size = [target.size.width, target.size.height]
        .map(|n| (f32::from(n) * density).ceil() as u64 + 4);
    let uniforms = [
        ratio[0],
        ratio[1],
        backing,
        0.,
        origin[0],
        origin[1],
        f32::from(target.left()),
        f32::from(target.top()),
        bg.r,
        bg.g,
        bg.b,
        1.,
    ];
    let lightning = fx.lightning.take();
    let wave = fx.wave.take();
    let sheet = sheet_warp::Uniforms::new(wave.as_ref(), bounds, target, backing, scale);
    // Paint cropped terminal texels at the sheet density before presenting them at the camera zoom.
    let crop = (target.origin - bounds.origin).map(|v| px((f32::from(v) * source_scale).floor() - 1.));
    let extent = local.then(|| [target.size.width, target.size.height].map(|v| (f32::from(v) * source_scale).ceil() as u64 + 3));
    let raster_bounds = Bounds::new(crop.map(|v| -v / backing), bounds.size.map(|v| v * (source_scale / backing)));
    let input_map = if local {
        [source_scale / backing, -f32::from(bounds.left()) * source_scale - f32::from(crop.x),
         -f32::from(bounds.top()) * source_scale - f32::from(crop.y)]
    } else { [1., 0., 0.] };
    let replay = |input_map| {
        let lightning = &lightning;
        let sheet = &sheet;
        let uniforms = &uniforms;
        crate::objc2_bridge::filter(move |source, commands| {
            sheet_filter::viewport_replay(
                source,
                commands,
                workspace,
                world_size,
                world_offset,
                [target.size.width, target.size.height]
                    .map(|v| (f32::from(v) * backing).round() as u64),
                uniforms,
                sheet, input_map, pane_fill,
                lightning.as_ref().map(|bolt| (bolt, scale, [f32::from(bounds.left()) - origin[0], f32::from(bounds.top()) - origin[1]])),
            )
        })
    };
    if lightning.is_none() && wave.is_none() {
        let map = [native / (scale * backing), -f32::from(bounds.left()) * native / scale,
            -f32::from(bounds.top()) * native / scale];
        if let Some(ink) = retained
            && let Some(source) = super::terminal_cache::capture(ink, native, window,
                |rows, bounds, scale, win| paint(rows, &fx, bounds, scale, win))
            && window.paint_cached_layer(target, &source, replay(map))
        {
            return;
        }
        if let Some((extent, grid)) = plain_raster(plain_grid, native, backing, scale, source_scale) {
            window.paint_filtered_layer(target, Some(extent), |use_local, window| {
                if use_local {
                    window.with_projected_glyph_ink(bounds.origin, backing / source_scale, |win| {
                        paint(0..usize::MAX, &fx, grid, native / backing, win);
                    });
                } else {
                    paint(0..usize::MAX, &fx, bounds, scale, window);
                }
            }, replay(map));
            return;
        }
    }
    window.paint_filtered_layer(target, extent, |use_local, window| {
        if use_local {
            let origin = bounds.origin + crop.map(|v| v / source_scale);
            window.with_projected_glyph_ink(origin, backing / source_scale, |win| {
                paint(0..usize::MAX, &fx, raster_bounds, source_scale * scale / backing, win);
            });
        }
        else { paint(0..usize::MAX, &fx, bounds, scale, window); }
    }, replay(input_map));
}
