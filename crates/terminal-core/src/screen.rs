//! Font- and GUI-independent terminal state. The frontend alone shapes glyphs.
pub use graffitty_protocol::{Cell, Frame};
pub use libghostty_vt::style::Underline;
use libghostty_vt::{
    Terminal,
    render::{CellIterator, CursorVisualStyle, RenderState, RowIterator},
    screen::CellWide,
    style::{RgbColor, StyleColor},
    terminal::{Mode, ModeKind},
};
use std::collections::BTreeMap;

/// Per-cell underline style, resolved SGR 58 underline RGB color, and SGR 53
/// overline flag beyond `graffitty_protocol::Cell`'s compact 6-tuple.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellDecoration {
    pub underline: Underline,
    pub underline_color: Option<[u8; 3]>,
    pub overline: bool,
}

/// Sparse per-cell decorations keyed by `(row, column)`.
pub type Decorations = BTreeMap<(u16, u16), CellDecoration>;

pub const INPUT_MODES: [u16; 13] = [
    1, 9, 66, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1015, 1016, 2004,
];
fn hex(c: RgbColor) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut color = String::with_capacity(7);
    color.push('#');
    for channel in [c.r, c.g, c.b] {
        color.push(DIGITS[usize::from(channel >> 4)] as char);
        color.push(DIGITS[usize::from(channel & 15)] as char);
    }
    color
}
pub fn snapshot(
    vt: &Terminal<'_, '_>,
    columns: u16,
    rows: u16,
    exited: bool,
) -> Result<Frame, Box<dyn std::error::Error>> {
    snapshot_with_decorations(vt, columns, rows, exited).map(|(frame, _)| frame)
}

pub fn snapshot_with_decorations(
    vt: &Terminal<'_, '_>,
    columns: u16,
    rows: u16,
    exited: bool,
) -> Result<(Frame, Decorations), Box<dyn std::error::Error>> {
    let mut render = RenderState::new()?;
    let view = render.update(vt)?;
    snapshot_from_view(vt, &view, columns, rows, exited)
}

/// Build the frame from the same render snapshot the caller uses for cursor metadata.
pub fn snapshot_from_view(
    vt: &Terminal<'_, '_>,
    view: &libghostty_vt::render::Snapshot<'_, '_>,
    columns: u16,
    rows: u16,
    exited: bool,
) -> Result<(Frame, Decorations), Box<dyn std::error::Error>> {
    snapshot_rows(vt, view, columns, rows, exited, None).map(|(frame, decorations, _)| (frame, decorations))
}

/// Undecorated cells from a single live viewport. The caller owns the render
/// state and must clear both together when replacing the terminal or viewport.
#[derive(Default)]
pub struct SnapshotRows {
    lines: Vec<Vec<Cell>>,
    decorations: Decorations,
    colors: Option<(RgbColor, RgbColor, [RgbColor; 256])>,
}

impl SnapshotRows {
    /// A returned frame can acquire highlights, labels and held-pane owners.
    /// Reuse only rows whose complete contents still match the base.
    pub fn snapshot(
        &mut self,
        vt: &Terminal<'_, '_>,
        view: &libghostty_vt::render::Snapshot<'_, '_>,
        columns: u16,
        rows: u16,
        exited: bool,
        donor: Option<Frame>,
    ) -> Result<(Frame, Decorations), Box<dyn std::error::Error>> {
        if view.dirty()? == libghostty_vt::render::Dirty::Full {
            // Continuous scrolling should never clone a whole frame.
            *self = Self::default();
            return snapshot_from_view(vt, view, columns, rows, exited);
        }
        let (frame, decorations, built) =
            snapshot_rows(vt, view, columns, rows, exited, Some(self))?;
        Ok(self.publish(frame, decorations, built, donor))
    }

    fn publish(
        &mut self,
        mut frame: Frame,
        decorations: Decorations,
        built: usize,
        donor: Option<Frame>,
    ) -> (Frame, Decorations) {
        // A page rewrite should pay for one full build. Hand it out directly
        // when keeping a base would also copy most of the rows.
        if built * 2 > frame.lines.len() {
            let matches = donor.as_ref().map_or(0, |old| {
                frame.lines.iter().zip(&old.lines).filter(|(a, b)| a == b).count()
            });
            if matches * 2 < frame.lines.len() {
                *self = Self::default();
                return (frame, decorations);
            }
        }
        self.lines = std::mem::take(&mut frame.lines);
        self.decorations = decorations;
        let mut spare = donor.into_iter().flat_map(|frame| frame.lines);
        frame.lines = self.lines.iter().map(|line| match spare.next() {
            Some(old) if old == *line => old,
            _ => line.clone(),
        }).collect();
        (frame, self.decorations.clone())
    }
}

