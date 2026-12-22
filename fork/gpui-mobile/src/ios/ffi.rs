//! FFI (Foreign Function Interface) module for iOS.
//!
//! This module exposes C-compatible functions that can be called from
//! Objective-C code in the iOS app delegate to initialize and control
//! the GPUI application lifecycle.
//!
//! ## Typical call sequence from Obj-C
//!
//! ```text
//! gpui_ios_initialize() + Application::run_embedded(..) // before UIApplicationMain
//! gpui_ios_scene_will_connect(scene) // UIWindowSceneDelegate: runs the launch callback
//! gpui_ios_get_window()        // retrieve the GPUI window pointer
//! gpui_ios_set_frame_waker(ptr, waker, ctx) // optional: lets the host pause its display link
//! gpui_ios_request_frame(ptr)  // called every CADisplayLink tick; returns whether GPUI wants another
//! ```

use gpui::{App, AppContext, Application, RequestFrameOptions, WindowOptions};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Process-wide default active/inactive minimum frame intervals in nanoseconds
/// (`0` = native display rate), applied to existing and newly opened windows.
static DEFAULT_ACTIVE_FRAME_INTERVAL_NS: AtomicU64 = AtomicU64::new(0);
static DEFAULT_INACTIVE_FRAME_INTERVAL_NS: AtomicU64 = AtomicU64::new(0);

pub(super) fn default_frame_intervals() -> (Option<Duration>, Option<Duration>) {
    let decode = |ns: u64| (ns > 0).then(|| Duration::from_nanos(ns));
    (
        decode(DEFAULT_ACTIVE_FRAME_INTERVAL_NS.load(Ordering::Relaxed)),
        decode(DEFAULT_INACTIVE_FRAME_INTERVAL_NS.load(Ordering::Relaxed)),
    )
}

/// Set the minimum active and inactive frame intervals (`max_fps` / `inactive_max_fps`)
/// for all current and future iOS windows. Pass `None` to restore the display's
/// native refresh rate.
pub fn set_frame_intervals(
    active: Option<Duration>,
    inactive: Option<Duration>,
) {
    let encode = |d: Option<Duration>| {
        d.filter(|d| !d.is_zero())
            .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
            .unwrap_or(0)
    };
    DEFAULT_ACTIVE_FRAME_INTERVAL_NS.store(encode(active), Ordering::Relaxed);
    DEFAULT_INACTIVE_FRAME_INTERVAL_NS.store(encode(inactive), Ordering::Relaxed);

    for window in windows() { window.set_frame_intervals(active, inactive); }
}

/// Flush and clear any active IME composition on the active iOS window without
/// re-entering GPUI's `PlatformInputHandler`, returning the committed text (if
/// any) so callers inside a GPUI update (e.g. `Desktop::finish_composition`)
/// can insert it ahead of a key event.
pub fn finish_composition() -> Option<String> {
    windows().last()?.finish_composition()
}

/// Global storage for the GPUI application state.
/// This is set during initialization and used by FFI callbacks.
static IOS_APP_STATE: OnceLock<IosAppState> = OnceLock::new();

/// Holds the state needed for iOS FFI callbacks.
/// Note: On iOS, all UI code runs on the main thread, so we use a RefCell
/// instead of Mutex and don't require Send.
struct IosAppState {
    /// The callback to invoke when the app finishes launching.
    /// This is the closure passed to Application::run().
    /// Using std::cell::UnsafeCell since this is only accessed from the main thread.
    finish_launching: std::cell::UnsafeCell<Option<Box<dyn FnOnce()>>>,
}

// Safety: On iOS, all GPUI operations happen on the main thread.
// The FFI functions are only called from the iOS app delegate which runs on main thread.
// We implement both Send and Sync because OnceLock requires Send for its value type,
// and we need Sync for the static. The actual access is always single-threaded.
unsafe impl Send for IosAppState {}
unsafe impl Sync for IosAppState {}

