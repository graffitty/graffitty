/// Whether a native form field may become first responder now. Under a
/// toast (pointer coverage) the hidden field takes focus and typing, so it
/// stays the one keyboard owner, Return included. A modal over it
/// (`blocked`) keeps the focus it has but takes none, so no keyboard rises
/// over the modal (Android `FormField.keyboard`). form_field.m defers a
/// refused request until the modal closes.
fn form_focus_now(blocked: bool, first_responder: bool) -> bool {
    !blocked || first_responder
}

/// What `gpui_form_update` does with a field's focus request after an update.
#[derive(Debug, PartialEq, Clone, Copy)]
#[repr(u8)]
enum FormFocusStep {
    /// No request, or a modal still blocks it.
    Stay = 0,
    /// The modal closed over a deferred request: `resume_form_focus`.
    Resume = 1,
    /// A new field takes the request now, toast or not.
    Focus = 2,
}

fn form_focus_step(fresh: bool, blocked: bool, pending: bool) -> FormFocusStep {
    match (pending && !blocked, fresh) {
        (false, _) => FormFocusStep::Stay,
        (true, false) => FormFocusStep::Resume,
        (true, true) => FormFocusStep::Focus,
    }
}

/// Whether scratch's first-responder state represents an active keyboard that
/// a newly mounted form field should inherit directly. A hidden terminal-only
/// IME responder (`scratch_ime_only`, zero-height `inputView`) must not
/// transfer focus and pop up a full software keyboard on its own.
fn scratch_transfers_focus(scratch_first_responder: bool, scratch_ime_only: bool) -> bool {
    scratch_first_responder && !scratch_ime_only
}

// `GPUIFormField becomeFirstResponder`, on the main thread.
#[unsafe(no_mangle)]
extern "C" fn gpui_form_focus_now(blocked: bool, first_responder: bool) -> bool {
    form_focus_now(blocked, first_responder)
}

// `gpui_form_update`, on the main thread.
#[unsafe(no_mangle)]
extern "C" fn gpui_form_focus_step(fresh: bool, blocked: bool, pending: bool) -> u8 {
    form_focus_step(fresh, blocked, pending) as u8
}

// `gpui_form_update`, on the main thread.
#[unsafe(no_mangle)]
extern "C" fn gpui_scratch_transfers_focus(
    scratch_first_responder: bool,
    scratch_ime_only: bool,
) -> bool {
    scratch_transfers_focus(scratch_first_responder, scratch_ime_only)
}
