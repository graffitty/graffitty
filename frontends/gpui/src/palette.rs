use super::*;
use graffitty_client_config::bindings::Action;
use graffitty_client_core::command_line::{Candidate, SessionName, TargetTab};

/// What a command line row runs.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    Action(Action),
    /// A menu item that runs a GPUI action of its own.
    Menu(&'static str),
    World(framing::World),
    Trail(usize),
    Profile(String),
    Navigation(&'static str),
    Language(String),
    /// A saved checkpoint: (tag, path).
    Checkpoint(&'static str, String),
    /// A configured `[[menu]]` entry's SendText, OpenPanel or NewChromium.
    Command(checkpoints::configured::MenuCommand),
    /// A configured SetWorldSetting entry.
    WorldSetting(world_settings::SetWorldSetting),
}

impl Target {
    fn value(&self) -> Value {
        match self {
            Self::Action(action) => json!({"action": action.name()}),
            Self::Menu(name) => json!({"menu": name}),
            Self::World(world) => json!({"world": world.selection_path()}),
            Self::Trail(index) => json!({"trail": index}),
            Self::Profile(name) => json!({"profile": name}),
            Self::Navigation(mode) => json!({"navigation": mode}),
            Self::Language(code) => json!({"language": code}),
            Self::Checkpoint(tag, path) => json!({"checkpoint": path, "tag": tag}),
            Self::WorldSetting(entry) => json!({"world_setting": {"world": entry.world, "setting": entry.setting, "value": entry.value}}),
            Self::Command(command) => {
                use checkpoints::configured::MenuCommand;
                match command {
                    MenuCommand::SendText(text) => json!({"command": {"send_text": text}}),
                    MenuCommand::OpenPanel(name) => json!({"command": {"open_panel": name}}),
                    MenuCommand::NewChromium { url, profile } => json!({"command": {"new_chromium": {"url": url, "profile": profile}}}),
                }
            }
        }
    }
}

/// One row of the reference command line (`CommandLineModel._commands`).
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub label: String,
    /// The menu label's last part, before translation.
    pub title: String,
    pub target: Target,
    pub checked: bool,
    /// The menu entry names an action, so its shortcut is shown.
    pub shortcut: bool,
    /// Listed only once something is typed.
    pub alias: bool,
}

/// Menu state that decides which rows show and which are ticked.
pub(super) struct MenuState {
    /// Next, Previous and Last Session have a target, by the shared rules.
    pub session_steps: [bool; 3],
    pub agents: bool,
    pub sessions_open: bool,
    pub pane_status: bool,
    pub resource_monitor: bool,
    pub status_line: bool,
    pub messages: bool,
    pub notifications: bool,
    pub side_panels: bool,
    pub agent_sounds: bool,
    /// Terminal Touch Scrolling's fingers, offered only with touch controls.
    pub scroll_fingers: Option<u8>,
    pub fonts_enabled: bool,
    pub multi_monitor: bool,
    pub physics: bool,
    pub follow_server: bool,
    pub world: framing::World,
    pub cursor_trail: usize,
    pub tab_effect: tab_transition::Mode,
    pub session_effect: session_transition::Mode,
    pub effects_profile: String,
    pub custom_profiles: Vec<String>,
    pub navigation: String,
    pub language: String,
    /// The newest saved checkpoint, for the RestoreCheckpoint row.
    pub latest_checkpoint: Option<(&'static str, String)>,
    /// RestoreCheckpoint opens the Sessions dialog's machine list instead
    /// (`checkpoints::native::restore_by_machine`).
    pub checkpoint_machines: bool,
    /// LiveSessionMenu: a remote window that came from a local session.
    pub return_home: bool,
    /// The configured `[[menu]]` entries for the active world
    /// (TerminalHost.menu_entry_specs); they replace built-ins of the same label.
    pub configured: Vec<graffitty_client_config::config::MenuItem>,
    /// The active world's table for SetWorldSetting ticks (for scenery worlds,
    /// global `[window]` values overridden by explicit `[worlds.<id>.window]`).
    pub world_table: Option<toml::Value>,
    /// Mobile or touch-controls mode: omits desktop-only commands.
    pub mobile: bool,
}

/// A configured menu entry's row: (label, target, names an action), or
/// none for separators.
fn configured_entry(entry: &graffitty_client_config::config::MenuItem) -> Option<(String, Target, bool)> {
    use checkpoints::configured::MenuCommand;
    use graffitty_client_config::config::{MenuAction, MenuSpecial};
    let target = match entry.action {
        MenuAction::Action(Action::SendText) => Target::Command(MenuCommand::SendText(entry.text.clone().unwrap_or_default())),
        MenuAction::Action(Action::OpenPanel) => Target::Command(MenuCommand::OpenPanel(entry.name.clone().unwrap_or_default())),
        MenuAction::Action(Action::NewChromium) => {
            Target::Command(MenuCommand::NewChromium { url: entry.url.clone(), profile: entry.profile.clone() })
        }
        MenuAction::Action(Action::SetEffectsProfile) => Target::Profile(entry.profile.clone().unwrap_or_default()),
        MenuAction::Action(action) => Target::Action(action),
        MenuAction::Special(MenuSpecial::SwitchWorld) => Target::World(framing::World::from_path(entry.path.as_deref()?)?),
        MenuAction::Special(MenuSpecial::SetWorldSetting) => Target::WorldSetting(world_settings::SetWorldSetting {
            world: entry.world.clone().unwrap_or_default(),
            setting: entry.setting.clone()?,
            value: entry.value.clone()?,
        }),
        MenuAction::Special(MenuSpecial::Separator) => return None,
    };
    // CommandLineModel._commands: SendText and world rows are named by their label.
    let named = matches!(entry.action, MenuAction::Action(action) if action != Action::SendText);
    Some((entry.label.clone(), target, named))
}

/// PascalCase name of a menu label, as `CommandLineModel.command_name`: the
/// top-level menu is left out unless `qualified`.
pub(super) fn command_name(parts: &[&str], qualified: bool) -> String {
    let words = if qualified || parts.len() < 2 { parts } else { &parts[1..] };
    let mut name = String::new();
    for word in words.join(" ").split(' ').filter(|w| !w.is_empty()) {
        let clean: String = word
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || (*c as u32 > 127 && *c != '…'))
            .collect();
        if let Some(first) = clean.chars().next() {
            name.extend(first.to_uppercase());
            name.push_str(&clean[first.len_utf8()..]);
        }
    }
    name
}

/// Godot's `HostActions.title`: words split at capitals and digits.
fn action_title(action: &str) -> String {
    let mut words = String::new();
    let mut previous: Option<char> = None;
    for c in action.chars() {
        if previous.is_some() && (c.is_uppercase() || (c.is_ascii_digit() && !previous.is_some_and(|p| p.is_ascii_digit()))) {
            words.push(' ');
        }
        words.push(c);
        previous = Some(c);
    }
    words
}

/// Actions the reference command line never lists, because they need a key
/// binding's or menu entry's parameters.
const PARAMETERIZED: [Action; 5] =
    [Action::SendText, Action::Ignore, Action::SetEffectsProfile, Action::ToggleEffect, Action::OpenPanel];

/// The reference command line's rows for `state`, in its menu order: menu
/// entries first, then every other action as a row listed once typed.
/// Godot's command line lists the focused window's server history
/// (`Checkpoints.history_connection`), local or remote, except on mobile:
/// touch has none. A window that lost its server lists none at once, ahead
/// of the history watcher (and This Computer, which desktop always lists).
#[cfg_attr(any(target_os = "ios", target_os = "android"), allow(dead_code))]
fn lists_checkpoints(touch: bool, lost: bool) -> bool {
    !touch && !lost
}

pub(super) fn command_rows(state: &MenuState) -> Vec<Row> {
    use Action::*;
    // (menu label, target, checked, names an action)
    let mut entries: Vec<(String, Target, bool, bool)> = vec![];
    let mut action = |label: &str, action: Action, checked: bool| {
        entries.push((label.into(), Target::Action(action), checked, true))
    };
    for (label, a) in [
        ("Shell::New Tab", NewTab), ("Shell::New Chromium", NewChromium),
        ("Shell::New Pane Right", NewPaneRight), ("Shell::New Pane Left", NewPaneLeft),
        ("Shell::New Pane Below", NewPaneBelow), ("Shell::New Pane Above", NewPaneAbove),
        ("Shell::Rename Pane…", RenamePane), ("Shell::Close Pane", ClosePane),
    ] {
        action(label, a, false);
    }
    if !state.mobile {
        action("Shell::New Window", NewWindow, false);
    }
    for (label, a) in [
        ("Edit::Copy", Copy), ("Edit::Paste", Paste), ("Edit::Find…", Find), ("Edit::Copy Mode", CopyMode),
        ("View::Overview", Overview), ("View::Show All Tabs", ShowAllTabs),
    ] {
        action(label, a, false);
    }
    action("View::Agents Panel", Agents, state.agents);
    action("View::Pane Status Panel", PaneStatus, state.pane_status);
    action("View::Resource Monitor Panel", ResourceMonitor, state.resource_monitor);
    action("View::Messages Panel", Messages, state.messages);
    action("View::Notifications Panel", Notifications, state.notifications);
    action("View::Status Line", StatusLine, state.status_line);
    action("View::Fit to Pane", FitToPane, false);
    action("View::Fit to Main View", FitToMainView, false);
    action("View::Balance tile sizes", BalanceTileSizes, false);
    action("View::Fit to All Panes", FitToAllPanes, false);
    action("View::Toggle Side Panels", ToggleSidePanels, state.side_panels);
    let menu = |label: &str, name: &'static str, checked: bool| (label.to_owned(), Target::Menu(name), checked, false);
    entries.push(menu("View::Agent sounds", "AgentSounds", state.agent_sounds));
    if let Some(fingers) = state.scroll_fingers {
        entries.push(menu("View::Terminal Touch Scrolling::One Finger", "TouchScrollOneFinger", fingers == 1));
        entries.push(menu("View::Terminal Touch Scrolling::Three Fingers", "TouchScrollThreeFingers", fingers == 3));
    }
    if !state.mobile && state.multi_monitor {
        entries.push(menu("View::Multi-Monitor", "MultiMonitor", false));
    }
    // Sessions entries form one group where the first of them appears:
    // live sessions, remote connections, other commands, then checkpoints.
    entries.push(("Sessions::New Session".into(), Target::Action(NewSession), false, true));
    entries.push(("Sessions::Rename Session…".into(), Target::Action(RenameSession), false, false));
    let steps = [("Sessions::Next Session", NextSession), ("Sessions::Previous Session", PreviousSession), ("Sessions::Last Session", LastSession)];
    for ((label, a), enabled) in steps.into_iter().zip(state.session_steps) {
        if enabled {
            entries.push((label.into(), Target::Action(a), false, true));
        }
    }
    if !state.mobile {
        entries.push(("Sessions::Remote Access Settings…".into(), Target::Action(RemoteAccessSettings), false, false));
    }
    entries.push(menu("Sessions::Servers…", "Servers", false));
    if state.return_home {
        entries.push(menu("Sessions::Return to This Computer", "ReturnToThisComputer", false));
    }
    // The View menu mirrors this toggle. List the action once in the palette.
    entries.push(("Sessions::Sessions Panel".into(), Target::Action(AllSessions), state.sessions_open, true));
    if !state.mobile {
        entries.push(("Sessions::Save checkpoint".into(), Target::Action(SaveCheckpoint), false, true));
    }
    for (label, name) in [
        ("Edit::Input Settings…", "InputSettings"),
        ("View::Effects…", "Effects"), ("View::Appearance…", "Appearance"),
        ("View::Fonts…", "Fonts"), ("Edit::Selection Preferences…", "SelectionPreferences"),
        ("Edit::Terminal Bell…", "TerminalBell"), ("Shell::Session Defaults…", "SessionDefaults"),
        ("Edit::Client-side Dictation…", "ClientDictation"),
    ] {
        if name == "Fonts" && !state.fonts_enabled { continue; }
        entries.push(menu(label, name, false));
    }
    entries.push(menu("View::Floating Pane Physics", "FloatingPanePhysics", state.physics));
    entries.push(("View::Main View Size::Fit to This Window".into(), Target::Action(MainViewSizeFitToThisWindow), !state.follow_server, false));
    entries.push(("View::Main View Size::Follow Server".into(), Target::Action(MainViewSizeFollowServer), state.follow_server, false));
    // A world with multiple presets nests them: View::World::Bistro::Night.
    for framing::WorldChoice { name, world, group } in framing::World::choices() {
        let label = match group {
            Some(group) => format!("View::World::{group}::{name}"),
            None => format!("View::World::{name}"),
        };
        entries.push((label, Target::World(world), state.world == world, false));
    }
    for (index, (name, _)) in effects::CursorTrailMode::MENU.iter().enumerate() {
        entries.push((format!("View::Cursor Trail::{name}"), Target::Trail(index), state.cursor_trail == index, false));
    }
    for (name, a, mode) in [("None", TabTransitionNone, tab_transition::Mode::None), ("Push/Pull", TabTransitionPushPull, tab_transition::Mode::PushPull)] {
        entries.push((format!("View::Tab Transition::{name}"), Target::Action(a), state.tab_effect == mode, false));
    }
    for (a, mode, name) in session_transition::Mode::COMMANDS {
        entries.push((format!("View::Session Transition::{name}"), Target::Action(a), state.session_effect == mode, false));
    }
    let profiles = graffitty_client_config::config::BUILTIN_EFFECT_PROFILES.into_iter()
        .zip(["World Default", "Off", "Mild", "Exaggerated"])
        .map(|(name, title)| (name.to_owned(), title.to_owned()))
        .chain(state.custom_profiles.iter().map(|name| (name.clone(), name.clone())));
    for (name, title) in profiles {
        let checked = state.effects_profile == name;
        entries.push((format!("View::Effects Profile::{title}"), Target::Profile(name), checked, false));
    }
    for (mode, name) in commands::NAVIGATION_MODES {
        entries.push((format!("View::Navigation::{name}"), Target::Navigation(mode), state.navigation == mode, false));
    }
    for (code, name) in language::choices() {
        entries.push((format!("View::Language::{name}"), Target::Language(code.into()), state.language == code, false));
    }
    entries.push(("Help::Info".into(), Target::Action(Info), false, true));
    // TerminalHost.merge_menu_entries: configured entries lead and replace a
    // built-in of the same label (or the same world).
    let configured: Vec<_> = state.configured.iter().filter_map(configured_entry).collect();
    entries.retain(|(label, target, ..)| {
        !configured.iter().any(|(l, t, _)| l == label || (matches!(t, Target::World(_)) && t == target))
    });
    let world = state.world;
    let configured = configured.into_iter().map(|(label, target, named)| {
        let checked = match &target {
            Target::WorldSetting(entry) => entry.world == world.path()
                && world_settings::setting_is(state.world_table.as_ref(), world.path(), &entry.setting, &entry.value),
            target => *target == Target::World(world),
        };
        (label, target, checked, named)
    });
    let entries: Vec<_> = configured.chain(entries).collect();

    let mut names: std::collections::HashSet<String> = std::collections::HashSet::new();
    // A disabled entry still claims its action's name.
    for (a, enabled) in [NextSession, PreviousSession, LastSession].into_iter().zip(state.session_steps) {
        if !enabled {
            names.insert(a.name().to_owned());
        }
    }
    if state.mobile {
        for desktop_only in [NewWindow, RemoteAccessSettings, SaveCheckpoint] {
            names.insert(desktop_only.name().to_owned());
        }
    }
    let mut rows = vec![];
    for (label, target, checked, shortcut) in entries {
        let parts: Vec<&str> = label.split("::").collect();
        let mut name = match &target {
            Target::Action(a) if shortcut => a.name().to_owned(),
            Target::Command(command) if shortcut => command.action().name().to_owned(),
            Target::Profile(_) if shortcut => Action::SetEffectsProfile.name().to_owned(),
            _ => command_name(&parts, false),
        };
        if names.contains(&name) {
            name = command_name(&parts, true);
        }
        if !names.insert(name.clone()) {
            continue;
        }
        rows.push(Row { label: name, title: parts[parts.len() - 1].to_owned(), target, checked, shortcut, alias: false });
    }
    // CommandLineModel._commands: one RestoreCheckpoint row runs the newest
    // checkpoint; typing a space after it lists every one.
    // With several machines (or only remote ones on phones), it opens the
    // same machine list as the Sessions dialog, so nothing restores on a
    // server the user did not pick.
    let restore = if state.checkpoint_machines {
        Some(Target::Menu("RestoreCheckpoint"))
    } else if state.mobile {
        None
    } else {
        state.latest_checkpoint.clone().map(|(tag, path)| Target::Checkpoint(tag, path))
    };
    if let Some(target) = restore && names.insert("RestoreCheckpoint".into()) {
        rows.push(Row {
            label: "RestoreCheckpoint".into(), title: "Restore checkpoint".into(),
            target, checked: false, shortcut: false, alias: false,
        });
    }
    for &a in Action::ALL {
        if names.contains(a.name()) || PARAMETERIZED.contains(&a) {
            continue;
        }
        names.insert(a.name().to_owned());
        let title = if a == Action::ToggleDictation { "Dictation".into() } else { action_title(a.name()) };
        rows.push(Row { label: a.name().into(), title, target: Target::Action(a), checked: false, shortcut: true, alias: true });
    }
    rows
}

/// What the open command line follows: its rows' sources (CommandLine.
/// _on_ui_changed), and the pane and session it closes when they change.
#[derive(Default)]
pub(super) struct Watch {
    rows: u64,
    pane: Option<u64>,
    workspace: String,
}

impl Watch {
    fn should_close(&self, pane: Option<u64>, workspace: &str) -> bool {
        pane != self.pane || workspace != self.workspace
    }

    fn refresh(&mut self, rows: u64) -> bool {
        if rows == self.rows {
            return false;
        }
        self.rows = rows;
        true
    }
}

/// One connected server's sessions for `$` palette queries.
struct SessionPeer<'a> {
    window: u64,
    group: &'a str,
    server: String,
    workspace: &'a str,
    sessions: &'a [Value],
}

