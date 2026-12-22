//! iOS Platform implementation.
//!
//! This implements the Platform trait for iOS using UIKit.
//! Key differences from macOS:
//! - Uses UIApplication instead of NSApplication
//! - No menu bar (iOS apps don't have traditional menus)
//! - No windowed mode (iOS apps are always fullscreen on their display)
//! - Touch-based input instead of mouse
//! - System keyboard handling differs significantly

use super::{IosDispatcher, IosDisplay, IosWindow};
use anyhow::anyhow;
use futures::channel::oneshot;
use gpui::{
    Action, ActivityGuard, AnyWindowHandle, BackgroundExecutor, ClipboardItem, CursorStyle,
    DummyKeyboardMapper, ForegroundExecutor, Image, ImageFormat, Keymap, Menu, MenuItem,
    OperatingSystem, OwnedMenu, PathPromptOptions, Platform, PlatformDisplay, PlatformInfo,
    PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformTarget, PlatformTextSystem,
    PlatformWindow, Result, Task, ThermalState, WindowAppearance, WindowParams,
};
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIImagePNGRepresentation(image: *mut AnyObject) -> *mut AnyObject;
}

/// 32 MiB ceiling matching `clipboard_ios.m` and `Attachment::image`.
const MAX_CLIPBOARD_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// Read only the image representation for a terminal paste. Editors still request text.
///
/// `None` when the pasteboard has no image. An image it has but cannot
/// read, or one over 32 MiB, is an error: the paste fails rather than
/// falling back to the text beside it (Godot `clipboard_ios.m`).
pub fn clipboard_image() -> Option<Result<Image, &'static str>> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let board: *mut AnyObject = msg_send![class!(UIPasteboard), generalPasteboard];
        if board.is_null() {
            return None;
        }
        let images: Bool = msg_send![board, hasImages];
        images
            .as_bool()
            .then(|| read_pasteboard_image(board).ok_or("Cannot read clipboard image (maximum 32 MiB)"))
    })
}

unsafe fn read_pasteboard_image(pasteboard: *mut AnyObject) -> Option<Image> {
    let png_type = super::util::nsstring("public.png");
    let data: *mut AnyObject = msg_send![pasteboard, dataForPasteboardType: png_type];
    let (data, format) = if !data.is_null() {
        (data, ImageFormat::Png)
    } else {
        let jpeg_type = super::util::nsstring("public.jpeg");
        let jpeg: *mut AnyObject = msg_send![pasteboard, dataForPasteboardType: jpeg_type];
        if !jpeg.is_null() {
            (jpeg, ImageFormat::Jpeg)
        } else {
            let ui_image: *mut AnyObject = msg_send![pasteboard, image];
            if ui_image.is_null() {
                return None;
            }
            let png = UIImagePNGRepresentation(ui_image);
            if png.is_null() {
                return None;
            }
            (png, ImageFormat::Png)
        }
    };

    let len: usize = msg_send![data, length];
    if len == 0 || len > MAX_CLIPBOARD_IMAGE_BYTES {
        return None;
    }
    let ptr: *const std::ffi::c_void = msg_send![data, bytes];
    if ptr.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len).to_vec();
    Some(Image::from_bytes(format, bytes))
}
use parking_lot::Mutex;
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

pub struct IosPlatform(Mutex<IosPlatformState>);

pub(crate) struct IosPlatformState {
    menus: Vec<OwnedMenu>,
    background_executor: BackgroundExecutor,
    foreground_executor: ForegroundExecutor,
    text_system: Arc<dyn PlatformTextSystem>,
    finish_launching: Option<Box<dyn FnOnce()>>,
    quit_callback: Option<Box<dyn FnMut() -> bool>>,
    open_urls_callback: Option<Box<dyn FnMut(Vec<String>)>>,
    thermal_state_callback: Option<Box<dyn FnMut()>>,
}

impl Default for IosPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl IosPlatform {
    pub fn new() -> Self {
        let dispatcher = Arc::new(IosDispatcher);

        let text_system: Arc<dyn PlatformTextSystem> = Arc::new(super::IosTextSystem::new());

        Self(Mutex::new(IosPlatformState {
            menus: Vec::new(),
            background_executor: BackgroundExecutor::new(dispatcher.clone()),
            foreground_executor: ForegroundExecutor::new(dispatcher),
            text_system,
            finish_launching: None,
            quit_callback: None,
            open_urls_callback: None,
            thermal_state_callback: None,
        }))
    }
}

/// A simple iOS keyboard layout.
struct IosKeyboardLayout;

impl PlatformKeyboardLayout for IosKeyboardLayout {
    fn id(&self) -> &str {
        "ios-default"
    }

    fn name(&self) -> &str {
        "iOS Default"
    }
}

impl Platform for IosPlatform {
    fn platform_info(&self) -> PlatformInfo {
        PlatformInfo {
            os: OperatingSystem::Ios,
            target: PlatformTarget::Native,
        }
    }

