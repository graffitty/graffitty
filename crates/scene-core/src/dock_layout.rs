//! Shared dock band and sidebar column geometry.
//!
//! Pure Rust (no GPU or GPUI dependencies).

/// Distance a splitter reaches into the adjacent panel.
pub fn edge_reach(touch: bool) -> f32 {
    if touch { 16. } else { 5. }
}

/// Keep the entire close button inside the usable header. The left
/// sidebar's full-height splitter sits above its right edge.
pub fn header_right_padding(left_sidebar: bool, touch: bool) -> f32 {
    if left_sidebar { edge_reach(touch) } else { 4. }
}

/// Distance a stack divider reaches into the preceding sidebar panel.
/// When that panel is folded, stay below its header and close button.
pub fn stack_divider_reach(touch: bool, folded: bool, header_height: f32) -> f32 {
    let reach = edge_reach(touch);
    if !folded {
        return reach;
    }
    if !header_height.is_finite() {
        return 0.;
    }
    let header = header_height.max(0.);
    let cell = MIN_BAND_HEIGHT.max(header);
    reach.min((cell - header).max(0.))
}

/// Minimum width of any docked panel cell (`ListDockSpace.MIN_PANEL`).
pub const MIN_PANEL: f32 = 40.0;
/// Folded sidebar rail width at 100% scale (`ListDockSpace.COLLAPSED_WIDTH`).
pub const COLLAPSED_WIDTH: f32 = MIN_PANEL;
/// Width threshold below which a sidebar switches to compact rail layout
/// (`ListDockSpace.COMPACT_WIDTH`).
pub const COMPACT_WIDTH: f32 = 80.0;

/// Top and bottom panels switch to a single row in short or narrow cells.
/// Measure both dimensions in the panel's own units (ListDockSpace.compact_for).
pub fn compact_band(width: f32, height: f32, scale: f32) -> bool {
    width < COMPACT_WIDTH * scale || height < 100. * scale
}

/// Minimum vertical height reserved for the center workspace (`ListDockSpace.MIN_HEIGHT`).
pub const MIN_HEIGHT: f32 = 100.0;
/// Minimum height of a band row (`ListDockSpace.MIN_BAND_HEIGHT`).
pub const MIN_BAND_HEIGHT: f32 = 32.0;
/// Default height of a newly created band row (`ListDockSpace.DEFAULT_ROW_HEIGHT`).
pub const DEFAULT_ROW_HEIGHT: f32 = 160.0;
/// Minimum center workspace width on desktop.
const MIN_CENTER_DESKTOP: f32 = 320.0;
/// Minimum center workspace width with touch controls.
const MIN_CENTER_TOUCH: f32 = 120.0;

/// Which horizontal dock band is being laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandSide {
    Top,
    Bottom,
}

impl BandSide {
    pub fn from_top(top: bool) -> Self {
        if top { Self::Top } else { Self::Bottom }
    }
}

/// Plain rectangle in logical window pixels (`[x, y, width, height]`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    pub fn end_y(self) -> f32 {
        self.y + self.height
    }

    pub fn center_x(self) -> f32 {
        self.x + self.width * 0.5
    }
}

/// Minimum center workspace width for desktop vs touch (`ListDockSpace.center_minimum`).
pub fn center_minimum(touch: bool) -> f32 {
    if touch {
        MIN_CENTER_TOUCH
    } else {
        MIN_CENTER_DESKTOP
    }
}

/// Maximum draggable width for one sidebar (`ListDockSpace.width_limit`),
/// leaving `center_min`, outer gaps, and `MIN_PANEL` for an occupied opposite
/// sidebar.
pub fn sidebar_width_limit(
    area_width: f32,
    other_occupied: bool,
    center_min: f32,
    gap: f32,
) -> f32 {
    let count = 1 + usize::from(other_occupied);
    let other_min = if other_occupied { MIN_PANEL } else { 0.0 };
    let limit = area_width - center_min - count as f32 * gap - other_min;
    if limit.is_finite() {
        limit.max(MIN_PANEL)
    } else {
        MIN_PANEL
    }
}

