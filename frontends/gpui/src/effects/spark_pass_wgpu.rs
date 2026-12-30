//! macOS's spark, sheet-warp and lightning passes on wgpu (Android, Linux,
//! Windows, macos-wgpu): The needle sparks (`sparks.wgsl`) and the cursor
//! bolt (`lightning.wgsl`) render in linear light (`Rgba16Float`, or
//! `Rgba8UnormSrgb` on GLES) and composite over the rendered workspace in
//! linear light (`sheet_warp.wgsl`).
use super::*;
use crate::layer_pass_wgpu::pool::{Kind, Policy, TargetPool};
use gpui_wgpu::{LayerCommands, wgpu};
use std::{cell::RefCell, rc::Rc};

/// Keep in step with `Sheet` in `sheet_warp.wgsl` (192-byte `Uniforms` +
/// 16-byte `spark_rect` + 16-byte `bolt_rect` + 32-byte `shade`).
#[repr(C)]
#[derive(Clone, Copy)]
struct SheetCompositeUniforms {
    sheet: sheet_warp::Uniforms,
    spark_rect: [f32; 4],
    /// Zero width: no bolt.
    bolt_rect: [f32; 4],
    /// Scenery sheet shade: the page in window device pixels (zero width: no
    /// shade), then (corner radius, edge shadow, shadow width, gloss).
    shade: [[f32; 4]; 2],
}

struct State {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    linear_format: wgpu::TextureFormat,
    sparks: (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    lightning: (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    lightning_linear: (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    composite: (wgpu::RenderPipeline, wgpu::BindGroupLayout),
    sampler: wgpu::Sampler,
    clear_source_view: wgpu::TextureView,
    clear_sparks_view: wgpu::TextureView,
    outputs: TargetPool<(), wgpu::Texture, wgpu::TextureView>,
    linear_targets: TargetPool<(), wgpu::Texture, wgpu::TextureView>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn sweep_targets(now: std::time::Instant) -> bool {
    crate::layer_pass_wgpu::sweep_state(&STATE, |state| {
        state.outputs.sweep(now) | state.linear_targets.sweep(now)
    })
}

/// Match `use_hdr_2d` (`Rgba16Float`) when half-float render+filter is
/// supported; fall back to `Rgba8UnormSrgb` on GLES so overlapping sparks still
/// blend in linear light and hardware-decode cleanly on sample.
fn linear_format(half_float: bool) -> wgpu::TextureFormat {
    if half_float {
        wgpu::TextureFormat::Rgba16Float
    } else {
        wgpu::TextureFormat::Rgba8UnormSrgb
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn blended_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &'static str,
    wgsl: &'static str,
    entries: [&str; 2],
    uniforms: u32,
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let entries_layout: Vec<_> = (0..uniforms)
        .map(|i| uniform_entry(i, wgpu::ShaderStages::VERTEX_FRAGMENT))
        .collect();
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &entries_layout,
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    // Premultiplied light over transparent, as the Metal passes blend.
    let blend = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    let state = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(entries[0]),
            compilation_options: Default::default(),
            buffers,
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entries[1]),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState { color: blend, alpha: blend }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    (state, layout)
}

fn composite_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> (wgpu::RenderPipeline, wgpu::BindGroupLayout) {
    let label = "sheet_warp";
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(include_str!("sheet_warp.wgsl").into()),
    });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
            texture_entry(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture_entry(3),
            texture_entry(4),
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let state = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("layer_vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("layer_ink"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    (state, layout)
}

fn alloc_target(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &'static str,
    size: [u32; 2],
) -> (wgpu::Texture, wgpu::TextureView) {
    let [width, height] = size.map(|v| v.max(1));
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | if cfg!(test) { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() },
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

impl State {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        linear_format: wgpu::TextureFormat,
    ) -> Self {
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4];
        let instances = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<sparks::Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        };
        let sparks = blended_pipeline(
            device,
            linear_format,
            "sparks",
            include_str!("sparks.wgsl"),
            ["spark_vertex", "spark_fragment"],
            1,
            &[Some(instances)],
        );
        let lightning = blended_pipeline(
            device,
            format,
            "lightning",
            include_str!("lightning.wgsl"),
            ["bolt_vertex", "bolt_fragment"],
            2,
            &[],
        );
        let lightning_linear = blended_pipeline(
            device,
            linear_format,
            "lightning_linear",
            include_str!("lightning.wgsl"),
            ["bolt_vertex", "bolt_fragment_linear"],
            2,
            &[],
        );
        let composite = composite_pipeline(device, format);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sheet_warp"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (_clear_src_tex, clear_source_view) = alloc_target(device, format, "spark_clear_src", [1, 1]);
        let (_clear_spk_tex, clear_sparks_view) = alloc_target(device, linear_format, "spark_clear_lin", [1, 1]);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("spark_pass_init"),
        });
        for view in [&clear_source_view, &clear_sparks_view] {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("spark_pass_clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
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
        }
        queue.submit([encoder.finish()]);
        Self {
            device: device.clone(),
            format,
            linear_format,
            sparks,
            lightning,
            lightning_linear,
            composite,
            sampler,
            clear_source_view,
            clear_sparks_view,
            outputs: TargetPool::new(Policy::CURRENT),
            linear_targets: TargetPool::new(Policy::CURRENT),
        }
    }

    fn clear_targets(&mut self) {
        self.outputs.clear();
        self.linear_targets.clear();
    }
}

/// Drops pooled output and linear scratch textures while keeping compiled
/// pipelines, sampler and 1x1 transparent stand-ins ready (low-memory trim).
#[allow(dead_code)]
pub(crate) fn clear_targets() {
    STATE.with(|cached| {
        if let Ok(mut cached) = cached.try_borrow_mut()
            && let Some(state) = cached.as_mut()
        {
            state.clear_targets();
        }
    });
}

/// Drops compiled pipelines, pooled targets and the cached device handle
/// (Android surface release / GPU recovery).
#[allow(dead_code)]
pub(crate) fn clear_cache() {
    STATE.with(|cached| {
        if let Ok(mut cached) = cached.try_borrow_mut() {
            *cached = None;
        }
    });
}

fn buffer(device: &wgpu::Device, queue: &wgpu::Queue, usage: wgpu::BufferUsages, bytes: &[u8]) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("spark_pass"),
        size: (bytes.len() as u64).next_multiple_of(16).max(16),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, bytes);
    buffer
}

