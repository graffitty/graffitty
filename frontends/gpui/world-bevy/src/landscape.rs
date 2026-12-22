//! Decode and upload a material at a time, sharing the scene's baked lighting.
use graffitty_world_core::visibility::{Clusters, Terrain, View as Visibility};
use anyhow::{Result, ensure};
use graffitty_world_core::landscape::{self, Light};
use std::{io::Read, sync::Arc};
use wgpu::{self as w, util::DeviceExt};

mod cache;
mod compression;

pub struct Part {
    image: image::RgbaImage,
    vertices: Vec<u8>,
    indices: Vec<u8>,
    light: Option<Arc<Light>>,
    emission: Option<image::RgbaImage>,
    strength: f32,
    /// Levels 1.. of `image` and `emission`, built off the render thread.
    mips: Mips,
    clusters: Clusters,
}

/// Mip levels below level 0. `upload` rebuilds a chain whose sizes no
/// longer match its image, so a part built without them still draws
/// correctly. Code that replaces an image must call `build_mips` again.
#[derive(Default)]
struct Mips {
    diffuse_blocks: Option<compression::Packed>,
    emission_blocks: Option<compression::Packed>,
    image: Vec<image::RgbaImage>,
    emission: Vec<image::RgbaImage>,
}

/// Levels 1.. of `image`, down to 1x1.
fn mip_chain(image: &image::RgbaImage) -> Vec<image::RgbaImage> {
    let (width, height) = image.dimensions();
    let mut chain: Vec<image::RgbaImage> = Vec::new();
    for _ in 1..material_mip_levels(width, height) {
        let next = next_mip(chain.last().unwrap_or(image));
        chain.push(next);
    }
    chain
}

/// True when `chain` has the sizes of levels 1.. of `image`.
fn chain_matches(image: &image::RgbaImage, chain: &[image::RgbaImage]) -> bool {
    let (width, height) = image.dimensions();
    chain.len() + 1 == material_mip_levels(width, height) as usize
        && chain
            .iter()
            .enumerate()
            .all(|(i, mip)| mip.dimensions() == ((width >> (i + 1)).max(1), (height >> (i + 1)).max(1)))
}

/// Largest diffuse or emission texture dimension accepted by `decode` and the texture cache.
pub const MAX_MATERIAL_DIMENSION: u32 = 8192;

fn decode(data: Vec<u8>) -> Result<image::RgbaImage> {
    let mut decoder = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_MATERIAL_DIMENSION);
    limits.max_image_height = Some(MAX_MATERIAL_DIMENSION);
    decoder.limits(limits);
    Ok(decoder.decode()?.into_rgba8())
}

/// Mip levels `Landscape::upload` allocates for diffuse and emission textures:
/// the full chain down to 1x1, as Godot imports them (`mipmaps/generate=true`).
fn material_mip_levels(width: u32, height: u32) -> u32 {
    32 - width.max(height).max(1).leading_zeros()
}

/// One level of Godot's `Image::generate_mipmaps` for RGBA8: a 2x2 box
/// average of the stored bytes, `(a + b + c + d + 2) >> 2`, to
/// `max(side >> 1, 1)`. An odd last row or column is dropped, and a
/// one-texel edge averages with itself (`_generate_po2_mipmap`).
fn next_mip(image: &image::RgbaImage) -> image::RgbaImage {
    let (width, height) = image.dimensions();
    let (dst_w, dst_h) = ((width >> 1).max(1), (height >> 1).max(1));
    let right = u32::from(width > 1);
    let down = u32::from(height > 1);
    image::RgbaImage::from_fn(dst_w, dst_h, |x, y| {
        let (sx, sy) = (x * 2 * right, y * 2 * down);
        let texels = [
            image.get_pixel(sx, sy).0,
            image.get_pixel(sx + right, sy).0,
            image.get_pixel(sx, sy + down).0,
            image.get_pixel(sx + right, sy + down).0,
        ];
        image::Rgba(std::array::from_fn(|c| {
            ((texels.iter().map(|t| u16::from(t[c])).sum::<u16>() + 2) >> 2) as u8
        }))
    })
}

/// Mip levels `Landscape::upload` allocates for the light atlas.
const LIGHT_MIP_LEVELS: u32 = 1;

/// Bytes of a `width x height` texture at `texel` bytes per texel over `levels` mips.
fn texture_bytes(width: u32, height: u32, texel: u64, levels: u32) -> u64 {
    (0..levels)
        .map(|level| {
            let w = u64::from((width >> level).max(1));
            let h = u64::from((height >> level).max(1));
            w * h * texel
        })
        .sum()
}

/// `(width, height)` scaled so the longer side is `side`, keeping aspect, or `None` when it fits.
fn limited_size(width: u32, height: u32, side: u32) -> Option<(u32, u32)> {
    let side = side.max(1);
    let long = width.max(height);
    if long <= side {
        return None;
    }
    let scale = |edge: u32| {
        ((u64::from(edge) * u64::from(side) + u64::from(long) / 2) / u64::from(long)).max(1) as u32
    };
    Some((scale(width), scale(height)))
}

/// Like [`limited_size`], but when a downsampled image has both sides `>= 4`,
/// rounds each side down to a 4-texel block multiple so BC/ETC2 compression can
/// pack it without upscaling or padding.
fn limited_size_for_blocks(width: u32, height: u32, side: u32) -> Option<(u32, u32)> {
    let (w, h) = limited_size(width, height, side)?;
    if w >= 4 && h >= 4 {
        Some((w & !3, h & !3))
    } else {
        Some((w, h))
    }
}

fn limit_image(image: &mut image::RgbaImage, side: u32) {
    if let Some((width, height)) = limited_size(image.width(), image.height(), side) {
        *image =
            image::imageops::resize(image, width, height, image::imageops::FilterType::Triangle);
    }
}

fn limit_image_for_blocks(image: &mut image::RgbaImage, side: u32) {
    if let Some((width, height)) = limited_size_for_blocks(image.width(), image.height(), side) {
        *image =
            image::imageops::resize(image, width, height, image::imageops::FilterType::Triangle);
    }
}

impl Part {
    /// Estimated GPU bytes once uploaded: vertex and index buffers, diffuse,
    /// emission when a light atlas makes it drawable, and, with `include_atlas`,
    /// the light atlas. Parts share one atlas (`Arc<Light>`); count it once.
    pub fn resident_bytes(&self, include_atlas: bool) -> u64 {
        let buffers = (self.vertices.len() + self.indices.len()) as u64;
        let material = |image: &image::RgbaImage| {
            let (width, height) = image.dimensions();
            texture_bytes(width, height, 4, material_mip_levels(width, height))
        };
        let diffuse = self.mips.diffuse_blocks.as_ref()
            .map_or_else(|| material(&self.image), |packed| packed.bytes.len() as u64);
        let (emission, light) = match &self.light {
            Some(light) => (
                self.mips.emission_blocks.as_ref().map_or_else(
                    || self.emission.as_ref().map_or(0, material),
                    |packed| packed.bytes.len() as u64,
                ),
                if include_atlas {
                    texture_bytes(light.width, light.height, 8, LIGHT_MIP_LEVELS)
                } else {
                    0
                },
            ),
            None => (0, 0),
        };
        buffers + diffuse + emission + light
    }

    /// Downsamples diffuse and emission so neither side exceeds `side`,
    /// keeping each image's aspect. Images that already fit stay untouched.
    #[cfg(test)]
    fn limit_material_size(&mut self, side: u32) {
        limit_image(&mut self.image, side);
        if let Some(emission) = self.emission.as_mut() {
            limit_image(emission, side);
        }
        self.build_mips();
    }

    /// Builds the mip chains `upload` needs, on the caller's thread.
    /// Chains that already match their image are kept.
    #[cfg(test)]
    fn build_mips(&mut self) {
        self.mips.diffuse_blocks = None;
        self.mips.emission_blocks = None;
        if !chain_matches(&self.image, &self.mips.image) {
            self.mips.image = mip_chain(&self.image);
        }
        match &self.emission {
            Some(emission) if !chain_matches(emission, &self.mips.emission) => {
                self.mips.emission = mip_chain(emission);
            }
            Some(_) => {}
            None => self.mips.emission.clear(),
        }
    }
}

pub fn stream(r: impl Read, send: impl FnMut(Part) -> Result<()>) -> Result<()> {
    stream_sized(r, None, send)
}

/// Resize before generating mipmaps. Build visibility bounds on the same worker.
pub fn stream_sized(r: impl Read, side: Option<u32>, send: impl FnMut(Part) -> Result<()>) -> Result<()> {
    stream_for_device(r, side, w::Features::empty(), None, send)
}

/// Cache compressed mip chains by source content, size limit and GPU format.
/// The caller runs this on the loader thread and uploads on the same device.
pub fn stream_for_device(
    r: impl Read, side: Option<u32>, features: w::Features, dir: Option<&std::path::Path>,
    mut send: impl FnMut(Part) -> Result<()>,
) -> Result<()> {
    let result = landscape::stream(r, |part| {
        let mut mips = Mips::default();
        let image = compression::prepare(part.diffuse, side, features, dir, &mut mips.image, &mut mips.diffuse_blocks)?;
        let emission = part.emission.map(|data| {
            compression::prepare(data, side, features, dir, &mut mips.emission, &mut mips.emission_blocks)
        }).transpose()?;
        let clusters = Clusters::build(&part.vertices, &part.indices);
        send(Part {
            image, emission, mips, clusters,
            vertices: part.vertices,
            indices: part.indices,
            light: part.light,
            strength: part.strength,
        })
    });
    if let Some(dir) = dir {
        cache::trim(dir);
    }
    result
}

const SHADER: &str = r#"
struct Params {
    exposure: f32,
    white: f32,
    emission: f32,
    flags: u32,
}

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv0: vec2f,
    @location(1) uv1: vec2f,
}

@group(0) @binding(0) var<uniform> vp: mat4x4f;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var diffuse_tex: texture_2d<f32>;
@group(0) @binding(3) var emission_tex: texture_2d<f32>;
@group(0) @binding(4) var light_tex: texture_2d<f32>;
@group(0) @binding(5) var repeat_smp: sampler;
@group(0) @binding(6) var light_smp: sampler;

fn hable(x: vec3f) -> vec3f {
    let a = 0.22;
    let b = 0.30;
    let c = 0.10;
    let d = 0.20;
    let e = 0.01;
    let f = 0.30;
    return ((x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f)) - e / f;
}

