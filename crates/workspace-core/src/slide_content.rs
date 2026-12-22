//! What a terminal pane shows while a dock slide moves its tile to a new
//! grid size. Text always stays at 1x, laid out from the tile's top-left,
//! and the tile clips it.
//!
//! - A grid that shrinks keeps the content shown before the slide (held),
//!   clipped by the shrinking tile, so the tile is covered to its edges. It
//!   hands over to the live content once the tile has landed and the
//!   program has drawn at its new size ([`hands_off`]).
//! - A grid that grows shows the live content, clipped by the growing tile,
//!   once the program has drawn at the new size. A flat world holds the
//!   slide's start for that ([`ready_to_move`]); a live world (3D, glass)
//!   never holds, so the pane keeps its held content until then ([`shown`]):
//!   never a cleared or half-drawn grid, only the far side bare.
//!
//! Only a full-screen program redraws itself for a new size; elsewhere the
//! terminal's reflow is the content, as soon as it arrives. Both waits are
//! bounded by the caller's hold limit: a program that never repaints shows
//! the reflowed grid after it.

/// A terminal grid, in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub columns: u16,
    pub rows: u16,
}

/// The content a pane's tile shows mid-slide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// The content shown before the slide: the grid shrinks.
    Held,
    /// The live content: the grid grows, keeps its size, or both shrinks
    /// and grows (no content covers that tile; the live one is current).
    Live,
}

/// The content shown for a grid that was `before` when the slide began and
/// is `now`.
pub fn content(before: Grid, now: Grid) -> Content {
    let shrinks = now.columns < before.columns || now.rows < before.rows;
    let grows = now.columns > before.columns || now.rows > before.rows;
    if shrinks && !grows { Content::Held } else { Content::Live }
}

/// What the pane draws this frame: [`content`], except that a resized grid
/// whose program has not drawn at its new size yet keeps the held content.
/// The live grid then holds only the terminal's resize of the old screen,
/// or a repaint that so far cleared it. That includes a grid resized back
/// to its size at capture (a rapid reversal): its screen is the repaint for
/// the size in between.
pub fn shown(before: Grid, now: Grid, drawn: Drawn) -> Content {
    if content(before, now) == Content::Held || (drawn.resized && !drawn.at_new_size()) {
        Content::Held
    } else {
        Content::Live
    }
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

/// The tile may start moving: a grid that grows shows its live content from
/// the first moving frame, so it must hold the program's repaint first.
pub fn ready_to_move(before: Grid, now: Grid, drawn: Drawn) -> bool {
    before == now || content(before, now) == Content::Held || drawn.at_new_size()
}

/// A held pane shows its live content from now: its tile has `landed` and
/// the program has drawn at the new size, or the wait `expired`.
pub fn hands_off(landed: bool, drawn: Drawn, expired: bool) -> bool {
    landed && (drawn.at_new_size() || expired)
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
    fn a_shrinking_grid_keeps_its_content_and_a_growing_one_shows_live() {
        assert_eq!(content(WIDE, NARROW), Content::Held);
        assert_eq!(content(WIDE, Grid { columns: 93, ..WIDE }), Content::Held, "one axis shrinks");
        assert_eq!(content(NARROW, WIDE), Content::Live);
        assert_eq!(content(WIDE, WIDE), Content::Live, "the resize has not arrived, or none is due");
        assert_eq!(content(WIDE, Grid { columns: 93, rows: 40 }), Content::Live, "shrinks and grows");
    }

    #[test]
    fn only_a_growing_grid_waits_for_its_repaint_before_moving() {
        assert!(!ready_to_move(NARROW, WIDE, RESIZED), "the old content would leave the tile's far side bare");
        assert!(!ready_to_move(NARROW, WIDE, NOTHING));
        assert!(ready_to_move(NARROW, WIDE, REPAINTED));
        assert!(ready_to_move(WIDE, NARROW, RESIZED), "held content covers a shrinking tile");
        assert!(ready_to_move(WIDE, WIDE, NOTHING), "nothing to repaint");
        assert!(ready_to_move(NARROW, WIDE, REFLOWED), "a reflowed shell never waits for its program");
        assert!(!ready_to_move(NARROW, WIDE, Drawn { resized: false, ..REFLOWED }), "the resize has not arrived");
    }

    #[test]
    fn a_growing_grid_keeps_its_content_until_its_program_draws() {
        assert_eq!(shown(NARROW, WIDE, RESIZED), Content::Held, "a live world moves on: no cleared grid");
        assert_eq!(shown(NARROW, WIDE, REPAINTED), Content::Live);
        assert_eq!(shown(NARROW, WIDE, REFLOWED), Content::Live, "a reflowed shell is drawn at once");
        assert_eq!(shown(WIDE, Grid { columns: 93, rows: 40 }, RESIZED), Content::Held, "shrinks and grows");
        assert_eq!(shown(WIDE, NARROW, REPAINTED), Content::Held, "a shrinking grid keeps it until landed");
        assert_eq!(shown(WIDE, WIDE, NOTHING), Content::Live, "the resize has not arrived");
        assert_eq!(shown(WIDE, WIDE, RESIZED), Content::Held, "resized away and back, not repainted");
        assert_eq!(shown(WIDE, WIDE, REPAINTED), Content::Live);
        assert_eq!(shown(WIDE, WIDE, REFLOWED), Content::Live, "a shell's reflow back is its content");
    }

    #[test]
    fn held_content_hands_off_once_landed_and_repainted() {
        assert!(!hands_off(false, REPAINTED, false), "the tile still moves: the new grid leaves it bare");
        assert!(!hands_off(true, RESIZED, false), "landed, but the program has not drawn the new size");
        assert!(!hands_off(true, NOTHING, false), "the resize has not arrived");
        assert!(hands_off(true, REPAINTED, false));
        assert!(hands_off(true, RESIZED, true), "a program that never repaints shows the reflowed grid");
        assert!(!hands_off(false, RESIZED, true), "never mid-slide");
        assert!(hands_off(true, REFLOWED, false), "a reflowed shell shows its grid on landing");
        assert!(!discard_snapshot(true, REFLOWED, false));
        assert!(!discard_snapshot(true, RESIZED, false));
        assert!(discard_snapshot(true, REPAINTED, false));
        assert!(discard_snapshot(true, REFLOWED, true));
    }
}
