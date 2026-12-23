//! Graffitty: the `wgpu-renderer` presenter, with the DirectX 11 renderer's
//! window-facing methods.
//!
//! gpui-pre-wgpu draws with DX12 into a DirectComposition visual that it
//! creates for the HWND (`WgpuContext::instance`), so transparent, Mica and
//! Acrylic backgrounds compose as before. DirectWrite still rasterizes glyphs
//! on the CPU; the DirectX 11 devices stay for the platform's device-lost
//! watch, and wgpu recovers its own device inside `draw_with_window`.
//!
//! Filtered layers (the app's GPU effects) render on the same device. While
//! it is lost they return `None`, so effects replay unfiltered; the vsync
//! tick's `take_redraw_due` forces the draw that recovers the device, and
//! `take_repaint` repaints every layer on the new one.
use std::{
    cell::RefCell,
    num::NonZeroIsize,
    rc::{Rc, Weak},
    sync::Arc,
};

use anyhow::{Context as _, Result};
use gpui::{DevicePixels, GpuSpecs, PlatformAtlas, Scene, Size, WindowBackgroundAppearance, size};
use gpui_util::ResultExt;
use gpui_wgpu::{
    CompositorGpuHint, GpuContext, WgpuContext, WgpuRenderer, WgpuSurfaceConfig, wgpu,
};
use raw_window_handle as rwh;
use windows::Win32::Graphics::Dxgi::DXGI_ADAPTER_FLAG_SOFTWARE;

use crate::{DirectXDevices, HWND, font_rendering_params};

type SharedContextSlot<T> = RefCell<Weak<RefCell<Option<T>>>>;

thread_local! {
    /// One shared context for every live window on the platform thread, as on
    /// macOS. Live `WgpuRenderer`s are the strong owners (preserving sharing
    /// and multi-window device recovery); keeping only a `Weak` here ensures
    /// the last renderer drops `WgpuContext` and its `wgpu::Device`/`Queue`
    /// synchronously instead of during thread-exit TLS teardown, where
    /// `wgpu_core`'s `snatch` TLS may already be destroyed.
    static CONTEXT: SharedContextSlot<WgpuContext> = RefCell::new(Weak::new());
}

fn shared_context_from<T>(slot: &SharedContextSlot<T>) -> Rc<RefCell<Option<T>>> {
    let mut weak = slot.borrow_mut();
    if let Some(existing) = weak.upgrade() {
        return existing;
    }
    let context = Rc::new(RefCell::new(None));
    *weak = Rc::downgrade(&context);
    context
}

fn shared_context() -> GpuContext {
    CONTEXT.with(shared_context_from)
}

/// The HWND as a raw-window-handle source for wgpu surface creation and
/// recovery.
#[derive(Clone, Copy, Debug)]
struct Hwnd(NonZeroIsize);

impl rwh::HasWindowHandle for Hwnd {
    fn window_handle(&self) -> Result<rwh::WindowHandle<'_>, rwh::HandleError> {
        let raw = rwh::RawWindowHandle::Win32(rwh::Win32WindowHandle::new(self.0));
        // SAFETY: `WindowsWindowState` owns the renderer, and its HWND outlives it.
        Ok(unsafe { rwh::WindowHandle::borrow_raw(raw) })
    }
}

impl rwh::HasDisplayHandle for Hwnd {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        Ok(rwh::DisplayHandle::windows())
    }
}

pub(crate) struct WgpuWindowRenderer {
    renderer: WgpuRenderer,
    window: Hwnd,
    transparent: bool,
    repaint: bool,
}

