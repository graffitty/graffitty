use super::*;
use gpui::RenderImage;
use graffitty_protocol::terminal_scene::AssetKey;
use graffitty_scene_core::glam::Mat3;
use graffitty_terminal_core::{image_render, vt::terminal::ScrollViewport};

/// Reuse one GPU image for every placement of the same immutable asset.
#[derive(Default)]
pub struct Graphics {
    textures: BTreeMap<AssetKey, Arc<RenderImage>>,
    pub layers: BTreeMap<u64, Rc<Vec<Layer>>>,
}

pub struct Layer {
    texture: Arc<RenderImage>,
    placement: image_render::Placement,
    dimensions: [f32; 2],
}

impl Graphics {
    pub fn release_unused(&mut self, window: &mut Window) {
        self.textures.retain(|_, texture| {
            if Arc::strong_count(texture) > 1 {
                return true;
            }
            let _ = window.drop_image(texture.clone());
            false
        });
    }
    pub fn retain(&mut self, ids: &[SessionId]) {
        self.layers.retain(|id, _| ids.contains(&SessionId(*id)));
    }

    /// Resolve visible image placements for `visible_rows`, including any
    /// `extra_rows` revealed at the bottom edge by fractional scrolling
    /// (matching Godot's `paint_images` + `extra_rows`).
    pub fn refresh_visible(
        &mut self,
        id: u64,
        mirror: &mut Mirror,
        cell: [f32; 2],
        visible_rows: f32,
    ) -> Result<Vec<AssetKey>> {
        if mirror.images.scene.is_none() {
            self.layers.remove(&id);
            return Ok(vec![]);
        }
        mirror.vt.scroll_viewport(ScrollViewport::Bottom);
        mirror
            .vt
            .scroll_viewport(ScrollViewport::Delta(-(mirror.scroll.ceil() as isize)));
        let result = (|| -> Result<(Vec<image_render::Placement>, Vec<AssetKey>)> {
            let scene = mirror.images.scene.as_ref().expect("checked");
            let mut placements =
                image_render::scene_placements(&mirror.vt, scene, (cell[0], cell[1]))
                    .map_err(|e| anyhow::anyhow!(e.to_string()))?;
            let mut missing = mirror.images.missing_assets(&mirror.vt);
            let extra =
                graffitty_client_core::mirror::extra_rows(visible_rows, mirror.rows, mirror.scroll);
            if extra > 0 {
                mirror.vt.scroll_viewport(ScrollViewport::Delta(extra as isize));
                let scene = mirror.images.scene.as_ref().expect("checked");
                let more =
                    image_render::scene_placements(&mirror.vt, scene, (cell[0], cell[1]))
                        .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                let threshold = f32::from(mirror.rows.saturating_sub(extra as u16)) * cell[1];
                let shift_y = extra as f32 * cell[1];
                for mut p in more {
                    if p.dest[1] < threshold {
                        continue;
                    }
                    p.dest[1] += shift_y;
                    placements.push(p);
                }
                missing.extend(mirror.images.missing_assets(&mirror.vt));
            }
            Ok((placements, missing))
        })();
        mirror.vt.scroll_viewport(ScrollViewport::Bottom);
        let (placements, missing) = result?;
        let mut layers = vec![];
        for placement in placements {
            let Some(image) = mirror
                .images
                .scene
                .as_ref()
                .and_then(|s| s.images.iter().find(|i| i.id == placement.image_id))
            else {
                continue;
            };
            let Some(pixels) = mirror.images.assets.get(&image.asset) else {
                continue;
            };
            if !self.textures.contains_key(&image.asset) {
                let mut bgra = pixels.rgba.to_vec();
                for p in bgra.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
                let raster = image::RgbaImage::from_raw(pixels.width, pixels.height, bgra)
                    .ok_or_else(|| anyhow::anyhow!("Invalid image dimensions"))?;
                self.textures.insert(
                    image.asset.clone(),
                    Arc::new(RenderImage::new(vec![image::Frame::new(raster)])),
                );
            }
            layers.push(Layer {
                texture: self.textures[&image.asset].clone(),
                placement,
                dimensions: [pixels.width as f32, pixels.height as f32],
            });
        }
        layers.sort_by_key(|p| p.placement.z);
        self.layers.insert(id, Rc::new(layers));

        Ok(missing)
    }
}

pub(crate) use graffitty_scene_core::graphics_plane::plane_projection;
pub(super) use graffitty_scene_core::graphics_plane::raster_projection;

#[repr(C)]
#[derive(Clone, Copy)]
struct PlaneUniforms {
    viewport: [f32; 4],
    inv_c0: [f32; 4],
    inv_c1: [f32; 4],
    inv_c2: [f32; 4],
    extent: [f32; 4],
    output_offset: [f32; 4],
}

