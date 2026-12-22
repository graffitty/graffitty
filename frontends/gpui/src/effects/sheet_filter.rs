use super::*;
use metal::{CommandBufferRef, ComputePipelineState, MTLSize, Texture, TextureRef};
use std::cell::RefCell;
pub(super) use super::sheet_warp::Uniforms;

thread_local! {
    static PIPELINES: RefCell<std::collections::HashMap<u64, Option<Pipelines>>> = RefCell::default();
}

#[derive(Clone)]
struct Pipelines {
    sheet: ComputePipelineState,
    sparks: metal::RenderPipelineState,
    lightning: metal::RenderPipelineState,
    viewport: [ComputePipelineState; 2],
    direct: ComputePipelineState,
}
impl Pipelines {
    fn new(device: &metal::DeviceRef) -> std::result::Result<Self, String> {
        let source = concat!(
            include_str!("sheet.metal"),
            "\n#define vec2 float2\n#define vec3 float3\n#define vec4 float4\n#define atan(y,x) atan2(y,x)\n#define saturate spark_saturate\n",
            include_str!("../../../godot/project/scenes/terminal_particle_light.gdshaderinc"),
            include_str!("../../../godot/project/scenes/terminal_spark_quad.gdshaderinc"),
            include_str!("spark_pass.metal"),
            include_str!("../../../godot/project/scenes/cursor_lightning.gdshaderinc"),
            include_str!("lightning.metal"),
        );
        let options = metal::CompileOptions::new();
        // Godot uses Metal fast trig in the hash that shapes each spark fork.
        options.set_fast_math_enabled(true);
        let lib = device.new_library_with_source(source, &options)?;
        let sheet = device.new_compute_pipeline_state_with_function(
            lib.get_function("warp_sheet", None)?.as_ref(),
        )?;
        let desc = metal::RenderPipelineDescriptor::new();
        desc.set_vertex_function(Some(lib.get_function("spark_vertex", None)?.as_ref()));
        desc.set_fragment_function(Some(lib.get_function("spark_fragment", None)?.as_ref()));
        let color = desc.color_attachments().object_at(0).unwrap();
        color.set_pixel_format(metal::MTLPixelFormat::RGBA16Float);
        color.set_blending_enabled(true);
        color.set_source_rgb_blend_factor(metal::MTLBlendFactor::One);
        color.set_source_alpha_blend_factor(metal::MTLBlendFactor::One);
        color.set_destination_rgb_blend_factor(metal::MTLBlendFactor::OneMinusSourceAlpha);
        color.set_destination_alpha_blend_factor(metal::MTLBlendFactor::OneMinusSourceAlpha);
        let sparks = device.new_render_pipeline_state(&desc)?;
        desc.set_vertex_function(Some(lib.get_function("bolt_vertex", None)?.as_ref()));
        desc.set_fragment_function(Some(lib.get_function("bolt_fragment", None)?.as_ref()));
        Ok(Self {
            sheet,
            sparks,
            lightning: device.new_render_pipeline_state(&desc)?,
            direct: device.new_compute_pipeline_state_with_function(
                lib.get_function("terminal_to_root", None)?.as_ref(),
            )?,
            viewport: [
                device.new_compute_pipeline_state_with_function(
                    lib.get_function("terminal_to_world", None)?.as_ref(),
                )?,
                device.new_compute_pipeline_state_with_function(
                    lib.get_function("world_to_terminal_root", None)?.as_ref(),
                )?,
            ],
        })
    }
}

fn pipelines(device: &metal::DeviceRef) -> Option<Pipelines> {
    PIPELINES.with_borrow_mut(|pipelines| {
        pipelines
            .entry(device.registry_id())
            .or_insert_with(|| {
                Pipelines::new(device)
                    .inspect_err(|error| eprintln!("Terminal sheet shader: {error}"))
                    .ok()
            })
            .clone()
    })
}

