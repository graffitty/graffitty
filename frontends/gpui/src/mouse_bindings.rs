use crate::elastic::Elastic;
use super::*;
pub(super) use graffitty_client_config::config::MouseBinding;
use graffitty_client_config::config::TerminalSection;

pub const SHIFT: u32 = 1 << 25;
pub const ALT: u32 = 1 << 26;
pub const META: u32 = 1 << 27;
pub const CTRL: u32 = 1 << 28;
const BUTTONS: [&str; 9] = [
    "Left",
    "Right",
    "Middle",
    "Wheel Up",
    "Wheel Down",
    "Wheel Left",
    "Wheel Right",
    "Back",
    "Forward",
];

pub(super) fn initial(config: Option<&TerminalSection>) -> Vec<MouseBinding> {
    if let Some(rows) = config.and_then(|t| t.mouse_bindings.as_ref()) {
        return rows.clone();
    }
    [
        (1, 0, "select"),
        (1, ALT, "select"),
        (1, CTRL, "open_link"),
        (1, META, "open_link"),
        (3, 0, "paste_primary"),
        (4, 0, "scroll_up"),
        (5, 0, "scroll_down"),
    ]
    .into_iter()
    .map(|(button, modifiers, action)| MouseBinding {
        button,
        modifiers,
        action: action.into(),
    })
    .collect()
}

pub fn lookup(rows: &[MouseBinding], button: u32, mask: u32, bypass: u32) -> Option<&str> {
    let find = |m| rows.iter().find(|b| b.button == button && b.modifiers == m);
    find(mask)
        .or_else(|| {
            if bypass != 0 && mask & bypass == bypass {
                find(mask & !bypass)
            } else {
                None
            }
        })
        .map(|b| b.action.as_str())
}

/// TerminalInputSettings.modifiers_text: "Ctrl+Shift+Alt+Meta" order.
pub(super) fn modifiers_text(mask: u32) -> String {
    [(CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt"), (META, "Meta")]
        .into_iter()
        .filter(|(bit, _)| mask & bit != 0)
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join("+")
}

/// TerminalInputSettings.parse_modifiers: names joined with +, case
/// insensitive, each at most once; empty is none. `None` when invalid.
pub(super) fn parse_modifiers(text: &str) -> Option<u32> {
    if text.trim().is_empty() {
        return Some(0);
    }
    let mut mask = 0;
    for part in text.split('+') {
        let bit = match part.trim().to_lowercase().as_str() {
            "ctrl" => CTRL,
            "shift" => SHIFT,
            "alt" => ALT,
            "meta" => META,
            _ => return None,
        };
        if mask & bit != 0 {
            return None;
        }
        mask |= bit;
    }
    Some(mask)
}

/// The Input Settings text field being edited; the editor's text holds it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Slot {
    Speed,
    Modifiers(usize),
    Action(usize),
}

/// One mouse binding row: an OptionButton and two LineEdits.
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub button: u32,
    pub modifiers: String,
    pub action: String,
}

pub(super) struct Draft {
    pub rows: Vec<Row>,
    /// The row whose button list is open.
    picker: Option<usize>,
    pub active: Slot,
    /// The scroll speed text while another field is edited.
    pub speed: String,
}

impl Draft {
    pub fn new(rows: Vec<MouseBinding>) -> Self {
        let rows = rows
            .into_iter()
            .map(|b| Row { button: b.button, modifiers: modifiers_text(b.modifiers), action: b.action })
            .collect();
        Self { rows, picker: None, active: Slot::Speed, speed: String::new() }
    }

    /// The stored text of an inactive slot.
    fn text(&self, slot: Slot) -> &str {
        match slot {
            Slot::Speed => &self.speed,
            Slot::Modifiers(i) => &self.rows[i].modifiers,
            Slot::Action(i) => &self.rows[i].action,
        }
    }

    fn text_mut(&mut self, slot: Slot) -> &mut String {
        match slot {
            Slot::Speed => &mut self.speed,
            Slot::Modifiers(i) => &mut self.rows[i].modifiers,
            Slot::Action(i) => &mut self.rows[i].action,
        }
    }