/// Where a palette row targeted at `target["window"]` / `target["entity"]` runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteRoute<T> {
    Local,
    Remote(T),
    Stale,
}

/// Resolves a palette candidate's window/entity target without ever falling back
/// to the local window when a different window closed or swapped roots.
fn route_window_target<T: Copy>(
    target: &Value,
    host_window: u64,
    host_entity: u64,
    find_window: impl FnOnce(u64) -> Option<(T, u64)>,
) -> PaletteRoute<T> {
    let expected_entity = target["entity"].as_u64();
    let Some(window) = target["window"].as_u64() else {
        return match expected_entity {
            Some(entity) if entity != host_entity => PaletteRoute::Stale,
            _ => PaletteRoute::Local,
        };
    };
    if window == host_window {
        return match expected_entity {
            Some(entity) if entity != host_entity => PaletteRoute::Stale,
            _ => PaletteRoute::Local,
        };
    }
    match find_window(window) {
        Some((handle, entity)) if expected_entity.is_none_or(|expected| expected == entity) => {
            PaletteRoute::Remote(handle)
        }
        _ => PaletteRoute::Stale,
    }
}

/// A parked local session a remote window returns to (`Desktop.local_return`).
struct ParkedLocal<'a> {
    window: u64,
    workspace: &'a str,
}

