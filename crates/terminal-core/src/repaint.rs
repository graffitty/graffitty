//! Whether a terminal's program has drawn since its grid last changed size.
//! A slide keeps a resized pane's earlier content until then
//! (workspace-core `slide_content`), since the resize alone shows only the
//! terminal's reflow of the old screen.
//!
//! - Primary screen (a shell, `cat`, a log): the reflow is final, so the
//!   resize alone shows the new size, and any output counts, a clear
//!   included. Except when the resize emptied a screen that showed content
//!   (the resize snapshot lost it): then, as on the alternate screen, only
//!   output that shows content again is the repaint. A screen that was
//!   already blank (a cleared shell) stays final at once.
//! - Alternate screen (a full-screen program): it redraws itself for the new
//!   size. A screen it has so far only cleared is not its repaint yet.
//!
//! Every wait is bounded by the caller's hold limit: a program that clears
//! on purpose, or never writes again, shows its blank screen after it.
//!
//! The screen is read through grid references only. A render state update
//! (`screen::snapshot`) consumes the terminal's dirty flags, so the
//! frontend's own render state would skip the rows read here and keep
//! drawing them blank.

use libghostty_vt::{
    Terminal,
    screen::{CellContentTag, Screen},
    style::{RgbColor, StyleColor, Underline},
    terminal::{Mode, ModeKind, Point, PointCoordinate},
};

/// Grid size changes a replica has applied, and the last of them the
/// program has written after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResizeRepaint {
    resizes: u64,
    drawn: u64,
    /// The screen showed content before the latest resize.
    showed: bool,
    /// A clear or synchronized redraw has not yet produced a full frame.
    emptied: bool,
    /// A synchronized update can end in a separate, control-only read.
    batch_painted: bool,
}

impl ResizeRepaint {
    /// Grid size changes applied so far.
    pub fn resizes(&self) -> u64 {
        self.resizes
    }

    /// The program has drawn since the grid last changed size.
    pub fn drawn_since_resize(&self) -> bool {
        self.drawn == self.resizes
    }

    /// Only the program's own repaint shows the new size: a full-screen
    /// program, or a primary screen the resize emptied.
    pub fn needs_repaint(&self, vt: &Terminal<'_, '_>) -> bool {
        full_screen(vt) || self.emptied
    }

    /// Output at `size` arrives for `vt`, a grid at `before`. Call before
    /// applying it (and before adopting a snapshot that comes with it): a new
    /// size counts a resize first, so the bytes that come with it are the
    /// program's output at that size. Reads the screen only on a resize.
    pub fn note_size(&mut self, before: (u16, u16), size: (u16, u16), vt: &Terminal<'_, '_>) {
        if size != before {
            self.resizes += 1;
            // A second resize can arrive between a shell's clear and redraw.
            // Keep that pending redraw under the original caller deadline.
            self.showed = self.emptied || shows_content(vt, before.0, before.1);
            self.emptied = false;
            self.batch_painted = false;
        }
    }

    /// After output is applied, count only cell edits. Reads the screen
    /// only while a repaint is pending.
    pub fn note_output(&mut self, painted: bool, vt: &Terminal<'_, '_>, columns: u16, rows: u16) {
        if self.drawn_since_resize() {
            return;
        }
        // DEC synchronized output can span several reads. Visible cells
        // inside the batch are still part of an unfinished repaint.
        if vt.mode(Mode::new(2026, ModeKind::Dec)).unwrap_or(false) {
            self.batch_painted |= painted;
            self.emptied = true;
            return;
        }
        let wrote = std::mem::take(&mut self.batch_painted) || painted;
        let full = full_screen(vt);
        if !wrote && (full || !self.showed || self.emptied) {
            return;
        }
        let shows = shows_content(vt, columns, rows);
        if !full && self.showed && !shows {
            self.emptied = true;
        }
        if wrote && (shows || (!full && !self.emptied)) {
            self.drawn = self.resizes;
            self.emptied = false;
        }
    }
}

