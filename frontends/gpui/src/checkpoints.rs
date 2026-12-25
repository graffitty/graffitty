//! Sessions checkpoint commands use the CLI's history and restore through
//! the session server (importer.rs).
pub(super) mod native;
mod machine;
mod dialog;
use machine::{Machine,SaveForm};
pub(super) mod configured;
use graffitty_client_core::checkpoint as importer;
#[cfg(test)]
#[path = "checkpoints/importer.rs"]
mod importer_tests;

use super::*;
use anyhow::{Context as _, ensure};
use graffitty_graph_protocol::Rpc;
use std::{
    path::Path,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

/// App-wide checkpoint busy flag: guards menu saves/restores and
/// app-socket `restore_checkpoint` / `session.capture`.
static BUSY: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

pub(crate) fn try_begin() -> bool {
    BUSY.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

pub(crate) fn finish() {
    BUSY.store(false, Ordering::SeqCst);
}

gpui::actions!(sessions, [Save, ManualHistory, AutoHistory]);

#[derive(Clone, Debug, PartialEq, gpui::Action)]
#[action(namespace = sessions, no_json)]
pub(super) struct RestoreRecord {
    pub tag: &'static str,
    pub path: String,
    pub descriptor: PathBuf,
}

const SAVE: &str = "Save checkpoint";
const MANUAL: &str = "Resume manual checkpoint";
const AUTO: &str = "Resume auto checkpoint";

fn view_menu_availability(view_state: Option<&commands::ViewMenuState>) -> (bool, bool) {
    (
        view_state.is_none_or(|state| state.fonts_enabled),
        view_state.is_none_or(|state| state.multi_monitor_enabled),
    )
}

pub(super) fn install(choice: &str, cx: &App) {
    use graffitty_client_core::localization;
    let locale = localization::effective(None, choice);
    let label = |source: &str| localization::text(locale, source).into_owned();
    use graffitty_client_config::bindings::Action;
    let shell_command = |title, action| {
        MenuItem::action(label(title), commands::ShellCommand(action))
    };
    let selected_language = if choice == "auto" { "auto" } else { locale };
    let languages = language::choices().map(|(code, name)| {
        MenuItem::checked_action(label(name), language::SelectLanguage(code.to_owned()), code == selected_language)
    }).collect();
    let view_state = cx.try_global::<commands::ViewMenuState>();
    #[cfg_attr(any(target_os = "ios", target_os = "android"), allow(unused_variables))]
    let (fonts_enabled, multi_monitor_enabled) = view_menu_availability(view_state);
    let sessions_panel_item = || MenuItem::checked_action(
        label("Sessions Panel"), commands::ShellCommand(Action::AllSessions),
        view_state.is_some_and(|state| state.sessions_open),
    );
    let connected = view_state.is_none_or(|state| state.connected);
    let next_session = view_state.is_some_and(|state| state.next_session);
    let previous_session = view_state.is_some_and(|state| state.previous_session);
    let last_session = view_state.is_some_and(|state| state.last_session);
    #[cfg(target_os = "macos")]
    let app_name = about::application_name();
    let mut menus = vec![
        Menu {
            name: "Graffitty".into(),
            disabled: false,
            items: vec![
                #[cfg(target_os = "macos")]
                MenuItem::action(label("About %@").replace("%@", &app_name), about::About),
                #[cfg(target_os = "macos")]
                MenuItem::separator(),
                #[cfg(target_os = "macos")]
                MenuItem::os_submenu(label("Services"), gpui::SystemMenuType::Services),
                #[cfg(target_os = "macos")]
                MenuItem::separator(),
                #[cfg(target_os = "macos")]
                MenuItem::os_action(label("Hide %@").replace("%@", &app_name), about::Hide, OsAction::Hide),
                #[cfg(target_os = "macos")]
                MenuItem::os_action(label("Hide Others"), about::HideOthers, OsAction::HideOthers),
                #[cfg(target_os = "macos")]
                MenuItem::os_action(label("Show all"), about::ShowAll, OsAction::ShowAll),
                #[cfg(target_os = "macos")]
                MenuItem::separator(),
                #[cfg(target_os = "macos")]
                MenuItem::os_action(label("Quit %@").replace("%@", &app_name), about::Quit, OsAction::Quit),
            ],
        },
        Menu {
            name: label("Shell").into(),
            disabled: false,
            items: vec![
                shell_command("New Tab", Action::NewTab),
                shell_command("New Chromium", Action::NewChromium),
                shell_command("New Pane Right", Action::NewPaneRight),
                shell_command("New Pane Left", Action::NewPaneLeft),
                shell_command("New Pane Below", Action::NewPaneBelow),
                shell_command("New Pane Above", Action::NewPaneAbove),
                MenuItem::action(label("Rename Pane…"), rename::RenamePane),
                shell_command("Close Pane", Action::ClosePane),
                // Touch controls: one window per server.
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                shell_command("New Window", Action::NewWindow),
                MenuItem::action(label("Session Defaults…"), rename::SessionDefaults),
            ],
        },
        Menu {
            name: label("Edit").into(),
            disabled: false,
            items: vec![
                shell_command("Copy", Action::Copy),
                shell_command("Paste", Action::Paste),
                shell_command("Find…", Action::Find),
                shell_command("Copy Mode", Action::CopyMode),
                MenuItem::action(label("Input Settings…"), rename::InputSettings),
                MenuItem::action(label("Selection Preferences…"), rename::SelectionPreferences),
                MenuItem::action(label("Terminal Bell…"), rename::TerminalBell),
                MenuItem::action(label("Client-side Dictation…"), dictation::ClientDictation),
            ],
        },
        Menu {
            name: label("View").into(),
            disabled: false,
            items: vec![
                MenuItem::action(label("Overview"), commands::ShellCommand(Action::Overview)),
                shell_command("Show All Tabs", Action::ShowAllTabs),
                // Plain separator on desktop/macOS; touch `⋯` menu renders this as the localized `Panels` heading.
                MenuItem::separator(),
                MenuItem::checked_action(label("Agents Panel"), commands::ShellCommand(Action::Agents),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.agents_open)),
                sessions_panel_item(),
                MenuItem::checked_action(label("Pane Status Panel"), commands::ShellCommand(Action::PaneStatus),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.pane_status_open)),
                MenuItem::checked_action(label("Resource Monitor Panel"), commands::ShellCommand(Action::ResourceMonitor),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.resource_monitor_open)),
                MenuItem::checked_action(label("Messages Panel"), commands::ShellCommand(Action::Messages),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.messages_open)),
                MenuItem::checked_action(label("Notifications Panel"), commands::ShellCommand(Action::Notifications),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.notifications_open)),
                MenuItem::checked_action(label("Status Line"), commands::ShellCommand(Action::StatusLine),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.status_line)),
                MenuItem::separator(),
                MenuItem::action(label("Fit to Pane"), commands::ShellCommand(Action::FitToPane)),
                MenuItem::action(label("Fit to Main View"), commands::ShellCommand(Action::FitToMainView)),
                MenuItem::action(label("Balance tile sizes"), commands::ShellCommand(Action::BalanceTileSizes)),
                MenuItem::action(label("Fit to All Panes"), commands::ShellCommand(Action::FitToAllPanes)),
                MenuItem::checked_action(label("Toggle Side Panels"), commands::ShellCommand(Action::ToggleSidePanels),
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.side_panels_visible)),
                MenuItem::checked_action(label("Agent sounds"), agent_sounds::ToggleAgentSounds,
                    cx.global::<agent_sounds::Sounds>().enabled),
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                MenuItem::action(label("Multi-Monitor"), monitor_windows::MultiMonitor)
                    .disabled(!multi_monitor_enabled),
                MenuItem::action(label("Effects…"), rename::Effects),
                MenuItem::action(label("Appearance…"), rename::Appearance),
                MenuItem::action(label("Fonts…"), rename::Fonts).disabled(!fonts_enabled),
                MenuItem::checked_action(label("Floating Pane Physics"), commands::FloatingPanePhysics,
                    cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.physics)),
                MenuItem::submenu(Menu {
                    name: label("Main View Size").into(),
                    disabled: false,
                    items: [
                        ("Fit to This Window", Action::MainViewSizeFitToThisWindow, false),
                        ("Follow Server", Action::MainViewSizeFollowServer, true),
                    ].into_iter().map(|(title, action, follow)| {
                        MenuItem::checked_action(label(title), commands::ShellCommand(action),
                            cx.has_global::<framing::FollowServer>() == follow)
                    }).collect(),
                }),
                MenuItem::submenu(Menu {
                    name: label("World").into(),
                    disabled: false,
                    items: world_items(framing::World::choices(), cx.try_global::<commands::ViewMenuState>()
                        .map_or(framing::World::default(), |s| s.world)),
                }),
                MenuItem::submenu(Menu {
                    name: label("Cursor Trail").into(),
                    disabled: false,
                    items: effects::CursorTrailMode::MENU.into_iter().map(|(title, mode)| {
                        let checked = cx.try_global::<commands::ViewMenuState>()
                            .map_or(title == "Lightning", |state| state.cursor_trail == mode);
                        MenuItem::checked_action(label(title), mode, checked)
                    }).collect(),
                }),
                MenuItem::submenu(Menu {
                    name: label("Tab Transition").into(),
                    disabled: false,
                    items: [
                        ("None", Action::TabTransitionNone, tab_transition::Mode::None),
                        ("Push/Pull", Action::TabTransitionPushPull, tab_transition::Mode::PushPull),
                    ].into_iter().map(|(title, action, mode)| {
                        let current = cx.try_global::<commands::ViewMenuState>()
                            .map_or(tab_transition::Mode::PushPull, |state| state.tab_effect);
                        MenuItem::checked_action(label(title), commands::ShellCommand(action), current == mode)
                    }).collect(),
                }),
                MenuItem::submenu(Menu {
                    name: label("Session Transition").into(),
                    disabled: false,
                    items: session_transition::Mode::COMMANDS.into_iter().map(|(action, mode, title)| {
                        let checked = cx.try_global::<commands::ViewMenuState>()
                            .is_some_and(|state| state.session_effect == mode);
                        MenuItem::checked_action(label(title), commands::ShellCommand(action), checked)
                    }).collect(),
                }),
                MenuItem::submenu(Menu {
                    name: label("Effects Profile").into(),
                    disabled: false,
                    items: {
                        let state = cx.try_global::<commands::ViewMenuState>();
                        let selected = state.map_or("world", |s| s.effects_profile.as_str());
                        let names = graffitty_client_config::config::BUILTIN_EFFECT_PROFILES.into_iter()
                            .zip(["World Default", "Off", "Mild", "Exaggerated"])
                            .map(|(name, title)| (name, label(title)))
                            .chain(state.into_iter().flat_map(|s| s.custom_profiles.iter())
                                .map(|name| (name.as_str(), name.clone())));
                        names.map(|(name, title)| MenuItem::checked_action(title,
                            effects::SetEffectsProfile(name.to_owned()), name == selected)).collect()
                    },
                }),
                MenuItem::submenu(Menu {
                    name: label("Navigation").into(),
                    disabled: false,
                    items: commands::NAVIGATION_MODES.into_iter().map(|(mode, title)| {
                        MenuItem::checked_action(label(title), commands::NavigationMode(mode),
                            cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.navigation == mode))
                    }).collect(),
                }),
                MenuItem::submenu(Menu { name: label("Language").into(), disabled: false, items: languages }),
            ],
        },
        Menu {
            name: label("Sessions").into(),
            disabled: false,
            items: vec![
                shell_command("New Session", Action::NewSession).disabled(!connected),
                MenuItem::action(label("Rename Session…"), commands::ShellCommand(Action::RenameSession)).disabled(!connected),
                MenuItem::action(label("Next Session"), commands::StepSession(Action::NextSession)).disabled(!next_session),
                MenuItem::action(label("Previous Session"), commands::StepSession(Action::PreviousSession)).disabled(!previous_session),
                MenuItem::action(label("Last Session"), commands::LastSession).disabled(!last_session),
                MenuItem::submenu(Menu {
                    name: label("Switch Session").into(),
                    disabled: false,
                    items: cx.try_global::<commands::ViewMenuState>().into_iter().flat_map(|state| {
                        state.session_rows.iter().map(|(id, name)| {
                            let title = if name.is_empty() { id.clone() } else { format!("{name}  {id}") };
                            MenuItem::checked_action(title, commands::SelectSession(id.clone()), id == &state.active_session)
                                .disabled(!connected)
                        })
                    }).collect(),
                }),
                MenuItem::separator(),
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                MenuItem::action(label("Remote Access Settings…"), commands::ShellCommand(Action::RemoteAccessSettings)),
                MenuItem::action(label("Servers…"), servers::ShowServers),
                // LiveSessionMenu's remote group: after Servers….
                MenuItem::action(label("Return to This Computer"), commands::ReturnToThisComputer),
                MenuItem::separator(),
                sessions_panel_item(),
                MenuItem::separator(),
                MenuItem::action(label(SAVE), Save),
                native::submenu("manual", MANUAL, &label, cx),
                native::submenu("auto", AUTO, &label, cx),
            ],
        },
        // Phones, Linux and Windows draw it in the `⋯` main menu (`main_menu`).
        Menu {
            name: label("Help").into(),
            disabled: false,
            items: vec![MenuItem::action(label("Info"), commands::ShellCommand(Action::Info))],
        },
        #[cfg(target_os = "macos")]
        Menu {
            name: label("Window").into(),
            disabled: false,
            items: vec![
                MenuItem::os_action(label("Minimize"), commands::Minimize, OsAction::Minimize),
                MenuItem::os_action(label("Zoom"), commands::Zoom, OsAction::Zoom),
                MenuItem::separator(),
                MenuItem::os_action(
                    label("Bring All to Front"),
                    commands::BringAllToFront,
                    OsAction::BringAllToFront,
                ),
            ],
        },
    ];
    // Only a swapped-in remote window can return (LiveSessionMenu.entries).
    if !cx.try_global::<commands::ViewMenuState>().is_some_and(|state| state.return_home) {
        for menu in &mut menus {
            menu.items.retain(|item| !matches!(item, MenuItem::Action { action, .. } if action.partial_eq(&commands::ReturnToThisComputer)));
        }
    }
    // TerminalHost: with touch controls, View offers Terminal Touch Scrolling
    // after Agent sounds.
    if touch::touch_controls()
        && let Some(view) = menus.iter_mut().find(|menu| menu.name == label("View"))
    {
        let fingers = cx.try_global::<commands::ViewMenuState>().map_or(1, |state| state.scroll_fingers);
        let at = view.items.iter().position(|item| matches!(item, MenuItem::Action { name, .. } if *name == label("Agent sounds")))
            .map_or(view.items.len(), |index| index + 1);
        view.items.insert(at, MenuItem::submenu(Menu {
            name: label("Terminal Touch Scrolling").into(),
            disabled: false,
            items: [("One Finger", 1), ("Three Fingers", 3)].into_iter().map(|(title, count)| {
                MenuItem::checked_action(label(title), direct_touch::TerminalTouchScrolling(count), fingers == count)
            }).collect(),
        }));
    }
    configured::merge(&mut menus, label, cx);
    // Keep the shortcut below user-configured worlds as well.
    if let Some(view) = menus.iter_mut().find(|menu| menu.name == label("View"))
        && let Some(MenuItem::Submenu(worlds)) = view.items.iter_mut()
            .find(|item| matches!(item, MenuItem::Submenu(m) if m.name == label("World")))
    {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        { worlds.name = label("Worlds").into(); }
        worlds.items.push(MenuItem::separator());
        worlds.items.push(MenuItem::action(label("Install…"), servers::InstallWorlds));
    }
    #[cfg(target_os = "macos")]
    let hints = native_menu_hints(&menus, cx.global::<commands::ShellBindings>());
    cx.set_menus(menus);
    #[cfg(target_os = "macos")]
    if let Ok(json) = std::ffi::CString::new(hints.to_string()) {
        unsafe extern "C" {
            fn graffitty_menu_hints(json: *const std::ffi::c_char);
        }
        unsafe { graffitty_menu_hints(json.as_ptr()) };
    }
}

