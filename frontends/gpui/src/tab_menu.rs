//! Search workspace tab and pane titles while keeping matching panes under their tab.
use crate::tab_families::StripSlot;
use super::*;
mod ime;
use graffitty_fuzzy_rank::rank;
use graffitty_client_core::programs;
use mod_panel::STRIP_FONT;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    tab: u64,
    pane: Option<u64>,
    /// An empty subtab of `tab`'s family: its slot.
    empty: Option<usize>,
}

struct Row {
    target: Target,
    title: String,
    /// The tab-menu mod's `item` prop, shaped.
    item: Value,
}

#[derive(Clone, Copy)]
enum MenuDrag {
    Search,
    Thumb { press: Pixels, offset: f32, length: f32, max: f32, anchor: f32 },
}

#[derive(Default)]
pub struct TabMenu {
    pub open: bool,
    viewport: Option<Size<Pixels>>,
    drag: Option<MenuDrag>,
    /// The search field, a LineEdit (TabMenu.search): caret, selection,
    /// clipboard and undo.
    field: crate::address_field::Field,
    history: crate::address_field::History,
    /// The field's text scroll and bounds, kept across renders.
    field_scroll: Rc<std::cell::Cell<f32>>,
    field_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// The soft keyboard was raised for this opening (TabMenu.show_below
    /// focuses the search).
    keyboard_raised: bool,
    rows: Vec<Row>,
    selected: Option<usize>,
    hover: Option<usize>,
    wheel_remainder: f32,
    activation: Option<(u64, Target)>,
    /// ChromiumChrome's tab list: the Chromium pane whose page tabs this
    /// menu lists (a row's `tab` is then a page id) instead of workspace tabs.
    pages: Option<u64>,
    /// The Chromium chevron that opened a page list, in window coordinates.
    page_anchor: Bounds<Pixels>,
    /// The chevron that opens the menu, in window coordinates.
    pub anchor: Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// Rows one PageUp/PageDown moves: the list height over the row height.
    page: std::cell::Cell<usize>,
    /// Re-reads the open menu's rows every second; closing drops it.
    refresher: Option<Task<()>>,
    /// TabListRows' pixel scroll: a finger moves the list, the highlight
    /// following; keys and wheels reveal their selection.
    scroll: std::cell::Cell<f32>,
    /// The rubber band a finger pulls past either end.
    band: std::cell::RefCell<Option<graffitty_scene_core::scroll::ElasticGesture>>,
    /// The selection the list last revealed: another one is revealed once.
    revealed: std::cell::Cell<Option<usize>>,
    /// Each row's top and height and the list's height, as last laid out.
    layout: std::cell::RefCell<(Vec<(f32, f32)>, f32)>,
    /// TabListRows._scroll_anchor: where the highlight sits in the list
    /// while a finger scrolls it.
    highlight_at: std::cell::Cell<Option<f32>>,
}

fn menu_bounds(viewport: Size<Pixels>, anchor: Bounds<Pixels>, content: f32) -> (Bounds<Pixels>, f32) {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    let inset = 8f32.min(((vw - 1.) * 0.5).max(0.));
    let width = (vw - 2. * inset).min(600.);
    let height = (content + 54.).min(vh * 0.8).ceil().min(vh);
    let x = f32::from(anchor.origin.x).clamp(inset, (vw - width - inset).max(inset));
    let y = (f32::from(anchor.bottom()) + 4.).clamp(0., vh - height);
    (Bounds::new(point(px(x), px(y)), size(px(width), px(height))), (height - 54.).max(0.))
}

/// Seconds on one clock for the menu's rubber band.
fn clock() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

/// TabListRows._scrolled: the row whose centre is nearest `at` (content
/// pixels) among rows laid out as (top, height).
fn nearest_row(rows: &[(f32, f32)], at: f32) -> Option<usize> {
    rows.iter().enumerate()
        .min_by(|(_, a), (_, b)| (a.0 + a.1 * 0.5 - at).abs().total_cmp(&(b.0 + b.1 * 0.5 - at).abs()))
        .map(|(i, _)| i)
}

/// TabListRows.navigate: the next selection for a navigation key, or None
/// for other keys. Up/Down/Tab wrap; pages clamp at the ends.
fn navigate(selected: Option<usize>, rows: usize, key: &str, shift: bool, page: usize) -> Option<usize> {
    if rows == 0 {
        return None;
    }
    let last = rows as isize - 1;
    let current = selected.map_or(-1, |i| i as isize);
    let page = page.max(1) as isize;
    let next = match key {
        "up" if current < 0 => last,
        "down" if current < 0 => 0,
        "tab" if current < 0 => if shift { last } else { 0 },
        "up" => current - 1,
        "down" => current + 1,
        "tab" => current + if shift { -1 } else { 1 },
        "pageup" => return Some((current - page).clamp(0, last) as usize),
        "pagedown" => return Some((current + page).clamp(0, last) as usize),
        _ => return None,
    };
    Some(next.rem_euclid(rows as isize) as usize)
}

/// The tab menu: Button font size, title +2, detail -3 (at least 10).
const FONT_SIZE: f32 = 16.;
/// The search text's line box: it paints with this line height and clips to
/// it, so it must hold the font's full ascent and descent (j, g, y).
const SEARCH_LINE: f32 = 26.;
const PANEL: u32 = 0x20242c;
const FOREGROUND: &str = "#dfdfdf";

pub(super) enum TabIcon {
    /// TabStripNavigation.add_back's ‹ (iOS: back to the server list).
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    Back,
    Chevron,
    Close,
    Plus,
}

impl TabIcon {
    pub(super) fn element(self) -> impl IntoElement {
        self.element_sized(16.)
    }

    /// TabActionStyle.apply: The 16-unit stroked path, drawn as a vector at
    /// the display's resolution (TabStripNavigation's paths).
    pub(super) fn element_sized(self, size: f32) -> gpui::Svg {
        let source = match self {
            Self::Back => concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d=""#, "M10 4 6 8 10 12", r#"" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
            Self::Chevron => concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d=""#, "M4 6 8 10 12 6", r#"" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
            Self::Close => concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d=""#, "M4 4l8 8M12 4l-8 8", r#"" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
            Self::Plus => concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d=""#, "M8 3v10M3 8h10", r#"" fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#),
        };
        svg().path(source).size(px(size)).text_color(gpui::white())
    }
}

fn rank_rows(mut entries: Vec<Row>, headers: BTreeMap<(u64, Option<usize>), usize>, query: &str) -> (Vec<Row>, Option<Target>) {
    let titles: Vec<_> = entries.iter().map(|r| r.title.as_str()).collect();
    let matches = rank(query, &titles, true);
    let preferred = matches.first().map(|m| entries[m.index].target);
    for found in &matches {
        entries[found.index].item["match_indices"] = json!(found.indices);
    }
    let mut order = Vec::new();
    let mut children = BTreeMap::<(u64, Option<usize>), Vec<usize>>::new();
    for found in matches {
        let target = entries[found.index].target;
        let key = (target.tab, target.empty);
        let group = children.entry(key).or_insert_with(|| {
            order.push(key);
            Vec::new()
        });
        if target.pane.is_some() {
            group.push(found.index);
        }
    }
    let mut entries: Vec<_> = entries.into_iter().map(Some).collect();
    let rows = order
        .into_iter()
        .flat_map(|id| {
            std::iter::once(headers[&id]).chain(children.remove(&id).unwrap_or_default())
        })
        .filter_map(|i| entries[i].take())
        .collect();
    (rows, preferred)
}

impl Desktop {
    pub(super) fn check_tab_menu_viewport(&mut self, window: &Window) {
        let menu = &mut self.tab_menu;
        if !window.is_window_active() { menu.drag = None; }
        // Mobile keyboard appearance can resize the viewport during search.
        if menu.open && !cfg!(any(target_os = "ios", target_os = "android"))
            && menu.viewport.replace(window.viewport_size()).is_some_and(|old| old != window.viewport_size())
        {
            menu.open = false;
            menu.drag = None;
        }
    }

    pub(super) fn tab_menu_backdrop(&self, cx: &mut Context<Self>) -> Div {
        div().absolute().inset_0().occlude().on_any_mouse_down(cx.listener(|ui, event: &MouseDownEvent, _, cx| {
            // A left press on the opener toggles the menu closed. Other
            // opener presses are consumed without passing through the popup.
            if event.button == MouseButton::Left || !ui.tab_menu_anchor().contains(&event.position) {
                ui.tab_menu.open = false;
                cx.notify();
            }
            cx.stop_propagation();
        }))
    }

    pub fn toggle_tab_menu(&mut self) {
        let open = !self.tab_menu.open;
        self.tab_menu = TabMenu {
            open,
            anchor: self.tab_menu.anchor.clone(),
            ..Default::default()
        };
        if open {
            self.prefix = false;
            self.palette.open = false;
            self.refresh_tab_menu(true);
        }
    }