// UIKit callbacks may close windows or open new ones. Clone a strong handle
// before calling out and release the registry borrow before invoking any callback.
thread_local! {
    // Keep the outgoing window over the first display refresh. The swap
    // holds weak references to both windows.
    static COVER: std::cell::Cell<crate::ios_window_swap::Swap<super::window::IosWindow>> =
        std::cell::Cell::new(crate::ios_window_swap::Swap::default());
    static WINDOWS: std::cell::RefCell<Vec<std::rc::Weak<super::window::IosWindow>>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn windows() -> Vec<std::rc::Rc<super::window::IosWindow>> {
    WINDOWS.with_borrow(|entries| entries.iter().filter_map(std::rc::Weak::upgrade).collect())
}

pub(super) fn lookup(key: *const c_void) -> Option<std::rc::Rc<super::window::IosWindow>> {
    WINDOWS.with_borrow(|entries| entries.iter().filter_map(std::rc::Weak::upgrade).find(|window| window.key() == key.cast_mut()))
}

/// Whether `window` is the top of the stack: the window the host's display
/// link draws (`gpui_ios_get_window`) and the only one UIKit shows.
pub(crate) fn is_top(window: &super::window::IosWindow) -> bool {
    WINDOWS.with_borrow(|entries| {
        entries.iter().rev().find_map(std::rc::Weak::upgrade).is_some_and(|top| std::ptr::eq(Rc::as_ptr(&top), window))
    })
}

fn release_cover() {
    COVER.take().release();
}

/// The cover's timeout: a destination that never presents is uncovered.
/// In a scene that is not foreground-active the cover pauses instead and
/// nothing is rescheduled; [`gpui_ios_did_become_active`] arms a new one.
unsafe extern "C" fn expire_cover(_: *mut c_void) {
    if let Some(swap) = COVER.take().expire(Instant::now(), scene_is_active()) {
        COVER.set(swap);
    }
}

fn schedule_cover_expiry() {
    super::dispatcher::dispatch_after_main(
        crate::ios_window_swap::COVER_TIMEOUT,
        std::ptr::null_mut(),
        expire_cover,
    );
}

/// Show only the top window; the host's display link draws no other.
///
/// UIKit changes happen now, so focus requests queued by a lower window
/// cannot take key status back. Windows open and close inside GPUI updates,
/// so active-status callbacks wait for the next main-queue turn.
pub(crate) fn present_top() {
    show_top(None);
}

fn show_top(previous: Option<&Rc<super::window::IosWindow>>) {
    release_cover();
    let stack = windows();
    let Some((top, below)) = stack.split_last() else { return };
    for window in below {
        if previous.is_some_and(|old| Rc::ptr_eq(old, window)) {
            // An inactive scene's display link is paused: the destination
            // cannot draw, so its stale frame stays covered with no timer.
            let swap = if scene_is_active() {
                schedule_cover_expiry();
                crate::ios_window_swap::Swap::begin(window, top, Instant::now())
            } else {
                crate::ios_window_swap::Swap::begin_paused(window, top)
            };
            COVER.set(swap);
        } else {
            window.set_presented(false);
        }
    }
    top.set_presented(true);
    super::dispatcher::dispatch_after_main(Duration::ZERO, std::ptr::null_mut(), sync_active_status);
}

unsafe extern "C" fn sync_active_status(_: *mut c_void) {
    let active = scene_is_active();
    for window in windows() {
        window.notify_active_status_change(active && is_top(&window));
    }
}

pub(super) fn scene_is_active() -> bool {
    let scene = window_scene();
    if scene.is_null() {
        return false;
    }
    let state: isize = unsafe { objc2::msg_send![scene, activationState] };
    state == 0 // UISceneActivationStateForegroundActive
}

/// Move `window` to the top of the stack and show it (`activate_window`).
pub(crate) fn raise_window(window: &Rc<super::window::IosWindow>) {
    // Repeated activation must not remove a pending cover prematurely.
    if is_top(window) {
        window.set_presented(true);
        return;
    }
    // Also while the scene is not foreground-active (Control Center, an
    // alert): it is still on screen, and the destination shows the frame it
    // last drew before it was hidden until its display link resumes.
    let previous = windows().pop();
    WINDOWS.with_borrow_mut(|entries| {
        entries.retain(|entry| !std::ptr::eq(entry.as_ptr(), Rc::as_ptr(window)));
        entries.push(Rc::downgrade(window));
    });
    show_top(previous.as_ref());
    // Wake the attached window so a paused display link moves to the new top.
    wake_windows();
}

/// Initialize the GPUI iOS application.
///
/// This should be called from `application:didFinishLaunchingWithOptions:`
/// in the iOS app delegate, before any other GPUI functions.
///
/// Returns a pointer to the app state that should be passed to other FFI functions.
/// Returns null if initialization fails.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_initialize() -> *mut c_void {
    log::info!("GPUI iOS: Initializing");

    // Initialize the app state
    let state = IosAppState {
        finish_launching: std::cell::UnsafeCell::new(None),
    };

    if IOS_APP_STATE.set(state).is_err() {
        log::error!("GPUI iOS: Already initialized");
        return std::ptr::null_mut();
    }

    // Initialize the window list

    // Return a non-null pointer to indicate success
    // The actual state is stored in the static
    std::ptr::dangling_mut::<c_void>()
}