impl WgpuWindowRenderer {
    /// `disable_direct_composition` comes from the same
    /// `GPUI_DISABLE_DIRECT_COMPOSITION` that `WgpuContext::instance` reads,
    /// so the swapchain kind always matches the window's
    /// `WS_EX_NOREDIRECTIONBITMAP`.
    pub(crate) fn new(
        hwnd: HWND,
        directx_devices: &DirectXDevices,
        _disable_direct_composition: bool,
    ) -> Result<Self> {
        let window = Hwnd(NonZeroIsize::new(hwnd.0 as isize).context("Null window handle")?);
        let config = WgpuSurfaceConfig {
            size: size(DevicePixels(1), DevicePixels(1)),
            transparent: false,
            // Frames are paced by the platform's vsync thread (DwmFlush), as
            // the DirectX 11 renderer's Present(0): present must not wait again.
            preferred_present_mode: Some(wgpu::PresentMode::Mailbox),
        };
        let compositor_gpu = compositor_gpu(directx_devices);
        #[cfg(not(feature = "e2e"))]
        let renderer = WgpuRenderer::new(shared_context(), &window, config, compositor_gpu);
        // Windowless tests run on a desktop that Windows never displays.
        #[cfg(feature = "e2e")]
        let renderer = WgpuRenderer::offscreen(shared_context(), config, compositor_gpu);
        let mut renderer = renderer.context("Creating wgpu renderer")?;
        // DirectWrite's rendering parameters, as the DirectX 11 renderer
        // uploads them: same subpixel order, gamma and enhanced contrast.
        let font = font_rendering_params();
        renderer.set_subpixel_layout(font.is_bgr);
        renderer.set_text_contrast(
            font.gamma_ratios,
            font.grayscale_enhanced_contrast,
            font.subpixel_enhanced_contrast,
        );
        Ok(Self {
            renderer,
            window,
            transparent: false,
            repaint: false,
        })
    }

    pub(crate) fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.renderer.sprite_atlas().clone()
    }

    pub(crate) fn filter_layer(
        &mut self,
        scene: &Scene,
        extent: Option<[u64; 2]>,
        filter: &mut gpui::LayerFilter<'_>,
    ) -> Option<gpui::LayerTexture> {
        self.renderer.filter_layer(scene, extent, filter)
    }

    pub(crate) fn filter_cached_layer(
        &mut self,
        source: &gpui::LayerTexture,
        filter: &mut gpui::LayerFilter<'_>,
    ) -> Option<gpui::LayerTexture> {
        self.renderer.filter_cached_layer(source, filter)
    }

    /// wgpu watches its own device; the DirectX 11 device-lost broadcast
    /// needs nothing here. The window forces the next render as usual.
    pub(crate) fn handle_device_lost(&mut self, _directx_devices: &DirectXDevices) -> Result<()> {
        Ok(())
    }

    pub(crate) fn draw(
        &mut self,
        scene: &Scene,
        background_appearance: WindowBackgroundAppearance,
    ) -> Result<()> {
        let transparent = background_appearance != WindowBackgroundAppearance::Opaque;
        if transparent != self.transparent {
            self.transparent = transparent;
            self.renderer.update_transparency(transparent);
        }
        self.repaint |= self.renderer.draw_with_window(scene, &self.window);
        Ok(())
    }

    /// A recovered device or a reset atlas needs a freshly painted scene, and
    /// a lost device retries recovery only on a draw, which an unchanged view
    /// would otherwise skip. Asking only when the retry is due keeps a failed
    /// recovery to one forced frame a second instead of one every vsync.
    pub(crate) fn take_repaint(&mut self) -> bool {
        std::mem::take(&mut self.repaint) || self.renderer.recovery_due()
    }

    /// Whether the vsync tick should force a frame, so an idle window still
    /// redraws: a lost device's recovery backoff expired, or a frame skipped
    /// by a transient surface error is due another try. Both back off to one
    /// forced frame a second while the error persists.
    pub(crate) fn take_redraw_due(&mut self) -> bool {
        self.renderer.take_redraw_due()
    }

    /// The window's scene through a filtered layer, read back without
    /// presenting.
    #[cfg(any(feature = "test-support", feature = "e2e"))]
    pub(crate) fn render_to_image(
        &mut self,
        scene: &Scene,
        _background_appearance: WindowBackgroundAppearance,
    ) -> Result<image::RgbaImage> {
        self.renderer.render_to_image(scene)
    }

    pub(crate) fn resize(&mut self, new_size: Size<DevicePixels>) -> Result<()> {
        self.renderer.update_drawable_size(new_size);
        Ok(())
    }

    pub(crate) fn gpu_specs(&self) -> Result<GpuSpecs> {
        self.renderer
            .gpu_specs()
            .context("The wgpu renderer has no GPU resources")
    }

    pub(crate) fn mark_drawable(&mut self) {}
}

