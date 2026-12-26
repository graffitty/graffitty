//! Hovering a terminal: links a left click would open (per the mouse
//! bindings, held modifiers and mouse tracking) underline, show a pointing
//! hand and their URI as a tooltip; elsewhere the application's OSC 22
//! pointer or an I-beam. Graffitty: extension terminal.rs
//! update_hover/pointer_shape, WorkspacePointer
//! _refresh_link/_make_custom_tooltip.
use super::*;
use graffitty_terminal_core::protocol::HyperlinkMatch;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// `gui/timers/tooltip_delay_sec` default.
const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
/// `display/mouse_cursor/tooltip_position_offset` default.
const TOOLTIP_OFFSET: f32 = 10.;

/// The pointer over a terminal and the link under it.
pub(super) struct Hover {
    surface: pointer::Surface,
    at: Point<Pixels>,
    link: Option<HyperlinkMatch>,
    /// Where and when the tooltip timer last restarted.
    tip_at: Point<Pixels>,
    since: Instant,
}

/// OSC 22 names; "" is the terminal's I-beam.
pub(super) fn cursor_style(name: &str) -> CursorStyle {
    match name {
        "pointer" => CursorStyle::PointingHand,
        "crosshair" => CursorStyle::Crosshair,
        "not-allowed" | "no-drop" => CursorStyle::OperationNotAllowed,
        "move" | "all-scroll" => CursorStyle::Move,
        "wait" => CursorStyle::Wait,
        "progress" => CursorStyle::Progress,
        "help" => CursorStyle::Help,
        "ew-resize" | "col-resize" => CursorStyle::ResizeLeftRight,
        "ns-resize" | "row-resize" => CursorStyle::ResizeUpDown,
        "nesw-resize" => CursorStyle::ResizeUpRightDownLeft,
        "nwse-resize" => CursorStyle::ResizeUpLeftDownRight,
        "default" => CursorStyle::Arrow,
        _ => CursorStyle::IBeam,
    }
}

/// The tooltip's wrap width: The min(560, max(80, viewport − 32)).
fn tooltip_width(viewport: f32) -> f32 {
    (viewport - 32.).max(80.).min(560.)
}

/// `frame` with the hovered link's cells underlined (SGR 4),
/// including blank cells omitted from the snapshot.
fn underline(frame: &Frame, cells: &HashSet<(u16, u32)>) -> Frame {
    let mut frame = frame.clone();
    for (row, line) in frame.lines.iter_mut().enumerate() {
        let row_u32 = row as u32;
        for cell in line.iter_mut() {
            if cells.contains(&(cell.0, row_u32)) {
                cell.5 |= 8;
            }
        }
        let mut missing: Vec<graffitty_protocol::Cell> = cells
            .iter()
            .filter(|&&(col, r)| r == row_u32 && col < frame.columns)
            .filter(|&&(col, _)| {
                !line.iter().any(|c| c.0 <= col && col < c.0.saturating_add(c.1.max(1)))
            })
            .map(|&(col, _)| {
                graffitty_protocol::Cell(
                    col,
                    1,
                    String::new(),
                    frame.foreground.clone(),
                    frame.background.clone(),
                    8,
                )
            })
            .collect();
        if !missing.is_empty() {
            line.append(&mut missing);
            line.sort_unstable_by_key(|c| c.0);
        }
    }
    frame
}

/// Pane `pane`'s frame with the hovered link underlined, if it is there.
pub(super) fn underlined(pane: u64, frame: Rc<Frame>, hovered: Option<&(u64, Rc<HashSet<(u16, u32)>>)>) -> Rc<Frame> {
    match hovered {
        Some((id, cells)) if *id == pane => Rc::new(underline(&frame, cells)),
        _ => frame,
    }
}

impl Desktop {
    /// The link under `at` if a left click with `mods` would open it.
    fn clickable_link(&mut self, surface: pointer::Surface, at: Point<Pixels>, mods: Modifiers) -> Option<HyperlinkMatch> {
        surface.left_click_opens_link(self, mods).then(|| surface.link_match(self, at)).flatten()
    }

