use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::{CString, c_char, c_void};
unsafe extern "C" {
    fn gft_fixture_line_wheel(view: *mut c_void);
    fn gft_fixture_input_menu(menu: *const c_char, item: *const c_char) -> bool;
}

#[derive(Default)]
pub(super) struct Trial {
    phase: usize,
    sample: usize,
    bottom: i32,
}

impl Trial {
    pub(super) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        let Some(id) = ui.pane else { return Ok(false) };
        let Some(frame) = ui.frames.get(&id) else {
            return Ok(false);
        };
        let row = |cells: &[graffitty_protocol::Cell]| {
            cells
                .iter()
                .map(|c| c.2.as_str())
                .collect::<String>()
                .trim()
                .parse::<i32>()
                .ok()
        };
        let top = frame.lines.first().and_then(|cells| row(cells));
        let speed = [1, 4, 0][self.sample];
        match self.phase {
            0 => {
                win.activate_window();
                ui.focus.focus(win, cx);
                ui.connection.client.input(SessionId(id), b"seq 1 1000\r")?;
            }
            1 => {
                if !frame.lines.iter().any(|cells| row(cells) == Some(1000)) || top.is_none() {
                    return Ok(false);
                }
                self.bottom = top.unwrap();
                let menu = CString::new(ui.label("Edit").to_string())?;
                let item = CString::new(ui.label("Input Settings…").to_string())?;
                anyhow::ensure!(
                    unsafe { gft_fixture_input_menu(menu.as_ptr(), item.as_ptr()) },
                    "missing Input Settings menu"
                );
            }
            2 => {
                if ui.editor.is_none() {
                    return Ok(false);
                }
                win.defer(cx, move |win, cx| {
                    let mut key = Keystroke::parse_with_os(&speed.to_string(), gpui::OperatingSystem::Mac).unwrap();
                    key.key_char = Some(speed.to_string());
                    win.dispatch_keystroke(key, cx);
                    win.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
                    win.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
                });
            }
            3 => {
                anyhow::ensure!(
                    ui.editor.is_none() && ui.scroll_multiplier == f64::from(speed),
                    "speed {speed} was not applied"
                );
                anyhow::ensure!(
                    top == Some(self.bottom),
                    "expected bottom before wheel, got {top:?}"
                );
                let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(win)
                    .map_err(|e| anyhow::anyhow!("{e}"))?
                    .as_raw()
                else {
                    anyhow::bail!("expected AppKit view")
                };
                unsafe {
                    gft_fixture_line_wheel(view.ns_view.as_ptr());
                }
            }
            4 => {
                anyhow::ensure!(
                    top == Some(self.bottom - 10 * speed),
                    "speed={speed} bottom={} top={top:?}",
                    self.bottom
                );
                println!(
                    "scroll_multiplier={speed} first row {} -> {}, moved {} lines",
                    self.bottom,
                    top.unwrap(),
                    self.bottom - top.unwrap()
                );
                self.sample += 1;
                if self.sample == 3 {
                    return Ok(true);
                }
                ui.perform(Action::ScrollBottom, cx)?;
                self.phase = 1;
                return Ok(false);
            }
            _ => unreachable!(),
        }
        println!("Scroll test phase {} complete (speed {speed})", self.phase);
        self.phase += 1;
        Ok(false)
    }
}
