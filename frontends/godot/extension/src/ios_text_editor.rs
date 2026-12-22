//! UIKit edits the focused Godot form control on the iOS main thread.
use godot::classes::{DisplayServer, display_server::HandleType};
use godot::prelude::*;
use std::ffi::{CStr, CString, c_char, c_void};

unsafe extern "C" {
    fn gft_editor_open(
        controller: *mut c_void,
        owner: i64,
        multiline: bool,
        editable: bool,
        keyboard: i32,
        secret: bool,
        text: *const c_char,
        hint: *const c_char,
        start: i32,
        end: i32,
        limit: i32,
    );
    fn gft_editor_layout(frame: *const f32, clip: *const f32, font: f32, color: u32);
    fn gft_editor_value(text: *const c_char, secret: bool);
    fn gft_editor_menu();
    fn gft_editor_close();
}

#[derive(GodotClass)]
#[class(base=RefCounted, init)]
struct IosTextEditor;

fn c_text(value: GString) -> CString {
    CString::new(value.to_string().replace('\0', "")).unwrap()
}

#[godot_api]
impl IosTextEditor {
    #[func]
    fn open(
        owner: i64,
        multiline: bool,
        editable: bool,
        keyboard: i32,
        secret: bool,
        text: GString,
        hint: GString,
        start: i32,
        end: i32,
        limit: i32,
    ) {
        let controller =
            DisplayServer::singleton().window_get_native_handle(HandleType::WINDOW_HANDLE);
        unsafe {
            gft_editor_open(
                controller as *mut c_void,
                owner,
                multiline,
                editable,
                keyboard,
                secret,
                c_text(text).as_ptr(),
                c_text(hint).as_ptr(),
                start,
                end,
                limit,
            )
        };
    }

    #[func]
    fn layout(frame: Rect2, clip: Rect2, font: f32, color: i64) {
        let bounds = |r: Rect2| [r.position.x, r.position.y, r.size.x, r.size.y];
        unsafe {
            gft_editor_layout(
                bounds(frame).as_ptr(),
                bounds(clip).as_ptr(),
                font,
                color as u32,
            )
        };
    }

    #[func]
    fn set_value(text: GString, secret: bool) {
        unsafe { gft_editor_value(c_text(text).as_ptr(), secret) };
    }

    #[func]
    fn show_menu() {
        unsafe { gft_editor_menu() };
    }

    #[func]
    fn close() {
        unsafe { gft_editor_close() };
    }
}

// UIKit invokes this synchronously so a button pressed immediately after Paste
// sees the edited value. Godot may close the field from inside the callback.
#[unsafe(no_mangle)]
extern "C" fn gft_editor_event(owner: i64, action: i32, text: *const c_char, start: i32, end: i32) {
    let Some(id) = InstanceId::try_from_i64(owner) else {
        return;
    };
    if let Ok(mut node) = Gd::<Node>::try_from_instance_id(id) {
        let value = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        node.call(
            "native_event",
            &[
                action.to_variant(),
                GString::from(value.as_ref()).to_variant(),
                start.to_variant(),
                end.to_variant(),
            ],
        );
    }
}
