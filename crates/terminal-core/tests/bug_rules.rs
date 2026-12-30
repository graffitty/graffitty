//! Rules that past bugs broke, checked over many generated inputs.
use graffitty_terminal_core::notification_protocol::{Assembler, Command};
use graffitty_terminal_core::protocol::{Observer, hyperlink, prompt_rows};
use graffitty_terminal_core::repaint::ResizeRepaint;
use graffitty_terminal_core::vt::Terminal;
use graffitty_terminal_core::vt::screen::CellWide;
use graffitty_terminal_core::vt::terminal::{Point, PointCoordinate};
use graffitty_terminal_core::{checkpoint, new_vt};

/// A small seeded generator, so a failing round can be run again.
struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// What a person can see or act on: each cell's text, width and link.
fn screen(vt: &Terminal<'_, '_>) -> Vec<Vec<(String, bool, Option<String>)>> {
    (0..vt.total_rows().unwrap() as u32).map(|y| (0..vt.cols().unwrap()).map(|x| {
        let grid = vt.grid_ref(Point::Screen(PointCoordinate { x, y })).unwrap();
        let mut chars = ['\0'; 16];
        let n = grid.graphemes(&mut chars).unwrap();
        let text: String = chars[..n].iter().collect();
        let wide = grid.cell().unwrap().wide().unwrap() == CellWide::Wide;
        (if text == " " { String::new() } else { text }, wide, hyperlink(vt, x, y))
    }).collect()).collect()
}

/// A terminal drawn from a snapshot shows what the original shows, with the
/// same prompts, whatever the program printed and however the pane resized.
#[test]
fn a_snapshot_shows_the_same_screen_and_prompts() {
    let mut random = Random(20261221);
    for round in 0..25 {
        let mut owner = new_vt(12 + random.below(40) as u16, 4 + random.below(5) as u16, 1024 * 1024).unwrap();
        let mut written = String::new();
        for step in 0..12 {
            let text = match random.below(8) {
                // A shell prompt, sometimes starting with a blank line.
                0..=2 => format!("\x1b]133;A\x07{}folder $ \x1b]133;B\x07run{step}\r\n\x1b]133;C\x07out{step}\r\n\x1b]133;D;0\x07",
                    random.pick(&["", "\r\n"])),
                // Joined, separate and plain wide characters.
                3 | 4 => format!("{}{}{} ", random.pick(&["\x1b[?2027h", "\x1b[?2027l"]),
                    random.pick(&["👩\u{200d}💻", "👩💻", "e\u{301}", "☁\u{fe0f}", "🇰🇷", "漢"]),
                    random.pick(&["👩\u{200d}💻", "x", "한글"])),
                5 => format!("\x1b]8;;https://example.com/{step}\x1b\\link{step}\x1b]8;;\x1b\\ "),
                // A long line that wraps.
                6 => format!("{}\r\n", "word ".repeat(1 + random.below(14))),
                _ => "\r\n".repeat(1 + random.below(3)),
            };
            owner.vt_write(text.as_bytes());
            written += &text;
            if random.below(6) == 0 {
                let rows = owner.rows().unwrap();
                owner.resize(12 + random.below(40) as u16, rows, 10, 22).unwrap();
                written += "<resize>";
            }
        }
        let snapshot = checkpoint::capture_frontend(&mut owner).unwrap();
        let mut mirror = new_vt(owner.cols().unwrap(), owner.rows().unwrap(), 1024 * 1024).unwrap();
        mirror.vt_write(&snapshot);
        assert_eq!(prompt_rows(&mirror), prompt_rows(&owner), "round {round}: prompts moved after {written:?}");
        for (y, (shown, wanted)) in screen(&mirror).iter().zip(&screen(&owner)).enumerate() {
            assert_eq!(shown, wanted, "round {round}: row {y} differs after {written:?}");
        }
        assert_eq!(mirror.total_rows().unwrap(), owner.total_rows().unwrap(), "round {round}");
        assert_eq!((mirror.cursor_x().unwrap(), mirror.cursor_y().unwrap()),
            (owner.cursor_x().unwrap(), owner.cursor_y().unwrap()), "round {round}: cursor after {written:?}");
    }
}

