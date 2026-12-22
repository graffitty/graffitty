//! The GPU wire pass for compact bundle ribbons (wgpu).
//!
//! Draws retained [`RibbonMesh`] triangles as GPUI draws the CPU ribbon's
//! LinearLight paths: the same triangles, at GPUI's path sample count,
//! through an sRGB view so they blend and resolve in linear light, then
//! composited as a linear-light layer. Per frame only the camera, each
//! wire's opacity and the dashes cut at the drawn length change; a mesh
//! list's buffer is uploaded again only when its ribbons change.
//!
//! Declines (`None`) where GPUI has no such target or the canvas or data
//! pass the device limits, so the caller paints the CPU ribbon.
//!
//! Retained: the last [`RETAINED_SETS`] mesh lists' buffers (one per layer
//! and canvas), the layer textures and the multisample target. All of it is
//! released after [`IDLE`] without use ([`release_idle`]).

use super::ribbon_mesh::{Piece, RibbonMesh, RibbonVertex};
use super::stroke::{Cover, CoverUniform, layer_camera, uniform};
use gpui::{Bounds, Pixels, Window};
use gpui_wgpu::{LayerCommands, wgpu};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};
use wgpu::util::DeviceExt;

/// `[origin.x, origin.y, width, height]` (sheet origin, logical canvas) and
/// `[zoom, backing scale, canvas x, canvas y]`: as `stroke.rs`, plus the
/// canvas origin in the window, where GPUI snaps round dots' quads.
pub(super) type Camera = super::stroke::Camera;

/// A ribbon to draw this frame, in painter order.
pub(super) struct RibbonDraw {
    pub mesh: Rc<RibbonMesh>,
    /// Straight alpha factor: offscreen dimming times the graph's opacity.
    pub opacity: f32,
    /// The drawn share from the output (`connected`).
    pub connected: f32,
}

/// Paints `ribbons` as one linear-light layer over `bounds`. False when the
/// pass declined and nothing was painted.
pub(super) fn paint(window: &mut Window, bounds: Bounds<Pixels>, ribbons: &[RibbonDraw], origin: [f32; 2], zoom: f32, cover: &Cover) -> bool {
    if ribbons.is_empty() {
        return false;
    }
    let Some((layer, camera)) = layer_camera(bounds, window.scale_factor(), origin, zoom) else { return false };
    let corner = |p: gpui::Point<Pixels>| [f32::from(p.x), f32::from(p.y)];
    let cover = cover.uniform(corner(bounds.origin), corner(layer.origin), window.scale_factor());
    crate::gpu_canvas::generate(window, layer, |commands| draw(commands, ribbons, &camera, &cover))
}

/// GPUI's LinearLight path target: the layer's format, the sRGB format it is
/// rendered through, and the path sample count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    format: wgpu::TextureFormat,
    view: wgpu::TextureFormat,
    samples: u32,
}

impl Target {
    fn of(cmd: &LayerCommands) -> Option<Self> {
        let (view, samples) = cmd.linear_path?;
        Some(Self { format: cmd.target_format, view, samples })
    }
}

/// One uploaded mesh list: its meshes, where each one's vertices start in
/// `buffer`, and when a frame last drew it.
struct Retained {
    meshes: Vec<Rc<RibbonMesh>>,
    starts: Vec<u32>,
    buffer: wgpu::Buffer,
    used: Instant,
}

struct State {
    device: wgpu::Device,
    target: Target,
    pipeline: wgpu::RenderPipeline,
    sets: Vec<Retained>,
    /// Mesh uploads, for tests.
    #[cfg_attr(not(test), allow(dead_code))]
    uploads: usize,
    msaa: Option<(wgpu::TextureView, [u32; 2])>,
    outputs: Vec<(Rc<wgpu::Texture>, wgpu::TextureView)>,
    used: Instant,
}

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

