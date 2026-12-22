//! The session switch's flying pieces on wgpu (Android, Linux, Windows):
//! `render::draw` of session_transition, with session_scatter.wgsl.
//!
//! With a lens, the 3D flight also gets Godot's ink depth of field
//! (session_scatter_dof.wgsl). Flat 2D and dof off run the plain pass only;
//! the depth-of-field pipelines compile on first use.
use super::scatter::{Camera, NEAR, Vertex};
use graffitty_scene_core::depth_blur::{self, INK_BAND_RADII, INK_FIRST_WIDE_BAND, INK_MAX_RADIUS, InkLens};
use gpui_wgpu::{LayerCommands, wgpu};
use std::{
    cell::{OnceCell, RefCell},
    rc::{Rc, Weak},
};

struct Pipeline {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    state: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    dof: OnceCell<Dof>,
}

/// The depth-of-field pipelines for one device and ink format.
struct Dof {
    /// session_scatter.wgsl `piece_ink_dof`: ink plus nearest view depth.
    scatter: wgpu::RenderPipeline,
    tile: wgpu::RenderPipeline,
    x: wgpu::RenderPipeline,
    /// Adds each band to its resolution's sum.
    y: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// 1×1 stand-ins for bindings a pass does not read.
    blank: wgpu::TextureView,
    blank_depth: wgpu::TextureView,
    _blanks: [wgpu::Texture; 2],
}

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// View depth and tile radii.
const VIEW_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// Band sums: premultiplied ink, blendable (Godot uses rgba16f too).
const BAND: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The clear view depth: no piece, beyond the far plane.
const FAR: f64 = 1000.;

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> Pipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("session_scatter"),
        source: wgpu::ShaderSource::Wgsl(include_str!("session_scatter.wgsl").into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("session_scatter"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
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
    let state = piece_state(device, &module, &layout, "piece_ink", &[Some(ink_target(format))]);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("session_scatter"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    Pipeline { device: device.clone(), format, state, layout, sampler, dof: OnceCell::new() }
}

// Premultiplied over; cell_shatter draws with depth_draw_always, so the
// nearer piece wins.
fn ink_target(format: wgpu::TextureFormat) -> wgpu::ColorTargetState {
    let over = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color: over, alpha: over }), write_mask: wgpu::ColorWrites::ALL }
}

fn piece_state(
    device: &wgpu::Device,
    module: &wgpu::ShaderModule,
    layout: &wgpu::BindGroupLayout,
    entry: &str,
    targets: &[Option<wgpu::ColorTargetState>],
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("session_scatter"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let float = |location, offset, format| wgpu::VertexAttribute { format, offset, shader_location: location };
    use wgpu::VertexFormat::{Float32, Float32x2, Float32x3, Float32x4};
    let attributes = [
        float(0, 0, Float32x3),
        float(1, 12, Float32),
        float(2, 16, Float32x2),
        float(3, 24, Float32),
        float(4, 28, Float32),
        float(5, 32, Float32x4),
        float(6, 48, Float32x3),
        float(7, 60, Float32),
        float(8, 64, Float32x3),
    ];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("session_scatter"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("piece_vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &attributes,
            })],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets,
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn dof_pipelines(p: &Pipeline) -> Dof {
    let device = &p.device;
    let piece_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("session_scatter"),
        source: wgpu::ShaderSource::Wgsl(include_str!("session_scatter.wgsl").into()),
    });
    let view_depth = wgpu::ColorTargetState { format: VIEW_DEPTH, blend: None, write_mask: wgpu::ColorWrites::ALL };
    let scatter = piece_state(device, &piece_module, &p.layout, "piece_ink_dof", &[Some(ink_target(p.format)), Some(view_depth)]);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("session_scatter_dof"),
        source: wgpu::ShaderSource::Wgsl(include_str!("session_scatter_dof.wgsl").into()),
    });
    let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("session_scatter_dof"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            texture(1, true),
            texture(2, false),
            texture(3, false),
            texture(4, true),
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("session_scatter_dof"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pass = |entry: &str, format, blend| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("dof_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    };
    let add = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let blanks = [BAND, VIEW_DEPTH].map(|format| target(device, [1, 1], format, wgpu::TextureUsages::TEXTURE_BINDING));
    Dof {
        scatter,
        tile: pass("dof_tile", VIEW_DEPTH, None),
        x: pass("dof_x", BAND, None),
        y: pass("dof_y", BAND, Some(wgpu::BlendState { color: add, alpha: add })),
        resolve: pass("dof_resolve", p.format, None),
        layout,
        blank: blanks[0].create_view(&Default::default()),
        blank_depth: blanks[1].create_view(&Default::default()),
        _blanks: blanks,
    }
}

fn target(device: &wgpu::Device, [width, height]: [u32; 2], format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("session_scatter"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn checked_target(
    device: &wgpu::Device,
    vertices: &[Vertex],
    logical: [f32; 2],
    backing: f32,
) -> Option<[u32; 2]> {
    let limits = device.limits();
    let extent = crate::layer_pass_wgpu::bounded_extent(
        logical,
        backing,
        limits.max_texture_dimension_2d,
    )?;
    let vertex_bytes =
        (std::mem::size_of_val(vertices) as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    let index_bytes = ((vertices.len() as u64 / 4) * 6 * std::mem::size_of::<u32>() as u64)
        .next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
    (vertex_bytes <= limits.max_buffer_size && index_bytes <= limits.max_buffer_size)
        .then(|| graffitty_scene_core::scatter_motion::overlay_size(
            extent, cfg!(any(target_os = "android", target_os = "ios")),
        ))
}

/// The pieces drawn over `[bx, by, bw, bh]` (window logical pixels), each
/// sampling `source`, the window-sized snapshot.
///
/// `lens` is the 3D flight's depth of field: `None` for Flat 2D, dof off or
/// a zero lens, which costs nothing beyond the plain pass.
///
/// The output keeps the snapshot's encoding and linear-light tag. A
/// linear-light snapshot stores `encode(L * a)`: the shader fades and shades
/// it in linear light, and GPUI composites it in linear light, as it does the
/// live panes. Untagged, translucent panes would change colour in flight.
pub fn draw(
    commands: &LayerCommands,
    layer: &gpui::LayerTexture,
    vertices: &[Vertex],
    camera: Camera,
    [bx, by, bw, bh]: [f32; 4],
    backing: f32,
    shared: Option<&super::FrameDepth<wgpu::Texture>>,
    lens: Option<InkLens>,
    scratch_slot: Option<&ScratchSlot>,
) -> Option<gpui::LayerTexture> {
    let linear = layer.is_linear_light();
    let source = commands.texture(layer)?;
    let device = commands.device();
    let [width, height] = checked_target(device, vertices, [bw, bh], backing)?;
    let format = source.format();
    let pipeline = PIPELINE.with_borrow_mut(|cached| {
        if !cached.as_ref().is_some_and(|p| p.device == *device && p.format == format) {
            *cached = Some(Rc::new(pipeline(device, format)));
        }
        cached.clone()
    })?;
    let texture = |format, usage| target(device, [width, height], format, usage);
    let sampled = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let color = texture(format, sampled);
    let (depth, load) = super::FrameDepth::attachment(shared, [bx, by, bw, bh], || {
        texture(DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT)
    });
    let color_view = color.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());
    // Empty flights stay transparent, so they skip the blur too.
    // Some GLES devices can draw the pieces but lack the float targets for blur.
    // A capped mobile target is stretched back over the screen. Godot blurs
    // 3D flights at native size, so the lens shrinks with the raster.
    let native = crate::layer_pass_wgpu::bounded_extent([bw, bh], backing, device.limits().max_texture_dimension_2d);
    let scale = native.map_or(1., |native| raster_scale([width, height], native));
    let lens = lens.map(|l| l.at_raster_scale(scale)).filter(|&l| {
        dof_active(l) && !vertices.is_empty() && commands.float_layer_blending
            && device.limits().max_color_attachments >= 2
    });
    let dof = lens.map(|_| pipeline.dof.get_or_init(|| dof_pipelines(&pipeline)));
    // Sequential layers and frames of a flight share one scratch set.
    let mut scratch = dof.map(|_| Scratch::take(scratch_slot, device, [width, height]));
    let view_depth_view = scratch.as_ref().map(|s| s.view_depth.view.clone());
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("session_scatter") });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Session switch letters and dust"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                }),
                view_depth_view.as_ref().map(|view| wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: FAR, g: 0., b: 0., a: 0. }),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ][..if dof.is_some() { 2 } else { 1 }],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(1.) },
                    store: if shared.is_some() { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard },
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if !vertices.is_empty() {
            let projection = projection(camera, [bx, by, bw, bh], linear);
            let mut indices = Vec::with_capacity(vertices.len() / 4 * 6);
            for quad in 0..(vertices.len() / 4) as u32 {
                let a = quad * 4;
                indices.extend([a, a + 1, a + 2, a, a + 2, a + 3]);
            }
            let buffer = |label, bytes: &[u8], usage| {
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
                    usage: usage | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                commands.queue().write_buffer(&buffer, 0, bytes);
                buffer
            };
            let vertex_buffer = buffer("session_scatter_vertices", bytes(vertices), wgpu::BufferUsages::VERTEX);
            let index_buffer = buffer("session_scatter_indices", bytes(&indices), wgpu::BufferUsages::INDEX);
            let uniforms = buffer("session_scatter_projection", bytes(&projection), wgpu::BufferUsages::UNIFORM);
            let source_view = source.create_view(&Default::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("session_scatter"),
                layout: &pipeline.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&source_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&pipeline.sampler) },
                ],
            });
            pass.set_pipeline(dof.map_or(&pipeline.state, |d| &d.scatter));
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
            pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..indices.len() as u32, 0, 0..1);
        }
    }
    if let (Some(dof), Some(lens), Some(scratch)) = (dof, lens, scratch.as_mut()) {
        depth_of_field(device, commands.queue(), &mut encoder, Ink { dof, sampler: &pipeline.sampler }, scratch, &color, lens, linear);
    }
    commands.queue().submit([encoder.finish()]);
    // The next draw encodes after this submission, so queue order keeps
    // each layer's scratch use apart.
    if let Some(scratch) = scratch {
        scratch.keep(scratch_slot);
    }
    Some(commands.layer(color).with_linear_light(linear))
}

