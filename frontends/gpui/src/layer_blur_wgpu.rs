//! A wgpu full-resolution separable 5+5 Gaussian filter pass (`layer_blur.wgsl`)
//! matching `tab_scatter_2d` (`dFdx(UV) * depth_blur` physical screen pixels and
//! `mix(sharp, sum, smoothstep(0.45, 1.25, depth_blur))`) via shared
//! `graffitty_scene_core::depth_blur::DepthBlurPlan`. Both passes read and write
//! only the sheet.
use crate::layer_pass_wgpu::{self as pass, Cache};
use gpui_wgpu::LayerCommands;
use graffitty_scene_core::depth_blur::{self, DepthBlurPlan};

const WGSL: &str = include_str!("layer_blur.wgsl");

thread_local! {
    static TILES: Cache = const { Cache::new(None) };
    static PASS: Cache = const { Cache::new(None) };
}

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn sweep_targets(now: std::time::Instant) -> bool {
    pass::sweep_cache(&PASS, now) | pass::sweep_cache(&TILES, now)
}

pub fn clear_cache() {
    let pass_unlocked = PASS.with(|cached| cached.try_borrow_mut().is_ok());
    if pass_unlocked {
        pass::clear(&PASS);
    }
    let tiles_unlocked = TILES.with(|cached| cached.try_borrow_mut().is_ok());
    if tiles_unlocked {
        pass::clear(&TILES);
    }
}

/// Drops pooled blur and frosted-glass scratch targets while keeping compiled
/// pipelines, samplers and small uniform rings ready (low-memory trim).
#[allow(dead_code)]
pub fn clear_targets() {
    let pass_unlocked = PASS.with(|cached| cached.try_borrow_mut().is_ok());
    if pass_unlocked {
        pass::clear_targets(&PASS);
    }
    let tiles_unlocked = TILES.with(|cached| cached.try_borrow_mut().is_ok());
    if tiles_unlocked {
        pass::clear_targets(&TILES);
    }
}

/// `region` (zoomed source texels) of the sheet at `source_bounds` (device
/// texels of the capture) over an output of `size` device pixels, blurred by
/// `blur` physical device pixels on screen.
///
/// Below the 0.45 px threshold a zoom in is a plain crop; a zoom out still
/// runs one sharp pass, so capture texels beside the sheet stay hidden on
/// every frame, not only on blurred ones.
pub fn blur(
    commands: &LayerCommands,
    source: &gpui::LayerTexture,
    source_bounds: [f32; 4],
    region: [f32; 4],
    size: [u32; 2],
    blur: f32,
    _backing: f32,
) -> Option<gpui::LayerTexture> {
    let Some(plan) = DepthBlurPlan::new(source_bounds, region, size, blur) else {
        if !depth_blur::region_overflows(source_bounds, region) {
            return commands.crop(source, region);
        }
        let size = size.map(|v| v.max(1));
        let sharp = depth_blur::sharp_pass(source_bounds, region, size);
        let scissor = depth_blur::visible_raster_rect(source_bounds, region, size);
        return pass::run_clipped(&PASS, "layer_blur", WGSL, commands, commands.texture(source)?, &sharp, size, scissor);
    };
    pass::run_two_pass(
        &PASS,
        "layer_blur",
        WGSL,
        commands,
        commands.texture(source)?,
        (&plan.horiz, Some(plan.horiz_raster)),
        (&plan.vert, Some(plan.vert_raster)),
        plan.pass_size,
    )
}

const GLASS_WGSL: &str = include_str!("frosted_glass.wgsl");

/// `frosted_glass.wgsl`'s uniforms. `linear` marks a capture holding
/// sRGB-encoded premultiplied linear light (`LayerTexture::is_linear_light`).
#[allow(clippy::too_many_arguments)]
fn glass_params(
    region: [f32; 4],
    size: [u32; 2],
    blur: f32,
    backing: f32,
    cover: [f32; 4],
    opacity: f32,
    tint: [f32; 4],
    linear: bool,
) -> [[f32; 4]; 5] {
    let [w, h] = size.map(|v| v.max(1) as f32);
    [region, [w, h, f32::from(linear), 0.], cover, [opacity, blur, backing, 0.], tint]
}

/// Covered tiles behind an expanding or typing pane, frosted by `blur`.
///
/// The output keeps the capture's encoding and linear-light tag. An untagged
/// copy of a linear-light capture would composite in display space, so the
/// world behind translucent panes would jump on the first filtered frame.
pub fn frosted_glass(
    commands: &LayerCommands,
    source: &gpui::LayerTexture,
    region: [f32; 4],
    size: [u32; 2],
    blur: f32,
    backing: f32,
    cover: [f32; 4],
    opacity: f32,
    tint: [f32; 4],
) -> Option<gpui::LayerTexture> {
    let size = size.map(|v| v.max(1));
    let linear = source.is_linear_light();
    let params = glass_params(region, size, blur, backing, cover, opacity, tint, linear);
    pass::run(&TILES, "frosted_glass", GLASS_WGSL, commands, commands.texture(source)?, &params, size)
        .map(|layer| layer.with_linear_light(linear))
}

