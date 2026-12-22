//! Literal, visible-screen search with continuation-safe jump labels.
//!
//! Hangul syllables and jamo are decomposed into two-set (2-beolsik) jamo
//! keystrokes so Latin queries like `gks` match `한` and `gk` matches both
//! `하` and `한`, while direct Hangul queries also match Hangul prefixes.
use super::{CopyMode, Effect, MAX_MATCHES, Pos, SPACER, Search, Span, Terminal, Text, literal_regex};
use libghostty_vt::terminal::ScrollViewport;
use std::collections::HashSet;

const LABELS: &str = "asdfghjklqwertyuiopzxcvbnmASDFGHJKLQWERTYUIOPZXCVBNM";

/// Two-set (2-beolsik) keystrokes for Unicode Hangul initial consonants (U+1100..=U+1112).
const INITIALS: [char; 19] = [
    'r', 'R', 's', 'e', 'E', 'f', 'a', 'q', 'Q', 't', 'T', 'd', 'w', 'W', 'c', 'z', 'x', 'v', 'g',
];

/// Two-set keystrokes for Unicode Hangul medial vowels (U+1161..=U+1175).
/// Compound vowels split into their two sequential keystrokes so prefixes
/// like `dh` (`오`) also match `와` (`dhk`), `왜` (`dho`), and `외` (`dhl`).
const MEDIALS: [&str; 21] = [
    "k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl",
    "b", "m", "ml", "l",
];

/// Two-set keystrokes for Unicode Hangul final consonants (0 = none, 1..=27 = U+11A8..=U+11C2).
const FINALS: [&str; 28] = [
    "", "r", "R", "rt", "s", "sw", "sg", "e", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a",
    "q", "qt", "t", "T", "d", "w", "c", "z", "x", "v", "g",
];

