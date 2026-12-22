//! The on-screen keyboard's effects on the workspace, from Godot's
//! `AndroidKeyboardInsets.update_inset`.

/// A modal dialog with nothing to type into: the close confirmation, or the
/// log and Info text. Each value names one dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadOnlyDialog {
    Close,
    Text,
}

/// AndroidKeyboardInsets.update_inset: a read-only modal dialog appearing
/// while the keyboard is up hides it, so its buttons show at full size.
/// `seen` is the dialog last checked with the keyboard up; it is forgotten
/// while the keyboard is down, so raising the keyboard over an open dialog
/// hides it again. Returns the new `seen` and whether to hide the keyboard.
pub(crate) fn dismiss_for_dialog(
    seen: Option<ReadOnlyDialog>,
    dialog: Option<ReadOnlyDialog>,
    keyboard: bool,
) -> (Option<ReadOnlyDialog>, bool) {
    let dialog = dialog.filter(|_| keyboard);
    (dialog, dialog.is_some() && dialog != seen)
}

#[cfg(test)]
mod tests {
    use super::{ReadOnlyDialog::*, dismiss_for_dialog};

    #[test]
    fn a_read_only_dialog_hides_the_keyboard_once() {
        // Opening over the keyboard hides it.
        assert_eq!(dismiss_for_dialog(None, Some(Close), true), (Some(Close), true));
        // Android still reports it up for a few frames: no second hide.
        assert_eq!(dismiss_for_dialog(Some(Close), Some(Close), true), (Some(Close), false));
        // Another dialog replacing it hides it again.
        assert_eq!(dismiss_for_dialog(Some(Close), Some(Text), true), (Some(Text), true));
        // Without the keyboard nothing happens and the dialog is forgotten.
        assert_eq!(dismiss_for_dialog(Some(Close), Some(Close), false), (None, false));
        // So a keyboard raised over the open dialog closes again.
        assert_eq!(dismiss_for_dialog(None, Some(Close), true), (Some(Close), true));
        // No dialog, or a dialog with a field (None here): the keyboard stays.
        assert_eq!(dismiss_for_dialog(None, None, true), (None, false));
    }
}
