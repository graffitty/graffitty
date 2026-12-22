//! Framework-independent Snowy Hill weather parameters, thin-lens snow optics, and
//! `KSPA` preblurred snow crystal atlas decoding.
//!
//! Mirrors `../snowy-hill-world/world/Weather.gd`,
//! `../snowy-hill-world/world/SnowWeather.gd`,
//! `../snowy-hill-world/world/snow.gdshader`, and
//! `../snowy-hill-world/tools/compile_snow_atlas.py`.

use std::fmt;
use std::io::{self, Read};

/// Keep weather moving during flights and for 750 ms after pointer input
/// over an unfocused window, matching TerminalWorld.pointer_activity.
pub fn weather_awake(focused: bool, flying: bool, pointer_age: Option<std::time::Duration>) -> bool {
    focused || flying || pointer_age.is_some_and(|age| age < std::time::Duration::from_millis(750))
}

/// Base kit emission box from `Weather.gd::KINDS` (`26 x 18 x 14 m`).
pub const KIT_BOX: [f32; 3] = [26.0, 18.0, 14.0];

/// Snowy Hill-scale snow emission box from `SnowWeather.gd::VOLUME` (`36 x 18 x 36 m`).
pub const HILL_SNOW_VOLUME: [f32; 3] = [36.0, 18.0, 36.0];

/// Base emitter height offset above the camera (`Weather.gd:185`, `SnowWeather.gd:32`).
pub const EMITTER_OFFSET_Y: f32 = 7.0;

/// Rain emitter forward offset ahead of the camera (`Weather.gd:185`).
pub const RAIN_OFFSET_Z: f32 = 6.0;

/// Snow emitter horizontal-ahead offset (`SnowWeather.gd:32`, `VOLUME.z * 0.5`).
pub const SNOW_OFFSET_Z: f32 = HILL_SNOW_VOLUME[2] * 0.5;

/// Snow crystal atlas magic bytes (`Weather.gd:45`, `compile_snow_atlas.py:76`).
pub const SNOW_ATLAS_MAGIC: [u8; 4] = *b"KSPA";

/// Supported snow crystal tile edge in texels (`Weather.gd:51`).
pub const SNOW_ATLAS_SIZE: u32 = 64;

/// Maximum crystal variants accepted from a `KSPA` file (`Weather.gd:51`).
pub const SNOW_ATLAS_MAX_CRYSTALS: u32 = 256;

/// Expected mip level count for a `64x64` snow atlas (`Weather.gd:51`).
pub const SNOW_ATLAS_LEVELS: u32 = 7;

/// Number of prefiltered Gaussian blur slices per crystal (`compile_snow_atlas.py:27`).
pub const SNOW_BLUR_SLICES: u32 = 4;

/// Authored blur radii (in crystal radii) for the four slices (`snow.gdshader:3`).
pub const SNOW_BLUR_RADII: [f32; 4] = [0.0, 0.25, 1.0, 4.0];

/// Conversion from thin-lens circle-of-confusion radius to Gaussian sigma
/// (`1 / sqrt(6)`, `snow.gdshader:35`).
pub const COC_TO_SIGMA: f32 = 0.408_248;

/// Default focal distance when no lens is set (`snow.gdshader:13`).
pub const DEFAULT_FOCUS_DISTANCE: f32 = 100_000.0;

/// Default Snowy Hill snow pixel bounds (`SnowWeather.gd:19-20`).
pub const SNOW_MIN_FLAKE_PIXELS: f32 = 1.0;
pub const SNOW_MAX_FLAKE_PIXELS: f32 = 12.0;

/// Snowy Hill snow world-space particle scale bounds in metres (`SnowWeather.gd:17-18`).
pub const SNOW_SCALE_MIN: f32 = 0.015;
pub const SNOW_SCALE_MAX: f32 = 0.045;

/// Snowy Hill snow particle lifetime in seconds (`SnowWeather.gd:21`).
pub const SNOW_LIFETIME: f32 = 12.0;

/// Maximum input size when reading a `KSPA` atlas from disk (`256 * 4 * 5461 * 8 + 16 ≈ 44.7 MiB`).
pub const MAX_SNOW_ATLAS_BYTES: usize = 64 * 1024 * 1024;

/// Default vertical FOV matching Snowy Hill's primary viewpoint `LiveTerminalWall1`
/// (`fov_x = 78.055065 deg` at 16:9).
pub const DEFAULT_HILL_FOV_Y: f32 = 0.855_583_9;

/// Active weather precipitation kind (`Weather.gd::KINDS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeatherKind {
    Rain,
    Snow,
}

impl WeatherKind {
    /// Parses `"rain"` or `"snow"`; `"none"` and unknown strings return `None`.
    pub fn parse(kind: &str) -> Option<Self> {
        match kind {
            "rain" => Some(Self::Rain),
            "snow" => Some(Self::Snow),
            _ => None,
        }
    }
}

/// Particle count matching `Weather.gd:149` and `SnowWeather.gd:14-15`.
///
/// For snow, scales the base `Weather.gd` count (`round(700 * clamp(intensity, 0, 4))`)
/// by the Snowy Hill/kit volume ratio `(36*18*36) / (26*18*14)` so flake density is
/// preserved across the deeper 36 m Snowy Hill volume (3,489 particles at default
/// `intensity = 1.4`).
pub fn particle_count(kind: WeatherKind, intensity: f32) -> u32 {
    if !intensity.is_finite() || intensity <= 0.0 {
        return 0;
    }
    let clamped = f64::from(intensity.clamp(0.0, 4.0));
    match kind {
        WeatherKind::Rain => (900.0 * clamped).round().max(1.0) as u32,
        WeatherKind::Snow => {
            let kit_amount = (700.0 * clamped).round().max(1.0);
            let kit_vol = f64::from(KIT_BOX[0]) * f64::from(KIT_BOX[1]) * f64::from(KIT_BOX[2]);
            let hill_vol = f64::from(HILL_SNOW_VOLUME[0])
                * f64::from(HILL_SNOW_VOLUME[1])
                * f64::from(HILL_SNOW_VOLUME[2]);
            (kit_amount * hill_vol / kit_vol).round().max(1.0) as u32
        }
    }
}

/// Camera projection and horizon pitch for `SnowWeather.gd::follow(cam)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherCamera {
    /// Vertical field of view in radians.
    pub fov_y: f32,
    /// Camera pitch relative to the horizon in radians (`> 0` looking up, `< 0` looking down).
    pub pitch: f32,
}

impl Default for WeatherCamera {
    fn default() -> Self {
        Self {
            fov_y: DEFAULT_HILL_FOV_Y,
            pitch: 0.0,
        }
    }
}

