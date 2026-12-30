//! Phone and Linux/Windows navigation: the `⋯` main menu, Android Back
//! and the iOS `‹`.
//!
//! - **`⋯`**: phones, Linux and Windows have no menu bar. A floating pill expands into a bar
//!   of icons, one per app menu `checkpoints::install` builds, and a `⌃` that collapses it. On
//!   mobile/touch, submenus open in place with a visible `← Back` row at the top of every
//!   submenu (`TouchMenu`). On desktop, submenus cascade as flyouts beside their parent row
//!   (like `browser_menu.rs`), clamped inside the window.
//! - **Android Back** ([`gpui::MOBILE_BACK_KEY`]): closes every menu and
//!   folds the bar in one press; else a popup, dialog or editor, as Escape would. With none open it is left to
//!   switch windows (WorkspaceMenus.dismiss). It never reaches a pane.
//! - **iOS `‹`**: left of the tab strip's `⌄`, back to the server list
//!   (TabStripNavigation.add_back).
use super::*;
use context_menu::Item;
use gpui::{OwnedMenu, OwnedMenuItem};
use graffitty_scene_core::mobile_menu;

/// One row of the open menu level.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Row {
    /// Up one level.
    Back,
    Separator,
    /// Opens entry `index` of this level.
    Submenu { index: usize, name: String },
    /// Runs entry `index`; a toggle shows `Some(checked)`. A disabled one
    /// is greyed out and does nothing.
    Command { index: usize, name: String, check: Option<bool>, disabled: bool },
}

/// Maps any menu row's GPUI action (not only `ShellCommand`) to its bindable
/// `client_config::bindings::Action`, so `⋯` menu rows show shortcut hints and
/// trigger on keypress for all bound commands (RenamePane, sessions, servers).
pub(super) fn bindable_menu_action(action: &dyn gpui::Action) -> Option<graffitty_client_config::bindings::Action> {
    use graffitty_client_config::bindings::Action;
    if let Some(shell) = action.as_any().downcast_ref::<commands::ShellCommand>() {
        return Some(shell.0);
    }
    if let Some(step) = action.as_any().downcast_ref::<commands::StepSession>() {
        return Some(step.0);
    }
    if action.partial_eq(&commands::LastSession) {
        return Some(Action::LastSession);
    }
    if action.partial_eq(&rename::RenamePane) {
        return Some(Action::RenamePane);
    }
    if action.partial_eq(&servers::ShowServers) {
        return Some(Action::Servers);
    }
    None
}

/// Each level's popup id for the mobile single-panel stack, so a new level
/// opens at its first row.
pub(crate) const LEVELS: [&str; 6] = [
    "main-menu",
    "main-menu-1",
    "main-menu-2",
    "main-menu-3",
    "main-menu-4",
    "main-menu-5",
];

/// Desktop cascading flyout metrics (matching `context_menu`'s desktop
/// `TOUCH_DESKTOP_ROW` density across every cascade level).
const CASCADE_MARGIN: f32 = 4.;
const CASCADE_OVERLAP: f32 = 4.;
const CASCADE_PANEL_INSET: f32 = 9.;
const CASCADE_PANEL_CHROME: f32 = 18.;
const CASCADE_MIN_WIDTH: f32 = 200.;
const CASCADE_MAX_WIDTH: f32 = 340.;
const DESKTOP_ROW: f32 = 28.;
const DESKTOP_SEPARATOR: f32 = 9.;
const DESKTOP_ICON: f32 = 16.;
const DESKTOP_TEXT: f32 = 14.;
const DEFAULT_VIEWPORT: [f32; 2] = [1280., 800.];

/// Per-window state for the desktop cascading `⋯` menu.
#[derive(Default)]
struct CascadeState {
    viewport: Option<[f32; 2]>,
    selected: Option<usize>,
    level_paths: Vec<Vec<usize>>,
    scrolls: Vec<ScrollHandle>,
}

impl CascadeState {
    fn clear_menu(&mut self) {
        self.selected = None;
        self.level_paths.clear();
        for handle in &self.scrolls {
            handle.set_offset(Point::default());
        }
    }
}

#[derive(Default)]
struct CascadeMenus(std::collections::HashMap<EntityId, CascadeState>);
impl Global for CascadeMenus {}

/// One resolved row in a desktop cascading panel.
struct DesktopRow {
    row: Row,
    unavailable: bool,
    hint: Option<String>,
    danger: bool,
    radio: bool,
}

impl DesktopRow {
    fn enabled(&self) -> bool {
        match &self.row {
            Row::Submenu { .. } => true,
            Row::Command { .. } => !self.unavailable,
            Row::Back | Row::Separator => false,
        }
    }
}

/// Clamped rectangle for one desktop cascading panel.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PanelRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    scroll: bool,
}

/// Result of handling one keypress in the desktop cascading `⋯` menu.
#[derive(Clone, Debug, PartialEq, Eq)]
enum CascadeKeyOutcome {
    Close,
    Moved { level: usize, row: Option<usize> },
    RunCommand { level: usize, entry_index: usize },
    Unhandled,
}

/// Mobile submenu Back row label: visible `← Back` without duplicating an arrow.
fn back_label(label: &str) -> String {
    let trimmed = label.trim_start();
    if trimmed.starts_with('←') || trimmed.starts_with("<-") {
        trimmed.to_owned()
    } else {
        format!("← {trimmed}")
    }
}

/// MobileMenu.GROUP_ICONS, by untranslated group name.
const GROUP_ICONS: [(&str, &str); 5] = [
    ("Shell", "square-terminal.svg"),
    ("Edit", "square-pen.svg"),
    ("View", "eye.svg"),
    ("Sessions", "panels-top-left.svg"),
    ("Help", "circle-help.svg"),
];

/// The entries of the level at `path`: `path[0]` picks an app menu, the
/// rest pick submenus. `None` for the top level or a stale path.
fn entries<'a>(menus: &'a [OwnedMenu], path: &[usize]) -> Option<&'a [OwnedMenuItem]> {
    let (first, rest) = path.split_first()?;
    let mut items = menus.get(*first)?.items.as_slice();
    for &index in rest {
        match items.get(index)? {
            OwnedMenuItem::Submenu(menu) => items = &menu.items,
            _ => return None,
        }
    }
    Some(items)
}

/// Whether a menu has anything to run (macOS-only menus are empty here).
fn runnable(items: &[OwnedMenuItem]) -> bool {
    items.iter().any(|item| match item {
        OwnedMenuItem::Action { .. } => true,
        OwnedMenuItem::Submenu(menu) => runnable(&menu.items),
        _ => false,
    })
}

/// The bar's icons: each runnable app menu's index and name.
pub(crate) fn groups(menus: &[OwnedMenu]) -> Vec<(usize, String)> {
    menus.iter().enumerate().filter(|(_, menu)| runnable(&menu.items)).map(|(index, menu)| (index, menu.name.to_string())).collect()
}

/// The live runnable app-menu icons currently installed on `cx`.
pub(crate) fn menu_groups(cx: &App) -> Vec<(usize, String)> {
    groups(&cx.get_menus().unwrap_or_default())
}

/// The rows of the level at `path`: an app menu's entries, then a submenu's
/// after a Back row. Separators never lead, trail or repeat. `None` for a
/// path the menus no longer have.
pub(crate) fn rows(menus: &[OwnedMenu], path: &[usize]) -> Option<Vec<Row>> {
    rows_for_level(menus, path, path.len() > 1)
}

/// Builds one menu level's rows; `include_back` prepends [`Row::Back`] for
/// mobile single-panel submenus and omits it for desktop cascading flyouts.
fn rows_for_level(menus: &[OwnedMenu], path: &[usize], include_back: bool) -> Option<Vec<Row>> {
    let mut rows = if include_back { vec![Row::Back] } else { Vec::new() };
    for (index, item) in entries(menus, path)?.iter().enumerate() {
        match item {
            OwnedMenuItem::Separator if !matches!(rows.last(), None | Some(Row::Back | Row::Separator)) => rows.push(Row::Separator),
            OwnedMenuItem::Submenu(menu) if runnable(&menu.items) => {
                rows.push(Row::Submenu { index, name: menu.name.to_string() });
            }
            OwnedMenuItem::Action { name, checked, checkable, disabled, .. } => {
                rows.push(Row::Command { index, name: name.clone(), check: checkable.then_some(*checked), disabled: *disabled });
            }
            _ => {}
        }
    }
    if rows.last() == Some(&Row::Separator) {
        rows.pop();
    }
    Some(rows)
}

fn cascade_content_height(rows: &[Row]) -> f32 {
    CASCADE_PANEL_CHROME
        + rows
            .iter()
            .map(|row| if matches!(row, Row::Separator) { DESKTOP_SEPARATOR } else { DESKTOP_ROW })
            .sum::<f32>()
}

fn cascade_row_top(rows: &[Row], row_pos: usize) -> f32 {
    CASCADE_PANEL_INSET
        + rows[..row_pos.min(rows.len())]
            .iter()
            .map(|row| if matches!(row, Row::Separator) { DESKTOP_SEPARATOR } else { DESKTOP_ROW })
            .sum::<f32>()
}

fn cascade_panel_width(rows: &[DesktopRow]) -> f32 {
    let has_leading = rows.iter().any(|r| r.danger || matches!(r.row, Row::Command { check: Some(_), .. }));
    let lead = if has_leading { 24. } else { 0. };
    let content = rows
        .iter()
        .map(|r| match &r.row {
            Row::Submenu { name, .. } => lead + name.chars().count() as f32 * 8.2 + 24.,
            Row::Command { name, .. } => {
                let hint_w = r.hint.as_deref().map_or(0., |h| h.chars().count() as f32 * 7.2 + 20.);
                lead + name.chars().count() as f32 * 8.2 + hint_w
            }
            Row::Back | Row::Separator => 0.,
        })
        .fold(0.0_f32, f32::max);
    (content + 32.).clamp(CASCADE_MIN_WIDTH, CASCADE_MAX_WIDTH)
}

fn place_root_panel(
    anchor: [f32; 2],
    preferred_w: f32,
    content_h: f32,
    viewport: [f32; 2],
    bottom_inset: f32,
) -> PanelRect {
    let usable_w = (viewport[0] - CASCADE_MARGIN * 2.).max(1.);
    let usable_h = (viewport[1] - bottom_inset - CASCADE_MARGIN * 2.).max(1.);
    let w = preferred_w.min(usable_w);
    let h = content_h.min(usable_h);
    let scroll = content_h > usable_h;
    let max_x = (viewport[0] - CASCADE_MARGIN - w).max(CASCADE_MARGIN);
    let max_y = (viewport[1] - bottom_inset - CASCADE_MARGIN - h).max(CASCADE_MARGIN);
    PanelRect {
        x: anchor[0].clamp(CASCADE_MARGIN, max_x),
        y: anchor[1].clamp(CASCADE_MARGIN, max_y),
        w,
        h,
        scroll,
    }
}

