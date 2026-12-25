//! The checkpoint dialog's state: what it lists, what is checked, and the
//! requests that fill it, save and restore.
use super::*;
use super::naming::Rename;
use serde::Deserialize as _;
use crate::text_box::{Limits, TextBox};
use graffitty_workspace_core::{
    checkpoint::{MAX_NAME, validate},
    checkpoint_choice::{Choice, Entry, entries},
    checkpoint_preview::{Counts, Preview},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Save,
    Restore,
}

/// What the arrow keys, Space and typing act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Focus {
    History,
    Sessions,
    Name,
}

/// The history's two lists, in the order they are shown.
pub(super) const TAGS: [&str; 2] = ["manual", "auto"];
pub(super) struct Form {
    pub mode: Mode,
    pub machines: Vec<Machine>,
    pub selected: usize,
    /// The server list is open.
    pub expanded: bool,
    pub history: Option<[Vec<Entry>; 2]>,
    /// The list shown, and the entry chosen in each.
    pub tag: usize,
    pub entry: [usize; 2],
    pub preview: Option<Preview>,
    pub choice: Choice,
    pub name: TextBox,
    pub focus: Focus,
    /// The history row whose name is being edited, and the row with an open
    /// menu and where that is.
    pub rename: Option<Rename>,
    pub menu: Option<(usize, Point<Pixels>)>,
    /// Why there is nothing to show. Retry loads it again.
    pub failure: Option<&'static str>,
    /// Why the last save or restore did not work.
    pub message: Option<&'static str>,
    /// The server group and session an earlier restore of this checkpoint opened.
    pub already: Option<(String, String)>,
}

impl Form {
    pub fn new(mode: Mode, machines: Vec<Machine>) -> Self {
        let mut form = Self {
            mode,
            machines,
            selected: 0,
            expanded: false,
            history: None,
            tag: 0,
            entry: [0; 2],
            preview: None,
            choice: Choice::default(),
            name: TextBox::limited(Limits { characters: Some(MAX_NAME), ..Default::default() }),
            focus: Focus::Sessions,
            rename: None,
            menu: None,
            failure: None,
            message: None,
            already: None,
        };
        form.focus = form.first_focus();
        form
    }

    /// A phone's keyboard stays down until someone taps the name.
    fn first_focus(&self) -> Focus {
        match self.mode {
            Mode::Restore => Focus::History,
            Mode::Save if cfg!(any(target_os = "ios", target_os = "android")) => Focus::Sessions,
            Mode::Save => Focus::Name,
        }
    }

    fn turn(&mut self, mode: Mode) {
        self.mode = mode;
        self.focus = self.first_focus();
        self.forget_history();
    }

    /// The history is another one now.
    fn forget_history(&mut self) {
        self.history = None;
        self.entry = [0; 2];
        self.rename = None;
        self.menu = None;
        self.start_over();
    }

    /// The box the keyboard types into.
    pub fn typing(&self) -> Option<&TextBox> {
        match &self.rename {
            Some(rename) => Some(&rename.input).filter(|_| !rename.sending),
            None => Some(&self.name).filter(|_| self.focus == Focus::Name),
        }
    }

    pub fn typing_mut(&mut self) -> Option<&mut TextBox> {
        match &mut self.rename {
            Some(rename) => Some(&mut rename.input).filter(|_| !rename.sending),
            None => Some(&mut self.name).filter(|_| self.focus == Focus::Name),
        }
    }

    /// Another server or checkpoint: nothing is known of it, and all its
    /// sessions will be checked.
    fn start_over(&mut self) {
        self.choice = Choice::default();
        self.preview = None;
        self.expanded = false;
        self.message = None;
        self.already = None;
    }

    pub fn machine(&self) -> Option<&Machine> {
        self.machines.get(self.selected)
    }

    pub fn shown_entries(&self) -> &[Entry] {
        self.history.as_ref().map_or(&[], |history| &history[self.tag])
    }

    pub fn shown_entry(&self) -> Option<&Entry> {
        self.shown_entries().get(self.entry[self.tag])
    }

    pub fn counts(&self) -> Counts {
        self.preview.as_ref().map(|preview| self.choice.counts(preview)).unwrap_or_default()
    }

    pub fn ready(&self) -> bool {
        self.preview.is_some() && !self.choice.is_empty() && self.already.is_none()
    }

