//! What a windowed Windows program needs because it has no console: a way to
//! print into the terminal that started it, and to show why it did not start.
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};

/// Someone reads this launch's stderr: a script, a test, or an SSH session.
static READ: AtomicBool = AtomicBool::new(false);

fn has(handle: u32) -> bool {
    // SAFETY: only asks for the handle's value.
    let handle = unsafe { GetStdHandle(handle) };
    !handle.is_null() && handle != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE
}

/// Call first, before the log takes stderr over. `prints` is for a launch
/// that only prints and ends. Others must not join the terminal: closing it
/// would close the app.
pub fn start(prints: bool) {
    if prints && !has(STD_OUTPUT_HANDLE) {
        // SAFETY: no pointers. Without a parent console it does nothing.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    READ.store(has(STD_ERROR_HANDLE), Ordering::Relaxed);
}

/// Whether this process's windows are on a screen. A dialog in a background
/// service would wait forever for an answer.
fn visible() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS};
    use windows_sys::Win32::UI::WindowsAndMessaging::WSF_VISIBLE;
    let mut flags = USEROBJECTFLAGS::default();
    // SAFETY: `flags` is as large as the size given, and outlives the call.
    let known = unsafe {
        GetUserObjectInformationW(GetProcessWindowStation(), UOI_FLAGS, (&raw mut flags).cast(), size_of_val(&flags) as u32, std::ptr::null_mut())
    };
    known != 0 && flags.dwFlags & WSF_VISIBLE as u32 != 0
}

/// Shows why the app did not start, unless someone reads it from stderr.
pub fn explain(reason: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    if READ.load(Ordering::Relaxed) || !visible() {
        return;
    }
    let text = crate::graphics_startup::text;
    let mut message = format!("{}\n\n{reason}", text("Graffitty could not start"));
    if let Some(log) = crate::app_log::path() {
        message.push_str(&format!("\n\n{}\n{}", text("Diagnostic log"), log.display()));
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (message, title) = (wide(&message), wide("Graffitty"));
    // SAFETY: both strings end with a zero and outlive the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), message.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}