/// After a resize, a pane keeps its earlier picture until the program has
/// drawn its new frame. Cursor moves, clears, styles, titles, further resizes
/// and half-finished frames are not that frame, wherever the reads split.
#[test]
fn a_resized_pane_waits_for_a_whole_new_frame() {
    let mut random = Random(20261229);
    for round in 0..150 {
        let full_screen = random.below(2) == 0;
        let mut size = (24, 8);
        let mut vt = new_vt(size.0, size.1, 1024 * 1024).unwrap();
        let mut repaint = ResizeRepaint::default();
        let mut observer = Observer::default();
        let mut write = |repaint: &mut ResizeRepaint, size: (u16, u16), bytes: &[u8]| {
            let before = (vt.cols().unwrap(), vt.rows().unwrap());
            repaint.note_size(before, size, &vt);
            if before != size {
                vt.resize(size.0, size.1, 10, 22).unwrap();
            }
            let painted = observer.feed_each(bytes, |_, _| {});
            vt.vt_write(bytes);
            repaint.note_output(painted, &vt, size.0, size.1);
        };
        write(&mut repaint, size, if full_screen { b"\x1b[?1049hold frame" } else { b"prompt $ " });
        let mut log = Vec::new();
        for _ in 0..1 + random.below(3) {
            // Always another width.
            size.0 = 16 + (size.0 - 15 + random.below(20) as u16) % 24;
            // A shell clears its old prompt before it writes the new one. A
            // full-screen program may start with anything.
            write(&mut repaint, size, if full_screen { b"" } else { b"\r\x1b[2J" });
            log.push(format!("resize to {size:?}"));
            assert!(!repaint.drawn_since_resize(), "round {round}: showed an unfinished frame after {log:?}");
            let mut quiet = Vec::new();
            for _ in 0..random.below(5) {
                quiet.extend_from_slice(random.pick(&[b"\x1b[?25l".as_slice(), b"\x1b[H", b"\x1b(B", b"\x1b[m",
                    b"\x1b[3J", b"\x1b[31m", b"\x1b]2;title\x07", b"\x1b[2J"]));
            }
            split(&mut random, &quiet, |part, _| {
                write(&mut repaint, size, part);
                log.push(format!("{:?}", String::from_utf8_lossy(part)));
                assert!(!repaint.drawn_since_resize(), "round {round}: showed an unfinished frame after {log:?}");
            });
        }
        // A synchronized frame is unfinished until its last byte.
        let synchronized = random.below(2) == 0;
        let frame: &[u8] = if synchronized { b"\x1b[?2026h\x1b[2J\x1b[Hnew frame\x1b[?2026l" } else { b"new frame" };
        split(&mut random, frame, |part, last| {
            write(&mut repaint, size, part);
            log.push(format!("{:?}", String::from_utf8_lossy(part)));
            assert!(!synchronized || last || !repaint.drawn_since_resize(), "round {round}: showed an unfinished frame after {log:?}");
        });
        assert!(repaint.drawn_since_resize(), "round {round}: never showed the new frame after {log:?}");
    }
}

/// Hands `bytes` over in random pieces, as reads from a program arrive, and
/// says which piece is the last.
fn split(random: &mut Random, bytes: &[u8], mut each: impl FnMut(&[u8], bool)) {
    let mut rest = bytes;
    while !rest.is_empty() {
        let (part, next) = rest.split_at(1 + random.below(rest.len().min(12)));
        each(part, next.is_empty());
        rest = next;
    }
}

/// A notification icon can be used again by its ID until 16 newer IDs arrive.
/// Sending an ID again changes its picture and pushes no other icon out.
#[test]
fn an_icon_stays_until_sixteen_newer_ones_arrive() {
    let mut random = Random(20261229);
    let mut assembler = Assembler::default();
    let mut kept: Vec<(usize, u8)> = Vec::new();
    for round in 0..5000 {
        let id = random.below(24);
        let send = random.below(2) == 0;
        if send {
            // Base64 of one byte below 64 in its top six bits.
            let byte = random.below(26) as u8;
            let packet = format!("i=x:p=icon:e=1:g=icon{id}:d=0;{}A==", char::from(b'A' + byte));
            assert!(assembler.receive(&packet).is_none());
            match kept.iter_mut().find(|(known, _)| *known == id) {
                Some((_, picture)) => *picture = byte << 2,
                None => kept.push((id, byte << 2)),
            }
            if kept.len() > 16 {
                kept.remove(0);
            }
        }
        let Some(Command::Show(shown)) = assembler.receive(&format!("i=x:g=icon{id};Title")) else {
            panic!("round {round}: no notification");
        };
        let wanted: Vec<u8> = kept.iter().filter(|(known, _)| *known == id).map(|(_, picture)| *picture).collect();
        assert_eq!(shown.icon, wanted, "round {round}: icon{id} of {kept:?}");
    }
}
