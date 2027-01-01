//! Hand Gestures' camera on macOS: AVFoundation, in `hand_camera_macos.mm`.

use super::{Device, Shared};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Arc;

unsafe extern "C" {
    fn graffitty_gpui_hand_camera_devices(list: *mut c_void);
    fn graffitty_gpui_hand_camera_open(context: *const c_void, device: *const c_char) -> *mut c_void;
    fn graffitty_gpui_hand_camera_close(handle: *mut c_void);
}

/// A running capture session, and the `Arc<Shared>` reference it borrows.
pub(super) struct Handle {
    camera: *mut c_void,
    context: *const Shared,
}

// SAFETY: the session is only closed through the handle, from any one thread.
unsafe impl Send for Handle {}

pub(super) fn devices() -> Vec<Device> {
    let mut list = Vec::<Device>::new();
    // SAFETY: the list outlives the call, which adds to it on this thread only.
    unsafe { graffitty_gpui_hand_camera_devices((&raw mut list).cast()) };
    list
}

/// Called during [`devices`] with each camera.
#[unsafe(no_mangle)]
extern "C" fn graffitty_gpui_hand_camera_device(list: *mut c_void, id: *const c_char, name: *const c_char) {
    if list.is_null() || id.is_null() || name.is_null() {
        return;
    }
    // SAFETY: `list` is the vector `devices` lent for this call, and both
    // strings are NUL-terminated for its length.
    let (list, id, name) = unsafe { (&mut *list.cast::<Vec<Device>>(), CStr::from_ptr(id), CStr::from_ptr(name)) };
    list.push(Device { id: id.to_string_lossy().into_owned(), name: name.to_string_lossy().into_owned() });
}

pub(super) fn open(shared: &Arc<Shared>, device: Option<&str>) -> Option<Handle> {
    let device = device.and_then(|id| CString::new(id).ok());
    let context = Arc::into_raw(shared.clone());
    // SAFETY: `context` stays valid until `close` releases it, and the id is
    // copied during the call.
    let camera = unsafe {
        graffitty_gpui_hand_camera_open(context.cast(), device.as_ref().map_or(std::ptr::null(), |id| id.as_ptr()))
    };
    if camera.is_null() {
        // SAFETY: the native side kept nothing, so this reference is still ours.
        unsafe { drop(Arc::from_raw(context)) };
        return None;
    }
    Some(Handle { camera, context })
}

pub(super) fn close(handle: Handle) {
    // SAFETY: `camera` came from `graffitty_gpui_hand_camera_open` and is
    // closed once. After close returns no callback reads the context, so the
    // reference `open` lent it can be released.
    unsafe {
        graffitty_gpui_hand_camera_close(handle.camera);
        drop(Arc::from_raw(handle.context));
    }
}

/// Called on the camera queue with each BGRA frame.
#[unsafe(no_mangle)]
extern "C" fn graffitty_gpui_hand_camera_frame(context: *const c_void, bgra: *const u8, width: i32, height: i32, stride: i32) {
    if context.is_null() || bgra.is_null() || width <= 0 || height <= 0 || stride <= 0 {
        return;
    }
    // SAFETY: the context is one `Arc<Shared>` reference that outlives the
    // camera (`close` releases it after the last callback), and the locked
    // pixel buffer holds `height` rows of `stride` bytes during this call.
    let shared = unsafe { &*context.cast::<Shared>() };
    let (width, height, stride) = (width as usize, height as usize, stride as usize);
    let source = unsafe { std::slice::from_raw_parts(bgra, stride * height) };
    shared.store_frame(source, width, height, stride);
}

/// Called with a permission or session state code.
#[unsafe(no_mangle)]
extern "C" fn graffitty_gpui_hand_camera_state(context: *const c_void, state: i32) {
    if context.is_null() {
        return;
    }
    // SAFETY: as in `graffitty_gpui_hand_camera_frame`.
    let shared = unsafe { &*context.cast::<Shared>() };
    shared.native_state(state);
}