/// The adapter DirectX 11 and DirectComposition use (DXGI adapter 0), so
/// wgpu draws on the same GPU instead of preferring a discrete one on a hybrid
/// laptop. wgpu's DX12 adapters report the same DXGI vendor and device IDs.
fn compositor_gpu(devices: &DirectXDevices) -> Option<CompositorGpuHint> {
    // SAFETY: `adapter` is a live DXGI adapter owned by `devices`.
    let desc = unsafe { devices.adapter.GetDesc1() }.log_err()?;
    let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    adapter_hint(desc.VendorId, desc.DeviceId, software)
}

/// No hint for WARP, which wgpu already ranks last, or an unknown device.
fn adapter_hint(vendor_id: u32, device_id: u32, software: bool) -> Option<CompositorGpuHint> {
    (!software && device_id != 0).then_some(CompositorGpuHint {
        vendor_id,
        device_id,
    })
}

#[cfg(test)]
mod tests {
    use super::{SharedContextSlot, adapter_hint, shared_context_from};
    use gpui_wgpu::CompositorGpuHint;
    use std::{
        cell::Cell,
        rc::{Rc, Weak},
    };

    /// Filtered layers, presents and device recovery on a real DX12 device
    /// in a hidden window; skipped without a GPU, as on a headless CI
    /// runner, unless `GPUI_REQUIRE_GPU_TESTS=1`.
    #[cfg(feature = "test-support")]
    mod layers {
        use super::super::{CONTEXT, DirectXDevices, WgpuWindowRenderer};
        use crate::HWND;
        use anyhow::Context as _;
        use gpui::{
            BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges, Hsla, Point, Quad,
            Scene, Size, WindowBackgroundAppearance,
        };
        use gpui_wgpu::{LayerCommands, WgpuLayer};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_NOREDIRECTIONBITMAP, WS_POPUP,
        };
        use windows::core::w;

        const SIZE: i32 = 32;

        /// A hidden 32 x 32 popup; closed on drop.
        struct TestWindow(HWND);

        impl Drop for TestWindow {
            fn drop(&mut self) {
                // SAFETY: this test created the window on this thread.
                let _ = unsafe { DestroyWindow(self.0) };
            }
        }

        /// The renderer on a hidden window, or `None` without a DX12 window
        /// renderer. `GPUI_REQUIRE_GPU_TESTS=1` (the renderer test runner on
        /// Windows) turns that skip into a failure naming the cause.
        fn renderer() -> Option<(TestWindow, WgpuWindowRenderer)> {
            match try_renderer() {
                Ok(renderer) => Some(renderer),
                Err(err)
                    if std::env::var_os("GPUI_REQUIRE_GPU_TESTS")
                        .is_some_and(|value| value == "1") =>
                {
                    panic!("GPUI_REQUIRE_GPU_TESTS=1, but no DX12 window renderer: {err:#}")
                }
                Err(err) => {
                    eprintln!("skipping: no DX12 window renderer: {err:#}");
                    None
                }
            }
        }

        fn try_renderer() -> anyhow::Result<(TestWindow, WgpuWindowRenderer)> {
            let devices = DirectXDevices::new().context("DirectX 11 devices")?;
            // SAFETY: STATIC is a system class; no parent, menu or create data.
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_NOREDIRECTIONBITMAP,
                    w!("STATIC"),
                    None,
                    WS_POPUP,
                    0,
                    0,
                    SIZE,
                    SIZE,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .context("hidden window")?;
            let window = TestWindow(hwnd);
            let mut renderer =
                WgpuWindowRenderer::new(hwnd, &devices, false).context("wgpu window renderer")?;
            renderer
                .resize(Size { width: DevicePixels(SIZE), height: DevicePixels(SIZE) })
                .context("first resize")?;
            Ok((window, renderer))
        }

