//! Bounded frontend protocol effects; native clipboard access stays in adapters.
use crate::images::ImageMirror;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use graffitty_terminal_core::{protocol, vt::Terminal};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
const MAX_TEXT: usize = 1024 * 1024;
static EPOCH: AtomicU64 = AtomicU64::new(1);
#[derive(Debug)]
pub enum Event {
    Read(u8, bool),
    Write(String),
    Rich(String),
}
pub struct Events {
    pub epoch: u64,
    queue: Rc<RefCell<VecDeque<Event>>>,
    /// OSC 22 pointer shapes, one stack per screen (Godot's Integration.pointers).
    pointers: protocol::Pointers,
}
impl Events {
    pub fn attach(vt: &mut Terminal<'static, 'static>) -> Result<Self> {
        let queue = Rc::new(RefCell::new(VecDeque::new()));
        let writes = queue.clone();
        vt.on_clipboard_write(move |_, request| {
            let result = (|| {
            use graffitty_terminal_core::vt::terminal::ClipboardWriteError;
            let mut contents = request.contents();
            let text = if contents.len() == 0 {
                ""
            } else {
                let data = contents
                    .find(|c| c.mime == b"text/plain" || c.mime.starts_with(b"text/plain;"))
                    .ok_or(ClipboardWriteError::Unsupported)?
                    .data;
                std::str::from_utf8(data).map_err(|_| ClipboardWriteError::InvalidData)?
            };
            if text.len() > MAX_TEXT {
                return Err(ClipboardWriteError::InvalidData);
            }
            let mut queue = writes.borrow_mut();
            let queued_bytes: usize = queue
                .iter()
                .map(|event| match event {
                    Event::Write(text) | Event::Rich(text) => text.len(),
                    _ => 0,
                })
                .sum();
            if queue.len() >= 64 || queued_bytes + text.len() > MAX_TEXT {
                return Err(ClipboardWriteError::Denied);
            }
            queue.push_back(Event::Write(text.into()));
            Ok(())
            })();
            // Ghostty 521cf2c answers writes through the request (OSC 5522 acks).
            request.reply(result, false);
        })?;
        Ok(Self {
            epoch: EPOCH.fetch_add(1, Ordering::Relaxed),
            queue,
            pointers: Default::default(),
        })
    }
    pub fn feed(
        &mut self,
        images: &mut ImageMirror,
        vt: &mut Terminal<'static, 'static>,
        bytes: &[u8],
    ) {
        // ImageMirror already observes the same ordered stream for inline
        // images. Sharing it avoids buffering/decoding each protocol packet twice.
        let pointers = &mut self.pointers;
        images.feed_with_events(vt, bytes, |vt, event| {
            let next = match event {
                // The owner answers OSC 22 queries; the mirror only tracks the shape.
                protocol::Event::Pointer(shape) => {
                    pointers.apply(alternate(vt), shape);
                    None
                }
                protocol::Event::Reset => {
                    *pointers = Default::default();
                    None
                }
                protocol::Event::ClipboardRead(selector, bel) => Some(Event::Read(*selector, *bel)),
                protocol::Event::Clipboard5522(packet) => Some(Event::Rich(packet.clone())),
                _ => None,
            };
            if let Some(next) = next {
                let mut queue = self.queue.borrow_mut();
                let bytes: usize = queue
                    .iter()
                    .chain(std::iter::once(&next))
                    .map(|e| match e {
                        Event::Write(s) | Event::Rich(s) => s.len(),
                        _ => 0,
                    })
                    .sum();
                if queue.len() < 8192 && bytes <= 8 * MAX_TEXT {
                    queue.push_back(next);
                }
            }
        });
    }

    /// The application's OSC 22 pointer for the active screen; "" is the default.
    pub fn pointer(&self, vt: &Terminal<'_, '_>) -> &str {
        self.pointers.current(alternate(vt))
    }