#[path = "viewport_capture.rs"]
mod viewport_capture;

pub(super) fn viewport_replay(
    source: &TextureRef,
    commands: &CommandBufferRef,
    workspace: crate::mod_panel::Workspace,
    world_size: [u64; 2],
    world_offset: [f32; 2],
    output_size: [u64; 2],
    uniforms: &[f32; 12],
    sheet: &Uniforms,
    input_map: [f32; 3],
    pane_fill: Rgba,
    lightning: Option<(&Lightning, f32, [f32; 2])>,
) -> Option<Texture> {
    let device = source.device();
    let pipelines = pipelines(device)?;
    let saved = viewport_capture::saved_texture(device);
    let mut params = [0f32; 32];
    params[28..30].copy_from_slice(&workspace.raster_origin());
    let raster = workspace.raster_per_window_point();
    params[30..32].copy_from_slice(&raster);
    // Coincident grids need only one bilinear lookup for an undeformed terminal.
    let source_density = uniforms[2] * input_map[0];
    let aligned = graffitty_workspace_renderer::ink_grid(
        [params[28] + uniforms[4], params[29] + uniforms[5]], raster,
        source_density, [input_map[1], input_map[2]],
    ).is_none();
    params[23] = if aligned { 1. } else { 0. };
    params[24..28].copy_from_slice(&[pane_fill.r, pane_fill.g, pane_fill.b, pane_fill.a]);
    params[20..23].copy_from_slice(&input_map);
    params[16..18].copy_from_slice(&world_offset);
    // The workspace viewport starts below the tab bar in window points.
    // Map its scissor to the cropped world texture before root filtering.
    let first_foreground_row = (((workspace.top() - uniforms[5]) * uniforms[1]).round()
        - world_offset[1]).clamp(0., world_size[1] as f32) as u64;
    params[18] = first_foreground_row as f32;
    params[..12].copy_from_slice(uniforms);
    let mut input = match &saved {
        Some((ink, values)) => {
            params[8..16].copy_from_slice(values);
            ink.clone().unwrap_or_else(|| source.to_owned())
        }
        None => source.to_owned(),
    };
    #[cfg(debug_assertions)]
    let trace = lightning.is_some() && std::env::var_os("GRAFFITTY_TEST_TRACE_TRAIL").is_some() && {
        static CAPTURED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        !CAPTURED.swap(true, std::sync::atomic::Ordering::Relaxed)
    };
    #[cfg(not(debug_assertions))]
    let trace = false;
    let capture = saved.is_some() && viewport_capture::arm();
    if capture {
        viewport_capture::readback(source, commands, "own-ink.bgra8", 4);
    }
    let direct = saved.is_none() && lightning.is_none()
        && graffitty_workspace_renderer::coincident_grids(
            [uniforms[0], uniforms[1]], uniforms[2], [uniforms[4], uniforms[5]], [uniforms[6], uniforms[7]]);
    for ((size, format), pipeline) in [
        (world_size, metal::MTLPixelFormat::RGBA16Float),
        (output_size, metal::MTLPixelFormat::BGRA8Unorm),
    ]
    .into_iter()
    .zip(&pipelines.viewport)
    .skip(usize::from(direct))
    {
        let pipeline = if direct { &pipelines.direct } else { pipeline };
        let desc = metal::TextureDescriptor::new();
        desc.set_width(size[0]);
        desc.set_height(size[1]);
        desc.set_pixel_format(format);
        desc.set_storage_mode(metal::MTLStorageMode::Private);
        let mut usage = metal::MTLTextureUsage::ShaderRead | metal::MTLTextureUsage::ShaderWrite;
        if lightning.is_some() && format == metal::MTLPixelFormat::RGBA16Float {
            usage |= metal::MTLTextureUsage::RenderTarget;
        }
        desc.set_usage(usage);
        let output = device.new_texture(&desc);
        let encoder = commands.new_compute_command_encoder();
        encoder.set_compute_pipeline_state(pipeline);
        encoder.set_texture(0, Some(&input));
        encoder.set_texture(1, Some(&output));
        encoder.set_bytes(
            0,
            std::mem::size_of_val(&params) as u64,
            params.as_ptr().cast(),
        );
        if direct || format == metal::MTLPixelFormat::RGBA16Float {
            encoder.set_bytes(1, std::mem::size_of_val(sheet) as u64, std::ptr::from_ref(sheet).cast());
        }
        encoder.dispatch_thread_groups(
            MTLSize::new(size[0].div_ceil(8), size[1].div_ceil(8), 1),
            MTLSize::new(8, 8, 1),
        );
        encoder.end_encoding();
        if let Some((bolt, scale, offset)) = lightning && format == metal::MTLPixelFormat::RGBA16Float && first_foreground_row < size[1] {
            if trace {
                viewport_capture::readback(&output, commands, "trail-before-metal.rgbah", 8);
                let directory = std::path::PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
                std::fs::write(directory.join("trail-world.json"), serde_json::to_vec(&(size, world_offset, uniforms)).unwrap()).unwrap();
            }
            let pass = metal::RenderPassDescriptor::new();
            let color = pass.color_attachments().object_at(0)?;
            color.set_texture(Some(&output));
            color.set_load_action(metal::MTLLoadAction::Load);
            color.set_store_action(metal::MTLStoreAction::Store);
            let encoder = commands.new_render_command_encoder(pass);
            encoder.set_render_pipeline_state(&pipelines.lightning);
            encoder.set_scissor_rect(metal::MTLScissorRect {
                x: 0, y: first_foreground_row, width: size[0], height: size[1] - first_foreground_row,
            });
            let len = std::mem::size_of_val(bolt) as u64;
            let ptr = std::ptr::from_ref(bolt).cast();
            encoder.set_vertex_bytes(0, len, ptr);
            encoder.set_fragment_bytes(0, len, ptr);
            let view = [offset[0] * uniforms[0] - world_offset[0], offset[1] * uniforms[1] - world_offset[1], scale * uniforms[0],
                        scale * uniforms[1], size[0] as f32, size[1] as f32];
            encoder.set_vertex_bytes(1, std::mem::size_of_val(&view) as u64, view.as_ptr().cast());
            encoder.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
            encoder.end_encoding();
        }
        if trace {
            if format == metal::MTLPixelFormat::RGBA16Float {
                viewport_capture::readback(&output, commands, "trail-world-metal.rgbah", 8);
            } else {
                viewport_capture::readback(&output, commands, "trail-root-metal.bgra", 4);
            }
        }
        if capture {
            if format == metal::MTLPixelFormat::RGBA16Float {
                viewport_capture::readback(&output, commands, "world-metal.rgba16f", 8);
            } else {
                viewport_capture::readback(&output, commands, "root-metal.bgra8", 4);
                viewport_capture::record_geometry(size, [source.width(), source.height()], uniforms);
            }
        }
        input = output;
    }
    Some(input)
}