fn linear_to_srgb_channel(c: f32) -> f32 {
    let x = clamp(c, 0.0, 1.0);
    if x <= 0.0031308 {
        return x * 12.92;
    }
    return 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

fn linear_to_srgb(rgb: vec3f) -> vec3f {
    return vec3f(
        linear_to_srgb_channel(rgb.r),
        linear_to_srgb_channel(rgb.g),
        linear_to_srgb_channel(rgb.b),
    );
}

@vertex fn vs(@location(0) p: vec3f, @location(1) uv0: vec2f, @location(2) uv1: vec2f) -> V {
    return V(vp * vec4f(p, 1.0), uv0, uv1);
}

@fragment fn fs(v: V) -> @location(0) vec4f {
    let base = textureSample(diffuse_tex, repeat_smp, v.uv0);
    if (params.flags & 8u) != 0u {
        // Baked Snowy Hill: the exporter's atlas holds the whole lighting, already
        // in display units (exposure 1, alpha 0). No grading, no tonemap.
        let baked = textureSampleLevel(light_tex, light_smp, v.uv1, 0.0);
        if base.a < 0.5 { discard; }
        let mapped = clamp(base.rgb * baked.rgb * params.exposure, vec3f(0.0), vec3f(1.0));
        return vec4f(select(mapped, linear_to_srgb(mapped), (params.flags & 2u) != 0u), 1.0);
    }
    if (params.flags & 1u) == 0u {
        if base.a < 0.5 { discard; }
        return vec4f(base.rgb, 1.0);
    }
    let light_sample = textureSample(light_tex, light_smp, v.uv1);
    var emit_sample = vec3f(0.0);
    if (params.flags & 4u) != 0u {
        emit_sample = textureSample(emission_tex, repeat_smp, v.uv0).rgb;
    }
    if base.a < 0.5 { discard; }
    // Match bistro-world/tools/baked_light.gdshader night display grading.
    var lighting = max(light_sample.rgb, vec3f(0.0));
    let luminance = dot(lighting, vec3f(0.2126, 0.7152, 0.0722));
    lighting += vec3f(0.45, 0.65, 1.0) * light_sample.a * exp(-luminance / 0.25);
    let emitted = emit_sample * params.emission * 0.1;
    let radiance = base.rgb * lighting + emitted;
    // Match Godot's filmic tonemapper: Hable with 2.0 exposure bias on both input and white.
    let exposure_bias = 2.0;
    let white_scale = max(hable(vec3f(params.white * exposure_bias)).x, 1e-6);
    let mapped = clamp(
        hable(radiance * params.exposure * exposure_bias) / white_scale,
        vec3f(0.0),
        vec3f(1.0),
    );
    let rgb = select(mapped, linear_to_srgb(mapped), (params.flags & 2u) != 0u);
    return vec4f(rgb, 1.0);
}
"#;

const FLAG_LIT: u32 = 1;
const FLAG_ENCODE_SRGB: u32 = 2;
const FLAG_EMISSION: u32 = 4;
/// Baked Snowy Hill: `base * light * exposure`, clamped, from the material's atlas.
const FLAG_BAKED: u32 = 8;

/// Limit each staging allocation. The render thread must never wait for the GPU.
const LIGHT_ATLAS_STAGE_BYTES: usize = 8 * 1024 * 1024;

fn light_atlas_strip_rows(row_bytes: u32, height: u32, max_stage_bytes: usize) -> u32 {
    if row_bytes == 0 || height == 0 {
        return 0;
    }
    let rows = (max_stage_bytes / row_bytes as usize).max(1);
    height.min(u32::try_from(rows).unwrap_or(u32::MAX))
}

fn upload_light_atlas_strips(
    device: &w::Device,
    queue: &w::Queue,
    tex: &w::Texture,
    light: &Light,
    row_bytes: u32,
    max_stage_bytes: usize,
) {
    let strip_rows = light_atlas_strip_rows(row_bytes, light.height, max_stage_bytes);
    if strip_rows >= light.height {
        queue.write_texture(
            tex.as_image_copy(),
            &light.pixels,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: None,
            },
            w::Extent3d {
                width: light.width,
                height: light.height,
                depth_or_array_layers: 1,
            },
        );
        return;
    }
    let mut y = 0u32;
    while y < light.height {
        let rows = strip_rows.min(light.height - y);
        let start = y as usize * row_bytes as usize;
        let end = start + rows as usize * row_bytes as usize;
        let mut dst = tex.as_image_copy();
        dst.origin.y = y;
        queue.write_texture(
            dst,
            &light.pixels[start..end],
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row_bytes),
                rows_per_image: None,
            },
            w::Extent3d {
                width: light.width,
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([]);
        let _ = device.poll(w::PollType::Poll);
        y += rows;
    }
}

/// 4x MSAA matches Godot's Bistro and Snowy Hill scenery viewports (`Viewport.MSAA_4X`).
const LIT_MSAA_SAMPLES: u32 = 4;

/// Maximum combined 4x MSAA color + depth attachment memory before falling back
/// to single-sample rendering (covers up to 4K Rgba8 + Depth24Plus on desktop).
const MAX_MSAA_BYTES: u64 = if cfg!(any(target_os = "ios", target_os = "android")) {
    64 * 1024 * 1024
} else {
    256 * 1024 * 1024
};

fn msaa_attachment_bytes(format: w::TextureFormat, size: w::Extent3d, samples: u32) -> Option<u64> {
    if size.width == 0 || size.height == 0 || samples <= 1 {
        return None;
    }
    let color_bytes = u64::from(format.block_copy_size(None)?);
    // Depth24Plus occupies 4 bytes per sample in hardware.
    let per_sample = color_bytes.checked_add(4)?;
    u64::from(size.width)
        .checked_mul(u64::from(size.height))?
        .checked_mul(per_sample)?
        .checked_mul(u64::from(samples))
}

fn supports_lit_msaa(
    format: w::TextureFormat,
    size: w::Extent3d,
    target_samples: u32,
    features: w::Features,
    limits: &w::Limits,
    max_bytes: u64,
) -> bool {
    if target_samples != 1
        || size.width == 0
        || size.height == 0
        || size.width.max(size.height) > limits.max_texture_dimension_2d
    {
        return false;
    }
    if format
        .target_pixel_byte_cost()
        .is_none_or(|cost| cost > limits.max_color_attachment_bytes_per_sample)
    {
        return false;
    }
    let Some(bytes) = msaa_attachment_bytes(format, size, LIT_MSAA_SAMPLES) else {
        return false;
    };
    if bytes > max_bytes {
        return false;
    }
    let color = format.guaranteed_format_features(features);
    let depth = w::TextureFormat::Depth24Plus.guaranteed_format_features(features);
    color
        .allowed_usages
        .contains(w::TextureUsages::RENDER_ATTACHMENT)
        && color.flags.contains(
            w::TextureFormatFeatureFlags::MULTISAMPLE_X4
                | w::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE,
        )
        && depth
            .allowed_usages
            .contains(w::TextureUsages::RENDER_ATTACHMENT)
        && depth
            .flags
            .contains(w::TextureFormatFeatureFlags::MULTISAMPLE_X4)
}

