//! "Client-side dictation" in a window of its own, on a desktop. The workspace
//! stays usable beside it. A phone, touch controls and a desktop that refuses
//! the window keep the dialog over the workspace ([`super::key_dialog`]).
use super::*;
use crate::address_field::Field;
use crate::servers::key_form::{self, KeyForm, KeyFormHost};
use crate::text_box::{TextBox, TextHost};
use gpui::{KeyUpEvent, UTF16Selection};
use std::ops::Range;

const WIDTH: f32 = 480.;
/// The form's height, and two lines for why the microphone opened it.
const HEIGHT: f32 = 292.;
const REASON: f32 = 60.;

/// The app has one, whichever window asked for it: it edits this device's key.
#[derive(Default)]
struct Opened(Option<WindowHandle<KeyWindow>>);
impl gpui::Global for Opened {}

pub(crate) struct KeyWindow {
    owner: WeakEntity<Desktop>,
    window: AnyWindowHandle,
    focus: FocusHandle,
    /// None once it closes.
    form: Option<KeyForm>,
    /// Keys still down. The one that closes this window must not go on in the
    /// workspace, which gets the keyboard back.
    down: std::collections::HashSet<String>,
    _owner: gpui::Subscription,
}

impl Desktop {
    /// Moves an opened dialog to its own window.
    pub(crate) fn sync_key_window(&mut self, parent: &Window, cx: &mut Context<Self>) {
        if cfg!(any(target_os = "ios", target_os = "android")) || self.touch.enabled || self.dictation.key_embedded {
            return;
        }
        let Some(form) = self.dictation.key_form.take() else { return };
        let reason = form.reason();
        let owner = cx.entity();
        let title = self.label("Client-side dictation");
        let display = parent.display(cx).map(|display| display.id());
        cx.defer(move |cx| {
            if let Some(open) = cx.default_global::<Opened>().0
                && open.update(cx, |view, window, cx| {
                    window.activate_window();
                    view.focus.focus(window, cx);
                }).is_ok()
            {
                return;
            }
            let options = WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some(crate::DESKTOP_APP_ID.into()),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(display, size(px(WIDTH), px(HEIGHT + if reason { REASON } else { 0. })), cx))),
                window_min_size: Some(size(px(320.), px(240.))),
                display_id: display,
                titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
                is_minimizable: false,
                ..Default::default()
            };
            let desktop = owner.clone();
            let opened = cx.open_window(options, move |window, cx| {
                crate::dock::keep_dialog_size(window);
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    KeyWindow {
                        owner: desktop.downgrade(),
                        window: window.window_handle(),
                        focus,
                        form: Some(form),
                        down: Default::default(),
                        _owner: cx.observe_release_in(&desktop, window, |_, _, window, _| window.remove_window()),
                    }
                })
            });
            match opened {
                Ok(handle) => cx.global_mut::<Opened>().0 = Some(handle),
                Err(error) => owner.update(cx, |ui, cx| {
                    eprintln!("Cannot open the dictation settings window: {error:#}");
                    ui.dictation.key_embedded = true;
                    ui.dictation.key_form = Some(KeyForm::new(reason));
                    cx.notify();
                }),
            }
        });
    }
}

impl KeyWindow {
    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.down.insert(e.keystroke.key.clone());
        let action = if e.is_held { input::KeyAction::Repeat } else { input::KeyAction::Press };
        key_form::key(self, &e.keystroke, action, cx);
    }

    /// The key, unless the open model list covers it.
    fn typed(&mut self) -> Option<&mut TextBox> {
        self.form.as_mut().filter(|form| !form.model_open()).map(|form| &mut form.key)
    }

    fn field(&self) -> Option<&Field> {
        self.form.as_ref().map(|form| form.key.field())
    }
}

impl KeyFormHost for KeyWindow {
    const WINDOWED: bool = true;

    fn key_text() {}

    fn key_form(&mut self) -> Option<&mut KeyForm> {
        self.form.as_mut()
    }

    fn close_key_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        let down = std::mem::take(&mut self.down);
        let _ = self.owner.update(cx, |ui, _| ui.held.extend(down));
        let window = self.window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
    }

    fn form_label(&self, source: &str, cx: &App) -> String {
        let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
        graffitty_client_core::localization::text(locale, source).into_owned()
    }
}

impl TextHost for KeyWindow {
    type Text = ();

    fn text_box(&mut self, _: &()) -> Option<&mut TextBox> {
        self.form.as_mut().map(|form| &mut form.key)
    }

    fn focus_text(&mut self, _: &(), window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(form) = self.form.as_mut() {
            form.close_models();
        }
        self.focus.focus(window, cx);
        true
    }
}

impl Render for KeyWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().id("dictation-window").size_full().relative().track_focus(&self.focus)
            .on_key_down(cx.listener(|view, e, _, cx| view.key(e, cx)))
            .on_key_up(cx.listener(|view, e: &KeyUpEvent, _, _| {
                view.down.remove(&e.keystroke.key);
            }));
        let Some(form) = &self.form else { return root };
        window.set_window_title(&self.form_label("Client-side dictation", cx));
        let (focus, view) = (self.focus.clone(), cx.entity());
        let input = canvas(|_, _, _| (), move |bounds, _, window, cx| {
            window.handle_input(&focus, ElementInputHandler::new(bounds, view).kind(gpui::TextInputKind::Password), cx)
        });
        root.child(key_form::dialog(self, form, window, cx).child(input.absolute().size_full()))
    }
}

/// Typing the key. Enter arrives as a key press, not as text.
impl EntityInputHandler for KeyWindow {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(crate::mobile_form::text_for_range(self.field()?, range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(crate::mobile_form::selection(self.field()?))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.field()?.utf16_marked()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.typed() {
            key.marked = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.typed() {
            key.commit(range, &text.replace(['\n', '\r'], ""));
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.typed() {
            key.mark(range, text, selected);
            cx.notify();
        }
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(self.form.as_ref()?.key_bounds())
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
