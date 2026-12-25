//! Graffitty: picks a color from the screen. Windows has no such dialog, so
//! a window over every monitor shows a still picture of the screen, with a
//! magnifier beside the pointer. A click picks; Escape, a right click or
//! another window coming to the front cancels.
use std::cell::RefCell;

use anyhow::{Context as _, Result};
use gpui::{Rgba, rgb};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{PCWSTR, w},
};

/// `dialog::close_dialog` closes it with its owner.
pub(crate) const CLASS: PCWSTR = w!("Graffitty::ColorSampler");
/// Pixels across the magnifier, and the size each is shown at.
const SPAN: i32 = 11;
const ZOOM: i32 = 10;
const SIDE: i32 = SPAN * ZOOM;
/// From the pointer to the magnifier.
const GAP: i32 = 24;

struct Sampler {
    screen: Picture,
    /// The next frame, so the magnifier moves without flicker.
    frame: Picture,
    size: SIZE,
    at: POINT,
    /// The button or key that ends it went down here; its release still is ours.
    pressed: Option<Option<Rgba>>,
    picked: Option<Rgba>,
}

thread_local!(static SAMPLER: RefCell<Option<Sampler>> = const { RefCell::new(None) });

struct Picture {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}

impl Picture {
    fn new(screen: HDC, size: SIZE) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, size.cx, size.cy);
            if dc.is_invalid() || bitmap.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                anyhow::bail!("no memory for a picture of the screen");
            }
            let old = SelectObject(dc, bitmap.into());
            Ok(Self { dc, bitmap, old })
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// The magnifier's corner on one axis: past the pointer, or before it where
/// the screen ends.
fn beside(at: i32, end: i32) -> i32 {
    if at + GAP + SIDE <= end { at + GAP } else { (at - GAP - SIDE).max(0) }
}

/// A `COLORREF` is `0x00bbggrr`.
fn color(value: COLORREF) -> Rgba {
    let [r, g, b, _] = value.0.to_le_bytes();
    rgb(u32::from_be_bytes([0, r, g, b]))
}

impl Sampler {
    fn color(&self) -> Option<Rgba> {
        let value = unsafe { GetPixel(self.screen.dc, self.at.x, self.at.y) };
        (value.0 != CLR_INVALID).then(|| color(value))
    }

    fn paint(&self, window: HDC) {
        let (frame, at) = (self.frame.dc, self.at);
        let (x, y) = (beside(at.x, self.size.cx), beside(at.y, self.size.cy));
        unsafe {
            let _ = BitBlt(frame, 0, 0, self.size.cx, self.size.cy, Some(self.screen.dc), 0, 0, SRCCOPY);
            SetStretchBltMode(frame, COLORONCOLOR);
            let _ = StretchBlt(
                frame, x, y, SIDE, SIDE,
                Some(self.screen.dc), at.x - SPAN / 2, at.y - SPAN / 2, SPAN, SPAN,
                SRCCOPY,
            );
            let edge = |x: i32, y: i32, side: i32, stock: GET_STOCK_OBJECT_FLAGS| {
                let area = RECT { left: x, top: y, right: x + side, bottom: y + side };
                FrameRect(frame, &area, HBRUSH(GetStockObject(stock).0));
            };
            edge(x - 1, y - 1, SIDE + 2, WHITE_BRUSH);
            edge(x - 2, y - 2, SIDE + 4, BLACK_BRUSH);
            // The pixel a click takes.
            let middle = SPAN / 2 * ZOOM;
            edge(x + middle, y + middle, ZOOM, WHITE_BRUSH);
            edge(x + middle - 1, y + middle - 1, ZOOM + 2, BLACK_BRUSH);
            let _ = BitBlt(window, 0, 0, self.size.cx, self.size.cy, Some(frame), 0, 0, SRCCOPY);
        }
    }
}

/// Runs on a dialog thread until the person picks or cancels.
pub(crate) fn pick(owner: HWND) -> Result<Option<Rgba>> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // A second registration fails; the first one stays.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_CROSS)?,
            lpszClassName: CLASS,
            ..Default::default()
        });
        let corner = POINT { x: GetSystemMetrics(SM_XVIRTUALSCREEN), y: GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let size = SIZE { cx: GetSystemMetrics(SM_CXVIRTUALSCREEN), cy: GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let desktop = GetDC(None);
        let pictures = (|| {
            let screen = Picture::new(desktop, size)?;
            BitBlt(screen.dc, 0, 0, size.cx, size.cy, Some(desktop), corner.x, corner.y, SRCCOPY)
                .context("reading the screen")?;
            anyhow::Ok((screen, Picture::new(desktop, size)?))
        })();
        ReleaseDC(None, desktop);
        let (screen, frame) = pictures?;
        let mut at = POINT::default();
        GetCursorPos(&mut at)?;
        at = POINT { x: at.x - corner.x, y: at.y - corner.y };
        SAMPLER.set(Some(Sampler { screen, frame, size, at, pressed: None, picked: None }));
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW, CLASS, None, WS_POPUP,
            corner.x, corner.y, size.cx, size.cy,
            (!owner.is_invalid()).then_some(owner), None, Some(instance), None,
        );
        let window = match window {
            Ok(window) => window,
            Err(error) => {
                SAMPLER.take();
                return Err(error.into());
            }
        };
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
        Ok(SAMPLER.take().and_then(|sampler| sampler.picked))
    }
}

unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Never borrowed across a call that can send this window a message.
    let with = |act: &mut dyn FnMut(&mut Sampler)| {
        SAMPLER.with_borrow_mut(|sampler| sampler.as_mut().map(act)).is_some()
    };
    let close = || unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)).ok() };
    match message {
        WM_MOUSEMOVE | WM_LBUTTONDOWN => {
            let at = POINT { x: lparam.0 as i16 as i32, y: (lparam.0 >> 16) as i16 as i32 };
            with(&mut |sampler| {
                sampler.at = at;
                if message == WM_LBUTTONDOWN {
                    sampler.pressed = Some(sampler.color());
                }
            });
            let _ = unsafe { InvalidateRect(Some(window), None, false) };
        }
        WM_RBUTTONDOWN => {
            with(&mut |sampler| sampler.pressed = Some(None));
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            with(&mut |sampler| sampler.pressed = Some(None));
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_KEYUP => {
            let mut done = false;
            with(&mut |sampler| {
                if let Some(picked) = sampler.pressed.take() {
                    sampler.picked = picked;
                    done = true;
                }
            });
            if done {
                close();
            }
        }
        WM_ACTIVATE if wparam.0 as u16 == WA_INACTIVE as u16 => {
            close();
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = unsafe { BeginPaint(window, &mut paint) };
            with(&mut |sampler| sampler.paint(dc));
            let _ = unsafe { EndPaint(window, &paint) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_magnifier_stays_on_the_screen() {
        assert_eq!(beside(100, 1920), 100 + GAP);
        assert_eq!(beside(1900, 1920), 1900 - GAP - SIDE);
        assert_eq!(beside(10, 60), 0);
    }

    #[test]
    fn a_colorref_reads_as_rgb() {
        assert_eq!(color(COLORREF(0x00d6b29d)), rgb(0x9db2d6));
    }
}
