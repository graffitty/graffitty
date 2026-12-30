//! Render ordinary established links as instanced curve and straight strips.
use gpui::{Bounds, Pixels, Window};
use graffitty_scene_core::wire_gpu::Stroke;
#[cfg(not(windows_dx11))]
use std::cell::RefCell;

/// `[sheet origin x, y, layer width, height]` (logical) and `[zoom, backing
/// scale, layer x, layer y]` (the layer's window origin, logical).
#[cfg(not(windows_dx11))]
pub(super) type Camera = [[f32; 4]; 2];

/// The layer for a canvas at `bounds`, and its camera for the sheet at
/// `origin` and `zoom`. Shared by the stroke and ribbon passes.
///
/// GPUI composites a generated layer at its exact bounds, while its paths
/// and quads rasterize on the window's device pixels. On a canvas off that
/// grid every texel would fall between two window pixels, so wires would
/// resample or shift by up to half a pixel against everything else. The
/// layer is therefore the canvas grown to whole device pixels: each texel
/// is one window pixel, and the camera moves the sheet by the part of a
/// pixel the canvas origin was off. The content mask still clips to the
/// canvas.
#[cfg(not(windows_dx11))]
pub(super) fn layer_camera(bounds: Bounds<Pixels>, backing: f32, origin: [f32; 2], zoom: f32) -> Option<(Bounds<Pixels>, Camera)> {
    let at = [f32::from(bounds.origin.x), f32::from(bounds.origin.y)];
    let size = [f32::from(bounds.size.width), f32::from(bounds.size.height)];
    let valid = |v: f32| v.is_finite() && v > 0.;
    if !(valid(backing) && valid(zoom) && valid(size[0]) && valid(size[1]) && at.iter().all(|v| v.is_finite())) {
        return None;
    }
    let lo = at.map(|v| (v * backing).floor());
    let hi = [((at[0] + size[0]) * backing).ceil(), ((at[1] + size[1]) * backing).ceil()];
    let corner = lo.map(|v| v / backing);
    let extent = [(hi[0] - lo[0]) / backing, (hi[1] - lo[1]) / backing];
    let shift = [at[0] - corner[0], at[1] - corner[1]];
    let layer = Bounds::new(gpui::point(gpui::px(corner[0]), gpui::px(corner[1])), gpui::size(gpui::px(extent[0]), gpui::px(extent[1])));
    let view = [origin[0] - shift[0] / zoom, origin[1] - shift[1] / zoom, extent[0], extent[1]];
    Some((layer, [view, [zoom, backing, corner[0], corner[1]]]))
}

#[cfg(all(test, not(windows_dx11)))]
mod layer_camera_tests {
    use super::*;
    use gpui::{point, px, size as sized};

    #[test]
    fn layers_sit_on_the_window_s_device_pixels() {
        let bounds = Bounds::new(point(px(10.3), px(40.375)), sized(px(100.1), px(50.)));
        let (layer, camera) = layer_camera(bounds, 2., [5., -7.], 0.5).unwrap();
        // Device corners 20.6, 80.75 and 220.8, 180.75 grow to 20, 80 and 221, 181.
        let device = |v: Pixels| f32::from(v) * 2.;
        assert_eq!([device(layer.origin.x), device(layer.origin.y)], [20., 80.]);
        assert_eq!([device(layer.size.width), device(layer.size.height)], [201., 101.]);
        // A sheet point lands where it did on the canvas: (p - view) * zoom
        // from the layer is (p - origin) * zoom from the canvas.
        let p = [33., 12.];
        for i in 0..2 {
            let on_layer = f32::from(if i == 0 { layer.origin.x } else { layer.origin.y }) + (p[i] - camera[0][i]) * 0.5;
            let on_canvas = [10.3, 40.375][i] + (p[i] - [5., -7.][i]) * 0.5;
            assert!((on_layer - on_canvas).abs() < 1e-4, "{i}: {on_layer} vs {on_canvas}");
        }
        assert_eq!(camera[1], [0.5, 2., f32::from(layer.origin.x), f32::from(layer.origin.y)]);
        // A canvas already on the grid keeps its bounds and camera.
        let grid = Bounds::new(point(px(10.5), px(40.)), sized(px(100.), px(50.5)));
        let (same, camera) = layer_camera(grid, 2., [5., -7.], 0.5).unwrap();
        assert_eq!(same, grid);
        assert_eq!(camera[0], [5., -7., 100., 50.5]);
        assert!(layer_camera(bounds, 0., [0., 0.], 1.).is_none());
        assert!(layer_camera(bounds, 2., [0., 0.], 0.).is_none());
    }
}

/// One rectangle per live subscription. The Metal inline buffer stays below 4 KiB.
pub(super) const MAX_COVER: usize = graffitty_protocol::MAX_SESSION_SUBSCRIPTIONS;
const _: () = assert!(MAX_COVER == 128); // Matches the Metal and WGSL arrays.

/// `[count, alpha, 0, 0]`, then each covered rectangle on the layer in
/// device pixels, `[x0, y0, x1, y1]`.
#[cfg(not(windows_dx11))]
pub(super) type CoverUniform = [[f32; 4]; 1 + MAX_COVER];

/// The panes a fading tab layer paints over its graph, in the canvas's
/// logical coordinates, and the share of stroke alpha kept under them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cover {
    rects: Vec<[f32; 4]>,
    alpha: f32,
}

impl Default for Cover {
    fn default() -> Self {
        Self { rects: Vec::new(), alpha: 1. }
    }
}

impl Cover {
    /// Panes at `rects` (`[x, y, w, h]`) with fill coverage `fill`, fading
    /// with their graph at `opacity`. Each paints on its own, so a wire under
    /// a pane would show `1 - opacity * fill` of itself instead of the `1 -
    /// fill` it shows at rest and when the layer fades as one image. The
    /// strokes under them keep [`under_pane_alpha`] to show that.
    pub(crate) fn under_panes(opacity: f32, fill: f32, rects: impl IntoIterator<Item = [f32; 4]>) -> Self {
        let alpha = under_pane_alpha(opacity, fill);
        if alpha >= 1. {
            return Self::default();
        }
        let rects = rects.into_iter().filter(|r| r[2] > 0. && r[3] > 0.).take(MAX_COVER).collect();
        Self { rects, alpha }
    }

    pub(super) fn rectangles(&self) -> &[[f32; 4]] { &self.rects }

    pub(super) fn stroke_alpha(&self) -> f32 { self.alpha }

    /// Blend across a marker's footprint so it doesn't flash when its centre
    /// crosses a pane edge. Coordinates are local to the graph canvas.
    pub(super) fn marker_alpha(&self, x: f32, y: f32, radius: f32) -> f32 {
        if self.rects.is_empty() {
            return 1.;
        }
        let coverage = graffitty_scene_core::graph_geometry::marker_coverage(x, y, radius, &self.rects);
        1. - coverage * (1. - self.alpha)
    }

