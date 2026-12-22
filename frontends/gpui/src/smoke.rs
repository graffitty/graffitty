//! Exercise GPUI event dispatch, owner mutations, and replicated output together.
use super::*;
mod remote_display;

#[derive(Default)]
pub(super) struct RefusalButtons {
    pub actions: std::cell::Cell<Option<[Point<Pixels>; 2]>>,
    pub new_tab: std::cell::Cell<Option<Point<Pixels>>>,
    pub clicked_through: std::cell::Cell<bool>,
}
impl Global for RefusalButtons {}
mod appearance;
mod filetree_editor;
mod new_pane_physics;
mod resource_monitor_scroll;
mod tab_close_touch;
mod menu_press_touch;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod expand_touch;
mod tab_reorder_touch;
pub(crate) mod tear_off;
#[cfg(target_os="macos")]
mod agent_keys;
#[cfg(target_os="macos")]
mod frame_load;
#[cfg(target_os="macos")]
mod scroll_speed;
#[cfg(target_os="macos")]
mod session_environment;
#[cfg(target_os="macos")]
mod wire_menu;
#[cfg(target_os="macos")]
mod physics_menu;
#[cfg(target_os="macos")]
mod sessions_window;
#[cfg(target_os="macos")]
mod stash_drop;
pub(crate) mod mouse_binding;
mod links;
pub(super) use links::LinkProbe;
use links::link_step;
use graffitty_client_config::bindings::Action;
use std::time::{Duration, Instant};
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) struct HeaderButtonProbe {
    pub action: &'static str,
    pub pane: u64,
    pub title: std::cell::Cell<Option<Point<Pixels>>>,
    pub center: std::cell::Cell<Option<Point<Pixels>>>,
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
impl Global for HeaderButtonProbe {}

pub(super) fn trace_workspace(workspace: &str, event: std::fmt::Arguments<'_>) {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if std::env::var_os("GRAFFITTY_TEST_WORKSPACE_ORDER").is_some() {
        let n = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        eprintln!("Workspace order {n}: workspace={workspace} {event}");
    }
}

#[derive(Default)]
pub(super) struct DepthProbe {
    /// `(stroke_zoom, effective_opacity, connected, drawn_length)` per GPU wire frame.
    pub wires: std::cell::RefCell<Vec<(f32, f32, f32, f32)>>,
    pub background: std::cell::RefCell<Vec<(f32, f32)>>,
    pub departure: std::cell::RefCell<Vec<(f32, f32)>>,
    pub arrival: std::rc::Rc<std::cell::RefCell<Vec<(f32, f32)>>>,
}
impl DepthProbe {
    fn verify(&self) -> Result<()> {
        let old = self.departure.borrow();
        let new = self.arrival.borrow();
        anyhow::ensure!(old.windows(2).any(|p| p[0].0 > p[1].0 && p[0].1 > p[1].1 && p[1].1 > 0.),
            "Missing departing pane zoom and fade: {old:?}");
        anyhow::ensure!(new.windows(2).any(|p| p[0].0 < p[1].0 && p[0].1 < p[1].1 && p[0].1 > 0.),
            "Missing incoming pane zoom and fade: {new:?}");
        println!("Observed {} departing pane samples and {} arriving frames.", old.len(), new.len());
        Ok(())
    }
}
impl Global for DepthProbe {}

const ECHO_OUTPUT: &str = "gpui98";

