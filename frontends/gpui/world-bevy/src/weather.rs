//! Snowy Hill snow and rain weather overlay drawn via wgpu over a fresh scenery copy.
//!
//! Mirrors `../snowy-hill-world/world/SnowWeather.gd`, `Weather.gd`, and
//! `snow.gdshader` using the shared constants, optics, and `KSPA` atlas decoder
//! from [`graffitty_world_core::weather`]:
//! - Snowy Hill snow uses the horizon-aligned `36x18x36 m` volume (`SnowWeather.gd`),
//!   volume-scaled particle density (`3,489` flakes at default `intensity = 1.4`),
//!   `12 s` lifetime, `[0.015, 0.045] m` world scale, `1..12 px` pinhole bounds,
//!   back-to-front depth order (`DRAW_ORDER_VIEW_DEPTH`), thin-lens DoF with
//!   energy conservation, focal-plane cutoff, low-energy culling, and 4-slice
//!   prefiltered mipmapped `RGBA16Float` crystal sampling (`snow-sprites.bin` or
//!   built-in procedural fallback).
//! - Rain uses `Weather.gd::KINDS["rain"]` (`900 * intensity`, `26x18x14 m`).
//! - Each flake keeps the emitter pose of the 1/30 s step it spawned in
//!   ([`EmitterHistory`]), so a flying camera leaves older flakes behind as in
//!   Godot (`local_coords = false`). A flake finds its step from its age in
//!   O(1); nothing scans the history.
//! - GLES 3.0 safe (one 8,400-byte uniform buffer, one `texture_2d_array<f32>`,
//!   zero storage buffers, zero base-instance offset).

use std::sync::OnceLock;

use bevy_math::Vec3;
use graffitty_world_core::weather::{
    HILL_SNOW_VOLUME, DEFAULT_HILL_FOV_Y, EMITTER_OFFSET_Y, KIT_BOX, RAIN_OFFSET_Z,
    SNOW_BLUR_SLICES, SNOW_LIFETIME, SNOW_MAX_FLAKE_PIXELS, SNOW_MIN_FLAKE_PIXELS, SNOW_OFFSET_Z,
    SNOW_SCALE_MAX, SNOW_SCALE_MIN, EMITTER_HISTORY, EmitterHistory, EmitterPose, WeatherKind,
    particle_count,
};

pub use graffitty_world_core::weather::{SnowAtlas, SnowAtlasError, WeatherCamera, WeatherLens};

/// 8,400-byte uniform block: thirteen `vec4<f32>` registers and the emitter
/// history (std140/WGSL aligned, within the 16 KiB GLES 3.0 limit).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    /// `[width, height, time, opacity]`
    viewport: [f32; 4],
    /// `[r, g, b, mode]` (`0.0` = rain, `1.0` = snow)
    color_mode: [f32; 4],
    /// `[lifetime, vel_min, vel_max, gravity]`
    motion: [f32; 4],
    /// `[scale_min, scale_max, stretch, spread_rad]`
    shape: [f32; 4],
    /// `[box_x, box_y, box_z, angular_vel_rad]`
    volume: [f32; 4],
    /// `[min_flake_px, max_flake_px, turbulence_strength, turbulence_scale]`
    detail: [f32; 4],
    /// `[eye_x, eye_y, eye_z, proj_y]`
    cam_eye_proj: [f32; 4],
    /// `[right_x, right_y, right_z, offset_y]`
    cam_right_off: [f32; 4],
    /// `[up_x, up_y, up_z, offset_z]`
    cam_up_off: [f32; 4],
    /// `[fwd_x, fwd_y, fwd_z, 0.0]`
    cam_fwd: [f32; 4],
    /// `[focus_distance, blur_radius, dof_enabled (0/1), particle_count]`
    lens: [f32; 4],
    /// `[crystal_count, srgb_target (0/1), snow_scale, exposure]`
    atlas: [f32; 4],
    /// [`EmitterHistory::meta`]: `[step, time into newest step, newest slot, 0]`
    emitter: [f32; 4],
    /// [`EmitterHistory::samples`]: `[centre_x, centre_y, centre_z, heading]`
    history: [[f32; 4]; EMITTER_HISTORY],
}

/// Snowy Hill's `lighting.json` exposure, `2^-1.8`. Godot's tone mapper scales
/// the whole 3D buffer by it, unshaded snow and rain included
/// (`tonemap.glsl`: `color.rgb *= exposure`). The baked scenery already holds
/// it (`tools/bake_hill.py`: `EXPOSURE`), so only weather applies it here.
pub const HILL_EXPOSURE: f32 = 0.287_174_6;

/// World-space orthonormal camera frame for `local_coords = false` weather projection.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CameraFrame {
    eye: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    fwd: [f32; 3],
    proj_y: f32,
}

impl Default for CameraFrame {
    fn default() -> Self {
        Self::from_look_at([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], DEFAULT_HILL_FOV_Y)
    }
}

impl CameraFrame {
    fn from_look_at(eye: [f32; 3], target: [f32; 3], fov_y: f32) -> Self {
        let proj_y = WeatherCamera::from_look_at(eye, target, fov_y).proj_y();
        let eye_v = if eye.iter().all(|c| c.is_finite()) {
            Vec3::from_array(eye)
        } else {
            Vec3::ZERO
        };
        let target_v = if target.iter().all(|c| c.is_finite()) {
            Vec3::from_array(target)
        } else {
            eye_v - Vec3::Z
        };
        let fwd = (target_v - eye_v).try_normalize().unwrap_or(-Vec3::Z);
        let right = fwd.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
        let up = right.cross(fwd).try_normalize().unwrap_or(Vec3::Y);
        Self {
            eye: eye_v.to_array(),
            right: right.to_array(),
            up: up.to_array(),
            fwd: fwd.to_array(),
            proj_y,
        }
    }
}

const UNIFORM_SIZE: u64 = std::mem::size_of::<Uniforms>() as u64;
const SHADER: &str = include_str!("weather.wgsl");

/// Fullscreen sRGB <-> linear bridge shader used when the weather target is a
/// non-sRGB `*Unorm` texture so snow and rain blend in linear light like Godot.
const BRIDGE_SHADER: &str = r#"
@group(0) @binding(0) var src_tex: texture_2d<f32>;

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    let x = f32(i32(idx & 1u) * 4 - 1);
    let y = f32(i32(idx >> 1u) * 4 - 1);
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn srgb_to_linear_vec3(c: vec3<f32>) -> vec3<f32> {
    let safe = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let lo = safe / 12.92;
    let hi = pow((safe + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, safe <= vec3<f32>(0.04045));
}

fn linear_to_srgb_vec3(c: vec3<f32>) -> vec3<f32> {
    let safe = max(c, vec3<f32>(0.0));
    let lo = safe * 12.92;
    let hi = 1.055 * pow(safe, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, safe <= vec3<f32>(0.0031308));
}

@fragment
fn fs_copy_to_srgb(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = textureLoad(src_tex, vec2<i32>(pos.xy), 0);
    return vec4<f32>(srgb_to_linear_vec3(px.rgb), px.a);
}

@fragment
fn fs_encode_from_srgb(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let px = textureLoad(src_tex, vec2<i32>(pos.xy), 0);
    return vec4<f32>(linear_to_srgb_vec3(px.rgb), px.a);
}
"#;

/// Per-instance particle ID vertex buffer layout (`VertexFormat::Float32` is
/// exact for all IDs < 2^24 and avoids mobile GLES integer-attribute quirks).
const INSTANCE_BUFFER_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: std::mem::size_of::<f32>() as u64,
    step_mode: wgpu::VertexStepMode::Instance,
    attributes: &[wgpu::VertexAttribute {
        format: wgpu::VertexFormat::Float32,
        offset: 0,
        shader_location: 0,
    }],
};

const INITIAL_ORDER_CAPACITY: usize = 4096;
const DEPTH_BINS: usize = 64;

fn hash_u32(seed: u32) -> u32 {
    let x = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let shift = (x >> 28) + 4;
    let word = ((x >> shift) ^ x).wrapping_mul(277_803_737);
    (word >> 22) ^ word
}

