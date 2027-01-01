//! Flat 3D multi-pass wgpu renderer: 4-level separable sigma=1.5 Gaussian DoF
//! pyramid + `flat_world.wgsl` wall pass in one command encoder.
use super::Uniforms;
use crate::layer_pass_wgpu::pool::{Kind, Policy, TargetPool};
use gpui_wgpu::{LayerCommands, wgpu};
use std::cell::RefCell;
use std::rc::Rc;

#[cfg(any(target_os = "android", target_os = "ios"))]
const POOL_RING: usize = 2;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const POOL_RING: usize = 4;

const OUTPUT_POOL_POLICY: Policy = Policy {
    min_outputs: POOL_RING,
    max_outputs: POOL_RING,
    max_temps: 1,
    max_pixels: u64::MAX,
};

const BLUR_WGSL: &str = r#"
struct BlurPass {
    region: vec4<f32>,
    axis: vec4<f32>,
    output_size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> pass_u: BlurPass;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var lin: sampler;

@vertex
fn blur_vertex(@builtin(vertex_index) corner: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(corner & 1u), f32(corner >> 1u));
    return vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn premul_srgb_to_linear(c: vec4<f32>) -> vec4<f32> {
    if (c.a <= 1e-5) { return vec4<f32>(0.0); }
    return vec4<f32>(srgb_to_linear(clamp(c.rgb / c.a, vec3<f32>(0.0), vec3<f32>(1.0))) * c.a, c.a);
}

// `pass_u.axis.w`: 0 = already linear, 1 = premul sRGB, 2 = sRGB-encoded premul linear.
fn sample_src(texel: vec2<f32>, low: vec2<f32>, high: vec2<f32>, dim: vec2<f32>) -> vec4<f32> {
    let c = textureSampleLevel(src, lin, clamp(texel, low, high) / dim, 0.0);
    if (pass_u.axis.w > 1.5) {
        return vec4<f32>(srgb_to_linear(max(c.rgb, vec3<f32>(0.0))), c.a);
    }
    if (pass_u.axis.w > 0.5) {
        return premul_srgb_to_linear(c);
    }
    return c;
}

@fragment
fn blur_ink(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = position.xy / max(pass_u.output_size.xy, vec2<f32>(1.0));
    let center = pass_u.region.xy + uv * pass_u.region.zw;
    let low = pass_u.region.xy + vec2<f32>(0.5);
    let high = pass_u.region.xy + pass_u.region.zw - vec2<f32>(0.5);
    let dim = max(vec2<f32>(textureDimensions(src)), vec2<f32>(1.0));
    let step = pass_u.axis.xy;
    if (pass_u.axis.z < 0.5) {
        var sum = sample_src(center, low, high, dim) * 0.26656;
        sum += (sample_src(center - step * 1.0, low, high, dim) + sample_src(center + step * 1.0, low, high, dim)) * 0.21344;
        sum += (sample_src(center - step * 2.0, low, high, dim) + sample_src(center + step * 2.0, low, high, dim)) * 0.10959;
        sum += (sample_src(center - step * 3.0, low, high, dim) + sample_src(center + step * 3.0, low, high, dim)) * 0.03607;
        sum += (sample_src(center - step * 4.0, low, high, dim) + sample_src(center + step * 4.0, low, high, dim)) * 0.00761;
        return sum / 0.99998;
    } else {
        var sum = sample_src(center, low, high, dim) * 0.26656;
        sum += (sample_src(center - step * 1.339256, low, high, dim) + sample_src(center + step * 1.339256, low, high, dim)) * 0.32303;
        sum += (sample_src(center - step * 3.174222, low, high, dim) + sample_src(center + step * 3.174222, low, high, dim)) * 0.04368;
        return sum / 0.99998;
    }
}
"#;

#[repr(C)]
#[derive(Clone, Copy)]
struct BlurUniforms {
    region: [f32; 4],
    axis: [f32; 4],
    output_size: [f32; 4],
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

struct State {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    blur_format: wgpu::TextureFormat,
    sampler: wgpu::Sampler,
    blur_layout: wgpu::BindGroupLayout,
    blur_pipeline: wgpu::RenderPipeline,
    wall_layout: wgpu::BindGroupLayout,
    wall_pipeline: wgpu::RenderPipeline,
    size: [u32; 2],
    outputs: TargetPool<(), wgpu::Texture, wgpu::TextureView>,
    temp_h: Vec<Target>,
    blur_v: Vec<Target>,
    blur_buffers: [wgpu::Buffer; 8],
    blur_groups: [Option<wgpu::BindGroup>; 8],
    blur_params: [Option<BlurUniforms>; 8],
    wall_buffer: wgpu::Buffer,
}

fn alloc_target(device: &wgpu::Device, format: wgpu::TextureFormat, label: &str, size: [u32; 2]) -> Target {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size[0].max(1), height: size[1].max(1), depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
            | if cfg!(test) { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() },
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Target { texture, view }
}

fn bytes_of<T: Copy>(value: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts((value as *const T).cast(), std::mem::size_of::<T>()) }
}

// GLES without half-float color attachments still supports sRGB. Hardware
// encodes on write and decodes before sampling, keeping the blur in linear light.
fn blur_format(half_float: bool) -> wgpu::TextureFormat {
    if half_float {
        wgpu::TextureFormat::Rgba16Float
    } else {
        wgpu::TextureFormat::Rgba8UnormSrgb
    }
}

// Match the pyramid branches of `layer_ink` in `flat_world.wgsl`. Only a
// front-facing, unwarped sheet has a constant depth and texel footprint; any
// tilt, warp, non-finite or degenerate input conservatively uses all 4 levels.
fn pyramid_levels(u: &Uniforms) -> usize {
    if !u.lens[0].is_finite() || !u.lens[1].is_finite() || !u.lens[2].is_finite() {
        return 4;
    }
    if u.lens[1] <= 0. || u.lens[2] <= 0.45 {
        return 0;
    }
    if !u.forward[2].is_finite()
        || !u.right[0].is_finite()
        || !u.right[1].is_finite()
        || !u.right[2].is_finite()
        || !u.up[0].is_finite()
        || !u.up[1].is_finite()
        || !u.up[2].is_finite()
        || !u.eye[2].is_finite()
        || u.forward[2] != -1.
        || u.right[2] != 0.
        || u.up[2] != 0.
        || u.eye[2] < 0.01
    {
        return 4;
    }
    let radius = ((1. - u.lens[0] / u.eye[2]).abs() * u.lens[1]).min(u.lens[2]);
    if !radius.is_finite() {
        return 4;
    }
    if radius < 0.44 {
        return 0;
    }
    if u.saddle[3] > 0. || !u.saddle[3].is_finite() || u.wave_params[0] != 0. || u.wave_meta[0] > 0 {
        return 4;
    }
    if u.extent.iter().any(|v| !v.is_finite() || *v <= 0.)
        || !u.rect[2].is_finite()
        || !u.rect[3].is_finite()
        || !u.viewport[2].is_finite()
        || !u.viewport[3].is_finite()
    {
        return 4;
    }
    if !u.edge_shadow[2].is_finite() || !u.edge_shadow[3].is_finite() {
        return 4;
    }
    let span_x = 1. - 2. * u.edge_shadow[2].max(0.);
    let span_y = 1. - 2. * u.edge_shadow[3].max(0.);
    if span_x <= 1e-4 || span_y <= 1e-4 {
        return 4;
    }
    let sx = (u.viewport[2] / u.extent[0]) / span_x;
    let sy = (u.viewport[3] / u.extent[1]) / span_y;
    let kx = u.eye[2] * (u.rect[2] / u.extent[2]);
    let ky = u.eye[2] * (u.rect[3] / u.extent[3]);
    let dpx_x = kx * u.right[0] * sx;
    let dpx_y = -kx * u.right[1] * sy;
    let dpy_x = -ky * u.up[0] * sx;
    let dpy_y = ky * u.up[1] * sy;
    let raw_footprint = (0.5 * (dpx_x * dpx_x + dpx_y * dpx_y + dpy_x * dpy_x + dpy_y * dpy_y)).sqrt();
    if !raw_footprint.is_finite() {
        return 4;
    }
    let sigma = radius * 0.408248 * raw_footprint.max(1e-4);
    if !sigma.is_finite() {
        return 4;
    }
    // Leave margins below the shader thresholds (3.0, 6.708204, 13.747727) for
    // the GPU's finite-difference derivatives.
    if sigma < 2.9 { 1 } else if sigma < 6.5 { 2 } else if sigma < 13.3 { 3 } else { 4 }
}

impl State {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, blur_format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("flat_world_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("flat_world_blur_layout"),
            entries: &[uniform_entry(0), tex_entry(1), sampler_entry(2)],
        });
        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("flat_world_blur_wgsl"),
            source: wgpu::ShaderSource::Wgsl(BLUR_WGSL.into()),
        });
        let blur_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("flat_world_blur_pl"),
            bind_group_layouts: &[Some(&blur_layout)],
            immediate_size: 0,
        });
        let blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("flat_world_blur_pipeline"),
            layout: Some(&blur_pl_layout),
            vertex: wgpu::VertexState {
                module: &blur_shader,
                entry_point: Some("blur_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &blur_shader,
                entry_point: Some("blur_ink"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: blur_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let wall_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("flat_world_wall_layout"),
            entries: &[
                uniform_entry(0),
                tex_entry(1),
                tex_entry(2),
                tex_entry(3),
                tex_entry(4),
                tex_entry(5),
                sampler_entry(6),
            ],
        });
        let wall_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("flat_world_wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("flat_world.wgsl").into()),
        });
        let wall_pl_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("flat_world_wall_pl"),
            bind_group_layouts: &[Some(&wall_layout)],
            immediate_size: 0,
        });
        let wall_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("flat_world_wall_pipeline"),
            layout: Some(&wall_pl_layout),
            vertex: wgpu::VertexState {
                module: &wall_shader,
                entry_point: Some("layer_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &wall_shader,
                entry_point: Some("layer_ink"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });

        let make_buf = |label, size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let blur_buffers = std::array::from_fn(|_| make_buf("flat_world_blur_u", std::mem::size_of::<BlurUniforms>()));
        let wall_buffer = make_buf("flat_world_wall_u", std::mem::size_of::<Uniforms>());

        Self {
            device: device.clone(),
            format,
            blur_format,
            sampler,
            blur_layout,
            blur_pipeline,
            wall_layout,
            wall_pipeline,
            size: [0, 0],
            outputs: TargetPool::new(OUTPUT_POOL_POLICY),
            temp_h: Vec::new(),
            blur_v: Vec::new(),
            blur_buffers,
            blur_groups: Default::default(),
            blur_params: Default::default(),
            wall_buffer,
        }
    }

    /// Drops pooled outputs, blur pyramid textures and their bind groups while
    /// keeping compiled pipelines, sampler and uniform buffers ready.
    fn clear_targets(&mut self) {
        self.size = [0, 0];
        self.outputs.clear();
        self.temp_h.clear();
        self.blur_groups.fill(None);
        self.blur_v.clear();
    }

    fn ensure_targets(&mut self, size: [u32; 2], levels: usize) {
        if self.size != size {
            self.clear_targets();
            self.size = size;
        }
        let device = &self.device;
        for k in self.blur_v.len()..levels {
            let level = [(size[0] >> (k + 1)).max(1), (size[1] >> (k + 1)).max(1)];
            self.temp_h.push(alloc_target(device, self.blur_format, "flat_world_h", level));
            self.blur_v.push(alloc_target(device, self.blur_format, "flat_world_v", level));
        }
    }
}

