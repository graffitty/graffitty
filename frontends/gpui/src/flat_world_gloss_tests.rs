//! Flat 3D content gloss must match Godot's `terminal_sheet_common.gdshaderinc`:
//! `lit += content_gloss·lean³·0.12·ink.a`, then premultiplied by `ink.a`, in
//! linear light. Gaps with no coverage stay untouched.
//!
//! - Renders through `Wall::uniforms` and the real wall pass, then reads back.
//! - A front camera (`flat_base_frame`) maps output pixels 1:1 onto the canvas,
//!   so the gloss lean is known per pixel. `Wall.tilt` drives only the gloss.
//! - Covers canvas alpha 0, 0.5 and 1 on both source tags: premultiplied sRGB
//!   and sRGB-encoded premultiplied linear (`LinearLight`).
//!
//! Included from `flat_world_wgpu.rs` as a macOS/Windows DX12 (`wgpu_renderer`) GPU test module.

use super::super::{ResolvedLens, Wall};
use super::*;
use graffitty_scene_core::{glam::Vec2, sheet_projection::flat_base_frame};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SIZE: [u32; 2] = [64, 32];
/// 8-bit tolerance for the sharp pass (sRGB round trips, pixel-centre lean).
const SHARP: f64 = 2.;
/// The blurred pass also carries the pyramid's rounding.
const BLURRED: f64 = 3.;

/// Gloss runs along x: `lean = (p.x·tilt.y + p.y·tilt.x)·2 + 0.5 = u`.
const ALONG_X: Vec2 = Vec2::new(0., 0.25);
/// Gloss runs along y: `lean = v`.
const ALONG_Y: Vec2 = Vec2::new(0.25, 0.);

/// One canvas fill per alpha, per source tag.
struct Case {
    label: &'static str,
    linear_light: bool,
    bytes: [u8; 4],
}

const CASES: [Case; 6] = [
    Case {
        label: "premul sRGB, alpha 0",
        linear_light: false,
        bytes: [0, 0, 0, 0],
    },
    Case {
        label: "premul sRGB, alpha 0.5",
        linear_light: false,
        bytes: [64, 32, 100, 128],
    },
    Case {
        label: "premul sRGB, alpha 1",
        linear_light: false,
        bytes: [128, 64, 200, 255],
    },
    Case {
        label: "linear light, alpha 0",
        linear_light: true,
        bytes: [0, 0, 0, 0],
    },
    // Bright translucent linear light keeps rgb > alpha.
    Case {
        label: "linear light, alpha 0.5",
        linear_light: true,
        bytes: [44, 130, 187, 128],
    },
    Case {
        label: "linear light, alpha 1",
        linear_light: true,
        bytes: [128, 64, 200, 255],
    },
];

fn test_device() -> (wgpu::Device, wgpu::Queue) {
    let instance = gpui_wgpu::WgpuContext::instance(None);
    let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
    gpui::block_on(adapter.request_device(&Default::default())).unwrap()
}

fn padded_row(width: u32) -> u32 {
    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

fn upload_fill(device: &wgpu::Device, queue: &wgpu::Queue, colour: [u8; 4]) -> wgpu::Texture {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("flat_world_gloss_source"),
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let row = padded_row(SIZE[0]);
    let mut data = vec![0u8; (row * SIZE[1]) as usize];
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            data[(y * row + x * 4) as usize..][..4].copy_from_slice(&colour);
        }
    }
    let layout = wgpu::TexelCopyBufferLayout {
        bytes_per_row: Some(row),
        ..Default::default()
    };
    queue.write_texture(tex.as_image_copy(), &data, layout, tex.size());
    tex
}

