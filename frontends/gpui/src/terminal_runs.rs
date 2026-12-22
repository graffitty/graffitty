//! Retain only immutable grid data. Texture hits skip this cache entirely.
use super::terminal_fonts::FontSet;
use gpui::SharedString;
use graffitty_protocol::{Cell, Frame};
use graffitty_terminal_core::{screen::Decorations, text_runs::take_run};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

pub struct Run {
    pub next: usize,
    pub text: SharedString,
    pub width: u16,
}

#[derive(Default)]
pub struct Row {
    dirty: bool,
    blinking: bool,
    bytes: usize,
    pub runs: Vec<Run>,
    pub backgrounds: Vec<usize>,
}

pub fn run(
    cells: &[Cell],
    i: &mut usize,
    row: u16,
    cursor: Option<u16>,
    fonts: &FontSet,
    decorations: Option<&Decorations>,
    group: bool,
    mut aligned: impl FnMut(u16) -> bool,
) -> Run {
    let decoration = |col| decorations.and_then(|d| d.get(&(row, col)));
    let first = decoration(cells[*i].0);
    let (text, width) = take_run(cells, i, cursor, group, |c, a, b| {
        decoration(c) == first && fonts.same_face(a, b) && aligned(c)
    });
    Run {
        next: *i,
        text: text.into(),
        width,
    }
}

struct Entry {
    frame: Weak<Frame>,
    fonts: Weak<FontSet>,
    decorations: Option<Weak<Decorations>>,
    rows: Option<Rc<Vec<Row>>>,
    damage: Option<std::ops::Range<usize>>,
    blinking: Option<bool>,
    min_free: usize,
    bytes: usize,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<*const Frame, Entry>,
    bytes: usize,
}

const LIMIT: usize = 16 * 1024 * 1024;
const MAX_FRAMES: usize = 512;

impl Cache {
    // The old frame is still alive here. Compare its cells once, then move
    // the prepared rows across without keeping the old terminal alive.
    fn replace(&mut self, old: &Rc<Frame>, frame: &Rc<Frame>, decorations: &Rc<Decorations>) {
        let Some(mut e) = self.entries.remove(&Rc::as_ptr(old)) else {
            return;
        };
        self.bytes -= e.bytes;
        if old.background != frame.background
            || old.columns != frame.columns
            || old.lines.len() != frame.lines.len()
        {
            return;
        }
        // Progress output can replace the frame between every pair of paints.
        // Carry the admission marker if there is a row worth retaining.
        if e.rows.is_none() {
            if e.min_free == 0
                && old
                    .lines
                    .iter()
                    .zip(&frame.lines)
                    .any(|(a, b)| !a.is_empty() && a == b)
            {
                e.frame = Rc::downgrade(frame);
                e.decorations = Some(Rc::downgrade(decorations));
                e.blinking = None;
                self.entries.insert(Rc::as_ptr(frame), e);
            }
            return;
        }
        let Some(rows) = e.rows.as_mut().and_then(Rc::get_mut) else {
            return;
        };
        let old_decorations = e.decorations.as_ref().and_then(Weak::upgrade);
        if e.decorations.is_some() && old_decorations.is_none() {
            return;
        }
        let empty = Decorations::new();
        let prev = old_decorations.as_deref().unwrap_or(&empty);
        // Earlier unpainted edits are still marked on the rows. Recompute both
        // ends since the next update may precede the original dirty region.
        e.damage = None;
        for (i, row) in rows.iter_mut().enumerate() {
            let r = i as u16;
            let cursor = |f: &Frame| match f.cursor.as_slice() {
                [x, y] if *y == r => Some(*x),
                _ => None,
            };
            let range = (r, 0)..=(r, u16::MAX);
            row.dirty |= cursor(old) != cursor(frame)
                || old.lines[i] != frame.lines[i]
                || !prev.range(range.clone()).eq(decorations.range(range));
            if row.dirty {
                e.damage.get_or_insert(i..i + 1).end = i + 1;
            }
        }
        // The terminal-bench direct A/B retains no ink, like `not(retained_ink)`.
        #[cfg(retained_ink)]
        if !super::terminal::bench_direct_text()
            && old.rows == frame.rows
            && old.font_size == frame.font_size
            && old.foreground == frame.foreground
            && old.cursor_style == frame.cursor_style
            && old.cursor_color == frame.cursor_color
            && !frame.exited
            && frame.lines.len() == usize::from(frame.rows)
        {
            super::terminal_cache::advance(
                old,
                frame,
                old_decorations.as_ref(),
                decorations,
                e.damage.clone(),
            );
        }
        e.blinking = None;
        e.frame = Rc::downgrade(frame);
        e.decorations = Some(Rc::downgrade(decorations));
        self.bytes += e.bytes;
        self.entries.insert(Rc::as_ptr(frame), e);
    }