    /// The shader uniform for a canvas at `canvas` drawn on a layer at
    /// `layer` (window logical points) with `backing`.
    #[cfg(not(windows_dx11))]
    pub(super) fn uniform(&self, canvas: [f32; 2], layer: [f32; 2], backing: f32) -> CoverUniform {
        let mut out = [[0.; 4]; 1 + MAX_COVER];
        out[0] = [self.rects.len() as f32, self.alpha, 0., 0.];
        for (slot, [x, y, w, h]) in out[1..].iter_mut().zip(&self.rects) {
            let x0 = (canvas[0] + x - layer[0]) * backing;
            let y0 = (canvas[1] + y - layer[1]) * backing;
            *slot = [x0, y0, x0 + w * backing, y0 + h * backing];
        }
        out
    }
}

/// The share of a wire's alpha to keep under a pane whose fill covers
/// `fill`, both fading at `opacity`: painted separately, the wire then
/// shows `(1 - fill) * opacity` there, as in one image faded at `opacity`.
pub(crate) fn under_pane_alpha(opacity: f32, fill: f32) -> f32 {
    let (opacity, fill) = (opacity.clamp(0., 1.), fill.clamp(0., 1.));
    let shown = 1. - opacity * fill;
    if opacity >= 1. || shown <= 0. { 1. } else { ((1. - fill) / shown).clamp(0., 1.) }
}

#[cfg(wgpu_renderer)]
/// The shader's `Camera`: the camera, then the cover.
pub(super) fn uniform(camera: &Camera, cover: &CoverUniform) -> [f32; 8 + 4 * (1 + MAX_COVER)] {
    let mut out = [0.; 8 + 4 * (1 + MAX_COVER)];
    out[..8].copy_from_slice(camera.as_flattened());
    out[8..].copy_from_slice(cover.as_flattened());
    out
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    #[test]
    fn markers_fade_across_pane_edges_without_a_step() {
        let cover = Cover::under_panes(0.5, 0.85, [[10., 20., 30., 40.]]);
        assert_eq!(cover.marker_alpha(5., 30., 5.), 1.);
        let inside = cover.marker_alpha(15., 30., 5.);
        assert!((inside - cover.alpha).abs() < 1e-6);
        assert!((cover.marker_alpha(10., 30., 5.) - (1. + inside) / 2.).abs() < 1e-6);
        assert_eq!(Cover::default().marker_alpha(15., 30., 5.), 1.);
    }

    #[test]
    fn a_marker_does_not_brighten_at_a_seam_between_panes() {
        let cover = Cover::under_panes(0.5, 0.85, [
            [0., 0., 20., 20.], [20., 0., 20., 20.],
        ]);
        for step in -20..=20 {
            let x = 20. + step as f32 * 0.25;
            let alpha = cover.marker_alpha(x, 10., 5.);
            assert!((alpha - cover.alpha).abs() < 1e-6, "x={x}, alpha={alpha}");
        }
    }

    /// Source-over: `top` (straight color, alpha) over an opaque `under`.
    fn over(top: (f32, f32), under: f32) -> f32 {
        top.0 * top.1 + under * (1. - top.1)
    }

    #[test]
    fn a_wire_under_a_fading_pane_shows_as_much_as_in_one_faded_image() {
        let (world, wire, pane) = (0.1, 0.9, 0.2);
        for fill in [0.5_f32, 0.85, 1.] {
            for step in 0..=10 {
                let opacity = step as f32 / 10.;
                // Graffitty: the pane over its opaque wire inside the layer,
                // the layer faded as one.
                let grouped = over((pane * fill + wire * (1. - fill), opacity), world);
                // GPUI: the wire at opacity * k, then the pane fill at opacity * fill.
                let k = under_pane_alpha(opacity, fill);
                let separate = over((pane, opacity * fill), over((wire, opacity * k), world));
                assert!((grouped - separate).abs() < 1e-5, "fill {fill} opacity {opacity}: {grouped} vs {separate}");
            }
        }
        // At rest nothing changes, and an opaque pane hides its wires while fading.
        assert_eq!(under_pane_alpha(1., 0.85), 1.);
        assert_eq!(under_pane_alpha(1., 1.), 1.);
        assert_eq!(under_pane_alpha(0.5, 1.), 0.);
    }

    #[test]
    fn covered_panes_become_device_rectangles_on_the_layer() {
        assert_eq!(Cover::under_panes(1., 0.85, [[0., 0., 10., 10.]]), Cover::default());
        let cover = Cover::under_panes(0.5, 0.85, [[10., 20., 30., 40.], [0., 0., 0., 5.]]);
        assert_eq!(cover.rects, [[10., 20., 30., 40.]], "empty panes cover nothing");
        #[cfg(not(windows_dx11))]
        {
            let uniform = cover.uniform([5., 6.], [4.5, 6.], 2.);
            assert_eq!(uniform[0], [1., under_pane_alpha(0.5, 0.85), 0., 0.]);
            assert_eq!(uniform[1], [21., 40., 81., 120.]);
            assert_eq!(uniform[2], [0.; 4]);
        }
        let many = Cover::under_panes(0.5, 0.85, (0..MAX_COVER + 1).map(|i| [i as f32, 0., 1., 1.]));
        assert_eq!(many.rects.len(), MAX_COVER);
    }
}

pub(super) fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    strokes: &[Stroke],
    origin: [f32; 2],
    zoom: f32,
    cover: &Cover,
) -> bool {
    if strokes.is_empty() {
        return false;
    }
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 0. || h <= 0. {
        return false;
    }
    #[cfg(windows_dx11)]
    {
        // DirectX 11 draws in GPUI's own stroke layer, which has no cover.
        let _ = cover;
        window.paint_graph_strokes(
            bounds,
            super::STROKE_GROUP,
            gpui::GraphStrokeLayer {
                records: strokes.to_vec(),
                origin,
                zoom,
                backing: window.scale_factor(),
            },
        );
        true
    }
    #[cfg(not(windows_dx11))]
    {
        // On the window's device pixels, as GPUI's own paths (`layer_camera`).
        let backing = window.scale_factor();
        let Some((layer, camera)) = layer_camera(bounds, backing, origin, zoom) else {
            return false;
        };
        let corner = |p: gpui::Point<Pixels>| [f32::from(p.x), f32::from(p.y)];
        let cover = cover.uniform(corner(bounds.origin), corner(layer.origin), backing);
        #[cfg(native_metal)]
        return crate::gpu_canvas::generate(window, layer, |source, commands| {
            backend::draw(source, commands, strokes, &camera, &cover).map(|(_, layer)| layer.with_snapshot_group(super::STROKE_GROUP))
        });
        #[cfg(not(native_metal))]
        crate::gpu_canvas::generate(window, layer, |commands| {
            backend::draw(commands, strokes, &camera, &cover).map(|layer| layer.with_snapshot_group(super::STROKE_GROUP))
        })
    }
}

