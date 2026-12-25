//! Appearance and Fonts dialogs: every field of TerminalAppearanceSettings
//! and TerminalFontSettings, one caption per row.
use super::*;
use graffitty_client_config::config::{BackgroundSection, Color, CursorBlink, CursorShape, TerminalSection};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Text,
    /// A colour as `#RRGGBB` or `#RRGGBBAA`, with a swatch.
    Color,
    /// OptionButton: one of these names, shown capitalized.
    Choice(&'static [&'static str]),
    Check,
    /// The Fonts dialog's complete JSON document.
    Json,
}

pub(super) struct Row {
    pub key: &'static str,
    pub caption: &'static str,
    /// The palette index a "Palette color %d" caption shows.
    pub index: Option<usize>,
    pub kind: Kind,
    /// Empty while this row is the edited one: `Editor.text` holds it then.
    pub value: String,
}

pub(super) enum Purpose {
    Appearance,
    /// The server's complete font document, and a request waiting for its reply.
    Fonts { draft: Value, pending: Option<u64> },
}

pub(super) struct Form {
    pub purpose: Purpose,
    pub rows: Vec<Row>,
    pub active: usize,
    /// The status line above the rows, already translated.
    pub status: Option<String>,
}

const SHAPES: &[&str] = &["auto", "block", "beam", "underline", "hollow"];
const BLINK: &[&str] = &["auto", "on", "off"];
const FONT_NUMBERS: [&str; 5] = ["size", "cell_width", "cell_height", "line_height", "column_width"];
/// The ANSI colours `terminal::apply_theme` uses when the config has none.
pub(super) const PALETTE: [u32; 16] = [
    0x1d1f21, 0xcc6666, 0xb5bd68, 0xf0c674, 0x81a2be, 0xb294bb, 0x8abeb7, 0xc5c8c6,
    0x666666, 0xd54e53, 0xb9ca4a, 0xe7c547, 0x7aa6da, 0xc397d8, 0x70c0b1, 0xeaeaea,
];

fn row(key: &'static str, caption: &'static str, kind: Kind, value: impl Into<String>) -> Row {
    Row { key, caption, index: None, kind, value: value.into() }
}

