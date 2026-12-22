use super::*;

/// Opts `--test-terminal-links` into the isolated mode (terminal-bench builds only).
pub(crate) const ISOLATED_LINKS: &str = "GRAFFITTY_TEST_ISOLATED_LINKS";

#[derive(Default)]
pub(crate) struct LinkProbe {
    pub surface: Option<pointer::Surface>,
    /// Isolated mode: link choices only record here. No system clipboard,
    /// OS browser or `chromium.create` (`link_menu::choose_link`).
    pub isolated: bool,
    /// Why the isolated mode could not start; the first step fails with it.
    pub refused: Option<String>,
    pub copied: Vec<String>,
    pub opened: Vec<String>,
    /// (source pane, URL) for each Show in Graffitty Chromium.
    pub chromium: Vec<(u64, String)>,
    /// The linked pane and tab while the close-with-pane check runs.
    pub closing: Option<(u64, Option<u64>)>,
}
impl Global for LinkProbe {}

impl LinkProbe {
    pub(crate) fn from_env() -> Self {
        let mode = isolated_mode(std::env::var(ISOLATED_LINKS).ok().as_deref(), cfg!(feature = "terminal-bench"));
        Self { isolated: mode == Ok(true), refused: mode.err(), ..Self::default() }
    }

    pub(crate) fn record(&mut self, pane: u64, effect: crate::link_menu::LinkEffect) {
        use crate::link_menu::LinkEffect::*;
        match effect {
            Copy(uri) => self.copied.push(uri),
            Open(uri) => self.opened.push(uri),
            Chromium(url) => self.chromium.push((pane, url)),
        }
    }
}

/// Only `1` enables the isolated mode, and only in a terminal-bench build.
/// Any other value refuses to run, so a typo never falls back to the full
/// smoke, which opens the default browser and a Chromium pane.
fn isolated_mode(value: Option<&str>, bench: bool) -> Result<bool, String> {
    match value {
        None | Some("") => Ok(false),
        Some("1") if bench => Ok(true),
        Some("1") => Err(format!("{ISOLATED_LINKS}=1 needs a build with --features terminal-bench")),
        Some(other) => Err(format!("{ISOLATED_LINKS} must be 1 or unset, not {other:?}")),
    }
}