/// Two-set keystrokes for Hangul Compatibility Jamo consonants (U+3131..=U+314E).
const COMPAT_CONSONANTS: [&str; 30] = [
    "r", "R", "rt", "s", "sw", "sg", "e", "E", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a",
    "q", "Q", "qt", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Atom {
    /// A non-Hangul literal character.
    Char(char),
    /// One atomic two-set Hangul jamo keystroke (`a-z`, `Q`, `W`, `E`, `R`, `T`, `O`, `P`).
    Jamo(char),
}

#[derive(Clone, Copy)]
struct StreamAtom {
    atom: Atom,
    pos: Pos,
    /// True only for the first atom of a terminal cell/character so matches
    /// never start mid-syllable (e.g. `k` does not match inside `한`).
    boundary: bool,
}

/// Physical QWERTY label key for a single-key compatibility jamo, if any.
pub(super) fn jamo_label_key(c: char) -> Option<char> {
    let code = c as u32;
    let keys = if (0x3131..=0x314E).contains(&code) {
        COMPAT_CONSONANTS[(code - 0x3131) as usize]
    } else if (0x314F..=0x3163).contains(&code) {
        MEDIALS[(code - 0x314F) as usize]
    } else {
        return None;
    };
    let mut chars = keys.chars();
    let key = chars.next()?;
    chars.next().is_none().then_some(key)
}

fn push_char_atoms(c: char, out: &mut Vec<Atom>) {
    let code = c as u32;
    if (0xAC00..=0xD7A3).contains(&code) {
        let index = (code - 0xAC00) as usize;
        let initial = index / 588;
        let medial = (index % 588) / 28;
        let final_c = index % 28;
        out.push(Atom::Jamo(INITIALS[initial]));
        for k in MEDIALS[medial].chars() {
            out.push(Atom::Jamo(k));
        }
        for k in FINALS[final_c].chars() {
            out.push(Atom::Jamo(k));
        }
    } else if (0x3131..=0x314E).contains(&code) {
        for k in COMPAT_CONSONANTS[(code - 0x3131) as usize].chars() {
            out.push(Atom::Jamo(k));
        }
    } else if (0x314F..=0x3163).contains(&code) {
        for k in MEDIALS[(code - 0x314F) as usize].chars() {
            out.push(Atom::Jamo(k));
        }
    } else if (0x1100..=0x1112).contains(&code) {
        out.push(Atom::Jamo(INITIALS[(code - 0x1100) as usize]));
    } else if (0x1161..=0x1175).contains(&code) {
        for k in MEDIALS[(code - 0x1161) as usize].chars() {
            out.push(Atom::Jamo(k));
        }
    } else if (0x11A8..=0x11C2).contains(&code) {
        for k in FINALS[(code - 0x11A8) as usize + 1].chars() {
            out.push(Atom::Jamo(k));
        }
    } else {
        out.push(Atom::Char(c));
    }
}

fn atom_matches(query: Atom, text: Atom, insensitive: bool) -> bool {
    match (query, text) {
        (Atom::Char(q), Atom::Char(t)) => {
            if !insensitive {
                q == t
            } else if q.is_ascii() && t.is_ascii() {
                q.eq_ignore_ascii_case(&t)
            } else {
                q == t || q.to_lowercase().eq(t.to_lowercase())
            }
        }
        (Atom::Char(q), Atom::Jamo(t)) => {
            if insensitive {
                q.eq_ignore_ascii_case(&t)
            } else {
                q == t
            }
        }
        // Explicit Hangul queries match Hangul only, never literal ASCII text.
        (Atom::Jamo(q), Atom::Jamo(t)) => q == t,
        (Atom::Jamo(_), Atom::Char(_)) => false,
    }
}

fn continuation_key(atom: Atom) -> char {
    match atom {
        Atom::Char(c) | Atom::Jamo(c) => c.to_ascii_lowercase(),
    }
}

fn search_visible(
    text: &mut Text,
    vt: &Terminal<'_, '_>,
    pattern: &str,
    insensitive: bool,
    first: u32,
    bottom: u32,
) -> (Vec<(Pos, Pos)>, HashSet<char>) {
    let mut query = Vec::with_capacity(pattern.len());
    for c in pattern.chars() {
        push_char_atoms(c, &mut query);
    }
    if query.is_empty() {
        return (Vec::new(), HashSet::new());
    }

    let mut matches = Vec::new();
    let mut continuations = HashSet::new();
    let mut stream: Vec<StreamAtom> = Vec::new();
    let mut cell_atoms: Vec<Atom> = Vec::new();
    let mut y = first;
    let bottom = bottom.min(text.total);

    while y < bottom {
        stream.clear();
        loop {
            let row = text.row(vt, y);
            for (x, c) in row.cells.iter().enumerate() {
                if *c == SPACER {
                    continue;
                }
                let pos = Pos::new(x as u16, y);
                cell_atoms.clear();
                match row.clusters.iter().find(|(cx, _)| *cx as usize == x) {
                    Some((_, cluster)) => {
                        for ch in cluster.chars() {
                            push_char_atoms(ch, &mut cell_atoms);
                        }
                    }
                    None => push_char_atoms(*c, &mut cell_atoms),
                }
                for (i, atom) in cell_atoms.iter().copied().enumerate() {
                    stream.push(StreamAtom {
                        atom,
                        pos,
                        boundary: i == 0,
                    });
                }
            }
            let wrapped = row.wrapped;
            y += 1;
            if !wrapped || y >= bottom {
                break;
            }
        }

        for i in 0..stream.len() {
            if !stream[i].boundary || i + query.len() > stream.len() {
                continue;
            }
            let matched = query
                .iter()
                .zip(&stream[i..i + query.len()])
                .all(|(q, t)| atom_matches(*q, t.atom, insensitive));
            if !matched {
                continue;
            }
            let start = stream[i].pos;
            let end = text.cell_end(vt, stream[i + query.len() - 1].pos);
            matches.push((start, end));
            if let Some(next) = stream.get(i + query.len()) {
                continuations.insert(continuation_key(next.atom));
            }
            if matches.len() >= MAX_MATCHES {
                return (matches, continuations);
            }
        }
    }

    (matches, continuations)
}

impl CopyMode {
    /// While searching with s, the renderer dims cells outside the matches.
    pub fn flash_active(&self) -> bool {
        self.prompt.as_ref().is_some_and(|p| p.flash)
    }
    /// Jump labels as `(viewport row, column, character)` for the frontend.
    pub fn labels(&self, top: u64, rows: u16) -> Vec<(u16, u16, char)> {
        self.flash_labels
            .iter()
            .filter_map(|(_, at, label)| {
                (u64::from(at.y) >= top && u64::from(at.y) < top + u64::from(rows))
                    .then(|| ((u64::from(at.y) - top) as u16, at.x, *label))
            })
            .collect()
    }

    pub(super) fn accept_flash(&mut self, vt: &mut Terminal<'_, '_>, target: Pos) -> Effect {
        let prompt = self.prompt.take().unwrap();
        self.search = prompt.previous;
        self.flash_labels.clear();
        if prompt.yank {
            return self.yank_range(vt, prompt.origin, target, Span::Exclusive);
        }
        self.cursor = self.text.clamp(vt, target);
        self.want_x = self.cursor.x;
        if prompt.remote {
            self.yank = true;
            self.keys = "y".into();
        }
        self.sync(vt);
        Effect::None
    }

    pub(super) fn update_flash(&mut self, vt: &mut Terminal<'_, '_>) {
        let prompt = self.prompt.as_ref().unwrap();
        let pattern = prompt.text.clone();
        let origin = prompt.origin;
        let top = prompt.view.unwrap_or(0);
        vt.scroll_viewport(ScrollViewport::Row(top as usize));
        let bottom = (top + vt.scrollbar().map_or(1, |s| s.len)) as u32;
        let insensitive = !pattern.chars().any(char::is_uppercase);
        let (matches, continuations) = if pattern.is_empty() {
            (Vec::new(), HashSet::new())
        } else {
            search_visible(&mut self.text, vt, &pattern, insensitive, top as u32, bottom)
        };
        self.search = if pattern.is_empty() {
            None
        } else {
            literal_regex(&pattern, insensitive).map(|regex| Search {
                matches,
                pattern,
                regex,
                backward: false,
                whole_keyword: false,
            })
        };
        if self.search.as_ref().is_some_and(|s| s.matches.is_empty()) {
            self.cancel_prompt(vt);
            return;
        }
        let previous = std::mem::take(&mut self.flash_labels);
        let Some(search) = &self.search else {
            return;
        };
        // A label must never consume a character that could extend ANY match,
        // including the next two-set jamo of a partially matched Hangul syllable.
        // Fold continuations even for smartcase queries: adding an uppercase
        // character can change a previously case-insensitive query's matches.
        let mut available: Vec<char> = LABELS
            .chars()
            .filter(|c| !continuations.contains(&c.to_ascii_lowercase()))
            .collect();
        let mut matches = search.matches.clone();
        matches.sort_by_key(|(start, _)| {
            (i64::from(start.y) - i64::from(origin.y)).unsigned_abs() * u64::from(self.text.cols)
                + u64::from(start.x.abs_diff(origin.x))
        });
        let mut occupied = HashSet::new();
        let targets: HashSet<Pos> = matches.iter().map(|(start, _)| *start).collect();
        // Preserve labels for surviving targets as the query is narrowed.
        for reuse in [true, false] {
            for (start, end) in &matches {
                if self
                    .flash_labels
                    .iter()
                    .any(|(target, _, _)| target == start)
                {
                    continue;
                }
                let old = previous
                    .iter()
                    .find(|(target, _, _)| target == start)
                    .and_then(|(_, _, c)| available.iter().position(|a| a == c));
                let index = if reuse {
                    old
                } else {
                    (!available.is_empty()).then_some(0)
                };
                let Some(index) = index else {
                    continue;
                };
                // After the match when possible; at its start at the right edge.
                let at = self
                    .text
                    .next(vt, *end)
                    .filter(|(p, _)| p.y == end.y && p.x < self.text.cols && !targets.contains(p))
                    .map_or(*start, |(p, _)| p);
                let at = if occupied.contains(&at) { *start } else { at };
                if !occupied.insert(at) {
                    continue;
                }
                self.flash_labels
                    .push((*start, at, available.remove(index)));
            }
        }
        // Keep the cursor in place while typing. Enter jumps to the next match;
        // Tab/Shift-Tab can choose an unlabeled match when labels run out.
    }
}