    fn blinking(&mut self, frame: &Rc<Frame>) -> bool {
        let scan = |cells: &Vec<Cell>| cells.iter().any(|cell| cell.5 & 32 != 0);
        let Some(entry) = self.entries.get_mut(&Rc::as_ptr(frame)) else {
            return frame.lines.iter().any(scan);
        };
        *entry.blinking.get_or_insert_with(|| match &entry.rows {
            Some(rows) => rows.iter().zip(&frame.lines).any(|(row, cells)| {
                if row.dirty { scan(cells) } else { row.blinking }
            }),
            None => frame.lines.iter().any(scan),
        })
    }

    #[cfg(any(test, retained_ink))]
    fn stable(&self, frame: &Rc<Frame>) -> bool {
        self.entries
            .get(&Rc::as_ptr(frame))
            .is_some_and(|e| e.rows.is_some() && e.damage.is_none())
    }

    fn prune(&mut self) {
        self.entries.retain(|_, e| {
            let live = e.frame.strong_count() > 0
                && e.fonts.strong_count() > 0
                && e.decorations.as_ref().is_none_or(|d| d.strong_count() > 0);
            if !live {
                self.bytes -= e.bytes;
            }
            live
        });
    }

    fn get(
        &mut self,
        frame: &Rc<Frame>,
        fonts: &Rc<FontSet>,
        decorations: Option<&Rc<Decorations>>,
    ) -> Option<Rc<Vec<Row>>> {
        let key = Rc::as_ptr(frame);
        let entry = self.entries.get_mut(&key);
        let Some(e) = entry.filter(|e| {
            e.fonts.as_ptr() == Rc::as_ptr(fonts)
                && e.decorations.as_ref().map(Weak::as_ptr) == decorations.map(Rc::as_ptr)
        }) else {
            // A busy terminal may replace the frame on every draw. Admit on reuse.
            if let Some(old) = self.entries.remove(&key) {
                self.bytes -= old.bytes;
            }
            if self.entries.len() < MAX_FRAMES {
                self.entries.insert(
                    key,
                    Entry {
                        frame: Rc::downgrade(frame),
                        fonts: Rc::downgrade(fonts),
                        decorations: decorations.map(Rc::downgrade),
                        rows: None,
                        damage: None,
                        blinking: None,
                        min_free: 0,
                        bytes: 0,
                    },
                );
            }
            return None;
        };
        if e.damage.is_none()
            && let Some(rows) = &e.rows
        {
            return Some(rows.clone());
        }
        let mut prior = e
            .rows
            .take()
            .and_then(Rc::into_inner)
            .unwrap_or_default()
            .into_iter();
        self.bytes -= e.bytes;
        e.bytes = 0;
        e.damage = None;
        let mut bytes = frame.lines.len() * size_of::<Row>();
        let available = LIMIT - self.bytes;
        if bytes.max(e.min_free) > available {
            return None;
        }
        let mut rows = Vec::with_capacity(frame.lines.len());
        for (r, cells) in frame.lines.iter().enumerate() {
            if let Some(row) = prior.next()
                && !row.dirty
            {
                bytes += row.bytes;
                if bytes > available {
                    e.min_free = bytes;
                    return None;
                }
                rows.push(row);
                continue;
            }
            let start_bytes = bytes;
            let mut row = Row::default();
            let cursor = match frame.cursor.as_slice() {
                [x, y] if *y as usize == r => Some(*x),
                _ => None,
            };
            let mut i = 0;
            while i < cells.len() {
                let start = i;
                let item = run(
                    cells,
                    &mut i,
                    r as u16,
                    cursor,
                    fonts,
                    decorations.map(Rc::as_ref),
                    true,
                    |_| true,
                );
                row.blinking |= cells[start].5 & 32 != 0;
                if cells[start].4 != frame.background {
                    row.backgrounds.extend(start..i);
                }
                bytes += item.text.len() + 2 * size_of::<usize>();
                row.runs.push(item);
            }
            bytes += row.runs.capacity() * size_of::<Run>()
                + row.backgrounds.capacity() * size_of::<usize>();
            if bytes > available {
                // Avoid rebuilding the same rejected prefix on every redraw.
                e.min_free = bytes;
                return None;
            }
            row.bytes = bytes - start_bytes;
            rows.push(row);
        }
        e.bytes = bytes;
        self.bytes += bytes;
        Some(e.rows.insert(Rc::new(rows)).clone())
    }
}

