//! Live Desktop replay for overlay dispatch, rendering and lifetime.
use super::*;

pub(crate) struct Trial {
    dir: tempfile::TempDir,
    step: usize,
    opened: Option<Instant>,
    source: Option<u64>,
    child_sent: bool,
}
impl Default for Trial {
    fn default() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), step: 0, opened: None, source: None, child_sent: false }
    }
}
impl Trial {
    pub(crate) fn step(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> anyhow::Result<bool> {
        if !ui.workspace_topology_ready || ui.pane.is_none() { return Ok(false); }
        if self.source.is_none() {
            let path = self.dir.path().join("main.js");
            std::fs::write(&path, r#"import {View, div} from 'graffitty-ui';
import {run, notify, props} from 'graffitty';
export default class extends View {
 render() {
  if (!this.sent) { this.sent = true; run("TogglePrefix", {}); notify({title:"Overlay audit " + props().kind}); }
  return div().child("Overlay audit");
 }
}"#)?;
            let mut spec = ui.settings.mods.values().next().unwrap().clone();
            spec.entry = Some(path.to_string_lossy().into_owned());
            spec.enabled = Some(true);
            ui.settings.mods.insert("overlay-audit".into(), spec);
            self.source = Some(ui.mod_panels.borrow().copies[0].clone().map_err(anyhow::Error::msg)?);
        }
        let source = self.source.unwrap();
        // Step 2: a popup opens a native window; the desktop's blur keeps both.
        let kinds = ["dialog", "popup", "popup-window", "window"];
        let popup = "live-popup";
        if self.step >= kinds.len() {
            anyhow::ensure!(ui.mod_panels.borrow().overlays.is_empty());
            anyhow::ensure!(!cx.windows().iter().any(|w| w.downcast::<OverlayWindow>().is_some()), "Retired overlay window survived");
            println!("PASS native overlay dialog, popup, popup-opened window, window, actions and source retirement");
            return Ok(true);
        }
        let id = "live-audit";
        if self.opened.is_none() {
            if self.step == 0 {
                use gpui::EntityInputHandler;
                ui.replace_and_mark_text_in_range(None, "한", None, win, cx);
                anyhow::ensure!(!ui.composition.text.is_empty(), "Expected a pending terminal preedit");
            }
            let (target, kind) = if self.step == 2 { (popup, "popup") } else { (id, kinds[self.step]) };
            ui.dispatch_mod_requests(vec![graffitty_mods::Request::OpenOverlay {
                copy: source, id: target.into(), spec: json!({"mod":"overlay-audit","kind":kind})
            }], None, win, cx);
            self.opened = Some(Instant::now());
            self.child_sent = false;
            cx.notify();
            return Ok(false);
        }
        if self.step == 2 && !self.child_sent {
            let Some(opener) = ui.mod_panels.borrow().overlays.get(popup).map(|entry| entry.copy) else {
                anyhow::bail!("Popup closed before it opened its window");
            };
            ui.dispatch_mod_requests(vec![graffitty_mods::Request::OpenOverlay {
                copy: opener, id: id.into(), spec: json!({"mod":"overlay-audit","kind":"window","props":{"kind":kinds[2]}})
            }], None, win, cx);
            self.child_sent = true;
            return Ok(false);
        }
        let elapsed = self.opened.unwrap().elapsed();
        anyhow::ensure!(elapsed < std::time::Duration::from_secs(10), "Overlay {} never rendered or dispatched", kinds[self.step]);
        let ready = {
            let panels = ui.mod_panels.borrow();
            let entry = panels.overlays.get(id).ok_or_else(|| anyhow::anyhow!("Overlay disappeared"))?;
            let bounds = entry.bounds.get();
            bounds.size.width > px(0.) && bounds.size.height > px(0.)
                && (self.step < 2 || entry.window.is_some())
        };
        if !ready || !cx.global::<notifications::History>().latest_mod_title().is_some_and(|title| title == format!("Overlay audit {}", kinds[self.step])) || elapsed < std::time::Duration::from_millis(200) {
            return Ok(false);
        }
        if self.step == 0 {
            use gpui::EntityInputHandler;
            anyhow::ensure!(ui.has_modal_mod_overlay());
            anyhow::ensure!(ui.composition.text.is_empty(), "Modal kept a pending preedit");
            ui.replace_and_mark_text_in_range(None, "한", None, win, cx);
            anyhow::ensure!(ui.composition.text.is_empty(), "Modal let preedit reach the terminal");
            anyhow::ensure!(ui.selected_text_range(false, win, cx).is_none());
        }
        if self.step == 2 {
            // The desktop's blur when no overlay window reads as active yet (Linux).
            ui.close_popup_overlays(cx);
            let kept = {
                let panels = ui.mod_panels.borrow();
                panels.overlays.get(popup).is_some() && panels.overlays.get(id).is_some_and(|entry| entry.window.is_some())
            };
            anyhow::ensure!(kept, "Desktop blur closed a popup and the window it opened");
            // Closing the popup closes the window it opened.
            ui.dispatch_mod_requests(vec![graffitty_mods::Request::CloseOverlay { copy: source, id: popup.into() }], None, win, cx);
        } else if self.step == 3 {
            ui.mod_panels.get_mut().retire_copy(source);
            ui.drain_retired_overlay_windows(cx);
        } else {
            ui.dispatch_mod_requests(vec![graffitty_mods::Request::CloseOverlay { copy: source, id:id.into() }], None, win, cx);
        }
        anyhow::ensure!(ui.mod_panels.borrow().overlays.is_empty());
        self.step += 1;
        self.opened = None;
        win.activate_window();
        Ok(false)
    }
}
