//! In-flight particles take the color of the glyph their key printed, once
//! it renders (Godot's ParticleTints). Bursts are matched in input order:
//! several keys can share a pre-output cursor, yet each owns its own glyph.
use graffitty_protocol::Frame;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Godot's TerminalEffects2D tint_poll.
pub(super) const INTERVAL: Duration = Duration::from_millis(50);
/// The longest run of keys matched together.
const RUN: usize = 64;

/// One burst's key: where it was typed, and what was typed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    pub id: u64,
    pub cell: [usize; 2],
    pub unicode: u32,
    resolved: Option<usize>,
    /// The rendered glyph's foreground, once it matched.
    pub foreground: Option<String>,
}

#[derive(Default)]
pub(super) struct Tints {
    sources: BTreeMap<u64, Source>,
    next: u64,
    polled: Option<Instant>,
}

impl Tints {
    /// A burst for `key` typed at `cell`; None for control keys.
    pub fn add(&mut self, cell: [usize; 2], key: Option<char>) -> Option<u64> {
        let key = key.filter(|key| !key.is_control())?;
        self.next += 1;
        self.sources.insert(self.next, Source { id: self.next, cell, unicode: key as u32, resolved: None, foreground: None });
        Some(self.next)
    }

    pub fn foreground(&self, id: Option<u64>) -> Option<&str> {
        self.sources.get(&id?)?.foreground.as_deref()
    }

    /// Every 50 ms: forget bursts no particle uses, then match the rest.
    /// Returns whether it ran.
    pub fn poll(&mut self, now: Instant, live: &[u64], frame: &Frame) -> bool {
        if self.polled.is_some_and(|at| now.duration_since(at) < INTERVAL) {
            return false;
        }
        self.polled = Some(now);
        self.sources.retain(|id, _| live.contains(id));
        if self.sources.is_empty() {
            self.polled = None;
            return false;
        }
        refresh(&mut self.sources, frame);
        true
    }
}

/// Rendered glyphs by cell index: (code point, wide, foreground).
fn glyphs(frame: &Frame) -> BTreeMap<usize, (u32, bool, &str)> {
    let columns = frame.columns as usize;
    let mut cells = BTreeMap::new();
    for (row, line) in frame.lines.iter().enumerate() {
        for cell in line {
            if let Some(ch) = cell.2.chars().next() {
                cells.insert(row * columns + cell.0 as usize, (ch as u32, cell.1 == 2, cell.3.as_str()));
            }
        }
    }
    cells
}

/// ParticleTints.refresh: split the bursts into runs of consecutive keys
/// typed at most two cells apart, and resolve each run.
fn refresh(sources: &mut BTreeMap<u64, Source>, frame: &Frame) {
    let columns = frame.columns as usize;
    if columns == 0 {
        return;
    }
    let cells = glyphs(frame);
    let index = |cell: [usize; 2]| cell[1] * columns + cell[0];
    let mut run: Vec<&mut Source> = Vec::new();
    for source in sources.values_mut() {
        if let Some(previous) = run.last() {
            let distance = index(source.cell) as i64 - index(previous.cell) as i64;
            if source.id != previous.id + 1 || !(0..=2).contains(&distance) || run.len() >= RUN {
                resolve(&mut run, &cells, columns);
                run.clear();
            }
        }
        run.push(source);
    }
    resolve(&mut run, &cells, columns);
}