/// Plain `f32`/`u32` data as bytes.
fn bytes<T: Copy>(value: &[T]) -> &[u8] {
    // SAFETY: callers pass `repr(C)` f32/u32 data without padding bytes.
    unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), std::mem::size_of_val(value)) }
}

fn encode_sparks_pass(
    commands: &LayerCommands,
    state: &State,
    encoder: &mut wgpu::CommandEncoder,
    target_view: &wgpu::TextureView,
    instances: &[sparks::Instance],
    view: [f32; 8],
) {
    let uniforms = buffer(commands.device(), commands.queue(), wgpu::BufferUsages::UNIFORM, bytes(&view));
    let data = buffer(commands.device(), commands.queue(), wgpu::BufferUsages::VERTEX, bytes(instances));
    let group = commands.device().create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sparks"),
        layout: &state.sparks.1,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniforms.as_entire_binding() }],
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("sparks_linear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target_view,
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
    pass.set_pipeline(&state.sparks.0);
    pass.set_bind_group(0, &group, &[]);
    pass.set_vertex_buffer(0, data.slice(..));
    pass.draw(0..4, 0..instances.len() as u32);
}

/// The bolt over transparent `target_view` (cleared): linear light for the
/// workspace composite, or premultiplied sRGB for the pane-local layer.
/// `view` is the pane origin and scale in target device pixels and its extent.
fn encode_bolt_pass(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipeline: &(wgpu::RenderPipeline, wgpu::BindGroupLayout),
    encoder: &mut wgpu::CommandEncoder,
    target_view: &wgpu::TextureView,
    bolt: &Lightning,
    view: [f32; 8],
) {
    let shape = buffer(device, queue, wgpu::BufferUsages::UNIFORM, bytes(std::slice::from_ref(bolt)));
    let placement = buffer(device, queue, wgpu::BufferUsages::UNIFORM, bytes(&view));
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("lightning"),
        layout: &pipeline.1,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: shape.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: placement.as_entire_binding() },
        ],
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("lightning"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target_view,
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
    pass.set_pipeline(&pipeline.0);
    pass.set_bind_group(0, &group, &[]);
    pass.draw(0..4, 0..1);
}