    fn on_displays_changed(&self, _: Box<dyn FnMut() + 'static>) {
        // No-op on iOS
    }

    fn background_executor(&self) -> BackgroundExecutor {
        self.0.lock().background_executor.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.0.lock().foreground_executor.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.0.lock().text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        // Store the callback for later invocation via FFI.
        // The callback will be invoked when gpui_ios_scene_will_connect() is called
        // from the host's UIWindowSceneDelegate scene:willConnectToSession:options:.
        self.0.lock().finish_launching = Some(on_finish_launching);

        // On iOS, the app lifecycle is managed by UIApplicationMain which must be
        // called from main() before any Rust code runs. The Application::run() method
        // is called during app initialization, before UIApplicationMain starts its
        // event loop.
        //
        // The finish_launching callback is stored and will be invoked when the iOS
        // scene delegate calls gpui_ios_scene_will_connect() via FFI.
        //
        // Unlike macOS where we call NSApplication.run() here, on iOS we don't need
        // to start the run loop - UIApplicationMain handles that.
        //
        // The callback is forwarded to the FFI layer so it can be invoked from Obj-C.
        if let Some(callback) = self.0.lock().finish_launching.take() {
            super::ffi::set_finish_launching_callback(callback);
        }

        log::info!("GPUI iOS: Platform::run() completed, waiting for app delegate callback");
    }