/// Places a cascading flyout beside `parent`, aligned with `trigger_row_top`.
/// Opens to the right (or left once flipped), flips if the preferred side
/// overflows, and clamps both axes inside the usable viewport.
fn place_child_panel(
    parent: PanelRect,
    trigger_row_top: f32,
    preferred_w: f32,
    content_h: f32,
    viewport: [f32; 2],
    bottom_inset: f32,
    prefer_left: bool,
) -> (PanelRect, bool) {
    let usable_w = (viewport[0] - CASCADE_MARGIN * 2.).max(1.);
    let usable_h = (viewport[1] - bottom_inset - CASCADE_MARGIN * 2.).max(1.);
    let w = preferred_w.min(usable_w);
    let h = content_h.min(usable_h);
    let scroll = content_h > usable_h;
    let max_x = (viewport[0] - CASCADE_MARGIN - w).max(CASCADE_MARGIN);
    let max_y = (viewport[1] - bottom_inset - CASCADE_MARGIN - h).max(CASCADE_MARGIN);

    let right_x = parent.x + parent.w - CASCADE_OVERLAP;
    let left_x = parent.x - w + CASCADE_OVERLAP;
    let right_fits = right_x + w <= viewport[0] - CASCADE_MARGIN;
    let left_fits = left_x >= CASCADE_MARGIN;

    let (raw_x, next_prefer_left) = if prefer_left {
        if left_fits {
            (left_x, true)
        } else if right_fits {
            (right_x, false)
        } else {
            (left_x, true)
        }
    } else if right_fits {
        (right_x, false)
    } else if left_fits {
        (left_x, true)
    } else {
        let right_room = viewport[0] - CASCADE_MARGIN - right_x;
        let left_room = parent.x + CASCADE_OVERLAP - CASCADE_MARGIN;
        if left_room > right_room {
            (left_x, true)
        } else {
            (right_x, false)
        }
    };

    let desired_y = parent.y + trigger_row_top - CASCADE_PANEL_INSET;
    (
        PanelRect {
            x: raw_x.clamp(CASCADE_MARGIN, max_x),
            y: desired_y.clamp(CASCADE_MARGIN, max_y),
            w,
            h,
            scroll,
        },
        next_prefer_left,
    )
}

/// Next enabled row after `from`, wrapping; `None` when none is enabled.
fn cascade_step(enabled: &[bool], from: Option<usize>, up: bool) -> Option<usize> {
    let count = enabled.len();
    if count == 0 {
        return None;
    }
    let start = from.filter(|&i| i < count).unwrap_or(if up { 0 } else { count - 1 });
    (1..=count)
        .map(|n| if up { (start + count - (n % count)) % count } else { (start + n) % count })
        .find(|&i| enabled[i])
}

/// Hovering a row at `level` closes deeper flyouts, opens a hovered submenu,
/// or highlights a hovered command. Returns whether state changed.
fn cascade_hover(
    path: &mut Vec<usize>,
    selected: &mut Option<usize>,
    level: usize,
    row_pos: usize,
    submenu_entry: Option<usize>,
    enabled: bool,
) -> bool {
    if path.len() <= level {
        return false;
    }
    let old_path = path.clone();
    let old_selected = *selected;
    path.truncate(level + 1);
    if !enabled {
        *selected = None;
    } else if let Some(entry_index) = submenu_entry {
        path.push(entry_index);
        *selected = None;
    } else {
        *selected = Some(row_pos);
    }
    *path != old_path || *selected != old_selected
}

/// Clicking a row at `level`: keeps a submenu open and returns `false`, or
/// returns `true` when the caller should run the leaf command and close.
fn cascade_click(
    path: &mut Vec<usize>,
    selected: &mut Option<usize>,
    level: usize,
    submenu_entry: Option<usize>,
) -> bool {
    if path.len() <= level {
        return false;
    }
    path.truncate(level + 1);
    if let Some(entry_index) = submenu_entry {
        path.push(entry_index);
        *selected = None;
        false
    } else {
        true
    }
}

/// Whether the `⋯` main menu processes `key` for `action`: Up/Down repeat
/// while held, while close, submenu, activation and shortcut keys run only on a
/// fresh `Press`.
fn main_menu_key_allows(key: &str, action: input::KeyAction) -> bool {
    match action {
        input::KeyAction::Press => true,
        input::KeyAction::Repeat => matches!(key, "up" | "down"),
        _ => false,
    }
}

/// Handles one keystroke for desktop cascading menus (Up/Down/Right/Left/
/// Enter/Space/Escape). Unhandled keys fall through to bound command shortcuts.
fn cascade_key(
    key: &str,
    path: &mut Vec<usize>,
    selected: &mut Option<usize>,
    menus: &[OwnedMenu],
    is_enabled: impl Fn(&[usize], &Row) -> bool,
) -> CascadeKeyOutcome {
    if key == "escape" {
        return CascadeKeyOutcome::Close;
    }
    // Trim any stale submenu suffixes if the menu tree changed while open.
    while !path.is_empty() && rows_for_level(menus, path, false).is_none() {
        path.pop();
        *selected = None;
    }
    let Some(current_rows) = rows_for_level(menus, path, false) else {
        return CascadeKeyOutcome::Close;
    };
    let level = path.len() - 1;
    let enabled: Vec<bool> = current_rows.iter().map(|row| is_enabled(path, row)).collect();
    if selected.is_some_and(|i| i >= current_rows.len()) {
        *selected = None;
    }

    match key {
        "left" => {
            if path.len() > 1 {
                let closed_entry = path.pop().unwrap();
                let parent_pos = rows_for_level(menus, path, false).and_then(|parent_rows| {
                    parent_rows
                        .iter()
                        .position(|row| matches!(row, Row::Submenu { index, .. } if *index == closed_entry))
                });
                *selected = parent_pos;
                CascadeKeyOutcome::Moved { level: path.len() - 1, row: *selected }
            } else {
                CascadeKeyOutcome::Moved { level: 0, row: *selected }
            }
        }
        "up" | "down" => {
            *selected = cascade_step(&enabled, *selected, key == "up");
            CascadeKeyOutcome::Moved { level, row: *selected }
        }
        "right" => {
            if let Some(Row::Submenu { index, .. }) = selected.and_then(|i| current_rows.get(i)) {
                let entry_index = *index;
                path.push(entry_index);
                *selected = rows_for_level(menus, path, false).and_then(|child_rows| {
                    child_rows.iter().position(|row| is_enabled(path, row))
                });
                CascadeKeyOutcome::Moved { level: path.len() - 1, row: *selected }
            } else {
                CascadeKeyOutcome::Moved { level, row: *selected }
            }
        }
        "enter" | "space" => match selected.and_then(|i| current_rows.get(i).zip(enabled.get(i))) {
            Some((Row::Submenu { index, .. }, true)) => {
                let entry_index = *index;
                path.push(entry_index);
                *selected = rows_for_level(menus, path, false).and_then(|child_rows| {
                    child_rows.iter().position(|row| is_enabled(path, row))
                });
                CascadeKeyOutcome::Moved { level: path.len() - 1, row: *selected }
            }
            Some((Row::Command { index, .. }, true)) => {
                CascadeKeyOutcome::RunCommand { level, entry_index: *index }
            }
            _ => CascadeKeyOutcome::Moved { level, row: *selected },
        },
        _ => CascadeKeyOutcome::Unhandled,
    }
}

/// The command at entry `index` of the level at `path`.
fn command(menus: &[OwnedMenu], path: &[usize], index: usize) -> Option<Box<dyn gpui::Action>> {
    match entries(menus, path)?.get(index)? {
        OwnedMenuItem::Action { action, .. } => Some(action.boxed_clone()),
        _ => None,
    }
}

/// Whether entry `index` of the level at `path` closes the pane.
fn closes_pane(menus: &[OwnedMenu], path: &[usize], index: usize) -> bool {
    let close = commands::ShellCommand(graffitty_client_config::bindings::Action::ClosePane);
    command(menus, path, index).is_some_and(|action| action.partial_eq(&close))
}

/// Whether entry `index` of the level at `path` is one of several of which
/// only one can be on: a world, or a value of a world's setting. A circle
/// marks it, not a square (TerminalHost's `add_radio_check_item`).
fn one_of_several(menus: &[OwnedMenu], path: &[usize], index: usize) -> bool {
    command(menus, path, index).is_some_and(|action| {
        let action = action.as_any();
        action.is::<framing::World>() || action.is::<world_settings::SetWorldSetting>()
    })
}

/// The menu's Back row: up one level, closed from an app menu. False
/// when it was already closed.
pub(crate) fn menu_back(menu: &mut Option<Vec<usize>>) -> bool {
    let Some(path) = menu.as_mut() else { return false };
    path.pop();
    if path.is_empty() {
        *menu = None;
    }
    true
}

/// WorkspacePrefix.key_label off macOS (phones too): named modifiers and
/// the key, joined by `+`.
fn key_label(chord: &graffitty_client_config::bindings::Chord) -> String {
    let m = chord.modifiers;
    let meta = if cfg!(windows) { "Win" } else { "Super" };
    let mut parts: Vec<&str> = [(m.ctrl, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift"), (m.meta, meta)]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect();
    parts.push(commands::key_symbol(&chord.key));
    parts.join("+")
}

/// Direct shortcuts and prefix sequences share the trailing hint column.
fn command_hint(bindings: &graffitty_client_config::bindings::ResolvedBindings, action: graffitty_client_config::bindings::Action) -> Option<String> {
    let shortcuts = bindings.actions.get(&action)?;
    if let Some(direct) = shortcuts.iter().find(|s| !s.prefix && !bindings.conditions.contains_key(s)) {
        return Some(key_label(&direct.chord));
    }
    shortcuts.iter().find(|s| s.prefix).map(|s| format!("{}, {}", key_label(&bindings.prefix), key_label(&s.chord)))
}

/// The space between the pill and its touch target's top and bottom.
const PILL_TRIM: f32 = 6.;

/// MobileMenu's surface: a low pill, its 44 pt touch target trimmed 6 pt
/// top and bottom; fill, outline and shadow deepen as it expands.
fn pill(progress: f32) -> Div {
    let mix = |from: f32, to: f32| from + (to - from) * progress;
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(PILL_TRIM))
        .bottom(px(PILL_TRIM))
        .rounded_full()
        .bg(Hsla::from(rgb(0x0e0e11)).opacity(mix(0.10, 0.92)))
        .border_1()
        .border_color(gpui::white().opacity(mix(0.08, 0.16)))
        .shadow(vec![gpui::BoxShadow {
            color: gpui::black().opacity(mix(0.10, 0.22)),
            offset: point(px(0.), px(2.)),
            blur_radius: px(8.),
            spread_radius: px(0.),
            inset: false,
        }])
}

/// MobileMenu.style_button: a 44 pt square with a 24 pt icon and its label
/// as tooltip; an open menu's icon gets the accent's 10% rounded highlight.
fn icon_button(id: impl Into<ElementId>, icon: &'static str, label: String, open: bool) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(crate::browser::hint(label))
        .size(px(mobile_menu::ICON))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(12.))
        .when(open, |d| d.bg(Hsla::from(rgb(0xc6a0f6)).opacity(0.10)))
        .child(svg().path(icon).size(px(24.)).text_color(rgb(0xfafafa)))
}

/// Panel toggle actions belonging exclusively to the View menu's Panels group.
/// `AllSessions` is intentionally excluded because it also appears in Sessions.
fn is_view_panel_action(action: graffitty_client_config::bindings::Action) -> bool {
    use graffitty_client_config::bindings::Action::*;
    matches!(action, Agents | PaneStatus | ResourceMonitor | Messages | Notifications | StatusLine)
}