#[allow(clippy::too_many_arguments)]
fn encode_composite_pass(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    state: &State,
    encoder: &mut wgpu::CommandEncoder,
    source_view: &wgpu::TextureView,
    sparks_view: &wgpu::TextureView,
    bolt_view: &wgpu::TextureView,
    output_view: &wgpu::TextureView,
    uniforms: &SheetCompositeUniforms,
) {
    let uniform_buf = buffer(
        device,
        queue,
        wgpu::BufferUsages::UNIFORM,
        bytes(std::slice::from_ref(uniforms)),
    );
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("sheet_warp"),
        layout: &state.composite.1,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: uniform_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(source_view) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&state.sampler) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sparks_view) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(bolt_view) },
        ],
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("sheet_warp"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: output_view,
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
    pass.set_pipeline(&state.composite.0);
    pass.set_bind_group(0, &group, &[]);
    pass.draw(0..4, 0..1);
}

fn with_state<R>(
    commands: &LayerCommands,
    format: wgpu::TextureFormat,
    run: impl FnOnce(&mut State) -> R,
) -> R {
    let device = commands.device();
    let lin = linear_format(commands.filterable_rgba16float_target);
    STATE.with_borrow_mut(|cached| {
        if !cached
            .as_ref()
            .is_some_and(|s| s.device == *device && s.format == format && s.linear_format == lin)
        {
            *cached = Some(State::new(device, commands.queue(), format, lin));
        }
        run(cached.as_mut().unwrap())
    })
}

/// Warps `source` (optional typing wave) and composites the cursor `bolt` and
/// `instances` in linear light over the rendered canvas in one command
/// submission, matching the HDR canvas (`use_hdr_2d`) +
/// `linear_canvas_encode` and Metal's `warp_sheet` / `lightning.metal`.
pub(super) fn composite_sheet(
    commands: &LayerCommands,
    source: &gpui::LayerTexture,
    uniforms: &sheet_warp::Uniforms,
    instances: &[sparks::Instance],
    bolt: Option<&WorldBolt>,
    world_origin_device: [f32; 2],
    backing: f32,
    shade: [[f32; 4]; 2],
) -> Option<gpui::LayerTexture> {
    let [out_x, out_y, w, h] = uniforms.output;
    if w < 1. || h < 1. {
        return None;
    }
    let output_size = [w as u32, h as u32];
    let source_tex = commands.texture(source)?;
    let format = source_tex.format();
    let device = commands.device();
    if output_size[0].max(output_size[1]) > device.limits().max_texture_dimension_2d {
        return None;
    }
    let world_in_output = [world_origin_device[0] - out_x, world_origin_device[1] - out_y];
    let spark_rect = (!instances.is_empty())
        .then(|| {
            let bounds = graffitty_scene_core::effects::spark_bounds(instances.iter().map(|i| {
                (
                    [i.position_velocity[0], i.position_velocity[1]],
                    [i.position_velocity[2], i.position_velocity[3]],
                    i.size_age_seed_unit[0],
                    sparks::unpack_blur(i.size_age_seed_unit[2]),
                    i.size_age_seed_unit[3],
                )
            }))?;
            graffitty_scene_core::effects::spark_device_rect(
                bounds,
                world_in_output,
                backing,
                output_size,
                64,
            )
        })
        .flatten();

    // The bolt's world bounds in device pixels, and its pane in that rect.
    let bolt_pass = bolt.and_then(|world| {
        let rect = graffitty_scene_core::effects::spark_device_rect(
            world.bounds(),
            world_in_output,
            backing,
            output_size,
            64,
        )?;
        let unit = world.zoom * backing;
        let view = [
            world_in_output[0] + world.origin[0] * backing - rect[0] as f32,
            world_in_output[1] + world.origin[1] * backing - rect[1] as f32,
            unit,
            unit,
            rect[2] as f32,
            rect[3] as f32,
            0.,
            0.,
        ];
        Some((&world.bolt, rect, view))
    });

    let mut sheet = *uniforms;
    sheet.has_sparks = u32::from(spark_rect.is_some());
    sheet._padding[0] = u32::from(source.is_linear_light());
    let composite_uniforms = SheetCompositeUniforms {
        sheet,
        spark_rect: spark_rect.map_or([0.; 4], |r| r.map(|v| v as f32)),
        bolt_rect: bolt_pass.map_or([0.; 4], |(_, r, _)| r.map(|v| v as f32)),
        shade,
    };

    let source_view = source_tex.create_view(&Default::default());
    let output_texture: Rc<wgpu::Texture> = with_state(commands, format, |state| {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("sheet_warp"),
        });
        // Holding the spark texture keeps the bolt from reusing it as a same-size temp.
        let (_sparks_texture, sparks_view) = if let Some([sx, sy, sw, sh]) = spark_rect {
            let lin = state.linear_format;
            let (lin_tex, lin_view) = state
                .linear_targets
                .acquire(Kind::Temp, &(), [sw, sh], |norm| {
                    alloc_target(device, lin, "sparks_linear", norm)
                });
            let lin_tex = lin_tex.clone();
            let lin_view = lin_view.clone();
            let view = [
                world_in_output[0] - sx as f32,
                world_in_output[1] - sy as f32,
                sw as f32,
                sh as f32,
                backing,
                0.,
                0.,
                0.,
            ];
            encode_sparks_pass(commands, state, &mut encoder, &lin_view, instances, view);
            (Some(lin_tex), lin_view)
        } else {
            (None, state.clear_sparks_view.clone())
        };
        let bolt_view = if let Some((bolt, [_, _, bw, bh], view)) = bolt_pass {
            let lin = state.linear_format;
            let (_, lin_view) = state
                .linear_targets
                .acquire(Kind::Temp, &(), [bw, bh], |norm| {
                    alloc_target(device, lin, "bolt_linear", norm)
                });
            let lin_view = lin_view.clone();
            encode_bolt_pass(device, commands.queue(), &state.lightning_linear, &mut encoder, &lin_view, bolt, view);
            lin_view
        } else {
            state.clear_sparks_view.clone()
        };
        let (out_tex, out_view) = state
            .outputs
            .acquire(Kind::Output, &(), output_size, |norm| {
                alloc_target(device, format, "sheet_warp_out", norm)
            });
        let out_tex = out_tex.clone();
        let out_view = out_view.clone();
        encode_composite_pass(
            device,
            commands.queue(),
            state,
            &mut encoder,
            &source_view,
            &sparks_view,
            &bolt_view,
            &out_view,
            &composite_uniforms,
        );
        commands.queue().submit([encoder.finish()]);
        out_tex
    });
    Some(commands.shared_layer(output_texture).with_linear_light(source.is_linear_light()))
}

