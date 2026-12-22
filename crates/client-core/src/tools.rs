//! Terminal navigation reuses the shipping frontend's Godot-independent helpers.
use anyhow::{Context, Result, bail, ensure};
use graffitty_terminal_core::vt::{
    Terminal,
    render::{RenderState, RowIterator},
    fmt::Formatter,
    terminal::ScrollViewport,
};
use graffitty_terminal_core::{
    copy_mode::{CopyMode, Effect as CopyEffect, Input as CopyInput, IsKeyword},
    navigation::Navigation,
    quick_select::QuickSelect,
    screen::Frame,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

mod copy;
pub mod prompt_selection;

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct QuickPreferences {
    pub patterns: Vec<String>,
    pub defaults: bool,
    pub alphabet: String,
}
impl Default for QuickPreferences {
    fn default() -> Self {
        Self {
            patterns: vec![],
            defaults: true,
            alphabet: graffitty_terminal_core::quick_select::ALPHABET.into(),
        }
    }
}
impl QuickPreferences {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.patterns.len() <= 32 && self.patterns.iter().all(|p| p.len() <= 8192),
            "Too many or oversized Quick Select patterns"
        );
        let letters: BTreeSet<_> = self.alphabet.bytes().collect();
        ensure!(
            (2..=26).contains(&letters.len())
                && letters.len() == self.alphabet.len()
                && letters.iter().all(u8::is_ascii_lowercase),
            "Quick Select alphabet needs unique lowercase ASCII letters"
        );
        self.pattern()?;
        Ok(())
    }
    fn pattern(&self) -> Result<std::rc::Rc<fancy_regex::Regex>> {
        // A workspace attaches many mirrors with the same local settings.
        // Cache just the last successful compilation on the frontend thread.
        thread_local! {
            static LAST: std::cell::RefCell<Option<(QuickPreferences, std::rc::Rc<fancy_regex::Regex>)>> =
                const { std::cell::RefCell::new(None) };
        }
        if let Some(regex) = LAST.with_borrow(|last| {
            last.as_ref()
                .filter(|(key, _)| key.defaults == self.defaults && key.patterns == self.patterns)
                .map(|(_, regex)| regex.clone())
        }) {
            return Ok(regex);
        }
        let mut sources = self.patterns.clone();
        if self.defaults {
            sources.extend(
                graffitty_terminal_core::quick_select::PATTERNS
                    .iter()
                    .map(|s| s.to_string()),
            );
        }
        let regex = std::rc::Rc::new(fancy_regex::Regex::new(&if sources.is_empty() {
            "(?!)".into()
        } else {
            format!("(?m)(?:{})", sources.join("|"))
        })
        .context("Invalid Quick Select pattern")?);
        LAST.set(Some((self.clone(), regex.clone())));
        Ok(regex)
    }
}

