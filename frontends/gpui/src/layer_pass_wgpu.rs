//! Full-target fragment passes over filtered layers on wgpu (Android,
//! Linux, Windows). The WGSL module draws a 4-vertex strip from
//! `layer_vertex` and shades it in `layer_ink`, reading `@binding(0)`
//! uniforms, `@binding(1)` the layer texture and `@binding(2)` a linear
//! clamp-to-edge sampler.
//!
//! Output textures and uniform buffers are pooled per pass in a small bounded
//! multi-size LRU cache so 120 Hz transitions and alternating target sizes
//! allocate zero GPU textures or buffers per frame while keeping multiple
//! in-flight layers distinct until composited.
pub(crate) mod pool;

use gpui_wgpu::{LayerCommands, wgpu};
use pool::{Kind, Policy, TargetPool};
use std::{cell::RefCell, rc::Rc, thread::LocalKey};

/// Whether a 2D texture extent is non-zero and fits `max_dim`
/// (`device.limits().max_texture_dimension_2d`).
pub(crate) fn fits_texture_limit(size: [u32; 2], max_dim: u32) -> bool {
    size[0] >= 1 && size[1] >= 1 && size[0].max(size[1]) <= max_dim
}

/// Convert logical `[width, height]` and `backing` scale into a device-pixel
/// extent, returning `None` if either side is non-finite, non-positive, or
/// rounds above `max_dim`.
pub(crate) fn bounded_extent(logical: [f32; 2], backing: f32, max_dim: u32) -> Option<[u32; 2]> {
    if !backing.is_finite() || backing <= 0. {
        return None;
    }
    let mut out = [0u32; 2];
    for (dst, dim) in out.iter_mut().zip(logical) {
        if !dim.is_finite() || dim <= 0. {
            return None;
        }
        let pixels = (dim * backing).round().max(1.);
        if !pixels.is_finite() || f64::from(pixels) > f64::from(max_dim) {
            return None;
        }
        *dst = pixels as u32;
    }
    fits_texture_limit(out, max_dim).then_some(out)
}

pub(crate) struct Pool {
    targets: TargetPool<(wgpu::Device, wgpu::TextureFormat), wgpu::Texture, wgpu::TextureView>,
    uniform_device: Option<wgpu::Device>,
    uniforms: Vec<wgpu::Buffer>,
    uniform_bytes: u64,
    uniform_next: usize,
}

impl Pool {
    pub(crate) fn output(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat, size: [u32; 2]) -> (Rc<wgpu::Texture>, wgpu::TextureView) {
        let (texture, view) = self.target(Kind::Output, device, format, "graph links", size);
        (texture.clone(), view.clone())
    }

    pub(crate) fn new() -> Self {
        Self {
            targets: TargetPool::new(Policy::CURRENT),
            uniform_device: None,
            uniforms: Vec::new(),
            uniform_bytes: 0,
            uniform_next: 0,
        }
    }

    pub(crate) fn clear_targets(&mut self) {
        self.targets.clear();
    }

    #[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn sweep(&mut self, now: std::time::Instant) -> bool {
        self.targets.sweep(now)
    }

    fn alloc_target(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        label: &'static str,
        size: [u32; 2],
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let [width, height] = size;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        (texture, view)
    }

    fn target(
        &mut self,
        kind: Kind,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        label: &'static str,
        size: [u32; 2],
    ) -> (&Rc<wgpu::Texture>, &wgpu::TextureView) {
        let key = (device.clone(), format);
        self.targets.acquire(kind, &key, size, |norm| Self::alloc_target(device, format, label, norm))
    }

    fn next_uniform(
        &mut self,
        device: &wgpu::Device,
        label: &'static str,
        bytes_len: u64,
    ) -> &wgpu::Buffer {
        let aligned = bytes_len.next_multiple_of(16);
        if self.uniform_device.as_ref() != Some(device) || self.uniform_bytes != aligned {
            self.uniform_device = Some(device.clone());
            self.uniform_bytes = aligned;
            self.uniforms.clear();
            self.uniform_next = 0;
        }
        const UNIFORM_RING: usize = Policy::CURRENT.max_outputs * 2;
        if self.uniforms.len() < UNIFORM_RING {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: aligned,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.uniforms.push(buffer);
            let idx = self.uniforms.len() - 1;
            self.uniform_next = (idx + 1) % UNIFORM_RING;
            &self.uniforms[idx]
        } else {
            let idx = self.uniform_next % self.uniforms.len();
            self.uniform_next = (idx + 1) % self.uniforms.len();
            &self.uniforms[idx]
        }
    }
}

