//! Partition a terminal row before shaping. Positions, colors and blink phases
//! are applied by the painter, so camera changes can reuse the partition.
use graffitty_protocol::Cell;

/// A cursor splits a ligature even during the off phase of its blink.
pub fn can_join_ascii(codepoint: u32, at_cursor: bool) -> bool {
    !at_cursor && (0x20..=0x7e).contains(&codepoint)
}

/// Return the text and cell width, advancing the caller to the next run.
/// The adapter supplies font, decoration and displacement boundaries.
pub fn take_run(
    cells: &[Cell],
    index: &mut usize,
    cursor: Option<u16>,
    group: bool,
    mut joins: impl FnMut(u16, char, char) -> bool,
) -> (String, u16) {
    let Cell(col, width, glyph, fg, bg, flags) = &cells[*index];
    *index += 1;
    let mut text = glyph.clone();
    let mut count = *width;
    if group
        && *width == 1
        && glyph.len() == 1
        && can_join_ascii(glyph.as_bytes()[0] as u32, Some(*col) == cursor)
    {
        let first = glyph.as_bytes()[0] as char;
        while let Some(Cell(c, 1, s, f, b, bits)) = cells.get(*index) {
            if col.checked_add(count) != Some(*c)
                || s.len() != 1
                || !can_join_ascii(s.as_bytes()[0] as u32, Some(*c) == cursor)
                || (f, b, bits) != (fg, bg, flags)
                || !joins(*c, first, s.as_bytes()[0] as char)
                || count == u16::MAX
            {
                break;
            }
            text.push_str(s);
            count += 1;
            *index += 1;
        }
    }
    (text, count)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cell(x: u16, glyph: &str) -> Cell {
        Cell(x, 1, glyph.into(), "white".into(), "black".into(), 0)
    }

    #[test]
    fn cursor_and_adapter_boundaries_split_ligatures() {
        let cells = (0..6).map(|i| cell(i, "=")).collect::<Vec<_>>();
        let mut i = 0;
        for expected in ["==", "=", "=", "=="] {
            let (text, width) = take_run(&cells, &mut i, Some(2), true, |c, _, _| c != 4);
            assert_eq!(text, expected);
            assert_eq!(width as usize, expected.len());
        }
        assert_eq!(i, cells.len());
    }

    #[test]
    fn preserve_sparse_wide_composed_and_styled_cells() {
        let mut cells = vec![
            cell(0, "a"),
            cell(2, "b"),
            cell(3, "c"),
            cell(4, "한"),
            cell(6, "é"),
            cell(7, "x"),
            cell(8, "y"),
        ];
        cells[2].5 = 1;
        cells[3].1 = 2;
        let mut i = 0;
        for cell in &cells {
            let (text, width) = take_run(&cells, &mut i, None, cell.0 < 7, |_, _, _| true);
            assert_eq!((text, width), (cell.2.clone(), cell.1));
        }
    }
}
