//! Vsync-paced, demand-driven frames for the Android loops.
//!
//! Both loops — [`jni::run_event_loop`](super::jni::run_event_loop) over
//! `android-activity` and the [`host`](super::host) render thread — used to
//! call [`AndroidWindow::request_frame`](super::window::AndroidWindow::request_frame)
//! on every iteration and pace themselves with a sleep, leaving the frame rate
//! to the swapchain: with `Mailbox` presentation a scrolling window was drawn
//! as fast as the CPU could lay it out, most of those frames were dropped by
//! the compositor, and an idle window still cost a wakeup every 500 µs.
//!
//! Now the loop draws only when GPUI asked for a frame *and* a vsync has
//! passed since:
//!
//! 1. GPUI raises demand through `PlatformWindow::frame_waker` /
//!    `schedule_frame` (both forwarded here by `AndroidPlatformWindow`), a
//!    surface swap or a resume raise it through [`resume`], and software
//!    keyboard input raises it from the UI thread through [`wake`].
//! 2. The first demand since the last frame asks the vsync thread to post
//!    one `AChoreographer` frame callback. When it fires, the vsync thread
//!    marks a frame due and wakes the loop's `ALooper`.
//! 3. The loop takes the due frame with [`take_frame`] and ticks GPUI once.
//!    A frame that left the window dirty (an animation, a fling) re-raises
//!    demand from inside the tick, which posts the next callback.
//!
//! Between frames the loop blocks on the looper for as long as
//! [`poll_timeout`] allows; input and lifecycle commands reach the looper
//! through their own file descriptors and main-thread tasks wake it with
//! `ALooper_wake`, so nothing is missed while it sleeps.
//!
//! The choreographer lives on its own thread rather than the loop's looper
//! because `android-activity` treats every looper source it did not register
//! as an error (`Spurious ALOOPER_POLL_CALLBACK`, logged on each delivery —
//! at 60 Hz that is a logcat flood); a plain `ALooper_wake` is the one signal
//! it accepts silently. The hop costs a few microseconds per frame.
//!
//! The pacing itself lives in the platform-neutral, unit-tested
//! [`FramePacer`]; this module is the thread-local instance plus the vsync
//! thread and `ALooper` glue around it. Without a choreographer (no looper
//! available to the vsync thread) the pacer spaces frames by a 60 Hz clock.

