use super::*;
use std::ffi::{CString, c_char};

unsafe extern "C" {
    fn gft_fixture_menu_state(menu: *const c_char, item: *const c_char) -> isize;
    fn gft_fixture_input_menu(menu: *const c_char, item: *const c_char) -> bool;
}

#[derive(Default)]
pub(super) struct Trial {
    pub phase: usize,
    first: Option<u64>,
}

impl Trial {
    pub fn step(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> Result<bool> {
        let Some(tab) = ui.tab else { return Ok(false) };
        let Some(layout) = ui.state.layout.tabs.get(&tab) else { return Ok(false) };
        let view = CString::new(ui.label("View"))?;
        let item = CString::new(ui.label("Floating Pane Physics"))?;
        let checked = unsafe { gft_fixture_menu_state(view.as_ptr(), item.as_ptr()) };
        win.defer(cx, |w, c| { w.refresh(); w.draw(c).clear(c); });
        match self.phase {
            0 => {
                win.activate_window();
                ui.focus.focus(win, cx);
                self.first = Some(tab);
            }
            1 if checked == 1 && layout.physics => {
                println!("A tab={tab} physics=true menu=checked");
                if win.is_window_active() {
                    anyhow::ensure!(unsafe { gft_fixture_input_menu(view.as_ptr(), item.as_ptr()) });
                } else {
                    // AppKit disables native input in a locked login session.
                    // Dispatch the action installed on the menu into the fixture window.
                    let menus = cx.get_menus().unwrap_or_default();
                    let action = menus.into_iter()
                        .find(|menu| menu.name.as_ref() == ui.label("View"))
                        .and_then(|menu| menu.items.into_iter().find_map(|item| match item {
                            gpui::OwnedMenuItem::Action { name, action, .. } if name == ui.label("Floating Pane Physics") => Some(action),
                            _ => None,
                        })).ok_or_else(|| anyhow::anyhow!("missing View menu action"))?;
                    println!("Dispatching the installed menu action to the fixture window");
                    win.defer(cx, |w, c| w.dispatch_action(action, c));
                }
            }
            2 if checked == 0 && !layout.physics => {
                println!("A tab={tab} physics=false menu=unchecked");
                ui.perform(Action::NewTab, cx)?;
            }
            3 if Some(tab) != self.first && checked == 1 && layout.physics => {
                println!("B tab={tab} physics=true menu=checked");
                ui.select(self.first)?;
                cx.notify();
            }
            4 if Some(tab) == self.first && checked == 0 && !layout.physics => {
                println!("A revisited tab={tab} physics=false menu=unchecked");
                ui.open_palette("FloatingPanePhysics".into(), cx);
                anyhow::ensure!(ui.palette.accepted().is_some_and(|c| c.title == ui.label("Floating Pane Physics")));
                win.defer(cx, |w, c| { w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), c); });
            }
            5 if Some(tab) == self.first && checked == 1 && layout.physics => {
                println!("A after palette tab={tab} physics=true menu=checked");
                ui.toggle_pane_physics()?;
                anyhow::ensure!(ui.physics_intent() == Some(false), "First toggle was not reflected immediately");
                ui.toggle_pane_physics()?;
                anyhow::ensure!(ui.physics_intent() == Some(true), "Queued toggle did not supersede the first");
            }
            6 if !ui.workspace_edit_pending() && ui.pending_physics.is_empty() => {
                anyhow::ensure!(Some(tab) == self.first && layout.physics && checked == 1,
                    "Two rapid toggles failed to restore the original setting");
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.phase += 1;
        Ok(false)
    }
}