fn rand01(id: u32, channel: u32) -> f32 {
    let h = hash_u32(
        id.wrapping_mul(1_664_525)
            .wrapping_add(channel.wrapping_mul(1_013_904_223))
            .wrapping_add(374_761_393),
    );
    ((h & 0x00ff_ffff) as f32) * (1.0 / 16_777_216.0)
}

fn wrap_sym(v: f32, span: f32) -> f32 {
    let u = v / span + 0.5;
    (u - u.floor()) * span - 0.5 * span
}

/// The emission box for this camera (`SnowWeather.gd::follow`). Rain keeps
/// the same level heading so its 26 m width stays across the screen.
fn emitter_pose(kind: WeatherKind, camera: CameraFrame) -> EmitterPose {
    let ahead_offset = match kind {
        WeatherKind::Rain => RAIN_OFFSET_Z,
        WeatherKind::Snow => SNOW_OFFSET_Z,
    };
    EmitterPose::follow(camera.eye, camera.fwd, ahead_offset)
}

// The vertex shader derives these values from the particle ID and kind.
// Reuse them across frames when sorting the instances on the CPU.
#[derive(Clone, Copy)]
struct ParticleSeed {
    phase: f32,
    base: [f32; 3],
    velocity: [f32; 3],
}

impl ParticleSeed {
    fn new(id: u32, kind: WeatherKind) -> Self {
        let (min, max, spread, size) = match kind {
            WeatherKind::Rain => (26., 34., 2_f32.to_radians(), KIT_BOX),
            WeatherKind::Snow => (1.2, 2.6, 25_f32.to_radians(), HILL_SNOW_VOLUME),
        };
        let speed = min + (max - min) * rand01(id, 1);
        let azimuth = rand01(id, 5) * std::f32::consts::TAU;
        let angle = rand01(id, 6) * spread;
        Self {
            phase: rand01(id, 0),
            base: [rand01(id, 3) * size[0], rand01(id, 4) * size[1], rand01(id, 2) * size[2]],
            velocity: [
                angle.sin() * azimuth.cos() * speed,
                -angle.cos() * speed,
                angle.sin() * azimuth.sin() * speed,
            ],
        }
    }
}

#[derive(Default)]
struct SortScratch {
    kind: Option<WeatherKind>,
    seeds: Vec<ParticleSeed>,
    bins: Vec<u8>,
}

#[cfg(test)]
fn particle_base_position(
    id: u32,
    kind: WeatherKind,
    time: f32,
    camera: CameraFrame,
) -> ([f32; 3], f32, f32) {
    let history = stationary_history(kind, time, camera);
    position_for_frame(kind, time, camera, &history)(ParticleSeed::new(id, kind))
}

/// An emitter that has followed a still `camera` for a whole lifetime.
#[cfg(test)]
fn stationary_history(kind: WeatherKind, time: f32, camera: CameraFrame) -> EmitterHistory {
    EmitterHistory::prewarmed(time, emitter_pose(kind, camera))
}

/// Positions relative to the eye, matching the vertex shader before its
/// small eddy perturbation. Each flake reads its spawn step's box in O(1).
fn position_for_frame(
    kind: WeatherKind,
    time: f32,
    camera: CameraFrame,
    history: &EmitterHistory,
) -> impl Fn(ParticleSeed) -> ([f32; 3], f32, f32) + '_ {
    let time = if time.is_finite() { time } else { 0.0 };
    let (lifetime, gravity, box_size) = match kind {
        WeatherKind::Rain => (1.1, -30., KIT_BOX),
        WeatherKind::Snow => (SNOW_LIFETIME, -1.1, HILL_SNOW_VOLUME),
    };

    move |seed| {
        let raw_age = time / lifetime + seed.phase;
        let t = (raw_age - raw_age.floor()) * lifetime;
        let emitter = history.pose_at(t);
        let [box_x, box_y, box_z] = emitter.centre;
        let (ahead, right) = (emitter.ahead(), emitter.right());
        let [base_x, base_y, base_z] = seed.base;
        let [vx0, vy0, vz0] = seed.velocity;
        let spawn_y = box_y + wrap_sym(base_y - box_y, box_size[1]);
        // Weather.gd applies gravity with no drag. Match the shader's path
        // before the small snow eddies so sorting uses the same falling height.
        let px = base_x + vx0 * t;
        let py = spawn_y + vy0 * t + 0.5 * gravity * t * t;
        let pz = base_z + vz0 * t;

        let dx = px - box_x;
        let dz = pz - box_z;
        let local_x = wrap_sym(dx * right[0] + dz * right[1], box_size[0]);
        let local_z = wrap_sym(dx * ahead[0] + dz * ahead[1], box_size[2]);
        let rel_x = box_x - camera.eye[0] + right[0] * local_x + ahead[0] * local_z;
        let rel_z = box_z - camera.eye[2] + right[1] * local_x + ahead[1] * local_z;
        let rel_y = py - camera.eye[1];
        let depth = rel_x * camera.fwd[0] + rel_y * camera.fwd[1] + rel_z * camera.fwd[2];
        ([rel_x, rel_y, rel_z], depth, spawn_y)
    }
}

/// Fills `out` with `0..count` ordered back-to-front by view depth using an
/// O(N) 64-bin counting sort (`Weather.gd:94`, `DRAW_ORDER_VIEW_DEPTH`).
fn sort_back_to_front(
    kind: WeatherKind,
    count: u32,
    time: f32,
    camera: CameraFrame,
    history: &EmitterHistory,
    scratch: &mut SortScratch,
    out: &mut Vec<f32>,
) {
    let n = count as usize;
    if scratch.kind != Some(kind) {
        scratch.kind = Some(kind);
        scratch.seeds.clear();
    }
    let seeds = &mut scratch.seeds;
    seeds.extend((seeds.len()..n).map(|id| ParticleSeed::new(id as u32, kind)));
    let bins = &mut scratch.bins;
    bins.clear();
    bins.reserve(n);
    let max_depth = match kind {
        WeatherKind::Rain => RAIN_OFFSET_Z + KIT_BOX[2] * 0.5 + 8.0,
        WeatherKind::Snow => SNOW_OFFSET_Z + HILL_SNOW_VOLUME[2] * 0.5 + 8.0,
    };
    let inv_max = (DEPTH_BINS as f32) / max_depth.max(1.0);

    let mut counts = [0usize; DEPTH_BINS];
    let position = position_for_frame(kind, time, camera, history);
    for &seed in &seeds[..n] {
        let (_, depth, _) = position(seed);
        // Bin 0 = farthest (drawn first), bin DEPTH_BINS-1 = nearest (drawn last).
        let clamped = depth.clamp(0.0, max_depth);
        let far_to_near = ((max_depth - clamped) * inv_max) as usize;
        let bin = far_to_near.min(DEPTH_BINS - 1);
        bins.push(bin as u8);
        counts[bin] += 1;
    }

    let mut offsets = [0usize; DEPTH_BINS];
    let mut sum = 0usize;
    for b in 0..DEPTH_BINS {
        offsets[b] = sum;
        sum += counts[b];
    }

    out.resize(n, 0.0);
    for (id, &bin) in bins.iter().enumerate() {
        let slot = offsets[bin as usize];
        offsets[bin as usize] = slot + 1;
        out[slot] = id as f32;
    }
}

fn procedural_atlas() -> &'static SnowAtlas {
    static ATLAS: OnceLock<SnowAtlas> = OnceLock::new();
    ATLAS.get_or_init(SnowAtlas::procedural)
}