thread_local! { static CACHE: RefCell<Cache> = Default::default(); }

pub fn replace(old: &Rc<Frame>, frame: &Rc<Frame>, decorations: &Rc<Decorations>) {
    CACHE.with_borrow_mut(|cache| cache.replace(old, frame, decorations));
}

pub fn begin_frame() {
    CACHE.with_borrow_mut(Cache::prune);
}

pub fn blinking(frame: &Rc<Frame>) -> bool {
    CACHE.with_borrow_mut(|cache| cache.blinking(frame))
}

/// Wait for reuse before spending a texture on a stationary terminal.
#[cfg(retained_ink)]
pub fn retain_ink(frame: &Rc<Frame>) -> bool {
    CACHE.with_borrow(|cache| {
        if cache.stable(frame) {
            return true;
        }
        cache
            .entries
            .get(&Rc::as_ptr(frame))
            .and_then(|e| e.damage.as_ref())
            .is_some_and(|range| super::terminal_cache::small_update(range, frame.rows))
    })
}

pub fn retained(
    frame: &Rc<Frame>,
    fonts: &Rc<FontSet>,
    decorations: Option<&Rc<Decorations>>,
) -> Option<Rc<Vec<Row>>> {
    CACHE.with_borrow_mut(|cache| cache.get(frame, fonts, decorations))
}

// Cache painted line layouts only at their exact metrics. Glyph masks stay in
// GPUI's atlas. A tiny camera scale change must never stretch a previous line.
#[derive(Hash, PartialEq, Eq)]
struct Shape {
    window: gpui::WindowId,
    fonts: *const FontSet,
    text: SharedString,
    metrics: [u32; 3],
    color: [u32; 4],
    flags: u8,
    wide: bool,
}
type Lines = lru::LruCache<Shape, (Weak<FontSet>, Rc<gpui::ShapedLine>)>;
thread_local! {
    // A zoom can produce thousands of one-frame sizes. Reuse repeated
    // runs within a frame without evicting the layouts needed on landing.
    static MOVING_LINES: RefCell<Lines> = RefCell::new(Lines::new(std::num::NonZeroUsize::new(128).unwrap()));
    static LINES: RefCell<Lines> = RefCell::new(Lines::new(std::num::NonZeroUsize::new(1024).unwrap()));
}

pub fn close_window(id: gpui::WindowId) {
    for cache in [&LINES, &MOVING_LINES] {
        cache.with_borrow_mut(|lines| {
            // A closed window may take its platform text system with it.
            if lines.iter().any(|(k, _)| k.window == id) {
                lines.clear();
            }
        });
    }
}

