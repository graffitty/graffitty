// Modified for gpui-pre (snapshot of zed@d2a4fb6): adapt device queues and sRGB detection to wgpu 30.0.1.
use anyhow::{Context as _, Result};
use etagere::{BucketedAtlasAllocator, size2};
use gpui::{
    AtlasBackend, AtlasKey, AtlasState, AtlasTextureId, AtlasTextureKind, AtlasTextureList,
    AtlasTile, Bounds, DevicePixels, PlatformAtlas, Point, Size,
};
use parking_lot::Mutex;
use std::{borrow::Cow, ops, sync::Arc};

use crate::WgpuContext;

/// etagere counts area in i32 and rounds large shelves up to 64 pixels.
const MAX_ATLAS_DIMENSION: u32 = (i32::MAX.isqrt() as u32) & !63;

fn max_atlas_dimension(device: &wgpu::Device) -> u32 {
    device
        .limits()
        .max_texture_dimension_2d
        .min(MAX_ATLAS_DIMENSION)
}

fn device_size_to_etagere(size: Size<DevicePixels>) -> etagere::Size {
    size2(size.width.0, size.height.0)
}

fn etagere_point_to_device(point: etagere::Point) -> Point<DevicePixels> {
    Point {
        x: DevicePixels(point.x),
        y: DevicePixels(point.y),
    }
}

fn make_tile(
    texture_id: AtlasTextureId,
    allocation: etagere::Allocation,
    size: Size<DevicePixels>,
) -> AtlasTile {
    AtlasTile {
        texture_id,
        tile_id: allocation.id.into(),
        padding: 0,
        bounds: Bounds {
            origin: etagere_point_to_device(allocation.rectangle.min),
            size,
        },
    }
}

pub struct WgpuAtlas(Mutex<AtlasState<WgpuAtlasTextures>>);

struct PendingUpload {
    id: AtlasTextureId,
    bounds: Bounds<DevicePixels>,
    data: Vec<u8>,
}

struct WgpuAtlasTextures {
    repaintable_bytes: usize,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    max_texture_size: u32,
    color_texture_format: wgpu::TextureFormat,
    storage: WgpuAtlasStorage,
    pending_uploads: Vec<PendingUpload>,
    next_texture_generation: u64,
}

pub struct WgpuTextureInfo {
    pub view: wgpu::TextureView,
    /// Distinguishes new textures that reuse an [`AtlasTextureId`].
    pub generation: u64,
}

impl WgpuAtlas {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        color_texture_format: wgpu::TextureFormat,
    ) -> Self {
        let max_texture_size = max_atlas_dimension(&device);
        WgpuAtlas(Mutex::new(AtlasState::new(WgpuAtlasTextures {
            repaintable_bytes: 0,
            device,
            queue,
            max_texture_size,
            color_texture_format,
            storage: WgpuAtlasStorage::default(),
            pending_uploads: Vec::new(),
            next_texture_generation: 0,
        })))
    }

    pub fn from_context(context: &WgpuContext) -> Self {
        Self::new(
            context.device.clone(),
            context.queue.clone(),
            context.color_texture_format(),
        )
    }

    pub fn before_frame(&self) {
        self.before_upload(|| {});
    }

    pub(crate) fn before_upload(&self, flush: impl FnOnce()) {
        let mut lock = self.0.lock();
        if !lock.backend.pending_uploads.is_empty() {
            flush();
            lock.backend.flush_uploads();
        }
    }

    /// Returns the view backing `id`, or `None` once every tile in it has been
    /// removed. A scene can still reference such a texture when a cached view
    /// replays a paint from before the image was dropped, so callers must skip
    /// those sprites rather than assume the texture exists.
    pub fn get_texture_info(&self, id: AtlasTextureId) -> Option<WgpuTextureInfo> {
        let lock = self.0.lock();
        let texture = lock.backend.storage.get(id)?;
        Some(WgpuTextureInfo {
            view: texture.view.clone(),
            generation: texture.generation,
        })
    }

    /// Clears all cached textures and tiles, forcing them to be recreated.
    /// Use this for incremental recovery when the device is still valid.
    pub fn clear(&self) {
        self.0.lock().clear(|textures| {
            textures.repaintable_bytes = 0;
            textures.storage = WgpuAtlasStorage::default();
            textures.pending_uploads.clear();
        });
    }

    /// Handles device lost by clearing all textures and cached tiles.
    /// The atlas will lazily recreate textures as needed on subsequent frames.
    pub fn handle_device_lost(&self, context: &WgpuContext) {
        self.0.lock().clear(|textures| {
            textures.repaintable_bytes = 0;
            textures.device = context.device.clone();
            textures.queue = context.queue.clone();
            textures.max_texture_size = max_atlas_dimension(&context.device);
            textures.color_texture_format = context.color_texture_format();
            textures.storage = WgpuAtlasStorage::default();
            textures.pending_uploads.clear();
        });
    }
}