impl Uniforms {
    pub(super) fn filter(
        &mut self,
        texture: &TextureRef,
        commands: &CommandBufferRef,
        sparks: &[sparks::Instance],
        bounds: Bounds<Pixels>,
        backing: f32,
        scale: f32,
    ) -> Option<Texture> {
        let device = texture.device();
        let pipeline = pipelines(device)?;
        let [_, _, w, h] = self.output;
        if w < 1. || h < 1. {
            return None;
        }
        let desc = metal::TextureDescriptor::new();
        desc.set_width(w as u64);
        desc.set_height(h as u64);
        desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        desc.set_usage(metal::MTLTextureUsage::ShaderRead | metal::MTLTextureUsage::ShaderWrite);
        desc.set_storage_mode(metal::MTLStorageMode::Private);
        let output = device.new_texture(&desc);
        self.has_sparks = u32::from(!sparks.is_empty());
        let spark_layer = if !sparks.is_empty() {
            desc.set_pixel_format(metal::MTLPixelFormat::RGBA16Float);
            desc.set_usage(
                metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead,
            );
            let layer = device.new_texture(&desc);
            let pass = metal::RenderPassDescriptor::new();
            let color = pass.color_attachments().object_at(0)?;
            color.set_texture(Some(&layer));
            color.set_load_action(metal::MTLLoadAction::Clear);
            color.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
            color.set_store_action(metal::MTLStoreAction::Store);
            let encoder = commands.new_render_command_encoder(pass);
            encoder.set_render_pipeline_state(&pipeline.sparks);
            let data = device.new_buffer_with_data(
                sparks.as_ptr().cast(),
                std::mem::size_of_val(sparks) as u64,
                metal::MTLResourceOptions::StorageModeShared,
            );
            encoder.set_vertex_buffer(0, Some(&data), 0);
            let view = [
                f32::from(bounds.left()) * backing - self.output[0],
                f32::from(bounds.top()) * backing - self.output[1],
                w,
                h,
                scale * backing,
                0.,
            ];
            encoder.set_vertex_bytes(1, std::mem::size_of_val(&view) as u64, view.as_ptr().cast());
            encoder.draw_primitives_instanced(
                metal::MTLPrimitiveType::TriangleStrip,
                0,
                4,
                sparks.len() as u64,
            );
            encoder.end_encoding();
            Some(layer)
        } else {
            None
        };
        let encoder = commands.new_compute_command_encoder();
        encoder.set_compute_pipeline_state(&pipeline.sheet);
        encoder.set_texture(0, Some(texture));
        encoder.set_texture(1, Some(&output));
        encoder.set_texture(2, Some(spark_layer.as_deref().unwrap_or(texture)));
        encoder.set_bytes(
            0,
            std::mem::size_of_val(self) as u64,
            (self as *const Self).cast(),
        );
        encoder.dispatch_thread_groups(
            MTLSize::new((w as u64).div_ceil(8), (h as u64).div_ceil(8), 1),
            MTLSize::new(8, 8, 1),
        );
        encoder.end_encoding();
        Some(output)
    }
}