/// Register a window with the FFI layer.
///
/// This is called internally when a new IosWindow is created.
/// The window pointer can then be retrieved by Objective-C code.
///
/// # Safety
/// This must only be called from the main thread.
pub(crate) fn register_window(window: &std::rc::Rc<super::window::IosWindow>) {
    WINDOWS.with_borrow_mut(|entries| entries.push(std::rc::Rc::downgrade(window)));
    present_top();
    // Wake any previously attached window's host waker so a paused display link
    // ticks once and attaches to the new top window.
    wake_windows();
}

pub(crate) fn deregister_window(window: &super::window::IosWindow) {
    WINDOWS.with_borrow_mut(|entries| entries.retain(|entry| !std::ptr::eq(entry.as_ptr(), window)));
}

/// Get the most recently created window pointer.
///
/// Returns the pointer to the IosWindow that was most recently registered,
/// or null if no windows have been created.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_get_window() -> *mut c_void {
    windows().last().map_or(std::ptr::null_mut(), |w| w.key())
}

/// Store the finish launching callback.
///
/// This is called internally by IosPlatform::run() to store the callback
/// that will be invoked when the app finishes launching.
///
/// # Safety
/// This must only be called from the main thread.
pub(crate) fn set_finish_launching_callback(callback: Box<dyn FnOnce()>) {
    if let Some(state) = IOS_APP_STATE.get() {
        // Safety: Only called from main thread
        unsafe {
            *state.finish_launching.get() = Some(callback);
        }
    }
}

// The app's single connected `UIWindowScene`, handed over by the host's scene
// delegate. UIKit owns it while connected; it is cleared on disconnect.
thread_local! {
    static WINDOW_SCENE: std::cell::Cell<*mut objc2::runtime::AnyObject> =
        const { std::cell::Cell::new(std::ptr::null_mut()) };
}

/// The `UIWindowScene` passed to [`gpui_ios_scene_will_connect`], or null
/// before the scene connects / after it disconnects.
pub(crate) fn window_scene() -> *mut objc2::runtime::AnyObject {
    WINDOW_SCENE.with(|scene| scene.get())
}

/// Connect the app's single `UIWindowScene`.
///
/// Call from `scene:willConnectToSession:options:` in the host's
/// `UIWindowSceneDelegate`, after `gpui_ios_initialize()` and
/// `Application::run_embedded`. The first call runs the launch callback, so
/// GPUI opens its windows into `scene`. If UIKit later disconnects the scene
/// and connects a new one, existing windows move into the new scene instead.
/// `scene` must be a `UIWindowScene`; null is ignored.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_scene_will_connect(scene: *mut c_void) {
    if scene.is_null() {
        log::error!("GPUI iOS: Scene connected without a UIWindowScene");
        return;
    }
    let scene = scene.cast::<objc2::runtime::AnyObject>();
    log::info!("GPUI iOS: Scene will connect {scene:p}");
    WINDOW_SCENE.with(|slot| slot.set(scene));
    for window in windows() { window.attach_to_scene(scene); }
    present_top();
    run_finish_launching();
}

