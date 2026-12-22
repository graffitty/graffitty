//! Report the range actually returned to the input method, including
//! adjustments at surrogate pairs and the end of a server form field.

use crate::address_field::Field;
use gpui::UTF16Selection;
use std::ops::Range;

pub(crate) fn text_for_range(
    field: &Field,
    range: Range<usize>,
    adjusted: &mut Option<Range<usize>>,
) -> String {
    let (text, actual) = field.utf16_text(range);
    *adjusted = Some(actual);
    text
}

pub(crate) fn selection(field: &Field) -> UTF16Selection {
    let (range, reversed) = field.utf16_selection();
    UTF16Selection { range, reversed }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_text_reports_the_returned_utf16_range() {
        let field = Field::new("a🙂b".into());
        for (requested, expected, actual) in [
            (0..1, "a", 0..1),
            (1..3, "🙂", 1..3),
            (2..2, "", 3..3),
            (1..2, "🙂", 1..3),
            (3..4, "b", 3..4),
            (4..4, "", 4..4),
            (9..12, "", 4..4),
        ] {
            let mut adjusted = None;
            assert_eq!(text_for_range(&field, requested, &mut adjusted), expected);
            assert_eq!(adjusted, Some(actual));
        }
    }

    #[test]
    fn form_selection_preserves_the_leading_caret() {
        let mut field = Field::new("한🙂é".into());
        field.anchor = field.text.len();
        field.caret = "한".len();
        let backwards = selection(&field);
        assert_eq!(backwards.range, 1..4);
        assert!(backwards.reversed);
        std::mem::swap(&mut field.anchor, &mut field.caret);
        let forwards = selection(&field);
        assert_eq!(forwards.range, 1..4);
        assert!(!forwards.reversed);
    }
}