pub struct Pass {
    device: wgpu::Device,
    format: wgpu::TextureFormat,
    state: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pool: Pool,
}

pub type Cache = RefCell<Option<Pass>>;

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn sweep_state<S: 'static>(
    cache: &'static LocalKey<RefCell<Option<S>>>,
    sweep: impl FnOnce(&mut S) -> bool,
) -> bool {
    cache.with(|slot| {
        // A nested render can reach the timer while this pass is encoding.
        // Leave its targets alone and retry on the next sweep.
        let Ok(mut state) = slot.try_borrow_mut() else { return true };
        state.as_mut().is_some_and(sweep)
    })
}

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn sweep_cache(cache: &'static LocalKey<Cache>, now: std::time::Instant) -> bool {
    sweep_state(cache, |pass| pass.pool.sweep(now))
}

/// Check every pass even if another pass still has recent targets.
#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
fn sweep_targets() -> bool {
    let now = std::time::Instant::now();
    crate::effects::sweep_targets(now)
        | crate::graph::sweep_targets(now)
        | crate::flat_world::sweep_targets(now)
        | crate::session_transition::sweep_targets(now)
        | crate::dock_slide::sweep_targets(now)
        | sweep_cache(&crate::graphics::PLANE_PASS, now)
}

/// One foreground task covers every window on this thread. Its first
/// check includes targets acquired during the final paint after render.
#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn release_idle_targets(cx: &gpui::App) {
    thread_local! {
        static ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    sweep_targets();
    if ARMED.replace(true) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(pool::IDLE).await;
            if !sweep_targets() {
                break;
            }
        }
        ARMED.set(false);
    })
    .detach();
}

pub fn clear(cache: &'static LocalKey<Cache>) {
    cache.with_borrow_mut(|cached| *cached = None);
}

/// Drops pooled target textures while keeping the compiled pipeline, sampler,
/// and small uniform buffer ring ready for the next animation.
pub fn clear_targets(cache: &'static LocalKey<Cache>) {
    cache.with_borrow_mut(|cached| {
        if let Some(pass) = cached.as_mut() {
            pass.pool.clear_targets();
        }
    });
}