    /// ChromiumChrome._populate_tab_menu: the same menu over a Chromium
    /// pane's page tabs, below its chevron.
    pub fn lists_pages(&self, pane: u64) -> bool {
        self.tab_menu.open && self.tab_menu.pages == Some(pane)
    }

    /// Whether the open menu lists workspace tabs (not Chromium pages).
    pub fn lists_workspace_tabs(&self) -> bool {
        self.tab_menu.open && self.tab_menu.pages.is_none()
    }

    /// The control the menu opened below, in window coordinates.
    pub fn tab_menu_anchor(&self) -> Bounds<Pixels> {
        if self.tab_menu.pages.is_some() { self.tab_menu.page_anchor } else { self.tab_menu.anchor.get() }
    }

    pub fn toggle_page_menu(&mut self, pane: u64, anchor: Bounds<Pixels>) {
        let open = !(self.tab_menu.open && self.tab_menu.pages == Some(pane));
        self.tab_menu = TabMenu { open, pages: Some(pane), page_anchor: anchor, anchor: self.tab_menu.anchor.clone(), ..Default::default() };
        if open {
            self.prefix = false;
            self.palette.open = false;
            self.refresh_tab_menu(true);
        }
    }

    /// The page rows of Chromium pane `pane` and its selected page.
    fn page_rows(&self, pane: u64) -> (Vec<Row>, Option<u64>) {
        let pages = self.metadata.get(&pane).and_then(|m| m["state"]["tabs"].as_array()).map(Vec::as_slice).unwrap_or_default();
        page_rows(pages)
    }

