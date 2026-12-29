//! Shared colour defaults and owner-only OSC / colour-scheme query state.
use crate::{
    Error,
    vt::{
        Terminal,
        style::{Palette, RgbColor},
        terminal::{ColorScheme as VtScheme, Mode},
    },
};
pub use graffitty_protocol::terminal_theme::{ColorScheme, Theme};
use std::{cell::Cell, rc::Rc};

pub fn rgb([r, g, b]: [u8; 3]) -> RgbColor {
    RgbColor { r, g, b }
}
pub fn bytes(c: RgbColor) -> [u8; 3] {
    [c.r, c.g, c.b]
}

/// Capture defaults, never application overrides. Unset defaults render as
/// white on black in libghostty; OSC queries must report those, not go unanswered.
pub fn defaults(vt: &Terminal<'_, '_>) -> Result<Theme, Error> {
    let foreground = vt.default_fg_color()?.map(bytes).unwrap_or([255; 3]);
    let background = vt.default_bg_color()?.map(bytes).unwrap_or([0; 3]);
    Ok(Theme {
        foreground,
        background,
        cursor: vt.default_cursor_color()?.map(bytes).unwrap_or(foreground),
        scheme: scheme(background),
        palette: vt
            .default_color_palette()?
            .0
            .into_iter()
            .map(bytes)
            .collect(),
    })
}

