#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::ffi::{c_int, c_void};

const PHASE_NONE: u64 = 0;
const PHASE_BEGAN: u64 = 1 << 0;
const PHASE_CHANGED: u64 = 1 << 2;
const PHASE_ENDED: u64 = 1 << 3;
const PHASE_CANCELLED: u64 = 1 << 4;

const NOTIFY_RESIGN_KEY: c_int = 0;
const NOTIFY_WILL_CLOSE: c_int = 1;
const NOTIFY_APP_RESIGN_ACTIVE: c_int = 2;

type PinchDeliver = extern "C" fn(*const c_void, f32, f32, f32, f32, f32, f32, f32);

unsafe extern "C" {
    fn gft_pinch_state_new() -> *mut c_void;
    fn gft_pinch_state_free(ptr: *mut c_void);
    fn gft_pinch_state_is_active(ptr: *mut c_void) -> bool;
    fn gft_pinch_state_is_tracking(ptr: *mut c_void) -> bool;
    fn gft_pinch_state_touches(
        ptr: *mut c_void,
        count: u32,
        began: bool,
        cancelled: bool,
        lo_x: f64,
        lo_y: f64,
        hi_x: f64,
        hi_y: f64,
        id0: u64,
        id1: u64,
        sender: *const c_void,
        deliver: PinchDeliver,
    );
    fn gft_pinch_state_magnify(
        ptr: *mut c_void,
        x: f64,
        y: f64,
        magnification: f64,
        phase: u64,
        sender: *const c_void,
        deliver: PinchDeliver,
    );
    fn gft_pinch_state_swallows_scroll(
        ptr: *mut c_void,
        precise: bool,
        phase: u64,
        momentum_phase: u64,
    ) -> bool;
    fn gft_pinch_state_test_notification(ptr: *mut c_void, kind: c_int, same_window: bool);
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Delivered {
    factor: f32,
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    ax: f32,
    ay: f32,
}

extern "C" fn record(
    sender: *const c_void,
    factor: f32,
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
    ax: f32,
    ay: f32,
) {
    let log = unsafe { &*(sender as *const RefCell<Vec<Delivered>>) };
    log.borrow_mut().push(Delivered { factor, x, y, dx, dy, ax, ay });
}

struct PinchHarness {
    raw: *mut c_void,
    events: RefCell<Vec<Delivered>>,
}

impl PinchHarness {
    fn new() -> Self {
        let raw = unsafe { gft_pinch_state_new() };
        assert!(!raw.is_null());
        Self { raw, events: RefCell::new(Vec::new()) }
    }

    fn is_active(&self) -> bool {
        unsafe { gft_pinch_state_is_active(self.raw) }
    }

    fn is_tracking(&self) -> bool {
        unsafe { gft_pinch_state_is_tracking(self.raw) }
    }

    fn touches(
        &self,
        count: u32,
        began: bool,
        cancelled: bool,
        lo: (f64, f64),
        hi: (f64, f64),
        ids: (u64, u64),
    ) {
        let sender = (&self.events as *const RefCell<Vec<Delivered>>).cast::<c_void>();
        unsafe {
            gft_pinch_state_touches(
                self.raw, count, began, cancelled, lo.0, lo.1, hi.0, hi.1, ids.0, ids.1, sender,
                record,
            );
        }
    }

    fn magnify(&self, point: (f64, f64), magnification: f64, phase: u64) {
        let sender = (&self.events as *const RefCell<Vec<Delivered>>).cast::<c_void>();
        unsafe {
            gft_pinch_state_magnify(self.raw, point.0, point.1, magnification, phase, sender, record);
        }
    }

    fn swallows_scroll(&self, precise: bool, phase: u64, momentum_phase: u64) -> bool {
        unsafe { gft_pinch_state_swallows_scroll(self.raw, precise, phase, momentum_phase) }
    }

    fn notify(&self, kind: c_int, same_window: bool) {
        unsafe { gft_pinch_state_test_notification(self.raw, kind, same_window) };
    }

    fn take_events(&self) -> Vec<Delivered> {
        std::mem::take(&mut *self.events.borrow_mut())
    }
}

impl Drop for PinchHarness {
    fn drop(&mut self) {
        unsafe { gft_pinch_state_free(self.raw) };
    }
}

#[test]
fn same_two_fingers_keep_panning_after_magnify_ended() {
    let pinch = PinchHarness::new();

    // Two fingers touch down, start pinching, then magnification ends while both fingers stay down.
    pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (101, 102));
    pinch.magnify((200.0, 150.0), 0.2, PHASE_BEGAN);
    pinch.magnify((200.0, 150.0), 0.0, PHASE_ENDED);

    assert!(pinch.is_active());
    assert!(pinch.is_tracking());
    assert_eq!(
        pinch.take_events(),
        vec![Delivered {
            factor: 1.2,
            x: 200.0,
            y: 150.0,
            dx: 0.0,
            dy: 0.0,
            ax: 200.0,
            ay: 150.0,
        }]
    );

    // Trackpad scroll events while the same two fingers remain down must stay suppressed.
    assert!(pinch.swallows_scroll(true, PHASE_BEGAN, PHASE_NONE));
    assert!(pinch.swallows_scroll(true, PHASE_CHANGED, PHASE_NONE));
    assert!(pinch.is_active());

    // Continued pan with the same two fingers delivers shared motion times 6.
    pinch.touches(2, false, false, (12.0, -17.0), (32.0, -7.0), (101, 102));
    assert!(pinch.is_active());
    assert_eq!(
        pinch.take_events(),
        vec![Delivered {
            factor: 1.0,
            x: 200.0,
            y: 150.0,
            dx: 12.0,
            dy: 18.0,
            ax: 200.0,
            ay: 150.0,
        }]
    );

    // Resuming magnification without lifting keeps the panned center and original anchor.
    pinch.magnify((999.0, 999.0), 0.1, PHASE_BEGAN);
    assert_eq!(
        pinch.take_events(),
        vec![Delivered {
            factor: 1.1,
            x: 212.0,
            y: 168.0,
            dx: 0.0,
            dy: 0.0,
            ax: 200.0,
            ay: 150.0,
        }]
    );

    // Lifting one finger ends the gesture and restores normal scrolling.
    pinch.touches(1, false, false, (12.0, -17.0), (12.0, -17.0), (101, 0));
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());
    assert!(!pinch.swallows_scroll(true, PHASE_BEGAN, PHASE_NONE));
}