    /// TabStripNavigation.configure: while the menu is open, its rows
    /// (titles, resources, agents) are re-read every second, keeping the
    /// highlight.
    pub(crate) fn keep_tab_menu_fresh(&mut self, cx: &mut Context<Self>) {
        if !self.tab_menu.open {
            self.tab_menu.refresher = None;
            return;
        }
        if self.tab_menu.refresher.is_some() {
            return;
        }
        self.tab_menu.refresher = Some(cx.spawn(async move |ui, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let open = ui.update(cx, |ui, cx| {
                ui.refresh_tab_menu(false);
                cx.notify();
                ui.tab_menu.open
            });
            if !open.unwrap_or(false) {
                break;
            }
        }));
    }

    pub fn refresh_tab_menu(&mut self, reset: bool) {
        if !self.tab_menu.open {
            return;
        }
        if reset {
            self.tab_menu.wheel_remainder = 0.;
        }
        let query = self.tab_menu.field.text.trim();
        let previous = self
            .tab_menu
            .selected
            .and_then(|i| self.tab_menu.rows.get(i))
            .map(|r| r.target);
        let hovered = self.tab_menu.hover.filter(|_| !reset).and_then(|i| self.tab_menu.rows.get(i)).map(|r| r.target);
        let mut entries = Vec::new();
        let mut headers = BTreeMap::new();
        let mut active = self.tab;
        if let Some(pane) = self.tab_menu.pages {
            let (rows, selected) = self.page_rows(pane);
            active = selected;
            for row in rows {
                headers.insert((row.target.tab, None), entries.len());
                entries.push(row);
            }
        }
        let slots = if self.tab_menu.pages.is_some() { Vec::new() } else { self.numbered_slots() };
        for (ordinal, &slot) in slots.iter().enumerate() {
            let tab = match slot {
                StripSlot::Tab(tab) => tab,
                StripSlot::Empty(tab, slot) => {
                    // An untitled row for the family's empty Main View.
                    headers.insert((tab, Some(slot)), entries.len());
                    entries.push(Row {
                        target: Target { tab, pane: None, empty: Some(slot) },
                        item: json!({"kind": "tab", "id": tab, "ordinal": ordinal + 1, "title": "-", "show_details": false}),
                        title: "-".to_owned(),
                    });
                    continue;
                }
            };
            headers.insert((tab, None), entries.len());
            let title = self.tab_caption(tab);
            let keys = self.state.layout.tabs[&tab].numbered_keys();
            entries.push(Row {
                target: Target { tab, pane: None, empty: None },
                item: self.tab_item(tab, ordinal + 1, &title, &keys),
                title,
            });
            if query.is_empty() {
                continue;
            }
            for (pane_ordinal, key) in keys.iter().enumerate() {
                let Some(pane) = pane_id::parse(key) else { continue };
                let title = self.pane_title(pane, key, pane_ordinal + 1);
                entries.push(Row {
                    target: Target { tab, pane: Some(pane), empty: None },
                    item: json!({"kind": "pane", "id": tab, "ordinal": ordinal + 1,
                        "pane_key": key, "pane_ordinal": pane_ordinal + 1, "title": title}),
                    title,
                });
            }
        }
        let preferred = if query.is_empty() {
            self.tab_menu.rows = entries;
            match self.shown_slot() {
                Some(StripSlot::Empty(tab, slot)) if active.is_none() => Some(Target { tab, pane: None, empty: Some(slot) }),
                _ => active.map(|tab| Target { tab, pane: None, empty: None }),
            }
        } else {
            let (rows, preferred) = rank_rows(entries, headers, query);
            self.tab_menu.rows = rows;
            preferred
        };
        let rows = &self.tab_menu.rows;
        self.tab_menu.hover = hovered.and_then(|t| rows.iter().position(|r| r.target == t));
        self.tab_menu.selected = previous
            .filter(|_| !reset)
            .and_then(|t| rows.iter().position(|r| r.target == t))
            .or_else(|| preferred.and_then(|t| rows.iter().position(|r| r.target == t)));
    }

    fn choose_tab(&mut self, target: Target, cx: &mut Context<Self>) -> Result<()> {
        if let Some(pane) = self.tab_menu.pages {
            // TabMenu.tab_selected → ChromiumChrome._command("tab-select").
            self.tab_menu.open = false;
            self.browser_command(pane, "tab-select", json!({"chromium_id": target.tab}), cx)?;
            return self.browser_command(pane, "chrome-state", json!({}), cx);
        }
        if self.tab_menu.activation.is_some() {
            return Ok(());
        }
        if let Some(slot) = target.empty {
            self.tab_menu.open = false;
            return self.show_slot(StripSlot::Empty(target.tab, slot), cx);
        }
        if self.state.active == Some(target.tab) {
            return self.finish_tab_choice(target);
        }
        let ticket = self.connection.client.request_async(json!({
            "type": "workspace_edit",
            "expected_revision": self.state.revision,
            "edit": {"op": "activate", "tab": target.tab}
        }))?;
        self.tab_menu.activation = Some((ticket, target));
        self.requests.push((ticket, None));
        Ok(())
    }

    pub(super) fn tab_choice_reply(&mut self, ticket: u64, accepted: bool) -> Result<()> {
        if let Some((pending, target)) = self.tab_menu.activation
            && pending == ticket
        {
            self.tab_menu.activation = None;
            if accepted && self.tab_menu.open && self.visible_tabs().contains(&target.tab) {
                self.finish_tab_choice(target)?;
            }
        }
        Ok(())
    }

    fn finish_tab_choice(&mut self, target: Target) -> Result<()> {
        self.tab_menu.open = false;
        if let Some(pane) = target.pane
            && self.tab_of(&pane_id::address(pane)) == Some(target.tab)
        {
            return self.reveal(pane);
        }
        self.select(Some(target.tab))
    }

    /// TabMenu.show_below focuses the search, which raises a phone's keyboard.
    pub(crate) fn raise_tab_menu_keyboard(&mut self, window: &mut Window) {
        if !self.tab_menu.open || std::mem::replace(&mut self.tab_menu.keyboard_raised, true) {
            return;
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        window.set_soft_keyboard_visible(true);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let _ = window;
    }

    /// Whether a tab-search keystroke goes on to the macOS input method instead
    /// of [`Self::tab_menu_key`]: press-and-hold accents and ASCII-capable input
    /// methods compose printable keys, and their text returns through the
    /// search's input handler (`tab_menu/ime.rs`). The key handler leaves the
    /// event unhandled for it.
    pub(crate) fn tab_search_defers_to_input_method(&self, k: &Keystroke, window: &Window) -> bool {
        cfg!(target_os = "macos")
            && self.tab_menu_ime().is_some()
            && self.focus.is_focused(window)
            && input_method_inserts(k)
    }

    pub fn tab_menu_key(&mut self, k: &Keystroke, action: input::KeyAction, cx: &mut Context<Self>) -> Result<()> {
        match tab_menu_key_op(k, action, self.tab_menu.field.marked.is_some(), !self.tab_menu.rows.is_empty()) {
            TabMenuKeyOp::Ignore => return Ok(()),
            TabMenuKeyOp::FinishComposition => {
                if let Some(changed) = finish_search_composition(&mut self.tab_menu.field, &k.key) {
                    #[cfg(target_os = "macos")]
                    crate::ime::discard_macos_marked_text(cx);
                    if changed {
                        self.refresh_tab_menu(true);
                    }
                    self.held.insert(k.key.clone());
                }
                return Ok(());
            }
            TabMenuKeyOp::Close => self.tab_menu.open = false,
            TabMenuKeyOp::Navigate => {
                let menu = &mut self.tab_menu;
                menu.selected = navigate(menu.selected, menu.rows.len(), &k.key, k.modifiers.shift, menu.page.get());
            }
            TabMenuKeyOp::Choose => {
                if let Some(target) = self
                    .tab_menu
                    .selected
                    .and_then(|i| self.tab_menu.rows.get(i))
                    .map(|r| r.target)
                {
                    self.choose_tab(target, cx)?;
                }
                if self.tab_menu.activation.is_some() {
                    self.held.insert(k.key.clone());
                }
            }
            TabMenuKeyOp::Edit => {
                use crate::address_field::{edit_key, paste, KeyEdit};
                let menu = &mut self.tab_menu;
                let before = menu.field.text.clone();
                match edit_key(&mut menu.field, &mut menu.history, k, cfg!(target_os = "macos")) {
                    KeyEdit::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    KeyEdit::Paste => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            paste(&mut menu.field, &mut menu.history, &text);
                        }
                    }
                    KeyEdit::Done | KeyEdit::Unhandled => {}
                }
                if self.tab_menu.field.text != before {
                    self.refresh_tab_menu(true);
                }
            }
        }
        Ok(())
    }

    /// TerminalHost.pane_title: the pane's own title, else `.N (key)` by its
    /// place in the tab.
    fn pane_title(&self, pane: u64, key: &str, ordinal: usize) -> String {
        pane_label(self.metadata.get(&pane), pane >= pane_id::CHROMIUM_BASE, key, ordinal, &|s| self.label(s))
    }

    /// One tab's row: `get_tab_menu_items` plus `TabListSummary`.
    fn tab_item(&self, tab: u64, ordinal: usize, title: &str, keys: &[String]) -> Value {
        let mut descriptions = Vec::new();
        // TabListSummary.agents: one badge per provider, status and manifest name.
        let mut groups = BTreeMap::<(String, String, String), (u64, Value)>::new();
        let (mut cpu, mut bytes, mut cpus, mut memories) = (0., 0., 0, 0);
        let graph = self.connection.client.graph();
        for (index, key) in keys.iter().enumerate() {
            let pane = pane_id::parse(key);
            let mut description = format!("{key} — {}", pane.map(|p| self.pane_title(p, key, index + 1)).unwrap_or_default());
            if let Some(node) = graph.and_then(|g| g.nodes.iter().find(|n| n.node == *key))
                && let Some(provider) = agent_key(node)
            {
                let mut status = node.extra.get("status").and_then(Value::as_str).unwrap_or("unknown").to_owned();
                if status == "busy" {
                    status = "running".into();
                }
                description = format!("{description} · {} · {}", programs::shown(&provider).name, self.status_label(&status, is_custom(&provider) && node.manifest.is_some()));
                if let Some((provider, manifest)) = summary_identity(node) {
                    let name = manifest.as_ref().map_or_else(String::new, |m| m.name.clone());
                    let manifest = manifest.map_or(Value::Null, |m| serde_json::to_value(m).unwrap_or_default());
                    groups.entry((provider, status, name)).or_insert((0, manifest)).0 += 1;
                }
            }
            descriptions.push(description);
            let sample = pane
                .and_then(|id| self.resource_samples.get(&id))
                .map(|snapshot| &snapshot.sample)
                .filter(|s| s.status == "running");
            if let Some(value) = sample.filter(|s| s.cpu_valid).and_then(|s| s.cpu_percent) {
                cpu += value;
                cpus += 1;
            }
            if let Some(value) = sample.filter(|s| s.memory_valid != Some(false)).and_then(|s| s.memory_current) {
                bytes += value;
                memories += 1;
            }
        }
        let measured = |count: usize, value: String| match count {
            0 => "—".to_owned(),
            n if n < keys.len() => format!("≥ {value}"),
            _ => value,
        };
        let mib = bytes / 1048576.;
        let ram = if mib >= 1024. { format!("{:.2} GiB", mib / 1024.) } else { format!("{mib:.0} MiB") };
        let agents: Vec<Value> = groups
            .into_iter()
            .map(|((provider, status, _), (count, manifest))| json!({"provider": provider, "status": status, "count": count, "manifest": manifest}))
            .collect();
        json!({
            "kind": "tab", "id": tab, "ordinal": ordinal, "title": title,
            "pane_count": keys.len(), "pane_tooltip": descriptions.join("\n"),
            "resources": {"cpu": measured(cpus, format!("{}%", cpu.round())), "ram": measured(memories, ram)},
            "agents": agents,
        })
    }

    /// A stopped custom node is not broken; it no longer takes events.
    fn status_label(&self, status: &str, custom: bool) -> String {
        match status {
            "offline" if custom => self.label("Not receiving"),
            "busy" | "running" => self.label("Running"),
            "idle" => self.label("Done"),
            other => self.label(&capitalize(other)),
        }
    }

    /// `ModService.agent_badge`.
    fn agent_badge(&self, agent: &Value) -> Value {
        use graffitty_client_core::agent_badge::{agent_badge, Look};
        let provider = agent["provider"].as_str().unwrap_or_default();
        let status = agent["status"].as_str().unwrap_or_default();
        let manifest = &agent["manifest"];
        let icon = serde_json::from_value::<graffitty_protocol::graph::Icon>(manifest["icon"].clone()).ok();
        let look = manifest.is_object().then(|| Look { name: manifest["name"].as_str().unwrap_or_default(), icon: icon.as_ref() });
        let mut badge = agent_badge(provider, status, look, &[], &|text| self.label(text));
        badge["count"] = agent["count"].clone();
        badge
    }

    fn row_height(&self, row: &Row, window: &Window) -> f32 {
        let height = |size: f32| {
            let system = window.text_system();
            let id = system.resolve_font(&font(STRIP_FONT));
            f32::from(system.ascent(id, px(size)) + system.descent(id, px(size)).abs())
        };
        let title = height(FONT_SIZE + 2.);
        if row.target.pane.is_some() || row.item["show_details"] == false {
            (title + 16.).ceil()
        } else {
            (title + height((FONT_SIZE - 3.).max(10.)) + 24.).ceil()
        }
    }

    pub fn tab_menu_panel(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let menu = &self.tab_menu;
        let heights: Vec<f32> = menu.rows.iter().map(|row| self.row_height(row, window)).collect();
        let content = if menu.rows.is_empty() { 40. } else { heights.iter().map(|h| h + 2.).sum() };
        let (panel, list) = menu_bounds(window.viewport_size(), self.tab_menu_anchor(), content);
        let w = f32::from(panel.size.width);
        let typical = heights.first().map_or(60., |h| h + 2.);
        menu.page.set(((list / typical) as usize).max(1));
        let tops: Vec<f32> = heights.iter().scan(0., |top, h| { let at = *top; *top += h + 2.; Some(at) }).collect();
        let max = (heights.iter().map(|h| h + 2.).sum::<f32>() - list).max(0.);
        let mut scroll = menu.scroll.get().clamp(0., max);
        // TabListRows.ensure_current_is_visible for a new selection.
        if menu.revealed.get() != menu.selected {
            if let Some(i) = menu.selected.filter(|&i| i < heights.len()) {
                scroll = scroll.max(tops[i] + heights[i] - list).min(tops[i]).clamp(0., max);
            }
            menu.revealed.set(menu.selected);
        }
        let mut pull = 0.;
        if let Some(band) = menu.band.borrow_mut().as_mut() {
            let at = graffitty_scene_core::scroll::Scroller { offset: f64::from(scroll), max: f64::from(max), bounds: f64::from(list) };
            band.tick(clock(), at, true);
            if band.needs_tick() {
                window.request_animation_frame();
            }
            pull = band.elastic.stretch() as f32;
        }
        menu.scroll.set(scroll);
        *menu.layout.borrow_mut() = (tops.iter().copied().zip(heights.iter().copied()).collect(), list);
        let scroll = scroll + pull;
        let row_width = (w - 12.).max(0.);
        let props: Vec<(Value, [f32; 2])> = menu
            .rows
            .iter()
            .zip(&heights)
            .enumerate()
            .map(|(i, (row, &height))| {
                // Resources and agents change while the menu is open; titles and
                // matches stay as the search left them.
                let mut item = row.item.clone();
                if menu.pages.is_none() && row.target.pane.is_none() && row.target.empty.is_none() && let Some(tab) = self.state.layout.tabs.get(&row.target.tab) {
                    let live = self.tab_item(row.target.tab, 0, "", &tab.numbered_keys());
                    for key in ["pane_count", "pane_tooltip", "resources", "agents"] {
                        item[key] = live[key].clone();
                    }
                }
                let badges: Vec<Value> = item["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|agent| self.agent_badge(agent))
                    .collect();
                (json!({"item": item, "badges": badges, "font_size": FONT_SIZE,
                    "foreground": FOREGROUND, "background": format!("#{PANEL:06x}"),
                    "selected": menu.selected == Some(i), "hover": menu.hover == Some(i)}),
                    [row_width, height])
            })
            .collect();
        let elements = self.mod_rows(mod_panel::RowMod::TabMenu, &props, window, cx);
        let focus = self.focus.clone();
        let entity = cx.entity();
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let search_bounds = menu.field_bounds.clone();
        let empty_bounds = menu.field.text.is_empty().then(|| menu.field_bounds.clone());
        let search = div()
            .id("tab-menu-search")
            .relative()
            .cursor_text()
            .on_mouse_down(MouseButton::Left, cx.listener(|ui, e: &MouseDownEvent, window, cx| {
                let menu = &mut ui.tab_menu;
                let index = menu.index_at(e.position.x, window);
                menu.field.press(index, e.click_count, e.modifiers.shift);
                menu.drag = Some(MenuDrag::Search);
                cx.stop_propagation();
                cx.notify();
            }))
            .flex_none()
            .h(px(36.))
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .bg(rgb(0x1c1e21))
            .border_2()
            .border_color(rgb(0xbfa1f2))
            .font_family(STRIP_FONT)
            .text_size(px(FONT_SIZE))
            .child(canvas(move |b, _, _| { if let Some(bounds) = &empty_bounds { bounds.set(b); } }, move |bounds, _, window, cx| {
                // The painted text reserves the clear button's width.
                #[cfg(any(target_os = "ios", target_os = "android"))]
                let bounds = bounds.intersect(&search_bounds.get()).intersect(&window.content_mask().bounds);
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
            }).absolute().size_full())
            .child(if menu.field.text.is_empty() {
                div().text_color(rgb(0x919293)).child(self.label("Search tabs and panes…"))
            } else {
                search_text(&menu.field, &menu.field_scroll, &menu.field_bounds, window)
            })
            .when(!menu.field.text.is_empty(), |d| {
                d.child(
                    div()
                        .id("tab-menu-clear")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .role(gpui::Role::Button)
                        .aria_label(self.label("Clear"))
                        .absolute()
                        .right(px(6.))
                        .cursor_pointer()
                        .text_size(px(FONT_SIZE + 4.))
                        .text_color(rgb(0xcfcfcf))
                        .child("✕")
                        .on_click(cx.listener(|ui, _, _, cx| {
                            let field = &mut ui.tab_menu.field;
                            let before = field.clone();
                            *field = Default::default();
                            ui.tab_menu.history.record(&before, &ui.tab_menu.field);
                            ui.refresh_tab_menu(true);
                            cx.notify();
                        })),
                )
            });
        let mut rows = div().absolute().left_0().right_0().top(px(-scroll)).flex().flex_col().gap(px(2.));
        for (i, (row, element)) in menu.rows.iter().zip(elements).enumerate() {
            let target = row.target;
            let tooltip = props[i].0["item"]["pane_tooltip"].as_str()
                .map_or_else(|| row.title.clone(), |tip| format!("{}\n{tip}", row.title));
            rows = rows.child(
                div()
                    .id(("tab-result", i))
                    .flex_none()
                    .w(px(row_width))
                    .h(px(heights[i]))
                    .children(element)
                    .tooltip(move |_, cx| cx.new(|_| status::Hint(tooltip.clone())).into())
                    .on_hover(cx.listener(move |ui, hovered: &bool, _, cx| {
                        let hover = &mut ui.tab_menu.hover;
                        if *hovered {
                            *hover = Some(i);
                        } else if *hover == Some(i) {
                            *hover = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        let result = ui.choose_tab(target, cx);
                        ui.result(result, cx);
                        cx.notify();
                    })),
            );
        }
        let body = if menu.rows.is_empty() {
            div()
                .h(px(40.))
                .flex()
                .justify_center()
                .font_family(STRIP_FONT)
                .text_size(px(FONT_SIZE))
                .text_color(rgb(0xdfdfdf))
                .child(self.label("No matching tabs or panes"))
        } else {
            let (top, length) = crate::elastic::thumb(list, menu.scroll.get(), max, pull);
            div().relative().flex_1().min_h_0().overflow_hidden().child(rows)
                .child(crate::elastic::indicator(menu.scroll.get(), max, pull))
                .when(max > 0., |d| d.child(
                    div().id("tab-menu-thumb").absolute().right_0().top(px(top)).w(px(10.)).h(px(length)).occlude()
                        .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                            let menu = &mut ui.tab_menu;
                            let offset = menu.scroll.get();
                            let layout = menu.layout.borrow();
                            let anchor = menu.selected.and_then(|i| layout.0.get(i))
                                .map_or(0., |(y, height)| (y + height * 0.5 - offset).clamp(0., list));
                            menu.drag = Some(MenuDrag::Thumb { press: e.position.y, offset, length, max, anchor });
                            menu.band.get_mut().take();
                            cx.stop_propagation();
                            cx.notify();
                        }))
                ))
        };
        let owner = cx.weak_entity();
        let drag = canvas(|_, _, _| (), move |_, _, win, _| {
            let motion = owner.clone();
            win.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture { return; }
                let _ = motion.update(cx, |ui, cx| {
                    let menu = &mut ui.tab_menu;
                    if e.pressed_button != Some(MouseButton::Left) { menu.drag = None; }
                    match menu.drag {
                        None => return,
                        Some(MenuDrag::Search) => {
                            let index = menu.index_at(e.position.x, window);
                            menu.field.drag_to(index);
                        }
                        Some(MenuDrag::Thumb { press, offset, length, max, anchor }) => {
                            let list = menu.layout.borrow().1;
                            let position = crate::elastic::dragged(offset, f32::from(e.position.y - press), list, length, max);
                            menu.scroll.set(position);
                            menu.selected = nearest_row(&menu.layout.borrow().0, position + anchor);
                            menu.revealed.set(menu.selected);
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                });
            });
            win.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    let _ = owner.update(cx, |ui, _| ui.tab_menu.drag = None);
                }
            });
        }).absolute().size_full();
        div()
            .absolute()
            .left(panel.origin.x)
            .top(panel.origin.y)
            .w(panel.size.width)
            .h(panel.size.height)
            .rounded(px(8.))
            .bg(rgb(PANEL))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(search)
            .child(body)
            .child(drag)
            .on_scroll(cx.listener(|ui, event: &ScrollEvent, window, cx| {
                if event.source == ScrollSource::Touch {
                    ui.tab_menu.finger_scroll(event);
                    window.request_animation_frame();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                let menu = &mut ui.tab_menu;
                let delta = -f32::from(event.delta.pixel_delta(px(24.)).y) / 24.;
                if delta * menu.wheel_remainder < 0. {
                    menu.wheel_remainder = 0.;
                }
                menu.wheel_remainder += delta;
                let steps = menu.wheel_remainder.trunc() as isize;
                menu.wheel_remainder -= steps as f32;
                if steps != 0 && !menu.rows.is_empty() {
                    menu.selected = Some(
                        menu.selected
                            .unwrap_or(0)
                            .saturating_add_signed(steps)
                            .min(menu.rows.len() - 1),
                    );
                    cx.notify();
                }
                cx.stop_propagation();
            }))
    }
}