/// The needle sparks over transparent `size` device pixels (pane-local
/// fallback when not composited over the full workspace canvas). Accumulates
/// overlapping sparks in linear light, then encodes premultiplied sRGB.
pub(super) fn sparks(
    commands: &LayerCommands,
    source: &gpui::LayerTexture,
    instances: &[sparks::Instance],
    view: [f32; 8],
    size: [u32; 2],
) -> Option<gpui::LayerTexture> {
    let size = size.map(|v| v.max(1));
    let format = commands.texture(source)?.format();
    let device = commands.device();
    if size[0].max(size[1]) > device.limits().max_texture_dimension_2d {
        return None;
    }
    let composite_uniforms = SheetCompositeUniforms {
        sheet: sheet_warp::Uniforms {
            output: [0., 0., size[0] as f32, size[1] as f32],
            center: [0.; 2],
            cursor: [0.; 2],
            amplitude: 0.,
            phase: 0.,
            wavelength: 1.,
            falloff: 1.,
            rings: [[0.; 4]; 8],
            count: 0,
            has_sparks: 1,
            _padding: [0; 2],
        },
        spark_rect: [0., 0., size[0] as f32, size[1] as f32],
        bolt_rect: [0.; 4],
        shade: [[0.; 4]; 2],
    };
    let output_texture: Rc<wgpu::Texture> = with_state(commands, format, |state| {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("spark_pass"),
        });
        let lin = state.linear_format;
        let (_, lin_view) = state
            .linear_targets
            .acquire(Kind::Temp, &(), size, |norm| {
                alloc_target(device, lin, "sparks_linear", norm)
            });
        let lin_view = lin_view.clone();
        encode_sparks_pass(commands, state, &mut encoder, &lin_view, instances, view);
        let (out_tex, out_view) = state
            .outputs
            .acquire(Kind::Output, &(), size, |norm| {
                alloc_target(device, format, "spark_pass_out", norm)
            });
        let out_tex = out_tex.clone();
        let out_view = out_view.clone();
        let clear_src = state.clear_source_view.clone();
        let clear_bolt = state.clear_sparks_view.clone();
        encode_composite_pass(
            device,
            commands.queue(),
            state,
            &mut encoder,
            &clear_src,
            &lin_view,
            &clear_bolt,
            &out_view,
            &composite_uniforms,
        );
        commands.queue().submit([encoder.finish()]);
        out_tex
    });
    Some(commands.shared_layer(output_texture))
}