/// Builds the mobile/touch `⋯` popup items for `path`, always placing the
/// localized `Panels` heading above the panel toggle group (`Agents Panel`
/// through `Status Line`) on top-level menus while leaving plain separators
/// elsewhere (and without altering macOS's native menu tree).
fn mobile_menu_items(
    menus: &[OwnedMenu],
    path: &[usize],
    back_text: &str,
    panels_text: &str,
    mut command_enabled: impl FnMut(&dyn gpui::Action) -> bool,
    mut hint_for: impl FnMut(graffitty_client_config::bindings::Action) -> Option<String>,
) -> Option<Vec<Option<Item<Row>>>> {
    let rows = rows(menus, path)?;
    let row_count = rows.len();
    let top_level = path.len() == 1;
    let mut panels_heading_added = false;
    let mut items = Vec::with_capacity(row_count + 2);
    for (row_idx, row) in rows.into_iter().enumerate() {
        match &row {
            Row::Separator => items.push(None),
            Row::Back => {
                items.push(Some(Item::new(back_label(back_text), row.clone())));
                if row_idx + 1 < row_count {
                    items.push(None);
                }
            }
            // TouchMenu marks a submenu row with a trailing ›.
            Row::Submenu { name, .. } => items.push(Some(Item::new(format!("{name}  ›"), row.clone()))),
            Row::Command { index, name, check, disabled } => {
                let action = command(menus, path, *index);
                let bindable = action.as_deref().and_then(bindable_menu_action);
                if top_level
                    && !panels_heading_added
                    && bindable.is_some_and(is_view_panel_action)
                {
                    if matches!(items.last(), Some(None)) {
                        items.pop();
                    }
                    items.push(Some(Item::heading(panels_text.to_owned(), Row::Separator)));
                    panels_heading_added = true;
                }
                // TerminalHost._update_menu: unavailable commands grey out.
                let unavailable = *disabled || action.as_deref().is_some_and(|action| !command_enabled(action));
                let hint = bindable.and_then(&mut hint_for);
                let item = Item::new(name.clone(), row.clone()).disabled(unavailable).shortcut(hint);
                // Close Pane is destructive: the red trash, as in the pane
                // title menu (WorkspacePane, PopupChrome.mark_danger).
                let item = if closes_pane(menus, path, *index) {
                    item.icon(context_menu::Icon::Asset("trash-2.svg")).danger()
                } else {
                    item
                };
                let item = match check {
                    Some(checked) if one_of_several(menus, path, *index) => item.radio(*checked),
                    Some(checked) => item.check(*checked),
                    None => item,
                };
                items.push(Some(item));
            }
        }
    }
    Some(items)
}