pub fn shaped(
    window: gpui::WindowId,
    fonts: &Rc<FontSet>,
    text: &SharedString,
    metrics: [f32; 3],
    color: gpui::Rgba,
    flags: u8,
    wide: bool,
    moving: bool,
    build: impl FnOnce() -> gpui::ShapedLine,
) -> Rc<gpui::ShapedLine> {
    let key = Shape {
        window,
        fonts: Rc::as_ptr(fonts),
        text: text.clone(),
        metrics: metrics.map(f32::to_bits),
        color: [color.r, color.g, color.b, color.a].map(f32::to_bits),
        flags,
        wide,
    };
    let cache = if moving { &MOVING_LINES } else { &LINES };
    if let Some(line) = cache.with_borrow_mut(|lines| lines.get(&key).map(|(_, line)| line.clone()))
    {
        return line;
    }
    let line = Rc::new(build());
    cache.with_borrow_mut(|lines| lines.put(key, (Rc::downgrade(fonts), line.clone())));
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use graffitty_terminal_core::screen::{CellDecoration, Underline};

    #[test]
    fn zoom_runs_reuse_exact_metrics_without_evicting_the_landing_layout() {
        let window = gpui::WindowId::from(12);
        let fonts = Rc::new(FontSet::default());
        let text = SharedString::from("prompt");
        let layout = |size: f32, moving| {
            shaped(window, &fonts, &text, [size, 8., 1.], gpui::Rgba::default(),
                0, false, moving, gpui::ShapedLine::default)
        };
        let rest = layout(14., false);
        for step in 1..=1100 {
            let size = 14. + step as f32 / 1000.;
            let first = layout(size, true);
            assert!(Rc::ptr_eq(&first, &layout(size, true)));
            assert!(!Rc::ptr_eq(&first, &rest));
        }
        assert!(Rc::ptr_eq(&rest, &layout(14., false)));
        close_window(window);
        assert!(!Rc::ptr_eq(&rest, &layout(14., false)));
        assert_eq!(MOVING_LINES.with_borrow(|lines| lines.len()), 0);
        close_window(window);
    }

    fn fixture(cols: u16, rows: u16) -> Frame {
        let cells: Vec<_> = (0..cols)
            .map(|i| Cell(i, 1, "x".into(), "fg".into(), "bg".into(), 0))
            .collect();
        Frame {
            columns: cols,
            rows,
            foreground: "fg".into(),
            background: "bg".into(),
            title: String::new(),
            exited: false,
            font_size: 16,
            cursor: vec![],
            cursor_color: None,
            cursor_style: 0,
            input_modes: vec![],
            kitty_keys: 0,
            lines: vec![cells; rows as usize],
        }
    }

    #[test]
    fn reuse_requires_the_same_frame_fonts_and_decorations() {
        let mut cache = Cache::default();
        let fonts = Rc::new(FontSet::default());
        let mut data = fixture(8, 1);
        data.cursor = vec![2, 0];
        for cell in &mut data.lines[0][4..6] {
            cell.4 = "highlight".into();
        }
        let frame = Rc::new(data);
        assert!(cache.get(&frame, &fonts, None).is_none());
        let a = cache.get(&frame, &fonts, None).unwrap();
        assert_eq!(a[0].backgrounds, [4, 5]);
        assert_eq!(
            a[0].runs.iter().map(|r| r.width).collect::<Vec<_>>(),
            [2, 1, 1, 2, 2]
        );
        assert!(Rc::ptr_eq(&a, &cache.get(&frame, &fonts, None).unwrap()));
        let dec = Rc::new(Decorations::from([(
            (0, 1),
            CellDecoration {
                underline: Underline::Single,
                underline_color: None,
                overline: false,
            },
        )]));
        assert!(cache.get(&frame, &fonts, Some(&dec)).is_none());
        let b = cache.get(&frame, &fonts, Some(&dec)).unwrap();
        assert_eq!(b[0].runs[0].width, 1);
        assert!(
            cache
                .get(&frame, &Rc::new(FontSet::default()), Some(&dec))
                .is_none()
        );
        let new_frame = Rc::new((*frame).clone());
        assert!(cache.get(&new_frame, &fonts, None).is_none());
        drop(frame);
        drop(new_frame);
        cache.prune();
        assert_eq!((cache.entries.len(), cache.bytes), (0, 0));
    }

    #[test]
    fn one_shot_output_and_full_cache_do_not_rebuild_rows() {
        let fonts = Rc::new(FontSet::default());
        let mut cache = Cache::default();
        for _ in 0..100 {
            cache.prune();
            assert!(cache.get(&Rc::new(fixture(10, 1)), &fonts, None).is_none());
            assert_eq!((cache.entries.len(), cache.bytes), (1, 0));
        }
        cache.prune();
        let frame = Rc::new(fixture(10, 1));
        cache.bytes = LIMIT - size_of::<Row>();
        for _ in 0..3 {
            assert!(cache.get(&frame, &fonts, None).is_none());
        }
        assert!(cache.entries[&Rc::as_ptr(&frame)].min_free > size_of::<Row>());
        cache.bytes = 0;
        assert!(cache.get(&frame, &fonts, None).is_some());
        drop(frame);
        cache.prune();
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn progress_reuses_stationary_rows_and_invalidates_both_cursor_rows() {
        let mut cache = Cache::default();
        let mut frame = fixture(80, 4);
        frame.cursor = vec![3, 0];
        let a = Rc::new(frame);
        let fonts = Rc::new(FontSet::default());
        let dec = Rc::new(Decorations::new());
        cache.get(&a, &fonts, Some(&dec));
        let first = cache.get(&a, &fonts, Some(&dec)).unwrap();
        let allocation = first[2].runs.as_ptr();
        drop(first);
        let mut next = (*a).clone();
        next.cursor[1] = 1;
        next.lines[3][0].2 = "5".into();
        let b = Rc::new(next);
        cache.replace(&a, &b, &dec);
        let second = cache.get(&b, &fonts, Some(&dec)).unwrap();
        assert_eq!(second[0].runs.len(), 1);
        assert_eq!(second[1].runs.len(), 3);
        assert_eq!(second[2].runs.as_ptr(), allocation);
        assert!(second[3].runs[0].text.starts_with('5'));
        drop(b);
        cache.prune();
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn pending_damage_includes_updates_before_and_after_the_first_edit() {
        let mut cache = Cache::default();
        let fonts = Rc::new(FontSet::default());
        let dec = Rc::new(Decorations::new());
        let mut frame = Rc::new(fixture(20, 24));
        cache.get(&frame, &fonts, Some(&dec));
        cache.get(&frame, &fonts, Some(&dec));
        for row in [12, 10, 13] {
            let mut data = (*frame).clone();
            data.lines[row][0].2 = "a".into();
            let next = Rc::new(data);
            cache.replace(&frame, &next, &dec);
            frame = next;
        }
        assert_eq!(cache.entries[&Rc::as_ptr(&frame)].damage, Some(10..14));
        let rows = cache.get(&frame, &fonts, Some(&dec)).unwrap();
        assert!(rows[10].runs[0].text.starts_with('a'));
        assert!(rows[13].runs[0].text.starts_with('a'));
        assert!(cache.stable(&frame));
    }

    #[test]
    fn changing_output_invalidates_stationary_ink_and_blink_metadata() {
        let mut cache = Cache::default();
        let fonts = Rc::new(FontSet::default());
        let decorations = Rc::new(Decorations::new());
        let frame = Rc::new(fixture(8, 2));
        cache.get(&frame, &fonts, Some(&decorations));
        assert!(!cache.stable(&frame));
        cache.get(&frame, &fonts, Some(&decorations));
        assert!(cache.stable(&frame));
        assert!(!cache.blinking(&frame));
        let mut changed = (*frame).clone();
        changed.lines[1][0].5 |= 32;
        let next = Rc::new(changed);
        cache.replace(&frame, &next, &decorations);
        assert!(!cache.stable(&next));
        assert!(cache.blinking(&next));
        cache.get(&next, &fonts, Some(&decorations));
        assert!(cache.stable(&next));
    }

    #[test]
    fn cold_progress_reuses_rows_even_when_every_paint_has_a_new_frame() {
        let fonts = Rc::new(FontSet::default());
        let dec = Rc::new(Decorations::new());
        let mut frames = vec![];
        for tick in 0..32 {
            let mut data = fixture(120, 40);
            data.lines[39][0].2 = char::from(b'A' + tick).to_string();
            if (4..8).contains(&tick) {
                data.lines[3][17].5 |= 32;
            }
            frames.push(Rc::new(data));
        }
        let mut cache = Cache::default();
        let mut allocation = None;
        let start = std::time::Instant::now();
        for (i, frame) in frames.iter().enumerate() {
            if i > 0 {
                cache.replace(&frames[i - 1], frame, &dec);
            }
            assert_eq!(cache.blinking(frame), (4..8).contains(&i));
            let rows = cache.get(frame, &fonts, Some(&dec));
            if i == 0 {
                assert!(rows.is_none());
                continue;
            }
            let rows = rows.unwrap();
            assert_eq!(
                rows[0].runs.as_ptr(),
                *allocation.get_or_insert(rows[0].runs.as_ptr())
            );
            assert!(rows[39].runs[0].text.starts_with(&frame.lines[39][0].2));
        }
        eprintln!(
            "120x40 progress cache maintenance per update {:?}",
            start.elapsed() / 32
        );
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn compare_repeated_grid_preparation() {
        let frame = Rc::new(fixture(120, 40));
        let fonts = Rc::new(FontSet::default());
        let mut cache = Cache::default();
        cache.get(&frame, &fonts, None);
        let rows = cache.get(&frame, &fonts, None).unwrap();
        for (r, cells) in frame.lines.iter().enumerate() {
            let mut i = 0;
            for saved in &rows[r].runs {
                let fresh = run(cells, &mut i, r as u16, None, &fonts, None, true, |_| true);
                assert_eq!(
                    (&saved.text, saved.width, saved.next),
                    (&fresh.text, fresh.width, fresh.next)
                );
            }
            assert_eq!(i, cells.len());
        }
        let mut measure = |reuse: bool| {
            let start = std::time::Instant::now();
            for _ in 0..200 {
                if reuse {
                    cache.prune();
                    let saved = cache.get(&frame, &fonts, None).unwrap();
                    for row in saved.iter() {
                        for item in &row.runs {
                            std::hint::black_box(item.text.clone());
                        }
                    }
                } else {
                    for (r, cells) in frame.lines.iter().enumerate() {
                        let mut i = 0;
                        while i < cells.len() {
                            let item =
                                run(cells, &mut i, r as u16, None, &fonts, None, true, |_| true);
                            std::hint::black_box(item.text);
                        }
                    }
                }
            }
            start.elapsed() / 200
        };
        eprintln!(
            "120x40 run preparation, fresh {:?}, retained {:?}",
            measure(false),
            measure(true)
        );
    }
}