#[cfg(target_os = "macos")]
fn native_menu_hints(menus: &[Menu], bindings: &commands::ShellBindings) -> serde_json::Value {
    let mut hints = serde_json::json!({});
    for menu in menus {
        for item in &menu.items {
            if let MenuItem::Action { name, action, .. } = item
                && let Some(command) = main_menu::bindable_menu_action(action.as_ref())
                && let Some(hint) = bindings.prefix_hint(command)
            {
                hints[menu.name.as_ref()][name.as_ref()] = hint.into();
            }
        }
    }
    hints
}

#[derive(Clone, PartialEq)]
enum Choice {
    Save,
    History(&'static str),
    /// One connected machine's history for this tag.
    Machine(&'static str, PathBuf),
    /// Restore this tag's checkpoint path on the machine with this descriptor.
    Restore(&'static str, String, PathBuf),
    /// Restore it although its sessions are still open.
    RestoreAgain(&'static str, String, PathBuf),
    /// Show this session of this server (`sessions_list` group).
    Open(String, String),
    Dismiss,
    /// A disabled row.
    Inert,
}

#[derive(Clone, PartialEq)]
enum RowLabel {
    Text(&'static str),
    /// A name that is already localized, like a machine.
    Name(String),
    Record { age: String, counts: [u64; 4] },
}

impl RowLabel {
    fn translated(&self, ui: &Desktop) -> String {
        self.localized(|source| ui.label(source))
    }

    fn localized(&self, translate: impl Fn(&str) -> String) -> String {
        match self {
            Self::Text(source) => translate(source),
            Self::Name(name) => name.clone(),
            Self::Record { age, counts } => {
                let mut label = translate("%s ago, %d sessions, %d tabs, %d panes, %d agents").replace("%s", age);
                for count in counts { label = label.replacen("%d", &count.to_string(), 1); }
                label
            }
        }
    }
}

/// One row per connected machine, like the menu bar's machine submenu.
/// A single machine opens its history directly.
fn machine_rows(tag: &'static str, machines: Vec<(String, PathBuf)>) -> Option<Vec<(RowLabel, Choice)>> {
    (machines.len() > 1).then(|| {
        machines
            .into_iter()
            .map(|(name, descriptor)| (RowLabel::Name(name), Choice::Machine(tag, descriptor)))
            .collect()
    })
}

/// Each saved checkpoint's label, path and save time, newest first.
fn history_rows(list: &Value) -> Vec<(RowLabel, String, i64)> {
    let now = chrono::Utc::now().timestamp();
    list.as_array().into_iter().flatten().filter_map(|e| {
        let path = e["path"].as_str()?;
        let seconds = (now - e["saved_at"].as_i64().unwrap_or(now)).max(0);
        let minutes = seconds / 60;
        let days = minutes / 1440;
        let age = match minutes {
            0 => "<1m".to_owned(),
            1..60 => format!("{minutes}m"),
            60..1440 => format!("{}h", minutes / 60),
            _ if days < 14 => format!("{days}d"),
            _ if days < 61 => format!("{}w", days / 7),
            _ if days < 365 => format!("{}mo", days / 30),
            _ => format!("{}y", days / 365),
        };
        let counts = ["windows", "tabs", "panes", "agents"].map(|key| e[key].as_u64().unwrap_or_default());
        let label = RowLabel::Record { age, counts };
        Some((label, path.to_owned(), now - seconds))
    }).collect()
}

pub(super) struct List {
    title: String,
    /// Checkpoints.show_result's message, under the "Checkpoints" title.
    body: Option<String>,
    rows: Vec<(RowLabel, Choice)>,
    selected: usize,
}

#[derive(Default)]
pub(super) struct State {
    pub menu: Option<List>,
    save: Option<SaveForm>,
    drag: dialog::Drag,
    window: Option<WindowHandle<dialog::CheckpointWindow>>,
    opening: bool,
    embedded: bool,
    pub(super) busy: bool,
    generation: u64,
    /// Last measured window viewport for responsive modal scaling.
    viewport: Rc<std::cell::Cell<Option<Size<Pixels>>>>,
}

/// Checkpoints._complete: a failed CLI reports stderr, or stdout when
/// stderr is empty.
fn cli_status(output: &std::process::Output) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let detail = if errors.trim().is_empty() { String::from_utf8_lossy(&output.stdout) } else { errors };
    anyhow::bail!("{}", detail.trim())
}

fn cli(descriptor: &Path, args: &[&str]) -> Result<Value> {
    let mut command = Command::new(crate::cli_binary()?);
    command.env("GRAFFITTY_SERVER_DESCRIPTOR", descriptor);
    let output = command.args(args).output()?;
    cli_status(&output)?;
    Ok(serde_json::from_slice(&output.stdout)?)
}


/// Keep every captured server session and overlay the presentation of visible windows.
pub(super) fn windowed_checkpoint(captured: &Value, shown: &[Value]) -> Result<Value> {
    let mut document = captured.clone();
    ensure!(document["windows"].as_array().is_some_and(|windows| !windows.is_empty()), "No terminal layout to save");
    graffitty_workspace_core::checkpoint::apply_presentations(&mut document, shown);
    Ok(document)
}

/// The World menu: one row per world, and a submenu for multiple presets
/// (World > Bistro > Night).
fn world_items(choices: impl Iterator<Item = framing::WorldChoice>, current: framing::World) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let mut open: Option<(framing::World, Menu)> = None;
    for framing::WorldChoice { name, world, group } in choices {
        let item = MenuItem::checked_action(name, world, current == world);
        let Some(group) = group else {
            items.extend(open.take().map(|(_, menu)| MenuItem::submenu(menu)));
            items.push(item);
            continue;
        };
        match &mut open {
            Some((base, menu)) if *base == world.base() => menu.items.push(item),
            _ => {
                items.extend(open.take().map(|(_, menu)| MenuItem::submenu(menu)));
                open = Some((world.base(), Menu { name: group, disabled: false, items: vec![item] }));
            }
        }
    }
    items.extend(open.map(|(_, menu)| MenuItem::submenu(menu)));
    items
}

/// A saved world overrides the power profile for this window only.
fn present_saved_world(settings: &mut graffitty_client_config::config::Settings, document: &Value) {
    let Some(world) = saved_world(document) else { return };
    settings.world.get_or_insert_default().path = Some(world.selection_path());
    if let Some(power) = settings.power.as_mut() {
        power.enabled = Some(false);
    }
}

/// The installed world the first saved window names. Only this machine's
/// history (`keep_ids`) may choose a configured folder world, whose
/// `init.lua` runs on selection. An imported file is data: it chooses Flat or
/// an installed catalog world, which never runs archive Lua.
fn saved_world(document: &Value) -> Option<framing::World> {
    let plugin = document["windows"].get(0)?["plugin"].as_str().filter(|plugin| !plugin.is_empty())?;
    let world = framing::World::from_path(plugin)?;
    allowed_world(world, document["keep_ids"] == true).then_some(world)
}

fn allowed_world(world: framing::World, trusted: bool) -> bool {
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    // A preset of a personal world runs that world's Lua too.
    if matches!(world.base(), framing::World::Custom(_)) {
        return trusted;
    }
    let _ = (world, trusted);
    true
}

// With no selection during a window transfer, keep the server’s active tab.
fn presentation(mut fields: Value, active: Option<u64>) -> Value {
    if let Some(tab) = active {
        fields["active"] = json!(tab);
    }
    fields
}

/// Checkpoints.shown_plugin: a world name the server keeps. Any other is
/// left out, so the session keeps its saved world and the save still runs.
fn with_world(mut fields: Value, plugin: &str) -> Value {
    if !plugin.is_empty() && graffitty_workspace_core::checkpoint::shown_plugin(plugin) {
        fields["plugin"] = json!(plugin);
    }
    fields
}

/// The first windows `checkpoint_save` accepts; later ones keep the server's
/// presentation, and their sessions are still saved.
fn first_shown(windows: impl IntoIterator<Item = Value>) -> Vec<Value> {
    windows.into_iter().take(graffitty_workspace_core::checkpoint::MAX_SHOWN_WINDOWS).collect()
}

/// Every open window of the server at `descriptor`, oldest first, then the
/// desktops kept behind another server, for
/// [`windowed_checkpoint`] and the server's `checkpoint_save`.
pub(super) fn shown_windows(descriptor: &Path, cx: &mut App) -> Vec<Value> {
    let mut handles: Vec<_> = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).collect();
    handles.sort_by_key(|h| h.window_id().as_u64());
    let mut shown: Vec<_> = handles.into_iter()
        .filter_map(|h| h.update(cx, |ui, win, cx| (ui.connection.descriptor == descriptor).then(|| ui.checkpoint_window(win, cx)).flatten()).ok().flatten())
        .collect();
    for desktop in crate::background_servers::entities(cx) {
        let Some(window) = desktop.try_read(cx).filter(|ui| ui.connection.descriptor == descriptor).map(|ui| ui.host_window) else { continue };
        shown.extend(window.update(cx, |_, win, cx| desktop.read(cx).checkpoint_window(win, cx)).ok().flatten());
    }
    first_shown(shown)
}

struct RestoreChallenge {
    pending: graffitty_client_core::transport::PendingCode,
    reply: async_channel::Sender<graffitty_client_core::transport::ClientTransport>,
    /// The code dialog's Cancel sends here before it drops `reply`.
    cancel: async_channel::Sender<()>,
}

/// The user cancelled the Telegram code before the restore sent any session
/// request, so the server holds nothing of it. Not a failure to report.
#[derive(Debug)]
struct RestoreCancelled;

impl std::fmt::Display for RestoreCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Restore verification cancelled")
    }
}