#[cfg(test)]
mod tests {
    #[test]
    fn glass_params_carry_the_capture_encoding() {
        let region = [2., 4., 64., 16.];
        let cover = [1., 2., 3., 4.];
        let tint = [0.1, 0.2, 0.3, 0.4];
        // A zero-sized output still divides by a whole pixel.
        let display = super::glass_params(region, [64, 0], 1.5, 2., cover, 0.75, tint, false);
        assert_eq!(display, [region, [64., 1., 0., 0.], cover, [0.75, 1.5, 2., 0.], tint]);
        let linear = super::glass_params(region, [64, 16], 1.5, 2., cover, 0.75, tint, true);
        assert_eq!(linear[1], [64., 16., 1., 0.]);
    }

    #[test]
    fn clear_targets_and_clear_cache_are_safe_when_empty() {
        super::clear_targets();
        super::clear_cache();
        assert!(super::PASS.with_borrow(Option::is_none));
        assert!(super::TILES.with_borrow(Option::is_none));
    }
}

/// `layer_blur.wgsl` on a real GPU (macos-wgpu), with `layer_pass_wgpu`'s
/// bindings and sampler: an offset sheet inside a poisoned capture, zoomed out
/// and in, blurred and sharp. The side is an independent 2D model of
/// `tab_scatter_2d` on the sheet as its own panel texture.
#[cfg(all(test, target_os = "macos"))]
mod gpu {
    use gpui_wgpu::wgpu;
    use graffitty_scene_core::depth_blur::{self, DepthBlurPlan, GAUSSIAN_5_WEIGHTS, PassUniforms};