    /// The name to save, or none when it is blank.
    fn saved_name(&self) -> Option<String> {
        Some(self.name.text.trim().to_owned()).filter(|name| !name.is_empty())
    }

    /// Tab's stops, in order.
    fn stops(&self) -> [Focus; 2] {
        match self.mode {
            Mode::Save => [Focus::Name, Focus::Sessions],
            Mode::Restore => [Focus::History, Focus::Sessions],
        }
    }

    pub fn next_focus(&mut self) {
        let [first, second] = self.stops();
        self.focus = if self.focus == first { second } else { first };
    }

    fn show_history(&mut self, history: [Vec<Entry>; 2]) {
        // Automatic saves are shown first only when there is nothing else.
        if history[self.tag].is_empty() && !history[1 - self.tag].is_empty() {
            self.tag = 1 - self.tag;
        }
        self.history = Some(history);
    }

    fn save_request(&self, shown: Vec<Value>) -> Value {
        let mut request = json!({"type": "checkpoint_save", "shown": shown});
        if let Some(name) = self.saved_name() {
            request["name"] = json!(name);
        }
        if let Some(sessions) = self.choice.request() {
            request["sessions"] = json!(sessions);
        }
        request
    }
}

/// Reads a server's preview. An older server answers with counts alone.
fn read_preview(reply: &Value) -> Result<Preview, &'static str> {
    match &reply["preview"] {
        Value::Null => Err("Could not load the preview"),
        preview => Preview::deserialize(preview).map_err(|_| OUTDATED_SERVER),
    }
}

fn read_history(manual: &Value, auto: &Value) -> Result<[Vec<Entry>; 2]> {
    let list = |value| entries(value).context("Invalid checkpoint list");
    Ok([list(manual)?, list(auto)?])
}

/// The chosen server's history. This computer's own needs no running server.
async fn load_history(machine: &Machine, cx: &mut gpui::AsyncApp) -> Result<[Vec<Entry>; 2]> {
    if machine.local {
        let descriptor = machine.descriptor.clone();
        return cx
            .background_spawn(async move {
                let list = |tag| cli(&descriptor, &["checkpoint", "list", "--tag", tag]);
                read_history(&list(TAGS[0])?, &list(TAGS[1])?)
            })
            .await;
    }
    let info = machine.request(json!({"type": "checkpoint_info", "history_only": true}), cx).await?;
    read_history(&info[TAGS[0]], &info[TAGS[1]])
}

async fn load_entry(machine: &Machine, tag: &'static str, path: String, cx: &mut gpui::AsyncApp) -> Result<Preview, &'static str> {
    const FAILED: &str = "Could not load the preview";
    let failed = |error: anyhow::Error| {
        eprintln!("Checkpoint preview: {error:#}");
        if outdated_server(&error) { OUTDATED_SERVER } else { FAILED }
    };
    if machine.local {
        return cx
            .background_spawn(async move {
                let document: Value = serde_json::from_slice(&std::fs::read(path)?)?;
                validate(&document).map_err(|error| anyhow::anyhow!("{error}"))?;
                Ok(Preview::from_document(&document))
            })
            .await
            .map_err(failed);
    }
    let reply = machine.request(json!({"type": "checkpoint_preview", "tag": tag, "path": path}), cx).await.map_err(failed)?;
    read_preview(&reply)
}

/// The server no longer has a session the preview showed.
fn sessions_changed(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.to_string().starts_with("Unknown session"))
}

impl Desktop {
    /// Opens the dialog on Save, or brings the open one to the front as it is.
    pub(crate) fn open_checkpoints(&mut self, cx: &mut Context<Self>) {
        if self.checkpoints.form.is_some() {
            self.checkpoints.raise = true;
            cx.notify();
            return;
        }
        let mut machines = Machine::all(Some(self), cx);
        for machine in machines.iter_mut().filter(|machine| machine.local) {
            machine.label = self.label("This Computer");
        }
        self.checkpoints.drag = Default::default();
        self.checkpoints.sidebar = sidebar::Sidebar::load(cx);
        self.checkpoints.form = Some(Form::new(Mode::Save, machines));
        self.load_checkpoints(cx);
    }