fn srgb_to_linear(channel: f32) -> f32 {
    let x = channel.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

#[allow(clippy::too_many_arguments)]
fn uniforms_for(
    kind: WeatherKind,
    width: u32,
    height: u32,
    opacity: f32,
    time: f32,
    count: u32,
    camera: CameraFrame,
    lens: WeatherLens,
    crystal_count: u32,
    srgb_target: bool,
    render_scale: f32,
    exposure: f32,
    history: &EmitterHistory,
) -> Uniforms {
    let time = if time.is_finite() { time } else { 0.0 };
    let opacity = opacity.clamp(0.0, 1.0);
    let exposure = if exposure.is_finite() { exposure.max(0.0) } else { 1.0 };
    // Linear albedo. The shader applies exposure, then encodes for the target.
    let encode = |rgb: [f32; 3]| -> [f32; 3] { rgb.map(srgb_to_linear) };
    let offset_z = match kind {
        WeatherKind::Rain => RAIN_OFFSET_Z,
        WeatherKind::Snow => SNOW_OFFSET_Z,
    };
    let cam_eye_proj = [camera.eye[0], camera.eye[1], camera.eye[2], camera.proj_y];
    let cam_right_off = [camera.right[0], camera.right[1], camera.right[2], EMITTER_OFFSET_Y];
    let cam_up_off = [camera.up[0], camera.up[1], camera.up[2], offset_z];
    let cam_fwd = [camera.fwd[0], camera.fwd[1], camera.fwd[2], 0.0];
    // Keep the pinhole limits and lens radius in display pixels as the
    // scenery changes resolution. World-space sizes already use target height.
    let snow_scale = if kind == WeatherKind::Snow { render_scale } else { 1.0 };
    let lens_reg = [
        lens.focus_distance,
        lens.blur_radius * snow_scale,
        if lens.dof_enabled { 1.0 } else { 0.0 },
        count as f32,
    ];
    let srgb_flag = if srgb_target { 1.0 } else { 0.0 };

    match kind {
        WeatherKind::Rain => {
            let color = encode([0.72, 0.80, 0.95]);
            Uniforms {
                viewport: [width as f32, height as f32, time, opacity],
                color_mode: [color[0], color[1], color[2], 0.0],
                motion: [1.1, 26.0, 34.0, -30.0],
                shape: [0.012, 0.02, 14.0, 2.0_f32.to_radians()],
                volume: [KIT_BOX[0], KIT_BOX[1], KIT_BOX[2], 0.0],
                detail: [1.5, 3.0, 0.0, 0.0],
                cam_eye_proj,
                cam_right_off,
                cam_up_off,
                cam_fwd,
                lens: lens_reg,
                atlas: [crystal_count.max(1) as f32, srgb_flag, snow_scale, exposure],
                emitter: history.meta(),
                history: *history.samples(),
            }
        }
        WeatherKind::Snow => {
            let color = encode([1.0, 1.0, 1.0]);
            Uniforms {
                viewport: [width as f32, height as f32, time, opacity],
                color_mode: [color[0], color[1], color[2], 1.0],
                motion: [SNOW_LIFETIME, 1.2, 2.6, -1.1],
                shape: [SNOW_SCALE_MIN, SNOW_SCALE_MAX, 1.0, 25.0_f32.to_radians()],
                volume: [
                    HILL_SNOW_VOLUME[0],
                    HILL_SNOW_VOLUME[1],
                    HILL_SNOW_VOLUME[2],
                    35.0_f32.to_radians(),
                ],
                detail: [
                    SNOW_MIN_FLAKE_PIXELS * snow_scale,
                    SNOW_MAX_FLAKE_PIXELS * snow_scale,
                    0.9,
                    2.0,
                ],
                cam_eye_proj,
                cam_right_off,
                cam_up_off,
                cam_fwd,
                lens: lens_reg,
                atlas: [crystal_count.max(1) as f32, srgb_flag, snow_scale, exposure],
                emitter: history.meta(),
                history: *history.samples(),
            }
        }
    }
}

struct AtlasGpu {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    crystal_count: u32,
}

struct ScratchTarget {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

/// Linear-light blending bridge for non-sRGB `*Unorm` render targets: decodes
/// `target` into a cached `Rgba8UnormSrgb` scratch texture, blends weather in
/// linear light (matching Godot Forward+), then sRGB-encodes back into `target`.
struct LinearBridge {
    blit_bgl: wgpu::BindGroupLayout,
    copy_to_srgb: wgpu::RenderPipeline,
    linear_weather: wgpu::RenderPipeline,
    encode_to_target: wgpu::RenderPipeline,
    scratch: Option<ScratchTarget>,
}

impl LinearBridge {
    fn new(
        device: &wgpu::Device,
        target_format: wgpu::TextureFormat,
        weather_shader: &wgpu::ShaderModule,
        weather_layout: &wgpu::PipelineLayout,
    ) -> Self {
        let bridge_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world weather linear bridge shader"),
            source: wgpu::ShaderSource::Wgsl(BRIDGE_SHADER.into()),
        });
        let blit_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("world weather bridge layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let blit_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world weather bridge pipeline layout"),
            bind_group_layouts: &[Some(&blit_bgl)],
            immediate_size: 0,
        });
        let make_blit = |label, entry, format| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&blit_layout),
                vertex: wgpu::VertexState {
                    module: &bridge_shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &bridge_shader,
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
        let copy_to_srgb = make_blit(
            "world weather copy to srgb",
            "fs_copy_to_srgb",
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let encode_to_target = make_blit(
            "world weather encode from srgb",
            "fs_encode_from_srgb",
            target_format,
        );
        let linear_weather = create_weather_pipeline(
            device,
            weather_shader,
            weather_layout,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        Self {
            blit_bgl,
            copy_to_srgb,
            linear_weather,
            encode_to_target,
            scratch: None,
        }
    }

    fn ensure_scratch(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let stale = self
            .scratch
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height);
        if stale {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("world weather srgb scratch"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("world weather scratch bind group"),
                layout: &self.blit_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            // Drop any previous scratch without calling destroy() so deferred GPU work stays valid.
            self.scratch = Some(ScratchTarget {
                _texture: texture,
                view,
                bind_group,
                width,
                height,
            });
        }
    }
}

fn create_weather_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("world weather pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(INSTANCE_BUFFER_LAYOUT)],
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
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_order_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("world weather depth order"),
        size: (capacity * std::mem::size_of::<f32>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// GPU overlay pass rendering Snowy Hill snow or rain over a fresh scenery texture.
pub struct Weather {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    bridge: Option<LinearBridge>,
    bind_group_layout: wgpu::BindGroupLayout,
    uniforms: wgpu::Buffer,
    order_buffer: wgpu::Buffer,
    order_capacity: usize,
    sort: SortScratch,
    order_scratch: Vec<f32>,
    crystal_sampler: wgpu::Sampler,
    atlas: Option<AtlasGpu>,
    camera: CameraFrame,
    lens: WeatherLens,
    exposure: f32,
    history: EmitterHistory,
    history_kind: Option<WeatherKind>,
}

impl Weather {
    /// Builds the weather overlay pipeline for render targets of `format`.
    ///
    /// Uses a built-in 8-crystal preblurred procedural atlas until
    /// [`Self::set_snow_atlas`] uploads an authored `snow-sprites.bin` (`KSPA`)
    /// crystal atlas.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world weather shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("world weather layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(UNIFORM_SIZE),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("world weather pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = create_weather_pipeline(device, &shader, &layout, format);
        let bridge = (!format.is_srgb())
            .then(|| LinearBridge::new(device, format, &shader, &layout));
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world weather uniforms"),
            size: UNIFORM_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let order_buffer = create_order_buffer(device, INITIAL_ORDER_CAPACITY);
        let crystal_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("world weather crystal sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            format,
            pipeline,
            bridge,
            bind_group_layout,
            uniforms,
            order_buffer,
            order_capacity: INITIAL_ORDER_CAPACITY,
            sort: SortScratch::default(),
            order_scratch: Vec::new(),
            crystal_sampler,
            atlas: None,
            camera: CameraFrame::default(),
            lens: WeatherLens::disabled(),
            exposure: HILL_EXPOSURE,
            history: EmitterHistory::default(),
            history_kind: None,
        }
    }

    /// Linear exposure applied to snow and rain before blending over
    /// already-exposed scenery. Defaults to [`HILL_EXPOSURE`].
    pub fn set_exposure(&mut self, exposure: f32) {
        self.exposure = exposure;
    }

    /// Uploads a decoded `snow-sprites.bin` (`KSPA`) crystal atlas into the
    /// `RGBA16Float` 2D array texture sampled by the snow shader.
    pub fn set_snow_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atlas: &SnowAtlas,
    ) {
        self.atlas = Some(self.upload_atlas(device, queue, atlas));
    }

    /// Updates world-space camera pose and vertical FOV to match
    /// `SnowWeather.gd::follow(cam)` and `Weather.gd` (`local_coords = false`).
    pub fn set_camera(&mut self, eye: [f32; 3], target: [f32; 3], fov_y: f32) {
        self.camera = CameraFrame::from_look_at(eye, target, fov_y);
    }

    /// Updates thin-lens focus distance (metres) and blur radius (framebuffer px)
    /// to match `Weather.gd::set_lens(focus, radius)`.
    ///
    /// When `blur_radius > 0.0`, thin-lens snow defocus is enabled (`dof_enabled = true`)
    /// and the pinhole `max_flake_pixels = 12.0` cap is lifted.
    pub fn set_lens(&mut self, focus_distance: f32, blur_radius: f32) {
        self.lens = WeatherLens::new(focus_distance, blur_radius);
    }

    /// Resets the lens to pinhole mode with no focal-plane cutoff.
    pub fn clear_lens(&mut self) {
        self.lens = WeatherLens::disabled();
    }

    fn upload_atlas(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        atlas: &SnowAtlas,
    ) -> AtlasGpu {
        let max_crystals = (device.limits().max_texture_array_layers / SNOW_BLUR_SLICES).max(1);
        let crystal_count = atlas.crystal_count.min(max_crystals).max(1);
        let layers = crystal_count * SNOW_BLUR_SLICES;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world weather snow crystal atlas"),
            size: wgpu::Extent3d {
                width: atlas.size,
                height: atlas.size,
                depth_or_array_layers: layers,
            },
            mip_level_count: atlas.levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, mip_bytes) in atlas.mips.iter().enumerate() {
            let side = atlas.mip_side(level as u32);
            let slice_bytes = (layers as usize) * (side as usize) * (side as usize) * 8;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &mip_bytes[..slice_bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(side * 8),
                    rows_per_image: Some(side),
                },
                wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: layers,
                },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("world weather snow crystal atlas view"),
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("world weather bind group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.crystal_sampler),
                },
            ],
        });
        AtlasGpu {
            _texture: texture,
            bind_group,
            crystal_count,
        }
    }

    /// Blends `kind` (`"snow"` or `"rain"`) over the existing scenery in `target`.
    ///
    /// `"none"`, unknown kinds, or non-positive intensity/opacity leave `target` untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::Texture,
        kind: &str,
        intensity: f32,
        opacity: f32,
        time: f32,
        render_scale: f32,
    ) {
        debug_assert_eq!(
            target.format(),
            self.format,
            "weather target format differs from the pipeline's"
        );
        let count = WeatherKind::parse(kind)
            .filter(|_| opacity.is_finite() && opacity > 0.0)
            .map(|kind| (kind, particle_count(kind, intensity)))
            .filter(|&(_, count)| count > 0);
        let Some((kind, count)) = count else {
            // `Weather.gd::set_weather` stops the emitter and restarts it with a
            // full preprocess when weather resumes.
            self.history.invalidate();
            self.history_kind = None;
            return;
        };
        if self.history_kind != Some(kind) {
            self.history.invalidate();
            self.history_kind = Some(kind);
        }
        self.history.record(time, emitter_pose(kind, self.camera));
        let (width, height) = (target.width(), target.height());
        if width == 0 || height == 0 {
            return;
        }
        if self.atlas.is_none() {
            let uploaded = self.upload_atlas(device, queue, procedural_atlas());
            self.atlas = Some(uploaded);
        }
        let n = count as usize;
        if n > self.order_capacity {
            let next_cap = n.next_power_of_two();
            self.order_buffer = create_order_buffer(device, next_cap);
            self.order_capacity = next_cap;
        }
        sort_back_to_front(
            kind,
            count,
            time,
            self.camera,
            &self.history,
            &mut self.sort,
            &mut self.order_scratch,
        );
        queue.write_buffer(&self.order_buffer, 0, bytemuck::cast_slice(&self.order_scratch));
        let order_bytes = (n * std::mem::size_of::<f32>()) as u64;

        let use_bridge =
            self.bridge.is_some() && target.usage().contains(wgpu::TextureUsages::TEXTURE_BINDING);
        let crystal_count = self.atlas.as_ref().expect("atlas initialized").crystal_count;
        let uniforms = uniforms_for(
            kind,
            width,
            height,
            opacity,
            time,
            count,
            self.camera,
            self.lens,
            crystal_count,
            self.format.is_srgb() || use_bridge,
            render_scale,
            self.exposure,
            &self.history,
        );
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));

        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("world weather"),
        });
        let atlas = self.atlas.as_ref().expect("atlas initialized");
        if use_bridge {
            let bridge = self.bridge.as_mut().expect("bridge initialized");
            bridge.ensure_scratch(device, width, height);
            let copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("world weather copy source"),
                layout: &bridge.blit_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                }],
            });
            let scratch = bridge.scratch.as_ref().expect("scratch initialized");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("world weather linear pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &scratch.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&bridge.copy_to_srgb);
                pass.set_bind_group(0, &copy_bg, &[]);
                pass.draw(0..3, 0..1);
                pass.set_pipeline(&bridge.linear_weather);
                pass.set_bind_group(0, &atlas.bind_group, &[]);
                pass.set_vertex_buffer(0, self.order_buffer.slice(..order_bytes));
                pass.draw(0..6, 0..count);
            }
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("world weather encode pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&bridge.encode_to_target);
                pass.set_bind_group(0, &scratch.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        } else {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("world weather pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &atlas.bind_group, &[]);
            pass.set_vertex_buffer(0, self.order_buffer.slice(..order_bytes));
            pass.draw(0..6, 0..count);
        }
        queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u32 = 64;

    fn gles_limited_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        crate::test_gpu::gles_limited_device(Some("world weather test"))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_over_scenery_sized(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        weather: &mut Weather,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        scenery: [u8; 4],
        kind: &str,
        intensity: f32,
        opacity: f32,
        time: f32,
        render_scale: f32,
    ) -> Vec<u8> {
        assert_eq!(
            (width * 4) % wgpu::COPY_BYTES_PER_ROW_ALIGNMENT,
            0,
            "test render width must be 256-byte row aligned"
        );
        let extent = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world weather test target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let background: Vec<u8> = scenery
            .into_iter()
            .cycle()
            .take((width * height * 4) as usize)
            .collect();
        queue.write_texture(
            target.as_image_copy(),
            &background,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            extent,
        );

        weather.draw(device, queue, &target, kind, intensity, opacity, time, render_scale);

        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("world weather test readback"),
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
            extent,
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

    #[allow(clippy::too_many_arguments)]
    fn render_over_scenery(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        weather: &mut Weather,
        format: wgpu::TextureFormat,
        scenery: [u8; 4],
        kind: &str,
        intensity: f32,
        opacity: f32,
        time: f32,
    ) -> Vec<u8> {
        render_over_scenery_sized(
            device, queue, weather, format, SIZE, SIZE, scenery, kind, intensity, opacity, time, 1.0,
        )
    }

    #[test]
    fn headless_gpu_hill_flight_preserves_snow_coverage_at_half_resolution() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut weather = Weather::new(&device, format);
        let sky = [32, 32, 32, 255];
        weather.set_lens(20.0, 8.0);
        // The coverage band was measured on unexposed flakes; it tracks
        // density and resolution, not Snowy Hill's tone.
        weather.set_exposure(1.0);
        // A coarser atlas mip spreads the flakes out during camera motion.
        // Compare coverage and contrast across several subpixel positions.
        let mut sample = |side: u32, scale: f32| {
            let mut visible = 0;
            let mut squared = 0_u64;
            let times = [0.0, 0.75, 1.5, 2.25, 3.0, 3.75, 4.5, 5.25];
            for time in times {
                let frame = render_over_scenery_sized(
                    &device, &queue, &mut weather, format, side, side, sky, "snow", 1.4, 0.4,
                    time, scale,
                );
                for pixel in frame.chunks_exact(4) {
                    let delta = u64::from(pixel[0].saturating_sub(sky[0]));
                    visible += usize::from(delta > 8);
                    squared += delta * delta;
                }
            }
            let area = times.len() as f64 * f64::from(side * side);
            (visible as f64 / area, (squared as f64 / area).sqrt())
        };
        let (full, contrast) = sample(1024, 1.0);
        let (half, moving_contrast) = sample(512, 0.5);
        // Wrapping falling flakes into the emitter keeps too many of them in view.
        assert!((0.0005..0.0016).contains(&full), "full coverage {full}");
        assert!((0.92..1.08).contains(&(half / full)), "full {full}, half {half}");
        assert!(
            (0.94..1.06).contains(&(moving_contrast / contrast)),
            "full contrast {contrast}, half {moving_contrast}"
        );
    }

    #[test]
    fn hill_flight_keeps_snow_size_and_blur_in_display_pixels() {
        let cam = CameraFrame::default();
        let lens = WeatherLens::new(20.0, 8.0);
        for scale in [1.0, 0.8, 0.5, 0.25] {
            let u = uniforms_for(
                WeatherKind::Snow, (1920.0 * scale) as u32, (1080.0 * scale) as u32,
                0.4, 1.25, 3489, cam, lens, 52, true, scale, HILL_EXPOSURE,
                &EmitterHistory::default(),
            );
            assert_eq!(u.atlas[2], scale);
            assert_eq!(u.detail[0] / scale, 1.0);
            assert_eq!(u.detail[1] / scale, 12.0);
            assert_eq!(u.lens[1] / scale, 8.0);
            assert_eq!(u.lens[0], 20.0);
            assert_eq!(u.viewport[2..], [1.25, 0.4]);
        }
    }

    #[test]
    fn hill_snow_falls_out_of_the_emission_box_under_gravity() {
        let camera = CameraFrame::default();
        for id in 0..128 {
            // Sample each flake at age six seconds, halfway through its life.
            let time = (1.5 - rand01(id, 0)) * SNOW_LIFETIME;
            let (relative, _, spawn) = particle_base_position(id, WeatherKind::Snow, time, camera);
            let drop = spawn - (relative[1] + camera.eye[1]);
            let speed = 1.2 + 1.4 * rand01(id, 1);
            let spread = rand01(id, 6) * 25.0_f32.to_radians();
            let expected = speed * spread.cos() * 6.0 + 0.5 * 1.1 * 36.0;
            assert!((drop - expected).abs() < 1e-4, "flake {id} fell {drop} m");
        }
    }

    #[test]
    fn uniforms_match_snow_weather_gd_and_encode_srgb_cleanly() {
        assert_eq!(UNIFORM_SIZE, 192 + 16 + 16 * EMITTER_HISTORY as u64);
        assert!(UNIFORM_SIZE <= 16 << 10, "GLES 3.0 uniform block limit");
        assert!(SHADER.contains(&format!("array<vec4<f32>, {EMITTER_HISTORY}>")));
        let cam = CameraFrame::default();
        let lens = WeatherLens::new(20.0, 8.0);
        let history = stationary_history(WeatherKind::Snow, 1.25, cam);

        let rain_unorm = uniforms_for(
            WeatherKind::Rain, 800, 600, 1.5, 2.0, 900, cam, lens, 8, false, 1.0, HILL_EXPOSURE,
            &history,
        );
        assert_eq!(rain_unorm.viewport, [800.0, 600.0, 2.0, 1.0]);
        // Weather.gd's sRGB albedo, decoded once; the shader encodes per target.
        let rain_linear = [0.72, 0.80, 0.95].map(srgb_to_linear);
        assert_eq!(rain_unorm.color_mode[..3], rain_linear);
        assert_eq!(rain_unorm.color_mode[3], 0.0);
        assert_eq!(rain_unorm.atlas[3], HILL_EXPOSURE);
        assert_eq!(rain_unorm.volume[..3], KIT_BOX);
        assert_eq!(rain_unorm.cam_up_off[3], RAIN_OFFSET_Z);

        let rain_srgb = uniforms_for(
            WeatherKind::Rain, 800, 600, 0.5, f32::NAN, 900, cam, lens, 8, true, 1.0,
            HILL_EXPOSURE, &history,
        );
        assert_eq!(rain_srgb.viewport, [800.0, 600.0, 0.0, 0.5]);
        assert_eq!(rain_srgb.color_mode, rain_unorm.color_mode);
        assert!(rain_srgb.color_mode[2] > rain_srgb.color_mode[0]);
        assert_eq!(rain_srgb.atlas[1], 1.0);
        assert_eq!(rain_unorm.atlas[1], 0.0);

        let snow = uniforms_for(
            WeatherKind::Snow, 1920, 1080, 0.4, 1.25, 3489, cam, lens, 52, true, 1.0,
            HILL_EXPOSURE, &history,
        );
        assert_eq!(snow.motion, [12.0, 1.2, 2.6, -1.1]);
        assert_eq!(snow.shape[0], 0.015);
        assert_eq!(snow.shape[1], 0.045);
        assert_eq!(snow.volume[..3], HILL_SNOW_VOLUME);
        assert_eq!(snow.detail[0], 1.0);
        assert_eq!(snow.detail[1], 12.0);
        assert_eq!(snow.cam_up_off[3], SNOW_OFFSET_Z);
        assert_eq!(snow.lens, [20.0, 8.0, 1.0, 3489.0]);
        assert_eq!(snow.atlas, [52.0, 1.0, 1.0, HILL_EXPOSURE]);
        assert_eq!(snow.emitter, history.meta());
        assert_eq!(&snow.history, history.samples());
        // `lighting.json` exposure -1.8 EV, as tools/bake_hill.py bakes it.
        assert!((HILL_EXPOSURE - 2_f32.powf(-1.8)).abs() < 1e-6);
        // Non-finite or negative exposure must not reach the shader.
        let bad = |exposure| {
            uniforms_for(
                WeatherKind::Snow, 64, 64, 0.4, 0.0, 1, cam, lens, 1, true, 1.0, exposure,
                &history,
            )
            .atlas[3]
        };
        assert_eq!(bad(f32::NAN), 1.0);
        assert_eq!(bad(f32::INFINITY), 1.0);
        assert_eq!(bad(-2.0), 0.0);
    }

    // Godot multiplies the whole 3D buffer, unshaded weather included, by
    // `tonemap_exposure` (Godot 4.8 `tonemap.glsl`, `color.rgb *= exposure`;
    // Snowy Hill's `lighting.json` exposure -1.8 EV, used by both the scenery and
    // ink environments). Over black, the exposed frame must be the unexposed
    // one scaled by `2^-1.8` in linear light. Bgra8Unorm is the macOS wgpu
    // surface format and takes the linear bridge.
    #[test]
    fn headless_gpu_weather_takes_hill_exposure_in_linear_light() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        const VIEW: u32 = 256;
        let black = [0u8, 0, 0, 255];
        let linear_sum = |frame: &[u8]| -> f64 {
            frame
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .map(|c| f64::from(srgb_to_linear(f32::from(c) / 255.0)))
                .sum()
        };
        for format in [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Bgra8Unorm] {
            for kind in ["snow", "rain"] {
                let mut weather = Weather::new(&device, format);
                weather.set_lens(20.0, 0.0);
                let frame = |weather: &mut Weather| {
                    render_over_scenery_sized(
                        &device, &queue, weather, format, VIEW, VIEW, black, kind, 2.0, 1.0,
                        1.0, 1.0,
                    )
                };
                let hill = frame(&mut weather);
                weather.set_exposure(1.0);
                let unexposed = frame(&mut weather);
                let (hill_sum, unexposed_sum) = (linear_sum(&hill), linear_sum(&unexposed));
                assert!(unexposed_sum > 1.0, "{kind} {format:?} drew too little: {unexposed_sum}");
                let ratio = hill_sum / unexposed_sum;
                assert!(
                    (ratio - f64::from(HILL_EXPOSURE)).abs() < 0.02,
                    "{kind} {format:?}: exposed/unexposed linear ratio {ratio}"
                );
                // Alpha coverage is unchanged; only radiance scales.
                let lit = |f: &[u8]| f.chunks_exact(4).filter(|p| p[..3] != black[..3]).count();
                assert!(lit(&hill) <= lit(&unexposed));
                assert!(hill.chunks_exact(4).all(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn headless_gpu_none_and_zero_leave_scenery_unchanged() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut weather = Weather::new(&device, format);
        let scenery = [28u8, 36, 48, 255];
        let expected: Vec<u8> = scenery
            .into_iter()
            .cycle()
            .take((SIZE * SIZE * 4) as usize)
            .collect();

        for (kind, intensity, opacity) in [
            ("none", 1.4, 0.5),
            ("unknown", 1.4, 0.5),
            ("rain", 0.0, 0.5),
            ("snow", 1.4, 0.0),
        ] {
            let pixels = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, kind, intensity, opacity, 1.0,
            );
            assert_eq!(pixels, expected, "scenery altered for {kind}");
        }
    }

    #[test]
    #[ignore = "requires a local Snowy Hill snow-sprites.bin and GPU"]
    fn authored_snow_moves_over_the_hill_sky() {
        let file = std::fs::File::open(std::env::var_os("WORLD_SNOW_ATLAS").unwrap()).unwrap();
        let atlas = SnowAtlas::decode_reader(file).unwrap();
        let (device, queue) = gles_limited_device().expect("GPU adapter");
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut weather = Weather::new(&device, format);
        weather.set_snow_atlas(&device, &queue, &atlas);
        let sky = [23, 23, 25, 255];
        let mut capture = |time| {
            render_over_scenery(&device, &queue, &mut weather, format, sky, "snow", 1.4, 0.4, time)
        };
        let first = capture(0.);
        let next = capture(0.5);
        assert!(first.chunks_exact(4).any(|p| p[0] > sky[0] + 2));
        assert!(first.chunks_exact(4).any(|p| p == sky));
        assert_ne!(first, next);
    }

    #[test]
    fn headless_gpu_snow_and_rain_overlay_fresh_scenery_and_animate() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let scenery = [24u8, 30, 42, 255];

        for format in [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        ] {
            let mut weather = Weather::new(&device, format);

            let snow_t0 = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.85, 0.0,
            );
            let snow_t1 = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.85, 1.5,
            );
            let snow_lit = snow_t0
                .chunks_exact(4)
                .filter(|p| p[0] > scenery[0] + 2 && p[1] > scenery[1] + 2 && p[2] > scenery[2] + 2)
                .count();
            let snow_bg = snow_t0.chunks_exact(4).filter(|p| *p == scenery).count();
            assert!(snow_lit > 0, "snow drew no visible flakes in {format:?}");
            assert!(snow_bg > 0, "snow overwrote entire scenery in {format:?}");
            assert!(snow_t0.chunks_exact(4).all(|p| p[3] == 255));
            assert_ne!(snow_t0, snow_t1, "snow did not animate in {format:?}");

            let rain_t0 = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, "rain", 2.0, 0.85, 0.0,
            );
            let rain_t1 = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, "rain", 2.0, 0.85, 0.5,
            );
            let rain_lit: Vec<_> = rain_t0
                .chunks_exact(4)
                .filter(|p| p[2] > scenery[2] + 4)
                .collect();
            let rain_bg = rain_t0.chunks_exact(4).filter(|p| *p == scenery).count();
            assert!(!rain_lit.is_empty(), "rain drew no visible streaks in {format:?}");
            assert!(rain_bg > 0, "rain overwrote entire scenery in {format:?}");
            assert!(
                rain_lit.iter().all(|p| p[2] >= p[0]),
                "rain streaks should preserve cool blue tint in {format:?}"
            );
            assert!(rain_t0.chunks_exact(4).all(|p| p[3] == 255));
            assert_ne!(rain_t0, rain_t1, "rain did not animate in {format:?}");
        }
    }

    #[test]
    fn headless_gpu_snow_lens_cutoff_defocus_and_camera_pitch() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let scenery = [20u8, 24, 34, 255];
        let expected: Vec<u8> = scenery
            .into_iter()
            .cycle()
            .take((SIZE * SIZE * 4) as usize)
            .collect();

        let mut weather = Weather::new(&device, format);
        weather.set_snow_atlas(&device, &queue, procedural_atlas());

        // Focal plane at near clip (0.05 m) cuts off every flake behind 0.0525 m (`snow.gdshader:52`).
        weather.set_lens(0.05, 0.0);
        let cut = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        assert_eq!(cut, expected, "flakes behind focal plane must be culled");

        // Pinhole vs thin-lens DoF at focus = 20 m, blur_radius = 8 px (`snow-rendering-options.md`).
        weather.set_lens(20.0, 0.0);
        let pinhole = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        weather.set_lens(20.0, 8.0);
        let defocused = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        assert_ne!(pinhole, expected, "pinhole snow must draw visible flakes");
        assert_ne!(defocused, expected, "defocused snow must draw visible flakes");
        assert_ne!(pinhole, defocused, "thin-lens DoF must alter foreground snow blur");

        // Camera pitch changes projection of the horizon-aligned snow volume.
        weather.set_camera([0.0, 2.0, 20.0], [0.0, -4.0, 0.0], 0.95);
        let pitched = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        assert_ne!(pitched, defocused, "camera pitch/FOV must update snow projection");
    }

    fn synthetic_tinted_kspa(rgb_lin: [f32; 3]) -> Vec<u8> {
        use graffitty_world_core::weather::{
            SNOW_ATLAS_LEVELS, SNOW_ATLAS_MAGIC, SNOW_ATLAS_SIZE, f32_to_f16,
        };
        let mut blob = Vec::new();
        blob.extend_from_slice(&SNOW_ATLAS_MAGIC);
        blob.extend_from_slice(&SNOW_ATLAS_SIZE.to_le_bytes());
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&SNOW_ATLAS_LEVELS.to_le_bytes());

        let px = [
            f32_to_f16(rgb_lin[0]).to_le_bytes(),
            f32_to_f16(rgb_lin[1]).to_le_bytes(),
            f32_to_f16(rgb_lin[2]).to_le_bytes(),
            f32_to_f16(1.0).to_le_bytes(),
        ];
        let zero = [0u8; 8];
        let mut side = SNOW_ATLAS_SIZE as usize;
        for _ in 0..SNOW_ATLAS_LEVELS {
            for _layer in 0..SNOW_BLUR_SLICES {
                for y in 0..side {
                    for x in 0..side {
                        let border = side > 2 && (x == 0 || y == 0 || x + 1 == side || y + 1 == side);
                        if border {
                            blob.extend_from_slice(&zero);
                        } else {
                            for ch in px {
                                blob.extend_from_slice(&ch);
                            }
                        }
                    }
                }
            }
            side = (side / 2).max(1);
        }
        blob
    }

    #[test]
    fn headless_gpu_set_snow_atlas_uses_decoded_kspa_and_real_hill_sprites() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let scenery = [20u8, 20, 20, 255];

        // 1. Custom warm-amber KSPA decoded via decode_reader must tint flakes R > B.
        let blob = synthetic_tinted_kspa([0.95, 0.35, 0.02]);
        let custom = SnowAtlas::decode_reader(blob.as_slice()).expect("decode custom KSPA");
        let mut weather = Weather::new(&device, format);
        weather.set_snow_atlas(&device, &queue, &custom);
        let warm = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        let warm_lit: Vec<_> = warm
            .chunks_exact(4)
            .filter(|p| p[0] > scenery[0] + 6)
            .collect();
        assert!(!warm_lit.is_empty(), "custom KSPA atlas drew no visible flakes");
        assert!(
            warm_lit.iter().all(|p| p[0] > p[2]),
            "custom warm KSPA atlas must override cool procedural fallback"
        );

        // 2. When real Snowy Hill snow-sprites.bin is present locally, verify all 208 layers upload
        //    within GLES 3.0 limits and render in both pinhole and thin-lens DoF modes.
        let real = std::env::var_os("WORLD_SNOW_ATLAS").and_then(|path| std::fs::File::open(path).ok());
        if let Some(file) = real {
            let real = SnowAtlas::decode_reader(file).expect("decode real snow-sprites.bin");
            assert_eq!(real.crystal_count, 52);
            weather.set_snow_atlas(&device, &queue, &real);
            weather.set_lens(20.0, 0.0);
            let pinhole = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, "snow", 1.4, 0.85, 1.0,
            );
            weather.set_lens(20.0, 8.0);
            let dof = render_over_scenery(
                &device, &queue, &mut weather, format, scenery, "snow", 1.4, 0.85, 1.0,
            );
            let expected: Vec<u8> = scenery
                .into_iter()
                .cycle()
                .take((SIZE * SIZE * 4) as usize)
                .collect();
            assert_ne!(pinhole, expected, "real snow-sprites.bin drew no pinhole flakes");
            assert_ne!(dof, expected, "real snow-sprites.bin drew no DoF flakes");
            assert_ne!(pinhole, dof, "real snow-sprites.bin DoF must differ from pinhole");
        }
    }

    #[test]
    fn headless_gpu_snow_world_space_yaw_and_translation_parallax() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let scenery = [20u8, 24, 34, 255];

        let mut weather = Weather::new(&device, format);
        weather.set_lens(20.0, 0.0);

        // Level view facing -Z from origin.
        weather.set_camera([0.0, 2.0, 0.0], [0.0, 2.0, -20.0], DEFAULT_HILL_FOV_Y);
        let base = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );

        // Pure yaw turn (same eye, same zero pitch, turned 35 deg right): world-anchored
        // snow (`local_coords = false`) must sweep across the view rather than stay glued.
        let yaw = 35.0_f32.to_radians();
        weather.set_camera(
            [0.0, 2.0, 0.0],
            [20.0 * yaw.sin(), 2.0, -20.0 * yaw.cos()],
            DEFAULT_HILL_FOV_Y,
        );
        let yawed = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        assert_ne!(base, yawed, "pure camera yaw must produce world-space snow parallax");

        // Pure forward translation (same facing -Z, same zero pitch, moved 4 m forward):
        // flakes must advance in depth toward the camera.
        weather.set_camera([0.0, 2.0, -4.0], [0.0, 2.0, -24.0], DEFAULT_HILL_FOV_Y);
        let translated = render_over_scenery(
            &device, &queue, &mut weather, format, scenery, "snow", 2.0, 0.9, 1.0,
        );
        assert_ne!(
            base, translated,
            "pure camera translation must produce world-space snow parallax"
        );
    }

    /// A level camera flying along -Z at `speed` m/s from `start` to `stop`.
    fn flight(time: f32, start: f32, stop: f32, speed: f32) -> CameraFrame {
        let z = -speed * (time.clamp(start, stop) - start);
        CameraFrame::from_look_at([0.0, 2.0, z], [0.0, 2.0, z - 20.0], DEFAULT_HILL_FOV_Y)
    }

    fn snow_in_world(history: &EmitterHistory, time: f32, camera: CameraFrame) -> Vec<[f32; 3]> {
        let count = particle_count(WeatherKind::Snow, 1.4);
        let position = position_for_frame(WeatherKind::Snow, time, camera, history);
        (0..count)
            .map(|id| {
                let (rel, _, _) = position(ParticleSeed::new(id, WeatherKind::Snow));
                std::array::from_fn(|axis| rel[axis] + camera.eye[axis])
            })
            .collect()
    }

    /// Share of flakes inside the camera's current box, horizontally.
    fn share_in_current_box(flakes: &[[f32; 3]], camera: CameraFrame) -> f32 {
        let pose = emitter_pose(WeatherKind::Snow, camera);
        let (ahead, right) = (pose.ahead(), pose.right());
        let half = HILL_SNOW_VOLUME[0] * 0.5 + 1e-3;
        let inside = flakes
            .iter()
            .filter(|p| {
                let d = [p[0] - pose.centre[0], p[2] - pose.centre[2]];
                (d[0] * ahead[0] + d[1] * ahead[1]).abs() <= half
                    && (d[0] * right[0] + d[1] * right[1]).abs() <= half
            })
            .count();
        inside as f32 / flakes.len() as f32
    }

    #[test]
    fn steady_flight_leaves_older_snow_behind_like_godot() {
        let camera = flight(20.0, 0.0, 30.0, 20.0);
        let still = stationary_history(WeatherKind::Snow, 20.0, camera);
        assert_eq!(share_in_current_box(&snow_in_world(&still, 20.0, camera), camera), 1.0);

        let mut history = EmitterHistory::default();
        for frame in 0..=20 * 60 {
            let time = frame as f32 / 60.0;
            history.record(time, emitter_pose(WeatherKind::Snow, flight(time, 0.0, 30.0, 20.0)));
        }
        // A flake of age `a` fell from a box `20 a` m back. Averaged over the
        // 12 s lifetime, (36 / 20) / 2 / 12 = 7.5% stay in the 36 m box.
        let share = share_in_current_box(&snow_in_world(&history, 20.0, camera), camera);
        assert!((0.05..0.10).contains(&share), "{share} of the snow kept up with the camera");
    }

    #[test]
    fn snow_does_not_jump_when_the_camera_starts_or_stops() {
        let mut history = EmitterHistory::default();
        let mut previous: Option<(f32, Vec<[f32; 3]>)> = None;
        let mut worst = 0;
        // Rest, an instant 20 m/s flight from 4 s to 9 s, then rest.
        for frame in 0..=14 * 60 {
            let time = frame as f32 / 60.0;
            let camera = flight(time, 4.0, 9.0, 20.0);
            history.record(time, emitter_pose(WeatherKind::Snow, camera));
            let flakes = snow_in_world(&history, time, camera);
            if let Some((before, last)) = &previous {
                let jumps = flakes
                    .iter()
                    .zip(last)
                    .enumerate()
                    .filter(|&(id, (now, then))| {
                        let phase = rand01(id as u32, 0);
                        let age = |t: f32| {
                            let raw = t / SNOW_LIFETIME + phase;
                            raw - raw.floor()
                        };
                        let moved = (0..3).map(|i| (now[i] - then[i]).powi(2)).sum::<f32>();
                        // A respawned flake starts a new life elsewhere.
                        age(time) > age(*before) && moved > 0.25
                    })
                    .count();
                worst = worst.max(jumps);
            }
            previous = Some((time, flakes));
        }
        // Only flakes drifting over a box side wrap now. Wrapping around the
        // moving camera popped about 32 flakes a frame at 20 m/s.
        assert!(worst <= 12, "{worst} flakes jumped more than 0.5 m in one frame");
    }

    #[test]
    fn horizon_aligned_volume_preserves_depth_and_height_bounds_across_yaw() {
        let eye = [5.0_f32, 3.0, -8.0];
        for deg in [0.0_f32, 45.0, 90.0, 145.0] {
            let rad = deg.to_radians();
            let target = [eye[0] + 20.0 * rad.sin(), eye[1], eye[2] - 20.0 * rad.cos()];
            let cam = CameraFrame::from_look_at(eye, target, DEFAULT_HILL_FOV_Y);
            let pose = emitter_pose(WeatherKind::Snow, cam);
            let (ahead, right) = (pose.ahead(), pose.right());
            // Snow: 36x18x36 m aligned to camera heading, +18 m ahead, +7 m vertical offset.
            for id in 0..512u32 {
                let (rel, depth, spawn_y) = particle_base_position(id, WeatherKind::Snow, 1.25, cam);
                let along = rel[0] * ahead[0] + rel[2] * ahead[1];
                let across = rel[0] * right[0] + rel[2] * right[1];
                assert!(
                    (-1e-3..=HILL_SNOW_VOLUME[2] + 1e-3).contains(&along),
                    "yaw={deg}: snow depth along ahead out of [0, 36]: {along}"
                );
                assert!(
                    across.abs() <= HILL_SNOW_VOLUME[0] * 0.5 + 1e-3,
                    "yaw={deg}: snow across out of [-18, 18]: {across}"
                );
                assert!(
                    (depth - along).abs() < 1e-3,
                    "level camera depth must match horizon-aligned ahead distance"
                );
                let min_spawn_y = eye[1] + EMITTER_OFFSET_Y - HILL_SNOW_VOLUME[1] * 0.5;
                let max_spawn_y = eye[1] + EMITTER_OFFSET_Y + HILL_SNOW_VOLUME[1] * 0.5;
                assert!(
                    (min_spawn_y - 1e-3..=max_spawn_y + 1e-3).contains(&spawn_y),
                    "snow spawn_y={spawn_y} outside [{min_spawn_y}, {max_spawn_y}]"
                );
                assert!(
                    rel[1] <= max_spawn_y - eye[1] + 1e-3,
                    "falling snow must not rise above spawn ceiling"
                );
            }
            // Rain: 26 m wide across screen, 14 m deep centered +6 m ahead (`[-1, 13] m`).
            for id in 0..256u32 {
                let (rel, _, _) = particle_base_position(id, WeatherKind::Rain, 0.4, cam);
                let along = rel[0] * ahead[0] + rel[2] * ahead[1];
                let across = rel[0] * right[0] + rel[2] * right[1];
                assert!(
                    (RAIN_OFFSET_Z - KIT_BOX[2] * 0.5 - 1e-3..=RAIN_OFFSET_Z + KIT_BOX[2] * 0.5 + 1e-3)
                        .contains(&along),
                    "yaw={deg}: rain ahead depth out of [-1, 13]: {along}"
                );
                assert!(
                    across.abs() <= KIT_BOX[0] * 0.5 + 1e-3,
                    "yaw={deg}: rain across width out of [-13, 13]: {across}"
                );
            }
        }
    }

    #[test]
    fn changing_weather_and_intensity_matches_a_fresh_particle_sort() {
        let mut cache = SortScratch::default();
        let mut order = Vec::new();
        let camera = CameraFrame::default();
        for (kind, count) in [
            (WeatherKind::Snow, 256),
            (WeatherKind::Snow, 32),
            (WeatherKind::Snow, 512),
            (WeatherKind::Rain, 300),
            (WeatherKind::Snow, 300),
        ] {
            let history = stationary_history(kind, 1.25, camera);
            sort_back_to_front(kind, count, 1.25, camera, &history, &mut cache, &mut order);
            let mut fresh = Vec::new();
            let mut scratch = SortScratch::default();
            sort_back_to_front(kind, count, 1.25, camera, &history, &mut scratch, &mut fresh);
            assert_eq!(order, fresh);
            assert_eq!(cache.bins.len(), count as usize);
        }
    }

    #[test]
    fn back_to_front_depth_order_matches_view_depth() {
        let cameras = [
            CameraFrame::from_look_at([0.0, 2.0, 0.0], [0.0, 2.0, -20.0], DEFAULT_HILL_FOV_Y),
            CameraFrame::from_look_at([4.0, 5.0, 12.0], [18.0, 1.0, -2.0], DEFAULT_HILL_FOV_Y),
        ];
        let mut sort = SortScratch::default();
        let mut order = Vec::new();
        for kind in [WeatherKind::Snow, WeatherKind::Rain] {
            let count = 1024u32;
            let max_depth = match kind {
                WeatherKind::Rain => RAIN_OFFSET_Z + KIT_BOX[2] * 0.5 + 8.0,
                WeatherKind::Snow => SNOW_OFFSET_Z + HILL_SNOW_VOLUME[2] * 0.5 + 8.0,
            };
            let bin_width = max_depth / (DEPTH_BINS as f32);
            for cam in cameras {
                let history = stationary_history(kind, 1.75, cam);
                sort_back_to_front(kind, count, 1.75, cam, &history, &mut sort, &mut order);
                assert_eq!(order.len(), count as usize);
                // Every ID appears exactly once.
                let mut seen = vec![false; count as usize];
                let mut prev_depth = max_depth;
                for &id_f in &order {
                    let id = (id_f + 0.5) as u32;
                    assert!(!seen[id as usize], "duplicate particle id {id}");
                    seen[id as usize] = true;
                    let (_, depth, _) = particle_base_position(id, kind, 1.75, cam);
                    let clamped = depth.clamp(0.0, max_depth);
                    assert!(
                        clamped <= prev_depth + bin_width + 1e-3,
                        "draw order reversed by more than one depth bin: prev={prev_depth}, curr={clamped}"
                    );
                    prev_depth = prev_depth.min(clamped);
                }
                assert!(seen.into_iter().all(|v| v));
            }
        }
    }

    #[test]
    fn headless_gpu_unorm_matches_srgb_linear_blending_parity() {
        let Some((device, queue)) = gles_limited_device() else {
            eprintln!("skipped: no GPU adapter");
            return;
        };
        // Use a realistic viewport height so Snowy Hill's framebuffer-pixel CoC
        // (`blur_radius = 8 px`, `snow.gdshader:35`) matches real thin-lens
        // foreground optics instead of being culled by 64px sub-pixel `lit`.
        const VIEW_SIZE: u32 = 512;
        let sky = [23u8, 23, 25, 255];
        let sky_bgra = [sky[2], sky[1], sky[0], sky[3]];
        let mut rendered = Vec::new();
        for blur in [0.0_f32, 8.0] {
            let mut unorm_w = Weather::new(&device, wgpu::TextureFormat::Rgba8Unorm);
            let mut bgra_w = Weather::new(&device, wgpu::TextureFormat::Bgra8Unorm);
            let mut srgb_w = Weather::new(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
            for w in [&mut unorm_w, &mut bgra_w, &mut srgb_w] {
                w.set_snow_atlas(&device, &queue, procedural_atlas());
                w.set_lens(20.0, blur);
            }
            let unorm = render_over_scenery_sized(
                &device,
                &queue,
                &mut unorm_w,
                wgpu::TextureFormat::Rgba8Unorm,
                VIEW_SIZE,
                VIEW_SIZE,
                sky,
                "snow",
                1.4,
                0.4,
                1.0,
                1.0,
            );
            let bgra = render_over_scenery_sized(
                &device,
                &queue,
                &mut bgra_w,
                wgpu::TextureFormat::Bgra8Unorm,
                VIEW_SIZE,
                VIEW_SIZE,
                sky_bgra,
                "snow",
                1.4,
                0.4,
                1.0,
                1.0,
            );
            let srgb = render_over_scenery_sized(
                &device,
                &queue,
                &mut srgb_w,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                VIEW_SIZE,
                VIEW_SIZE,
                sky,
                "snow",
                1.4,
                0.4,
                1.0,
                1.0,
            );
            let unorm_max = unorm.chunks_exact(4).map(|p| p[0]).max().unwrap_or(0);
            let srgb_max = srgb.chunks_exact(4).map(|p| p[0]).max().unwrap_or(0);
            let max_diff = unorm
                .iter()
                .zip(srgb.iter())
                .map(|(&a, &b)| a.abs_diff(b))
                .max()
                .unwrap_or(0);
            let bgra_max_diff = bgra
                .chunks_exact(4)
                .zip(srgb.chunks_exact(4))
                .flat_map(|(b, s)| [
                    b[2].abs_diff(s[0]),
                    b[1].abs_diff(s[1]),
                    b[0].abs_diff(s[2]),
                    b[3].abs_diff(s[3]),
                ])
                .max()
                .unwrap_or(0);
            assert!(
                unorm_max > sky[0] + 4 && srgb_max > sky[0] + 4,
                "blur={blur}: expected visible flakes over dark Snowy Hill sky (unorm_max={unorm_max}, srgb_max={srgb_max})"
            );
            assert!(
                unorm.chunks_exact(4).any(|p| p == sky),
                "blur={blur}: untouched dark sky pixels must stay exact"
            );
            assert!(
                max_diff <= 2,
                "blur={blur}: Rgba8Unorm must match Rgba8UnormSrgb linear blend (max channel diff={max_diff})"
            );
            assert!(
                bgra_max_diff <= 2,
                "blur={blur}: Bgra8Unorm must match Rgba8UnormSrgb linear blend (max channel diff={bgra_max_diff})"
            );
            rendered.push(unorm);
        }
        assert_ne!(
            rendered[0], rendered[1],
            "thin-lens DoF (blur=8) must differ from pinhole (blur=0) in linear bridge output"
        );

        // Targets without TEXTURE_BINDING fall back cleanly without panicking.
        let mut fallback = Weather::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        let no_bind = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("world weather fallback target"),
            size: wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        fallback.draw(&device, &queue, &no_bind, "snow", 1.4, 0.4, 1.0, 1.0);
    }
}