impl std::error::Error for RestoreCancelled {}

fn is_cancelled(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<RestoreCancelled>())
}

/// The code dialog's answer: the verified link, the user's Cancel, or a
/// dialog that ended otherwise (a refused code, a closed window).
fn verified_link<T>(verified: &async_channel::Receiver<T>, cancelled: &async_channel::Receiver<()>) -> Result<T> {
    match verified.recv_blocking() {
        Ok(link) => Ok(link),
        Err(_) if cancelled.try_recv().is_ok() => Err(RestoreCancelled.into()),
        Err(_) => Err(anyhow::anyhow!("Restore verification failed")),
    }
}

/// A palette row restores on the server of the window it was typed in,
/// and only while that window is connected to the server that listed it.
/// Otherwise a stale row would reach This Computer (always listed on
/// desktop) or another window of the same server.
fn palette_record(tag: &'static str, path: String, listed_on: Option<&Path>, window_server: &Path, lost: bool) -> Option<RestoreRecord> {
    if lost || listed_on.is_some_and(|listed| listed != window_server) {
        return None;
    }
    Some(RestoreRecord { tag, path, descriptor: window_server.to_path_buf() })
}

/// After a failed restore: whether its server still counts as connected.
/// The window that ran it lost that server: not connected, even though
/// desktop always lists This Computer.
fn still_connected(lost_here: bool, here: &Path, server: &Path, listed: bool) -> bool {
    listed && !(lost_here && here == server)
}

/// UI-21 step 5: a restore whose server went away reports the disconnection,
/// not a generic failure. `connected`: the machine is still listed after the
/// attempt. Either the server is gone now, or the attempt ended on its closed
/// connection (`Machine::request`, the host window).
fn restore_failure(error: &anyhow::Error, connected: bool) -> &'static str {
    const CLOSED: &str = "Session connection closed";
    if !connected || error.chain().any(|cause| cause.to_string() == CLOSED) {
        CLOSED
    } else if outdated_server(error) {
        OUTDATED_SERVER
    } else {
        "Checkpoint restore failed"
    }
}

const OUTDATED_SERVER: &str = "Update Graffitty on this server to use its checkpoints.";

/// Servers before 0.0.16 take a checkpoint request for one about a pane.
fn outdated_server(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.to_string() == "Session is not in this workspace")
}

/// The first open session that a restore of the checkpoint at `path` made.
fn restored_from(sessions: &Value, path: &str) -> Option<String> {
    let name = Path::new(path).file_name()?.to_str()?;
    sessions.as_array()?.iter()
        .filter(|session| session["origin"]["checkpoint"] == name)
        .min_by_key(|session| session["origin"]["window"].as_u64())
        .and_then(|session| session["id"].as_str().map(str::to_owned))
}

/// The importer's receipt. A cancel counts as one only if no session request
/// was sent yet; after one, it is a partial restore and reports its error.
fn restore_outcome(receipt: Value, cancelled_before_import: bool) -> Result<Value> {
    if receipt["ok"] == true {
        return Ok(receipt);
    }
    if cancelled_before_import {
        return Err(RestoreCancelled.into());
    }
    anyhow::bail!("{}", receipt["error"].as_str().unwrap_or("Checkpoint import failed"))
}

/// Importer owner for a remote server: authenticates over the network transport
/// and uses `session_new` / `session_switch` on that connection.
struct RemoteOwner {
    /// The saved server URL: the connection's state and the Telegram prompt.
    url: String,
    /// Where to sign in: `url`, or an SSH server's live tunnel.
    endpoint: String,
    password: String,
    stream: graffitty_client_core::transport::StreamQuality,
    challenges: async_channel::Sender<RestoreChallenge>,
    /// A verified link whose session request failed (for example the
    /// missing-directory retry). The next attach reuses it rather than asking
    /// for another Telegram code.
    spare: Option<RemoteLink>,
    /// A session request went out: the server may hold part of the restore.
    requested: bool,
    /// The user cancelled a code before any session request.
    cancelled_before_import: bool,
}

/// Select a session on a verified connection: `spare` if one is left, else a
/// new `sign_in`. A failed selection keeps the connection for the next attach.
/// A failed or cancelled sign-in leaves nothing to resume.
fn select_signed_in<C, T>(
    spare: &mut Option<C>,
    sign_in: impl FnOnce() -> Result<C>,
    select: impl FnOnce(&mut C) -> Result<T>,
) -> Result<(C, T)> {
    let mut connection = match spare.take() {
        Some(connection) => connection,
        None => sign_in()?,
    };
    match select(&mut connection) {
        Ok(selected) => Ok((connection, selected)),
        Err(error) => {
            *spare = Some(connection);
            Err(error)
        }
    }
}

/// [`select_signed_in`] that notes whether a session request went out, and
/// whether the user cancelled a code before any did.
fn attach_noting<C, T>(
    spare: &mut Option<C>,
    requested: &mut bool,
    cancelled_before_import: &mut bool,
    sign_in: impl FnOnce() -> Result<C>,
    select: impl FnOnce(&mut C) -> Result<T>,
) -> Result<(C, T)> {
    let attached = select_signed_in(spare, sign_in, |connection| {
        *requested = true;
        select(connection)
    });
    if let Err(error) = &attached {
        *cancelled_before_import |= !*requested && is_cancelled(error);
    }
    attached
}

struct RemoteLink {
    connection: Connection,
    panes: Vec<(u64, u64)>,
    revision: u64,
    workspace: String,
}

impl RemoteLink {
    fn absorb(&mut self, event: &graffitty_client_core::client::Event) {
        use graffitty_client_core::client::Event;
        match event {
            Event::Ready(ready) => {
                if let Some(ws) = ready["workspace"].as_str() {
                    self.workspace = ws.to_owned();
                }
            }
            Event::Topology(topology) => {
                self.panes = topology["panes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| Some((p["id"].as_u64()?, p["tab"].as_u64()?)))
                    .collect();
                if let Some(revision) = topology["workspace_revision"].as_u64() {
                    self.revision = revision;
                }
                if let Some(workspace) = topology["workspace"].as_str() {
                    self.workspace = workspace.to_owned();
                }
            }
            _ => {}
        }
    }

    fn request(&mut self, request: Value) -> Result<Value> {
        let mut events = Vec::new();
        let reply = self.connection.client.request(
            request,
            std::time::Duration::from_secs(10),
            |event| events.push(event),
        );
        for event in &events {
            self.absorb(event);
        }
        let reply = reply?;
        if let Some(revision) = reply["workspace_state"]["revision"].as_u64() {
            self.revision = revision;
        }
        Ok(reply)
    }
}

impl importer::Link for RemoteLink {
    fn action(&mut self, request: Value) -> Result<Value> {
        self.request(request)
    }

    fn rpc(&mut self, pane: u64, method: &str, params: Value) -> Result<Value> {
        let reply = self.request(json!({
            "type": "rpc",
            "session": pane,
            "method": method,
            "params": params,
        }))?;
        Ok(reply["result"].clone())
    }

    fn tab_of(&self, pane: u64) -> Option<u64> {
        self.panes.iter().find(|(id, _)| *id == pane).map(|(_, tab)| *tab)
    }