    fn quit(&self) {
        // iOS apps cannot programmatically quit - they can only be terminated by the user
        // or the system. We can suspend to background though.
        log::warn!("iOS apps cannot programmatically quit");
    }

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<std::ffi::OsString>) {
        // iOS apps cannot restart themselves
        log::warn!("iOS apps cannot restart themselves");
    }

    fn activate(&self, _ignoring_other_apps: bool) {
        // iOS handles app activation automatically
    }

    fn hide(&self) {
        // iOS apps cannot hide themselves
    }

    fn hide_other_apps(&self) {
        // Not applicable on iOS
    }

    fn unhide_other_apps(&self) {
        // Not applicable on iOS
    }

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        IosDisplay::all()
            .map(|display| Rc::new(display) as Rc<dyn PlatformDisplay>)
            .collect()
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(Rc::new(IosDisplay::primary()))
    }

    fn active_window(&self) -> Option<AnyWindowHandle> {
        super::ffi::windows().last().map(|w| w.handle())
    }

    fn window_stack(&self) -> Option<Vec<AnyWindowHandle>> {
        Some(super::ffi::windows().iter().rev().map(|w| w.handle()).collect())
    }

    fn open_window(
        &self,
        handle: AnyWindowHandle,
        options: WindowParams,
    ) -> anyhow::Result<Box<dyn PlatformWindow>> {
        let window = Rc::new(IosWindow::new(handle, options)?);
        // Register the window with FFI layer so Objective-C can access it for rendering
        window.register_with_ffi();
        Ok(Box::new(super::window::IosPlatformWindow(window)))
    }

    fn window_appearance(&self) -> WindowAppearance {
        unsafe {
            let style: i64 = {
                // The GPUI view's traits, not `UIApplication.keyWindow` (spans scenes).
                let Some(window) = super::ffi::windows().last().cloned() else {
                    return WindowAppearance::Light;
                };
                let trait_collection: *mut AnyObject =
                    msg_send![window.metal_view_ptr(), traitCollection];
                msg_send![trait_collection, userInterfaceStyle]
            };

            // UIUserInterfaceStyle: 0 = unspecified, 1 = light, 2 = dark
            match style {
                2 => WindowAppearance::Dark,
                _ => WindowAppearance::Light,
            }
        }
    }

    fn open_url(&self, url: &str) {
        let Ok(cstr) = std::ffi::CString::new(url) else {
            return;
        };
        unsafe {
            let url_string: *mut AnyObject =
                msg_send![class!(NSString), stringWithUTF8String: cstr.as_ptr()];
            if url_string.is_null() {
                return;
            }
            let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: url_string];
            if url.is_null() {
                return;
            }
            let app: *mut AnyObject = msg_send![class!(UIApplication), sharedApplication];
            let _: () = msg_send![app, openURL: url, options: std::ptr::null::<AnyObject>(), completionHandler: std::ptr::null::<AnyObject>()];
        }
    }

    fn on_open_urls(&self, callback: Box<dyn FnMut(Vec<String>)>) {
        self.0.lock().open_urls_callback = Some(callback);
    }

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        // URL schemes on iOS are registered in Info.plist, not programmatically
        Task::ready(Ok(()))
    }

    fn prompt_for_paths(
        &self,
        options: PathPromptOptions,
    ) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        super::document_picker::prompt(options)
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Err(anyhow!("Save dialog not yet implemented for iOS")));
        rx
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        false
    }

    fn reveal_path(&self, _path: &Path) {
        // iOS doesn't have a file manager like Finder
    }

    fn open_with_system(&self, _path: &Path) {
        // Would use UIDocumentInteractionController or UIActivityViewController
    }

    fn on_quit(&self, callback: Box<dyn FnMut() -> bool>) {
        self.0.lock().quit_callback = Some(callback);
    }

    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {
        // Mobile foreground transitions are handled by the native app lifecycle.
    }

    fn on_system_sleep(&self, _callback: Box<dyn FnMut()>) {
        // Mobile background transitions are handled by the native app lifecycle.
    }

    fn on_memory_warning(&self, callback: Box<dyn FnMut()>) {
        super::ffi::set_memory_warning_callback(callback);
        super::register_memory_warning_observer();
    }

    fn hide_cursor_until_mouse_moves(&self) {
        // The native mobile UI manages pointer visibility.
    }

    fn is_cursor_visible(&self) -> bool {
        false
    }

    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {
        // iOS handles app reopening through scene lifecycle
    }

    // The floating menu reads the app's actions through get_menus on iOS.
    fn set_menus(&self, menus: Vec<Menu>, _keymap: &Keymap) {
        self.0.lock().menus = menus.into_iter().map(Menu::owned).collect();
    }

    fn get_menus(&self) -> Option<Vec<OwnedMenu>> {
        Some(self.0.lock().menus.clone())
    }

    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {
        // iOS doesn't have a dock menu
    }

    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {
        // Not applicable on iOS
    }

    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {
        // Not applicable on iOS
    }

    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {
        // Not applicable on iOS
    }

    fn app_path(&self) -> Result<PathBuf> {
        unsafe {
            let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
            let path: *mut AnyObject = msg_send![bundle, bundlePath];
            let utf8: *const i8 = msg_send![path, UTF8String];
            if utf8.is_null() {
                return Err(anyhow!("Failed to get bundle path"));
            }
            let path_str = std::ffi::CStr::from_ptr(utf8).to_str()?;
            Ok(PathBuf::from(path_str))
        }
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        let app_path = self.app_path()?;
        Ok(app_path.join(name))
    }

    fn set_cursor_style(&self, _style: CursorStyle) {
        // iOS doesn't have visible cursors (except for Apple Pencil hover on iPad)
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        true // iOS always auto-hides scrollbars
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        unsafe {
            let pasteboard: *mut AnyObject = msg_send![class!(UIPasteboard), generalPasteboard];
            if let Some(text) = item.text() {
                if let Ok(cstr) = std::ffi::CString::new(text) {
                    let ns_string: *mut AnyObject =
                        msg_send![class!(NSString), stringWithUTF8String: cstr.as_ptr()];
                    let _: () = msg_send![pasteboard, setString: ns_string];
                }
            }
        }
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        objc2::rc::autoreleasepool(|_| unsafe {
            let pasteboard: *mut AnyObject = msg_send![class!(UIPasteboard), generalPasteboard];
            if pasteboard.is_null() {
                return None;
            }
            let mut empty_string = false;
            let has_strings: Bool = msg_send![pasteboard, hasStrings];
            if has_strings.as_bool() {
                let string: *mut AnyObject = msg_send![pasteboard, string];
                if !string.is_null() {
                    let utf8: *const i8 = msg_send![string, UTF8String];
                    if !utf8.is_null() {
                        if let Ok(text) = std::ffi::CStr::from_ptr(utf8).to_str() {
                            if !text.is_empty() {
                                return Some(ClipboardItem::new_string(text.to_string()));
                            }
                            empty_string = true;
                        }
                    }
                }
            }
            let has_images: Bool = msg_send![pasteboard, hasImages];
            if has_images.as_bool() {
                if let Some(image) = read_pasteboard_image(pasteboard) {
                    return Some(ClipboardItem::new_image(&image));
                }
            }
            empty_string.then(|| ClipboardItem::new_string(String::new()))
        })
    }

    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        // Would use iOS Keychain Services
        Task::ready(Err(anyhow!("Keychain not yet implemented for iOS")))
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Err(anyhow!("Keychain not yet implemented for iOS")))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Err(anyhow!("Keychain not yet implemented for iOS")))
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {
        // iOS handles keyboard layout changes differently
    }

    fn thermal_state(&self) -> ThermalState {
        // iOS provides thermal state via ProcessInfo
        // For now, return nominal
        ThermalState::Nominal
    }

    fn on_thermal_state_change(&self, callback: Box<dyn FnMut()>) {
        self.0.lock().thermal_state_callback = Some(callback);
        // In a full implementation, we would register for
        // NSProcessInfoThermalStateDidChangeNotification
    }

    fn prevent_idle_sleep(&self, reason: &str) -> Task<Result<ActivityGuard>> {
        Task::ready(Err(anyhow!(
            "Idle sleep prevention for {reason:?} is not supported on iOS"
        )))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(IosKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }
}