impl Desktop {
    /// An app menu's icon (MobileMenu.GROUP_ICONS), by translated name.
    fn group_icon(&self, name: &str) -> &'static str {
        GROUP_ICONS.iter().find(|(group, _)| self.label(group) == name).map_or("settings.svg", |(_, icon)| *icon)
    }

    /// The `⋯` pill's face `width` wide: the ellipsis, or the icon bar
    /// (`full` wide when expanded) fading in as it widens.
    pub(crate) fn menu_bar(&self, width: f32, full: f32, groups: &[(usize, String)], now: std::time::Instant) -> Div {
        let progress = self.touch.menu_progress(now);
        let bar = div().relative().w(px(width)).h_full().overflow_hidden().child(pill(progress));
        // MobileMenu._settled: the ellipsis shows only once fully collapsed.
        if !self.touch.menu_expanded && !self.touch.menu_moving(now) {
            return bar.child(
                div()
                    .id("expand-menu")
                    .group("expand-menu")
                    .cursor_pointer()
                    .role(Role::Button)
                    .aria_label(self.label("Expand menu"))
                    .tooltip(crate::browser::hint(self.label("Expand menu")))
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    // The hover fills the pill, not its taller touch target.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(PILL_TRIM))
                            .bottom(px(PILL_TRIM))
                            .rounded_full()
                            .group_hover("expand-menu", |style| style.bg(gpui::white().opacity(0.12))),
                    )
                    .child(svg().path("ellipsis.svg").size(px(24.)).text_color(gpui::white().opacity(0.7))),
            );
        }
        let open = self.touch.menu.as_ref().and_then(|path| path.first().copied());
        let icons = groups
            .iter()
            .map(|(index, name)| icon_button(("menu-group", *index), self.group_icon(name), name.clone(), open == Some(*index)));
        // MobileMenu's scroll container: icons that overflow slide sideways
        // under a finger (`touch::slide`), with the lists' rubber band.
        let scroller = div()
            .id(touch::MENU_ICONS)
            .w(px(mobile_menu::icons_width(full)))
            .h_full()
            .flex_none()
            .overflow_x_scroll()
            .track_scroll(self.lists.get(touch::MENU_ICONS, true).handle())
            .flex()
            .children(icons);
        let row = div()
            .absolute()
            .left(px(mobile_menu::PAD))
            .top_0()
            .w(px(mobile_menu::row_width(full)))
            .h_full()
            .opacity(progress)
            .flex()
            .child(scroller)
            .child(icon_button("collapse-menu", "chevron-up.svg", self.label("Collapse menu"), false));
        bar.child(row)
    }

    /// Whether the `⋯` menu uses the mobile single-panel stack with `← Back`
    /// rows (mobile platforms or touch-controls mode) vs desktop cascading flyouts.
    fn is_mobile_menu(&self) -> bool {
        cfg!(any(target_os = "ios", target_os = "android")) || self.touch.enabled
    }

    fn record_cascade_viewport(&self, viewport: Size<Pixels>, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        let size = [f32::from(viewport.width), f32::from(viewport.height)];
        cx.default_global::<CascadeMenus>().0.entry(me).or_default().viewport = Some(size);
    }

    fn clear_cascade_menu(&self, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        if let Some(state) = cx.default_global::<CascadeMenus>().0.get_mut(&me) {
            state.clear_menu();
        }
    }

    /// A tap `x` points from the `⋯` bar's left: expand, collapse, or open
    /// or close an icon's menu (MobileMenu._activate_menu).
    pub(crate) fn menu_bar_tap(&mut self, x: f32, win: &Window, cx: &mut Context<Self>) {
        self.record_cascade_viewport(win.viewport_size(), cx);
        let groups = menu_groups(cx);
        self.touch.menu_groups = groups.len();
        let full = self.touch.menu_full_width(f32::from(win.viewport_size().width));
        let now = Some(std::time::Instant::now());
        match touch::menu_tap(self.touch.menu_expanded, groups.len(), full, x, self.menu_icons_scrolled()) {
            touch::MenuTap::Expand => {
                self.touch.set_menu_expanded(true, now);
            }
            touch::MenuTap::Collapse => {
                self.touch.set_menu_expanded(false, now);
                self.clear_cascade_menu(cx);
            }
            touch::MenuTap::Group(slot) => {
                let index = groups[slot].0;
                let open = self.touch.menu.as_ref().and_then(|path| path.first()) == Some(&index);
                self.touch.menu = (!open).then(|| vec![index]);
                self.clear_cascade_menu(cx);
                if !open {
                    self.popup_menus.borrow_mut().reopen(LEVELS[0]);
                }
            }
            touch::MenuTap::Nothing => {}
        }
    }

    /// The open menu below its icon on the `⋯` bar whose bottom-left is
    /// `bar`, over a layer that closes it on an outside tap.
    pub(crate) fn main_menu(&self, bar: Point<Pixels>, cx: &mut Context<Self>) -> Option<Div> {
        if self.is_mobile_menu() {
            self.mobile_main_menu(bar, cx)
        } else {
            self.desktop_main_menu(bar, cx)
        }
    }

    /// Mobile/touch `⋯` menu: single panel per level with a visible `← Back`
    /// row at the top of every submenu.
    fn mobile_main_menu(&self, bar: Point<Pixels>, cx: &mut Context<Self>) -> Option<Div> {
        let path = self.touch.menu.as_ref()?;
        let menus = cx.get_menus().unwrap_or_default();
        let slot = groups(&menus).iter().position(|(index, _)| Some(index) == path.first())?;
        let at = point(bar.x + px(mobile_menu::PAD + slot as f32 * mobile_menu::ICON - self.menu_icons_scrolled()), bar.y);
        let app: &App = cx;
        let items = mobile_menu_items(
            &menus,
            path,
            &self.label("Back"),
            &self.label("Panels"),
            |action| self.menu_command_enabled(action, app),
            |cmd| command_hint(&app.global::<commands::ShellBindings>().0, cmd),
        )?;
        let list = context_menu::popup_below(self, LEVELS[(path.len() - 1).min(LEVELS.len() - 1)], at, items, cx, |ui, row, window, cx| {
            ui.choose_main_menu(row, window, cx)
        });
        Some(context_menu::overlay(self, list, |ui| ui.touch.menu = None, cx))
    }

    /// Desktop `⋯` menu: cascading flyout submenus beside their parent row
    /// (modeled on `browser_menu.rs`), with mouse hover/click, keyboard
    /// navigation, and viewport clamping.
    fn desktop_main_menu(&self, bar: Point<Pixels>, cx: &mut Context<Self>) -> Option<Div> {
        let path = self.touch.menu.as_ref()?.clone();
        if path.is_empty() {
            return None;
        }
        let menus = cx.get_menus().unwrap_or_default();
        let slot = groups(&menus).iter().position(|(index, _)| Some(index) == path.first())?;
        let anchor = [
            f32::from(bar.x) + mobile_menu::PAD + slot as f32 * mobile_menu::ICON - self.menu_icons_scrolled(),
            f32::from(bar.y),
        ];

        // Resolve valid cascading levels, stopping if any submenu became stale.
        let mut levels: Vec<(Vec<Row>, Vec<DesktopRow>)> = Vec::with_capacity(path.len());
        for level in 0..path.len() {
            if level > 0 {
                let expected = path[level];
                let has_trigger = levels[level - 1]
                    .0
                    .iter()
                    .any(|row| matches!(row, Row::Submenu { index, .. } if *index == expected));
                if !has_trigger {
                    break;
                }
            }
            let level_path = &path[..=level];
            let Some(raw_rows) = rows_for_level(&menus, level_path, false) else {
                break;
            };
            let resolved: Vec<DesktopRow> = raw_rows
                .iter()
                .map(|row| match row {
                    Row::Command { index, disabled, .. } => {
                        let action = command(&menus, level_path, *index);
                        let unavailable = *disabled
                            || action.as_ref().is_some_and(|action| !self.menu_command_enabled(&**action, cx));
                        let hint = action
                            .as_deref()
                            .and_then(bindable_menu_action)
                            .and_then(|cmd| command_hint(&cx.global::<commands::ShellBindings>().0, cmd));
                        let danger = closes_pane(&menus, level_path, *index);
                        DesktopRow { row: row.clone(), unavailable, hint, danger, radio: one_of_several(&menus, level_path, *index) }
                    }
                    _ => DesktopRow { row: row.clone(), unavailable: false, hint: None, danger: false, radio: false },
                })
                .collect();
            levels.push((raw_rows, resolved));
        }
        if levels.is_empty() {
            return None;
        }

        let me = cx.entity_id();
        let (viewport, selected, scrolls) = {
            let state = cx.default_global::<CascadeMenus>().0.entry(me).or_default();
            while state.scrolls.len() < levels.len() {
                state.scrolls.push(ScrollHandle::new());
            }
            while state.level_paths.len() < levels.len() {
                state.level_paths.push(Vec::new());
            }
            for level in 0..levels.len() {
                let target = &path[..=level];
                if state.level_paths[level].as_slice() != target {
                    state.level_paths[level] = target.to_vec();
                    state.scrolls[level].set_offset(Point::default());
                }
            }
            state.level_paths.truncate(levels.len());
            (
                state.viewport.unwrap_or(DEFAULT_VIEWPORT),
                state.selected,
                state.scrolls[..levels.len()].to_vec(),
            )
        };

        let bottom_inset = if self.touch.enabled && self.touch.strip {
            touch::KEY_STRIP_HEIGHT
        } else {
            0.
        };
        let dismiss = move |ui: &mut Desktop, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Desktop>| {
            ui.touch.menu = None;
            ui.clear_cascade_menu(cx);
            cx.stop_propagation();
            cx.notify();
        };
        let viewport_tracker = canvas(
            move |_, window, cx| {
                let size = window.viewport_size();
                let next = [f32::from(size.width), f32::from(size.height)];
                let state = cx.default_global::<CascadeMenus>().0.entry(me).or_default();
                if state.viewport.replace(next) != Some(next) {
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0();

        let mut overlay = div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(MouseButton::Left, cx.listener(dismiss))
                    .on_mouse_down(MouseButton::Right, cx.listener(dismiss)),
            )
            .child(viewport_tracker);

        let deepest = levels.len() - 1;
        let mut parent_rect: Option<PanelRect> = None;
        let mut next_trigger_top = CASCADE_PANEL_INSET;
        let mut prefer_left = false;

        for (level, ((raw_rows, resolved), scroll_handle)) in levels.into_iter().zip(scrolls.into_iter()).enumerate() {
            let preferred_w = cascade_panel_width(&resolved);
            let content_h = cascade_content_height(&raw_rows);
            let rect = match parent_rect {
                None => place_root_panel(anchor, preferred_w, content_h, viewport, bottom_inset),
                Some(parent) => {
                    let (child_rect, next_left) = place_child_panel(
                        parent,
                        next_trigger_top,
                        preferred_w,
                        content_h,
                        viewport,
                        bottom_inset,
                        prefer_left,
                    );
                    prefer_left = next_left;
                    child_rect
                }
            };
            let has_leading = resolved
                .iter()
                .any(|item| item.danger || matches!(item.row, Row::Command { check: Some(_), .. }));
            let open_child = path.get(level + 1).copied();

            let mut panel = div()
                .id(("main-menu-cascade", level))
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px(rect.w))
                .h(px(rect.h))
                .flex()
                .flex_col()
                .map(context_menu::panel)
                .text_size(px(DESKTOP_TEXT))
                .when(rect.scroll, |d| d.overflow_y_scroll().track_scroll(&scroll_handle))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

            for (row_pos, item) in resolved.into_iter().enumerate() {
                if matches!(item.row, Row::Separator) {
                    panel = panel.child(
                        div()
                            .h(px(DESKTOP_SEPARATOR))
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(div().mx(px(4.)).h(px(1.)).w_full().bg(gpui::white().opacity(0.12))),
                    );
                    continue;
                }
                let row_enabled = item.enabled();
                let (entry_index, name, check, submenu_entry) = match &item.row {
                    Row::Submenu { index, name } => (*index, name.clone(), None, Some(*index)),
                    Row::Command { index, name, check, .. } => (*index, name.clone(), *check, None),
                    Row::Back | Row::Separator => continue,
                };
                let is_open = submenu_entry.is_some() && open_child == submenu_entry;
                let is_selected = level == deepest && selected == Some(row_pos);
                let lit = is_open || is_selected;
                let color = if item.danger { rgb(0xff625c) } else { rgb(0xfafafa) };
                let text_color: Hsla = if item.unavailable { context_menu::disabled() } else { color.into() };
                let leading = if let Some(checked) = check {
                    let mark = if item.radio { crate::rename::chrome::radio(checked) } else { crate::rename::chrome::check(checked) };
                    Some(mark.into_any_element())
                } else if item.danger {
                    Some(svg().path("trash-2.svg").size(px(DESKTOP_ICON)).flex_none().text_color(text_color).into_any_element())
                } else if has_leading {
                    Some(div().w(px(16.)).flex_none().into_any_element())
                } else {
                    None
                };
                let tooltip = item.hint.as_ref().map(|hint| format!("{name} ({hint})"));
                let trailing = if submenu_entry.is_some() {
                    Some(div().flex_none().opacity(0.75).child("›").into_any_element())
                } else {
                    item.hint.map(|hint| {
                        div().flex_none().pl(px(8.)).text_size(px(12.)).opacity(0.5).child(hint).into_any_element()
                    })
                };

                let row_div = div()
                    .id(("main-menu-item", level * 1024 + row_pos))
                    .role(Role::MenuItem)
                    .aria_label(name.clone())
                    .h(px(DESKTOP_ROW))
                    .flex_none()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .whitespace_nowrap()
                    .text_color(text_color)
                    .when(lit, |d| d.bg(context_menu::hover()))
                    .children(leading)
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .children(trailing)
                    .when_some(tooltip, |d, tip| d.tooltip(crate::browser::hint(tip)))
                    .on_hover(cx.listener(move |ui, hovered: &bool, _, cx| {
                        if !*hovered {
                            return;
                        }
                        let Some(path) = ui.touch.menu.as_mut() else { return };
                        let me = cx.entity_id();
                        let mut sel = cx
                            .try_global::<CascadeMenus>()
                            .and_then(|all| all.0.get(&me))
                            .and_then(|state| state.selected);
                        if cascade_hover(path, &mut sel, level, row_pos, submenu_entry, row_enabled) {
                            cx.default_global::<CascadeMenus>().0.entry(me).or_default().selected = sel;
                            cx.notify();
                        }
                    }))
                    .when(row_enabled, |d| {
                        d.cursor_pointer()
                            .hover(|s| s.bg(context_menu::hover()))
                            .on_click(cx.listener(move |ui, _, window, cx| {
                                let Some(path) = ui.touch.menu.as_mut() else { return };
                                let me = cx.entity_id();
                                let mut sel = cx
                                    .try_global::<CascadeMenus>()
                                    .and_then(|all| all.0.get(&me))
                                    .and_then(|state| state.selected);
                                if cascade_click(path, &mut sel, level, submenu_entry) {
                                    let level_path = path[..=level].to_vec();
                                    let action = command(&cx.get_menus().unwrap_or_default(), &level_path, entry_index);
                                    ui.touch.menu = None;
                                    ui.clear_cascade_menu(cx);
                                    if let Some(action) = action {
                                        window.dispatch_action(action, cx);
                                    }
                                } else {
                                    cx.default_global::<CascadeMenus>().0.entry(me).or_default().selected = sel;
                                }
                                cx.notify();
                            }))
                    });
                panel = panel.child(row_div);
            }

            overlay = overlay.child(panel);
            if let Some(open_entry) = open_child
                && let Some(trigger_pos) = raw_rows
                    .iter()
                    .position(|row| matches!(row, Row::Submenu { index, .. } if *index == open_entry))
            {
                let scroll_y = if rect.scroll { f32::from(scroll_handle.offset().y) } else { 0. };
                next_trigger_top = (cascade_row_top(&raw_rows, trigger_pos) + scroll_y)
                    .clamp(CASCADE_PANEL_INSET, (rect.h - CASCADE_PANEL_INSET).max(CASCADE_PANEL_INSET));
                parent_rect = Some(rect);
            }
        }

        Some(overlay)
    }

    /// Fonts… applies to the local server only.
    pub(crate) fn fonts_menu_enabled(&self) -> bool {
        !self.connection.client.is_remote()
    }

    /// Multi-Monitor requires a ready workspace outside a presentation window.
    pub(crate) fn multi_monitor_menu_enabled(&self) -> bool {
        self.workspace_topology_ready && self.presentation.is_none()
    }

    /// TerminalHost's `enabled` callbacks: Fonts… applies to the local server
    /// only, Multi-Monitor needs primary,
    /// and live session commands require a connected server (and a target).
    pub(super) fn menu_command_enabled(&self, action: &dyn gpui::Action, cx: &App) -> bool {
        use graffitty_client_config::bindings::Action as BindAction;
        if action.partial_eq(&rename::Fonts) {
            return self.fonts_menu_enabled();
        }
        if action.as_any().is::<commands::SelectSession>() {
            return self.workspace_topology_ready && !self.messages.server_lost();
        }
        if action.partial_eq(&commands::LastSession) {
            return self.workspace_topology_ready
                && !self.messages.server_lost()
                && graffitty_client_core::remote_state::last_session(
                    &self.sessions,
                    &self.last_session,
                    &self.workspace,
                )
                .is_some();
        }
        if let Some(binding) = bindable_menu_action(action) {
            match binding {
                BindAction::NewSession | BindAction::RenameSession => {
                    return self.workspace_topology_ready && !self.messages.server_lost();
                }
                BindAction::NextSession | BindAction::PreviousSession => {
                    return self.workspace_topology_ready
                        && self.can_step_session(if matches!(binding, BindAction::NextSession) { 1 } else { -1 }, cx);
                }
                BindAction::LastSession => {
                    return self.workspace_topology_ready
                        && !self.messages.server_lost()
                        && graffitty_client_core::remote_state::last_session(
                            &self.sessions,
                            &self.last_session,
                            &self.workspace,
                        )
                        .is_some();
                }
                _ => {}
            }
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            if action.partial_eq(&monitor_windows::MultiMonitor) {
                return self.multi_monitor_menu_enabled();
            }
        }
        let _ = cx;
        true
    }

    fn choose_main_menu(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.touch.menu.as_mut() else { return };
        match row {
            Row::Back => {
                menu_back(&mut self.touch.menu);
            }
            Row::Separator => {}
            Row::Submenu { index, .. } => {
                path.push(index);
                let depth = (path.len() - 1).min(LEVELS.len() - 1);
                self.popup_menus.borrow_mut().reopen(LEVELS[depth]);
            }
            Row::Command { index, disabled, .. } => {
                if disabled {
                    return;
                }
                let action = command(&cx.get_menus().unwrap_or_default(), path, index);
                if action.as_deref().is_some_and(|action| !self.menu_command_enabled(action, cx)) {
                    return;
                }
                self.touch.menu = None;
                if let Some(action) = action {
                    window.dispatch_action(action, cx);
                }
            }
        }
        cx.notify();
    }

    /// A key while the `⋯` menu is open (TouchMenu._key); the menu takes
    /// every key, so none reaches a pane. Escape closes it, Left goes Back,
    /// Up/Down/Enter/Right navigate, and a row's own shortcut runs it.
    pub(crate) fn main_menu_key(
        &mut self,
        k: &Keystroke,
        action: input::KeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !main_menu_key_allows(&k.key, action) {
            return;
        }
        let was_open = self.touch.menu.is_some();
        if self.is_mobile_menu() {
            self.mobile_main_menu_key(k, window, cx);
        } else {
            self.desktop_main_menu_key(k, window, cx);
        }
        if was_open {
            palette::track_palette_close_key(&mut self.held, &k.key, self.touch.menu.is_some());
        }
    }

    fn mobile_main_menu_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.touch.menu.clone() else { return };
        let level = LEVELS[(path.len() - 1).min(LEVELS.len() - 1)];
        match k.key.as_str() {
            "escape" => self.touch.menu = None,
            "left" if path.len() > 1 => {
                menu_back(&mut self.touch.menu);
            }
            key => match context_menu::navigate(self, level, key) {
                context_menu::NavKey::Activate(activate) => activate(self, window, cx),
                context_menu::NavKey::Moved => {}
                context_menu::NavKey::Other => {
                    let menus = cx.get_menus().unwrap_or_default();
                    let chord = commands::key_chord(k);
                    let bindings = &self.settings.bindings;
                    let own = rows(&menus, &path).into_iter().flatten().find(|row| match row {
                        Row::Command { index, disabled: false, .. } => command(&menus, &path, *index).is_some_and(|action| {
                            self.menu_command_enabled(&*action, cx)
                                && bindable_menu_action(&*action).is_some_and(|command| {
                                    let shortcut = graffitty_client_config::bindings::Shortcut { prefix: false, chord: chord.clone() };
                                    bindings.action_for(&shortcut) == Some(command) && !bindings.conditions.contains_key(&shortcut)
                                })
                        }),
                        _ => false,
                    });
                    if let Some(row) = own {
                        self.choose_main_menu(row, window, cx);
                    }
                }
            },
        }
        cx.notify();
    }

    fn desktop_main_menu_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut path) = self.touch.menu.clone() else { return };
        let menus = cx.get_menus().unwrap_or_default();
        let me = cx.entity_id();
        let mut selected = cx
            .try_global::<CascadeMenus>()
            .and_then(|all| all.0.get(&me))
            .and_then(|state| state.selected);

        let outcome = cascade_key(&k.key, &mut path, &mut selected, &menus, |level_path, row| match row {
            Row::Submenu { .. } => true,
            Row::Command { index, disabled, .. } => {
                !*disabled
                    && command(&menus, level_path, *index)
                        .is_some_and(|action| self.menu_command_enabled(&*action, cx))
            }
            Row::Back | Row::Separator => false,
        });

        match outcome {
            CascadeKeyOutcome::Close => {
                self.touch.menu = None;
                self.clear_cascade_menu(cx);
            }
            CascadeKeyOutcome::Moved { level, row } => {
                self.touch.menu = Some(path);
                let state = cx.default_global::<CascadeMenus>().0.entry(me).or_default();
                state.selected = row;
                if let Some(row_pos) = row
                    && let Some(handle) = state.scrolls.get(level)
                {
                    handle.scroll_to_item(row_pos);
                }
            }
            CascadeKeyOutcome::RunCommand { level, entry_index } => {
                let level_path = &path[..=level];
                let action = command(&menus, level_path, entry_index);
                self.touch.menu = None;
                self.clear_cascade_menu(cx);
                if let Some(action) = action {
                    window.dispatch_action(action, cx);
                }
            }
            CascadeKeyOutcome::Unhandled => {
                self.touch.menu = Some(path.clone());
                let chord = commands::key_chord(k);
                let bindings = &self.settings.bindings;
                let own = rows_for_level(&menus, &path, false).into_iter().flatten().find_map(|row| match row {
                    Row::Command { index, disabled: false, .. } => command(&menus, &path, index).filter(|action| {
                        self.menu_command_enabled(&**action, cx)
                            && bindable_menu_action(&**action).is_some_and(|cmd| {
                                let shortcut = graffitty_client_config::bindings::Shortcut {
                                    prefix: false,
                                    chord: chord.clone(),
                                };
                                bindings.action_for(&shortcut) == Some(cmd)
                                    && !bindings.conditions.contains_key(&shortcut)
                            })
                    }),
                    _ => None,
                });
                if let Some(action) = own {
                    self.touch.menu = None;
                    self.clear_cascade_menu(cx);
                    window.dispatch_action(action, cx);
                }
            }
        }
        cx.notify();
    }

    /// Android Back reached the workspace: it closes what is open, or is
    /// left to switch windows.
    pub(crate) fn back_key(&mut self, action: input::KeyAction, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        if action == input::KeyAction::Press && self.back_closes(window, cx)? {
            cx.stop_propagation();
            cx.notify();
        }
        Ok(())
    }

    fn back_closes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<bool> {
        if self.close_state.failure.take().is_some() {
            return Ok(true);
        }
        if self.pending_close.is_some() {
            let handled = self.close_dialog_key(&Keystroke::parse("escape")?, input::KeyAction::Press, cx)?;
            self.held.remove("escape");
            return Ok(handled);
        }
        // WorkspaceMenus.dismiss: one Back closes the whole `⋯` menu and every
        // pane popup menu, and folds the icon bar, at once.
        let mut dismissed = self.touch.menu.take().is_some();
        if dismissed {
            self.clear_cascade_menu(cx);
        }
        if self.dictation.dismiss_menu() {
            dismissed = true;
        }
        // A mod dialog or popup draws above the workspace menus and dialogs:
        // Back closes the topmost one, as Escape does (`mod_overlay_key`).
        if back_reaches_mod_overlay(
            dismissed || self.touch.menu_expanded,
            self.editor.is_some(),
            self.dictation.key_form_open(),
        ) && self.mod_overlay_key(&Keystroke::parse("escape")?, input::KeyAction::Press, cx)
        {
            return Ok(true);
        }
        dismissed |= self.empty_context.take().is_some();
        let text_menu_visible = self.text_menu_visible_in_window(cx);
        dismissed |= dismiss_text_menu(&mut self.messages.menu, text_menu_visible);
        dismissed |= self.title_context.take().is_some();
        dismissed |= self.link_menu.take().is_some();
        let toolbar_menu_visible = self
            .browser_toolbar_menu
            .is_some_and(|(pane, _)| self.metadata.contains_key(&pane));
        let address_menu_visible = self.pane.is_some_and(|id| self.address_editing(id));
        let find_menu_visible = self
            .find
            .menu
            .is_some_and(|(pane, _)| self.pane == Some(pane) && self.find.has_focus(pane));
        dismissed |= dismiss_browser_popups(
            &mut self.browser_toolbar_menu,
            toolbar_menu_visible,
            &mut self.address.menu,
            address_menu_visible,
            &mut self.find.menu,
            find_menu_visible,
        );
        if self.osc_clipboard.consent.is_some() {
            self.clipboard_consent_key("escape", cx);
            return Ok(true);
        }
        if self.empty_session.is_failed() {
            self.cancel_empty_session(cx);
            return Ok(true);
        }
        if self.messages.dialog.is_some() {
            self.close_text_dialog(window, cx);
            return Ok(true);
        }
        if self.touch.menu_expanded {
            self.touch.set_menu_expanded(false, None);
            dismissed = true;
        }
        if dismissed {
            return Ok(true);
        }
        if !self.escape_closes() {
            return Ok(false);
        }
        self.key(&Keystroke::parse("escape")?, input::KeyAction::Press, window, cx)?;
        // No release follows: nothing waits for one.
        self.held.remove("escape");
        Ok(true)
    }

    /// The states `Desktop::key` hands Escape to before any pane; keep the
    /// two in step, so Back's Escape can never reach a terminal.
    fn escape_closes(&self) -> bool {
        self.checkpoint_embedded()
            || self.graph.wire_menu.is_some()
            || self.graph.reroute_menu.is_some()
            || self.graph.port_choice.is_some()
            || self.geometry.is_some()
            || self.title_context.is_some()
            || self.link_menu.is_some()
            || self.editor.is_some()
            || self.menu_items().is_some()
            || (self.history_open() && !self.queue_windowed())
            || self.graph.drag.is_some()
            || self.graph.cut.is_some()
            || self.graph.open
            || self.tab_menu.open
            || self.palette.open
            || self.dictation.key_form_open()
            || self.dictation.bar_focused()
    }

    /// iOS has no Back key: `‹` returns to the server list.
    #[cfg(target_os = "ios")]
    pub(crate) fn back_to_servers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("back-to-servers")
            // TerminalTabBar: navigation.add_back(..., tr("Servers")).
            .role(Role::Button)
            .aria_label(self.label("Servers"))
            .size(px(28.))
            .mt(px(8.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .hover(|s| s.bg(gpui::white().opacity(0.10)))
            .active(|s| s.bg(gpui::white().opacity(0.16)))
            .child(tab_menu::TabIcon::Back.element())
            .on_click(cx.listener(|ui, _, _, cx| {
                ui.tab_menu.open = false;
                ui.touch.menu = None;
                let result = ui.perform(graffitty_client_config::bindings::Action::Servers, cx);
                ui.result(result, cx);
                cx.notify();
            }))
    }
}

