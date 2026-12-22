//! Terminal selection highlighting and clipboard destinations.
use super::*;
use graffitty_client_config::config::CopyOnSelect;

pub(super) const POLICIES: &[(CopyOnSelect, &str)] = &[
    (CopyOnSelect::None, "None"),
    (CopyOnSelect::Clipboard, "Clipboard"),
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    (CopyOnSelect::Primary, "Primary"),
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    (CopyOnSelect::Both, "Both"),
];

pub(super) fn configured(policy: Option<CopyOnSelect>) -> CopyOnSelect {
    let policy = policy.unwrap_or(CopyOnSelect::Primary);
    if POLICIES.iter().any(|(p, _)| *p == policy) {
        policy
    } else if policy == CopyOnSelect::Both {
        CopyOnSelect::Clipboard
    } else {
        CopyOnSelect::None
    }
}

pub(super) fn copy(mirror: &Mirror, policy: CopyOnSelect, cx: &App) -> Result<()> {
    if policy == CopyOnSelect::None {
        return Ok(());
    }
    let text = graffitty_client_core::tools::selected(&mirror.vt)?;
    if text.is_empty() {
        return Ok(());
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if matches!(policy, CopyOnSelect::Primary | CopyOnSelect::Both) {
        cx.write_to_primary(ClipboardItem::new_string(text.clone()));
    }
    if matches!(policy, CopyOnSelect::Clipboard | CopyOnSelect::Both) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    Ok(())
}

/// The snapshot omits default blank cells, including the rest of a short line.
pub(super) fn highlight(
    frame: &mut graffitty_protocol::Frame,
    spans: &[[u16; 3]],
    terminal: Option<&graffitty_client_config::config::TerminalSection>,
) {
    use graffitty_protocol::Cell;
    if spans.is_empty() {
        return;
    }
    let parse_color = |value: &str| {
        let color = Rgba::try_from(value).ok()?;
        (color.a > 0.).then_some(color)
    };
    let blend_over = |fg: Rgba, bg_hex: &str| -> String {
        if fg.a >= 1. - 1e-4 {
            return format!("#{:06x}", u32::from(fg) >> 8);
        }
        let bg = Rgba::try_from(bg_hex).unwrap_or_default();
        let mix = |a: f32, b: f32| ((a * fg.a + b * (1. - fg.a)).clamp(0., 1.) * 255.).round() as u32;
        format!("#{:02x}{:02x}{:02x}", mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b))
    };
    let background = parse_color(terminal.and_then(|t| t.selection_background.as_ref())
        .map_or("#7f6699", |c| c.as_str()));
    let foreground = parse_color(terminal.and_then(|t| t.selection_foreground.as_ref())
        .map_or("none", |c| c.as_str()));
    let paint = |cell: &mut Cell| {
        if let Some(bg) = background {
            cell.4 = blend_over(bg, &cell.4);
        } else {
            std::mem::swap(&mut cell.3, &mut cell.4);
        }
        if let Some(fg) = foreground {
            cell.3 = blend_over(fg, &cell.4);
        }
    };
    let blank = |column| {
        let mut cell = Cell(column, 1, String::new(), frame.foreground.clone(), frame.background.clone(), 0);
        paint(&mut cell);
        cell
    };
    for &[row, start, end] in spans {
        let Some(line) = frame.lines.get_mut(usize::from(row)) else { continue };
        let mut missing = Vec::new();
        let mut next = start;
        for cell in line.iter_mut().take_while(|cell| cell.0 <= end) {
            if cell.0 >= start {
                missing.extend((next..cell.0).map(blank));
                paint(cell);
            }
            // A wide glyph already paints the background of its second cell.
            next = next.max(cell.0.saturating_add(cell.1));
        }
        missing.extend((next..=end).map(blank));
        if !missing.is_empty() {
            line.extend(missing);
            line.sort_unstable_by_key(|cell| cell.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mirror, highlight};

    #[test]
    fn upward_drag_highlights_the_visible_part_of_the_last_line() {
        use graffitty_terminal_core::vt::{
            selection::Selection,
            terminal::{Point as VtPoint, PointCoordinate, ScrollViewport},
        };
        let mut mirror = Mirror::new(20, 4, (10, 20), Default::default()).unwrap();
        for _ in 0..12 {
            mirror.vt.vt_write(b"abcdefgh\r\n");
        }
        for (scroll, height, last) in [(3., 4.5, 4), (2.25, 4.75, 5)] {
            mirror.scroll = scroll;
            mirror.vt.scroll_viewport(ScrollViewport::Bottom);
            let back = ScrollViewport::Delta(-(scroll.ceil() as isize));
            mirror.vt.scroll_viewport(back);
            let top = mirror.vt.scrollbar().unwrap().offset as u32;
            let at = |x, row| mirror.vt.grid_ref(VtPoint::Screen(PointCoordinate { x, y: top + row })).unwrap();
            let selection = Selection::new(at(3, last), at(0, 1), false);
            mirror.vt.set_selection(Some(&selection)).unwrap();
            let (mut frame, _) = mirror.frame_visible(16, height).unwrap();
            assert_eq!(frame.lines.len(), last as usize + 1);
            mirror.vt.scroll_viewport(ScrollViewport::Delta(-(scroll.ceil() as isize)));
            let (spans, _) = graffitty_client_core::tools::viewport_decorations(
                &mut mirror.vt, &mirror.tools, mirror.rows, mirror.columns, frame.lines.len(),
            ).unwrap();
            highlight(&mut frame, &spans, None);
            let line = frame.lines.last().unwrap();
            assert_eq!(line[3].4, "#7f6699");
            assert_ne!(line[4].4, "#7f6699");
        }
    }
}
