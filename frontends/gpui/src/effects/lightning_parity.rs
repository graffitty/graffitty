//! `lightning.wgsl` must render what Godot's `cursor_lightning.gdshaderinc`
//! renders.
//!
//! - Every platform pins the Godot source. A Godot edit fails the pin until
//!   the WGSL port follows it and the GPU check passes on a Mac.
//! - macos-wgpu renders fixed bolts through both shaders on one GPU and
//!   allows at most 2/255 sRGB per channel.
//!
//! The Godot side compiles without fast math. `hash11` turns one float ulp of
//! its input into a sub-pixel shift of the middle fork, so fast-math builds of
//! the same Godot source (the native Metal `sheet_filter.rs`) move a few fork
//! edge pixels by up to 72/255. That is compiler rounding, not port drift.

const GODOT: &str = include_str!("../../../godot/project/scenes/cursor_lightning.gdshaderinc");
const GODOT_SHA256: &str = "fca9f634cc49c41adf9a7499a46f20bdf63b4cab1b22b43882edc094a3102feb";

#[test]
fn godot_lightning_source_is_pinned() {
    use sha2::{Digest, Sha256};
    let source = GODOT.replace("\r\n", "\n");
    let hash: String = Sha256::digest(source.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        hash, GODOT_SHA256,
        "cursor_lightning.gdshaderinc changed: port the edit to lightning.wgsl, run this module's \
         GPU test with `--features macos-wgpu` on a Mac, then update GODOT_SHA256"
    );
}

#[cfg(all(target_os = "macos", not(native_metal)))]
mod gpu {
    use gpui_wgpu::wgpu;

    const PORT: &str = include_str!("lightning.wgsl");
    const W: u32 = 256;
    const H: u32 = 128;