fn number(value: f64) -> String {
    // String.num(value, 4).
    let text = format!("{:.4}", value);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl Form {
    /// TerminalAppearanceSettings._ready's rows, from the current settings.
    pub fn appearance(terminal: Option<&TerminalSection>, background: &BackgroundSection) -> Self {
        let color = |c: Option<&Color>, default: &str| c.map_or(default, Color::as_str).to_owned();
        // Where "none" draws the default color, the row shows that color.
        let solid = |c: Option<&Color>, default: &str| color(c.filter(|c| c.as_str() != "none"), default);
        let t = terminal;
        let shape = match t.and_then(|t| t.cursor_shape) {
            Some(CursorShape::Block) => "block",
            Some(CursorShape::Bar | CursorShape::Beam) => "beam",
            Some(CursorShape::Underline) => "underline",
            Some(CursorShape::Hollow) => "hollow",
            _ => "auto",
        };
        let blink = match t.and_then(|t| t.cursor_blink) { Some(CursorBlink::On) => "on", Some(CursorBlink::Off) => "off", _ => "auto" };
        let mut rows = vec![
            row("background", "Default background", Kind::Color, solid(background.color.as_ref(), "#282c34")),
            row("opacity", "Background opacity (0–1)", Kind::Text, number(background.alpha.unwrap_or(0.85))),
            row("foreground", "Default text", Kind::Color, solid(t.and_then(|t| t.foreground.as_ref()), "#ffffff")),
            row("selection_background", "Selection background", Kind::Color, color(t.and_then(|t| t.selection_background.as_ref()), "#7f6699")),
            row("selection_foreground", "Selection text (transparent = original)", Kind::Color, color(t.and_then(|t| t.selection_foreground.as_ref()), "#00000000")),
            row("cursor_color", "Cursor color", Kind::Color, cursor_text(t)),
            row("cursor_shape", "Cursor shape", Kind::Choice(SHAPES), shape),
            row("cursor_blink", "Cursor blink", Kind::Choice(BLINK), blink),
            row("cursor_blink_interval_ms", "Blink interval (ms)", Kind::Text, t.and_then(|t| t.cursor_blink_interval_ms).unwrap_or(500).to_string()),
            row("cursor_beam_thickness", "Beam width (0 = automatic)", Kind::Text, number(t.and_then(|t| t.cursor_beam_thickness).unwrap_or(0.))),
            row("cursor_underline_thickness", "Underline width (0 = automatic)", Kind::Text, number(t.and_then(|t| t.cursor_underline_thickness).unwrap_or(0.))),
            row("text_outline", "Text outline", Kind::Check, t.and_then(|t| t.text_outline).unwrap_or(false).to_string()),
            row("text_outline_width", "Outline width (pixels)", Kind::Text, number(t.and_then(|t| t.text_outline_width).unwrap_or(1.))),
            row("text_outline_color", "Outline color", Kind::Color, solid(t.and_then(|t| t.text_outline_color.as_ref()), "#000000bf")),
        ];
        for (index, default) in PALETTE.into_iter().enumerate() {
            let value = t.and_then(|t| t.palette_overrides.as_ref()?.get(&index.to_string()).cloned())
                .or_else(|| t.and_then(|t| t.palette.as_ref()?.get(index).cloned()))
                .filter(|c| c.as_str() != "none")
                .map_or_else(|| format!("#{default:06x}"), |c| c.as_str().to_owned());
            rows.push(Row { key: "palette", caption: "Palette color %d", index: Some(index), kind: Kind::Color, value });
        }
        Self { purpose: Purpose::Appearance, rows, active: 0, status: None }
    }

    /// TerminalFontSettings._fill's rows, from the server's font document.
    pub fn fonts(draft: &Value) -> Self {
        let text = |key: &str| match &draft[key] { Value::String(s) => s.clone(), Value::Null => String::new(), v => v.to_string() };
        let percent = |key: &str| number(draft[key].as_f64().unwrap_or(1.) * 100.);
        let path = |i: usize| draft["paths"][i].as_str().unwrap_or_default().to_owned();
        let fallbacks: Vec<&str> = draft["fallbacks"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let rows = vec![
            row("advanced", "Advanced fonts (complete JSON)", Kind::Check, "false"),
            row("family", "Installed family (empty = bundled)", Kind::Text, text("family")),
            row("size", "Font size", Kind::Text, text("size")),
            row("regular", "Regular font file", Kind::Text, path(0)),
            row("bold", "Bold font file", Kind::Text, path(1)),
            row("italic", "Italic font file", Kind::Text, path(2)),
            row("bold_italic", "Bold italic font file", Kind::Text, path(3)),
            row("fallbacks", "Fallback families (comma separated)", Kind::Text, fallbacks.join(", ")),
            row("line_height", "Line height (%)", Kind::Text, percent("line_height")),
            row("column_width", "Column width (%)", Kind::Text, percent("column_width")),
            row("cell_width", "Cell width (0 = automatic)", Kind::Text, text("cell_width")),
            row("cell_height", "Cell height (0 = automatic)", Kind::Text, text("cell_height")),
            row("ligatures", "Ligatures", Kind::Check, draft["ligatures"].as_bool().unwrap_or(false).to_string()),
            row("json", "", Kind::Json, String::new()),
        ];
        Self { purpose: Purpose::Fonts { draft: draft.clone(), pending: None }, rows, active: 1, status: None }
    }

    fn advanced(&self) -> bool {
        self.rows.first().is_some_and(|r| r.key == "advanced" && r.value == "true")
    }

    /// Fonts shows its basic rows or its JSON editor, never both.
    pub fn shown(&self, index: usize) -> bool {
        match (&self.purpose, self.rows[index].key) {
            (Purpose::Appearance, _) | (Purpose::Fonts { .. }, "advanced") => true,
            (Purpose::Fonts { .. }, "json") => self.advanced(),
            (Purpose::Fonts { .. }, _) => !self.advanced(),
        }
    }

    fn typed(&self, index: usize) -> bool {
        matches!(self.rows[index].kind, Kind::Text | Kind::Color | Kind::Json) && self.shown(index)
    }

    /// The next (or previous) shown text row after the edited one.
    pub fn step(&self, back: bool) -> usize {
        let n = self.rows.len();
        let mut next = self.active;
        for _ in 0..n {
            next = if back { (next + n - 1) % n } else { (next + 1) % n };
            if self.typed(next) {
                return next;
            }
        }
        self.active
    }

    pub fn multiline(&self) -> bool {
        self.rows[self.active].kind == Kind::Json
    }

    fn value<'a>(&'a self, key: &str, active_text: &'a str) -> &'a str {
        let index = self.rows.iter().position(|r| r.key == key).unwrap();
        if index == self.active { active_text } else { &self.rows[index].value }
    }

    pub fn caption(&self, row: &Row, tr: impl Fn(&str) -> String) -> String {
        let caption = tr(row.caption);
        row.index.map_or(caption.clone(), |i| caption.replace("%d", &i.to_string()))
    }
}

/// TerminalFontSettings._read_basic: the document with the basic fields applied.
fn read_basic(form: &Form, draft: &Value, text: &str, tr: &impl Fn(&str) -> String) -> std::result::Result<Value, String> {
    let mut next = draft.clone();
    let caption = |key| tr(form.rows.iter().find(|r| r.key == key).unwrap().caption);
    for key in FONT_NUMBERS {
        let raw = form.value(key, text).trim();
        let Some(value) = raw.parse::<f64>().ok().filter(|v| v.is_finite()) else {
            return Err(tr("Enter a finite number for %s.").replace("%s", &caption(key)));
        };
        if matches!(key, "size" | "cell_width" | "cell_height") {
            if value.fract() != 0. {
                return Err(tr("Enter a whole number for %s.").replace("%s", &caption(key)));
            }
            next[key] = json!(value as i64);
        } else {
            next[key] = json!(value / 100.);
        }
    }
    next["family"] = json!(form.value("family", text).trim());
    let mut paths: Vec<String> = ["regular", "bold", "italic", "bold_italic"].iter().map(|k| form.value(k, text).trim().to_owned()).collect();
    while paths.last().is_some_and(String::is_empty) {
        paths.pop();
    }
    next["paths"] = json!(paths);
    let fallbacks: Vec<&str> = form.value("fallbacks", text).split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    next["fallbacks"] = json!(fallbacks);
    next["ligatures"] = json!(form.value("ligatures", text) == "true");
    Ok(next)
}

/// TerminalFontSettings._read_json: the complete document, every field typed.
fn read_json(text: &str, draft: &Value, tr: &impl Fn(&str) -> String) -> std::result::Result<Value, String> {
    let mut data: Value = serde_json::from_str(text)
        .map_err(|e| tr("Enter a JSON object. %s").replace("%s", &e.to_string()))?;
    let (Some(object), Some(current)) = (data.as_object(), draft.as_object()) else {
        return Err(tr("Enter a JSON object. %s").replace("%s", ""));
    };
    if object.len() != current.len() {
        return Err(tr("Keep every field in the complete font settings document."));
    }
    if let Some(key) = current.keys().find(|key| !object.contains_key(*key)) {
        return Err(tr("Missing font field: %s").replace("%s", key));
    }
    if !data["family"].is_string() || !data["paths"].is_array() || !data["fallbacks"].is_array() || !data["ligatures"].is_boolean() {
        return Err(tr("Family must be text, paths and fallbacks arrays of text, and ligatures a boolean."));
    }
    let names = data["paths"].as_array().unwrap().iter().chain(data["fallbacks"].as_array().unwrap());
    if names.clone().any(|v| !v.is_string()) {
        return Err(tr("Font paths and fallback names must be text."));
    }
    let whole = |v: &Value| v.as_f64().is_some_and(|n| n.fract() == 0.);
    for key in FONT_NUMBERS {
        if !data[key].is_number() {
            return Err(tr("Font %s must be numeric.").replace("%s", key));
        }
    }
    for key in ["size", "cell_width", "cell_height"] {
        if !whole(&data[key]) {
            return Err(tr("Font %s must be a whole number.").replace("%s", key));
        }
        data[key] = json!(data[key].as_f64().unwrap() as i64);
    }
    if !data["features"].is_object() || !data["variations"].is_object() || !data["symbol_maps"].is_array() {
        return Err(tr("Features and variations must be objects, and symbol maps an array."));
    }
    for value in data["features"].as_object_mut().unwrap().values_mut() {
        if !whole(value) {
            return Err(tr("Feature values must be whole numbers."));
        }
        *value = json!(value.as_f64().unwrap() as i64);
    }
    for mapping in data["symbol_maps"].as_array_mut().unwrap() {
        if !mapping.is_object() {
            return Err(tr("Each symbol map must be an object."));
        }
        for key in ["first", "last"] {
            if !whole(&mapping[key]) {
                return Err(tr("Symbol range bounds must be whole numbers."));
            }
            mapping[key] = json!(mapping[key].as_f64().unwrap() as i64);
        }
    }
    Ok(data)
}

/// `#RRGGBB`, `#RRGGBBAA`, a short form, or `none` as in client.toml.
fn parse_color(text: &str) -> Option<Color> {
    serde_json::from_value(json!(text.trim())).ok()
}

/// The cursor color the terminal draws: without one of its own, the text's.
fn cursor_text(terminal: Option<&TerminalSection>) -> String {
    let set = |color: Option<&Color>| color.map(Color::as_str).filter(|c| *c != "none").map(str::to_owned);
    terminal.and_then(|t| set(t.cursor_color.as_ref()).or_else(|| set(t.foreground.as_ref())))
        .unwrap_or_else(|| "#ffffff".into())
}

/// TerminalAppearanceSettings.apply_changes, then TerminalConfig.validate's ranges.
fn read_appearance(form: &Form, text: &str, base: Option<&TerminalSection>, tr: &impl Fn(&str) -> String) -> std::result::Result<TerminalSection, String> {
    let mut numbers = std::collections::HashMap::new();
    for (index, row) in form.rows.iter().enumerate() {
        if row.kind != Kind::Text {
            continue;
        }
        let raw = if index == form.active { text } else { row.value.as_str() };
        let Some(value) = raw.trim().parse::<f64>().ok().filter(|v| v.is_finite()) else {
            return Err(tr("Enter a finite number for %s.").replace("%s", &tr(row.caption)));
        };
        if row.key == "cursor_blink_interval_ms" && value.fract() != 0. {
            return Err(tr("Blink interval must be a whole number."));
        }
        numbers.insert(row.key, value);
    }
    let mut colors = std::collections::HashMap::new();
    let mut palette = Vec::new();
    for (index, row) in form.rows.iter().enumerate() {
        if row.kind != Kind::Color {
            continue;
        }
        let raw = if index == form.active { text } else { row.value.as_str() };
        let color = parse_color(raw).ok_or_else(|| form.caption(row, tr))?;
        if row.key == "palette" { palette.push(color) } else { colors.insert(row.key, color); }
    }
    for (key, low, high) in [
        ("opacity", 0., 1.),
        ("text_outline_width", 0., 32.),
        ("cursor_blink_interval_ms", 1., 60000.),
        ("cursor_beam_thickness", 0., 100.),
        ("cursor_underline_thickness", 0., 100.),
    ] {
        if !(low..=high).contains(&numbers[key]) {
            let row = form.rows.iter().find(|row| row.key == key).unwrap();
            return Err(tr("%s must be between %s and %s.")
                .replacen("%s", &form.caption(row, tr), 1)
                .replacen("%s", &low.to_string(), 1)
                .replacen("%s", &high.to_string(), 1));
        }
    }
    let mut terminal = base.cloned().unwrap_or_default();
    // An untouched cursor color keeps following the text.
    let cursor = colors.remove("cursor_color");
    let shown = cursor_text(base);
    let own = base.and_then(|t| t.cursor_color.as_ref()).is_some_and(|c| c.as_str() != "none");
    if own || cursor.as_ref().is_some_and(|c| !c.as_str().eq_ignore_ascii_case(&shown)) {
        terminal.cursor_color = cursor;
    }
    terminal.foreground = colors.remove("foreground");
    terminal.selection_background = colors.remove("selection_background");
    terminal.selection_foreground = colors.remove("selection_foreground");
    terminal.text_outline_color = colors.remove("text_outline_color");
    terminal.cursor_shape = serde_json::from_value(json!(form.value("cursor_shape", text))).ok();
    terminal.cursor_blink = serde_json::from_value(json!(form.value("cursor_blink", text))).ok();
    terminal.cursor_blink_interval_ms = Some(numbers["cursor_blink_interval_ms"] as i64);
    terminal.cursor_beam_thickness = Some(numbers["cursor_beam_thickness"]);
    terminal.cursor_underline_thickness = Some(numbers["cursor_underline_thickness"]);
    terminal.text_outline = Some(form.value("text_outline", text) == "true");
    terminal.text_outline_width = Some(numbers["text_outline_width"]);
    terminal.palette = Some(palette);
    if let Some(overrides) = &mut terminal.palette_overrides {
        overrides.retain(|key, _| key.parse::<usize>().is_ok_and(|i| i >= 16));
    }
    terminal.background = Some(BackgroundSection { color: colors.remove("background"), alpha: Some(numbers["opacity"]) });
    Ok(terminal)
}

impl Desktop {
    pub fn open_appearance(&mut self) {
        let form = Form::appearance(self.settings.settings.terminal.as_ref(), &self.background);
        self.open_form(form);
    }

    pub fn open_fonts(&mut self) {
        if !self.fonts_menu_enabled() || !self.font_config.is_object() {
            return;
        }
        let form = Form::fonts(&self.font_config);
        self.open_form(form);
    }

    fn open_form(&mut self, mut form: Form) {
        let text = std::mem::take(&mut form.rows[form.active].value);
        self.open_editor(EditTarget::Form(form), text);
    }

    pub(super) fn switch_form_field(&mut self, next: usize, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_preedit(win, cx);
        if let Some(field) = &mut self.editor
            && let EditTarget::Form(form) = &mut field.target
            && next != form.active
        {
            form.rows[form.active].value = field.input.swap(std::mem::take(&mut form.rows[next].value));
            form.active = next;
            self.composition = Default::default();
        }
    }

    /// A check or choice row changed. Fonts' Advanced toggle converts the
    /// draft between its rows and the JSON editor, as `_advanced` does.
    fn set_form_value(&mut self, index: usize, value: String, win: &mut Window, cx: &mut Context<Self>) {
        self.commit_active_preedit(win, cx);
        let tr = |s: &str| self.label(s);
        let Some(Editor { target: EditTarget::Form(form), input, .. }) = &self.editor else { return };
        let text = &input.text;
        if matches!(form.purpose, Purpose::Fonts { pending: Some(_), .. }) { return; }
        let mut status = None;
        let mut json = None;
        if form.rows[index].key == "advanced" && let Purpose::Fonts { draft, .. } = &form.purpose {
            let converted = if value == "true" {
                read_basic(form, draft, text, &tr).map(|next| serde_json::to_string_pretty(&next).unwrap_or_default())
            } else {
                read_json(if form.multiline() { text } else { &form.rows[form.rows.len() - 1].value }, draft, &tr).map(|next| next.to_string())
            };
            match converted {
                Ok(document) => json = Some(document),
                Err(message) => status = Some(message),
            }
            if status.is_some() {
                if let Some(Editor { target: EditTarget::Form(form), .. }) = &mut self.editor {
                    form.status = status;
                }
                return;
            }
        }
        let Some(Editor { target: EditTarget::Form(form), .. }) = &mut self.editor else { return };
        form.status = None;
        form.rows[index].value = value.clone();
        let Some(document) = json else { return };
        let last = form.rows.len() - 1;
        if value == "true" {
            form.rows[last].value = document;
            self.switch_form_field(last, win, cx);
        } else {
            let next: Value = serde_json::from_str(&document).unwrap_or_default();
            let mut fresh = Form::fonts(&next);
            fresh.purpose = Purpose::Fonts { draft: next, pending: None };
            fresh.rows[0].value = "false".into();
            if let Some(Editor { target, input, .. }) = &mut self.editor {
                input.swap(std::mem::take(&mut fresh.rows[fresh.active].value));
                *target = EditTarget::Form(fresh);
            }
        }
    }

    pub(super) fn form_reply(&mut self, id: u64, failure: Option<String>) -> bool {
        let failure = failure.map(|message| self.label(&message));
        let Some(Editor { target: EditTarget::Form(Form { purpose: Purpose::Fonts { pending, .. }, status, .. }), .. }) = &mut self.editor else { return false };
        if *pending != Some(id) { return false }
        *pending = None;
        if let Some(message) = failure {
            *status = Some(message.clone());
            // TerminalFontSettings.apply_changes also posts the rejection.
            let notice = self.label("Font settings: %s").replacen("%s", &message, 1);
            self.messages.record(notice);
        } else {
            self.dismiss_editor();
        }
        true
    }

    /// Apply: Appearance changes this window at once and stays open; Fonts
    /// sends the document and closes when the server accepts it.
    pub(super) fn submit_form(&mut self, mut field: Editor) -> Result<()> {
        let tr = |s: &str| self.label(s);
        let EditTarget::Form(form) = &field.target else { return Ok(()) };
        match &form.purpose {
            Purpose::Appearance => {
                if field.world != self.world {
                    if let EditTarget::Form(form) = &mut field.target {
                        form.status = Some(tr("The world changed. Reopen Appearance to edit its settings."));
                    }
                } else {
                    match read_appearance(form, &field.text, self.settings.settings.terminal.as_ref(), &tr) {
                        Ok(terminal) => {
                            let status = tr("Appearance applied to this window.");
                            self.background = terminal.background.clone().unwrap_or_default();
                            let fill = terminal_background(&self.background);
                            self.sync_background |= (fill.a < 1.) != (self.pane_fill.a < 1.);
                            self.pane_fill = fill;
                            self.settings.settings.terminal = Some(terminal);
                            self.reapply_terminal_themes()?;
                            let cursor = cursor_text(self.settings.settings.terminal.as_ref());
                            if let EditTarget::Form(form) = &mut field.target {
                                form.status = Some(status);
                                let index = form.rows.iter().position(|row| row.key == "cursor_color").unwrap();
                                if index != form.active {
                                    form.rows[index].value = cursor;
                                } else if field.input.text.trim() != cursor {
                                    field.input.swap(cursor);
                                }
                            }
                        }
                        Err(message) => if let EditTarget::Form(form) = &mut field.target { form.status = Some(message); },
                    }
                }
            }
            Purpose::Fonts { draft, pending: None } => {
                let read = if form.multiline() { read_json(&field.text, draft, &tr) } else { read_basic(form, draft, &field.text, &tr) };
                let status = match read {
                    Ok(next) => match self.connection.client.request_async(json!({"type":"font_config","config":next})) {
                        Ok(ticket) => {
                            self.requests.push((ticket, None));
                            if let EditTarget::Form(Form { purpose: Purpose::Fonts { pending, .. }, .. }) = &mut field.target {
                                *pending = Some(ticket);
                            }
                            None
                        }
                        Err(error) => Some(error.to_string()),
                    },
                    Err(message) => Some(message),
                };
                if let EditTarget::Form(form) = &mut field.target { form.status = status; }
            }
            Purpose::Fonts { .. } => {}
        }
        self.editor = Some(field);
        Ok(())
    }

    /// set_colors on every terminal: the new theme reaches each mirror
    /// and each subscribed terminal on the server.
    pub(crate) fn reapply_terminal_themes(&mut self) -> Result<()> {
        let ids: Vec<u64> = self.mirrors.keys().copied().collect();
        for id in ids {
            let mirror = self.mirrors.get_mut(&id).unwrap();
            let theme = terminal::apply_theme(mirror, &self.settings.settings.terminal)?;
            crate::schedule_theme(&self.published_themes, &mut self.pending_themes, id, theme);
            self.refresh(id)?;
        }
        self.flush_terminal_themes()
    }

    /// The rows: a caption column and its control, the two-column grid.
    pub(super) fn form_panel(&self, form: &Form, input: Div, cx: &mut Context<Self>) -> Div {
        let mut input = Some(input);
        let mut grid = div().flex().flex_col().gap(px(6.));
        if let Purpose::Fonts { .. } = form.purpose {
            grid = grid.child(self.label("Applies to all terminal panes on this local owner, including future panes."));
        }
        if let Some(status) = &form.status {
            grid = grid.child(status.clone());
        }
        for (index, row) in form.rows.iter().enumerate() {
            if !form.shown(index) {
                continue;
            }
            let caption = form.caption(row, |s| self.label(s));
            let control: AnyElement = match row.kind {
                _ if index == form.active => {
                    let text = self.editor.as_ref().map_or("", |field| field.text.as_str());
                    let swatch = (row.kind == Kind::Color).then(|| self.form_color_button(index, text, cx));
                    div().flex().gap(px(6.)).items_center().children(swatch).child(div().flex_1().min_w_0().child(input.take().unwrap())).into_any_element()
                }
                Kind::Text | Kind::Color | Kind::Json => {
                    let color = (row.kind == Kind::Color).then(|| self.form_color_button(index, &row.value, cx));
                    div().flex().gap(px(6.)).items_center().children(color).child(
                        self.resting_box(
                            div().id(("form-field", index)).relative().flex_1().min_w_0().bg(rgb(0x20242c)).p(px(5.)).min_h(px(28.)).overflow_hidden(),
                            &row.value, None, DeskText::Form(index), cx,
                        ),
                    ).into_any_element()
                }
                Kind::Check => {
                    let checked = row.value == "true";
                    div().id(("form-check", index)).cursor_pointer().child(super::chrome::check(checked))
                        .on_click(cx.listener(move |ui, _, win, cx| {
                            ui.set_form_value(index, (!checked).to_string(), win, cx);
                            cx.notify();
                        })).into_any_element()
                }
                Kind::Choice(options) => {
                    let mut choices = div().flex().flex_wrap().gap(px(4.));
                    for (i, &option) in options.iter().enumerate() {
                        let name: String = option[..1].to_uppercase() + &option[1..];
                        choices = choices.child(div().id(("form-choice", index * 16 + i)).cursor_pointer().px(px(9.)).py(px(4.))
                            .when(row.value == option, |b| b.rounded_sm().bg(rgb(0x485f84)))
                            .child(self.label(&name))
                            .on_click(cx.listener(move |ui, _, win, cx| {
                                ui.set_form_value(index, option.to_owned(), win, cx);
                                cx.notify();
                            })));
                    }
                    choices.into_any_element()
                }
            };
            grid = grid.child(if row.kind == Kind::Json {
                div().child(control)
            } else {
                div().flex().items_center().gap(px(18.)).child(div().w(px(230.)).flex_none().child(caption)).child(div().flex_1().min_w_0().child(control))
            });
        }
        grid
    }
}

impl Desktop {
    /// ColorPickerButton: the row's colour; a click opens the picker.
    fn form_color_button(&self, index: usize, text: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        super::color_picker::button(("form-color", index), text).on_click(cx.listener(move |ui, e: &ClickEvent, win, cx| {
            ui.open_color_picker(super::color_picker::Target::Form(index), true, e.position(), win, cx);
            cx.notify();
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{read_appearance, read_basic, read_json, BackgroundSection, Form};
    use serde_json::{json, Value};

    fn tr(s: &str) -> String {
        s.to_owned()
    }

    #[test]
    fn appearance_lists_every_reference_field_and_validates_ranges() {
        let form = Form::appearance(None, &BackgroundSection::default());
        assert_eq!(form.rows.len(), 14 + 16);
        assert_eq!(form.rows[1].value, "0.85");
        assert_eq!(form.rows[29].value, "#eaeaea");
        let change = read_appearance(&form, "#101010", None, &tr).ok().unwrap();
        assert_eq!(change.background.as_ref().unwrap().alpha, Some(0.85));
        assert_eq!(change.palette.as_ref().map(Vec::len), Some(16));
        assert_eq!(change.cursor_blink_interval_ms, Some(500));
        let mut mirror = graffitty_client_core::mirror::Mirror::new(20, 4, (10, 20), Default::default()).unwrap();
        let theme = crate::terminal::apply_theme(&mut mirror, &Some(change)).unwrap();
        assert_eq!(theme.background, [0x10; 3]);
        let mut form = form;
        form.rows[8].value = "2.5".into();
        assert_eq!(read_appearance(&form, "#101010", None, &tr).err().unwrap(), "Blink interval must be a whole number.");
        form.rows[8].value = "500".into();
        form.rows[1].value = "3".into();
        assert_eq!(read_appearance(&form, "#101010", None, &tr).err().unwrap(), "Background opacity (0–1) must be between 0 and 1.");
        let korean = |source: &str| graffitty_client_core::localization::text("ko", source).into_owned();
        assert_eq!(read_appearance(&form, "#101010", None, &korean).err().unwrap(), "“배경 불투명도 (0–1)” 값은 0에서 1 사이여야 합니다.");
        form.rows[1].value = "x".into();
        assert_eq!(read_appearance(&form, "#101010", None, &tr).err().unwrap(), "Enter a finite number for Background opacity (0–1).");
    }

    fn section(value: Value) -> super::TerminalSection {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn appearance_applies_with_none_colors() {
        let palette: Vec<_> = std::iter::once("none").chain([ "#112233"; 15]).collect();
        let base = section(json!({"foreground": "none", "selection_background": "none", "selection_foreground": "none",
            "cursor_color": "none", "text_outline_color": "none", "palette": palette}));
        let background: BackgroundSection = serde_json::from_value(json!({"color": "none"})).unwrap();
        let form = Form::appearance(Some(&base), &background);
        let shown = |key| form.rows.iter().find(|row| row.key == key).unwrap().value.as_str();
        assert_eq!([shown("background"), shown("foreground"), shown("cursor_color"), shown("text_outline_color"), shown("palette")],
            ["#282c34", "#ffffff", "#ffffff", "#000000bf", "#1d1f21"], "the colors they are drawn in");
        let applied = read_appearance(&form, shown("background"), Some(&base), &tr).unwrap();
        let text = |color: Option<super::Color>| color.unwrap().as_str().to_owned();
        assert_eq!(text(applied.selection_background), "none");
        assert_eq!(text(applied.selection_foreground), "none");
        assert_eq!(read_appearance(&form, "red", Some(&base), &tr).err().unwrap(), "Default background");
    }

    #[test]
    fn an_unset_cursor_color_shows_and_follows_the_text() {
        let base = section(json!({"foreground": "#ff8800"}));
        let mut form = Form::appearance(Some(&base), &BackgroundSection::default());
        let cursor = form.rows.iter().position(|row| row.key == "cursor_color").unwrap();
        let foreground = form.rows.iter().position(|row| row.key == "foreground").unwrap();
        assert_eq!(form.rows[cursor].value, "#ff8800");
        let drawn = |terminal: &super::TerminalSection| {
            let mut mirror = graffitty_client_core::mirror::Mirror::new(20, 4, (10, 20), Default::default()).unwrap();
            crate::terminal::apply_theme(&mut mirror, &Some(terminal.clone())).unwrap().cursor
        };
        assert_eq!(drawn(&base), [0xff, 0x88, 0]);
        form.rows[foreground].value = "#00ff00".into();
        let applied = read_appearance(&form, "#101010", Some(&base), &tr).unwrap();
        assert!(applied.cursor_color.is_none(), "it was not chosen");
        assert_eq!((drawn(&applied), super::cursor_text(Some(&applied)).as_str()), ([0, 0xff, 0], "#00ff00"));
        form.rows[cursor].value = "#0000ff".into();
        let applied = read_appearance(&form, "#101010", Some(&base), &tr).unwrap();
        assert_eq!(drawn(&applied), [0, 0, 0xff]);
        let form = Form::appearance(Some(&applied), &BackgroundSection::default());
        let kept = read_appearance(&form, "#101010", Some(&applied), &tr).unwrap();
        assert_eq!(drawn(&kept), [0, 0, 0xff], "a chosen color stays");
    }

    fn fonts() -> Value {
        json!({"family":"","size":14,"paths":["/a.ttf"],"fallbacks":["X","Y"],"line_height":1.0,"column_width":1.0,
            "cell_width":0,"cell_height":0,"ligatures":true,"features":{},"variations":{},"symbol_maps":[]})
    }

    #[test]
    fn fonts_read_their_rows_and_check_the_json_document() {
        let draft = fonts();
        let mut form = Form::fonts(&draft);
        assert_eq!(form.rows[7].value, "X, Y");
        form.rows[7].value = " X, , Y ,  ,".into();
        assert_eq!(form.rows[8].value, "100");
        let next = read_basic(&form, &draft, "Menlo", &tr).unwrap();
        assert_eq!(next["family"], "Menlo");
        assert_eq!(next["fallbacks"], json!(["X", "Y"]));
        assert_eq!(next["paths"], json!(["/a.ttf"]));
        assert_eq!(next["line_height"], json!(1.0));
        let mut wrong = form;
        wrong.rows[2].value = "1.5".into();
        assert_eq!(read_basic(&wrong, &draft, "", &tr).err().unwrap(), "Enter a whole number for Font size.");
        assert!(read_json(&draft.to_string(), &draft, &tr).is_ok());
        assert_eq!(read_json("{}", &draft, &tr).err().unwrap(), "Keep every field in the complete font settings document.");
        let mut bad = draft.clone();
        bad["size"] = json!(13.5);
        assert_eq!(read_json(&bad.to_string(), &draft, &tr).err().unwrap(), "Font size must be a whole number.");
    }
}