/// Pane-local fallback (no world projection): the cursor's lightning bolt
/// over `size` device pixels as an sRGB layer; `view` is the origin and scale
/// (device px) of the terminal's pixels and the extent.
pub(super) fn lightning(
    commands: &LayerCommands,
    source: &gpui::LayerTexture,
    bolt: &Lightning,
    view: [f32; 8],
    size: [u32; 2],
) -> Option<gpui::LayerTexture> {
    let size = size.map(|v| v.max(1));
    let format = commands.texture(source)?.format();
    let device = commands.device();
    if size[0].max(size[1]) > device.limits().max_texture_dimension_2d {
        return None;
    }
    let output_texture: Rc<wgpu::Texture> = with_state(commands, format, |state| {
        let (out_tex, out_view) = state
            .outputs
            .acquire(Kind::Output, &(), size, |norm| {
                alloc_target(device, format, "lightning_out", norm)
            });
        let out_tex = out_tex.clone();
        let out_view = out_view.clone();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("lightning"),
        });
        encode_bolt_pass(device, commands.queue(), &state.lightning, &mut encoder, &out_view, bolt, view);
        commands.queue().submit([encoder.finish()]);
        out_tex
    });
    Some(commands.shared_layer(output_texture))
}

#[cfg(test)]
mod tests {
    #[test]
    fn instance_bolt_and_sheet_layouts_match_the_shaders() {
        assert_eq!(std::mem::size_of::<super::sparks::Instance>(), 48);
        assert_eq!(std::mem::size_of::<super::Lightning>(), 96);
        assert_eq!(std::mem::size_of::<super::sheet_warp::Uniforms>(), 192);
        assert_eq!(std::mem::size_of::<super::SheetCompositeUniforms>(), 256);
    }

