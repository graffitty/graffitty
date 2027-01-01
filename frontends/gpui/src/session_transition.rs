//! Freeze the departing session before the workspace mirror is replaced. Fly
//! Away keeps the incoming sheet live and flies the old one's letters and
//! dust in 3D, exactly as the flat-2d switch (see `session_scatter`).
use super::*;
use graffitty_client_config::bindings::Action;
use std::{cell::RefCell, time::Instant};
use super::session_scatter as scatter;
use graffitty_scene_core::transition_arrival;
use graffitty_scene_core::transition_fade::{self, backing_flight};
use graffitty_scene_core::{camera_motion::Frame as WorldFrame, world_sheet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    None,
    FlyAwayAndIn,
    FlyAway,
}
impl Mode {
    pub const COMMANDS: [(Action, Self, &'static str); 3] = [
        (Action::SessionTransitionNone, Self::None, "None"),
        (
            Action::SessionTransitionFlyAwayAndIn,
            Self::FlyAwayAndIn,
            "Fly away and in",
        ),
        (Action::SessionTransitionFlyAway, Self::FlyAway, "Fly away"),
    ];
    /// SessionSwitchSettings.effect names.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "none" => Some(Self::None),
            "fly_away_and_in" => Some(Self::FlyAwayAndIn),
            "fly_away" => Some(Self::FlyAway),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::FlyAwayAndIn => "fly_away_and_in",
            Self::FlyAway => "fly_away",
        }
    }

    /// The effect a world uses when its table sets none.
    /// SessionSwitchSettings flies away and in; FlatWorldSettings changes
    /// only `flat-2d` and `flat-3d` to fly away. Bistro and personal
    /// landscapes keep fly away and in.
    pub fn world_default(world: &str) -> Self {
        match world {
            "flat-2d" | "flat-3d" => Self::FlyAway,
            _ => Self::FlyAwayAndIn,
        }
    }

    /// The effect `world` uses: `effect` from its checked
    /// `[worlds.<id>.session_switch]` table (`FlatWorld::session_table`),
    /// else the world's default. A rejected table arrives as null.
    pub fn configured(world: &str, table: &Value) -> Self {
        table
            .get("effect")
            .and_then(Value::as_str)
            .and_then(Self::named)
            .unwrap_or_else(|| Self::world_default(world))
    }
}

#[cfg(test)]
mod world_default_tests {
    use super::{Mode, Value};
    use serde_json::json;

    #[test]
    fn three_d_worlds_default_to_fly_away_and_in() {
        assert_eq!(Mode::world_default("snowy-hill"), Mode::FlyAwayAndIn);
        assert_eq!(Mode::world_default("bistro"), Mode::FlyAwayAndIn);
        assert_eq!(Mode::world_default("flat-2d"), Mode::FlyAway);
        assert_eq!(Mode::world_default("flat-3d"), Mode::FlyAway);
    }

    #[test]
    fn a_world_table_effect_overrides_the_default() {
        for world in ["snowy-hill", "bistro", "flat-2d", "flat-3d"] {
            for mode in [Mode::None, Mode::FlyAway, Mode::FlyAwayAndIn] {
                let table = json!({"effect": mode.name(), "fly_dense_count": 9});
                assert_eq!(Mode::configured(world, &table), mode, "{world}");
            }
        }
    }

    #[test]
    fn tuning_only_or_rejected_tables_keep_the_world_default() {
        let tuning = json!({"fly_ratio_sparse": 0.5});
        assert_eq!(Mode::configured("bistro", &tuning), Mode::FlyAwayAndIn);
        assert_eq!(
            Mode::configured("snowy-hill", &Value::Null),
            Mode::FlyAwayAndIn
        );
        assert_eq!(Mode::configured("flat-2d", &Value::Null), Mode::FlyAway);
    }
}

/// Text, styled text, CJK, icons and emoji form separate runs but share a flight.
const GLYPH_BATCHES: usize = 5;

/// Nerd Font glyph ranges.
const NERD_RANGES: &[(u32, u32)] = &[
    (0xE000, 0xE00A),
    (0xE0A0, 0xE0A3),
    (0xE0B0, 0xE0C8),
    (0xE0CA, 0xE0CA),
    (0xE0CC, 0xE0D7),
    (0xE200, 0xE2A9),
    (0xE300, 0xE3E3),
    (0xE5FA, 0xE6B7),
    (0xE700, 0xE8EF),
    (0xEA60, 0xEC1E),
    (0xED00, 0xEFCE),
    (0xF000, 0xF2FF),
    (0xF300, 0xF381),
    (0xF400, 0xF533),
    (0xF0001, 0xF1AF0),
    (0x2022, 0x2022),
    (0x2191, 0x2191),
    (0x2193, 0x2193),
    (0x2197, 0x2198),
    (0x23FB, 0x23FE),
    (0x25AA, 0x25AB),
    (0x2665, 0x2665),
    (0x26A0, 0x26A0),
    (0x2713, 0x2713),
    (0x2B58, 0x2B58),
];

/// Box-drawing, block elements and braille.
const BOX_RANGES: &[(u32, u32)] = &[
    (0x2500, 0x257F),
    (0x2580, 0x259F),
    (0x25A0, 0x25A9),
    (0x2800, 0x28FF),
];

/// Emoji blocks, dingbats and variation selector-16.
const EMOJI_RANGES: &[(u32, u32)] = &[
    (0x1F000, 0x1FAFF),
    (0x2600, 0x27BF),
    (0xFE0F, 0xFE0F),
];

/// Hangul, kana, CJK and fullwidth forms.
const CJK_RANGES: &[(u32, u32)] = &[
    (0x1100, 0x11FF),
    (0x2E80, 0x2EFF),
    (0x3000, 0x303F),
    (0x3040, 0x30FF),
    (0x3130, 0x318F),
    (0x31F0, 0x31FF),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xA960, 0xA97F),
    (0xAC00, 0xD7A3),
    (0xD7B0, 0xD7FF),
    (0xF900, 0xFAFF),
    (0xFF00, 0xFF60),
    (0xFFE0, 0xFFE6),
    (0x20000, 0x2FA1F),
];

fn in_ranges(cp: u32, table: &[(u32, u32)]) -> bool {
    table.iter().any(|&(lo, hi)| cp >= lo && cp <= hi)
}

/// Classify a terminal cell into the 5 semantic layers (`TerminalWorld._glyph_layer`): `0
/// = text`, `1 = styled`, `2 = cjk`, `3 = icons`, `4 = emoji`.
fn glyph_layer(cp: u32, style: u8, emoji_vs: bool) -> u8 {
    if in_ranges(cp, NERD_RANGES) || in_ranges(cp, BOX_RANGES) {
        return 3;
    }
    if emoji_vs || in_ranges(cp, EMOJI_RANGES) {
        return 4;
    }
    if in_ranges(cp, CJK_RANGES) {
        return 2;
    }
    if style != 0 {
        return 1;
    }
    0
}

/// One terminal pane of a captured session, in world-local pixels.
#[derive(Clone)]
struct Pane {
    id: u64,
    rect: [f32; 4],
    /// The grid's top-left corner and one cell, on screen.
    grid: [f32; 2],
    cell: [f32; 2],
    content: [f32; 2],
    visible_cells: (i32, usize),
    /// Top of the grid dimmed by the live title, in logical pixels.
    title_overlap: f32,
    /// Cell backgrounds that differ from the terminal's own, on screen.
    backgrounds: Vec<([f32; 4], Rgba)>,
    /// Keep the live cell colours for shade blocks. The foreground pass
    /// skips the separate background quads.
    frame: Rc<Frame>,
    /// The grid's corner in the window, and the surface's own parameters.
    window_grid: [f32; 2],
    unscaled_cell: [f32; 2],
    scale: f32,
    baseline: Option<f32>,
    thickness: f32,
    shift_rows: f32,
    focused: bool,
    look: terminal::Look,
    lens: Option<adaptive::InkLens>,
    /// Occupied cells in drawing order (column, row, width, first
    /// character): FlightGrid.cell calls, the cursor last.
    occupied: Vec<(i32, i32, i32, u32)>,
    /// Semantic layer (`0..5`) per occupied `(column, row)`.
    cell_layers: std::collections::HashMap<(i32, i32), u8>,
    /// Visible Kitty inline image placements for this pane, kept intact with the
    /// pane backing while glyphs scatter.
    graphics: Option<Rc<Vec<graphics::Layer>>>,
    /// Terminal cell decorations (underlines, semantic prompts, etc.) captured
    /// so transition snapshots preserve styled underlines.
    decorations: Option<Rc<graffitty_terminal_core::screen::Decorations>>,
}

/// Visible portion of a run of terminal rows, relative to the viewport top.
/// Rows past a band's edge whose ink may still reach it: tall glyphs,
/// stacked marks, outlines and decorations drawn outside their cells.
const BAND_OVERFLOW_ROWS: isize = 3;

/// The rows a snapshot band `from..to` (grid pixels, of `height`) paints:
/// those it shows, with `margin` rows either side. Row `r` starts at
/// `(r + shift) * step`. A band at the grid's top or bottom edge keeps every
/// row past that edge, so adjacent bands overlap and together paint every
/// row once or more, and each glyph's ink is still recorded for the cuts.
fn band_rows(from: f32, to: f32, height: f32, shift: f32, step: f32, margin: isize) -> std::ops::Range<usize> {
    if !(step > 0.) || !from.is_finite() || !to.is_finite() {
        return 0..usize::MAX;
    }
    let start = if from <= 0. {
        0
    } else {
        ((from / step - shift).floor() as isize - margin).max(0) as usize
    };
    let end = if to >= height {
        usize::MAX
    } else {
        ((to / step - shift).ceil() as isize + margin).max(0) as usize
    };
    start..end
}

/// A pane's band margin: the overflow rows, and the rows its text outline
/// can span (the outline width is in unscaled terminal pixels).
fn band_margin(pane: &Pane) -> isize {
    let outline = pane.look.outline.map_or(0., |(width, _)| width);
    let rows = (outline / pane.unscaled_cell[1].max(1.)).ceil();
    BAND_OVERFLOW_ROWS + if rows.is_finite() { rows.clamp(0., 64.) as isize } else { 64 }
}

fn visible_rows(row: i32, span: i32, shift: f32, step: f32, height: f32) -> Option<(f32, f32)> {
    let top = (row as f32 + shift) * step;
    let bottom = (top + span as f32 * step).min(height);
    let top = top.max(0.);
    (bottom > top).then_some((top, bottom - top))
}

impl Pane {
    fn index_cells(&mut self) {
        let (columns, rows) = self.visible_cells;
        let frame = &self.frame;
        let [grid_x, grid_y] = self.grid;
        let [cw, ch] = self.unscaled_cell;
        let pane_scale = self.scale;
        let shift_rows = self.shift_rows;
        let content_height = self.content[1];
        let mut occupied = Vec::new();
        let mut cell_layers = std::collections::HashMap::new();
        let mut backgrounds = Vec::new();
        for (row, line) in frame.lines.iter().enumerate().take(rows) {
            let Some((top, height)) = visible_rows(row as i32, 1, shift_rows, ch * pane_scale, content_height) else { continue };
            for item in line {
                if item.0 as i32 >= columns {
                    break;
                }
                if item.4 != frame.background && !terminal::solid_cell(item) {
                    backgrounds.push((
                        [
                            grid_x + item.0 as f32 * cw * pane_scale,
                            grid_y + top,
                            item.1.max(1) as f32 * cw * pane_scale,
                            height,
                        ],
                        terminal::color(&item.4),
                    ));
                }
                // Images keep their own layer; empty cells draw nothing.
                match item.2.chars().next() {
                    Some(c) if c != '\u{10EEEE}' => {
                        let col = item.0 as i32;
                        let row = row as i32;
                        occupied.push((col, row, item.1.clamp(1, 2) as i32, c as u32));
                        cell_layers.insert(
                            (col, row),
                            glyph_layer(c as u32, item.5, item.2.contains('\u{fe0f}')),
                        );
                    }
                    _ => {}
                }
            }
        }
        // The cursor on an empty cell is a piece of its own.
        if let [column, row] = frame.cursor[..]
            && visible_rows(row as i32, 1, shift_rows, ch * pane_scale, content_height).is_some()
            && !occupied.iter().any(|&(c, r, ..)| c == column as i32 && r == row as i32)
        {
            occupied.push((column as i32, row as i32, 1, 0));
        }
        self.occupied = occupied;
        self.cell_layers = cell_layers;
        self.backgrounds = backgrounds;
    }


    /// A pane with an empty terminal, for tests.
    #[cfg(test)]
    fn fixture(rect: [f32; 4], grid: [f32; 2], cell: [f32; 2], content: [f32; 2]) -> Self {
        Self {
            id: 1,
            rect,
            grid,
            cell,
            content,
            visible_cells: (80, 24),
            title_overlap: 0.,
            backgrounds: Vec::new(),
            frame: Rc::new(Frame {
                columns: 80,
                rows: 24,
                foreground: "#ffffff".into(),
                background: "#000000".into(),
                title: String::new(),
                exited: false,
                font_size: 14,
                cursor: Vec::new(),
                cursor_color: None,
                cursor_style: 0,
                input_modes: Vec::new(),
                kitty_keys: 0,
                lines: Vec::new(),
            }),
            window_grid: grid,
            unscaled_cell: cell,
            scale: 1.,
            baseline: Some(18.),
            thickness: 1.,
            shift_rows: 0.,
            focused: false,
            look: terminal::Look::default(),
            lens: None,
            occupied: Vec::new(),
            cell_layers: Default::default(),
            graphics: None,
            decorations: None,
        }
    }

    /// Semantic layer (`0..5`) for a flight cut, falling back to `occupied`
    /// codepoints when a fixture populates `occupied` directly.
    fn layer_of(&self, cut: &scatter::Cell) -> u8 {
        if let Some(&layer) = self.cell_layers.get(&(cut.column, cut.row)) {
            return layer;
        }
        self.occupied
            .iter()
            .find(|&&(c, r, ..)| c == cut.column && r == cut.row)
            .map_or(0, |&(_, _, _, cp)| if cp == 0 { 0 } else { glyph_layer(cp, 0, false) })
    }

    /// Where its baseline sits below a cell's top, in window pixels.
    fn ascent(&self) -> f32 {
        self.baseline.map_or(self.cell[1] * 0.75, |b| b * self.scale)
    }

    /// The flight cuts, from the ink each glyph painted (window pixels).
    fn cuts(&self, ink: &[gpui::GlyphInk], backing: f32) -> (Vec<scatter::Cell>, usize) {
        let [gx, gy] = self.window_grid;
        let shifted = [gx, gy + self.shift_rows * self.cell[1]];
        let mut grid = scatter::cuts::FlightGrid::new(shifted, self.cell, self.ascent());
        for &(column, row, width, cp) in &self.occupied {
            grid.cell(column, row, width, cp);
            // The caret is painted with quads, so record_glyph_ink misses its
            // antialiased fringe and a focused beam's shift into `column - 1`.
            // Join crossed cells just as for glyph overhangs.
            if let [x, y] = self.frame.cursor[..]
                && (column, row) == (i32::from(x), i32::from(y))
                && let Some((dx, span_w)) = terminal::cursor_x_span(
                    &self.frame,
                    self.focused,
                    self.look,
                    self.thickness,
                    self.scale,
                    width as f32 * self.cell[0],
                )
            {
                let left = gx + column as f32 * self.cell[0];
                let top = shifted[1] + row as f32 * self.cell[1];
                let start = |v: f32| (v * backing).floor() / backing;
                let end = |v: f32| (v * backing).ceil() / backing;
                let x0 = start(left + dx).max(gx);
                let x1 = end(left + dx + span_w).min(gx + self.content[0]);
                grid.ink([left, top + self.ascent()], [
                    x0, start(top),
                    (x1 - x0).max(0.),
                    end(top + self.cell[1]) - start(top),
                ]);
            }
        }
        for glyph in ink {
            let [x, y] = [f32::from(glyph.pen.x), f32::from(glyph.pen.y)];
            if x < gx - 0.5 || y < gy.min(shifted[1]) || x >= gx + self.content[0] || y >= gy + self.content[1] + self.cell[1] {
                continue;
            }
            grid.ink([x, y], rect_of(glyph.bounds));
        }
        let occupied = grid.occupied_count();
        (grid.pieces().into_iter().map(|piece| piece.cell).collect(), occupied)
    }

    // Snap shared edges before subdividing the capture. The live terminal
    // rounds sprite edges in window pixels, including the tab bar offset.
    fn snapped_cut(&self, cut: &scatter::Cell, backing: f32, occupied: &std::collections::HashSet<(i32, i32)>) -> Option<[f32; 4]> {
        let mut rect = self.cut_rect(cut)?;
        for axis in 0..2 {
            let offset = self.window_grid[axis] - self.grid[axis];
            let snap = |v: f32| ((v + offset) * backing).round() / backing - offset;
            let start = snap(rect[axis]);
            let mut end = snap(rect[axis] + rect[axis + 2]);
            // Bilinear filtering spreads the final texel into an empty cell.
            // Check only neighbours across this edge, including diagonal
            // corners, so neither a distant glyph nor another tile owns it.
            let x = cut.column + cut.span;
            let y = cut.row + cut.rows;
            let free = if axis == 0 {
                (cut.row - 1..=y).all(|r| !occupied.contains(&(x, r)))
            } else {
                (cut.column - 1..=x).all(|c| !occupied.contains(&(c, y)))
            };
            if free && ((self.window_grid[axis] * backing).fract().abs() > 0.001
                || ((rect[axis] + rect[axis + 2] + offset) * backing).fract().abs() > 0.001)
            {
                end = (end + 1. / backing).min(snap(self.grid[axis] + self.content[axis]));
            }
            if end <= start {
                return None;
            }
            rect[axis] = start;
            rect[axis + 2] = end - start;
        }
        Some(rect)
    }

    /// The window rectangle of a cut.
    fn cut_rect(&self, cut: &scatter::Cell) -> Option<[f32; 4]> {
        let (top, height) = visible_rows(cut.row, cut.rows, self.shift_rows, self.cell[1], self.content[1])?;
        Some([
            self.grid[0] + cut.column as f32 * self.cell[0],
            self.grid[1] + top,
            cut.span as f32 * self.cell[0],
            height,
        ])
    }
}

#[cfg(test)]
mod band_row_tests {
    use super::{BAND_OVERFLOW_ROWS, band_rows};

    /// Whether row `r`, grown by the overflow margin, reaches `from..to`.
    fn reaches(r: usize, from: f32, to: f32, shift: f32, step: f32) -> bool {
        let margin = BAND_OVERFLOW_ROWS as f32 * step;
        let top = (r as f32 + shift) * step - margin;
        let bottom = (r as f32 + 1. + shift) * step + margin;
        bottom > from && top < to
    }

    #[test]
    fn title_and_body_bands_paint_only_rows_whose_ink_reaches_them() {
        let (step, rows) = (16.5, 40);
        let height = rows as f32 * step;
        for shift in [0., -0.25, -0.75, 0.5] {
            for split in [3., 16.5, 29.25, 40., 300.] {
                let title = band_rows(0., split, height, shift, step, BAND_OVERFLOW_ROWS);
                let body = band_rows(split, height, height, shift, step, BAND_OVERFLOW_ROWS);
                // Every glyph is painted, so the cuts still see its ink.
                assert_eq!(title.start, 0);
                assert_eq!(body.end, usize::MAX);
                assert!(body.start <= title.end, "{shift} {split}: {title:?} and {body:?} leave a gap");
                for r in 0..rows {
                    if reaches(r, 0., split, shift, step) {
                        assert!(title.contains(&r), "{shift} {split}: the title band skips row {r}");
                    }
                    if reaches(r, split, height, shift, step) {
                        assert!(body.contains(&r), "{shift} {split}: the body band skips row {r}");
                    }
                }
                // Neither band paints the whole grid any more.
                assert!(title.end < rows, "{shift} {split}: {title:?}");
                if split >= 300. {
                    assert!(body.start > 10, "{shift} {split}: {body:?}");
                }
            }
        }
    }

    #[test]
    fn a_text_outline_widens_the_band_margin_by_the_rows_it_spans() {
        let mut pane = super::Pane::fixture([0., 0., 100., 80.], [0., 0.], [8., 16.], [80., 64.]);
        assert_eq!(super::band_margin(&pane), BAND_OVERFLOW_ROWS);
        // A 32 px outline around 16 px rows reaches two rows further.
        pane.look.outline = Some((32., gpui::Rgba { r: 0., g: 0., b: 0., a: 0.75 }));
        assert_eq!(super::band_margin(&pane), BAND_OVERFLOW_ROWS + 2);
        pane.look.outline = Some((1., gpui::Rgba { r: 0., g: 0., b: 0., a: 0.75 }));
        assert_eq!(super::band_margin(&pane), BAND_OVERFLOW_ROWS + 1);
    }

    #[test]
    fn a_whole_grid_band_or_a_degenerate_step_paints_every_row() {
        let margin = BAND_OVERFLOW_ROWS;
        assert_eq!(band_rows(0., 660., 660., -0.5, 16.5, margin), 0..usize::MAX);
        assert_eq!(band_rows(0., 660., 600., 0., 16.5, margin), 0..usize::MAX);
        assert_eq!(band_rows(10., 20., 660., 0., 0., margin), 0..usize::MAX);
        assert_eq!(band_rows(10., 20., 660., 0., f32::NAN, margin), 0..usize::MAX);
        assert_eq!(band_rows(f32::NAN, 20., 660., 0., 16.5, margin), 0..usize::MAX);
    }
}

#[cfg(test)]
mod flight_grid_tests {
    use super::Pane;
    use gpui::{Bounds, point, px, size};

    #[test]
    fn late_redraw_replaces_previous_cursor_and_ink_cuts() {
        let mut pane = Pane::fixture([0., 0., 100., 80.], [0., 0.], [8., 16.], [96., 64.]);
        pane.occupied.push((1, 1, 1, 65));
        pane.cell_layers.insert((1, 1), 4);
        pane.backgrounds.push(([0., 0., 8., 16.], gpui::Rgba::default()));
        std::rc::Rc::get_mut(&mut pane.frame).unwrap().cursor = vec![3, 2];
        pane.index_cells();
        assert_eq!(pane.occupied, [(3, 2, 1, 0)]);
        assert!(pane.cell_layers.is_empty() && pane.backgrounds.is_empty());
    }

    #[test]
    fn shade_cuts_share_the_live_retina_pixel_boundary() {
        let mut pane = Pane::fixture([0., 0., 100., 80.], [1.125, 2.125], [7.25, 16.25], [90., 70.]);
        pane.window_grid[1] += 22.25;
        pane.occupied = vec![(0, 0, 1, 0x2591), (0, 1, 1, 0x2591)];
        std::rc::Rc::make_mut(&mut pane.frame).cursor.clear();
        let (cuts, _) = pane.cuts(&[], 2.);
        let starts = super::cut_coverage(&cuts);
        let first = pane.snapped_cut(&cuts[0], 2., &starts).unwrap();
        let second = pane.snapped_cut(&cuts[1], 2., &starts).unwrap();
        assert_eq!(first, [1., 2.25, 8., 16.]);
        assert_eq!(first[1] + first[3], second[1]);
        assert_eq!(second[3], 17.);
    }

    #[test]
    fn cursor_cut_keeps_fractional_edge_pixels_without_duplicate_pieces() {
        let mut pane = Pane::fixture([0., 0., 100., 80.], [1.125, 2.125], [7.5, 16.5], [90., 70.]);
        std::rc::Rc::make_mut(&mut pane.frame).cursor = vec![2, 1];
        pane.occupied = vec![(1, 1, 1, 65), (2, 1, 1, 0)];
        let (cuts, count) = pane.cuts(&[], 2.);
        assert_eq!(count, 2);
        assert_eq!(cuts.len(), 1);
        let [x, y, w, h] = pane.cut_rect(&cuts[0]).unwrap();
        assert!(x <= 16. && x + w >= 24. && y <= 18.5 && y + h >= 35.5);
    }

    #[test]
    fn focused_beam_cursor_cut_covers_previous_column_and_joins_occupied_neighbor() {
        let mut pane = Pane::fixture([0., 0., 100., 80.], [10., 20.], [10., 20.], [80., 40.]);
        pane.focused = true;
        {
            let frame = std::rc::Rc::make_mut(&mut pane.frame);
            frame.cursor = vec![2, 0];
            frame.cursor_style = 6;
        }
        // Empty left neighbor: 1 px beam sits in column 1, so the cut expands left.
        pane.occupied = vec![(2, 0, 1, 0)];
        let (cuts, count) = pane.cuts(&[], 1.);
        assert_eq!(count, 1);
        assert_eq!(cuts, vec![super::scatter::Cell::new(1, 0, 2)]);
        let [x, _, w, _] = pane.cut_rect(&cuts[0]).unwrap();
        assert!(x <= 29. && x + w >= 30.);

        // Occupied left neighbor: beam merges column 1 and column 2 into one piece.
        pane.occupied = vec![(1, 0, 1, 'A' as u32), (2, 0, 1, 0)];
        let (cuts, count) = pane.cuts(&[], 1.);
        assert_eq!(count, 2);
        assert_eq!(cuts, vec![super::scatter::Cell::new(1, 0, 2)]);

        // 2 px blinking beam straddles the boundary at Retina scale and joins too.
        std::rc::Rc::make_mut(&mut pane.frame).cursor_style = 5;
        pane.look.beam = 2.;
        let (cuts, count) = pane.cuts(&[], 2.);
        assert_eq!(count, 2);
        assert_eq!(cuts, vec![super::scatter::Cell::new(1, 0, 2)]);

        // Unfocused panes draw a hollow block inside column 2; no merge needed.
        pane.focused = false;
        let (cuts, _) = pane.cuts(&[], 1.);
        assert_eq!(cuts, vec![super::scatter::Cell::new(1, 0, 1), super::scatter::Cell::new(2, 0, 1)]);

        // Blinking focused beam hidden in its off phase does not merge either.
        pane.focused = true;
        pane.look.cursor_on = false;
        let (cuts, _) = pane.cuts(&[], 1.);
        assert_eq!(cuts, vec![super::scatter::Cell::new(1, 0, 1), super::scatter::Cell::new(2, 0, 1)]);

        // Column 0 clamps to the pane grid's left edge instead of creating column -1.
        pane.look.cursor_on = true;
        pane.look.beam = 0.;
        std::rc::Rc::make_mut(&mut pane.frame).cursor = vec![0, 0];
        pane.occupied = vec![(0, 0, 1, 0)];
        let (cuts, count) = pane.cuts(&[], 1.);
        assert_eq!(count, 1);
        assert_eq!(cuts, vec![super::scatter::Cell::new(0, 0, 1)]);
    }

    #[test]
    fn fractional_flight_matches_painted_ink_and_both_partial_rows() {
        let mut pane = Pane::fixture([0., 0., 100., 80.], [10., 20.], [10., 20.], [80., 40.]);
        pane.shift_rows = -0.75;
        pane.occupied = vec![(0, 0, 1, 65), (0, 2, 1, 66)];
        let ink = gpui::GlyphInk {
            pen: point(px(10.), px(60.)),
            bounds: Bounds::new(point(px(10.), px(46.)), size(px(15.), px(14.))),
        };
        let (cuts, count) = pane.cuts(&[ink], 1.);
        assert_eq!(count, 2);
        assert_eq!(pane.cut_rect(&cuts[0]), Some([10., 20., 10., 5.]));
        assert_eq!(pane.cut_rect(&cuts[1]), Some([10., 45., 20., 15.]));
        pane.shift_rows = 0.5;
        assert_eq!(pane.cut_rect(&cuts[0]), Some([10., 30., 10., 20.]));
        assert_eq!(pane.cut_rect(&cuts[1]), None);
    }

    #[test]
    fn sheet_origin_matches_live_workspace_projection() {
        let area = [120., 40., 1280., 760.];
        let projection = (0.75, 80., 25.);
        let top = 34.;
        assert_eq!(super::sheet_origin(area, projection, top), [-10., 29.]);
    }

    /// Flight ink: loads the
    /// deterministic `tests/fixtures/flight-ink.ttf` outlines, feeds the same VT
    /// sequences into `Mirror`, and checks overhang merging (including spaces,
    /// cursor and wide tails), single-layer dust coverage, and styled-neighbor
    /// merging under a `⏺\u{fe0e}` text-presentation cluster.
    #[test]
    fn flight_ink_ttf_overhangs_wide_tails_dust_coverage_and_styled_cluster_neighbor() {
        use super::{Scatter, scatter};
        use graffitty_client_core::mirror::Mirror;
        use std::rc::Rc;

        let font_bytes = include_bytes!("../../../tests/fixtures/flight-ink.ttf");
        let face = ttf_parser::Face::parse(font_bytes, 0).expect("parse flight-ink.ttf");
        let font_size = 20.0_f32;
        let scale = font_size / f32::from(face.units_per_em());
        let ascent = f32::from(face.ascender()) * scale;
        let cell = [10.0_f32, f32::from(face.ascender() - face.descender()) * scale];
        let glyph_ink_for = |ch: char, col: i32, row: i32| -> Option<([f32; 4], gpui::GlyphInk)> {
            let gid = face.glyph_index(ch)?;
            let bb = face.glyph_bounding_box(gid)?;
            let pen_x = col as f32 * cell[0];
            let pen_y = row as f32 * cell[1] + ascent;
            let x0 = pen_x + f32::from(bb.x_min) * scale;
            let x1 = pen_x + f32::from(bb.x_max) * scale;
            let y0 = pen_y - f32::from(bb.y_max) * scale;
            let y1 = pen_y - f32::from(bb.y_min) * scale;
            let rect = [x0, y0, x1 - x0, y1 - y0];
            let ink = gpui::GlyphInk {
                pen: point(px(pen_x), px(pen_y)),
                bounds: Bounds::new(point(px(x0), px(y0)), size(px(rect[2]), px(rect[3]))),
            };
            Some((rect, ink))
        };
        let intersects = |a: [f32; 4], b: [f32; 4]| {
            a[0] < b[0] + b[2] && a[0] + a[2] > b[0] && a[1] < b[1] + b[3] && a[1] + a[3] > b[1]
        };
        let encloses = |outer: [f32; 4], inner: [f32; 4]| {
            outer[0] <= inner[0] + 1e-4
                && outer[1] <= inner[1] + 1e-4
                && outer[0] + outer[2] >= inner[0] + inner[2] - 1e-4
                && outer[1] + outer[3] >= inner[1] + inner[3] - 1e-4
        };
        let intersection_area = |a: [f32; 4], b: [f32; 4]| {
            let w = ((a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0])).max(0.);
            let h = ((a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1])).max(0.);
            w * h
        };

        let mut mirror = Mirror::new(45, 6, (cell[0] as u32, cell[1] as u32), Default::default())
            .expect("create mirror");
        mirror.vt.vt_write(
            "\x1b[2;5H⏺ \x1b[2;13H漢\x1b[2;21H😀\x1b[2;28H \u{f013} \x1b[2;6H".as_bytes(),
        );
        let frame = Rc::new(mirror.frame(20).expect("snapshot frame").0);
        assert_eq!(frame.cursor, vec![5, 1]);

        let content = [45. * cell[0], 6. * cell[1]];
        let mut pane = Pane::fixture([0., 0., content[0], content[1]], [0., 0.], cell, content);
        pane.visible_cells = (45, 6);
        pane.baseline = Some(ascent);
        pane.frame = frame.clone();
        pane.index_cells();

        let glyph_inks: Vec<gpui::GlyphInk> = frame.lines[1]
            .iter()
            .filter_map(|item| item.2.chars().next().and_then(|ch| glyph_ink_for(ch, i32::from(item.0), 1)))
            .map(|(_, ink)| ink)
            .collect();
        let (cuts, occupied) = pane.cuts(&glyph_inks, 1.);
        assert_eq!(
            cuts,
            vec![
                scatter::Cell::new(4, 1, 2),
                scatter::Cell::new(12, 1, 2),
                scatter::Cell::new(20, 1, 2),
                scatter::Cell::new(27, 1, 3),
            ],
            "four disjoint owners include the spaces, cursor and wide tails",
        );

        let runs = scatter::cell_runs(&cuts, 3);
        let run_rects: Vec<[f32; 4]> = runs.iter().map(|run| pane.cut_rect(run).unwrap()).collect();
        let dust_only = serde_json::json!({"fly_ratio_sparse": 0.0, "fly_ratio_dense": 0.0});
        let built = Scatter::build(
            std::slice::from_ref(&pane),
            &[(cuts.clone(), occupied)],
            1.,
            &dust_only,
            false,
            1.,
        );
        assert!(built.letters.is_empty());

        for (col, ch, wide) in [(4_i32, '⏺', false), (12, '漢', true), (20, '😀', true), (28, '\u{f013}', false)] {
            let (ink, _) = glyph_ink_for(ch, col, 1).expect("symbol ink");
            let top_x = col as f32 * cell[0];
            let top_y = cell[1];
            assert!(ink[2] > 0. && ink[3] > 0., "{ch} has visible ink");
            if ch == '⏺' || ch == '\u{f013}' {
                assert!(ink[0] + ink[2] > top_x + cell[0], "{ch} crosses the right cut");
            }
            if ch == '\u{f013}' {
                assert!(ink[0] < top_x, "gear crosses the left cut too");
            }
            let owners: Vec<[f32; 4]> = run_rects.iter().copied().filter(|&r| intersects(r, ink)).collect();
            assert_eq!(owners.len(), 1, "{ch} must have one whole flying owner: {owners:?}");
            assert!(encloses(owners[0], ink), "{ch} owner {:?} must enclose ink {:?}", owners[0], ink);
            if wide {
                assert!(
                    encloses(owners[0], [top_x, top_y, cell[0] * 2., cell[1]]),
                    "wide head {ch} must own both VT cells",
                );
            }
            let covered: f32 = built.dust.iter().map(|seed| intersection_area(seed.rect, ink)).sum();
            let area = ink[2] * ink[3];
            assert!(
                (covered - area).abs() < 1e-2,
                "{ch} must have one layer of dust coverage ({covered} vs {area})",
            );
        }

        // A text-presentation cluster and the nonblank cell under its right edge
        // must stay together even when that neighbor has a different style.
        mirror.vt.vt_write("\x1b[2J\x1b[?25l\x1b[2;5H⏺\u{fe0e}\x1b[1mM".as_bytes());
        let frame2 = Rc::new(mirror.frame(20).expect("snapshot cluster frame").0);
        let cluster = frame2.lines[1].iter().find(|c| c.0 == 4).expect("cluster cell at col 4");
        assert_eq!(cluster.2, "⏺\u{fe0e}", "text-presentation variation selector stays in the cluster");
        let neighbor = frame2.lines[1].iter().find(|c| c.0 == 5).expect("bold M at col 5");
        assert!(neighbor.2 == "M" && (neighbor.5 & 1) != 0, "styled neighbor cell");

        pane.frame = frame2.clone();
        pane.index_cells();
        assert_ne!(
            pane.cell_layers.get(&(4, 1)),
            pane.cell_layers.get(&(5, 1)),
            "cluster and bold neighbor belong to distinct semantic layers",
        );
        let glyph_inks2: Vec<gpui::GlyphInk> = frame2.lines[1]
            .iter()
            .filter_map(|item| item.2.chars().next().and_then(|ch| glyph_ink_for(ch, i32::from(item.0), 1)))
            .map(|(_, ink)| ink)
            .collect();
        let (cuts2, _) = pane.cuts(&glyph_inks2, 1.);
        assert_eq!(
            cuts2,
            vec![scatter::Cell::new(4, 1, 2)],
            "a styled neighbor under the same ink travels in the same rectangle",
        );
    }

    /// 's zoomed capture density check for GPUI: a 2× zoomed pane (`scale =
    /// 2.0`) keeps 2× logical cut dimensions and 2× per-axis source texel bounds
    /// (4× texel area) at both 1× and 2× backing.
    #[test]
    fn zoomed_pane_capture_preserves_scaled_texel_bounds() {
        use super::{Clock, Scatter, cut_coverage, scatter, vertices};

        let make_pane = |zoom: f32| {
            let cell = [10. * zoom, 20. * zoom];
            let content = [160. * zoom, 160. * zoom];
            let mut pane = Pane::fixture([0., 0., content[0], content[1]], [0., 0.], cell, content);
            pane.unscaled_cell = [10., 20.];
            pane.scale = zoom;
            pane.occupied = vec![(2, 1, 1, 'H' as u32)];
            pane
        };
        let base = make_pane(1.);
        let zoomed = make_pane(2.);
        let cell = scatter::Cell::new(2, 1, 1);
        let cuts = vec![(vec![cell], 1)];
        let settings = serde_json::json!({"fly_ratio_sparse": 1.0, "fly_ratio_dense": 1.0});
        let camera = scatter::Camera::new([512., 512.]);
        let target = [0., 0., 512., 512.];

        let texel_coverage = |verts: &[scatter::Vertex]| -> ([f32; 4], f32) {
            assert!(!verts.is_empty());
            assert_eq!(verts.len() % 24, 0);
            let mut min_x = f32::INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            let mut area = 0.0_f32;
            for prism in verts.chunks_exact(24) {
                let b = prism[0].bounds;
                assert!(prism.iter().all(|v| v.bounds == b));
                min_x = min_x.min(b[0]);
                min_y = min_y.min(b[1]);
                max_x = max_x.max(b[0] + b[2]);
                max_y = max_y.max(b[1] + b[3]);
                area += b[2] * b[3];
            }
            ([min_x, min_y, max_x - min_x, max_y - min_y], area)
        };

        for backing in [1.0_f32, 2.0] {
            let base_cut = base.snapped_cut(&cell, backing, &cut_coverage(&cuts[0].0)).unwrap();
            let zoom_cut = zoomed.snapped_cut(&cell, backing, &cut_coverage(&cuts[0].0)).unwrap();
            assert_eq!(zoom_cut, [base_cut[0] * 2., base_cut[1] * 2., base_cut[2] * 2., base_cut[3] * 2.]);

            let base_scatter = Scatter::build(std::slice::from_ref(&base), &cuts, 1., &settings, true, backing);
            let zoom_scatter = Scatter::build(std::slice::from_ref(&zoomed), &cuts, 1., &settings, true, backing);
            assert!(base_scatter.dust.is_empty() && zoom_scatter.dust.is_empty());
            assert_eq!(base_scatter.letters.len(), 1);
            assert_eq!(zoom_scatter.letters.len(), 2);
            let base_verts = vertices(std::slice::from_ref(&base), &base_scatter, Clock::Departure(0.), target, camera, backing);
            let zoom_verts = vertices(std::slice::from_ref(&zoomed), &zoom_scatter, Clock::Departure(0.), target, camera, backing);
            let (base_union, base_area) = texel_coverage(&base_verts);
            let (zoom_union, zoom_area) = texel_coverage(&zoom_verts);
            assert_eq!(zoom_union, [base_union[0] * 2., base_union[1] * 2., base_union[2] * 2., base_union[3] * 2.]);
            assert_eq!(zoom_union, [40. * backing, 40. * backing, 20. * backing, 40. * backing]);
            assert_eq!(zoom_area, base_area * 4.);
            assert_eq!(zoom_area, (20. * backing) * (40. * backing));
        }
    }
}

/// Live workspace sheet origin for `mod_panel::Workspace::new` (`main.rs`).
fn sheet_origin(area: [f32; 4], (scale, ox, oy): (f32, f32, f32), top: f32) -> [f32; 2] {
    [ox - area[0] * scale, top + oy - area[1] * scale]
}

/// The captured terminals' foreground, drawn once:
/// TerminalRenderSnapshot and its flight cuts.
#[derive(Default)]
struct Snapshot {
    fonts: Rc<terminal_fonts::FontSet>,
    /// Captured live sheet `(scale, sheet_origin, top)` for `mod_panel::Workspace::new`.
    grid: Option<(f32, [f32; 2], f32)>,
    /// Live-matched workspace raster built from `grid` on the active window.
    workspace: RefCell<Option<mod_panel::Workspace>>,
    sheet: RefCell<Option<gpui::LayerTexture>>,
}

#[derive(Clone, Default)]
struct Glyphs(Rc<Snapshot>, Rc<Vec<Pane>>);

impl Glyphs {
    /// Keep the landing pose, lens and title band fixed while the PTY redraws.
    fn refresh_ink(&mut self, ui: &Desktop, eligible: &[u64]) {
        let changed = |pane: &Pane| ui.frames.get(&pane.id).is_some_and(|frame| {
            eligible.contains(&pane.id) && !Rc::ptr_eq(frame, &pane.frame)
                && ui.mirrors.get(&pane.id).is_some_and(|m| m.full_screen() && !m.exited)
        });
        if !self.1.iter().any(changed) {
            return;
        }
        for pane in Rc::make_mut(&mut self.1).iter_mut().filter(|p| changed(p)) {
            pane.frame = ui.frames[&pane.id].clone();
            pane.graphics = ui.graphics.layers.get(&pane.id).cloned();
            pane.decorations = ui.terminal_decorations.get(&pane.id).cloned();
            pane.index_cells();
        }
        self.0.sheet.borrow_mut().take();
    }


    fn capture(ui: &Desktop, area: [f32; 4], (scale, ox, oy): (f32, f32, f32), destination: Option<&Window>) -> Self {
        let mut panes = Vec::new();
        let (mut look, _) = terminal::Look::new(ui.settings.settings.terminal.as_ref());
        look.linear_dim = !ui.terminal_world().has_3d_wall();
        // Arrival precedes the destination's first live paint. Preview the
        // destination's landing lens rather than reading the departing bind.
        let arrival_lens = destination.and_then(|w| {
            ui.arrival_ink_lens(
                w,
                graffitty_scene_core::glam::Vec2::ZERO,
                frame_instant(),
                landing(Mode::FlyAwayAndIn),
            )
        });
        let title = destination.map(|w| {
            let width = f32::from(w.viewport_size().width);
            let height = f32::from(w.viewport_size().height) - ui.chrome_height();
            let [left, right, top, bottom] = ui.docks.insets(width, height);
            let viewport = [(width - left - right).max(1.), (height - top - bottom).max(1.)];
            (pane_header::header_scale(scale, ui.deliberate_scale(w, area)), ui.base_projection(w, area).0, viewport)
        });
        for id in &ui.subscribed {
            let Some(frame) = ui.frames.get(&id.0) else {
                continue;
            };
            let key = pane_id::address(id.0);
            if ui.covered_tile(&key) || (ui.expansion.raised().is_none() && ui.background_depth() > 0. && ui.typing_pane.raised() != Some(id.0)) { continue; }
            let Some(&raw_rect) = ui.pane_rects.get(&key) else {
                continue;
            };
            let (visual, factor) = ui.displayed_pose(&key, raw_rect, area);
            let [x, y, width, height] = visual;
            let pane_scale = scale * factor;
            let shift_rows = ui.mirrors.get(&id.0).map_or(0., |m| m.scroll - m.scroll.ceil()) - ui.pull_rows(id.0);
            let meta = ui.metadata.get(&id.0).unwrap_or(&Value::Null);
            let [left, top, right, bottom] = ui.terminal_content_insets(meta);
            let [cw, ch] = ui.cell(id.0);
            let columns = ((raw_rect[2] - left - right) / cw).ceil().max(0.) as i32;
            let content_height = (raw_rect[3] - top - bottom).max(1.) * pane_scale;
            let rows = (content_height / (ch * pane_scale) - shift_rows).ceil().max(0.) as usize;
            let grid_x = ox + (x - area[0]) * scale + left * pane_scale;
            let grid_y = oy + (y - area[1]) * scale + top * pane_scale;
            let focused = ui.pane == Some(id.0) && destination.is_none_or(|w| w.is_window_active());
            let (focused, look, title_overlap, lens) = ui.painted_ink.get(&id.0).copied()
                .filter(|_| destination.is_none()).unwrap_or_else(|| {
                    let overlap = title.map_or(0., |(header, shown, viewport)| {
                        let compact = framing::compact_header(ui.touch.enabled, shown, viewport, raw_rect);
                        let band = pane_header::title_band(pane_scale, header * factor, raw_rect[3], compact);
                        (band - top * pane_scale).max(0.)
                    });
                    (focused, look, overlap, arrival_lens)
                });
            let mut pane = Pane {
                id: id.0,
                rect: [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, width * scale, height * scale],
                grid: [grid_x, grid_y],
                cell: [cw * pane_scale, ch * pane_scale],
                content: [
                    (raw_rect[2] - left - right).max(1.) * pane_scale,
                    content_height,
                ],
                visible_cells: (columns, rows),
                backgrounds: Vec::new(),
                title_overlap,
                lens,
                frame: frame.clone(),
                window_grid: [
                    grid_x,
                    ui.tab_bar_height() + grid_y,
                ],
                unscaled_cell: [cw, ch],
                scale: pane_scale,
                baseline: meta["font_metrics"]["baseline"].as_f64().map(|b| b as f32),
                thickness: meta["font_metrics"]["thickness"].as_f64().unwrap_or(1.) as f32,
                shift_rows,
                focused,
                look,
                occupied: Vec::new(),
                cell_layers: Default::default(),
                graphics: ui.graphics.layers.get(&id.0).cloned(),
                decorations: ui.terminal_decorations.get(&id.0).cloned(),
            };
            pane.index_cells();
            panes.push(pane);
        }
        let top = ui.tab_bar_height();
        let grid = Some((scale, sheet_origin(area, (scale, ox, oy), top), top));
        Self(Rc::new(Snapshot { fonts: ui.fonts.clone(), grid, ..Snapshot::default() }), Rc::new(panes))
    }

    /// Build a workspace matching the captured sheet's live raster origin and scale.
    fn sync_workspace(&self, w: &Window) {
        if let Some((scale, origin, top)) = self.0.grid {
            *self.0.workspace.borrow_mut() = Some(mod_panel::Workspace::new(w, scale, origin, top));
        }
    }

    /// Whether any captured pane has visible Kitty inline images.
    fn has_graphics(&self) -> bool {
        self.1
            .iter()
            .any(|pane| pane.graphics.as_deref().is_some_and(|layers| !layers.is_empty()))
    }

    /// Each pane's terminal foreground, laid out over its grid.
    fn surfaces(&self, fallback: mod_panel::Workspace) -> Vec<AnyElement> {
        let workspace = self.0.workspace.borrow().unwrap_or(fallback);
        self.1.iter().flat_map(|pane| {
            let split = pane.title_overlap.min(pane.content[1]);
            // The snapshot puts chrome behind flying ink. Preserve the live
            // title's half-strength text in the covered part of the grid.
            [(0., split, 0.5), (split, pane.content[1], 1.)].into_iter()
                .filter(|(from, to, _)| to > from)
                .map(move |(from, to, opacity)| {
                    let rows = band_rows(from, to, pane.content[1], pane.shift_rows, pane.cell[1], band_margin(pane));
                    let grid = div().absolute().left_0().top(px(-from))
                        .w(px(pane.content[0])).h(px(pane.content[1]))
                        .child(terminal::surface_rows(
                            workspace,
                            point(px(pane.window_grid[0]), px(pane.window_grid[1])),
                            pane.shift_rows,
                            pane.frame.clone(),
                            effects::Paint::default(),
                            None,
                            None,
                            pane.unscaled_cell,
                            pane.lens,
                            Rgba::default(),
                            None,
                            pane.baseline,
                            pane.thickness,
                            self.0.fonts.clone(),
                            pane.scale,
                            pane.focused,
                            pane.look,
                            pane.decorations.clone(),
                            rows,
                        ));
                    div().absolute().left(px(pane.grid[0])).top(px(pane.grid[1] + from))
                        .w(px(pane.content[0])).h(px(to - from))
                        .overflow_hidden().opacity(opacity).child(grid).into_any_element()
                })
        }).collect()
    }
}

/// A piece before projection, in world-local pixels.
#[derive(Clone, Copy)]
struct Seed {
    rect: [f32; 4],
    pane: usize,
    rank: f32,
    seed_at: [f32; 2],
}

/// The dust split: some whole letters (in runs of up to three) and the
/// rest of the cuts broken into a grid of fragments each.
#[derive(Default)]
struct Scatter {
    letters: Vec<Seed>,
    dust: Vec<Seed>,
    side: f32,
}

fn cut_coverage(cells: &[scatter::Cell]) -> std::collections::HashSet<(i32, i32)> {
    cells.iter().flat_map(|c| {
        (c.row..c.row + c.rows).flat_map(move |r| {
            (c.column..c.column + c.span).map(move |x| (x, r))
        })
    }).collect()
}

impl Scatter {
    /// `whole`: Fly Away and In's pieces, every cut a letter (no dust), in
    /// coarse blocks past `max_blocks` (TerminalWorld.scatter_block_budget).
    fn build(panes: &[Pane], cuts: &[(Vec<scatter::Cell>, usize)], side: f32, settings: &Value, whole: bool, backing: f32) -> Self {
        let number = |key: &str| settings.get(key).and_then(Value::as_f64);
        let blocks = number("max_blocks").map_or(0, |v| v as usize);
        let blocks = if whole && blocks > 0 { (blocks / panes.len().max(1)).max(1) } else { 0 };
        let budget = number("dust_particles").map_or(scatter::DUST_PARTICLES, |v| v as usize);
        let ratio = scatter::flying_ratio(
            cuts.iter().map(|(_, occupied)| occupied).sum(),
            number("fly_ratio_sparse").map_or(scatter::SPARSE_RATIO, |v| v as f32),
            number("fly_ratio_dense").map_or(scatter::DENSE_RATIO, |v| v as f32),
            number("fly_dense_count").map_or(scatter::DENSE_COUNT, |v| v as usize),
        );
        let budget = graffitty_scene_core::scatter_motion::dust_per_pane(
            budget, panes.len(), cfg!(any(target_os = "android", target_os = "ios")),
        );
        // CellShatter.release_ranks calls randomize(): a new order each switch.
        let mut rng = scatter::Random::randomized();
        let mut out = Self { side, ..Self::default() };
        let coverage: Vec<_> = cuts.iter().map(|(cells, _)| cut_coverage(cells)).collect();
        let mut letter_cells = Vec::new();
        for (index, (pane, (cells, occupied))) in panes.iter().zip(cuts).enumerate() {
            if cells.is_empty() {
                continue;
            }
            if whole {
                letter_cells.extend(scatter::limit_blocks(cells.clone(), blocks).into_iter().map(|cell| (index, cell)));
                continue;
            }
            let keep = scatter::letters(cells, ratio);
            let mut tiles = Vec::new();
            for (cell, keep) in cells.iter().zip(keep) {
                if keep {
                    letter_cells.push((index, *cell));
                } else if let Some(rect) = pane.snapped_cut(cell, backing, &coverage[index]) {
                    graffitty_scene_core::scatter_motion::flight_tiles(rect, |tile| tiles.push(tile));
                }
            }
            let columns: Vec<_> = tiles.iter().map(|t| t[0]).collect();
            let ranks = scatter::release_ranks(&columns, &mut rng, side);
            let (grid_columns, grid_rows) = scatter::fragment_grid(budget, (*occupied).max(tiles.len()), pane.cell);
            for (i, [x, y, w, h]) in tiles.into_iter().enumerate() {
                // Zoomed-out cells do not need multiple particles per logical pixel.
                let grid_columns = grid_columns.min(w.floor().max(1.) as usize);
                let grid_rows = grid_rows.min(h.floor().max(1.) as usize);
                let (fw, fh) = (w / grid_columns as f32, h / grid_rows as f32);
                for row in 0..grid_rows {
                    for column in 0..grid_columns {
                        let at = [x + column as f32 * fw, y + row as f32 * fh];
                        out.dust.push(Seed {
                            rect: [at[0], at[1], fw, fh],
                            pane: index,
                            rank: ranks[i],
                            seed_at: [at[0] + fw * 0.5 - pane.grid[0], at[1] + fh * 0.5 - pane.grid[1]],
                        });
                    }
                }
            }
        }
        // Keep adjacent styles in separate runs, as in CellShatter.
        let mut grouped: Vec<[Vec<scatter::Cell>; GLYPH_BATCHES]> =
            (0..panes.len()).map(|_| Default::default()).collect();
        for (index, cell) in letter_cells {
            let layer = panes[index].layer_of(&cell);
            grouped[index][layer as usize].push(cell);
        }
        for layer in 0..GLYPH_BATCHES as u8 {
            for (index, pane) in panes.iter().enumerate() {
                for run in scatter::cell_runs(&grouped[index][layer as usize], 3) {
                    let Some(rect) = pane.snapped_cut(&run, backing, &coverage[index]) else { continue };
                    let mut emit = |rect: [f32; 4]| out.letters.push(Seed {
                        rect,
                        pane: index,
                        rank: 0.,
                        seed_at: [
                            (rect[0] + rect[2] * 0.5 - pane.grid[0]) / pane.content[0],
                            (rect[1] + rect[3] * 0.5 - pane.grid[1]) / pane.content[1],
                        ],
                    });
                    if blocks > 0 {
                        emit(rect);
                    } else {
                        graffitty_scene_core::scatter_motion::flight_tiles(rect, emit);
                    }
                }
            }
        }
        // CellShatter.assign_release_ranks samples once across every pane and
        // style. A one-glyph batch must not always be first to leave.
        let positions: Vec<_> = out.letters.iter().map(|s| s.rect[0] + s.rect[2] * 0.5).collect();
        for (seed, rank) in out.letters.iter_mut().zip(scatter::release_ranks(&positions, &mut rng, side)) {
            seed.rank = rank;
        }
        out
    }
}

/// An authored 3D world's camera on a sheet: the frame and how far in front
/// of it the sheet stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WorldWall {
    pub frame: WorldFrame,
    pub distance: f32,
    /// Where the world draws this camera's image: `[x, y, w, h]` in window
    /// logical pixels (`[0, 0, viewport]` when the scenery fills the window).
    /// The sheet at rest fills it.
    pub area: [f32; 4],
}

/// Terminal camera on the authored 3D route. The scenery pass limits its
/// own travel independently. Flat worlds keep their screen-space flight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WorldCameras {
    /// The camera projecting terminal layers and its focus distance.
    pub drawn: WorldWall,
    /// Where a session flight lands, while one flies.
    pub destination: Option<WorldWall>,
}

/// One departing session: its letters and dust and its frozen chrome.
#[derive(Clone)]
struct Departing {
    flat_3d: bool,
    glyphs: Glyphs,
    /// Built from the cuts once the snapshot is drawn.
    scatter: Rc<RefCell<Option<Rc<Scatter>>>>,
    side: f32,
    settings: Rc<Value>,
    /// Whether to skip dust splitting.
    whole: bool,
    /// The last frame the departing session drew, for its chrome.
    chrome: Option<gpui::FrameSnapshot>,
    /// Every shown pane (terminals and browsers) in world-local pixels.
    pane_rects: Rc<Vec<(u64, [f32; 4])>>,
    /// Main View border rectangle in world-local pixels when indicators were shown.
    border: Option<[f32; 4]>,
    /// Graph wires, markers, ownership links and visible sockets at departure.
    graph: graph::diagram::TransitionSnapshot,
    /// Sheet scale at departure, for margin sizing around borders/glows.
    scale: f32,
    /// Pane-strip cards on screen when it left, by pane, in window pixels.
    strips: Rc<Vec<(Option<u64>, [f32; 4])>>,
    /// When its clock started; None while the arriving session binds.
    started: Option<Instant>,
    /// Each chrome region rasterized once, at its first paint.
    images: Rc<RefCell<Vec<Option<gpui::LayerTexture>>>>,
    /// Authored 3D worlds: the wall it was drawn on. Its pieces leave from
    /// there while the camera flies on.
    wall: Option<WorldWall>,
}

impl Departing {
    fn progress(&self, now: Instant) -> f32 {
        self.started.map_or(0., |start| (flight_seconds(now, start) / scatter::DEPARTURE).min(1.))
    }
}

/// Fly Away and In's arriving session: its letters fly in from past the eye.
#[derive(Clone)]
struct Arrival {
    glyphs: Glyphs,
    /// Built from the cuts once the snapshot is drawn.
    scatter: Rc<RefCell<Option<Rc<Scatter>>>>,
    side: f32,
    settings: Rc<Value>,
    /// Fly Away and In graph at the landing camera, retained if interrupted
    /// (`TabTransition2D.build`, `graph_layer`).
    graph: Rc<graph::diagram::TransitionSnapshot>,
    landing_center: [f32; 2],
    outlines: Option<Rc<LandingOutlines>>,
    /// Authored 3D worlds: the wall it lands on, at the flight's destination.
    wall: Option<WorldWall>,
}

pub(super) struct LandingOutlines {
    pub border: [f32; 4],
    pub scale: f32,
    pub alpha: f32,
    pub glows: Vec<framing::PaneSurface>,
}

impl LandingOutlines {
    /// Use the same sheet centre on both sides of an interrupted arrival.
    pub(super) fn element(self: Rc<Self>, zoom: ArrivalZoom) -> AnyElement {
        canvas(
            |_, _, _| (),
            move |bounds, _, w, _| {
                self.paint([bounds.origin.x.into(), bounds.origin.y.into()], zoom, w);
            },
        ).absolute().size_full().into_any_element()
    }

    fn paint(&self, origin: [f32; 2], zoom: ArrivalZoom, w: &mut Window) {
        let factor = zoom.ratio;
        let bounds = |rect: [f32; 4]| {
            let [x, y] = zoom.place([rect[0], rect[1]]);
            let (width, height) = (rect[2] * factor, rect[3] * factor);
            Bounds::new(point(px(x + origin[0]), px(y + origin[1])), size(px(width), px(height)))
        };
        w.with_element_opacity(Some(self.alpha * zoom.opacity), |w| {
            for pane in &self.glows {
                let scale = pane.scale * factor;
                framing::paint_selection_glow(w, bounds(pane.rect), px(pane.radius * scale), scale, true);
            }
            framing::paint_main_view_outline(w, bounds(self.border), self.scale * factor, true);
        });
    }
}

/// A layer an interrupted switch left behind (TabTransition2D.retire).
#[derive(Clone)]
enum Retiring {
    /// A departure keeps flying on its own clock.
    Departure(Departing),
    /// Fly Away and In's arrival, interrupted at `phase`, flies back out
    /// (ScatterMotion.retire_flight).
    Flight { arrival: Arrival, phase: f32, started: Instant },
    /// A landing arrival freezes as displayed and fades over
    /// TabDepthMotion.RETIRE_DURATION.
    Arrival { frame: Option<gpui::FrameSnapshot>, image: Rc<RefCell<Option<gpui::LayerTexture>>>, started: Instant },
}

/// TabDepthMotion.RETIRE_DURATION.
const RETIRE: f32 = 0.18;

fn flight_seconds(now: Instant, started: Instant) -> f32 {
    now.saturating_duration_since(started).as_secs_f32()
}

/// Session flights, pane expansion and the world camera share the wall
/// clock unless a capture is stepping through frames with `bench::SimClock`.
pub(crate) fn frame_instant() -> Instant {
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    if let Some((now, _)) = bench::SIM_NOW.get() {
        return now;
    }
    #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
    return crate::e2e::animation_now();
    #[cfg(not(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e")))]
    Instant::now()
}

/// TerminalWorld.TRANSITION_WAIT_SECONDS: how long a switch waits for the
/// arriving session's snapshot before showing the live workspace.
const TRANSITION_WAIT_SECONDS: f32 = 2.0;

fn arrival_fade(started: Instant, now: Instant) -> f32 {
    let phase = (flight_seconds(now, started) / RETIRE).clamp(0., 1.);
    1. - phase * phase * phase * (phase * (phase * 6. - 15.) + 10.)
}

impl Retiring {
    fn active(&self, now: Instant) -> bool {
        match self {
            Self::Departure(departing) => departing.progress(now) < 1.,
            // TabTransition2D.advance_retirement: until DEPARTURE has passed.
            Self::Flight { started, .. } => flight_seconds(now, *started) < scatter::DEPARTURE,
            // Keep uncaptured arrivals alive until their first snapshot is taken
            // (bounded by TRANSITION_WAIT_SECONDS); start the RETIRE fade once captured.
            Self::Arrival { frame: None, started, .. } => flight_seconds(now, *started) < TRANSITION_WAIT_SECONDS,
            Self::Arrival { frame: Some(_), started, .. } => flight_seconds(now, *started) < RETIRE,
        }
    }
}

thread_local! {
    /// Surfaces this module painted last frame: never part of a later capture.
    static PAINTED: std::cell::RefCell<std::collections::HashMap<gpui::WindowId, Vec<[f32; 4]>>> = std::cell::RefCell::default();
}

pub(super) fn forget_painted(id: gpui::WindowId) {
    PAINTED.with_borrow_mut(|painted| painted.remove(&id));
}

fn note_painted(w: &Window, bounds: Bounds<Pixels>) {
    PAINTED.with_borrow_mut(|painted| painted.entry(w.window_handle().window_id()).or_default().push(rect_of(bounds)));
}

fn rect_of(bounds: Bounds<Pixels>) -> [f32; 4] {
    [
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    ]
}

pub(super) struct Flight {
    mode: Mode,
    /// Its depth-of-field scratch (wgpu): this window's own, kept while it
    /// flies (an interrupting switch inherits it) and dropped with it.
    scratch: FlightScratch,
    /// None when a switch interrupted the previous arrival: The live
    /// sheet is hidden then, so there is nothing new to capture.
    departure: Option<Departing>,
    arrival: Option<Arrival>,
    retiring: Vec<Retiring>,
    /// 1 blows the pieces left (a later session), -1 right.
    side: f32,
    /// Capture the frame on screen at the next render.
    capture: bool,
    /// Bitmask of `retiring` arrival slots captured on the rest frame so a
    /// deferred `preparing` start still re-anchors their fade clock on start.
    captured_arrivals: u8,
    /// Surfaces this module painted in the captured frame.
    painted: Vec<[f32; 4]>,
    requested: Instant,
    destination: transition_arrival::Arrival,
    started: Option<Instant>,
    /// The departing session's view and tab area, where the camera leaves.
    camera: Option<((f32, f32, f32), [f32; 4])>,
    /// A pane drag's switch (SessionPanelDrag.reveal): hold the departing
    /// frame until the arriving session can draw, then swap in one frame.
    cut: bool,
    /// Another desktop of this window drew the departing frame: a switch
    /// between servers (`leave_for_server`).
    server: bool,
    /// The authored world's cameras this frame (`observe_world`).
    world: Option<WorldCameras>,
}

/// A departing server's frame on its way to the next server's desktop.
pub(super) struct ServerFlight {
    flight: Flight,
    snapshot: Option<gpui::FrameSnapshot>,
}

/// An interrupting switch's scratch: the flight it interrupts keeps
/// flying as retiring layers, so the window keeps the one set; a window's
/// first flight gets its own.
fn inherited_scratch(previous: Option<&Flight>) -> FlightScratch {
    previous.map(|flight| flight.scratch.clone()).unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingFlightAction {
    Wait,
    Start,
    CutOver,
    CancelAndRedraw,
}

impl Flight {
    fn landed(&self, now: Instant) -> bool {
        self.started.is_some_and(|start| flight_seconds(now, start) >= landing(self.mode))
    }

    /// SwitchTimeline.arrival_start: Fly Away and In's arrival lands with
    /// the camera; 0 before it starts, 1 once landed.
    fn arrive(&self, t: f32) -> f32 {
        match self.mode {
            Mode::FlyAwayAndIn => ((t - (landing(self.mode) - scatter::ARRIVAL)) / scatter::ARRIVAL).clamp(0., 1.),
            // TabDepthMotion's live zoom, 0.42 s starting 0.08 s in.
            _ => ((t - 0.08) / tab_transition::DURATION).clamp(0., 1.),
        }
    }

    /// A cut ends as soon as the arriving session draws; nothing flies.
    fn cut_over(&self) -> bool {
        self.cut && self.started.is_some()
    }

    #[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
    pub(super) fn is_cut(&self) -> bool {
        self.cut
    }

    #[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
    pub(super) fn mode(&self) -> Mode {
        self.mode
    }

    /// Decide how an unstarted flight resolves on this frame. Empty
    /// destinations cancel immediately (even on the capture frame) to match
    /// `world_preview::resolve_session_switch_state` and
    /// `TerminalWorld._session_capture_held`.
    fn pending_action(
        &self,
        preparing: bool,
        bound: bool,
        settled: bool,
        empty_destination: bool,
        now: Instant,
    ) -> PendingFlightAction {
        if self.started.is_some() {
            return PendingFlightAction::Wait;
        }
        if empty_destination {
            return PendingFlightAction::CancelAndRedraw;
        }
        if preparing {
            return PendingFlightAction::Wait;
        }
        if bound && settled {
            if self.cut {
                PendingFlightAction::CutOver
            } else {
                PendingFlightAction::Start
            }
        } else if now.saturating_duration_since(self.requested).as_secs_f32() > TRANSITION_WAIT_SECONDS {
            PendingFlightAction::CancelAndRedraw
        } else {
            PendingFlightAction::Wait
        }
    }

    /// Whether this flight still needs its rest-capture preparation frame
    /// before starting the terminal and 3D world clocks (`session_flight_frame`).
    #[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
    pub(super) fn preparing(&self) -> bool {
        self.capture && !self.cut && self.departure.is_some()
    }

    fn needs_arrival_sample(&self) -> bool {
        self.started.is_none() && self.mode == Mode::FlyAwayAndIn && !self.cut
    }

    /// Probe the same layout gate without advancing it. Once the flight starts,
    /// the world camera can run without rebuilding a pane list every frame.
    #[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
    fn arrival_ready(&self, sample: impl FnOnce() -> Option<transition_arrival::Geometry>) -> bool {
        !self.needs_arrival_sample() || self.destination.settled_with(sample().as_ref())
    }

    /// Navigation can reset before the destination binds. Hold the last
    /// painted follow until capture, then ease it on the session clock.
    #[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
    pub(super) fn follow_phase(&self, now: Instant) -> Option<(Instant, f32)> {
        if self.cut || self.mode == Mode::None { return None; }
        let phase = self.started.map_or(0., |start| {
            (flight_seconds(now, start) / landing(self.mode)).clamp(0., 1.)
        });
        Some((self.requested, tab_transition::smooth(phase)))
    }

    /// Keeps the arriving graph in sync with the landing frame shown on screen
    /// so an interruption fades out that exact snapshot without a jump.
    pub(super) fn set_arrival_graph(&mut self, graph: graph::diagram::TransitionSnapshot, center: [f32; 2]) {
        if let Some(arrival) = self.arrival.as_mut() {
            arrival.graph = Rc::new(graph);
            arrival.landing_center = center;
        }
    }

    pub(super) fn set_arrival_outlines(&mut self, outlines: Option<Rc<LandingOutlines>>) {
        if let Some(arrival) = self.arrival.as_mut() {
            arrival.outlines = outlines;
        }
    }

    /// The authored world's cameras this frame, sampled before the flight
    /// frame is built. A departure keeps the wall the camera showed when it
    /// was first seen; an arrival lands on the flight's destination.
    /// None (flat worlds, no scenery) keeps the flight in screen space.
    ///
    /// The destination follows the final layout (fit, docks, resize)
    /// every frame it is known, so the letters land on the laid-out panes.
    /// Without one (nothing travels, or it landed) the arrival keeps its
    /// last wall, or takes the camera drawn when it has none.
    pub(super) fn observe_world(&mut self, cameras: Option<WorldCameras>) {
        self.world = cameras;
        let Some(cameras) = cameras else { return };
        if let Some(departure) = self.departure.as_mut().filter(|d| d.wall.is_none()) {
            departure.wall = Some(cameras.drawn);
        }
        if let Some(arrival) = self.arrival.as_mut() {
            match cameras.destination {
                Some(destination) => arrival.wall = Some(destination),
                None => {
                    arrival.wall.get_or_insert(cameras.drawn);
                }
            }
        }
    }

    /// Flat2DWorld._retire_displayed_layers: keep up to two active layers when
    /// another switch interrupts this flight, and report whether the live sheet
    /// can be captured as the next departure.
    fn retire_into(self, now: Instant) -> (Vec<Retiring>, bool) {
        let capture_sheet = self.started.is_none() || self.landed(now);
        let phase = self.started.map(|start| transition_fade::arrival_progress(self.arrive(flight_seconds(now, start))));
        let mut retiring: Vec<Retiring> = self
            .retiring
            .into_iter()
            .filter(|layer| layer.active(now))
            .collect();
        // An unbound or already-finished departure is discarded.
        if let Some(departure) = self.departure.filter(|d| d.started.is_some() && d.progress(now) < 1.) {
            retiring.push(Retiring::Departure(departure));
        }
        if let Some(phase) = phase.filter(|_| !capture_sheet) {
            match self.arrival {
                Some(arrival) => retiring.push(Retiring::Flight {
                    arrival,
                    phase,
                    started: now,
                }),
                None => retiring.push(Retiring::Arrival {
                    frame: None,
                    image: Default::default(),
                    started: now,
                }),
            }
        }
        while retiring.len() > 2 {
            retiring.remove(0);
        }
        (retiring, capture_sheet)
    }

    /// Start the flight and its departure at one post-capture instant, and
    /// re-anchor any `Retiring::Arrival` snapshots captured in the same frame.
    fn start_at(&mut self, now: Instant, captured_arrivals: u8) {
        self.started = Some(now);
        if let Some(departure) = self.departure.as_mut() {
            departure.started = Some(now);
        }
        for (index, layer) in self.retiring.iter_mut().enumerate() {
            if index < 8
                && (captured_arrivals & (1u8 << index)) != 0
                && let Retiring::Arrival { started, .. } = layer
            {
                *started = now;
            }
        }
    }
}

impl Desktop {
    pub(super) fn clear_session_flight(&mut self) {
        self.session_flight = None;
        self.flat_lens.cancel_session_bind();
    }

    /// `next` is the arriving session: a later one in server order blows the
    /// pieces left, an earlier one right (RemoteConnection.session_switch_side).
    pub(super) fn begin_session_flight(&mut self, next: &str, cut: bool) {
        // The server just shown opens its session: the frame that leaves is
        // still the other server's, which this flight already holds.
        if self.session_flight.as_ref().is_some_and(|flight| flight.server && flight.started.is_none()) {
            return;
        }
        let order: Vec<&str> = self.sessions.as_array().map_or(Vec::new(), |list| {
            list.iter().filter_map(|session| session["id"].as_str()).collect()
        });
        let place = |id: &str| order.iter().position(|other| *other == id);
        let side = match (place(&self.workspace), place(next)) {
            (Some(leaving), Some(arriving)) if arriving < leaving => -1.,
            _ => 1.,
        };
        self.begin_flight(side, cut);
    }

    /// This window is about to show another server: the flight its
    /// desktop takes over with [`Self::arrive_from_server`].
    pub(super) fn leave_for_server(&mut self) -> Option<ServerFlight> {
        // A kept server must never supply an old projected frame on return.
        let snapshot = self.flat_snapshot.take();
        self.painted_tab?;
        self.begin_flight(1., false);
        let mut flight = self.session_flight.take()?;
        flight.server = true;
        self.flat_lens.cancel_session_bind();
        Some(ServerFlight { flight, snapshot })
    }

    /// The other half, before this desktop's first frame. A server listed
    /// `earlier` in the Sessions panel blows the pieces right.
    pub(super) fn arrive_from_server(&mut self, leaving: ServerFlight, earlier: bool) {
        let ServerFlight { mut flight, snapshot } = leaving;
        if self.session_effect == Mode::None || !self.effect_allows("session_switch") {
            return;
        }
        flight.mode = self.session_effect;
        if earlier {
            flight.side = -1.;
            if let Some(departure) = flight.departure.as_mut() { departure.side = -1.; }
        }
        self.flat_snapshot.keep(snapshot);
        if self.terminal_world().has_3d_wall() { self.flat_lens.begin_session_bind(); }
        self.session_flight = Some(flight);
    }

    /// `frame` is what the other server's window last showed, unless its
    /// desktop already handed over a clean one.
    pub(super) fn depart_with(&mut self, frame: gpui::FrameSnapshot) {
        if self.session_flight.as_ref().is_some_and(|flight| flight.server && flight.capture) {
            let frame = self.flat_snapshot.take().unwrap_or(frame);
            self.flat_snapshot.keep(Some(frame));
        }
    }

    fn begin_flight(&mut self, side: f32, cut: bool) {
        // Push/Pull paints two transformed tabs. Neither matches the resting
        // glyph positions used for a session departure.
        let switching_tabs = self.departure.is_some() || !self.retired_tabs.is_empty();
        self.clear_departure();
        self.clear_retired_tabs();
        let previous = self.session_flight.take();
        let scratch = inherited_scratch(previous.as_ref());
        if self.session_effect == Mode::None || !self.effect_allows("session_switch") {
            self.flat_lens.cancel_session_bind();
            return;
        }
        if self.terminal_world().has_3d_wall() {
            self.flat_lens.begin_session_bind();
        } else {
            self.flat_lens.cancel_session_bind();
        }
        let now = frame_instant();
        // Flat2DWorld._retire_displayed_layers: an interrupted switch keeps
        // what is on screen and retires it, at most two layers.
        let (retiring, capture_sheet) = previous
            .map_or((Vec::new(), true), |previous| previous.retire_into(now));
        let departure = (capture_sheet && !switching_tabs).then(|| self.capture_departure(side)).flatten();
        // Start the bind-wait timeout after departure glyph capture finishes.
        let requested = now.max(frame_instant());
        let camera = self.painted_tab.and_then(|(tab, view)| Some((view, self.state.tabs.get(&tab)?.area)));
        self.session_flight = Some(Flight {
            mode: self.session_effect,
            scratch,
            departure,
            arrival: None,
            retiring,
            side,
            capture: true,
            captured_arrivals: 0,
            painted: Vec::new(),
            requested,
            destination: Default::default(),
            started: None,
            camera,
            cut,
            server: false,
            world: None,
        });
    }

    fn capture_departure(&self, side: f32) -> Option<Departing> {
        let (_, projection) = self.painted_tab?;
        let area = self.painted_area;
        let glyphs = Glyphs::capture(self, area, projection, None);
        let (scale, ox, oy) = projection;
        let project = |[x, y, w, h]: [f32; 4]| {
            [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale]
        };
        // A pane can paint its title before its first terminal frame arrives.
        let pane_rects = self.subscribed.iter().filter_map(|id| {
            let key = pane_id::address(id.0);
            let rect = *self.pane_rects.get(&key)?;
            if self.covered_tile(&key) {
                return None;
            }
            Some((id.0, project(self.displayed_pane_rect(&key, rect, area))))
        }).collect();
        let border = self.painted_indicators.then_some([ox, oy, area[2] * scale, area[3] * scale]);
        let settings = self.world_settings.session_table.clone();
        // Per-desktop strip cards painted on this desktop's last frame (window pixels),
        // immune to multi-desktop/remote-swipe clears and interrupted Push/Pull layers.
        let tab_bar = self.tab_bar_height();
        let strips: Vec<_> = if self.painted_strip_fade > 0. {
            self.painted_strips
                .iter()
                .filter(|(_, _, _, a)| *a > 0.)
                .map(|(key, _, [x, y, w, h], _)| (pane_id::parse(key), [*x, *y + tab_bar, *w, *h]))
                .collect()
        } else {
            Vec::new()
        };
        Some(Departing {
            flat_3d: self.world.path() == "flat-3d",
            glyphs,
            scatter: Default::default(),
            side,
            settings: Rc::new(settings),
            // TerminalWorld.dust_effect: both fly_away and fly_away_and_in split
            // occupied cells into whole letters and 3D dust fragments.
            whole: false,
            chrome: None,
            pane_rects: Rc::new(pane_rects),
            border,
            graph: self.painted_graph.clone(),
            scale,
            strips: Rc::new(strips),
            started: None,
            images: Default::default(),
            // Taken from the first world camera seen (`observe_world`).
            wall: None,
        })
    }

    fn arrival_pane(&self, id: u64, key: &str) -> Option<(transition_arrival::Pane, bool)> {
        let rect = *self.pane_rects.get(key)?;
        let meta = self.metadata.get(&id)?;
        let expected = [u16::try_from(meta["columns"].as_u64()?).ok()?, u16::try_from(meta["rows"].as_u64()?).ok()?];
        let frame = self.frames.get(&id)?;
        let mirror = self.mirrors.get(&id)?;
        let grid = [mirror.columns, mirror.rows];
        if grid != expected || !transition_arrival::grid_ready(
            expected, [frame.columns, frame.rows], mirror.needs_repaint(), mirror.drawn_since_resize(),
        ) {
            return None;
        }
        Some((transition_arrival::Pane { id, rect, grid, resizes: mirror.resizes() },
              mirror.full_screen() && !mirror.exited))
    }

    fn arrival_geometry(&self, now: Instant) -> Option<transition_arrival::Geometry> {
        self.sample_arrival(now, false)
    }

    fn sample_arrival(&self, now: Instant, ink_only: bool) -> Option<transition_arrival::Geometry> {
        let tab = self.tab?;
        if !self.workspace_media_ready() || self.session_switching.is_some()
            || !self.arrival_layout_ready(tab)
        {
            return None;
        }
        let area = self.tab_area(tab).unwrap_or(self.state.tabs.get(&tab)?.area);
        let mut full_screen = false;
        let mut panes = Vec::new();
        for &SessionId(id) in &self.subscribed {
            if id >= pane_id::CHROMIUM_BASE { continue; }
            let key = pane_id::address(id);
            if self.covered_tile(&key) { continue; }
            let Some((pane, active)) = self.arrival_pane(id, &key) else {
                if ink_only { continue; }
                return None;
            };
            full_screen |= active;
            panes.push(pane);
        }
        Some(transition_arrival::Geometry { tab, area, panes, sampled_at: now, full_screen })
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    pub(super) fn session_flight_arrival_ready(&self, now: Instant) -> bool {
        self.session_flight
            .as_ref()
            .is_some_and(|flight| flight.arrival_ready(|| self.arrival_geometry(now)))
    }

    #[cfg(any(test, feature = "terminal-bench"))]
    pub(super) fn session_flight_frame(&mut self, w: &Window) -> Option<FlightFrame> {
        self.session_flight_frame_at(w, frame_instant())
    }

    pub(super) fn session_flight_frame_at(&mut self, w: &Window, frame_clock: Instant) -> Option<FlightFrame> {
        // This render paints surfaces anew; the last frame's are still listed for capture below.
        let painted = PAINTED.with_borrow_mut(|frames| frames.remove(&w.window_handle().window_id()).unwrap_or_default());
        // A flight that ends here is dropped, and its scratch with it.
        let Some(mut flight) = self.session_flight.take() else { return None };
        let empty_destination = self.workspace_topology_ready
            && self.visible_tabs().is_empty()
            && !self.tab.is_some_and(|id| self.state.tabs.contains_key(&id));
        if flight.started.is_none() && empty_destination {
            self.flat_lens.cancel_session_bind();
            w.request_animation_frame();
            return None;
        }
        let mut now = frame_clock;
        let capture = std::mem::take(&mut flight.capture);
        if capture {
            // The frame on screen is still the one the departing session drew.
            {
                // A projected wall is a single surface. Its source still has the
                // pane bounds and tagged background needed by the departure.
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                crate::terminal_bench::note_tab_snapshot("rendered_snapshot");
                let frame = self.flat_snapshot.take().unwrap_or_else(|| w.rendered_snapshot());
                // Advance past snapshot readback so newly captured retiring arrivals
                // do not burn their RETIRE fade clock during capture.
                now = now.max(frame_instant());
                if let Some(departure) = flight.departure.as_mut() {
                    departure.chrome = Some(frame.clone());
                }
                for (index, layer) in flight.retiring.iter_mut().enumerate() {
                    if let Retiring::Arrival { frame: slot @ None, started, .. } = layer {
                        *slot = Some(frame.clone());
                        *started = now;
                        if index < 8 {
                            flight.captured_arrivals |= 1u8 << index;
                        }
                    }
                }
                flight.painted = painted;
            }
        }
        // Paint the first frame at rest before starting the clock. Capturing
        // a busy terminal and building its glyph pieces can take several frames.
        // The first paint also rasterizes the pane crops on flat and scenery
        // worlds. Charging that work to the clock skips the start of the fade.
        let preparing = capture && !flight.cut && flight.departure.is_some();
        // Interrupted flights also read back retiring arrivals without a departure.
        let settled = !flight.needs_arrival_sample() || {
            let geometry = self.arrival_geometry(frame_clock);
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            if !capture && geometry.as_ref().is_some_and(|g| g.full_screen) && bench::FIRST_READY.get().is_none() {
                bench::FIRST_READY.set(Some(frame_clock));
            }
            let ready = flight.destination.observe_paint(geometry, capture);
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            if ready && bench::GRACE_MS.get().is_none() {
                bench::GRACE_MS.set(bench::FIRST_READY.get().map(|t| frame_clock.saturating_duration_since(t).as_millis()));
            }
            ready
        };
        let bound_tab = self
            .tab
            .and_then(|tab_id| self.state.tabs.get(&tab_id).map(|tab| (tab_id, tab.area)))
            .filter(|_| {
                self.workspace_topology_ready
                    // A server shown for another of its sessions lands there.
                    && !(flight.server && self.session_switching.is_some())
                    && self
                        .subscribed
                        .iter()
                        .all(|id| id.0 >= pane_id::CHROMIUM_BASE || self.frames.contains_key(&id.0))
            });
        match flight.pending_action(preparing, bound_tab.is_some(), settled, empty_destination, now) {
            PendingFlightAction::Start => {
                let (tab_id, tab_area) = bound_tab.expect("bound_tab required for Start");
                if flight.mode == Mode::FlyAwayAndIn && !flight.cut {
                    let area = self.tab_area(tab_id).unwrap_or(tab_area);
                    let projection = self.unglided_projection(w, area);
                    let graph = self.graph_transition_snapshot(w, tab_id, area, projection);
                    flight.arrival = Some(Arrival {
                        glyphs: Glyphs::capture(self, area, projection, Some(w)),
                        scatter: Default::default(),
                        side: flight.side,
                        settings: Rc::new(self.world_settings.session_table.clone()),
                        graph: Rc::new(graph),
                        landing_center: [projection.1 + area[2] * projection.0 * 0.5, projection.2 + area[3] * projection.0 * 0.5],
                        outlines: None,
                        wall: flight.world.map(|world| world.destination.unwrap_or(world.drawn)),
                    });
                }
                // Start flight, departure, lens and camera glide together AFTER
                // snapshot and glyph captures finish so capture latency never eats
                // into the animation clock or skews world/camera sync.
                now = now.max(frame_instant());
                let captured_arrivals = std::mem::take(&mut flight.captured_arrivals);
                flight.start_at(now, captured_arrivals);
                #[cfg(all(feature = "world-preview", wgpu_renderer))]
                if let Some(scene) = &self.preview {
                    scene.borrow_mut().finish_session_capture(now);
                }
                self.flat_lens.finish_session_bind(now, flat_world::SWITCH_LENS_DURATION);
                if let Some(camera) = flight.camera {
                    self.begin_session_glide(camera, landing(flight.mode), now);
                }
            }
            PendingFlightAction::CutOver => {
                flight.started = Some(now);
            }
            PendingFlightAction::CancelAndRedraw => {
                self.flat_lens.cancel_session_bind();
                w.request_animation_frame();
                return None;
            }
            PendingFlightAction::Wait => {}
        }
        if flight.cut_over() {
            self.flat_lens.cancel_session_bind();
            return None;
        }
        // terminal-bench: the Fly Away order trial pins the flight's clock.
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        let now = match (bench::CLOCK.get(), flight.started) {
            (Some(seconds), Some(start)) => start + std::time::Duration::from_secs_f32(seconds),
            _ => now,
        };
        flight.retiring.retain(|layer| layer.active(now));
        let t = flight
            .started
            .map_or(0., |start| flight_seconds(now, start));
        let scatter = flight.mode == Mode::FlyAwayAndIn;
        let leave = flight.departure.as_ref().map_or(1., |departure| departure.progress(now));
        let arrive = flight.arrive(t);
        if leave >= 1. && arrive >= 1. && flight.retiring.is_empty() {
            return None;
        }
        if let Some(departure) = &flight.departure {
            departure.glyphs.sync_workspace(w);
        }
        if let Some(arrival) = &mut flight.arrival {
            if arrive > 0. && arrive < 1. {
                let eligible = flight.destination.begin_ink(|| self.sample_arrival(frame_clock, true));
                if !eligible.is_empty() {
                    arrival.glyphs.refresh_ink(self, &eligible);
                }
            }
            arrival.glyphs.sync_workspace(w);
        }
        for layer in &flight.retiring {
            match layer {
                Retiring::Departure(departing) => departing.glyphs.sync_workspace(w),
                Retiring::Flight { arrival, .. } => arrival.glyphs.sync_workspace(w),
                Retiring::Arrival { .. } => {}
            }
        }
        let flat_3d = self.world.path() == "flat-3d";
        // Graffitty delays the live sheet by 80 ms, then applies
        // TabDepthMotion.
        let eased = tab_transition::smooth(arrive);
        let dof = self.effect_allows("camera.dof");
        let frame = FlightFrame {
            scratch: flight.scratch.clone(),
            departure: flight.departure.clone(),
            retiring: flight.retiring.clone(),
            arrival: flight.arrival.clone(),
            now,
            painted: Rc::new(flight.painted.clone()),
            arrive,
            flat_3d,
            scatter,
            show_live: (!scatter || arrive >= 1.) && flight.started.is_some(),
            scale: if scatter { 1. } else { live_scale(eased) },
            // TabTransition2D's depth path: opacity 1 - phase, blur 6 · phase.
            opacity: if scatter { 1. } else { eased },
            blur: if !scatter { graffitty_scene_core::depth_blur::depth_blur_radius(1. - eased, dof) } else { 0. },
            center: Default::default(),
            workspace: mod_panel::Workspace::new(w, 1., [0., 0.], self.tab_bar_height()),
            world: flight.world.map(|world| world.drawn),
            lens: {
                let optics = self.flat_lens.resolved();
                FlightLens::of(dof, flat_3d || flight.world.is_some(), optics.blur_radius, optics.depth_range)
            },
        };
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        let frame = FlightFrame { blur: bench::BLUR.get().unwrap_or(frame.blur), ..frame };
        self.session_flight = Some(flight);
        w.request_animation_frame();
        Some(frame)
    }
}

/// terminal-bench hooks for the Fly Away order trial
/// (`terminal_bench::workspace::fly_away`). Release builds have none.
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
pub(crate) mod bench {
    use std::cell::Cell;
    /// Exercise two rapid switches on the prepared workspace without waiting on
    /// server traffic. Pin the second flight and the retiring layer to one clock.
    pub(crate) fn prepare_interrupt(ui: &mut super::Desktop, win: &gpui::Window) {
        use super::{Mode, landing, scatter};
        ui.session_flight = None;
        ui.session_effect = Mode::FlyAwayAndIn;
        ui.begin_session_flight("first", false);
        CLOCK.set(Some(0.));
        ui.session_flight_frame(win).expect("prepared flight");
        let first = ui.session_flight.as_mut().unwrap();
        first.departure = None;
        CLOCK.set(Some(landing(first.mode) - 0.15 * scatter::ARRIVAL));
    }

    /// Step the canvas glide and lens to the same instant as the letters.
    pub(crate) fn seek_landing(ui: &super::Desktop, seconds: f32) {
        let start = ui.session_flight.as_ref().and_then(|flight| flight.started).expect("started flight");
        let elapsed = std::time::Duration::from_secs_f32(seconds);
        SIM_NOW.set(Some((start + elapsed, elapsed)));
    }

    pub(crate) fn landing_clock() -> f32 {
        super::landing(super::Mode::FlyAwayAndIn)
    }

    pub(crate) fn captured_grid(ui: &super::Desktop) -> Option<(u64, &graffitty_protocol::Frame)> {
        let panes = &ui.session_flight.as_ref()?.arrival.as_ref()?.glyphs.1;
        let [pane] = panes.as_slice() else { return None };
        Some((pane.id, pane.frame.as_ref()))
    }

    pub(crate) fn has_snapshot(ui: &super::Desktop) -> bool {
        ui.session_flight.as_ref().is_some_and(|flight| {
            flight.started.is_some() && flight.arrival.is_some()
        })
    }

    pub(crate) fn interrupt_zoom(ui: &mut super::Desktop) {
        let first = ui.session_flight.as_mut().expect("live Fly Away");
        assert!(matches!(first.mode, super::Mode::FlyAway));
        // The settled bench has spent longer than the flight duration on this shot.
        first.started = Some(std::time::Instant::now()
            - std::time::Duration::from_secs_f32(CLOCK.get().unwrap()));
        CLOCK.set(Some(0.));
        KEPT_ZOOMED.set(0);
        ui.begin_session_flight("interrupt-zoom", false);
    }

    pub(crate) fn interrupt(ui: &mut super::Desktop, win: &gpui::Window) {
        use super::{Retiring, landing, scatter};
        let first = ui.session_flight.as_mut().unwrap();
        CLOCK.set(Some(0.));
        first.started = Some(std::time::Instant::now()
            - std::time::Duration::from_secs_f32(landing(first.mode) - 0.15 * scatter::ARRIVAL));
        ui.begin_session_flight("second", false);
        ui.session_flight_frame(win).expect("interrupted flight");
        ui.session_flight_frame(win).expect("settled interrupted flight");
        let second = ui.session_flight.as_mut().unwrap();
        let [Retiring::Flight { started, phase, .. }] = second.retiring.as_mut_slice() else {
            panic!("expected one retiring arrival")
        };
        assert!((*phase - 0.15).abs() < 0.001);
        *started = second.started.unwrap();
    }

    thread_local! {
        pub(crate) static KEPT_ZOOMED: Cell<usize> = const { Cell::new(0) };
        /// Seconds since the flight started, in place of the wall clock.
        pub(crate) static FIRST_READY: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
        pub(crate) static GRACE_MS: Cell<Option<u128>> = const { Cell::new(None) };
        pub(crate) static CLOCK: Cell<Option<f32>> = const { Cell::new(None) };
        /// The arrival's depth blur, in place of the real one.
        pub(crate) static BLUR: Cell<Option<f32>> = const { Cell::new(None) };
        /// Draw the lifted outlines, the sharp graph (diagnostic frames hide one).
        pub(crate) static LAYERS: Cell<[bool; 2]> = const { Cell::new([true; 2]) };
        /// The last arrival frame: show_live, the outlines' zoom, the graph's zoom.
        pub(crate) static DRAWN: Cell<Option<(bool, Option<super::ArrivalZoom>, Option<super::ArrivalZoom>)>> =
            const { Cell::new(None) };
        /// The instant used for camera motion and elapsed time for particles.
        pub(crate) static SIM_NOW: Cell<Option<(std::time::Instant, std::time::Duration)>> = const { Cell::new(None) };
    }

    /// Steps per simulated second of the world flight bench.
    pub(crate) const SIM_HZ: u64 = 60;

    /// The world flight bench's clock: `steps` frames of 1/`SIM_HZ` s after
    /// `base`, read by `super::frame_instant` on this thread. Dropping it (an
    /// early return, a panic, the trial's end) gives the wall clock back.
    pub(crate) struct SimClock {
        base: std::time::Instant,
        steps: u64,
    }

    impl SimClock {
        pub(crate) fn start(base: std::time::Instant) -> Self {
            SIM_NOW.set(Some((base, std::time::Duration::ZERO)));
            Self { base, steps: 0 }
        }

        /// `steps` frames after `base`, exact to the nanosecond (126 steps: 2.1 s).
        pub(crate) fn at(base: std::time::Instant, steps: u64) -> std::time::Instant {
            base + std::time::Duration::from_nanos(steps * 1_000_000_000 / SIM_HZ)
        }

        pub(crate) fn step(&mut self) {
            self.steps += 1;
            let now = Self::at(self.base, self.steps);
            SIM_NOW.set(Some((now, now - self.base)));
        }

        pub(crate) fn steps(&self) -> u64 {
            self.steps
        }

        /// Simulated seconds since `base`.
        pub(crate) fn seconds(&self) -> f64 {
            Self::at(self.base, self.steps).saturating_duration_since(self.base).as_secs_f64()
        }
    }

    impl Drop for SimClock {
        fn drop(&mut self) {
            SIM_NOW.set(None);
        }
    }

    /// Steps from a Fly Away and In start to its landing (2.1 s: 126).
    #[cfg(test)]
    pub(crate) fn landing_steps() -> u64 {
        (super::landing(super::Mode::FlyAwayAndIn) * SIM_HZ as f32).round() as u64
    }

    /// Seconds the session flight has flown this frame; None until it starts.
    pub(crate) fn flown(ui: &super::Desktop) -> Option<f32> {
        let start = ui.session_flight.as_ref()?.started?;
        Some(super::flight_seconds(super::frame_instant(), start))
    }

    #[cfg(test)]
    mod tests {
        use super::{SIM_HZ, SIM_NOW, SimClock, landing_steps};
        use crate::session_transition::{Mode, flight_seconds, frame_instant, landing};
        use std::time::{Duration, Instant};

        #[test]
        fn sixty_hertz_steps_land_a_fly_away_and_in_on_its_126th_frame() {
            assert_eq!(SIM_HZ, 60);
            assert_eq!(landing_steps(), 126);
            let base = Instant::now();
            assert_eq!(SimClock::at(base, 126) - base, Duration::from_millis(2100));
            let land = landing(Mode::FlyAwayAndIn);
            assert!(flight_seconds(SimClock::at(base, 126), base) >= land, "the landing frame is drawn landed");
            assert!(flight_seconds(SimClock::at(base, 125), base) < land, "the frame before it still flies");
        }

        #[test]
        fn frame_instant_follows_the_sim_clock_and_returns_to_the_wall_clock() {
            let base = Instant::now() + Duration::from_secs(3600);
            {
                let mut clock = SimClock::start(base);
                assert_eq!(frame_instant(), base);
                for _ in 0..6 {
                    clock.step();
                }
                assert_eq!(clock.steps(), 6);
                assert_eq!(frame_instant(), base + Duration::from_millis(100));
                assert!((clock.seconds() - 0.1).abs() < 1e-9);
            }
            assert_eq!(SIM_NOW.get(), None);
            assert!(frame_instant() < base, "the wall clock is back");
            fn failed_trial(base: Instant) -> Result<(), &'static str> {
                let _clock = SimClock::start(base);
                Err("trial failed")
            }
            assert!(failed_trial(base).is_err());
            assert_eq!(SIM_NOW.get(), None);
        }
    }
}

/// SwitchTimeline.landing for a session switch: Fly Away's live zoom lands
/// 0.08 + 0.42 s in; Fly Away and In with tab_transition_duration, 1.6 + 0.5 s.
pub(super) fn landing(mode: Mode) -> f32 {
    match mode {
        Mode::FlyAway => 0.08 + tab_transition::DURATION,
        _ => 1.6 + 0.5,
    }
}

pub(super) struct FlightFrame {
    /// The flight's scratch, shared by its layers this frame.
    scratch: FlightScratch,
    departure: Option<Departing>,
    retiring: Vec<Retiring>,
    arrival: Option<Arrival>,
    now: Instant,
    /// Surfaces this module painted before the capture.
    painted: Rc<Vec<[f32; 4]>>,
    pub(super) arrive: f32,
    flat_3d: bool,
    /// Fly Away and In: letters fly in; the live sheet shows once they land.
    scatter: bool,
    pub show_live: bool,
    /// The arriving sheet's magnification and opacity (TabDepthMotion).
    scale: f32,
    opacity: f32,
    /// Its depth blur (physical device px), applied post-zoom by `render::zoom`
    /// on Metal and `layer_blur::blur` on wgpu.
    blur: f32,
    /// The zoom centre, in world pixels, once the tab layer is placed.
    center: std::cell::Cell<Option<[f32; 2]>>,
    /// Fallback workspace when a fixture snapshot has no captured sheet.
    workspace: mod_panel::Workspace,
    /// The camera the authored world draws now; None keeps screen space.
    world: Option<WorldWall>,
    /// The 3D worlds' typing lens the flying pieces take; None on Flat 2D or
    /// with `camera.dof` off, so their shader skips the blur.
    lens: Option<FlightLens>,
}

/// The typing lens a 3D world's flight starts from.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FlightLens {
    radius: f32,
    depth_range: f32,
}

impl FlightLens {
    /// Graffitty gives transition ink a lens on 3D worlds only,
    /// with `camera.dof` allowed and a typing lens open.
    fn of(dof: bool, three_d: bool, radius: f32, depth_range: f32) -> Option<Self> {
        (dof && three_d && radius.is_finite() && radius > 0.).then_some(Self { radius, depth_range })
    }
}

/// `TransitionInk`'s lens for one flying group at its `clock`. Pieces rest
/// at `scatter::DISTANCE`, where the typing lens focuses; the departure
/// envelope opens the range and eases in a shared defocus.
fn scatter_ink_lens(lens: Option<FlightLens>, clock: Clock) -> Option<graffitty_scene_core::depth_blur::InkLens> {
    let lens = lens?;
    let phase = clock.progress().clamp(0., 1.);
    let ink = graffitty_scene_core::depth_blur::transition_lens(
        true, scatter::DISTANCE, lens.radius, lens.depth_range, FLIGHT_BLUR_LIMIT, phase, false, None,
    );
    (ink.radius > 0. || ink.minimum > 0.).then_some(ink)
}

/// TerminalEffects.blur_limit for transition ink.
const FLIGHT_BLUR_LIMIT: f32 = 24.;

/// The piece shader's lens, `(focus, radius / depth_range, limit, minimum)`:
/// the CoC is `min(limit, max(minimum, |1 - focus / depth| * y))` (`ink_coc`).
/// Zero without a lens, so the shader samples each piece once.
#[cfg_attr(not(native_metal), allow(dead_code))]
fn ink_uniform(lens: Option<graffitty_scene_core::depth_blur::InkLens>) -> [f32; 4] {
    lens.map_or([0.; 4], |l| {
        [l.focus, l.radius / l.depth_range.max(0.001), l.limit.min(graffitty_scene_core::depth_blur::INK_MAX_RADIUS), l.minimum]
    })
}

// Project the entire sheet about one centre so strips, panes and their
// translucent background keep their relative positions throughout the move.
fn live_scale(eased: f32) -> f32 {
    2_f32.powf(eased - 1.)
}

// cell_shatter moves an intact backing away from the eye by 6% of its
// shorter side. Project that displacement at the sheet depth.
fn depth_scale(phase: f32, window: [f32; 2]) -> f32 {
    let focal = scatter::Camera::new(window).focal().max(1.);
    1. / (1. + 0.06 * window[0].min(window[1]) * phase / focal)
}

fn shrink(rect: [f32; 4], pane: [f32; 4], factor: f32) -> [f32; 4] {
    let centre = [pane[0] + pane[2] * 0.5, pane[1] + pane[3] * 0.5];
    [
        centre[0] + (rect[0] - centre[0]) * factor,
        centre[1] + (rect[1] - centre[1]) * factor,
        rect[2] * factor,
        rect[3] * factor,
    ]
}

/// How the arriving sheet is shown this frame: its final layout, scaled
/// about `center` (world pixels) and faded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ArrivalZoom {
    pub ratio: f32,
    pub opacity: f32,
    pub center: Option<[f32; 2]>,
    /// Depth blur in physical device pixels on screen.
    pub blur: f32,
}

impl ArrivalZoom {
    /// Where a world point of the final layout is drawn.
    pub fn place(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [cx, cy] = self.center.unwrap_or([x, y]);
        [cx + (x - cx) * self.ratio, cy + (y - cy) * self.ratio]
    }
    fn identity(&self) -> bool {
        self.center.is_none()
            || (self.ratio == 1.
                && self.opacity >= 1.
                && !graffitty_scene_core::depth_blur::depth_blur_active(self.blur))
    }
}

const BACKGROUND: &str = "workspace-background";
/// Every `Zoomed` workspace layer: an arriving sheet with its sharp graph and
/// lifted outlines (Push/Pull tab layers zoom live, without one). They fill the world exactly as
/// the departing letters (`Flying`) do, so a retired arrival tells them apart
/// by group, never by bounds.
const ZOOMED: &str = "workspace-zoomed";

/// Whether a retired landing arrival keeps `rect` from the frame it froze.
/// `painted` lists this module's own surfaces in that frame: departing letters
/// and earlier retired layers fill the world exactly as the arrival's zoomed
/// layers do, so only the `ZOOMED` group survives a world-sized match.
/// The world-sized workspace backdrop stays live and is never frozen.
fn retired_arrival_keeps(world: [f32; 4], painted: &[[f32; 4]], kind: gpui::SnapshotKind, group: Option<&str>, rect: [f32; 4]) -> bool {
    let same = |a: [f32; 4]| (0..4).all(|i| (a[i] - rect[i]).abs() < 0.5);
    contains(world, rect, 0.)
        && (kind == gpui::SnapshotKind::Surface || !same(world))
        && (group == Some(ZOOMED) || !painted.iter().any(|p| same(*p)))
}

pub(super) fn covered_tiles(zoom: ArrivalZoom, cover: Option<[f32; 4]>, tint: [f32; 4], child: impl IntoElement) -> AnyElement {
    gpu_canvas::GpuCanvas::overlay(child, Zoomed {
        frosted_glass: Some(tint), cover, zoom,
    })
}

/// Fly Away blurs only the arriving panes: Graffitty sets `depth_blur` on its
/// panels and only fades the `graph_layer` groups (`TabTransition2D.set_progress`).
/// The arriving graph keeps the sheet's zoom and opacity without the blur.
/// Departing tabs and Push/Pull keep their graph inside the tab layer.
pub(super) fn sharp_graph_zoom(zoom: ArrivalZoom, show_live: bool, arriving: bool) -> Option<ArrivalZoom> {
    (show_live && arriving && zoom.center.is_some()).then_some(ArrivalZoom { blur: 0., ..zoom })
}

/// Session transitions draw arriving wires from their outputs toward their
/// inputs in lockstep with the graph's fade (`GraphWireLayer.set_connected`):
/// - `FlyAwayAndIn` (`landing_letters = true`): `0 -> 1` over the last 30% of arrival.
/// - `FlyAway` (`landing_letters = false`): `0 -> 1` with `depth_opacity` while zooming in.
pub(super) fn graph_connected(landing_letters: bool, arrive: f32, depth_opacity: f32) -> f32 {
    graffitty_scene_core::graph_reveal::arrival_connected(landing_letters, arrive, depth_opacity)
}

/// Fly Away and In: an interrupted arrival carries its landing velocity
/// into `retire_progress`, then fades its graph and backings back out together
/// (`TabTransition2D.advance_retirement`, `graph_layer`). Returns `(progress, graph_alpha)`.
pub(super) fn retired_flight_frame(phase: f32, elapsed: f32) -> (f32, f32) {
    if elapsed >= scatter::DEPARTURE {
        return (1., 0.);
    }
    let progress = scatter::retire_progress(phase, elapsed);
    (progress, transition_fade::graph_alpha(progress))
}

/// Whether the arriving tab's Main View border and selection glow leave its
/// layer to draw blurred beneath the sharp graph. `TabTransition2D.build` adds
/// those border panels (blurred like every panel) before the `graph_layer`
/// groups at the same `z_index`, so the graph draws over them and under panes.
/// Without a visible sharp graph the outlines stay in the layer: no extra pass.
pub(super) fn indicators_beneath_graph(sharp: Option<ArrivalZoom>, graph_empty: bool, indicators: usize) -> bool {
    sharp.is_some_and(|zoom| zoom.opacity > 0.) && !graph_empty && indicators > 0
}

/// Shows `child` through the arrival's zoom, if any.
pub(super) fn zoomed(zoom: Option<ArrivalZoom>, child: impl IntoElement) -> AnyElement {
    match zoom {
        Some(zoom) if zoom.center.is_some() => gpu_canvas::GpuCanvas::overlay(child, Zoomed {
            frosted_glass: None, cover: None, zoom,
        }),
        _ => child.into_any_element(),
    }
}

/// Fly Away and In's arriving backing sheet (pane backgrounds, cell backings,
/// Kitty images, headers, browsers and status strips) fades and scales into
/// place over the last 30% of arrival on every world (Flat 2D, Flat 3D, Bistro and
/// personal landscapes).
fn landing_sheet(show_live: bool, has_arrival: bool) -> bool {
    !show_live && has_arrival
}

fn background_arrival_zoom(
    flat_3d: bool,
    show_live: bool,
    has_arrival: bool,
    arrive: f32,
    center: [f32; 2],
) -> Option<ArrivalZoom> {
    if !landing_sheet(show_live, has_arrival) {
        return None;
    }
    sheet_zoom(flat_3d, transition_fade::arrival_progress(arrive), center)
}

/// Ports, wires, outlines and pane borders share a pivot even on interruption.
fn sheet_zoom(flat_3d: bool, progress: f32, center: [f32; 2]) -> Option<ArrivalZoom> {
    zoom_for_backing(flat_3d, backing_flight(progress), center)
}

fn zoom_for_backing(flat_3d: bool, remaining: f32, center: [f32; 2]) -> Option<ArrivalZoom> {
    (remaining < 1.).then_some(ArrivalZoom {
        ratio: if flat_3d { depth_scale(remaining, center.map(|v| v * 2.)) } else { 1. - transition_fade::BACKING_SHRINK * remaining },
        opacity: 1. - remaining,
        center: Some(center),
        blur: 0.,
    })
}

impl FlightFrame {
    /// The post-capture frame timestamp shared by all layers of this flight.
    pub(super) fn now(&self) -> Instant {
        self.now
    }

    /// Only foreground letters fly. Bring backings, headers, status strips and
    /// covered ink in together as one sheet over the last 30%.
    pub fn background_arrival(&self, center: [f32; 2]) -> Option<ArrivalZoom> {
        background_arrival_zoom(self.flat_3d, self.show_live, self.arrival.is_some(), self.arrive, center)
    }

    /// Fly Away and In's arriving backing sheet (pane backgrounds, cell
    /// backings, Kitty images, headers, browsers and status strips) fades and
    /// scales into place beneath the flying letters on every world.
    pub fn landing_sheet(&self) -> bool {
        landing_sheet(self.show_live, self.arrival.is_some())
    }

    /// Fly Away and In on an authored wall: its arriving chrome (outlines,
    /// graph, landing sheet and cell backings) re-projected as its letters
    /// are. None keeps screen space (flat worlds, Fly Away).
    pub fn arrival_wall(&self) -> Option<ArrivalWall> {
        arrival_wall_of(self.scatter, self.arrival.as_ref().and_then(|arrival| arrival.wall), self.world)
    }

    /// Fly Away and In while its outlines and graph fade in, until the
    /// letters land: the arriving tab is laid out at the landing camera.
    pub fn landing_chrome(&self) -> bool {
        self.scatter && !self.show_live
            && backing_flight(transition_fade::arrival_progress(self.arrive)) < 1.
    }

    // Letters have their own flight. Their cell fills and images belong to
    // the moving pane and must already be in place when the letters land.
    pub fn cell_backing(&self, id: u64) -> Option<AnyElement> {
        let panes = self.arrival.as_ref()?.glyphs.1.clone();
        let index = panes.iter().position(|pane| pane.id == id)?;
        Some(canvas(|_, _, _| (), move |bounds, _, w, _| {
            let pane = &panes[index];
            let origin = [f32::from(bounds.left()) - pane.grid[0], f32::from(bounds.top()) - pane.grid[1]];
            chrome::paint_cell_backing(pane, origin, w);
        }).absolute().size_full().into_any_element())
    }

    pub fn arrival_zoom(&self) -> ArrivalZoom {
        ArrivalZoom {
            ratio: if self.show_live { self.scale } else { 1. },
            opacity: if self.show_live { self.opacity } else { 1. },
            center: self.center.get(),
            blur: if self.show_live { self.blur } else { 0. },
        }
    }

    /// The arriving tab layer, laid out at its final size.
    pub fn zoom(&self, child: impl IntoElement, center: [f32; 2]) -> AnyElement {
        self.center.set(Some(center));
        zoomed(Some(self.arrival_zoom()), child)
    }

    /// The share of each arriving wire drawn from its output. Both Fly Away
    /// and Fly Away and In draw arriving wires output -> input as the graph
    /// fades in (`GraphWireLayer.set_connected`); Push/Pull tab layers stay whole.
    pub fn graph_connected(&self) -> f32 {
        let depth_opacity = if self.show_live { self.opacity } else { 0. };
        graph_connected(self.scatter && !self.show_live, self.arrive, depth_opacity)
    }

    /// The zoom for the arriving tab's graph, painted beside its tab layer at
    /// the final camera, or `None` while the graph stays inside a tab layer.
    pub fn sharp_graph(&self, arriving: bool, center: [f32; 2]) -> Option<ArrivalZoom> {
        if self.scatter && !self.show_live {
            return self.background_arrival(center).filter(|_| arriving);
        }
        sharp_graph_zoom(ArrivalZoom { center: Some(center), ..self.arrival_zoom() }, self.show_live, arriving)
    }

    /// The zoom for the arriving tab's Main View border and selection glow when
    /// they leave its layer to draw beneath the sharp graph, or `None` to keep
    /// them in the layer. `sharp` is this frame's `sharp_graph`.
    pub fn outline_zoom(&self, arriving: bool, center: [f32; 2], sharp: Option<ArrivalZoom>, graph_empty: bool, indicators: usize) -> Option<ArrivalZoom> {
        if self.scatter && !self.show_live {
            // The layer waits for the letters, so the outlines always leave it.
            return sharp.filter(|_| arriving && indicators > 0);
        }
        indicators_beneath_graph(sharp, graph_empty, indicators)
            .then(|| ArrivalZoom { center: Some(center), ..self.arrival_zoom() })
    }

    /// Every retiring layer and departing chrome beneath the arriving sheet.
    /// Applies to both Fly Away and Fly Away and In (`TabTransition2D.build`).
    pub fn backings(&self) -> Option<impl IntoElement> {
        let layers: Vec<Retiring> = self.retiring.iter().cloned()
            .chain(self.departure.clone().map(Retiring::Departure))
            .collect();
        if layers.is_empty() {
            return None;
        }
        let now = self.now;
        let painted = self.painted.clone();
        let camera = self.world;
        let flat_3d = self.flat_3d;
        Some(
            canvas(
                |_, _, _| (),
                move |bounds, _, w, cx| {
                    let origin = [f32::from(bounds.origin.x), f32::from(bounds.origin.y)];
                    for layer in &layers {
                        match layer {
                            Retiring::Departure(departing) => chrome::paint(departing, departing.progress(now), bounds, &painted, camera, w, cx),
                            Retiring::Arrival { frame: Some(frame), image, started } => {
                                let fade = arrival_fade(*started, now);
                                chrome::paint_arrival(frame, image, fade, bounds, &painted, w);
                            }
                            Retiring::Flight { arrival, phase, started } => {
                                let elapsed = flight_seconds(now, *started);
                                let (progress, alpha) = retired_flight_frame(*phase, elapsed);
                                if alpha <= 0. { continue; }
                                let Some(zoom) = sheet_zoom(flat_3d, progress, arrival.landing_center) else { continue };
                                let outlines = arrival.outlines.as_ref();
                                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                                let outlines = outlines.filter(|_| bench::LAYERS.get()[0]);
                                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                                let alpha = if bench::LAYERS.get()[1] { alpha } else { 0. };
                                let mut flat = |w: &mut Window| {
                                    if let Some(outlines) = outlines {
                                        outlines.paint(origin, zoom, w);
                                    }
                                    if alpha > 0. && !arrival.graph.is_empty() {
                                        let graph = arrival.graph.zoomed(arrival.landing_center, zoom.ratio);
                                        // An interrupted arrival retracts toward its outputs as it fades.
                                        graph::diagram::paint_wires_with_alpha(w, bounds, &graph, alpha, alpha, cx);
                                        graph::diagram::paint_sockets_with_alpha(w, bounds.origin, &graph, alpha);
                                    }
                                    chrome::paint_retiring_cells(&arrival.glyphs.1, zoom, origin, w);
                                };
                                // Its letters fly back out from its wall (Motion::bind); so does its chrome.
                                match arrival_wall_of(true, arrival.wall, camera) {
                                    Some(wall) => wall.draw(w, flat),
                                    None => flat(w),
                                }
                            }
                            Retiring::Arrival { frame: None, .. } => {}
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    pub fn paint(self, mut world: Div) -> Div {
        let workspace = self.workspace;
        let now = self.now;
        let camera = self.world;
        let lens = self.lens;
        let scratch = self.scratch;
        let depth = shared_flight_depth(
            lens.is_some(),
            !self.retiring.is_empty() || (self.arrival.is_some() && self.departure.is_some()),
        );
        let flying = |world: Div, arrival: Arrival, clock: Clock| {
            // TerminalWorld.dust_effect: fly_away_and_in arrivals split into whole
            // letters + 3D dust fragments just like departures.
            let bound = arrival.wall.zip(camera);
            let motion = Motion { scatter: arrival.scatter, side: arrival.side, settings: arrival.settings, whole: false, clock, world: bound, lens };
            world.child(Flying { depth: depth.clone(), scratch: scratch.clone(), surfaces: arrival.glyphs.surfaces(workspace), glyphs: arrival.glyphs, motion })
        };
        // Paint order breaks ties for coplanar fragments.
        for layer in &self.retiring {
            if let Retiring::Flight { arrival, phase, started } = layer {
                let elapsed = flight_seconds(now, *started);
                world = flying(world, arrival.clone(), Clock::Retire { phase: *phase, elapsed });
            }
        }
        if let Some(arrival) = self.arrival
            && self.arrive > 0.
        {
            world = flying(world, arrival, Clock::Arrival(1. - self.arrive));
        }
        let departures = self.retiring.into_iter()
            .filter_map(|layer| match layer { Retiring::Departure(d) => Some(d), _ => None })
            .chain(self.departure);
        for departure in departures {
            let leave = departure.progress(now);
            if leave >= 1. {
                continue;
            }
            let bound = departure.wall.zip(camera);
            let motion = Motion { scatter: departure.scatter, side: departure.side, settings: departure.settings, whole: departure.whole, clock: Clock::Departure(leave), world: bound, lens };
            world = world.child(Flying { depth: depth.clone(), scratch: scratch.clone(), surfaces: departure.glyphs.surfaces(workspace), glyphs: departure.glyphs, motion });
        }
        world
    }
}

/// Fly Away and In's arriving chrome on an authored world: laid out at the
/// landing camera (filling `wall.area`), seen from the camera `now` through
/// the destination wall it lands on, as its letters are (`Motion::bind`).
/// Identity, and drawn directly, once the camera has landed on that wall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ArrivalWall {
    wall: WorldWall,
    now: WorldWall,
}

/// Only Fly Away and In (`scatter`) lands chrome on a wall; a retired
/// arrival is drawn by `FlightFrame::backings` instead.
pub(super) fn arrival_wall_of(scatter: bool, wall: Option<WorldWall>, now: Option<WorldWall>) -> Option<ArrivalWall> {
    scatter.then_some(())?;
    Some(ArrivalWall { wall: wall?, now: now? })
}

impl ArrivalWall {
    /// `child` (absolute, filling the world) drawn through the wall.
    pub fn element(self, child: impl IntoElement) -> AnyElement {
        gpu_canvas::GpuCanvas::overlay(child, self)
    }

    /// `paint` drawn flat, then through the wall; nothing when it is out of view.
    fn draw(self, w: &mut Window, mut paint: impl FnMut(&mut Window)) {
        if self.wall == self.now {
            return paint(w);
        }
        let Some(warp) = chrome::SheetWarp::through(self.wall, self.now, w.content_mask().bounds, w.scale_factor()) else { return };
        chrome::through_wall(&warp, w, paint);
    }
}

impl gpu_canvas::Pass for ArrivalWall {
    fn paint(&self, _: gpu_canvas::Frame, child: &mut AnyElement, w: &mut Window, cx: &mut App) {
        self.draw(w, |w| child.paint(w, cx));
    }
}

/// Paints its child into a texture and shows it scaled and faded.
struct Zoomed {
    frosted_glass: Option<[f32; 4]>,
    cover: Option<[f32; 4]>,
    zoom: ArrivalZoom,
}

impl gpu_canvas::Pass for Zoomed {
    fn paint(&self, frame: gpu_canvas::Frame, child: &mut AnyElement, w: &mut Window, cx: &mut App) {
        let bounds = frame.bounds;
        let backing = frame.backing;
        // terminal-bench: a layer drawn through an offscreen pass (Push/Pull takes none).
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if !self.zoom.identity() {
            crate::terminal_bench::note_tab_snapshot(if self.frosted_glass.is_some() { "covered_tiles" } else { "zoomed_layer" });
        }
        // The moving pane and its siblings share the workspace origin. Only
        // the source texture crop uses window coordinates (including tabs).
        let cover = self.cover.map(|rect| rect.map(|v| v * backing)).unwrap_or([0.; 4]);
        #[cfg(native_metal)]
        if !self.zoom.identity() && !bounds.is_empty() {
            if self.frosted_glass.is_none() && self.zoom.opacity <= 0. {
                return;
            }
            frame.filter(child, w, cx, gpu_canvas::backend(|source, commands| {
                let output = render::zoom(source, commands, rect_of(bounds), self.zoom, backing, self.frosted_glass, cover)?;
                let image = crate::objc2_bridge::layer(output);
                Some(image.with_snapshot_group(if self.frosted_glass.is_some() { BACKGROUND } else { ZOOMED }))
            }));
            return;
        }
        // wgpu: the live child, drawn this frame, magnified and blurred.
        #[cfg(not(native_metal))]
        if !self.zoom.identity() && !bounds.is_empty() {
            let tile_filter = self.frosted_glass.is_some();
            if !tile_filter && self.zoom.opacity <= 0. {
                return;
            }
            let zoom = self.zoom;
            let [bx, by, bw, bh] = rect_of(bounds);
            let [cx0, cy0] = zoom.center.unwrap_or_default();
            let ratio = zoom.ratio.max(1e-3);
            // The texture region that, stretched over the bounds, magnifies
            // by `ratio` about the center (ArrivalZoom::place).
            let source_bounds = [bx * backing, by * backing, bw * backing, bh * backing];
            let region = graffitty_scene_core::depth_blur::zoom_source_region(
                [bx, by, bw, bh],
                [cx0, cy0],
                ratio,
                backing,
            );
            let output = frame.extent();
            let apply_filter = |texture: &gpui::LayerTexture, commands: &gpui_wgpu::LayerCommands| {
                let filtered = if let Some(tint) = self.frosted_glass {
                    layer_blur::frosted_glass(commands, texture, region, output, zoom.blur, backing, cover, zoom.opacity, tint)
                        .map(|layer| layer.with_snapshot_group(BACKGROUND))
                } else {
                    // Crops when the region stays on the sheet; otherwise clips it, blurred or not.
                    layer_blur::blur(commands, texture, source_bounds, region, output, zoom.blur, backing)
                        .map(|layer| layer.with_linear_light(texture.is_linear_light()).with_snapshot_group(ZOOMED))
                }?;
                Some(filtered)
            };
            w.with_element_opacity(Some(if tile_filter { 1. } else { zoom.opacity }), |w| {
                frame.filter(child, w, cx, gpu_canvas::backend(apply_filter));
            });
            return;
        }
        child.paint(w, cx);
    }
}

/// Where captured pieces are on their flight this frame (scatter_clock).
#[derive(Clone, Copy, Debug)]
enum Clock {
    /// `progress` into the departure.
    Departure(f32),
    /// The arrival's phase, 1 (far) to 0 (landed).
    Arrival(f32),
    /// An arrival interrupted at `phase`, `elapsed` seconds ago.
    Retire { phase: f32, elapsed: f32 },
}

impl Clock {
    /// A piece's flight: 0 at rest, past the eye beyond 1.
    fn flight(self, rank: f32) -> f32 {
        match self {
            Self::Departure(progress) => scatter::clock(progress, rank),
            Self::Arrival(phase) => scatter::arrival(phase, rank),
            Self::Retire { phase, elapsed } => scatter::retire_flight(phase, rank, elapsed),
        }
    }

    /// TabTransition2D.progress: the backings' shrink and retirement pose.
    fn progress(self) -> f32 {
        match self {
            Self::Departure(progress) | Self::Arrival(progress) => progress,
            Self::Retire { phase, elapsed } => scatter::retire_progress(phase, elapsed),
        }
    }

    /// scatter_travel mirrors an arrival's arc, retiring ones included.
    fn side(self, side: f32) -> f32 {
        if matches!(self, Self::Departure(_)) { side } else { -side }
    }
}

/// How captured pieces move this frame: Fly Away's letters and dust, or
/// Fly Away and In's whole letters (`whole`).
#[derive(Clone)]
struct Motion {
    scatter: Rc<RefCell<Option<Rc<Scatter>>>>,
    side: f32,
    settings: Rc<Value>,
    whole: bool,
    clock: Clock,
    /// Authored 3D worlds: the pieces' wall and the camera drawn now.
    world: Option<(WorldWall, WorldWall)>,
    lens: Option<FlightLens>,
}

impl Motion {
    fn ink_lens(&self) -> Option<graffitty_scene_core::depth_blur::InkLens> {
        scatter_ink_lens(self.lens, self.clock)
    }

    fn flight_camera(&self, mut camera: scatter::Camera) -> scatter::Camera {
        if let Some((wall, current)) = self.world {
            let pieces = world_sheet::PieceCamera { focal: camera.focal(), distance: scatter::DISTANCE, viewport: camera.window };
            camera.view = world_sheet::FlightView::new(pieces, wall.frame, wall.area, current.frame, current.area, wall.distance);
        }
        camera
    }

    #[cfg(test)]
    fn bind(&self, camera: scatter::Camera, mut vertices: Vec<scatter::Vertex>) -> Vec<scatter::Vertex> {
        if let Some(view) = self.flight_camera(camera).view {
            for vertex in &mut vertices {
                vertex.eye = view.project(view.eye(vertex.eye));
            }
        }
        vertices
    }
}

#[cfg(native_metal)]
type FlightTexture = metal::Texture;
/// A flight's depth-of-field scratch: only wgpu keeps one.
#[cfg(native_metal)]
type FlightScratch = ();
#[cfg(not(native_metal))]
type FlightScratch = Rc<wgpu_render::ScratchSlot>;
#[cfg(not(native_metal))]
type FlightTexture = gpui_wgpu::wgpu::Texture;

/// A blurred group composites its own halo. Loading another group's
/// depth would cut a sharp hole in the ink before that blur runs.
fn shared_flight_depth(blurred: bool, overlapping: bool) -> Option<Rc<FrameDepth<FlightTexture>>> {
    (overlapping && !blurred).then(|| Rc::new(FrameDepth::default()))
}

/// Each paint owns its depth attachment. Never load another viewport's depth.
struct FrameDepth<T>(RefCell<Option<([f32; 4], T)>>);

impl<T> Default for FrameDepth<T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<T: Clone> FrameDepth<T> {
    fn attachment(
        shared: Option<&Self>,
        target: [f32; 4],
        allocate: impl FnOnce() -> T,
    ) -> (T, bool) {
        let Some(shared) = shared else { return (allocate(), false) };
        let mut slot = shared.0.borrow_mut();
        if let Some((rect, texture)) = &*slot && *rect == target {
            return (texture.clone(), true);
        }
        let texture = allocate();
        *slot = Some((target, texture.clone()));
        (texture, false)
    }
}

/// Captured terminals in flight. Their foreground is drawn once; every
/// piece samples its own cut of that image.
struct Flying {
    depth: Option<Rc<FrameDepth<FlightTexture>>>,
    #[cfg_attr(native_metal, allow(dead_code))]
    scratch: FlightScratch,
    glyphs: Glyphs,
    motion: Motion,
    surfaces: Vec<AnyElement>,
}

impl IntoElement for Flying {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Flying {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.position = Position::Absolute;
        style.inset.left = px(0.).into();
        style.inset.top = px(0.).into();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        let children: Vec<_> = self.surfaces.iter_mut().map(|child| child.request_layout(w, cx)).collect();
        (w.request_layout(style, children, cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) {
        for child in &mut self.surfaces {
            child.prepaint(w, cx);
        }
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), _: &mut (), w: &mut Window, cx: &mut App) {
        {
            let backing = w.scale_factor();
            let window = w.viewport_size();
            let target = rect_of(bounds);
            let camera = scatter::Camera::new([f32::from(window.width), f32::from(window.height)]);
            let depth = self.depth.as_deref();
            #[cfg(not(native_metal))]
            let scratch = self.scratch.clone();
            let snapshot = self.glyphs.0.clone();
            let panes = self.glyphs.1.clone();
            let motion = self.motion.clone();
            let lens = motion.ink_lens();
            // Retain the tagged layer. A bare texture loses the color space
            // GPUI needs to composite translucent ink over the live pane.
            let draw = |texture: &gpui::LayerTexture, commands: &mut dyn std::any::Any, vertices: &[scatter::Vertex]| {
                #[cfg(native_metal)]
                {
                    crate::objc2_bridge::linear_layer_filter(|source, commands, linear| {
                        render::draw(source, commands, vertices, camera, target, backing, depth, lens, linear)
                            .map(crate::objc2_bridge::layer)
                    })(texture, commands)
                }
                #[cfg(not(native_metal))]
                {
                    let commands = commands.downcast_mut::<gpui_wgpu::LayerCommands>()?;
                    wgpu_render::draw(commands, texture, vertices, camera, target, backing, depth, lens, Some(&*scratch))
                }
            };
            let cached = snapshot.sheet.borrow().clone();
            if let (Some(sheet), Some(built)) = (&cached, motion.scatter.borrow().as_ref()) {
                let vertices = self::vertices(&panes, built, motion.clock, target, motion.flight_camera(camera), backing);
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                crate::terminal_bench::note_tab_snapshot("fly_sheet");
                if w.paint_cached_layer(bounds, sheet, |texture, commands| draw(texture, commands, &vertices)) {
                    note_painted(w, bounds);
                    return;
                }
            }
            let vertices = RefCell::new(Vec::new());
            let surfaces = &mut self.surfaces;
            note_painted(w, bounds);
            // The snapshot draws once; later frames only move its pieces.
            let mut pieces = |w: &mut Window| {
                let ((), ink) = w.record_glyph_ink(|w| {
                    terminal::foreground(|| surfaces.iter_mut().for_each(|surface| surface.paint(w, cx)))
                });
                let cuts = panes.iter().map(|pane| pane.cuts(&ink, backing)).collect::<Vec<_>>();
                let built = motion.scatter.borrow_mut()
                    .get_or_insert_with(|| Rc::new(Scatter::build(&panes, &cuts, motion.side, &motion.settings, motion.whole, backing)))
                    .clone();
                *vertices.borrow_mut() = self::vertices(&panes, &built, motion.clock, target, motion.flight_camera(camera), backing);
            };
            w.paint_filtered_layer(
                bounds,
                None,
                |_, w| pieces(w),
                |source, commands| {
                    let output = draw(source, commands, &vertices.borrow())?;
                    *snapshot.sheet.borrow_mut() = Some(source.clone());
                    Some(output)
                },
            );
        }
    }
}

/// A projected grid includes the visible left gutter for filtering. Restore
/// cell backgrounds for the grid it covers and always discard its live ink.
fn projected_ink_owner([x, y, w, h]: [f32; 4], grids: &[[f32; 4]]) -> Option<usize> {
    let mut best = 0.;
    let mut owner = None;
    for (index, &[gx, gy, gw, gh]) in grids.iter().enumerate() {
        let width = ((x + w).min(gx + gw) - x.max(gx)).max(0.);
        let height = ((y + h).min(gy + gh) - y.max(gy)).max(0.);
        let area = width * height;
        if area > best {
            best = area;
            owner = Some(index);
        }
    }
    owner
}

/// The departing session's chrome, cut from the last frame it drew.
///
/// TabTransition2D groups it: each pane (backing, header, focus border,
/// cell backgrounds) and each pane-strip card fades with the backing and
/// shrinks 6% about its own centre; graph wires only fade. Terminal text
/// is not here: it flies. What a part of the departing chrome is, which
/// sets its paint z-order (`Border < Wires < Pane < Sockets < Strip`) and
/// shrink behavior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChromeKind {
    /// Main View boundary (`z = -1`, fades and shrinks 6% about its centre).
    Border,
    /// A pane (terminal backing+bg+header, or browser; `z = 0`).
    Pane,
    /// A pane-strip card (`z = +2`, TabTransition2D's `workspace_chrome`).
    Strip,
}

impl ChromeKind {
    /// Metal rasterizes indicator spans behind cards and Flat 3D panes.
    /// Each captured texture can carry only one compositing mode.
    fn capture_modes(self, metal: bool, flat_3d: bool) -> &'static [Option<bool>] {
        if metal && (flat_3d || self == Self::Strip) {
            &[Some(true), Some(false)]
        } else {
            &[None]
        }
    }
}

/// One part of the departing chrome, in window logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ChromeRegion {
    pane_id: Option<u64>,
    pub kind: ChromeKind,
    /// The captured rectangle, borders and outlines included.
    pub source: [f32; 4],
    /// What it shrinks about: its pane or border. A strip follows its pane.
    pub anchor: [f32; 4],
}

impl ChromeRegion {
    fn captures_title(&self, owner: u64, whole_sheet: bool) -> bool {
        self.kind == ChromeKind::Pane && (whole_sheet || self.pane_id == Some(owner))
    }
}

/// Pane chrome reaches past the pane: borders, outlines and shadows.
const CHROME_MARGIN: f32 = 12.;

/// Regions in semantic paint order (back to front): `Border` (`z = -1`), then
/// `Pane` (`z = 0`, terminals + browsers), then `Strip` (`z = +2`).
/// Graph wires and sockets (`z = -1`) are painted directly from
/// `Departing::graph` so they fade with the sheet and never lose non-Path
/// primitives (dotted wires, pulses, sockets).
fn chrome_regions(
    panes: &[(u64, [f32; 4])],
    border: Option<[f32; 4]>,
    strips: &[(Option<u64>, [f32; 4])],
    origin: [f32; 2],
    scale: f32,
) -> Vec<ChromeRegion> {
    let margin = CHROME_MARGIN.max(12. * scale);
    let grown = |[x, y, w, h]: [f32; 4]| [x - margin, y - margin, w + 2. * margin, h + 2. * margin];
    let border = border.into_iter().map(|b| {
        let rect = [b[0] + origin[0], b[1] + origin[1], b[2], b[3]];
        ChromeRegion { pane_id: None, kind: ChromeKind::Border, source: grown(rect), anchor: rect }
    });
    let panes = panes.iter().map(|&(id, p)| {
        let rect = [p[0] + origin[0], p[1] + origin[1], p[2], p[3]];
        ChromeRegion { pane_id: Some(id), kind: ChromeKind::Pane, source: grown(rect), anchor: rect }
    });
    let mut regions: Vec<_> = border.chain(panes).collect();
    for &(owner, rect) in strips {
        let pane = regions.iter().find(|region| owner.is_some() && region.pane_id == owner);
        let anchor = pane.map_or(rect, |pane| pane.anchor);
        regions.push(ChromeRegion { pane_id: None, kind: ChromeKind::Strip, source: grown(rect), anchor });
    }
    regions
}

/// Where a region is drawn and how opaque, `progress` into the departure:
/// it fades by smoothstep(0, 0.3). Borders and panes shrink by 6% of that
/// about their own centres, and a strip with its pane.
fn chrome_frame(region: &ChromeRegion, progress: f32) -> ([f32; 4], f32) {
    let flight = transition_fade::departure_backing(progress);
    let factor = 1. - transition_fade::BACKING_SHRINK * flight;
    (shrink(region.source, region.anchor, factor), 1. - flight)
}

/// The device-pixel rectangle a window rectangle covers, clamped to the
/// layer texture: x, y, width, height.
fn device_rect(rect: [f32; 4], backing: f32, texture: [i64; 2]) -> [i64; 4] {
    let x = ((rect[0] * backing).round() as i64).clamp(0, texture[0]);
    let y = ((rect[1] * backing).round() as i64).clamp(0, texture[1]);
    let right = (((rect[0] + rect[2]) * backing).round() as i64).clamp(x, texture[0]);
    let bottom = (((rect[1] + rect[3]) * backing).round() as i64).clamp(y, texture[1]);
    [x, y, right - x, bottom - y]
}

/// `rect` snapped to the device pixels its crop covers (device_rect), back in
/// window logical pixels. A crop drawn there keeps one texel per device pixel;
/// the unsnapped rectangle shifts and blurs it by up to half a pixel per edge.
fn device_aligned(rect: [f32; 4], backing: f32, texture: [i64; 2]) -> [f32; 4] {
    let [x, y, width, height] = device_rect(rect, backing, texture);
    [x as f32 / backing, y as f32 / backing, width as f32 / backing, height as f32 / backing]
}

fn contains(outer: [f32; 4], inner: [f32; 4], margin: f32) -> bool {
    let [x, y, w, h] = inner;
    x >= outer[0] - margin && y >= outer[1] - margin
        && x + w <= outer[0] + outer[2] + margin && y + h <= outer[1] + outer[3] + margin
}

/// Which region a captured primitive belongs to, if any.
///
/// Classification searches in reverse paint order (`Strip` > `Pane` > `Border`)
/// so overlapping chrome lands in the foreground layer. Graph paths and visible
/// sockets are excluded because `Departing::graph` paints them cleanly with
/// fade-only semantics; the full-world backdrop is excluded from `Border`.
fn chrome_group(
    bounds: [f32; 4],
    path: bool,
    sockets: &[[f32; 4]],
    world: [f32; 4],
    regions: &[ChromeRegion],
) -> Option<usize> {
    if path || sockets.iter().any(|s| contains(*s, bounds, 2.)) {
        return None;
    }
    let is_backdrop = bounds[2] >= world[2] - 1. && bounds[3] >= world[3] - 1.;
    regions.iter().rposition(|region| {
        if region.kind == ChromeKind::Border && is_backdrop {
            return false;
        }
        contains(region.source, bounds, 0.)
    })
}

/// Which terminal grid `rect` belongs to if `kind` is terminal foreground
/// (`Surface` on macOS; `Sprite`/`Shape` glyphs, SVGs, cursors, underlines and
/// cell quads on wgpu). Pane backings are larger than `grid`, headers sit
/// above `grid[1]`, and browsers are absent from `grids`.
fn terminal_grid_pane(kind: gpui::SnapshotKind, rect: [f32; 4], grids: &[[f32; 4]]) -> Option<usize> {
    if !matches!(kind, gpui::SnapshotKind::Surface | gpui::SnapshotKind::Sprite | gpui::SnapshotKind::Shape) {
        return None;
    }
    grids.iter().position(|g| contains(*g, rect, 4.))
}

/// The departing session's chrome, cut from the last frame it drew.
///
/// TabTransition2D groups it, painted back-to-front in semantic order:
/// 1. Main View border (`z = -1`, fades & shrinks 6% about its centre)
/// 2. Wires, sockets and markers share the pane transform and fade (`z = -1`).
/// 3. Panes — terminals and browsers (`z = 0`, fade & shrink 6%)
/// 4. Status strips (`z = +2`, fade & shrink with the sheet when a graph is visible)
/// Terminal text is not here: it flies above the arrival layer.
mod chrome {
    use super::*;
    use gpui::SnapshotKind;

    fn same(a: [f32; 4], b: Bounds<Pixels>) -> bool {
        let b = rect_of(b);
        (0..4).all(|i| (a[i] - b[i]).abs() < 0.5)
    }

    /// Paint one pane's visible Kitty inline images (`behind` selects `z < 0`
    /// vs `z >= 0`), shrunk about the pane centre by `factor` and clipped to its grid.
    fn paint_pane_images(pane: &Pane, origin: [f32; 2], factor: f32, behind: bool, w: &mut Window) {
        let Some(layers) = pane.graphics.as_deref().filter(|layers| !layers.is_empty()) else {
            return;
        };
        let grid = shrink([pane.grid[0], pane.grid[1], pane.content[0], pane.content[1]], pane.rect, factor);
        let clip = Bounds::new(
            point(px(grid[0] + origin[0]), px(grid[1] + origin[1])),
            size(px(grid[2]), px(grid[3])),
        );
        let mut shifted = clip;
        if pane.shift_rows != 0. {
            shifted.origin.y += px(pane.shift_rows * pane.cell[1] * factor);
            shifted.size.height += (clip.bottom() - shifted.bottom()).max(px(0.));
        }
        w.with_content_mask(Some(ContentMask { bounds: clip }), |w| {
            graphics::paint(layers, behind, shifted, pane.scale * factor, None, w);
        });
    }

    pub(super) fn paint_cell_backing(pane: &Pane, origin: [f32; 2], w: &mut Window) {
        paint_scaled_backing(pane, origin, 1., w);
    }

    fn paint_scaled_backing(pane: &Pane, origin: [f32; 2], factor: f32, w: &mut Window) {
        paint_pane_images(pane, origin, factor, true, w);
        for &(rect, color) in &pane.backgrounds {
            let [x, y, width, height] = if factor == 1. { rect } else { shrink(rect, pane.rect, factor) };
            w.paint_quad(fill(
                Bounds::new(point(px(x + origin[0]), px(y + origin[1])), size(px(width), px(height))),
                color,
            ));
        }
        paint_pane_images(pane, origin, factor, false, w);
    }

    // The backing painter scales locally. Move its pivot with the sheet.
    pub(super) fn backing_origin([x, y, width, height]: [f32; 4], zoom: ArrivalZoom, origin: [f32; 2]) -> [f32; 2] {
        let pivot = [x + width * 0.5, y + height * 0.5];
        let at = zoom.place(pivot);
        std::array::from_fn(|i| origin[i] + (at[i] - pivot[i]))
    }

    pub(super) fn paint_retiring_cells(panes: &[Pane], zoom: ArrivalZoom, origin: [f32; 2], w: &mut Window) {
        w.with_element_opacity(Some(zoom.opacity), |w| {
            for pane in panes {
                let offset = backing_origin(pane.rect, zoom, origin);
                paint_scaled_backing(pane, offset, zoom.ratio, w);
            }
        });
    }

    pub fn paint(departing: &Departing, progress: f32, bounds: Bounds<Pixels>, painted: &[[f32; 4]], camera: Option<WorldWall>, w: &mut Window, cx: &mut App) {
        let flight = transition_fade::departure_backing(progress);
        if flight >= 1. {
            return;
        }
        // Authored 3D worlds: the captured chrome stays on the departing wall
        // as the camera flies on. Each kind paints flat, where it was captured,
        // and the graphics-plane pass re-projects that layer through the wall
        // (keystone included; nearer than the near plane stays empty). Its own
        // first frame captures it in place.
        let viewport = [f32::from(w.viewport_size().width), f32::from(w.viewport_size().height)];
        let resting = departing.wall.zip(camera);
        let warp = resting.and_then(|(wall, now)| SheetWarp::through(wall, now, w.content_mask().bounds, w.scale_factor()));
        let fade = 1. - flight;
        let origin = [f32::from(bounds.origin.x), f32::from(bounds.origin.y)];
        let world = rect_of(bounds);
        let center = [world[2] * 0.5, world[3] * 0.5];
        let Some(zoom) = zoom_for_backing(departing.flat_3d, flight, center) else { return };
        let factor = zoom.ratio;
        let projected;
        let graph = if !departing.graph.is_empty() && factor != 1. {
            projected = departing.graph.zoomed(center, factor);
            &projected
        } else {
            &departing.graph
        };
        let Some(frame) = departing.chrome.as_ref() else {
            // Even without a FrameSnapshot, paint departing graph layers and Kitty images cleanly.
            // Nothing is captured here, so on a wall they ride it from the first frame,
            // as the letters do.
            let mut flat = |w: &mut Window| {
                graph::diagram::paint_wires_with_alpha(w, bounds, graph, fade, fade, cx);
                graph::diagram::paint_sockets_with_alpha(w, bounds.origin, graph, fade);
                for pane in departing.glyphs.1.iter() {
                    let offset = backing_origin(pane.rect, zoom, origin);
                    w.with_element_opacity(Some(fade), |w| {
                        paint_pane_images(pane, offset, factor, true, w);
                        paint_pane_images(pane, offset, factor, false, w);
                    });
                }
            };
            match resting {
                None => flat(w),
                Some(_) => on_sheet(warp.as_ref(), viewport, w, flat),
            }
            return;
        };
        let regions = chrome_regions(
            &departing.pane_rects,
            departing.border,
            &departing.strips,
            origin,
            departing.scale,
        );
        let excluded = departing.graph.chrome_excluded_bounds(origin);
        let grids: Vec<[f32; 4]> = departing.glyphs.1.iter()
            .map(|pane| [pane.grid[0] + origin[0], pane.grid[1] + origin[1], pane.content[0], pane.content[1]])
            .collect();
        // Flat 3D moves all chrome together. Crop the visible workspace once.
        // Cropping each pane at the window edge and stretching that crop over
        // the unclipped pane changed its size on the first departing frame.
        let sheet = [ChromeRegion { pane_id: None, kind: ChromeKind::Pane, source: world, anchor: world }];
        let backing = w.scale_factor();
        // Flat 2D draws each crop where it was cut: whole device pixels, within
        // the window's texture. Anchors (shrink centres) stay exact.
        let window = w.viewport_size();
        let texture = [(f32::from(window.width) * backing).round() as i64, (f32::from(window.height) * backing).round() as i64];
        let aligned: Vec<ChromeRegion> = regions.iter()
            .map(|region| ChromeRegion { source: device_aligned(region.source, backing, texture), ..*region })
            .collect();
        let crops = if departing.flat_3d { &sheet[..] } else { &aligned[..] };
        let captures = || crops.iter().enumerate().flat_map(|(index, region)| {
            region.kind.capture_modes(cfg!(native_metal), departing.flat_3d)
                .iter().map(move |&linear| (index, region, linear))
        }).enumerate();
        let mut images = departing.images.borrow_mut();
        let first = images.is_empty();
        if first {
            images.resize(captures().count(), None);
        }
        let shared_pivot = departing.flat_3d || !graph.is_empty();
        let mut paint_kind = |kind: ChromeKind, w: &mut Window| {
            for (index, (group_index, region, linear)) in captures() {
                if region.kind != kind {
                    continue;
                }
                let (shown, opacity) = if shared_pivot {
                    (shrink(region.source, world, factor), fade)
                } else {
                    chrome_frame(region, progress)
                };
                if !first && resting.is_some() {
                    // Drawn below, through the wall, with the rest of its kind.
                    continue;
                }
                let shown = Bounds::new(point(px(shown[0]), px(shown[1])), size(px(shown[2]), px(shown[3])));
                note_painted(w, shown);
                if !first {
                    let Some(image) = images.get(index).cloned().flatten() else { continue };
                    w.paint_layer_texture(shown, opacity, image);
                    continue;
                }
                let mut filled = std::collections::BTreeSet::new();
                let mut kept = None;
                let mut crop = cropper(region.source, backing);
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                crate::terminal_bench::note_tab_snapshot("filtered_snapshot");
                w.paint_filtered_snapshot(
                    shown,
                    opacity,
                    frame,
                    |primitive, w| {
                        // Titles can overlap terminal rows, graph ports and adjacent panes.
                        // Keep every part, including the ellipsis, in its owning pane's crop.
                        if let Some(owner) = primitive.owner {
                            return region.captures_title(owner, departing.flat_3d)
                                && linear.is_none_or(|mode| primitive.linear_light == mode);
                        }
                        if matches!(primitive.group, Some(BACKGROUND | graph::STROKE_GROUP)) || painted.iter().any(|p| same(*p, primitive.bounds)) {
                            return false;
                        }
                        let rect = rect_of(primitive.bounds);
                        let group = chrome_group(rect, primitive.kind == SnapshotKind::Path, &excluded, world, &regions);
                        if group.is_none() || (!departing.flat_3d && group != Some(group_index)) {
                            return false;
                        }
                        let ink = primitive.group == Some(terminal::INK_GROUP);
                        let owner = if ink {
                            projected_ink_owner(rect, &grids)
                        } else {
                            terminal_grid_pane(primitive.kind, rect, &grids)
                        };
                        if let Some(pane) = owner {
                            if linear != Some(true) && filled.insert(pane) {
                                paint_cell_backing(&departing.glyphs.1[pane], origin, w);
                            }
                            return false;
                        }
                        !ink && linear.is_none_or(|mode| primitive.linear_light == mode)
                    },
                    |texture, commands| {
                        kept = crop(texture, commands);
                        kept.clone()
                    },
                );
                images[index] = kept;
            }
            if first || resting.is_none() {
                return;
            }
            // One layer per kind keeps the semantic z-order; one homography
            // places all of it, as the wall carries every region.
            on_sheet(warp.as_ref(), viewport, w, |w| {
                for (index, (_, region, _)) in captures() {
                    let Some(image) = images.get(index).cloned().flatten().filter(|_| region.kind == kind) else { continue };
                    let (shown, opacity) = if shared_pivot {
                        (shrink(region.source, world, factor), fade)
                    } else {
                        chrome_frame(region, progress)
                    };
                    let shown = Bounds::new(point(px(shown[0]), px(shown[1])), size(px(shown[2]), px(shown[3])));
                    w.paint_layer_texture(shown, opacity, image);
                }
            });
        };
        // Exact TabTransition2D semantic z-order: Border (z=-1) -> Wires and sockets
        // (z=-1) -> Panes (z=0) -> Strips (z=+2).
        paint_kind(ChromeKind::Border, w);
        // On a wall, the graph and background ride it too (after the first frame).
        let sheet_warp = if first || resting.is_none() { None } else { Some(warp.as_ref()) };
        let on_wall_or_flat = |w: &mut Window, paint: &mut dyn FnMut(&mut Window)| match sheet_warp {
            None => paint(w),
            Some(warp) => on_sheet(warp, viewport, w, |w| paint(w)),
        };
        // Wires retract toward their outputs as they fade (`GraphWireLayer.set_connected`).
        on_wall_or_flat(w, &mut |w| {
            graph::diagram::paint_wires_with_alpha(w, bounds, graph, fade, fade, cx);
            graph::diagram::paint_sockets_with_alpha(w, bounds.origin, graph, fade);
        });
        // The filtered background spans the workspace, so pane-sized crops
        // cannot recover it. Keep its ink intact behind the scattering text.
        let [x, y, width, height] = shrink(world, world, factor);
        let shown = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
        on_wall_or_flat(w, &mut |w| { w.paint_snapshot_group(frame, BACKGROUND, shown, fade); });
        paint_kind(ChromeKind::Pane, w);
        paint_kind(ChromeKind::Strip, w);
    }

    /// The departing wall through the camera now: window pixels as captured
    /// to window pixels with depth (world_sheet::window_warp), and the
    /// device-pixel-snapped window rectangle the wall can cover.
    pub(super) struct SheetWarp {
        pub matrix: graffitty_scene_core::glam::Mat3,
        pub visible: Bounds<Pixels>,
    }

    impl SheetWarp {
        /// None when no part of the wall is in view (`outline` is
        /// world_sheet::window_outline: the wall clipped to the frustum).
        pub(super) fn new(matrix: graffitty_scene_core::glam::Mat3, outline: &[[f32; 2]], mask: Bounds<Pixels>, backing: f32) -> Option<Self> {
            let [lo, hi] = sheet_cover(outline, backing)?;
            let cover = Bounds::from_corners(point(px(lo[0]), px(lo[1])), point(px(hi[0]), px(hi[1]))).intersect(&mask);
            (!cover.is_empty()).then_some(Self { matrix, visible: cover })
        }

        /// `wall`'s sheet, captured filling the world's area then, seen from
        /// `now` (its camera and area this frame). The world may draw into
        /// part of the window only, off its centre.
        pub(super) fn through(wall: WorldWall, now: WorldWall, mask: Bounds<Pixels>, backing: f32) -> Option<Self> {
            let sheet = world_sheet::Wall::resting(wall.frame, wall.distance, wall.area[2] / wall.area[3].max(1.));
            let matrix = world_sheet::window_warp(sheet, now.frame, wall.area, now.area)?;
            Self::new(matrix, &world_sheet::window_outline(sheet, now.frame, now.area, scatter::NEAR), mask, backing)
        }
    }

    /// The window rectangle (top-left, bottom-right) covering `outline`,
    /// grown to whole device pixels. None without an area.
    pub(super) fn sheet_cover(outline: &[[f32; 2]], backing: f32) -> Option<[[f32; 2]; 2]> {
        if outline.len() < 3 {
            return None;
        }
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for p in outline {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let lo = lo.map(|v| (v * backing).floor() / backing);
        let hi = hi.map(|v| (v * backing).ceil() / backing);
        (lo.iter().chain(&hi).all(|v| v.is_finite()) && hi[0] > lo[0] && hi[1] > lo[1]).then_some([lo, hi])
    }

    /// `paint` drawn flat, then through `warp` (the whole window is the plane);
    /// nothing at all when the wall is out of view.
    fn on_sheet(warp: Option<&SheetWarp>, viewport: [f32; 2], w: &mut Window, paint: impl FnMut(&mut Window)) {
        let Some(warp) = warp else { return };
        let plane = Bounds::new(point(px(0.), px(0.)), size(px(viewport[0]), px(viewport[1])));
        // The window frame holds one surface here, not the regions inside it.
        note_painted(w, warp.visible);
        graphics::paint_through_plane(plane, warp.visible, warp.matrix, scatter::NEAR, paint, w);
    }

    /// `paint` drawn flat over the window, then through `warp`. Unlike
    /// `on_sheet` it is not noted as painted: arriving chrome stays in a
    /// later capture, as it was before it rode a wall.
    pub(super) fn through_wall(warp: &SheetWarp, w: &mut Window, paint: impl FnMut(&mut Window)) {
        let viewport = w.viewport_size();
        let plane = Bounds::new(point(px(0.), px(0.)), viewport);
        graphics::paint_through_plane(plane, warp.visible, warp.matrix, scatter::NEAR, paint, w);
    }

    /// A landing arrival frozen as it was displayed, fading out.
    pub fn paint_arrival(frame: &gpui::FrameSnapshot, image: &RefCell<Option<gpui::LayerTexture>>, opacity: f32, bounds: Bounds<Pixels>, painted: &[[f32; 4]], w: &mut Window) {
        let world = rect_of(bounds);
        let backing = w.scale_factor();
        note_painted(w, bounds);
        if let Some(image) = image.borrow().clone() {
            w.paint_layer_texture(bounds, opacity, image);
            return;
        }
        let mut kept = None;
        let mut crop = cropper(world, backing);
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        crate::terminal_bench::note_tab_snapshot("filtered_snapshot");
        w.paint_filtered_snapshot(
            bounds,
            opacity,
            frame,
            |primitive, _| {
                let rect = rect_of(primitive.bounds);
                let keep = retired_arrival_keeps(world, painted, primitive.kind, primitive.group, rect);
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                if keep && primitive.group == Some(ZOOMED) && (0..4).all(|i| (rect[i] - world[i]).abs() < 0.5) {
                    bench::KEPT_ZOOMED.set(bench::KEPT_ZOOMED.get() + 1);
                }
                keep
            },
            |texture, commands| {
                kept = crop(texture, commands);
                kept.clone()
            },
        );
        *image.borrow_mut() = kept;
    }

    /// A filter keeping one window rectangle of the layer, as its own image.
    #[cfg(native_metal)]
    fn cropper(rect: [f32; 4], backing: f32) -> impl FnMut(&gpui::LayerTexture, &mut dyn std::any::Any) -> Option<gpui::LayerTexture> {
        // A blit changes the bounds only. Keep the source transfer function
        // when compositing the cropped background over the live world.
        crate::objc2_bridge::linear_layer_filter(move |texture, commands, _| {
            crop(texture, commands, rect, backing).map(crate::objc2_bridge::layer)
        })
    }

    /// wgpu: the layer's texture, shown only within `rect`.
    #[cfg(not(native_metal))]
    fn cropper(rect: [f32; 4], backing: f32) -> impl FnMut(&gpui::LayerTexture, &mut dyn std::any::Any) -> Option<gpui::LayerTexture> {
        move |texture, commands| {
            let commands = commands.downcast_mut::<gpui_wgpu::LayerCommands>()?;
            let size = commands.texture(texture)?.size();
            let [x, y, width, height] = device_rect(rect, backing, [size.width as i64, size.height as i64]);
            (width > 0 && height > 0).then(|| commands.crop(texture, [x as f32, y as f32, width as f32, height as f32])).flatten()
        }
    }

    /// Copy one window rectangle of the layer into its own texture.
    #[cfg(native_metal)]
    fn crop(source: &metal::TextureRef, commands: &metal::CommandBufferRef, rect: [f32; 4], backing: f32) -> Option<metal::Texture> {
        let [x, y, width, height] = device_rect(rect, backing, [source.width() as i64, source.height() as i64]);
        // An empty pass can have only the renderer's transparent 1x1 input.
        // An offscreen crop has no pixels to copy into a new texture.
        if width == 0 || height == 0 {
            return None;
        }
        let descriptor = metal::TextureDescriptor::new();
        descriptor.set_pixel_format(source.pixel_format());
        descriptor.set_width(width as u64);
        descriptor.set_height(height as u64);
        descriptor.set_storage_mode(metal::MTLStorageMode::Private);
        descriptor.set_usage(metal::MTLTextureUsage::ShaderRead | metal::MTLTextureUsage::RenderTarget);
        let texture = source.device().new_texture(&descriptor);
        let blit = commands.new_blit_command_encoder();
        blit.copy_from_texture(
            source, 0, 0, metal::MTLOrigin { x: x as u64, y: y as u64, z: 0 },
            metal::MTLSize { width: width as u64, height: height as u64, depth: 1 },
            &texture, 0, 0, metal::MTLOrigin { x: 0, y: 0, z: 0 },
        );
        blit.end_encoding();
        Some(texture)
    }
}

#[cfg(test)]
mod retired_arrival_tests {
    use super::{BACKGROUND, FrameDepth, ZOOMED, retired_arrival_keeps};
    use gpui::SnapshotKind::{Shape, Sprite, Surface};

    #[test]
    fn overlapping_blur_groups_keep_independent_depth() {
        assert!(super::shared_flight_depth(true, true).is_none());
        assert!(super::shared_flight_depth(false, true).is_some());
        assert!(super::shared_flight_depth(false, false).is_none());
        assert!(super::shared_flight_depth(true, false).is_none());
    }

    #[test]
    fn overlapping_flights_share_depth_only_within_one_viewport_and_frame() {
        let frame = FrameDepth::default();
        let rect = [0., 0., 320., 180.];
        assert_eq!(FrameDepth::attachment(Some(&frame), rect, || 1), (1, false));
        assert_eq!(FrameDepth::attachment(Some(&frame), rect, || panic!()), (1, true));
        assert_eq!(FrameDepth::attachment(Some(&frame), [2., 0., 320., 180.], || 2), (2, false));
        assert_eq!(FrameDepth::attachment(Some(&FrameDepth::default()), rect, || 3), (3, false));
        assert_eq!(FrameDepth::attachment(None, rect, || 4), (4, false));
    }

    /// The world under the tab bar, as `backings()` and `Flying` lay it out.
    const WORLD: [f32; 4] = [0., 34., 1280., 766.];

    #[test]
    fn a_landing_arrival_keeps_its_zoomed_layers_while_departing_letters_fly() {
        // Fly Away lands at 0.5 s; its letters fly for 1.5 s. Every interrupted
        // landing froze a frame where `Flying` filled the world.
        let painted = [WORLD];
        assert!(retired_arrival_keeps(WORLD, &painted, Surface, Some(ZOOMED), WORLD),
            "the arrival sheet, sharp graph and lifted outlines are world-sized ZOOMED surfaces");
        assert!(!retired_arrival_keeps(WORLD, &painted, Surface, None, WORLD),
            "the departing letters stay with their own flight");
    }

    #[test]
    fn the_retired_arrival_never_freezes_this_modules_other_surfaces() {
        let chrome = [100., 120., 400., 300.];
        let painted = [WORLD, chrome];
        assert!(!retired_arrival_keeps(WORLD, &painted, Surface, None, chrome), "departing chrome keeps flying");
        assert!(!retired_arrival_keeps(WORLD, &painted, Shape, None, WORLD), "the backdrop stays live");
        assert!(!retired_arrival_keeps(WORLD, &painted, Surface, Some(ZOOMED), [0., 0., 1280., 34.]), "the tab bar is outside the world");
        assert!(retired_arrival_keeps(WORLD, &painted, Sprite, None, [40., 60., 9., 18.]), "loose arrival primitives stay");
        assert!(retired_arrival_keeps(WORLD, &painted, Surface, Some(BACKGROUND), [200., 200., 300., 200.]), "frosted covered tiles stay");
    }
}

#[cfg(test)]
mod cut_tests {
    use super::{Flight, Mode};
    use std::time::Instant;

    fn flight(cut: bool, started: Option<Instant>) -> Flight {
        Flight {
            server: false,
            mode: Mode::FlyAway,
            scratch: Default::default(),
            departure: None,
            arrival: None,
            retiring: Vec::new(),
            side: 1.,
            capture: false,
            captured_arrivals: 0,
            painted: Vec::new(),
            requested: Instant::now(), destination: Default::default(),
            started,
            camera: None,
            cut,
            world: None,
        }
    }

    /// UI-17 / r93 #2: each window's flight owns its scratch slot. An
    /// interrupting switch inherits it, another window's flight has its
    /// own, and the slot goes with the last flight (and frame) holding it,
    /// so an idle window never frees a flying one's set.
    #[cfg(not(native_metal))]
    #[test]
    fn each_windows_flight_owns_its_scratch_until_it_ends() {
        use std::rc::Rc;
        let first = flight(false, None);
        let peer = flight(false, None);
        assert!(!Rc::ptr_eq(&first.scratch, &peer.scratch), "each window flies with its own set");
        let interrupting = super::inherited_scratch(Some(&first));
        assert!(Rc::ptr_eq(&interrupting, &first.scratch), "an interrupted flight's set carries over");
        assert!(!Rc::ptr_eq(&super::inherited_scratch(None), &first.scratch));
        let slot = Rc::downgrade(&first.scratch);
        drop(first);
        assert!(slot.upgrade().is_some(), "the interrupting flight still holds it");
        drop(interrupting);
        assert!(slot.upgrade().is_none(), "freed when the window's flight ends or is cancelled");
        assert_eq!(Rc::strong_count(&peer.scratch), 1, "the peer's set is untouched");
    }

    #[test]
    fn session_follow_waits_for_capture_and_settles_on_the_landing_frame() {
        let start = Instant::now();
        let mut f = flight(false, None);
        f.mode = Mode::FlyAwayAndIn;
        assert_eq!(f.follow_phase(start), Some((f.requested, 0.)));
        f.started = Some(start);
        let at = |ms| start + std::time::Duration::from_millis(ms);
        assert_eq!(f.follow_phase(start), Some((f.requested, 0.)));
        assert!((f.follow_phase(at(1050)).unwrap().1 - 0.5).abs() < 1e-5);
        assert_eq!(f.follow_phase(at(2100)), Some((f.requested, 1.)));
        assert!(!f.landed(at(2099)));
        for frame in 0..=6 {
            let now = at(2100) + std::time::Duration::from_secs_f32(frame as f32 / 60.);
            assert!(f.landed(now));
            assert_eq!(f.follow_phase(now), Some((f.requested, 1.)));
        }
        f.mode = Mode::None;
        assert_eq!(f.follow_phase(start), None, "no session effect, no follow");
        assert_eq!(flight(true, None).follow_phase(start), None);
    }

    #[test]
    fn fly_away_and_in_arrives_on_references_clock() {
        // SwitchTimeline.arrival_start: 2.1 - ARRIVAL = 0.567 s, then 1.533 s.
        let mut flight = flight(false, Some(Instant::now()));
        flight.mode = Mode::FlyAwayAndIn;
        assert_eq!(flight.arrive(0.56), 0.);
        assert!((flight.arrive(0.567 + 1.533 / 2.) - 0.5).abs() < 1e-3);
        assert_eq!(flight.arrive(2.1), 1.);
        flight.mode = Mode::FlyAway;
        assert!((flight.arrive(0.08 + 0.21) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn fly_away_matches_reference_live_zoom_and_shallow_backing_motion() {
        let mut switch = flight(false, Some(Instant::now()));
        switch.mode = Mode::FlyAway;
        let scale = |t| super::live_scale(super::tab_transition::smooth(switch.arrive(t)));
        assert_eq!(scale(0.08), 0.5);
        assert!((scale(0.29) - 0.5_f32.sqrt()).abs() < 1e-5);
        assert_eq!(scale(0.5), 1.);
        let far = super::depth_scale(1., [1200., 800.]);
        assert!((0.90..1.).contains(&far));
        assert!(super::depth_scale(1., [400., 800.]) > far);
    }

    #[test]
    fn the_camera_lands_with_the_switch() {
        // SwitchTimeline.landing: Fly Away 0.08 + 0.42 s, Fly Away and In 1.6 + 0.5 s.
        assert!((super::landing(Mode::FlyAway) - 0.5).abs() < 1e-6);
        assert!((super::landing(Mode::FlyAwayAndIn) - 2.1).abs() < 1e-6);
    }

    #[test]
    fn a_pane_drag_switch_holds_then_swaps_in_one_frame() {
        // Until the held session draws, the departing frame stays on screen.
        assert!(!flight(true, None).cut_over());
        // The first frame it can draw ends the switch: nothing flies away.
        assert!(flight(true, Some(Instant::now())).cut_over());
        // An ordinary switch keeps its flight.
        assert!(!flight(false, Some(Instant::now())).cut_over());
    }

    #[test]
    fn dust_fragments_match_reference_across_departure_and_arrival_clocks() {
        let cell = [11., 24.];
        let pane = super::Pane::fixture([20., 10., 600., 400.], [32., 48.], cell, [576., 350.]);
        let cells: Vec<_> = (0..40).map(|col| super::scatter::Cell::new(col, 0, 1)).collect();
        let panes = [pane];
        let cuts = vec![(cells.clone(), cells.len())];
        let built = super::Scatter::build(&panes, &cuts, 1., &serde_json::Value::Null, false, 1.);
        assert!(!built.letters.is_empty() && !built.dust.is_empty());
        let camera = super::scatter::Camera::new([960., 600.]);
        let piece = super::scatter::Piece {
            rect: [100., 100., 5., 10.],
            source: [100., 100., 5., 10.],
            rank: 0.3,
            seed_at: [12., 18.],
            sheet_uv: [0.2, 0.3],
        };
        let (a_corners, a_fade) = super::dust_corners_for_flight(&camera, &piece, super::Clock::Departure(0.4).flight(piece.rank), 1.);
        let (b_corners, b_fade) = super::scatter::dust_corners(&camera, &piece, 0.4, 1.);
        assert!((a_fade - b_fade).abs() < 1e-6);
        for (ac, bc) in a_corners.iter().zip(b_corners.iter()) {
            for i in 0..3 {
                assert!((ac[i] - bc[i]).abs() < 1e-5);
            }
        }
        // Arrival dust lands fully opaque at phase = 0 and fades out far away at phase = 1.
        let (_, landed_fade) = super::dust_corners_for_flight(&camera, &piece, super::Clock::Arrival(0.).flight(piece.rank), -1.);
        let (_, far_fade) = super::dust_corners_for_flight(&camera, &piece, super::Clock::Arrival(1.).flight(piece.rank), -1.);
        assert!((landed_fade - 1.).abs() < 1e-5);
        assert_eq!(far_fade, 0.);
    }

    #[test]
    fn dense_text_fly_ratio_matrix_and_dust_budget_match_reference() {
        use super::{Clock, Pane, Scatter, scatter, vertices};

        // 45 dense lines (> DENSE_COUNT = 1200) across [0.0, 0.1, 0.2, 1.0] fly
        // ratios.
        let cell = [10., 20.];
        let pane = Pane::fixture([20., 10., 600., 960.], [32., 48.], cell, [560., 910.]);
        let mut cells = Vec::with_capacity(45 * 55);
        for row in 0..45 {
            for col in 0..55 {
                cells.push(scatter::Cell::new(col, row, 1));
            }
        }
        let panes = [pane];
        let cuts = vec![(cells.clone(), cells.len())];
        let camera = scatter::Camera::new([640., 1000.]);
        let target = [0., 0., 640., 1000.];

        for (sparse, dense) in [(0.0_f32, 0.0_f32), (0.5, 0.1), (0.5, 0.2), (1.0, 1.0)] {
            let expected_ratio = scatter::flying_ratio(cells.len(), sparse, dense, scatter::DENSE_COUNT);
            assert!(
                (expected_ratio - dense).abs() < 1e-6,
                "dense text ({} cells) must reach configured dense ratio {dense}, got {expected_ratio}",
                cells.len(),
            );
            let settings = serde_json::json!({
                "fly_ratio_sparse": sparse,
                "fly_ratio_dense": dense,
            });
            let built = Scatter::build(&panes, &cuts, 1., &settings, false, 1.);

            assert_eq!(built.letters.is_empty(), dense == 0.0, "dense={dense}: whole-letter layer presence");
            assert_eq!(built.dust.is_empty(), dense == 1.0, "dense={dense}: dust layer presence");
            if dense < 1.0 {
                assert!(
                    built.dust.len() > 1000 && built.dust.len() <= scatter::DUST_PARTICLES,
                    "dense={dense}: dust count {} must stay in (1000, {}]",
                    built.dust.len(),
                    scatter::DUST_PARTICLES,
                );
            }
            if dense > 0.0 {
                assert!(built.letters.len() > 8, "dense={dense}: proportional whole-letter pieces");
            }
            let whole_area: f64 = built
                .letters
                .iter()
                .map(|seed| f64::from(seed.rect[2]) * f64::from(seed.rect[3]))
                .sum();
            let whole_characters = (whole_area / f64::from(cell[0] * cell[1])).round() as usize;
            let expected_characters = (cells.len() as f32 * expected_ratio).round() as usize;
            assert_eq!(
                whole_characters, expected_characters,
                "dense={dense}: whole-character coverage must match round(n * ratio)",
            );

            let at_start = vertices(&panes, &built, Clock::Departure(0.), target, camera, 1.);
            // Flat letters have only a front face until they gain depth.
            let (dust, letters) = at_start.split_at(built.dust.len() * 4);
            assert_eq!(letters.len(), built.letters.len() * 24);
            assert!(dust.iter().all(|v| (v.fade - 1.).abs() < 1e-6));
            for prism in letters.chunks_exact(24) {
                assert!(prism[..4].iter().all(|v| (v.fade - 1.).abs() < 1e-6));
                assert!(prism[4..].iter().all(|v| v.fade == 0.));
            }
            let at_end = vertices(&panes, &built, Clock::Departure(1.), target, camera, 1.);
            assert!(
                at_end.iter().all(|v| v.fade <= 1e-4),
                "dense={dense}: phase 1 leaves zero residual ink",
            );
        }
    }

    #[test]
    fn scatter_dust_splits_budget_across_panes_and_clamps_zoomed_out_cells() {
        use super::{Pane, Scatter, scatter};

        let mut cells = Vec::with_capacity(200);
        for row in 0..10 {
            for col in 0..20 {
                cells.push(scatter::Cell::new(col, row, 1));
            }
        }
        let settings = serde_json::json!({
            "dust_particles": 16000,
            "fly_ratio_sparse": 0.0,
            "fly_ratio_dense": 0.0,
        });
        let mobile = cfg!(any(target_os = "android", target_os = "ios"));
        let full_cell = [12., 24.];
        let p1 = Pane::fixture([0., 0., 400., 300.], [0., 0.], full_cell, [400., 300.]);
        let mut p2 = Pane::fixture([450., 0., 400., 300.], [450., 0.], full_cell, [400., 300.]);
        p2.id = 2;

        let one = Scatter::build(
            std::slice::from_ref(&p1),
            &[(cells.clone(), cells.len())],
            1.,
            &settings,
            false,
            1.,
        );
        let two = Scatter::build(
            &[p1, p2],
            &[(cells.clone(), cells.len()), (cells.clone(), cells.len())],
            1.,
            &settings,
            false,
            1.,
        );
        assert!(one.letters.is_empty() && two.letters.is_empty());

        let expected_for = |pane_count: usize| {
            let budget = graffitty_scene_core::scatter_motion::dust_per_pane(16000, pane_count, mobile);
            let (cols, rows) = scatter::fragment_grid(budget, cells.len(), full_cell);
            cols * rows * cells.len()
        };
        let one_per_pane = one.dust.len();
        let two_pane_0 = two.dust.iter().filter(|seed| seed.pane == 0).count();
        let two_pane_1 = two.dust.iter().filter(|seed| seed.pane == 1).count();
        assert_eq!(one_per_pane, expected_for(1));
        assert_eq!(two_pane_0, expected_for(2));
        assert_eq!(two_pane_1, expected_for(2));
        assert!(
            two_pane_0 < one_per_pane,
            "splitting across 2 panes must reduce per-pane dust fragments ({two_pane_0} vs {one_per_pane})",
        );

        // Zoomed-out Overview cells clamp dust subdivision to logical pixel dimensions (>= 1 px).
        let zoomed_out = Pane::fixture([0., 0., 100., 100.], [0., 0.], [1., 2.], [100., 100.]);
        let overview = Scatter::build(
            &[zoomed_out],
            &[(cells.clone(), cells.len())],
            1.,
            &settings,
            false,
            1.,
        );
        assert_eq!(overview.dust.len(), cells.len() * 2);
        assert!(overview.dust.len() < one_per_pane);
        assert!(
            overview.dust.iter().all(|seed| seed.rect[2] >= 1. && seed.rect[3] >= 1.),
            "zoomed-out cells must not split into sub-pixel dust fragments",
        );
    }

    #[test]
    fn joined_ink_flies_in_small_tiles_for_letters_and_dust() {
        use super::{Pane, Scatter, scatter};
        let pane = Pane::fixture([0., 0., 600., 200.], [10., 40.], [10., 20.], [580., 150.]);
        let cuts = vec![(vec![scatter::Cell { column: 0, row: 0, span: 48, rows: 5 }], 240)];
        for ratio in [0., 1.] {
            let settings = serde_json::json!({"fly_ratio_sparse":ratio,"fly_ratio_dense":ratio});
            let built = Scatter::build(std::slice::from_ref(&pane), &cuts, 1., &settings, false, 1.);
            let seeds = if ratio == 0. { &built.dust } else { &built.letters };
            assert!(seeds.len() >= 100);
            assert!(seeds.iter().all(|s| s.rect[2] <= 24. && s.rect[3] <= 24.));
            assert!(seeds.iter().any(|s| s.rank != seeds[0].rank));
            let area: f64 = seeds.iter().map(|s| f64::from(s.rect[2] * s.rect[3])).sum();
            assert!((area - 48000.).abs() < 1.);
        }
    }

    #[test]
    fn glyph_batches_keep_distinct_runs_but_share_one_release_order() {
        use super::{Pane, Scatter, glyph_layer, scatter};
        // 0: text, 1: styled, 2: cjk, 3: icons (Nerd + box), 4: emoji.
        assert_eq!(glyph_layer('a' as u32, 0, false), 0);
        assert_eq!(glyph_layer('a' as u32, 1, false), 1);
        assert_eq!(glyph_layer('한' as u32, 0, false), 2);
        assert_eq!(glyph_layer('\u{e0b0}' as u32, 0, false), 3);
        assert_eq!(glyph_layer('┼' as u32, 0, false), 3);
        assert_eq!(glyph_layer('♥' as u32, 0, false), 3); // 0x2665 Nerd priority over emoji block
        assert_eq!(glyph_layer('😀' as u32, 0, false), 4);
        assert_eq!(glyph_layer('⚠' as u32, 0, false), 3); // 0x26A0 Nerd priority
        assert_eq!(glyph_layer('#' as u32, 0, true), 4);  // FE0F variation selector -> emoji

        // Adjacent cells of different semantic layers must not coalesce into one run.
        let mut pane = Pane::fixture([0., 0., 600., 200.], [10., 40.], [10., 20.], [580., 150.]);
        pane.cell_layers.insert((0, 0), 0);
        pane.cell_layers.insert((1, 0), 1);
        pane.cell_layers.insert((2, 0), 2);
        pane.cell_layers.insert((3, 0), 3);
        pane.cell_layers.insert((4, 0), 4);
        let cells: Vec<_> = (0..5).map(|c| scatter::Cell::new(c, 0, 1)).collect();
        let built = Scatter::build(&[pane], &[(cells, 5)], 1., &serde_json::Value::Null, true, 1.);
        assert_eq!(built.letters.len(), 5);
        let mut ranks: Vec<_> = built.letters.iter().map(|seed| seed.rank).collect();
        ranks.sort_by(f32::total_cmp);
        assert_eq!(ranks, [0.1, 0.3, 0.5, 0.7, 0.9]);
    }

    #[test]
    fn interrupted_fly_away_and_in_arrival_retains_its_own_graph_snapshot() {
        use super::{Arrival, Glyphs, Retiring, graph::diagram::TransitionSnapshot, landing, scatter};
        use std::{rc::Rc, time::Duration};

        let make_arrival = |graph: TransitionSnapshot| Arrival {
            glyphs: Glyphs::default(),
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            graph: Rc::new(graph),
            landing_center: [640., 360.],
            outlines: None,
            wall: None,
        };
        let t0 = Instant::now();
        let snap_bind = TransitionSnapshot::fixture_socket([40., 60.]);
        let snap_landing = TransitionSnapshot::fixture_socket([120., 180.]);
        let mut first = flight(false, Some(t0));
        first.mode = Mode::FlyAwayAndIn;
        first.arrival = Some(make_arrival(snap_bind));
        // Updating the 2D landing graph replaces the bind snapshot cleanly.
        first.set_arrival_graph(snap_landing.clone(), [640., 360.]);

        // Interrupt at arrive = 0.85 (phase = 0.15).
        let t1 = t0 + Duration::from_secs_f32(landing(Mode::FlyAwayAndIn) - 0.15 * scatter::ARRIVAL);
        let (retiring, capture_sheet) = first.retire_into(t1);
        assert!(!capture_sheet, "live sheet is hidden while an arrival is mid-flight");
        assert_eq!(retiring.len(), 1);
        match &retiring[0] {
            Retiring::Flight { arrival, phase, started } => {
                assert!((*phase - 0.15).abs() < 1e-4, "phase {phase}");
                assert_eq!(*started, t1);
                assert_eq!(arrival.graph.socket_bounds([0., 0.]), snap_landing.socket_bounds([0., 0.]));
            }
            _ => panic!("expected Retiring::Flight"),
        }
        assert!(retiring[0].active(t1));
        assert!(!retiring[0].active(t1 + Duration::from_secs_f32(scatter::DEPARTURE + 0.01)));

        // A second interrupt before landing_chrome (phase = 0.31) preserves both layers in order,
        // keeping the bind-time graph snapshot for the second arrival.
        let snap_c = TransitionSnapshot::fixture_socket([300., 220.]);
        let t2 = t1 + Duration::from_secs_f32(0.2);
        let mut second = flight(false, Some(t2 - Duration::from_secs_f32(landing(Mode::FlyAwayAndIn) - 0.31 * scatter::ARRIVAL)));
        second.mode = Mode::FlyAwayAndIn;
        second.retiring = retiring;
        second.arrival = Some(make_arrival(snap_c.clone()));
        let (retiring, capture_sheet) = second.retire_into(t2);
        assert!(!capture_sheet);
        assert_eq!(retiring.len(), 2);
        let bounds: Vec<_> = retiring.iter().map(|layer| match layer {
            Retiring::Flight { arrival, phase, .. } => (*phase, arrival.graph.socket_bounds([0., 0.])),
            _ => panic!("expected Retiring::Flight"),
        }).collect();
        assert!((bounds[0].0 - 0.15).abs() < 1e-4);
        assert_eq!(bounds[0].1, snap_landing.socket_bounds([0., 0.]));
        assert!((bounds[1].0 - 0.31).abs() < 1e-4);
        assert_eq!(bounds[1].1, snap_c.socket_bounds([0., 0.]));

        // A third interrupt caps retiring layers at two (oldest evicted), keeping C and D.
        let snap_d = TransitionSnapshot::fixture_socket([500., 340.]);
        let t3 = t2 + Duration::from_secs_f32(0.1);
        let mut third = flight(false, Some(t3 - Duration::from_secs_f32(landing(Mode::FlyAwayAndIn) - 0.2 * scatter::ARRIVAL)));
        third.mode = Mode::FlyAwayAndIn;
        third.retiring = retiring;
        third.arrival = Some(make_arrival(snap_d.clone()));
        let (retiring, capture_sheet) = third.retire_into(t3);
        assert!(!capture_sheet);
        assert_eq!(retiring.len(), 2);
        match (&retiring[0], &retiring[1]) {
            (Retiring::Flight { arrival: older, .. }, Retiring::Flight { arrival: newer, .. }) => {
                assert_eq!(older.graph.socket_bounds([0., 0.]), snap_c.socket_bounds([0., 0.]));
                assert_eq!(newer.graph.socket_bounds([0., 0.]), snap_d.socket_bounds([0., 0.]));
            }
            _ => panic!("expected two Retiring::Flight layers"),
        }

        // Interrupting before the next session binds keeps the retiring flights intact.
        let mut unbound = flight(false, None);
        unbound.mode = Mode::FlyAwayAndIn;
        unbound.retiring = retiring;
        let (retiring, capture_sheet) = unbound.retire_into(t3 + Duration::from_secs_f32(0.05));
        assert!(capture_sheet);
        assert_eq!(retiring.len(), 2);
    }

    #[test]
    fn a_session_switch_retires_each_kind_of_interrupted_layer() {
        // Same-kind interruptions only: a tab switch frees the whole flight.
        use super::{Arrival, Departing, Glyphs, LandingOutlines, Retiring, graph::diagram::TransitionSnapshot, landing, scatter};
        use std::{rc::Rc, time::Duration};

        let make_arrival = |outlines: Option<Rc<LandingOutlines>>| Arrival {
            glyphs: Glyphs::default(),
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            graph: Rc::new(TransitionSnapshot::fixture_socket([120., 180.])),
            landing_center: [640., 360.],
            outlines,
            wall: None,
        };
        let make_departing = |started: Option<Instant>| Departing {
            flat_3d: false,
            glyphs: Glyphs::default(),
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            whole: false,
            chrome: None,
            pane_rects: Default::default(),
            border: None,
            graph: Default::default(),
            scale: 1.,
            strips: Default::default(),
            started,
            images: Default::default(),
            wall: None,
        };

        // Fly Away and In near landing: its outlines fly back out with it, a
        // departure past DEPARTURE is dropped, and an older layer still fading stays.
        let t0 = Instant::now();
        let outlines = Rc::new(LandingOutlines { border: [10., 20., 800., 500.], scale: 1., alpha: 1., glows: Vec::new() });
        let mut arriving = flight(false, Some(t0));
        arriving.mode = Mode::FlyAwayAndIn;
        arriving.departure = Some(make_departing(Some(t0)));
        arriving.arrival = Some(make_arrival(Some(outlines)));
        arriving.retiring.push(Retiring::Flight { arrival: make_arrival(None), phase: 0.2, started: t0 + Duration::from_secs_f32(1.) });
        let t1 = t0 + Duration::from_secs_f32(landing(Mode::FlyAwayAndIn) - 0.15 * scatter::ARRIVAL);
        let (retiring, capture_sheet) = arriving.retire_into(t1);
        assert!(!capture_sheet, "the arrival still hides the live sheet");
        match retiring.as_slice() {
            [Retiring::Flight { arrival: older, .. }, Retiring::Flight { arrival: newer, phase, started }] => {
                assert!(older.outlines.is_none());
                assert!(newer.outlines.is_some(), "the arriving outlines retire with their letters");
                assert!((*phase - 0.15).abs() < 1e-4, "phase {phase}");
                assert_eq!(*started, t1);
            }
            _ => panic!("expected the older and the interrupted Retiring::Flight"),
        }

        // Fly Away's live zoom: its departure keeps flying and the arrival
        // as displayed waits for the next frame's snapshot.
        let mut live_zoom = flight(false, Some(t0));
        live_zoom.departure = Some(make_departing(Some(t0)));
        let (retiring, capture_sheet) = live_zoom.retire_into(t0 + Duration::from_secs_f32(0.25));
        assert!(!capture_sheet);
        assert!(matches!(retiring.as_slice(), [Retiring::Departure(_), Retiring::Arrival { frame: None, .. }]));

        // Once nothing is still moving, nothing retires and the live sheet departs.
        let landed = flight(false, Some(t0));
        let (retiring, capture_sheet) = landed.retire_into(t0 + Duration::from_secs_f32(scatter::DEPARTURE + 0.05));
        assert!(retiring.is_empty() && capture_sheet);

        for mode in [Mode::FlyAway, Mode::FlyAwayAndIn] {
            let mut start = t0;
            let mut layers = Vec::new();
            for gap in [1, 3, 8, 20, 2] {
                let mut current = flight(false, Some(start));
                current.mode = mode;
                current.departure = Some(make_departing(Some(start)));
                if mode == Mode::FlyAwayAndIn {
                    current.arrival = Some(make_arrival(None));
                }
                current.retiring = layers;
                let departure_start = start;
                start += Duration::from_secs_f32(gap as f32 / 60.);
                let (interrupted, capture) = current.retire_into(start);
                assert!(!capture);
                match (mode, interrupted.as_slice()) {
                    (Mode::FlyAway, [Retiring::Departure(d), Retiring::Arrival { frame: None, started, .. }])
                    | (Mode::FlyAwayAndIn, [Retiring::Departure(d), Retiring::Flight { started, .. }]) => {
                        assert_eq!(d.started, Some(departure_start));
                        assert_eq!(*started, start);
                    }
                    _ => panic!("unexpected retiring layers after {gap} frames"),
                }
                layers = interrupted;
            }
            let mut final_switch = flight(false, Some(start));
            final_switch.mode = mode;
            final_switch.retiring = layers;
            let settled = start + Duration::from_secs_f32(landing(mode) + super::TRANSITION_WAIT_SECONDS + 1.);
            let (remaining, capture) = final_switch.retire_into(settled);
            assert!(remaining.is_empty() && capture);
        }
    }

    #[test]
    fn flight_clocks_and_captured_retiring_arrivals_sync_to_post_capture_timestamp() {
        use super::{Departing, Glyphs, RETIRE, Retiring, TRANSITION_WAIT_SECONDS, arrival_fade, flight_seconds};
        use std::{rc::Rc, time::Duration};

        let t_interrupt = Instant::now() + Duration::from_secs(60);
        let uncaptured = Retiring::Arrival {
            frame: None,
            image: Default::default(),
            started: t_interrupt,
        };
        // A slow frame longer than RETIRE (180 ms) before snapshot capture must not
        // expire an uncaptured arrival prematurely, while still bounding leaks.
        let t_slow = t_interrupt + Duration::from_secs_f32(RETIRE + 0.25);
        assert!(uncaptured.active(t_slow), "uncaptured arrival stays alive until its snapshot");
        assert!(
            !uncaptured.active(t_interrupt + Duration::from_secs_f32(TRANSITION_WAIT_SECONDS + 0.05)),
            "uncaptured arrival still expires after TRANSITION_WAIT_SECONDS",
        );

        let mut next = flight(false, None);
        next.departure = Some(Departing {
            flat_3d: false,
            glyphs: Glyphs::default(),
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            whole: false,
            chrome: None,
            pane_rects: Default::default(),
            border: None,
            graph: Default::default(),
            scale: 1.,
            strips: Default::default(),
            started: None,
            images: Default::default(),
            wall: None,
        });
        next.retiring.push(uncaptured);

        let t_post_capture = t_slow + Duration::from_millis(45);
        next.start_at(t_post_capture, 1u8 << 0);
        assert_eq!(next.started, Some(t_post_capture));
        assert_eq!(next.departure.as_ref().unwrap().started, Some(t_post_capture));
        assert_eq!(flight_seconds(t_post_capture, next.started.unwrap()), 0.);
        assert_eq!(next.departure.as_ref().unwrap().progress(t_post_capture), 0.);
        let Retiring::Arrival { started, .. } = next.retiring[0] else {
            panic!("expected Retiring::Arrival");
        };
        assert_eq!(started, t_post_capture);
        assert_eq!(arrival_fade(started, t_post_capture), 1.);
        let half = arrival_fade(started, t_post_capture + Duration::from_secs_f32(RETIRE * 0.5));
        assert!((half - 0.5).abs() < 1e-4, "half-retire fade {half}");
        assert_eq!(arrival_fade(started, t_post_capture + Duration::from_secs_f32(RETIRE + 1e-3)), 0.);
    }

    #[test]
    fn interrupted_chromium_departures_own_independent_chrome_slots_and_release_after_flight() {
        use super::{Departing, Glyphs, Retiring, landing, scatter};
        use graffitty_protocol::pane_id::CHROMIUM_BASE;
        use std::{rc::Rc, time::Duration};

        let make_departing = |flat_3d: bool, pane: u64, started: Instant| Departing {
            flat_3d,
            glyphs: Glyphs::default(),
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            whole: false,
            chrome: None,
            pane_rects: Rc::new(vec![(pane, [40., 60., 600., 400.])]),
            border: None,
            graph: Default::default(),
            scale: 1.,
            strips: Default::default(),
            started: Some(started),
            images: Default::default(),
            wall: None,
        };

        for flat_3d in [false, true] {
            let t0 = Instant::now();
            let first_pane = CHROMIUM_BASE + 1;
            let second_pane = CHROMIUM_BASE + 2;
            let d1 = make_departing(flat_3d, first_pane, t0);
            let weak_images_1 = Rc::downgrade(&d1.images);
            let mut f1 = flight(false, Some(t0));
            f1.departure = Some(d1);

            // Interrupt after Fly Away lands (0.5 s) while departure is still flying (< 1.5 s).
            let t1 = t0 + Duration::from_secs_f32(landing(Mode::FlyAway) + 0.1);
            let (retiring, capture_sheet) = f1.retire_into(t1);
            assert!(capture_sheet && retiring.len() == 1);

            let d2 = make_departing(flat_3d, second_pane, t1);
            let weak_images_2 = Rc::downgrade(&d2.images);
            let mut f2 = flight(false, Some(t1));
            f2.retiring = retiring;
            f2.departure = Some(d2);

            let t2 = t1 + Duration::from_secs_f32(landing(Mode::FlyAway) + 0.1);
            let (retiring, capture_sheet) = f2.retire_into(t2);
            assert!(capture_sheet);
            match retiring.as_slice() {
                [Retiring::Departure(first), Retiring::Departure(second)] => {
                    assert_eq!(first.pane_rects.as_slice(), &[(first_pane, [40., 60., 600., 400.])]);
                    assert_eq!(second.pane_rects.as_slice(), &[(second_pane, [40., 60., 600., 400.])]);
                    assert!(!Rc::ptr_eq(&first.images, &second.images), "flat_3d={flat_3d}: independent chrome buffers");
                    assert!(!Rc::ptr_eq(&first.pane_rects, &second.pane_rects));
                }
                _ => panic!("expected two independent Retiring::Departure layers for flat_3d={flat_3d}"),
            }
            assert!(retiring[0].active(t2) && retiring[1].active(t2));

            // First departure completes and releases its chrome slot while the second remains active.
            let t3 = t0 + Duration::from_secs_f32(scatter::DEPARTURE + 0.05);
            assert!(!retiring[0].active(t3) && retiring[1].active(t3));
            let mut f3 = flight(false, None);
            f3.retiring = retiring;
            let (retiring, _) = f3.retire_into(t3);
            assert_eq!(retiring.len(), 1);
            assert!(weak_images_1.upgrade().is_none(), "expired departure releases its chrome slot");
            assert!(weak_images_2.upgrade().is_some(), "active departure retains its chrome slot");

            // Second departure completes and releases its chrome slot as well.
            let t4 = t1 + Duration::from_secs_f32(scatter::DEPARTURE + 0.05);
            let mut f4 = flight(false, None);
            f4.retiring = retiring;
            let (retiring, _) = f4.retire_into(t4);
            assert!(retiring.is_empty());
            assert!(weak_images_2.upgrade().is_none(), "completed departure releases every chrome slot");
        }
    }

    /// 's mid/late arrival interruption invariants: `Clock::Retire` preserves
    /// the mirrored right-side path and displayed flight pose, and subsequent
    /// rapid switches keep the existing retirement clock (`started`) without
    /// restarting it until landing clears.
    #[test]
    fn interrupted_arrival_keeps_right_side_path_phase_and_retire_clock_across_rapid_switches() {
        use super::{Arrival, Clock, Glyphs, Retiring, graph::diagram::TransitionSnapshot, landing, scatter};
        use std::{rc::Rc, time::Duration};

        assert_eq!(Clock::Retire { phase: 0.4, elapsed: 0. }.side(1.), -1.);
        assert_eq!(Clock::Retire { phase: 0.4, elapsed: 0. }.side(-1.), 1.);

        let make_arrival = |x: f32| Arrival {
            glyphs: Glyphs::default(),
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            graph: Rc::new(TransitionSnapshot::fixture_socket([x, 120.])),
            landing_center: [640., 360.],
            outlines: None,
            wall: None,
        };

        let arrive_at = landing(Mode::FlyAwayAndIn) - scatter::ARRIVAL;
        for elapsed in [arrive_at + scatter::ARRIVAL * 0.6, scatter::DEPARTURE + 0.2] {
            let t0 = Instant::now();
            let mut f = flight(false, Some(t0));
            f.mode = Mode::FlyAwayAndIn;
            f.arrival = Some(make_arrival(40.));

            let t_int = t0 + Duration::from_secs_f32(elapsed);
            let expected_phase = 1. - (elapsed - arrive_at) / scatter::ARRIVAL;
            let (retiring, capture_sheet) = f.retire_into(t_int);
            assert!(!capture_sheet, "hidden sheet is not recaptured at elapsed={elapsed}");
            let [Retiring::Flight { phase, started, .. }] = retiring.as_slice() else {
                panic!("expected one Retiring::Flight at elapsed={elapsed}");
            };
            assert!((*phase - expected_phase).abs() < 1e-4, "phase {phase} vs {expected_phase}");
            assert_eq!(*started, t_int);
            for rank in [0.05_f32, 0.35, 0.65, 0.95] {
                let before = Clock::Arrival(*phase).flight(rank);
                let after = Clock::Retire { phase: *phase, elapsed: 0. }.flight(rank);
                assert!((before - after).abs() < 1e-5, "rank {rank}: {before} vs {after}");
            }

            // Advance 50 ms and interrupt twice more while unbound: original retirement
            // clock (`started == t_int`) survives without restarting or early eviction.
            let t_50ms = t_int + Duration::from_secs_f32(0.05);
            let mut rapid1 = flight(false, None);
            rapid1.mode = Mode::FlyAwayAndIn;
            rapid1.retiring = retiring;
            let (retiring, _) = rapid1.retire_into(t_50ms);
            let mut rapid2 = flight(false, None);
            rapid2.mode = Mode::FlyAwayAndIn;
            rapid2.retiring = retiring;
            let (retiring, _) = rapid2.retire_into(t_50ms);
            let [Retiring::Flight { started: kept_started, .. }] = retiring.as_slice() else {
                panic!("original retiring flight must survive rapid switches");
            };
            assert_eq!(*kept_started, t_int, "retirement clock must not reset");
            assert!((t_50ms.duration_since(*kept_started).as_secs_f32() - 0.05).abs() < 1e-4);

            // After landing + DEPARTURE, all retired layers expire cleanly.
            let mut settled = flight(false, Some(t_50ms));
            settled.mode = Mode::FlyAwayAndIn;
            settled.retiring = retiring;
            let t_done = t_50ms + Duration::from_secs_f32(landing(Mode::FlyAwayAndIn) + scatter::DEPARTURE);
            let (remaining, capture_after) = settled.retire_into(t_done);
            assert!(remaining.is_empty() && capture_after);
        }
    }

    #[test]
    fn empty_cuts_emit_no_dust_and_glyphs_partition_exclusively_with_parent_ranks() {
        use super::{Pane, Scatter, scatter};
        use std::collections::BTreeMap;

        let cell = [8., 16.];
        let wide_pane = Pane::fixture([0., 0., 1600., 16.], [0., 0.], cell, [1600., 16.]);
        let empty = Scatter::build(
            std::slice::from_ref(&wide_pane),
            &[(vec![], 0)],
            1.,
            &serde_json::Value::Null,
            false,
            1.,
        );
        assert!(empty.dust.is_empty() && empty.letters.is_empty());

        let wide: Vec<_> = (0..100).map(|i| scatter::Cell::new(i * 2, 0, 2)).collect();
        let all_dust = Scatter::build(
            std::slice::from_ref(&wide_pane),
            &[(wide.clone(), wide.len())],
            1.,
            &serde_json::json!({"dust_particles": 6400, "fly_ratio_sparse": 0.0, "fly_ratio_dense": 0.0}),
            false,
            1.,
        );
        assert!(all_dust.letters.is_empty());
        let per_letter = all_dust.dust.len() / 100;
        assert!(per_letter >= 4 && all_dust.dust.len() == 100 * per_letter);
        let mut cohorts = [0usize; 3];
        for (chunk, c) in all_dust.dust.chunks_exact(per_letter).zip(&wide) {
            let area: f32 = chunk.iter().map(|s| s.rect[2] * s.rect[3]).sum();
            assert!((area - 256.0).abs() < 1e-2, "wide glyph area {area}");
            let rank = chunk[0].rank;
            assert!(chunk.iter().all(|s| s.rank == rank), "fragments share parent rank");
            if rank < 0.2 {
                cohorts[0] += 1;
                assert!(c.column >= 99, "first cohort biased to occupied right half: col {}", c.column);
            } else if rank < 0.8 {
                cohorts[1] += 1;
            } else {
                cohorts[2] += 1;
            }
        }
        assert_eq!(cohorts, [20, 60, 20]);

        let kept = scatter::letters(&wide, 0.3);
        assert_eq!(kept.iter().filter(|k| **k).count(), 30);
        assert_eq!(kept, scatter::letters(&wide, 0.3));
        let hybrid = Scatter::build(
            std::slice::from_ref(&wide_pane),
            &[(wide.clone(), wide.len())],
            1.,
            &serde_json::json!({"dust_particles": 6400, "fly_ratio_sparse": 0.3, "fly_ratio_dense": 0.3}),
            false,
            1.,
        );
        assert_eq!(hybrid.dust.len(), all_dust.dust.len() - 30 * per_letter);
        let mut dust_area_by_col = BTreeMap::<i32, f32>::new();
        for s in &hybrid.dust {
            let col = ((s.rect[0] / 8.0).floor() as i32 / 2) * 2;
            *dust_area_by_col.entry(col).or_default() += s.rect[2] * s.rect[3];
        }
        for (c, is_whole) in wide.iter().zip(kept) {
            let expected = if is_whole { 0.0 } else { 256.0 };
            assert!((dust_area_by_col.get(&c.column).copied().unwrap_or(0.0) - expected).abs() < 1e-2);
        }

        let narrow_pane = Pane::fixture([0., 0., 800., 16.], [0., 0.], cell, [800., 16.]);
        let narrow: Vec<_> = (0..100).map(|i| scatter::Cell::new(i, 0, 1)).collect();
        for ratio in [0.0_f32, 0.1, 0.5, 1.0] {
            let whole = scatter::letters(&narrow, ratio);
            let whole_count = whole.iter().filter(|k| **k).count();
            assert_eq!(whole_count, (100.0 * ratio).round() as usize);
            let built = Scatter::build(
                std::slice::from_ref(&narrow_pane),
                &[(narrow.clone(), narrow.len())],
                1.,
                &serde_json::json!({"dust_particles": 800, "fly_ratio_sparse": ratio, "fly_ratio_dense": ratio}),
                false,
                1.,
            );
            let mut areas = BTreeMap::<i32, f32>::new();
            for s in &built.dust {
                let col = (s.rect[0] / 8.0).floor() as i32;
                *areas.entry(col).or_default() += s.rect[2] * s.rect[3];
            }
            for (c, is_whole) in narrow.iter().zip(whole) {
                let expected = if is_whole { 0.0 } else { 128.0 };
                assert!(
                    (areas.get(&c.column).copied().unwrap_or(0.0) - expected).abs() < 1e-2,
                    "ratio {ratio} col {}",
                    c.column,
                );
            }
            let letter_area: f32 = built.letters.iter().map(|s| s.rect[2] * s.rect[3]).sum();
            assert!((letter_area - whole_count as f32 * 128.0).abs() < 1e-2);
        }
    }
}

#[cfg(test)]
mod world_flight_tests {
    use super::{Arrival, Clock, Departing, Flight, Glyphs, Mode, Motion, WorldCameras, WorldFrame, WorldWall, scatter};
    use graffitty_scene_core::{Pose, glam::Vec3};
    use std::{rc::Rc, time::Instant};

    /// A 60° horizontal authored view at `eye`, looking down -Z.
    fn view(eye: Vec3) -> WorldFrame {
        let half = (30f32).to_radians().tan();
        WorldFrame { transform: Pose::from_translation(eye).looking_to(Vec3::NEG_Z, Vec3::Y), rect: [-half, -half, 2. * half, 2. * half] }
    }

    fn wall(eye: Vec3) -> WorldWall {
        WorldWall { frame: view(eye), distance: 4., area: [0., 0., 1600., 1000.] }
    }

    fn departing() -> Departing {
        Departing {
            flat_3d: false, glyphs: Glyphs::default(), scatter: Default::default(), side: 1.,
            settings: Rc::new(serde_json::Value::Null), whole: false, chrome: None,
            pane_rects: Default::default(), border: None, graph: Default::default(), scale: 1.,
            strips: Default::default(), started: None, images: Default::default(), wall: None,
        }
    }

    fn arrival() -> Arrival {
        Arrival {
            glyphs: Glyphs::default(), scatter: Default::default(), side: 1.,
            settings: Rc::new(serde_json::Value::Null), graph: Default::default(), landing_center: [640., 360.], outlines: None, wall: None,
        }
    }

    fn flight() -> Flight {
        Flight {
            server: false,
            mode: Mode::FlyAwayAndIn, scratch: Default::default(), departure: Some(departing()), arrival: Some(arrival()), retiring: Vec::new(),
            side: 1., capture: false, captured_arrivals: 0, painted: Vec::new(), requested: Instant::now(), destination: Default::default(), started: None,
            camera: None, cut: false, world: None,
        }
    }

    #[test]
    fn each_sheet_keeps_the_wall_it_was_first_seen_on() {
        let mut flight = flight();
        let (from, to, later) = (wall(Vec3::ZERO), wall(Vec3::new(8., 0., 0.)), wall(Vec3::new(3., 0., 0.)));
        flight.observe_world(Some(WorldCameras { drawn: from, destination: Some(to) }));
        assert_eq!(flight.departure.as_ref().unwrap().wall, Some(from), "departs from the wall on screen");
        assert_eq!(flight.arrival.as_ref().unwrap().wall, Some(to), "lands on the destination");
        // The camera flies on: neither wall moves with it.
        flight.observe_world(Some(WorldCameras { drawn: later, destination: Some(to) }));
        assert_eq!(flight.departure.as_ref().unwrap().wall, Some(from));
        assert_eq!(flight.world.unwrap().drawn, later);
        // Flat worlds and lost scenery report none: screen space again, walls kept.
        flight.observe_world(None);
        assert!(flight.world.is_none());
        assert_eq!(flight.arrival.as_ref().unwrap().wall, Some(to));
    }

    /// For the default 2.1 s `FlyAwayAndIn` session flight: departure/arrival
    /// stay world-anchored, `CameraMotion::retarget_remaining` keeps the landing
    /// deadline, arrival `fly = 1 - arrive(t)` tracks `remaining /
    /// scatter::ARRIVAL`, camera speed falls monotonically across `[0.25, 0.1,
    /// 0.025]` s remaining while the live wall stays hidden, and both camera and
    /// scatter land together at `2.1` s.
    #[test]
    fn fly_away_and_in_arrival_phase_and_world_anchors_align_with_camera_motion_landing_and_retarget() {
        use graffitty_scene_core::camera_motion::CameraMotion;
        use std::time::Duration;

        let t0 = Instant::now();
        let deadline = super::landing(Mode::FlyAwayAndIn);
        let from_wall = wall(Vec3::ZERO);
        let to_wall = wall(Vec3::new(8., 0., 0.));
        let mut motion = CameraMotion::new(from_wall.frame);
        motion.retarget(to_wall.frame, deadline, &[Vec3::new(4., 1., 3.)]);

        let mut f = flight();
        f.requested = t0;
        f.started = Some(t0);
        f.observe_world(Some(WorldCameras { drawn: from_wall, destination: Some(to_wall) }));
        assert_eq!(f.departure.as_ref().unwrap().wall, Some(from_wall));
        assert_eq!(f.arrival.as_ref().unwrap().wall, Some(to_wall));

        let mut elapsed = 0.0_f64;
        for at in [0.35_f64, 0.65_f64] {
            let frame = motion.advance_seconds(at - elapsed);
            elapsed = at;
            let current = WorldWall { frame, ..from_wall };
            f.observe_world(Some(WorldCameras { drawn: current, destination: Some(to_wall) }));
            assert!(
                frame.transform.translation.distance(from_wall.frame.transform.translation) > 0.1,
                "camera leaves the anchored source wall at {at}s"
            );
            assert_eq!(f.departure.as_ref().unwrap().wall, Some(from_wall));
            assert_eq!(f.arrival.as_ref().unwrap().wall, Some(to_wall));
            assert!(!f.landed(t0 + Duration::from_secs_f64(elapsed)));
            if at < f64::from(deadline - scatter::ARRIVAL) {
                assert_eq!(f.arrive(at as f32), 0., "arrival stays unrevealed before arrival interval");
            }
        }

        // Layout/zoom retarget_remaining must preserve the shared landing deadline.
        motion.retarget_remaining(motion.target());

        for remaining in [0.8_f64, 0.4_f64] {
            let target_t = f64::from(deadline) - remaining;
            let frame = motion.advance_seconds(target_t - elapsed);
            elapsed = target_t;
            let current = WorldWall { frame, ..from_wall };
            f.observe_world(Some(WorldCameras { drawn: current, destination: Some(to_wall) }));
            assert!(motion.moving(), "arrival runs while camera is still moving ({remaining}s left)");
            assert_eq!(f.arrival.as_ref().unwrap().wall, Some(to_wall));
            let fly = 1. - f.arrive(elapsed as f32);
            assert!(
                (fly - (remaining as f32) / scatter::ARRIVAL).abs() < 1e-4,
                "arrival fly phase follows remaining camera time ({fly} vs {})",
                (remaining as f32) / scatter::ARRIVAL
            );
        }

        let mut prev_speed = motion.velocity().length();
        for remaining in [0.25_f64, 0.1_f64, 0.025_f64] {
            let target_t = f64::from(deadline) - remaining;
            motion.advance_seconds(target_t - elapsed);
            elapsed = target_t;
            assert!(motion.moving(), "camera keeps easing during landing ({remaining}s left)");
            let speed = motion.velocity().length();
            assert!(speed < prev_speed, "camera speed falls monotonically toward rest ({prev_speed} -> {speed})");
            prev_speed = speed;
            assert!(
                !f.landed(t0 + Duration::from_secs_f64(elapsed)),
                "live destination stays hidden until the landing deadline"
            );
            let fly = 1. - f.arrive(elapsed as f32);
            assert!((fly - (remaining as f32) / scatter::ARRIVAL).abs() < 1e-4);
        }

        motion.advance_seconds(f64::from(deadline) - elapsed);
        let t_end = t0 + Duration::from_secs_f64(f64::from(deadline));
        assert!(!motion.moving(), "camera stops at the scatter landing deadline");
        assert!(f.landed(t_end), "flight finishes at its settling deadline");
        assert_eq!(f.arrive(deadline), 1., "arriving layers reach rest (fly == 0) at deadline");
        assert_eq!(f.follow_phase(t_end), Some((t0, 1.)));
    }

    #[test]
    fn preparing_holds_start_until_capture_completes_and_reanchors_retiring_arrivals() {
        let t0 = Instant::now();
        let t1 = t0 + std::time::Duration::from_millis(120);
        let mut f = flight();
        f.capture = true;
        f.retiring.push(super::Retiring::Arrival {
            frame: None,
            image: Default::default(),
            started: t0,
        });
        assert!(f.preparing(), "non-cut flight with departure prepares on frame 1");

        // Cut flights and flights without a departure do not hold a prepare frame.
        f.cut = true;
        assert!(!f.preparing());
        f.cut = false;
        let saved_departure = f.departure.take();
        assert!(!f.preparing());
        f.departure = saved_departure;

        // Frame 1 clears capture and records the captured retiring arrival slot;
        // frame 2 starts the flight and re-anchors the retiring arrival to t1.
        f.capture = false;
        f.captured_arrivals |= 1;
        assert!(!f.preparing());
        let mask = std::mem::take(&mut f.captured_arrivals);
        f.start_at(t1, mask);
        assert_eq!(f.started, Some(t1));
        assert_eq!(f.departure.as_ref().unwrap().started, Some(t1));
        assert_eq!(f.captured_arrivals, 0);
        match &f.retiring[0] {
            super::Retiring::Arrival { started, .. } => assert_eq!(*started, t1),
            _ => panic!("expected Retiring::Arrival"),
        }
    }

    #[test]
    fn arrival_ready_matches_two_frame_settle_without_mutating_destination() {
        use graffitty_scene_core::transition_arrival::{Geometry, Pane};
        let geometry = |width: f32, resizes: u64| {
            let area = [0., 0., width, 600.];
            Geometry {
                sampled_at: std::time::Instant::now(),
                full_screen: false,
                tab: 2,
                area,
                panes: vec![Pane { id: 9, rect: area, grid: [100, 30], resizes }],
            }
        };

        let mut f = flight();
        let first = || Some(geometry(800., 0));
        let resized = || Some(geometry(810., 1));
        assert!(!f.arrival_ready(|| None));
        assert!(!f.arrival_ready(first));
        assert!(!f.arrival_ready(first), "read-only check must not advance destination");

        assert!(!f.destination.observe(Some(geometry(800., 0))));
        assert!(!f.arrival_ready(|| None));
        assert!(!f.arrival_ready(resized));
        assert!(f.arrival_ready(first));
        assert!(f.arrival_ready(first), "mismatched probes must not clear prior sample");

        // Non-FlyAwayAndIn, cut, and already-started flights do not wait on arrival geometry.
        f.mode = Mode::FlyAway;
        assert!(f.arrival_ready(|| unreachable!("no pane scan")));
        f.mode = Mode::FlyAwayAndIn;
        f.cut = true;
        assert!(f.arrival_ready(|| unreachable!("no pane scan")));
        f.cut = false;
        f.started = Some(Instant::now());
        assert!(f.arrival_ready(|| unreachable!("no pane scan")));
    }

    #[test]
    fn pending_action_handles_cut_timeout_and_empty_destination() {
        use super::PendingFlightAction;
        let t0 = Instant::now();
        let before_timeout = t0 + std::time::Duration::from_secs(1);
        let after_timeout = t0 + std::time::Duration::from_millis(2100);

        let mut f = flight();
        f.requested = t0;
        assert!(!f.is_cut());
        assert_eq!(f.mode(), Mode::FlyAwayAndIn);

        // Normal flight waits on preparing and unsettled arrival, then starts.
        assert_eq!(f.pending_action(true, true, true, false, before_timeout), PendingFlightAction::Wait);
        assert_eq!(f.pending_action(false, true, false, false, before_timeout), PendingFlightAction::Wait);
        assert_eq!(f.pending_action(false, true, true, false, before_timeout), PendingFlightAction::Start);

        // Bind or settle wait past TRANSITION_WAIT_SECONDS cancels and schedules a redraw.
        assert_eq!(f.pending_action(false, false, true, false, before_timeout), PendingFlightAction::Wait);
        assert_eq!(f.pending_action(false, false, true, false, after_timeout), PendingFlightAction::CancelAndRedraw);
        assert_eq!(f.pending_action(false, true, false, false, after_timeout), PendingFlightAction::CancelAndRedraw);

        // Empty destination cancels immediately, even on the capture/preparing frame.
        assert_eq!(f.pending_action(true, false, false, true, t0), PendingFlightAction::CancelAndRedraw);
        assert_eq!(f.pending_action(false, false, false, true, before_timeout), PendingFlightAction::CancelAndRedraw);

        // Cut flight holds while unbound, then cuts over without starting a FlyAwayAndIn arrival.
        f.cut = true;
        assert!(f.is_cut());
        assert_eq!(f.pending_action(false, false, true, false, before_timeout), PendingFlightAction::Wait);
        assert_eq!(f.pending_action(false, true, true, false, before_timeout), PendingFlightAction::CutOver);
        f.started = Some(before_timeout);
        assert!(f.cut_over());

        // An already-started flight is never cancelled by empty_destination.
        f.cut = false;
        assert_eq!(f.pending_action(false, false, false, true, after_timeout), PendingFlightAction::Wait);
    }

    #[test]
    fn pulling_the_camera_back_keeps_the_sheet_axes_and_both_piece_scales() {
        use super::{Pane, Scatter, Seed, vertices};
        let origin = wall(Vec3::ZERO);
        let panes = [Pane::fixture(origin.area, [0., 0.], [12., 24.], [1600., 1000.])];
        let seed = || Seed { rect: [794., 488., 12., 24.], pane: 0, rank: 0.25, seed_at: [4., 3.] };
        let pieces = Scatter { letters: vec![seed()], dust: vec![seed()], side: 1. };
        let sample = |back: f32| {
            let clock = Clock::Departure(0.48);
            let motion = Motion {
                scatter: Default::default(), side: 1., settings: Rc::new(serde_json::Value::Null),
                whole: false, clock, world: Some((origin, wall(Vec3::Z * back))), lens: None,
            };
            let camera = motion.flight_camera(scatter::Camera::new([1600., 1000.]));
            assert!(camera.view.is_some());
            let point = |x, y| Vec3::from(camera.eye_space([x, y]));
            let corner = point(0., 0.);
            let axes = [point(1600., 0.) - corner, point(0., 1000.) - corner];
            let mesh = vertices(&panes, &pieces, clock, origin.area, camera, 1.);
            assert_eq!(mesh.len(), 28);
            // group_travel_du/dv are sheet axes. The shader moves the
            // centre in eye depths, but the spinning edges stay rigid.
            let edges = [(0, 1), (0, 3), (4, 5), (4, 7)].map(|(a, b)| {
                Vec3::from(mesh[b].eye) - Vec3::from(mesh[a].eye)
            });
            let depth = origin.distance + back;
            for shape in [&mesh[..4], &mesh[4..]] {
                let z = shape.iter().map(|v| v.eye[2]).sum::<f32>() / shape.len() as f32;
                assert!((z / depth + 1. - 1.5 * clock.flight(0.25)).abs() < 1e-5);
            }
            (axes, edges)
        };
        let (axes, edges) = sample(0.);
        let (far_axes, far_edges) = sample(100.);
        for (near, far) in axes.into_iter().zip(far_axes).chain(edges.into_iter().zip(far_edges)) {
            assert!(near.length() > 0.001);
            assert!(near.abs_diff_eq(far, 2e-5), "{near:?} vs {far:?}");
        }
    }

    #[test]
    fn angled_flight_closes_each_release_group_toward_the_moving_eye() {
        use super::{Pane, Scatter, Seed, vertices};
        let panes = [Pane::fixture([0., 0., 1600., 1000.], [0., 0.], [12., 24.], [1600., 1000.])];
        let camera = scatter::Camera::new([1600., 1000.]);
        let origin = wall(Vec3::ZERO);
        let mut current = wall(Vec3::new(1.5, 0., 1.));
        current.frame.transform = current.frame.transform.looking_to(Vec3::new(-0.6, 0., -1.), Vec3::Y);
        let centre = Vec3::new(0., 0., -4.);
        let depth = -(current.frame.transform.rotation.inverse() * (centre - current.frame.transform.translation)).z;
        for rank in [0.1, 0.5, 0.9] {
            let seed = || Seed { rect: [794., 488., 12., 24.], pane: 0, rank, seed_at: [4., 3.] };
            let pieces = Scatter { letters: vec![seed()], dust: vec![seed()], side: 1. };
            for clock in [Clock::Departure(0.48), Clock::Arrival(0.35)] {
                let motion = Motion {
                    scatter: Default::default(), side: 1., settings: Rc::new(serde_json::Value::Null),
                    whole: false, clock, world: Some((origin, current)), lens: None,
                };
                let mesh = vertices(&panes, &pieces, clock, origin.area, motion.flight_camera(camera), 1.);
                assert_eq!(mesh.len(), 28);
                // Wind and spin can shift individual corners. The centroid travels
                // 1.5 eye depths along the current view axis per unit flight.
                let expected = -depth * (1. - 1.5 * clock.flight(rank));
                for shape in [&mesh[..4], &mesh[4..]] {
                    let z = shape.iter().map(|v| v.eye[2]).sum::<f32>() / shape.len() as f32;
                    assert!((z - expected).abs() < 1e-4, "{clock:?} rank={rank} z={z} expected={expected}");
                }
            }
        }
    }

    #[test]
    fn bound_pieces_stay_on_their_wall_as_the_camera_passes() {
        let camera = scatter::Camera::new([1600., 1000.]);
        let centre = scatter::Vertex { eye: camera.eye_space([800., 500.]), ..Default::default() };
        let motion = |world| Motion { scatter: Default::default(), side: 1., settings: Rc::new(serde_json::Value::Null), whole: false, clock: Clock::Departure(0.), world, lens: None };
        // Screen space: unchanged.
        assert_eq!(motion(None).bind(camera, vec![centre]), vec![centre]);
        // Still at its wall's camera: unchanged.
        let at_rest = motion(Some((wall(Vec3::ZERO), wall(Vec3::ZERO)))).bind(camera, vec![centre]);
        let shown = camera.project(at_rest[0].eye).unwrap();
        assert!((shown[0] - 800.).abs() < 0.01 && (shown[1] - 500.).abs() < 0.01, "{shown:?}");
        // The camera moved right: the piece shows left, by the wall's own scale.
        let moved = motion(Some((wall(Vec3::ZERO), wall(Vec3::new(0.5, 0., 0.))))).bind(camera, vec![centre]);
        let shown = camera.project(moved[0].eye).unwrap();
        let shift = 0.5 / (2. * 4. * (30f32).to_radians().tan()) * 1600.;
        assert!((shown[0] - (800. - shift)).abs() < 0.05 && (shown[1] - 500.).abs() < 0.05, "{shown:?}");
        // The camera passed it: behind the eye, for the GPU to clip.
        let passed = motion(Some((wall(Vec3::ZERO), wall(Vec3::new(0., 0., -6.))))).bind(camera, vec![centre]);
        assert!(camera.project(passed[0].eye).is_none());
    }

    #[test]
    fn departing_wires_and_letters_share_the_wall_when_the_world_fills_part_of_the_window() {
        use super::chrome::SheetWarp;
        use gpui::{Bounds, point, px, size};
        // The scenery draws below a tab bar and beside a sidebar only.
        let area = [240., 90., 1200., 800.];
        let on = |eye| WorldWall { area, ..wall(eye) };
        let camera = scatter::Camera::new([1600., 1000.]);
        let mask = Bounds::new(point(px(0.), px(0.)), size(px(1600.), px(1000.)));
        let motion = |world| Motion { scatter: Default::default(), side: 1., settings: Rc::new(serde_json::Value::Null), whole: false, clock: Clock::Departure(0.), world, lens: None };
        let warped = |warp: &SheetWarp, [x, y]: [f32; 2]| {
            let q = warp.matrix * Vec3::new(x, y, 1.);
            [q.x / q.z, q.y / q.z]
        };
        let letter = |p: [f32; 2], now: WorldWall| {
            let piece = scatter::Vertex { eye: camera.eye_space(p), ..Default::default() };
            camera.project(motion(Some((on(Vec3::ZERO), now))).bind(camera, vec![piece])[0].eye).unwrap()
        };
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.05 && (a[1] - b[1]).abs() < 0.05;
        // Wire points: inside the area, at its centre, and past its edge (on the wall's plane).
        let points = [[300., 120.], [840., 490.], [1400., 850.], [100., 40.]];
        let still = SheetWarp::through(on(Vec3::ZERO), on(Vec3::ZERO), mask, 2.).unwrap();
        for p in points {
            assert!(close(warped(&still, p), p) && close(letter(p, on(Vec3::ZERO)), p), "at rest {p:?} stays");
        }
        for now in [on(Vec3::new(0.5, 0., 0.)), on(Vec3::new(0.3, -0.2, -1.5))] {
            let warp = SheetWarp::through(on(Vec3::ZERO), now, mask, 2.).unwrap();
            for p in points {
                let (wire, text) = (warped(&warp, p), letter(p, now));
                assert!(close(wire, text), "{p:?}: wire {wire:?} vs letter {text:?}");
            }
        }
        // Taking the window for the world's area would drift off the scenery.
        let window = |eye| WorldWall { area: [0., 0., 1600., 1000.], ..wall(eye) };
        let wrong = SheetWarp::through(window(Vec3::ZERO), window(Vec3::new(0.5, 0., 0.)), mask, 2.).unwrap();
        let right = SheetWarp::through(on(Vec3::ZERO), on(Vec3::new(0.5, 0., 0.)), mask, 2.).unwrap();
        let [a, b] = [warped(&wrong, [840., 490.]), warped(&right, [840., 490.])];
        assert!((a[0] - b[0]).abs() > 10., "{a:?} vs {b:?}");
    }

    #[test]
    fn letters_and_chrome_cut_at_the_same_near_plane_as_a_wall_passes_the_eye() {
        use super::chrome::SheetWarp;
        use gpui::{Bounds, point, px, size};
        let camera = scatter::Camera::new([1600., 1000.]);
        let mask = Bounds::new(point(px(0.), px(0.)), size(px(1600.), px(1000.)));
        let motion = |world| Motion { scatter: Default::default(), side: 1., settings: Rc::new(serde_json::Value::Null), whole: false, clock: Clock::Departure(0.), world, lens: None };
        let centre = [800., 500.];
        let piece = scatter::Vertex { eye: camera.eye_space(centre), ..Default::default() };
        // The wall stands 4 world units away, the flight camera's sheet 10.
        // `depth`: world units left between the eye and the wall's centre.
        for (depth, shows) in [(0.03, false), (0.08, true)] {
            let now = wall(Vec3::new(0., 0., -(4. - depth)));
            let letter = camera.project(motion(Some((wall(Vec3::ZERO), now))).bind(camera, vec![piece])[0].eye);
            let warp = SheetWarp::through(wall(Vec3::ZERO), now, mask, 2.);
            let chrome = warp.as_ref().and_then(|warp| graffitty_scene_core::world_sheet::sheet_point(warp.matrix, centre, scatter::NEAR));
            assert_eq!((letter.is_some(), chrome.is_some()), (shows, shows), "{depth} world units ahead");
        }
    }

    #[test]
    fn an_arrival_lands_on_the_live_canvas_after_the_follow_changed() {
        let camera = scatter::Camera::new([1600., 1000.]);
        let motion = |world| Motion { scatter: Default::default(), side: 1., settings: Rc::new(serde_json::Value::Null), whole: false, clock: Clock::Arrival(0.), world, lens: None };
        let mut landing = flight();
        let (from, to) = (wall(Vec3::ZERO), wall(Vec3::new(8., 0., 0.)));
        // A fit or dock moved the landing camera mid-flight: the same view, followed.
        let followed = WorldWall { area: [240., 0., 1360., 1000.], ..wall(Vec3::new(8.3, 0.1, 0.6)) };
        landing.observe_world(Some(WorldCameras { drawn: from, destination: Some(to) }));
        landing.observe_world(Some(WorldCameras { drawn: wall(Vec3::new(5., 0., 0.)), destination: Some(followed) }));
        assert_eq!(landing.arrival.as_ref().unwrap().wall, Some(followed));
        // Landed: no destination any more; the arrival keeps the wall it landed on.
        landing.observe_world(Some(WorldCameras { drawn: followed, destination: None }));
        let landed = landing.arrival.as_ref().unwrap().wall.unwrap();
        assert_eq!(landed, followed);
        // Handoff: the letters stand exactly on the live panes.
        for p in [[800., 500.], [300., 120.], [1500., 900.]] {
            let piece = scatter::Vertex { eye: camera.eye_space(p), ..Default::default() };
            let shown = camera.project(motion(Some((landed, followed))).bind(camera, vec![piece])[0].eye).unwrap();
            assert!((shown[0] - p[0]).abs() < 0.05 && (shown[1] - p[1]).abs() < 0.05, "{p:?} -> {shown:?}");
        }
        // Nothing travels at all: the arrival takes the camera drawn, once.
        let mut still = flight();
        still.observe_world(Some(WorldCameras { drawn: from, destination: None }));
        still.observe_world(Some(WorldCameras { drawn: wall(Vec3::new(0.2, 0., 0.)), destination: None }));
        assert_eq!(still.arrival.as_ref().unwrap().wall, Some(from));
    }

    #[test]
    fn an_interrupted_flight_keeps_each_departure_on_its_own_wall() {
        let mut flight = flight();
        flight.departure.as_mut().unwrap().started = Some(Instant::now());
        let (from, later) = (wall(Vec3::ZERO), wall(Vec3::new(2., 0., 0.)));
        flight.observe_world(Some(WorldCameras { drawn: from, destination: Some(wall(Vec3::new(8., 0., 0.))) }));
        flight.observe_world(Some(WorldCameras { drawn: later, destination: None }));
        // Interrupted mid-air: the departure keeps flying on its first wall,
        // seen from the same continuous camera, so nothing jumps.
        let (retiring, _) = flight.retire_into(Instant::now());
        let walls: Vec<_> = retiring.iter().filter_map(|layer| match layer {
            super::Retiring::Departure(d) => Some(d.wall),
            _ => None,
        }).collect();
        assert_eq!(walls, vec![Some(from)]);
    }

    #[test]
    fn flat_departure_retains_screen_geometry_and_wind_axes_across_destination_zooms() {
        use super::{Pane, Scatter, Seed, chrome_frame, chrome_regions, vertices};
        let mut flat = flight();
        let mut authored = flight();
        let start = Instant::now();
        flat.start_at(start, 0);
        authored.start_at(start, 0);
        let base_wall = wall(Vec3::ZERO);
        authored.observe_world(Some(WorldCameras { drawn: base_wall, destination: None }));
        assert_eq!(authored.departure.as_ref().unwrap().wall, Some(base_wall));

        let target = [0., 40., 1600., 960.];
        let camera = scatter::Camera::new([1600., 1000.]);
        let panes = [Pane::fixture([20., 10., 1200., 700.], [32., 48.], [12., 24.], [1168., 640.])];
        let make_pieces = |side: f32| Scatter {
            letters: vec![
                Seed { rect: [180., 140., 12., 24.], pane: 0, rank: 0.15, seed_at: [2., 3.] },
                Seed { rect: [794., 488., 12., 24.], pane: 0, rank: 0.55, seed_at: [5., 7.] },
            ],
            dust: vec![
                Seed { rect: [420., 300., 12., 24.], pane: 0, rank: 0.35, seed_at: [1., 4.] },
            ],
            side,
        };
        let regions = chrome_regions(&[(1, [20., 10., 1200., 700.])], None, &[], [0., 40.], 1.);
        let make_motion = |clock, world| Motion {
            scatter: Default::default(),
            side: 1.,
            settings: Rc::new(serde_json::Value::Null),
            whole: false,
            clock,
            world,
            lens: None,
        };

        for clock in [Clock::Departure(0.0), Clock::Departure(0.45), Clock::Departure(0.5)] {
            let right_wind = make_pieces(1.);
            let neutral_wind = make_pieces(0.);
            let left_wind = make_pieces(-1.);
            let baseline = vertices(&panes, &right_wind, clock, target, camera, 1.);
            let baseline_chrome = chrome_frame(&regions[0], clock.progress());
            let mut prev_authored: Option<Vec<scatter::Vertex>> = None;

            for zoom in [0.3_f32, 0.55, 0.6, 1.0, 2.0] {
                // Flat 2D/3D worlds observe None even as the destination camera zooms;
                // derive Motion.world from Flight state just like FlightFrame::paint.
                flat.observe_world(None);
                assert!(flat.world.is_none());
                let flat_bound = flat.departure.as_ref().unwrap().wall.zip(flat.world.map(|c| c.drawn));
                assert!(flat_bound.is_none());
                let flat_motion = make_motion(clock, flat_bound);
                let flat_cam = flat_motion.flight_camera(camera);
                assert!(flat_cam.view.is_none(), "flat flight stays in screen space");
                let again = vertices(&panes, &right_wind, clock, target, flat_cam, 1.);
                assert_eq!(again, baseline);
                assert_eq!(flat_motion.bind(camera, again), baseline);
                assert_eq!(chrome_frame(&regions[0], clock.progress()), baseline_chrome);

                // Contrast with an authored world-bound flight whose lens scales by 1 / zoom.
                let mut zoomed_current = base_wall;
                zoomed_current.frame.rect = zoomed_current.frame.rect.map(|v| v / zoom);
                authored.observe_world(Some(WorldCameras { drawn: zoomed_current, destination: None }));
                let authored_bound = authored.departure.as_ref().unwrap().wall.zip(authored.world.map(|c| c.drawn));
                assert_eq!(authored_bound, Some((base_wall, zoomed_current)));
                let authored_motion = make_motion(clock, authored_bound);
                let authored_cam = authored_motion.flight_camera(camera);
                assert!(authored_cam.view.is_some(), "authored flight binds a 3D FlightView");
                let world_verts = vertices(&panes, &right_wind, clock, target, authored_cam, 1.);
                if let Some(prev) = &prev_authored {
                    assert_ne!(&world_verts, prev, "world-bound flight must respond to destination zoom={zoom}");
                }
                prev_authored = Some(world_verts);
            }

            let mirrored = vertices(&panes, &left_wind, clock, target, camera, 1.);
            if matches!(clock, Clock::Departure(p) if p > 0.) {
                let neutral = vertices(&panes, &neutral_wind, clock, target, camera, 1.);
                let avg = |verts: &[scatter::Vertex], axis: usize| {
                    verts.iter().map(|v| v.eye[axis]).sum::<f32>() / verts.len() as f32
                };
                let dx_pos = avg(&baseline, 0) - avg(&neutral, 0);
                let dx_neg = avg(&mirrored, 0) - avg(&neutral, 0);
                assert!(
                    dx_pos.abs() > 1e-4 && dx_pos * dx_neg < 0.,
                    "opposing wind sides must displace horizontally in opposite directions: dx_pos={dx_pos}, dx_neg={dx_neg}"
                );
                assert!(
                    (dx_pos + dx_neg).abs() < 1e-4,
                    "opposing horizontal wind must be symmetric around neutral flight: dx_pos={dx_pos}, dx_neg={dx_neg}"
                );
                assert!(
                    (avg(&baseline, 1) - avg(&mirrored, 1)).abs() < 1e-5,
                    "horizontal wind must not distort the vertical centroid"
                );
                for (r, (n, l)) in baseline.iter().zip(neutral.iter().zip(mirrored.iter())) {
                    assert!((r.eye[1] - l.eye[1]).abs() < 1e-5, "vertical axis distorted: {} vs {}", r.eye[1], l.eye[1]);
                    assert!((r.eye[2] - l.eye[2]).abs() < 1e-5, "depth axis distorted: {} vs {}", r.eye[2], l.eye[2]);
                    assert!(
                        ((r.eye[0] - n.eye[0]) + (l.eye[0] - n.eye[0])).abs() < 1e-4,
                        "horizontal displacement asymmetric around neutral: r={}, n={}, l={}",
                        r.eye[0], n.eye[0], l.eye[0]
                    );
                }
            } else {
                assert_eq!(baseline, mirrored, "at rest (progress=0) wind side has not displaced pieces");
            }
        }
    }
}

#[cfg(test)]
mod chrome_tests {
    use super::{ArrivalZoom, ChromeKind, chrome_frame, chrome_group, chrome_regions, device_aligned, device_rect, graph_connected, indicators_beneath_graph, retired_flight_frame, background_arrival_zoom, sharp_graph_zoom, terminal_grid_pane};
    use gpui::SnapshotKind;

    #[test]
    fn projected_ink_with_a_wide_gutter_keeps_only_its_own_cell_backing() {
        let grids = [[100., 128., 136., 180.], [244.125, 128., 379.5, 180.]];
        let projected = [235., 127.5, 389., 181.];
        assert_eq!(terminal_grid_pane(SnapshotKind::Surface, projected, &grids), None);
        assert_eq!(super::projected_ink_owner(projected, &grids), Some(1));
        assert_eq!(super::projected_ink_owner([5., 0., 1., 1.], &grids), None);
    }

    #[test]
    fn terminal_foreground_sprites_and_shapes_are_excluded_from_chrome_while_backing_and_header_stay() {
        let pane = [100., 90., 400., 300.];
        let grid = [112., 128., 376., 250.];
        // Terminal glyphs (Sprite), cursors/underlines (Shape), and macOS Surface inside grid are excluded.
        assert_eq!(terminal_grid_pane(SnapshotKind::Sprite, [120., 140., 10., 18.], &[grid]), Some(0));
        assert_eq!(terminal_grid_pane(SnapshotKind::Shape, [120., 158., 80., 2.], &[grid]), Some(0));
        assert_eq!(terminal_grid_pane(SnapshotKind::Surface, grid, &[grid]), Some(0));
        // Pane backing (larger than grid) and header text (above grid) stay in chrome.
        assert_eq!(terminal_grid_pane(SnapshotKind::Shape, pane, &[grid]), None);
        assert_eq!(terminal_grid_pane(SnapshotKind::Sprite, [118., 96., 80., 16.], &[grid]), None);
        // Graph paths are never treated as terminal foreground.
        assert_eq!(terminal_grid_pane(SnapshotKind::Path, [120., 140., 10., 18.], &[grid]), None);
    }

    fn close(a: [f32; 4], b: [f32; 4]) {
        for i in 0..4 {
            assert!((a[i] - b[i]).abs() < 1e-3, "{a:?} != {b:?}");
        }
    }

    #[test]
    fn overlapping_title_stays_in_its_pane_crop() {
        let pane = [100., 80., 180., 140.];
        let strip = [105., 86., 120., 20.];
        let regions = chrome_regions(&[(1, pane), (2, pane)], Some(pane), &[(None, strip)], [0.; 2], 1.);
        let glyph = [112., 92., 8., 12.];
        assert_eq!(chrome_group(glyph, false, &[], pane, &regions), Some(3));
        assert_eq!(terminal_grid_pane(SnapshotKind::Sprite, glyph, &[pane]), Some(0));
        let kept: Vec<_> = regions.iter().filter(|r| r.captures_title(1, false)).collect();
        assert_eq!(kept, [&regions[1]]);
        assert!(regions[1].captures_title(2, true), "a single sheet captures both titles");
    }

    #[test]
    fn strips_panes_and_border_classify_in_semantic_order() {
        let world = [0., 40., 1280., 760.];
        let border = [40., 20., 1000., 600.];
        let term = [100., 50., 400., 300.];
        let browser = [540., 50., 420., 300.];
        let strip = [130., 120., 200., 18.];
        let socket = [496., 186., 12., 12.];
        let regions = chrome_regions(&[(1, term), (2, browser)], Some(border), &[(Some(1), strip)], [0., 40.], 1.);
        // Regions are ordered back-to-front: Border -> Panes -> Strips.
        let kinds: Vec<_> = regions.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [ChromeKind::Border, ChromeKind::Pane, ChromeKind::Pane, ChromeKind::Strip]);
        // Strip over pane matches Strip (index 3); pane title matches its Pane (1 or 2);
        // Main View outline matches Border (0); backdrop, graph paths and sockets match None.
        assert_eq!(chrome_group([131., 121., 198., 16.], false, &[socket], world, &regions), Some(3));
        assert_eq!(chrome_group([110., 92., 240., 28.], false, &[socket], world, &regions), Some(1));
        assert_eq!(chrome_group([560., 92., 240., 28.], false, &[socket], world, &regions), Some(2));
        assert_eq!(chrome_group([40., 60., 1000., 4.], false, &[socket], world, &regions), Some(0));
        assert_eq!(chrome_group(world, false, &[socket], world, &regions), None);
        assert_eq!(chrome_group([600., 400., 80., 40.], true, &[socket], world, &regions), None);
        assert_eq!(chrome_group([498., 188., 8., 8.], false, &[socket], world, &regions), None);
        // Strips move: half faded and 3% smaller at 0.15.
        let (_, opacity) = chrome_frame(&regions[3], 0.15);
        assert!((opacity - 0.5).abs() < 1e-4);
    }

    #[test]
    fn overview_strips_and_titles_keep_one_capture_owner_through_the_departure() {
        let world = [0., 40., 1280., 760.];
        for zoom in [0.45, 0.25] {
            let panes = [(1, [100., 60., 800. * zoom, 600. * zoom]),
                         (2, [100. + 800. * zoom, 60., 800. * zoom, 600. * zoom])];
            let strips = panes.map(|(id, [x, y, w, h])| (Some(id), [x + 10., 40. + y + h - 18., w - 20., 18.]));
            let regions = chrome_regions(&panes, None, &strips, [0., 40.], 1.);
            for (index, (owner, _)) in panes.iter().enumerate() {
                let title: Vec<_> = regions.iter().filter(|r| r.captures_title(*owner, false)).collect();
                assert_eq!(title, [&regions[index]]);
                let slot = chrome_group(strips[index].1, false, &[], world, &regions).unwrap();
                let strip = &regions[slot];
                assert_eq!(strip.kind, ChromeKind::Strip);
                assert_eq!(strip.anchor, regions[index].anchor);
                let mut previous = 1.;
                for frame in 0..=60 {
                    let progress = frame as f32 / 60.;
                    let (_, alpha) = chrome_frame(strip, progress);
                    assert_eq!(alpha, chrome_frame(title[0], progress).1);
                    assert!(alpha >= 0. && alpha <= previous);
                    if frame == 0 { assert_eq!(alpha, 1.); }
                    if frame >= 18 { assert_eq!(alpha, 0.); }
                    previous = alpha;
                }
            }
        }
    }

    #[test]
    fn header_and_strip_fade_and_shrink_about_their_panes_centre() {
        let strip = [130., 120., 200., 18.];
        let pane_rect = [100., 50., 400., 300.];
        let regions = chrome_regions(&[(1, pane_rect)], None, &[(Some(1), strip)], [0., 40.], 1.);
        let pane = regions[0];
        let strip_region = regions[1];
        // The pane (and its header) in window pixels: world origin (0, 40).
        assert_eq!(pane.anchor, [100., 90., 400., 300.]);
        for (progress, opacity, factor) in [(0., 1., 1.), (0.15, 0.5, 0.97), (0.3, 0., 0.94)] {
            for region in [&strip_region, &pane] {
                let (shown, alpha) = chrome_frame(region, progress);
                assert!((alpha - opacity).abs() < 1e-4, "{progress}: {alpha}");
                let [ax, ay, aw, ah] = region.anchor;
                let centre = [ax + aw * 0.5, ay + ah * 0.5];
                let [sx, sy, sw, sh] = region.source;
                close(shown, [
                    centre[0] + (sx - centre[0]) * factor,
                    centre[1] + (sy - centre[1]) * factor,
                    sw * factor,
                    sh * factor,
                ]);
            }
            // The pane's centre stays put, and its strip moves with it.
            let (shown, _) = chrome_frame(&pane, progress);
            assert!((shown[0] + shown[2] * 0.5 - 300.).abs() < 1e-3);
            assert!((shown[1] + shown[3] * 0.5 - 240.).abs() < 1e-3);
        }
        // A header title 10 px in from the pane corner, at 0.15: 3% closer to
        // the pane centre, the same in logical pixels at any backing scale.
        let (shown, _) = chrome_frame(&pane, 0.15);
        let title = [110., 91.];
        let placed = [
            shown[0] + (title[0] - pane.source[0]) * 0.97,
            shown[1] + (title[1] - pane.source[1]) * 0.97,
        ];
        let centre = [300., 240.];
        assert!((placed[0] - (centre[0] + (title[0] - centre[0]) * 0.97)).abs() < 1e-3);
        assert!((placed[1] - (centre[1] + (title[1] - centre[1]) * 0.97)).abs() < 1e-3);
    }

    #[test]
    fn a_leaving_strip_keeps_its_place_beside_its_pane() {
        let pane = [100., 50., 400., 300.];
        for strip in [[503., 90., 52., 63.], [45., 90., 52., 63.], [100., 24., 52., 63.], [250., 393., 52., 63.]] {
            let regions = chrome_regions(&[(1, pane), (2, [700., 50., 300., 300.])], None, &[(Some(1), strip)], [0., 40.], 1.);
            let (owner, card) = (&regions[0], &regions[2]);
            for progress in [0., 0.1, 0.2, 0.29] {
                let (a, b) = (chrome_frame(owner, progress).0, chrome_frame(card, progress).0);
                let factor = a[2] / owner.source[2];
                for axis in 0..2 {
                    let (now, before) = (b[axis] - a[axis], card.source[axis] - owner.source[axis]);
                    assert!((now - before * factor).abs() < 1e-3, "{strip:?} at {progress}: {now} instead of {}", before * factor);
                }
            }
        }
    }

    #[test]
    fn metal_captures_linear_outlines_before_their_source_over_foreground() {
        for kind in [ChromeKind::Border, ChromeKind::Pane, ChromeKind::Strip] {
            assert_eq!(kind.capture_modes(false, false), &[None]);
            assert_eq!(kind.capture_modes(false, true), &[None]);
        }
        assert_eq!(ChromeKind::Pane.capture_modes(true, false), &[None]);
        let layers = &[Some(true), Some(false)];
        assert_eq!(ChromeKind::Pane.capture_modes(true, true), layers);
        assert_eq!(ChromeKind::Strip.capture_modes(true, false), layers);
    }

    #[test]
    fn device_crops_follow_the_backing_scale() {
        let region = [88., 78., 424., 324.];
        assert_eq!(device_rect(region, 1., [4000, 4000]), [88, 78, 424, 324]);
        assert_eq!(device_rect(region, 2., [4000, 4000]), [176, 156, 848, 648]);
        // Clamped to the layer texture at the window edge.
        assert_eq!(device_rect([-12., -12., 100., 100.], 2., [2560, 1600]), [0, 0, 176, 176]);
    }

    #[test]
    fn an_oversized_terminal_keeps_its_grid_while_the_window_crop_tracks_both_edges() {
        for backing in [1., 1.5, 2.] {
            let texture = [(800. * backing) as i64, (500. * backing) as i64];
            for left in [0., -480., -960.] {
                let grid = [left, 40., 1760., 460.];
                close(device_aligned(grid, backing, texture), [0., 40., 800., 460.]);
                for x in [left, 400., left + 1750.] {
                    for y in [40., 480.] {
                        let cell = [x, y, 10., 20.];
                        assert_eq!(terminal_grid_pane(SnapshotKind::Sprite, cell, &[grid]), Some(0));
                        let cut = device_rect(cell, backing, texture);
                        if (0. ..800.).contains(&x) {
                            assert_eq!(cut, cell.map(|v| (v * backing) as i64));
                            if y == 480. {
                                assert_eq!(cut[1] + cut[3], texture[1]);
                            }
                        } else {
                            assert_eq!(cut[2], 0);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn flat_crops_are_drawn_on_the_device_pixels_they_were_cut_from() {
        // fly_away.rs's flat-2d panes at zoom 0.75 on a 2x backing: fractional
        // origins, as chrome_regions grows them by CHROME_MARGIN.
        let regions = chrome_regions(&[(1, [75.1, 92.35, 397.5, 219.]), (2, [645.18, 92.35, 397.5, 219.])], Some([195.9, 131.6, 924.6, 542.1]), &[(None, [130.3, 120.7, 200.2, 18.4])], [0., 40.], 0.75);
        for backing in [1., 1.5, 2.] {
            for region in &regions {
                let texture = [(1281. * backing) as i64, (801. * backing) as i64];
                let shown = device_aligned(region.source, backing, texture);
                let cut = device_rect(region.source, backing, texture);
                let drawn = shown.map(|v| v * backing);
                for i in 0..4 {
                    assert!((drawn[i] - cut[i] as f32).abs() < 1e-3, "{:?} at {backing}x: drawn {drawn:?}, cut {cut:?}", region.kind);
                }
                // Snapping moves no edge by more than half a device pixel.
                let end = |r: [f32; 4]| [r[0] + r[2], r[1] + r[3]];
                assert!((shown[0] - region.source[0]).abs() * backing <= 0.5 + 1e-3 && (shown[1] - region.source[1]).abs() * backing <= 0.5 + 1e-3);
                assert!((end(shown)[0] - end(region.source)[0]).abs() * backing <= 0.5 + 1e-3 && (end(shown)[1] - end(region.source)[1]).abs() * backing <= 0.5 + 1e-3);
            }
        }
        // At the window edge the drawn rectangle is the clamped crop, not the
        // unclipped region stretched over it.
        let edge = device_aligned([-12.3, -12.3, 100., 100.], 2., [2560, 1600]);
        assert_eq!(edge, [0., 0., 87.5, 87.5]);
    }

    #[test]
    fn arriving_chrome_rides_the_wall_its_letters_land_on() {
        use super::{WorldWall, arrival_wall_of, chrome::SheetWarp, scatter};
        use gpui::{Bounds, point, px, size};
        use graffitty_scene_core::{Pose, camera_motion::Frame, glam::Vec3, world_sheet};
        let window = [1600., 1000.];
        let half = 30f32.to_radians().tan();
        let view = |eye: Vec3, to: Vec3| Frame { transform: Pose::from_translation(eye).looking_to(to, Vec3::Y), rect: [-half, -half, 2. * half, 2. * half] };
        let mask = Bounds::new(point(px(0.), px(0.)), size(px(window[0]), px(window[1])));
        // The letters' own path: built in the flight camera, rebound to the wall (Motion::bind).
        let camera = scatter::Camera::new(window);
        let pieces = world_sheet::PieceCamera { focal: camera.focal(), distance: scatter::DISTANCE, viewport: window };
        // A full-window world, and one drawn below a tab bar.
        for area in [[0., 0., 1600., 1000.], [0., 40., 1600., 960.]] {
            let landing = WorldWall { frame: view(Vec3::ZERO, Vec3::NEG_Z), distance: 4., area };
            // Mid-flight: off to the side, behind, turned toward the wall.
            let now = WorldWall { frame: view(Vec3::new(1.5, 0.3, 2.), Vec3::new(-0.2, 0., -1.)), ..landing };
            let warp = SheetWarp::through(landing, now, mask, 2.).expect("the destination wall is in view");
            let rebind = world_sheet::Rebind::new(pieces, landing.frame, landing.area, now.frame, now.area, landing.distance).unwrap();
            let mut seen = 0;
            for p in [[400., 300.], [1200., 300.], [800., 700.], [150., 900.]] {
                let Some(letter) = camera.project(rebind.point(camera.eye_space(p))) else { continue };
                let q = warp.matrix * Vec3::new(p[0], p[1], 1.);
                let chrome = [q.x / q.z, q.y / q.z];
                assert!((chrome[0] - letter[0]).abs() < 0.5 && (chrome[1] - letter[1]).abs() < 0.5,
                    "{area:?} {p:?}: chrome {chrome:?} vs letter {letter:?}");
                seen += 1;
            }
            assert!(seen >= 3, "{area:?}: the wall stays in front of the eye");
            // Moving: not where the live tab lays it out.
            let q = warp.matrix * Vec3::new(800., 500., 1.);
            assert!((q.x / q.z - 800.).abs() + (q.y / q.z - 500.).abs() > 5., "{area:?}: the wall moved on screen");
            // Landed: exactly the live layout.
            let landed = SheetWarp::through(landing, landing, mask, 2.).unwrap();
            for p in [[0., 0.], [800., 500.], [1599., 999.], [37.5, 812.25]] {
                let q = landed.matrix * Vec3::new(p[0], p[1], 1.);
                assert!((q.x / q.z - p[0]).abs() < 1e-2 && (q.y / q.z - p[1]).abs() < 1e-2, "{area:?} {p:?}: {q:?}");
            }
        }
        // Only Fly Away and In on an authored world re-projects its chrome.
        let wall = WorldWall { frame: view(Vec3::ZERO, Vec3::NEG_Z), distance: 4., area: [0., 0., 1600., 1000.] };
        assert!(arrival_wall_of(true, Some(wall), Some(wall)).is_some());
        assert!(arrival_wall_of(true, Some(wall), None).is_none(), "flat worlds keep screen space");
        assert!(arrival_wall_of(true, None, Some(wall)).is_none(), "no wall yet");
        assert!(arrival_wall_of(false, Some(wall), Some(wall)).is_none(), "Fly Away's arrival is screen-locked");
    }

    #[test]
    fn departing_chrome_warps_through_its_wall_with_keystone_and_near_plane() {
        use super::chrome::{SheetWarp, sheet_cover};
        use super::scatter::NEAR;
        use gpui::{Bounds, point, px, size};
        use graffitty_scene_core::{Pose, camera_motion::Frame, glam::Vec3, world_sheet};
        let viewport = [1600., 1000.];
        let half = 30f32.to_radians().tan();
        let rect = [-half, -half / 1.6, 2. * half, 2. * half / 1.6];
        let rest = Frame { transform: Pose::from_translation(Vec3::ZERO).looking_to(Vec3::NEG_Z, Vec3::Y), rect };
        let wall = world_sheet::Wall::resting(rest, 10., 1.6);
        let mask = Bounds::new(point(px(0.), px(0.)), size(px(viewport[0]), px(viewport[1])));
        // The camera flew right and turned back toward the wall: it keystones.
        let now = Frame { transform: Pose::from_translation(Vec3::new(4., 0., -2.)).looking_to(Vec3::new(-0.4, 0., -1.), Vec3::Y), rect };
        let map = world_sheet::sheet_to_screen(wall, now, viewport).unwrap();
        let full = [0., 0., viewport[0], viewport[1]];
        let warp = SheetWarp::new(world_sheet::window_warp(wall, now, full, full).unwrap(), &world_sheet::window_outline(wall, now, full, NEAR), mask, 2.).unwrap();
        let mut checked = 0;
        for p in [[0., 0.], [800., 0.], [1600., 1000.], [123.4, 567.8], [1400., 900.]] {
            let q = warp.matrix * Vec3::new(p[0], p[1], 1.);
            let Some(want) = world_sheet::sheet_point(map, [p[0] / viewport[0], p[1] / viewport[1]], NEAR) else { continue };
            // A captured window pixel lands where the wall shows that sheet point.
            assert!((q.x / q.z - want[0]).abs() < 1e-2 && (q.y / q.z - want[1]).abs() < 1e-2, "{p:?}: {q:?} vs {want:?}");
            // The shader's near test reads q.z = 1 / depth from the inverse.
            let back = warp.matrix.inverse() * Vec3::new(q.x / q.z, q.y / q.z, 1.);
            assert!((back.z * q.z - 1.).abs() < 1e-3 && (back.x / back.z - p[0]).abs() < 1e-2, "{p:?}: {back:?}");
            checked += 1;
        }
        assert!(checked >= 3, "the wall stays mostly in front of the eye");
        // Not an axis-aligned image: its two sides no longer match in height.
        let side = |x: f32| {
            let [a, b] = [0., 1.].map(|v| world_sheet::sheet_point(map, [x, v], NEAR).unwrap()[1]);
            b - a
        };
        assert!((side(0.) - side(1.)).abs() > 5., "keystone {} vs {}", side(0.), side(1.));
        // Shaded only where the wall can show, on whole device pixels.
        let v = [warp.visible.origin.x, warp.visible.origin.y, warp.visible.size.width, warp.visible.size.height].map(f32::from);
        assert!(v.iter().all(|c| (c * 2.).fract().abs() < 1e-3) && v[2] > 0. && v[0] + v[2] <= viewport[0] && v[1] + v[3] <= viewport[1], "{v:?}");
        // Facing away, nothing of the wall is in view: nothing is drawn.
        let away = Frame { transform: Pose::from_translation(Vec3::ZERO).looking_to(Vec3::Z, Vec3::Y), rect };
        assert!(SheetWarp::new(world_sheet::window_warp(wall, away, full, full).unwrap(), &world_sheet::window_outline(wall, away, full, NEAR), mask, 2.).is_none());
        assert_eq!(sheet_cover(&[[10.2, 5.1], [20.7, 5.1], [15., 30.26]], 2.), Some([[10., 5.], [21., 30.5]]));
        assert_eq!(sheet_cover(&[[0., 0.], [1., 1.]], 2.), None, "a line covers nothing");
    }

    #[test]
    fn flat_depth_keeps_adjacent_panes_together_and_lands_at_full_size() {
        let world = [0., 40., 1200., 800.];
        let left = [0., 40., 600., 800.];
        let right = [600., 40., 600., 800.];
        assert_eq!(super::depth_scale(0., [1200., 800.]), 1.);
        for i in 1..=30 {
            let scale = super::depth_scale(i as f32 / 30., [1200., 800.]);
            let a = super::shrink(left, world, scale);
            let b = super::shrink(right, world, scale);
            assert!((a[0] + a[2] - b[0]).abs() < 0.001);
            assert!(scale < super::depth_scale((i - 1) as f32 / 30., [1200., 800.]));
        }
    }

    #[test]
    fn only_the_fly_away_arrival_draws_its_graph_sharp_beside_the_blurred_layer() {
        let zoom = ArrivalZoom { ratio: 0.6, opacity: 0.4, center: Some([640., 360.]), blur: 6. };
        let sharp = sharp_graph_zoom(zoom, true, true).expect("the arriving graph leaves the blurred layer");
        assert_eq!(sharp, ArrivalZoom { blur: 0., ..zoom }, "same zoom and fade, no blur");
        assert_eq!(sharp.place([40., 60.]), zoom.place([40., 60.]), "wires stay on their panes");
        assert_eq!(sharp_graph_zoom(zoom, true, false), None, "departing tabs keep their graph in their layer");
        assert_eq!(sharp_graph_zoom(zoom, false, true), None, "before the arrival shows, nothing is zoomed");
        assert_eq!(sharp_graph_zoom(ArrivalZoom { center: None, ..zoom }, true, true), None, "unplaced layer");
    }

    #[test]
    fn fly_away_and_in_fades_its_arriving_graph_in_with_the_backings() {
        use graffitty_scene_core::transition_fade::{arrival_progress, graph_alpha};
        let center = [640., 360.];
        for arrive in [0., 0.5, 0.7] {
            assert_eq!(background_arrival_zoom(false, false, true, arrive, center), None, "hidden before the last 30% (arrive {arrive})");
        }
        for arrive in [0.75_f32, 0.85, 0.95, 1.] {
            let zoom = background_arrival_zoom(false, false, true, arrive, center).expect("the graph fades in");
            assert_eq!((zoom.blur, zoom.center), (0., Some(center)));
            assert_eq!(zoom.ratio, super::transition_fade::backing_scale(arrival_progress(arrive)));
            assert_eq!(zoom.opacity, graph_alpha(arrival_progress(arrive)));
            // The departing graph uses the same curve on its own clock (`Chrome::paint`).
            assert_eq!(zoom.opacity, 1. - super::backing_flight(1. - arrive));
        }
        assert!((background_arrival_zoom(false, false, true, 0.85, center).unwrap().opacity - 0.5).abs() < 1e-5);
        // Landed: full opacity, as the live sheet's graph takes over (scatter keeps scale and opacity 1).
        assert_eq!(background_arrival_zoom(false, false, true, 1., center).unwrap().opacity, 1.);
        assert_eq!(background_arrival_zoom(false, false, false, 0.9, center), None, "no landing sheet");
    }

    #[test]
    fn session_arrivals_draw_wires_output_to_input_as_they_fade_in() {
        let center = [640., 360.];
        assert_eq!(graph_connected(true, 0.5, 1.), 0., "Fly Away and In hides wires before the last 30%");
        for arrive in [0.75_f32, 0.85, 0.95, 1.] {
            let opacity = background_arrival_zoom(false, false, true, arrive, center).unwrap().opacity;
            assert_eq!(graph_connected(true, arrive, 1.), opacity, "Fly Away and In drawn share follows fade (arrive {arrive})");
        }
        assert!(graph_connected(true, 0.8, 1.) < graph_connected(true, 0.9, 1.), "Fly Away and In wires grow toward inputs");
        // Fly Away draws its arriving wires output -> input with the depth arrival's opacity.
        assert_eq!(graph_connected(false, 0., 0.), 0.);
        assert_eq!(graph_connected(false, 0.5, 0.5), 0.5);
        assert!(graph_connected(false, 0.3, 0.25) < graph_connected(false, 0.8, 0.85));
        assert_eq!(graph_connected(false, 1., 1.), 1.);
        // An interrupted arrival retracts on the alpha it fades with.
        let (_, alpha) = retired_flight_frame(0.15, 0.25);
        assert!(alpha > 0. && alpha < 1.);
    }

    #[test]
    fn departure_chrome_excludes_queue_indicator_quads_near_panes() {
        let world = [0., 40., 1280., 760.];
        let pane = [100., 50., 400., 300.];
        let regions = chrome_regions(&[(1, pane)], None, &[], [0., 40.], 1.);
        // A received queue indicator sits at the input socket on the pane's left edge
        // ([100, 200] canvas -> [100, 240] window), painting a r=4 disc and outer r=7
        // ring strictly inside Pane.source's 12px chrome margin.
        let disc_quad = [100. - 4., 240. - 4., 8., 8.];
        let ring_quad = [100. - 7., 240. - 7., 14., 14.];
        assert_eq!(chrome_group(disc_quad, false, &[], world, &regions), Some(0), "without exclusion, indicator disc leaks into pane crop");
        assert_eq!(chrome_group(ring_quad, false, &[], world, &regions), Some(0), "without exclusion, indicator ring leaks into pane crop");
        let snapshot = crate::graph::diagram::TransitionSnapshot::fixture_indicator([100., 200.], true);
        let excluded = snapshot.chrome_excluded_bounds([0., 40.]);
        assert_eq!(chrome_group(disc_quad, false, &excluded, world, &regions), None, "queue indicator disc must stay out of frozen pane crop");
        assert_eq!(chrome_group(ring_quad, false, &excluded, world, &regions), None, "queue indicator ring must stay out of frozen pane crop");
        // The pane's own body still classifies into the Pane region.
        assert_eq!(chrome_group([100., 90., 400., 300.], false, &excluded, world, &regions), Some(0));
    }

    #[test]
    fn fly_away_and_fly_away_and_in_fade_arriving_sheet_through_intermediate_alpha() {
        use super::{Mode, landing, landing_sheet, live_scale};
        use crate::tab_transition;
        // 1. Default Fly Away (Flat 2D & Flat 3D): hidden during the 80 ms delay,
        //    then zooms 0.5 -> 1.0 and fades 0 -> 1 on 0.42 s TabDepthMotion.
        let delay = 0.08_f32;
        assert!((landing(Mode::FlyAway) - (delay + tab_transition::DURATION)).abs() < 1e-6);
        let arrive_at = |t: f32| ((t - delay) / tab_transition::DURATION).clamp(0., 1.);
        assert_eq!(tab_transition::smooth(arrive_at(0.04)), 0., "hidden during 80 ms delay");
        let mid_alpha = tab_transition::smooth(arrive_at(delay + tab_transition::DURATION * 0.5));
        assert!((mid_alpha - 0.5).abs() < 1e-5, "intermediate alpha at midpoint: {mid_alpha}");
        assert!(live_scale(mid_alpha) > 0.5 && live_scale(mid_alpha) < 1., "intermediate zoom scale");
        assert_eq!(tab_transition::smooth(arrive_at(landing(Mode::FlyAway))), 1.);

        // 2. Fly Away and In on non-flat-3d worlds (Flat 2D, Bistro, personal landscapes) must
        //    also mount its landing sheet (backgrounds, headers, status strips)
        //    with intermediate alpha over the arrival's last 30%.
        for flat_3d in [false, true] {
            assert!(landing_sheet(false, true), "landing_sheet active on flat_3d={flat_3d}");
            assert!(!landing_sheet(true, true), "landing_sheet yields once live");
            assert!(
                background_arrival_zoom(flat_3d, false, true, 0.5, [640., 360.]).is_none(),
                "hidden before last 30%"
            );
            let zoom = background_arrival_zoom(flat_3d, false, true, 0.85, [640., 360.])
                .expect("fading in at arrive=0.85");
            assert!((zoom.opacity - 0.5).abs() < 1e-5, "flat_3d={flat_3d} alpha={}", zoom.opacity);
            assert!(zoom.ratio > 0.9 && zoom.ratio < 1., "flat_3d={flat_3d} ratio={}", zoom.ratio);
            assert!((graph_connected(true, 0.85, 1.) - 0.5).abs() < 1e-5, "wires grow with landing sheet");
        }
    }

    #[test]
    fn fly_away_and_in_retiring_arrival_graph_fades_on_reference_curve() {
        use graffitty_scene_core::{scatter_motion::DEPARTURE, transition_fade::arrival_progress};
        let center = [640., 360.];
        // Continuous handoff at elapsed = 0: no pop from the arriving sharp_graph.
        for arrive in [0.72_f32, 0.85, 0.95, 1.] {
            let phase = arrival_progress(arrive);
            let (_, alpha) = retired_flight_frame(phase, 0.);
            assert_eq!(alpha, background_arrival_zoom(false, false, true, arrive, center).unwrap().opacity, "arrive {arrive}");
        }
        // Matches TabTransition2D.advance_retirement (briefly brightens from arrival momentum, then fades out).
        for (elapsed, expected) in [(0., 0.5), (0.05, 0.576817), (0.15, 0.406166), (0.25, 0.096872), (0.4, 0.)] {
            let (_, alpha) = retired_flight_frame(0.15, elapsed);
            assert!((alpha - expected).abs() < 1e-5, "elapsed {elapsed}: {alpha} != {expected}");
        }
        // Just outside the 30% fade window: invisible at interrupt, briefly enters fade range, then leaves.
        assert_eq!(retired_flight_frame(0.31, 0.).1, 0.);
        assert!(retired_flight_frame(0.31, 0.05).1 > 0.);
        assert_eq!(retired_flight_frame(0.31, 0.15).1, 0.);
        // Well outside the 30% fade window: stays hidden throughout retirement.
        for step in 0..=30 {
            let elapsed = step as f32 * 0.05;
            assert_eq!(retired_flight_frame(0.6, elapsed).1, 0., "elapsed {elapsed}");
        }
        // At and past DEPARTURE: completely retired.
        assert_eq!(retired_flight_frame(0.15, DEPARTURE), (1., 0.));
        assert_eq!(retired_flight_frame(0.0, DEPARTURE + 0.5), (1., 0.));
    }

    #[test]
    fn arriving_outlines_leave_the_layer_only_beneath_a_visible_sharp_graph() {
        let zoom = ArrivalZoom { ratio: 0.6, opacity: 0.4, center: Some([640., 360.]), blur: 6. };
        let sharp = sharp_graph_zoom(zoom, true, true);
        assert!(indicators_beneath_graph(sharp, false, 2), "Fly Away arrival: outlines, graph, panes");
        assert!(!indicators_beneath_graph(sharp, true, 2), "no graph (empty or hidden): outlines stay in the layer");
        assert!(!indicators_beneath_graph(sharp, false, 0), "no outlines: no extra pass");
        assert!(!indicators_beneath_graph(Some(ArrivalZoom { opacity: 0., ..zoom }), false, 2), "invisible graph");
        assert!(!indicators_beneath_graph(sharp_graph_zoom(zoom, true, false), false, 2), "departing tabs keep one layer");
        assert!(!indicators_beneath_graph(sharp_graph_zoom(zoom, false, true), false, 2), "Push/Pull and unshown arrivals");
    }

    #[test]
    fn fly_away_and_in_outlines_fade_in_beneath_the_graph_with_the_backings() {
        let center = [640., 360.];
        assert_eq!(background_arrival_zoom(false, false, true, 0.5, center), None, "hidden while the backings are away");
        let mid = background_arrival_zoom(false, false, true, 0.85, center).expect("fading in");
        assert!((mid.ratio - 0.97).abs() < 1e-5 && (mid.opacity - 0.5).abs() < 1e-5 && mid.blur == 0.);
        // Landed: identity, so the live layer's outlines take over without a jump.
        let landed = background_arrival_zoom(false, false, true, 1., center).expect("landed");
        assert_eq!((landed.ratio, landed.opacity), (1., 1.));
        assert_eq!(background_arrival_zoom(false, false, false, 0.9, center), None, "no landing sheet");
    }

    #[test]
    fn session_ports_keep_both_terminal_edges_through_landing_and_interruption() {
        use super::{chrome, graph::diagram::TransitionSnapshot, sheet_zoom, shrink};
        let center = [593.5, 304.25];
        let origin = [17., 44.];
        let pane = [86., 120., 387., 193.];
        for flat_3d in [false, true] {
            for i in 0..=30 {
                let progress = i as f32 / 100.;
                let Some(zoom) = sheet_zoom(flat_3d, progress, center) else { continue };
                let offset = chrome::backing_origin(pane, zoom, origin);
                let local = shrink(pane, pane, zoom.ratio);
                let sheet = shrink(pane, [center[0], center[1], 0., 0.], zoom.ratio);
                for side in [0., 1.] {
                    let socket = TransitionSnapshot::fixture_socket([pane[0] + side * pane[2], pane[1] + 45.]);
                    let [x, y, w, h] = socket.zoomed(center, zoom.ratio).socket_bounds(origin)[0];
                    let sx = x + w * 0.5;
                    assert!((sx - (origin[0] + sheet[0] + side * sheet[2])).abs() < 0.001);
                    assert!((sx - (offset[0] + local[0] + side * local[2])).abs() < 0.001);
                    assert!((y + h * 0.5 - (offset[1] + local[1] + 45. * zoom.ratio)).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn arrival_zoom_scales_the_final_layout_about_the_centre() {
        for (seconds, ratio, opacity) in [(0.08_f32, 0.5_f32, 0.), (0.29, 2_f32.powf(-0.5), 0.5), (0.5, 1., 1.)] {
            let arrive = ((seconds - 0.08) / 0.42).clamp(0., 1.);
            let eased = arrive * arrive * arrive * (10. + arrive * (6. * arrive - 15.));
            assert!((2_f32.powf(eased - 1.) - ratio).abs() < 1e-4);
            assert!((eased - opacity).abs() < 1e-4);
            let zoom = ArrivalZoom { ratio, opacity, center: Some([640., 360.]), blur: 0. };
            let corner = zoom.place([40., 60.]);
            assert!((corner[0] - (640. - 600. * ratio)).abs() < 1e-3);
            assert!((corner[1] - (360. - 300. * ratio)).abs() < 1e-3);
            assert_eq!(zoom.place([640., 360.]), [640., 360.]);
        }
    }

    /// 's scale-compensation & high-DPI crop bounds invariants: a 2.5×
    /// scale-compensated status strip keeps its logical anchor, exact
    /// `backing`-scaled device crop, and 1:1 aligned rect across 1× and 2×
    /// display densities without double scaling.
    #[test]
    fn compensated_strip_crop_avoids_double_scaling_across_display_densities() {
        let strip = [40., 60., 288., 32.];
        let pane = [20., 80., 600., 360.];
        let regions = chrome_regions(&[(1, pane)], None, &[(None, strip)], [0., 40.], 2.5);
        let strip_region = regions.iter().find(|r| r.kind == ChromeKind::Strip).expect("strip region");
        // Logical anchor stays the strip's exact rectangle (not scaled again by 2.5×).
        assert_eq!(strip_region.anchor, strip);
        // Margin grows to 12 * 2.5 = 30 logical px around the strip.
        close(strip_region.source, [10., 30., 348., 92.]);

        for backing in [1.0_f32, 2.0] {
            let texture = [(1280. * backing) as i64, (800. * backing) as i64];
            let cut = device_rect(strip_region.source, backing, texture);
            assert_eq!(cut, [
                (10. * backing) as i64,
                (30. * backing) as i64,
                (348. * backing) as i64,
                (92. * backing) as i64,
            ]);
            let aligned = device_aligned(strip_region.source, backing, texture);
            close(aligned, strip_region.source);
            let aligned_region = super::ChromeRegion { source: aligned, ..*strip_region };
            let (shown, opacity) = chrome_frame(&aligned_region, 0.);
            close(shown, aligned);
            assert_eq!(opacity, 1.);
        }
    }

    /// 's chrome-layer separation: while pane backings remain stationary at
    /// `progress = 0.0`, every terminal foreground primitive (`Sprite`,
    /// `Shape`, `Surface`, projected ink) is excluded from chrome so no
    /// duplicate text stays on the sheet.
    #[test]
    fn stationary_chrome_excludes_all_terminal_foreground_while_backings_stay_at_rest() {
        let world = [0., 40., 1280., 760.];
        let panes = [(1, [40., 20., 500., 300.]), (2, [600., 20., 500., 300.])];
        let grids = [[52., 98., 476., 250.], [612., 98., 476., 250.]];
        let regions = chrome_regions(&panes, None, &[], [0., 40.], 1.);

        for (index, region) in regions.iter().enumerate() {
            let (shown, opacity) = chrome_frame(region, 0.);
            close(shown, region.source);
            assert_eq!(opacity, 1., "pane {index} backing stays intact at progress 0");

            let g = grids[index];
            let glyph = [g[0] + 10., g[1] + 20., 10., 18.];
            let cursor = [g[0] + 10., g[1] + 36., 10., 2.];
            assert_eq!(chrome_group(glyph, false, &[], world, &regions), Some(index));
            assert_eq!(terminal_grid_pane(SnapshotKind::Sprite, glyph, &grids), Some(index));
            assert_eq!(terminal_grid_pane(SnapshotKind::Shape, cursor, &grids), Some(index));
            assert_eq!(terminal_grid_pane(SnapshotKind::Surface, g, &grids), Some(index));
            assert_eq!(super::projected_ink_owner(glyph, &grids), Some(index));

            // Pane backing and header stay in chrome.
            let backing = [panes[index].1[0], panes[index].1[1] + 40., panes[index].1[2], panes[index].1[3]];
            let header = [g[0], panes[index].1[1] + 46., 120., 16.];
            assert_eq!(terminal_grid_pane(SnapshotKind::Shape, backing, &grids), None);
            assert_eq!(terminal_grid_pane(SnapshotKind::Sprite, header, &grids), None);
        }
    }
}

/// `cell_shatter`'s dust branch for any `flight` clock (departure, arrival,
/// or interrupted retirement).
fn dust_corners_for_flight(camera: &scatter::Camera, piece: &scatter::Piece, flight: f32, side: f32) -> ([[f32; 3]; 4], f32) {
    let add = |a: [f32; 3], b: [f32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let scale = |a: [f32; 3], k: f32| a.map(|v| v * k);
    let cross = |a: [f32; 3], b: [f32; 3]| [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let normalize = |a: [f32; 3]| {
        let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-12);
        scale(a, 1. / len)
    };
    let [x, y, w, h] = piece.rect;
    // One unit for the three points: it depends only on the window.
    let unit = camera.unit();
    let origin = camera.eye_space_in(unit, [x, y]);
    let right = sub(camera.eye_space_in(unit, [x + w, y]), origin);
    let down = sub(camera.eye_space_in(unit, [x, y + h]), origin);
    let centre = add(origin, add(scale(right, 0.5), scale(down, 0.5)));
    let normal = normalize(cross(right, down));
    let depth = (-centre[2]).max(1e-5);
    let random = scatter::dust_hash(piece.seed_at);
    let fract = |v: f32| v - v.floor();
    let jitter = [0.5 + (random - 0.5) * 0.16, 0.5 + (fract(random * 13.7) - 0.5) * 0.16];
    let wind = scatter::wind(piece.sheet_uv, jitter);
    let offset = [centre[0] / depth, -centre[1] / depth];
    let mut displacement = scatter::travel(flight, offset, wind, scatter::drift(piece.sheet_uv, jitter, wind), side);
    let turbulence = scatter::dust_turbulence(flight, random);
    displacement[0] += turbulence[0] * side;
    displacement[1] += turbulence[1];
    let shift = [displacement[0] * depth, -displacement[1] * depth, displacement[2] * depth];
    // One turn for the four corners.
    let turn = (flight * (random - 0.5) * 2.4).sin_cos();
    let shrink = (1. - 1.5 * flight).max(0.015);
    let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[u, v]: [f32; 2]| {
        let relative = scale(add(scale(right, u - 0.5), scale(down, v - 0.5)), shrink);
        add(add(centre, scatter::rotate_by(relative, normal, turn)), shift)
    });
    (corners, scatter::opacity(flight) * (1. - scatter::smoothstep(0.35, 0.85, flight)))
}

#[cfg(test)]
mod dust_cost_tests {
    use super::{dust_corners_for_flight, scatter};
    use graffitty_scene_core::{Pose, camera_motion::Frame, glam::Vec3, world_sheet};

    /// `dust_corners_for_flight` before the hoists: three `eye_space` units
    /// and four `sin_cos` of one angle per piece.
    fn reference(camera: &scatter::Camera, piece: &scatter::Piece, flight: f32, side: f32) -> ([[f32; 3]; 4], f32) {
        let add = |a: [f32; 3], b: [f32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let scale = |a: [f32; 3], k: f32| a.map(|v| v * k);
        let cross = |a: [f32; 3], b: [f32; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        let normalize = |a: [f32; 3]| scale(a, 1. / (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-12));
        let [x, y, w, h] = piece.rect;
        let origin = camera.eye_space([x, y]);
        let right = sub(camera.eye_space([x + w, y]), origin);
        let down = sub(camera.eye_space([x, y + h]), origin);
        let centre = add(origin, add(scale(right, 0.5), scale(down, 0.5)));
        let normal = normalize(cross(right, down));
        let depth = (-centre[2]).max(1e-5);
        let random = scatter::dust_hash(piece.seed_at);
        let fract = |v: f32| v - v.floor();
        let jitter = [0.5 + (random - 0.5) * 0.16, 0.5 + (fract(random * 13.7) - 0.5) * 0.16];
        let wind = scatter::wind(piece.sheet_uv, jitter);
        let offset = [centre[0] / depth, -centre[1] / depth];
        let mut displacement = scatter::travel(flight, offset, wind, scatter::drift(piece.sheet_uv, jitter, wind), side);
        let turbulence = scatter::dust_turbulence(flight, random);
        displacement[0] += turbulence[0] * side;
        displacement[1] += turbulence[1];
        let shift = [displacement[0] * depth, -displacement[1] * depth, displacement[2] * depth];
        let angle = flight * (random - 0.5) * 2.4;
        let shrink = (1. - 1.5 * flight).max(0.015);
        let corners = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|[u, v]: [f32; 2]| {
            let relative = scale(add(scale(right, u - 0.5), scale(down, v - 0.5)), shrink);
            add(add(centre, scatter::rotate(relative, normal, angle)), shift)
        });
        (corners, scatter::opacity(flight) * (1. - scatter::smoothstep(0.35, 0.85, flight)))
    }

    fn bits((corners, fade): ([[f32; 3]; 4], f32)) -> ([[u32; 3]; 4], u32) {
        (corners.map(|c| c.map(f32::to_bits)), fade.to_bits())
    }

    /// A phone portrait, the same window under a moved and turned world
    /// camera (the `FlightView` path), and a degenerate 1×1 window.
    fn cameras() -> [scatter::Camera; 3] {
        let flat = scatter::Camera::new([1170., 2532.]);
        let frame = |eye: Vec3, to: Vec3| Frame { transform: Pose::from_translation(eye).looking_to(to, Vec3::Y), rect: [-0.5, -0.5, 1., 1.] };
        let pieces = world_sheet::PieceCamera { focal: flat.focal(), distance: scatter::DISTANCE, viewport: flat.window };
        let view = world_sheet::FlightView::new(
            pieces,
            frame(Vec3::ZERO, Vec3::NEG_Z),
            [0., 0., 1170., 2532.],
            frame(Vec3::new(0.4, -0.2, 0.6), Vec3::new(0.1, 0., -1.)),
            [20., 40., 1100., 2400.],
            10.,
        );
        assert!(view.is_some(), "the test view is valid");
        [flat, scatter::Camera { view, ..flat }, scatter::Camera::new([1., 1.])]
    }

    /// Mixed dust: positions across the window, sizes from 1 px fragments
    /// to whole cells, and ranks, seeds and sheet positions spread over [0, 1).
    fn pieces(count: usize) -> Vec<scatter::Piece> {
        (0..count)
            .map(|i| {
                let f = i as f32;
                scatter::Piece {
                    rect: [(f * 37.3) % 1170., (f * 91.7) % 2532., 1. + (i % 7) as f32 * 1.7, 1. + (i % 5) as f32 * 4.3],
                    source: [f * 3., f * 5., 2., 4.],
                    rank: (f * 0.1379) % 1.,
                    seed_at: [(f * 7.13) % 900., (f * 3.71) % 1800.],
                    sheet_uv: [(f * 0.0311) % 1., (f * 0.0577) % 1.],
                }
            })
            .collect()
    }

    const FLIGHTS: [f32; 9] = [0., 0.01, 0.1, 0.35, 0.5, 0.66, 0.85, 1., 1.3];

    #[test]
    fn shared_unit_and_turn_leave_every_dust_corner_bit_identical() {
        let mut checked = 0;
        for camera in cameras() {
            for piece in pieces(256) {
                for flight in FLIGHTS {
                    for side in [1., -1.] {
                        let got = bits(dust_corners_for_flight(&camera, &piece, flight, side));
                        let want = bits(reference(&camera, &piece, flight, side));
                        assert_eq!(got, want, "{piece:?} at flight {flight}, side {side}");
                        checked += 1;
                    }
                }
            }
        }
        assert_eq!(checked, 3 * 256 * FLIGHTS.len() * 2);
    }

    /// Release-only timing, original vs changed, on the same mixed inputs:
    /// `cargo test --release -p graffitty-gpui dust_corner_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "release benchmark; prints ns per piece"]
    fn dust_corner_cost() {
        use std::hint::black_box;
        use std::time::Instant;
        let cameras = cameras();
        let pieces = pieces(32_768);
        let run = |f: fn(&scatter::Camera, &scatter::Piece, f32, f32) -> ([[f32; 3]; 4], f32)| {
            let mut sum = 0f64;
            let start = Instant::now();
            for (frame, flight) in FLIGHTS.iter().enumerate() {
                let camera = black_box(&cameras[frame % cameras.len()]);
                let side = if frame % 2 == 0 { 1. } else { -1. };
                for piece in &pieces {
                    let (corners, fade) = f(camera, black_box(piece), black_box(*flight), black_box(side));
                    sum += f64::from(corners[2][0] + corners[0][2] + fade);
                }
            }
            (start.elapsed(), black_box(sum))
        };
        // Warm both, then alternate to spread clock and cache effects.
        let _ = (run(reference), run(dust_corners_for_flight));
        let (mut original, mut changed) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
        let (mut original_sum, mut changed_sum) = (0., 0.);
        for _ in 0..5 {
            let (time, sum) = run(reference);
            original += time;
            original_sum = sum;
            let (time, sum) = run(dust_corners_for_flight);
            changed += time;
            changed_sum = sum;
        }
        assert_eq!(original_sum.to_bits(), changed_sum.to_bits(), "both compute the same corners");
        let per = |d: std::time::Duration| d.as_nanos() as f64 / (5 * FLIGHTS.len() * pieces.len()) as f64;
        eprintln!(
            "dust corners: original {:.1} ns/piece, changed {:.1} ns/piece ({:+.1}%)",
            per(original),
            per(changed),
            (per(changed) / per(original) - 1.) * 100.,
        );
    }
}

/// Every piece's vertices for this frame. `target` is the world's window
/// rectangle; captured rectangles are relative to it.
fn vertices(panes: &[Pane], scatter: &Scatter, clock: Clock, target: [f32; 4], camera: scatter::Camera, backing: f32) -> Vec<scatter::Vertex> {
    let progress = clock.progress();
    let side = clock.side(scatter.side);
    let origin = [target[0], target[1]];
    let size = [target[2].max(1.), target[3].max(1.)];
    let factor = transition_fade::backing_scale(progress);
    let piece = |seed: &Seed| {
        let pane = panes[seed.pane].rect;
        let [x, y, w, h] = shrink(seed.rect, pane, factor);
        let centre = [seed.rect[0] + seed.rect[2] * 0.5, seed.rect[1] + seed.rect[3] * 0.5];
        scatter::Piece {
            rect: [x + origin[0], y + origin[1], w, h],
            source: [
                (seed.rect[0] + origin[0]) * backing,
                (seed.rect[1] + origin[1]) * backing,
                seed.rect[2] * backing,
                seed.rect[3] * backing,
            ],
            rank: seed.rank,
            seed_at: seed.seed_at,
            sheet_uv: [centre[0] / size[0], centre[1] / size[1]],
        }
    };
    let mut out = Vec::with_capacity(scatter.dust.len() * 4 + scatter.letters.len() * 24);
    for seed in &scatter.dust {
        let piece = piece(seed);
        let (corners, fade) = dust_corners_for_flight(&camera, &piece, clock.flight(piece.rank), side);
        let [sx, sy, sw, sh] = piece.source;
        for (corner, [u, v]) in corners.into_iter().zip([[0., 0.], [1., 0.], [1., 1.], [0., 1.]]) {
            out.push(scatter::Vertex {
                eye: corner,
                fade,
                uv: [sx + u * sw, sy + v * sh],
                bounds: piece.source,
                ..Default::default()
            });
        }
    }
    for seed in &scatter.letters {
        let piece = piece(seed);
        let flight = clock.flight(piece.rank);
        out.extend(scatter::letter_vertices(&camera, &piece, flight, side));
    }
    // Spin and volume rays are already in the current eye. Only the
    // displaced positions need the lens used by the GPU piece pass.
    if let Some(view) = camera.view {
        for vertex in &mut out {
            vertex.eye = view.project(vertex.eye);
        }
    }
    out
}

#[cfg(not(native_metal))]
#[path = "session_scatter_wgpu.rs"]
mod wgpu_render;

#[cfg(not(native_metal))]
#[path = "layer_blur_wgpu.rs"]
mod layer_blur;

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) use layer_blur::sweep_targets;

#[cfg(not(native_metal))]
pub(crate) fn clear_wgpu_cache() {
    layer_blur::clear_cache();
    wgpu_render::clear_cache();
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn clear_wgpu_targets() {
    layer_blur::clear_targets();
    wgpu_render::clear_scratch();
}

#[cfg(native_metal)]
mod render {
    use super::scatter::{Camera, NEAR, Vertex};
    use metal::{CommandBufferRef, DepthStencilState, MTLResourceOptions, RenderPipelineState, Texture, TextureRef};
    use std::{cell::RefCell, collections::BTreeMap};

    struct Pipeline {
        state: RenderPipelineState,
        depth: DepthStencilState,
    }

    fn pipeline(device: &metal::DeviceRef) -> Result<Pipeline, String> {
        let library = device.new_library_with_source(include_str!("session_scatter.metal"), &metal::CompileOptions::new())?;
        let descriptor = metal::RenderPipelineDescriptor::new();
        descriptor.set_vertex_function(Some(library.get_function("piece_vertex", None)?.as_ref()));
        descriptor.set_fragment_function(Some(library.get_function("piece_ink", None)?.as_ref()));
        let color = descriptor.color_attachments().object_at(0).unwrap();
        color.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        color.set_blending_enabled(true);
        color.set_source_rgb_blend_factor(metal::MTLBlendFactor::One);
        color.set_source_alpha_blend_factor(metal::MTLBlendFactor::One);
        color.set_destination_rgb_blend_factor(metal::MTLBlendFactor::OneMinusSourceAlpha);
        color.set_destination_alpha_blend_factor(metal::MTLBlendFactor::OneMinusSourceAlpha);
        descriptor.set_depth_attachment_pixel_format(metal::MTLPixelFormat::Depth32Float);
        let state = device.new_render_pipeline_state(&descriptor)?;
        // cell_shatter draws with depth_draw_always: nearer pieces win.
        let depth = metal::DepthStencilDescriptor::new();
        depth.set_depth_compare_function(metal::MTLCompareFunction::LessEqual);
        depth.set_depth_write_enabled(true);
        Ok(Pipeline { state, depth: device.new_depth_stencil_state(&depth) })
    }

    pub fn draw(
        source: &TextureRef,
        commands: &CommandBufferRef,
        vertices: &[Vertex],
        camera: Camera,
        [bx, by, bw, bh]: [f32; 4],
        backing: f32,
        shared: Option<&super::FrameDepth<Texture>>,
        lens: Option<graffitty_scene_core::depth_blur::InkLens>,
        linear: bool,
    ) -> Option<Texture> {
        thread_local! {
            static PIPELINES: RefCell<BTreeMap<u64, Option<std::rc::Rc<Pipeline>>>> = RefCell::default();
        }
        let device = source.device();
        let pipeline = PIPELINES.with_borrow_mut(|cache| {
            cache
                .entry(device.registry_id())
                .or_insert_with(|| {
                    pipeline(device)
                        .inspect_err(|e| eprintln!("Session scatter pipeline: {e}"))
                        .ok()
                        .map(std::rc::Rc::new)
                })
                .clone()
        })?;
        let (width, height) = ((bw * backing).round().max(1.) as u64, (bh * backing).round().max(1.) as u64);
        let texture = |format, usage| {
            let target = metal::TextureDescriptor::new();
            target.set_pixel_format(format);
            target.set_width(width);
            target.set_height(height);
            target.set_storage_mode(metal::MTLStorageMode::Private);
            target.set_usage(usage);
            device.new_texture(&target)
        };
        let color = texture(
            metal::MTLPixelFormat::BGRA8Unorm,
            metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead,
        );
        let (depth, load) = super::FrameDepth::attachment(shared, [bx, by, bw, bh], || {
            texture(metal::MTLPixelFormat::Depth32Float, metal::MTLTextureUsage::RenderTarget)
        });
        let pass = metal::RenderPassDescriptor::new();
        let attachment = pass.color_attachments().object_at(0)?;
        attachment.set_texture(Some(&color));
        attachment.set_load_action(metal::MTLLoadAction::Clear);
        attachment.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
        attachment.set_store_action(metal::MTLStoreAction::Store);
        let depth_attachment = pass.depth_attachment()?;
        depth_attachment.set_texture(Some(&depth));
        depth_attachment.set_load_action(if load { metal::MTLLoadAction::Load } else { metal::MTLLoadAction::Clear });
        depth_attachment.set_clear_depth(1.);
        depth_attachment.set_store_action(if shared.is_some() { metal::MTLStoreAction::Store } else { metal::MTLStoreAction::DontCare });
        let encoder = commands.new_render_command_encoder(pass);
        encoder.set_label("Session switch letters and dust");
        if !vertices.is_empty() {
            // Clip space of this target, from FlightOverlay3D's lens.
            let g = camera.focal();
            let [ww, wh] = camera.window;
            #[repr(C)]
            struct Projection {
                lens: [f32; 4],
                range: [f32; 4],
                ink: [f32; 4],
            }
            let projection = Projection {
                lens: [2. * (ww * 0.5 - bx) / bw - 1., 2. * g / bw, 1. - 2. * (wh * 0.5 - by) / bh, 2. * g / bh],
                range: [NEAR, 1000., f32::from(linear), 0.],
                ink: super::ink_uniform(lens),
            };
            let mut indices = Vec::with_capacity(vertices.len() / 4 * 6);
            for quad in 0..(vertices.len() / 4) as u32 {
                let a = quad * 4;
                indices.extend([a, a + 1, a + 2, a, a + 2, a + 3]);
            }
            let options = MTLResourceOptions::StorageModeShared;
            let vertex_buffer = device.new_buffer_with_data(
                vertices.as_ptr().cast(),
                std::mem::size_of_val(vertices) as u64,
                options,
            );
            let index_buffer = device.new_buffer_with_data(
                indices.as_ptr().cast(),
                std::mem::size_of_val(indices.as_slice()) as u64,
                options,
            );
            encoder.set_render_pipeline_state(&pipeline.state);
            encoder.set_depth_stencil_state(&pipeline.depth);
            encoder.set_vertex_buffer(0, Some(&vertex_buffer), 0);
            encoder.set_vertex_bytes(
                1,
                std::mem::size_of::<Projection>() as u64,
                (&projection as *const Projection).cast(),
            );
            encoder.set_fragment_bytes(
                1,
                std::mem::size_of::<Projection>() as u64,
                (&projection as *const Projection).cast(),
            );
            encoder.set_fragment_texture(0, Some(source));
            encoder.draw_indexed_primitives(
                metal::MTLPrimitiveType::Triangle,
                indices.len() as u64,
                metal::MTLIndexType::UInt32,
                &index_buffer,
                0,
            );
        }
        encoder.end_encoding();
        Some(color)
    }

    /// Draw the world rectangle of `source` scaled about the zoom centre.
    pub fn zoom(source: &TextureRef, commands: &CommandBufferRef, [bx, by, bw, bh]: [f32; 4], zoom: super::ArrivalZoom, backing: f32, frosted_glass: Option<[f32; 4]>, cover: [f32; 4]) -> Option<Texture> {
        thread_local! {
            static PIPELINES: RefCell<BTreeMap<u64, Option<RenderPipelineState>>> = RefCell::default();
        }
        let device = source.device();
        let state = PIPELINES.with_borrow_mut(|cache| {
            cache.entry(device.registry_id()).or_insert_with(|| {
                let build = || -> Result<RenderPipelineState, String> {
                    let library = device.new_library_with_source(include_str!("session_scatter.metal"), &metal::CompileOptions::new())?;
                    let descriptor = metal::RenderPipelineDescriptor::new();
                    descriptor.set_vertex_function(Some(library.get_function("zoom_vertex", None)?.as_ref()));
                    descriptor.set_fragment_function(Some(library.get_function("zoom_ink", None)?.as_ref()));
                    descriptor.color_attachments().object_at(0).unwrap().set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
                    device.new_render_pipeline_state(&descriptor)
                };
                build().inspect_err(|e| eprintln!("Arrival zoom pipeline: {e}")).ok()
            }).clone()
        })?;
        let (width, height) = ((bw * backing).round().max(1.) as u64, (bh * backing).round().max(1.) as u64);
        let target = metal::TextureDescriptor::new();
        target.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        target.set_width(width);
        target.set_height(height);
        target.set_storage_mode(metal::MTLStorageMode::Private);
        target.set_usage(metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead);
        let color = device.new_texture(&target);
        let pass = metal::RenderPassDescriptor::new();
        let attachment = pass.color_attachments().object_at(0)?;
        attachment.set_texture(Some(&color));
        attachment.set_load_action(metal::MTLLoadAction::Clear);
        attachment.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
        attachment.set_store_action(metal::MTLStoreAction::Store);
        let encoder = commands.new_render_command_encoder(pass);
        encoder.set_render_pipeline_state(&state);
        let corner = |x: f32, y: f32| {
            let [px, py] = zoom.place([x - bx, y - by]);
            [px / bw * 2. - 1., 1. - py / bh * 2., x * backing, y * backing]
        };
        let uniforms: [[f32; 4]; 7] = [
            corner(bx, by),
            corner(bx + bw, by),
            corner(bx, by + bh),
            corner(bx + bw, by + bh),
            [zoom.opacity, zoom.blur, backing, f32::from(frosted_glass.is_some())],
            cover,
            frosted_glass.unwrap_or_default(),
        ];
        encoder.set_vertex_bytes(0, std::mem::size_of_val(&uniforms) as u64, uniforms.as_ptr().cast());
        encoder.set_fragment_bytes(0, std::mem::size_of_val(&uniforms) as u64, uniforms.as_ptr().cast());
        encoder.set_fragment_texture(0, Some(source));
        encoder.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
        encoder.end_encoding();
        Some(color)
    }

    #[cfg(test)]
    mod tests {
        use super::super::{Clock, Pane, Scatter, Value, scatter, vertices};
        use graffitty_terminal_core::sprite;

        fn texture(device: &metal::Device, width: u64, height: u64, pixels: &[u8]) -> metal::Texture {
            let descriptor = metal::TextureDescriptor::new();
            descriptor.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
            descriptor.set_width(width);
            descriptor.set_height(height);
            descriptor.set_storage_mode(metal::MTLStorageMode::Shared);
            descriptor.set_usage(metal::MTLTextureUsage::ShaderRead);
            let source = device.new_texture(&descriptor);
            source.replace_region(metal::MTLRegion::new_2d(0, 0, width, height), 0, pixels.as_ptr().cast(), width * 4);
            source
        }

        /// Draw `vertices` over `source`; the result's BGRA bytes.
        fn render(device: &metal::Device, source: &metal::Texture, vertices: &[scatter::Vertex], camera: scatter::Camera, target: [f32; 4]) -> Vec<u8> {
            let queue = device.new_command_queue();
            let commands = queue.new_command_buffer();
            let output = super::draw(source, commands, vertices, camera, target, 1., None, None, false).unwrap();
            pixels(device, commands, &output)
        }

        fn pixels(device: &metal::Device, commands: &metal::CommandBufferRef, output: &metal::Texture) -> Vec<u8> {
            let d = metal::TextureDescriptor::new();
            d.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
            d.set_width(output.width());
            d.set_height(output.height());
            d.set_storage_mode(metal::MTLStorageMode::Shared);
            let readable = device.new_texture(&d);
            let blit = commands.new_blit_command_encoder();
            blit.copy_from_texture(&output, 0, 0, metal::MTLOrigin { x: 0, y: 0, z: 0 },
                metal::MTLSize { width: output.width(), height: output.height(), depth: 1 },
                &readable, 0, 0, metal::MTLOrigin { x: 0, y: 0, z: 0 });
            blit.end_encoding();
            commands.commit();
            commands.wait_until_completed();
            let (w, h) = (readable.width(), readable.height());
            let mut out = vec![0_u8; (w * h * 4) as usize];
            readable.get_bytes(out.as_mut_ptr().cast(), w * 4, metal::MTLRegion::new_2d(0, 0, w, h), 0);
            out
        }

        fn ink_quad(camera: scatter::Camera, x: [f32; 2], y: [f32; 2], depth: f32, texel: usize) -> [scatter::Vertex; 4] {
            let k = depth / camera.focal();
            [[x[0], y[0]], [x[1], y[0]], [x[1], y[1]], [x[0], y[1]]].map(|[x, y]| scatter::Vertex {
                eye: [(x - 32.) * k, (32. - y) * k, -depth],
                uv: [texel as f32 + 0.5, 0.5],
                fade: 1.,
                ..Default::default()
            })
        }

        #[test]
        fn translucent_transition_ink_preserves_green_scenery_at_the_center() {
            let Some(device) = metal::Device::system_default() else { return };
            let camera = scatter::Camera::new([64., 64.]);
            let source = texture(&device, 2, 1, &[0, 255, 0, 255, 0, 0, 0, 71]);
            let mut pieces = ink_quad(camera, [0., 64.], [0., 64.], 4., 0).to_vec();
            pieces.extend(ink_quad(camera, [0., 64.], [0., 64.], 2., 1));
            let bytes = render(&device, &source, &pieces, camera, [0., 0., 64., 64.]);
            let i = (32 * 64 + 32) * 4;
            let [b, g, r, a] = bytes[i..i + 4] else { unreachable!() };
            assert!(g > 165 && r < 13 && b < 13);
            assert!(g.abs_diff(184) <= 1 && a == 255, "BGRA {:?}", &bytes[i..i + 4]);
        }

        #[test]
        fn translucent_ink_covers_the_magenta_occluder_across_the_overlap() {
            let Some(device) = metal::Device::system_default() else { return };
            let camera = scatter::Camera::new([64., 64.]);
            let source = texture(&device, 2, 1, &[255, 0, 255, 255, 0, 71, 0, 71]);
            let mut pieces = ink_quad(camera, [0., 64.], [0., 64.], 4., 0).to_vec();
            pieces.extend(ink_quad(camera, [8., 56.], [8., 56.], 2., 1));
            let bytes = render(&device, &source, &pieces, camera, [0., 0., 64., 64.]);
            assert_eq!(&bytes[..4], &[255, 0, 255, 255]);
            for y in [16, 24, 32, 40, 48] {
                for x in [16, 24, 32, 40, 48] {
                    let i = (64 * y + x) * 4;
                    let [b, g, r, a] = bytes[i..i + 4] else { unreachable!() };
                    assert!(b.abs_diff(184) <= 1 && r.abs_diff(184) <= 1 && g > 20 && a == 255,
                        "occluder at ({x},{y}): {:?}", &bytes[i..i + 4]);
                }
            }
        }

        #[test]
        fn transition_ink_covers_the_box_only_inside_its_three_pieces() {
            let Some(device) = metal::Device::system_default() else { return };
            let camera = scatter::Camera::new([64., 64.]);
            let colors = [[255, 0, 255, 255], [255, 0, 0, 255], [0, 255, 0, 255], [0, 128, 255, 255]];
            let source = texture(&device, 4, 1, &colors.concat());
            let mut pieces = ink_quad(camera, [4., 60.], [4., 60.], 4., 0).to_vec();
            let target = [0., 0., 64., 64.];
            // Submit the farther wall last so only the depth test can hide it behind the box.
            let mut control = pieces.clone();
            control.extend(ink_quad(camera, [26., 38.], [0., 64.], 6., 2));
            let inactive = render(&device, &source, &control, camera, target);
            for (i, left) in [8., 26., 44.].into_iter().enumerate() {
                pieces.extend(ink_quad(camera, [left, left + 12.], [24., 40.], 2., i + 1));
            }
            let active = render(&device, &source, &pieces, camera, target);
            let pixel = |data: &[u8], x: usize, y: usize| -> [u8; 4] {
                let i = (64 * y + x) * 4;
                data[i..i + 4].try_into().unwrap()
            };
            assert_eq!(pixel(&inactive, 32, 32), colors[0]);
            assert_eq!(pixel(&inactive, 32, 2), colors[2]);
            for (x, color) in [(14, 1), (32, 2), (50, 3), (23, 0)] {
                assert_eq!(pixel(&active, x, 32), colors[color]);
            }
            assert_eq!(pixel(&active, 1, 1), pixel(&inactive, 1, 1));
        }

        #[test]
        fn acrylic_follows_the_cover_without_dimming_exposed_pixels() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let mut ink = vec![0; 64 * 32 * 4];
            for y in 0..32 {
                for x in [12, 48] {
                    let i = (y * 64 + x) * 4;
                    ink[i..i + 4].fill(255);
                }
            }
            let source = texture(&device, 64, 32, &ink);
            for edge in [24., 56., 24.] {
                let commands = queue.new_command_buffer();
                let zoom = super::super::ArrivalZoom {
                    ratio: 1., opacity: 0.38, center: Some([32., 16.]), blur: 6.,
                };
                let output = super::zoom(&source, commands, [0., 0., 64., 32.], zoom,
                    1., Some([0.; 4]), [0., 0., edge, 32.]).unwrap();
                let result = pixels(&device, commands, &output);
                let alpha = |x: usize| result[(16 * 64 + x) * 4 + 3];
                assert!(alpha(12) < 100 && alpha(13) > 0);
                if edge < 48. {
                    assert_eq!((alpha(48), alpha(49)), (255, 0));
                } else {
                    assert!(alpha(48) < 100 && alpha(49) > 0);
                }
            }
        }

        #[test]
        fn glass_preserves_exposed_pixels_at_both_display_scales() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            for scale in [1_usize, 2] {
                let (w, h) = (96 * scale, 48 * scale);
                let mut ink = vec![255; w * h * 4];
                for (i, pixel) in ink.chunks_exact_mut(4).enumerate() {
                    pixel[..3].fill(if i % w / scale % 6 == 0 { 160 } else { 25 });
                }
                let source = texture(&device, w as u64, h as u64, &ink);
                for right in [40, 72, 40] {
                    let commands = queue.new_command_buffer();
                    let zoom = super::super::ArrivalZoom {
                        ratio: 1., opacity: 0.38, center: None, blur: 6.,
                    };
                    let cover = [8, 5, right - 8, 38].map(|v| (v * scale) as f32);
                    let output = super::zoom(&source, commands, [0., 0., 96., 48.],
                        zoom, scale as f32, Some([0.; 4]), cover).unwrap();
                    let result = pixels(&device, commands, &output);
                    for (i, pixel) in result.chunks_exact(4).enumerate() {
                        let (x, y) = (i % w / scale, i / w / scale);
                        if !(8..right).contains(&x) || !(5..43).contains(&y) {
                            assert_eq!(pixel, &ink[i * 4..i * 4 + 4]);
                        }
                    }
                    let alpha = result[(w * (h / 2) + 24 * scale) * 4 + 3];
                    assert!(alpha.abs_diff(97) <= 1);
                }
            }
        }

        #[test]
        fn arrival_depth_blur_matches_reference_edge_width_across_scales_and_ratios() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let (w, h) = (256usize, 64usize);
            let mut ink = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let v = if x >= 128 { 255u8 } else { 0u8 };
                    let i = (y * w + x) * 4;
                    ink[i..i + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            let source = texture(&device, w as u64, h as u64, &ink);
            let edge_width = |row: &[u8]| -> f32 {
                let cross = |target: f32| -> f32 {
                    for i in 0..row.len() - 1 {
                        let a = f32::from(row[i]) / 255.;
                        let b = f32::from(row[i + 1]) / 255.;
                        if a <= target && b >= target {
                            return i as f32 + 0.5 + (target - a) / (b - a).max(1e-6);
                        }
                    }
                    f32::NAN
                };
                cross(0.9) - cross(0.1)
            };
            // Screen-space blur radius in physical device px must stay invariant
            // across display backing scales (1x, 2x) and arrival zoom ratios (0.5, 1.0).
            for (ratio, blur, expected_width) in [
                (1.0_f32, 2.0_f32, 2.35_f32),
                (1.0, 6.0, 6.35),
                (1.0, 12.0, 12.35),
                (0.5, 6.0, 6.35),
                (0.5, 12.0, 12.35),
            ] {
                for backing in [1.0_f32, 2.0] {
                    let commands = queue.new_command_buffer();
                    let bw = w as f32 / backing;
                    let bh = h as f32 / backing;
                    let zoom = super::super::ArrivalZoom {
                        ratio,
                        opacity: 1.,
                        center: Some([bw * 0.5, bh * 0.5]),
                        blur,
                    };
                    let output = super::zoom(&source, commands, [0., 0., bw, bh], zoom, backing, None, [0.; 4]).unwrap();
                    let result = pixels(&device, commands, &output);
                    let row: Vec<u8> = (0..w).map(|x| result[((h / 2) * w + x) * 4 + 2]).collect();
                    let width = edge_width(&row);
                    assert!(
                        (width - expected_width).abs() <= 0.2,
                        "ratio={ratio} blur={blur} backing={backing}: width={width} vs {expected_width}"
                    );
                }
            }
        }

        /// `zoom_ink` on a sheet inside a poisoned capture: whatever lies beside the
        /// sheet never reaches the output, nothing draws beside the zoomed sheet,
        /// and every pixel stays within the tie bounds. [20, 10] is the anchor whose
        /// samples and taps land exactly on the sheet edge; exact parity is not
        /// claimed for those ties, only the bound.
        #[test]
        fn arrival_zoom_ignores_poison_beside_the_sheet_within_reference_tie_bounds() {
            const SHEET: [usize; 4] = [40, 24, 128, 48];
            const CAPTURE: [usize; 2] = [192, 96];
            const TIE: f32 = 1e-2;
            // BGRA8 output; Metal filtering and 8-bit rounding (not yet tuned on a device).
            const RED: usize = 2;
            const ALPHA: usize = 3;
            const LIMIT: f32 = 3.0;
        /// The panel reference with every geometric tie - a sample or tap within `TIE`
        /// of the panel edge - decided one way: `include` reads the edge texel,
        /// otherwise zero (a tied pixel stays transparent). Ink is never negative, so
        /// whichever way a GPU rounds each tie, its result lies between the two. Also
        /// returns the tie count and the smallest distance of an untied sample or tap
        /// from the edge.
        fn reference_tie_bound(panel: &[f32], [w, h]: [usize; 2], region: [f32; 4], blur: f32, include: bool) -> (Vec<f32>, usize, f32) {
            use graffitty_scene_core::depth_blur::{depth_blur_active, depth_blur_mix, GAUSSIAN_5_WEIGHTS};
            let (wf, hf) = (w as f32, h as f32);
            let edge_distance = |x: f32, y: f32| x.abs().min((x - wf).abs()).min(y.abs()).min((y - hf).abs());
            let bilinear = |x: f32, y: f32| {
                let (fx, fy) = (x - 0.5, y - 0.5);
                let (x0, y0) = (fx.floor(), fy.floor());
                let (tx, ty) = (fx - x0, fy - y0);
                let at = |ix: f32, iy: f32| panel[(iy.clamp(0.0, hf - 1.0) as usize) * w + ix.clamp(0.0, wf - 1.0) as usize];
                let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1.0, y0) * tx;
                let bottom = at(x0, y0 + 1.0) * (1.0 - tx) + at(x0 + 1.0, y0 + 1.0) * tx;
                top * (1.0 - ty) + bottom * ty
            };
            let (mut ties, mut untied) = (0, f32::INFINITY);
            let mut read = |x: f32, y: f32| -> f32 {
                let outside = x < 0.0 || y < 0.0 || x > wf || y > hf;
                let d = edge_distance(x, y);
                if d > TIE {
                    untied = untied.min(d);
                    return if outside { 0.0 } else { bilinear(x, y) };
                }
                ties += 1;
                if include { bilinear(x.clamp(0.0, wf), y.clamp(0.0, hf)) } else { 0.0 }
            };
            let (tex_x, tex_y) = (region[2] / wf, region[3] / hf);
            let reach = if depth_blur_active(blur) { 0.5 * blur } else { 0.0 };
            let mix = depth_blur_mix(blur);
            let mut out = vec![0.0; w * h];
            for y in 0..h {
                for x in 0..w {
                    let px = region[0] + (x as f32 + 0.5) * tex_x;
                    let py = region[1] + (y as f32 + 0.5) * tex_y;
                    let sharp = read(px, py);
                    let on_panel = if edge_distance(px, py) <= TIE { include } else { px >= 0.0 && py >= 0.0 && px <= wf && py <= hf };
                    if !on_panel {
                        continue;
                    }
                    let mut sum = 0.0;
                    for (ky, wy) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                        for (kx, wx) in GAUSSIAN_5_WEIGHTS.iter().enumerate() {
                            let (ox, oy) = ((kx as f32 - 2.0) * reach * tex_x, (ky as f32 - 2.0) * reach * tex_y);
                            sum += wx * wy * read(px + ox, py + oy);
                        }
                    }
                    out[y * w + x] = sharp * (1.0 - mix) + sum * mix;
                }
            }
            (out, ties, untied)
        }

            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let sheet_ink = |x: usize, y: usize| -> u8 { if x >= SHEET[2] / 2 || y >= SHEET[3] * 2 / 3 { 255 } else { 26 } };
            let capture = |poison: u8| {
                let mut bytes = Vec::with_capacity(CAPTURE[0] * CAPTURE[1] * 4);
                for y in 0..CAPTURE[1] {
                    for x in 0..CAPTURE[0] {
                        let on_sheet = (SHEET[0]..SHEET[0] + SHEET[2]).contains(&x) && (SHEET[1]..SHEET[1] + SHEET[3]).contains(&y);
                        let v = if on_sheet { sheet_ink(x - SHEET[0], y - SHEET[1]) } else { poison };
                        bytes.extend_from_slice(&[v, v, v, 255]);
                    }
                }
                texture(&device, CAPTURE[0] as u64, CAPTURE[1] as u64, &bytes)
            };
            let (bright, dark) = (capture(255), capture(0));
            let bounds = SHEET.map(|v| v as f32);
            let run = |source: &metal::Texture, center: [f32; 2], ratio: f32, blur: f32| {
                let commands = queue.new_command_buffer();
                let zoom = super::super::ArrivalZoom { ratio, opacity: 1., center: Some(center), blur };
                let output = super::zoom(source, commands, bounds, zoom, 1., None, [0.; 4]).unwrap();
                pixels(&device, commands, &output)
            };
            let (w, h) = (SHEET[2], SHEET[3]);
            let ink_panel: Vec<f32> = (0..h).flat_map(|y| (0..w).map(move |x| f32::from(sheet_ink(x, y)) / 255.0)).collect();
            let alpha_panel = vec![1.0; w * h];
            let local = [0.0, 0.0, w as f32, h as f32];
            let mut tied_cases = Vec::new();
            // [20, 10] ties at ratio 0.75 (a whole edge row samples y = 48 exactly);
            // the others keep every sample and tap >= 0.07 texel off the edge.
            for center in [[20.0_f32, 10.0], [40.0, 20.0], [12.04, 8.04]] {
                for ratio in [0.5_f32, 0.75, 1.0] {
                    let panel_region = graffitty_scene_core::depth_blur::zoom_source_region(local, center, ratio, 1.0);
                    for blur in [0.3_f32, 0.85, 2.0, 6.0] {
                        let case = format!("center={center:?} ratio={ratio} blur={blur}");
                        let (a, b) = (run(&bright, center, ratio, blur), run(&dark, center, ratio, blur));
                        assert!(a == b, "{case}: capture texels beside the sheet reached the output");
                        let (ink_lo, ties, untied) = reference_tie_bound(&ink_panel, [w, h], panel_region, blur, false);
                        let (ink_hi, ..) = reference_tie_bound(&ink_panel, [w, h], panel_region, blur, true);
                        let (alpha_lo, ..) = reference_tie_bound(&alpha_panel, [w, h], panel_region, blur, false);
                        let (alpha_hi, ..) = reference_tie_bound(&alpha_panel, [w, h], panel_region, blur, true);
                        // Ties and non-ties stay apart by far more than GPU interpolation error.
                        assert!(untied > 5.0 * TIE, "{case}: an untied tap sits {untied} texel from the edge");
                        if ties > 0 {
                            tied_cases.push((center, ratio, blur));
                        }
                        let (mut beside, mut drawn) = (0, 0);
                        for i in 0..w * h {
                            let px = &a[i * 4..i * 4 + 4];
                            let x = panel_region[0] + ((i % w) as f32 + 0.5) * panel_region[2] / w as f32;
                            let y = panel_region[1] + ((i / w) as f32 + 0.5) * panel_region[3] / h as f32;
                            if x < -TIE || y < -TIE || x > local[2] + TIE || y > local[3] + TIE {
                                beside += usize::from(px != [0, 0, 0, 0]);
                                continue;
                            }
                            drawn += usize::from(px[ALPHA] > 0);
                            for (channel, lo, hi) in [(RED, &ink_lo, &ink_hi), (ALPHA, &alpha_lo, &alpha_hi)] {
                                let v = f32::from(px[channel]);
                                let (lo, hi) = (lo[i] * 255.0 - LIMIT, hi[i] * 255.0 + LIMIT);
                                assert!(v >= lo && v <= hi, "{case}: pixel {i} channel {channel} = {v} outside [{lo:.1}, {hi:.1}]");
                            }
                        }
                        assert_eq!(beside, 0, "{case}: drew a halo or capture texels beside the zoomed sheet");
                        assert!(drawn > 0, "{case}: the sheet drew nothing");
                    }
                }
            }
            // The regression keeps covering the original tie failures.
            for (ratio, blur) in [(0.75, 0.3), (0.75, 6.0)] {
                assert!(tied_cases.contains(&([20.0, 10.0], ratio, blur)), "[20, 10] ratio {ratio} blur {blur} no longer ties");
            }
        }

        /// Renders the departure at a few moments over synthetic glyphs.
        /// Set GRAFFITTY_SCATTER_FRAMES to a folder to keep the PNGs.
        #[test]
        fn nearer_flight_wins_in_either_draw_order() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let source = texture(&device, 1, 1, &[255; 4]);
            let camera = scatter::Camera::new([16., 16.]);
            let target = [0., 0., 16., 16.];
            let quad = |z: f32| {
                [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[x, y]| scatter::Vertex {
                    eye: [x * z, y * z, -z],
                    uv: [0.5, 0.5],
                    fade: 1.,
                    ..Default::default()
                })
            };
            for (first, second, expected_alpha) in [(2., 4., 0), (4., 2., 255)] {
                let frame = super::super::FrameDepth::default();
                let commands = queue.new_command_buffer();
                let draw = |z| super::draw(&source, commands, &quad(z), camera, target, 1., Some(&frame), None, false).unwrap();
                let _first = draw(first);
                let second_layer = draw(second);
                let bytes = pixels(&device, commands, &second_layer);
                assert_eq!(bytes[(8 * 16 + 8) * 4 + 3], expected_alpha);
            }
        }

        #[test]
        fn scatter_lens_keeps_focus_sharp_and_softens_near_ink() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let camera = scatter::Camera::new([32., 32.]);
            let target = [0., 0., 32., 32.];
            let mut data = vec![0; 32 * 32 * 4];
            for row in data.chunks_exact_mut(32 * 4) {
                row[..16 * 4].fill(255);
            }
            let source = texture(&device, 32, 32, &data);
            let lens = graffitty_scene_core::depth_blur::InkLens {
                focus: 4., radius: 8., depth_range: 1., minimum: 0., limit: 24.,
            };
            let draw = |z: f32, optics| {
                let quad = [[0., 0.], [32., 0.], [32., 32.], [0., 32.]].map(|[x, y]| {
                    let k = z / camera.focal();
                    scatter::Vertex {
                        eye: [(x - 16.) * k, (16. - y) * k, -z],
                        uv: [x, y], fade: 1., ..Default::default()
                    }
                });
                let commands = queue.new_command_buffer();
                let out = super::draw(&source, commands, &quad, camera, target, 1., None, optics, false).unwrap();
                pixels(&device, commands, &out)
            };
            let sharp = draw(4., None);
            assert_eq!(sharp, draw(4., Some(lens)));
            let near = draw(2., Some(lens));
            let edge = (16 * 32 + 16) * 4 + 3;
            assert_eq!(sharp[edge], 0);
            assert!(near[edge] > 0 && near[edge] < 255);
        }

        #[test]
        fn departure_renders_letters_and_dust() {
            let Some(device) = metal::Device::system_default() else { return };
            super::pipeline(&device).expect("the scatter shader compiles");
            let (width, height) = (960_u64, 600_u64);
            let tab_bar = 40.;
            // One pane: a grid of 11 × 24 cells with a few lines of "text".
            let cell = [11., 24.];
            let mut cells = Vec::new();
            for row in 0..18 {
                let length = [60, 34, 72, 12, 48, 80, 20, 66][row as usize % 8];
                for column in 0..length {
                    if (column * 7 + row * 3) % 9 != 0 {
                        cells.push(scatter::Cell::new(column, row, 1));
                    }
                }
            }
            let pane = Pane::fixture([20., 10., 920., 540.], [32., 48.], cell, [896., 490.]);
            // Ink: a glyph-like stroke box in every occupied cell.
            let mut pixels = vec![0_u8; (width * height * 4) as usize];
            for c in &cells {
                let x0 = (pane.grid[0] + c.column as f32 * cell[0]) as usize;
                let y0 = (pane.grid[1] + tab_bar + c.row as f32 * cell[1]) as usize;
                for y in y0 + 5..y0 + 19 {
                    for x in x0 + 2..x0 + 9 {
                        let stroke = x == x0 + 2 || x == x0 + 8 || y == y0 + 5 || y == y0 + 18 || y == y0 + 11;
                        if stroke {
                            let at = (y * width as usize + x) * 4;
                            let hue = (c.row * 40 % 255) as u8;
                            pixels[at..at + 4].copy_from_slice(&[255, 200, hue, 255]);
                        }
                    }
                }
            }
            let source = texture(&device, width, height, &pixels);
            let cuts = vec![(cells.clone(), cells.len())];
            let panes = [pane];
            let scatter = Scatter::build(&panes, &cuts, 1., &Value::Null, false, 1.);
            assert!(!scatter.letters.is_empty() && !scatter.dust.is_empty());
            let camera = scatter::Camera::new([width as f32, height as f32]);
            let target = [0., tab_bar, width as f32, height as f32 - tab_bar];
            let folder = std::env::var_os("GRAFFITTY_SCATTER_FRAMES").map(std::path::PathBuf::from);
            let mut coverage = Vec::new();
            for seconds in [0.0_f32, 0.15, 0.3, 0.5, 0.8, 1.2, 1.5] {
                let progress = seconds / scatter::DEPARTURE;
                let out = render(&device, &source, &vertices(&panes, &scatter, Clock::Departure(progress), target, camera, 1.), camera, target);
                coverage.push(out.chunks(4).filter(|p| p[3] > 8).count());
                if let Some(folder) = &folder {
                    // BGRA premultiplied over a dark backdrop, for viewing.
                    let rgb: Vec<u8> = out.chunks(4).flat_map(|p| {
                        let a = p[3] as f32 / 255.;
                        let bg = 30. * (1. - a);
                        [(p[2] as f32 + bg) as u8, (p[1] as f32 + bg) as u8, (p[0] as f32 + bg) as u8]
                    }).collect();
                    image::RgbImage::from_raw(width as u32, (height as f32 - tab_bar) as u32, rgb).unwrap()
                        .save(folder.join(format!("departure-{:04}ms.png", (seconds * 1000.) as u32))).unwrap();
                }
            }
            // Assembled at rest, still flying at 0.8 s, every cohort past
            // the eye by 1.2 s (the last flies 0.78 of its 1.5 depth).
            assert!(coverage[0] > 0 && coverage[4] > 0);
            assert_eq!(coverage[5], 0);
            assert_eq!(coverage[6], 0);
        }

        /// The terminal's own box-drawing geometry, rasterized on the CPU.
        struct Pixels<'a> {
            data: &'a mut [u8],
            width: usize,
        }

        impl sprite::Canvas for Pixels<'_> {
            fn rect(&mut self, [x, y, w, h]: [f32; 4], c: sprite::Color) {
                for py in y as usize..(y + h) as usize {
                    for px in x as usize..(x + w) as usize {
                        let at = (py * self.width + px) * 4;
                        let a = c.a;
                        self.data[at..at + 4].copy_from_slice(&[(c.b * a * 255.) as u8, (c.g * a * 255.) as u8, (c.r * a * 255.) as u8, (a * 255.) as u8]);
                    }
                }
            }
            fn polygon(&mut self, _: &[(f32, f32)], _: sprite::Color) {
                unreachable!("┼ is drawn with rectangles");
            }
            fn stroke(&mut self, _: &[(f32, f32)], _: sprite::Color, _: f32) {
                unreachable!("┼ is drawn with rectangles");
            }
        }

        /// A box-drawing cell is geometry, not a font glyph: its cut flies
        /// carrying exactly the shape the terminal drew.
        #[test]
        fn box_drawing_cell_flies_as_its_drawn_shape() {
            let Some(device) = metal::Device::system_default() else { return };
            let (width, height) = (400_u64, 300_u64);
            let tab_bar = 40.;
            let cell = [11., 24.];
            let mut pane = Pane::fixture([20., 10., 300., 200.], [32., 48.], cell, [276., 150.]);
            pane.window_grid = [32., 48. + tab_bar];
            pane.occupied = vec![(3, 2, 1, '┼' as u32)];
            // No glyph ink: a sprite cell is its own cut.
            let cuts = vec![pane.cuts(&[], 1.)];
            assert_eq!(cuts[0].0, [scatter::Cell::new(3, 2, 1)]);
            let mut pixels = vec![0_u8; (width * height * 4) as usize];
            let [x, y] = [pane.window_grid[0] + 3. * cell[0], pane.window_grid[1] + 2. * cell[1]];
            sprite::draw(
                &mut Pixels { data: &mut pixels, width: width as usize },
                sprite::Cell { x, y, w: cell[0], h: cell[1] },
                sprite::Color { r: 0., g: 1., b: 0., a: 1. },
                2.,
                '┼' as u32,
            );
            let drawn: Vec<usize> = (0..(width * height) as usize).filter(|i| pixels[i * 4 + 3] > 0).collect();
            assert!(!drawn.is_empty() && drawn.len() < (cell[0] * cell[1]) as usize, "┼ is strokes, not a filled cell");
            let source = texture(&device, width, height, &pixels);
            let panes = [pane];
            let settings = serde_json::json!({"fly_ratio_sparse": 1.0, "fly_ratio_dense": 1.0});
            let scatter = Scatter::build(&panes, &cuts, 1., &settings, false, 1.);
            assert_eq!((scatter.letters.len(), scatter.dust.len()), (1, 0));
            let camera = scatter::Camera::new([width as f32, height as f32]);
            let target = [0., tab_bar, width as f32, height as f32 - tab_bar];
            // At rest the piece shows the shape pixel for pixel.
            let rest = render(&device, &source, &vertices(&panes, &scatter, Clock::Departure(0.), target, camera, 1.), camera, target);
            let window_at = |i: usize| ((i / width as usize) - tab_bar as usize) * width as usize + i % width as usize;
            for i in 0..(width * height) as usize {
                let (sy, sx) = (i / width as usize, i % width as usize);
                if (sy as f32) < tab_bar {
                    continue;
                }
                let out = &rest[window_at(i) * 4..window_at(i) * 4 + 4];
                assert!((out[3] as i32 - pixels[i * 4 + 3] as i32).abs() <= 2, "alpha at {sx},{sy}");
            }
            // In flight it is still green strokes, wherever it went; and the
            // Fly Away and In's arrival carries the same pixels.
            let whole = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
            for vertices in [
                vertices(&panes, &scatter, Clock::Departure(0.2), target, camera, 1.),
                vertices(&panes, &whole, Clock::Arrival(0.3), target, camera, 1.),
            ] {
                let out = render(&device, &source, &vertices, camera, target);
                let inked: Vec<&[u8]> = out.chunks(4).filter(|p| p[3] > 32).collect();
                assert!(!inked.is_empty());
                assert!(inked.iter().all(|p| p[1] >= p[0] && p[1] >= p[2]), "only the green shape flies");
                assert!(inked.len() < (cell[0] * cell[1] * 4.) as usize);
            }
        }

        /// On Metal: 16×16 dense grid capped to 12 multiline blocks preserves
        /// coloured, dim (`α = 0.45`) and antialiased ink across 3D departure,
        /// 3D arrival (both `linear=false` and `linear=true`), and 2D arrival
        /// handoff (`render::zoom`).
        #[test]
        fn colored_dim_antialiased_ink_matches_live_on_3d_departure_arrival_and_2d_handoff() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let decode = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            let encode = |l: f32| {
                let l = l.max(0.);
                if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
            };
            let to_u8 = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
            let palette: [([f32; 3], f32); 4] = [
                ([0x80 as f32 / 255., 0xb9 as f32 / 255., 0xad as f32 / 255.], 1.0),
                ([0xff as f32 / 255., 0xd4 as f32 / 255., 0x7a as f32 / 255.], 0.45),
                ([0x86 as f32 / 255., 0xa8 as f32 / 255., 0xff as f32 / 255.], 1.0),
                ([0xd8 as f32 / 255., 0xda as f32 / 255., 0xde as f32 / 255.], 0.45),
            ];

            const SIZE: usize = 256;
            let pane = Pane::fixture([0., 0., 256., 256.], [0., 0.], [16., 16.], [256., 256.]);
            let cells: Vec<_> = (0..16).flat_map(|y| (0..16).map(move |x| scatter::Cell::new(x, y, 1))).collect();
            let panes = [pane];
            let cuts = vec![(cells.clone(), cells.len())];
            let settings = serde_json::json!({"max_blocks": 12});
            let built = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
            assert!(built.letters.len() <= 12 && built.dust.is_empty());
            assert!(built.letters.iter().any(|s| s.rect[3] > 16.5));

            let camera = scatter::Camera::new([SIZE as f32, SIZE as f32]);
            let target = [0., 0., SIZE as f32, SIZE as f32];
            let check_rgba = |label: &str, reference: &[u8], got: &[u8]| {
                let (mut count, mut max_err, mut sum_err) = (0usize, 0.0_f32, 0.0_f64);
                for (a, b) in reference.chunks_exact(4).zip(got.chunks_exact(4)) {
                    if a[3].max(b[3]) < 3 {
                        continue;
                    }
                    let err = (0..4).map(|c| f32::from(a[c].abs_diff(b[c])) / 255.).fold(0.0_f32, f32::max);
                    max_err = max_err.max(err);
                    sum_err += f64::from(err);
                    count += 1;
                }
                let mean = sum_err / count.max(1) as f64;
                assert!(
                    count > 1000 && max_err < 0.012 && mean < 0.002,
                    "{label}: count={count}, max={max_err:.6}, mean={mean:.6}",
                );
            };

            for linear in [false, true] {
                let mut data = vec![0_u8; SIZE * SIZE * 4];
                for (band, &(rgb, base_a)) in palette.iter().enumerate() {
                    let y0 = band * 60 + 8;
                    for y in y0..y0 + 44 {
                        for x in 16..240 {
                            let dx = (x - 16).min(239 - x).min(3) as f32 / 3.;
                            let dy = (y - y0).min(y0 + 43 - y).min(3) as f32 / 3.;
                            let a = base_a * dx.min(dy).clamp(0.15, 1.);
                            let out = rgb.map(|c| if linear { encode(decode(c) * a) } else { c * a });
                            let at = (y * SIZE + x) * 4;
                            data[at..at + 4].copy_from_slice(&[to_u8(out[2]), to_u8(out[1]), to_u8(out[0]), to_u8(a)]);
                        }
                    }
                }
                let source = texture(&device, SIZE as u64, SIZE as u64, &data);
                for (label, clock) in [("3D departure", Clock::Departure(0.)), ("3D arrival", Clock::Arrival(0.))] {
                    let verts = vertices(&panes, &built, clock, target, camera, 1.);
                    let commands = queue.new_command_buffer();
                    let out = super::draw(&source, commands, &verts, camera, target, 1., None, None, linear).unwrap();
                    let got = pixels(&device, commands, &out);
                    check_rgba(&format!("{label} linear={linear}"), &data, &got);
                }
                let commands = queue.new_command_buffer();
                let zoom = super::super::ArrivalZoom { ratio: 1., opacity: 1., center: Some([128., 128.]), blur: 0. };
                let out = super::zoom(&source, commands, target, zoom, 1., None, [0.; 4]).unwrap();
                let got = pixels(&device, commands, &out);
                check_rgba(&format!("2D arrival linear={linear}"), &data, &got);
            }
        }

        /// Part B on Metal: 3D prism volume matches flat quads at rest and
        /// landing, shades tumbling side faces (`0.55`), blocks adjacent red
        /// neighbour leaks, and clips behind the near plane while still fully
        /// opaque (`flight = 0.79`).
        #[test]
        fn letter_prism_shades_sides_clamps_neighbors_and_clips_past_eye() {
            let Some(device) = metal::Device::system_default() else { return };
            const SRC: usize = 256;
            const VIEW: usize = 512;
            let mut data = vec![0_u8; SRC * SRC * 4];
            for (x0, y0, w, h) in [(72, 40, 32, 176), (72, 40, 116, 32), (72, 104, 88, 32)] {
                for y in y0..y0 + h {
                    for x in x0..x0 + w {
                        let at = (y * SRC + x) * 4;
                        data[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
            for y in 0..SRC {
                for x in 128..SRC {
                    let at = (y * SRC + x) * 4;
                    data[at..at + 4].copy_from_slice(&[0, 0, 255, 255]);
                }
            }
            let source = texture(&device, SRC as u64, SRC as u64, &data);
            let camera = scatter::Camera::new([VIEW as f32, VIEW as f32]);
            let target = [0., 0., VIEW as f32, VIEW as f32];
            let piece = scatter::Piece {
                rect: [192., 192., 64., 128.],
                source: [0., 0., 128., 256.],
                rank: 0.,
                seed_at: [0.25, 0.5],
                sheet_uv: [0.375, 0.5],
            };
            let shaded_pixels = |buf: &[u8]| -> i32 {
                buf.chunks_exact(4).filter(|p| p[3] > 230 && p[2] > 38 && p[2] < 217).count() as i32
            };

            let rest_verts = scatter::letter_vertices(&camera, &piece, 0., 1.);
            let flat = render(&device, &source, &rest_verts[..4], camera, target);
            let rest = render(&device, &source, &rest_verts, camera, target);
            assert_eq!(flat, rest, "volume leaves assembled text pixel-identical");

            let mut best_sides = 0_i32;
            let mut leaked = 0usize;
            for flight in [0.1_f32, 0.2, 0.3, 0.4] {
                let volume_verts = scatter::letter_vertices(&camera, &piece, flight, 1.);
                let mut face_verts = volume_verts[..4].to_vec();
                for v in &mut face_verts {
                    v.volume_depth = 0.;
                }
                let face = render(&device, &source, &face_verts, camera, target);
                let volume = render(&device, &source, &volume_verts, camera, target);
                for p in volume.chunks_exact(4) {
                    if p[3] > 25 && i32::from(p[2]) > i32::from(p[1]) + 51 {
                        leaked += 1;
                    }
                }
                best_sides = best_sides.max(shaded_pixels(&volume) - shaded_pixels(&face));
            }
            assert_eq!(leaked, 0, "moving text never samples neighbouring red run");
            assert!(best_sides > 50, "tumbling stroke has visible shaded side faces: {best_sides}");

            assert_eq!(scatter::opacity(0.79), 1., "flight 0.79 is still fully opaque");
            let past_eye = render(&device, &source, &scatter::letter_vertices(&camera, &piece, 0.79, 1.), camera, target);
            let visible = past_eye.chunks_exact(4).filter(|p| p[3] > 2).count();
            assert_eq!(visible, 0, "geometry is clipped out of view before opacity fades: {visible}");

            let landed = render(&device, &source, &rest_verts, camera, target);
            assert_eq!(flat, landed, "landing removes extra faces without changing text");
        }

        /// 's glyph-layer check on Metal: magenta departure text renders
        /// intact at `Clock::Departure(0.)` (> 100 magenta pixels) and
        /// leaves zero magenta or alpha pixels at `Clock::Departure(1.)`.
        #[test]
        fn magenta_departure_renders_at_rest_and_leaves_zero_residual_ink_at_one() {
            let Some(device) = metal::Device::system_default() else { return };
            const WIDTH: usize = 512;
            const HEIGHT: usize = 256;
            let cell = [10., 20.];
            let pane = Pane::fixture([16., 16., 480., 224.], [24., 32.], cell, [460., 180.]);
            let mut cells = Vec::new();
            let mut data = vec![0_u8; WIDTH * HEIGHT * 4];
            for col in 0..42_i32 {
                cells.push(scatter::Cell::new(col, 0, 1));
                let x0 = (pane.grid[0] + col as f32 * cell[0]) as usize;
                let y0 = pane.grid[1] as usize;
                for y in y0 + 4..y0 + 16 {
                    for x in x0 + 2..x0 + 8 {
                        let at = (y * WIDTH + x) * 4;
                        data[at..at + 4].copy_from_slice(&[255, 0, 255, 255]);
                    }
                }
            }
            let source = texture(&device, WIDTH as u64, HEIGHT as u64, &data);
            let panes = [pane];
            let cuts = vec![(cells.clone(), cells.len())];
            let built = Scatter::build(&panes, &cuts, 1., &Value::Null, false, 1.);
            let camera = scatter::Camera::new([WIDTH as f32, HEIGHT as f32]);
            let target = [0., 0., WIDTH as f32, HEIGHT as f32];
            let count_magenta = |buf: &[u8]| {
                buf.chunks_exact(4).filter(|p| p[2] > 115 && p[0] > 90 && p[1] < p[2].min(p[0]) / 2 && p[3] > 128).count()
            };

            let start = render(&device, &source, &vertices(&panes, &built, Clock::Departure(0.), target, camera, 1.), camera, target);
            assert!(count_magenta(&start) > 100, "captured departure must contain magenta text");

            let end = render(&device, &source, &vertices(&panes, &built, Clock::Departure(1.), target, camera, 1.), camera, target);
            assert_eq!(count_magenta(&end), 0, "completed glyph departure leaves zero magenta pixels");
            assert_eq!(end.chunks_exact(4).filter(|p| p[3] > 0).count(), 0, "zero residual alpha");
        }

        /// Part 1 on Metal: production `Scatter::build` + `vertices(...,
        /// Clock::Departure(phase))` flies first-cohort green ink in front of a
        /// closer opaque red backing at `phase ∈ [0.3, 0.15]` (`> 100` green
        /// pixels) and restores resting stacking behind it at `phase == 0.0` (both
        /// initially and after return), in either submission order.
        #[test]
        fn flying_cohort_clears_closer_backing_and_restores_stacking_at_zero() {
            let Some(device) = metal::Device::system_default() else { return };
            const SIZE: usize = 256;
            let mut data = vec![0_u8; SIZE * SIZE * 4];
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let at = (y * SIZE + x) * 4;
                    let inside = (16..240).contains(&x) && (16..240).contains(&y);
                    let bgra = if inside { [0, 255, 0, 255] } else { [0, 0, 255, 255] };
                    data[at..at + 4].copy_from_slice(&bgra);
                }
            }
            let source = texture(&device, SIZE as u64, SIZE as u64, &data);
            let pane = Pane::fixture([16., 16., 224., 224.], [16., 16.], [16., 16.], [224., 224.]);
            let cells: Vec<_> = (0..14).flat_map(|y| (0..14).map(move |x| scatter::Cell::new(x, y, 1))).collect();
            let panes = [pane];
            let cuts = vec![(cells.clone(), cells.len())];
            let settings = serde_json::json!({"max_blocks": 12});
            let built = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
            assert!(built.letters.iter().any(|s| s.rank < 0.2), "first release cohort present");

            let camera = scatter::Camera::new([SIZE as f32, SIZE as f32]);
            let target = [0., 0., SIZE as f32, SIZE as f32];
            let backing_depth = scatter::DISTANCE - 0.2;
            let k = backing_depth / camera.focal();
            let backing_quad = [[0., 0.], [SIZE as f32, 0.], [SIZE as f32, SIZE as f32], [0., SIZE as f32]].map(|[x, y]| {
                scatter::Vertex {
                    eye: [(x - 128.) * k, (128. - y) * k, -backing_depth],
                    uv: [0.5, 0.5],
                    fade: 1.,
                    ..Default::default()
                }
            });

            for backing_first in [true, false] {
                for phase in [0.0_f32, 0.3, 0.15, 0.0] {
                    let pieces = vertices(&panes, &built, Clock::Departure(phase), target, camera, 1.);
                    let mut combined = Vec::with_capacity(pieces.len() + backing_quad.len());
                    if backing_first {
                        combined.extend_from_slice(&backing_quad);
                        combined.extend_from_slice(&pieces);
                    } else {
                        combined.extend_from_slice(&pieces);
                        combined.extend_from_slice(&backing_quad);
                    }
                    let out = render(&device, &source, &combined, camera, target);
                    let green = out.chunks_exact(4).filter(|p| p[1] > 64 && p[3] > 64).count();
                    if phase > 0.0 {
                        assert!(
                            green > 100,
                            "backing_first={backing_first} phase={phase}: flying cohort must clear closer backing ({green} px)",
                        );
                    } else {
                        assert_eq!(
                            green, 0,
                            "backing_first={backing_first} phase={phase}: rest must restore stacking behind closer backing",
                        );
                    }
                }
            }
        }

        /// Part 3 on Metal: translucent (`α = 0.5`) premultiplied ink in the
        /// last release cohort renders identically across rest
        /// (`Clock::Departure(0.0)`), flight start
        /// (`Clock::Departure(0.0005)`), and 2D handoff (`render::zoom`), with
        /// max RGB and alpha error `< 0.03`.
        #[test]
        fn translucent_unreleased_cohort_matches_between_rest_and_flight_start() {
            let Some(device) = metal::Device::system_default() else { return };
            let queue = device.new_command_queue();
            let decode = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
            let encode = |l: f32| {
                let l = l.max(0.);
                if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1. / 2.4) - 0.055 }
            };
            let to_u8 = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;

            const SIZE: usize = 256;
            let pane = Pane::fixture([0., 0., 256., 256.], [0., 0.], [16., 16.], [256., 256.]);
            let cells: Vec<_> = (0..16).flat_map(|y| (0..16).map(move |x| scatter::Cell::new(x, y, 1))).collect();
            let panes = [pane];
            let cuts = vec![(cells.clone(), cells.len())];
            let settings = serde_json::json!({"max_blocks": 12});
            let built = Scatter::build(&panes, &cuts, 1., &settings, true, 1.);
            let last = built.letters.iter().max_by(|a, b| a.rank.total_cmp(&b.rank)).unwrap();
            assert!(last.rank >= 0.8, "last release cohort stays assembled at phase 0.0005");
            let cx = (last.rect[0] + last.rect[2] * 0.5) as usize;
            let cy = (last.rect[1] + last.rect[3] * 0.5) as usize;
            let sample_at = (cy * SIZE + cx) * 4;

            let camera = scatter::Camera::new([SIZE as f32, SIZE as f32]);
            let target = [0., 0., SIZE as f32, SIZE as f32];
            let rgb = [0.9_f32, 0.6, 0.3];
            let alpha = 0.5_f32;

            for linear in [false, true] {
                let premul = rgb.map(|c| if linear { encode(decode(c) * alpha) } else { c * alpha });
                let bgra = [to_u8(premul[2]), to_u8(premul[1]), to_u8(premul[0]), to_u8(alpha)];
                let mut data = vec![0_u8; SIZE * SIZE * 4];
                for px in data.chunks_exact_mut(4) {
                    px.copy_from_slice(&bgra);
                }
                let source = texture(&device, SIZE as u64, SIZE as u64, &data);

                let mut sampled = Vec::new();
                for phase in [0.0_f32, 0.0005] {
                    let verts = vertices(&panes, &built, Clock::Departure(phase), target, camera, 1.);
                    let commands = queue.new_command_buffer();
                    let out = super::draw(&source, commands, &verts, camera, target, 1., None, None, linear).unwrap();
                    let got = pixels(&device, commands, &out);
                    let px: [u8; 4] = got[sample_at..sample_at + 4].try_into().unwrap();
                    assert!(px[3] > 100, "linear={linear} phase={phase}: translucent pixel must be visible ({px:?})");
                    sampled.push(px);
                }
                let commands = queue.new_command_buffer();
                let zoom = super::super::ArrivalZoom { ratio: 1., opacity: 1., center: Some([128., 128.]), blur: 0. };
                let out_2d = super::zoom(&source, commands, target, zoom, 1., None, [0.; 4]).unwrap();
                let got_2d = pixels(&device, commands, &out_2d);
                let px_2d: [u8; 4] = got_2d[sample_at..sample_at + 4].try_into().unwrap();

                for (label, a, b) in [
                    ("rest vs flight start", sampled[0], sampled[1]),
                    ("2D panel vs flight start", px_2d, sampled[1]),
                ] {
                    let rgb_err = (0..3)
                        .map(|c| f32::from(a[c].abs_diff(b[c])) / 255.)
                        .fold(0.0_f32, f32::max);
                    let alpha_err = f32::from(a[3].abs_diff(b[3])) / 255.;
                    assert!(
                        rgb_err < 0.03 && alpha_err < 0.03,
                        "linear={linear} {label}: {a:?} vs {b:?} (rgb_err={rgb_err:.4}, alpha_err={alpha_err:.4})",
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod flight_lens_tests {
    use super::{Clock, FlightLens, ink_uniform, scatter, scatter_ink_lens};
    use graffitty_scene_core::depth_blur::{departure_lens, ink_coc};

    #[test]
    fn only_a_3d_world_with_dof_and_an_open_lens_blurs_flying_ink() {
        assert_eq!(FlightLens::of(true, true, 8., 0.05), Some(FlightLens { radius: 8., depth_range: 0.05 }));
        assert_eq!(FlightLens::of(false, true, 8., 0.05), None, "camera.dof off");
        assert_eq!(FlightLens::of(true, false, 8., 0.05), None, "Flat 2D runs no 3D lens");
        assert_eq!(FlightLens::of(true, true, 0., 0.05), None, "no typing lens");
        assert_eq!(FlightLens::of(true, true, f32::NAN, 0.05), None);
        assert_eq!(scatter_ink_lens(None, Clock::Departure(0.5)), None);
        // No lens: the shader's limit is zero and every piece samples once.
        assert_eq!(ink_uniform(None), [0.; 4]);
    }

    #[test]
    fn departing_ink_follows_references_envelope_and_stays_sharp_at_rest() {
        let lens = Some(FlightLens { radius: 8., depth_range: 0.05 });
        let rest = scatter_ink_lens(lens, Clock::Departure(0.)).unwrap();
        assert_eq!((rest.depth_range, rest.minimum), (0.05, 0.), "phase zero keeps the captured lens");
        assert_eq!(ink_coc(rest, scatter::DISTANCE), 0., "resting pieces sit on the focus plane");
        let mid = scatter_ink_lens(lens, Clock::Departure(0.5)).unwrap();
        assert_eq!((mid.depth_range, mid.minimum), departure_lens(0.05, 8., 0.5));
        assert!(ink_coc(mid, 1.) > ink_coc(mid, 5.), "nearer the eye blurs more");
        assert_eq!(ink_coc(mid, scatter::NEAR), 24., "capped at the blur limit");
        let [focus, gain, limit, floor] = ink_uniform(Some(mid));
        assert_eq!((focus, limit, floor), (scatter::DISTANCE, 24., mid.minimum));
        assert!((gain - mid.radius / mid.depth_range).abs() < 1e-6);
        // The shader's formula is the core's.
        let d = 3.;
        let shader = limit.min(floor.max((1. - focus / d).abs() * gain));
        assert!((shader - ink_coc(mid, d)).abs() < 1e-4);
    }
}