pub fn verify(handle: WindowHandle<Desktop>, cx: &mut App) {
    let links = std::env::args().any(|a| a == "--test-terminal-links");
    let mouse_binding = cfg!(target_os="macos") && std::env::args().any(|a|a=="--test-mouse-binding");
    let env_defaults = cfg!(target_os="macos") && std::env::args().any(|arg| arg == "--test-session-environment");
    let editor_ime = cfg!(target_os = "macos") && std::env::args().any(|arg| arg == "--test-editor-ime");
    if mouse_binding || env_defaults || editor_ime { cx.set_global(mouse_binding::Probe::default()); }
    if links { cx.set_global(LinkProbe::from_env()); }
    cx.spawn(async move |cx| {
        #[cfg(target_os="macos")]
        let mut frame_load = std::env::args().any(|a| a == "--test-frame-load").then(frame_load::Trial::default);
        #[cfg(target_os="macos")]
        let mut scroll_speed = std::env::args().any(|a| a=="--test-scroll-speed").then(scroll_speed::Trial::default);
        #[cfg(target_os="macos")]
        let mut agent_keys = std::env::args().any(|a|a=="--test-agent-shortcuts").then(agent_keys::Trial::load).transpose().expect("Godot shortcut reference");
        #[cfg(target_os="macos")]
        let mut physics_menu = std::env::args().any(|a| a=="--test-floating-pane-physics").then(physics_menu::Trial::default);
        #[cfg(target_os="macos")]
        let mut stash_drop = std::env::args().any(|a| a=="--test-stash-drop").then(stash_drop::Trial::default);
        #[cfg(target_os="macos")]
        let mut wire_menu = std::env::args().any(|a|a=="--test-wire-menu").then(wire_menu::Trial::default);
        #[cfg(target_os="macos")]
        let mut sessions_window = std::env::args().find(|a| a=="--test-sessions-window" || a=="--test-sessions-dock").map(|a| sessions_window::Trial::new(a=="--test-sessions-window"));
        #[cfg(target_os="macos")]
        let mut env_trial = session_environment::Trial::default();
        #[cfg(target_os="macos")]
        let mut editor_aim = None;
        let mut start = Instant::now();
        let mut last_progress=None;
        let last_session_only = std::env::args().any(|arg| arg == "--test-last-session");
        #[cfg(target_os = "macos")]
        let mod_drag = std::env::args().any(|a| a == "--test-mod-drag");
        #[cfg(target_os = "macos")]
        let mut expected_title_width = 0.;
        // The handle and panel the mod drag aims at, and the frames they held still.
        #[cfg(target_os = "macos")]
        let mut mod_drag_aim: Option<(Point<Pixels>, Bounds<Pixels>, u8)> = None;
        #[cfg(any(debug_assertions, feature = "terminal-bench"))]
        let mut mod_overlay = std::env::args().any(|a| a == "--test-mod-overlay")
            .then(mod_panel::overlay::replay::Trial::default);
        let mod_timer = std::env::args().any(|a| a == "--test-mod-timer");
        let mut stage = if last_session_only { 47 } else { 0 };
        let mut input_paint = None;
        let mut graph_nodes=Vec::new();
        #[cfg(target_os="linux")] let mut waiting_for_reader=false;
        let browser_close = if cfg!(target_os="macos") {"cmd-w"} else {"ctrl-w"};
        let terminal_close = if cfg!(target_os="macos") {"cmd-w"} else {"ctrl-shift-w"};
        let mut closed_browser=None;
        let mut original_page_url=None;
        let mut browser_rename_started=false;
        let mut close_expansion_requested = false;
        let tab_close_only = std::env::args().any(|arg| arg == "--test-browser-tab-close");
        let mut surviving_page = None;
        let mut focus_trial=None;
        let mut shell_probe_sent=false;
        #[cfg(any(target_os="macos",target_os="linux"))]
        let mut dock_toggle_phase=0;
        let mut select_all_phase=0;
        let mut closed_terminal=None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut touch_font=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut divider_x=0.;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut tile_drop: Option<(String, f32, bool)> = None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut pan_phase = 0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut header_aim = None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut header_click = None::<Instant>;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut fit_clicks = 0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut expected_fit = None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut saw_motion=false;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut detached=None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut free_pane=(String::new(),[0.;4]);
        #[cfg(target_os="macos")] let mut first_codec=None;
        #[cfg(target_os="macos")] let mut field_step=0;
        #[cfg(target_os="macos")] let mut page_bounds=None;
        let split_fit_only = std::env::args().any(|arg| arg == "--test-split-fit");
        let drop_only = std::env::args().any(|arg|arg=="--test-pane-drop");
        #[cfg(any(target_os="macos",target_os="linux"))]
        let mut agent_dock = AgentDockTrial::default();
        #[cfg(target_os="macos")] let mut session_trial=SessionReorder::default();
        #[cfg(target_os="macos")] let mut port_stage=0;
        #[cfg(target_os="macos")] let mut strip_stage=0;
        let mut chooser_phase = 0;
        let mut named_pane=None;
        #[cfg(target_os="linux")] let pointer_available=std::env::args().any(|arg|arg=="--test-x11-pointer");
        let mut renamed_tab=0;
        let mut original_tab_title=String::new();
        let mut mute_phase = 0;
        #[cfg(not(target_os="linux"))] let pointer_available=true;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut route_phase = 0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut history_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut reconnect_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut initial_waypoint: Option<[f32;2]> = None;
        let mut other: Option<WindowHandle<Desktop>> = None;
        #[cfg(target_os="macos")] let gpu_test=std::env::args().any(|a|a=="--test-chromium-gpu") || video::encoded_test();
        let mut requested_display=None;
        #[cfg(target_os="macos")] let native_page_key=std::env::args().any(|arg|arg=="--test-chromium-native-key");
        #[cfg(target_os="macos")] let mut first_match=0;
        #[cfg(target_os="macos")] let mut find_reopen=0;
        let mut resource_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut last_redock_heights = None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut js_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut session_aim: Option<(Bounds<Pixels>, Instant)> = None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut column_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut dock_defaults=None;
        let mut filetree_phase=if std::env::args().any(|a|a=="--test-filetree"){0}else{5};
        let mut filetree_owner=None;
        let upload_id=uuid::Uuid::new_v4().to_string();
        let mut notice_phase=0;
        let mut dismissed_upload=false;
        let mut pane_menu_phase=0;
        let mut zoom_phase=0;
        let mut status_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut original_anchor=None;
        let mut initial_effects=None;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut test_mods=None;
        let mut monitor_phase=0;
        #[cfg(any(target_os="macos",target_os="linux"))] let mut linked_browser=None;
        let tab_search_input = std::env::args().any(|arg| arg == "--test-tab-search-input");
        let tab_search = tab_search_input || std::env::args().any(|arg| arg == "--test-tab-search");
        let expansion_round_trip = std::env::args().any(|arg| arg == "--test-expansion-session");
        let mut initial_workspace=String::new();
        #[cfg(target_os="macos")]
        let mut hover_aim = None;
        #[cfg(target_os="macos")]
        let mut hover_steady = 0;
        #[cfg(target_os="macos")]
        let join_hover = std::env::args().any(|a| a == "--test-join-session-hover");
        let window_lists = std::env::args().any(|a| a == "--test-window-lists");
        let settings_input = std::env::args().any(|a| a == "--test-settings-input");
        #[cfg(target_os = "macos")]
        let about_focus = std::env::args().any(|arg| arg == "--test-about-focus");
        #[cfg(target_os = "macos")]
        let owned_close = std::env::args().any(|arg| arg == "--test-owned-close");
        let mut dock_capture = std::env::args().any(|arg| arg == "--test-dock-touch-capture").then(dock::capture_replay::Trial::default);
        let mut scroll_capture = std::env::args().any(|arg| arg == "--test-scrollbar-capture").then(scroll_bar::capture_replay::Trial::default);
        let mut new_pane_physics = std::env::args().any(|arg| arg == "--test-new-pane-physics").then(new_pane_physics::Trial::default);
        let mut resource_monitor_scroll = std::env::args().any(|arg| arg == "--test-resource-monitor-scroll").then(resource_monitor_scroll::Trial::default);
        let mut tear_off = tear_off::Trial::requested();
        let mut tab_reorder = std::env::args().any(|arg| arg == "--test-touch-tab-reorder").then(tab_reorder_touch::Trial::default);
        let mut tab_close = std::env::args().any(|arg| arg == "--test-touch-tab-close").then(tab_close_touch::Trial::default);
        let mut menu_press = std::env::args().any(|arg| arg == "--test-touch-menu-press").then(menu_press_touch::Trial::default);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let mut expand_touch = std::env::args().any(|arg| arg == "--test-touch-expand").then(expand_touch::Trial::default);
        let mut remote_display = remote_display::Trial::requested();
        let appearance = std::env::args().any(|arg| arg == "--test-appearance-world");
        let world_setting = std::env::args().any(|arg| arg == "--test-world-setting");
        let mut key_save = std::env::args().any(|arg| arg == "--test-key-save-reopen").then(servers::key_form::replay::Trial::default);
        let mut strip_close = std::env::args().any(|arg| arg == "--test-browser-strip-close").then(browser::strip_replay::Trial::default);
        let mut flight_windows = std::env::args().any(|arg| arg == "--test-flight-windows").then(session_transition::window_replay::Trial::default);
        let mut access_reconnect = std::env::args().any(|arg| arg == "--test-access-reconnect").then(remote_access::replay::Reconnect::default);
        let credential_validation = std::env::args().any(|arg| arg == "--test-credential-validation");
        let mut font_ownership = std::env::args().any(|arg| arg == "--test-font-ownership").then(server_fonts::ownership_replay::Trial::new).transpose().expect("font cache fixture");
        let pending_font = std::env::args().any(|arg| arg == "--test-pending-font");
        let mut filetree_editor = std::env::args().any(|arg| arg == "--test-filetree-editor-close").then(filetree_editor::Trial::default);
        let attachment_trial = std::env::args().any(|arg| arg == "--test-partial-upload");
        let mut failed_upload_at: Option<Instant> = None;
        let monitor_success = std::env::args().any(|arg| arg == "--test-monitor-apply");
        let monitor_rejection = std::env::args().any(|arg| arg == "--test-monitor-rejection");
        let dialog_ime = std::env::args().any(|a| a == "--test-dialog-ime");
        let palette_history = std::env::args().any(|a| a == "--test-palette-history");
        let cancel_hover = std::env::args().any(|a| a == "--test-cancel-session-hover");
        let mut initial_tab=None;
        let mut initial_pane=None;
        let mut focus_pose = (0., 0.);
        let mut saved_geometry=None;
        let multi=std::env::args().any(|a|a=="--test-monitors");
        let chromium=std::env::args().any(|a|a=="--test-chromium");
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let result = handle.update(cx, |ui, win, cx| {
                if tab_search {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(12), "Tab search did not open");
                    if ui.frames.is_empty() { return Ok(false); }
                    if !ui.tab_menu.open {
                        ui.toggle_tab_menu();
                        if !tab_search_input { ui.insert_tab_query("jgyqp"); }
                        cx.notify();
                        return Ok(false);
                    }
                    if let Some(caret) = ui.tab_menu_ime_caret(win) {
                        anyhow::ensure!(caret.size.height >= px(24.), "Clipped search bounds: {caret:?}");
                        if tab_search_input {
                            use gpui::EntityInputHandler;
                            anyhow::ensure!(ui.bounds_for_range(0..0, Bounds::default(), win, cx) == Some(caret));
                            ui.replace_and_mark_text_in_range(None, "하", Some(1..1), win, cx);
                            anyhow::ensure!(ui.marked_text_range(win, cx) == Some(0..1));
                            ui.replace_text_in_range(None, "한", win, cx);
                            anyhow::ensure!(ui.tab_menu_ime().is_some_and(|field| field.text == "한"));
                            let (undo, redo) = if cfg!(target_os = "macos") {
                                ("cmd-z", "cmd-shift-z")
                            } else {
                                ("ctrl-z", "ctrl-shift-z")
                            };
                            ui.tab_menu_key(&Keystroke::parse(undo)?, input::KeyAction::Press, cx)?;
                            anyhow::ensure!(ui.tab_menu_ime().is_some_and(|field| field.text != "한"));
                            ui.tab_menu_key(&Keystroke::parse(redo)?, input::KeyAction::Press, cx)?;
                            anyhow::ensure!(ui.tab_menu_ime().is_some_and(|field| field.text == "한"));
                            return Ok(true);
                        }
                        return Ok(start.elapsed() > Duration::from_secs(3));
                    }
                    return Ok(false);
                }
                if expansion_round_trip {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(30), "Expansion replay stalled at {stage}, {:?}", ui.messages.latest());
                    let Some(tab) = ui.tab else { return Ok(false) };
                    if !ui.workspace_topology_ready || ui.session_flight.is_some() || ui.frames.is_empty() {
                        return Ok(false);
                    }
                    let layout = &ui.state.layout.tabs[&tab];
                    match stage {
                        0 => {
                            initial_workspace = ui.workspace.clone();
                            initial_tab = Some(tab);
                            ui.perform(Action::NewPaneRight, cx)?;
                        }
                        1 if ui.frames.len() == 2 => {
                            if !layout.enabled { ui.perform(Action::ToggleTiling, cx)?; }
                        }
                        2 if layout.enabled && ui.frames.len() == 2 => {
                            initial_pane = ui.pane;
                            ui.settle_typing_effects();
                            ui.replace_text_in_range(None, "a", win, cx);
                            anyhow::ensure!(ui.typing_pane.raised() == initial_pane && initial_pane.is_some(),
                                "First committed character did not reactivate pane zoom");
                            println!("First committed character reactivated pane zoom.");
                        }
                        3 if ui.typing_pane.depth() > 0.5 && ui.adaptive.typing_weight() > 0.5 => {
                            focus_pose = (ui.typing_pane.depth(), ui.adaptive.typing_weight());
                            let other = ui.frames.keys().copied().find(|&id| Some(id) != initial_pane).unwrap();
                            ui.click_pane(other, cx);
                        }
                        4 if ui.adaptive.typing_weight() < focus_pose.1 => {
                            anyhow::ensure!(ui.adaptive.typing_weight() > 0. && ui.typing_pane.depth() > 0.
                                && ui.typing_pane.depth() < focus_pose.0 && ui.typing_pane.raised() == initial_pane,
                                "Focus change skipped the returning camera or pane");
                            println!("Pane and camera eased back after a focus change.");
                            ui.click_pane(initial_pane.unwrap(), cx);
                        }
                        5 if ui.pane == initial_pane && !ui.workspace_edit_pending() && ui.pending_pane_focus.is_none() => {
                            // Expand an unfocused tiled pane while the focus edit for
                            // another pane is in flight: it must wait, not conflict.
                            let other = ui.frames.keys().copied().find(|&id| Some(id) != initial_pane).unwrap();
                            ui.click_pane(other, cx);
                            anyhow::ensure!(ui.pane_focus_ticket.is_some(), "Focus edit was not in flight");
                            ui.pane_header_action(initial_pane, "expand", cx)?;
                            ui.pane_header_action(initial_pane, "expand", cx)?;
                            anyhow::ensure!(ui.deferred_expansion == Some((tab, initial_pane.unwrap(), false)), "Second tap did not cancel deferred expansion");
                            ui.pane_header_action(initial_pane, "expand", cx)?;
                            anyhow::ensure!(ui.pane == Some(other), "Expand moved focus before the expanded layout arrived");
                            anyhow::ensure!(ui.deferred_expansion == Some((tab, initial_pane.unwrap(), true)), "Expand lost its target");
                        }
                        6 if ui.expansion.blur == 1. && ui.expansion.raised() == initial_pane => {
                            if cfg!(target_os = "macos") && ui.world.path() == "flat-3d" {
                                cx.set_global(DepthProbe::default());
                            }
                            ui.perform(Action::NewSession, cx)?;
                        }
                        7 if ui.workspace != initial_workspace => {
                            if let Some(probe) = cx.try_global::<DepthProbe>() {
                                probe.verify()?;
                                let samples = probe.background.borrow();
                                anyhow::ensure!(samples.windows(2).any(|p| p[0].0 > p[1].0 && p[0].1 > p[1].1 && p[1].1 > 0.),
                                    "No intermediate shrinking/fading background frames: {samples:?}");
                                println!("Observed {} background transition frames.", samples.len());
                            }
                            if cx.try_global::<DepthProbe>().is_some() { cx.set_global(DepthProbe::default()); }
                            ui.session_action("SelectSession", &json!({"session":ui.last_session}), win, cx).unwrap()?;
                        }
                        8 if ui.workspace == initial_workspace && ui.painted_tab.is_some() => {
                            if let Some(probe) = cx.try_global::<DepthProbe>() { probe.verify()?; }
                            anyhow::ensure!(ui.tab == initial_tab && ui.pane == initial_pane, "Session returned to a different pane");
                            let key = pane_id::address(initial_pane.unwrap());
                            anyhow::ensure!(layout.expanded_tile() == Some(key.as_str()), "Server lost expansion");
                            anyhow::ensure!(ui.expansion.raised() == initial_pane && ui.expansion.blur == 1., "Missing expansion on screen");
                            anyhow::ensure!(ui.pane_rects[&key] == layout.inner_area(ui.painted_area), "Pane returned at split dimensions");
                            if !std::env::args().any(|a| a == "--test-session-wires") { return Ok(true); }
                            ui.perform(Action::ExpandPaneToMainView, cx)?;
                        }
                        9 if ui.expansion.raised().is_none() => {
                            let mut layout = layout.clone();
                            layout.gap = Some(120.);
                            ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,"edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
                            for id in ui.frames.keys().copied().collect::<Vec<_>>() {
                                ui.request(json!({"type":"rpc","session":id,"method":"agent.event",
                                    "params":{"provider":"codex","event":"SessionStart","session_id":format!("flight-{id}")}}))?;
                            }
                        }
                        10 if layout.gap == Some(120.) && ui.connection.client.graph().is_some_and(|g| g.nodes.iter().filter(|n| n.builtin()).count() == 2) => {
                            let mut ids: Vec<_> = ui.frames.keys().map(|id| pane_id::address(*id)).collect();
                            ids.sort_by(|a,b| ui.pane_rects[a][0].total_cmp(&ui.pane_rects[b][0]));
                            ui.graph_edit("graph.connect", json!({"from":ids[0],"to":ids[1],"from_port":"send","to_port":"in"}))?;
                            ui.graph.open = true;
                        }
                        11 if ui.connection.client.graph().is_some_and(|g| g.edges.len() == 1) && ui.graph.pending_edits.is_empty() => {
                            cx.set_global(DepthProbe::default());
                            ui.session_action("SelectSession", &json!({"session":ui.last_session}), win, cx).unwrap()?;
                        }
                        12 if ui.workspace != initial_workspace => {
                            let probe = cx.global::<DepthProbe>();
                            let samples = probe.wires.borrow();
                            let flat_3d = ui.world.path() == "flat-3d";
                            anyhow::ensure!(
                                samples.windows(2).any(|p| (!flat_3d || p[0].0 > p[1].0)
                                    && p[0].1 > p[1].1 && p[1].1 > 0.
                                    && p[0].2 > p[1].2 && p[1].2 > 0.
                                    && p[0].3 > p[1].3 && p[1].3 > 0.),
                                "GPU wire did not retract and fade on departure ({}): {samples:?}",
                                ui.world.path(),
                            );
                            let arrival = probe.arrival.borrow();
                            anyhow::ensure!(
                                arrival.windows(2).any(|p| p[0].1 < p[1].1 && p[0].1 > 0. && p[0].1 < 1.),
                                "No intermediate arrival fade-in alpha on departure switch: {arrival:?}"
                            );
                            println!("GPU wire retracted and faded over {} samples (arrival sheet faded over {} frames).", samples.len(), arrival.len());
                            drop(arrival);
                            drop(samples);
                            cx.set_global(DepthProbe::default());
                            ui.session_action("SelectSession", &json!({"session":ui.last_session}), win, cx).unwrap()?;
                        }
                        13 if ui.workspace == initial_workspace => {
                            let probe = cx.global::<DepthProbe>();
                            let samples = probe.wires.borrow();
                            anyhow::ensure!(
                                samples.windows(2).any(|p| p[0].1 < p[1].1 && p[0].1 > 0. && p[0].1 < 1.
                                    && p[0].2 < p[1].2 && p[0].2 > 0.
                                    && p[0].3 < p[1].3 && p[0].3 > 0.),
                                "GPU wire did not draw output->input and fade in on arrival: {samples:?}"
                            );
                            let arrival = probe.arrival.borrow();
                            anyhow::ensure!(
                                arrival.windows(2).any(|p| p[0].1 < p[1].1 && p[0].1 > 0. && p[0].1 < 1.),
                                "Arriving sheet (terminal content, background, header, strips) did not fade through intermediate alpha: {arrival:?}"
                            );
                            println!("GPU wire drew output->input and faded in over {} arrival frames (sheet {} frames).", samples.len(), arrival.len());
                            return Ok(true);
                        }
                        _ => return Ok(false),
                    }
                    stage += 1;
                    cx.notify();
                    return Ok(false);
                }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut frame_load { return trial.step(ui, win); }
                if appearance {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Appearance replay stalled at {stage} in {} with background {:?} and diagnostic {:?}", ui.world.path(), ui.background.color.as_ref().map(|c| c.as_str()), ui.messages.latest());
                    return appearance::step(&mut stage, ui, win, cx);
                }
                if world_setting {
                    if !ui.workspace_topology_ready { return Ok(false); }
                    let fixture = tempfile::tempdir()?;
                    let path = fixture.path().join("remembered.toml");
                    let original = cx.global_mut::<commands::RememberedFile>().0.replace(path.clone());
                    let world = ui.world.path().to_owned();
                    let latest = ui.messages.latest().cloned();
                    let entry = |setting: &str, value| world_settings::SetWorldSetting {
                        world: world.clone(), setting: setting.into(), value,
                    };
                    ui.set_world_setting(&entry("terminal_window.corner_radius", 9.into()), cx);
                    let before = std::fs::read_to_string(&path)?;
                    let saved: toml::Table = before.parse()?;
                    anyhow::ensure!(saved["worlds"][&world]["terminal_window"]["corner_radius"].as_integer() == Some(9),
                        "Corner radius was not remembered");
                    ui.set_world_setting(&entry("terminal.font_size", 21.into()), cx);
                    cx.global_mut::<commands::RememberedFile>().0 = original;
                    anyhow::ensure!(ui.settings.settings.terminal.as_ref().and_then(|terminal| terminal.font_size) == Some(21),
                        "Terminal font override was not applied");
                    anyhow::ensure!(ui.messages.latest() == latest.as_ref(), "World edit raised {:?}", ui.messages.latest());
                    anyhow::ensure!(std::fs::read_to_string(path)? == before, "Terminal override modified the remembered settings");
                    return Ok(true);
                }
                #[cfg(target_os = "macos")]
                if about_focus {
                    use anyhow::Context as _;
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(12), "About replay stalled at {stage}");
                    match stage {
                        0 if ui.workspace_topology_ready && ui.pane.is_some() => {
                            // A raw PTY records control characters as well as printable keys.
                            let reader = concat!(
                                r#"python3 -u -c 'import os, tty; tty.setraw(0); data=bytearray(); "#,
                                r#"print("modal-" + "ready"); "#,
                                r#"exec("while True:\n data.extend(os.read(0, 1))\n print(data.hex() + \":end\", end=\"\\r\\n\")")'"#,
                                "\r",
                            );
                            ui.connection.client.input(SessionId(ui.pane.unwrap()), reader.as_bytes())?;
                            stage = 1;
                        }
                        1 if frame_contains(ui, "modal-ready") => {
                            win.defer(cx, |win, cx| { win.dispatch_keystroke(Keystroke::parse("f").unwrap(), cx); });
                            stage = 2;
                        }
                        2 if frame_contains(ui, "66:end") => {
                            ui.focus.focus(win, cx);
                            ui.show_servers(cx)?;
                            stage = 3;
                        }
                        3 | 4 => {
                            if stage == 4 && !ui.log_focus.is_focused(win) { return Ok(false); }
                            let action = cx.get_menus().unwrap_or_default().into_iter().flat_map(|menu| menu.items)
                                .find_map(|item| match item {
                                    gpui::OwnedMenuItem::Action { action, .. } if action.partial_eq(&about::About) => Some(action),
                                    _ => None,
                                }).context("About action missing from the application menu")?;
                            if stage == 3 {
                                ui.servers.context("Servers window missing")?.update(cx, |_, chooser, cx| chooser.dispatch_action(action, cx))?;
                            } else {
                                win.dispatch_action(action, cx);
                            }
                            stage += 1;
                        }
                        5 if ui.log_focus.is_focused(win) => {
                            let paste = commands::ShellCommand(graffitty_client_config::bindings::Action::Paste);
                            anyhow::ensure!(win.bindings_for_action(&paste).is_empty(), "Terminal paste remained bound over the dialog");
                            win.defer(cx, |win, cx| {
                                for key in ["x", "ctrl-c", "ctrl-d", "escape"] {
                                    win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                                }
                            });
                            stage = 6;
                        }
                        6 if ui.messages.dialog.is_none() => {
                            anyhow::ensure!(ui.focus.is_focused(win), "Dismissing About lost the original workspace focus");
                            ui.open_text_dialog("Graffitty log", "Focus replay".into(), true, win, cx);
                            stage = 7;
                        }
                        7 if ui.log_focus.is_focused(win) => {
                            let paste = commands::ShellCommand(graffitty_client_config::bindings::Action::Paste);
                            anyhow::ensure!(win.bindings_for_action(&paste).is_empty(), "Terminal paste remained bound over the dialog");
                            win.defer(cx, |win, cx| {
                                for key in ["y", "ctrl-c", "ctrl-d"] {
                                    win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                                }
                            });
                            stage = 8;
                        }
                        8 if ui.log_focus.is_focused(win) => {
                            ui.back_key(input::KeyAction::Press, win, cx)?;
                            anyhow::ensure!(ui.messages.dialog.is_none() && ui.focus.is_focused(win),
                                "Workspace Back left focus on the closed log");
                            win.defer(cx, |win, cx| { win.dispatch_keystroke(Keystroke::parse("z").unwrap(), cx); });
                            stage = 9;
                        }
                        9 if frame_contains(ui, "667a:end") => {
                            return Ok(true);
                        }
                        _ => {}
                    }
                    return Ok(false);
                }
                #[cfg(target_os = "macos")]
                if owned_close {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(12), "Owned close replay stalled at stage {stage}");
                    let key = |name| Keystroke::parse(name);
                    match stage {
                        0 if ui.workspace_topology_ready => {
                            anyhow::ensure!(ui.connection.owns_server(), "Replay requires an owned server");
                            win.dispatch_action(Box::new(about::Quit), cx);
                        }
                        1 | 4 if ui.cancel_close_focus.is_focused(win) => {
                            let expected = if stage == 1 { close::Target::Application } else { close::Target::Window };
                            anyhow::ensure!(ui.pending_close == Some(expected), "Unexpected close target");
                            ui.close_dialog_key(&key("tab")?, input::KeyAction::Press, cx)?;
                        }
                        2 | 5 if ui.confirm_close_focus.is_focused(win) => {
                            ui.close_dialog_key(&key("tab")?, input::KeyAction::Press, cx)?;
                        }
                        3 | 6 if ui.cancel_close_focus.is_focused(win) => {
                            ui.close_dialog_key(&key("enter")?, input::KeyAction::Press, cx)?;
                            anyhow::ensure!(ui.pending_close.is_none(), "Cancel kept the dialog open");
                            if stage == 6 { return Ok(true); }
                            ui.request_close_window(cx);
                        }
                        _ => return Ok(false),
                    }
                    stage += 1;
                    return Ok(false);
                }
                if let Some(trial) = &mut dock_capture { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut scroll_capture { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut new_pane_physics { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut resource_monitor_scroll { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut tear_off { return trial.step(ui, win, cx, start); }
                if let Some(trial) = &mut tab_reorder { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut tab_close { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut menu_press { return trial.step(ui, win, cx); }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                if let Some(trial) = &mut expand_touch { return trial.step(ui, win, cx); }
                if let Some(trial) = &mut remote_display {
                    return trial.step(handle, ui, win, cx);
                }
                if monitor_rejection || monitor_success {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(10), "Monitor rejection replay timed out at stage {stage}: {:?}", ui.messages.latest());
                    if !ui.workspace_topology_ready { return Ok(false); }
                    if stage == 0 {
                        ui.open_monitor_dialog(win, cx)?;
                        let dialog = ui.monitor_dialog.unwrap();
                        dialog.update(cx, |dialog, win, cx| dialog.replay_apply_and_close(monitor_rejection, 2, win, cx))??;
                        stage = 1;
                    } else if ui.monitor_apply.is_none() {
                        if monitor_success {
                            anyhow::ensure!(ui.monitor.as_ref().is_some_and(|member| member.count() == 2), "Second monitor window missing");
                            if stage == 1 {
                                ui.check_monitor_rollback(cx)?;
                                stage = 2;
                                return Ok(false);
                            }
                            anyhow::ensure!(cx.windows().into_iter().filter(|w| w.downcast::<Desktop>().is_some()).count() == 2,
                                "Failed expansion left an orphan desktop");
                            return Ok(true);
                        }
                        anyhow::ensure!(ui.messages.latest() == Some(&ui.label("Monitor positions changed. Reopen the arrangement.")),
                            "Lost server rejection: {:?}", ui.messages.latest());
                        return Ok(true);
                    }
                    return Ok(false);
                }
                if last_session_only && stage == 53 && ui.close_state.failure.as_ref().is_some_and(|(title, _)| title == &ui.label("Could not switch session")) {
                    let id = initial_pane.unwrap();
                    anyhow::ensure!(ui.workspace == initial_workspace && ui.workspace_requests.is_empty()
                        && ui.published_themes.get(&id).is_some_and(|theme| theme.foreground == [18, 52, 86]),
                        "The rejected switch did not resume the current terminal's pending theme");
                    println!("Rejected switch resumed the pending foreground #123456 for t{id} in {}.", ui.workspace);
                    return Ok(true);
                }
                if window_lists {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Window scroll replay stalled at {stage}");
                    let list = ui.lists.get("tab-strip", true);
                    match stage {
                        0 if list.handle().bounds().size.width > px(0.) => {
                            other = Some(ui.new_window(None, cx)?);
                            stage = 1;
                        }
                        1 => {
                            let closed = other.unwrap().update(cx, |peer, window, _| -> Result<bool> {
                                let peer_list = peer.lists.get("tab-strip", true);
                                if peer_list.handle().bounds().size.width <= px(0.) { return Ok(false); }
                                peer_list.touch_pan(point(px(90.), px(0.)), gpui::TouchPhase::Started, window);
                                peer_list.touch_pan(Point::default(), gpui::TouchPhase::Ended, window);
                                anyhow::ensure!(peer_list.active() && peer_list.handle().overscroll().x != px(0.));
                                anyhow::ensure!(!list.active() && list.handle().overscroll().x == px(0.));
                                window.remove_window();
                                Ok(true)
                            })??;
                            if closed {
                                list.touch_pan(point(px(90.), px(0.)), gpui::TouchPhase::Started, win);
                                list.touch_pan(Point::default(), gpui::TouchPhase::Ended, win);
                                anyhow::ensure!(list.active() && list.handle().overscroll().x != px(0.));
                                stage = 2;
                            }
                        }
                        2 if !list.active() => {
                            anyhow::ensure!(list.handle().overscroll().x == px(0.), "Surviving window retained a stretched tab strip");
                            return Ok(true);
                        }
                        _ => {}
                    }
                    return Ok(false);
                }
                if settings_input {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Settings input replay never saw a ready workspace");
                    if !ui.workspace_topology_ready || ui.tab.is_none() || ui.frames.is_empty() { return Ok(false); }
                    ui.smoke_settings_input(win, cx)?;
                    anyhow::ensure!(ui.composition.text.is_empty(), "Settings input replay left a composition behind");
                    anyhow::ensure!(ui.editor.as_ref().is_some_and(|field| field.message.is_some() && !field.color_picker_open()),
                        "Settings input replay closed the rejected Effects field or reopened its color picker");
                    // The replay's bypass check compares against the saved value, so a
                    // switch that reloads it would pass. Type a draft and keep it.
                    ui.selection_preferences();
                    ui.replace_text_in_range(Some(0..usize::MAX), "Alt", win, cx);
                    ui.editor_key(&Keystroke::parse("tab")?, input::KeyAction::Press, win, cx)?;
                    anyhow::ensure!(ui.editor.as_ref().is_some_and(|field| field.text != "Alt"), "Tab did not leave the Selection bypass field");
                    ui.editor_key(&Keystroke::parse("shift-tab")?, input::KeyAction::Press, win, cx)?;
                    anyhow::ensure!(ui.editor.as_ref().is_some_and(|field| field.text == "Alt"), "Shift-Tab lost the typed Selection bypass draft");
                    // Exercise the window key router with a live draft behind
                    // the prompt. Never confirm a close in this replay.
                    ui.request_close_window(cx);
                    anyhow::ensure!(ui.pending_close == Some(close::Target::Window), "missing window close prompt");
                    let selected = ui.confirm_selected;
                    for key in ["tab", "escape"] {
                        let event = Keystroke::parse(key)?;
                        ui.key(&event, input::KeyAction::Press, win, cx)?;
                        ui.key(&event, input::KeyAction::Release, win, cx)?;
                        if key == "tab" {
                            anyhow::ensure!(ui.confirm_selected != selected, "Tab missed the window close prompt");
                        }
                        anyhow::ensure!(ui.editor.as_ref().is_some_and(|field| field.text == "Alt"),
                            "the window close prompt lost the draft");
                    }
                    anyhow::ensure!(ui.pending_close.is_none(), "Escape left the window close prompt open");
                    return Ok(true);
                }
                if dialog_ime {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Dialog IME replay stalled");
                    let Some(tab) = ui.tab else { return Ok(false) };
                    let Some(mirror) = ui.pane.and_then(|id| ui.mirrors.get_mut(&id)) else { return Ok(false) };
                    if !ui.titles.contains_key(&tab) { return Ok(false); }
                    mirror.vt.vt_write(b"\x1b[>11u");
                    anyhow::ensure!(mirror.vt.kitty_keyboard_flags()?.bits() == 11);
                    for name in ["enter", "left", "backspace", "escape"] {
                        let mut stroke = Keystroke::parse(name)?;
                        stroke.key_char = None;
                        ui.replace_and_mark_text_in_range(None, "한", Some(1..1), win, cx);
                        ui.key(&stroke, input::KeyAction::Press, win, cx)?;
                        anyhow::ensure!(ui.ime_held.contains(name), "Terminal forwarded {name} during composition");
                        ui.unmark_text(win, cx);
                        ui.key(&stroke, input::KeyAction::Repeat, win, cx)?;
                        anyhow::ensure!(ui.ime_held.contains(name), "Repeat lost IME ownership for {name}");
                        ui.key(&stroke, input::KeyAction::Release, win, cx)?;
                        anyhow::ensure!(!ui.ime_held.contains(name), "Terminal retained released {name}");
                    }
                    for rename in [false, true] {
                        if rename {
                            ui.start_rename(WorkspaceTarget::Tab(tab));
                            anyhow::ensure!(ui.editor.is_some(), "Rename field did not open");
                        } else {
                            ui.open_palette(String::new(), cx);
                        }
                        ui.replace_text_in_range(Some(0..usize::MAX), "😀old!", win, cx);
                        ui.replace_and_mark_text_in_range(Some(2..5), "하", Some(1..1), win, cx);
                        anyhow::ensure!(ui.marked_text_range(win, cx) == Some(2..3));
                        anyhow::ensure!(ui.selected_text_range(false, win, cx).unwrap().range == (3..3));
                        let mut actual = None;
                        anyhow::ensure!(ui.text_for_range(0..20, &mut actual, win, cx).as_deref() == Some("😀하!"));
                        anyhow::ensure!(actual == Some(0..4));
                        ui.replace_and_mark_text_in_range(Some(2..3), "한", None, win, cx);
                        ui.unmark_text(win, cx);
                        anyhow::ensure!(ui.marked_text_range(win, cx).is_none());
                        ui.replace_text_in_range(Some(3..4), "글", win, cx);
                        anyhow::ensure!(ui.text_for_range(0..4, &mut actual, win, cx).as_deref() == Some("😀한글"));
                        if rename {
                            ui.replace_and_mark_text_in_range(Some(2..4), "취소", None, win, cx);
                            ui.editor_key(&Keystroke::parse("escape")?, input::KeyAction::Press, win, cx)?;
                            anyhow::ensure!(ui.text_for_range(0..4, &mut actual, win, cx).as_deref() == Some("😀한글"));
                            anyhow::ensure!(ui.marked_text_range(win, cx).is_none());
                        } else {
                            ui.close_palette();
                        }
                    }
                    return Ok(true);
                }
                if palette_history {
                    ui.open_palette(String::new(), cx);
                    let undo = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-z" } else { "ctrl-z" })?;
                    let redo = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-shift-z" } else { "ctrl-shift-z" })?;
                    ui.palette_commit(None, "한", cx);
                    ui.palette_commit(None, "글", cx);
                    ui.palette_key(&undo, input::KeyAction::Press, cx)?;
                    anyhow::ensure!(ui.palette.text == "한", "Palette Undo lost the first commit");
                    ui.palette_key(&redo, input::KeyAction::Press, cx)?;
                    anyhow::ensure!(ui.palette.text == "한글", "Palette Redo lost the second commit");
                    ui.close_palette();
                    ui.open_palette("new".into(), cx);
                    ui.palette_key(&undo, input::KeyAction::Press, cx)?;
                    anyhow::ensure!(ui.palette.text == "new", "Palette retained history across sessions");
                    return Ok(true);
                }
                #[cfg(target_os="macos")]
                if join_hover {
                    // AppKit polls the physical button during long drags. A posted
                    // NSEvent cannot hold it across the server round trip.
                    let drag = |position| PlatformInput::MouseMove(MouseMoveEvent {
                        position, pressed_button: Some(MouseButton::Left), modifiers: Default::default(),
                    });
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(25),
                        "Session-hover join stalled at {stage} in {} with tab {:?} and drag {:?}", ui.workspace, ui.tab, ui.dragging_tab);
                    if !ui.workspace_topology_ready || ui.tab.is_none() || ui.frames.is_empty() { return Ok(false); }
                    match stage {
                        0 => {
                            win.activate_window();
                            ui.show_sessions(cx);
                            initial_workspace = ui.workspace.clone();
                            ui.perform(Action::NewSession, cx)?;
                            stage = 1;
                        }
                        1 if ui.workspace != initial_workspace => {
                            ui.perform(Action::NewTab, cx)?;
                            stage = 2;
                        }
                        2 if ui.state.tabs.len() == 2 && ui.session_flight.is_none()
                            && ui.created_tab.is_none() && !ui.workspace_edit_pending()
                            && !ui.tab_motion.active(Instant::now()) => {
                            let Some(pane) = ui.pane else { return Ok(false) };
                            let Some(at) = ui.tab_hit_bounds.borrow().iter().find(|(id, _)| Some(*id) == ui.tab)
                                .map(|(_, bounds)| bounds.center()) else { return Ok(false) };
                            if hover_aim != Some(at) {
                                hover_aim = Some(at);
                                hover_steady = 0;
                            }
                            hover_steady += 1;
                            if hover_steady < 3 { return Ok(false); }
                            initial_tab = ui.tab;
                            initial_pane = Some(pane);
                            win.defer(cx, move |w, cx| {
                                w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                                    position: at, button: MouseButton::Left, click_count: 1, ..Default::default()
                                }), cx);
                                w.dispatch_event(drag(at + point(px(14.), px(0.))), cx);
                            });
                            stage = 3;
                        }
                        3 if ui.dragging_tab == initial_tab && cx.has_active_drag() => {
                            let key = mod_panel::session_row_key(ui.session_group(), &initial_workspace);
                            let Some(row) = ui.mod_panels.borrow().hit_center(1, &key) else { return Ok(false) };
                            win.defer(cx, move |w, cx| { w.dispatch_event(drag(row), cx); });
                            stage = 4;
                        }
                        4 if ui.workspace == initial_workspace && ui.tab != initial_tab => {
                            anyhow::ensure!(ui.dragging_tab == initial_tab && cx.has_active_drag() && ui.tab_strip.carried.is_some(), "Session switch lost the carried tab, active={} pressed={} switches={:?}",
                                cx.has_active_drag(), ui.tab_press.is_some(), ui.drag_switches);
                            let at = point(win.viewport_size().width * 0.5, win.viewport_size().height * 0.5);
                            win.defer(cx, move |w, cx| {
                                w.dispatch_event(drag(at), cx);
                                w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                                    position: at, button: MouseButton::Left, click_count: 1, ..Default::default()
                                }), cx);
                            });
                            stage = 5;
                        }
                        5 if ui.state.layout.tabs.get(&ui.tab.unwrap()).is_some_and(|layout|
                            layout.windows.len() >= 2 && layout.window(&pane_id::address(initial_pane.unwrap())).is_some()
                        ) => return Ok(true),
                        _ => {}
                    }
                    return Ok(false);
                }
                if cancel_hover {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(20), "Canceled session hover stalled at {stage} in {}", ui.workspace);
                    if ui.tab.is_none() || ui.pane.is_none() || ui.frames.is_empty() || !ui.workspace_requests.is_empty() {
                        return Ok(false);
                    }
                    match stage {
                        0 => {
                            initial_workspace = ui.workspace.clone();
                            ui.perform(Action::NewSession, cx)?;
                            stage = 1;
                        }
                        1 if ui.workspace != initial_workspace => {
                            initial_tab = ui.tab;
                            initial_pane = ui.pane;
                            ui.preview_tab_session(initial_workspace.clone())?;
                            // Release before a server event can reach the UI.
                            ui.restore_tab_drag_previews(cx);
                            stage = 2;
                        }
                        2 if ui.drag_switches.is_empty() => {
                            anyhow::ensure!(ui.workspace != initial_workspace && ui.tab == initial_tab && ui.pane == initial_pane,
                                "Canceled hover settled in {} on {:?}/{:?}", ui.workspace, ui.tab, ui.pane);
                            return Ok(true);
                        }
                        _ => {}
                    }
                    return Ok(false);
                }
                #[cfg(target_os = "macos")]
                if editor_ime {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "editor IME stalled at {stage}, latest {:?}", ui.messages.latest());
                    let Some(tab) = ui.tab else { return Ok(false) };
                    match stage {
                        0 if !ui.frames.is_empty() => {
                            ui.session_defaults();
                            ui.replace_and_mark_text_in_range(None, "한", Some(1..1), win, cx);
                            ui.editor_key(&Keystroke::parse("tab")?, input::KeyAction::Press, win, cx)?;
                            ui.editor_key(&Keystroke::parse("shift-tab")?, input::KeyAction::Press, win, cx)?;
                            anyhow::ensure!(ui.editor.as_ref().is_some_and(|e| e.text == "한"), "field switch lost its marked syllable");
                            ui.replace_and_mark_text_in_range(None, "글", Some(1..1), win, cx);
                            ui.editor_key(&Keystroke::parse("enter")?, input::KeyAction::Press, win, cx)?;
                            anyhow::ensure!(ui.editor.as_ref().is_some_and(|e| e.text == "글"), "Return submitted the dialog or inserted a newline");
                            ui.replace_and_mark_text_in_range(None, "취소", None, win, cx);
                            ui.editor_key(&Keystroke::parse("escape")?, input::KeyAction::Press, win, cx)?;
                            anyhow::ensure!(ui.editor.as_ref().is_some_and(|e| e.text == "글") && ui.composition.text.is_empty(), "Escape closed the dialog or committed canceled text");
                            ui.start_rename(WorkspaceTarget::Tab(tab));
                            ui.replace_and_mark_text_in_range(None, "한글 제목", None, win, cx);
                            win.defer(cx, |win, cx| { win.refresh(); win.draw(cx).clear(cx); });
                            stage = 1;
                        }
                        1 => {
                            if editor_button_ready(ui, win, cx, "submit-editor", &mut editor_aim)? {
                                stage = 2;
                            }
                        }
                        2 if ui.titles.get(&tab).is_some_and(|t| t == "한글 제목") => return Ok(true),
                        _ => {}
                    }
                    return Ok(false);
                }
                #[cfg(target_os = "macos")]
                if mod_drag {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15),
                        "panel drag stalled at {stage}, latest {:?}, aimed at {:?}, handle now {:?}, table {}",
                        ui.messages.latest(), mod_drag_aim,
                        ui.mod_panels.borrow().hit_center(mod_panel::RESOURCE_MONITOR, "resize-title"),
                        ui.mod_panels.borrow().resource_table_state());
                    match stage {
                        0 if !ui.frames.is_empty() => {
                            ui.open_palette("ResourceMonitor".into(), cx);
                            ui.palette_key(&Keystroke::parse("enter").unwrap(), input::KeyAction::Press, cx)?;
                            stage = 1;
                        }
                        1 => {
                            let panels = ui.mod_panels.borrow();
                            let index = mod_panel::RESOURCE_MONITOR;
                            if let (Some(at), Some(title)) = (panels.hit_center(index, "resize-title"), panels.hit_rect(index, "col-title")) {
                                // The opened dock and its table settle over a few frames: the
                                // panel's size reaches the mod, which widens its title column.
                                // A press aimed at an earlier frame lands off the handle (in the
                                // rows, whose release ends no resize). Aim once the handle and
                                // the panel held still for three drawn frames.
                                let bounds = panels.measured_bounds(index);
                                let still = match mod_drag_aim {
                                    Some((was, was_bounds, frames)) if was == at && was_bounds == bounds => frames.saturating_add(1),
                                    _ => 0,
                                };
                                mod_drag_aim = Some((at, bounds, still));
                                if still >= 2 && ui.docks.slide.is_none() {
                                    expected_title_width = (f64::from(f32::from(title.size.width)) + 48.).round();
                                    let outside = point(at.x + px(48.), bounds.top() - px(30.));
                                    mouse_gesture(at, outside, 1, false, win, cx);
                                    stage = 2;
                                }
                            }
                        }
                        2 => {
                            let panels = ui.mod_panels.borrow();
                            let table = panels.resource_table_state();
                            if let Some(width) = table["widths"]["title"].as_f64() {
                                anyhow::ensure!((width - expected_title_width).abs() <= 1., "drag ended at {width}, expected {expected_title_width}");
                                println!("Resource Monitor committed column width {} after a drag and release outside its panel.", table["widths"]["title"]);
                                return Ok(true);
                            }
                        }
                        _ => {}
                    }
                    if stage <= 1 {
                        win.defer(cx, |win, cx| { win.refresh(); win.draw(cx).clear(cx); });
                    }
                    return Ok(false);
                }
                #[cfg(any(debug_assertions, feature = "terminal-bench"))]
                if let Some(trial) = &mut mod_overlay {
                    return trial.step(ui, win, cx);
                }
                if mod_timer {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(10), "mod timer smoke stalled at {stage}, panes {}, latest {:?}", ui.frames.len(), ui.messages.latest());
                    match stage {
                        0 if ui.frames.len() == 1 && ui.tab.is_some() => {
                            ui.docks.hidden = true;
                            ui.install_mod_timer_probe()?;
                            // An occluded smoke window needs one real paint to mount its mods.
                            win.defer(cx, |win, cx| {
                                win.refresh();
                                win.draw(cx).clear(cx);
                            });
                            stage = 1;
                        }
                        1 if ui.frames.len() >= 2 => stage = 2,
                        2 if ui.frames.len() == 3 && ui.docks.hidden => return Ok(true),
                        _ => {}
                    }
                    return Ok(false);
                }
                if let Some(trial) = &mut key_save {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Key save replay timed out");
                    return trial.step(cx);
                }
                if let Some(trial) = &mut strip_close {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(25), "page strip close replay timed out: {trial:?}");
                    return trial.step(ui, win, cx);
                }
                if let Some(trial) = &mut flight_windows {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(20), "window flight replay timed out");
                    return trial.step(ui, win, cx);
                }
                if let Some(trial) = &mut access_reconnect {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Remote Access reconnect replay timed out");
                    return trial.step(ui, cx);
                }
                if credential_validation { ui.replay_credential_validation(cx)?; return Ok(true); }
                if let Some(trial) = &mut font_ownership { return trial.step(ui, cx); }
                if pending_font {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "font reply stalled: {:?}", ui.messages.latest());
                    if stage == 0 && ui.font_config.is_object() && ui.workspace_topology_ready {
                        ui.smoke_pending_font(win, cx)?;
                        stage = 1;
                    }
                    return Ok(stage == 1 && ui.editor.is_none());
                }
                if let Some(trial) = &mut filetree_editor {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(30), "filetree close stalled at {trial:?}: {:?}", ui.messages.latest());
                    return trial.step(ui, cx);
                }
                if attachment_trial {
                    use anyhow::Context as _;
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(20), "partial upload stalled at stage {stage}");
                    let root = PathBuf::from(std::env::var_os("GFT_TEST_UPLOAD_DIR").context("missing upload fixture")?);
                    if stage == 0 && ui.workspace_topology_ready && !ui.connection.client.is_remote()
                        && let Some(pane) = ui.pane
                        && root.join(format!("ready-{pane}")).is_file()
                    {
                        let previous_meta = ui.metadata.get(&pane).cloned();
                        let paths = vec![PathBuf::from("/fixture/한글 O'Brien.png"), PathBuf::from("/fixture/a directory")];
                        if let Some(obj) = ui.metadata.entry(pane).or_insert_with(|| json!({})).as_object_mut() {
                            obj.insert("shell".into(), json!("/bin/zsh"));
                        }
                        ui.paste_file_paths(pane, paths.clone(), cx)?;
                        anyhow::ensure!(ui.staged_drops.is_empty(), "Local POSIX paths must not stage files");
                        ui.connection.client.input(SessionId(pane), b"LOCAL_POSIX\n")?;

                        if let Some(obj) = ui.metadata.entry(pane).or_insert_with(|| json!({})).as_object_mut() {
                            obj.insert("shell".into(), json!(r"C:\Program Files\PowerShell\7\pwsh.exe"));
                        }
                        ui.paste_file_paths(pane, paths, cx)?;
                        anyhow::ensure!(ui.staged_drops.is_empty(), "Local PowerShell paths must not stage files");
                        ui.connection.client.input(SessionId(pane), b"LOCAL_PWSH\n")?;

                        anyhow::ensure!(
                            ui.paste_file_paths(pane, vec![PathBuf::from("/fixture/unsafe\nfile")], cx).is_err(),
                            "Unsafe local filename must not inject Enter"
                        );
                        anyhow::ensure!(ui.staged_drops.is_empty(), "Rejected path must not stage files");
                        match previous_meta {
                            Some(meta) => { ui.metadata.insert(pane, meta); }
                            None => { ui.metadata.remove(&pane); }
                        }
                        stage = 1;
                        return Ok(false);
                    }
                    if stage == 1 && root.join("local-posix").is_file() && root.join("local-pwsh").is_file() {
                        let entries = remote_launch::prepare(&std::env::args().collect::<Vec<_>>()).context("missing remote fixture")?;
                        remote_launch::present_with(handle, entries, servers::prompt_code_required, cx);
                        stage = 2;
                        return Ok(false);
                    }
                    if stage == 2 && ui.workspace_topology_ready && ui.connection.client.is_remote()
                        && ui.workspace == std::env::var("GFT_TEST_UPLOAD_SESSION")?
                        && let Some(pane) = ui.pane
                        && root.join(format!("ready-{pane}")).is_file()
                    {
                        anyhow::ensure!(!ui.toasts.active(), "Unexpected toast before failed upload batch");
                        ui.paste_file_paths(pane, vec![root.join("missing-only")], cx)?;
                        // A second drop while an upload is active must be ignored.
                        ui.paste_file_paths(pane, vec![root.join("valid.txt")], cx)?;
                        ui.paste_text(pane, "DO_NOT_SUBMIT".into())?;
                        ui.upload_input.input(&mut ui.connection.client, pane, b"DO_NOT_SUBMIT\n")?;
                        stage = 3;
                        return Ok(false);
                    }
                    if stage == 3 && ui.toasts.active() {
                        failed_upload_at = Some(Instant::now());
                        stage = 4;
                        return Ok(false);
                    }
                    if stage == 4 && failed_upload_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(250))
                        && let Some(pane) = ui.pane
                    {
                        anyhow::ensure!(!root.join("received").exists(), "Failed upload flushed queued input or accepted duplicate drop");
                        ui.paste_file_paths(pane, vec![root.join("missing"), root.join("first.txt"), root.join("valid.txt")], cx)?;
                        ui.paste_text(pane, "queued-paste".into())?;
                        ui.upload_input.input(&mut ui.connection.client, pane, b"queued-input\n")?;
                        stage = 5;
                    }
                    return Ok(stage == 5 && root.join("received").is_file());
                }
                if let Some(err) = ui.messages.latest() {
                    anyhow::bail!("step {stage} (filetree phase {filetree_phase}): {err}");
                }
                #[cfg(target_os="macos")]
                if env_defaults {
                    anyhow::ensure!(start.elapsed()<Duration::from_secs(30), "session environment timeout at {}", env_trial.phase);
                    return env_trial.step(ui, win, cx);
                }
                #[cfg(target_os="macos")]
                if mouse_binding {
                    anyhow::ensure!(start.elapsed()<Duration::from_secs(30),"mouse binding timeout phase {stage}");
                    return mouse_binding::step(&mut stage,ui,win,cx);
                }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut scroll_speed {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(30), "scroll speed smoke timed out");
                    return trial.step(ui, win, cx);
                }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut agent_keys { return trial.step(ui, win); }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut physics_menu {
                    anyhow::ensure!(start.elapsed()<Duration::from_secs(30), "physics menu timed out at phase {}",trial.phase);
                    return trial.step(ui,win,cx);
                }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut stash_drop {
                    anyhow::ensure!(start.elapsed()<Duration::from_secs(180), "stash drop timed out at phase {}", trial.phase);
                    return trial.step(ui,win,cx);
                }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut wire_menu { return trial.step(ui, win, cx); }
                #[cfg(target_os="macos")]
                if let Some(trial) = &mut sessions_window {
                    anyhow::ensure!(start.elapsed()<Duration::from_secs(45),"Sessions phase {} timed out in {}: palette={} owner_active={} focused={} windows={}",trial.phase,ui.workspace,ui.palette.open,win.is_window_active(),ui.focus.is_focused(win),cx.windows().len());
                    return trial.step(ui,win,cx);
                }
                if links {
                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "terminal link step {stage} timed out, {}", links::link_diagnostics(ui, cx));
                    let previous = stage;
                    let done = link_step(&mut stage, ui, win, cx)?;
                    if previous != stage { start = Instant::now(); println!("Terminal link step {previous} passed"); }
                    return Ok(done);
                }
                let progress=(stage,resource_phase,filetree_phase,zoom_phase,status_phase,notice_phase);
                #[cfg(any(target_os="macos",target_os="linux"))]
                let progress = (progress, js_phase);
                if last_progress.replace(progress)!=Some(progress){start=Instant::now();}
                #[cfg(any(target_os="macos",target_os="linux"))]
                if stage == 9 && start.elapsed() >= Duration::from_secs(60) {
                    anyhow::bail!("Pane drop stalled at {tile_drop:?}, pane rects {:?}, pending {:?}, moving {}, switching {}, edits {}, area ticket {}, graph open {}, pan phase {pan_phase}",
                        ui.pane_rects, ui.pending_drop.as_ref().map(|drop| (drop.tab, drop.revision)), ui.drop_motion.is_some(),
                        ui.switching_camera(), ui.workspace_edit_pending(), ui.main_size.ticket.is_some(), ui.graph.open);
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if resource_phase == 3 && start.elapsed() >= Duration::from_secs(60)
                    && let Some((top, bottom)) = last_redock_heights
                {
                    anyhow::bail!("timed out at step {stage} (resource phase 3): edges[2]={top}, edges[3]={bottom}; expected top == 0 and bottom > 200");
                }
                if stage == 1 && !tab_close_only && start.elapsed() >= Duration::from_secs(60) {
                    let observed: Vec<_> = ui.frames.iter().map(|(id, frame)| {
                        let mut rows: Vec<_> = frame.lines.iter().rev().filter_map(|line| {
                            let text: String = line.iter().map(|cell| cell.2.as_str()).collect();
                            let text = text.trim();
                            (!text.is_empty()).then(|| text.to_owned())
                        }).take(4).collect();
                        rows.reverse();
                        (id, rows)
                    }).collect();
                    anyhow::bail!("timed out at step 1: expected a trimmed terminal row equal to {ECHO_OUTPUT:?}, last nonempty rows by pane {observed:?}");
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if stage == 2 && pointer_available && !tab_close_only && start.elapsed() >= Duration::from_secs(60) {
                    let probe = cx.try_global::<HeaderButtonProbe>();
                    anyhow::bail!("timed out at step 2: tabs {}, frames {}, active tab {:?}, last tab {:?}, target header {:?}, hovered header {:?}, rendered split center {:?}, title {:?}, fitting {}",
                        ui.state.order.len(), ui.frames.len(), ui.tab, ui.state.order.last(),
                        probe.map(|p| p.pane), ui.hovered_header, probe.and_then(|p| p.center.get()), probe.and_then(|p| p.title.get()), ui.fit_motion.is_some());
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if stage == 68 && start.elapsed() >= Duration::from_secs(60) {
                    anyhow::bail!("Tab reorder stalled, moving {renamed_tab}, order {:?}, slots {:?}, dragging {:?}, target {:?}, pending {}, message {:?}",ui.state.order,ui.tab_hit_bounds.borrow(),ui.dragging_tab,ui.tab_drag.target,ui.workspace_edit_pending(),ui.messages.latest());
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if stage == 3 && header_click.is_some_and(|at| at.elapsed() > Duration::from_secs(5)) {
                    anyhow::bail!("Split and fit replay stalled after {fit_clicks} double-clicks: frames {:?}, pane {:?}, hovered {:?}, fitting {}, viewport {:?}, framing {:?}, navigation {:?}",
                        ui.frames.keys().collect::<Vec<_>>(), ui.pane, ui.hovered_header, ui.fit_motion.is_some(), win.viewport_size(), ui.framing, ui.navigation);
                }
                if stage == 3 && !tab_close_only && start.elapsed() >= Duration::from_secs(60) {
                    let panels = ui.tab.and_then(|tab| ui.state.layout.tabs.get(&tab))
                        .map(|layout| layout.windows.iter().map(|w| w.key.as_str()).collect::<Vec<_>>());
                    anyhow::bail!("timed out at step 3: active tab {:?}, workspace_state revision {}, tab panels {panels:?}, subscribed {:?}, frames {:?}, hovered header {:?}",
                        ui.tab, ui.state.revision, ui.subscribed, ui.frames.keys().collect::<Vec<_>>(), ui.hovered_header);
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if stage == 10 && start.elapsed() >= Duration::from_secs(60) {
                    let edges = ui.connection.client.graph().map(|g| g.edges.iter()
                        .map(|edge| (&edge.from, &edge.from_port, &edge.to, &edge.to_port)).collect::<Vec<_>>());
                    let parent = ui.agent_row_id(graph_nodes[0]);
                    let child = pane_id::address(graph_nodes[1]);
                    let prefix = if matches!(agent_dock.phase, 2 | 3) { "ag-sub-" } else { "sub-" };
                    let panels = ui.mod_panels.borrow();
                    let parent_hit = panels.hit_center(0, &format!("ag-{parent}")).is_some();
                    let child_hit = panels.hit_center(0, &format!("{prefix}{parent}|{child}")).is_some();
                    anyhow::bail!("timed out at step 10: graph trial for panes {graph_nodes:?}, observed {edges:?}; graph open {}, agent dock phase {}, row hits (parent {parent_hit}, child {child_hit}), focused pane {:?}, route phase {route_phase}, reconnect phase {reconnect_phase}, history phase {history_phase}, mute phase {mute_phase}, selected {:?}, menu {:?}, port choice {:?}", ui.graph.open, agent_dock.phase, ui.pane, ui.graph.selected_reroutes, ui.graph.reroute_menu, ui.graph.port_choice);
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if pointer_available && js_phase < 4 && start.elapsed() >= Duration::from_secs(60) {
                    let group = ui.session_group();
                    let panels = ui.mod_panels.borrow();
                    anyhow::bail!("Sessions fold stalled at phase {js_phase}, row {:?}, server {:?}, new session {:?}, dock slide {}, frames {}",
                        panels.hit_center(1, &mod_panel::session_row_key(group,&ui.workspace)), panels.hit_center(1, &format!("server-{group}")),
                        panels.hit_center(1, &format!("new-{group}")), ui.docks.slide.is_some(), ui.frames.len());
                }
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(60),
                    "timed out at step {stage} (focus {focus_trial:?}, shell probe {shell_probe_sent}, select all {select_all_phase}, rename {browser_rename_started}, chooser phase {chooser_phase}, resource phase {resource_phase}, filetree phase {filetree_phase}, zoom phase {zoom_phase}, status phase {status_phase}, notice phase {notice_phase}, dismissed {dismissed_upload}); tabs {}, panes {}, frames {}, find result {:?}, page state {:?}",
                    ui.state.order.len(),
                    ui.subscribed.len(),
                    ui.frames.len(), ui.pane.and_then(|id|ui.metadata.get(&id)).map(|p|&p["state"]["findResult"]),ui.pane.and_then(|id|ui.metadata.get(&id)).map(|p| (&p["state"]["previewSize"],&p["state"]["renderScale"],&p["state"]["contextMenu"],&p["state"]["tabs"][0]["title"]))
                );
                'preflight: {
                if last_session_only { break 'preflight; }
                #[cfg(target_os="macos")]
                if gpu_test && !chromium {
                    // Exercise the stream without the unrelated workspace and dock trials.
                    match stage {
                        0 if ui.pane.is_some() && !ui.frames.is_empty()=>{
                            ui.perform(Action::NewChromium,cx)?;
                            stage=1;
                            return Ok(false);
                        }
                        0=>return Ok(false),
                        1=>{
                            let Some(id)=ui.pane.filter(|id|*id>=pane_id::CHROMIUM_BASE) else{return Ok(false)};
                            if browser_tabs(ui).len()!=1 {return Ok(false);}
                            ui.browser_command(id,"tab-navigate",json!({"text":gpu_fixture()?}),cx)?;
                            stage=22;
                            return Ok(false);
                        }
                        _=>break 'preflight,
                    }
                }
                #[cfg(target_os = "macos")]
                if std::env::var_os("GRAFFITTY_TEST_PANE_STRIP").is_some() {
                    win.set_window_title("Flat 2D fixture");
                    return pane_strip_step(&mut strip_stage,ui,win,cx);
                }
                #[cfg(target_os = "macos")]
                if std::env::var_os("GRAFFITTY_TEST_GRAPH_PORTS").is_some() {
                    win.set_window_title("Flat 2D fixture");
                    return graph_ports_step(&mut port_stage, ui, win, cx);
                }
                #[cfg(target_os = "macos")]
                if std::env::var_os("GRAFFITTY_TEST_SESSIONS_PANEL").is_some() {
                    win.set_window_title("Flat 2D fixture");
                    return session_trial.step(ui, win, cx, true);
                }
                #[cfg(target_os = "macos")]
                if std::env::var_os("GRAFFITTY_TEST_AGENTS_PANEL").is_some() {
                    win.set_window_title("Flat 2D fixture");
                    if ui.frames.len() != 2 { return Ok(false); }
                    let ids: Vec<_> = ui.frames.keys().copied().collect();
                    return agent_dock.step(ui, win, cx, ids[0], ids[1]);
                }
                if tab_close_only {
                    if start.elapsed() >= Duration::from_secs(12) {
                        let expected = match stage {
                            0 => "a terminal frame before opening Chromium",
                            1 => "a browser frame with one page",
                            2 => "a selected second page and a settled inactive close button",
                            3 => "the surviving page and its settled close button",
                            4 => "last-page close confirmation",
                            _ => "Escape to dismiss confirmation and preserve the selected page",
                        };
                        let strip = ui.pane.map(|id| browser_tabs::with_strip(ui.strip_owner, id, |s| (s.viewport, s.tab_width, s.active(Instant::now()))));
                        let target = cx.try_global::<BrowserCloseProbe>()
                            .map(|p| (p.pane, p.page, p.hovered, p.bounds.get()));
                        anyhow::bail!("Browser close stage {stage} timed out waiting for {expected}, pane {:?}, pages {}, close probe {target:?}, strip {strip:?}, touch {}, fit {}, confirming {}",
                            ui.pane, browser_tabs(ui).len(), ui.touch.enabled, ui.fit_motion.is_some(), ui.pending_close.is_some());
                    }
                    match stage {
                        0 if ui.pane.is_some() && !ui.frames.is_empty() => {
                            ui.perform(Action::NewChromium, cx)?;
                        }
                        1 if !ui.browsers.is_empty() => {
                            let id = *ui.browsers.keys().next().unwrap();
                            ui.pane = Some(id);
                            if browser_tabs(ui).len() != 1 { return Ok(false); }
                            ui.browser_command(id, "tab-new", json!({}), cx)?;
                        }
                        2 if browser_tabs(ui).len() == 2 && browser_tabs(ui)[1]["selected"] == true => {
                            // Narrow strips intentionally hide the inactive close control.
                            let Some(pane) = ui.pane else { return Ok(false) };
                            let width = browser_tabs::with_strip(ui.strip_owner, pane, |s| s.tab_width);
                            if width < graffitty_scene_core::tab_strip::CHROMIUM_NARROW_WIDTH && !close_expansion_requested
                                && ui.fit_motion.is_none() && !ui.workspace_edit_pending() {
                                println!("Expanding narrow Chromium fixture at {width} pt per tab");
                                ui.perform(Action::ExpandPaneToMainView, cx)?;
                                close_expansion_requested = true;
                                return Ok(false);
                            }
                            if close_expansion_requested && (ui.expansion.raised() != Some(pane) || ui.workspace_edit_pending()) { return Ok(false); }
                            surviving_page = browser_tabs(ui)[1]["id"].as_u64();
                            if !click_first_browser_close(ui, win, cx)? { return Ok(false); }
                        }
                        3 if browser_tabs(ui).len() == 1 => {
                            anyhow::ensure!(browser_tabs(ui)[0]["id"].as_u64() == surviving_page &&
                                browser_tabs(ui)[0]["selected"] == true, "The selected browser tab changed");
                            if !click_first_browser_close(ui, win, cx)? { return Ok(false); }
                        }
                        4 if matches!(ui.pending_close, Some(close::Target::Workspace(WorkspaceTarget::Pane(id))) if Some(id) == ui.pane) => {
                            win.defer(cx, |win,cx| { win.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx); });
                        }
                        5 if ui.pending_close.is_none() && browser_tabs(ui).len() == 1 => {
                            anyhow::ensure!(browser_tabs(ui)[0]["id"].as_u64() == surviving_page &&
                                browser_tabs(ui)[0]["selected"] == true, "Cancel changed the surviving browser page");
                            return Ok(true);
                        }
                        _ => return Ok(false),
                    }
                    stage += 1;
                    cx.notify();
                    return Ok(false);
                }
                if split_fit_only && stage == 0 {
                    anyhow::ensure!(pointer_available, "Split and fit requires native pointer events");
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    { js_phase=4; }
                    resource_phase=9; filetree_phase=5;
                    status_phase=5; zoom_phase=3; pane_menu_phase=3; notice_phase=5;
                    if ui.main_size.ticket.is_some() || ui.painted_tab.is_none() || !ui.workspace_topology_ready {
                        return Ok(false);
                    }
                }
                if drop_only && stage == 0 {
                    anyhow::ensure!(pointer_available,"Pane-drop verification requires native pointer events");
                    if ui.pane.is_some() && !ui.frames.is_empty() && ui.main_size.ticket.is_none() && start.elapsed() > Duration::from_millis(500) {
                        ui.perform(Action::NewPaneRight,cx)?;
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        {js_phase=4;}
                        resource_phase=9; filetree_phase=5;
                        status_phase=5; zoom_phase=3; pane_menu_phase=3; notice_phase=5;
                        stage=9;
                    }
                    return Ok(false);
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if pointer_available && js_phase<4 && !ui.frames.is_empty() {
                    let group=ui.session_group();
                    let row=mod_panel::session_row_key(group,&ui.workspace);
                    let new_session=format!("new-{group}");
                    let server=format!("server-{group}");
                    let hit=|key:&str|ui.mod_panels.borrow().hit_center(1,key);
                    match js_phase {
                        0 if hit(&row).is_some()=>{
                            let prefs=ui.docks.preferences();
                            dock_defaults=Some(prefs);
                            if hit(&new_session).is_none() { ui.docks.toggle_width(0); }
                            js_phase=1;
                        }
                        1 | 2 if hit(&new_session).is_some() && hit(&row).is_some() == (js_phase == 1) => {
                            // The header can keep shrinking after the dock slide finishes.
                            // Aim at its leading icon, away from the nested New Session button.
                            let header = ui.mod_panels.borrow().hit_rect(1, &server)
                                .ok_or_else(|| anyhow::anyhow!("Sessions group header missing"))?;
                            if ui.docks.slide.is_some() || session_aim.is_none_or(|(last, _)| last != header) {
                                session_aim = Some((header, Instant::now()));
                            } else if session_aim.is_some_and(|(_, since)| since.elapsed() >= Duration::from_millis(150)) {
                                let p = point(header.left() + px(12.), header.center().y);
                                session_aim = None;
                                println!("Sessions header phase {js_phase} at {p:?}");
                                pointer_gesture(p,p,1,win,cx);
                                js_phase += 1;
                            }
                        }
                        3 if hit(&row).is_some()=>{
                            ui.restore_docks(dock_defaults.as_ref().unwrap(),win,cx);
                            println!("Shared Sessions main.js switched from compact to expanded and folded and reopened its live rows on native clicks.");
                            js_phase=4;
                        }
                        _=>{}
                    }
                    cx.notify();return Ok(false);
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if pointer_available && resource_phase < 9 && !ui.frames.is_empty() {
                    let w=f32::from(win.viewport_size().width);
                    let h=f32::from(win.viewport_size().height);
                    let edges=ui.docks.insets(w,h-ui.tab_bar_height());
                    if resource_phase == 3 {
                        last_redock_heights = Some((edges[2], edges[3]));
                    }
                    match resource_phase {
                        0=>{
                            dock_defaults=Some(ui.docks.preferences());
                            ui.open_palette("ResourceMonitor".into(),cx);
                            ui.palette_key(&Keystroke::parse("enter").unwrap(),input::KeyAction::Press,cx)?;
                            resource_phase=1;
                        }
                        1 if edges[3]>200. && !ui.resource_samples.is_empty()=>{
                            let panels=ui.mod_panels.borrow();
                            let hit=|key| panels.hit_center(mod_panel::RESOURCE_MONITOR,key);
                            let (Some(title),Some(resize),Some(pane))=(hit("col-title"),hit("resize-title"),hit("col-pane")) else { return Ok(false); };
                            let table=panels.resource_table_state();
                            drop(panels);
                            match column_phase {
                                0=>{pointer_gesture(title,title,1,win,cx);column_phase=1;return Ok(false);}
                                1 if table["sort"]["column"]=="title" && table["sort"]["dir"]=="asc"=>{pointer_gesture(resize,resize+point(px(32.),px(0.)),1,win,cx);column_phase=2;return Ok(false);}
                                2 if table["widths"]["title"].as_f64().unwrap_or_default()>200.=>{pointer_gesture(title,pane+point(px(8.),px(0.)),1,win,cx);column_phase=3;return Ok(false);}
                                3 if table["order"][0]=="pane"=>println!("Resource Monitor pointer input sorted, resized, and reordered columns."),
                                _=>return Ok(false)
                            }
                            let x=px(w/2.);
                            pointer_gesture(point(x,px(h-edges[3]+12.)),point(x,px(ui.tab_bar_height()+3.)),1,win,cx);
                            resource_phase=2;
                        }
                        2 if edges[2]>100. && edges[3]<50.=>{
                            let x=px(w/2.);
                            pointer_gesture(point(x,px(ui.tab_bar_height()+17.)),point(x,px(h-4.)),1,win,cx);
                            resource_phase=3;
                        }
                        3 if edges[3]>200. && edges[2]==0.=>{
                            // Pane Status may already be open in the compact sidebar.
                            if ui.docks.panel_visible(2) { ui.toggle_panel(2,cx); }
                            ui.open_palette("PaneStatus".into(),cx);
                            ui.palette_key(&Keystroke::parse("enter").unwrap(),input::KeyAction::Press,cx)?;
                            resource_phase=4;
                        }
                        4 if ui.docks.panel_visible(2)
                            && ui.pane.is_some_and(|p|ui.resource_samples.contains_key(&p))
                            && ["readout","compact"].iter().any(|key| ui.mod_panels.borrow().hit_center(mod_panel::PANE_STATUS,key).is_some())=>{
                            ui.restore_docks(dock_defaults.as_ref().unwrap(),win,cx);
                            println!("Resource Monitor received server samples and redocked at the top and bottom. Pane Status opened with a sample for the focused pane.");
                            use graffitty_client_config::mods::Side;
                            test_mods=Some(ui.settings.mods.clone());
                            for (name,place) in [("agents",Side::Top),("sessions",Side::Bottom)] {
                                let spec=ui.settings.mods.get_mut(name).unwrap();
                                anyhow::ensure!(spec.sides.as_ref().is_some_and(|s|!s.contains(&place)),"Default mod permits an unexpected edge");
                                spec.sides=Some(vec![Side::Left,Side::Right,Side::Top,Side::Bottom]);
                                spec.place=Some(place);
                                spec.open=Some(true);
                            }
                            ui.docks=dock::DockLayout::new(&ui.settings,ui.touch.enabled);
                            resource_phase=5;
                        }
                        5 if edges[2]>100. && edges[3]>100.=>{
                            let x=px(w/2.);
                            pointer_gesture(point(x,px(ui.tab_bar_height()+17.)),point(x,px(h-4.)),1,win,cx);
                            resource_phase=6;
                        }
                        6 if edges[2]==0.=>{
                            // Sessions was first in the bottom row before Agents joined it.
                            let x=px(w/4.);
                            pointer_gesture(point(x,px(h-edges[3]+12.)),point(x,px(ui.tab_bar_height()+3.)),1,win,cx);
                            resource_phase=7;
                        }
                        7 if edges[2]>100.=>{
                            let prefs=ui.docks.preferences();
                            let saved=serde_json::to_value(&prefs)?;
                            let columns=&saved["columns"];
                            let contains=|side:usize,name:&str| columns[side].as_array().is_some_and(|keys|
                                keys.contains(&json!(graffitty_client_config::mods::persistence_key(name))));
                            anyhow::ensure!(contains(2,"sessions") && contains(3,"agents")
                                && !contains(2,"agents") && !contains(3,"sessions"),
                                "Dock drag did not exchange Agents and Sessions: {columns}");
                            ui.restore_docks(&prefs,win,cx);
                            resource_phase=8;
                        }
                        8 if edges[2]>100. && edges[3]>100.=>{
                            ui.settings.mods=test_mods.take().unwrap();
                            ui.restore_docks(dock_defaults.as_ref().unwrap(),win,cx);
                            println!("With four edges configured, Agents dragged from top to bottom and Sessions from bottom to top. Restoring their panel layout preserved both positions.");
                            resource_phase=9;
                        }
                        _=>{}
                    }
                    cx.notify();
                    return Ok(false);
                }
                if filetree_phase<5 && !ui.frames.is_empty() {
                    let tree=ui.metadata.iter().find_map(|(&id,m)|m["filetree"].is_object().then_some(id));
                    match filetree_phase {
                        0=>{filetree_owner=ui.pane;ui.perform(Action::ToggleFiletree,cx)?;filetree_phase=1;}
                        1 if ui.filetree.is_none() && tree.is_some_and(|id|ui.frames.contains_key(&id))=>{
                            anyhow::ensure!(ui.pane==filetree_owner,"Opening the filetree moved terminal focus");
                            ui.perform(Action::ToggleFiletree,cx)?;filetree_phase=2;
                        }
                        2 if ui.filetree.is_none() && tree.is_none()=>{
                            ui.open_palette("ToggleFiletreeFocus".into(),cx);
                            ui.palette_key(&Keystroke::parse("enter").unwrap(),input::KeyAction::Press,cx)?;
                            filetree_phase=3;
                        }
                        3 if ui.filetree.is_none() && tree.is_some() && ui.pane==tree=>{
                            ui.perform(Action::ToggleFiletreeFocus,cx)?;filetree_phase=4;
                        }
                        4 if ui.filetree.is_none() && tree.is_none() && ui.pane==filetree_owner=>{
                            println!("Bundled Neovim filetree opened beside its terminal with and without focus, rendered its PTY, and returned focus on close.");filetree_phase=5;
                        }
                        _=>{}
                    }
                    cx.notify();
                    return Ok(false);
                }
                #[cfg(any(target_os="macos",target_os="linux"))]
                if pointer_available && status_phase<5 && !ui.frames.is_empty() {
                    let w=f32::from(win.viewport_size().width);
                    let h=f32::from(win.viewport_size().height);
                    let edges=ui.docks.insets(w,h-ui.tab_bar_height());
                    let button=point(px(w-edges[1]-32.),px(h-22.));
                    match status_phase {
                        0=>{
                            original_anchor=Some(ui.touch.anchors[0]);
                            ui.touch.anchors[0]=[1.,0.5];
                            status_phase=1;
                        }
                        1=>{pointer_gesture(button,button,1,win,cx);status_phase=2;}
                        2 if !ui.zoom_enabled()=>{
                            ui.toggle_effect("camera.zoom", cx)?;
                            anyhow::ensure!(ui.zoom_enabled(),"Zoom command did not restore the status switch");
                            let leader=button-point(px(50.),px(0.));
                            pointer_gesture(leader,leader,1,win,cx);
                            status_phase=3;
                        }
                        3 if ui.prefix=>{
                            win.defer(cx,|w,cx|{w.dispatch_keystroke(Keystroke::parse("v").unwrap(),cx);});
                            status_phase=4;
                        }
                        4 if ui.tab_menu.open=>{
                            ui.toggle_tab_menu();
                            println!("Status zoom switch disabled the effect, the palette restored it, and the prefix keycap armed Show All Tabs.");
                            ui.touch.anchors[0]=original_anchor.take().unwrap();
                            status_phase=5;
                        }
                        _=>{}
                    }
                    cx.notify();return Ok(false);
                }
                if zoom_phase<3 && ui.pane.is_some_and(|id|ui.frames.contains_key(&id)) {
                    use graffitty_client_config::config::EffectGroupLimit;
                    let area=ui.state.tabs[&ui.tab.unwrap()].area;
                    let base=ui.base_projection(win,area);
                    ui.advance_typing(win);
                    let projected=ui.sheet_projection(win,area);
                    match zoom_phase {
                        0=>{
                            initial_effects=Some(ui.settings.settings.effects.clone());
                            let fx=ui.settings.settings.effects.get_or_insert_with(Default::default);
                            let camera=fx.camera.get_or_insert_with(Default::default);
                            camera.adaptive_group=Some(BTreeMap::from([("main_view".into(),EffectGroupLimit::Enabled(false))]));
                            camera.adaptive_zoom_in_seconds=Some(0.1);
                            camera.adaptive_zoom_out_seconds=Some(0.1);
                            fx.behavior.get_or_insert_with(Default::default).idle_after=Some(0.4);
                            ui.replace_text_in_range(None," ",win,cx);

                            anyhow::ensure!(ui.advance_typing(win),"Committed input did not arm camera for pane {:?}, modal state {:?}, settings {:?}",ui.pane,(ui.graph.open,ui.geometry.is_some(),ui.tab_menu.open,ui.editor.is_some()),ui.settings.settings.effects);
                            zoom_phase=1;
                        }
                        1 if projected.0>base.0*1.02=>{zoom_phase=2;}
                        2 if base==projected=>{
                            ui.settings.settings.effects=initial_effects.take().unwrap();
                            println!("Committing terminal text enlarged the content and the idle camera returned exactly to the original projection.");
                            zoom_phase=3;
                        }
                        _=>{}
                    }
                    cx.notify();return Ok(false);
                }
                if pointer_available && pane_menu_phase<3 && ui.pane.is_some_and(|id|ui.frames.contains_key(&id)) {
                    let id=ui.pane.unwrap();
                    let area=ui.state.tabs[&ui.tab.unwrap()].area;
                    let rect=ui.pane_rects[&pane_id::address(id)];
                    let (scale,x,y)=ui.sheet_projection(win,area);
                    let header=point(px(x+(rect[0]-area[0]+24.)*scale),px(ui.tab_bar_height()+y+(rect[1]-area[1]+12.)*scale));
                    match pane_menu_phase {
                        0=>{fixture_click(header,MouseButton::Right,win,cx)?;pane_menu_phase=1;}
                        1 if ui.title_context.is_some_and(|(t,_)|t==WorkspaceTarget::Pane(id))=>{
                            fixture_click(header+point(px(25.),px(13.)),MouseButton::Left,win,cx)?;pane_menu_phase=2;
                        }
                        2 if ui.editor.is_some()=>{
                            ui.editor_key(&Keystroke::parse("escape").unwrap(), input::KeyAction::Press, win, cx)?;
                            let sample="dev@fixture:~/a/deliberately/long/directory/한국어.txt";
                            let target=WorkspaceTarget::Pane(id);
                            let (compact,_)=ui.title_layouts.fit(target,sample,None,140.,win);
                            let (wide,_)=ui.title_layouts.fit(target,sample,None,1200.,win);
                            anyhow::ensure!(compact.starts_with('…') && compact.ends_with("한국어.txt") && wide.starts_with("~/"),"The terminal title lost its path suffix or retained the remote prefix");
                            let tab=WorkspaceTarget::Tab(ui.tab.unwrap());
                            let (compact,size)=ui.title_layouts.fit(tab,sample,Some("3"),140.,win);
                            anyhow::ensure!(compact.starts_with("3: …") && compact.ends_with("한국어.txt") && size==12,"The tab path did not keep the ordinal and filename");
                            println!("Pane-title menu and Rename verified. Narrow pane and tab titles kept the Unicode filename and wide panes restored the full path.");
                            pane_menu_phase=3;
                        }
                        _=>{}
                    }
                    cx.notify();return Ok(false);
                }
                if notice_phase<5 && !ui.frames.is_empty() {
                    let progress=cx.try_global::<notifications::History>().and_then(|h|h.uploaded(&upload_id));
                    match notice_phase{
                        0=>{
                            ui.open_palette("Notifications".into(),cx);
                            ui.palette_key(&Keystroke::parse("enter").unwrap(),input::KeyAction::Press,cx)?;
                            anyhow::ensure!(ui.docks.panel_visible(4),"Notification history did not open");
                            ui.request(json!({"type":"rpc","session":ui.pane,"method":"terminal.put","params":{"upload":{"id":upload_id,"name":"notice.txt","size":2,"offset":0,"data":"YQ==","paste":false}}}))?;
                            notice_phase=1;
                        }
                        1 if progress.is_some_and(|p|p.received==1)=>{
                            if pointer_available && !dismissed_upload{
                                anyhow::ensure!(ui.toasts.active(),"No toast for the active upload");
                                // Wait for the toast's slide before clicking its final hit box.
                                if !ui.toasts.first_card_settled() { return Ok(false); }
                                let point=point(win.viewport_size().width-px(39.),px(46.));
                                fixture_click(point,MouseButton::Left,win,cx)?;
                                dismissed_upload=true;
                                return Ok(false);
                            }
                            if dismissed_upload && ui.toasts.active(){return Ok(false);}

                            ui.perform(Action::Notifications,cx)?;
                            ui.request(json!({"type":"rpc","session":ui.pane,"method":"terminal.put","params":{"upload":{"id":upload_id,"name":"notice.txt","size":2,"offset":1,"data":"Yg==","paste":false}}}))?;
                            notice_phase=2;
                        }
                        2 if progress.is_some_and(|p|p.received==2 && matches!(p.state,graffitty_protocol::file_transfer::TransferState::Complete))=>{
                            ui.perform(Action::Notifications,cx)?;
                            cx.default_global::<notifications::History>().clear();
                            ui.perform(Action::Notifications,cx)?;
                            println!("Notification history received both upload chunks, retained completion while closed, reopened, and cleared.");
                            ui.request(json!({"type":"rpc","session":ui.pane,"method":"window.set_title","params":{"title":1}}))?;
                            notice_phase=3;
                        }
                        3 if cx.try_global::<notifications::History>().and_then(|h|h.latest_message()).is_some_and(|(title,reason)|title=="Rename Pane" && !reason.is_empty())=>{
                            ui.perform(Action::Notifications,cx)?;
                            notice_phase=4;
                        }
                        4 if ui.docks.panel_visible(4)=>{
                            cx.default_global::<notifications::History>().clear();
                            ui.perform(Action::Notifications,cx)?;
                            println!("A rejected server rename appeared in notification history with its failure reason.");
                            if dismissed_upload {println!("Dismissing the upload toast preserved the transfer and its completed history card.");}
                            notice_phase=5;
                        }
                        _=>{}
                    }
                    cx.notify();return Ok(false);
                }
                }
                let keys: &[&str] = match stage {
                    0 if !ui.frames.is_empty() => &["e", "c", "h", "o", "space", "g", "p", "u", "i", "9", "8", "enter"],
                    1 if ui.frames.values().any(|f| {
                        f.lines.iter().any(|line| {
                            line.iter()
                                .map(|c| c.2.as_str())
                                .collect::<String>()
                                .trim() == ECHO_OUTPUT
                        })
                    }) =>
                    {
                        if cfg!(target_os = "macos") {
                            &["cmd-t"]
                        } else {
                            &["ctrl-shift-t"]
                        }
                    }
                    2 if ui.state.order.len() == 2
                        && ui.tab == ui.state.order.last().copied()
                        && !ui.frames.is_empty() =>
                    {
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pointer_available {
                            if let Some(probe) = cx.try_global::<HeaderButtonProbe>() {
                                if ui.fit_motion.is_some() { return Ok(false); }
                                if ui.hovered_header != Some(probe.pane) {
                                    if let Some(position) = probe.title.get() {
                                        win.defer(cx, move |win,cx| {
                                            win.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                                                position, pressed_button: None, modifiers: Default::default(),
                                            }), cx);
                                        });
                                    }
                                    return Ok(false);
                                }
                                let Some(button) = probe.center.take() else { cx.notify(); return Ok(false); };
                                if header_aim.replace(button) != Some(button) {
                                    cx.notify();
                                    return Ok(false);
                                }
                                header_aim = None;
                                header_click = Some(Instant::now());
                                println!("Split click: active tab {:?}, hovered pane {}, rendered center {button:?}", ui.tab, probe.pane);
                                cx.remove_global::<HeaderButtonProbe>();
                                pointer_gesture(button,button,1,win,cx);
                                stage += 1;
                                return Ok(false);
                            }
                            if ui.switching_camera() {
                                let before = ui.navigation;
                                let center = point(win.viewport_size().width / 2., win.viewport_size().height / 2.);
                                ui.transform_workspace(1.25, center, [28., -16.], win, cx);
                                anyhow::ensure!(ui.navigation == before, "Pinch retargeted the switching camera");
                                return Ok(false);
                            }
                            // Measure the gesture against the new tab's settled camera.
                            if ui.created_tab.is_some() || ui.workspace_edit_pending()
                                || ui.fit_motion.is_some() || ui.docks.slide.is_some()
                                || !ui.retired_tabs.is_empty()
                                || ui.tab_motion.active(Instant::now())
                                || ui.painted_tab.map(|(tab, _)| tab) != ui.tab
                            {
                                return Ok(false);
                            }
                            let area = ui.state.tabs[&ui.tab.unwrap()].area;
                            let before = ui.sheet_projection(win,area);
                            let anchor=point(win.viewport_size().width/2.,win.viewport_size().height/2.);
                            let under=ui.canvas_point(anchor,win).unwrap();
                            let travel=point(px(28.),px(-16.));
                            ui.transform_workspace(1.25,anchor,[28.,-16.],win,cx);
                            let after=ui.canvas_point(anchor+travel,win).unwrap();
                            anyhow::ensure!((under[0]-after[0]).abs()<0.01 && (under[1]-after[1]).abs()<0.01,"Pinch anchor moved from {under:?} to {after:?}, projection {before:?} to {:?}", ui.sheet_projection(win,area));
                            anyhow::ensure!((ui.sheet_projection(win,area).0-before.0*1.25).abs()<0.001,"Combined pinch did not zoom");
                            ui.fit_view(framing::FrameMode::Pane(ui.pane.unwrap()))?;
                            // Read the actual mod slot after fit settles. A synthetic
                            // move sent during the tab switch targets the old sheet.
                            cx.set_global(HeaderButtonProbe { action: "split_right", pane: ui.pane.unwrap(), title: Default::default(), center: Default::default() });
                            cx.notify();
                            return Ok(false);
                        }
                        &["ctrl-a", "\\"]
                    }
                    3 if ui.subscribed.len() == 2 && ui.frames.len() == 2 => {
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pointer_available {
                            let id = ui.pane.unwrap();
                            if fit_clicks==0 {
                                println!("Split replicated: tab {:?}, subscriptions {:?}, frames {:?}", ui.tab, ui.subscribed, ui.frames.keys().collect::<Vec<_>>());
                                anyhow::ensure!(ui.framing==framing::FrameMode::Main && ui.navigation==Default::default(),"Split retained the old pane inspection");
                            }
                            if ui.fit_motion.is_some() {
                                if fit_clicks==1 {
                                    let area=ui.state.tabs[&ui.tab.unwrap()].area;
                                    let current=ui.sheet_projection(win,area).0;
                                    let end=ui.base_projection(win,area).0;
                                    saw_motion |= (end-current).abs()>0.001;
                                }
                                return Ok(false);
                            }
                            if fit_clicks == 1 && Some(ui.framing) != expected_fit { return Ok(false); }
                            if fit_clicks < 2 {
                                // The split and each fit move the title hit area. Wait
                                // for the actual handle to paint at its new position.
                                if cx.try_global::<tear_off::Title>().is_none_or(|probe| probe.0 != id) {
                                    cx.set_global(tear_off::Title(id, Default::default()));
                                    cx.notify();
                                    return Ok(false);
                                }
                                let Some(title) = cx.global::<tear_off::Title>().1.take() else { cx.notify(); return Ok(false) };
                                if header_aim.replace(title) != Some(title) {
                                    cx.notify();
                                    return Ok(false);
                                }
                                header_aim = None;
                                header_click = Some(Instant::now());
                                cx.remove_global::<tear_off::Title>();
                                if fit_clicks == 0 {
                                    // An already fitted pane toggles to its 30% overview.
                                    let area = ui.tab_area(ui.tab.unwrap()).unwrap();
                                    let target = framing::FrameMode::Pane(id);
                                    let fits = framing::already_fitted(ui.base_projection(win, area), ui.fit_projection(win, area, target));
                                    expected_fit = Some(if fits { framing::FrameMode::PaneOverview(id) } else { target });
                                }
                                println!("Fit double-click {} on pane {id} at {title:?}, first target {expected_fit:?}", fit_clicks + 1);
                                pointer_gesture(title,title,2,win,cx);
                                fit_clicks += 1;
                                return Ok(false);
                            }
                            if ui.framing != framing::FrameMode::Main { return Ok(false); }
                            anyhow::ensure!(saw_motion,"No intermediate camera position during double-click fit");
                            println!("Combined zoom and pan preserved the point under the fingers. Splitting restored Main and double-click fit passed through intermediate camera positions.");
                            println!("Return submitted echo to the shell, the header split button created a second pane, and double-click fit toggled back to Main.");
                            if split_fit_only { return Ok(true); }
                        }
                        &["ctrl-shift-x"]
                    }
                    4 if ui
                        .pane
                        .and_then(|id| ui.mirrors.get(&id))
                        .is_some_and(|m| m.tools.frozen()) =>
                    {
                        &["escape"]
                    }
                    5 if ui
                        .pane
                        .and_then(|id| ui.mirrors.get(&id))
                        .is_some_and(|m| !m.tools.frozen()) =>
                    {
                        #[cfg(target_os="linux")]
                        {
                            let id=ui.pane.unwrap();
                            if !waiting_for_reader {
                                // Read directly from the PTY so the shell's locale-dependent line editor
                                // cannot interpret or quote bytes before the fixture inspects them.
                                let command = concat!(
                                    r#"sh -c 'saved=$(stty -g); stty -iexten; printf "ime-%s\n" ready; IFS= read -r value; stty "$saved"; printf %s "$value" | od -An -tx1; printf "commit:%s\n" "$value"'"#,
                                    "\r",
                                );
                                ui.connection.client.input(SessionId(id), command.as_bytes())?;
                                waiting_for_reader=true;
                                return Ok(false);
                            }
                            if !frame_contains(ui,"ime-ready") {return Ok(false);}
                            let image=Image::from_bytes(ImageFormat::Png,Vec::new());
                            ui.paste_item(id,ClipboardItem::new_image(&image),cx)?;
                        }
                        ui.replace_and_mark_text_in_range(None,"한",Some(1..1),win,cx);
                        anyhow::ensure!(ui.composition.text=="한","IME preedit was lost");
                        ui.replace_text_in_range(None,"한국",win,cx);
                        if cfg!(target_os="linux"){&["enter"]}else{&[]}
                    }
                    6 if frame_contains(ui,if cfg!(target_os="linux") {"한국"} else {"한국"}) && (!cfg!(target_os="linux") || frame_contains(ui,"16 ed 95 9c ea b5 ad"))=>{
                        #[cfg(target_os="linux")] println!("The local PTY received Ctrl+V for an image clipboard item followed by the exact Korean UTF-8 composition.");
                        &["ctrl-a",":"]
                    }
                    7 if ui.palette.open=>&["n","e","w","-","t","a","b","enter"],
                    8 if ui.state.order.len()==3 && !ui.frames.is_empty()=>{
                        if chooser_phase==3 {
                            anyhow::ensure!(!ui.tab_menu.open && ui.tab==Some(ui.state.order[1]),"Tab chooser did not select the split tab");
                            let id=ui.subscribed.iter().find(|id|Some(id.0)!=ui.pane).unwrap().0;
                            named_pane=Some(id);
                            ui.pane=Some(id);
                            ui.open_palette("RenamePane".into(),cx);
                            win.defer(cx,|w,cx|{w.dispatch_keystroke(Keystroke::parse("enter").unwrap(),cx);});
                            chooser_phase=4;
                            return Ok(false);
                        }
                        if chooser_phase==4 && ui.editor.is_some(){
                            ui.replace_text_in_range(None,"Quartz fixture",win,cx);
                            win.defer(cx,|w,cx|{w.dispatch_keystroke(Keystroke::parse("enter").unwrap(),cx);});
                            chooser_phase=5;
                            return Ok(false);
                        }
                        if chooser_phase==5 && named_pane.is_some_and(|id|ui.metadata[&id]["title"]=="Quartz fixture"){
                            ui.select(Some(ui.state.order[2]))?;
                            chooser_phase=6;
                            return Ok(false);
                        }
                        if chooser_phase<8 {
                            let keys:&[&str]=match chooser_phase {
                                0 if ui.tab==ui.state.order.last().copied()=> &["ctrl-a","v"],
                                1 if ui.tab_menu.open=> &["q","z","q","z","enter"],
                                2 if ui.tab_menu.open && ui.tab==ui.state.order.last().copied()=> &["escape","ctrl-a","v","up","enter"],
                                6 if named_pane.is_some_and(|id|ui.metadata[&id]["title"]=="Quartz fixture")=> &["ctrl-a","v"],
                                7 if ui.tab_menu.open=>{
                                    ui.replace_text_in_range(None,"quartz",win,cx);
                                    // A tab may inherit the pane title, in which case its row ranks first.
                                    if ui.titles.get(&ui.state.order[1]).is_some_and(|title|title.to_lowercase().contains("quartz")) {&["down","enter"]}else{&["enter"]}
                                }
                                _=> return Ok(false),
                            };
                            let keys=keys.to_vec();
                            win.defer(cx,move|w,cx|{for key in keys {w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}});
                            chooser_phase+=1;
                            return Ok(false);
                        }
                        anyhow::ensure!(!ui.tab_menu.open && ui.tab==Some(ui.state.order[1]),"Tab chooser did not select the split tab");
                        anyhow::ensure!(ui.pane==named_pane,"Tab chooser selected a different pane");
                        if chooser_phase==8{
                            ui.perform(Action::RenamePane,cx)?;
                            win.defer(cx,|w,cx|{for key in ["x","escape"]{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}});
                            chooser_phase=9;return Ok(false);
                        }
                        if chooser_phase==9 && ui.editor.is_none(){
                            anyhow::ensure!(ui.metadata[&named_pane.unwrap()]["title"]=="Quartz fixture","Cancel changed the title");
                            ui.perform(Action::RenamePane,cx)?;
                            win.defer(cx,|w,cx|{for key in ["backspace","enter"]{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}});
                            chooser_phase=10;return Ok(false);
                        }
                        let pane=named_pane.unwrap();
                        let meta=&ui.metadata[&pane];
                        let automatic=meta["automatic_title"].as_str().filter(|s|!s.is_empty()).map(str::to_owned).unwrap_or_else(||pane_id::address(pane));
                        if meta["pinned_title"]!="" || meta["title"]!=automatic{return Ok(false);}
                        println!("Rename Pane verified: palette command, searchable title, cancel, and restoring the automatic title.");
                        println!("Show All Tabs verified: dismiss, arrow selection and a pane-title search from another tab.");
                        graph_nodes=ui.subscribed.iter().map(|p|p.0).collect();
                        anyhow::ensure!(graph_nodes.len()==2,"expected the split tab");
                        for id in &graph_nodes {
                            ui.request(json!({"type":"rpc","session":id,"method":"agent.event","params":{
                                "provider":"codex","event":"SessionStart","session_id":format!("fixture-{id}")}}))?;
                        }
                        &[]
                    }
                    9 if (drop_only && ui.pane_rects.len()==2 && ui.frames.len()==2 && ui.main_size.ticket.is_none() && start.elapsed() > Duration::from_millis(500)) || ui.connection.client.graph().is_some_and(|g|g.nodes.iter().filter(|n|n.builtin()).count()==2)=>{
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pointer_available && !ui.graph.open && pan_phase == 0 {
                            // The chooser may still be flying back to the split tab.
                            // Let its layout settle before either direction of the drag.
                            if ui.switching_camera() || ui.fit_motion.is_some() || ui.drop_motion.is_some()
                                || ui.main_size.ticket.is_some() || ui.workspace_edit_pending()
                                || ui.pane_rects.len() != 2 || ui.painted_tab.map(|(id, _)| id) != ui.tab
                            {
                                return Ok(false);
                            }
                            let area = ui.state.tabs[&ui.tab.unwrap()].area;
                            let mut rects = ui.pane_rects.iter().collect::<Vec<_>>();
                            rects.sort_by(|a,b| a.1[0].total_cmp(&b.1[0]));
                            let (left_key, left) = rects[0];
                            let (_, right) = rects[1];
                            let (scale,x,y) = ui.sheet_projection(win,area);
                            let screen = |a:f32,b:f32| point(px(x+(a-area[0])*scale),px(ui.tab_bar_height()+y+(b-area[1])*scale));
                            #[cfg(all(debug_assertions, target_os = "macos"))]
                            if drop_only && let Some(dir) = drop_frame_directory() {
                                let plan = dir.join("gesture.json");
                                if !plan.exists() {
                                    let from = screen(left[0]+left[2]*0.65,left[1]+10.);
                                    let to = screen(right[0]+right[2]*0.80,right[1]+right[3]*0.40);
                                    let coords = |p: Point<Pixels>| [f32::from(p.x), f32::from(p.y)];
                                    let value = json!({"from":coords(from),"to":coords(to),
                                        "moved":pane_id::parse(left_key),"other":pane_id::parse(rects[1].0),
                                        "revision":ui.state.revision});
                                    std::fs::write(plan.with_extension("tmp"), value.to_string())?;
                                    std::fs::rename(plan.with_extension("tmp"), &plan)?;
                                }
                                if dir.join("finish").exists() {
                                    let plan: Value = serde_json::from_slice(&std::fs::read(plan)?)?;
                                    let moved = pane_id::address(plan["moved"].as_u64().unwrap());
                                    anyhow::ensure!(ui.pending_drop.is_none() && ui.geometry.is_none()
                                        && ui.state.revision > plan["revision"].as_u64().unwrap()
                                        && ui.state.layout.tabs[&ui.tab.unwrap()].clone().arrange(area)[&moved] == *right,
                                        "Server did not confirm the right slot");
                                    return Ok(true);
                                }
                                return Ok(false);
                            }
                            match &mut tile_drop {
                                None => {
                                    tile_drop = Some((left_key.clone(), left[0], false));
                                    let from=screen(left[0]+(left[2]*0.2).min(35.),left[1]+10.);
                                    let to=screen(right[0]+right[2]*0.85,right[1]+right[3]*0.5);
                                    let key=left_key.clone();
                                    ui.start_geometry(pane_drag::Handle::Position(key.clone()),from,scale,win);
                                    ui.drag_geometry(to,false,win)?;
                                    let target=ui.geometry.as_ref().and_then(|drag|drag.target).ok_or_else(||anyhow::anyhow!("Missing tile destination marker"))?;
                                    ui.drag_geometry(to,true,win)?;
                                    anyhow::ensure!(ui.pane_rects[&key]==target,"Mouse-up restored the old geometry before the owner replied");
                                    ui.select(ui.tab)?;
                                    anyhow::ensure!(ui.pane_rects[&key]==target,"A redraw at the old revision erased the pending drop");
                                    println!("Mouse-up and redraw retained the highlighted tile before server acknowledgement.");
                                    return Ok(false);
                                }
                                Some((key, original, returning)) if !*returning => {
                                    if ui.pending_drop.is_some() || ui.pane_rects[key.as_str()][0] <= *original + 1. { return Ok(false); }
                                    let id = pane_id::parse(key).ok_or_else(|| anyhow::anyhow!("Invalid dragged pane {key}"))?;
                                    if cx.try_global::<tear_off::Title>().is_none_or(|probe| probe.0 != id) {
                                        cx.set_global(tear_off::Title(id, Default::default()));
                                        cx.notify();
                                        return Ok(false);
                                    }
                                    let Some(title) = cx.global::<tear_off::Title>().1.take() else { cx.notify(); return Ok(false) };
                                    if header_aim.replace(title) != Some(title) { cx.notify(); return Ok(false); }
                                    cx.remove_global::<tear_off::Title>();
                                    header_aim = None;
                                    *returning = true;
                                    let to = screen(left[0]+left[2]*0.15,left[1]+left[3]*0.5);
                                    println!("Returning pane {key} from {title:?} to {to:?}");
                                    pointer_gesture(title,to,1,win,cx);
                                    return Ok(false);
                                }
                                Some((key, original, _)) if ui.pending_drop.is_some() || (ui.pane_rects[key.as_str()][0] - *original).abs() > 1. => return Ok(false),
                                _ => {}
                            }
                            println!("Tiled header drag reordered the split in the server workspace.");
                            if drop_only {return Ok(true);}
                        }
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pan_phase == 2 {
                            let (_, x, y) = ui.navigation.project(1., 0., 0.);
                            if ui.pan.is_some() || ui.right_press.is_some() || x.abs() >= 2. || y.abs() >= 2. {
                                anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Workspace pan offset {x}, {y}");
                                return Ok(false);
                            }
                            println!("Graph and workspace right-drag panning verified.");
                            pan_phase = 3;
                        }
                        if !ui.graph.open {
                            ui.graph.open=true;
                            cx.notify();
                            win.defer(cx,|win,cx| { win.refresh(); win.draw(cx).clear(cx); });
                            return Ok(false);
                        }
                        #[cfg(any(target_os="macos",target_os="linux"))] if pointer_available {
                        // Pan both surfaces with the native event path before targeting graph ports.
                        let area = ui.state.tabs[&ui.tab.unwrap()].area;
                        let (scale,x,y) = ui.sheet_projection(win,area);
                        let p = point(px(x+area[2]*scale*0.4), px(ui.tab_bar_height()+y+area[3]*scale*0.4));
                        // Exceed Main's 5.5% release band even at the injected midpoint.
                        let short = win.viewport_size().width.min(win.viewport_size().height);
                        let delta = point(short * 0.12, short * 0.07);
                        match pan_phase {
                            0 => {
                                mouse_gesture(p, p + delta, 1, true, win, cx);
                                pan_phase = 1;
                                return Ok(false);
                            }
                            1 => {
                                let (_, x, y) = ui.navigation.project(1., 0., 0.);
                                if ui.pan.is_some() || (x - f32::from(delta.x)).abs() >= 2. || (y - f32::from(delta.y)).abs() >= 2. {
                                    anyhow::ensure!(start.elapsed() < Duration::from_secs(15), "Graph pan offset {x}, {y}, expected {delta:?}");
                                    return Ok(false);
                                }
                                ui.graph.open = false;
                                cx.notify();
                                let desktop = cx.weak_entity();
                                win.defer(cx, move |win, cx| {
                                    win.refresh();
                                    win.draw(cx).clear(cx);
                                    let _ = desktop.update(cx, |_, cx| mouse_gesture(p, p - delta, 1, true, win, cx));
                                });
                                pan_phase = 2;
                                return Ok(false);
                            }
                            _ => {}
                        }
                        let from=ui.graph_socket_position(win,&pane_id::address(graph_nodes[0]),"read",true).unwrap();
                        let to=ui.graph_socket_position(win,&pane_id::address(graph_nodes[1]),"in",false).unwrap();
                        println!("Graph wire drag: {}.read at {from:?} -> {}.in at {to:?}, graph open {}", pane_id::address(graph_nodes[0]), pane_id::address(graph_nodes[1]), ui.graph.open);
                        pointer_gesture(from,to,1,win,cx);
                        }
                        if !pointer_available || cfg!(windows) {ui.graph_port(&pane_id::address(graph_nodes[0]),"read",true)?; ui.graph_port(&pane_id::address(graph_nodes[1]),"in",false)?;}
                        &[]
                    }
                    10 if ui.connection.client.graph().is_some_and(|g|g.edges.len()==1)=>{
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pointer_available && !agent_dock.finished() && !agent_dock.step(ui,win,cx,graph_nodes[0],graph_nodes[1])? {
                            return Ok(false);
                        }
                        let edge=&ui.connection.client.graph().unwrap().edges[0];
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if route_phase==2 && reconnect_phase<3 {
                            let visual=&ui.state.layout.tabs[&ui.tab.unwrap()].graph_visual;
                            let Some(point_id)=visual.routes.get(&edge.key()).and_then(|r|r.first()) else{return Ok(false)};
                            let position=visual.reroutes[point_id].position;
                            if position[1]<=initial_waypoint.unwrap()[1]+1. {return Ok(false);}
                            let next=match (reconnect_phase,edge.from_port.as_str()) {
                                (0,"read")=>"send",(1,"send")=>"read",(2,"read")=>{
                                    println!("Dragging the existing output to a new port and back preserved the waypoint and updated delivery mode.");
                                    let Some(handle)=ui.graph_waypoint_position(win,point_id) else{return Ok(false)};
                                    fixture_click(handle,MouseButton::Right,win,cx)?;
                                    reconnect_phase=3;
                                    return Ok(false);
                                }
                                _=>return Ok(false),
                            };
                            anyhow::ensure!(edge.send==(edge.from_port=="send"),"Stale wire delivery mode");
                            let start=ui.graph_socket_position(win,&edge.from,&edge.from_port,true).unwrap();
                            let end=ui.graph_socket_position(win,&edge.from,next,true).unwrap();
                            if ui.workspace_edit_pending() || start==end {return Ok(false);}
                            println!("Reconnect {start:?} to {end:?}, waypoint {:?}",ui.graph_waypoint_position(win,point_id));
                            modified_mouse_gesture(start,end,1,false,true,win,cx);
                            reconnect_phase+=1;
                            return Ok(false);
                        }
                        anyhow::ensure!(edge.from==pane_id::address(graph_nodes[0]) && edge.to==pane_id::address(graph_nodes[1]) && edge.read && edge.from_port=="read" && edge.to_port=="in","unexpected edge");
                        #[cfg(any(target_os="macos",target_os="linux"))] let graph=&ui.state.layout.tabs[&ui.tab.unwrap()].graph_visual;
                        #[cfg(any(target_os="macos",target_os="linux"))] let route=graph.routes.get(&edge.key());
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pointer_available && route_phase < 4 {
                            let from=ui.graph_socket_position(win,&edge.from,&edge.from_port,true).unwrap();
                            let to=ui.graph_socket_position(win,&edge.to,&edge.to_port,false).unwrap();
                            // Avoid the neighboring output socket halfway along this tiled-pane wire.
                            let mid=from+(to-from)*0.25;
                            match route_phase {
                                0 => {pointer_gesture(mid,mid,2,win,cx);route_phase=1;}
                                1 if route.is_some_and(|v|v.len()==1) => {
                                    initial_waypoint=Some(graph.reroutes[&route.unwrap()[0]].position);
                                    // Move clear of both output sockets before reconnecting.
                                    let Some(handle)=ui.graph_waypoint_position(win,&route.unwrap()[0]) else{return Ok(false)};
                                    pointer_gesture(handle,handle+point(px(48.),px(32.)),1,win,cx);route_phase=2;
                                }
                                2 if route.is_some_and(|v|v.len()==1 && graph.reroutes[&v[0]].position[1] > initial_waypoint.unwrap()[1]+1.) => {
                                    let Some(at)=ui.graph.reroute_menu else{return Ok(false)};
                                    anyhow::ensure!(ui.graph.selected_reroutes.as_ref().is_some_and(|(tab,ids)|Some(*tab)==ui.tab && ids.len()==1 && ids.contains(&route.unwrap()[0])), "Wrong waypoint selected");
                                    println!("Window pointer dispatch verified wire dragging, double-click reroute insertion and waypoint dragging against server snapshots.");
                                    let (height,_,_,_)=crate::context_menu::metrics(false,false);
                                    fixture_click(at+point(px(48.),px(8.+height*0.5)),MouseButton::Left,win,cx)?;
                                    route_phase=3;
                                }
                                3 if graph.reroutes.is_empty() && route.is_none_or(Vec::is_empty)=>{println!("Deleting the selected waypoint preserved the live wire.");route_phase=4;}
                                _ => {}
                            }
                            return Ok(false);
                        }
                        #[cfg(any(target_os="macos",target_os="linux"))]
                        if pointer_available && history_phase<7 {
                            if ui.history_pending() {return Ok(false);}
                            match history_phase {
                                0=>{
                                    let from=ui.graph_socket_position(win,&edge.from,&edge.from_port,true).unwrap();
                                    let to=ui.graph_socket_position(win,&edge.to,&edge.to_port,false).unwrap();
                                    let p=from+(to-from)*0.25;
                                    pointer_gesture(p,p,1,win,cx);
                                    history_phase=1;
                                }
                                1 if ui.history_open()=>{
                                    ui.edit_history_field("limit",String::from("100"));
                                    if !ui.replay_queue_keys(&["3","7","enter"],win,cx) {return Ok(false);}
                                    history_phase=2;
                                }
                                2 if ui.connection.client.graph().unwrap().limits.get("run_messages")==Some(&37)=>{
                                    ui.history_command("stop-mode","after")?;
                                    ui.edit_history_field("stop-duration","30m".into());
                                    if !ui.replay_queue_keys(&["5","m","enter"],win,cx) {return Ok(false);}
                                    history_phase=3;
                                }
                                3 if edge.stop_at.is_some_and(|t|{let seconds=t-graffitty_client_core::graph_stop::now();(270. ..=300.).contains(&seconds)})=>{
                                    ui.history_command("stop-mode","at")?;
                                    ui.history_command("stop-time","2099-01-01 12:00")?;
                                    ui.history_command("stop-apply","")?;
                                    history_phase=4;
                                }
                                4 if edge.stop_at.is_some_and(|t|t>4_000_000_000.)=>{
                                    ui.history_command("stop-mode","never")?;
                                    ui.history_command("stop-apply","")?;
                                    history_phase=5;
                                }
                                5 if edge.stop_at.is_none()=>{
                                    println!("Queue inspector published a 37-message budget, a five-minute deadline, an absolute deadline, and a cleared deadline.");

                                    if !ui.replay_queue_keys(&["escape"],win,cx) {return Ok(false);}
                                    history_phase=6;
                                }
                                6 if !ui.history_open() && ui.graph.open=>{
                                    println!("A single wire click opened its queue inspector and Escape returned to graph editing.");
                                    history_phase=7;
                                }
                                _=>{}
                            }
                            return Ok(false);
                        }
                        if mute_phase < 2 {
                            if edge.muted == (mute_phase == 1) {
                                let edit = edge.clone();
                                ui.toggle_edge_mute(&edit)?;
                                mute_phase += 1;
                            }
                            return Ok(false);
                        }
                        if edge.muted {return Ok(false);}
                        ui.graph_edit("graph.disconnect",json!({"from":edge.from,"to":edge.to,"from_port":edge.from_port,"to_port":edge.to_port}))?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    11 if route_phase==4 && ui.connection.client.graph().is_some_and(|g|g.edges.is_empty())=>{
                        let from=ui.graph_socket_position(win,&pane_id::address(graph_nodes[0]),"read",true).unwrap();
                        let to=ui.graph_socket_position(win,&pane_id::address(graph_nodes[1]),"in",false).unwrap();
                        pointer_gesture(to,from,1,win,cx);
                        route_phase=5;
                        return Ok(false);
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    11 if route_phase==5=>{
                        let Some(edge)=ui.connection.client.graph().and_then(|g|g.edges.first()) else {return Ok(false)};
                        anyhow::ensure!(edge.from==pane_id::address(graph_nodes[0]) && edge.to==pane_id::address(graph_nodes[1]) && edge.from_port=="read" && edge.to_port=="in","Reverse drag connected the wrong ports");
                        ui.graph_edit("graph.disconnect",json!({"from":edge.from,"to":edge.to,"from_port":edge.from_port,"to_port":edge.to_port}))?;
                        println!("Dragging from input to output created the same directed wire.");
                        route_phase=6;
                        return Ok(false);
                    }
                    11 if ui.connection.client.graph().is_some_and(|g|g.edges.is_empty())=>{
                        println!("Graph edit verified from authoritative snapshots: connect, mute, unmute and disconnect.");
                        ui.graph.open=false;
                        if multi {
                            let primary=placement::current_display(win,cx).ok_or_else(||anyhow::anyhow!("missing initial display"))?.id();
                            let id=cx.displays().iter().map(|d|d.id()).find(|id|*id!=primary).ok_or_else(||anyhow::anyhow!("a second display is required"))?;
                            requested_display=Some(id);
                            other=Some(ui.new_window(Some(id),cx)?);
                        }
                        &[]
                    }
                    12=>{
                        if multi {
                            if monitor_phase==2 {
                                other=Some(ui.new_window(requested_display,cx)?);
                                monitor_phase=3;
                                return Ok(false);
                            }
                            let ready=other.unwrap().update(cx,|other,win,cx|{
                                if other.frames.is_empty(){return Ok(false);}
                                anyhow::ensure!(other.workspace==ui.workspace,"window attached to another session");
                                anyhow::ensure!(placement::current_display(win,cx).map(|d|d.id())==requested_display,"window manager placed the new window on another display");
                                let target=ui.state.order[0];
                                match monitor_phase {
                                    0=>{
                                        other.select(Some(target))?;
                                        anyhow::ensure!(other.tab!=ui.tab,"windows must select tabs independently");
                                        win.resize(size(px(928.),px(604.)));monitor_phase=1;
                                    }
                                    1 if win.bounds().size==size(px(928.),px(604.))=>{
                                        saved_geometry=Some(win.bounds());win.remove_window();monitor_phase=2;
                                    }
                                    3=>{
                                        anyhow::ensure!(other.tab==Some(target),"reopening the display lost its selected tab");
                                        anyhow::ensure!(Some(win.bounds())==saved_geometry,"reopening the display lost its window geometry: {:?} versus {:?}",win.bounds(),saved_geometry);
                                        win.remove_window();
                                        return Ok(true);
                                    }
                                    _=>{}
                                }
                                Ok(false)
                            })??;
                            if !ready{return Ok(false);}
                            println!("Second physical display verified: independent selection, close and reopen restored window position, size and tab.");
                        }
                        if !chromium{return Ok(true);}
                        ui.perform(graffitty_client_config::bindings::Action::NewChromium,cx)?;
                        &[]
                    }
                    13=>{
                        // A direct GPU stream replaces the PNG or decoded preview.
                        let Some(id)=ui.subscribed.iter().map(|p|p.0).find(|&id|{
                            #[cfg(any(target_os="macos",target_os="windows"))]
                            if ui.gpu.is_active(id) && ui.gpu.has_frame(id) {return true;}
                            ui.browsers.contains_key(&id)
                        }) else{return Ok(false)};
                        if let Some(video::Picture::Png(image))=ui.browsers.get(&id) {
                            anyhow::ensure!(image.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),"invalid preview");
                        }
                        if focus_trial.is_none() {
                            let browser=pane_id::address(id);
                            let route=[("left","right"),("right","left"),("up","down"),("down","up")].into_iter().find_map(|(out,back)|{
                                let neighbor=graffitty_workspace_core::navigation::neighbor(&ui.pane_rects,&browser,out)?;
                                let terminal=pane_id::parse(&neighbor)?;
                                (ui.frames.contains_key(&terminal) && graffitty_workspace_core::navigation::neighbor(&ui.pane_rects,&neighbor,back).as_deref()==Some(&browser)).then_some((terminal,out,back))
                            }).ok_or_else(||anyhow::anyhow!("Expected adjacent terminal and browser panes"))?;
                            ui.pane=Some(id);
                            focus_trial=Some((route.0,route.2,false));
                            win.defer(cx,move|w,cx|{for key in ["ctrl-a",route.1]{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}});
                            return Ok(false);
                        }
                        if let Some((terminal,back,false))=focus_trial {
                            anyhow::ensure!(ui.pane==Some(terminal),"Directional focus did not leave Chromium");
                            if !shell_probe_sent {
                                if !shell_input_ready(ui,win,cx,&mut input_paint) {return Ok(false);}
                                win.defer(cx,|w,cx|{for key in ["f","o","c","u","s","1","3"]{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}});
                                shell_probe_sent=true;
                                return Ok(false);
                            }
                            if !ui.frames[&terminal].lines.iter().any(|row|row.iter().map(|c|c.2.as_str()).collect::<String>().contains("focus13")){return Ok(false);}
                            win.defer(cx,move|w,cx|{for key in ["ctrl-a",back]{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}});
                            focus_trial=Some((terminal,back,true));
                            return Ok(false);
                        }
                        anyhow::ensure!(ui.pane==Some(id),"Directional focus did not return to Chromium");
                        if select_all_phase==0 {
                            let expression="(()=>{const f=document.createElement('input');document.body.append(f);f.value='old';f.focus();f.setSelectionRange(3,3);f.oninput=()=>document.title='Edit '+f.value;document.title='Focus ready';})()";
                            ui.browser_command(id,"cdp",json!({"method":"Runtime.evaluate","params":{"expression":expression}}),cx)?;
                            select_all_phase=1;return Ok(false);
                        }
                        if select_all_phase==1{
                            if !browser_tabs(ui).iter().any(|t|t["title"]=="Focus ready"){return Ok(false);}
                            win.defer(cx,|w,cx|{
                                let keys:&[&str]=if cfg!(target_os="macos"){&["cmd-a","x"]}else{&["ctrl-a","ctrl-a","x"]};
                                for key in keys{w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);}
                            });
                            select_all_phase=2;return Ok(false);
                        }
                        if !browser_tabs(ui).iter().any(|t|t["title"]=="Edit x"){return Ok(false);}
                        if !browser_rename_started{
                            ui.perform(Action::RenamePane,cx)?;
                            ui.replace_text_in_range(None,&"한".repeat(205),win,cx);
                            win.defer(cx,|w,cx|{w.dispatch_keystroke(Keystroke::parse("enter").unwrap(),cx);});
                            browser_rename_started=true;
                            return Ok(false);
                        }
                        if ui.metadata[&id]["pinned_title"].as_str()!=Some(&"한".repeat(200)){return Ok(false);}
                        println!("Chromium pane rename verified at its 200-character Unicode limit.");
                        let Some(url)=browser_tabs(ui).first().and_then(|tab|tab["url"].as_str()) else {return Ok(false)};
                        original_page_url=Some(url.to_owned());
                        cx.notify();
                        if cfg!(target_os="macos"){ &["cmd-t","a","b","o","u","t",":","b","l","a","n","k","#","g","p","u","i","enter"] }
                        else { &["ctrl-t","a","b","o","u","t",":","b","l","a","n","k","#","g","p","u","i","enter"] }
                    }
                    14 if browser_tabs(ui).len()==2 && browser_tabs(ui)[1]["selected"]==true=> &[],
                    15 if browser_tabs(ui).get(1).is_some_and(|tab|tab["url"]=="about:blank#gpui")=>{
                        anyhow::ensure!(browser_tabs(ui)[0]["url"].as_str()==original_page_url.as_deref(),"Original page URL changed");
                        println!("Directional focus verified: the neighboring shell received input and the returning browser handled New Tab and its address.");
                        &[]
                    }
                    16=>{
                        ui.browser_command(ui.pane.unwrap(),"tab-navigate",json!({"text":"about:blank#history"}),cx)?;
                        &[]
                    }
                    17 if browser_tabs(ui).iter().any(|t|t["selected"]==true && t["url"]=="about:blank#history")=>{
                        if cfg!(target_os="macos"){&["cmd-["]}else{&["alt-left"]}
                    }
                    18 if browser_tabs(ui).iter().any(|t|t["selected"]==true && t["url"]=="about:blank#gpui")=>{
                        if cfg!(target_os="macos"){&["cmd-]"]}else{&["alt-right"]}
                    }
                    19 if browser_tabs(ui).iter().any(|t|t["selected"]==true && t["url"]=="about:blank#history")=>{
                        println!("Browser Back and Forward shortcuts restored both expected URLs.");
                        let id=ui.pane.unwrap();
                        let first=browser_tabs(ui)[0]["id"].clone();
                        ui.browser_command(id,"tab-select",json!({"chromium_id":first}),cx)?;
                        &[]
                    }
                    20 if browser_tabs(ui).first().is_some_and(|t|t["selected"]==true)=>{
                        if cfg!(target_os="macos"){&["cmd-w"]}else{&["ctrl-w"]}
                    }
                    21 if browser_tabs(ui).len()==1 && browser_tabs(ui)[0]["url"]=="about:blank#history" && browser_tabs(ui)[0]["selected"]==true=>{
                        println!("Chromium verified: first frame, new tab, address-bar navigation, tab selection and tab close.");
                        #[cfg(target_os="macos")]
                        if gpu_test {
                            let url=gpu_fixture()?;
                            ui.browser_command(ui.pane.unwrap(),"tab-navigate",json!({"text":url}),cx)?;
                            stage+=1;
                            return Ok(false);
                        }
                        stage=42;
                        closed_browser=ui.pane;
                        &[browser_close]
                    }
                    #[cfg(target_os="macos")]
                    22 if browser_tabs(ui).iter().any(|t|t["title"]=="GPUI pixels")=>{
                        win.defer(cx,|win,cx|{win.refresh();win.draw(cx).clear(cx);});
                        let bounds = if video::encoded_test() {
                            let Some(video::Picture::Decoded{image,bounds,codec,..})=ui.browsers.get(&ui.pane.unwrap()) else {return Ok(false)};
                            let Some(rect)=bounds.get() else {return Ok(false)};
                            let size=image.size(0);
                            let (width,height)=(size.width.0 as usize,size.height.0 as usize);
                            let data=image.as_bytes(0).unwrap();
                            let sample=|y:usize| &data[(y*width+width/2)*4..][..3];
                            let (top,bottom)=(sample(height/4),sample(height*3/4));
                            if !(top[2]>200 && top[0]<55 && bottom[0]>200 && bottom[2]<55) {return Ok(false);}
                            first_codec=Some(*codec);
                            println!("Verified hardware {} stream decoded and painted red above blue at {}×{}.",codec.name(),width,height);
                            rect
                        } else {
                            let Some((bounds,frame))=ui.gpu.painted(ui.pane.unwrap())else{return Ok(false)};
                            let (top,bottom)=fixture_chroma(&frame)?;
                            if !(top[1]>220 && bottom[0]>220) {return Ok(false);}
                            bounds
                        };
                        page_bounds=Some(bounds);
                        let p=bounds.origin+point(bounds.size.width/2.,bounds.size.height/4.);
                        pointer_gesture(p,p,1,win,cx);
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    23 if browser_tabs(ui).iter().any(|t|t["title"]=="Top clicked")=>{
                        println!("Browser key probe with input method active: {}",input_method_active(win));
                        if native_page_key {
                            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                            let RawWindowHandle::AppKit(view)=HasWindowHandle::window_handle(win).map_err(|e|anyhow::anyhow!("AppKit fixture window unavailable {e:?}"))?.as_raw() else {anyhow::bail!("Expected an AppKit view")};
                            unsafe extern "C" { fn gft_post_fixture_page_key(view: *mut std::ffi::c_void); }
                            unsafe { gft_post_fixture_page_key(view.ns_view.as_ptr()); }
                            &[]
                        } else { &["k"] }
                    }
                    #[cfg(target_os="macos")]
                    24 if browser_tabs(ui).iter().any(|t|t["title"]==if native_page_key {"Key k 1/1"} else {"Key k"})=>{
                        if native_page_key {println!("AppKit sent one K press and one release to the page.");}
                        println!("Browser fixture verified DOM click position and keyboard input.");
                        &["cmd-f","q","z"]
                    }
                    #[cfg(target_os="macos")]
                    25 if ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["count"]==2 &&
                        ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["final"]==true &&
                        ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["active"].as_u64().is_some_and(|n|n<=2)=>{
                            first_match=ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["active"].as_u64().unwrap();
                            &["f3"]
                        },
                    #[cfg(target_os="macos")]
                    26 if first_match==0 && ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["active"]==1=>{
                        first_match=1;
                        win.defer(cx,|w,cx|{w.dispatch_keystroke(Keystroke::parse("enter").unwrap(),cx);});
                        return Ok(false);
                    }
                    #[cfg(target_os="macos")]
                    26 if first_match>0 && ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["active"]==3-first_match=> &["shift-f3"],
                    #[cfg(target_os="macos")]
                    27 if ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["active"]==first_match=> &["escape"],
                    #[cfg(target_os="macos")]
                    28 if find_reopen == 0 && ui.metadata[&ui.pane.unwrap()]["state"]["findResult"].is_null() => {
                        anyhow::ensure!(!ui.find.has_focus(ui.pane.unwrap()), "Escape retained find focus");
                        find_reopen = 1;
                        win.defer(cx, |w, cx| { w.dispatch_keystroke(Keystroke::parse("cmd-f").unwrap(), cx); });
                        return Ok(false);
                    }
                    #[cfg(target_os="macos")]
                    28 if find_reopen == 1 && ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["count"] == 2
                        && ui.metadata[&ui.pane.unwrap()]["state"]["findResult"]["final"] == true => {
                        anyhow::ensure!(ui.find.has_focus(ui.pane.unwrap()) && ui.find.field(ui.pane).selected_text() == "qz",
                            "Reopening find did not select the previous query");
                        find_reopen = 2;
                        win.defer(cx, |w, cx| { w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx); });
                        return Ok(false);
                    }
                    #[cfg(target_os="macos")]
                    28 if find_reopen == 2 && ui.metadata[&ui.pane.unwrap()]["state"]["findResult"].is_null()=>{
                        println!("Chromium find-in-page verified: two matches, forward and backward steps, dismissal.");
                        let rect=page_bounds.unwrap();
                        let p=rect.origin+point(rect.size.width*0.75,rect.size.height*0.5);
                        pointer_gesture(p,p,1,win,cx);
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    29 if ui.menu_items().is_some_and(|(_,items)|items.iter().any(|i|i["label"]=="Second"))=> &["down","down","enter"],
                    #[cfg(target_os="macos")]
                    30 if browser_tabs(ui).iter().any(|t|t["title"]=="Option second")=>{
                        println!("Chromium form dropdown verified: a window click opened its choices and keyboard selection changed the DOM value.");
                        let rect=page_bounds.unwrap();
                        let p=rect.origin+point(rect.size.width/2.,rect.size.height/4.);
                        mouse_gesture(p,p,1,true,win,cx);
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    31 if ui.menu_items().is_some_and(|(_,items)|items.iter().any(|i|i["enabled"]==true))=> &["escape"],
                    #[cfg(target_os="macos")]
                    32 if ui.menu_items().is_none() && ui.metadata[&ui.pane.unwrap()]["state"]["contextMenu"]["items"].as_array().is_some_and(Vec::is_empty)=>{
                        println!("Chromium right-click menu verified: host commands appeared and Escape dismissed the menu.");
                        let rect=page_bounds.unwrap();
                        let p=rect.origin+point(rect.size.width*0.25,rect.size.height*0.5);
                        pointer_gesture(p,p,1,win,cx);
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    33 if browser_tabs(ui).iter().any(|t|t["title"].as_str().is_some_and(|s|s.starts_with("Field ")))=> &["cmd-right","shift-cmd-left","x"],
                    #[cfg(target_os="macos")]
                    34 if browser_tabs(ui).iter().any(|t|t["title"]=="Field [x]")=> &["cmd-z"],
                    #[cfg(target_os="macos")]
                    35 if browser_tabs(ui).iter().any(|t|t["title"]=="Field [one two three]")=> &["cmd-shift-z"],
                    #[cfg(target_os="macos")]
                    36 if browser_tabs(ui).iter().any(|t|t["title"]=="Field [x]")=> &["cmd-a","backspace"],
                    #[cfg(target_os="macos")]
                    37 => {
                        let title = ["Field []", "Field [ab]", "Field [a]", "Field [a한]", "Field []"][field_step];
                        if !browser_tabs(ui).iter().any(|t| t["title"] == title) { return Ok(false); }
                        if field_step < 4 {
                            let keys: &[&str] = match field_step {
                                0 => &["a", "b"],
                                1 => &["backspace"],
                                2 => {
                                    ui.browser_insert_text(ui.pane.unwrap(), "한")?;
                                    &[]
                                }
                                _ => &["cmd-a", "backspace"],
                            };
                            win.defer(cx, move |win, cx| {
                                for key in keys {
                                    win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                                }
                            });
                            field_step += 1;
                            return Ok(false);
                        }
                        println!("Web form editing verified: selection, undo, redo, Backspace, Hangul and deletion.");
                        &["cmd-="]
                    }
                    #[cfg(target_os="macos")]
                    38 if browser_tabs(ui).iter().any(|t|t["title"]=="Zoom in")=> &["cmd-0"],
                    #[cfg(target_os="macos")]
                    39 if browser_tabs(ui).iter().any(|t|t["title"]=="Zoom reset")=> &["cmd--"],
                    #[cfg(target_os="macos")]
                    40 if browser_tabs(ui).iter().any(|t|t["title"]=="Zoom out")=>{
                        println!("Chromium page zoom verified: zoom in, reset, and zoom out changed the page viewport.");
                        let Some(codec)=first_codec else {return Ok(true)};
                        ui.connection.client.send(&json!({"type":"chromium_video_reject","session":ui.pane.unwrap(),"codec":codec.name()}))?;
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    41 if video::encoded_test()=>{
                        win.defer(cx,|win,cx|{win.refresh();win.draw(cx).clear(cx);});
                        let id=ui.pane.unwrap();
                        let Some(video::Picture::Decoded{codec,image,bounds,..})=ui.browsers.get(&id) else{return Ok(false)};
                        if Some(*codec)==first_codec || bounds.get().is_none(){return Ok(false);}
                        let size=image.size(0);
                        let bytes=image.as_bytes(0).unwrap();
                        let (w,h)=(size.width.0 as usize,size.height.0 as usize);
                        let color=|y:usize| &bytes[(y*w+w/2)*4..][..3];
                        if color(h/4)[2]<200 || color(h*3/4)[0]<200 {return Ok(false);}
                        println!("Verified negotiated fallback to {} on the same page.",codec.name());
                        ui.connection.client.send(&json!({"type":"chromium_video_reject","session":id,"codec":codec.name()}))?;
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    42 if matches!(ui.browsers.get(&ui.pane.unwrap()),Some(video::Picture::Png(_)))=>{
                        if closed_browser.is_none() {
                            println!("Verified PNG fallback after encoded codecs were rejected.");
                            closed_browser=ui.pane;
                            win.defer(cx,|w,cx| {w.dispatch_keystroke(Keystroke::parse("f5").unwrap(),cx);});
                            return Ok(false);
                        }
                        if !browser_tabs(ui).iter().any(|t|t["title"]=="Reload verified") {return Ok(false);}
                        println!("F5 reloaded the active Chromium page.");
                        if !chromium {return Ok(true);}
                        &["cmd-w"]
                    }
                    43 if matches!(ui.pending_close,Some(close::Target::Workspace(WorkspaceTarget::Pane(id))) if Some(id)==closed_browser)=> &["tab","enter"],
                    44 if ui.pending_close.is_none() && closed_browser.is_some_and(|id|ui.metadata.contains_key(&id))=> &[browser_close,"enter"],
                    45 if closed_browser.is_some_and(|id|!ui.metadata.contains_key(&id)) && ui.frames.len()==2=>{
                        closed_terminal=ui.pane;
                        anyhow::ensure!(closed_terminal.is_some_and(|id|ui.frames.contains_key(&id)),"Terminal focus was lost after closing the browser");
                        &[terminal_close]
                    }
                    46 if closed_terminal.is_some_and(|id|!ui.metadata.contains_key(&id))=> &[],
                    47 if (last_session_only || closed_terminal.is_some_and(|id|!ui.metadata.contains_key(&id))) && ui.frames.len()==1=> &["o","p","e","n","4","4"],
                    48 if frame_contains(ui,"open44")=>{
                        if !last_session_only { println!("Close Pane verified: cancel preserved the browser, confirmation closed it, and the idle split closed directly."); }
                        initial_workspace=ui.workspace.clone();
                        initial_tab=ui.tab;
                        initial_pane=ui.pane;
                        ui.perform(Action::NewSession,cx)?;
                        &[]
                    }
                    49 if ui.workspace!=initial_workspace && ui.last_session==initial_workspace && !ui.frames.is_empty()=>{
                        trace_workspace(&ui.workspace, format_args!("first available frame before LastSession: panes={:?}, subscribed={:?}", ui.frames.keys().collect::<Vec<_>>(), ui.subscribed));
                        ui.perform(Action::LastSession,cx)?;
                        &[]
                    }
                    #[cfg(target_os="macos")]
                    50 if session_trial.phase > 0 || (ui.workspace==initial_workspace && ui.tab==initial_tab)=>{
                        if !session_trial.step(ui, win, cx, false)? {return Ok(false);}
                        &[]
                    }
                    #[cfg(not(target_os="macos"))]
                    50 if ui.workspace==initial_workspace && ui.tab==initial_tab=>{
                        &[]
                    }
                    51 if ui.pane == initial_pane && initial_pane.is_some() => {
                        trace_workspace(&ui.workspace, format_args!("dispatching Last Session input to {:?}, focused={}", ui.pane, ui.focus.is_focused(win)));
                        &["b","a","c","k","4","8"]
                    }
                    52 if frame_contains(ui,"back48")=>{
                        println!("Last Session returned to the original workspace and its original shell accepted input.");
                        if last_session_only {
                            let id = initial_pane.unwrap();
                            ui.request(json!({"type":"session_switch","name":"missing-theme-fixture"}))?;
                            // A rejected switch must leave the outgoing viewport intact.
                            use gpui::EntityInputHandler;
                            let mirror = ui.mirrors.get_mut(&id).unwrap();
                            let old_scroll = std::mem::replace(&mut mirror.scroll, 0.5);
                            ui.replace_text_in_range(None, "blocked", win, cx);
                            let scroll = std::mem::replace(&mut ui.mirrors.get_mut(&id).unwrap().scroll, old_scroll);
                            anyhow::ensure!(scroll == 0.5, "A blocked IME commit moved the viewport");
                            let mut theme = ui.published_themes[&id].clone();
                            theme.foreground = [18, 52, 86];
                            ui.pending_themes.insert(id, theme);
                            ui.flush_terminal_themes()?;
                            anyhow::ensure!(ui.pending_themes.contains_key(&id), "Theme was sent while the switch was pending");
                            stage += 1;
                            return Ok(false);
                        }
                        if pointer_available {
                            renamed_tab=ui.state.order[0];
                            anyhow::ensure!(Some(renamed_tab)!=ui.tab,"Expected an inactive tab for right-click");
                            let x=if cfg!(target_os="macos"){180.}else{130.};
                            fixture_click(point(px(x),px(22.)),MouseButton::Right,win,cx)?;
                        } else {
                            renamed_tab=ui.tab.unwrap();
                            ui.start_rename(WorkspaceTarget::Tab(renamed_tab));
                        }
                        original_tab_title=ui.titles[&renamed_tab].clone();
                        &[]
                    }
                    53 if last_session_only => return Ok(false),
                    53=>{
                        if pointer_available {
                            let Some((WorkspaceTarget::Tab(tab),at))=ui.title_context else{return Ok(false)};
                            anyhow::ensure!(tab==renamed_tab,"Context menu targeted the wrong tab");
                            fixture_click(at+point(px(30.),px(14.)),MouseButton::Left,win,cx)?;
                            &[]
                        } else { &[] }
                    }
                    54 if ui.editor.is_some()=>{
                        ui.replace_text_in_range(None,"Review tab",win,cx); &["enter"]
                    }
                    55 if ui.titles.get(&renamed_tab).is_some_and(|s|s=="Review tab")=>{
                        anyhow::ensure!(ui.tab==initial_tab,"Renaming changed the selected tab");
                        &["c","h","e","c","k","5","5"]
                    }
                    56 if ui.pane==initial_pane && frame_contains(ui,"check55")=>{
                        ui.select(Some(renamed_tab))?;
                        ui.start_rename(WorkspaceTarget::Tab(renamed_tab)); &["x","escape"]
                    }
                    57 if ui.editor.is_none() && ui.titles[&renamed_tab]=="Review tab"=>{
                        ui.start_rename(WorkspaceTarget::Tab(renamed_tab)); &["backspace","enter"]
                    }
                    58 if ui.titles.get(&renamed_tab)==Some(&original_tab_title)=>{
                        println!("Rename Tab verified: server title changed, cancellation preserved it and clearing restored the automatic title.");
                        if !pointer_available{return Ok(true);}
                        click_fixture_tab(ui,false,22,win,cx)?; &[]
                    }
                    59 if ui.prefix=>{click_fixture_tab(ui,false,34,win,cx)?; &[]}
                    60 if !ui.prefix=>{click_fixture_tab(ui,false,22,win,cx)?; &[]}
                    61 if ui.prefix=> &["v"],
                    62 if ui.tab_menu.open && !ui.prefix=> &["escape"],
                    63 if !ui.tab_menu.open=>{click_fixture_tab(ui,false,22,win,cx)?; &[]}
                    64 if ui.prefix=>{click_fixture_tab(ui,true,22,win,cx)?; &[]}
                    65 if ui.tab==Some(ui.state.order[1]) && !ui.prefix=>{
                        println!("Active tab click verified: arm, cancel, open Show All Tabs, and clear the prefix when switching tabs.");
                        #[cfg(any(windows, target_os="ios", target_os="android"))] return Ok(true);
                        #[cfg(any(target_os="macos",target_os="linux"))] {
                            if ui.docks.slide.is_some() { return Ok(false); }
                            let viewport=win.viewport_size();
                            let left=ui.docks.insets(viewport.width.into(),viewport.height.into())[0];
                            let edge=point(px(left-ui.docks.gap*0.5),px(150.));
                            pointer_gesture(edge,point(px(215.),px(150.)),1,win,cx);
                            &[]
                        }
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    66 if ui.docks.insets(win.viewport_size().width.into(),win.viewport_size().height.into())[0]>180.=>{
                        pointer_gesture(point(px(80.),px(ui.tab_bar_height()+17.)),point(win.viewport_size().width-px(4.),px(150.)),1,win,cx); &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    67 if ui.docks.slide.is_none()=>{
                        // The capture frame still reserves the old space. Check each resting layout.
                        let viewport=win.viewport_size();
                        let insets=ui.docks.insets(viewport.width.into(),viewport.height.into());
                        match dock_toggle_phase {
                            0=>{
                                if ui.docks.side_of(0)!=Some(1) || insets[1]<=0. {return Ok(false);}
                                ui.perform(Action::ToggleSidePanels,cx)?;
                                dock_toggle_phase=1;
                                return Ok(false);
                            }
                            1=>{
                                anyhow::ensure!(ui.docks.hidden && insets==[0.;4],"Hidden panels still reserve workspace space: {insets:?}");
                                ui.perform(Action::ToggleSidePanels,cx)?;
                                dock_toggle_phase=2;
                                return Ok(false);
                            }
                            _=>anyhow::ensure!(ui.docks.panel_visible(0) && ui.docks.side_of(0)==Some(1) && insets[1]>0.,"Showing panels lost the new placement"),
                        }
                        println!("Dock pointer resize, moving Agents to the right edge, and hide/show verified.");
                        let slots=ui.tab_hit_bounds.borrow();
                        let Some([(first,a),(second,b)])=slots.get(..2) else{return Ok(false)};
                        anyhow::ensure!(*first==renamed_tab && ui.state.order.get(1)==Some(second),"Unexpected tab order before drag: {slots:?}");
                        let from=a.center();
                        // The middle half, including the 75% boundary, previews without reordering.
                        let to=point(b.right()-b.size.width*0.125,b.center().y);
                        #[cfg(target_os="macos")]
                        win.defer(cx,move|win,_|{
                            use objc2_app_kit::NSEventType as Event;
                            post_mac_mouse(win,Event::LeftMouseDown,from,1,false,false);
                            // The first drag sample starts GPUI's drag. The next chooses the slot.
                            post_mac_mouse(win,Event::LeftMouseDragged,from+point(px(16.),px(0.)),1,false,false);
                            post_mac_mouse(win,Event::LeftMouseDragged,to,1,false,false);
                            post_mac_mouse(win,Event::LeftMouseUp,to,1,false,false);
                        });
                        #[cfg(target_os="linux")]
                        pointer_gesture(from,to,1,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    68 if ui.state.order.get(1)==Some(&renamed_tab)=>{
                        println!("Tab drag changed the authoritative workspace order.");
                        if !ui.touch.enabled{return Ok(true);}
                        let p=point(win.viewport_size().width-px(32.),win.viewport_size().height-px(32.));
                        pointer_gesture(p,p,1,win,cx); &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    69 if ui.touch.strip=>{
                        let pane=ui.pane.unwrap();
                        touch_font=ui.metadata[&pane]["font_size"].as_i64().unwrap();
                        let p=point(win.viewport_size().width/2.+px(24.),win.viewport_size().height-px(78.));
                        pointer_gesture(p,p,1,win,cx); &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    70 if ui.pane.and_then(|id|ui.metadata[&id]["font_size"].as_i64())==Some(commands::font_step(touch_font,true))=>{
                        let p=point(win.viewport_size().width/2.-px(24.),win.viewport_size().height-px(78.));
                        pointer_gesture(p,p,1,win,cx); &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    71 if ui.pane.and_then(|id|ui.metadata[&id]["font_size"].as_i64())==Some(commands::font_step(commands::font_step(touch_font,true),false))=>{
                        let p=point(win.viewport_size().width-px(32.),win.viewport_size().height-px(78.));
                        pointer_gesture(p,p,1,win,cx); &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    72 if !ui.touch.strip=>{
                        println!("Touch-profile pointer input opened and closed the key strip and changed the active pane font in both directions.");
                        ui.dictation.set_target(&ui.workspace,ui.pane.unwrap(),None);
                        ui.dictation.draft=crate::address_field::Field::new("fixture73".into());
                        ui.release_dictation_insert(cx)?;
                        ui.release_dictation_insert(cx)?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    73 if ui.dictation.draft.text.is_empty() && frame_contains(ui,"fixture73")=>{
                        anyhow::ensure!(!frame_contains(ui,"fixture73fixture73"),"Dictation delivered twice");
                        println!("Synthetic dictation draft reached the pinned terminal once and cleared after acknowledgement.");
                        pointer_gesture(point(px(80.),px(ui.tab_bar_height()+17.)),point(px(600.),px(350.)),1,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    74 if ui.docks.insets(1280.,760.)[0]==0.=>{
                        anyhow::ensure!(cx.windows().iter().any(|w|w.downcast::<dock::FloatingPanel>().is_some()),"Missing floating Sessions window");
                        // Godot's drag back: the left dock under the pointer previews
                        // Sessions (index 1), the same layout on every evaluation, and
                        // the release docks it there.
                        let at=point(px(20.),px(300.));
                        ui.preview_floating(1,at,win,cx);
                        let first=serde_json::to_value(ui.docks.preferences())?;
                        ui.preview_floating(1,at,win,cx);
                        anyhow::ensure!(ui.docks.previewing(1),"The left dock did not preview the floating Sessions panel");
                        anyhow::ensure!(serde_json::to_value(ui.docks.preferences())?==first,"The dock preview changed between evaluations");
                        ui.finish_floating_move(1,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    75 if ui.docks.insets(1280.,760.)[0]>0. && !cx.windows().iter().any(|w|w.downcast::<dock::FloatingPanel>().is_some())=>{
                        println!("Sessions undocked into a native window and redocked on the left.");
                        stage += 1;
                        ui.perform(Action::NewPaneRight,cx)?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    77 if ui.pane_rects.len()==2=>{
                        let tab=ui.tab.unwrap();
                        let area=ui.state.tabs[&tab].area;
                        let initial=ui.sheet_projection(win,area);
                        let pane=ui.pane.unwrap();
                        ui.perform(Action::FitToPane,cx)?;
                        let rect=ui.pane_rects[&pane_id::address(pane)];
                        anyhow::ensure!(ui.frame_target(ui.framing,area)==(rect,0.9) && ui.sheet_projection(win,area)!=initial,"Fit to Pane did not frame the focused pane");
                        ui.perform(Action::FitToPane,cx)?;
                        anyhow::ensure!(ui.sheet_projection(win,area)==initial,"Repeating Fit to Pane lost the starting viewport");
                        ui.perform(Action::FitToAllPanes,cx)?;
                        anyhow::ensure!(ui.frame_target(ui.framing,area).1==0.92,"Fit to All Panes lost its margin");
                        ui.perform(Action::Overview,cx)?;
                        anyhow::ensure!(ui.sheet_projection(win,area).0 < initial.0/3.,"Overview did not include the outer canvas");
                        ui.perform(Action::FitToMainView,cx)?;
                        anyhow::ensure!(ui.sheet_projection(win,area)==initial,"Main frame changed after returning from Overview");
                        println!("Pane framing, return-to-previous framing, fit all, and flat overview verified before pointer editing.");
                        let dividers=ui.state.layout.tabs[&tab].dividers(area);
                        let [x,y,w,h]=dividers[0].rect;
                        divider_x=x;
                        let (scale,ox,oy)=ui.sheet_projection(win,area);
                        let p=point(px(ox+(x+w/2.-area[0])*scale),px(ui.tab_bar_height()+oy+(y+h/2.-area[1])*scale));
                        pointer_gesture(p,p+point(px(48.),px(0.)),1,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    78 if ui.tab.is_some_and(|t|ui.state.layout.tabs[&t].dividers(ui.state.tabs[&t].area).first().is_some_and(|d|d.rect[0]>divider_x+10.))=>{
                        println!("Pointer drag resized the tiled divider in the server workspace.");
                        ui.perform(Action::ToggleTiling,cx)?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    79 if !ui.state.layout.tabs[&ui.tab.unwrap()].enabled=>{
                        let t=ui.tab.unwrap();
                        let area=ui.state.tabs[&t].area;
                        let key=pane_id::address(ui.subscribed.iter().last().unwrap().0);
                        if free_pane.0.is_empty() {
                            let mut layout=ui.state.layout.tabs[&t].clone();
                            let pos=[area[0]+area[2]*0.3,area[1]+area[3]*0.3];
                            let size=[area[2]*0.3,area[3]*0.3];
                            layout.set_rect(&key,Some(pos),Some(size),area)?;
                            free_pane=(key,[pos[0],pos[1],size[0],size[1]]);
                            ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,"edit":{"op":"tab","tab":t,"layout":layout,"settings":null}}))?;
                            return Ok(false);
                        }
                        if ui.pane_rects[&key]!=free_pane.1 {return Ok(false);}
                        let (scale,ox,oy)=ui.sheet_projection(win,area);
                        let rect=ui.pane_rects[&key];
                        let p=point(px(ox+(rect[0]+rect[2]/2.-area[0])*scale),px(ui.tab_bar_height()+oy+(rect[1]+10.-area[1])*scale));
                        pointer_gesture(p,p+point(px(-48.),px(0.)),1,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    80 if ui.state.layout.tabs[&ui.tab.unwrap()].window(&free_pane.0).is_some_and(|w|w.rect[0]<free_pane.1[0]-10.)=>{
                        let t=ui.tab.unwrap();
                        let area=ui.state.tabs[&t].area;
                        let (scale,ox,oy)=ui.sheet_projection(win,area);
                        let [x,y,w,h]=ui.pane_rects[&free_pane.0];
                        let p=point(px(ox+(x+w-area[0])*scale-6.),px(ui.tab_bar_height()+oy+(y+h-area[1])*scale-6.));
                        pointer_gesture(p,p-point(px(35.),px(35.)),1,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    81 if ui.state.layout.tabs[&ui.tab.unwrap()].window(&free_pane.0).is_some_and(|w|w.rect[2]<free_pane.1[2]-10. && w.rect[3]<free_pane.1[3]-10.)=>{
                        println!("Pointer drag moved and resized a free pane in the server workspace.");
                        ui.select(ui.state.order.first().copied())?;
                        win.resize(size(px(if cfg!(target_os="macos"){310.}else{230.}),px(600.)));
                        cx.notify();
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    82 if win.viewport_size().width<=px(310.)=>{
                        // One wheel notch moves the strip 64 points, as Godot's TabStrip.
                        strip_wheel(ui, -1.,win,cx)?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    83 if strip_offset(ui)==64.=>{
                        anyhow::ensure!(ui.tab==ui.state.order.first().copied(),"Browsing the strip changed the active tab");
                        strip_wheel(ui, 1.,win,cx)?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    84 if strip_offset(ui)==0.=>{
                        ui.select(ui.state.order.last().copied())?;
                        cx.notify();
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    85 if strip_offset(ui)>64.=>{
                        println!("The narrow tab strip scrolls in both directions and reveals the active tab after selection.");
                        detached=Some((ui.tab.unwrap(),ui.pane.unwrap(),ui.workspace.clone()));
                        &["d","e","t","8","5"]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    86 if frame_contains(ui,"det85")=>{
                        let p=point(px(if cfg!(target_os="macos"){138.}else{60.}),px(23.));
                        pointer_gesture(p,point(win.viewport_size().width+px(45.),px(120.)),1,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    87 if detached.as_ref().is_some_and(|(t,_,_)|!ui.state.tabs.contains_key(t))=>{
                        let (tab,pane,source)=detached.as_ref().unwrap();
                        let mut ok=false;
                        for handle in cx.windows().into_iter().filter(|h|h.window_id()!=win.window_handle().window_id()).filter_map(|h|h.downcast::<Desktop>()){
                            ok|=handle.update(cx,|child,w,cx|{
                                if child.workspace==*source || child.tab!=Some(*tab) || child.pane!=Some(*pane) || !frame_contains(child,"det85"){return false}
                                w.defer(cx,|w,cx|{for k in ["x","8","7"]{w.dispatch_keystroke(Keystroke::parse(k).unwrap(),cx);}});
                                true
                            })?;
                        }
                        if !ok{return Ok(false);}
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    88=>{
                        let written=cx.windows().into_iter().filter(|h|h.window_id()!=win.window_handle().window_id()).filter_map(|h|h.downcast::<Desktop>()).any(|h|h.update(cx,|child,_,_|child.messages.latest().is_none() && frame_contains(child,"det85x87")).unwrap_or(false));
                        if !written{return Ok(false);}
                        println!("Dragging beyond the workspace window transferred its tab, preserved its live terminal, and accepted keyboard input in the new native window.");
                        ui.perform(Action::NewChromium,cx)?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    89=>{
                        let Some((&id,b))=ui.metadata.iter().find(|(id,m)|**id>pane_id::CHROMIUM_BASE && m["tab"].as_u64()==ui.tab)else{return Ok(false)};
                        linked_browser=Some((id,b["owner"].as_u64().unwrap()));
                        ui.request(json!({"type":"regroup","pane":pane_id::address(id),"browser_only":true}))?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    90=>{
                        let (id,_)=linked_browser.unwrap();
                        let Some(tab)=ui.metadata.get(&id).and_then(|m|m["tab"].as_u64()).filter(|&t|ui.linked_chromium(t))else{return Ok(false)};
                        ui.detach_tab(tab,None,win,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    91=>{
                        let (id,owner)=linked_browser.unwrap();
                        let tab=ui.metadata[&id]["tab"].as_u64().unwrap();
                        let windows=cx.windows().into_iter().filter(|h|h.window_id()!=win.window_handle().window_id()).filter_map(|h|h.downcast::<Desktop>());
                        let mut ready=None;

                        for h in windows{
                            let found=h.update(cx,|child,_,_|{
                                let same=child.workspace==ui.workspace;

                                same && child.visible_tabs().as_ref()==[tab] && child.browsers.contains_key(&id)
                            })?;
                            if found {ready=Some(h);}
                        }
                        let Some(child)=ready else{

                            return Ok(false);
                        };
                        anyhow::ensure!(!ui.visible_tabs().contains(&tab) && ui.visible_tabs().contains(&ui.metadata[&owner]["tab"].as_u64().unwrap()),"Detached browser did not separate from owner");
                        child.update(cx,|_,w,_|w.remove_window())?;
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    92=>{
                        let (id,_)=linked_browser.unwrap();
                        let tab=ui.metadata[&id]["tab"].as_u64().unwrap();
                        if !ui.visible_tabs().contains(&tab){return Ok(false);}
                        ui.select(Some(tab))?;
                        if !ui.browsers.contains_key(&id){return Ok(false);}
                        println!("Cross-tab Chromium stayed with its owning terminal, rendered in a separate native window, and returned to the original strip after closing that window.");
                        stage += 1;
                        ui.toggle_panel(3,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    94=>{
                        let sampled=cx.windows().into_iter().filter(|h|h.window_id()!=win.window_handle().window_id()).filter_map(|h|h.downcast::<Desktop>()).any(|h|h.update(cx,|other,_,_|other.workspace!=ui.workspace && other.resource_subscription==Some(true) && !other.resource_samples.is_empty()).unwrap_or(false));
                        if !sampled{return Ok(false);}
                        ui.toggle_panel(3,cx);
                        &[]
                    }
                    #[cfg(any(target_os="macos",target_os="linux"))]
                    95=>{
                        let stopped=cx.windows().into_iter().filter(|h|h.window_id()!=win.window_handle().window_id()).filter_map(|h|h.downcast::<Desktop>()).all(|h|h.update(cx,|other,_,_|other.resource_subscription==Some(false)).unwrap_or(false));
                        if !stopped{return Ok(false);}
                        println!("Resource Monitor subscribed across native session windows and released those subscriptions on close.");
                        return Ok(true);
                    }
                    _ => return Ok(false),
                };
                if matches!(stage, 47 | 51) && !shell_input_ready(ui,win,cx,&mut input_paint) {
                    return Ok(false);
                }
                // Event dispatch can update this entity. Release its borrow first.
                let keys = keys.to_vec();
                win.defer(cx, move |win, cx| {
                    for key in keys {
                        let key = Keystroke::parse(key).unwrap();
                        #[cfg(target_os = "macos")]
                        if stage == 0 && key.key == "enter" {
                            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                            if let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(win).unwrap().as_raw() {
                                unsafe extern "C" { fn gft_post_fixture_return(view: *mut std::ffi::c_void); }
                                unsafe { gft_post_fixture_return(view.ns_view.as_ptr()); }
                                continue;
                            }
                        }
                        win.dispatch_keystroke(key, cx);
                    }
                });
                stage += 1;
                Ok(false)
            });
            match result {
                Ok(Ok(false)) => continue,
                Ok(Ok(true)) if tab_search_input => println!("PASS tab search candidate bounds, Hangul composition, commit, undo and redo"),
                Ok(Ok(true)) if tab_search => println!("Passed tab search caret bounds."),
                #[cfg(target_os = "macos")]
                Ok(Ok(true)) if about_focus => println!("About opened from Servers and restored workspace focus after reopening."),
                #[cfg(target_os = "macos")]
                Ok(Ok(true)) if mod_drag => println!("Passed off-panel mouse capture."),
                Ok(Ok(true)) if appearance => println!("OSC 11 confirmed the Appearance background before, during and after a world override."),
                Ok(Ok(true)) if world_setting => println!("World font size applied without a warning and preserved the remembered corner radius."),
                Ok(Ok(true)) if key_save.is_some() => println!("Canceled key saves left the reopened form intact after both success and failure."),
                Ok(Ok(true)) if split_fit_only => println!("Passed split and fit replay."),
                Ok(Ok(true)) if strip_close.is_some() => println!("A touch close held through a drag and released on the next timer while idle."),
                Ok(Ok(true)) if flight_windows.is_some() => println!("Both interrupted session transitions retained their own painted regions. A tab switch freed its window's session flight and left the other window's flight running. The reverse switch discarded the moving tabs."),
                Ok(Ok(true)) if access_reconnect.is_some() => println!("Remote Access invalidated its old form and preserved an unrelated reply on the replacement connection."),
                Ok(Ok(true)) if credential_validation => println!("Remote Access validated before the credential write and retained the draft across failure."),
                Ok(Ok(true)) if font_ownership.is_some() => println!("Stale and closed font workers preserved the surviving download and its verified cache file."),
                Ok(Ok(true)) if pending_font => println!("Advanced Fonts preserved the in-flight request and closed on its reply."),
                Ok(Ok(true)) if filetree_editor.is_some() => println!("Closing from the editor suppressed the tree theme and preserved the owner theme."),
                Ok(Ok(true)) if attachment_trial => println!("Partial upload reached the fixture terminal."),
                #[cfg(target_os = "macos")]
                Ok(Ok(true)) if owned_close => println!("Owned Quit and Close Window focus replays passed."),
                Ok(Ok(true)) if dock_capture.is_some() => println!("Dock touch capture replay passed."),
                Ok(Ok(true)) if scroll_capture.is_some() => println!("Scrollbar capture replay passed."),
                Ok(Ok(true)) if new_pane_physics.is_some() => println!("New pane physics replay passed."),
                Ok(Ok(true)) if resource_monitor_scroll.is_some() => println!("Resource Monitor horizontal scroll replay passed."),
                Ok(Ok(true)) if tab_reorder.is_some() => println!("Touch tab reorder replay passed."),
                Ok(Ok(true)) if tab_close.is_some() => println!("Touch tab close replay passed."),
                Ok(Ok(true)) if menu_press.is_some() => println!("Touch menu press replay passed."),
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                Ok(Ok(true)) if expand_touch.is_some() => println!("Touch expand replay passed."),
                Ok(Ok(true)) if remote_display.is_some() => println!("Remote window replay passed."),
                Ok(Ok(true)) if monitor_success => println!("Closed monitor dialog applied a two-window arrangement."),
                Ok(Ok(true)) if monitor_rejection => println!("Closed monitor dialog preserved server rejection."),
                Ok(Ok(true)) if editor_ime => println!("Marked Hangul survived field switching and a native Rename click; Return committed and Escape canceled composition."),
                Ok(Ok(true)) if mod_timer => println!("Render and timer actions ran with docks hidden and no pointer input."),
                Ok(Ok(true)) if std::env::var_os("GRAFFITTY_TEST_AGENTS_PANEL").is_some() => println!("Passed Agents compact selection and expansion."),
                Ok(Ok(true)) if std::env::var_os("GRAFFITTY_TEST_SESSIONS_PANEL").is_some() => println!("Passed Sessions reorder and compact activation."),
                Ok(Ok(true)) if std::env::var_os("GRAFFITTY_TEST_GRAPH_PORTS").is_some() => println!("Passed graph socket drag."),
                Ok(Ok(true)) if std::env::var_os("GRAFFITTY_TEST_PANE_STRIP").is_some() => println!("Passed pane-strip zoom transitions."),
                Ok(Ok(true)) if palette_history => println!("Palette Undo and Redo preserved Hangul commits and reopening cleared history."),
                #[cfg(any(debug_assertions, feature = "terminal-bench"))]
                Ok(Ok(true)) if mod_overlay.is_some() => println!("Passed the mod overlay replay."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if env_defaults => println!("Passed session environment settings."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if frame_load.is_some() => println!("Passed real PTY foreground frame-load replay."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if scroll_speed.is_some() => println!("Passed terminal scroll speed settings."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if agent_keys.is_some() => println!("Passed Godot agent shortcut order in both directions."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if physics_menu.is_some() => println!("Passed per-tab physics menu and palette."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if stash_drop.is_some() => println!("Passed zoomed-out stashed pane drops, plain and across a newer revision."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if wire_menu.is_some() => println!("Passed two-wire context menu and drag smoke."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if sessions_window.is_some() => println!("Sessions window passed. Both original shell PIDs survived."),
                Ok(Ok(true)) if window_lists => println!("Tab-strip overscroll stayed local to each window and settled after the other closed."),
                Ok(Ok(true)) if dialog_ime => println!("Passed terminal IME key ownership and UTF-16 composition in the palette and Rename."),
                Ok(Ok(true)) if mouse_binding => println!("Passed mouse binding editor and native back button."),
                Ok(Ok(true)) if links => println!("Passed terminal hyperlink context menu smoke."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if join_hover => println!("Session-hover canvas join moved the original pane into the destination tab."),
                Ok(Ok(true)) if cancel_hover => println!("Canceled session hover restored the source session, tab and pane."),
                Ok(Ok(true)) if expansion_round_trip => println!("Expanded pane, focus and dimensions survived the session round trip."),
                Ok(Ok(true)) if last_session_only => println!("Passed Last Session round trip."),
                Ok(Ok(true)) if tab_close_only => println!("Passed inactive browser tab close and last-tab cancellation."),
                Ok(Ok(true)) if drop_only => println!("Passed GPUI pane-drop regression."),
                Ok(Ok(true)) if settings_input => println!("Passed settings Tab and Shift-Tab order, Effects rows for every zoom and blur mode, Bell color picker IME isolation, Selection bypass, close prompt key routing, and Effects range rejection."),
                #[cfg(target_os="macos")]
                Ok(Ok(true)) if gpu_test && !chromium => println!("Passed Chromium stream and page input replay."),
                Ok(Ok(true)) => println!(
                    "Passed GPUI input, terminal replay, new tab, split pane, copy mode, Unicode composition, and command palette."
                ),
                other => {
                    eprintln!("GPUI smoke failed: {other:?}");
                    let _=handle.update(cx,|ui,_,_|ui.connection.stop_owned());
                    std::process::exit(1);
                }
            }
            cx.update(|cx| cx.quit());
            break;
        }
    })
    .detach();
}

fn click_fixture_tab(
    ui: &Desktop,
    second: bool,
    y: i32,
    win: &mut Window,
    cx: &mut Context<Desktop>,
) -> Result<()> {
    use anyhow::Context as _;
    let id = ui.state.order.get(usize::from(second)).context("Missing fixture tab")?;
    let slots = ui.tab_hit_bounds.borrow();
    let (_, bounds) = slots.iter().find(|(tab, _)| tab == id).context("Missing rendered tab")?;
    let x = f32::from(bounds.center().x);
    drop(slots);
    fixture_click(point(px(x), px(y as f32)), MouseButton::Left, win, cx)
}

#[cfg(target_os = "macos")]
fn editor_button_ready(
    ui: &Desktop,
    win: &mut Window,
    cx: &mut Context<Desktop>,
    key: &str,
    aim: &mut Option<Point<Pixels>>,
) -> Result<bool> {
    use objc2_app_kit::NSEventType as Event;
    // The first draw can precede the window's saved size and UI scale.
    // Click the settled frame without forcing another draw between aim and press.
    let Some(at) = cx.global::<mouse_binding::Probe>().controls.get(key).copied() else {
        return Ok(false);
    };
    if aim.replace(at) != Some(at) {
        cx.notify();
        return Ok(false);
    }
    let body = ui.lists.get("editor-panel", false).handle().bounds();
    let viewport = Bounds::new(Point::default(), win.viewport_size());
    anyhow::ensure!(viewport.contains(&at) && at.y >= body.bottom(),
        "{key} must stay visible below the form, got {at:?}, body {body:?}, viewport {viewport:?}");
    *aim = None;
    println!("Clicking {key} at {at:?} in {viewport:?}");
    post_mac_mouse(win, Event::LeftMouseDown, at, 1, false, false);
    post_mac_mouse(win, Event::LeftMouseUp, at, 1, false, false);
    Ok(true)
}

fn fixture_click(
    p: Point<Pixels>,
    button: MouseButton,
    _win: &mut Window,
    _cx: &mut Context<Desktop>,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        mouse_gesture(p, p, 1, button == MouseButton::Right, _win, _cx);
        Ok(())
    }
    // The mobile clients have no synthetic-click fixtures.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        anyhow::bail!("No fixture clicks at {p:?} ({button:?}) on mobile")
    }
    #[cfg(target_os = "linux")]
    {
        x11_click(
            f32::from(p.x) as i32,
            f32::from(p.y) as i32,
            if button == MouseButton::Right { 3 } else { 1 },
        )
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
        };
        let handle = HasWindowHandle::window_handle(_win)
            .map_err(|e| anyhow::anyhow!("Fixture window handle unavailable: {e}"))?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            anyhow::bail!("Expected a Win32 fixture window");
        };
        let physical = |v: Pixels| (f32::from(v) * _win.scale_factor()).round() as i16 as u16;
        let position = (u32::from(physical(p.x)) | u32::from(physical(p.y)) << 16) as isize;
        let (down, up, pressed) = if button == MouseButton::Right {
            (WM_RBUTTONDOWN, WM_RBUTTONUP, 2)
        } else {
            (WM_LBUTTONDOWN, WM_LBUTTONUP, 1)
        };
        for (message, buttons) in [(WM_MOUSEMOVE, 0), (down, pressed), (up, 0)] {
            if unsafe { PostMessageW(handle.hwnd.get() as _, message, buttons, position) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        Ok(())
    }
}

/// Use XTEST against this process's visible window in an isolated X11 session.
#[cfg(target_os = "linux")]
fn x11_click(x: i32, y: i32, button: u8) -> Result<()> {
    let result = std::process::Command::new("xdotool")
        .args([
            "search",
            "--onlyvisible",
            "--all",
            "--pid",
            &std::process::id().to_string(),
            "--name",
            ".",
            "mousemove",
            "--window",
            "%1",
            &x.to_string(),
            &y.to_string(),
            "click",
            &button.to_string(),
        ])
        .output()?;
    anyhow::ensure!(
        result.status.success(),
        "X11 pointer dispatch failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(())
}

pub(super) struct BrowserCloseProbe {
    pub owner: gpui::EntityId,
    pub pane: u64,
    pub page: u64,
    pub bounds: std::cell::Cell<Option<Bounds<Pixels>>>,
    hovered: Option<Point<Pixels>>,
}

impl Global for BrowserCloseProbe {}

/// Hover first, then click only after the same settled button paints again.
pub(super) fn click_first_browser_close(ui: &Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> Result<bool> {
    use anyhow::Context as _;
    let pane = ui.pane.context("No active browser pane")?;
    let page = browser_tabs(ui)[0]["id"].as_u64().context("Missing browser page ID")?;
    if !cx.has_global::<BrowserCloseProbe>() {
        cx.set_global(BrowserCloseProbe {
            owner: ui.strip_owner, pane, page, bounds: Default::default(), hovered: None,
        });
        cx.notify();
        return Ok(false);
    }
    let probe = cx.global_mut::<BrowserCloseProbe>();
    anyhow::ensure!((probe.pane, probe.page) == (pane, page), "Browser close target changed before click");
    let Some(bounds) = probe.bounds.take() else { return Ok(false) };
    if ui.fit_motion.is_some() { cx.notify(); return Ok(false); }
    let center = bounds.center();
    let position = if ui.world.path() == "flat-3d" {
        ui.flat_surface.get().and_then(|(area, wall)| wall.project(area, center))
            .context("Browser close button is outside the projected workspace")?
    } else {
        center
    };
    if probe.hovered.is_none_or(|at| (at - position).magnitude() > 0.5) {
        probe.hovered = Some(position);
        win.defer(cx, move |win, cx| {
            win.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                position, pressed_button: None, modifiers: Default::default(),
            }), cx);
            win.refresh();
        });
        cx.notify();
        return Ok(false);
    }
    cx.remove_global::<BrowserCloseProbe>();
    #[cfg(target_os = "macos")]
    fixture_click(position, MouseButton::Left, win, cx)?;
    #[cfg(not(target_os = "macos"))]
    win.defer(cx, move |win, cx| {
        win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
            position, button: MouseButton::Left, click_count: 1, ..Default::default()
        }), cx);
        win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
            position, button: MouseButton::Left, click_count: 1, ..Default::default()
        }), cx);
    });
    Ok(true)
}

fn browser_tabs(ui: &Desktop) -> &[Value] {
    ui.pane
        .and_then(|id| ui.metadata.get(&id))
        .and_then(|m| m["state"]["tabs"].as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// Signal the capture helper only after the fixture text has a drawable frame.
pub fn visual_fixture(handle: WindowHandle<Desktop>, cx: &mut App) {
    #[cfg(target_os = "macos")]
    if std::env::args().any(|a| a == "--test-agent-shortcuts") || ["GRAFFITTY_TEST_PANE_STRIP", "GRAFFITTY_TEST_GRAPH_PORTS", "GRAFFITTY_TEST_SESSIONS_PANEL", "GRAFFITTY_TEST_AGENTS_PANEL"].iter().any(|key| std::env::var_os(key).is_some()) {
        verify(handle, cx);
        return;
    }
    #[cfg(all(debug_assertions, target_os = "macos"))]
    if drop_frame_directory().is_some() && std::env::args().any(|arg| arg == "--test-pane-drop") {
        verify(handle, cx);
        return;
    }

    cx.spawn(async move |cx| {
        let start = Instant::now();
        #[cfg(target_os = "macos")]
        let mut indicator_stage = 0;
        #[cfg(target_os = "macos")]
        let mut header_stage = 0;
        let ripple = std::env::var_os("GRAFFITTY_TEST_SHEET_RIPPLE").is_some();

        while start.elapsed() < Duration::from_secs(20) {
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
            let ready = handle.update(cx, |ui, window, cx| {
                let count = match std::env::var("GRAFFITTY_VISUAL_SCENE").as_deref() {
                    Ok("horizontal" | "vertical") => 2,
                    _ => 1,
                };
                let ready = ui.frames.len() == count
                    && ui.frames.values().all(|frame| {
                        frame.lines.iter().any(|row| {
                            row.iter()
                                .map(|cell| cell.2.as_str())
                                .collect::<String>()
                                .contains("Flat 2D fixture")
                        })
                    });
                if ready {
                    #[cfg(target_os = "macos")]
                    if std::env::var_os("GRAFFITTY_TEST_INDICATORS").is_some() {
                        let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
                        window.set_window_title("Flat 2D fixture");
                        if !dir.join("gpui.png").is_file() {
                            return false;
                        }
                        let stages = ["pan", "fit", "return"];
                        let name = stages[indicator_stage];
                        let ready = dir.join(format!("gpui-{name}.ready"));
                        if !ready.exists() {
                            if name == "fit" {
                                let area = ui.state.tabs[&ui.tab.unwrap()].area;
                                let rect = ui.pane_rects[&pane_id::address(ui.pane.unwrap())];
                                let (scale, x, y) = ui.sheet_projection(window, area);
                                let title = point(
                                    px(x + (rect[0] + 32. - area[0]) * scale),
                                    px(ui.tab_bar_height() + y + (rect[1] + 13. - area[1]) * scale),
                                );
                                pointer_gesture(title, title, 2, window, cx);
                            } else {
                                ui.pan_by(point(px(120.), px(80.)), window);
                            }
                            cx.notify();
                            std::fs::write(ready, []).unwrap();
                        }
                        if dir.join(format!("gpui-{name}.png")).exists() {
                            indicator_stage += 1;
                        }
                        return indicator_stage == stages.len();
                    }
                    if let Ok(reference) = std::env::var("GRAFFITTY_TEST_LAYOUT_CAMERA") {
                        let reference: Value = serde_json::from_str(&reference).unwrap();
                        let target = reference["center"].as_array().unwrap();
                        let zoom: f32 = std::env::var("GRAFFITTY_TEST_LAYOUT_ZOOM").unwrap().parse().unwrap();
                        let area = ui.state.tabs[&ui.tab.unwrap()].area;
                        // Zoom relinquishes Main sizing. Wait until startup resizing and
                        // its server acknowledgement have settled on the reference layout.
                        if window.viewport_size() != size(px(1280.), px(800.))
                            || ui.main_size.ticket.is_some()
                            || reference["area"] != json!(area)
                        {
                            return false;
                        }
                        let (scale, ox, oy) = ui.sheet_projection(window, area);
                        let at = window.viewport_size() / 2.;
                        let center = [area[0] + (f32::from(at.width)-ox)/scale,
                            area[1] + (f32::from(at.height)-ui.chrome_height()-oy)/scale];
                        let delta = std::array::from_fn(|i| (center[i]-target[i].as_f64().unwrap() as f32)*zoom);
                        if (zoom-scale).abs() > 0.00001 || delta.iter().any(|v| v.abs() > 0.01) {
                            ui.transform_workspace(zoom/scale, point(at.width,at.height), delta, window, cx);
                            return false;
                        }
                        let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
                        std::fs::write(dir.join("gpui-camera.json"), json!({"zoom":[scale,scale],"center":center,"area":area}).to_string()).unwrap();
                        window.set_window_title("Flat 2D fixture");
                        window.refresh();
                        let captured = dir.join("gpui.png").is_file();
                        #[cfg(target_os = "macos")]
                        if captured && std::env::var_os("GRAFFITTY_TEST_HEADER_HOVER").is_some() {
                            return header_hover_step(ui, window, &dir, &mut header_stage);
                        }
                        if std::env::var_os("GRAFFITTY_TEST_BORDER_FRAMES").is_some() {
                            return dir.join("border-2.png").is_file();
                        }
                        return captured;
                    }
                    if ripple && let Some(tab) = ui.tab.and_then(|id| ui.state.tabs.get(&id)) {
                        let area = tab.area;
                        let scale = ui.sheet_projection(window, area).0;
                        if (scale - 1.).abs() > 0.0001 {
                            let center = point(window.viewport_size().width / 2., window.viewport_size().height / 2.);
                            ui.zoom_workspace(1. / scale, center, window, cx);
                        }
                        else if let Some(cursor) = ui.composition.cursor {
                            // Frame the typed cell inside the captured window at native scale.
                            ui.pan_by(point(px(235.), px(245.)) - cursor.origin, window);
                        }
                        // The capture helper sets the final window size before injecting input.
                        if std::env::var_os("GRAFFITTY_TEST_EVIDENCE").is_some_and(|dir| PathBuf::from(dir).join("gpui.png").is_file()) {
                            let zoom = ui.sheet_projection(window, area).0;
                            eprintln!("Ripple fixture zoom {zoom:.4}, font {} size {:?}, cell {:?}, backing {}, window {:?}", ui.fonts.family, ui.pane.and_then(|id|ui.frames.get(&id)).map(|f|f.font_size), ui.pane.map(|id|ui.cell(id)), window.scale_factor(), window.viewport_size());
                            return true;
                        }
                    }
                    window.refresh();
                    window.set_window_title("Flat 2D fixture");
                    cx.notify();
                }
                ready && !ripple
            });
            if matches!(ready, Ok(true)) {
                return;
            }
        }
        eprintln!("The terminal fixture did not arrive before capture.");
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn header_hover_step(ui: &Desktop, win: &Window, dir: &std::path::Path, stage: &mut usize) -> bool {
    use objc2_app_kit::NSEventType as Event;
    let index = *stage / 7;
    let mut panes: Vec<_> = ui.pane_rects.iter().collect();
    panes.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
    let (key, rect) = panes[index];
    let pane = pane_id::parse(key).unwrap();
    let area = ui.state.tabs[&ui.tab.unwrap()].area;
    let (scale, ox, oy) = ui.sheet_projection(win, area);
    let left = ox + (rect[0] - area[0]) * scale;
    let top = ui.tab_bar_height() + oy + (rect[1] - area[1]) * scale;
    let title = point(px(left + 60.), px(top + 13.));
    let outside = point(title.x, px(top + 80.));
    let close = point(px(left + rect[2] * scale - 20.), title.y);
    let entered = format!("gpui-header-{index}-entered");
    let exited = format!("gpui-header-{index}-exited");
    match *stage % 7 {
        0 => post_mac_mouse(win, Event::MouseMoved, title, 0, false, false),
        1 => {
            if ui.hovered_header != Some(pane) { return false; }
            std::fs::write(dir.join(format!("{entered}.ready")), []).unwrap();
        }
        2 => {
            if !dir.join(format!("{entered}.png")).is_file() { return false; }
            post_mac_mouse(win, Event::MouseMoved, outside, 0, false, false);
        }
        3 => {
            if ui.hovered_header.is_some() { return false; }
            std::fs::write(dir.join(format!("{exited}.ready")), []).unwrap();
        }
        4 => {
            if !dir.join(format!("{exited}.png")).is_file() { return false; }
            // Deliver a down without a preceding move to the hidden Close slot.
            post_mac_mouse(win, Event::LeftMouseDown, close, 1, false, false);
        }
        5 => {
            if ui.geometry.is_none() || ui.pane != Some(pane) { return false; }
            post_mac_mouse(win, Event::LeftMouseUp, close, 1, false, false);
        }
        _ => {
            if ui.geometry.is_some() || ui.pending_close.is_some() { return false; }
            if index == 1 {
                std::fs::write(dir.join("header-hover.passed"), []).unwrap();
                return true;
            }
        }
    }
    *stage += 1;
    false
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
/// How far the tab strip has scrolled, in points.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn strip_offset(ui: &Desktop) -> f32 {
    -f32::from(ui.lists.get("tab-strip", true).handle().offset().x)
}

/// One notched wheel step over the tab strip, through the strip's wheel
/// hook; positive `lines` scrolls toward the start.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn strip_wheel(ui: &Desktop, lines: f32, window: &mut Window, cx: &mut Context<Desktop>) -> anyhow::Result<()> {
    let list = ui.lists.get("tab-strip", true);
    let event = gpui::ScrollEvent {
        position: list.handle().bounds().center(),
        delta: gpui::ScrollDelta::Lines(point(0., lines)),
        ..Default::default()
    };
    anyhow::ensure!(list.wheel_hook(&event), "The tab strip ignored a wheel notch");
    cx.notify();
    window.refresh();
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn pointer_gesture(
    from: Point<Pixels>,
    to: Point<Pixels>,
    count: usize,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) {
    mouse_gesture(from, to, count, false, window, cx);
}

#[cfg(target_os = "linux")]
fn modified_mouse_gesture<T: 'static>(
    from: Point<Pixels>,
    to: Point<Pixels>,
    count: usize,
    right: bool,
    alt: bool,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    window.defer(cx, move |window, cx| {
        let title = format!(
            "gpui-fixture-{}",
            window.window_handle().window_id().as_u64()
        );
        window.set_window_title(&title);
        window.refresh();
        window.draw(cx).clear(cx);
        let scaled = |p: Pixels| (f32::from(p) * window.scale_factor()).round().to_string();
        let button = if right { "3" } else { "1" };
        let mut mouse = std::process::Command::new("xdotool");
        mouse.args([
            "search",
            "--onlyvisible",
            "--all",
            "--pid",
            &std::process::id().to_string(),
            "--name",
            &format!("^{title}$"),
            "windowraise",
            "%1",
            "mousemove",
            "--window",
            "%1",
            &scaled(from.x),
            &scaled(from.y),
        ]);
        if alt {
            mouse.args(["windowfocus", "%1", "keydown", "Alt_L"]);
        }
        if from == to {
            mouse.args(["click", "--repeat", &count.to_string(), button]);
        } else {
            mouse.args([
                "mousedown",
                button,
                "sleep",
                "0.05",
                "mousemove",
                "--window",
                "%1",
                &scaled(to.x),
                &scaled(to.y),
                "sleep",
                "0.05",
                "mouseup",
                button,
            ]);
        }
        if alt {
            mouse.args(["keyup", "Alt_L"]);
        }
        assert!(
            mouse.status().expect("xdotool").success(),
            "X11 fixture pointer failed"
        );
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn mouse_gesture<T: 'static>(
    from: Point<Pixels>,
    to: Point<Pixels>,
    count: usize,
    right: bool,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    modified_mouse_gesture(from, to, count, right, false, window, cx);
}
#[cfg(target_os = "macos")]
fn modified_mouse_gesture<T: 'static>(
    from: Point<Pixels>,
    to: Point<Pixels>,
    count: usize,
    right: bool,
    alt: bool,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    use objc2_app_kit::NSEventType as Event;
    window.defer(cx, move |window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        let post = |kind, pos| post_mac_mouse(window, kind, pos, count, right, alt);
        post(
            if right {
                Event::RightMouseDown
            } else {
                Event::LeftMouseDown
            },
            from,
        );
        if from != to {
            if right && !alt {
                // Re-entering a tracking area mid-pan must keep the capture.
                let middle = from + (to - from) * 0.5;
                post(Event::RightMouseDragged, middle);
                post_mac_mouse(window, Event::MouseMoved, from, count, false, false);
            }
            post(
                if right {
                    Event::RightMouseDragged
                } else {
                    Event::LeftMouseDragged
                },
                to,
            );
        }
        post(
            if right {
                Event::RightMouseUp
            } else {
                Event::LeftMouseUp
            },
            to,
        );
    });
}

#[cfg(target_os = "macos")]
fn post_mac_mouse(
    window: &Window,
    kind: objc2_app_kit::NSEventType,
    pos: Point<Pixels>,
    count: usize,
    right: bool,
    alt: bool,
) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent};
    use objc2_foundation::NSPoint;
    let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).unwrap();
    let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
        unreachable!()
    };
    let native = unsafe { &*raw.ns_view.as_ptr().cast::<objc2_app_kit::NSView>() }
        .window()
        .expect("fixture window");
    let height = native.contentView().unwrap().bounds().size.height;
    // AppKit expects points. GPUI scales these back to layout units on input.
    let units = f64::from(window.logical_units_per_point());
    let location = NSPoint::new(f64::from(f32::from(pos.x)) / units, height - f64::from(f32::from(pos.y)) / units);
    let event=NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,location,
                if alt{objc2_app_kit::NSEventModifierFlags::Option}else{objc2_app_kit::NSEventModifierFlags::empty()},0.,native.windowNumber(),None,0,count as isize,1.).unwrap();
    if right {
        unsafe extern "C" {
            fn gft_post_fixture_right_click(event: *const NSEvent);
        }
        unsafe {
            gft_post_fixture_right_click(&*event);
        }
    } else {
        app.postEvent_atStart(&event, false);
    }
}

#[cfg(target_os = "macos")]
fn gpu_fixture() -> Result<String> {
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
    };
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url = format!("http://{}/", socket.local_addr()?);
    std::thread::spawn(move || -> std::io::Result<()> {
        let page = r#"<!DOCTYPE html><title>GPUI pixels</title><style>html{height:100%;background:linear-gradient(red 50%,blue 50%)}</style>
        <body>qz qz<input id="field" value="one two three" style="position:absolute;top:45%;left:20%;height:10%;width:10%" onfocus="document.title='Field ['+this.value+']'" oninput="document.title='Field ['+this.value+']'"><select style="position:absolute;top:45%;left:70%;height:10%;width:10%" onchange="document.title='Option '+this.value"><option value="first">First</option><option value="second">Second</option></select><script>if(performance.getEntriesByType("navigation")[0].type==="reload")document.title="Reload verified";onclick=e=>{if(!['SELECT','INPUT'].includes(e.target.tagName)) document.title=Math.abs(e.clientY/innerHeight-.25)<.02 && Math.abs(e.clientX/innerWidth-.5)<.02?'Top clicked':'Missed point'};let downs=0,ups=0;
        onkeydown=e=>{if(e.key==='k')downs++;if(!['SELECT','INPUT'].includes(e.target.tagName)) document.title='Key '+e.key};
        onkeyup=e=>{if(e.key==='k')document.title='Key k '+downs+'/'+(++ups)};
        const initialWidth=innerWidth;onresize=()=>document.title=innerWidth<initialWidth?'Zoom in':innerWidth>initialWidth?'Zoom out':'Zoom reset'</script>"#;
        for incoming in socket.incoming() {
            let mut stream = incoming?;
            stream.set_read_timeout(Some(Duration::from_secs(3)))?;
            if stream.read(&mut [0; 2048]).unwrap_or(0) == 0 {
                continue;
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                page.len(),
                page
            )?;
        }
        Ok(())
    });
    Ok(url)
}

#[cfg(target_os = "macos")]
fn fixture_chroma(frame: &core_video::pixel_buffer::CVPixelBuffer) -> Result<([u8; 2], [u8; 2])> {
    use core_video::pixel_buffer::kCVPixelBufferLock_ReadOnly as READ;
    anyhow::ensure!(
        frame.get_plane_count() == 2 && frame.get_height_of_plane(1) >= 4,
        "Expected an NV12 test surface"
    );
    anyhow::ensure!(
        frame.lock_base_address(READ) == 0,
        "Could not sample test surface"
    );
    // Both samples are within the retained UV plane while its read lock is held.
    let samples = unsafe {
        let base = frame.get_base_address_of_plane(1).cast::<u8>();
        let stride = frame.get_bytes_per_row_of_plane(1);
        let height = frame.get_height_of_plane(1);
        let x = (frame.get_width_of_plane(1) / 2) * 2;
        let sample = |row| {
            let at = base.add(row * stride + x);
            [*at, *at.add(1)]
        };
        (sample(height / 4), sample(3 * height / 4))
    };
    frame.unlock_base_address(READ);
    Ok(samples)
}

/// Run the platform's display discovery and native relocation with an owned test output.
pub fn hotplug(handle: WindowHandle<Desktop>, cx: &mut App) {
    cx.spawn(async move|cx|{
        let check=async {
            let baseline=handle.update(cx,|_,_,cx|cx.displays().iter().map(|d|d.id()).collect::<Vec<_>>())?;
            let executable=std::env::var_os("GRAFFITTY_TEST_VIRTUAL_DISPLAY").ok_or_else(||anyhow::anyhow!("Missing virtual display fixture executable"))?;
            let mut output=std::process::Command::new(executable).stdin(std::process::Stdio::piped()).spawn()?;
            let run=async {
                let start=Instant::now();
                let mut added=None;
                let mut removed=false;
                let mut sent=false;
                let mut second:Option<WindowHandle<Desktop>>=None;
                let mut last_probe=None;
                loop{
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    anyhow::ensure!(start.elapsed()<Duration::from_secs(35),"Hot-plug timed out (added: {}, removed: {}, input sent: {})",added.is_some(),removed,sent);
                    let displays=handle.update(cx,|_,_,cx|cx.displays().iter().map(|d|d.id()).collect::<Vec<_>>())?;
                    anyhow::ensure!(baseline.iter().all(|id| displays.contains(id)),"Original display topology changed");
                    if added.is_none(){
                        if let Some(id)=displays.iter().find(|id|!baseline.contains(id)){
                            added=Some(*id);
                            second=Some(handle.update(cx,|ui,_,cx|ui.new_window(added,cx))??);
                        }else if let Some(status)=output.try_wait()?{anyhow::bail!("Virtual display helper exited: {status}");}
                        continue;
                    }
                    let second=second.unwrap();
                    if !removed{
                        let probe=second.update(cx,|ui,w,cx|(placement::current_display(w,cx).map(|d|d.id()),ui.frames.len(),ui.messages.latest().cloned()))?;
                        if last_probe.as_ref()!=Some(&probe) {
                            eprintln!("Hot-plug window on {:?}, target {:?}, {} frames, error {:?}",probe.0,added,probe.1,probe.2);
                            last_probe=Some(probe.clone());
                        }
                        if probe.0==added && probe.1>0 {
                            drop(output.stdin.take());
                            removed=true;
                        }
                    }else if displays.len()==baseline.len(){
                        let done=second.update(cx,|ui,w,cx|{
                            if !placement::current_display(w,cx).is_some_and(|d|baseline.contains(&d.id())){return false}
                            relocation_echo(ui,w,cx,&mut sent)
                        })?;
                        if done{break;}
                    }
                }
                Ok::<_,anyhow::Error>(())
            }.await;
            drop(output.stdin.take());
            output.wait()?;
            run
        }.await;
        if let Err(e)=check{
            eprintln!("Hot-plug test failed: {e}");
            let _=handle.update(cx,|ui,_,_|ui.connection.stop_owned());
            std::process::exit(1);
        }
        println!("Virtual display added, GPUI window opened there, display removed, relocated window echoed terminal input on a surviving display.");
        cx.update(|cx| cx.quit());
    }).detach();
}

/// Wait for the focused shell to register its input handler after a pane or session switch.
fn shell_input_ready(
    ui: &Desktop,
    win: &mut Window,
    cx: &mut Context<Desktop>,
    paint: &mut Option<std::rc::Rc<std::cell::Cell<bool>>>,
) -> bool {
    let Some(id) = ui.pane.filter(|id| ui.can_target_pane(*id)) else { return false };
    if !ui.frames.contains_key(&id) || ui.session_flight.is_some() { return false; }
    let painted = paint.get_or_insert_with(|| {
        let ready = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = ready.clone();
        win.on_next_frame(move |_, _| flag.set(true));
        cx.notify();
        ready
    });
    if !painted.get() { return false; }
    *paint = None;
    true
}

fn frame_contains(ui: &Desktop, text: &str) -> bool {
    ui.frames.values().any(|f| {
        f.lines.iter().any(|row| {
            row.iter()
                .map(|cell| cell.2.as_str())
                .collect::<String>()
                .contains(text)
        })
    })
}

fn relocation_echo(
    ui: &Desktop,
    window: &mut Window,
    cx: &mut Context<Desktop>,
    sent: &mut bool,
) -> bool {
    if !*sent {
        *sent = true;
        window.defer(cx, |w, cx| {
            for ch in "afterplug".chars() {
                w.dispatch_keystroke(Keystroke::parse_with_os(&ch.to_string(), gpui::OperatingSystem::Mac).unwrap(), cx);
            }
        });
    }
    frame_contains(ui, "afterplug")
}

/// The operator chooses which monitor to disconnect by typing in the test window there.
pub fn physical_disconnect(handle: WindowHandle<Desktop>, cx: &mut App) {
    println!(
        "Move the isolated terminal onto the monitor to disconnect. Type armplug and wait for its window title to change."
    );
    cx.spawn(async move |cx| {
        let mut armed = None;
        let mut sent = false;
        let start = Instant::now();
        let run = async {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(180),
                    "Timed out waiting for the operator, monitor removal or terminal echo"
                );
                let done = handle.update(cx, |ui, w, cx| -> Result<bool> {
                    let current = placement::current_display(w, cx).map(|d| d.id());
                    if let Some(target) = armed {
                        if cx.find_display(target).is_none()
                            && current.is_some_and(|id| id != target)
                        {
                            return Ok(relocation_echo(ui, w, cx, &mut sent));
                        }
                    } else if let Some(display) = current
                        && frame_contains(ui, "armplug")
                    {
                        anyhow::ensure!(cx.displays().len() > 1, "A second monitor is required");
                        armed = Some(display);
                        w.set_window_title("Disconnect this monitor");
                        println!(
                            "Armed on {display:?}. Unplug the monitor showing this test window."
                        );
                    }
                    Ok(false)
                })??;
                if done {
                    break;
                }
            }
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = run {
            eprintln!("Physical disconnect test failed: {e}");
            let _ = handle.update(cx, |ui, _, _| ui.connection.stop_owned());
            std::process::exit(1);
        }
        println!("Selected monitor disappeared and its relocated terminal echoed afterplug.");
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(all(debug_assertions, target_os = "macos"))]
pub(super) fn drop_frame_directory() -> Option<&'static std::path::Path> {
    static DIRECTORY: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIRECTORY.get_or_init(|| std::env::var_os("GRAFFITTY_TEST_DROP_FRAMES").map(PathBuf::from)).as_deref()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Default)]
struct AgentDockTrial {
    phase: usize,
    original_compact: bool,
    last_focus: Option<Option<u64>>,
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
impl AgentDockTrial {
    fn finished(&self) -> bool {
        self.phase == 5
    }

    fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
        parent: u64,
        child: u64,
    ) -> Result<bool> {
        if self.last_focus.replace(ui.pane) != Some(ui.pane) && std::env::var_os("GRAFFITTY_TEST_AGENT_CLICK").is_some() {
            eprintln!("Agents focus observation: phase {}, pane {:?}", self.phase, ui.pane);
        }
        let parent_id = ui.agent_row_id(parent);
        let row_key = format!("ag-{parent_id}");
        let compact = matches!(self.phase, 2 | 3);
        let prefix = if compact { "ag-sub-" } else { "sub-" };
        let sub_key = format!("{prefix}{parent_id}|{}", pane_id::address(child));
        if self.phase == 0 {
            self.original_compact = ui.docks.insets(
                f32::from(win.viewport_size().width),
                f32::from(win.viewport_size().height),
            )[0] < 80.;
            if self.original_compact {
                ui.docks.toggle_width(0);
            }
            ui.pane = Some(parent);
            self.phase += 1;
            cx.notify();
            return Ok(false);
        }
        let Some(mut sample) = ui
            .mod_panels
            .borrow_mut()
            .panel_sample(0, [&row_key, &sub_key], win)
        else {
            cx.notify();
            return Ok(false);
        };
        let duplicate_key = format!("ag-{}", ui.agent_row_id(child));
        anyhow::ensure!(
            ui.mod_panels
                .borrow()
                .hit_center(0, &duplicate_key)
                .is_none(),
            "Connected child also appeared as a top-level agent"
        );
        let focus = if self.phase <= 2 { parent } else { child };
        if ui.pane != Some(focus) {
            return Ok(false);
        }
        sample["focus"] = json!(pane_id::address(focus));
        if std::env::var_os("GRAFFITTY_TEST_AGENTS_PANEL").is_some() {
            let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
            let stage = [
                "expanded-parent",
                "compact-parent",
                "compact-child",
                "expanded-child",
            ][self.phase - 1];
            let prefix = dir.join(format!("gpui-{stage}"));
            if !prefix.with_extension("ready").exists() {
                std::fs::write(prefix.with_extension("json"), serde_json::to_vec(&sample)?)?;
                std::fs::write(prefix.with_extension("ready"), [])?;
            }
            if !prefix.with_extension("png").exists() {
                return Ok(false);
            }
        }
        anyhow::ensure!(
            sample["selected"] == json!([focus == parent, focus == child]),
            "Wrong Agents selection: {sample}"
        );
        anyhow::ensure!(
            sample["rows"][0][1].as_f64() < sample["rows"][1][1].as_f64(),
            "Child above parent"
        );
        match self.phase {
            1 | 3 => ui.docks.toggle_width(0),
            2 => {
                let at = ui.mod_panels.borrow().hit_center(0, &sub_key).unwrap();
                if std::env::var_os("GRAFFITTY_TEST_AGENT_CLICK").is_some() {
                    eprintln!("Agents click planned: {sub_key} at {at:?}, window row bounds (parent, child) {}", sample["rows"]);
                }
                pointer_gesture(at, at, 1, win, cx);
            }
            4 if self.original_compact => ui.docks.toggle_width(0),
            _ => {}
        }
        self.phase += 1;
        cx.notify();
        Ok(self.finished())
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct SessionReorder {
    phase: usize,
    a: String,
    b: String,
    started_compact: bool,
}

#[cfg(target_os = "macos")]
impl SessionReorder {
    fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
        capture: bool,
    ) -> Result<bool> {
        use objc2_app_kit::NSEventType as Event;
        let reopening = capture && std::env::var_os("GRAFFITTY_TEST_SESSIONS_REOPEN").is_some();
        if self.phase == 0 {
            let Some(sessions) = ui.sessions.as_array().filter(|s| s.len() == 2) else {
                return Ok(false);
            };
            let Some(second) = sessions.iter().find(|s| s["id"] != ui.workspace) else {
                return Ok(false);
            };
            self.a = ui.workspace.clone();
            self.b = second["id"].as_str().unwrap().to_owned();
            self.started_compact = ui.docks.insets(
                win.viewport_size().width.into(),
                win.viewport_size().height.into(),
            )[0] < 80.;
            if self.started_compact {
                ui.docks.toggle_width(0);
            }
            // On relaunch observe the expanded list before sending any pointer event.
            self.phase = if reopening { 3 } else { 1 };
            cx.notify();
            return Ok(false);
        }
        let a = mod_panel::session_row_key(ui.session_group(), &self.a);
        let b = mod_panel::session_row_key(ui.session_group(), &self.b);
        let Some(sample) = ui.mod_panels.borrow_mut().panel_sample(1, [&a, &b], win) else {
            return Ok(false);
        };
        let center = |i: usize| {
            let r = &sample["rows"][i];
            point(
                px((r[0].as_f64().unwrap() + r[2].as_f64().unwrap() / 2.) as f32),
                px((r[1].as_f64().unwrap() + r[3].as_f64().unwrap() / 2.) as f32),
            )
        };
        if self.phase == 1 {
            if sample["rows"][0][3] != 32. {
                cx.notify();
                return Ok(false);
            }
            anyhow::ensure!(
                center(0).y < center(1).y,
                "Expected A above B before dragging"
            );
            post_mac_mouse(win, Event::LeftMouseDown, center(1), 1, false, false);
            post_mac_mouse(win, Event::LeftMouseDragged, center(0), 1, false, false);
        } else if self.phase <= 5 {
            let stage = if reopening {
                ["reopen-expanded", "reopen-compact"][self.phase - 3]
            } else {
                ["hover", "drop", "compact", "click"][self.phase - 2]
            };
            if reopening && self.phase == 3 && sample["rows"][0][3] != 32. {
                cx.notify();
                return Ok(false);
            }
            let clicked = self.phase == 5;
            if sample["insertion"] != (stage == "hover") {
                cx.notify();
                return Ok(false);
            }
            if clicked && ui.workspace != self.b {
                return Ok(false);
            }
            anyhow::ensure!(
                ui.workspace == if clicked { &self.b } else { &self.a }.as_str(),
                "Drag switched the active session at {stage}"
            );
            if self.phase >= 3 && center(1).y >= center(0).y {
                cx.notify();
                return Ok(false);
            }
            if self.phase >= 4 && sample["rows"][0][3] != 26. {
                cx.notify();
                return Ok(false);
            }
            if sample["selected"] != json!([!clicked, clicked]) {
                cx.notify();
                return Ok(false);
            }
            if capture {
                let prefix = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap())
                    .join(format!("gpui-{stage}"));
                if !prefix.with_extension("ready").exists() {
                    std::fs::write(
                        prefix.with_extension("json"),
                        serde_json::to_vec(
                            &json!({"rows":sample["rows"],"active":ui.workspace,"ids":[self.a,self.b],"catalog":ui.sessions.as_array().unwrap().iter().map(|r| &r["id"]).collect::<Vec<_>>()}),
                        )?,
                    )?;
                    std::fs::write(prefix.with_extension("ready"), [])?;
                }
                if !prefix.with_extension("png").exists() {
                    return Ok(false);
                }
            }
            match self.phase {
                2 => post_mac_mouse(win, Event::LeftMouseUp, center(0), 1, false, false),
                3 => ui.docks.toggle_width(0),
                4 if reopening => return Ok(true),
                4 => pointer_gesture(center(1), center(1), 1, win, cx),
                5 if capture => return Ok(true),
                5 => {
                    if !self.started_compact {
                        ui.docks.toggle_width(0);
                    }
                    ui.request(json!({"type":"session_switch","name":self.a}))?;
                    trace_workspace(&ui.workspace, format_args!("Sessions reorder return sent target={}", self.a));
                }
                _ => unreachable!(),
            }
        } else {
            return Ok(ui.workspace == self.a && !ui.frames.is_empty());
        }
        self.phase += 1;
        cx.notify();
        Ok(false)
    }
}

#[cfg(target_os="macos")]
fn graph_ports_step(
    stage: &mut usize,
    ui: &mut Desktop,
    win: &mut Window,
    cx: &mut Context<Desktop>,
) -> Result<bool> {
    use objc2_app_kit::NSEventType as Event;
    let Some(graph) = ui.connection.client.graph() else {
        return Ok(false);
    };
    if ui.tab.is_none() || ui.frames.len() != 2 || graph.nodes.len() != 2 {
        return Ok(false);
    }
    let nodes: Vec<_> = ui.frames.keys().map(|id| pane_id::address(*id)).collect();
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
    if !ui.graph.open {
        ui.graph.open = true;
        cx.notify();
        return Ok(false);
    }
    if !dir.join("gpui.png").exists() {
        return Ok(false);
    }
    let Some(output) = ui.graph_socket_position(win, &nodes[0], "emit", true) else {
        return Ok(false);
    };
    let Some(input) = ui.graph_socket_position(win, &nodes[1], "receive", false) else {
        return Ok(false);
    };
    let Some(silent) = ui.graph_socket_position(win, &nodes[0], "silent", true) else {
        return Ok(false);
    };
    if *stage == 8 {
        if graph.edges.is_empty() {
            return Ok(false);
        }
        let edge = &graph.edges[0];
        anyhow::ensure!(
            graph.edges.len() == 1
                && edge.from == nodes[0]
                && edge.from_port == "emit"
                && edge.to == nodes[1]
                && edge.to_port == "receive",
            "Unexpected graph edge: {edge:?}"
        );
        println!(
            "Server graph: {} / {} -> {} / {}",
            edge.from, edge.from_port, edge.to, edge.to_port
        );
        return Ok(true);
    }
    let prefix = dir.join(
        [
            "gpui-port-idle",
            "gpui-port-output",
            "gpui-port-input",
            "gpui-port-unnamed",
        ][*stage / 2],
    );
    if *stage % 2 == 0 {
        let at = [point(px(400.), px(80.)), output, input, silent][*stage / 2];
        post_mac_mouse(win, Event::MouseMoved, at, 1, false, false);
        println!("Graph stage {} at {:?}", *stage, at);
        std::fs::write(
            prefix.with_extension("json"),
            serde_json::to_vec(&[f32::from(at.x), f32::from(at.y)])?,
        )?;
        std::fs::write(prefix.with_extension("ready"), [])?;
    } else {
        if !prefix.with_extension("png").exists() {
            return Ok(false);
        }
        if *stage == 7 {
            pointer_gesture(output, input, 1, win, cx);
        }
    }
    *stage += 1;
    Ok(false)
}

#[cfg(target_os = "macos")]
fn pane_strip_step(
    stage: &mut usize,
    ui: &mut Desktop,
    win: &mut Window,
    cx: &mut Context<Desktop>,
) -> Result<bool> {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_EVIDENCE").unwrap());
    if !dir.join("gpui.png").exists()
        || ui.pane_rects.len() != 1
        || ui.frames.len() != 1
        || ui.fit_motion.is_some()
    {
        return Ok(false);
    }
    let Some(id) = ui.pane else { return Ok(false) };
    let key = pane_id::address(id);
    let area = ui.state.tabs[&ui.tab.unwrap()].area;
    let Some(r) = ui.pane_rects.get(&key).copied() else {
        return Ok(false);
    };
    let (scale, x, y) = ui.sheet_projection(win, area);
    let insets = ui.docks.insets(
        win.viewport_size().width.into(),
        f32::from(win.viewport_size().height) - ui.chrome_height(),
    );
    let owner = [x + (r[0] - area[0]) * scale, y + (r[1] - area[1]) * scale];
    let target_scale = [0.93, 0.91, 0.79, 0.79, 0.81, 0.93][*stage];
    let target = [insets[0] + 65., insets[2] + 95.];
    if (target_scale - scale).abs() > 0.0001
        || (target[0] - owner[0]).abs() > 0.1
        || (target[1] - owner[1]).abs() > 0.1
    {
        let ratio = target_scale / scale;
        let at = [640., 400. - ui.tab_bar_height()];
        let delta = std::array::from_fn(|i| target[i] - at[i] - (owner[i] - at[i]) * ratio);
        ui.transform_workspace(
            ratio,
            point(px(at[0]), px(at[1] + ui.tab_bar_height())),
            delta,
            win,
            cx,
        );
        return Ok(false);
    }
    let memory_bytes = if *stage == 3 { (1 << 30) - 1 } else { 128 << 20 };
    ui.resource_samples.insert(id,serde_json::from_value(json!({"status":"running","cpu_valid":true,"cpu_percent":37,"memory_current":memory_bytes}))?);
    let strips = ui.pane_strip_layout(win, area, ui.sheet_projection(win, area), insets, false, cx);
    anyhow::ensure!(
        strips.len() == usize::from(matches!(*stage, 2 | 3)),
        "Unexpected pane strip visibility at {scale}"
    );
    let mut data = json!({"scale":scale,"owner":[owner[0],owner[1]+ui.tab_bar_height()],"visible":!strips.is_empty()});
    if let Some((_, frame, r, _)) = strips.first() {
        data["strip"] = json!([r[0], r[1] + ui.tab_bar_height(), r[2], r[3]]);
        data["columns"] = json!(
            frame
                .hits
                .iter()
                .filter(|h| ["label", "cpu-icon", "cpu", "memory-icon", "memory"]
                    .contains(&h.key.as_str()))
                .map(|h| (h.key.clone(), [h.rect.x, h.rect.y, h.rect.w, h.rect.h]))
                .collect::<BTreeMap<_, _>>()
        );
        data["texts"] = json!(
            frame
                .draws
                .iter()
                .filter_map(|d| if let graffitty_mods::Draw::Text { text, .. } = d {
                    Some(text)
                } else {
                    None
                })
                .collect::<Vec<_>>()
        );
    }
    let prefix = dir.join(
        [
            "gpui-strip-above",
            "gpui-strip-below",
            "gpui-strip-visible",
            "gpui-strip-wide",
            "gpui-strip-exit",
            "gpui-strip-return",
        ][*stage],
    );
    if !prefix.with_extension("ready").exists() {
        std::fs::write(prefix.with_extension("json"), serde_json::to_vec(&data)?)?;
        std::fs::write(prefix.with_extension("ready"), [])?;
    }
    cx.notify();
    if prefix.with_extension("png").exists() {
        *stage += 1;
    }
    Ok(*stage == 6)
}
