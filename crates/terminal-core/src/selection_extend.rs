//! Shift+click and Shift+drag resize a mouse selection instead of starting
//! anew. Shared by the Godot and GPUI terminals.
//!
//! - Outside the selection, the end on the press's side moves there: the
//!   selection grows that way.
//! - Inside, the end last moved (where the drag that made it ended) moves:
//!   it shrinks from that side.
//! - A word or line selection stays in whole words or lines.
use libghostty_vt::Terminal;
use libghostty_vt::screen::{GridRef, TrackedGridRef};
use libghostty_vt::selection::gesture::{Behavior, Gesture};
use libghostty_vt::selection::{Order, SelectLineOptions, SelectWordOptions, Selection};
use libghostty_vt::terminal::{Point, PointSpace};

/// A Shift+press resizing the selection, until its release.
pub struct Extend {
    /// The end that stays, tracked so it keeps its text across scrolling.
    fixed: TrackedGridRef,
    unit: Behavior,
    rectangle: bool,
}

impl Extend {
    /// Shift+press at `at`: resizes the selection and returns the resize to
    /// follow with [`Extend::to`] while the button is held. `None`, changing
    /// nothing, without a selection. `gesture` tells a word or line selection.
    pub fn press(term: &Terminal<'static, 'static>, gesture: &Gesture, at: GridRef<'_>) -> Option<Self> {
        let selection = term.selection().ok()??;
        let ordered = selection.to_ordered(term, Order::Forward).ok()?;
        let first = screen_order(term, &ordered.start())?;
        let last = screen_order(term, &ordered.end())?;
        let press = screen_order(term, &at)?;
        let moved = screen_order(term, &selection.end())?;
        let fixed = match (press < first, press > last) {
            (true, _) => ordered.end(),
            (_, true) => ordered.start(),
            _ if moved == last => ordered.start(),
            _ => ordered.end(),
        };
        let point = term.point_from_grid_ref(&fixed, PointSpace::Screen).ok()??;
        let fixed = term.track_grid_ref(Point::Screen(point)).ok()?;
        let unit = gesture.behavior(term).unwrap_or(Behavior::Cell);
        let extend = Self { fixed, unit, rectangle: selection.is_rectangle() };
        extend.to(term, at);
        Some(extend)
    }

    /// Moves the extending end to `at`, keeping the other end and the unit.
    pub fn to(&self, term: &Terminal<'static, 'static>, at: GridRef<'_>) {
        let Ok(Some(fixed)) = self.fixed.snapshot(term) else { return };
        let after = screen_order(term, &at) >= screen_order(term, &fixed);
        let unit = match self.unit {
            Behavior::Word => term.select_word(SelectWordOptions::new(at.clone())).ok().flatten(),
            Behavior::Line => term.select_line(SelectLineOptions::new(at.clone())).ok().flatten(),
            _ => None,
        };
        let moving = unit
            .and_then(|unit| unit.to_ordered(term, Order::Forward).ok())
            .map_or(at, |unit| if after { unit.end() } else { unit.start() });
        // The fixed end first, so the moving one is the end a later Shift+press moves.
        let _ = term.set_selection(Some(&Selection::new(fixed, moving, self.rectangle)));
    }
}

/// A cell's place in reading order on the whole screen: (row, column).
fn screen_order(term: &Terminal<'static, 'static>, at: &GridRef<'_>) -> Option<(u32, u16)> {
    term.point_from_grid_ref(at, PointSpace::Screen).ok().flatten().map(|point| (point.y, point.x))
}