/// Clamped left and right sidebar column rectangles inside `area`
/// (`ListDockSpace._column_rect`).
///
/// Existing docks take priority over `center_min`: on narrow windows each
/// occupied sidebar still keeps at least `MIN_PANEL`, with the left column
/// taking priority over the right when both are occupied. Pass the wider
/// `_fold_width` on the folding side to compute a mid-fold layout.
pub fn sidebar_column_rects(
    area: Rect,
    left_occupied: bool,
    right_occupied: bool,
    left_width: f32,
    right_width: f32,
    center_min: f32,
    gap: f32,
) -> (Rect, Rect) {
    let count = usize::from(left_occupied) + usize::from(right_occupied);
    let (left, right) = if count == 0 {
        (0.0, 0.0)
    } else {
        let min_total = count as f32 * MIN_PANEL;
        let raw = area.width - center_min - count as f32 * gap;
        let available = if raw.is_finite() { raw.max(min_total) } else { min_total };
        let clamp = |w: f32, hi: f32| if w.is_finite() { w.clamp(MIN_PANEL, hi) } else { MIN_PANEL };
        let l = if left_occupied {
            let max_left = available - if right_occupied { MIN_PANEL } else { 0.0 };
            clamp(left_width, max_left)
        } else {
            0.0
        };
        let r = if right_occupied {
            clamp(right_width, available - l)
        } else {
            0.0
        };
        (l, r)
    };
    let y = area.y + gap;
    let height = (area.height - 2.0 * gap).max(0.0);
    (
        Rect::new(area.x + gap, y, left, height),
        Rect::new(area.x + area.width - gap - right, y, right, height),
    )
}

/// Toggles a sidebar between its collapsed rail (`COLLAPSED_WIDTH * scale`)
/// and its expanded width (`ListDockSpace.toggle_fold`, GPUI `toggle_width`).
/// Returns `(next_width, next_expanded)`.
pub fn sidebar_toggle_fold(width: f32, expanded: f32, scale: f32) -> (f32, f32) {
    let compact = COMPACT_WIDTH * scale;
    if width < compact {
        (expanded.max(compact), expanded)
    } else {
        (COLLAPSED_WIDTH * scale, width)
    }
}

/// Updates a sidebar's width after one of its panels changes magnification
/// (`ListDockSpace.rescale`, GPUI `DockLayout::rescale`).
///
/// A sidebar sitting at its collapsed rail follows the new rail width; a
/// user-dragged width stays as it was.
pub fn sidebar_rescaled_width(
    width: f32,
    previous_max_scale: f32,
    current_max_scale: f32,
) -> f32 {
    if (width - COLLAPSED_WIDTH * previous_max_scale).abs() < 0.5 {
        COLLAPSED_WIDTH * current_max_scale
    } else {
        width
    }
}

/// Updated `expanded` width remembered after a sidebar width drag ends
/// (`DockableListPanel.finish`, GPUI `DockLayout::remember_expanded`).
pub fn sidebar_remember_expanded(width: f32, before: f32, expanded: f32, scale: f32) -> f32 {
    let compact = COMPACT_WIDTH * scale;
    if width >= compact {
        width
    } else if before >= compact {
        before
    } else {
        expanded
    }
}

/// Total height occupied by `heights` plus gaps between consecutive rows
/// (`ListDockSpace._rows_total`).
pub fn rows_total(heights: &[f32], gap: f32) -> f32 {
    heights.iter().copied().sum::<f32>() + heights.len().saturating_sub(1) as f32 * gap
}

/// Maximum total height a band's rows may take while leaving the center
/// workspace `MIN_HEIGHT`, the opposite band (`other_rows_total`), and any
/// extra reserved chrome (`reserved_extra`, e.g. GPUI's separate status line)
/// their room (`ListDockSpace.band_height_limit`).
pub fn band_height_limit(
    area_height: f32,
    other_rows_total: f32,
    reserved_extra: f32,
    gap: f32,
) -> f32 {
    let other = if other_rows_total > 0.0 {
        other_rows_total + gap
    } else {
        0.0
    };
    area_height - 2.0 * gap - MIN_HEIGHT - other - reserved_extra
}

