//! iOS text input handling.
//!
//! This module provides keyboard input support for iOS.
//! The window uses a native UITextView as its composition buffer so UIKit
//! supplies the full UITextInput protocol, including multistage Chinese IME.

use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{msg_send, sel};

// UITextInputTraits enum values (UIKit/UITextInputTraits.h).
const UI_KEYBOARD_TYPE_DEFAULT: isize = 0;
const UI_KEYBOARD_TYPE_URL: isize = 3;
const UI_KEYBOARD_TYPE_NUMBER_PAD: isize = 4;

const UI_AUTOCAPITALIZATION_NONE: isize = 0;
const UI_AUTOCAPITALIZATION_SENTENCES: isize = 2;

const UI_AUTOCORRECTION_DEFAULT: isize = 0;
const UI_AUTOCORRECTION_NO: isize = 1;

const UI_SPELL_CHECKING_DEFAULT: isize = 0;
const UI_SPELL_CHECKING_NO: isize = 1;

const UI_SMART_QUOTES_DEFAULT: isize = 0;
const UI_SMART_QUOTES_NO: isize = 1;

const UI_SMART_DASHES_DEFAULT: isize = 0;
const UI_SMART_DASHES_NO: isize = 1;

const UI_SMART_INSERT_DELETE_DEFAULT: isize = 0;
const UI_SMART_INSERT_DELETE_NO: isize = 1;

// iOS 17+ (UITextInlinePredictionType).
const UI_INLINE_PREDICTION_DEFAULT: isize = 0;
const UI_INLINE_PREDICTION_NO: isize = 1;

// iOS 18+ (UIWritingToolsBehavior).
const UI_WRITING_TOOLS_NONE: isize = -1;
const UI_WRITING_TOOLS_DEFAULT: isize = 0;

/// UIKit `UITextInputTraits` configuration for the hidden text view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeyboardTraits {
    pub keyboard_type: isize,
    pub secure: bool,
    pub autocapitalization: isize,
    pub autocorrection: isize,
    pub spell_checking: isize,
    pub smart_quotes: isize,
    pub smart_dashes: isize,
    pub smart_insert_delete: isize,
    pub inline_prediction: isize,
    pub writing_tools: isize,
}

impl KeyboardTraits {
    /// Traits matching a GPUI [`gpui::TextInputKind`]:
    /// - `Terminal`: disables autocorrect, autocap, spell check, smart quotes/dashes/insert-delete,
    ///   iOS 17 inline predictions, and iOS 18 Writing Tools (matching `ios_terminal_ime.m`).
    /// - `Password`: enables `secureTextEntry` and disables all smart/prediction traits.
    /// - `Number`: selects `UIKeyboardTypeNumberPad` and disables smart/prediction traits.
    /// - `Address`: selects `UIKeyboardTypeURL` and disables smart/prediction traits.
    /// - `Text`: restores normal UIKit autocorrect, sentence autocapitalization, and smart traits.
    pub(super) fn for_kind(kind: gpui::TextInputKind) -> Self {
        match kind {
            gpui::TextInputKind::Terminal => Self {
                keyboard_type: UI_KEYBOARD_TYPE_DEFAULT,
                secure: false,
                autocapitalization: UI_AUTOCAPITALIZATION_NONE,
                autocorrection: UI_AUTOCORRECTION_NO,
                spell_checking: UI_SPELL_CHECKING_NO,
                smart_quotes: UI_SMART_QUOTES_NO,
                smart_dashes: UI_SMART_DASHES_NO,
                smart_insert_delete: UI_SMART_INSERT_DELETE_NO,
                inline_prediction: UI_INLINE_PREDICTION_NO,
                writing_tools: UI_WRITING_TOOLS_NONE,
            },
            gpui::TextInputKind::Password => Self {
                keyboard_type: UI_KEYBOARD_TYPE_DEFAULT,
                secure: true,
                autocapitalization: UI_AUTOCAPITALIZATION_NONE,
                autocorrection: UI_AUTOCORRECTION_NO,
                spell_checking: UI_SPELL_CHECKING_NO,
                smart_quotes: UI_SMART_QUOTES_NO,
                smart_dashes: UI_SMART_DASHES_NO,
                smart_insert_delete: UI_SMART_INSERT_DELETE_NO,
                inline_prediction: UI_INLINE_PREDICTION_NO,
                writing_tools: UI_WRITING_TOOLS_NONE,
            },
            gpui::TextInputKind::Address => Self {
                keyboard_type: UI_KEYBOARD_TYPE_URL,
                secure: false,
                autocapitalization: UI_AUTOCAPITALIZATION_NONE,
                autocorrection: UI_AUTOCORRECTION_NO,
                spell_checking: UI_SPELL_CHECKING_NO,
                smart_quotes: UI_SMART_QUOTES_NO,
                smart_dashes: UI_SMART_DASHES_NO,
                smart_insert_delete: UI_SMART_INSERT_DELETE_NO,
                inline_prediction: UI_INLINE_PREDICTION_NO,
                writing_tools: UI_WRITING_TOOLS_NONE,
            },
            gpui::TextInputKind::Number => Self {
                keyboard_type: UI_KEYBOARD_TYPE_NUMBER_PAD,
                secure: false,
                autocapitalization: UI_AUTOCAPITALIZATION_NONE,
                autocorrection: UI_AUTOCORRECTION_NO,
                spell_checking: UI_SPELL_CHECKING_NO,
                smart_quotes: UI_SMART_QUOTES_NO,
                smart_dashes: UI_SMART_DASHES_NO,
                smart_insert_delete: UI_SMART_INSERT_DELETE_NO,
                inline_prediction: UI_INLINE_PREDICTION_NO,
                writing_tools: UI_WRITING_TOOLS_NONE,
            },
            gpui::TextInputKind::Text => Self {
                keyboard_type: UI_KEYBOARD_TYPE_DEFAULT,
                secure: false,
                autocapitalization: UI_AUTOCAPITALIZATION_SENTENCES,
                autocorrection: UI_AUTOCORRECTION_DEFAULT,
                spell_checking: UI_SPELL_CHECKING_DEFAULT,
                smart_quotes: UI_SMART_QUOTES_DEFAULT,
                smart_dashes: UI_SMART_DASHES_DEFAULT,
                smart_insert_delete: UI_SMART_INSERT_DELETE_DEFAULT,
                inline_prediction: UI_INLINE_PREDICTION_DEFAULT,
                writing_tools: UI_WRITING_TOOLS_DEFAULT,
            },
        }
    }
}