    pub(super) fn close_checkpoints(&mut self, cx: &mut Context<Self>) {
        self.checkpoints.generation += 1;
        self.checkpoints.form = None;
        self.checkpoints.preview = Default::default();
        self.checkpoints.window = None;
        cx.notify();
    }

    pub(super) fn turn_checkpoints(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.checkpoints.busy {
            return;
        }
        if let Some(form) = self.checkpoints.form.as_mut().filter(|form| form.mode != mode) {
            form.turn(mode);
            self.load_checkpoints(cx);
        }
    }

    pub(super) fn select_checkpoint_machine(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.checkpoints.busy {
            return;
        }
        let Some(form) = self.checkpoints.form.as_mut().filter(|form| index < form.machines.len()) else { return };
        form.expanded = false;
        if form.selected != index {
            form.selected = index;
            form.forget_history();
            self.load_checkpoints(cx);
        }
        cx.notify();
    }

    pub(super) fn select_checkpoint_tag(&mut self, tag: usize, cx: &mut Context<Self>) {
        if self.checkpoints.busy {
            return;
        }
        let Some(form) = self.checkpoints.form.as_mut().filter(|form| form.tag != tag && form.history.is_some()) else { return };
        form.tag = tag;
        form.rename = None;
        form.menu = None;
        form.focus = Focus::History;
        form.start_over();
        self.load_checkpoints(cx);
    }

    pub(super) fn select_checkpoint_entry(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.checkpoints.busy {
            return;
        }
        let Some(form) = self.checkpoints.form.as_mut().filter(|form| index < form.shown_entries().len()) else { return };
        form.focus = Focus::History;
        if std::mem::replace(&mut form.entry[form.tag], index) != index {
            form.start_over();
            self.load_checkpoints(cx);
        }
        self.lists.get("checkpoint-history", false).handle().scroll_to_item(index);
        cx.notify();
    }

    /// Shows a session of the preview, by its place in the list.
    pub(super) fn show_checkpoint_session(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(form) = self.checkpoints.form.as_mut() else { return };
        let Some(session) = form.preview.as_ref().and_then(|preview| preview.sessions.get(index)) else { return };
        self.checkpoints.preview.show_session(&session.id);
        form.focus = Focus::Sessions;
        self.lists.get("checkpoint-sessions", false).handle().scroll_to_item(index);
        cx.notify();
    }