    fn panes(&self) -> Vec<u64> {
        self.panes.iter().map(|(id, _)| *id).collect()
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn workspace(&self) -> String {
        self.workspace.clone()
    }
}

impl importer::Owner for RemoteOwner {
    type Link = RemoteLink;

    fn attach(
        &mut self,
        workspace: &str,
        mut capabilities: serde_json::Map<String, Value>,
    ) -> Result<RemoteLink> {
        let (url, endpoint, password, stream, challenges) =
            (&self.url, &self.endpoint, &self.password, self.stream, &self.challenges);
        let sign_in = || -> Result<RemoteLink> {
            let transport = match servers::sign_in_streaming(endpoint, password, stream)? {
                graffitty_client_core::transport::Authentication::Connected(transport) => transport,
                graffitty_client_core::transport::Authentication::CodeRequired(pending) => {
                    // Only the importer worker waits. Cancel also sends on `cancel`;
                    // a refused code or a closed dialog only drops the reply.
                    let (reply, verified) = async_channel::bounded(1);
                    let (cancel, cancelled) = async_channel::bounded(1);
                    challenges.send_blocking(RestoreChallenge { pending, reply, cancel })
                        .map_err(|_| anyhow::anyhow!("Restore window closed"))?;
                    verified_link(&verified, &cancelled)?
                }
            };
            Ok(RemoteLink {
                connection: crate::commands::remote_connection(transport, url)?,
                panes: Vec::new(),
                revision: 0,
                workspace: String::new(),
            })
        };
        let select = |link: &mut RemoteLink| -> Result<()> {
            if capabilities.get("require_workspace") == Some(&json!(true)) {
                link.request(json!({"type": "session_switch", "name": workspace}))?;
                link.workspace = workspace.to_owned();
            } else {
                capabilities.insert("type".into(), json!("session_new"));
                let created = link.request(Value::Object(capabilities))?;
                if let Some(id) = created["id"].as_str() {
                    link.workspace = id.to_owned();
                }
            }
            Ok(())
        };
        let (mut link, ()) = attach_noting(
            &mut self.spare,
            &mut self.requested,
            &mut self.cancelled_before_import,
            sign_in,
            select,
        )?;
        link.request(json!({"type": "sync"}))?;
        Ok(link)
    }
}

fn restore_remote(
    target: servers::RestoreTarget,
    challenges: async_channel::Sender<RestoreChallenge>,
    document: Value,
) -> Result<Value> {
    let servers::RestoreTarget { profile, endpoint, password } = target;
    let pw = match password {
        Some(pw) => pw,
        None => crate::vault::entry(&endpoint)
            .and_then(|e| e.get_password())
            .unwrap_or_default(),
    };
    let stream = servers::saved_stream(&profile);
    let mut owner = RemoteOwner {
        url: profile,
        endpoint,
        password: pw,
        stream,
        challenges,
        spare: None,
        requested: false,
        cancelled_before_import: false,
    };
    let receipt = importer::restore(&mut owner, &document);
    restore_outcome(receipt, owner.cancelled_before_import)
}

/// The first saved window's camera per tab, keyed by the restored tab ID
/// (Checkpoints._present_window). The server keeps no navigation: it
/// belongs to the window that shows the session.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SavedNavigation(Vec<(u64, Value)>);

/// The CLI can remove its prepared file as soon as the receipt appears.
/// Read it once and carry the presentation to the UI thread.
pub(crate) struct LocalWindow {
    pub connection: Connection,
    restored: Option<(Value, SavedNavigation)>,
    backdrop: backdrop::Backdrop,
}

impl LocalWindow {
    pub(crate) fn connect(
        descriptor: Option<&Path>,
        launch: &Launch,
        mut options: AttachOptions,
        prepared: Option<&Path>,
    ) -> Result<Self> {
        let document = prepared.map(|path| -> Result<Value> {
            Ok(serde_json::from_slice(&std::fs::read(path)?)?)
        }).transpose()?;
        let mut restored = None;
        let attach = |path: &Path| {
            if let Some(document) = document {
                let receipt = importer::import_document(path, &document, descriptor.map(|_| launch))?;
                let session = receipt["sessions"][0].as_str().filter(|name| !name.is_empty())
                    .context("Missing restored session")?;
                options.workspace = session.to_owned();
                options.capabilities.remove("workspace_fallback");
                options.capabilities.remove("new_session");
                options.capabilities.insert("require_workspace".into(), json!(true));
                let navigation = saved_navigation(&document, &receipt);
                restored = Some((document, navigation));
            }
            if descriptor.is_some() && restored.is_none() {
                Connection::connect_or_start(path, launch, &options)
            } else {
                Connection::attach(path, &options)
            }
        };
        let connection = match descriptor {
            Some(path) => attach(path)?,
            None => Connection::isolated_with(launch, attach)?,
        };
        Ok(Self { connection, restored, backdrop: backdrop::Backdrop::default() })
    }

    /// Applies this launch's own CLI backdrop overrides to this window only.
    pub(crate) fn with_backdrop(mut self, backdrop: backdrop::Backdrop) -> Self {
        self.backdrop = backdrop;
        self
    }

    pub(crate) fn open(self, mut settings: graffitty_client_config::config::Resolved,
        main: bool, cx: &mut App) -> Result<WindowHandle<Desktop>> {
        let Some((document, navigation)) = self.restored else {
            return open_desktop_with_backdrop(self.connection, settings, self.backdrop, None, None, main, cx);
        };
        present_saved_world(&mut settings.settings, &document);
        let handle = open_restored_desktop_with_backdrop(self.connection, settings, self.backdrop, &document["windows"][0], main, cx)?;
        handle.update(cx, |ui, _, cx| {
            ui.adopt_checkpoint_navigation(&navigation);
            cx.notify();
        })?;
        Ok(handle)
    }
}

/// Each tab of `windows[0]` with a `navigation` object, at the tab the
/// receipt restored it as. A tab the receipt does not map is skipped.
fn saved_navigation(document: &Value, receipt: &Value) -> SavedNavigation {
    let id = |value: &Value| value.as_u64().or_else(|| value.as_str()?.parse().ok());
    let tabs = document["windows"][0]["tabs"].as_array().into_iter().flatten();
    SavedNavigation(tabs.filter_map(|tab| {
        let navigation = tab.get("navigation").filter(|n| n.is_object())?;
        let saved = id(&tab["id"])?;
        let restored = id(&receipt["tabs"][saved.to_string()])?;
        Some((restored, navigation.clone()))
    }).collect())
}

/// Drops stale display placement before a restored checkpoint window adopts its
/// initial topology, and returns the server's restored active tab if topology
/// already arrived and selected another tab.
fn restore_checkpoint_active_tab<T>(
    restore_placement: &mut Option<T>,
    topology_ready: bool,
    current_tab: Option<u64>,
    server_active: Option<u64>,
) -> Option<u64> {
    *restore_placement = None;
    if topology_ready && current_tab != server_active {
        server_active
    } else {
        None
    }
}

impl Desktop {
    /// Shows a restored checkpoint's saved camera on each of its tabs
    /// from the receipt, clearing any stale display placement so the
    /// checkpoint's restored active tab is preserved. Call on the new window
    /// right after it opens, before its first frame.
    pub(crate) fn adopt_checkpoint_navigation(&mut self, navigation: &SavedNavigation) {
        let reselect = restore_checkpoint_active_tab(
            &mut self.restore_placement,
            self.workspace_topology_ready,
            self.tab,
            self.state.active,
        );
        for (tab, view) in &navigation.0 {
            self.adopt_navigation(*tab, view);
        }
        if let Some(active) = reselect {
            self.tab = None;
            self.pane = None;
            self.last_pane_by_tab.clear();
            self.reveal_tab = None;
            let _ = self.select(Some(active));
        }
    }

    fn checkpoint_list(
        &mut self,
        title: &str,
        rows: Vec<(RowLabel, Choice)>,
        cx: &mut Context<Self>,
    ) {
        self.checkpoints.save = None;
        self.checkpoints.drag = Default::default();
        self.checkpoints.generation += 1;
        self.checkpoints.menu = Some(List {
            title: title.to_owned(),
            body: None,
            rows,
            selected: 0,
        });
        cx.notify();
    }

    pub(super) fn checkpoint_menu(&mut self, cx: &mut Context<Self>) {
        let rows = [
            (SAVE, Choice::Save),
            (MANUAL, Choice::History("manual")),
            (AUTO, Choice::History("auto")),
        ]
        .into_iter()
        .map(|(label, c)| (RowLabel::Text(label), c))
        .collect();
        self.checkpoint_list("Sessions", rows, cx);
    }

    /// Checkpoints.show_result: an AcceptDialog titled "Checkpoints".
    fn checkpoint_message(&mut self, message: &str, cx: &mut Context<Self>) {
        self.checkpoint_list("Checkpoints", vec![(RowLabel::Text("OK"), Choice::Dismiss)], cx);
        if let Some(menu) = &mut self.checkpoints.menu {
            menu.body = Some(message.to_owned());
        }
    }

    /// Connected machines first (no This Computer on phones), then the chosen one's history.
    pub(super) fn checkpoint_history(&mut self, tag: &'static str, cx: &mut Context<Self>) {
        let title = if tag == "manual" { MANUAL } else { AUTO };
        let machines: Vec<_> = Machine::all(Some(self), cx)
            .into_iter()
            .map(|m| {
                let name = if m.local { self.label("This Computer") } else { m.label };
                (name, m.descriptor)
            })
            .collect();
        let descriptor = machines
            .first()
            .map(|(_, descriptor)| descriptor.clone())
            .unwrap_or_else(|| self.connection.descriptor.clone());
        match machine_rows(tag, machines) {
            Some(rows) => self.checkpoint_list(title, rows, cx),
            None => self.checkpoint_machine_history(tag, descriptor, cx),
        }
    }