impl WeatherCamera {
    /// Builds a `WeatherCamera` from a world-space look-at pair and vertical FOV.
    pub fn from_look_at(eye: [f32; 3], target: [f32; 3], fov_y: f32) -> Self {
        let valid_fov = if fov_y.is_finite() && (0.1..=2.8).contains(&fov_y) {
            fov_y
        } else {
            DEFAULT_HILL_FOV_Y
        };
        let dx = target[0] - eye[0];
        let dy = target[1] - eye[1];
        let dz = target[2] - eye[2];
        let len_sq = dx * dx + dy * dy + dz * dz;
        let pitch = if len_sq.is_finite() && len_sq > 1e-8 {
            (dy / len_sq.sqrt()).clamp(-1.0, 1.0).asin()
        } else {
            0.0
        };
        Self {
            fov_y: valid_fov,
            pitch,
        }
    }

    /// Vertical projection scale `abs(PROJECTION_MATRIX[1][1]) = 1 / tan(fov_y / 2)`.
    pub fn proj_y(self) -> f32 {
        let fov = if self.fov_y.is_finite() && (0.1..=2.8).contains(&self.fov_y) {
            self.fov_y
        } else {
            DEFAULT_HILL_FOV_Y
        };
        1.0 / (fov * 0.5).tan()
    }
}

/// Shared terminal-sheet lens parameters (`Weather.gd::set_lens`, `snow.gdshader:11-15`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherLens {
    /// Distance in metres to the focused terminal plane.
    pub focus_distance: f32,
    /// Circle-of-confusion radius at infinity in framebuffer pixels.
    pub blur_radius: f32,
    /// Whether thin-lens snow defocus is active (`blur_radius > 0.0`).
    pub dof_enabled: bool,
}

impl Default for WeatherLens {
    fn default() -> Self {
        Self::disabled()
    }
}

impl WeatherLens {
    /// Pinhole mode with no focal-plane cutoff (`Weather.gd:164`, `snow.gdshader:13`).
    pub const fn disabled() -> Self {
        Self {
            focus_distance: DEFAULT_FOCUS_DISTANCE,
            blur_radius: 0.0,
            dof_enabled: false,
        }
    }

    /// Mirrors `Weather.gd::set_lens(focus, radius)`.
    pub fn new(focus_distance: f32, blur_radius: f32) -> Self {
        let focus = if focus_distance.is_finite() && focus_distance > 0.0 {
            focus_distance.max(0.05)
        } else {
            DEFAULT_FOCUS_DISTANCE
        };
        let radius = if blur_radius.is_finite() && blur_radius > 0.0 {
            blur_radius
        } else {
            0.0
        };
        Self {
            focus_distance: focus,
            blur_radius: radius,
            dof_enabled: radius > 0.0,
        }
    }
}

/// Per-flake optics matching `snow.gdshader:29-54`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnowFlakeOptics {
    pub world_per_pixel: f32,
    pub true_px: f32,
    pub radius_px: f32,
    pub blur_px: f32,
    pub effective: f32,
    pub energy: f32,
    pub ratio: f32,
    pub support_px: f32,
    pub life_alpha: f32,
    pub culled: bool,
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Evaluates `snow.gdshader:29-54` in plain Rust for CPU verification and tests.
#[allow(clippy::too_many_arguments)]
pub fn eval_snow_optics(
    depth: f32,
    world_scale: f32,
    age: f32,
    viewport_height: f32,
    camera: WeatherCamera,
    lens: WeatherLens,
    min_flake_pixels: f32,
    max_flake_pixels: f32,
) -> SnowFlakeOptics {
    let depth = depth.max(0.01);
    let proj_y = camera.proj_y();
    let h = viewport_height.max(1.0);
    let world_per_pixel = (2.0 * depth) / (proj_y * h);
    let true_px = (world_scale / world_per_pixel) * 0.5;
    let mut radius_px = true_px.max(min_flake_pixels * 0.5);
    if !lens.dof_enabled {
        radius_px = radius_px.min(max_flake_pixels * 0.5);
    }
    let blur_px = if lens.dof_enabled {
        (1.0 - lens.focus_distance / depth).abs() * lens.blur_radius * COC_TO_SIGMA
    } else {
        0.0
    };
    let effective = radius_px.max(blur_px * 0.25);
    let lit = true_px.min(radius_px);
    let energy = (lit * lit) / (effective * effective).max(1e-8);
    let ratio = blur_px / effective.max(1e-6);
    let upper = if ratio < 0.25 {
        0.25
    } else if ratio < 1.0 {
        1.0
    } else {
        4.0
    };
    let extent = if ratio == 0.0 {
        1.25 * std::f32::consts::SQRT_2
    } else {
        1.25 + 3.0 * upper
    };
    let mut support_px = (effective * extent + 2.0).min(600.0);
    let mut life_alpha =
        smoothstep(0.0, 0.08, age) * (1.0 - smoothstep(0.75, 1.0, age));
    life_alpha *= smoothstep(0.05, 0.3, depth);
    life_alpha *= 1.0 - smoothstep(1.0, 1.05, depth / lens.focus_distance);
    let culled = life_alpha <= 0.0 || blur_px > 11.0 * lit;
    if culled {
        support_px = 0.0;
    }
    SnowFlakeOptics {
        world_per_pixel,
        true_px,
        radius_px,
        blur_px,
        effective,
        energy,
        ratio,
        support_px,
        life_alpha,
        culled,
    }
}

/// Errors returned by [`SnowAtlas::decode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnowAtlasError {
    InvalidMagic,
    UnsupportedDimensions {
        size: u32,
        crystal_count: u32,
        levels: u32,
    },
    InvalidLength {
        expected: usize,
        actual: usize,
    },
    NonFiniteTexel,
}

impl fmt::Display for SnowAtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMagic => write!(f, "missing or invalid KSPA snow atlas magic"),
            Self::UnsupportedDimensions {
                size,
                crystal_count,
                levels,
            } => write!(
                f,
                "unsupported snow atlas dimensions (size={size}, crystals={crystal_count}, levels={levels})"
            ),
            Self::InvalidLength { expected, actual } => {
                write!(f, "invalid snow atlas length: expected {expected} bytes, got {actual}")
            }
            Self::NonFiniteTexel => write!(f, "snow atlas contains NaN or infinite half-float texel"),
        }
    }
}

impl std::error::Error for SnowAtlasError {}

/// Decoded or procedurally synthesized `KSPA` preblurred snow crystal atlas.
///
/// Layout matches `../snowy-hill-world/tools/compile_snow_atlas.py`:
/// `levels` (7) mip levels from `64x64` down to `1x1`; each mip level holds
/// `crystal_count * 4` contiguous `RGBA16Float` (linear, premultiplied alpha)
/// layers for blur radii `[0.0, 0.25, 1.0, 4.0]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnowAtlas {
    pub size: u32,
    pub crystal_count: u32,
    pub levels: u32,
    /// Mip-major, layer-major `RGBA16Float` bytes (`mips[level]` has
    /// `layer_count() * side * side * 8` bytes).
    pub mips: Vec<Vec<u8>>,
}