    pub fn drain(&mut self) -> Vec<Event> {
        self.queue.borrow_mut().drain(..).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub clipboard_read: String,
    pub clipboard_write: bool,
    pub open_hyperlinks: bool,
    pub hyperlink_patterns: Vec<String>,
    /// Program and literal arguments; {url} is substituted without a shell.
    pub hyperlink_handler: Vec<String>,
}
macro_rules! build_default_hyperlink_pattern {
    (
        scheme = $scheme:literal,
        core = $core:literal,
        inner = $inner:literal,
        trailing = $trailing:literal,
    ) => {
        concat!(
            "(?:", $scheme, ")",
            // First segment after scheme://: allow `/~` (e.g. `file:///~`), a core URL
            // character, or a non-empty bracketed host such as IPv6 `[::1]`.
            r"(?:/~|", $core, r"|\[", $inner, r"+\])",
            // Continuation segments: trailing punctuation only when followed by another
            // URL segment, internal single apostrophes before a core character, `/~`
            // path tails, core characters, or bounded balanced groups (parens depth <= 2).
            "(?:",
                $trailing, "*(?:",
                    "/~|",
                    $core, "|",
                    r"\(", $inner, r"*(?:\(", $inner, r"*\)", $inner, r"*)*\)|",
                    r"\[", $inner, r"*\]|",
                    r"\{", $inner, r"*\}",
                ")|",
                "'", $core,
            ")*",
        )
    };
}

/// Built-in plain URL pattern shared by GPUI and Godot (exposed via
/// `Terminal.default_hyperlink_pattern()`).
///
/// Uses pure regular-expression constructs (no lookarounds or backreferences) so
/// `fancy_regex` delegates to linear-time `regex::Regex` and Godot's PCRE2
/// `RegEx` compiles it without capture groups. Excludes surrounding delimiters
/// and trailing sentence/Markdown punctuation while preserving internal
/// apostrophes, `~` paths (including `/~` endings), bracketed IPv6 hosts, and
/// bounded balanced `(...)` (depth <= 2), `[...]`, and `{...}` groups.
pub const DEFAULT_HYPERLINK_PATTERN: &str = build_default_hyperlink_pattern!(
    scheme = r#"https?://|ftp://|file://"#,
    core = r#"[^\s\x00-\x1f\x7f<>"'`|()\[\]{}.,;:!?*~]"#,
    inner = r#"[^\s\x00-\x1f\x7f<>"`|()\[\]{}]"#,
    trailing = r#"[.,;:!?*~]"#,
);

impl Default for Preferences {
    fn default() -> Self {
        Self {
            clipboard_read: "ask".into(),
            clipboard_write: true,
            open_hyperlinks: true,
            hyperlink_patterns: vec![DEFAULT_HYPERLINK_PATTERN.into()],
            hyperlink_handler: vec![],
        }
    }
}
impl Preferences {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.clipboard_read.as_str(), "deny" | "ask" | "allow"),
            "Clipboard read policy must be deny, ask, or allow"
        );
        ensure!(
            self.hyperlink_patterns.len() <= 32
                && self.hyperlink_patterns.iter().all(|p| p.len() <= 8192),
            "Too many or oversized hyperlink patterns"
        );
        compile_links(&self.hyperlink_patterns)?;
        ensure!(
            self.hyperlink_handler.len() <= 32
                && self
                    .hyperlink_handler
                    .iter()
                    .all(|arg| arg.len() <= 8192 && !arg.chars().any(char::is_control)),
            "Invalid hyperlink command arguments"
        );
        if let Some(program) = self.hyperlink_handler.first() {
            ensure!(
                !program.is_empty()
                    && !program.contains("{url}")
                    && self
                        .hyperlink_handler
                        .iter()
                        .skip(1)
                        .any(|a| a.contains("{url}")),
                "Hyperlink command needs a program and a {{url}} argument"
            );
        }
        Ok(())
    }
}
fn alternate(vt: &Terminal<'_, '_>) -> bool {
    vt.active_screen().ok() == Some(graffitty_terminal_core::vt::screen::Screen::Alternate)
}

pub fn reply(selector: u8, bel: bool, text: &str) -> Result<Vec<u8>> {
    ensure!(text.len() <= MAX_TEXT, "Clipboard content exceeds 1 MiB");
    Ok(format!(
        "\x1b]52;{};{}{}",
        selector as char,
        STANDARD.encode(text.as_bytes()),
        if bel { "\x07" } else { "\x1b\\" }
    )
    .into_bytes())
}