/// Layers a frame may hold at once (`diagram` paints at most 4 per canvas,
/// and a transition shows two canvases), plus one frame in flight.
const RETAINED_OUTPUTS: usize = 4;
/// Mesh lists kept uploaded: up to 4 layers on each of two canvases.
const RETAINED_SETS: usize = 8;
/// Buffers and textures unused this long are released.
pub(super) const IDLE: Duration = Duration::from_secs(2);

/// Releases mesh buffers unused for [`IDLE`], and the textures too when no
/// layer was drawn for that long. The pipeline stays.
pub(super) fn release_idle(now: Instant) {
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot {
            state.release_idle(now);
        }
    });
}

/// Drops retained mesh buffers, the MSAA target and pooled output layers
/// while keeping the compiled pipeline ready (low-memory trim).
#[allow(dead_code)]
pub(super) fn clear_targets() {
    STATE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut()
            && let Some(state) = slot.as_mut()
        {
            state.clear_targets();
        }
    });
}

/// Drops the compiled pipeline, cached device handle and all retained buffers
/// and targets (Android surface release / GPU recovery).
#[allow(dead_code)]
pub(super) fn clear_cache() {
    STATE.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = None;
        }
    });
}

impl State {
    fn clear_targets(&mut self) {
        self.sets.clear();
        self.msaa = None;
        self.outputs.clear();
    }

    fn release_idle(&mut self, now: Instant) {
        self.sets.retain(|set| now.saturating_duration_since(set.used) < IDLE);
        if now.saturating_duration_since(self.used) >= IDLE {
            self.msaa = None;
            self.outputs.clear();
        }
    }
}

/// The layer is rendered and then sampled by GPUI's compositor. Tests also
/// read the very texture a frame returns back, which needs a copy source.
const OUTPUT_USAGE: wgpu::TextureUsages = if cfg!(test) {
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING).union(wgpu::TextureUsages::COPY_SRC)
} else {
    wgpu::TextureUsages::RENDER_ATTACHMENT.union(wgpu::TextureUsages::TEXTURE_BINDING)
};

fn build(device: &wgpu::Device, target: Target) -> State {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("graph ribbons"),
        source: wgpu::ShaderSource::Wgsl(concat!(include_str!("cover.wgsl"), include_str!("ribbon.wgsl")).into()),
    });
    let vertex = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 3 => Float32x4];
    let wire = wgpu::vertex_attr_array![2 => Float32x4];
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("graph ribbons"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("ribbon"),
            compilation_options: Default::default(),
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<RibbonVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &vertex,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<[f32; 4]>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wire,
                }),
            ],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("ink"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: target.view,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState { count: target.samples, ..Default::default() },
        multiview_mask: None,
        cache: None,
    });
    State {
        device: device.clone(),
        target,
        pipeline,
        sets: Vec::new(),
        uploads: 0,
        msaa: None,
        outputs: Vec::new(),
        used: Instant::now(),
    }
}

fn bytes<T: Copy>(values: &[T]) -> &[u8] {
    // SAFETY: only called with `RibbonVertex` (repr(C), four-byte fields) and
    // f32 arrays, which are contiguous and have no padding.
    unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
}

fn draw(cmd: &LayerCommands, ribbons: &[RibbonDraw], camera: &Camera, cover: &CoverUniform) -> Option<gpui::LayerTexture> {
    let target = Target::of(cmd)?;
    STATE.with_borrow_mut(|slot| {
        let out = encode(slot, cmd.device(), target, ribbons, camera, cover, |work| {
            cmd.queue().submit([work]);
        })?;
        Some(cmd.shared_layer(out).with_linear_light(true).with_snapshot_group(super::STROKE_GROUP))
    })
}

/// Where each ribbon's pieces come from this frame.
enum Source {
    Mesh(u32),
    Cut,
}