fn build(device: &wgpu::Device, format: wgpu::TextureFormat, label: &'static str, wgsl: &'static str) -> Pass {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(wgsl.into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
    let state = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("layer_vertex"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("layer_ink"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    Pass { device: device.clone(), format, state, layout, sampler, pool: Pool::new() }
}

/// Single pass-recording implementation shared by `run_chain` and GPU tests:
/// clears `target` to transparent, optionally applies `scissor` (`[x0, y0, x1, y1]`),
/// and draws the 4-vertex fullscreen strip when the clipped rectangle is non-empty.
pub(crate) fn encode_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &'static str,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
    target: &wgpu::TextureView,
    size: [u32; 2],
    scissor: Option<[u32; 4]>,
) {
    let mut render = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    if let Some([x0, y0, x1, y1]) = scissor {
        let x0 = x0.min(size[0]);
        let y0 = y0.min(size[1]);
        let x1 = x1.min(size[0]);
        let y1 = y1.min(size[1]);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        render.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
    }
    render.set_pipeline(pipeline);
    render.set_bind_group(0, bind_group, &[]);
    render.draw(0..4, 0..1);
}

/// Runs `wgsl` over `source` into a pooled `size` (device px) layer, with
/// `uniforms` (plain `f32`/`u32` data in the shader's layout).
pub fn run<T: Copy>(
    cache: &'static LocalKey<Cache>,
    label: &'static str,
    wgsl: &'static str,
    commands: &LayerCommands,
    source: &wgpu::Texture,
    uniforms: &T,
    size: [u32; 2],
) -> Option<gpui::LayerTexture> {
    run_chain(cache, label, wgsl, commands, source, &[(uniforms, None)], size)
}

/// [`run`] restricted to the half-open scissor rectangle `[x0, y0, x1, y1]`.
pub fn run_clipped<T: Copy>(
    cache: &'static LocalKey<Cache>,
    label: &'static str,
    wgsl: &'static str,
    commands: &LayerCommands,
    source: &wgpu::Texture,
    uniforms: &T,
    size: [u32; 2],
    scissor: [u32; 4],
) -> Option<gpui::LayerTexture> {
    run_chain(cache, label, wgsl, commands, source, &[(uniforms, Some(scissor))], size)
}

/// Runs `wgsl` twice in one command encoder (`source -> temp -> output`), using
/// pooled targets and uniform buffers (e.g. separable horizontal + vertical
/// Gaussian blur in one submission). Each pass optionally carries a half-open
/// scissor rectangle `[x0, y0, x1, y1]` in output device pixels.
pub fn run_two_pass<T: Copy>(
    cache: &'static LocalKey<Cache>,
    label: &'static str,
    wgsl: &'static str,
    commands: &LayerCommands,
    source: &wgpu::Texture,
    first: (&T, Option<[u32; 4]>),
    second: (&T, Option<[u32; 4]>),
    size: [u32; 2],
) -> Option<gpui::LayerTexture> {
    run_chain(cache, label, wgsl, commands, source, &[first, second], size)
}

/// Encodes one pass per `passes` entry in a single submission: every pass
/// but the last renders into the pooled temp, the last into a pooled output.
/// At most two passes: a third would read and write the same temp.
fn run_chain<T: Copy>(
    cache: &'static LocalKey<Cache>,
    label: &'static str,
    wgsl: &'static str,
    commands: &LayerCommands,
    source: &wgpu::Texture,
    passes: &[(&T, Option<[u32; 4]>)],
    size: [u32; 2],
) -> Option<gpui::LayerTexture> {
    debug_assert!(matches!(passes.len(), 1 | 2));
    let device = commands.device();
    let format = source.format();
    let size = size.map(|v| v.max(1));
    if !fits_texture_limit(size, device.limits().max_texture_dimension_2d) { return None; }
    let bytes_len = std::mem::size_of::<T>();
    let output_texture = cache.with_borrow_mut(|cached| {
        if !cached.as_ref().is_some_and(|p| p.device == *device && p.format == format) {
            *cached = Some(build(device, format, label, wgsl));
        }
        let pass = cached.as_mut().unwrap();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
        let mut input = source.create_view(&Default::default());
        let mut output = None;
        for (index, &(data, scissor)) in passes.iter().enumerate() {
            // SAFETY: callers pass plain f32/u32 data without padding bytes.
            let bytes = unsafe { std::slice::from_raw_parts((data as *const T).cast::<u8>(), bytes_len) };
            let buffer = pass.pool.next_uniform(device, label, bytes_len as u64).clone();
            commands.queue().write_buffer(&buffer, 0, bytes);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pass.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&input) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&pass.sampler) },
                ],
            });
            let kind = if index + 1 == passes.len() { Kind::Output } else { Kind::Temp };
            let (texture, view) = pass.pool.target(kind, device, format, label, size);
            let target = view.clone();
            if kind == Kind::Output {
                output = Some(texture.clone());
            }
            encode_pass(&mut encoder, label, &pass.state, &group, &target, size, scissor);
            input = target;
        }
        commands.queue().submit([encoder.finish()]);
        output
    })?;
    Some(commands.shared_layer(output_texture))
}

