//! GraphQueueInspector on desktop: a separate, movable and resizable
//! non-modal window, 1100 x 720 at most 90% of the screen. Phones keep the
//! in-window dialog.
use super::*;

/// Each window's open inspector window, by its Desktop, and the ones opening.
#[derive(Default)]
struct Windows(BTreeMap<EntityId, (WindowHandle<QueueWindow>, FocusHandle)>, std::collections::BTreeSet<EntityId>);
impl Global for Windows {}

/// GraphQueueInspector._ready: the dialog's size, capped to 90% of `screen`.
fn window_size(screen: Size<Pixels>) -> Size<Pixels> {
    size(px(1100.).min(screen.width * 0.9), px(720.).min(screen.height * 0.9))
}

fn track_window_close_key(
    held: &mut std::collections::HashSet<String>,
    key: &str,
    was_open: bool,
    still_open: bool,
) -> bool {
    was_open && crate::palette::track_palette_close_key(held, key, still_open)
}

pub(crate) struct QueueWindow {
    desktop: WeakEntity<Desktop>,
    focus: FocusHandle,
    _observe: Option<gpui::Subscription>,
    _owner_release: Option<gpui::Subscription>,
    _activation: gpui::Subscription,
}

impl Render for QueueWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(desktop) = self.desktop.upgrade() else {
            // Its window closed: so does the inspector.
            window.remove_window();
            return div();
        };
        let keys = self.desktop.clone();
        let (dialog, choice) = desktop.update(cx, |ui, cx| (ui.history_dialog(true, cx), ui.history_choice_overlay(window, cx)));
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                let action = if e.is_held {
                    input::KeyAction::Repeat
                } else {
                    input::KeyAction::Press
                };
                let _ = keys.update(cx, |ui, cx| {
                    let was_open = ui.history_open();
                    if !was_open {
                        return;
                    }
                    let result = ui.history_key(&e.keystroke, action, cx);
                    let still_open = ui.history_open();
                    track_window_close_key(&mut ui.held, &e.keystroke.key, was_open, still_open);
                    ui.result(result, cx);
                    cx.notify();
                });
                cx.stop_propagation();
            })
            .child(dialog)
            .children(choice)
    }
}

impl Desktop {
    pub(super) fn history_field_focus(&self, cx: &Context<Self>) -> FocusHandle {
        cx.try_global::<Windows>().and_then(|w| w.0.get(&cx.entity_id()))
            .filter(|_| self.queue_windowed()).map_or_else(|| self.focus.clone(), |(_, focus)| focus.clone())
    }

    /// Whether the inspector opens as its own window (desktop pointers).
    pub(crate) fn queue_windowed(&self) -> bool {
        cfg!(not(any(target_os = "ios", target_os = "android"))) && !self.touch.enabled
    }

