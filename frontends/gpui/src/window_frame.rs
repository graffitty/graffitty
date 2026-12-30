//! Linux and Windows: the tab bar is the title bar, with Minimize,
//! Maximize/Restore and Close at its ends.
//!
//! - **Windows**: the frame stays native; the buttons are caption hit areas
//!   (`WindowControlArea`), so Windows runs them, snaps and resizes.
//! - **Linux**: `[window] decorations = "client"` (the default) asks for
//!   client-side decorations. The buttons follow GNOME's `button-layout`;
//!   a title press moves the window, a double click maximizes, and 5 pt
//!   edges resize it unless maximized or tiled.
#![cfg_attr(not(any(windows, target_os = "linux", target_os = "freebsd")), allow(dead_code))]
use super::*;
use std::cell::Cell;

/// WindowFrameLinux.BUTTON_WIDTH.
const LINUX_BUTTON: f32 = 44.;
/// The Windows caption buttons' width.
const WINDOWS_BUTTON: f32 = 46.;
/// WindowFrameLinux.EDGE and RADIUS: the resize border and its corners.
const EDGE: f32 = 5.;
const CORNER: f32 = 12.;
/// WindowFrameLinux._draw_corners: an opaque frame's outline.
const OUTLINE: u32 = 0x515662;
/// The close button's hover on Windows (WindowFrameWindows._draw).
const WINDOWS_CLOSE: u32 = 0xc42b1c;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Button {
    Minimize,
    Maximize,
    Close,
}

impl Button {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "minimize" => Some(Self::Minimize),
            "maximize" => Some(Self::Maximize),
            "close" => Some(Self::Close),
            _ => None,
        }
    }
}

/// WindowFrameLinux.button_layout: a `left:right` layout's buttons per
/// side; all three stay, the missing ones beside Close.
pub(crate) fn button_layout(layout: &str) -> [Vec<Button>; 2] {
    let mut groups: [Vec<Button>; 2] = Default::default();
    for (side, part) in layout.split(':').take(2).enumerate() {
        for button in part.split(',').filter_map(|name| Button::parse(name.trim())) {
            if !groups.iter().any(|group| group.contains(&button)) {
                groups[side].push(button);
            }
        }
    }
    let left_close = groups[0].contains(&Button::Close);
    for button in [Button::Minimize, Button::Maximize, Button::Close] {
        if groups.iter().any(|group| group.contains(&button)) {
            continue;
        }
        if left_close {
            groups[0].push(button);
        } else if let Some(at) = groups[1].iter().position(|b| *b == Button::Close) {
            groups[1].insert(at, button);
        } else {
            groups[1].push(button);
        }
    }
    groups
}

/// WindowFrameLinux._get_desktop_layout: GNOME's `button-layout`, else
/// all three on the right. Windows keeps its own order.
fn layout() -> &'static [Vec<Button>; 2] {
    static LAYOUT: std::sync::OnceLock<[Vec<Button>; 2]> = std::sync::OnceLock::new();
    LAYOUT.get_or_init(|| button_layout(&desktop_layout().unwrap_or_else(|| ":minimize,maximize,close".into())))
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn desktop_layout() -> Option<String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
    if !desktop.to_lowercase().contains("gnome") {
        return None;
    }
    let output = std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.wm.preferences", "button-layout"]).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().trim_matches('\'').to_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn desktop_layout() -> Option<String> {
    None
}

/// The workspace window's decoration request: Linux draws its own unless
/// `[window] decorations = "system"`.
pub(crate) fn decorations(settings: Option<&graffitty_client_config::config::WindowSection>) -> Option<WindowDecorations> {
    if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
        return None;
    }
    let system = settings.and_then(|w| w.decorations) == Some(graffitty_client_config::config::WindowDecorations::System);
    Some(if system { WindowDecorations::Server } else { WindowDecorations::Client })
}

/// How the window's frame is drawn now (WindowFrameLinux.Mode).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    /// The system draws it, or there is none (fullscreen, other platforms).
    System,
    /// Our buttons; edges and outline while windowed.
    Windowed,
    /// Our buttons, square and without edges (maximized or tiled).
    Square,
}