#[cfg(test)]
mod tests {
    use super::{Bounds, MTLSize, Uniforms, point, px, size, sparks};
    use std::{path::Path, process::Command};
    #[test]
    fn coincident_grid_matches_two_pass_metal() {
        use metal::{MTLPixelFormat::{BGRA8Unorm, RGBA16Float}, MTLTextureUsage as Usage};
        let Some(device) = metal::Device::system_default() else { return };
        let pipelines = super::Pipelines::new(&device).unwrap();
        let queue = device.new_command_queue();
        let texture = |format, n| {
            let desc = metal::TextureDescriptor::new();
            desc.set_pixel_format(format);
            desc.set_width(n);
            desc.set_height(n);
            desc.set_storage_mode(metal::MTLStorageMode::Shared);
            desc.set_usage(Usage::ShaderRead | Usage::ShaderWrite);
            device.new_texture(&desc)
        };
        let src = texture(BGRA8Unorm, 64);
        let world = texture(RGBA16Float, 36);
        let reference = texture(BGRA8Unorm, 32);
        let direct = texture(BGRA8Unorm, 32);
        let pixels: Vec<u8> = (0..4096).flat_map(|i| {
            let a = ((i * 43) % 256) as u8;
            [a/4, a/2, a, a]
        }).collect();
        src.replace_region(metal::MTLRegion::new_2d(0, 0, 64, 64), 0, pixels.as_ptr().cast(), 256);
        let rect = Bounds::new(point(px(0.), px(0.)), size(px(32.), px(32.)));
        let sheet = Uniforms::new(None, rect, rect, 2., 1.);
        for density in [1_f32, 2.] {
            for aligned in [0., 1.] {
                let mut params = [0_f32; 32];
                params[..12].copy_from_slice(&[density, density, density, 0., 0., 0., 6./density, 8./density, 0.2, 0.24, 0.3, 1.]);
                params[16..24].copy_from_slice(&[4., 6., 5., 0., 1.5, -3., -8., aligned]);
                params[28..].copy_from_slice(&[0.3, -1.4, 1.71, 1.71]);
                let cmd = queue.new_command_buffer();
                for (pipeline, input, output, grid, with_sheet) in [
                    (&pipelines.viewport[0], &src, &world, 5, true),
                    (&pipelines.viewport[1], &world, &reference, 4, false),
                    (&pipelines.direct, &src, &direct, 4, true),
                ] {
                    let encoder = cmd.new_compute_command_encoder();
                    encoder.set_compute_pipeline_state(pipeline);
                    encoder.set_texture(0, Some(input));
                    encoder.set_texture(1, Some(output));
                    encoder.set_bytes(0, std::mem::size_of_val(&params) as u64, params.as_ptr().cast());
                    if with_sheet {
                        encoder.set_bytes(1, std::mem::size_of_val(&sheet) as u64, std::ptr::from_ref(&sheet).cast());
                    }
                    encoder.dispatch_thread_groups(MTLSize::new(grid, grid, 1), MTLSize::new(8, 8, 1));
                    encoder.end_encoding();
                }
                cmd.commit();
                cmd.wait_until_completed();
                assert_eq!(cmd.status(), metal::MTLCommandBufferStatus::Completed);
                let read = |texture: &metal::TextureRef| {
                    let mut bytes = vec![0u8; 32 * 32 * 4];
                    texture.get_bytes(bytes.as_mut_ptr().cast(), 128, metal::MTLRegion::new_2d(0, 0, 32, 32), 0);
                    bytes
                };
                let expected = read(&reference);
                assert!(expected.iter().any(|v| *v > 64));
                let delta = expected.iter().zip(read(&direct)).map(|(a,b)| a.abs_diff(b)).max().unwrap();
                assert!(delta <= 1, "density={density} aligned={aligned} max channel error={delta}");
            }
        }
    }

