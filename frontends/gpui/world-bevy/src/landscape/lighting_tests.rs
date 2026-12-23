use super::*;

fn part() -> Part {
    // UV0 samples top left for base and emission. UV1 samples bottom right.
    let vertices: Vec<f32> = [[-1., -1.], [3., -1.], [-1., 3.]]
        .into_iter()
        .flat_map(|[x, y]| [x, y, 0.5, 0.25, 0.25, 0.75, 0.75])
        .collect();
    let atlas: [u16; 16] = [0x3c00; 16];
    let mut pixels = bytemuck::cast_slice(&atlas).to_vec();
    // RGB = (0.25, 0.125, 0), shadow fill = 1/64.
    pixels[24..32].copy_from_slice(&[0, 52, 0, 48, 0, 0, 0, 36]);
    Part {
        vertices: bytemuck::cast_slice(&vertices).to_vec(),
        indices: bytemuck::cast_slice(&[0u32, 1, 2]).to_vec(),
        image: image::RgbaImage::from_raw(
            2,
            2,
            vec![128, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
        )
        .unwrap(),
        light: Some(Arc::new(Light {
            width: 2,
            height: 2,
            exposure: 1.,
            white: 1.,
            pixels,
        })),
        emission: Some(
            image::RgbaImage::from_raw(
                2,
                2,
                vec![0, 0, 128, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
            )
            .unwrap(),
        ),
        strength: 4.,
        mips: Mips::default(),
        clusters: Clusters::default(),
    }
}

fn filmic(value: f64) -> u8 {
    let hable =
        |x: f64| ((x * (0.88 * x + 0.06) + 0.002) / (x * (0.88 * x + 0.60) + 0.06)) - 0.01 / 0.30;
    let c = hable(value) / hable(1.);
    ((1.055 * c.powf(1. / 2.4) - 0.055) * 255.).round() as u8
}

#[test]
fn baked_light_and_emission_match_reference_on_both_target_formats() {
    let Some((device, queue)) = crate::test_gpu::gles_limited_device(None) else {
        return;
    };
    let mid = ((128.0f64 / 255. + 0.055) / 1.055).powf(2.4);
    let fill = 0.015625 * (-(0.25f64 * 0.2126 + 0.125 * 0.7152) / 0.25).exp();
    let expected = [
        filmic(mid * (0.25 + 0.45 * fill)),
        filmic(0.125 + 0.65 * fill),
        filmic(fill + mid * 0.4),
        255,
    ];
    for format in [
        w::TextureFormat::Rgba8Unorm,
        w::TextureFormat::Rgba8UnormSrgb,
    ] {
        let target = device.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d {
                width: 64,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        for mobile in [false, true] {
            let mut renderer = Landscape::new(&device, &target);
            renderer.upload(&device, &queue, part()).unwrap();
            renderer.draw(
                &device,
                &queue,
                &target,
                bevy_math::Mat4::IDENTITY.to_cols_array(),
                mobile,
            );
            let pixels = super::tests::read_rgba(&device, &queue, &target);
            let actual = &pixels[128..132];
            assert!(
                actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 2),
                "{format:?} incremental={mobile}: {actual:?} vs {expected:?}"
            );
            // The arriving material is behind the first. Depth must survive the upload.
            let mut behind = part();
            for vertex in behind.vertices.chunks_exact_mut(28) {
                vertex[8..12].copy_from_slice(&0.75f32.to_le_bytes());
            }
            behind.strength = 0.;
            renderer.upload(&device, &queue, behind).unwrap();
            let pose = bevy_math::Mat4::IDENTITY.to_cols_array();
            renderer.draw(&device, &queue, &target, pose, mobile);
            assert_eq!(super::tests::read_rgba(&device, &queue, &target), pixels);
            if !mobile {
                let mut moved = pose;
                moved[12] = 3.;
                renderer.draw(&device, &queue, &target, moved, false);
                assert_ne!(super::tests::read_rgba(&device, &queue, &target), pixels);
                renderer.draw(&device, &queue, &target, pose, false);
                assert_eq!(super::tests::read_rgba(&device, &queue, &target), pixels);
            }
        }
    }
}

/// A lit, unshaded triangle in clip space sharing one 1x1 atlas (RGB 2.0, no fill).
fn flat(corners: [[f32; 2]; 3], light: &Arc<Light>) -> Part {
    let vertices: Vec<f32> = corners
        .into_iter()
        .flat_map(|[x, y]| [x, y, 0.5, 0.5, 0.5, 0.5, 0.5])
        .collect();
    Part {
        vertices: bytemuck::cast_slice(&vertices).to_vec(),
        indices: bytemuck::cast_slice(&[0u32, 1, 2]).to_vec(),
        image: image::RgbaImage::from_raw(1, 1, vec![255; 4]).unwrap(),
        light: Some(light.clone()),
        emission: None,
        strength: 0.,
        mips: Mips::default(),
        clusters: Clusters::default(),
    }
}

#[test]
fn msaa_edge_coverage_survives_later_streamed_draws() {
    let Some((device, queue)) = crate::test_gpu::gles_limited_device(None) else {
        return;
    };
    let light = Arc::new(Light {
        width: 1,
        height: 1,
        exposure: 1.,
        white: 1.,
        pixels: vec![0, 0x40, 0, 0x40, 0, 0x40, 0, 0],
    });
    const SIZE: u32 = 64; // One aligned 256-byte readback row.
    let pose = bevy_math::Mat4::IDENTITY.to_cols_array();
    // Below the clip-space diagonal y = x. On screen it runs from the bottom
    // left to the top right, through every pixel centre on row + col = 63,
    // where 4x MSAA's standard sample pattern covers two samples out of four.
    let edge = [[-1., -1.], [1., -1.], [1., 1.]];
    // An unrelated part in the top-left corner (rows and columns 0..16),
    // far from the edge, streamed afterwards.
    let corner = [[-1., 0.5], [-0.5, 1.], [-1., 1.]];
    let in_corner = |row: u32, col: u32| row < SIZE / 4 && col < SIZE / 4;
    for format in [
        w::TextureFormat::Rgba8Unorm,
        w::TextureFormat::Rgba8UnormSrgb,
    ] {
        for incremental in [true, false] {
            let target = device.create_texture(&w::TextureDescriptor {
                label: None,
                size: w::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let mut renderer = Landscape::new(&device, &target);
            renderer
                .upload(&device, &queue, flat(edge, &light))
                .unwrap();
            renderer.draw(&device, &queue, &target, pose, incremental);
            let first = super::tests::read_rgba(&device, &queue, &target);
            let green = |pixels: &[u8], row: u32, col: u32| {
                i32::from(pixels[((row * SIZE + col) * 4 + 1) as usize])
            };
            // Deep outside (top left) and deep inside (bottom right) the triangle.
            let (outside, inside) = (green(&first, 2, 2), green(&first, SIZE - 3, SIZE - 3));
            assert!(
                inside > outside + 64,
                "{format:?} incremental={incremental}: lit {inside} vs background {outside}"
            );
            let partial: Vec<(u32, u32)> = (0..SIZE)
                .flat_map(|row| (0..SIZE).map(move |col| (row, col)))
                .filter(|&(row, col)| {
                    let g = green(&first, row, col);
                    g > outside + 16 && g + 16 < inside
                })
                .collect();
            assert!(
                partial.len() >= SIZE as usize - 4,
                "{format:?} incremental={incremental}: only {} partially covered edge pixels; \
                 4x MSAA must resolve the diagonal",
                partial.len()
            );
            assert!(
                partial
                    .iter()
                    .all(|&(row, col)| (row + col).abs_diff(SIZE - 1) <= 1),
                "{format:?} incremental={incremental}: partial coverage off the edge: {partial:?}"
            );

            renderer
                .upload(&device, &queue, flat(corner, &light))
                .unwrap();
            renderer.draw(&device, &queue, &target, pose, incremental);
            // Mobile releases the renderer as soon as the stream ends. The
            // resolved layer must remain usable even with work in flight.
            drop(renderer);
            let second = super::tests::read_rgba(&device, &queue, &target);
            assert!(
                (0..8).any(|row| (0..8).any(|col| green(&second, row, col) > outside + 64)),
                "{format:?} incremental={incremental}: the later part was not drawn"
            );
            for row in 0..SIZE {
                for col in 0..SIZE {
                    if in_corner(row, col) {
                        continue;
                    }
                    let at = ((row * SIZE + col) * 4) as usize;
                    assert_eq!(
                        second[at..at + 4],
                        first[at..at + 4],
                        "{format:?} incremental={incremental}: pixel ({row}, {col}) changed after an \
                         unrelated draw; multisampled colour and depth must be retained"
                    );
                }
            }
        }
    }
}
