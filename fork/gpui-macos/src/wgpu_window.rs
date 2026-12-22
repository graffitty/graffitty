//! AppKit owns the view and its scale. wgpu owns drawable acquisition and presentation.
use gpui::{DevicePixels, size};
use gpui_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};

pub type Context = GpuContext;

pub struct Renderer {
    // Drop the surface before releasing the layer it targets.
    inner: WgpuRenderer,
    layer: Retained<CAMetalLayer>,
    repaint: bool,
}

pub fn new_renderer(
    context: Context,
    transparent: bool,
    _use_display_p3: bool,
) -> anyhow::Result<Renderer> {
    let layer = CAMetalLayer::new();
    let config = WgpuSurfaceConfig {
        size: size(DevicePixels(1), DevicePixels(1)),
        transparent,
        preferred_present_mode: None,
    };
    // SAFETY: The retained layer outlives inner and stays on the AppKit thread.
    let inner = unsafe {
        WgpuRenderer::from_metal_layer(context, Retained::as_ptr(&layer).cast_mut().cast(), config)?
    };
    Ok(Renderer {
        inner,
        layer,
        repaint: false,
    })
}

impl std::ops::Deref for Renderer {
    type Target = WgpuRenderer;
    fn deref(&self) -> &WgpuRenderer {
        &self.inner
    }
}

impl std::ops::DerefMut for Renderer {
    fn deref_mut(&mut self) -> &mut WgpuRenderer {
        &mut self.inner
    }
}

impl Renderer {
    pub fn draw(&mut self, scene: &gpui::Scene) {
        let layer = self.layer_ptr().cast();
        // SAFETY: the surface is dropped before the retained AppKit layer.
        self.repaint |= unsafe { self.inner.draw_with_metal_layer(scene, layer) };
    }

    /// Whether the display link tick should force a frame, so an idle window
    /// still redraws: a repaint, a due recovery, or a frame skipped by a
    /// transient surface error. Skips retry on the next two ticks, then back
    /// off to one forced frame a second while the error persists.
    pub fn take_redraw_due(&mut self) -> bool {
        // Take both: a skip already covered by this forced frame must not
        // force another one.
        std::mem::take(&mut self.repaint) | self.inner.take_redraw_due()
    }

    pub fn layer_ptr(&self) -> *mut CAMetalLayer {
        Retained::as_ptr(&self.layer).cast_mut()
    }
    pub fn set_presents_with_transaction(&mut self, value: bool) {
        self.layer.setPresentsWithTransaction(value);
    }
    pub fn layer(&self) -> Option<&CAMetalLayer> {
        None
    }
    pub fn set_display_link_attached(&mut self, attached: bool) {
        debug_assert!(!attached);
    }
    pub fn set_frame_drawable(
        &mut self,
        drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>>,
    ) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
        debug_assert!(drawable.is_none());
        drawable
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;

    fn renderer() -> Option<Renderer> {
        let context: Context = Default::default();
        match new_renderer(context, false, false) {
            Ok(mut renderer) => {
                renderer.update_drawable_size(size(DevicePixels(16), DevicePixels(16)));
                Some(renderer)
            }
            Err(error) => {
                if std::env::var_os("GPUI_REQUIRE_GPU_TESTS").is_some() {
                    panic!("wgpu Metal renderer unavailable: {error:#}");
                }
                eprintln!("skipping: no wgpu Metal renderer: {error:#}");
                None
            }
        }
    }

    fn scene() -> gpui::Scene {
        let mut scene = gpui::Scene::default();
        scene.finish();
        scene
    }

    #[test]
    fn an_idle_tick_retries_a_skipped_frame_once_per_skip() {
        let Some(mut renderer) = renderer() else { return };
        renderer.draw(&scene());
        assert!(!renderer.take_redraw_due(), "a presented frame leaves nothing due");

        // A second acquire while this drawable is held must skip the frame.
        let held = renderer.hold_surface_texture().expect("acquire");
        renderer.draw(&scene());
        assert!(renderer.redraw_deadline().is_some());
        assert!(renderer.take_redraw_due(), "the next tick retries the skipped frame");
        assert!(!renderer.take_redraw_due(), "one forced frame per skip");

        drop(held);
        renderer.draw(&scene());
        assert!(renderer.redraw_deadline().is_none());
        assert!(!renderer.take_redraw_due(), "a presented retry leaves nothing due");
    }

    #[test]
    fn an_idle_tick_forces_the_recovering_draw() {
        let Some(mut renderer) = renderer() else { return };
        renderer.simulate_device_lost();
        assert!(renderer.take_redraw_due(), "the tick forces the draw that recovers");
        renderer.draw(&scene());
        assert!(!renderer.device_lost());
        assert!(renderer.take_redraw_due(), "rebuild the atlas after recovery");
        renderer.draw(&scene());
        assert!(!renderer.take_redraw_due());
    }
}