/// The flight raster's pixels per screen pixel: below one when the
/// mobile pixel cap (`scatter_motion::overlay_size`) shrank `target`.
fn raster_scale([w, h]: [u32; 2], [nw, nh]: [u32; 2]) -> f32 {
    ((f64::from(w) * f64::from(h)) / (f64::from(nw.max(1)) * f64::from(nh.max(1)))).sqrt() as f32
}

/// Godot skips the effect without a radius, a floor or a limit.
fn dof_active(lens: InkLens) -> bool {
    (lens.radius > 0. || lens.minimum > 0.) && lens.limit > 0.
}

struct Ink<'a> {
    dof: &'a Dof,
    sampler: &'a wgpu::Sampler,
}

/// A sampled render target and its view.
struct Target {
    /// Read by the reuse tests; the view alone keeps it alive.
    #[cfg_attr(not(test), allow(dead_code))]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Target {
    fn new(device: &wgpu::Device, extent: [u32; 2], format: wgpu::TextureFormat) -> Self {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let texture = target(device, extent, format, usage);
        let view = texture.create_view(&Default::default());
        Self { texture, view }
    }
}

/// The tile pass, an x and y pass per band, and the resolve.
const UNIFORM_SLOTS: usize = 2 + 2 * INK_BAND_RADII.len();
/// session_scatter_dof.wgsl's `Dof`: 8 vec4s.
const UNIFORM_BYTES: u64 = std::mem::size_of::<[f32; 32]>() as u64;

/// One pass's uniform slot, on the device's offset alignment.
fn uniform_stride(alignment: u32) -> u64 {
    UNIFORM_BYTES.next_multiple_of(u64::from(alignment.max(1)))
}

/// The depth-of-field scratch for one target size: view depth, tile radii,
/// the band sums a lens reaches and one uniform slot per pass.
///
/// A flight's layers draw one after another and its frames repeat the size,
/// so one set serves them all. A new size or device replaces it, and
/// It lives in its flight's [`ScratchSlot`], so it is freed with the flight.
struct Scratch {
    device: wgpu::Device,
    size: [u32; 2],
    /// The [`clear_scratch`] generation it was made in.
    generation: u64,
    view_depth: Target,
    tiles: Target,
    /// `[x pass, band sum]` at full and half resolution, made on first use.
    full: Option<[Target; 2]>,
    wide: Option<[Target; 2]>,
    uniforms: wgpu::Buffer,
    stride: u64,
}

/// One window's flight's depth-of-field scratch (session_transition's
/// `Flight`). Another window's flight keeps its own, so an idle window never
/// frees a set a flying one reuses; the set goes when its flight ends,
/// is cancelled or its window closes.
#[derive(Default)]
pub(super) struct ScratchSlot(Rc<RefCell<Option<Scratch>>>);

thread_local! {
    static PIPELINE: RefCell<Option<Rc<Pipeline>>> = const { RefCell::new(None) };
    /// Bumped by [`clear_scratch`]: sets from earlier generations are stale.
    static GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Live flight scratch slots so low-memory / surface-release cleanup
    /// drops held GPU textures immediately instead of waiting for the next draw.
    static SLOTS: RefCell<Vec<Weak<RefCell<Option<Scratch>>>>> = const { RefCell::new(Vec::new()) };
}

fn register_slot(slot: &Rc<RefCell<Option<Scratch>>>) {
    let ptr = Rc::as_ptr(slot);
    SLOTS.with(|slots| {
        if let Ok(mut slots) = slots.try_borrow_mut() {
            slots.retain(|weak| weak.strong_count() > 0);
            if !slots.iter().any(|weak| Weak::as_ptr(weak) == ptr) {
                slots.push(Rc::downgrade(slot));
            }
        }
    });
}

/// Releases every flight's kept depth-of-field scratch immediately and bumps
/// the generation so an in-flight draw will not stash a stale set back
/// (low-memory trim; compiled pipelines stay ready).
pub(super) fn clear_scratch() {
    GENERATION.set(GENERATION.get().wrapping_add(1));
    let live: Vec<_> = SLOTS.with(|slots| {
        if let Ok(mut slots) = slots.try_borrow_mut() {
            slots.retain(|weak| weak.strong_count() > 0);
            slots.iter().filter_map(Weak::upgrade).collect()
        } else {
            Vec::new()
        }
    });
    for slot in live {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            guard.take();
        }
    }
}

/// Releases both kept depth-of-field scratch and cached pipelines
/// (Android surface release / GPU recovery).
#[allow(dead_code)]
pub(super) fn clear_cache() {
    clear_scratch();
    PIPELINE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = None;
        }
    });
}

impl Scratch {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let stride = uniform_stride(device.limits().min_uniform_buffer_offset_alignment);
        Self {
            device: device.clone(),
            size,
            generation: GENERATION.get(),
            view_depth: Target::new(device, size, VIEW_DEPTH),
            tiles: Target::new(device, size.map(|n| n.div_ceil(8)), VIEW_DEPTH),
            full: None,
            wide: None,
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("session_scatter_dof"),
                size: stride * UNIFORM_SLOTS as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            stride,
        }
    }

    /// `slot`'s kept set for `size` on `device`. Any other or stale set is
    /// freed before its replacement is made.
    fn take(slot: Option<&ScratchSlot>, device: &wgpu::Device, size: [u32; 2]) -> Self {
        slot.and_then(|slot| slot.0.take())
            .filter(|kept| kept.device == *device && kept.size == size && kept.generation == GENERATION.get())
            .unwrap_or_else(|| Self::new(device, size))
    }

    /// Keeps the set in `slot` for the flight's next layer or frame;
    /// without a slot or after [`clear_scratch`] it is freed now.
    fn keep(self, slot: Option<&ScratchSlot>) {
        if self.generation != GENERATION.get() {
            return;
        }
        if let Some(slot) = slot {
            slot.0.replace(Some(self));
            register_slot(&slot.0);
        }
    }

    /// Makes the band sums `plan` resolves.
    fn reach(&mut self, plan: &BandPlan) {
        let pair = |device: &wgpu::Device, extent| [Target::new(device, extent, BAND), Target::new(device, extent, BAND)];
        if plan.full && self.full.is_none() {
            self.full = Some(pair(&self.device, self.size));
        }
        if plan.half && self.wide.is_none() {
            self.wide = Some(pair(&self.device, self.size.map(|n| n.div_ceil(2))));
        }
    }
}

