//! Snowy Hill post-processing pass via wgpu: multi-level bloom/glow,
//! parity tonemapping, and color grading.
//!
//! Reference parity sources:
//! - `../snowy-hill-world/world/SnowyHillWorld` (`_build_environment`: `-1.8 EV` exposure,
//!   `TONE_MAPPER_LINEAR` / `FILMIC` / `ACES` / `AGX`, `tonemap_white`)
//! - `../snowy-hill-world/world/assets/lighting.json` (`exposure = -1.8`)
//! - `../bistro-world/BistroBaked` (`TONE_MAPPER_FILMIC`, `glow_enabled`, `glow_intensity = 0.12`)
//! - Graffitty 4 `Environment` post-processing (`glow_*` multi-mip soft-knee bloom +
//!   `adjustment_*` brightness/contrast/saturation + white balance & shadow/highlight grading).
//!
//! GLES 3.0 / mobile safe: zero storage buffers, 16-byte aligned uniform blocks,
//! automatic `Rgba16Float` -> `Rgba8UnormSrgb` fallback for the bloom pyramid, and
//! transparent handling of both linear-float (`Rgba16Float`), `*Unorm`, and `*UnormSrgb`
//! source/destination textures.

use wgpu::TextureFormat;

/// Graffitty 4 `Environment.ToneMapper` modes exposed by
/// `SnowyHillWorld`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TonemapMode {
    /// `Environment.TONE_MAPPER_LINEAR` (Snowy Hill default).
    Linear,
    /// `Environment.TONE_MAPPER_FILMIC` (Hable curve with 2.0 exposure bias; Bistro default).
    Filmic,
    /// `Environment.TONE_MAPPER_ACES` (Hill RRT+ODT fitted curve with 1.8 exposure bias).
    Aces,
    /// `Environment.TONE_MAPPER_AGX` (Troy Sobotka AgX log2 + 6th-order sigmoid).
    Agx,
}

impl TonemapMode {
    fn as_f32(self) -> f32 {
        match self {
            Self::Linear => 0.0,
            Self::Filmic => 1.0,
            Self::Aces => 2.0,
            Self::Agx => 3.0,
        }
    }
}

/// Graffitty 4 `Environment.GlowBlendMode` modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlowBlendMode {
    /// Linear HDR addition before tonemapping (`color + glow`).
    Additive,
    /// Non-clipping screen blend after tonemapping (`c + g - c * g`).
    Screen,
    /// Graffitty soft-light lift after tonemapping (exact identity at `glow ==
    /// 0`).
    SoftLight,
    /// Linear interpolation toward the bloom buffer using `glow.bloom`.
    Mix,
}

impl GlowBlendMode {
    fn as_f32(self) -> f32 {
        match self {
            Self::Additive => 0.0,
            Self::Screen => 1.0,
            Self::SoftLight => 2.0,
            Self::Mix => 3.0,
        }
    }
}

/// Multi-level bloom / glow configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlowParams {
    pub enabled: bool,
    /// Overall glow multiplier (`Environment.glow_intensity`).
    pub intensity: f32,
    /// Secondary strength scale (`Environment.glow_strength`).
    pub strength: f32,
    /// Unthresholded wide-bloom floor (`Environment.glow_bloom`, `0.0..=1.0`).
    pub bloom: f32,
    /// Brightness threshold above which highlights emit bloom (`Environment.glow_hdr_threshold`).
    pub hdr_threshold: f32,
    /// Soft-knee transition scale around `hdr_threshold` (`Environment.glow_hdr_scale`).
    pub hdr_scale: f32,
    /// Upper clamp on bright-pass luminance (`Environment.glow_hdr_luminance_cap`).
    pub hdr_luminance_cap: f32,
    /// How the bloom pyramid composites over the scene.
    pub blend_mode: GlowBlendMode,
    /// Per-level weights `[1/2, 1/4, 1/8, 1/16]` for the 4-level pyramid.
    pub levels: [f32; 4],
    /// Extract soft-knee highlights per source texel before downsampling instead
    /// of Karis-averaging first, preserving small emitters (e.g. Bistro fairy
    /// lights and thin sconces) surrounded by dark night sky.
    pub prefilter_per_sample: bool,
    /// Full-resolution 3x3 tent emitter halo multiplier (`0.0` off).
    /// Recovers tight 1-2 px glow around clipped LDR emitters without widening
    /// the outer mip-pyramid halo or lifting midtones.
    pub tight_halo: f32,
}

impl Default for GlowParams {
    fn default() -> Self {
        Self {
            enabled: false,
            intensity: 0.0,
            strength: 1.0,
            bloom: 0.0,
            hdr_threshold: 1.0,
            hdr_scale: 2.0,
            hdr_luminance_cap: 12.0,
            blend_mode: GlowBlendMode::SoftLight,
            levels: [0.35, 0.35, 0.20, 0.10],
            prefilter_per_sample: false,
            tight_halo: 0.0,
        }
    }
}

impl GlowParams {
    fn pyramid_active(&self) -> bool {
        self.enabled
            && self.intensity.is_finite()
            && self.intensity > 0.0
            && self.strength.is_finite()
            && self.strength > 0.0
            && self.levels.iter().any(|&w| w.is_finite() && w > 0.0)
    }

    fn is_active(&self) -> bool {
        self.enabled
            && self.intensity.is_finite()
            && self.intensity > 0.0
            && self.strength.is_finite()
            && self.strength > 0.0
            && (self.levels.iter().any(|&w| w.is_finite() && w > 0.0)
                || (self.tight_halo.is_finite() && self.tight_halo > 0.0))
    }

    fn sanitized(self) -> Self {
        let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        Self {
            enabled: self.enabled,
            intensity: finite(self.intensity, 0.0).clamp(0.0, 8.0),
            strength: finite(self.strength, 1.0).clamp(0.0, 4.0),
            bloom: finite(self.bloom, 0.0).clamp(0.0, 1.0),
            hdr_threshold: finite(self.hdr_threshold, 1.0).clamp(0.0, 16.0),
            hdr_scale: finite(self.hdr_scale, 2.0).clamp(0.0, 8.0),
            hdr_luminance_cap: finite(self.hdr_luminance_cap, 12.0).clamp(0.25, 256.0),
            blend_mode: self.blend_mode,
            levels: self.levels.map(|w| finite(w, 0.0).clamp(0.0, 4.0)),
            prefilter_per_sample: self.prefilter_per_sample,
            tight_halo: finite(self.tight_halo, 0.0).clamp(0.0, 16.0),
        }
    }
}

/// Exposure, tonemapping, and color grading parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradingParams {
    /// Linear exposure scale in EV stops (`2^exposure_ev`).
    pub exposure_ev: f32,
    pub tonemap: TonemapMode,
    /// White point used by `Filmic` and `Aces` (`Environment.tonemap_white`).
    pub tonemap_white: f32,
    /// Perceptual brightness multiplier (`Environment.adjustment_brightness`, `1.0` neutral).
    pub brightness: f32,
    /// Perceptual contrast around 0.5 (`Environment.adjustment_contrast`, `1.0` neutral).
    pub contrast: f32,
    /// Perceptual saturation (`Environment.adjustment_saturation`, `1.0` neutral).
    pub saturation: f32,
    /// Warm/cool white balance (`-1.0..=1.0`, `0.0` neutral; positive = warmer).
    pub temperature: f32,
    /// Green/magenta white balance (`-1.0..=1.0`, `0.0` neutral).
    pub tint: f32,
    /// Linear shadow color multiplier (`[1.0, 1.0, 1.0]` neutral).
    pub shadow_tint: [f32; 3],
    /// Linear highlight color multiplier (`[1.0, 1.0, 1.0]` neutral).
    pub highlight_tint: [f32; 3],
    /// Smooth radial corner framing (`0.0..=1.0`, `0.0` off).
    pub vignette_strength: f32,
}

impl Default for GradingParams {
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            tonemap: TonemapMode::Linear,
            tonemap_white: 1.0,
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            temperature: 0.0,
            tint: 0.0,
            shadow_tint: [1.0, 1.0, 1.0],
            highlight_tint: [1.0, 1.0, 1.0],
            vignette_strength: 0.0,
        }
    }
}

impl GradingParams {
    fn sanitized(self) -> Self {
        let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        Self {
            exposure_ev: finite(self.exposure_ev, 0.0).clamp(-12.0, 12.0),
            tonemap: self.tonemap,
            tonemap_white: finite(self.tonemap_white, 1.0).clamp(0.1, 64.0),
            brightness: finite(self.brightness, 1.0).clamp(0.0, 4.0),
            contrast: finite(self.contrast, 1.0).clamp(0.0, 4.0),
            saturation: finite(self.saturation, 1.0).clamp(0.0, 4.0),
            temperature: finite(self.temperature, 0.0).clamp(-1.0, 1.0),
            tint: finite(self.tint, 0.0).clamp(-1.0, 1.0),
            shadow_tint: self.shadow_tint.map(|c| finite(c, 1.0).clamp(0.0, 2.0)),
            highlight_tint: self.highlight_tint.map(|c| finite(c, 1.0).clamp(0.0, 2.0)),
            vignette_strength: finite(self.vignette_strength, 0.0).clamp(0.0, 1.0),
        }
    }
}

/// Thin-lens depth-of-field parameters matching `TerminalEffects`
/// (`camera_attributes_set_dof_blur`) and `weather.wgsl`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DofParams {
    pub enabled: bool,
    /// Focus plane distance in world metres (camera eye to terminal sheet).
    pub focus_distance: f32,
    /// Maximum circle-of-confusion radius in target pixels at infinity.
    pub blur_radius: f32,
    /// Camera near clip plane in metres (for linearizing `Depth24Plus`).
    pub near: f32,
    /// Camera far clip plane in metres (for linearizing `Depth24Plus`).
    pub far: f32,
}

impl Default for DofParams {
    fn default() -> Self {
        Self {
            enabled: false,
            focus_distance: 1.0,
            blur_radius: 0.0,
            near: 0.05,
            far: 1000.0,
        }
    }
}

impl DofParams {
    pub fn is_active(&self) -> bool {
        self.enabled
            && self.focus_distance.is_finite()
            && self.focus_distance > 0.0
            && self.blur_radius.is_finite()
            && self.blur_radius > 0.0
    }

    fn sanitized(self) -> Self {
        let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        let near = finite(self.near, 0.05).clamp(0.001, 100.0);
        let far = finite(self.far, 1000.0).clamp(near + 0.01, 100_000.0);
        Self {
            enabled: self.enabled,
            focus_distance: finite(self.focus_distance, 1.0).clamp(0.05, 100_000.0),
            blur_radius: finite(self.blur_radius, 0.0).clamp(0.0, 64.0),
            near,
            far,
        }
    }

    /// Thin-lens circle-of-confusion radius in target pixels at `linear_depth`.
    pub fn coc_pixels(self, linear_depth: f32) -> f32 {
        let s = self.sanitized();
        if !s.is_active() || !linear_depth.is_finite() {
            return 0.0;
        }
        let depth = linear_depth.max(s.near);
        let max_radius = (s.blur_radius * 1.5).min(40.0);
        ((1.0 - s.focus_distance / depth).abs() * s.blur_radius).min(max_radius)
    }
}

/// Complete post-processing parameters for [`LandscapePost`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LandscapePostParams {
    pub glow: GlowParams,
    pub grading: GradingParams,
    pub dof: DofParams,
}

