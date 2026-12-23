use super::*;

#[derive(Default)]
pub(super) struct PaneFind {
    open: bool,
    page: Option<u64>,
    /// The query, edited like a LineEdit.
    pub(super) field: crate::address_field::Field,
    pub(super) history: crate::address_field::History,
    pub(super) scroll: std::rc::Rc<std::cell::Cell<f32>>,
    pub(super) bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub(super) font_size: std::cell::Cell<Pixels>,
}

#[derive(Default)]
pub struct Find {
    /// Per-pane open find bars.
    pub(super) panes: BTreeMap<u64, PaneFind>,
    /// The pane whose find bar currently has keyboard focus.
    pub focused: Option<u64>,
    /// Where the in-app Cut/Copy/Paste menu opened.
    pub(super) menu: Option<(u64, Point<Pixels>)>,
    /// Empty fallback when no find bar is focused.
    pub(super) empty_field: crate::address_field::Field,
    pub(super) empty_history: crate::address_field::History,
}
impl Find {
    pub fn has_focus(&self, id: u64) -> bool {
        self.focused == Some(id) && self.panes.get(&id).is_some_and(|p| p.open)
    }

    pub(super) fn field(&self, id: Option<u64>) -> &crate::address_field::Field {
        id.and_then(|id| self.panes.get(&id)).map_or(&self.empty_field, |p| &p.field)
    }

    pub(super) fn history(&self, id: Option<u64>) -> &crate::address_field::History {
        id.and_then(|id| self.panes.get(&id)).map_or(&self.empty_history, |p| &p.history)
    }

    /// Bars to close: their pane shows another page now (`true`), or is gone
    /// (`false`). `page` gives a live pane's page.
    fn stale(&self, page: impl Fn(u64) -> Option<Option<u64>>) -> Vec<(u64, bool)> {
        self.panes
            .iter()
            .filter_map(|(&id, pane)| match page(id) {
                None => Some((id, false)),
                Some(page) => (pane.open && page != pane.page).then_some((id, true)),
            })
            .collect()
    }