/// The search text: scrolled to keep the caret in view, the selection in
/// UIAccent.SELECTION and a 1 pt caret, as LineEdit draws it.
fn search_text(
    field: &crate::address_field::Field,
    scroll: &Rc<std::cell::Cell<f32>>,
    bounds: &Rc<std::cell::Cell<Bounds<Pixels>>>,
    window: &Window,
) -> Div {
    let text: SharedString = field.text.clone().into();
    let run = TextRun { len: text.len(), font: font(STRIP_FONT), color: rgb(0xdfdfdf).into(), background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(FONT_SIZE), &[run], None);
    let x = |index: usize| f32::from(line.x_for_index(index));
    let caret = x(field.caret);
    // Keep the mask outside the first glyph's left bearing and reserve
    // the clear button's space in layout, including for long queries.
    let width = f32::from(bounds.get().size.width);
    let offset = if width > 0. { crate::address_field::scroll_for(scroll.get(), caret, width, f32::from(line.width)) } else { 0. };
    scroll.set(offset);
    let range = field.selection();
    let (start, end) = (x(range.start), x(range.end));
    let marked = field.marked.clone().map(|r| (x(r.start), x(r.end)));
    let bounds = bounds.clone();
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .mr(px(24.))
        .ml(px(-2.))
        .h(px(SEARCH_LINE))
        .overflow_hidden()
        .child(canvas(move |mut b, _, _| {
            b.origin.x += px(2.);
            b.size.width -= px(2.);
            bounds.set(b);
        }, |_, _, _, _| {}).absolute().size_full())
        .when(!range.is_empty(), |d| {
            d.child(div().absolute().top_0().h_full().left(px(2. + start - offset)).w(px(end - start)).bg(rgb(0x68408d)))
        })
        .child(canvas(|_, _, _| (), move |b, _, window, cx| {
            // Use the same shaped line for the caret and the baseline. A text
            // child inherits the panel's line height and clips descenders.
            let origin = point(b.left() + px(2. - offset), b.top());
            let _ = line.paint(origin, b.size.height, TextAlign::Left, None, window, cx);
        }).absolute().size_full())
        .children(marked.map(|(from, to)| div().absolute().bottom_0().h(px(1.)).left(px(2. + from - offset)).w(px(to - from)).bg(rgb(0xdfdfdf))))
        .child(div().absolute().top_0().h_full().left(px(2. + caret - offset)).w(px(1.)).bg(rgb(0xdfdfdf)))
}