    /// Replays must type in the inspector's own focus tree on desktop.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub(crate) fn replay_queue_keys(
        &self,
        keys: &'static [&'static str],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let send = move |window: &mut Window, cx: &mut App| {
            for key in keys {
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
        };
        if !self.queue_windowed() {
            window.defer(cx, send);
        } else {
            let Some(&(handle, _)) = cx.try_global::<Windows>().and_then(|w| w.0.get(&cx.entity_id())) else {
                return false;
            };
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, inspector, cx| inspector.defer(cx, send));
            });
        }
        true
    }

    /// Opens the inspector's window while it is open, closes it after.
    pub(crate) fn sync_queue_window(&self, window: &Window, cx: &mut Context<Self>) {
        self.set_history_viewport(window.viewport_size());
        let id = cx.entity_id();
        let open = cx.try_global::<Windows>().and_then(|w| w.0.get(&id).map(|(handle, _)| *handle));
        let opening = cx.try_global::<Windows>().is_some_and(|w| w.1.contains(&id));
        match (self.queue_windowed() && self.history_open(), open) {
            (true, None) if !opening => {
                self.take_history_raise();
                cx.default_global::<Windows>().1.insert(id);
                let desktop = cx.weak_entity();
                let screen = window.display(cx).map_or(size(px(1280.), px(800.)), |d| d.bounds().size);
                let title = self.label("Queue Inspector");
                let center = window.bounds().center();
                let extent = window_size(screen);
                let bounds = Bounds::new(center - point(extent.width / 2., extent.height / 2.), extent);
                cx.defer(move |cx| {
                    if !desktop.upgrade().is_some_and(|entity| {
                        let ui = entity.read(cx); ui.queue_windowed() && ui.history_open()
                    }) { cx.global_mut::<Windows>().1.remove(&id); return; }
                    let options = WindowOptions {
                        #[cfg(target_os = "linux")]
                        app_id: Some(crate::DESKTOP_APP_ID.into()),
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: Some(TitlebarOptions { title: Some(title.into()), appears_transparent: false, traffic_light_position: None }),
                        is_minimizable: false,
                        ..Default::default()
                    };
                    let watched = desktop.clone();
                    let inspector_focus = cx.focus_handle();
                    let focus = inspector_focus.clone();
                    let opened = cx.open_window(options, move |window, cx| {
                        cx.new(|cx| {
                            let owner_release = watched.upgrade().map(|entity| cx.observe_release_in(&entity, window, |_, _, window, _| window.remove_window()));
                            focus.focus(window, cx);
                            let observe = watched.upgrade().map(|entity| cx.observe(&entity, |_, _, cx| cx.notify()));
                            // Closing the window closes the inspector.
                            let closing = watched.clone();
                            window.on_window_should_close(cx, move |_, cx| {
                                cx.global_mut::<Windows>().0.remove(&id);
                                let _ = closing.update(cx, |ui, cx| {
                                    ui.close_history();
                                    cx.notify();
                                });
                                true
                            });
                            let deactivated = watched.clone();
                            let activation = cx.observe_window_activation(window, move |_, window, cx| {
                                if !window.is_window_active() {
                                    crate::elastic::cancel_bar_drag(window.window_handle().window_id());
                                    let _ = deactivated.update(cx, |ui, cx| {
                                        ui.release_text_drags();
                                        ui.messages.clear_menu_for(|view| {
                                            matches!(view, crate::selectable::TextView::Delivery(_))
                                        });
                                        cx.notify();
                                    });
                                }
                            });
                            let window_id = window.window_handle().window_id();
                            cx.on_release(move |_, cx| {
                                let windows = cx.global_mut::<Windows>();
                                if windows.0.get(&id).is_some_and(|(handle, _)| handle.window_id() == window_id) {
                                    windows.0.remove(&id);
                                }
                            }).detach();
                            QueueWindow {
                                desktop: watched,
                                focus,
                                _observe: observe,
                                _owner_release: owner_release,
                                _activation: activation,
                            }
                        })
                    });
                    cx.global_mut::<Windows>().1.remove(&id);
                    match opened {
                        Ok(handle) => {
                            cx.global_mut::<Windows>().0.insert(id, (handle, inspector_focus));

                        }
                        Err(error) => eprintln!("Cannot open the Queue Inspector window: {error:#}"),
                    }
                });
            }
            (true, Some(handle)) if self.take_history_raise() => {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |view, window, cx| {
                        window.activate_window();
                        view.focus.focus(window, cx);
                    });
                });
            }
            (false, Some(handle)) => {
                cx.global_mut::<Windows>().0.remove(&id);
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, w, _| w.remove_window());
                });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    #[test]
    fn the_inspector_window_is_capped_to_the_screen() {
        assert_eq!(super::window_size(size(px(2560.), px(1440.))), size(px(1100.), px(720.)));
        assert_eq!(super::window_size(size(px(1000.), px(700.))), size(px(900.), px(630.)));
    }

    #[test]
    fn closing_the_inspector_window_records_the_close_key_for_parent_desktop() {
        use std::collections::HashSet;

        let mut held = HashSet::new();
        assert!(!super::track_window_close_key(&mut held, "escape", true, true));
        assert!(held.is_empty());
        assert!(!super::track_window_close_key(&mut held, "a", false, false));
        assert!(held.is_empty());
        assert!(super::track_window_close_key(&mut held, "escape", true, false));
        assert!(held.contains("escape"));
    }
}
