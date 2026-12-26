//! Renaming a saved checkpoint in its row: the menu, the field and the request.
use super::dialog::Parts;
use super::form::{TAGS, load_failure};
use super::*;
use crate::text_box::{Limits, TextBox};
use context_menu::Item;
use graffitty_workspace_core::{
    checkpoint::MAX_NAME,
    checkpoint_choice::{Entry, entries},
};

const MENU: &str = "checkpoint-entry-menu";
const FAILED: &str = "Checkpoint rename failed";

/// The row whose name is being typed.
pub(super) struct Rename {
    pub path: String,
    pub input: TextBox,
    before: String,
    /// The server has the new name; the row waits for its answer.
    pub sending: bool,
}

impl Rename {
    pub(super) fn new(entry: &Entry) -> Self {
        let before = entry.name.clone().unwrap_or_default();
        let mut input = TextBox::limited(Limits { characters: Some(MAX_NAME), ..Default::default() });
        input.swap(before.clone());
        Self { path: entry.path.clone(), input, before, sending: false }
    }

    /// The name to send; none when it did not change.
    fn changed(&self) -> Option<String> {
        let name = self.input.text.trim();
        (name != self.before).then(|| name.to_owned())
    }
}

/// The server's list no longer has the checkpoint.
fn gone(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.to_string() == "Checkpoint is not in this history")
}

impl Form {
    /// Puts the renamed `entry` in place of the listed one.
    pub(super) fn renamed(&mut self, entry: Entry) {
        for listed in self.history.iter_mut().flatten().flatten().filter(|listed| listed.path == entry.path) {
            *listed = entry.clone();
        }
        self.rename.take_if(|rename| rename.sending && rename.path == entry.path);
    }
}

impl Desktop {
    /// A right click, or a finger that rested on row `index`.
    pub(super) fn open_checkpoint_menu(&mut self, index: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.checkpoints.busy {
            return;
        }
        let rows = vec![context_menu::action(0, self.label("Rename…"), true)];
        if !context_menu::native(at, rows, window, cx, move |ui, _, cx| ui.rename_checkpoint(index, cx))
            && let Some(form) = &mut self.checkpoints.form
        {
            form.menu = Some((index, at));
        }
        cx.notify();
    }