impl TabMenu {
    fn index_at(&self, x: Pixels, window: &Window) -> usize {
        let text: SharedString = self.field.text.clone().into();
        let run = TextRun { len: text.len(), font: font(STRIP_FONT), color: rgb(0xdfdfdf).into(), background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(text, px(FONT_SIZE), &[run], None);
        line.closest_index_for_x(x - self.field_bounds.get().left() + px(self.field_scroll.get()))
    }

    pub(super) fn cancel_activation(&mut self) { self.activation = None; }

    /// TabListRows.touch_navigation: a finger (and the fling after it)
    /// moves the list by pixels, stretching past either end, and the
    /// highlight stays where it was in the list.
    fn finger_scroll(&mut self, event: &ScrollEvent) {
        let Some(gesture) = crate::scroll_bar::scroll_gesture(event.touch_phase, clock()) else { return };
        let (rows, list) = self.layout.borrow().clone();
        let max = (rows.last().map_or(0., |(top, h)| top + h + 2.) - list).max(0.);
        let offset = self.scroll.get().clamp(0., max);
        if gesture.began && !gesture.momentum || self.highlight_at.get().is_none() {
            let selected = self.selected.and_then(|i| rows.get(i));
            self.highlight_at.set(selected.map(|(top, h)| (top + h * 0.5 - offset).clamp(0., list)));
        }
        let band = self.band.get_mut().get_or_insert_with(|| {
            graffitty_scene_core::scroll::ElasticGesture::default()
        });
        let delta = -f32::from(event.delta.pixel_delta(px(16.)).y);
        let position = band.scroll(f64::from(offset), f64::from(max), f64::from(list), f64::from(delta), Some(gesture), clock()) as f32;
        self.scroll.set(position);
        // TabListRows._scrolled: the highlight follows the content.
        if let Some(anchor) = self.highlight_at.get()
            && let Some(nearest) = nearest_row(&rows, position + anchor)
        {
            self.selected = Some(nearest);
            self.revealed.set(self.selected);
        }
    }
}

/// ChromiumChrome page items: each page as a tab row without details,
/// numbered in order; also the selected page.
fn page_rows(pages: &[Value]) -> (Vec<Row>, Option<u64>) {
    let mut selected = None;
    let rows = pages
        .iter()
        .filter_map(|page| page["id"].as_u64().map(|id| (id, page)))
        .enumerate()
        .map(|(index, (id, page))| {
            if page["selected"] == true {
                selected = Some(id);
            }
            let title = page["title"].as_str().unwrap_or_default().to_owned();
            let mut item = page.clone();
            for (key, value) in [("kind", json!("tab")), ("id", json!(id)), ("ordinal", json!(index + 1)),
                ("show_details", json!(false)), ("title", json!(title))] {
                item[key] = value;
            }
            Row { target: Target { tab: id, pane: None, empty: None }, title, item }
        })
        .collect();
    (rows, selected)
}

/// A terminal's title is pinned, built in (translated) or the owner's
/// automatic one; a fallback or empty title shows `.N (key)`.
fn pane_label(meta: Option<&Value>, chromium: bool, key: &str, ordinal: usize, tr: &dyn Fn(&str) -> String) -> String {
    let field = |name: &str| meta.and_then(|m| m[name].as_str()).unwrap_or_default();
    let own = if chromium {
        field("title").to_owned()
    } else if meta.is_some_and(|m| m["title_is_fallback"] == true) {
        String::new()
    } else if !field("pinned_title").is_empty() {
        field("pinned_title").to_owned()
    } else if !field("builtin_title").is_empty() {
        tr(field("builtin_title"))
    } else {
        field("automatic_title").to_owned()
    };
    if own.is_empty() { format!(".{ordinal} ({key})") } else { own.replace('\n', " ") }
}

/// Text a keystroke types without a shortcut modifier.
fn input_method_inserts(k: &Keystroke) -> bool {
    let m = k.modifiers;
    !m.control
        && !m.platform
        && !m.function
        && k.key_char.as_deref().is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabMenuKeyOp {
    Ignore,
    FinishComposition,
    Close,
    Navigate,
    Choose,
    Edit,
}

fn tab_menu_key_op(
    k: &Keystroke,
    action: input::KeyAction,
    composing: bool,
    has_rows: bool,
) -> TabMenuKeyOp {
    if action == input::KeyAction::Release {
        return TabMenuKeyOp::Ignore;
    }
    if composing && matches!(k.key.as_str(), "escape" | "enter") {
        return if action == input::KeyAction::Press {
            TabMenuKeyOp::FinishComposition
        } else {
            TabMenuKeyOp::Ignore
        };
    }
    if (k.modifiers.control || k.modifiers.alt || k.modifiers.platform)
        && matches!(k.key.as_str(), "up" | "down" | "tab" | "pageup" | "pagedown" | "enter")
    {
        return TabMenuKeyOp::Ignore;
    }
    match k.key.as_str() {
        "escape" => {
            if action == input::KeyAction::Press {
                TabMenuKeyOp::Close
            } else {
                TabMenuKeyOp::Ignore
            }
        }
        "up" | "down" | "tab" | "pageup" | "pagedown" if has_rows => TabMenuKeyOp::Navigate,
        "enter" => {
            if action == input::KeyAction::Press {
                TabMenuKeyOp::Choose
            } else {
                TabMenuKeyOp::Ignore
            }
        }
        _ => TabMenuKeyOp::Edit,
    }
}

/// Escape or Enter while the search composes ends the composition: Enter
/// keeps the composed text and Escape drops it. The menu stays open and no row
/// is chosen, as in the command line and the rename editor. `Some(changed)`
/// when the key was used.
fn finish_search_composition(field: &mut crate::address_field::Field, key: &str) -> Option<bool> {
    field.marked.as_ref()?;
    match key {
        "enter" => field.marked = None,
        "escape" => field.commit(None, ""),
        _ => return None,
    }
    Some(key == "escape")
}

#[cfg(test)]
mod search_composition_tests {
    #[test]
    fn dash_preserves_each_empty_slot_in_one_family() {
        let entries = [None, Some(1), Some(2)].into_iter().map(|empty| super::Row {
            target: super::Target { tab: 1, pane: None, empty },
            title: if empty.is_some() { "-" } else { "Other" }.into(),
            item: serde_json::json!({}),
        }).collect();
        let (rows, preferred) = super::rank_rows(entries, [((1,None),0), ((1,Some(1)),1), ((1,Some(2)),2)].into(), "-");
        assert_eq!(rows.iter().map(|row| row.target.empty).collect::<Vec<_>>(), [Some(1), Some(2)]);
        assert_eq!(preferred.unwrap().empty, Some(1));
    }

    use super::{TabMenuKeyOp, finish_search_composition, input_method_inserts, tab_menu_key_op};
    use crate::address_field::Field;
    use gpui::{Keystroke, Modifiers};
    use graffitty_client_core::input::KeyAction;

    fn key(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke { modifiers, key: key.into(), key_char: key_char.map(Into::into) }
    }

    #[test]
    fn escape_and_enter_end_a_search_composition_before_closing_or_choosing() {
        let mut field = Field::new("a".into());
        field.mark(None, "한", None);
        assert_eq!(field.marked, Some(1..4));
        // Enter keeps the composed syllable as typed.
        let mut entered = field.clone();
        assert_eq!(finish_search_composition(&mut entered, "enter"), Some(false));
        assert_eq!((entered.text.as_str(), entered.marked.clone()), ("a한", None));
        // Escape drops only the composition.
        let mut escaped = field.clone();
        assert_eq!(finish_search_composition(&mut escaped, "escape"), Some(true));
        assert_eq!((escaped.text.as_str(), escaped.marked.clone(), escaped.caret), ("a", None, 1));
        // Other keys, and Escape or Enter without a composition, keep their menu meaning.
        assert_eq!(finish_search_composition(&mut field.clone(), "down"), None);
        assert_eq!(finish_search_composition(&mut entered, "enter"), None);
        assert_eq!(finish_search_composition(&mut escaped, "escape"), None);
    }

    #[test]
    fn shortcuts_do_not_navigate_or_choose() {
        for m in [Modifiers { control: true, ..Default::default() }, Modifiers { alt: true, ..Default::default() },
                  Modifiers { platform: true, ..Default::default() }] {
            for name in ["up", "down", "tab", "pageup", "pagedown", "enter"] {
                assert_eq!(tab_menu_key_op(&key(name, None, m), KeyAction::Press, false, true), TabMenuKeyOp::Ignore);
            }
            assert_eq!(tab_menu_key_op(&key("a", None, m), KeyAction::Press, false, true), TabMenuKeyOp::Edit);
        }
        let shift = Modifiers { shift: true, ..Default::default() };
        assert_eq!(tab_menu_key_op(&key("tab", None, shift), KeyAction::Press, false, true), TabMenuKeyOp::Navigate);
    }

    #[test]
    fn tab_menu_key_op_guards_repeat_escape_enter_and_composition_finish() {
        let none = Modifiers::default();
        let esc = key("escape", None, none);
        let enter = key("enter", Some("\r"), none);
        let down = key("down", None, none);
        let bs = key("backspace", None, none);

        // Fresh Press finishes composition; Repeat/Release never cascades into close or choose.
        assert_eq!(tab_menu_key_op(&esc, KeyAction::Press, true, true), TabMenuKeyOp::FinishComposition);
        assert_eq!(tab_menu_key_op(&enter, KeyAction::Press, true, true), TabMenuKeyOp::FinishComposition);
        assert_eq!(tab_menu_key_op(&esc, KeyAction::Repeat, true, true), TabMenuKeyOp::Ignore);
        assert_eq!(tab_menu_key_op(&enter, KeyAction::Repeat, true, true), TabMenuKeyOp::Ignore);
        assert_eq!(tab_menu_key_op(&esc, KeyAction::Repeat, false, true), TabMenuKeyOp::Ignore);
        assert_eq!(tab_menu_key_op(&enter, KeyAction::Repeat, false, true), TabMenuKeyOp::Ignore);
        assert_eq!(tab_menu_key_op(&esc, KeyAction::Release, false, true), TabMenuKeyOp::Ignore);
        assert_eq!(tab_menu_key_op(&enter, KeyAction::Release, false, true), TabMenuKeyOp::Ignore);

        // Fresh Press without composition closes or chooses.
        assert_eq!(tab_menu_key_op(&esc, KeyAction::Press, false, true), TabMenuKeyOp::Close);
        assert_eq!(tab_menu_key_op(&enter, KeyAction::Press, false, true), TabMenuKeyOp::Choose);

        // Navigation and editing continue repeating normally.
        assert_eq!(tab_menu_key_op(&down, KeyAction::Repeat, false, true), TabMenuKeyOp::Navigate);
        assert_eq!(tab_menu_key_op(&down, KeyAction::Repeat, false, false), TabMenuKeyOp::Edit);
        assert_eq!(tab_menu_key_op(&bs, KeyAction::Repeat, false, true), TabMenuKeyOp::Edit);
    }

    #[test]
    fn only_printable_text_without_shortcut_modifiers_goes_to_the_input_method() {
        let none = Modifiers::default();
        let shift = Modifiers { shift: true, ..none };
        let alt = Modifiers { alt: true, ..none };
        // Plain, shifted, spaced and option-typed text, and a held accent key.
        for k in [key("e", Some("e"), none), key("e", Some("E"), shift), key("space", Some(" "), none), key("2", Some("™"), alt)] {
            assert!(input_method_inserts(&k), "{k:?}");
        }
        // Shortcuts, navigation and control characters stay with the menu.
        for k in [
            key("z", None, Modifiers { platform: true, ..none }),
            key("a", Some("a"), Modifiers { control: true, ..none }),
            key("f1", Some("a"), Modifiers { function: true, ..none }),
            key("down", None, none),
            key("enter", Some("\r"), none),
            key("tab", Some("\t"), none),
            key("backspace", Some("\u{8}"), none),
            key("escape", Some(""), none),
        ] {
            assert!(!input_method_inserts(&k), "{k:?}");
        }
    }

    #[test]
    fn cmd_w_while_tab_menu_is_open_does_not_close_or_mutate_query() {
        // While the tab menu is open, Cmd+W / Ctrl+Shift+W / Ctrl+W stays in the menu's edit
        // branch as unhandled rather than closing the menu or altering the search query, and
        // Escape closes cleanly.
        use crate::address_field::{History, KeyEdit, edit_key};

        for (stroke_spec, mac) in [("cmd-w", true), ("ctrl-shift-w", false), ("ctrl-w", false)] {
            let parsed = Keystroke::parse(stroke_spec).unwrap();
            let with_char = Keystroke { key_char: Some("w".into()), ..Keystroke::parse(stroke_spec).unwrap() };
            for stroke in [parsed, with_char] {
                assert_eq!(tab_menu_key_op(&stroke, KeyAction::Press, false, true), TabMenuKeyOp::Edit);
                assert!(!input_method_inserts(&stroke), "{stroke_spec} ({stroke:?}) never goes to IME");
                let mut field = Field::new("dtbsmgr".into());
                let mut history = History::default();
                let before = field.clone();
                assert_eq!(edit_key(&mut field, &mut history, &stroke, mac), KeyEdit::Unhandled);
                assert_eq!(field, before, "{stroke_spec} ({stroke:?}) must leave search field intact");
            }
        }

        // Empty-results Enter still routes to Choose (which is a no-op with no rows),
        // while arrows stay out of Navigate when no rows exist.
        let enter = key("enter", Some("\r"), Modifiers::default());
        let up = key("up", None, Modifiers::default());
        let esc = key("escape", None, Modifiers::default());
        assert_eq!(tab_menu_key_op(&enter, KeyAction::Press, false, false), TabMenuKeyOp::Choose);
        assert_eq!(tab_menu_key_op(&up, KeyAction::Press, false, false), TabMenuKeyOp::Edit);
        assert_eq!(tab_menu_key_op(&esc, KeyAction::Press, false, false), TabMenuKeyOp::Close);
    }
}

#[cfg(test)]
mod search_line_tests {
    use super::{FONT_SIZE, SEARCH_LINE};

    #[test]
    fn the_search_line_box_holds_descenders() {
        let font = include_bytes!("../fonts/OpenSansSemiBold.ttf");
        let face = ttf_parser::Face::parse(font, 0).unwrap();
        let scale = FONT_SIZE / f32::from(face.units_per_em());
        // GPUI centres the font's ascent and descent in the search line.
        let baseline = (SEARCH_LINE + scale * (f32::from(face.ascender()) + f32::from(face.descender()))) / 2.;
        for ch in ['j', 'g', 'y'] {
            let bounds = face.glyph_bounding_box(face.glyph_index(ch).unwrap()).unwrap();
            assert!(baseline - scale * f32::from(bounds.y_min) <= SEARCH_LINE, "{ch} clips below");
            assert!(baseline - scale * f32::from(bounds.y_max) >= 0., "{ch} clips above");
        }
        // The search bar is 36 pt with a 2 pt border on each side.
        assert!(SEARCH_LINE <= 36. - 2. * 2.);
    }
}

#[cfg(test)]
mod pane_label_tests {
    use serde_json::json;

    #[test]
    fn untitled_panes_show_their_place_and_address() {
        let tr = |s: &str| format!("[{s}]");
        let label = |meta: serde_json::Value| super::pane_label(Some(&meta), false, "t7", 2, &tr);
        assert_eq!(label(json!({"title_is_fallback": true, "builtin_title": "Agents", "title": "zsh"})), ".2 (t7)");
        assert_eq!(label(json!({"automatic_title": ""})), ".2 (t7)");
        assert_eq!(label(json!({"automatic_title": "vim\nx"})), "vim x");
        assert_eq!(label(json!({"automatic_title": "vim", "builtin_title": "Agents"})), "[Agents]");
        assert_eq!(label(json!({"automatic_title": "vim", "pinned_title": "Mine"})), "Mine");
        assert_eq!(super::pane_label(Some(&json!({"title": "Docs"})), true, "c3", 1, &tr), "Docs");
        assert_eq!(super::pane_label(None, false, "t9", 1, &tr), ".1 (t9)");
    }

    #[test]
    fn file_viewer_builtin_title_localizes_in_ko_and_filetree_root_stays_literal() {
        // Switching client language updates "File viewer" to "파일 뷰어" while keeping the
        // filetree's absolute root path literal in Korean and Japanese.
        let ko = |s: &str| graffitty_client_core::localization::text("ko", s).into_owned();
        let ja = |s: &str| graffitty_client_core::localization::text("ja", s).into_owned();

        let viewer = json!({
            "title": "File viewer",
            "builtin_title": "File viewer",
            "pinned_title": "",
            "automatic_title": "nvim",
        });
        assert_eq!(super::pane_label(Some(&viewer), false, "t3", 2, &ko), "파일 뷰어");

        let heading = super::super::pane_header::heading;
        assert_eq!(heading(&viewer, "t3", ko), "파일 뷰어");
        let mut pinned = viewer.clone();
        pinned["pinned_title"] = json!("File viewer");
        assert_eq!(heading(&pinned, "t3", ko), "File viewer");
        let root = json!({
            "title": "/Users/Shared/gft/demo",
            "automatic_title": "/Users/Shared/gft/demo",
            "pinned_title": "",
            "builtin_title": "",
            "filetree": {"owner": 1, "root": "/Users/Shared/gft/demo"},
        });
        assert_eq!(heading(&root, "t2", ko), "/Users/Shared/gft/demo");
        assert_eq!(super::pane_label(Some(&root), false, "t2", 1, &ko), "/Users/Shared/gft/demo");
        assert_eq!(super::pane_label(Some(&root), false, "t2", 1, &ja), "/Users/Shared/gft/demo");
    }
}

#[cfg(test)]
mod page_menu_tests {
    use serde_json::json;

    #[test]
    fn page_menu_fits_above_bottom_anchor_and_handles_touch_in_short_windows() {
        use super::*;
        let anchor = Bounds::new(point(px(700.), px(400.)), size(px(18.), px(22.)));
        for (width, height) in [(800., 420.), (320., 66.), (320., 1.), (4., 0.5)] {
            let (bounds, list) = menu_bounds(size(px(width), px(height)), anchor, 400.);
            assert_eq!(f32::from(bounds.bottom()), height);
            assert!(bounds.left() >= px(0.) && bounds.right() <= px(width));
            let mut menu = TabMenu { selected: Some(1), ..TabMenu::default() };
            *menu.layout.get_mut() = (vec![(0., 30.), (32., 30.)], list);
            for phase in [gpui::TouchPhase::Started, gpui::TouchPhase::Moved, gpui::TouchPhase::Ended] {
                menu.finger_scroll(&ScrollEvent {
                    source: ScrollSource::Touch,
                    touch_phase: phase,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-12.))),
                    ..Default::default()
                });
            }
            assert!((0.0..=list).contains(&menu.highlight_at.get().unwrap()));
            assert!(menu.scroll.get().is_finite());
            if height < 67.5 { assert_eq!(list, 0.); }
        }
    }

    #[test]
    fn pages_list_as_numbered_rows_without_details() {
        let pages = [json!({"id": 4, "title": "Docs", "url": "https://a"}), json!({"id": 9, "title": "News", "selected": true})];
        let (rows, selected) = super::page_rows(&pages);
        assert_eq!(selected, Some(9));
        assert_eq!(rows.iter().map(|r| (r.target.tab, r.title.as_str())).collect::<Vec<_>>(), [(4, "Docs"), (9, "News")]);
        assert_eq!(rows[1].item["ordinal"], 2);
        assert_eq!(rows[1].item["show_details"], false);
        assert_eq!(rows[0].item["url"], "https://a");
    }

    #[test]
    fn pane_title_search_refreshes_highlights_after_rename_and_close() {
        let mut titles = vec!["Backend", "API server", "Database migration", "Docs", "Chromium preview"];
        let hits = super::rank("dtbsmgr", &titles, true);
        assert_eq!(hits.len(), 1);
        let hit = &hits[0];
        assert_eq!(hit.index, 2);
        let highlighted: String = hit.indices.iter().map(|&i| titles[hit.index].chars().nth(i).unwrap()).collect();
        assert_eq!(highlighted.to_lowercase(), "dtbsmgr");
        titles[2] = "데이터 로그";
        assert!(super::rank("dtbsmgr", &titles, true).is_empty());
        let renamed = super::rank("데이터", &titles, true);
        assert_eq!(renamed[0].index, 2);
        assert_eq!(renamed[0].indices, [0, 1, 2]);
        titles.remove(2);
        assert!(super::rank("데이터", &titles, true).is_empty());
    }

    #[test]
    fn forty_browser_pages_list_and_fuzzy_search_page_40_by_stable_id() {
        let pages: Vec<_> = (1..=40_u64)
            .map(|id| json!({
                "id": id,
                "title": format!("Page {id}"),
                "url": "about:blank",
                "selected": id == 1,
            }))
            .collect();
        let (rows, selected) = super::page_rows(&pages);
        assert_eq!(rows.len(), 40);
        assert_eq!(selected, Some(1));
        assert_eq!(rows[0].item["url"], "about:blank");
        assert_eq!((rows[39].target.tab, rows[39].target.pane), (40, None));
        assert_eq!(rows[39].item["ordinal"], 40);
        assert_eq!(rows[39].item["show_details"], false);

        let titles: Vec<&str> = rows.iter().map(|row| row.title.as_str()).collect();
        let matches = super::rank("Page 40", &titles, true);
        assert!(!matches.is_empty(), "shared fuzzy search finds Page 40");
        let top = &rows[matches[0].index];
        assert_eq!((top.target.tab, top.target.pane), (40, None));
        assert_eq!(top.title, "Page 40");
    }

    #[test]
    fn touch_scroll_moves_selection_without_activating_clamps_ends_and_tracks_revealed() {
        // Touch-scroll path against TabMenu::finger_scroll: 40 rows (40 px + 2 px gap) in a 240 px
        // list starting at row 12 scrolled down by 3 rows moves scroll and selection together
        // without closing/activating, sets `revealed == selected` so refreshes keeping the same
        // selection index do not snap back, and clamps at both ends.
        use super::*;

        let rows: Vec<(f32, f32)> = (0..40).map(|i| (i as f32 * 42., 40.)).collect();
        let list_height = 240_f32;
        let max_scroll = (40. * 42. - list_height).max(0.);
        let mut menu = TabMenu { open: true, selected: Some(12), ..TabMenu::default() };
        menu.scroll.set(360.);
        menu.revealed.set(Some(12));
        *menu.layout.get_mut() = (rows.clone(), list_height);

        let touch = |phase: gpui::TouchPhase, dy: f32| ScrollEvent {
            source: ScrollSource::Touch,
            touch_phase: phase,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        };

        // Scroll down 3 rows (126 px): scroll increases, selection moves past 12, no activation.
        menu.finger_scroll(&touch(gpui::TouchPhase::Started, -42.));
        menu.finger_scroll(&touch(gpui::TouchPhase::Moved, -42.));
        menu.finger_scroll(&touch(gpui::TouchPhase::Moved, -42.));
        menu.finger_scroll(&touch(gpui::TouchPhase::Ended, 0.));

        let after_scroll = menu.scroll.get();
        let after_selected = menu.selected.expect("row remains selected");
        assert!(after_scroll > 360., "touch scroll moved down: {after_scroll}");
        assert!(after_selected > 12 && after_selected < 40, "selection followed content: {after_selected}");
        assert!(menu.open && menu.activation.is_none(), "scrolling never activates or closes");
        assert_eq!(menu.revealed.get(), Some(after_selected), "revealed tracks touch selection to prevent snapback");

        // Scroll far down past the end: scroll clamps at max and selection stays in bounds.
        menu.finger_scroll(&touch(gpui::TouchPhase::Started, -42.));
        for _ in 0..60 {
            menu.finger_scroll(&touch(gpui::TouchPhase::Moved, -42.));
        }
        menu.finger_scroll(&touch(gpui::TouchPhase::Ended, 0.));
        assert!((menu.scroll.get() - max_scroll).abs() <= 1e-2, "clamped at bottom: {}", menu.scroll.get());
        assert!(menu.selected.is_some_and(|i| i > after_selected && i < 40));

        // Clear stale bottom-edge elastic stretch, start from a visible non-zero row
        // (`rows[5]` at top 210 px -> anchor 20 px on Started), and scroll far up:
        // clamps at scroll 0 and row 0.
        *menu.band.get_mut() = None;
        menu.selected = Some(5);
        menu.scroll.set(210.);
        menu.finger_scroll(&touch(gpui::TouchPhase::Started, 42.));
        for _ in 0..60 {
            menu.finger_scroll(&touch(gpui::TouchPhase::Moved, 42.));
        }
        menu.finger_scroll(&touch(gpui::TouchPhase::Ended, 0.));
        assert!(menu.scroll.get() <= 1e-2, "clamped at top: {}", menu.scroll.get());
        assert_eq!(menu.selected, Some(0));
        assert_eq!(menu.revealed.get(), Some(0));
        assert!(menu.open && menu.activation.is_none());
    }

    /// At the `TabMenu::finger_scroll` layer: dragging past the top edge never
    /// closes/activates and keeps `scroll == 0` while rubber-banding, live
    /// refresh preserves scroll offset during an active drag (`revealed ==
    /// selected`), dragging back to the start does not activate, and flick
    /// momentum continues scrolling after `Ended` without activating a tab.
    #[test]
    fn finger_scroll_top_pull_live_refresh_return_drag_and_momentum_never_activate() {
        use super::*;

        let rows: Vec<(f32, f32)> = (0..40).map(|i| (i as f32 * 42., 40.)).collect();
        let list_height = 240_f32;
        let touch = |phase: gpui::TouchPhase, dy: f32| ScrollEvent {
            source: ScrollSource::Touch,
            touch_phase: phase,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        };

        // 1. Dragging against the top boundary (+24 px down) stretches rubber band,
        //    keeps scroll at 0, and never activates or closes.
        let mut menu = TabMenu { open: true, selected: Some(0), ..TabMenu::default() };
        *menu.layout.get_mut() = (rows.clone(), list_height);
        menu.finger_scroll(&touch(gpui::TouchPhase::Started, 0.));
        menu.finger_scroll(&touch(gpui::TouchPhase::Moved, 24.));
        assert_eq!(menu.scroll.get(), 0., "top boundary drag does not go negative");
        assert!(
            menu.band.borrow().as_ref().is_some_and(|b| b.elastic.stretch() < 0.),
            "top boundary drag stretches elastic band"
        );
        menu.finger_scroll(&touch(gpui::TouchPhase::Ended, 0.));
        assert_eq!(menu.scroll.get(), 0.);
        assert!(menu.open && menu.activation.is_none());

        // 2. Active 80 px drag updates scroll (>40 px) and highlight (>0),
        //    keeps `revealed == selected` across live refresh, and dragging back
        //    to the starting row never activates or closes.
        let mut menu = TabMenu { open: true, selected: Some(0), ..TabMenu::default() };
        *menu.layout.get_mut() = (rows.clone(), list_height);
        menu.finger_scroll(&touch(gpui::TouchPhase::Started, 0.));
        menu.finger_scroll(&touch(gpui::TouchPhase::Moved, -80.));
        let offset = menu.scroll.get();
        let selected = menu.selected.expect("highlight moved");
        assert!(offset > 40., "one-finger drag scrolled list: {offset}");
        assert!(selected > 0, "touch scroll moved highlight: {selected}");
        assert_eq!(menu.revealed.get(), menu.selected, "live refresh sees revealed == selected and preserves scroll");
        menu.finger_scroll(&touch(gpui::TouchPhase::Moved, 80.));
        menu.finger_scroll(&touch(gpui::TouchPhase::Ended, 0.));
        assert!(menu.open && menu.activation.is_none(), "dragging back to start never activates");

        // 3. Momentum phases after `Ended` continue scrolling and moving selection without activating.
        let mut menu = TabMenu { open: true, selected: Some(2), ..TabMenu::default() };
        *menu.layout.get_mut() = (rows, list_height);
        menu.finger_scroll(&touch(gpui::TouchPhase::Started, 0.));
        for _ in 0..4 {
            menu.finger_scroll(&touch(gpui::TouchPhase::Moved, -35.));
        }
        menu.finger_scroll(&touch(gpui::TouchPhase::Ended, 0.));
        let at_release = menu.scroll.get();
        menu.finger_scroll(&touch(gpui::TouchPhase::MomentumStarted, 0.));
        menu.finger_scroll(&touch(gpui::TouchPhase::MomentumMoved, -30.));
        menu.finger_scroll(&touch(gpui::TouchPhase::MomentumMoved, -20.));
        menu.finger_scroll(&touch(gpui::TouchPhase::MomentumEnded, 0.));
        assert!(menu.scroll.get() > at_release, "momentum continues scrolling after release");
        assert_eq!(menu.revealed.get(), menu.selected);
        assert!(menu.open && menu.activation.is_none(), "momentum never activates or closes");
    }
}

