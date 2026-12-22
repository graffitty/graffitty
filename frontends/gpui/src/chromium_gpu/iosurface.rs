//! A verified Chromium frame is immutable. Import its IOSurface on the
//! consuming window's device and retain the texture across camera frames.
use super::*;
use gpui_wgpu::{LayerCommands, wgpu};
use graffitty_chromium_video::surface::Surface;
use objc2::rc::Retained;
use objc2_metal::MTLTextureType;

#[derive(Clone)]
pub(super) struct FrameData {
    surface: Surface,
    imported: Arc<Mutex<Option<(wgpu::Device, wgpu::Texture)>>>,
}

impl FrameData {
    pub(super) fn new(surface: Surface) -> Self {
        Self {
            surface,
            imported: Default::default(),
        }
    }

    pub(super) fn get_width(&self) -> u32 {
        self.surface.width
    }
    pub(super) fn get_height(&self) -> u32 {
        self.surface.height
    }

    fn texture(&self, device: &wgpu::Device) -> Option<wgpu::Texture> {
        let mut cached = self.imported.lock().ok()?;
        if let Some((owner, texture)) = &*cached
            && owner == device
        {
            return Some(texture.clone());
        }
        let size = wgpu::Extent3d {
            width: self.surface.width,
            height: self.surface.height,
            depth_or_array_layers: 1,
        };
        let desc = wgpu::TextureDescriptor {
            label: Some("Chromium IOSurface"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        // SAFETY: metal_texture creates a retained, single-level BGRA8Unorm
        // texture on this exact device. The sender completed its copy before
        // transferring the surface. The texture owns the IOSurface reference.
        let texture = unsafe {
            let raw = {
                let hal = device.as_hal::<wgpu::hal::api::Metal>()?;
                let ptr = Retained::as_ptr(hal.raw_device()).cast_mut().cast();
                Retained::from_raw(self.surface.metal_texture(ptr).ok()?.cast())?
            };
            let hal_texture = wgpu::hal::metal::Device::texture_from_raw(
                raw,
                desc.format,
                MTLTextureType::Type2D,
                1,
                1,
                size.into(),
                None,
            );
            device.create_texture_from_hal::<wgpu::hal::api::Metal>(
                hal_texture,
                &desc,
                wgpu::TextureUses::RESOURCE,
            )
        };
        #[cfg(debug_assertions)]
        if std::env::var_os("GRAFFITTY_TEST_IOSURFACE").is_some() {
            eprintln!(
                "Imported Chromium IOSurface on wgpu {}x{}",
                size.width, size.height
            );
        }
        *cached = Some((device.clone(), texture.clone()));
        Some(texture)
    }

    // The existing browser smoke test reads chroma from a two-plane buffer.
    pub(super) fn fixture_picture(&self, renderer: &Renderer) -> Option<CVPixelBuffer> {
        unsafe {
            let raw = self
                .surface
                .metal_texture(gft_surface_device(renderer.0))
                .ok()?;
            let image = gft_surface_picture(renderer.0, raw);
            if image.is_null() {
                return None;
            }
            Some(CVPixelBuffer::wrap_under_create_rule(image))
        }
    }
}

pub(super) fn paint_frame(
    frame: &FrameData,
    bounds: Bounds<Pixels>,
    clip: (Bounds<Pixels>, Pixels),
    win: &mut Window,
) -> bool {
    win.paint_imported_layer(clip.0, clip.1, |commands| {
        let commands = commands.downcast_ref::<LayerCommands>()?;
        Some((bounds, commands.layer(frame.texture(commands.device())?)))
    })
}