    fn frozen_sparks(device: &metal::DeviceRef, w: u32, h: u32, backing_alpha: u8) -> Vec<u8> {
        let queue = device.new_command_queue();
        let cmd = queue.new_command_buffer();
        let desc = metal::TextureDescriptor::new();
        desc.set_width(w as u64);
        desc.set_height(h as u64);
        desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        desc.set_storage_mode(metal::MTLStorageMode::Shared);
        desc.set_usage(metal::MTLTextureUsage::ShaderRead);
        let source = device.new_texture(&desc);
        let backing = [0u8, 0, 0, backing_alpha].repeat((w * h) as usize);
        source.replace_region(
            metal::MTLRegion::new_2d(0, 0, w as u64, h as u64),
            0,
            backing.as_ptr().cast(),
            w as u64 * 4,
        );
        let rect = Bounds::new(point(px(0.), px(0.)), size(px(w as f32), px(h as f32)));
        let sparks: Vec<_> = [-1.15f32, -0.35, 0.55]
            .iter()
            .enumerate()
            .map(|(i, a)| sparks::Instance {
                position_velocity: [48. + i as f32 * 80., 64., 650. * a.cos(), 650. * a.sin()],
                size_age_seed_unit: [2.4, [0.06, 0.45, 0.75][i], [0.125, 0.375, 0.625][i], 1.],
                tint: [0.5, 0.68, 0.84, 0.8],
            })
            .collect();
        let output = Uniforms::new(None, rect, rect, 1., 1.)
            .filter(&source, cmd, &sparks, rect, 1., 1.)
            .unwrap();
        let n = (w * h * 4) as u64;
        let result = device.new_buffer(n, metal::MTLResourceOptions::StorageModeShared);
        let blit = cmd.new_blit_command_encoder();
        blit.copy_from_texture_to_buffer(
            &output,
            0,
            0,
            metal::MTLOrigin::default(),
            MTLSize::new(w as u64, h as u64, 1),
            &result,
            0,
            w as u64 * 4,
            n,
            metal::MTLBlitOption::empty(),
        );
        blit.end_encoding();
        cmd.commit();
        cmd.wait_until_completed();
        assert_eq!(cmd.status(), metal::MTLCommandBufferStatus::Completed);
        unsafe { std::slice::from_raw_parts(result.contents().cast::<u8>(), n as usize) }.to_vec()
    }