#[test]
fn missed_touches_ended_clears_on_new_two_finger_contact_without_pan_jump() {
    let pinch = PinchHarness::new();

    // Start and finish magnification without ever receiving touchesEndedWithEvent:.
    pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (101, 102));
    pinch.magnify((200.0, 150.0), 0.2, PHASE_BEGAN);
    pinch.magnify((200.0, 150.0), 0.0, PHASE_ENDED);
    let _ = pinch.take_events();

    // Two new fingers land simultaneously at a distant trackpad position.
    pinch.touches(2, true, false, (60.0, -80.0), (80.0, -70.0), (201, 202));
    assert!(!pinch.is_active(), "new contact must clear stale pinch active state");
    assert!(pinch.is_tracking());
    assert!(pinch.take_events().is_empty(), "must not emit a pan jump from stale touchBounds");
    assert!(
        !pinch.swallows_scroll(true, PHASE_BEGAN, PHASE_NONE),
        "new two-finger scroll must pass through immediately"
    );

    // Even if touchesBeganWithEvent: was also missed, a different NSTouch.identity pair clears stale state.
    pinch.magnify((300.0, 250.0), 0.15, PHASE_BEGAN);
    pinch.magnify((300.0, 250.0), 0.0, PHASE_ENDED);
    let _ = pinch.take_events();
    assert!(pinch.is_active());

    pinch.touches(2, false, false, (15.0, -25.0), (35.0, -15.0), (301, 302));
    assert!(!pinch.is_active(), "changed touch identity pair must clear stale active state");
    assert!(pinch.is_tracking());
    assert!(pinch.take_events().is_empty());
    assert!(!pinch.swallows_scroll(true, PHASE_BEGAN, PHASE_NONE));
}

