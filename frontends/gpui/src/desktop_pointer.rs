//! Windows and X11: the desktop pointer, and moving a window under it, so a
//! floating panel's title drag previews and docks as on macOS. Wayland
//! exposes neither: the system moves the window.
//!
//! A tab's window follows a drag, and a floating panel hides with the docks
//! and stays above its workspace window, through the same calls.
//!
//! Desktop positions are device pixels, carried in [`Pixels`].
#![cfg_attr(not(any(windows, target_os = "linux", target_os = "freebsd")), allow(dead_code))]
use gpui::{Pixels, Point, Window};

/// The pointer in desktop pixels, and whether the left button is down.
pub(crate) fn global_cursor() -> Option<(Point<Pixels>, bool)> {
    platform::cursor().map(|([x, y], pressed)| (gpui::point(gpui::px(x as f32), gpui::px(y as f32)), pressed))
}

/// The hidden test desktop has no pointer: `at` of `win` stands in for it.
/// `down` is None while no button changes.
#[cfg(all(windows, feature = "e2e"))]
pub(crate) fn pretend(win: &Window, at: Point<Pixels>, down: Option<bool>) {
    let Some([x, y]) = platform::content_origin(win) else { return };
    let scale = win.scale_factor();
    let mut pointer = platform::PRETENDED.lock().unwrap();
    let pressed = down.unwrap_or(pointer.is_some_and(|(_, pressed)| pressed));
    *pointer = Some(([x + (f32::from(at.x) * scale).round() as i32, y + (f32::from(at.y) * scale).round() as i32], pressed));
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

/// Whether the app may place its windows on the desktop, and hide one and
/// show it again. Wayland allows neither.
pub(crate) fn can_follow() -> bool {
    platform::can_follow()
}

/// Shows or hides `win` without closing it or giving it the keyboard.
pub(crate) fn set_shown(win: &Window, shown: bool) {
    platform::set_shown(win, shown);
}

/// Keeps `child` above `owner`, hidden while that is minimized and out of
/// the taskbar.
pub(crate) fn set_owner(child: &Window, owner: &Window) {
    platform::set_owner(child, owner);
}

/// Where `win`'s content starts, in desktop pixels.
pub(crate) fn origin(win: &Window) -> Option<[i32; 2]> {
    platform::content_origin(win)
}

/// Moves `win` so its content starts at `origin`.
pub(crate) fn move_to(win: &Window, origin: [i32; 2]) {
    platform::move_content(win, origin);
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
            WindowsAndMessaging::{
                GWL_EXSTYLE, GWLP_HWNDPARENT, GetCursorPos, GetWindowLongPtrW, GetWindowRect, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE,
                SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync, WS_EX_APPWINDOW,
            },
        },
    };

    fn hwnd(win: &gpui::Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(win).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
            _ => None,
        }
    }

    #[cfg(feature = "e2e")]
    pub(super) static PRETENDED: std::sync::Mutex<Option<([i32; 2], bool)>> = std::sync::Mutex::new(None);

    pub(super) fn cursor() -> Option<([i32; 2], bool)> {
        #[cfg(feature = "e2e")]
        if let Some(pointer) = *PRETENDED.lock().unwrap() {
            return Some(pointer);
        }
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

    pub(super) fn can_follow() -> bool {
        true
    }

    pub(super) fn set_shown(win: &gpui::Window, shown: bool) {
        let Some(hwnd) = hwnd(win) else { return };
        // SAFETY: `hwnd` is live. Async: showing sends messages GPUI answers.
        unsafe { ShowWindowAsync(hwnd, if shown { SW_SHOWNA } else { SW_HIDE }) };
    }

    pub(super) fn set_owner(child: &gpui::Window, owner: &gpui::Window) {
        let (Some(child), Some(owner)) = (hwnd(child), hwnd(owner)) else { return };
        // SAFETY: both windows are live and belong to this thread.
        unsafe {
            SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner as isize);
            let style = GetWindowLongPtrW(child, GWL_EXSTYLE);
            SetWindowLongPtrW(child, GWL_EXSTYLE, style & !(WS_EX_APPWINDOW as isize));
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::OnceLock;
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt, EventMask, KeyButMask, PropMode, UNMAP_NOTIFY_EVENT, UnmapNotifyEvent},
        rust_connection::RustConnection,
        wrapper::ConnectionExt as _,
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

    pub(super) fn can_follow() -> bool {
        x11().is_some()
    }

    pub(super) fn set_shown(win: &gpui::Window, shown: bool) {
        let (Some((conn, root)), Some(window)) = (x11(), xid(win)) else { return };
        if shown {
            // A window manager may choose a new place for a window it maps.
            let at = content_origin(win);
            // EWMH: 0 asks not to get the keyboard when it is mapped.
            if let Some(time) = conn.intern_atom(false, b"_NET_WM_USER_TIME").ok().and_then(|atom| atom.reply().ok()) {
                let _ = conn.change_property32(PropMode::REPLACE, window, time.atom, AtomEnum::CARDINAL, &[0]);
            }
            let _ = conn.map_window(window);
            let _ = conn.sync();
            if let Some(at) = at {
                move_content(win, at);
            }
            return;
        }
        // ICCCM 4.1.4: the window manager is told, also when the window was not mapped yet.
        let gone = UnmapNotifyEvent {
            response_type: UNMAP_NOTIFY_EVENT,
            sequence: 0,
            event: *root,
            window,
            from_configure: false,
        };
        let _ = conn.unmap_window(window);
        let _ = conn.send_event(false, *root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, gone);
        let _ = conn.flush();
    }

    pub(super) fn set_owner(child: &gpui::Window, owner: &gpui::Window) {
        let (Some((conn, _)), Some(child), Some(owner)) = (x11(), xid(child), xid(owner)) else { return };
        let _ = conn.change_property32(PropMode::REPLACE, child, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[owner]);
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

    pub(super) fn can_follow() -> bool {
        false
    }

    pub(super) fn set_shown(_: &gpui::Window, _: bool) {}

    pub(super) fn set_owner(_: &gpui::Window, _: &gpui::Window) {}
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