impl SnowAtlas {
    /// Total 2D array layers (`crystal_count * 4`).
    pub fn layer_count(&self) -> u32 {
        self.crystal_count * SNOW_BLUR_SLICES
    }

    /// Texel width/height of mip `level`.
    pub fn mip_side(&self, level: u32) -> u32 {
        (self.size >> level).max(1)
    }

    /// Decodes and validates a `snow-sprites.bin` (`KSPA`) byte slice.
    pub fn decode(bytes: &[u8]) -> Result<Self, SnowAtlasError> {
        if bytes.len() < 16 || bytes[0..4] != SNOW_ATLAS_MAGIC {
            return Err(SnowAtlasError::InvalidMagic);
        }
        let size = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        let crystal_count = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let levels = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        if size != SNOW_ATLAS_SIZE
            || !(1..=SNOW_ATLAS_MAX_CRYSTALS).contains(&crystal_count)
            || levels != SNOW_ATLAS_LEVELS
        {
            return Err(SnowAtlasError::UnsupportedDimensions {
                size,
                crystal_count,
                levels,
            });
        }
        let layers = (crystal_count as usize) * (SNOW_BLUR_SLICES as usize);
        let mut expected = 16usize;
        let mut side = size as usize;
        for _ in 0..levels {
            let level_bytes = layers
                .checked_mul(side * side * 8)
                .ok_or(SnowAtlasError::InvalidLength {
                    expected: usize::MAX,
                    actual: bytes.len(),
                })?;
            expected = expected
                .checked_add(level_bytes)
                .ok_or(SnowAtlasError::InvalidLength {
                    expected: usize::MAX,
                    actual: bytes.len(),
                })?;
            side = (side / 2).max(1);
        }
        if bytes.len() != expected {
            return Err(SnowAtlasError::InvalidLength {
                expected,
                actual: bytes.len(),
            });
        }
        // Binary16 exponent 31 (0x7c00) represents infinity or NaN.
        if bytes[16..].chunks_exact(2).any(|v| v[1] & 0x7c == 0x7c) {
            return Err(SnowAtlasError::NonFiniteTexel);
        }
        let mut mips = Vec::with_capacity(levels as usize);
        let mut offset = 16usize;
        let mut side = size as usize;
        for _ in 0..levels {
            let level_bytes = layers * side * side * 8;
            mips.push(bytes[offset..offset + level_bytes].to_vec());
            offset += level_bytes;
            side = (side / 2).max(1);
        }
        Ok(Self {
            size,
            crystal_count,
            levels,
            mips,
        })
    }

    /// Reads and decodes a `KSPA` atlas from any `Read` stream up to [`MAX_SNOW_ATLAS_BYTES`].
    pub fn decode_reader(reader: impl Read) -> io::Result<Self> {
        let mut data = Vec::new();
        reader
            .take((MAX_SNOW_ATLAS_BYTES as u64) + 1)
            .read_to_end(&mut data)?;
        if data.len() > MAX_SNOW_ATLAS_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "snow atlas exceeds maximum size",
            ));
        }
        Self::decode(&data).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    /// Synthesizes a compact 8-crystal `KSPA`-layout fallback atlas with all 4
    /// prefiltered Gaussian blur slices `[0.0, 0.25, 1.0, 4.0]` and 7 mip levels.
    ///
    /// Follows `compile_snow_atlas.py`'s geometry (`extent = 1.25 + 3 * blur`,
    /// linear premultiplied `RGBA16Float`, empty 1 px border) and matches the
    /// measured cool-white crystalline luminance/coverage of Snowy Hill's 52-crystal
    /// `snow-sprites.bin`.
    pub fn procedural() -> Self {
        const COUNT: usize = 8;
        const SIDE: usize = SNOW_ATLAS_SIZE as usize;
        const LAYERS: usize = COUNT * (SNOW_BLUR_SLICES as usize);

        let mut level0 = vec![[0.0f32; 4]; LAYERS * SIDE * SIDE];
        let mut scratch = vec![[0.0f32; 4]; SIDE * SIDE];
        let mut tmp = vec![[0.0f32; 4]; SIDE * SIDE];

        for crystal in 0..COUNT {
            for (blur_idx, &blur) in SNOW_BLUR_RADII.iter().enumerate() {
                let extent = 1.25 + 3.0 * blur;
                let radius = (SIDE as f32) / (2.0 * extent);
                rasterize_crystal(&mut scratch, SIDE, crystal, radius);
                if blur > 0.0 {
                    gaussian_blur_separable(&mut scratch, &mut tmp, SIDE, blur * radius);
                }
                // Empty 1 px border prevents billboard edge bleeding (`compile_snow_atlas.py:66-67`).
                for i in 0..SIDE {
                    scratch[i] = [0.0; 4];
                    scratch[(SIDE - 1) * SIDE + i] = [0.0; 4];
                    scratch[i * SIDE] = [0.0; 4];
                    scratch[i * SIDE + (SIDE - 1)] = [0.0; 4];
                }
                let layer = crystal * (SNOW_BLUR_SLICES as usize) + blur_idx;
                let dst = &mut level0[layer * SIDE * SIDE..(layer + 1) * SIDE * SIDE];
                for (out, px) in dst.iter_mut().zip(scratch.iter()) {
                    let a = px[3].clamp(0.0, 1.0);
                    *out = [
                        px[0].clamp(0.0, a),
                        px[1].clamp(0.0, a),
                        px[2].clamp(0.0, a),
                        a,
                    ];
                }
            }
        }

        let mut mips = Vec::with_capacity(SNOW_ATLAS_LEVELS as usize);
        let mut current = level0;
        let mut side = SIDE;
        for level in 0..SNOW_ATLAS_LEVELS {
            let mut encoded = Vec::with_capacity(LAYERS * side * side * 8);
            for px in &current {
                for &c in px {
                    encoded.extend_from_slice(&f32_to_f16(c).to_le_bytes());
                }
            }
            mips.push(encoded);
            if level + 1 < SNOW_ATLAS_LEVELS {
                let next_side = (side / 2).max(1);
                let mut next = vec![[0.0f32; 4]; LAYERS * next_side * next_side];
                for layer in 0..LAYERS {
                    let src_base = layer * side * side;
                    let dst_base = layer * next_side * next_side;
                    for y in 0..next_side {
                        for x in 0..next_side {
                            let sx = x * 2;
                            let sy = y * 2;
                            let p00 = current[src_base + sy * side + sx];
                            let p10 = current[src_base + sy * side + sx + 1];
                            let p01 = current[src_base + (sy + 1) * side + sx];
                            let p11 = current[src_base + (sy + 1) * side + sx + 1];
                            let mut avg = [0.0f32; 4];
                            for c in 0..4 {
                                avg[c] = 0.25 * (p00[c] + p10[c] + p01[c] + p11[c]);
                            }
                            next[dst_base + y * next_side + x] = avg;
                        }
                    }
                }
                current = next;
                side = next_side;
            }
        }

        Self {
            size: SNOW_ATLAS_SIZE,
            crystal_count: COUNT as u32,
            levels: SNOW_ATLAS_LEVELS,
            mips,
        }
    }
}