#[cfg(any(native_metal, all(wgpu_renderer, test)))]
fn size(camera: &Camera) -> [u32; 2] {
    [camera[0][2], camera[0][3]].map(|n| (n * camera[1][1]).round().max(1.) as u32)
}

#[cfg(native_metal)]
mod backend {
    use super::*;
    use metal::*;

    struct State {
        device: u64,
        format: MTLPixelFormat,
        pipeline: RenderPipelineState,
        previous: Vec<Stroke>,
        buffer: Option<Buffer>,
        outputs: Vec<(Texture, gpui::LayerTexture)>,
    }

    fn build(device: &DeviceRef, format: MTLPixelFormat) -> Result<State, String> {
        let lib =
            device.new_library_with_source(include_str!("stroke.metal"), &CompileOptions::new())?;
        let desc = RenderPipelineDescriptor::new();
        desc.set_vertex_function(Some(lib.get_function("strokes", None)?.as_ref()));
        desc.set_fragment_function(Some(lib.get_function("ink", None)?.as_ref()));
        let color = desc.color_attachments().object_at(0).unwrap();
        color.set_pixel_format(format);
        color.set_blending_enabled(true);
        color.set_source_rgb_blend_factor(MTLBlendFactor::One);
        color.set_source_alpha_blend_factor(MTLBlendFactor::One);
        color.set_destination_rgb_blend_factor(MTLBlendFactor::OneMinusSourceAlpha);
        color.set_destination_alpha_blend_factor(MTLBlendFactor::OneMinusSourceAlpha);
        Ok(State {
            device: device.registry_id(),
            format,
            pipeline: device.new_render_pipeline_state(&desc)?,
            previous: vec![],
            buffer: None,
            outputs: Vec::new(),
        })
    }

    pub(super) fn draw(
        src: &TextureRef,
        cmd: &CommandBufferRef,
        strokes: &[Stroke],
        camera: &Camera,
        cover: &CoverUniform,
    ) -> Option<(Texture, gpui::LayerTexture)> {
        thread_local! { static STATE: RefCell<Option<State>> = const {RefCell::new(None)}; }
        let device = src.device();
        let format = src.pixel_format();
        STATE.with_borrow_mut(|slot| {
            let state = match slot {
                Some(s) if s.device == device.registry_id() && s.format == format => s,
                other => other.insert(
                    build(device, format)
                        .inspect_err(|e| eprintln!("Graph shader: {e}"))
                        .ok()?,
                ),
            };
            if state.previous != strokes {
                state.previous.clear();
                state.previous.extend_from_slice(strokes);
                state.buffer = Some(device.new_buffer_with_data(
                    strokes.as_ptr().cast(),
                    std::mem::size_of_val(strokes) as u64,
                    MTLResourceOptions::StorageModeShared,
                ));
            }
            let [w, h] = size(camera);
            state
                .outputs
                .retain(|(t, _)| t.width() == w as u64 && t.height() == h as u64);
            let (out, layer) = if let Some(pair) = state.outputs.iter().find(|(_, l)| l.is_unique())
            {
                pair.clone()
            } else {
                let desc = TextureDescriptor::new();
                desc.set_pixel_format(format);
                desc.set_width(w.into());
                desc.set_height(h.into());
                desc.set_storage_mode(MTLStorageMode::Private);
                desc.set_usage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
                let texture = device.new_texture(&desc);
                let pair = (texture.clone(), crate::objc2_bridge::layer(texture));
                if state.outputs.len() < 3 {
                    state.outputs.push(pair.clone());
                }
                pair
            };
            let pass = RenderPassDescriptor::new();
            let color = pass.color_attachments().object_at(0).unwrap();
            color.set_texture(Some(&out));
            color.set_load_action(MTLLoadAction::Clear);
            color.set_store_action(MTLStoreAction::Store);
            color.set_clear_color(MTLClearColor::new(0., 0., 0., 0.));
            let enc = cmd.new_render_command_encoder(&pass);
            enc.set_render_pipeline_state(&state.pipeline);
            enc.set_vertex_buffer(0, state.buffer.as_deref(), 0);
            enc.set_vertex_bytes(
                1,
                std::mem::size_of_val(camera) as u64,
                camera.as_ptr().cast(),
            );
            enc.set_fragment_bytes(0, std::mem::size_of_val(cover) as u64, cover.as_ptr().cast());
            let split = strokes.partition_point(|r| r[3][3] >= 0.);
            for (vertices, range) in [(62, 0..split), (4, split..strokes.len())] {
                if range.is_empty() {
                    continue;
                }
                enc.set_vertex_buffer_offset(
                    0,
                    (range.start * std::mem::size_of::<Stroke>()) as u64,
                );
                enc.draw_primitives_instanced(
                    MTLPrimitiveType::TriangleStrip,
                    0,
                    vertices,
                    range.len() as u64,
                );
            }
            enc.end_encoding();
            Some((out, layer))
        })
    }

    #[test]
    fn rendered_patterns_keep_gaps_and_reuse_released_targets() {
        use graffitty_scene_core::{glam::Vec2, wire_gpu};
        let Some(device) = Device::system_default() else {
            return;
        };
        let queue = device.new_command_queue();
        let desc = TextureDescriptor::new();
        desc.set_pixel_format(MTLPixelFormat::BGRA8Unorm);
        desc.set_width(128);
        desc.set_height(64);
        desc.set_storage_mode(MTLStorageMode::Shared);
        let target = device.new_texture(&desc);
        let mut strokes = Vec::new();
        for pattern in 0..3 {
            let y = 16. + 16. * pattern as f32;
            strokes.extend(wire_gpu::pack(
                &[Vec2::new(0., y), Vec2::new(128., y)],
                Some(graffitty_scene_core::graph_geometry::arrival_controls(
                    Vec2::new(0., y),
                    Vec2::new(128., y),
                )),
                [1., 0., 0., 1.],
                1.5,
                pattern,
            ));
        }
        let mut held = None;
        let mut first: Option<Texture> = None;
        for zoom in [1., 0.5, 0.25] {
            let cmd = queue.new_command_buffer();
            let (output, _layer) = draw(
                &target,
                cmd,
                &strokes,
                &[[0., 0., 128., 64.], [zoom, 1., 0., 0.]],
                &Cover::default().uniform([0.; 2], [0.; 2], 1.),
            )
            .unwrap();
            if let Some(texture) = first.as_ref() {
                let reused = std::ptr::eq::<TextureRef>(&**texture, &*output);
                assert_eq!(reused, held.is_none());
                held = None;
            } else {
                first = Some(output.clone());
                held = Some(_layer);
            }
            let blit = cmd.new_blit_command_encoder();
            let origin = MTLOrigin { x: 0, y: 0, z: 0 };
            blit.copy_from_texture(
                &output,
                0,
                0,
                origin,
                MTLSize {
                    width: 128,
                    height: 64,
                    depth: 1,
                },
                &target,
                0,
                0,
                origin,
            );
            blit.end_encoding();
            cmd.commit();
            cmd.wait_until_completed();
            let mut bytes = vec![0_u8; 128 * 64 * 4];
            target.get_bytes(
                bytes.as_mut_ptr().cast(),
                512,
                MTLRegion::new_2d(0, 0, 128, 64),
                0,
            );
            let red =
                |x: f32, y: f32| bytes[4 * ((y * zoom) as usize * 128 + (x * zoom) as usize) + 2];
            assert!(red(12., 16.) > 128);
            let stride = if zoom < 0.5 { 2. } else { 1. };
            assert!(red(4. * stride, 32.) > 128 && red(12. * stride, 32.) < 64);
            assert!(red(14. * stride, 48.) > 128 && red(10. * stride, 48.) < 64);
        }
    }