fn snapshot_rows(
    vt: &Terminal<'_, '_>,
    view: &libghostty_vt::render::Snapshot<'_, '_>,
    columns: u16,
    rows: u16,
    exited: bool,
    cache: Option<&mut SnapshotRows>,
) -> Result<(Frame, Decorations, usize), Box<dyn std::error::Error>> {
    let mut row_iter = RowIterator::new()?;
    let mut cell_iter = CellIterator::new()?;
    let colors = view.colors()?;
    // Palette for resolving SGR 58 underline color indexes.
    let palette = vt.color_palette().ok();
    let mut frame = Frame {
        columns,
        rows,
        foreground: hex(colors.foreground),
        background: hex(colors.background),
        title: String::from_utf8_lossy(vt.title().unwrap_or(b"")).into_owned(),
        exited,
        font_size: 18,
        cursor: vec![],
        cursor_color: colors.cursor.map(hex),
        cursor_style: match view.cursor_visual_style()? {
            CursorVisualStyle::Bar => 6,
            CursorVisualStyle::Underline => 4,
            _ => 2,
        } - u8::from(view.cursor_blinking()?),
        input_modes: INPUT_MODES
            .into_iter()
            .filter(|n| vt.mode(Mode::new(*n, ModeKind::Dec)).unwrap_or(false))
            .collect(),
        kitty_keys: vt
            .kitty_keyboard_flags()
            .map(|f| f.bits() as u32)
            .unwrap_or(0),
        lines: vec![],
    };
    if !exited
        && view.cursor_visible()?
        && let Some(pos) = view.cursor_viewport()?
    {
        frame.cursor = vec![pos.x.saturating_sub(pos.at_wide_tail as u16), pos.y];
    }
    let mut decorations = Decorations::new();
    let mut ri = row_iter.update(view)?;
    let mut built = 0;
    let mut incremental = false;
    if let Some(cache) = cache {
        let key = palette.as_ref().map(|p| (colors.foreground, colors.background, p.0));
        if key.is_some() && key == cache.colors && cache.lines.len() == usize::from(rows) {
            frame.lines = std::mem::take(&mut cache.lines);
            decorations = std::mem::take(&mut cache.decorations);
            incremental = true;
        }
        cache.colors = key;
    }
    loop {
        let (row_idx, row) = if incremental {
            let Some(pair) = ri.next_dirty() else { break };
            pair
        } else {
            let Some(row) = ri.next() else { break };
            (frame.lines.len() as u16, row)
        };
        if incremental && !decorations.is_empty() {
            decorations.retain(|&(y, _), _| y != row_idx);
        }
        let mut ci = cell_iter.update(row)?;
        let mut line = vec![];
        let mut column = 0;
        while let Some(cell) = ci.next() {
            let mut fg = cell.fg_color()?.unwrap_or(colors.foreground);
            let mut bg = cell.bg_color()?.unwrap_or(colors.background);
            let style = cell.style()?;
            if style.inverse {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut chars = vec!['\0'; cell.graphemes_len()? as usize];
            let text = if !chars.is_empty() && !style.invisible {
                cell.graphemes_buf(&mut chars)?;
                chars.iter().collect()
            } else {
                String::new()
            };
            let bits = style.bold as u8
                | (style.italic as u8) << 1
                | (style.faint as u8) << 2
                | ((style.underline != Underline::None) as u8) << 3
                | (style.strikethrough as u8) << 4
                | (style.blink as u8) << 5
                | (style.overline as u8) << 6;
            let width = if matches!(cell.raw_cell().and_then(|c| c.wide()), Ok(CellWide::Wide)) {
                2
            } else {
                1
            };
            if style.underline != Underline::None || style.overline {
                let underline_color = match style.underline_color {
                    StyleColor::Rgb(c) => Some([c.r, c.g, c.b]),
                    StyleColor::Palette(i) => palette.as_ref().map(|p| {
                        let c = p.0[i.0 as usize];
                        [c.r, c.g, c.b]
                    }),
                    StyleColor::None => None,
                };
                decorations.insert(
                    (row_idx, column),
                    CellDecoration {
                        underline: style.underline,
                        underline_color,
                        overline: style.overline,
                    },
                );
            }
            if !text.is_empty() || bg != colors.background || style.underline != Underline::None || style.overline || style.strikethrough {
                line.push(Cell(column, width, text, hex(fg), hex(bg), bits));
            }
            column += 1;
        }
        if incremental {
            let Some(slot) = frame.lines.get_mut(usize::from(row_idx)) else {
                return snapshot_rows(vt, view, columns, rows, exited, None);
            };
            *slot = line;
        } else {
            frame.lines.push(line);
        }
        built += 1;
    }
    Ok((frame, decorations, built))
}
fn sgr(color: &str, foreground: bool) -> String {
    let rgb = color.strip_prefix('#').filter(|digits| digits.len() == 6)
        .and_then(|digits| u32::from_str_radix(digits, 16).ok()).unwrap_or(0);
    format!(
        "{};2;{};{};{}",
        if foreground { 38 } else { 48 },
        rgb >> 16,
        (rgb >> 8) & 255,
        rgb & 255
    )
}
pub fn presentation(frame: &Frame, old: Option<&Frame>) -> (bool, Vec<u8>) {
    let reset = old.is_none_or(|f| f.columns != frame.columns || f.rows != frame.rows
        || f.foreground != frame.foreground || f.background != frame.background);
    let mut text = format!(
        "\x1b[?6l\x1b[4l\x1b[?7l\x1b[0m\x1b]10;{}\x07\x1b]11;{}\x07",
        frame.foreground, frame.background
    );
    if reset || old.is_some_and(|f| f.cursor_color != frame.cursor_color) {
        match &frame.cursor_color {
            Some(color) => text.push_str(&format!("\x1b]12;{color}\x07")),
            None => text.push_str("\x1b]112\x07"),
        }
    }
    if reset {
        text.push_str("\x1b[2J");
    }
    for (row, line) in frame.lines.iter().enumerate() {
        if !reset && old.and_then(|f| f.lines.get(row)) == Some(line) {
            continue;
        }
        text.push_str(&format!("\x1b[{};1H\x1b[0m\x1b[2K", row + 1));
        let mut next = 0;
        let mut previous = String::new();
        for Cell(col, width, glyph, fg, bg, bits) in line {
            if glyph.is_empty() && *col < next {
                continue;
            }
            let mut style = format!(
                "0;{};{}",
                if *fg == frame.foreground {
                    "39".into()
                } else {
                    sgr(fg, true)
                },
                if *bg == frame.background {
                    "49".into()
                } else {
                    sgr(bg, false)
                }
            );
            for (bit, code) in [(1, 1), (2, 3), (4, 2), (8, 4), (16, 9), (32, 5), (64, 53)] {
                if bits & bit != 0 {
                    style.push_str(&format!(";{code}"));
                }
            }
            if *col != next {
                text.push_str(&format!("\x1b[{};{}H", row + 1, col + 1));
            }
            if style != previous {
                text.push_str(&format!("\x1b[{style}m"));
            }
            text.push_str(if glyph.is_empty() { " " } else { glyph });
            previous = style;
            next = col + width;
        }
    }
    text.push_str(&format!("\x1b[0m\x1b[?7h\x1b[{} q", frame.cursor_style));
    if frame.cursor.len() == 2 {
        text.push_str(&format!(
            "\x1b[{};{}H\x1b[?25h",
            frame.cursor[1] + 1,
            frame.cursor[0] + 1
        ));
    } else {
        text.push_str("\x1b[?25l");
    }
    for mode in INPUT_MODES {
        text.push_str(&format!(
            "\x1b[?{}{}",
            mode,
            if frame.input_modes.contains(&mode) {
                'h'
            } else {
                'l'
            }
        ));
    }
    text.push_str(&format!("\x1b[={}u", frame.kitty_keys));
    (reset, text.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_rewrite_hands_out_the_built_rows_without_cloning() {
        let mut vt = crate::new_vt(12, 4, 100).unwrap();
        vt.vt_write(b"old\r\nold\r\nold\r\nold");
        let donor = snapshot(&vt, 12, 4, false).unwrap();
        vt.vt_write(b"\x1b[Hnew\r\nnew\r\nnew\r\nnew");
        let (page, decorations) = snapshot_with_decorations(&vt, 12, 4, false).unwrap();
        let text = page.lines[0][0].2.as_ptr();
        let mut cache = SnapshotRows::default();
        let (shown, _) = cache.publish(page, decorations, 4, Some(donor));
        assert_eq!(shown.lines[0][0].2.as_ptr(), text);
        assert!(cache.lines.is_empty());

        let mut state = RenderState::new().unwrap();
        state.update(&vt).unwrap().clean().unwrap();
        vt.vt_write(b"\x1b[HX");
        let view = state.update(&vt).unwrap();
        let (next, _) = cache.snapshot(&vt, &view, 12, 4, false, Some(shown)).unwrap();
        assert!(next == snapshot(&vt, 12, 4, false).unwrap());
        assert_eq!(next.lines[0][0].2, "X");
    }

    #[test]
    fn snapshot_preserves_resolved_colors_and_skips_default_blanks() {
        let mut vt = crate::new_vt(12, 2, 100).unwrap();
        vt.vt_write(b"\x1b]10;#abcdef\x07\x1b]11;#123456\x07");
        vt.vt_write(b"A\x1b[7mB\x1b[0;38;5;196mC\x1b[38;2;1;15;128mD");
        // Concealed text leaves an empty cell. Only a distinct background survives.
        vt.vt_write(b"\x1b[8;48;2;18;52;86mE\x1b[48;2;18;52;87mF");
        let frame = snapshot(&vt, 12, 2, false).unwrap();
        let cells: Vec<_> = frame.lines[0].iter()
            .map(|c| (c.0, c.2.as_str(), c.3.as_str(), c.4.as_str()))
            .collect();
        assert_eq!(cells, [
            (0, "A", "#abcdef", "#123456"),
            (1, "B", "#123456", "#abcdef"),
            (2, "C", "#ff0000", "#123456"),
            (3, "D", "#010f80", "#123456"),
            (5, "", "#010f80", "#123457"),
        ]);
        assert!(frame.lines[1].is_empty());
    }

    #[test]
    fn sgr_uses_black_for_invalid_frame_colors() {
        for color in ["", "색상", "#gggggg"] {
            assert_eq!(sgr(color, true), "38;2;0;0;0");
            assert_eq!(sgr(color, false), "48;2;0;0;0");
        }
        assert_eq!(sgr("#0180ff", false), "48;2;1;128;255");
    }

    #[test]
    fn decorated_spaces_survive_presentation_after_a_default_color_change() {
        let mut server = crate::new_vt(12, 2, 10).unwrap();
        let mut client = crate::new_vt(12, 2, 10).unwrap();
        crate::theme::Queries::new(&mut server).unwrap();
        crate::theme::Queries::new(&mut client).unwrap();
        server.vt_write(b"\x1b[53m \x1b[0;4m \x1b[0;9m \x1b[0mX");
        let before = snapshot(&server, 12, 2, false).unwrap();
        let bits: Vec<_> = before.lines[0].iter().take(3).map(|cell| cell.5).collect();
        assert_eq!(bits, [64, 8, 16]);
        client.vt_write(&presentation(&before, None).1);
        let mut previous = before;
        for change in [b"\x1b]11;#123456\x07", b"\x1b]10;#abcdef\x07"] {
            server.vt_write(change);
            let after = snapshot(&server, 12, 2, false).unwrap();
            let (reset, bytes) = presentation(&after, Some(&previous));
            assert!(reset);
            client.vt_write(&bytes);
            let replay = snapshot(&client, 12, 2, false).unwrap();
            assert_eq!(replay.background, after.background);
            assert_eq!(replay.foreground, after.foreground);
            assert_eq!(serde_json::to_value(replay.lines).unwrap(), serde_json::to_value(&after.lines).unwrap());
            previous = after;
        }
    }

    #[test]
    fn cursor_only_changes_roundtrip() {
        let mut server = crate::new_vt(80, 24, 100).unwrap();
        let mut client = crate::new_vt(80, 24, 100).unwrap();
        let mut previous = None;
        for style in [6, 2, 5, 1, 4, 3] {
            server.vt_write(format!("\x1b[{style} q").as_bytes());
            let frame = snapshot(&server, 80, 24, false).unwrap();
            client.vt_write(&presentation(&frame, previous.as_ref()).1);
            assert_eq!(
                snapshot(&client, 80, 24, false).unwrap().cursor_style,
                style
            );
            client.vt_write(&crate::checkpoint::capture(&server).unwrap());
            assert_eq!(
                snapshot(&client, 80, 24, false).unwrap().cursor_style,
                style
            );
            previous = Some(frame);
        }
    }
    #[test]
    fn cursor_color_roundtrips_on_set_and_reset() {
        let mut server = crate::new_vt(80, 24, 100).unwrap();
        let mut client = crate::new_vt(80, 24, 100).unwrap();
        let initial = snapshot(&server, 80, 24, false).unwrap();
        server.vt_write(b"\x1b]12;#12e8cd\x07");
        let tinted = snapshot(&server, 80, 24, false).unwrap();
        assert_eq!(tinted.cursor_color.as_deref(), Some("#12e8cd"));
        client.vt_write(&presentation(&tinted, None).1);
        assert_eq!(snapshot(&client, 80, 24, false).unwrap().cursor_color, tinted.cursor_color);
        server.vt_write(b"\x1b]112\x07");
        let reset = snapshot(&server, 80, 24, false).unwrap();
        client.vt_write(&presentation(&reset, Some(&tinted)).1);
        assert_eq!(snapshot(&client, 80, 24, false).unwrap().cursor_color, initial.cursor_color);
    }

    #[test]
    fn unicode_styles_and_delta_roundtrip() {
        let mut server = crate::new_vt(80, 24, 100).unwrap();
        let mut client = crate::new_vt(80, 24, 100).unwrap();
        server.vt_write("\x1b[31m한글 e\u{301} 🐈\x1b[0m\r\nsecond\x1b[?2004h".as_bytes());
        let first = snapshot(&server, 80, 24, false).unwrap();
        client.vt_write(&presentation(&first, None).1);
        let replay = snapshot(&client, 80, 24, false).unwrap();
        assert_eq!(
            serde_json::to_value(&first).unwrap(),
            serde_json::to_value(&replay).unwrap()
        );
        server.vt_write(b"\x1b[2;1H\x1b[2Kreplacement");
        let next = snapshot(&server, 80, 24, false).unwrap();
        let (reset, delta) = presentation(&next, Some(&first));
        assert!(!reset);
        client.vt_write(&delta);
        assert_eq!(
            serde_json::to_value(&next).unwrap(),
            serde_json::to_value(snapshot(&client, 80, 24, false).unwrap()).unwrap()
        );
    }

    #[test]
    fn underline_styles_color_and_overline_in_snapshot() {
        let mut server = crate::new_vt(80, 24, 100).unwrap();
        let palette = server.color_palette().unwrap();
        let expected_p1 = palette.0[1];
        server.vt_write(
            b"\x1b[4:3;58;2;255;0;128;53mA\x1b[4:2;58;5;1mB\x1b[4:4;59;55mC\x1b[4:5mD\x1b[4mE\x1b[0m",
        );
        let (frame, dec) = snapshot_with_decorations(&server, 80, 24, false).unwrap();
        assert_eq!(
            dec.get(&(0, 0)),
            Some(&CellDecoration {
                underline: Underline::Curly,
                underline_color: Some([255, 0, 128]),
                overline: true,
            })
        );
        assert_eq!(frame.lines[0][0].5 & (8 | 64), 8 | 64);
        assert_eq!(
            dec.get(&(0, 1)),
            Some(&CellDecoration {
                underline: Underline::Double,
                underline_color: Some([expected_p1.r, expected_p1.g, expected_p1.b]),
                overline: true,
            })
        );
        assert_eq!(
            dec.get(&(0, 2)),
            Some(&CellDecoration {
                underline: Underline::Dotted,
                underline_color: None,
                overline: false,
            })
        );
        assert_eq!(dec.get(&(0, 3)).map(|d| d.underline), Some(Underline::Dashed));
        assert_eq!(dec.get(&(0, 4)).map(|d| d.underline), Some(Underline::Single));
        assert_eq!(frame.lines[0][2].5 & 64, 0);
        // Overline bit round-trips through presentation.
        let mut client = crate::new_vt(80, 24, 100).unwrap();
        client.vt_write(&presentation(&frame, None).1);
        let replay = snapshot(&client, 80, 24, false).unwrap();
        assert_eq!(replay.lines[0][0].5 & 64, 64);
        assert_eq!(replay.lines[0][2].5 & 64, 0);
    }
}