impl PlatformAtlas for WgpuAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        self.0.lock().get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.0.lock().remove(key);
    }

    fn trim(&self) -> u64 {
        self.0.lock().trim()
    }
}

impl AtlasBackend for WgpuAtlasTextures {
    const PREMULTIPLY_POLYCHROME: bool = true;

    fn insert(
        &mut self,
        kind: AtlasTextureKind,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<AtlasTile> {
        self.insert_tile(kind, size, bytes, false)
    }

    fn insert_image(&mut self, size: Size<DevicePixels>, bytes: &[u8]) -> Result<AtlasTile> {
        self.insert_tile(AtlasTextureKind::Polychrome, size, bytes, true)
    }

    fn repaintable_page_bytes(&self) -> Option<usize> {
        Some(self.repaintable_bytes)
    }

    fn remove(&mut self, tile: AtlasTile) {
        let id = tile.texture_id;
        let Some(texture_slot) = self.storage[id.kind].textures.get_mut(id.index as usize) else {
            return;
        };

        if let Some(mut texture) = texture_slot.take() {
            texture.allocator.deallocate(tile.tile_id.into());
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                self.repaintable_bytes -= texture.repaintable_bytes;
                self.pending_uploads
                    .retain(|upload| upload.id != texture.id);
                self.storage[id.kind]
                    .free_list
                    .push(texture.id.index as usize);
            } else {
                *texture_slot = Some(texture);
            }
        }
    }
}

impl WgpuAtlasTextures {
    fn insert_tile(
        &mut self,
        kind: AtlasTextureKind,
        size: Size<DevicePixels>,
        bytes: &[u8],
        image: bool,
    ) -> Result<AtlasTile> {
        let tile = self.allocate(size, kind, image).context("failed to allocate")?;
        self.upload_texture(tile.texture_id, tile.bounds, bytes);
        Ok(tile)
    }

    fn allocate(
        &mut self,
        size: Size<DevicePixels>,
        texture_kind: AtlasTextureKind,
        image: bool,
    ) -> Option<AtlasTile> {
        let max_texture_size = self.max_texture_size.min(MAX_ATLAS_DIMENSION) as i32;
        if size.width.0 <= 0
            || size.height.0 <= 0
            || size.width.0 > max_texture_size
            || size.height.0 > max_texture_size
        {
            return None;
        }

        {
            let textures = &mut self.storage[texture_kind];

            if let Some(tile) = textures
                .iter_mut()
                .rev()
                .filter(|texture| (texture.repaintable_bytes == 0) == image)
                .find_map(|texture| texture.allocate(size))
            {
                return Some(tile);
            }
        }

        self.push_texture_and_allocate(size, texture_kind, max_texture_size, image)
    }