pub(super) fn link_step(
    stage: &mut i32,
    ui: &mut Desktop,
    win: &mut Window,
    cx: &mut Context<Desktop>,
) -> Result<bool> {
    const WEB: &str = "https://example.com/Report?q=Mixed#A";
    const FILE: &str = "file:///tmp/Report%20Mixed#A";
    if let Some(reason) = &cx.global::<LinkProbe>().refused {
        anyhow::bail!("{reason}");
    }
    let isolated = cx.global::<LinkProbe>().isolated;
    let Some(surface) = cx.global::<LinkProbe>().surface else {
        return Ok(false);
    };
    let cell = |col: f32, row: f32| {
        surface.origin
            + point(
                px((col + 0.5) * surface.cell[0] * surface.scale),
                px((row + 0.5) * surface.cell[1] * surface.scale),
            )
    };
    let show = |ui: &mut Desktop| {
        // A foreground raw-mode process records exactly what reaches the PTY.
        // Keep the command ASCII through interactive shells in the C locale.
        // Python expands the Korean label before writing UTF-8 to the PTY.
        let script = format!(
            r#"import os,tty,termios
old=termios.tcgetattr(0)
tty.setraw(0)
try:
 os.write(1,"\033[?1000h\033[?1006h\033[2J\033[H\033]8;;{WEB}\007\ub9ac\ud3ec\ud2b8 \uc5f4\uae30\033]8;;\007\r\n\033]8;;{FILE}\007file link\033]8;;\007".encode())
 data=b""
 while not data.endswith(b"m"): data+=os.read(0,128)
 os.write(1,b"\033[?1000l\033[?1006l\033[4;1H"+data.hex().encode()+b"\r\n")
 data=b""
 while len(data)<5: data+=os.read(0,5-len(data))
 os.write(1,b"binding="+data+b"\r\n")
finally: termios.tcsetattr(0,termios.TCSANOW,old)"#
        );
        let code = serde_json::to_string(&script)?;
        let cmd = format!("\x15python3 -c 'exec({code})'\r");
        ui.connection
            .client
            .input(SessionId(surface.id), cmd.as_bytes())
    };
    match *stage {
        0 if ui
            .frames
            .get(&surface.id)
            .is_some_and(|f| f.lines.iter().flatten().any(|c| !c.2.trim().is_empty())) =>
        {
            show(ui)?
        }
        1 | 3 | 5 | 12 => {
            let row = if *stage == 3 { 1. } else { 0. };
            let uri = if row == 1. { FILE } else { WEB };
            if surface.link(ui, cell(1., row)).as_deref() != Some(uri) {
                return Ok(false);
            }
            fixture_click(cell(1., row), MouseButton::Right, win, cx)?;
        }
        2 | 4 | 6 | 13 | 40 => {
            let Some(target) = &ui.link_menu else {
                return Ok(false);
            };
            let expected = if matches!(*stage, 4 | 40) { FILE } else { WEB };
            anyhow::ensure!(
                target.uri == expected,
                "clicked link resolved to {}",
                target.uri
            );
            if isolated && *stage == 4 {
                // Try the disabled Chromium row before copying the local file.
                fixture_click(target.at + point(px(50.), px(8. + 44. + 22.)), MouseButton::Left, win, cx)?;
                *stage = 40;
                return Ok(false);
            }
            if *stage == 40 {
                let probe = cx.global::<LinkProbe>();
                anyhow::ensure!(probe.chromium.is_empty() && probe.opened.is_empty() && probe.copied == [WEB],
                    "the disabled file action emitted a link effect");
                *stage = 4;
            }
            let row = match *stage {
                6 => 0.,
                13 => 1.,
                _ => 2.,
            };
            // PopupChrome rows: 8 pt margin, 44 pt rows, an 11 pt separator before Copy.
            let at = target.at + point(px(50.), px(8. + 22. + 44. * row + if row == 2. { 11. } else { 0. }));
            fixture_click(at, MouseButton::Left, win, cx)?;
        }
        7 if cx.global::<LinkProbe>().opened == [WEB] => {
            // The script must still wait in its first read with tracking on;
            // otherwise the right click below cannot be reported.
            let m = ui.mirrors.get(&surface.id).ok_or_else(|| anyhow::anyhow!("linked terminal t{} has no mirror", surface.id))?;
            anyhow::ensure!(
                !m.exited && m.vt.is_mouse_tracking()?,
                "mouse tracking ended before the right click: {}",
                link_diagnostics(ui, cx)
            );
            anyhow::ensure!(
                usize::from(m.columns) > REPORT_COLUMN,
                "a {}-column terminal has no cell {REPORT_COLUMN} for the report",
                m.columns
            );
            // The full mode's browser took focus. Nothing does in isolated mode.
            anyhow::ensure!(
                surface.link(ui, cell(REPORT_COLUMN as f32, 0.)).is_none(),
                "the fixture link extends into the mouse-report cell"
            );
            if !isolated {
                win.activate_window();
            }
            fixture_click(cell(REPORT_COLUMN as f32, 0.), MouseButton::Right, win, cx)?;
        }
        8 => {
            let expected = report_hex(REPORT_COLUMN);
            // Wait while the row is empty or still arriving.
            match reported_row(ui, surface.id) {
                Some(row) if row == expected => {}
                Some(row) if !expected.starts_with(&row) => {
                    anyhow::bail!("the right click reported {row}, expected {expected}")
                }
                _ => return Ok(false),
            }
            ui.mouse_bindings.insert(0, mouse_bindings::MouseBinding {
                button: 2,
                modifiers: 0,
                action: "send_text:BOUND".into(),
            });
            fixture_click(cell(1., 0.), MouseButton::Right, win, cx)?;
        }
        9 => {
            if !frame_has(ui, surface.id, "binding=BOUND") {
                return Ok(false);
            }
            anyhow::ensure!(ui.link_menu.is_none(), "explicit binding opened link menu");
            ui.mouse_bindings.remove(0);
        }
        10 => {
            #[cfg(target_os = "macos")]
            mouse_gesture(cell(1., 0.), cell(4., 0.), 1, true, win, cx);
        }
        11 => {
            anyhow::ensure!(ui.link_menu.is_none(), "right drag opened menu");
        }
        14 => {
            let browsers = ui
                .metadata
                .values()
                .filter(|m| {
                    m["state"]["tabs"]
                        .as_array()
                        .is_some_and(|tabs| tabs.iter().any(|t| t["url"] == WEB))
                })
                .count();
            if !isolated && browsers != 1 {
                return Ok(false);
            }
            anyhow::ensure!(ui.link_menu.is_none(), "Chromium selection left a reusable link target");
            let probe = cx.global::<LinkProbe>();
            anyhow::ensure!(
                probe.opened == [WEB] && probe.chromium == [(surface.id, WEB.to_owned())],
                "expected one open and one Chromium request for {WEB} from t{}: opened {:?}, chromium {:?}",
                surface.id,
                probe.opened,
                probe.chromium
            );
            if isolated {
                anyhow::ensure!(browsers == 0, "the isolated mode created a Chromium pane");
                println!(
                    "Both URI copies matched in memory. Open and Show in Graffitty Chromium targeted {WEB} without a browser."
                );
            } else {
                println!(
                    "Both URI copies matched. The default browser received one open and one Chromium pane navigated to {WEB}."
                );
            }
            // A second terminal keeps the tab open after the linked pane closes.
            ui.pane = Some(surface.id);
            ui.perform(Action::NewPaneRight, cx)?;
            cx.global_mut::<LinkProbe>().closing = Some((surface.id, ui.tab));
        }
        15 => {
            let (linked, _) = cx.global::<LinkProbe>().closing.unwrap();
            let split = ui.subscribed.iter().any(|id| id.0 != linked && id.0 < pane_id::CHROMIUM_BASE);
            if !split || !ui.metadata.contains_key(&linked) {
                return Ok(false);
            }
            // The split focuses the new pane; the probe follows the focused terminal.
            ui.pane = Some(linked);
            cx.global_mut::<LinkProbe>().surface = None;
        }
        16 => {
            let (linked, _) = cx.global::<LinkProbe>().closing.unwrap();
            if surface.id != linked {
                // A late focus reply for the split may still move focus.
                ui.pane = Some(linked);
                return Ok(false);
            }
            if surface.link(ui, cell(1., 0.)).as_deref() != Some(WEB) {
                return Ok(false);
            }
            fixture_click(cell(1., 0.), MouseButton::Right, win, cx)?;
        }
        17 => {
            let (linked, _) = cx.global::<LinkProbe>().closing.unwrap();
            if !ui.link_menu.as_ref().is_some_and(|t| t.pane == linked && t.uri == WEB) {
                return Ok(false);
            }
            // Another client or an agent closes the pane while its menu is open.
            ui.request(json!({"type":"close","session":linked}))?;
        }
        18 => {
            let (linked, tab) = cx.global::<LinkProbe>().closing.unwrap();
            if ui.metadata.contains_key(&linked) {
                return Ok(false);
            }
            anyhow::ensure!(ui.tab == tab, "closing the linked pane changed tabs {tab:?} -> {:?}", ui.tab);
            anyhow::ensure!(ui.link_menu.is_none(), "link menu outlived its closed pane");
            let probe = cx.global::<LinkProbe>();
            anyhow::ensure!(probe.chromium.len() == 1, "a menu for a closed pane sent chromium.create");
            println!("The link menu closed with its pane while the tab stayed open.");
            if isolated {
                anyhow::ensure!(probe.copied == [WEB, FILE], "copies {:?}", probe.copied);
                println!("Isolated link mode used no system clipboard, browser or Chromium.");
            }
            return Ok(true);
        }
        _ => return Ok(false),
    }
    if matches!(*stage, 3 | 5) {
        let expected = if *stage == 3 { WEB } else { FILE };
        let copied = if isolated {
            cx.global::<LinkProbe>().copied.last().cloned()
        } else {
            cx.read_from_clipboard().and_then(|c| c.text())
        };
        anyhow::ensure!(copied.as_deref() == Some(expected), "clipboard differs from {expected}");
    }
    *stage += 1;
    Ok(false)
}