thread_local! {
    static MEMORY_WARNING_CALLBACK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

pub(crate) fn set_memory_warning_callback(callback: Box<dyn FnMut()>) {
    MEMORY_WARNING_CALLBACK.with(|slot| *slot.borrow_mut() = Some(callback));
}

pub(crate) fn notify_memory_warning() {
    log::warn!("GPUI iOS: Received memory warning — releasing cached GPU resources");
    for window in windows() {
        window.clear_gpu_caches();
    }
    let callback = MEMORY_WARNING_CALLBACK.with(|slot| slot.borrow_mut().take());
    if let Some(mut cb) = callback {
        cb();
        MEMORY_WARNING_CALLBACK.with(|slot| {
            slot.borrow_mut().get_or_insert(cb);
        });
    }
}

/// Set from `sceneDidEnterBackground:` (every surface suspended) until the
/// scene returns to the foreground.
static BACKGROUNDED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static BACKGROUND_HOOK: std::cell::RefCell<Option<Box<dyn FnMut()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Whether the scene is in the background with every surface suspended.
/// A resign alone (Control Center, a notification, a system sheet) is not.
pub fn backgrounded() -> bool {
    BACKGROUNDED.load(Ordering::Acquire)
}

/// Runs on the main thread once `sceneDidEnterBackground:` (or a scene
/// disconnect) has suspended every window's surface. Replaces the previous
/// receiver. Look windows up when it runs; do not capture them.
pub fn on_enter_background(callback: impl FnMut() + 'static) {
    BACKGROUND_HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(callback)));
}

fn enter_background() {
    // UIKit can disconnect the scene after it already entered the background.
    if BACKGROUNDED.swap(true, Ordering::AcqRel) {
        return;
    }
    // Not borrowed while it runs, so it may register a replacement.
    let callback = BACKGROUND_HOOK.with(|slot| slot.borrow_mut().take());
    if let Some(mut cb) = callback {
        cb();
        BACKGROUND_HOOK.with(|slot| {
            slot.borrow_mut().get_or_insert(cb);
        });
    }
}

/// Forget `scene` after UIKit disconnected it (`sceneDidDisconnect:`).
/// GPUI windows stay alive and move into the next connected scene.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_scene_did_disconnect(scene: *mut c_void) {
    log::info!("GPUI iOS: Scene did disconnect {scene:p}");
    let cleared = WINDOW_SCENE.with(|slot| {
        if slot.get() == scene.cast() {
            slot.set(std::ptr::null_mut());
            true
        } else {
            false
        }
    });
    if cleared {
        // As in `gpui_ios_did_enter_background`.
        release_cover();
        for window in windows() {
            window.notify_active_status_change(false);
            window.suspend_surface();
        }
        enter_background();
    }
}

/// Run the callback passed to `Application::run_embedded` once.
fn run_finish_launching() {
    if let Some(state) = IOS_APP_STATE.get() {
        // Safety: Only called from main thread
        let callback = unsafe { (*state.finish_launching.get()).take() };
        if let Some(callback) = callback {
            log::info!("GPUI iOS: Invoking finish launching callback");
            callback();
        } else {
            // A reconnected scene: the launch callback already ran.
            log::debug!("GPUI iOS: Launch callback already ran");
        }
    } else {
        log::error!("GPUI iOS: Not initialized");
    }
}

/// Called when the app's scene will enter the foreground.
///
/// Call from `sceneWillEnterForeground:` in the host's scene delegate.
/// Resume drawing now. Keyboard focus and active callbacks wait for sceneDidBecomeActive.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_will_enter_foreground(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Will enter foreground");

    BACKGROUNDED.store(false, Ordering::Release);
    for window in windows() {
        window.resume_surface();
    }
}

/// Called when the app's scene did become active.
///
/// Call from `sceneDidBecomeActive:` in the host's scene delegate.
/// This indicates the app is now in the foreground and receiving events.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_did_become_active(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Did become active");

    // Ensure the surface is live (no-op if already ready) and notify GPUI.
    BACKGROUNDED.store(false, Ordering::Release);
    for window in windows() {
        window.resume_surface();
        window.notify_active_status_change(is_top(&window));
    }
    // A cover raised or timed out while inactive gets one fresh, bounded
    // fallback. Timers from before cannot end it (`Swap::expire`).
    let mut swap = COVER.take();
    if swap.activate(Instant::now()) {
        schedule_cover_expiry();
    }
    COVER.set(swap);
}