/// Whether Back reaches an in-window mod overlay before what lies under it.
/// Only the touch layer (its `⋯` and dictation menus, the expanded icon
/// bar), the rename editor and the dictation key form draw above overlays;
/// those close first.
fn back_reaches_mod_overlay(touch_layer_open: bool, editor_open: bool, key_form_open: bool) -> bool {
    !touch_layer_open && !editor_open && !key_form_open
}

/// Dismisses open in-app browser popups (`browser_toolbar_menu`,
/// `address.menu`, and `find.menu`) on Android Back, returning whether any
/// visible popup was closed. Hidden stale state is still cleared without
/// consuming Back.
fn dismiss_browser_popups<Toolbar, Addr, Find>(
    browser_toolbar_menu: &mut Option<Toolbar>,
    toolbar_visible: bool,
    address_menu: &mut Option<Addr>,
    address_visible: bool,
    find_menu: &mut Option<Find>,
    find_visible: bool,
) -> bool {
    let mut dismissed = false;
    if browser_toolbar_menu.take().is_some() {
        dismissed |= toolbar_visible;
    }
    if address_menu.take().is_some() {
        dismissed |= address_visible;
    }
    if find_menu.take().is_some() {
        dismissed |= find_visible;
    }
    dismissed
}

/// Dismisses an open `messages.menu` on Android Back, returning whether a
/// visible menu was closed. Hidden stale state is still cleared without
/// consuming Back.
fn dismiss_text_menu<TextMenu>(menu: &mut Option<TextMenu>, visible: bool) -> bool {
    menu.take().is_some() && visible
}

/// Clears transient root-level workspace popups (`empty_context`,
/// `browser_toolbar_menu`, and `messages.menu`) on session/connection
/// transitions and window blur.
pub(super) fn clear_transient_workspace_popups<Empty, Toolbar, TextMenu>(
    empty_context: &mut Option<Empty>,
    browser_toolbar_menu: &mut Option<Toolbar>,
    text_menu: &mut Option<TextMenu>,
) {
    *empty_context = None;
    *browser_toolbar_menu = None;
    *text_menu = None;
}

#[cfg(test)]
mod back_tests {
    use super::{
        back_reaches_mod_overlay, clear_transient_workspace_popups, dismiss_browser_popups,
        dismiss_text_menu,
    };

    #[test]
    fn back_closes_a_mod_overlay_only_once_nothing_above_it_is_open() {
        assert!(back_reaches_mod_overlay(false, false, false));
        // The touch menu, the rename editor and the key form draw above it.
        assert!(!back_reaches_mod_overlay(true, false, false));
        assert!(!back_reaches_mod_overlay(false, true, false));
        assert!(!back_reaches_mod_overlay(false, false, true));
    }

    #[test]
    fn back_dismisses_visible_browser_toolbar_and_field_menus_without_swallowing_stale_state() {
        let mut toolbar = Some((1001_u64, (10.0_f32, 20.0_f32)));
        let mut address: Option<(f32, f32)> = None;
        let mut find: Option<(u64, (f32, f32))> = None;
        assert!(dismiss_browser_popups(
            &mut toolbar,
            true,
            &mut address,
            false,
            &mut find,
            false,
        ));
        assert!(toolbar.is_none());

        let mut address = Some((12.0_f32, 24.0_f32));
        assert!(dismiss_browser_popups(
            &mut toolbar,
            false,
            &mut address,
            true,
            &mut find,
            false,
        ));
        assert!(address.is_none());

        let mut find = Some((1001_u64, (16.0_f32, 32.0_f32)));
        assert!(dismiss_browser_popups(
            &mut toolbar,
            false,
            &mut address,
            false,
            &mut find,
            true,
        ));
        assert!(find.is_none());

        // Hidden stale state is cleaned up without consuming Android Back.
        let mut toolbar = Some((9999_u64, (1.0_f32, 2.0_f32)));
        let mut address = Some((3.0_f32, 4.0_f32));
        let mut find = Some((9999_u64, (5.0_f32, 6.0_f32)));
        assert!(!dismiss_browser_popups(
            &mut toolbar,
            false,
            &mut address,
            false,
            &mut find,
            false,
        ));
        assert!(toolbar.is_none());
        assert!(address.is_none());
        assert!(find.is_none());

        assert!(!dismiss_browser_popups(
            &mut toolbar,
            false,
            &mut address,
            false,
            &mut find,
            false,
        ));
    }

    #[test]
    fn back_dismisses_visible_text_menu_without_swallowing_stale_state() {
        let mut menu = Some(("messages", (10.0_f32, 20.0_f32)));
        assert!(dismiss_text_menu(&mut menu, true));
        assert!(menu.is_none());

        // Hidden stale text menu state is cleaned up without consuming Android Back.
        let mut stale = Some(("delivery", (30.0_f32, 40.0_f32)));
        assert!(!dismiss_text_menu(&mut stale, false));
        assert!(stale.is_none());

        assert!(!dismiss_text_menu(&mut stale, true));
    }