        fn quad(x: f32, width: f32, color: Hsla) -> Quad {
            let bounds = Bounds {
                origin: Point { x: x.into(), y: 0f32.into() },
                size: Size { width: width.into(), height: (SIZE as f32).into() },
            };
            Quad {
                order: 0,
                border_style: BorderStyle::Solid,
                bounds,
                content_mask: ContentMask { bounds },
                background: color.into(),
                border_color: color,
                corner_radii: Corners::default(),
                border_widths: Edges::default(),
            }
        }

        /// Red on the left half, blue on the right.
        fn scene() -> Scene {
            let mut scene = Scene::default();
            let half = SIZE as f32 / 2.;
            scene.insert_primitive(quad(0., half, gpui::red()));
            scene.insert_primitive(quad(half, half, gpui::blue()));
            scene.finish();
            scene
        }

        fn assert_rgb(image: &image::RgbaImage, x: u32, expected: [u8; 3]) {
            let pixel = image.get_pixel(x, SIZE as u32 / 2).0;
            for channel in 0..3 {
                assert!(
                    pixel[channel].abs_diff(expected[channel]) <= 2,
                    "pixel {x}: {pixel:?}, expected {expected:?}"
                );
            }
        }

        #[test]
        fn window_scene_renders_through_a_filtered_layer() {
            let Some((_window, mut renderer)) = renderer() else { return };
            let image = renderer
                .render_to_image(&scene(), WindowBackgroundAppearance::Opaque)
                .expect("capture");
            assert_eq!(image.dimensions(), (SIZE as u32, SIZE as u32));
            assert_rgb(&image, 4, [255, 0, 0]);
            assert_rgb(&image, SIZE as u32 - 4, [0, 0, 255]);
        }

        #[test]
        fn filters_receive_the_layer_and_its_commands() {
            let Some((_window, mut renderer)) = renderer() else { return };
            let mut calls = 0;
            let layer = renderer.filter_layer(&scene(), Some([16, 8]), &mut |layer, commands| {
                calls += 1;
                let commands = commands.downcast_mut::<LayerCommands>()?;
                let texture = commands.texture(layer)?;
                assert_eq!((texture.width(), texture.height()), (16, 8));
                Some(layer.clone())
            });
            assert_eq!(calls, 1);
            let layer = layer.expect("filtered layer");
            assert_eq!(layer.get::<WgpuLayer>().map(WgpuLayer::extent), Some([16, 8]));
            let cached = renderer.filter_cached_layer(&layer, &mut |source, commands| {
                commands.downcast_mut::<LayerCommands>()?.texture(source)?;
                Some(source.clone())
            });
            assert!(cached.is_some(), "a cached layer filters on its own device");
        }

        #[test]
        fn a_lost_device_skips_filters_and_asks_for_recovery() {
            let Some((_window, mut renderer)) = renderer() else { return };
            let layer = renderer
                .filter_layer(&scene(), None, &mut |layer, _| Some(layer.clone()))
                .expect("filtered layer before the loss");
            renderer.renderer.simulate_device_lost();
            let mut calls = 0;
            let mut filter = |layer: &gpui::LayerTexture, _: &mut dyn std::any::Any| {
                calls += 1;
                Some(layer.clone())
            };
            assert!(renderer.filter_layer(&scene(), None, &mut filter).is_none());
            assert!(renderer.filter_cached_layer(&layer, &mut filter).is_none());
            assert_eq!(calls, 0, "no filter runs on a lost device");
            assert!(renderer.take_redraw_due(), "the vsync tick forces the recovering draw");
            assert!(renderer.take_repaint(), "and asks for a full repaint");
        }