    fn checkpoint_machine_history(&mut self, tag: &'static str, descriptor: PathBuf, cx: &mut Context<Self>) {
        let title = if tag == "manual" { MANUAL } else { AUTO };
        self.checkpoint_list(title, Vec::new(), cx);
        let generation = self.checkpoints.generation;
        let machine = Machine::all(Some(self), cx)
            .into_iter()
            .find(|m| m.descriptor == descriptor);
        cx.spawn(async move |ui, cx| {
            let result = match machine {
                Some(m) if m.local => {
                    let descriptor = descriptor.clone();
                    cx.background_spawn(async move {
                        cli(&descriptor, &["checkpoint", "list", "--tag", tag])
                    })
                    .await
                }
                Some(m) => m
                    .request(json!({"type":"checkpoint_info","history_only":true}), cx)
                    .await
                    .map(|info| info[tag].clone()),
                None => Err(anyhow::anyhow!("Session connection closed")),
            };
            let _ = ui.update(cx, |ui, cx| {
                if ui.checkpoints.generation != generation || ui.checkpoints.menu.is_none() {
                    return;
                }
                match result {
                    Ok(list) => {
                        let rows = history_rows(&list)
                            .into_iter()
                            .map(|(label, path, _)| (label, Choice::Restore(tag, path, descriptor.clone())))
                            .collect::<Vec<_>>();
                        if rows.is_empty() {
                            ui.checkpoint_list(
                                title,
                                vec![(RowLabel::Text("No checkpoints"), Choice::Inert)],
                                cx,
                            )
                        } else {
                            ui.checkpoint_list(title, rows, cx)
                        }
                    }
                    Err(error) => {
                        eprintln!("Checkpoint history: {error:#}");
                        ui.checkpoint_message(if outdated_server(&error) { OUTDATED_SERVER } else { "History unavailable" }, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn checkpoint_choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(choice) = self
            .checkpoints
            .menu
            .as_ref()
            .and_then(|m| m.rows.get(index))
            .map(|(_, choice)| choice.clone())
        else {
            return;
        };
        // Save and History replace the contents of the existing window.
        if matches!(choice, Choice::Dismiss | Choice::Restore(..) | Choice::RestoreAgain(..) | Choice::Open(..)) {
            self.close_checkpoints(cx);
        }
        match choice {
            Choice::Save => self.checkpoint_save(cx),
            Choice::Inert => {}
            Choice::History(tag) => self.checkpoint_history(tag, cx),
            Choice::Machine(tag, descriptor) => self.checkpoint_machine_history(tag, descriptor, cx),
            Choice::Dismiss => {}
            Choice::Restore(tag, path, descriptor) => self.restore_record(&RestoreRecord { tag, path, descriptor }, cx),
            Choice::RestoreAgain(tag, path, descriptor) => self.restore_unless_open(&RestoreRecord { tag, path, descriptor }, false, cx),
            Choice::Open(server, session) => self.open_session_here(server, session, cx),
        }
        cx.notify();
    }

    /// The palette's restore, on this window's own server as the command
    /// line (`Checkpoints.history_connection`): the one its rows came
    /// from (`native::saved_on`, `listed_on`). A lost or changed server
    /// reports the disconnection, never restoring elsewhere.
    pub(super) fn restore_checkpoint(
        &mut self,
        tag: &'static str,
        path: String,
        listed_on: Option<&Path>,
        cx: &mut Context<Self>,
    ) {
        match palette_record(tag, path, listed_on, &self.connection.descriptor, self.messages.server_lost()) {
            Some(record) => self.restore_record(&record, cx),
            None => self.checkpoint_message("Session connection closed", cx),
        }
    }

    /// Shows a session in this window, as its Sessions panel row does.
    pub(super) fn open_session_here(&mut self, server: String, session: String, cx: &mut Context<Self>) {
        let Some(window) = self.host_window.downcast::<Desktop>() else { return };
        cx.defer(move |cx| {
            let _ = window.update(cx, |ui, win, cx| {
                if let Some(result) = ui.session_action("SelectSession", &json!({"server": server, "session": session}), win, cx) {
                    ui.result(result, cx);
                }
            });
        });
    }

    /// Restores in the background and keeps what this window shows. Asks
    /// first when sessions of the same checkpoint are still open.
    pub(super) fn restore_record(&mut self, record: &RestoreRecord, cx: &mut Context<Self>) {
        self.restore_unless_open(record, true, cx);
    }

    fn restore_unless_open(&mut self, record: &RestoreRecord, ask: bool, cx: &mut Context<Self>) {
        let Some(machine) = Machine::all(Some(self), cx)
            .into_iter()
            .find(|m| m.descriptor == record.descriptor)
        else {
            return self.checkpoint_message("Session connection closed", cx);
        };
        if !try_begin() {
            return;
        }
        self.checkpoints.busy = true;
        let RestoreRecord {
            tag,
            path,
            descriptor,
        } = record.clone();
        let server = descriptor.clone();
        let group = if machine.local { Some(graffitty_client_core::sessions_list::LOCAL.to_owned()) } else {
            let owner = machine.desktop(cx);
            owner.as_ref().and_then(|owner| owner.try_read(cx)).or(Some(&*self))
                .filter(|owner| owner.connection.descriptor == descriptor)
                .map(|owner| owner.session_group().to_owned())
        };
        cx.spawn(async move |ui, cx| {
            if ask {
                let sessions = if machine.local {
                    let descriptor = descriptor.clone();
                    cx.background_spawn(async move { cli(&descriptor, &["session", "list", "--json"]).unwrap_or_default() }).await
                } else {
                    let own = ui.read_with(cx, |ui, _| (ui.connection.descriptor == descriptor).then(|| ui.sessions.clone())).ok().flatten();
                    own.or_else(|| cx.update(|cx| Some(machine.desktop(cx)?.read(cx).sessions.clone()))).unwrap_or_default()
                };
                if let (Some(group), Some(session)) = (&group, restored_from(&sessions, &path)) {
                    finish();
                    let _ = ui.update(cx, |ui, cx| {
                        ui.checkpoints.busy = false;
                        ui.checkpoint_list("Checkpoints", vec![
                            (RowLabel::Text("Open the existing session"), Choice::Open(group.clone(), session)),
                            (RowLabel::Text("Restore another copy"), Choice::RestoreAgain(tag, path, descriptor)),
                        ], cx);
                        if let Some(menu) = &mut ui.checkpoints.menu {
                            menu.body = Some("Sessions from this checkpoint are already open.".into());
                        }
                    });
                    return;
                }
            }
            let result: Result<Value> = async {
                if machine.local {
                    return cx
                        .background_spawn(async move {
                            cli(
                                &descriptor,
                                &["checkpoint", "restore", "--tag", tag, "--checkpoint", &path],
                            )
                        })
                        .await;
                }
                let handle = machine.handle.context("Session connection closed")?;
                // A closed host window is the server going away.
                let target = cx.update(|cx| {
                    let owner = machine.desktop(cx)?;
                    let owner = owner.read(cx);
                    Some(servers::restore_target(
                        owner.remote_url.as_deref(),
                        owner.remote_password.as_deref(),
                        owner.ssh_sign_in.as_ref(),
                    ))
                }).context("Session connection closed")??;
                let url = target.profile.clone();
                let mut reply = machine
                    .request(
                        json!({"type":"checkpoint_restore","tag":tag,"path":path}),
                        cx,
                    )
                    .await?;
                let document = reply["document"].take();
                ensure!(
                    document["windows"].is_array(),
                    "Missing prepared checkpoint"
                );
                let (send, challenges) = async_channel::bounded::<RestoreChallenge>(1);
                let task = cx.background_spawn(async move {
                    restore_remote(target, send, document)
                });
                // A window that closed takes the dropped reply with it: the
                // worker fails that code, and the restore stays busy until
                // the worker has finished.
                let mut closed = None;
                while let Ok(RestoreChallenge { pending, reply, cancel }) = challenges.recv().await {
                    let shown = handle.update(cx, |owner, _, cx| {
                        owner.verify_restore_link(url.clone(), pending, reply, cancel, cx)
                    });
                    match shown {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => { closed = Some(error); break; }
                        Err(error) => { closed = Some(error.context("Session connection closed")); break; }
                    }
                }
                drop(challenges);
                let outcome = task.await;
                closed.map_or(outcome, Err)
            }
            .await;
            finish();
            let _ = ui.update(cx, |ui, cx| {
                ui.checkpoints.busy = false;
                if let (Ok(receipt), Some(group)) = (&result, &group) {
                    ui.restored_notice(group, &receipt["sessions"], cx);
                }
                // The user's Cancel before anything was imported closes quietly.
                if let Err(error) = result
                    && !is_cancelled(&error)
                {
                    eprintln!("Checkpoint restore: {error:#}");
                    native::invalidate(cx);
                    let listed = Machine::all(Some(ui), cx).iter().any(|m| m.descriptor == server);
                    let connected = still_connected(ui.messages.server_lost(), &ui.connection.descriptor, &server, listed);
                    ui.checkpoint_message(restore_failure(&error, connected), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// This window's part of Checkpoints._capture_windows: its tabs, active
    /// tab, world, geometry in pixels, mode and each tab's navigation.
    fn checkpoint_window(&self, win: &Window, cx: &App) -> Option<Value> {
        if self.state.layout.tabs.is_empty() {
            return None;
        }
        let scale = win.scale_factor();
        let mut bounds = win.window_bounds().get_bounds();
        if let Some(display) = win.display(cx) {
            bounds.origin += display.desktop_bounds().origin - display.bounds().origin;
        }
        let pixels = |v: Pixels| (f32::from(v) * scale).round();
        // Window.mode: windowed 0, maximized 2, fullscreen 3.
        let mode = if win.is_fullscreen() { 3 } else if win.is_maximized() { 2 } else { 0 };
        let navigation: serde_json::Map<String, Value> = self.state.layout.tabs.keys()
            .filter_map(|&tab| Some((tab.to_string(), self.tab_navigation(win, tab)?)))
            .collect();
        Some(presentation(with_world(json!({
            "tabs": self.state.layout.tabs.keys().collect::<Vec<_>>(),
            "position": [pixels(bounds.origin.x), pixels(bounds.origin.y)],
            "scale_factor": scale,
            "size": [pixels(bounds.size.width).max(1.), pixels(bounds.size.height).max(1.)],
            "mode": mode,
            "navigation": navigation,
        }), &self.world.selection_path()), self.tab))
    }

    pub(super) fn checkpoint_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        if let Some(form)=self.checkpoints.save.as_ref(){
            match k.key.as_str(){
                "escape" | "enter" if form.expanded => {
                    if let Some(form) = self.checkpoints.save.as_mut() {
                        form.expanded = false;
                    }
                    cx.notify();
                }
                "escape"=>self.close_checkpoints(cx),
                "enter"=>self.submit_checkpoint(cx),
                "up"|"down" if !self.checkpoints.busy=>{
                    let len=form.machines.len();
                    let next=(form.selected+if k.key=="up"{len-1}else{1})%len;
                    if next!=form.selected{self.select_checkpoint_machine(next,cx);}
                }
                _=>{}
            }
            return;
        }
        let Some(menu) = &mut self.checkpoints.menu else {
            return;
        };
        match k.key.as_str() {
            "escape" => self.close_checkpoints(cx),
            "down" | "tab" if !menu.rows.is_empty() => {
                menu.selected = (menu.selected + 1) % menu.rows.len()
            }
            "up" if !menu.rows.is_empty() => {
                menu.selected = (menu.selected + menu.rows.len() - 1) % menu.rows.len()
            }
            "enter" | "space" => {
                let i = menu.selected;
                self.checkpoint_choose(i, cx);
            }
            _ => {}
        }
        cx.notify();
    }


}

#[cfg(test)]
mod tests {
    use super::windowed_checkpoint;
    use serde_json::{Value, json};

    /// A remote restore signs in once per link, and each sign-in can need a
    /// Telegram code. The importer retries the first session without a
    /// missing saved directory. That retry must reuse the verified connection
    /// rather than ask for a second code. A cancelled code leaves nothing for
    /// a later attach to resume.
    #[test]
    fn a_restore_finds_the_sessions_an_earlier_one_made() {
        let sessions = json!([
            {"id": "$1", "origin": null},
            {"id": "$5", "origin": {"checkpoint": "checkpoint-2.json", "window": 1}},
            {"id": "$4", "origin": {"checkpoint": "checkpoint-2.json", "window": 0}},
        ]);
        assert_eq!(super::restored_from(&sessions, "/a/checkpoint-2.json").as_deref(), Some("$4"));
        assert_eq!(super::restored_from(&sessions, "/a/checkpoint-1.json"), None);
        assert_eq!(super::restored_from(&Value::Null, "/a/checkpoint-2.json"), None);
    }

    #[test]
    fn an_older_servers_refusal_says_to_update_it() {
        let old = anyhow::anyhow!("Session is not in this workspace");
        assert_eq!(super::restore_failure(&old, true), super::OUTDATED_SERVER);
        assert_eq!(super::restore_failure(&old, false), "Session connection closed");
    }

    #[test]
    fn remote_restore_retries_on_its_verified_sign_in_and_never_resumes_a_cancelled_one() {
        use super::select_signed_in;
        let mut spare = None;
        let mut sign_ins = 0_u32;
        let missing = select_signed_in(
            &mut spare,
            || { sign_ins += 1; anyhow::Ok(sign_ins) },
            |_: &mut u32| -> anyhow::Result<()> { anyhow::bail!("Working directory does not exist: /gone") },
        );
        assert!(missing.unwrap_err().to_string().contains("Working directory does not exist:"));
        assert_eq!(spare, Some(1), "the verified connection is kept");
        let (link, ()) = select_signed_in(&mut spare, || { sign_ins += 1; anyhow::Ok(sign_ins) }, |_| Ok(())).unwrap();
        assert_eq!((link, sign_ins, spare), (1, 1, None), "the retry asked for no second code");

        // A dismissed code dialog fails the attach and is never selected or kept.
        let mut selected = false;
        let cancelled = select_signed_in(
            &mut spare,
            || anyhow::Result::<u32>::Err(anyhow::anyhow!("Restore verification cancelled")),
            |_| { selected = true; Ok(()) },
        );
        assert!(cancelled.is_err() && !selected && spare.is_none());
        // The next restore signs in afresh.
        let (link, ()) = select_signed_in(&mut spare, || { sign_ins += 1; anyhow::Ok(sign_ins) }, |_| Ok(())).unwrap();
        assert_eq!((link, sign_ins), (2, 2));
    }

    /// Only the dialog's Cancel is the user's cancellation. A refused code or
    /// a closed dialog drops the reply without it and stays a failure.
    #[test]
    fn only_the_code_dialogs_cancel_reads_as_a_cancelled_verification() {
        use super::{is_cancelled, verified_link};
        let (reply, verified) = async_channel::bounded::<u32>(1);
        let (cancel, cancelled) = async_channel::bounded::<()>(1);
        reply.try_send(7).unwrap();
        assert_eq!(verified_link(&verified, &cancelled).unwrap(), 7);

        // Cancel: the signal arrives before the reply is dropped.
        cancel.try_send(()).unwrap();
        drop(reply);
        assert!(is_cancelled(&verified_link(&verified, &cancelled).unwrap_err()));

        // A refused code: the reply is dropped and Cancel never sent.
        let (reply, verified) = async_channel::bounded::<u32>(1);
        let (cancel, cancelled) = async_channel::bounded::<()>(1);
        drop((reply, cancel));
        let refused = verified_link(&verified, &cancelled).unwrap_err();
        assert!(!is_cancelled(&refused), "{refused:#}");
        // A matching message alone is not a cancellation.
        assert!(!is_cancelled(&anyhow::anyhow!("Restore verification cancelled")));
        assert!(is_cancelled(&anyhow::Error::new(super::RestoreCancelled).context("Checkpoint restore")));
    }

    /// A Cancel before any session request leaves nothing on the server and
    /// closes quietly. One after the first session (a later window's code) is
    /// a partial restore: it reports the importer's error.
    #[test]
    fn a_cancel_is_quiet_only_before_the_restore_sends_a_session_request() {
        use super::{RestoreCancelled, attach_noting, is_cancelled, restore_outcome};
        let cancel = || anyhow::Result::<u32>::Err(RestoreCancelled.into());
        let (mut spare, mut requested, mut quiet) = (None, false, false);
        let mut selected = false;
        let first = attach_noting(&mut spare, &mut requested, &mut quiet, cancel, |_| { selected = true; anyhow::Ok(()) });
        assert!(first.is_err() && !selected && !requested && quiet);
        let failed = json!({"ok": false, "error": "Restore verification cancelled"});
        assert!(is_cancelled(&restore_outcome(failed, quiet).unwrap_err()));

        // The first session is created, then a later window's code is cancelled.
        let (mut spare, mut requested, mut quiet) = (None, false, false);
        attach_noting(&mut spare, &mut requested, &mut quiet, || anyhow::Ok(1_u32), |_| anyhow::Ok(())).unwrap();
        assert!(requested);
        assert!(attach_noting(&mut spare, &mut requested, &mut quiet, cancel, |_| anyhow::Ok(())).is_err());
        assert!(!quiet, "the first session is already on the server");
        let partial = restore_outcome(json!({"ok": false, "error": "could not restore a saved session"}), quiet).unwrap_err();
        assert!(!is_cancelled(&partial));
        assert_eq!(partial.to_string(), "could not restore a saved session");

        // A real failure before any request still reports its reason.
        let (mut spare, mut requested, mut quiet) = (None, false, false);
        let refused = attach_noting(&mut spare, &mut requested, &mut quiet, || anyhow::Result::<u32>::Err(anyhow::anyhow!("Wrong password")), |_| anyhow::Ok(()));
        assert!(refused.is_err() && !quiet);
        let error = restore_outcome(json!({"ok": false, "error": "Wrong password"}), quiet).unwrap_err();
        assert_eq!(error.to_string(), "Wrong password");
        assert!(restore_outcome(json!({"ok": true, "sessions": ["1"]}), false).is_ok());
    }
    use std::path::PathBuf;

    /// t72 A1: the first saved window's per-tab camera reaches the restored
    /// tabs through the receipt; other windows, tabs without navigation and
    /// unmapped tabs add nothing.
    #[test]
    fn a_restore_maps_the_first_windows_navigation_to_its_restored_tabs() {
        use super::{SavedNavigation, saved_navigation};
        let document = json!({"windows": [
            {"tabs": [
                {"id": 12, "navigation": {"zoom": 1.5}},
                {"id": 13},
                {"id": "14", "navigation": {"overview": true}},
                {"id": 15, "navigation": {"zoom": 2.0}},
                {"id": 16, "navigation": "not an object"},
            ]},
            {"tabs": [{"id": 20, "navigation": {"zoom": 3.0}}]},
        ]});
        let receipt = json!({"ok": true, "sessions": ["$1"], "tabs": {"12": 101, "13": 102, "14": 103, "16": 104, "20": 105}});
        assert_eq!(
            saved_navigation(&document, &receipt),
            SavedNavigation(vec![(101, json!({"zoom": 1.5})), (103, json!({"overview": true}))])
        );
        assert_eq!(saved_navigation(&Value::Null, &receipt), SavedNavigation::default(), "no document");
        assert_eq!(saved_navigation(&document, &json!({"ok": true})), SavedNavigation::default(), "no tab map");
    }

    /// UI-21 step 5: the remote machine disconnects while its restore runs
    /// (or between the pick and the request). The dialog names the
    /// disconnection; a server that refused while connected stays a failure.
    /// UI-21: a remote window's palette restore runs on that server, never
    /// This Computer.
    #[test]
    fn a_palette_restore_targets_the_windows_own_server() {
        use super::palette_record;
        use std::path::Path;
        let remote = Path::new("/remote");
        let record = palette_record("auto", "/remote/a1.json".into(), Some(remote), remote, false).unwrap();
        assert_eq!((record.tag, record.path.as_str()), ("auto", "/remote/a1.json"));
        assert_eq!(record.descriptor, PathBuf::from("/remote"));
        assert!(palette_record("auto", "a".into(), None, remote, false).is_some(), "the newest-checkpoint row");
        // t72 r54 #1/#3: a lost window, or a row another server listed, restores nowhere.
        assert!(palette_record("auto", "a".into(), Some(remote), remote, true).is_none(), "the window lost its server");
        assert!(palette_record("auto", "a".into(), Some(Path::new("/local")), remote, false).is_none(), "listed elsewhere");
    }

    /// t72 r54 #2: a desktop window that lost This Computer still finds it
    /// listed (always on desktop), but its failed restore is a disconnection.
    #[test]
    fn a_failed_restore_on_the_windows_lost_server_is_a_disconnection() {
        use super::{restore_failure, still_connected};
        use std::path::Path;
        let (local, remote) = (Path::new("/local"), Path::new("/remote"));
        assert!(!still_connected(true, local, local, true));
        assert!(still_connected(true, local, remote, true), "another server's restore");
        assert!(still_connected(false, local, local, true));
        assert!(!still_connected(false, local, remote, false), "no longer listed");
        let failed = anyhow::anyhow!("gft checkpoint: server not running");
        assert_eq!(restore_failure(&failed, still_connected(true, local, local, true)), "Session connection closed");
    }

    #[test]
    fn a_restore_that_lost_its_server_reports_the_disconnection() {
        use super::restore_failure;
        const CLOSED: &str = "Session connection closed";
        let refused = anyhow::anyhow!("Checkpoints are busy; retry shortly");
        assert_eq!(restore_failure(&refused, true), "Checkpoint restore failed");
        assert_eq!(restore_failure(&refused, false), CLOSED, "the machine is gone now");
        // `Machine::request`'s context over a transport error, and its own check.
        let dropped = anyhow::anyhow!("channel closed").context(CLOSED);
        assert_eq!(restore_failure(&dropped, true), CLOSED);
        assert_eq!(restore_failure(&anyhow::anyhow!(CLOSED), true), CLOSED);
        // A cause that only mentions it is not the closed connection.
        let mention = anyhow::anyhow!("Session connection closed early by peer");
        assert_eq!(restore_failure(&mention, true), "Checkpoint restore failed");
        assert_ne!(graffitty_client_core::localization::text("ko", CLOSED), CLOSED, "translated");
    }

    #[test]
    fn restore_lists_each_connected_machine_and_opens_a_lone_one_directly() {
        use super::{Choice, RowLabel, machine_rows};
        let lone = vec![("Studio".to_owned(), PathBuf::from("/a"))];
        assert!(machine_rows("manual", lone).is_none());
        let rows = machine_rows("auto", vec![
            ("This Computer".to_owned(), PathBuf::from("/a")),
            ("Studio".to_owned(), PathBuf::from("/b")),
        ]).unwrap();
        let labels: Vec<_> = rows.iter().map(|(label, _)| label.localized(|s| s.to_owned())).collect();
        assert_eq!(labels, ["This Computer", "Studio"]);
        assert!(rows[1].1 == Choice::Machine("auto", PathBuf::from("/b")));
        assert!(matches!(rows[0].0, RowLabel::Name(_)));
    }

    /// The server refuses a whole `checkpoint_save` over one bad shown
    /// field, so a window leaves out a world name it would refuse, and only
    /// the first 64 windows describe their presentation.
    #[test]
    fn shown_windows_stay_inside_the_servers_limits() {
        use super::{first_shown, with_world};
        let fields = json!({"tabs": [1]});
        assert_eq!(with_world(fields.clone(), "flat-3d")["plugin"], "flat-3d");
        assert_eq!(with_world(fields.clone(), "성-harbor")["plugin"], "성-harbor");
        let longest = "x".repeat(100);
        assert_eq!(with_world(fields.clone(), &longest)["plugin"], longest.as_str());
        // A personal world's folder name is not checked when it is found.
        for refused in [
            "x".repeat(101),
            "世".repeat(34),
            "가".repeat(34),
            "moon\nbase".into(),
            "tab\tx".into(),
            "bell\x07".into(),
            "del\x7f".into(),
            "c1\u{85}".into(),
            String::new(),
        ] {
            assert_eq!(with_world(fields.clone(), &refused), fields, "kept {refused:?}");
        }
        let windows: Vec<Value> = (0..65u64).map(|tab| json!({"tabs": [tab]})).collect();
        let first = first_shown(windows.clone());
        assert_eq!(first.len(), graffitty_workspace_core::checkpoint::MAX_SHOWN_WINDOWS);
        assert_eq!(first, windows[..64], "the oldest windows are kept in order");
        assert_eq!(first_shown(windows[..3].to_vec()), windows[..3]);
    }

    #[test]
    fn unselected_window_omits_the_optional_active_tab() {
        let fields = json!({"tabs":[1,2]});
        assert_eq!(super::presentation(fields.clone(), None), fields);
        assert_eq!(super::presentation(fields, Some(2))["active"], 2);
    }

    /// A presentation updates its session while a windowless session stays in the save.
    #[test]
    fn a_checkpoint_saves_shown_windows_with_their_presentation() {
        let owner = |workspace: &str, active: u64, tabs: &[u64]| {
            let tabs: Vec<Value> = tabs.iter().map(|id| json!({"id": id})).collect();
            json!({"workspace": workspace, "active": active, "tabs": tabs, "panes": [], "position": [0, 0], "size": [800, 600], "mode": 0, "plugin": ""})
        };
        let captured = json!({"version": 1, "windows": [owner("1", 1, &[1, 2]), owner("2", 5, &[5])]});
        let navigation = json!({"2": {"overview": true, "center": [1., 2.], "zoom": 0.5, "pan_only": false}});
        let shown = [json!({"tabs": [2, 1], "active": 2, "plugin": "flat-3d", "position": [10., 20.], "size": [1600., 1000.], "mode": 2, "navigation": navigation})];
        let document = windowed_checkpoint(&captured, &shown).unwrap();
        let windows = document["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[1], captured["windows"][1]);
        let window = &windows[0];
        assert_eq!(window["workspace"], "1");
        assert_eq!(window["active"], 2);
        assert_eq!(window["plugin"], "flat-3d");
        assert_eq!(window["mode"], 2);
        assert_eq!(window["position"][1], 20.);
        assert_eq!(window["size"][0], 1600.);
        assert!(window["tabs"][0].get("navigation").is_none());
        assert_eq!(window["tabs"][1]["navigation"]["zoom"], 0.5);
        assert_eq!(windowed_checkpoint(&captured, &[]).unwrap(), captured);
    }

    #[test]
    fn windowed_checkpoint_preserves_multi_window_chromium_urls_and_profiles() {
        let profile = |index: usize| {
            std::env::temp_dir()
                .join(format!("graffitty-profile-{index}"))
                .to_string_lossy()
                .into_owned()
        };
        let chromium = |id: u64, owner: u64, index: usize| {
            json!({
                "id": id,
                "owner": owner,
                "urls": [
                    format!("http://127.0.0.1:8080/second.html?window={index}"),
                    format!("http://127.0.0.1:8080/first.html?window={index}"),
                ],
                "profile": profile(index),
                "title": format!("Browser {index}"),
            })
        };
        let tab = |id: u64, terminal: &str, browser: &str| {
            json!({
                "id": id,
                "focused": browser,
                "tree": {
                    "windows": [
                        {"pane": terminal, "shown": true, "rect": {"rect2": [0.0, 0.0, 400.0, 600.0]}},
                        {"pane": browser, "shown": true, "rect": {"rect2": [400.0, 0.0, 400.0, 600.0]}},
                    ],
                    "tiling": true,
                    "tiles": {},
                },
            })
        };
        let captured = json!({
            "version": 1,
            "windows": [
                {
                    "workspace": "w0",
                    "active": 1,
                    "tabs": [tab(1, "t10", "c1")],
                    "panes": [{"id": 10, "cwd": "/work/w0"}],
                    "chromiums": [chromium(graffitty_protocol::pane_id::CHROMIUM_BASE + 1, 10, 0)],
                    "position": [0, 0],
                    "size": [800, 600],
                    "mode": 0,
                    "plugin": "",
                },
                {
                    "workspace": "w1",
                    "active": 2,
                    "tabs": [tab(2, "t20", "c2")],
                    "panes": [{"id": 20, "cwd": "/work/w1"}],
                    "chromiums": [chromium(graffitty_protocol::pane_id::CHROMIUM_BASE + 2, 20, 1)],
                    "position": [0, 0],
                    "size": [800, 600],
                    "mode": 0,
                    "plugin": "",
                },
            ],
        });
        assert!(graffitty_workspace_core::checkpoint::validate(&captured).is_ok());
        assert_eq!(graffitty_workspace_core::checkpoint::summary_counts(&captured), (2, 2, 4, 0));

        let shown = [
            json!({
                "tabs": [1],
                "active": 1,
                "plugin": "flat-3d",
                "position": [20., 40.],
                "size": [1280., 800.],
                "mode": 0,
            }),
            json!({
                "tabs": [2],
                "active": 2,
                "plugin": "flat-2d",
                "position": [100., 80.],
                "size": [1440., 900.],
                "mode": 2,
            }),
        ];
        // Both shown windows receive their presentation while preserving valid v1 schema and chromiums.
        let both = windowed_checkpoint(&captured, &shown).unwrap();
        assert!(graffitty_workspace_core::checkpoint::validate(&both).is_ok());
        assert_eq!(graffitty_workspace_core::checkpoint::summary_counts(&both), (2, 2, 4, 0));
        let windows = both["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["plugin"], "flat-3d");
        assert_eq!(windows[0]["position"], json!([20., 40.]));
        assert_eq!(windows[0]["size"], json!([1280., 800.]));
        assert_eq!(windows[0]["chromiums"], captured["windows"][0]["chromiums"]);
        assert_eq!(windows[1]["plugin"], "flat-2d");
        assert_eq!(windows[1]["mode"], 2);
        assert_eq!(windows[1]["position"], json!([100., 80.]));
        assert_eq!(windows[1]["size"], json!([1440., 900.]));
        assert_eq!(windows[1]["chromiums"], captured["windows"][1]["chromiums"]);

        // A windowless session (window 1 omitted from `shown`) is retained verbatim alongside shown window 0.
        let partial = windowed_checkpoint(&captured, &shown[..1]).unwrap();
        assert!(graffitty_workspace_core::checkpoint::validate(&partial).is_ok());
        assert_eq!(graffitty_workspace_core::checkpoint::summary_counts(&partial), (2, 2, 4, 0));
        let partial_windows = partial["windows"].as_array().unwrap();
        assert_eq!(partial_windows[0]["plugin"], "flat-3d");
        assert_eq!(partial_windows[0]["chromiums"], captured["windows"][0]["chromiums"]);
        assert_eq!(partial_windows[1], captured["windows"][1]);
    }

    /// SharedWorkspace._ready: the restored window opens in its first saved
    /// window's world, ahead of the power world, from history or an import.
    #[test]
    fn a_restored_window_opens_in_its_saved_world() {
        use super::present_saved_world;
        use graffitty_client_config::config::{PowerSection, Settings};
        let document = |plugin: Value, keep_ids: bool| json!({"version": 1, "keep_ids": keep_ids,
            "windows": [{"plugin": plugin, "panes": []}, {"plugin": "flat-2d", "panes": []}]});
        for keep_ids in [true, false] {
            let mut settings = Settings { power: Some(PowerSection { enabled: Some(true), ..Default::default() }), ..Default::default() };
            present_saved_world(&mut settings, &document(json!("flat-3d"), keep_ids));
            assert_eq!(settings.world.unwrap().path.as_deref(), Some("flat-3d"), "keep_ids={keep_ids}");
            assert_eq!(settings.power.unwrap().enabled, Some(false));
        }
    }

    /// A missing, uninstalled or malformed world keeps the window's usual choice.
    #[test]
    fn a_missing_saved_world_keeps_the_usual_choice() {
        use super::present_saved_world;
        use graffitty_client_config::config::{PowerSection, Settings, WorldSection};
        let usual = || Settings {
            world: Some(WorldSection { path: Some("flat-2d".into()), ..Default::default() }),
            power: Some(PowerSection { enabled: Some(true), ..Default::default() }),
            ..Default::default()
        };
        for document in [
            json!({"keep_ids": true, "windows": [{"plugin": "no-such-world"}]}),
            json!({"keep_ids": true, "windows": [{"plugin": "/missing/folder/no-such-world"}]}),
            json!({"keep_ids": true, "windows": [{"plugin": ""}]}),
            json!({"keep_ids": true, "windows": [{"plugin": 3}]}),
            json!({"keep_ids": true, "windows": [{}]}),
            json!({"keep_ids": true, "windows": []}),
            Value::Null,
        ] {
            let mut settings = usual();
            present_saved_world(&mut settings, &document);
            assert_eq!(settings, usual(), "{document}");
        }

    }

    /// Only this machine's history may choose a configured folder world:
    /// its init.lua runs on selection. Imported files keep built-in worlds.
    #[test]
    fn imported_checkpoints_never_choose_a_folder_world() {
        use super::allowed_world;
        use crate::framing::World;
        for world in [World::Flat2D, World::Flat3D] {
            assert!(allowed_world(world, false) && allowed_world(world, true));
        }
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        {
            assert!(allowed_world(World::Bistro, false));
            // A personal landscape is a folder world like any other.
            assert!(!allowed_world(World::Custom("snowy-hill"), false));
            assert!(allowed_world(World::Custom("snowy-hill"), true));
            // A preset runs its base world's Lua.
            assert!(allowed_world(World::Preset("bistro", "night"), false));
            assert!(!allowed_world(World::Preset("snowy-hill", "dawn"), false));
            assert!(allowed_world(World::Preset("snowy-hill", "dawn"), true));
        }
    }

    /// Only worlds with multiple choices use a submenu.
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn world_presets_nest_in_one_submenu_per_world() {
        use crate::framing::{World, WorldChoice};
        use gpui::MenuItem;
        let row = |name: &str, world, group: Option<&str>| WorldChoice {
            name: name.to_owned().into(), world, group: group.map(|g| g.to_owned().into()),
        };
        let night = World::Preset("bistro", "night");
        let items = super::world_items([
            row("Flat 2D", World::Flat2D, None),
            row("Evening", World::Preset("bistro", "evening"), Some("Bistro")),
            row("Night", night, Some("Bistro")),
            row("Harbor", World::Preset("harbor", "dawn"), None),
            row("moon", World::Custom("moon"), None),
        ].into_iter(), night);
        let shape: Vec<String> = items.iter().map(|item| match item {
            MenuItem::Submenu(menu) => {
                let rows: Vec<String> = menu.items.iter().map(|item| match item {
                    MenuItem::Action { name, checked, .. } => format!("{name}{}", if *checked { "*" } else { "" }),
                    _ => "?".into(),
                }).collect();
                format!("{} > {}", menu.name, rows.join(", "))
            }
            MenuItem::Action { name, .. } => name.to_string(),
            _ => "?".into(),
        }).collect();
        assert_eq!(shape, ["Flat 2D", "Bistro > Evening, Night*", "Harbor", "moon"]);
    }

    #[test]
    fn view_menu_availability_tracks_fonts_and_multi_monitor_flags() {
        use super::view_menu_availability;
        use crate::commands::ViewMenuState;
        assert_eq!(view_menu_availability(None), (true, true));
        let state = ViewMenuState {
            session_rows: Vec::new(),
            active_session: String::new(),
            connected: true,
            next_session: false,
            previous_session: false,
            last_session: false,
            status_line: false,
            agents_open: false,
            sessions_open: false,
            side_panels_visible: true,
            pane_status_open: false,
            resource_monitor_open: false,
            messages_open: false,
            notifications_open: false,
            fonts_enabled: false,
            multi_monitor_enabled: false,
            world: crate::framing::World::default(),
            effects_profile: "world".into(),
            custom_profiles: Vec::new(),
            cursor_trail: crate::effects::CursorTrailMode(None),
            tab_effect: crate::tab_transition::Mode::None,
            session_effect: crate::session_transition::Mode::None,
            physics: false,
            navigation: "weighted".into(),
            scroll_fingers: 1,
            return_home: false,
            world_table: None,
        };
        assert_eq!(view_menu_availability(Some(&state)), (false, false));
    }

    #[test]
    fn history_rows_preserve_multi_window_counts_and_menu_labels() {
        use super::{AUTO, MANUAL, RowLabel, SAVE, SavedNavigation, history_rows, saved_navigation};
        assert_eq!(
            [SAVE, MANUAL, AUTO],
            [
                "Save checkpoint",
                "Resume manual checkpoint",
                "Resume auto checkpoint",
            ]
        );
        for source in [SAVE, MANUAL, AUTO] {
            let ko = graffitty_client_core::localization::text("ko", source);
            assert!(!ko.is_empty() && ko != source, "untranslated {source}");
        }

        let now = chrono::Utc::now().timestamp();
        let rows = history_rows(&json!([
            {"path": "/history/three.json", "saved_at": now, "windows": 3, "tabs": 4, "panes": 6, "agents": 2},
            {"saved_at": now},
            {"path": "/history/older.json", "saved_at": now - 7200, "windows": 1, "tabs": 1, "panes": 1, "agents": 0},
        ]));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1, "/history/three.json");
        assert_eq!(rows[1].1, "/history/older.json");
        assert!(matches!(
            &rows[0].0,
            RowLabel::Record { age, counts } if age == "<1m" && *counts == [3, 4, 6, 2]
        ));
        assert_eq!(
            rows[0].0.localized(|s| s.to_owned()),
            "<1m ago, 3 sessions, 4 tabs, 6 panes, 2 agents"
        );
        assert_eq!(
            rows[1].0.localized(|s| s.to_owned()),
            "2h ago, 1 sessions, 1 tabs, 1 panes, 0 agents"
        );

        let camera = json!({
            "overview": true,
            "pan_only": false,
            "center": [460.0, 340.0],
            "zoom": 0.8,
        });
        let document = json!({
            "windows": [
                {"tabs": [{"id": 1, "navigation": camera.clone()}]},
                {"tabs": [{"id": 2, "navigation": {"overview": true, "pan_only": false, "center": [10.0, 20.0], "zoom": 1.2}}]},
            ]
        });
        let receipt = json!({"ok": true, "sessions": ["$1", "$2"], "tabs": {"1": 41, "2": 42}});
        assert_eq!(
            saved_navigation(&document, &receipt),
            SavedNavigation(vec![(41, camera)])
        );
    }

    #[test]
    fn history_rows_formats_all_age_buckets_and_drops_pathless_entries() {
        use super::{RowLabel, history_rows};
        let now = chrono::Utc::now().timestamp();
        let rows = history_rows(&json!([
            {"path": "/h/future.json", "saved_at": now + 60, "windows": 1, "tabs": 1, "panes": 1},
            {"path": "/h/minute.json", "saved_at": now - 90, "windows": 1, "tabs": 2, "panes": 3},
            {"saved_at": now - 90, "windows": 1, "tabs": 1, "panes": 1},
            {"path": "/h/days.json", "saved_at": now - 3 * 86400 - 300, "windows": 1, "tabs": 1, "panes": 2, "agents": 1},
            {"path": "/h/weeks.json", "saved_at": now - 52 * 86400 - 300, "windows": 4, "tabs": 20, "panes": 20, "agents": 7},
            {"path": "/h/months.json", "saved_at": now - 90 * 86400 - 300, "windows": 2, "tabs": 5, "panes": 8, "agents": 2},
            {"path": "/h/years.json", "saved_at": now - 400 * 86400 - 300, "windows": 2, "tabs": 9, "panes": 9},
        ]));
        assert_eq!(rows.len(), 6);
        let ages: Vec<&str> = rows
            .iter()
            .map(|(label, _, _)| match label {
                RowLabel::Record { age, .. } => age.as_str(),
                _ => panic!("expected record row"),
            })
            .collect();
        assert_eq!(ages, ["<1m", "1m", "3d", "7w", "3mo", "1y"]);
        assert_eq!(
            rows[1].0.localized(|s| s.to_owned()),
            "1m ago, 1 sessions, 2 tabs, 3 panes, 0 agents"
        );
        assert_eq!(
            rows[3].0.localized(|s| s.to_owned()),
            "7w ago, 4 sessions, 20 tabs, 20 panes, 7 agents"
        );
        assert_eq!(
            rows[5].0.localized(|s| s.to_owned()),
            "1y ago, 2 sessions, 9 tabs, 9 panes, 0 agents"
        );
        assert!(history_rows(&Value::Null).is_empty());
    }

    #[test]
    fn world_menu_offers_flat_2d_and_flat_3d_with_single_active_checkmark() {
        use crate::framing::World;
        use gpui::MenuItem;

        // Without an explicit world preference, a new workspace starts in Flat 2D (UI-13).
        assert_eq!(World::from_settings(&Default::default()), World::Flat2D);

        let choices: Vec<_> = World::choices().collect();
        assert!(choices.iter().any(|c| c.world == World::Flat2D && c.world.path() == "flat-2d"));
        assert!(choices.iter().any(|c| c.world == World::Flat3D && c.world.path() == "flat-3d"));
        assert_eq!(World::from_path("flat-2d"), Some(World::Flat2D));
        assert_eq!(World::from_path("flat-3d"), Some(World::Flat3D));

        fn checked_worlds(items: &[MenuItem]) -> Vec<&'static str> {
            let mut out = Vec::new();
            for item in items {
                match item {
                    MenuItem::Action { action, checked: true, .. } => {
                        if let Some(world) = action.as_any().downcast_ref::<World>() {
                            out.push(world.path());
                        }
                    }
                    MenuItem::Submenu(menu) => out.extend(checked_worlds(&menu.items)),
                    _ => {}
                }
            }
            out
        }

        // Flat 2D -> Flat 3D -> Flat 2D checks exactly the selected world and disables the
        // 3D wall renderer when returning to Flat 2D.
        for current in [World::Flat2D, World::Flat3D, World::Flat2D] {
            let items = super::world_items(World::choices(), current);
            assert_eq!(checked_worlds(&items), vec![current.path()]);
            assert_eq!(current.has_3d_wall(), current == World::Flat3D);
        }
    }

    #[test]
    fn checkpoint_restore_clears_stale_display_placement_before_and_after_topology() {
        use super::restore_checkpoint_active_tab;

        // Before initial topology arrives: stale display placement (e.g. reused
        // session "$1" pointing to old tab 2) is cleared so Event::Topology uses
        // the server's restored active tab 1 instead.
        let mut placement = Some(("$1", 2u64));
        assert_eq!(
            restore_checkpoint_active_tab(&mut placement, false, None, None),
            None
        );
        assert_eq!(placement, None);

        // If topology already arrived and selected stale tab 2, reselect the
        // server's restored active tab 1.
        let mut placement = None::<(&str, u64)>;
        assert_eq!(
            restore_checkpoint_active_tab(&mut placement, true, Some(2), Some(1)),
            Some(1)
        );

        // Already showing the restored active tab, or server has no active tab:
        // no redundant reselection.
        let mut placement = Some(("$1", 2u64));
        assert_eq!(
            restore_checkpoint_active_tab(&mut placement, true, Some(1), Some(1)),
            None
        );
        assert_eq!(placement, None);

        let mut placement = Some(("$1", 2u64));
        assert_eq!(
            restore_checkpoint_active_tab(&mut placement, true, Some(2), None),
            None
        );
        assert_eq!(placement, None);
    }
}

/// Native menus can outlive the focused view during a panel focus change.
/// Prefer that panel's owner. Never send an editing command to a hidden terminal.
#[cfg(target_os = "macos")]
pub(super) fn workspace_target(cx: &App, action: &dyn gpui::Action) -> Option<(AnyWindowHandle, FocusHandle)> {
    use graffitty_client_config::bindings::Action::{Copy, Paste};
    if matches!(action.as_any().downcast_ref::<commands::ShellCommand>().map(|cmd| cmd.0), Some(Copy | Paste)) {
        return None;
    }
    let handle = match cx.active_window() {
        Some(window) if window.downcast::<Desktop>().is_some() => window,
        Some(window) => window.downcast::<dock::FloatingPanel>()?.try_read(cx)?.parent_window,
        None => cx.window_stack()?.into_iter().find(|w| w.downcast::<Desktop>().is_some())?,
    };
    let owner = handle.downcast::<Desktop>()?.try_read(cx)?;
    if !owner.menu_command_enabled(action, cx) {
        return None;
    }
    Some((handle, owner.focus.clone()))
}
