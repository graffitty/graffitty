//! Typed world effects and bounded cursor geometry in canonical terminal pixels.
use anyhow::{Result, ensure};
use glam::Vec2;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Particles {
    None,
    Dots,
    Fireworks,
    Flames,
    Glitter,
    #[default]
    Sparks,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrailStyle {
    #[default]
    None,
    Smear,
    Blaze,
    Lightning,
}
/// Godot `scene.tab_switch.effect`: none or scatter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabTransition {
    /// Content changes at once; the camera still flies to the destination.
    None,
    /// Dust plus a density-dependent share of intact flying letters.
    #[default]
    Scatter,
}
impl TabTransition {
    pub const ALL: [Self; 2] = [Self::None, Self::Scatter];
    /// Godot's config/command value.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Scatter => "scatter",
        }
    }
    /// Godot's menu label (View › Tab Transition › …), a localization key.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Scatter => "Scatter",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.name() == name)
    }
    pub fn animated(self) -> bool {
        self != Self::None
    }
    pub fn dust(self) -> bool {
        self == Self::Scatter
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BlazeConfig {
    pub duration_ms: Option<u32>,
    pub color: String,
    pub accent_color: String,
}
impl Default for BlazeConfig {
    fn default() -> Self {
        Self {
            duration_ms: None,
            color: "#ffb929".into(),
            accent_color: "#ff0000".into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightningConfig {
    pub duration_ms: Option<u32>,
    pub color: String,
    pub glow_color: String,
    pub jaggedness: f32,
    pub core_width: f32,
    pub glow_width: f32,
}
impl Default for LightningConfig {
    fn default() -> Self {
        Self {
            duration_ms: None,
            color: "#ffb929".into(),
            glow_color: "#bd0000".into(),
            jaggedness: 0.085,
            core_width: 1.15,
            glow_width: 5.5,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrailConfig {
    pub style: TrailStyle,
    pub blaze: BlazeConfig,
    pub lightning: LightningConfig,
    pub delay_ms: u32,
    pub decay: [f32; 2],
    pub threshold: [f32; 2],
    pub duration_ms: u32,
    pub color: String,
    pub width: f32,
    pub jaggedness: f32,
}
impl Default for TrailConfig {
    fn default() -> Self {
        Self {
            style: TrailStyle::None,
            blaze: Default::default(),
            lightning: Default::default(),
            delay_ms: 40,
            decay: [0.1, 0.4],
            threshold: [2., 2.],
            duration_ms: 400,
            color: "#00000000".into(),
            width: 5.5,
            jaggedness: 0.085,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub intensity: f32,
    pub zoom: f32,
    pub tilt_degrees: f32,
    pub enter_ms: u32,
    pub hold_ms: u32,
    pub leave_ms: u32,
    pub ripple_degrees: f32,
    pub curvature_degrees: f32,
    pub particles: Particles,
    pub particle_amount: u32,
    pub particle_scale: f32,
    pub particle_speed: f32,
    pub particle_lifetime: f32,
    pub cursor_trail: TrailConfig,
    pub drift_pixels: f32,
    pub drift_speed: f32,
    pub shake_pixels: f32,
    pub shake_seconds: f32,
    pub follow_threshold: [f32; 2],
    pub overscroll: f32,
    pub ripple_wavelength: f32,
    pub ripple_falloff: f32,
    pub ripple_speed: f32,
    pub splash_scale: f32,
    pub splash_speed: f32,
    pub splash_life: f32,
    pub dof_blur_amount: f32,
    pub dof_tint: String,
    pub dof_tint_strength: f32,
    pub lighting_strength: f32,
    pub lighting_minimum: f32,
    pub lighting_maximum: f32,
    pub corner_radius: f32,
    pub edge_blur: f32,
    pub edge_shadow: f32,
    pub edge_shadow_width: f32,
    pub content_gloss: f32,
    pub tab_transition: TabTransition,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            intensity: 1.,
            zoom: 2.0,
            tilt_degrees: 18.,
            enter_ms: 800,
            hold_ms: 1500,
            leave_ms: 2500,
            ripple_degrees: 1.5,
            curvature_degrees: 3.,
            particles: Particles::Sparks,
            particle_amount: 12,
            particle_scale: 1.,
            particle_speed: 1.,
            particle_lifetime: 1.,
            cursor_trail: Default::default(),
            drift_pixels: 20.,
            drift_speed: 2.,
            shake_pixels: 0.,
            shake_seconds: 0.18,
            follow_threshold: [0.7, 0.7],
            overscroll: 1.,
            ripple_wavelength: 0.35,
            ripple_falloff: 0.3,
            ripple_speed: 2.5,
            splash_scale: 2.5,
            splash_speed: 900.,
            splash_life: 1.1,
            dof_blur_amount: 0.125,
            dof_tint: "#6f5fa8".into(),
            dof_tint_strength: 0.2,
            lighting_strength: 1.8,
            lighting_minimum: 0.,
            lighting_maximum: 1.4,
            corner_radius: 18.,
            edge_blur: 32.,
            edge_shadow: 0.,
            edge_shadow_width: 48.,
            content_gloss: 0.,
            tab_transition: TabTransition::default(),
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        for (value, min, max, name) in [
            (self.intensity, 0., 2., "Intensity"),
            (self.zoom, 1., 3., "Typing zoom"),
            (self.tilt_degrees, 0., 90., "Tilt"),
            (self.ripple_degrees, 0., 5., "Ripple"),
            (self.curvature_degrees, 0., 15., "Curvature"),
            (self.particle_scale, 0.01, 100., "Particle scale"),
            (self.particle_speed, 0.05, 8., "Particle speed"),
            (self.particle_lifetime, 0.05, 8., "Particle lifetime"),
            (self.drift_pixels, 0., 10000., "Camera drift"),
            (self.drift_speed, 0., 100., "Drift speed"),
            (self.shake_pixels, 0., 10000., "Camera shake"),
            (self.shake_seconds, 0., 60., "Shake duration"),
            (
                self.follow_threshold[0],
                0.,
                1.,
                "Horizontal follow threshold",
            ),
            (
                self.follow_threshold[1],
                0.,
                1.,
                "Vertical follow threshold",
            ),
            (self.overscroll, 0., 10., "Overscroll"),
            (self.ripple_wavelength, 0.001, 100., "Ripple wavelength"),
            (self.ripple_falloff, 0.001, 100., "Ripple falloff"),
            (self.ripple_speed, 0., 100., "Ripple speed"),
            (self.splash_scale, 0., 100., "Splash scale"),
            (self.splash_speed, 0., 10000., "Splash speed"),
            (self.splash_life, 0.001, 60., "Splash life"),
            (self.dof_blur_amount, 0., 10., "Depth of field"),
            (self.dof_tint_strength, 0., 1., "Defocus tint"),
            (self.lighting_strength, 0., 10., "Ink lighting"),
            (
                self.lighting_minimum,
                0.,
                self.lighting_maximum,
                "Minimum ink light",
            ),
            (self.lighting_maximum, 0., 10., "Maximum ink light"),
            (self.corner_radius, 0., 10000., "Corner radius"),
            (self.edge_blur, 0., 10000., "Edge blur"),
            (self.edge_shadow, 0., 1., "Edge shadow"),
            (self.edge_shadow_width, 0., 10000., "Edge shadow width"),
            (self.content_gloss, 0., 1., "Content gloss"),
        ] {
            ensure!(
                value.is_finite() && (min..=max).contains(&value),
                "{name} must be {min}–{max}"
            );
        }
        ensure!(
            (1..=2048).contains(&self.particle_amount),
            "Particle amount must be 1–2048"
        );
        ensure!(
            (1..=10000).contains(&self.enter_ms)
                && (1..=10000).contains(&self.leave_ms)
                && self.hold_ms <= 10000,
            "Effect timing is outside 1–10000 ms (hold may be zero)"
        );
        crate::color::rgba(&self.dof_tint)?;
        let t = &self.cursor_trail;
        ensure!(
            t.delay_ms <= 10000 && (1..=60000).contains(&t.duration_ms),
            "Invalid cursor trail timing"
        );
        ensure!(
            t.decay
                .iter()
                .all(|v| v.is_finite() && (0.001..=60.).contains(v))
                && t.decay[0] <= t.decay[1],
            "Trail decay must be ordered within 0.001–60 seconds"
        );
        ensure!(
            t.threshold
                .iter()
                .all(|v| v.is_finite() && (0.0..=10000.).contains(v)),
            "Invalid cursor trail threshold"
        );
        ensure!(
            t.width.is_finite()
                && (0.1..=30.).contains(&t.width)
                && t.jaggedness.is_finite()
                && (0.0..=0.5).contains(&t.jaggedness),
            "Invalid trail width or jaggedness"
        );
        for value in [
            &t.color,
            &t.blaze.color,
            &t.blaze.accent_color,
            &t.lightning.color,
            &t.lightning.glow_color,
        ] {
            crate::color::rgba(value)?;
        }
        for value in [t.blaze.duration_ms, t.lightning.duration_ms]
            .into_iter()
            .flatten()
        {
            let (min, max) = TrailConfig::STYLE_SECONDS;
            ensure!(
                (min..=max).contains(&(f64::from(value) / 1000.)),
                "Trail style duration must be 1–60000 ms"
            );
        }
        for (value, name) in [
            (t.lightning.core_width, "core width"),
            (t.lightning.glow_width, "glow width"),
        ] {
            let (min, max) = TrailConfig::LIGHTNING_WIDTH;
            ensure!(
                (min as f32..=max as f32).contains(&value),
                "Lightning {name} must be 0.001–100"
            );
        }
        let (min, max) = TrailConfig::LIGHTNING_JAGGEDNESS;
        ensure!(
            (min as f32..=max as f32).contains(&t.lightning.jaggedness),
            "Invalid lightning jaggedness"
        );
        Ok(())
    }
}

#[cfg(test)]
mod config_tests {
    use super::{Config, TabTransition};

    #[test]
    fn tab_transition_defaults_to_godot_scatter_and_round_trips() {
        assert_eq!(Config::default().tab_transition, TabTransition::Scatter);
        for effect in TabTransition::ALL {
            let json = serde_json::to_value(effect).unwrap();
            assert_eq!(json, effect.name());
            assert_eq!(TabTransition::from_name(effect.name()), Some(effect));
            assert_eq!(
                serde_json::from_value::<TabTransition>(json).unwrap(),
                effect
            );
        }
        // Older saved effects have no tab_transition key.
        let mut saved = serde_json::to_value(Config::default()).unwrap();
        saved.as_object_mut().unwrap().remove("tab_transition");
        assert_eq!(
            serde_json::from_value::<Config>(saved)
                .unwrap()
                .tab_transition,
            TabTransition::Scatter
        );
        // Removed choices are rejected.
        for legacy in ["dust_scatter", "dust", "push_pull"] {
            assert!(TabTransition::from_name(legacy).is_none());
            assert!(serde_json::from_value::<TabTransition>(legacy.into()).is_err());
        }
        assert!(TabTransition::from_name("shatter").is_none());
    }
}
impl TrailConfig {
    pub const STYLE_SECONDS: (f64, f64) = (0.001, 60.);
    pub const LIGHTNING_WIDTH: (f64, f64) = (0.001, 100.);
    pub const LIGHTNING_JAGGEDNESS: (f64, f64) = (0., 1.);

    /// Convert client settings into the units and range used by the renderer.
    pub fn style_duration_ms(seconds: f64) -> u32 {
        let (min, max) = Self::STYLE_SECONDS;
        (seconds.max(min).min(max) * 1000.).round() as u32
    }

    pub fn lightning_width(width: f64) -> f32 {
        let (min, max) = Self::LIGHTNING_WIDTH;
        width.max(min).min(max) as f32
    }

    pub fn lightning_jaggedness(value: f64) -> f32 {
        let (min, max) = Self::LIGHTNING_JAGGEDNESS;
        value.max(min).min(max) as f32
    }

    fn duration(&self) -> f32 {
        let value = match self.style {
            TrailStyle::Blaze => self.blaze.duration_ms,
            TrailStyle::Lightning => self.lightning.duration_ms,
            _ => None,
        };
        value.unwrap_or_else(|| {
            if self.duration_ms != 400 {
                self.duration_ms
            } else if self.style == TrailStyle::Lightning {
                140
            } else {
                500
            }
        }) as f32
            / 1000.
    }
}
fn effect_color(value: &str) -> [f32; 4] {
    crate::color::rgba(value)
        .unwrap_or([255; 4])
        .map(|c| c as f32 / 255.)
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cursor {
    pub owner: u64,
    pub grid: [u16; 2],
    /// Terminal column and row, independent of cursor shape and font metrics.
    pub position: [u16; 2],
    pub center: [f32; 2],
    pub size: [f32; 2],
    pub cell: [f32; 2],
    pub color: [f32; 4],
}
#[derive(Clone)]
pub struct Quad {
    pub points: [[f32; 2]; 4],
    pub color: [f32; 4],
}
#[derive(Default)]
pub struct Trail {
    pending: Option<[u16; 2]>,
    target: Option<Cursor>,
    previous: Option<Cursor>,
    corners: [Vec2; 4],
    stable: f32,
    age: f32,
    active: bool,
    seed: u32,
}
fn corners(cursor: Cursor) -> [Vec2; 4] {
    let c = Vec2::from_array(cursor.center);
    let s = Vec2::from_array(cursor.size) * 0.5;
    [
        c + Vec2::new(s.x, -s.y),
        c - s,
        c + Vec2::new(-s.x, s.y),
        c + s,
    ]
}
/// Kitty's four-corner smear step (`kitty/cursor_trail.c`). Corners run
/// top-right, top-left, bottom-left, bottom-right. Leading corners use
/// `decay[0]` seconds and trailing corners `decay[1]`, independent of frame
/// rate. Points may be in any unit; `pixels` converts one unit to pixels, so
/// Godot passes cells with its cell size and GPUI passes pixels with `ONE`.
/// Returns whether any corner is still half a pixel or more from `target`.
pub fn advance_corners(corners: &mut [Vec2; 4], target: [Vec2; 4], dt: f32, decay: [f32; 2], pixels: Vec2) -> bool {
    let center = (target[0] + target[2]) * 0.5;
    let dots: [f32; 4] = std::array::from_fn(|i| {
        ((target[i] - corners[i]) * pixels)
            .normalize_or_zero()
            .dot(((target[i] - center) * pixels).normalize_or_zero())
    });
    let low = dots.iter().copied().fold(f32::INFINITY, f32::min);
    let high = dots.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let dt = dt.max(0.);
    for i in 0..4 {
        let mix = if high - low < 0.00001 { 0. } else { (dots[i] - low) / (high - low) };
        let seconds = (decay[1] + (decay[0] - decay[1]) * mix).max(0.001);
        corners[i] = corners[i].lerp(target[i], 1. - 2_f32.powf(-10. * dt / seconds));
    }
    (0..4).any(|i| ((corners[i] - target[i]) * pixels).abs().max_element() >= 0.5)
}
impl Trail {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn active(&self) -> bool {
        self.active
    }
    /// A suppressed move may still need one tick after the old trail expires
    /// to settle the new position without emitting another trail.
    pub fn needs_frame(&self) -> bool {
        self.active || self.target.map(|c| c.position) != self.pending
    }
    /// Advance the shared cursor state for a renderer that shades the bolt per fragment.
    pub fn update_lightning(
        &mut self,
        config: &TrailConfig,
        cursor: Option<Cursor>,
        dt: f32,
        emit_trail: bool,
    ) -> Option<(Cursor, Cursor, u32, f32)> {
        debug_assert_eq!(config.style, TrailStyle::Lightning);
        self.advance(config, cursor, dt, emit_trail, false);
        self.active.then(|| {
            (
                self.previous.unwrap(),
                self.target.unwrap(),
                self.seed,
                self.age / config.duration(),
            )
        })
    }
    pub fn update(&mut self, config: &TrailConfig, cursor: Option<Cursor>, dt: f32, emit_trail: bool) -> Vec<Quad> {
        self.advance(config, cursor, dt, emit_trail, true)
    }
    fn advance(
        &mut self,
        config: &TrailConfig,
        cursor: Option<Cursor>,
        dt: f32,
        emit_trail: bool,
        build_quads: bool,
    ) -> Vec<Quad> {
        let Some(cursor) = cursor.filter(|c| {
            !c.grid.contains(&0)
                && c.cell.iter().all(|v| v.is_finite() && *v > 0.)
                && c.center.iter().chain(c.size.iter()).all(|v| v.is_finite())
                && c.size.iter().all(|v| *v > 0.)
        }) else {
            self.clear();
            return vec![];
        };
        if config.style == TrailStyle::None || config.delay_ms == 0 {
            self.clear();
            return vec![];
        }
        // Reflow changes cell coordinates without moving the cursor. Start a
        // fresh trail at this position, preserving the pane's event sequence.
        if self.target.is_none_or(|old| old.owner != cursor.owner || old.grid != cursor.grid) {
            *self = Self {
                seed: if self.target.is_some_and(|old| old.owner == cursor.owner) { self.seed } else { 0 },
                pending: Some(cursor.position),
                target: Some(cursor),
                corners: corners(cursor),
                ..Default::default()
            };
            return vec![];
        }
        // Godot keeps the previous rectangle and smear in cell units. Rescale
        // those historical points, then apply the live shape at the target cell.
        let old = self.target.unwrap();
        if old.cell != cursor.cell && self.active {
            let scale = Vec2::from_array(cursor.cell) / Vec2::from_array(old.cell);
            self.corners = self.corners.map(|p| p * scale);
            if let Some(previous) = &mut self.previous {
                previous.center = (Vec2::from_array(previous.center) * scale).to_array();
                previous.size = (Vec2::from_array(previous.size) * scale).to_array();
                previous.cell = cursor.cell;
            }
        }
        if old.cell != cursor.cell || old.size != cursor.size {
            let center = std::array::from_fn(|i| {
                let delta = f32::from(old.position[i]) - f32::from(cursor.position[i]);
                cursor.center[i] + delta * cursor.cell[i]
            });
            let retarget = Cursor { position: old.position, center, ..cursor };
            self.target = Some(retarget);
            if !self.active {
                self.corners = corners(retarget);
            }
        }
        let dt = dt.max(0.);
        // Color is sampled live. Only motion starts a new stability interval.
        if self.pending != Some(cursor.position) {
            self.pending = Some(cursor.position);
            self.stable = 0.;
        } else {
            self.stable += dt;
        }
        let old = self.target.unwrap();
        if old.position != cursor.position
            && self.stable * 1000. >= config.delay_ms as f32
            && (emit_trail || !self.active)
        {
            let distance = Vec2::new(
                f32::from(cursor.position[0].abs_diff(old.position[0])),
                f32::from(cursor.position[1].abs_diff(old.position[1])),
            );
            self.previous = Some(old);
            self.target = Some(cursor);
            if emit_trail && (self.active || distance.x > config.threshold[0] || distance.y > config.threshold[1]) {
                self.active = true;
                self.age = 0.;
                self.seed = self.seed.wrapping_add(1);
            } else {
                self.corners = corners(cursor);
            }
        }
        if !self.active {
            return vec![];
        }
        self.age += dt;
        let target = self.target.unwrap();
        let target_corners = corners(target);
        let configured = effect_color(&config.color);
        let color = if configured[3] == 0. {
            cursor.color
        } else {
            configured
        };
        if config.style == TrailStyle::Smear {
            self.active = advance_corners(&mut self.corners, target_corners, dt, config.decay, Vec2::ONE);
            if !self.active {
                return vec![];
            }
            return vec![Quad {
                points: self.corners.map(|p| p.to_array()),
                color,
            }];
        }
        let remaining = 1. - self.age / config.duration();
        if remaining <= 0. {
            self.active = false;
            return vec![];
        }
        if !build_quads {
            return vec![];
        }
        if config.style == TrailStyle::Blaze {
            let from = Vec2::from_array(self.previous.unwrap().center);
            let age = self.age / config.duration();
            let mut output = blaze_fill(from, target, age, effect_color(&config.blaze.color));
            blaze_accent(&mut output, from, target, cursor, age, effect_color(&config.blaze.accent_color));
            return output;
        }
        let from = Vec2::from_array(self.previous.unwrap().center);
        let to = Vec2::from_array(target.center);
        let direction = (to - from).normalize_or_zero();
        let side = Vec2::new(-direction.y, direction.x);
        let length = from.distance(to);
        let segments = 20;
        let mut output = Vec::with_capacity(segments * 3);
        let point = |index: usize| {
            let t = index as f32 / segments as f32;
            let jitter = if index == 0 || index == segments {
                0.
            } else {
                let n = (index as u32)
                    .wrapping_mul(1664525)
                    .wrapping_add(self.seed.wrapping_mul(1013904223));
                ((n ^ (n >> 13)) % 1000) as f32 / 500. - 1.
            };
            let amplitude = (if config.lightning.jaggedness != 0.085 {
                config.lightning.jaggedness
            } else {
                config.jaggedness
            }) * length;
            from.lerp(to, t) + side * jitter * amplitude * remaining
        };
        let glow = if config.lightning.glow_width != 5.5 {
            config.lightning.glow_width
        } else {
            config.width
        };
        let layers = [
            (glow * 2., effect_color(&config.lightning.glow_color), 0.06),
            (glow, effect_color(&config.lightning.glow_color), 0.18),
            (config.lightning.core_width, effect_color(&config.lightning.color), 0.8),
        ];
        for index in 0..segments {
            let a = point(index);
            let b = point(index + 1);
            let normal = Vec2::new(-(b - a).y, (b - a).x).normalize_or_zero();
            for &(width, tint, alpha) in &layers {
                let w = width * remaining;
                output.push(Quad {
                    points: [
                        a - normal * w,
                        a + normal * w,
                        b + normal * w,
                        b - normal * w,
                    ]
                    .map(|p| p.to_array()),
                    color: [tint[0], tint[1], tint[2], tint[3] * alpha * remaining],
                });
            }
        }
        output
    }
}

/// Slices the Blaze fill is shaded in, from the cursor back.
const BLAZE_SLICES: usize = 24;

/// cursor_trail_styles.gdshaderinc:blaze_trail's fill: a cursor-sized
/// parallelogram from the old cursor to the new, solid at the cursor and
/// fading to nothing `reach` back, ease_out10(blend_smooth(age)) of the
/// way. The cursor cell itself stays clear.
fn blaze_fill(from: Vec2, target: Cursor, age: f32, tint: [f32; 4]) -> Vec<Quad> {
    let to = Vec2::from_array(target.center);
    let half = Vec2::from_array(target.size) * 0.5;
    let delta = to - from;
    let length = delta.length();
    let blended = age * age / (2. * (age * age - age) + 1.);
    let reach = length * (1. - blended).powi(10);
    if reach <= 0. || tint[3] == 0. || age >= 1. {
        return vec![];
    }
    // The same corner pair as blaze_accent's hull (movementVertexFactor).
    let corner = if delta.x * delta.y >= 0. { Vec2::new(-half.x, half.y) } else { half };
    let cell = (to - half, to + half);
    let mut output = Vec::new();
    let end = (reach / length.max(1e-7)).min(1.);
    for i in 0..BLAZE_SLICES {
        let (s0, s1) = (end * i as f32 / BLAZE_SLICES as f32, end * (i + 1) as f32 / BLAZE_SLICES as f32);
        let alpha = tint[3] * (1. - (length * (s0 + s1) * 0.5 / reach).min(1.));
        if alpha <= 0. {
            continue;
        }
        let slice = vec![to + corner - delta * s0, to - corner - delta * s0, to - corner - delta * s1, to + corner - delta * s1];
        for piece in outside(&slice, cell) {
            for k in 1..piece.len().saturating_sub(1) {
                output.push(Quad {
                    points: [piece[0], piece[k], piece[k + 1], piece[k + 1]].map(|v| v.to_array()),
                    color: [tint[0], tint[1], tint[2], alpha],
                });
            }
        }
    }
    output
}

/// The convex pieces of `polygon` outside the box `(lo, hi)`.
fn outside(polygon: &[Vec2], (lo, hi): (Vec2, Vec2)) -> Vec<Vec<Vec2>> {
    let (min, max) = polygon.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
    if max.cmple(lo).any() || min.cmpge(hi).any() {
        return vec![polygon.to_vec()];
    }
    // Left of, right of, then above and below between the two.
    let regions: [&[(usize, f32, bool)]; 4] = [
        &[(0, lo.x, true)],
        &[(0, hi.x, false)],
        &[(0, lo.x, false), (0, hi.x, true), (1, lo.y, true)],
        &[(0, lo.x, false), (0, hi.x, true), (1, hi.y, false)],
    ];
    regions
        .iter()
        .map(|planes| planes.iter().fold(polygon.to_vec(), |shape, &(axis, at, below)| clip(&shape, axis, at, below)))
        .filter(|piece| piece.len() >= 3)
        .collect()
}

/// Sutherland–Hodgman: keep the part of `shape` with `p[axis]` below (or above) `at`.
fn clip(shape: &[Vec2], axis: usize, at: f32, below: bool) -> Vec<Vec2> {
    let inside = |p: Vec2| if below { p[axis] <= at } else { p[axis] >= at };
    let mut out = Vec::new();
    for (i, &a) in shape.iter().enumerate() {
        let b = shape[(i + 1) % shape.len()];
        if inside(a) {
            out.push(a);
        }
        if inside(a) != inside(b) {
            out.push(a.lerp(b, (at - a[axis]) / (b[axis] - a[axis])));
        }
    }
    out
}

// In the Blaze shader the main fill covers the inner accent. Only the
// overlap of the two smoothstep ramps, just outside the hull, survives.
fn blaze_accent_weight(distance: f32) -> f32 {
    if !(0.0..0.1).contains(&distance) {
        return 0.;
    }
    let smooth = |t: f32| t * t * (3. - 2. * t);
    smooth((0.1 - distance) / 2.1) * smooth(distance / 2.)
}

fn blaze_accent(
    output: &mut Vec<Quad>,
    from: Vec2,
    target: Cursor,
    live: Cursor,
    age: f32,
    tint: [f32; 4],
) {
    let to = Vec2::from_array(target.center);
    let half = Vec2::from_array(target.size) * 0.5;
    let delta = to - from;
    let corner = if delta.x * delta.y >= 0. {
        Vec2::new(-half.x, half.y)
    } else {
        half
    };
    let hull = [to + corner, to - corner, from - corner, from + corner];
    let blended = age * age / (2. * (age * age - age) + 1.);
    let reach = delta.length() * (1. - blended).powi(10);
    if reach <= 0. || tint[3] == 0. {
        return;
    }
    let live_center = Vec2::from_array(live.center);
    let live_half = Vec2::from_array(live.size) * 0.5;

    // Visit pixel centers along each edge, rather than scanning the area
    // between distant cursor positions. Assign corner samples to one edge.
    for edge in 0..4 {
        let a = hull[edge];
        let b = hull[(edge + 1) % 4];
        let d = b - a;
        let steep = d.y.abs() > d.x.abs();
        let axes = |v: Vec2| if steep { Vec2::new(v.y, v.x) } else { v };
        let (a, b) = (axes(a), axes(b));
        if a.x == b.x {
            continue;
        }
        let slope = (b.y - a.y) / (b.x - a.x);
        for x in (a.x.min(b.x) - 0.6).ceil() as i32..=(a.x.max(b.x) - 0.4).floor() as i32 {
            let center = x as f32 + 0.5;
            let y = (a.y + (center - a.x) * slope).floor() + 0.5;
            let p = axes(Vec2::new(center, y));
            if (p - live_center).abs().cmple(live_half).all() || (p - to).abs().cmple(half).all() {
                continue;
            }
            let mut closest = 0;
            let mut squared = f32::INFINITY;
            let mut positive = false;
            let mut negative = false;
            for i in 0..4 {
                let v = hull[(i + 1) % 4] - hull[i];
                let w = p - hull[i];
                let cross = v.perp_dot(w);
                positive |= cross > 0.;
                negative |= cross < 0.;
                let t = (w.dot(v) / v.length_squared().max(1e-7)).clamp(0., 1.);
                let dist = (w - v * t).length_squared();
                if dist < squared {
                    squared = dist;
                    closest = i;
                }
            }
            if closest != edge || !(positive && negative) {
                continue;
            }
            let alpha = tint[3]
                * blaze_accent_weight(squared.sqrt())
                * (1. - p.distance(to) / reach).max(0.);
            if alpha > 0. {
                let lo = p - Vec2::splat(0.5);
                output.push(Quad {
                    points: [lo, lo + Vec2::X, lo + Vec2::ONE, lo + Vec2::Y].map(|v| v.to_array()),
                    color: [tint[0], tint[1], tint[2], alpha],
                });
            }
        }
    }
}

/// Erasure and unspecified input follow the existing glyph, including the
/// leading column of a wide glyph. Typed text uses the pre-input column.
pub fn burst_source<T>(
    column: u16,
    key: Option<char>,
    glyph_at: impl FnOnce(u16) -> Option<(u16, T)>,
) -> (u16, Option<T>) {
    let column = match key {
        Some('\x08') => column.saturating_sub(1),
        None | Some('\0' | '\x7f') => column,
        _ => return (column, None),
    };
    glyph_at(column).map_or((column, None), |(start, glyph)| (start, Some(glyph)))
}

/// Conservative logical radius around a needle spark's origin, covering the
/// 0.0675 s streak exposure, forks, halo and per-particle DoF blur padding.
pub fn spark_radius(velocity: [f32; 2], size: f32, blur: f32, unit: f32) -> f32 {
    if !velocity[0].is_finite()
        || !velocity[1].is_finite()
        || !size.is_finite()
        || !blur.is_finite()
        || !unit.is_finite()
    {
        return 0.;
    }
    (velocity[0].hypot(velocity[1]) * 0.09 + 20. + size.max(0.5) * 14. + 4. * blur.max(0.))
        * unit.max(0.)
}

/// Union bounding box `[min_x, min_y, max_x, max_y]` in logical pixels for a
/// set of needle sparks (`(position, velocity, size, blur, unit)`).
pub fn spark_bounds(
    sparks: impl IntoIterator<Item = ([f32; 2], [f32; 2], f32, f32, f32)>,
) -> Option<[f32; 4]> {
    let mut left = f32::INFINITY;
    let mut top = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    for (pos, vel, size, blur, unit) in sparks {
        if !pos[0].is_finite() || !pos[1].is_finite() {
            continue;
        }
        let r = spark_radius(vel, size, blur, unit);
        left = left.min(pos[0] - r);
        top = top.min(pos[1] - r);
        right = right.max(pos[0] + r);
        bottom = bottom.max(pos[1] + r);
    }
    (left.is_finite() && top.is_finite() && right > left && bottom > top)
        .then_some([left, top, right, bottom])
}

/// Clamped, snapped device-pixel rectangle `[x, y, width, height]` inside
/// `output_size` for sparks whose logical extent is `logical_bounds` relative
/// to `world_origin_in_output` (device px) at `scale` (device px per logical px).
/// Snapping (`snap`, e.g. 64 px) reduces intermediate texture size churn while
/// guaranteeing full coverage of `logical_bounds` within `output_size`.
pub fn spark_device_rect(
    logical_bounds: [f32; 4],
    world_origin_in_output: [f32; 2],
    scale: f32,
    output_size: [u32; 2],
    snap: u32,
) -> Option<[u32; 4]> {
    let [out_w, out_h] = output_size;
    if out_w == 0 || out_h == 0 || !scale.is_finite() || scale <= 0. {
        return None;
    }
    let x0 = (world_origin_in_output[0] + logical_bounds[0] * scale)
        .floor()
        .clamp(0., out_w as f32) as u32;
    let y0 = (world_origin_in_output[1] + logical_bounds[1] * scale)
        .floor()
        .clamp(0., out_h as f32) as u32;
    let x1 = (world_origin_in_output[0] + logical_bounds[2] * scale)
        .ceil()
        .clamp(0., out_w as f32) as u32;
    let y1 = (world_origin_in_output[1] + logical_bounds[3] * scale)
        .ceil()
        .clamp(0., out_h as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let step = snap.max(1);
    let sx0 = (x0 / step) * step;
    let sy0 = (y0 / step) * step;
    let sx1 = x1.next_multiple_of(step).min(out_w);
    let sy1 = y1.next_multiple_of(step).min(out_h);
    Some([sx0, sy0, sx1 - sx0, sy1 - sy0])
}

/// IEC 61966-2-1 sRGB to linear channel transfer (matches Godot's `srgb2linear`).
pub fn srgb_to_linear_channel(v: f32) -> f32 {
    let v = v.max(0.);
    if v < 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// IEC 61966-2-1 linear to sRGB channel transfer (matches Godot's `linear2srgb`).
pub fn linear_to_srgb_channel(v: f32) -> f32 {
    let v = v.max(0.);
    if v < 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

/// Premultiplied `One / OneMinusSrcAlpha` blend of two linear spark layers
/// (Godot `use_hdr_2d` canvas and Metal/wgpu linear spark pass).
pub fn accumulate_spark_linear(dst: [f32; 4], src: [f32; 4]) -> [f32; 4] {
    let inv = 1. - src[3].clamp(0., 1.);
    [
        src[0] + dst[0] * inv,
        src[1] + dst[1] * inv,
        src[2] + dst[2] * inv,
        src[3] + dst[3] * inv,
    ]
}

/// Composite premultiplied linear spark light (`light.rgb <= light.a`) over a
/// premultiplied sRGB base pixel in linear light, returning premultiplied sRGB.
/// Matches Godot's `use_hdr_2d` linear blend + `linear_canvas_encode`,
/// Metal's `sheet.metal::warp_sheet`, and wgpu's `sheet_warp.wgsl`.
pub fn composite_spark_over_srgb(base: [f32; 4], light: [f32; 4]) -> [f32; 4] {
    let la = light[3].clamp(0., 1.);
    if la <= 0. {
        return base;
    }
    let ba = base[3].clamp(0., 1.);
    let alpha = (la + ba * (1. - la)).clamp(0., 1.);
    if alpha <= 0. {
        return [0.; 4];
    }
    let base_denom = ba.max(1e-5);
    let mut out = [0.; 4];
    for i in 0..3 {
        let base_srgb = (base[i] / base_denom).clamp(0., 1.);
        let base_lin = srgb_to_linear_channel(base_srgb) * ba;
        let lin = light[i].max(0.) + base_lin * (1. - la);
        let straight_lin = (lin / alpha).clamp(0., 1.);
        out[i] = linear_to_srgb_channel(straight_lin) * alpha;
    }
    out[3] = alpha;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cursor(x: f32) -> Cursor {
        Cursor {
            owner: 1,
            grid: [80, 24],
            position: [(x / 10.) as u16, 1],
            color: [1., 1., 1., 1.],
            center: [x, 30.],
            size: [10., 20.],
            cell: [10., 20.],
        }
    }
    #[test]
    fn font_change_at_a_stationary_cursor_does_not_emit_a_trail() {
        let config = TrailConfig { style: TrailStyle::Lightning, delay_ms: 1, ..Default::default() };
        let mut trail = Trail::default();
        let old = cursor(405.);
        // Column 40, row 1. A one-pixel beam straddles the left cell edge.
        let beam = Cursor { cell: [15., 24.], center: [599.5, 36.], size: [1., 24.], ..old };
        let underline = Cursor { cell: [8., 16.], center: [324., 31.], size: [8., 2.], ..old };
        for current in [old, beam, underline] {
            assert!(trail.update_lightning(&config, Some(current), 0.01, true).is_none());
            assert!(!trail.needs_frame());
            assert_eq!(trail.target, Some(current));
            assert_eq!(trail.corners, corners(current));
        }
    }

    #[test]
    fn font_change_preserves_pending_motion_and_its_delay() {
        let config = TrailConfig { style: TrailStyle::Lightning, delay_ms: 10, ..Default::default() };
        let mut trail = Trail::default();
        let (a, b) = (cursor(15.), cursor(205.));
        let resized = Cursor { cell: [15., 24.], size: [15., 24.], center: [307.5, 36.], ..b };
        trail.update_lightning(&config, Some(a), 0., true);
        trail.update_lightning(&config, Some(b), 0., true);
        assert!(trail.update_lightning(&config, Some(b), 0.006, true).is_none());
        let (from, to, _, _) = trail.update_lightning(&config, Some(resized), 0.005, true).unwrap();
        assert_eq!((from.position, from.center, from.size), (a.position, [22.5, 36.], resized.size));
        assert_eq!(to, resized);

        // The move and the font change can also arrive in one frame.
        trail.clear();
        trail.update_lightning(&config, Some(a), 0., true);
        assert!(trail.update_lightning(&config, Some(resized), 0., true).is_none());
        let (start, end, _, _) = trail.update_lightning(&config, Some(resized), 0.011, true).unwrap();
        assert_eq!((start, end), (from, to));
    }

    #[test]
    fn font_change_rescales_an_active_bolt_and_smear_without_restarting() {
        let mut config = TrailConfig { style: TrailStyle::Lightning, delay_ms: 1, ..Default::default() };
        let (a, b) = (cursor(15.), cursor(205.));
        let resized = Cursor { cell: [20., 10.], size: [20., 10.], center: [410., 15.], ..b };
        let mut trail = Trail::default();
        trail.update_lightning(&config, Some(a), 0., true);
        trail.update_lightning(&config, Some(b), 0., true);
        let (_, _, seed, age) = trail.update_lightning(&config, Some(b), 0.01, true).unwrap();
        let (from, to, new_seed, new_age) = trail.update_lightning(&config, Some(resized), 0.01, true).unwrap();
        assert_eq!((from.center, from.size, from.cell), ([30., 15.], resized.size, resized.cell));
        assert_eq!((to, new_seed), (resized, seed));
        assert!(new_age > age);

        config.style = TrailStyle::Smear;
        trail.clear();
        trail.update(&config, Some(a), 0., true);
        trail.update(&config, Some(b), 0., true);
        let before = trail.update(&config, Some(b), 0.01, true)[0].points;
        let after = trail.update(&config, Some(resized), 0., true)[0].points;
        assert_eq!(after, before.map(|[x, y]| [x * 2., y * 0.5]));
    }

    #[test]
    fn cursor_grid_resize_cancels_motion_without_emitting_a_reflow_bolt() {
        let config = TrailConfig { style: TrailStyle::Lightning, delay_ms: 1, ..Default::default() };
        for grid in [[40, 24], [80, 12]] {
            let mut trail = Trail::default();
            let (a, b) = (cursor(15.), cursor(605.));
            trail.update_lightning(&config, Some(a), 0., true);
            trail.update_lightning(&config, Some(b), 0., true);
            let (_, _, seed, _) = trail.update_lightning(&config, Some(b), 0.01, true).unwrap();
            let reflow = Cursor { grid, ..cursor(205.) };
            for dt in [0., 0.01] {
                assert!(trail.update_lightning(&config, Some(reflow), dt, true).is_none());
                assert!(!trail.needs_frame());
            }
            let moved = Cursor { grid, ..a };
            trail.update_lightning(&config, Some(moved), 0., true);
            let (from, to, next_seed, _) = trail.update_lightning(&config, Some(moved), 0.01, true).unwrap();
            assert_eq!((from, to, next_seed), (reflow, moved, seed + 1));
        }
    }

    #[test]
    fn burst_source_follows_wide_glyphs_only_for_erasure_and_unspecified_keys() {
        let glyph = |col| (2..4).contains(&col).then_some((2, '界'));
        assert_eq!(burst_source(3, Some('x'), glyph), (3, None));
        for key in [None, Some('\0'), Some('\x7f')] {
            assert_eq!(burst_source(3, key, glyph), (2, Some('界')));
        }
        assert_eq!(burst_source(4, Some('\x08'), glyph), (2, Some('界')));
        assert_eq!(burst_source(0, Some('\x08'), glyph), (0, None));
    }

    #[test]
    fn trail_recolor_preserves_pending_delay_and_active_lightning() {
        let config = TrailConfig { style: TrailStyle::Lightning, delay_ms: 10, ..Default::default() };
        let mut trail = Trail::default();
        let (a, b) = (cursor(15.), cursor(205.));
        let tinted = Cursor { color: [0., 1., 0., 1.], ..b };
        trail.update_lightning(&config, Some(a), 0., true);
        trail.update_lightning(&config, Some(b), 0., true);
        assert!(trail.needs_frame());
        let (_, _, seed, age) = trail.update_lightning(&config, Some(tinted), 0.012, true).unwrap();
        trail.update_lightning(&config, Some(b), 0.002, true);
        let (from, to, next_seed, next_age) = trail.update_lightning(&config, Some(b), 0.012, true).unwrap();
        assert_eq!((from.center, to.center, next_seed), (a.center, b.center, seed));
        assert!(next_age > age);
    }

    #[test]
    fn suppressed_trails_expire_even_while_the_cursor_keeps_moving() {
        for style in [TrailStyle::Smear, TrailStyle::Blaze, TrailStyle::Lightning] {
            let config = TrailConfig { style, delay_ms: 1, duration_ms: 200, ..Default::default() };
            let mut trail = Trail::default();
            for x in [15., 205., 205.] {
                trail.update(&config, Some(cursor(x)), 0.01, true);
            }
            assert!(trail.active, "{style:?}");
            let seed = trail.seed;
            for i in 0..100 {
                let cursor = cursor(5. + (i % 80) as f32 * 10.);
                let quads = trail.update(&config, Some(cursor), 0.02, false);
                assert_eq!(trail.seed, seed, "{style:?} restarted on move {i}");
                if i == 99 {
                    assert!(quads.is_empty() && !trail.active, "{style:?}");
                }
            }
        }
    }

    #[test]
    fn suppressed_trail_finishes_then_tracks_new_position_without_replaying() {
        let config = TrailConfig { style: TrailStyle::Lightning, delay_ms: 1, ..Default::default() };
        let mut trail = Trail::default();
        let (a, b, c) = (cursor(15.), cursor(205.), cursor(405.));
        trail.update_lightning(&config, Some(a), 0., true);
        trail.update_lightning(&config, Some(b), 0., true);
        let (_, _, seed, age) = trail.update_lightning(&config, Some(b), 0.002, true).unwrap();
        trail.update_lightning(&config, Some(c), 0.002, false);
        let (from, to, next_seed, next_age) = trail.update_lightning(&config, Some(c), 0.01, false).unwrap();
        assert_eq!((from.center, to.center, next_seed), (a.center, b.center, seed));
        assert!(next_age > age);
        assert!(trail.update_lightning(&config, Some(c), 1., false).is_none());
        assert!(trail.needs_frame());
        assert!(trail.update_lightning(&config, Some(c), 0.01, false).is_none());
        assert!(!trail.needs_frame());
        assert!(trail.update_lightning(&config, Some(c), 0.01, true).is_none());
        trail.update_lightning(&config, Some(a), 0., true);
        let (from, _, _, _) = trail.update_lightning(&config, Some(a), 0.01, true).unwrap();
        assert_eq!(from.center, c.center);
    }

    #[test]
    fn transparent_smear_uses_actual_cursor_color_and_zero_delay_disables() {
        let mut config = TrailConfig {
            style: TrailStyle::Smear,
            delay_ms: 1,
            ..Default::default()
        };
        let mut old = cursor(10.);
        old.color = [0.1, 0.7, 0.3, 1.];
        let mut next = Cursor { color: old.color, ..cursor(200.) };
        let mut trail = Trail::default();
        trail.update(&config, Some(old), 0., true);
        trail.update(&config, Some(next), 0., true);
        let quads = trail.update(&config, Some(next), 0.002, true);
        assert_eq!(&quads[0].color[..3], &old.color[..3]);
        next.color = [0.8, 0.2, 0.1, 1.];
        let quads = trail.update(&config, Some(next), 0.002, false);
        assert_eq!(quads[0].color, next.color);
        config.color = "#ff000080".into();
        let quads = trail.update(&config, Some(next), 0., true);
        assert_eq!(&quads[0].color[..3], &[1., 0., 0.]);
        assert!((quads[0].color[3] - 128. / 255.).abs() < 0.0001);
        config.delay_ms = 0;
        assert!(trail.update(&config, Some(next), 0., true).is_empty());
        assert!(!trail.active());
    }
    #[test]
    fn per_style_colors_widths_and_duration_change_real_trail_quads() {
        let mut config = TrailConfig {
            style: TrailStyle::Blaze,
            delay_ms: 1,
            ..Default::default()
        };
        config.blaze.color = "#00ff00".into();
        config.blaze.accent_color = "#0000ff".into();
        let mut trail = Trail::default();
        trail.update(&config, Some(cursor(10.)), 0., true);
        trail.update(&config, Some(cursor(200.)), 0., true);
        let quads = trail.update(&config, Some(cursor(200.)), 0.002, true);
        assert_eq!(&quads[0].color[..3], &[0., 1., 0.]);
        assert!(
            quads
                .iter()
                .filter(|q| q.color[..3] == [0., 0., 1.])
                .all(|q| q.color[3] < 0.00001)
        );
        assert_eq!(blaze_accent_weight(-0.01), 0.);
        assert!(blaze_accent_weight(0.05) > 0.);
        assert_eq!(blaze_accent_weight(0.1), 0.);
        config.style = TrailStyle::Lightning;
        config.lightning.color = "#ff0000".into();
        config.lightning.glow_color = "#0000ff".into();
        config.lightning.core_width = 2.;
        config.lightning.glow_width = 9.;
        config.lightning.jaggedness = 0.;
        config.lightning.duration_ms = Some(20);
        trail.clear();
        trail.update(&config, Some(cursor(10.)), 0., true);
        trail.update(&config, Some(cursor(200.)), 0., true);
        let quads = trail.update(&config, Some(cursor(200.)), 0.002, true);
        assert_eq!(quads.len(), 60);
        assert_eq!(&quads[0].color[..3], &[0., 0., 1.]);
        assert_eq!(&quads[2].color[..3], &[1., 0., 0.]);
        let width =
            |q: &Quad| Vec2::from_array(q.points[0]).distance(Vec2::from_array(q.points[1]));
        assert!((width(&quads[0]) / width(&quads[2]) - 9.).abs() < 0.001);
        assert!(trail.update(&config, Some(cursor(200.)), 0.03, true).is_empty());
    }
    /// Golden trace from Godot's former GDScript `advance_corners` (float64):
    /// a 1x1 cell cursor jumps from cell (1, 1) to (20, 5), cells 10x20 px,
    /// decay 0.1/0.4 s, 60 fps. Window pixels after 1, 6 and 12 steps.
    const SMEAR_GOLDEN: [(usize, [[f32; 2]; 4]); 3] = [
        (1, [[93.269, 50.85], [57.661, 40.068], [77.571, 68.451], [150.154, 94.802]]),
        (6, [[199.782, 95.698], [166.412, 85.858], [186.4, 114.274], [209.814, 119.922]]),
        (12, [[209.451, 99.769], [194.062, 97.5], [199.027, 119.59], [210., 120.]]),
    ];
    #[test]
    fn smear_corners_match_the_golden_trace_in_cells_and_in_pixels() {
        let cell = Vec2::new(10., 20.);
        let rect = |o: Vec2| [o + Vec2::X, o, o + Vec2::Y, o + Vec2::ONE];
        // Godot steps cell coordinates; GPUI steps pixels. Both must match.
        for pixels in [cell, Vec2::ONE] {
            let unit = if pixels == Vec2::ONE { cell } else { Vec2::ONE };
            let (mut corners, target) = (rect(Vec2::ONE).map(|p| p * unit), rect(Vec2::new(20., 5.)).map(|p| p * unit));
            let mut steps = 0;
            while advance_corners(&mut corners, target, 1. / 60., [0.1, 0.4], pixels) {
                steps += 1;
                if let Some((_, golden)) = SMEAR_GOLDEN.iter().find(|(n, _)| *n == steps) {
                    for (shown, want) in corners.iter().zip(golden) {
                        let shown = *shown / unit * cell;
                        assert!(shown.distance(Vec2::from_array(*want)) < 0.01, "step {steps}: {shown} vs {want:?}");
                    }
                }
            }
            // Golden: 0.589 px left after 20 steps, 0.441 px after 21.
            assert_eq!(steps + 1, 21, "pixels {pixels}");
        }
    }
    #[test]
    fn smear_trail_uses_the_shared_corner_step() {
        let config = TrailConfig { style: TrailStyle::Smear, delay_ms: 1, ..Default::default() };
        let (mut t, from, to) = (Trail::default(), cursor(15.), cursor(200.));
        t.update(&config, Some(from), 0., true);
        t.update(&config, Some(to), 0., true);
        let quads = t.update(&config, Some(to), 0.002, true);
        let mut expected = corners(from);
        advance_corners(&mut expected, corners(to), 0.002, config.decay, Vec2::ONE);
        assert_eq!(quads[0].points, expected.map(|p| p.to_array()));
    }
    #[test]
    fn a_move_that_changes_the_cursor_shape_still_trails() {
        let config = TrailConfig { style: TrailStyle::Smear, delay_ms: 1, ..Default::default() };
        let mut t = Trail::default();
        t.update(&config, Some(cursor(15.)), 0., true);
        // A beam five cells on: the old cell, re-targeted as a beam, is where the trail starts.
        let beam = Cursor { center: [60., 30.], size: [2., 20.], ..cursor(60.) };
        t.update(&config, Some(beam), 0., true);
        let quads = t.update(&config, Some(beam), 0.002, true);
        assert!(!quads.is_empty());
        assert_eq!(t.previous.unwrap().center, [10., 30.]);
        assert_eq!(t.previous.unwrap().size, [2., 20.]);
    }
    #[test]
    fn blaze_fills_a_fading_parallelogram_that_leaves_the_cursor_clear() {
        let target = cursor(200.);
        let quads = blaze_fill(Vec2::new(10., 30.), target, 0., [1., 0.7, 0.2, 1.]);
        assert!(!quads.is_empty());
        let inside = |p: [f32; 2]| (p[0] - 200.).abs() < 4.999 && (p[1] - 30.).abs() < 9.999;
        for q in &quads {
            let c = q.points.iter().fold([0.; 2], |a, p| [a[0] + p[0] / 4., a[1] + p[1] / 4.]);
            assert!(!inside(c), "{:?}", q.points);
        }
        // Solid near the cursor, fading toward the old end.
        let near = quads.iter().filter(|q| q.points.iter().all(|p| p[0] > 180.)).map(|q| q.color[3]).fold(0., f32::max);
        let far = quads.iter().filter(|q| q.points.iter().all(|p| p[0] < 40.)).map(|q| q.color[3]).fold(1., f32::min);
        assert!(near > 0.9 && far < 0.1, "{near} {far}");
        // Halfway through, the fill reaches only part of the way back.
        let late = blaze_fill(Vec2::new(10., 30.), target, 0.3, [1.; 4]);
        assert!(late.iter().all(|q| q.points.iter().all(|p| p[0] > 100.)));
    }
    #[test]
    fn blaze_accent_samples_only_the_outer_subpixel_band() {
        let mut target = cursor(200.);
        target.center = [200., 30.45];
        let mut quads = Vec::new();
        blaze_accent(
            &mut quads,
            Vec2::new(10., 30.45),
            target,
            target,
            0.12,
            [1.; 4],
        );
        assert!(!quads.is_empty());
        for q in quads {
            let sample = Vec2::from_array(q.points[0]) + Vec2::splat(0.5);
            assert!((sample.y - 40.5).abs() < 0.001 || sample.x < 15.);
            assert!(q.color[3] > 0. && q.color[3] < 0.00001);
        }
    }
    #[test]
    fn legacy_trail_values_fit_renderer_limits_before_narrowing() {
        for value in [f64::MAX, f64::MIN_POSITIVE, -1., f64::NAN] {
            let mut scene = Config::default();
            let trail = &mut scene.cursor_trail;
            trail.blaze.duration_ms = Some(TrailConfig::style_duration_ms(value));
            trail.lightning.duration_ms = trail.blaze.duration_ms;
            trail.lightning.jaggedness = TrailConfig::lightning_jaggedness(value);
            trail.lightning.core_width = TrailConfig::lightning_width(value);
            trail.lightning.glow_width = trail.lightning.core_width;
            assert!(trail.lightning.glow_width.powi(2).is_normal());
            scene.validate().unwrap();
        }
        assert_eq!(TrailConfig::style_duration_ms(0.1396), 140);
        assert_eq!(TrailConfig::style_duration_ms(f64::MAX), 60000);
        assert_eq!(TrailConfig::lightning_width(9.5), 9.5);
        assert_eq!(TrailConfig::lightning_jaggedness(0.085), 0.085);
    }

    #[test]
    fn validates_bounded_effects_and_rejects_nonfinite_parameters() {
        let mut c = Config::default();
        c.validate().unwrap();
        c.particle_amount = 2049;
        assert!(c.validate().is_err());
        c.particle_amount = 12;
        c.intensity = f32::NAN;
        assert!(c.validate().is_err());
        c.intensity = 1.;
        c.cursor_trail.decay = [0.4, 0.1];
        assert!(c.validate().is_err());
    }
    #[test]
    fn trail_waits_for_stable_cursor_and_decays_without_typing_input() {
        let config = TrailConfig {
            style: TrailStyle::Smear,
            ..Default::default()
        };
        let mut t = Trail::default();
        assert!(t.update(&config, Some(cursor(10.)), 0., true).is_empty());
        assert!(t.update(&config, Some(cursor(200.)), 0., true).is_empty());
        assert!(t.update(&config, Some(cursor(200.)), 0.02, true).is_empty());
        assert!(!t.update(&config, Some(cursor(200.)), 0.03, true).is_empty());
        for _ in 0..100 {
            t.update(&config, Some(cursor(200.)), 0.01, true);
        }
        assert!(!t.active());
    }
    #[test]
    fn trail_resets_on_owner_size_hidden_cursor_and_has_bounded_geometry() {
        for style in [TrailStyle::Smear, TrailStyle::Blaze, TrailStyle::Lightning] {
            let config = TrailConfig {
                style,
                delay_ms: 1,
                ..Default::default()
            };
            let mut t = Trail::default();
            t.update(&config, Some(cursor(10.)), 0., true);
            t.update(&config, Some(cursor(800.)), 0., true);
            let q = t.update(&config, Some(cursor(800.)), 0.002, true);
            assert!(!q.is_empty() && q.len() <= 60);
            let mut next = cursor(10.);
            next.owner = 2;
            assert!(t.update(&config, Some(next), 0., true).is_empty());
            assert!(t.update(&config, None, 0., true).is_empty());
            assert!(!t.active());
        }
    }

    #[test]
    fn spark_composite_matches_godot_hdr_linear_over_black_grey_and_transparent() {
        // Godot spark tint (0.5, 0.68, 0.84) at 30% halo light.
        let tint_srgb = [0.5_f32, 0.68, 0.84];
        let tint_lin = tint_srgb.map(srgb_to_linear_channel);
        let opaque = [tint_lin[0], tint_lin[1], tint_lin[2], 1.];
        for backdrop in [[0.; 4], [0., 0., 0., 1.], [1.; 4]] {
            let pixel = composite_spark_over_srgb(backdrop, opaque);
            assert!(pixel[3] > 0.99);
            for i in 0..3 {
                assert!((pixel[i] - tint_srgb[i]).abs() < 0.015);
            }
        }

        let a = 0.30_f32;
        let spark_lin = [tint_lin[0] * a, tint_lin[1] * a, tint_lin[2] * a, a];

        // 1. Over opaque black: Godot linear_canvas_encode(spark_lin).
        let over_black = composite_spark_over_srgb([0., 0., 0., 1.], spark_lin);
        assert_eq!(over_black[3], 1.);
        for i in 0..3 {
            let expected = linear_to_srgb_channel(spark_lin[i]);
            assert!((over_black[i] - expected).abs() < 1e-6);
            // Naive sRGB premultiplied blend (tint_srgb * a) is > 30/255 darker!
            assert!((over_black[i] - tint_srgb[i] * a) * 255. > 30.);
        }

        // 2. Over opaque mid-grey pane (sRGB 0.5): Godot linear blend + encode.
        let grey = [0.5_f32, 0.5, 0.5, 1.];
        let over_grey = composite_spark_over_srgb(grey, spark_lin);
        assert_eq!(over_grey[3], 1.);
        let grey_lin = srgb_to_linear_channel(0.5);
        for i in 0..3 {
            let expected = linear_to_srgb_channel(spark_lin[i] + grey_lin * (1. - a));
            assert!((over_grey[i] - expected).abs() < 1e-6);
        }
        // White-hot core (a = 0.5) over mid-grey differs from sRGB blend by > 13/255.
        let white_core = [0.5_f32, 0.5, 0.5, 0.5];
        let core_grey = composite_spark_over_srgb(grey, white_core);
        let naive_srgb = 1.0 * 0.5 + 0.5 * 0.5;
        assert!((core_grey[0] - naive_srgb) * 255. > 13.);

        // 3. Over transparent (Flat 3D gaps): preserves premultiplied sRGB and
        // round-trips through flat_world's premul_srgb_to_linear back to spark_lin.
        let over_clear = composite_spark_over_srgb([0., 0., 0., 0.], spark_lin);
        assert!((over_clear[3] - a).abs() < 1e-6);
        for i in 0..3 {
            assert!(over_clear[i] <= over_clear[3] + 1e-6);
            let recovered = srgb_to_linear_channel(over_clear[i] / over_clear[3]) * over_clear[3];
            assert!((recovered - spark_lin[i]).abs() < 1e-5);
        }

        // 4. Overlapping sparks accumulate in linear light.
        let bright = [0.8_f32, 0.78, 0.72, 0.8];
        let dim = [0.008_f32, 0.02, 0.04, 0.4];
        let acc = accumulate_spark_linear(bright, dim);
        assert!((acc[3] - (0.4 + 0.8 * 0.6)).abs() < 1e-6);
        assert!((acc[0] - (0.008 + 0.8 * 0.6)).abs() < 1e-6);
    }

    #[test]
    fn spark_bounds_and_device_rect_cover_sparks_and_snap_within_output() {
        let b = spark_bounds([
            ([100., 80.], [650., 0.], 2.4, 0., 1.),
            ([220., 90.], [0., 400.], 1.5, 3., 1.),
        ])
        .unwrap();
        assert!(b[0] < 0. && b[2] > 250.);
        assert!(spark_bounds([]).is_none());

        let rect = spark_device_rect(b, [10., 20.], 2., [800, 600], 64).unwrap();
        assert_eq!(rect[0] % 64, 0);
        assert_eq!(rect[1] % 64, 0);
        assert!(rect[0] + rect[2] <= 800 && rect[1] + rect[3] <= 600);
        // Must fully cover unclamped coordinates within output bounds.
        assert!((rect[0] as f32) <= (10. + b[0] * 2.).max(0.));
        assert!(((rect[0] + rect[2]) as f32) >= (10. + b[2] * 2.).min(800.));

        // Offscreen sparks return None.
        assert!(spark_device_rect([-200., -200., -100., -100.], [0., 0.], 1., [800, 600], 64).is_none());
    }

    #[test]
    fn all_trail_styles_activate_expire_and_restart_on_subsequent_movement() {
        for style in [TrailStyle::Smear, TrailStyle::Blaze, TrailStyle::Lightning] {
            let cfg = TrailConfig {
                style,
                delay_ms: 1,
                decay: [0.1, 0.4],
                duration_ms: 200,
                ..Default::default()
            };
            let mut trail = Trail::default();
            trail.update(&cfg, Some(cursor(15.)), 0.01, true);
            trail.update(&cfg, Some(cursor(205.)), 0.01, true);
            let active = trail.update(&cfg, Some(cursor(205.)), 0.01, true);
            assert!(trail.active() && !active.is_empty(), "{style:?} activates on movement");

            let ended = trail.update(&cfg, Some(cursor(205.)), 2.0, true);
            assert!(!trail.active() && ended.is_empty(), "{style:?} expires after duration");

            trail.update(&cfg, Some(cursor(25.)), 0.01, true);
            let restarted = trail.update(&cfg, Some(cursor(25.)), 0.01, true);
            assert!(trail.active() && !restarted.is_empty(), "{style:?} restarts after expiry");
        }
    }
}