    #[test]
    fn clear_targets_and_clear_cache_are_safe_when_empty() {
        super::clear_targets();
        super::clear_cache();
        assert!(super::STATE.with_borrow(Option::is_none));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod gpu_tests {
    use super::{Lightning, SheetCompositeUniforms, State, alloc_target, encode_bolt_pass, encode_composite_pass, sheet_warp, wgpu};

    const W: u32 = 64;
    const H: u32 = 32;
    const GREY: u8 = 128;

    fn test_device() -> (wgpu::Device, wgpu::Queue) {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
        gpui::block_on(adapter.request_device(&Default::default())).unwrap()
    }

    fn srgb_to_linear(c: f32) -> f32 {
        if c < 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    fn linear_to_srgb(c: f32) -> f32 {
        let c = c.clamp(0., 1.);
        if c < 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 }
    }

    fn half(bits: u16) -> f32 {
        let sign = if bits >> 15 == 1 { -1. } else { 1. };
        let frac = f32::from(bits & 0x3ff);
        sign * match (bits >> 10) & 0x1f {
            0 => frac * 2f32.powi(-24),
            31 => f32::INFINITY,
            e => (1. + frac / 1024.) * 2f32.powi(i32::from(e) - 15),
        }
    }

    /// Tightly packed rows of `tex` (`bytes_per_pixel` per texel).
    fn read(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture, bytes_per_pixel: u32) -> Vec<u8> {
        let (w, h) = (tex.width(), tex.height());
        let row = (w * bytes_per_pixel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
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
        mapped.chunks(row as usize).flat_map(|r| &r[..(w * bytes_per_pixel) as usize]).copied().collect()
    }

    /// Effects's default bolt across the canvas, ending under a 6x10 cursor.
    fn bolt(live_rect: [f32; 4]) -> Lightning {
        Lightning {
            centers: [8., 16., 56., 16.],
            cursor: [6., 10.],
            seed: 7. * 0.013,
            age: 0.,
            shape: [0.085, 1.15, 5.5, 0.],
            live_rect,
            core: [1., 185. / 255., 41. / 255., 1.],
            glow: [189. / 255., 0., 0., 1.],
        }
    }

    struct Run {
        /// Composite output, RGBA8.
        out: Vec<u8>,
        /// The bolt's linear pass, RGBA f32.
        light: Vec<[f32; 4]>,
    }

    /// The bolt in a linear pass at `rect` (output pixels), composited by
    /// `sheet_warp.wgsl` over an opaque grey canvas with no wave or sparks.
    fn composite(bolt: &Lightning, rect: [u32; 4]) -> Run {
        let (device, queue) = test_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let state = State::new(&device, &queue, format, wgpu::TextureFormat::Rgba16Float);
        let source = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let texels = [GREY, GREY, GREY, 255].repeat((W * H) as usize);
        let layout = wgpu::TexelCopyBufferLayout { bytes_per_row: Some(W * 4), ..Default::default() };
        queue.write_texture(source.as_image_copy(), &texels, layout, source.size());
        let (light_tex, light_view) = alloc_target(&device, state.linear_format, "bolt_linear", [rect[2], rect[3]]);
        let (out_tex, out_view) = alloc_target(&device, format, "sheet_warp_out", [W, H]);
        let uniforms = SheetCompositeUniforms {
            sheet: sheet_warp::Uniforms {
                output: [0., 0., W as f32, H as f32],
                center: [0.; 2],
                cursor: [0.; 2],
                amplitude: 0.,
                phase: 0.,
                wavelength: 1.,
                falloff: 1.,
                rings: [[0.; 4]; 8],
                count: 0,
                has_sparks: 0,
                _padding: [0; 2],
            },
            spark_rect: [0.; 4],
            bolt_rect: rect.map(|v| v as f32),
            shade: [[0.; 4]; 2],
        };
        let view = [-(rect[0] as f32), -(rect[1] as f32), 1., 1., rect[2] as f32, rect[3] as f32, 0., 0.];
        let mut encoder = device.create_command_encoder(&Default::default());
        encode_bolt_pass(&device, &queue, &state.lightning_linear, &mut encoder, &light_view, bolt, view);
        let source_view = source.create_view(&Default::default());
        encode_composite_pass(
            &device,
            &queue,
            &state,
            &mut encoder,
            &source_view,
            &state.clear_sparks_view,
            &light_view,
            &out_view,
            &uniforms,
        );
        queue.submit([encoder.finish()]);
        let light = read(&device, &queue, &light_tex, 8)
            .chunks_exact(8)
            .map(|p| std::array::from_fn(|c| half(u16::from_le_bytes([p[c * 2], p[c * 2 + 1]]))))
            .collect();
        Run { out: read(&device, &queue, &out_tex, 4), light }
    }

    /// `sheet_warp.wgsl` over a canvas whose left half is opaque grey ink and
    /// right half is a transparent gap, with the scenery `shade`. RGBA8 out.
    fn shaded(shade: [[f32; 4]; 2]) -> Vec<u8> {
        shade_fixture(shade, [GREY, GREY, GREY, 255], false)
    }

    fn shade_fixture(shade: [[f32; 4]; 2], pixel: [u8; 4], linear: bool) -> Vec<u8> {
        let (device, queue) = test_device();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let state = State::new(&device, &queue, format, wgpu::TextureFormat::Rgba16Float);
        let source = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let texels: Vec<u8> = (0..W * H)
            .flat_map(|i| if i % W < W / 2 { pixel } else { [0; 4] })
            .collect();
        let layout = wgpu::TexelCopyBufferLayout { bytes_per_row: Some(W * 4), ..Default::default() };
        queue.write_texture(source.as_image_copy(), &texels, layout, source.size());
        let (out_tex, out_view) = alloc_target(&device, format, "sheet_warp_out", [W, H]);
        let uniforms = SheetCompositeUniforms {
            sheet: sheet_warp::Uniforms {
                output: [0., 0., W as f32, H as f32],
                center: [0.; 2],
                cursor: [0.; 2],
                amplitude: 0.,
                phase: 0.,
                wavelength: 1.,
                falloff: 1.,
                rings: [[0.; 4]; 8],
                count: 0,
                has_sparks: 0,
                _padding: [u32::from(linear), 0],
            },
            spark_rect: [0.; 4],
            bolt_rect: [0.; 4],
            shade,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let source_view = source.create_view(&Default::default());
        encode_composite_pass(
            &device,
            &queue,
            &state,
            &mut encoder,
            &source_view,
            &state.clear_sparks_view,
            &state.clear_sparks_view,
            &out_view,
            &uniforms,
        );
        queue.submit([encoder.finish()]);
        read(&device, &queue, &out_tex, 4)
    }

    fn rgba(out: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * W + x) * 4) as usize;
        [out[i], out[i + 1], out[i + 2], out[i + 3]]
    }

    #[test]
    fn typing_composite_preserves_translucent_linear_pane_and_clear_world() {
        let page = [0., 0., W as f32, H as f32];
        let pane = [64, 80, 110, 128];
        let out = shade_fixture([page, [0., 0.8, 4., 0.]], pane, true);
        assert_eq!(rgba(&out, 12, 12), pane);
        assert_eq!(rgba(&out, W - 4, 12), [0; 4]);
        let edge = rgba(&out, 0, 12);
        assert_eq!(edge[3], pane[3]);
        for c in 0..3 {
            let keep = 1. - 0.8 * 0.875 * 0.875;
            let want = linear_to_srgb(srgb_to_linear(f32::from(pane[c]) / 255.) * keep);
            assert!((f32::from(edge[c]) - want * 255.).abs() <= 1.);
        }
    }

    #[test]
    fn scenery_shadow_darkens_ink_at_the_page_edge_and_keeps_gaps_clear() {
        let page = [0., 0., W as f32, H as f32];
        let out = shaded([page, [0., 1., 8., 0.]]);
        let base = srgb_to_linear(f32::from(GREY) / 255.);
        for y in 0..H {
            for x in 0..W {
                let got = rgba(&out, x, y);
                if x >= W / 2 {
                    assert_eq!(got, [0; 4], "({x}, {y}): the gap over the landscape stays transparent");
                    continue;
                }
                assert_eq!(got[3], 255, "({x}, {y}): coverage is preserved");
                // Graffitty: band = clamp(1 + d / width), ink *= 1 - shadow *
                // band².
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = -(px.min(py).min(W as f32 - px).min(H as f32 - py));
                let band = (1. + d / 8.).clamp(0., 1.);
                let want = (linear_to_srgb(base * (1. - band * band)) * 255.).round();
                assert!((f32::from(got[0]) - want).abs() <= 1., "({x}, {y}): got {got:?}, want {want}");
            }
        }
        assert!(rgba(&out, 0, 16)[0] < GREY / 2, "the edge is darkest");
        assert!(rgba(&out, 16, 16)[0].abs_diff(GREY) <= 1, "ink beyond the band is untouched");
    }

    #[test]
    fn scenery_gloss_brightens_only_covered_ink_and_no_shade_is_a_no_op() {
        let page = [0., 0., W as f32, H as f32];
        let out = shaded([page, [0., 0., 1., 0.1]]);
        let base = srgb_to_linear(f32::from(GREY) / 255.);
        let want = (linear_to_srgb(base + 0.1) * 255.).round();
        let lit = rgba(&out, 8, 8);
        assert!((f32::from(lit[0]) - want).abs() <= 1., "got {lit:?}, want {want}");
        assert_eq!(rgba(&out, W - 4, 8), [0; 4], "no gloss over the gap");
        let plain = shaded([[0.; 4]; 2]);
        assert_eq!(rgba(&plain, 0, 0), [GREY, GREY, GREY, 255], "zero page width: no shade");
        assert_eq!(rgba(&plain, W - 1, 0), [0; 4]);
    }

    fn rgb(out: &[u8], x: u32, y: u32) -> [u8; 3] {
        let i = ((y * W + x) * 4) as usize;
        [out[i], out[i + 1], out[i + 2]]
    }

    #[test]
    fn bolt_composites_over_the_canvas_in_linear_light() {
        let run = composite(&bolt([-100., -100., 0., 0.]), [0, 0, W, H]);
        let base = srgb_to_linear(f32::from(GREY) / 255.);
        let (mut lit, mut gamma_gap) = (0, 0);
        for (i, light) in run.light.iter().enumerate() {
            let (x, y) = (i as u32 % W, i as u32 / W);
            let a = light[3];
            if a > 0.05 {
                lit += 1;
            }
            let got = rgb(&run.out, x, y);
            for c in 0..3 {
                // use_hdr_2d blend: premultiplied light over the canvas in linear light.
                let want = (linear_to_srgb(light[c] + base * (1. - a)) * 255.).round();
                assert!((f32::from(got[c]) - want).abs() <= 1., "({x}, {y}) channel {c}: got {got:?}, want {want}, light {light:?}");
                // The old sRGB layer: straight sRGB light over the canvas in sRGB.
                let straight = (light[c] / a.max(1e-5)).min(1.);
                let gamma = f32::from(GREY) * (1. - a) + linear_to_srgb(straight) * a * 255.;
                gamma_gap = gamma_gap.max((f32::from(got[c]) - gamma).abs().round() as i32);
            }
        }
        assert!(lit > 100, "bolt drew only {lit} pixels");
        // The pass holds linear light: #ffb929's core is (1, .485, .022) linear, (1, .725, .161) in sRGB.
        let core = run.light.iter().max_by(|a, b| a[3].total_cmp(&b[3])).unwrap();
        let green = core[1] / core[0];
        assert!((0.40..0.55).contains(&green) && core[2] / core[0] < 0.05, "core {core:?} is not linear light");
        assert!(gamma_gap >= 8, "linear and sRGB blends should differ on the glow, got {gamma_gap}");
    }

    #[test]
    fn bolt_rect_clips_and_caret_masks_keep_the_canvas() {
        let full = composite(&bolt([-100., -100., 0., 0.]), [0, 0, W, H]);
        // A pass covering only the right half places the same bolt there and nothing on the left.
        let right = composite(&bolt([-100., -100., 0., 0.]), [W / 2, 0, W / 2, H]);
        for y in 0..H {
            for x in 0..W {
                let got = rgb(&right.out, x, y);
                if x < W / 2 {
                    assert_eq!(got, [GREY; 3], "({x}, {y}) is outside the bolt rect");
                } else {
                    let want = rgb(&full.out, x, y);
                    assert!(got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 1), "({x}, {y}): {got:?} vs {want:?}");
                }
            }
        }
        assert!((W / 2..W).any(|x| rgb(&full.out, x, H / 2) != [GREY; 3]), "the bolt reaches the right half");
        // The live caret (8x8 at the middle) and the target cursor (6x10 at the end) stay canvas.
        let masked = composite(&bolt([32., 16., 8., 8.]), [0, 0, W, H]);
        assert_ne!(rgb(&full.out, 32, 16), [GREY; 3], "the bolt crosses the caret box");
        for (x, y) in (29..35).flat_map(|x| (13..19).map(move |y| (x, y))) {
            assert_eq!(rgb(&masked.out, x, y), [GREY; 3], "live caret at ({x}, {y})");
        }
        for (x, y) in (54..58).flat_map(|x| (12..20).map(move |y| (x, y))) {
            assert_eq!(rgb(&masked.out, x, y), [GREY; 3], "target cursor at ({x}, {y})");
        }
    }

    #[test]
    fn low_memory_clears_pooled_targets_and_surface_release_clears_state() {
        let (device, queue) = test_device();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let lin = super::linear_format(true);
        let mut state = State::new(&device, &queue, format, lin);
        let held_out = {
            let (tex, _) = state
                .outputs
                .acquire(super::Kind::Output, &(), [W, H], |norm| alloc_target(&device, format, "out", norm));
            std::rc::Rc::clone(tex)
        };
        let _ = state
            .linear_targets
            .acquire(super::Kind::Temp, &(), [W, H], |norm| alloc_target(&device, lin, "lin", norm));
        assert_eq!((state.outputs.output_len(), state.linear_targets.temp_len()), (1, 1));
        assert_eq!(std::rc::Rc::strong_count(&held_out), 2);

        super::STATE.with_borrow_mut(|slot| *slot = Some(state));
        super::clear_targets();
        super::STATE.with_borrow(|slot| {
            let state = slot.as_ref().expect("low-memory trim keeps compiled pipelines");
            assert_eq!((state.outputs.output_len(), state.linear_targets.temp_len()), (0, 0));
        });
        assert_eq!(std::rc::Rc::strong_count(&held_out), 1, "in-flight output stays alive");

        super::clear_cache();
        assert!(super::STATE.with_borrow(Option::is_none), "surface release drops cached state");
    }
}
