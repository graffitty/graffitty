use super::*;
use anyhow::Context as _;
use std::ffi::{CString, c_char};

unsafe extern "C" {
    fn gft_fixture_input_menu(menu: *const c_char, item: *const c_char) -> bool;
}

#[derive(Default)]
pub(super) struct Trial {
    pub phase: usize,
    previous: Option<u64>,
    first: Option<(u64, u64)>,
    split_test: bool,
    aim: Option<Point<Pixels>>,
}

impl Trial {
    pub fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        let Some(id) = ui.pane else { return Ok(false) };
        let Some(frame) = ui.frames.get(&id) else {
            return Ok(false);
        };
        match self.phase {
            0 => {
                self.split_test = std::env::args().any(|arg| arg == "--test-split-environment");
                self.first = ui.tab.map(|tab| (tab, id));
                anyhow::ensure!(self.first.is_some() && ui.state.tabs.len() == 1);
                win.activate_window();
                ui.focus.focus(win, cx);
                let menu = CString::new(ui.label("Shell"))?;
                let item = CString::new(ui.label("Session Defaults…"))?;
                anyhow::ensure!(unsafe { gft_fixture_input_menu(menu.as_ptr(), item.as_ptr()) });
            }
            9 => {
                ui.focus.focus(win, cx);
                win.dispatch_action(Box::new(rename::SessionDefaults), cx);
            }
            1 | 10 => {
                if ui.editor.is_none() {
                    return Ok(false);
                }
                let value = if self.phase == 1 { "review" } else { "draft" };
                win.defer(cx, move |w, c| {
                    w.dispatch_keystroke(Keystroke::parse("cmd-a").unwrap(), c);
                    for ch in format!("AUDIT_PROFILE={value}").chars() {
                        let k = Keystroke {
                            key: ch.to_ascii_lowercase().to_string(),
                            key_char: Some(ch.to_string()),
                            modifiers: Default::default(),
                        };
                        w.dispatch_keystroke(k, c);
                    }
                });
            }
            2 | 11 => {
                let key = if self.phase == 2 {
                    "submit-editor"
                } else {
                    "cancel-rename"
                };
                let expected = if self.phase == 2 {
                    "AUDIT_PROFILE=review"
                } else {
                    "AUDIT_PROFILE=draft"
                };
                anyhow::ensure!(
                    ui.editor
                        .as_ref()
                        .is_some_and(|editor| editor.text == expected),
                    "environment draft did not match {expected}"
                );
                if !editor_button_ready(ui, win, cx, key, &mut self.aim)? {
                    return Ok(false);
                }
            }
            3 => {
                // The native click can arrive after the next replay tick.
                let editor = ui
                    .editor
                    .as_ref()
                    .context("Apply closed Session Defaults")?;
                let Some(message) = editor.message else {
                    return Ok(false);
                };
                anyhow::ensure!(
                    message == "Defaults applied to future local sessions.",
                    "{message}"
                );
                anyhow::ensure!(
                    ui.session_environment
                        .get("AUDIT_PROFILE")
                        .map(String::as_str)
                        == Some("review")
                );
                win.defer(cx, |w, c| {
                    w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), c);
                });
            }
            4 if self.split_test => {
                self.previous = Some(id);
                self.phase = 6;
                return Ok(false);
            }
            4 | 7 | 13 => {
                if ui.editor.is_some() || self.previous == Some(id) {
                    return Ok(false);
                }
                ui.connection.client.input(
                    SessionId(id),
                    b"printf '%s\\n' \"${AUDIT_PROFILE-unset}\"\r",
                )?;
                self.previous = Some(id);
            }
            5 | 8 | 14 => {
                let expected = if self.phase == 5 { "unset" } else { "review" };
                if !frame.lines.iter().any(|line| {
                    line.iter()
                        .map(|cell| cell.2.as_str())
                        .collect::<String>()
                        .trim()
                        == expected
                }) {
                    return Ok(false);
                }
                println!(
                    "Session Defaults phase {}: tab {:?} pane t{id} printf returned {expected}",
                    self.phase, ui.tab
                );
                if self.phase == 8 && self.split_test {
                    anyhow::ensure!(ui.tab != self.first.map(|(tab, _)| tab));
                    win.defer(cx, |w, c| {
                        w.dispatch_keystroke(Keystroke::parse("cmd-1").unwrap(), c);
                    });
                    self.phase = 15;
                    return Ok(false);
                }
                if self.phase == 14 {
                    return Ok(true);
                }
            }
            6 | 12 => {
                if ui.editor.is_some() {
                    return Ok(false);
                }
                win.defer(cx, |w, c| {
                    w.dispatch_keystroke(Keystroke::parse("cmd-t").unwrap(), c);
                });
            }
            15 => {
                if ui.tab.zip(ui.pane) != self.first {
                    return Ok(false);
                }
                println!("NewPaneRight source: tab {:?} pane t{id}", ui.tab);
                ui.perform(Action::NewPaneRight, cx)?;
            }
            16 | 17 => {
                let (tab, source) = self.first.unwrap();
                if ui.tab != Some(tab) || id == source || self.previous == Some(id) {
                    return Ok(false);
                }
                let layout = &ui.state.layout.tabs[&tab];
                anyhow::ensure!(
                    [source, id]
                        .iter()
                        .all(|&p| layout.window(&pane_id::address(p)).is_some())
                );
                for (pane, expected) in [(source, "unset"), (id, "review")] {
                    if self.phase == 16 {
                        ui.connection.client.input(
                            SessionId(pane),
                            b"printf '%s\\n' \"${AUDIT_PROFILE-unset}\"\r",
                        )?;
                    } else {
                        let Some(frame) = ui.frames.get(&pane) else {
                            return Ok(false);
                        };
                        if !frame.lines.iter().any(|line| {
                            line.iter().map(|c| c.2.as_str()).collect::<String>().trim() == expected
                        }) {
                            return Ok(false);
                        }
                    }
                }
                if self.phase == 17 {
                    println!(
                        "After split: tab {tab} original t{source} printf returned unset; new t{id} printf returned review"
                    );
                    return Ok(true);
                }
            }
            _ => unreachable!(),
        }
        println!("Completed session environment phase {}", self.phase);
        self.phase += 1;
        Ok(false)
    }
}
