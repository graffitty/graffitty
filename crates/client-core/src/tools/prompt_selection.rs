//! OSC 133 boundaries for a character selection. The VT includes both ends,
//! so the right edge stops one cell before the following prompt.
use crate::mirror::Mirror;
use anyhow::Result;
use graffitty_terminal_core::{
    protocol::prompt_rows,
    vt::{
        selection::{Order, Selection},
        terminal::{Point, PointCoordinate, PointSpace},
    },
};
use std::time::Duration;

#[derive(Default)]
pub struct Prompts {
    source: Option<(u64, u64)>,
    rows: Vec<usize>,
}

impl Prompts {
    fn targets(&mut self, pane: u64, m: &Mirror) -> Option<[[Option<usize>; 2]; 2]> {
        let selection = m.vt.selection().ok()??;
        let ordered = selection.to_ordered(&m.vt, Order::Forward).ok()?;
        if ordered.is_rectangle() {
            return None;
        }
        let columns = usize::from(m.columns);
        let index = |cell| {
            let p = m.vt.point_from_grid_ref(&cell, PointSpace::Screen).ok()??;
            Some(p.y as usize * columns + usize::from(p.x))
        };
        let start = index(ordered.start())?;
        let stop = index(ordered.end())? + 1;
        if self.source != Some((pane, m.revision)) {
            // History edges are implicit stops, even without shell integration.
            let past_last = m.vt.total_rows().ok()?;
            self.rows = prompt_rows(&m.vt);
            if self.rows.first() != Some(&0) {
                self.rows.insert(0, 0);
            }
            self.rows.push(past_last);
            self.source = Some((pane, m.revision));
        }
        let neighbors = |pos| {
            let i = self.rows.partition_point(|row| row * columns < pos);
            let j = self.rows.partition_point(|row| row * columns <= pos);
            [
                i.checked_sub(1).and_then(|k| self.rows.get(k)),
                self.rows.get(j),
            ]
            .map(|row| row.map(|r| r * columns))
        };
        let mut left = neighbors(start);
        let mut right = neighbors(stop);
        left[1] = left[1].filter(|&p| p < stop);
        right[0] = right[0].filter(|&p| p > start);
        Some([left, right.map(|at| at.and_then(|p| p.checked_sub(1)))])
    }

    /// Indexed first by end (start, end), then direction (previous, next).
    pub fn available(&mut self, pane: u64, m: &Mirror) -> [[bool; 2]; 2] {
        self.targets(pane, m)
            .unwrap_or_default()
            .map(|pair| pair.map(|at| at.is_some()))
    }

    /// Commit the selection before scrolling so a new touch can interrupt
    /// the motion without discarding any part of the requested range.
    pub fn jump(
        &mut self,
        pane: u64,
        m: &mut Mirror,
        end: bool,
        next: bool,
    ) -> Result<Option<Motion>> {
        let Some(at) = self
            .targets(pane, m)
            .and_then(|t| t[end as usize][next as usize])
        else {
            return Ok(None);
        };
        let columns = usize::from(m.columns);
        let row = at / columns;
        let bottom = m.vt.total_rows()?.saturating_sub(usize::from(m.rows));
        let Some(selection) = m.vt.selection()? else {
            return Ok(None);
        };
        let ordered = selection.to_ordered(&m.vt, Order::Forward)?;
        let cell = m.vt.grid_ref(Point::Screen(PointCoordinate {
            x: (at % columns) as u16,
            y: row as u32,
        }))?;
        let changed = if end {
            Selection::new(ordered.start(), cell, false)
        } else {
            Selection::new(cell, ordered.end(), false)
        };
        m.vt.set_selection(Some(&changed))?;
        // Leave more room on the selected side for context.
        let margin = usize::from(m.rows) / 4;
        let anchor = if end {
            usize::from(m.rows).saturating_sub(1 + margin)
        } else {
            margin
        };
        let to = bottom.saturating_sub(row.saturating_sub(anchor)) as f32;
        Ok(Some(Motion {
            from: m.scroll,
            to,
            revision: m.revision,
            written: std::cell::Cell::new(m.scroll),
        }))
    }
}

pub struct Motion {
    from: f32,
    to: f32,
    revision: u64,
    /// The scroll this motion last left: another value means something else
    /// (a wheel notch, a trackpad, a fling) scrolled since.
    written: std::cell::Cell<f32>,
}