fn mode(window: &Window) -> Mode {
    if cfg!(target_os = "macos") {
        return Mode::System;
    }
    if cfg!(windows) {
        return if window.is_fullscreen() { Mode::System } else { Mode::Windowed };
    }
    client_mode(window.is_fullscreen(), window.is_maximized(), window.window_decorations())
}

/// The frame Graffitty draws where the desktop leaves it to the app.
fn client_mode(fullscreen: bool, maximized: bool, decorations: Decorations) -> Mode {
    match decorations {
        Decorations::Client { .. } if fullscreen => Mode::System,
        Decorations::Client { tiling } if maximized || tiling.is_tiled() => Mode::Square,
        Decorations::Client { .. } => Mode::Windowed,
        Decorations::Server => Mode::System,
    }
}

/// Where a `w` by `h` window is resized from, clockwise from the top-left
/// (WindowFrameLinux.update_regions). Only a windowed frame has these.
fn resize_regions(mode: Mode, w: f32, h: f32) -> Option<[(ResizeEdge, CursorStyle, [f32; 4]); 8]> {
    if mode != Mode::Windowed {
        return None;
    }
    let c = CORNER.min(0.5 * w.min(h));
    Some([
        (ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight, [0., 0., c, c]),
        (ResizeEdge::Top, CursorStyle::ResizeUpDown, [c, 0., w - 2. * c, EDGE]),
        (ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft, [w - c, 0., c, c]),
        (ResizeEdge::Left, CursorStyle::ResizeLeftRight, [0., c, EDGE, h - 2. * c]),
        (ResizeEdge::Right, CursorStyle::ResizeLeftRight, [w - EDGE, c, EDGE, h - 2. * c]),
        (ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft, [0., h - c, c, c]),
        (ResizeEdge::Bottom, CursorStyle::ResizeUpDown, [c, h - EDGE, w - 2. * c, EDGE]),
        (ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight, [w - c, h - c, c, c]),
    ])
}

fn input_rows(size: Size<Pixels>, radius: Pixels) -> Option<Vec<Bounds<Pixels>>> {
    let w = f32::from(size.width).ceil() as i32;
    let h = f32::from(size.height).ceil() as i32;
    let r = (f32::from(radius).round() as i32).min(w.min(h) / 2);
    if r <= 0 { return None; }
    let mut rows = Vec::new();
    let mut add = |x, y, height| rows.push(Bounds::new(
        point(px(x as f32), px(y as f32)), gpui::size(px((w - 2 * x) as f32), px(height as f32)),
    ));
    for y in 0..r {
        let dy = (r - y) as f32 - 0.5;
        let x = (r as f32 - ((r * r) as f32 - dy * dy).sqrt()).round() as i32;
        add(x, y, 1);
        add(x, h - 1 - y, 1);
    }
    if h > 2 * r { add(0, r, h - 2 * r); }
    Some(rows)
}

#[core::prelude::v1::test]
fn input_shape_leaves_corners_clear_and_keeps_edges() {
    let area = gpui::size(px(640.), px(480.));
    let rows = input_rows(area, px(12.)).unwrap();
    let hit = |x, y| rows.iter().any(|row| row.contains(&point(px(x), px(y))));
    assert!(!hit(0., 0.) && !hit(639., 479.));
    assert!(hit(0., 240.) && hit(320., 0.) && hit(639., 240.));
    assert!(input_rows(area, px(0.)).is_none());
}

fn button_width() -> f32 {
    if cfg!(windows) { WINDOWS_BUTTON } else { LINUX_BUTTON }
}

/// The 16 pt stroke icons on Linux (WindowFrameLinux._ready via TabActionStyle)
/// and 10 pt 1 px stroke icons on Windows (WindowFrameWindows._draw).
fn icon(path: &str, size_pt: f32, stroke: &str, opacity: f32) -> Svg {
    let view = size_pt as u32;
    svg()
        .path(SharedString::from(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{view}" height="{view}" viewBox="0 0 {view} {view}"><path d="{path}" fill="none" stroke="white" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
        )))
        .size(px(size_pt))
        .text_color(gpui::white().opacity(opacity))
}

// A title press on Linux arms a move; the first motion starts it, so a
// double click can still maximize.
/// How far below the tab bar a press still moves the window. A phone's
/// layout has no bar, and its window does not move.
fn drag_gap(tab_bar: f32, gap: f32, main_view: bool) -> Option<f32> {
    (tab_bar > 0. && gap > 0. && main_view).then_some(gap)
}