/// The agent or custom node a pane lists: an integrated provider, a program
/// reporting OSC 7501 status, or a custom node.
fn agent_key(node: &graffitty_protocol::graph::Node) -> Option<String> {
    let provider = node.provider.as_deref().unwrap_or_default();
    let app = node.extra.get("program_status").and_then(|p| p["app"].as_str()).unwrap_or_default();
    programs::agent(provider, app).map(|agent| agent.key)
        .or_else(|| (!provider.is_empty() && provider != "shell").then(|| provider.to_owned()))
}

/// TabListSummary.agents: the provider a listed node's badge groups under,
/// and its manifest (none for integrated agents); None when it is neither an
/// agent program nor a manifest node.
fn summary_identity(node: &graffitty_protocol::graph::Node) -> Option<(String, Option<&graffitty_protocol::graph::Manifest>)> {
    let provider = node.provider.as_deref().unwrap_or_default();
    let manifest = node.manifest.as_ref().filter(|_| is_custom(provider));
    let app = node.extra.get("program_status").and_then(|p| p["app"].as_str()).unwrap_or_default();
    let agent = programs::agent(provider, app);
    match (manifest, agent) {
        (None, None) => None,
        (None, Some(agent)) => Some((agent.key, None)),
        (Some(manifest), _) => Some((provider.to_owned(), Some(manifest))),
    }
}

