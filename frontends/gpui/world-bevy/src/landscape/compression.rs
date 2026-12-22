//! Encode material mip chains on the mesh worker. Keep the light atlas in HDR.
use super::*;
use ctt_etcpak as codec;

pub(super) struct Packed {
    pub size: (u32, u32),
    pub format: w::TextureFormat,
    pub bytes: Vec<u8>,
}

#[cfg(test)]
impl Part {
    /// Prepare only formats enabled on the destination device.
    pub fn compress_for(&mut self, features: w::Features) {
        self.build_mips();
        self.mips.diffuse_blocks = pack(&self.image, &self.mips.image, features);
        if self.mips.diffuse_blocks.is_some() {
            self.mips.image.clear();
        }
        if let Some(image) = self.emission.as_ref().filter(|_| self.light.is_some()) {
            self.mips.emission_blocks = pack(image, &self.mips.emission, features);
            if self.mips.emission_blocks.is_some() {
                self.mips.emission.clear();
            }
        }
    }
}

fn supports_compression(features: w::Features) -> bool {
    features.contains(w::Features::TEXTURE_COMPRESSION_BC)
        || features.contains(w::Features::TEXTURE_COMPRESSION_ETC2)
}

/// A packed chain includes level zero, so it needs no retained RGBA pixels.
pub(super) fn prepare(
    data: Vec<u8>,
    side: Option<u32>,
    features: w::Features,
    dir: Option<&std::path::Path>,
    levels: &mut Vec<image::RgbaImage>,
    blocks: &mut Option<Packed>,
) -> Result<image::RgbaImage> {
    let slot = dir.and_then(|root| cache::Slot::new(root, &data, side, features));
    if let Some(hit) = slot.as_ref().and_then(cache::Slot::read) {
        *blocks = Some(hit);
        return Ok(image::RgbaImage::default());
    }
    let mut image = decode(data)?;
    if let Some(side) = side {
        if supports_compression(features) {
            limit_image_for_blocks(&mut image, side);
        } else {
            limit_image(&mut image, side);
        }
    }
    let mips = mip_chain(&image);
    if let Some(packed) = pack(&image, &mips, features) {
        if let Some(slot) = slot {
            let _ = slot.write(&packed);
        }
        *blocks = Some(packed);
        Ok(image::RgbaImage::default())
    } else {
        *levels = mips;
        Ok(image)
    }
}