/// Build `$` session candidates from connected servers and parked local return
/// targets, deduplicating any local target already covered by a live local
/// server or an earlier window.
fn session_candidates(
    query: &str,
    active_window: u64,
    peers: &[SessionPeer<'_>],
    parked_locals: &[ParkedLocal<'_>],
    session_detail: &str,
) -> Vec<Candidate> {
    let local_group = graffitty_client_core::sessions_list::LOCAL;
    let has_live_local = peers.iter().any(|peer| peer.group == local_group);
    let mut parked: Vec<(u64, &str)> = Vec::new();
    if !has_live_local {
        for entry in parked_locals {
            if !entry.workspace.is_empty() && parked.iter().all(|(_, ws)| *ws != entry.workspace) {
                parked.push((entry.window, entry.workspace));
            }
        }
    }
    let slash = query.strip_prefix('$').unwrap_or(query).contains('/');
    let multi = peers.len() + usize::from(!parked.is_empty()) > 1;
    let mut candidates = Vec::new();
    for peer in peers {
        let is_active = peer.window == active_window;
        for item in peer.sessions {
            let Some(id) = item["id"].as_str() else { continue };
            let name = graffitty_client_core::sessions_list::session_name(item);
            let display = if name.is_empty() { id.to_owned() } else { format!("{name}  {id}") };
            let qualified = (slash || (multi && !is_active)) && !peer.server.is_empty();
            candidates.push(Candidate {
                identity: format!("session:{}:{id}", peer.group),
                label: if qualified { format!("{}/{display}", peer.server) } else { display.clone() },
                title: display.clone(),
                action: json!({"session": id, "window": peer.window}),
                hidden: false,
                alias: false,
                detail: if multi && !peer.server.is_empty() { peer.server.clone() } else { session_detail.to_owned() },
                checked: is_active && id == peer.workspace,
                session: Some(SessionName { server: peer.server.clone(), display, id: id.into(), name }),
                checkpoint: None,
            });
        }
    }
    let local_server = "This computer";
    for (window, id) in parked {
        let display = id.to_owned();
        let qualified = slash || multi;
        candidates.push(Candidate {
            identity: format!("session:{local_group}:{id}"),
            label: if qualified { format!("{local_server}/{display}") } else { display.clone() },
            title: display.clone(),
            action: json!({"return_home": true, "session": id, "window": window}),
            hidden: false,
            alias: false,
            detail: if multi { local_server.to_owned() } else { session_detail.to_owned() },
            checked: false,
            session: Some(SessionName { server: local_server.to_owned(), display, id: id.into(), name: String::new() }),
            checkpoint: None,
        });
    }
    candidates
}

fn hash_palette_window_titles<H: std::hash::Hasher>(
    hasher: &mut H,
    language: Option<&str>,
    tab: Option<u64>,
    pane: Option<u64>,
    pinned_tabs: &std::collections::BTreeSet<u64>,
    metadata: &BTreeMap<u64, Value>,
    titles: &BTreeMap<u64, String>,
) {
    use std::hash::Hash;
    language.hash(hasher);
    tab.hash(hasher);
    pane.hash(hasher);
    pinned_tabs.hash(hasher);
    for (id, meta) in metadata {
        (
            id,
            meta["title"].as_str(),
            meta["pinned_title"].as_str(),
            meta["builtin_title"].as_str(),
            meta["title_is_fallback"].as_bool(),
            meta["tab"].as_u64(),
        )
            .hash(hasher);
    }
    for (tab, title) in titles {
        (tab, title).hash(hasher);
    }
}

impl Desktop {
    pub fn open_palette(&mut self, text: String, cx: &App) {
        if !self.palette.open {
            checkpoints::native::invalidate(cx);
            self.palette_history = Default::default();
            self.palette_watch = Watch { rows: self.palette_sources(cx), pane: self.pane, workspace: self.workspace.clone() };
        }
        self.composition = Default::default();
        self.prefix = false;
        self.tab_menu.open = false;
        self.palette.open = true;
        self.palette.set_text(text);
        self.update_palette(cx);
    }
    fn menu_state(&self, cx: &App) -> MenuState {
        let fx = self.settings.settings.effects.as_ref();
        let trail = effects::CursorTrailMode::current(&self.settings.settings);
        MenuState {
            session_steps: {
                use graffitty_client_core::remote_state::last_session;
                let connected = !self.messages.server_lost();
                [
                    connected && self.can_step_session(1, cx),
                    connected && self.can_step_session(-1, cx),
                    connected && last_session(&self.sessions, &self.last_session, &self.workspace).is_some(),
                ]
            },
            agents: self.docks.panel_open(0),
            sessions_open: self.docks.panel_open(dock::SESSIONS),
            pane_status: self.docks.panel_visible(2),
            resource_monitor: self.docks.panel_visible(3),
            status_line: self.docks.status_line_visible(),
            messages: self.messages.is_open(),
            notifications: self.docks.panel_visible(4),
            side_panels: !self.docks.hidden,
            agent_sounds: cx.try_global::<agent_sounds::Sounds>().is_some_and(|s| s.enabled),
            scroll_fingers: touch::touch_controls().then(|| self.scroll_fingers(cx)),
            fonts_enabled: self.fonts_menu_enabled(),
            multi_monitor: self.menu_command_enabled(&monitor_windows::MultiMonitor, cx),
            physics: self.physics_intent().unwrap_or(false),
            follow_server: cx.has_global::<framing::FollowServer>(),
            world: self.world,
            cursor_trail: effects::CursorTrailMode::MENU.iter().position(|(_, mode)| *mode == trail).unwrap_or(0),
            tab_effect: self.tab_effect,
            session_effect: self.session_effect,
            effects_profile: fx.and_then(|e| e.profile.clone()).unwrap_or_else(|| "world".into()),
            custom_profiles: fx.and_then(|e| e.profiles.as_ref()).into_iter().flat_map(|p| p.keys().cloned()).collect(),
            navigation: self.navigator_algorithm.clone(),
            language: self.settings.settings.language.clone().unwrap_or_else(|| "auto".into()),
            return_home: self.connection.client.is_remote() && self.local_return.is_some(),
            world_table: self.menu_world_table(),
            configured: cx.try_global::<checkpoints::configured::ConfiguredMenus>().into_iter()
                .flat_map(|menus| &menus.0)
                .filter(|entry| entry.world.as_deref().is_none_or(|w| w == self.world.path()))
                .cloned()
                .collect(),
            latest_checkpoint: {
                let [manual, auto] = self.saved_checkpoints(cx);
                let newest = |list: &[(String, i64, String)]| list.first().map(|(path, at, _)| (*at, path.clone()));
                match (newest(&manual), newest(&auto)) {
                    (Some(m), Some(a)) if a.0 > m.0 => Some(("auto", a.1)),
                    (Some(m), _) => Some(("manual", m.1)),
                    (None, Some(a)) => Some(("auto", a.1)),
                    (None, None) => None,
                }
            },
            checkpoint_machines: checkpoints::native::restore_by_machine(cx),
            mobile: cfg!(any(target_os = "android", target_os = "ios")) || self.touch.enabled,
        }
    }
    /// This window's server's saved checkpoints per tag, newest first, from
    /// the history watcher's cache (no request); phones have none (Godot's
    /// Checkpoints). `restore_checkpoint` restores on the same server.
    fn saved_checkpoints(&self, cx: &App) -> [Vec<(String, i64, String)>; 2] {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            if !lists_checkpoints(self.touch.enabled, self.messages.server_lost()) {
                return Default::default();
            }
            return checkpoints::native::saved_on(&self.connection.descriptor, &|source| self.label(source), cx);
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            let _ = cx;
            Default::default()
        }
    }
    pub(super) fn update_palette(&mut self, cx: &App) {
        let query = self.palette.query.clone();
        let mut candidates = vec![];
        // Tabs, panes and sessions are listed for their own sigils only.
        let host = self.host_window.window_id().as_u64();
        let others: Vec<(u64, &Desktop)> = cx.windows().into_iter()
            .filter_map(|w| w.downcast::<Desktop>())
            .filter(|w| w.window_id().as_u64() != host)
            .filter_map(|w| Some((w.window_id().as_u64(), w.read(cx).ok()?)))
            .collect();
        if query.starts_with('$') {
            // CommandLineModel._sessions: every connected server's sessions
            // plus parked local return targets, one window per server, this
            // window's server first.
            let mut peers: Vec<(u64, &Desktop)> = Vec::new();
            if !self.messages.server_lost() {
                peers.push((host, &*self));
            }
            for &(window, other) in &others {
                if !other.messages.server_lost() && peers.iter().all(|(_, p)| p.session_group() != other.session_group()) {
                    peers.push((window, other));
                }
            }
            let session_peers: Vec<SessionPeer<'_>> = peers.iter().map(|&(window, peer)| {
                let server = if peer.connection.client.is_remote() {
                    peer.remote_label()
                } else if !peer.resource_server.is_empty() {
                    peer.resource_server.clone()
                } else {
                    "This computer".to_owned()
                };
                SessionPeer {
                    window,
                    group: peer.session_group(),
                    server,
                    workspace: &peer.workspace,
                    sessions: peer.sessions.as_array().map(Vec::as_slice).unwrap_or(&[]),
                }
            }).collect();
            let parked_locals: Vec<ParkedLocal<'_>> = std::iter::once((host, &*self))
                .chain(others.iter().copied())
                .filter_map(|(window, peer)| {
                    if !peer.connection.client.is_remote() {
                        return None;
                    }
                    let (_, workspace) = peer.local_return.as_ref()?;
                    Some(ParkedLocal { window, workspace: workspace.as_str() })
                })
                .collect();
            candidates = session_candidates(&query, host, &session_peers, &parked_locals, &self.label("Session"));
            let entity_for = |window: u64| {
                if window == host {
                    Some(self.strip_owner.as_u64())
                } else {
                    others.iter().find(|&&(w, _)| w == window).map(|(_, other)| other.strip_owner.as_u64())
                }
            };
            for candidate in &mut candidates {
                if let Some(window) = candidate.action["window"].as_u64()
                    && let Some(entity) = entity_for(window)
                {
                    candidate.action["entity"] = json!(entity);
                }
            }
        } else if graffitty_client_core::command_line::number_mode(&query) {
            let windows: Vec<(u64, u64)> = std::iter::once((host, self.strip_owner.as_u64()))
                .chain(others.iter().map(|&(w, other)| (w, other.strip_owner.as_u64())))
                .collect();
            let tabs: Vec<Vec<TargetTab>> = std::iter::once(self.target_tabs())
                .chain(others.iter().map(|(_, other)| other.target_tabs())).collect();
            for row in graffitty_client_core::command_line::targets(&tabs, 0, &query) {
                let (window, entity) = windows[row.window];
                let pane = row.pane.as_deref().and_then(pane_id::parse);
                candidates.push(Candidate {
                    identity: row.pane.as_ref().map_or_else(|| format!("tab:{}", row.tab), |key| format!("pane:{key}")),
                    label: row.label,
                    title: row.title,
                    action: json!({"tab": row.tab, "pane": pane, "window": window, "entity": entity}),
                    hidden: row.hidden,
                    alias: false,
                    detail: if row.detail == "other window" { self.label("other window") } else { row.detail },
                    checked: false,
                    session: None,
                    checkpoint: None,
                });
            }
        } else if graffitty_client_core::command_line::checkpoint_arg_query(&query) {
            let saved = self.saved_checkpoints(cx);
            let times = saved.each_ref().map(|list| list.iter().map(|(_, at, _)| *at).collect::<Vec<_>>());
            for (tag, at, row, label) in graffitty_client_core::command_line::checkpoint_listing(&query, &times[0], &times[1]) {
                let (path, _, title) = &saved[usize::from(tag == "auto")][at];
                // The row remembers the server that listed it (`restore_checkpoint`).
                let mut target = Target::Checkpoint(tag, path.clone()).value();
                if let Some(server) = self.connection.descriptor.to_str() {
                    target["server"] = json!(server);
                }
                candidates.push(Candidate {
                    identity: target.to_string(),
                    label,
                    title: title.clone(),
                    action: target,
                    hidden: false,
                    alias: false,
                    detail: tag.into(),
                    checked: false,
                    session: None,
                    checkpoint: Some(row),
                });
            }
        } else {
            for row in command_rows(&self.menu_state(cx)) {
                let detail = match row.target {
                    Target::Action(action) if row.shortcut => commands::shortcut_text(&self.settings.bindings, action),
                    _ => String::new(),
                };
                let title = if row.alias && !matches!(row.target, Target::Action(Action::ToggleDictation)) {
                    row.title
                } else {
                    self.label(&row.title)
                };
                let target = row.target.value();
                candidates.push(Candidate {
                    identity: target.to_string(),
                    label: row.label,
                    title,
                    action: target,
                    hidden: false,
                    alias: row.alias,
                    detail,
                    checked: row.checked,
                    session: None,
                    checkpoint: None,
                });
            }
        }
        self.palette.refresh(candidates);
    }
    fn accept(&mut self, target: &Value, cx: &mut Context<Self>) -> Result<()> {
        self.composition = Default::default();
        self.palette.open = false;
        // A row from another window runs there and raises it (CommandLineModel._raise).
        // A closed or root-swapped window never falls through to `self`.
        match route_window_target(
            target,
            self.host_window.window_id().as_u64(),
            self.strip_owner.as_u64(),
            |window| {
                cx.windows()
                    .into_iter()
                    .filter_map(|w| w.downcast::<Desktop>())
                    .find(|w| w.window_id().as_u64() == window)
                    .and_then(|handle| Some((handle, handle.try_read(cx)?.strip_owner.as_u64())))
            },
        ) {
            PaletteRoute::Remote(handle) => {
                let expected_entity = target["entity"].as_u64();
                let mut target = target.clone();
                target["window"] = Value::Null;
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |ui, window, cx| {
                        if expected_entity.is_some_and(|entity| entity != ui.strip_owner.as_u64()) {
                            return;
                        }
                        window.activate_window();
                        let result = ui.accept(&target, cx);
                        ui.result(result, cx);
                        cx.notify();
                    });
                });
                return Ok(());
            }
            PaletteRoute::Stale => return Ok(()),
            PaletteRoute::Local => {}
        }
        // The palette's own window runs the row, as Godot runs it on the palette's host,
        // even while another window (or none) is active.
        let host = self.host_window;
        let dispatch = move |action: Box<dyn gpui::Action>, cx: &mut Context<Self>| cx.defer(move |cx| {
            let _ = host.update(cx, |_, window, cx| window.dispatch_action(action, cx));
        });
        if let Some(action) = target["action"].as_str().and_then(Action::from_name) {
            self.perform(action, cx)?;
        } else if let Some(name) = target["menu"].as_str() {
            let action: Box<dyn gpui::Action> = match name {
                "AgentSounds" => Box::new(agent_sounds::ToggleAgentSounds),
                "TouchScrollOneFinger" => Box::new(direct_touch::TerminalTouchScrolling(1)),
                "TouchScrollThreeFingers" => Box::new(direct_touch::TerminalTouchScrolling(3)),
                "MultiMonitor" => Box::new(monitor_windows::MultiMonitor),
                "Servers" => Box::new(servers::ShowServers),
                "InputSettings" => Box::new(rename::InputSettings),
                "ClientDictation" => Box::new(dictation::ClientDictation),
                "Effects" => Box::new(rename::Effects),
                "Appearance" => Box::new(rename::Appearance),
                "Fonts" => Box::new(rename::Fonts),
                "SelectionPreferences" => Box::new(rename::SelectionPreferences),
                "TerminalBell" => Box::new(rename::TerminalBell),
                "SessionDefaults" => Box::new(rename::SessionDefaults),
                "FloatingPanePhysics" => Box::new(commands::FloatingPanePhysics),
                "RestoreCheckpoint" => {
                    self.checkpoint_menu(cx);
                    return Ok(());
                }
                "ReturnToThisComputer" => {
                    self.return_to_this_computer(cx);
                    return Ok(());
                }
                _ => return Ok(()),
            };
            dispatch(action, cx);
        } else if let Some(command) = target.get("command") {
            use checkpoints::configured::MenuCommand;
            let text = |value: &Value| value.as_str().map(str::to_owned);
            let command = if let Some(t) = text(&command["send_text"]) {
                MenuCommand::SendText(t)
            } else if let Some(name) = text(&command["open_panel"]) {
                MenuCommand::OpenPanel(name)
            } else {
                let chromium = &command["new_chromium"];
                MenuCommand::NewChromium { url: text(&chromium["url"]), profile: text(&chromium["profile"]) }
            };
            self.configured_menu_command(&command, cx)?;
        } else if let Some(entry) = target.get("world_setting") {
            let value = serde_json::from_value::<toml::Value>(entry["value"].clone())?;
            let text = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
            self.set_world_setting(&world_settings::SetWorldSetting { world: text("world"), setting: text("setting"), value }, cx);
        } else if let Some(world) = target["world"].as_str() {
            let world = framing::World::from_path(world).ok_or_else(|| anyhow::anyhow!("unknown world"))?;
            dispatch(Box::new(world), cx);
        } else if let Some(index) = target["trail"].as_u64() {
            if let Some((_, mode)) = effects::CursorTrailMode::MENU.get(index as usize) {
                dispatch(Box::new(mode.clone()), cx);
            }
        } else if let Some(name) = target["profile"].as_str() {
            dispatch(Box::new(effects::SetEffectsProfile(name.to_owned())), cx);
        } else if let Some(mode) = target["navigation"].as_str() {
            self.configure_navigation(mode)?;
        } else if let Some(code) = target["language"].as_str() {
            dispatch(Box::new(language::SelectLanguage(code.to_owned())), cx);
        } else if let Some(id) = target["tab"].as_u64() {
            // TerminalHost.reveal_pane: a stashed pane is shown, then its tab
            // selected and the pane focused and brought into view.
            match target["pane"].as_u64() {
                Some(p) => self.reveal(p)?,
                None => self.select(Some(id))?,
            }
        } else if target["return_home"] == true {
            if self.can_return_home() {
                self.return_to_this_computer(cx);
            } else if let Some(id) = target["session"].as_str()
                && !self.connection.client.is_remote()
            {
                self.request(json!({"type":"session_switch","name":id}))?;
            }
        } else if let Some(id) = target["session"].as_str() {
            self.request(json!({"type":"session_switch","name":id}))?;
        } else if let Some(path) = target["checkpoint"].as_str() {
            let tag = if target["tag"] == "auto" { "auto" } else { "manual" };
            let listed_on = target["server"].as_str().map(std::path::Path::new);
            self.restore_checkpoint(tag, path.to_owned(), listed_on, cx);
        }
        Ok(())
    }
    pub fn palette_key(&mut self, k: &Keystroke, action: input::KeyAction, cx: &mut Context<Self>) -> Result<()> {
        match palette_key_op(k, action, !self.composition.text.is_empty(), self.palette.text.is_empty()) {
            PaletteKeyOp::Ignore => {}
            PaletteKeyOp::Close => self.close_palette(),
            PaletteKeyOp::Move { delta, cycle } => self.palette.move_selection(delta, cycle),
            PaletteKeyOp::Accept => {
                if let Some(target) = self.palette.accepted().map(|c| c.action.clone()) {
                    self.accept(&target, cx)?;
                } else if self.palette.query.is_empty() {
                    self.close_palette();
                }
            }
            PaletteKeyOp::Edit => {
                use crate::address_field::{edit_key, paste, KeyEdit};
                let mut field = self.palette_field();
                match edit_key(&mut field, &mut self.palette_history, k, cfg!(target_os = "macos")) {
                    KeyEdit::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                    KeyEdit::Paste => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            paste(&mut field, &mut self.palette_history, &text);
                        }
                    }
                    KeyEdit::Done | KeyEdit::Unhandled => {}
                }
                self.set_palette_field(field, cx);
            }
        }
        Ok(())
    }

    /// The line as a LineEdit: its text and selection.
    pub(super) fn palette_field(&self) -> crate::address_field::Field {
        let text = &self.palette.text;
        let at = |offset: usize| text.floor_char_boundary(offset.min(text.len()));
        crate::address_field::Field { text: text.clone(), anchor: at(self.palette.anchor), caret: at(self.palette.caret), marked: None }
    }

    /// Shows an edited line: changed text is a new query (CommandLine._on_text_changed).
    pub(super) fn set_palette_field(&mut self, field: crate::address_field::Field, cx: &App) {
        if field.text != self.palette.text {
            self.open_palette(field.text.clone(), cx);
        }
        (self.palette.anchor, self.palette.caret) = (field.anchor, field.caret);
    }

    /// Committed input-method text, typed at the caret.
    pub(super) fn palette_commit(&mut self, range: Option<std::ops::Range<usize>>, text: &str, cx: &App) {
        let mut field = self.palette_field();
        let before = field.clone();
        field.commit(range, text);
        self.palette_history.record(&before, &field);
        self.set_palette_field(field, cx);
    }
    /// A signature of every window's tabs, panes and sessions.
    fn palette_sources(&self, cx: &App) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        // This Computer's rows and the Restore target, which a server connecting can change.
        checkpoints::native::palette_source(cx).hash(&mut hasher);
        // This window's server's rows, which a remote window lists.
        checkpoints::native::published_on(&self.connection.descriptor, cx).hash(&mut hasher);
        let mut add = |ui: &Desktop| {
            ui.host_window.window_id().hash(&mut hasher);
            ui.strip_owner.hash(&mut hasher);
            ui.messages.server_lost().hash(&mut hasher);
            ui.state.revision.hash(&mut hasher);
            ui.sessions.to_string().hash(&mut hasher);
            ui.workspace.hash(&mut hasher);
            ui.local_return.hash(&mut hasher);
            hash_palette_window_titles(
                &mut hasher,
                ui.settings.settings.language.as_deref(),
                ui.tab,
                ui.pane,
                &ui.pinned_tabs,
                &ui.metadata,
                &ui.titles,
            );
        };
        add(self);
        let host = self.host_window.window_id();
        for other in cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).filter(|w| w.window_id() != host) {
            if let Ok(other) = other.read(cx) {
                add(other);
            }
        }
        hasher.finish()
    }

    /// After each poll or background checkpoint update: CommandLine closes when
    /// focus moves to a pane or the session changes (TerminalHost.focus_pane,
    /// active_session_changed), and re-ranks and repaints its rows when tabs,
    /// panes, sessions or connected checkpoint machines change, keeping the
    /// chosen row by identity.
    pub(super) fn watch_palette(&mut self, cx: &mut Context<Self>) {
        if !self.palette.open {
            return;
        }
        if self.palette_watch.should_close(self.pane, &self.workspace) {
            self.close_palette();
            cx.notify();
            return;
        }
        let rows = self.palette_sources(cx);
        if self.palette_watch.refresh(rows) {
            self.update_palette(cx);
            cx.notify();
        }
    }

    pub(super) fn close_palette(&mut self) {
        self.palette.open = false;
        self.composition = Default::default();
    }

    /// CommandLineModel._targets' input: this window's visible tabs with
    /// their panes in Layout.numbered_keys order.
    fn target_tabs(&self) -> Vec<TargetTab> {
        self.visible_tabs().iter().map(|&id| {
            let layout = self.state.layout.tabs.get(&id);
            let panes = layout.map(|l| l.numbered_keys()).unwrap_or_default().into_iter().map(|key| {
                let title = pane_id::parse(&key).and_then(|p| self.metadata.get(&p))
                    .map(|m| self.pane_caption(m, &key).into_owned()).unwrap_or_default();
                let shown = layout.and_then(|l| l.window(&key)).is_none_or(|w| w.shown);
                (key, title, shown)
            }).collect();
            TargetTab { id, title: self.tab_caption(id), panes }
        }).collect()
    }

    /// The command line: completions above an input bar at the window's bottom left.
    ///
    /// Sizes, spacing and colours follow the reference `CommandLine.gd`.
    pub fn palette_panel(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        const SIZE: f32 = 16.;
        const BACKGROUND: u32 = 0x20242c;
        const FOREGROUND: u32 = 0xdfdfdf;
        const ACCENT: u32 = 0xffd078;
        let mix = |t: f32| {
            let channel = |shift: u32| {
                let (a, b) = ((BACKGROUND >> shift & 255) as f32, (FOREGROUND >> shift & 255) as f32);
                ((a + (b - a) * t).round() as u32) << shift
            };
            rgb(channel(16) | channel(8) | channel(0))
        };
        let dim = mix(0.6);
        let system = window.text_system();
        // Godot draws these rows in its fallback font (the same Open Sans SemiBold file);
        // its system fallback draws ⇧ and other key symbols in Lucida Grande.
        let mut face = font(pane_header::TITLE_FONT);
        face.fallbacks = Some(FontFallbacks::from_fonts(vec!["Lucida Grande".into()]));
        let font_id = system.resolve_font(&face);
        let line = f32::from(system.ascent(font_id, px(SIZE))).ceil()
            + f32::from(system.descent(font_id, px(SIZE))).abs().ceil();
        let advance = |text: &str| {
            if text.is_empty() {
                return 0.;
            }
            let run = TextRun {
                len: text.len(),
                font: face.clone(),
                color: Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            f32::from(system.shape_line(text.to_owned().into(), px(SIZE), &[run], None).width)
        };
        // Godot rounds a measured string up to whole pixels.
        let width = |text: &str| advance(text).ceil();
        let viewport = window.viewport_size();
        let rows = &self.palette.rows;
        // Without an explicit choice, the row Enter would run is tinted lightly.
        let current = self.palette.selected.or_else(|| self.palette.accepted().map(|_| 0)).filter(|&c| c < rows.len());
        // `palette_panel` sits inside `body`, which already starts below `tab_bar_height()`
        // and ends above `key_strip_reserve()` (`mb(px(self.key_strip_reserve()))`).
        let layout = palette_layout(
            [f32::from(viewport.width), f32::from(viewport.height)],
            self.tab_bar_height(),
            self.key_strip_reserve(),
            line,
            self.touch.enabled,
            rows.len(),
            current,
        );
        let shown = layout.shown;
        let row_height = layout.row_height;
        let title = |c: &Candidate| {
            format!(
                "{}{}{}",
                if c.checked { "✓ " } else { "" },
                c.title.replace('\n', " "),
                if c.hidden { self.label("  (hidden)") } else { String::new() }
            )
        };
        let label_width = rows[shown.clone()].iter().map(|r| width(&r.candidate.label)).fold(0., f32::max);
        let mut content_width = rows[shown.clone()]
            .iter()
            .map(|r| label_width + width(&title(&r.candidate)) + width(&self.label(&r.candidate.detail)) + 76.)
            .fold(0., f32::max);
        let status = self.label(&self.palette.status);
        let message = palette_status_text(&status, self.palette.selected.is_some(), current, rows.len(), layout.count);
        let tabs = self.visible_tabs();
        let mut parts = vec![self.label("command")];
        if let Some(last) = tabs.last() {
            parts.push(self.label("%d tab").replace("%d", &tabs.len().to_string()));
            // WorkspaceLayout.keys: every window in the tab, hidden and browser ones too.
            let panes = self.state.layout.tabs.get(last).map_or(0, |tab| tab.windows.len());
            if panes > 0 {
                parts.push(self.label("%d.%d pane").replacen("%d", &tabs.len().to_string(), 1).replacen("%d", &panes.to_string(), 1));
            }
        }
        parts.extend(["tN", "cN", "@id", "$session"].map(String::from));
        let placeholder = parts.join("   ·   ");
        let field = self.composition.over_field(self.palette_field());
        let text = &field.text;
        content_width = content_width.max(width(text).max(width(&placeholder)) + width(&format!(":{message}")) + 32.);
        let prompt_width = width(":");
        let cols = palette_columns(
            f32::from(viewport.width),
            layout.available_width,
            content_width,
            label_width,
            prompt_width,
        );
        let panel = || div().bg(rgba(BACKGROUND << 8 | 0xf7)).rounded(px(8.)).p(px(PALETTE_PANEL_PAD));
        let props: Vec<_> = rows[shown.clone()].iter().map(|row| {
            let candidate = &row.candidate;
            let detail = self.label(&candidate.detail);
            (json!({
                "label": candidate.label, "indices": row.indices, "title": title(candidate),
                "detail_width": width(&detail).min(cols.detail_cap), "detail": detail,
                "address_width": cols.address_width, "font_size": SIZE,
                "foreground": format!("#{FOREGROUND:06x}"), "dim": format!("#{:08x}", u32::from(dim)),
            }), [cols.view_width, (row_height - 2. * PALETTE_ROW_PAD_Y).max(0.)])
        }).collect();
        let mut contents = self.mod_rows(mod_panel::RowMod::CommandLine, &props, window, cx).into_iter();
        let mut list = panel().flex().flex_col().gap(px(PALETTE_ROW_GAP));
        for i in shown.clone() {
            let target = rows[i].candidate.action.clone();
            let tint = if self.palette.selected == Some(i) { 0.16 } else if current == Some(i) { 0.08 } else { 0. };
            list = list.child(
                div()
                    .id(("candidate", i))
                    .flex()
                    .items_center()
                    .h(px(row_height))
                    .px(px(PALETTE_ROW_PAD_X))
                    .py(px(PALETTE_ROW_PAD_Y))
                    .rounded(px(4.))
                    .bg(mix(tint))
                    .cursor_pointer()
                    .children(contents.next().flatten())
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        let r = ui.accept(&target, cx);
                        ui.result(r, cx);
                        cx.notify();
                    })),
            );
        }
        let focus = self.focus.clone();
        let entity = cx.entity();
        // The input method's composition shows at the caret.
        let selection = field.selection();
        // Godot places the caret at the text's unrounded end, blending it over two pixels.
        let caret = 4. + advance(&text[..field.caret]);
        let input_left = std::rc::Rc::new(std::cell::Cell::new(0f32));
        let (place_left, drag_left) = (input_left.clone(), input_left.clone());
        let (press_face, drag_face) = (face.clone(), face.clone());
        let index_at = move |face: &Font, left: f32, x: Pixels, text: &str, window: &Window| {
            let run = TextRun { len: text.len(), font: face.clone(), color: Hsla::default(), background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(text.to_owned().into(), px(SIZE), &[run], None).closest_index_for_x(x - px(left + 4.))
        };
        let input = div()
            .id("command-line-input")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .p(px(4.))
            .cursor(CursorStyle::IBeam)
            .when(!selection.is_empty(), |d| {
                let start = 4. + advance(&field.text[..selection.start]);
                let end = 4. + advance(&field.text[..selection.end]);
                // UIAccent.SELECTION behind the selected text.
                d.child(div().absolute().top(px(4.)).left(px(start)).w(px(end - start)).h(px(line)).bg(rgb(0x68408d)))
            })
            .when(!text.is_empty(), |d| d.child(div().flex_none().child(text.clone())))
            .when(text.is_empty(), |d| d.child(div().flex_none().text_color(dim).child(placeholder)))
            .child(div().absolute().top(px(4.)).left(px(caret)).w(px(1.)).h(px(line)).bg(rgb(ACCENT)))
            // LineEdit: a click places the caret (Shift extends), a double
            // click selects a word, a triple click everything; dragging selects.
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                let mut field = ui.palette_field();
                let index = index_at(&press_face, place_left.get(), e.position.x, &field.text, window);
                field.press(index, e.click_count, e.modifiers.shift);
                ui.set_palette_field(field, cx);
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, window, cx| {
                if e.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                let mut field = ui.palette_field();
                let index = index_at(&drag_face, drag_left.get(), e.position.x, &field.text, window);
                field.drag_to(index);
                if field.caret != ui.palette.caret {
                    ui.set_palette_field(field, cx);
                    cx.notify();
                }
            }))
            .child(canvas(move |bounds, _, _| input_left.set(f32::from(bounds.origin.x)), move |bounds, _, window, cx| {
                // CommandLine.open: desktop input methods are off while the
                // line is open, so a Korean input source types Latin command
                // names across macOS, Windows and Linux. Phones keep the
                // handler that raises their soft keyboard.
                if palette_uses_input_handler(cfg!(any(target_os = "ios", target_os = "android"))) {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx)
                }
            }).absolute().size_full());
        let bar = panel()
            .flex()
            .items_center()
            .gap(px(PALETTE_PANEL_GAP))
            .child(div().flex_none().w(px(prompt_width)).text_color(rgb(ACCENT)).child(":"))
            .child(input)
            .child(div().flex_none().w(px(width(&message).min(cols.status_cap))).truncate().text_color(dim).child(message));
        div()
            .absolute()
            .left(px(cols.left))
            .bottom(px(layout.bottom))
            .w(px(cols.popup_width))
            .flex()
            .flex_col()
            .gap(px(PALETTE_PANEL_GAP))
            .font(face)
            .text_size(px(SIZE))
            .line_height(px(line))
            .text_color(rgb(FOREGROUND))
            .when(!shown.is_empty(), |d| d.child(list))
            .child(bar)
            // CommandLine._input: a click or tap outside leaves without running anything.
            .on_mouse_down_out(cx.listener(|ui, _, _, cx| {
                ui.close_palette();
                cx.notify();
            }))
    }
}

