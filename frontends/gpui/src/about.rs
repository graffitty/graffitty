use super::*;

#[cfg(target_os = "macos")]
gpui::actions!(application, [About, Hide, HideOthers, ShowAll, Quit]);

#[cfg(target_os = "macos")]
pub(super) fn application_name() -> String {
    use objc2_foundation::{NSBundle, NSProcessInfo, NSString};
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("CFBundleName"))
        .and_then(|value| value.downcast::<NSString>().ok())
        .unwrap_or_else(|| NSProcessInfo::processInfo().processName())
        .to_string()
}

#[cfg(target_os = "macos")]
pub(super) fn register(cx: &mut App) {
    cx.on_request_quit(request_quit);
    cx.on_action(|_: &Quit, cx| cx.defer(request_quit));
    cx.on_action(|_: &About, cx| cx.defer(|cx| {
        let stack = cx.window_stack().unwrap_or_default();
        if let Some(owner) = cx.active_window().into_iter().chain(stack).chain(cx.windows())
            .find_map(|handle| handle.downcast::<Desktop>())
        {
            let _ = owner.update(cx, |ui, window, cx| {
                window.activate_window();
                ui.show_about(cx);
            });
        }
    }));
}

#[cfg(target_os = "macos")]
fn request_quit(cx: &mut App) {
    let stack = cx.window_stack().unwrap_or_default();
    let mut desktops = Vec::new();
    for handle in cx.active_window().into_iter().chain(stack).chain(cx.windows()).filter_map(|w| w.downcast::<Desktop>()) {
        if !desktops.contains(&handle) {
            desktops.push(handle);
        }
    }
    let owns_server = desktops.iter().any(|w| w.read(cx).is_ok_and(|ui| ui.owns_any_server()));
    // Keep the prompt on one window. A local connection can also offer Kill Server.
    let owner = desktops.iter().copied().find(|w| w.read(cx).is_ok_and(|ui| ui.pending_close == Some(close::Target::Application)))
        .or_else(|| desktops.iter().copied().find(|w| w.read(cx).is_ok_and(|ui| ui.can_close_local_server())))
        .or_else(|| desktops.iter().copied().find(|w| w.read(cx).is_ok_and(|ui| !ui.messages.server_lost())));
    let owner = owner.or_else(|| owns_server.then(|| desktops[0]));
    let Some(owner) = owner else { cx.quit(); return };
    for handle in desktops {
        let _ = handle.update(cx, |ui, window, cx| {
            if handle == owner {
                window.activate_window();
                if ui.pending_close != Some(close::Target::Application) {
                    ui.prompt_application_quit(owns_server, cx);
                }
            } else {
                ui.pending_close = None;
                cx.notify();
            }
        });
    }
}