#[derive(Default)]
pub struct Controller {
    pub quick_preferences: QuickPreferences,
    navigation: Navigation,
    quick: Option<QuickSelect>,
    /// Godot's Vim copy mode; the mirror holds output while it is open.
    copy: Option<CopyMode>,
    /// Configured `iskeyword` rules and their parsed form.
    iskeyword: (Option<String>, IsKeyword),
    /// The last text copy mode put on the clipboard (Godot's `copied`) and
    /// how many copies it made, so automation can tell repeated texts apart.
    copied: Option<String>,
    copies: u64,
    /// Copy mode or Quick Select asked for the output held since freezing the screen.
    refresh: bool,
    /// Output is waiting behind copy mode; its status line says so.
    pub held_output: bool,
    /// Copy-mode overlay state at the last operation, for automation.
    view: Value,
    held: BTreeSet<String>,
    /// The displayed top row is partly scrolled off (a fractional scroll
    /// the VT's whole-row viewport rounds up to). The caller sets it
    /// before `start`; `start` consumes it.
    pub(crate) viewport_clipped: bool,
    /// Explicit navigation supersedes an animation even at a scroll boundary.
    pub(crate) viewport_requested: bool,
}
#[derive(Default)]
pub struct Effect {
    pub copy: Option<String>,
    pub paste: bool,
}
impl Controller {
    pub fn mode(&self) -> Option<&'static str> {
        if self.quick.is_some() {
            Some("quick_select")
        } else if let Some(copy) = &self.copy {
            Some(if copy.wants_text() { "search" } else { "copy_mode" })
        } else if self.navigation.active {
            Some("search")
        } else {
            None
        }
    }
    pub fn modal_action(&mut self, vt: &mut Terminal<'_, '_>, action: &str) -> Result<Effect> {
        let mut result = Effect::default();
        match action {
            "cancel" => self.cancel(),
            "ignore" => {}
            "refresh" if self.quick.is_some() => self.refresh = true,
            "copy" | "accept" => {
                result.copy = if let Some(q) = &self.quick {
                    q.current.and_then(|i| q.matches.get(i)).and_then(|m| m.select_text(vt))
                } else {
                    Some(selected(vt)?)
                };
                if action == "accept" {
                    self.cancel();
                }
            }
            "clear" | "backspace" => {
                if let Some(q) = self.quick.as_mut() {
                    if action == "clear" {
                        q.input.clear();
                    } else {
                        q.input.pop();
                    }
                } else if let Some(mut query) = self.navigation.query.clone() {
                    if action == "clear" {
                        query.clear();
                    } else {
                        query.pop();
                    }
                    self.navigation.search(vt, &query);
                }
            }
            "next" | "down" | "previous" | "up" if self.quick.is_some() => {
                let delta = if matches!(action, "next" | "down") { 1 } else { -1 };
                step_quick(self.quick.as_mut().unwrap(), vt, delta);
            }
            "next" | "previous" => self.navigation.step(if action == "next" { 1 } else { -1 }),
            "page_up" | "page_down" if self.quick.is_some() => {
                page_quick(self.quick.as_mut().unwrap(), vt, action == "page_up")?;
            }
            // Cursor actions belong to copy mode, which routes them itself.
            _ => {}
        }
        if self.navigation.active {
            self.navigation.select(vt);
        }
        Ok(result)
    }
    pub fn active(&self) -> bool {
        self.navigation.active || self.quick.is_some() || self.copy.is_some()
    }
    /// Copy mode and Quick Select read a still screen, as tmux copy mode does.
    pub fn frozen(&self) -> bool {
        self.copy.is_some() || self.quick.is_some()
    }
    /// Whether Vim copy mode (including its interactive search prompt) is open.
    pub fn copy_active(&self) -> bool {
        self.copy.is_some()
    }
    /// Apply configured Neovim `iskeyword` rules (comma-joined) to copy mode.
    /// Invalid rules fall back to Neovim's defaults.
    pub fn set_iskeyword(&mut self, rules: &str) {
        if self.iskeyword.0.as_deref() == Some(rules) {
            return;
        }
        match IsKeyword::parse(rules) {
            Ok(keyword) => {
                if let Some(copy) = self.copy.as_mut() {
                    copy.set_iskeyword(keyword.clone());
                }
                self.iskeyword = (Some(rules.into()), keyword);
            }
            Err(_) => self.reset_iskeyword(),
        }
    }
    /// Restore Neovim's default `iskeyword` rules for copy mode.
    pub fn reset_iskeyword(&mut self) {
        if self.iskeyword.0.is_none() {
            return;
        }
        let keyword = IsKeyword::default();
        if let Some(copy) = self.copy.as_mut() {
            copy.set_iskeyword(keyword.clone());
        }
        self.iskeyword = (None, keyword);
    }
    /// Whether a frozen mode asked to apply held output.
    pub fn take_refresh(&mut self) -> bool {
        std::mem::take(&mut self.refresh)
    }
    /// After held output was applied: copy mode and Quick Select re-read the
    /// screen they started on, or close when the application switched screens.
    pub fn refresh_frozen(&mut self, vt: &mut Terminal<'_, '_>) {
        match self.copy.as_mut() {
            Some(copy) if copy.screen() == vt.active_screen().ok() => copy.refresh(vt),
            Some(_) => self.end_copy(vt),
            None => {}
        }
        if let Some(screen) = self.quick.as_ref().map(|q| q.screen) {
            if Some(screen) == vt.active_screen().ok() {
                self.quick = self
                    .quick_preferences
                    .pattern()
                    .ok()
                    .and_then(|pattern| {
                        QuickSelect::find(
                            vt,
                            pattern.as_ref(),
                            false,
                            &self.quick_preferences.alphabet,
                        )
                        .ok()
                    });
            } else {
                self.quick = None;
            }
        }
        self.sync_view(vt);
    }
    /// A pointer press moves the copy cursor to a viewport cell.
    pub fn copy_place(&mut self, vt: &mut Terminal<'_, '_>, column: u16, row: u16) -> bool {
        let Some(copy) = self.copy.as_mut() else {
            return false;
        };
        copy.place(vt, column, row);
        self.sync_view(vt);
        true
    }
    /// The wheel scrolls the frozen screen and keeps the copy cursor visible.
    pub fn copy_scroll(&mut self, vt: &mut Terminal<'_, '_>, lines: i64) -> bool {
        let Some(copy) = self.copy.as_mut() else {
            return false;
        };
        copy.scroll_view(vt, lines);
        self.sync_view(vt);
        true
    }
    fn copy_status(&self) -> Option<String> {
        let copy = self.copy.as_ref()?;
        let mut status = copy.status();
        if self.held_output {
            status.push_str(if copy.wants_text() {
                "  [frozen: new output]"
            } else {
                "  [frozen: new output, r refreshes]"
            });
        }
        Some(status)
    }
    fn end_copy(&mut self, vt: &mut Terminal<'_, '_>) {
        if let Some(copy) = self.copy.take() {
            copy.finish(vt);
        }
        self.view = Value::Null;
    }
    fn sync_view(&mut self, vt: &Terminal<'_, '_>) {
        self.view = match &self.copy {
            Some(copy) => copy::view(copy, vt, vt.rows().unwrap_or(1), vt.cols().unwrap_or(1)),
            None => Value::Null,
        };
    }
    fn copy_effect(&mut self, vt: &mut Terminal<'_, '_>, effect: CopyEffect) -> Effect {
        let mut result = Effect::default();
        match effect {
            CopyEffect::None => {}
            CopyEffect::Exit => self.end_copy(vt),
            CopyEffect::Copy { text, exit } => {
                self.copied = Some(text.clone());
                self.copies += 1;
                result.copy = Some(text);
                if exit {
                    self.end_copy(vt);
                }
            }
            CopyEffect::Refresh => self.refresh = true,
        }
        self.sync_view(vt);
        result
    }
    /// Copy mode takes Vim keys directly; a configured modal binding overrides
    /// one key with a named action, as in Godot's `modal_key`.
    fn copy_key(&mut self, vt: &mut Terminal<'_, '_>, value: &Value) -> Effect {
        let Some(copy) = self.copy.as_mut() else {
            return Effect::default();
        };
        let text = copy.wants_text();
        let action = match value["modal_action"].as_str() {
            Some("unbound") => None,
            Some(action) => Some(action.to_owned()),
            None if copy::copy_chord(value) => Some(if text { "copy" } else { "accept" }.into()),
            None => None,
        };
        let effect = match action.as_deref() {
            Some("ignore") => CopyEffect::None,
            Some(action) => copy.action(vt, action),
            None => copy::input(value, text, true).map_or(CopyEffect::None, |input| copy.key(vt, input)),
        };
        self.copy_effect(vt, effect)
    }
    /// Typed text without key codes (input methods, multi-character events).
    fn copy_text(&mut self, vt: &mut Terminal<'_, '_>, text: &str) -> Effect {
        let mut result = Effect::default();
        for c in text.chars().filter(|c| !c.is_control()) {
            let Some(copy) = self.copy.as_mut() else {
                break;
            };
            let effect = copy.key(vt, CopyInput::char(c));
            let effect = self.copy_effect(vt, effect);
            if effect.copy.is_some() {
                result.copy = effect.copy;
            }
        }
        result
    }
    /// Paint copy mode into the viewport snapshot (rows from the VT viewport).
    pub fn decorate(&self, vt: &Terminal<'_, '_>, frame: &mut Frame, rows: u16) {
        // The terminal's own cursor hides while quick select labels the screen.
        if self.quick.is_some() {
            frame.cursor.clear();
        }
        if let Some(copy) = &self.copy {
            let selection = selection_rows(vt).unwrap_or_default();
            copy::decorate(copy, vt, frame, rows, &selection, &self.copy_status().unwrap_or_default());
        }
    }
    pub fn status(&self) -> String {
        if let Some(q) = &self.quick {
            format!(
                "Quick select: {} · type a label to copy; uppercase pastes · Esc closes",
                q.input
            )
        } else if let Some(status) = self.copy_status() {
            status
        } else if self.navigation.active {
            format!("{} · Esc closes", self.navigation.status())
        } else {
            String::new()
        }
    }
    pub fn snapshot(&self) -> Value {
        let mut copy = self.view.clone();
        if let Some(fields) = copy.as_object_mut() {
            fields.insert("status".into(), json!(self.copy_status()));
            fields.insert("held_output".into(), json!(self.held_output));
        }
        json!({"active":self.active(),"mode":self.mode(),"copy":copy,"copied":self.copied,"copies":self.copies,"status":self.status(),"query":self.navigation.query,"matches":self.navigation.matches.len(),"current":self.navigation.current,"quick":self.quick.as_ref().map(|q|q.matches.iter().map(|m|json!({"text":m.text,"label":m.label,"bounds":m.bounds().map(|(a,b)|[[a.x as u32,a.y],[b.x as u32,b.y]])})).collect::<Vec<_>>())})
    }
    pub fn holds(&self, key: &str) -> bool {
        self.held.contains(&key.to_ascii_lowercase())
    }
    /// Drop every mode without touching the VT (it is being replaced).
    pub fn cancel(&mut self) {
        self.navigation = Navigation::default();
        self.quick = None;
        self.copy = None;
        self.refresh = false;
        self.view = Value::Null;
    }
    /// A pointer press closes search and Quick Select; copy mode owns the
    /// pointer in its own pane and stays open, as in Godot.
    pub fn cancel_transient(&mut self) {
        self.navigation = Navigation::default();
        self.quick = None;
    }
    pub fn start(
        &mut self,
        vt: &mut Terminal<'_, '_>,
        command: &str,
        query: &str,
    ) -> Result<Effect> {
        let clipped = std::mem::take(&mut self.viewport_clipped);
        self.viewport_requested = matches!(command,
            "previous_prompt" | "next_prompt" | "scroll_top" | "scroll_bottom" | "scroll_page_up" | "scroll_page_down"
        );
        // An interactive search starts at the copy-mode prompt. A supplied
        // query below selects text directly for callers that already have it.
        let open_search = command == "search" && query.is_empty();
        if command == "copy_mode" || open_search {
            self.cancel_transient();
            let fresh = self.copy.is_none();
            if fresh {
                let cursor = (vt.cursor_x()?, vt.cursor_y()?);
                self.copy = Some(CopyMode::new(vt, cursor));
            }
            if let Some(copy) = self.copy.as_mut() {
                copy.set_iskeyword(self.iskeyword.1.clone());
                if open_search {
                    copy.open_search(vt, false, fresh);
                }
            }
            self.sync_view(vt);
            return Ok(Effect::default());
        }
        self.end_copy(vt);
        self.cancel();
        let mut result = Effect::default();
        match command {
            "search" => self.navigation.search(vt, query),
            "quick_select" => {
                self.quick = Some(QuickSelect::find(
                    vt,
                    self.quick_preferences.pattern()?.as_ref(),
                    false,
                    &self.quick_preferences.alphabet,
                )?);
                vt.set_selection(None)?;
            }
            "copy_last_output" => {
                if graffitty_terminal_core::navigation::last_output(vt) {
                    result.copy = Some(selected(vt)?);
                }
            }
            "previous_prompt" | "next_prompt" => {
                let previous = command == "previous_prompt";
                // A prompt half scrolled off the top is the previous one:
                // the whole-row viewport already starts at it, so stay and
                // let the caller's rounding bring it fully into view.
                if !(previous && clipped && top_is_prompt(vt)?) {
                    graffitty_terminal_core::protocol::jump_prompt(vt, if previous { -1 } else { 1 });
                }
            }
            "scroll_page_up" => vt.scroll_viewport(ScrollViewport::Delta(-(vt.rows()? as isize))),
            "scroll_page_down" => vt.scroll_viewport(ScrollViewport::Delta(vt.rows()? as isize)),
            "scroll_top" => vt.scroll_viewport(ScrollViewport::Top),
            "scroll_bottom" => vt.scroll_viewport(ScrollViewport::Bottom),
            "cancel" => {}
            _ => bail!("Unknown terminal tool {command}"),
        }
        if self.navigation.active {
            self.navigation.select(vt);
        }
        Ok(result)
    }
    fn screen_changed(&self, vt: &Terminal<'_, '_>) -> bool {
        let screen = vt.active_screen().ok();
        self.copy.as_ref().is_some_and(|c| c.screen() != screen)
            || self.navigation.active && self.navigation.screen != screen
            || self
                .quick
                .as_ref()
                .is_some_and(|q| Some(q.screen) != screen)
    }
    pub fn text(&mut self, vt: &mut Terminal<'_, '_>, text: &str) -> Result<Effect> {
        let mut result = Effect::default();
        if self.screen_changed(vt) {
            self.cancel();
            return Ok(result);
        }
        if self.copy.is_some() {
            return Ok(self.copy_text(vt, text));
        }

        if let Some(mut query) = self
            .navigation
            .query
            .clone()
            .filter(|_| self.navigation.active)
        {
            ensure!(query.len() + text.len() <= 4096, "Search query is too long");
            query.extend(text.chars().filter(|c| !c.is_control()));
            self.navigation.search(vt, &query);
            self.navigation.select(vt);
        } else if let Some(q) = self.quick.as_mut() {
            if q.input.len() < 64 {
                q.input.extend(text.chars().filter(|c| !c.is_control()));
            }
            if let Some((index, paste)) = q.selected() {
                result.copy = q.matches[index].select_text(vt);
                result.paste = paste;
                self.quick = None;
            }
        }
        Ok(result)
    }
    pub fn key(&mut self, vt: &mut Terminal<'_, '_>, value: &Value) -> Result<(bool, Effect)> {
        let key = value["key"].as_str().context("Missing key")?;
        let lower = key.to_ascii_lowercase();
        let released = value["action"] == "key_release";
        // A screen switch invalidates the modal target. The event that discovers
        // that switch still belongs to the mode, so never forward it to the PTY.
        if self.screen_changed(vt) {
            self.cancel();
            if released {
                self.held.remove(&lower);
            } else {
                self.held.insert(lower);
            }
            return Ok((true, Effect::default()));
        }
        if released {
            return Ok((self.held.remove(&lower) || self.active(), Effect::default()));
        }
        let ctrl = value["ctrl"] == true;
        let alt = value["alt"] == true;
        let meta = value["meta"] == true;
        let shift = value["shift"] == true;
        if !self.active() {
            let command = if ctrl && shift && !alt && !meta {
                match lower.as_str() {
                    "f" => Some("search"),
                    "x" => Some("copy_mode"),
                    "o" => Some("copy_last_output"),
                    " " | "space" => Some("quick_select"),
                    _ => None,
                }
            } else {
                None
            };
            let Some(command) = command else {
                return Ok((false, Effect::default()));
            };
            self.held.insert(lower);
            return Ok((true, self.start(vt, command, "")?));
        }
        self.held.insert(lower.clone());
        if self.copy.is_some() {
            return Ok((true, self.copy_key(vt, value)));
        }
        if let Some(action) = value["modal_action"].as_str() {
            if action == "unbound" {
                return Ok((
                    true,
                    if !ctrl && !alt && !meta && key.chars().count() == 1 {
                        self.text(vt, key)?
                    } else {
                        Effect::default()
                    },
                ));
            }
            return Ok((true, self.modal_action(vt, action)?));
        }
        let mut result = Effect::default();
        if key == "Escape" {
            self.cancel();
            return Ok((true, result));
        }
        if let Some(q) = self.quick.as_mut() {
            match key {
                "Backspace" => {
                    q.input.pop();
                }
                _ if ctrl && lower == "u" => q.input.clear(),
                "ArrowUp" | "ArrowDown" | "Enter" => {
                    step_quick(q, vt, if key == "ArrowDown" { 1 } else { -1 });
                }
                "PageUp" | "PageDown" => page_quick(q, vt, key == "PageUp")?,
                _ if !ctrl && !alt && !meta && key.chars().count() == 1 => {
                    result = self.text(vt, key)?
                }
                _ => {}
            }
        } else if let Some(mut query) = self.navigation.query.clone() {
            match key {
                "Enter" | "F3" | "ArrowUp" | "ArrowDown" => self
                    .navigation
                    .step(if shift || key == "ArrowUp" { -1 } else { 1 }),
                _ if lower == "c" && (meta || ctrl && shift) => result.copy = Some(selected(vt)?),
                "Backspace" => {
                    query.pop();
                    self.navigation.search(vt, &query);
                }
                _ if ctrl && lower == "u" => self.navigation.search(vt, ""),
                _ if !ctrl && !alt && !meta && key.chars().count() == 1 => {
                    result = self.text(vt, key)?;
                }
                _ => {}
            }
        }
        if self.navigation.active {
            self.navigation.select(vt);
        }
        Ok((true, result))
    }
}
fn step_quick(q: &mut QuickSelect, vt: &mut Terminal<'_, '_>, delta: isize) {
    if q.matches.is_empty() {
        return;
    }
    let current = q.current.unwrap_or(0).min(q.matches.len() - 1);
    let next = (current as isize + delta).rem_euclid(q.matches.len() as isize) as usize;
    q.current = Some(next);
    if let Some((p, _)) = q.matches[next].bounds() {
        vt.scroll_viewport(ScrollViewport::Row(p.y as usize));
    }
}
fn page_quick(q: &mut QuickSelect, vt: &mut Terminal<'_, '_>, up: bool) -> Result<()> {
    if q.matches.is_empty() {
        return Ok(());
    }
    let current = q.current.unwrap_or(0).min(q.matches.len() - 1);
    let top = vt.scrollbar()?.offset;
    let page = vt.rows()? as u64;
    let next = if up {
        q.matches
            .iter()
            .position(|m| {
                m.bounds().is_some_and(|(s, _)| {
                    (s.y as u64) > top.saturating_sub(page) && (s.y as u64) < top
                })
            })
            .unwrap_or(current.saturating_sub(1))
    } else {
        q.matches
            .iter()
            .position(|m| {
                m.bounds()
                    .is_some_and(|(s, _)| s.y as u64 >= top.saturating_add(page))
            })
            .unwrap_or(current)
    };
    q.current = Some(next);
    if let Some((p, _)) = q.matches[next].bounds() {
        vt.scroll_viewport(ScrollViewport::Row(p.y as usize));
    }
    Ok(())
}
pub fn selected(vt: &Terminal<'_, '_>) -> Result<String> {
    let Some(mut formatter) = Formatter::new_selection(vt)? else { return Ok(String::new()) };
    // Godot's Terminal.copy_selection: soft-wrapped rows keep their line breaks.
    formatter.set_unwrap(false)?.set_trim(true)?;
    let bytes = formatter.format_alloc(None)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
/// Selected cells per viewport row: `[row, start, inclusive end]`.
fn selection_rows(vt: &Terminal<'_, '_>) -> Result<Vec<[u16; 3]>> {
    if vt.selection()?.is_none() {
        return Ok(Vec::new());
    }
    let mut render = RenderState::new()?;
    let view = render.update(vt)?;
    let mut iterator = RowIterator::new()?;
    let mut rows = iterator.update(&view)?;
    let mut spans = vec![];
    let mut y = 0;
    while let Some(row) = rows.next() {
        if let Some(range) = row.selection()? {
            spans.push([y, range.start_x, range.end_x]);
        }
        y += 1;
    }
    Ok(spans)
}
pub fn viewport_decorations(
    vt: &mut Terminal<'_, '_>,
    tools: &Controller,
    visible_rows: u16,
    columns: u16,
    frame_rows: usize,
) -> Result<(Vec<[u16; 3]>, Vec<(u16, u16, u16, String)>)> {
    let offset = vt.scrollbar()?.offset;
    let copy = tools
        .copy
        .as_ref()
        .map(|copy| (copy.flash_active(), copy.cursor_viewport(vt)));
    let mut spans = selection_rows(vt)?;
    // The pane remainder and scroll translation can expose two more rows.
    // Follow the actual frame, including a partial row at integer scroll.
    let extra = frame_rows.saturating_sub(usize::from(visible_rows))
        .min(usize::from(visible_rows)) as u16;
    if extra > 0 && vt.selection()?.is_some() {
        vt.scroll_viewport(ScrollViewport::Delta(extra as isize));
        let tail = selection_rows(vt);
        vt.scroll_viewport(ScrollViewport::Row(offset as usize));
        for [row, start, end] in tail? {
            if row >= visible_rows - extra {
                spans.push([row.saturating_add(extra), start, end]);
            }
        }
    }
    if let Some((flash, cursor)) = copy {
        copy::mask_spans(flash, cursor, visible_rows.saturating_sub(1), &mut spans);
    }
    // Pins remain safe after output/reflow, but labels from the other screen
    // must never decorate unrelated current content. Input closes that mode.
    let labels = if tools.screen_changed(vt) {
        vec![]
    } else {
        tools
            .quick
            .as_ref()
            .map(|q| {
                q.segments(
                    offset,
                    visible_rows.saturating_add(extra),
                    columns,
                )
            })
            .unwrap_or_default()
    };
    Ok((spans, labels))
}

/// Whether the viewport's top row starts an OSC 133 prompt.
fn top_is_prompt(vt: &Terminal<'_, '_>) -> Result<bool> {
    Ok(graffitty_terminal_core::protocol::starts_prompt(vt, vt.scrollbar()?.offset as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five OSC 133 commands in a 3-row grid; the viewport's top at `row`.
    fn prompts_at(row: usize) -> (Terminal<'static, 'static>, Vec<usize>) {
        let mut vt = graffitty_terminal_core::new_vt(20, 3, 1024 * 1024).unwrap();
        for i in 0..5 {
            vt.vt_write(format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{i}\r\n\x1b]133;C\x07out{i}\r\n\x1b]133;D;0\x07").as_bytes());
        }
        let rows = graffitty_terminal_core::protocol::prompt_rows(&vt);
        vt.scroll_viewport(ScrollViewport::Row(rows[row]));
        (vt, rows)
    }

    fn top(vt: &Terminal<'_, '_>) -> usize {
        vt.scrollbar().unwrap().offset as usize
    }

    /// A fractional scroll rounds the viewport up to the
    /// prompt half hidden at the top. Previous Prompt shows that prompt
    /// instead of skipping to the one before it.
    #[test]
    fn previous_prompt_snaps_to_a_prompt_clipped_at_the_top() {
        let (mut vt, rows) = prompts_at(3);
        let mut tools = Controller::default();
        tools.viewport_clipped = true;
        tools.start(&mut vt, "previous_prompt", "").unwrap();
        assert_eq!(top(&vt), rows[3], "the clipped prompt stays at the top");
        assert!(!tools.viewport_clipped, "start consumes the flag");
        // Fully shown now: the next press steps back one prompt.
        tools.start(&mut vt, "previous_prompt", "").unwrap();
        assert_eq!(top(&vt), rows[2]);
    }

    #[test]
    fn a_clipped_row_that_is_not_a_prompt_steps_back_as_before() {
        let (mut vt, rows) = prompts_at(3);
        vt.scroll_viewport(ScrollViewport::Delta(1));
        assert!(!rows.contains(&top(&vt)));
        let mut tools = Controller::default();
        tools.viewport_clipped = true;
        tools.start(&mut vt, "previous_prompt", "").unwrap();
        assert_eq!(top(&vt), rows[3]);
        // Next Prompt is unaffected by the clipped top.
        let (mut vt, rows) = prompts_at(1);
        tools.viewport_clipped = true;
        tools.start(&mut vt, "next_prompt", "").unwrap();
        assert_eq!(top(&vt), rows[2]);
    }
    #[test]
    fn quick_patterns_reuse_compilation_across_panes_and_revalidate_settings() {
        use std::rc::Rc;
        let mut settings = QuickPreferences::default();
        let first = settings.pattern().unwrap();
        settings.alphabet = "xy".into();
        assert!(Rc::ptr_eq(&first, &settings.pattern().unwrap()));
        settings.alphabet = "xx".into();
        assert!(settings.validate().is_err());
        settings.alphabet = "xy".into();
        settings.defaults = false;
        let empty = settings.pattern().unwrap();
        assert!(!Rc::ptr_eq(&first, &empty));
        settings.patterns.push("(".into());
        assert!(settings.validate().is_err());
        settings.patterns.clear();
        assert!(Rc::ptr_eq(&empty, &settings.pattern().unwrap()));
    }

    #[test]
    fn custom_quick_patterns_and_alphabet_drive_real_vt_matches() {
        let mut vt = vt();
        vt.vt_write(b"ISSUE-421 ISSUE-783 https://example.test/ignored");
        let preferences = QuickPreferences {
            patterns: vec![r"ISSUE-(\d+)".into()],
            defaults: false,
            alphabet: "xy".into(),
        };
        preferences.validate().unwrap();
        let mut controller = Controller {
            quick_preferences: preferences.clone(),
            ..Default::default()
        };
        controller.start(&mut vt, "quick_select", "").unwrap();
        let matches = &controller.quick.as_ref().unwrap().matches;
        assert_eq!(
            matches.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["421", "783"]
        );
        assert!(
            matches
                .iter()
                .all(|m| m.label.chars().all(|c| c == 'x' || c == 'y'))
        );
        let label = matches[0].label.to_uppercase();
        let effect = controller.text(&mut vt, &label).unwrap();
        assert_eq!(effect.copy.as_deref(), Some("421"));
        assert!(effect.paste);
        let mut invalid = preferences;
        invalid.alphabet = "aa".into();
        assert!(invalid.validate().is_err());
        invalid.alphabet = "ab".into();
        invalid.patterns = vec!["[".into()];
        assert!(invalid.validate().is_err());
    }
    fn vt() -> Terminal<'static, 'static> {
        graffitty_terminal_core::new_vt(24, 4, 100).unwrap()
    }
    #[test]
    fn remapped_modal_actions_change_selection_without_typing() {
        let mut vt = vt();
        vt.vt_write(b"abcd\r\nword");
        let mut controller = Controller::default();
        controller.start(&mut vt, "copy_mode", "").unwrap();
        controller.copy_place(&mut vt, 3, 0);
        let (_, effect) = controller
            .key(
                &mut vt,
                &json!({"action":"key","key":"q","modal_action":"left"}),
            )
            .unwrap();
        assert_eq!(controller.view["cursor"], json!([2, 0, false]));
        assert!(effect.copy.is_none() && controller.mode() == Some("copy_mode"));
        assert!(
            controller
                .key(&mut vt, &json!({"action":"key_release","key":"q"}))
                .unwrap()
                .0
        );
        controller.start(&mut vt, "search", "word").unwrap();
        controller
            .key(
                &mut vt,
                &json!({"action":"key","key":"x","modal_action":"clear"}),
            )
            .unwrap();
        assert_eq!(controller.navigation.query.as_deref(), Some(""));
        controller
            .key(
                &mut vt,
                &json!({"action":"key","key":"a","modal_action":"unbound"}),
            )
            .unwrap();
        assert_eq!(controller.navigation.query.as_deref(), Some("a"));
    }

    #[test]
    fn interactive_find_accepts_the_first_match_at_its_start_cell() {
        let mut vt = vt();
        vt.vt_write(b"echo 4242\r\n4242\r\n");
        let mut tools = Controller::default();
        tools.start(&mut vt, "search", "").unwrap();
        tools.text(&mut vt, "4242").unwrap();
        assert_eq!(tools.mode(), Some("search"));
        assert!(tools.status().contains("[1/2]"));
        let (handled, _) = tools.key(&mut vt, &json!({"action":"key","key":"Enter"})).unwrap();
        assert!(handled);
        assert_eq!(tools.mode(), Some("copy_mode"));
        assert_eq!(tools.view["cursor"], json!([5, 0, false]));
    }

    #[test]
    fn search_and_copy_mode_never_encode_modal_keys() {
        let mut vt = vt();
        vt.vt_write(b"needle first\r\nneedle second\r\n");
        let mut c = Controller::default();
        c.start(&mut vt, "search", "needle").unwrap();
        assert_eq!(c.navigation.matches.len(), 2);
        assert_eq!(selected(&vt).unwrap(), "needle");
        let (handled, _) = c
            .key(&mut vt, &json!({"action":"key","key":"ArrowUp"}))
            .unwrap();
        assert!(handled);
        assert_eq!(c.navigation.current, 0);
        c.key(&mut vt, &json!({"action":"key","key":"Escape"}))
            .unwrap();
        assert!(!c.active());
        assert!(
            c.key(&mut vt, &json!({"action":"key_release","key":"Escape"}))
                .unwrap()
                .0
        );
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert!(c.active());
        let mut e = Effect::default();
        for key in ["k", "k", "0", "v", "e", "y"] {
            (_, e) = c.key(&mut vt, &json!({"action":"key","key":key})).unwrap();
        }
        assert_eq!(e.copy.as_deref(), Some("needle"));
        assert!(!c.active());
    }
    #[test]
    fn terminal_reset_retires_modal_pins_and_preserves_consumed_releases() {
        let mut old = vt();
        old.vt_write(b"https://example.test\r\n");
        let mut c = Controller::default();
        c.start(&mut old, "quick_select", "").unwrap();
        c.key(&mut old, &json!({"action":"key","key":"Backspace"}))
            .unwrap();
        // The reset hook runs before replacing the VT, dropping all tracked refs.
        c.cancel();
        let mut replacement = vt();
        drop(old);
        assert!(!c.active());
        assert!(c.quick.is_none());
        assert!(c.navigation.matches.is_empty());
        assert!(
            c.key(
                &mut replacement,
                &json!({"action":"key_release","key":"Backspace"})
            )
            .unwrap()
            .0
        );
    }
    #[test]
    fn screen_transition_consumes_modal_key_release_and_ime_text() {
        let mut vt = vt();
        vt.vt_write(b"needle");
        let mut c = Controller::default();
        c.start(&mut vt, "search", "needle").unwrap();
        vt.vt_write(b"\x1b[?1049h");
        assert!(
            c.key(&mut vt, &json!({"action":"key","key":"x"}))
                .unwrap()
                .0
        );
        assert!(!c.active());
        assert!(
            c.key(&mut vt, &json!({"action":"key_release","key":"x"}))
                .unwrap()
                .0
        );
        c.start(&mut vt, "quick_select", "").unwrap();
        vt.vt_write(b"\x1b[?1049l");
        let effect = c.text(&mut vt, "IMEmustnotpaste").unwrap();
        assert!(!c.active());
        assert!(effect.copy.is_none() && !effect.paste);
    }
    #[test]
    fn copy_mode_starts_inside_the_selected_history_viewport() {
        let mut vt = vt();
        for _ in 0..10 {
            vt.vt_write(b"history\r\n");
        }
        vt.scroll_viewport(ScrollViewport::Top);
        let top = vt.scrollbar().unwrap().offset;
        let mut c = Controller::default();
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(vt.scrollbar().unwrap().offset, top);
        assert!(c.view["cursor"][1].as_u64().is_some_and(|row| row < 4));
    }
    #[test]
    fn selection_covers_every_visible_bottom_row_during_scroll() {
        use graffitty_terminal_core::vt::{
            selection::Selection,
            terminal::{Point, PointCoordinate},
        };
        let mut vt = vt();
        for _ in 0..12 {
            vt.vt_write(b"selected text\r\n");
        }
        let tools = Controller::default();
        for (scroll, height, count) in [(3., 4., 0), (3., 4.5, 1), (2.25, 4.75, 2)] {
            vt.scroll_viewport(ScrollViewport::Bottom);
            vt.scroll_viewport(ScrollViewport::Delta(-(f32::ceil(scroll) as isize)));
            let top = vt.scrollbar().unwrap().offset;
            let at = |x, row| vt.grid_ref(Point::Screen(PointCoordinate {
                x, y: top as u32 + row,
            })).unwrap();
            let selection = Selection::new(at(3, 5), at(0, 2), false);
            vt.set_selection(Some(&selection)).unwrap();
            let extra = crate::mirror::extra_rows(height, 4, scroll);
            assert_eq!(extra, count);
            let (spans, _) = viewport_decorations(&mut vt, &tools, 4, 24, 4 + extra).unwrap();
            assert_eq!(vt.scrollbar().unwrap().offset, top);
            assert_eq!(spans.len(), 2 + count, "{spans:?}");
            if count == 2 {
                assert_eq!(spans.last(), Some(&[5, 0, 3]));
            }
        }
    }

    #[test]
    fn replacing_then_clearing_selection_retires_every_highlighted_row() {
        use graffitty_terminal_core::vt::{
            selection::Selection,
            terminal::{Point, PointCoordinate},
        };
        for (scroll, rows) in [(0, 4), (6, 5)] {
            let mut vt = vt();
            for _ in 0..16 {
                vt.vt_write(b"abcdefghijklmnop\r\n");
            }
            vt.scroll_viewport(ScrollViewport::Delta(-scroll));
            let top = vt.scrollbar().unwrap().offset as u32;
            let tools = Controller::default();
            let cell = |x, row| Point::Screen(PointCoordinate { x, y: top + row });
            let a = vt.grid_ref(cell(1, 0)).unwrap();
            let b = vt.grid_ref(cell(6, rows as u32 - 1)).unwrap();
            vt.set_selection(Some(&Selection::new(a, b, false))).unwrap();
            let spans = viewport_decorations(&mut vt, &tools, 4, 24, rows).unwrap().0;
            assert_eq!(spans.len(), rows);
            let a = vt.grid_ref(cell(2, 1)).unwrap();
            let b = vt.grid_ref(cell(4, 1)).unwrap();
            vt.set_selection(Some(&Selection::new(a, b, false))).unwrap();
            assert_eq!(viewport_decorations(&mut vt, &tools, 4, 24, rows).unwrap().0, vec![[1, 2, 4]]);
            vt.set_selection(None).unwrap();
            assert!(viewport_decorations(&mut vt, &tools, 4, 24, rows).unwrap().0.is_empty());
            assert_eq!(vt.scrollbar().unwrap().offset as u32, top);
        }
    }

    #[test]
    fn fractional_bottom_row_keeps_selection_and_quick_label() {
        use graffitty_terminal_core::vt::{
            selection::Selection,
            terminal::{Point, PointCoordinate},
        };
        let mut vt = vt();
        for _ in 0..7 {
            vt.vt_write(b"earlier\r\n");
        }
        vt.vt_write(b"https://example.test");
        let mut c = Controller::default();
        c.start(&mut vt, "quick_select", "").unwrap();
        vt.scroll_viewport(ScrollViewport::Bottom);
        vt.scroll_viewport(ScrollViewport::Delta(-1));
        let y = vt.scrollbar().unwrap().offset as u32 + 4;
        let a = vt
            .grid_ref(Point::Screen(PointCoordinate { x: 0, y }))
            .unwrap();
        let b = vt
            .grid_ref(Point::Screen(PointCoordinate { x: 3, y }))
            .unwrap();
        vt.set_selection(Some(&Selection::new(a, b, false)))
            .unwrap();
        let (spans, labels) = viewport_decorations(&mut vt, &c, 4, 24, 5).unwrap();
        assert!(spans.contains(&[4, 0, 3]), "{spans:?}");
        assert!(labels.iter().any(|(row, _, _, _)| *row == 4), "{labels:?}");
    }
    #[test]
    fn quick_select_accept_copies_the_current_match() {
        let mut vt = vt();
        vt.vt_write(b"https://example.test\r\n");
        let mut c = Controller::default();
        c.start(&mut vt, "quick_select", "").unwrap();
        let effect = c.modal_action(&mut vt, "accept").unwrap();
        assert_eq!(effect.copy.as_deref(), Some("https://example.test"));
        assert!(c.quick.is_none());
    }

    #[test]
    fn quick_select_refresh_modal_action_requests_held_output_refresh() {
        let mut vt = vt();
        vt.vt_write(b"https://example.test\r\n");
        let mut c = Controller::default();
        c.start(&mut vt, "quick_select", "").unwrap();
        let (consumed, effect) = c
            .key(
                &mut vt,
                &json!({"action":"key_press","key":"r","ctrl":true,"modal_action":"refresh"}),
            )
            .unwrap();
        assert!(consumed);
        assert!(effect.copy.is_none() && !effect.paste);
        assert_eq!(c.mode(), Some("quick_select"));
        assert!(c.take_refresh());
        assert!(!c.take_refresh());

        c.start(&mut vt, "search", "example").unwrap();
        c.modal_action(&mut vt, "refresh").unwrap();
        assert!(!c.take_refresh());
    }

    #[test]
    fn quick_select_page_actions_and_fallback_keys_update_current_match() {
        let mut vt = graffitty_terminal_core::new_vt(32, 4, 1024 * 1024).unwrap();
        let lines = [
            "https://page0a.test", // 0
            "https://page0b.test", // 1
            "pad",                 // 2
            "pad",                 // 3
            "pad",                 // 4
            "https://page1.test",  // 5
            "pad",                 // 6
            "pad",                 // 7
            "pad",                 // 8
            "pad",                 // 9
            "pad",                 // 10
            "https://page2a.test", // 11
            "https://page2b.test", // 12
            "pad",                 // 13
            "https://page3.test",  // 14
            "pad",                 // 15
            "pad",                 // 16
            "pad",                 // 17
        ];
        vt.vt_write(lines.join("\r\n").as_bytes());
        let mut c = Controller::default();
        c.start(&mut vt, "quick_select", "").unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(5));
        assert_eq!(top(&vt), 14);

        c.modal_action(&mut vt, "page_up").unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(3));
        assert_eq!(top(&vt), 11);
        let copied = c.modal_action(&mut vt, "copy").unwrap();
        assert_eq!(copied.copy.as_deref(), Some("https://page2a.test"));

        c.modal_action(&mut vt, "next").unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(4));
        assert_eq!(top(&vt), 12);

        // Fallback PageUp/PageDown keys without modal_action also page matches.
        vt.scroll_viewport(ScrollViewport::Bottom);
        c.start(&mut vt, "quick_select", "").unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(5));
        c.key(&mut vt, &json!({"action":"key","key":"PageUp"})).unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(3));
        assert_eq!(top(&vt), 11);
        c.key(&mut vt, &json!({"action":"key","key":"PageUp"})).unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(2));
        assert_eq!(top(&vt), 5);
        c.key(&mut vt, &json!({"action":"key","key":"PageUp"})).unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(1));
        assert_eq!(top(&vt), 1);
        c.key(&mut vt, &json!({"action":"key","key":"PageUp"})).unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(0));
        assert_eq!(top(&vt), 0);

        c.key(&mut vt, &json!({"action":"key","key":"PageDown"})).unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(2));
        assert_eq!(top(&vt), 5);
        c.modal_action(&mut vt, "page_down").unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(3));
        assert_eq!(top(&vt), 11);
        let accepted = c.modal_action(&mut vt, "accept").unwrap();
        assert_eq!(accepted.copy.as_deref(), Some("https://page2a.test"));
        assert!(c.quick.is_none());
    }

    #[test]
    fn quick_select_up_and_down_modal_actions_step_matches() {
        let mut vt = graffitty_terminal_core::new_vt(32, 4, 1024 * 1024).unwrap();
        let lines = [
            "https://first.test",
            "pad",
            "pad",
            "pad",
            "https://second.test",
            "pad",
            "pad",
            "pad",
            "https://third.test",
        ];
        vt.vt_write(lines.join("\r\n").as_bytes());
        let mut c = Controller::default();
        c.start(&mut vt, "quick_select", "").unwrap();
        assert_eq!(c.quick.as_ref().unwrap().current, Some(2));

        let (consumed, effect) = c
            .key(
                &mut vt,
                &json!({"action":"key_press","key":"k","modal_action":"up"}),
            )
            .unwrap();
        assert!(consumed);
        assert!(effect.copy.is_none() && !effect.paste);
        assert_eq!(c.quick.as_ref().unwrap().current, Some(1));
        assert_eq!(c.quick.as_ref().unwrap().input, "");
        assert_eq!(top(&vt), 4);

        let (consumed, _) = c
            .key(
                &mut vt,
                &json!({"action":"key_press","key":"j","modal_action":"down"}),
            )
            .unwrap();
        assert!(consumed);
        assert_eq!(c.quick.as_ref().unwrap().current, Some(2));

        let (consumed, _) = c
            .key(
                &mut vt,
                &json!({"action":"key_press","key":"j","modal_action":"down"}),
            )
            .unwrap();
        assert!(consumed);
        assert_eq!(c.quick.as_ref().unwrap().current, Some(0));
        assert_eq!(top(&vt), 0);

        let effect = c.modal_action(&mut vt, "accept").unwrap();
        assert_eq!(effect.copy.as_deref(), Some("https://first.test"));
        assert!(c.quick.is_none());
    }

    #[test]
    fn quick_select_reuses_labels_and_uppercase_paste() {
        let mut vt = vt();
        vt.vt_write(b"https://example.test\r\n");
        let mut c = Controller::default();
        c.start(&mut vt, "quick_select", "").unwrap();
        let label = c.quick.as_ref().unwrap().matches[0].label.to_uppercase();
        let e = c.text(&mut vt, &label).unwrap();
        assert_eq!(e.copy.as_deref(), Some("https://example.test"));
        assert!(e.paste);
        assert!(!c.active());
    }
    fn keys(c: &mut Controller, vt: &mut Terminal<'_, '_>, keys: &str) -> Effect {
        let mut last = Effect::default();
        for key in keys.chars() {
            let (_, effect) = c
                .key(vt, &json!({"action":"key","key":key.to_string()}))
                .unwrap();
            if effect.copy.is_some() {
                last = effect;
            }
        }
        last
    }
    #[test]
    fn godot_copy_mode_motions_objects_search_and_flash() {
        let mut vt = graffitty_terminal_core::new_vt(40, 6, 100).unwrap();
        vt.vt_write(b"alpha beta.gamma\r\nsecond line\r\n");
        let mut c = Controller::default();
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(c.mode(), Some("copy_mode"));
        assert!(c.frozen());
        assert!(c.copy_active());
        assert_eq!(keys(&mut c, &mut vt, "ggwviwy").copy.as_deref(), Some("beta"));
        assert!(!c.active() && c.copied.as_deref() == Some("beta"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        keys(&mut c, &mut vt, "gg");
        c.key(&mut vt, &json!({"action":"key","key":"v","ctrl":true})).unwrap();
        assert_eq!(keys(&mut c, &mut vt, "jly").copy.as_deref(), Some("al\nse"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        keys(&mut c, &mut vt, "/line");
        assert_eq!(c.mode(), Some("search"));
        assert!(c.status().starts_with("/line  [1/1]"), "{}", c.status());
        c.key(&mut vt, &json!({"action":"key","key":"Enter"})).unwrap();
        assert_eq!(c.mode(), Some("copy_mode"));
        assert_eq!(keys(&mut c, &mut vt, "ygn").copy.as_deref(), Some("line"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        keys(&mut c, &mut vt, "ggs");
        assert!(c.view["flash_active"] == true);
        keys(&mut c, &mut vt, "sec");
        let labels = c.view["labels"].as_array().unwrap().clone();
        assert_eq!(labels.len(), 1, "{labels:?}");
        let label = labels[0]["label"].as_str().unwrap().to_owned();
        c.text(&mut vt, &label).unwrap();
        assert_eq!(c.mode(), Some("copy_mode"));
        assert_eq!(keys(&mut c, &mut vt, "yiw").copy.as_deref(), Some("second"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        c.set_iskeyword("@,48-57,_,192-255,.");
        assert_eq!(keys(&mut c, &mut vt, "ggwyiw").copy.as_deref(), Some("beta.gamma"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        c.reset_iskeyword();
        assert_eq!(keys(&mut c, &mut vt, "ggwyiw").copy.as_deref(), Some("beta"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        keys(&mut c, &mut vt, "ggviw");
        let (_, effect) = c
            .key(&mut vt, &json!({"action":"key","key":"c","meta":true}))
            .unwrap();
        assert_eq!(effect.copy.as_deref(), Some("alpha"), "Cmd+C accepts like Godot");
        assert!(!c.active());
    }
    #[test]
    fn copy_mode_paints_godot_overlay_into_the_frame() {
        let mut vt = vt();
        vt.vt_write(b"needle one\r\nhay\r\nneedle two");
        let mut c = Controller::default();
        c.start(&mut vt, "copy_mode", "").unwrap();
        keys(&mut c, &mut vt, "gg0w");
        let mut frame =
            graffitty_terminal_core::screen::snapshot(&vt, 24, 4, false).unwrap();
        c.decorate(&vt, &mut frame, 4);
        assert!(frame.cursor.is_empty(), "The terminal cursor hides");
        let cell = |frame: &Frame, row: usize, column: u16| {
            frame.lines[row].iter().find(|cell| cell.0 == column).cloned()
        };
        let cursor = cell(&frame, 0, 7).unwrap();
        assert_eq!((cursor.3.as_str(), cursor.4.as_str()), ("#000000", "#40c8e0"));
        let status: String = frame.lines[3].iter().map(|cell| cell.2.as_str()).collect();
        assert!(status.starts_with("COPY  1/"), "{status}");
        assert!(frame.lines[3].iter().all(|cell| cell.4 == "#0d0d0d"));
        keys(&mut c, &mut vt, "gg0*");
        let mut frame =
            graffitty_terminal_core::screen::snapshot(&vt, 24, 4, false).unwrap();
        c.decorate(&vt, &mut frame, 4);
        assert_eq!(cell(&frame, 0, 0).unwrap().4, "#e5c07b", "Other matches are gold");
        assert_eq!(cell(&frame, 2, 1).unwrap().4, "#ff9e3b", "The current match is orange");
        assert_eq!(cell(&frame, 2, 0).unwrap().4, "#40c8e0", "The cursor paints over it");
        keys(&mut c, &mut vt, "gg0s");
        keys(&mut c, &mut vt, "need");
        let mut frame =
            graffitty_terminal_core::screen::snapshot(&vt, 24, 4, false).unwrap();
        c.decorate(&vt, &mut frame, 4);
        let hay = cell(&frame, 1, 0).unwrap();
        assert!(hay.5 & 4 != 0 && hay.3 != frame.foreground, "Flash dims other text");
        let matched = cell(&frame, 0, 0).unwrap();
        assert_eq!(matched.4, "#12161e", "A light match keeps a dark backing");
        let labels = c.view["labels"].as_array().unwrap();
        let label = &labels[0];
        let at = cell(&frame, label["row"].as_u64().unwrap() as usize,
            label["column"].as_u64().unwrap() as u16).unwrap();
        assert_eq!((at.2.as_str(), at.4.as_str()), (label["label"].as_str().unwrap(), "#ffcc33"));
    }

    #[test]
    fn copy_mode_flash_dims_truecolor_rows_keeps_readable_match_contrast_and_restores_on_miss() {
        fn parse_rgb(hex: &str) -> [u8; 3] {
            let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
            [(value >> 16) as u8, (value >> 8) as u8, value as u8]
        }
        fn contrast(fg: &str, bg: &str) -> f32 {
            let lum = |hex: &str| {
                let lin = |c: u8| {
                    let c = f32::from(c) / 255.;
                    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
                };
                let [r, g, b] = parse_rgb(hex);
                0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
            };
            let (a, b) = (lum(fg), lum(bg));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        }
        let cell = |frame: &Frame, row: usize, column: u16| {
            frame.lines[row].iter().find(|cell| cell.0 == column).cloned().unwrap()
        };

        let mut vt = graffitty_terminal_core::new_vt(40, 6, 100).unwrap();
        vt.vt_write(
            b"\x1b[38;2;255;40;40mneedle\r\n\
              \x1b[38;2;40;255;40mhaystack\r\n\
              \x1b[38;2;40;40;255mneedle\x1b[0m\r\n",
        );

        let original = graffitty_terminal_core::screen::snapshot(&vt, 40, 6, false).unwrap();
        assert_eq!(cell(&original, 0, 0).3, "#ff2828");
        assert_eq!(cell(&original, 1, 0).3, "#28ff28");
        assert_eq!(cell(&original, 2, 0).3, "#2828ff");

        let mut c = Controller::default();
        c.start(&mut vt, "copy_mode", "").unwrap();
        keys(&mut c, &mut vt, "s");
        assert_eq!(c.mode(), Some("search"));
        assert_eq!(c.view["flash_active"], true);

        // Before typing, every colored row is dimmed to neutral gray with faint flag set.
        let mut dimmed = graffitty_terminal_core::screen::snapshot(&vt, 40, 6, false).unwrap();
        let default_bg = dimmed.background.clone();
        c.decorate(&vt, &mut dimmed, 6);
        for (row, len) in [(0usize, 6u16), (1, 8), (2, 6)] {
            for col in 0..len {
                let ch = cell(&dimmed, row, col);
                let [r, g, b] = parse_rgb(&ch.3);
                assert!(r == g && g == b, "row {row} col {col} must dim to neutral gray, got {}", ch.3);
                assert_eq!(ch.4, default_bg);
                assert!(ch.5 & 4 != 0, "row {row} col {col} must set faint flag while dimmed");
            }
        }

        // Typing "needle" preserves original red/blue ink with readable contrast backing,
        // keeps nonmatching green text gray, and assigns two distinct jump labels.
        keys(&mut c, &mut vt, "needle");
        let mut matches = graffitty_terminal_core::screen::snapshot(&vt, 40, 6, false).unwrap();
        c.decorate(&vt, &mut matches, 6);
        for col in 0..6u16 {
            let red = cell(&matches, 0, col);
            assert_eq!((red.3.as_str(), red.4.as_str(), red.5 & 4), ("#ff2828", "#12161e", 0));
            assert!(contrast(&red.3, &red.4) > 4.5, "red match contrast must exceed 4.5");

            let blue = cell(&matches, 2, col);
            assert_eq!((blue.3.as_str(), blue.4.as_str(), blue.5 & 4), ("#2828ff", "#e6ebf5", 0));
            assert!(contrast(&blue.3, &blue.4) > 4.5, "dark blue match needs light backing for >4.5 contrast");
        }
        for col in 0..8u16 {
            let hay = cell(&matches, 1, col);
            let [r, g, b] = parse_rgb(&hay.3);
            assert!(r == g && g == b && hay.5 & 4 != 0, "nonmatching row 1 must stay dimmed gray");
        }
        let labels = c.view["labels"].as_array().unwrap();
        assert_eq!(labels.len(), 2, "both matches must have jump labels: {labels:?}");
        let l0 = labels[0]["label"].as_str().unwrap();
        let l1 = labels[1]["label"].as_str().unwrap();
        assert_ne!(l0, l1, "jump labels must be distinct");
        for label in labels {
            let at = cell(
                &matches,
                label["row"].as_u64().unwrap() as usize,
                label["column"].as_u64().unwrap() as u16,
            );
            assert_eq!((at.2.as_str(), at.3.as_str(), at.4.as_str()), (label["label"].as_str().unwrap(), "#000000", "#ffcc33"));
        }

        // A mismatching character immediately exits Flash and restores all three rows' ANSI colors.
        keys(&mut c, &mut vt, "!");
        assert_eq!(c.mode(), Some("copy_mode"));
        assert_eq!(c.view["flash_active"], false);
        let mut restored = graffitty_terminal_core::screen::snapshot(&vt, 40, 6, false).unwrap();
        c.decorate(&vt, &mut restored, 6);
        for (row, len, expected_fg) in [(0usize, 6u16, "#ff2828"), (1, 8, "#28ff28"), (2, 6, "#2828ff")] {
            for col in 0..len {
                let ch = cell(&restored, row, col);
                assert_eq!((ch.3.as_str(), ch.5 & 4), (expected_fg, 0), "row {row} col {col} must restore original ink");
            }
        }
    }

    #[test]
    fn godot_copy_mode_hangul_jamo_wordmotion_flash_and_surround_prompts() {
        fn press(c: &mut Controller, vt: &mut Terminal<'_, '_>, seq: &str) -> Effect {
            let mut last = Effect::default();
            for ch in seq.chars() {
                let (consumed, effect) = c
                    .key(vt, &json!({"action": "key", "key": ch.to_string()}))
                    .unwrap();
                assert!(consumed, "copy-mode key {ch:?} must not leak to the PTY");
                if effect.copy.is_some() {
                    last = effect;
                }
            }
            last
        }

        let mut vt = graffitty_terminal_core::new_vt(40, 6, 100).unwrap();
        vt.vt_write(b"alpha beta.gamma\r\nsecond line\r\n");
        let mut c = Controller::default();

        // Hangul layout jamo keys ("ㅏㅛㅛ" -> "kyy") resolve via physical QWERTY positions.
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ㅏㅛㅛ").copy.as_deref(), Some("second line"));
        assert!(!c.active());

        // Reset screen for iskeyword, visual surround, Space wordmotion, Hangul find, Flash, and surround operators.
        vt.vt_write("\x1bcfoo-bar camelCase 한글 까치 가방\r\nfoo.bar foo+bar\r\n".as_bytes());
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggyiw").copy.as_deref(), Some("foo"));

        c.set_iskeyword("@,48-57,_,192-255,-");
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggviwS\"").copy.as_deref(), Some("\"foo-bar\""));
        assert!(!c.active());

        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggviwS(").copy.as_deref(), Some("( foo-bar )"));
        assert!(!c.active());

        // Escape cancels surround wrapping while keeping the visual selection intact.
        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggviwS");
        let (consumed, _) = c.key(&mut vt, &json!({"action": "key", "key": "Escape"})).unwrap();
        assert!(consumed);
        assert_eq!(press(&mut c, &mut vt, "y").copy.as_deref(), Some("foo-bar"));

        // Space wordmotion splits configured keywords and camelCase.
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "gg wyi w").copy.as_deref(), Some("bar"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggw wyi w").copy.as_deref(), Some("Case"));

        // Hangul jamo sequence "ㅎㅎ3ㄹㄱㅍㅑㅈㅛ" ("gg3frviwy") finds r -> 글 -> 까 and copies "까치".
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ㅎㅎ3ㄹㄱㅍㅑㅈㅛ").copy.as_deref(), Some("까치"));

        // Flash s: Hangul commit, two-set continuation reservation, literal punctuation, cancel, miss, and ys.
        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggs");
        assert_eq!(c.mode(), Some("search"));
        assert_eq!(c.view["flash_active"], true);
        c.text(&mut vt, "한글").unwrap();
        let (consumed, _) = c.key(&mut vt, &json!({"action": "key", "key": "Enter"})).unwrap();
        assert!(consumed);
        assert_eq!(press(&mut c, &mut vt, "viwy").copy.as_deref(), Some("한글"));

        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggs");
        c.text(&mut vt, "gk").unwrap();
        let hangul_labels = c.view["labels"].as_array().unwrap().clone();
        assert_eq!(hangul_labels.len(), 1);
        assert_ne!(hangul_labels[0]["label"].as_str().unwrap().to_ascii_lowercase(), "s");
        c.text(&mut vt, "s").unwrap();
        c.key(&mut vt, &json!({"action": "key", "key": "Enter"})).unwrap();
        assert_eq!(press(&mut c, &mut vt, "viwy").copy.as_deref(), Some("한글"));

        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggs");
        c.text(&mut vt, "foo.").unwrap();
        let labels = c.view["labels"].as_array().unwrap().clone();
        assert_eq!(labels.len(), 1);
        assert_eq!((labels[0]["row"].as_u64(), labels[0]["column"].as_u64()), (Some(1), Some(4)));
        let label = labels[0]["label"].as_str().unwrap().to_owned();
        assert_ne!(label.to_ascii_lowercase(), "b");
        c.text(&mut vt, &label).unwrap();
        assert_eq!(c.mode(), Some("copy_mode"));
        assert_eq!(press(&mut c, &mut vt, "yiW").copy.as_deref(), Some("foo.bar"));

        // Escape cancels s and restores the original cursor; a miss also exits s and restores the cursor.
        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggs");
        c.text(&mut vt, "한").unwrap();
        c.key(&mut vt, &json!({"action": "key", "key": "Escape"})).unwrap();
        assert_eq!(c.mode(), Some("copy_mode"));
        assert_eq!(press(&mut c, &mut vt, "yiw").copy.as_deref(), Some("foo-bar"));

        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggs");
        c.text(&mut vt, "없").unwrap();
        assert_eq!(c.mode(), Some("copy_mode"));
        assert_eq!(c.view["flash_active"], false);
        assert_eq!(press(&mut c, &mut vt, "yiw").copy.as_deref(), Some("foo-bar"));

        // ys + flash label, ySiw], ySS), cs]{, cst", and VS< tag prompt.
        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggys");
        c.text(&mut vt, "camel").unwrap();
        let targets = c.view["labels"].as_array().unwrap().clone();
        assert_eq!(targets.len(), 1);
        let jump = targets[0]["label"].as_str().unwrap().to_owned();
        assert_eq!(c.text(&mut vt, &jump).unwrap().copy.as_deref(), Some("foo-bar"));

        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggySiw]").copy.as_deref(), Some("[foo-bar]"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggySS)").copy.as_deref(), Some("(foo-bar camelCase 한글 까치 가방)"));

        vt.vt_write(b"\x1bc[Hello] <em>x</em>\r\n");
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggcs]{").copy.as_deref(), Some("{ Hello }"));
        c.start(&mut vt, "copy_mode", "").unwrap();
        assert_eq!(press(&mut c, &mut vt, "ggfxcst\"").copy.as_deref(), Some("\"x\""));
        c.start(&mut vt, "copy_mode", "").unwrap();
        press(&mut c, &mut vt, "ggVS<");
        assert_eq!(c.mode(), Some("search"), "VS< opens a text prompt for tag entry");
        let tag_effect = c.text(&mut vt, "p class=\"important\">").unwrap();
        assert_eq!(
            tag_effect.copy.as_deref(),
            Some("<p class=\"important\">\n  [Hello] <em>x</em>\n</p>"),
        );
        assert!(!c.active());
    }
}
