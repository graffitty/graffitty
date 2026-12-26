//! Which text box of the workspace window a click belongs to.
use super::*;
use crate::servers::key_form::KeyFormHost;
use crate::text_box::{Hit, TextBox, TextHost, line, mouse};

/// The dialog editor holds one box at a time: a press on another box of the
/// dialog switches to it first.
#[derive(Clone)]
pub(crate) enum DeskText {
    /// The dictation API key.
    Key,
    /// The checkpoint dialog's name.
    Checkpoint,
    /// A Queue Inspector field and the value it shows.
    Queue(&'static str, String),
    /// The box being edited.
    Editor,
    /// The other box of a dialog with two.
    Pair,
    Effect(EffectField),
    Session(SessionField),
    Form(usize),
    Binding(mouse_bindings::Slot),
}

impl TextHost for Desktop {
    type Text = DeskText;

    fn text_box(&mut self, text: &DeskText) -> Option<&mut TextBox> {
        match text {
            DeskText::Key => self.key_form().map(|form| &mut form.key),
            DeskText::Checkpoint => self.checkpoints.name_box(),
            DeskText::Queue(command, _) => self.queue_box(command),
            _ => self.editor.as_mut().map(|editor| {
                editor.set_limits();
                &mut editor.input
            }),
        }
    }

    fn focus_text(&mut self, text: &DeskText, win: &mut Window, cx: &mut Context<Self>) -> bool {
        match text {
            DeskText::Key => {
                if let Some(form) = self.key_form() {
                    form.close_models();
                }
                return true;
            }
            DeskText::Checkpoint => return self.checkpoints.focus_name(),
            DeskText::Queue(command, value) => {
                self.focus_queue_box(command, value, win, cx);
                return !self.queue_box_busy();
            }
            DeskText::Editor => self.commit_active_preedit(win, cx),
            DeskText::Pair => self.switch_pair_field(win, cx),
            DeskText::Effect(next) => self.switch_effect_field(*next, win, cx),
            DeskText::Session(next) => self.switch_session_field(*next, win, cx),
            DeskText::Form(next) => self.switch_form_field(*next, win, cx),
            DeskText::Binding(next) => self.switch_binding_field(*next),
        }
        self.editor.as_ref().is_some_and(|editor| !editor.read_only())
    }

    fn text_edited(&mut self, text: &DeskText, before: TextBox, _: &mut Context<Self>) {
        match text {
            DeskText::Key | DeskText::Checkpoint => {}
            DeskText::Queue(..) => self.queue_box_edited(before),
            _ => {
                if let Some(editor) = &mut self.editor {
                    editor.message = None;
                }
            }
        }
    }
}

impl Desktop {
    /// A box of the open dialog that is not being edited: `element` with
    /// `text`, or with `hint` while it is empty.
    pub(crate) fn resting_box(&self, element: Stateful<Div>, text: &str, hint: Option<&str>, to: DeskText, cx: &mut Context<Self>) -> Stateful<Div> {
        let (drawn, hit) = line(text, hint.map(|hint| self.label(hint)), None);
        self.resting(element.child(drawn), hit, to, cx)
    }

    pub(super) fn resting(&self, element: Stateful<Div>, hit: Hit, to: DeskText, cx: &mut Context<Self>) -> Stateful<Div> {
        let tapped = to.clone();
        mouse(element.cursor_text(), to, None, false, hit, cx)
            // A phone switches on a tap, so a scroll over a box does not.
            .when(cfg!(any(target_os = "ios", target_os = "android")), |element| {
                element.on_click(cx.listener(move |ui, _, win, cx| {
                    ui.focus_text(&tapped, win, cx);
                    cx.notify();
                }))
            })
    }
}
