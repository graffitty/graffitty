//! iOS Window implementation using UIWindow and UIViewController.
//!
//! iOS windows are fundamentally different from desktop windows:
//! - Always fullscreen (or split-screen on iPad)
//! - No title bar or window chrome
//! - Touch-based input
//! - Safe area insets for notch/home indicator
//!
//! The window is backed by a UIWindow containing a UIViewController
//! whose view hosts a CAMetalLayer. Rendering is performed by
//! `gpui_wgpu::WgpuRenderer` which drives wgpu over the Metal backend.

use super::events::*;
use super::IosDisplay;
use crate::frame_demand::FrameDemand;
use crate::ios_frame_pacing::{self, IosFramePacer};
use crate::ios_surface_lifecycle::{
    DrawAction, IosSurfaceLifecycle, PostDrawAction, ResumeAction, RECOVERY_RETRY_DELAY,
};

use gpui::{
    point, px, size, AnyWindowHandle, AtlasKey, AtlasTextureId, AtlasTextureKind, AtlasTile,
    Bounds, Capslock, DevicePixels, DispatchEventResult, GpuSpecs, Modifiers, Pixels,
    PlatformAtlas, PlatformDisplay, PlatformInput, PlatformInputHandler, PlatformWindow, Point,
    PromptButton, PromptLevel, RequestFrameOptions, Scene, Size, TileId, WindowAppearance,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowParams, WindowVisibility,
};
use gpui_wgpu::{GpuContext, WgpuRenderer, WgpuSurfaceConfig};
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
use objc2::{class, msg_send, sel};

use super::cg_types::ObjcCGRect;
use parking_lot::Mutex;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, UiKitDisplayHandle, UiKitWindowHandle};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::{self, NonNull},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) const GPUI_WINDOW_IVAR: &str = "gpui_window_ptr";

/// Lightweight window handle for wgpu surface creation.
/// Stores the raw UIView pointer needed by wgpu to create a Metal surface.
/// Implements the traits required by `WgpuRenderer::new`.
#[derive(Debug, Clone, Copy)]
struct RawIosWindow {
    view: *mut c_void,
}

unsafe impl Send for RawIosWindow {}
unsafe impl Sync for RawIosWindow {}

impl HasWindowHandle for RawIosWindow {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        let view = NonNull::new(self.view).ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = UiKitWindowHandle::new(view);
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

impl HasDisplayHandle for RawIosWindow {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        let handle = UiKitDisplayHandle::new();
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

static METAL_VIEW_CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();
static VC_CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();
static TEXT_INPUT_VIEW_CLASS_REGISTERED: std::sync::Once = std::sync::Once::new();
static KEYBOARD_OBSERVERS_REGISTERED: std::sync::Once = std::sync::Once::new();
static MEMORY_WARNING_OBSERVER_REGISTERED: std::sync::Once = std::sync::Once::new();

thread_local! {
    // Shared Metal WgpuContext across all iOS windows on the main thread so
    // multi-window transitions reuse one MTLDevice/queue and coordinate recovery.
    static SHARED_GPU_CONTEXT: GpuContext = Rc::new(RefCell::new(None));
}

fn shared_gpu_context() -> GpuContext {
    SHARED_GPU_CONTEXT.with(Rc::clone)
}

/// Register for `UIApplicationDidReceiveMemoryWarningNotification` once so
/// memory pressure clears transient GPU caches and notifies GPUI observers.
pub(crate) fn register_memory_warning_observer() {
    MEMORY_WARNING_OBSERVER_REGISTERED.call_once(|| unsafe {
        let notification_center: *mut AnyObject =
            msg_send![class!(NSNotificationCenter), defaultCenter];
        let main_queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];
        let warning_name =
            crate::ios::util::nsstring("UIApplicationDidReceiveMemoryWarningNotification");
        let warning_block = block2::RcBlock::new(move |_notification: *mut AnyObject| {
            super::ffi::notify_memory_warning();
        });
        let _: *mut AnyObject = msg_send![notification_center,
            addObserverForName: warning_name,
            object: std::ptr::null::<AnyObject>(),
            queue: main_queue,
            usingBlock: &*warning_block
        ];
        // Leak the block so it lives for the app lifetime.
        std::mem::forget(warning_block);
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestoreOutcome {
    /// Surface was reattached in place; existing atlas tiles remain valid.
    SurfaceReplaced,
    /// Full device recovery or fresh renderer creation ran; atlas was reset.
    DeviceRecovered,
    /// Restore failed; backoff timer was armed if not already scheduled.
    Failed,
}

unsafe extern "C" fn deliver_resize_on_main(window_key: *mut c_void) {
    if let Some(window) = super::ffi::lookup(window_key) {
        window.deliver_resize();
    }
}

unsafe extern "C" fn retry_frame_on_main(window_key: *mut c_void) {
    if let Some(window) = super::ffi::lookup(window_key) {
        let now = Instant::now();
        window.finish_draw(window.surface_lifecycle.frame_timer(now), now);
    }
}

unsafe extern "C" fn retry_recovery_on_main(window_key: *mut c_void) {
    let Some(window) = super::ffi::lookup(window_key) else {
        return;
    };
    window.retry_recovery_wake();
}

const UI_STATUS_BAR_STYLE_DEFAULT: i32 = 0;
const UI_STATUS_BAR_STYLE_LIGHT_CONTENT: i32 = 1;
const UI_STATUS_BAR_STYLE_DARK_CONTENT: i32 = 3;

/// Global storage for the current `UIStatusBarStyle`:
/// `0` = `UIStatusBarStyleDefault` (follows `UIUserInterfaceStyle`),
/// `1` = `UIStatusBarStyleLightContent` (white icons on dark backgrounds),
/// `3` = `UIStatusBarStyleDarkContent` (dark icons on light backgrounds).
/// Accessed from the main thread only.
static STATUS_BAR_STYLE: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(UI_STATUS_BAR_STYLE_DEFAULT);

fn encode_status_bar_style(style: crate::StatusBarContentStyle) -> i32 {
    match style {
        crate::StatusBarContentStyle::Light => UI_STATUS_BAR_STYLE_LIGHT_CONTENT,
        crate::StatusBarContentStyle::Dark => UI_STATUS_BAR_STYLE_DARK_CONTENT,
    }
}

fn decode_status_bar_style(raw: i32) -> isize {
    match raw {
        UI_STATUS_BAR_STYLE_LIGHT_CONTENT => UI_STATUS_BAR_STYLE_LIGHT_CONTENT as isize,
        UI_STATUS_BAR_STYLE_DARK_CONTENT => UI_STATUS_BAR_STYLE_DARK_CONTENT as isize,
        _ => UI_STATUS_BAR_STYLE_DEFAULT as isize,
    }
}

/// Register a custom UIViewController subclass that allows overriding
/// `preferredStatusBarStyle` at runtime.
fn register_view_controller_class() -> &'static AnyClass {
    VC_CLASS_REGISTERED.call_once(|| {
        let superclass = class!(UIViewController);
        let mut decl = ClassBuilder::new(c"GPUIViewController", superclass).unwrap();

        // Override preferredStatusBarStyle
        extern "C" fn preferred_status_bar_style(_this: *mut AnyObject, _sel: Sel) -> isize {
            decode_status_bar_style(STATUS_BAR_STYLE.load(std::sync::atomic::Ordering::Relaxed))
        }

        // Override viewDidLayoutSubviews — called by UIKit on rotation,
        // split-screen changes, and any other layout pass.
        extern "C" fn view_did_layout_subviews(this: *mut AnyObject, _sel: Sel) {
            // Call super
            unsafe {
                let superclass = class!(UIViewController);
                let _: () = msg_send![super(this, superclass), viewDidLayoutSubviews];
            }

            layout_controller(this);
        }

        extern "C" fn safe_area_changed(this: *mut AnyObject, _: Sel) {
            unsafe {
                let superclass = class!(UIViewController);
                let _: () = msg_send![super(this, superclass), viewSafeAreaInsetsDidChange];
            }
            layout_controller(this);
        }

        fn layout_controller(controller: *mut AnyObject) {
            if let Some(window) = super::ffi::windows().into_iter().find(|w| w.view_controller == controller) {
                window.handle_layout_change();
            }
        }

        extern "C" fn fills_screen(_: *mut AnyObject, _: Sel) -> objc2::runtime::Bool {
            objc2::runtime::Bool::new(FILLS_SCREEN.load(std::sync::atomic::Ordering::Relaxed))
        }

        unsafe {
            for hidden in [sel!(prefersStatusBarHidden), sel!(prefersHomeIndicatorAutoHidden)] {
                decl.add_method(hidden, fills_screen as extern "C" fn(*mut AnyObject, Sel) -> objc2::runtime::Bool);
            }
            decl.add_method(
                sel!(preferredStatusBarStyle),
                preferred_status_bar_style as extern "C" fn(*mut AnyObject, Sel) -> isize,
            );
            decl.add_method(
                sel!(viewDidLayoutSubviews),
                view_did_layout_subviews as extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(viewSafeAreaInsetsDidChange),
                safe_area_changed as extern "C" fn(*mut AnyObject, Sel),
            );
        }

        decl.register();
    });

    class!(GPUIViewController)
}

/// Set the iOS status bar content style (light or dark text/icons).
///
/// This updates the stored style and asks the root view controller
/// to re-query `preferredStatusBarStyle`.
pub fn set_status_bar_style(style: crate::StatusBarContentStyle) {
    STATUS_BAR_STYLE.store(
        encode_status_bar_style(style),
        std::sync::atomic::Ordering::Relaxed,
    );

    // Ask UIKit to re-query the status bar style on every live controller.
    unsafe {
        for window in super::ffi::windows() {
            let _: () = msg_send![window.view_controller, setNeedsStatusBarAppearanceUpdate];
        }
    }
}

/// Register a custom UIView subclass that uses CAMetalLayer as its backing layer.
/// This is required for Metal rendering on iOS.
fn register_metal_view_class() -> &'static AnyClass {
    METAL_VIEW_CLASS_REGISTERED.call_once(|| {
        let superclass = class!(UIView);
        let mut decl = ClassBuilder::new(c"GPUIMetalView", superclass).unwrap();

        // Add ivar to store window pointer for touch handling
        decl.add_ivar::<*mut std::ffi::c_void>(c"gpui_window_ptr");

        // Override layerClass to return CAMetalLayer
        extern "C" fn layer_class(_self: *const AnyClass, _sel: Sel) -> *const AnyClass {
            class!(CAMetalLayer) as *const AnyClass
        }

        extern "C" fn safe_area_changed(this: *mut AnyObject, _: Sel) {
            unsafe {
                let superclass = class!(UIView);
                let _: () = msg_send![super(this, superclass), safeAreaInsetsDidChange];
                #[allow(deprecated)]
                let key = *(*this).get_ivar::<*mut c_void>(GPUI_WINDOW_IVAR);
                if let Some(window) = super::ffi::lookup(key) {
                    let insets = window.platform_insets();
                    with_callback(&window.insets_callback, |callback| callback(insets));
                }
            }
        }

        // Touch handling methods
        extern "C" fn touches_began(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        extern "C" fn touches_moved(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        extern "C" fn touches_ended(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        extern "C" fn touches_cancelled(
            this: *mut AnyObject,
            _sel: Sel,
            touches: *mut AnyObject,
            event: *mut AnyObject,
        ) {
            handle_touches(this, touches, event);
        }

        unsafe {
            decl.add_method(sel!(safeAreaInsetsDidChange), safe_area_changed as extern "C" fn(*mut AnyObject, Sel));
            // Add class method for layerClass
            decl.add_class_method(
                sel!(layerClass),
                layer_class as extern "C" fn(*const AnyClass, Sel) -> *const AnyClass,
            );

            // Add touch handling instance methods
            decl.add_method(
                sel!(touchesBegan:withEvent:),
                touches_began as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(touchesMoved:withEvent:),
                touches_moved as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(touchesEnded:withEvent:),
                touches_ended as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(touchesCancelled:withEvent:),
                touches_cancelled
                    as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            unsafe extern "C" fn pinch(
                this: *mut AnyObject,
                _sel: Sel,
                recognizer: *mut AnyObject,
            ) {
                #[allow(deprecated)]
                let window_ptr: *mut std::ffi::c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
                if window_ptr.is_null() {
                    return;
                }
                let Some(window) = super::ffi::lookup(window_ptr) else { return };
                let state: isize = msg_send![recognizer, state];
                let phase = match state {
                    1 => gpui::TouchPhase::Started,
                    2 => gpui::TouchPhase::Moved,
                    3 => gpui::TouchPhase::Ended,
                    4 | 5 => gpui::TouchPhase::Cancelled,
                    _ => return,
                };
                let center: super::cg_types::ObjcCGPoint =
                    msg_send![recognizer, locationInView: this];
                let scale: f64 = msg_send![recognizer, scale];
                let Some(delta) = step_pinch_delta(&window.last_pinch_scale, phase, scale as f32)
                else {
                    return;
                };
                {
                    with_callback(&window.input_callback, |callback| {
                        callback(PlatformInput::Pinch(gpui::PinchEvent {
                            position: point(px(center.x as f32), px(center.y as f32)),
                            delta,
                            modifiers: window.modifiers.get(),
                            phase,
                        }));
                    });
                }
            }
            unsafe extern "C" fn hover(this: *mut AnyObject, _sel: Sel, recognizer: *mut AnyObject) {
                #[allow(deprecated)]
                let window_ptr: *mut std::ffi::c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
                let Some(window) = super::ffi::lookup(window_ptr) else { return };
                let at: super::cg_types::ObjcCGPoint = msg_send![recognizer, locationInView: this];
                let state: isize = msg_send![recognizer, state];
                window.handle_hover(point(px(at.x as f32), px(at.y as f32)), matches!(state, 1 | 2));
            }
            decl.add_method(sel!(gpuiHover:), hover as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject));
            // A wheel or a trackpad's two fingers; screen touches never reach it.
            unsafe extern "C" fn wheel(this: *mut AnyObject, _sel: Sel, recognizer: *mut AnyObject) {
                #[allow(deprecated)]
                let window_ptr: *mut std::ffi::c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
                let Some(window) = super::ffi::lookup(window_ptr) else { return };
                let state: isize = msg_send![recognizer, state];
                let phase = match state {
                    1 => gpui::TouchPhase::Started,
                    2 => gpui::TouchPhase::Moved,
                    3 => gpui::TouchPhase::Ended,
                    4 | 5 => gpui::TouchPhase::Cancelled,
                    _ => return,
                };
                let at: super::cg_types::ObjcCGPoint = msg_send![recognizer, locationInView: this];
                let moved: super::cg_types::ObjcCGPoint = msg_send![recognizer, translationInView: this];
                // The next report counts from here.
                let _: () = msg_send![recognizer, setTranslation: super::cg_types::ObjcCGPoint { x: 0., y: 0. }, inView: this];
                let event = crate::mouse::scroll(
                    point(px(at.x as f32), px(at.y as f32)),
                    gpui::ScrollDelta::Pixels(point(px(moved.x as f32), px(moved.y as f32))),
                    phase,
                    window.modifiers.get(),
                );
                with_callback(&window.input_callback, |callback| { callback(event); });
            }
            decl.add_method(sel!(gpuiWheel:), wheel as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject));
            decl.add_method(
                sel!(gpuiPinch:),
                pinch as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
        }

        super::presses::add_metal_view_methods(&mut decl);
        super::a11y::add_metal_view_methods(&mut decl);
        decl.register();
    });

    class!(GPUIMetalView)
}

/// UITextView supplies UIKit's complete UITextInput implementation, including
/// marked text, tokenizer and UTF-16 positions required by Chinese/Japanese IMEs.
/// Its small private document holds only the current composition; committed text
/// is forwarded to GPUI and then removed from the native scratch buffer.
fn register_text_input_view_class() -> &'static AnyClass {
    TEXT_INPUT_VIEW_CLASS_REGISTERED.call_once(|| {
        let mut decl = ClassBuilder::new(c"GPUITextInputView", class!(UITextView)).unwrap();
        decl.add_ivar::<*mut std::ffi::c_void>(c"gpui_window_ptr");
        decl.add_ivar::<usize>(c"gpui_edit_depth");
        decl.add_ivar::<Bool>(c"gpui_marked_text");

        #[allow(deprecated)]
        unsafe fn begin_edit(this: *mut AnyObject) {
            *(*this).get_mut_ivar::<usize>("gpui_edit_depth") += 1;
        }

        /// The scratch document as UTF-8, padding included.
        unsafe fn native_text(this: *mut AnyObject) -> String {
            let text: *mut AnyObject = msg_send![this, text];
            let utf8: *const i8 = if text.is_null() { std::ptr::null() } else { msg_send![text, UTF8String] };
            if utf8.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(utf8).to_string_lossy().into_owned()
            }
        }

        /// Rewrites scratch to its padding plus `text`, caret at the end.
        #[allow(deprecated)]
        unsafe fn set_native_text_and_end_caret(this: *mut AnyObject, text: &str) {
            begin_edit(this);
            let text = &padded_scratch(text);
            let ns: *mut AnyObject = {
                let bytes = text.as_bytes();
                let alloc: *mut AnyObject = msg_send![class!(NSString), alloc];
                msg_send![
                    alloc,
                    initWithBytes: bytes.as_ptr().cast::<c_void>(),
                    length: bytes.len(),
                    encoding: 4_usize
                ]
            };
            let _: () = msg_send![this, setText: ns];
            let utf16_len = text.encode_utf16().count();
            let end_range = super::text_input::ObjcNSRange {
                location: utf16_len,
                length: 0,
            };
            let _: () = msg_send![this, setSelectedRange: end_range];
            let _: () = msg_send![ns, release];
            *(*this).get_mut_ivar::<usize>("gpui_edit_depth") -= 1;
        }

        #[allow(deprecated)]
        unsafe fn end_edit(this: *mut AnyObject, finishing: bool) {
            let depth = (*this).get_mut_ivar::<usize>("gpui_edit_depth");
            *depth -= 1;
            if *depth != 0 {
                return;
            }

            // GPUI updates may synchronously cause UIKit callbacks. Keep those
            // nested native edits from borrowing the input handler a second time.
            struct ForwardingGuard(*mut AnyObject);
            impl Drop for ForwardingGuard {
                fn drop(&mut self) {
                    #[allow(deprecated)]
                    unsafe {
                        *(*self.0).get_mut_ivar::<usize>("gpui_edit_depth") -= 1;
                    }
                }
            }
            begin_edit(this);
            let _forwarding = ForwardingGuard(this);

            let window_ptr: *mut c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
            if window_ptr.is_null() {
                return;
            }
            let marked: *mut AnyObject = msg_send![this, markedTextRange];
            let marked_range = if !marked.is_null() {
                let beginning: *mut AnyObject = msg_send![this, beginningOfDocument];
                let range_start: *mut AnyObject = msg_send![marked, start];
                let range_end: *mut AnyObject = msg_send![marked, end];
                if !beginning.is_null() && !range_start.is_null() && !range_end.is_null() {
                    let start: isize = msg_send![this, offsetFromPosition: beginning, toPosition: range_start];
                    let end: isize = msg_send![this, offsetFromPosition: beginning, toPosition: range_end];
                    let start = start.max(0) as usize;
                    let end = end.max(0) as usize;
                    (end > start).then_some((start, end))
                } else {
                    None
                }
            } else {
                None
            };
            let native = native_text(this);
            let (erased, text_string) = read_scratch(&native);
            let was_marked = (*this).get_ivar::<Bool>("gpui_marked_text").as_bool();
            let Some(window) = super::ffi::lookup(window_ptr) else { return };
            if window.scratch_role() == ScratchRole::Blocked {
                let _: () = msg_send![this, gpuiResetComposition];
                return;
            }

            let clear_marked = || {
                with_callback(&window.input_handler, |handler| {
                    if handler.marked_text_range().is_some() {
                        handler.replace_text_in_range(None, "");
                        handler.unmark_text();
                    }
                });
            };

            if let Some((marked_start, marked_end)) = marked_range {
                *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::YES;
                let selected: super::text_input::ObjcNSRange = msg_send![this, selectedRange];
                let (unmarked_prefix, marked_text, selected) = split_marked_scratch(
                    &native,
                    marked_start,
                    marked_end,
                    selected.location,
                    selected.length,
                );
                // Commit any unmarked prefix before `markedTextRange` without
                // calling `setText:` (which would destroy UIKit's active mark),
                // and track it in `scratch_sent` so it is never committed twice.
                let (backspaces, unsent) = {
                    let mut sent = window.scratch_sent.borrow_mut();
                    let (backspaces, unsent) = diff_sent_prefix(&sent, &unmarked_prefix);
                    let unsent = unsent.to_owned();
                    if backspaces > 0 || !unsent.is_empty() {
                        *sent = unmarked_prefix;
                    }
                    (backspaces, unsent)
                };
                clear_marked_before_delete(
                    true,
                    backspaces,
                    clear_marked,
                    || window.handle_delete_backward(),
                );
                if with_callback(&window.input_handler, |handler| {
                    if !unsent.is_empty() {
                        handler.replace_text_in_range(None, &unsent);
                    }
                    handler.replace_and_mark_text_in_range(
                        None,
                        &marked_text,
                        selected,
                    );
                }).is_none() && !unsent.is_empty() {
                    let bytes = unsent.as_bytes();
                    let committed: *mut AnyObject = msg_send![class!(NSString), alloc];
                    let committed: *mut AnyObject = msg_send![committed,
                        initWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len(), encoding: 4_usize];
                    window.handle_text_input(committed);
                    let _: () = msg_send![committed, release];
                }
                // Legacy string callbacks receive only committed text. Sending
                // each pinyin update would otherwise append duplicate syllables.
            } else {
                let prev_sent = window.scratch_sent.take();
                let (sent_erased, unsent) = diff_sent_prefix(&prev_sent, &text_string);
                let unsent = unsent.to_owned();
                let total_erased = erased + sent_erased;
                if total_erased > 0 {
                    // UIKit deleted padding or already-sent prefix: each
                    // character is a Backspace. Restore the padding before
                    // forwarding: GPUI callbacks can change focus.
                    set_native_text_and_end_caret(this, &unsent);
                    clear_marked_before_delete(
                        was_marked,
                        total_erased,
                        clear_marked,
                        || window.handle_delete_backward(),
                    );
                }

                if was_marked || !unsent.is_empty() {
                    // iOS Korean keyboard composes without `markedTextRange`,
                    // rewriting the syllable before the caret on each jamo. Hold a
                    // trailing Hangul jamo/syllable in the scratch view as preedit
                    // until a non-Hangul character arrives or composition finishes.
                    let (prefix, held) = split_trailing_hangul(&unsent, finishing);
                    if let Some(held) = held {
                        *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::YES;
                        if !prefix.is_empty() || !prev_sent.is_empty() {
                            // Trim committed prefix before forwarding: GPUI callbacks
                            // can change focus.
                            set_native_text_and_end_caret(this, held);
                        }
                        let utf16_len = held.encode_utf16().count();
                        if with_callback(&window.input_handler, |handler| {
                            if !prefix.is_empty() {
                                handler.replace_text_in_range(None, prefix);
                            }
                            handler.replace_and_mark_text_in_range(
                                None,
                                held,
                                Some(utf16_len..utf16_len),
                            );
                        }).is_none() && !prefix.is_empty() {
                            let bytes = prefix.as_bytes();
                            let committed: *mut AnyObject = msg_send![class!(NSString), alloc];
                            let committed: *mut AnyObject = msg_send![committed,
                                initWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len(), encoding: 4_usize];
                            window.handle_text_input(committed);
                            let _: () = msg_send![committed, release];
                        }
                        return;
                    }

                    *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::NO;
                    // Clear before forwarding: GPUI callbacks can change focus.
                    if !unsent.is_empty() || !prev_sent.is_empty() {
                        set_native_text_and_end_caret(this, "");
                    }

                    if was_marked {
                        if with_callback(&window.input_handler, |handler| {
                            handler.replace_text_in_range(None, &unsent);
                            handler.unmark_text();
                        }).is_some() { return; }
                    }
                    if !unsent.is_empty() {
                        // Keep NSString alive across clearing the native document.
                        let bytes = unsent.as_bytes();
                        let committed: *mut AnyObject = msg_send![class!(NSString), alloc];
                        let committed: *mut AnyObject = msg_send![committed,
                            initWithBytes: bytes.as_ptr().cast::<c_void>(), length: bytes.len(), encoding: 4_usize];
                        window.handle_text_input(committed);
                        let _: () = msg_send![committed, release];
                    }
                } else {
                    *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::NO;
                    if !prev_sent.is_empty() {
                        set_native_text_and_end_caret(this, "");
                    }
                }
            }
        }

        unsafe extern "C" fn has_text(_this: *mut AnyObject, _sel: Sel) -> Bool {
            // The GPUI document can contain text even when this scratchpad is empty.
            Bool::YES
        }

        unsafe extern "C" fn insert_text(this: *mut AnyObject, _sel: Sel, text: *mut AnyObject) {
            // Terminal Return is a key event. UIKit keeps Enter during active composition.
            let newline: Bool = msg_send![text, isEqualToString: super::util::nsstring("\n")];
            if newline.as_bool() && *(*this).get_ivar::<usize>("gpui_edit_depth") == 0 {
                #[allow(deprecated)]
                let key: *mut c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
                let marked: *mut AnyObject = msg_send![this, markedTextRange];
                if let Some(window) = super::ffi::lookup(key).filter(|w|
                    w.current_input_kind() == gpui::TextInputKind::Terminal && marked.is_null()) {
                    if *(*this).get_ivar::<Bool>("gpui_marked_text") == Bool::YES {
                        let _: () = msg_send![this, unmarkText];
                    }
                    window.dispatch_enter_key();
                    return;
                }
            }
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), insertText: text];
            end_edit(this, false);
        }

        unsafe extern "C" fn set_marked_text(
            this: *mut AnyObject,
            _sel: Sel,
            text: *mut AnyObject,
            selected: super::text_input::ObjcNSRange,
        ) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)),
                setMarkedText: text, selectedRange: selected];
            end_edit(this, false);
        }

        unsafe extern "C" fn unmark_text(this: *mut AnyObject, _sel: Sel) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), unmarkText];
            end_edit(this, true);
        }

        // UIKit's attributed composition entry point does not call the plain
        // setMarkedText override. Modern IMEs can update exclusively through it.
        unsafe extern "C" fn set_attributed_marked_text(
            this: *mut AnyObject,
            _sel: Sel,
            text: *mut AnyObject,
            selected: super::text_input::ObjcNSRange,
        ) {
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)),
                setAttributedMarkedText: text, selectedRange: selected];
            end_edit(this, false);
        }

        #[allow(deprecated)]
        unsafe extern "C" fn reset_composition(this: *mut AnyObject, _sel: Sel) {
            // Focus may already belong to another GPUI input by the time the
            // keyboard is hidden. Never forward this cleanup to that handler.
            let _: () = msg_send![
                class!(NSObject),
                cancelPreviousPerformRequestsWithTarget: this,
                selector: sel!(unmarkText),
                object: ptr::null::<AnyObject>()
            ];
            begin_edit(this);
            let window_ptr: *mut c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
            if let Some(window) = super::ffi::lookup(window_ptr) {
                window.scratch_sent.borrow_mut().clear();
            }
            let _: () = msg_send![super(this, class!(UITextView)), unmarkText];
            set_native_text_and_end_caret(this, "");
            *(*this).get_mut_ivar::<Bool>("gpui_marked_text") = Bool::NO;
            *(*this).get_mut_ivar::<usize>("gpui_edit_depth") -= 1;
        }

        /// Leaving scratch for a native form field ends scratch's composition
        /// without forwarding it: GPUI's input handler is already the field's,
        /// so committing (UIKit's default for marked text) would type the
        /// previous input's syllable into the field, and a held Hangul
        /// syllable would otherwise surface in the terminal later.
        #[allow(deprecated)]
        unsafe extern "C" fn resign_first_responder(this: *mut AnyObject, _sel: Sel) -> Bool {
            let window_ptr: *mut c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
            if super::ffi::lookup(window_ptr).is_some_and(|w| w.scratch_role() != ScratchRole::Owner) {
                let _: () = msg_send![this, gpuiResetComposition];
            }
            msg_send![super(this, class!(UITextView)), resignFirstResponder]
        }

        unsafe extern "C" fn refresh_secure_keyboard(this: *mut AnyObject, _sel: Sel) {
            let is_first: Bool = msg_send![this, isFirstResponder];
            if is_first.as_bool() {
                let _: Bool = msg_send![this, resignFirstResponder];
                let _: Bool = msg_send![this, becomeFirstResponder];
            }
        }

        unsafe extern "C" fn replace_range(
            this: *mut AnyObject,
            _sel: Sel,
            range: *mut AnyObject,
            text: *mut AnyObject,
        ) {
            begin_edit(this);
            let _: () =
                msg_send![super(this, class!(UITextView)), replaceRange: range, withText: text];
            end_edit(this, false);
        }

        #[allow(deprecated)]
        unsafe extern "C" fn delete_backward(this: *mut AnyObject, _sel: Sel) {
            let native = native_text(this);
            let (_, content) = read_scratch(&native);
            let depth = *(*this).get_ivar::<usize>("gpui_edit_depth");
            if content.is_empty() && depth == 0 && !(*this).get_ivar::<Bool>("gpui_marked_text").as_bool()
            {
                // Holding the software Backspace repeats only while UIKit sees
                // text before the caret. Keep the padding whole and the caret
                // after it, so the repeat runs until the key is released.
                let selected: super::text_input::ObjcNSRange = msg_send![this, selectedRange];
                let end = native.encode_utf16().count();
                if native != padded_scratch("") || selected.location != end || selected.length != 0 {
                    set_native_text_and_end_caret(this, "");
                }
                let window_ptr: *mut c_void = *(*this).get_ivar(GPUI_WINDOW_IVAR);
                if let Some(window) = super::ffi::lookup(window_ptr)
                    .filter(|w| w.scratch_role() != ScratchRole::Blocked)
                {
                    window.handle_delete_backward();
                }
                return;
            }
            begin_edit(this);
            let _: () = msg_send![super(this, class!(UITextView)), deleteBackward];
            end_edit(this, false);
        }

        unsafe {
            decl.add_method(
                sel!(hasText),
                has_text as unsafe extern "C" fn(*mut AnyObject, Sel) -> Bool,
            );
            decl.add_method(
                sel!(insertText:),
                insert_text as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            );
            decl.add_method(
                sel!(setMarkedText:selectedRange:),
                set_marked_text
                    as unsafe extern "C" fn(
                        *mut AnyObject,
                        Sel,
                        *mut AnyObject,
                        super::text_input::ObjcNSRange,
                    ),
            );
            decl.add_method(
                sel!(unmarkText),
                unmark_text as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(setAttributedMarkedText:selectedRange:),
                set_attributed_marked_text
                    as unsafe extern "C" fn(
                        *mut AnyObject,
                        Sel,
                        *mut AnyObject,
                        super::text_input::ObjcNSRange,
                    ),
            );
            decl.add_method(
                sel!(gpuiResetComposition),
                reset_composition as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(resignFirstResponder),
                resign_first_responder as unsafe extern "C" fn(*mut AnyObject, Sel) -> Bool,
            );
            decl.add_method(
                sel!(gpuiRefreshSecureKeyboard),
                refresh_secure_keyboard as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
            decl.add_method(
                sel!(replaceRange:withText:),
                replace_range
                    as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
            );
            decl.add_method(
                sel!(deleteBackward),
                delete_backward as unsafe extern "C" fn(*mut AnyObject, Sel),
            );
        }
        super::presses::add_text_view_methods(&mut decl);
        decl.register();
    });
    class!(GPUITextInputView)
}