/// ParticleTints._resolve: try the recorded start, then (for several keys)
/// nearby starts where the whole run matches a stale render's offset.
fn resolve(run: &mut [&mut Source], cells: &BTreeMap<usize, (u32, bool, &str)>, columns: usize) {
    let Some(first) = run.first() else { return };
    let index = |cell: [usize; 2]| cell[1] * columns + cell[0];
    let anchor = first.resolved.unwrap_or(index(first.cell));
    let mut starts = vec![anchor];
    if run.len() > 1 {
        for offset in 1..=run.len() {
            starts.push(anchor + offset);
            if anchor >= offset {
                starts.push(anchor - offset);
            }
        }
    }
    for start in starts {
        let mut at = start;
        let mut matched = Vec::new();
        for source in run.iter() {
            if source.resolved.is_some_and(|resolved| resolved != at) {
                break;
            }
            match cells.get(&at) {
                Some((cp, wide, _)) if *cp == source.unicode => {
                    matched.push(at);
                    at += if *wide { 2 } else { 1 };
                }
                _ => break,
            }
        }
        if matched.len() == run.len() {
            for (source, at) in run.iter_mut().zip(matched) {
                source.resolved = Some(at);
            }
            break;
        }
    }
    for source in run.iter_mut() {
        let at = source.resolved.unwrap_or(index(source.cell));
        if let Some((cp, _, foreground)) = cells.get(&at)
            && *cp == source.unicode
        {
            source.foreground = Some(foreground.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graffitty_protocol::Cell;

    fn frame(row: &[(u16, &str, &str)]) -> Frame {
        Frame {
            columns: 10, rows: 2, foreground: "#ffffff".into(), background: "#000000".into(), title: String::new(),
            exited: false, font_size: 14, cursor: vec![0, 0], cursor_color: None, cursor_style: 0, input_modes: vec![], kitty_keys: 0,
            lines: vec![vec![], row.iter().map(|(col, text, fg)| Cell(*col, 1, text.to_string(), fg.to_string(), String::new(), 0)).collect()],
        }
    }

    #[test]
    fn keys_typed_at_one_cursor_take_their_own_glyphs() {
        let mut tints = Tints::default();
        let now = Instant::now();
        // Three keys before any output: all recorded at the same cell.
        let ids: Vec<_> = "abc".chars().map(|key| tints.add([2, 1], Some(key)).unwrap()).collect();
        let rendered = frame(&[(2, "a", "#ff0000"), (3, "b", "#00ff00"), (4, "c", "#0000ff")]);
        assert!(tints.poll(now, &ids, &rendered));
        assert_eq!(tints.foreground(Some(ids[0])), Some("#ff0000"));
        assert_eq!(tints.foreground(Some(ids[2])), Some("#0000ff"));
        // Within 50 ms nothing runs; unused bursts are dropped at the next poll.
        assert!(!tints.poll(now + Duration::from_millis(10), &ids, &rendered));
        tints.poll(now + Duration::from_millis(60), &ids[..1], &rendered);
        assert_eq!(tints.foreground(Some(ids[2])), None);
    }

    #[test]
    fn a_stale_render_offset_matches_only_the_whole_run() {
        let mut tints = Tints::default();
        let ids: Vec<_> = "xy".chars().map(|key| tints.add([5, 1], Some(key)).unwrap()).collect();
        let shifted = frame(&[(6, "x", "#111111"), (7, "y", "#222222")]);
        tints.poll(Instant::now(), &ids, &shifted);
        assert_eq!(tints.foreground(Some(ids[1])), Some("#222222"));
        let mut lone = Tints::default();
        let id = lone.add([5, 1], Some('x')).unwrap();
        lone.poll(Instant::now(), &[id], &shifted);
        assert_eq!(lone.foreground(Some(id)), None, "one key never borrows a neighbour");
        assert_eq!(lone.add([0, 0], Some('\r')), None);
    }

    #[test]
    fn repeated_keys_match_in_order_and_receive_late_highlighting_after_300ms() {
        let mut tints = Tints::default();
        let now = Instant::now();
        let a = tints.add([4, 1], Some('a')).unwrap();
        let b = tints.add([4, 1], Some('a')).unwrap();
        let initial = frame(&[(4, "a", "#ffffff"), (5, "a", "#ffffff")]);
        assert!(tints.poll(now, &[a, b], &initial));
        assert_eq!(tints.foreground(Some(a)), Some("#ffffff"));
        assert_eq!(tints.foreground(Some(b)), Some("#ffffff"));

        let highlighted = frame(&[(4, "a", "#ff0000"), (5, "a", "#0000ff")]);
        assert!(tints.poll(now + Duration::from_millis(350), &[a, b], &highlighted));
        assert_eq!(tints.foreground(Some(a)), Some("#ff0000"));
        assert_eq!(tints.foreground(Some(b)), Some("#0000ff"));
    }

    #[test]
    fn resolved_bursts_do_not_redirect_to_a_different_word() {
        let mut tints = Tints::default();
        let now = Instant::now();
        let a = tints.add([4, 1], Some('a')).unwrap();
        let b = tints.add([4, 1], Some('b')).unwrap();
        let initial = frame(&[(4, "a", "#ff0000"), (5, "b", "#ff0000")]);
        assert!(tints.poll(now, &[a, b], &initial));
        assert_eq!(tints.foreground(Some(a)), Some("#ff0000"));
        assert_eq!(tints.foreground(Some(b)), Some("#ff0000"));

        let replaced = frame(&[(4, "x", "#ffffff"), (5, "a", "#0000ff"), (6, "b", "#0000ff")]);
        assert!(tints.poll(now + Duration::from_millis(60), &[a, b], &replaced));
        assert_eq!(tints.foreground(Some(a)), Some("#ff0000"));
        assert_eq!(tints.foreground(Some(b)), Some("#ff0000"));
    }

    #[test]
    fn wide_character_run_wraps_to_next_row() {
        let mut tints = Tints::default();
        let a = tints.add([6, 0], Some('한')).unwrap();
        let b = tints.add([6, 0], Some('b')).unwrap();
        let wrapped = Frame {
            columns: 8,
            rows: 2,
            foreground: "#ffffff".into(),
            background: "#000000".into(),
            title: String::new(),
            exited: false,
            font_size: 14,
            cursor: vec![1, 1],
            cursor_color: None,
            cursor_style: 0,
            input_modes: vec![],
            kitty_keys: 0,
            lines: vec![
                vec![Cell(6, 2, "한".into(), "#ff0000".into(), String::new(), 0)],
                vec![Cell(0, 1, "b".into(), "#0000ff".into(), String::new(), 0)],
            ],
        };
        assert!(tints.poll(Instant::now(), &[a, b], &wrapped));
        assert_eq!(tints.foreground(Some(a)), Some("#ff0000"));
        assert_eq!(tints.foreground(Some(b)), Some("#0000ff"));
    }
}