/// Tightly packed RGBA rows.
fn read_rgba(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture) -> Vec<u8> {
    let (w, h) = (tex.width(), tex.height());
    let row = padded_row(w);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("flat_world_gloss_readback"),
        size: u64::from(row * h),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let layout = wgpu::TexelCopyBufferLayout {
        bytes_per_row: Some(row),
        ..Default::default()
    };
    encoder.copy_texture_to_buffer(
        tex.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout,
        },
        tex.size(),
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    let timeout = std::time::Duration::from_secs(10);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(timeout),
        })
        .unwrap();
    rx.recv_timeout(timeout).unwrap().unwrap();
    let mapped = buffer.slice(..).get_mapped_range().unwrap();
    mapped
        .chunks(row as usize)
        .flat_map(|r| &r[..(w * 4) as usize])
        .copied()
        .collect()
}

fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
    bytes[((y * SIZE[0] + x) * 4) as usize..][..4]
        .try_into()
        .unwrap()
}

/// A front-facing wall: output pixel (x, y) shows canvas uv ((x+½)/w, (y+½)/h).
fn front_wall(content_gloss: f32, tilt: Vec2, blur: f32) -> Uniforms {
    let size = Vec2::new(SIZE[0] as f32, SIZE[1] as f32);
    let wall = Wall {
        tilt,
        frame: Some(flat_base_frame(size, Vec2::ZERO)),
        content_gloss,
        resolved_lens: (blur > 0.).then_some(ResolvedLens {
            focus_depth: 1.,
            blur_radius: blur,
            depth_range: 1.,
            defocus_weight: 0.,
            lens_zoom: 1.,
        }),
        ..Wall::default()
    };
    wall.uniforms(size, [0., 0., size.x, size.y], [size.x, size.y])
}

fn render(gpu: &(wgpu::Device, wgpu::Queue), case: &Case, uniforms: &Uniforms) -> Vec<u8> {
    let (device, queue) = gpu;
    let source = upload_fill(device, queue, case.bytes);
    let mut state = State::new(device, FORMAT, blur_format(false));
    let out = state.render_linear(queue, &source, SIZE, uniforms, case.linear_light);
    read_rgba(device, queue, &out)
}

fn srgb_to_linear(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f64) -> f64 {
    let c = c.max(0.);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    }
}

/// Godot's result for one canvas pixel, re-encoded in the source's tag, 0..255.
fn godot(case: &Case, content_gloss: f64, lean: f64) -> [f64; 4] {
    shaded(case, content_gloss, lean, 1.)
}

fn shaded(case: &Case, content_gloss: f64, lean: f64, gain: f64) -> [f64; 4] {
    let a = f64::from(case.bytes[3]) / 255.;
    if a <= 1e-5 {
        return [0.; 4];
    }
    let sheen = content_gloss * lean.clamp(0., 1.).powi(3) * 0.12;
    let channel = |byte: u8| {
        let stored = f64::from(byte) / 255.;
        // Premultiplied linear coverage of this channel.
        let linear = if case.linear_light {
            srgb_to_linear(stored)
        } else {
            srgb_to_linear((stored / a).clamp(0., 1.)) * a
        };
        // lit = straight + sheen·a, premultiplied by a.
        let lit = linear * gain + sheen * a * a;
        let encoded = if case.linear_light {
            linear_to_srgb(lit)
        } else {
            linear_to_srgb(lit / a) * a
        };
        encoded.clamp(0., 1.) * 255.
    };
    [
        channel(case.bytes[0]),
        channel(case.bytes[1]),
        channel(case.bytes[2]),
        a * 255.,
    ]
}

fn assert_near(label: &str, got: [u8; 4], want: [f64; 4], tolerance: f64) {
    assert!(
        got.iter()
            .zip(want)
            .all(|(g, w)| (f64::from(*g) - w).abs() <= tolerance),
        "{label}: got {got:?}, Godot {want:?}"
    );
}

/// Sample points across the gloss axis: (x, y, lean).
fn samples(tilt: Vec2) -> Vec<(u32, u32, f64)> {
    let [w, h] = SIZE.map(f64::from);
    if tilt == ALONG_X {
        [2, 16, 40, 61]
            .map(|x| (x, SIZE[1] / 2, (f64::from(x) + 0.5) / w))
            .to_vec()
    } else {
        [1, 9, 20, 30]
            .map(|y| (SIZE[0] / 2, y, (f64::from(y) + 0.5) / h))
            .to_vec()
    }
}