/// `-[UITouch type]`. `type` is a Rust keyword, and `msg_send![touch, r#type]`
/// asks for a method named `r#type`: UIKit then ends the app on every touch.
fn touch_kind(touch: *mut AnyObject) -> isize {
    use objc2::runtime::MessageReceiver;
    unsafe { touch.send_message(Sel::register(c"type"), ()) }
}

/// Handle touch events from the GPUIMetalView
fn handle_touches(view: *mut AnyObject, touches: *mut AnyObject, event: *mut AnyObject) {
    unsafe {
        // Get the window pointer from the view's ivar
        #[allow(deprecated)]
        let window_ptr: *mut std::ffi::c_void = *(*view).get_ivar(GPUI_WINDOW_IVAR);
        if window_ptr.is_null() {
            log::warn!("GPUI iOS: Touch event but no window pointer set");
            return;
        }

        let Some(window) = super::ffi::lookup(window_ptr) else { return };

        // Get all touches from the set
        let all_touches: *mut AnyObject = msg_send![touches, allObjects];
        let count: usize = msg_send![all_touches, count];

        for i in 0..count {
            let touch: *mut AnyObject = msg_send![all_touches, objectAtIndex: i];
            window.handle_touch(touch, event);
        }
    }
}

/// iOS Window backed by UIWindow + UIViewController.

#[allow(clippy::type_complexity)]
pub(crate) struct IosWindow {
    /// GPUI's window handle for `active_window()` and `window_stack()`.
    handle: AnyWindowHandle,
    /// The UIWindow object
    window: *mut AnyObject,
    /// The UIViewController
    view_controller: *mut AnyObject,
    /// The Metal-backed UIView
    view: *mut AnyObject,
    /// The view controller's root view, which holds `view` inside its safe
    /// area. Null for embedded views, which their host lays out.
    container: *mut AnyObject,
    /// Points between `view`'s bottom edge and the screen bottom (the
    /// container's bottom safe inset); a docked keyboard covers these first.
    bottom_gap: Cell<f32>,
    /// The width the camera takes from the right end of the view's top bar
    /// (iPhone Duo, folded).
    camera: Cell<f32>,
    /// The hidden text input view for keyboard input
    text_input_view: *mut AnyObject,
    /// Full-screen logical bounds (before keyboard inset).
    bounds: Cell<Bounds<Pixels>>,
    /// Current software keyboard height in logical points.
    keyboard_height: Cell<f32>,
    /// The docked keyboard's end frame in its screen's coordinates, with that
    /// screen (null when UIKit did not name one). `None` while hidden.
    keyboard_frame: Cell<Option<(ObjcCGRect, *mut AnyObject)>>,
    /// Points of the docked keyboard over `view`. Stage Manager and split
    /// windows need not reach the screen bottom, so measure the view itself.
    keyboard_overlap: Cell<f32>,
    /// Whether GPUI last asked for the software keyboard to show.
    keyboard_requested: Cell<bool>,
    /// Whether a GPUI text input currently has focus (`FocusGained`/`FocusLost`).
    text_input_focused: Cell<bool>,
    /// When `focus_text_input_for_hardware_keyboard` last requested first
    /// responder without an explicit software-keyboard request.
    hardware_auto_focused_at: Cell<Option<Instant>>,
    /// Set if hardware-keyboard auto-focus unexpectedly raised a full software
    /// keyboard (e.g. simulator or Show On-Screen Keyboard); cleared when
    /// `GCKeyboard` connects or disconnects.
    hardware_auto_focus_suppressed: Cell<bool>,
    /// Last UITextInputTraits applied to `text_input_view`.
    keyboard_traits: Cell<Option<super::text_input::KeyboardTraits>>,
    /// Whether this window is currently foreground/active.
    active: Cell<bool>,
    /// Configured minimum frame interval while active (`None` = display native).
    frame_interval: Cell<Option<Duration>>,
    /// Configured minimum frame interval while inactive (`None` = display native).
    inactive_frame_interval: Cell<Option<Duration>>,
    /// Phase-locked pacer for `max_fps` / `inactive_max_fps` caps slower than
    /// the display's hardware refresh rate.
    frame_pacer: IosFramePacer,
    /// Optional non-owning pointer to the host's `CADisplayLink`, if registered
    /// via `gpui_ios_set_display_link`, so we can update its preferred frame rate.
    display_link: Cell<*mut AnyObject>,
    /// Scale factor
    scale_factor: Cell<f32>,
    /// Input handler for text input
    input_handler: RefCell<Option<PlatformInputHandler>>,
    input_kind: Cell<gpui::TextInputKind>,
    /// Unmarked prefix already forwarded to GPUI while `text_input_view` keeps
    /// it ahead of an active `markedTextRange`.
    scratch_sent: RefCell<String>,
    /// Callback for frame requests
    /// Note: pub(super) to allow ffi.rs to access this for the display link callback
    pub(super) request_frame_callback: RefCell<Option<Box<dyn FnMut(RequestFrameOptions)>>>,
    /// Whether GPUI wants a frame; see [`FrameDemand`].
    pub(super) frame_demand: Rc<FrameDemand>,
    /// Whether `PlatformWindow::draw` ran during the current display-link tick.
    pub(super) drew_in_tick: Cell<bool>,
    pub(super) gpu_repaint: Cell<bool>,
    /// Callback for input events
    input_callback: RefCell<Option<Box<dyn FnMut(PlatformInput) -> DispatchEventResult>>>,
    /// Callback for active status changes
    active_status_callback: RefCell<Option<Box<dyn FnMut(bool)>>>,
    visibility_callback: RefCell<Option<Box<dyn FnMut(WindowVisibility)>>>,
    /// Callback for hover status changes (not really applicable on iOS)
    hover_status_callback: RefCell<Option<Box<dyn FnMut(bool)>>>,
    /// Callback for resize events
    insets_callback: RefCell<Option<Box<dyn FnMut(gpui::WindowInsets)>>>,
    resize_callback: RefCell<Option<Box<dyn FnMut(Size<Pixels>, f32)>>>,
    /// A size change waits for GPUI; see [`IosWindow::schedule_resize`].
    resize_pending: Cell<bool>,
    /// Callback for move events (not applicable on iOS)
    moved_callback: RefCell<Option<Box<dyn FnMut()>>>,
    /// Callback for should close
    should_close_callback: RefCell<Option<Box<dyn FnMut() -> bool>>>,
    /// Callback for hit test
    hit_test_callback: RefCell<Option<Box<dyn FnMut() -> Option<WindowControlArea>>>>,
    /// Callback for close
    close_callback: RefCell<Option<Box<dyn FnOnce()>>>,
    /// Callback for appearance changes
    appearance_changed_callback: RefCell<Option<Box<dyn FnMut()>>>,
    /// Current mouse position (from touch)
    mouse_position: Cell<Point<Pixels>>,
    /// Current modifiers
    modifiers: Cell<Modifiers>,
    /// Current Caps Lock state (from hardware keyboard `UIKeyModifierFlags`).
    capslock: Cell<Capslock>,
    pub(super) presses: RefCell<super::presses::State>,
    /// Stable, non-reused GPUI IDs for UIKit's live touch objects.
    active_touches: RefCell<HashMap<usize, gpui::TouchId>>,
    pointer: RefCell<crate::mouse::Mouse>,
    next_touch_id: Cell<u64>,
    last_pinch_scale: Cell<Option<f32>>,
    /// Shared wgpu context (`Instance` + `Adapter` + `Device` + `Queue`) reused
    /// across windows, surface replacements, and coordinated device recovery.
    gpu_context: GpuContext,
    /// Tracks background suspension, unconfigured-surface self-healing, and
    /// device-recovery retry backoff.
    surface_lifecycle: IosSurfaceLifecycle,
    /// The wgpu renderer (Metal backend on iOS).
    /// Wrapped in a `Mutex<Option<…>>` so that `draw()` (called from the
    /// `request_frame` callback) can acquire a mutable reference without
    /// conflicting with the outer `&self` borrow.
    renderer: Mutex<Option<WgpuRenderer>>,
    /// VoiceOver's view of GPUI's AccessKit tree.
    pub(super) a11y: RefCell<super::a11y::A11y>,
}

// Required for raw_window_handle
unsafe impl Send for IosWindow {}
unsafe impl Sync for IosWindow {}

unsafe extern "C" {
    pub(super) fn gpui_form_current(host: *mut AnyObject) -> *mut AnyObject;
    fn gpui_form_remove(host: *mut AnyObject) -> Bool;
    fn gpui_cancel_responder_requests(target: *mut AnyObject);
    fn gpui_form_update(host: *mut AnyObject, scratch: *mut AnyObject, window: *const std::ffi::c_void,
        identity: *mut AnyObject, frame: ObjcCGRect, text: *mut AnyObject, hint: *mut AnyObject,
        start: usize, end: usize, kind: isize, masked: Bool, requested: Bool, covered: Bool, block_edits: Bool) -> Bool;
}

// UIKit's target/action and delegate callbacks run on the main thread.
#[unsafe(no_mangle)]
unsafe extern "C" fn gpui_form_edit(window: *const c_void, bytes: *const u8, length: usize,
    start: usize, selected: usize, changed: bool) {
    let Some(window) = super::ffi::lookup(window) else { return };
    let bytes = if length == 0 { &[] } else { unsafe { std::slice::from_raw_parts(bytes, length) } };
    let Ok(text) = std::str::from_utf8(bytes) else { return };
    let Some(mut handler) = window.input_handler.borrow_mut().take() else { return };
    if changed {
        handler.replace_text_in_range(Some(0..usize::MAX), text);
    }
    handler.set_selected_text_range(start..start.saturating_add(selected));
    window.input_handler.borrow_mut().get_or_insert(handler);
}

// The UIKit simulator probe links this same focus policy.
include!("form_focus.rs");

/// Scratch's part while a native form field is mounted
/// (`IosWindow::scratch_role`).
#[derive(Debug, PartialEq, Clone, Copy)]
enum ScratchRole {
    /// No native field: scratch is the GPUI input's own keyboard.
    Owner,
    /// The field owns input; scratch only holds the keyboard until the field
    /// takes it. What scratch still composes belongs to the previous input,
    /// so leaving discards it.
    HandingOver,
    /// A modal covers the mounted field: scratch's keys edit nothing, as the
    /// field's own are refused.
    Blocked,
}

/// Whether a new field mounting clears scratch first. GPUI's input handler is
/// already the field's, so a syllable scratch still holds for the previous
/// input (the terminal) must not reach it: a touch-began or hardware-key
/// `unmarkText`, or the next jamo, before the field takes the keyboard would
/// commit it there. The reset forwards nothing. Scratch typing for a field
/// already mounted keeps its composition.
fn resets_scratch_on_mount(fresh: bool, scratch_first_responder: bool) -> bool {
    fresh && scratch_first_responder
}