/// Clamps band row heights so their total fits within `limit`, shrinking from
/// the terminal-facing row inward (`Top`: last row first; `Bottom`: first row
/// first). A row shorter than `MIN_BAND_HEIGHT` (such as a 28 px status line)
/// keeps its own height as its floor (`ListDockSpace._fit_heights`).
pub fn fit_band_heights(side: BandSide, heights: &[f32], limit: f32, gap: f32) -> Vec<f32> {
    fit_band_rows(side, heights, limit, gap, &[])
}

/// How a band row relates to the status line in the same band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EdgeRow {
    /// Between the status line and the terminals.
    Inner,
    /// Its panels are placed after the status line.
    Follows,
    /// Beyond the status line only while no inner row shares the band.
    Lone,
}

/// How many band rows sit beyond the status line. `rows` run from the window
/// edge inward.
pub fn rows_beyond_status(rows: &[EdgeRow]) -> usize {
    let run = rows.iter().take_while(|row| **row != EdgeRow::Inner).count();
    if run == rows.len() || rows[..run].contains(&EdgeRow::Follows) { run } else { 0 }
}

/// Preserve scaled folded headers when shrinking rows toward the workspace.
pub fn fit_band_rows(side: BandSide, heights: &[f32], limit: f32, gap: f32, floors: &[f32]) -> Vec<f32> {
    let mut fitted = heights.to_vec();
    let mut excess = rows_total(&fitted, gap) - limit;
    let indices: Vec<usize> = match side {
        BandSide::Top => (0..fitted.len()).rev().collect(),
        BandSide::Bottom => (0..fitted.len()).collect(),
    };
    for index in indices {
        if excess <= 0.0 {
            break;
        }
        let floor = fitted[index].min(floors.get(index).copied().unwrap_or(MIN_BAND_HEIGHT));
        let give = excess.min(fitted[index] - floor);
        fitted[index] -= give;
        excess -= give;
    }
    fitted
}

/// Horizontal span `(start_x, width)` of a top/bottom band between the left
/// and right sidebar reservations (`ListDockSpace._band_span`).
pub fn band_span(
    area_x: f32,
    area_width: f32,
    left_inset: f32,
    right_inset: f32,
    gap: f32,
) -> (f32, f32) {
    let start = area_x + left_inset + gap;
    let end = area_x + area_width - right_inset - gap;
    (start, (end - start).max(0.0))
}

/// Row rectangles for a band, ordered top to bottom (`ListDockSpace._row_rects`).
pub fn band_row_rects(
    side: BandSide,
    area: Rect,
    left_inset: f32,
    right_inset: f32,
    outer_offset: f32,
    heights: &[f32],
    gap: f32,
) -> Vec<Rect> {
    let (x, width) = band_span(area.x, area.width, left_inset, right_inset, gap);
    let mut y = match side {
        BandSide::Top => area.y + outer_offset + gap,
        BandSide::Bottom => area.end_y() - outer_offset - gap - rows_total(heights, gap),
    };
    let mut rects = Vec::with_capacity(heights.len());
    for &height in heights {
        rects.push(Rect::new(x, y, width, height));
        y += height + gap;
    }
    rects
}

/// Partitions a 1D span `[start, start + length]` into weighted cells, each at
/// least `min_cell` wide with `gap` between consecutive cells. Returns
/// `(cell_start, cell_length)` pairs.
pub fn weighted_spans(
    start: f32,
    length: f32,
    weights: &[f32],
    min_cell: f32,
    gap: f32,
) -> Vec<(f32, f32)> {
    if weights.is_empty() {
        return Vec::new();
    }
    let total: f32 = weights.iter().map(|w| w.max(0.001)).sum();
    let fixed = weights.len() as f32 * min_cell + weights.len().saturating_sub(1) as f32 * gap;
    let flexible = (length - fixed).max(0.0);
    let mut cursor = start;
    weights
        .iter()
        .map(|w| {
            let cell_len = min_cell + flexible * w.max(0.001) / total;
            let span = (cursor, cell_len);
            cursor += cell_len + gap;
            span
        })
        .collect()
}