/// A listed node without an agent provider is a custom node.
fn is_custom(provider: &str) -> bool {
    !graffitty_protocol::graph::is_agent_provider(&provider.to_lowercase())
}

#[cfg(test)]
mod custom_tests {
    use super::{is_custom, nearest_row, summary_identity};

    #[test]
    fn the_highlight_follows_the_row_under_its_anchor() {
        let rows = [(0., 60.), (62., 60.), (124., 30.)];
        assert_eq!(nearest_row(&rows, 10.), Some(0));
        assert_eq!(nearest_row(&rows, 95.), Some(1));
        assert_eq!(nearest_row(&rows, 400.), Some(2));
        assert_eq!(nearest_row(&[], 0.), None);
    }

    #[test]
    fn badges_group_custom_nodes_under_their_manifest() {
        let node = |value: serde_json::Value| serde_json::from_value::<graffitty_protocol::graph::Node>(value).unwrap();
        let manifest = serde_json::json!({"name": "Relay", "inputs": [], "outputs": [], "icon": {"text": "R"}});
        let relay = node(serde_json::json!({"node": "t1", "provider": "relay", "manifest": manifest}));
        let (provider, look) = summary_identity(&relay).unwrap();
        assert_eq!((provider.as_str(), look.map(|m| m.name.as_str())), ("relay", Some("Relay")));
        // An integrated agent's manifest is not its identity.
        let claude = node(serde_json::json!({"node": "t2", "provider": "claude", "manifest": manifest}));
        assert!(summary_identity(&claude).unwrap().1.is_none());
        assert!(summary_identity(&node(serde_json::json!({"node": "t3", "provider": "mystery"}))).is_none());
        // Antigravity groups the same whether it is registered or only reports status.
        for agy in [
            serde_json::json!({"node": "t4", "provider": "antigravity", "manifest": manifest}),
            serde_json::json!({"node": "t5", "provider": "shell", "program_status": {"app": "agy", "state": "working"}}),
        ] {
            let agy = node(agy);
            assert_eq!(super::agent_key(&agy).as_deref(), Some("antigravity"));
            assert_eq!(summary_identity(&agy), Some(("antigravity".into(), None)));
        }
    }

