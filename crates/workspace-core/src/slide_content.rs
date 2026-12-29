//! A dock slide clips each terminal at its original cell size. Use the
//! new grid as soon as the terminal reflows or the program repaints.
//! Pane expansion separately keeps the larger sheet until it lands.

/// A terminal grid, in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub columns: u16,
    pub rows: u16,
}

impl Grid {
    /// Extend edge colours by the space the moving tile still has beyond
    /// its target. Preserve the partial cell of padding at the far edges.
    pub fn background_extent(self, cell: [f32; 2], extra: [f32; 2]) -> [f32; 2] {
        [f32::from(self.columns) * cell[0] + extra[0], f32::from(self.rows) * cell[1] + extra[1]]
    }
}

/// The content a pane's tile shows mid-slide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// The last complete frame.
    Held,
    /// The current grid.
    Live,
}

/// During pane expansion, keep the larger sheet until it lands.
pub fn expansion_content(before: Grid, now: Grid) -> Content {
    let shrinks = now.columns < before.columns || now.rows < before.rows;
    let grows = now.columns > before.columns || now.rows > before.rows;
    if shrinks && !grows { Content::Held } else { Content::Live }
}

/// Both shrink and growth hand off at the same point. A reversal can
/// resize away and back to the same dimensions before a frame is drawn.
pub fn shown(drawn: Drawn) -> Content {
    if drawn.resized && !drawn.at_new_size() { Content::Held } else { Content::Live }
}

/// The program's output since the slide began, as the pane's mirror counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Drawn {
    /// The grid has changed size since the slide began.
    pub resized: bool,
    /// The program has written since the grid last changed size.
    pub since_resize: bool,
    /// A full-screen program shows, which redraws itself for a new size.
    /// Otherwise the terminal's own reflow is the content at that size.
    pub redraws: bool,
}

impl Drawn {
    /// The content shows the size the slide gave it.
    pub fn at_new_size(self) -> bool {
        self.resized && (self.since_resize || !self.redraws)
    }
}

/// A primary screen can reflow before the shell clears and repaints its
/// prompt. Show the reflow immediately and keep the fallback for that clear.
pub fn discard_snapshot(landed: bool, drawn: Drawn, expired: bool) -> bool {
    landed && (expired || (drawn.resized && drawn.since_resize))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: Grid = Grid { columns: 124, rows: 31 };
    const NARROW: Grid = Grid { columns: 93, rows: 29 };
    const NOTHING: Drawn = Drawn { resized: false, since_resize: true, redraws: true };
    const RESIZED: Drawn = Drawn { resized: true, since_resize: false, redraws: true };
    const REPAINTED: Drawn = Drawn { resized: true, since_resize: true, redraws: true };
    /// A shell on the primary screen: the terminal reflowed it.
    const REFLOWED: Drawn = Drawn { resized: true, since_resize: false, redraws: false };

    #[test]
    fn edge_backgrounds_follow_the_tile_and_keep_its_cell_remainder() {
        let cell = [10., 22.];
        // A 937 x 654 destination holds 93 x 29 cells and 7 x 16 padding.
        for [w, h] in [[1245., 690.], [961., 660.], [937., 654.], [902., 625.]] {
            let end = NARROW.background_extent(cell, [w - 937., h - 654.]);
            assert_eq!(end, [w - 7., h - 16.]);
        }
    }

    #[test]
    fn expanding_a_pane_keeps_a_larger_sheet_until_landing() {
        assert_eq!(expansion_content(WIDE, NARROW), Content::Held);
        assert_eq!(expansion_content(WIDE, Grid { columns: 93, ..WIDE }), Content::Held);
        assert_eq!(expansion_content(NARROW, WIDE), Content::Live);
        assert_eq!(expansion_content(WIDE, WIDE), Content::Live);
        assert_eq!(expansion_content(WIDE, Grid { columns: 93, rows: 40 }), Content::Live);
    }

    #[test]
    fn dock_slides_show_each_repaint_or_reflow_before_landing() {
        assert_eq!(shown(NOTHING), Content::Live);
        assert_eq!(shown(RESIZED), Content::Held);
        assert_eq!(shown(REPAINTED), Content::Live);
        assert_eq!(shown(REFLOWED), Content::Live);
        assert!(!discard_snapshot(false, REPAINTED, false));
        assert!(!discard_snapshot(true, REFLOWED, false));
        assert!(!discard_snapshot(true, RESIZED, false));
        assert!(discard_snapshot(true, REPAINTED, false));
        assert!(discard_snapshot(true, REFLOWED, true));
    }
}