/// Side-by-side panel rectangles inside one band row, each at least `MIN_PANEL`
/// wide with remaining space shared by weight (`ListDockSpace.row_cells`).
pub fn band_row_cells(row_rect: Rect, weights: &[f32], gap: f32) -> Vec<Rect> {
    weighted_spans(row_rect.x, row_rect.width, weights, MIN_PANEL, gap)
        .into_iter()
        .map(|(x, width)| Rect::new(x, row_rect.y, width, row_rect.height))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_status_band_uses_both_scaled_cell_dimensions() {
        for scale in [0.5, 1., 1.5, 2.] {
            assert!(compact_band(400. * scale, 85. * scale, scale));
            assert!(compact_band(79. * scale, 160. * scale, scale));
            assert!(!compact_band(80. * scale, 100. * scale, scale));
        }
    }

    #[test]
    fn close_button_clears_the_entire_sidebar_resize_target() {
        for touch in [false, true] {
            for width in [COMPACT_WIDTH + 1., 180., 350.] {
                let right = width - header_right_padding(true, touch);
                let edge = width - edge_reach(touch);
                for size in [20., 30., 40.] {
                    assert!(right - size >= 0. && right <= edge);
                }
            }
            assert_eq!(header_right_padding(false, touch), 4.);
        }
    }

    #[test]
    fn folded_stack_divider_clears_header_and_close_button() {
        for touch in [false, true] {
            assert_eq!(stack_divider_reach(touch, false, 20.), edge_reach(touch));
            assert_eq!(stack_divider_reach(touch, false, 40.), edge_reach(touch));
            assert_eq!(stack_divider_reach(touch, true, f32::NAN), 0.);
            for header in [10., 20., 24., 30., 32., 40., 60.] {
                let reach = stack_divider_reach(touch, true, header);
                let cell = MIN_BAND_HEIGHT.max(header);
                let divider_top = cell - reach;
                assert!(
                    reach >= 0. && reach <= edge_reach(touch) && divider_top >= header,
                    "touch={touch} header={header} cell={cell} reach={reach} divider_top={divider_top}"
                );
            }
        }
        // Touch (16 px reach): 1.0x (20 px header in 32 px cell) keeps 12 px below header;
        // 1.5x (30 px header) keeps 2 px; 1.6x+ (header >= 32 px) stays strictly in the gap.
        assert_eq!(stack_divider_reach(true, true, 10.), 16.);
        assert_eq!(stack_divider_reach(true, true, 20.), 12.);
        assert_eq!(stack_divider_reach(true, true, 30.), 2.);
        assert_eq!(stack_divider_reach(true, true, 32.), 0.);
        assert_eq!(stack_divider_reach(true, true, 40.), 0.);
        // Desktop (5 px reach): 1.0x keeps full 5 px; 1.5x clamps to 2 px; 2.0x clamps to 0 px.
        assert_eq!(stack_divider_reach(false, true, 20.), 5.);
        assert_eq!(stack_divider_reach(false, true, 30.), 2.);
        assert_eq!(stack_divider_reach(false, true, 40.), 0.);
    }


    fn assert_rect_near(actual: Rect, expected: [f32; 4], label: &str) {
        let a = [actual.x, actual.y, actual.width, actual.height];
        for i in 0..4 {
            assert!(
                (a[i] - expected[i]).abs() <= 0.01,
                "{label}[{i}]: got {a:?}, expected {expected:?}"
            );
        }
    }

    #[test]
    fn desktop_one_two_and_three_row_bands_match_reference_rects() {
        let area = Rect::new(0.0, 38.0, 1440.0, 862.0);
        let gap = 8.0;
        // Left sidebar 300 px + 8 px gap = 308; band x = 316, width = 1116.
        let (left, right) = (308.0, 0.0);
        let limit = band_height_limit(area.height, 0.0, 0.0, gap);

        // 1-row bottom band (28 px status line).
        assert_eq!(fit_band_rows(BandSide::Top, &[80., 90.], 100., 8., &[32., 60.]), [32., 60.]);
        let one = fit_band_heights(BandSide::Bottom, &[28.0], limit, gap);
        assert_eq!(one, [28.0]);
        let rows = band_row_rects(BandSide::Bottom, area, left, right, 0.0, &one, gap);
        assert_rect_near(rows[0], [316.0, 864.0, 1116.0, 28.0], "1-row bottom");
        assert_rect_near(band_row_cells(rows[0], &[1.0], gap)[0], [316.0, 864.0, 1116.0, 28.0], "1-row cell");

        // 2-row bottom band: 160 px row with two panels 1:3, then the status line.
        let two = fit_band_heights(BandSide::Bottom, &[160.0, 28.0], limit, gap);
        assert_eq!(two, [160.0, 28.0]);
        // total = 196; y0 = 900 - 8 - 196 = 696; y1 = 696 + 168 = 864.
        let rows = band_row_rects(BandSide::Bottom, area, left, right, 0.0, &two, gap);
        assert_rect_near(rows[0], [316.0, 696.0, 1116.0, 160.0], "2-row[0]");
        assert_rect_near(rows[1], [316.0, 864.0, 1116.0, 28.0], "2-row[1]");
        // Flexible width = 1116 - 2*40 - 8 = 1028 -> w0 = 40 + 257, w1 = 40 + 771.
        let cells = band_row_cells(rows[0], &[1.0, 3.0], gap);
        assert_rect_near(cells[0], [316.0, 696.0, 297.0, 160.0], "2-row cell0");
        assert_rect_near(cells[1], [621.0, 696.0, 811.0, 160.0], "2-row cell1");

        // 3-row top band with both sidebars (span x = 316, w = 808) above the 2-row band.
        let limit3 = band_height_limit(area.height, rows_total(&two, gap), 0.0, gap);
        // 862 - 16 - 100 - (196 + 8) = 542.
        assert!((limit3 - 542.0).abs() < 1e-4);
        // Requested total = 616, excess = 74 -> the terminal-facing row shrinks to 126.
        let three = fit_band_heights(BandSide::Top, &[200.0, 200.0, 200.0], limit3, gap);
        assert_eq!(three, [200.0, 200.0, 126.0]);
        let rows = band_row_rects(BandSide::Top, area, 308.0, 308.0, 0.0, &three, gap);
        assert_rect_near(rows[0], [316.0, 46.0, 808.0, 200.0], "3-row[0]");
        assert_rect_near(rows[1], [316.0, 254.0, 808.0, 200.0], "3-row[1]");
        assert_rect_near(rows[2], [316.0, 462.0, 808.0, 126.0], "3-row[2]");
        // 3 cells in 808 px -> flexible = 808 - 120 - 16 = 672 -> [208, 376, 208].
        let cells = band_row_cells(rows[2], &[1.0, 2.0, 1.0], gap);
        assert_rect_near(cells[0], [316.0, 462.0, 208.0, 126.0], "3-row c0");
        assert_rect_near(cells[1], [532.0, 462.0, 376.0, 126.0], "3-row c1");
        assert_rect_near(cells[2], [916.0, 462.0, 208.0, 126.0], "3-row c2");
    }

    #[test]
    fn mobile_portrait_and_landscape_bands_clamp_and_preserve_center_room() {
        let gap = 8.0;
        assert_eq!(center_minimum(false), 320.0);
        assert_eq!(center_minimum(true), 120.0);

        // Landscape phone (844x390): 3 bottom rows competing with a 100 px top band.
        // limit = 390 - 16 - 100 - (100 + 8) = 166.
        let landscape = Rect::new(0.0, 0.0, 844.0, 390.0);
        let limit = band_height_limit(landscape.height, 100.0, 0.0, gap);
        assert!((limit - 166.0).abs() < 1e-4);
        // Excess 118: row 0 (terminal-facing) gives 88 -> 32, row 1 gives 30 -> 90,
        // the 28 px status row keeps its height.
        let fitted = fit_band_heights(BandSide::Bottom, &[120.0, 120.0, 28.0], limit, gap);
        assert_eq!(fitted, [32.0, 90.0, 28.0]);
        assert!((rows_total(&fitted, gap) - 166.0).abs() < 1e-4);
        let rows = band_row_rects(BandSide::Bottom, landscape, 0.0, 0.0, 0.0, &fitted, gap);
        assert_rect_near(rows[0], [8.0, 216.0, 828.0, 32.0], "land b0");
        assert_rect_near(rows[1], [8.0, 256.0, 828.0, 90.0], "land b1");
        assert_rect_near(rows[2], [8.0, 354.0, 828.0, 28.0], "land b2");

        // Portrait phone (390x844) with a 48 px left rail and 3 cells in one row.
        let portrait = Rect::new(0.0, 44.0, 390.0, 800.0);
        let rows = band_row_rects(BandSide::Bottom, portrait, 48.0, 0.0, 0.0, &[120.0], gap);
        // Span x = 56, width = 390 - 48 - 16 = 326; flexible = 326 - 120 - 16 = 190.
        assert_rect_near(rows[0], [56.0, 716.0, 326.0, 120.0], "portrait row");
        let cells = band_row_cells(rows[0], &[1.0, 1.0, 1.0], gap);
        assert_rect_near(cells[0], [56.0, 716.0, 103.333, 120.0], "portrait c0");
        assert_rect_near(cells[2], [278.667, 716.0, 103.333, 120.0], "portrait c2");

        // Cramped: a 28 px status bar never grows to 32 px or shrinks below 28 px.
        assert_eq!(fit_band_heights(BandSide::Bottom, &[80.0, 28.0], 20.0, gap), [32.0, 28.0]);
    }

    #[test]
    fn mid_fold_span_and_gpui_status_outer_offset_align() {
        let area = Rect::new(0.0, 0.0, 1200.0, 700.0);
        let gap = 8.0;
        // Mid-fold left edge at 140 px, right collapsed rail at 48 px.
        assert_eq!(band_span(area.x, area.width, 140.0, 48.0, gap), (148.0, 996.0));

        // GPUI bottom band above a 28 px status line (`outer_offset = 28 + 8 = 36`).
        let rects = band_row_rects(BandSide::Bottom, area, 140.0, 48.0, 36.0, &[120.0, 64.0], gap);
        // total = 192; bottom edge = 700 - 36 - 8 = 656; y0 = 464; y1 = 592.
        assert_rect_near(rects[0], [148.0, 464.0, 996.0, 120.0], "gpui bottom r0");
        assert_rect_near(rects[1], [148.0, 592.0, 996.0, 64.0], "gpui bottom r1");

        // Top band below a 28 px top status line.
        let top_rects = band_row_rects(BandSide::Top, area, 0.0, 0.0, 36.0, &[80.0], gap);
        assert_rect_near(top_rects[0], [8.0, 44.0, 1184.0, 80.0], "gpui top r0");
    }

    #[test]
    fn empty_and_degenerate_inputs_are_safe() {
        let area = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert!(fit_band_heights(BandSide::Top, &[], 400.0, 8.0).is_empty());
        assert!(band_row_rects(BandSide::Top, area, 0.0, 0.0, 0.0, &[], 8.0).is_empty());
        assert_eq!(rows_total(&[], 8.0), 0.0);
        assert!(band_row_cells(Rect::new(0.0, 0.0, 100.0, 40.0), &[], 8.0).is_empty());
        // A non-finite limit shrinks rows to their floors, never to NaN.
        assert_eq!(fit_band_heights(BandSide::Top, &[100.0, 20.0], f32::NAN, 8.0), [32.0, 20.0]);
        // Sidebars wider than the window leave an empty span, not a negative one.
        assert_eq!(band_span(0.0, 100.0, 80.0, 80.0, 8.0).1, 0.0);

        // Zero, negative and NaN weights clamp to 0.001 (equal split), never NaN.
        let cells = band_row_cells(Rect::new(0.0, 0.0, 108.0, 40.0), &[0.0, -5.0], 8.0);
        assert_rect_near(cells[0], [0.0, 0.0, 50.0, 40.0], "zero-weight c0");
        assert_rect_near(cells[1], [58.0, 0.0, 50.0, 40.0], "zero-weight c1");
        let nan = weighted_spans(0.0, 108.0, &[f32::NAN, 1.0], MIN_PANEL, 8.0);
        assert!(nan.iter().all(|(start, length)| start.is_finite() && length.is_finite()));

        // Narrower than the minimum panel widths: flexible space is 0, cells keep MIN_PANEL.
        let narrow = band_row_cells(Rect::new(0.0, 0.0, 50.0, 32.0), &[1.0, 1.0], 8.0);
        assert_rect_near(narrow[0], [0.0, 0.0, MIN_PANEL, 32.0], "narrow c0");
        assert_rect_near(narrow[1], [48.0, 0.0, MIN_PANEL, 32.0], "narrow c1");
    }

    #[test]
    fn sidebar_column_rects_match_reference_on_desktop_narrow_and_touch_windows() {
        let gap = 8.0;
        let desktop_center = center_minimum(false);
        let touch_center = center_minimum(true);

        // Desktop 1440x862 at y=38 with left and right sidebars.
        let area = Rect::new(0.0, 38.0, 1440.0, 862.0);
        let (l, r) = sidebar_column_rects(area, true, true, 300.0, 260.0, desktop_center, gap);
        assert_rect_near(l, [8.0, 46.0, 300.0, 846.0], "desktop left");
        assert_rect_near(r, [1172.0, 46.0, 260.0, 846.0], "desktop right");

        // Unoccupied column yields 0 width at the inner edge of the outer gap.
        let (l_only, r_empty) =
            sidebar_column_rects(area, true, false, 300.0, 260.0, desktop_center, gap);
        assert_rect_near(l_only, [8.0, 46.0, 300.0, 846.0], "left only");
        assert_rect_near(r_empty, [1432.0, 46.0, 0.0, 846.0], "right empty");

        // Narrow desktop (600 px): available = 600 - 320 - 16 = 264 -> left takes 224, right keeps 40.
        let narrow = Rect::new(0.0, 0.0, 600.0, 700.0);
        let (nl, nr) = sidebar_column_rects(narrow, true, true, 300.0, 300.0, desktop_center, gap);
        assert_rect_near(nl, [8.0, 8.0, 224.0, 684.0], "narrow left");
        assert_rect_near(nr, [552.0, 8.0, 40.0, 684.0], "narrow right");
        // Center room left between insets (232 and 48) is exactly 320.
        assert!((narrow.width - (nl.width + gap) - (nr.width + gap) - desktop_center).abs() < 1e-4);

        // Extreme sub-minimum window (70 px): both sidebars preserve MIN_PANEL (never shrink below 40).
        let tiny = Rect::new(0.0, 0.0, 70.0, 200.0);
        let (tl, tr) = sidebar_column_rects(tiny, true, true, 300.0, 300.0, desktop_center, gap);
        assert_eq!(tl.width, MIN_PANEL);
        assert_eq!(tr.width, MIN_PANEL);

        // Touch portrait phone (390 px, center_min = 120):
        // left rail 40 + right 300 -> available = 390 - 120 - 16 = 254 -> left 40, right 214.
        let phone = Rect::new(0.0, 44.0, 390.0, 800.0);
        let (pl, pr) =
            sidebar_column_rects(phone, true, true, COLLAPSED_WIDTH, 300.0, touch_center, gap);
        assert_rect_near(pl, [8.0, 52.0, 40.0, 784.0], "phone rail left");
        assert_rect_near(pr, [168.0, 52.0, 214.0, 784.0], "phone right");
        assert!((phone.width - (pl.width + gap) - (pr.width + gap) - touch_center).abs() < 1e-4);

        // Non-finite widths fall back to MIN_PANEL instead of propagating NaN.
        let (nan_l, nan_r) =
            sidebar_column_rects(area, true, true, f32::NAN, f32::NAN, desktop_center, gap);
        assert_eq!((nan_l.width, nan_r.width), (MIN_PANEL, MIN_PANEL));
        assert_eq!(sidebar_width_limit(f32::NAN, true, desktop_center, gap), MIN_PANEL);

        // Width resize limits for 1 vs 2 sidebars and narrow windows.
        assert_eq!(sidebar_width_limit(1440.0, false, desktop_center, gap), 1112.0);
        assert_eq!(sidebar_width_limit(1440.0, true, desktop_center, gap), 1064.0);
        assert_eq!(sidebar_width_limit(390.0, false, touch_center, gap), 262.0);
        assert_eq!(sidebar_width_limit(390.0, true, touch_center, gap), 214.0);
        assert_eq!(sidebar_width_limit(200.0, true, desktop_center, gap), MIN_PANEL);
    }

    #[test]
    fn sidebar_fold_rescale_and_remember_expanded_match_both_frontends() {
        // Fold/unfold at 1.0x and 1.5x magnification.
        assert_eq!(sidebar_toggle_fold(300.0, 260.0, 1.0), (40.0, 300.0));
        assert_eq!(sidebar_toggle_fold(40.0, 300.0, 1.0), (300.0, 300.0));
        assert_eq!(sidebar_toggle_fold(300.0, 260.0, 1.5), (60.0, 300.0));
        assert_eq!(sidebar_toggle_fold(60.0, 300.0, 1.5), (300.0, 300.0));
        // Unfolding at high magnification clears COMPACT_WIDTH * scale.
        assert_eq!(sidebar_toggle_fold(80.0, 120.0, 2.0), (160.0, 120.0));

        // Rescale follows rail width, but leaves custom dragged width untouched.
        assert_eq!(sidebar_rescaled_width(40.0, 1.0, 1.5), 60.0);
        assert_eq!(sidebar_rescaled_width(60.0, 1.5, 1.4), 56.0);
        assert_eq!(sidebar_rescaled_width(220.0, 1.0, 1.5), 220.0);

        // Remember expanded after drag: wide saves new width, collapsing saves previous width.
        assert_eq!(sidebar_remember_expanded(240.0, 300.0, 300.0, 1.0), 240.0);
        assert_eq!(sidebar_remember_expanded(50.0, 240.0, 300.0, 1.0), 240.0);
        assert_eq!(sidebar_remember_expanded(50.0, 60.0, 300.0, 1.0), 300.0);
    }

    /// Gap sweep (`0.0`, `8.0`, `24.0`): outer sidebar margins, stacked cell
    /// spacing, bottom margin, and width limits all scale exactly with the
    /// configured tiling gap including zero.
    #[test]
    fn sidebar_columns_and_insets_hold_across_zero_default_and_large_gaps() {
        let area = Rect::new(0.0, 32.0, 1280.0, 768.0);
        let center_min = center_minimum(false);
        for gap in [0.0_f32, 8.0, 24.0] {
            let (left, right) = sidebar_column_rects(area, true, true, 260.0, 240.0, center_min, gap);
            assert_rect_near(
                left,
                [gap, area.y + gap, 260.0, area.height - 2.0 * gap],
                &format!("left gap={gap}"),
            );
            assert_rect_near(
                right,
                [area.width - gap - 240.0, area.y + gap, 240.0, area.height - 2.0 * gap],
                &format!("right gap={gap}"),
            );

            let stacked = weighted_spans(left.y, left.height, &[1.0, 1.0], MIN_HEIGHT, gap);
            assert_eq!(stacked.len(), 2);
            assert!((stacked[0].0 - (area.y + gap)).abs() < 1e-3, "top margin gap={gap}");
            assert!(
                ((stacked[1].0 - (stacked[0].0 + stacked[0].1)) - gap).abs() < 1e-3,
                "stack divider gap={gap}",
            );
            assert!(
                ((stacked[1].0 + stacked[1].1) - (area.end_y() - gap)).abs() < 1e-3,
                "bottom margin gap={gap}",
            );

            assert_eq!(
                sidebar_width_limit(area.width, false, center_min, gap),
                area.width - center_min - gap,
            );
            assert_eq!(
                sidebar_width_limit(area.width, true, center_min, gap),
                area.width - center_min - 2.0 * gap - MIN_PANEL,
            );
        }
    }
}

#[cfg(test)]
mod status_row_tests {
    use super::{EdgeRow::*, rows_beyond_status};

    #[test]
    fn rows_after_the_status_line_sit_beyond_it() {
        assert_eq!(rows_beyond_status(&[]), 0);
        assert_eq!(rows_beyond_status(&[Lone]), 1);
        assert_eq!(rows_beyond_status(&[Lone, Inner]), 0, "a shared band keeps the status line at the edge");
        assert_eq!(rows_beyond_status(&[Follows, Inner]), 1);
        assert_eq!(rows_beyond_status(&[Lone, Follows, Inner]), 2);
        assert_eq!(rows_beyond_status(&[Inner, Follows]), 0);
    }
}