    pub(super) fn entry_mut(&mut self, id: u64) -> (&mut crate::address_field::Field, &mut crate::address_field::History) {
        let pane = self.panes.entry(id).or_default();
        (&mut pane.field, &mut pane.history)
    }
}
fn is_passthrough_shortcut(k: &Keystroke, cmd: bool, is_macos: bool) -> bool {
    (cmd && matches!(k.key.as_str(), "l" | "w" | "t" | "r"))
        || (is_macos && cmd && matches!(k.key.as_str(), "[" | "]"))
        || (!cmd && !k.modifiers.alt && k.key == "f5")
        || (!is_macos
            && k.modifiers.alt
            && !cmd
            && !k.modifiers.shift
            && matches!(k.key.as_str(), "left" | "right"))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FindClickAction {
    FocusFind(u64),
    ClearAddress,
    ClickPane(u64),
    FocusDesktop,
}

fn focus_find_field_actions(id: u64, mut apply: impl FnMut(FindClickAction)) {
    apply(FindClickAction::FocusFind(id));
    apply(FindClickAction::ClearAddress);
    apply(FindClickAction::ClickPane(id));
    apply(FindClickAction::FocusDesktop);
}

impl Desktop {
    /// Focuses `id`'s find field while activating the pane and restoring GPUI
    /// desktop focus (required because the field stops mouse-down propagation).
    fn focus_find_field(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        focus_find_field_actions(id, |action| match action {
            FindClickAction::FocusFind(id) => self.find.focused = Some(id),
            FindClickAction::ClearAddress => self.address = Default::default(),
            FindClickAction::ClickPane(id) => self.click_pane(id, cx),
            FindClickAction::FocusDesktop => self.focus.focus(window, cx),
        });
    }

    fn find_request(
        &mut self,
        id: u64,
        step: bool,
        backward: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let text = self.find.panes.get(&id).map_or("", |p| p.field.text.as_str()).to_owned();
        if text.is_empty() {
            self.browser_command(id, "find-stop", json!({"clear_selection":true}), cx)
        } else {
            self.browser_command(
                id,
                "find",
                json!({"text":text,"find_next":step,"backward":backward}),
                cx,
            )
        }
    }
    /// ChromiumFindBar.close: the bar hides while retaining its query text,
    /// and its focused pane's page takes the keys again (WorkspacePane._focus_chromium_page).
    fn close_find(&mut self, id: u64, cx: &mut Context<Self>) -> Result<()> {
        let was_open = self
            .find
            .panes
            .get_mut(&id)
            .is_some_and(|p| std::mem::replace(&mut p.open, false));
        if self.find.focused == Some(id) {
            self.find.focused = None;
        }
        if self.find.menu.is_some_and(|(pane, _)| pane == id) {
            self.find.menu = None;
        }
        if !was_open {
            return Ok(());
        }
        self.browser_command(id, "find-stop", json!({}), cx)
    }
    /// ChromiumFindBar._query_changed: each edit searches again at once.
    pub(super) fn find_edited(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.find.panes.get(&id).is_some_and(|p| p.open) {
            let r = self.find_request(id, false, false, cx);
            self.result(r, cx);
        }
    }
    pub fn find_key(
        &mut self,
        id: u64,
        k: &Keystroke,
        action: input::KeyAction,
        cmd: bool,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let Some(meta) = self.metadata.get(&id) else { return Ok(false) };
        let page = meta["state"]["chromiumId"].as_u64();
        let next = (!cmd && !k.modifiers.alt && k.key == "f3")
            || (cmd && !k.modifiers.alt && k.key == "g");
        if next || (cmd && !k.modifiers.alt && !k.modifiers.shift && k.key == "f") {
            if action == input::KeyAction::Press {
                self.address = Default::default();
                let pane = self.find.panes.entry(id).or_default();
                let was_open = pane.open && pane.page == page;
                pane.open = true;
                pane.page = page;
                // ChromiumFindBar.open: the previous query, selected.
                if !next || !was_open {
                    pane.field.select_all();
                }
                let has_query = !pane.field.text.is_empty();
                self.find.focused = Some(id);
                if has_query {
                    self.find_request(id, next, k.modifiers.shift, cx)?;
                }
            }
            return Ok(true);
        }
        let open = self.find.panes.get(&id).is_some_and(|p| p.open && p.page == page);
        if !open || self.find.focused != Some(id) {
            return Ok(false);
        }
        if is_passthrough_shortcut(k, cmd, cfg!(target_os = "macos")) {
            if action == input::KeyAction::Press {
                self.close_find(id, cx)?;
            }
            return Ok(false);
        }
        if action == input::KeyAction::Release {
            return Ok(true);
        }
        match k.key.as_str() {
            "escape" => self.close_find(id, cx)?,
            "enter" => self.find_request(id, true, k.modifiers.shift, cx)?,
            _ => {
                self.field_key((id, crate::browser_field::BrowserField::Find), k, cx);
            }
        }
        Ok(true)
    }
    /// ChromiumFindBar: the top-right of the page, 360 pt wide (less in a
    /// narrow pane, which also drops the arrows), field, "active/count", a
    /// divider, then Previous, Next and Close. Sizes scale with the pane.
    pub fn find_bar(&self, id: u64, top: f32, body_width: f32, scale: f32, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.pane_meta(id)["state"];
        let Some(pane_find) = self.find.panes.get(&id).filter(|p| p.open && p.page == state["chromiumId"].as_u64()) else {
            return None;
        };
        let is_focused = self.pane == Some(id) && self.find.focused == Some(id);
        let s = |v: f32| px(v * scale);
        let found = state["findResult"].as_object().filter(|f| !f.is_empty());
        let count = found.and_then(|f| f["count"].as_u64()).unwrap_or(0);
        let searching = !pane_find.field.text.is_empty();
        let missing = searching && found.is_some_and(|f| f["final"] == true) && count == 0;
        let compact = body_width / scale < 260.;
        let margin = if compact { 4. } else { 16. };
        let width = (360f32).min(body_width / scale - margin * 2.).max(if compact { 120. } else { 180. });
        let density = window.scale_factor() * scale;
        // The input method types here while the field has focus.
        let input = is_focused.then(|| self.field_input(gpui::TextInputKind::Text, cx));
        let menu = self.field_menu((id, crate::browser_field::BrowserField::Find), cx);
        let button = |action: u8, kind: &str, label: &str, enabled: bool| {
            let path = match kind {
                "up" => r#"<path d="m4 10 4-4 4 4"/>"#,
                "down" => r#"<path d="m4 6 4 4 4-4"/>"#,
                _ => r#"<path d="m4 4 8 8m0-8-8 8"/>"#,
            };
            let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="none" stroke="#ffffff" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round">{path}</g></svg>"##);
            let ink = graffitty_mods::Color { r: 0xd9 as f32 / 255., g: 0xe1 as f32 / 255., b: 0xef as f32 / 255., a: if enabled { 1. } else { 0.4 } };
            div()
                .id(SharedString::from(format!("find-{id}-{action}")))
                .role(Role::Button)
                .aria_label(self.label(label))
                .tooltip(browser::hint(self.label(label)))
                .size(s(26.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(s(4.))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(gpui::white().opacity(0.10)))
                        .active(|d| d.bg(gpui::white().opacity(0.16)))
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            let r = if action == 2 { ui.close_find(id, cx) } else { ui.find_request(id, true, action == 0, cx) };
                            ui.result(r, cx);
                            cx.notify();
                        }))
                })
                .children(mod_panel::svg_icon(&svg, ink, [16., 16.], density.max(1.), false, cx).map(|image| img(image).size(s(16.))))
        };
        let field = div()
            .id(("find-field", id))
            .flex_1()
            .min_w(s(40.))
            .cursor_text()
            .truncate()
            .text_size(s(13.))
            .text_color(if searching { rgb(0xe1e7f2) } else { gpui::Rgba { a: 0.6, ..rgb(0xe1e7f2) } })
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                // LineEdit: a click places the caret, two select a word, three
                // all. The field takes focus from the address, and its pane
                // takes the workspace focus (WorkspacePane's focus_entered).
                ui.focus_find_field(id, win, cx);
                let look = ui.field_look(id, crate::browser_field::BrowserField::Find);
                if let Some(pane_find) = ui.find.panes.get_mut(&id) {
                    let bounds = pane_find.bounds.get();
                    let x = e.position.x - bounds.origin.x + px(pane_find.scroll.get());
                    let index = crate::browser::field_line(&pane_find.field.text, look, px(13. * scale), false, win).closest_index_for_x(x);
                    pane_find.field.press(index, e.click_count, e.modifiers.shift);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                ui.focus_find_field(id, win, cx);
                let look = ui.field_look(id, crate::browser_field::BrowserField::Find);
                if let Some(pane_find) = ui.find.panes.get_mut(&id)
                    && pane_find.field.selection().is_empty()
                {
                    let bounds = pane_find.bounds.get();
                    let x = e.position.x - bounds.origin.x + px(pane_find.scroll.get());
                    let index = crate::browser::field_line(&pane_find.field.text, look, px(13. * scale), false, win).closest_index_for_x(x);
                    pane_find.field.press(index, 1, false);
                }
                ui.open_field_menu((id, crate::browser_field::BrowserField::Find), e.position, win, cx);
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, win, cx| {
                if e.pressed_button == Some(MouseButton::Left) && ui.find.focused == Some(id) {
                    let look = ui.field_look(id, crate::browser_field::BrowserField::Find);
                    if let Some(pane_find) = ui.find.panes.get_mut(&id) {
                        let bounds = pane_find.bounds.get();
                        let x = e.position.x - bounds.origin.x + px(pane_find.scroll.get());
                        let index = crate::browser::field_line(&pane_find.field.text, look, px(13. * scale), false, win).closest_index_for_x(x);
                        pane_find.field.drag_to(index);
                    }
                    cx.notify();
                }
            }))
            .child(if is_focused {
                let font_size = s(13.);
                pane_find.font_size.set(font_size);
                crate::browser::look_field_text(&pane_find.field, self.field_look(id, crate::browser_field::BrowserField::Find), &pane_find.scroll, &pane_find.bounds, font_size, false, window)
                    .when(!searching, |d| d.child(div().absolute().left_0().top_0().child(self.label("Find in page"))))
                    .children(input)
            } else {
                div().truncate().child(if searching { pane_find.field.text.clone() } else { self.label("Find in page") })
            });
        let mut row = div().flex().items_center().gap(s(4.)).child(field).children(menu);
        if searching {
            let active = found.and_then(|f| f["active"].as_u64()).unwrap_or(0);
            row = row.child(
                div()
                    .flex_none()
                    .text_size(s(12.))
                    .text_color(rgb(if missing { 0xff8a80 } else { 0x8b93a3 }))
                    .child(if found.is_some() { format!("{active}/{count}") } else { String::new() }),
            );
        }
        // VSeparator: a 1 pt line in a 6 pt gap.
        row = row.child(div().flex_none().mx(s(2.5)).w(s(1.)).h(s(18.)).bg(gpui::white().opacity(0.18)));
        if !compact {
            row = row.child(button(0, "up", "Previous match", count > 0)).child(button(1, "down", "Next match", count > 0));
        }
        row = row.child(button(2, "close", "Close find bar", true));
        Some(
            div()
                .absolute()
                .right(s(margin))
                .top(px(top) + s(8.))
                .w(s(width))
                .rounded(s(8.))
                .bg(rgb(0x20242c))
                .shadow(vec![BoxShadow {
                    color: gpui::black().opacity(0.35),
                    offset: point(px(0.), s(2.)),
                    blur_radius: s(8.),
                    spread_radius: px(0.),
                    inset: false,
                }])
                .pl(s(10.))
                .pr(s(6.))
                .py(s(6.))
                .occlude()
                .child(row),
        )
    }

    /// ChromiumFindBar.refresh: find state belongs to one page, so selecting
    /// another tab closes that pane's bar and stops finding.
    pub fn sync_find(&mut self, cx: &mut Context<Self>) {
        let stale = self.find.stale(|id| self.metadata.get(&id).map(|m| m["state"]["chromiumId"].as_u64()));
        for (id, alive) in stale {
            if alive {
                let result = self.close_find(id, cx);
                self.result(result, cx);
            } else {
                self.find.panes.remove(&id);
                if self.find.focused == Some(id) {
                    self.find.focused = None;
                }
                if self.find.menu.is_some_and(|(pane, _)| pane == id) {
                    self.find.menu = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Find, FindClickAction, PaneFind, focus_find_field_actions, is_passthrough_shortcut};
    use gpui::{Keystroke, Modifiers};

    fn key(name: &str, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: name.into(),
            key_char: None,
        }
    }

    #[test]
    fn another_page_closes_only_that_panes_find_bar() {
        let mut find = Find::default();
        for (id, open, page) in [(1, true, 10), (2, true, 20), (3, false, 30), (4, false, 40)] {
            find.panes.insert(id, PaneFind { open, page: Some(page), ..Default::default() });
        }
        let same = |id: u64| Some(Some(id * 10));
        assert_eq!(find.stale(same), []);
        assert_eq!(find.stale(|id| if id == 1 || id == 3 { Some(Some(99)) } else { same(id) }), [(1, true)], "a closed bar stays closed");
        assert_eq!(find.stale(|id| if id == 2 { Some(None) } else { same(id) }), [(2, true)], "its last page is gone");
        assert_eq!(find.stale(|id| if id == 4 { None } else { same(id) }), [(4, false)], "its pane is gone");
    }

    #[test]
    fn find_bar_passes_through_f5_and_non_mac_alt_arrows() {
        let f5 = key("f5", Modifiers::default());
        assert!(is_passthrough_shortcut(&f5, false, true));
        assert!(is_passthrough_shortcut(&f5, false, false));

        let alt = Modifiers { alt: true, ..Default::default() };
        let alt_left = key("left", alt);
        let alt_right = key("right", alt);
        assert!(is_passthrough_shortcut(&alt_left, false, false));
        assert!(is_passthrough_shortcut(&alt_right, false, false));
        assert!(!is_passthrough_shortcut(&alt_left, false, true), "macOS Option+Left moves by word");
        assert!(!is_passthrough_shortcut(&alt_right, false, true), "macOS Option+Right moves by word");

        let alt_shift = Modifiers { alt: true, shift: true, ..Default::default() };
        assert!(!is_passthrough_shortcut(&key("left", alt_shift), false, false));

        // Cmd+[ / Cmd+] pass through for history navigation on macOS only.
        let bracket_left = key("[", Modifiers::default());
        let bracket_right = key("]", Modifiers::default());
        assert!(is_passthrough_shortcut(&bracket_left, true, true));
        assert!(is_passthrough_shortcut(&bracket_right, true, true));
        assert!(!is_passthrough_shortcut(&bracket_left, true, false));
        assert!(!is_passthrough_shortcut(&bracket_right, true, false));
    }

    #[test]
    fn clicking_find_field_activates_pane_and_restores_desktop_focus() {
        let mut actions = Vec::new();
        focus_find_field_actions(42, |action| actions.push(action));
        assert_eq!(
            actions,
            vec![
                FindClickAction::FocusFind(42),
                FindClickAction::ClearAddress,
                FindClickAction::ClickPane(42),
                FindClickAction::FocusDesktop,
            ]
        );
    }
}
