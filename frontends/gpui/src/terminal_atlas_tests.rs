//! Exercise real atlas pages with deterministic terminal glyph sizes.
use gpui::{
    AtlasKey, AtlasTextureKind, DevicePixels, FontId, GlyphId, GlyphTreatment, ImageId,
    PlatformAtlas, Point, RenderGlyphParams, RenderImageParams, Size, px,
};
use gpui_wgpu::{WgpuAtlas, WgpuContext, wgpu};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

const MIB: usize = 1 << 20;

#[test]
fn a_day_of_terminal_zoom_and_scroll_releases_old_pages_and_keeps_images() {
    run_day(288, 20, 1);
}

#[test]
fn rotating_256_terminal_shapes_reuses_image_pages_over_a_day() {
    run_day(1, 256, 2);
}

#[test]
fn rotating_eight_images_stays_on_one_page_over_a_day() {
    run_day(1, 8, 1);
}

fn run_day(image_interval: usize, capacity: usize, max_image_pages: usize) {
    let instance = WgpuContext::instance(None);
    let adapter = gpui::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = gpui::block_on(adapter.request_device(&Default::default())).unwrap();
    let queue = Arc::new(queue);
    let atlas = WgpuAtlas::new(Arc::new(device), queue.clone(), wgpu::TextureFormat::Bgra8Unorm);
    let mut pages = HashMap::new();
    let mut images: VecDeque<(AtlasKey, gpui::AtlasTile, _)> = VecDeque::new();
    let mut image_pages = HashSet::new();
    let mut peak_image_pages = 0;
    let mut trims = 0;
    let mut peak = 0;
    let mut frame = Vec::new();

    // One zoom and scroll sample every 15 simulated seconds for 24 hours.
    for step in 0..5760 {
        let count = atlas.trim();
        if count != trims {
            trims = count;
            pages.retain(|id, _| atlas.get_texture_info(*id).is_some());
            assert_eq!(pages.len(), image_pages.len(), "only the small images should survive at step {step}");
        }
        // Drop the oldest image after its last frame, before reusing its ID.
        if step % image_interval == 0 && images.len() == capacity {
            let (key, tile, _) = images.pop_front().unwrap();
            atlas.remove(&key);
            if atlas.get_texture_info(tile.texture_id).is_none() {
                pages.remove(&tile.texture_id);
            }
        }
        frame.clear();
        let mut insert = |key: AtlasKey, w: i32, h: i32| {
            let bpp = if key.texture_kind() == AtlasTextureKind::Monochrome { 1 } else { 4 };
            let size = Size { width: DevicePixels(w), height: DevicePixels(h) };
            let mut built = false;
            let tile = atlas.get_or_insert_with(key.clone(), &mut || {
                built = true;
                Ok(Some((size, Cow::Owned(vec![255; (w * h) as usize * bpp]))))
            }).unwrap().unwrap();
            let info = atlas.get_texture_info(tile.texture_id).unwrap();
            let texture = info.view.texture();
            pages.insert(tile.texture_id, texture.width() as usize * texture.height() as usize * bpp);
            let entry = (key, tile, info.generation);
            if matches!(entry.0, AtlasKey::Image(_)) {
                assert!(built, "removed image was still cached at step {step}");
                images.push_back(entry);
            } else {
                frame.push(entry);
            }
        };

        let em = 16 + (step * 17 % 33) as i32;
        for column in 0..56 {
            let ch = match column {
                0..24 => 33 + (step + column) % 94,
                24..48 => 0xac00 + (step * 24 + column) % 11172,
                _ => 0x1f600 + (step + column) % 64,
            };
            let glyph = RenderGlyphParams {
                font_id: FontId(1),
                glyph_id: GlyphId(ch as u32),
                font_size: px(em as f32 + (step % 240) as f32 / 256.),
                subpixel_variant: Point::default(),
                scale_factor: 1.,
                is_emoji: column >= 48,
                subpixel_rendering: column < 6,
                dilation: 0,
                grid_mask: false,
                treatment: GlyphTreatment::Fill,
            };
            insert(AtlasKey::Glyph(glyph), if column < 24 { em / 2 } else { em }, em);
            if step % image_interval == 0 && column == 51 {
                let image = AtlasKey::Image(RenderImageParams {
                    image_id: ImageId((step / image_interval) % capacity),
                    frame_index: 0,
                });
                let (w, h) = if image_interval == 1 { (em / 2, em) } else { (64, 64) };
                insert(image, w, h);
            }
        }
        atlas.before_frame();
        queue.submit([]);
        image_pages.clear();
        image_pages.extend(images.iter().map(|(_, tile, _)| tile.texture_id));
        peak_image_pages = peak_image_pages.max(image_pages.len());
        if image_interval == 1 {
            assert!(image_pages.len() <= max_image_pages, "step {step}: {peak_image_pages} image pages");
        }
        for (key, tile, generation) in frame.iter().chain(&images) {
            let cached = atlas.get_or_insert_with(key.clone(), &mut || panic!("lost live tile at step {step}")).unwrap();
            assert_eq!(cached, Some(*tile));
            assert_eq!(atlas.get_texture_info(tile.texture_id).unwrap().generation, *generation);
        }
        // A frame can open one new page of each kind before the next trim,
        // alongside the 4 MiB image pages.
        let bytes = pages.values().sum::<usize>();
        assert!(bytes <= (64 + 1 + 4 + 4 + 4 * max_image_pages) * MIB, "step {step}: {} MiB", bytes / MIB);
        peak = peak.max(bytes);
    }
    assert_eq!(images.len(), (5760 / image_interval).min(capacity));
    assert!(peak_image_pages <= max_image_pages);
    assert!(trims > 1);
    eprintln!("terminal atlas peak {} MiB, {trims} trims, {peak_image_pages} image pages", peak / MIB);
}

#[test]
fn crowded_refill_caps_growth_without_repainting_the_same_huge_frame() {
    // Report page sizes directly so the test needs no large GPU allocations.
    struct Pages(usize);
    impl gpui::AtlasBackend for Pages {
        fn insert(
            &mut self,
            _: AtlasTextureKind,
            _: Size<DevicePixels>,
            _: &[u8],
        ) -> anyhow::Result<gpui::AtlasTile> {
            unreachable!()
        }

        fn repaintable_page_bytes(&self) -> Option<usize> {
            Some(self.0)
        }

        fn remove(&mut self, _: gpui::AtlasTile) {
            unreachable!()
        }
    }

    for (frame, limit) in [(9, 64), (32, 128), (100, 256), (320, 384)] {
        let mut state = gpui::AtlasState::new(Pages(65 * MIB));
        assert_eq!(state.trim(), 1);
        state.backend.0 = frame * MIB;
        for _ in 0..10 {
            assert_eq!(state.trim(), 1, "{frame} MiB frame reset again");
        }
        state.backend.0 = limit * MIB;
        assert_eq!(state.trim(), 1);
        state.backend.0 += 1;
        assert_eq!(state.trim(), 2, "{limit} MiB limit was exceeded");
    }
}