    /// The capture texture and the sheet inside it, `[x, y, w, h]` texels.
    /// Output rows of 128 px keep readback rows 256-byte aligned.
    const CAPTURE: [u32; 2] = [192, 96];
    const SHEET: [u32; 4] = [40, 24, 128, 48];
    /// Centres whose every sample and tap stays >= 0.07 texel off the sheet
    /// edge at these ratios and radii (exact ties are a separate core test).
    const CENTERS: [[f32; 2]; 3] = [[40.0, 20.0], [12.04, 8.04], [64.0, 24.0]];
    const RATIOS: [f32; 3] = [0.5, 0.75, 1.0];
    const BLURS: [f32; 4] = [0.3, 0.85, 2.0, 6.0];

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut cx) {
                return value;
            }
            std::thread::yield_now();
        }
    }

    /// Sheet ink: an L whose arms touch the sheet's right and bottom edges.
    fn ink(x: u32, y: u32) -> u8 {
        if x >= SHEET[2] / 2 || y >= SHEET[3] * 2 / 3 { 255 } else { 26 }
    }

    /// Opaque grey RGBA8: the sheet's ink, `poison` everywhere beside it.
    fn capture(poison: u8) -> Vec<u8> {
        let [w, h] = CAPTURE;
        let [sx, sy, sw, sh] = SHEET;
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let on_sheet = (sx..sx + sw).contains(&x) && (sy..sy + sh).contains(&y);
                let v = if on_sheet { ink(x - sx, y - sy) } else { poison };
                pixels.extend_from_slice(&[v, v, v, 255]);
            }
        }
        pixels
    }

    struct Gpu {
        device: wgpu::Device,
        queue: wgpu::Queue,
        pipeline: wgpu::RenderPipeline,
        sampler: wgpu::Sampler,
    }

    impl Gpu {
        fn new() -> Self {
            Self::with_shader(super::WGSL)
        }

        fn with_shader(wgsl: &str) -> Self {
            Self::with_entries(wgsl, "layer_vertex", "layer_ink")
        }

        fn with_entries(wgsl: &str, vertex: &str, fragment: &str) -> Self {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::METAL,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let adapter = block_on(instance.request_adapter(&Default::default())).expect("wgpu adapter");
            let (device, queue) = block_on(adapter.request_device(&Default::default())).expect("wgpu device");
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("layer blur"),
                source: wgpu::ShaderSource::Wgsl(wgsl.into()),
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("layer blur"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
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
            // layer_pass_wgpu::build's sampler: linear, clamp to the texture edge.
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            });
            Self { device, queue, pipeline, sampler }
        }

        fn texture(&self, [width, height]: [u32; 2]) -> wgpu::Texture {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        }

        fn pass(
            &self,
            encoder: &mut wgpu::CommandEncoder,
            source: &wgpu::Texture,
            target: &wgpu::Texture,
            uniforms: &PassUniforms,
            scissor: Option<depth_blur::RasterRect>,
        ) {
            self.pass_bytes(encoder, source, target, &uniforms.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(), scissor);
        }

        fn pass_bytes(
            &self,
            encoder: &mut wgpu::CommandEncoder,
            source: &wgpu::Texture,
            target: &wgpu::Texture,
            bytes: &[u8],
            scissor: Option<depth_blur::RasterRect>,
        ) {
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.queue.write_buffer(&buffer, 0, bytes);
            let input = source.create_view(&Default::default());
            let output = target.create_view(&Default::default());
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&input) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            });
            super::pass::encode_pass(
                encoder,
                "layer_blur",
                &self.pipeline,
                &group,
                &output,
                [target.width(), target.height()],
                scissor,
            );
        }

        /// `super::blur`'s passes over the sheet of `capture` (RGBA8 bytes):
        /// the two-pass plan, or the sharp pass below the threshold.
        fn blur(&self, capture: &[u8], region: [f32; 4], blur: f32) -> Vec<u8> {
            self.blur_mode(capture, region, blur, true)
        }

        fn blur_mode(&self, capture: &[u8], region: [f32; 4], blur: f32, scissored: bool) -> Vec<u8> {
            let bounds = SHEET.map(|v| v as f32);
            let out = [SHEET[2], SHEET[3]];
            let source = self.upload(CAPTURE, capture);
            let target = self.texture(out);
            let mut encoder = self.device.create_command_encoder(&Default::default());
            match DepthBlurPlan::new(bounds, region, out, blur) {
                Some(plan) => {
                    let temp = self.texture(plan.pass_size);
                    self.pass(&mut encoder, &source, &temp, &plan.horiz, scissored.then_some(plan.horiz_raster));
                    self.pass(&mut encoder, &temp, &target, &plan.vert, scissored.then_some(plan.vert_raster));
                }
                None => {
                    let sharp = depth_blur::sharp_pass(bounds, region, out);
                    let scissor = scissored.then(|| depth_blur::visible_raster_rect(bounds, region, out));
                    self.pass(&mut encoder, &source, &target, &sharp, scissor);
                }
            }
            self.read(encoder, &target)
        }

        /// An RGBA8 texture holding `pixels`.
        fn upload(&self, size: [u32; 2], pixels: &[u8]) -> wgpu::Texture {
            let source = self.texture(size);
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &source, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 4), rows_per_image: None },
                wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            );
            source
        }

        /// Submits `encoder` and returns `target`'s RGBA8 bytes.
        fn read(&self, mut encoder: wgpu::CommandEncoder, target: &wgpu::Texture) -> Vec<u8> {
            let out = [target.width(), target.height()];
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(out[0] * out[1] * 4),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(out[0] * 4), rows_per_image: None },
                },
                wgpu::Extent3d { width: out[0], height: out[1], depth_or_array_layers: 1 },
            );
            self.queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
            self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
            let data = readback.slice(..).get_mapped_range().expect("mapped readback");
            data.to_vec()
        }
    }

    /// Bilinear on one panel: zero off it, clamp-to-edge on it.
    fn sample(panel: &[f32], w: usize, h: usize, x: f32, y: f32) -> f32 {
        if x < 0.0 || y < 0.0 || x > w as f32 || y > h as f32 {
            return 0.0;
        }
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let at = |ix: f32, iy: f32| panel[(iy.clamp(0.0, h as f32 - 1.0) as usize) * w + ix.clamp(0.0, w as f32 - 1.0) as usize];
        let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1.0, y0) * tx;
        let bottom = at(x0, y0 + 1.0) * (1.0 - tx) + at(x0 + 1.0, y0 + 1.0) * tx;
        top * (1.0 - ty) + bottom * ty
    }

    /// `tab_scatter_2d` on the sheet as its own panel: 5x5 taps,
    /// zero-padded, mixed by smoothstep(0.45, 1.25); nothing off the quad.
    fn reference(panel: &[f32], region: [f32; 4], blur: f32) -> Vec<f32> {
        let (w, h) = (SHEET[2] as usize, SHEET[3] as usize);
        let (tex_x, tex_y) = (region[2] / w as f32, region[3] / h as f32);
        let mix = depth_blur::depth_blur_mix(blur);
        let mut out = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let px = region[0] + (x as f32 + 0.5) * tex_x;
                let py = region[1] + (y as f32 + 0.5) * tex_y;
                if px < 0.0 || py < 0.0 || px > w as f32 || py > h as f32 {
                    continue;
                }
                let sharp = sample(panel, w, h, px, py);
                let mut sum = 0.0;
                for (ky, wy) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                    for (kx, wx) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                        let (ox, oy) = ((kx as f32 - 2.0) * 0.5 * blur * tex_x, (ky as f32 - 2.0) * 0.5 * blur * tex_y);
                        sum += wx * wy * sample(panel, w, h, px + ox, py + oy);
                    }
                }
                out[y * w + x] = sharp * (1.0 - mix) + sum * mix;
            }
        }
        out
    }

    #[test]
    fn offset_sheet_blurs_like_reference_without_reading_or_drawing_beside_itself() {
        let gpu = Gpu::new();
        let bright = capture(255);
        let dark = capture(0);
        let (w, h) = (SHEET[2] as usize, SHEET[3] as usize);
        let ink_panel: Vec<f32> = (0..h as u32).flat_map(|y| (0..w as u32).map(move |x| f32::from(ink(x, y)) / 255.0)).collect();
        let alpha_panel = vec![1.0; w * h];
        let bounds = SHEET.map(|v| v as f32);
        let local = [0.0, 0.0, bounds[2], bounds[3]];
        for center in CENTERS {
            for ratio in RATIOS {
                let region = depth_blur::zoom_source_region(bounds, center, ratio, 1.0);
                let panel_region = depth_blur::zoom_source_region(local, center, ratio, 1.0);
                for blur in BLURS {
                    let case = format!("center={center:?} ratio={ratio} blur={blur}");
                    // Exact ties with the sheet edge round differently in panel and capture
                    // frames; core's `ties_on_the_sheet_edge_read_the_edge_texel` covers them.
                    let (tex_x, tex_y) = (panel_region[2] / w as f32, panel_region[3] / h as f32);
                    let mut clearance = f32::INFINITY;
                    for i in 0..w * h {
                        let x = panel_region[0] + ((i % w) as f32 + 0.5) * tex_x;
                        let y = panel_region[1] + ((i / w) as f32 + 0.5) * tex_y;
                        // The sharp pass (blur inactive) samples only the pixel itself.
                        let reach = if depth_blur::depth_blur_active(blur) { 0.5 * blur } else { 0.0 };
                        for k in -2..=2 {
                            let (ox, oy) = (k as f32 * reach * tex_x, k as f32 * reach * tex_y);
                            for (tx, ty) in [(x + ox, y), (x, y + oy)] {
                                clearance = clearance.min(tx.abs()).min((tx - local[2]).abs()).min(ty.abs()).min((ty - local[3]).abs());
                            }
                        }
                    }
                    assert!(clearance > 1e-3, "{case}: a tap ties with the sheet edge");
                    let a = gpu.blur(&bright, region, blur);
                    let b = gpu.blur(&dark, region, blur);
                    assert!(a == b, "{case}: capture texels beside the sheet reached the output");
                    let (ink_ref, alpha_ref) = (reference(&ink_panel, panel_region, blur), reference(&alpha_panel, panel_region, blur));
                    // 8-bit temp and GPU filter precision; the per-pass ramp mix adds <= 2.5/255.
                    let limit = if depth_blur::depth_blur_active(blur) && blur < depth_blur::DEPTH_BLUR_FULL { 5.0 } else { 3.0 };
                    let (mut worst, mut beside, mut drawn) = (0.0_f32, 0, 0);
                    for i in 0..w * h {
                        let px = &a[i * 4..i * 4 + 4];
                        let x = panel_region[0] + ((i % w) as f32 + 0.5) * panel_region[2] / w as f32;
                        let y = panel_region[1] + ((i / w) as f32 + 0.5) * panel_region[3] / h as f32;
                        if x < 0.0 || y < 0.0 || x > local[2] || y > local[3] {
                            beside += usize::from(px != [0, 0, 0, 0]);
                            continue;
                        }
                        drawn += usize::from(px[3] > 0);
                        worst = worst
                            .max((f32::from(px[0]) - ink_ref[i] * 255.0).abs())
                            .max((f32::from(px[3]) - alpha_ref[i] * 255.0).abs());
                    }
                    assert_eq!(beside, 0, "{case}: drew a halo or capture texels beside the zoomed sheet");
                    assert!(drawn > 0, "{case}: the sheet drew nothing");
                    assert!(worst <= limit, "{case}: {worst:.1}/255 from the reference panel (limit {limit})");
                }
            }
        }
    }
    const TIE: f32 = 1e-2;
    const RED: usize = 0;
    const ALPHA: usize = 3;
    /// 8-bit temp and GPU filtering; the per-pass ramp mix adds <= 2.5/255.
    const LIMIT: f32 = 5.0;
    /// The panel reference with every geometric tie - a sample or tap within `TIE`
    /// of the panel edge - decided one way: `include` reads the edge texel,
    /// otherwise zero (a tied pixel stays transparent). Ink is never negative, so
    /// whichever way a GPU rounds each tie, its result lies between the two. Also
    /// returns the tie count and the smallest distance of an untied sample or tap
    /// from the edge.
    fn reference_tie_bound(panel: &[f32], [w, h]: [usize; 2], region: [f32; 4], blur: f32, include: bool) -> (Vec<f32>, usize, f32) {
        use graffitty_scene_core::depth_blur::{depth_blur_active, depth_blur_mix, GAUSSIAN_5_WEIGHTS};
        let (wf, hf) = (w as f32, h as f32);
        let edge_distance = |x: f32, y: f32| x.abs().min((x - wf).abs()).min(y.abs()).min((y - hf).abs());
        let bilinear = |x: f32, y: f32| {
            let (fx, fy) = (x - 0.5, y - 0.5);
            let (x0, y0) = (fx.floor(), fy.floor());
            let (tx, ty) = (fx - x0, fy - y0);
            let at = |ix: f32, iy: f32| panel[(iy.clamp(0.0, hf - 1.0) as usize) * w + ix.clamp(0.0, wf - 1.0) as usize];
            let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1.0, y0) * tx;
            let bottom = at(x0, y0 + 1.0) * (1.0 - tx) + at(x0 + 1.0, y0 + 1.0) * tx;
            top * (1.0 - ty) + bottom * ty
        };
        let (mut ties, mut untied) = (0, f32::INFINITY);
        let mut read = |x: f32, y: f32| -> f32 {
            let outside = x < 0.0 || y < 0.0 || x > wf || y > hf;
            let d = edge_distance(x, y);
            if d > TIE {
                untied = untied.min(d);
                return if outside { 0.0 } else { bilinear(x, y) };
            }
            ties += 1;
            if include { bilinear(x.clamp(0.0, wf), y.clamp(0.0, hf)) } else { 0.0 }
        };
        let (tex_x, tex_y) = (region[2] / wf, region[3] / hf);
        let reach = if depth_blur_active(blur) { 0.5 * blur } else { 0.0 };
        let mix = depth_blur_mix(blur);
        let mut out = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let px = region[0] + (x as f32 + 0.5) * tex_x;
                let py = region[1] + (y as f32 + 0.5) * tex_y;
                let sharp = read(px, py);
                let on_panel = if edge_distance(px, py) <= TIE { include } else { px >= 0.0 && py >= 0.0 && px <= wf && py <= hf };
                if !on_panel {
                    continue;
                }
                let mut sum = 0.0;
                for (ky, wy) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                    for (kx, wx) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                        let (ox, oy) = ((kx as f32 - 2.0) * reach * tex_x, (ky as f32 - 2.0) * reach * tex_y);
                        sum += wx * wy * read(px + ox, py + oy);
                    }
                }
                out[y * w + x] = sharp * (1.0 - mix) + sum * mix;
            }
        }
        (out, ties, untied)
    }
    /// The [20, 10] anchor whose samples and taps land exactly on the sheet edge
    /// (ratio 0.75), plus untied centres: whatever lies beside the sheet never
    /// reaches the output, nothing draws beside the zoomed sheet, and every pixel
    /// stays within the tie bounds. No exact parity is claimed for ties.
    #[test]
    fn tied_anchor_ignores_poison_beside_the_sheet_within_reference_tie_bounds() {
        let gpu = Gpu::new();
        let (bright, dark) = (capture(255), capture(0));
        let sheet_ink = |x: usize, y: usize| ink(x as u32, y as u32);
        let bounds = SHEET.map(|v| v as f32);
        let run = |capture: &[u8], center: [f32; 2], ratio: f32, blur: f32| {
            gpu.blur(capture, depth_blur::zoom_source_region(bounds, center, ratio, 1.0), blur)
        };
        let (w, h) = (SHEET[2] as usize, SHEET[3] as usize);
        let ink_panel: Vec<f32> = (0..h).flat_map(|y| (0..w).map(move |x| f32::from(sheet_ink(x, y)) / 255.0)).collect();
        let alpha_panel = vec![1.0; w * h];
        let local = [0.0, 0.0, w as f32, h as f32];
        let mut tied_cases = Vec::new();
        // [20, 10] ties at ratio 0.75 (a whole edge row samples y = 48 exactly);
        // the others keep every sample and tap >= 0.07 texel off the edge.
        for center in [[20.0_f32, 10.0], [40.0, 20.0], [12.04, 8.04]] {
            for ratio in [0.5_f32, 0.75, 1.0] {
                let panel_region = graffitty_scene_core::depth_blur::zoom_source_region(local, center, ratio, 1.0);
                for blur in [0.3_f32, 0.85, 2.0, 6.0] {
                    let case = format!("center={center:?} ratio={ratio} blur={blur}");
                    let (a, b) = (run(&bright, center, ratio, blur), run(&dark, center, ratio, blur));
                    assert!(a == b, "{case}: capture texels beside the sheet reached the output");
                    let (ink_lo, ties, untied) = reference_tie_bound(&ink_panel, [w, h], panel_region, blur, false);
                    let (ink_hi, ..) = reference_tie_bound(&ink_panel, [w, h], panel_region, blur, true);
                    let (alpha_lo, ..) = reference_tie_bound(&alpha_panel, [w, h], panel_region, blur, false);
                    let (alpha_hi, ..) = reference_tie_bound(&alpha_panel, [w, h], panel_region, blur, true);
                    // Ties and non-ties stay apart by far more than GPU interpolation error.
                    assert!(untied > 5.0 * TIE, "{case}: an untied tap sits {untied} texel from the edge");
                    if ties > 0 {
                        tied_cases.push((center, ratio, blur));
                    }
                    let (mut beside, mut drawn) = (0, 0);
                    for i in 0..w * h {
                        let px = &a[i * 4..i * 4 + 4];
                        let x = panel_region[0] + ((i % w) as f32 + 0.5) * panel_region[2] / w as f32;
                        let y = panel_region[1] + ((i / w) as f32 + 0.5) * panel_region[3] / h as f32;
                        if x < -TIE || y < -TIE || x > local[2] + TIE || y > local[3] + TIE {
                            beside += usize::from(px != [0, 0, 0, 0]);
                            continue;
                        }
                        drawn += usize::from(px[ALPHA] > 0);
                        for (channel, lo, hi) in [(RED, &ink_lo, &ink_hi), (ALPHA, &alpha_lo, &alpha_hi)] {
                            let v = f32::from(px[channel]);
                            let (lo, hi) = (lo[i] * 255.0 - LIMIT, hi[i] * 255.0 + LIMIT);
                            assert!(v >= lo && v <= hi, "{case}: pixel {i} channel {channel} = {v} outside [{lo:.1}, {hi:.1}]");
                        }
                    }
                    assert_eq!(beside, 0, "{case}: drew a halo or capture texels beside the zoomed sheet");
                    assert!(drawn > 0, "{case}: the sheet drew nothing");
                }
            }
        }
        // The regression keeps covering the original tie failures.
        for (ratio, blur) in [(0.75, 0.3), (0.75, 6.0)] {
            assert!(tied_cases.contains(&([20.0, 10.0], ratio, blur)), "[20, 10] ratio {ratio} blur {blur} no longer ties");
        }
    }

    #[test]
    fn scissored_passes_match_fullscreen_byte_for_byte() {
        let gpu = Gpu::new();
        let bright = capture(255);
        let bounds = SHEET.map(|v| v as f32);
        for center in [[64.0_f32, 24.0], [12.04, 8.04], [20.0, 10.0], [0.0, 0.0], [-20.0, -8.0]] {
            for ratio in [0.35_f32, 0.5, 0.72, 0.75, 0.85, 0.99, 1.0, 1.25, 1.5] {
                let region = depth_blur::zoom_source_region(bounds, center, ratio, 1.0);
                for blur in [0.0_f32, 0.3, 0.45, 0.46, 0.85, 1.25, 2.0, 6.0] {
                    let full = gpu.blur_mode(&bright, region, blur, false);
                    let scissored = gpu.blur_mode(&bright, region, blur, true);
                    assert_eq!(
                        scissored, full,
                        "center={center:?} ratio={ratio} blur={blur}: scissor pass differed from fullscreen"
                    );
                }
            }
        }
        // Disjoint region exercises `encode_pass`'s empty-scissor skip (cleared transparent).
        let disjoint = [bounds[0] - 500.0, bounds[1] - 500.0, bounds[2], bounds[3]];
        for blur in [0.0_f32, 6.0] {
            let full = gpu.blur_mode(&bright, disjoint, blur, false);
            let scissored = gpu.blur_mode(&bright, disjoint, blur, true);
            assert_eq!(scissored, full, "disjoint blur={blur}");
            assert!(scissored.iter().all(|&b| b == 0), "disjoint blur={blur} should be transparent");
        }
    }

    /// `frosted_glass.wgsl`'s test capture: 64 blocks of 8x8 texels.
    const GLASS: [u32; 2] = [64, 64];
    /// The Main View pane fill GPUI draws over the glass (`pane_fill`).
    const FILL: [f32; 4] = [40. / 255., 44. / 255., 52. / 255., 0.85];
    const SHADES: [f32; 9] = [0., 0.02, 0.05, 0.1, 40. / 255., 0.2, 0.5, 0.8, 1.];
    const ALPHAS: [f32; 5] = [1., 0.85, 0.5, 0.25, 0.];
    /// No cover, one enclosing the capture, and one whose edges cross it.
    const COVERS: [[f32; 4]; 3] = [[0.; 4], [-16., -16., 96., 96.], [12., 20., 40., 24.]];

    fn decode(c: f32) -> f32 {
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    fn encode(l: f32) -> f32 {
        let l = l.max(0.);
        if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
    }

    fn byte(v: f32) -> u8 {
        (v.clamp(0., 1.) * 255.).round() as u8
    }

    /// A premultiplied texel of straight colour `c` and alpha `a` in the
    /// capture's encoding: display `c * a`, or linear-light `encode(L * a)`.
    fn texel(c: [f32; 3], a: f32, linear: bool) -> [u8; 4] {
        let rgb = c.map(|c| if linear { encode(decode(c) * a) } else { c * a });
        [byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), byte(a)]
    }

    /// One shade and alpha per block: dark terminal fills, translucent pane
    /// fills, antialiased glyph edges and empty gaps between panes.
    fn blocks(linear: bool) -> Vec<u8> {
        let [w, h] = GLASS;
        (0..h)
            .flat_map(|y| (0..w).map(move |x| (y / 8 * 8 + x / 8) as usize))
            .flat_map(|block| {
                let shade = |k: usize| SHADES[(block + k) % SHADES.len()];
                texel([shade(0), shade(3), shade(6)], ALPHAS[block / SHADES.len() % ALPHAS.len()], linear)
            })
            .collect()
    }

    fn uniform(c: [f32; 3], linear: bool) -> Vec<u8> {
        (0..GLASS[0] * GLASS[1]).flat_map(|_| texel(c, 1., linear)).collect()
    }

    /// Expand's uniforms at fade `amount`: `tiling::frosted_glass` with
    /// `expansion::glass_tint`'s ramp of the pane fill, at backing scale 2.
    fn expand(amount: f32, cover: [f32; 4], linear: bool) -> [[f32; 4]; 5] {
        let glass = graffitty_workspace_core::tiling::frosted_glass(amount, 1., true);
        let a = FILL[3] * amount.clamp(0., 1.);
        let tint = [FILL[0] * a, FILL[1] * a, FILL[2] * a, a];
        let [w, h] = GLASS.map(|v| v as f32);
        super::glass_params([0., 0., w, h], GLASS, glass.radius, 2., cover, glass.opacity, tint, linear)
    }

    fn glass(gpu: &Gpu, pixels: &[u8], params: &[[f32; 4]; 5]) -> Vec<u8> {
        let source = gpu.upload(GLASS, pixels);
        let target = gpu.texture(GLASS);
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let bytes: Vec<u8> = params.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
        gpu.pass_bytes(&mut encoder, &source, &target, &bytes, None);
        gpu.read(encoder, &target)
    }

    /// The largest channel difference over texels `keep` accepts, and where.
    fn worst(a: &[u8], b: &[u8], keep: impl Fn(u32, u32) -> bool) -> (u8, usize) {
        (0..a.len())
            .filter(|&i| keep((i / 4) as u32 % GLASS[0], (i / 4) as u32 / GLASS[0]))
            .map(|i| (a[i].abs_diff(b[i]), i))
            .max()
            .unwrap_or((0, 0))
    }

    /// Fade 0 is the frame GPUI paints directly. The filter's first frame
    /// must equal it, so Expand and typing depth start without a jump.
    #[test]
    fn frosted_glass_returns_every_texel_at_zero() {
        let gpu = Gpu::with_shader(super::GLASS_WGSL);
        for linear in [false, true] {
            let pixels = blocks(linear);
            for cover in COVERS {
                let out = glass(&gpu, &pixels, &expand(0., cover, linear));
                let (diff, at) = worst(&out, &pixels, |_, _| true);
                assert_eq!(diff, 0, "linear={linear} cover={cover:?}: byte {at} moved by {diff}");
            }
        }
    }

    /// Just past zero the glass may only start to blur: inside each block,
    /// where every tap reads the same colour, no texel moves a whole step.
    #[test]
    fn first_frosted_frames_stay_within_a_step_of_the_direct_frame() {
        let gpu = Gpu::with_shader(super::GLASS_WGSL);
        let inside = |x: u32, y: u32| (1..7).contains(&(x % 8)) && (1..7).contains(&(y % 8));
        for linear in [false, true] {
            let pixels = blocks(linear);
            for cover in COVERS {
                for amount in [1e-6, 1e-4] {
                    let out = glass(&gpu, &pixels, &expand(amount, cover, linear));
                    let (diff, at) = worst(&out, &pixels, inside);
                    assert!(diff <= 1, "linear={linear} cover={cover:?} amount={amount}: byte {at} moved by {diff}");
                }
            }
        }
    }

    #[test]
    fn panel_backdrop_bends_both_edges_and_tints_a_transparent_surface() {
        // Use the panel pipeline's GPUI quad and storage shaders. A linear
        // ramp has the same slope at every mip level away from the edges.
        let gpu = Gpu::with_entries(concat!(
            include_str!("../../../fork/gpui-wgpu/src/shaders.wgsl"),
            include_str!("../../../fork/gpui-wgpu/src/shaders_storage.wgsl"),
        ), "vs_quad", "fs_backdrop");
        let buffer = |bytes: &[u8], usage| {
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None, size: bytes.len() as u64,
                usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
            });
            gpu.queue.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let group = |index, entries: &[wgpu::BindGroupEntry<'_>]| {
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None, layout: &gpu.pipeline.get_bind_group_layout(index), entries,
            })
        };
        let mut globals = [0u8; 32];
        globals[..4].copy_from_slice(&128f32.to_le_bytes());
        globals[4..8].copy_from_slice(&128f32.to_le_bytes());
        let viewport = buffer(&globals, wgpu::BufferUsages::UNIFORM);
        let view = group(0, &[wgpu::BindGroupEntry { binding: 0, resource: viewport.as_entire_binding() }]);
        let render = |pixels: &[u8], alpha| {
            let bounds = gpui::Bounds::new(
                gpui::point(gpui::ScaledPixels(16.), gpui::ScaledPixels(16.)),
                gpui::size(gpui::ScaledPixels(96.), gpui::ScaledPixels(96.)),
            );
            let color = gpui::Rgba { r: 0.1, g: 0.1, b: 0.1, a: alpha };
            let quad = gpui::Quad {
                bounds, content_mask: gpui::ContentMask { bounds },
                background: gpui::glass_backdrop_fill(color, 1., 16., [16., 16., 96., 96.])
                    .with_backdrop_rounding(1., 96., 96.),
                ..Default::default()
            };
            // SAFETY: GPUI's repr(C) storage quad consists of 40 initialized
            // four-byte words, with no padding (webgl_quad_layout_matches_fixed_decoder).
            let bytes = unsafe { std::mem::transmute::<gpui::Quad, [u8; 160]>(quad) };
            let instance = buffer(&bytes, wgpu::BufferUsages::STORAGE);
            let quads = group(1, &[wgpu::BindGroupEntry { binding: 0, resource: instance.as_entire_binding() }]);
            let source = gpu.upload([128, 128], pixels);
            let input = source.create_view(&Default::default());
            let textures = group(2, &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&input) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&gpu.sampler) },
            ]);
            let target = gpu.texture([128, 128]);
            let output = target.create_view(&Default::default());
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &output, depth_slice: None, resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None, timestamp_writes: None,
                    occlusion_query_set: None, multiview_mask: None,
                });
                pass.set_pipeline(&gpu.pipeline);
                pass.set_bind_group(0, &view, &[]);
                pass.set_bind_group(1, &quads, &[]);
                pass.set_bind_group(2, &textures, &[]);
                pass.draw(0..4, 0..1);
            }
            gpu.read(encoder, &target)
        };
        let ramp: Vec<u8> = (0..128 * 128)
            .flat_map(|i| texel([((i % 128) / 2) as f32 / 63.; 3], 1., false)).collect();
        let bent = render(&ramp, 0.);
        let red = |x: usize| (70 * 128 + x) * 4;
        assert!(bent[red(20)] as f32 / 255. > 0.23);
        assert!((bent[red(107)] as f32) / 255. < 0.77);
        assert!((bent[red(64)] as f32 / 255. - 0.5).abs() < 0.03);
        assert_eq!(bent[red(64) + 3], 255);
        let clear = vec![0; 128 * 128 * 4];
        for alpha in [0., 0.2] {
            let out = render(&clear, alpha);
            assert!((out[red(64) + 3] as f32 / 255. - alpha).abs() < 0.03);
        }
    }

    /// 's 2D arrival handoff (`progress = 0.0`) on wgpu: `layer_blur.wgsl`'s
    /// sharp pass preserves coloured, dim (`α = 0.45`) and antialiased ink
    /// across both display and linear-light encodings.
    #[test]
    fn sharp_2d_arrival_preserves_colored_dim_antialiased_ink() {
        let gpu = Gpu::new();
        const SIZE: u32 = 256;
        let palette: [([f32; 3], f32); 4] = [
            ([0x80 as f32 / 255., 0xb9 as f32 / 255., 0xad as f32 / 255.], 1.0),
            ([0xff as f32 / 255., 0xd4 as f32 / 255., 0x7a as f32 / 255.], 0.45),
            ([0x86 as f32 / 255., 0xa8 as f32 / 255., 0xff as f32 / 255.], 1.0),
            ([0xd8 as f32 / 255., 0xda as f32 / 255., 0xde as f32 / 255.], 0.45),
        ];
        let bounds = [0.0_f32, 0.0, SIZE as f32, SIZE as f32];
        let sharp = depth_blur::sharp_pass(bounds, bounds, [SIZE, SIZE]);
        let scissor = depth_blur::visible_raster_rect(bounds, bounds, [SIZE, SIZE]);

        for linear in [false, true] {
            let mut pixels = vec![0_u8; (SIZE * SIZE * 4) as usize];
            for (band, &(rgb, base_a)) in palette.iter().enumerate() {
                let y0 = band * 60 + 8;
                for y in y0..y0 + 44 {
                    for x in 16..240 {
                        let dx = (x - 16).min(239 - x).min(3) as f32 / 3.;
                        let dy = (y - y0).min(y0 + 43 - y).min(3) as f32 / 3.;
                        let a = base_a * dx.min(dy).clamp(0.15, 1.);
                        let at = (y * SIZE as usize + x) * 4;
                        pixels[at..at + 4].copy_from_slice(&texel(rgb, a, linear));
                    }
                }
            }
            let source = gpu.upload([SIZE, SIZE], &pixels);
            let target = gpu.texture([SIZE, SIZE]);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            gpu.pass(&mut encoder, &source, &target, &sharp, Some(scissor));
            let out = gpu.read(encoder, &target);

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
                "2D arrival (linear={linear}): count={count}, max={max_err:.6}, mean={mean:.6}",
            );
        }
    }

    #[test]
    fn expanding_glass_leaves_every_uncovered_pixel_sharp() {
        let gpu = Gpu::with_shader(super::GLASS_WGSL);
        for linear in [false, true] {
            let pixels = blocks(linear);
            for amount in [0.25, 0.5, 0.75, 1.] {
                // The moving edge crosses both pixel centres and fractional positions.
                let cover = [6.5, 9.25, 12. + 40. * amount, 44.5];
                let [left, top, width, height] = cover;
                let out = glass(&gpu, &pixels, &expand(amount, cover, linear));
                let outside = |x: u32, y: u32| {
                    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
                    x <= left || x >= left + width || y <= top || y >= top + height
                };
                let (diff, at) = worst(&out, &pixels, outside);
                assert_eq!(diff, 0, "linear={linear} cover={cover:?}: uncovered byte {at}");
                assert!(worst(&out, &pixels, |x, y| !outside(x, y)).0 > 1);
            }
        }
    }

    /// Gaps between covered panes show the world: the full tint must not
    /// add light where the capture is empty.
    #[test]
    fn empty_texels_stay_transparent_under_the_full_tint() {
        let gpu = Gpu::with_shader(super::GLASS_WGSL);
        for linear in [false, true] {
            let pixels: Vec<u8> = (0..GLASS[0] * GLASS[1])
                .flat_map(|i| if i % GLASS[0] < 32 { [0; 4] } else { texel([0.9, 0.5, 0.1], 1., linear) })
                .collect();
            let out = glass(&gpu, &pixels, &expand(1., COVERS[0], linear));
            // Every tap of x < 16 stays left of x = 32 (13 texels of reach).
            let (diff, at) = worst(&out, &pixels, |x, _| x < 16);
            assert_eq!(diff, 0, "linear={linear}: empty byte {at} became {}", out[at]);
        }
    }

    /// A linear-light capture keeps its encoding: GPUI composites the layer
    /// and the linear-light pane fill over it in linear light, so the glass
    /// is the faded light alone, with no display-space tint compensation.
    #[test]
    fn linear_glass_keeps_linear_light_without_tint_compensation() {
        let gpu = Gpu::with_shader(super::GLASS_WGSL);
        for c in [[0.05, 0.3, 0.8], [1., 1., 1.], [FILL[0], FILL[1], FILL[2]]] {
            let pixels = uniform(c, true);
            let params = expand(1., COVERS[0], true);
            let opacity = params[3][0];
            let out = glass(&gpu, &pixels, &params);
            for (i, (&got, &stored)) in out.iter().zip(&pixels).enumerate() {
                let want = if i % 4 == 3 { byte(opacity) } else { byte(encode(decode(f32::from(stored) / 255.) * opacity)) };
                assert!(got.abs_diff(want) <= 1, "c={c:?}: byte {i} = {got}, want {want}");
            }
        }
    }

    /// A display capture is tinted later in display space (`t + (1 - t.a) * out`).
    /// The glass is pre-compensated so an opaque glass pixel lands on the
    /// linear-light composite of the pane fill, then premultiplied by its alpha.
    #[test]
    fn display_glass_precompensates_the_display_space_tint() {
        let gpu = Gpu::with_shader(super::GLASS_WGSL);
        for c in [[0.05, 0.3, 0.8], [1., 1., 1.], [FILL[0], FILL[1], FILL[2]]] {
            let pixels = uniform(c, false);
            let params = expand(1., COVERS[0], false);
            let (opacity, tint) = (params[3][0], params[4]);
            let transmission = 1. - tint[3];
            let out = glass(&gpu, &pixels, &params);
            for (i, (&got, &stored)) in out.iter().zip(&pixels).enumerate() {
                let k = i % 4;
                let want = if k == 3 {
                    byte(opacity)
                } else {
                    let reference = encode(decode(FILL[k]) * tint[3] + transmission * decode(f32::from(stored) / 255.));
                    byte(opacity * (reference - tint[k]) / transmission)
                };
                assert!(got.abs_diff(want) <= 1, "c={c:?}: byte {i} = {got}, want {want}");
            }
        }
    }
}