/// Whether the native form field stays. The keyboard itself can push the field
/// it belongs to out of view until the form scrolls. Removing the field then
/// closes the keyboard, so it stays, hidden. `clipped`: no part is in view.
fn keeps_form_field(clipped: bool, mounted: bool) -> bool {
    !clipped || mounted
}

/// `form`: the mounted field's `blockEdits`, if a field is mounted.
fn scratch_role(form: Option<bool>) -> ScratchRole {
    match form {
        None => ScratchRole::Owner,
        Some(false) => ScratchRole::HandingOver,
        Some(true) => ScratchRole::Blocked,
    }
}

/// How an uncovered form field resumes a deferred focus request.
#[derive(Debug, PartialEq)]
enum FormResume {
    /// `show_keyboard_for_kind`: GPUI still wants the soft keyboard.
    Keyboard,
    /// `focus_text_input_for_hardware_keyboard`, which applies only with a
    /// hardware keyboard and a focused GPUI input; otherwise nothing.
    Hardware,
}

fn form_resume(keyboard_requested: bool) -> FormResume {
    if keyboard_requested { FormResume::Keyboard } else { FormResume::Hardware }
}

/// Whether a new form field takes the keyboard from the terminal's hidden
/// editor or the Metal view without raising the software keyboard.
fn mounts_ime_only(fresh: bool, scratch_ime_only: bool, metal_first: bool, keyboard_requested: bool) -> bool {
    fresh && (scratch_ime_only || metal_first) && !keyboard_requested
}

#[unsafe(no_mangle)]
unsafe extern "C" fn gpui_form_submit(window: *const c_void) {
    let Some(window) = super::ffi::lookup(window) else { return };
    window.dispatch_enter_key();
}

pub(super) struct IosPlatformWindow(pub(super) Rc<IosWindow>);

impl std::ops::Deref for IosPlatformWindow {
    type Target = IosWindow;
    fn deref(&self) -> &IosWindow { &self.0 }
}

impl Drop for IosPlatformWindow {
    fn drop(&mut self) {
        super::ffi::deregister_window(&self.0);
        if !super::ffi::windows().is_empty() {
            // Show the window underneath, then wake a paused host display link
            // before clearing our waker so the host re-attaches to it.
            super::ffi::present_top();
            self.frame_demand.wake();
        }
        self.display_link.set(ptr::null_mut());
        self.frame_demand.set_host_waker(None);
    }
}

impl crate::ios_window_swap::SwapWindow for IosWindow {
    fn set_presented(&self, presented: bool) {
        IosWindow::set_presented(self, presented);
    }
    fn hold_drawable(&self, hold: bool) {
        IosWindow::hold_drawable(self, hold);
    }
    fn present_with_transaction(&self, synchronized: bool) {
        IosWindow::present_with_transaction(self, synchronized);
    }
}

impl Drop for IosWindow {
    fn drop(&mut self) {
        self.a11y.get_mut().clear();
        unsafe {
            let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![center, removeObserver:self.view];
            for view in [self.view, self.text_input_view] {
                #[allow(deprecated)]
                { *(*view).get_mut_ivar::<*mut c_void>(GPUI_WINDOW_IVAR) = ptr::null_mut(); }
                let _: () = msg_send![class!(NSObject), cancelPreviousPerformRequestsWithTarget:view];
            }
            let _: Bool = msg_send![self.text_input_view, resignFirstResponder];
            let _: () = msg_send![self.text_input_view, removeFromSuperview];
            gpui_form_remove(self.view);
            self.renderer.get_mut().take();
            if !self.window.is_null() {
                let _: () = msg_send![self.window, setHidden:true];
                let _: () = msg_send![self.window, setRootViewController:ptr::null_mut::<AnyObject>()];
                let _: () = msg_send![self.window, release];
            }
            let _: () = msg_send![self.text_input_view, release];
            let _: () = msg_send![self.view_controller, release];
            if !self.container.is_null() {
                let _: () = msg_send![self.container, release];
            }
            let _: () = msg_send![self.view, release];
        }
    }
}

// GPUI callbacks can synchronously install a replacement or invoke other UIKit callbacks.
fn with_callback<T, R>(slot: &RefCell<Option<T>>, f: impl FnOnce(&mut T) -> R) -> Option<R> {
    let mut callback = slot.borrow_mut().take()?;
    let result = f(&mut callback);
    slot.borrow_mut().get_or_insert(callback);
    Some(result)
}

impl IosWindow {
    pub(super) fn scale_factor(&self) -> f32 { self.scale_factor.get() }

    pub(super) fn key(&self) -> *mut c_void {
        self.handle.window_id().as_u64() as usize as *mut c_void
    }

    fn content_size(&self) -> Size<Pixels> {
        let full = self.bounds.get().size;
        let height = usable_height(f32::from(full.height), self.keyboard_overlap.get(), 0.0);
        size(full.width, px(height))
    }


    pub fn new(handle: AnyWindowHandle, _params: WindowParams) -> anyhow::Result<Self> {
        // UIKit's scene life cycle: every window belongs to the scene the host
        // handed over in `gpui_ios_scene_will_connect`.
        let scene = super::ffi::window_scene();
        anyhow::ensure!(
            !scene.is_null(),
            "no UIWindowScene connected; open iOS windows after gpui_ios_scene_will_connect"
        );

        unsafe {
            let screen_obj: *mut AnyObject = msg_send![scene, screen];
            let window: *mut AnyObject = if super::ffi::is_embedded() {
                ptr::null_mut()
            } else {
                let window: *mut AnyObject = msg_send![class!(UIWindow), alloc];
                msg_send![window, initWithWindowScene: scene]
            };
            // A scene window already fills the scene; an embedded view starts
            // at screen size until the host's first layout pass.
            let screen_bounds_cg: ObjcCGRect = if window.is_null() {
                msg_send![screen_obj, bounds]
            } else {
                msg_send![window, bounds]
            };
            let scale: core_graphics::base::CGFloat = msg_send![screen_obj, scale];
            let screen_bounds = Bounds {
                origin: Default::default(),
                size: size(px(screen_bounds_cg.width as f32), px(screen_bounds_cg.height as f32)),
            };
            let scale_factor = scale as f32;

            // Create our custom UIViewController subclass that supports
            // dynamic `preferredStatusBarStyle` overrides.
            let vc_class = register_view_controller_class();
            let view_controller: *mut AnyObject = msg_send![vc_class, alloc];
            let view_controller: *mut AnyObject = msg_send![view_controller, init];

            // Create our custom Metal view using the registered class
            let metal_view_class = register_metal_view_class();
            let view: *mut AnyObject = msg_send![metal_view_class, alloc];
            let view: *mut AnyObject = msg_send![view, initWithFrame: screen_bounds_cg];

            // Configure the Metal layer — wgpu will use it for rendering but
            // we still need to set contentsScale so the drawable size is correct.
            let layer: *mut AnyObject = msg_send![view, layer];
            let _: () = msg_send![layer, setContentsScale: scale];
            // UIKit animates the view's bounds (keyboard layout guide, split
            // view, rotation) while `viewDidLayoutSubviews` reports only the
            // final size, so the drawable is already rendered at the final
            // size while Core Animation is still interpolating the presented
            // bounds. With the default `resize` gravity that stretches the
            // last drawable to every intermediate size — text and controls
            // visibly deform for the length of the animation. Pinning the
            // contents to the top-left keeps them at their true scale; the
            // band the animation has not reached yet stays blank (behind the
            // keyboard) instead. Core Animation's gravity names use its own
            // y-up coordinate space, so the visual top-left of a UIKit view is
            // `kCAGravityBottomLeft`.
            let visual_top_left = crate::ios::util::nsstring("bottomLeft");
            let _: () = msg_send![layer, setContentsGravity: visual_top_left];

            // Auto-resize the Metal view when the parent view changes size
            // (e.g. rotation). UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight
            let _: () = msg_send![view, setAutoresizingMask: 18_usize]; // 0x02 | 0x10

            // Enable user interaction on the Metal view for touch handling
            let _: () = msg_send![view, setUserInteractionEnabled: true];
            let _: () = msg_send![view, setMultipleTouchEnabled: true];
            let recognizer: *mut AnyObject = msg_send![class!(UIPinchGestureRecognizer), alloc];
            let recognizer: *mut AnyObject =
                msg_send![recognizer, initWithTarget: view, action: sel!(gpuiPinch:)];
            let _: () = msg_send![recognizer, setCancelsTouchesInView: false];
            let _: () = msg_send![recognizer, setDelaysTouchesEnded: false];
            let _: () = msg_send![view, addGestureRecognizer: recognizer];
            let _: () = msg_send![recognizer, release];
            let recognizer: *mut AnyObject = msg_send![class!(UIHoverGestureRecognizer), alloc];
            let recognizer: *mut AnyObject = msg_send![recognizer, initWithTarget: view, action: sel!(gpuiHover:)];
            let _: () = msg_send![view, addGestureRecognizer: recognizer];
            let _: () = msg_send![recognizer, release];
            let recognizer: *mut AnyObject = msg_send![class!(UIPanGestureRecognizer), alloc];
            let recognizer: *mut AnyObject = msg_send![recognizer, initWithTarget: view, action: sel!(gpuiWheel:)];
            let none: *mut AnyObject = msg_send![class!(NSArray), array];
            let _: () = msg_send![recognizer, setAllowedTouchTypes: none];
            // UIScrollTypeMaskAll: wheel notches and trackpads.
            let _: () = msg_send![recognizer, setAllowedScrollTypesMask: 3_isize];
            let _: () = msg_send![recognizer, setCancelsTouchesInView: false];
            let _: () = msg_send![view, addGestureRecognizer: recognizer];
            let _: () = msg_send![recognizer, release];

            // A scene window's root view is a container; `layout_in_safe_area`
            // frames the Metal view to its safe area. An embedded view is the
            // view controller's view, as its host expects.
            let container: *mut AnyObject = if window.is_null() {
                let _: () = msg_send![view_controller, setView: view];
                ptr::null_mut()
            } else {
                let container: *mut AnyObject = msg_send![class!(UIView), alloc];
                let container: *mut AnyObject = msg_send![container, initWithFrame: screen_bounds_cg];
                let _: () = msg_send![container, setAutoresizingMask: 18_usize];
                let _: () = msg_send![container, addSubview: view];
                let _: () = msg_send![view_controller, setView: container];
                container
            };

            // Set the root view controller
            if !window.is_null() {
                let _: () = msg_send![window, setRootViewController: view_controller];
            }

            // Make the window visible
            if !window.is_null() {
                let _: () = msg_send![window, makeKeyAndVisible];
            }

            // UIKit owns the IME composition in a native UITextView; GPUI owns
            // the visible document.
            let text_input_class = register_text_input_view_class();
            let text_input_view: *mut AnyObject = msg_send![text_input_class, alloc];
            let text_input_frame = ObjcCGRect::new(0.0, 0.0, 1.0, 1.0);
            let text_input_view: *mut AnyObject =
                msg_send![text_input_view, initWithFrame: text_input_frame];
            let _: () = msg_send![text_input_view, setAlpha: 0.01_f64];
            let _: () = msg_send![text_input_view, setUserInteractionEnabled: true];
            let _: () = msg_send![text_input_view, setScrollEnabled: false];
            // Start with scratch's Backspace padding in place.
            let _: () = msg_send![text_input_view, gpuiResetComposition];
            let _: () = msg_send![view, addSubview: text_input_view];

            // --- Initialise the wgpu renderer (Metal backend) ---------------
            let pixel_w = (screen_bounds_cg.width * scale).round().max(1.0) as i32;
            let pixel_h = (screen_bounds_cg.height * scale).round().max(1.0) as i32;

            let (default_active_interval, default_inactive_interval) =
                super::ffi::default_frame_intervals();
            let gpu_context = shared_gpu_context();

            let ios_window = Self {
                handle,
                window,
                view_controller,
                view,
                container,
                bottom_gap: Cell::new(0.0),
                camera: Cell::new(0.0),
                text_input_view,
                bounds: Cell::new(screen_bounds),
                keyboard_height: Cell::new(crate::keyboard_height()),
                keyboard_frame: Cell::new(None),
                // Until a keyboard notification arrives, assume the view
                // reaches the screen bottom (no safe-area gap is known yet).
                keyboard_overlap: Cell::new(crate::keyboard_height().max(0.0)),
                keyboard_requested: Cell::new(false),
                text_input_focused: Cell::new(false),
                hardware_auto_focused_at: Cell::new(None),
                hardware_auto_focus_suppressed: Cell::new(false),
                keyboard_traits: Cell::new(None),
                active: Cell::new(super::ffi::scene_is_active()),
                frame_interval: Cell::new(default_active_interval),
                inactive_frame_interval: Cell::new(default_inactive_interval),
                frame_pacer: IosFramePacer::default(),
                display_link: Cell::new(ptr::null_mut()),
                scale_factor: Cell::new(scale_factor),
                input_handler: RefCell::new(None),
                input_kind: Cell::new(gpui::TextInputKind::Terminal),
                scratch_sent: RefCell::new(String::new()),
                request_frame_callback: RefCell::new(None),
                frame_demand: Rc::new(FrameDemand::default()),
                drew_in_tick: Cell::new(false),
                gpu_repaint: Cell::new(false),
                input_callback: RefCell::new(None),
                active_status_callback: RefCell::new(None),
                visibility_callback: RefCell::new(None),
                hover_status_callback: RefCell::new(None),
                insets_callback: RefCell::new(None),
                resize_callback: RefCell::new(None),
                resize_pending: Cell::new(false),
                moved_callback: RefCell::new(None),
                should_close_callback: RefCell::new(None),
                hit_test_callback: RefCell::new(None),
                close_callback: RefCell::new(None),
                appearance_changed_callback: RefCell::new(None),
                mouse_position: Cell::new(Point::default()),
                modifiers: Cell::new(Modifiers::default()),
                capslock: Cell::new(Capslock::default()),
                presses: Default::default(),
                active_touches: RefCell::new(HashMap::new()),
                pointer: Default::default(),
                next_touch_id: Cell::new(0),
                last_pinch_scale: Cell::new(None),
                gpu_context: Rc::clone(&gpu_context),
                surface_lifecycle: IosSurfaceLifecycle::new(false),
                renderer: Mutex::new(None),
                a11y: RefCell::default(),
            };

            // Create the wgpu renderer using the shared Metal GpuContext.
            // `WgpuContext::instance()` selects `wgpu::Backends::METAL` on
            // Apple targets, and `WgpuRenderer::new()` reuses the shared
            // instance/device across windows and coordinated recovery.
            let config = WgpuSurfaceConfig {
                size: size(DevicePixels(pixel_w), DevicePixels(pixel_h)),
                transparent: false,
                preferred_present_mode: None,
            };

            let raw_window = RawIosWindow {
                view: ios_window.view as *mut c_void,
            };

            let context_lost = gpu_context
                .borrow()
                .as_ref()
                .is_some_and(|ctx| ctx.device_lost());
            if context_lost {
                *gpu_context.borrow_mut() = None;
            }

            match WgpuRenderer::new(gpu_context, &raw_window, config, None) {
                Ok(renderer) => {
                    log::info!("iOS wgpu renderer created (Metal)");
                    *ios_window.renderer.lock() = Some(renderer);
                    ios_window.surface_lifecycle.on_surface_restored();
                }
                Err(e) => {
                    log::error!("Failed to create iOS wgpu renderer: {e:#}");
                }
            }

            Ok(ios_window)
        }
    }

    /// Get the raw pointer to the UIViewController.
    pub fn view_controller_ptr(&self) -> *mut AnyObject {
        self.view_controller
    }

    /// Get the raw pointer to the GPUIMetalView.
    pub fn metal_view_ptr(&self) -> *mut AnyObject {
        self.view
    }

    fn current_surface_config(&self) -> WgpuSurfaceConfig {
        let bounds = self.bounds.get().size;
        let scale = self.scale_factor.get();
        let pixel_w = (f32::from(bounds.width) * scale).round().max(1.0) as i32;
        let pixel_h = (f32::from(bounds.height) * scale).round().max(1.0) as i32;
        WgpuSurfaceConfig {
            size: size(DevicePixels(pixel_w), DevicePixels(pixel_h)),
            transparent: false,
            preferred_present_mode: None,
        }
    }

    /// Release intermediate GPU textures and backdrop copies (e.g. on
    /// `UIApplicationDidReceiveMemoryWarningNotification`).
    pub(super) fn clear_gpu_caches(&self) {
        let mut guard = self.renderer.lock();
        if let Some(renderer) = guard.as_mut() {
            renderer.clear_caches();
        }
    }

    /// Stop drawing when entering the background or disconnecting the scene,
    /// and release full-screen intermediate/MSAA buffers. The surface stays
    /// configured: its `CAMetalLayer` outlives the suspension.
    pub(super) fn suspend_surface(&self) {
        if self.surface_lifecycle.on_background() {
            self.clear_gpu_caches();
        }
    }

    /// Repaint when returning to the foreground; attach or recover the surface
    /// only if it was missing before the suspension.
    pub(super) fn resume_surface(&self) {
        match self.surface_lifecycle.on_foreground() {
            ResumeAction::Nothing => return,
            ResumeAction::Repaint => {
                // Layout skipped the surface while suspended.
                let size = self.current_surface_config().size;
                if let Some(renderer) = self.renderer.lock().as_mut() {
                    renderer.update_drawable_size(size);
                }
            }
            ResumeAction::Restore => {
                if self.ensure_surface_ready(Instant::now()) == RestoreOutcome::Failed {
                    return;
                }
            }
        }
        self.gpu_repaint.set(true);
        self.frame_demand.wake();
    }

    fn ensure_surface_ready(&self, now: Instant) -> RestoreOutcome {
        let config = self.current_surface_config();
        let raw = RawIosWindow {
            view: self.view.cast(),
        };
        let mut schedule_retry = false;
        let outcome = {
            let mut guard = self.renderer.lock();
            if let Some(renderer) = guard.as_mut() {
                if !renderer.device_lost() {
                    let instance = self
                        .gpu_context
                        .borrow()
                        .as_ref()
                        .map(|ctx| ctx.instance.clone());
                    if let Some(instance) = instance {
                        match renderer.replace_surface(&raw, config.clone(), &instance) {
                            Ok(()) => {
                                log::info!("GPUI iOS: Reattached wgpu surface");
                                self.surface_lifecycle.on_surface_restored();
                                RestoreOutcome::SurfaceReplaced
                            }
                            Err(err) => {
                                log::warn!(
                                    "GPUI iOS: replace_surface failed ({err:#}); attempting full GPU recovery"
                                );
                                match renderer.recover_with_config(&raw, config) {
                                    Ok(()) => {
                                        self.surface_lifecycle.on_surface_restored();
                                        RestoreOutcome::DeviceRecovered
                                    }
                                    Err(recover_err) => {
                                        log::error!("GPUI iOS: GPU recovery failed: {recover_err:#}");
                                        schedule_retry =
                                            self.surface_lifecycle.on_restore_failed(now);
                                        RestoreOutcome::Failed
                                    }
                                }
                            }
                        }
                    } else {
                        match renderer.recover_with_config(&raw, config) {
                            Ok(()) => {
                                self.surface_lifecycle.on_surface_restored();
                                RestoreOutcome::DeviceRecovered
                            }
                            Err(recover_err) => {
                                log::error!("GPUI iOS: GPU recovery failed: {recover_err:#}");
                                schedule_retry = self.surface_lifecycle.on_restore_failed(now);
                                RestoreOutcome::Failed
                            }
                        }
                    }
                } else {
                    match renderer.recover_with_config(&raw, config) {
                        Ok(()) => {
                            self.surface_lifecycle.on_surface_restored();
                            RestoreOutcome::DeviceRecovered
                        }
                        Err(recover_err) => {
                            log::error!("GPUI iOS: GPU recovery failed: {recover_err:#}");
                            schedule_retry = self.surface_lifecycle.on_restore_failed(now);
                            RestoreOutcome::Failed
                        }
                    }
                }
            } else {
                let context_lost = self
                    .gpu_context
                    .borrow()
                    .as_ref()
                    .is_some_and(|ctx| ctx.device_lost());
                if context_lost {
                    *self.gpu_context.borrow_mut() = None;
                }
                match WgpuRenderer::new(Rc::clone(&self.gpu_context), &raw, config, None) {
                    Ok(renderer) => {
                        log::info!("GPUI iOS: Created deferred wgpu renderer (Metal)");
                        *guard = Some(renderer);
                        self.surface_lifecycle.on_surface_restored();
                        RestoreOutcome::DeviceRecovered
                    }
                    Err(err) => {
                        log::error!("GPUI iOS: Deferred wgpu renderer creation failed: {err:#}");
                        schedule_retry = self.surface_lifecycle.on_restore_failed(now);
                        RestoreOutcome::Failed
                    }
                }
            }
        };
        if schedule_retry {
            super::dispatcher::dispatch_after_main(
                RECOVERY_RETRY_DELAY,
                self.key(),
                retry_recovery_on_main,
            );
        }
        outcome
    }

