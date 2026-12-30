//! The Cmd+B / fit stretch on wgpu (Android, Linux, Windows, macOS wgpu):
//! `render::stretch` of dock_slide, with dock_slide.wgsl via `layer_pass_wgpu`.
use super::Scaling;
use crate::layer_pass_wgpu::{self as pass, Cache};
use gpui_wgpu::{LayerCommands, wgpu};

thread_local! {
    static PASS: Cache = const { Cache::new(None) };
}

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) fn sweep_targets(now: std::time::Instant) -> bool {
    pass::sweep_cache(&PASS, now)
}

pub fn clear_cache() {
    let unlocked = PASS.with(|cached| cached.try_borrow_mut().is_ok());
    if unlocked {
        pass::clear(&PASS);
    }
}

pub fn clear_targets() {
    let unlocked = PASS.with(|cached| cached.try_borrow_mut().is_ok());
    if unlocked {
        pass::clear_targets(&PASS);
    }
}

fn target_size(frame: [f32; 4], backing: f32) -> [u32; 2] {
    [
        (frame[2] * backing).round().max(1.) as u32,
        (frame[3] * backing).round().max(1.) as u32,
    ]
}

fn uniforms(scaling: Scaling, backdrop: [f32; 4], backing: f32) -> [[f32; 4]; 5] {
    // frame, source, dest, [backing, 0, 0, 0], then the premultiplied backdrop.
    [scaling.frame, scaling.source, scaling.dest, [backing, 0., 0., 0.], backdrop]
}

/// A workspace image in its capture's encoding (`LayerTexture::is_linear_light`),
/// bound to the `wgpu::Device` that owns `texture`.
#[derive(Clone)]
pub struct Kept {
    pub device: wgpu::Device,
    pub texture: wgpu::Texture,
    pub linear: bool,
}

impl Kept {
    pub fn of(commands: &LayerCommands, layer: &gpui::LayerTexture) -> Option<Self> {
        Some(Self {
            device: commands.device().clone(),
            texture: commands.texture(layer)?.clone(),
            linear: layer.is_linear_light(),
        })
    }

    fn texture_on(&self, device: &wgpu::Device) -> Option<&wgpu::Texture> {
        (self.device == *device).then_some(&self.texture)
    }
}