fn srgb_to_linear_channel(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_channel(v: f64) -> f64 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Godot 4.8 `tonemap_filmic`: Hable with a 2.0 exposure bias on the input
/// and on `white` (`tonemap.glsl`), as the lit shader applies it.
fn godot_filmic(x: f64, white: f64) -> f64 {
    let hable = |x: f64| {
        let (a, b, c, d, e, f) = (0.22, 0.30, 0.10, 0.20, 0.01, 0.30);
        (x * (a * x + c * b) + d * e) / (x * (a * x + b) + d * f) - e / f
    };
    hable(x * 2.0) / hable(white * 2.0)
}

/// Godot's `ENV_BG_COLOR` clear energy under physical light units: the
/// Environment's `background_intensity` (default 30000 nits) times the
/// camera's exposure normalization, `multiplier / (A^2 * S * 100 / ISO * 1.2)`
/// (`render_forward_clustered.cpp`, `CameraAttributesPhysical`). Graffitty's
/// camera is f/16, 1/125 s, ISO 100 (`TerminalWorld.gd`).
fn godot_background_energy(intensity: f64, multiplier: f64) -> f64 {
    let (aperture, shutter, iso) = (16.0_f64, 125.0, 100.0);
    intensity * multiplier / (aperture * aperture * shutter * (100.0 / iso) * 1.2)
}

/// Linear display colour to a clear value for the target's encoding.
fn clear_for_target(rgb: [f64; 3], srgb_target: bool) -> w::Color {
    let [r, g, b] = if srgb_target { rgb } else { rgb.map(linear_to_srgb_channel) };
    w::Color { r, g, b, a: 1. }
}

fn hill_clear_color(srgb_target: bool) -> w::Color {
    // Match Godot SnowyHillWorld.gd:197-198:
    // `env.background_color = F_SKY / tonemap_exposure` is assigned without `_lin()`,
    // so Godot decodes it as sRGB. Snowy Hill keeps the 30000-nit default
    // `background_intensity` and exposure multiplier 1, then the linear tone
    // mapper applies `tonemap_exposure = 2^(-1.8)`: about sRGB (2, 2, 2).
    let tm_exp = 2.0f64.powf(-1.8);
    let energy = godot_background_energy(30000.0, 1.0);
    let display = |c: f64| srgb_to_linear_channel(c / tm_exp) * energy * tm_exp;
    clear_for_target([0.0088, 0.0087, 0.0099].map(display), srgb_target)
}

fn lit_clear_color(srgb_target: bool) -> w::Color {
    // Godot BistroBaked.gd night sky background (#080d18). Bistro sets
    // `background_intensity = 1.0` and an exposure multiplier that cancels
    // the normalization, so the energy is 1. Godot then tone maps it with
    // FILMIC at the default white 1.0: about sRGB (9, 15, 28).
    // `F_APERTURE^2 * F_SHUTTER * (100 / F_ISO) * 1.2` at ISO 100.
    let multiplier = 16.0 * 16.0 * 125.0 * 1.2;
    let energy = godot_background_energy(1.0, multiplier);
    let display = |c: f64| godot_filmic(srgb_to_linear_channel(c / 255.0) * energy, 1.0);
    clear_for_target([8.0, 13.0, 24.0].map(display), srgb_target)
}

struct CachedLight {
    key: std::sync::Weak<Light>,
    view: w::TextureView,
    staged: bool,
}

struct Attachments {
    size: w::Extent3d,
    format: w::TextureFormat,
    samples: u32,
    color: Option<w::TextureView>,
    depth: w::TextureView,
}

struct Previous {
    target: w::Texture,
    vp: [f32; 16],
    batches: usize,
    samples: u32,
}

struct Batch {
    clusters: Clusters,
    zone: Option<Arc<str>>,
    bytes: u64,
    lit: bool,
    vb: w::Buffer,
    ib: w::Buffer,
    n: u32,
    group: w::BindGroup,
}
struct DepthPass {
    pipeline: w::RenderPipeline,
    bind_group: w::BindGroup,
    size: w::Extent3d,
    view: Option<w::TextureView>,
    last: Option<([f32; 16], u64)>,
}

const DEPTH_SHADER: &str = r#"
@group(0) @binding(0) var<uniform> vp: mat4x4<f32>;

@vertex fn vs_depth(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    return vp * vec4<f32>(p, 1.0);
}
"#;

pub struct Landscape {
    shader: w::ShaderModule,
    pipeline_layout: w::PipelineLayout,
    pipeline: w::RenderPipeline,
    msaa_pipeline: Option<w::RenderPipeline>,
    bind_group_layout: w::BindGroupLayout,
    repeat_sampler: w::Sampler,
    light_sampler: w::Sampler,
    camera: w::Buffer,
    /// Snowy Hill's baked lighting and clear; see [`Self::set_baked_lighting`].
    baked: bool,
    attachments: Option<Attachments>,
    depth_pass: Option<DepthPass>,
    generation: u64,
    fallback_emission: w::TextureView,
    fallback_light: w::TextureView,
    light_atlas: Option<CachedLight>,
    has_light_atlas: bool,
    light_stage_bytes: usize,
    batches: Vec<Batch>,
    staged: Vec<Batch>,
    terrain: Terrain,
    eye: Option<[f32;3]>,
    format: w::TextureFormat,
    srgb: bool,
    max_msaa_bytes: u64,
    msaa_eligible: bool,
    previous: Option<Previous>,
}
impl Landscape {
    pub fn new(device: &w::Device, target: &w::Texture) -> Self {
        Self::with_msaa_budget(device, target, MAX_MSAA_BYTES)
    }

    /// Create a landscape renderer with an explicit byte budget for 4x MSAA
    /// color + depth attachments on lit worlds. Pass `0` to force single-sample
    /// rendering on constrained devices.
    pub fn with_msaa_budget(device: &w::Device, target: &w::Texture, max_msaa_bytes: u64) -> Self {
        let shader = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("landscape"),
            source: w::ShaderSource::Wgsl(SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("landscape bind group layout"),
            entries: &[
                w::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: w::ShaderStages::VERTEX,
                    ty: w::BindingType::Buffer {
                        ty: w::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: w::BufferSize::new(64),
                    },
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Buffer {
                        ty: w::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: w::BufferSize::new(16),
                    },
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Float { filterable: true },
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Float { filterable: true },
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Float { filterable: true },
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                    count: None,
                },
                w::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: w::ShaderStages::FRAGMENT,
                    ty: w::BindingType::Sampler(w::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("landscape pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let format = target.format();
        let pipeline = Self::create_pipeline(device, &shader, &pipeline_layout, format, 1);
        let camera = device.create_buffer(&w::BufferDescriptor {
            label: None,
            size: 64,
            usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Godot samples Snowy Hill and Bistro materials with trilinear anisotropic
        // filtering (`TEXTURE_FILTER_LINEAR_WITH_MIPMAPS_ANISOTROPIC`,
        // `filter_linear_mipmap_anisotropic`) at the project's 16x level
        // (`anisotropic_filtering_level=4`). wgpu drops anisotropy to 1x on
        // devices without it.
        let repeat_sampler = device.create_sampler(&w::SamplerDescriptor {
            address_mode_u: w::AddressMode::Repeat,
            address_mode_v: w::AddressMode::Repeat,
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            mipmap_filter: w::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let light_sampler = device.create_sampler(&w::SamplerDescriptor {
            address_mode_u: w::AddressMode::ClampToEdge,
            address_mode_v: w::AddressMode::ClampToEdge,
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let one_by_one = |label, format| {
            device
                .create_texture(&w::TextureDescriptor {
                    label: Some(label),
                    size: w::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format,
                    usage: w::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let fallback_emission =
            one_by_one("world fallback emission", w::TextureFormat::Rgba8UnormSrgb);
        let fallback_light = one_by_one("world fallback light", w::TextureFormat::Rgba16Float);
        let msaa_eligible = supports_lit_msaa(
            format,
            target.size(),
            target.sample_count(),
            device.features(),
            &device.limits(),
            max_msaa_bytes,
        );
        Self {
            shader,
            pipeline_layout,
            pipeline,
            msaa_pipeline: None,
            bind_group_layout,
            repeat_sampler,
            light_sampler,
            camera,
            baked: false,
            attachments: None,
            depth_pass: None,
            generation: 0,
            fallback_emission,
            fallback_light,
            light_atlas: None,
            has_light_atlas: false,
            light_stage_bytes: LIGHT_ATLAS_STAGE_BYTES,
            batches: vec![],
            staged: vec![],
            terrain: Terrain::default(),
            eye: None,
            format,
            srgb: format.is_srgb(),
            max_msaa_bytes,
            msaa_eligible,
            previous: None,
        }
    }

    /// Draw Snowy Hill from its baked light atlas. Call before
    /// [`Self::upload`]. Every Snowy Hill material then needs a [`Light`]: its
    /// RGBA16Float atlas on UV1 holds the final lighting (exposure 1, alpha
    /// 0), and the fragment is `clamp(base * light * exposure, 0, 1)` over
    /// the Snowy Hill sky clear. A material without one fails to upload.
    pub fn set_baked_lighting(&mut self) {
        self.baked = true;
    }

    #[cfg(test)]
    fn with_light_stage_bytes(mut self, bytes: usize) -> Self {
        self.light_stage_bytes = bytes;
        self
    }

    /// Sample count used for the currently loaded landscape (`4` for eligible
    /// baked scenes, Bistro or Snowy Hill; `1` for unlit scenes or
    /// constrained/oversized fallbacks).
    pub fn sample_count(&self) -> u32 {
        if self.has_light_atlas && self.msaa_eligible {
            LIT_MSAA_SAMPLES
        } else {
            1
        }
    }

    fn create_pipeline(
        device: &w::Device,
        shader: &w::ShaderModule,
        layout: &w::PipelineLayout,
        format: w::TextureFormat,
        sample_count: u32,
    ) -> w::RenderPipeline {
        device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some(if sample_count > 1 {
                "textured landscape msaa"
            } else {
                "textured landscape"
            }),
            layout: Some(layout),
            vertex: w::VertexState {
                module: shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(w::VertexBufferLayout {
                    array_stride: u64::from(landscape::VERTEX_BYTES),
                    step_mode: w::VertexStepMode::Vertex,
                    attributes: &w::vertex_attr_array![0=>Float32x3,1=>Float32x2,2=>Float32x2],
                })],
            },
            fragment: Some(w::FragmentState {
                module: shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            multisample: w::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
            depth_stencil: Some(w::DepthStencilState {
                format: w::TextureFormat::Depth24Plus,
                depth_write_enabled: Some(true),
                depth_compare: Some(w::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
        })
    }

    fn active_samples(&mut self, device: &w::Device, target: &w::Texture) -> u32 {
        self.msaa_eligible = target.format() == self.format
            && supports_lit_msaa(
                target.format(),
                target.size(),
                target.sample_count(),
                device.features(),
                &device.limits(),
                self.max_msaa_bytes,
            );
        self.sample_count()
    }

    fn ensure_attachments(
        &mut self,
        device: &w::Device,
        target: &w::Texture,
        samples: u32,
    ) -> bool {
        let size = target.size();
        let format = target.format();
        if samples == 1 {
            self.release_depth_pass();
        }
        let reuse = self
            .attachments
            .as_ref()
            .is_some_and(|a| a.size == size && a.format == format && a.samples == samples);
        if reuse {
            return false;
        }
        let color = (samples > 1).then(|| {
            device
                .create_texture(&w::TextureDescriptor {
                    label: Some("landscape msaa color"),
                    size,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: w::TextureDimension::D2,
                    format,
                    usage: w::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        });
        let depth = device
            .create_texture(&w::TextureDescriptor {
                label: Some(if samples > 1 {
                    "landscape msaa depth"
                } else {
                    "landscape depth"
                }),
                size,
                mip_level_count: 1,
                sample_count: samples,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Depth24Plus,
                usage: if samples > 1 {
                    w::TextureUsages::RENDER_ATTACHMENT
                } else {
                    w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::TEXTURE_BINDING
                },
                view_formats: &[],
            })
            .create_view(&Default::default());
        self.attachments = Some(Attachments {
            size,
            format,
            samples,
            color,
            depth,
        });
        true
    }

    fn upload_material(
        device: &w::Device,
        queue: &w::Queue,
        label: &'static str,
        image: &image::RgbaImage,
        mips: &[image::RgbaImage],
        packed: Option<&compression::Packed>,
        format: w::TextureFormat,
        limit: u32,
    ) -> Result<w::TextureView> {
        let (width, height) = packed.map_or_else(|| image.dimensions(), |p| p.size);
        ensure!(
            width > 0 && height > 0 && width.max(height) <= limit,
            "world texture exceeds GPU limit"
        );
        let size = w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let levels = material_mip_levels(width, height);
        let mut desc = w::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
        };
        if let Some(blocks) = packed {
            ensure!(device.features().contains(blocks.format.required_features()), "texture device changed");
            desc.format = if format.is_srgb() {
                blocks.format.add_srgb_suffix()
            } else {
                blocks.format
            };
            let tex = device.create_texture_with_data(
                queue, &desc, w::util::TextureDataOrder::LayerMajor, &blocks.bytes,
            );
            return Ok(tex.create_view(&Default::default()));
        }
        let tex = device.create_texture(&desc);
        let write = |level: u32, mip: &image::RgbaImage| {
            queue.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level,
                    origin: w::Origin3d::ZERO,
                    aspect: w::TextureAspect::All,
                },
                mip,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mip.width() * 4),
                    rows_per_image: None,
                },
                w::Extent3d {
                    width: mip.width(),
                    height: mip.height(),
                    depth_or_array_layers: 1,
                },
            );
        };
        write(0, image);
        // Parts from `stream` arrive with their chain; build any other here.
        let built;
        let mips: &[image::RgbaImage] = if chain_matches(image, mips) {
            mips
        } else {
            built = mip_chain(image);
            &built
        };
        for (level, mip) in (1..).zip(mips) {
            write(level, mip);
        }
        Ok(tex.create_view(&Default::default()))
    }

    /// Drop the light-atlas upload cache once its source `Arc<Light>` is gone.
    /// Existing batches keep their own bind-group views; keeping an expired
    /// cache entry only pins unloaded or discarded atlases in GPU memory.
    fn prune_expired_light_atlas(&mut self) {
        if self
            .light_atlas
            .as_ref()
            .is_some_and(|cached| cached.key.strong_count() == 0)
        {
            self.light_atlas = None;
        }
    }

    fn ensure_light_atlas(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        light: &Arc<Light>,
        limit: u32,
        staged: bool,
    ) -> Result<()> {
        if let Some(cached) = self.light_atlas.as_mut()
            && cached.key.strong_count() > 0
            && std::ptr::eq(cached.key.as_ptr(), Arc::as_ptr(light))
        {
            if !staged {
                cached.staged = false;
            }
            return Ok(());
        }
        ensure!(
            light.width > 0 && light.height > 0 && light.width.max(light.height) <= limit,
            "world lightmap exceeds GPU limit"
        );
        let row_bytes = light
            .width
            .checked_mul(8)
            .ok_or_else(|| anyhow::anyhow!("world lightmap size overflow"))?;
        let expected = (row_bytes as usize)
            .checked_mul(light.height as usize)
            .ok_or_else(|| anyhow::anyhow!("world lightmap size overflow"))?;
        ensure!(
            light.pixels.len() == expected,
            "world lightmap byte count mismatch"
        );
        self.light_atlas = None;
        let size = w::Extent3d {
            width: light.width,
            height: light.height,
            depth_or_array_layers: 1,
        };
        let tex = device.create_texture(&w::TextureDescriptor {
            label: Some("world lightmap"),
            size,
            mip_level_count: LIGHT_MIP_LEVELS,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba16Float,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        upload_light_atlas_strips(
            device,
            queue,
            &tex,
            light,
            row_bytes,
            self.light_stage_bytes,
        );
        self.light_atlas = Some(CachedLight {
            key: Arc::downgrade(light),
            view: tex.create_view(&Default::default()),
            staged,
        });
        Ok(())
    }

    fn upload_part(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        part: Part,
        staged: bool,
    ) -> Result<Batch> {
        ensure!(
            !self.baked || part.light.is_some(),
            "baked Snowy Hill material has no light atlas"
        );
        let limit = device.limits().max_texture_dimension_2d;
        let (exposure, white, light) = match &part.light {
            Some(light) => {
                self.ensure_light_atlas(device, queue, light, limit, staged)?;
                (light.exposure, light.white, true)
            }
            None => {
                if !staged {
                    self.light_atlas = None;
                }
                (1.0, 6.0, false)
            }
        };
        let baked = self.baked;
        // Bistro's night grading and emission apply to its own atlas only.
        let lit = light && !baked;
        // Lit and Snowy Hill materials decode diffuse in hardware before lighting;
        // unlit materials match the target's transfer function directly.
        let diffuse_format = if lit || baked || self.srgb {
            w::TextureFormat::Rgba8UnormSrgb
        } else {
            w::TextureFormat::Rgba8Unorm
        };
        let diffuse_view = Self::upload_material(
            device,
            queue,
            "world diffuse",
            &part.image,
            &part.mips.image,
            part.mips.diffuse_blocks.as_ref(),
            diffuse_format,
            limit,
        )?;
        let emission_view = match (&part.emission, lit) {
            (Some(emission), true) => Some(Self::upload_material(
                device,
                queue,
                "world emission",
                emission,
                &part.mips.emission,
                part.mips.emission_blocks.as_ref(),
                w::TextureFormat::Rgba8UnormSrgb,
                limit,
            )?),
            _ => None,
        };
        let has_emission = emission_view.is_some() && part.strength > 0.0;
        let mut flags = 0u32;
        if lit {
            flags |= FLAG_LIT;
            if !self.srgb {
                flags |= FLAG_ENCODE_SRGB;
            }
        } else if baked {
            flags |= FLAG_BAKED;
            if !self.srgb {
                flags |= FLAG_ENCODE_SRGB;
            }
        }
        if has_emission {
            flags |= FLAG_EMISSION;
        }
        let params_words = [
            exposure.to_bits(),
            white.to_bits(),
            if has_emission { part.strength } else { 0.0 }.to_bits(),
            flags,
        ];
        let params = device.create_buffer_init(&w::util::BufferInitDescriptor {
            label: Some("world material params"),
            contents: bytemuck::cast_slice(&params_words),
            usage: w::BufferUsages::UNIFORM,
        });
        let light_view = if light {
            self.light_atlas
                .as_ref()
                .map_or(&self.fallback_light, |cached| &cached.view)
        } else {
            &self.fallback_light
        };
        let group = device.create_bind_group(&w::BindGroupDescriptor {
            label: None,
            layout: &self.bind_group_layout,
            entries: &[
                w::BindGroupEntry {
                    binding: 0,
                    resource: self.camera.as_entire_binding(),
                },
                w::BindGroupEntry {
                    binding: 1,
                    resource: params.as_entire_binding(),
                },
                w::BindGroupEntry {
                    binding: 2,
                    resource: w::BindingResource::TextureView(&diffuse_view),
                },
                w::BindGroupEntry {
                    binding: 3,
                    resource: w::BindingResource::TextureView(
                        emission_view.as_ref().unwrap_or(&self.fallback_emission),
                    ),
                },
                w::BindGroupEntry {
                    binding: 4,
                    resource: w::BindingResource::TextureView(light_view),
                },
                w::BindGroupEntry {
                    binding: 5,
                    resource: w::BindingResource::Sampler(&self.repeat_sampler),
                },
                w::BindGroupEntry {
                    binding: 6,
                    resource: w::BindingResource::Sampler(&self.light_sampler),
                },
            ],
        });
        let buffer = |contents: &[u8], usage| {
            device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        Ok(Batch {
            clusters: part.clusters,
            zone: None,
            bytes: 0,
            lit: light,
            vb: buffer(&part.vertices, w::BufferUsages::VERTEX),
            ib: buffer(&part.indices, w::BufferUsages::INDEX),
            n: part.indices.len() as u32 / 4,
            group,
        })
    }

    pub fn upload(&mut self, device: &w::Device, queue: &w::Queue, part: Part) -> Result<()> {
        let batch = self.upload_part(device, queue, part, false)?;
        self.has_light_atlas = batch.lit;
        self.batches.push(batch);
        self.prune_expired_light_atlas();
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }

    pub fn set_terrain(&mut self, terrain: Terrain) {
        self.terrain = terrain;
        self.previous = None;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn set_eye(&mut self, eye: [f32;3]) {
        if self.eye != Some(eye) {
            self.eye = Some(eye);
            self.previous = None;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Keep drawing the old detail until its replacement has finished uploading.
    pub fn stage_zone(&mut self, device: &w::Device, queue: &w::Queue,
        name: Arc<str>, part: Part, bytes: u64) -> Result<()> {
        let mut batch = self.upload_part(device, queue, part, true)?;
        batch.zone = Some(name);
        batch.bytes = bytes;
        self.staged.push(batch);
        self.prune_expired_light_atlas();
        Ok(())
    }

    pub fn zone_bytes(&self) -> u64 {
        self.batches.iter().chain(&self.staged).map(|b| b.bytes).sum()
    }

    /// Drop an incomplete upload while keeping the last rendered detail.
    pub fn discard_staged_zones(&mut self) {
        self.staged.clear();
        if self
            .light_atlas
            .as_ref()
            .is_some_and(|cached| cached.staged || cached.key.strong_count() == 0)
        {
            self.light_atlas = None;
        }
    }

    pub fn publish_zones(&mut self, names: &[String]) {
        self.batches.retain(|b| b.zone.as_ref().is_none_or(|s| names.iter().any(|n| n == s.as_ref())));
        self.batches.append(&mut self.staged);
        if let Some(cached) = self.light_atlas.as_mut() {
            cached.staged = false;
        }
        self.prune_expired_light_atlas();
        if !self.batches.is_empty() {
            self.has_light_atlas = self.batches.iter().any(|b| b.lit);
        }
        self.previous = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Releases the lazily-allocated MSAA DoF depth texture while keeping the
    /// compiled depth-only pipeline ready if DoF re-enables later.
    pub fn release_depth_pass(&mut self) {
        if let Some(depth_pass) = self.depth_pass.as_mut() {
            depth_pass.view = None;
            depth_pass.last = None;
        }
    }

    /// Single-sample `Depth24Plus` view matching `target` for post-process depth
    /// of field. Reuses the main pass's depth attachment directly when
    /// single-sampled; under 4x MSAA lazily renders a cached vertex-only depth
    /// pass (GLES 3.0 safe, zero work while stationary).
    pub fn depth_view(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        target: &w::Texture,
        vp: [f32; 16],
    ) -> Option<&w::TextureView> {
        let size = target.size();
        if self
            .attachments
            .as_ref()
            .is_some_and(|a| a.samples == 1 && a.size == size)
        {
            self.release_depth_pass();
            return self.attachments.as_ref().map(|a| &a.depth);
        }
        if self.batches.is_empty() || size.width == 0 || size.height == 0 {
            return None;
        }
        let make_depth = |device: &w::Device, size: w::Extent3d| {
            device
                .create_texture(&w::TextureDescriptor {
                    label: Some("landscape dof depth"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format: w::TextureFormat::Depth24Plus,
                    usage: w::TextureUsages::RENDER_ATTACHMENT
                        | w::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let depth_pass = self.depth_pass.get_or_insert_with(|| {
            let shader = device.create_shader_module(w::ShaderModuleDescriptor {
                label: Some("landscape depth only"),
                source: w::ShaderSource::Wgsl(DEPTH_SHADER.into()),
            });
            let bgl = device.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
                label: Some("landscape depth bgl"),
                entries: &[w::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: w::ShaderStages::VERTEX,
                    ty: w::BindingType::Buffer {
                        ty: w::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: w::BufferSize::new(64),
                    },
                    count: None,
                }],
            });
            let layout = device.create_pipeline_layout(&w::PipelineLayoutDescriptor {
                label: Some("landscape depth layout"),
                bind_group_layouts: &[Some(&bgl)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some("landscape depth pipeline"),
                layout: Some(&layout),
                vertex: w::VertexState {
                    module: &shader,
                    entry_point: Some("vs_depth"),
                    compilation_options: Default::default(),
                    buffers: &[Some(w::VertexBufferLayout {
                        array_stride: u64::from(landscape::VERTEX_BYTES),
                        step_mode: w::VertexStepMode::Vertex,
                        attributes: &w::vertex_attr_array![0 => Float32x3],
                    })],
                },
                fragment: None,
                primitive: Default::default(),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
                depth_stencil: Some(w::DepthStencilState {
                    format: w::TextureFormat::Depth24Plus,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(w::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
            });
            let bind_group = device.create_bind_group(&w::BindGroupDescriptor {
                label: Some("landscape depth bg"),
                layout: &bgl,
                entries: &[w::BindGroupEntry {
                    binding: 0,
                    resource: self.camera.as_entire_binding(),
                }],
            });
            DepthPass {
                pipeline,
                bind_group,
                size,
                view: Some(make_depth(device, size)),
                last: None,
            }
        });
        if depth_pass.size != size || depth_pass.view.is_none() {
            depth_pass.size = size;
            depth_pass.view = Some(make_depth(device, size));
            depth_pass.last = None;
        }
        if depth_pass.last != Some((vp, self.generation)) {
            let depth_view = depth_pass.view.as_ref().expect("landscape dof depth");
            queue.write_buffer(&self.camera, 0, bytemuck::cast_slice(&vp));
            let mut encoder = device.create_command_encoder(&Default::default());
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("landscape depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(1.0),
                        store: w::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&depth_pass.pipeline);
            pass.set_bind_group(0, &depth_pass.bind_group, &[]);
            let view = Visibility::new(vp, self.eye, &self.terrain);
            for batch in &self.batches {
                let mut bound = false;
                batch.clusters.ranges(batch.n, &view, |range| {
                    if !bound {
                        pass.set_vertex_buffer(0, batch.vb.slice(..));
                        pass.set_index_buffer(batch.ib.slice(..), w::IndexFormat::Uint32);
                        bound = true;
                    }
                    pass.draw_indexed(range, 0, 0..1);
                });
            }
            drop(pass);
            queue.submit([encoder.finish()]);
            depth_pass.last = Some((vp, self.generation));
        }
        depth_pass.view.as_ref()
    }

    /// Incremental mode preserves accumulated samples and depth between batches
    /// and retires per-material GPU resources immediately. A new viewpoint needs
    /// a new stream in this mode.
    pub fn draw(
        &mut self,
        device: &w::Device,
        queue: &w::Queue,
        target: &w::Texture,
        vp: [f32; 16],
        incremental: bool,
    ) {
        let samples = self.active_samples(device, target);
        let recreated = self.ensure_attachments(device, target, samples);
        if samples > 1 && self.msaa_pipeline.is_none() {
            self.msaa_pipeline = Some(Self::create_pipeline(
                device,
                &self.shader,
                &self.pipeline_layout,
                self.format,
                samples,
            ));
        }
        let mut encoder = device.create_command_encoder(&Default::default());
        queue.write_buffer(&self.camera, 0, bytemuck::cast_slice(&vp));

        let target_view = target.create_view(&Default::default());
        // Reuse accumulated color/MSAA samples and depth while the camera,
        // target and sample count stay still. During a flight every retained
        // material must replay.
        let previous = (!recreated).then_some(()).and_then(|()| {
            self.previous
                .as_ref()
                .filter(|prev| prev.target == *target && prev.vp == vp && prev.samples == samples)
        });
        let keep = previous.is_some();
        let first = previous.map_or(0, |prev| prev.batches);
        let clear = if self.baked {
            hill_clear_color(self.srgb)
        } else if self.has_light_atlas {
            lit_clear_color(self.srgb)
        } else {
            w::Color {
                r: 0.45,
                g: 0.62,
                b: 0.77,
                a: 1.,
            }
        };
        let attachments = self.attachments.as_ref().expect("landscape attachments");
        let (color_view, resolve_target) = match &attachments.color {
            Some(msaa_color) => (msaa_color, Some(&target_view)),
            None => (&target_view, None),
        };
        let pipeline = if samples > 1 {
            self.msaa_pipeline
                .as_ref()
                .expect("landscape msaa pipeline")
        } else {
            &self.pipeline
        };
        let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("world"),
            color_attachments: &[Some(w::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target,
                ops: w::Operations {
                    load: if keep {
                        w::LoadOp::Load
                    } else {
                        w::LoadOp::Clear(clear)
                    },
                    store: w::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                view: &attachments.depth,
                depth_ops: Some(w::Operations {
                    load: if keep {
                        w::LoadOp::Load
                    } else {
                        w::LoadOp::Clear(1.)
                    },
                    store: w::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(pipeline);
        let view = Visibility::new(vp, self.eye, &self.terrain);
        for batch in &self.batches[first..] {
            let mut bound = false;
            batch.clusters.ranges(batch.n, &view, |range| {
                if !bound {
                    pass.set_bind_group(0, &batch.group, &[]);
                    pass.set_vertex_buffer(0, batch.vb.slice(..));
                    pass.set_index_buffer(batch.ib.slice(..), w::IndexFormat::Uint32);
                    bound = true;
                }
                pass.draw_indexed(range, 0, 0..1);
            });
        }
        drop(pass);
        queue.submit([encoder.finish()]);
        if incremental {
            self.batches.clear();
            self.generation = self.generation.wrapping_add(1);
        }
        self.prune_expired_light_atlas();
        self.previous = Some(Previous {
            target: target.clone(),
            vp,
            batches: self.batches.len(),
            samples,
        });
    }
}

#[cfg(test)]
mod lighting_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(width: u32, height: u32) -> image::RgbaImage {
        image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]))
    }

    fn sized_light(width: u32, height: u32) -> Arc<Light> {
        Arc::new(Light {
            width,
            height,
            pixels: vec![0; (width * height * 8) as usize],
            exposure: 1.,
            white: 1.,
        })
    }

    #[test]
    fn texture_bytes_sums_each_mip_level_down_to_one_texel() {
        assert_eq!(texture_bytes(4, 2, 4, 1), 32);
        // 4x2 + 2x1 + 1x1 at 4 bytes per texel.
        assert_eq!(texture_bytes(4, 2, 4, 3), (8 + 2 + 1) * 4);
        assert_eq!(texture_bytes(1, 1, 8, 4), 4 * 8);
    }

    #[test]
    fn resident_bytes_counts_buffers_textures_and_the_light_atlas() {
        // 4 vertices x 7 floats and 6 u32 indices.
        let buffers = 4 * 7 * 4 + 6 * 4;
        let mut part = wall(0., [255; 4], None);
        part.image = rgba(16, 8);
        part.emission = Some(rgba(4, 4));
        // Materials carry their full mip chain; the light atlas has one level.
        let diffuse = (16 * 8 + 8 * 4 + 4 * 2 + 2 * 1 + 1) * 4;
        let emission = (4 * 4 + 2 * 2 + 1) * 4;
        // Unlit parts never upload emission or an atlas.
        assert_eq!(part.resident_bytes(true), buffers + diffuse);
        assert_eq!(part.resident_bytes(false), buffers + diffuse);
        part.light = Some(sized_light(32, 16));
        let material = buffers + diffuse + emission;
        assert_eq!(part.resident_bytes(true), material + 32 * 16 * 8);
        // Later parts sharing the atlas still count their emission.
        assert_eq!(part.resident_bytes(false), material);
    }

    #[test]
    fn limit_material_size_downsamples_only_oversized_images_keeping_aspect() {
        let mut part = wall(0., [255; 4], None);
        part.image = rgba(4000, 1000);
        part.emission = Some(rgba(512, 512));
        part.limit_material_size(1024);
        assert_eq!(part.image.dimensions(), (1024, 256));
        assert_eq!(part.emission.as_ref().unwrap().dimensions(), (512, 512));
        assert_eq!(part.image.get_pixel(100, 100).0, [10, 20, 30, 255]);

        part.image = rgba(300, 3000);
        part.emission = Some(rgba(2048, 1024));
        part.limit_material_size(1024);
        assert_eq!(part.image.dimensions(), (102, 1024));
        assert_eq!(part.emission.as_ref().unwrap().dimensions(), (1024, 512));

        // An exact fit and a thin strip never collapse to zero.
        part.image = rgba(1024, 1024);
        part.limit_material_size(1024);
        assert_eq!(part.image.dimensions(), (1024, 1024));
        part.image = rgba(8192, 1);
        part.limit_material_size(1024);
        assert_eq!(part.image.dimensions(), (1024, 1));
    }

    #[test]
    fn material_mips_match_godot_box_filter_down_to_one_texel() {
        assert_eq!(material_mip_levels(1, 1), 1);
        assert_eq!(material_mip_levels(16, 8), 5);
        assert_eq!(material_mip_levels(1024, 1), 11);
        assert_eq!(material_mip_levels(4000, 1000), 12);

        // (a + b + c + d + 2) >> 2 per byte, in stored (sRGB) values.
        let quad = image::RgbaImage::from_raw(
            2,
            2,
            vec![0, 10, 255, 255, 1, 20, 255, 255, 2, 30, 0, 255, 2, 41, 0, 255],
        )
        .unwrap();
        assert_eq!(next_mip(&quad).into_raw(), [1, 25, 128, 255]);

        // An odd last column is dropped; a one-texel edge pairs with itself.
        let row = image::RgbaImage::from_raw(3, 1, vec![10, 0, 0, 255, 21, 0, 0, 255, 200, 0, 0, 255])
            .unwrap();
        assert_eq!(next_mip(&row).into_raw(), [16, 0, 0, 255]);
        let texel = image::RgbaImage::from_raw(1, 1, vec![7, 8, 9, 255]).unwrap();
        assert_eq!(next_mip(&texel).into_raw(), [7, 8, 9, 255]);

        let chain = mip_chain(&rgba(16, 8));
        let sizes: Vec<_> = chain.iter().map(|m| m.dimensions()).collect();
        assert_eq!(sizes, [(8, 4), (4, 2), (2, 1), (1, 1)]);
        assert!(chain_matches(&rgba(16, 8), &chain));
        assert!(!chain_matches(&rgba(16, 16), &chain));
        assert!(chain_matches(&rgba(1, 1), &[]));
    }

    #[test]
    fn limiting_a_material_rebuilds_its_mip_chain() {
        let mut part = wall(0., [255; 4], None);
        part.image = rgba(64, 32);
        part.emission = Some(rgba(8, 8));
        part.build_mips();
        assert!(chain_matches(&part.image, &part.mips.image));
        assert_eq!(part.mips.emission.len(), 3);
        part.limit_material_size(16);
        assert_eq!(part.image.dimensions(), (16, 8));
        assert!(chain_matches(&part.image, &part.mips.image));
        assert!(chain_matches(part.emission.as_ref().unwrap(), &part.mips.emission));
        part.emission = None;
        part.build_mips();
        assert!(part.mips.emission.is_empty());
    }

    // Godot samples Snowy Hill and Bistro materials through mipmaps. A one-texel
    // checkerboard shrunk 16x must average to its mip gray (128), not alias
    // to whichever texel each pixel centre hits. Bgra8Unorm is the macOS
    // wgpu surface format.
    #[test]
    fn minified_materials_sample_godot_mipmaps_on_every_target_format() {
        let Some((device, queue)) = gpu() else {
            eprintln!("Skipping material mipmap GPU test: no adapter");
            return;
        };
        let checker = image::RgbaImage::from_fn(64, 64, |x, y| {
            let v = if (x + y) % 2 == 0 { 255 } else { 0 };
            image::Rgba([v, v, v, 255])
        });
        // Full-screen clip-space quad; UV0 repeats the texture 16 times.
        let vertices: Vec<f32> = [[-1., -1., 0., 16.], [1., -1., 16., 16.], [1., 1., 16., 0.], [-1., 1., 0., 0.]]
            .into_iter()
            .flat_map(|[x, y, u, v]| [x, y, 0.5, u, v, 0.5, 0.5])
            .collect();
        for format in [
            w::TextureFormat::Rgba8Unorm,
            w::TextureFormat::Bgra8Unorm,
            w::TextureFormat::Rgba8UnormSrgb,
        ] {
            for prebuilt in [false, true] {
                let mut part = wall(0., [0; 4], None);
                part.image = checker.clone();
                part.vertices = bytemuck::cast_slice(&vertices).to_vec();
                if prebuilt {
                    part.build_mips();
                }
                let target = square_target(&device, format);
                let mut renderer = Landscape::new(&device, &target);
                renderer.upload(&device, &queue, part).unwrap();
                renderer.draw(&device, &queue, &target, bevy_math::Mat4::IDENTITY.to_cols_array(), false);
                let px = read_rgba(&device, &queue, &target);
                assert!(
                    px.chunks_exact(4).all(|p| near(p, [128, 128, 128, 255], 2)),
                    "{format:?} prebuilt={prebuilt}: minified checker aliased, first {:?}",
                    &px[..4]
                );
            }
        }
    }

    #[test]
    fn limited_size_rounds_to_nearest_and_treats_zero_as_one() {
        assert_eq!(limited_size(3, 1, 2), Some((2, 1)));
        assert_eq!(limited_size(2, 2, 2), None);
        assert_eq!(limited_size(5, 3, 0), Some((1, 1)));
    }

    #[test]
    fn limited_size_for_blocks_aligns_resized_dimensions_without_upscaling() {
        assert_eq!(limited_size_for_blocks(1000, 700, 512), Some((512, 356)));
        assert_eq!(limited_size_for_blocks(300, 3000, 1024), Some((100, 1024)));
        assert_eq!(limited_size_for_blocks(1002, 1002, 1001), Some((1000, 1000)));
        assert_eq!(limited_size_for_blocks(4000, 1000, 1024), Some((1024, 256)));
        assert_eq!(limited_size_for_blocks(500, 350, 512), None);
        assert_eq!(limited_size_for_blocks(8192, 1, 1024), Some((1024, 1)));
        assert_eq!(limited_size_for_blocks(5, 20, 10), Some((3, 10)));
        assert_eq!(limited_size_for_blocks(10, 10, 3), Some((3, 3)));
    }
    #[test]
    fn malformed_landscapes_fail_before_upload() {
        for data in [
            b"".as_slice(),
            b"GFT1",
            b"GFT1\0\0\0\0",
            b"GFT1\x01\0\0\0\xff\xff\xff\xff",
        ] {
            assert!(stream(data, |_| panic!("unexpected geometry")).is_err());
        }
    }

    #[test]
    fn msaa_policy_respects_format_features_limits_and_memory_budget() {
        let mut limits = w::Limits::downlevel_webgl2_defaults();
        limits.max_texture_dimension_2d = 8192;
        let desktop_cap = 256 * 1024 * 1024;
        let extent = |width, height| w::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        for format in [
            w::TextureFormat::Rgba8Unorm,
            w::TextureFormat::Rgba8UnormSrgb,
            w::TextureFormat::Bgra8Unorm,
            w::TextureFormat::Bgra8UnormSrgb,
        ] {
            assert!(supports_lit_msaa(
                format,
                extent(1920, 1080),
                1,
                w::Features::empty(),
                &limits,
                desktop_cap,
            ));
            assert!(supports_lit_msaa(
                format,
                extent(3840, 2160),
                1,
                w::Features::empty(),
                &limits,
                desktop_cap,
            ));
            assert!(!supports_lit_msaa(
                format,
                extent(5120, 2880),
                1,
                w::Features::empty(),
                &limits,
                desktop_cap,
            ));
        }
        // Explicit opt-out or tight memory budget falls back to 1x.
        assert!(!supports_lit_msaa(
            w::TextureFormat::Rgba8Unorm,
            extent(1920, 1080),
            1,
            w::Features::empty(),
            &limits,
            0,
        ));
        assert!(!supports_lit_msaa(
            w::TextureFormat::Rgba8Unorm,
            extent(1920, 1080),
            1,
            w::Features::empty(),
            &limits,
            32 * 1024 * 1024,
        ));
        // Constrained device limits or non-1x resolve targets fall back.
        let mut tight_limits = limits.clone();
        tight_limits.max_texture_dimension_2d = 1024;
        assert!(!supports_lit_msaa(
            w::TextureFormat::Rgba8Unorm,
            extent(1920, 1080),
            1,
            w::Features::empty(),
            &tight_limits,
            desktop_cap,
        ));
        let mut tight_bytes = limits.clone();
        tight_bytes.max_color_attachment_bytes_per_sample = 4;
        assert!(!supports_lit_msaa(
            w::TextureFormat::Rgba8Unorm,
            extent(64, 64),
            1,
            w::Features::empty(),
            &tight_bytes,
            desktop_cap,
        ));
        assert!(!supports_lit_msaa(
            w::TextureFormat::Rgba8Unorm,
            extent(64, 64),
            4,
            w::Features::empty(),
            &limits,
            desktop_cap,
        ));
        // Formats without guaranteed 4x MSAA + resolve fall back.
        for unsupported in [
            w::TextureFormat::Rgba32Float,
            w::TextureFormat::Rgba8Uint,
            w::TextureFormat::Rgba8Snorm,
        ] {
            assert!(!supports_lit_msaa(
                unsupported,
                extent(64, 64),
                1,
                w::Features::empty(),
                &limits,
                desktop_cap,
            ));
        }
    }

    #[test]
    fn lit_msaa_antialiases_and_preserves_samples_across_streamed_batches() {
        let Some((device, queue)) = crate::test_gpu::gles_limited_device(None) else {
            return;
        };
        let target = device.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d {
                width: 64,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let vp = bevy_math::Mat4::IDENTITY.to_cols_array();
        let make_part =
            |coords: [[f32; 2]; 3], z: f32, rgba: [u8; 4], light: Option<Arc<Light>>| {
                let vertices: Vec<f32> = coords
                    .into_iter()
                    .flat_map(|[x, y]| [x, y, z, 0.5, 0.5, 0.5, 0.5])
                    .collect();
                Part {
                    image: image::RgbaImage::from_raw(1, 1, rgba.to_vec()).unwrap(),
                    vertices: bytemuck::cast_slice(&vertices).to_vec(),
                    indices: bytemuck::cast_slice(&[0u32, 1, 2]).to_vec(),
                    light,
                    emission: None,
                    strength: 0.,
                    mips: Mips::default(),
                    clusters: Clusters::default(),
                }
            };
        // Slanted edge x = 28.0..36.0 across y = 0..16 crosses pixel centers at .25/.75.
        let front = [[-1., -1.], [0.125, -1.], [-0.125, 1.]];
        let full = [[-1., -1.], [3., -1.], [-1., 3.]];
        let unit_light = Arc::new(Light {
            width: 1,
            height: 1,
            exposure: 1.,
            white: 1.,
            pixels: bytemuck::cast_slice(&[0x3c00u16, 0x3c00, 0x3c00, 0]).to_vec(),
        });

        // Unlit stays 1x with crisp binary edge pixels.
        let mut unlit = Landscape::new(&device, &target);
        unlit
            .upload(
                &device,
                &queue,
                make_part(front, 0.5, [255, 255, 255, 255], None),
            )
            .unwrap();
        assert_eq!(unlit.sample_count(), 1);
        unlit.draw(&device, &queue, &target, vp, true);
        let unlit_px = read_rgba(&device, &queue, &target);
        assert!(
            !unlit_px.chunks_exact(4).any(|p| p[0] > 125 && p[0] < 245),
            "unlit world must remain single-sampled"
        );

        // Explicit fallback (budget = 0) and tight memory cap (budget = 1) stay 1x for lit scenes.
        for budget in [0, 1] {
            let mut fallback = Landscape::with_msaa_budget(&device, &target, budget);
            fallback
                .upload(
                    &device,
                    &queue,
                    make_part(front, 0.5, [255, 255, 255, 255], Some(unit_light.clone())),
                )
                .unwrap();
            assert_eq!(fallback.sample_count(), 1);
            fallback.draw(&device, &queue, &target, vp, true);
            let px = read_rgba(&device, &queue, &target);
            assert!(
                !px.chunks_exact(4).any(|p| p[0] > 30 && p[0] < 230),
                "fallback budget {budget} must render single-sampled"
            );
        }

        // Lit Bistro uses 4x MSAA, resolves intermediate edge pixels, and preserves
        // both accumulated samples and 4x depth across streamed incremental batches.
        let mut lit = Landscape::new(&device, &target);
        lit.upload(
            &device,
            &queue,
            make_part(front, 0.5, [255, 255, 255, 255], Some(unit_light.clone())),
        )
        .unwrap();
        assert_eq!(lit.sample_count(), 4);
        lit.draw(&device, &queue, &target, vp, true);
        let first_px = read_rgba(&device, &queue, &target);
        let edge_count = first_px
            .chunks_exact(4)
            .filter(|p| p[0] > 30 && p[0] < 230)
            .count();
        assert!(edge_count > 0, "lit 4x MSAA must antialias slanted edges");

        // Second streamed batch behind the first (z = 0.75 > 0.5) fills uncovered
        // subpixels with green while preserving covered white subpixels at the edge.
        lit.upload(
            &device,
            &queue,
            make_part(full, 0.75, [0, 255, 0, 255], Some(unit_light)),
        )
        .unwrap();
        lit.draw(&device, &queue, &target, vp, true);
        let merged_px = read_rgba(&device, &queue, &target);
        let blended_edge = merged_px
            .chunks_exact(4)
            .filter(|p| p[0] > 30 && p[0] < 230 && p[1] >= 250 && p[2] > 30 && p[2] < 230)
            .count();
        assert!(
            blended_edge > 0,
            "streamed batch must preserve 4x MSAA color + depth samples across passes"
        );
    }

    /// A 1x1 RGBA16Float atlas holding `rgb` and `alpha`.
    fn baked(rgb: [f32; 3], alpha: f32) -> Arc<Light> {
        Arc::new(Light {
            width: 1,
            height: 1,
            exposure: 1.,
            white: 1.,
            pixels: bytemuck::cast_slice(&[
                f16_bits(rgb[0]),
                f16_bits(rgb[1]),
                f16_bits(rgb[2]),
                f16_bits(alpha),
            ])
            .to_vec(),
        })
    }

    /// Exact binary16 bits for the small dyadic values these tests use.
    fn f16_bits(v: f32) -> u16 {
        assert!(v == 0. || (v.abs() >= 2f32.powi(-14) && v.abs() < 65504.));
        if v == 0. {
            return 0;
        }
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mantissa = bits & 0x7f_ffff;
        assert_eq!(mantissa & 0x1fff, 0, "{v} is not exact in binary16");
        sign | ((exponent as u16) << 10) | (mantissa >> 13) as u16
    }

    fn gpu() -> Option<(w::Device, w::Queue)> {
        crate::test_gpu::gles_limited_device(None)
    }

    fn square_target(device: &w::Device, format: w::TextureFormat) -> w::Texture {
        sized_target(device, format, 64)
    }

    fn sized_target(device: &w::Device, format: w::TextureFormat, edge: u32) -> w::Texture {
        device.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d {
                width: edge,
                height: edge,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// A wall on x = 0..1, z = `z`, with UV1 at the atlas centre.
    fn wall(z: f32, rgba: [u8; 4], light: Option<Arc<Light>>) -> Part {
        let vertices: Vec<f32> = [[0., -1.], [1., -1.], [1., 1.], [0., 1.]]
            .into_iter()
            .flat_map(|[x, y]| [x, y, z, 0.5, 0.5, 0.5, 0.5])
            .collect();
        Part {
            image: image::RgbaImage::from_raw(1, 1, rgba.to_vec()).unwrap(),
            vertices: bytemuck::cast_slice(&vertices).to_vec(),
            indices: bytemuck::cast_slice(&[0u32, 1, 2, 0, 2, 3]).to_vec(),
            light,
            emission: None,
            strength: 0.,
            mips: Mips::default(),
            clusters: Clusters::default(),
        }
    }

    /// Camera at (0, 0, -2) looking toward +Z: the wall (+X) fills the left
    /// half and the sky the right half.
    fn wall_view() -> [f32; 16] {
        crate::render::Camera::view_proj_pose(
            crate::runtime::CameraPose {
                eye: [0.0, 0.0, -2.0],
                target: [0.0, 0.0, 0.0],
                fov_y: Some(std::f32::consts::FRAC_PI_2),
                roll: 0.0,
            },
            1.0,
            0.1,
            10.0,
        )
    }

    const WALL: usize = (32 * 64 + 24) * 4;
    const SKY: usize = (32 * 64 + 56) * 4;

    fn near(actual: &[u8], expected: [u8; 4], tolerance: u8) -> bool {
        actual
            .iter()
            .zip(expected)
            .all(|(a, b)| a.abs_diff(b) <= tolerance)
    }

    #[test]
    fn detail_swaps_only_after_upload_and_unloads_without_losing_base() {
        let Some((device, queue)) = gpu() else {
            eprintln!("no adapter for zone test");
            return;
        };
        let target = square_target(&device, w::TextureFormat::Rgba8Unorm);
        let mut scene = Landscape::new(&device, &target);
        let draw = |s: &mut Landscape| {
            s.draw(&device, &queue, &target, wall_view(), false);
            read_rgba(&device, &queue, &target)
        };
        let mut base = wall(0., [180, 50, 40, 255], None);
        base.clusters = Clusters::build(&base.vertices, &base.indices);
        scene.upload(&device, &queue, base).unwrap();
        scene.set_eye([0., 0., -2.]);
        let before = draw(&mut scene);
        let mut detail = wall(-0.5, [10, 230, 60, 255], None);
        detail.clusters = Clusters::build(&detail.vertices, &detail.indices);
        scene.stage_zone(&device, &queue, "near.mesh".into(), detail, 88).unwrap();
        assert!(before == draw(&mut scene));
        scene.publish_zones(&["near.mesh".into()]);
        let published = draw(&mut scene);
        assert_ne!(&before[WALL..WALL+4], &published[WALL..WALL+4]);
        let partial = wall(-0.7, [70, 60, 240, 255], None);
        scene.stage_zone(&device, &queue, "closer.mesh".into(), partial, 42).unwrap();
        assert_eq!(scene.zone_bytes(), 130);
        scene.discard_staged_zones();
        assert_eq!(scene.zone_bytes(), 88);
        assert!(published == draw(&mut scene));
        scene.publish_zones(&[]);
        assert_eq!(scene.zone_bytes(), 0);
        assert!(before == draw(&mut scene));
        scene.set_terrain(Terrain { max_distance: Some(1.), ..Default::default() });
        let far = draw(&mut scene);
        assert_eq!(&far[WALL..WALL+4], &far[SKY..SKY+4]);
    }

    #[test]
    fn retained_scenery_survives_motion_scale_changes_without_uploads() {
        let Some((device, queue)) = gpu() else {
            eprintln!("Skipping scenery resize test: no adapter");
            return;
        };
        let format = w::TextureFormat::Rgba8Unorm;
        let still = sized_target(&device, format, 128);
        let moving = square_target(&device, format);
        let mut scene = Landscape::new(&device, &still);
        scene.set_baked_lighting();
        scene
            .upload(&device, &queue, wall(0., [180, 160, 140, 255], Some(baked([1.; 3], 0.))))
            .unwrap();
        scene.draw(&device, &queue, &still, wall_view(), false);
        let before = read_rgba(&device, &queue, &still);
        scene.draw(&device, &queue, &moving, wall_view(), false);
        let pixels = read_rgba(&device, &queue, &moving);
        assert!(near(&pixels[WALL..WALL + 4], [180, 160, 140, 255], 1));
        let restored = sized_target(&device, format, 128);
        scene.draw(&device, &queue, &restored, wall_view(), false);
        assert!(before == read_rgba(&device, &queue, &restored));
    }

    #[test]
    fn baked_hill_multiplies_base_by_its_light_on_both_target_formats() {
        let Some((device, queue)) = gpu() else {
            eprintln!("Skipping baked Snowy Hill GPU test: no adapter");
            return;
        };
        let albedo = [180u8, 160, 140, 255];
        // 2.0 checks the clamp; alpha 0 is what the exporter writes.
        let light = [0.5f32, 0.25, 2.0];
        let mut expected = [255u8; 4];
        for c in 0..3 {
            let base = srgb_to_linear_channel(f64::from(albedo[c]) / 255.0);
            let mapped = (base * f64::from(light[c])).clamp(0.0, 1.0);
            expected[c] = (linear_to_srgb_channel(mapped) * 255.0).round() as u8;
        }
        let sky = hill_clear_color(false);
        let expected_sky = [sky.r, sky.g, sky.b, 1.].map(|v| (v * 255.0).round() as u8);
        for format in [
            w::TextureFormat::Rgba8Unorm,
            w::TextureFormat::Rgba8UnormSrgb,
        ] {
            let target = square_target(&device, format);
            let mut hill = Landscape::new(&device, &target);
            hill.set_baked_lighting();
            hill
                .upload(&device, &queue, wall(0., albedo, Some(baked(light, 0.))))
                .unwrap();
            assert_eq!(hill.sample_count(), 4, "{format:?}: Snowy Hill keeps 4x MSAA");
            hill.draw(&device, &queue, &target, wall_view(), false);
            let px = read_rgba(&device, &queue, &target);
            assert!(
                near(&px[WALL..WALL + 4], expected, 1),
                "{format:?}: baked wall {:?} vs {expected:?}",
                &px[WALL..WALL + 4]
            );
            assert!(
                near(&px[SKY..SKY + 4], expected_sky, 1),
                "{format:?}: Snowy Hill sky {:?} vs {expected_sky:?}",
                &px[SKY..SKY + 4]
            );

            // Bistro's night grading reads the atlas alpha; Snowy Hill ignores it.
            let mut graded = Landscape::new(&device, &target);
            graded.set_baked_lighting();
            graded
                .upload(&device, &queue, wall(0., albedo, Some(baked(light, 1.))))
                .unwrap();
            graded.draw(&device, &queue, &target, wall_view(), false);
            let graded_px = read_rgba(&device, &queue, &target);
            assert_eq!(
                &graded_px[WALL..WALL + 4],
                &px[WALL..WALL + 4],
                "{format:?}"
            );
        }
    }

    #[test]
    fn baked_hill_streams_the_same_image_as_it_retains() {
        let Some((device, queue)) = gpu() else {
            eprintln!("Skipping baked Snowy Hill GPU test: no adapter");
            return;
        };
        let target = square_target(&device, w::TextureFormat::Rgba8Unorm);
        let atlas = baked([0.5, 0.5, 0.5], 0.);
        // The nearer red wall hides the green one behind it.
        let parts = || {
            [
                wall(0.5, [0, 255, 0, 255], Some(atlas.clone())),
                wall(0., [255, 0, 0, 255], Some(atlas.clone())),
            ]
        };
        let mut retained = Landscape::new(&device, &target);
        retained.set_baked_lighting();
        for part in parts() {
            retained.upload(&device, &queue, part).unwrap();
        }
        retained.draw(&device, &queue, &target, wall_view(), false);
        let whole = read_rgba(&device, &queue, &target);
        assert!(
            whole[WALL] > 150 && whole[WALL + 1] < 10,
            "{:?}",
            &whole[WALL..WALL + 4]
        );

        // Mobile: one material per draw, retired after it.
        let mut streamed = Landscape::new(&device, &target);
        streamed.set_baked_lighting();
        for part in parts() {
            streamed.upload(&device, &queue, part).unwrap();
            streamed.draw(&device, &queue, &target, wall_view(), true);
        }
        assert!(streamed.batches.is_empty());
        assert_eq!(read_rgba(&device, &queue, &target), whole);
    }

    // Godot's clear colour goes through the camera's background energy and
    // the tone mapper like every other 3D pixel.
    #[test]
    fn sky_clears_match_godot_background_energy_and_tonemap() {
        let bytes = |c: w::Color| [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8);
        // 30000 nits at f/16, 1/125 s, ISO 100.
        assert_eq!(godot_background_energy(30000.0, 1.0), 0.781_25);
        assert_eq!(godot_background_energy(1.0, 16.0 * 16.0 * 125.0 * 1.2), 1.0);
        assert!(godot_filmic(0.0, 1.0).abs() < 1e-12);
        assert!((godot_filmic(1.0, 1.0) - 1.0).abs() < 1e-12);

        // Bistro: FILMIC lifts #080d18's toe.
        let bistro = lit_clear_color(false);
        assert_eq!(bytes(bistro), [9, 15, 28]);
        let linear = lit_clear_color(true);
        for (encoded, linear) in [(bistro.r, linear.r), (bistro.g, linear.g), (bistro.b, linear.b)] {
            assert!((linear_to_srgb_channel(linear) - encoded).abs() < 1e-12);
        }

        // Snowy Hill: 0.78125 of the former clear, still about (2, 2, 2).
        let hill = hill_clear_color(true);
        let tm_exp = 2.0f64.powf(-1.8);
        let former = srgb_to_linear_channel(0.0088 / tm_exp) * tm_exp;
        assert!((hill.r - former * 0.781_25).abs() < 1e-12);
        assert_eq!(bytes(hill_clear_color(false)), [2, 2, 2]);
    }

    #[test]
    fn baked_hill_refuses_a_material_without_light() {
        let Some((device, queue)) = gpu() else {
            eprintln!("Skipping baked Snowy Hill GPU test: no adapter");
            return;
        };
        let target = square_target(&device, w::TextureFormat::Rgba8Unorm);
        let mut hill = Landscape::new(&device, &target);
        hill.set_baked_lighting();
        let error = hill
            .upload(&device, &queue, wall(0., [255; 4], None))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "baked Snowy Hill material has no light atlas"
        );
        assert!(hill.batches.is_empty());

        // Without set_baked_lighting the same material stays unlit, as before.
        let mut unlit = Landscape::new(&device, &target);
        unlit
            .upload(&device, &queue, wall(0., [180, 160, 140, 255], None))
            .unwrap();
        unlit.draw(&device, &queue, &target, wall_view(), false);
        let px = read_rgba(&device, &queue, &target);
        assert!(
            near(&px[WALL..WALL + 4], [180, 160, 140, 255], 1),
            "{:?}",
            &px[WALL..WALL + 4]
        );
    }

    #[test]
    fn light_atlas_strip_rows_bounds_staging_and_covers_odd_heights() {
        // 4096x4096 RGBA16Float (128 MiB) -> 256-row (8 MiB) strips.
        assert_eq!(
            light_atlas_strip_rows(4096 * 8, 4096, LIGHT_ATLAS_STAGE_BYTES),
            256
        );
        // 4096x3072 RGBA16Float (96 MiB) -> 256-row (8 MiB) strips.
        assert_eq!(
            light_atlas_strip_rows(4096 * 8, 3072, LIGHT_ATLAS_STAGE_BYTES),
            256
        );
        // Small atlases within the staging cap upload in one write.
        assert_eq!(
            light_atlas_strip_rows(512 * 8, 512, LIGHT_ATLAS_STAGE_BYTES),
            512
        );
        // Very small cap still makes forward progress with at least 1 row.
        assert_eq!(light_atlas_strip_rows(128, 10, 16), 1);
        assert_eq!(light_atlas_strip_rows(0, 10, 16), 0);
        assert_eq!(light_atlas_strip_rows(128, 0, 16), 0);
    }

    #[test]
    fn chunked_light_atlas_upload_matches_single_write_across_strips() {
        let Some((device, queue)) = gpu() else {
            eprintln!("Skipping chunked light atlas GPU test: no adapter");
            return;
        };
        // Odd width (3) and non-divisible height (5) with distinct colors per row:
        // with a 48-byte stage cap (2 rows/strip, row_bytes = 24), uploads in 3 strips
        // (rows 0..2, 2..4, 4..5) exercising both aligned-tail and remainder strips.
        let row_colors: [[f32; 3]; 5] = [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.5, 0.0],
            [0.25, 0.75, 1.0],
        ];
        let mut pixels = Vec::with_capacity(3 * 5 * 8);
        for rgb in row_colors {
            let texel = [
                f16_bits(rgb[0]),
                f16_bits(rgb[1]),
                f16_bits(rgb[2]),
                f16_bits(0.0),
            ];
            for _ in 0..3 {
                pixels.extend_from_slice(bytemuck::cast_slice(&texel));
            }
        }
        let atlas = Arc::new(Light {
            width: 3,
            height: 5,
            exposure: 1.0,
            white: 1.0,
            pixels,
        });
        // Full-screen clip-space quad mapping UV1.y from 0 (top) to 1 (bottom).
        let make_quad = || {
            let vertices: Vec<f32> = [
                [-1.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, -1.0, 1.0],
                [-1.0, -1.0, 1.0],
            ]
            .into_iter()
            .flat_map(|[x, y, v]| [x, y, 0.5, 0.5, 0.5, 0.5, v])
            .collect();
            Part {
                image: image::RgbaImage::from_raw(1, 1, vec![255, 255, 255, 255]).unwrap(),
                vertices: bytemuck::cast_slice(&vertices).to_vec(),
                indices: bytemuck::cast_slice(&[0u32, 1, 2, 0, 2, 3]).to_vec(),
                light: Some(atlas.clone()),
                emission: None,
                strength: 0.0,
                mips: Mips::default(),
                clusters: Clusters::default(),
            }
        };
        let target = square_target(&device, w::TextureFormat::Rgba8Unorm);
        let vp = bevy_math::Mat4::IDENTITY.to_cols_array();

        let mut single = Landscape::new(&device, &target);
        single.set_baked_lighting();
        single.upload(&device, &queue, make_quad()).unwrap();
        single.draw(&device, &queue, &target, vp, false);
        let reference = read_rgba(&device, &queue, &target);

        let mut chunked = Landscape::new(&device, &target).with_light_stage_bytes(48);
        chunked.set_baked_lighting();
        chunked.upload(&device, &queue, make_quad()).unwrap();
        chunked.draw(&device, &queue, &target, vp, false);
        let actual = read_rgba(&device, &queue, &target);

        assert_eq!(actual, reference, "chunked atlas upload must be bit-exact");
        // Verify distinct rows from the first, middle, and remainder strips rendered.
        let px = |row: usize| &actual[(row * 64 + 32) * 4..(row * 64 + 32) * 4 + 3];
        assert!(px(4)[0] > 240 && px(4)[1] < 10 && px(4)[2] < 10);
        assert!(px(32)[2] > 220 && px(32)[0] < 80 && px(32)[1] < 60);
        assert!(px(60)[2] > 240 && px(60)[1] > 200 && px(60)[0] > 120);
    }

    #[test]
    #[ignore = "needs WORLD_TEST_MESH, WORLD_TEST_VIEWS and a GPU"]
    fn culling_matches_the_full_landscape_at_every_view() {
        let (device, queue) = gpu().expect("wgpu device");
        let target = sized_target(&device, w::TextureFormat::Rgba8Unorm, 512);
        let mut scene = Landscape::new(&device, &target);
        let mesh = std::fs::File::open(std::env::var_os("WORLD_TEST_MESH").unwrap()).unwrap();
        stream_sized(mesh, Some(512), |part| scene.upload(&device, &queue, part)).unwrap();
        let views = std::fs::read_to_string(std::env::var_os("WORLD_TEST_VIEWS").unwrap()).unwrap();
        let mut checked = 0;
        let mut totals = [(0u64, 0u64); 2];
        for row in views.lines() {
            let numbers: Vec<f32> = row.split_whitespace().map(|v| v.parse().unwrap()).collect();
            let pose = crate::runtime::CameraPose {
                eye: numbers[..3].try_into().unwrap(),
                target: numbers[3..6].try_into().unwrap(),
                fov_y: Some(numbers[6]),
                roll: 0.,
            };
            let vp = crate::render::Camera::view_proj_pose(pose, 1., numbers[7], numbers[8]);
            let mut render = |culling| {
                scene.set_terrain(Terrain { culling, ..Default::default() });
                scene.draw(&device, &queue, &target, vp, false);
                // Count the same contiguous index ranges the draw pass submits.
                let view = Visibility::new(vp, scene.eye, &scene.terrain);
                let (triangles, calls) = &mut totals[usize::from(culling)];
                for batch in &scene.batches {
                    batch.clusters.ranges(batch.n, &view, |range| {
                        *triangles += range.len() as u64 / 3;
                        *calls += 1;
                    });
                }
                read_rgba(&device, &queue, &target)
            };
            let full = render(false);
            assert!(full.chunks_exact(4).any(|p| p != &full[..4]));
            let culled = render(true);
            let changed = full.iter().zip(culled).filter(|(a,b)| **a != *b).count();
            assert_eq!(changed, 0, "view {checked}");
            if std::env::var_os("WORLD_TEST_TIMING").is_some() {
                // The readbacks above warmed both paths. Alternate their order
                // and finish GPU work before measuring the next batch.
                for culling in [false, true, true, false] {
                    scene.set_terrain(Terrain { culling, ..Default::default() });
                    let start = std::time::Instant::now();
                    for _ in 0..4 {
                        scene.previous = None;
                        scene.draw(&device, &queue, &target, vp, false);
                    }
                    device.poll(w::PollType::Wait {
                        submission_index: None,
                        timeout: Some(std::time::Duration::from_secs(30)),
                    }).unwrap();
                    let micros = start.elapsed().as_micros() / 4;
                    eprintln!("view={checked} culling={culling} us/frame={micros}");
                }
            }
            checked += 1;
        }
        assert!(checked > 0);
        let [(full, full_calls), (culled, culled_calls)] = totals;
        assert!(culled <= full && full > 0);
        eprintln!("matched {checked} views, triangles {full} -> {culled}, draws {full_calls} -> {culled_calls}");
    }

    // Run with a local material stream and a camera exported alongside it.
    #[test]
    #[ignore = "requires local world assets and GPU"]
    fn capture_landscape() {
        let dir = std::path::PathBuf::from(std::env::var_os("WORLD_CAPTURE").unwrap());
        let params = std::env::var("WORLD_CAMERA")
            .unwrap()
            .split_whitespace()
            .map(|v| v.parse::<f32>().unwrap())
            .collect::<Vec<_>>();
        let pose = crate::runtime::CameraPose {
            eye: params[..3].try_into().unwrap(),
            target: params[3..6].try_into().unwrap(),
            fov_y: Some(params[6]),
            roll: 0.,
        };
        let post_params = match std::env::var("WORLD_POST") {
            Ok(name) => Some(match name.as_str() {
                "snowy-hill" => crate::landscape_post::LandscapePostParams::snowy_hill_ldr(),
                "bistro" => crate::landscape_post::LandscapePostParams::bistro_ldr(),
                other => panic!("WORLD_POST must be 'snowy-hill' or 'bistro', got {other:?}"),
            }),
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => panic!("invalid WORLD_POST: {error}"),
        };
        let (width, height) = (1920, 1080);
        let vp = crate::render::Camera::view_proj_pose(
            pose,
            width as f32 / height as f32,
            params[7],
            params[8],
        );
        let instance = crate::test_gpu::instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .unwrap();
        let target_format = wgpu::TextureFormat::Rgba8Unorm;
        let make_texture = |usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: target_format,
                usage,
                view_formats: &[],
            })
        };
        let target = make_texture(if post_params.is_some() {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
        } else {
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
        });
        let flag = |name: &str| match std::env::var(name) {
            Ok(value) if value == "1" => true,
            Err(std::env::VarError::NotPresent) => false,
            other => panic!("{name} must be 1 or unset, got {other:?}"),
        };
        // WORLD_BAKED_LIGHT=1: Snowy Hill's baked atlas, retained as on desktop.
        // WORLD_INCREMENTAL=1: draw and retire each material, as on mobile.
        // Both modes use the same pose and post-processing for pixel comparisons.
        let baked = flag("WORLD_BAKED_LIGHT");
        let incremental = flag("WORLD_INCREMENTAL");
        let mut renderer = Landscape::new(&device, &target);
        if baked {
            renderer.set_baked_lighting();
        }
        let mut triangles = 0;
        stream(
            std::fs::File::open(dir.join("scene.mesh")).unwrap(),
            |part| {
                triangles += part.indices.len() / 12;
                renderer.upload(&device, &queue, part)?;
                if incremental {
                    renderer.draw(&device, &queue, &target, vp, true);
                }
                Ok(())
            },
        )
        .unwrap();
        if !incremental {
            renderer.draw(&device, &queue, &target, vp, false);
        }
        eprintln!("{triangles} triangles");
        let output = post_params.map(|params| {
            let out = make_texture(
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
            );
            let mut post = crate::landscape_post::LandscapePost::new(&device, target_format);
            post.draw(&device, &queue, &target, &out, &params);
            out
        });
        let pixels = read_rgba(&device, &queue, output.as_ref().unwrap_or(&target));
        assert!(pixels.chunks_exact(4).any(|p| p != &pixels[..4]));
        image::save_buffer(
            dir.join("wgpu.png"),
            &pixels,
            width,
            height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }

    pub(super) fn read_rgba(device: &w::Device, queue: &w::Queue, target: &w::Texture) -> Vec<u8> {
        let (width, height) = (target.width(), target.height());
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world test readback"),
            size: u64::from(width * height * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });

        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let submission = queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .expect("GPU wait");
        receiver
            .recv()
            .expect("map callback")
            .expect("map readback");
        let pixels = readback
            .slice(..)
            .get_mapped_range()
            .expect("mapped")
            .to_vec();
        readback.unmap();

        pixels
    }

    #[test]
    fn release_depth_pass_drops_msaa_depth_texture_and_rebuilds() {
        let Some((device, queue)) = crate::test_gpu::gles_limited_device(None) else {
            return;
        };
        let target = device.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d {
                width: 64,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let vp = bevy_math::Mat4::IDENTITY.to_cols_array();
        let mut lit = Landscape::new(&device, &target);
        lit.upload(&device, &queue, wall(0.5, [255; 4], Some(sized_light(1, 1))))
            .unwrap();
        assert_eq!(lit.sample_count(), 4);
        lit.draw(&device, &queue, &target, vp, false);

        assert!(lit.depth_view(&device, &queue, &target, vp).is_some());
        assert!(lit.depth_pass.as_ref().is_some_and(|p| p.view.is_some()));

        lit.release_depth_pass();
        assert!(lit.depth_pass.as_ref().is_some_and(|p| p.view.is_none() && p.last.is_none()));

        // Re-requesting depth_view rebuilds the texture and repopulates cache.
        assert!(lit.depth_view(&device, &queue, &target, vp).is_some());
        assert!(lit.depth_pass.as_ref().is_some_and(|p| p.view.is_some() && p.last.is_some()));

        // Dropping back to single-sample releases the MSAA depth pass texture automatically.
        lit.max_msaa_bytes = 0;
        lit.draw(&device, &queue, &target, vp, false);
        assert_eq!(lit.sample_count(), 1);
        assert!(lit.depth_pass.as_ref().is_some_and(|p| p.view.is_none()));
    }

    #[test]
    fn light_atlas_cache_releases_expired_and_discarded_views_without_losing_lit_state() {
        let Some((device, queue)) = gpu() else {
            return;
        };
        let target = square_target(&device, w::TextureFormat::Rgba8Unorm);
        let vp = wall_view();
        let mut scene = Landscape::new(&device, &target);

        // Live base stream keeps the cached atlas view across uploads and draws.
        let base_light = sized_light(1, 1);
        scene
            .upload(&device, &queue, wall(0., [255; 4], Some(Arc::clone(&base_light))))
            .unwrap();
        assert!(scene.light_atlas.as_ref().is_some_and(|c| !c.staged));
        assert_eq!(scene.sample_count(), 4);
        scene.draw(&device, &queue, &target, vp, false);
        assert!(scene.light_atlas.is_some());

        // Once the source stream drops its Arc<Light>, draw prunes the dead cache view
        // while preserving lit MSAA/clear state for retained batches.
        drop(base_light);
        scene.draw(&device, &queue, &target, vp, false);
        assert!(scene.light_atlas.is_none());
        assert_eq!(scene.sample_count(), 4);

        // Discarding a staged lit zone drops its cached atlas view immediately,
        // even before the background loader unwinds its Arc<Light>.
        let zone_light = sized_light(2, 2);
        scene
            .stage_zone(
                &device,
                &queue,
                "near.mesh".into(),
                wall(-0.5, [0, 255, 0, 255], Some(Arc::clone(&zone_light))),
                64,
            )
            .unwrap();
        assert!(scene.light_atlas.as_ref().is_some_and(|c| c.staged));
        scene.discard_staged_zones();
        assert!(scene.light_atlas.is_none());
        assert_eq!(scene.sample_count(), 4);

        // Publishing after the zone stream drops its Arc<Light> leaves no cached view behind
        // when the zone is later unloaded under memory pressure.
        scene
            .stage_zone(
                &device,
                &queue,
                "near.mesh".into(),
                wall(-0.5, [0, 255, 0, 255], Some(Arc::clone(&zone_light))),
                64,
            )
            .unwrap();
        drop(zone_light);
        scene.publish_zones(&["near.mesh".into()]);
        assert!(scene.light_atlas.is_none());
        scene.publish_zones(&[]);
        assert!(scene.light_atlas.is_none());
        assert_eq!(scene.sample_count(), 4);

        // Discarding staged zones must not evict an active base stream's cached atlas,
        // and incremental mobile draw prunes it once that stream ends.
        let mut streaming = Landscape::new(&device, &target);
        let live_base = sized_light(1, 1);
        streaming
            .upload(&device, &queue, wall(0., [255; 4], Some(Arc::clone(&live_base))))
            .unwrap();
        streaming.discard_staged_zones();
        assert!(streaming.light_atlas.is_some());
        drop(live_base);
        streaming.draw(&device, &queue, &target, vp, true);
        assert!(streaming.batches.is_empty());
        assert!(streaming.light_atlas.is_none());
        assert_eq!(streaming.sample_count(), 4);
    }
}