    /// Exchanges the edited field only if the clicked row still exists.
    fn switch(&mut self, text: &mut String, next: Slot) -> bool {
        if self.active == next || matches!(next, Slot::Modifiers(i) | Slot::Action(i) if i >= self.rows.len()) {
            return false;
        }
        *self.text_mut(self.active) = std::mem::take(text);
        self.active = next;
        *text = std::mem::take(self.text_mut(next));
        true
    }

    /// Removes row `index`. When it held the edited field, the speed field
    /// is edited instead and its text returned.
    fn remove(&mut self, index: usize, text: &mut String) {
        if index >= self.rows.len() { return; }
        if matches!(self.active, Slot::Modifiers(i) | Slot::Action(i) if i == index) {
            self.active = Slot::Speed;
            *text = std::mem::take(&mut self.speed);
        }
        self.active = match self.active {
            Slot::Modifiers(i) if i > index => Slot::Modifiers(i - 1),
            Slot::Action(i) if i > index => Slot::Action(i - 1),
            slot => slot,
        };
        self.rows.remove(index);
        self.picker = None;
    }

    /// TerminalInputSettings.apply_changes: the speed and bindings, or the
    /// first error.
    pub fn parse(
        &self,
        text: &str,
        key_tables: Option<&std::collections::BTreeMap<String, graffitty_client_config::config::KeyTable>>,
    ) -> Result<(f64, Vec<MouseBinding>), &'static str> {
        let value = |slot: Slot| if slot == self.active { text } else { self.text(slot) };
        let speed = value(Slot::Speed).trim().parse::<f64>().ok()
            .filter(|v| (0.0..=100.0).contains(v))
            .ok_or("Scroll speed must be a number between 0 and 100.")?;
        let mut rows = vec![];
        let mut seen = std::collections::HashSet::new();
        for (i, row) in self.rows.iter().enumerate() {
            let modifiers = parse_modifiers(value(Slot::Modifiers(i)))
                .ok_or("Mouse modifiers must use Ctrl, Shift, Alt or Meta.")?;
            if !seen.insert((row.button, modifiers)) {
                return Err("Duplicate mouse binding");
            }
            let action = value(Slot::Action(i));
            if !valid_action(action, key_tables) {
                return Err(invalid_action(action));
            }
            rows.push(MouseBinding { button: row.button, modifiers, action: action.to_owned() });
        }
        Ok((speed, rows))
    }
}

/// terminal_config.gd's mouse actions: the pointer's own, the terminal
/// ACTIONS, `send_text:`, and `activate_key_table:<name>` for configured
/// key tables.
fn valid_action(
    action: &str,
    key_tables: Option<&std::collections::BTreeMap<String, graffitty_client_config::config::KeyTable>>,
) -> bool {
    const ACTIONS: [&str; 22] = [
        "select", "open_link", "paste_primary", "scroll_up", "scroll_down",
        "search", "quick_select", "copy_mode", "copy_last_output", "copy", "paste",
        "previous_prompt", "next_prompt", "scroll_page_up", "scroll_page_down", "scroll_top",
        "scroll_bottom", "increase_font_size", "decrease_font_size", "reset_font_size", "ignore",
        "pop_key_table",
    ];
    ACTIONS.contains(&action)
        || action.starts_with("send_text:")
        || action
            .strip_prefix("activate_key_table:")
            .is_some_and(|name| !name.is_empty() && key_tables.is_some_and(|tables| tables.contains_key(name)))
}

/// "Invalid mouse action: X", kept once per action for the dialog's
/// `&'static str` status line.
fn invalid_action(action: &str) -> &'static str {
    static SEEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let message = format!("Invalid mouse action: {action}");
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = seen.iter().find(|known| **known == message) {
        return known;
    }
    let leaked: &'static str = Box::leak(message.into_boxed_str());
    seen.push(leaked);
    leaked
}