    #[test]
    fn large_mixed_batch_zoom_sweep_keeps_dashes_and_quarter_zoom_dots_distinct() {
        use graffitty_scene_core::{glam::Vec2, graph_geometry, wire_gpu};
        let Some(device) = Device::system_default() else {
            return;
        };
        let queue = device.new_command_queue();
        let desc = TextureDescriptor::new();
        desc.set_pixel_format(MTLPixelFormat::BGRA8Unorm);
        desc.set_width(640);
        desc.set_height(480);
        desc.set_storage_mode(MTLStorageMode::Shared);
        let target = device.new_texture(&desc);

        const N: usize = 1000;
        let mut strokes = Vec::with_capacity(N);
        for i in 0..N {
            let a = Vec2::new(20., if i == 0 { 60. } else if i == 2 { 100. } else { 250. });
            let b = Vec2::new(610., if i == 0 { 60. } else if i == 2 { 100. } else { 150. + i as f32 * 270. / N as f32 });
            let curve = graph_geometry::arrival_controls(a, b);
            let pattern = [1u8, 0, 2][i % 3];
            strokes.extend(wire_gpu::pack(&[a, b], Some(curve), [1., 0., 0., 1.], 1.5, pattern));
        }
        strokes.sort_by_key(|s| s[3][3] < 0.);
        let split = strokes.partition_point(|r| r[3][3] >= 0.);
        assert!(split > 0 && split < strokes.len(), "expected mixed curve and 4-vertex straight strips");

        let cover = Cover::default().uniform([0.; 2], [0.; 2], 1.);
        let readback = |zoom: f32| -> (Texture, Vec<u8>) {
            let cmd = queue.new_command_buffer();
            let (output, _layer) = draw(&target, cmd, &strokes, &[[0., 0., 640., 480.], [zoom, 1., 0., 0.]], &cover).unwrap();
            let blit = cmd.new_blit_command_encoder();
            let origin = MTLOrigin { x: 0, y: 0, z: 0 };
            blit.copy_from_texture(
                &output,
                0,
                0,
                origin,
                MTLSize { width: 640, height: 480, depth: 1 },
                &target,
                0,
                0,
                origin,
            );
            blit.end_encoding();
            cmd.commit();
            cmd.wait_until_completed();
            let mut bytes = vec![0_u8; 640 * 480 * 4];
            target.get_bytes(bytes.as_mut_ptr().cast(), 640 * 4, MTLRegion::new_2d(0, 0, 640, 480), 0);
            (output, bytes)
        };

        let (first_output, full) = readback(1.0);
        let red = |bytes: &[u8], x: usize, y: usize| bytes[(y * 640 + x) * 4 + 2];
        assert!(
            red(&full, 27, 60) >= 153 && red(&full, 32, 60) <= 128,
            "first dash must end 10px from source: x27={} x32={}",
            red(&full, 27, 60),
            red(&full, 32, 60),
        );
        let dash_pixels = (0..640).filter(|&x| red(&full, x, 60) > 153).count();
        assert!((300..=430).contains(&dash_pixels), "expected visible dashes across row, got {dash_pixels}");

        for i in 0..40 {
            let z = 1.0 - i as f32 * 0.01;
            let cmd = queue.new_command_buffer();
            let (output, _layer) = draw(&target, cmd, &strokes, &[[0., 0., 640., 480.], [z, 1., 0., 0.]], &cover).unwrap();
            assert!(
                std::ptr::eq::<TextureRef>(&*first_output, &*output),
                "zoom step {i} (z={z}) should reuse the released target texture",
            );
            cmd.commit();
            cmd.wait_until_completed();
        }

        let (_, quarter) = readback(0.25);
        let dots = (5..152).filter(|&x| red(&quarter, x, 25) > 128).count();
        assert!((40..=110).contains(&dots), "expected distinct dots at quarter zoom, got {dots}");
    }
}

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) use backend::sweep_targets;

#[cfg(wgpu_renderer)]
mod backend {
    use super::*;
    use gpui_wgpu::{LayerCommands, wgpu};
    use wgpu::util::DeviceExt;

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn sweep_targets(now: std::time::Instant) -> bool {
        crate::layer_pass_wgpu::sweep_state(&STATE, |state| state.pool.sweep(now))
    }

    struct State {
        device: wgpu::Device,
        format: wgpu::TextureFormat,
        pipeline: wgpu::RenderPipeline,
        previous: Vec<Stroke>,
        buffer: Option<wgpu::Buffer>,
        pool: crate::layer_pass_wgpu::Pool,
    }