thread_local! {
    static CACHE: RefCell<Option<State>> = const { RefCell::new(None) };
}

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn sweep_targets(now: std::time::Instant) -> bool {
    crate::layer_pass_wgpu::sweep_state(&CACHE, |state| state.outputs.sweep(now))
}

/// Drops pooled outputs and blur pyramid scratch while keeping compiled
/// pipelines and uniform buffers ready (low-memory trim).
#[allow(dead_code)]
pub(crate) fn clear_targets() {
    CACHE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut()
            && let Some(state) = slot.as_mut()
        {
            state.clear_targets();
        }
    });
}

pub(crate) fn clear_cache() {
    CACHE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = None;
        }
    });
}

fn checked_size(device: &wgpu::Device, uniforms: &Uniforms) -> Option<[u32; 2]> {
    crate::layer_pass_wgpu::bounded_extent(
        [uniforms.extent[2], uniforms.extent[3]],
        1.,
        device.limits().max_texture_dimension_2d,
    )
}

fn propagate_linear_light(
    source: &gpui::LayerTexture,
    output: gpui::LayerTexture,
) -> gpui::LayerTexture {
    output.with_linear_light(source.is_linear_light())
}

pub(super) fn run(commands: &LayerCommands, source: &gpui::LayerTexture, uniforms: &Uniforms) -> Option<gpui::LayerTexture> {
    let source_tex = commands.texture(source)?;
    let device = commands.device();
    let size = checked_size(device, uniforms)?;
    let format = source_tex.format();
    let linear_light = source.is_linear_light();
    CACHE.with_borrow_mut(|slot| {
        let state = match slot {
            Some(s) if s.device == *device && s.format == format => s,
            other => other.insert(State::new(device, format, blur_format(commands.filterable_rgba16float_target))),
        };
        let output = state.render_linear(commands.queue(), source_tex, size, uniforms, linear_light);
        Some(propagate_linear_light(source, commands.shared_layer(output)))
    })
}

impl State {
    #[cfg(all(test, wgpu_renderer, any(target_os = "macos", target_os = "windows")))]
    fn render(
        &mut self,
        queue: &wgpu::Queue,
        source_tex: &wgpu::Texture,
        size: [u32; 2],
        uniforms: &Uniforms,
    ) -> Rc<wgpu::Texture> {
        self.render_linear(queue, source_tex, size, uniforms, false)
    }

    fn render_linear(
        &mut self,
        queue: &wgpu::Queue,
        source_tex: &wgpu::Texture,
        size: [u32; 2],
        uniforms: &Uniforms,
        linear_light: bool,
    ) -> Rc<wgpu::Texture> {
        self.render_levels(queue, source_tex, size, uniforms, pyramid_levels(uniforms), linear_light)
    }