#[cfg(test)]
thread_local! {
    static ENCODE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn pack(
    image: &image::RgbaImage,
    mips: &[image::RgbaImage],
    features: w::Features,
) -> Option<Packed> {
    use w::TextureFormat::*;
    let bc = features.contains(w::Features::TEXTURE_COMPRESSION_BC);
    let (width, height) = image.dimensions();
    // WebGPU requires block-aligned base dimensions. Preserve the original UVs.
    if !(bc || features.contains(w::Features::TEXTURE_COMPRESSION_ETC2))
        || width.min(height) < 4
        || width % 4 != 0
        || height % 4 != 0
    {
        return None;
    }
    #[cfg(test)]
    ENCODE_COUNT.with(|count| count.set(count.get() + 1));
    let alpha = image.pixels().any(|p| p[3] != 255);
    let format = match (bc, alpha) {
        (true, false) => Bc1RgbaUnorm,
        (true, true) => Bc3RgbaUnorm,
        (false, false) => Etc2Rgb8Unorm,
        (false, true) => Etc2Rgba8Unorm,
    };
    let mut bytes = Vec::new();
    let mut scratch = Vec::new();
    for level in std::iter::once(image).chain(mips) {
        let (x, y) = level.dimensions();
        let (w, h) = (x.next_multiple_of(4), y.next_multiple_of(4));
        let pixels = if bc && (w, h) == (x, y) {
            level.as_raw()
        } else {
            // Replicate the edge of partial blocks. etcpak reads ETC pixels as BGRA.
            scratch.clear();
            for row in 0..h {
                let start = (row.min(y - 1) * x * 4) as usize;
                scratch.extend_from_slice(&level.as_raw()[start..start + x as usize * 4]);
                for _ in x..w {
                    scratch.extend_from_within(scratch.len() - 4..);
                }
            }
            if !bc {
                for p in scratch.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
            }
            &scratch
        };
        let surface = codec::Surface::new(pixels, w, h);
        let offset = bytes.len();
        bytes.resize(
            offset + (w as usize / 4) * (h as usize / 4) * if alpha { 16 } else { 8 },
            0,
        );
        let out = &mut bytes[offset..];
        match (bc, alpha) {
            (true, false) => codec::bc1::compress_blocks_into(&surface, out),
            (true, true) => codec::bc3::compress_blocks_into(&surface, out),
            (false, false) => codec::etc2_rgb::compress_blocks_into(&surface, true, out),
            (false, true) => codec::etc2_rgba::compress_blocks_into(&surface, true, out),
        }
    }
    Some(Packed {
        format,
        bytes,
        size: (width, height),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use w::Features as F;

    #[test]
    fn cache_reuses_only_matching_verified_materials() {
        let dir = tempfile::tempdir().unwrap();
        let load = |red, side, features| {
            let mut bytes = Vec::new();
            image::RgbaImage::from_pixel(16, 16, image::Rgba([red, 20, 30, 255]))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            let mut blocks = None;
            prepare(
                bytes,
                side,
                features,
                Some(dir.path()),
                &mut Vec::new(),
                &mut blocks,
            )
            .unwrap();
            blocks.unwrap()
        };
        let bc = F::TEXTURE_COMPRESSION_BC;
        ENCODE_COUNT.set(0);
        let first = load(100, None, bc);
        assert_eq!(first.bytes, load(100, None, bc).bytes);
        assert_eq!(ENCODE_COUNT.get(), 1);
        let path = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut corrupt = std::fs::read(&path).unwrap();
        corrupt[10] ^= 1;
        std::fs::write(path, corrupt).unwrap();
        assert_eq!(first.bytes, load(100, None, bc).bytes);
        assert_eq!(first.bytes, load(100, None, bc).bytes);
        assert_eq!(ENCODE_COUNT.get(), 2);
        assert_eq!(load(100, Some(8), bc).size, (8, 8));
        assert_ne!(
            load(100, None, F::TEXTURE_COMPRESSION_ETC2).format,
            first.format
        );
        assert_ne!(load(200, None, bc).bytes, first.bytes);
        assert_eq!(ENCODE_COUNT.get(), 5);
    }

    #[test]
    fn preserves_channels_and_pads_every_mip() {
        for features in [F::TEXTURE_COMPRESSION_BC, F::TEXTURE_COMPRESSION_ETC2] {
            for alpha in [255, 75] {
                let image = image::RgbaImage::from_pixel(12, 8, image::Rgba([225, 90, 32, alpha]));
                let packed = pack(&image, &mip_chain(&image), features).unwrap();
                // 12x8, 6x4, 3x2, 1x1
                assert_eq!(
                    packed.bytes.len(),
                    (6 + 2 + 1 + 1) * if alpha == 255 { 8 } else { 16 }
                );
                let bc = features == F::TEXTURE_COMPRESSION_BC;
                let decoded = match (bc, alpha) {
                    (true, 255) => codec::decode::decode_bc1(&packed.bytes, 12, 8),
                    (true, _) => codec::decode::decode_bc3(&packed.bytes, 12, 8),
                    (false, 255) => codec::decode::decode_rgb(&packed.bytes, 12, 8),
                    (false, _) => codec::decode::decode_rgba(&packed.bytes, 12, 8),
                };
                let pixel = &decoded[..4];
                assert!(
                    pixel
                        .iter()
                        .zip([225, 90, 32, alpha])
                        .all(|(a, b)| a.abs_diff(b) < 12),
                    "{:?} {pixel:?}",
                    packed.format
                );
            }
        }
        assert!(pack(&image::RgbaImage::new(12, 8), &[], F::empty()).is_none());
        assert!(
            pack(
                &image::RgbaImage::new(11, 8),
                &[],
                F::TEXTURE_COMPRESSION_BC
            )
            .is_none()
        );
    }

    #[test]
    fn prepare_aligns_resized_compressed_materials_without_upscaling() {
        let encode_png = |w, h| {
            let mut bytes = Vec::new();
            image::RgbaImage::from_pixel(w, h, image::Rgba([120, 80, 40, 255]))
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            bytes
        };
        let dir = tempfile::tempdir().unwrap();
        let png = encode_png(100, 70);
        // 100x70 resized to side=50 yields 50x35; block alignment snaps down to 48x32 and caches.
        for features in [F::TEXTURE_COMPRESSION_BC, F::TEXTURE_COMPRESSION_ETC2] {
            ENCODE_COUNT.set(0);
            let mut levels = Vec::new();
            let mut blocks = None;
            let raw = prepare(
                png.clone(),
                Some(50),
                features,
                Some(dir.path()),
                &mut levels,
                &mut blocks,
            )
            .unwrap();
            let first = blocks.expect("resized material compresses");
            assert_eq!(first.size, (48, 32));
            assert_eq!(raw.dimensions(), (0, 0));
            assert!(levels.is_empty());
            assert_eq!(ENCODE_COUNT.get(), 1);

            let mut cached = None;
            prepare(
                png.clone(),
                Some(50),
                features,
                Some(dir.path()),
                &mut levels,
                &mut cached,
            )
            .unwrap();
            assert_eq!(cached.unwrap().bytes, first.bytes);
            assert_eq!(ENCODE_COUNT.get(), 1);
        }

        // Without GPU compression features, exact aspect-preserving resize is kept.
        let mut levels = Vec::new();
        let mut blocks = None;
        let raw = prepare(png, Some(50), F::empty(), None, &mut levels, &mut blocks).unwrap();
        assert!(blocks.is_none());
        assert_eq!(raw.dimensions(), (50, 35));

        // Thin strips (<4 after resize) and unresized non-4-aligned images are never upscaled or padded.
        for (w, h, side, expected) in [(64, 1, 32, (32, 1)), (22, 18, 32, (22, 18))] {
            let mut levels = Vec::new();
            let mut blocks = None;
            let raw = prepare(
                encode_png(w, h),
                Some(side),
                F::TEXTURE_COMPRESSION_BC,
                Some(dir.path()),
                &mut levels,
                &mut blocks,
            )
            .unwrap();
            assert!(blocks.is_none());
            assert_eq!(raw.dimensions(), expected);
        }
    }

    #[test]
    #[ignore = "requires a local landscape and a GPU"]
    fn measure_landscape_upload() {
        let file =
            std::fs::File::open(std::env::var_os("GRAFFITTY_LANDSCAPE_FIXTURE").unwrap()).unwrap();
        let instance = crate::test_gpu::instance();
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
        let mut required_features =
            adapter.features() & (F::TEXTURE_COMPRESSION_BC | F::TEXTURE_COMPRESSION_ETC2);
        if std::env::var_os("GRAFFITTY_TEST_ETC2").is_some() {
            required_features &= F::TEXTURE_COMPRESSION_ETC2;
        }
        assert!(!required_features.is_empty());
        let (device, queue) = pollster::block_on(adapter.request_device(&w::DeviceDescriptor {
            required_features,
            ..Default::default()
        }))
        .unwrap();
        let (mut before, mut after, mut count) = (0, 0, 0);
        let mut elapsed = std::time::Duration::ZERO;
        let side = std::env::var("GRAFFITTY_TEST_SIDE")
            .ok()
            .map(|s| s.parse().unwrap());
        stream_sized(file, side, |mut part| {
            before += part.resident_bytes(count == 0);
            let start = std::time::Instant::now();
            part.compress_for(device.features());
            elapsed += start.elapsed();
            after += part.resident_bytes(count == 0);
            count += 1;
            for (image, mips, blocks) in [
                (
                    Some(&part.image),
                    &part.mips.image,
                    &part.mips.diffuse_blocks,
                ),
                (
                    part.emission.as_ref(),
                    &part.mips.emission,
                    &part.mips.emission_blocks,
                ),
            ] {
                if let (Some(image), Some(blocks)) = (image, blocks) {
                    Landscape::upload_material(
                        &device,
                        &queue,
                        "test",
                        image,
                        mips,
                        Some(blocks),
                        w::TextureFormat::Rgba8UnormSrgb,
                        device.limits().max_texture_dimension_2d,
                    )?;
                }
            }
            queue.submit([]);
            Ok(())
        })
        .unwrap();
        device.poll(w::PollType::wait_indefinitely()).unwrap();
        eprintln!(
            "materials={count} before={before} after={after} encode={elapsed:?} features={required_features:?}"
        );
        assert!(after < before);
        let cache = tempfile::tempdir().unwrap();
        for warm in [false, true] {
            ENCODE_COUNT.set(0);
            let mut resident = 0;
            let mut parts = 0;
            let file =
                std::fs::File::open(std::env::var_os("GRAFFITTY_LANDSCAPE_FIXTURE").unwrap())
                    .unwrap();
            let start = std::time::Instant::now();
            stream_for_device(file, side, device.features(), Some(cache.path()), |part| {
                resident += part.resident_bytes(parts == 0);
                parts += 1;
                for (image, mips, blocks) in [
                    (
                        Some(&part.image),
                        &part.mips.image,
                        &part.mips.diffuse_blocks,
                    ),
                    (
                        part.emission.as_ref(),
                        &part.mips.emission,
                        &part.mips.emission_blocks,
                    ),
                ] {
                    if let Some(image) = image {
                        Landscape::upload_material(
                            &device,
                            &queue,
                            "cached",
                            image,
                            mips,
                            blocks.as_ref(),
                            w::TextureFormat::Rgba8UnormSrgb,
                            device.limits().max_texture_dimension_2d,
                        )?;
                    }
                }
                queue.submit([]);
                Ok(())
            })
            .unwrap();
            device.poll(w::PollType::wait_indefinitely()).unwrap();
            eprintln!(
                "warm={warm} encoded={} elapsed={:?}",
                ENCODE_COUNT.get(),
                start.elapsed()
            );
            assert_eq!((parts, resident), (count, after));
            assert_eq!(ENCODE_COUNT.get() == 0, warm);
        }
    }
}