    /// The pointer moved over `surface`: find the link under it, restart the
    /// tooltip timer unless the same tip is showing.
    pub(super) fn hover_terminal(&mut self, surface: pointer::Surface, at: Point<Pixels>, mods: Modifiers, cx: &mut Context<Self>) {
        let link = self.clickable_link(surface, at, mods);
        let now = Instant::now();
        let same_pane = self.link_hover.as_ref().is_some_and(|h| h.surface.id == surface.id);
        let old = self.link_hover.take();
        let showing = old.as_ref().is_some_and(|h| same_pane && h.link.is_some() && now - h.since >= TOOLTIP_DELAY);
        let same_uri = old.as_ref().and_then(|h| h.link.as_ref()).map(|l| &l.uri) == link.as_ref().map(|l| &l.uri);
        let changed = old.as_ref().map(|h| &h.link) != Some(&link) || !same_pane;
        let (tip_at, since) = match old {
            Some(h) if showing && same_uri => (h.tip_at, h.since),
            _ => (at, now),
        };
        let restarted = since == now;
        self.link_hover = Some(Hover { surface, at, link, tip_at, since });
        if changed || (restarted && showing) {
            cx.notify();
        }
        if restarted && self.link_hover.as_ref().is_some_and(|h| h.link.is_some()) {
            cx.spawn(async move |view, cx| {
                cx.background_executor().timer(TOOLTIP_DELAY + Duration::from_millis(5)).await;
                let _ = view.update(cx, |ui, cx| {
                    if ui.link_hover.as_ref().is_some_and(|h| h.since == since) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// The pointer left terminal `pane`.
    pub(super) fn unhover_terminal(&mut self, pane: u64, cx: &mut Context<Self>) {
        if self.link_hover.as_ref().is_some_and(|h| h.surface.id == pane) {
            if self.link_hover.take().is_some_and(|h| h.link.is_some()) {
                cx.notify();
            }
        }
    }

    /// Re-find the hovered link after the pane's text changed: the
    /// pane and its link's cells.
    pub(super) fn refresh_link_hover(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<(u64, Rc<HashSet<(u16, u32)>>)> {
        if !window.allows_hover_tooltips() {
            self.link_hover = None;
            return None;
        }
        let (surface, at) = self.link_hover.as_ref().map(|h| (h.surface, h.at))?;
        let link = self.clickable_link(surface, at, window.modifiers());
        let hover = self.link_hover.as_mut()?;
        let changed = hover.link.as_ref().map(|l| &l.uri) != link.as_ref().map(|l| &l.uri);
        if changed {
            hover.since = Instant::now();
            hover.tip_at = at;
        }
        hover.link = link;
        let result = hover.link.as_ref().map(|link| (surface.id, Rc::new(link.cells.clone())));
        if changed && result.is_some() {
            cx.spawn(async move |ui, cx| {
                cx.background_executor().timer(TOOLTIP_DELAY).await;
                let _ = ui.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        result
    }

    /// Held modifiers can make the hovered link clickable or not: re-render.
    pub(super) fn link_modifiers_changed(&self, cx: &mut Context<Self>) {
        if self.link_hover.is_some() {
            cx.notify();
        }
    }

    /// The mouse cursor over terminal `pane`.
    pub(super) fn terminal_cursor(&self, pane: u64) -> CursorStyle {
        if self.link_hover.as_ref().is_some_and(|h| h.surface.id == pane && h.link.is_some()) {
            return CursorStyle::PointingHand;
        }
        self.mirrors.get(&pane).map_or(CursorStyle::IBeam, |m| cursor_style(m.events.pointer(&m.vt)))
    }

    /// The hovered link's URI after the tooltip delay: 14 px text wrapped
    /// at 560 px, 10 px below-right of where the pointer rested.
    pub(super) fn link_tooltip(&self, window: &Window) -> Option<impl IntoElement> {
        let hover = self.link_hover.as_ref()?;
        let link = hover.link.as_ref()?;
        if !window.allows_hover_tooltips() || self.link_menu.is_some() || hover.since.elapsed() < TOOLTIP_DELAY {
            return None;
        }
        let viewport = window.viewport_size();
        let width = tooltip_width(f32::from(viewport.width));
        let at = hover.tip_at + point(px(TOOLTIP_OFFSET), px(TOOLTIP_OFFSET));
        Some(deferred(
            anchored().position(at).snap_to_window().child(
                div()
                    .id("hyperlink-tooltip")
                    .max_w(px(width + 16.))
                    .bg(rgba(0x000000c0))
                    .text_color(rgb(0xdfdfdf))
                    .rounded(px(4.))
                    .px(px(8.))
                    .py(px(3.))
                    .text_size(px(14.))
                    .child(link.uri.clone()),
            ),
        ).with_priority(3))
    }
}

#[cfg(test)]
mod tests {
    use super::{cursor_style, tooltip_width, underline, Frame, HashSet};
    use gpui::CursorStyle;

    #[test]
    fn osc22_names_map_like_reference() {
        assert_eq!(cursor_style(""), CursorStyle::IBeam);
        assert_eq!(cursor_style("text"), CursorStyle::IBeam);
        assert_eq!(cursor_style("pointer"), CursorStyle::PointingHand);
        assert_eq!(cursor_style("col-resize"), CursorStyle::ResizeLeftRight);
        assert_eq!(cursor_style("default"), CursorStyle::Arrow);
        assert_eq!(cursor_style("wait"), CursorStyle::Wait);
        assert_eq!(cursor_style("progress"), CursorStyle::Progress);
        assert_eq!(cursor_style("help"), CursorStyle::Help);
        assert_eq!(cursor_style("move"), CursorStyle::Move);
        assert_eq!(cursor_style("all-scroll"), CursorStyle::Move);
    }

    #[test]
    fn tooltip_wraps_at_560_and_fits_small_windows() {
        assert_eq!(tooltip_width(1920.), 560.);
        assert_eq!(tooltip_width(400.), 368.);
        assert_eq!(tooltip_width(50.), 80.);
    }

    #[test]
    fn hovered_cells_gain_an_underline() {
        let cell = |col, flags| graffitty_protocol::Cell(col, 1, "a".into(), "#fff".into(), "#000".into(), flags);
        let frame = Frame {
            columns: 2, rows: 1, foreground: "#fff".into(), background: "#000".into(), title: String::new(),
            exited: false, font_size: 14, cursor: vec![], cursor_color: None, cursor_style: 0,
            input_modes: vec![], kitty_keys: 0, lines: vec![vec![cell(0, 0), cell(1, 2)]],
        };
        let out = underline(&frame, &HashSet::from([(1, 0)]));
        assert_eq!(out.lines[0][0].5, 0);
        assert_eq!(out.lines[0][1].5, 10);
    }

    #[test]
    fn hovered_link_underlines_omitted_spaces_without_duplicating_wide_tails() {
        let frame = Frame {
            columns: 6, rows: 1, foreground: "#eee".into(), background: "#111".into(), title: String::new(),
            exited: false, font_size: 14, cursor: vec![], cursor_color: None, cursor_style: 0,
            input_modes: vec![], kitty_keys: 0,
            // Col 0..2 wide glyph, col 2 omitted space, col 3 styled blank, col 4 glyph.
            lines: vec![vec![
                graffitty_protocol::Cell(0, 2, "한".into(), "#eee".into(), "#111".into(), 0),
                graffitty_protocol::Cell(3, 1, String::new(), "#ccc".into(), "#222".into(), 0),
                graffitty_protocol::Cell(4, 1, "b".into(), "#eee".into(), "#111".into(), 0),
            ]],
        };
        let cells = HashSet::from([(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (6, 0)]);
        let out = underline(&frame, &cells);
        let cols: Vec<(u16, u16, u8)> = out.lines[0].iter().map(|c| (c.0, c.1, c.5)).collect();
        // Wide tail at col 1 is not duplicated; omitted space at col 2 is inserted; col 6 out of bounds ignored.
        assert_eq!(cols, vec![(0, 2, 8), (2, 1, 8), (3, 1, 8), (4, 1, 8)]);
        assert_eq!(out.lines[0][1].3, "#eee");
        assert_eq!(out.lines[0][2].4, "#222");
    }
}