thread_local!(static MOVE_ARMED: Cell<bool> = const { Cell::new(false) });

impl Desktop {
    /// The tab bar's left and right room for the caption buttons
    /// (WindowFrameLinux.margins).
    pub(crate) fn frame_margins(&self, window: &Window) -> [f32; 2] {
        if mode(window) == Mode::System {
            // The folded iPhone Duo has its camera beside the tabs.
            return [0., f32::from(window.insets().camera)];
        }
        layout_for_platform().each_ref().map(|group| group.len() as f32 * button_width())
    }

    /// The caption buttons on the tab bar's `side` (0 left, 1 right).
    pub(crate) fn caption_buttons(&self, side: usize, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let shown = mode(window);
        let group = &layout_for_platform()[side];
        if shown == Mode::System || group.is_empty() {
            return None;
        }
        let height = self.tab_bar_height();
        let active = window.is_window_active();
        let maximized = window.is_maximized();
        let buttons = group.iter().map(|&button| {
            let (label, linux_path, win_path) = match button {
                Button::Minimize => ("Minimize window", "M4 8h8", "M0.5 5h9"),
                Button::Maximize if maximized => ("Restore window", "M4 4h8v8H4z", "M2.5 0.5h7v7M0.5 2.5h7v7H0.5z"),
                Button::Maximize => ("Maximize window", "M4 4h8v8H4z", "M0.5 0.5h9v9H0.5z"),
                Button::Close => ("Close window", "M4 4l8 8M12 4l-8 8", "M0.5 0.5l9 9M9.5 0.5l-9 9"),
            };
            let id = ("window-frame", button as usize);
            // Graffitty sets accessibility names only, with no hover
            // tooltips.
            let face = div()
                .id(id)
                .role(Role::Button)
                .aria_label(self.label(label))
                .flex_none()
                .w(px(button_width()))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center();
            if cfg!(windows) {
                // WindowFrameWindows._draw: flat; Close turns red on hover, and
                // hovered glyphs stay full white even in an inactive window.
                let area = match button {
                    Button::Minimize => WindowControlArea::Min,
                    Button::Maximize => WindowControlArea::Max,
                    Button::Close => WindowControlArea::Close,
                };
                let hover = if button == Button::Close { Hsla::from(rgb(WINDOWS_CLOSE)) } else { gpui::white().opacity(0.10) };
                let pressed = if button == Button::Close { Hsla::from(rgb(WINDOWS_CLOSE)).opacity(0.75) } else { gpui::white().opacity(0.16) };
                let group_name = SharedString::from(format!("win-caption-{}", button as usize));
                return face
                    .group(group_name.clone())
                    .window_control_area(area)
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(pressed))
                    .child(
                        div()
                            .opacity(if active { 1. } else { 0.5 })
                            .group_hover(group_name, |s| s.opacity(1.))
                            .child(icon(win_path, 10., "1", 1.)),
                    );
            }
            // TabActionStyle.apply_surface: radius 6, 10% hover, 16% pressed.
            face.rounded(px(6.))
                .map(crate::tab_bar::action_surface)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |ui, _, window, cx| ui.press_caption(button, window, cx)))
                .child(icon(linux_path, 16., "2", 1.))
        });
        Some(div().flex_none().flex().h(px(height)).children(buttons))
    }

    fn press_caption(&mut self, button: Button, window: &mut Window, cx: &mut Context<Self>) {
        match button {
            Button::Minimize => window.minimize_window(),
            Button::Maximize => window.zoom_window(),
            // WindowFrameLinux._ready: Close goes through request_close_window.
            Button::Close => self.request_close_window(cx),
        }
    }

    /// The tab bar's empty end: the window's title. Windows moves and
    /// maximizes it natively; on Linux a press then motion moves it and a
    /// double click toggles maximize (WindowFrameLinux.title_input).
    pub(crate) fn title_drag_area(&self) -> Div {
        let area = div().flex_1().h_full().window_control_area(WindowControlArea::Drag);
        if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
            return area;
        }
        area.on_mouse_down(MouseButton::Left, |e, window, _| {
            let client = mode(window) != Mode::System;
            MOVE_ARMED.set(client && e.click_count < 2);
            if client && e.click_count == 2 {
                window.zoom_window();
            }
        })
        .on_mouse_move(|e, window, _| {
            if MOVE_ARMED.take() && e.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        })
        .on_mouse_up(MouseButton::Left, |_, _, _| MOVE_ARMED.set(false))
    }

    /// The gap between the tab bar and the panels has the bar's color, so it
    /// moves the window like the bar. Outside Main View, panes can be there.
    pub(crate) fn gap_drag_area(&self) -> Option<Div> {
        let height = drag_gap(self.tab_bar_height(), self.docks.gap, self.frames_main())?;
        let area = self.title_drag_area().block_mouse_except_scroll();
        // The bar's own presses never get here on macOS: AppKit moves the window.
        #[cfg(target_os = "macos")]
        let area = area.on_mouse_down(MouseButton::Left, |e, window, cx| {
            if e.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
            cx.stop_propagation();
        });
        Some(area.absolute().top_0().left_0().right_0().h(px(height)))
    }

    /// Linux client frame: the renderer cuts the windowed frame's corners.
    /// A maximized, tiled or system-drawn window stays square.
    pub(crate) fn round_frame(&mut self, window: &mut Window) {
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            let radius = if mode(window) == Mode::Windowed { CORNER } else { 0. };
            // The platform counts in points, the outline in layout pixels.
            let units = window.logical_units_per_point();
            let radius = px(radius / units);
            window.set_client_corner_radii(gpui::Corners::all(radius));
            let area = window.viewport_size().map(|v| v / units);
            let shape = (radius > px(0.)).then_some((area, radius, window.scale_factor()));
            if shape != self.frame_input {
                self.frame_input = shape;
                let rows = shape.and_then(|(size, r, _)| input_rows(size, r));
                window.set_input_region(rows.as_deref());
            }
        }
    }

    /// Linux client frame: the 5 pt resize edges and 12 pt corners, and
    /// the opaque window's outline, while windowed.
    pub(crate) fn frame_edges(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !cfg!(any(target_os = "linux", target_os = "freebsd")) {
            return None;
        }
        let _ = cx;
        let view = window.viewport_size();
        let regions = resize_regions(mode(window), f32::from(view.width), f32::from(view.height))?;
        let edges = regions.into_iter().enumerate().map(|(index, (edge, cursor, [x, y, w, h]))| {
            div()
                .id(("window-edge", index))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w.max(0.)))
                .h(px(h.max(0.)))
                .cursor(cursor)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    window.start_window_resize(edge);
                    cx.stop_propagation();
                })
        });
        let opaque = self.window_opaque();
        let outline = px(1. / window.scale_factor().max(1.));
        Some(
            div()
                .absolute()
                .inset_0()
                .when(opaque, |d| d.child(div().absolute().inset_0().rounded(px(CORNER)).border(outline).border_color(rgb(OUTLINE))))
                .children(edges),
        )
    }

    /// WindowFrameLinux.Mode.OPAQUE: the window paints no transparency.
    fn window_opaque(&self) -> bool {
        self.pane_fill.a >= 1.
    }
}