    #[test]
    fn clearing_transient_workspace_popups_resets_empty_slot_and_browser_toolbar_menus() {
        let mut empty_context = Some((7_u64, 2_usize));
        let mut browser_toolbar_menu = Some((1001_u64, (40.0_f32, 50.0_f32)));
        let mut text_menu = Some(("delivery", (12.0_f32, 18.0_f32)));
        clear_transient_workspace_popups(
            &mut empty_context,
            &mut browser_toolbar_menu,
            &mut text_menu,
        );
        assert!(empty_context.is_none());
        assert!(browser_toolbar_menu.is_none());
        assert!(text_menu.is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::{OwnedMenu, Row, groups, menu_back, rows};
    use gpui::{Menu, MenuItem, NoAction};

    #[test]
    fn installed_menu_icons_are_embedded() {
        use gpui::AssetSource;
        let icons = super::GROUP_ICONS.iter().map(|(_, path)| *path);
        for path in icons.chain(["ellipsis.svg", "ellipsis-vertical.svg", "chevron-up.svg", "settings.svg", "zoom-in.svg"]) {
            let data = crate::dock::Icons.load(path).unwrap().unwrap_or_else(|| panic!("missing {path}"));
            assert!(matches!(data, std::borrow::Cow::Borrowed(_)), "{path}");
        }
    }

    fn menus() -> Vec<OwnedMenu> {
        vec![
            // macOS-only items are compiled out elsewhere: an empty menu.
            Menu { name: "Graffitty".into(), items: vec![], disabled: false },
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::separator(),
                    MenuItem::action("Overview", NoAction),
                    MenuItem::checked_action("Toggle Side Panels", NoAction, true),
                    MenuItem::checked_action("Agents", NoAction, false),
                    MenuItem::separator(),
                    MenuItem::separator(),
                    MenuItem::submenu(Menu { name: "World".into(), items: vec![MenuItem::checked_action("Flat 2D", NoAction, true)], disabled: false }),
                    MenuItem::submenu(Menu { name: "Empty".into(), items: vec![], disabled: false }),
                    MenuItem::separator(),
                ],
                disabled: false,
            },
            Menu { name: "Help".into(), items: vec![MenuItem::action("Info", NoAction), MenuItem::action("Off", NoAction).disabled(true)], disabled: false },
        ]
        .into_iter()
        .map(Menu::owned)
        .collect()
    }

    fn command(index: usize, name: &str, check: Option<bool>) -> Row {
        Row::Command { index, name: name.into(), check, disabled: false }
    }

    #[test]
    fn only_worlds_and_their_settings_are_one_of_several() {
        let setting = crate::world_settings::SetWorldSetting {
            world: "flat-3d".into(), setting: "tab_switch.effect".into(), value: true.into(),
        };
        let menus = [Menu { name: "View".into(), disabled: false, items: vec![
            MenuItem::checked_action("Flat", crate::framing::World::Flat2D, true),
            MenuItem::checked_action("Turn", setting, false),
            MenuItem::checked_action("Agents Panel", NoAction, true),
        ] }.owned()];
        assert_eq!([0, 1, 2].map(|index| super::one_of_several(&menus, &[0], index)), [true, true, false]);
    }

    #[test]
    fn the_bar_shows_runnable_menus() {
        assert_eq!(groups(&menus()), [(1, "View".to_owned()), (2, "Help".to_owned())]);
    }

    #[test]
    fn group_count_tracks_added_and_removed_runnable_menus() {
        let mut live = menus();
        assert_eq!(groups(&live).len(), 2);
        live.push(Menu { name: "Empty".into(), items: vec![], disabled: false }.owned());
        assert_eq!(groups(&live).len(), 2, "empty menus do not widen the bar");
        live.push(Menu { name: "World".into(), items: vec![MenuItem::action("Reset", NoAction)], disabled: false }.owned());
        assert_eq!(groups(&live), [(1, "View".to_owned()), (2, "Help".to_owned()), (4, "World".to_owned())]);
        live.pop();
        assert_eq!(groups(&live).len(), 2);
    }

    #[test]
    fn an_app_menu_has_toggles_and_tidy_separators_and_a_submenu_a_back_row() {
        let rows = rows(&menus(), &[1]).unwrap();
        assert_eq!(rows, [
            command(1, "Overview", None),
            command(2, "Toggle Side Panels", Some(true)),
            command(3, "Agents", Some(false)),
            Row::Separator,
            Row::Submenu { index: 6, name: "World".into() },
        ]);
        assert_eq!(super::rows(&menus(), &[1, 6]).unwrap(), [Row::Back, command(0, "Flat 2D", Some(true))]);
    }

    #[test]
    fn a_command_shows_its_direct_key_else_its_prefix_sequence() {
        use graffitty_client_config::bindings::{Action, Chord, Modifiers, ResolvedBindings, Shortcut};
        let chord = |key: &str, ctrl: bool, shift: bool| Chord { modifiers: Modifiers { ctrl, alt: false, shift, meta: false }, key: key.into() };
        let mut bindings = ResolvedBindings {
            prefix: chord("A", true, false),
            actions: Default::default(),
            texts: Default::default(),
            conditions: Default::default(),
        };
        bindings.actions.insert(Action::NewTab, vec![
            Shortcut { prefix: true, chord: chord("C", false, false) },
            Shortcut { prefix: false, chord: chord("T", true, true) },
        ]);
        bindings.actions.insert(Action::Find, vec![Shortcut { prefix: true, chord: chord("Slash", false, false) }]);
        assert_eq!(super::command_hint(&bindings, Action::NewTab), Some("Ctrl+Shift+T".into()));
        assert_eq!(super::command_hint(&bindings, Action::Find), Some("Ctrl+A, /".into()));
        assert_eq!(super::command_hint(&bindings, Action::Copy), None);
    }

    #[test]
    fn a_disabled_command_keeps_its_row_greyed() {
        let rows = rows(&menus(), &[2]).unwrap();
        assert_eq!(rows[1], Row::Command { index: 1, name: "Off".into(), check: None, disabled: true });
    }

    #[test]
    fn stale_paths_and_non_commands_have_nothing() {
        let menus = menus();
        assert_eq!(rows(&menus, &[9]), None);
        assert_eq!(rows(&menus, &[1, 1]), None);
        assert_eq!(rows(&menus, &[]), None);
        assert!(super::command(&menus, &[1], 2).is_some());
        assert!(super::command(&menus, &[1], 6).is_none());
        assert!(super::command(&menus, &[], 1).is_none());
    }

    #[test]
    fn back_climbs_one_level_then_closes() {
        let mut menu = Some(vec![1, 6]);
        assert!(menu_back(&mut menu));
        assert_eq!(menu, Some(vec![1]));
        assert!(menu_back(&mut menu));
        assert_eq!(menu, None);
        // Closed: Back is left to switch windows.
        assert!(!menu_back(&mut menu));
    }

    fn nested_menus() -> Vec<OwnedMenu> {
        vec![
            Menu {
                name: "View".into(),
                items: vec![
                    MenuItem::action("Overview", NoAction),
                    MenuItem::separator(),
                    MenuItem::action("Disabled Item", NoAction).disabled(true),
                    MenuItem::submenu(Menu {
                        name: "World".into(),
                        items: vec![
                            MenuItem::checked_action("Flat 2D", NoAction, true),
                            MenuItem::submenu(Menu {
                                name: "Weather".into(),
                                items: vec![
                                    MenuItem::action("Clear", NoAction),
                                    MenuItem::action("Snow", NoAction),
                                ],
                                disabled: false,
                            }),
                            MenuItem::action("Install…", NoAction),
                        ],
                        disabled: false,
                    }),
                ],
                disabled: false,
            }
            .owned(),
        ]
    }

    #[test]
    fn mobile_submenus_show_visible_back_row_at_every_depth() {
        let menus = nested_menus();
        assert_eq!(super::back_label("Back"), "← Back");
        assert_eq!(super::back_label("뒤로"), "← 뒤로");
        assert_eq!(super::back_label("← Back"), "← Back");

        // Root has no Back row; every submenu depth starts with Row::Back.
        let root = rows(&menus, &[0]).unwrap();
        assert!(!matches!(root.first(), Some(Row::Back)));
        let level1 = rows(&menus, &[0, 3]).unwrap();
        assert_eq!(level1[0], Row::Back);
        assert_eq!(level1[3], command(2, "Install…", None));
        let level2 = rows(&menus, &[0, 3, 1]).unwrap();
        assert_eq!(level2, [Row::Back, command(0, "Clear", None), command(1, "Snow", None)]);

        // Desktop cascading flyouts omit Row::Back at every submenu depth.
        let desktop_level1 = super::rows_for_level(&menus, &[0, 3], false).unwrap();
        assert_eq!(desktop_level1[0], command(0, "Flat 2D", Some(true)));
        assert!(!desktop_level1.contains(&Row::Back));
        let desktop_level2 = super::rows_for_level(&menus, &[0, 3, 1], false).unwrap();
        assert_eq!(desktop_level2, [command(0, "Clear", None), command(1, "Snow", None)]);
    }

    /// The touch popup draws `None` as a divider and gives only enabled rows
    /// press feedback: every group keeps its divider, Back is divided from the
    /// submenu's rows, and only unavailable commands lose feedback.
    #[test]
    fn mobile_menu_items_keep_dividers_and_pressable_rows() {
        let menus = nested_menus();
        let shape = |items: Vec<Option<super::Item<Row>>>| -> Vec<Option<(String, bool)>> {
            items.into_iter().map(|item| item.map(|item| (item.label_text().to_owned(), item.is_disabled()))).collect()
        };
        let item = |label: &str, disabled: bool| Some((label.to_owned(), disabled));

        let root = super::mobile_menu_items(&menus, &[0], "Back", "Panels", |_| true, |_| None).unwrap();
        assert_eq!(shape(root), [
            item("Overview", false),
            None,
            item("Disabled Item", true),
            item("World  ›", false),
        ]);

        let world = super::mobile_menu_items(&menus, &[0, 3], "뒤로", "Panels", |_| true, |_| None).unwrap();
        assert_eq!(shape(world), [
            item("← 뒤로", false),
            None,
            item("Flat 2D", false),
            item("Weather  ›", false),
            item("Install…", false),
        ]);

        // A command the app cannot run now greys out; Back and submenus stay pressable.
        let world = super::mobile_menu_items(&menus, &[0, 3], "Back", "Panels", |_| false, |_| None).unwrap();
        assert_eq!(shape(world), [
            item("← Back", false),
            None,
            item("Flat 2D", true),
            item("Weather  ›", false),
            item("Install…", true),
        ]);
    }

    #[test]
    fn desktop_cascade_places_flyout_beside_parent_row() {
        let menus = nested_menus();
        let viewport = [1280., 800.];
        let root_rows = super::rows_for_level(&menus, &[0], false).unwrap();
        let root_rect = super::place_root_panel([24., 80.], 220., super::cascade_content_height(&root_rows), viewport, 0.);
        assert_eq!(root_rect.x, 24.);
        assert_eq!(root_rect.y, 80.);
        assert!(!root_rect.scroll);

        // Submenu "World" is row 3 (after Overview, Separator, Disabled Item).
        let trigger_top = super::cascade_row_top(&root_rows, 3);
        let child_rows = super::rows_for_level(&menus, &[0, 3], false).unwrap();
        let (child_rect, prefer_left) = super::place_child_panel(
            root_rect,
            trigger_top,
            210.,
            super::cascade_content_height(&child_rows),
            viewport,
            0.,
            false,
        );
        assert!(!prefer_left);
        // Opens to the right of parent with overlap, aligned to the trigger row.
        assert_eq!(child_rect.x, root_rect.x + root_rect.w - super::CASCADE_OVERLAP);
        assert_eq!(child_rect.y + super::CASCADE_PANEL_INSET, root_rect.y + trigger_top);

        // Third level cascades beside the second level.
        let grand_trigger = super::cascade_row_top(&child_rows, 1);
        let grand_rows = super::rows_for_level(&menus, &[0, 3, 1], false).unwrap();
        let (grand_rect, grand_left) = super::place_child_panel(
            child_rect,
            grand_trigger,
            200.,
            super::cascade_content_height(&grand_rows),
            viewport,
            0.,
            prefer_left,
        );
        assert!(!grand_left);
        assert_eq!(grand_rect.x, child_rect.x + child_rect.w - super::CASCADE_OVERLAP);
        assert_eq!(grand_rect.y + super::CASCADE_PANEL_INSET, child_rect.y + grand_trigger);
    }