        /// Presents on the window's composition swapchain, opaque then
        /// transparent, then recovers twice from a device loss. Each recovery
        /// drops the old surface before creating the HWND's new
        /// DirectComposition target, which fails while the old one lives.
        #[test]
        fn presents_then_recovers_after_device_loss() {
            let Some((_window, mut renderer)) = renderer() else { return };
            for appearance in [
                WindowBackgroundAppearance::Opaque,
                WindowBackgroundAppearance::Transparent,
            ] {
                renderer.draw(&scene(), appearance).expect("draw");
                assert!(renderer.renderer.draw(&scene()), "{appearance:?} frame presents");
            }
            for loss in 1..=2 {
                renderer.renderer.simulate_device_lost();
                renderer
                    .draw(&scene(), WindowBackgroundAppearance::Transparent)
                    .expect("draw");
                assert!(!renderer.renderer.device_lost(), "recovery {loss} replaced the device");
                assert!(renderer.take_repaint(), "recovery {loss} asks for a repaint");
                assert!(renderer.renderer.draw(&scene()), "recovery {loss} presents");
                assert!(!renderer.take_redraw_due(), "recovery {loss} leaves nothing to retry");
            }
        }

        /// A configure that fails (a resize while a frame is still held)
        /// leaves wgpu's surface unconfigured. Draws every tick retry it a few
        /// times, not once per draw, and present once it succeeds.
        #[test]
        fn a_failed_configure_retries_with_backoff_then_presents() {
            let Some((_window, mut renderer)) = renderer() else { return };
            assert!(renderer.renderer.draw(&scene()));
            let held = renderer.renderer.hold_surface_texture().expect("acquire");
            let half = Size { width: DevicePixels(SIZE / 2), height: DevicePixels(SIZE / 2) };
            renderer.resize(half).expect("resize");
            assert_eq!(
                renderer.renderer.surface_configure_failures(),
                (0, true),
                "a held frame fails the resize configure"
            );
            for _ in 0..120 {
                renderer.renderer.draw(&scene());
            }
            // Three tries on consecutive draws, then 50, 100 and 200 ms apart:
            // far fewer than the draws, which take well under 350 ms.
            let (failures, _) = renderer.renderer.surface_configure_failures();
            assert!(failures <= 6, "{failures} configures for 120 draws");

            drop(held);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !renderer.renderer.draw(&scene()) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "no present 3 s after the frame was released: {:?}",
                    renderer.renderer.surface_configure_failures()
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(renderer.renderer.surface_configure_failures(), (0, false));
        }

        /// A reconfigure refused inside `draw` (a lost or outdated surface,
        /// or a refused opt-in) keeps a desktop window's surface: the next
        /// draw configures it again and presents. iOS waits for its host to
        /// replace the surface after a failed reconfigure.
        #[test]
        fn a_refused_reconfigure_keeps_the_window_surface() {
            let Some((_window, mut renderer)) = renderer() else { return };
            assert!(renderer.renderer.draw(&scene()));
            renderer.renderer.simulate_reconfigure_failure();
            assert!(renderer.renderer.is_configured(), "the window keeps its surface");
            assert_eq!(renderer.renderer.surface_configure_failures(), (1, true));
            assert!(renderer.renderer.draw(&scene()), "the next draw configures and presents");
            assert_eq!(renderer.renderer.surface_configure_failures(), (0, false));
        }