/// The 0-based cell the mouse-report right click uses: past the link text,
/// so it reaches the program instead of opening the link menu.
const REPORT_COLUMN: usize = 20;

/// The SGR 1006 right press and release at `column` on row 1, as the script
/// prints them (`data.hex()` on row 4).
fn report_hex(column: usize) -> String {
    format!("\x1b[<2;{0};1M\x1b[<2;{0};1m", column + 1)
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The fixture writes the hex report at row 4. Its 40 digits wrap in a
/// 39-column split. Stop at the first blank or non-hex row.
fn reported_row(ui: &Desktop, id: u64) -> Option<String> {
    let rows = ui.frames.get(&id)?.lines.iter().skip(3);
    joined_hex(rows.map(|r| r.iter().map(|c| c.2.as_str()).collect::<String>()))
}

fn joined_hex(rows: impl Iterator<Item = String>) -> Option<String> {
    let mut report = String::new();
    for row in rows {
        let digits = row.trim();
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            break;
        }
        report.push_str(digits);
    }
    (!report.is_empty()).then_some(report)
}

/// The linked terminal's state for a failed link step: every frame row with
/// its index, size, viewport scroll and mouse tracking.
pub(super) fn link_diagnostics(ui: &Desktop, cx: &App) -> String {
    let Some(id) = cx.try_global::<LinkProbe>().and_then(|p| p.surface).map(|s| s.id) else {
        return "no linked terminal yet".into();
    };
    let rows = ui.frames.get(&id).map(|f| {
        f.lines
            .iter()
            .enumerate()
            .map(|(i, r)| format!("{i}:{:?}", r.iter().map(|c| c.2.as_str()).collect::<String>().trim_end()))
            .collect::<Vec<_>>()
    });
    let mirror = ui.mirrors.get(&id).map(|m| {
        format!(
            "{}x{} scroll={} exited={} tracking={:?} frozen={}",
            m.columns,
            m.rows,
            m.scroll,
            m.exited,
            m.vt.is_mouse_tracking().ok(),
            m.tools.frozen()
        )
    });
    format!("t{id} {mirror:?} rows {rows:?}")
}