/// Configure the public UITextInputTraits properties on the native text view.
///
/// UIKit can implement these selectors through Objective-C forwarding rather
/// than entries in UITextView's method table. objc2's debug msg_send! verifier
/// rejects those valid messages before the runtime can forward them. Restrict
/// direct dispatch to known setters with their exact ABI (`void (id, SEL, NSInteger)`
/// or `void (id, SEL, BOOL)`), guarding iOS version-specific selectors with
/// `respondsToSelector:`.
///
/// # Safety
/// `view` must be a live UITextView, accessed on the UIKit main thread.
pub(super) unsafe fn configure_keyboard_traits(view: *mut AnyObject, traits: KeyboardTraits) {
    let send_int: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, isize) =
        unsafe { std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn()) };
    let send_bool: unsafe extern "C-unwind" fn(*mut AnyObject, Sel, Bool) =
        unsafe { std::mem::transmute(objc2::ffi::objc_msgSend as unsafe extern "C-unwind" fn()) };

    unsafe {
        let set_int_if_supported = |selector: Sel, value: isize| {
            let responds: Bool = msg_send![view, respondsToSelector: selector];
            if responds.as_bool() {
                send_int(view, selector, value);
            }
        };

        send_int(view, sel!(setKeyboardType:), traits.keyboard_type);
        send_int(view, sel!(setAutocorrectionType:), traits.autocorrection);
        send_int(view, sel!(setAutocapitalizationType:), traits.autocapitalization);

        let responds_secure: Bool = msg_send![view, respondsToSelector: sel!(setSecureTextEntry:)];
        if responds_secure.as_bool() {
            send_bool(view, sel!(setSecureTextEntry:), Bool::new(traits.secure));
        }

        set_int_if_supported(sel!(setSpellCheckingType:), traits.spell_checking);
        set_int_if_supported(sel!(setSmartQuotesType:), traits.smart_quotes);
        set_int_if_supported(sel!(setSmartDashesType:), traits.smart_dashes);
        set_int_if_supported(sel!(setSmartInsertDeleteType:), traits.smart_insert_delete);
        set_int_if_supported(sel!(setInlinePredictionType:), traits.inline_prediction);
        set_int_if_supported(sel!(setWritingToolsBehavior:), traits.writing_tools);

        // With a hardware keyboard, an iPad draws a bar of undo and paste buttons
        // over the bottom of the window. The app has its own controls there.
        let assistant: *mut AnyObject = msg_send![view, inputAssistantItem];
        if !assistant.is_null() {
            let none: *mut AnyObject = msg_send![objc2::class!(NSArray), array];
            let _: () = msg_send![assistant, setLeadingBarButtonGroups: none];
            let _: () = msg_send![assistant, setTrailingBarButtonGroups: none];
        }
    }
}

/// NSRange uses UTF-16 code units, matching GPUI's platform input handler.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct ObjcNSRange {
    pub location: usize,
    pub length: usize,
}

impl ObjcNSRange {
    pub(super) fn within_utf16(self, text: &str) -> Option<std::ops::Range<usize>> {
        let end = self.location.checked_add(self.length)?;
        (end <= text.encode_utf16().count()).then_some(self.location..end)
    }
}

unsafe impl objc2::encode::Encode for ObjcNSRange {
    const ENCODING: objc2::encode::Encoding = objc2::encode::Encoding::Struct(
        "_NSRange",
        &[
            <usize as objc2::encode::Encode>::ENCODING,
            <usize as objc2::encode::Encode>::ENCODING,
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::ObjcNSRange;

    #[test]
    fn marked_selection_uses_utf16_units_and_rejects_absent_or_invalid_ranges() {
        let text = "한😀";
        let range = |location, length| ObjcNSRange { location, length }.within_utf16(text);
        assert_eq!(range(1, 2), Some(1..3));
        assert_eq!(range(3, 0), Some(3..3));
        assert_eq!(range(2, 2), None);
        assert_eq!(range(isize::MAX as usize, 0), None);
        assert_eq!(range(usize::MAX, 1), None);
    }
}
