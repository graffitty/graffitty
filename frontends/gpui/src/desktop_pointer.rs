//! Windows and X11: the desktop pointer, and moving a window under it, so a
//! floating panel's title drag previews and docks as on macOS (Godot's
//! DockableWindow: Windows SC_MOVE, X11 manual move). Wayland exposes
//! neither: the system moves the window.
//!
//! Desktop positions are device pixels, carried in [`Pixels`].
#![cfg_attr(not(any(windows, target_os = "linux", target_os = "freebsd")), allow(dead_code))]
use gpui::{Pixels, Point, Window};

/// The pointer in desktop pixels, and whether the left button is down.
pub(crate) fn global_cursor() -> Option<(Point<Pixels>, bool)> {
    platform::cursor().map(|([x, y], pressed)| (gpui::point(gpui::px(x as f32), gpui::px(y as f32)), pressed))
}

/// The desktop pixel `cursor` in `win`'s logical coordinates.
pub(crate) fn local_pointer(win: &Window, cursor: Point<Pixels>) -> Option<Point<Pixels>> {
    let [x, y] = platform::content_origin(win)?;
    let scale = win.scale_factor();
    Some(gpui::point(gpui::px((f32::from(cursor.x) - x as f32) / scale), gpui::px((f32::from(cursor.y) - y as f32) / scale)))
}

/// Moves `win` so the desktop pixel `cursor` sits `grab` points (the
/// platform's logical units) from its content's top-left.
pub(crate) fn place_at(win: &Window, cursor: Point<Pixels>, grab: Point<Pixels>) {
    // Points to device pixels: the platform's own scale.
    let scale = win.scale_factor() * win.logical_units_per_point();
    let target = [f32::from(cursor.x - grab.x * scale).round() as i32, f32::from(cursor.y - grab.y * scale).round() as i32];
    platform::move_content(win, target);
}

/// Where the outer frame at `frame`, whose content is at `content`, goes
/// so its content lands on `target`.
fn shifted(frame: [i32; 2], content: [i32; 2], target: [i32; 2]) -> [i32; 2] {
    [frame[0] + target[0] - content[0], frame[1] + target[1] - content[1]]
}

#[cfg(windows)]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
            WindowsAndMessaging::{GetCursorPos, GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos},
        },
    };

    fn hwnd(win: &gpui::Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(win).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    pub(super) fn cursor() -> Option<([i32; 2], bool)> {
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: plain Win32 queries into a local POINT.
        unsafe {
            if GetCursorPos(&mut at) == 0 {
                return None;
            }
            Some(([at.x, at.y], GetAsyncKeyState(i32::from(VK_LBUTTON)) as u16 & 0x8000 != 0))
        }
    }

    pub(super) fn content_origin(win: &gpui::Window) -> Option<[i32; 2]> {
        let hwnd = hwnd(win)?;
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: `hwnd` is the live window GPUI draws into.
        (unsafe { ClientToScreen(hwnd, &mut at) } != 0).then_some([at.x, at.y])
    }

    pub(super) fn move_content(win: &gpui::Window, target: [i32; 2]) {
        let (Some(hwnd), Some(content)) = (hwnd(win), content_origin(win)) else { return };
        let mut frame = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: `hwnd` is live; SetWindowPos only moves it.
        unsafe {
            if GetWindowRect(hwnd, &mut frame) == 0 {
                return;
            }
            let [x, y] = super::shifted([frame.left, frame.top], content, target);
            SetWindowPos(hwnd, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::OnceLock;
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConfigureWindowAux, ConnectionExt, KeyButMask},
        rust_connection::RustConnection,
    };

    /// A connection of our own to the X server GPUI draws on; none under
    /// Wayland, where GPUI draws when `WAYLAND_DISPLAY` is set.
    fn x11() -> Option<&'static (RustConnection, u32)> {
        static X11: OnceLock<Option<(RustConnection, u32)>> = OnceLock::new();
        X11.get_or_init(|| {
            if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
                return None;
            }
            let (conn, screen) = x11rb::connect(None).ok()?;
            let root = conn.setup().roots.get(screen)?.root;
            Some((conn, root))
        })
        .as_ref()
    }

    fn xid(win: &gpui::Window) -> Option<u32> {
        match HasWindowHandle::window_handle(win).ok()?.as_raw() {
            RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
            RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
            _ => None,
        }
    }

    pub(super) fn cursor() -> Option<([i32; 2], bool)> {
        let (conn, root) = x11()?;
        let reply = conn.query_pointer(*root).ok()?.reply().ok()?;
        Some(([reply.root_x.into(), reply.root_y.into()], reply.mask.contains(KeyButMask::BUTTON1)))
    }

    pub(super) fn content_origin(win: &gpui::Window) -> Option<[i32; 2]> {
        let (conn, root) = x11()?;
        let reply = conn.translate_coordinates(xid(win)?, *root, 0, 0).ok()?.reply().ok()?;
        Some([reply.dst_x.into(), reply.dst_y.into()])
    }

    /// The window manager's frame around `window`: the root's child that
    /// holds it, at its root position.
    fn frame_origin(conn: &RustConnection, root: u32, window: u32) -> Option<[i32; 2]> {
        let mut top = window;
        loop {
            let tree = conn.query_tree(top).ok()?.reply().ok()?;
            if tree.parent == root || tree.parent == x11rb::NONE {
                break;
            }
            top = tree.parent;
        }
        let at = conn.translate_coordinates(top, root, 0, 0).ok()?.reply().ok()?;
        Some([at.dst_x.into(), at.dst_y.into()])
    }

    /// X11 manual move: the request places the frame (NorthWest gravity).
    pub(super) fn move_content(win: &gpui::Window, target: [i32; 2]) {
        let Some((conn, root)) = x11() else { return };
        let Some(window) = xid(win) else { return };
        let (Some(content), Some(frame)) = (content_origin(win), frame_origin(conn, *root, window)) else { return };
        let [x, y] = super::shifted(frame, content, target);
        let _ = conn.configure_window(window, &ConfigureWindowAux::new().x(x).y(y));
        let _ = conn.flush();
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "freebsd")))]
mod platform {
    pub(super) fn cursor() -> Option<([i32; 2], bool)> {
        None
    }

    pub(super) fn content_origin(_: &gpui::Window) -> Option<[i32; 2]> {
        None
    }

    pub(super) fn move_content(_: &gpui::Window, _: [i32; 2]) {}
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_frame_moves_by_what_puts_its_content_on_the_target() {
        // A 30 px title bar and 8 px border above and left of the content.
        assert_eq!(super::shifted([100, 50], [108, 80], [400, 300]), [392, 270]);
        assert_eq!(super::shifted([0, 0], [0, 0], [-20, 15]), [-20, 15]);
    }
}
