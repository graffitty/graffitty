//! ListDockSpace's bands: the top and bottom docks hold rows of side-by-side
//! panels, listed top to bottom, each row with its own height. A band's
//! panels keep their order in `columns`; `rows` says which row each is in.
pub(super) use graffitty_scene_core::dock_layout::{
    BandSide, COLLAPSED_WIDTH, COMPACT_WIDTH, DEFAULT_ROW_HEIGHT, MIN_BAND_HEIGHT, MIN_HEIGHT,
    MIN_PANEL, Rect as BandRect, band_height_limit, band_row_cells, band_row_rects, band_span,
    center_minimum, rows_total, sidebar_column_rects, sidebar_remember_expanded,
    sidebar_rescaled_width, sidebar_toggle_fold, sidebar_width_limit, weighted_spans,
};

/// Everything a dock drag previews and Escape restores.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Placement {
    pub columns: [Vec<usize>; 4],
    pub widths: [f32; 4],
    pub rows: Vec<usize>,
    pub band_rows: [Vec<f32>; 2],
    pub weights: Vec<f32>,
}

/// Where a dragged panel lands: a sidebar slot, or a band row (`row`,
/// and whether that is a new row inserted there) at `index` in the row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slot {
    pub side: usize,
    pub index: usize,
    pub row: Option<(usize, bool)>,
}

/// ListDockSpace._plan_band's row: above the first row's top 10 points or
/// below the last row's bottom 10 points is a new row there; elsewhere the
/// row under the pointer. `rects` are each row's (top, bottom).
pub(super) fn plan_row(rects: &[(f32, f32)], y: f32, gap: f32) -> (usize, bool) {
    let edge = 10.;
    match rects {
        [] => (0, true),
        [first, ..] if y < first.0 + edge => (0, true),
        [.., last] if y > last.1 - edge => (rects.len(), true),
        _ => (rects.iter().position(|r| y <= r.1 + gap / 2.).unwrap_or(rects.len() - 1), false),
    }
}

impl Placement {
    fn band(side: usize) -> usize {
        side - 2
    }

    /// ListDockSpace.rows_of: a band's panels grouped by row, top to bottom.
    pub fn rows_of(&self, side: usize) -> Vec<Vec<usize>> {
        let mut used: Vec<usize> = self.columns[side].iter().map(|&p| self.rows[p]).collect();
        used.sort_unstable();
        used.dedup();
        used.iter().map(|&row| self.columns[side].iter().copied().filter(|&p| self.rows[p] == row).collect()).collect()
    }

    /// ListDockSpace.heights_of: each used row's stored height, top to bottom.
    pub fn heights_of(&self, side: usize) -> Vec<f32> {
        let stored = &self.band_rows[Self::band(side)];
        self.rows_of(side).iter().map(|row| stored.get(self.rows[row[0]]).copied().unwrap_or(DEFAULT_ROW_HEIGHT)).collect()
    }

    /// The band's extent: its rows and the gaps between them.
    pub fn band_extent(&self, side: usize, gap: f32) -> f32 {
        rows_total(&self.heights_of(side), gap)
    }

    /// ListDockSpace._compact_rows: rows renumbered top to bottom with
    /// their heights, empty ones gone.
    pub fn compact(&mut self, side: usize) {
        let heights = self.heights_of(side);
        for (index, row) in self.rows_of(side).into_iter().enumerate() {
            for panel in row {
                self.rows[panel] = index;
            }
        }
        self.band_rows[Self::band(side)] = heights;
    }

    /// Takes `panel` out of every dock, compacting the bands.
    pub fn remove(&mut self, panel: usize) {
        for column in &mut self.columns {
            column.retain(|&p| p != panel);
        }
        self.compact(2);
        self.compact(3);
    }

    /// Gives `panel` its own band row at `row` (0 is the top), pushing the
    /// rows from there down.
    pub fn insert_row(&mut self, panel: usize, side: usize, row: usize, height: f32) {
        self.remove(panel);
        let row = row.min(self.rows_of(side).len());
        for &p in &self.columns[side] {
            if self.rows[p] >= row {
                self.rows[p] += 1;
            }
        }
        self.band_rows[Self::band(side)].insert(row, height);
        self.rows[panel] = row;
        self.columns[side].push(panel);
        self.compact(side);
    }

    /// Puts `panel` into band row `row` before its `index`th panel. A
    /// panel from elsewhere takes half of its neighbour's weight.
    pub fn join_row(&mut self, panel: usize, side: usize, row: usize, index: usize) {
        let same_row = self.columns[side].contains(&panel) && self.rows[panel] == row;
        self.remove(panel);
        let rows = self.rows_of(side);
        let Some(members) = rows.get(row.min(rows.len().saturating_sub(1))) else {
            return self.insert_row(panel, side, 0, DEFAULT_ROW_HEIGHT);
        };
        let row = self.rows[members[0]];
        if !same_row {
            let neighbour = members[index.min(members.len() - 1)];
            self.weights[neighbour] /= 2.;
            self.weights[panel] = self.weights[neighbour];
        }
        let at = match members.get(index) {
            Some(before) => self.columns[side].iter().position(|p| p == before).unwrap_or(0),
            None => self.columns[side].iter().position(|p| p == members.last().unwrap()).map_or(0, |i| i + 1),
        };
        self.rows[panel] = row;
        self.columns[side].insert(at, panel);
    }