#[cfg(test)]
mod tests {
    use super::Extend;
    use libghostty_vt::selection::Selection;
    use libghostty_vt::selection::gesture::Gesture;
    use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace};
    use libghostty_vt::Terminal;

    fn terminal() -> Terminal<'static, 'static> {
        let mut term = Terminal::new(40, 10).unwrap();
        let lines: Vec<String> = (0..10).map(|i| format!("line {i:02} alpha beta")).collect();
        term.vt_write(lines.join("\r\n").as_bytes());
        term
    }

    fn at<'a>(term: &'a Terminal<'static, 'static>, x: u16, y: u32) -> libghostty_vt::screen::GridRef<'a> {
        term.grid_ref(Point::Viewport(PointCoordinate { x, y })).unwrap()
    }

    /// The selection's ends as written: (first, last moved), each [column, row].
    fn ends(term: &Terminal<'static, 'static>) -> ([u16; 2], [u16; 2]) {
        let selection = term.selection().unwrap().unwrap();
        let cell = |r| {
            let p = term.point_from_grid_ref(&r, PointSpace::Viewport).unwrap().unwrap();
            [p.x, p.y as u16]
        };
        (cell(selection.start()), cell(selection.end()))
    }

    fn select(term: &Terminal<'static, 'static>, from: [u16; 2], to: [u16; 2]) {
        let selection = Selection::new(at(term, from[0], from[1].into()), at(term, to[0], to[1].into()), false);
        term.set_selection(Some(&selection)).unwrap();
    }

    #[test]
    fn shift_press_grows_outside_and_shrinks_from_the_end_last_moved() {
        let term = terminal();
        let gesture = Gesture::new().unwrap();
        assert!(Extend::press(&term, &gesture, at(&term, 3, 3)).is_none(), "no selection, nothing to resize");
        select(&term, [2, 3], [8, 3]);
        Extend::press(&term, &gesture, at(&term, 14, 3)).unwrap();
        assert_eq!(ends(&term), ([2, 3], [14, 3]), "after it: the end grows");
        Extend::press(&term, &gesture, at(&term, 0, 3)).unwrap();
        assert_eq!(ends(&term), ([14, 3], [0, 3]), "before it: the start grows, the end stays");
        Extend::press(&term, &gesture, at(&term, 10, 3)).unwrap();
        assert_eq!(ends(&term), ([14, 3], [10, 3]), "inside: the end last moved (the start) moves");
        // Dragged backward: the start is where that drag ended.
        select(&term, [11, 5], [4, 5]);
        Extend::press(&term, &gesture, at(&term, 8, 5)).unwrap();
        assert_eq!(ends(&term), ([11, 5], [8, 5]));
    }

    #[test]
    fn shift_click_after_a_double_click_extends_through_the_whole_target_word() {
        use libghostty_vt::selection::gesture::{PressEvent, ReleaseEvent};
        use std::time::Duration;
        let mut term = Terminal::new(80, 20).unwrap();
        term.vt_write(b"line 000 alpha beta gamma");
        let mut gesture = Gesture::new().unwrap();
        for millis in [0, 100] {
            let selection = PressEvent::new().unwrap()
                .set_repeat_interval(Duration::from_millis(500)).unwrap()
                .set_repeat_distance(10.).unwrap()
                .set_time(Duration::from_millis(millis)).unwrap()
                .set_position(105., 10.).unwrap()
                .apply(&mut gesture, &term, at(&term, 10, 0)).unwrap();
            term.set_selection(selection.as_ref()).unwrap();
            ReleaseEvent::new().unwrap().apply(&mut gesture, &term, Some(at(&term, 10, 0))).unwrap();
        }
        assert_eq!(ends(&term), ([9, 0], [13, 0]));
        Extend::press(&term, &gesture, at(&term, 21, 0)).unwrap();
        assert_eq!(ends(&term), ([9, 0], [24, 0]));
    }

    #[test]
    fn a_held_shift_press_follows_the_pointer() {
        let term = terminal();
        let gesture = Gesture::new().unwrap();
        select(&term, [2, 3], [8, 3]);
        let extend = Extend::press(&term, &gesture, at(&term, 12, 3)).unwrap();
        extend.to(&term, at(&term, 5, 6));
        assert_eq!(ends(&term), ([2, 3], [5, 6]));
        extend.to(&term, at(&term, 0, 1));
        assert_eq!(ends(&term), ([2, 3], [0, 1]), "past the fixed end, it runs the other way");
    }
}