impl LandscapePostParams {
    /// Parses a world creator's `post` configuration from JSON (`world.configure`).
    ///
    /// - `null`, `false`, or `"none"` returns `Ok(None)` (keep original rendering).
    /// - A named preset string selects a built-in look (`"bistro_ldr"`, `"bistro_hdr"`,
    ///   `"snowy_hill_ldr"`, `"snowy_hill_hdr"`, `"identity"`, `"filmic"`, `"aces"`, `"agx"`).
    /// - An object `{ preset?, glow?, grading? }` starts from the optional `preset`
    ///   (or neutral defaults) and applies validated overrides.
    pub fn from_json(value: &serde_json::Value) -> Result<Option<Self>, String> {
        let named = |name: &str| -> Result<Option<Self>, String> {
            match name {
                "none" => Ok(None),
                "identity" => Ok(Some(Self::identity())),
                "bistro" | "bistro_ldr" => Ok(Some(Self::bistro_ldr())),
                "bistro_hdr" => Ok(Some(Self::bistro_hdr())),
                "snowy_hill_ldr" => Ok(Some(Self::snowy_hill_ldr())),
                "snowy_hill_hdr" => Ok(Some(Self::snowy_hill_hdr())),
                "filmic" => Ok(Some(Self {
                    grading: GradingParams {
                        tonemap: TonemapMode::Filmic,
                        ..GradingParams::default()
                    },
                    ..Self::default()
                })),
                "aces" => Ok(Some(Self {
                    grading: GradingParams {
                        tonemap: TonemapMode::Aces,
                        ..GradingParams::default()
                    },
                    ..Self::default()
                })),
                "agx" => Ok(Some(Self {
                    grading: GradingParams {
                        tonemap: TonemapMode::Agx,
                        ..GradingParams::default()
                    },
                    ..Self::default()
                })),
                _ => Err(format!("unknown post preset {name:?}")),
            }
        };
        let num = |v: &serde_json::Value, name: &str, lo: f32, hi: f32| -> Result<f32, String> {
            let n = v
                .as_f64()
                .ok_or_else(|| format!("post.{name} must be a number"))? as f32;
            if !n.is_finite() || !(lo..=hi).contains(&n) {
                return Err(format!("post.{name} must be between {lo} and {hi}"));
            }
            Ok(n)
        };
        let bool_val = |v: &serde_json::Value, name: &str| -> Result<bool, String> {
            v.as_bool()
                .ok_or_else(|| format!("post.{name} must be a boolean"))
        };
        match value {
            serde_json::Value::Null | serde_json::Value::Bool(false) => Ok(None),
            serde_json::Value::String(name) => named(name),
            serde_json::Value::Object(map) => {
                let mut params = Self::default();
                let mut disabled = false;
                if let Some(preset) = map.get("preset") {
                    let name = preset
                        .as_str()
                        .ok_or_else(|| "post.preset must be a string".to_string())?;
                    match named(name)? {
                        Some(base) => params = base,
                        None => disabled = true,
                    }
                }
                for (key, val) in map {
                    match key.as_str() {
                        "preset" => {}
                        "glow" => {
                            if disabled {
                                return Err("post.preset = \"none\" cannot be combined with post.glow".into());
                            }
                            let obj = val
                                .as_object()
                                .ok_or_else(|| "post.glow must be an object".to_string())?;
                            for (field, fv) in obj {
                                let name = format!("glow.{field}");
                                match field.as_str() {
                                    "enabled" => params.glow.enabled = bool_val(fv, &name)?,
                                    "intensity" => params.glow.intensity = num(fv, &name, 0.0, 8.0)?,
                                    "strength" => params.glow.strength = num(fv, &name, 0.0, 4.0)?,
                                    "bloom" => params.glow.bloom = num(fv, &name, 0.0, 1.0)?,
                                    "hdr_threshold" => params.glow.hdr_threshold = num(fv, &name, 0.0, 16.0)?,
                                    "hdr_scale" => params.glow.hdr_scale = num(fv, &name, 0.0, 8.0)?,
                                    "hdr_luminance_cap" => params.glow.hdr_luminance_cap = num(fv, &name, 0.25, 256.0)?,
                                    "blend_mode" => {
                                        let mode = fv
                                            .as_str()
                                            .ok_or_else(|| "post.glow.blend_mode must be a string".to_string())?;
                                        params.glow.blend_mode = match mode {
                                            "additive" => GlowBlendMode::Additive,
                                            "screen" => GlowBlendMode::Screen,
                                            "soft_light" => GlowBlendMode::SoftLight,
                                            "mix" => GlowBlendMode::Mix,
                                            _ => return Err(format!("unknown post.glow.blend_mode {mode:?}")),
                                        };
                                    }
                                    "levels" => {
                                        let arr = fv
                                            .as_array()
                                            .filter(|a| a.len() == 4)
                                            .ok_or_else(|| "post.glow.levels must be an array of 4 numbers".to_string())?;
                                        for (i, item) in arr.iter().enumerate() {
                                            params.glow.levels[i] = num(item, &format!("glow.levels[{i}]"), 0.0, 4.0)?;
                                        }
                                    }
                                    "prefilter_per_sample" => params.glow.prefilter_per_sample = bool_val(fv, &name)?,
                                    "tight_halo" => params.glow.tight_halo = num(fv, &name, 0.0, 16.0)?,
                                    _ => return Err(format!("unknown post.glow field {field:?}")),
                                }
                            }
                        }
                        "grading" => {
                            if disabled {
                                return Err("post.preset = \"none\" cannot be combined with post.grading".into());
                            }
                            let obj = val
                                .as_object()
                                .ok_or_else(|| "post.grading must be an object".to_string())?;
                            for (field, fv) in obj {
                                let name = format!("grading.{field}");
                                match field.as_str() {
                                    "exposure_ev" => params.grading.exposure_ev = num(fv, &name, -12.0, 12.0)?,
                                    "tonemap" => {
                                        let mode = fv
                                            .as_str()
                                            .ok_or_else(|| "post.grading.tonemap must be a string".to_string())?;
                                        params.grading.tonemap = match mode {
                                            "linear" => TonemapMode::Linear,
                                            "filmic" => TonemapMode::Filmic,
                                            "aces" => TonemapMode::Aces,
                                            "agx" => TonemapMode::Agx,
                                            _ => return Err(format!("unknown post.grading.tonemap {mode:?}")),
                                        };
                                    }
                                    "tonemap_white" => params.grading.tonemap_white = num(fv, &name, 0.1, 64.0)?,
                                    "brightness" => params.grading.brightness = num(fv, &name, 0.0, 4.0)?,
                                    "contrast" => params.grading.contrast = num(fv, &name, 0.0, 4.0)?,
                                    "saturation" => params.grading.saturation = num(fv, &name, 0.0, 4.0)?,
                                    "temperature" => params.grading.temperature = num(fv, &name, -1.0, 1.0)?,
                                    "tint" => params.grading.tint = num(fv, &name, -1.0, 1.0)?,
                                    "shadow_tint" | "highlight_tint" => {
                                        let arr = fv
                                            .as_array()
                                            .filter(|a| a.len() == 3)
                                            .ok_or_else(|| format!("post.{name} must be an array of 3 numbers"))?;
                                        let target = if field == "shadow_tint" {
                                            &mut params.grading.shadow_tint
                                        } else {
                                            &mut params.grading.highlight_tint
                                        };
                                        for (i, item) in arr.iter().enumerate() {
                                            target[i] = num(item, &format!("{name}[{i}]"), 0.0, 2.0)?;
                                        }
                                    }
                                    "vignette_strength" => params.grading.vignette_strength = num(fv, &name, 0.0, 1.0)?,
                                    _ => return Err(format!("unknown post.grading field {field:?}")),
                                }
                            }
                        }
                        _ => return Err(format!("unknown post field {key:?}")),
                    }
                }
                if disabled {
                    Ok(None)
                } else {
                    Ok(Some(params))
                }
            }
            _ => Err("post must be a preset name, an object, false, or null".into()),
        }
    }

    /// Exact no-op passthrough: bloom disabled, linear 1:1 tonemap, neutral grading.
    pub fn identity() -> Self {
        Self::default()
    }

    /// Snowy Hill preset for `Landscape`'s already-exposed LDR output
    /// (where `landscape.rs` has already applied `-1.8 EV` linear exposure).
    ///
    /// Adds a multi-level soft warm halo around floodlit masonry and subtle
    /// cool-shadow / warm-highlight night grading without double-exposing.
    pub fn snowy_hill_ldr() -> Self {
        Self {
            glow: GlowParams {
                enabled: true,
                intensity: 0.22,
                strength: 1.0,
                bloom: 0.06,
                hdr_threshold: 0.68,
                hdr_scale: 1.5,
                hdr_luminance_cap: 12.0,
                blend_mode: GlowBlendMode::Screen,
                levels: [0.35, 0.35, 0.20, 0.10],
                prefilter_per_sample: false,
                tight_halo: 0.0,
            },
            grading: GradingParams {
                exposure_ev: 0.0,
                tonemap: TonemapMode::Linear,
                tonemap_white: 1.0,
                brightness: 1.0,
                contrast: 1.04,
                saturation: 1.06,
                temperature: 0.04,
                tint: 0.0,
                shadow_tint: [0.96, 0.98, 1.04],
                highlight_tint: [1.03, 1.00, 0.96],
                vignette_strength: 0.08,
            },
            dof: DofParams::default(),
        }
    }

    /// Snowy Hill preset for a linear HDR (`Rgba16Float`) scene buffer: `-1.8 EV`
    /// exposure (`2^-1.8 ≈ 0.28717`), linear tonemapping, and HDR glow.
    pub fn snowy_hill_hdr() -> Self {
        Self {
            glow: GlowParams {
                enabled: true,
                intensity: 0.25,
                strength: 1.0,
                bloom: 0.04,
                hdr_threshold: 1.0,
                hdr_scale: 2.0,
                hdr_luminance_cap: 12.0,
                blend_mode: GlowBlendMode::SoftLight,
                levels: [0.35, 0.35, 0.20, 0.10],
                prefilter_per_sample: false,
                tight_halo: 0.0,
            },
            grading: GradingParams {
                exposure_ev: -1.8,
                tonemap: TonemapMode::Linear,
                tonemap_white: 1.0,
                ..GradingParams::default()
            },
            dof: DofParams::default(),
        }
    }

    /// Bistro baked-night preset for `Landscape`'s already-filmic-tonemapped LDR
    /// output.
    ///
    /// Adds `BistroBaked` lamp glow (`glow_intensity = 0.12`, `SoftLight`)
    /// without double-tonemapping or double-grading. Uses a narrow threshold
    /// (`0.92`, `hdr_scale = 0.12`) so midtones stay untouched, per-sample
    /// prefiltering so tiny fairy lights survive downsampling, and a full-res
    /// 3x3 tight halo.
    pub fn bistro_ldr() -> Self {
        Self {
            glow: GlowParams {
                enabled: true,
                intensity: 0.12,
                strength: 3.0,
                bloom: 0.0,
                hdr_threshold: 0.92,
                hdr_scale: 0.12,
                hdr_luminance_cap: 12.0,
                blend_mode: GlowBlendMode::SoftLight,
                levels: [0.40, 0.30, 0.18, 0.12],
                prefilter_per_sample: true,
                tight_halo: 10.0,
            },
            grading: GradingParams::default(),
            dof: DofParams::default(),
        }
    }

    /// Bistro baked-night preset matching `../bistro-world/BistroBaked`:
    /// `TONE_MAPPER_FILMIC`, `glow_enabled = true`, `glow_intensity = 0.12`.
    pub fn bistro_hdr() -> Self {
        Self {
            glow: GlowParams {
                enabled: true,
                intensity: 0.12,
                strength: 1.0,
                bloom: 0.0,
                hdr_threshold: 1.0,
                hdr_scale: 2.0,
                hdr_luminance_cap: 12.0,
                blend_mode: GlowBlendMode::SoftLight,
                levels: [0.35, 0.35, 0.20, 0.10],
                prefilter_per_sample: false,
                tight_halo: 0.0,
            },
            grading: GradingParams {
                exposure_ev: 0.0,
                tonemap: TonemapMode::Filmic,
                tonemap_white: 1.0,
                ..GradingParams::default()
            },
            dof: DofParams::default(),
        }
    }

    fn sanitized(self) -> Self {
        Self {
            glow: self.glow.sanitized(),
            grading: self.grading.sanitized(),
            dof: self.dof.sanitized(),
        }
    }
}

/// 48-byte uniform block for `fs_prefilter`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct PrefilterUniforms {
    /// `[1.0/src_w, 1.0/src_h, decode_srgb, exposure_scale]`
    texel_exposure: [f32; 4],
    /// `[threshold, knee, bloom_floor, luminance_cap]`
    threshold: [f32; 4],
    /// `[prefilter_mode (0=box, 1=karis, 2=per_sample_bright), 0.0, 0.0, 0.0]`
    flags: [f32; 4],
}

/// 32-byte uniform block for `fs_downsample` and `fs_upsample`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct BlurUniforms {
    /// `[1.0/in_w, 1.0/in_h, radius_scale, 0.0]`
    texel: [f32; 4],
    /// `[base_weight, upsample_weight, 0.0, 0.0]`
    weights: [f32; 4],
}

/// 128-byte uniform block for `fs_composite`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct CompositeUniforms {
    /// `[exposure_scale, tonemap_mode, tonemap_white, decode_srgb]`
    exposure_tone: [f32; 4],
    /// `[glow_scale, glow_blend_mode, glow_bloom, encode_srgb]`
    glow: [f32; 4],
    /// `[brightness, contrast, saturation, vignette_strength]`
    grading: [f32; 4],
    /// `[temperature, tint, glow_active, 0.0]`
    balance: [f32; 4],
    /// `[r, g, b, 0.0]`
    shadow_tint: [f32; 4],
    /// `[r, g, b, 0.0]`
    highlight_tint: [f32; 4],
    /// `[dst_w, dst_h, 1.0/src_w, 1.0/src_h]`
    viewport: [f32; 4],
    /// `[tight_halo_scale, hdr_threshold, knee, hdr_luminance_cap]`
    tight_params: [f32; 4],
}