/// Called when the app's scene will resign active.
///
/// Call from `sceneWillResignActive:` in the host's scene delegate.
/// This indicates the app is about to become inactive (e.g., incoming call, switching apps).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_will_resign_active(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Will resign active");

    // Still on screen: a pending swap keeps its cover until activation, so
    // a destination that has not drawn never shows its stale frame.
    let mut swap = COVER.take();
    swap.pause();
    COVER.set(swap);
    // App is about to become inactive
    for window in windows() { window.notify_active_status_change(false); }
}

/// Called when the app's scene did enter the background.
///
/// Call from `sceneDidEnterBackground:` in the host's scene delegate.
/// At this point, the app should have already saved any user data and released
/// shared resources. The app will be suspended shortly after this returns.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_did_enter_background(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Did enter background");

    // Off screen now: drop a pending cover before the surfaces suspend.
    // The resumed top repaints (`resume_surface`).
    release_cover();
    // Notify windows they're no longer visible, then stop drawing and release
    // intermediate textures so Metal is untouched in background.
    for window in windows() {
        window.notify_active_status_change(false);
        window.suspend_surface();
    }
    // Now nothing draws: scenery may release without a repaint reopening it.
    enter_background();
}

/// Called when the iOS app will terminate.
///
/// This should be called from `applicationWillTerminate:` in the app delegate.
/// This is a good place to save any unsaved data.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_will_terminate(_app_ptr: *mut c_void) {
    log::info!("GPUI iOS: Will terminate");

    // Quit callbacks would be invoked here if registered.
}

/// Called when a touch event occurs.
///
/// This bridges UIKit touch events to GPUI's input system.
/// Parameters:
/// - `window_ptr`: Pointer to the IosWindow
/// - `touch_ptr`: Pointer to the UITouch object
/// - `event_ptr`: Pointer to the UIEvent object
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_touch(
    window_ptr: *mut c_void,
    touch_ptr: *mut c_void,
    event_ptr: *mut c_void,
) {
    if window_ptr.is_null() || touch_ptr.is_null() {
        return;
    }

    // Cast to IosWindow and forward the touch event
    let Some(window) = lookup(window_ptr) else { return; };
    window.handle_touch(
        touch_ptr as *mut objc2::runtime::AnyObject,
        event_ptr as *mut objc2::runtime::AnyObject,
    );
}