    /// Puts `panel` into a sidebar before its `index`th panel. A panel
    /// from elsewhere takes half of its neighbour's weight (plan).
    pub fn join_column(&mut self, panel: usize, side: usize, index: usize) {
        let moved = !self.columns[side].contains(&panel);
        self.remove(panel);
        let items = &self.columns[side];
        if moved {
            if items.is_empty() {
                self.weights[panel] = 1.;
            } else {
                let neighbour = items[index.min(items.len() - 1)];
                self.weights[neighbour] /= 2.;
                self.weights[panel] = self.weights[neighbour];
            }
        }
        let at = index.min(self.columns[side].len());
        self.columns[side].insert(at, panel);
    }
}

#[cfg(test)]
mod tests {
    use graffitty_scene_core::dock_layout::fit_band_heights;
    use super::{
        BandRect, BandSide, Placement, band_height_limit, band_row_cells, band_row_rects,
        plan_row,
    };

    fn placement() -> Placement {
        Placement {
            columns: Default::default(),
            widths: [300.; 4],
            rows: vec![0; 6],
            band_rows: Default::default(),
            weights: vec![1.; 6],
        }
    }

    #[test]
    fn band_rows_keep_their_heights_when_one_empties() {
        let mut p = placement();
        p.insert_row(0, 3, 0, 120.);
        p.insert_row(1, 3, 1, 80.);
        p.insert_row(2, 3, 0, 60.);
        assert_eq!(p.rows_of(3), [vec![2], vec![0], vec![1]]);
        assert_eq!(p.heights_of(3), [60., 120., 80.]);
        p.remove(0);
        assert_eq!(p.rows_of(3), [vec![2], vec![1]]);
        assert_eq!(p.band_rows[1], [60., 80.]);
    }

    #[test]
    fn a_panel_joining_a_row_splits_its_neighbour() {
        let mut p = placement();
        p.insert_row(0, 2, 0, 120.);
        p.join_row(1, 2, 0, 0);
        assert_eq!(p.rows_of(2), [vec![1, 0]]);
        assert_eq!((p.weights[0], p.weights[1]), (0.5, 0.5));
        p.join_row(1, 2, 0, 1);
        assert_eq!(p.rows_of(2), [vec![0, 1]], "moving within its row keeps its weight");
        assert_eq!(p.weights[1], 0.5);
    }

    #[test]
    fn rows_fit_from_the_terminal_side() {
        assert_eq!(fit_band_heights(BandSide::Top, &[100., 100.], 150., 10.), [100., 40.]);
        assert_eq!(fit_band_heights(BandSide::Bottom, &[100., 100.], 150., 10.), [40., 100.]);
        assert_eq!(fit_band_heights(BandSide::Top, &[100., 100.], 60., 10.), [32., 32.]);
        assert_eq!(
            fit_band_heights(BandSide::Top, &[20.], 0., 10.),
            [20.],
            "a thin bar keeps its own height"
        );
    }

    #[test]
    fn the_pointer_picks_a_row_or_a_new_one() {
        let rects = [(0., 100.), (110., 200.)];
        assert_eq!(plan_row(&rects, 5., 10.), (0, true));
        assert_eq!(plan_row(&rects, 50., 10.), (0, false));
        assert_eq!(plan_row(&rects, 104., 10.), (0, false));
        assert_eq!(plan_row(&rects, 150., 10.), (1, false));
        assert_eq!(plan_row(&rects, 195., 10.), (2, true));
        let cells = band_row_cells(BandRect::new(0., 0., 208., 100.), &[1., 3.], 8.);
        assert_eq!(
            cells,
            [BandRect::new(0., 0., 70., 100.), BandRect::new(78., 0., 130., 100.)]
        );
    }

    #[test]
    fn desktop_and_mobile_band_rects_share_scene_core_geometry() {
        let mut p = placement();
        p.insert_row(0, 3, 0, 160.);
        p.join_row(1, 3, 0, 1);
        p.insert_row(2, 3, 1, 120.);

        // Desktop 1440x862 with 308 px left sidebar inset and 28 px status line offset.
        let desktop_limit = band_height_limit(862., 0., 36., 8.);
        let desktop_heights = fit_band_heights(BandSide::Bottom, &p.heights_of(3), desktop_limit, 8.);
        assert_eq!(desktop_heights, [160., 120.]);
        let desktop_rects = band_row_rects(
            BandSide::Bottom,
            BandRect::new(0., 0., 1440., 862.),
            308.,
            0.,
            36.,
            &desktop_heights,
            8.,
        );
        assert_eq!(
            desktop_rects,
            [
                BandRect::new(316., 530., 1116., 160.),
                BandRect::new(316., 698., 1116., 120.),
            ]
        );
        let row0_weights: Vec<f32> = p.rows_of(3)[0].iter().map(|&id| p.weights[id]).collect();
        let row0_cells = band_row_cells(desktop_rects[0], &row0_weights, 8.);
        assert_eq!(
            row0_cells,
            [
                BandRect::new(316., 530., 554., 160.),
                BandRect::new(878., 530., 554., 160.),
            ]
        );

        // Mobile landscape 844x390 with competing 100 px top band and 28 px status line.
        let mobile_limit = band_height_limit(390., 100., 36., 8.);
        let mobile_heights = fit_band_heights(BandSide::Bottom, &p.heights_of(3), mobile_limit, 8.);
        assert_eq!(mobile_heights, [32., 90.]);
        let mobile_rects = band_row_rects(
            BandSide::Bottom,
            BandRect::new(0., 0., 844., 390.),
            0.,
            0.,
            36.,
            &mobile_heights,
            8.,
        );
        assert_eq!(
            mobile_rects,
            [
                BandRect::new(8., 216., 828., 32.),
                BandRect::new(8., 256., 828., 90.),
            ]
        );
    }
}