    fn push_texture_and_allocate(
        &mut self,
        min_size: Size<DevicePixels>,
        kind: AtlasTextureKind,
        max_texture_size: i32,
        image: bool,
    ) -> Option<AtlasTile> {
        const DEFAULT_ATLAS_SIZE: Size<DevicePixels> = Size {
            width: DevicePixels(1024),
            height: DevicePixels(1024),
        };
        let max_atlas_size = Size {
            width: DevicePixels(max_texture_size),
            height: DevicePixels(max_texture_size),
        };

        // Apply the default floor before clamping to the device limit so small
        // replacement devices (< 1024 px) never request an oversize texture.
        let size = min_size.max(&DEFAULT_ATLAS_SIZE).min(&max_atlas_size);
        let mut allocator = BucketedAtlasAllocator::new(device_size_to_etagere(size));
        let allocation = allocator.allocate(device_size_to_etagere(min_size))?;

        let format = match kind {
            AtlasTextureKind::Monochrome => wgpu::TextureFormat::R8Unorm,
            AtlasTextureKind::Subpixel | AtlasTextureKind::Polychrome => self.color_texture_format,
        };

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let texture_list = &mut self.storage[kind];
        let index = texture_list.free_list.pop();
        let id = AtlasTextureId {
            index: index.unwrap_or(texture_list.textures.len()) as u32,
            kind,
        };
        let generation = self.next_texture_generation;
        self.next_texture_generation = self.next_texture_generation.wrapping_add(1);

        let tile = make_tile(id, allocation, min_size);

        let repaintable_bytes = if image {
            0
        } else {
            let bpp = if kind == AtlasTextureKind::Monochrome { 1 } else { 4 };
            size.width.0 as usize * size.height.0 as usize * bpp
        };
        self.repaintable_bytes += repaintable_bytes;
        let atlas_texture = WgpuAtlasTexture {
            repaintable_bytes,
            id,
            generation,
            allocator,
            format,
            texture,
            view,
            live_atlas_keys: 1,
        };

        if let Some(ix) = index {
            texture_list.textures[ix] = Some(atlas_texture);
        } else {
            texture_list.textures.push(Some(atlas_texture));
        }

        Some(tile)
    }

    fn upload_texture(&mut self, id: AtlasTextureId, bounds: Bounds<DevicePixels>, bytes: &[u8]) {
        let data = self
            .storage
            .get(id)
            .map(|texture| swizzle_upload_data(bytes, texture.format))
            .unwrap_or_else(|| bytes.to_vec());

        self.pending_uploads
            .push(PendingUpload { id, bounds, data });
    }

    fn flush_uploads(&mut self) {
        for upload in self.pending_uploads.drain(..) {
            let Some(texture) = self.storage.get(upload.id) else {
                continue;
            };
            let bytes_per_pixel = texture.bytes_per_pixel();

            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.bounds.origin.x.0 as u32,
                        y: upload.bounds.origin.y.0 as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.bounds.size.width.0 as u32 * bytes_per_pixel as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: upload.bounds.size.width.0 as u32,
                    height: upload.bounds.size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

#[derive(Default)]
struct WgpuAtlasStorage {
    monochrome_textures: AtlasTextureList<WgpuAtlasTexture>,
    subpixel_textures: AtlasTextureList<WgpuAtlasTexture>,
    polychrome_textures: AtlasTextureList<WgpuAtlasTexture>,
}

impl ops::Index<AtlasTextureKind> for WgpuAtlasStorage {
    type Output = AtlasTextureList<WgpuAtlasTexture>;
    fn index(&self, kind: AtlasTextureKind) -> &Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &self.monochrome_textures,
            AtlasTextureKind::Subpixel => &self.subpixel_textures,
            AtlasTextureKind::Polychrome => &self.polychrome_textures,
        }
    }
}

impl ops::IndexMut<AtlasTextureKind> for WgpuAtlasStorage {
    fn index_mut(&mut self, kind: AtlasTextureKind) -> &mut Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Subpixel => &mut self.subpixel_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
        }
    }
}

impl WgpuAtlasStorage {
    fn get(&self, id: AtlasTextureId) -> Option<&WgpuAtlasTexture> {
        self[id.kind]
            .textures
            .get(id.index as usize)
            .and_then(|t| t.as_ref())
    }
}

struct WgpuAtlasTexture {
    id: AtlasTextureId,
    generation: u64,
    allocator: BucketedAtlasAllocator,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    format: wgpu::TextureFormat,
    /// Zero for pages reserved for owner-managed images.
    repaintable_bytes: usize,
    live_atlas_keys: u32,
}

impl WgpuAtlasTexture {
    fn allocate(&mut self, size: Size<DevicePixels>) -> Option<AtlasTile> {
        let allocation = self.allocator.allocate(device_size_to_etagere(size))?;
        self.live_atlas_keys += 1;
        Some(make_tile(self.id, allocation, size))
    }