#[test]
fn zero_gloss_leaves_every_alpha_and_tag_untouched() {
    let gpu = test_device();
    for case in &CASES {
        let out = render(&gpu, case, &front_wall(0., Vec2::new(0.5, 0.5), 0.));
        for (x, y) in [(2, 2), (32, 16), (61, 29)] {
            let want = case.bytes.map(f64::from);
            assert_near(
                &format!("{} at ({x}, {y})", case.label),
                pixel(&out, x, y),
                want,
                1.,
            );
        }
    }
}

#[test]
fn edge_shadow_preserves_coverage_and_darkens_before_gloss() {
    let gpu = test_device();
    for (gloss, blur) in [(0., 0.), (1., 0.), (1., 4.)] {
        let mut uniforms = front_wall(gloss, Vec2::ZERO, blur);
        uniforms.edge_shadow = [0.8, 12., 0., 0.];
        for case in &CASES {
            let out = render(&gpu, case, &uniforms);
            for (x, y, inset) in [(0, 16, 0.5_f64), (32, 5, 5.5), (32, 16, 15.5), (62, 30, 1.5)] {
                let gain = 1. - 0.8 * (1. - inset / 12.).max(0.).powi(2);
                let got = pixel(&out, x, y);
                assert_eq!(got[3], case.bytes[3], "{}", case.label);
                assert_near(
                    &format!("{} at ({x}, {y}), blur {blur}", case.label),
                    got,
                    shaded(case, f64::from(gloss), 0.5, gain),
                    if blur > 0. { BLURRED } else { SHARP },
                );
            }
        }
    }
}

#[test]
fn gloss_tracks_content_after_camera_zoom_and_pan() {
    let gpu = test_device();
    for (tilt, offset) in [(ALONG_X, -0.75), (ALONG_Y, -0.25)] {
        let mut uniforms = front_wall(1., tilt, 0.);
        uniforms.sheet = [2., -0.75, -0.25, 0.];
        for case in &CASES {
            let out = render(&gpu, case, &uniforms);
            for (x, y, displayed) in samples(tilt) {
                let content = (displayed - offset) / 2.;
                assert_near(
                    &format!("{}, zoomed {tilt:?} at ({x}, {y})", case.label),
                    pixel(&out, x, y),
                    godot(case, 1., content),
                    SHARP,
                );
            }
        }
    }
}

#[test]
fn gloss_follows_godot_lean_on_both_tilt_axes() {
    let gpu = test_device();
    for content_gloss in [0.5, 1.] {
        for tilt in [ALONG_X, ALONG_Y] {
            let uniforms = front_wall(content_gloss, tilt, 0.);
            for case in &CASES {
                let out = render(&gpu, case, &uniforms);
                for (x, y, lean) in samples(tilt) {
                    assert_near(
                        &format!(
                            "{}, gloss {content_gloss}, tilt {tilt}, ({x}, {y})",
                            case.label
                        ),
                        pixel(&out, x, y),
                        godot(case, f64::from(content_gloss), lean),
                        SHARP,
                    );
                }
            }
        }
    }
}

#[test]
fn transparent_canvas_stays_empty_at_full_lean() {
    let gpu = test_device();
    // tilt (0.5, 0.5): lean reaches 1 over the bottom-right half.
    let uniforms = front_wall(1., Vec2::new(0.5, 0.5), 0.);
    for case in CASES.iter().filter(|case| case.bytes[3] == 0) {
        let out = render(&gpu, case, &uniforms);
        for (x, y) in [(40, 20), (61, 29), (32, 16), (2, 2)] {
            assert_eq!(pixel(&out, x, y), [0; 4], "{} at ({x}, {y})", case.label);
        }
    }
}