#[cfg(test)]
static LINKS: std::sync::LazyLock<Vec<Arc<fancy_regex::Regex>>> = std::sync::LazyLock::new(|| {
    compile_links(&Preferences::default().hyperlink_patterns).unwrap()
});
pub fn compile_links(patterns: &[String]) -> Result<Vec<Arc<fancy_regex::Regex>>> {
    patterns
        .iter()
        .map(|pattern| {
            Ok(Arc::new(
                fancy_regex::Regex::new(pattern).context("Invalid hyperlink pattern")?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunked_osc52_keeps_write_before_read_and_opaque_strings_cannot_inject() {
        let mut vt = graffitty_terminal_core::new_vt(30, 3, 10).unwrap();
        let mut images = ImageMirror::new(&mut vt).unwrap();
        let mut events = Events::attach(&mut vt).unwrap();
        let wire = b"\x1b]52;c;SGVsbG8=\x07\x1b]52;c;?\x1b\\";
        for byte in wire {
            events.feed(&mut images, &mut vt, &[*byte]);
        }
        let received = events.drain();
        assert!(
            matches!(&received[..], [Event::Write(text), Event::Read(b'c',false)] if text=="Hello")
        );
        events.feed(&mut images, &mut vt, b"\x1b_hidden\x1b]52;c;?\x07\x1b\\");
        assert!(events.drain().is_empty());
        assert_eq!(reply(b'c', false, "한").unwrap(), b"\x1b]52;c;7ZWc\x1b\\");
        assert!(reply(b'c', false, &"x".repeat(MAX_TEXT + 1)).is_err());
    }
    #[test]
    fn osc22_pointer_follows_the_active_screen() {
        let mut vt = graffitty_terminal_core::new_vt(30, 3, 10).unwrap();
        let mut images = ImageMirror::new(&mut vt).unwrap();
        let mut events = Events::attach(&mut vt).unwrap();
        events.feed(&mut images, &mut vt, b"\x1b]22;crosshair\x07");
        assert_eq!(events.pointer(&vt), "crosshair");
        events.feed(&mut images, &mut vt, b"\x1b[?1049h\x1b]22;wait\x1b\\");
        assert_eq!(events.pointer(&vt), "wait");
        events.feed(&mut images, &mut vt, b"\x1b[?1049l");
        assert_eq!(events.pointer(&vt), "crosshair");
        events.feed(&mut images, &mut vt, b"\x1bc");
        assert_eq!(events.pointer(&vt), "");
    }
    #[test]
    fn explicit_osc8_and_plain_urls_use_shared_terminal_lookup() {
        let mut vt = graffitty_terminal_core::new_vt(80, 3, 10).unwrap();
        vt.vt_write(b"\x1b]8;;https://example.test/hidden\x1b\\link\x1b]8;;\x1b\\\r\nhttps://example.test/plain");
        assert_eq!(
            protocol::custom_hyperlink(&vt, 1, 0, &LINKS).as_deref(),
            Some("https://example.test/hidden")
        );
        assert_eq!(
            protocol::custom_hyperlink(&vt, 10, 1, &LINKS).as_deref(),
            Some("https://example.test/plain")
        );
        assert!(!protocol::openable_link("javascript:alert(1)"));
        assert!(!protocol::openable_link("https://example.test/\nother"));
    }

    fn default_matches(text: &str) -> Vec<&str> {
        LINKS[0]
            .find_iter(text)
            .map(|m| m.unwrap().as_str())
            .collect()
    }

    #[test]
    fn default_hyperlink_pattern_trims_surrounding_punctuation_in_vt_and_text() {
        // Soft-wrapped 248-char URL inside a Markdown link must exclude the closing ')'.
        let long_url = format!("https://example.invalid/{}", "a".repeat(224));
        assert_eq!(long_url.len(), 248);
        let markdown = format!("[example]({long_url})");
        let mut vt = graffitty_terminal_core::new_vt(80, 6, 10).unwrap();
        vt.vt_write(markdown.as_bytes());
        let matched = protocol::hyperlink_match(&vt, 10, 0, &LINKS).unwrap();
        assert_eq!(matched.uri, long_url);
        assert_eq!(matched.cells.len(), 248);
        // Last URL cell is at index 10 + 247 = 257 -> (17, 3); closing ')' is at (18, 3).
        assert_eq!(
            protocol::custom_hyperlink(&vt, 17, 3, &LINKS).as_deref(),
            Some(long_url.as_str())
        );
        assert_eq!(protocol::custom_hyperlink(&vt, 18, 3, &LINKS), None);

        // Sentence period, single-quoted sentence, and backticks leave punctuation unhovered.
        let mut vt = graffitty_terminal_core::new_vt(80, 4, 10).unwrap();
        vt.vt_write(
            b"See https://short.invalid/test.\r\n'See https://short.invalid/test.'\r\n`https://short.invalid/test`",
        );
        let sentence = protocol::hyperlink_match(&vt, 4, 0, &LINKS).unwrap();
        assert_eq!(sentence.uri, "https://short.invalid/test");
        assert_eq!(sentence.cells.len(), sentence.uri.len());
        assert_eq!(protocol::custom_hyperlink(&vt, 30, 0, &LINKS), None);
        assert_eq!(
            protocol::custom_hyperlink(&vt, 5, 1, &LINKS).as_deref(),
            Some("https://short.invalid/test")
        );
        assert_eq!(protocol::custom_hyperlink(&vt, 31, 1, &LINKS), None);
        assert_eq!(protocol::custom_hyperlink(&vt, 32, 1, &LINKS), None);
        assert_eq!(
            protocol::custom_hyperlink(&vt, 1, 2, &LINKS).as_deref(),
            Some("https://short.invalid/test")
        );
        assert_eq!(protocol::custom_hyperlink(&vt, 0, 2, &LINKS), None);
        assert_eq!(protocol::custom_hyperlink(&vt, 27, 2, &LINKS), None);

        for (input, expected) in [
            ("(`https://example.invalid/test.`)", vec!["https://example.invalid/test"]),
            ("[label](https://example.invalid/test \"title\")", vec!["https://example.invalid/test"]),
            ("[label](<https://example.invalid/test>)", vec!["https://example.invalid/test"]),
            ("![alt](https://example.invalid/img.png)", vec!["https://example.invalid/img.png"]),
            ("[[https://example.invalid/test]]", vec!["https://example.invalid/test"]),
            ("\\href{https://example.invalid/test}{label}", vec!["https://example.invalid/test"]),
            ("\"https://example.invalid/test.\"", vec!["https://example.invalid/test"]),
            (
                "**https://example.invalid/test** ~~https://example.invalid/old~~",
                vec!["https://example.invalid/test", "https://example.invalid/old"],
            ),
            ("curl https://example.invalid/api|jq", vec!["https://example.invalid/api"]),
            (
                "|https://a.invalid|https://b.invalid|",
                vec!["https://a.invalid", "https://b.invalid"],
            ),
            (
                "[https://a.invalid](https://b.invalid)",
                vec!["https://a.invalid", "https://b.invalid"],
            ),
            (
                "['https://a.invalid','https://b.invalid']",
                vec!["https://a.invalid", "https://b.invalid"],
            ),
            (
                "'https://a.invalid''https://b.invalid'",
                vec!["https://a.invalid", "https://b.invalid"],
            ),
            (
                "https://example.invalid/a, https://example.invalid/b; https://example.invalid/c: https://example.invalid/d! https://example.invalid/e? https://example.invalid/f...",
                vec![
                    "https://example.invalid/a",
                    "https://example.invalid/b",
                    "https://example.invalid/c",
                    "https://example.invalid/d",
                    "https://example.invalid/e",
                    "https://example.invalid/f",
                ],
            ),
        ] {
            assert_eq!(default_matches(input), expected, "input: {input}");
        }
    }

    #[test]
    fn default_hyperlink_pattern_preserves_balanced_groups_apostrophes_tildes_and_ipv6() {
        for (input, expected) in [
            (
                "[Rust](https://en.wikipedia.org/wiki/Rust_(programming_language))",
                vec!["https://en.wikipedia.org/wiki/Rust_(programming_language)"],
            ),
            (
                "(see https://en.wikipedia.org/wiki/Rust_(programming_language).)",
                vec!["https://en.wikipedia.org/wiki/Rust_(programming_language)"],
            ),
            (
                "[doc](https://example.invalid/foo_(a_(b)))",
                vec!["https://example.invalid/foo_(a_(b))"],
            ),
            (
                "https://example.invalid/fn(a(1),b(2))",
                vec!["https://example.invalid/fn(a(1),b(2))"],
            ),
            (
                "https://docs.rs/foo/fn.bar.html#method.baz()",
                vec!["https://docs.rs/foo/fn.bar.html#method.baz()"],
            ),
            (
                "https://en.wikipedia.org/wiki/O'Reilly",
                vec!["https://en.wikipedia.org/wiki/O'Reilly"],
            ),
            (
                "'https://en.wikipedia.org/wiki/Conway's_Game_of_Life.'",
                vec!["https://en.wikipedia.org/wiki/Conway's_Game_of_Life"],
            ),
            (
                "https://en.wikipedia.org/wiki/Foo_(O'Reilly)",
                vec!["https://en.wikipedia.org/wiki/Foo_(O'Reilly)"],
            ),
            (
                "['https://a.invalid/O'Reilly','https://b.invalid/it's']",
                vec!["https://a.invalid/O'Reilly", "https://b.invalid/it's"],
            ),
            (
                "https://example.invalid/~user/v1.2/file.tar.gz",
                vec!["https://example.invalid/~user/v1.2/file.tar.gz"],
            ),
            (
                "https://example.invalid/a~b/HEAD~2",
                vec!["https://example.invalid/a~b/HEAD~2"],
            ),
            ("https://example.invalid/~", vec!["https://example.invalid/~"]),
            (
                "[home](https://example.invalid/users/~)",
                vec!["https://example.invalid/users/~"],
            ),
            ("file:///~", vec!["file:///~"]),
            ("http://[::1]", vec!["http://[::1]"]),
            ("http://[::1]:8080/path", vec!["http://[::1]:8080/path"]),
            (
                "[http://[2001:db8::1]/~]",
                vec!["http://[2001:db8::1]/~"],
            ),
            (
                "http://localhost:8080/a/b?k=1&v=(2+3)&arr[0]=x&tok=abc_123-def==#sec:1.2",
                vec!["http://localhost:8080/a/b?k=1&v=(2+3)&arr[0]=x&tok=abc_123-def==#sec:1.2"],
            ),
            (
                "https://example.invalid/users/{id}/posts",
                vec!["https://example.invalid/users/{id}/posts"],
            ),
            (
                "(file:///tmp/my_(file).txt).",
                vec!["file:///tmp/my_(file).txt"],
            ),
            (
                "ftp://ftp.example.invalid:21/pub/archive.tar.gz,",
                vec!["ftp://ftp.example.invalid:21/pub/archive.tar.gz"],
            ),
        ] {
            assert_eq!(default_matches(input), expected, "input: {input}");
        }
    }

    #[test]
    fn default_hyperlink_pattern_keeps_custom_patterns_and_osc8_unchanged() {
        let mut vt = graffitty_terminal_core::new_vt(80, 3, 10).unwrap();
        vt.vt_write(
            b"\x1b]8;;https://example.invalid/exact.)\x1b\\label\x1b]8;;\x1b\\\r\n[example](https://example.invalid/raw.)",
        );
        assert_eq!(
            protocol::custom_hyperlink(&vt, 1, 0, &LINKS).as_deref(),
            Some("https://example.invalid/exact.)")
        );
        let custom = compile_links(&[r"https://\S+".into()]).unwrap();
        assert_eq!(
            protocol::custom_hyperlink(&vt, 10, 1, &custom).as_deref(),
            Some("https://example.invalid/raw.)")
        );
    }

    #[test]
    fn default_hyperlink_pattern_validates_and_stays_bounded_on_adversarial_input() {
        Preferences::default().validate().unwrap();
        assert_eq!(LINKS[0].captures_len(), 1);
        for non_url in [
            "",
            "https://",
            "https://.",
            "https://...",
            "https://)",
            "https://(foo)",
            "https://[]",
            "https://~",
        ] {
            assert!(!LINKS[0].is_match(non_url).unwrap(), "should not match: {non_url:?}");
        }
        let adversarial = [
            format!("https://example.invalid/a{} ", ".".repeat(8192)),
            format!("https://{} ", ".".repeat(8192)),
            format!("https://example.invalid/a{} ", "'".repeat(8192)),
            format!("https://example.invalid/({}", "a".repeat(8192)),
            format!("https://example.invalid/({}({}", "a".repeat(4096), "a".repeat(4096)),
            format!("https://example.invalid/{}({}", "(a)".repeat(2048), "a".repeat(2048)),
            format!("https://example.invalid/[{}", "a".repeat(8192)),
            format!("https://example.invalid/{{{}", "a".repeat(8192)),
        ];
        for input in &adversarial {
            let found = LINKS[0].find(input).unwrap().map(|m| m.as_str());
            if input.starts_with("https://.") {
                assert_eq!(found, None);
            } else {
                assert_eq!(found.map(|s| s.starts_with("https://example.invalid/")), Some(true));
            }
        }
    }
}