impl Desktop {
    fn binding_button(
        &self,
        id: String,
        label: String,
        active: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(SharedString::from(id.clone()))
            .relative()
            .when(cx.has_global::<smoke::mouse_binding::Probe>(), |d| {
                d.child(smoke::mouse_binding::control_bounds(id))
            })
            .cursor_pointer()
            .rounded_sm()
            .px(px(5.))
            .py(px(3.))
            .bg(if active { rgb(0x485f84) } else { rgb(0x20242c) })
            .child(label)
    }

    fn binding_control(
        &self,
        id: String,
        label: String,
        active: bool,
        change: impl Fn(&mut Draft) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.binding_button(id, label, active, cx)
            .on_click(cx.listener(move |ui, _, _, cx| {
                if let Some(editor) = ui.editor.as_mut() {
                    if let Some(draft) = editor.bindings.as_mut() {
                        let before = draft.rows.len();
                        change(draft);
                        if draft.rows.len() > before {
                            ui.lists.get("binding-rows", false).handle().scroll_to_bottom();
                        }
                    }
                    editor.message = None;
                }
                cx.notify();
            }))
    }

    /// Edits `next` in the Input Settings dialog.
    pub(super) fn switch_binding_field(&mut self, next: Slot) {
        if let Some(editor) = self.editor.as_mut()
            && let Some(draft) = editor.bindings.as_mut()
            && draft.switch(&mut editor.text, next)
        {
            editor.anchor = 0;
            editor.caret = editor.text.len();
            self.composition = Default::default();
        }
    }

    /// A LineEdit that is not being edited: its text, or its placeholder.
    pub(super) fn inactive_field(&self, id: String, text: &str, hint: &str, slot: Slot, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(SharedString::from(id.clone()))
            .relative()
            .when(cx.has_global::<smoke::mouse_binding::Probe>(), |d| d.child(smoke::mouse_binding::control_bounds(id)))
            .cursor_text()
            .overflow_hidden()
            .p(px(5.))
            .min_h(px(28.))
            .bg(rgb(0x20242c))
            .map(|d| if text.is_empty() {
                d.child(div().text_color(rgb(0x7f8794)).child(self.label(hint)))
            } else {
                d.child(text.to_owned())
            })
            .on_click(cx.listener(move |ui, _, _, cx| {
                ui.switch_binding_field(slot);
                cx.notify();
            }))
    }

    /// TerminalInputSettings' rows: button choice, Modifiers and Action
    /// fields, Remove. `active` is the edited field when it is in a row.
    pub fn binding_rows(&self, draft: &Draft, mut active: Option<AnyElement>, cx: &mut Context<Self>) -> Div {
        let mut list = div()
            .id("binding-rows")
            .max_h(px(245.))
            .overflow_y_scroll()
            .elastic_y(&self.lists.get("binding-rows", false))
            .flex()
            .flex_col()
            .gap(px(4.));
        let mut options = None;
        for (i, b) in draft.rows.iter().enumerate() {
            let button = BUTTONS.get(b.button.wrapping_sub(1) as usize).copied().unwrap_or("?");
            let mut row = div().flex().items_center().gap(px(3.)).child(self.binding_control(
                format!("button-{i}"),
                self.label(button),
                false,
                move |d| d.picker = if d.picker == Some(i) { None } else { Some(i) },
                cx,
            ));
            for (slot, id, hint) in [
                (Slot::Modifiers(i), format!("modifiers-{i}"), "Modifiers"),
                (Slot::Action(i), format!("action-{i}"), "Action"),
            ] {
                let field = if draft.active == slot {
                    div().flex_1().min_w(px(110.)).children(active.take()).into_any_element()
                } else {
                    self.inactive_field(id, draft.text(slot), hint, slot, cx).flex_1().min_w(px(110.)).into_any_element()
                };
                row = row.child(field);
            }
            row = row.child(
                self.binding_button(format!("remove-{i}"), self.label("Remove"), false, cx)
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        if let Some(editor) = ui.editor.as_mut()
                            && let Some(draft) = editor.bindings.as_mut()
                        {
                            draft.remove(i, &mut editor.text);
                            editor.anchor = 0;
                            editor.caret = editor.text.len();
                            editor.message = None;
                            ui.composition = Default::default();
                        }
                        cx.notify();
                    })),
            );
            list = list.child(row);
            if draft.picker == Some(i) {
                let mut choices = div().flex().flex_wrap().gap(px(3.));
                for (k, title) in BUTTONS.iter().enumerate() {
                    choices = choices.child(self.binding_control(
                        format!("choose-button-{k}"),
                        self.label(title),
                        b.button as usize == k + 1,
                        move |d| {
                            if let Some(row) = d.rows.get_mut(i) { row.button = k as u32 + 1; }
                            d.picker = None;
                        },
                        cx,
                    ));
                }
                options = Some(choices);
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(5.))
            // TerminalInputSettings' captions around the mouse bindings.
            .child(self.label("Keyboard shortcuts are configured in client.toml."))
            .child(self.label("Mouse bindings"))
            .child(list)
            .when_some(options, |panel, choices| panel.child(choices))
            .child(self.binding_control(
                "add-mouse-binding".into(),
                self.label("Add mouse binding"),
                false,
                |d| {
                    d.rows.push(Row { button: 8, modifiers: String::new(), action: "search".into() });
                    d.picker = None;
                },
                cx,
            ))
    }
}

