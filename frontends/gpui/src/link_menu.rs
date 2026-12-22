use super::*;
use graffitty_client_config::config::TerminalSection;
use graffitty_terminal_core::protocol::{HyperlinkMatch, hyperlink_match, web_link};
use graffitty_terminal_core::vt::terminal::ScrollViewport;

#[derive(Clone)]
pub(super) struct Target {
    pub pane: u64,
    pub uri: String,
    pub at: Point<Pixels>,
}

impl Target {
    /// Godot acts on a link while its pane belongs to the session, even when
    /// that pane is stashed or on another tab: TerminalHost.create_chromium_session
    /// only checks `workspaces`, which drops a pane when it closes or moves away.
    pub(super) fn in_session(&self, metadata: &BTreeMap<u64, Value>) -> bool {
        metadata.contains_key(&self.pane)
    }
}

pub(super) struct Press {
    pub target: Target,
    pub button: MouseButton,
    pub activate: bool,
    pub dragged: bool,
}

pub(super) fn patterns(config: &Option<TerminalSection>) -> Result<Vec<Arc<fancy_regex::Regex>>> {
    use graffitty_client_core::effects::{Preferences, compile_links};
    let defaults = Preferences::default();
    compile_links(
        config
            .as_ref()
            .and_then(|t| t.hyperlink_patterns.as_deref())
            .unwrap_or(&defaults.hyperlink_patterns),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Open,
    Chromium,
    Copy,
}

fn link_choices(uri: &str, remote: bool) -> Vec<(Choice, &'static str, bool)> {
    let web = web_link(uri);
    let mut rows = vec![(
        Choice::Open,
        if web { "Open in Browser" } else { "Open" },
        web || !remote,
    )];
    rows.push((Choice::Chromium, "Show in Graffitty Chromium", web));
    rows.push((Choice::Copy, "Copy Link Address", true));
    rows
}

impl pointer::Surface {
    pub(super) fn link(self, ui: &mut Desktop, pos: Point<Pixels>) -> Option<String> {
        self.link_match(ui, pos).map(|link| link.uri)
    }

    /// The link under `pos` with its cells as (column, frame row): the rows
    /// `Mirror::frame_visible` lists, so they underline the painted grid.
    pub(super) fn link_match(self, ui: &mut Desktop, pos: Point<Pixels>) -> Option<HyperlinkMatch> {
        let pos = ui.unproject_wall_hit(pos)?;
        let m = ui.mirrors.get_mut(&self.id)?;
        self.link_match_in(pos, m, &ui.link_patterns)
    }

    fn link_match_in(
        self,
        pos: Point<Pixels>,
        m: &mut Mirror,
        patterns: &[Arc<fancy_regex::Regex>],
    ) -> Option<HyperlinkMatch> {
        let cell_w = self.scale * self.cell[0];
        let cell_h = self.scale * self.cell[1];
        if cell_w <= 0. || cell_h <= 0. || m.columns == 0 || m.rows == 0 {
            return None;
        }
        let x = f32::from(pos.x - self.origin.x) / cell_w;
        let y = f32::from(pos.y - self.origin.y) / cell_h;
        if !x.is_finite() || !y.is_finite() || x < 0. || y < 0. || x >= f32::from(m.columns) {
            return None;
        }
        // `self.origin.y` already includes the rendered `shift_rows` offset
        // (`m.scroll - m.scroll.ceil() - pull_rows`), so `y` is in `frame.lines` rows.
        let max_scroll = m.vt.scrollback_rows().ok()? as f32;
        let scroll = m.scroll.clamp(0., max_scroll).ceil() as u32;
        let row = y.floor() as u32;
        let extra = row.saturating_add(1).saturating_sub(u32::from(m.rows));
        if extra > scroll || extra > u32::from(m.rows) {
            return None;
        }
        m.vt.scroll_viewport(ScrollViewport::Bottom);
        m.vt.scroll_viewport(ScrollViewport::Delta(extra as isize - scroll as isize));
        let link = hyperlink_match(&m.vt, x as u16, row - extra, patterns);
        m.vt.scroll_viewport(ScrollViewport::Bottom);
        link.map(|link| HyperlinkMatch {
            cells: link.cells.into_iter().map(|(col, row)| (col, row + extra)).collect(),
            ..link
        })
    }
}

impl Desktop {
    /// HyperlinkContextMenu's rows: (choice, label, enabled, icon).
    fn link_items(&self, uri: &str) -> Vec<(Choice, String, bool)> {
        link_choices(uri, self.connection.client.is_remote())
            .into_iter()
            .map(|(choice, label, enabled)| (choice, self.label(label), enabled))
            .collect()
    }

    /// HyperlinkContextMenu.display: a native menu on desktop
    /// (`force_native`), else the in-app PopupChrome menu.
    pub(super) fn open_link_menu(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.link_items(&target.uri);
        let mut items = vec![];
        for (tag, (choice, label, enabled)) in rows.iter().cloned().enumerate() {
            if choice == Choice::Copy {
                items.push(gpui::PopupMenuItem::Separator);
            }
            // PaneIcons.menu_icon: a template silhouette in native menus.
            let icon_svg = (choice == Choice::Chromium)
                .then(|| include_bytes!("../../godot/project/assets/icons/chromium-white.svg").to_vec());
            items.push(gpui::PopupMenuItem::Action { tag, label, enabled, checked: false, icon_svg });
        }
        let chosen = target.clone();
        let native = context_menu::native(target.at, items, window, cx, move |ui, tag, cx| {
            if let Some(&(choice, _, _)) = rows.get(tag) {
                ui.link_menu = Some(chosen);
                let result = ui.choose_link(choice, cx);
                ui.result(result, cx);
            }
        });
        if !native {
            self.link_menu = Some(target);
        }
    }

    pub(super) fn link_overlay(&self, _win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let t = self.link_menu.as_ref()?;
        let mut items = vec![];
        for (choice, label, enabled) in self.link_items(&t.uri) {
            if choice == Choice::Copy {
                items.push(None);
            }
            let item = context_menu::Item::new(label, choice).disabled(!enabled);
            items.push(Some(if choice == Choice::Chromium {
                item.icon(context_menu::Icon::Asset("chromium-white.svg"))
            } else {
                item
            }));
        }
        let list = context_menu::popup(self, "link-menu", t.at, items, cx, |ui, choice, _, cx| {
            let result = ui.choose_link(choice, cx);
            ui.result(result, cx);
            cx.notify();
        });
        Some(context_menu::overlay(self, list, |ui| ui.link_menu = None, cx))
    }

    fn choose_link(&mut self, choice: Choice, cx: &mut Context<Self>) -> Result<()> {
        // A native menu answers asynchronously, after its pane may have left.
        let Some(target) = self.link_menu.take().filter(|t| t.in_session(&self.metadata)) else {
            return Ok(());
        };
        let Some(effect) = link_effect(choice, &target.uri) else {
            return Ok(());
        };
        // The isolated link smoke keeps every effect in its probe: no system
        // clipboard, OS browser or chromium.create.
        if cx.try_global::<smoke::LinkProbe>().is_some_and(|probe| probe.isolated) {
            cx.global_mut::<smoke::LinkProbe>().record(target.pane, effect);
            return Ok(());
        }
        match &effect {
            LinkEffect::Copy(uri) => cx.write_to_clipboard(ClipboardItem::new_string(uri.clone())),
            LinkEffect::Open(uri) => cx.open_url(uri),
            LinkEffect::Chromium(url) => {
                let ticket = self.connection.client.request_async(json!({
                    "type":"rpc", "session":target.pane, "method":"chromium.create", "params":{"url":url}
                }))?;
                // WorkspacePane._show_link_in_chromium: reveal=true focuses the new pane.
                if let Some(tab) = self.tab {
                    self.chromium_focus_request = Some((ticket, tab, target.pane));
                }
                self.requests.push((ticket, None));
            }
        }
        if cx.has_global::<smoke::LinkProbe>() {
            cx.global_mut::<smoke::LinkProbe>().record(target.pane, effect);
        }
        Ok(())
    }
}

/// What a link menu row does with its URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LinkEffect {
    Copy(String),
    Open(String),
    /// The URL `chromium.create` navigates to, with a lowercase scheme.
    Chromium(String),
}