#[test]
fn missed_touches_ended_clears_on_post_lift_momentum_and_discrete_wheel() {
    let pinch = PinchHarness::new();

    // Active pinch before Magnify(Ended): discrete mouse wheel passes through without aborting live pinch.
    pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (101, 102));
    pinch.magnify((200.0, 150.0), 0.2, PHASE_BEGAN);
    assert!(!pinch.swallows_scroll(false, PHASE_NONE, PHASE_NONE));
    assert!(pinch.is_active());

    // After Magnify(Ended) with dropped touchesEnded, post-lift trackpad momentum clears stale state.
    pinch.magnify((200.0, 150.0), 0.0, PHASE_ENDED);
    assert!(pinch.is_active());
    assert!(!pinch.swallows_scroll(true, PHASE_NONE, PHASE_BEGAN));
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());

    // After Magnify(Ended) with dropped touchesEnded, discrete physical mouse wheel clears stale state.
    pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (201, 202));
    pinch.magnify((200.0, 150.0), 0.2, PHASE_BEGAN);
    pinch.magnify((200.0, 150.0), 0.0, PHASE_ENDED);
    assert!(pinch.is_active());
    assert!(!pinch.swallows_scroll(false, PHASE_NONE, PHASE_NONE));
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());
}

#[test]
fn pinch_resets_on_window_close_and_app_deactivation() {
    let pinch = PinchHarness::new();
    let activate = || {
        pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (101, 102));
        pinch.magnify((200.0, 150.0), 0.2, PHASE_BEGAN);
        pinch.magnify((200.0, 150.0), 0.0, PHASE_ENDED);
        assert!(pinch.is_active());
        assert!(pinch.is_tracking());
    };

    // Resigning key on another window does not affect this window; resigning key on this window resets.
    activate();
    pinch.notify(NOTIFY_RESIGN_KEY, false);
    assert!(pinch.is_active());
    pinch.notify(NOTIFY_RESIGN_KEY, true);
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());

    // Closing a non-key hovered window resets stale pinch state.
    activate();
    pinch.notify(NOTIFY_WILL_CLOSE, false);
    assert!(pinch.is_active());
    pinch.notify(NOTIFY_WILL_CLOSE, true);
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());

    // Application deactivation resets even a non-key window that never resigned key.
    activate();
    pinch.notify(NOTIFY_APP_RESIGN_ACTIVE, false);
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());
}

#[test]
fn touchless_magnify_and_cancellation_reset_cleanly() {
    let pinch = PinchHarness::new();

    // Without raw touches, Magnify(Ended) clears active immediately.
    pinch.magnify((120.0, 80.0), 0.1, PHASE_BEGAN);
    assert!(pinch.is_active());
    assert!(!pinch.is_tracking());
    pinch.magnify((120.0, 80.0), 0.0, PHASE_ENDED);
    assert!(!pinch.is_active());

    // Magnify(Cancelled) resets both active and tracking.
    pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (101, 102));
    pinch.magnify((120.0, 80.0), 0.1, PHASE_BEGAN);
    pinch.magnify((120.0, 80.0), 0.0, PHASE_CANCELLED);
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());

    // touchesCancelledWithEvent: resets both active and tracking.
    pinch.touches(2, true, false, (10.0, -20.0), (30.0, -10.0), (101, 102));
    pinch.magnify((120.0, 80.0), 0.1, PHASE_BEGAN);
    pinch.touches(2, false, true, (10.0, -20.0), (30.0, -10.0), (101, 102));
    assert!(!pinch.is_active());
    assert!(!pinch.is_tracking());
}