    fn finish_draw(&self, action: PostDrawAction, now: Instant) {
        match action {
            PostDrawAction::RetryAfter(delay) => {
                super::dispatcher::dispatch_after_main(delay, self.key(), retry_frame_on_main);
            }
            PostDrawAction::Done => {}
            PostDrawAction::Repaint => {
                self.gpu_repaint.set(true);
                self.frame_demand.wake();
            }
            PostDrawAction::RestoreNow => match self.ensure_surface_ready(now) {
                RestoreOutcome::SurfaceReplaced | RestoreOutcome::DeviceRecovered => {
                    self.gpu_repaint.set(true);
                    self.frame_demand.wake();
                }
                RestoreOutcome::Failed => {}
            },
        }
    }

    fn retry_recovery_wake(&self) {
        if self.surface_lifecycle.on_retry_timer_fired() {
            self.gpu_repaint.set(true);
            self.frame_demand.wake();
        }
    }

    /// Move this window into `scene` after UIKit disconnected the app's scene
    /// and connected a new one. Embedded views follow their host's window.
    pub(super) fn attach_to_scene(&self, scene: *mut AnyObject) {
        if self.window.is_null() || scene.is_null() {
            return;
        }
        unsafe {
            let current: *mut AnyObject = msg_send![self.window, windowScene];
            if current == scene {
                return;
            }
            log::info!("GPUI iOS: Moving window {:p} into scene {scene:p}", self.window);
            // `present_top` then shows only the top window.
            let _: () = msg_send![self.window, setWindowScene: scene];
        }
        // Same view and layer: layout applies the new screen's size and scale.
        self.handle_layout_change();
        if self.surface_lifecycle.on_scene_reconnected() {
            self.gpu_repaint.set(true);
        }
        // The new scene's screen may have a different refresh rate.
        self.apply_display_link_frame_rate();
        self.frame_demand.wake();
    }

    /// The `UIScreen` showing this window (`view.window.screen`), else the
    /// connected scene's screen. Null when neither exists.
    fn host_screen(&self) -> *mut AnyObject {
        unsafe {
            let host_window: *mut AnyObject = if !self.window.is_null() {
                self.window
            } else if !self.view.is_null() {
                msg_send![self.view, window]
            } else {
                ptr::null_mut()
            };
            if !host_window.is_null() {
                let screen: *mut AnyObject = msg_send![host_window, screen];
                if !screen.is_null() {
                    return screen;
                }
            }
            let scene = super::ffi::window_scene();
            if scene.is_null() {
                return ptr::null_mut();
            }
            msg_send![scene, screen]
        }
    }

    /// Register this window with the FFI layer after it's been stored.
    /// This must be called after the window is placed at a stable address
    /// (e.g., in a Box or Arc).
    pub(crate) fn register_with_ffi(self: &Rc<Self>) {
        super::ffi::register_window(self);

        // Set the window pointer on the view so touch events can find us,
        // and on the text input view so keyboard input can find us.
        unsafe {
            let window_ptr = self.key();
            #[allow(deprecated)]
            {
                *(*self.view).get_mut_ivar::<*mut c_void>(GPUI_WINDOW_IVAR) = window_ptr;
            }
            #[allow(deprecated)]
            {
                *(*self.text_input_view).get_mut_ivar::<*mut c_void>(GPUI_WINDOW_IVAR) = window_ptr;
            }
            log::info!(
                "GPUI iOS: Set window pointer {:p} on view {:p} and text input {:p}",
                window_ptr,
                self.view,
                self.text_input_view
            );
        }

        // makeKeyAndVisible can finish the first layout before FFI registration.
        if !self.container.is_null() {
            self.handle_layout_change();
        }

        // Listen for keyboard show/hide so we can expose the keyboard height,
        // memory warnings to release transient GPU caches, and GCKeyboard
        // connect/disconnect for hardware-keyboard IME.
        self.register_keyboard_observers();
        register_memory_warning_observer();
        super::presses::register_hardware_keyboard_observers();
        self.take_hardware_keys();
    }

    pub(crate) fn handle(&self) -> AnyWindowHandle {
        self.handle
    }

    pub(crate) fn apply_keyboard_height(&self, height: f32) {
        let clamped = height.max(0.0);
        if clamped == 0.0 {
            self.keyboard_frame.set(None);
        }
        // The shortcut bar can change without covering this window.
        if (self.keyboard_height.replace(clamped) - clamped).abs() >= 0.5 {
            self.schedule_resize();
            self.frame_demand.wake();
        }
        self.refresh_keyboard_overlap();
    }

    /// Re-measure the keyboard over `view`; resize GPUI when it changed.
    fn refresh_keyboard_overlap(&self) {
        let overlap = self.measure_keyboard_overlap();
        if (self.keyboard_overlap.replace(overlap) - overlap).abs() >= 0.5 {
            self.schedule_resize();
            self.frame_demand.wake();
        }
    }

    /// Points of the last docked keyboard frame over `view`, in that
    /// keyboard's screen space. Without a frame or a hosting window, the
    /// view is assumed to end `bottom_gap` points above the screen bottom.
    fn measure_keyboard_overlap(&self) -> f32 {
        let docked = self.keyboard_height.get();
        let fallback = (docked.max(0.0) - self.bottom_gap.get().max(0.0)).max(0.0);
        let Some((frame, keyboard_screen)) = self.keyboard_frame.get() else {
            return fallback;
        };
        unsafe {
            let screen = self.host_screen();
            let host_window: *mut AnyObject = msg_send![self.view, window];
            if screen.is_null() || host_window.is_null() {
                return fallback;
            }
            // A keyboard on another display covers nothing here.
            if !keyboard_screen.is_null() && keyboard_screen != screen {
                return 0.0;
            }
            let screen_bounds: ObjcCGRect = msg_send![screen, bounds];
            let space: *mut AnyObject = msg_send![screen, coordinateSpace];
            let bounds: ObjcCGRect = msg_send![self.view, bounds];
            let view: ObjcCGRect = msg_send![self.view, convertRect: bounds, toCoordinateSpace: space];
            keyboard_view_overlap(frame, screen_bounds, view)
        }
    }

    /// Register for keyboard show/hide/frame-change notifications once so we can
    /// track the keyboard height and resize the usable viewport above the keyboard.
    pub(crate) fn register_keyboard_observers(&self) {
        KEYBOARD_OBSERVERS_REGISTERED.call_once(|| unsafe {
            let notification_center: *mut AnyObject =
                msg_send![class!(NSNotificationCenter), defaultCenter];
            let main_queue: *mut AnyObject = msg_send![class!(NSOperationQueue), mainQueue];

            let show_name = crate::ios::util::nsstring("UIKeyboardWillShowNotification");
            let change_name = crate::ios::util::nsstring("UIKeyboardWillChangeFrameNotification");
            let hide_name = crate::ios::util::nsstring("UIKeyboardWillHideNotification");

            fn notify_windows_keyboard(height: f32) {
                crate::set_keyboard_height(height);
                for window in super::ffi::windows() { window.apply_keyboard_height(height); }
            }

            let frame_block = block2::RcBlock::new(move |notification: *mut AnyObject| {
                if notification.is_null() {
                    return;
                }
                let user_info: *mut AnyObject = msg_send![notification, userInfo];
                if user_info.is_null() {
                    return;
                }
                let frame_key = crate::ios::util::nsstring("UIKeyboardFrameEndUserInfoKey");
                let frame_value: *mut AnyObject = msg_send![user_info, objectForKey: frame_key];
                let _ = frame_key;
                if frame_value.is_null() {
                    return;
                }
                let frame: ObjcCGRect = msg_send![frame_value, CGRectValue];
                // The frame is in its screen's coordinates. Newer iOS names
                // that screen as the object; otherwise assume GPUI's screen.
                let object: *mut AnyObject = msg_send![notification, object];
                let keyboard_screen = if object.is_null() {
                    ptr::null_mut()
                } else {
                    let is_screen: Bool = msg_send![object, isKindOfClass: class!(UIScreen)];
                    if is_screen.as_bool() { object } else { ptr::null_mut() }
                };
                let Some(screen) = Some(keyboard_screen)
                    .filter(|screen| !screen.is_null())
                    .or_else(|| super::ffi::windows().last().map(|window| window.host_screen()))
                    .filter(|screen| !screen.is_null())
                else {
                    return;
                };
                let screen_bounds: ObjcCGRect = msg_send![screen, bounds];
                // The docked keyboard's own height: shortcut-bar detection and
                // `crate::keyboard_height` stay independent of window placement.
                let overlap = keyboard_bottom_inset(frame, screen_bounds);
                log::info!("GPUI iOS: Keyboard frame change, overlap={}", overlap);
                let mut rejected = false;
                for window in super::ffi::windows() {
                    if window.handle_keyboard_frame_change(overlap) {
                        rejected = true;
                    }
                }
                if !rejected {
                    let docked = (overlap > 0.0).then_some((frame, keyboard_screen));
                    for window in super::ffi::windows() {
                        window.keyboard_frame.set(docked);
                    }
                    notify_windows_keyboard(overlap);
                }
            });

            let hide_block = block2::RcBlock::new(move |_notification: *mut AnyObject| {
                log::info!("GPUI iOS: Keyboard will hide");
                for window in super::ffi::windows() {
                    window.keyboard_requested.set(false);
                    window.hardware_auto_focused_at.set(None);
                }
                notify_windows_keyboard(0.0);
            });

            let _: *mut AnyObject = msg_send![notification_center,
                addObserverForName: show_name,
                object: std::ptr::null::<AnyObject>(),
                queue: main_queue,
                usingBlock: &*frame_block
            ];
            let _: *mut AnyObject = msg_send![notification_center,
                addObserverForName: change_name,
                object: std::ptr::null::<AnyObject>(),
                queue: main_queue,
                usingBlock: &*frame_block
            ];
            let _: *mut AnyObject = msg_send![notification_center,
                addObserverForName: hide_name,
                object: std::ptr::null::<AnyObject>(),
                queue: main_queue,
                usingBlock: &*hide_block
            ];

            // Leak the blocks so they live for the app lifetime.
            std::mem::forget(frame_block);
            std::mem::forget(hide_block);
        });
    }

    /// The next of the stable, non-reused GPUI contact IDs.
    fn next_touch_id(&self) -> gpui::TouchId {
        let id = gpui::TouchId(self.next_touch_id.get());
        self.next_touch_id
            .set(id.0.checked_add(1).expect("touch ID exhausted"));
        id
    }

    /// Forward raw contacts to GPUI's gesture recognizer. It owns tap synthesis,
    /// long press, claimed control drags, pan scrolling, and scroll momentum.
    pub fn handle_touch(&self, touch: *mut AnyObject, event: *mut AnyObject) {
        let position = touch_location_in_view(touch, self.view);
        // UITouchTypeIndirectPointer: a mouse or trackpad button.
        let kind = touch_kind(touch);
        if kind == 3 {
            return self.handle_pointer(touch_phase(touch), position, event);
        }
        let phase = match touch_phase(touch) {
            UITouchPhase::Began => gpui::TouchPhase::Started,
            UITouchPhase::Moved => gpui::TouchPhase::Moved,
            UITouchPhase::Ended => gpui::TouchPhase::Ended,
            UITouchPhase::Cancelled => gpui::TouchPhase::Cancelled,
            UITouchPhase::Stationary => return,
        };
        let key = touch as usize;
        let id = if phase == gpui::TouchPhase::Started {
            self.hardware_auto_focused_at.set(None);
            // Finish the old input's composition before this contact can move
            // GPUI focus (including taps between two text fields).
            unsafe {
                let _: () = msg_send![self.text_input_view, unmarkText];
            }
            // UIKit may reuse UITouch addresses, so assign a fresh ID per contact.
            let id = self.next_touch_id();
            self.active_touches.borrow_mut().insert(key, id);
            id
        } else {
            let Some(id) = self.active_touches.borrow().get(&key).copied() else {
                return;
            };
            id
        };

        self.mouse_position.set(position);
        {
            with_callback(&self.input_callback, |callback| {
                let event = gpui::TouchEvent {
                    id,
                    phase,
                    position,
                    predicted_position: None,
                    force: None,
                    modifiers: self.modifiers.get(),
                    braking: false,
                };
                with_touch_time(touch, || { callback(PlatformInput::Touch(event)); });
            });
        }
        if matches!(phase, gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled) {
            self.active_touches.borrow_mut().remove(&key);
        }
    }

    /// A mouse or trackpad with a button down, or just released.
    fn handle_pointer(&self, phase: UITouchPhase, position: Point<Pixels>, event: *mut AnyObject) {
        if matches!(phase, UITouchPhase::Began) {
            self.hardware_auto_focused_at.set(None);
            // As a finger's contact: finish the old input's composition first.
            unsafe {
                let _: () = msg_send![self.text_input_view, unmarkText];
            }
        }
        let modifiers = self.modifiers.get();
        let events = {
            let mut pointer = self.pointer.borrow_mut();
            match phase {
                UITouchPhase::Cancelled => pointer.cancel(modifiers, Instant::now()),
                UITouchPhase::Ended => pointer.update(position, 0, modifiers, Instant::now()),
                _ => {
                    let buttons: isize = unsafe { msg_send![event, buttonMask] };
                    let buttons = if buttons == 0 { crate::mouse::LEFT } else { buttons as u32 };
                    pointer.update(position, buttons, modifiers, Instant::now())
                }
            }
        };
        self.send_pointer(position, events);
    }

    /// A pointer moving with no button down, or no longer reported.
    fn handle_hover(&self, position: Point<Pixels>, here: bool) {
        let modifiers = self.modifiers.get();
        let events = {
            let mut pointer = self.pointer.borrow_mut();
            if here && pointer.pressed() {
                // The press reports its own movement.
                return;
            } else if here {
                pointer.update(position, 0, modifiers, Instant::now())
            } else {
                pointer.leave(position, self.bounds.get().size, modifiers).into_iter().collect()
            }
        };
        self.send_pointer(position, events);
    }

    fn send_pointer(&self, position: Point<Pixels>, events: Vec<PlatformInput>) {
        self.mouse_position.set(position);
        for event in events {
            with_callback(&self.input_callback, |callback| { callback(event); });
        }
    }

    /// Query the safe area insets from the UIView.
    ///
    /// Returns `(top, bottom, left, right)` in logical points.
    /// These represent the areas occupied by system UI (status bar,
    /// home indicator, camera notch) that content should avoid.
    pub fn safe_area_insets(&self) -> (f32, f32, f32, f32) {
        if self.view.is_null() {
            return (0.0, 0.0, 0.0, 0.0);
        }
        unsafe {
            let insets: UIEdgeInsets = msg_send![self.view, safeAreaInsets];
            (
                insets.top as f32,
                insets.bottom as f32,
                insets.left as f32,
                insets.right as f32,
            )
        }
    }

    fn platform_insets(&self) -> gpui::WindowInsets {
        let (top, bottom, left, right) = self.safe_area_insets();
        // content_size already excludes the docked keyboard; its top is inside the bottom safe area.
        let bottom = (bottom - self.keyboard_overlap.get()).max(0.);
        if self.camera.get() > 0. || FILLS_SCREEN.load(std::sync::atomic::Ordering::Relaxed) {
            // The layout already keeps clear of what the system covers.
            return gpui::WindowInsets { camera: px(self.camera.get()), ..Default::default() };
        }
        gpui::WindowInsets {
            safe_area: gpui::Edges { top: px(top), bottom: px(bottom), left: px(left), right: px(right) },
            ..Default::default()
        }
    }

    /// Active input handler's kind, defaulting to `Terminal` so smart-text
    /// rewrites stay off when no GPUI text field has registered a handler yet.
    fn current_input_kind(&self) -> gpui::TextInputKind {
        self.input_kind.get()
    }

    /// Apply `UITextInputTraits` to `text_input_view`, reloading input views if
    /// the traits changed while the view is already first responder. Toggling
    /// `secureTextEntry` requires resigning and re-becoming first responder so
    /// UIKit switches to/from the secure password keyboard.
    fn apply_keyboard_traits(&self, traits: super::text_input::KeyboardTraits) {
        if self.text_input_view.is_null() {
            return;
        }
        let previous = self.keyboard_traits.get();
        if previous == Some(traits) {
            return;
        }
        let secure_changed = previous.map_or(traits.secure, |prev| prev.secure != traits.secure);
        unsafe {
            super::text_input::configure_keyboard_traits(self.text_input_view, traits);
            self.keyboard_traits.set(Some(traits));
            let is_first: Bool = msg_send![self.text_input_view, isFirstResponder];
            if is_first.as_bool() {
                if secure_changed {
                    let _: () = msg_send![
                        class!(NSObject),
                        cancelPreviousPerformRequestsWithTarget: self.text_input_view,
                        selector: sel!(gpuiRefreshSecureKeyboard),
                        object: ptr::null::<AnyObject>()
                    ];
                    let _: () = msg_send![self.text_input_view,
                        performSelector: sel!(gpuiRefreshSecureKeyboard),
                        withObject: ptr::null::<AnyObject>(),
                        afterDelay: 0.0_f64
                    ];
                } else {
                    let _: () = msg_send![self.text_input_view, reloadInputViews];
                }
            }
        }
    }

    /// A modal closed over a native form field with a deferred focus request.
    /// Repeat the request that still stands, through the usual checks: the
    /// soft keyboard GPUI asked for, or hardware-keyboard focus, which stamps
    /// its grace period. A keyboard dismissed under the modal stays down, and
    /// an unpresented window takes no focus.
    fn resume_form_focus(&self) {
        match form_resume(self.keyboard_requested.get()) {
            FormResume::Keyboard => self.show_keyboard_for_kind(self.current_input_kind()),
            FormResume::Hardware => { self.focus_form_ime_only(); }
        }
    }

    fn scratch_role(&self) -> ScratchRole {
        let field = unsafe { gpui_form_current(self.view) };
        let blocked = (!field.is_null()).then(|| {
            let blocked: Bool = unsafe { msg_send![field, blockEdits] };
            blocked.as_bool()
        });
        scratch_role(blocked)
    }

    fn cancel_responder_requests(&self) {
        unsafe {
            for target in [self.view, self.text_input_view, gpui_form_current(self.view)] {
                gpui_cancel_responder_requests(target);
            }
        }
    }