/// 48-byte uniform block for `fs_dof`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct DofUniforms {
    /// `[focus_distance, blur_radius_px, near, far]`
    lens: [f32; 4],
    /// `[1.0/src_w, 1.0/src_h, has_depth (0/1), decode_srgb (0/1)]`
    texel: [f32; 4],
    /// `[encode_srgb (0/1), 0.0, 0.0, 0.0]`
    flags: [f32; 4],
}

const PREFILTER_UNIFORM_SIZE: u64 = std::mem::size_of::<PrefilterUniforms>() as u64;
const BLUR_UNIFORM_SIZE: u64 = std::mem::size_of::<BlurUniforms>() as u64;
const COMPOSITE_UNIFORM_SIZE: u64 = std::mem::size_of::<CompositeUniforms>() as u64;
const DOF_UNIFORM_SIZE: u64 = std::mem::size_of::<DofUniforms>() as u64;
const MIP_LEVELS: usize = 4;

const COMMON_WGSL: &str = r#"
struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = pos[vi];
    let uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return VsOut(vec4<f32>(p, 0.0, 1.0), uv);
}

fn srgb_to_linear_channel(c: f32) -> f32 {
    let x = max(c, 0.0);
    if (x <= 0.04045) {
        return x / 12.92;
    }
    return pow((x + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(rgb.r),
        srgb_to_linear_channel(rgb.g),
        srgb_to_linear_channel(rgb.b),
    );
}

fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if (x <= 0.0031308) {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        linear_to_srgb_channel(rgb.r),
        linear_to_srgb_channel(rgb.g),
        linear_to_srgb_channel(rgb.b),
    );
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn decode_source(rgb: vec3<f32>, decode_flag: f32) -> vec3<f32> {
    return select(max(rgb, vec3<f32>(0.0)), srgb_to_linear(rgb), decode_flag > 0.5);
}

fn extract_bright(
    c: vec3<f32>,
    threshold: f32,
    knee: f32,
    bloom_floor: f32,
    lum_cap: f32,
) -> vec3<f32> {
    let k = max(knee, 1e-4);
    let peak = max(max(c.r, c.g), c.b);
    let soft = clamp(peak - threshold + k, 0.0, 2.0 * k);
    let soft_contrib = (soft * soft) / (4.0 * k);
    let excess = max(peak - threshold, soft_contrib);
    var bloom = c * (excess / max(peak, 1e-5)) + c * bloom_floor;
    let bloom_peak = max(max(bloom.r, bloom.g), bloom.b);
    if (bloom_peak > lum_cap) {
        bloom *= lum_cap / bloom_peak;
    }
    return max(bloom, vec3<f32>(0.0));
}
"#;

const PREFILTER_WGSL: &str = r#"
struct PrefilterUniforms {
    texel_exposure: vec4<f32>,
    threshold: vec4<f32>,
    flags: vec4<f32>,
}

@group(0) @binding(0) var<uniform> pre_u: PrefilterUniforms;
@group(0) @binding(1) var pre_tex: texture_2d<f32>;
@group(0) @binding(2) var pre_smp: sampler;

fn karis_weight(c: vec3<f32>) -> f32 {
    return 1.0 / (1.0 + max(luminance(c), 0.0));
}

@fragment
fn fs_prefilter(v: VsOut) -> @location(0) vec4<f32> {
    let t = pre_u.texel_exposure.xy;
    let dec = pre_u.texel_exposure.z;
    let exp_scale = pre_u.texel_exposure.w;
    let per_sample = pre_u.flags.x > 1.5;
    // Per-sample bright-pass hits the exact centers of the 4 source texels
    // inside each half-res cell (`+-0.5 * t`) so 1-2 px emitters are not
    // bilinearly diluted below `threshold` before extraction.
    let tap = select(t, t * 0.5, per_sample);

    let c0 = decode_source(textureSample(pre_tex, pre_smp, v.uv + vec2<f32>(-tap.x, -tap.y)).rgb, dec) * exp_scale;
    let c1 = decode_source(textureSample(pre_tex, pre_smp, v.uv + vec2<f32>( tap.x, -tap.y)).rgb, dec) * exp_scale;
    let c2 = decode_source(textureSample(pre_tex, pre_smp, v.uv + vec2<f32>(-tap.x,  tap.y)).rgb, dec) * exp_scale;
    let c3 = decode_source(textureSample(pre_tex, pre_smp, v.uv + vec2<f32>( tap.x,  tap.y)).rgb, dec) * exp_scale;

    let threshold = pre_u.threshold.x;
    let knee = pre_u.threshold.y;
    let bloom_floor = pre_u.threshold.z;
    let lum_cap = pre_u.threshold.w;

    if (per_sample) {
        let b0 = extract_bright(c0, threshold, knee, bloom_floor, lum_cap);
        let b1 = extract_bright(c1, threshold, knee, bloom_floor, lum_cap);
        let b2 = extract_bright(c2, threshold, knee, bloom_floor, lum_cap);
        let b3 = extract_bright(c3, threshold, knee, bloom_floor, lum_cap);
        return vec4<f32>(0.25 * (b0 + b1 + b2 + b3), 1.0);
    }

    var avg: vec3<f32>;
    if (pre_u.flags.x > 0.5) {
        let w0 = karis_weight(c0);
        let w1 = karis_weight(c1);
        let w2 = karis_weight(c2);
        let w3 = karis_weight(c3);
        let wsum = max(w0 + w1 + w2 + w3, 1e-5);
        avg = (c0 * w0 + c1 * w1 + c2 * w2 + c3 * w3) / wsum;
    } else {
        avg = 0.25 * (c0 + c1 + c2 + c3);
    }

    let bloom = extract_bright(avg, threshold, knee, bloom_floor, lum_cap);
    return vec4<f32>(bloom, 1.0);
}
"#;

const DOWNSAMPLE_WGSL: &str = r#"
struct BlurUniforms {
    texel: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> down_u: BlurUniforms;
@group(0) @binding(1) var down_tex: texture_2d<f32>;
@group(0) @binding(2) var down_smp: sampler;

@fragment
fn fs_downsample(v: VsOut) -> @location(0) vec4<f32> {
    let t = down_u.texel.xy;
    let uv = v.uv;

    let a = textureSample(down_tex, down_smp, uv + vec2<f32>(-2.0 * t.x,  2.0 * t.y)).rgb;
    let b = textureSample(down_tex, down_smp, uv + vec2<f32>( 0.0,        2.0 * t.y)).rgb;
    let c = textureSample(down_tex, down_smp, uv + vec2<f32>( 2.0 * t.x,  2.0 * t.y)).rgb;

    let d = textureSample(down_tex, down_smp, uv + vec2<f32>(-2.0 * t.x,  0.0)).rgb;
    let e = textureSample(down_tex, down_smp, uv).rgb;
    let f = textureSample(down_tex, down_smp, uv + vec2<f32>( 2.0 * t.x,  0.0)).rgb;

    let g = textureSample(down_tex, down_smp, uv + vec2<f32>(-2.0 * t.x, -2.0 * t.y)).rgb;
    let h = textureSample(down_tex, down_smp, uv + vec2<f32>( 0.0,       -2.0 * t.y)).rgb;
    let i = textureSample(down_tex, down_smp, uv + vec2<f32>( 2.0 * t.x, -2.0 * t.y)).rgb;

    let j = textureSample(down_tex, down_smp, uv + vec2<f32>(-t.x,  t.y)).rgb;
    let k = textureSample(down_tex, down_smp, uv + vec2<f32>( t.x,  t.y)).rgb;
    let l = textureSample(down_tex, down_smp, uv + vec2<f32>(-t.x, -t.y)).rgb;
    let m = textureSample(down_tex, down_smp, uv + vec2<f32>( t.x, -t.y)).rgb;

    let rgb = e * 0.125
        + (a + c + g + i) * 0.03125
        + (b + d + f + h) * 0.0625
        + (j + k + l + m) * 0.125;
    return vec4<f32>(max(rgb, vec3<f32>(0.0)), 1.0);
}
"#;

const UPSAMPLE_WGSL: &str = r#"
struct BlurUniforms {
    texel: vec4<f32>,
    weights: vec4<f32>,
}

@group(0) @binding(0) var<uniform> up_u: BlurUniforms;
@group(0) @binding(1) var up_base_tex: texture_2d<f32>;
@group(0) @binding(2) var up_small_tex: texture_2d<f32>;
@group(0) @binding(3) var up_smp: sampler;

@fragment
fn fs_upsample(v: VsOut) -> @location(0) vec4<f32> {
    let t = up_u.texel.xy * up_u.texel.z;
    let uv = v.uv;

    let s0 = textureSample(up_small_tex, up_smp, uv + vec2<f32>(-t.x,  t.y)).rgb;
    let s1 = textureSample(up_small_tex, up_smp, uv + vec2<f32>( 0.0,  t.y)).rgb;
    let s2 = textureSample(up_small_tex, up_smp, uv + vec2<f32>( t.x,  t.y)).rgb;

    let s3 = textureSample(up_small_tex, up_smp, uv + vec2<f32>(-t.x,  0.0)).rgb;
    let s4 = textureSample(up_small_tex, up_smp, uv).rgb;
    let s5 = textureSample(up_small_tex, up_smp, uv + vec2<f32>( t.x,  0.0)).rgb;

    let s6 = textureSample(up_small_tex, up_smp, uv + vec2<f32>(-t.x, -t.y)).rgb;
    let s7 = textureSample(up_small_tex, up_smp, uv + vec2<f32>( 0.0, -t.y)).rgb;
    let s8 = textureSample(up_small_tex, up_smp, uv + vec2<f32>( t.x, -t.y)).rgb;

    let tent = (s0 + s2 + s6 + s8) * (1.0 / 16.0)
        + (s1 + s3 + s5 + s7) * (2.0 / 16.0)
        + s4 * (4.0 / 16.0);

    let base = textureSample(up_base_tex, up_smp, uv).rgb;
    let rgb = base * up_u.weights.x + tent * up_u.weights.y;
    return vec4<f32>(max(rgb, vec3<f32>(0.0)), 1.0);
}
"#;

const COMPOSITE_WGSL: &str = r#"
struct CompositeUniforms {
    exposure_tone: vec4<f32>,
    glow: vec4<f32>,
    grading: vec4<f32>,
    balance: vec4<f32>,
    shadow_tint: vec4<f32>,
    highlight_tint: vec4<f32>,
    viewport: vec4<f32>,
    tight_params: vec4<f32>,
}

@group(0) @binding(0) var<uniform> comp_u: CompositeUniforms;
@group(0) @binding(1) var comp_src_tex: texture_2d<f32>;
@group(0) @binding(2) var comp_bloom_tex: texture_2d<f32>;
@group(0) @binding(3) var comp_smp: sampler;

fn hable(x: vec3<f32>) -> vec3<f32> {
    return ((x * (0.22 * x + 0.03) + 0.002) / (x * (0.22 * x + 0.30) + 0.06)) - (0.01 / 0.30);
}

fn tonemap_filmic(color: vec3<f32>, white: f32) -> vec3<f32> {
    let bias = 2.0;
    let white_scale = max(hable(vec3<f32>(white * bias)).x, 1e-6);
    return clamp(hable(max(color, vec3<f32>(0.0)) * bias) / white_scale, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap_aces(color: vec3<f32>, white: f32) -> vec3<f32> {
    const rgb_to_rrt = mat3x3<f32>(
        vec3<f32>(0.59719, 0.07600, 0.02840),
        vec3<f32>(0.35458, 0.90834, 0.13383),
        vec3<f32>(0.04823, 0.01566, 0.83777),
    );
    const odt_to_rgb = mat3x3<f32>(
        vec3<f32>(1.60475, -0.10208, -0.00327),
        vec3<f32>(-0.53108, 1.10813, -0.07276),
        vec3<f32>(-0.07367, -0.00605, 1.07602),
    );
    const A: f32 = 0.0245786;
    const B: f32 = 0.000090537;
    const C: f32 = 0.983729;
    const D: f32 = 0.432951;
    const E: f32 = 0.238081;
    let bias = 1.8;
    let x = rgb_to_rrt * (max(color, vec3<f32>(0.0)) * bias);
    let num = x * (x + A) - B;
    let den = x * (C * x + D) + E;
    let mapped = odt_to_rgb * (num / den);
    let w = max(white, 0.1) * bias;
    let white_scale = max((w * (w + A) - B) / (w * (C * w + D) + E), 1e-6);
    return clamp(mapped / white_scale, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn tonemap_agx(color: vec3<f32>) -> vec3<f32> {
    const agx_mat = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    const agx_mat_inv = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    const min_ev: f32 = -12.47393;
    const max_ev: f32 = 4.026069;
    var x = agx_mat * max(color, vec3<f32>(1e-10));
    x = clamp(log2(x), vec3<f32>(min_ev), vec3<f32>(max_ev));
    x = (x - min_ev) / (max_ev - min_ev);
    let x2 = x * x;
    let x4 = x2 * x2;
    x = 15.5 * x4 * x2
        - 40.14 * x4 * x
        + 31.96 * x4
        - 6.868 * x2 * x
        + 0.4298 * x2
        + 0.1191 * x
        - 0.00232;
    x = clamp(agx_mat_inv * x, vec3<f32>(0.0), vec3<f32>(1.0));
    return pow(x, vec3<f32>(2.2));
}

fn apply_tonemap(color: vec3<f32>, mode: f32, white: f32) -> vec3<f32> {
    if (mode < 0.5) {
        return clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    if (mode < 1.5) {
        return tonemap_filmic(color, white);
    }
    if (mode < 2.5) {
        return tonemap_aces(color, white);
    }
    return tonemap_agx(color);
}

fn apply_white_balance(color: vec3<f32>, temperature: f32, tint: f32) -> vec3<f32> {
    if (abs(temperature) < 1e-5 && abs(tint) < 1e-5) {
        return color;
    }
    let gain = vec3<f32>(
        exp2(temperature * 0.35 + tint * 0.10),
        exp2(-tint * 0.25),
        exp2(-temperature * 0.35 + tint * 0.10),
    );
    let norm = max(luminance(gain), 1e-5);
    return color * (gain / norm);
}

@fragment
fn fs_composite(v: VsOut) -> @location(0) vec4<f32> {
    let raw = textureSample(comp_src_tex, comp_smp, v.uv);
    let bloom_sample = textureSample(comp_bloom_tex, comp_smp, v.uv).rgb;

    let exp_scale = comp_u.exposure_tone.x;
    let tm_mode = comp_u.exposure_tone.y;
    let tm_white = comp_u.exposure_tone.z;
    let dec = comp_u.exposure_tone.w;

    let glow_scale = comp_u.glow.x;
    let glow_mode = comp_u.glow.y;
    let glow_bloom = comp_u.glow.z;
    let enc_srgb = comp_u.glow.w;
    let glow_active = comp_u.balance.z > 0.5;

    var lin = decode_source(raw.rgb, dec) * exp_scale;
    var bloom_lin = select(vec3<f32>(0.0), max(bloom_sample, vec3<f32>(0.0)) * glow_scale, glow_active);

    // Optional full-resolution 3x3 tent emitter halo (uniform branch; zero cost when disabled).
    if (glow_active && comp_u.tight_params.x > 1e-5) {
        let t = comp_u.viewport.zw;
        let th = comp_u.tight_params.y;
        let kn = comp_u.tight_params.z;
        let cap = comp_u.tight_params.w;

        let b0 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>(-t.x, -t.y)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b1 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>( 0.0, -t.y)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b2 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>( t.x, -t.y)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b3 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>(-t.x,  0.0)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b4 = extract_bright(lin, th, kn, 0.0, cap);
        let b5 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>( t.x,  0.0)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b6 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>(-t.x,  t.y)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b7 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>( 0.0,  t.y)).rgb, dec) * exp_scale, th, kn, 0.0, cap);
        let b8 = extract_bright(decode_source(textureSample(comp_src_tex, comp_smp, v.uv + vec2<f32>( t.x,  t.y)).rgb, dec) * exp_scale, th, kn, 0.0, cap);

        let tight = (b0 + b2 + b6 + b8) * (1.0 / 16.0)
            + (b1 + b3 + b5 + b7) * (2.0 / 16.0)
            + b4 * (4.0 / 16.0);
        bloom_lin += tight * comp_u.tight_params.x;
    }

    // Additive glow applies in linear HDR before tonemapping.
    if (glow_active && glow_mode < 0.5) {
        lin += bloom_lin;
    }

    // Linear white balance & split shadow/highlight tint before display mapping.
    lin = apply_white_balance(lin, comp_u.balance.x, comp_u.balance.y);
    let luma_lin = clamp(luminance(lin), 0.0, 1.0);
    let tone_tint = mix(comp_u.shadow_tint.rgb, comp_u.highlight_tint.rgb, smoothstep(0.0, 1.0, luma_lin));
    lin = max(lin * tone_tint, vec3<f32>(0.0));

    var mapped = apply_tonemap(lin, tm_mode, tm_white);

    // Post-tonemap glow blend modes (Screen, SoftLight, Mix).
    if (glow_active && glow_mode >= 0.5) {
        if (glow_mode < 1.5) {
            // Screen: c + g - c * g (non-clipping highlight lift, exact identity at g = 0).
            let g = clamp(bloom_lin, vec3<f32>(0.0), vec3<f32>(1.0));
            mapped = clamp(mapped + g - mapped * g, vec3<f32>(0.0), vec3<f32>(1.0));
        } else if (glow_mode < 2.5) {
            // SoftLight glow: blend soft-light lift with screen so bright highlights still
            // cast a gentle colored halo over dark night skies while staying softer than
            // Screen and exact identity when g = 0.
            let g = clamp(bloom_lin, vec3<f32>(0.0), vec3<f32>(1.0));
            let screen = mapped + g - mapped * g;
            let soft_lift = mix(mapped, sqrt(max(mapped, vec3<f32>(0.0))), g);
            mapped = clamp(mix(soft_lift, screen, 0.5), vec3<f32>(0.0), vec3<f32>(1.0));
        } else {
            // Mix: blends toward bloom using glow.bloom factor.
            let factor = clamp(glow_bloom, 0.0, 1.0);
            mapped = clamp(mix(mapped, clamp(bloom_lin, vec3<f32>(0.0), vec3<f32>(1.0)), factor), vec3<f32>(0.0), vec3<f32>(1.0));
        }
    }

    // Graffitty Environment.adjustment_* operates in perceptual sRGB
    // space.
    var srgb = linear_to_srgb(mapped);
    let brightness = comp_u.grading.x;
    let contrast = comp_u.grading.y;
    let saturation = comp_u.grading.z;
    let vignette = comp_u.grading.w;

    if (abs(brightness - 1.0) > 1e-5) {
        srgb = srgb * brightness;
    }
    if (abs(contrast - 1.0) > 1e-5) {
        srgb = mix(vec3<f32>(0.5), srgb, contrast);
    }
    if (abs(saturation - 1.0) > 1e-5) {
        srgb = mix(vec3<f32>(luminance(srgb)), srgb, saturation);
    }
    if (vignette > 1e-5) {
        let centered = (v.uv - vec2<f32>(0.5)) * 2.0;
        let r2 = dot(centered, centered);
        let vig = clamp(1.0 - vignette * smoothstep(0.35, 1.95, r2), 0.0, 1.0);
        srgb *= vig;
    }
    srgb = clamp(srgb, vec3<f32>(0.0), vec3<f32>(1.0));

    let final_rgb = select(srgb_to_linear(srgb), srgb, enc_srgb > 0.5);
    return vec4<f32>(final_rgb, raw.a);
}
"#;

const DOF_WGSL: &str = r#"
struct DofUniforms {
    lens: vec4<f32>,
    texel: vec4<f32>,
    flags: vec4<f32>,
}

@group(0) @binding(0) var<uniform> dof_u: DofUniforms;
@group(0) @binding(1) var dof_src_tex: texture_2d<f32>;
@group(0) @binding(2) var dof_smp: sampler;
// Depth read as plain numbers: OpenGL cannot load from `texture_depth_2d`.
@group(0) @binding(3) var dof_depth_tex: texture_2d<f32>;

fn linearize_depth(z: f32) -> f32 {
    let n = dof_u.lens.z;
    let f = dof_u.lens.w;
    return (n * f) / max(f - z * (f - n), 1e-5);
}

fn sample_linear_depth(uv: vec2<f32>) -> f32 {
    let dims = textureDimensions(dof_depth_tex);
    let max_coord = vec2<i32>(max(i32(dims.x) - 1, 0), max(i32(dims.y) - 1, 0));
    let coord = clamp(vec2<i32>(uv * vec2<f32>(dims)), vec2<i32>(0, 0), max_coord);
    return linearize_depth(textureLoad(dof_depth_tex, coord, 0).r);
}

fn coc_px(linear_depth: f32) -> f32 {
    let focus = dof_u.lens.x;
    let blur = dof_u.lens.y;
    let max_r = min(blur * 1.5, 40.0);
    return min(abs(1.0 - focus / max(linear_depth, dof_u.lens.z)) * blur, max_r);
}

@fragment
fn fs_dof(v: VsOut) -> @location(0) vec4<f32> {
    let center_raw = textureSampleLevel(dof_src_tex, dof_smp, v.uv, 0.0);
    let dec = dof_u.texel.w;
    let enc = dof_u.flags.x;
    let has_depth = dof_u.texel.z > 0.5;
    let blur = dof_u.lens.y;
    if (blur <= 1e-4) {
        return center_raw;
    }

    let center_lin = decode_source(center_raw.rgb, dec);
    let center_depth = select(dof_u.lens.w, sample_linear_depth(v.uv), has_depth);
    let center_coc = select(min(blur, 40.0), coc_px(center_depth), has_depth);
    let gather_r = max(center_coc, select(0.0, min(blur * 0.5, 16.0), has_depth));

    var acc = center_lin;
    var wsum = 1.0;
    let texel = dof_u.texel.xy;
    if (gather_r > 0.25) {
        const TAPS: i32 = 16;
        const GOLDEN_ANGLE: f32 = 2.39996323;
        for (var i: i32 = 0; i < TAPS; i = i + 1) {
            let fi = f32(i);
            let r = sqrt((fi + 0.5) / f32(TAPS)) * gather_r;
            let theta = fi * GOLDEN_ANGLE;
            let tap_uv = clamp(
                v.uv + vec2<f32>(cos(theta), sin(theta)) * r * texel,
                vec2<f32>(0.0),
                vec2<f32>(1.0),
            );
            let tap_lin = decode_source(textureSampleLevel(dof_src_tex, dof_smp, tap_uv, 0.0).rgb, dec);
            var w = 1.0;
            if (has_depth) {
                let tap_depth = sample_linear_depth(tap_uv);
                let tap_coc = coc_px(tap_depth);
                let bg_w = select(
                    0.0,
                    smoothstep(r - 0.75, r + 0.75, center_coc),
                    tap_depth >= center_depth * 0.98,
                );
                let fg_w = select(
                    0.0,
                    smoothstep(r - 0.75, r + 0.75, tap_coc),
                    tap_depth <= center_depth * 1.02,
                );
                w = max(bg_w, fg_w);
            }
            acc += tap_lin * w;
            wsum += w;
        }
    }

    let out_lin = clamp(acc / wsum, vec3<f32>(0.0), vec3<f32>(1.0));
    let out_rgb = select(out_lin, linear_to_srgb(out_lin), enc > 0.5);
    return vec4<f32>(out_rgb, center_raw.a);
}
"#;

fn needs_software_srgb_decode(format: TextureFormat) -> bool {
    matches!(format, TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm)
}

fn needs_software_srgb_encode(format: TextureFormat) -> bool {
    matches!(format, TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm)
}

fn default_bloom_format(device: &wgpu::Device) -> TextureFormat {
    let features = device.features();
    let info = TextureFormat::Rgba16Float.guaranteed_format_features(features);
    let renderable = info
        .allowed_usages
        .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
    let filterable = info
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::FILTERABLE);
    if renderable && filterable {
        TextureFormat::Rgba16Float
    } else {
        TextureFormat::Rgba8UnormSrgb
    }
}

fn mip_dimensions(width: u32, height: u32) -> [[u32; 2]; MIP_LEVELS] {
    let mut dims = [[1u32; 2]; MIP_LEVELS];
    let mut w = width.max(1);
    let mut h = height.max(1);
    for slot in &mut dims {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        *slot = [w, h];
    }
    dims
}

struct MipTarget {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl MipTarget {
    fn new(device: &wgpu::Device, format: TextureFormat, width: u32, height: u32, label: &str) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            _texture: texture,
            view,
            width: width.max(1),
            height: height.max(1),
        }
    }
}

struct BloomPyramid {
    source_size: [u32; 2],
    down: [MipTarget; MIP_LEVELS],
    up: [MipTarget; MIP_LEVELS - 1],
}

impl BloomPyramid {
    fn new(device: &wgpu::Device, format: TextureFormat, width: u32, height: u32) -> Self {
        let dims = mip_dimensions(width, height);
        let down = [
            MipTarget::new(device, format, dims[0][0], dims[0][1], "world bloom down 0"),
            MipTarget::new(device, format, dims[1][0], dims[1][1], "world bloom down 1"),
            MipTarget::new(device, format, dims[2][0], dims[2][1], "world bloom down 2"),
            MipTarget::new(device, format, dims[3][0], dims[3][1], "world bloom down 3"),
        ];
        let up = [
            MipTarget::new(device, format, dims[0][0], dims[0][1], "world bloom up 0"),
            MipTarget::new(device, format, dims[1][0], dims[1][1], "world bloom up 1"),
            MipTarget::new(device, format, dims[2][0], dims[2][1], "world bloom up 2"),
        ];
        Self {
            source_size: [width, height],
            down,
            up,
        }
    }
}

struct SnapshotTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: [u32; 2],
    format: TextureFormat,
}

impl SnapshotTarget {
    fn new(device: &wgpu::Device, format: TextureFormat, size: [u32; 2]) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world post snapshot"),
            size: wgpu::Extent3d {
                width: size[0].max(1),
                height: size[1].max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            texture,
            view,
            size,
            format,
        }
    }
}