use std::{
    cell::{Cell, RefCell},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use gpui::FrameRequestSource;
use ndk::looper::ForeignLooper;

use crate::frame_pacer::FramePacer;

/// Longest the loop blocks with nothing due; a missed wakeup costs at most
/// this much latency instead of a frozen app.
const IDLE_POLL_CAP: Duration = Duration::from_secs(1);

/// Default refresh interval before the display mode reports the real refresh
/// period (60 Hz).
const DEFAULT_REFRESH_INTERVAL_NS: u64 = 16_666_667;

/// Current display refresh interval in nanoseconds, updated from the Android
/// `Display.Mode` on window init, resume, and configuration changes so
/// 60 / 90 / 120 / 144 Hz and ARR all pace accurately.
static LIVE_REFRESH_INTERVAL_NS: AtomicU64 = AtomicU64::new(DEFAULT_REFRESH_INTERVAL_NS);

/// Configured minimum frame intervals (`max_fps` / `inactive_max_fps`) in
/// nanoseconds (`0` = uncapped / display native).
static ACTIVE_FRAME_INTERVAL_NS: AtomicU64 = AtomicU64::new(0);
static INACTIVE_FRAME_INTERVAL_NS: AtomicU64 = AtomicU64::new(0);

/// Whether the window is currently active/focused (for selecting between
/// active and inactive frame intervals).
static WINDOW_ACTIVE: AtomicBool = AtomicBool::new(true);

/// Wall-clock `Instant` captured when the most recent `AChoreographer` vsync
/// callback fired, before waking the main looper.
static LAST_VSYNC_AT: Mutex<Option<Instant>> = Mutex::new(None);

thread_local! {
    /// The loop thread's pacer, installed by [`install`].
    static PACER: RefCell<Option<FramePacer>> = const { RefCell::new(None) };
    /// When the loop thread last took a frame (for throttling to `effective_frame_interval`).
    static LAST_TAKEN_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The loop thread's `ALooper`, for [`wake`] from other threads.
static MAIN_LOOPER: Mutex<Option<Arc<ForeignLooper>>> = Mutex::new(None);

#[must_use]
pub(crate) struct LoopRegistration(Option<Arc<ForeignLooper>>);

impl Drop for LoopRegistration {
    fn drop(&mut self) {
        let mut current = MAIN_LOOPER.lock().unwrap_or_else(|e| e.into_inner());
        if self.0.as_ref().zip(current.as_ref()).is_some_and(|(owner, active)| Arc::ptr_eq(owner, active)) {
            *current = None;
        }
    }
}

/// The vsync thread's `ALooper`; null while it has no choreographer.
static VSYNC_LOOPER: AtomicPtr<ndk_sys::ALooper> = AtomicPtr::new(ptr::null_mut());

/// The vsync thread, spawned once per process; `true` if it found a
/// choreographer.
static VSYNC_THREAD: OnceLock<bool> = OnceLock::new();

/// The loop asked the vsync thread to post a frame callback.
static POST_REQUESTED: AtomicBool = AtomicBool::new(false);

/// A frame callback fired and its frame has not been handed to the pacer yet.
static FRAME_DUE: AtomicBool = AtomicBool::new(false);

/// Demand raised from a thread that is not the loop thread; the loop turns it
/// into [`schedule_frame`] on its next iteration.
static OFF_THREAD_DEMAND: AtomicBool = AtomicBool::new(false);

/// Installs the pacer on the calling thread, which must own an `ALooper`
/// (`android-activity`'s native thread, or the host render thread after
/// `ALooper_prepare`). Idempotent; spawns the vsync thread on first use.
pub(crate) fn install() -> LoopRegistration {
    let looper = ForeignLooper::for_thread().map(Arc::new);
    *MAIN_LOOPER.lock().unwrap_or_else(|e| e.into_inner()) = looper.clone();

    let has_choreographer = *VSYNC_THREAD.get_or_init(spawn_vsync_thread);
    let interval = target_interval();
    PACER.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        let pacer = if has_choreographer {
            FramePacer::with_vsync(
                Box::new(|| {
                    POST_REQUESTED.store(true, Ordering::Release);
                    wake_looper(&VSYNC_LOOPER);
                }),
                interval,
            )
        } else {
            log::warn!("frame_source: no AChoreographer available; pacing by clock");
            FramePacer::with_clock(interval)
        };
        *slot.borrow_mut() = Some(pacer);
    });
    LoopRegistration(looper)
}

/// The active display refresh interval reported by Android's `Display.Mode`.
pub(crate) fn refresh_interval() -> Duration {
    Duration::from_nanos(LIVE_REFRESH_INTERVAL_NS.load(Ordering::Relaxed))
}

/// Seeds the pacer's refresh interval from an Android `Display.Mode` refresh
/// rate in Hz. Invalid rates leave the current interval unchanged.
pub(crate) fn set_refresh_rate_hz(hz: f32) {
    if let Some(interval) = crate::frame_pacer::interval_from_hz(hz) {
        LIVE_REFRESH_INTERVAL_NS.store(interval.as_nanos() as u64, Ordering::Relaxed);
    }
}

/// Configures minimum active and inactive frame intervals (`max_fps` /
/// `inactive_max_fps`). Pass `None` to leave a state uncapped (native display rate).
pub(crate) fn set_frame_intervals(active: Option<Duration>, inactive: Option<Duration>) {
    let encode = |d: Option<Duration>| {
        d.filter(|d| !d.is_zero())
            .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
            .unwrap_or(0)
    };
    ACTIVE_FRAME_INTERVAL_NS.store(encode(active), Ordering::Relaxed);
    INACTIVE_FRAME_INTERVAL_NS.store(encode(inactive), Ordering::Relaxed);
    wake();
}