        /// Two live windows share one context across multi-window device
        /// recovery, dropping the last window releases the GPU context before
        /// thread exit, and a later window recreates a fresh context on demand.
        #[test]
        fn shared_context_recovers_across_windows_and_drops_before_thread_exit() {
            let Some((window_a, mut first)) = renderer() else { return };
            assert_eq!(CONTEXT.with(|slot| slot.borrow().strong_count()), 1);

            let Some((window_b, mut second)) = renderer() else { return };
            assert_eq!(
                CONTEXT.with(|slot| slot.borrow().strong_count()),
                2,
                "live windows must share the upgraded context"
            );

            first.renderer.simulate_device_lost();
            assert!(first.renderer.device_lost());
            assert!(
                second.renderer.device_lost(),
                "both windows observe the same shared device loss"
            );

            first
                .draw(&scene(), WindowBackgroundAppearance::Opaque)
                .expect("first window recovery draw");
            assert!(!first.renderer.device_lost(), "first window recreated the shared context");
            assert!(second.renderer.device_lost(), "second window has not adopted it yet");

            second
                .draw(&scene(), WindowBackgroundAppearance::Opaque)
                .expect("second window recovery draw");
            assert!(!second.renderer.device_lost(), "second window adopted the recovered context");
            assert_eq!(CONTEXT.with(|slot| slot.borrow().strong_count()), 2);
            assert!(first.renderer.draw(&scene()), "first window presents after recovery");
            assert!(second.renderer.draw(&scene()), "second window presents after recovery");

            drop(first);
            drop(window_a);
            assert_eq!(
                CONTEXT.with(|slot| slot.borrow().strong_count()),
                1,
                "remaining window keeps the shared context alive"
            );

            drop(second);
            drop(window_b);
            assert!(
                CONTEXT.with(|slot| slot.borrow().upgrade().is_none()),
                "dropping the last window releases the GPU context before TLS teardown"
            );

            let Some((window_c, mut third)) = renderer() else { return };
            assert_eq!(CONTEXT.with(|slot| slot.borrow().strong_count()), 1);
            let image = third
                .render_to_image(&scene(), WindowBackgroundAppearance::Opaque)
                .expect("recreated context renders");
            assert_eq!(image.dimensions(), (SIZE as u32, SIZE as u32));
            assert_rgb(&image, 4, [255, 0, 0]);
            assert_rgb(&image, SIZE as u32 - 4, [0, 0, 255]);

            drop(third);
            drop(window_c);
            assert!(
                CONTEXT.with(|slot| slot.borrow().upgrade().is_none()),
                "recreated context also drops before thread exit"
            );
        }
    }

    #[test]
    fn shared_context_releases_on_last_drop_and_recreates_on_demand() {
        struct Guard {
            id: usize,
            drops: Rc<Cell<usize>>,
        }
        impl Drop for Guard {
            fn drop(&mut self) {
                self.drops.set(self.drops.get() + 1);
            }
        }

        let slot = SharedContextSlot::<Guard>::new(Weak::new());
        let drops = Rc::new(Cell::new(0));

        let first = shared_context_from(&slot);
        *first.borrow_mut() = Some(Guard { id: 1, drops: Rc::clone(&drops) });
        let second = shared_context_from(&slot);
        assert!(Rc::ptr_eq(&first, &second));
        assert_eq!(second.borrow().as_ref().map(|g| g.id), Some(1));

        // Multi-window recovery replaces the inner value in place without breaking sharing.
        *first.borrow_mut() = None;
        assert_eq!(drops.get(), 1);
        *first.borrow_mut() = Some(Guard { id: 2, drops: Rc::clone(&drops) });
        assert_eq!(second.borrow().as_ref().map(|g| g.id), Some(2));
        let third = shared_context_from(&slot);
        assert!(Rc::ptr_eq(&first, &third));
        assert_eq!(third.borrow().as_ref().map(|g| g.id), Some(2));

        // Closing one window while another stays alive keeps the shared context alive.
        drop(first);
        drop(third);
        assert_eq!(drops.get(), 1);
        assert!(slot.borrow().upgrade().is_some());

        // Dropping the last renderer releases the GPU context synchronously instead of at TLS exit.
        drop(second);
        assert_eq!(drops.get(), 2, "last owner must drop context immediately");
        assert!(slot.borrow().upgrade().is_none(), "TLS must not retain a strong reference");

        // A later window recreates a fresh context cell on demand.
        let recreated = shared_context_from(&slot);
        assert!(recreated.borrow().is_none());
        *recreated.borrow_mut() = Some(Guard { id: 3, drops: Rc::clone(&drops) });
        drop(recreated);
        assert_eq!(drops.get(), 3);
        assert!(slot.borrow().upgrade().is_none());
    }

    #[test]
    fn hints_the_hardware_adapter_only() {
        assert_eq!(
            adapter_hint(0x8086, 0x46a6, false),
            Some(CompositorGpuHint {
                vendor_id: 0x8086,
                device_id: 0x46a6
            })
        );
        assert_eq!(adapter_hint(0x1414, 0x008c, true), None);
        assert_eq!(adapter_hint(0x8086, 0, false), None);
    }
}