    fn render_levels(
        &mut self,
        queue: &wgpu::Queue,
        source_tex: &wgpu::Texture,
        size: [u32; 2],
        uniforms: &Uniforms,
        levels: usize,
        linear_light: bool,
    ) -> Rc<wgpu::Texture> {
        let run_pyramid = levels > 0;
        self.ensure_targets(size, levels);
        let device = &self.device;
        let format = self.format;
        let src_view = source_tex.create_view(&Default::default());
        let mut uniforms = *uniforms;
        uniforms.lens[3] = if run_pyramid { 1.0 } else { 0.0 };
        uniforms.wave_meta[1] = u32::from(linear_light);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("flat_world_encoder"),
        });
        if run_pyramid {
            let first_decode = if linear_light { 2.0 } else { 1.0 };
            let mut prev_region = uniforms.viewport;
            for k in 0..levels {
                let lw = (size[0] >> (k + 1)).max(1) as f32;
                let lh = (size[1] >> (k + 1)).max(1) as f32;
                let h_u = BlurUniforms {
                    region: prev_region,
                    axis: [(prev_region[2] / lw).max(1.0), 0.0, 0.0, if k == 0 { first_decode } else { 0.0 }],
                    output_size: [lw, lh, 0.0, 0.0],
                };
                let v_u = BlurUniforms {
                    region: [0.0, 0.0, lw, lh],
                    axis: [0.0, 1.0, 1.0, 0.0],
                    output_size: [lw, lh, 0.0, 0.0],
                };
                let previous = if k == 0 { &src_view } else { &self.blur_v[k - 1].view };
                let passes = [
                    (previous, &self.temp_h[k].view, h_u, "flat_world_blur_h"),
                    (&self.temp_h[k].view, &self.blur_v[k].view, v_u, "flat_world_blur_v"),
                ];
                for (axis, (input, output, params, label)) in passes.into_iter().enumerate() {
                    let i = k * 2 + axis;
                    let buffer = &self.blur_buffers[i];
                    if self.blur_params[i].as_ref().is_none_or(|old| bytes_of(old) != bytes_of(&params)) {
                        queue.write_buffer(buffer, 0, bytes_of(&params));
                        self.blur_params[i] = Some(params);
                    }
                    // Only the first input comes from the current frame.
                    let make_group = || device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some(label),
                        layout: &self.blur_layout,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(input) },
                            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                        ],
                    });
                    let fresh;
                    let group = if i == 0 {
                        fresh = make_group();
                        &fresh
                    } else {
                        self.blur_groups[i].get_or_insert_with(make_group)
                    };
                    let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(label),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: output,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                        })],
                        ..Default::default()
                    });
                    rp.set_pipeline(&self.blur_pipeline);
                    rp.set_bind_group(0, group, &[]);
                    rp.draw(0..4, 0..1);
                }
                prev_region = [0.0, 0.0, lw, lh];
            }
        }

        queue.write_buffer(&self.wall_buffer, 0, bytes_of(&uniforms));
        // With blur off the shader skips these samples; bind the source to
        // satisfy the layout without allocating a pyramid. When fewer than 4
        // levels ran, clamp missing higher slots to the deepest built level so
        // stale pyramid textures or wrong source regions are never sampled.
        let built = &self.blur_v[..levels.min(self.blur_v.len())];
        let blur_view = |index: usize| built.get(index).or(built.last()).map_or(&src_view, |level| &level.view);
        let bg_wall = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("flat_world_wall_bg"),
            layout: &self.wall_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: self.wall_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&src_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(blur_view(0)) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(blur_view(1)) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(blur_view(2)) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(blur_view(3)) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        let (out_tex, out_view) = self.outputs.acquire(Kind::Output, &(), size, |norm| {
            let target = alloc_target(device, format, "flat_world_out", norm);
            (target.texture, target.view)
        });
        let out_tex = Rc::clone(out_tex);
        {
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("flat_world_wall"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: out_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&self.wall_pipeline);
            rp.set_bind_group(0, &bg_wall, &[]);
            rp.draw(0..4, 0..1);
        }
        queue.submit(std::iter::once(encoder.finish()));
        out_tex
    }
}

#[cfg(all(test, wgpu_renderer, any(target_os = "macos", target_os = "windows")))]
#[path = "flat_world_gloss_tests.rs"]
mod gloss_tests;

#[cfg(all(test, wgpu_renderer, any(target_os = "macos", target_os = "windows")))]
mod gpu_tests {
    use super::tests::front_uniforms;
    use super::*;

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const YELLOW: [u8; 4] = [255, 255, 0, 255];

    fn test_device() -> (wgpu::Device, wgpu::Queue) {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        gpui::block_on(adapter.request_device(&Default::default())).unwrap()
    }