/// Records whether the window is active so [`effective_frame_interval`] picks
/// the active or inactive frame-rate cap.
pub(crate) fn set_window_active(active: bool) {
    if WINDOW_ACTIVE.swap(active, Ordering::Relaxed) != active {
        wake();
    }
}

/// Configured minimum frame interval for the current active/inactive state, or
/// `None` when uncapped.
pub(crate) fn effective_frame_interval() -> Option<Duration> {
    let decode = |ns: u64| (ns > 0).then(|| Duration::from_nanos(ns));
    let active_cap = decode(ACTIVE_FRAME_INTERVAL_NS.load(Ordering::Relaxed));
    if WINDOW_ACTIVE.load(Ordering::Relaxed) {
        active_cap
    } else {
        let inactive_cap = decode(INACTIVE_FRAME_INTERVAL_NS.load(Ordering::Relaxed));
        match (active_cap, inactive_cap) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Target frame interval combining the display refresh interval and any
/// configured frame-rate cap (whichever is longer).
fn target_interval() -> Duration {
    match effective_frame_interval() {
        Some(cap) => refresh_interval().max(cap),
        None => refresh_interval(),
    }
}

/// Remaining time before the configured frame-rate cap allows another frame.
fn throttle_remaining(now: Instant) -> Option<Duration> {
    let cap = effective_frame_interval()?;
    let last = LAST_TAKEN_AT.with(|cell| cell.get())?;
    (last + cap)
        .checked_duration_since(now)
        .filter(|d| !d.is_zero())
}

/// Returns the most recent hardware vsync signal timestamp and its source for
/// `RequestFrameOptions`.
pub(crate) fn take_vsync_signal() -> (Option<Instant>, FrameRequestSource) {
    let signal_at = LAST_VSYNC_AT.lock().ok().and_then(|mut slot| slot.take());
    let source = if VSYNC_THREAD.get().copied().unwrap_or(false) && signal_at.is_some() {
        FrameRequestSource::NativeCallback
    } else {
        FrameRequestSource::LocalSchedule
    };
    (signal_at, source)
}

/// Starts the vsync thread and waits until it reports whether it has a
/// choreographer, so the caller can pick the pacer to match.
fn spawn_vsync_thread() -> bool {
    let (ready_tx, ready_rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("gpui-vsync".into())
        .spawn(move || vsync_thread(ready_tx));
    match spawned {
        Ok(_) => ready_rx.recv().unwrap_or(false),
        Err(err) => {
            log::warn!("frame_source: could not spawn the vsync thread: {err}");
            false
        }
    }
}

fn vsync_thread(ready: mpsc::Sender<bool>) {
    // SAFETY: called once on this fresh thread; `AChoreographer_getInstance`
    // needs the looper to exist first and returns null otherwise.
    let (looper, choreographer) = unsafe {
        let looper = ndk_sys::ALooper_prepare(0);
        let choreographer = if looper.is_null() {
            ptr::null_mut()
        } else {
            ndk_sys::AChoreographer_getInstance()
        };
        (looper, choreographer)
    };
    if choreographer.is_null() {
        let _ = ready.send(false);
        return;
    }
    VSYNC_LOOPER.store(looper, Ordering::Release);
    let _ = ready.send(true);

    loop {
        if POST_REQUESTED.swap(false, Ordering::AcqRel) {
            // SAFETY: the choreographer belongs to this thread and lives as
            // long as it; the callback takes no data pointer.
            unsafe {
                ndk_sys::AChoreographer_postFrameCallback(
                    choreographer,
                    Some(on_vsync),
                    ptr::null_mut(),
                )
            };
        }
        // Returns on the frame callback (delivered through this looper) and on
        // a wake from `POST_REQUESTED`.
        // SAFETY: called only from the thread that owns this looper.
        unsafe { ndk_sys::ALooper_pollOnce(-1, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
    }
}

unsafe extern "C" fn on_vsync(
    _frame_time_nanos: std::os::raw::c_long,
    _data: *mut std::ffi::c_void,
) {
    let now = Instant::now();
    if let Ok(mut slot) = LAST_VSYNC_AT.lock() {
        *slot = Some(now);
    }
    FRAME_DUE.store(true, Ordering::Release);
    wake();
}

fn wake_looper(looper: &AtomicPtr<ndk_sys::ALooper>) {
    let looper = looper.load(Ordering::Acquire);
    if !looper.is_null() {
        // SAFETY: `ALooper_wake` is documented as safe to call from any thread.
        unsafe { ndk_sys::ALooper_wake(looper) };
    }
}

/// Runs `f` on the loop thread's pacer after handing it any vsync the vsync
/// thread reported since the last call.
fn with_pacer<R>(f: impl FnOnce(&FramePacer) -> R) -> Option<R> {
    PACER.with(|slot| {
        let slot = slot.borrow();
        let pacer = slot.as_ref()?;
        pacer.set_interval(target_interval());
        if FRAME_DUE.swap(false, Ordering::AcqRel) {
            pacer.on_vsync();
        }
        Some(f(pacer))
    })
}

/// Asks for a frame at the next vsync. On the loop thread this posts the
/// callback (once); from any other thread it records the demand and wakes the
/// loop so it can post.
pub(crate) fn schedule_frame() {
    if with_pacer(|pacer| pacer.schedule(Instant::now())).is_none() {
        OFF_THREAD_DEMAND.store(true, Ordering::Release);
        wake();
    }
}

/// Re-posts the vsync callback after a surface swap or a resume: a callback
/// posted before the app went to the background may never fire.
pub(crate) fn resume() {
    if with_pacer(|pacer| pacer.resume(Instant::now())).is_none() {
        schedule_frame();
    }
}

/// Whether the loop should tick GPUI now. Call once per loop iteration,
/// only while the window can draw; a frame left untaken stays due.
pub(crate) fn take_frame() -> bool {
    if OFF_THREAD_DEMAND.swap(false, Ordering::AcqRel) {
        schedule_frame();
    }
    let now = Instant::now();
    if throttle_remaining(now).is_some() {
        return false;
    }
    let taken = with_pacer(|pacer| pacer.take_frame(now)).unwrap_or(false);
    if taken {
        LAST_TAKEN_AT.with(|cell| cell.set(Some(now)));
    }
    taken
}

/// How long the loop may block on its looper: zero with a frame due, up to
/// the next delayed dispatcher task or the fallback frame otherwise, and
/// never more than [`IDLE_POLL_CAP`]. `can_draw` is whether the loop would
/// take a frame right now; while the window is inactive a due frame stays
/// owed but must not keep the loop awake.
pub(crate) fn poll_timeout(next_task: Option<Instant>, can_draw: bool) -> Duration {
    let now = Instant::now();
    let mut timeout = IDLE_POLL_CAP;
    if let Some(due) = next_task {
        timeout = timeout.min(due.saturating_duration_since(now));
    }
    if can_draw {
        if OFF_THREAD_DEMAND.load(Ordering::Acquire) { return Duration::ZERO; }
        if let Some(Some(frame)) = with_pacer(|pacer| pacer.poll_timeout(now)) {
            let wait = match throttle_remaining(now) {
                Some(rem) => frame.max(rem),
                None => frame,
            };
            timeout = timeout.min(wait);
        }
    }
    // The loops hand this to `ALooper_pollOnce` in whole milliseconds; round
    // up so a sub-millisecond remainder does not become a zero-timeout spin.
    Duration::from_millis(timeout.as_micros().div_ceil(1000) as u64)
}

/// Wakes the loop from any thread so it notices work that arrived outside
/// the looper's file descriptors (`TEXT_INPUT_DIRTY`, [`schedule_frame`]
/// from another thread). A no-op before [`install`].
pub(crate) fn wake() {
    if let Some(looper) = &*MAIN_LOOPER.lock().unwrap_or_else(|e| e.into_inner()) {
        looper.wake();
    }
}
