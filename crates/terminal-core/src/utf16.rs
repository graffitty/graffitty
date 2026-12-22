//! Keep input-method ranges on Unicode scalar boundaries.

use std::ops::Range;

/// Return the byte offset and actual UTF-16 offset. Round a position inside
/// a surrogate pair up to the end of that character.
pub fn boundary(text: &str, requested: usize) -> (usize, usize) {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units >= requested {
            return (byte, units);
        }
        units += ch.len_utf16();
    }
    (text.len(), units)
}

/// Return matching byte and UTF-16 ranges after clamping to the document.
pub fn range(text: &str, requested: Range<usize>) -> (Range<usize>, Range<usize>) {
    let (start, unit) = boundary(text, requested.start);
    let (len, units) = boundary(&text[start..], requested.end.saturating_sub(unit));
    (start..start + len, unit..unit + units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_returned_range_describes_the_same_text_in_both_encodings() {
        let text = "a🙂한🎵é";
        let encoded: Vec<_> = text.encode_utf16().collect();
        for start in 0..=encoded.len() + 2 {
            for end in 0..=encoded.len() + 2 {
                let (bytes, actual) = range(text, start..end);
                assert_eq!(&text[bytes], String::from_utf16(&encoded[actual]).unwrap());
            }
        }
        assert_eq!(range(text, 2..2), (5..5, 3..3));
        assert_eq!(range(text, 1..2), (1..5, 1..3));
        assert_eq!(boundary(text, usize::MAX), (text.len(), encoded.len()));
    }
}