fn linear_rgb(background: [u8; 3]) -> [f64; 3] {
    background.map(|v| {
        let v = f64::from(v) / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// The server fallback before a client supplies the displayed theme.
pub fn scheme(background: [u8; 3]) -> ColorScheme {
    let linear = linear_rgb(background);
    if linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722 < 0.179 {
        ColorScheme::Dark
    } else {
        ColorScheme::Light
    }
}

/// Rebuild all host defaults independently of the previous window or world.
/// Applications choose their scheme from the displayed background's OKLab L.
pub fn displayed_defaults(foreground: [u8; 3], background: [u8; 3], cursor: [u8; 3]) -> Theme {
    let [r, g, b] = linear_rgb(background);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lightness = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    Theme {
        foreground,
        background,
        cursor,
        scheme: if lightness < 0.5 { ColorScheme::Dark } else { ColorScheme::Light },
        palette: Palette::default().0.into_iter().map(bytes).collect(),
    }
}

/// Set host defaults via the VT API, not OSC (which would pin application
/// overrides). Validate the whole document before changing any terminal state.
pub fn apply(vt: &mut Terminal<'_, '_>, theme: &Theme) -> Result<(), Error> {
    if theme.palette.len() != 256 {
        return Err("Terminal theme requires 256 palette colors".into());
    }
    let palette = std::array::from_fn(|i| rgb(theme.palette[i]));
    vt.set_default_fg_color(Some(rgb(theme.foreground)))?
        .set_default_bg_color(Some(rgb(theme.background)))?
        .set_default_cursor_color(Some(rgb(theme.cursor)))?
        .set_default_color_palette(Some(Palette(palette)))?;
    Ok(())
}

/// One query authority per PTY. The latest displayed frontend theme remains
/// valid while detached. Mirrors must not send these replies themselves.
pub struct Queries {
    theme: Theme,
    scheme: Rc<Cell<VtScheme>>,
}
impl Queries {
    pub fn new(vt: &mut Terminal<'_, '_>) -> Result<Self, Error> {
        let theme = defaults(vt)?;
        apply(vt, &theme)?;
        let scheme = Rc::new(Cell::new(vt_scheme(theme.scheme)));
        let current = scheme.clone();
        vt.on_color_scheme(move |_| Some(current.get()))?;
        Ok(Self { theme, scheme })
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Return an unsolicited report only when the application enabled mode
    /// 2031. Same-scheme palette/background changes also need a re-query.
    pub fn update(
        &mut self,
        vt: &mut Terminal<'_, '_>,
        theme: Theme,
    ) -> Result<Option<&'static [u8]>, Error> {
        if self.theme == theme {
            return Ok(None);
        }
        apply(vt, &theme)?;
        self.scheme.set(vt_scheme(theme.scheme));
        self.theme = theme;
        Ok(vt
            .mode(Mode::COLOR_SCHEME_REPORT)?
            .then_some(match self.theme.scheme {
                ColorScheme::Dark => b"\x1b[?997;1n".as_slice(),
                ColorScheme::Light => b"\x1b[?997;2n".as_slice(),
            }))
    }
}
fn vt_scheme(scheme: ColorScheme) -> VtScheme {
    match scheme {
        ColorScheme::Dark => VtScheme::Dark,
        ColorScheme::Light => VtScheme::Light,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn terminal() -> (Terminal<'static, 'static>, Rc<RefCell<Vec<u8>>>) {
        let mut vt = crate::new_vt(80, 24, 0).unwrap();
        let replies = Rc::new(RefCell::new(Vec::new()));
        let captured = replies.clone();
        vt.on_pty_write(move |_, bytes| captured.borrow_mut().extend_from_slice(bytes))
            .unwrap();
        (vt, replies)
    }
    fn query(vt: &mut Terminal<'_, '_>, replies: &RefCell<Vec<u8>>, request: &[u8]) -> String {
        replies.borrow_mut().clear();
        vt.vt_write(request);
        String::from_utf8(replies.borrow().clone()).unwrap()
    }
    fn osc(index: &str, rgb: &str) -> String {
        format!("\x1b]{index};rgb:{rgb}\x07")
    }
    fn displayed(vt: &Terminal<'_, '_>) -> Theme {
        let mut theme = defaults(vt).unwrap();
        theme.foreground = [255; 3];
        theme.background = [40, 44, 52];
        theme.cursor = [195, 151, 216];
        theme.palette[2] = [181, 189, 104];
        theme.palette[200] = [18, 52, 86];
        theme
    }

    #[test]
    fn displayed_scheme_and_removed_overrides_reach_the_same_pty() {
        let base = |gray| displayed_defaults([255; 3], [gray; 3], [255; 3]);
        assert_eq!(base(99).scheme, ColorScheme::Dark);
        assert_eq!(base(100).scheme, ColorScheme::Light);
        assert_eq!(scheme([104; 3]), ColorScheme::Dark);
        let (mut vt, replies) = terminal();
        let mut owner = Queries::new(&mut vt).unwrap();
        let mut old = base(99);
        old.palette[200] = [1, 2, 3];
        old.palette[240] = [4, 5, 6];
        owner.update(&mut vt, old).unwrap();
        vt.vt_write(b"\x1b[?2031h\x1b]4;240;#abcdef\x07");
        assert_eq!(owner.update(&mut vt, base(104)).unwrap(), Some(b"\x1b[?997;2n".as_slice()));
        let request = b"\x1b]4;200;?;240;?\x07";
        let cube = osc("4;200", "ffff/0000/d7d7");
        assert_eq!(query(&mut vt, &replies, request), cube.clone() + &osc("4;240", "abab/cdcd/efef"));
        vt.vt_write(b"\x1b]104;240\x07");
        assert_eq!(query(&mut vt, &replies, request), cube + &osc("4;240", "5858/5858/5858"));
        assert_eq!(query(&mut vt, &replies, b"\x1b[?996n"), "\x1b[?997;2n");
    }

    #[test]
    fn pi_queries_report_the_displayed_background_foreground_cursor_and_palette() {
        let (mut vt, replies) = terminal();
        let mut owner = Queries::new(&mut vt).unwrap();
        let theme = displayed(&vt);
        assert_eq!(owner.update(&mut vt, theme.clone()).unwrap(), None);
        assert_eq!(
            query(
                &mut vt,
                &replies,
                b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;2;?;200;?\x07"
            ),
            osc("10", "ffff/ffff/ffff")
                + &osc("11", "2828/2c2c/3434")
                + &osc("12", "c3c3/9797/d8d8")
                + &osc("4;2", "b5b5/bdbd/6868")
                + &osc("4;200", "1212/3434/5656")
        );
        assert_eq!(defaults(&vt).unwrap(), theme);
    }

    #[test]
    fn palette_changes_notify_only_their_terminal_and_are_visible_to_the_next_query() {
        let (mut first, first_replies) = terminal();
        let (mut second, second_replies) = terminal();
        let mut a = Queries::new(&mut first).unwrap();
        let mut b = Queries::new(&mut second).unwrap();
        let mut theme = displayed(&first);
        theme.cursor = [255; 3];
        assert_eq!(theme.palette.len(), 256);
        a.update(&mut first, theme.clone()).unwrap();
        b.update(&mut second, theme.clone()).unwrap();
        first.vt_write(b"\x1b[?2031h");
        second.vt_write(b"\x1b[?2031h");
        theme.palette[200] = [1, 2, 3];
        assert_eq!(a.update(&mut first, theme.clone()).unwrap(), Some(b"\x1b[?997;1n".as_slice()));
        assert_eq!(a.update(&mut first, theme).unwrap(), None);
        let request = b"\x1b]12;?\x07\x1b]4;200;?\x07";
        assert_eq!(query(&mut first, &first_replies, request),
            osc("12", "ffff/ffff/ffff") + &osc("4;200", "0101/0202/0303"));
        assert_eq!(query(&mut second, &second_replies, request),
            osc("12", "ffff/ffff/ffff") + &osc("4;200", "1212/3434/5656"));
    }

    #[test]
    fn application_overrides_survive_theme_changes_and_resets_use_new_defaults() {
        let (mut vt, replies) = terminal();
        let mut owner = Queries::new(&mut vt).unwrap();
        vt.vt_write(
            b"\x1b]10;#112233\x07\x1b]11;#445566\x07\x1b]12;#778899\x07\x1b]4;2;#abcdef\x07",
        );
        let theme = displayed(&vt);
        owner.update(&mut vt, theme.clone()).unwrap();
        let request = b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;2;?\x07";
        assert_eq!(
            query(&mut vt, &replies, request),
            osc("10", "1111/2222/3333")
                + &osc("11", "4444/5555/6666")
                + &osc("12", "7777/8888/9999")
                + &osc("4;2", "abab/cdcd/efef")
        );
        assert_eq!(
            defaults(&vt).unwrap(),
            theme,
            "Do not publish application overrides as frontend defaults"
        );
        vt.vt_write(b"\x1b]110\x07\x1b]111\x07\x1b]112\x07\x1b]104;2\x07");
        assert_eq!(
            query(&mut vt, &replies, request),
            osc("10", "ffff/ffff/ffff")
                + &osc("11", "2828/2c2c/3434")
                + &osc("12", "c3c3/9797/d8d8")
                + &osc("4;2", "b5b5/bdbd/6868")
        );
    }

    #[test]
    fn theme_notifications_are_opt_in_deduplicated_and_include_same_scheme_changes() {
        let (mut vt, replies) = terminal();
        let mut owner = Queries::new(&mut vt).unwrap();
        let mut theme = displayed(&vt);
        assert_eq!(owner.update(&mut vt, theme.clone()).unwrap(), None);
        vt.vt_write(b"\x1b[?2031h");
        assert_eq!(owner.update(&mut vt, theme.clone()).unwrap(), None);
        theme.background = [50, 54, 62];
        assert_eq!(
            owner.update(&mut vt, theme.clone()).unwrap(),
            Some(b"\x1b[?997;1n".as_slice())
        );
        theme.palette[2] = [10, 200, 20];
        assert_eq!(
            owner.update(&mut vt, theme.clone()).unwrap(),
            Some(b"\x1b[?997;1n".as_slice())
        );
        theme.background = [250; 3];
        theme.scheme = ColorScheme::Light;
        assert_eq!(
            owner.update(&mut vt, theme.clone()).unwrap(),
            Some(b"\x1b[?997;2n".as_slice())
        );
        assert_eq!(query(&mut vt, &replies, b"\x1b[?996n"), "\x1b[?997;2n");
        vt.vt_write(b"\x1b[?2031l");
        theme.cursor = [0; 3];
        assert_eq!(owner.update(&mut vt, theme).unwrap(), None);
    }

    #[test]
    fn theme_changes_preserve_truecolor_cells_and_checkpoint_keeps_defaults_unpinned() {
        let (mut vt, _) = terminal();
        let mut owner = Queries::new(&mut vt).unwrap();
        vt.vt_write(b"\x1b[38;2;18;52;86m\x1b[48;2;101;67;33mX\x1b[0m");
        let theme = displayed(&vt);
        owner.update(&mut vt, theme).unwrap();
        let frame = crate::screen::snapshot(&vt, 80, 24, false).unwrap();
        assert_eq!(frame.lines[0][0].3, "#123456");
        assert_eq!(frame.lines[0][0].4, "#654321");
        let checkpoint = crate::checkpoint::capture_frontend(&mut vt).unwrap();
        let (mut mirror, replies) = terminal();
        let mut different = displayed(&mirror);
        different.background = [240; 3];
        apply(&mut mirror, &different).unwrap();
        mirror.vt_write(&checkpoint);
        assert_eq!(
            query(&mut mirror, &replies, b"\x1b]11;?\x07"),
            osc("11", "f0f0/f0f0/f0f0")
        );
    }

    #[test]
    fn invalid_palette_cannot_partially_update_query_defaults() {
        let (mut vt, _) = terminal();
        let mut owner = Queries::new(&mut vt).unwrap();
        let before = defaults(&vt).unwrap();
        let mut theme = displayed(&vt);
        theme.palette.pop();
        assert!(owner.update(&mut vt, theme).is_err());
        assert_eq!(defaults(&vt).unwrap(), before);
        assert_eq!(owner.theme(), &before);
    }
}