fn paint_raw(layers: &[Layer], behind: bool, bounds: Bounds<Pixels>, scale: f32, win: &mut Window) {
    for layer in layers.iter().filter(|p| (p.placement.z < 0) == behind) {
        let [x, y, w, h] = layer.placement.dest;
        let [sx, sy, sw, sh] = layer.placement.source;
        if sw <= 0. || sh <= 0. || w <= 0. || h <= 0. {
            continue;
        }
        let origin = bounds.origin + point(px(x * scale), px(y * scale));
        let clip = Bounds::new(origin, size(px(w * scale), px(h * scale)));
        let zx = w * scale / sw;
        let zy = h * scale / sh;
        let image = Bounds::new(
            origin - point(px(sx * zx), px(sy * zy)),
            size(px(layer.dimensions[0] * zx), px(layer.dimensions[1] * zy)),
        );
        win.with_content_mask(Some(ContentMask { bounds: clip }), |win| {
            let _ = win.paint_image(image, image, Default::default(), layer.texture.clone(), 0, false);
        });
    }
}

#[cfg(not(native_metal))]
thread_local! {
    static PLANE_PASS: crate::layer_pass_wgpu::Cache = const { std::cell::RefCell::new(None) };
}

#[cfg(not(native_metal))]
pub(super) fn clear_wgpu_cache() {
    crate::layer_pass_wgpu::clear(&PLANE_PASS);
}

pub fn paint(
    layers: &[Layer],
    behind: bool,
    bounds: Bounds<Pixels>,
    scale: f32,
    plane: Option<Mat3>,
    win: &mut Window,
) {
    let has_any = layers.iter().any(|p| (p.placement.z < 0) == behind);
    if !has_any {
        return;
    }
    let Some(matrix) = plane.filter(|m| !bounds.is_empty() && m.determinant().abs() > 1e-8) else {
        paint_raw(layers, behind, bounds, scale, win);
        return;
    };
    let visible = bounds.intersect(&win.content_mask().bounds);
    if visible.is_empty() { return; }
    paint_through_plane(bounds, visible, matrix, 0., |w| paint_raw(layers, behind, bounds, scale, w), win);
}

/// Paints `paint` into a window-sized layer, then shades `visible` (window
/// logical pixels) with that layer's `plane` rectangle seen through `matrix`:
/// plane-local logical pixels -> logical pixels from `plane`'s origin,
/// homogeneous. With `near > 0` the third component is the point's depth
/// (world_sheet::sheet_to_screen): pixels whose ray meets the plane behind the
/// eye or nearer than `near` stay empty, as world_sheet::sheet_at.
pub(super) fn paint_through_plane(
    plane: Bounds<Pixels>,
    visible: Bounds<Pixels>,
    matrix: Mat3,
    near: f32,
    mut paint: impl FnMut(&mut Window),
    win: &mut Window,
) {
    let bounds = plane;
    let offset = visible.origin - bounds.origin;
    let inv = matrix.inverse();
    let backing = win.scale_factor();
    let viewport = [
        f32::from(bounds.origin.x) * backing,
        f32::from(bounds.origin.y) * backing,
        f32::from(visible.size.width) * backing,
        f32::from(visible.size.height) * backing,
    ];
    let uniforms = PlaneUniforms {
        viewport,
        output_offset: [f32::from(offset.x), f32::from(offset.y), 0., 0.],
        inv_c0: [inv.x_axis.x, inv.x_axis.y, inv.x_axis.z, 0.],
        inv_c1: [inv.y_axis.x, inv.y_axis.y, inv.y_axis.z, 0.],
        inv_c2: [inv.z_axis.x, inv.z_axis.y, inv.z_axis.z, 0.],
        extent: [f32::from(bounds.size.width), f32::from(bounds.size.height), backing, near.max(0.)],
    };
    #[cfg(native_metal)]
    win.paint_filtered_layer(
        visible,
        None,
        |_, w| paint(w),
        crate::objc2_bridge::filter(|source, commands| metal_plane::render(source, commands, &uniforms)),
    );
    #[cfg(not(native_metal))]
    win.paint_filtered_layer(
        visible,
        None,
        |_, w| paint(w),
        |source, commands| {
            use crate::layer_pass_wgpu as pass;
            let commands = commands.downcast_mut::<gpui_wgpu::LayerCommands>()?;
            let out_size = [
                (uniforms.viewport[2].round() as u32).max(1),
                (uniforms.viewport[3].round() as u32).max(1),
            ];
            // Projection changes coordinates only. Keep translucent panes in
            // the same blend space when the landing frame drops the warp.
            pass::run(&PLANE_PASS, "graphics_plane", include_str!("graphics_plane.wgsl"), commands, commands.texture(source)?, &uniforms, out_size)
                .map(|layer| layer.with_linear_light(source.is_linear_light()))
        },
    );
}