/// The ribbon pass. Declines before any GPU work past the device limits.
fn encode(
    slot: &mut Option<State>,
    device: &wgpu::Device,
    target: Target,
    ribbons: &[RibbonDraw],
    camera: &Camera,
    cover: &CoverUniform,
    submit: impl FnOnce(wgpu::CommandBuffer),
) -> Option<Rc<wgpu::Texture>> {
    let limits = device.limits();
    let extent = crate::layer_pass_wgpu::bounded_extent(
        [camera[0][2], camera[0][3]],
        camera[1][1],
        limits.max_texture_dimension_2d,
    )?;
    let mesh_bytes: u64 = ribbons.iter().map(|r| std::mem::size_of_val(r.mesh.vertices()) as u64).sum();
    let vertex = std::mem::size_of::<RibbonVertex>() as u64;
    if mesh_bytes == 0 || mesh_bytes > limits.max_buffer_size || mesh_bytes / vertex > u64::from(u32::MAX) {
        return None;
    }
    let state = match slot {
        Some(s) if s.device == *device && s.target == target => s,
        other => other.insert(build(device, target)),
    };

    let now = Instant::now();
    state.used = now;
    state.release_idle(now);

    // The retained mesh buffer for this list: uploaded again only when its
    // ribbons change. A new list replaces the least recently drawn one.
    let same = |set: &Retained| {
        set.meshes.len() == ribbons.len() && set.meshes.iter().zip(ribbons).all(|(a, b)| Rc::ptr_eq(a, &b.mesh))
    };
    let index = match state.sets.iter().position(same) {
        Some(index) => index,
        None => {
            // Fits u32: the vertex count was bounded above.
            let mut all = Vec::with_capacity((mesh_bytes / vertex) as usize);
            let mut starts = Vec::with_capacity(ribbons.len());
            for ribbon in ribbons {
                starts.push(all.len() as u32);
                all.extend_from_slice(ribbon.mesh.vertices());
            }
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("graph ribbons"),
                contents: bytes(&all),
                usage: wgpu::BufferUsages::VERTEX,
            });
            if state.sets.len() >= RETAINED_SETS
                && let Some(oldest) = state.sets.iter().enumerate().min_by_key(|(_, set)| set.used).map(|(i, _)| i)
            {
                state.sets.swap_remove(oldest);
            }
            state.uploads += 1;
            state.sets.push(Retained { meshes: ribbons.iter().map(|r| r.mesh.clone()).collect(), starts, buffer, used: now });
            state.sets.len() - 1
        }
    };
    state.sets[index].used = now;
    let set = &state.sets[index];

    // This frame's pieces, cut dashes and opacities.
    let mut cut = Vec::new();
    let mut scratch = Vec::new();
    let mut draws: Vec<(usize, Source, std::ops::Range<u32>)> = Vec::new();
    for (i, ribbon) in ribbons.iter().enumerate() {
        if !(ribbon.opacity > 0.) {
            continue;
        }
        let at = u32::try_from(cut.len()).ok()?;
        for piece in ribbon.mesh.revealed(ribbon.connected, &mut scratch) {
            match piece {
                Piece::Whole(range) => {
                    draws.push((i, Source::Mesh(set.starts[i]), range.start as u32..range.end as u32));
                }
                Piece::Cut(range) => {
                    draws.push((i, Source::Cut, at + range.start as u32..at + range.end as u32));
                }
            }
        }
        cut.extend_from_slice(&scratch);
    }
    let opacities: Vec<[f32; 4]> = ribbons.iter().map(|r| [r.opacity.clamp(0., 1.), 0., 0., 0.]).collect();
    let wires = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("graph ribbon opacity"),
        contents: bytes(&opacities),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let cut_buffer = (!cut.is_empty()).then(|| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("graph ribbon cuts"),
            contents: bytes(&cut),
            usage: wgpu::BufferUsages::VERTEX,
        })
    });
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("graph ribbon camera"),
        contents: bytes(&uniform(camera, cover)),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &state.pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
    });

    // Targets: a free retained output (no scene still holds it) and, when
    // GPUI multisamples paths, a multisampled texture resolved into it.
    state.outputs.retain(|(t, _)| [t.width(), t.height()] == extent);
    let (out, resolve) = match state.outputs.iter().find(|(t, _)| Rc::strong_count(t) == 1) {
        Some(pair) => pair.clone(),
        None => {
            let texture = Rc::new(device.create_texture(&wgpu::TextureDescriptor {
                label: Some("graph ribbons"),
                size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: target.format,
                usage: OUTPUT_USAGE,
                view_formats: &[target.view],
            }));
            let view = texture.create_view(&wgpu::TextureViewDescriptor { format: Some(target.view), ..Default::default() });
            if state.outputs.len() < RETAINED_OUTPUTS {
                state.outputs.push((texture.clone(), view.clone()));
            }
            (texture, view)
        }
    };
    if target.samples > 1 && state.msaa.as_ref().is_none_or(|(_, size)| *size != extent) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("graph ribbons msaa"),
            size: wgpu::Extent3d { width: extent[0], height: extent[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: target.samples,
            dimension: wgpu::TextureDimension::D2,
            format: target.view,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        state.msaa = Some((texture.create_view(&Default::default()), extent));
    }
    let attachment = match (target.samples > 1, state.msaa.as_ref()) {
        (true, Some((msaa, _))) => wgpu::RenderPassColorAttachment {
            view: msaa,
            depth_slice: None,
            resolve_target: Some(&resolve),
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Discard },
        },
        _ => wgpu::RenderPassColorAttachment {
            view: &resolve,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        },
    };

    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("graph ribbons"),
            color_attachments: &[Some(attachment)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&state.pipeline);
        pass.set_bind_group(0, &group, &[]);
        let mesh = &set.buffer;
        let stride = std::mem::size_of::<[f32; 4]>() as u64;
        let (mut wire_bound, mut mesh_bound) = (None, None);
        for (wire, source, range) in draws {
            if wire_bound != Some(wire) {
                // A slice per wire keeps first_instance at 0 (GLES / mobile).
                let at = wire as u64 * stride;
                pass.set_vertex_buffer(1, wires.slice(at..at + stride));
                wire_bound = Some(wire);
            }
            match source {
                Source::Mesh(start) => {
                    if mesh_bound != Some(true) {
                        pass.set_vertex_buffer(0, mesh.slice(..));
                        mesh_bound = Some(true);
                    }
                    pass.draw(start + range.start..start + range.end, 0..1);
                }
                Source::Cut => {
                    let Some(cut_buffer) = cut_buffer.as_ref() else { continue };
                    if mesh_bound != Some(false) {
                        pass.set_vertex_buffer(0, cut_buffer.slice(..));
                        mesh_bound = Some(false);
                    }
                    pass.draw(range, 0..1);
                }
            }
        }
    }
    submit(encoder.finish());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::ribbon_mesh::RibbonShape;
    use graffitty_scene_core::{glam::Vec2, graph_geometry::WirePattern as Pattern};
    use gpui::{point, px, size as sized};

    const W: u32 = 64;
    const H: u32 = 64;

    fn device() -> (wgpu::Device, wgpu::Queue, Target) {
        let instance = gpui_wgpu::WgpuContext::instance(None);
        let adapter = gpui::block_on(instance.request_adapter(&Default::default())).expect("a wgpu adapter");
        let (format, view) = (wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb);
        let flags = adapter.get_texture_format_features(view).flags;
        let samples = if flags.sample_count_supported(4) && flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE) { 4 } else { 1 };
        let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).expect("a wgpu device");
        (device, queue, Target { format, view, samples })
    }

    /// The layer's stored bytes: sRGB-encoded premultiplied linear RGBA.
    fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(W * H * 4),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { bytes_per_row: Some(W * 4), rows_per_image: Some(H), ..Default::default() },
            },
            texture.size(),
        );
        queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        let timeout = std::time::Duration::from_secs(10);
        device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(timeout) }).unwrap();
        rx.recv_timeout(timeout).unwrap().unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap().to_vec();
        readback.unmap();
        data
    }

    fn render(device: &wgpu::Device, queue: &wgpu::Queue, slot: &mut Option<State>, target: Target, ribbons: &[RibbonDraw]) -> Vec<u8> {
        render_at(device, queue, slot, target, ribbons, [[0., 0., W as f32, H as f32], [1., 1., 0., 0.]])
    }

    fn render_at(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: &mut Option<State>,
        target: Target,
        ribbons: &[RibbonDraw],
        camera: Camera,
    ) -> Vec<u8> {
        let out = encode(slot, device, target, ribbons, &camera, &Cover::default().uniform([0.; 2], [0.; 2], 1.), |work| {
            queue.submit([work]);
        })
        .expect("a ribbon pass within the limits draws");
        read(device, queue, &out)
    }

    fn at(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * W + x) * 4) as usize;
        [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
    }

    fn mesh(points: &[Vec2], color: [f32; 4], pattern: Pattern, width: f32) -> Rc<RibbonMesh> {
        Rc::new(RibbonMesh::new(points, &[(color, pattern)], RibbonShape { unit: 1., width, tolerance: 0.1, discs: false }))
    }

    fn linear_to_srgb(l: f32) -> f32 {
        if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
    }

    fn srgb_to_linear(s: f32) -> f32 {
        if s < 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    }

    #[test]
    fn ribbon_fade_covers_only_the_pixels_inside_a_pane() {
        let (device, queue, target) = device();
        let mesh = mesh(&[Vec2::new(0., 16.), Vec2::new(64., 16.)], [1.; 4], Pattern::Solid, 6.);
        let draws = [RibbonDraw { mesh, opacity: 0.5, connected: 1. }];
        let camera = [[0., 0., W as f32, H as f32], [1., 1., 0., 0.]];
        let cover = Cover::under_panes(0.5, 0.85, [[0., 0., 32., 32.]]);
        let uniform = cover.uniform([0.; 2], [0.; 2], 1.);
        let mut slot = None;
        let out = encode(&mut slot, &device, target, &draws, &camera, &uniform, |work| {
            queue.submit([work]);
        }).unwrap();
        let pixels = read(&device, &queue, &out);
        // Alpha 0.5 * (1 - 0.85) / (1 - 0.5 * 0.85) under the pane.
        assert!(at(&pixels, 30, 16)[3].abs_diff(33) <= 1);
        assert!(at(&pixels, 34, 16)[3].abs_diff(128) <= 1);
    }

    #[test]
    fn ribbons_draw_dashes_gaps_opacity_and_the_drawn_share() {
        let (device, queue, target) = device();
        let dashed = mesh(&[Vec2::new(0., 16.), Vec2::new(64., 16.)], [1., 0., 0., 1.], Pattern::Dashed, 6.);
        let solid = mesh(&[Vec2::new(0., 48.), Vec2::new(64., 48.)], [0., 0., 1., 1.], Pattern::Solid, 6.);
        let mut slot = None;
        let full = render(&device, &queue, &mut slot, target, &[
            RibbonDraw { mesh: dashed.clone(), opacity: 1., connected: 1. },
            RibbonDraw { mesh: solid.clone(), opacity: 0.5, connected: 1. },
        ]);
        // Dashes [0, 10) and [16, 26) per 32: lit at 5, empty at 13.
        assert_eq!(at(&full, 5, 16), [255, 0, 0, 255]);
        assert_eq!(at(&full, 13, 16)[3], 0);
        // Half opacity: premultiplied linear blue 0.5, sRGB-encoded.
        let half = (linear_to_srgb(0.5) * 255.).round() as i32;
        let blue = at(&full, 30, 48);
        assert!((i32::from(blue[2]) - half).abs() <= 1 && (i32::from(blue[3]) - 128).abs() <= 1, "{blue:?}");
        // The 6-wide stroke covers y 13..19 exactly: the row above is empty.
        assert_eq!(at(&full, 5, 12)[3], 0);
        assert_eq!(at(&full, 5, 13), [255, 0, 0, 255]);

        // The same meshes again: no new upload. Half drawn: the solid ribbon ends at 32.
        let uploads = slot.as_ref().unwrap().uploads;
        let half_drawn = render(&device, &queue, &mut slot, target, &[
            RibbonDraw { mesh: dashed.clone(), opacity: 1., connected: 1. },
            RibbonDraw { mesh: solid.clone(), opacity: 1., connected: 0.5 },
        ]);
        assert_eq!(slot.as_ref().unwrap().uploads, uploads);
        assert_eq!(at(&half_drawn, 30, 48)[3], 255);
        assert_eq!(at(&half_drawn, 34, 48)[3], 0);
    }

    /// Each layer's mesh list keeps its own buffer, so two canvases or
    /// layers drawn alternately upload once each; idle ones are released.
    #[test]
    fn mesh_lists_stay_uploaded_until_idle() {
        let (device, queue, target) = device();
        let a = mesh(&[Vec2::new(0., 16.), Vec2::new(64., 16.)], [1., 0., 0., 1.], Pattern::Solid, 6.);
        let b = mesh(&[Vec2::new(0., 48.), Vec2::new(64., 48.)], [0., 0., 1., 1.], Pattern::Dashed, 6.);
        let list = |m: &Rc<RibbonMesh>| [RibbonDraw { mesh: m.clone(), opacity: 1., connected: 1. }];
        let mut slot = None;
        for m in [&a, &b, &a, &b] {
            render(&device, &queue, &mut slot, target, &list(m));
        }
        let state = slot.as_mut().unwrap();
        assert_eq!((state.uploads, state.sets.len()), (2, 2));
        assert!(state.msaa.is_some() == (target.samples > 1) && !state.outputs.is_empty());
        let used = state.used;
        state.release_idle(used + IDLE / 2);
        assert_eq!(state.sets.len(), 2);
        state.release_idle(used + IDLE);
        assert!(state.sets.is_empty() && state.outputs.is_empty() && state.msaa.is_none());
        // A released list uploads again.
        render(&device, &queue, &mut slot, target, &list(&a));
        assert_eq!(slot.as_ref().unwrap().uploads, 3);
    }

    /// Overlapping marks (a U-turn whose legs meet) blend in linear light,
    /// as GPUI's LinearLight paths do, in painter order.
    #[test]
    fn overlapping_marks_blend_in_linear_light() {
        let (device, queue, target) = device();
        let turn = [Vec2::new(4., 30.), Vec2::new(40., 30.), Vec2::new(40., 34.), Vec2::new(4., 34.)];
        let ribbon = mesh(&turn, [1., 1., 1., 0.5], Pattern::Solid, 8.);
        let mut slot = None;
        let bytes = render(&device, &queue, &mut slot, target, &[RibbonDraw { mesh: ribbon, opacity: 1., connected: 1. }]);
        // One layer of white at 0.5; two where the legs overlap (y 30..34).
        let (one, two) = (at(&bytes, 20, 27), at(&bytes, 20, 32));
        assert!((i32::from(one[3]) - 128).abs() <= 1, "{one:?}");
        assert!((i32::from(two[3]) - 191).abs() <= 1, "{two:?}");
        // Premultiplied linear 0.75 white, sRGB-encoded; an sRGB-space blend would store 191.
        let expected = (linear_to_srgb(0.75) * 255.).round() as i32;
        assert!((i32::from(two[0]) - expected).abs() <= 1, "{two:?} vs {expected}");
        assert!(srgb_to_linear(f32::from(two[0]) / 255.) > 0.7);
    }

    /// A canvas a quarter pixel off the grid: the ribbon's edges are where
    /// they are in the window, as GPUI's paths rasterize them, not on the
    /// canvas's own grid.
    #[test]
    fn a_canvas_off_the_pixel_grid_draws_on_the_window_s_pixels() {
        let (device, queue, target) = device();
        let ribbon = mesh(&[Vec2::new(0., 16.), Vec2::new(64., 16.)], [1., 1., 1., 1.], Pattern::Solid, 8.);
        let canvas = Bounds::new(point(px(0.), px(0.25)), sized(px(W as f32), px(H as f32 - 0.25)));
        let (layer, camera) = layer_camera(canvas, 1., [0., 0.], 1.).unwrap();
        assert_eq!(layer, Bounds::new(point(px(0.), px(0.)), sized(px(W as f32), px(H as f32))));
        let mut slot = None;
        let bytes = render_at(&device, &queue, &mut slot, target, &[RibbonDraw { mesh: ribbon, opacity: 1., connected: 1. }], camera);
        // In the window the ribbon spans 12.25..20.25.
        let (top, bottom) = if target.samples == 4 { (191, 64) } else { (255, 0) };
        for x in [5, 30, 60] {
            assert!((i32::from(at(&bytes, x, 12)[3]) - top).abs() <= 1, "{:?}", at(&bytes, x, 12));
            assert_eq!(at(&bytes, x, 16)[3], 255);
            assert!((i32::from(at(&bytes, x, 20)[3]) - bottom).abs() <= 1, "{:?}", at(&bytes, x, 20));
            assert_eq!((at(&bytes, x, 11)[3], at(&bytes, x, 21)[3]), (0, 0));
        }
    }

    /// Round dots are GPUI's LinearLight quads (`diagram::disc`): the box
    /// snapped to device pixels in the window, then the rounded box's
    /// coverage at each pixel center (gpui-wgpu `linear_quad_color`).
    #[test]
    fn round_dots_shade_as_gpui_s_snapped_quads() {
        let (device, queue, target) = device();
        let points = [Vec2::new(0., 10.), Vec2::new(64., 10.)];
        let shape = RibbonShape { unit: 1., width: 8., tolerance: 0.1, discs: true };
        let ribbon = Rc::new(RibbonMesh::new(&points, &[([1., 1., 1., 1.], Pattern::Dotted)], shape));
        // The canvas sits at 1 in the window and the sheet is shifted -0.2:
        // the first dot's center is (4.2, 10.2) in the layer, (5.2, 11.2) in
        // the window, so its box snaps to window x 3..8 and y 9..14, which
        // is layer 2..7 and 8..13 (not the unsnapped 1.7..6.7, 7.7..12.7).
        let camera = [[-0.2, -0.2, W as f32, H as f32], [1., 1., 1., 1.]];
        let mut slot = None;
        let bytes = render_at(&device, &queue, &mut slot, target, &[RibbonDraw { mesh: ribbon, opacity: 1., connected: 1. }], camera);
        let (lo, hi) = ([2f32, 8.], [7f32, 13.]);
        let coverage = |x: u32, y: u32| {
            let half = [(hi[0] - lo[0]) / 2., (hi[1] - lo[1]) / 2.];
            let p = [x as f32 + 0.5 - lo[0] - half[0], y as f32 + 0.5 - lo[1] - half[1]];
            let radius = 2.5f32.min(half[0]).min(half[1]);
            let q = [p[0].abs() - half[0] + radius, p[1].abs() - half[1] + radius];
            let sdf = q[0].max(0.).hypot(q[1].max(0.)) + q[0].max(q[1]).min(0.) - radius;
            (0.5 - sdf).clamp(0., 1.)
        };
        let mut lit = 0;
        for y in 4..17 {
            for x in 0..9 {
                let inside = (x as f32 + 0.5) > lo[0] && (x as f32 + 0.5) < hi[0] && (y as f32 + 0.5) > lo[1] && (y as f32 + 0.5) < hi[1];
                let expected = if inside { coverage(x, y) } else { 0. };
                let got = at(&bytes, x, y)[3];
                assert!((i32::from(got) - (expected * 255.).round() as i32).abs() <= 1, "({x}, {y}): {got} vs {expected}");
                lit += usize::from(got > 0);
            }
        }
        assert!(lit >= 20, "{lit}");
    }

    /// Dots that overlap where a wire loops back blend twice, as each dot
    /// painted as its own path before ribbons were batched (not a union).
    #[test]
    fn overlapping_dots_blend_twice() {
        let (device, queue, target) = device();
        // 80 long: dots every 8 from 4, so both legs have a dot at x 36
        // (distances 28 and 52); 20 wide: 6.25 across, 2.5 along.
        let turn = [Vec2::new(8., 30.), Vec2::new(44., 30.), Vec2::new(44., 38.), Vec2::new(8., 38.)];
        let ribbon = mesh(&turn, [1., 1., 1., 0.5], Pattern::Dotted, 20.);
        let mut slot = None;
        let bytes = render(&device, &queue, &mut slot, target, &[RibbonDraw { mesh: ribbon, opacity: 1., connected: 1. }]);
        let (one, two) = (at(&bytes, 36, 28), at(&bytes, 36, 34));
        assert!((i32::from(one[3]) - 128).abs() <= 1, "{one:?}");
        assert!((i32::from(two[3]) - 191).abs() <= 1, "a union would keep 128: {two:?}");
    }

    #[test]
    fn low_memory_and_surface_release_drop_gpu_scratch_and_rebuild_identically() {
        let (device, queue, target) = device();
        let ribbon = mesh(&[Vec2::new(0., 16.), Vec2::new(64., 16.)], [1., 0., 0., 1.], Pattern::Solid, 6.);
        let draws = [RibbonDraw { mesh: ribbon, opacity: 1., connected: 1. }];
        let camera = [[0., 0., W as f32, H as f32], [1., 1., 0., 0.]];
        let cover = Cover::default().uniform([0.; 2], [0.; 2], 1.);

        clear_cache();
        let held = STATE
            .with_borrow_mut(|slot| encode(slot, &device, target, &draws, &camera, &cover, |work| { queue.submit([work]); }))
            .expect("initial ribbon pass");
        let expected = read(&device, &queue, &held);
        assert_eq!(Rc::strong_count(&held), 2);
        STATE.with_borrow(|slot| {
            let state = slot.as_ref().unwrap();
            assert_eq!(state.sets.len(), 1);
            assert_eq!(state.outputs.len(), 1);
            assert_eq!(state.msaa.is_some(), target.samples > 1);
        });

        clear_targets();
        STATE.with_borrow(|slot| {
            let state = slot.as_ref().expect("low-memory trim keeps compiled pipeline");
            assert!(state.sets.is_empty() && state.outputs.is_empty() && state.msaa.is_none());
            assert_eq!(state.uploads, 1);
        });
        assert_eq!(Rc::strong_count(&held), 1, "in-flight output stays alive");
        assert_eq!(read(&device, &queue, &held), expected);

        let rebuilt = STATE
            .with_borrow_mut(|slot| encode(slot, &device, target, &draws, &camera, &cover, |work| { queue.submit([work]); }))
            .expect("ribbon pass after low-memory trim");
        assert_eq!(read(&device, &queue, &rebuilt), expected);
        assert_eq!(STATE.with_borrow(|slot| slot.as_ref().unwrap().uploads), 2);

        clear_cache();
        assert!(STATE.with_borrow(Option::is_none), "surface release drops cached pipeline and device");
        let after_surface = STATE
            .with_borrow_mut(|slot| encode(slot, &device, target, &draws, &camera, &cover, |work| { queue.submit([work]); }))
            .expect("ribbon pass after surface release");
        assert_eq!(read(&device, &queue, &after_surface), expected);
        clear_cache();
    }
}