    fn bytes_per_pixel(&self) -> u8 {
        match self.format {
            wgpu::TextureFormat::R8Unorm => 1,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm => 4,
            _ => 4,
        }
    }

    fn decrement_ref_count(&mut self) {
        self.live_atlas_keys -= 1;
    }

    fn is_unreferenced(&self) -> bool {
        self.live_atlas_keys == 0
    }
}

fn swizzle_upload_data(bytes: &[u8], format: wgpu::TextureFormat) -> Vec<u8> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => {
            let mut data = bytes.to_vec();
            for pixel in data.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            data
        }
        _ => bytes.to_vec(),
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use gpui::{
        FontId, GlyphId, GlyphTreatment, ImageId, RenderGlyphParams, RenderImageParams, block_on,
        px,
    };
    use std::sync::Arc;

    fn test_device_with_limit(adapter: &wgpu::Adapter, max_dim: u32) -> Result<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
        block_on(async {
            let mut limits = wgpu::Limits::downlevel_defaults()
                .using_resolution(adapter.limits())
                .using_alignment(adapter.limits());
            limits.max_texture_dimension_2d = max_dim.min(adapter.limits().max_texture_dimension_2d);
            let desc = wgpu::DeviceDescriptor { label: Some("wgpu_atlas_test"), required_limits: limits, ..Default::default() };
            let (device, queue) = adapter.request_device(&desc).await.map_err(|e| anyhow::anyhow!("{e}"))?;
            Ok((Arc::new(device), Arc::new(queue)))
        })
    }

    fn glyph_key(glyph_id: u32) -> AtlasKey {
        AtlasKey::Glyph(RenderGlyphParams {
            font_id: FontId(1), glyph_id: GlyphId(glyph_id), font_size: px(14.0),
            subpixel_variant: Point::default(), scale_factor: 1.0, is_emoji: false,
            subpixel_rendering: false, dilation: 0, grid_mask: false, treatment: GlyphTreatment::Fill,
        })
    }

    fn image_key(image_id: usize) -> AtlasKey {
        AtlasKey::Image(RenderImageParams { image_id: ImageId(image_id), frame_index: 0 })
    }

    fn try_insert(atlas: &WgpuAtlas, key: AtlasKey, w: i32, h: i32) -> Result<Option<AtlasTile>> {
        let size = Size { width: DevicePixels(w), height: DevicePixels(h) };
        let bpp = if key.texture_kind() == AtlasTextureKind::Monochrome { 1 } else { 4 };
        let len = if w > 0 && h > 0 && w <= 1024 && h <= 1024 { w as usize * h as usize * bpp } else { 0 };
        atlas.get_or_insert_with(key, &mut || Ok(Some((size, Cow::Owned(vec![0xff; len])))))
    }

    fn texture_size(atlas: &WgpuAtlas, id: AtlasTextureId) -> (u32, u32) {
        let s = atlas.0.lock().backend.storage.get(id).expect("texture").texture.size();
        (s.width, s.height)
    }

    fn storage_state(atlas: &WgpuAtlas) -> (usize, usize, usize, u64) {
        let b = &atlas.0.lock().backend;
        (b.storage[AtlasTextureKind::Monochrome].textures.len(), b.storage[AtlasTextureKind::Polychrome].textures.len(), b.pending_uploads.len(), b.next_texture_generation)
    }

    fn test_device_and_queue() -> anyhow::Result<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
        block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                backend_options: wgpu::BackendOptions::default(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
                display: None,
            });
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request adapter: {error}"))?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("wgpu_atlas_test_device"),
                    required_features: wgpu::Features::empty(),
                    required_limits: wgpu::Limits::downlevel_defaults()
                        .using_resolution(adapter.limits())
                        .using_alignment(adapter.limits()),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request device: {error}"))?;
            Ok((Arc::new(device), Arc::new(queue)))
        })
    }

    #[test]
    fn before_frame_skips_uploads_for_removed_texture() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;

        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(1),
            frame_index: 0,
        });
        let size = Size {
            width: DevicePixels(1),
            height: DevicePixels(1),
        };
        let mut build = || Ok(Some((size, Cow::Owned(vec![0, 0, 0, 255]))));

        // Regression test: before the fix, this panicked in flush_uploads
        atlas
            .get_or_insert_with(key.clone(), &mut build)?
            .expect("tile should be created");
        atlas.remove(&key);
        atlas.before_frame();
        Ok(())
    }

    /// Every step of a zoom has letters of its own. Their pages stay bounded,
    /// images stay, and a crowded window does not start over on every frame.
    #[test]
    fn pages_of_past_zoom_steps_are_freed() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        for letters in [1, 9, 40, 100] {
            let atlas = WgpuAtlas::new(device.clone(), queue.clone(), wgpu::TextureFormat::Bgra8Unorm);
            let image = try_insert(&atlas, image_key(1), 8, 8)?.unwrap();
            let mut trims = 0;
            for step in 0..240 {
                let now = atlas.trim();
                assert!(now - trims <= 1);
                trims = now;
                for letter in 0..letters {
                    let AtlasKey::Glyph(mut key) = glyph_key(letter) else { unreachable!() };
                    key.font_size = px(8. + step as f32 / 64.);
                    assert!(try_insert(&atlas, AtlasKey::Glyph(key), 1000, 1000)?.is_some());
                }
                let pages = atlas.0.lock().backend.storage[AtlasTextureKind::Monochrome].textures.iter().flatten().count();
                assert!(pages as u32 <= 68.max(5 * letters) + letters, "{letters} letters: {pages} pages at step {step}");
            }
            assert!(trims >= 1 && trims <= 240 / 3, "{letters} letters: {trims} trims");
            assert!(atlas.get_texture_info(image.texture_id).is_some());
        }
        Ok(())
    }

    #[test]
    fn remove_deallocates_tile_space_for_reuse() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        let small = Size {
            width: DevicePixels(64),
            height: DevicePixels(64),
        };
        let big = Size {
            width: DevicePixels(700),
            height: DevicePixels(700),
        };

        let make_key = |image_id: usize| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey, size: Size<DevicePixels>| {
            let byte_count = (size.width.0 as usize) * (size.height.0 as usize) * 4;
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((size, Cow::Owned(vec![0u8; byte_count]))))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let keeper_key = make_key(1);
        let big_key_a = make_key(2);
        let big_key_b = make_key(3);

        let keeper_tile = insert(keeper_key, small);
        let tile_a = insert(big_key_a.clone(), big);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);

        atlas.remove(&big_key_a);
        let tile_b = insert(big_key_b, big);
        assert_eq!(tile_b.texture_id, keeper_tile.texture_id);
        Ok(())
    }

    #[test]
    fn reused_texture_id_has_new_generation() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let size = Size {
            width: DevicePixels(700),
            height: DevicePixels(700),
        };
        let make_key = |image_id| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey| {
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((
                        size,
                        Cow::Owned(vec![0; size.width.0 as usize * size.height.0 as usize * 4]),
                    )))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let first_key = make_key(1);
        let first_tile = insert(first_key.clone());
        let first_generation = atlas
            .get_texture_info(first_tile.texture_id)
            .context("first texture should exist")?
            .generation;
        atlas.remove(&first_key);
        assert!(atlas.get_texture_info(first_tile.texture_id).is_none());

        let second_tile = insert(make_key(2));
        let second_generation = atlas
            .get_texture_info(second_tile.texture_id)
            .context("second texture should exist")?
            .generation;

        assert_eq!(second_tile.texture_id, first_tile.texture_id);
        assert_ne!(second_generation, first_generation);
        Ok(())
    }

    #[test]
    fn swizzle_upload_data_preserves_bgra_uploads() {
        let input = vec![0x10, 0x20, 0x30, 0x40];
        assert_eq!(
            swizzle_upload_data(&input, wgpu::TextureFormat::Bgra8Unorm),
            input
        );
    }

    #[test]
    fn swizzle_upload_data_converts_bgra_to_rgba() {
        let input = vec![0x10, 0x20, 0x30, 0x40, 0xAA, 0xBB, 0xCC, 0xDD];
        assert_eq!(
            swizzle_upload_data(&input, wgpu::TextureFormat::Rgba8Unorm),
            vec![0x30, 0x20, 0x10, 0x40, 0xCC, 0xBB, 0xAA, 0xDD]
        );
    }

    #[test]
    fn max_atlas_dimension_fits_bucketed_allocator() {
        let side = MAX_ATLAS_DIMENSION as i32;
        let square = size2(side, side);
        assert!(BucketedAtlasAllocator::new(square).allocate(square).is_some());
    }

    #[test]
    fn first_invalid_and_repeated_oversized_requests_leave_storage_untouched() -> anyhow::Result<()>
    {
        let (context, _) = WgpuContext::new_headless()?;
        let (device, queue) = test_device_with_limit(&context.adapter, 512)?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(atlas.0.lock().backend.max_texture_size, 512);

        for (i, (w, h)) in [(0, 16), (16, 0), (-4, 16), (513, 16), (16, 513), (2048, 2048)]
            .into_iter()
            .enumerate()
        {
            assert!(try_insert(&atlas, glyph_key(100 + i as u32), w, h).is_err());
            assert!(try_insert(&atlas, image_key(100 + i), w, h).is_err());
        }
        assert_eq!(storage_state(&atlas), (0, 0, 0, 0));

        // Valid glyphs and images allocate inside 512x512 textures (< DEFAULT_ATLAS_SIZE).
        let glyph = try_insert(&atlas, glyph_key(1), 16, 24)?.expect("valid glyph");
        let image = try_insert(&atlas, image_key(1), 64, 64)?.expect("valid image");
        assert_eq!(texture_size(&atlas, glyph.texture_id), (512, 512));
        assert_eq!(texture_size(&atlas, image.texture_id), (512, 512));
        atlas.before_frame();

        let state_before = storage_state(&atlas);
        for attempt in 0..4 {
            for (w, h) in [(513, 16), (16, 513), (1024, 1024), (0, 16)] {
                assert!(try_insert(&atlas, glyph_key(200 + attempt), w, h).is_err());
                assert!(try_insert(&atlas, image_key(200 + attempt as usize), w, h).is_err());
            }
        }
        assert_eq!(storage_state(&atlas), state_before);

        let cached = atlas
            .get_or_insert_with(glyph_key(1), &mut || anyhow::bail!("should hit cache"))?
            .expect("cached glyph");
        assert_eq!(cached, glyph);
        let second = try_insert(&atlas, glyph_key(2), 20, 24)?.expect("second glyph");
        assert_eq!(second.texture_id, glyph.texture_id);
        atlas.before_frame();
        Ok(())
    }

    #[test]
    fn handle_device_lost_refreshes_max_texture_size_for_smaller_replacement_device()
    -> anyhow::Result<()> {
        let (context, _) = WgpuContext::new_headless()?;
        let atlas = WgpuAtlas::from_context(&context);
        assert!(atlas.0.lock().backend.max_texture_size >= 1024);

        let old_tile = try_insert(&atlas, image_key(1), 768, 768)?.expect("768x768 on initial");
        let old_generation = atlas.get_texture_info(old_tile.texture_id).context("old")?.generation;

        // Recover onto a replacement device with max_texture_dimension_2d = 512 (< 1024).
        let (device, queue) = test_device_with_limit(&context.adapter, 512)?;
        let mut recovered = context.clone();
        recovered.device = device;
        recovered.queue = queue;
        atlas.handle_device_lost(&recovered);
        assert_eq!(atlas.0.lock().backend.max_texture_size, 512);
        assert!(atlas.get_texture_info(old_tile.texture_id).is_none());

        for attempt in 0..3 {
            assert!(try_insert(&atlas, image_key(10 + attempt), 768, 768).is_err());
        }
        assert_eq!(storage_state(&atlas), (0, 0, 0, old_generation + 1));

        let glyph = try_insert(&atlas, glyph_key(1), 32, 32)?.expect("recovered glyph");
        let boundary = try_insert(&atlas, image_key(2), 512, 512)?.expect("exact-limit image");
        let new_generation = atlas.get_texture_info(boundary.texture_id).context("new")?.generation;
        assert!(new_generation > old_generation);
        assert_eq!(texture_size(&atlas, glyph.texture_id), (512, 512));
        assert_eq!(texture_size(&atlas, boundary.texture_id), (512, 512));
        atlas.before_frame();
        Ok(())
    }
}