    #[test]
    fn desktop_cascade_flips_left_and_clamps_to_viewport() {
        let viewport = [1000., 500.];
        // Parent near right and bottom edges.
        let parent = super::place_root_panel([900., 420.], 240., 180., viewport, 0.);
        assert_eq!(parent.x + parent.w, viewport[0] - super::CASCADE_MARGIN);
        assert_eq!(parent.y + parent.h, viewport[1] - super::CASCADE_MARGIN);

        // Child does not fit on the right, so it flips left of parent and clamps vertically.
        let (child, prefer_left) = super::place_child_panel(parent, 140., 220., 200., viewport, 0., false);
        assert!(prefer_left);
        assert_eq!(child.x, parent.x - child.w + super::CASCADE_OVERLAP);
        assert!(child.x >= super::CASCADE_MARGIN);
        assert_eq!(child.y + child.h, viewport[1] - super::CASCADE_MARGIN);

        // Deeper level keeps opening to the left once flipped.
        let (grandchild, still_left) = super::place_child_panel(child, 20., 200., 100., viewport, 0., prefer_left);
        assert!(still_left);
        assert_eq!(grandchild.x, child.x - grandchild.w + super::CASCADE_OVERLAP);

        // Tall menu exceeding viewport height clamps and enables scrolling, respecting bottom inset.
        let tall = super::place_root_panel([20., 80.], 220., 900., [600., 300.], 36.);
        assert!(tall.scroll);
        assert_eq!(tall.y, super::CASCADE_MARGIN);
        assert_eq!(tall.h, 300. - 36. - super::CASCADE_MARGIN * 2.);

        // Narrow viewport clamps child width and keeps it inside bounds.
        let narrow_parent = super::place_root_panel([40., 40.], 220., 120., [260., 400.], 0.);
        let (narrow_child, _) = super::place_child_panel(narrow_parent, 40., 220., 120., [260., 400.], 0., false);
        assert!(narrow_child.x >= super::CASCADE_MARGIN);
        assert!(narrow_child.x + narrow_child.w <= 260. - super::CASCADE_MARGIN);
    }

    #[test]
    fn desktop_cascade_hover_and_click_transitions() {
        let mut path = vec![0];
        let mut selected = None;

        // Hovering a leaf highlights it.
        assert!(super::cascade_hover(&mut path, &mut selected, 0, 0, None, true));
        assert_eq!(path, [0]);
        assert_eq!(selected, Some(0));
        // Re-hovering the same leaf is a no-op.
        assert!(!super::cascade_hover(&mut path, &mut selected, 0, 0, None, true));

        // Hovering a submenu opens its flyout and clears child selection.
        assert!(super::cascade_hover(&mut path, &mut selected, 0, 3, Some(3), true));
        assert_eq!(path, [0, 3]);
        assert_eq!(selected, None);

        // Hovering a nested submenu opens level 2.
        assert!(super::cascade_hover(&mut path, &mut selected, 1, 1, Some(1), true));
        assert_eq!(path, [0, 3, 1]);
        assert_eq!(selected, None);

        // Hovering a sibling leaf in level 0 closes both deeper flyouts.
        assert!(super::cascade_hover(&mut path, &mut selected, 0, 0, None, true));
        assert_eq!(path, [0]);
        assert_eq!(selected, Some(0));

        // Clicking a submenu opens/keeps it open and does not execute a command.
        assert!(!super::cascade_click(&mut path, &mut selected, 0, Some(3)));
        assert_eq!(path, [0, 3]);
        assert_eq!(selected, None);

        // Hovering a disabled row closes deeper flyouts without selecting it.
        assert!(super::cascade_hover(&mut path, &mut selected, 0, 2, None, false));
        assert_eq!(path, [0]);
        assert_eq!(selected, None);

        // Clicking an enabled leaf returns true so the caller runs it and closes.
        assert!(super::cascade_click(&mut path, &mut selected, 0, None));
    }