    #[test]
    fn transparent_sparks_preserve_premultiplied_srgb_at_low_alpha() {
        let Some(device) = metal::Device::system_default() else { return };
        let clear = frozen_sparks(&device, 256, 128, 0);
        let black = frozen_sparks(&device, 256, 128, 255);
        let mut halo_pixels = 0;
        for (pixel, opaque) in clear.chunks_exact(4).zip(black.chunks_exact(4)) {
            let alpha = f64::from(pixel[3]) / 255.;
            assert!(pixel[..3].iter().all(|channel| *channel <= pixel[3]));
            if !(8..=80).contains(&pixel[3]) { continue; }
            for i in 0..3 {
                // Opaque black gives the premultiplied linear light in sRGB encoding.
                let encoded = f64::from(opaque[i]) / 255.;
                let linear = if encoded <= 0.04045 { encoded / 12.92 } else { ((encoded + 0.055) / 1.055).powf(2.4) };
                let straight = linear / alpha;
                let srgb = if straight <= 0.0031308 { straight * 12.92 } else { 1.055 * straight.powf(1. / 2.4) - 0.055 };
                assert!((f64::from(pixel[i]) - srgb * alpha * 255.).abs() <= 2., "clear {pixel:?}, black {opaque:?}");
            }
            halo_pixels += 1;
        }
        assert!(halo_pixels >= 32, "Expected low-alpha spark coverage, found {halo_pixels}");
    }

    #[test]
    #[ignore = "requires the Godot graphical renderer and a Metal device"]
    fn compare_frozen_sparks_with_godot() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = tempfile::tempdir().unwrap();
        let reference = dir.path().join("godot.png");
        let status = Command::new("godot")
            .arg("--path")
            .arg(root.join("frontends/godot/project"))
            .arg("--script")
            .arg(root.join("tests/gpui/spark_reference.gd"))
            .env("GRAFFITTY_SPARK_REFERENCE", &reference)
            .status()
            .unwrap();
        assert!(status.success());
        let expected = image::open(reference).unwrap().to_rgb8();
        let (w, h) = expected.dimensions();
        let device = metal::Device::system_default().unwrap();
        let raw = frozen_sparks(&device, w, h, 255);
        let mut different = 0;
        let mut max = 0;
        for (bgra, rgb) in raw.chunks_exact(4).zip(expected.pixels()) {
            let delta = (0..3).map(|i| bgra[2 - i].abs_diff(rgb[i])).max().unwrap();
            different += usize::from(delta != 0);
            max = max.max(delta);
        }
        if let Some(dir) = std::env::var_os("GRAFFITTY_TEST_EVIDENCE") {
            let gpu = image::RgbImage::from_fn(w, h, |x, y| {
                let i = ((y * w + x) * 4) as usize;
                image::Rgb([raw[i + 2], raw[i + 1], raw[i]])
            });
            gpu.save(Path::new(&dir).join("gpui-sparks.png")).unwrap();
            expected
                .save(Path::new(&dir).join("godot-sparks.png"))
                .unwrap();
        }
        assert_eq!(
            different, 0,
            "{different} pixels differ, maximum channel error {max}"
        );
    }
}
