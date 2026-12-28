//! Dictation._offer_key_settings: "Client-side dictation" centred over the
//! workspace (ClientDictationSettings.popup_centered), drawn by this window.
//! A desktop moves it to its own window ([`super::key_window`]).
//!
//! - It opens once the microphone has idled after a missing key
//!   ([`super::KEY_OFFER_IDLE`]); the floating controls stay beneath it.
//! - While open it takes every key and the input method's text
//!   ([`Dictation::owns_keyboard`]); Escape or Android Back cancels.
use super::*;
use crate::servers::key_form::{self, KeyForm, KeyFormHost};

gpui::actions!(edit, [ClientDictation]);

impl Dictation {
    pub(crate) fn open_settings(&mut self) {
        // An explicit visit replaces any pending missing-key prompt.
        if self.key_offer.take().is_some() {
            self.status.clear();
        }
        self.key_form.get_or_insert_with(|| KeyForm::new(false));
    }

    /// The field the keyboard types into: the key, else the transcript.
    pub(super) fn typed(&self) -> &Field {
        self.key_form.as_ref().map_or(&self.draft, |form| &form.key)
    }

    /// The key dialog is open.
    pub(crate) fn key_form_open(&self) -> bool {
        self.key_form.is_some()
    }
}

impl KeyFormHost for Desktop {
    fn key_text() -> crate::rename::DeskText {
        crate::rename::DeskText::Key
    }

    fn key_form(&mut self) -> Option<&mut KeyForm> {
        self.dictation.key_form.as_mut()
    }

    fn close_key_form(&mut self, cx: &mut Context<Self>) {
        self.dictation.key_form = None;
        cx.notify();
    }

    fn form_label(&self, source: &str, _: &App) -> String {
        self.label(source)
    }
}

impl Desktop {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(crate) fn native_dictation_key(&self) -> Option<gpui::NativeTextField> {
        let form = self.dictation.key_form.as_ref()?;
        Some(form.native_key("dictation-key".into(), self.label("API key")))
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(crate) fn select_dictation_key(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        // The key while its dialog is open, else the focused transcript.
        self.dictation.select_typed(range);
        cx.notify();
    }

    /// The dialog over the whole window, with the key's text input.
    pub(crate) fn dictation_key_dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.dictation.key_form.as_ref()?;
        Some(
            key_form::dialog(self, form, window, cx)
                .child(self.field_input(gpui::TextInputKind::Password, cx))
                .into_any_element(),
        )
    }

    /// The input method's committed text into the key; its Enter saves.
    /// False when the dialog is closed.
    pub(super) fn key_form_commit(&mut self, range: Option<std::ops::Range<usize>>, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.dictation.key_form.as_mut() else { return false };
        if form.model_open() { return true; }
        if text == "\n" && range.is_none() && form.key.marked.is_none() {
            key_form::save(self, false, cx);
            return true;
        }
        form.key.commit(range, &text.replace(['\n', '\r'], ""));
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Dictation, Field, KeyForm};

    #[test]
    fn the_key_dialog_takes_the_keyboard_from_the_transcript() {
        let mut dictation = Dictation { draft: Field::new("draft".into()), ..Dictation::default() };
        assert!(!dictation.owns_keyboard());
        assert_eq!(dictation.typed().text, "draft");
        dictation.key_offer = Some(std::time::Instant::now());
        dictation.open_settings();
        assert!(dictation.key_offer.is_none());
        dictation.key_form.as_mut().unwrap().key = crate::text_box::TextBox::new("draft key".into());
        dictation.open_settings();
        assert_eq!(dictation.typed().text, "draft key");
        dictation.key_form = Some(KeyForm::new(true));
        assert!(dictation.owns_keyboard() && dictation.key_form_open());
        // The transcript keeps its text; typing goes to the empty key.
        assert_eq!(dictation.typed().text, "");
        assert!(!dictation.bar_focused());
    }
}