const PALETTE_MARGIN: f32 = 8.;
const PALETTE_PANEL_PAD: f32 = 6.;
const PALETTE_INPUT_PAD: f32 = 4.;
const PALETTE_PANEL_GAP: f32 = 4.;
const PALETTE_ROW_GAP: f32 = 2.;
const PALETTE_ROW_PAD_Y: f32 = 3.;
const PALETTE_ROW_PAD_X: f32 = 8.;
const PALETTE_ROW_MOD_GAPS: f32 = 48.;
const PALETTE_TOUCH_ROW_MIN: f32 = 44.;
const PALETTE_MAX_ROWS: usize = 10;

fn non_negative(value: f32) -> f32 {
    if value.is_finite() { value.max(0.) } else { 0. }
}

/// Vertical budget and paging for [`Desktop::palette_panel`] inside `body`.
///
/// `body` already starts below `tab_bar_height` and ends above `key_strip_reserve`,
/// so `bottom` is measured from `body`'s bottom edge rather than re-adding the strip.
#[derive(Clone, Debug, PartialEq)]
struct PaletteLayout {
    available_width: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    body_height: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    bar_height: f32,
    row_height: f32,
    count: usize,
    shown: std::ops::Range<usize>,
    #[cfg_attr(not(test), allow(dead_code))]
    panel_height: f32,
    bottom: f32,
}

fn palette_layout(
    viewport: [f32; 2],
    tab_bar_height: f32,
    key_strip_reserve: f32,
    line_height: f32,
    touch: bool,
    row_count: usize,
    current: Option<usize>,
) -> PaletteLayout {
    let viewport_w = non_negative(viewport[0]);
    let viewport_h = non_negative(viewport[1]);
    let available_width = if viewport_w > 2. * PALETTE_MARGIN {
        viewport_w - 2. * PALETTE_MARGIN
    } else {
        viewport_w
    };
    let body_height = (viewport_h - non_negative(tab_bar_height) - non_negative(key_strip_reserve)).max(0.);
    let line = non_negative(line_height).max(1.);
    let bar_height = line + 2. * PALETTE_PANEL_PAD + 2. * PALETTE_INPUT_PAD;
    let min_row_height = line + 2. * PALETTE_ROW_PAD_Y;
    let preferred_row_height = if touch {
        min_row_height.max(PALETTE_TOUCH_ROW_MIN)
    } else {
        min_row_height
    };
    let list_chrome = PALETTE_PANEL_GAP + 2. * PALETTE_PANEL_PAD;
    let room = body_height - 2. * PALETTE_MARGIN - bar_height - (list_chrome - PALETTE_ROW_GAP);
    let mut row_height = preferred_row_height;
    let mut count = (room / (row_height + PALETTE_ROW_GAP))
        .floor()
        .clamp(0., PALETTE_MAX_ROWS as f32) as usize;
    // Short touch keyboard viewports shrink a single row down to text height
    // before hiding the selected completion.
    if row_count > 0 && count == 0 {
        let raw_one_row = body_height - bar_height - list_chrome;
        if raw_one_row >= min_row_height {
            count = 1;
            row_height = (raw_one_row - 2. * PALETTE_MARGIN).clamp(min_row_height, preferred_row_height);
        }
    }
    let current = current.filter(|&c| c < row_count);
    let start = current
        .map_or(0, |c| (c + 1).saturating_sub(count))
        .min(row_count.saturating_sub(count));
    let shown = start..(start + count).min(row_count);
    let visible_rows = shown.len();
    let panel_height = if visible_rows == 0 {
        bar_height
    } else {
        bar_height
            + list_chrome
            + visible_rows as f32 * row_height
            + (visible_rows - 1) as f32 * PALETTE_ROW_GAP
    };
    let bottom = ((body_height - panel_height).max(0.) * 0.5).min(PALETTE_MARGIN);
    PaletteLayout {
        available_width,
        body_height,
        bar_height,
        row_height,
        count,
        shown,
        panel_height,
        bottom,
    }
}

/// Horizontal bounds and column caps for [`Desktop::palette_panel`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct PaletteColumns {
    left: f32,
    popup_width: f32,
    view_width: f32,
    address_width: f32,
    detail_cap: f32,
    status_cap: f32,
}

fn palette_columns(
    viewport_width: f32,
    available_width: f32,
    content_width: f32,
    label_width: f32,
    prompt_width: f32,
) -> PaletteColumns {
    let viewport_w = non_negative(viewport_width);
    let available = non_negative(available_width).min(viewport_w);
    let popup_width = non_negative(content_width).ceil().min(available);
    let left = (viewport_w - popup_width).clamp(0., PALETTE_MARGIN);
    let row_chrome = 2. * (PALETTE_PANEL_PAD + PALETTE_ROW_PAD_X);
    let view_width = (popup_width - row_chrome).max(0.);
    let col_budget = (view_width - PALETTE_ROW_MOD_GAPS).max(0.);
    let address_width = non_negative(label_width).min(available * 0.35).min(col_budget);
    let detail_cap = (available * 0.25).min((col_budget - address_width).max(0.));
    let bar_chrome = 2. * PALETTE_PANEL_PAD + 2. * PALETTE_PANEL_GAP;
    let status_cap = (available * 0.4).min((popup_width - bar_chrome - non_negative(prompt_width)).max(0.));
    PaletteColumns {
        left,
        popup_width,
        view_width,
        address_width,
        detail_cap,
        status_cap,
    }
}

fn palette_status_text(
    status: &str,
    selected: bool,
    current: Option<usize>,
    row_count: usize,
    count: usize,
) -> String {
    if !status.is_empty() {
        status.to_owned()
    } else if selected || row_count > count {
        format!("{}/{}", current.map_or(0, |c| c + 1), row_count)
    } else {
        String::new()
    }
}