/// A full-screen program (the alternate screen) shows: it redraws itself
/// for a new size, where the primary screen's reflow is final.
pub fn full_screen(vt: &Terminal<'_, '_>) -> bool {
    vt.active_screen().ok() == Some(Screen::Alternate)
}

/// Any cell in the viewport shows text or colour, as `screen::snapshot`
/// keeps a cell: visible text, a background other than the terminal's,
/// inverse video, or a line decoration. Read-only: no render state update,
/// so no dirty flag is consumed. An unreadable screen counts as showing.
fn shows_content(vt: &Terminal<'_, '_>, columns: u16, rows: u16) -> bool {
    let background = vt.bg_color().ok().flatten();
    let palette = vt.color_palette().ok();
    let indexed = |index: u8| palette.as_ref().map(|p| p.0[usize::from(index)]);
    // An explicit background shows unless it is the terminal's own; one that
    // cannot be resolved counts as showing.
    let shows = |colour: Option<RgbColor>| colour.is_none_or(|colour| Some(colour) != background);
    let cell_shows = |x: u16, y: u16| -> libghostty_vt::error::Result<bool> {
        let at = vt.grid_ref(Point::Viewport(PointCoordinate { x, y: u32::from(y) }))?;
        let cell = at.cell()?;
        let style = at.style()?;
        if style.inverse || style.underline != Underline::None || style.overline || style.strikethrough {
            return Ok(true);
        }
        if cell.has_text()? && !style.invisible {
            return Ok(true);
        }
        Ok(match cell.content_tag()? {
            CellContentTag::BgColorRgb => shows(Some(cell.bg_color_rgb()?)),
            CellContentTag::BgColorPalette => shows(indexed(cell.bg_color_palette()?.0)),
            _ => match style.bg_color {
                StyleColor::None => false,
                StyleColor::Rgb(colour) => shows(Some(colour)),
                StyleColor::Palette(index) => shows(indexed(index.0)),
            },
        })
    };
    (0..rows).any(|y| (0..columns).any(|x| cell_shows(x, y).unwrap_or(true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies `bytes` at `size` to a terminal now at `*grid`, as a replica does.
    fn write(repaint: &mut ResizeRepaint, vt: &mut Terminal<'_, '_>, grid: &mut (u16, u16), size: (u16, u16), bytes: &[u8]) {
        repaint.note_size(*grid, size, vt);
        *grid = size;
        vt.resize(size.0, size.1, 10, 22).unwrap();
        vt.vt_write(bytes);
        let painted = crate::protocol::Observer::default().feed_each(bytes, |_, _| {});
        repaint.note_output(painted, vt, size.0, size.1);
    }

    /// As the slide's hand-off reads it (workspace-core `Drawn::at_new_size`).
    fn shows_new_size(repaint: &ResizeRepaint, vt: &Terminal<'_, '_>, resized: bool) -> bool {
        resized && (repaint.drawn_since_resize() || !repaint.needs_repaint(vt))
    }

    fn shell() -> (Terminal<'static, 'static>, ResizeRepaint, (u16, u16)) {
        let mut vt = crate::new_vt(24, 8, usize::MAX).unwrap();
        let mut repaint = ResizeRepaint::default();
        let mut grid = (24, 8);
        write(&mut repaint, &mut vt, &mut grid, (24, 8), b"prompt");
        assert_eq!((repaint.resizes(), repaint.drawn_since_resize()), (0, true));
        (vt, repaint, grid)
    }

    #[test]
    fn a_silent_shell_shows_its_reflow_at_once() {
        let (mut vt, mut repaint, mut grid) = shell();
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"");
        assert!(!repaint.drawn_since_resize() && !repaint.needs_repaint(&vt), "the reflow kept its text");
        assert!(shows_new_size(&repaint, &vt, true), "no wait for a program that stays silent");
    }

    #[test]
    fn a_blank_shell_stays_final_at_once() {
        let mut vt = crate::new_vt(24, 8, usize::MAX).unwrap();
        let mut repaint = ResizeRepaint::default();
        let mut grid = (24, 8);
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"");
        assert!(shows_new_size(&repaint, &vt, true), "nothing showed before the resize: nothing to wait for");
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"\x1b[H\x1b[2J");
        assert!(repaint.drawn_since_resize() && !repaint.needs_repaint(&vt), "clearing a blank shell is its output");
    }

    /// A snapshot at the new size that shows nothing replaces a screen that
    /// showed text (a slide's landing frame): not the new size yet.
    #[test]
    fn a_resize_snapshot_that_lost_the_content_waits_for_it_to_show_again() {
        let (vt, mut repaint, grid) = shell();
        repaint.note_size(grid, (16, 8), &vt);
        let mut snapshot = crate::new_vt(16, 8, usize::MAX).unwrap();
        repaint.note_output(false, &snapshot, 16, 8);
        assert!(repaint.needs_repaint(&snapshot) && !shows_new_size(&repaint, &snapshot, true), "the emptied screen keeps the old frame");
        snapshot.vt_write(b"\x1b[3;3Hmarker");
        repaint.note_output(true, &snapshot, 16, 8);
        assert!(repaint.drawn_since_resize() && shows_new_size(&repaint, &snapshot, true), "the program's text is back");
    }

    /// The fixture's loop clears and draws every 50 ms; a read can split the
    /// clear from the draw across two updates.
    #[test]
    fn a_rapid_clear_then_draw_shows_once_drawn() {
        let (mut vt, mut repaint, mut grid) = shell();
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"\x1b[H\x1b[2J");
        assert!(repaint.needs_repaint(&vt) && !shows_new_size(&repaint, &vt, true), "only the clear has arrived");
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"\x1b[3;3Hmarker");
        assert!(shows_new_size(&repaint, &vt, true), "the draw follows");
        // Clear and draw in one write show at once.
        write(&mut repaint, &mut vt, &mut grid, (20, 8), b"\x1b[H\x1b[2J\x1b[3;3Hmarker");
        assert!(repaint.drawn_since_resize() && !repaint.needs_repaint(&vt));
    }

    /// A program that clears on purpose and writes nothing more: the caller's
    /// hold limit shows the blank screen.
    #[test]
    fn an_explicit_clear_alone_waits_only_for_the_hold_limit() {
        let (mut vt, mut repaint, mut grid) = shell();
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"\x1b[H\x1b[2J");
        assert!(!repaint.drawn_since_resize() && repaint.needs_repaint(&vt));
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"");
        assert!(repaint.needs_repaint(&vt), "silence after the clear keeps waiting, to the caller's limit");
        // A second resize must not expose the intermediate blank screen.
        write(&mut repaint, &mut vt, &mut grid, (20, 8), b"");
        assert!(!shows_new_size(&repaint, &vt, true));
        write(&mut repaint, &mut vt, &mut grid, (20, 8), b"prompt");
        assert!(shows_new_size(&repaint, &vt, true));
    }

    /// Content as `screen::snapshot` keeps it: a coloured background shows
    /// with no text, written spaces are text, erased cells and a background
    /// equal to the terminal's own show nothing.
    #[test]
    fn coloured_cells_without_text_show_content() {
        let shows = |bytes: &[u8]| {
            let mut vt = crate::new_vt(8, 3, 0).unwrap();
            vt.vt_write(bytes);
            shows_content(&vt, 8, 3)
        };
        assert!(!shows(b""), "an empty screen");
        assert!(!shows(b"text\x1b[2J"), "erased cells");
        assert!(shows(b"   "), "written spaces are text, as the snapshot reads them");
        assert!(shows(b"\x1b[41m\x1b[2J"), "a palette background erase");
        assert!(shows(b"\x1b[48;2;255;0;255m\x1b[2J"), "an RGB background erase");
        assert!(shows(b"\x1b[44m \x1b[0m"), "one space with a background");
        assert!(!shows(b"\x1b]11;rgb:10/20/30\x07\x1b[48;2;16;32;48m\x1b[2J"), "the terminal's own background");
    }

    /// The rows a frontend's own render state finds dirty since its last
    /// clean frame, as a renderer reads them.
    fn dirty_rows(render: &mut libghostty_vt::RenderState<'static>, vt: &Terminal<'static, 'static>) -> Vec<u16> {
        let snapshot = render.update(vt).unwrap();
        let mut rows = libghostty_vt::render::RowIterator::new().unwrap();
        let mut iteration = rows.update(&snapshot).unwrap();
        let mut dirty = vec![];
        while let Some((y, _)) = iteration.next_dirty() {
            dirty.push(y);
        }
        drop(iteration);
        snapshot.clean().unwrap();
        dirty
    }

    /// Reading the screen for a pending repaint leaves the terminal's dirty
    /// flags to the frontend's render state. A second render state update
    /// took them, and the pane stayed blank after the program drew.
    #[test]
    fn reading_a_pending_repaint_leaves_the_dirty_rows_to_the_renderer() {
        let (mut vt, mut repaint, mut grid) = shell();
        let mut render = libghostty_vt::RenderState::new().unwrap();
        dirty_rows(&mut render, &vt);
        // The resize clears the screen: a repaint is pending, so each output
        // after it is read.
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"\x1b[H\x1b[2J");
        assert!(repaint.needs_repaint(&vt), "the clear alone is not the repaint");
        assert!(!dirty_rows(&mut render, &vt).is_empty(), "the resize and clear reach the renderer");
        write(&mut repaint, &mut vt, &mut grid, (16, 8), b"\x1b[3;3Hmarker");
        assert!(repaint.drawn_since_resize(), "the program's text is the repaint");
        assert!(dirty_rows(&mut render, &vt).contains(&2), "the renderer still sees the marker's row change");
        // As note_size reads the old screen before a resize.
        vt.vt_write(b"\x1b[5;1Hlate");
        repaint.note_size(grid, (20, 8), &vt);
        assert!(dirty_rows(&mut render, &vt).contains(&4), "reading before a resize keeps the row dirty");
    }

    #[test]
    fn synchronized_resize_waits_for_the_end_of_the_program_frame() {
        let (mut vt, mut repaint, mut size) = shell();
        write(&mut repaint, &mut vt, &mut size, (24, 8), b"\x1b[?1049hold");
        write(&mut repaint, &mut vt, &mut size, (16, 8), b"\x1b[2J");
        write(&mut repaint, &mut vt, &mut size, (16, 8), b"\x1b[?2026hfirst");
        assert!(!repaint.drawn_since_resize());
        write(&mut repaint, &mut vt, &mut size, (16, 8), b"second\x1b[?2026l");
        assert!(repaint.drawn_since_resize());
    }

    #[test]
    fn a_full_screen_program_shows_its_new_size_once_it_draws_cells() {
        let mut vt = crate::new_vt(24, 8, usize::MAX).unwrap();
        let mut repaint = ResizeRepaint::default();
        let mut grid = (24, 8);
        write(&mut repaint, &mut vt, &mut grid, (24, 8), b"\x1b[?1049hold frame");
        write(&mut repaint, &mut vt, &mut grid, (30, 8), b"\x1b[H\x1b[2J");
        assert!(full_screen(&vt) && !repaint.drawn_since_resize(), "a blank alternate screen is not the repaint");
        write(&mut repaint, &mut vt, &mut grid, (30, 8), b"new frame");
        assert_eq!((repaint.resizes(), repaint.drawn_since_resize()), (1, true));
    }
}