    #[test]
    fn only_custom_providers_read_not_receiving_when_stopped() {
        assert!(is_custom("telegram") && is_custom("my-integration"));
        assert!(!is_custom("Codex") && !is_custom("claude") && !is_custom("antigravity"));
    }

    /// Node filtering: shells and empty nodes are excluded while built-in providers remain
    /// distinct.
    #[test]
    fn agent_summary_identity_excludes_shell_and_empty_nodes_while_keeping_providers_distinct() {
        let node = |value: serde_json::Value| serde_json::from_value::<graffitty_protocol::graph::Node>(value).unwrap();
        let shell = node(serde_json::json!({"node": "t5", "provider": "shell", "status": "idle"}));
        let empty = node(serde_json::json!({"node": "t6"}));
        assert_eq!(super::agent_key(&shell), None);
        assert_eq!(summary_identity(&shell), None);
        assert_eq!(super::agent_key(&empty), None);
        assert_eq!(summary_identity(&empty), None);

        let claude_busy = node(serde_json::json!({"node": "t1", "provider": "claude", "status": "busy"}));
        let claude_running = node(serde_json::json!({"node": "t2", "provider": "claude", "status": "running"}));
        let codex = node(serde_json::json!({"node": "t4", "provider": "codex", "status": "running"}));
        assert_eq!(super::agent_key(&claude_busy).as_deref(), Some("claude"));
        assert_eq!(super::agent_key(&claude_running).as_deref(), Some("claude"));
        assert_eq!(super::agent_key(&codex).as_deref(), Some("codex"));
        assert_eq!(summary_identity(&claude_busy).map(|(p, m)| (p, m.is_none())), Some(("claude".into(), true)));
        assert_eq!(summary_identity(&codex).map(|(p, m)| (p, m.is_none())), Some(("codex".into(), true)));
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod navigate_tests {
    use super::navigate;

    #[test]
    fn keys_move_like_reference_tab_list_rows() {
        assert_eq!(navigate(None, 5, "down", false, 3), Some(0));
        assert_eq!(navigate(None, 5, "up", false, 3), Some(4));
        assert_eq!(navigate(Some(4), 5, "down", false, 3), Some(0));
        assert_eq!(navigate(Some(0), 5, "tab", true, 3), Some(4));
        assert_eq!(navigate(None, 5, "tab", true, 3), Some(4));
        assert_eq!(navigate(None, 5, "tab", false, 3), Some(0));
        assert_eq!(navigate(Some(1), 5, "pagedown", false, 3), Some(4));
        assert_eq!(navigate(Some(3), 5, "pagedown", false, 3), Some(4));
        assert_eq!(navigate(Some(3), 5, "pageup", false, 3), Some(0));
        assert_eq!(navigate(None, 5, "pagedown", false, 3), Some(2));
        assert_eq!(navigate(Some(1), 5, "x", false, 3), None);
        assert_eq!(navigate(None, 0, "down", false, 3), None);
    }
}