/// GPU post-processing pipeline for Snowy Hill bloom/glow, tonemapping, and color grading.
pub struct LandscapePost {
    target_format: TextureFormat,
    bloom_format: TextureFormat,
    sampler: wgpu::Sampler,
    single_bgl: wgpu::BindGroupLayout,
    dual_bgl: wgpu::BindGroupLayout,
    dof_bgl: wgpu::BindGroupLayout,
    prefilter_pipeline: wgpu::RenderPipeline,
    downsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    dof_pipeline: wgpu::RenderPipeline,
    prefilter_uniforms: wgpu::Buffer,
    down_uniforms: [wgpu::Buffer; MIP_LEVELS - 1],
    up_uniforms: [wgpu::Buffer; MIP_LEVELS - 1],
    composite_uniforms: wgpu::Buffer,
    dof_uniforms: wgpu::Buffer,
    black_tex: wgpu::Texture,
    black_view: wgpu::TextureView,
    black_initialized: bool,
    _dummy_depth_tex: wgpu::Texture,
    dummy_depth_view: wgpu::TextureView,
    dummy_depth_initialized: bool,
    pyramid: Option<BloomPyramid>,
    dof_scratch: Option<MipTarget>,
    snapshot: Option<SnapshotTarget>,
}

impl LandscapePost {
    /// Creates a post-processing pipeline for destination targets of `target_format`,
    /// automatically selecting `Rgba16Float` bloom intermediates when supported or
    /// `Rgba8UnormSrgb` otherwise.
    pub fn new(device: &wgpu::Device, target_format: TextureFormat) -> Self {
        let bloom_format = default_bloom_format(device);
        Self::with_bloom_format(device, target_format, bloom_format)
    }