#[cfg(test)]
mod modifier_tests {
    use super::{ALT, CTRL, Draft, META, MouseBinding, SHIFT, Slot, modifiers_text, parse_modifiers};

    #[test]
    fn modifiers_round_trip_like_godot() {
        assert_eq!(modifiers_text(SHIFT | CTRL | META), "Ctrl+Shift+Meta");
        assert_eq!(parse_modifiers(" ctrl + SHIFT "), Some(CTRL | SHIFT));
        assert_eq!(parse_modifiers(""), Some(0));
        assert_eq!(parse_modifiers("Ctrl+Ctrl"), None);
        assert_eq!(parse_modifiers("Control"), None);
        assert_eq!(parse_modifiers("Ctrl+"), None);
    }

    #[test]
    fn switching_fields_keeps_every_text() {
        let mut draft = Draft::new(vec![MouseBinding { button: 1, modifiers: ALT, action: "select".into() }]);
        let mut text = String::from("2");
        assert!(draft.switch(&mut text, Slot::Modifiers(0)));
        assert_eq!(text, "Alt");
        text = "Ctrl+Alt".into();
        assert!(draft.switch(&mut text, Slot::Action(0)));
        assert_eq!(text, "select");
        let (speed, rows) = draft.parse("copy", None).unwrap();
        assert_eq!(speed, 2.);
        assert_eq!((rows[0].modifiers, rows[0].action.as_str()), (CTRL | ALT, "copy"));
        let mut text = "copy".to_owned();
        draft.remove(0, &mut text);
        assert_eq!((draft.active, text.as_str()), (Slot::Speed, "2"));
        assert!(!draft.switch(&mut text, Slot::Action(0)));
        assert_eq!((draft.active, text.as_str()), (Slot::Speed, "2"));
    }

    #[test]
    fn unknown_actions_are_refused_like_godot() {
        let mut draft = Draft::new(vec![MouseBinding { button: 1, modifiers: 0, action: "select".into() }]);
        let mut speed = String::from("1");
        assert!(draft.switch(&mut speed, Slot::Action(0)));
        for action in ["send_text:hi", "pop_key_table", "paste_primary"] {
            assert!(draft.parse(action, None).is_ok(), "{action}");
        }
        assert_eq!(draft.parse("bogus", None).unwrap_err(), "Invalid mouse action: bogus");
        assert_eq!(draft.parse("activate_key_table:nav", None).unwrap_err(), "Invalid mouse action: activate_key_table:nav");

        let tables = std::collections::BTreeMap::from([(
            "nav".to_owned(),
            graffitty_client_config::config::KeyTable::default(),
        )]);
        assert!(draft.parse("activate_key_table:nav", Some(&tables)).is_ok());
        assert_eq!(
            draft.parse("activate_key_table:missing", Some(&tables)).unwrap_err(),
            "Invalid mouse action: activate_key_table:missing"
        );
        assert_eq!(
            draft.parse("activate_key_table:", Some(&tables)).unwrap_err(),
            "Invalid mouse action: activate_key_table:"
        );
    }
}