#[cfg(native_metal)]
mod metal_plane {
    use super::PlaneUniforms;
    use metal::{CommandBufferRef, RenderPipelineState, Texture, TextureRef};
    use std::{cell::RefCell, collections::BTreeMap};

    fn build_pipeline(device: &metal::DeviceRef, format: metal::MTLPixelFormat) -> Result<RenderPipelineState, String> {
        let library = device.new_library_with_source(include_str!("graphics_plane.metal"), &metal::CompileOptions::new())?;
        let desc = metal::RenderPipelineDescriptor::new();
        desc.set_vertex_function(Some(library.get_function("plane_vertex", None)?.as_ref()));
        desc.set_fragment_function(Some(library.get_function("plane_ink", None)?.as_ref()));
        desc.color_attachments().object_at(0).unwrap().set_pixel_format(format);
        device.new_render_pipeline_state(&desc)
    }

    pub(super) fn render(source: &TextureRef, commands: &CommandBufferRef, uniforms: &PlaneUniforms) -> Option<Texture> {
        thread_local! {
            static PIPELINES: RefCell<BTreeMap<(u64, u64), Option<RenderPipelineState>>> = RefCell::default();
        }
        let device = source.device();
        let format = source.pixel_format();
        let pipeline = PIPELINES.with_borrow_mut(|cache| {
            cache
                .entry((device.registry_id(), format as u64))
                .or_insert_with(|| build_pipeline(device, format).inspect_err(|e| eprintln!("GraphicsPlane pipeline: {e}")).ok())
                .clone()
        })?;
        let w = (uniforms.viewport[2].round() as u64).max(1);
        let h = (uniforms.viewport[3].round() as u64).max(1);
        let td = metal::TextureDescriptor::new();
        td.set_pixel_format(format);
        td.set_width(w);
        td.set_height(h);
        td.set_storage_mode(metal::MTLStorageMode::Private);
        td.set_usage(metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead);
        let out = device.new_texture(&td);
        let pass = metal::RenderPassDescriptor::new();
        let color = pass.color_attachments().object_at(0)?;
        color.set_texture(Some(&out));
        color.set_load_action(metal::MTLLoadAction::Clear);
        color.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
        color.set_store_action(metal::MTLStoreAction::Store);
        let enc = commands.new_render_command_encoder(pass);
        enc.set_label("Flat 3D floating Kitty graphics plane");
        enc.set_render_pipeline_state(&pipeline);
        enc.set_fragment_bytes(0, std::mem::size_of::<PlaneUniforms>() as u64, (uniforms as *const PlaneUniforms).cast());
        enc.set_fragment_texture(0, Some(source));
        enc.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
        enc.end_encoding();
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{Mat3, plane_projection, raster_projection};
    use graffitty_scene_core::{
        glam::{Vec2, Vec3},
        graphics_plane::project_point,
    };

    #[cfg(native_metal)]
    #[test]
    fn perspective_plane_preserves_all_sixteen_mid_tone_checks() {
        let device = metal::Device::system_default().expect("Metal graphics plane needs a device");
        let queue = device.new_command_queue();
        let commands = queue.new_command_buffer();
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(metal::MTLPixelFormat::RGBA8Unorm);
        desc.set_width(64);
        desc.set_height(64);
        desc.set_storage_mode(metal::MTLStorageMode::Shared);
        desc.set_usage(metal::MTLTextureUsage::ShaderRead);
        let source = device.new_texture(&desc);
        let colors = [[204u8, 102, 51, 255], [51, 153, 204, 255]];
        let checks: Vec<_> = (0..4096).map(|i| colors[(i % 64 / 16 + i / 1024) % 2]).collect();
        source.replace_region(metal::MTLRegion::new_2d(0, 0, 64, 64), 0, checks.as_ptr().cast(), 256);
        let matrix = Mat3::from_cols(
            Vec3::new(1.4, 0., 0.006), Vec3::new(0., 1.4, 0.), Vec3::new(16., 16., 1.),
        );
        let inv = matrix.inverse();
        let uniforms = super::PlaneUniforms {
            viewport: [0., 0., 128., 128.],
            inv_c0: inv.x_axis.extend(0.).to_array(),
            inv_c1: inv.y_axis.extend(0.).to_array(),
            inv_c2: inv.z_axis.extend(0.).to_array(),
            extent: [64., 64., 1., 0.],
            output_offset: [0.; 4],
        };
        let output = super::metal_plane::render(&source, commands, &uniforms).unwrap();
        let bytes = 128 * 128 * 4;
        let buffer = device.new_buffer(bytes, metal::MTLResourceOptions::StorageModeShared);
        let blit = commands.new_blit_command_encoder();
        blit.copy_from_texture_to_buffer(
            &output, 0, 0, metal::MTLOrigin::default(), metal::MTLSize::new(128, 128, 1),
            &buffer, 0, 512, bytes, metal::MTLBlitOption::empty(),
        );
        blit.end_encoding();
        commands.commit();
        commands.wait_until_completed();
        assert_eq!(commands.status(), metal::MTLCommandBufferStatus::Completed);
        // The completed blit filled this shared buffer, which stays alive while sampled.
        let pixels = unsafe { std::slice::from_raw_parts(buffer.contents().cast::<u8>(), bytes as usize) };
        for y in [8, 24, 40, 56] {
            for x in [8, 24, 40, 56] {
                let point = project_point(matrix, Vec2::new(x as f32, y as f32));
                let index = 4 * (128 * point.y as usize + point.x as usize);
                let expected = checks[64 * y + x];
                let error = (0..3).map(|c| (pixels[index + c].abs_diff(expected[c]) as f32 / 255.).powi(2)).sum::<f32>();
                assert!(error.sqrt() <= 0.04, "check ({x},{y}) at {point:?} changed color");
            }
        }
    }

    #[test]
    fn visible_layers_follow_virtual_cells_screen_changes_and_sixel_erasure() {
        use graffitty_client_core::{mirror::Mirror, scene::Pixels};
        use graffitty_terminal_core::{images, scene::Publisher};

        let mut mirror = Mirror::new(40, 10, (10, 20), Default::default()).unwrap();
        let mut publisher = Publisher::default();
        let originals = images::State::default();
        let mut graphics = super::Graphics::default();
        let mut feed = |bytes: &[u8]| {
            mirror.images.feed(&mut mirror.vt, bytes);
            mirror.images.scene = Some(publisher.capture(&mirror.vt, &originals).unwrap());
            let missing = graphics.refresh_visible(1, &mut mirror, [10., 20.], 10.).unwrap();
            for key in missing {
                let asset = &publisher.assets[&key];
                mirror.images.receive_asset(Pixels {
                    key, width: asset.width, height: asset.height, rgba: asset.rgba.clone(),
                });
            }
            assert!(graphics.refresh_visible(1, &mut mirror, [10., 20.], 10.).unwrap().is_empty());
            graphics.layers[&1].iter().map(|layer| layer.placement.dest).collect::<Vec<_>>()
        };
        assert!(feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=42,p=7,U=1,c=4,r=2,q=2;/wAA/w==\x1b\\").is_empty());
        let mark = '\u{10eeee}';
        let cells = format!("\x1b[1;1H\x1b[38;2;0;0;42m\x1b[58;2;0;0;7m\
            {mark}\u{305}\u{305}{mark}{mark}{mark}\r\n{mark}\u{30d}\u{305}{mark}{mark}{mark}\x1b[0m");
        let strips = feed(cells.as_bytes());
        assert_eq!(strips, [[0., 0., 40., 20.], [0., 20., 40., 20.]]);
        assert!(feed(b"\x1b[?1049h").is_empty());
        assert_eq!(feed(b"\x1b[?1049l"), strips);
        assert!(feed(b"\x1b[1;1H\x1b[2K\x1b[2;1H\x1b[2K").is_empty());
        assert_eq!(feed(b"\x1b[3;4H\x1bP0;1q\"1;1;2;6#1;2;100;0;0!2~\x1b\\").len(), 1);
        assert!(feed(b"\x1b[3;1H\x1b[2K").is_empty());
    }

    #[test]
    fn scrolled_raster_projects_to_the_same_pane_position() {
        let plane = Mat3::from_cols(Vec3::new(1., 0.1, 0.002), Vec3::new(0., 0.9, 0.003), Vec3::new(9., 7., 1.));
        for density in [0.5, 1., 2.] {
            for shift in [-12., 0., 8.] {
                let raster = |p: Vec2| p * density - Vec2::new(0., shift);
                let p = Vec2::new(30., 24.);
                let result = project_point(raster_projection(plane, density, shift), raster(p));
                assert!(result.abs_diff_eq(raster(project_point(plane, p)), 0.0001));
            }
        }
    }

    #[test]
    fn graphics_plane_rest_is_none_and_lift_creates_parallax_from_eye_shift() {
        let pixel_u = Vec3::X * 0.01;
        let pixel_v = -Vec3::Y * 0.01;
        let origin = Vec3::new(-4.0, 2.5, 0.0);
        let size = Vec2::new(800.0, 500.0);
        // At rest (no tilt, zoom == 1) -> no projection needed.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, Vec3::new(0., 0., 20.), Vec2::ZERO, 0.2, 2.0, 1.0).is_none());
        // With lift + zoom + off-axis eye, centre shifts away from eye (parallax!).
        let h = plane_projection(
            origin,
            pixel_u,
            pixel_v,
            size,
            Vec3::new(2.0, 0.0, 20.0),
            Vec2::new(-3f32.to_radians(), 0.0),
            0.2,
            2.0,
            1.2,
        )
        .expect("lifted homography");
        let c = project_point(h, size * 0.5);
        assert!(c.x < size.x * 0.5 - 1.0, "eye to the right shifts lifted plane left: {c:?}");
        // Homography is invertible and round-trips cleanly.
        let back = project_point(h.inverse(), c);
        assert!((back - size * 0.5).length() < 0.05, "{back:?}");
    }

    #[test]
    fn zoom_alone_moves_the_image_plane_each_frame_and_returns_it_to_rest() {
        run_image_scenario(ImageScenario::CameraZoom);
    }

    enum ImageScenario {
        CameraZoom,
        PlacementReuse,
        ReconnectAndScrollback,
    }

    #[test]
    fn placement_only_deletion_reuses_the_existing_scene_asset() {
        run_image_scenario(ImageScenario::PlacementReuse);
    }

    /// Mirrors `android_images.gd` against GPUI's `Graphics::refresh_visible`,
    /// `Mirror::apply_scene`, and `terminal-core`'s `Publisher`: pre-existing
    /// image (9001), live inline (9002), server temp-file PNG (9003) resolved
    /// without client filesystem access, disconnect/reset + reconnect restore,
    /// original-ID delete (9002), and 180-line Unicode scrollback retention.
    #[test]
    fn refresh_visible_tracks_preexisting_inline_file_reconnect_delete_and_unicode_scrollback() {
        run_image_scenario(ImageScenario::ReconnectAndScrollback);
    }

    fn run_image_scenario(scenario: ImageScenario) {
        use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
        use graffitty_client_core::{
            mirror::{Mirror, Update},
            scene::{Pixels, Replica},
        };
        use graffitty_protocol::terminal_scene::Transaction;
        use graffitty_terminal_core::{checkpoint, images, new_vt, scene::Publisher};

        const COLS: u16 = 40;
        const ROWS: u16 = 10;
        const CELL: (u32, u32) = (10, 20);
        const CELL_F: [f32; 2] = [10., 20.];
        const SESSION: u64 = 1;

        let update = |reset| Update {
            columns: COLS,
            rows: ROWS,
            reset,
            exited: false,
            limits: Default::default(),
        };
        let push_scene = |replica: &mut Replica,
                          mirror: &mut Mirror,
                          rev: u64,
                          base: u64,
                          snapshot: bool,
                          text: &[u8],
                          graphics: &graffitty_protocol::terminal_scene::Graphics| {
            let meta = serde_json::to_vec(graphics).unwrap();
            let mut payload = Vec::with_capacity(text.len() + meta.len());
            payload.extend_from_slice(text);
            payload.extend_from_slice(&meta);
            let tx = Transaction {
                revision: rev,
                base,
                snapshot,
                replace: false,
                offset: 0,
                total: payload.len(),
                commit: true,
                graphics_bytes: meta.len(),
            };
            let commit = replica.push(update(snapshot), tx, &payload).unwrap().unwrap();
            mirror.apply_scene(commit).unwrap();
        };
        let supply_assets = |mirror: &mut Mirror, publisher: &Publisher, missing: &[super::AssetKey]| {
            for key in missing {
                let asset = publisher.assets.get(key).expect("publisher owns requested asset");
                mirror.images.receive_asset(Pixels {
                    key: asset.key.clone(),
                    width: asset.width,
                    height: asset.height,
                    rgba: asset.rgba.clone(),
                });
            }
        };
        let layer_ids = |graphics: &super::Graphics| -> Vec<u32> {
            graphics
                .layers
                .get(&SESSION)
                .map(|layers| layers.iter().map(|layer| layer.placement.image_id).collect())
                .unwrap_or_default()
        };

        // Server owner terminal with external uploads enabled.
        let mut owner = new_vt(COLS, ROWS, 64 * 1024).unwrap();
        images::configure(&mut owner).unwrap();
        owner.resize(COLS, ROWS, CELL.0, CELL.1).unwrap();
        let originals = images::State::default();
        let mut publisher = Publisher::default();

        // 1) Pre-existing image 9001 written before the client attaches.
        owner.vt_write(b"\x1b_Ga=T,f=32,s=2,v=1,i=9001,p=1,c=4,r=2,q=2;/wAA/wD/AP8=\x1b\\");
        let scene_1 = publisher.capture(&owner, &originals).unwrap();
        let snap_1 = checkpoint::capture_frontend(&mut owner).unwrap();

        let mut mirror = Mirror::new(COLS, ROWS, CELL, Default::default()).unwrap();
        assert_ne!(mirror.vt.is_kitty_image_from_file_allowed().unwrap(), Some(true));
        let mut replica = Replica::default();
        push_scene(&mut replica, &mut mirror, 1, 0, true, &snap_1, &scene_1);

        let mut graphics = super::Graphics::default();
        let missing_1 = graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap();
        assert_eq!(missing_1.len(), 1, "first attach requests asset for pre-existing 9001");
        assert!(layer_ids(&graphics).is_empty(), "layers wait for asset pixels");
        supply_assets(&mut mirror, &publisher, &missing_1);
        let missing_after = graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap();
        assert!(missing_after.is_empty());
        assert_eq!(layer_ids(&graphics), vec![9001]);

        let texture = std::sync::Arc::downgrade(&graphics.layers[&SESSION][0].texture);
        if matches!(scenario, ImageScenario::CameraZoom) {
            use graffitty_scene_core::graphics_plane::project_bounds;
            // Keep the attached scene still for the full camera sweep.
            let [x, y, w, h] = graphics.layers[&SESSION][0].placement.dest;
            let anchor = Vec2::new(x, y);
            let extent = Vec2::new(w, h);
            let mut previous = None;
            for frame in 0..=120 {
                let zoom = 1. + 0.8 * (std::f32::consts::PI * frame as f32 / 120.).sin();
                let plane = plane_projection(
                    Vec3::new(-4., 2.5, 0.), Vec3::X * 0.01, -Vec3::Y * 0.01,
                    Vec2::new(800., 500.), Vec3::new(2., 0., 20.), Vec2::ZERO, 0.2, 2., zoom,
                );
                assert_eq!(plane.is_some(), (1..120).contains(&frame));
                let (at, size) = project_bounds(plane.unwrap_or(Mat3::IDENTITY), anchor, extent);
                if let Some((last_x, last_width)) = previous {
                    if frame <= 60 {
                        assert!(at.x < last_x && size.x > last_width, "frame {frame}");
                    } else {
                        assert!(at.x > last_x && size.x < last_width, "frame {frame}");
                    }
                }
                if frame == 0 || frame == 120 {
                    assert!(at.abs_diff_eq(anchor, 1e-4) && size.abs_diff_eq(extent, 1e-4));
                }
                previous = Some((at.x, size.x));
            }
            return;
        }
        if matches!(scenario, ImageScenario::PlacementReuse) {
            owner.vt_write(b"\x1b_Ga=d,d=a,q=2;\x1b\\");
            let erased = publisher.capture(&owner, &originals).unwrap();
            assert!(erased.placements.is_empty());
            push_scene(&mut replica, &mut mirror, 2, 1, false, b"", &erased);
            assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
            assert!(layer_ids(&graphics).is_empty());

            owner.vt_write(b"\x1b[3;1H\x1b_Ga=p,i=9001,p=2,c=4,r=2,C=1,q=2;\x1b\\");
            let reused = publisher.capture(&owner, &originals).unwrap();
            assert_eq!(reused.images[0].asset, missing_1[0]);
            assert_eq!(reused.placements[0].id, 2);
            push_scene(&mut replica, &mut mirror, 3, 2, false, b"", &reused);
            assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
            assert_eq!(layer_ids(&graphics), [9001]);
            assert!(std::sync::Arc::ptr_eq(&texture.upgrade().unwrap(), &graphics.layers[&SESSION][0].texture));
            let placed_at = graphics.layers[&SESSION][0].placement.dest;
            let snapshot = checkpoint::capture_frontend(&mut owner).unwrap();
            replica.reset();
            graphics.retain(&[]);
            assert!(!graphics.layers.contains_key(&SESSION));
            push_scene(&mut replica, &mut mirror, 1, 0, true, &snapshot, &reused);
            assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
            assert_eq!(layer_ids(&graphics), [9001]);
            assert_eq!(graphics.layers[&SESSION][0].placement.dest, placed_at);
            assert!(std::sync::Arc::ptr_eq(&texture.upgrade().unwrap(), &graphics.layers[&SESSION][0].texture));
            assert_eq!(graphics.textures.len(), 1);
            return;
        }

        // Repeated line erasure must leave both text and image available at every scale.
        for tick in 0..180 {
            if tick % 6 == 0 {
                let rev = 2 + tick / 6;
                push_scene(&mut replica, &mut mirror, rev, rev - 1, false, b"\x1b[10;1H\x1b[2KANCHOR", &scene_1);
            }
            let scale = 1. + 0.2 * (tick as f32 * 0.1).sin();
            let cell = CELL_F.map(|v| v * scale);
            assert!(graphics.refresh_visible(SESSION, &mut mirror, cell, f32::from(ROWS)).unwrap().is_empty());
            let layer = &graphics.layers[&SESSION][0];
            assert!(std::sync::Arc::ptr_eq(&texture.upgrade().unwrap(), &layer.texture));
            let (frame, _) = mirror.frame(16).unwrap();
            let line: String = frame.lines[9].iter().map(|cell| cell.2.as_str()).collect();
            assert!(line.contains("ANCHOR"), "blank at step {tick}");
        }

        replica.reset();
        push_scene(&mut replica, &mut mirror, 1, 0, true, &snap_1, &scene_1);
        assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
        assert!(std::sync::Arc::ptr_eq(&texture.upgrade().unwrap(), &graphics.layers[&SESSION][0].texture));

        // 2) Live inline image 9002 + server temp-file PNG 9003 (`t=t,f=100`).
        owner.vt_write(b"\x1b[2J\x1b[H\x1b_Ga=T,f=32,s=2,v=1,i=9002,p=1,c=4,r=2,q=2;/wAA/wD/AP8=\x1b\\");
        let temp_file = std::env::temp_dir().join(format!("tty-graphics-protocol-{}.png", uuid::Uuid::new_v4()));
        let png = B64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==")
            .unwrap();
        std::fs::write(&temp_file, &png).unwrap();
        let encoded_path = B64.encode(temp_file.to_string_lossy().as_bytes());
        owner.vt_write(format!("\x1b_Ga=T,t=t,f=100,i=9003,p=1,c=4,r=2,q=2;{encoded_path}\x1b\\").as_bytes());
        let _ = std::fs::remove_file(&temp_file);
        assert!(!temp_file.exists(), "temp file is gone before client ever sees the scene");

        let scene_2 = publisher.capture(&owner, &originals).unwrap();
        push_scene(&mut replica, &mut mirror, 2, 1, false, b"\x1b[2J\x1b[H", &scene_2);
        // Fractional scroll triggers the `extra > 0` branch; pending requests must not duplicate.
        mirror.scroll = 0.5;
        let missing_2 = graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS) + 0.5).unwrap();
        assert!(!missing_2.is_empty(), "file-backed 9003 requests its missing asset");
        let unique: std::collections::BTreeSet<_> = missing_2.iter().collect();
        assert_eq!(unique.len(), missing_2.len(), "fractional extra_rows never duplicates missing asset keys");
        supply_assets(&mut mirror, &publisher, &missing_2);
        mirror.scroll = 0.;
        assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
        let ids_2 = layer_ids(&graphics);
        assert!(ids_2.contains(&9002) && ids_2.contains(&9003), "live inline 9002 and file-backed 9003 render: {ids_2:?}");

        // 3) Disconnect and discard all client image state.
        mirror.reset(COLS, ROWS, Default::default()).unwrap();
        replica.reset();
        assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
        assert!(graphics.layers.get(&SESSION).is_none(), "client layers are cleared before reconnect");

        // 4) Reconnect snapshot restores both 9002 and 9003 without touching the deleted temp file.
        let scene_3 = publisher.capture(&owner, &originals).unwrap();
        let snap_3 = checkpoint::capture_frontend(&mut owner).unwrap();
        push_scene(&mut replica, &mut mirror, 3, 0, true, &snap_3, &scene_3);
        let missing_3 = graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap();
        assert!(!missing_3.is_empty());
        supply_assets(&mut mirror, &publisher, &missing_3);
        assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
        let ids_3 = layer_ids(&graphics);
        assert!(ids_3.contains(&9002) && ids_3.contains(&9003), "reconnect restores 9002 and 9003: {ids_3:?}");

        // 5) Deleting original image ID 9002 after reconnect removes only 9002.
        owner.vt_write(b"\x1b_Ga=d,d=I,i=9002,q=2\x1b\\");
        let scene_4 = publisher.capture(&owner, &originals).unwrap();
        push_scene(&mut replica, &mut mirror, 4, 3, false, b"", &scene_4);
        assert!(graphics.refresh_visible(SESSION, &mut mirror, CELL_F, f32::from(ROWS)).unwrap().is_empty());
        let ids_4 = layer_ids(&graphics);
        assert!(!ids_4.contains(&9002) && ids_4.contains(&9003), "only 9002 deleted: {ids_4:?}");

        // 6) 180 lines of Unicode output advance the viewport while retaining scrollback.
        let history: String = (0..180).map(|i| format!("HISTORY_{i:03} 한글\r\n")).collect();
        push_scene(&mut replica, &mut mirror, 5, 4, false, history.as_bytes(), &scene_4);
        assert!(mirror.text(false).unwrap().contains("HISTORY_179"));
        assert!(mirror.text(true).unwrap().contains("HISTORY_000 한글"));
    }

