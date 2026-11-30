use godot::classes::{DisplayServer, display_server::HandleType};
use godot::prelude::*;
use std::ffi::c_void;

unsafe extern "C" {
    fn gft_ios_spinner_update(
        window_handle: *mut c_void,
        spinner: i64,
        x: f32,
        y: f32,
        size: f32,
        degrees: f32,
        argb: u32,
        period_seconds: f32,
        visible: bool,
    );
}

/// Places a native, self-animating copy of a BusySpinner over Godot's view.
#[derive(GodotClass)]
#[class(base=RefCounted, init)]
struct IosBusySpinner;

#[godot_api]
impl IosBusySpinner {
    /// `spinner` identifies the Godot control; `x`, `y` and `size` are surface pixels.
    #[func]
    fn update(spinner: i64, x: f32, y: f32, size: f32, degrees: f32, argb: i64, period_seconds: f32, visible: bool) {
        let controller = DisplayServer::singleton().window_get_native_handle(HandleType::WINDOW_HANDLE);
        // SAFETY: on iOS this handle is Godot's live UIViewController. Godot's
        // main thread is the UI thread, and the shim does not retain it.
        unsafe {
            gft_ios_spinner_update(controller as *mut c_void, spinner, x, y, size, degrees, argb as u32, period_seconds, visible)
        };
    }
}
