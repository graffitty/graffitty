//! Forward raw UIKit contacts. GPUI owns pan recognition and momentum.

use gpui::{px, Pixels, Point, TouchPhase};
use objc2::msg_send;
use objc2::runtime::AnyObject;

use super::cg_types::ObjcCGPoint;

/// Touch phase from UIKit
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i64)]
pub enum UITouchPhase {
    Began = 0,
    Moved = 1,
    Stationary = 2,
    Ended = 3,
    Cancelled = 4,
}

impl From<i64> for UITouchPhase {
    fn from(value: i64) -> Self {
        match value {
            0 => UITouchPhase::Began,
            1 => UITouchPhase::Moved,
            2 => UITouchPhase::Stationary,
            3 => UITouchPhase::Ended,
            4 => UITouchPhase::Cancelled,
            _ => UITouchPhase::Cancelled,
        }
    }
}

impl From<UITouchPhase> for TouchPhase {
    fn from(phase: UITouchPhase) -> Self {
        match phase {
            UITouchPhase::Began => TouchPhase::Started,
            UITouchPhase::Moved => TouchPhase::Moved,
            UITouchPhase::Stationary => TouchPhase::Moved,
            UITouchPhase::Ended => TouchPhase::Ended,
            UITouchPhase::Cancelled => TouchPhase::Ended,
        }
    }
}

/// Convert a UITouch to a mouse position
pub fn touch_location_in_view(touch: *mut AnyObject, view: *mut AnyObject) -> Point<Pixels> {
    unsafe {
        let location: ObjcCGPoint = msg_send![touch, locationInView: view];
        Point::new(px(location.x as f32), px(location.y as f32))
    }
}

/// Get the touch phase from a UITouch
pub fn touch_phase(touch: *mut AnyObject) -> UITouchPhase {
    unsafe {
        let phase: i64 = msg_send![touch, phase];
        UITouchPhase::from(phase)
    }
}

thread_local! {
    static TOUCH_TIME: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Sampling time of the contact currently being delivered, including queued moves.
pub fn touch_time() -> std::time::Instant {
    TOUCH_TIME.with(|slot| slot.get()).unwrap_or_else(std::time::Instant::now)
}

pub(super) fn with_touch_time(touch: *mut AnyObject, send: impl FnOnce()) {
    use std::time::{Duration, Instant};
    // UITouch.timestamp and systemUptime share the device boot time.
    let timestamp: f64 = unsafe { msg_send![touch, timestamp] };
    let info: *mut AnyObject = unsafe { msg_send![objc2::class!(NSProcessInfo), processInfo] };
    let uptime: f64 = unsafe { msg_send![info, systemUptime] };
    let now = Instant::now();
    let sample = Duration::try_from_secs_f64(uptime - timestamp).ok()
        .and_then(|age| now.checked_sub(age)).unwrap_or(now);
    TOUCH_TIME.with(|slot| {
        let previous = slot.replace(Some(sample));
        send();
        slot.set(previous);
    });
}