/// Give GPUI a frame. Returns whether GPUI wants another one.
///
/// Call this from the `CADisplayLink` callback. GPUI draws only if something
/// changed; the return value says whether more frames are wanted (a view was
/// notified during this one, an animation asked for the next frame, text
/// input is waiting). A host that registered a waker with
/// [`gpui_ios_set_frame_waker`] can pause its display link on `false` and
/// resume it from the waker; a host that ticks unconditionally may ignore
/// the return value. A null `window_ptr` returns `false`: there is no window
/// to draw, so a pausing host stays paused until it registers a real one.
///
/// The window_ptr should be the value returned by gpui_ios_get_window().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_request_frame(window_ptr: *mut c_void) -> bool {
    if window_ptr.is_null() {
        return false;
    }

    // Safety: window_ptr must be a valid pointer to an IosWindow
    let Some(window) = lookup(window_ptr) else { return false; };
    // A static page may not draw again. Advance the cover independently
    // of repaint demand and frame pacing.
    let mut swap = COVER.take();
    let mut cover_needs_tick = false;
    if swap.display_tick(&window) {
        swap.release();
    } else {
        cover_needs_tick = swap.needs_tick();
        COVER.set(swap);
    }
    // A size change UIKit reported since the last tick reaches GPUI before it draws.
    window.deliver_resize();

    let has_demand = window.frame_demand.is_pending()
        || window.gpu_repaint.get()
        || crate::TEXT_INPUT_DIRTY.load(std::sync::atomic::Ordering::Acquire);

    // Honor configured `max_fps` / `inactive_max_fps` intervals when slower
    // than the display's hardware refresh rate: skip invoking GPUI and keep
    // demand pending so the display link retries on the next tick.
    // Idle ticks neither defer nor consume a pacing slot.
    let now = Instant::now();
    if has_demand && window.should_defer_frame(now) {
        return true;
    }

    // Check if text input arrived since last frame — if so, force a render
    // so drain_pending_text() runs and the UI updates.
    let text_dirty = crate::TEXT_INPUT_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel);

    // Demand raised during the frame (a view notified mid-draw, an animation
    // asking for its next frame) must survive into the return value, so the
    // slate is cleared before the frame, not after.
    window.frame_demand.clear();
    window.drew_in_tick.set(false);

    // Take the callback, invoke it, then restore it
    // We must complete the borrow before invoking the callback,
    // as the callback might try to borrow the same RefCell
    let callback = window.request_frame_callback.borrow_mut().take();
    if let Some(mut cb) = callback {
        cb(RequestFrameOptions {
            force_render: window.gpu_repaint.replace(false) || text_dirty,
            signal_at: Some(now),
            signal_source: gpui::FrameRequestSource::NativeCallback,
            ..Default::default()
        });
        // Restore the callback for the next frame
        window.request_frame_callback.borrow_mut().get_or_insert(cb);
    }

    // Record a pacing slot only when GPUI actually drew/presented a frame;
    // generic `Window::FramePacer` deferrals (e.g. power/thermal) or no-op
    // wakes must not advance `IosFramePacer` and cause a follow-up deferral.
    if window.drew_in_tick.get() {
        // A switch can happen inside the callback. Only the new top may
        // uncover itself, and neither throttling nor a failed draw counts.
        if is_top(&window) {
            let mut swap = COVER.take();
            cover_needs_tick = swap.did_present(&window);
            COVER.set(swap);
        }
        window.note_frame_dispatched(now);
    }

    cover_needs_tick
        || window.frame_demand.is_pending()
        || window.gpu_repaint.get()
        || crate::TEXT_INPUT_DIRTY.load(std::sync::atomic::Ordering::Acquire)
}

/// Configure active and inactive minimum frame intervals in nanoseconds (`0` = native rate).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_frame_intervals(active_ns: u64, inactive_ns: u64) {
    let decode = |ns: u64| (ns > 0).then(|| Duration::from_nanos(ns));
    set_frame_intervals(decode(active_ns), decode(inactive_ns));
}

/// Associate the host's `CADisplayLink` with `window_ptr` so its
/// `preferredFrameRateRange` tracks active/inactive frame-rate caps.
/// Pass a null `display_link` before invalidating/releasing the display link.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_display_link(window_ptr: *mut c_void, display_link: *mut c_void) {
    if window_ptr.is_null() {
        return;
    }
    let Some(window) = lookup(window_ptr) else { return; };
    window.set_display_link(display_link as *mut objc2::runtime::AnyObject);
}

/// Preferred frame rate in Hz for `window_ptr`'s `CADisplayLink` (`0.0` = native rate).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_preferred_fps(window_ptr: *mut c_void) -> f32 {
    if window_ptr.is_null() {
        return 0.0;
    }
    let Some(window) = lookup(window_ptr) else { return 0.0; };
    window.preferred_fps()
}

/// Commit any active IME marked text on `window_ptr` through UIKit's `unmarkText`.
/// Must be called on the main thread outside an active GPUI update.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_finish_composition(window_ptr: *mut c_void) {
    if window_ptr.is_null() {
        return;
    }
    let Some(window) = lookup(window_ptr) else { return; };
    window.commit_composition();
}

/// Register the host callback that resumes frame delivery.
///
/// GPUI calls `waker(context)` on the main thread whenever it wants a frame
/// and the host may have stopped ticking: after `gpui_ios_request_frame`
/// returned `false`, a notified view, an animation, arriving text input.
/// Typically the callback un-pauses the `CADisplayLink`. Pass a null `waker`
/// to clear it; the host must keep `context` valid until then.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_frame_waker(
    window_ptr: *mut c_void,
    waker: Option<unsafe extern "C" fn(*mut c_void)>,
    context: *mut c_void,
) {
    if window_ptr.is_null() {
        return;
    }
    // Safety: window_ptr must be a valid pointer to an IosWindow
    let Some(window) = lookup(window_ptr) else { return; };
    window
        .frame_demand
        .set_host_waker(waker.map(|waker| (waker, context)));
}