/// InkDepthOfField's passes over the flight's `ink` and the scratch's view
/// depth. The resolve reads only the band sums, so it writes the blurred
/// ink back into `ink`.
#[allow(clippy::too_many_arguments)]
fn depth_of_field(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: &mut wgpu::CommandEncoder,
    Ink { dof, sampler }: Ink,
    scratch: &mut Scratch,
    ink: &wgpu::Texture,
    lens: InkLens,
    linear: bool,
) {
    let plan = band_plan(lens);
    scratch.reach(&plan);
    let Scratch { size, view_depth, tiles, full, wide, uniforms: buffer, stride, .. } = &*scratch;
    let full = full.as_ref().filter(|_| plan.full).map(|pair| pair.each_ref().map(|t| &t.view));
    let wide = wide.as_ref().filter(|_| plan.half).map(|pair| pair.each_ref().map(|t| &t.view));
    let (tiles, depth) = (&tiles.view, &view_depth.view);
    let ink = ink.create_view(&Default::default());
    let mut slot = 0;
    let mut run = |state: &wgpu::RenderPipeline, out: &wgpu::TextureView, clear: bool, uniforms: [f32; 32], inputs: [&wgpu::TextureView; 3]| {
        debug_assert!(slot < UNIFORM_SLOTS);
        let offset = slot as u64 * stride;
        slot += 1;
        queue.write_buffer(buffer, offset, bytes(&uniforms));
        let [source, tile, half_sum] = inputs;
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("session_scatter_dof"),
            layout: &dof.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer,
                        offset,
                        size: wgpu::BufferSize::new(UNIFORM_BYTES),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(source) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(depth) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(tile) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(half_sum) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Session switch depth of field"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: out,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if clear { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(state);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    };
    let uniforms = |band: [f32; 4], step: [f32; 4], taps: [f32; 16]| dof_uniforms(lens, *size, linear, band, step, taps);
    run(&dof.tile, tiles, true, uniforms([0.; 4], [0.; 4], [0.; 16]), [&ink, &dof.blank_depth, &dof.blank]);
    for band in &plan.bands {
        let [x, sum] = if band.stride == 2 { wide } else { full }.expect("planned resolution");
        let (reach, taps) = band_taps(band.radii[1], band.stride);
        let row = [band.radii[0], band.radii[1], band.radii[2], band.stride as f32];
        let step = [reach as f32, 0., 0., 0.];
        run(&dof.x, x, true, uniforms(row, step, taps), [&ink, tiles, &dof.blank]);
        run(&dof.y, sum, band.clear, uniforms(row, step, taps), [x, tiles, &dof.blank]);
    }
    let step = [0., 0., f32::from(u8::from(plan.full)), f32::from(u8::from(plan.half))];
    let full_sum = full.map_or(&dof.blank, |[_, sum]| sum);
    let half_sum = wide.map_or(&dof.blank, |[_, sum]| sum);
    run(&dof.resolve, &ink, true, uniforms([0.; 4], step, [0.; 16]), [full_sum, tiles, half_sum]);
}

/// session_scatter_dof.wgsl's `Dof`.
fn dof_uniforms(lens: InkLens, [w, h]: [u32; 2], linear: bool, band: [f32; 4], step: [f32; 4], taps: [f32; 16]) -> [f32; 32] {
    let mut out = [0.; 32];
    out[..4].copy_from_slice(&[lens.focus, lens.radius, lens.depth_range, f32::from(u8::from(linear))]);
    out[4..8].copy_from_slice(&[w as f32, h as f32, lens.limit, lens.minimum]);
    out[8..12].copy_from_slice(&band);
    out[12..16].copy_from_slice(&step);
    out[16..].copy_from_slice(&taps);
    out
}

/// One band's pass pair: `[previous, own, next]` radii, `stride` 2 at half
/// resolution, and whether it starts its resolution's sum.
#[derive(Debug, PartialEq)]
struct Band {
    radii: [f32; 3],
    stride: u32,
    clear: bool,
}

/// The reachable bands (`depth_blur::ink_bands`) and which sums resolve.
#[derive(Debug, PartialEq)]
struct BandPlan {
    bands: Vec<Band>,
    full: bool,
    half: bool,
}

fn band_plan(lens: InkLens) -> BandPlan {
    let (first, last) = depth_blur::ink_bands(lens);
    let top = INK_BAND_RADII.len() - 1;
    let bands = (first..=last)
        .map(|i| {
            let wide = i >= INK_FIRST_WIDE_BAND;
            Band {
                radii: [INK_BAND_RADII[i.saturating_sub(1)], INK_BAND_RADII[i], INK_BAND_RADII[(i + 1).min(top)]],
                stride: if wide { 2 } else { 1 },
                clear: i == if wide { first.max(INK_FIRST_WIDE_BAND) } else { first },
            }
        })
        .collect();
    BandPlan { bands, full: first < INK_FIRST_WIDE_BAND, half: last >= INK_FIRST_WIDE_BAND }
}

/// InkDepthOfField's `kernel`: a Gaussian that fades to zero at `radius`.
fn kernel(offset: f32, radius: f32) -> f32 {
    if radius <= 0.45 {
        return if offset == 0. { 1. } else { 0. };
    }
    let t = offset.abs() / radius;
    (-3. * t * t).exp() * (1. - depth_blur::smoothstep(0.85, 1., t))
}

/// A band's normalized taps `0..=reach` on its grid (`radius / stride`).
fn band_taps(radius: f32, stride: u32) -> (u32, [f32; 16]) {
    let r = radius / stride as f32;
    let reach = (r.ceil() as u32).min(15);
    let mut normalization = 1.;
    for i in 1..=INK_MAX_RADIUS as u32 {
        if i as f32 >= r {
            break;
        }
        normalization += 2. * kernel(i as f32, r);
    }
    let mut taps = [0.; 16];
    for (lane, tap) in taps.iter_mut().enumerate().take(reach as usize + 1) {
        *tap = kernel(lane as f32, r) / normalization;
    }
    (reach, taps)
}

/// `session_scatter.wgsl`'s `Projection`: clip space of this target, from
/// FlightOverlay3D's lens, then `[near, far, linear, 0]`.
fn projection(camera: Camera, [bx, by, bw, bh]: [f32; 4], linear: bool) -> [f32; 8] {
    let g = camera.focal();
    let [ww, wh] = camera.window;
    [
        2. * (ww * 0.5 - bx) / bw - 1.,
        2. * g / bw,
        1. - 2. * (wh * 0.5 - by) / bh,
        2. * g / bh,
        NEAR,
        1000.,
        f32::from(linear),
        0.,
    ]
}

/// The bytes of plain `f32`/`u32` data (Vertex is `repr(C)`, all `f32`).
fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    // SAFETY: T is plain old data without padding bytes.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn scatter_pipeline_can_read_the_capture_encoding_in_the_fragment_stage() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, _queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _pipeline = pipeline(&device, wgpu::TextureFormat::Bgra8Unorm);
        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid session scatter pipeline: {error}");
        }
    }

    /// Every depth-of-field pipeline validates, and a whole pass chain at
    /// every band encodes without validation errors, including odd sizes
    /// whose half and tile grids round up.
    #[test]
    fn depth_of_field_pipelines_and_passes_validate() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let dof = pipeline.dof.get_or_init(|| dof_pipelines(&pipeline));
        let size = [37, 21];
        let sampled = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let ink = target(&device, size, format, sampled);
        let lens = InkLens { focus: 10., radius: 8., depth_range: 0.4, limit: 24., minimum: 0. };
        // Each layer submits before the next reuses the scratch, as in draw.
        let mut scratch = Scratch::new(&device, size);
        for (lens, linear) in [(lens, false), (InkLens { minimum: 4.5, radius: 0., ..lens }, true), (InkLens { minimum: 12., ..lens }, false)] {
            let mut encoder = device.create_command_encoder(&Default::default());
            depth_of_field(&device, &queue, &mut encoder, Ink { dof, sampler: &pipeline.sampler }, &mut scratch, &ink, lens, linear);
            queue.submit([encoder.finish()]);
        }
        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid session scatter depth of field: {error}");
        }
    }

    /// Later layers and frames of one flight reuse its kept scratch, a new
    /// size or a GPU recovery replaces it, another window's flight keeps its
    /// own, and dropping the flight's slot frees it.
    #[test]
    fn depth_of_field_scratch_lives_with_its_flight() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let dof = pipeline.dof.get_or_init(|| dof_pipelines(&pipeline));
        let sampled = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let lens = InkLens { focus: 10., radius: 8., depth_range: 0.4, limit: 24., minimum: 0. };
        let size = [37, 21];
        let draw = |slot: Option<&ScratchSlot>, size| {
            let ink = target(&device, size, format, sampled);
            let mut scratch = Scratch::take(slot, &device, size);
            let mut encoder = device.create_command_encoder(&Default::default());
            depth_of_field(&device, &queue, &mut encoder, Ink { dof, sampler: &pipeline.sampler }, &mut scratch, &ink, lens, false);
            queue.submit([encoder.finish()]);
            let made = (scratch.view_depth.texture.clone(), scratch.full.as_ref().map(|[x, _]| x.texture.clone()), scratch.uniforms.clone());
            scratch.keep(slot);
            made
        };
        let (window, peer) = (ScratchSlot::default(), ScratchSlot::default());
        let first = draw(Some(&window), size);
        assert!(first.1.is_some(), "this lens reaches the full-resolution bands");
        assert_eq!(draw(Some(&window), size), first, "the next layer and frame reuse every texture and the uniforms");
        // UI-17: the other window flies with its own set, and an idle window
        // drawing nothing never touches either.
        let other = draw(Some(&peer), size);
        assert_ne!(other.0, first.0);
        assert_eq!(draw(Some(&window), size), first, "the peer's flight leaves this one's set");
        assert_eq!(draw(Some(&peer), size), other);
        let resized = draw(Some(&window), [40, 21]);
        assert_ne!(resized.0, first.0, "a resized flight gets its own set");
        assert!(window.0.borrow().as_ref().is_some_and(|s| s.size == [40, 21]), "only the newest set is kept");
        clear_scratch();
        assert!(window.0.borrow().is_none() && peer.0.borrow().is_none(), "clear_scratch frees kept sets immediately");
        assert_ne!(draw(Some(&window), [40, 21]).0, resized.0, "GPU recovery replaces it");
        let _peer_after = draw(Some(&peer), size);
        assert!(draw(None, size).0 != first.0 && window.0.borrow().is_some(), "a draw without a flight keeps nothing");
        drop(window);
        assert!(peer.0.borrow().is_some(), "ending one flight frees only its set");
        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid reused session scatter depth of field: {error}");
        }
    }

    #[test]
    fn low_memory_drops_live_scratch_without_pipeline_and_surface_release_drops_both() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, _queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        PIPELINE.with_borrow_mut(|slot| *slot = Some(Rc::new(pipeline(&device, format))));

        let slot = ScratchSlot::default();
        let in_flight = Scratch::take(Some(&slot), &device, [37, 21]);
        Scratch::new(&device, [37, 21]).keep(Some(&slot));
        assert!(slot.0.borrow().is_some());

        clear_scratch();
        assert!(slot.0.borrow().is_none(), "low-memory trim frees kept scratch immediately");
        assert!(PIPELINE.with_borrow(Option::is_some), "low-memory trim keeps compiled pipelines");
        // An in-flight draw from the earlier generation does not repopulate the slot.
        in_flight.keep(Some(&slot));
        assert!(slot.0.borrow().is_none());

        clear_cache();
        assert!(PIPELINE.with_borrow(Option::is_none), "surface release drops cached pipelines");
    }

    /// One flight layer as `draw` encodes it, without `LayerCommands`: the
    /// whole `size` target at backing 1, sharing `shared` depth like
    /// overlapping flights, then blurred with `lens`.
    #[allow(clippy::too_many_arguments)]
    fn draw_layer(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &Pipeline,
        source: &wgpu::Texture,
        vertices: &[Vertex],
        camera: Camera,
        shared: Option<&super::super::FrameDepth<wgpu::Texture>>,
        lens: InkLens,
    ) -> wgpu::Texture {
        let size = [source.width(), source.height()];
        let rect = [0., 0., size[0] as f32, size[1] as f32];
        let sampled = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
        let color = target(device, size, pipeline.format, sampled);
        let (depth, load) = super::super::FrameDepth::attachment(shared, rect, || target(device, size, DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT));
        let dof = pipeline.dof.get_or_init(|| dof_pipelines(pipeline));
        let mut scratch = Scratch::new(device, size);
        let (color_view, depth_view) = (color.create_view(&Default::default()), depth.create_view(&Default::default()));
        let mut indices = Vec::new();
        for quad in 0..(vertices.len() / 4) as u32 {
            let a = quad * 4;
            indices.extend([a, a + 1, a + 2, a, a + 2, a + 3]);
        }
        let buffer = |bytes: &[u8], usage| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let vertex_buffer = buffer(bytes(vertices), wgpu::BufferUsages::VERTEX);
        let index_buffer = buffer(bytes(&indices), wgpu::BufferUsages::INDEX);
        let uniforms = buffer(bytes(&projection(camera, rect, false)), wgpu::BufferUsages::UNIFORM);
        let source_view = source.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&source_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&pipeline.sampler) },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &scratch.view_depth.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color { r: FAR, g: 0., b: 0., a: 0. }),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(1.) },
                        store: if shared.is_some() { wgpu::StoreOp::Store } else { wgpu::StoreOp::Discard },
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&dof.scatter);
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
            pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..indices.len() as u32, 0, 0..1);
        }
        depth_of_field(device, queue, &mut encoder, Ink { dof, sampler: &pipeline.sampler }, &mut scratch, &color, lens, false);
        queue.submit([encoder.finish()]);
        color
    }

    /// `texture`'s alpha bytes (4-byte texels, 64-texel rows).
    fn alpha(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
        let [w, h] = [texture.width(), texture.height()];
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(w * h * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
        let data = readback.slice(..).get_mapped_range().expect("mapped readback");
        data.chunks_exact(4).map(|texel| texel[3]).collect()
    }

    /// r61: a defocused near flight (A, painted first) must not cut a hole
    /// in a later, farther flight (B). Godot gives each group its own depth
    /// (TransitionInk.gd) and composites later groups over earlier ones, so
    /// B stays whole. The control shares depth and must show the hole, which
    /// proves the probe sees the failure.
    #[test]
    fn a_blurred_near_flight_does_not_cut_a_later_flight() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        const SIZE: u32 = 64;
        let source = target(&device, [SIZE, SIZE], format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &vec![255; (SIZE * SIZE * 4) as usize],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: None },
            wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
        );
        let camera = Camera::new([SIZE as f32; 2]);
        // A square `half` px from the centre at view `depth`, sampling white.
        let square = |half: f32, depth: f32| {
            let e = half * depth / camera.focal();
            [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[x, y]: [f32; 2]| Vertex {
                eye: [x * e, y * e, -depth],
                fade: 1.,
                uv: [32. + x * 8., 32. - y * 8.],
                chunked: 0.,
                volume_depth: 0.,
                bounds: [0., 0., SIZE as f32, SIZE as f32],
                volume_point: [0.; 3],
                face_index: 0.,
                volume_ray: [0.; 3],
                _pad: 0.,
            })
        };
        let near = square(8., 5.);
        let far = square(48., super::super::scatter::DISTANCE);
        // Focused on B; A's 20 px circle of confusion reaches the wide bands.
        let lens = InkLens { focus: super::super::scatter::DISTANCE, radius: 8., depth_range: 0.4, limit: 24., minimum: 0. };
        let flights = |shared: Option<&super::super::FrameDepth<wgpu::Texture>>| {
            draw_layer(&device, &queue, &pipeline, &source, &near, camera, shared, lens);
            alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &far, camera, shared, lens))
        };
        let at = |a: &[u8], x: u32, y: u32| a[(y * SIZE + x) as usize];
        let centre = SIZE / 2;

        let cut = flights(Some(&super::super::FrameDepth::default()));
        assert!(at(&cut, centre, centre) < 8, "control: shared depth cuts B ({})", at(&cut, centre, centre));
        assert!(at(&cut, 2, 2) > 247, "control: B outside A stays opaque ({})", at(&cut, 2, 2));

        let depth = super::super::shared_flight_depth(true, true);
        let whole = flights(depth.as_deref());
        assert!(at(&whole, centre, centre) > 247, "B behind blurred A keeps its ink ({})", at(&whole, centre, centre));
        assert!(at(&whole, 2, 2) > 247);
        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid flight layer: {error}");
        }
    }

    #[test]
    fn checked_target_rejects_oversized_scatter_canvas() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let mut limits = wgpu::Limits::downlevel_defaults()
            .using_resolution(adapter.limits())
            .using_alignment(adapter.limits());
        let cap = 256u32.min(adapter.limits().max_texture_dimension_2d);
        limits.max_texture_dimension_2d = cap;
        let (device, _queue) = gpui::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("scatter_limit_test"),
            required_limits: limits,
            ..Default::default()
        }))
        .unwrap();
        let c = cap as f32;
        assert_eq!(checked_target(&device, &[], [c, c], 1.), Some([cap, cap]));
        assert_eq!(checked_target(&device, &[], [c + 1., 1.], 1.), None);
        assert_eq!(checked_target(&device, &[], [1., c + 1.], 1.), None);
        assert_eq!(checked_target(&device, &[], [(c - 0.1) / 3., 10.], 3.), Some([cap, 30]));
        assert_eq!(checked_target(&device, &[], [(c + 0.5) / 3., 10.], 3.), None);
    }

    /// The shader learns the snapshot's encoding from `range.z`; the lens
    /// is the same either way, and the window centre maps to clip centre.
    #[test]
    fn projection_carries_the_snapshot_encoding() {
        let camera = Camera::new([800., 600.]);
        let target = [0., 0., 800., 600.];
        let display = projection(camera, target, false);
        let linear = projection(camera, target, true);
        assert_eq!((display[6], linear[6]), (0., 1.));
        assert_eq!(display[..6], linear[..6]);
        assert_eq!([display[0], display[2]], [0., 0.]);
        assert_eq!([display[4], display[5], display[7]], [NEAR, 1000., 0.]);
    }

    /// Full BGRA readback of `texture` (`w` must be a multiple of 64 for 256-byte row alignment).
    fn readback_bgra(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
        let [w, h] = [texture.width(), texture.height()];
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(w * h * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
        readback.slice(..).get_mapped_range().expect("mapped readback").to_vec()
    }

    /// Mirrors dust_transition_smoke.gd on wgpu: 45 dense lines of magenta text
    /// render intact at phase = 0.0 (> 1000 magenta pixels) and leave zero
    /// residual ink at phase = 1.0.
    #[test]
    fn dense_departure_renders_intact_at_zero_and_empty_at_one() {
        use super::super::{Clock, Pane, Scatter, scatter, vertices};

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);

        const WIDTH: u32 = 640;
        const HEIGHT: u32 = 640;
        let cell = [10., 12.];
        let pane = Pane::fixture([20., 20., 600., 600.], [40., 40.], cell, [560., 560.]);
        let mut cells = Vec::with_capacity(45 * 55);
        let mut pixels = vec![0_u8; (WIDTH * HEIGHT * 4) as usize];
        for row in 0..45_i32 {
            for col in 0..55_i32 {
                cells.push(scatter::Cell::new(col, row, 1));
                let x0 = (pane.grid[0] + col as f32 * cell[0]) as usize;
                let y0 = (pane.grid[1] + row as f32 * cell[1]) as usize;
                for y in y0 + 2..y0 + 10 {
                    for x in x0 + 2..x0 + 8 {
                        if x == x0 + 2 || x == x0 + 7 || y == y0 + 2 || y == y0 + 9 {
                            let at = (y * WIDTH as usize + x) * 4;
                            // BGRA8 magenta: B=255, G=0, R=255, A=255.
                            pixels[at..at + 4].copy_from_slice(&[255, 0, 255, 255]);
                        }
                    }
                }
            }
        }
        let source = target(&device, [WIDTH, HEIGHT], format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(WIDTH * 4), rows_per_image: None },
            wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
        );

        let panes = [pane];
        let cuts = vec![(cells.clone(), cells.len())];
        let settings = serde_json::json!({ "fly_ratio_sparse": 0.5, "fly_ratio_dense": 0.2 });
        let built = Scatter::build(&panes, &cuts, 1., &settings, false, 1.);
        assert!(!built.letters.is_empty() && !built.dust.is_empty());

        let camera = Camera::new([WIDTH as f32, HEIGHT as f32]);
        let rect = [0., 0., WIDTH as f32, HEIGHT as f32];
        // Focused on the resting plane (`scatter::DISTANCE`), matching `draw_layer`'s DoF resolve path.
        let lens = InkLens { focus: super::super::scatter::DISTANCE, radius: 8., depth_range: 0.4, limit: 24., minimum: 0. };
        let count_magenta = |buf: &[u8]| {
            buf.chunks_exact(4).filter(|p| p[0] > 76 && p[2] > 76 && p[1] < 52 && p[3] > 128).count()
        };

        let start_verts = vertices(&panes, &built, Clock::Departure(0.), rect, camera, 1.);
        let start_tex = draw_layer(&device, &queue, &pipeline, &source, &start_verts, camera, None, lens);
        let start_bgra = readback_bgra(&device, &queue, &start_tex);
        assert!(
            count_magenta(&start_bgra) > 1000,
            "phase 0.0 must render intact magenta text, got {} pixels",
            count_magenta(&start_bgra),
        );

        let end_verts = vertices(&panes, &built, Clock::Departure(1.), rect, camera, 1.);
        let end_tex = draw_layer(&device, &queue, &pipeline, &source, &end_verts, camera, None, lens);
        let end_bgra = readback_bgra(&device, &queue, &end_tex);
        assert_eq!(count_magenta(&end_bgra), 0, "phase 1.0 must leave zero magenta pixels");
        assert_eq!(
            end_bgra.chunks_exact(4).filter(|p| p[3] > 0).count(),
            0,
            "phase 1.0 must leave zero residual alpha pixels",
        );

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid dense departure wgpu pass: {error}");
        }
    }

    /// 256×256 transparent canvas with Godot `ink_dof_smoke.gd`'s 8×56 white
    /// vertical stroke at `(124, 100)`.
    fn thin_stroke_source(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        const SIZE: u32 = 256;
        let mut pixels = vec![0_u8; (SIZE * SIZE * 4) as usize];
        for y in 100..156 {
            for x in 124..132 {
                let at = ((y * SIZE + x) * 4) as usize;
                pixels[at..at + 4].fill(255);
            }
        }
        let source = target(
            device,
            [SIZE, SIZE],
            format,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &source,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
        );
        source
    }

    /// Full-pixel-aligned quad mapping screen `[x0, y0, x1, y1]` (top-down on a
    /// 256×256 target) to source texel rect `uv` at view depth `depth > 0`.
    fn dof_quad(camera: Camera, screen: [f32; 4], uv: [f32; 4], depth: f32) -> [Vertex; 4] {
        let k = depth / camera.focal();
        let half = 128.0_f32;
        [
            ([screen[0], screen[1]], [uv[0], uv[1]]),
            ([screen[2], screen[1]], [uv[2], uv[1]]),
            ([screen[2], screen[3]], [uv[2], uv[3]]),
            ([screen[0], screen[3]], [uv[0], uv[3]]),
        ]
        .map(|([px, py], uv)| Vertex {
            eye: [(px - half) * k, (half - py) * k, -depth],
            fade: 1.,
            uv,
            chunked: 0.,
            volume_depth: 0.,
            bounds: [0., 0., 256., 256.],
            volume_point: [0.; 3],
            face_index: 0.,
            volume_ray: [0.; 3],
            _pad: 0.,
        })
    }

    fn alpha_at_256(alphas: &[u8], x: u32, y: u32) -> f32 {
        f32::from(alphas[(y * 256 + x) as usize]) / 255.0
    }

    fn total_coverage(alphas: &[u8]) -> f64 {
        alphas.iter().map(|&a| f64::from(a) / 255.0).sum()
    }

    /// Mirrors `ink_dof_smoke.gd` thin-stroke defocus and in-focus footprint checks:
    /// horizontal/vertical spread into transparency, rounded-corner propagation,
    /// softened stroke edge, normalized coverage conservation, and in-focus sharpness.
    #[test]
    fn thin_stroke_dof_spreads_both_axes_preserves_coverage_and_focus_footprint() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let source = thin_stroke_source(&device, &queue, format);
        let camera = Camera::new([256., 256.]);
        let quad = dof_quad(camera, [0., 0., 256., 256.], [0., 0., 256., 256.], 2.0);

        let sharp_lens = InkLens { focus: 2., radius: 0., depth_range: 0.5, limit: 0., minimum: 0. };
        let sharp = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &quad, camera, None, sharp_lens));

        let blur_lens = InkLens { focus: 1., radius: 12., depth_range: 0.5, limit: 24., minimum: 0. };
        let blurred = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &quad, camera, None, blur_lens));

        assert!(alpha_at_256(&sharp, 120, 128) < 0.001 && alpha_at_256(&blurred, 120, 128) > 0.02, "horizontal spread into transparency");
        assert!(alpha_at_256(&sharp, 128, 96) < 0.001 && alpha_at_256(&blurred, 128, 96) > 0.01, "vertical spread into transparency");
        assert!(alpha_at_256(&blurred, 120, 96) > 0.001, "vertical blur carries horizontal coverage into corners");
        assert!(alpha_at_256(&blurred, 124, 128) < 0.8, "original stroke edge is softened");
        let ratio = total_coverage(&blurred) / total_coverage(&sharp);
        assert!((ratio - 1.0).abs() < 0.03, "normalized blur preserves thin-stroke coverage: {ratio:.4}");

        let focus_lens = InkLens { focus: 2., radius: 12., depth_range: 0.5, limit: 24., minimum: 0. };
        let focused = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &quad, camera, None, focus_lens));
        let focus_ratio = total_coverage(&focused) / total_coverage(&sharp);
        assert!(
            (focus_ratio - 1.0).abs() < 0.01 && alpha_at_256(&focused, 120, 128) < 0.001,
            "in-focus stroke retains original footprint: ratio={focus_ratio:.4}, outside={:.4}",
            alpha_at_256(&focused, 120, 128),
        );

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid thin-stroke wgpu DoF pass: {error}");
        }
    }

    /// Mirrors `ink_dof_smoke.gd` uniform-floor vs variable-depth kernel parity
    /// across band radii and between-band radii.
    #[test]
    fn uniform_floor_matches_variable_depth_kernel_across_bands() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let source = thin_stroke_source(&device, &queue, format);
        let camera = Camera::new([256., 256.]);
        let quad = dof_quad(camera, [0., 0., 256., 256.], [0., 0., 256., 256.], 2.0);

        for radius in [6.0_f32, 4.5, 12.0, 18.0, 24.0, 3.0] {
            let variable_lens = InkLens { focus: 1., radius, depth_range: 0.5, limit: 24., minimum: 0. };
            let uniform_lens = InkLens { focus: 1., radius: 0., depth_range: 0.5, limit: 24., minimum: radius };
            let variable = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &quad, camera, None, variable_lens));
            let uniform = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &quad, camera, None, uniform_lens));
            let mut max_err = 0.0_f32;
            for y in 88..168 {
                for x in 112..144 {
                    max_err = max_err.max((alpha_at_256(&variable, x, y) - alpha_at_256(&uniform, x, y)).abs());
                }
            }
            assert!(max_err < 0.002, "uniform {radius:.1} px arrival matches depth kernel (max alpha error {max_err:.4})");
        }

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid uniform-floor wgpu DoF pass: {error}");
        }
    }

    /// Mirrors `ink_dof_smoke.gd` mixed-depth overlap: a focused 2×56 foreground
    /// stroke at `z = -1` occluding the middle of a defocused 8×56 stroke at
    /// `z = -2` preserves 2D blur coverage `0.09995 ± 0.01` at `(127, 96)`.
    #[test]
    fn mixed_depth_overlap_preserves_two_dimensional_blur_coverage() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let source = thin_stroke_source(&device, &queue, format);
        let camera = Camera::new([256., 256.]);

        let mut verts = Vec::with_capacity(8);
        verts.extend_from_slice(&dof_quad(camera, [0., 0., 256., 256.], [0., 0., 256., 256.], 2.0));
        verts.extend_from_slice(&dof_quad(camera, [127., 100., 129., 156.], [127., 100., 129., 156.], 1.0));
        let lens = InkLens { focus: 1., radius: 12., depth_range: 0.5, limit: 24., minimum: 0. };
        let mixed = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &verts, camera, None, lens));
        let sample = alpha_at_256(&mixed, 127, 96);
        assert!(
            (sample - 0.09995).abs() < 0.01,
            "mixed depths retain expected 2D blur coverage at (127,96): got {sample:.5}",
        );

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid mixed-depth wgpu DoF pass: {error}");
        }
    }

    /// Mirrors `ink_dof_smoke.gd` nearby release cohort coherence: strokes at
    /// `z = -2` and `z = -1.94` under `departure_lens(0.0263, 8, 0.08)` agree
    /// within `< 0.015` alpha across the stroke neighborhood.
    #[test]
    fn nearby_departure_cohorts_share_coherent_blur() {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let source = thin_stroke_source(&device, &queue, format);
        let camera = Camera::new([256., 256.]);

        let (start_range, start_floor) = depth_blur::departure_lens(0.0263, 8.0, 0.0);
        assert!((start_range - 0.0263).abs() < 1e-6 && start_floor.abs() < 1e-6);
        let (depth_range, minimum) = depth_blur::departure_lens(0.0263, 8.0, 0.08);
        let lens = InkLens { focus: 2., radius: 8., depth_range, limit: 24., minimum };

        // Left stroke at x=92..100 (z=-2.0) and right cohort at x=156..164 (z=-1.94),
        // matching Godot's x = ±0.5 shift on a 4-unit ortho view (64 px apart).
        let mut verts = Vec::with_capacity(8);
        verts.extend_from_slice(&dof_quad(camera, [0., 0., 128., 256.], [32., 0., 160., 256.], 2.0));
        verts.extend_from_slice(&dof_quad(camera, [128., 0., 256., 256.], [96., 0., 224., 256.], 1.94));
        let cohorts = alpha(&device, &queue, &draw_layer(&device, &queue, &pipeline, &source, &verts, camera, None, lens));

        let mut max_diff = 0.0_f32;
        for y in 85..171 {
            for x in 80..112 {
                max_diff = max_diff.max((alpha_at_256(&cohorts, x, y) - alpha_at_256(&cohorts, x + 64, y)).abs());
            }
        }
        assert!(max_diff < 0.015, "nearby departure cohorts must have coherent blur: max diff {max_diff:.4}");

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid departure-cohort wgpu DoF pass: {error}");
        }
    }

    /// Plain (non-DoF) scatter pass onto a `size` BGRA target with explicit
    /// `linear` encoding flag, matching `draw()`'s `lens: None` path.
    fn draw_plain(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pipeline: &Pipeline,
        source: &wgpu::Texture,
        vertices: &[Vertex],
        camera: Camera,
        size: [u32; 2],
        linear: bool,
    ) -> wgpu::Texture {
        let rect = [0., 0., size[0] as f32, size[1] as f32];
        let sampled = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        let color = target(device, size, pipeline.format, sampled);
        let depth = target(device, size, DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT);
        let (color_view, depth_view) = (color.create_view(&Default::default()), depth.create_view(&Default::default()));
        let mut indices = Vec::with_capacity(vertices.len() / 4 * 6);
        for quad in 0..(vertices.len() / 4) as u32 {
            let a = quad * 4;
            indices.extend([a, a + 1, a + 2, a, a + 2, a + 3]);
        }
        let buffer = |bytes: &[u8], usage| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: (bytes.len() as u64).next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !vertices.is_empty() {
                let vertex_buffer = buffer(bytes(vertices), wgpu::BufferUsages::VERTEX);
                let index_buffer = buffer(bytes(&indices), wgpu::BufferUsages::INDEX);
                let uniforms = buffer(bytes(&projection(camera, rect, linear)), wgpu::BufferUsages::UNIFORM);
                let source_view = source.create_view(&Default::default());
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&source_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&pipeline.sampler) },
                    ],
                });
                pass.set_pipeline(&pipeline.state);
                pass.set_bind_group(0, &group, &[]);
                pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                pass.set_index_buffer(index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..indices.len() as u32, 0, 0..1);
            }
        }
        queue.submit([encoder.finish()]);
        color
    }

    /// Mirrors `scatter_color_smoke.gd` on wgpu: 16×16 dense grid capped to 12
    /// multiline blocks preserves coloured, dim (`α = 0.45`) and antialiased
    /// ink at `Clock::Departure(0.)` and `Clock::Arrival(0.)` for both display
    /// and linear-light encodings.
    #[test]
    fn colored_dim_antialiased_ink_matches_live_on_departure_and_arrival() {
        use super::super::{Clock, Pane, Scatter, scatter, vertices};

        let decode = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let encode = |l: f32| {
            let l = l.max(0.);
            if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
        };
        let to_u8 = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        let palette: [([f32; 3], f32); 4] = [
            ([0x80 as f32 / 255., 0xb9 as f32 / 255., 0xad as f32 / 255.], 1.0),
            ([0xff as f32 / 255., 0xd4 as f32 / 255., 0x7a as f32 / 255.], 0.45),
            ([0x86 as f32 / 255., 0xa8 as f32 / 255., 0xff as f32 / 255.], 1.0),
            ([0xd8 as f32 / 255., 0xda as f32 / 255., 0xde as f32 / 255.], 0.45),
        ];

        const SIZE: u32 = 256;
        let pane = Pane::fixture([0., 0., 256., 256.], [0., 0.], [16., 16.], [256., 256.]);
        let cells: Vec<_> = (0..16).flat_map(|y| (0..16).map(move |x| scatter::Cell::new(x, y, 1))).collect();
        let panes = [pane];
        let cuts = vec![(cells.clone(), cells.len())];
        let settings = serde_json::json!({ "max_blocks": 12 });
        let built = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
        assert!(built.letters.len() <= 12 && built.dust.is_empty(), "bounded whole blocks: {}", built.letters.len());
        assert!(built.letters.iter().any(|s| s.rect[3] > 16.5), "dense text uses multiline blocks");
        let total_area: f32 = built.letters.iter().map(|s| s.rect[2] * s.rect[3]).sum();
        assert!((total_area - 256. * 256.).abs() < 1., "multiline blocks cover the full grid: {total_area}");
        assert!(built.letters.iter().all(|s| (s.rect[3] / 16.).round() >= 2. && s.rank >= 0. && s.rank < 1.));

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);
        let camera = Camera::new([SIZE as f32, SIZE as f32]);
        let rect = [0., 0., SIZE as f32, SIZE as f32];

        for linear in [false, true] {
            let mut pixels = vec![0_u8; (SIZE * SIZE * 4) as usize];
            for (band, &(rgb, base_a)) in palette.iter().enumerate() {
                let y0 = band * 60 + 8;
                for y in y0..y0 + 44 {
                    for x in 16..240 {
                        // Antialiased ramp along the outer 3 px border of each coloured glyph band.
                        let dx = (x - 16).min(239 - x).min(3) as f32 / 3.;
                        let dy = (y - y0).min(y0 + 43 - y).min(3) as f32 / 3.;
                        let cov = dx.min(dy).clamp(0.15, 1.);
                        let a = base_a * cov;
                        let out = rgb.map(|c| if linear { encode(decode(c) * a) } else { c * a });
                        let at = (y * SIZE as usize + x) * 4;
                        pixels[at..at + 4].copy_from_slice(&[to_u8(out[2]), to_u8(out[1]), to_u8(out[0]), to_u8(a)]);
                    }
                }
            }
            let source = target(&device, [SIZE, SIZE], format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: None },
                wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
            );

            for (label, clock) in [("3D departure", Clock::Departure(0.)), ("3D arrival", Clock::Arrival(0.))] {
                let verts = vertices(&panes, &built, clock, rect, camera, 1.);
                let out_tex = draw_plain(&device, &queue, &pipeline, &source, &verts, camera, [SIZE, SIZE], linear);
                let out = readback_bgra(&device, &queue, &out_tex);
                let (mut count, mut max_err, mut sum_err) = (0usize, 0.0_f32, 0.0_f64);
                for (a, b) in pixels.chunks_exact(4).zip(out.chunks_exact(4)) {
                    if a[3].max(b[3]) < 3 {
                        continue;
                    }
                    let err = (0..4).map(|c| f32::from(a[c].abs_diff(b[c])) / 255.).fold(0.0_f32, f32::max);
                    max_err = max_err.max(err);
                    sum_err += f64::from(err);
                    count += 1;
                }
                let mean = sum_err / count.max(1) as f64;
                assert!(
                    count > 1000 && max_err < 0.012 && mean < 0.002,
                    "{label} (linear={linear}): count={count}, max={max_err:.6}, mean={mean:.6}",
                );
            }
        }

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid scatter color wgpu pass: {error}");
        }
    }

    /// Mirrors `scatter_depth_smoke.gd` Part B on wgpu: 3D prism volume leaves
    /// rest & landing byte-identical to flat quads, shades tumbling side faces
    /// (`0.55`), never leaks adjacent red neighbour pixels, and clips behind
    /// the near plane while still fully opaque (`flight = 0.79`).
    #[test]
    fn letter_prism_shades_sides_clamps_neighbors_and_clips_past_eye() {
        use super::super::scatter;

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);

        const SRC: u32 = 256;
        const VIEW: u32 = 512;
        let mut pixels = vec![0_u8; (SRC * SRC * 4) as usize];
        for (x0, y0, w, h) in [(72, 40, 32, 176), (72, 40, 116, 32), (72, 104, 88, 32)] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    let at = (y * SRC as usize + x) * 4;
                    pixels[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        // Adjacent red run in the right half [128..256] (BGRA: B=0, G=0, R=255, A=255).
        for y in 0..SRC as usize {
            for x in 128..SRC as usize {
                let at = (y * SRC as usize + x) * 4;
                pixels[at..at + 4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        let source = target(&device, [SRC, SRC], format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SRC * 4), rows_per_image: None },
            wgpu::Extent3d { width: SRC, height: SRC, depth_or_array_layers: 1 },
        );

        let camera = Camera::new([VIEW as f32, VIEW as f32]);
        let piece = scatter::Piece {
            rect: [192., 192., 64., 128.],
            source: [0., 0., 128., 256.],
            rank: 0.,
            seed_at: [0.25, 0.5],
            sheet_uv: [0.375, 0.5],
        };
        let render_verts = |verts: &[Vertex]| {
            let tex = draw_plain(&device, &queue, &pipeline, &source, verts, camera, [VIEW, VIEW], false);
            readback_bgra(&device, &queue, &tex)
        };
        let shaded_pixels = |buf: &[u8]| -> i32 {
            buf.chunks_exact(4).filter(|p| p[3] > 230 && p[2] > 38 && p[2] < 217).count() as i32
        };

        let rest_verts = scatter::letter_vertices(&camera, &piece, 0., 1.);
        let flat = render_verts(&rest_verts[..4]);
        let rest = render_verts(&rest_verts);
        assert_eq!(flat, rest, "volume leaves assembled text pixel-identical");

        let mut best_sides = 0_i32;
        let mut leaked = 0usize;
        for flight in [0.1_f32, 0.2, 0.3, 0.4] {
            let volume_verts = scatter::letter_vertices(&camera, &piece, flight, 1.);
            let mut face_verts = volume_verts[..4].to_vec();
            for v in &mut face_verts {
                v.volume_depth = 0.;
            }
            let face = render_verts(&face_verts);
            let volume = render_verts(&volume_verts);
            for p in volume.chunks_exact(4) {
                if p[3] > 25 && i32::from(p[2]) > i32::from(p[1]) + 51 {
                    leaked += 1;
                }
            }
            best_sides = best_sides.max(shaded_pixels(&volume) - shaded_pixels(&face));
        }
        assert_eq!(leaked, 0, "moving text never samples neighbouring red run");
        assert!(best_sides > 50, "tumbling stroke has visible shaded side faces: {best_sides}");

        assert_eq!(scatter::opacity(0.79), 1., "flight 0.79 is still fully opaque");
        let past_eye_verts = scatter::letter_vertices(&camera, &piece, 0.79, 1.);
        let past_eye = render_verts(&past_eye_verts);
        let visible = past_eye.chunks_exact(4).filter(|p| p[3] > 2).count();
        assert_eq!(visible, 0, "geometry is clipped out of view before opacity fades: {visible}");

        let landed = render_verts(&rest_verts);
        assert_eq!(flat, landed, "landing removes extra faces without changing text");

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid scatter prism wgpu pass: {error}");
        }
    }

    /// Mirrors `scatter_visibility_smoke.gd` Part 1 on wgpu: production
    /// `Scatter::build` + `vertices(..., Clock::Departure(phase))` flies
    /// first-cohort green ink in front of a closer opaque red backing at
    /// `phase ∈ [0.3, 0.15]` (`> 100` green pixels) and restores resting
    /// stacking behind it at `phase == 0.0` (initially and after return), in
    /// either submission order.
    #[test]
    fn flying_cohort_clears_closer_backing_and_restores_stacking_at_zero() {
        use super::super::{Clock, Pane, Scatter, scatter, vertices};

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);

        const SIZE: u32 = 256;
        let mut pixels = vec![0_u8; (SIZE * SIZE * 4) as usize];
        for y in 0..SIZE as usize {
            for x in 0..SIZE as usize {
                let at = (y * SIZE as usize + x) * 4;
                let inside = (16..240).contains(&x) && (16..240).contains(&y);
                let bgra = if inside { [0, 255, 0, 255] } else { [0, 0, 255, 255] };
                pixels[at..at + 4].copy_from_slice(&bgra);
            }
        }
        let source = target(&device, [SIZE, SIZE], format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: None },
            wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
        );

        let pane = Pane::fixture([16., 16., 224., 224.], [16., 16.], [16., 16.], [224., 224.]);
        let cells: Vec<_> = (0..14).flat_map(|y| (0..14).map(move |x| scatter::Cell::new(x, y, 1))).collect();
        let panes = [pane];
        let cuts = vec![(cells.clone(), cells.len())];
        let settings = serde_json::json!({ "max_blocks": 12 });
        let built = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
        assert!(built.letters.iter().any(|s| s.rank < 0.2), "first release cohort present");

        let camera = Camera::new([SIZE as f32, SIZE as f32]);
        let rect = [0., 0., SIZE as f32, SIZE as f32];
        let backing_depth = scatter::DISTANCE - 0.2;
        let k = backing_depth / camera.focal();
        let backing_quad = [[0., 0.], [SIZE as f32, 0.], [SIZE as f32, SIZE as f32], [0., SIZE as f32]].map(|[x, y]| Vertex {
            eye: [(x - 128.) * k, (128. - y) * k, -backing_depth],
            uv: [0.5, 0.5],
            fade: 1.,
            ..Default::default()
        });

        for backing_first in [true, false] {
            for phase in [0.0_f32, 0.3, 0.15, 0.0] {
                let pieces = vertices(&panes, &built, Clock::Departure(phase), rect, camera, 1.);
                let mut combined = Vec::with_capacity(pieces.len() + backing_quad.len());
                if backing_first {
                    combined.extend_from_slice(&backing_quad);
                    combined.extend_from_slice(&pieces);
                } else {
                    combined.extend_from_slice(&pieces);
                    combined.extend_from_slice(&backing_quad);
                }
                let out_tex = draw_plain(&device, &queue, &pipeline, &source, &combined, camera, [SIZE, SIZE], false);
                let out = readback_bgra(&device, &queue, &out_tex);
                let green = out.chunks_exact(4).filter(|p| p[1] > 64 && p[3] > 64).count();
                if phase > 0.0 {
                    assert!(
                        green > 100,
                        "backing_first={backing_first} phase={phase}: flying cohort must clear closer backing ({green} px)",
                    );
                } else {
                    assert_eq!(
                        green, 0,
                        "backing_first={backing_first} phase={phase}: rest must restore stacking behind closer backing",
                    );
                }
            }
        }

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid scatter visibility wgpu pass: {error}");
        }
    }

    /// Mirrors `scatter_visibility_smoke.gd` Part 3 on wgpu: translucent
    /// (`α = 0.5`) premultiplied ink in the last release cohort stays within
    /// `< 0.03` RGBA between rest (`Clock::Departure(0.0)`), flight start
    /// (`Clock::Departure(0.0005)`), and the source panel for both display and
    /// linear-light encodings.
    #[test]
    fn translucent_unreleased_cohort_matches_between_rest_and_flight_start() {
        use super::super::{Clock, Pane, Scatter, scatter, vertices};

        let decode = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let encode = |l: f32| {
            let l = l.max(0.);
            if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
        };
        let to_u8 = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = pipeline(&device, format);

        const SIZE: u32 = 256;
        let pane = Pane::fixture([0., 0., 256., 256.], [0., 0.], [16., 16.], [256., 256.]);
        let cells: Vec<_> = (0..16).flat_map(|y| (0..16).map(move |x| scatter::Cell::new(x, y, 1))).collect();
        let panes = [pane];
        let cuts = vec![(cells.clone(), cells.len())];
        let settings = serde_json::json!({ "max_blocks": 12 });
        let built = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
        let last = built.letters.iter().max_by(|a, b| a.rank.total_cmp(&b.rank)).unwrap();
        assert!(last.rank >= 0.8, "last release cohort stays assembled at phase 0.0005");
        let cx = (last.rect[0] + last.rect[2] * 0.5) as usize;
        let cy = (last.rect[1] + last.rect[3] * 0.5) as usize;
        let sample_at = (cy * SIZE as usize + cx) * 4;

        let camera = Camera::new([SIZE as f32, SIZE as f32]);
        let rect = [0., 0., SIZE as f32, SIZE as f32];
        let rgb = [0.9_f32, 0.6, 0.3];
        let alpha = 0.5_f32;

        for linear in [false, true] {
            let premul = rgb.map(|c| if linear { encode(decode(c) * alpha) } else { c * alpha });
            let bgra = [to_u8(premul[2]), to_u8(premul[1]), to_u8(premul[0]), to_u8(alpha)];
            let mut pixels = vec![0_u8; (SIZE * SIZE * 4) as usize];
            for px in pixels.chunks_exact_mut(4) {
                px.copy_from_slice(&bgra);
            }
            let source = target(&device, [SIZE, SIZE], format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 4), rows_per_image: None },
                wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 },
            );

            let mut sampled = Vec::new();
            for phase in [0.0_f32, 0.0005] {
                let verts = vertices(&panes, &built, Clock::Departure(phase), rect, camera, 1.);
                let out_tex = draw_plain(&device, &queue, &pipeline, &source, &verts, camera, [SIZE, SIZE], linear);
                let out = readback_bgra(&device, &queue, &out_tex);
                let px: [u8; 4] = out[sample_at..sample_at + 4].try_into().unwrap();
                assert!(px[3] > 100, "linear={linear} phase={phase}: translucent pixel must be visible ({px:?})");
                sampled.push(px);
            }

            for (label, a, b) in [
                ("rest vs flight start", sampled[0], sampled[1]),
                ("source panel vs flight start", bgra, sampled[1]),
            ] {
                let rgb_err = (0..3)
                    .map(|c| f32::from(a[c].abs_diff(b[c])) / 255.)
                    .fold(0.0_f32, f32::max);
                let alpha_err = f32::from(a[3].abs_diff(b[3])) / 255.;
                assert!(
                    rgb_err < 0.03 && alpha_err < 0.03,
                    "linear={linear} {label}: {a:?} vs {b:?} (rgb_err={rgb_err:.4}, alpha_err={alpha_err:.4})",
                );
            }
        }

        if let Some(error) = gpui::block_on(scope.pop()) {
            panic!("Invalid scatter translucent wgpu pass: {error}");
        }
    }
}