    pub(super) fn toggle_checkpoint_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.checkpoints.busy && let Some(form) = self.checkpoints.form.as_mut() {
            form.choice.toggle(id);
            form.message = None;
        }
        cx.notify();
    }

    pub(super) fn toggle_checkpoint_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.checkpoints.busy && let Some(form) = self.checkpoints.form.as_mut() {
            form.choice.toggle_all();
            form.message = None;
        }
        cx.notify();
    }

    /// Lists the history again, after the server refused an entry of it.
    pub(super) fn reload_checkpoint_history(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.checkpoints.form else { return };
        let message = form.message;
        form.forget_history();
        form.message = message;
        self.load_checkpoints(cx);
    }

    /// Fills the dialog for its mode, server and checkpoint. A reply for an
    /// earlier choice is dropped.
    fn load_checkpoints(&mut self, cx: &mut Context<Self>) {
        self.checkpoints.generation += 1;
        let generation = self.checkpoints.generation;
        cx.notify();
        let Some(form) = self.checkpoints.form.as_mut() else { return };
        form.failure = None;
        let Some(machine) = form.machine().cloned() else {
            form.failure = Some("Session connection closed");
            return;
        };
        let (mode, listed, server) = (form.mode, form.history.is_some(), machine.descriptor.clone());
        cx.spawn(async move |ui, cx| {
            let loaded: Result<Option<Preview>, &'static str> = async {
                if mode == Mode::Save {
                    let info = machine.request(json!({"type": "checkpoint_info"}), cx).await.map_err(|error| {
                        eprintln!("Checkpoint preview: {error:#}");
                        load_failure(&error, "Could not load the preview")
                    })?;
                    return read_preview(&info).map(Some);
                }
                if !listed {
                    let history = load_history(&machine, cx).await.map_err(|error| {
                        eprintln!("Checkpoint history: {error:#}");
                        load_failure(&error, "History unavailable")
                    })?;
                    let _ = ui.update(cx, |ui, cx| {
                        if let Some(form) = ui.checkpoint_form(generation) {
                            form.show_history(history);
                            cx.notify();
                        }
                    });
                }
                let chosen = ui.update(cx, |ui, _| {
                    let form = ui.checkpoint_form(generation)?;
                    Some((TAGS[form.tag], form.shown_entry()?.path.clone()))
                });
                let Some((tag, path)) = chosen.ok().flatten() else { return Ok(None) };
                load_entry(&machine, tag, path, cx).await.map(Some)
            }
            .await;
            let _ = ui.update(cx, |ui, cx| {
                let Some(form) = ui.checkpoint_form(generation) else { return };
                match loaded {
                    Ok(preview) => {
                        if let Some(preview) = &preview {
                            form.choice.list(preview);
                        }
                        form.preview = preview.clone();
                        // A save starts at the session this window shows.
                        let here = mode == Mode::Save && ui.checkpoints.preview.session().is_none() && ui.connection.descriptor == server;
                        ui.checkpoints.preview.set(preview.unwrap_or_default());
                        if here {
                            ui.checkpoints.preview.show_session(&ui.workspace);
                        }
                    }
                    Err(failure) => form.failure = Some(failure),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The open dialog, while it still shows what `generation` asked for.
    fn checkpoint_form(&mut self, generation: u64) -> Option<&mut Form> {
        self.checkpoints.form.as_mut().filter(|_| self.checkpoints.generation == generation)
    }

    /// The dialog's main button: Retry, Save, Restore or Open the existing session.
    pub(super) fn submit_checkpoints(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.checkpoints.form.as_ref().filter(|_| !self.checkpoints.busy) else { return };
        if form.failure.is_some() {
            return self.load_checkpoints(cx);
        }
        if form.already.is_some() {
            return self.open_restored_copy(cx);
        }
        if form.ready() {
            match form.mode {
                Mode::Save => self.save_checkpoint(cx),
                Mode::Restore => self.restore_checkpoint(true, cx),
            }
        }
    }

    /// Marks the dialog busy, unless another checkpoint action runs.
    fn begin_checkpoint(&mut self, cx: &mut Context<Self>) -> bool {
        let begun = try_begin();
        self.checkpoints.busy |= begun;
        if let Some(form) = self.checkpoints.form.as_mut() {
            form.expanded = false;
            form.already = None;
            form.message = (!begun).then_some("Checkpoint action already in progress");
        }
        cx.notify();
        begun
    }

    /// Says why an action failed: in the dialog that asked for it, else in a
    /// notification.
    fn checkpoint_failed(&mut self, generation: u64, title: &'static str, reason: &'static str, cx: &mut Context<Self>) {
        match self.checkpoint_form(generation) {
            Some(form) => form.message = Some(reason),
            None => self.error_notice(title, reason, cx),
        }
    }

    fn save_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some(machine) = self.checkpoints.form.as_ref().and_then(|form| form.machine().cloned()) else { return };
        if !self.begin_checkpoint(cx) {
            return;
        }
        let generation = self.checkpoints.generation;
        cx.spawn(async move |ui, cx| {
            // The chosen server captures and writes the checkpoint; this
            // client only says how its windows were shown.
            let shown = cx.update(|cx| shown_windows(&machine.descriptor, cx));
            let request = ui.update(cx, |ui, _| ui.checkpoints.form.as_ref().map(|form| form.save_request(shown)));
            let result = match request.ok().flatten() {
                Some(request) => machine.request(request, cx).await.and_then(|reply| {
                    reply["receipt"]["path"].as_str().map(str::to_owned).context("Missing checkpoint receipt")
                }),
                None => Err(RestoreCancelled.into()),
            };
            finish();
            let _ = ui.update(cx, |ui, cx| {
                ui.checkpoints.busy = false;
                cx.notify();
                match result {
                    Ok(path) => {
                        let server = if machine.hostname.is_empty() || machine.label == machine.hostname {
                            machine.label
                        } else {
                            format!("{} ({})", machine.label, machine.hostname)
                        };
                        if ui.checkpoint_form(generation).is_some() {
                            ui.close_checkpoints(cx);
                        }
                        let id = cx.default_global::<notifications::History>().post("Checkpoint saved", format!("{server}\n{path}"));
                        ui.deliver_notice(id, cx);
                    }
                    Err(error) if is_cancelled(&error) => {}
                    Err(error) => {
                        eprintln!("Checkpoint save: {error:#}");
                        if sessions_changed(&error) && ui.checkpoint_form(generation).is_some() {
                            ui.load_checkpoints(cx);
                            let form = ui.checkpoints.form.as_mut().expect("checked above");
                            form.message = Some("The sessions changed. Check them and try again.");
                        } else {
                            ui.checkpoint_failed(generation, "Checkpoint save failed", load_failure(&error, "Checkpoint save failed"), cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Restores the checked sessions and keeps what this window shows. `ask`
    /// first when sessions of the same checkpoint are still open.
    pub(super) fn restore_checkpoint(&mut self, ask: bool, cx: &mut Context<Self>) {
        let Some(form) = self.checkpoints.form.as_ref() else { return };
        let (Some(machine), Some(entry)) = (form.machine().cloned(), form.shown_entry()) else { return };
        let positions = form.preview.iter().flat_map(|preview| &preview.sessions).enumerate();
        let record = Record {
            tag: TAGS[form.tag],
            path: entry.path.clone(),
            windows: positions.filter(|(_, session)| form.choice.has(&session.id)).map(|(at, _)| at as u64).collect(),
            sessions: form.choice.request(),
        };
        if !self.begin_checkpoint(cx) {
            return;
        }
        let generation = self.checkpoints.generation;
        cx.spawn(async move |ui, cx| {
            let group = ui.read_with(cx, |ui, cx| ui.checkpoint_group(&machine, cx)).ok().flatten();
            let already = if ask { open_copy(&ui, &machine, &record, cx).await } else { None };
            if let (Some(group), Some(session)) = (&group, already) {
                finish();
                let _ = ui.update(cx, |ui, cx| {
                    ui.checkpoints.busy = false;
                    if let Some(form) = ui.checkpoint_form(generation) {
                        form.already = Some((group.clone(), session));
                    }
                    cx.notify();
                });
                return;
            }
            let server = machine.descriptor.clone();
            let result = run_restore(machine, record, cx).await;
            finish();
            let _ = ui.update(cx, |ui, cx| {
                ui.checkpoints.busy = false;
                cx.notify();
                match result {
                    Ok(receipt) => {
                        if ui.checkpoint_form(generation).is_some() {
                            ui.close_checkpoints(cx);
                        }
                        if let Some(group) = &group {
                            ui.restored_notice(group, &receipt["sessions"], cx);
                        }
                    }
                    // The user's Cancel before anything was imported is no failure.
                    Err(error) if is_cancelled(&error) => {}
                    Err(error) => {
                        eprintln!("Checkpoint restore: {error:#}");
                        let listed = Machine::all(Some(ui), cx).iter().any(|m| m.descriptor == server);
                        let connected = still_connected(ui.messages.server_lost(), &ui.connection.descriptor, &server, listed);
                        ui.checkpoint_failed(generation, "Checkpoint restore failed", restore_failure(&error, connected), cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Shows the session an earlier restore of this checkpoint opened.
    pub(super) fn open_restored_copy(&mut self, cx: &mut Context<Self>) {
        if let Some((server, session)) = self.checkpoints.form.as_mut().and_then(|form| form.already.take()) {
            self.close_checkpoints(cx);
            self.open_session_here(server, session, cx);
        }
    }

    pub(crate) fn checkpoint_key(&mut self, k: &Keystroke, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Android's Back is Escape here.
        let back = Keystroke { key: "escape".into(), ..Default::default() };
        let k = if k.key == gpui::MOBILE_BACK_KEY { &back } else { k };
        let busy = self.checkpoints.busy;
        if self.checkpoints.form.as_ref().is_some_and(|form| form.menu.is_some()) {
            return self.checkpoint_menu_key(&k.key, held, window, cx);
        }
        if self.checkpoints.name_box().is_some_and(|name| name.close_menu()) {
            return cx.notify();
        }
        let Some(form) = self.checkpoints.form.as_mut() else { return };
        cx.notify();
        if form.rename.is_some() {
            return self.checkpoint_rename_key(k, held, cx);
        }
        let plain = !k.modifiers.control && !k.modifiers.platform && !k.modifiers.alt;
        match k.key.as_str() {
            "escape" | "enter" if held => {}
            "escape" if form.expanded => form.expanded = false,
            "escape" if form.already.is_some() => form.already = None,
            "escape" => self.close_checkpoints(cx),
            "enter" if form.expanded => form.expanded = false,
            "enter" => self.submit_checkpoints(cx),
            _ if busy => {}
            "up" | "down" if form.expanded => {
                let next = step(form.selected, form.machines.len(), k.key == "down");
                self.select_checkpoint_machine(next, cx);
                if let Some(form) = self.checkpoints.form.as_mut() {
                    form.expanded = true;
                }
            }
            "tab" => form.next_focus(),
            "f2" if plain && !held && form.mode == Mode::Restore => {
                let index = form.entry[form.tag];
                self.rename_checkpoint(index, cx);
            }
            "up" | "down" if plain => {
                let down = k.key == "down";
                if form.focus == Focus::History {
                    let next = step(form.entry[form.tag], form.shown_entries().len(), down);
                    self.select_checkpoint_entry(next, cx);
                } else {
                    // The first press from the name goes to the list.
                    let enters = std::mem::replace(&mut form.focus, Focus::Sessions) == Focus::Name;
                    let shown = self.checkpoints.preview.session().map(|session| session.id.clone());
                    let sessions = form.preview.as_ref().map_or(&[][..], |preview| &preview.sessions);
                    let at = sessions.iter().position(|session| Some(&session.id) == shown.as_ref()).unwrap_or(0);
                    let next = if enters { at } else { step(at, sessions.len(), down) };
                    self.show_checkpoint_session(next, cx);
                }
            }
            "left" | "right" if plain && form.focus == Focus::History => self.select_checkpoint_tag(usize::from(k.key == "right"), cx),
            "space" if plain && form.focus == Focus::Sessions => {
                if !held && let Some(id) = self.checkpoints.preview.session().map(|session| session.id.clone()) {
                    self.toggle_checkpoint_session(&id, cx);
                }
            }
            _ if form.focus == Focus::Name => {
                form.name.key(k, false, cx);
            }
            _ => {}
        }
    }
}

/// The row after or before `at`, around the ends.
fn step(at: usize, count: usize, down: bool) -> usize {
    if count == 0 { 0 } else { (at + if down { 1 } else { count - 1 }) % count }
}

/// Why a request failed, or `otherwise`.
pub(super) fn load_failure(error: &anyhow::Error, otherwise: &'static str) -> &'static str {
    const CLOSED: &str = "Session connection closed";
    if outdated_server(error) {
        OUTDATED_SERVER
    } else if error.chain().any(|cause| cause.to_string() == CLOSED) {
        CLOSED
    } else {
        otherwise
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings in `gpui::test`.
    use super::{Counts, Entry, Focus, Form, MAX_NAME, Machine, Mode, OUTDATED_SERVER, Preview, Rename, json, read_preview, sessions_changed, step};
    use graffitty_workspace_core::checkpoint_preview::{Session, Tab};

    fn machine(name: &str) -> Machine {
        Machine { label: name.into(), hostname: name.into(), descriptor: name.into(), local: name == "local", handle: None }
    }

    fn form(mode: Mode) -> Form {
        Form::new(mode, vec![machine("local"), machine("remote")])
    }

    fn preview(ids: &[&str]) -> Preview {
        let session = |id: &&str| Session { id: (*id).into(), tabs: vec![Tab::default()], ..Default::default() };
        Preview { name: None, sessions: ids.iter().map(session).collect() }
    }

    fn entry(path: &str) -> Entry {
        Entry { path: path.into(), name: None, saved_at: 0, counts: Counts::default() }
    }

    #[test]
    fn a_save_sends_a_name_and_sessions_only_when_someone_chose_them() {
        let mut form = form(Mode::Save);
        assert!(!form.ready(), "nothing is loaded");
        let shown = preview(&["$1", "$2"]);
        form.choice.list(&shown);
        form.preview = Some(shown);
        form.name.insert("  ");
        assert!(form.ready());
        assert_eq!(form.save_request(vec![]), json!({"type": "checkpoint_save", "shown": []}));
        form.name.insert("Before the move ");
        form.choice.toggle("$1");
        assert_eq!(
            form.save_request(vec![]),
            json!({"type": "checkpoint_save", "shown": [], "name": "Before the move", "sessions": ["$2"]})
        );
        form.choice.toggle("$2");
        assert!(!form.ready(), "no session is checked");
    }

    #[test]
    fn a_name_stops_at_the_servers_limit() {
        let mut form = form(Mode::Save);
        form.name.insert(&"가".repeat(MAX_NAME + 5));
        assert_eq!(form.saved_name().unwrap().chars().count(), MAX_NAME);
    }

    #[test]
    fn automatic_saves_show_first_only_without_manual_ones() {
        let mut shown = form(Mode::Restore);
        shown.show_history([vec![], vec![entry("auto")]]);
        assert_eq!((shown.tag, shown.shown_entry().unwrap().path.as_str()), (1, "auto"));
        let mut shown = form(Mode::Restore);
        shown.show_history([vec![entry("manual")], vec![entry("auto")]]);
        assert_eq!(shown.shown_entry().unwrap().path, "manual");
        let mut shown = form(Mode::Restore);
        shown.show_history([vec![], vec![]]);
        assert!(shown.shown_entry().is_none() && !shown.ready());
    }

    #[test]
    fn turning_the_dialog_forgets_the_other_modes_sessions_but_keeps_the_name() {
        let mut form = form(Mode::Save);
        form.name.insert("Kept");
        form.choice.list(&preview(&["$1"]));
        form.preview = Some(preview(&["$1"]));
        form.turn(Mode::Restore);
        assert!(form.preview.is_none() && form.choice.is_empty() && form.focus == Focus::History);
        form.turn(Mode::Save);
        assert_eq!(form.saved_name().as_deref(), Some("Kept"));
    }

    #[test]
    fn a_renamed_row_has_the_keyboard_until_the_list_changes() {
        let mut form = form(Mode::Restore);
        form.show_history([vec![entry("a"), entry("b")], vec![entry("c")]]);
        form.choice.list(&preview(&["$1", "$2"]));
        form.choice.toggle("$1");
        assert!(form.typing().is_none());
        form.rename = Some(Rename::new(&form.shown_entries()[1]));
        form.typing_mut().unwrap().insert("New");
        form.rename.as_mut().unwrap().sending = true;
        assert!(form.typing().is_none(), "the sent name stays as it is");
        form.renamed(Entry { name: Some("New".into()), ..entry("b") });
        assert!(form.rename.is_none());
        assert_eq!(form.shown_entries()[1].name.as_deref(), Some("New"));
        assert_eq!((form.entry, form.choice.request()), ([0; 2], Some(vec!["$2".into()])), "nothing else changed");
        form.rename = Some(Rename::new(&form.shown_entries()[0]));
        form.turn(Mode::Save);
        assert!(form.rename.is_none());
    }

    #[test]
    fn a_late_answer_leaves_the_next_edit_alone() {
        let mut form = form(Mode::Restore);
        form.show_history([vec![entry("a"), entry("b")], vec![]]);
        form.rename = Some(Rename::new(&form.shown_entries()[1]));
        form.renamed(Entry { name: Some("New".into()), ..entry("a") });
        assert_eq!(form.shown_entries()[0].name.as_deref(), Some("New"));
        assert!(form.rename.is_some());
    }

    #[test]
    fn tab_moves_between_a_modes_two_stops_and_rows_wrap() {
        for (mode, first) in [(Mode::Save, Focus::Name), (Mode::Restore, Focus::History)] {
            let mut form = form(mode);
            form.focus = first;
            form.next_focus();
            assert_eq!(form.focus, Focus::Sessions);
            form.next_focus();
            assert_eq!(form.focus, first);
        }
        assert_eq!([step(0, 3, false), step(2, 3, true), step(0, 0, true)], [2, 0, 0]);
    }

    #[test]
    fn an_older_servers_counts_ask_for_an_update() {
        assert_eq!(read_preview(&json!({"preview": {"windows": 1, "tabs": 2, "panes": 3, "agents": 0}})), Err(OUTDATED_SERVER));
        assert_eq!(read_preview(&json!({"preview": null})), Err("Could not load the preview"));
        assert_eq!(read_preview(&json!({"preview": Preview::default()})), Ok(Preview::default()));
    }

    #[test]
    fn a_closed_session_reloads_the_preview() {
        assert!(sessions_changed(&anyhow::anyhow!("Unknown session: $7").context("Checkpoint save")));
        assert!(!sessions_changed(&anyhow::anyhow!("No terminal layout to save")));
    }
}