fn decode(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn encode(l: f32) -> f32 {
    let l = l.max(0.);
    if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
}

/// The premultiplied display `backdrop` in the workspace's encoding. A
/// linear-light capture stores `encode(L * a)`, as a linear-light quad would.
fn encoded_backdrop(backdrop: [f32; 4], linear: bool) -> [f32; 4] {
    let a = backdrop[3];
    if !linear || a <= 0. || a >= 1. {
        return backdrop;
    }
    let [r, g, b] = [0, 1, 2].map(|i| encode(decode(backdrop[i] / a) * a));
    [r, g, b, a]
}

/// The workspace with the source rectangle stretched into dest, and the
/// premultiplied `backdrop` around it.
///
/// The pass copies texels, so the output keeps the workspace's encoding and
/// its linear-light tag. Untagged, a linear-light capture would composite in
/// display space and translucent panes would change colour while Cmd+B slides.
pub fn stretch(commands: &LayerCommands, image: &Kept, scaling: Scaling, backdrop: [f32; 4], backing: f32) -> Option<gpui::LayerTexture> {
    let source = image.texture_on(commands.device())?;
    let uniforms = uniforms(scaling, encoded_backdrop(backdrop, image.linear), backing);
    let size = target_size(scaling.frame, backing);
    pass::run(&PASS, "dock_slide", include_str!("dock_slide.wgsl"), commands, source, &uniforms, size)
        .map(|layer| layer.with_linear_light(image.linear))
}

#[cfg(test)]
mod tests {
    use super::{Scaling, encoded_backdrop, target_size, uniforms};

    #[test]
    fn clear_targets_and_clear_cache_are_safe_when_empty() {
        super::clear_targets();
        super::clear_cache();
        assert!(super::PASS.with_borrow(Option::is_none));
    }

    #[test]
    fn kept_texture_rejects_foreign_device_after_replacement() {
        use super::{Kept, wgpu};

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let Ok(adapter) = gpui::block_on(instance.request_adapter(&Default::default())) else { return };
        let Ok((first, _)) = gpui::block_on(adapter.request_device(&Default::default())) else { return };
        let Ok((second, _)) = gpui::block_on(adapter.request_device(&Default::default())) else { return };
        let texture = first.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let kept = Kept { device: first.clone(), texture, linear: false };
        assert!(kept.texture_on(&first).is_some());
        assert!(kept.texture_on(&second).is_none());
    }

    #[test]
    fn target_size_rounds_and_clamps_to_one_pixel() {
        assert_eq!(target_size([0., 32., 1000., 600.], 2.), [2000, 1200]);
        assert_eq!(target_size([0., 32., 333.4, 200.6], 1.5), [500, 301]);
        assert_eq!(target_size([0., 0., 0., -10.], 2.), [1, 1]);
    }

    #[test]
    fn uniforms_match_wgsl_slide_rects_layout() {
        let scaling = Scaling {
            frame: [0., 32., 1000., 600.],
            source: [200., 32., 800., 500.],
            dest: [100., 32., 900., 550.],
        };
        let backdrop = [0.2, 0.1, 0.4, 0.4];
        let u = uniforms(scaling, backdrop, 2.5);
        assert_eq!(std::mem::size_of_val(&u), 80);
        assert_eq!(u, [scaling.frame, scaling.source, scaling.dest, [2.5, 0., 0., 0.], backdrop]);
    }

    #[test]
    fn display_captures_keep_the_quad_backdrop() {
        let backdrop = [0.2, 0.1, 0.4, 0.4];
        assert_eq!(encoded_backdrop(backdrop, false), backdrop);
    }

    #[test]
    fn linear_captures_store_the_backdrop_as_linear_light() {
        // Opaque and empty fills read the same in either encoding.
        assert_eq!(encoded_backdrop([0.2, 0.3, 0.4, 1.], true), [0.2, 0.3, 0.4, 1.]);
        assert_eq!(encoded_backdrop([0.; 4], true), [0.; 4]);
        // Straight 0.5 at alpha 0.5: encode(decode(0.5) * 0.5), not 0.25.
        let [r, g, b, a] = encoded_backdrop([0.25, 0.25, 0., 0.5], true);
        assert!((r - 0.3608).abs() < 1e-3 && (g - r).abs() < 1e-6, "r={r} g={g}");
        assert_eq!((b, a), (0., 0.5));
        // Round trip: the linear compositor decodes exactly the premultiplied light.
        for straight in [0.02_f32, 0.1, 0.5, 0.9] {
            for alpha in [0.25_f32, 0.85] {
                let stored = encoded_backdrop([straight * alpha, 0., 0., alpha], true)[0];
                let light = super::decode(stored);
                assert!((light - super::decode(straight) * alpha).abs() < 1e-5, "{straight} @ {alpha}");
            }
        }
    }

    /// The offscreen WGSL pass keeps the
    /// captured pre-slide workspace even after the live workspace reflows,
    /// fills mid-slide gaps with full and partial-opacity backdrops, and stays
    /// scoped below `frame[1]` so the tab bar rows stay untouched.
    #[test]
    fn wgpu_pass_stretches_keeps_capture_and_fills_gaps_for_full_and_partial_opacity() {
        use super::{pass, wgpu};

        let instance = gpui_wgpu::WgpuContext::instance(None);
        let Ok(adapter) = gpui::block_on(instance.request_adapter(&Default::default())) else { return };
        let Ok((device, queue)) = gpui::block_on(adapter.request_device(&Default::default())) else { return };

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("dock_slide_test"),
            source: wgpu::ShaderSource::Wgsl(include_str!("dock_slide.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("dock_slide_test"),
            layout: None,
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // 64x16 window texture (64 * 4 = 256 bytes/row = COPY_BYTES_PER_ROW_ALIGNMENT):
        // rows 0..4 are the tab bar above `frame[1] = 4`, rows 4..16 are the workspace.
        let win_size = [64u32, 16];
        let frame = [0., 4., 64., 12.];
        let out_size = target_size(frame, 1.);
        assert_eq!(out_size, [64, 12], "filter target stays below the tab bar");

        let make_tex = |[width, height]: [u32; 2]| {
            device.create_texture(&wgpu::TextureDescriptor {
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
        };
        let upload = |texture: &wgpu::Texture, pixels: &[u8]| {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(win_size[0] * 4), rows_per_image: None },
                wgpu::Extent3d { width: win_size[0], height: win_size[1], depth_or_array_layers: 1 },
            );
        };
        let run_pass = |source: &wgpu::Texture, scaling: Scaling, backdrop: [f32; 4], linear: bool| -> Vec<u8> {
            let target = make_tex(out_size);
            let u = uniforms(scaling, encoded_backdrop(backdrop, linear), 1.);
            let bytes: Vec<u8> = u.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: bytes.len() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, &bytes);
            let input_view = source.create_view(&Default::default());
            let output_view = target.create_view(&Default::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&input_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
                ],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(out_size[0] * out_size[1] * 4),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            pass::encode_pass(&mut encoder, "dock_slide", &pipeline, &group, &output_view, out_size, None);
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &target,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(out_size[0] * 4),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d { width: out_size[0], height: out_size[1], depth_or_array_layers: 1 },
            );
            queue.submit([encoder.finish()]);
            readback.slice(..).map_async(wgpu::MapMode::Read, |result| result.expect("map readback"));
            device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).expect("poll");
            let data = readback.slice(..).get_mapped_range().expect("mapped readback");
            data.to_vec()
        };

        let before_pixels: Vec<u8> = (0..win_size[1])
            .flat_map(|y| {
                (0..win_size[0]).flat_map(move |x| {
                    if y < 4 {
                        [0u8, 255, 255, 255]
                    } else {
                        [(x * 4) as u8, 20, 200, 255]
                    }
                })
            })
            .collect();
        let reflowed_pixels: Vec<u8> = (0..win_size[1])
            .flat_map(|y| {
                (0..win_size[0]).flat_map(move |_| {
                    if y < 4 {
                        [0u8, 255, 255, 255]
                    } else {
                        [0u8, 255, 0, 255]
                    }
                })
            })
            .collect();

        let reserved = [16., 0., 0., 4.];
        let midway = [8., 0., 0., 2.];
        let near = |a: &[u8], b: [u8; 4]| a.iter().zip(b).all(|(&x, y)| x.abs_diff(y) <= 1);

        for (opacity, linear) in [(1.0_f32, false), (0.35_f32, false), (0.35_f32, true)] {
            let live = make_tex(win_size);
            let frozen = make_tex(win_size);
            upload(&live, &before_pixels);
            let mut copy = device.create_command_encoder(&Default::default());
            copy.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &live,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &frozen,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d { width: win_size[0], height: win_size[1], depth_or_array_layers: 1 },
            );
            queue.submit([copy.finish()]);

            let backdrop = super::super::premultiplied(gpui::Rgba { r: 0.8, g: 0.4, b: 0.2, a: opacity });
            let expected_bg = encoded_backdrop(backdrop, linear).map(|c| (c * 255.).round() as u8);

            // Capture frame: identity over the reserved main area, backdrop in gaps.
            let first = run_pass(&frozen, Scaling::new(frame, reserved, reserved), backdrop, linear);
            for y in 0..out_size[1] {
                for x in 0..out_size[0] {
                    let i = ((y * out_size[0] + x) * 4) as usize;
                    if x >= 16 && y < 8 {
                        assert!(
                            near(&first[i..i + 4], [(x * 4) as u8, 20, 200, 255]),
                            "opacity {opacity} linear {linear} capture ({x},{y}) = {:?}",
                            &first[i..i + 4]
                        );
                    } else {
                        assert!(
                            near(&first[i..i + 4], expected_bg),
                            "opacity {opacity} linear {linear} capture gap ({x},{y}) = {:?} vs {expected_bg:?}",
                            &first[i..i + 4]
                        );
                    }
                }
            }

            // Live workspace reflows to green: held copy keeps pre-slide content
            // stretched from `source` to `dest`, while resumed live pass shows
            // green in dest and backdrop in gaps.
            upload(&live, &reflowed_pixels);
            let held_scaling = Scaling {
                frame,
                source: super::super::main_rect(frame, reserved),
                dest: super::super::main_rect(frame, midway),
            };
            let held_mid = run_pass(&frozen, held_scaling, backdrop, linear);
            let live_mid = run_pass(&live, Scaling::new(frame, [0.; 4], midway), backdrop, linear);
            for y in 0..out_size[1] {
                for x in 0..out_size[0] {
                    let i = ((y * out_size[0] + x) * 4) as usize;
                    if x >= 8 && y < 10 {
                        // At y = 0 linear filtering samples q.y = 4.4 (0.1 px above the frame[1] = 4 seam).
                        let max_green = if y == 0 { 60 } else { 22 };
                        assert!(
                            held_mid[i + 1] <= max_green && held_mid[i + 2] >= 198 && held_mid[i + 3] == 255,
                            "opacity {opacity} linear {linear} held ({x},{y}) leaked reflow or tab bar: {:?}",
                            &held_mid[i..i + 4]
                        );
                        if y > 0 {
                            let [sx, _] = held_scaling
                                .sample_point([frame[0] + x as f32 + 0.5, frame[1] + y as f32 + 0.5])
                                .expect("inside dest");
                            let expected_red = 4. * (sx - 0.5).clamp(0., (win_size[0] - 1) as f32);
                            assert!(
                                (held_mid[i] as f32 - expected_red).abs() <= 2.,
                                "opacity {opacity} linear {linear} held ({x},{y}) red={} vs stretched {expected_red}",
                                held_mid[i]
                            );
                        }
                        assert!(
                            near(&live_mid[i..i + 4], [0, 255, 0, 255]),
                            "opacity {opacity} linear {linear} resumed ({x},{y}) = {:?}",
                            &live_mid[i..i + 4]
                        );
                    } else {
                        assert!(
                            near(&held_mid[i..i + 4], expected_bg),
                            "opacity {opacity} linear {linear} held gap ({x},{y}) = {:?} vs {expected_bg:?}",
                            &held_mid[i..i + 4]
                        );
                        assert!(
                            near(&live_mid[i..i + 4], expected_bg),
                            "opacity {opacity} linear {linear} resumed gap ({x},{y}) = {:?} vs {expected_bg:?}",
                            &live_mid[i..i + 4]
                        );
                    }
                }
            }
        }
    }
}