    /// Show the software keyboard configured for a GPUI [`gpui::TextInputKind`].
    pub fn show_keyboard_for_kind(&self, kind: gpui::TextInputKind) {
        self.hardware_auto_focused_at.set(None);
        if !self.is_presented() {
            return;
        }
        self.set_ime_only(false);
        self.cancel_responder_requests();
        let field = unsafe { gpui_form_current(self.view) };
        if !field.is_null() {
            unsafe {
                let _: () = msg_send![field, gpuiSetImeOnly: Bool::NO];
                let _: () = msg_send![field, performSelector: sel!(becomeFirstResponder), withObject: ptr::null::<AnyObject>(), afterDelay: 0.0_f64];
            }
            return;
        }
        if self.text_input_view.is_null() {
            log::error!("GPUI iOS: text_input_view is NULL!");
            return;
        }
        let traits = super::text_input::KeyboardTraits::for_kind(kind);
        self.apply_keyboard_traits(traits);
        unsafe {
            // Defer becomeFirstResponder to the next run-loop iteration to avoid
            // re-entering GPUI's event dispatch while an entity lease is active.
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(becomeFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
        }
    }

    /// Show the software keyboard with the specified keyboard type.
    ///
    /// The actual `becomeFirstResponder` call is deferred to the next run-loop
    /// iteration via `performSelector:withObject:afterDelay:` to avoid re-entering
    /// GPUI's event dispatch while an entity lease is active (UIKit's keyboard
    /// presentation can synchronously trigger layout callbacks).
    pub fn show_keyboard_with_type(&self, keyboard_type: crate::KeyboardType) {
        self.keyboard_requested.set(true);
        self.hardware_auto_focused_at.set(None);
        if !self.is_presented() {
            return;
        }
        self.set_ime_only(false);
        self.cancel_responder_requests();
        let field = unsafe { gpui_form_current(self.view) };
        if !field.is_null() {
            unsafe {
                let _: () = msg_send![field, gpuiSetImeOnly: Bool::NO];
                let _: () = msg_send![field, performSelector: sel!(becomeFirstResponder), withObject: ptr::null::<AnyObject>(), afterDelay: 0.0_f64];
            }
            return;
        }
        log::info!("GPUI iOS: Showing keyboard (type={:?})", keyboard_type);
        if self.text_input_view.is_null() {
            log::error!("GPUI iOS: text_input_view is NULL!");
            return;
        }
        use crate::KeyboardType;
        let kb_type: isize = match keyboard_type {
            KeyboardType::Default => 0,      // UIKeyboardTypeDefault
            KeyboardType::EmailAddress => 7, // UIKeyboardTypeEmailAddress
            KeyboardType::Phone => 5,        // UIKeyboardTypePhonePad
            KeyboardType::NumberPad => 4,    // UIKeyboardTypeNumberPad
            KeyboardType::URL => 3,          // UIKeyboardTypeURL
            KeyboardType::Decimal => 8,      // UIKeyboardTypeDecimalPad
        };
        let mut traits = super::text_input::KeyboardTraits::for_kind(self.current_input_kind());
        traits.keyboard_type = kb_type;
        self.apply_keyboard_traits(traits);
        unsafe {
            let _: () = msg_send![self.text_input_view,
                performSelector: sel!(becomeFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
        }
    }

    fn is_key_window(&self) -> bool {
        if self.view.is_null() {
            return false;
        }
        unsafe {
            // Per-window check; `UIApplication.keyWindow` spans scenes.
            let host_window: *mut AnyObject = msg_send![self.view, window];
            if host_window.is_null() {
                return false;
            }
            let is_key: bool = msg_send![host_window, isKeyWindow];
            is_key
        }
    }

    fn has_input_handler(&self) -> bool {
        // While `with_callback` temporarily takes the handler, a handler is active.
        self.input_handler.try_borrow().map_or(true, |h| h.is_some())
    }

    // Keep UIKit composing hardware keystrokes even before GCKeyboard
    // reports an attachment. A zero-height input view hides only the
    // software keyboard, leaving the terminal's UITextView in the chain.
    fn terminal_ime_only(&self) -> bool {
        self.text_input_focused.get() && self.has_input_handler()
            && !self.keyboard_requested.get() && !self.text_input_view.is_null()
            && self.current_input_kind() == gpui::TextInputKind::Terminal
            && self.scratch_role() == ScratchRole::Owner
    }

    fn set_ime_only(&self, hidden: bool) {
        unsafe {
            let view = self.text_input_view;
            if view.is_null() { return; }
            let current: *mut AnyObject = msg_send![view, inputView];
            if current.is_null() != hidden { return; }
            let input: *mut AnyObject = if hidden {
                msg_send![class!(UIView), new]
            } else { ptr::null_mut() };
            let _: () = msg_send![view, setInputView: input];
            if hidden { let _: () = msg_send![input, release]; }
            let first: Bool = msg_send![view, isFirstResponder];
            if first.as_bool() {
                let _: () = msg_send![view, performSelector: sel!(reloadInputViews),
                    withObject: ptr::null::<AnyObject>(), afterDelay: 0.0_f64];
            }
        }
    }

    fn can_auto_focus_for_hardware_keyboard(&self) -> bool {
        if self.terminal_ime_only() { return true; }
        crate::hardware_keys::should_auto_focus_text_input(
            self.text_input_focused.get(),
            self.has_input_handler(),
            super::presses::hardware_keyboard_connected(),
            self.keyboard_requested.get(),
            self.hardware_auto_focus_suppressed.get(),
        )
    }

    /// Give the shown form field the keyboard without raising the software
    /// keyboard, as the terminal's hidden editor does. Its input method then
    /// composes hardware keys; the Metal view would type raw jamo. Tapping the
    /// field or asking for the keyboard still raises it.
    fn focus_form_ime_only(&self) -> bool {
        let field = unsafe { gpui_form_current(self.view) };
        if field.is_null() { return false; }
        if !self.is_presented() || !self.text_input_focused.get() { return true; }
        unsafe {
            self.cancel_responder_requests();
            let _: () = msg_send![field, gpuiSetImeOnly: Bool::YES];
            let first: Bool = msg_send![field, isFirstResponder];
            if !first.as_bool() {
                let _: () = msg_send![field, performSelector: sel!(becomeFirstResponder),
                    withObject: ptr::null::<AnyObject>(), afterDelay: 0.0_f64];
            }
        }
        true
    }

    /// A raw key reached the Metal view while a form field has GPUI's focus.
    pub(super) fn take_typing_from_metal_view(&self) {
        self.focus_form_ime_only();
    }

    fn handle_keyboard_frame_change(&self, overlap: f32) -> bool {
        let auto_focused = self
            .hardware_auto_focused_at
            .get()
            .is_some_and(|at| at.elapsed() <= crate::hardware_keys::HARDWARE_AUTO_FOCUS_GRACE);
        if overlap <= crate::hardware_keys::SHORTCUT_BAR_MAX {
            self.hardware_auto_focused_at.set(None);
            return false;
        }
        if crate::hardware_keys::should_resign_unexpected_soft_keyboard(
            overlap,
            auto_focused,
            self.keyboard_requested.get(),
        ) {
            log::info!(
                "GPUI iOS: Hardware-keyboard auto-focus raised software keyboard (overlap={}); resigning to Metal view",
                overlap
            );
            self.hardware_auto_focused_at.set(None);
            self.hardware_auto_focus_suppressed.set(true);
            self.resign_text_input_to_metal_view();
            return true;
        }
        false
    }

    /// Keep the active text input as first responder while a hardware keyboard is
    /// connected (`GCKeyboard.coalescedKeyboard != nil`) and a GPUI text input
    /// has focus, so CJK/Hangul IME and Ctrl+Space input-source switching work
    /// without raising the soft keyboard on non-text screens (e.g. server list).
    fn focus_text_input_for_hardware_keyboard(&self) {
        if !self.can_auto_focus_for_hardware_keyboard() || !self.is_key_window() || !self.is_presented() {
            return;
        }
        unsafe {
            let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
            let app_state: isize = msg_send![app, applicationState];
            // UIApplicationStateActive == 0
            if app_state != 0 {
                return;
            }
            self.cancel_responder_requests();
            let field = gpui_form_current(self.view);
            if !field.is_null() {
                let is_first: Bool = msg_send![field, isFirstResponder];
                if !is_first.as_bool() { self.focus_form_ime_only(); }
                return;
            }
            if self.text_input_view.is_null() {
                return;
            }
            self.set_ime_only(self.terminal_ime_only());
            self.apply_keyboard_traits(super::text_input::KeyboardTraits::for_kind(
                self.current_input_kind(),
            ));
            let is_first: Bool = msg_send![self.text_input_view, isFirstResponder];
            if !is_first.as_bool() {
                self.hardware_auto_focused_at.set(Some(Instant::now()));
                let _: () = msg_send![self.text_input_view,
                    performSelector: sel!(becomeFirstResponder),
                    withObject: ptr::null::<AnyObject>(),
                    afterDelay: 0.0_f64
                ];
            }
        }
    }

    pub(super) fn recover_hardware_ime(&self) {
        if !self.text_input_focused.get() || self.text_input_view.is_null()
            || !self.is_presented() || !self.is_key_window()
        {
            return;
        }
        unsafe {
            let host: *mut AnyObject = msg_send![self.view, window];
            let root: *mut AnyObject = msg_send![host, rootViewController];
            if root.is_null() { return; }
            let modal: *mut AnyObject = msg_send![root, presentedViewController];
            let first: Bool = msg_send![self.text_input_view, isFirstResponder];
            let metal_first: Bool = msg_send![self.view, isFirstResponder];
            if crate::hardware_keys::should_recover_ime(
                first.as_bool(), !gpui_form_current(self.view).is_null(), metal_first.as_bool(), !modal.is_null(),
            ) {
                if !self.focus_form_ime_only() { self.focus_text_input_for_hardware_keyboard(); }
            }
        }
    }

    /// React to `GCKeyboardDidConnectNotification` / `Disconnect`.
    pub(super) fn on_hardware_keyboard_changed(&self, connected: bool) {
        self.hardware_auto_focus_suppressed.set(false);
        self.hardware_auto_focused_at.set(None);
        if connected {
            if self.can_auto_focus_for_hardware_keyboard() {
                self.cancel_responder_requests();
                self.focus_text_input_for_hardware_keyboard();
            }
        } else {
            super::presses::reset(self);
            if !self.keyboard_requested.get() {
                self.cancel_responder_requests();
                // The text view or native form field was only first responder
                // for the hardware keyboard; resign it so unplugging the
                // keyboard does not pop up the soft keyboard.
                unsafe {
                    let field = gpui_form_current(self.view);
                    let form_first = !field.is_null() && {
                        let is_first: Bool = msg_send![field, isFirstResponder];
                        is_first.as_bool()
                    };
                    let text_first = !self.text_input_view.is_null() && {
                        let is_first: Bool = msg_send![self.text_input_view, isFirstResponder];
                        is_first.as_bool()
                    };
                    let responder = match crate::hardware_keys::disconnect_resign_target(
                        false,
                        form_first,
                        text_first,
                    ) {
                        crate::hardware_keys::DisconnectResign::FormField => Some(field),
                        crate::hardware_keys::DisconnectResign::TextView => Some(self.text_input_view),
                        crate::hardware_keys::DisconnectResign::None => None,
                    };
                    if let Some(target) = responder {
                        let _: () = msg_send![target, unmarkText];
                        let _: () = msg_send![target,
                            performSelector: sel!(resignFirstResponder),
                            withObject: ptr::null::<AnyObject>(),
                            afterDelay: 0.0_f64
                        ];
                        self.focus_metal_view();
                    }
                }
            }
        }
    }

    /// Hide the software keyboard.
    ///
    /// Deferred to the next run-loop iteration (like `show_keyboard_with_type`)
    /// to avoid re-entering GPUI event dispatch. When a hardware keyboard is
    /// connected with a focused text input and no full software keyboard is
    /// visible, keep the text input as first responder so CJK/Hangul IME stays
    /// active while the soft keyboard remains hidden.
    pub fn hide_keyboard(&self) {
        self.keyboard_requested.set(false);
        self.hardware_auto_focused_at.set(None);
        log::info!("GPUI iOS: Hiding keyboard");
        if self.text_input_focused.get() && self.focus_form_ime_only() { return; }
        let keep_hardware_ime = crate::hardware_keys::should_keep_text_input_on_hide(
            self.text_input_focused.get(),
            self.has_input_handler(),
            super::presses::hardware_keyboard_connected(),
            self.hardware_auto_focus_suppressed.get(),
            self.keyboard_height.get(),
        );
        let keep_text_input = keep_hardware_ime || self.terminal_ime_only();
        if keep_text_input {
            self.cancel_responder_requests();
            let field = unsafe { gpui_form_current(self.view) };
            if crate::hardware_keys::should_commit_composition_on_hide(keep_text_input, !field.is_null())
                && !self.text_input_view.is_null()
            {
                unsafe {
                    let _: () = msg_send![
                        class!(NSObject),
                        cancelPreviousPerformRequestsWithTarget: self.text_input_view,
                        selector: sel!(gpuiRefreshSecureKeyboard),
                        object: ptr::null::<AnyObject>()
                    ];
                    let _: () = msg_send![
                        class!(NSObject),
                        cancelPreviousPerformRequestsWithTarget: self.text_input_view,
                        selector: sel!(unmarkText),
                        object: ptr::null::<AnyObject>()
                    ];
                    // Defer `unmarkText` to the next run-loop turn so hiding
                    // during a GPUI update never re-enters `EntityInputHandler`,
                    // while committing any open Hangul/CJK syllable and clearing
                    // GPUI's preedit.
                    let _: () = msg_send![
                        self.text_input_view,
                        performSelector: sel!(unmarkText),
                        withObject: ptr::null::<AnyObject>(),
                        afterDelay: 0.0_f64
                    ];
                }
            }
            self.focus_text_input_for_hardware_keyboard();
            return;
        }
        self.resign_text_input_to_metal_view();
    }

    /// Focus the Metal view so hardware keys reach GPUI (`presses.rs`) without
    /// activating UIKit's software keyboard.
    fn focus_metal_view(&self) {
        if !self.is_presented() {
            return;
        }
        unsafe {
            let _: () = msg_send![self.view,
                performSelector: sel!(becomeFirstResponder),
                withObject: ptr::null::<AnyObject>(),
                afterDelay: 0.0_f64
            ];
        }
    }

    /// Resign any native text input and return first responder to the Metal view.
    fn resign_text_input_to_metal_view(&self) {
        self.cancel_responder_requests();
        self.hardware_auto_focused_at.set(None);
        let field = unsafe { gpui_form_current(self.view) };
        if !field.is_null() {
            unsafe {
                let _: () = msg_send![field,
                    performSelector: sel!(resignFirstResponder),
                    withObject: ptr::null::<AnyObject>(),
                    afterDelay: 0.0_f64
                ];
            }
        }
        if !self.text_input_view.is_null() {
            unsafe {
                let _: () = msg_send![
                    class!(NSObject),
                    cancelPreviousPerformRequestsWithTarget: self.text_input_view,
                    selector: sel!(gpuiRefreshSecureKeyboard),
                    object: ptr::null::<AnyObject>()
                ];
                let _: () = msg_send![self.text_input_view, gpuiResetComposition];
                let _: () = msg_send![self.text_input_view,
                    performSelector: sel!(resignFirstResponder),
                    withObject: ptr::null::<AnyObject>(),
                    afterDelay: 0.0_f64
                ];
            }
        }
        self.focus_metal_view();
    }

    /// Take first responder for hardware keys: when a hardware keyboard is
    /// attached and a GPUI text input has focus, focus the text input so IME
    /// composition works; otherwise focus the Metal view so key events still
    /// reach GPUI (`presses.rs`) without raising the software keyboard.
    fn take_hardware_keys(&self) {
        if self.can_auto_focus_for_hardware_keyboard() {
            self.focus_text_input_for_hardware_keyboard();
            return;
        }
        self.focus_metal_view();
    }

    /// Flush and clear any active IME composition in `text_input_view` without
    /// re-entering GPUI's `PlatformInputHandler`, returning the committed text
    /// (if any) so the caller can insert it synchronously ahead of a key
    /// event.
    pub fn finish_composition(&self) -> Option<String> {
        if self.text_input_view.is_null() {
            return None;
        }
        unsafe {
            let marked: *mut AnyObject = msg_send![self.text_input_view, markedTextRange];
            #[allow(deprecated)]
            let was_marked = (*self.text_input_view)
                .get_ivar::<Bool>("gpui_marked_text")
                .as_bool();
            let text: *mut AnyObject = msg_send![self.text_input_view, text];
            let text_string = if text.is_null() {
                String::new()
            } else {
                let utf8: *const i8 = msg_send![text, UTF8String];
                if utf8.is_null() {
                    String::new()
                } else {
                    std::ffi::CStr::from_ptr(utf8)
                        .to_string_lossy()
                        .into_owned()
                }
            };
            let prev_sent = self.scratch_sent.take();
            let (_, text_string) = read_scratch(&text_string);
            let (_, unsent) = diff_sent_prefix(&prev_sent, &text_string);
            let unsent = unsent.to_owned();
            if marked.is_null() && !was_marked && unsent.is_empty() && prev_sent.is_empty() {
                return None;
            }
            let _: () = msg_send![self.text_input_view, gpuiResetComposition];
            (!unsent.is_empty()).then_some(unsent)
        }
    }

    /// Commit any active IME composition through UIKit's normal `unmarkText`
    /// path (forwarding to GPUI's `input_handler`). Must only be called outside
    /// an active GPUI update.
    pub fn commit_composition(&self) {
        if self.text_input_view.is_null() {
            return;
        }
        unsafe {
            let _: () = msg_send![self.text_input_view, unmarkText];
        }
    }

    /// Configure the active and inactive minimum frame intervals (`None` = native rate).
    pub fn set_frame_intervals(&self, active: Option<Duration>, inactive: Option<Duration>) {
        self.frame_interval.set(active.filter(|d| !d.is_zero()));
        self.inactive_frame_interval
            .set(inactive.filter(|d| !d.is_zero()));
        self.apply_display_link_frame_rate();
    }

    /// Associate the host's `CADisplayLink` so `preferredFrameRateRange` tracks
    /// active/inactive frame-interval limits automatically.
    pub fn set_display_link(&self, display_link: *mut AnyObject) {
        self.display_link.set(display_link);
        self.apply_display_link_frame_rate();
    }

    /// Maximum hardware refresh rate in Hz for the screen hosting this window.
    fn screen_max_fps(&self) -> Option<f32> {
        let screen = self.host_screen();
        if screen.is_null() {
            return None;
        }
        unsafe {
            let fps: isize = msg_send![screen, maximumFramesPerSecond];
            (fps > 0).then_some(fps as f32)
        }
    }

    /// Effective minimum frame interval for the current active/inactive state.
    pub fn effective_frame_interval(&self) -> Option<Duration> {
        ios_frame_pacing::effective_frame_interval(
            self.active.get(),
            self.frame_interval.get(),
            self.inactive_frame_interval.get(),
        )
    }

    /// Preferred frame rate in Hz for the host's `CADisplayLink`, clamped to
    /// the screen's hardware maximum refresh rate (`0.0` only when both the
    /// configured cap and hardware refresh rate are unknown).
    pub fn preferred_fps(&self) -> f32 {
        ios_frame_pacing::preferred_fps(self.effective_frame_interval(), self.screen_max_fps())
    }

    /// Whether a display-link tick with pending demand at `now` should be
    /// deferred to honor a cap slower than the screen's hardware refresh rate.
    pub(super) fn should_defer_frame(&self, now: Instant) -> bool {
        self.frame_pacer.should_defer(
            now,
            self.effective_frame_interval(),
            self.screen_max_fps(),
        )
    }

    /// Record that GPUI ran a non-idle frame at `now`.
    pub(super) fn note_frame_dispatched(&self, now: Instant) {
        self.frame_pacer.note_dispatched(
            now,
            self.effective_frame_interval(),
            self.screen_max_fps(),
        );
    }

    fn apply_display_link_frame_rate(&self) {
        let display_link = self.display_link.get();
        if display_link.is_null() {
            return;
        }
        let range = ios_frame_pacing::frame_rate_range(
            self.effective_frame_interval(),
            self.screen_max_fps(),
        );
        unsafe {
            #[repr(C)]
            #[derive(Clone, Copy, Debug)]
            struct ObjcCAFrameRateRange {
                minimum: f32,
                maximum: f32,
                preferred: f32,
            }
            unsafe impl Encode for ObjcCAFrameRateRange {
                const ENCODING: Encoding = Encoding::Struct(
                    "CAFrameRateRange",
                    &[Encoding::Float, Encoding::Float, Encoding::Float],
                );
            }
            let has_range: Bool =
                msg_send![display_link, respondsToSelector: sel!(setPreferredFrameRateRange:)];
            if has_range.as_bool() {
                let objc_range = ObjcCAFrameRateRange {
                    minimum: range.minimum,
                    maximum: range.maximum,
                    preferred: range.preferred,
                };
                let _: () = msg_send![display_link, setPreferredFrameRateRange: objc_range];
            } else {
                let _: () = msg_send![
                    display_link,
                    setPreferredFramesPerSecond: range.preferred.round() as isize
                ];
            }
        }
    }

    /// Handle text input from the software keyboard
    pub fn handle_text_input(&self, text: *mut AnyObject) {
        if text.is_null() {
            return;
        }

        unsafe {
            // Convert NSString to Rust String
            let utf8: *const i8 = msg_send![text, UTF8String];
            if utf8.is_null() {
                return;
            }

            let text_str = std::ffi::CStr::from_ptr(utf8)
                .to_string_lossy()
                .into_owned();

            log::info!("GPUI iOS: Text input: {:?}", text_str);

            // Try the global text input callback (for our TextInput components).
            // The text is captured in PENDING_TEXT regardless of whether we also
            // send key events below.
            let dispatched = crate::dispatch_text_input(&text_str);

            // Try the input handler (for GPUI's built-in text fields)
            if !dispatched {
                if with_callback(&self.input_handler, |handler| {
                    handler.replace_text_in_range(None, &text_str);
                }).is_some() { return; }
            }

            // Send key events through GPUI's input callback.
            // Even if dispatch_text_input captured the text, we still send key
            // events so GPUI triggers a re-render cycle (which runs
            // drain_pending_text and updates the UI).
            for c in text_str.chars() {
                let keystroke = gpui::Keystroke {
                    modifiers: Modifiers::default(),
                    key: c.to_string(),
                    key_char: Some(c.to_string()),
                };

                let event = PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke,
                    is_held: false,
                    prefer_character_input: true,
                });

                with_callback(&self.input_callback, |callback| {
                    callback(event);
                });
            }
        }
    }

    /// Handle the delete-backward action from the software keyboard.
    ///
    /// This is called by the `GPUITextInputView` when the user taps the
    /// backspace key.  We dispatch a special sentinel ("\x08") through the
    /// global text input callback so the active TextInput component can
    /// remove the last character.
    pub fn handle_delete_backward(&self) {
        log::info!("GPUI iOS: deleteBackward");

        // Try the global callback first (backspace = "\x08")
        crate::dispatch_text_input("\x08");

        // Always send paired Backspace KeyDown and KeyUp events through GPUI
        // so drain_pending_text runs and Kitty key-release tracking stays balanced.
        for event in crate::hardware_keys::delete_backward_events() {
            self.dispatch_input(event);
        }
    }

    /// A key event from an external keyboard (FFI hosts): its HID usage and
    /// `UIKeyModifierFlags`; the US layout names it.
    pub fn handle_key_event(&self, key_code: u32, modifier_flags: u32, is_key_down: bool) {
        self.set_capslock(crate::hardware_keys::caps_lock(modifier_flags));
        self.dispatch_key(key_code, modifier_flags, is_key_down);
    }

    fn dispatch_enter_key(&self) {
        self.dispatch_key(0x28, 0, true);
        self.dispatch_key(0x28, 0, false);
    }

    fn dispatch_key(&self, key_code: u32, modifier_flags: u32, is_key_down: bool) {
        let Some(mut keystroke) = crate::hardware_keys::keystroke(key_code, modifier_flags, None, None) else {
            return;
        };
        if keystroke.key == "enter" { keystroke.key_char = None; }
        self.dispatch_input(if is_key_down {
            let prefer_character_input = keystroke.key_char.is_some();
            PlatformInput::KeyDown(gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input })
        } else {
            PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke })
        });
    }

    /// UIKit will not insert a character after we take its hardware press.
    /// Give shortcuts and terminal key reporting the first chance to handle it.
    pub(super) fn hardware_key_down(&self, keystroke: gpui::Keystroke, is_held: bool) {
        let event = PlatformInput::KeyDown(gpui::KeyDownEvent {
            prefer_character_input: keystroke.key_char.is_some(),
            keystroke: keystroke.clone(),
            is_held,
        });
        let Some(result) = with_callback(&self.input_callback, |callback| callback(event)) else {
            return;
        };
        if let Some(text) = crate::hardware_keys::unhandled_text(&keystroke, &result) {
            with_callback(&self.input_handler, |handler| handler.replace_text_in_range(None, &text));
        }
    }

    /// Record the latest Caps Lock state observed from hardware keyboard flags.
    pub(super) fn set_capslock(&self, on: bool) {
        self.capslock.set(Capslock { on });
    }

    /// Hands GPUI one input event; a modifiers change is remembered for
    /// [`PlatformWindow::modifiers`] and [`PlatformWindow::capslock`].
    pub(super) fn dispatch_input(&self, event: PlatformInput) {
        if let PlatformInput::ModifiersChanged(changed) = &event {
            self.modifiers.set(changed.modifiers);
            self.capslock.set(changed.capslock);
        }
        {
            with_callback(&self.input_callback, |callback| {
                callback(event);
            });
        }
    }

    /// Notify the window of active status changes (foreground/background).
    ///
    /// This is called by the FFI layer when the app transitions between
    /// foreground and background states.
    pub fn notify_active_status_change(&self, is_active: bool) {
        if self.active.replace(is_active) == is_active {
            return;
        }
        log::info!("GPUI iOS: Window active status changed to: {}", is_active);
        if !is_active { super::presses::reset(self); }
        self.apply_display_link_frame_rate();
        if is_active && self.can_auto_focus_for_hardware_keyboard() {
            self.focus_text_input_for_hardware_keyboard();
        }

        with_callback(&self.active_status_callback, |callback| {
            callback(is_active);
        });
        with_callback(&self.visibility_callback, |callback| {
            callback(if is_active {
                WindowVisibility::Visible
            } else {
                WindowVisibility::Hidden
            });
        });
    }

    /// Handle a layout change (e.g. rotation, split-screen resize).
    ///
    /// Called from `viewDidLayoutSubviews` on the GPUIViewController.
    /// Queries the current UIView bounds, updates the stored bounds/scale,
    /// reconfigures the Metal layer + wgpu surface, and fires the resize callback.
    pub fn handle_layout_change(&self) {
        self.layout_in_safe_area();
        // A resized or moved window changes what the keyboard covers.
        self.refresh_keyboard_overlap();
        unsafe {
            let view_bounds: ObjcCGRect = msg_send![self.view, bounds];
            // A window between scenes has no screen: keep the last scale.
            let screen = self.host_screen();
            let scale: core_graphics::base::CGFloat = if screen.is_null() {
                self.scale_factor.get().into()
            } else {
                msg_send![screen, scale]
            };

            let new_w = view_bounds.width as f32;
            let new_h = view_bounds.height as f32;
            if new_w <= 0.0 || new_h <= 0.0 {
                return;
            }
            let new_scale = scale as f32;

            let old_bounds = self.bounds.get();
            let old_scale = self.scale_factor.get();

            let new_size = size(px(new_w), px(new_h));

            // Only process if something actually changed.
            if old_bounds.size == new_size && (old_scale - new_scale).abs() < 0.01 {
                return;
            }

            log::info!(
                "GPUI iOS: Layout changed — {:?} @{:.1}x → {:?} @{:.1}x",
                old_bounds.size,
                old_scale,
                new_size,
                new_scale,
            );

            // Update stored bounds (in logical pixels, matching GPUI convention).
            let new_bounds = Bounds {
                origin: Default::default(),
                size: new_size,
            };
            self.bounds.set(new_bounds);
            self.scale_factor.set(new_scale);

            // Update the Metal layer's contentsScale so the drawable has the
            // correct pixel dimensions.
            let layer: *mut AnyObject = msg_send![self.view, layer];
            let _: () = msg_send![layer, setContentsScale: scale];

            // Update the wgpu renderer's surface configuration only while live;
            // suspended/unconfigured surfaces pick up the new bounds on resume.
            if self.surface_lifecycle.can_configure_in_layout() {
                let pixel_w = (new_w * new_scale).round().max(1.0) as i32;
                let pixel_h = (new_h * new_scale).round().max(1.0) as i32;
                let mut guard = self.renderer.lock();
                if let Some(renderer) = guard.as_mut() {
                    renderer
                        .update_drawable_size(size(DevicePixels(pixel_w), DevicePixels(pixel_h)));
                }
            }

            // Re-apply frame rate cap in case the screen or display mode changed.
            self.apply_display_link_frame_rate();

            // GPUI re-layouts at the new usable size.
            self.schedule_resize();
        }
    }

    /// Frame the Metal view to the container's safe area, like Android's
    /// content rect: GPUI's viewport starts below the status bar and ends
    /// above the home indicator. UIKit then maps touches, text input and
    /// accessibility frames into it. Embedded views keep their host's layout.
    fn layout_in_safe_area(&self) {
        if self.container.is_null() {
            return;
        }
        unsafe {
            let bounds: ObjcCGRect = msg_send![self.container, bounds];
            let insets: UIEdgeInsets = msg_send![self.container, safeAreaInsets];
            self.fill_screen_beside_clock(insets);
            let (frame, camera) = if FILLS_SCREEN.load(std::sync::atomic::Ordering::Relaxed) {
                full_screen_frame(bounds, camera_frame(self.container, bounds))
            } else {
                (safe_frame(bounds, insets), 0.0)
            };
            if (self.camera.replace(camera as f32) - camera as f32).abs() >= 0.5 {
                self.schedule_resize();
            }
            let _: () = msg_send![self.view, setFrame: frame];
            let gap = (bounds.y + bounds.height.max(0.0)) - (frame.y + frame.height);
            let gap = if gap.is_finite() { gap.max(0.0) as f32 } else { 0.0 };
            if (self.bottom_gap.replace(gap) - gap).abs() >= 0.5 {
                // The keyboard's overlap with the view changed with the gap.
                self.schedule_resize();
            }
        }
    }

    /// iPhone Duo puts its clock in a column beside the app, over the full
    /// height. Hide the clock there, so that the app gets the width.
    fn fill_screen_beside_clock(&self, insets: UIEdgeInsets) {
        use std::sync::atomic::Ordering::Relaxed;
        unsafe {
            let responds: bool = msg_send![self.container, respondsToSelector: sel!(reservedRegionsOfKind:)];
            if !responds || !has_side_column(insets) || FILLS_SCREEN.swap(true, Relaxed) {
                return;
            }
            for window in super::ffi::windows() {
                let _: () = msg_send![window.view_controller, setNeedsStatusBarAppearanceUpdate];
                let _: () = msg_send![window.view_controller, setNeedsUpdateOfHomeIndicatorAutoHidden];
            }
        }
    }

    /// Tell GPUI the usable size changed, on the next main-queue turn or
    /// display-link tick, whichever comes first.
    ///
    /// UIKit reports layout and keyboard changes synchronously, sometimes
    /// inside a GPUI update: opening a window hides the keyboard inside
    /// `cx.open_window`. GPUI's re-entrancy guard drops a resize sent then.
    fn schedule_resize(&self) {
        if !self.resize_pending.replace(true) {
            super::dispatcher::dispatch_after_main(Duration::ZERO, self.key(), deliver_resize_on_main);
        }
    }

    /// Send a scheduled resize with the current size and scale.
    pub(super) fn deliver_resize(&self) {
        if !self.resize_pending.replace(false) {
            return;
        }
        let (usable, scale) = (self.content_size(), self.scale_factor.get());
        with_callback(&self.resize_callback, |callback| callback(usable, scale));
    }

    /// Whether this window is the top of the stack (see [`super::ffi::present_top`]).
    fn is_presented(&self) -> bool {
        super::ffi::is_top(self)
    }

    /// Present the next drawables with the Core Animation transaction so
    /// the first drawable is queued while the old window still covers it.
    /// wgpu reads the layer's flag when it acquires each drawable.
    pub(super) fn present_with_transaction(&self, synchronized: bool) {
        if self.view.is_null() {
            return;
        }
        unsafe {
            let layer: *mut AnyObject = msg_send![self.view, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setPresentsWithTransaction: synchronized];
            }
        }
    }

    /// The outgoing window stays visible but inert over the normal-level
    /// destination while its first Metal drawable is pending.
    pub(super) fn hold_drawable(&self, hold: bool) {
        if self.window.is_null() {
            return;
        }
        if hold {
            self.cancel_responder_requests();
        }
        unsafe {
            let level: f64 = if hold { 1.0 } else { 0.0 };
            let _: () = msg_send![self.window, setUserInteractionEnabled: !hold];
            let _: () = msg_send![self.window, setWindowLevel: level];
        }
    }

    /// Show this window as the top of the stack, or hide it under a newer
    /// one. A hidden window drops its queued focus requests: they would make
    /// it key again, in front of the top window, which it does not draw.
    pub(super) fn set_presented(&self, presented: bool) {
        if !presented {
            self.cancel_responder_requests();
            unsafe {
                let _: () = msg_send![
                    class!(NSObject),
                    cancelPreviousPerformRequestsWithTarget: self.text_input_view,
                    selector: sel!(gpuiRefreshSecureKeyboard),
                    object: ptr::null::<AnyObject>()
                ];
            }
        }
        if !self.window.is_null() {
            unsafe {
                let hidden = !presented;
                let _: () = msg_send![self.window, setHidden: hidden];
                if presented {
                    let is_key: bool = msg_send![self.window, isKeyWindow];
                    if !is_key {
                        let _: () = msg_send![self.window, makeKeyAndVisible];
                    }
                }
            }
        }
        if presented {
            // The host's display link moves here on its next tick; draw afresh.
            self.gpu_repaint.set(true);
            self.frame_demand.wake();
        }
    }
}