/// Evaluates one of 8 distinct 6-fold crystal silhouettes in unit crystal coordinates
/// (`r = 1.0` at the outer tips), returning linear premultiplied RGBA.
fn crystal_sample(variant: usize, nx: f32, ny: f32) -> [f32; 4] {
    let r = (nx * nx + ny * ny).sqrt();
    if r > 1.05 {
        return [0.0; 4];
    }
    let theta = ny.atan2(nx);
    let sector = std::f32::consts::FRAC_PI_3;
    // Fold into [0, pi / 6] for 6-fold hexagonal crystal symmetry.
    let mut a = (theta / sector + 0.5).rem_euclid(1.0) - 0.5;
    a = a.abs() * sector;
    let arm_x = r * a.cos();
    let arm_y = r * a.sin();

    // Variant traits: arm width, core plate radius, side-branch spacing/length, and tint.
    let (arm_w, core_r, branch_freq, branch_len, plate_r, tint): (f32, f32, f32, f32, f32, [f32; 3]) =
        match variant % 8 {
            0 => (0.16, 0.48, 15.0, 0.36, 0.34, [0.42, 0.45, 0.62]), // classic stellar dendrite
            1 => (0.19, 0.62, 11.0, 0.28, 0.52, [0.38, 0.41, 0.56]), // broad sectored plate
            2 => (0.14, 0.40, 20.0, 0.42, 0.28, [0.46, 0.49, 0.66]), // fern-like dendrite
            3 => (0.20, 0.56, 13.0, 0.32, 0.46, [0.34, 0.36, 0.50]), // hexagonal rimed crystal
            4 => (0.13, 0.36, 17.0, 0.38, 0.24, [0.48, 0.50, 0.68]), // fine needle star
            5 => (0.17, 0.50, 14.0, 0.34, 0.38, [0.36, 0.39, 0.54]), // branched stellar plate
            6 => (0.15, 0.44, 18.0, 0.40, 0.32, [0.44, 0.46, 0.63]), // double-fork dendrite
            _ => (0.18, 0.58, 12.0, 0.30, 0.48, [0.40, 0.42, 0.58]), // thick crystalline plate
        };

    // Main hexagonal arm along a = 0.
    let arm_taper = arm_w * (1.0 - 0.38 * r.clamp(0.0, 1.0));
    let main_arm = (1.0 - smoothstep(arm_taper * 0.55, arm_taper * 1.45, arm_y))
        * (1.0 - smoothstep(0.86, 1.0, r));

    // Side branches angled at 60 deg off each main arm.
    let diag_proj = arm_x * 0.5 + arm_y * 0.866_025_4;
    let diag_perp = (arm_y * 0.5 - arm_x * 0.866_025_4).abs();
    let rib = ((diag_proj * branch_freq).sin() * 0.5 + 0.5).powf(1.5);
    let branch_env = smoothstep(core_r * 0.55, core_r + 0.05, r) * (1.0 - smoothstep(0.80, 0.98, r));
    let branch = (1.0 - smoothstep(0.03, arm_w * 1.15, diag_perp * 0.55))
        * (1.0 - smoothstep(branch_len * 0.55, branch_len * 1.2, arm_y))
        * rib
        * branch_env;

    // Hexagonal central plate (distance to flat hex edge = r * cos(a)).
    let hex_r = r * a.cos();
    let core_plate = 1.0 - smoothstep(plate_r * 0.72, core_r, hex_r);
    let inner_glow = (1.0 - smoothstep(0.0, core_r * 1.25, r)) * 0.4;

    let alpha = (main_arm.max(branch).max(core_plate) + inner_glow).clamp(0.0, 1.0);
    if alpha <= 1e-4 {
        return [0.0; 4];
    }
    // Brighter crystalline highlight along ridges/core, softer cool edges.
    let ridge = (1.0 - smoothstep(0.0, arm_taper, arm_y)) * 0.45 + (1.0 - smoothstep(0.0, core_r, r)) * 0.35;
    let gain = 0.72 + ridge;
    let r_lin = (tint[0] * gain).clamp(0.0, 1.0);
    let g_lin = (tint[1] * gain).clamp(0.0, 1.0);
    let b_lin = (tint[2] * gain).clamp(0.0, 1.0);
    [r_lin * alpha, g_lin * alpha, b_lin * alpha, alpha]
}

fn rasterize_crystal(dst: &mut [[f32; 4]], side: usize, variant: usize, radius: f32) {
    let center = (side as f32) * 0.5;
    let inv_r = 1.0 / radius.max(0.5);
    // 2x2 supersampling matching `compile_snow_atlas.py`'s 128 -> 64 downsample.
    const OFFSETS: [f32; 2] = [0.25, 0.75];
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0.0f32; 4];
            for &oy in &OFFSETS {
                for &ox in &OFFSETS {
                    let nx = ((x as f32) + ox - center) * inv_r;
                    let ny = ((y as f32) + oy - center) * inv_r;
                    let s = crystal_sample(variant, nx, ny);
                    for c in 0..4 {
                        sum[c] += s[c];
                    }
                }
            }
            dst[y * side + x] = [sum[0] * 0.25, sum[1] * 0.25, sum[2] * 0.25, sum[3] * 0.25];
        }
    }
}

fn gaussian_blur_separable(
    buf: &mut [[f32; 4]],
    tmp: &mut [[f32; 4]],
    side: usize,
    sigma: f32,
) {
    if sigma <= 1e-4 {
        return;
    }
    let half = ((sigma * 3.0).ceil() as usize).clamp(1, side);
    let mut kernel = Vec::with_capacity(half * 2 + 1);
    let inv_2s2 = 0.5 / (sigma * sigma);
    let mut norm = 0.0f32;
    for k in -(half as isize)..=(half as isize) {
        let w = (-((k * k) as f32) * inv_2s2).exp();
        kernel.push(w);
        norm += w;
    }
    for w in &mut kernel {
        *w /= norm;
    }

    // Horizontal pass (zero-padded outside bounds, matching scipy `mode='constant'`).
    for y in 0..side {
        let row = y * side;
        for x in 0..side {
            let mut acc = [0.0f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sx = (x as isize) + (ki as isize) - (half as isize);
                if sx >= 0 && (sx as usize) < side {
                    let p = buf[row + sx as usize];
                    for c in 0..4 {
                        acc[c] += p[c] * w;
                    }
                }
            }
            tmp[row + x] = acc;
        }
    }
    // Vertical pass.
    for y in 0..side {
        for x in 0..side {
            let mut acc = [0.0f32; 4];
            for (ki, &w) in kernel.iter().enumerate() {
                let sy = (y as isize) + (ki as isize) - (half as isize);
                if sy >= 0 && (sy as usize) < side {
                    let p = tmp[(sy as usize) * side + x];
                    for c in 0..4 {
                        acc[c] += p[c] * w;
                    }
                }
            }
            buf[y * side + x] = acc;
        }
    }
}