fn frame_has(ui: &Desktop, id: u64, text: &str) -> bool {
    ui.frames.get(&id).is_some_and(|f| {
        f.lines.iter().any(|r| {
            r.iter()
                .map(|c| c.2.as_str())
                .collect::<String>()
                .contains(text)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{ISOLATED_LINKS, LinkProbe, isolated_mode};
    use crate::link_menu::LinkEffect;

    #[test]
    fn only_one_in_a_terminal_bench_build_enables_the_isolated_mode() {
        assert_eq!(isolated_mode(None, true), Ok(false));
        assert_eq!(isolated_mode(Some(""), false), Ok(false));
        assert_eq!(isolated_mode(Some("1"), true), Ok(true));
        // Never fall back to the full smoke, which opens real browsers.
        let missing = isolated_mode(Some("1"), false).unwrap_err();
        assert!(missing.contains("terminal-bench"), "{missing}");
        for typo in ["true", "yes", "0", " 1"] {
            let refused = isolated_mode(Some(typo), true).unwrap_err();
            assert!(refused.starts_with(ISOLATED_LINKS), "{refused}");
        }
    }

    #[test]
    fn the_mouse_report_survives_a_narrow_split() {
        let hex = super::report_hex(super::REPORT_COLUMN);
        let rows = [&hex[..39], &hex[39..], "", "deadbeef"];
        assert_eq!(super::joined_hex(rows.into_iter().map(str::to_owned)), Some(hex));
        assert_eq!(super::joined_hex(["  ", "de"].into_iter().map(str::to_owned)), None);
    }

    #[test]
    fn the_right_click_report_matches_the_sgr_bytes_at_its_column() {
        use super::{REPORT_COLUMN, report_hex};
        // The full smoke's original literal: ESC [ < 2 ; 21 ; 1 M, then m.
        let literal: String = b"\x1b[<2;21;1M\x1b[<2;21;1m".iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(report_hex(REPORT_COLUMN), literal);
        assert_eq!(report_hex(11), "1b5b3c323b31323b314d1b5b3c323b31323b316d");
    }

    #[test]
    fn the_probe_keeps_each_link_effect_with_its_source_pane() {
        let mut probe = LinkProbe { isolated: true, ..LinkProbe::default() };
        probe.record(4, LinkEffect::Copy("file:///tmp/a".into()));
        probe.record(4, LinkEffect::Open("https://example.com".into()));
        probe.record(4, LinkEffect::Chromium("https://example.com".into()));
        assert_eq!(probe.copied, ["file:///tmp/a"]);
        assert_eq!(probe.opened, ["https://example.com"]);
        assert_eq!(probe.chromium, [(4, "https://example.com".to_owned())]);
    }
}