impl HasWindowHandle for IosPlatformWindow {
    fn window_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
    {
        let view = NonNull::new(self.view as *mut c_void)
            .ok_or(raw_window_handle::HandleError::Unavailable)?;
        let handle = UiKitWindowHandle::new(view);
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(handle.into()) })
    }
}

impl HasDisplayHandle for IosPlatformWindow {
    fn display_handle(
        &self,
    ) -> std::result::Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError>
    {
        let handle = UiKitDisplayHandle::new();
        Ok(unsafe { raw_window_handle::DisplayHandle::borrow_raw(handle.into()) })
    }
}

impl PlatformWindow for IosPlatformWindow {
    fn on_display_changed(&self, _: Box<dyn FnMut() + 'static>) {
        // No-op: display configuration changes are managed by iOS.
    }

    fn insets(&self) -> gpui::WindowInsets { self.platform_insets() }

    fn on_insets_changed(&self, callback: Box<dyn FnMut(gpui::WindowInsets)>) {
        *self.insets_callback.borrow_mut() = Some(callback);
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    fn is_maximized(&self) -> bool {
        true // iOS windows are always "maximized"
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Fullscreen(self.bounds.get())
    }

    fn content_size(&self) -> Size<Pixels> { self.0.content_size() }

    fn resize(&mut self, _size: Size<Pixels>) {
        // iOS windows cannot be resized programmatically
    }

    fn scale_factor(&self) -> f32 {
        self.scale_factor.get()
    }

    /// `Input.vibrate_handheld(25)`: a medium Taptic impact.
    fn haptic(&self, kind: gpui::Haptic) {
        let style: isize = match kind {
            // UIImpactFeedbackStyleMedium
            gpui::Haptic::LongPress => 1,
        };
        unsafe {
            let generator: *mut AnyObject = msg_send![class!(UIImpactFeedbackGenerator), alloc];
            let generator: *mut AnyObject = msg_send![generator, initWithStyle: style];
            if generator.is_null() {
                return;
            }
            let _: () = msg_send![generator, impactOccurred];
            let _: () = msg_send![generator, release];
        }
    }

    /// The clear colour behind the drawable: the Metal view (and its
    /// window) show it where a rotation or keyboard resize has not been
    /// drawn yet, instead of black.
    fn set_safe_area_color(&self, color: gpui::Rgba) {
        let (r, g, b, a) = (color.r as f64, color.g as f64, color.b as f64, color.a as f64);
        unsafe {
            let fill: *mut AnyObject =
                msg_send![class!(UIColor), colorWithRed: r, green: g, blue: b, alpha: a];
            if fill.is_null() {
                return;
            }
            let _: () = msg_send![self.view, setBackgroundColor: fill];
            if !self.window.is_null() {
                let _: () = msg_send![self.window, setBackgroundColor: fill];
            }
        }
    }

    fn appearance(&self) -> WindowAppearance {
        unsafe {
            let trait_collection: *mut AnyObject = msg_send![self.view, traitCollection];
            let style: i64 = msg_send![trait_collection, userInterfaceStyle];
            match style {
                2 => WindowAppearance::Dark,
                _ => WindowAppearance::Light,
            }
        }
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        let screen = self.0.host_screen();
        Some(Rc::new(if screen.is_null() {
            IosDisplay::primary()
        } else {
            IosDisplay::from_screen(screen)
        }))
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.mouse_position.get()
    }

    fn modifiers(&self) -> Modifiers {
        self.modifiers.get()
    }

    fn capslock(&self) -> Capslock {
        self.capslock.get()
    }

    fn set_native_text_field(&mut self, field: Option<gpui::NativeTextField>) {
        unsafe {
            let mounted = gpui_form_current(self.view);
            let same = |id: &str| {
                !mounted.is_null() && {
                    let known: *mut AnyObject = msg_send![mounted, accessibilityIdentifier];
                    let same: Bool = msg_send![super::util::nsstring(id), isEqualToString: known];
                    same.as_bool()
                }
            };
            let clipped = field.as_ref().is_some_and(|f| f.bounds.is_empty());
            let field = field.filter(|f| keeps_form_field(clipped, same(&f.id)));
            let Some(field) = field else {
                let had_field = !gpui_form_current(self.view).is_null();
                if gpui_form_remove(self.view).as_bool() || (had_field && self.terminal_ime_only()) {
                    self.take_hardware_keys();
                }
                return;
            };
            let b = field.bounds;
            let frame = ObjcCGRect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64,
                f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
            let kind = match field.kind {
                gpui::TextInputKind::Password => 1,
                gpui::TextInputKind::Address => 2,
                gpui::TextInputKind::Number => 3,
                _ => 0,
            };
            let frame: ObjcCGRect = if clipped { msg_send![mounted, frame] } else { frame };
            let fresh = !same(&field.id);
            let mut scratch_ime_only = false;
            if !self.text_input_view.is_null() {
                let scratch_first: Bool = msg_send![self.text_input_view, isFirstResponder];
                let input_view: *mut AnyObject = msg_send![self.text_input_view, inputView];
                scratch_ime_only = scratch_first.as_bool() && !input_view.is_null();
                if resets_scratch_on_mount(fresh, scratch_first.as_bool()) {
                    let _: () = msg_send![self.text_input_view, gpuiResetComposition];
                }
            }
            let metal_first: Bool = msg_send![self.view, isFirstResponder];
            let resume = gpui_form_update(self.view, self.text_input_view, self.key().cast_const(), super::util::nsstring(&field.id),
                frame, super::util::nsstring(&field.text), super::util::nsstring(&field.placeholder), field.selection.start, field.selection.end,
                kind, Bool::new(field.masked), Bool::new(self.keyboard_requested.get() && self.is_presented()),
                Bool::new(field.covered || field.pointer_covered || clipped), Bool::new(field.covered));
            if resume.as_bool() {
                self.resume_form_focus();
            } else {
                if mounts_ime_only(fresh, scratch_ime_only, metal_first.as_bool(), self.keyboard_requested.get()) {
                    self.focus_form_ime_only();
                }
            }
        }
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        let kind = input_handler.text_input_kind();
        self.input_kind.set(kind);
        *self.input_handler.borrow_mut() = Some(input_handler);
        if !self.text_input_view.is_null() {
            let is_first: Bool = unsafe { msg_send![self.text_input_view, isFirstResponder] };
            if is_first.as_bool() || self.keyboard_requested.get() {
                self.apply_keyboard_traits(super::text_input::KeyboardTraits::for_kind(kind));
            }
        }
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.input_kind.set(gpui::TextInputKind::Terminal);
        self.input_handler.borrow_mut().take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<futures::channel::oneshot::Receiver<usize>> {
        // UIKit permits at most one cancel action and requires a visible presenter.
        // Let GPUI present its own prompt when a native alert cannot represent it.
        if answers.is_empty() || answers.iter().filter(|button| button.is_cancel()).count() > 1 {
            return None;
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        let sender = Rc::new(Cell::new(Some(tx)));
        unsafe {
            let host: *mut AnyObject = msg_send![self.view_controller, viewIfLoaded];
            if host.is_null() { return None; }
            let window: *mut AnyObject = msg_send![host, window];
            let presented: *mut AnyObject = msg_send![self.view_controller, presentedViewController];
            if window.is_null() || !presented.is_null() { return None; }

            let title_str = crate::ios::util::nsstring(msg);
            let message_str = crate::ios::util::nsstring(detail.unwrap_or(""));
            let alert_style: i64 = 1; // UIAlertControllerStyleAlert
            let alert: *mut AnyObject = msg_send![
                class!(UIAlertController),
                alertControllerWithTitle: title_str,
                message: message_str,
                preferredStyle: alert_style
            ];

            // Add buttons
            for (index, button) in answers.iter().enumerate() {
                let button_title = crate::ios::util::nsstring(button.label().as_str());

                let action_style: i64 = if button.is_cancel() { 1 } else { 0 }; // UIAlertActionStyleCancel or Default

                let sender = Rc::clone(&sender);
                let handler = block2::RcBlock::new(move |_action: *mut AnyObject| {
                    if let Some(tx) = sender.take() {
                        let _ = tx.send(index);
                    }
                });
                let action: *mut AnyObject = msg_send![
                    class!(UIAlertAction),
                    actionWithTitle: button_title,
                    style: action_style,
                    handler: &*handler
                ];

                let _: () = msg_send![alert, addAction: action];
            }

            // Present the alert
            let _: () = msg_send![
                self.view_controller,
                presentViewController: alert,
                animated: true,
                completion: ptr::null::<AnyObject>()
            ];
        }

        Some(rx)
    }

    fn activate(&self) {
        // The host draws only the top window, so raising one reorders the stack.
        super::ffi::raise_window(&self.0);
    }

    fn is_active(&self) -> bool {
        // GPUI seeds its activation cache from this value. Keep it in sync
        // with notify_active_status_change even while UIKit transfers focus.
        self.active.get()
    }

    fn visibility(&self) -> WindowVisibility {
        if self.is_active() {
            WindowVisibility::Visible
        } else {
            WindowVisibility::Hidden
        }
    }

    fn is_hovered(&self) -> bool {
        // Hover isn't really applicable on iOS
        false
    }

    fn set_title(&mut self, _title: &str) {
        // iOS apps don't have window titles
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {
        // Could adjust view background color
    }

    fn minimize(&self) {
        // iOS apps cannot be minimized
    }

    fn zoom(&self) {
        // iOS apps cannot be zoomed
    }

    fn toggle_fullscreen(&self) {
        // iOS apps are always fullscreen
    }

    fn is_fullscreen(&self) -> bool {
        true
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        *self.request_frame_callback.borrow_mut() = Some(callback);
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        // Weak: GPUI stores the waker in the window's invalidator for the
        // window's lifetime, and this window is boxed inside that window.
        let demand = Rc::downgrade(&self.frame_demand);
        Some(Rc::new(move || {
            if let Some(demand) = demand.upgrade() {
                demand.wake();
            }
        }))
    }

    fn schedule_frame(&self) {
        self.frame_demand.wake();
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        *self.input_callback.borrow_mut() = Some(callback);
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.active_status_callback.borrow_mut() = Some(callback);
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        *self.visibility_callback.borrow_mut() = Some(callback);
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        *self.hover_status_callback.borrow_mut() = Some(callback);
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        *self.resize_callback.borrow_mut() = Some(callback);
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        *self.moved_callback.borrow_mut() = Some(callback);
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        *self.should_close_callback.borrow_mut() = Some(callback);
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        *self.hit_test_callback.borrow_mut() = Some(callback);
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        *self.close_callback.borrow_mut() = Some(callback);
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        *self.appearance_changed_callback.borrow_mut() = Some(callback);
    }

    fn draw(&self, scene: &Scene) {
        let now = Instant::now();
        let unusable = self
            .renderer
            .lock()
            .as_ref()
            .is_none_or(|renderer| renderer.device_lost() || !renderer.is_configured());
        match self.surface_lifecycle.before_draw(now, unusable) {
            DrawAction::Skip | DrawAction::BackoffWait => return,
            DrawAction::RestoreAndDraw => match self.ensure_surface_ready(now) {
                RestoreOutcome::SurfaceReplaced => {}
                RestoreOutcome::DeviceRecovered => {
                    // Atlas was reset; ask GPUI to paint a fresh scene on the next tick.
                    self.gpu_repaint.set(true);
                    self.frame_demand.wake();
                    return;
                }
                RestoreOutcome::Failed => return,
            },
            DrawAction::Draw => {}
        }

        let (presented, unusable_after_draw, needs_redraw, retry) = {
            let mut guard = self.renderer.lock();
            if let Some(renderer) = guard.as_mut() {
                let presented = renderer.draw_with_retry(scene);
                let unusable = renderer.device_lost() || !renderer.is_configured();
                (presented, unusable, renderer.needs_redraw(), renderer.redraw_deadline())
            } else {
                log::trace!("GPUI iOS: draw called but no renderer available");
                return;
            }
        };

        if presented {
            crate::record_presentation();
            self.drew_in_tick.set(true);
        }

        let action = self.surface_lifecycle.on_draw_result(
            presented, unusable_after_draw, needs_redraw, retry,
        );
        self.finish_draw(action, now);
    }

    /// Graffitty: renders a filtered layer on this window's wgpu renderer,
    /// as Android's (fly-away pieces, the dock stretch, the depth blur).
    fn filter_layer(
        &self,
        scene: &Scene,
        extent: Option<[u64; 2]>,
        filter: &mut gpui::LayerFilter<'_>,
    ) -> Option<gpui::LayerTexture> {
        if self.surface_lifecycle.is_suspended() {
            return None;
        }
        self.renderer.lock().as_mut()?.filter_layer(scene, extent, filter)
    }

    fn filter_cached_layer(
        &self,
        source: &gpui::LayerTexture,
        filter: &mut gpui::LayerFilter<'_>,
    ) -> Option<gpui::LayerTexture> {
        if self.surface_lifecycle.is_suspended() {
            return None;
        }
        self.renderer.lock().as_mut()?.filter_cached_layer(source, filter)
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        let guard = self.renderer.lock();
        if let Some(renderer) = guard.as_ref() {
            renderer.sprite_atlas().clone()
        } else {
            // Fallback: return a dummy atlas so GPUI doesn't panic before
            // the renderer is initialised.
            Arc::new(FallbackAtlas::new())
        }
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        let guard = self.renderer.lock();
        guard
            .as_ref()
            .map(|r| r.supports_dual_source_blending())
            .unwrap_or(false)
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        let guard = self.renderer.lock();
        guard.as_ref().map(|r| r.gpu_specs())?
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {
        // iOS handles IME positioning automatically
    }

    fn a11y_init(&self, callbacks: gpui::A11yCallbacks) {
        self.a11y.borrow_mut().init(callbacks, self.view);
    }

    fn a11y_tree_update(&self, update: gpui::accesskit::TreeUpdate) {
        let scale = self.scale_factor.get() as f64;
        let change = self.a11y.try_borrow_mut().ok().and_then(|mut a11y| a11y.update(update, self.view, scale));
        if let Some(change) = change { change.announce(); }
    }

    fn text_input_state_changed(&self, change: gpui::TextInputStateChange) {
        match change {
            gpui::TextInputStateChange::FocusGained => {
                self.text_input_focused.set(true);
                if self.can_auto_focus_for_hardware_keyboard() {
                    self.focus_text_input_for_hardware_keyboard();
                }
            }
            gpui::TextInputStateChange::FocusLost => {
                self.text_input_focused.set(false);
                self.keyboard_requested.set(false);
                self.resign_text_input_to_metal_view();
            }
            _ => {}
        }
    }

    fn set_soft_keyboard_visible(&self, visible: bool) {
        self.keyboard_requested.set(visible);
        if visible {
            self.show_keyboard_for_kind(self.current_input_kind());
        } else {
            self.hide_keyboard();
        }
    }

    fn is_soft_keyboard_visible(&self) -> bool {
        self.keyboard_height.get() > 0.0 || self.keyboard_requested.get()
    }

}

// ── Fallback atlas ────────────────────────────────────────────────────────────

/// A minimal fallback `PlatformAtlas` used until a real Blade/Metal renderer is
/// wired up.  It records tiles in memory but does not upload texture data to the
/// GPU — just enough to satisfy GPUI's atlas queries without panicking.
struct FallbackAtlas {
    state: Mutex<FallbackAtlasState>,
}

struct FallbackAtlasState {
    next_id: u32,
    tiles: HashMap<AtlasKey, AtlasTile>,
}

impl FallbackAtlas {
    fn new() -> Self {
        Self {
            state: Mutex::new(FallbackAtlasState {
                next_id: 1,
                tiles: HashMap::new(),
            }),
        }
    }
}

impl PlatformAtlas for FallbackAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> anyhow::Result<
            Option<(Size<DevicePixels>, std::borrow::Cow<'a, [u8]>)>,
        >,
    ) -> anyhow::Result<Option<AtlasTile>> {
        let mut state = self.state.lock();

        if let Some(tile) = state.tiles.get(&key) {
            return Ok(Some(tile.clone()));
        }

        let data = build()?;
        if let Some((size, _pixels)) = data {
            let id = state.next_id;
            state.next_id += 1;

            let tile = AtlasTile {
                texture_id: AtlasTextureId {
                    index: 0,
                    kind: AtlasTextureKind::Monochrome,
                },
                tile_id: TileId(id),
                padding: 0,
                bounds: Bounds {
                    origin: point(DevicePixels(0), DevicePixels(0)),
                    size,
                },
            };

            state.tiles.insert(key, tile.clone());
            Ok(Some(tile))
        } else {
            Ok(None)
        }
    }

    fn remove(&self, key: &AtlasKey) {
        self.state.lock().tiles.remove(key);
    }
}

/// Invisible padding kept before scratch's caret. Holding the software
/// Backspace repeats only while UIKit sees text before the caret, and
/// scratch is otherwise empty between compositions, so a held key deleted
/// once. Padding is never forwarded.
const SCRATCH_PAD: char = '\u{200B}';
const SCRATCH_PADDING: usize = 8;

/// Scratch's document for `content`: the padding, then `content`.
fn padded_scratch(content: &str) -> String {
    let mut text: String = std::iter::repeat_n(SCRATCH_PAD, SCRATCH_PADDING).collect();
    text.push_str(content);
    text
}

/// Splits scratch's document into the padding characters UIKit deleted, each
/// one Backspace, and the text the input method wrote. An empty document was
/// reset, not erased.
fn read_scratch(native: &str) -> (usize, String) {
    let left = native.chars().filter(|&c| c == SCRATCH_PAD).count();
    let erased = if native.is_empty() { 0 } else { SCRATCH_PADDING.saturating_sub(left) };
    (erased, native.chars().filter(|&c| c != SCRATCH_PAD).collect())
}

/// A UTF-16 offset in scratch's document, measured in its content instead.
fn unpadded_offset(native: &str, offset: usize) -> usize {
    let mut units = 0;
    let mut pads = 0;
    for c in native.chars() {
        if units >= offset {
            break;
        }
        units += c.len_utf16();
        if c == SCRATCH_PAD {
            pads += 1;
        }
    }
    offset.saturating_sub(pads)
}

/// Converts a UTF-16 code-unit offset in `s` into a valid UTF-8 byte boundary.
fn utf16_to_byte_offset(s: &str, utf16_offset: usize) -> usize {
    let mut units = 0;
    for (byte_idx, ch) in s.char_indices() {
        if units >= utf16_offset {
            return byte_idx;
        }
        units += ch.len_utf16();
    }
    s.len()
}

/// Splits scratch's document at UIKit's `markedTextRange` into the unmarked
/// prefix before the mark, the marked slice itself (both without padding), and
/// the selection range relative to the marked slice.
fn split_marked_scratch(
    native: &str,
    marked_start: usize,
    marked_end: usize,
    sel_start: usize,
    sel_len: usize,
) -> (String, String, Option<std::ops::Range<usize>>) {
    let start_byte = utf16_to_byte_offset(native, marked_start);
    let end_byte = utf16_to_byte_offset(native, marked_end).max(start_byte);
    let unmarked_prefix: String = native[..start_byte].chars().filter(|&c| c != SCRATCH_PAD).collect();
    let marked_text: String = native[start_byte..end_byte].chars().filter(|&c| c != SCRATCH_PAD).collect();
    let unpadded_mark_start = unpadded_offset(native, marked_start);
    let unpadded_sel_start = unpadded_offset(native, sel_start);
    let unpadded_sel_end = unpadded_offset(native, sel_start.saturating_add(sel_len));
    let selected = if unpadded_sel_start >= unpadded_mark_start && unpadded_sel_end >= unpadded_sel_start {
        let rel_start = unpadded_sel_start - unpadded_mark_start;
        let rel_end = unpadded_sel_end - unpadded_mark_start;
        super::text_input::ObjcNSRange { location: rel_start, length: rel_end - rel_start }
            .within_utf16(&marked_text)
    } else {
        None
    };
    (unmarked_prefix, marked_text, selected)
}

/// Diffs `current` against text already forwarded while a mark stayed active:
/// returns `(backspaces_for_erased_sent, unsent_suffix)`.
fn diff_sent_prefix<'a>(sent: &str, current: &'a str) -> (usize, &'a str) {
    let mut common = 0;
    for (a, b) in sent.chars().zip(current.chars()) {
        if a != b {
            break;
        }
        common += a.len_utf8();
    }
    let backspaces = sent[common..].chars().count();
    (backspaces, &current[common..])
}

/// Clears active marked text before dispatching Backspace events so
/// `Desktop::key` does not defer Backspace to the IME and drop the deletion.
fn clear_marked_before_delete(
    has_marked: bool,
    backspaces: usize,
    clear_marked: impl FnOnce(),
    mut delete_backward: impl FnMut(),
) {
    if backspaces == 0 {
        return;
    }
    if has_marked {
        clear_marked();
    }
    for _ in 0..backspaces {
        delete_backward();
    }
}

/// Whether `c` is a Hangul jamo or precomposed syllable that iOS's Korean
/// keyboard may rewrite in place without setting `markedTextRange`.
fn is_hangul(c: char) -> bool {
    matches!(
        c,
        '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{AC00}'..='\u{D7AF}'
    )
}

/// A Cheonjiin dot can join the preceding consonant on the next keystroke.
fn is_cheonjiin_stroke(c: char) -> bool {
    matches!(c, '\u{318D}' | '\u{119E}' | '\u{11A2}' | '\u{00B7}' | '\u{2025}')
}

/// Keep the open Hangul syllable and its vowel strokes editable together.
/// Sending ㄹ from ㄹㆍ too soon leaves ㄹ러 when the keyboard replaces both.
fn split_trailing_hangul(text: &str, finishing: bool) -> (&str, Option<&str>) {
    if finishing {
        return (text, None);
    }
    let mut start = text.len();
    let mut scalars = text.char_indices().rev().peekable();
    while let Some((idx, _)) = scalars.next_if(|(_, ch)| is_cheonjiin_stroke(*ch)) {
        start = idx;
    }
    match scalars.next() {
        Some((idx, ch)) if is_hangul(ch) => {
            // A second tap can turn 만ㅅ into 많. Once the vowel starts
            // (e.g. ㄹㆍ), only the new syllable can still change.
            let bare = start == text.len() && matches!(ch, 'ㄱ'..='ㅎ' | 'ᄀ'..='ᄒ');
            start = match scalars.next() {
                Some((previous, '가'..='힣')) if bare => previous,
                _ => idx,
            };
        }
        _ if text[start..].starts_with(is_hangul) => {}
        // Send ordinary punctuation outside Korean input immediately.
        _ => return (text, None),
    }
    (&text[..start], Some(&text[start..]))
}

/// UIKit's `UIEdgeInsets { top, left, bottom, right }` (CGFloat fields).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct UIEdgeInsets {
    top: f64,
    left: f64,
    bottom: f64,
    right: f64,
}

unsafe impl Encode for UIEdgeInsets {
    const ENCODING: Encoding = Encoding::Struct(
        "UIEdgeInsets",
        &[Encoding::Double, Encoding::Double, Encoding::Double, Encoding::Double],
    );
}

unsafe impl RefEncode for UIEdgeInsets {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

/// The part of `bounds` inside `insets`. Negative or non-finite insets count
/// as zero, and insets larger than `bounds` leave an empty rectangle, never a
/// negative size.
fn safe_frame(bounds: ObjcCGRect, insets: UIEdgeInsets) -> ObjcCGRect {
    let inset = |value: f64| if value.is_finite() { value.max(0.0) } else { 0.0 };
    let width = if bounds.width.is_finite() { bounds.width.max(0.0) } else { 0.0 };
    let height = if bounds.height.is_finite() { bounds.height.max(0.0) } else { 0.0 };
    let left = inset(insets.left).min(width);
    let right = inset(insets.right).min(width - left);
    let top = inset(insets.top).min(height);
    let bottom = inset(insets.bottom).min(height - top);
    ObjcCGRect::new(bounds.x + left, bounds.y + top, width - left - right, height - top - bottom)
}

/// Whether iOS keeps a column on one side for the clock and the app's bars:
/// iPhone Duo insets only that side, a phone on its side both.
fn has_side_column(insets: UIEdgeInsets) -> bool {
    insets.right - insets.left.max(0.0) >= 40.0
}

/// Set for the process once a window shows such a column: every window then
/// hides the clock and the home indicator, and fills the screen.
static FILLS_SCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A top bar of this height (the tab bar) ends beside the camera.
const TOP_BAR: f64 = 42.0;

/// The whole screen, down to a small margin for its round corners. A `camera`
/// in the top right corner lowers the top just enough that a top bar beside
/// it clears it. Returns the frame and the width the bar gives up.
fn full_screen_frame(bounds: ObjcCGRect, camera: Option<ObjcCGRect>) -> (ObjcCGRect, f64) {
    const MARGIN: f64 = 8.0;
    let (top, beside) = camera.map_or((0.0, 0.0), |c| {
        ((c.y + c.height + MARGIN / 2.0 - TOP_BAR).max(0.0), (bounds.width - c.x + MARGIN).max(0.0))
    });
    (safe_frame(bounds, UIEdgeInsets { top, left: 0.0, bottom: MARGIN, right: 0.0 }), beside)
}

/// The camera in the top right corner of `view`, if the screen has one there.
/// The regions also list the clock's column, which touches the top edge.
unsafe fn camera_frame(view: *mut AnyObject, bounds: ObjcCGRect) -> Option<ObjcCGRect> {
    unsafe {
        let kind: *mut AnyObject = msg_send![class!(UIViewReservedRegionKind), occlusionRegionKind];
        let regions: *mut AnyObject = msg_send![view, reservedRegionsOfKind: kind];
        let count: usize = msg_send![regions, count];
        (0..count).find_map(|index| {
            let region: *mut AnyObject = msg_send![regions, objectAtIndex: index];
            let frame: ObjcCGRect = msg_send![region, frame];
            (frame.y > 0.0 && frame.y < 100.0 && frame.x > bounds.width / 2.0).then_some(frame)
        })
    }
}

/// GPUI's usable height: the view's height minus the part of a docked
/// keyboard (`keyboard` points tall, measured from the screen bottom) that
/// reaches above the view's bottom edge, `bottom_gap` points above the screen
/// bottom. At least 1 pt.
fn usable_height(view_height: f32, keyboard: f32, bottom_gap: f32) -> f32 {
    let covered = (keyboard.max(0.0) - bottom_gap.max(0.0)).max(0.0);
    (view_height - covered).max(1.0)
}

/// Compute the bottom viewport inset (in logical points) for a UIKit keyboard
/// end frame. Undocked/floating iPad keyboards return `0.0` so the viewport is
/// not shrunk above empty space.
fn keyboard_bottom_inset(frame: ObjcCGRect, screen_bounds: ObjcCGRect) -> f32 {
    if frame.width <= 0.0
        || frame.height <= 0.0
        || screen_bounds.width <= 0.0
        || screen_bounds.height <= 0.0
    {
        return 0.0;
    }
    let docked = frame.width >= screen_bounds.width * 0.9
        && (frame.y + frame.height) >= screen_bounds.height - 2.0;
    if !docked {
        return 0.0;
    }
    (screen_bounds.height - frame.y).clamp(0.0, frame.height) as f32
}

/// Points of `view` (in the keyboard's screen coordinates) covered by a
/// docked keyboard end `frame`, from the view's bottom edge up. Floating and
/// undocked keyboards cover nothing, like [`keyboard_bottom_inset`].
fn keyboard_view_overlap(frame: ObjcCGRect, screen_bounds: ObjcCGRect, view: ObjcCGRect) -> f32 {
    if keyboard_bottom_inset(frame, screen_bounds) <= 0.0 || !(view.width > 0.0 && view.height > 0.0) {
        return 0.0;
    }
    if frame.x >= view.x + view.width || view.x >= frame.x + frame.width {
        return 0.0;
    }
    let covered = (view.y + view.height) - frame.y;
    if covered.is_finite() { covered.clamp(0.0, view.height) as f32 } else { 0.0 }
}

fn step_pinch_delta(last: &Cell<Option<f32>>, phase: gpui::TouchPhase, scale: f32) -> Option<f32> {
    match phase {
        gpui::TouchPhase::Started => {
            if !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            last.set(Some(scale));
            Some(0.0)
        }
        gpui::TouchPhase::Moved => {
            if !scale.is_finite() || scale <= 0.0 {
                return None;
            }
            let prev = last.get()?.max(1e-4);
            last.set(Some(scale));
            Some((scale / prev).clamp(0.2, 5.0).ln())
        }
        gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => last.take().map(|_| 0.0),
        // UIKit's pinch recognizer reports no wheel or inertia phases.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    /// Holding the software Backspace keeps deleting: scratch keeps padding
    /// before its caret, so UIKit never sees an empty document. Padding is
    /// never forwarded, and padding UIKit deletes itself counts as Backspace.
    #[test]
    fn a_held_backspace_keeps_deleting_past_an_empty_scratch() {
        use super::{SCRATCH_PADDING, padded_scratch, read_scratch, unpadded_offset};
        let idle = padded_scratch("");
        assert_eq!(idle.chars().count(), SCRATCH_PADDING, "an idle scratch still has text before its caret");
        assert_eq!(read_scratch(&idle), (0, String::new()), "the padding itself is never typed");
        let syllable = padded_scratch("한");
        assert_eq!(read_scratch(&syllable), (0, "한".to_owned()));
        assert_eq!(unpadded_offset(&syllable, syllable.encode_utf16().count()), 1, "the caret after 한");
        assert_eq!(unpadded_offset(&syllable, SCRATCH_PADDING), 0, "the start of the content");
        let word = idle.chars().skip(3).collect::<String>();
        assert_eq!(read_scratch(&word), (3, String::new()), "three deleted padding characters are three Backspaces");
        assert_eq!(read_scratch(""), (0, String::new()), "an emptied view was reset, not erased");
        let moved = format!("{}a{}", &idle[..3 * '\u{200B}'.len_utf8()], &idle[3 * '\u{200B}'.len_utf8()..]);
        assert_eq!(read_scratch(&moved), (0, "a".to_owned()), "text typed inside the padding still arrives");
    }

    /// r93: under a toast the hidden field stays the keyboard owner, so
    /// typing, open Hangul and Return never pass through scratch.
    #[test]
    fn a_toast_keeps_the_field_as_its_keyboard_owner() {
        use super::{FormFocusStep, form_focus_now, form_focus_step};
        assert!(form_focus_now(false, false), "a field under a toast takes focus");
        assert!(form_focus_now(false, true), "and keeps it");
        assert_eq!(form_focus_step(true, false, true), FormFocusStep::Focus, "a new field under a toast focuses at once");
        assert_eq!(form_focus_step(false, false, false), FormFocusStep::Stay, "the toast leaving moves nothing");
        assert_eq!(form_focus_step(true, false, false), FormFocusStep::Stay, "no request, no keyboard");
    }

    /// r64 F4, r68 C1/H1/H2: a modal keeps the keyboard from rising over it.
    /// A deferred request resumes through Rust when it closes; a dismissed
    /// soft keyboard stays down and hardware focus keeps its checks.
    #[test]
    fn a_modal_defers_focus_until_it_closes() {
        use super::{FormFocusStep, FormResume, form_focus_now, form_focus_step, form_resume};
        assert!(!form_focus_now(true, false), "a blocked field refuses focus");
        assert!(form_focus_now(true, true), "a modal over a focused field keeps its keyboard");
        assert_eq!(form_focus_step(true, true, true), FormFocusStep::Stay, "a new field under a modal waits");
        assert_eq!(form_focus_step(false, true, true), FormFocusStep::Stay, "still blocked");
        assert_eq!(form_focus_step(false, false, true), FormFocusStep::Resume, "the modal closed");
        assert_eq!(form_resume(true), FormResume::Keyboard);
        assert_eq!(form_resume(false), FormResume::Hardware, "dismissed: hardware focus or nothing");
        // form_field.m reads the step as its raw value.
        assert_eq!([FormFocusStep::Stay as u8, FormFocusStep::Resume as u8, FormFocusStep::Focus as u8], [0, 1, 2]);
    }

    /// r93 §1: scratch composes only for its own input. Once a field is
    /// mounted, leaving scratch discards what it holds, so nothing reaches the
    /// field or later the terminal; under a modal its keys edit nothing.
    #[test]
    fn scratch_composes_only_for_its_own_input() {
        use super::{ScratchRole, scratch_role};
        assert_eq!(scratch_role(None), ScratchRole::Owner);
        assert_eq!(scratch_role(Some(false)), ScratchRole::HandingOver);
        assert_eq!(scratch_role(Some(true)), ScratchRole::Blocked);
    }

    /// r104 §2: the terminal's open syllable never reaches a field mounted
    /// while scratch still has the keyboard.
    #[test]
    fn a_field_mounted_over_scratch_never_receives_the_terminals_syllable() {
        use super::{resets_scratch_on_mount, split_trailing_hangul};
        // Scratch holds the terminal's open syllable when a field mounts.
        let mut scratch = String::from("한");
        if resets_scratch_on_mount(true, true) {
            scratch.clear();
        }
        // A touch or hardware key before the handoff commits what scratch
        // holds (`unmarkText`, finishing): nothing.
        assert_eq!(split_trailing_hangul(&scratch, true), ("", None));
        // A jamo typed before the field takes the keyboard reaches the field
        // alone, not as "한" plus a new syllable.
        scratch.push('ㄱ');
        assert_eq!(split_trailing_hangul(&scratch, false), ("", Some("ㄱ")));

        assert!(!resets_scratch_on_mount(false, true), "typing for the mounted field keeps composing");
        assert!(!resets_scratch_on_mount(true, false), "scratch without the keyboard holds nothing");
    }

    #[test]
    fn marked_scratch_commits_unmarked_prefix_separately_from_marked_range() {
        use super::{SCRATCH_PADDING, diff_sent_prefix, padded_scratch, split_marked_scratch};
        // Hardware Korean 2-Set commits "한" then marks "ㄱ", or switches to Pinyin "ni".
        let hangul_then_mark = padded_scratch("한ㄱ");
        let (prefix, marked, sel) = split_marked_scratch(
            &hangul_then_mark,
            SCRATCH_PADDING + 1,
            SCRATCH_PADDING + 2,
            SCRATCH_PADDING + 2,
            0,
        );
        assert_eq!(prefix, "한");
        assert_eq!(marked, "ㄱ");
        assert_eq!(sel, Some(1..1));
        assert_eq!(diff_sent_prefix("", &prefix), (0, "한"));
        // Subsequent marked update while "한" stays in scratch does not recommit "한".
        let next_mark = padded_scratch("한그");
        let (prefix2, marked2, sel2) = split_marked_scratch(
            &next_mark,
            SCRATCH_PADDING + 1,
            SCRATCH_PADDING + 2,
            SCRATCH_PADDING + 2,
            0,
        );
        assert_eq!(prefix2, "한");
        assert_eq!(marked2, "그");
        assert_eq!(sel2, Some(1..1));
        assert_eq!(diff_sent_prefix("한", &prefix2), (0, ""));
        // Switching to Pinyin after held Hangul isolates "ni" and its selection.
        let pinyin = padded_scratch("한ni");
        let (prefix3, marked3, sel3) = split_marked_scratch(
            &pinyin,
            SCRATCH_PADDING + 1,
            SCRATCH_PADDING + 3,
            SCRATCH_PADDING + 2,
            1,
        );
        assert_eq!(prefix3, "한");
        assert_eq!(marked3, "ni");
        assert_eq!(sel3, Some(1..2));
        // Unmarking after "한" was sent yields only the newly committed syllable or empty on cancel.
        assert_eq!(diff_sent_prefix("한", "한글"), (0, "글"));
        assert_eq!(diff_sent_prefix("한", "한"), (0, ""));
        assert_eq!(diff_sent_prefix("한", ""), (1, ""));
    }

    #[test]
    fn marked_composition_clears_before_backspace_delivery() {
        use super::clear_marked_before_delete;
        let mut events = Vec::new();
        clear_marked_before_delete(true, 2, || events.push("clear"), || events.push("del"));
        assert_eq!(events, vec!["clear", "del", "del"]);

        events.clear();
        clear_marked_before_delete(false, 2, || events.push("clear"), || events.push("del"));
        assert_eq!(events, vec!["del", "del"]);

        events.clear();
        clear_marked_before_delete(true, 0, || events.push("clear"), || events.push("del"));
        assert!(events.is_empty());
    }

    #[test]
    fn a_mounted_form_field_stays_while_its_own_keyboard_hides_it() {
        assert!(super::keeps_form_field(true, true), "removing it closes the keyboard");
        assert!(!super::keeps_form_field(true, false), "nothing to show yet");
        for mounted in [false, true] {
            assert!(super::keeps_form_field(false, mounted));
        }
    }

    #[test]
    fn terminal_ime_only_scratch_does_not_pop_soft_keyboard_for_new_form_field() {
        use super::{mounts_ime_only, scratch_transfers_focus};
        // Only an actual keyboard-owning scratch (inputView == nil) transfers focus directly.
        assert!(scratch_transfers_focus(true, false));
        assert!(!scratch_transfers_focus(true, true));
        assert!(!scratch_transfers_focus(false, false));
        // A new field takes the keyboard from the terminal or the Metal view,
        // where Korean would arrive as raw jamo.
        assert!(mounts_ime_only(true, true, false, false));
        assert!(mounts_ime_only(true, false, true, false));
        // Field updates and keyboard requests leave focus to gpui_form_update.
        assert!(!mounts_ime_only(false, true, true, false));
        assert!(!mounts_ime_only(true, true, true, true));
        // Another control keeps the keyboard.
        assert!(!mounts_ime_only(true, false, false, false));
    }

    use super::{
        decode_status_bar_style, encode_status_bar_style, is_hangul, keyboard_bottom_inset,
        keyboard_view_overlap, safe_frame, split_trailing_hangul, step_pinch_delta, usable_height, ObjcCGRect,
        UIEdgeInsets, UI_STATUS_BAR_STYLE_DEFAULT,
    };

    #[test]
    fn status_bar_style_defaults_to_ui_default_and_maps_light_and_dark() {
        assert_eq!(decode_status_bar_style(UI_STATUS_BAR_STYLE_DEFAULT), 0);
        assert_eq!(
            decode_status_bar_style(encode_status_bar_style(
                crate::StatusBarContentStyle::Light
            )),
            1
        );
        assert_eq!(
            decode_status_bar_style(encode_status_bar_style(crate::StatusBarContentStyle::Dark)),
            3
        );
    }

    #[test]
    fn step_pinch_delta_tracks_incremental_log_scale() {
        let last = Cell::new(None);
        assert_eq!(step_pinch_delta(&last, gpui::TouchPhase::Moved, 1.5), None);
        assert_eq!(
            step_pinch_delta(&last, gpui::TouchPhase::Started, 1.0),
            Some(0.0)
        );
        let d1 = step_pinch_delta(&last, gpui::TouchPhase::Moved, 1.25).unwrap();
        assert!((d1.exp() - 1.25).abs() < 1e-5);
        let d2 = step_pinch_delta(&last, gpui::TouchPhase::Moved, 1.5).unwrap();
        assert!((d2.exp() - 1.2).abs() < 1e-5);
        assert_eq!(
            step_pinch_delta(&last, gpui::TouchPhase::Ended, 1.5),
            Some(0.0)
        );
        assert_eq!(last.get(), None);
    }

    #[test]
    fn split_trailing_hangul_holds_the_editable_suffix() {
        assert!(is_hangul('ㅎ'));
        assert!(is_hangul('한'));
        assert!(is_hangul('\u{1100}'));
        assert!(!is_hangul('a'));
        assert!(!is_hangul(' '));
        assert!(!is_hangul('日'));

        assert_eq!(split_trailing_hangul("ㅎ", false), ("", Some("ㅎ")));
        assert_eq!(split_trailing_hangul("한", false), ("", Some("한")));
        assert_eq!(split_trailing_hangul("한ㄱ", false), ("", Some("한ㄱ")));
        assert_eq!(split_trailing_hangul("한글 ", false), ("한글 ", None));
        assert_eq!(split_trailing_hangul("한", true), ("한", None));
        assert_eq!(split_trailing_hangul("abc", false), ("abc", None));
        assert_eq!(split_trailing_hangul("", false), ("", None));
    }

    #[test]
    fn cheonjiin_strokes_stay_with_the_jamo_they_join() {
        assert_eq!(split_trailing_hangul("ㄹㆍ", false), ("", Some("ㄹㆍ")));
        assert_eq!(split_trailing_hangul("가ㄹㆍ", false), ("가", Some("ㄹㆍ")));
        assert_eq!(split_trailing_hangul("갈ㆍㆍ", false), ("", Some("갈ㆍㆍ")));
        assert_eq!(split_trailing_hangul("ㄹ\u{119E}", false), ("", Some("ㄹ\u{119E}")));
        assert_eq!(split_trailing_hangul("ㄹ·", false), ("", Some("ㄹ·")));
        assert_eq!(split_trailing_hangul("ㄹ‥", false), ("", Some("ㄹ‥")));
        assert_eq!(split_trailing_hangul("ㆍ", false), ("", Some("ㆍ")));
        assert_eq!(split_trailing_hangul("a·", false), ("a·", None));
        assert_eq!(split_trailing_hangul("‥", false), ("‥", None));
        assert_eq!(split_trailing_hangul("ㄹㆍ", true), ("ㄹㆍ", None));
        assert_eq!(split_trailing_hangul("ㄹㆍ ", false), ("ㄹㆍ ", None));
    }

    /// Cheonjiin `러` is ㄹ, ㆍ, ㅣ: the keyboard shows `ㄹ`, then `ㄹㆍ`, then
    /// replaces both with `러`. Its rewrite reaches only what the scratch view
    /// still holds, so a consonant committed early stays in the terminal.
    #[test]
    fn a_cheonjiin_vowel_rewrite_never_doubles_its_consonant() {
        // (characters the keyboard replaces before the caret, new text)
        let type_keys = |steps: &[(usize, &str)]| {
            let (mut scratch, mut sent) = (String::new(), String::new());
            for &(replace, insert) in steps {
                let keep = scratch.chars().count().saturating_sub(replace);
                scratch = scratch.chars().take(keep).chain(insert.chars()).collect();
                let (prefix, held) = split_trailing_hangul(&scratch, false);
                sent.push_str(prefix);
                scratch = held.unwrap_or_default().to_owned();
            }
            sent + split_trailing_hangul(&scratch, true).0
        };
        assert_eq!(type_keys(&[(0, "만"), (0, "ㅅ"), (2, "많")]), "많");
        assert_eq!(type_keys(&[(0, "ㄹ"), (1, "ㄹㆍ"), (2, "러")]), "러");
        assert_eq!(type_keys(&[(0, "ㄹ"), (1, "ㄹㆍ"), (2, "로"), (0, " ")]), "로 ");
        // 갈, ㆍ, ㅣ: the final ㄹ moves into the new syllable.
        assert_eq!(type_keys(&[(0, "갈"), (1, "갈ㆍ"), (2, "가러")]), "가러");
        assert_eq!(type_keys(&[(0, "ㄹ"), (1, "ㄹㆍ"), (2, "ㄹㆍㆍ"), (3, "려")]), "려");
    }

    #[test]
    fn keyboard_bottom_inset_ignores_floating_and_undocked_ipad_keyboards() {
        let screen = ObjcCGRect::new(0.0, 0.0, 1024.0, 768.0);
        // Docked full-width keyboard at bottom edge.
        let docked = ObjcCGRect::new(0.0, 448.0, 1024.0, 320.0);
        assert_eq!(keyboard_bottom_inset(docked, screen), 320.0);
        // Hidden/offscreen keyboard frame below screen bottom.
        let hidden = ObjcCGRect::new(0.0, 768.0, 1024.0, 320.0);
        assert_eq!(keyboard_bottom_inset(hidden, screen), 0.0);
        // Floating iPad keyboard (narrower than screen).
        let floating = ObjcCGRect::new(600.0, 400.0, 320.0, 260.0);
        assert_eq!(keyboard_bottom_inset(floating, screen), 0.0);
        // Undocked full-width iPad keyboard raised above the bottom edge.
        let undocked = ObjcCGRect::new(0.0, 200.0, 1024.0, 320.0);
        assert_eq!(keyboard_bottom_inset(undocked, screen), 0.0);
    }

    fn insets(top: f64, left: f64, bottom: f64, right: f64) -> UIEdgeInsets {
        UIEdgeInsets { top, left, bottom, right }
    }

    fn rect(r: ObjcCGRect) -> [f64; 4] {
        [r.x, r.y, r.width, r.height]
    }

    #[test]
    fn only_an_inset_on_one_side_is_a_column_for_the_clock() {
        assert!(super::has_side_column(insets(0.0, 0.0, 34.0, 84.0)));
        assert!(!super::has_side_column(insets(0.0, 59.0, 21.0, 59.0)));
        assert!(!super::has_side_column(insets(59.0, 0.0, 34.0, 0.0)));
    }

    #[test]
    fn the_screen_is_filled_beside_and_below_the_camera() {
        // iPhone Duo, folded: a 37 pt camera in the corner. The 42 pt bar ends beside it.
        let camera = ObjcCGRect::new(400.0, 29.0, 37.0, 37.0);
        let (frame, beside) = super::full_screen_frame(ObjcCGRect::new(0.0, 0.0, 466.0, 678.0), Some(camera));
        assert_eq!(rect(frame), [0.0, 28.0, 466.0, 642.0]);
        assert!(frame.y + super::TOP_BAR > 66.0 && beside == 74.0);
        // Open: no camera.
        let (frame, beside) = super::full_screen_frame(ObjcCGRect::new(0.0, 0.0, 951.0, 669.0), None);
        assert_eq!((rect(frame), beside), ([0.0, 0.0, 951.0, 661.0], 0.0));
    }

    #[test]
    fn safe_frame_excludes_status_bar_home_indicator_and_side_insets() {
        // iPad Pro 11" portrait: status bar on top, home indicator below.
        let portrait = ObjcCGRect::new(0.0, 0.0, 834.0, 1210.0);
        assert_eq!(rect(safe_frame(portrait, insets(24.0, 0.0, 20.0, 0.0))), [0.0, 24.0, 834.0, 1166.0]);
        // Landscape phone: the notch and home indicator move to the sides.
        let landscape = ObjcCGRect::new(0.0, 0.0, 852.0, 393.0);
        assert_eq!(rect(safe_frame(landscape, insets(0.0, 59.0, 21.0, 59.0))), [59.0, 0.0, 734.0, 372.0]);
        // No safe area (external display, embedded-like layout): unchanged.
        assert_eq!(rect(safe_frame(portrait, UIEdgeInsets::default())), rect(portrait));
    }

    #[test]
    fn safe_frame_never_produces_negative_sizes() {
        let small = ObjcCGRect::new(0.0, 0.0, 100.0, 50.0);
        let oversized = safe_frame(small, insets(40.0, 80.0, 40.0, 80.0));
        assert_eq!(rect(oversized), [80.0, 40.0, 0.0, 0.0]);
        let negative = safe_frame(small, insets(-10.0, -5.0, -1.0, -3.0));
        assert_eq!(rect(negative), rect(small));
        let nan = safe_frame(small, insets(f64::NAN, f64::INFINITY, f64::NAN, f64::NEG_INFINITY));
        assert_eq!(rect(nan), rect(small));
        let empty = safe_frame(ObjcCGRect::new(0.0, 0.0, -20.0, f64::NAN), insets(10.0, 10.0, 10.0, 10.0));
        assert!(empty.width >= 0.0 && empty.height >= 0.0);
    }

    #[test]
    fn keyboard_overlap_excludes_bottom_safe_inset() {
        // Safe-area view 1166 pt tall, 20 pt above the screen bottom; a docked
        // 340 pt keyboard covers the gap first, then 320 pt of the view.
        assert_eq!(usable_height(1166.0, 340.0, 20.0), 846.0);
        // No keyboard, or one within the gap: the whole view.
        assert_eq!(usable_height(1166.0, 0.0, 20.0), 1166.0);
        assert_eq!(usable_height(1166.0, 12.0, 20.0), 1166.0);
        // Hardware keyboard shortcut bar (55 pt) keeps its small overlap.
        assert_eq!(usable_height(1166.0, 55.0, 20.0), 1131.0);
        // Embedded views have no gap: the keyboard height as before.
        assert_eq!(usable_height(1210.0, 340.0, 0.0), 870.0);
    }

    #[test]
    fn keyboard_covers_only_the_part_of_the_window_below_its_top() {
        // iPad 13" landscape, 400 pt docked keyboard.
        let screen = ObjcCGRect::new(0.0, 0.0, 1366.0, 1024.0);
        let keyboard = ObjcCGRect::new(0.0, 624.0, 1366.0, 400.0);
        // Full-screen safe-area view ending 20 pt above the screen bottom:
        // the same as the screen-based height minus the gap.
        let full = ObjcCGRect::new(0.0, 24.0, 1366.0, 980.0);
        assert_eq!(keyboard_view_overlap(keyboard, screen, full), 380.0);
        assert_eq!(usable_height(980.0, 400.0, 20.0), 980.0 - 380.0);
        // Split View, right half: full height, so the same overlap.
        let split = ObjcCGRect::new(683.0, 24.0, 683.0, 980.0);
        assert_eq!(keyboard_view_overlap(keyboard, screen, split), 380.0);
        // Stage Manager window ending 56 pt below the keyboard top.
        let stage = ObjcCGRect::new(100.0, 80.0, 700.0, 600.0);
        assert_eq!(keyboard_view_overlap(keyboard, screen, stage), 56.0);
        // Stage Manager window entirely above the keyboard.
        let above = ObjcCGRect::new(100.0, 40.0, 700.0, 500.0);
        assert_eq!(keyboard_view_overlap(keyboard, screen, above), 0.0);
        // Embedded view filling the screen: the keyboard height as before.
        assert_eq!(keyboard_view_overlap(keyboard, screen, screen), 400.0);
        // Never more than the view.
        let short = ObjcCGRect::new(0.0, 900.0, 400.0, 100.0);
        assert_eq!(keyboard_view_overlap(keyboard, screen, short), 100.0);
    }

    #[test]
    fn shortcut_bar_stays_detected_when_a_window_clears_it() {
        let screen = ObjcCGRect::new(0.0, 0.0, 1366.0, 1024.0);
        let bar = ObjcCGRect::new(0.0, 969.0, 1366.0, 55.0);
        // Detection reads the keyboard's own height...
        let height = keyboard_bottom_inset(bar, screen);
        assert_eq!(height, 55.0);
        assert!(height <= crate::hardware_keys::SHORTCUT_BAR_MAX);
        // ...while layout reads the view: a Stage Manager window above it
        // keeps its full height, a full-screen view loses 35 pt above the gap.
        let stage = ObjcCGRect::new(100.0, 80.0, 700.0, 600.0);
        assert_eq!(keyboard_view_overlap(bar, screen, stage), 0.0);
        let full = ObjcCGRect::new(0.0, 24.0, 1366.0, 980.0);
        assert_eq!(keyboard_view_overlap(bar, screen, full), 35.0);
    }

    #[test]
    fn floating_hidden_and_degenerate_keyboards_cover_no_window() {
        let screen = ObjcCGRect::new(0.0, 0.0, 1024.0, 768.0);
        let view = ObjcCGRect::new(0.0, 0.0, 1024.0, 768.0);
        for keyboard in [
            ObjcCGRect::new(600.0, 400.0, 320.0, 260.0), // floating
            ObjcCGRect::new(0.0, 200.0, 1024.0, 320.0),  // undocked
            ObjcCGRect::new(0.0, 768.0, 1024.0, 320.0),  // hidden below the screen
            ObjcCGRect::new(0.0, 448.0, 0.0, 320.0),
        ] {
            assert_eq!(keyboard_view_overlap(keyboard, screen, view), 0.0, "{keyboard:?}");
        }
        let docked = ObjcCGRect::new(0.0, 448.0, 1024.0, 320.0);
        for view in [ObjcCGRect::new(0.0, 0.0, 0.0, 768.0), ObjcCGRect::new(0.0, f64::NAN, 1024.0, 768.0)] {
            assert_eq!(keyboard_view_overlap(docked, screen, view), 0.0);
        }
        // A view beside the keyboard's horizontal span.
        assert_eq!(keyboard_view_overlap(docked, screen, ObjcCGRect::new(1100.0, 0.0, 300.0, 768.0)), 0.0);
    }

    #[test]
    fn keyboard_overlap_never_produces_negative_heights() {
        assert_eq!(usable_height(300.0, 900.0, 20.0), 1.0);
        assert_eq!(usable_height(0.0, 0.0, 0.0), 1.0);
        assert_eq!(usable_height(500.0, -40.0, 20.0), 500.0);
        assert_eq!(usable_height(500.0, 100.0, -30.0), 400.0);
        assert_eq!(usable_height(500.0, f32::NAN, 20.0), 500.0);
    }
}