    /// A finger resting on row `index` of a desktop's touch screen. Phones
    /// send a right click instead.
    pub(super) fn checkpoint_row_hold(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let owner = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, row, window, _| {
                window.on_mouse_event(move |e: &gpui::LongPressEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.phase == gpui::TouchPhase::Started && row.is_hovered(window) {
                        window.prevent_default();
                        cx.stop_propagation();
                        let _ = owner.update(cx, |ui, cx| ui.open_checkpoint_menu(index, e.start_position, window, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn close_checkpoint_menu(&mut self) {
        if let Some(form) = &mut self.checkpoints.form {
            form.menu = None;
        }
    }

    /// The open in-app menu, over the dialog.
    pub(super) fn checkpoint_menu(&self, cx: &mut Context<Self>) -> Option<Div> {
        let (index, at) = self.checkpoints.form.as_ref()?.menu?;
        let items = vec![Some(Item::new(self.label("Rename…"), index))];
        let list = context_menu::popup(self, MENU, at, items, cx, |ui, index, _, cx| {
            ui.close_checkpoint_menu();
            ui.rename_checkpoint(index, cx);
        });
        Some(context_menu::overlay(self, list, Self::close_checkpoint_menu, cx))
    }

    /// The open menu's keys. It takes them all.
    pub(super) fn checkpoint_menu_key(&mut self, key: &str, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            "escape" if !held => self.close_checkpoint_menu(),
            "up" | "down" | "enter" | "right" if !held || matches!(key, "up" | "down") => {
                if let context_menu::NavKey::Activate(activate) = context_menu::navigate(self, MENU, key) {
                    activate(self, window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Edits the name of row `index` in place.
    pub(super) fn rename_checkpoint(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(form) = self.checkpoints.form.as_mut().filter(|_| !self.checkpoints.busy) else { return };
        if let Some(rename) = form.shown_entries().get(index).map(Rename::new) {
            form.rename = Some(rename);
            form.message = None;
        }
        cx.notify();
    }

    /// Escape and Back leave the name as it was; Enter and Tab accept the new
    /// one. No key reaches the lists.
    pub(super) fn checkpoint_rename_key(&mut self, k: &Keystroke, held: bool, cx: &mut Context<Self>) {
        let Some(form) = &mut self.checkpoints.form else { return };
        match k.key.as_str() {
            "escape" | "enter" | "tab" if held => {}
            "escape" => {
                form.rename = None;
                form.message = None;
            }
            "enter" | "tab" => self.accept_checkpoint_name(cx),
            _ => {
                if let Some(rename) = form.rename.as_mut().filter(|rename| !rename.sending) {
                    form.message = None;
                    rename.input.key(k, false, cx);
                }
            }
        }
    }

    /// Sends the typed name. The row keeps the field until the server answers.
    pub(super) fn accept_checkpoint_name(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(form) = &mut self.checkpoints.form else { return };
        let (tag, machine) = (TAGS[form.tag], form.machine().cloned());
        let (Some(machine), Some(rename)) = (machine, form.rename.as_mut().filter(|rename| !rename.sending)) else { return };
        let Some(name) = rename.changed() else {
            form.rename = None;
            form.message = None;
            return;
        };
        rename.sending = true;
        form.message = None;
        let path = rename.path.clone();
        cx.spawn(async move |ui, cx| {
            let request = json!({"type": "checkpoint_rename", "tag": tag, "path": path, "name": name});
            let renamed = machine.request(request, cx).await.and_then(|reply| {
                entries(&json!([reply["entry"]])).and_then(|mut entries| entries.pop()).context("Invalid checkpoint")
            });
            let _ = ui.update(cx, |ui, cx| {
                cx.notify();
                let form = ui.checkpoints.form.as_mut()
                    .filter(|form| form.machine().is_some_and(|shown| shown.descriptor == machine.descriptor));
                match (renamed, form) {
                    (Ok(entry), form) => form.into_iter().for_each(|form| form.renamed(entry.clone())),
                    (Err(error), form) => {
                        eprintln!("Checkpoint rename: {error:#}");
                        let reason = load_failure(&error, FAILED);
                        let waiting = form.and_then(|form| {
                            let rename = form.rename.as_mut().filter(|rename| rename.sending && rename.path == path)?;
                            rename.sending = false;
                            form.message = Some(reason);
                            Some(())
                        });
                        if waiting.is_none() {
                            ui.error_notice(FAILED, reason, cx);
                        } else if gone(&error) {
                            ui.reload_checkpoint_history(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// The field in the row being renamed. Left blank, the row shows its `age`.
    pub(super) fn checkpoint_rename_field(&self, rename: &Rename, age: String, scale: f32, parts: &mut Parts, cx: &mut Context<Self>) -> Stateful<Div> {
        let finger = cfg!(any(target_os = "ios", target_os = "android")) || self.touch.enabled;
        self.checkpoint_text("checkpoint-rename", self.label("Rename"), age, &rename.input, !rename.sending, scale, parts, cx)
            .h(px(if finger { 40. } else { 30. } * scale))
            .when(rename.sending, |field| field.opacity(0.6))
            .on_click(|_, _, cx| cx.stop_propagation())
            // A press anywhere else accepts, as in the Sessions panel. One on
            // the field's own menu does not.
            .on_mouse_down_out(cx.listener(|ui, _, _, cx| {
                let menu = ui.checkpoints.form.as_ref().and_then(|form| form.rename.as_ref()).is_some_and(|rename| rename.input.menu_open());
                if !menu {
                    ui.accept_checkpoint_name(cx);
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, MAX_NAME, Rename};
    use graffitty_workspace_core::checkpoint_preview::Counts;

    fn entry(name: Option<&str>) -> Entry {
        Entry { path: "a".into(), name: name.map(Into::into), saved_at: 0, counts: Counts::default() }
    }

    #[test]
    fn a_rename_starts_selected_and_sends_only_a_change() {
        let mut rename = Rename::new(&entry(Some("Before")));
        assert_eq!(rename.input.selected_text(), "Before");
        assert_eq!(rename.changed(), None);
        rename.input.insert(" After ");
        assert_eq!(rename.changed().as_deref(), Some("After"));
        rename.input.set("  ".into());
        assert_eq!(rename.changed().as_deref(), Some(""), "a blank name removes it");
        assert_eq!(Rename::new(&entry(None)).changed(), None);
    }

    #[test]
    fn a_new_name_stops_at_the_servers_limit() {
        let mut rename = Rename::new(&entry(Some("Before")));
        rename.input.insert(&"가".repeat(MAX_NAME + 5));
        assert_eq!(rename.changed().unwrap().chars().count(), MAX_NAME);
    }
}