/// Godot's default `GPUParticles3D.fixed_fps`. Flakes emitted during one
/// process step all take that step's emitter transform.
pub const EMITTER_STEP: f32 = 1.0 / 30.0;

/// Emitter steps kept for live flakes. 512 steps cover 17 s, past the 12 s
/// snow lifetime. GPU frontends upload them as `array<vec4<f32>, 512>`.
pub const EMITTER_HISTORY: usize = 512;

/// Where an emission box sat, and which way it faced, in one emitter step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EmitterPose {
    /// Box centre in world space.
    pub centre: [f32; 3],
    /// Horizon heading in radians. Ahead is `(cos, sin)` on world `(x, z)`.
    pub heading: f32,
}

impl EmitterPose {
    /// `SnowWeather.gd::follow`: a level box `ahead_offset` metres in front
    /// of the eye and 7 m up. A vertical view faces `Vector3.FORWARD`.
    pub fn follow(eye: [f32; 3], fwd: [f32; 3], ahead_offset: f32) -> Self {
        let eye = eye.map(|c| if c.is_finite() { c } else { 0.0 });
        let len = fwd[0].hypot(fwd[2]);
        let heading = if len.is_finite() && len * len > 1e-6 {
            fwd[2].atan2(fwd[0])
        } else {
            -std::f32::consts::FRAC_PI_2
        };
        let ahead = [heading.cos(), heading.sin()];
        Self {
            centre: [
                eye[0] + ahead[0] * ahead_offset,
                eye[1] + EMITTER_OFFSET_Y,
                eye[2] + ahead[1] * ahead_offset,
            ],
            heading,
        }
    }

    /// Level forward axis on world `(x, z)`.
    pub fn ahead(self) -> [f32; 2] {
        [self.heading.cos(), self.heading.sin()]
    }

    /// Level right axis on world `(x, z)` (`Basis.looking_at(ahead).x`).
    pub fn right(self) -> [f32; 2] {
        let [x, z] = self.ahead();
        [-z, x]
    }

    /// `[centre_x, centre_y, centre_z, heading]`, one GPU history slot.
    pub fn packed(self) -> [f32; 4] {
        [self.centre[0], self.centre[1], self.centre[2], self.heading]
    }

    pub fn unpack(slot: [f32; 4]) -> Self {
        Self {
            centre: [slot[0], slot[1], slot[2]],
            heading: slot[3],
        }
    }
}

/// Emitter poses for the last [`EMITTER_HISTORY`] fixed steps.
///
/// Godot emits world-anchored flakes (`local_coords = false`): each keeps the
/// box it spawned in, so a flying camera leaves older flakes behind. A frame
/// writes only the steps that elapsed. A flake finds its step from its age
/// in O(1), on the CPU and in the shader alike.
#[derive(Clone, Debug)]
pub struct EmitterHistory {
    samples: Box<[[f32; 4]; EMITTER_HISTORY]>,
    newest_step: i64,
    now: f64,
    started: bool,
}

impl Default for EmitterHistory {
    fn default() -> Self {
        Self {
            samples: Box::new([[0.0; 4]; EMITTER_HISTORY]),
            newest_step: 0,
            now: 0.0,
            started: false,
        }
    }
}

impl EmitterHistory {
    /// History of an emitter that sat at `pose` for its whole lifetime, like
    /// Godot's `restart()` with `preprocess = lifetime`.
    pub fn prewarmed(time: f32, pose: EmitterPose) -> Self {
        let mut history = Self::default();
        history.prewarm(time_or_zero(time), pose);
        history
    }

    /// Records `pose` for every step that began since the last call.
    ///
    /// Prewarms at `pose` on the first call, after [`Self::invalidate`], when
    /// the clock runs backwards, and after a gap longer than the history.
    pub fn record(&mut self, time: f32, pose: EmitterPose) {
        let now = time_or_zero(time);
        let step = step_index(now);
        let elapsed = step.saturating_sub(self.newest_step);
        if !self.started || now < self.now || elapsed >= EMITTER_HISTORY as i64 {
            self.prewarm(now, pose);
            return;
        }
        let packed = pose.packed();
        for k in self.newest_step + 1..=step {
            self.samples[slot(k)] = packed;
        }
        self.newest_step = step;
        self.now = now;
    }

    /// Makes the next [`Self::record`] prewarm, as Godot restarts a stopped
    /// emitter when weather resumes.
    pub fn invalidate(&mut self) {
        self.started = false;
    }

    /// Pose of the step in which a flake of `age` seconds spawned.
    pub fn pose_at(&self, age: f32) -> EmitterPose {
        let [step, into_newest, newest, _] = self.meta();
        let back = ((age - into_newest) / step).ceil();
        let back = back.clamp(0.0, (EMITTER_HISTORY - 1) as f32) as usize;
        let index = (newest as usize + EMITTER_HISTORY - back) % EMITTER_HISTORY;
        EmitterPose::unpack(self.samples[index])
    }

    /// `[step, time since the newest step began, newest slot, 0]`. The
    /// shader mirrors [`Self::pose_at`] with these values.
    pub fn meta(&self) -> [f32; 4] {
        let into_newest = (self.now - self.newest_step as f64 * f64::from(EMITTER_STEP))
            .clamp(0.0, f64::from(EMITTER_STEP));
        [EMITTER_STEP, into_newest as f32, slot(self.newest_step) as f32, 0.0]
    }

    /// Poses by slot. [`Self::meta`] names the newest one.
    pub fn samples(&self) -> &[[f32; 4]; EMITTER_HISTORY] {
        &self.samples
    }

    fn prewarm(&mut self, now: f64, pose: EmitterPose) {
        self.samples.fill(pose.packed());
        self.newest_step = step_index(now);
        self.now = now;
        self.started = true;
    }
}

fn time_or_zero(time: f32) -> f64 {
    if time.is_finite() { f64::from(time) } else { 0.0 }
}

fn step_index(now: f64) -> i64 {
    (now / f64::from(EMITTER_STEP)).floor() as i64
}

fn slot(step: i64) -> usize {
    step.rem_euclid(EMITTER_HISTORY as i64) as usize
}