#[cfg(test)]
mod tests {
    use super::{bounded_extent, fits_texture_limit};

    #[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
    #[test]
    fn busy_pass_defers_cleanup_until_the_next_sweep() {
        thread_local! {
            static PASS: super::Cache = const { super::Cache::new(None) };
        }
        let now = std::time::Instant::now();
        PASS.with_borrow_mut(|_| assert!(super::sweep_cache(&PASS, now)));
        assert!(!super::sweep_cache(&PASS, now));
    }

    #[test]
    fn texture_limit_and_fractional_scale_boundaries() {
        assert!(fits_texture_limit([4096, 4096], 4096));
        assert!(!fits_texture_limit([4097, 1], 4096));
        assert!(!fits_texture_limit([1, 4097], 4096));
        assert!(!fits_texture_limit([0, 1], 4096));
        assert!(!fits_texture_limit([1, 0], 4096));
        // Respects arbitrary device caps without hard-coding 4096.
        assert!(fits_texture_limit([256, 256], 256));
        assert!(!fits_texture_limit([257, 1], 256));

        // Fractional logical width rounding across the cap at 3x.
        assert_eq!(bounded_extent([1365.4, 100.], 3., 4096), Some([4096, 300]));
        assert_eq!(bounded_extent([1365.5, 100.], 3., 4096), None);
        assert_eq!(bounded_extent([100., 1365.5], 3., 4096), None);
        assert_eq!(bounded_extent([0.01, 0.01], 1., 256), Some([1, 1]));
        assert_eq!(bounded_extent([0., 10.], 2., 4096), None);
        assert_eq!(bounded_extent([f32::NAN, 10.], 2., 4096), None);
        assert_eq!(bounded_extent([10., f32::INFINITY], 2., 4096), None);
        assert_eq!(bounded_extent([10., 10.], 0., 4096), None);
    }

    /// World viewport size: resizing across normal, exact-cap,
    /// and extreme aspect ratios under a 1024 px device limit never produces an
    /// extent above 1024 on either axis.
    #[test]
    fn bounded_extent_enforces_1024_cap_across_extreme_aspect_resize_sequence() {
        const CAP: u32 = 1024;
        let sequence = [
            [800., 500.],
            [1024., 1024.],
            [1025., 1024.],
            [1500., 900.],
            [3200., 100.],
            [100., 3200.],
            [800., 500.],
        ];

        let at_full: Vec<Option<[u32; 2]>> = sequence
            .into_iter()
            .map(|logical| bounded_extent(logical, 1.0, CAP))
            .collect();
        assert_eq!(
            at_full,
            [
                Some([800, 500]),
                Some([1024, 1024]),
                None,
                None,
                None,
                None,
                Some([800, 500]),
            ]
        );

        assert_eq!(bounded_extent([1500., 900.], 0.5, CAP), Some([750, 450]));
        assert_eq!(bounded_extent([3200., 100.], 0.5, CAP), None);
        assert_eq!(bounded_extent([100., 3200.], 0.5, CAP), None);

        for scale in [1.0_f32, 0.5, 0.25] {
            for logical in sequence {
                if let Some(extent) = bounded_extent(logical, scale, CAP) {
                    assert!(
                        fits_texture_limit(extent, CAP),
                        "logical {logical:?} @ {scale}x exceeded cap {CAP}: {extent:?}"
                    );
                }
            }
        }
        assert_eq!(bounded_extent([3200., 100.], 0.25, CAP), Some([800, 25]));
        assert_eq!(bounded_extent([100., 3200.], 0.25, CAP), Some([25, 800]));
    }
}