    #[test]
    fn checked_size_rejects_extents_above_device_limit() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let mut limits = wgpu::Limits::downlevel_defaults()
            .using_resolution(adapter.limits())
            .using_alignment(adapter.limits());
        let cap = 256u32.min(adapter.limits().max_texture_dimension_2d);
        limits.max_texture_dimension_2d = cap;
        let (device, _queue) = gpui::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("flat_world_limit_test"),
            required_limits: limits,
            ..Default::default()
        }))
        .unwrap();
        let c = cap as f32;
        assert_eq!(checked_size(&device, &front_uniforms([c, c], 0.)), Some([cap, cap]));
        assert_eq!(checked_size(&device, &front_uniforms([c + 1., 1.], 0.)), None);
        assert_eq!(checked_size(&device, &front_uniforms([1., c + 1.], 0.)), None);
        assert_eq!(checked_size(&device, &front_uniforms([0., 16.], 0.)), None);
    }

    fn padded_row(width: u32) -> u32 {
        (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
    }

    /// `left` on the left half, `right` on the right half.
    fn upload_split(device: &wgpu::Device, queue: &wgpu::Queue, size: [u32; 2], left: [u8; 4], right: [u8; 4]) -> wgpu::Texture {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let row = padded_row(size[0]);
        let mut data = vec![0u8; (row * size[1]) as usize];
        for y in 0..size[1] {
            for x in 0..size[0] {
                let colour = if x < size[0] / 2 { left } else { right };
                data[(y * row + x * 4) as usize..][..4].copy_from_slice(&colour);
            }
        }
        let layout = wgpu::TexelCopyBufferLayout { bytes_per_row: Some(row), ..Default::default() };
        queue.write_texture(tex.as_image_copy(), &data, layout, tex.size());
        tex
    }

    /// Tightly packed RGBA rows.
    fn read_rgba(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> Vec<u8> {
        let (w, h) = (tex.width(), tex.height());
        let row = padded_row(w);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let layout = wgpu::TexelCopyBufferLayout { bytes_per_row: Some(row), ..Default::default() };
        encoder.copy_texture_to_buffer(tex.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout }, tex.size());
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
        let timeout = std::time::Duration::from_secs(10);
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(timeout) }).unwrap();
        rx.recv_timeout(timeout).unwrap().unwrap();
        let mapped = buffer.slice(..).get_mapped_range().unwrap();
        let pixels: Vec<u8> = mapped.chunks(row as usize).flat_map(|r| &r[..(w * 4) as usize]).copied().collect();
        pixels
    }

    fn pixel(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        bytes[((y * width + x) * 4) as usize..][..4].try_into().unwrap()
    }

    #[test]
    fn splash_keeps_the_last_pixel_without_filling_the_page_margin() {
        use super::super::Wall;
        use crate::effects::FlatWave;
        use graffitty_scene_core::glam::Vec2;

        let (device, queue) = test_device();
        let mut state = State::new(&device, FORMAT, blur_format(true));
        let size = [2560, 1440];
        let source = upload_split(&device, &queue, size, RED, BLUE);
        // First splash at 60 Hz, with the cursor 35 logical pixels from the corner.
        // Its inverse lands at x = 1280.21 for the last pixel on a 2x display.
        let mut wave = FlatWave {
            center: [640., 344.],
            wavelength: 752. * 0.35,
            count: 1,
            ..Default::default()
        };
        let age = 1. / 60_f32;
        let strength = 0.2 * (-3. * age / 0.45).exp();
        wave.rings[0] = [1245., 35., 300. * age, 0.375 * strength.to_radians().tan()];
        for (edge_margin, expected_alpha) in [(0., 255u8), (8., 0)] {
            let wall = Wall { wave: Some(wave), edge_margin, ..Wall::default() };
            let u = wall.uniforms(Vec2::new(1280., 720.), [0., 0., 2560., 1440.], [2560., 1440.]);
            let out = state.render(&queue, &source, size, &u);
            let bytes = read_rgba(&device, &queue, &out);
            assert_eq!(pixel(&bytes, size[0], size[0] - 1, 0)[3], expected_alpha);
            assert_eq!(pixel(&bytes, size[0], size[0] - 40, 40), BLUE);
        }
    }

    #[test]
    fn overscan_keeps_lens_radius_in_output_pixels() {
        let (device, queue) = test_device();
        let mut state = State::new(&device, FORMAT, blur_format(true));
        let size = [256, 128];
        let mut render = |input: [u32; 2], radius: f32| {
            let source = upload_split(&device, &queue, input, RED, BLUE);
            let mut u = front_uniforms([256., 128.], radius);
            u.viewport = [0., 0., input[0] as f32, input[1] as f32];
            u.sheet[0] = 256. / u.viewport[2];
            u.wave_meta[2] = u32::from(input != size);
            read_rgba(&device, &queue, &state.render(&queue, &source, size, &u))
        };
        for radius in [6., 12., 24.] {
            let fitted = render(size, radius);
            let native = render([320, 160], radius);
            for x in 96..160 {
                let a = pixel(&fitted, size[0], x, 64);
                let b = pixel(&native, size[0], x, 64);
                assert!(a[0].abs_diff(b[0]) <= 3, "radius {radius} x {x}: {a:?} vs {b:?}");
            }
        }
    }

    #[test]
    fn overscan_keeps_native_phase_and_covers_the_tilted_view() {
        use super::super::Wall;
        use graffitty_scene_core::{
            adaptive_projection::{FlatAdaptiveProjection, FlatCanvasPose},
            glam::Vec2,
        };
        use gpui::{Bounds, point, px, size};

        let (device, queue) = test_device();
        let mut state = State::new(&device, FORMAT, blur_format(true));
        for viewport in [Vec2::new(640., 400.), Vec2::new(360., 640.)] {
            let origin = Vec2::new(0., 42.);
            let capture = crate::gpu_canvas::Frame {
                bounds: Bounds::new(point(px(origin.x), px(origin.y)), size(px(viewport.x), px(viewport.y))),
                backing: 2.,
            };
            assert!(Wall::default().page_raster(capture).is_none());
            for sign in [Vec2::ONE, -Vec2::ONE, Vec2::new(1., -1.), Vec2::new(-1., 1.)] {
                let mut camera = FlatAdaptiveProjection::default();
                let tilt = sign * 4_f32.to_radians();
                let drift = sign * Vec2::new(1.2, -1.6);
                let lean = FlatCanvasPose { tilt, offset: drift, zoom: 1. };
                let pose = camera.set_3d_pose(viewport, Vec2::ZERO, 1., Vec2::ZERO, lean, 0.05);
                let curvature = 1.5_f32.to_radians();
                let pose = camera.cover_saddle(viewport, pose, curvature);
                let wall = Wall {
                    frame: camera.wall_frame(viewport, Vec2::ZERO),
                    curvature: camera.fitted_curvature(curvature), tilt, offset: pose.offset, zoom: pose.zoom,
                    ..Wall::default()
                };
                let (raster, region) = wall.page_raster(capture).unwrap();
                let source_size = raster.extent.map(|n| n as u32);
                let source = upload_split(&device, &queue, source_size, RED, BLUE);
                let output = capture.extent();
                let mut u = wall.uniforms(viewport, region, output.map(|n| n as f32));
                u.wave_meta[2] = 1;
                let base = Vec2::new(raster.offset.x.0, raster.offset.y.0);
                for p in [Vec2::ZERO, viewport * 0.5, viewport] {
                    let fitted = p * pose.zoom + pose.offset;
                    let texel = (origin + fitted) * capture.backing * raster.scale + base;
                    let expected = p * capture.backing + (pose.offset * capture.backing / pose.zoom).ceil();
                    assert!(texel.distance(expected) < 0.001);
                    let recovered = (texel - Vec2::new(region[0], region[1])) / Vec2::new(region[2], region[3]);
                    assert!((recovered * viewport).distance(fitted) < 0.001);
                }
                let bytes = read_rgba(&device, &queue, &state.render(&queue, &source, output, &u));
                for y in 0..output[1] {
                    for x in [0, 1, output[0] - 2, output[0] - 1] {
                        assert!(pixel(&bytes, output[0], x, y)[3] >= 230, "{sign:?} {x} {y}");
                    }
                }
                for y in [0, 1, output[1] - 2, output[1] - 1] {
                    for x in 0..output[0] {
                        assert!(pixel(&bytes, output[0], x, y)[3] >= 230, "{sign:?} {x} {y}");
                    }
                }
            }
        }
    }

    #[test]
    fn zoomed_out_typing_keeps_both_sides_of_the_wall_opaque() {
        use super::super::Wall;
        use graffitty_scene_core::{
            adaptive_projection::{Flat3dTarget, FlatAdaptiveProjection},
            glam::Vec2,
        };
        let (device, queue) = test_device();
        let mut state = State::new(&device, FORMAT, blur_format(true));
        for (size, backing) in [([1144, 720], 1.), ([1144, 1586], 2.), ([1144, 1586], 1.25)] {
            let pixels = Vec2::new(size[0] as f32, size[1] as f32);
            let viewport = pixels / backing;
            let source = upload_split(&device, &queue, size, RED, BLUE);
            for sign in [-1., 1.] {
                let mut camera = FlatAdaptiveProjection::default();
                let offset = Vec2::new(-156.6, 100.5);
                let target = Flat3dTarget {
                    center: (viewport * 0.5 - offset) / 0.5,
                    zoom: 0.5,
                    tilt: Vec2::new(0.07 * sign, -0.035),
                    content_points: &[],
                    visible: [0., 0., 1., 1.],
                    near: 0.05,
                };
                let mut check = |camera: &mut FlatAdaptiveProjection, step: usize, pose| {
                    let curvature = 1.5f32.to_radians();
                    let pose = camera.cover_saddle(viewport, pose, curvature);
                    let frame = camera.wall_frame(viewport, Vec2::ZERO).expect("typing lean");
                    let wall = Wall {
                        frame: Some(frame),
                        curvature: camera.fitted_curvature(curvature),
                        zoom: pose.zoom,
                        offset: pose.offset,
                        ..Wall::default()
                    };
                    let u = wall.uniforms(viewport, [0., 0., pixels.x, pixels.y], pixels.to_array());
                    let out = state.render(&queue, &source, size, &u);
                    let bytes = read_rgba(&device, &queue, &out);
                    for y in [0, 4, size[1] / 2, size[1] - 5, size[1] - 1] {
                        for x in 0..size[0] {
                            // Only the outermost pixel can overlap the antialiased edge.
                            let edge = x == 0 || x == size[0] - 1 || y == 0 || y == size[1] - 1;
                            let alpha = pixel(&bytes, size[0], x, y)[3];
                            assert!(alpha >= if edge { 230 } else { 255 },
                                "alpha {alpha} at ({x},{y}) in {size:?} at {backing}x on frame {step}, lean {sign}");
                        }
                    }
                };
                for step in 1..=110 {
                    let pose = camera.project_3d(viewport, Vec2::ZERO, 0.5, offset, (step <= 90).then_some(target),
                        1. / 60., 1., 1.5, None);
                    if matches!(step, 2 | 20 | 45 | 90 | 110) {
                        check(&mut camera, step, pose);
                    }
                }
                use graffitty_scene_core::adaptive_projection::FlatCanvasPose;
                for (step, pose) in [
                    (111, FlatCanvasPose {
                        zoom: 0.3,
                        offset: viewport * Vec2::new(0.005, 0.675),
                        tilt: target.tilt,
                    }),
                    (112, FlatCanvasPose::default()),
                ] {
                    let canvas = camera.set_3d_pose(viewport, Vec2::ZERO, 3., offset, pose, 0.05);
                    check(&mut camera, step, canvas);
                }
            }
        }
    }

    #[test]
    fn fractional_wall_motion_preserves_thin_strokes_without_halos() {
        let (device, queue) = test_device();
        let size = [64, 64];
        let paper = [32, 32, 32, 255];
        let mut state = State::new(&device, FORMAT, blur_format(true));
        for axis in 0..2 {
            let source = upload_split(&device, &queue, size, paper, paper);
            let (x, y, width, height) = if axis == 0 { (32, 0, 1, 64) } else { (0, 32, 64, 1) };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    ..source.as_image_copy()
                },
                &[224, 224, 224, 255].repeat(64),
                wgpu::TexelCopyBufferLayout { bytes_per_row: Some(width * 4), ..Default::default() },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
            let mut samples = Vec::new();
            for step in 0..=8 {
                let mut u = front_uniforms([64., 64.], 0.);
                // Frustum Y increases upward, texture Y downward.
                let direction = if axis == 0 { 1. } else { -1. };
                u.rect[axis] += direction * step as f32 / 8. * 2. / 64.;
                let out = state.render(&queue, &source, size, &u);
                let bytes = read_rgba(&device, &queue, &out);
                let ink = |i| {
                    let (x, y) = if axis == 0 { (i, 16) } else { (16, i) };
                    pixel(&bytes, 64, x, y)[0]
                };
                assert_eq!((ink(30), ink(33)), (32, 32), "halo on axis {axis} at step {step}");
                // A bright stem on a flat background should share its ink
                // between the two pixels in proportion to its displacement.
                let left = f32::from(ink(31)) - 32.;
                let right = f32::from(ink(32)) - 32.;
                let position = left / (left + right);
                let error = (position - step as f32 / 8.).abs();
                assert!(error < 0.01, "axis {axis}, step {step}: center off by {error} px");
                samples.push(ink(32));
            }
            assert_eq!((samples[0], samples[8]), (224, 32));
            assert!(samples.windows(2).all(|p| p[0] > p[1]), "{samples:?}");
            // Bilinear splits a one-pixel stem into two half-strength pixels (128).
            assert!(samples[4] >= 138, "lost contrast at half-pixel phase: {samples:?}");
        }
    }

    /// A lean puts each row at its own phase. A stroke must then keep its
    /// light, its place and its sharpness (sum of squared steps across it)
    /// at every phase, or it pulses and wriggles as the wall moves.
    #[test]
    fn a_leaning_wall_keeps_strokes_evenly_sharp_at_every_phase() {
        let (device, queue) = test_device();
        let size = [64, 64];
        let mut state = State::new(&device, FORMAT, blur_format(true));
        for (paper, ink) in [(32u8, 224u8), (224, 32)] {
            for thick in [1u32, 2] {
                let source = upload_split(&device, &queue, size, [paper, paper, paper, 255], [paper, paper, paper, 255]);
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { origin: wgpu::Origin3d { x: 0, y: 30, z: 0 }, ..source.as_image_copy() },
                    &[ink, ink, ink, 255].repeat((64 * thick) as usize),
                    wgpu::TexelCopyBufferLayout { bytes_per_row: Some(64 * 4), ..Default::default() },
                    wgpu::Extent3d { width: 64, height: thick, depth_or_array_layers: 1 },
                );
                let mut ranges = [0f32; 2];
                let mut means = [0f32; 2];
                for (case, lean) in [0f32, 0.05].into_iter().enumerate() {
                    let mut sharp = Vec::new();
                    for step in 0..=16 {
                        let mut u = front_uniforms([64., 64.], 0.);
                        u.content_gloss[1] = lean;
                        u.rect[1] -= step as f32 / 16. * 2. / 64.;
                        let bytes = read_rgba(&device, &queue, &state.render(&queue, &source, size, &u));
                        let column: Vec<f32> = (24..40).map(|y| f32::from(pixel(&bytes, 64, 16, y)[0])).collect();
                        let (low, high) = (f32::from(paper.min(ink)), f32::from(paper.max(ink)));
                        // At rest the wall blends stored values, leaning it blends light.
                        let light = |v: f32| {
                            let c = v / 255.;
                            if case == 0 { v } else if c <= 0.04045 { c / 12.92 * 255. } else { ((c + 0.055) / 1.055).powf(2.4) * 255. }
                        };
                        // The even filter has a faint halo, as every sharp one has.
                        let halo = if case == 0 { 0. } else { 0.05 * (light(high) - light(low)) };
                        assert!(column.iter().all(|&v| (light(low) - halo..=light(high) + halo).contains(&light(v))), "halo: {column:?}");
                        let sign = if ink > paper { 1. } else { -1. };
                        let weight: Vec<f32> = column.iter().map(|&v| (light(v) - light(f32::from(paper))) * sign).collect();
                        let total: f32 = weight.iter().sum();
                        let center = weight.iter().enumerate().map(|(i, w)| i as f32 * w).sum::<f32>() / total;
                        let phase = step as f32 / 16.;
                        let expected = 6. + (thick as f32 - 1.) / 2. - phase;
                        assert!((center - expected).abs() < 0.02, "lean {lean}, step {step}: center off by {}", center - expected);
                        // The sharpener raises the contrast of isolated one-pixel
                        // strokes. A two-pixel rule keeps its integrated contrast.
                        let gain = if thick == 1 && case == 0 {
                            0.7 * phase * (1. - phase)
                        } else {
                            0.
                        };
                        let full = (light(f32::from(ink)) - light(f32::from(paper))).abs() * (thick as f32 + gain);
                        // The halo of a dark page ends at black, which costs a little light.
                        assert!((total - full).abs() <= 3f32.max(full * 0.025), "lean {lean}, step {step}: contrast {total} of {full}");
                        let aligned = 2. * (light(f32::from(ink)) - light(f32::from(paper))).powi(2);
                        sharp.push(column.windows(2).map(|p| (light(p[1]) - light(p[0])).powi(2)).sum::<f32>() / aligned);
                    }
                    let (low, high) = sharp.iter().fold((f32::MAX, 0f32), |(l, h), &s| (l.min(s), h.max(s)));
                    ranges[case] = high - low;
                    means[case] = sharp.iter().sum::<f32>() / sharp.len() as f32;
                }
                assert!(ranges[1] < ranges[0] * 0.5, "{thick} px, ink {ink}: range {ranges:?}");
                assert!(means[1] > means[0] * 0.65, "{thick} px, ink {ink}: mean {means:?}");
            }
        }
    }

    /// The hand-over from rest: no lean gives today's pixels, and the
    /// first sliver of lean changes no channel by more than one level.
    #[test]
    fn evening_fades_in_from_rest_without_a_step() {
        let (device, queue) = test_device();
        let size = [64, 64];
        let source = upload_split(&device, &queue, size, [32, 32, 32, 255], [224, 224, 224, 255]);
        let mut state = State::new(&device, FORMAT, blur_format(true));
        let mut render = |lean: f32, shift: f32| {
            let mut u = front_uniforms([64., 64.], 0.);
            u.content_gloss[2] = lean;
            u.rect[0] += shift * 2. / 64.;
            read_rgba(&device, &queue, &state.render(&queue, &source, size, &u))
        };
        for shift in [0., 0.25, 0.5] {
            let rest = render(0., shift);
            let sliver = render(0.0004, shift);
            let worst = rest.iter().zip(&sliver).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 1, "shift {shift}: a 0.02 degree lean changed a channel by {worst}");
        }
        assert!(render(0., 0.) != render(0.05, 0.), "a full lean must even out whole-pixel phases");
    }

    #[test]
    fn a_transparent_seam_never_emits_more_light_than_its_coverage() {
        let (device, queue) = test_device();
        let size = [64, 32];
        let source = upload_split(&device, &queue, size, [255; 4], [0, 0, 0, 255]);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d { x: 32, y: 0, z: 0 },
                ..source.as_image_copy()
            },
            &[0; 128],
            wgpu::TexelCopyBufferLayout { bytes_per_row: Some(4), ..Default::default() },
            wgpu::Extent3d { width: 1, height: 32, depth_or_array_layers: 1 },
        );
        let mut state = State::new(&device, FORMAT, blur_format(true));
        for (linear, lean) in [(false, 0.), (true, 0.), (false, 0.05), (true, 0.05)] {
            for step in 1..8 {
                let mut u = front_uniforms([64., 32.], 0.);
                u.content_gloss[1] = lean;
                u.rect[0] += step as f32 / 8. * 2. / 64.;
                let out = state.render_linear(&queue, &source, size, &u, linear);
                let bytes = read_rgba(&device, &queue, &out);
                let [r, _, _, a] = pixel(&bytes, 64, 31, 16);
                let alpha = f32::from(a) / 255.;
                let limit = if linear { 1.055 * alpha.powf(1. / 2.4) - 0.055 } else { alpha };
                assert!(f32::from(r) <= limit * 255. + 2., "linear={linear} lean={lean} step={step} red={r} alpha={a}");
                assert!(r > 0 && a > 0 && a < 255);
            }
        }
    }

    #[test]
    fn blur_mixes_both_sides_of_an_edge_on_both_pyramid_formats() {
        let (device, queue) = test_device();
        let size = [64, 32];
        let source = upload_split(&device, &queue, size, RED, BLUE);
        for half_float in [true, false] {
            let mut state = State::new(&device, FORMAT, blur_format(half_float));
            for (frame, radius) in [0., 10., 0.].into_iter().enumerate() {
                let out = state.render(&queue, &source, size, &front_uniforms([64., 32.], radius));
                if frame == 0 {
                    assert!(state.blur_v.is_empty() && state.temp_h.is_empty(), "blur off allocates no pyramid");
                }
                let edge = pixel(&read_rgba(&device, &queue, &out), 64, 31, 16);
                if radius == 0. {
                    assert_eq!(edge, RED);
                } else {
                    assert!(edge[0] > 80 && edge[2] > 80 && edge[3] == 255, "{edge:?}");
                }
            }
        }
    }

    #[test]
    fn pruned_blur_matches_four_fresh_levels_at_every_cutoff() {
        let (device, queue) = test_device();
        let size = [96, 96];
        let magenta = [255, 0, 255, 255];
        let old = upload_split(&device, &queue, size, magenta, magenta);
        let source = upload_split(&device, &queue, size, GREEN, BLUE);
        for half_float in [true, false] {
            let format = blur_format(half_float);
            let mut cached = State::new(&device, FORMAT, format);
            let mut reference = State::new(&device, FORMAT, format);
            for roll in [0_f32, 0.36] {
                let (sin, cos) = roll.sin_cos();
                for (i, cutoff) in [2.9, 6.5, 13.3].into_iter().enumerate() {
                    for delta in [-0.01, 0.01] {
                        let mut u = front_uniforms([96., 96.], (cutoff + delta) / 0.408248);
                        u.right = [cos, sin, 0., 0.];
                        u.up = [-sin, cos, 0., 0.];
                        assert_eq!(pyramid_levels(&u), i + 1 + usize::from(delta > 0.));
                        // Leave a conspicuous old frame in every unused slot.
                        cached.render_levels(&queue, &old, size, &u, 4, false);
                        let got = cached.render(&queue, &source, size, &u);
                        let want = reference.render_levels(&queue, &source, size, &u, 4, false);
                        let expected = read_rgba(&device, &queue, &want);
                        assert!(read_rgba(&device, &queue, &got) == expected,
                            "{format:?}, roll {roll}, cutoff {cutoff}, delta {delta}");
                        if i == 2 && delta > 0. {
                            // The fixture must detect a genuinely underbuilt pyramid.
                            let shallow = cached.render_levels(&queue, &source, size, &u, 1, false);
                            assert!(read_rgba(&device, &queue, &shallow) != expected);
                        }
                    }
                }
            }
        }
    }

    /// Cached targets, bind groups and uniforms must give the same pixels as
    /// a fresh state after new input, fewer levels, resize and blur toggles.
    #[test]
    fn reused_state_matches_a_fresh_state() {
        let (device, queue) = test_device();
        let (a, b) = ([64, 32], [40, 18]);
        let a_old = upload_split(&device, &queue, a, RED, BLUE);
        let a_new = upload_split(&device, &queue, a, GREEN, YELLOW);
        let b_src = upload_split(&device, &queue, b, GREEN, BLUE);
        // Front-facing at these sizes, sigma = 0.408 * radius:
        // 80 -> 4 levels, 12 or 10 -> 2 levels, 3 -> 1 level.
        let steps = [
            (&a_old, a, 80.),
            (&a_new, a, 80.), // new input with cached groups
            (&a_new, a, 3.),  // fewer levels than allocated
            (&a_new, a, 10.),
            (&b_src, b, 12.), // resize with blur on
            (&b_src, b, 0.),  // blur off
            (&b_src, b, 12.), // blur on again
        ];
        for half_float in [true, false] {
            let blur = blur_format(half_float);
            let mut reused = State::new(&device, FORMAT, blur);
            for (step, &(source, size, radius)) in steps.iter().enumerate() {
                let u = front_uniforms(size.map(|v| v as f32), radius);
                let got = reused.render(&queue, source, size, &u);
                let want = State::new(&device, FORMAT, blur).render(&queue, source, size, &u);
                let same = read_rgba(&device, &queue, &got) == read_rgba(&device, &queue, &want);
                assert!(same, "step {step} differs from a fresh state, {blur:?}");
            }
        }
    }

    #[test]
    fn held_output_survives_more_frames_than_the_pool_keeps() {
        let (device, queue) = test_device();
        let size = [64, 32];
        let red = upload_split(&device, &queue, size, RED, RED);
        let green = upload_split(&device, &queue, size, GREEN, GREEN);
        let u = front_uniforms([64., 32.], 0.);
        let cap = OUTPUT_POOL_POLICY.max_outputs;
        let mut state = State::new(&device, FORMAT, blur_format(true));
        let held = state.render(&queue, &red, size, &u);
        for _ in 0..cap + 3 {
            state.render(&queue, &green, size, &u);
        }
        let many: Vec<_> = (0..cap + 2).map(|_| state.render(&queue, &green, size, &u)).collect();
        assert_eq!(state.outputs.output_len(), cap);
        assert_eq!(pixel(&read_rgba(&device, &queue, &held), 64, 32, 16), RED);
        assert_eq!(pixel(&read_rgba(&device, &queue, &many[0]), 64, 32, 16), GREEN);
    }

    /// The deepest blur over a dark sRGB 0..24 ramp, the case where the
    /// 8-bit pyramid differs most from Rgba16Float (G10 probe on Apple M1:
    /// max 2, RGB RMS 0.68; half float stays within 1 of an f32 pyramid).
    #[test]
    fn dark_ramp_survives_the_deepest_blur_on_both_pyramid_formats() {
        let (device, queue) = test_device();
        let size = [512, 128];
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let row = padded_row(size[0]);
        let mut data = vec![0u8; (row * size[1]) as usize];
        for y in 0..size[1] {
            for x in 0..size[0] {
                let v = (x * 25 / size[0]) as u8;
                data[(y * row + x * 4) as usize..][..4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let layout = wgpu::TexelCopyBufferLayout { bytes_per_row: Some(row), ..Default::default() };
        queue.write_texture(tex.as_image_copy(), &data, layout, tex.size());
        let u = front_uniforms([512., 128.], 80.);
        assert_eq!(pyramid_levels(&u), 4);

        let [half, srgb8] = [true, false].map(|half_float| {
            let mut state = State::new(&device, FORMAT, blur_format(half_float));
            let out = read_rgba(&device, &queue, &state.render(&queue, &tex, size, &u));
            for y in 0..size[1] {
                // Non-negative kernels, monotone rounding, sRGB encoding and
                // filtering keep a non-decreasing row non-decreasing.
                let reds: Vec<u8> = (0..size[0]).map(|x| pixel(&out, size[0], x, y)[0]).collect();
                assert!(reds.windows(2).all(|p| p[0] <= p[1]), "row {y} not monotone, half float {half_float}");
                assert!((0..size[0]).all(|x| pixel(&out, size[0], x, y)[3] == 255), "opaque, half float {half_float}");
            }
            let levels: std::collections::BTreeSet<u8> = out.chunks(4).map(|p| p[0]).collect();
            assert!(levels.len() >= 20, "{} of 25 dark levels, half float {half_float}", levels.len());
            out
        });
        // Each of the 8 pyramid writes rounds by at most half an 8-bit sRGB
        // step, and later passes average that error down.
        let errors: Vec<u8> = half.iter().zip(&srgb8).map(|(a, b)| a.abs_diff(*b)).collect();
        let max = errors.iter().copied().max().unwrap_or(0);
        let rms = (errors.iter().map(|e| f64::from(*e).powi(2)).sum::<f64>() / errors.len() as f64).sqrt();
        assert!(max <= 2 && rms <= 1.0, "8-bit pyramid vs half float: max {max}, RMS {rms:.3}");
    }

    /// A `LinearLight` capture stores sRGB-encoded premultiplied linear RGB,
    /// where bright translucent channels exceed alpha (`rgb > a`). Both the
    /// pyramid's first decode and the wall's final mix/encode must keep those
    /// channels intact instead of clamping `rgb / a` as premultiplied sRGB.
    #[test]
    fn linear_light_translucent_patch_survives_sharp_and_blurred_wall_passes() {
        let (device, queue) = test_device();
        let size = [64, 32];
        // Translucent cyan (sRGB [0.25, 0.70, 1.0], a = 0.5) and magenta
        // (sRGB [1.0, 0.25, 0.70], a = 0.5) encoded as linear_to_srgb(L * a).
        let left = [44, 130, 187, 128];
        let right = [187, 44, 130, 128];
        let source = upload_split(&device, &queue, size, left, right);
        for half_float in [true, false] {
            let format = blur_format(half_float);
            let mut state = State::new(&device, FORMAT, format);
            let sharp = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, size, &front_uniforms([64., 32.], 0.), true),
            );
            assert_eq!(pixel(&sharp, 64, 8, 16), left, "sharp left, {format:?}");
            assert_eq!(pixel(&sharp, 64, 56, 16), right, "sharp right, {format:?}");

            let blurred_u = front_uniforms([64., 32.], 10.);
            let blurred = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, size, &blurred_u, true),
            );
            let far_left = pixel(&blurred, 64, 4, 16);
            let far_right = pixel(&blurred, 64, 60, 16);
            for c in 0..4 {
                assert!(
                    far_left[c].abs_diff(left[c]) <= 2,
                    "blurred left ch {c}: {far_left:?} vs {left:?}, {format:?}"
                );
                assert!(
                    far_right[c].abs_diff(right[c]) <= 2,
                    "blurred right ch {c}: {far_right:?} vs {right:?}, {format:?}"
                );
            }
            // Across the seam, linear-light mixing keeps bright channels > alpha (128);
            // premul-sRGB decode/encode would clamp every channel <= alpha.
            let seam_l = pixel(&blurred, 64, 31, 16);
            let seam_r = pixel(&blurred, 64, 32, 16);
            assert!(
                seam_l[0] > 128 && seam_l[2] > 150 && seam_l[3].abs_diff(128) <= 2,
                "left seam {seam_l:?}, {format:?}"
            );
            assert!(
                seam_r[0] > seam_l[0] && seam_r[2] > 150 && seam_r[3].abs_diff(128) <= 2,
                "right seam {seam_r:?}, {format:?}"
            );

            // Reusing the same state across linear_light toggles must update the
            // cached first-pass blur uniforms cleanly.
            let srgb_mode = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, size, &blurred_u, false),
            );
            assert!(
                pixel(&srgb_mode, 64, 4, 16)[2] <= 129,
                "premul-sRGB mode clamps rgb <= alpha, {format:?}"
            );
            let restored = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, size, &blurred_u, true),
            );
            assert_eq!(restored, blurred, "reused state lost linear_light mode, {format:?}");
        }
    }

    #[test]
    fn wall_pass_adds_linear_gloss_over_ink_only_and_preserves_gaps() {
        let (device, queue) = test_device();
        let size = [64, 32];
        let mut state = State::new(&device, FORMAT, blur_format(true));

        // Linear-light mode: left half is opaque linear 0.5 (sRGB 188), right half is empty gap.
        let mid_opaque = [188, 188, 188, 255];
        let gap = [0, 0, 0, 0];
        let split = upload_split(&device, &queue, size, mid_opaque, gap);
        let mut rest_u = front_uniforms([64., 32.], 0.);
        rest_u.content_gloss = [1.0, 0.0, 0.0, 0.0];
        let rest_out = read_rgba(&device, &queue, &state.render_linear(&queue, &split, size, &rest_u, true));
        let lit_opaque = pixel(&rest_out, 64, 8, 16);
        assert!(
            lit_opaque[0].abs_diff(190) <= 1 && lit_opaque[3] == 255,
            "rest gloss on opaque linear 0.5: {lit_opaque:?}"
        );
        assert_eq!(pixel(&rest_out, 64, 56, 16), gap, "gap stays empty under gloss");

        // Half-coverage pixel under tilt: lean = 0 at top-left (unchanged), lean = 1 at bottom-right (+0.03 linear).
        let half_lin = [137, 137, 137, 128];
        let half_tex = upload_split(&device, &queue, size, half_lin, half_lin);
        let mut tilt_u = front_uniforms([64., 32.], 0.);
        tilt_u.content_gloss = [1.0, 0.5, 0.5, 0.0];
        let tilt_lin = read_rgba(&device, &queue, &state.render_linear(&queue, &half_tex, size, &tilt_u, true));
        let tl = pixel(&tilt_lin, 64, 0, 0);
        let mid = pixel(&tilt_lin, 64, 32, 16);
        let br = pixel(&tilt_lin, 64, 63, 31);
        assert_eq!(tl, half_lin, "zero-lean corner unchanged");
        assert!(br[0].abs_diff(144) <= 1 && br[3] == 128, "full-lean half-alpha corner: {br:?}");
        assert!(br[0] > mid[0] && mid[0] >= tl[0], "gloss gradient {tl:?} <= {mid:?} < {br:?}");

        // Premul-sRGB mode: gap stays [0,0,0,0], full-lean corner brightens over zero-lean corner.
        let half_srgb = [94, 94, 94, 128];
        let srgb_tex = upload_split(&device, &queue, size, half_srgb, half_srgb);
        let tilt_srgb = read_rgba(&device, &queue, &state.render_linear(&queue, &srgb_tex, size, &tilt_u, false));
        let s_tl = pixel(&tilt_srgb, 64, 0, 0);
        let s_br = pixel(&tilt_srgb, 64, 63, 31);
        assert!(s_tl[0].abs_diff(94) <= 1 && s_tl[3] == 128, "sRGB zero-lean: {s_tl:?}");
        assert!(s_br[0] > s_tl[0] && s_br[3] == 128, "sRGB full-lean {s_br:?} > {s_tl:?}");
        let srgb_gap = read_rgba(&device, &queue, &state.render_linear(&queue, &split, size, &tilt_u, false));
        assert_eq!(pixel(&srgb_gap, 64, 56, 16), gap, "sRGB gap stays empty under gloss");
    }

    /// World foreground clip on wgpu: when the wall viewport
    /// starts below the top tab-bar quarter, both premul-sRGB and linear-light
    /// passes (including the 4-level DoF pyramid and extreme leans) sample only
    /// the clipped body without leaking tab-bar pixels and leave regions outside
    /// the leaned sheet fully transparent so backdrop/scenery alpha stays intact.
    #[test]
    fn tab_bar_viewport_clip_keeps_body_pixels_free_of_bar_bleed_and_preserves_transparent_outside() {
        use super::super::Wall;
        use graffitty_scene_core::glam::Vec2;

        const MAGENTA: [u8; 4] = [230, 38, 102, 255];

        let (device, queue) = test_device();
        let src_size = [128u32, 64];
        let bar_h = 16u32;
        let out_size = [128u32, 48];

        let source = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tab_bar_clip_src"),
            size: wgpu::Extent3d { width: src_size[0], height: src_size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let row = padded_row(src_size[0]);
        let mut data = vec![0u8; (row * src_size[1]) as usize];
        for y in 0..src_size[1] {
            let colour = if y < bar_h { GREEN } else { MAGENTA };
            for x in 0..src_size[0] {
                data[(y * row + x * 4) as usize..][..4].copy_from_slice(&colour);
            }
        }
        let layout = wgpu::TexelCopyBufferLayout { bytes_per_row: Some(row), ..Default::default() };
        queue.write_texture(source.as_image_copy(), &data, layout, source.size());

        let mut state = State::new(&device, FORMAT, blur_format(true));
        let body = Vec2::new(out_size[0] as f32, out_size[1] as f32);
        let viewport = [0., bar_h as f32, out_size[0] as f32, out_size[1] as f32];
        let output = [out_size[0] as f32, out_size[1] as f32];

        for linear_light in [false, true] {
            // Upright clipped body matches the magenta foreground everywhere with zero green bleed.
            let upright = Wall { curvature: 0., ..Wall::default() }.uniforms(body, viewport, output);
            let upright_bytes = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, out_size, &upright, linear_light),
            );
            for y in 0..out_size[1] {
                for x in 0..out_size[0] {
                    let px = pixel(&upright_bytes, out_size[0], x, y);
                    assert_eq!(px[3], 255, "linear={linear_light} upright ({x},{y}) alpha");
                    for c in 0..3 {
                        assert!(
                            px[c].abs_diff(MAGENTA[c]) <= 1,
                            "linear={linear_light} upright ({x},{y}): {px:?} vs {MAGENTA:?}"
                        );
                    }
                }
            }

            // Tilted + DoF-blurred wall keeps every lit pixel free of tab-bar green bleed
            // and emits transparent [0,0,0,0] outside the leaned sheet.
            let tilted = Wall {
                tilt: Vec2::new(-18f32.to_radians(), 0.),
                focus: Vec2::new(96., 24.),
                blur: 16.,
                ..Wall::default()
            }
            .uniforms(body, viewport, output);
            let tilted_bytes = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, out_size, &tilted, linear_light),
            );
            let center = pixel(&tilted_bytes, out_size[0], 64, 24);
            assert_eq!(center[3], 255, "linear={linear_light} center opaque: {center:?}");
            for c in 0..3 {
                assert!(
                    center[c].abs_diff(MAGENTA[c]) <= 2,
                    "linear={linear_light} center {center:?} vs {MAGENTA:?}"
                );
            }
            for y in 0..out_size[1] {
                for x in 0..out_size[0] {
                    let px = pixel(&tilted_bytes, out_size[0], x, y);
                    assert!(
                        px[1] <= 44,
                        "linear={linear_light} tilted ({x},{y}) leaked tab-bar green: {px:?}"
                    );
                }
            }
            let corners = [
                pixel(&tilted_bytes, out_size[0], 0, 0),
                pixel(&tilted_bytes, out_size[0], out_size[0] - 1, 0),
                pixel(&tilted_bytes, out_size[0], 0, out_size[1] - 1),
                pixel(&tilted_bytes, out_size[0], out_size[0] - 1, out_size[1] - 1),
            ];
            assert!(
                corners.contains(&[0, 0, 0, 0]),
                "linear={linear_light} tilted wall must leave transparent backdrop gaps at outer corners: {corners:?}"
            );

            // Extreme lean keeps outside pixels strictly transparent and never samples above viewport.y.
            let extreme = Wall {
                tilt: Vec2::new(0.8, -0.6),
                ..Wall::default()
            }
            .uniforms(body, viewport, output);
            let extreme_bytes = read_rgba(
                &device,
                &queue,
                &state.render_linear(&queue, &source, out_size, &extreme, linear_light),
            );
            let extreme_corners = [
                pixel(&extreme_bytes, out_size[0], 0, 0),
                pixel(&extreme_bytes, out_size[0], out_size[0] - 1, 0),
                pixel(&extreme_bytes, out_size[0], 0, out_size[1] - 1),
                pixel(&extreme_bytes, out_size[0], out_size[0] - 1, out_size[1] - 1),
            ];
            assert!(
                extreme_corners.contains(&[0, 0, 0, 0]),
                "linear={linear_light} extreme lean must keep uncovered corners transparent: {extreme_corners:?}"
            );
            for y in 0..out_size[1] {
                for x in 0..out_size[0] {
                    let px = pixel(&extreme_bytes, out_size[0], x, y);
                    assert!(
                        px[1] <= 44,
                        "linear={linear_light} extreme ({x},{y}) leaked tab-bar green: {px:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn low_memory_clears_pyramid_and_outputs_and_rebuilds_identically() {
        let (device, queue) = test_device();
        let size = [64, 64];
        let source = upload_split(&device, &queue, size, RED, BLUE);
        let u = front_uniforms([64., 64.], 80.);
        let mut state = State::new(&device, FORMAT, blur_format(true));
        let first = state.render_levels(&queue, &source, size, &u, 4, false);
        let expected = read_rgba(&device, &queue, &first);
        assert_eq!((state.temp_h.len(), state.blur_v.len()), (4, 4));
        assert!(state.outputs.output_len() > 0);
        assert!(state.blur_groups[1..].iter().any(Option::is_some));
        assert_eq!(Rc::strong_count(&first), 2);

        CACHE.with_borrow_mut(|slot| *slot = Some(state));
        clear_targets();
        CACHE.with_borrow(|slot| {
            let state = slot.as_ref().expect("low-memory trim keeps compiled pipelines");
            assert_eq!(state.size, [0, 0]);
            assert_eq!(state.outputs.output_len(), 0);
            assert!(state.temp_h.is_empty() && state.blur_v.is_empty());
            assert!(state.blur_groups.iter().all(Option::is_none));
        });
        assert_eq!(Rc::strong_count(&first), 1, "in-flight output stays alive");
        assert_eq!(read_rgba(&device, &queue, &first), expected);

        let rebuilt = CACHE.with_borrow_mut(|slot| {
            slot.as_mut().unwrap().render_levels(&queue, &source, size, &u, 4, false)
        });
        assert_eq!(read_rgba(&device, &queue, &rebuilt), expected);

        clear_cache();
        assert!(CACHE.with_borrow(Option::is_none), "surface release drops cached state");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn front_uniforms(size: [f32; 2], radius: f32) -> Uniforms {
        Uniforms {
            viewport: [0., 0., size[0], size[1]],
            rect: [-1., -1., 2., 2.],
            extent: [2., 2., size[0], size[1]],
            eye: [0., 0., 1., 0.],
            right: [1., 0., 0., 0.],
            up: [0., 1., 0., 0.],
            forward: [0., 0., -1., 0.],
            lens: [2., radius, 100., 0.],
            sheet: [1., 0., 0., 0.],
            ..Default::default()
        }
    }

    #[test]
    fn pyramid_levels_is_conservative_for_tilt_warp_scale_and_non_finite() {
        let size = [1024., 768.];
        let levels = |edit: fn(&mut Uniforms)| {
            let mut u = front_uniforms(size, 3.);
            edit(&mut u);
            pyramid_levels(&u)
        };
        for (radius, expected) in [(0., 0), (0.4, 0), (3., 1), (8., 2), (18., 3), (80., 4)] {
            assert_eq!(pyramid_levels(&front_uniforms(size, radius)), expected, "radius {radius}");
        }
        // Scaled basis: footprint x4 -> sigma ~4.9 -> 2 levels.
        assert_eq!(levels(|u| (u.right[0], u.up[1]) = (4., 4.)), 2);
        // Tilt, roll, warps and non-finite input fall back to all 4 levels.
        assert_eq!(levels(|u| u.forward = [0.1, 0., -0.995, 0.]), 4);
        assert_eq!(levels(|u| u.right[2] = 0.01), 4);
        assert_eq!(levels(|u| u.saddle[3] = 1.), 4);
        assert_eq!(levels(|u| u.wave_params[0] = 0.05), 4);
        assert_eq!(levels(|u| u.wave_meta[0] = 1), 4);
        assert_eq!(levels(|u| u.lens[1] = f32::NAN), 4);
        assert_eq!(levels(|u| u.lens[0] = f32::NAN), 4);
        assert_eq!(levels(|u| u.extent[2] = 0.), 4);
        // Inset edge margin increases the source-texel footprint (`1 / (1 - 2*m)`).
        assert_eq!(levels(|u| (u.edge_shadow[2], u.edge_shadow[3]) = (0.375, 0.375)), 2);
        assert_eq!(levels(|u| u.edge_shadow[2] = 0.5), 4);
        assert_eq!(levels(|u| u.edge_shadow[2] = f32::NAN), 4);
    }

    #[test]
    fn propagate_linear_light_preserves_source_tag() {
        let lit = gpui::LayerTexture::new(()).with_linear_light(true);
        let plain = gpui::LayerTexture::new(());
        assert!(propagate_linear_light(&lit, gpui::LayerTexture::new(())).is_linear_light());
        assert!(!propagate_linear_light(&plain, gpui::LayerTexture::new(()).with_linear_light(true)).is_linear_light());
    }

    #[test]
    fn clear_targets_and_clear_cache_are_safe_when_empty() {
        clear_targets();
        clear_cache();
        assert!(CACHE.with_borrow(Option::is_none));
    }
}