fn link_effect(choice: Choice, uri: &str) -> Option<LinkEffect> {
    Some(match choice {
        Choice::Copy => LinkEffect::Copy(uri.into()),
        Choice::Open => LinkEffect::Open(uri.into()),
        Choice::Chromium => {
            let (scheme, rest) = uri.split_once(':')?;
            LinkEffect::Chromium(format!("{}:{rest}", scheme.to_ascii_lowercase()))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{Mirror, Target, TerminalSection, hyperlink_match, patterns, point, pointer, px};

    #[test]
    fn link_target_lasts_while_its_pane_is_in_the_session() {
        let target = Target { pane: 7, uri: "https://example.test".into(), at: point(px(0.), px(0.)) };
        let mut metadata = std::collections::BTreeMap::new();
        metadata.insert(3, serde_json::json!({}));
        assert!(!target.in_session(&metadata), "a closed or moved pane drops its menu");
        // A stashed pane or one on another tab is unsubscribed but still in the session.
        metadata.insert(7, serde_json::json!({}));
        assert!(target.in_session(&metadata));
    }

    #[test]
    fn configured_terminal_pattern_replaces_defaults_in_link_lookup() {
        use graffitty_client_config::{bindings::Platform, config::{Dirs, parse, resolve_documents}};
        let source = r"[terminal]
font_size = 1
hyperlink_patterns = ['https://ticket-[0-9]+']";
        let document = parse(source, std::path::Path::new("client.toml"), &Dirs::default()).unwrap();
        let settings = resolve_documents(vec![document], Platform::Windows).unwrap().settings;
        let terminal = settings.terminal.clone();
        let section = terminal.as_ref().unwrap();
        assert_eq!(section.font_size, Some(1));
        assert_eq!(section.hyperlink_patterns.as_ref().unwrap(), &["https://ticket-[0-9]+"]);
        let links = patterns(&terminal).unwrap();
        assert_eq!(links.len(), 1);
        let mut mirror = Mirror::new(40, 4, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"https://ticket-123\r\nhttps://example.test");
        assert_eq!(hyperlink_match(&mirror.vt, 2, 0, &links).unwrap().uri, "https://ticket-123");
        assert!(hyperlink_match(&mirror.vt, 2, 1, &links).is_none());
    }

    #[test]
    fn default_patterns_cover_standard_schemes_and_respect_explicit_empty() {
        let defaults = patterns(&None).unwrap();
        assert!(!defaults.is_empty());
        let from_default_section = patterns(&Some(TerminalSection::default())).unwrap();
        assert_eq!(from_default_section.len(), defaults.len());
        let disabled = patterns(&Some(TerminalSection {
            hyperlink_patterns: Some(vec![]),
            ..Default::default()
        }))
        .unwrap();
        assert!(disabled.is_empty());

        let mut mirror = Mirror::new(40, 4, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(
            b"https://example.test/a\r\nhttp://example.test\r\nftp://example.test/f\r\nfile:///tmp/a",
        );
        assert_eq!(
            hyperlink_match(&mirror.vt, 2, 0, &defaults).unwrap().uri,
            "https://example.test/a"
        );
        assert_eq!(
            hyperlink_match(&mirror.vt, 2, 1, &defaults).unwrap().uri,
            "http://example.test"
        );
        assert_eq!(
            hyperlink_match(&mirror.vt, 2, 2, &defaults).unwrap().uri,
            "ftp://example.test/f"
        );
        assert_eq!(
            hyperlink_match(&mirror.vt, 2, 3, &defaults).unwrap().uri,
            "file:///tmp/a"
        );
    }

    #[test]
    fn fractional_scroll_hit_testing_matches_rendered_grid_for_multiline_urls() {
        let link_patterns = patterns(&None).unwrap();
        let mut mirror = Mirror::new(20, 4, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(
            b"https://top.example\r\nhttps://example.test/very/long/path\r\nplain text\r\nhttps://bot.example\r\nlast line",
        );
        mirror.scroll = 1.4;
        let (frame, frac) = mirror.frame_visible(16, 4.0).unwrap();
        assert!((frac - 0.6).abs() < 1e-5);
        assert_eq!(frame.lines.len(), 5);

        let scale = 1.5_f32;
        let cell = [10.0_f32, 20.0_f32];
        let pane_origin = point(px(50.), px(100.));
        // Matches `main.rs` (`shift_rows = m.scroll - m.scroll.ceil() - pull_rows`)
        // and `terminal.rs` (`grid.origin.y += px(shift_rows * cell[1] * scale)`).
        let shift_rows = mirror.scroll - mirror.scroll.ceil();
        let surface = pointer::Surface {
            id: 1,
            origin: pane_origin + point(px(0.), px(shift_rows * cell[1] * scale)),
            scale,
            cell,
        };
        let rendered = |col: f32, row: usize, y_frac: f32| {
            point(
                pane_origin.x + px((col + 0.5) * cell[0] * scale),
                pane_origin.y + px((row as f32 + shift_rows + y_frac) * cell[1] * scale),
            )
        };

        for y_frac in [0.75, 0.95] {
            let hit = surface
                .link_match_in(rendered(4., 0, y_frac), &mut mirror, &link_patterns)
                .expect("visible bottom of top partial row 0");
            assert_eq!(hit.uri, "https://top.example");
            assert!(hit.cells.contains(&(4, 0)));
        }

        for row in [1, 2] {
            for y_frac in [0.1, 0.5, 0.9] {
                let hit = surface
                    .link_match_in(rendered(4., row, y_frac), &mut mirror, &link_patterns)
                    .expect("both wrapped URL rows must hit across full cell height");
                assert_eq!(hit.uri, "https://example.test/very/long/path");
                assert!(hit.cells.contains(&(19, 1)));
                assert!(hit.cells.contains(&(0, 2)));
                assert!(hit.cells.contains(&(14, 2)));
            }
        }

        for y_frac in [0.1, 0.5, 0.9] {
            assert!(
                surface
                    .link_match_in(rendered(4., 3, y_frac), &mut mirror, &link_patterns)
                    .is_none(),
                "plain text row must not hit the link below it"
            );
        }

        for y_frac in [0.1, 0.5] {
            let hit = surface
                .link_match_in(rendered(4., 4, y_frac), &mut mirror, &link_patterns)
                .expect("visible top of extra bottom row 4");
            assert_eq!(hit.uri, "https://bot.example");
            assert!(hit.cells.contains(&(0, 4)));
            assert!(hit.cells.contains(&(18, 4)));
        }

        let bar = mirror.vt.scrollbar().unwrap();
        assert_eq!(bar.offset, bar.total - bar.len);
    }

    #[test]
    fn remote_link_rows_and_direct_activation_accept_only_web_targets() {
        use super::{Choice, link_choices, web_link};
        for (uri, web) in [
            ("http://example.test", true), ("https://example.test/path", true),
            ("HTTPS://example.test", true), ("file:///tmp/server.txt", false),
            ("FILE:///C:/server.txt", false), ("/tmp/server.txt", false),
            ("mailto:user@example.test", false), ("ftp://example.test/file", false),
            ("ssh://server.example", false), ("javascript:alert(1)", false),
            ("https://example.test/\nfile:///tmp/server.txt", false),
        ] {
            assert_eq!(web_link(uri), web, "{uri:?}");
            let enabled = link_choices(uri, true).into_iter().filter_map(|(choice, _, on)| on.then_some(choice)).collect::<Vec<_>>();
            let expected = if web { vec![Choice::Open, Choice::Chromium, Choice::Copy] } else { vec![Choice::Copy] };
            assert_eq!(enabled, expected, "{uri:?}");
        }
    }

    #[test]
    fn web_links_offer_both_browsers_and_copy_even_on_remote_sessions() {
        use super::{Choice, link_choices};

        assert_eq!(
            link_choices("https://example.test", false),
            vec![
                (Choice::Open, "Open in Browser", true),
                (Choice::Chromium, "Show in Graffitty Chromium", true),
                (Choice::Copy, "Copy Link Address", true),
            ]
        );
        assert_eq!(
            link_choices("https://example.test", true),
            vec![
                (Choice::Open, "Open in Browser", true),
                (Choice::Chromium, "Show in Graffitty Chromium", true),
                (Choice::Copy, "Copy Link Address", true),
            ]
        );
        assert_eq!(
            link_choices("file:///tmp/notes.txt", false),
            vec![
                (Choice::Open, "Open", true),
                (Choice::Chromium, "Show in Graffitty Chromium", false),
                (Choice::Copy, "Copy Link Address", true),
            ]
        );
        assert_eq!(
            link_choices("file:///tmp/notes.txt", true),
            vec![
                (Choice::Open, "Open", false),
                (Choice::Chromium, "Show in Graffitty Chromium", false),
                (Choice::Copy, "Copy Link Address", true),
            ]
        );
    }

    /// tests/e2e/controls.md: hold and release an HTTPS terminal link on
    /// Android or iOS, then choose each row; repeat with a remote file link,
    /// where only copying is enabled. The core recognizer turns the hold into
    /// a right click at the press origin; that click must resolve the full
    /// OSC 8 URI and count as unmoved, so `pointer.rs` opens the menu on its
    /// release. Each enabled row then routes through `link_effect` into the
    /// isolated smoke probe, as `choose_link` does.
    #[test]
    fn a_mobile_long_press_on_a_terminal_link_routes_each_enabled_row_for_its_full_uri() {
        use super::{Choice, link_choices, link_effect};
        use crate::smoke::LinkProbe;
        use graffitty_scene_core::glam::Vec2;
        use graffitty_scene_core::touch::{Action, Button, Contact, HOLD_MS, TouchNavigation};
        const WEB: &str = "https://example.com/Report?q=Mixed#A";
        const FILE: &str = "file:///tmp/Report%20Mixed#A";

        let link_patterns = patterns(&None).unwrap();
        let mut mirror = Mirror::new(40, 4, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(
            format!("\x1b]8;;{WEB}\x07리포트 열기\x1b]8;;\x07 plain\r\n\x1b]8;;{FILE}\x07file link\x1b]8;;\x07").as_bytes(),
        );
        let (scale, cell) = (1.5_f32, [10.0_f32, 20.0_f32]);
        let surface = pointer::Surface { id: 1, origin: point(px(50.), px(100.)), scale, cell };
        let cell_at = |col: f32, row: f32| Vec2::new(50. + (col + 0.5) * cell[0] * scale, 100. + (row + 0.5) * cell[1] * scale);
        let buttons = |actions: &[Action], wanted: Button| -> Vec<(bool, Vec2)> {
            actions
                .iter()
                .filter_map(|action| match *action {
                    Action::Button { button, pressed, position, .. } if button == wanted => Some((pressed, position)),
                    _ => None,
                })
                .collect()
        };
        // One finger on a terminal drag-scrolls; jitter under the slop is still a hold.
        let hold = |origin: Vec2| {
            let mut touch = TouchNavigation::default();
            touch.set_drag_scroll(true);
            let mut actions = touch.handle(Contact::Down { id: 0, position: origin }, 0).1;
            actions.extend(touch.handle(Contact::Move { id: 0, position: origin + Vec2::new(3., 2.) }, 200).1);
            actions.extend(touch.advance(HOLD_MS));
            let lift = touch.handle(Contact::Up { id: 0, position: origin + Vec2::new(1., 4.) }, HOLD_MS + 40).1;
            let right = buttons(&actions, Button::Right);
            assert_eq!(right, vec![(true, origin), (false, origin)], "{actions:?}");
            assert!(buttons(&actions, Button::Left).iter().all(|(pressed, _)| !pressed), "a hold never clicks the terminal");
            assert!(buttons(&lift, Button::Left).is_empty() && buttons(&lift, Button::Right).is_empty(), "the lift adds no click: {lift:?}");
            let at = |v: Vec2| point(px(v.x), px(v.y));
            (at(right[0].1), at(right[1].1))
        };

        for (row, uri, remote, enabled) in [
            (0., WEB, false, vec![Choice::Open, Choice::Chromium, Choice::Copy]),
            (0., WEB, true, vec![Choice::Open, Choice::Chromium, Choice::Copy]),
            (1., FILE, true, vec![Choice::Copy]),
        ] {
            let (down, up) = hold(cell_at(1., row));
            assert!(!pointer::moved(down, up), "pointer.rs opens the menu only for an unmoved release");
            for pos in [down, up] {
                let hit = surface.link_match_in(pos, &mut mirror, &link_patterns).expect("the held cell is the link");
                assert_eq!(hit.uri, uri);
            }
            let rows: Vec<_> = link_choices(uri, remote).into_iter().filter(|r| r.2).map(|r| r.0).collect();
            assert_eq!(rows, enabled, "{uri} remote={remote}");
            // The isolated smoke probe receives exactly what each row would do.
            let mut probe = LinkProbe { isolated: true, ..LinkProbe::default() };
            for choice in rows {
                probe.record(surface.id, link_effect(choice, uri).expect("an enabled row acts"));
            }
            // Copy Link Address copies this exact text: scheme, query and fragment intact.
            assert_eq!(probe.copied, [uri]);
            if uri == WEB {
                assert_eq!(probe.opened, [WEB]);
                assert_eq!(probe.chromium, [(surface.id, WEB.to_owned())]);
            } else {
                assert!(probe.opened.is_empty() && probe.chromium.is_empty(), "a remote file link only copies");
            }
        }
    }

    #[test]
    fn each_row_names_its_effect_and_chromium_gets_a_lowercase_scheme() {
        use super::{Choice, LinkEffect, link_effect};
        let uri = "HTTPS://Example.com/Report?q=Mixed#A";
        assert_eq!(link_effect(Choice::Copy, uri), Some(LinkEffect::Copy(uri.into())));
        assert_eq!(link_effect(Choice::Open, uri), Some(LinkEffect::Open(uri.into())));
        assert_eq!(
            link_effect(Choice::Chromium, uri),
            Some(LinkEffect::Chromium("https://Example.com/Report?q=Mixed#A".into()))
        );
        assert_eq!(link_effect(Choice::Chromium, "no-scheme"), None);
    }

    #[test]
    fn link_menu_rows_have_every_supported_translation() {
        use super::link_choices;
        use graffitty_client_core::localization::{catalog, text};
        let labels: std::collections::BTreeSet<_> = ["https://example.test", "file:///tmp/a"]
            .into_iter()
            .flat_map(|uri| link_choices(uri, false))
            .map(|(_, label, _)| label)
            .collect();
        assert_eq!(labels.len(), 4);
        for label in labels {
            for locale in catalog().locales.keys().filter(|l| *l != "en-US") {
                // `text` falls back to the English source when a translation is missing.
                assert_ne!(text(locale, label), label, "Missing {locale}: {label}");
            }
        }
    }

    #[test]
    fn osc8_and_plain_url_links_clear_when_overwritten_and_preserve_uppercase_scheme() {
        use super::{Choice, LinkEffect, link_choices, link_effect};
        const FILE_URI: &str = "file:///tmp/graffitty-hyperlink-test.txt";
        const UPPER_WEB: &str = "HTTP://example.test/CaseSensitive";

        let link_patterns = patterns(&None).unwrap();
        let mut mirror = Mirror::new(40, 8, (10, 20), Default::default()).unwrap();
        let surface = pointer::Surface {
            id: 1,
            origin: point(px(0.), px(0.)),
            scale: 1.,
            cell: [10., 20.],
        };
        let cell = |col: f32| point(px((col + 0.5) * 10.), px(10.));

        // OSC 8 file link covering ASCII and wide Hangul cells, followed by plain text.
        mirror.vt.vt_write(
            format!("\x1b[?25l\x1b]8;;{FILE_URI}\x1b\\\x1b[38;2;30;220;110mhello 한\x1b[0m\x1b]8;;\x1b\\ plain")
                .as_bytes(),
        );
        for col in [0., 1., 6., 7.] {
            assert_eq!(
                surface.link_match_in(cell(col), &mut mirror, &link_patterns).map(|m| m.uri),
                Some(FILE_URI.to_owned()),
                "col {col} should resolve OSC 8 file URI"
            );
        }
        assert!(surface.link_match_in(cell(12.), &mut mirror, &link_patterns).is_none());

        // Output overwriting the row immediately clears the stale link under a stationary pointer.
        mirror.vt.vt_write(b"\x1b[H\x1b[2Kreplacement");
        assert!(surface.link_match_in(cell(1.), &mut mirror, &link_patterns).is_none());

        // Plain URL detection hits the URL cells and leaves non-link cells empty.
        mirror.vt.vt_write(b"\x1b[H\x1b[2Khttps://example.test");
        assert_eq!(
            surface.link_match_in(cell(3.), &mut mirror, &link_patterns).map(|m| m.uri),
            Some("https://example.test".to_owned())
        );
        assert!(surface.link_match_in(cell(30.), &mut mirror, &link_patterns).is_none());
        assert_eq!(
            link_choices("https://example.test", false),
            vec![
                (Choice::Open, "Open in Browser", true),
                (Choice::Chromium, "Show in Graffitty Chromium", true),
                (Choice::Copy, "Copy Link Address", true),
            ]
        );

        // Uppercase scheme OSC 8 label retains exact URI for menu/open/copy and lowercases scheme for Chromium.
        mirror.vt.vt_write(format!("\x1b[H\x1b[2K\x1b]8;;{UPPER_WEB}\x1b\\web label\x1b]8;;\x1b\\").as_bytes());
        let hit = surface.link_match_in(cell(3.), &mut mirror, &link_patterns).expect("uppercase OSC 8 web link");
        assert_eq!(hit.uri, UPPER_WEB);
        assert_eq!(
            link_choices(&hit.uri, true),
            vec![
                (Choice::Open, "Open in Browser", true),
                (Choice::Chromium, "Show in Graffitty Chromium", true),
                (Choice::Copy, "Copy Link Address", true),
            ]
        );
        assert_eq!(link_effect(Choice::Open, &hit.uri), Some(LinkEffect::Open(UPPER_WEB.into())));
        assert_eq!(link_effect(Choice::Copy, &hit.uri), Some(LinkEffect::Copy(UPPER_WEB.into())));
        assert_eq!(
            link_effect(Choice::Chromium, &hit.uri),
            Some(LinkEffect::Chromium("http://example.test/CaseSensitive".into()))
        );
    }

    /// Mirrors `pointer_popup_smoke.gd`: touch-embedded link popups anchor at
    /// the actual window pointer coordinates rather than a shifted/scaled
    /// canvas origin, across distinct origins and zoom factors.
    #[test]
    fn touch_hold_anchors_link_popup_at_window_pointer_across_origins_and_zooms() {
        use graffitty_scene_core::glam::Vec2;
        use graffitty_scene_core::touch::{Action, Button, Contact, HOLD_MS, TouchNavigation};

        const URI: &str = "https://example.test/docs?tab=1";
        let link_patterns = patterns(&None).unwrap();
        let mut mirror = Mirror::new(40, 6, (10, 20), Default::default()).unwrap();
        mirror
            .vt
            .vt_write(format!("\r\n  \x1b]8;;{URI}\x07open link\x1b]8;;\x07 plain").as_bytes());
        let cell = [10.0_f32, 20.0_f32];

        for (origin_xy, scale) in [
            ([0.0_f32, 0.0], 1.0_f32),
            ([50.0, 40.0], 1.0),
            ([120.0, 80.0], 1.5),
            ([-40.0, 25.0], 2.0),
            ([90.0, 60.0], 0.75),
        ] {
            let surface = pointer::Surface {
                id: 7,
                origin: point(px(origin_xy[0]), px(origin_xy[1])),
                scale,
                cell,
            };
            // Target cell (col=4, row=1) inside the link, computed independently in window space.
            let expected = Vec2::new(
                origin_xy[0] + 4.5 * cell[0] * scale,
                origin_xy[1] + 1.5 * cell[1] * scale,
            );
            let mut nav = TouchNavigation::default();
            nav.set_drag_scroll(true);
            let mut actions = nav.handle(Contact::Down { id: 1, position: expected }, 0).1;
            actions.extend(nav.advance(HOLD_MS));
            let _ = nav.handle(Contact::Up { id: 1, position: expected }, HOLD_MS + 30);

            let right: Vec<(bool, Vec2)> = actions
                .into_iter()
                .filter_map(|action| match action {
                    Action::Button { button: Button::Right, pressed, position, .. } => {
                        Some((pressed, position))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(right, vec![(true, expected), (false, expected)], "origin={origin_xy:?} scale={scale}");

            let down = point(px(right[0].1.x), px(right[0].1.y));
            let up = point(px(right[1].1.x), px(right[1].1.y));
            assert!(!pointer::moved(down, up));
            let hit = surface
                .link_match_in(up, &mut mirror, &link_patterns)
                .expect("window pointer hits link cell");
            let target = Target { pane: surface.id, uri: hit.uri, at: up };
            assert_eq!(target.uri, URI);
            assert_eq!(target.at, point(px(expected.x), px(expected.y)));

            // Plain text cell to the right must not resolve a link at the same transform.
            let plain = point(
                px(origin_xy[0] + 14.5 * cell[0] * scale),
                px(origin_xy[1] + 1.5 * cell[1] * scale),
            );
            assert!(surface.link_match_in(plain, &mut mirror, &link_patterns).is_none());
        }
    }
}