impl Motion {
    /// Returns true while another frame is needed. Stops, leaving the view
    /// alone, once the content changed or anything else scrolled it.
    pub fn advance(&self, m: &mut Mirror, elapsed: Duration) -> bool {
        if self.revision != m.revision || self.from == self.to || m.scroll != self.written.get() {
            return false;
        }
        let t = (elapsed.as_secs_f32() / 0.18).min(1.);
        m.scroll = self.to + (self.from - self.to) * (1. - t).powi(3);
        self.written.set(m.scroll);
        t < 1.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Mirror {
        let mut m = Mirror::new(20, 3, (10, 20), Default::default()).unwrap();
        for i in 0..5 {
            m.vt.vt_write(format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{i}\r\n\x1b]133;C\x07out{i}\r\n\x1b]133;D;0\x07").as_bytes());
        }
        let cell = |x, y| {
            m.vt.grid_ref(Point::Screen(PointCoordinate { x, y }))
                .unwrap()
        };
        m.vt.set_selection(Some(&Selection::new(cell(2, 5), cell(1, 3), false)))
            .unwrap();
        m
    }
    #[test]
    fn both_handles_step_one_multiline_prompt_after_a_snapshot() {
        let mut owner = graffitty_terminal_core::new_vt(40, 8, 1024 * 1024).unwrap();
        for i in 0..5 {
            owner.vt_write(format!("\x1b]133;A\x07\r\nfolder\r\n$ \x1b]133;B\x07cmd{i}\r\n\x1b]133;C\x07out{i}\r\n\x1b]133;D;0\x07").as_bytes());
        }
        let snapshot = graffitty_terminal_core::checkpoint::capture_frontend(&mut owner).unwrap();
        let mut m = Mirror::new(40, 8, (10, 20), Default::default()).unwrap();
        let update = crate::mirror::Update {
            columns: 40, rows: 8, reset: true, exited: false, limits: Default::default(),
        };
        m.apply(&update, &snapshot).unwrap();
        let cell = |x| m.vt.grid_ref(Point::Screen(PointCoordinate { x, y: 10 })).unwrap();
        m.vt.set_selection(Some(&Selection::new(cell(2), cell(5), false))).unwrap();
        let mut p = Prompts::default();
        for (end, next, first, last) in [
            (false, false, 2, 2), (true, true, 2, 2), (true, true, 2, 3),
            (false, false, 1, 3), (false, true, 2, 3), (true, false, 2, 2),
        ] {
            p.jump(1, &mut m, end, next).unwrap().unwrap();
            let text = super::super::selected(&m.vt).unwrap();
            for i in 0..5 {
                assert_eq!(text.contains(&format!("cmd{i}")), (first..=last).contains(&i), "{text:?}");
            }
        }
    }

    #[test]
    fn both_prompt_handles_respect_the_fixed_cell_and_exclude_the_next_prompt() {
        let mut m = sample();
        let mut p = Prompts::default();
        assert_eq!(p.available(1, &m), [[true, true]; 2]);
        p.jump(1, &mut m, false, false).unwrap().unwrap();
        let motion = p.jump(1, &mut m, true, true).unwrap().unwrap();
        let text = super::super::selected(&m.vt).unwrap();
        assert!(
            text.starts_with("$ cmd1") && text.contains("out2") && !text.contains("cmd3"),
            "{text:?}"
        );
        assert!(motion.advance(&mut m, Duration::from_millis(80)));
        let mid = m.scroll;
        assert!(!motion.advance(&mut m, Duration::from_millis(180)));
        assert!(mid > 0. && mid < m.scroll);
        p.jump(1, &mut m, false, true).unwrap().unwrap();
        assert_eq!(p.available(1, &m), [[true, false], [false, true]]);
        assert!(p.jump(1, &mut m, true, false).unwrap().is_none());
        assert!(super::super::selected(&m.vt).unwrap().starts_with("$ cmd2"));
    }

    #[test]
    fn a_scroll_during_the_easing_takes_over_from_it() {
        let mut m = sample();
        let mut p = Prompts::default();
        // As above: the second jump moves the view.
        p.jump(1, &mut m, false, false).unwrap().unwrap();
        let motion = p.jump(1, &mut m, true, true).unwrap().unwrap();
        assert!(motion.advance(&mut m, Duration::from_millis(80)));
        // A line-based wheel notch (or any scroll that does not change the
        // content) moves the view meanwhile.
        let wheel = m.scroll + 1.;
        m.scroll = wheel;
        assert!(!motion.advance(&mut m, Duration::from_millis(120)), "the easing stops");
        assert_eq!(m.scroll, wheel, "and leaves the wheel's scroll");
    }

    #[test]
    fn history_edges_work_without_shell_marks_and_require_a_selection() {
        let m = sample();
        let mut p = Prompts::default();
        assert!(p.available(1, &m)[0][0]);
        m.vt.set_selection(None).unwrap();
        assert_eq!(p.available(1, &m), [[false; 2]; 2]);
        let mut plain = Mirror::new(20, 3, (10, 20), Default::default()).unwrap();
        plain
            .vt
            .vt_write(b"ordinary text\r\nline two\r\nline three\r\nlast line");
        let cell = |x| {
            plain
                .vt
                .grid_ref(Point::Screen(PointCoordinate { x, y: 0 }))
                .unwrap()
        };
        plain
            .vt
            .set_selection(Some(&Selection::new(cell(1), cell(2), false)))
            .unwrap();
        assert_eq!(p.available(2, &plain), [[true, false], [false, true]]);
        p.jump(2, &mut plain, false, false).unwrap().unwrap();
        assert_eq!(p.available(2, &plain), [[false, false], [false, true]]);
        p.jump(2, &mut plain, true, true).unwrap().unwrap();
        assert_eq!(p.available(2, &plain), [[false; 2]; 2]);
        let text = super::super::selected(&plain.vt).unwrap();
        assert!(text.starts_with("ordinary text") && text.trim_end().ends_with("last line"));
    }

    #[test]
    fn history_edges_extend_beyond_shell_marks() {
        let mut m = sample();
        let mut p = Prompts::default();
        for _ in 0..2 {
            p.jump(1, &mut m, false, false).unwrap().unwrap();
        }
        for _ in 0..3 {
            p.jump(1, &mut m, true, true).unwrap().unwrap();
        }
        assert_eq!(p.available(1, &m), [[false, true], [true, false]]);
        let text = super::super::selected(&m.vt).unwrap();
        assert!(text.starts_with("$ cmd0") && text.contains("out4"));
    }
}
