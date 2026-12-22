//! iOS display handling using UIScreen.
//!
//! iOS has a simpler display model than macOS - typically just the main screen
//! and possibly an external display via AirPlay or USB-C.

use anyhow::Result;
use gpui::{px, size, Bounds, DisplayId, Pixels, PlatformDisplay};
use objc2::{class, msg_send};

use super::cg_types::ObjcCGRect;
use std::time::Duration;
use uuid::Uuid;

/// Represents an iOS display (UIScreen).
#[derive(Debug)]
pub(crate) struct IosDisplay {
    /// The UIScreen object
    screen: *mut objc2::runtime::AnyObject,
}

unsafe impl Send for IosDisplay {}
unsafe impl Sync for IosDisplay {}

impl IosDisplay {
    /// Wrap a `UIScreen` (for example `view.window.screen`).
    pub fn from_screen(screen: *mut objc2::runtime::AnyObject) -> Self {
        Self { screen }
    }

    /// The connected window scene's screen. Before the scene connects there is
    /// no scene context, so this falls back to `UIScreen.mainScreen`.
    pub fn primary() -> Self {
        unsafe {
            let scene = super::ffi::window_scene();
            let screen: *mut objc2::runtime::AnyObject = if scene.is_null() {
                msg_send![class!(UIScreen), mainScreen]
            } else {
                msg_send![scene, screen]
            };
            Self { screen }
        }
    }

    /// Get all connected screens.
    pub fn all() -> impl Iterator<Item = Self> {
        unsafe {
            let screens: *mut objc2::runtime::AnyObject = msg_send![class!(UIScreen), screens];
            let count: usize = msg_send![screens, count];

            (0..count).map(move |i| {
                let screen: *mut objc2::runtime::AnyObject = msg_send![screens, objectAtIndex: i];
                Self { screen }
            })
        }
    }

    /// Get the screen bounds in points.
    fn bounds_in_points(&self) -> ObjcCGRect {
        unsafe { msg_send![self.screen, bounds] }
    }

    /// Get the native scale factor of this screen.
    pub fn native_scale(&self) -> f32 {
        unsafe {
            let scale: f64 = msg_send![self.screen, nativeScale];
            scale as f32
        }
    }

    /// Get the current scale factor (may differ from native if zoomed).
    pub fn scale(&self) -> f32 {
        unsafe {
            let scale: f64 = msg_send![self.screen, scale];
            scale as f32
        }
    }

    /// Maximum refresh rate supported by this screen in Hz (`UIScreen.maximumFramesPerSecond`).
    pub fn maximum_frames_per_second(&self) -> Option<f32> {
        if self.screen.is_null() {
            return None;
        }
        unsafe {
            let fps: isize = msg_send![self.screen, maximumFramesPerSecond];
            (fps > 0).then_some(fps as f32)
        }
    }
}

impl PlatformDisplay for IosDisplay {
    fn refresh_interval(&self) -> Option<Duration> {
        self.maximum_frames_per_second()
            .and_then(|hz| gpui::refresh_interval_from_hz(f64::from(hz)))
    }

    fn id(&self) -> DisplayId {
        // iOS doesn't have display IDs like macOS, so we use the screen pointer as an ID
        DisplayId::new(self.screen as u64)
    }

    fn uuid(&self) -> Result<Uuid> {
        // iOS doesn't provide persistent UUIDs for displays like macOS does.
        // We generate a deterministic UUID based on the screen properties.
        let bounds = self.bounds_in_points();
        let scale = self.native_scale();

        // Create a deterministic UUID from screen properties independent of
        // portrait/landscape rotation so saved placement survives rotating.
        let w = bounds.width as u32;
        let h = bounds.height as u32;
        let bytes = format!(
            "ios-screen-{}-{}-{}",
            w.min(h),
            w.max(h),
            (scale * 100.0) as u32
        );

        Ok(Uuid::new_v5(&Uuid::NAMESPACE_OID, bytes.as_bytes()))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        let bounds = self.bounds_in_points();

        Bounds {
            origin: Default::default(),
            size: size(px(bounds.width as f32), px(bounds.height as f32)),
        }
    }
}