#[test]
fn gloss_applies_to_the_depth_of_field_blurred_ink() {
    let gpu = test_device();
    // Uniform canvas: the blur keeps it, so only the gloss changes pixels.
    let uniforms = front_wall(1., ALONG_X, 10.);
    for case in &CASES {
        let out = render(&gpu, case, &uniforms);
        for (x, y, lean) in samples(ALONG_X) {
            assert_near(
                &format!("blurred {}, ({x}, {y})", case.label),
                pixel(&out, x, y),
                godot(case, 1., lean),
                BLURRED,
            );
        }
    }
}

#[test]
fn edge_margin_leaves_transparent_border_insets_content_and_keeps_shadow_and_gloss() {
    let gpu = test_device();
    let size = Vec2::new(SIZE[0] as f32, SIZE[1] as f32);
    let wall = Wall {
        frame: Some(flat_base_frame(size, Vec2::ZERO)),
        edge_margin: 8.,
        edge_shadow: [0.8, 12.],
        content_gloss: 1.,
        ..Wall::default()
    };
    let uniforms = wall.uniforms(size, [0., 0., size.x, size.y], [size.x, size.y]);

    // 1. Uniform cases: outer 8 px border is completely transparent ([0,0,0,0]);
    //    the first shaded pixel is already 8.5 px from the texture edge.
    for case in &CASES {
        let out = render(&gpu, case, &uniforms);
        for (x, y) in [(0, 16), (7, 16), (56, 16), (63, 16), (32, 0), (32, 7), (32, 24), (32, 31)] {
            assert_eq!(pixel(&out, x, y), [0; 4], "margin strip {} at ({x}, {y})", case.label);
        }
        for (x, y, inset) in [(8, 16, 8.5_f64), (14, 16, 14.5), (32, 16, 15.5), (55, 16, 8.5)] {
            let gain = 1. - 0.8 * (1. - inset / 12.).max(0.).powi(2);
            let got = pixel(&out, x, y);
            assert_eq!(got[3], case.bytes[3], "inset alpha {} at ({x}, {y})", case.label);
            assert_near(
                &format!("inset {} at ({x}, {y})", case.label),
                got,
                shaded(case, 1., 0.5, gain),
                SHARP,
            );
        }
    }

    // 2. Spatially varying canvas: verify content is genuinely inset into [8..56, 8..24],
    //    not cropped/covered by border strips (leftmost 4 px red, rightmost 4 px blue, middle green).
    let (device, queue) = &gpu;
    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("flat_world_margin_split_source"),
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let row = padded_row(SIZE[0]);
    let mut data = vec![0u8; (row * SIZE[1]) as usize];
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let colour = if x < 4 {
                [220, 20, 20, 255]
            } else if x >= SIZE[0] - 4 {
                [20, 20, 220, 255]
            } else {
                [20, 200, 20, 255]
            };
            data[(y * row + x * 4) as usize..][..4].copy_from_slice(&colour);
        }
    }
    queue.write_texture(
        source.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            bytes_per_row: Some(row),
            ..Default::default()
        },
        source.size(),
    );
    let margin_only = Wall {
        frame: Some(flat_base_frame(size, Vec2::ZERO)),
        edge_margin: 8.,
        ..Wall::default()
    }
    .uniforms(size, [0., 0., size.x, size.y], [size.x, size.y]);
    let mut state = State::new(device, FORMAT, blur_format(false));
    let out = read_rgba(device, queue, &state.render_linear(queue, &source, SIZE, &margin_only, false));

    // Outer border is transparent; canvas left edge (red) appears at x=8, right edge (blue) at x=55.
    assert_eq!(pixel(&out, 4, 16), [0, 0, 0, 0]);
    assert_eq!(pixel(&out, 59, 16), [0, 0, 0, 0]);
    let left_edge = pixel(&out, 8, 16);
    let middle = pixel(&out, 32, 16);
    let right_edge = pixel(&out, 55, 16);
    assert!(left_edge[0] > 180 && left_edge[1] < 60 && left_edge[3] == 255, "left edge={left_edge:?}");
    assert!(middle[1] > 180 && middle[0] < 60 && middle[3] == 255, "middle={middle:?}");
    assert!(right_edge[2] > 180 && right_edge[1] < 60 && right_edge[3] == 255, "right edge={right_edge:?}");
}