/// Converts a `[0.0, 1.0]` float into IEEE-754 binary16 bits (always finite).
pub fn f32_to_f16(value: f32) -> u16 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    if value >= 1.0 {
        return 0x3c00;
    }
    let bits = value.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let mant = bits & 0x007f_ffff;
    if exp < -14 {
        // Subnormal binary16.
        let shift = (-14 - exp) + 13;
        if shift >= 25 {
            return 0;
        }
        let sig = 0x0080_0000 | mant;
        let half_lsb = 1u32 << (shift - 1);
        let rounded = (sig + half_lsb) >> shift;
        return rounded as u16;
    }
    let mut h_exp = (exp + 15) as u16;
    let mut h_mant = ((mant + 0x0000_1000) >> 13) as u16;
    if h_mant >= 0x0400 {
        h_mant = 0;
        h_exp += 1;
    }
    ((h_exp << 10) | h_mant).min(0x3c00)
}

#[cfg(test)]
fn f16_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0f32 };
    let exp = ((bits >> 10) & 0x1f) as i32;
    let mant = (bits & 0x03ff) as u32;
    if exp == 0 {
        sign * (mant as f32) * 2.0f32.powi(-24)
    } else if exp == 31 {
        if mant == 0 { sign * f32::INFINITY } else { f32::NAN }
    } else {
        sign * (1.0 + (mant as f32) / 1024.0) * 2.0f32.powi(exp - 15)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn background_weather_wakes_for_flights_and_recent_pointer_activity() {
        use std::time::Duration;
        assert!(super::weather_awake(true, false, None));
        assert!(super::weather_awake(false, true, None));
        assert!(!super::weather_awake(false, false, None));
        for ms in [0, 749, 750, 751] {
            assert_eq!(super::weather_awake(false, false, Some(Duration::from_millis(ms))), ms < 750);
        }
    }

    use super::*;

    #[test]
    fn particle_counts_match_weather_gd_and_snow_weather_gd() {
        assert_eq!(WeatherKind::parse("rain"), Some(WeatherKind::Rain));
        assert_eq!(WeatherKind::parse("snow"), Some(WeatherKind::Snow));
        assert_eq!(WeatherKind::parse("none"), None);
        assert_eq!(WeatherKind::parse(""), None);
        assert_eq!(WeatherKind::parse("fog"), None);

        // Rain (`Weather.gd:149`).
        assert_eq!(particle_count(WeatherKind::Rain, 1.0), 900);
        assert_eq!(particle_count(WeatherKind::Rain, 1.4), 1260);
        assert_eq!(particle_count(WeatherKind::Rain, 10.0), 3600);
        assert_eq!(particle_count(WeatherKind::Rain, 0.0001), 1);
        assert_eq!(particle_count(WeatherKind::Rain, 0.0), 0);
        assert_eq!(particle_count(WeatherKind::Rain, -1.0), 0);
        assert_eq!(particle_count(WeatherKind::Rain, f32::NAN), 0);

        // Snow (`SnowWeather.gd:14-15`): 3,489 at default intensity 1.4.
        assert_eq!(particle_count(WeatherKind::Snow, 1.4), 3489);
        assert_eq!(particle_count(WeatherKind::Snow, 1.0), 2492);
        assert_eq!(particle_count(WeatherKind::Snow, 10.0), 9969);
        assert_eq!(particle_count(WeatherKind::Snow, 0.0001), 4);
        assert_eq!(particle_count(WeatherKind::Snow, 0.0), 0);
        assert_eq!(particle_count(WeatherKind::Snow, f32::INFINITY), 0);
    }

    #[test]
    fn snow_optics_match_snow_gdshader_pinhole_dof_and_culling() {
        let cam = WeatherCamera::default();

        // Pinhole (`dof_enabled = false`): near flake caps at max_flake_pixels * 0.5 = 6.0.
        let pinhole = eval_snow_optics(
            0.6,
            SNOW_SCALE_MAX,
            0.4,
            1080.0,
            cam,
            WeatherLens::disabled(),
            SNOW_MIN_FLAKE_PIXELS,
            SNOW_MAX_FLAKE_PIXELS,
        );
        assert!(!pinhole.culled);
        assert_eq!(pinhole.blur_px, 0.0);
        assert_eq!(pinhole.radius_px, 6.0);
        assert!((pinhole.energy - 1.0).abs() < 1e-5);

        // Thin-lens DoF (`focus = 20 m`, `blur_radius = 8 px`): cap lifted, blur grows near camera.
        let lens = WeatherLens::new(20.0, 8.0);
        let at_focus = eval_snow_optics(
            20.0,
            0.03,
            0.4,
            1080.0,
            cam,
            lens,
            SNOW_MIN_FLAKE_PIXELS,
            SNOW_MAX_FLAKE_PIXELS,
        );
        assert!(!at_focus.culled);
        assert!(at_focus.blur_px < 1e-5, "at focus plane blur is zero");
        assert!(at_focus.life_alpha > 0.99);

        let mid_defocus = eval_snow_optics(
            5.0,
            0.03,
            0.4,
            1080.0,
            cam,
            lens,
            SNOW_MIN_FLAKE_PIXELS,
            SNOW_MAX_FLAKE_PIXELS,
        );
        assert!(!mid_defocus.culled);
        assert!(mid_defocus.blur_px > 9.0, "5m flake defocused: {}", mid_defocus.blur_px);
        assert!(mid_defocus.support_px > at_focus.support_px * 3.0);

        // Flake beyond focal plane (`depth > 1.05 * focus_distance`) fades to zero and culls.
        let behind_wall = eval_snow_optics(
            22.0,
            0.03,
            0.4,
            1080.0,
            cam,
            lens,
            SNOW_MIN_FLAKE_PIXELS,
            SNOW_MAX_FLAKE_PIXELS,
        );
        assert_eq!(behind_wall.life_alpha, 0.0);
        assert!(behind_wall.culled);
        assert_eq!(behind_wall.support_px, 0.0);

        // Very close heavily blurred flake (`blur_px > 11 * lit`) culls (`snow.gdshader:54`).
        let extreme_blur = eval_snow_optics(
            0.2,
            SNOW_SCALE_MIN,
            0.4,
            1080.0,
            cam,
            WeatherLens::new(20.0, 24.0),
            SNOW_MIN_FLAKE_PIXELS,
            SNOW_MAX_FLAKE_PIXELS,
        );
        assert!(extreme_blur.culled);
        assert_eq!(extreme_blur.support_px, 0.0);

        // Birth and death ramps match `snow.gdshader:47`.
        let newborn = eval_snow_optics(
            10.0, 0.03, 0.0, 1080.0, cam, lens, SNOW_MIN_FLAKE_PIXELS, SNOW_MAX_FLAKE_PIXELS,
        );
        let expired = eval_snow_optics(
            10.0, 0.03, 1.0, 1080.0, cam, lens, SNOW_MIN_FLAKE_PIXELS, SNOW_MAX_FLAKE_PIXELS,
        );
        assert_eq!(newborn.life_alpha, 0.0);
        assert_eq!(expired.life_alpha, 0.0);
    }

    #[test]
    fn camera_look_at_extracts_horizon_pitch_and_clamps_invalid_fov() {
        let level = WeatherCamera::from_look_at([0.0, 2.0, 0.0], [0.0, 2.0, -10.0], 0.9);
        assert!(level.pitch.abs() < 1e-6);
        assert!((level.fov_y - 0.9).abs() < 1e-6);

        let down = WeatherCamera::from_look_at([0.0, 2.0, 20.0], [0.0, 0.0, 0.0], 0.85);
        assert!(down.pitch < -0.09 && down.pitch > -0.11, "pitch={}", down.pitch);

        let bad = WeatherCamera::from_look_at([1.0, 1.0, 1.0], [1.0, 1.0, 1.0], f32::NAN);
        assert_eq!(bad.pitch, 0.0);
        assert_eq!(bad.fov_y, DEFAULT_HILL_FOV_Y);
    }

    #[test]
    fn f16_conversion_round_trips_unit_range_and_never_emits_non_finite() {
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(-0.5), 0x0000);
        assert_eq!(f32_to_f16(f32::NAN), 0x0000);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(2.5), 0x3c00);
        for v in [0.0005f32, 0.01, 0.125, 0.25, 0.5, 0.75, 0.95] {
            let bits = f32_to_f16(v);
            assert_ne!(bits & 0x7c00, 0x7c00, "non-finite bits for {v}");
            let back = f16_to_f32(bits);
            assert!((back - v).abs() < 1e-3, "{v} -> {bits:#06x} -> {back}");
        }
    }

    #[test]
    fn procedural_snow_atlas_matches_kspa_invariants_and_round_trips() {
        let atlas = SnowAtlas::procedural();
        assert_eq!(atlas.size, SNOW_ATLAS_SIZE);
        assert_eq!(atlas.crystal_count, 8);
        assert_eq!(atlas.levels, SNOW_ATLAS_LEVELS);
        assert_eq!(atlas.layer_count(), 32);
        assert_eq!(atlas.mips.len(), 7);

        // Serialize to KSPA binary and verify decode() accepts it identically.
        let mut blob = Vec::new();
        blob.extend_from_slice(&SNOW_ATLAS_MAGIC);
        blob.extend_from_slice(&atlas.size.to_le_bytes());
        blob.extend_from_slice(&atlas.crystal_count.to_le_bytes());
        blob.extend_from_slice(&atlas.levels.to_le_bytes());
        for mip in &atlas.mips {
            blob.extend_from_slice(mip);
        }
        let decoded = SnowAtlas::decode(&blob).expect("valid KSPA");
        assert_eq!(decoded, atlas);

        // Check empty 1px border, premultiplied invariant, and blur spreading on slice 0 vs slice 3.
        let side = atlas.size as usize;
        let layer_bytes = side * side * 8;
        let inspect = |layer: usize| -> (f32, f32, f32) {
            let data = &atlas.mips[0][layer * layer_bytes..(layer + 1) * layer_bytes];
            let mut sum_a = 0.0f32;
            let mut max_a = 0.0f32;
            let mut border_max = 0.0f32;
            for y in 0..side {
                for x in 0..side {
                    let off = (y * side + x) * 8;
                    let r = f16_to_f32(u16::from_le_bytes([data[off], data[off + 1]]));
                    let g = f16_to_f32(u16::from_le_bytes([data[off + 2], data[off + 3]]));
                    let b = f16_to_f32(u16::from_le_bytes([data[off + 4], data[off + 5]]));
                    let a = f16_to_f32(u16::from_le_bytes([data[off + 6], data[off + 7]]));
                    assert!(r <= a + 1e-3 && g <= a + 1e-3 && b <= a + 1e-3, "premul violated");
                    sum_a += a;
                    max_a = max_a.max(a);
                    if x == 0 || y == 0 || x + 1 == side || y + 1 == side {
                        border_max = border_max.max(a);
                    }
                }
            }
            (sum_a / (side * side) as f32, max_a, border_max)
        };
        let (mean0, max0, border0) = inspect(0);
        let (mean3, max3, border3) = inspect(3);
        assert_eq!(border0, 0.0);
        assert_eq!(border3, 0.0);
        assert!(mean0 > 0.12 && mean0 < 0.55, "sharp slice mean alpha={mean0}");
        assert!(max0 > 0.8, "sharp slice peak alpha={max0}");
        assert!(max3 > 0.002 && max3 < max0 * 0.15, "blurred slice peak alpha={max3} vs {max0}");
        assert!(mean3 > 0.0 && mean3 < mean0, "blurred slice mean alpha={mean3} vs {mean0}");

        // Reject malformed KSPA inputs.
        assert_eq!(SnowAtlas::decode(b"NOPE"), Err(SnowAtlasError::InvalidMagic));
        let mut bad_dim = blob.clone();
        bad_dim[4..8].copy_from_slice(&32u32.to_le_bytes());
        assert!(matches!(
            SnowAtlas::decode(&bad_dim),
            Err(SnowAtlasError::UnsupportedDimensions { .. })
        ));
        assert!(matches!(
            SnowAtlas::decode(&blob[..blob.len() - 8]),
            Err(SnowAtlasError::InvalidLength { .. })
        ));
        let mut non_finite = blob.clone();
        non_finite[16..18].copy_from_slice(&0x7e00u16.to_le_bytes());
        assert_eq!(SnowAtlas::decode(&non_finite), Err(SnowAtlasError::NonFiniteTexel));
    }

    #[test]
    fn decode_reader_handles_valid_truncated_and_oversized_streams() {
        let atlas = SnowAtlas::procedural();
        let mut blob = Vec::new();
        blob.extend_from_slice(&SNOW_ATLAS_MAGIC);
        blob.extend_from_slice(&atlas.size.to_le_bytes());
        blob.extend_from_slice(&atlas.crystal_count.to_le_bytes());
        blob.extend_from_slice(&atlas.levels.to_le_bytes());
        for mip in &atlas.mips {
            blob.extend_from_slice(mip);
        }

        let decoded = SnowAtlas::decode_reader(blob.as_slice()).expect("decode_reader valid KSPA");
        assert_eq!(decoded, atlas);

        let err = SnowAtlas::decode_reader(&blob[..blob.len() - 4]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let oversized = io::repeat(0u8);
        let err = SnowAtlas::decode_reader(oversized).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn decode_reader_accepts_real_hill_snow_sprites_when_present() {
        let Some(path) = std::env::var_os("WORLD_SNOW_ATLAS") else {
            return;
        };
        let Ok(file) = std::fs::File::open(&path) else {
            return;
        };
        let atlas = SnowAtlas::decode_reader(file).expect("decode real snow-sprites.bin");
        assert_eq!(atlas.size, 64);
        assert_eq!(atlas.crystal_count, 52);
        assert_eq!(atlas.levels, 7);
        assert_eq!(atlas.layer_count(), 208);
        assert_eq!(atlas.mips.len(), 7);
        assert_eq!(atlas.mips[0].len(), 208 * 64 * 64 * 8);
        assert_eq!(atlas.mips[6].len(), 208 * 8);
    }

    fn flying(x: f32) -> EmitterPose {
        EmitterPose::follow([x, 2.0, 0.0], [1.0, -0.2, 0.0], SNOW_OFFSET_Z)
    }

    /// Feeds 60 fps frames from `start` to `end` with `pose_at_time`.
    fn run_frames(
        history: &mut EmitterHistory,
        start: f32,
        end: f32,
        pose_at_time: impl Fn(f32) -> EmitterPose,
        mut each: impl FnMut(&EmitterHistory, f32),
    ) {
        let mut frame = 0;
        loop {
            let time = start + frame as f32 / 60.0;
            if time > end {
                break;
            }
            history.record(time, pose_at_time(time));
            each(history, time);
            frame += 1;
        }
    }

    #[test]
    fn emitter_follow_matches_snow_weather_gd() {
        let pose = EmitterPose::follow([1.0, 2.0, 3.0], [0.6, -0.6, 0.8], SNOW_OFFSET_Z);
        let [ax, az] = pose.ahead();
        assert!((ax - 0.6).abs() < 1e-5 && (az - 0.8).abs() < 1e-5);
        assert!((pose.centre[0] - (1.0 + 0.6 * 18.0)).abs() < 1e-4);
        assert!((pose.centre[1] - 9.0).abs() < 1e-6);
        assert!((pose.centre[2] - (3.0 + 0.8 * 18.0)).abs() < 1e-4);
        // `Basis.looking_at(ahead).x` with up = +Y.
        let [rx, rz] = pose.right();
        assert!((rx + 0.8).abs() < 1e-5 && (rz - 0.6).abs() < 1e-5);
        // Looking straight down faces `Vector3.FORWARD`.
        let down = EmitterPose::follow([0.0; 3], [0.0, -1.0, 0.0], SNOW_OFFSET_Z);
        assert!(down.centre[0].abs() < 1e-5 && (down.centre[2] + 18.0).abs() < 1e-5);
        assert_eq!(EmitterPose::unpack(pose.packed()), pose);
    }

    #[test]
    fn history_covers_every_live_flake() {
        for lifetime in [SNOW_LIFETIME, 1.1] {
            assert!((lifetime / EMITTER_STEP).ceil() as usize + 1 < EMITTER_HISTORY);
        }
    }

    #[test]
    fn stationary_history_keeps_every_flake_in_the_current_box() {
        let pose = flying(4.0);
        let mut history = EmitterHistory::default();
        run_frames(&mut history, 3.0, 20.0, |_| pose, |history, _| {
            for i in 0..=120 {
                assert_eq!(history.pose_at(i as f32 * 0.1), pose);
            }
        });
    }

    #[test]
    fn spawned_flakes_keep_their_box_while_the_camera_flies() {
        // Rest, a 20 m/s flight from 4 s to 9 s, then rest again.
        let x = |t: f32| 20.0 * (t.clamp(4.0, 9.0) - 4.0);
        let mut history = EmitterHistory::default();
        let mut seen: Vec<(f32, Option<EmitterPose>)> =
            (0..400).map(|i| ((i as f32 + 0.5) * EMITTER_STEP, None)).collect();
        run_frames(&mut history, 0.0, 14.0, |t| flying(x(t)), |history, time| {
            for (spawn, first) in &mut seen {
                let age = time - *spawn;
                if !(0.0..=SNOW_LIFETIME).contains(&age) {
                    continue;
                }
                let pose = history.pose_at(age);
                // A flake never changes box, so motion starting or
                // stopping cannot make it jump.
                assert_eq!(*first.get_or_insert(pose), pose, "spawned {spawn}");
                // Its box is where the emitter was within one step of
                // its spawn (the first frame of that step).
                let at_spawn = x(*spawn);
                assert!((pose.centre[0] - 18.0 - at_spawn).abs() <= 20.0 * EMITTER_STEP + 1e-3);
            }
        });
        // At 9 s, a 4 s old flake fell from a box 80 m behind the camera.
        let mut mid = EmitterHistory::default();
        run_frames(&mut mid, 0.0, 9.0, |t| flying(x(t)), |_, _| {});
        let behind = mid.pose_at(4.0).centre[0];
        assert!((flying(x(9.0)).centre[0] - behind - 80.0).abs() < 1.0);
    }

    #[test]
    fn clock_reset_gaps_and_restarts_prewarm_at_the_current_pose() {
        let moving = |t: f32| flying(10.0 * t);
        let all_at = |history: &EmitterHistory, pose: EmitterPose| {
            (0..=120).all(|i| history.pose_at(i as f32 * 0.1) == pose)
        };
        let mut history = EmitterHistory::default();
        run_frames(&mut history, 0.0, 8.0, moving, |_, _| {});
        assert!(!all_at(&history, moving(8.0)));

        history.record(1.0, flying(-3.0));
        assert!(all_at(&history, flying(-3.0)), "clock ran backwards");

        run_frames(&mut history, 1.0, 5.0, moving, |_, _| {});
        history.record(5.0 + (EMITTER_HISTORY + 8) as f32 * EMITTER_STEP, flying(7.0));
        assert!(all_at(&history, flying(7.0)), "gap longer than the history");

        history.record(f32::NAN, flying(8.0));
        assert!(all_at(&history, flying(8.0)), "a non-finite clock reads as 0");

        run_frames(&mut history, 0.0, 4.0, moving, |_, _| {});
        history.invalidate();
        history.record(4.5, flying(9.0));
        assert!(all_at(&history, flying(9.0)), "weather restarted");

        let fresh = EmitterHistory::prewarmed(2.0, flying(1.0));
        assert!(all_at(&fresh, flying(1.0)));
    }

    #[test]
    fn a_frame_writes_only_the_steps_that_elapsed() {
        let mut history = EmitterHistory::prewarmed(10.0, flying(0.0));
        history.record(10.0 + 2.5 * EMITTER_STEP, flying(5.0));
        let changed = history.samples().iter().filter(|s| **s == flying(5.0).packed()).count();
        assert!((2..=3).contains(&changed), "{changed} slots");
        // A paused clock records nothing new.
        history.record(10.0 + 2.5 * EMITTER_STEP, flying(9.0));
        assert!(!history.samples().contains(&flying(9.0).packed()));
    }
}