/// Ask every registered window for a frame. Used for demand that arrives
/// outside GPUI, such as text from the software keyboard.
pub(crate) fn wake_windows() {
    for window in windows() { window.frame_demand.wake(); }
}

/// Show the software keyboard.
///
/// Call this when a text input field gains focus.
/// The window_ptr should be the value returned by gpui_ios_get_window().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_show_keyboard(window_ptr: *mut c_void) {
    if window_ptr.is_null() {
        return;
    }

    log::info!("GPUI iOS: Show keyboard requested");

    let Some(window) = lookup(window_ptr) else { return; };
    window.show_keyboard_with_type(crate::KeyboardType::Default);
}

/// Hide the software keyboard.
///
/// Call this when a text input field loses focus.
/// The window_ptr should be the value returned by gpui_ios_get_window().
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_hide_keyboard(window_ptr: *mut c_void) {
    if window_ptr.is_null() {
        return;
    }

    log::info!("GPUI iOS: Hide keyboard requested");

    let Some(window) = lookup(window_ptr) else { return; };
    window.hide_keyboard();
}

/// Handle text input from the software keyboard.
///
/// This is called when the user types on the keyboard.
/// Parameters:
/// - `window_ptr`: Pointer to the IosWindow
/// - `text_ptr`: Pointer to NSString with the entered text
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_text_input(window_ptr: *mut c_void, text_ptr: *mut c_void) {
    if window_ptr.is_null() || text_ptr.is_null() {
        return;
    }

    log::info!("GPUI iOS: Handle text input");

    let Some(window) = lookup(window_ptr) else { return; };
    window.handle_text_input(text_ptr as *mut objc2::runtime::AnyObject);
}

/// Handle a key event from an external keyboard.
///
/// Parameters:
/// - `window_ptr`: Pointer to the IosWindow
/// - `key_code`: The key code from UIKeyboardHIDUsage
/// - `modifiers`: Modifier flags from UIKeyModifierFlags
/// - `is_key_down`: true for key down, false for key up
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_key_event(
    window_ptr: *mut c_void,
    key_code: u32,
    modifiers: u32,
    is_key_down: bool,
) {
    if window_ptr.is_null() {
        return;
    }

    log::info!(
        "GPUI iOS: Handle key event - code: {}, modifiers: {}, down: {}",
        key_code,
        modifiers,
        is_key_down
    );

    let Some(window) = lookup(window_ptr) else { return; };
    window.handle_key_event(key_code, modifiers, is_key_down);
}

/// Called from ObjC when the app receives a URL to open.
///
/// Parameters:
/// - url_ptr: Pointer to an NSString containing the URL
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_handle_open_url(url_ptr: *mut c_void) {
    if url_ptr.is_null() {
        return;
    }

    let url_string = unsafe {
        use objc2::msg_send;
        let ns_str = url_ptr as *mut objc2::runtime::AnyObject;
        let cstr: *const std::ffi::c_char = msg_send![ns_str, UTF8String];
        if cstr.is_null() {
            return;
        }
        std::ffi::CStr::from_ptr(cstr)
            .to_string_lossy()
            .into_owned()
    };

    log::info!("GPUI iOS: Received deep link: {}", url_string);

    #[cfg(feature = "deeplink")]
    {
        crate::packages::deeplink::ios::handle_open_url(url_string);
    }
}

// ── App callback storage ─────────────────────────────────────────────────────

/// Wrapper around an `UnsafeCell<Option<Box<dyn FnOnce(&mut App)>>>`.
///
/// # Safety
/// On iOS all UI work happens on the main thread.  The FFI entry points
/// (`set_app_callback`, `run_app`, `gpui_ios_run_demo`) are only ever
/// called from the main thread, so interior-mutable access is safe.
#[allow(clippy::type_complexity)]
struct AppCallbackCell(std::cell::UnsafeCell<Option<Box<dyn FnOnce(&mut App)>>>);

