use super::*;

#[derive(Default)]
pub(super) struct Trial {
    floating: bool,
    pub(super) phase: usize,
    first: String,
    dock_width: Option<Pixels>,
    second: String,
    panel: Option<WindowHandle<dock::FloatingPanel>>,
}

fn shell(ui: &mut Desktop, command: &[u8]) -> Result<()> {
    ui.connection
        .client
        .input(SessionId(ui.pane.unwrap()), command)
}

impl Trial {
    pub(super) fn new(floating: bool) -> Self {
        Self {
            floating,
            ..Default::default()
        }
    }

    pub(super) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        let panels: Vec<_> = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<dock::FloatingPanel>())
            .collect();
        match self.phase {
            0 if ui.pane.is_some() && !ui.frames.is_empty() => {
                if self.floating {
                    let bounds = Bounds::centered(
                        win.display(cx).map(|d| d.id()),
                        size(px(420.), px(560.)),
                        cx,
                    );
                    ui.float_panel(1, bounds, false, win, cx)?;
                }
                self.first = ui.workspace.clone();
                shell(ui, b"\x15gft_pid=$$; echo first-$((3+4))\r")?;
            }
            1 if frame_contains(ui, "first-7") => ui.perform(Action::NewSession, cx)?,
            2 if ui.workspace != self.first && ui.pane.is_some() && !ui.frames.is_empty() => {
                cx.activate(true);
                win.activate_window();
                ui.focus.focus(win, cx);
                self.second = ui.workspace.clone();
                shell(ui, b"\x15gft_pid=$$; echo second-$((3+5))\r")?;
            }
            3 if win.is_window_active() && frame_contains(ui, "second-8") => {
                if ui.docks.panel_open(dock::SESSIONS) {
                    ui.perform(Action::AllSessions, cx)?;
                }
                ui.open_palette("AllSessions".into(), cx);
                anyhow::ensure!(
                    ui.palette
                        .accepted()
                        .is_some_and(|c| c.action["action"] == "AllSessions"),
                    "palette selection"
                );
                win.defer(cx, |win, cx| {
                    win.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
                });
            }
            4 if ui.docks.panel_open(dock::SESSIONS) && panels.len() == usize::from(self.floating) => {
                if !self.floating {
                    let width = ui.mod_panels.borrow().measured_width(dock::SESSIONS);
                    if width <= px(0.) { return Ok(false); }
                    self.dock_width = Some(width);
                }
                ui.perform(Action::AllSessions, cx)?;
                anyhow::ensure!(!ui.docks.panel_open(dock::SESSIONS), "Second invocation closes Sessions");
            }
            5 if panels.is_empty() && !ui.docks.panel_open(dock::SESSIONS) => {
                ui.perform(Action::AllSessions, cx)?;
                return Ok(false);
            }
            5 if ui.docks.panel_open(dock::SESSIONS) && panels.len() == usize::from(self.floating) => {
                self.panel = panels.first().copied();
                let key = crate::mod_panel::session_row_key(ui.session_group(), &self.first);
                let Some(pos) = ui.mod_panels.borrow().hit_center(1, &key) else {
                    return Ok(false);
                };
                if let Some(handle) = self.panel {
                    win.defer(cx, move |_, cx| {
                        handle
                            .update(cx, |_, w, cx| mouse_gesture(pos, pos, 1, false, w, cx))
                            .unwrap();
                    });
                } else {
                    anyhow::ensure!(
                        Some(ui.mod_panels.borrow().measured_width(dock::SESSIONS)) == self.dock_width,
                        "reopening changed the Sessions dock width"
                    );
                    mouse_gesture(pos, pos, 1, false, win, cx);
                }
            }
            6 if ui.workspace == self.first
                && win.is_window_active()
                && ui.focus.is_focused(win)
                && !ui.frames.is_empty() =>
            {
                anyhow::ensure!(
                    panels.as_slice() == self.panel.as_slice(),
                    "selection closed the list"
                );
                // Docked, `panels` is empty either way, and `show_sessions`
                // would re-dock a closed panel: check the dock itself.
                anyhow::ensure!(
                    self.floating || ui.docks.panel_open(dock::SESSIONS),
                    "selection closed the Sessions dock"
                );
                ui.show_sessions(cx);
            }
            7 if !self.floating => {
                // Raising an open panel unfolds the rail. Wait for the
                // expanded header before clicking its close button.
                let bounds = ui.mod_panels.borrow().measured_bounds(dock::SESSIONS);
                if bounds.size.width < px(dock::COMPACT) { return Ok(false); }
                let close = point(bounds.right() - px(10.), bounds.top() - px(10.));
                mouse_gesture(close, close, 1, false, win, cx);
            }
            7 if cx.active_window() == self.panel.map(Into::into) => {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                self.panel.unwrap().update(cx, |_, w, _| {
                    let handle = HasWindowHandle::window_handle(w).unwrap();
                    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
                        unreachable!()
                    };
                    unsafe extern "C" {
                        fn gft_close_fixture_window(view: *mut std::ffi::c_void);
                    }
                    unsafe { gft_close_fixture_window(raw.ns_view.as_ptr()) };
                })?;
            }
            // Docked, × must close the panel: hiding every dock also clears
            // `panel_visible` and is not a close.
            8 if panels.is_empty()
                && if self.floating { !ui.docks.panel_visible(dock::SESSIONS) } else { !ui.docks.panel_open(dock::SESSIONS) }
                && win.is_window_active()
                && ui.focus.is_focused(win)
                && ui.workspace == self.first =>
            {
                shell(
                    ui,
                    b"\x15test \"$gft_pid\" = \"$$\" && echo survived-$((2+3))\r",
                )?;
            }
            9 if frame_contains(ui, "survived-5") => ui.perform(Action::LastSession, cx)?,
            10 if ui.workspace == self.second && !ui.frames.is_empty() => {
                shell(
                    ui,
                    b"\x15test \"$gft_pid\" = \"$$\" && echo survived-$((3+4))\r",
                )?;
            }
            11 if frame_contains(ui, "survived-7") => ui.perform(Action::AllSessions, cx)?,
            12 if panels.len() == usize::from(self.floating) && ui.docks.panel_visible(1) => {
                return Ok(true);
            }
            _ => return Ok(false),
        }
        println!(
            "Sessions window phase {} passed in {}",
            self.phase, ui.workspace
        );
        self.phase += 1;
        cx.notify();
        Ok(false)
    }
}