#[cfg(test)]
mod dof_tests {
    use super::*;

    fn lens(radius: f32, limit: f32, minimum: f32) -> InkLens {
        InkLens { focus: 10., radius, depth_range: 0.4, limit, minimum }
    }

    #[test]
    fn flat_or_dof_off_lenses_skip_the_pass() {
        assert!(!dof_active(InkLens::default()));
        assert!(!dof_active(lens(8., 0., 0.)), "no limit, no blur");
        assert!(dof_active(lens(8., 24., 0.)));
        assert!(dof_active(lens(0., 24., 3.)), "the shared departure floor alone blurs");
    }

    /// Each resolution's first band clears its sum, later ones add to it,
    /// and only the resolutions a lens reaches are allocated and resolved.
    #[test]
    fn the_band_plan_follows_ink_bands() {
        let all = band_plan(lens(8., 24., 0.));
        assert_eq!((all.full, all.half, all.bands.len()), (true, true, 5));
        assert_eq!(all.bands.iter().map(|b| (b.stride, b.clear)).collect::<Vec<_>>(),
            [(1, true), (1, false), (1, false), (2, true), (2, false)]);
        assert_eq!(all.bands[0].radii, [0., 0., 3.]);
        assert_eq!(all.bands[4].radii, [12., 24., 24.]);
        let uniform = band_plan(lens(0., 24., 4.5));
        assert_eq!((uniform.full, uniform.half), (true, false), "4.5 px blends the 3 and 6 px bands only");
        assert_eq!(uniform.bands.iter().map(|b| b.radii[1]).collect::<Vec<_>>(), [3., 6.]);
        assert!(uniform.bands[0].clear && !uniform.bands[1].clear);
        let wide = band_plan(lens(8., 24., 12.));
        assert_eq!((wide.full, wide.half), (false, true), "a wide floor skips the full-resolution sum");
        assert!(wide.bands[0].clear && wide.bands[0].stride == 2);
    }