// Safety: only accessed from the iOS main thread.
unsafe impl Send for AppCallbackCell {}
unsafe impl Sync for AppCallbackCell {}

static APP_CALLBACK: OnceLock<AppCallbackCell> = OnceLock::new();

thread_local! {
    // UIKit owns the run loop. Keep GPUI alive after the launch callback returns
    // so native window pointers and their callbacks remain valid.
    static IOS_APPLICATION: std::cell::RefCell<Option<gpui::ApplicationHandle>> = const {
        std::cell::RefCell::new(None)
    };
}

/// Register a callback that will be invoked inside `Application::run`.
///
/// This must be called **before** [`run_app`] so that the run-loop
/// has something to do (open a window, create views, etc.).
///
/// # Safety
/// Must be called from the main thread only.
pub fn set_app_callback(cb: Box<dyn FnOnce(&mut App)>) {
    let cell = APP_CALLBACK.get_or_init(|| AppCallbackCell(std::cell::UnsafeCell::new(None)));
    unsafe {
        *cell.0.get() = Some(cb);
    }
}

#[allow(clippy::type_complexity)]
fn take_app_callback() -> Option<Box<dyn FnOnce(&mut App)>> {
    APP_CALLBACK
        .get()
        .and_then(|cell| unsafe { (*cell.0.get()).take() })
}

/// C entry point called from `main.m`'s app delegate.
///
/// Consumer crates should call [`set_app_callback`] **before** this function
/// to register their root view.  If no callback is registered an empty
/// window is opened as a fallback.
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_run_demo() {
    run_app();
}

/// Run the GPUI iOS application.
///
/// This initialises the platform, creates the `Application`, and enters the
/// GPUI run loop.  The actual UI is determined by a callback previously
/// registered via [`set_app_callback`].  If no callback was registered a
/// default empty window is opened so the app doesn't crash.
pub fn run_app() {
    log::info!("GPUI iOS: Starting application");

    // Initialise the FFI layer if not already done.
    if IOS_APP_STATE.get().is_none() {
        let state = IosAppState {
            finish_launching: std::cell::UnsafeCell::new(None),
        };
        let _ = IOS_APP_STATE.set(state);
    }

    let platform = Rc::new(super::IosPlatform::new());
    let application = Application::with_platform(platform).run_embedded(|cx: &mut App| {
        if let Some(cb) = take_app_callback() {
            log::info!("GPUI iOS: Invoking user-provided app callback");
            cb(cx);
        } else {
            log::warn!("GPUI iOS: No app callback registered — opening default empty window");
            cx.open_window(
                WindowOptions {
                    window_bounds: None,
                    ..Default::default()
                },
                |_, cx| cx.new(|_| gpui::Empty),
            )
            .expect("Failed to open default window");
            cx.activate(true);
        }
    });

    IOS_APPLICATION.with(|slot| *slot.borrow_mut() = Some(application));

    // run_embedded() stores the launch callback and returns immediately.
    // gpui_ios_scene_will_connect() runs it once UIKit connects the window
    // scene, so windows open into that scene.
}

// Embedded mode is configured on the UIKit main thread before startup.
thread_local! {
    static EMBEDDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn is_embedded() -> bool {
    EMBEDDED.with(|value| value.get())
}

/// Select view embedding before starting the application (main thread only).
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_set_embedded() {
    EMBEDDED.with(|value| value.set(true));
}

/// Borrow the GPUI controller for UIKit child-controller containment.
/// The application must remain alive while the host uses this controller.
///
/// # Safety
/// Call on the main thread with null or a live pointer from `gpui_ios_get_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gpui_ios_view_controller(window: *mut c_void) -> *mut c_void {
    lookup(window).map_or(std::ptr::null_mut(), |w| w.view_controller_ptr().cast())
}

/// Forward host layout changes after assigning the embedded view's bounds.
///
/// # Safety
/// Call on the main thread with null or a live pointer from `gpui_ios_get_window`.
/// Do not call re-entrantly from a GPUI update.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gpui_ios_layout_view(window: *mut c_void) {
    if let Some(window) = lookup(window) { window.handle_layout_change(); }
}