    /// Uniforms of the probe entry points below; colors are linear.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Case {
        centers: [f32; 4],
        /// seed, age, jaggedness, core width
        shape: [f32; 4],
        /// glow width
        extra: [f32; 4],
        core: [f32; 4],
        glow: [f32; 4],
    }

    fn srgb_to_linear(c: f32) -> f32 {
        if c < 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    }

    fn srgb8(linear: f32) -> i32 {
        let c = linear.clamp(0., 1.);
        let s = if c < 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 };
        (s * 255.).round() as i32
    }

    /// Effects.gd defaults (core #ffb929, glow #bd0000, jaggedness .085, core
    /// 1.15, glow 5.5) plus edge cases. Centers are y-up terminal pixels.
    fn cases() -> Vec<(&'static str, Case)> {
        let hex = |h: u32| {
            let c = |s: u32| srgb_to_linear(((h >> s) & 255) as f32 / 255.);
            [c(16), c(8), c(0), 1.]
        };
        let (core, glow) = (hex(0xffb929), hex(0xbd0000));
        let case = |centers, seed: f32, age, jag, core_width, glow_width| Case {
            centers,
            shape: [seed * 0.013, age, jag, core_width],
            extra: [glow_width, 0., 0., 0.],
            core,
            glow,
        };
        vec![
            ("default-fresh", case([20., -40., 230., -90.], 7., 0., 0.085, 1.15, 5.5)),
            ("default-mid", case([20., -40., 230., -90.], 7., 0.35, 0.085, 1.15, 5.5)),
            ("default-late", case([20., -40., 230., -90.], 7., 0.8, 0.085, 1.15, 5.5)),
            ("vertical", case([128., -8., 128., -120.], 123., 0.1, 0.085, 1.15, 5.5)),
            ("short", case([100., -60., 112., -64.], 3., 0.2, 0.085, 1.15, 5.5)),
            ("same-point", case([100., -60., 100., -60.], 5., 0.2, 0.085, 1.15, 5.5)),
            ("jagged-wide", case([10., -100., 246., -20.], 991., 0.05, 0.3, 3., 12.)),
            ("large-seed", case([30., -30., 200., -100.], 4_000_000., 0.15, 0.085, 1.15, 5.5)),
        ]
    }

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

    /// Godot's shader as MSL with `sheet_filter.rs`'s defines, fast math off.
    fn godot_render(cases: &[(&str, Case)]) -> Vec<Vec<f32>> {
        use metal::*;
        let device = Device::system_default().expect("Metal device");
        let source = format!(
            "#include <metal_stdlib>\nusing namespace metal;\n#define vec2 float2\n#define vec3 float3\n\
             #define vec4 float4\n#define atan(y,x) atan2(y,x)\n{}\n{}",
            super::GODOT,
            r#"
struct Case { float4 centers, shape, extra, core, glow; };
struct V { float4 position [[position]]; };
vertex V probe_vertex(uint id [[vertex_id]]) {
    float2 uv = float2(id & 1, id >> 1);
    return { float4(uv * float2(2, -2) + float2(-1, 1), 0, 1) };
}
fragment float4 probe_fragment(V in [[stage_in]], constant Case& c [[buffer(0)]]) {
    return lightning_ink(in.position.xy * float2(1, -1), c.centers.xy, c.centers.zw, c.shape.x, c.shape.y,
        c.shape.z, c.shape.w, c.extra.x, c.core.rgb, c.glow.rgb);
}
"#
        );
        let options = CompileOptions::new();
        options.set_fast_math_enabled(false);
        let lib = device.new_library_with_source(&source, &options).expect("Godot lightning as MSL");
        let desc = RenderPipelineDescriptor::new();
        desc.set_vertex_function(Some(&lib.get_function("probe_vertex", None).unwrap()));
        desc.set_fragment_function(Some(&lib.get_function("probe_fragment", None).unwrap()));
        desc.color_attachments().object_at(0).unwrap().set_pixel_format(MTLPixelFormat::RGBA32Float);
        let pipeline = device.new_render_pipeline_state(&desc).expect("Godot pipeline");
        let queue = device.new_command_queue();
        cases
            .iter()
            .map(|(_, case)| {
                let td = TextureDescriptor::new();
                td.set_width(W.into());
                td.set_height(H.into());
                td.set_pixel_format(MTLPixelFormat::RGBA32Float);
                td.set_usage(MTLTextureUsage::RenderTarget);
                td.set_storage_mode(MTLStorageMode::Shared);
                let texture = device.new_texture(&td);
                let pass = RenderPassDescriptor::new();
                let attachment = pass.color_attachments().object_at(0).unwrap();
                attachment.set_texture(Some(&texture));
                attachment.set_load_action(MTLLoadAction::Clear);
                attachment.set_clear_color(MTLClearColor::new(0., 0., 0., 0.));
                attachment.set_store_action(MTLStoreAction::Store);
                let buffer = queue.new_command_buffer();
                let encoder = buffer.new_render_command_encoder(pass);
                encoder.set_render_pipeline_state(&pipeline);
                encoder.set_fragment_bytes(0, size_of::<Case>() as u64, (case as *const Case).cast());
                encoder.draw_primitives(MTLPrimitiveType::TriangleStrip, 0, 4);
                encoder.end_encoding();
                buffer.commit();
                buffer.wait_until_completed();
                let mut out = vec![0f32; (W * H * 4) as usize];
                texture.get_bytes(out.as_mut_ptr().cast(), (W * 16).into(), MTLRegion::new_2d(0, 0, W.into(), H.into()), 0);
                out
            })
            .collect()
    }

    /// The WGSL port through wgpu, same grid and entry point shape.
    fn port_render(cases: &[(&str, Case)]) -> Vec<Vec<f32>> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = block_on(instance.request_adapter(&Default::default())).expect("wgpu adapter");
        let (device, queue) = block_on(adapter.request_device(&Default::default())).expect("wgpu device");
        let source = format!(
            "{PORT}\n{}",
            r#"
struct Case { centers: vec4<f32>, shape: vec4<f32>, extra: vec4<f32>, core: vec4<f32>, glow: vec4<f32> };
@group(0) @binding(2) var<uniform> probe: Case;
@vertex
fn probe_vertex(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(id & 1u), f32(id >> 1u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}
@fragment
fn probe_fragment(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    return lightning_ink(pos.xy * vec2<f32>(1.0, -1.0), probe.centers.xy, probe.centers.zw, probe.shape.x,
        probe.shape.y, probe.shape.z, probe.shape.w, probe.extra.x, probe.core.rgb, probe.glow.rgb);
}
"#
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lightning parity"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("lightning parity"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("probe_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("probe_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba32Float,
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
        let extent = wgpu::Extent3d { width: W, height: H, depth_or_array_layers: 1 };
        cases
            .iter()
            .map(|(_, case)| {
                let bytes = unsafe { std::slice::from_raw_parts((case as *const Case).cast::<u8>(), size_of::<Case>()) };
                let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: bytes.len() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                queue.write_buffer(&uniform, 0, bytes);
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[wgpu::BindGroupEntry { binding: 2, resource: uniform.as_entire_binding() }],
                });
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: extent,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba32Float,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let view = texture.create_view(&Default::default());
                let readback = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: (W * H * 16).into(),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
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
                            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw(0..4, 0..1);
                }
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback,
                        layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(W * 16), rows_per_image: None },
                    },
                    extent,
                );
                queue.submit([encoder.finish()]);
                readback.slice(..).map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
                device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
                let data = readback.slice(..).get_mapped_range().expect("mapped readback");
                data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
            })
            .collect()
    }

    #[test]
    fn wgsl_port_matches_godot_lightning() {
        let cases = cases();
        let (godot, port) = (godot_render(&cases), port_render(&cases));
        for (((name, _), godot), port) in cases.iter().zip(&godot).zip(&port) {
            let lit = godot.chunks_exact(4).filter(|p| p[3] > 0.01).count();
            assert!(lit > 100, "{name}: Godot bolt drew only {lit} pixels");
            let (worst, at) = (0..godot.len())
                .map(|i| ((srgb8(godot[i]) - srgb8(port[i])).abs(), i / 4))
                .max()
                .unwrap();
            assert!(
                worst <= 2,
                "{name}: lightning.wgsl differs from Godot by {worst}/255 at ({}, {}): Godot {:?}, wgsl {:?}",
                at as u32 % W,
                at as u32 / W,
                &godot[at * 4..at * 4 + 4],
                &port[at * 4..at * 4 + 4],
            );
        }
    }

    /// Premultiplied linear RGBA at the bolt's start pixel, recorded from
    /// Godot's shader. Catches a harness that renders nothing or the wrong
    /// coordinates for both shaders at once.
    #[test]
    fn godot_reference_pixels_hold() {
        let expected = [
            ("default-fresh", [0.886_353_9, 0.405_758_8, 0.018_545_3, 0.934_605_1]),
            ("default-late", [0.013_769_3, 0.004_906_1, 0.000_224_2, 0.017_298_4]),
            ("jagged-wide", [0.725_718_1, 0.311_353_9, 0.014_230_5, 0.806_737_5]),
        ];
        let cases: Vec<_> = cases().into_iter().filter(|(name, _)| expected.iter().any(|(e, _)| e == name)).collect();
        for ((name, case), image) in cases.iter().zip(godot_render(&cases)) {
            let [x, y] = [case.centers[0] as u32, (-case.centers[1]) as u32];
            let i = ((y * W + x) * 4) as usize;
            let want = expected.iter().find(|(e, _)| e == name).unwrap().1;
            for c in 0..4 {
                assert!((image[i + c] - want[c]).abs() < 2e-3, "{name}: Godot start pixel {:?}, recorded {want:?}", &image[i..i + 4]);
            }
        }
    }
}