    /// Creates a post-processing pipeline choosing `Rgba16Float` bloom intermediates
    /// when `half_float` is true (e.g. `commands.filterable_rgba16float_target`),
    /// falling back to `Rgba8UnormSrgb` on downlevel GLES 3.0 devices.
    pub fn with_half_float_bloom(
        device: &wgpu::Device,
        target_format: TextureFormat,
        half_float: bool,
    ) -> Self {
        let bloom_format = if half_float {
            TextureFormat::Rgba16Float
        } else {
            TextureFormat::Rgba8UnormSrgb
        };
        Self::with_bloom_format(device, target_format, bloom_format)
    }

    fn with_bloom_format(
        device: &wgpu::Device,
        target_format: TextureFormat,
        bloom_format: TextureFormat,
    ) -> Self {
        let make_module = |label: &str, body: &str| {
            let source = format!("{COMMON_WGSL}\n{body}");
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let prefilter_shader = make_module("world post prefilter shader", PREFILTER_WGSL);
        let downsample_shader = make_module("world post downsample shader", DOWNSAMPLE_WGSL);
        let upsample_shader = make_module("world post upsample shader", UPSAMPLE_WGSL);
        let composite_shader = make_module("world post composite shader", COMPOSITE_WGSL);
        let dof_shader = make_module("world post dof shader", DOF_WGSL);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("world post sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let single_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("world post single-tex bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let dual_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("world post dual-tex bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let single_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world post single layout"),
            bind_group_layouts: &[Some(&single_bgl)],
            immediate_size: 0,
        });
        let dual_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world post dual layout"),
            bind_group_layouts: &[Some(&dual_bgl)],
            immediate_size: 0,
        });
        let dof_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("world post dof bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(DOF_UNIFORM_SIZE),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let dof_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world post dof layout"),
            bind_group_layouts: &[Some(&dof_bgl)],
            immediate_size: 0,
        });

        let make_pipeline = |label: &str,
                             shader: &wgpu::ShaderModule,
                             layout: &wgpu::PipelineLayout,
                             entry: &str,
                             format: TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let prefilter_pipeline = make_pipeline(
            "world post prefilter",
            &prefilter_shader,
            &single_layout,
            "fs_prefilter",
            bloom_format,
        );
        let downsample_pipeline = make_pipeline(
            "world post downsample",
            &downsample_shader,
            &single_layout,
            "fs_downsample",
            bloom_format,
        );
        let upsample_pipeline = make_pipeline(
            "world post upsample",
            &upsample_shader,
            &dual_layout,
            "fs_upsample",
            bloom_format,
        );
        let composite_pipeline = make_pipeline(
            "world post composite",
            &composite_shader,
            &dual_layout,
            "fs_composite",
            target_format,
        );
        let dof_pipeline = make_pipeline(
            "world post dof",
            &dof_shader,
            &dof_layout,
            "fs_dof",
            target_format,
        );

        let make_uniform = |label: &str, size: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };

        let prefilter_uniforms = make_uniform("world post prefilter uniforms", PREFILTER_UNIFORM_SIZE);
        let down_uniforms = [
            make_uniform("world post down 1 uniforms", BLUR_UNIFORM_SIZE),
            make_uniform("world post down 2 uniforms", BLUR_UNIFORM_SIZE),
            make_uniform("world post down 3 uniforms", BLUR_UNIFORM_SIZE),
        ];
        let up_uniforms = [
            make_uniform("world post up 0 uniforms", BLUR_UNIFORM_SIZE),
            make_uniform("world post up 1 uniforms", BLUR_UNIFORM_SIZE),
            make_uniform("world post up 2 uniforms", BLUR_UNIFORM_SIZE),
        ];
        let composite_uniforms = make_uniform("world post composite uniforms", COMPOSITE_UNIFORM_SIZE);
        let dof_uniforms = make_uniform("world post dof uniforms", DOF_UNIFORM_SIZE);

        let black_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world post black fallback"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let black_view = black_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let dummy_depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world post dummy depth"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TextureFormat::Depth24Plus,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let dummy_depth_view = dummy_depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            target_format,
            bloom_format,
            sampler,
            single_bgl,
            dual_bgl,
            dof_bgl,
            prefilter_pipeline,
            downsample_pipeline,
            upsample_pipeline,
            composite_pipeline,
            dof_pipeline,
            prefilter_uniforms,
            down_uniforms,
            up_uniforms,
            composite_uniforms,
            dof_uniforms,
            black_tex,
            black_view,
            black_initialized: false,
            _dummy_depth_tex: dummy_depth_tex,
            dummy_depth_view,
            dummy_depth_initialized: false,
            pyramid: None,
            dof_scratch: None,
            snapshot: None,
        }
    }

    /// The destination texture format this pipeline targets.
    pub fn target_format(&self) -> TextureFormat {
        self.target_format
    }

    /// The intermediate texture format used by the bloom mip pyramid.
    pub fn bloom_format(&self) -> TextureFormat {
        self.bloom_format
    }

    /// Releases cached resolution-dependent bloom, DoF, and snapshot textures.
    pub fn release_intermediates(&mut self) {
        self.pyramid = None;
        self.dof_scratch = None;
        self.snapshot = None;
    }

    /// Runs bloom/glow, tonemapping, and color grading from `src` into `dst`.
    ///
    /// - `src` must have `TEXTURE_BINDING` (and `COPY_SRC` if `src == dst`).
    /// - `dst` must have `RENDER_ATTACHMENT` and match `self.target_format()`.
    /// - If `src == dst`, automatically snapshots `src` into a cached scratch
    ///   texture before running the post-processing passes.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        params: &LandscapePostParams,
    ) {
        self.draw_with_depth(device, queue, src, None, dst, params);
    }

    /// Runs bloom/glow, tonemapping, color grading, and optional thin-lens depth
    /// of field (using `depth` when provided) from `src` into `dst`.
    pub fn draw_with_depth(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        src: &wgpu::Texture,
        depth: Option<&wgpu::TextureView>,
        dst: &wgpu::Texture,
        params: &LandscapePostParams,
    ) {
        if src == dst {
            self.apply_in_place_with_depth(device, queue, dst, depth, params);
            return;
        }
        self.snapshot = None;
        debug_assert_eq!(
            dst.format(),
            self.target_format,
            "world post dst format differs from the pipeline's"
        );
        let (src_w, src_h) = (src.width(), src.height());
        let (dst_w, dst_h) = (dst.width(), dst.height());
        if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
            return;
        }
        let src_view = src.create_view(&wgpu::TextureViewDescriptor::default());
        let dst_view = dst.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("world post"),
        });
        self.encode_passes(
            device,
            queue,
            &mut encoder,
            &src_view,
            src.format(),
            [src_w, src_h],
            depth,
            &dst_view,
            [dst_w, dst_h],
            params,
        );
        queue.submit([encoder.finish()]);
    }

    /// Replay the lens pass while the raw scene and all grading inputs are unchanged.
    /// Only a previous graded draw with depth of field leaves this image resident.
    pub fn redraw_dof(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        depth: Option<&wgpu::TextureView>,
        dst: &wgpu::Texture,
        dof: DofParams,
    ) -> bool {
        let dof = dof.sanitized();
        let size = [dst.width(), dst.height()];
        let Some(graded) = &self.dof_scratch else { return false };
        if !dof.is_active() || dst.format() != self.target_format || [graded.width, graded.height] != size {
            return false;
        }
        let src = graded.view.clone();
        let dst = dst.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("world post lens"),
        });
        self.encode_dof_pass(device, queue, &mut encoder, &src, self.target_format, size, depth, &dst, dof);
        queue.submit([encoder.finish()]);
        true
    }

    /// Snapshots `target` (requires `COPY_SRC | RENDER_ATTACHMENT`) and writes
    /// the post-processed frame back into `target` in one GPU submission.
    pub fn apply_in_place(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        params: &LandscapePostParams,
    ) {
        self.apply_in_place_with_depth(device, queue, target, None, params);
    }

    fn apply_in_place_with_depth(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        depth: Option<&wgpu::TextureView>,
        params: &LandscapePostParams,
    ) {
        debug_assert_eq!(
            target.format(),
            self.target_format,
            "world post target format differs from the pipeline's"
        );
        let size = [target.width(), target.height()];
        if size[0] == 0 || size[1] == 0 {
            return;
        }
        if self
            .snapshot
            .as_ref()
            .is_none_or(|s| s.size != size || s.format != target.format())
        {
            self.snapshot = Some(SnapshotTarget::new(device, target.format(), size));
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("world post in-place"),
        });
        {
            let snap = self.snapshot.as_ref().expect("snapshot created");
            encoder.copy_texture_to_texture(
                target.as_image_copy(),
                snap.texture.as_image_copy(),
                target.size(),
            );
        }
        // Take the snapshot out briefly so `self.encode_passes` can borrow `&mut self` cleanly.
        let snap = self.snapshot.take().expect("snapshot created");
        let dst_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        self.encode_passes(
            device,
            queue,
            &mut encoder,
            &snap.view,
            snap.format,
            size,
            depth,
            &dst_view,
            size,
            params,
        );
        self.snapshot = Some(snap);
        queue.submit([encoder.finish()]);
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_passes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        src_view: &wgpu::TextureView,
        src_format: TextureFormat,
        src_size: [u32; 2],
        depth_view: Option<&wgpu::TextureView>,
        dst_view: &wgpu::TextureView,
        dst_size: [u32; 2],
        params: &LandscapePostParams,
    ) {
        if !self.black_initialized {
            queue.write_texture(
                self.black_tex.as_image_copy(),
                &[0u8, 0, 0, 255],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            self.black_initialized = true;
        }

        let params = params.sanitized();
        let glow_active = params.glow.is_active();
        let pyramid_active = params.glow.pyramid_active();
        let dof_active = params.dof.is_active();
        let grading_active = glow_active || params.grading != GradingParams::default();
        let decode_srgb = if needs_software_srgb_decode(src_format) { 1.0 } else { 0.0 };
        let encode_srgb = if needs_software_srgb_encode(self.target_format) { 1.0 } else { 0.0 };
        let exposure_scale = params.grading.exposure_ev.exp2();
        let knee = params.glow.hdr_threshold * 0.5 * params.glow.hdr_scale;

        if dof_active && !grading_active {
            self.pyramid = None;
            self.dof_scratch = None;
            self.encode_dof_pass(
                device,
                queue,
                encoder,
                src_view,
                src_format,
                src_size,
                depth_view,
                dst_view,
                params.dof,
            );
            return;
        }

        if pyramid_active {
            if self
                .pyramid
                .as_ref()
                .is_none_or(|p| p.source_size != src_size)
            {
                self.pyramid = Some(BloomPyramid::new(
                    device,
                    self.bloom_format,
                    src_size[0],
                    src_size[1],
                ));
            }
            let pyramid = self.pyramid.as_ref().expect("bloom pyramid created");
            let pre_u = PrefilterUniforms {
                texel_exposure: [
                    1.0 / src_size[0] as f32,
                    1.0 / src_size[1] as f32,
                    decode_srgb,
                    exposure_scale,
                ],
                threshold: [
                    params.glow.hdr_threshold,
                    knee,
                    params.glow.bloom,
                    params.glow.hdr_luminance_cap,
                ],
                flags: [
                    if params.glow.prefilter_per_sample { 2.0 } else { 1.0 },
                    0.0,
                    0.0,
                    0.0,
                ],
            };
            queue.write_buffer(&self.prefilter_uniforms, 0, bytemuck::bytes_of(&pre_u));

            // Pass 1: src -> down[0]
            let pre_bg = self.single_bind_group(device, &self.prefilter_uniforms, src_view);
            Self::fullscreen_pass(
                encoder,
                "world post prefilter",
                &self.prefilter_pipeline,
                &pre_bg,
                &pyramid.down[0].view,
            );

            // Passes 2..4: down[i] -> down[i + 1]
            for i in 0..(MIP_LEVELS - 1) {
                let in_mip = &pyramid.down[i];
                let out_mip = &pyramid.down[i + 1];
                let blur_u = BlurUniforms {
                    texel: [1.0 / in_mip.width as f32, 1.0 / in_mip.height as f32, 1.0, 0.0],
                    weights: [0.0; 4],
                };
                queue.write_buffer(&self.down_uniforms[i], 0, bytemuck::bytes_of(&blur_u));
                let bg = self.single_bind_group(device, &self.down_uniforms[i], &in_mip.view);
                Self::fullscreen_pass(
                    encoder,
                    "world post downsample",
                    &self.downsample_pipeline,
                    &bg,
                    &out_mip.view,
                );
            }

            // Passes 5..7: upsample from deepest mip back up to half-res `up[0]`.
            let levels = params.glow.levels;
            for step in (0..(MIP_LEVELS - 1)).rev() {
                let base_mip = &pyramid.down[step];
                let (small_view, small_w, small_h, small_weight) = if step == MIP_LEVELS - 2 {
                    let deepest = &pyramid.down[MIP_LEVELS - 1];
                    (&deepest.view, deepest.width, deepest.height, levels[MIP_LEVELS - 1])
                } else {
                    let prev_up = &pyramid.up[step + 1];
                    (&prev_up.view, prev_up.width, prev_up.height, 1.0)
                };
                let up_u = BlurUniforms {
                    texel: [1.0 / small_w as f32, 1.0 / small_h as f32, 1.0, 0.0],
                    weights: [levels[step], small_weight, 0.0, 0.0],
                };
                queue.write_buffer(&self.up_uniforms[step], 0, bytemuck::bytes_of(&up_u));
                let bg = self.dual_bind_group(
                    device,
                    &self.up_uniforms[step],
                    &base_mip.view,
                    small_view,
                );
                Self::fullscreen_pass(
                    encoder,
                    "world post upsample",
                    &self.upsample_pipeline,
                    &bg,
                    &pyramid.up[step].view,
                );
            }
        } else {
            self.pyramid = None;
        }

        let bloom_view = if pyramid_active {
            &self.pyramid.as_ref().expect("bloom pyramid").up[0].view
        } else {
            &self.black_view
        };

        let comp_u = CompositeUniforms {
            exposure_tone: [
                exposure_scale,
                params.grading.tonemap.as_f32(),
                params.grading.tonemap_white,
                decode_srgb,
            ],
            glow: [
                params.glow.intensity * params.glow.strength,
                params.glow.blend_mode.as_f32(),
                params.glow.bloom,
                encode_srgb,
            ],
            grading: [
                params.grading.brightness,
                params.grading.contrast,
                params.grading.saturation,
                params.grading.vignette_strength,
            ],
            balance: [
                params.grading.temperature,
                params.grading.tint,
                if glow_active { 1.0 } else { 0.0 },
                0.0,
            ],
            shadow_tint: [
                params.grading.shadow_tint[0],
                params.grading.shadow_tint[1],
                params.grading.shadow_tint[2],
                0.0,
            ],
            highlight_tint: [
                params.grading.highlight_tint[0],
                params.grading.highlight_tint[1],
                params.grading.highlight_tint[2],
                0.0,
            ],
            viewport: [
                dst_size[0] as f32,
                dst_size[1] as f32,
                1.0 / src_size[0] as f32,
                1.0 / src_size[1] as f32,
            ],
            tight_params: [
                if glow_active { params.glow.tight_halo } else { 0.0 },
                params.glow.hdr_threshold,
                knee,
                params.glow.hdr_luminance_cap,
            ],
        };
        queue.write_buffer(&self.composite_uniforms, 0, bytemuck::bytes_of(&comp_u));

        let comp_bg = self.dual_bind_group(device, &self.composite_uniforms, src_view, bloom_view);
        if dof_active {
            if self
                .dof_scratch
                .as_ref()
                .is_none_or(|s| [s.width, s.height] != dst_size)
            {
                self.dof_scratch = Some(MipTarget::new(
                    device,
                    self.target_format,
                    dst_size[0],
                    dst_size[1],
                    "world post dof scratch",
                ));
            }
            let scratch = self.dof_scratch.take().expect("dof scratch created");
            Self::fullscreen_pass(
                encoder,
                "world post composite",
                &self.composite_pipeline,
                &comp_bg,
                &scratch.view,
            );
            self.encode_dof_pass(
                device,
                queue,
                encoder,
                &scratch.view,
                self.target_format,
                dst_size,
                depth_view,
                dst_view,
                params.dof,
            );
            self.dof_scratch = Some(scratch);
        } else {
            self.dof_scratch = None;
            Self::fullscreen_pass(
                encoder,
                "world post composite",
                &self.composite_pipeline,
                &comp_bg,
                dst_view,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_dof_pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        src_view: &wgpu::TextureView,
        src_format: TextureFormat,
        src_size: [u32; 2],
        depth_view: Option<&wgpu::TextureView>,
        dst_view: &wgpu::TextureView,
        dof: DofParams,
    ) {
        if depth_view.is_none() && !self.dummy_depth_initialized {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("world post init dummy depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.dummy_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            self.dummy_depth_initialized = true;
        }
        let dof_u = DofUniforms {
            lens: [dof.focus_distance, dof.blur_radius, dof.near, dof.far],
            texel: [
                1.0 / src_size[0].max(1) as f32,
                1.0 / src_size[1].max(1) as f32,
                if depth_view.is_some() { 1.0 } else { 0.0 },
                if needs_software_srgb_decode(src_format) { 1.0 } else { 0.0 },
            ],
            flags: [
                if needs_software_srgb_encode(self.target_format) { 1.0 } else { 0.0 },
                0.0,
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.dof_uniforms, 0, bytemuck::bytes_of(&dof_u));
        let depth = depth_view.unwrap_or(&self.dummy_depth_view);
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world post dof bg"),
            layout: &self.dof_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.dof_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(depth),
                },
            ],
        });
        Self::fullscreen_pass(
            encoder,
            "world post dof",
            &self.dof_pipeline,
            &bg,
            dst_view,
        );
    }

    fn single_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        tex: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world post single bg"),
            layout: &self.single_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(tex),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn dual_bind_group(
        &self,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        tex_a: &wgpu::TextureView,
        tex_b: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world post dual bg"),
            layout: &self.dual_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(tex_a),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(tex_b),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    fn fullscreen_pass(
        encoder: &mut wgpu::CommandEncoder,
        label: &str,
        pipeline: &wgpu::RenderPipeline,
        bind_group: &wgpu::BindGroup,
        target: &wgpu::TextureView,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u32 = 64;

    fn gles_limited_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        crate::test_gpu::gles_limited_device(Some("world post test"))
    }

    fn read_rgba(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> Vec<u8> {
        let extent = tex.size();
        let row_bytes = extent.width * 4;
        assert_eq!(row_bytes % 256, 0, "test texture width must be 64-pixel aligned");
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world post readback"),
            size: u64::from(row_bytes * extent.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(extent.height),
                },
            },
            extent,
        );
        let submission = queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .expect("GPU wait");
        rx.recv().expect("map callback").expect("map readback");
        let pixels = readback
            .slice(..)
            .get_mapped_range()
            .expect("mapped")
            .to_vec();
        readback.unmap();
        pixels
    }

    fn make_rgba8_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: TextureFormat,
        pixels: &[u8],
    ) -> wgpu::Texture {
        let extent = wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world post test tex"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            tex.as_image_copy(),
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: Some(SIZE),
            },
            extent,
        );
        tex
    }

    fn srgb_encode_u8(linear: f32) -> u8 {
        let x = linear.clamp(0.0, 1.0);
        let s = if x <= 0.0031308 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round() as u8
    }

    /// Minimal IEEE 754 binary16 encoder for positive finite test values.
    fn f32_to_f16_bits(v: f32) -> u16 {
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xff) as i32 - 127;
        let frac = bits & 0x007f_ffff;
        if exp < -14 {
            return sign;
        }
        let h_exp = ((exp + 15).clamp(0, 30) as u16) << 10;
        let h_frac = (frac >> 13) as u16;
        sign | h_exp | h_frac
    }

    #[test]
    fn uniform_layouts_and_sanitization_are_valid() {
        assert_eq!(PREFILTER_UNIFORM_SIZE, 48);
        assert_eq!(BLUR_UNIFORM_SIZE, 32);
        assert_eq!(COMPOSITE_UNIFORM_SIZE, 128);
        assert_eq!(DOF_UNIFORM_SIZE, 48);

        let dirty = LandscapePostParams {
            glow: GlowParams {
                enabled: true,
                intensity: f32::NAN,
                strength: -4.0,
                bloom: 9.0,
                hdr_threshold: f32::INFINITY,
                hdr_scale: -1.0,
                hdr_luminance_cap: 0.0,
                blend_mode: GlowBlendMode::Screen,
                levels: [f32::NAN, -1.0, 99.0, 0.5],
                prefilter_per_sample: true,
                tight_halo: f32::NAN,
            },
            grading: GradingParams {
                exposure_ev: f32::NEG_INFINITY,
                tonemap: TonemapMode::Aces,
                tonemap_white: -5.0,
                brightness: f32::NAN,
                contrast: 20.0,
                saturation: -3.0,
                temperature: 5.0,
                tint: -5.0,
                shadow_tint: [f32::NAN, -1.0, 9.0],
                highlight_tint: [1.0, 1.0, 1.0],
                vignette_strength: 2.0,
            },
            dof: DofParams::default(),
        }
        .sanitized();

        assert!(!dirty.glow.is_active());
        assert!(!dirty.glow.pyramid_active());
        assert_eq!(dirty.glow.intensity, 0.0);
        assert_eq!(dirty.glow.strength, 0.0);
        assert_eq!(dirty.glow.bloom, 1.0);
        assert_eq!(dirty.glow.hdr_threshold, 1.0);
        assert_eq!(dirty.glow.hdr_scale, 0.0);
        assert_eq!(dirty.glow.hdr_luminance_cap, 0.25);
        assert_eq!(dirty.glow.levels, [0.0, 0.0, 4.0, 0.5]);
        assert!(dirty.glow.prefilter_per_sample);
        assert_eq!(dirty.glow.tight_halo, 0.0);

        // Tight-halo-only glow stays active while skipping the mip pyramid.
        let tight_only = GlowParams {
            enabled: true,
            intensity: 0.2,
            strength: 1.0,
            levels: [0.0; 4],
            tight_halo: 99.0,
            ..GlowParams::default()
        }
        .sanitized();
        assert!(tight_only.is_active());
        assert!(!tight_only.pyramid_active());
        assert_eq!(tight_only.tight_halo, 16.0);

        assert_eq!(dirty.grading.exposure_ev, 0.0);
        assert_eq!(dirty.grading.tonemap_white, 0.1);
        assert_eq!(dirty.grading.brightness, 1.0);
        assert_eq!(dirty.grading.contrast, 4.0);
        assert_eq!(dirty.grading.saturation, 0.0);
        assert_eq!(dirty.grading.temperature, 1.0);
        assert_eq!(dirty.grading.tint, -1.0);
        assert_eq!(dirty.grading.shadow_tint, [1.0, 0.0, 2.0]);
        assert_eq!(dirty.grading.vignette_strength, 1.0);
    }

    #[test]
    fn presets_match_reference_hill_and_bistro_parameters() {
        let id = LandscapePostParams::identity();
        assert!(!id.glow.is_active());
        assert_eq!(id.grading.exposure_ev, 0.0);
        assert_eq!(id.grading.tonemap, TonemapMode::Linear);
        assert_eq!(id.grading.brightness, 1.0);
        assert_eq!(id.grading.contrast, 1.0);
        assert_eq!(id.grading.saturation, 1.0);

        let hdr = LandscapePostParams::snowy_hill_hdr();
        assert!(hdr.glow.is_active());
        assert!(hdr.glow.pyramid_active());
        assert!(!hdr.glow.prefilter_per_sample);
        assert_eq!(hdr.glow.tight_halo, 0.0);
        assert_eq!(hdr.grading.exposure_ev, -1.8);
        assert!((hdr.grading.exposure_ev.exp2() - 0.287_174_6).abs() < 1e-6);
        assert_eq!(hdr.grading.tonemap, TonemapMode::Linear);
        assert_eq!(hdr.grading.tonemap_white, 1.0);
        assert_eq!(hdr.glow.hdr_threshold, 1.0);

        let ldr = LandscapePostParams::snowy_hill_ldr();
        assert!(ldr.glow.is_active());
        assert!(ldr.glow.pyramid_active());
        assert!(!ldr.glow.prefilter_per_sample);
        assert_eq!(ldr.glow.tight_halo, 0.0);
        assert_eq!(ldr.grading.exposure_ev, 0.0);
        assert_eq!(ldr.grading.tonemap, TonemapMode::Linear);
        assert!((ldr.glow.levels.iter().sum::<f32>() - 1.0).abs() < 1e-5);

        let bistro_ldr = LandscapePostParams::bistro_ldr();
        assert!(bistro_ldr.glow.is_active());
        assert!(bistro_ldr.glow.pyramid_active());
        assert_eq!(bistro_ldr.grading, GradingParams::default());
        assert_eq!(bistro_ldr.glow.intensity, 0.12);
        assert_eq!(bistro_ldr.glow.strength, 3.0);
        assert_eq!(bistro_ldr.glow.hdr_threshold, 0.92);
        assert_eq!(bistro_ldr.glow.hdr_scale, 0.12);
        assert_eq!(bistro_ldr.glow.blend_mode, GlowBlendMode::SoftLight);
        assert!(bistro_ldr.glow.prefilter_per_sample);
        assert_eq!(bistro_ldr.glow.tight_halo, 10.0);
        assert!((bistro_ldr.glow.levels.iter().sum::<f32>() - 1.0).abs() < 1e-5);

        let bistro = LandscapePostParams::bistro_hdr();
        assert!(bistro.glow.is_active());
        assert!(!bistro.glow.prefilter_per_sample);
        assert_eq!(bistro.glow.tight_halo, 0.0);
        assert_eq!(bistro.grading.tonemap, TonemapMode::Filmic);
        assert_eq!(bistro.glow.intensity, 0.12);
        assert_eq!(bistro.glow.hdr_threshold, 1.0);
    }

    #[test]
    fn mip_chain_dimensions_halve_safely_down_to_one() {
        assert_eq!(
            mip_dimensions(1280, 720),
            [[640, 360], [320, 180], [160, 90], [80, 45]]
        );
        assert_eq!(
            mip_dimensions(1366, 769),
            [[683, 384], [341, 192], [170, 96], [85, 48]]
        );
        assert_eq!(mip_dimensions(3, 2), [[1, 1], [1, 1], [1, 1], [1, 1]]);
        assert_eq!(mip_dimensions(1, 1), [[1, 1], [1, 1], [1, 1], [1, 1]]);
    }

    #[test]
    fn headless_gpu_identity_preserves_scenery_across_formats() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let scenery = [52u8, 86, 134, 255];
        let input_pixels: Vec<u8> = scenery
            .into_iter()
            .cycle()
            .take((SIZE * SIZE * 4) as usize)
            .collect();

        for format in [
            TextureFormat::Rgba8Unorm,
            TextureFormat::Rgba8UnormSrgb,
            TextureFormat::Bgra8Unorm,
            TextureFormat::Bgra8UnormSrgb,
        ] {
            let src = make_rgba8_texture(&device, &queue, format, &input_pixels);
            let dst = make_rgba8_texture(&device, &queue, format, &vec![0u8; input_pixels.len()]);
            let mut post = LandscapePost::new(&device, format);
            post.draw(&device, &queue, &src, &dst, &LandscapePostParams::identity());

            let out = read_rgba(&device, &queue, &dst);
            for (actual, expected) in out.chunks_exact(4).zip(input_pixels.chunks_exact(4)) {
                assert!(
                    actual
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "identity draw drifted on {format:?}: {actual:?} vs {expected:?}"
                );
            }

            // Verify in-place snapshot path produces the same result.
            post.apply_in_place(&device, &queue, &src, &LandscapePostParams::identity());
            let in_place = read_rgba(&device, &queue, &src);
            for (actual, expected) in in_place.chunks_exact(4).zip(input_pixels.chunks_exact(4)) {
                assert!(
                    actual
                        .iter()
                        .zip(expected)
                        .all(|(a, b)| a.abs_diff(*b) <= 1),
                    "identity in-place drifted on {format:?}: {actual:?} vs {expected:?}"
                );
            }
        }
    }

    #[test]
    fn headless_gpu_bloom_creates_warm_halo_around_bright_spot() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let sky = [22u8, 23, 25, 255];
        let spot = [255u8, 210, 140, 255];
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let in_spot = (28..36).contains(&x) && (28..36).contains(&y);
                let c = if in_spot { spot } else { sky };
                let at = ((y * SIZE + x) * 4) as usize;
                pixels[at..at + 4].copy_from_slice(&c);
            }
        }

        for format in [TextureFormat::Rgba8Unorm, TextureFormat::Rgba8UnormSrgb] {
            for blend_mode in [
                GlowBlendMode::Additive,
                GlowBlendMode::Screen,
                GlowBlendMode::SoftLight,
            ] {
                let src = make_rgba8_texture(&device, &queue, format, &pixels);
                let dst = make_rgba8_texture(&device, &queue, format, &vec![0u8; pixels.len()]);
                let mut post = LandscapePost::new(&device, format);
                let mut params = LandscapePostParams::snowy_hill_ldr();
                params.glow.blend_mode = blend_mode;
                params.glow.intensity = 0.65;
                params.grading = GradingParams::default();

                post.draw(&device, &queue, &src, &dst, &params);
                let out = read_rgba(&device, &queue, &dst);

                let px_at = |x: u32, y: u32| -> &[u8] {
                    let at = ((y * SIZE + x) * 4) as usize;
                    &out[at..at + 4]
                };
                // Immediately outside the bright square (x=26, y=32): should receive warm halo.
                let halo = px_at(26, 32);
                // Far corner (x=2, y=2): should stay close to the dark sky.
                let corner = px_at(2, 2);
                assert!(
                    halo[0] > corner[0] + 6,
                    "{format:?} {blend_mode:?}: expected bloom halo near spot, got halo={halo:?} corner={corner:?}"
                );
                assert!(
                    halo[0] >= halo[1] && halo[1] >= halo[2],
                    "{format:?} {blend_mode:?}: expected warm amber halo hue, got {halo:?}"
                );
                assert_eq!(halo[3], 255);
            }
        }
    }

    #[test]
    fn headless_gpu_hdr_exposure_tonemapping_and_grading_match_reference() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let extent = wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        };
        let hdr_src = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world post hdr src"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Uniform linear HDR radiance (2.0, 1.0, 0.5, 1.0).
        let pixel_f16 = [
            f32_to_f16_bits(2.0),
            f32_to_f16_bits(1.0),
            f32_to_f16_bits(0.5),
            f32_to_f16_bits(1.0),
        ];
        let mut hdr_bytes = Vec::with_capacity((SIZE * SIZE * 8) as usize);
        for _ in 0..(SIZE * SIZE) {
            hdr_bytes.extend_from_slice(bytemuck::cast_slice(&pixel_f16));
        }
        queue.write_texture(
            hdr_src.as_image_copy(),
            &hdr_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 8),
                rows_per_image: Some(SIZE),
            },
            extent,
        );

        let format = TextureFormat::Rgba8Unorm;
        let dst = make_rgba8_texture(&device, &queue, format, &vec![0u8; (SIZE * SIZE * 4) as usize]);
        let mut post = LandscapePost::new(&device, format);

        // 1. Snowy Hill HDR linear tonemap at -1.8 EV (glow off for exact formula check).
        let mut hill_hdr = LandscapePostParams::snowy_hill_hdr();
        hill_hdr.glow.enabled = false;
        post.draw(&device, &queue, &hdr_src, &dst, &hill_hdr);
        let linear_out = read_rgba(&device, &queue, &dst);
        let gain = (-1.8f32).exp2();
        let expected = [
            srgb_encode_u8(2.0 * gain),
            srgb_encode_u8(1.0 * gain),
            srgb_encode_u8(0.5 * gain),
            255,
        ];
        let center = &linear_out[((32 * SIZE + 32) * 4) as usize..((32 * SIZE + 32) * 4 + 4) as usize];
        assert!(
            center
                .iter()
                .zip(expected)
                .all(|(a, b)| a.abs_diff(b) <= 2),
            "Snowy Hill -1.8 EV linear tonemap mismatch: got {center:?}, expected {expected:?}"
        );

        // 2. Desaturation (`saturation = 0.0`) collapses channels to neutral grey.
        let mut mono = hill_hdr;
        mono.grading.saturation = 0.0;
        post.draw(&device, &queue, &hdr_src, &dst, &mono);
        let mono_out = read_rgba(&device, &queue, &dst);
        let mono_px = &mono_out[((32 * SIZE + 32) * 4) as usize..((32 * SIZE + 32) * 4 + 4) as usize];
        assert!(
            mono_px[0].abs_diff(mono_px[1]) <= 1 && mono_px[1].abs_diff(mono_px[2]) <= 1,
            "saturation=0 should produce grey, got {mono_px:?}"
        );

        // 3. Filmic, ACES, and AgX all compress bright HDR highlights smoothly below white.
        for mode in [TonemapMode::Filmic, TonemapMode::Aces, TonemapMode::Agx] {
            let mut tm = LandscapePostParams::identity();
            tm.grading.tonemap = mode;
            tm.grading.tonemap_white = 4.0;
            post.draw(&device, &queue, &hdr_src, &dst, &tm);
            let out = read_rgba(&device, &queue, &dst);
            let px = &out[((32 * SIZE + 32) * 4) as usize..((32 * SIZE + 32) * 4 + 4) as usize];
            assert!(
                px[0] > px[1] && px[1] > px[2] && px[2] > 0 && px[0] < 255,
                "{mode:?} should preserve warm channel ordering without hard-clipping: {px:?}"
            );
        }
    }

    #[test]
    fn headless_gpu_progressive_draws_from_raw_target_do_not_compound_grading() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = TextureFormat::Rgba8Unorm;
        let base = [90u8, 70, 52, 255];
        let pixels: Vec<u8> = base
            .into_iter()
            .cycle()
            .take((SIZE * SIZE * 4) as usize)
            .collect();
        let raw_target = make_rgba8_texture(&device, &queue, format, &pixels);
        let post_output = make_rgba8_texture(&device, &queue, format, &vec![0u8; pixels.len()]);
        let mut post = LandscapePost::new(&device, format);
        let params = LandscapePostParams::snowy_hill_ldr();

        post.draw(&device, &queue, &raw_target, &post_output, &params);
        let first_pass = read_rgba(&device, &queue, &post_output);
        assert_eq!(
            read_rgba(&device, &queue, &raw_target),
            pixels,
            "raw scenery target must stay untouched across post passes"
        );

        // Re-running post over the untouched raw target (as progressive batches finish)
        // must produce the exact same graded pixels without compounding.
        post.draw(&device, &queue, &raw_target, &post_output, &params);
        let second_pass = read_rgba(&device, &queue, &post_output);
        assert_eq!(first_pass, second_pass, "progressive post draws compounded grading");
    }

    #[test]
    fn headless_gpu_bistro_ldr_preserves_small_emitters_and_leaves_midtones_untouched() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let sky = [18u8, 20, 24, 255];
        let fairy_bulb = [255u8, 16, 8, 255];
        let sconce_pin = [255u8, 220, 140, 255];
        let wall = [170u8, 140, 110, 255];

        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let c = if (20..22).contains(&x) && (20..22).contains(&y) {
                    fairy_bulb
                } else if x == 48 && y == 20 {
                    sconce_pin
                } else if (8..24).contains(&x) && (42..58).contains(&y) {
                    wall
                } else {
                    sky
                };
                let at = ((y * SIZE + x) * 4) as usize;
                pixels[at..at + 4].copy_from_slice(&c);
            }
        }

        for format in [TextureFormat::Rgba8Unorm, TextureFormat::Rgba8UnormSrgb] {
            let src = make_rgba8_texture(&device, &queue, format, &pixels);
            let dst = make_rgba8_texture(&device, &queue, format, &vec![0u8; pixels.len()]);
            let mut post = LandscapePost::new(&device, format);

            let bistro = LandscapePostParams::bistro_ldr();
            post.draw(&device, &queue, &src, &dst, &bistro);
            let out = read_rgba(&device, &queue, &dst);

            fn px(buf: &[u8], x: u32, y: u32) -> &[u8] {
                let at = ((y * SIZE + x) * 4) as usize;
                &buf[at..at + 4]
            }

            // 1 px next to the 2x2 red fairy light receives a strong red tight halo.
            let fairy_1px = px(&out, 19, 20);
            assert!(
                fairy_1px[0] > sky[0] + 20 && fairy_1px[0] > fairy_1px[1] + 15,
                "{format:?}: expected strong red halo next to 2x2 fairy light, got {fairy_1px:?}"
            );
            assert_eq!(fairy_1px[3], 255);

            // 1 px next to the 1x1 warm pinpoint sconce receives a warm halo.
            let pin_1px = px(&out, 47, 20);
            assert!(
                pin_1px[0] > sky[0] + 15 && pin_1px[0] >= pin_1px[1] && pin_1px[1] >= pin_1px[2],
                "{format:?}: expected warm halo next to 1x1 sconce pinpoint, got {pin_1px:?}"
            );

            // Midtone Bistro wall and far night sky remain untouched (no global haze).
            let wall_px = px(&out, 16, 50);
            assert!(
                wall_px.iter().zip(wall).all(|(a, b)| a.abs_diff(b) <= 1),
                "{format:?}: Bistro midtone wall drifted: got {wall_px:?} vs {wall:?}"
            );
            let far_sky = px(&out, 2, 2);
            assert!(
                far_sky.iter().zip(sky).all(|(a, b)| a.abs_diff(b) <= 1),
                "{format:?}: far dark sky drifted: got {far_sky:?} vs {sky:?}"
            );

            // Regression: per-sample prefiltering preserves small-emitter pyramid bloom
            // that pre-Karis averaging at +-1 texel erases.
            let mut pyramid_per_sample = bistro;
            pyramid_per_sample.glow.tight_halo = 0.0;
            pyramid_per_sample.glow.strength = 4.0;
            post.draw(&device, &queue, &src, &dst, &pyramid_per_sample);
            let out_per_sample = read_rgba(&device, &queue, &dst);

            let mut pyramid_karis = pyramid_per_sample;
            pyramid_karis.glow.prefilter_per_sample = false;
            post.draw(&device, &queue, &src, &dst, &pyramid_karis);
            let out_karis = read_rgba(&device, &queue, &dst);

            let ps_halo = px(&out_per_sample, 19, 20);
            let karis_halo = px(&out_karis, 19, 20);
            assert!(
                karis_halo[0] <= sky[0] + 1 && ps_halo[0] >= karis_halo[0] + 3,
                "{format:?}: expected per-sample prefilter to preserve 2x2 fairy-light pyramid bloom \
                 while Karis pre-averaging drops it, got per_sample={ps_halo:?} vs karis={karis_halo:?}"
            );
        }
    }

    #[test]
    fn dof_params_coc_matches_thin_lens_and_disables_cleanly() {
        let dof = DofParams {
            enabled: true,
            focus_distance: 10.0,
            blur_radius: 12.0,
            near: 0.05,
            far: 500.0,
        };
        assert!(dof.is_active());
        assert_eq!(dof.coc_pixels(10.0), 0.0, "in-focus plane stays sharp");
        assert!((dof.coc_pixels(20.0) - 6.0).abs() < 1e-4, "2x focus gives half blur");
        assert!((dof.coc_pixels(10_000.0) - 12.0).abs() < 0.05, "far field approaches blur_radius");
        assert!(dof.coc_pixels(5.0) > 10.0, "near-field foreground defocuses");

        let off = DofParams { enabled: false, ..dof };
        assert!(!off.is_active());
        assert_eq!(off.coc_pixels(20.0), 0.0);

        let zero_blur = DofParams { blur_radius: 0.0, ..dof };
        assert!(!zero_blur.is_active());
        assert_eq!(zero_blur.coc_pixels(20.0), 0.0);
    }

    #[test]
    fn from_json_parses_presets_tables_none_and_rejects_invalid() {
        assert_eq!(LandscapePostParams::from_json(&serde_json::json!(null)).unwrap(), None);
        assert_eq!(LandscapePostParams::from_json(&serde_json::json!(false)).unwrap(), None);
        assert_eq!(LandscapePostParams::from_json(&serde_json::json!("none")).unwrap(), None);
        assert_eq!(
            LandscapePostParams::from_json(&serde_json::json!("bistro_ldr")).unwrap(),
            Some(LandscapePostParams::bistro_ldr()),
        );
        assert_eq!(
            LandscapePostParams::from_json(&serde_json::json!("snowy_hill_ldr")).unwrap(),
            Some(LandscapePostParams::snowy_hill_ldr()),
        );

        let custom = LandscapePostParams::from_json(&serde_json::json!({
            "preset": "filmic",
            "glow": {
                "enabled": true,
                "intensity": 0.3,
                "blend_mode": "screen",
                "levels": [0.5, 0.25, 0.15, 0.1]
            },
            "grading": {
                "exposure_ev": -0.5,
                "contrast": 1.1,
                "saturation": 1.05,
                "shadow_tint": [0.95, 0.98, 1.05],
                "vignette_strength": 0.12
            }
        }))
        .unwrap()
        .expect("custom post");
        assert_eq!(custom.grading.tonemap, TonemapMode::Filmic);
        assert!(custom.glow.enabled);
        assert_eq!(custom.glow.intensity, 0.3);
        assert_eq!(custom.glow.blend_mode, GlowBlendMode::Screen);
        assert_eq!(custom.glow.levels, [0.5, 0.25, 0.15, 0.1]);
        assert_eq!(custom.grading.exposure_ev, -0.5);
        assert_eq!(custom.grading.contrast, 1.1);
        assert_eq!(custom.grading.shadow_tint, [0.95, 0.98, 1.05]);
        assert_eq!(custom.grading.vignette_strength, 0.12);

        // Reject unknown presets, unknown keys, wrong types, and out-of-range values.
        assert!(LandscapePostParams::from_json(&serde_json::json!("unknown_look")).is_err());
        assert!(LandscapePostParams::from_json(&serde_json::json!({"extra": 1})).is_err());
        assert!(LandscapePostParams::from_json(&serde_json::json!({"glow": {"intensity": 99.0}})).is_err());
        assert!(LandscapePostParams::from_json(&serde_json::json!({"grading": {"tonemap": "sepia"}})).is_err());
        assert!(LandscapePostParams::from_json(&serde_json::json!({"preset": "none", "glow": {"enabled": true}})).is_err());
    }

    #[test]
    fn headless_gpu_retained_grade_matches_full_bistro_draw_at_each_focus() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = TextureFormat::Rgba8Unorm;
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let x = i as u32 % SIZE;
            let y = i as u32 / SIZE;
            pixel.copy_from_slice(if (x + 3 * y) % 13 == 0 { &[255, 250, 220, 255] } else { &[28, 59, 93, 255] });
        }
        let texture = || make_rgba8_texture(&device, &queue, format, &pixels);
        let (src, actual, expected) = (texture(), texture(), texture());
        let mut post = LandscapePost::new(&device, format);
        let mut reference = LandscapePost::new(&device, format);
        let mut params = LandscapePostParams::bistro_ldr();
        let still = params.dof;
        post.draw(&device, &queue, &src, &actual, &params);
        let sharp = read_rgba(&device, &queue, &actual);
        for (index, radius) in [3., 8., 1.5, 12.].into_iter().enumerate() {
            params.dof = DofParams {
                enabled: true, focus_distance: 4., blur_radius: radius, near: 0.05, far: 200.,
            };
            let hit = post.redraw_dof(&device, &queue, None, &actual, params.dof);
            assert_eq!(hit, index != 0);
            if !hit {
                post.draw(&device, &queue, &src, &actual, &params);
            }
            reference.draw(&device, &queue, &src, &expected, &params);
            let result = read_rgba(&device, &queue, &actual);
            assert_eq!(result, read_rgba(&device, &queue, &expected));
            assert_ne!(result, sharp);
        }
        assert!(!post.redraw_dof(&device, &queue, None, &actual, still));
        post.release_intermediates();
        assert!(!post.redraw_dof(&device, &queue, None, &actual, params.dof));
    }

    #[test]
    fn headless_gpu_releases_unused_bloom_dof_and_snapshot_intermediates() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = TextureFormat::Rgba8Unorm;
        let pixels = vec![120u8; (SIZE * SIZE * 4) as usize];
        let src = make_rgba8_texture(&device, &queue, format, &pixels);
        let dst = make_rgba8_texture(&device, &queue, format, &vec![0u8; pixels.len()]);
        let mut post = LandscapePost::new(&device, format);

        let active_dof = DofParams {
            enabled: true,
            focus_distance: 4.0,
            blur_radius: 6.0,
            near: 0.05,
            far: 200.0,
        };
        let mut bloom_and_dof = LandscapePostParams::bistro_ldr();
        bloom_and_dof.dof = active_dof;
        post.draw(&device, &queue, &src, &dst, &bloom_and_dof);
        assert!(post.pyramid.is_some());
        assert!(post.dof_scratch.is_some());
        assert!(post.snapshot.is_none());

        // Turning DoF off releases dof_scratch while keeping the active bloom pyramid.
        post.draw(&device, &queue, &src, &dst, &LandscapePostParams::bistro_ldr());
        assert!(post.pyramid.is_some());
        assert!(post.dof_scratch.is_none());

        // DoF-only pass releases the bloom pyramid and never retains dof_scratch.
        let dof_only = LandscapePostParams {
            dof: active_dof,
            ..LandscapePostParams::identity()
        };
        post.draw(&device, &queue, &src, &dst, &dof_only);
        assert!(post.pyramid.is_none());
        assert!(post.dof_scratch.is_none());

        // In-place snapshot is cleared once drawing returns to distinct src/dst targets.
        post.apply_in_place(&device, &queue, &src, &LandscapePostParams::identity());
        assert!(post.snapshot.is_some());
        post.draw(&device, &queue, &src, &dst, &LandscapePostParams::identity());
        assert!(post.snapshot.is_none());

        post.release_intermediates();
        assert!(post.pyramid.is_none() && post.dof_scratch.is_none() && post.snapshot.is_none());
    }

    #[test]
    fn headless_gpu_external_landscape_dof_blur_without_depth_changes_scenery_pixels() {
        // Exercises `LandscapePost`'s thin-lens DoF pass (`DofParams` with `depth = None`) across
        // Bistro and personal-landscape post profiles: toggling DoF blur_radius between 0 and 8 px
        // changes > 100 interior pixels (RGB sum > 0.01) and disabling restores exact pixels. Note:
        // this covers camera DoF (`backdrop_dof`), not `[worlds.<id>.terminal_window] blur_radius`.
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = TextureFormat::Rgba8Unorm;
        let warm = [200u8, 150, 100, 255];
        let dark = [30u8, 35, 45, 255];
        let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE {
            for x in 0..SIZE {
                let c = if ((x / 4) + (y / 4)) % 2 == 0 { warm } else { dark };
                let at = ((y * SIZE + x) * 4) as usize;
                pixels[at..at + 4].copy_from_slice(&c);
            }
        }
        let src = make_rgba8_texture(&device, &queue, format, &pixels);
        let dst = make_rgba8_texture(&device, &queue, format, &vec![0u8; pixels.len()]);

        for (label, base) in [
            ("bistro", LandscapePostParams::bistro_ldr()),
            ("personal-landscape", LandscapePostParams::snowy_hill_ldr()),
        ] {
            let mut post = LandscapePost::new(&device, format);
            let mut off = base;
            off.dof = DofParams {
                enabled: false,
                focus_distance: 4.0,
                blur_radius: 0.0,
                near: 0.05,
                far: 200.0,
            };
            post.draw(&device, &queue, &src, &dst, &off);
            let before = read_rgba(&device, &queue, &dst);

            let mut on = base;
            on.dof = DofParams {
                enabled: true,
                focus_distance: 4.0,
                blur_radius: 8.0,
                near: 0.05,
                far: 200.0,
            };
            post.draw(&device, &queue, &src, &dst, &on);
            let after = read_rgba(&device, &queue, &dst);
            assert_eq!(before.len(), after.len(), "{label}: comparison dimensions must match");

            let mut changed = 0usize;
            for y in 8..(SIZE - 8) {
                for x in 8..(SIZE - 8) {
                    let at = ((y * SIZE + x) * 4) as usize;
                    let diff = (before[at].abs_diff(after[at]) as f32
                        + before[at + 1].abs_diff(after[at + 1]) as f32
                        + before[at + 2].abs_diff(after[at + 2]) as f32)
                        / 255.0;
                    if diff > 0.01 {
                        changed += 1;
                    }
                }
            }
            assert!(
                changed > 100,
                "{label}: blur_radius 0 vs 8 must change > 100 scenery pixels, got {changed}"
            );

            // Turning backdrop blur back off reproduces the unblurred scenery frame.
            post.draw(&device, &queue, &src, &dst, &off);
            let restored = read_rgba(&device, &queue, &dst);
            assert_eq!(restored, before, "{label}: disabling blur must restore unblurred output");
        }
    }
}