/// Only mobile platforms register an `ElementInputHandler` for the command
/// palette so the soft keyboard opens; desktop platforms omit it so the OS IME
/// stays suspended while typing Latin commands and resumes when the palette closes.
fn palette_uses_input_handler(mobile: bool) -> bool {
    mobile
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaletteKeyOp {
    Ignore,
    Close,
    Move { delta: i32, cycle: bool },
    Accept,
    Edit,
}

fn palette_key_op(
    k: &Keystroke,
    action: input::KeyAction,
    composing: bool,
    text_empty: bool,
) -> PaletteKeyOp {
    if action == input::KeyAction::Release {
        return PaletteKeyOp::Ignore;
    }
    if composing && matches!(k.key.as_str(), "escape" | "enter") {
        return PaletteKeyOp::Ignore;
    }
    // CommandLine.handle_key: Ctrl+P / Ctrl+N move like the arrows.
    let key = match k.key.as_str() {
        "p" if k.modifiers.control => "up",
        "n" if k.modifiers.control => "down",
        key => key,
    };
    match key {
        "escape" => {
            if action == input::KeyAction::Press {
                PaletteKeyOp::Close
            } else {
                PaletteKeyOp::Ignore
            }
        }
        "tab" | "down" | "up" => PaletteKeyOp::Move {
            delta: if (key == "tab" && k.modifiers.shift) || key == "up" {
                -1
            } else {
                1
            },
            cycle: key == "tab",
        },
        "enter" => {
            if action == input::KeyAction::Press {
                PaletteKeyOp::Accept
            } else {
                PaletteKeyOp::Ignore
            }
        }
        // Backspace on an empty line closes it; otherwise the LineEdit
        // edits the line as shown, including a Tab preview.
        "backspace" if text_empty => {
            if action == input::KeyAction::Press {
                PaletteKeyOp::Close
            } else {
                PaletteKeyOp::Ignore
            }
        }
        _ => PaletteKeyOp::Edit,
    }
}

/// Record the key that closed a modal (`palette`, `editor`, dictation
/// key/transcript) so its trailing repeats and release stay consumed instead of
/// leaking to the focused pane or a newly opened modal.
pub(super) fn track_palette_close_key(
    held: &mut std::collections::HashSet<String>,
    key: &str,
    still_open: bool,
) -> bool {
    if !still_open {
        held.insert(key.to_owned());
        true
    } else {
        false
    }
}

/// Whether a modal key handler (`editor`, `tab_menu`, `palette`, dictation
/// key/transcript) should run for `action`: rejects releases and repeats of a
/// key already held when the modal opened or closed.
pub(super) fn modal_handles_key(
    held: &std::collections::HashSet<String>,
    key: &str,
    action: input::KeyAction,
) -> bool {
    action != input::KeyAction::Release
        && !(action == input::KeyAction::Repeat && held.contains(key))
}

#[cfg(test)]
mod tests {
    use super::{command_rows, framing, session_transition, tab_transition, MenuState, Target, Watch};
    use crate::checkpoints::configured::MenuCommand;

    fn state(session_steps: [bool; 3]) -> MenuState {
        MenuState {
            session_steps, sessions_open: false, agents: false, pane_status: false, resource_monitor: false, status_line: true,
            messages: false, notifications: false, side_panels: true, agent_sounds: false, scroll_fingers: None, fonts_enabled: true, multi_monitor: true,
            physics: false, follow_server: true, world: framing::World::default(), cursor_trail: 3,
            tab_effect: tab_transition::Mode::PushPull, session_effect: session_transition::Mode::COMMANDS[0].1,
            effects_profile: "world".into(), custom_profiles: vec![], navigation: "weighted".into(), language: "auto".into(),
            latest_checkpoint: None, checkpoint_machines: false, return_home: false, configured: vec![], world_table: None,
            mobile: false,
        }
    }

    #[test]
    fn changing_navigation_checks_only_the_selected_algorithm() {
        let mut menu = state([false; 3]);
        let modes = ["spatial", "nearest", "weighted"];
        for active in modes {
            menu.navigation = active.into();
            let rows = command_rows(&menu);
            let mut navigation: Vec<_> = rows.iter().filter_map(|row| match row.target {
                Target::Navigation(mode) => Some((mode, row.checked)),
                _ => None,
            }).collect();
            navigation.sort_unstable();
            assert_eq!(navigation, [
                ("nearest", active == "nearest"),
                ("spatial", active == "spatial"),
                ("weighted", active == "weighted"),
            ]);
        }
    }

    #[test]
    fn terminal_bell_has_one_dedicated_entry_before_client_dictation() {
        let rows = command_rows(&state([false; 3]));
        let positions = |name| rows.iter().enumerate()
            .filter_map(|(i, row)| (row.target == Target::Menu(name)).then_some(i))
            .collect::<Vec<_>>();
        let bell = positions("TerminalBell");
        let dictation = positions("ClientDictation");
        assert_eq!((bell.len(), dictation.len()), (1, 1));
        assert!(bell[0] < dictation[0]);
        assert_eq!(rows[bell[0]].title, "Terminal Bell…");
        assert!(!rows.iter().any(|row| row.title == "Notifications and Bell…"));
    }

    #[test]
    fn dictation_uses_the_mic_label_in_the_palette() {
        let rows = command_rows(&state([false; 3]));
        let row = rows.iter().find(|row| row.label == "ToggleDictation").unwrap();
        let settings = rows.iter().find(|row| row.title == "Client-side Dictation…").unwrap();
        assert!(matches!(settings.target, Target::Menu("ClientDictation")));
        assert_eq!(row.title, "Dictation");
        assert!(row.alias);
    }

    #[test]
    fn panel_titles_stay_fixed_and_sessions_has_one_command() {
        for open in [false, true] {
            let rows = command_rows(&MenuState {
                sessions_open: open, agents: open, pane_status: open, resource_monitor: open,
                messages: open, notifications: open, ..state([false; 3])
            });
            for (action, title) in [
                ("AllSessions", "Sessions Panel"), ("Agents", "Agents Panel"),
                ("PaneStatus", "Pane Status Panel"), ("ResourceMonitor", "Resource Monitor Panel"),
                ("Messages", "Messages Panel"), ("Notifications", "Notifications Panel"),
            ] {
                let row = rows.iter().find(|row| row.label == action).unwrap();
                assert_eq!(row.title, title);
                assert_eq!(row.checked, open);
                assert_eq!(rows.iter().filter(|other| other.target == row.target).count(), 1);
            }
        }
    }

    /// Runs the current Godot tree headless, with its own state folders and a
    /// temporary server, and compares the command line rows it lists.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires Godot and starts a temporary session server"]
    fn rows_match_the_godot_command_line() {
        use std::{path::Path, process::Command};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let gft = root.join("target/release/gft");
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let rows = home.join("rows.json");
        // Every path the app or server reads lives in `home`; the explicit
        // descriptor keeps `gft server stop` away from any other server.
        let isolate = |command: &mut Command| {
            command.env("HOME", home)
                .env("XDG_CONFIG_HOME", home.join("config")).env("XDG_DATA_HOME", home.join("data"))
                .env("XDG_CACHE_HOME", home.join("cache")).env("XDG_STATE_HOME", home.join("state"))
                .env("GRAFFITTY_SERVER_DESCRIPTOR", home.join("server.json")).env("GRAFFITTY_SERVER", &gft);
        };
        let mut godot = Command::new("godot");
        isolate(&mut godot);
        let status = godot.args(["--headless", "--path"]).arg(root.join("frontends/godot/project"))
            .args(["-s", "res://tests/command_line_rows.gd"]).env("GRAFFITTY_COMMAND_ROWS", &rows).status();
        let mut stop = Command::new(&gft);
        isolate(&mut stop);
        let _ = stop.args(["server", "stop", "--kill-sessions"]).status();
        assert!(status.unwrap().success(), "Godot did not finish");
        let godot: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(&rows).unwrap()).unwrap();
        let expected: Vec<(String, String, bool)> = godot.iter()
            .map(|row| (row["label"].as_str().unwrap().to_owned(), row["title"].as_str().unwrap().to_owned(), row["typed"] == true))
            .collect();
        // Match the legacy headless fixture with one session and the default docked panels.
        let mods = graffitty_client_config::mods::resolve(Default::default()).unwrap();
        let docked = |name: &str| mods[name].open != Some(false) && mods[name].enabled != Some(false);
        let startup = MenuState {
            agents: docked("agents"), sessions_open: docked("sessions"), multi_monitor: true,
            ..state([false; 3])
        };
        let actual: Vec<(String, String, bool)> = command_rows(&startup).into_iter()
            .map(|row| (row.label, row.title, row.alias)).collect();
        assert_eq!(actual, expected);
    }

    /// Godot-independent startup command-line contract covering the rows,
    /// order, deduplication and typed-only aliases that `command_line_rows.gd`
    /// captures without requiring Godot or a live server.
    #[test]
    fn default_startup_command_rows_stay_complete_and_ordered() {
        let mods = graffitty_client_config::mods::resolve(Default::default()).unwrap();
        let docked = |name: &str| mods[name].open != Some(false) && mods[name].enabled != Some(false);
        let startup = MenuState {
            agents: docked("agents"),
            sessions_open: docked("sessions"),
            multi_monitor: true,
            ..state([false; 3])
        };
        let rows = command_rows(&startup);

        let unique: std::collections::HashSet<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(unique.len(), rows.len(), "command rows must not contain duplicate labels");

        // All visible menu rows precede typed-only alias rows.
        let first_alias = rows.iter().position(|r| r.alias).expect("startup includes typed-only alias rows");
        assert!(rows[..first_alias].iter().all(|r| !r.alias));
        assert!(rows[first_alias..].iter().all(|r| r.alias));

        // Core startup menu rows appear in their menu order with untranslated titles.
        let expected_visible = [
            ("NewTab", "New Tab"),
            ("NewChromium", "New Chromium"),
            ("NewPaneRight", "New Pane Right"),
            ("ClosePane", "Close Pane"),
            ("NewWindow", "New Window"),
            ("Copy", "Copy"),
            ("Paste", "Paste"),
            ("Find", "Find…"),
            ("CopyMode", "Copy Mode"),
            ("Overview", "Overview"),
            ("ShowAllTabs", "Show All Tabs"),
            ("Agents", "Agents Panel"),
            ("StatusLine", "Status Line"),
            ("FitToPane", "Fit to Pane"),
            ("ToggleSidePanels", "Toggle Side Panels"),
            ("MultiMonitor", "Multi-Monitor"),
            ("NewSession", "New Session"),
            ("RenameSession", "Rename Session…"),
            ("RemoteAccessSettings", "Remote Access Settings…"),
            ("Servers", "Servers…"),
            ("AllSessions", "Sessions Panel"),
            ("SaveCheckpoint", "Save checkpoint"),
            ("InputSettings", "Input Settings…"),
            ("Effects", "Effects…"),
            ("Appearance", "Appearance…"),
            ("Fonts", "Fonts…"),
            ("FloatingPanePhysics", "Floating Pane Physics"),
            ("MainViewSizeFitToThisWindow", "Fit to This Window"),
            ("MainViewSizeFollowServer", "Follow Server"),
            ("EffectsProfileWorldDefault", "World Default"),
            ("NavigationWeighted", "Weighted"),
            ("Info", "Info"),
        ];
        let mut last_index = None;
        for (label, title) in expected_visible {
            let index = rows
                .iter()
                .position(|r| r.label == label)
                .unwrap_or_else(|| panic!("missing startup command row {label}"));
            let row = &rows[index];
            assert_eq!(row.title, title, "title mismatch for {label}");
            assert!(!row.alias, "{label} should be a visible menu row at startup");
            if let Some(prev) = last_index {
                assert!(index > prev, "{label} appeared out of menu order ({index} <= {prev})");
            }
            last_index = Some(index);
        }

        let row = |label: &str| rows.iter().find(|r| r.label == label).unwrap();
        assert_eq!(row("Agents").checked, startup.agents);
        assert_eq!(row("AllSessions").checked, startup.sessions_open);
        assert!(row("StatusLine").checked);
        assert!(row("ToggleSidePanels").checked);
        assert!(row("MainViewSizeFollowServer").checked);
        assert!(!row("MainViewSizeFitToThisWindow").checked);
        assert!(row("EffectsProfileWorldDefault").checked);
        assert!(row("NavigationWeighted").checked);

        for omitted in [
            "SendText",
            "Ignore",
            "SetEffectsProfile",
            "ToggleEffect",
            "OpenPanel",
            "NextSession",
            "PreviousSession",
            "LastSession",
        ] {
            assert!(!rows.iter().any(|r| r.label == omitted), "{omitted} must not be listed at startup");
        }

        for (label, title) in [
            ("CloseTab", "Close Tab"),
            ("CloseWindow", "Close Window"),
            ("FocusLeft", "Focus Left"),
            ("ToggleDictation", "Dictation"),
        ] {
            let alias = row(label);
            assert!(alias.alias, "{label} should be listed only once typed");
            assert_eq!(alias.title, title);
        }
    }

    /// Godot lists each session step only while it has a target.
    #[test]
    fn configured_menu_entries_lead_and_replace_built_ins() {
        let entries: Vec<graffitty_client_config::config::MenuItem> = serde_json::from_value(serde_json::json!([
            {"label": "Shell::Say hi", "action": "SendText", "text": "hi"},
            {"label": "View::Builds", "action": "OpenPanel", "name": "builds"},
            {"label": "Shell::New Tab", "action": "NewWindow"},
            {"label": "Shell::Gap", "action": "Separator"},
        ])).unwrap();
        let rows = command_rows(&MenuState { configured: entries, ..state([false; 3]) });
        let row = |label: &str| rows.iter().find(|r| r.label == label).unwrap();
        assert_eq!(rows[0].label, "SayHi");
        assert_eq!(row("SayHi").target, Target::Command(MenuCommand::SendText("hi".into())));
        assert_eq!(row("OpenPanel").target, Target::Command(MenuCommand::OpenPanel("builds".into())));
        // "Shell::New Tab" now opens a window; NewTab is only typed.
        assert_eq!(row("NewWindow").title, "New Tab");
        assert!(row("NewTab").alias);
    }

    #[test]
    fn renamed_world_replaces_only_its_own_target_and_keeps_the_literal_title() {
        for path in ["flat-3d", "/w/flat-3d", "/w/flat-3d/"] {
            let configured = serde_json::from_value(serde_json::json!([
                {"label": "View::World::Flat", "action": "SwitchWorld", "path": path},
                {"label": "View::World::Unknown", "action": "SwitchWorld", "path": "no-such-world"}
            ])).unwrap();
            let rows = command_rows(&MenuState {
                configured, world: framing::World::Flat3D, language: "ko".into(), ..state([false; 3])
            });
            let titles = |world| rows.iter().filter(|r| r.target == Target::World(world))
                .map(|r| (r.title.as_str(), r.checked)).collect::<Vec<_>>();
            assert_eq!(titles(framing::World::Flat3D), [("Flat", true)], "{path}");
            assert_eq!(titles(framing::World::Flat2D), [("Flat 2D", false)], "{path}");
            assert!(rows.iter().all(|r| r.title != "Unknown"), "unknown world id must not emit a row ({path})");
        }
    }

    #[test]
    fn world_setting_entries_are_named_by_label_and_ticked_by_value() {
        let entries: Vec<graffitty_client_config::config::MenuItem> = serde_json::from_value(serde_json::json!([
            {"label": "View::Tabs::Other", "action": "SetWorldSetting", "world": "flat-3d", "setting": "tab_switch.effect", "value": "push_pull"},
            {"label": "View::Tabs::Plain", "action": "SetWorldSetting", "world": "flat-2d", "setting": "tab_switch.effect", "value": "none"},
            {"label": "View::Tabs::Push", "action": "SetWorldSetting", "world": "flat-2d", "setting": "tab_switch.effect", "value": "push_pull"},
        ])).unwrap();
        let rows = command_rows(&MenuState { configured: entries, world: framing::World::Flat2D, ..state([false; 3]) });
        let row = |label: &str| rows.iter().find(|r| r.label == label).unwrap();
        assert!(!row("TabsOther").checked);
        assert!(!row("TabsPlain").checked);
        assert!(row("TabsPush").checked);
        assert!(matches!(&row("TabsPlain").target, super::Target::WorldSetting(entry) if entry.setting == "tab_switch.effect"));
    }

    /// Godot's command line has no checkpoint rows on mobile; the window's
    /// own server is chosen by `native::saved_on` (its tests).
    #[test]
    fn checkpoint_arguments_are_listed_except_on_touch() {
        use super::lists_checkpoints;
        assert!(lists_checkpoints(false, false));
        assert!(!lists_checkpoints(true, false), "touch, as Godot's mobile");
        // t72 r54 #1: a disconnected window shows no stale rows.
        assert!(!lists_checkpoints(false, true), "the window lost its server");
    }

    #[test]
    fn restore_checkpoint_asks_for_a_machine_when_several_or_only_remote_ones_list_history() {
        let latest = Some(("manual", "/saved/a.json".to_owned()));
        let restore = |machines, mobile| command_rows(&MenuState {
            latest_checkpoint: latest.clone(), checkpoint_machines: machines, mobile, ..state([false; 3])
        }).into_iter().find(|row| row.label == "RestoreCheckpoint").map(|row| row.target);
        assert_eq!(restore(false, false), Some(Target::Checkpoint("manual", "/saved/a.json".into())));
        assert_eq!(restore(true, false), Some(Target::Menu("RestoreCheckpoint")));
        // Phones have no This Computer: only the machine list restores there.
        assert_eq!(restore(false, true), None);
        assert_eq!(restore(true, true), Some(Target::Menu("RestoreCheckpoint")));
    }

    #[test]
    fn open_palette_watch_updates_restore_action_on_disconnect_and_reconnect_without_typing() {
        let mut watch = Watch {
            rows: 10,
            pane: Some(1),
            workspace: "main".into(),
        };
        assert!(!watch.should_close(Some(1), "main"));
        assert!(watch.should_close(Some(2), "main"));
        assert!(watch.should_close(Some(1), "other"));
        assert!(!watch.refresh(10));
        assert!(watch.refresh(20));
        assert!(!watch.refresh(20));
        assert!(watch.refresh(10));

        let latest = Some(("manual", "/saved/a.json".to_owned()));
        let candidates = |machines, mobile| {
            command_rows(&MenuState {
                latest_checkpoint: latest.clone(),
                checkpoint_machines: machines,
                mobile,
                ..state([false; 3])
            })
            .into_iter()
            .map(|row| {
                let target = row.target.value();
                super::Candidate {
                    identity: target.to_string(),
                    label: row.label,
                    title: row.title,
                    action: target,
                    hidden: false,
                    alias: row.alias,
                    detail: String::new(),
                    checked: row.checked,
                    session: None,
                    checkpoint: None,
                }
            })
            .collect()
        };

        // Desktop: open palette with "RestoreCheckpoint" typed updates without retyping on disconnect & reconnect.
        let mut model = graffitty_client_core::command_line::Model::default();
        model.set_text("RestoreCheckpoint".into());
        model.refresh(candidates(true, false));
        assert_eq!(
            model.accepted().map(|c| &c.action),
            Some(&serde_json::json!({"menu": "RestoreCheckpoint"}))
        );
        model.refresh(candidates(false, false));
        assert_eq!(
            model.accepted().map(|c| &c.action),
            Some(&serde_json::json!({"checkpoint": "/saved/a.json", "tag": "manual"}))
        );
        model.refresh(candidates(true, false));
        assert_eq!(
            model.accepted().map(|c| &c.action),
            Some(&serde_json::json!({"menu": "RestoreCheckpoint"}))
        );

        // Mobile: RestoreCheckpoint disappears on disconnect and reappears on reconnect.
        let mut mobile = graffitty_client_core::command_line::Model::default();
        mobile.set_text("RestoreCheckpoint".into());
        mobile.refresh(candidates(true, true));
        assert_eq!(
            mobile.accepted().map(|c| &c.action),
            Some(&serde_json::json!({"menu": "RestoreCheckpoint"}))
        );
        mobile.refresh(candidates(false, true));
        assert_eq!(mobile.accepted().map(|c| &c.action), None);
        mobile.refresh(candidates(true, true));
        assert_eq!(
            mobile.accepted().map(|c| &c.action),
            Some(&serde_json::json!({"menu": "RestoreCheckpoint"}))
        );
    }

    #[test]
    fn a_swapped_remote_window_can_return_home() {
        let labels = |home| -> Vec<String> {
            command_rows(&MenuState { return_home: home, ..state([false; 3]) }).into_iter().map(|r| r.label).collect()
        };
        let with = labels(true);
        let at = with.iter().position(|l| l == "Servers").unwrap();
        assert_eq!(with[at + 1], "ReturnToThisComputer");
        assert!(!labels(false).iter().any(|l| l == "ReturnToThisComputer"));
    }

    #[test]
    fn session_steps_follow_their_targets() {
        let labels = |steps| -> Vec<String> {
            command_rows(&state(steps)).into_iter().filter(|r| !r.alias).map(|r| r.label).collect()
        };
        let with = labels([true, true, false]);
        let at = with.iter().position(|l| l == "RenameSession").unwrap();
        assert_eq!(&with[at + 1..at + 3], ["NextSession", "PreviousSession"]);
        assert!(!with.iter().any(|l| l == "LastSession"));
        assert!(!labels([false; 3]).iter().any(|l| l.ends_with("Session") && l != "NewSession" && l != "RenameSession"));
        // A disabled step also keeps its action out of the typed rows.
        assert!(!command_rows(&state([false; 3])).iter().any(|r| r.label == "LastSession"));
    }

    #[test]
    fn desktop_lists_monitor_windows_and_mobile_excludes_desktop_only_entries() {
        let desktop: Vec<String> = command_rows(&state([false; 3])).into_iter().map(|r| r.label).collect();
        assert!(!desktop.iter().any(|l| l == "Displays"));
        assert!(desktop.iter().any(|l| l == "MultiMonitor"));
        assert!(desktop.iter().any(|l| l == "SaveCheckpoint"));
        assert!(!desktop.iter().any(|l| l == "SaveCheckpointAndQuit"));
        let mobile: Vec<String> = command_rows(&MenuState { mobile: true, ..state([false; 3]) })
            .into_iter()
            .map(|r| r.label)
            .collect();
        for forbidden in [
            "NewWindow",
            "Displays",
            "MultiMonitor",
            "RemoteAccessSettings",
            "SaveCheckpoint",
        ] {
            assert!(!mobile.iter().any(|l| l == forbidden), "mobile should omit {forbidden}");
        }
    }

    /// A disabled monitor command is not listed: GPUI registers no handler
    /// then, so the row would do nothing.
    #[test]
    fn flat_tab_transition_commands_keep_one_check_in_renderer_order() {
        use graffitty_client_config::bindings::Action::{TabTransitionNone, TabTransitionPushPull};
        use tab_transition::Mode::{None as Off, PushPull};
        let (flat, warning) = crate::world_settings::configure(
            &mut Default::default(), &crate::world_settings::FlatWorld::default(), framing::World::Flat2D,
        );
        assert!(warning.is_none());
        assert_eq!(flat.tab_switch, PushPull);
        for tab_effect in [flat.tab_switch, Off, PushPull] {
            let rows = command_rows(&MenuState { tab_effect, ..state([false; 3]) });
            let choices = rows.iter()
                .filter(|r| !r.alias && matches!(&r.target, Target::Action(TabTransitionNone | TabTransitionPushPull)))
                .map(|r| (r.title.as_str(), r.checked))
                .collect::<Vec<_>>();
            assert_eq!(choices, [("None", tab_effect == Off), ("Push/Pull", tab_effect == PushPull)]);
        }
    }

    #[test]
    fn switching_remote_and_local_palettes_restores_exactly_one_fonts_command() {
        for fonts_enabled in [true, false, true] {
            let rows = command_rows(&MenuState { fonts_enabled, ..state([false; 3]) });
            let fonts = rows.iter().filter(|row| row.label == "Fonts").collect::<Vec<_>>();
            assert_eq!(fonts.len(), usize::from(fonts_enabled));
            if fonts_enabled {
                assert_eq!(fonts[0].title, "Fonts…");
            }
        }
    }

    #[test]
    fn multi_monitor_is_listed_only_when_enabled() {
        for multi_monitor in [true, false] {
            let rows = command_rows(&MenuState { multi_monitor, ..state([false; 3]) });
            assert_eq!(rows.iter().any(|r| r.label == "MultiMonitor"), multi_monitor);
            assert!(!rows.iter().any(|r| r.label == "Displays"));
        }
    }

    #[test]
    fn no_command_opens_the_removed_monitor_extension() {
        for mobile in [false, true] {
            let rows = command_rows(&MenuState { mobile, ..state([true; 3]) });
            assert!(
                !rows.iter().any(|r| r.label.contains("MonitorExtension") || r.title.contains("Monitor Extension")),
                "mobile: {mobile}"
            );
        }
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn scenery_palette_world_setting_ticks_inherit_and_override_global_window() {
        use graffitty_client_config::config::{MacosWindow, WindowSection};
        let global = WindowSection {
            max_fps: Some(60),
            inactive_max_fps: Some(15),
            macos: Some(MacosWindow { blur_radius: Some(12) }),
            ..Default::default()
        };
        for (world, id) in [
            (framing::World::Custom("snowy-hill"), "snowy-hill"),
            (framing::World::Bistro, "bistro"),
        ] {
            let entries: Vec<graffitty_client_config::config::MenuItem> = serde_json::from_value(serde_json::json!([
                {"label": "View::Window::FPS 60", "action": "SetWorldSetting", "world": id, "setting": "window.max_fps", "value": 60},
                {"label": "View::Window::FPS 90", "action": "SetWorldSetting", "world": id, "setting": "window.max_fps", "value": 90},
                {"label": "View::Window::Idle 15", "action": "SetWorldSetting", "world": id, "setting": "window.inactive_max_fps", "value": 15},
                {"label": "View::Window::Blur 12", "action": "SetWorldSetting", "world": id, "setting": "window.macos.blur_radius", "value": 12},
            ])).unwrap();
            // Inherited from global [window] when the world has no [window] override.
            let inherited = super::world_settings::menu_table(None, Some(&global), id);
            let rows = command_rows(&MenuState {
                configured: entries.clone(),
                world,
                world_table: inherited,
                ..state([false; 3])
            });
            let checked = |label: &str| rows.iter().find(|r| r.label == label).unwrap().checked;
            assert!(checked("WindowFPS60"), "{id}");
            assert!(!checked("WindowFPS90"), "{id}");
            assert!(checked("WindowIdle15"), "{id}");
            assert!(checked("WindowBlur12"), "{id}");

            // Explicit world override replaces global max_fps while keeping other global window keys.
            let raw = toml::Value::Table("[window]\nmax_fps = 90".parse().unwrap());
            let overridden = super::world_settings::menu_table(Some(&raw), Some(&global), id);
            let rows = command_rows(&MenuState {
                configured: entries,
                world,
                world_table: overridden,
                ..state([false; 3])
            });
            let checked = |label: &str| rows.iter().find(|r| r.label == label).unwrap().checked;
            assert!(!checked("WindowFPS60"), "{id}");
            assert!(checked("WindowFPS90"), "{id}");
            assert!(checked("WindowIdle15"), "{id}");
            assert!(checked("WindowBlur12"), "{id}");
        }
    }

    #[test]
    fn flat_world_palette_does_not_inherit_global_window_ticks() {
        use graffitty_client_config::config::WindowSection;
        let global = WindowSection { max_fps: Some(60), ..Default::default() };
        let entries: Vec<graffitty_client_config::config::MenuItem> = serde_json::from_value(serde_json::json!([
            {"label": "View::Window::FPS 60", "action": "SetWorldSetting", "world": "flat-2d", "setting": "window.max_fps", "value": 60},
        ])).unwrap();
        let rows = command_rows(&MenuState {
            configured: entries,
            world: framing::World::Flat2D,
            world_table: super::world_settings::menu_table(None, Some(&global), "flat-2d"),
            ..state([false; 3])
        });
        assert!(!rows.iter().find(|r| r.label == "WindowFPS60").unwrap().checked);
    }

    #[test]
    fn session_search_includes_parked_local_return_without_duplicates() {
        use super::{ParkedLocal, SessionPeer, session_candidates};
        let local_group = graffitty_client_core::sessions_list::LOCAL;
        let local_id = |ws: &str| format!("session:{local_group}:{ws}");
        let remote_sessions = vec![serde_json::json!({"id": "$1", "name": "work"})];
        let local_sessions = vec![serde_json::json!({"id": "$0", "name": "home"})];
        let remote = SessionPeer {
            window: 10,
            group: "wss://remote.example",
            server: "buildbox".into(),
            workspace: "$1",
            sessions: &remote_sessions,
        };
        let live_local = SessionPeer {
            window: 20,
            group: local_group,
            server: "This computer".into(),
            workspace: "$0",
            sessions: &local_sessions,
        };

        // Remote window swapped from local $0, with duplicate parked entry from another remote window
        // and an empty entry: $0 appears once, qualified as a second server, and returns home on window 10.
        let parked = [
            ParkedLocal { window: 10, workspace: "$0" },
            ParkedLocal { window: 30, workspace: "$0" },
            ParkedLocal { window: 40, workspace: "$2" },
            ParkedLocal { window: 50, workspace: "" },
        ];
        let rows = session_candidates("$", 10, &[remote], &parked, "Session");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].label, "work  $1");
        assert_eq!(rows[0].detail, "buildbox");
        assert!(rows[0].checked);
        assert_eq!(rows[1].identity, local_id("$0"));
        assert_eq!(rows[1].label, "This computer/$0");
        assert_eq!(rows[1].detail, "This computer");
        assert!(!rows[1].checked);
        assert_eq!(rows[1].action, serde_json::json!({"return_home": true, "session": "$0", "window": 10}));
        assert_eq!(rows[2].identity, local_id("$2"));
        assert_eq!(rows[2].action, serde_json::json!({"return_home": true, "session": "$2", "window": 40}));

        // Qualified `$This/0` query matches the parked local target through the shared ranker.
        let mut model = graffitty_client_core::command_line::Model::default();
        model.set_text("$This/0".into());
        model.refresh(rows);
        assert_eq!(
            model.accepted().map(|c| &c.action),
            Some(&serde_json::json!({"return_home": true, "session": "$0", "window": 10}))
        );

        // When a live local window is already connected, parked local_return entries are omitted.
        let remote2 = SessionPeer {
            window: 10,
            group: "wss://remote.example",
            server: "buildbox".into(),
            workspace: "$1",
            sessions: &remote_sessions,
        };
        let with_live = session_candidates("$", 10, &[remote2, live_local], &parked, "Session");
        assert_eq!(with_live.iter().filter(|c| c.identity == local_id("$0")).count(), 1);
        assert_eq!(
            with_live.iter().find(|c| c.identity == local_id("$0")).unwrap().action,
            serde_json::json!({"session": "$0", "window": 20})
        );

        // A disconnected remote window (no live peers) still exposes its parked local return session.
        let disconnected = session_candidates("$", 10, &[], &[ParkedLocal { window: 10, workspace: "$0" }], "Session");
        assert_eq!(disconnected.len(), 1);
        assert_eq!(disconnected[0].label, "$0");
        assert_eq!(disconnected[0].detail, "Session");
        assert_eq!(disconnected[0].action, serde_json::json!({"return_home": true, "session": "$0", "window": 10}));
    }

    #[test]
    fn dollar_prefix_query_matches_session_name_and_targets_stable_id() {
        use super::{SessionPeer, session_candidates};
        let local_group = graffitty_client_core::sessions_list::LOCAL;
        let sessions = vec![
            serde_json::json!({"id": "$1", "name": "alpha"}),
            serde_json::json!({"id": "$2", "name": "beta"}),
            serde_json::json!({"id": "$3", "name": null, "automatic_name": "3"}),
        ];
        let peer = SessionPeer {
            window: 10,
            group: local_group,
            server: "This computer".into(),
            workspace: "$1",
            sessions: &sessions,
        };
        let rows = session_candidates("$beta", 10, &[peer], &[], "Session");
        assert_eq!(rows.len(), 3);
        let mut model = graffitty_client_core::command_line::Model::default();
        model.set_text("$beta".into());
        model.refresh(rows);
        let accepted = model.accepted().expect("$beta matches beta");
        assert_eq!(accepted.label, "beta  $2");
        assert_eq!(accepted.action, serde_json::json!({"session": "$2", "window": 10}));
    }

    #[test]
    fn command_palette_disables_ime_handler_on_desktop_and_keeps_it_on_mobile() {
        assert!(!super::palette_uses_input_handler(false));
        assert!(super::palette_uses_input_handler(true));
        assert_eq!(
            super::palette_uses_input_handler(cfg!(any(target_os = "ios", target_os = "android"))),
            cfg!(any(target_os = "ios", target_os = "android")),
        );
    }

    #[test]
    fn palette_route_rejects_closed_or_swapped_other_windows() {
        use super::{PaletteRoute, route_window_target};
        let remote_target = serde_json::json!({"session": "$1", "window": 20, "entity": 200});
        // Matching live peer window routes remotely.
        assert_eq!(
            route_window_target(&remote_target, 10, 100, |w| (w == 20).then_some(("peer", 200))),
            PaletteRoute::Remote("peer"),
        );
        // Closed peer window must return Stale instead of falling through to Local.
        assert_eq!(
            route_window_target(&remote_target, 10, 100, |_| None::<(&str, u64)>),
            PaletteRoute::Stale,
        );
        // Peer window swapped in-place (same WindowId, new Desktop entity) returns Stale.
        assert_eq!(
            route_window_target(&remote_target, 10, 100, |w| (w == 20).then_some(("peer", 201))),
            PaletteRoute::Stale,
        );
        // Local target with matching window and entity runs locally; mismatched entity is Stale.
        let local_target = serde_json::json!({"tab": 1, "window": 10, "entity": 100});
        assert_eq!(
            route_window_target(&local_target, 10, 100, |_| None::<(&str, u64)>),
            PaletteRoute::Local,
        );
        assert_eq!(
            route_window_target(&local_target, 10, 101, |_| None::<(&str, u64)>),
            PaletteRoute::Stale,
        );
        // Forwarded target (window cleared, entity kept) rejects a swapped destination Desktop.
        let forwarded = serde_json::json!({"session": "$1", "window": null, "entity": 200});
        assert_eq!(
            route_window_target(&forwarded, 20, 200, |_| None::<(&str, u64)>),
            PaletteRoute::Local,
        );
        assert_eq!(
            route_window_target(&forwarded, 20, 201, |_| None::<(&str, u64)>),
            PaletteRoute::Stale,
        );
    }

    #[test]
    fn palette_key_guards_repeat_close_and_tracks_closed_keys_in_held() {
        use super::{PaletteKeyOp, palette_key_op, track_palette_close_key};
        use gpui::Keystroke;
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        let bs = Keystroke::parse("backspace").unwrap();
        let enter = Keystroke::parse("enter").unwrap();
        let esc = Keystroke::parse("escape").unwrap();
        let ctrl_n = Keystroke::parse("ctrl-n").unwrap();

        // Repeat Backspace at an empty line, Repeat Escape, and Repeat Enter must not close or execute.
        assert_eq!(palette_key_op(&bs, KeyAction::Repeat, false, true), PaletteKeyOp::Ignore);
        assert_eq!(palette_key_op(&esc, KeyAction::Repeat, false, false), PaletteKeyOp::Ignore);
        assert_eq!(palette_key_op(&esc, KeyAction::Repeat, true, false), PaletteKeyOp::Ignore);
        assert_eq!(palette_key_op(&enter, KeyAction::Repeat, false, false), PaletteKeyOp::Ignore);
        assert_eq!(palette_key_op(&enter, KeyAction::Repeat, false, true), PaletteKeyOp::Ignore);
        // Repeat Backspace still edits non-empty text; navigation repeats still move selection.
        assert_eq!(palette_key_op(&bs, KeyAction::Repeat, false, false), PaletteKeyOp::Edit);
        assert_eq!(palette_key_op(&ctrl_n, KeyAction::Repeat, false, false), PaletteKeyOp::Move { delta: 1, cycle: false });
        // Fresh Press closes on empty Backspace/Escape and accepts on Enter; composition blocks Escape/Enter.
        assert_eq!(palette_key_op(&bs, KeyAction::Press, false, true), PaletteKeyOp::Close);
        assert_eq!(palette_key_op(&esc, KeyAction::Press, false, false), PaletteKeyOp::Close);
        assert_eq!(palette_key_op(&enter, KeyAction::Press, false, false), PaletteKeyOp::Accept);
        assert_eq!(palette_key_op(&esc, KeyAction::Press, true, false), PaletteKeyOp::Ignore);
        assert_eq!(palette_key_op(&enter, KeyAction::Press, true, false), PaletteKeyOp::Ignore);
        assert_eq!(palette_key_op(&esc, KeyAction::Release, false, false), PaletteKeyOp::Ignore);

        // Staying open records nothing; closing records the key so later Repeat/Release stay swallowed.
        let mut held = HashSet::new();
        assert!(!track_palette_close_key(&mut held, &bs.key, true));
        assert!(held.is_empty());
        for stroke in [&bs, &esc, &enter] {
            assert!(track_palette_close_key(&mut held, &stroke.key, false));
            assert!(held.contains(&stroke.key));
            assert!(held.remove(&stroke.key));
        }
    }

    #[test]
    fn modal_key_guard_swallows_held_repeats_until_release_or_fresh_press() {
        use super::{modal_handles_key, track_palette_close_key};
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        let mut held = HashSet::new();
        // Closing the palette with Enter (e.g. opening Rename/Settings/TabMenu)
        // records "enter" in held so trailing repeats do not leak into the modal.
        assert!(track_palette_close_key(&mut held, "enter", false));
        assert!(!modal_handles_key(&held, "enter", KeyAction::Repeat));
        assert!(!modal_handles_key(&held, "enter", KeyAction::Release));
        // Keys pressed inside the newly opened modal still dispatch and repeat.
        assert!(modal_handles_key(&held, "a", KeyAction::Press));
        assert!(modal_handles_key(&held, "a", KeyAction::Repeat));
        assert!(!modal_handles_key(&held, "a", KeyAction::Release));
        // After Release clears held, a fresh Press passes into the modal.
        assert!(held.remove("enter"));
        assert!(modal_handles_key(&held, "enter", KeyAction::Press));

        // A shortcut key held when opening the palette (e.g. Prefix + `:`)
        // stays blocked on Repeat until released or freshly pressed.
        held.insert(":".into());
        assert!(!modal_handles_key(&held, ":", KeyAction::Repeat));
        assert!(modal_handles_key(&held, ":", KeyAction::Press));
        assert!(held.remove(":"));
        assert!(modal_handles_key(&held, ":", KeyAction::Repeat));
    }

    #[test]
    fn editor_and_dictation_modals_block_palette_enter_repeats_and_track_close_keys() {
        use super::{modal_handles_key, track_palette_close_key};
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        let mut held = HashSet::new();

        // Opening Client-side Dictation… from the palette with Enter held:
        // palette close records "enter", so the newly opened dictation key form
        // ignores trailing Enter repeats instead of auto-saving.
        assert!(track_palette_close_key(&mut held, "enter", false));
        assert!(!modal_handles_key(&held, "enter", KeyAction::Repeat));
        assert!(!modal_handles_key(&held, "enter", KeyAction::Release));
        assert!(held.remove("enter"));
        assert!(modal_handles_key(&held, "enter", KeyAction::Press));

        // Staying open on an ordinary edit key does not record the key, so
        // editing repeats (e.g. holding Backspace) keep working.
        assert!(!track_palette_close_key(&mut held, "backspace", true));
        assert!(!held.contains("backspace"));
        assert!(modal_handles_key(&held, "backspace", KeyAction::Repeat));

        // Closing a nested layer (dropdown/color picker/IME composition) or
        // starting an async close keeps the modal open while recording the key
        // in held so trailing repeats neither cascade into the parent modal nor
        // leak to the focused pane once the async close completes.
        for key in ["escape", "enter"] {
            assert!(!track_palette_close_key(&mut held, key, true));
            held.insert(key.into());
            assert!(!modal_handles_key(&held, key, KeyAction::Repeat));
            assert!(!modal_handles_key(&held, key, KeyAction::Release));
            assert!(held.remove(key));
        }

        // Closing an editor or dictation modal with Escape or Enter records the
        // key in held so subsequent Repeat/Release stay swallowed.
        for key in ["escape", "enter"] {
            assert!(track_palette_close_key(&mut held, key, false));
            assert!(held.contains(key));
            assert!(!modal_handles_key(&held, key, KeyAction::Repeat));
            assert!(!modal_handles_key(&held, key, KeyAction::Release));
            assert!(held.remove(key));
        }
    }

    #[test]
    fn palette_layout_fits_touch_keyboard_cycles_and_keeps_selected_row() {
        use super::{palette_columns, palette_layout, palette_status_text};

        let line = 22.;
        let key_strip = crate::touch::KEY_STRIP_HEIGHT;
        // Mirrors command_line_layout_smoke.gd: 320x480 phone across keyboard insets
        // with 30 rows and the 30th candidate selected.
        let mut baseline = None;
        for inset in [0., 240., 300., 0.] {
            let viewport_h = 480. - inset;
            let strip = inset > 0.;
            let compact = strip && viewport_h < 220.;
            let tab_bar = if compact { 0. } else { 42. };
            let reserve = if strip { key_strip } else { 0. };
            let layout = palette_layout([320., viewport_h], tab_bar, reserve, line, true, 30, Some(29));
            assert_eq!(layout.body_height, viewport_h - tab_bar - reserve);
            assert!(!layout.shown.is_empty(), "selected completion stays visible at inset {inset}");
            assert!(layout.shown.contains(&29), "selected 30th row stays in page at inset {inset}");
            assert!(layout.bottom >= 0. && layout.bottom <= 8., "bottom margin is bounded at inset {inset}");
            assert!(
                layout.bottom + layout.panel_height <= layout.body_height,
                "palette stays within body above key strip at inset {inset}: {} + {} > {}",
                layout.bottom,
                layout.panel_height,
                layout.body_height,
            );
            assert!(
                tab_bar + layout.bottom + layout.panel_height <= viewport_h - reserve,
                "palette stays within keyboard-safe viewport at inset {inset}",
            );
            assert_eq!(palette_status_text("", true, Some(29), 30, layout.count), "30/30");
            let cols = palette_columns(320., layout.available_width, 1200., 500., 5.);
            assert!(cols.left >= 0. && cols.left + cols.popup_width <= 320.);
            assert!(cols.address_width + cols.detail_cap + 48. <= cols.view_width);
            if inset == 0. {
                if let Some(first) = &baseline {
                    assert_eq!(&layout, first, "closing the keyboard restores the layout");
                } else {
                    baseline = Some(layout);
                }
            }
        }
    }

    #[test]
    fn palette_layout_handles_short_touch_and_desktop_displays_without_overflow() {
        use super::palette_layout;

        let line = 22.;
        let key_strip = crate::touch::KEY_STRIP_HEIGHT;

        // Short landscape touch keyboard heights (tab bar hidden in compact mode):
        // 155px keeps a full 44px touch row; 140px and 130px compact the row to keep
        // the selected completion visible inside `body` without clipping.
        let l155 = palette_layout([360., 155.], 0., key_strip, line, true, 30, Some(29));
        assert_eq!(l155.shown, 29..30);
        assert_eq!(l155.row_height, 44.);
        assert_eq!(l155.bottom, 8.);
        assert!(l155.bottom + l155.panel_height <= l155.body_height);

        let l140 = palette_layout([360., 140.], 0., key_strip, line, true, 30, Some(29));
        assert_eq!(l140.shown, 29..30);
        assert_eq!(l140.row_height, 30.);
        assert_eq!(l140.bottom, 8.);
        assert!(l140.bottom + l140.panel_height <= l140.body_height);

        let l130 = palette_layout([360., 130.], 0., key_strip, line, true, 30, Some(29));
        assert_eq!(l130.shown, 29..30);
        assert_eq!(l130.row_height, line + 6.);
        assert_eq!(l130.bottom, 4.);
        assert!(l130.bottom + l130.panel_height <= l130.body_height);

        // When body height cannot fit both the input bar and even one text-height row,
        // hide the list and keep the input bar inside body bounds.
        let tiny = palette_layout([360., 100.], 0., key_strip, line, true, 30, Some(29));
        assert!(tiny.shown.is_empty());
        assert_eq!(tiny.panel_height, tiny.bar_height);
        assert!(tiny.bottom + tiny.panel_height <= tiny.body_height);

        // Short desktop display with a 42px tab bar must account for tab bar and list chrome.
        let desktop = palette_layout([800., 300.], 42., 0., line, false, 30, Some(29));
        assert_eq!(desktop.body_height, 258.);
        assert_eq!(desktop.count, 6);
        assert_eq!(desktop.shown, 24..30);
        assert!(desktop.bottom + desktop.panel_height <= desktop.body_height);
    }

    #[test]
    fn palette_columns_stay_bounded_on_narrow_and_wide_displays() {
        use super::{palette_columns, palette_layout};

        for width in [320., 200., 160., 80., 10., 0.] {
            let layout = palette_layout([width, 480.], 42., 0., 22., true, 10, Some(0));
            let cols = palette_columns(width, layout.available_width, 1500., 600., 5.);
            assert!(cols.left >= 0. && cols.popup_width >= 0.);
            assert!(cols.left + cols.popup_width <= width + 1e-4, "width {width}: {cols:?}");
            assert!(cols.view_width >= 0. && cols.address_width >= 0. && cols.detail_cap >= 0.);
            if cols.view_width >= 48. {
                assert!(
                    cols.address_width + cols.detail_cap + 48. <= cols.view_width + 1e-4,
                    "row columns overflow view_width at {width}: {cols:?}",
                );
            } else {
                assert_eq!(cols.address_width, 0.);
                assert_eq!(cols.detail_cap, 0.);
            }
            if cols.popup_width >= 25. {
                assert!(
                    20. + 5. + cols.status_cap <= cols.popup_width + 1e-4,
                    "bar status overflows popup_width at {width}: {cols:?}",
                );
            }
        }

        // Wide display with modest content keeps full label width without shrinking.
        let wide = palette_layout([1280., 800.], 42., 0., 22., false, 5, Some(0));
        let cols = palette_columns(1280., wide.available_width, 246., 140., 5.);
        assert_eq!(cols.popup_width, 246.);
        assert_eq!(cols.left, 8.);
        assert_eq!(cols.address_width, 140.);
        assert_eq!(cols.detail_cap, 30.);

        // Non-finite and negative dimensions sanitize cleanly without panicking.
        let bad = palette_layout([f32::NAN, -50.], f32::INFINITY, -10., f32::NAN, true, 5, Some(99));
        assert_eq!(bad.available_width, 0.);
        assert_eq!(bad.body_height, 0.);
        assert!(bad.shown.is_empty());
        let bad_cols = palette_columns(f32::NAN, bad.available_width, f32::INFINITY, -5., f32::NAN);
        assert_eq!(bad_cols.popup_width, 0.);
        assert_eq!(bad_cols.left, 0.);
    }

    #[test]
    fn show_all_tabs_is_listed_and_accepted_from_command_mode_queries() {
        // Mirrors tab_search_smoke.gd command-mode check: ShowAllTabs is exposed in the
        // palette on desktop and mobile, and kebab-case `show-all-tabs`, spaced
        // `Show All Tabs`, and PascalCase `ShowAllTabs` all resolve to Action::ShowAllTabs.
        use graffitty_client_config::bindings::Action;

        for mobile in [false, true] {
            let rows = command_rows(&MenuState { mobile, ..state([false; 3]) });
            let row = rows.iter().find(|r| r.label == "ShowAllTabs").expect("ShowAllTabs row");
            assert_eq!(row.title, "Show All Tabs");
            assert!(!row.alias);
            assert_eq!(row.target, Target::Action(Action::ShowAllTabs));

            let candidates: Vec<_> = rows
                .into_iter()
                .map(|row| {
                    let target = row.target.value();
                    super::Candidate {
                        identity: target.to_string(),
                        label: row.label,
                        title: row.title,
                        action: target,
                        hidden: false,
                        alias: row.alias,
                        detail: String::new(),
                        checked: row.checked,
                        session: None,
                        checkpoint: None,
                    }
                })
                .collect();

            for query in ["show-all-tabs", "Show All Tabs", "ShowAllTabs"] {
                let mut model = graffitty_client_core::command_line::Model::default();
                model.set_text(query.into());
                model.refresh(candidates.clone());
                let accepted = model.accepted().unwrap_or_else(|| panic!("mobile={mobile} query={query}"));
                assert_eq!(accepted.action, serde_json::json!({"action": "ShowAllTabs"}), "mobile={mobile} query={query}");
                assert_eq!(
                    accepted.action["action"].as_str().and_then(Action::from_name),
                    Some(Action::ShowAllTabs),
                    "mobile={mobile} query={query}"
                );
            }
        }
    }

    #[test]
    fn palette_source_title_hash_tracks_language_focus_pins_and_title_metadata() {
        use super::hash_palette_window_titles;
        use serde_json::json;
        use std::collections::{BTreeMap, BTreeSet};
        use std::hash::Hasher;

        let hash_of = |language: Option<&str>,
                       tab: Option<u64>,
                       pane: Option<u64>,
                       pinned_tabs: &BTreeSet<u64>,
                       metadata: &BTreeMap<u64, serde_json::Value>,
                       titles: &BTreeMap<u64, String>| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            hash_palette_window_titles(&mut hasher, language, tab, pane, pinned_tabs, metadata, titles);
            hasher.finish()
        };

        let base_meta = BTreeMap::from([(
            7,
            json!({
                "tab": 10,
                "title": "File viewer",
                "pinned_title": "",
                "builtin_title": "File viewer",
                "title_is_fallback": false,
            }),
        )]);
        let base_titles = BTreeMap::from([(10, "File viewer".to_owned())]);
        let base_pinned = BTreeSet::new();
        let base = hash_of(Some("en-US"), Some(10), Some(7), &base_pinned, &base_meta, &base_titles);

        assert_ne!(
            hash_of(Some("ko"), Some(10), Some(7), &base_pinned, &base_meta, &base_titles),
            base,
            "language change must invalidate palette sources",
        );
        assert_ne!(
            hash_of(Some("en-US"), Some(11), Some(7), &base_pinned, &base_meta, &base_titles),
            base,
            "active tab change must invalidate palette sources",
        );
        assert_ne!(
            hash_of(Some("en-US"), Some(10), Some(8), &base_pinned, &base_meta, &base_titles),
            base,
            "focused pane change must invalidate palette sources",
        );
        assert_ne!(
            hash_of(Some("en-US"), Some(10), Some(7), &BTreeSet::from([10]), &base_meta, &base_titles),
            base,
            "pinned tab set change must invalidate palette sources",
        );

        let mut pinned_meta = base_meta.clone();
        pinned_meta.get_mut(&7).unwrap()["pinned_title"] = json!("File viewer");
        assert_ne!(
            hash_of(Some("en-US"), Some(10), Some(7), &base_pinned, &pinned_meta, &base_titles),
            base,
            "pinned_title change with identical title must invalidate palette sources",
        );

        let mut builtin_meta = base_meta.clone();
        builtin_meta.get_mut(&7).unwrap()["builtin_title"] = json!("");
        assert_ne!(
            hash_of(Some("en-US"), Some(10), Some(7), &base_pinned, &builtin_meta, &base_titles),
            base,
            "builtin_title change with identical title must invalidate palette sources",
        );

        let mut fallback_meta = base_meta.clone();
        fallback_meta.get_mut(&7).unwrap()["title_is_fallback"] = json!(true);
        assert_ne!(
            hash_of(Some("en-US"), Some(10), Some(7), &base_pinned, &fallback_meta, &base_titles),
            base,
            "title_is_fallback change with identical title must invalidate palette sources",
        );
    }

    #[test]
    fn command_name_joins_submenus_strips_punctuation_and_keeps_non_ascii() {
        assert_eq!(super::command_name(&["View", "Cursor Trail", "Smear"], false), "CursorTrailSmear");
        assert_eq!(super::command_name(&["View", "Cursor Trail", "Smear"], true), "ViewCursorTrailSmear");
        assert_eq!(super::command_name(&["Edit", "Input Settings…"], false), "InputSettings");
        assert_eq!(super::command_name(&["세션", "저장"], false), "저장");
        assert_eq!(super::command_name(&["Standalone"], false), "Standalone");
    }

    #[test]
    fn notifications_query_and_shortcut_hints_resolve_menued_and_alias_commands() {
        use graffitty_client_config::{
            bindings::{Action, Platform},
            config::{Dirs, parse, resolve_documents},
        };
        use graffitty_fuzzy_rank::Tier;
        use std::path::Path;

        let config = parse(
            "[bindings]\nCopyMode = 'Ctrl+Shift+X'\nFocusLeft = 'Alt+H'\n",
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let bindings = resolve_documents(vec![config], Platform::Linux).unwrap().bindings;

        let rows = command_rows(&MenuState {
            latest_checkpoint: Some(("auto", "/tmp/a1.json".into())),
            ..state([false; 3])
        });
        assert!(
            !rows.iter().any(|r| r.label.starts_with("SwitchSession")
                || r.label.starts_with("ResumeAutoCheckpoint")
                || r.label.starts_with("ResumeManualCheckpoint")),
            "session and checkpoint submenu entries must not pollute command mode",
        );
        assert_eq!(rows.iter().filter(|r| r.label == "RestoreCheckpoint").count(), 1);

        let candidates: Vec<_> = rows
            .into_iter()
            .map(|row| {
                let detail = match row.target {
                    Target::Action(action) if row.shortcut => crate::commands::shortcut_text(&bindings, action),
                    _ => String::new(),
                };
                let target = row.target.value();
                super::Candidate {
                    identity: target.to_string(),
                    label: row.label,
                    title: row.title,
                    action: target,
                    hidden: false,
                    alias: row.alias,
                    detail,
                    checked: row.checked,
                    session: None,
                    checkpoint: None,
                }
            })
            .collect();

        // Notifications resolves cleanly to Action::Notifications, independent of Messages.
        let mut model = graffitty_client_core::command_line::Model::default();
        model.set_text("Notifications".into());
        model.refresh(candidates.clone());
        assert_eq!(model.rows[0].tier, Tier::Exact as usize);
        let accepted = model.accepted().expect("Notifications matches");
        assert_eq!(accepted.label, "Notifications");
        assert_eq!(accepted.title, "Notifications Panel");
        assert_eq!(accepted.action, serde_json::json!({"action": "Notifications"}));
        assert_eq!(
            accepted.action["action"].as_str().and_then(Action::from_name),
            Some(Action::Notifications),
        );

        // Both menued (CopyMode) and unmenued alias (FocusLeft) actions carry their bound shortcut hint.
        let expected_copy = crate::commands::shortcut_text(&bindings, Action::CopyMode);
        let expected_focus = crate::commands::shortcut_text(&bindings, Action::FocusLeft);
        assert!(!expected_copy.is_empty() && !expected_focus.is_empty());

        model.set_text("copy-mode".into());
        model.refresh(candidates.clone());
        assert_eq!(model.rows[0].candidate.label, "CopyMode");
        assert_eq!(model.rows[0].candidate.detail, expected_copy);

        model.set_text("FocusLeft".into());
        model.refresh(candidates);
        assert_eq!(model.rows[0].candidate.label, "FocusLeft");
        assert_eq!(model.rows[0].candidate.title, "Focus Left");
        assert_eq!(model.rows[0].candidate.detail, expected_focus);
    }

    #[test]
    fn dollar_session_queries_handle_remote_ids_removed_selection_and_disconnect() {
        use super::{SessionPeer, session_candidates};

        let local_group = graffitty_client_core::sessions_list::LOCAL;
        let local_sessions = vec![
            serde_json::json!({"id": "$1", "name": "main", "automatic_name": null}),
            serde_json::json!({"id": "$2", "name": "notes", "automatic_name": null}),
            serde_json::json!({"id": "$3", "name": "work", "automatic_name": null}),
        ];
        let remote_sessions = vec![
            serde_json::json!({"id": "$1", "name": "build", "automatic_name": null}),
            serde_json::json!({"id": "$4", "name": "Automation", "automatic_name": null}),
        ];

        // Removing a selected session never falls through to another row.
        fn single_peer(sessions: &[serde_json::Value]) -> Vec<SessionPeer<'_>> {
            vec![SessionPeer {
                window: 10,
                group: graffitty_client_core::sessions_list::LOCAL,
                server: "This computer".into(),
                workspace: "$1",
                sessions,
            }]
        }
        let mut model = graffitty_client_core::command_line::Model::default();
        model.set_text("$".into());
        model.refresh(session_candidates("$", 10, &single_peer(&local_sessions), &[], "Session"));
        let labels: Vec<_> = model.rows.iter().map(|r| r.candidate.label.as_str()).collect();
        assert_eq!(labels, ["main  $1", "notes  $2", "work  $3"]);
        assert!(model.rows[0].candidate.checked);
        model.select(1);
        assert_eq!(model.accepted().unwrap().action, serde_json::json!({"session": "$2", "window": 10}));

        let remaining = vec![local_sessions[0].clone(), local_sessions[2].clone()];
        model.refresh(session_candidates("$", 10, &single_peer(&remaining), &[], "Session"));
        assert!(model.accepted().is_none(), "a removed session must not fall back to another row");
        assert_eq!(model.status, "The chosen row closed: choose again");

        // Disconnected server without parked local sessions lists no stale session rows.
        model.set_text("$".into());
        model.refresh(session_candidates("$", 10, &[], &[], "Session"));
        assert!(model.rows.is_empty());

        // Remote server sessions qualify with `server/` and match name, numeric ID, and `$ID`.
        let peers = [
            SessionPeer {
                window: 10,
                group: local_group,
                server: "This computer".into(),
                workspace: "$1",
                sessions: &local_sessions,
            },
            SessionPeer {
                window: 20,
                group: "wss://studio.example",
                server: "studio".into(),
                workspace: "$1",
                sessions: &remote_sessions,
            },
        ];
        let all = session_candidates("$", 10, &peers, &[], "Session");
        assert!(all.iter().any(|c| c.label == "main  $1" && c.checked));
        assert!(all.iter().any(|c| c.label == "studio/Automation  $4" && !c.checked));

        for query in ["$studio/Automation", "$studio/4", "$studio/$4"] {
            let mut m = graffitty_client_core::command_line::Model::default();
            m.set_text(query.into());
            m.refresh(session_candidates(query, 10, &peers, &[], "Session"));
            assert_eq!(
                m.accepted().map(|c| &c.action),
                Some(&serde_json::json!({"session": "$4", "window": 20})),
                "{query}",
            );
        }
    }
}