    /// The taps sum to one on each band's grid and fit the shader's 16 slots.
    #[test]
    fn band_taps_are_normalized_within_the_uniform() {
        for (radius, stride) in [(0., 1), (3., 1), (6., 1), (12., 2), (24., 2)] {
            let (reach, taps) = band_taps(radius, stride);
            assert!(reach <= 12, "{radius}: {reach}");
            let total = taps[0] + 2. * taps[1..=reach as usize].iter().sum::<f32>();
            assert!((total - 1.).abs() < 1e-5, "{radius} px sums to {total}");
            assert!(taps[reach as usize + 1..].iter().all(|&t| t == 0.));
        }
        assert_eq!(band_taps(0., 1), (0, { let mut t = [0.; 16]; t[0] = 1.; t }), "the sharp band copies");
    }

    /// The mobile cap's raster scale shrinks the lens so the stretched blur
    /// keeps Godot's native on-screen radius; desktop keeps it.
    #[test]
    fn a_capped_mobile_flight_shrinks_its_lens() {
        use graffitty_scene_core::scatter_motion::overlay_size;
        assert_eq!(raster_scale(overlay_size([1920, 1080], false), [1920, 1080]), 1.);
        assert_eq!(raster_scale(overlay_size([1000, 1500], true), [1000, 1500]), 1.);
        for native in [[1920, 1080], [1080, 2400], [1440, 3120]] {
            let capped = overlay_size(native, true);
            let scale = raster_scale(capped, native);
            assert!((scale - capped[0] as f32 / native[0] as f32).abs() < 2e-3, "{native:?}: {scale}");
            let raster = lens(8., 24., 0.).at_raster_scale(scale);
            // Stretched back by 1 / scale, the 24 px clamp is 24 screen px again.
            assert!((raster.limit / scale - 24.).abs() < 1e-3, "{native:?}: {}", raster.limit / scale);
        }
        let scale = raster_scale(overlay_size([1440, 3120], true), [1440, 3120]);
        assert!((scale - 0.578).abs() < 1e-3, "{scale}");
    }

    /// One uniform slot per pass covers the widest plan, on any alignment.
    #[test]
    fn the_uniform_ring_fits_every_pass() {
        let all = band_plan(lens(8., 24., 0.));
        assert_eq!(1 + 2 * all.bands.len() + 1, UNIFORM_SLOTS, "tile, x and y per band, resolve");
        assert_eq!([uniform_stride(256), uniform_stride(64), uniform_stride(0)], [256, 128, 128]);
    }

    #[test]
    fn dof_uniforms_match_the_shader_layout() {
        let l = InkLens { focus: 9., radius: 5., depth_range: 0.07, limit: 20., minimum: 1.5 };
        let (_, taps) = band_taps(6., 1);
        let u = dof_uniforms(l, [640, 480], true, [3., 6., 12., 1.], [6., 0., 1., 0.], taps);
        assert_eq!(u[..8], [9., 5., 0.07, 1., 640., 480., 20., 1.5]);
        assert_eq!(u[8..16], [3., 6., 12., 1., 6., 0., 1., 0.]);
        assert_eq!(u[16..], taps);
        assert_eq!(std::mem::size_of_val(&u), 128, "Dof is 8 vec4s");
    }
}