/// The button groups: Windows keeps all three on the right.
fn layout_for_platform() -> &'static [Vec<Button>; 2] {
    static WINDOWS: std::sync::OnceLock<[Vec<Button>; 2]> = std::sync::OnceLock::new();
    if cfg!(windows) {
        return WINDOWS.get_or_init(|| [Vec::new(), vec![Button::Minimize, Button::Maximize, Button::Close]]);
    }
    layout()
}

/// Windows 11+ (build 22000+): rounds the window's corners via DWM
/// (`window_frame_windows.cpp:graffitty_window_round_corners`).
/// No-op on earlier Windows versions and on non-Windows platforms.
#[allow(dead_code)]
#[cfg(windows)]
pub(crate) fn round_corners(window: &Window, small: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWCP_ROUNDSMALL: u32 = 3;
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut std::ffi::c_void,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        return;
    };
    let preference: u32 = if small { DWMWCP_ROUNDSMALL } else { DWMWCP_ROUND };
    // SAFETY: `raw.hwnd` is a live HWND borrowed from `window`, and `preference`
    // is a valid 4-byte `DWM_WINDOW_CORNER_PREFERENCE` value.
    unsafe {
        DwmSetWindowAttribute(
            raw.hwnd.get() as *mut std::ffi::c_void,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const preference).cast(),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[allow(dead_code)]
#[cfg(not(windows))]
pub(crate) fn round_corners(_window: &Window, _small: bool) {}

#[cfg(target_os = "macos")]
mod macos_folder_services {
    use std::ffi::{CStr, c_char};
    use std::sync::{Mutex, OnceLock};

    static PENDING_FOLDERS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    static NOTIFIER: OnceLock<Mutex<Option<Box<dyn Fn() + Send + Sync>>>> = OnceLock::new();

    unsafe extern "C" {
        fn graffitty_install_folder_services(
            callback: Option<unsafe extern "C" fn(*const c_char)>,
        );
    }

    unsafe extern "C" fn enqueue_folder(path: *const c_char) {
        if path.is_null() {
            return;
        }
        // SAFETY: `folder_services_macos.mm` passes a NUL-terminated UTF-8 string
        // from `NSString.UTF8String` valid for the duration of this call.
        let path = unsafe { CStr::from_ptr(path) }.to_string_lossy().into_owned();
        if let Ok(mut pending) = PENDING_FOLDERS.get_or_init(|| Mutex::new(Vec::new())).lock() {
            pending.push(path);
        }
        if let Some(notifier) = NOTIFIER.get()
            && let Ok(guard) = notifier.lock()
            && let Some(notify) = guard.as_ref()
        {
            notify();
        }
    }

    pub(super) fn install() {
        // SAFETY: Must be called on the AppKit main thread after `NSApp` exists.
        unsafe { graffitty_install_folder_services(Some(enqueue_folder)) };
    }

    pub(super) fn take_pending() -> Vec<String> {
        let Some(queue) = PENDING_FOLDERS.get() else {
            return Vec::new();
        };
        queue.lock().map(|mut pending| std::mem::take(&mut *pending)).unwrap_or_default()
    }

    pub(super) fn set_notifier(callback: impl Fn() + Send + Sync + 'static) {
        if let Ok(mut slot) = NOTIFIER.get_or_init(|| Mutex::new(None)).lock() {
            *slot = Some(Box::new(callback));
        }
    }
}

/// macOS: registers `[NSApp setServicesProvider:]` + `NSUpdateDynamicServices()`
/// for Finder's "Open in Graffitty" / "New Graffitty at Folder" service
/// (`folder_services_macos.mm`). No-op on other platforms.
#[allow(dead_code)]
pub(crate) fn install_folder_services() {
    #[cfg(target_os = "macos")]
    macos_folder_services::install();
}

/// macOS: drains folder paths queued by Finder's folder service.
#[allow(dead_code)]
pub(crate) fn take_pending_folders() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos_folder_services::take_pending()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// macOS: registers a wakeup callback invoked whenever Finder delivers a folder
/// to the services provider so the app can drain [`take_pending_folders`].
#[allow(dead_code)]
pub(crate) fn set_folder_service_notifier(callback: impl Fn() + Send + Sync + 'static) {
    #[cfg(target_os = "macos")]
    macos_folder_services::set_notifier(callback);
    #[cfg(not(target_os = "macos"))]
    let _ = callback;
}

#[cfg(test)]
mod tests {
    use super::{Button::*, button_layout};

    /// Every row between the tab bar and the panels moves the window, for any
    /// gap the settings allow. Panes can be there outside Main View.
    #[test]
    fn the_whole_gap_under_the_tab_bar_moves_the_window_in_main_view() {
        for gap in 0..=128 {
            let gap = gap as f32;
            for bar in [40., 42.] {
                assert_eq!(super::drag_gap(bar, gap, true).unwrap_or(0.), gap);
                assert_eq!(super::drag_gap(bar, gap, false), None);
            }
            assert_eq!(super::drag_gap(0., gap, true), None, "a phone has no bar");
        }
    }

    /// Only a free-standing window has edges to resize from. A maximized or
    /// tiled one is square to the screen's edge, a fullscreen one has no frame.
    #[test]
    fn maximized_tiled_and_fullscreen_windows_have_no_resize_edges() {
        use super::{Mode, client_mode, resize_regions};
        use gpui::{Decorations, Tiling};
        let free = Decorations::Client { tiling: Tiling::default() };
        let half = Decorations::Client { tiling: Tiling { left: true, top: true, bottom: true, right: false } };
        for (fullscreen, maximized, decorations, expected) in [
            (false, false, free, Mode::Windowed),
            (false, true, free, Mode::Square),
            (false, false, half, Mode::Square),
            (false, false, Decorations::Client { tiling: Tiling::tiled() }, Mode::Square),
            (true, false, free, Mode::System),
            (true, true, half, Mode::System),
            (false, false, Decorations::Server, Mode::System),
            (false, true, Decorations::Server, Mode::System),
        ] {
            let mode = client_mode(fullscreen, maximized, decorations);
            assert_eq!(mode, expected, "fullscreen {fullscreen}, maximized {maximized}, {decorations:?}");
            assert_eq!(resize_regions(mode, 800., 600.).is_some(), mode == Mode::Windowed);
        }
    }

    #[test]
    fn resize_edges_line_the_whole_window_without_overlap() {
        use super::{Mode, resize_regions};
        for (w, h) in [(800., 600.), (20., 400.), (400., 16.)] {
            let regions = resize_regions(Mode::Windowed, w, h).unwrap().map(|(_, _, area)| area);
            // Walk the window's border: exactly one region holds each point.
            let border = (0..w as usize).flat_map(|x| [(x as f32 + 0.5, 0.5), (x as f32 + 0.5, h - 0.5)])
                .chain((0..h as usize).flat_map(|y| [(0.5, y as f32 + 0.5), (w - 0.5, y as f32 + 0.5)]));
            for (x, y) in border {
                let holding = regions.iter().filter(|[left, top, width, height]| {
                    x >= *left && x < left + width && y >= *top && y < top + height
                }).count();
                assert_eq!(holding, 1, "{w}x{h} at {x},{y}");
            }
        }
    }

    #[test]
    fn the_default_layout_puts_all_three_right() {
        assert_eq!(button_layout(":minimize,maximize,close"), [vec![], vec![Minimize, Maximize, Close]]);
    }

    #[test]
    fn missing_buttons_join_close_on_its_side() {
        // GNOME's default advertises only Close.
        assert_eq!(button_layout("appmenu:close"), [vec![], vec![Minimize, Maximize, Close]]);
        assert_eq!(button_layout("close,minimize:"), [vec![Close, Minimize, Maximize], vec![]]);
        assert_eq!(button_layout("icon:"), [vec![], vec![Minimize, Maximize, Close]]);
    }

    #[test]
    fn a_button_appears_once() {
        assert_eq!(button_layout("close:close,maximize"), [vec![Close, Minimize], vec![Maximize]]);
    }

    /// For left-only close and explicit split control layouts.
    #[test]
    fn button_layout_handles_left_close_only_and_split_controls() {
        use super::LINUX_BUTTON;

        assert_eq!(button_layout("close:"), [vec![Close, Minimize, Maximize], vec![]]);
        assert_eq!(button_layout("close,maximize:minimize"), [vec![Close, Maximize], vec![Minimize]]);
        assert_eq!(
            button_layout(" close , maximize : minimize "),
            [vec![Close, Maximize], vec![Minimize]]
        );
        for spec in ["close:", "close,maximize:minimize"] {
            let groups = button_layout(spec);
            assert_eq!((groups[0].len() + groups[1].len()) as f32 * LINUX_BUTTON, 132.);
        }
    }

    /// Linux decoration preference routing (`client` default vs `system`), constant
    /// 132pt logical caption width across all button layouts and scales, and 5pt
    /// edge / 12pt corner / `#515662` outline geometry constants.
    #[test]
    fn decorations_and_caption_width_match_linux_window_frame_contract() {
        use super::{CORNER, EDGE, LINUX_BUTTON, OUTLINE, WINDOWS_BUTTON, button_width, decorations};
        use gpui::WindowDecorations as GpuiDecorations;
        use graffitty_client_config::config::{WindowDecorations as ConfigDecorations, WindowSection};

        let none_section = WindowSection::default();
        let client_section = WindowSection {
            decorations: Some(ConfigDecorations::Client),
            ..Default::default()
        };
        let system_section = WindowSection {
            decorations: Some(ConfigDecorations::System),
            ..Default::default()
        };
        if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            assert_eq!(decorations(None), Some(GpuiDecorations::Client));
            assert_eq!(decorations(Some(&none_section)), Some(GpuiDecorations::Client));
            assert_eq!(decorations(Some(&client_section)), Some(GpuiDecorations::Client));
            assert_eq!(decorations(Some(&system_section)), Some(GpuiDecorations::Server));
        } else {
            assert_eq!(decorations(None), None);
            assert_eq!(decorations(Some(&client_section)), None);
            assert_eq!(decorations(Some(&system_section)), None);
        }

        assert_eq!(LINUX_BUTTON, 44.);
        assert_eq!(EDGE, 5.);
        assert_eq!(CORNER, 12.);
        assert_eq!(OUTLINE, 0x515662);
        assert_eq!(button_width(), if cfg!(windows) { WINDOWS_BUTTON } else { LINUX_BUTTON });

        for spec in [
            ":minimize,maximize,close",
            "close,minimize,maximize:",
            "close:minimize,maximize",
            "appmenu:close",
            "icon:",
            "close:close,maximize",
        ] {
            let groups = button_layout(spec);
            let total_width = (groups[0].len() + groups[1].len()) as f32 * LINUX_BUTTON;
            assert_eq!(total_width, 132., "caption controls must reserve 132pt for layout {spec:?}");
        }

        // Physical edge and caption button widths match `roundi(5 * scale)` and `roundi(44 *
        // scale)` at each fractional scale.
        for (scale, expected_edge_px, expected_button_px) in [
            (1.0_f32, 5, 44),
            (1.25_f32, 6, 55),
            (1.5_f32, 8, 66),
            (1.75_f32, 9, 77),
            (2.0_f32, 10, 88),
        ] {
            assert_eq!((EDGE * scale).round() as i32, expected_edge_px);
            assert_eq!((LINUX_BUTTON * scale).round() as i32, expected_button_px);
        }
    }

    /// Windows keeps the native frame (`decorations == None`), reserves zero left margin and `3 * 46 = 138 pt`
    /// (> 90 pt) on the right for `[Minimize, Maximize, Close]`, paints Close
    /// hover `#c42b1c`, and scales the caption button band consistently across
    /// 1.0–2.0 DPI factors.
    #[test]
    fn windows_caption_contract_reserves_right_only_buttons_and_close_hover_color() {
        use super::{
            LINUX_BUTTON, WINDOWS_BUTTON, WINDOWS_CLOSE, button_width, decorations,
            layout_for_platform,
        };
        use graffitty_client_config::config::{WindowDecorations as ConfigDecorations, WindowSection};

        assert_eq!(WINDOWS_BUTTON, 46.);
        assert_eq!(WINDOWS_CLOSE, 0xc42b1c);
        assert_eq!(button_width(), if cfg!(windows) { WINDOWS_BUTTON } else { LINUX_BUTTON });

        let groups = layout_for_platform();
        assert_eq!(groups[0].len() + groups[1].len(), 3);
        for required in [Minimize, Maximize, Close] {
            let count = groups.iter().flatten().filter(|&&b| b == required).count();
            assert_eq!(count, 1, "caption button {required:?} must appear exactly once");
        }
        if cfg!(windows) {
            assert_eq!(*groups, [vec![], vec![Minimize, Maximize, Close]]);
            let margins = groups.each_ref().map(|group| group.len() as f32 * button_width());
            assert_eq!(margins, [0., 138.]);
            assert!(margins[1] > 90., "Windows right caption margin must exceed 90 pt");
            let client = WindowSection {
                decorations: Some(ConfigDecorations::Client),
                ..Default::default()
            };
            let system = WindowSection {
                decorations: Some(ConfigDecorations::System),
                ..Default::default()
            };
            assert_eq!(decorations(None), None);
            assert_eq!(decorations(Some(&client)), None);
            assert_eq!(decorations(Some(&system)), None);
        }

        for (scale, expected_margin_px) in [
            (1.0_f32, 138),
            (1.25_f32, 173),
            (1.5_f32, 207),
            (1.75_f32, 242),
            (2.0_f32, 276),
        ] {
            assert_eq!((3. * WINDOWS_BUTTON * scale).round() as i32, expected_margin_px);
        }
    }
}
