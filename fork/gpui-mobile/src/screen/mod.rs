//! Graffitty's mobile screen: one native surface, a stack of GPUI windows.
//!
//! Phones and tablets show one native surface. GPUI windows form a stack on
//! it: the newest window is presented and receives input; closing it
//! reveals the one below, and Android Back switches between them. The OS
//! glue (`android`, `ios`) owns the surface and its renderer, drives
//! frames and forwards touches and text here.
//!
//! Touches go to the front window raw first ([`gpui::TouchEvent`]); a
//! contact it does not claim reaches [`gesture::Gestures`], the
//! Godot-tuned recognizer that turns it into clicks, scrolls with momentum
//! and long presses.

#![cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]

mod gesture;
mod keys;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod window;

pub(crate) use gesture::*;
pub(crate) use keys::*;
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) use window::*;

#[cfg(any(target_os = "ios", target_os = "android"))]
use gpui::{Bounds, DisplayId, Pixels, PlatformDisplay, point};

/// The device screen, in logical pixels.
#[cfg(any(target_os = "ios", target_os = "android"))]
#[derive(Debug)]
pub(crate) struct MobileDisplay {
    pub(crate) bounds: Bounds<Pixels>,
}

#[cfg(any(target_os = "ios", target_os = "android"))]
impl PlatformDisplay for MobileDisplay {
    fn refresh_interval(&self) -> Option<std::time::Duration> {
        #[cfg(target_os = "android")]
        return Some(crate::android::frame_source::refresh_interval());
        #[cfg(target_os = "ios")]
        return crate::ios::IosDisplay::primary().refresh_interval();
    }

    fn id(&self) -> DisplayId {
        DisplayId::new(0)
    }

    fn uuid(&self) -> anyhow::Result<uuid::Uuid> {
        Ok(uuid::Uuid::from_u128(0x6772_6166_6669_7474_7900_0000_0000_0001))
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    fn default_bounds(&self) -> Bounds<Pixels> {
        Bounds::new(point(Pixels::ZERO, Pixels::ZERO), self.bounds.size)
    }
}