    fn build(device: &wgpu::Device, format: wgpu::TextureFormat) -> State {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("graph strokes"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("cover.wgsl"), include_str!("stroke.wgsl")).into()),
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
        ];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("graph strokes"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("strokes"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Stroke>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("ink"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
        State {
            device: device.clone(),
            format,
            pipeline,
            previous: vec![],
            buffer: None,
            pool: crate::layer_pass_wgpu::Pool::new(),
        }
    }

    fn bytes(values: &[f32]) -> &[u8] {
        // SAFETY: f32 slices are contiguous and contain no padding.
        unsafe { std::slice::from_raw_parts(values.as_ptr().cast(), std::mem::size_of_val(values)) }
    }

    fn checked_extent(device: &wgpu::Device, strokes: &[Stroke], camera: &Camera) -> Option<[u32; 2]> {
        let limits = device.limits();
        let extent = crate::layer_pass_wgpu::bounded_extent(
            [camera[0][2], camera[0][3]],
            camera[1][1],
            limits.max_texture_dimension_2d,
        )?;
        let vertex_bytes = std::mem::size_of_val(strokes) as u64;
        (vertex_bytes > 0 && vertex_bytes <= limits.max_buffer_size).then_some(extent)
    }

    pub(super) fn draw(
        cmd: &LayerCommands,
        strokes: &[Stroke],
        camera: &Camera,
        cover: &CoverUniform,
    ) -> Option<gpui::LayerTexture> {
        STATE.with_borrow_mut(|slot| {
            let out = encode(slot, cmd.device(), cmd.target_format, strokes, camera, cover, |work| {
                cmd.queue().submit([work]);
            })?;
            Some(cmd.shared_layer(out))
        })
    }

    /// The links pass. Declines before any GPU work when the canvas or the
    /// vertex data exceeds the device limits, so the caller paints CPU wires.
    fn encode(
        slot: &mut Option<State>,
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        strokes: &[Stroke],
        camera: &Camera,
        cover: &CoverUniform,
        submit: impl FnOnce(wgpu::CommandBuffer),
    ) -> Option<std::rc::Rc<wgpu::Texture>> {
        let extent = checked_extent(device, strokes, camera)?;
        let state = match slot {
            Some(s) if s.device == *device && s.format == format => s,
            other => other.insert(build(device, format)),
        };
        if state.previous != strokes {
            state.previous.clear();
            state.previous.extend_from_slice(strokes);
            state.buffer = Some(
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("graph curves"),
                    contents: bytes(strokes.as_flattened().as_flattened()),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
            );
        }
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("graph camera"),
            contents: bytes(&uniform(camera, cover)),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &state.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let (out, view) = state.pool.output(device, format, extent);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("graph links"),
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
            pass.set_pipeline(&state.pipeline);
            pass.set_bind_group(0, &group, &[]);
            let buffer = state.buffer.as_ref()?;
            let split = strokes.partition_point(|r| r[3][3] >= 0.);
            if split > 0 {
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..62, 0..split as u32);
            }
            if split < strokes.len() {
                // Offset the vertex buffer so first_instance stays 0 on GLES 3.0 / mobile.
                let offset = (split * std::mem::size_of::<Stroke>()) as u64;
                pass.set_vertex_buffer(0, buffer.slice(offset..));
                pass.draw(0..4, 0..(strokes.len() - split) as u32);
            }
        }
        submit(encoder.finish());
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use graffitty_scene_core::{glam::Vec2, graph_geometry, wire_gpu};

        fn render_rgba(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            state: &State,
            strokes: &[Stroke],
            camera: &Camera,
        ) -> Vec<u8> {
            render_covered(device, queue, state, strokes, camera, &Cover::default().uniform([0.; 2], [0.; 2], 1.))
        }

        fn render_covered(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            state: &State,
            strokes: &[Stroke],
            camera: &Camera,
            cover: &CoverUniform,
        ) -> Vec<u8> {
            let [w, h] = size(camera);
            assert_eq!((w * 4) % 256, 0, "test texture width must be 64-px aligned for readback");
            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("stroke test target"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: state.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = target.create_view(&Default::default());
            let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytes(strokes.as_flattened().as_flattened()),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytes(&uniform(camera, cover)),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &state.pipeline.get_bind_group_layout(0),
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(w * h * 4),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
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
                pass.set_pipeline(&state.pipeline);
                pass.set_bind_group(0, &group, &[]);
                let split = strokes.partition_point(|r| r[3][3] >= 0.);
                if split > 0 {
                    pass.set_vertex_buffer(0, vbuf.slice(..));
                    pass.draw(0..62, 0..split as u32);
                }
                if split < strokes.len() {
                    let offset = (split * std::mem::size_of::<Stroke>()) as u64;
                    pass.set_vertex_buffer(0, vbuf.slice(offset..));
                    pass.draw(0..4, 0..(strokes.len() - split) as u32);
                }
            }
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        bytes_per_row: Some(w * 4),
                        rows_per_image: Some(h),
                        ..Default::default()
                    },
                },
                target.size(),
            );
            queue.submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let timeout = std::time::Duration::from_secs(10);
            device
                .poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(timeout) })
                .unwrap();
            rx.recv_timeout(timeout).unwrap().unwrap();
            let data = readback.slice(..).get_mapped_range().unwrap().to_vec();
            readback.unmap();
            data
        }

        #[test]
        fn wgpu_read_wires_keep_antialiased_edges_patterns_zoom_and_miter_seams() {
            let instance = gpui_wgpu::WgpuContext::instance(None);
            let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
            let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
            let state = build(&device, wgpu::TextureFormat::Rgba8Unorm);

            // 1. Horizontal Read wire (#8ecaff, dashed, width 1.5) at fractional Y
            //    under 2x Retina and 0.38 zoom: smooth AA fringes, dash/gap contrast.
            let zoom = 0.38_f32;
            let sheet_y = 20.27 / zoom;
            let read_color = [142. / 255., 202. / 255., 1., 1.];
            let read_wire = wire_gpu::pack(
                &[Vec2::new(0., sheet_y), Vec2::new(300., sheet_y)],
                Some(graph_geometry::arrival_controls(Vec2::new(0., sheet_y), Vec2::new(300., sheet_y))),
                read_color,
                1.5,
                1,
            );
            assert_eq!(read_wire.len(), 1);
            assert!(read_wire[0][3][3] < 0., "horizontal Read wire packs as a straight strip");
            let px = render_rgba(&device, &queue, &state, &read_wire, &[[0., 0., 128., 64.], [zoom, 2., 0., 0.]]);
            let at = |x: usize, y: usize| -> [u8; 4] {
                let i = (y * 256 + x) * 4;
                [px[i], px[i + 1], px[i + 2], px[i + 3]]
            };
            // Dash core at d = 10 sheet units -> x = 3.8 logical px -> 8 dp; y = 40 dp.
            assert!(at(8, 40)[2] > 220 && at(8, 40)[3] > 240, "dash core should be bright #8ecaff: {:?}", at(8, 40));
            // Gap at d = 26 sheet units -> x = 9.88 logical px -> 20 dp: dark underlay, not #8ecaff.
            assert!(at(20, 40)[2] < 80 && at(20, 40)[3] > 240, "dash gap should show dark underlay: {:?}", at(20, 40));
            // Smooth AA fringes on both sides (strictly intermediate alpha, never hard-snapped).
            let aa_rows = (32..49).filter(|&y| (16..240).contains(&at(8, y)[3])).count();
            assert!(aa_rows >= 2, "horizontal Read wire lost AA fringe (aa_rows={aa_rows})");

            // 2. Pattern parity across zoom strides (Solid, Dashed, Dotted).
            let mut patterns = Vec::new();
            for pattern in 0..3u8 {
                let y = 16. + 16. * pattern as f32;
                patterns.extend(wire_gpu::pack(
                    &[Vec2::new(0., y), Vec2::new(128., y)],
                    Some(graph_geometry::arrival_controls(Vec2::new(0., y), Vec2::new(128., y))),
                    [1., 0., 0., 1.],
                    1.5,
                    pattern,
                ));
            }
            for zoom in [1.0_f32, 0.5, 0.25] {
                let bytes = render_rgba(&device, &queue, &state, &patterns, &[[0., 0., 128., 64.], [zoom, 1., 0., 0.]]);
                let red = |x: f32, y: f32| bytes[4 * ((y * zoom) as usize * 128 + (x * zoom) as usize)];
                assert!(red(12., 16.) > 128, "solid zoom={zoom}");
                let stride = if zoom < 0.5 { 2. } else { 1. };
                assert!(red(4. * stride, 32.) > 128 && red(12. * stride, 32.) < 64, "dashed zoom={zoom}");
                assert!(red(14. * stride, 48.) > 128 && red(10. * stride, 48.) < 64, "dotted zoom={zoom}");
            }

            // 3. Thick mitered 90-degree corner + cubic curve in one draw: zero corner seam, AA preserved.
            let mut mixed = wire_gpu::pack(
                &[Vec2::new(16., 48.), Vec2::new(64., 48.), Vec2::new(64., 16.)],
                None,
                [1., 0., 0., 1.],
                2.5,
                0,
            );
            let curve = graph_geometry::arrival_controls(Vec2::new(10., 10.), Vec2::new(50., 30.));
            mixed.extend(wire_gpu::pack(
                &[],
                Some(curve),
                [0., 1., 0., 1.],
                1.5,
                0,
            ));
            mixed.sort_by_key(|s| s[3][3] < 0.);
            let bytes = render_rgba(&device, &queue, &state, &mixed, &[[0., 0., 128., 64.], [1., 2., 0., 0.]]);
            let px2 = |x: usize, y: usize| -> [u8; 4] {
                let i = (y * 256 + x) * 4;
                [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
            };
            // Miter corner at (64, 48) -> (128, 96) dp: opaque core, zero seam notch.
            assert!(px2(128, 96)[0] > 200 && px2(128, 96)[3] > 240, "miter corner seam: {:?}", px2(128, 96));
            // Smooth AA on both horizontal and vertical arms.
            let h_aa = (86..106).filter(|&y| (16..240).contains(&px2(80, y)[3])).count();
            let v_aa = (118..138).filter(|&x| (16..240).contains(&px2(x, 64)[3])).count();
            assert!(h_aa >= 2 && v_aa >= 2, "miter arms lost AA: h_aa={h_aa} v_aa={v_aa}");
            // Arrival controls are asymmetric. Sample the actual cubic at
            // vertices of the shader's 30-segment strip.
            for step in 1..30 {
                let at = graph_geometry::evaluate(curve, step as f32 / 30.) * 2.;
                let pixel = px2(at.x as usize, at.y as usize);
                assert!(pixel[1] > 150 && pixel[3] > 200, "curve gap at {at:?}: {pixel:?}");
            }
        }

        /// A canvas off the device grid (0.6, 0.75 px at 2x), with solid,
        /// dashed and dotted curves and mitered polylines, zoomed and panned:
        /// the aligned layer draws each window pixel as a canvas on the grid
        /// does. On the canvas's own grid (the old placement) every texel sat
        /// 0.6, 0.75 px off the window's pixels, for GPUI's composite to
        /// resample, so each antialiased edge moved.
        #[test]
        fn a_canvas_off_the_pixel_grid_draws_wires_on_the_window_s_pixels() {
            use gpui::{point, px, size as sized};
            let instance = gpui_wgpu::WgpuContext::instance(None);
            let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
            let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
            let state = build(&device, wgpu::TextureFormat::Rgba8Unorm);
            let colors = [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.], [1., 1., 1., 1.]];
            let mut strokes = Vec::new();
            for (i, pattern) in [0u8, 1, 2, 1].into_iter().enumerate() {
                let y = 14. + 22. * i as f32;
                let curve = graph_geometry::arrival_controls(Vec2::new(6., y), Vec2::new(150., y + 9.));
                strokes.extend(wire_gpu::pack(&[], Some(curve), colors[i], 1.5, pattern));
                let corner = [Vec2::new(10., y + 4.), Vec2::new(90., y + 4.), Vec2::new(90., y + 14.)];
                strokes.extend(wire_gpu::pack(&corner, None, colors[3 - i], 2.5, pattern));
            }
            strokes.sort_by_key(|s| s[3][3] < 0.);
            let backing = 2.;
            let off = [0.3_f32, 0.375];
            let diff = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
            for zoom in [0.38_f32, 1., 1.7] {
                for pan in [[0_f32, 0.], [3.3, -1.7]] {
                    // A 64 x 48 canvas on the grid: 128 x 96 window pixels.
                    let reference = render_rgba(&device, &queue, &state, &strokes, &[[pan[0], pan[1], 64., 48.], [zoom, backing, 0., 0.]]);
                    assert!(reference.chunks_exact(4).any(|p| p[3] > 200), "zoom {zoom} pan {pan:?} draws");
                    // The same window from a canvas off the grid: its sheet origin moves with it.
                    let canvas = Bounds::new(point(px(off[0]), px(off[1])), sized(px(64. - off[0]), px(48. - off[1])));
                    let origin = [pan[0] + off[0] / zoom, pan[1] + off[1] / zoom];
                    let (layer, camera) = super::super::layer_camera(canvas, backing, origin, zoom).unwrap();
                    assert_eq!(layer, Bounds::new(point(px(0.), px(0.)), sized(px(64.), px(48.))));
                    let aligned = render_rgba(&device, &queue, &state, &strokes, &camera);
                    assert!(diff(&reference, &aligned) <= 2, "zoom {zoom} pan {pan:?}: {}", diff(&reference, &aligned));
                    let own_grid = render_rgba(&device, &queue, &state, &strokes, &[[origin[0], origin[1], 64., 48.], [zoom, backing, 0., 0.]]);
                    assert!(diff(&reference, &own_grid) > 32, "zoom {zoom} pan {pan:?}: the old placement shifts edges");
                }
            }
        }

        #[test]
        fn low_texture_cap_rejects_oversized_canvas_and_matches_cpu_pattern_fallback() {
            let instance = gpui_wgpu::WgpuContext::instance(None);
            let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
            let mut limits = wgpu::Limits::downlevel_defaults()
                .using_resolution(adapter.limits())
                .using_alignment(adapter.limits());
            let cap = 256u32.min(adapter.limits().max_texture_dimension_2d);
            limits.max_texture_dimension_2d = cap;
            let (device, queue) = gpui::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("stroke_low_cap_test"),
                required_limits: limits,
                ..Default::default()
            }))
            .unwrap();

            let mut patterns = Vec::new();
            for pattern in 0..3u8 {
                let y = 16. + 16. * pattern as f32;
                patterns.extend(wire_gpu::pack(
                    &[Vec2::new(0., y), Vec2::new(128., y)],
                    Some(graph_geometry::arrival_controls(Vec2::new(0., y), Vec2::new(128., y))),
                    [1., 0., 0., 1.],
                    1.5,
                    pattern,
                ));
            }

            // Boundary checks against the forced device cap (no hard-coded 4096).
            let half = (cap / 2) as f32;
            assert_eq!(checked_extent(&device, &patterns, &[[0., 0., half, 64.], [1., 2., 0., 0.]]), Some([cap, 128]));
            assert_eq!(checked_extent(&device, &patterns, &[[0., 0., half + 1., 64.], [1., 2., 0., 0.]]), None);
            assert_eq!(checked_extent(&device, &patterns, &[[0., 0., 64., half + 1.], [1., 2., 0., 0.]]), None);
            // Fractional logical width rounding across `cap` at 3x.
            let over_3x = (cap as f32 + 0.5) / 3.;
            let fit_3x = (cap as f32 - 0.1) / 3.;
            assert_eq!(checked_extent(&device, &patterns, &[[0., 0., fit_3x, 64.], [1., 3., 0., 0.]]), Some([cap, 192]));
            assert_eq!(checked_extent(&device, &patterns, &[[0., 0., over_3x, 64.], [1., 3., 0., 0.]]), None);

            // The production pass (`draw` minus the LayerCommands wrapper) declines
            // past the cap before any GPU work, so `gpu_canvas::generate` returns
            // false and `paint_routes` paints every ordinary wire on the CPU.
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let over = [[0., 0., half + 1., 64.], [1., 2., 0., 0.]];
            let fit = [[0., 0., half, 64.], [1., 2., 0., 0.]];
            let mut slot = None;
            let mut submits = 0;
            let cover = Cover::default().uniform([0.; 2], [0.; 2], 1.);
            assert!(encode(&mut slot, &device, format, &patterns, &over, &cover, |_| submits += 1).is_none());
            assert_eq!(submits, 0, "a declined pass must not submit GPU work");
            let out = encode(&mut slot, &device, format, &patterns, &fit, &cover, |work| {
                queue.submit([work]);
                submits += 1;
            })
            .expect("a canvas at the cap draws on the GPU");
            assert_eq!((submits, [out.width(), out.height()]), (1, [cap, 128]));
            // The retained thread-local state does not bypass the check.
            assert!(encode(&mut slot, &device, format, &patterns, &over, &cover, |_| submits += 1).is_none());
            assert_eq!(submits, 1);

            // Within the forced cap, GPU solid, dashed and paused (dotted) strokes align with
            // the CPU fallback geometry (`diagram.rs::paint_wire`: full span, 10/6 dashes, 7pt dots).
            let state = build(&device, wgpu::TextureFormat::Rgba8Unorm);
            let bytes = render_rgba(&device, &queue, &state, &patterns, &[[0., 0., 128., 64.], [1., 1., 0., 0.]]);
            let px = |x: usize, y: usize| -> [u8; 4] {
                let i = (y * 128 + x) * 4;
                [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
            };

            // Solid (y = 16): lit across interior.
            for x in [8, 32, 64, 96, 120] {
                assert!(px(x, 16)[0] > 128 && px(x, 16)[3] > 200, "solid x={x}: {:?}", px(x, 16));
            }
            // Dashed (y = 32): matches `graph_geometry::dashed_segments(..., 10, 6)`.
            let dashes = graph_geometry::dashed_segments(&[Vec2::new(0., 32.), Vec2::new(128., 32.)], 10., 6.);
            assert!(dashes.len() >= 4);
            for pair in dashes.chunks_exact(2).take(4) {
                let mid = ((pair[0].x + pair[1].x) * 0.5) as usize;
                assert!(px(mid, 32)[0] > 128 && px(mid, 32)[3] > 200, "dash mid x={mid}: {:?}", px(mid, 32));
            }
            for win in dashes.chunks_exact(2).collect::<Vec<_>>().windows(2).take(3) {
                let gap = ((win[0][1].x + win[1][0].x) * 0.5) as usize;
                assert!(px(gap, 32)[0] < 64 && px(gap, 32)[3] > 200, "dash gap x={gap}: {:?}", px(gap, 32));
            }
            // Paused/dotted (y = 48): matches `diagram.rs::paint_wire` 7pt dot spacing.
            for step in 1..=6usize {
                let dot_x = step * 7;
                let gap_x = dot_x - 4;
                assert!(px(dot_x, 48)[0] > 128 && px(dot_x, 48)[3] > 160, "paused dot x={dot_x}: {:?}", px(dot_x, 48));
                assert!(px(gap_x, 48)[0] < 64 && px(gap_x, 48)[3] < 64, "paused gap x={gap_x}: {:?}", px(gap_x, 48));
            }
        }

        #[test]
        fn gles_downlevel_trimmed_mixed_curve_and_straight_strokes_draw_from_output() {
            use graffitty_scene_core::graph_reveal;
            let instance = gpui_wgpu::WgpuContext::instance(None);
            let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
            let limits = wgpu::Limits::downlevel_webgl2_defaults()
                .using_resolution(adapter.limits())
                .using_alignment(adapter.limits());
            let (device, queue) = gpui::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("stroke_gles_reveal_test"),
                required_limits: limits,
                ..Default::default()
            }))
            .unwrap();
            let state = build(&device, wgpu::TextureFormat::Rgba8Unorm);

            // One cubic curve (y: 12 -> 24) + one straight horizontal strip (y = 48):
            // tests both buffer-sliced second draw (first_instance == 0) and reveal trimming.
            let curve = graph_geometry::arrival_controls(Vec2::new(8., 12.), Vec2::new(120., 24.));
            let mut full = wire_gpu::pack(&[], Some(curve), [0., 1., 0., 1.], 2.0, 0);
            full.extend(wire_gpu::pack(&[Vec2::new(8., 48.), Vec2::new(120., 48.)], None, [1., 0., 0., 1.], 2.0, 0));
            full.sort_by_key(|s| s[3][3] < 0.);

            let mut half = Vec::new();
            graph_reveal::strokes(&full, 0.5, &mut half);
            assert_eq!(half.len(), 2);
            let bytes = render_rgba(&device, &queue, &state, &half, &[[0., 0., 128., 64.], [1., 1., 0., 0.]]);
            let px = |x: usize, y: usize| -> [u8; 4] {
                let i = (y * 128 + x) * 4;
                [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
            };
            // Straight strip at y = 48 spans x = 8..120; at connected = 0.5 it covers x = 8..64 only.
            assert!(px(32, 48)[0] > 180 && px(32, 48)[3] > 200, "output half of straight strip must draw: {:?}", px(32, 48));
            assert!(px(96, 48)[3] < 16, "input half of straight strip must stay clipped: {:?}", px(96, 48));
            // Cubic curve start (near output) draws; end (near input) stays clipped.
            let near_out = graph_geometry::evaluate(curve, 0.15);
            let near_in = graph_geometry::evaluate(curve, 0.85);
            assert!(px(near_out.x as usize, near_out.y as usize)[1] > 150, "output half of curve must draw");
            assert!(px(near_in.x as usize, near_in.y as usize)[3] < 16, "input half of curve must stay clipped");
        }

        #[test]
        fn a_covered_pane_keeps_only_its_share_of_the_wire_beneath_it() {
            let instance = gpui_wgpu::WgpuContext::instance(None);
            let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
            let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
            let state = build(&device, wgpu::TextureFormat::Rgba8Unorm);
            let wire = wire_gpu::pack(&[Vec2::new(0., 32.), Vec2::new(128., 32.)], None, [1., 0., 0., 1.], 1.5, 0);
            let camera = [[0., 0., 128., 64.], [1., 1., 0., 0.]];
            // A pane over the right half, fading in at 0.5 with an 0.85 fill.
            // Only the last pane intersects the wire.
            let panes = (0..MAX_COVER - 1)
                .map(|i| [i as f32, 0., 1., 10.])
                .chain([[64., 0., 64., 64.]]);
            let cover = Cover::under_panes(0.5, 0.85, panes);
            let bytes = render_covered(&device, &queue, &state, &wire, &camera, &cover.uniform([0.; 2], [0.; 2], 1.));
            let alpha = |x: usize| f32::from(bytes[(32 * 128 + x) * 4 + 3]) / 255.;
            let k = under_pane_alpha(0.5, 0.85);
            assert!(alpha(32) > 0.95, "an uncovered wire keeps its alpha: {}", alpha(32));
            assert!((alpha(96) - k).abs() < 0.02, "a covered wire keeps {k}: {}", alpha(96));
        }

        /// Against the production `encode()` pass: 1000 mixed curve + 4-vertex
        /// straight strokes upload their GPU vertex buffer once, reuse that
        /// exact buffer across 40 zoom steps and quarter zoom (0 re-uploads),
        /// re-upload when strokes mutate, and keep full-row dash coverage at
        /// 1.0x and distinct dots across x in 5..152 at 0.25x.
        #[test]
        fn zoom_sweep_reuses_uploaded_stroke_buffer_and_keeps_quarter_zoom_dots_distinct() {
            let instance = gpui_wgpu::WgpuContext::instance(None);
            let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
            let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
            let format = wgpu::TextureFormat::Rgba8Unorm;

            const N: usize = 1000;
            let mut strokes = Vec::with_capacity(N);
            for i in 0..N {
                let a = Vec2::new(20., if i == 0 { 60. } else if i == 2 { 100. } else { 250. });
                let b = Vec2::new(610., if i == 0 { 60. } else if i == 2 { 100. } else { 150. + i as f32 * 270. / N as f32 });
                let curve = graph_geometry::arrival_controls(a, b);
                let pattern = [1u8, 0, 2][i % 3];
                strokes.extend(wire_gpu::pack(&[a, b], Some(curve), [1., 0., 0., 1.], 1.5, pattern));
            }
            strokes.sort_by_key(|s| s[3][3] < 0.);
            let split = strokes.partition_point(|r| r[3][3] >= 0.);
            assert!(
                split > 0 && split < strokes.len(),
                "expected mixed curve and 4-vertex straight strips: split={split} total={}",
                strokes.len(),
            );

            // Production `encode` path: 1 initial upload, 0 vertex buffer re-uploads across 40 zoom steps + 0.25x.
            let mut slot = None;
            let cover = Cover::default().uniform([0.; 2], [0.; 2], 1.);
            let mut submits = 0usize;
            let camera_at = |zoom: f32| [[0., 0., 640., 480.], [zoom, 1., 0., 0.]];
            encode(&mut slot, &device, format, &strokes, &camera_at(1.0), &cover, |work| {
                queue.submit([work]);
                submits += 1;
            })
            .expect("1000-wire batch encodes at 1.0x");
            let first_buffer = slot
                .as_ref()
                .and_then(|s| s.buffer.clone())
                .expect("initial encode must upload vertex buffer");

            for i in 0..40 {
                let z = 1.0 - i as f32 * 0.01;
                encode(&mut slot, &device, format, &strokes, &camera_at(z), &cover, |work| {
                    queue.submit([work]);
                    submits += 1;
                })
                .expect("zoom sweep encodes");
                assert_eq!(
                    slot.as_ref().and_then(|s| s.buffer.as_ref()),
                    Some(&first_buffer),
                    "zoom step {i} (z={z}) must reuse uploaded vertex buffer without re-upload",
                );
            }
            encode(&mut slot, &device, format, &strokes, &camera_at(0.25), &cover, |work| {
                queue.submit([work]);
                submits += 1;
            })
            .expect("quarter-zoom pass encodes");
            assert_eq!(
                slot.as_ref().and_then(|s| s.buffer.as_ref()),
                Some(&first_buffer),
                "quarter zoom must reuse uploaded vertex buffer",
            );
            assert_eq!(submits, 42);

            // Negative control: mutating one stroke must upload a new vertex buffer.
            let mut mutated = strokes.clone();
            mutated[0][2][1] = 0.5;
            encode(&mut slot, &device, format, &mutated, &camera_at(0.25), &cover, |work| {
                queue.submit([work]);
                submits += 1;
            })
            .expect("mutated stroke batch encodes");
            assert_ne!(
                slot.as_ref().and_then(|s| s.buffer.as_ref()),
                Some(&first_buffer),
                "changing stroke data must replace the uploaded vertex buffer",
            );

            // Full 1000-wire pixel readback at 1.0x (dashes on y=60) and 0.25x (distinct dots on y=25).
            let state = build(&device, format);
            let full = render_rgba(&device, &queue, &state, &strokes, &camera_at(1.0));
            let red = |bytes: &[u8], x: usize, y: usize| bytes[(y * 640 + x) * 4];
            assert!(
                red(&full, 27, 60) >= 153 && red(&full, 32, 60) <= 128,
                "first dash must end 10px from source: x27={} x32={}",
                red(&full, 27, 60),
                red(&full, 32, 60),
            );
            let dash_pixels = (0..640).filter(|&x| red(&full, x, 60) > 153).count();
            assert!(
                (300..=430).contains(&dash_pixels),
                "expected visible dashes across row at 1.0x, got {dash_pixels}",
            );

            let quarter = render_rgba(&device, &queue, &state, &strokes, &camera_at(0.25));
            let dots = (5..152).filter(|&x| red(&quarter, x, 25) > 128).count();
            assert!(
                (40..=110).contains(&dots),
                "expected distinct dots at quarter zoom, got {dots}",
            );
        }
    }
}