    /// Mirrors `presentation_lifecycle_smoke.gd` L74-83: hiding a pane drops
    /// its layer reference while shared textures remain live for other visible
    /// panes, and late unreferenced image delivery allocates no GPU texture.
    #[test]
    fn hiding_pane_releases_layer_reference_and_late_unreferenced_asset_allocates_no_texture() {
        use graffitty_client_core::{mirror::Mirror, scene::Pixels};
        use graffitty_terminal_core::{images, scene::Publisher};
        use std::sync::Arc;

        let mut mirror_a = Mirror::new(40, 10, (10, 20), Default::default()).unwrap();
        let mut mirror_b = Mirror::new(40, 10, (10, 20), Default::default()).unwrap();
        let originals = images::State::default();
        let mut pub_a = Publisher::default();
        let mut pub_b = Publisher::default();
        let mut graphics = super::Graphics::default();

        // Shared 1x1 red image on both panes, plus a unique 1x1 blue image on pane 1.
        let shared_esc = b"\x1b_Ga=T,f=32,s=1,v=1,i=10,p=1,c=2,r=1,q=2;/wAA/w==\x1b\\";
        let unique_esc = b"\x1b[2;1H\x1b_Ga=T,f=32,s=1,v=1,i=11,p=1,c=2,r=1,q=2;AAD//w==\x1b\\";
        mirror_a.images.feed(&mut mirror_a.vt, shared_esc);
        mirror_a.images.feed(&mut mirror_a.vt, unique_esc);
        mirror_b.images.feed(&mut mirror_b.vt, shared_esc);

        mirror_a.images.scene = Some(pub_a.capture(&mirror_a.vt, &originals).unwrap());
        mirror_b.images.scene = Some(pub_b.capture(&mirror_b.vt, &originals).unwrap());

        for (id, mirror, publisher) in [(1_u64, &mut mirror_a, &pub_a), (2_u64, &mut mirror_b, &pub_b)] {
            let missing = graphics.refresh_visible(id, mirror, [10., 20.], 10.).unwrap();
            for key in missing {
                let asset = &publisher.assets[&key];
                mirror.images.receive_asset(Pixels {
                    key,
                    width: asset.width,
                    height: asset.height,
                    rgba: asset.rgba.clone(),
                });
            }
            assert!(graphics.refresh_visible(id, mirror, [10., 20.], 10.).unwrap().is_empty());
        }

        let shared_key = mirror_b.images.scene.as_ref().unwrap().images[0].asset.clone();
        let unique_key = mirror_a
            .images
            .scene
            .as_ref()
            .unwrap()
            .images
            .iter()
            .find(|img| img.asset != shared_key)
            .unwrap()
            .asset
            .clone();
        assert_eq!(graphics.textures.len(), 2);
        assert_eq!(Arc::strong_count(&graphics.textures[&shared_key]), 3);
        assert_eq!(Arc::strong_count(&graphics.textures[&unique_key]), 2);

        // Hiding pane 1 drops its layers; its unique texture drops to strong_count == 1
        // (eligible for release_unused), while the shared texture stays alive for pane 2.
        graphics.retain(&[super::SessionId(2)]);
        assert!(!graphics.layers.contains_key(&1));
        assert!(graphics.layers.contains_key(&2));
        assert_eq!(Arc::strong_count(&graphics.textures[&unique_key]), 1);
        assert_eq!(Arc::strong_count(&graphics.textures[&shared_key]), 2);

        // Hiding pane 2 drops the remaining layer reference on the shared texture too.
        graphics.retain(&[]);
        assert!(graphics.layers.is_empty());
        assert_eq!(Arc::strong_count(&graphics.textures[&shared_key]), 1);

        // Late image delivery after pane 1's scene cleared must not allocate a GPU texture or layer.
        mirror_a.images.scene = None;
        let late_key = super::AssetKey("late-image-key".into());
        mirror_a.images.receive_asset(Pixels {
            key: late_key.clone(),
            width: 2,
            height: 2,
            rgba: Arc::from(vec![255_u8; 16]),
        });
        assert!(graphics.refresh_visible(1, &mut mirror_a, [10., 20.], 10.).unwrap().is_empty());
        assert!(!graphics.layers.contains_key(&1));
        assert!(!graphics.textures.contains_key(&late_key));
    }
}