    #[test]
    fn desktop_cascade_keyboard_navigation() {
        let menus = nested_menus();
        let enabled = |_: &[usize], row: &Row| match row {
            Row::Submenu { .. } => true,
            Row::Command { disabled, .. } => !*disabled,
            Row::Back | Row::Separator => false,
        };
        let mut path = vec![0];
        let mut selected = None;

        // Down starts on row 0 ("Overview"), then skips Separator (1) and Disabled Item (2) to World (3).
        assert_eq!(
            super::cascade_key("down", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 0, row: Some(0) }
        );
        assert_eq!(
            super::cascade_key("down", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 0, row: Some(3) }
        );
        // Right opens "World" submenu and selects its first enabled row ("Flat 2D").
        assert_eq!(
            super::cascade_key("right", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 1, row: Some(0) }
        );
        assert_eq!(path, [0, 3]);

        // Down moves to nested submenu "Weather" (row 1); Enter opens it and selects "Clear" (row 0).
        assert_eq!(
            super::cascade_key("down", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 1, row: Some(1) }
        );
        assert_eq!(
            super::cascade_key("enter", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 2, row: Some(0) }
        );
        assert_eq!(path, [0, 3, 1]);

        // Left closes "Weather" and restores highlight on "Weather" (row 1) in "World".
        assert_eq!(
            super::cascade_key("left", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 1, row: Some(1) }
        );
        assert_eq!(path, [0, 3]);

        // Down moves to "Install…" (row 2, entry index 2); Space activates it.
        assert_eq!(
            super::cascade_key("down", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 1, row: Some(2) }
        );
        assert_eq!(
            super::cascade_key("space", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::RunCommand { level: 1, entry_index: 2 }
        );

        // Left from "World" returns to root with "World" (row 3) highlighted; Up wraps to "Overview" (row 0).
        assert_eq!(
            super::cascade_key("left", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 0, row: Some(3) }
        );
        assert_eq!(path, [0]);
        assert_eq!(
            super::cascade_key("up", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 0, row: Some(0) }
        );

        // Escape closes the entire cascading menu.
        assert_eq!(
            super::cascade_key("escape", &mut path, &mut selected, &menus, enabled),
            super::CascadeKeyOutcome::Close
        );

        // Stale submenu suffix trims cleanly instead of panicking.
        let mut stale = vec![0, 99];
        let mut stale_sel = Some(5);
        assert_eq!(
            super::cascade_key("down", &mut stale, &mut stale_sel, &menus, enabled),
            super::CascadeKeyOutcome::Moved { level: 0, row: Some(0) }
        );
        assert_eq!(stale, [0]);
    }

    #[test]
    fn mobile_view_menu_always_shows_localized_panels_heading_and_preserves_native_mac_menu() {
        use super::commands::ShellCommand;
        use gpui::OwnedMenuItem;
        use graffitty_client_config::bindings::Action;

        let build_view = |with_top_items: bool| -> Vec<OwnedMenu> {
            let mut view_items = Vec::new();
            if with_top_items {
                view_items.push(MenuItem::action("Overview", ShellCommand(Action::Overview)));
                view_items.push(MenuItem::action("Show All Tabs", ShellCommand(Action::ShowAllTabs)));
            }
            view_items.extend([
                MenuItem::separator(),
                MenuItem::checked_action("Agents Panel", ShellCommand(Action::Agents), true),
                MenuItem::checked_action("Sessions Panel", ShellCommand(Action::AllSessions), false),
                MenuItem::checked_action("Pane Status Panel", ShellCommand(Action::PaneStatus), false),
                MenuItem::checked_action("Resource Monitor Panel", ShellCommand(Action::ResourceMonitor), false),
                MenuItem::checked_action("Messages Panel", ShellCommand(Action::Messages), false),
                MenuItem::checked_action("Notifications Panel", ShellCommand(Action::Notifications), false),
                MenuItem::checked_action("Status Line", ShellCommand(Action::StatusLine), true),
                MenuItem::separator(),
                MenuItem::action("Fit to Pane", ShellCommand(Action::FitToPane)),
            ]);
            vec![
                Menu { name: "View".into(), items: view_items, disabled: false }.owned(),
                Menu {
                    name: "Sessions".into(),
                    items: vec![
                        MenuItem::action("New Session", ShellCommand(Action::NewSession)),
                        MenuItem::separator(),
                        MenuItem::checked_action("Sessions Panel", ShellCommand(Action::AllSessions), false),
                    ],
                    disabled: false,
                }
                .owned(),
            ]
        };

        // Native menu tree (macOS menu bar) keeps plain separators with no standalone Panels item.
        let standard = build_view(true);
        assert!(matches!(standard[0].items[2], OwnedMenuItem::Separator));
        assert!(matches!(standard[0].items[10], OwnedMenuItem::Separator));
        assert!(!standard[0].items.iter().any(|item| matches!(item, OwnedMenuItem::Action { name, .. } if name == "Panels")));

        // Mobile ⋯ View menu replaces the separator above Agents Panel with the localized Panels heading
        // and keeps the plain separator below Status Line.
        for panels_label in ["Panels", "패널", "Panneaux"] {
            let items = super::mobile_menu_items(&standard, &[0], "Back", panels_label, |_| true, |_| None).unwrap();
            let heading = items[2].as_ref().expect("Panels heading above Agents Panel");
            assert!(heading.is_heading());
            assert!(heading.is_disabled());
            assert_eq!(heading.label_text(), panels_label);
            assert_eq!(items[1].as_ref().unwrap().label_text(), "Show All Tabs");
            for (item, label) in items[3..=9].iter().zip([
                "Agents Panel", "Sessions Panel", "Pane Status Panel", "Resource Monitor Panel",
                "Messages Panel", "Notifications Panel", "Status Line",
            ]) {
                let row = item.as_ref().unwrap();
                assert!(!row.is_disabled() && !row.is_heading());
                assert_eq!(row.label_text(), label);
            }
            assert_eq!(items[3].as_ref().unwrap().label_text(), "Agents Panel");
            assert_eq!(items[9].as_ref().unwrap().label_text(), "Status Line");
            assert!(items[10].is_none(), "plain separator must remain below Status Line");
            assert_eq!(items[11].as_ref().unwrap().label_text(), "Fit to Pane");
        }

        // Even when no separator precedes Agents Panel (e.g. leading items absent), mobile still inserts the heading.
        let no_leading_sep = build_view(false);
        let items = super::mobile_menu_items(&no_leading_sep, &[0], "Back", "Panels", |_| true, |_| None).unwrap();
        let heading = items[0].as_ref().expect("Panels heading inserted even without preceding separator");
        assert!(heading.is_heading());
        assert_eq!(heading.label_text(), "Panels");
        assert_eq!(items[1].as_ref().unwrap().label_text(), "Agents Panel");
        assert_eq!(items[7].as_ref().unwrap().label_text(), "Status Line");
        assert!(items[8].is_none());

        // Sessions menu's Sessions Panel never gets a spurious Panels heading.
        let sessions_items = super::mobile_menu_items(&standard, &[1], "Back", "Panels", |_| true, |_| None).unwrap();
        assert!(!sessions_items.iter().flatten().any(|item| item.is_heading()));

        // If Agents Panel is absent, the Panels heading still anchors above the first remaining panel toggle.
        let without_agents = vec![Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Overview", ShellCommand(Action::Overview)),
                MenuItem::separator(),
                MenuItem::checked_action("Pane Status Panel", ShellCommand(Action::PaneStatus), false),
                MenuItem::separator(),
                MenuItem::action("Fit to Pane", ShellCommand(Action::FitToPane)),
            ],
            disabled: false,
        }
        .owned()];
        let fallback_items = super::mobile_menu_items(&without_agents, &[0], "Back", "Panels", |_| true, |_| None).unwrap();
        let fallback_heading = fallback_items[1].as_ref().expect("Panels heading above first panel toggle");
        assert!(fallback_heading.is_heading());
        assert_eq!(fallback_heading.label_text(), "Panels");
        assert_eq!(fallback_items[2].as_ref().unwrap().label_text(), "Pane Status Panel");
    }

    #[test]
    fn main_menu_key_blocks_non_arrow_repeats_and_tracks_close_key() {
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        for key in ["up", "down"] {
            assert!(super::main_menu_key_allows(key, KeyAction::Press));
            assert!(super::main_menu_key_allows(key, KeyAction::Repeat));
            assert!(!super::main_menu_key_allows(key, KeyAction::Release));
        }
        for key in ["escape", "enter", "space", "right", "left", "n"] {
            assert!(super::main_menu_key_allows(key, KeyAction::Press));
            assert!(!super::main_menu_key_allows(key, KeyAction::Repeat));
            assert!(!super::main_menu_key_allows(key, KeyAction::Release));
        }

        let mut held = HashSet::new();
        assert!(!crate::palette::track_palette_close_key(&mut held, "right", true));
        assert!(held.is_empty());
        for key in ["escape", "enter", "right"] {
            assert!(crate::palette::track_palette_close_key(&mut held, key, false));
            assert!(held.contains(key));
            assert!(!crate::palette::modal_handles_key(&held, key, KeyAction::Repeat));
            assert!(!crate::palette::modal_handles_key(&held, key, KeyAction::Release));
        }
    }

    /// L80 & L112: the ⋯ pill surface deepens from 0.10 opacity when collapsed
    /// to 0.92 when expanded so it masks pane titles behind the icon bar.
    #[test]
    fn pill_surface_interpolates_from_collapsed_to_expanded_mask() {
        use gpui::{Fill, Hsla, Styled, rgb};
        for (progress, expected_alpha) in [(0.0_f32, 0.10_f32), (0.5, 0.51), (1.0, 0.92)] {
            let mut surface = super::pill(progress);
            assert_eq!(
                surface.style().background,
                Some(Fill::from(Hsla::from(rgb(0x0e0e11)).opacity(expected_alpha))),
                "pill background opacity at progress={progress}"
            );
        }
    }

    /// Interior pointer coordinates in both 800×600 window and 400×300 canvas
    /// viewports place the root panel directly at the pointer without clamping
    /// drift, and the first row starts at `panel.y + CASCADE_PANEL_INSET`.
    #[test]
    fn root_panel_opens_at_interior_pointer_coordinates_and_aligns_first_row() {
        let menus = nested_menus();
        let root_rows = super::rows_for_level(&menus, &[0], false).unwrap();
        let content_h = super::cascade_content_height(&root_rows);
        assert_eq!(super::cascade_row_top(&root_rows, 0), super::CASCADE_PANEL_INSET);

        for (viewport, anchor) in [
            ([800.0_f32, 600.0], [50.0_f32, 40.0]),
            ([400.0, 300.0], [50.0, 40.0]),
            ([800.0, 600.0], [180.0, 145.0]),
            ([400.0, 300.0], [120.0, 95.0]),
        ] {
            let rect = super::place_root_panel(anchor, 220., content_h, viewport, 0.);
            assert_eq!([rect.x, rect.y], anchor, "viewport={viewport:?} anchor={anchor:?}");
            assert!(!rect.scroll);
            let first_row_top = rect.y + super::cascade_row_top(&root_rows, 0);
            assert_eq!(first_row_top, anchor[1] + super::CASCADE_PANEL_INSET);
        }
    }

    /// Dynamically added and replaced submenus use `context_menu::panel`'s rounded
    /// translucent chrome and preserve every row's exact `Action` identity across
    /// mobile and desktop cascade paths.
    #[test]
    fn dynamic_menus_and_submenus_keep_shared_panel_chrome_and_action_identity() {
        use super::commands::ShellCommand;
        use gpui::{AbsoluteLength, DefiniteLength, Fill, Hsla, OwnedMenuItem, Rgba, Styled, div, point, px};
        use graffitty_client_config::bindings::Action;

        let mut live = vec![
            Menu {
                name: "Pane".into(),
                items: vec![
                    MenuItem::action("Close pane", ShellCommand(Action::ClosePane)),
                    MenuItem::action("Overview", ShellCommand(Action::Overview)),
                ],
                disabled: false,
            }
            .owned(),
        ];

        // Dynamically append a submenu after initial menu construction.
        live[0].items.push(OwnedMenuItem::Submenu(
            Menu {
                name: "Dynamic".into(),
                items: vec![MenuItem::action("Fit to Pane", ShellCommand(Action::FitToPane))],
                disabled: false,
            }
            .owned(),
        ));

        let parent_rows = rows(&live, &[0]).unwrap();
        assert_eq!(parent_rows.len(), 3);
        assert!(matches!(parent_rows[2], Row::Submenu { index: 2, .. }));
        let close_action = super::command(&live, &[0], 0).expect("parent action preserved");
        assert!(close_action.partial_eq(&ShellCommand(Action::ClosePane)));
        assert_eq!(super::bindable_menu_action(close_action.as_ref()), Some(Action::ClosePane));
        assert!(super::closes_pane(&live, &[0], 0));

        let child_rows = rows(&live, &[0, 2]).unwrap();
        assert_eq!(child_rows[0], Row::Back);
        let child_action = super::command(&live, &[0, 2], 0).expect("submenu action preserved");
        assert!(child_action.partial_eq(&ShellCommand(Action::FitToPane)));
        assert_eq!(super::bindable_menu_action(child_action.as_ref()), Some(Action::FitToPane));

        // Desktop cascade: hovering the dynamically appended submenu opens its flyout without a Back row.
        let desktop_parent = super::rows_for_level(&live, &[0], false).unwrap();
        assert_eq!(desktop_parent.len(), 3);
        assert!(matches!(&desktop_parent[2], Row::Submenu { index: 2, name } if name == "Dynamic"));
        let mut path = vec![0];
        let mut selected = None;
        assert!(super::cascade_hover(&mut path, &mut selected, 0, 2, Some(2), true));
        assert_eq!(path, [0, 2]);
        assert_eq!(selected, None);
        let desktop_child = super::rows_for_level(&live, &path, false).unwrap();
        assert_eq!(desktop_child.len(), 1);
        assert!(!desktop_child.iter().any(|row| matches!(row, Row::Back)));
        assert!(matches!(&desktop_child[0], Row::Command { index: 0, name, .. } if name == "Fit to Pane"));
        assert!(super::cascade_click(&mut path, &mut selected, 1, None));
        let desktop_child_action = super::command(&live, &path, 0).expect("desktop submenu action");
        assert!(desktop_child_action.partial_eq(&ShellCommand(Action::FitToPane)));
        assert_eq!(super::bindable_menu_action(desktop_child_action.as_ref()), Some(Action::FitToPane));

        // Replacing the submenu dynamically keeps parent action identity intact and resolves new child action.
        live[0].items[2] = OwnedMenuItem::Submenu(
            Menu {
                name: "Replaced".into(),
                items: vec![MenuItem::action("New Tab", ShellCommand(Action::NewTab))],
                disabled: false,
            }
            .owned(),
        );
        let parent_items = super::mobile_menu_items(&live, &[0], "Back", "Panels", |_| true, |_| None).unwrap();
        assert_eq!(parent_items[0].as_ref().unwrap().label_text(), "Close pane");
        assert_eq!(parent_items[2].as_ref().unwrap().label_text(), "Replaced  ›");
        let close_after = super::command(&live, &[0], 0).expect("parent action survives submenu replacement");
        assert!(close_after.partial_eq(&ShellCommand(Action::ClosePane)));
        let replaced_action = super::command(&live, &[0, 2], 0).expect("replaced submenu action");
        assert!(replaced_action.partial_eq(&ShellCommand(Action::NewTab)));

        // Desktop cascade after replacement: parent leaf closes flyout, clicking replaced submenu reopens it.
        let desktop_parent_after = super::rows_for_level(&live, &[0], false).unwrap();
        assert_eq!(desktop_parent_after.len(), 3);
        assert!(matches!(&desktop_parent_after[2], Row::Submenu { index: 2, name } if name == "Replaced"));
        assert!(super::cascade_hover(&mut path, &mut selected, 0, 0, None, true));
        assert_eq!(path, [0]);
        assert_eq!(selected, Some(0));
        assert!(super::cascade_click(&mut path, &mut selected, 0, None));
        let desktop_close_after = super::command(&live, &path, 0).expect("desktop parent action survives replacement");
        assert!(desktop_close_after.partial_eq(&ShellCommand(Action::ClosePane)));
        assert_eq!(super::bindable_menu_action(desktop_close_after.as_ref()), Some(Action::ClosePane));

        assert!(!super::cascade_click(&mut path, &mut selected, 0, Some(2)));
        assert_eq!(path, [0, 2]);
        assert_eq!(selected, None);
        let desktop_replaced = super::rows_for_level(&live, &path, false).unwrap();
        assert_eq!(desktop_replaced.len(), 1);
        assert!(!desktop_replaced.iter().any(|row| matches!(row, Row::Back)));
        assert!(matches!(&desktop_replaced[0], Row::Command { index: 0, name, .. } if name == "New Tab"));
        assert!(super::cascade_click(&mut path, &mut selected, 1, None));
        let desktop_replaced_action = super::command(&live, &path, 0).expect("desktop replaced submenu action");
        assert!(desktop_replaced_action.partial_eq(&ShellCommand(Action::NewTab)));
        assert_eq!(super::bindable_menu_action(desktop_replaced_action.as_ref()), Some(Action::NewTab));

        // Shared popup panel chrome applies 10 pt radius, 8 pt padding, 1 px white 14% border,
        // 0.96 translucent near-black fill, and a soft drop shadow.
        let mut panel = crate::context_menu::panel(div());
        let panel_style = panel.style();
        let radius = Some(AbsoluteLength::Pixels(px(10.)));
        assert_eq!(panel_style.corner_radii.top_left, radius);
        assert_eq!(panel_style.corner_radii.top_right, radius);
        assert_eq!(panel_style.corner_radii.bottom_left, radius);
        assert_eq!(panel_style.corner_radii.bottom_right, radius);
        let pad = Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(8.))));
        assert_eq!(panel_style.padding.top, pad);
        assert_eq!(panel_style.padding.right, pad);
        assert_eq!(panel_style.padding.bottom, pad);
        assert_eq!(panel_style.padding.left, pad);
        let mut border_ref = div().border_1();
        assert!(panel_style.border_widths.top.is_some());
        assert_eq!(&panel_style.border_widths, &border_ref.style().border_widths);
        assert_eq!(panel_style.border_color, Some(gpui::white().opacity(0.14)));
        assert_eq!(
            panel_style.background,
            Some(Fill::from(Hsla::from(Rgba { r: 0.055, g: 0.055, b: 0.065, a: 0.96 }))),
        );
        let shadows = panel_style.box_shadow.as_ref().expect("panel shadow");
        assert_eq!(shadows.len(), 1);
        assert_eq!(shadows[0].color, gpui::black().opacity(0.25));
        assert_eq!(shadows[0].offset, point(px(0.), px(3.)));
        assert_eq!(shadows[0].blur_radius, px(10.));
        assert_eq!(shadows[0].spread_radius, px(0.));
        assert!(!shadows[0].inset);
    }
}
