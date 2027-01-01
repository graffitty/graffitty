// A console program would open a terminal window, and end when it closes.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
#[cfg(any(target_os = "ios", target_os = "android", test))]
mod mobile_import;
mod adaptive;
mod backdrop;
mod background_servers;
mod elastic;
mod app_log;
#[cfg(windows)]
mod windows_launch;
#[cfg(any(target_os = "android", test))]
mod native_placement;
mod selectable;
mod address_field;
use elastic::Elastic;
mod scroll_bar;
mod typing_pane;
mod attachments;
mod browser;
mod browser_find;
mod browser_field;
mod browser_input;
mod browser_tabs;
mod browser_menu;
mod browser_presentation;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod chromium_gpu;
mod close;
mod checkpoints;
mod client_dictation;
mod commands;
mod context_menu;
mod desktop_pointer;
mod desktop_text;
mod dictation;
#[cfg(target_os = "macos")]
mod hand_camera;
mod hands;
mod hand_carry;
mod hand_motion;
mod hand_monitor;
mod hand_panel;
mod direct_touch;
mod dock;
mod dock_slide;
mod fit_reflow;
mod effects;
mod expansion;
mod filetree;
mod flat_world;
mod focus_report;
mod frame_limit;
mod frame_view;
mod framing;
mod frontend;
mod gpu_canvas;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod graphics_startup;
mod graph;
mod graphics;
mod ime;
mod agent_hooks;
mod agent_sounds;
mod attention;
mod mod_panel;
mod notifications;
mod bell;
mod messages;
// Native Metal (macOS) and DirectX 11 (Windows) use their own quad shaders.
const WGPU_RENDERER: bool = cfg!(wgpu_renderer);

#[cfg(target_os = "macos")]
mod about;
mod app_socket;
mod servers;
mod server_fonts;
mod server_reorder;
mod sessions_panel;
mod session_scatter;
mod remote_access;
mod remote_launch;
mod remote_swipe;
mod palette;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod power;
mod pane_carry;
mod pane_drag;
mod pane_close;
mod shared_move;
mod pane_settle;
mod camera_glide;
mod world_settings;
mod world_downloads;
#[cfg(all(feature = "world-preview", wgpu_renderer))]
mod world_preview;
mod view_state;
mod pane_header;
mod placement;
mod pointer;
mod link_menu;
mod link_hover;
mod main_menu;
mod language;
mod launch;
#[cfg(not(native_metal))]
mod layer_pass_wgpu;
mod selection;
mod presentation;
mod monitor_windows;
mod monitor_dialog;
#[cfg(target_os = "macos")]
mod objc2_bridge;
mod osc_clipboard;
mod rename;
mod mouse_bindings;
mod resize_bands;
mod resources;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod record_script;
#[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
mod e2e;
mod status;
mod tab_bar;
mod tab_families;
mod tab_touch;
mod tab_frame;
mod tab_motion;
mod tab_drag;
mod tab_preview;
mod tab_transition;
mod session_transition;
mod tab_menu;
mod terminal;
mod text_box;
#[cfg(retained_ink)]
mod terminal_cache;
mod terminal_fonts;
mod terminal_runs;
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
mod terminal_bench;
mod title;
mod touch;
mod touch_field;
mod touch_selection;
mod vault;
mod video;
mod window_frame;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile;
mod mobile_form;

use anyhow::Result;
use gpui::{prelude::*, *};
use graffitty_client_core::{
    client::{Event, ServerError},
    input,
    key_release,
    mirror::Mirror,
    server::{AttachOptions, Connection, Launch, Paths},
    wakeup::Subscription,
};
use graffitty_protocol::{Frame, SessionId, pane_id};
use graffitty_workspace_core::state::Snapshot;
use serde_json::{Value, json};
use std::{borrow::Cow, collections::BTreeMap, path::PathBuf, rc::Rc, sync::Arc};

thread_local! {
    /// Enabled only inside the touch replay's event dispatch, excluding topology refreshes.
    static SMOKE_TAB_SELECT_CALLS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WorkspaceTarget {
    Session(u64),
    Tab(u64),
    Pane(u64),
}

enum DetachRequest {
    Transfer {
        ticket: u64,
        source: Option<(WeakEntity<Desktop>, Vec<u64>)>,
    },
    Switch(u64),
}

enum FollowingInput {
    Text { text: String, commit: bool, spark: bool },
    Key(Keystroke, String, input::KeyAction),
}

struct NavigationInput {
    following: Vec<FollowingInput>,
    route: commands::NavigationRoute,
    stroke: Keystroke,
    name: String,
    target: Option<(u64, u64)>,
    bytes: Vec<u8>,
}

/// A tab Push/Pull draws while it leaves or fades out: its shown panes keep
/// streaming, so the layer draws their live frames. Only the layout is kept
/// from the moment it left (pane rects; strip places in its `Departure`).
#[derive(Default)]
struct TransitionTab {
    panes: Vec<SessionId>,
    rects: BTreeMap<String, [f32; 4]>,
    /// Set when the tab closed: what the server no longer describes.
    closed: Option<ClosedTab>,
}

/// The shown tab as it was before the server closed it, so Push/Pull can draw
/// it leaving. Its panes are gone: their last pictures stay, nothing streams.
struct ClosedTab {
    tab: u64,
    layout: graffitty_workspace_core::tiling::TabLayout,
    area: [f32; 4],
    metadata: BTreeMap<u64, Value>,
    strips: Vec<(String, graffitty_mods::Frame, [f32; 4], f32)>,
    /// The tab orders that still hold it: they give the switch its direction.
    strip_order: Vec<u64>,
    visible: Vec<u64>,
    subtabs: Option<graffitty_workspace_core::state::Subtabs>,
}

enum TilingEdit {
    Defaults,
    NewTab(u64),
    Physics { tab: u64, enabled: bool },
    Expansion { tab: u64, pane: u64, expand: bool },
}

use graffitty_client_config::world_startup;

fn world_state_file(cx: &App) -> Option<std::path::PathBuf> {
    cx.try_global::<commands::RememberedFile>()?.0.as_ref().map(|p| p.with_file_name("world-startup.json"))
}

struct Desktop {
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    loading_world: Option<world_startup::Loading>,
    #[cfg(target_os = "android")]
    dictation_blur: Option<std::time::Instant>,
    mod_panels: std::cell::RefCell<mod_panel::Panels>,
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    preview: Option<std::rc::Rc<std::cell::RefCell<world_preview::Preview>>>,
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    preview_selection: Option<framing::World>,
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    flat_terminal: Option<framing::World>,
    #[cfg(all(target_os = "android", feature = "world-preview", wgpu_renderer))]
    preview_activity: PreviewActivity,
    #[cfg(all(any(target_os = "ios", target_os = "android"), feature = "world-preview", wgpu_renderer))]
    _preview_warning: gpui::Subscription,
    world: framing::World,
    /// What the chosen effects profile replaced (EffectProfiles._replaced).
    profile_overlay: graffitty_client_config::config::ProfileOverlay,
    mod_focus: Option<mod_panel::PendingFocus>,
    strips_want_samples: bool,
    decorations: effects::TerminalFx,
    started: std::time::Instant,
    composition: ime::Composition,
    settings: graffitty_client_config::config::Resolved,
    tab_menu: tab_menu::TabMenu,
    palette: graffitty_client_core::command_line::Model,
    palette_watch: palette::Watch,
    palette_history: address_field::History,
    address: browser::Address,
    browser_menu: browser_menu::State,
    browser_toolbar_menu: Option<(u64, Point<Pixels>)>,
    browser_presentation: browser_presentation::BrowserPresentation,
    find: browser_find::Find,
    browser_motion: BTreeMap<u64, Value>,
    browser_input: browser_input::Input,
    monitor: Option<monitor_windows::Member>,
    monitor_peer: Option<async_channel::Receiver<WindowHandle<Desktop>>>,
    monitor_apply: Option<(u64, monitor_dialog::Apply)>,
    monitor_dialog: Option<WindowHandle<monitor_dialog::Dialog>>,
    /// `subtab_window_count`: the last applied number of windows.
    monitor_window_count: Option<usize>,
    monitor_display: Option<DisplayId>,
    main_work_window: bool,
    title_state: Option<monitor_windows::TitleState>,
    placement: Option<placement::Saved>,
    restore_placement: Option<placement::Saved>,
    remote_peer_pending: bool,
    graph: graph::Editor,
    expansion: expansion::Expansion,
    filetree: Option<filetree::Toggle>,
    prefix: bool,
    prefix_trigger: Option<Keystroke>,
    key_bindings: graffitty_client_core::key_bindings::KeyBindings,
    held: std::collections::HashSet<String>,
    sessions: Value,
    stops_when_empty: bool,
    workspace: String,
    last_session: String,
    session_tabs: BTreeMap<String, u64>,
    last_pane_by_tab: BTreeMap<u64, u64>,
    dictation: dictation::Dictation,
    draft_touch: touch_field::DraftTouch,
    hands: hands::Panel,
    hand_carry: hand_carry::Carry,
    hand_motion: hand_motion::Motion,
    hand_monitors: hand_monitor::Monitors,
    toasts: notifications::Toasts,
    touch: touch::Controls,
    direct_touch: direct_touch::DirectTouch,
    /// The copy pill and handles of a touch selection.
    touch_selection: touch_selection::TouchSelection,
    /// Three-finger server switching (phones).
    remote_swipe: remote_swipe::RemoteSwipe,
    pan: Option<(MouseButton, Point<Pixels>)>,
    /// WorkspaceView._navigation_press: an unmodified right press on a
    /// terminal, held back until it either drags (a pan) or is released in
    /// place (replayed to the terminal).
    right_press: Option<pointer::RightPress>,
    /// The capture phase already handled this right release.
    right_release_handled: bool,
    geometry: Option<pane_drag::Drag>,
    drop_motion: Option<pane_drag::DropMotion>,
    shared_move: Option<shared_move::SharedMove>,
    pane_scene: shared_move::LiveScene,
    settle: pane_settle::Settle,
    glide: Option<camera_glide::Glide>,
    pending_drop: Option<pane_drag::PendingDrop>,
    regroup_focus: Option<(u64, u64, u64)>,
    strip_drop: Option<pane_drag::StripDrop>,
    /// A pane released on another session's row, waiting for that session to show.
    session_drop: Option<pane_drag::SessionDrop>,
    /// A pane moved in from another session keeps its last picture until its first scene.
    arriving: Option<pane_drag::Arriving>,
    /// A session switch a pane drag requested: it cuts over without a flight.
    drag_switches: Vec<(u64, String)>,
    /// A whole-tab transfer from the session this window shows, which closes
    /// that session when its last tab leaves (`TransferClose`).
    transfer_close: Option<TransferClose>,
    /// A drop from a hidden session can select its destination only until
    /// the next session switch, even if the user comes straight back.
    preview_transfer: Option<u64>,
    docks: dock::DockLayout,
    resource_samples: BTreeMap<u64, resources::Snapshot>,
    resource_subscription: Option<bool>,
    /// The server's whole computer (`system_usage`), unlike `resource_samples`,
    /// which is what each pane uses. Null before the first sample.
    system_usage: Value,
    /// Whether this server can send it, and what it was last asked.
    system_usage_offered: bool,
    system_usage_subscription: Option<bool>,
    strip_owner: gpui::EntityId,
    host_window: AnyWindowHandle,
    resource_server: String,
    /// The server's operating system, from its hello (RemoteConnection.server_platform).
    server_platform: String,
    remote_initial_session: Option<String>,
    /// In-flight `session_switch` `(ticket, target_workspace)` restoring a
    /// preferred session on connect/reconnect, so only that restore stays silent.
    restoring_session: Option<(u64, String)>,
    /// RemoteClient's first session on an empty server, and its failure dialog.
    empty_session: servers::EmptySession,
    /// The saved URL this remote window connected to: its Sessions group.
    remote_url: Option<String>,
    /// The network server's password, kept for this window's life so a
    /// dropped link signs in again.
    remote_password: Option<String>,
    /// RemoteConnection's status while the link is down; the Servers card shows it.
    remote_status: Option<servers::Status>,
    /// RemoteClient.ssh_tunnel: an SSH server's tunnel lives as long as its window.
    ssh_tunnel: Option<graffitty_client_core::ssh_tunnel::SshTunnel>,
    /// An SSH window's live tunnel endpoint and sign-in token, in memory for
    /// the tunnel's (or launch lease's) life, so a checkpoint restore can
    /// sign in again where `remote_url` (`ssh://`) cannot.
    ssh_sign_in: Option<servers::SshSignIn>,
    /// RemoteClient.local_return: the local server descriptor and session a
    /// swapped-in remote window returns to on Disconnect.
    local_return: Option<(std::path::PathBuf, String)>,
    /// How that local session looked, for its return.
    home_view: Option<view_state::HomeView>,
    /// Isolated local server lifetime parked while this window shows a remote server.
    parked_server: Option<graffitty_client_core::server::ServerOwner>,
    /// ModService: the Sessions row being switched to, and the last failure.
    session_switching: Option<sessions_panel::Switching>,
    session_status: String,
    /// RemoteClient.chosen_empty: the subtab slot whose empty Main View is
    /// shown (family anchor tab, slot); `tab` is then `None`.
    monitor_assignments: Vec<usize>,
    empty_views: BTreeMap<(u64, usize), (framing::FrameMode, framing::Navigation)>,
    empty_slot: Option<(u64, usize)>,
    resource_revision: u64,
    resource_cache: std::cell::RefCell<resources::Cache>,
    sidebar: bool,
    /// Zooms caught while a dock slide held its frame, replayed in their
    /// window once the live workspace shows (`dock_slide::HeldZooms`).
    held_zooms: dock_slide::HeldZooms<WindowId, ScrollEvent>,
    /// A selected tab the strip scrolls into view at the next render.
    reveal_tab: Option<u64>,
    /// A tab this window created whose topology has not arrived yet
    /// (`CreatedTab`): it is selected once the topology has it.
    created_tab: Option<CreatedTab>,
    /// Tabs and panes being created: the request, and whether another tab
    /// was picked since. Such a creation leaves the selection alone.
    creations: Vec<Creation>,
    /// What the font size keys resize during the key being handled.
    key_zoom: Option<dock::ZoomTarget>,
    tab_hit_bounds: Rc<std::cell::RefCell<Vec<(u64, Bounds<Pixels>)>>>,
    dragging_tab: Option<u64>,
    tab_press: Option<tab_bar::TabPress>,
    popup_menus: Rc<std::cell::RefCell<context_menu::Menus>>,
    lists: elastic::Lists,
    tab_strip: tab_bar::TabStrip,
    tab_drag: tab_drag::TabDrag,
    /// The tab under the pointer:, only it and the active tab show a close button.
    hovered_tab: Option<u64>,
    detach_transfer: Option<DetachRequest>,
    presentation: Option<presentation::Presentation>,
    hovered_header: Option<u64>,
    local_mouse: Option<(u64, MouseButton, bool)>,
    /// A terminal drag that owns the pointer until release (`pointer::capture`).
    pointer_capture: Option<pointer::Capture>,
    link_press: Option<link_menu::Press>,
    link_hover: Option<link_hover::Hover>,
    link_menu: Option<link_menu::Target>,
    link_patterns: Vec<Arc<fancy_regex::Regex>>,
    title_context: Option<(WorkspaceTarget, Point<Pixels>)>,
    /// The empty subtab tab whose menu is open: (family anchor, slot, at).
    empty_context: Option<(u64, usize, Point<Pixels>)>,
    mouse_bindings: Vec<mouse_bindings::MouseBinding>,
    /// Mirrors shared `rename::LocalSessionDefaults::environment` for tests.
    session_environment: BTreeMap<String, String>,
    selection_word_boundaries: Option<Vec<char>>,
    copy_on_select: graffitty_client_config::config::CopyOnSelect,
    scroll_multiplier: f64,
    scroll_gestures: BTreeMap<u64, graffitty_scene_core::scroll::ElasticGesture>,
    bar_input: scroll_bar::BarInput,
    /// A selection drag past the terminal's edge, scrolling each tick.
    selection_scroll: Option<pointer::SelectionScroll>,
    selection_generation: u64,
    /// Wheel rows not yet sent to a program that owns its screen, per pane.
    wheel_pending: BTreeMap<u64, (f32, std::time::Instant)>,
    frame_input: Option<(Size<Pixels>, Pixels, f32)>,
    editor: Option<rename::Editor>,
    checkpoints: checkpoints::State,
    close_request: Option<(u64, WorkspaceTarget)>,
    pending_close: Option<close::Target>,
    /// The terminal last told that it has the keyboard.
    reported_focus: Option<u64>,
    /// A newly focused terminal starts with a visible cursor, independent of other windows.
    cursor_epoch: std::time::Instant,
    text_epoch: std::time::Instant,
    close_state: close::State,
    confirm_selected: bool,
    cancel_close_focus: FocusHandle,
    kill_server_focus: FocusHandle,
    /// DiagnosticPanel text view: focused by a click, it takes the copy shortcut.
    message_focus: FocusHandle,
    /// The "Graffitty log" viewer's text, for its copy shortcut.
    log_focus: FocusHandle,
    confirm_close_focus: FocusHandle,
    default_size: i64,
    font_config: Value,
    connection: Connection,
    connection_generation: u64,
    wake: Subscription,
    /// Wakes the poll loop; a reconnected client subscribes it again.
    wake_sender: async_channel::Sender<()>,
    reconnecting: bool,
    /// The window's typing goes to a terminal, or did before the link dropped.
    terminal_typing: bool,
    /// The app came back while a reconnect waits out its backoff:
    /// RemoteConnection dials again at once (the system dropped a
    /// backgrounded app's socket, and the server is reachable straight away).
    resume_reconnect: Rc<std::cell::Cell<bool>>,
    focus: FocusHandle,
    state: Snapshot,
    cursor_trail_delay: i64,
    session_effect: session_transition::Mode,
    session_flight: Option<session_transition::Flight>,
    tab_effect: tab_transition::Mode,
    tab_previews: BTreeMap<u64, Rc<Frame>>,
    painted_tab: Option<(u64, (f32, f32, f32))>,
    /// The painted tab showed its Main View and selection outlines.
    painted_indicators: bool,
    indicator_fade: framing::IndicatorFade,
    /// Reroute handles, which show while the graph can be edited.
    handle_fade: framing::IndicatorFade,
    painted_area: [f32; 4],
    // Keep blink phase and window focus from the frame the departure freezes.
    painted_ink: std::collections::HashMap<u64, (bool, terminal::Look, f32, Option<adaptive::InkLens>)>,
    painted_navigation_zoom: f32,
    painted_strips: Vec<(String, graffitty_mods::Frame, [f32; 4], f32)>,
    painted_strip_fade: f32,
    painted_graph: graph::diagram::TransitionSnapshot,
    departure: Option<Rc<tab_transition::Departure>>,
    /// Push/Pull layers an interrupting switch left fading.
    retired_tabs: Vec<tab_transition::Retired>,
    /// The tabs Push/Pull still draws besides the active one
    /// (`tab_transition::live_tabs`), drawn live from their panes' streams.
    transition_tabs: BTreeMap<u64, Rc<TransitionTab>>,
    /// The shown tab, closed by the topology being applied.
    closed_tab: Option<ClosedTab>,
    #[cfg(target_os = "macos")]
    animation_frame_fallback: Option<Task<()>>,
    pane_rects: BTreeMap<String, graffitty_workspace_core::tiling::Rect>,
    tab: Option<u64>,
    pane: Option<u64>,
    bell_flashes: BTreeMap<u64, bell::Flash>,
    subscribed: Vec<SessionId>,
    titles: BTreeMap<u64, String>,
    pinned_tabs: std::collections::BTreeSet<u64>,
    pending_pane_focus: Option<(u64, u64)>,
    pane_focus_ticket: Option<(u64, u64, u64)>,
    /// Tab and pane whose Expand tap is waiting for a fresh layout revision.
    deferred_expansion: Option<(u64, u64, bool)>,
    camera_motion: graffitty_workspace_renderer::Motion,
    title_layouts: title::Titles,
    metadata: BTreeMap<u64, Value>,
    mirrors: BTreeMap<u64, Mirror>,
    published_themes: BTreeMap<u64, graffitty_protocol::terminal_theme::Theme>,
    pending_themes: BTreeMap<u64, graffitty_protocol::terminal_theme::Theme>,
    literal_navigation_key: bool,
    navigator_bindings: Value,
    navigation_inputs: std::collections::VecDeque<NavigationInput>,
    navigation_held: std::collections::HashSet<String>,
    ime_held: std::collections::HashSet<String>,
    /// Keys whose press reached a terminal pane, so only they get a release.
    terminal_presses: key_release::TerminalPresses,
    navigator_algorithm: String,
    remote_check_ticket: Option<u64>,
    navigator_config_ticket: Option<u64>,
    chromium_focus_request: Option<(u64, u64, u64)>,
    focus_request: Option<(u64, u64, u64)>,
    focus_queue: std::collections::VecDeque<String>,
    workspace_requests: std::collections::BTreeSet<u64>,
    transferred_panes: std::collections::BTreeSet<u64>,
    transfer_sources: BTreeMap<u64, (WeakEntity<Desktop>, Vec<u64>)>,
    frontend: frontend::Frontend,
    workspace_topology_ready: bool,
    frames: BTreeMap<u64, Rc<Frame>>,
    /// Terminals wholly outside the last settled workspace view.
    offscreen_terminals: std::collections::BTreeSet<u64>,
    terminal_decorations: std::collections::HashMap<u64, Rc<graffitty_terminal_core::screen::Decorations>>,
    graphics: graphics::Graphics,
    pending_terminal_assets: BTreeMap<u64, std::collections::BTreeSet<graffitty_protocol::terminal_scene::AssetKey>>,
    retired_previews: Vec<video::Picture>,
    png_decodes: video::PngDecodes,
    video: BTreeMap<u64, video::Stream>,
    video_wake: async_channel::Sender<()>,
    browser_streams: std::cell::RefCell<BTreeMap<u64, browser::Stream>>,
    video_viewports: BTreeMap<u64, StreamView>,
    stream_background: bool,
    /// Connected but not shown: another desktop has its window (`background_servers`).
    background_server: bool,
    /// Held while this desktop is shown.
    #[cfg(target_os = "macos")]
    pinch_monitor: Option<framing::PinchMonitor>,
    /// The user ends this connection: leaving the window drops it.
    disconnecting: bool,
    pending_tab_tiling: std::collections::BTreeSet<u64>,
    pending_physics: BTreeMap<u64, bool>,
    tiling_defaults_synced: Option<String>,
    /// The session this window just created: its first tab is a new tab too.
    fresh_session: Option<String>,
    tiling_requests: BTreeMap<u64, TilingEdit>,
    pending_monitor_family_tab: Option<u64>,
    /// The page size last asked of each Chromium.
    browser_pages: BTreeMap<u64, [u32; 2]>,
    browser_resolution: BTreeMap<u64, u32>,
    browser_scale: BTreeMap<u64, graffitty_client_core::chromium_presentation::PageScale>,
    browser_restarts: BTreeMap<u64, Task<()>>,
    /// Chromium panes whose session-information line is open.
    browser_info: std::collections::BTreeSet<u64>,
    /// ChromiumChrome._notice per Chromium pane: replaces its info line.
    browser_clipboards: BTreeMap<u64, browser::ClipboardQueue>,
    browser_notice: BTreeMap<u64, String>,
    /// Decoded Chromium favicons by page: (hash of the base64 PNG, image).
    favicons: std::cell::RefCell<BTreeMap<u64, (u64, Arc<Image>)>>,
    /// A pressed or dragged Chromium page tab.
    page_drag: Option<browser::PageDrag>,
    /// Each Chromium strip's scroll (sheet points) and the page last scrolled into view.
    page_scroll: std::cell::RefCell<BTreeMap<u64, (f32, Option<u64>)>>,
    /// Each Chromium pane's first page, the agent tab.
    browser_primary: std::cell::RefCell<BTreeMap<u64, i64>>,
    /// The shown view is below 95% of Main's zoom: `is_overview`.
    zoomed_out: std::cell::Cell<bool>,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    gpu: chromium_gpu::Gpu,
    browsers: BTreeMap<u64, video::Picture>,
    /// The sharp visible part of a zoomed page, drawn over its last whole
    /// picture in `browsers`.
    browser_parts: BTreeMap<u64, video::Picture>,
    upload_input: attachments::UploadInput,
    pane_drop_replies: BTreeMap<u64, async_channel::Sender<u64>>,
    upload_replies: Vec<(u64, async_channel::Sender<Result<Value>>)>,
    staged_drops: Vec<(u64, attachments::StagedDrop)>,
    requests: Vec<(u64, Option<&'static str>)>,
    /// The terminal font set (`server_fonts`).
    fonts: Rc<terminal_fonts::FontSet>,
    background: graffitty_client_config::config::BackgroundSection,
    launch_options: launch::Launch,
    backdrop: backdrop::Backdrop,
    sync_background: bool,
    sync_window: bool,
    pane_fill: Rgba,
    pane_radius: f32,
    /// The active world's `[worlds.<id>]` table, as checked.
    world_settings: world_settings::FlatWorld,
    /// This device's saved view of the remote server (remote-views.json).
    view_state: view_state::State,
    typing_camera_intensity: f64,
    adaptive: adaptive::Camera,
    /// Flat 3D's lens blur, faded while the camera flies.
    flat_lens: flat_world::LensState,
    /// Last prepainted Flat 3D wall bounds & parameters, for pointer unprojection.
    flat_snapshot: flat_world::Snapshot,
    flat_surface: Rc<std::cell::Cell<Option<(Bounds<Pixels>, flat_world::Wall)>>>,
    typing_pane: typing_pane::Animation,
    framing: framing::FrameMode,
    previous_framing: framing::FrameMode,
    fit_motion: Option<framing::FitMotion>,
    /// Whether the previous frame ran `dock_slide`'s wgpu stretch pass, so
    /// pooled full-screen targets are dropped once the animation ends.
    #[cfg(not(native_metal))]
    workspace_scaled: bool,
    /// A fit action changed the framing: the next frame animates to it from
    /// the view painted last (`fit_reflow`).
    fit_requested: bool,
    /// This frame's dock-slide map of Main View's tiles and the area it is
    /// for (`dock_tile_slide`); `None` shows every rect as laid out.
    tile_slide: Option<(u64, [f32; 4], graffitty_workspace_core::tile_slide::TileSlide)>,
    /// Terminal content kept through a Cmd+B slide that resizes its grid.
    held_panes: dock_slide::HeldPanes,
    /// Each terminal's frame from before its last resize, for an Expand's
    /// opening frames (`expansion::Reflows`).
    reflows: expansion::Reflows,
    /// Each terminal frame's own images, caret and scroll, so kept content
    /// draws with its own state (`frame_view`).
    frame_views: frame_view::FrameViews,
    /// That fit was a fresh Fit to Pane: if the view already showed its
    /// target, the fallback applies on the next frame.
    fit_fallback: Option<u64>,
    /// Workspace size, sheet top, tab, area and deliberate view of the last frame: a
    /// resize away from Main View keeps that view.
    resize_anchor: Option<framing::ResizeAnchor>,
    /// Panes that another window or the drag's preview draws this frame:
    /// their wires, links, strips and outline leave with them.
    carried_out: Vec<String>,
    /// Panes a drop outside every window is moving to their own window: the
    /// preview shows them until that opens.
    leaving_panes: Vec<String>,
    /// WorkspaceView.inset_shift: how far a phone keyboard and its chrome
    /// moved the view's centre on screen.
    inset_shift: [f32; 2],
    /// A keyboard or agent-row focus change waiting for its pane's rectangle:
    /// WorkspaceView.reveal_navigation_target pans it into view.
    pending_reveal: Option<u64>,
    /// Workspace tab open/close motion and closing mode.
    tab_motion: tab_motion::TabMotion,
    /// The survivor of a focused pane's close, revealed next frame.
    close_reveal: Option<(u64, pane_close::Origin)>,
    /// The tab and view a new tile must leave as they are, applied next frame.
    split_view: Option<(u64, (f32, f32, f32))>,
    attention: attention::Attention,
    wheel: framing::WheelZoom,
    magnet: framing::MainMagnet,
    main_size: framing::MainSize,
    navigation: framing::Navigation,
    previous_navigation: framing::Navigation,
    /// The per-tab `navigation` (RemoteViewState): each tab's framing,
    /// zoom and pan, kept across tab and session switches. Tab IDs are the
    /// server's terminal IDs, unique across its sessions.
    tab_views: BTreeMap<u64, (framing::FrameMode, framing::Navigation)>,
    messages: messages::Messages,
    remote_access: remote_access::Dialog,
    osc_clipboard: osc_clipboard::Clipboard,
    servers: Option<WindowHandle<servers::Chooser>>,
}

/// Waits out a reconnect backoff, or less if the app comes back meanwhile
/// (`resume`). Returns whether it came back.
async fn wait_or_resume(cx: &AsyncApp, delay: std::time::Duration, resume: &std::cell::Cell<bool>) -> bool {
    let deadline = std::time::Instant::now() + delay;
    loop {
        if resume.replace(false) {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return false;
        }
        cx.background_executor().timer((deadline - now).min(std::time::Duration::from_millis(250))).await;
    }
}

impl Desktop {
    fn sync_resource_subscription(&mut self, cx: &mut Context<Self>) {
        if self.messages.server_lost() {
            return;
        }
        let id = cx.entity_id();
        let showing = !self.background_server && self.docks.panel_visible(3);
        if cx
            .try_global::<resources::Monitors>()
            .is_some_and(|m| m.0.contains_key(&id))
            != showing
        {
            let readers = &mut cx.default_global::<resources::Monitors>().0;
            if showing {
                readers.insert(id, self.host_window);
            } else {
                readers.remove(&id);
            }
        }
        let (monitor_enabled, _interval) = resources::monitor_config(&self.settings.settings);
        let wants_resources = monitor_enabled
            && (self.tab_menu.open
                || self.strips_want_samples
                || self.docks.panel_visible(2)
                || cx
                    .try_global::<resources::Monitors>()
                    .is_some_and(|m| !m.0.is_empty()));
        if !self.workspace.is_empty() && self.resource_subscription != Some(wants_resources) {
            match self
                .connection
                .client
                .send(&json!({"type":"resource_subscription","enabled":wants_resources}))
            {
                Ok(_) => {
                    self.resource_subscription = Some(wants_resources);
                    if !wants_resources {
                        self.resource_samples.clear();
                        self.resource_revision += 1;
                    }
                }
                Err(err) => {
                    // A subscription can be the first write after the server exits.
                    self.result(Err(err), cx);
                    if self.messages.server_lost() {
                        return;
                    }
                }
            }
        }
        self.poll_chromium_resources(cx);
        self.sync_system_usage_subscription(cx);
    }

    /// Every connected server reports its computer while any window's
    /// Sessions panel, or a custom mod, can show it.
    fn sync_system_usage_subscription(&mut self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        let reads = !self.background_server && (self.docks.panel_visible(1) || self.settings.mods.values()
            .any(|spec| spec.enabled != Some(false) && spec.entry.as_deref().is_some_and(|entry| !entry.starts_with("res://mods/"))));
        if cx.try_global::<resources::SystemUsageReaders>().is_some_and(|readers| readers.0.contains_key(&id)) != reads {
            let readers = &mut cx.default_global::<resources::SystemUsageReaders>().0;
            if reads { readers.insert(id, self.host_window); } else { readers.remove(&id); }
        }
        let wanted = cx.try_global::<resources::SystemUsageReaders>().is_some_and(|readers| !readers.0.is_empty());
        // A server sends this before a session is chosen too.
        if !self.system_usage_offered || self.messages.server_lost()
            || self.system_usage_subscription.unwrap_or(false) == wanted
        {
            return;
        }
        match self.connection.client.send(&json!({"type":"system_usage_subscription","enabled":wanted})) {
            Ok(_) => self.system_usage_subscription = Some(wanted),
            Err(error) => self.result(Err(error), cx),
        }
    }
    fn poll(&mut self, cx: &mut Context<Self>) -> Result<bool> {
        #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
        if e2e::HOLD_FIRST_TAB.get() && self.connection.client.is_remote() && self.workspace.is_empty() {
            return Ok(false);
        }
        #[cfg(target_os = "windows")]
        self.gpu.release_retired(cx);
        let mut changed = false;
        let initial_resource_revision = self.resource_revision;
        #[cfg(target_os = "macos")]
        let (initial_revision, tab_menu_was_open) = (self.state.revision, self.tab_menu.open);
        let mut session_list_changed = false;
        let was_creating = self.first_session() == servers::FirstSession::Creating;
        let mut refused_restore = None;
        #[cfg(target_os = "macos")]
        let mut metadata_changed = false;
        let mut chromium_changed = false;
        let mut dirty = std::collections::BTreeSet::new();
        self.bell_flashes.retain(|_, flash| flash.tint().is_some());
        let events = self.connection.client.poll()?;
        #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
        let events = e2e::released_layout().into_iter().chain(events);
        for event in events {
            match event {
                #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
                Event::Topology(v) if e2e::holds_layout(&v) => {}
                Event::Ready(v) => {
                    #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
                    let v = e2e::staged_identity(v, self.remote_url.as_deref());
                    // RemoteConnection: a new connection starts with no faults.
                    self.storage_notice(None, cx);
                    self.check_remote_access();
                    self.check_agent_hooks(cx);
                    self.attention_ready_event(v["epoch"].as_str());
                    let previous = std::mem::replace(
                        &mut self.workspace,
                        v["workspace"].as_str().unwrap_or_default().into(),
                    );
                    if previous != self.workspace {
                        self.pending_reveal = None;
                        self.view_state.clear_instant_reveal();
                    }
                    if self.mod_focus.as_ref().is_some_and(|focus| !focus.survives_ready_workspace(&previous, &self.workspace)) {
                        self.mod_focus = None;
                    }
                    if let Some(member) = self.monitor.as_ref()
                        && !self.workspace.is_empty()
                    {
                        member.clear_session_closed(self.host_window);
                    }
                    self.restoring_session = None;
                    self.fresh_session = fresh_session(&v);
                    self.resource_server = v["hostname"].as_str().unwrap_or_default().into();
                    self.server_platform = v["platform"].as_str().unwrap_or_default().trim().into();
                    self.system_usage_offered = v["system_usage_subscription"] == true;
                    self.learn_server_identity(&v, cx);
                    #[cfg(not(any(target_os = "ios", target_os = "android")))]
                    self.publish_alias();
                    self.remember_ssh_session();
                    self.sync_resource_subscription(cx);
                    if self.messages.server_lost() {
                        return Ok(true);
                    }
                    self.register_frontend()?;
                }
                Event::Message(v) if v["type"] == "video_transport_changed" => {}
                Event::Message(v) if v["type"] == "storage_status" => {
                    if v["status"].is_object() {
                        self.storage_notice(Some(&v["status"]), cx);
                    }
                }
                Event::Message(v) if v["type"] == "system_usage" => {
                    #[cfg(feature = "e2e")]
                    let v = e2e::staged_usage(v, self.remote_url.as_deref());
                    self.system_usage = v;
                    resources::notify_system_usage_readers(cx);
                }
                Event::Message(v) if v["type"] == "session_list" => {
                    self.resource_revision += 1;
                    self.attention.catalog_revision = v["revision"].as_u64().unwrap_or(0);
                    self.stops_when_empty = v["stops_when_empty"] == true;
                    session_list_changed |= self.sessions != v["sessions"];
                    self.sessions = v["sessions"].clone();
                    self.remember_agent_catalog(cx);
                    self.sessions_changed_for_empty()?;
                    agent_sounds::observe(self, cx);
                }
                Event::Message(v)
                    if v["type"] == "session_switched" || v["type"] == "session_closed" =>
                {
                    self.remote_initial_session = None;
                    self.fresh_session = fresh_session(&v);
                    self.session_status.clear();
                    let restored = take_restored_session(
                        &mut self.restoring_session,
                        v["type"] == "session_switched",
                        v["workspace"].as_str(),
                    );
                    // A carried pane keeps the picture and metrics its source session gave it.
                    self.hold_carried_pane();
                    // The origin a whole-tab transfer emptied closes after its
                    // reply: the drop's own switch to the destination stays.
                    let transfer_closed = TransferClose::session_event(
                        &mut self.transfer_close, &mut self.preview_transfer,
                        v["type"] == "session_switched", v["workspace"].as_str(),
                    );
                    let preview_switch = !transfer_closed && take_drag_switch(
                        &mut self.drag_switches,
                        v["type"] == "session_closed",
                        v["workspace"].as_str(),
                    );
                    self.arriving = None;
                    if self.session_drop.as_ref().is_some_and(|drop| v["workspace"].as_str() != Some(drop.destination.as_str())) {
                        self.session_drop = None;
                    }
                    self.pending_reveal = None;
                    self.view_state.clear_instant_reveal();
                    if self.mod_focus.as_ref().is_some_and(|focus| {
                        !focus.survives_session_event(
                            v["type"] == "session_switched",
                            &self.workspace,
                            v["workspace"].as_str(),
                        )
                    }) {
                        self.mod_focus = None;
                    }
                    self.clear_browser_menu_state();
                    main_menu::clear_transient_workspace_popups(
                        &mut self.empty_context,
                        &mut self.browser_toolbar_menu,
                        &mut self.messages.menu,
                    );
                    if v["type"] == "session_closed" {
                        for id in self.metadata.keys().copied().collect::<Vec<_>>() {
                            self.fail_uploads_for_pane(id, cx);
                        }
                        self.session_flight = None;
                        if self.sessions.as_array().is_some_and(Vec::is_empty) {
                            self.detach_window(cx);
                            return Ok(true);
                        }
                        let monitor = self.monitor.clone();
                        let monitor_secondary = monitor
                            .as_ref()
                            .is_some_and(|member| !member.is_primary(self.host_window));
                        if let Some(member) = monitor.as_ref() {
                            member.note_session_closed(self.host_window, &self.workspace);
                        }
                        let mut fallback = None;
                        let transferred = TransferClose::closes(self.transfer_close.as_ref(), v["workspace"].as_str());
                        if !monitor_secondary {
                            let shown = cx.windows().into_iter()
                                .filter(|handle| *handle != self.host_window)
                                .filter_map(|handle| handle.downcast::<Desktop>())
                                .filter_map(|handle| {
                                    let other = handle.read(cx).ok()?;
                                    (other.connection.descriptor == self.connection.descriptor
                                        && other.remote_url == self.remote_url)
                                        .then(|| other.workspace.clone())
                                })
                                .collect::<Vec<_>>();
                            fallback = graffitty_client_core::remote_state::fallback_session(
                                &self.sessions, &self.workspace, &self.last_session, &shown,
                            );
                            // RemoteClient._local_session_closed: every other
                            // session has a window, so this one has nothing to show.
                            if fallback.is_none() && !transferred
                                && self.should_fallback_on_session_close(v["workspace"].as_str())
                            {
                                if let Some(member) = &monitor { member.stop(cx); }
                                self.detach_window(cx);
                                return Ok(true);
                            }
                        }
                        // A transfer's close waits for its reply: the tab's
                        // destination shows instead, or this fallback if it failed.
                        if let Some(target) = TransferClose::closed(&mut self.transfer_close, v["workspace"].as_str(), fallback)
                            && self.should_fallback_on_session_close(v["workspace"].as_str())
                        {
                            self.request(json!({"type":"session_switch","name":target}))?;
                        }
                        self.reset_session_tab_strip_for(false, cx);
                        self.session_tabs.remove(&self.workspace);
                        self.settle.forget_session(&self.workspace);
                        self.workspace.clear();
                    } else if let Some(next) = v["workspace"].as_str()
                        && next != self.workspace
                    {
                        self.reset_session_tab_strip_for(preview_switch, cx);
                        // SessionPanelDrag.reveal: a pane drag swaps sessions in one frame.
                        if restored || self.detach_transfer.is_some() {
                            // Reauthentication and tear-off both keep the same content on screen.
                            self.session_flight = None;
                            self.flat_lens.cancel_session_bind();
                        } else {
                            self.begin_session_flight(next, preview_switch);
                        }
                        let previous = std::mem::replace(&mut self.workspace, next.to_owned());
                        if !previous.is_empty() {
                            if let Some(tab) = self.tab {
                                self.session_tabs.insert(previous.clone(), tab);
                            }
                            self.last_session = previous;
                        }
                        self.remember_ssh_session();
                    }
                    self.cancel_monitor_apply("Session changed", cx);
                    self.pending_monitor_family_tab = None;
                    if v["type"] == "session_switched" {
                        self.monitor_session_switched(restored, cx);
                    }
                    if let Some(view) = self.presentation.take() {
                        view.release(cx);
                    }
                    self.resource_samples.clear();
                    self.bar_release(cx);
                    self.graph = Default::default();
                    let released = self.cancel_terminal_pointer();
                    self.result(released, cx);
                    self.link_menu = None;
                    self.title_context = None;
                    self.editor = None;
                    self.pending_close = self.pending_close.filter(close::Target::survives_switch);
                    self.tab_menu.open = false;
                    self.chromium_focus_request = None;
                    self.focus_request = None;
                    self.focus_queue.clear();
                    self.close_request = None;
                    self.bell_flashes.clear();
                    self.tab_previews.clear();
                    for input in &mut self.navigation_inputs { input.target = None; }
                    self.navigation_held.clear();
                    self.literal_navigation_key = false;
                    self.reset_workspace_edits();
                    self.transferred_panes.clear();
                    self.browser_input.clear();
                    self.touch.reset_content();
                    self.upload_input = Default::default();
                    dirty.clear();
                    for id in std::mem::take(&mut self.metadata).into_keys() {
                        self.mod_panels.get_mut().retire_pane(id);
                    }
                    self.drain_retired_overlay_windows(cx);
                    // Drop only the outgoing tween. The next layout owns its expanded tile.
                    self.expansion = Default::default();
                    self.pending_themes.clear();
                    self.state = Default::default();
                    self.strip_drop = None;
                    self.regroup_focus = None;
                    self.last_pane_by_tab.clear();
                    self.monitor_assignments.clear();
                    self.empty_views.clear();
                    self.empty_slot = None;
                    self.select(None)?;
                    if v["type"] == "session_switched" { self.register_frontend()?; }
                }
                Event::Notification(v) if v["bell"] == true => {
                    if let Some(id) = v["session"].as_u64() && self.metadata.contains_key(&id) {
                        self.ring_bell(id, cx);
                    }
                }
                Event::Notification(v) => self.notification_event(&v, cx),
                Event::Resources(v) => {
                    self.resource_revision += 1;
                    self.resource_samples.clear();
                    if self.resource_subscription == Some(true) {
                        for item in v["samples"].as_array().into_iter().flatten() {
                            if let Some(id) = item["session"].as_u64() {
                                let mut snapshot: resources::Snapshot = serde_json::from_value(item["snapshot"].clone())?;
                                snapshot.interval = item["interval"].as_f64().unwrap_or(1.);
                                self.resource_samples.insert(id, snapshot);
                            }
                        }
                    }
                    self.schedule_stale_check(cx);
                }
                Event::Topology(v) => {
                    #[cfg(target_os = "macos")]
                    { metadata_changed = true; }
                    self.navigator_bindings = if v["navigator"]["enabled"] == true {
                        v["navigator"]["bindings"].clone()
                    } else {
                        Value::Null
                    };
                    if let Some(mode) = v["navigator"]["algorithm"].as_str() {
                        self.navigator_algorithm = mode.to_owned();
                    }
                    self.refresh_history(&v["graph"]);
                    self.observe_graph(&v["graph"]);
                    if let Some((key, _)) = &self.graph.wire_menu
                        && self.connection.client.graph().is_none_or(|graph| !graph.edges.iter().any(|edge| edge.key() == *key))
                    {
                        self.graph.wire_menu = None;
                    }
                    self.font_config = v["terminal_font"]["config"].clone();
                    self.default_size = v["terminal_font"]["default_size"].as_i64().unwrap_or(18);
                    let next: Snapshot = serde_json::from_value(v["workspace_state"].clone())?;
                    if let Some(tab) = self.tab
                        && let (Some(old), Some(new)) =
                            (self.state.layout.tabs.get(&tab), next.layout.tabs.get(&tab))
                        && added_main_tile(old, new)
                    {
                        self.keep_view_through_split(tab);
                    }
                    if let Some((_, tab, id)) = self.regroup_focus
                        && next.layout.tabs.get(&tab).is_some_and(|layout| layout.window(&pane_id::address(id)).is_some())
                    {
                        if self.tab == Some(tab) { self.pane = Some(id); }
                        self.regroup_focus = None;
                    }
                    let shared_origin = self.shared_move_origin();
                    let same_workspace = self.workspace_topology_ready
                        && v["workspace"].as_str() == Some(self.workspace.as_str());
                    next.validate()?;
                    if !same_workspace {
                        self.settle.leave_tab();
                        self.pending_reveal = None;
                        self.view_state.clear_instant_reveal();
                    }
                    self.closed_tab = self.tab
                        .filter(|tab| same_workspace && !next.tabs.contains_key(tab))
                        .and_then(|tab| self.closing_tab(tab));
                    if same_workspace { self.retain_monitor_view(&next); }
                    self.state = next;
                    self.workspace_topology_ready = v["workspace"].as_str() == Some(self.workspace.as_str());
                    self.prune_tab_caches();
                    if let Some(epoch) = v["epoch"].as_str() {
                        self.dictation.set_server_epoch(epoch);
                        if self.workspace_topology_ready {
                            self.load_saved_views(epoch);
                        }
                    }
                    self.observe_attention_epoch(v["epoch"].as_str(), cx);
                    self.main_size.topology_received(self.state.revision);
                    self.main_size.other_owners.clear();
                    self.main_size.self_owners.clear();
                    self.titles.clear();
                    self.pinned_tabs.clear();
                    let previous_metadata = std::mem::take(&mut self.metadata);
                    self.apply_metadata(&v, same_workspace.then_some(&previous_metadata), cx);
                    // Panes that moved to another tab or window did not close.
                    self.closed_tab = self.closed_tab.take().filter(|closed| closed.layout.windows.iter()
                        .filter_map(|window| pane_id::parse(&window.key))
                        .all(|id| !self.metadata.contains_key(&id) && !self.transferred_panes.contains(&id)))
                        .map(|mut closed| {
                            closed.metadata = closed.layout.windows.iter()
                                .filter_map(|window| pane_id::parse(&window.key))
                                .filter_map(|id| Some((id, previous_metadata.get(&id)?.clone())))
                                .collect();
                            closed
                        });
                    self.reconcile_dictation_target();
                    if same_workspace {
                        self.transferred_panes.retain(|id| self.metadata.contains_key(id));
                    } else {
                        self.transferred_panes.clear();
                    }
                    for id in previous_metadata.keys().copied() {
                        if !same_workspace || !self.metadata.contains_key(&id) {
                            self.mod_panels.get_mut().retire_pane(id);
                            self.upload_input.drop_pane(id);
                            if same_workspace {
                                self.fail_uploads_for_pane(id, cx);
                            }
                        }
                    }
                    // WorkspacePane._exit_tree closes HyperlinkContextMenu when its pane leaves the session.
                    if self.link_menu.as_ref().is_some_and(|t| !t.in_session(&self.metadata)) {
                        self.link_menu = None;
                    }
                    self.drain_retired_overlay_windows(cx);
                    self.prune_closed_notifications(cx);
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    self.gpu.retain_existing(|id| self.metadata.contains_key(&id)
                        || self.closed_tab.as_ref().is_some_and(|closed| closed.metadata.contains_key(&id))
                        || closed_panes(&self.transition_tabs).any(|(pane, _)| pane == id));
                    self.sync_tiling_defaults()?;
                    self.flush_pending_tab_tiling()?;
                    self.tab_previews.retain(|id, _| self.metadata.contains_key(id));
                    self.title_layouts.retain(&self.state, &self.metadata);
                    self.server_fonts(&v["terminal_font"], cx);
                    if !same_workspace {
                        self.created_tab = None;
                    }
                    let created = CreatedTab::arrived(&mut self.created_tab, |t| self.state.tabs.contains_key(&t));
                    let tab = created
                        .map(|created| created.tab)
                        .or(self.tab)
                        .filter(|t| self.state.tabs.contains_key(t))
                        .or_else(|| self.pending_mod_focus_tab())
                        .or_else(|| {
                            self.session_tabs
                                .get(&self.workspace)
                                .copied()
                                .filter(|tab| self.state.tabs.contains_key(tab))
                        })
                        .or_else(|| {
                            self.restore_placement
                                .take()
                                .and_then(|p| p.tab(&self.workspace))
                                .filter(|t| self.state.tabs.contains_key(t))
                        })
                        .or_else(|| self.view_state.active.take())
                        .or(self.state.active);
                    if self.detach_transfer.is_none() {
                        if !self.apply_monitor_workspace_sync(created.map(|c| c.tab))? {
                            // An empty slot stays shown until a tab fills it.
                            match self.settle_empty_slot() {
                                Some(filled) => self.select_for_app(filled)?,
                                None => self.select_for_app(tab)?,
                            }
                        }
                        // The created pane takes focus once its tab shows, as
                        // when the topology came first.
                        if let Some(CreatedTab { tab: created, pane: Some(pane) }) = created
                            && self.tab == Some(created)
                        {
                            self.pane = Some(pane);
                        }
                        self.resume_mod_focus(cx)?;
                    } else if created.is_some() {
                        self.created_tab = created;
                    }
                    self.begin_shared_move(shared_origin);
                }
                // The tab on screen, and those Push/Pull still draws.
                Event::Scene {
                    session: SessionId(id),
                    commit,
                } if self.drawn_pane(id) => {
                    if !self.mirrors.contains_key(&id) {
                        let u = &commit.update;
                        let [w, h] = self.cell(id);
                        self.mirrors.insert(
                            id,
                            terminal::with_tools(Mirror::new(u.columns, u.rows, (w as u32, h as u32), u.limits)?, self.settings.settings.terminal.as_ref()),
                        );
                    }
                    let mirror = self.mirrors.get_mut(&id).unwrap();
                    let progress = (mirror.progress.state, mirror.progress.value);
                    let ready = mirror.drawn_since_resize() && !commit.update.reset;
                    let reset = mirror.apply_scene(commit)?;
                    if reset {
                        let theme =
                            terminal::apply_theme(mirror, &self.settings.settings.terminal)?;
                        if schedule_theme(&self.published_themes, &mut self.pending_themes, id, theme) {
                        }
                    }
                    // Even unseen panes need a fresh frame for the first draw after a move.
                    dirty.insert(id);
                    if !reset && ready && !changed
                        && self.offscreen_terminals.contains(&id)
                        && self.geometry.is_none() && self.dragging_tab.is_none()
                        && self.arriving.is_none() && self.pending_reveal.is_none()
                        && !self.background_server && cx.windows().len() == 1
                        && !scene_needs_redraw(self.pane == Some(id), self.frames.get(&id).map(Rc::as_ref), progress, mirror)
                    {
                        continue;
                    }
                }
                Event::Asset { session, pixels } if self.mirrors.contains_key(&session.0) => {
                    self.mirrors
                        .get_mut(&session.0)
                        .unwrap()
                        .images
                        .receive_asset(pixels);
                    dirty.insert(session.0);
                }
                Event::Chromium {
                    session,
                    header,
                    bytes,
                } if self.drawn_pane(session.0) => {
                    let datagram_held_ms = header["datagram_held_ms"].as_u64().unwrap_or(0);
                    if self.browser_failure_reason(session.0).is_some() {
                        let frame = header["frame"].as_u64().unwrap_or(0);
                        if frame > 0 {
                            let _ = self.connection.client.send(
                                &json!({"type":"chromium_ack","session":session.0,"frame":frame,"held_ms":datagram_held_ms}),
                            );
                        }
                        continue;
                    }
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    if self.gpu.is_active(session.0) {
                        continue;
                    }
                    let format = video::Format::of(&header);
                    if format == video::Format::Png {
                        if let Some(ack) = self.release_video(session.0) {
                            self.send_video_ack(ack)?;
                        }
                        let frame = header["frame"].as_u64().unwrap_or(0);
                        if frame > 0 {
                            self.connection.client.send(
                                &json!({"type":"chromium_ack","session":session.0,"frame":frame,"held_ms":datagram_held_ms}),
                            )?;
                        }
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        self.gpu.offer(session.0, &mut self.connection.client)?;
                        let part = serde_json::from_value(header["region"].clone()).ok();
                        self.png_decodes.push(session.0, (bytes, part), &self.video_wake, cx);
                    } else if format == video::Format::Error {
                        let _ = self.video_error_frame(session.0, &header, datagram_held_ms);
                        chromium_changed = true;
                    } else if let video::Format::Encoded(codec) = format {
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        self.gpu.offer(session.0, &mut self.connection.client)?;
                        let frame = header["frame"].as_u64().unwrap_or(0);
                        match serde_json::from_value::<graffitty_protocol::ChromiumVideoHeader>(header) {
                            Ok(parsed) => {
                                self.encoded_frame_with_held_ms(
                                    parsed,
                                    bytes,
                                    codec,
                                    datagram_held_ms,
                                )?;
                            }
                            Err(err) => {
                                if let Some(ack) = self.release_video(session.0) {
                                    let _ = self.send_video_ack(ack);
                                }
                                if frame > 0 {
                                    let _ = self.connection.client.send(
                                        &json!({"type":"chromium_ack","session":session.0,"frame":frame,"held_ms":datagram_held_ms}),
                                    );
                                }
                                self.browser_notice.insert(session.0, format!("Invalid Chromium video header: {err}"));
                                self.browser_info.insert(session.0);
                                chromium_changed = true;
                            }
                        }
                    } else if let video::Format::Unsupported(format) = format {
                        if let Some(ack) = self.release_video(session.0) {
                            let _ = self.send_video_ack(ack);
                        }
                        let frame = header["frame"].as_u64().unwrap_or(0);
                        if frame > 0 {
                            let _ = self.connection.client.send(
                                &json!({"type":"chromium_ack","session":session.0,"frame":frame,"held_ms":datagram_held_ms}),
                            );
                        }
                        self.browser_notice.insert(session.0, format!("Unsupported Chromium video format: {format}"));
                        self.browser_info.insert(session.0);
                        chromium_changed = true;
                    }
                }
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                Event::Message(v) if v["type"] == "chromium_gpu_state" && v["active"] == false => {
                    if let Some(id) = v["session"].as_u64() {
                        self.gpu.inactive(id);
                    }
                }
                Event::Message(v) if v["type"] == "pane_update" => {
                    self.metadata(&v, cx);
                    self.reconcile_dictation_target();
                    #[cfg(target_os = "macos")]
                    { metadata_changed = true; }
                }
                Event::Message(v) if v["type"] == graffitty_protocol::layout::LayoutApplied::TYPE => {
                    if let Some(applied) = graffitty_protocol::layout::LayoutApplied::parse(&v) {
                        self.main_size.applied(applied);
                        if let Some(hold) = self.fit_motion.as_mut().and_then(framing::FitMotion::hold_mut) {
                            hold.applied(applied.edit);
                        }
                    }
                }
                Event::FrontendRequest(v) => self.frontend_request(&v, cx)?,
                // RemoteConnection: only this computer's server upgrades this app.
                Event::Message(v) if v["type"] == "update" => {
                    if !self.connection.client.is_remote() {
                        app_socket::leave_for_update(v["relaunch"] == true, cx);
                    }
                }
                Event::Message(v) if v["type"] == "terminal_input" => self.terminal_input_effects(&v),
                Event::Message(v) if v["type"] == "clipboard" || v["type"] == "clipboard_reset" => {
                    self.remote_clipboard(&v, cx);
                }
                Event::Message(v) if v["type"] == "error" => {
                    let error = ServerError::from_reply(&v);
                    if !error.is_pane_gone() {
                        self.messages.record(error.message);
                    }
                }
                _ => continue,
            }
            changed = true;
        }
        #[cfg(target_os = "macos")]
        let terminal_changed = changed && !dirty.is_empty();
        for id in dirty {
            self.refresh(id)?;
        }
        self.sync_find(cx);
        match self.poll_monitor(cx) {
            Ok(updated) => changed |= updated,
            Err(error) => {
                self.messages.record(error.to_string());
                changed = true;
            }
        }
        self.poll_remote_settings(cx);
        changed |= self.poll_empty_session();
        self.poll_notices(cx);
        self.poll_family_reorder()?;
        self.watch_palette(cx);
        self.drain_mod_reports(cx);
        if let Some(pending) = self.detach_transfer.as_ref() {
            let ticket = match pending {
                DetachRequest::Transfer { ticket, .. } | DetachRequest::Switch(ticket) => *ticket,
            };
            if let Some(reply) = self.connection.client.take_reply(ticket) {
                let pending = self.detach_transfer.take().unwrap();
                self.workspace_requests.remove(&ticket);
                match (pending, reply) {
                    (DetachRequest::Transfer { .. }, Ok(target)) => {
                        let session = target["workspace"]
                            .as_str()
                            .ok_or_else(|| anyhow::anyhow!("Missing detached session"))?;
                        let next = self.send_workspace_request(json!({"type":"session_switch","name":session}))?;
                        self.detach_transfer = Some(DetachRequest::Switch(next));
                    }
                    (DetachRequest::Switch(_), Ok(_)) => self.select(self.state.active)?,
                    (pending, Err(err)) => {
                        if let DetachRequest::Transfer { source: Some((source, panes)), .. } = pending {
                            let _ = source.update(cx, |ui, cx| {
                                let r = ui.restore_transferred_panes(&panes);
                                ui.result(r, cx);
                                cx.notify();
                            });
                        }
                        self.tab_strip.tear_tab = None;
                        self.select(self.state.active)?;
                        self.messages.record(err.to_string());
                    }
                }
                changed = true;
            }
        }
        if let Some(id) = self.main_size.ticket
            && let Some(reply) = self.connection.client.take_reply(id)
        {
            self.main_size.ticket = None;
            if let Err(error) = &reply {
                // A refused edit applies nothing; no `layout_applied` follows.
                self.main_size.layout = None;
                // A stale revision (another edit went first) is offered again.
                if error.to_string().contains("revision conflict") {
                    self.main_size.retry_conflict();
                } else {
                    self.main_size.settle_offer();
                }
                if let Some(hold) = self.fit_motion.as_mut().and_then(framing::FitMotion::hold_mut) {
                    hold.refused(id);
                }
            }
            if let Ok(value) = reply {
                let snapshot: Snapshot = serde_json::from_value(value["workspace_state"].clone())?;
                self.main_size.acknowledge_offer(snapshot.revision);
                if snapshot.revision > self.state.revision {
                    snapshot.validate()?;
                    self.state = snapshot;
                    self.prune_tab_caches();
                    self.select(self.tab)?;
                }
            } else if let Err(err) = reply {
                if !err.to_string().contains("revision conflict") {
                    self.messages.record(err.to_string());
                }
            }
            changed = true;
        }
        changed |= self.finish_navigation_inputs(cx)?;
        changed |= self.poll_frontend()?;
        self.upload_replies.retain(|(ticket, sender)| {
            if let Some(reply) = self.connection.client.take_reply(*ticket) {
                let _ = sender.try_send(reply);
                return false;
            }
            true
        });
        self.poll_staged_drops(cx);
        for (id, notice) in std::mem::take(&mut self.requests) {
            let reply = if self.graph.visual_edits.contains_key(&id) {
                let Some(raw) = self.connection.client.take_reply_message(id) else {
                    self.requests.push((id, notice));
                    continue;
                };
                changed = true;
                let Some(result) = self.finish_visual_request(id, raw) else { continue };
                Some(result)
            } else {
                self.connection.client.take_reply(id)
            };
            if let Some(reply) = reply {
                if let Some(sender) = self.pane_drop_replies.remove(&id)
                    && let Some(tab) = reply.as_ref().ok().and_then(|value| value["tab"].as_u64())
                {
                    let _ = sender.try_send(tab);
                }
                self.workspace_requests.remove(&id);
                if let Some((source, panes)) = self.transfer_sources.remove(&id)
                    && reply.is_err()
                {
                    let _ = source.update(cx, |ui, cx| {
                        let r = ui.restore_transferred_panes(&panes);
                        ui.result(r, cx);
                        cx.notify();
                    });
                }
                let tiling_edit = self.tiling_requests.remove(&id);
                if let Some(edit) = &tiling_edit
                    && reply.as_ref().is_err_and(|error| error.to_string().starts_with("Workspace revision conflict"))
                {
                    match edit {
                        TilingEdit::NewTab(tab) => { self.pending_tab_tiling.insert(*tab); }
                        TilingEdit::Defaults => self.tiling_defaults_synced = None,
                        TilingEdit::Expansion { tab, pane, expand } => {
                            if self.tab == Some(*tab)
                                && (self.pending_pane_focus.is_none() || (!*expand && self.pending_pane_focus == Some((*tab, *pane))))
                            {
                                self.deferred_expansion.get_or_insert((*tab, *pane, *expand));
                            }
                        }
                        TilingEdit::Physics { tab, enabled } => {
                            // A more recent click wins over this stale request.
                            self.pending_physics.entry(*tab).or_insert(*enabled);
                        }
                    }
                    changed = true;
                    continue;
                }
                self.drag_switches.retain(|(ticket, ws)| *ticket != id || (reply.is_ok() && ws != &self.workspace));
                self.graph.undo.restore_reply(id, reply.is_ok());
                self.finish_session_selection(id, reply.is_err());
                if let Some((_, target)) = self.restoring_session.take_if(|(ticket, _)| *ticket == id)
                    && reply.is_err() && self.workspace.is_empty()
                {
                    // The selected session may have closed between list and attach.
                    // Retry from a changed catalog, never spin on the refused ID.
                    refused_restore = Some(target);
                    changed = true;
                    continue;
                }
                if self.session_reply(id, reply.is_err()) {
                    changed = true;
                    continue;
                }
                if let Some(drop) = &mut self.strip_drop && drop.ticket == id {
                    drop.destination = reply.as_ref().ok().and_then(|v| v["tab"].as_u64());
                    if drop.destination.is_none() { self.strip_drop = None; }
                }
                if reply.is_err() && self.regroup_focus.is_some_and(|(ticket, _, _)| ticket == id) {
                    self.regroup_focus = None;
                }
                if reply.is_err() && self.arriving.as_ref().is_some_and(|arriving| arriving.ticket == id) {
                    self.arriving = None;
                    self.select(self.tab)?;
                }
                if let Some((ticket, tab, pane)) = self.pane_focus_ticket && ticket == id {
                    self.pane_focus_ticket = None;
                    match &reply {
                        Ok(value) => {
                            let snapshot: Snapshot = serde_json::from_value(value["workspace_state"].clone())?;
                            if snapshot.revision > self.state.revision {
                                snapshot.validate()?;
                                self.state = snapshot;
                                self.prune_tab_caches();
                                self.select(self.tab)?;
                            }
                        }
                        Err(error) if error.to_string().contains("revision conflict") => {
                            self.pending_pane_focus.get_or_insert((tab, pane));
                        }
                        Err(error) => {
                            self.messages.record(error.to_string());
                        }
                    }
                    changed = true;
                    continue;
                }
                self.tab_choice_reply(id, reply.is_ok())?;
                if self.navigator_config_ticket == Some(id) {
                    self.navigator_config_ticket = None;
                    if let Ok(value) = &reply
                        && let Some(mode) = value["result"]["algorithm"].as_str()
                    {
                        self.navigator_algorithm = mode.to_owned();
                    }
                }
                if let Some((ticket, tab, origin)) = self.chromium_focus_request && ticket == id {
                    self.chromium_focus_request = None;
                    if self.tab == Some(tab) && self.pane == Some(origin)
                        && let Ok(value) = &reply
                        && let Some(key) = value["result"]["chromium"].as_str()
                        && let Some(browser) = pane_id::parse(key)
                    {
                        self.pane = Some(browser);
                    }
                }
                if let Some((ticket, tab, origin)) = self.focus_request && ticket == id {
                    self.focus_request = None;
                    if self.tab == Some(tab) && self.pane == Some(origin) && let Ok(value) = &reply {
                        let result = &value["result"];
                        if result["outcome"] == "moved"
                            && let Some(key) = result["destination"].as_str()
                            && self.pane_rects.contains_key(key)
                            && let Some(pane) = pane_id::parse(key)
                        {
                            self.pane = Some(pane);
                            self.pending_reveal = Some(pane);
                        }
                        if let Some(direction) = self.focus_queue.pop_front() {
                            self.focus_direction(direction)?;
                        }
                    } else {
                        self.focus_queue.clear();
                    }
                }
                if let Some((ticket, target)) = self.close_request && ticket == id {
                    self.close_request = None;
                    let still_present = match target {
                        WorkspaceTarget::Pane(id) => self.metadata.contains_key(&id),
                        WorkspaceTarget::Tab(id) => self.state.tabs.contains_key(&id),
                        WorkspaceTarget::Session(_) => false,
                    };
                    if still_present {
                        // TerminalHost: unknown status never kills silently; closing
                        // the session's last panes always confirms too.
                        let idle = matches!(&reply, Ok(value) if value["confirmation_required"] == false)
                            && !self.affects_all_panes(target);
                        if idle {
                            let r = match target {
                                WorkspaceTarget::Tab(tab) => self.request(json!({"type":"close_group","session":tab,"tab":tab})),
                                WorkspaceTarget::Pane(pane) => self.request(json!({"type":"close","session":pane})),
                                WorkspaceTarget::Session(_) => Ok(()),
                            };
                            self.result(r, cx);
                        } else if self.pending_close.is_none() {
                            self.prompt_close(target);
                            let _ = self.host_window.update(cx, |_, window, _| Self::request_redraw(window));
                        }
                    }
                    changed = true;
                    continue;
                }
                if self.divider_reply(id, reply.as_ref().ok(), reply.as_ref().is_err_and(|e| e.to_string().contains("revision conflict")))? {
                    changed = true;
                    continue;
                }
                if self.session_rename_reply(id, reply.is_err()) {
                    changed = true;
                    continue;
                }
                if self.font_reply(id, reply.as_ref().err().map(ToString::to_string)) {
                    changed = true;
                    continue;
                }
                if self.history_reply(id, &reply) {
                    changed = true;
                    continue;
                }
                let creation = self.creations.iter().position(|c| c.ticket == id)
                    .map(|at| self.creations.swap_remove(at));
                let superseded = creation.is_some_and(|c| c.superseded);
                match reply {
                    Ok(value) => {
                        let created = match Creation::reply(creation, value["created"].as_u64()) {
                            CreationReply::Regroup { slot, pane } => {
                                // The regroup reply carries the final tab ID in this slot.
                                let request = json!({
                                    "type": "regroup", "pane": pane_id::address(pane), "subtab": slot + 1,
                                });
                                let ticket = self.connection.client.request_async(request)?;
                                self.creations.push(Creation { ticket, superseded, stage: CreationStage::Regroup(pane) });
                                self.requests.push((ticket, None));
                                changed = true;
                                continue;
                            }
                            CreationReply::Ready(pane) => pane,
                        };
                        self.graph.pending_edits.retain(|&ticket| ticket != id);
                        let drop_applied = self.pending_drop.as_ref().is_some_and(|drop| drop.waits_for(id));
                        // The reply can precede the workspace broadcast. Apply it
                        // before comparing the next queued toggle to the layout.
                        if drop_applied || tiling_edit.is_some() {
                            let snapshot: Snapshot =
                                serde_json::from_value(value["workspace_state"].clone())?;
                            snapshot.validate()?;
                            // A server without pane expansion can acknowledge the edit
                            // while applying only the focus change.
                            if let Some(TilingEdit::Expansion { tab, pane, expand: true }) = &tiling_edit
                                && self.tab == Some(*tab)
                                && self.deferred_expansion.is_none()
                                && let Some(layout) = snapshot.layout.tabs.get(tab)
                                && layout.can_expand(&pane_id::address(*pane))
                                && layout.expanded_tile().and_then(pane_id::parse) != Some(*pane)
                            {
                                self.error_notice(
                                    "Expand pane to Main View",
                                    "The server did not expand the pane. Check that the server is running Graffitty 0.0.16 or later.",
                                    cx,
                                );
                            }
                            if drop_applied { self.pending_drop = None; }
                            if snapshot.revision > self.state.revision || (drop_applied && snapshot.revision == self.state.revision) {
                                self.state = snapshot;
                                self.prune_tab_caches();
                                self.select(self.tab)?;
                            }
                        }
                        if let Some(tab) = value["tab"].as_u64() {
                            if created.is_some() {
                                self.claim_created_tab(tab, cx);
                                self.apply_new_tab_tiling(tab)?;
                            }
                            if !superseded {
                                self.created_tab = CreatedTab::awaiting(tab, created, self.state.tabs.contains_key(&tab));
                                if self.created_tab.is_none() {
                                    self.select_for_app(Some(tab))?;
                                }
                            }
                        }
                        if let Some(id) = created
                            && !superseded
                            && self.created_tab.is_none_or(|created| created.pane != Some(id))
                        {
                            self.pane = Some(id);
                        }
                    }
                    Err(error) => {
                        if let Some(pos) = self.graph.pending_edits.iter().position(|&ticket| ticket == id) {
                            self.graph.pending_edits.swap_remove(pos);
                            self.connection.client.rollback_graph();
                        }
                        if self.pending_drop.as_ref().is_some_and(|drop| drop.waits_for(id)) {
                            // A drop refused as stale retries on the newer layout.
                            if self.drop_refused(id, error.to_string().contains("revision conflict")) {
                                self.retry_pending_drop()?;
                                changed = true;
                                continue;
                            }
                            self.pending_drop = None;
                            self.select(self.tab)?;
                        }
                        if ServerError::pane_gone(&error) {
                            // The pane closed or moved before the request arrived.
                        } else if let Some(title) = notice {
                            let toast = cx
                                .default_global::<notifications::History>()
                                .post(title, error.to_string());
                            self.deliver_notice(toast, cx);
                        } else {
                            self.messages.record(error.to_string());
                        }
                    }
                }
                changed = true;
            } else {
                self.requests.push((id, notice));
            }
        }
        // A catalog may arrive before the create reply. Let a successful
        // creation attach first, or use the catalog if another client won.
        if (session_list_changed || was_creating || refused_restore.is_some())
            && self.restoring_session.is_none()
            && self.remote_initial_session.is_some()
            && self.first_session() != servers::FirstSession::Creating
            && let Some(target) = graffitty_client_core::remote_state::restore_switch(
                &self.sessions, &mut self.remote_initial_session, &self.workspace, refused_restore.as_deref(),
            )
        {
            let request = json!({"type":"session_switch", "name":target});
            let ticket = self.send_workspace_request_with_restore(request.clone(), false)?;
            if !self.workspace.is_empty() {
                self.expect_session_reply(ticket, &request);
            }
            self.requests.push((ticket, None));
            self.restoring_session = Some((ticket, target));
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            chromium_changed |= self
                .gpu
                .poll(&mut self.connection.client, &self.subscribed)?;
            for id in self.gpu.take_activated() {
                if let Some(ack) = self.release_video(id) {
                    self.send_video_ack(ack)?;
                }
            }
        }
        self.sync_tiling_defaults()?;
        self.flush_pending_tab_tiling()?;
        self.retry_pending_drop()?;
        self.publish_pane_focus()?;
        self.flush_deferred_expansion()?;
        self.flush_pending_physics()?;
        chromium_changed |= self.poll_png(cx);
        chromium_changed |= self.poll_video()?;
        // Prevent unbounded RSS buildup while backgrounded (render() is paused
        // while poll() keeps receiving Chromium PNG/video frames).
        if self.retired_previews.len() > 2 {
            let retired = std::mem::take(&mut self.retired_previews);
            let host = self.host_window;
            cx.defer(move |cx| {
                let _ = host.update(cx, |_, win, _| {
                    for picture in retired {
                        let _ = win.drop_image(picture.image);
                    }
                });
            });
        }
        changed |= chromium_changed;
        changed |= self.poll_filetree()?;
        self.finish_strip_drop(cx)?;
        self.send_session_drop()?;
        self.retry_divider_cancel()?;
        self.track_graph_edit(cx);
        self.flush_terminal_themes()?;
        self.flush_terminal_assets()?;
        self.poll_chromium_resources(cx);
        self.poll_abandoned_browser_menus(cx);
        if let Some(tab) = self.pending_monitor_family_tab.take()
            && let Some(member) = self.monitor.clone()
        {
            member.sync_family_for_tab(tab, self, cx);
        }
        if self.resource_revision != initial_resource_revision {
            resources::notify_monitors(cx);
        }
        if changed && (self.geometry.is_some() || self.dragging_tab.is_some()) {
            pane_drag::window_drop::refresh_receiver(self.host_window, cx);
            tab_preview::refresh(cx);
        }
        #[cfg(target_os = "macos")]
        if !self.background_server && (terminal_changed || chromium_changed || metadata_changed || self.state.revision != initial_revision || session_list_changed
            || self.tab_menu.open != tab_menu_was_open)
        {
            self.host_window.update(cx, |_, window, _| {
                Self::request_redraw(window);
            })?;
        }
        Ok(changed)
    }

    fn request_redraw(window: &mut Window) {
        #[cfg(target_os = "macos")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = HasWindowHandle::window_handle(window)
                && let RawWindowHandle::AppKit(view) = handle.as_raw()
            {
                let view = unsafe { &*view.ns_view.as_ptr().cast::<objc2_app_kit::NSView>() };
                view.setNeedsDisplay(true);
            }
        }
        // Not `request_animation_frame`: that needs the view being painted,
        // and this runs from event handlers too.
        #[cfg(not(target_os = "macos"))]
        window.refresh();
    }

    /// Sends queued terminal themes to panes the server streams; see
    /// [`flush_pending_themes`].
    pub(crate) fn flush_terminal_themes(&mut self) -> Result<()> {
        if self.pending_themes.is_empty() || !self.workspace_media_ready() {
            return Ok(());
        }
        let closing = self.filetree.as_ref().and_then(|t| t.closing);
        let transferred = &self.transferred_panes;
        let streamed: Vec<_> = self
            .connection
            .client
            .subscribed()
            .iter()
            .copied()
            .filter(|SessionId(id)| !transferred.contains(id))
            .collect();
        let shown: Vec<_> = self
            .subscribed
            .iter()
            .copied()
            .filter(|SessionId(id)| !transferred.contains(id))
            .collect();
        let client = &mut self.connection.client;
        flush_pending_themes(
            &streamed,
            &shown,
            closing,
            &mut self.pending_themes,
            &mut self.published_themes,
            |id, theme| {
                client.send(&json!({"type":"terminal_theme","session":id,"theme":theme}))?;
                Ok(())
            },
        )
    }

    pub(crate) fn workspace_media_ready(&self) -> bool {
        workspace_media_ready(
            self.messages.server_lost(),
            self.workspace_topology_ready,
            &self.workspace,
            !self.workspace_requests.is_empty(),
        )
    }

    pub(crate) fn can_target_pane(&self, id: u64) -> bool {
        can_target_pane(
            self.workspace_media_ready(),
            self.metadata.contains_key(&id),
            self.transferred_panes.contains(&id),
        )
    }

    pub(crate) fn send_pane_input(&mut self, pane: u64, bytes: &[u8]) -> Result<()> {
        self.send_pane_input_with_commit(pane, bytes, false)
    }

    pub(crate) fn send_pane_input_with_commit(
        &mut self,
        pane: u64,
        bytes: &[u8],
        commit: bool,
    ) -> Result<()> {
        if !self.can_target_pane(pane) {
            return Ok(());
        }
        self.upload_input.input_with_commit(&mut self.connection.client, pane, bytes, commit)
    }

    pub(crate) fn sync_video_viewports(&mut self, video_viewports: BTreeMap<u64, StreamView>) {
        self.browser_streams.get_mut().retain(|id, _| video_viewports.contains_key(id));
        let Some(next) = next_video_viewports(
            self.workspace_media_ready(),
            self.connection.client.subscribed(),
            &self.video_viewports,
            &video_viewports,
        ) else {
            return;
        };
        // The wire protocol accepts per-pane quality hints for up to 32 views.
        let few = next.len() <= 32;
        let hints: BTreeMap<_, _> = next.iter().filter(|_| few).map(|(id, view)| (id, view.height)).collect();
        let regions: BTreeMap<_, _> = next.iter().filter(|_| few).filter_map(|(id, view)| Some((id, view.part?))).collect();
        match self
            .connection
            .client
            .send(&json!({"type":"chromium_stream","viewports":hints,"regions":regions}))
        {
            Ok(_) => self.video_viewports = next,
            Err(e) => self.messages.record(e.to_string()),
        }
    }

    pub(crate) fn flush_terminal_assets(&mut self) -> Result<()> {
        if self.pending_terminal_assets.is_empty() || !self.workspace_media_ready() {
            return Ok(());
        }
        let transferred = &self.transferred_panes;
        let streamed: Vec<_> = self
            .connection
            .client
            .subscribed()
            .iter()
            .copied()
            .filter(|SessionId(id)| !transferred.contains(id))
            .collect();
        let mirrors = &self.mirrors;
        let client = &mut self.connection.client;
        flush_pending_assets(
            &streamed,
            &mut self.pending_terminal_assets,
            |id, asset| mirrors.get(&id).is_some_and(|m| m.images.assets.contains_key(asset)),
            |id, asset| {
                client.send(&json!({"type":"terminal_asset_request","session":id,"asset":asset}))
            },
        )
    }

    fn metadata(&mut self, v: &Value, cx: &mut Context<Self>) {
        self.apply_metadata(v, None, cx);
    }

    fn apply_metadata(
        &mut self,
        v: &Value,
        previous: Option<&BTreeMap<u64, Value>>,
        cx: &mut Context<Self>,
    ) {
        self.resource_revision += 1;
        for tab in v["tabs"].as_array().into_iter().flatten() {
            if let (Some(id), Some(title)) = (tab["id"].as_u64(), tab["title"].as_str()) {
                match tab["size_owner"].as_str() {
                    Some("self") => self.main_size.set_size_owner(id, framing::SizeOwner::SelfOwned),
                    Some("other") => self.main_size.set_size_owner(id, framing::SizeOwner::Other),
                    Some(_) => self.main_size.set_size_owner(id, framing::SizeOwner::None),
                    None => {}
                }
                match tab["pinned"].as_bool() {
                    Some(true) => { self.pinned_tabs.insert(id); }
                    Some(false) => { self.pinned_tabs.remove(&id); }
                    None => {}
                }
                self.titles.insert(id, title.to_owned());
            }
        }
        for group in ["panes", "chromiums"] {
            for item in v[group].as_array().into_iter().flatten() {
                if let (Some(id), Some(fields)) = (item["id"].as_u64(), item.as_object()) {
                    if group == "chromiums" && fields.contains_key("state") {
                        let before = previous
                            .unwrap_or(&self.metadata)
                            .get(&id)
                            .map_or(Value::Null, |m| m["state"].clone());
                        self.chromium_notices(&before, &item["state"], cx);
                        if browser::should_reset_chromium_media(&before, &item["state"]) {
                            #[cfg(any(target_os = "macos", target_os = "windows"))]
                            self.gpu.reset(id);
                            self.png_decodes.cancel(id);
                            if let Some(prev) = self.browsers.remove(&id) {
                                self.retired_previews.push(prev);
                            }
                            self.drop_browser_part(id);
                            if let Some(ack) = self.release_video(id) {
                                let _ = self.send_video_ack(ack);
                            }
                        }
                    }
                    self.metadata
                        .entry(id)
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                        .unwrap()
                        .extend(fields.clone());
                }
            }
        }
        self.refresh_tab_menu(false);
    }

    /// A pane's metadata, including one carried in from another session or
    /// one that closed with its tab and is still leaving.
    fn pane_meta(&self, id: u64) -> &Value {
        if !self.metadata.contains_key(&id)
            && let Some((_, meta)) = closed_panes(&self.transition_tabs).find(|(pane, _)| *pane == id)
        {
            return meta;
        }
        pane_drag::pane_meta(&self.metadata, self.geometry.as_ref(), self.arriving.as_ref(), id)
    }
    fn cell(&self, id: u64) -> [f32; 2] {
        let m = &self.pane_meta(id)["font_metrics"];
        [
            m["width"].as_u64().unwrap_or(11) as f32,
            m["height"].as_u64().unwrap_or(24) as f32,
        ]
    }
    /// Configured `[tiling] enabled` and `[tiling] gap` defaults from `client.toml`.
    fn configured_tiling(&self) -> (Option<bool>, Option<f32>) {
        let tiling = self.settings.settings.tiling.as_ref();
        let enabled = tiling.and_then(|t| t.enabled);
        let gap = tiling
            .and_then(|t| t.gap)
            .filter(|g| g.is_finite())
            .map(|g| g.clamp(0., 128.) as f32);
        (enabled, gap)
    }

    fn sync_tiling_defaults(&mut self) -> Result<()> {
        if !self.workspace_topology_ready || self.workspace.is_empty() || !self.workspace_requests.is_empty() {
            return Ok(());
        }
        if !self.tiling_requests.is_empty() || self.main_size.ticket.is_some() || self.pane_focus_ticket.is_some() {
            return Ok(());
        }
        if self.tiling_defaults_synced.as_deref() == Some(self.workspace.as_str()) {
            return Ok(());
        }
        self.tiling_defaults_synced = Some(self.workspace.clone());
        if self.fresh_session.take().as_deref() == Some(self.workspace.as_str()) {
            self.pending_tab_tiling.extend(self.state.order.first());
        }
        let (enabled, _) = self.configured_tiling();
        if let Some(enabled) = enabled && self.state.layout.default_enabled != enabled {
            self.request_tiling_edit(json!({
                "type": "workspace_edit",
                "expected_revision": self.state.revision,
                "edit": {"op": "defaults", "enabled": enabled},
            }), TilingEdit::Defaults)?;
        }
        Ok(())
    }

    pub(crate) fn apply_new_tab_tiling(&mut self, tab: u64) -> Result<()> {
        if !self.workspace_topology_ready || !self.workspace_requests.is_empty()
            || !self.tiling_requests.is_empty() || self.main_size.ticket.is_some() || self.pane_focus_ticket.is_some()
        {
            self.pending_tab_tiling.insert(tab);
            return Ok(());
        }
        let (enabled, gap) = self.configured_tiling();
        if enabled.is_none() && gap.is_none() {
            return Ok(());
        }
        let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else {
            self.pending_tab_tiling.insert(tab);
            return Ok(());
        };
        self.pending_tab_tiling.remove(&tab);
        let mut changed = false;
        if let Some(enabled) = enabled && layout.enabled != enabled {
            layout.enabled = enabled;
            changed = true;
        }
        if let Some(gap) = gap && layout.gap != Some(gap) {
            layout.gap = Some(gap);
            changed = true;
        }
        if changed {
            self.request_tiling_edit(json!({
                "type": "workspace_edit",
                "expected_revision": self.state.revision,
                "edit": {"op": "tab", "tab": tab, "layout": layout, "settings": null},
            }), TilingEdit::NewTab(tab))?;
        }
        Ok(())
    }

    fn request_tiling_edit(&mut self, value: Value, edit: TilingEdit) -> Result<()> {
        let ticket = self.connection.client.request_async(value)?;
        self.tiling_requests.insert(ticket, edit);
        self.requests.push((ticket, None));
        Ok(())
    }

    fn flush_pending_tab_tiling(&mut self) -> Result<()> {
        let pending: Vec<u64> = self
            .pending_tab_tiling
            .iter()
            .copied()
            .filter(|tab| self.state.layout.tabs.contains_key(tab))
            .collect();
        for tab in pending {
            self.apply_new_tab_tiling(tab)?;
        }
        Ok(())
    }

    fn terminal_content_insets(&self, meta: &Value) -> [f32; 4] {
        let padding = self.pane_padding();
        let default_pad = world_settings::FlatWorld::default().padding;
        let insets = meta["content_insets"].as_array();
        let fallback = [
            padding[0] + 4.,
            pane_header::HEIGHT + padding[1],
            padding[2] + 4.,
            padding[3] + 4.,
        ];
        std::array::from_fn(|i| {
            insets
                .and_then(|a| a.get(i))
                .and_then(Value::as_f64)
                .map(|v| (v as f32 + (padding[i] - default_pad[i])).max(0.))
                .unwrap_or(fallback[i])
        })
    }

    fn refresh(&mut self, id: u64) -> Result<()> {
        let size = self
            .metadata
            .get(&id)
            .and_then(|v| v["font_size"].as_u64())
            .unwrap_or(18);
        let cell = self.cell(id);
        let insets = self.terminal_content_insets(self.pane_meta(id));
        let pane_height = self.pane_rects.get(&pane_id::address(id)).map(|r| r[3]);
        if let Some(mirror) = self.mirrors.get_mut(&id) {
            let visible_rows = pane_height
                .filter(|_| cell[1] > 0.)
                .map(|h| ((h - insets[1] - insets[3]).max(0.) / cell[1]).max(f32::from(mirror.rows)))
                .unwrap_or_else(|| f32::from(mirror.rows));
            let (mut frame, _) = mirror.frame_visible(size as u16, visible_rows)?;
            let cell_decorations = Rc::new(mirror.decorations.clone());
            use graffitty_terminal_core::vt::terminal::ScrollViewport;
            mirror
                .vt
                .scroll_viewport(ScrollViewport::Delta(-(mirror.scroll.ceil() as isize)));
            let decorations = graffitty_client_core::tools::viewport_decorations(
                &mut mirror.vt,
                &mirror.tools,
                mirror.rows,
                mirror.columns,
                frame.lines.len(),
            );
            mirror.vt.scroll_viewport(ScrollViewport::Bottom);
            let (spans, labels) = decorations?;
            selection::highlight(&mut frame, &spans, self.settings.settings.terminal.as_ref());
            // The quick select: green bold matches and yellow labels on black.
            terminal::paint_quick_select(&mut frame, &labels);
            self.tab_previews.remove(&id);
            if self.arriving.as_ref().is_some_and(|arriving| arriving.pane == id) {
                self.arriving = None;
            }
            let frame = Rc::new(frame);
            self.reflows.refresh(id, [mirror.columns, mirror.rows], mirror.resizes(), || {
                Some((self.frames.get(&id)?.clone(), self.terminal_decorations.get(&id).cloned()))
            });
            if let Some(old) = self.frames.get(&id) {
                terminal_runs::replace(old, &frame, &cell_decorations);
            }
            self.held_panes.remember_reflow(id, &frame, &cell_decorations, || dock_slide::live_grid(Some(mirror)));
            if let Some(previous) = self.frames.insert(id, frame.clone())
                && let Ok(spare) = Rc::try_unwrap(previous)
            {
                mirror.recycle_frame(spare);
            }
            self.terminal_decorations.insert(id, cell_decorations);
            // An older frame still kept (a held pane) keeps its images.
            self.frame_views.keep_older(id);
            let missing = self.graphics.refresh_visible(id, mirror, cell, visible_rows);
            // What this frame shows besides its cells, for content kept from it.
            self.frame_views.record(id, &frame, frame_view::FrameView {
                graphics: self.graphics.layers.get(&id).cloned(),
                cursor: mirror.logical_cursor,
                scroll_fraction: mirror.scroll - mirror.scroll.ceil(),
            });
            let missing = missing?;
            if !missing.is_empty() {
                self.pending_terminal_assets
                    .entry(id)
                    .or_default()
                    .extend(missing);
            }
        }
        self.flush_terminal_assets()?;
        Ok(())
    }

    /// The graph's ports accept drags and its reroute handles show: its panel
    /// is open, or the workspace is in Overview or zoomed out below the main
    /// view. Ports are painted at every zoom.
    fn graph_editable(&self, window: &Window) -> bool {
        self.graph.open || self.tab.and_then(|id| self.tab_area(id)).is_some_and(|area| {
            self.framing == framing::FrameMode::Overview
                || self.base_projection(window, area).0 < 0.95 * self.fit_projection(window, area, framing::FrameMode::Main).0
        })
    }

    /// The camera point: the centre of the visible workspace.
    fn view_centre(&self, window: &Window) -> [f32; 2] {
        let w = f32::from(window.viewport_size().width);
        let h = f32::from(window.viewport_size().height) - self.chrome_height();
        let [l, r, t, b] = self.docks.insets(w, h);
        [l + (w - l - r) * 0.5, t + (h - t - b) * 0.5]
    }

    /// The view a tab switch's camera flight lands on.
    fn unglided_projection(&self, window: &Window, area: [f32; 4]) -> (f32, f32, f32) {
        let (scale, ox, oy) = self.base_projection(window, area);
        let view = self.adaptive.project(scale, ox, oy);
        self.fit_motion.as_ref().map_or(view, |motion| motion.project(view, self.view_centre(window)))
    }

    fn sheet_projection(&self, window: &Window, area: [f32; 4]) -> (f32, f32, f32) {
        self.glide.as_ref().and_then(|glide| glide.shown(area))
            .unwrap_or_else(|| self.unglided_projection(window, area))
    }

    fn base_projection(&self, window: &Window, area: [f32; 4]) -> (f32, f32, f32) {
        let (scale, x, y) = self.fit_projection(window, area, self.framing);
        self.navigation.project(scale, x, y)
    }

    fn fit_projection(
        &self,
        window: &Window,
        area: [f32; 4],
        mode: framing::FrameMode,
    ) -> (f32, f32, f32) {
        let viewport = window.viewport_size();
        let w = f32::from(viewport.width).max(1.);
        let workspace_h = (f32::from(viewport.height) - self.chrome_height()).max(1.);
        let insets = self.dock_view_insets(w, workspace_h);
        let fit = self.fit_projection_with_insets(window, area, mode, insets);
        self.dock_slide_projection(window, area, mode, [w, workspace_h], insets, fit)
    }

    /// `fit_projection` where it rests for the docks' target, without a
    /// running dock slide's motion: where a gesture's navigation is based.
    pub(crate) fn resting_fit_projection(&self, window: &Window, area: [f32; 4], mode: framing::FrameMode) -> (f32, f32, f32) {
        let viewport = window.viewport_size();
        let w = f32::from(viewport.width).max(1.);
        let workspace_h = (f32::from(viewport.height) - self.chrome_height()).max(1.);
        self.fit_projection_with_insets(window, area, mode, self.dock_view_insets(w, workspace_h))
    }

    pub(crate) fn fit_projection_with_insets(
        &self,
        window: &Window,
        area: [f32; 4],
        mode: framing::FrameMode,
        insets: [f32; 4],
    ) -> (f32, f32, f32) {
        let viewport = window.viewport_size();
        let w = f32::from(viewport.width).max(1.);
        let h = f32::from(viewport.height);
        if mode == framing::FrameMode::Overview {
            // Overview fits the full canvas above any touch key strip. The sheet starts below the tab bar.
            let kh = (h - self.key_strip_reserve()).max(1.);
            let (target, coverage) = self.frame_target(mode, [0., 0., w, kh]);
            let scale = coverage * (w / target[2].max(1.)).min(kh / target[3].max(1.));
            let ox = (w - target[2] * scale) * 0.5 + (area[0] - target[0]) * scale;
            let oy = -self.tab_bar_height() + (kh - target[3] * scale) * 0.5 + (area[1] - target[1]) * scale;
            return (scale, ox, oy);
        }
        let workspace_h = (h - self.chrome_height()).max(1.);
        let (target, coverage) = self.frame_target(mode, area);
        graffitty_scene_core::main_detent::fit_in_insets([w, workspace_h], insets, area, target, coverage)
    }

    fn click_pane(&mut self, id: u64, cx: &mut Context<Self>) {
        self.deferred_expansion = None;
        if self.pane != Some(id) {
            self.composition = Default::default();
            self.terminal_presses.switch_pane();
        }
        self.pane = Some(id);
        let result = self.request_pane_focus(id);
        self.result(result, cx);
    }

    fn request_pane_focus(&mut self, id: u64) -> Result<()> {
        self.retain_navigation_focus(self.tab.map(|tab| (tab, id)));
        self.bar_input.retain_pane(Some(id));
        self.pending_pane_focus = self.tab.map(|tab| (tab, id));
        self.publish_pane_focus()
    }

    fn workspace_edit_pending(&self) -> bool {
        !self.workspace_topology_ready || !self.workspace_requests.is_empty()
            || self.pane_focus_ticket.is_some() || self.main_size.ticket.is_some()
            || !self.tiling_requests.is_empty()
    }

    fn flush_deferred_expansion(&mut self) -> Result<()> {
        let Some((tab, pane, expand)) = self.deferred_expansion else { return Ok(()) };
        if self.tab != Some(tab) {
            self.deferred_expansion = None;
        } else if !self.workspace_edit_pending() && self.pending_pane_focus.is_none() {
            self.deferred_expansion = None;
            let key = pane_id::address(pane);
            let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { return Ok(()) };
            if (layout.expanded_tile() == Some(key.as_str())) == expand { return Ok(()) }
            if expand {
                if !layout.toggle_expanded(&key) { return Ok(()) }
            } else {
                // A restore can follow a newer focus request. Keep that focus.
                layout.expanded = None;
            }
            self.request_tiling_edit(json!({"type":"workspace_edit","expected_revision":self.state.revision,
                "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}),
                TilingEdit::Expansion { tab, pane, expand })?;
        }
        Ok(())
    }

    fn publish_pane_focus(&mut self) -> Result<()> {
        // A drag commits against the revision it started from: focus waits
        // for the drop rather than moving that revision mid-drag.
        if self.workspace_edit_pending() || self.geometry.is_some() || self.pending_drop.is_some() { return Ok(()) }
        let Some((tab, id)) = self.pending_pane_focus.take() else { return Ok(()) };
        if self.transferred_panes.contains(&id) { return Ok(()); }
        let Some(layout) = self.state.layout.tabs.get(&tab) else { return Ok(()) };
        let key = pane_id::address(id);
        // TerminalHost.reveal_pane: focusing a stashed pane shows it.
        let Some(shown) = layout.window(&key).map(|w| w.shown) else { return Ok(()) };
        if layout.focused == key && shown { return Ok(()) }
        let mut layout = layout.clone();
        if let Some(window) = layout.window_mut(&key) { window.shown = true; }
        layout.focused = key;
        layout.reconcile_expansion();
        let ticket = self.connection.client.request_async(json!({"type":"workspace_edit",
            "expected_revision":self.state.revision, "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
        self.pane_focus_ticket = Some((ticket, tab, id));
        self.requests.push((ticket, None));
        Ok(())
    }

    fn remember_tab_pane(&mut self) {
        if let (Some(tab), Some(pane)) = (self.tab, self.pane)
            && self.state.tabs.contains_key(&tab)
        {
            self.last_pane_by_tab.insert(tab, pane);
        }
    }

    /// Forget per-tab caches of tabs the current topology no longer has.
    /// Call wherever `self.state` takes a new snapshot, never per frame.
    pub(crate) fn prune_tab_caches(&mut self) {
        // A late topology of the session just left must not touch this one's.
        if self.workspace_topology_ready {
            self.settle.reconcile(&self.workspace, &mut self.state);
        }
        let tabs = &self.state.tabs;
        self.last_pane_by_tab.retain(|tab, _| tabs.contains_key(tab));
        self.graph.retain_lane_tabs(|tab| tabs.contains_key(&tab));
    }

    /// Selects a tab nobody picked (one just created, or the one left after a
    /// close), so tabs still being created may take the selection later.
    fn select_for_app(&mut self, tab: Option<u64>) -> Result<()> {
        let creations = std::mem::take(&mut self.creations);
        let result = self.select(tab);
        self.creations = creations;
        result
    }

    /// The shown `tab` as it is now, about to leave the workspace.
    fn closing_tab(&self, tab: u64) -> Option<ClosedTab> {
        Some(ClosedTab {
            tab,
            layout: self.state.layout.tabs.get(&tab)?.clone(),
            area: self.state.tabs.get(&tab)?.area,
            metadata: BTreeMap::new(),
            strips: self.painted_strips.clone(),
            strip_order: self.strip_order(),
            visible: self.visible_tabs().into_owned(),
            subtabs: self.state.subtabs.clone(),
        })
    }

    fn select(&mut self, tab: Option<u64>) -> Result<()> {
        self.select_view(tab, self.empty_slot)
    }

    fn select_view(&mut self, tab: Option<u64>, empty: Option<(u64, usize)>) -> Result<()> {
        let empty = empty.filter(|_| tab.is_none());
        let closed = self.closed_tab.take().filter(|closed| self.tab == Some(closed.tab));
        if let Some(n) = SMOKE_TAB_SELECT_CALLS.get() {
            SMOKE_TAB_SELECT_CALLS.set(Some(n + 1));
        }
        let visible = self.visible_tabs().into_owned();
        let tab = tab.and_then(|t| {
            visible
                .contains(&t)
                .then_some(t)
                .or_else(|| visible.first().copied())
        });
        let close_origin = self.pane_close_origin(tab);
        if self.tab != tab || self.empty_slot != empty {
            self.retain_navigation_focus(None);
            // Another tab chosen first supersedes a created tab still awaited.
            if self.created_tab.is_some_and(|created| Some(created.tab) != tab) {
                self.created_tab = None;
            }
            for creation in &mut self.creations { creation.superseded = true; }
            if self.monitor.is_some() {
                self.pending_monitor_family_tab = tab;
            }
            let next_index = visible.iter().position(|id| Some(*id) == tab);
            // A switch during Push/Pull retires what is on screen instead.
            let now = session_transition::frame_instant();
            let mut interrupted_area = None;
            if let Some(prev) = self.departure.take()
                && prev.phase_at(now) < 1.
            {
                interrupted_area = Some(prev.area);
                let arriving = self.tab.and_then(|old| tab_transition::Departure::capture(self, old, 1., true));
                self.retire_tab_transition(prev, arriving, now);
            }
            if self.tab.is_some() && tab.is_some() {
                // TerminalWorld._set_session_transition_active(false) ->
                // _clear_switch_visuals: a tab switch frees every session layer,
                // flying and retiring, and Push/Pull leaves from the live tab.
                // Session dust never shares the screen with a tab's zoom.
                self.session_flight = None;
                self.flat_lens.cancel_session_bind();
                if self.terminal_world().has_3d_wall() {
                    self.flat_lens.begin_tab_switch(now, flat_world::SWITCH_LENS_DURATION);
                }
            }
            let strip_order = self.strip_order();
            // A closed tab is only in the orders from before it closed.
            let (strip_order, order, subtabs) = match &closed {
                Some(closed) => (&closed.strip_order, &closed.visible, closed.subtabs.as_ref()),
                None => (&strip_order, &visible, self.state.subtabs.as_ref()),
            };
            self.departure = match (self.tab, tab) {
                (Some(old), Some(next)) if self.tab_effect == tab_transition::Mode::PushPull
                    && self.effect_allows("tab_switch") => {
                    tab_transition::switch_direction(
                        strip_order,
                        order,
                        subtabs,
                        old,
                        next,
                    )
                    .and_then(|direction| {
                        tab_transition::Departure::capture(self, old, direction, interrupted_area.is_none())
                            .or_else(|| {
                                interrupted_area.map(|area| {
                                    tab_transition::Departure::arrival_only(old, area, direction)
                                })
                            })
                    })
                }
                _ => None,
            };
            // The tab on screen keeps drawing live while it leaves or fades.
            let closed_area = closed.as_ref().map(|closed| closed.area);
            if let Some(old) = self.tab {
                self.keep_transition_tab(old, closed);
            }
            self.remember_tab_pane();
            if self.arriving.as_ref().is_some_and(|arriving| !arriving.lands_in(tab)) {
                self.arriving = None;
            }
            if let Some(old) = self.tab {
                self.tab_views.insert(old, (self.framing, self.navigation));
            } else if let Some(key) = self.empty_slot
                && self.state.subtabs.as_ref().is_some_and(|layout| layout.address(key.0)
                    .is_some_and(|(family, _)| key.1 < layout.positions.len() && layout.families[family].get(key.1).copied().flatten().is_none()))
            {
                self.empty_views.insert(key, (self.framing, self.navigation));
            }
            if self.tab.is_some_and(|id| !self.state.tabs.contains_key(&id)) {
                self.tab_menu.open = false;
            }
            // The camera leaves the view painted for the departing tab.
            let glide_from = self.tab.filter(|_| tab.is_some())
                .and_then(|old| Some((self.painted_tab.filter(|(t, _)| *t == old)?.1, closed_area.or_else(|| Some(self.state.tabs.get(&old)?.area))?)));
            self.begin_glide(glide_from);
            self.painted_tab = None;
            self.painted_graph = Default::default();
            if next_index.is_some() {
                self.reveal_tab = tab;
            }
            self.cancel_strip_motion();
            self.fit_motion = None;
            // A dock slide moves only the workspace it began on: the next tab
            // shows its own view while the panels finish, without the old
            // tab's held image or its wait for layout_applied.
            dock_slide::leave_workspace(self.docks.slide.as_mut(), &mut self.docks.freeze);
            // Nor its tile map, until the next frame computes the new tab's,
            // or the terminal content it kept.
            self.tile_slide = None;
            self.held_panes = Default::default();
            self.framing = Default::default();
            self.previous_framing = Default::default();
            self.previous_navigation = Default::default();
            self.pan = None;
            self.navigation = Default::default();
            if let Some(&view) = empty.as_ref().and_then(|key| self.empty_views.get(key)) {
                (self.framing, self.navigation) = view;
            }
            // RemoteViewState.restore_tab: the tab returns to the view it was left in.
            let saved = tab.and_then(|id| Some((self.tab_views.get(&id).copied()?, self.state.layout.tabs.get(&id)?)));
            if let Some(((framing, navigation), layout)) = saved
                // A view fitted to a pane that has since closed starts over.
                && match framing {
                    framing::FrameMode::Pane(id) | framing::FrameMode::PaneOverview(id) => layout.window(&pane_id::address(id)).is_some(),
                    _ => true,
                }
            {
                self.framing = framing;
                self.navigation = navigation;
            }
            self.adaptive = Default::default();
            if !self.geometry.as_ref().is_some_and(|d| d.previewing_session(&self.workspace)) {
                self.cancel_geometry();
            }
            if let Err(e) = self.cancel_terminal_pointer()
                && !ServerError::pane_gone(&e)
            {
                self.messages.record(e.to_string());
            }
            self.link_menu = None;
            self.title_context = None;
            self.empty_context = None;
            self.messages.menu = None;
            self.prefix = false;
            self.editor = None;
            self.composition = Default::default();
            self.terminal_presses.switch_pane();
            self.graph.close();
            self.address = Default::default();
            self.find = Default::default();
            if let Err(e) = self.cancel_browser_menu_now(false)
                && !ServerError::pane_gone(&e)
            {
                self.messages.record(e.to_string());
            }
            self.browser_toolbar_menu = None;
            self.cancel_browser_presentation_focus();
        }
        self.tab = tab;
        self.empty_slot = empty;
        // A newer revision ends a drop only once it carries it; an unrelated
        // edit leaves the drop to its reply (or retry) instead of snapping back.
        if self.pending_drop.as_ref().is_some_and(|drop| Some(drop.tab) != tab
            || (self.state.revision != drop.revision && drop.landed(self.state.layout.tabs.get(&drop.tab))))
        {
            self.pending_drop = None;
        }
        // A pane arriving from another session keeps its landing place until
        // the topology that contains it.
        let landing = self.arriving.as_ref().is_some_and(|arriving| {
            arriving.landing(tab, tab.and_then(|id| self.state.layout.tabs.get(&id)))
        });
        if self.geometry.as_ref().is_none_or(|d| d.previewing_session(&self.workspace) && d.target.is_none())
            && self.pending_drop.is_none() && !landing
        {
            if self.drop_motion.as_ref().is_some_and(|motion| {
                !motion.matches(tab, tab.and_then(|id| self.state.layout.tabs.get(&id)))
            }) {
                self.drop_motion = None;
            }
            let arranged_area = tab.and_then(|id| self.tab_area(id).map(|area| (id, area)));
            self.pane_rects = arranged_area
                .and_then(|(id, area)| Some(self.state.layout.tabs.get_mut(&id)?.arrange(area)))
                .unwrap_or_default();
            self.main_size.arranged = arranged_area;
            // A hand resize keeps its preview through layout updates.
            self.keep_hand_resize(arranged_area);
            if let Some(motion) = &self.drop_motion {
                motion.advance(&mut self.pane_rects);
            }
            // WorkspaceView._refresh_layout wakes the floating-pane physics.
            self.settle.wake();
        }
        let layout = tab.and_then(|t| self.state.layout.tabs.get(&t));
        let ids: Vec<_> = layout
            .into_iter()
            .flat_map(|l| &l.windows)
            .filter(|w| w.shown)
            .filter_map(|w| pane_id::parse(&w.key))
            .filter(|id| !self.transferred_panes.contains(id))
            .filter(|id| !self.stream_background || *id < pane_id::CHROMIUM_BASE)
            .map(SessionId)
            .collect();
        let focusable = |id: u64| {
            !self.transferred_panes.contains(&id)
                && (ids.contains(&SessionId(id))
                    || (layout.is_some_and(|l| l.window(&pane_id::address(id)).is_some_and(|w| w.shown))
                        && self.metadata.contains_key(&id)
                        && self.stream_background && id >= pane_id::CHROMIUM_BASE))
        };
        self.pane = layout.and_then(|l| l.expanded_tile()).and_then(pane_id::parse)
            .filter(|&id| focusable(id) && self.pending_pane_focus.is_none() && self.pane_focus_ticket.is_none())
            .or_else(|| self.pane.filter(|&id| focusable(id)))
            .or_else(|| {
                let pane = *self.last_pane_by_tab.get(&tab?)?;
                focusable(pane).then_some(pane)
            })
            .or_else(|| {
                layout
                    .and_then(|l| pane_id::parse(&l.focused))
                    .filter(|&id| focusable(id))
            })
            .or_else(|| ids.first().map(|s| s.0));
        self.bar_input.retain_pane(self.pane);
        if let Some(origin) = close_origin {
            self.finish_pane_close(origin, &ids)?;
        }
        self.retain_navigation_focus(self.tab.zip(self.pane));
        let stream = self.transition_stream(&ids);
        if pane_subscription_due(
            self.workspace_topology_ready, &self.workspace, &self.subscribed,
            self.connection.client.subscribed(), &ids, &stream,
        ) {
            self.subscribe_panes(ids, stream, tab)?;
        }
        Ok(())
    }

    /// Streams `stream` (the shown panes `ids` of `tab`, then the panes of
    /// the tabs Push/Pull still draws) and forgets what the rest kept.
    fn subscribe_panes(&mut self, ids: Vec<SessionId>, stream: Vec<SessionId>, tab: Option<u64>) -> Result<()> {
        self.hold_carried_pane();
        // Without Push/Pull the outgoing mirror disappears before the next render.
        // Check its focus mode while we still have the live terminal.
        if self.reported_focus.is_some_and(|id| !stream.contains(&SessionId(id))) {
            self.report_terminal_focus(false);
        }
        self.connection.client.subscribe(&stream)?;
        self.subscribed = ids;
        self.forget_unstreamed(stream, tab);
        self.flush_terminal_assets()?;
        Ok(())
    }

    /// Forgets what was kept for panes neither in `stream` nor closed and still leaving.
    fn forget_unstreamed(&mut self, mut stream: Vec<SessionId>, tab: Option<u64>) {
        stream.extend(closed_panes(&self.transition_tabs).map(|(id, _)| SessionId(id)));
        self.video_viewports
            .retain(|id, _| stream.contains(&SessionId(*id)));
        self.pending_terminal_assets
            .retain(|id, _| stream.contains(&SessionId(*id)));
        self.osc_clipboard.retain_shown(|id| stream.contains(&SessionId(id)));
        self.graphics.retain(&stream);
        self.frame_views.retain(|pane| stream.contains(&SessionId(pane)));
        self.reflows.retain(|pane| stream.contains(&SessionId(pane)));
        self.pending_themes.retain(|id, _| stream.contains(&SessionId(*id)));
        self.published_themes
            .retain(|id, _| stream.contains(&SessionId(*id)));
        self.browser_motion
            .retain(|id, _| stream.contains(&SessionId(*id)));
        // Keep the last displayed grid until a newly subscribed pane gets its first scene.
        self.frames.retain(|id, frame| {
            let live = stream.contains(&SessionId(*id));
            if !live && self.metadata.contains_key(id) && tab.is_some() && !self.transferred_panes.contains(id) {
                self.tab_previews.insert(*id, frame.clone());
            }
            live
        });
        self.terminal_decorations
            .retain(|id, _| stream.contains(&SessionId(*id)));
        self.mirrors
            .retain(|id, _| stream.contains(&SessionId(*id)));
        self.video
            .retain(|id, _| stream.contains(&SessionId(*id)));
        self.png_decodes.retain(|id| stream.contains(&SessionId(id)));
        self.browser_parts.retain(|id, image| {
            let kept = stream.contains(&SessionId(*id));
            if !kept { self.retired_previews.push(image.clone()); }
            kept
        });
        self.browsers.retain(|id, image| {
            if stream.contains(&SessionId(*id)) {
                true
            } else {
                self.retired_previews.push(image.clone());
                false
            }
        });
    }

    /// The shown panes `ids`, then those of the tabs Push/Pull still draws
    /// (bounded by the server's subscription limit). Forgets the tabs that
    /// finished, were cut or closed.
    fn transition_stream(&mut self, ids: &[SessionId]) -> Vec<SessionId> {
        let live = tab_transition::live_tabs(self.departure.as_deref(), &self.retired_tabs);
        let tabs = &self.state.tabs;
        self.transition_tabs.retain(|tab, kept| live.contains(tab) && (kept.closed.is_some() || tabs.contains_key(tab)));
        streamed_panes(
            ids,
            self.transition_tabs.values().filter(|tab| tab.closed.is_none()).flat_map(|tab| &tab.panes),
            &self.transferred_panes,
            graffitty_protocol::MAX_SESSION_SUBSCRIPTIONS,
        )
    }

    /// Keeps `tab`, the tab on screen as a switch begins, for Push/Pull to
    /// draw live: its shown panes and where they are drawn. A `closed` tab
    /// brings what the server no longer describes.
    fn keep_transition_tab(&mut self, tab: u64, closed: Option<ClosedTab>) {
        let rects = self.pane_rects.iter()
            .map(|(key, &rect)| (key.clone(), self.displayed_pane_rect(key, rect, self.painted_area)))
            .collect();
        self.transition_tabs.insert(tab, Rc::new(TransitionTab { panes: self.subscribed.clone(), rects, closed }));
    }

    /// `id` is shown, or shown by a tab Push/Pull still draws.
    pub(crate) fn drawn_pane(&self, id: u64) -> bool {
        let id = SessionId(id);
        self.subscribed.contains(&id) || self.transition_tabs.values().any(|tab| tab.panes.contains(&id))
    }

    /// Stops streaming the panes of tabs Push/Pull no longer draws: its
    /// clock ended or was cut, a retired layer faded, or their tab closed.
    fn sync_transition_subscriptions(&mut self) -> Result<()> {
        let live = tab_transition::live_tabs(self.departure.as_deref(), &self.retired_tabs);
        if self.transition_tabs.iter().all(|(tab, kept)| live.contains(tab) && (kept.closed.is_some() || self.state.tabs.contains_key(tab))) {
            return Ok(());
        }
        let closed = closed_panes(&self.transition_tabs).count();
        let ids = self.subscribed.clone();
        let stream = self.transition_stream(&ids);
        if closed_panes(&self.transition_tabs).count() < closed {
            // The server streams the same panes as before, so nothing below
            // would drop the closed ones' last pictures.
            self.forget_unstreamed(stream.clone(), self.tab);
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            self.gpu.retain_existing(|id| self.metadata.contains_key(&id)
                || closed_panes(&self.transition_tabs).any(|(pane, _)| pane == id));
        }
        if pane_subscription_due(
            self.workspace_topology_ready, &self.workspace, &self.subscribed,
            self.connection.client.subscribed(), &ids, &stream,
        ) {
            self.subscribe_panes(ids, stream, self.tab)?;
        }
        Ok(())
    }

    fn send_workspace_request(&mut self, value: Value) -> Result<u64> {
        let cancel_restore = value["if_empty"] != true;
        self.send_workspace_request_with_restore(value, cancel_restore)
    }

    fn send_workspace_request_with_restore(&mut self, value: Value, cancel_restore: bool) -> Result<u64> {
        let selecting = matches!(value["type"].as_str(), Some("session_switch" | "session_new"));
        if selecting && let Err(e) = self.cancel_browser_menu_now(true)
            && !ServerError::pane_gone(&e)
        {
            self.messages.record(e.to_string());
        }
        let ticket = self.connection.client.request_async(value)?;
        if selecting {
            self.supersede_session_selection(cancel_restore);
        }
        self.workspace_requests.insert(ticket);
        Ok(ticket)
    }

    fn tab_pane_ids(&self, tab: u64) -> Vec<u64> {
        let mut ids = std::collections::BTreeSet::new();
        if let Some(layout) = self.state.layout.tabs.get(&tab) {
            ids.extend(layout.windows.iter().filter_map(|w| pane_id::parse(&w.key)));
        }
        for (&id, meta) in &self.metadata {
            if meta["tab"].as_u64() == Some(tab) {
                ids.insert(id);
            }
        }
        ids.into_iter().collect()
    }

    fn submit_tab_transfer(&mut self, source_tab: Option<u64>, request: Value) -> Result<(u64, Vec<u64>)> {
        let selection = (self.tab, self.pane);
        let released = match source_tab {
            Some(tab) => self.release_transferred_tab(tab)?,
            None => Vec::new(),
        };
        match self.connection.client.request_async(request) {
            Ok(ticket) => Ok((ticket, released)),
            Err(error) => {
                self.undo_transfer_release(&released, selection)?;
                Err(error)
            }
        }
    }

    /// Restore the selection synchronously if subscribing to the fallback fails.
    pub(crate) fn release_transferred_tab(&mut self, tab: u64) -> Result<Vec<u64>> {
        let panes = self.tab_pane_ids(tab);
        let selected = self.tab;
        let focus = self.pane;
        self.cancel_browser_menu_for_panes(&panes);
        self.transferred_panes.extend(panes.iter().copied());
        let release = if selected == Some(tab) {
            let fallback = self.visible_tabs().iter().copied().find(|&id| id != tab);
            self.select(fallback)
        } else {
            Ok(())
        };
        if let Err(error) = release.and_then(|()| self.release_transferred_panes(&panes)) {
            let _ = self.undo_transfer_release(&panes, (selected, focus));
            return Err(error);
        }
        Ok(panes)
    }

    pub(crate) fn release_transferred_panes(&mut self, panes: &[u64]) -> Result<()> {
        if panes.is_empty() {
            return Ok(());
        }
        self.cancel_browser_menu_for_panes(panes);
        self.transferred_panes.extend(panes.iter().copied());
        for &id in panes {
            self.pending_themes.remove(&id);
            self.published_themes.remove(&id);
            self.pending_terminal_assets.remove(&id);
            self.browser_pages.remove(&id);
            self.browser_resolution.remove(&id);
            self.browser_scale.remove(&id);
            self.browser_input.drop_pane(id);
            self.touch.cancel_content(id);
            self.browser_motion.remove(&id);
            self.connection.client.drop_ime_input(SessionId(id));
            self.upload_input.drop_pane(id);
            self.tab_previews.remove(&id);
        }
        if self.pending_pane_focus.is_some_and(|(_, id)| panes.contains(&id)) {
            self.pending_pane_focus = None;
        }
        if self.pane_focus_ticket.is_some_and(|(_, _, id)| panes.contains(&id)) {
            let focus = self.pane_focus_ticket.take();
            cancel_layout_requests(&mut self.requests, focus, BTreeMap::new(), |ticket| {
                self.connection.client.cancel_request(ticket);
            });
        }
        if self.focus_request.is_some_and(|(_, _, id)| panes.contains(&id)) {
            self.focus_request = None;
            self.focus_queue.clear();
        }
        if self.chromium_focus_request.is_some_and(|(_, _, id)| panes.contains(&id)) {
            self.chromium_focus_request = None;
        }
        if self.pane.is_some_and(|id| panes.contains(&id)) {
            self.pane = None;
        }
        let still_subscribed = self
            .subscribed
            .iter()
            .chain(self.connection.client.subscribed().iter())
            .any(|SessionId(id)| panes.contains(id));
        if still_subscribed {
            self.select(self.tab)?;
        }
        Ok(())
    }

    /// Only the initiating callback may restore its old selection. Once a
    /// request is in flight, a later selection belongs to the user.
    fn undo_transfer_release(
        &mut self, panes: &[u64], selection: (Option<u64>, Option<u64>),
    ) -> Result<()> {
        if panes.is_empty() {
            return Ok(());
        }
        for id in panes {
            self.transferred_panes.remove(id);
        }
        self.pane = selection.1;
        self.select(selection.0)
    }

    pub(crate) fn restore_transferred_panes(&mut self, panes: &[u64]) -> Result<()> {
        self.undo_transfer_release(panes, (self.tab.or(self.state.active), self.pane))
    }

    fn apply_spawn_defaults(&self, value: &mut Value) {
        rename::apply_local_spawn_defaults(
            &rename::local_session_defaults(),
            self.connection.client.is_remote(),
            value,
        );
    }

    #[track_caller]
    fn request(&mut self, mut value: Value) -> Result<()> {
        if value["type"] == "session_new" && self.workspace.is_empty()
            && self.first_session() == servers::FirstSession::Creating
        {
            return Ok(());
        }
        if value["type"] == "create" && matches!(value["kind"].as_str(), Some("tab" | "pane"))
            && self.creation_waits_for_resize()
        {
            self.main_size.pending_creates.push(value);
            return Ok(());
        }
        self.apply_spawn_defaults(&mut value);
        let notice = match value["method"].as_str() {
            Some("window.set_title" | "chromium.set_title") => Some("Rename Pane"),
            Some("tab.set_title") => Some("Rename Tab…"),
            _ => None,
        };
        let ticket = if matches!(value["type"].as_str(), Some("session_switch" | "session_new")) {
            let ticket = self.send_workspace_request(value.clone())?;
            self.expect_session_reply(ticket, &value);
            ticket
        } else {
            let creates = value["type"] == "create";
            let slot = self.monitor.as_ref().map(|member| member.slot)
                .filter(|&slot| creates && slot > 0 && value["kind"] == "tab");
            let ticket = self.connection.client.request_async(value)?;
            if creates {
                self.creations.push(Creation { ticket, superseded: false, stage: CreationStage::Create(slot) });
            }
            ticket
        };
        self.requests.push((ticket, notice));
        Ok(())
    }

    fn key(
        &mut self,
        k: &Keystroke,
        action: input::KeyAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if action == input::KeyAction::Press {
            self.cancel_history_click();
        }
        if k.key == gpui::MOBILE_BACK_KEY {
            return self.back_key(action, window, cx);
        }
        if key_release::ime_owns_key(&mut self.ime_held, &k.key, action) {
            return Ok(());
        }
        if action == input::KeyAction::Press {
            self.held.remove(&k.key);
            self.key_bindings.release(&k.key);
        } else if action == input::KeyAction::Release {
            let navigation = self.navigation_held.remove(&k.key);
            let key_binding = self.key_bindings.release(&k.key);
            if self.held.remove(&k.key) || navigation || key_binding {
                cx.stop_propagation();
                return Ok(());
            }
        }
        if self.close_dialog_key(k, action, cx)? {
            cx.stop_propagation();
            return Ok(());
        }
        if self.dictation.key_form_open() {
            if palette::modal_handles_key(&self.held, &k.key, action) {
                let result = self.dictation_key(k, action, cx);
                let still_open = self.dictation.key_form_open();
                if palette::track_palette_close_key(&mut self.held, &k.key, still_open) {
                    Self::request_redraw(window);
                }
                result?;
            }
            cx.stop_propagation();
            return Ok(());
        }
        // Commit pending preedit before Ctrl/Cmd chords; navigation keys and
        // Escape remain with the OS IME until it commits or cancels.
        if action != input::KeyAction::Release && (k.modifiers.control || k.modifiers.platform) {
            self.commit_active_preedit(window, cx);
        }
        if action == input::KeyAction::Press && k.key == "escape" && self.cancel_navigation_drag() {
            self.held.insert(k.key.clone());
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        if action == input::KeyAction::Press && k.key == "escape" && self.cancel_dock_move(cx) {
            self.held.insert(k.key.clone());
            cx.stop_propagation();
            return Ok(());
        }
        if self.checkpoint_embedded() {
            if action != input::KeyAction::Release {
                self.checkpoint_key(k, action == input::KeyAction::Repeat, window, cx);
                let still_open = self.checkpoint_embedded();
                palette::track_palette_close_key(&mut self.held, &k.key, still_open);
            }
            cx.stop_propagation();
            return Ok(());
        }
        if self.graph.wire_menu.is_some() || self.graph.reroute_menu.is_some() || self.graph.port_choice.is_some() {
            if context_menu::popup_key(self, &k.key, action == input::KeyAction::Press, action != input::KeyAction::Release, window, cx) {
                cx.stop_propagation();
                return Ok(());
            }
            if action == input::KeyAction::Press && k.key == "escape" {
                self.graph.wire_menu = None;
                self.graph.reroute_menu = None;
                self.graph.port_choice = None;
                self.held.insert(k.key.clone());
                cx.notify();
            }
            cx.stop_propagation();
            return Ok(());
        }
        if action == input::KeyAction::Press && k.key == "escape" && self.dragging_tab.is_some() && cx.has_active_drag() {
            self.held.insert(k.key.clone());
            self.cancel_tab_drag(window, cx);
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        if self.geometry.is_some() && action == input::KeyAction::Press && k.key == "escape" {
            self.held.insert(k.key.clone());
            mod_panel::set_sessions_drop_hint(None, cx);
            tab_preview::hide(cx);
            pane_drag::window_drop::clear(cx);
            self.escape_geometry()?;
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        // TouchMenu takes every key while the `⋯` menu is open.
        if self.touch.menu.is_some() {
            self.main_menu_key(k, action, window, cx);
            cx.stop_propagation();
            return Ok(());
        }
        if self.title_context.is_some() || self.link_menu.is_some() {
            if action == input::KeyAction::Press && k.key == "escape" {
                self.title_context = None;
                self.link_menu = None;
                self.held.insert(k.key.clone());
                cx.notify();
            } else if context_menu::popup_nav_allows(&k.key, action == input::KeyAction::Press, action != input::KeyAction::Release) {
                // TouchMenu._key: arrows, Enter and Right.
                let id = if self.link_menu.is_some() { "link-menu" } else { "title-context-menu" };
                if let context_menu::NavKey::Activate(activate) = context_menu::navigate(self, id, &k.key) {
                    context_menu::record_popup_activate_key(&k.key, &mut self.held);
                    activate(self, window, cx);
                }
                cx.notify();
            }
            cx.stop_propagation();
            return Ok(());
        }
        // TouchMenu._key in every other open popup.
        if context_menu::popup_key(self, &k.key, action == input::KeyAction::Press, action != input::KeyAction::Release, window, cx) {
            cx.stop_propagation();
            return Ok(());
        }
        if self.editor.is_some() {
            if palette::modal_handles_key(&self.held, &k.key, action) {
                let result = self.editor_key(k, action, window, cx);
                let still_open = self.editor.is_some();
                if palette::track_palette_close_key(&mut self.held, &k.key, still_open) {
                    Self::request_redraw(window);
                }
                result?;
            }
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        if action == input::KeyAction::Press && self.composition.text.is_empty()
            && !self.palette.open && !self.tab_menu.open && !self.graph.open
            && self.osc_clipboard.consent.is_none() && !self.history_open()
            && self.recording_key(k, cx)?
        {
            return Ok(());
        }
        // Dictation._unhandled_key_input: the focused transcript, or the key
        // dialog, takes every key.
        if self.dictation.owns_keyboard() {
            if palette::modal_handles_key(&self.held, &k.key, action) {
                let result = self.dictation_key(k, action, cx);
                let still_open = self.dictation.owns_keyboard();
                if palette::track_palette_close_key(&mut self.held, &k.key, still_open) {
                    Self::request_redraw(window);
                }
                result?;
            }
            cx.stop_propagation();
            return Ok(());
        }
        if self.menu_key(k, action, cx)? {
            cx.stop_propagation();
            return Ok(());
        }
        if self.osc_clipboard.consent.is_some() {
            if action == input::KeyAction::Press {
                self.clipboard_consent_key(&k.key, cx);
                palette::track_palette_close_key(&mut self.held, &k.key, self.osc_clipboard.consent.is_some());
            }
            cx.stop_propagation();
            return Ok(());
        }
        if self.empty_session.is_failed() {
            if action == input::KeyAction::Press {
                self.held.insert(k.key.clone());
                match k.key.as_str() {
                    "escape" => self.cancel_empty_session(cx),
                    "enter" if k.modifiers == gpui::Modifiers::default() => self.retry_empty_session(cx),
                    _ => {}
                }
            }
            cx.stop_propagation();
            return Ok(());
        }
        if self.mod_overlay_key(k, action, cx) {
            if action == input::KeyAction::Press && k.key == "escape" {
                // Keep the dismissal key with the overlay after it disappears.
                self.held.insert(k.key.clone());
            }
            cx.stop_propagation();
            return Ok(());
        }
        if self.history_open() && !self.queue_windowed() {
            if palette::modal_handles_key(&self.held, &k.key, action) {
                let result = self.history_key(k, action, cx);
                let still_open = self.history_open();
                if palette::track_palette_close_key(&mut self.held, &k.key, still_open) {
                    Self::request_redraw(window);
                }
                result?;
                cx.notify();
            }
            cx.stop_propagation();
            return Ok(());
        }
        // The graph undo takes the platform shortcut before the panes.
        if self.graph_undo_key(k, action)? {
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        // The workspace graph is always editable: Escape cancels a wire or
        // reroute drag. Other keys, Delete included, belong to the focused
        // pane; reroutes are removed from their right-click menu.
        if action == input::KeyAction::Press && (self.graph.drag.is_some() || self.graph.cut.is_some()) && k.key == "escape" {
            self.graph.drag = None;
            self.graph.cut = None;
            self.held.insert(k.key.clone());
            cx.notify();
            cx.stop_propagation();
            return Ok(());
        }
        if self.graph.open {
            if k.key == "escape" && action == input::KeyAction::Press {
                self.graph.close();
                self.held.insert(k.key.clone());
                cx.notify();
            }
            cx.stop_propagation();
            return Ok(());
        }
        if self.tab_menu.open {
            let handles = palette::modal_handles_key(&self.held, &k.key, action);
            if handles && self.tab_search_defers_to_input_method(k, window) {
                return Ok(());
            }
            if handles {
                self.tab_menu_key(k, action, cx)?;
                if !self.tab_menu.open {
                    self.held.insert(k.key.clone());
                    Self::request_redraw(window);
                }
            }
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        if self.palette.open {
            if palette::modal_handles_key(&self.held, &k.key, action) {
                let result = self.palette_key(k, action, cx);
                if palette::track_palette_close_key(&mut self.held, &k.key, self.palette.open) {
                    Self::request_redraw(window);
                }
                result?;
            }
            cx.stop_propagation();
            cx.notify();
            return Ok(());
        }
        self.touch.sync_pane(self.pane);
        let touched = self.touch.stroke(k, action);
        if touched.is_some() {
            cx.notify();
        }
        let (ime_char, commit_touch_preedit) = touch::touch_key_ime(k, touched.as_ref(), action);
        let k = touched.as_ref().unwrap_or(k);
        let m = k.modifiers;
        let terminal_option_as_alt = cfg!(target_os = "macos")
            && self.pane.is_some_and(|id| id < pane_id::CHROMIUM_BASE && self.mirrors.contains_key(&id));
        if commits_preedit_before_chord(action, m, terminal_option_as_alt) || commit_touch_preedit {
            self.commit_active_preedit(window, cx);
        }
        self.key_zoom = (action != input::KeyAction::Release).then(|| self.zoom_target(window, cx)).flatten();
        let handled = self.shortcut(k, action, cx);
        self.key_zoom = None;
        if handled? {
            if action != input::KeyAction::Release && !window.is_window_active() {
                Self::request_redraw(window);
            }
            cx.stop_propagation();
            return Ok(());
        }
        let Some(id) = self.pane else { return Ok(()) };
        if action == input::KeyAction::Press {
            self.cursor_epoch = std::time::Instant::now();
            self.text_epoch = self.cursor_epoch;
        }
        if id >= pane_id::CHROMIUM_BASE {
            // Let the native input method own printable presses while an IME is
            // active or composing (matching the terminal IME path below), so
            // AppKit/OS IME routes committed text through EntityInputHandler
            // (`browser_insert_text`).
            let printable = ime_char
                .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control));
            if action != input::KeyAction::Release
                && !m.control
                && !m.platform
                && (browser_option_defers_to_ime(ime_char, m, m.alt && option_dead_key())
                    || (!m.alt
                        && (!self.composition.text.is_empty()
                            || (printable && (input_method_active(window) || !k.key.is_ascii()
                                || ime_char.is_some_and(|text| !text.is_ascii()))))))
            {
                self.ime_held.insert(k.key.clone());
                self.touch.clear_held(&k.key);
                return Ok(());
            }
            cx.stop_propagation();
            if self.handle_browser_presentation_escape(id, k, action, cx)? {
                return Ok(());
            }
            return self.browser_page_key(id, k, action, cx);
        }
        let option_as_alt = m.alt && self.composition.text.is_empty();
        if !self.mirrors.contains_key(&id) {
            return Ok(());
        }
        let shifted_alt;
        let name = match k.key.as_str() {
            "enter" => "Enter",
            "tab" => "Tab",
            "escape" => "Escape",
            "backspace" => "Backspace",
            "delete" => "Delete",
            "space" => "Space",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            "left" => "ArrowLeft",
            "right" => "ArrowRight",
            "home" => "Home",
            "end" => "End",
            "pageup" => "PageUp",
            "pagedown" => "PageDown",
            "insert" => "Insert",
            _ if k.key.starts_with('f') && k.key[1..].parse::<u8>().is_ok() => {
                &k.key.to_ascii_uppercase()
            }
            _ if cfg!(target_os = "macos")
                && option_as_alt
                && k.key.len() == 1
                && k.key.is_ascii() =>
            {
                if m.shift && k.key.as_bytes()[0].is_ascii_lowercase() {
                    shifted_alt = k.key.to_ascii_uppercase();
                    shifted_alt.as_str()
                } else {
                    k.key.as_str()
                }
            }
            _ => k.key_char.as_deref().unwrap_or(&k.key),
        };
        if self.mirrors.get(&id).is_some_and(|m| m.tools.active() || m.tools.holds(name)) {
            let tool_mode = self.mirrors[&id].tools.mode();
            let modal_chord = commands::key_binding_chord(&commands::key_chord(k));
            let modal_bound = tool_mode
                .is_some_and(|mode| self.key_bindings.modal_intercepts(mode, &modal_chord));
            if action != input::KeyAction::Release
                && !modal_bound
                && ime::tool_defers_to_ime(
                    tool_mode,
                    &k.key,
                    ime_char,
                    m.control,
                    m.platform,
                    option_as_alt,
                    !self.composition.text.is_empty(),
                    input_method_active(window),
                )
            {
                self.ime_held.insert(k.key.clone());
                self.touch.clear_held(&k.key);
                return Ok(());
            }
            if action != input::KeyAction::Release && !self.composition.text.is_empty() {
                if tool_mode == Some("search") && k.key == "enter" {
                    let pending = std::mem::take(&mut self.composition).text;
                    self.commit_terminal_tool_text(id, &pending, cx)?;
                    #[cfg(target_os = "macos")]
                    ime::discard_macos_marked_text(cx);
                } else {
                    self.cancel_editor_preedit(cx);
                }
            }
            let Some(mirror) = self.mirrors.get_mut(&id) else {
                return Ok(());
            };
            let mut key = json!({"key":name,"action":if action==input::KeyAction::Release{"key_release"}else{"key_press"},
                "shift":m.shift,"ctrl":m.control,"alt":m.alt,"meta":m.platform});
            if action != input::KeyAction::Release
                && let Some(mode) = tool_mode
                && let Some(modal_action) = self.key_bindings.modal_action(mode, &modal_chord)
            {
                key["modal_action"] = json!(modal_action);
            }
            let (consumed, effect) = mirror.with_tool_viewport(|tools, vt| tools.key(vt, &key))?;
            if consumed {
                cx.stop_propagation();
                let reset = mirror.catch_up()?;
                let left_search = tool_mode == Some("search") && mirror.tools.mode() != Some("search");
                if reset {
                    self.apply_mirror_theme(id)?;
                }
                self.tool_effect(effect, cx)?;
                if left_search && !self.composition.text.is_empty() {
                    self.cancel_editor_preedit(cx);
                }
                self.refresh(id)?;
                cx.notify();
                return Ok(());
            }
        }
        let Some(mirror) = self.mirrors.get_mut(&id) else {
            return Ok(());
        };
        // The native input method owns printable presses, unless Option-as-Alt
        // sends terminal Alt directly without an active composition. Kitty key
        // reports still need their physical key identity when the terminal
        // requests it, except while an input method composes or for non-ASCII
        // committed text (e.g. Android Hangul syllables):, those must reach
        // replace_text_in_range as UTF-8 instead of Kitty CSI-u encoding.
        // Candidate selection and editing keys can have no character at all. The
        // OS still needs the physical event while it owns marked text.
        if action != input::KeyAction::Release
            && (key_release::TerminalKey {
                key: &k.key,
                key_char: ime_char,
                control: m.control,
                platform: m.platform,
                option_as_alt,
                composing: !self.composition.text.is_empty(),
                kitty: mirror.vt.kitty_keyboard_flags()?.bits() != 0,
                ime_active: input_method_active(window),
            })
            .defers_to_ime()
        {
            self.ime_held.insert(k.key.clone());
            self.touch.clear_held(&k.key);
            return Ok(());
        }
        // A platform IME (Linux XIM or Wayland, Android) can take a press before
        // `key` runs and still deliver its release. Only a press a pane accepted
        // gets a release, on that pane, so no orphan Kitty release leaks.
        let queued = self.navigation_inputs.back()
            .is_some_and(|pending| pending.target == self.tab.map(|tab| (tab, id)));
        let route = self.terminal_presses.route(&k.key, action, id, queued);
        if route == key_release::Route::Drop {
            return Ok(());
        }
        // Only the receiving terminal decides whether releases have bytes.
        if route == key_release::Route::Queue
            && let Some(pending) = self.navigation_inputs.back_mut()
        {
            cx.stop_propagation();
            pending.following.push(FollowingInput::Key(k.clone(), name.to_owned(), action));
            return Ok(());
        }
        if let Ok(bytes) = input::encode_action(
            &mirror.vt, name, m.control, m.alt, m.shift, m.platform, action,
        ) && !bytes.is_empty()
        {
            cx.stop_propagation();
            if !can_target_pane(
                workspace_media_ready(
                    self.messages.server_lost(),
                    self.workspace_topology_ready,
                    &self.workspace,
                    !self.workspace_requests.is_empty(),
                ),
                self.metadata.contains_key(&id),
                self.transferred_panes.contains(&id),
            ) {
                return Ok(());
            }
            self.upload_input.input(&mut self.connection.client, id, &bytes)?;
            if action == input::KeyAction::Press {
                self.terminal_presses.press(&k.key, id);
            }
            self.after_terminal_key(id, k, name, action, cx)?;
        }
        Ok(())
    }

    fn after_terminal_key(
        &mut self, id: u64, k: &Keystroke, name: &str,
        action: input::KeyAction, cx: &mut Context<Self>,
    ) -> Result<()> {
        let cell = self.cell(id);
        let Some(mirror) = self.mirrors.get_mut(&id) else { return Ok(()) };
        let mut needs_refresh = false;
        if action != input::KeyAction::Release {
            if !mirror.tools.frozen() && mirror.vt.selection().ok().flatten().is_some() {
                let _ = mirror.vt.set_selection(None);
                needs_refresh = true;
            }
            self.adaptive.typed(id);
            self.settle.typed(self.tab, id);
            self.decorations
                .pulse(id, self.frames.get(&id), cell, &self.settings.settings, match name {
                    "Backspace" => Some('\x08'), "Delete" => Some('\x7f'),
                    _ => k.key_char.as_deref().and_then(|s| s.chars().next()),
                }, Some(mirror));
            if self.decorations.gate.allows("pane_zoom") { self.typing_pane.pulse(self.tab, id, &self.settings.settings); }
            cx.notify();
        }
        if mirror.scroll != 0. {
            mirror.scroll = 0.;
            needs_refresh = true;
        }
        if needs_refresh {
            self.refresh(id)?;
            cx.notify();
        }
        if action != input::KeyAction::Release {
            self.return_to_main_for_typing();
        }
        Ok(())
    }

    /// Terminal.draw's preedit: the terminal's font on its cell grid (one
    /// cell, or two for a wide character), cut at the right edge, over blank
    /// cells that hide the cursor, with ghostty's dotted rule under the part
    /// being composed.
    #[allow(clippy::too_many_arguments)]
    fn preedit(
        &self,
        origin: Point<Pixels>,
        room: u16,
        frame: &Frame,
        cell: [f32; 2],
        baseline: Option<f32>,
        scale: f32,
        window: &Window,
    ) -> Div {
        use graffitty_terminal_core::sprite;

        struct PreeditSpriteCanvas<'a> {
            window: &'a mut Window,
            sf: f32,
            cx: &'a App,
        }
        impl PreeditSpriteCanvas<'_> {
            fn point(&self, (x, y): (f32, f32)) -> Point<Pixels> {
                point(px(x / self.sf), px(y / self.sf))
            }
            fn shape(&mut self, points: &[(f32, f32)], stroke: Option<f32>, c: sprite::Color) {
                let Some(&first) = points.first() else { return };
                let pad = stroke.map_or(1., |w| w / 2. + 1.);
                let (mut min, mut max) = (first, first);
                for &(x, y) in points {
                    min = (min.0.min(x), min.1.min(y));
                    max = (max.0.max(x), max.1.max(y));
                }
                let origin = ((min.0 - pad).floor(), (min.1 - pad).floor());
                let extent = ((max.0 + pad).ceil() - origin.0, (max.1 + pad).ceil() - origin.1);
                let mut svg = format!(
                    "<svg xmlns='http://www.w3.org/2000/svg' width='{0}' height='{1}' viewBox='0 0 {0} {1}'><poly",
                    extent.0, extent.1
                );
                svg.push_str(if stroke.is_some() { "line points='" } else { "gon points='" });
                for &(x, y) in points {
                    svg.push_str(&format!("{:.2},{:.2} ", x - origin.0, y - origin.1));
                }
                match stroke {
                    Some(width) => svg.push_str(&format!("' fill='none' stroke='white' stroke-width='{width:.2}'/></svg>")),
                    None => svg.push_str("' fill='white'/></svg>"),
                }
                let bounds = Bounds::new(self.point(origin), size(px(extent.0 / self.sf), px(extent.1 / self.sf)));
                let color: Hsla = Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into();
                let _ = self.window.paint_svg(bounds, svg.into(), None, TransformationMatrix::unit(), color, self.cx);
            }
        }
        impl sprite::Canvas for PreeditSpriteCanvas<'_> {
            fn rect(&mut self, [x, y, w, h]: [f32; 4], c: sprite::Color) {
                let bounds = Bounds::new(self.point((x, y)), size(px(w / self.sf), px(h / self.sf)));
                self.window.paint_quad(fill(bounds, Rgba { r: c.r, g: c.g, b: c.b, a: c.a }));
            }
            fn polygon(&mut self, points: &[(f32, f32)], c: sprite::Color) {
                self.shape(points, None, c);
            }
            fn stroke(&mut self, points: &[(f32, f32)], c: sprite::Color, width: f32) {
                self.shape(points, Some(width), c);
            }
        }

        let (drawn, rule) = self.composition.cells(room);
        let font_px = px(frame.font_size as f32 * scale);
        let text = window.text_system();
        let primary_id = text.resolve_font(&self.fonts.primary());
        let (ascent, descent) = (f32::from(text.ascent(primary_id, font_px)), f32::from(text.descent(primary_id, font_px)).abs());
        let centered = (cell[1] - ascent - descent) / 2. + ascent;
        let baseline_px = baseline.unwrap_or(centered);
        let thick = f32::from(text.underline_thickness(primary_id, font_px)).round().max(1.);
        let under = (baseline_px - f32::from(text.underline_position(primary_id, font_px))).round().min(cell[1] - thick);
        let fg = terminal::color(&frame.foreground);
        let bg = terminal::color(&frame.background);
        let fonts = self.fonts.clone();
        let outline = terminal::Look::new(self.settings.settings.terminal.as_ref()).0.outline;
        let total_cols = drawn.last().map_or(0, |(_, at, width)| at + width);
        let total_w = total_cols as f32 * cell[0];

        div()
            .absolute()
            .left(origin.x)
            .top(origin.y)
            .w(px(total_w))
            .h(px(cell[1]))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        let [cw, ch] = cell;
                        let sf = window.scale_factor();
                        let snap = |v: f32| (v * sf).round();
                        for &(ch_val, at, width) in &drawn {
                            let x = bounds.left() + px(at as f32 * cw);
                            let y = bounds.top();
                            let w_px = px(width as f32 * cw);
                            window.paint_quad(fill(Bounds::new(point(x, y), size(w_px, px(ch))), bg));
                            let cp = u32::from(ch_val);
                            if sprite::covers(cp) {
                                let left = snap(f32::from(x));
                                let top = snap(f32::from(y));
                                let sprite_cell = sprite::Cell {
                                    x: left,
                                    y: top,
                                    w: snap(f32::from(x) + width as f32 * cw) - left,
                                    h: snap(f32::from(y) + ch) - top,
                                };
                                let s_thick = (thick * sf).round().max(1.);
                                let color = sprite::Color { r: fg.r, g: fg.g, b: fg.b, a: fg.a };
                                sprite::draw(&mut PreeditSpriteCanvas { window, sf, cx }, sprite_cell, color, s_thick, cp);
                                continue;
                            }
                            let glyph = ch_val.to_string();
                            let face = fonts.face(&glyph, width > 1, false, false);
                            let run = TextRun {
                                len: glyph.len(),
                                font: face,
                                color: fg.into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            let halo = outline.map(|(outline_w, outline_color)| {
                                let mut halo_run = run.clone();
                                halo_run.color = outline_color.into();
                                (
                                    window.text_system().shape_line(glyph.clone().into(), font_px, &[halo_run], Some(px(cw))),
                                    outline_w,
                                )
                            });
                            let line = window.text_system().shape_line(glyph.into(), font_px, &[run], Some(px(cw)));
                            let line_centered = (px(ch) - line.ascent - line.descent) / 2. + line.ascent;
                            let top = baseline.map_or(y, |b| y + px(b) - line_centered);
                            if let Some((halo_line, outline_w)) = &halo {
                                let rings = outline_w.ceil().max(1.) as usize;
                                for ring in 1..=rings {
                                    let r = *outline_w * ring as f32 / rings as f32;
                                    let d = r * std::f32::consts::FRAC_1_SQRT_2;
                                    for (dx, dy) in [(r, 0.), (-r, 0.), (0., r), (0., -r), (d, d), (d, -d), (-d, d), (-d, -d)] {
                                        let _ = halo_line.paint(
                                            point(x + px(dx * scale), top + px(dy * scale)),
                                            px(ch),
                                            gpui::TextAlign::Left,
                                            None,
                                            window,
                                            cx,
                                        );
                                    }
                                }
                            }
                            let _ = line.paint(point(x, top), px(ch), gpui::TextAlign::Left, None, window, cx);
                        }
                        if let Some((lo, hi)) = rule {
                            for (dx, w) in ime::dots((hi - lo) as f32 * cw, thick) {
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.left() + px(lo as f32 * cw + dx), bounds.top() + px(under)),
                                        size(px(w), px(thick)),
                                    ),
                                    fg,
                                ));
                            }
                        }
                    },
                )
                .size_full(),
            )
    }

    #[track_caller]
    fn result(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        if let Err(e) = result
            && !ServerError::pane_gone(&e)
        {
            if messages::is_disconnect(&e) {
                self.lose_server(e, cx);
            } else {
                self.messages.record(e.to_string());
            }
            cx.notify();
        }
    }
}

/// Graffitty leaves the Chromium page this far inside its pane on each
/// side (one device pixel on a 2x display, measured), so the pane edge
/// shows as a thin dark line beside the page.
const PAGE_INSET: f32 = 0.5;

impl Desktop {
    /// No menu, dialog or other field takes the typing instead.
    fn terminal_takes_text(&self) -> bool {
        !self.graph.open && !self.palette.open && !self.tab_menu.open
            && self.pending_close.is_none() && self.editor.is_none()
    }

    /// Sends typed and composed text to the focused terminal.
    fn terminal_input(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (focus, entity) = (self.focus.clone(), cx.entity());
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let input = ElementInputHandler::new(bounds, entity).kind(gpui::TextInputKind::Terminal);
                window.handle_input(&focus, input, cx)
            },
        )
        .absolute()
        .size_full()
    }

    /// This window's tab bar height: none while a landscape keyboard leaves
    /// too little room (AndroidKeyboardInsets.update_inset's compact chrome).
    /// The window height the workspace doesn't get: the tab bar above, and
    /// the key strip below while it shows (AndroidKeyboardInsets: the layout
    /// ends at `-inset - TouchKeyBar.HEIGHT`).
    pub(crate) fn chrome_height(&self) -> f32 {
        self.tab_bar_height() + self.key_strip_reserve()
    }

    pub(crate) fn tab_bar_height(&self) -> f32 {
        if self.touch.compact {
            0.
        } else if cfg!(windows) {
            40.
        } else {
            42.
        }
    }
}

fn in_tab_bar(window: &Window, height: f32) -> bool {
    Bounds::new(Point::default(), size(window.viewport_size().width, px(height)))
        .contains(&window.mouse_position())
}

/// Whether a `session_switched` or `session_closed` event is a drag's own
/// Sessions preview switch to `workspace`, which carries the drag into that
/// session. Takes that switch from `drag_switches`; a close forgets them all.
fn take_drag_switch(drag_switches: &mut Vec<(u64, String)>, closed: bool, workspace: Option<&str>) -> bool {
    if closed {
        drag_switches.clear();
        return false;
    }
    let Some(i) = drag_switches.iter().position(|(_, ws)| Some(ws.as_str()) == workspace) else {
        return false;
    };
    drag_switches.remove(i);
    true
}

/// Whether a session change ends the tab drag in progress. Only the drag's
/// own preview switch carries it; a close, any other switch or a lost
/// connection ends it (`Desktop::reset_session_tab_strip_for`).
fn session_change_ends_tab_drag(dragging: bool, preview_switch: bool) -> bool {
    dragging && !preview_switch
}

/// A whole-tab `session_transfer` sent from the session this window shows.
/// When its last tab leaves, the server removes that session and sends the
/// transfer's reply, then `session_closed`, in that order; the drop task takes
/// its reply on its own timer, so either can be handled first. The close then
/// sends no fallback switch of its own: the drop shows the destination, and
/// only a failed or cancelled transfer falls back.
#[derive(Clone, Debug, PartialEq)]
enum TransferClose {
    /// Sent from `origin`; neither its reply nor a close handled yet.
    Pending { origin: String, ticket: u64 },
    /// The reply emptied `origin` and the drop switched to the destination.
    Landed { origin: String },
    /// `origin` closed first: its `fallback` waits for the reply.
    Closed { origin: String, ticket: u64, fallback: Option<String> },
}

impl TransferClose {
    /// Invalidate landing rights as events arrive, before the drop task
    /// polls its reply. Only a matching close can belong to that drop.
    fn session_event(state: &mut Option<Self>, preview: &mut Option<u64>, switched: bool, workspace: Option<&str>) -> bool {
        *preview = None;
        if switched {
            *state = None;
            return false;
        }
        Self::closes(state.as_ref(), workspace)
    }

    /// Whether a `session_closed` for `closed` is the transfer's own.
    fn closes(state: Option<&Self>, closed: Option<&str>) -> bool {
        matches!(state, Some(Self::Pending { origin, .. } | Self::Landed { origin }) if Some(origin.as_str()) == closed)
    }

    /// A `session_closed` for `closed`: the fallback to switch to now.
    fn closed(state: &mut Option<Self>, closed: Option<&str>, fallback: Option<String>) -> Option<String> {
        match state.take() {
            Some(Self::Pending { origin, ticket }) if Some(origin.as_str()) == closed => {
                *state = Some(Self::Closed { origin, ticket, fallback });
                None
            }
            Some(Self::Landed { origin }) if Some(origin.as_str()) == closed => None,
            _ => fallback,
        }
    }

    /// The transfer's reply (`moved`: it succeeded) or its cancellation:
    /// the fallback to switch to now.
    fn replied(state: &mut Option<Self>, ticket: u64, moved: bool, source_empty: bool) -> Option<String> {
        if !matches!(state, Some(Self::Pending { ticket: owner, .. } | Self::Closed { ticket: owner, .. }) if *owner == ticket) {
            return None;
        }
        match state.take() {
            Some(Self::Closed { fallback, .. }) => fallback.filter(|_| !moved || !source_empty),
            Some(Self::Pending { origin, .. }) if moved && source_empty => {
                *state = Some(Self::Landed { origin });
                None
            }
            _ => None,
        }
    }
}

/// The session a `ready` or `session_switched` message says this client created.
fn fresh_session(message: &Value) -> Option<String> {
    message["workspace"].as_str().filter(|_| message["created"] == true).map(str::to_owned)
}

#[derive(Clone)]
struct DraggedTab {
    carries_window: bool,
    workspace: String,
    id: u64,
    empty_slot: Option<(u64, usize)>,
    source_window: AnyWindowHandle,
    /// The grabbed tab's caption, width and text size, for the preview.
    caption: SharedString,
    width: f32,
    caption_size: f32,
    /// The source window's tab bar height when the drag began.
    tab_bar: f32,
}

impl Render for DraggedTab {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // The strip already draws the lifted tab throughout the reorder band.
        if self.carries_window || tab_preview::native()
            || (self.source_window == window.window_handle()
                && tab_bar::in_reorder_band(window.mouse_position(), window.viewport_size(), self.tab_bar))
        {
            return div();
        }
        div()
            .w(px(self.width))
            .h(px(34.))
            .mt(px(tab_bar::TAB_TOP))
            .pl(px(10.))
            .pr(px(12.))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded_t_md()
            .bg(rgb(0x3b4350))
            .opacity(0.85)
            .text_size(px(self.caption_size))
            .text_color(gpui::white())
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(self.caption.clone()))
    }
}

impl Desktop {
    // Native menus can dispatch without a key event. Leave workspace actions
    // unregistered while the first-session dialog owns the window.
    fn workspace_actions(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root
            .on_action(cx.listener(|ui, world: &framing::World, _, cx| {
                if let Some(file) = world_state_file(cx)
                    && let Err(error) = world_startup::choose(&file, world.selection_path())
                {
                    ui.messages.record(error.to_string());
                }
                ui.world = *world;
                // A preset is remembered with its world: `bistro/night`.
                ui.settings.settings.world.get_or_insert_default().path = Some(world.selection_path());
                ui.apply_world_settings();
                ui.sync_view_menu(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|ui, profile: &effects::SetEffectsProfile, _, cx| ui.select_effects_profile(&profile.0, cx)))
            .on_action(cx.listener(|ui, mode: &effects::CursorTrailMode, _, cx| ui.set_cursor_trail(mode, cx)))
            .on_action(cx.listener(|ui, choice: &direct_touch::TerminalTouchScrolling, _, cx| {
                ui.set_terminal_touch_scrolling(choice.0, cx)
            }))
            .on_action(cx.listener(|ui, mode: &commands::NavigationMode, _, cx| {
                let result = ui.configure_navigation(mode.0);
                ui.result(result, cx);
            }))
            .on_action(cx.listener(|ui, _: &commands::FloatingPanePhysics, _, cx| {
                let result = ui.toggle_pane_physics();
                ui.result(result, cx);
            }))
            .when(self.workspace_topology_ready, |root| {
                root.on_action(cx.listener(|ui, selected: &commands::SelectSession, _, cx| {
                    if !ui.selection_is_current(&selected.0) && ui.sessions.as_array().is_some_and(|rows|
                        rows.iter().any(|row| row["id"].as_str() == Some(selected.0.as_str()))) {
                        let result = ui.request(json!({"type": "session_switch", "name": selected.0}));
                        ui.result(result, cx);
                    }
                }))
            })
            .when(self.workspace_topology_ready && graffitty_client_core::remote_state::last_session(&self.sessions, &self.last_session, &self.workspace).is_some(), |root| {
                root.on_action(cx.listener(|ui, _: &commands::LastSession, _, cx| {
                    let result = ui.perform(graffitty_client_config::bindings::Action::LastSession, cx);
                    ui.result(result, cx);
                }))
            })
            .when(self.can_return_home(), |root| {
                root.on_action(cx.listener(|ui, _: &commands::ReturnToThisComputer, _, cx| ui.return_to_this_computer(cx)))
            })
            .when(self.workspace_topology_ready && self.can_step_session(1, cx), |root| {
                root.on_action(cx.listener(|ui, step: &commands::StepSession, _, cx| {
                    let result = ui.perform(step.0, cx);
                    ui.result(result, cx);
                }))
            })
            .map(|root| {
                let root = root.on_action(cx.listener(|ui, _: &servers::InstallWorlds, _, cx| ui.install_worlds(cx)));
                root
            })
            .on_action(cx.listener(|ui, _: &servers::ShowServers, _, cx| {
                let result = ui.perform(graffitty_client_config::bindings::Action::Servers, cx);
                ui.result(result, cx);
            }))
            .on_action(cx.listener(|ui, entry: &world_settings::SetWorldSetting, _, cx| ui.set_world_setting(entry, cx)))
            .on_action(cx.listener(|ui, command: &checkpoints::configured::MenuCommand, window, cx| {
                let result = ui.configured_menu_command(command, cx);
                Self::request_redraw(window);
                ui.result(result, cx);
            }))
            .on_action(cx.listener(|ui, command: &commands::ShellCommand, window, cx| {
                use graffitty_client_config::bindings::Action::{CopyMode, Find, FitToAllPanes, FitToMainView, FitToPane, Overview, ShowAllTabs, ToggleSidePanels};
                // A native menu can dispatch an action without a key binding.
                if ui.messages.dialog.is_some() || ui.has_modal_mod_overlay() {
                    cx.stop_propagation();
                    return;
                }
                if command.0 == ShowAllTabs && ui.tab_menu.open {
                    return;
                }
                let result = ui.perform(command.0, cx);
                ui.result(result, cx);
                if matches!(command.0, CopyMode | Find | FitToPane | FitToMainView | FitToAllPanes | Overview | ShowAllTabs | ToggleSidePanels) {
                    cx.notify();
                    Self::request_redraw(window);
                }
            }))
            .on_action(cx.listener(|ui, _: &rename::RenamePane, _, cx| {
                let result = ui.perform(graffitty_client_config::bindings::Action::RenamePane, cx);
                ui.result(result, cx);
            }))
            .on_action(cx.listener(|ui, _: &rename::SessionDefaults, _, cx| { ui.session_defaults(); cx.notify(); }))
            .when(self.workspace_topology_ready && self.presentation.is_none(), |root| {
                root.on_action(cx.listener(|ui, _: &monitor_windows::MultiMonitor, win, cx| {
                    let result = ui.open_monitor_dialog(win, cx);
                    ui.result(result, cx);
                }))
            })
            .on_action(cx.listener(|ui, _: &rename::Effects, _, cx| { ui.open_effects(); cx.notify(); }))
            .on_action(cx.listener(|ui, _: &rename::Appearance, _, cx| { ui.open_appearance(); cx.notify(); }))
            .on_action(cx.listener(|ui, _: &rename::Fonts, _, cx| { ui.open_fonts(); cx.notify(); }))
            .on_action(cx.listener(|ui, _: &rename::TerminalBell, _, cx| { ui.terminal_bell(); cx.notify(); }))
            .on_action(cx.listener(|ui, _: &rename::SelectionPreferences, _, cx| { ui.selection_preferences(); cx.notify(); }))
            .on_action(cx.listener(|ui, _: &dictation::ClientDictation, _, cx| {
                ui.dictation.open_settings();
                cx.notify();
            }))
            .on_action(cx.listener(|ui, _: &rename::InputSettings, _, cx| { ui.input_settings(); cx.notify(); }))
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_hands(window, cx);
        self.offscreen_terminals.clear();
        // One time for this frame's fit and dock slide, so the zoom, status
        // strips, graph, panes and docks all show the same moment.
        let frame_time = std::time::Instant::now();
        if let Some(motion) = self.fit_motion.as_mut() {
            motion.tick(if cfg!(feature = "e2e") { framing::fit_instant() } else { frame_time });
        }
        #[cfg(retained_ink)]
        terminal_cache::begin_frame();
        terminal_runs::begin_frame();
        self.round_frame(window);
        self.carried_out = self.carried_away(window, cx);
        self.prune_pane_headers();
        self.publish_pane_header_streams(window, cx);
        if self.messages.menu.is_some() {
            notifications::prune_menu(&mut self.messages, cx.try_global::<notifications::History>());
        }
        self.tick_mods();
        let owner_window = self.host_window == window.window_handle();
        // Drawn beside another server's three-finger swipe: layout only.
        let guest = !owner_window && self.remote_swipe.guest();
        self.tick_scroll_gestures(window);
        self.touch.sync_pane(self.pane);
        self.sync_effect_context(window);
        self.popup_menus.borrow_mut().begin_frame();
        // A strip tap, a spent one-shot or a pane change reaches SwiftKey.
        #[cfg(target_os = "android")]
        if !guest {
            self.publish_shared_modifiers(false);
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if !guest {
            self.sync_soft_keyboard(window, cx);
        }
        if owner_window {
            self.sync_browser_input(window, cx);
            self.sync_work_window_title(window, cx);
            self.sync_messages_panel(window, cx);
        }
        let hovered_link = self.refresh_link_hover(window, cx);
        if let Some(tab) = self.pending_monitor_family_tab.take()
            && let Some(member) = self.monitor.clone()
        {
            member.sync_family_for_tab(tab, self, cx);
        }
        if std::mem::take(&mut self.sync_background) {
            let config = self.settings.settings.window.as_ref();
            let blur = window_blur(config);
            window.set_background_appearance(background_appearance(self.pane_fill.a, blur, config, &self.backdrop));
            #[cfg(target_os = "macos")]
            set_live_blur(window, config, blur && (self.pane_fill.a < 1. || self.backdrop.translucent()));
            self.refresh_panel_backdrops(cx);
        }
        if std::mem::take(&mut self.sync_window) {
            self.sync_window_settings(window, cx);
        }
        // AppKit resolves shortcuts synchronously through WindowServer. A
        // background window will refresh its menu when it becomes active.
        if !guest && !self.camera_motion.active() {
            self.sync_active_view_menu(window, cx);
        }
        // A wheel notch eases over frames: its step is input, so it lands
        // before this frame lays out Main View, as a trackpad step does. A
        // detent snap on its landing step then draws on the area it lays out,
        // never on the area a navigated Cmd+B held for one frame.
        let wheeling = self.advance_wheel_zoom(window, cx);
        // Commit any finished dock capture frame before rebasing navigation or
        // projecting the sheet so zoomed-out views stay pinned across panel toggles.
        self.commit_dock_reservation(window);
        self.apply_split_view(window);
        self.anchor_navigation_on_resize(window);
        // Before sync_main_size: a fit that reflows Main View claims its area this frame.
        self.begin_requested_fit(window, owner_window, cx);
        if owner_window {
            if self.messages.server_lost() {
                self.main_size.driven = None;
                self.sync_driven_layout();
            } else if let Err(e) = self.sync_main_size(window, cx) {
                self.result(Err(e), cx);
            }
            if !self.main_size.pending_creates.is_empty() && !self.creation_waits_for_resize() {
                for request in std::mem::take(&mut self.main_size.pending_creates) {
                    let result = self.request(request);
                    self.result(result, cx);
                }
            }
            self.settle_resize_anchor(window);
        }
        if self.workspace_topology_ready
            && let Some(id) = self.pending_reveal
            && (self.pane_rects.contains_key(&pane_id::address(id)) || self.tab_of(&pane_id::address(id)) != self.tab)
        {
            let was_frames_main = self.frames_main();
            self.pending_reveal = None;
            self.reveal_navigation_target(id, window);
            if reveal_needs_main_sync(owner_window, self.messages.server_lost(), was_frames_main, self.frames_main()) {
                if let Err(e) = self.sync_main_size(window, cx) {
                    self.result(Err(e), cx);
                }
                self.settle_resize_anchor(window);
            }
        }
        self.pan_after_close(window);
        self.restore_saved_view(window);
        self.sync_saved_views(window, cx, false);
        if owner_window {
            self.report_terminal_focus(window.is_window_active());
            self.refresh_attention(window, cx);
        }
        if self.fit_motion.as_ref().is_some_and(|m| m.finished()) {
            self.finish_strip_motion();
            self.fit_motion = None;
        }
        let pushing = self.advance_drag_physics() | self.edge_pan(window) | self.advance_pane_settle();
        let growing = self.typing_pane.advance(self.tab, self.pane, &self.settings.settings, std::time::Instant::now());
        let typing_animation = self.advance_typing(window) || growing;
        // The glide, world camera and Push/Pull layers share one frame time.
        let frame_clock = session_transition::frame_instant();
        let waiting_departure = self.departure.as_ref().is_some_and(|d| d.waiting());
        let gliding = if waiting_departure {
            if let Some(glide) = &mut self.glide {
                glide.hold(frame_clock);
            }
            self.glide.is_some()
        } else {
            match self.tab.and_then(|id| self.tab_area(id)) {
                Some(area) => {
                    let target = self.unglided_projection(window, area);
                    let centre = self.view_centre(window);
                    self.advance_camera_glide(target, area, centre, frame_clock)
                }
                None => { self.glide = None; false }
            }
        };
        let carrying = self.flat_lens.advance_carry(frame_clock, waiting_departure);
        let shared_move = self.advance_shared_move();
        if carrying || typing_animation || self.fit_motion.is_some() || pushing || wheeling || shared_move || gliding {
            window.request_animation_frame();
        }
        for picture in self.retired_previews.drain(..) {
            let _ = window.drop_image(picture.image);
        }
        #[cfg(target_os = "windows")]
        self.gpu.release_retired(cx);
        // Images pinned for frames no longer kept go first.
        self.frame_views.prune();
        self.graphics.release_unused(window);
        #[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
        layer_pass_wgpu::release_idle_targets(cx);
        self.settle_tab_drag(window, cx);
        let bar = self.tab_bar(window, cx);
        let mut video_viewports = BTreeMap::new();
        let mut browser_extents = BTreeMap::new();
        let mut spark_overlay = None;
        let mut world_light = None;
        let mut sheet_warp = None;
        // Advance/release any held reflowing fit before computing this frame's
        // sheet projection and pane geometry so release never lags by one frame.
        let fit_shown = self.fit_reflow_frame(window, cx);
        self.advance_expansion(window);
        self.capture_pane_scene(self.tab.and_then(|t| self.tab_area(t)));
        let insets = self.docks.insets(
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height) - self.chrome_height(),
        );
        // Cmd+B slides over the reflowed workspace at normal glyph scale.
        let shown = self.docks.shown_insets(
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height) - self.chrome_height(),
        );
        let slide = self.dock_slide_frame(window, shown, frame_time);
        let workspace_shown = slide.as_ref().and_then(|s| s.1.clone()).or(fit_shown);
        let workspace_scaled_now = dock_slide::is_scaled(workspace_shown.as_ref());
        #[cfg(not(native_metal))]
        {
            if self.workspace_scaled && !workspace_scaled_now {
                dock_slide::clear_wgpu_targets();
            }
            self.workspace_scaled = workspace_scaled_now;
        }
        // A held frame keeps workspace zooms until it shows live (`dock_slide::slide_scroll`).
        let slide_held = matches!(
            slide.as_ref().and_then(|s| s.1.as_ref()),
            Some(dock_slide::Shown::Capture(..) | dock_slide::Shown::Held(..))
        );
        self.replay_held_zoom(slide_held, window, cx);
        let visual = slide.map(|s| s.0);
        let fold = self.docks.slide.as_ref().is_some_and(dock::Slide::is_fold);
        let dock_shift = graffitty_scene_core::glam::Vec2::ZERO;
        let mut strips = Vec::new();
        // Scenery worlds shade their sheet's own ink in the canvas pass; the
        // backdrop and landscape then sit beneath it, outside that capture.
        let scenery_shade = self.scenery_shade();
        let wallpaper_layer = self.backdrop.wallpaper(&self.background);
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        let show_3d_scenery = !self.backdrop.replaces_scenery(wallpaper_layer.is_some());
        // The world camera for this frame, sampled once before the session
        // flight frame binds its sheets to it (`Flight::observe_world`).
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        let world_space = if !show_3d_scenery {
            release_hidden_scenery(
                &mut self.preview,
                &mut self.preview_selection,
                &mut self.loading_world,
                world_preview::Preview::release_gpu,
            );
            None
        } else {
            // A failing init.lua must not execute again on every repaint.
            let failure = if self.preview_selection != Some(self.world) {
                self.preview_selection = Some(self.world);
                self.loading_world = None;
                if !matches!(self.world, framing::World::Flat2D | framing::World::Flat3D)
                    && let Some(file) = world_state_file(cx)
                {
                    self.loading_world = world_startup::Loading::begin(&file, self.world.selection_path())
                        .unwrap_or_else(|error| { self.messages.record(error.to_string()); None });
                }
                let loaded = world_preview::Preview::for_window(self.world, &self.world_settings.declared, window, cx);
                let error = loaded.as_ref().err().map(ToString::to_string);
                self.preview = loaded.ok().flatten();
                self.flat_terminal = self.preview.as_ref()
                    .filter(|scene| scene.borrow().flat_terminal())
                    .map(|_| self.world);
                error
            } else {
                world_preview::Preview::remove_failed(&mut self.preview)
            };
            if self.loading_world.is_some() && self.preview.as_ref().is_none_or(|scene| {
                scene.borrow().scenery_ready().unwrap_or(false)
            }) {
                self.loading_world = None;
            }
            if let Some(error) = failure {
                self.world = framing::World::Flat2D;
                self.apply_world_settings();
                if !guest {
                    self.sync_active_view_menu(window, cx);
                }
                let message = self.label("World stopped (%s)").replace("%s", self.preview_selection.unwrap_or_default().path());
                self.messages.record(format!("{message}\n{error}"));
                cx.notify();
            }
            // An inactive repaint must not reopen the mesh we just released.
            #[cfg(target_os = "android")]
            let draw = self.preview_activity != PreviewActivity::Released;
            // A system overlay can resign focus without suspending the scene.
            #[cfg(target_os = "ios")]
            let draw = !gpui_mobile::ios::ffi::backgrounded();
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            let draw = true;
            self.preview.clone().filter(|_| draw).map(|scene| {
                let space = scene.borrow_mut().resolve_space(self, frame_clock);
                let switch = self.departure.as_ref().map(|departure| departure.camera_switch(frame_clock));
                scene.borrow_mut().sample_camera(self, window, frame_clock, switch);
                if let Some(flight) = self.session_flight.as_mut() {
                    flight.observe_world(scene.borrow().terminal_cameras());
                }
                space
            })
        };
        let flight = self.session_flight_frame_at(window, frame_clock);
        // A tab switch frees the session flight (`select`): a flight drawn
        // here is the current session switch.
        let active_flight = flight.as_ref();
        #[allow(unused_mut)]
        let mut scenery_layer: Option<AnyElement> = None;
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        {
            if let (Some(scene), Some(space)) = (&self.preview, world_space) {
                let scenery = &self.world_settings.scenery;
                let (still, motion) = self.launch_options.scales(scenery.render_scale, scenery.motion_render_scale);
                let lens = world_preview::scenery_lens(
                    self.preview_flat_lens(window, dock_shift),
                    self.effect_allows("camera.dof"),
                    self.effect_weight("camera.dof"),
                    self.settings.settings.effects.as_ref().and_then(|e| e.camera.as_ref()?.dof_blur_amount),
                    self.adaptive.zoom(),
                    self.adaptive.typing_weight(),
                    self.session_flight.is_some() || self.departure.is_some() || !self.retired_tabs.is_empty(),
                );
                let layer = world_preview::canvas_layer(
                    scene.clone(), active_flight.map(|f| f.arrive), self.world_settings.landscape.clone(), self.world_settings.declared.clone(),
                    self.settings.settings.effects.as_ref().and_then(|e| e.profile.as_deref()),
                    lens, space, still, motion, scenery.backdrop_dof, self.launch_options.no_focus_skip,
                );
                scenery_layer = Some(layer.into_any_element());
            }
        }
        let scenery_outside_workspace = scenery_mount(
            scenery_layer.is_some(),
            scenery_shade.is_some(),
            workspace_scaled_now || self.world.is_scenery(),
        ) == SceneryMount::OutsideWorkspaceTransform;
        let full_window_scenery = tab_bar::full_window_scenery(
            scenery_layer.is_some(),
            !guest,
            !self.touch.compact,
        );
        let mut desktop_landscape: Option<AnyElement> = None;
        let mut body_landscape: Option<AnyElement> = None;
        // Flat 3D draws the backdrop under its leaning wall instead. When Bevy
        // scenery mounts behind the full window (so the active tab opening
        // reveals the live world) or outside workspace transforms, `desktop` or
        // `body` owns both the fallback backdrop and the scenery layer so
        // `dock_slide::scaled` never freezes, stretches, or recolors it.
        let mut world = div().relative().flex_1().w_full().overflow_hidden()
            .when(
                !self.terminal_world().has_3d_wall()
                    && scenery_shade.is_none()
                    && !scenery_outside_workspace
                    && !full_window_scenery,
                |w| w.bg(self.world_background()),
            );
        if let Some(layer) = scenery_layer {
            if full_window_scenery {
                desktop_landscape = Some(layer);
            } else if scenery_outside_workspace {
                body_landscape = Some(layer);
            } else {
                world = world.child(layer);
            }
        }
        // Push/Pull holds the departing view until the arriving panes have data.
        let arrival_ready = self.subscribed.iter().all(|id| id.0 >= pane_id::CHROMIUM_BASE || self.frames.contains_key(&id.0));
        let frame_now = flight
            .as_ref()
            .map_or(frame_clock, session_transition::FlightFrame::now);
        if let Some(old) = &self.departure {
            old.prepare(arrival_ready, frame_now);
        }
        let phase = self.departure.as_ref().map_or(1., |old| old.phase_at(frame_now));
        if phase >= 1. {
            self.clear_departure();
        }
        let departure = self.departure.clone();
        self.prune_retired_tabs(frame_now);
        // A tab Push/Pull draws no more stops streaming.
        let unsubscribed = self.sync_transition_subscriptions();
        self.result(unsubscribed, cx);
        // The panes below advance sparks, which bake Flat 3D depth of field
        // before `flat_wall` advances the lens: hand them this frame's lens.
        self.sync_spark_lens(window, dock_shift);
        let retired: Vec<_> = self.retired_tabs.iter()
            .filter_map(|layer| Some((layer.layer.clone(), layer.ratio, layer.opacity(frame_now)?, layer.blur)))
            .collect();
        let tab_transitioning = departure.is_some() || !retired.is_empty();
        let layered_transition = tab_transitioning || active_flight.is_some();
        // Sample the active tab's live sheet projection ONCE per frame so panes,
        // wires, graph sockets, ownership links and status strips share the exact
        // same animation timestamp (`FitMotion::weight()` uses `Instant::now()`).
        let live_area = self.tab.and_then(|t| self.tab_area(t));
        let live_projection = live_area.map(|area| self.sheet_projection(window, area));
        // Panes, outlines and graph ports read this frame's tile map through
        // `displayed_pose`; the graph's bends through `tile_slide`.
        self.tile_slide = self.tab.zip(live_area).zip(live_projection)
            .filter(|_| !layered_transition)
            .map(|((tab, area), projection)| (tab, area, self.dock_tile_slide(window, area, projection)))
            .filter(|(_, _, slide)| !slide.is_identity());
        // Which terminals show the content kept as the slide began, from
        // this frame's grids; a landed one waiting for its program redraws.
        let held_waits = self.held_panes.advance(self.tab, self.docks.slide.is_some(), frame_time,
            |id| dock_slide::live_grid(self.mirrors.get(&id)));
        let record_rejects = owner_window && !self.background_server && cx.windows().len() == 1
            && self.world == framing::World::Flat2D && !layered_transition && !held_waits
            && !carrying && !typing_animation && !pushing && !wheeling && !shared_move && !gliding
            && self.fit_motion.is_none() && self.drop_motion.is_none() && self.adaptive.idle()
            && self.geometry.is_none() && self.dragging_tab.is_none() && self.arriving.is_none()
            && self.session_switching.is_none() && self.session_flight.is_none()
            && self.docks.slide.is_none() && self.tile_slide.is_none() && !self.expansion.animating();
        if held_waits {
            window.request_animation_frame();
        }
        // Graffitty mounts the Chromium links above the graph layer that paints
        // the selection glow, so they go in after the indicators below. During
        // Push/Pull, wires, ownership links, sockets and status strips draw
        // inside each tab's own transition layer (TabTransition2D.build).
        let mut ownership_links = (!layered_transition)
            .then(|| {
                let area = live_area?;
                let proj = live_projection?;
                self.ownership_links(window, area, proj).map(IntoElement::into_any_element)
            })
            .flatten();
        let graph_editable = self.graph_editable(window);
        let handle_alpha = self.handle_fade.sample(self.fit_motion.as_ref(), graph_editable);
        let mut live_diagram = None;
        // Pulses age only when this frame ticks the flow (macOS fallback).
        #[cfg(target_os = "macos")]
        let mut flow_ticked = false;
        if let Some(tab) = self.tab.filter(|id| self.state.layout.tabs.contains_key(id))
            // A rejected delivery can outlive the last wire on the canvas.
            && self.connection.client.graph().is_some_and(|g| {
                !g.nodes.is_empty() || !g.edges.is_empty() || !self.graph.live.flow.pulses.is_empty()
            })
        {
            self.tick_graph_flow(window);
            #[cfg(target_os = "macos")]
            {
                flow_ticked = true;
            }
            if !layered_transition
                && let (Some(area), Some(proj)) = (live_area, live_projection)
            {
                // Both layers use the same animation sample and routed endpoints.
                live_diagram = Some(Rc::new(self.present_diagram(tab, area, proj)));
            }
        }
        if departure.is_some() || !retired.is_empty() {
            window.request_animation_frame();
        }
        #[cfg(target_os = "macos")]
        {
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            let world_travelling = self.preview.as_ref().is_some_and(|scene| scene.borrow().travel_frame());
            #[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
            let world_travelling = false;
            // Keep the display link in charge when it ticks. If it stalls,
            // wake the window outside the current AppKit display transaction.
            self.animation_frame_fallback = (needs_animation_frame_fallback(
                layered_transition,
                flight.is_some(),
                typing_animation,
                world_travelling,
                self.expansion.animating(),
            ) || motion_needs_animation_frame_fallback(
                self.fit_motion.as_ref(),
                gliding,
                flow_ticked.then_some(&self.graph.live.flow),
            ))
            .then(|| {
                let timer = cx.background_executor().timer(std::time::Duration::from_millis(17));
                cx.spawn_in(window, async move |view, cx| {
                    timer.await;
                    let _ = view.update_in(cx, |_, window, cx| {
                        cx.notify();
                        Self::request_redraw(window);
                    });
                })
            });
        }
        // (tab, captured layer, zoom ratio, opacity, blur) back to front.
        // TerminalWorld: in Push/Pull, the layer closer to the viewer draws in
        // front (forward: departing 1→2 over arriving 0.5→1; backward: arriving
        // 2→1 over departing 1→0.5).
        let outgoing_layer = departure
            .as_deref()
            .filter(|old| old.outgoing)
            .map(|old| (old.tab, Some(old), old.scale(phase, true), Some(1. - phase), 6. * phase));
        let arriving_layer = self.tab.map(|id| (
            id,
            None,
            departure.as_ref().map_or(1., |motion| motion.scale(phase, false)),
            departure.is_some().then_some(phase),
            6. * (1. - phase),
        ));
        let ordered = if departure.as_ref().is_some_and(|old| old.direction() > 0.) {
            [arriving_layer, outgoing_layer]
        } else {
            [outgoing_layer, arriving_layer]
        };
        let tabs = retired.iter().map(|(old, ratio, opacity, blur)| Some((old.tab, Some(&**old), *ratio, Some(*opacity), *blur)))
            .chain(ordered)
            .collect::<Vec<_>>();
        if self.graph.cut.as_ref().is_some_and(|cut| !graph_editable || live_diagram.is_none() || Some(cut.tab) != self.tab) {
            self.graph.cut = None;
            self.graph.drag = None;
        }
        // Capture before pane controls, hit-test at the graph overlay above them.
        let graph_hit = self.graph.hit.clone();
        self.graph.resize_regions.clear();
        self.graph_input_tab(self.tab.filter(|_| graph_editable && live_diagram.is_some()));
        if graph_editable && let Some(diagram) = &live_diagram {
            world = world.child(self.graph_paths(diagram.clone(), graph_hit.clone(), cx));
        }
        // The departing panes' backings fade beneath the arriving sheet.
        if let Some(backings) = flight.as_ref().and_then(|frame| frame.backings()) {
            world = world.child(backings);
        }
        // Android system trace (Perfetto): this frame's tab layers, once.
        let layers_trace = tab_transition::TraceScope::frame_layers(tab_transitioning);
        #[cfg(feature = "e2e")]
        self.mod_panels.borrow().drawn_strips.borrow_mut().clear();
        for (id, old, ratio, opacity, depth_blur) in tabs.into_iter().flatten() {
            let Some(area) = (if let Some(old) = old { Some(old.area) } else { self.tab_area(id) }) else { continue };
            // A leaving or fading tab: its panes, as laid out when it left.
            let leaving: Option<Rc<TransitionTab>> = old.map(|_| self.transition_tabs.get(&id).cloned().unwrap_or_default());
            let closed = leaving.as_ref().and_then(|tab| tab.closed.as_ref());
            // A tab that closed earlier has nothing left to draw.
            if closed.is_none() && !self.state.layout.tabs.contains_key(&id) { continue; }
            // Its status strips where they were, showing what they show now.
            let leaving_strips = old.map(|old| closed.map_or_else(|| self.transition_strips(&old.strip_layout), |closed| closed.strips.clone()));
            let mut layer = div().absolute().size_full();
            // Fly Away's arriving graph, sharp beneath the blurred tab layer.
            let mut sharp_graph: Option<AnyElement> = None;
            // Its Main View border and selection glow, zoomed beneath that graph.
            let mut sharp_indicators: Option<AnyElement> = None;
            // Flat2DWorld._build_transition_arrival: Push/Pull, Fly Away and Fly Away
            // and In capture the arriving tab at its target camera rather than mid-glide.
            let unglided_arrival = tab_transitioning
                || active_flight.is_some_and(|frame| frame.show_live || frame.landing_sheet() || frame.landing_chrome());
            let projection = old.map_or_else(
                || if unglided_arrival {
                    self.unglided_projection(window, area)
                } else {
                    live_projection.unwrap_or_else(|| self.sheet_projection(window, area))
                },
                |old| old.projection,
            );
            // Push/Pull blurs each already-scaled pane on Metal (`depth_blur_fill`)
            // and the whole tab layer, without its graph, on wgpu.
            // Fly Away arrival blurs post-zoom in `session_transition::Zoomed`.
            let blur_radius = if opacity.is_some() && self.effect_allows("camera.dof") {
                depth_blur
            } else {
                0.
            };
            // Push/Pull zooms every component live, as a manual zoom does.
            let zoom_ratio = ratio;
            let center = [
                (f32::from(window.viewport_size().width) + insets[0] - insets[1]) * 0.5,
                (f32::from(window.viewport_size().height) - self.chrome_height() + insets[2] - insets[3]) * 0.5,
            ];
            // Push/Pull's arrival stays at its target camera: its graph is
            // built once and zoomed, its markers kept current.
            let same_paint = self.painted_tab == Some((id, projection)) && self.painted_area == area;
            let graph_kept = old.is_none() && tab_transitioning && same_paint;
            if graph_kept {
                self.refresh_painted_graph_markers(id);
            }
            if old.is_none() {
                self.painted_tab = Some((id, projection));
                self.painted_area = area;
                self.painted_ink.clear();
            }
            let (scale, ox, oy) = if ratio != 1. {
                tab_transition::zoom(projection, center, ratio)
            } else {
                projection
            };
            let layout = closed.map_or_else(|| &self.state.layout.tabs[&id], |closed| &closed.layout);
            let pane_borders = |tiled: bool, rect: [f32; 4]| layout.borders(tiled, rect, area);
            let sheet_rect = |[x, y, w, h]: [f32; 4]| {
                div()
                    .absolute()
                    .left(px(ox + (x - area[0]) * scale))
                    .top(px(oy + (y - area[1]) * scale))
                    .w(px(w * scale))
                    .h(px(h * scale))
            };
            let intentional = self.base_projection(window, area);
            let main = self.fit_projection(window, area, framing::FrameMode::Main);
            if old.is_none() { self.zoomed_out.set(graffitty_scene_core::main_detent::zoomed_out(intentional.0, main.0)); }
            // title_navigation_scale: the title keeps its screen size through
            // navigation, fits and Cmd+B; only typing magnifies it. A departing tab
            // keeps its original deliberate zoom so its header scales proportionally
            // with the Push/Pull dolly instead of cancelling it.
            let navigation_zoom = if let Some(old) = old { old.navigation_zoom } else { self.deliberate_scale(window, area) }.max(0.01);
            let header_scale = pane_header::header_scale(scale, navigation_zoom);
            let show_indicators = old.map_or_else(|| graffitty_workspace_core::navigation::main_boundary_visible(
                [intentional.1, intentional.2, area[2] * intentional.0, area[3] * intentional.0],
                [main.1, main.2, area[2] * main.0, area[3] * main.0],
            ), |old| old.indicators);
            let indicator_alpha = if old.is_none() {
                self.indicator_fade.sample(self.fit_motion.as_ref(), show_indicators)
            } else { f32::from(show_indicators) };
            let show_indicators = indicator_alpha > 0.;
            // No Main View outline on any layer while a tab switch draws.
            let main_view_alpha = tab_transition::main_view_alpha(departure.as_deref(), &self.retired_tabs, indicator_alpha);
            if old.is_none() {
                self.painted_indicators = show_indicators;
                self.painted_navigation_zoom = navigation_zoom;
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                terminal_bench::stage("strips");
                strips = self.pane_strip_layout(window, area, projection, insets, layered_transition, cx);
                self.painted_strips = strips.clone();
                self.painted_strip_fade = self.mod_panels.borrow().strip_fade.get();
                // The live tab's frame already built this diagram (`present_diagram`).
                let drawn = live_diagram.as_deref()
                    .filter(|_| self.tab == Some(id) && live_area == Some(area) && live_projection == Some(projection));
                match drawn {
                    _ if graph_kept => {}
                    Some(drawn) => self.painted_graph = self.graph_transition_snapshot_of(window, id, area, projection, drawn),
                    None => self.painted_graph = self.graph_transition_snapshot(window, id, area, projection),
                }
                if active_flight.is_some_and(session_transition::FlightFrame::landing_chrome)
                    && let Some(active) = self.session_flight.as_mut()
                {
                    active.set_arrival_graph(self.painted_graph.clone(), center);
                }
            }
            // A departing tab's outlines zoom and fade with it.
            let mut indicators: Vec<AnyElement> = Vec::new();
            let mut raised_glow = None;
            let focus = old.map_or(self.pane.filter(|&id| !self.carried_out.contains(&pane_id::address(id))), |old| old.focused);
            let focus_rects = leaving.as_ref().map_or(&self.pane_rects, |tab| &tab.rects);
            let sheet_origin = [ox - area[0] * scale, self.tab_bar_height() + oy - area[1] * scale];
            let mut workspace = mod_panel::Workspace::new(window, scale, sheet_origin, self.tab_bar_height());
            if old.is_none() {
                self.camera_motion.observe([scale, sheet_origin[0], sheet_origin[1]]);
                workspace.navigating = self.camera_motion.active();
                if workspace.navigating { window.request_animation_frame(); }
            } else {
                workspace.navigating = leaving_layer_navigating();
            }
            // The native Metal compositor still rasterizes pane edges on the CPU.
            let filter_panels = cfg!(native_metal);
            let panel_surface = |[x, y, w, h]: [f32; 4], borders, magnification| framing::PaneSurface {
                rect: [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale],
                radius: self.pane_radius,
                scale: scale * magnification,
                fill: self.pane_fill,
                borders,
                oversampling: workspace.oversampling(),
            };
            // outlined_panes: while editing the graph, a Shift-click selection
            // (panes or reroutes) is outlined instead of the focus.
            let graph_selection = (show_indicators && handle_alpha > 0.)
                .then(|| self.graph.selected_reroutes.as_ref())
                .flatten()
                .filter(|(tab, _)| Some(*tab) == self.tab)
                .map(|(_, ids)| ids);
            let focus = graffitty_scene_core::workspace_outline::outline_focus(
                focus, graph_selection.map_or(0, |ids| ids.len()),
            );
            if old.is_none() && let Some(frame) = active_flight.filter(|f| f.landing_chrome()) {
                let outlines = show_indicators.then(|| {
                    let glows = focus.map(pane_id::address).iter().chain(graph_selection.into_iter().flatten())
                        .filter_map(|key| {
                            let rect = *focus_rects.get(key)?;
                            let (shown, factor) = self.displayed_pose(key, rect, area);
                            let tiled = layout.enabled && layout.window(key).is_some_and(|w| w.in_main());
                            Some(panel_surface(shown, pane_borders(tiled, rect), factor))
                        }).collect();
                    session_transition::LandingOutlines {
                        border: [ox, oy, area[2] * scale, area[3] * scale],
                        scale, alpha: indicator_alpha, glows,
                    }
                }).map(Rc::new);
                sharp_indicators = outlines.clone().zip(frame.background_arrival(center))
                    .map(|(panels, zoom)| panels.element(zoom));
                if let Some(active) = self.session_flight.as_mut() {
                    active.set_arrival_outlines(outlines);
                }
            }
            if show_indicators && filter_panels && sharp_indicators.is_none() {
                let selected = focus.and_then(|id| {
                    let key = pane_id::address(id);
                    let rect = *focus_rects.get(&key)?;
                    let tiled = layout.enabled && layout.window(&key).is_some_and(|w| w.in_main());
                    // Graffitty outlines the pane where it is drawn, magnified by
                    // the typing zoom included.
                    let (visual, factor) = if old.is_none() {
                        self.displayed_pose(&key, rect, area)
                    } else { (rect, 1.) };
                    Some(panel_surface(visual, pane_borders(tiled, rect), factor))
                });
                let mask_strips = leaving_strips.as_ref().unwrap_or(&strips);
                let masks = self.strip_masks(mask_strips);
                indicators.push(framing::sheet_indicators(
                    [ox, oy, area[2] * scale, area[3] * scale],
                    selected.map(|panel| panel.rect),
                    scale,
                    self.pane_radius,
                    workspace,
                    masks.clone(),
                    selected,
                    main_view_alpha,
                    indicator_alpha,
                ).into_any_element());
                for key in graph_selection.into_iter().flatten() {
                    let Some(&rect) = self.pane_rects.get(key) else { continue };
                    let tiled = layout.enabled && layout.window(key).is_some_and(|w| w.in_main());
                    let (shown, factor) = self.displayed_pose(key, rect, area);
                    let panel = panel_surface(shown, pane_borders(tiled, rect), factor);
                    indicators.push(framing::sheet_indicators(
                        [ox, oy, area[2] * scale, area[3] * scale],
                        Some(panel.rect),
                        scale,
                        self.pane_radius,
                        workspace,
                        masks.clone(),
                        Some(panel),
                        0.,
                        indicator_alpha,
                    ).into_any_element());
                }
            } else if show_indicators && sharp_indicators.is_none() {
                let linear_world = !self.terminal_world().has_3d_wall();
                let transitioning = departure.is_some() || !retired.is_empty() || active_flight.is_some();
                if let Some(key) = focus.map(pane_id::address)
                    && let Some(&rect) = focus_rects.get(&key)
                {
                    let ([x, y, w, h], magnification) = if old.is_none() {
                        self.displayed_pose(&key, rect, area)
                    } else { (rect, 1.) };
                    let bounds = Bounds::new(
                        point(px(ox + (x - area[0]) * scale), px(oy + (y - area[1]) * scale)),
                        size(px(w * scale), px(h * scale)),
                    );
                    if transitioning || WGPU_RENDERER {
                        let zoom = scale * magnification;
                        let glow = framing::selection_glow(bounds, px(self.pane_radius * zoom), zoom, linear_world).into_any_element();
                        if old.is_none() && !layered_transition && self.typing_pane.raised() == focus {
                            // Paint after the sibling blur and before the zoomed pane's glass.
                            raised_glow = Some(if indicator_alpha < 1. {
                                div().absolute().size_full().opacity(indicator_alpha).child(glow).into_any_element()
                            } else { glow });
                        } else {
                            indicators.push(glow);
                        }
                    } else if old.is_none() {
                        world = world.bg(transparent_black()).child(framing::selection_backdrop(
                            // The world's backdrop around and under the pane; the pane's own fill goes on top.
                            bounds, px(self.pane_radius * scale), self.world_background(),
                            indicator_alpha,
                        ));
                    }
                }
                for key in graph_selection.into_iter().flatten() {
                    let Some(&rect) = self.pane_rects.get(key) else { continue };
                    let ([x, y, w, h], magnification) = self.displayed_pose(key, rect, area);
                    let bounds = Bounds::new(
                        point(px(ox + (x - area[0]) * scale), px(oy + (y - area[1]) * scale)),
                        size(px(w * scale), px(h * scale)),
                    );
                    let zoom = scale * magnification;
                    indicators.push(framing::selection_glow(bounds, px(self.pane_radius * zoom), zoom, linear_world).into_any_element());
                }
                // Main View's outline meets the tiles' far edges mid-slide.
                let [_, _, outline_w, outline_h] = self.tile_slide(area).map_or(area, |slide| slide.tile(area));
                if main_view_alpha > 0. {
                    indicators.push(
                        framing::main_view_outline(
                            Bounds::new(point(px(ox), px(oy)), size(px(outline_w * scale), px(outline_h * scale))),
                            scale,
                            linear_world,
                        )
                        .into_any_element(),
                    );
                }
            }
            // Keep indicators inside the tab's own layer so Push/Pull and Fly Away
            // zoom, blur and cross-fade Main View's outline together with its panes.
            // Arrivals with a sharp graph lift them out beneath it instead
            // (TabTransition2D adds border panels before the graph groups at z -1).
            let indicators = if !filter_panels && indicator_alpha < 1. && !indicators.is_empty() {
                vec![div().absolute().size_full().opacity(indicator_alpha).children(indicators).into_any_element()]
            } else {
                indicators
            };
            let sharp = active_flight
                .filter(|_| layered_transition)
                .and_then(|frame| frame.sharp_graph(old.is_none(), center));
            let graph_empty = old.map_or(&self.painted_graph, |old| &old.graph).is_empty();
            let lifted = active_flight.and_then(|frame| frame.outline_zoom(old.is_none(), center, sharp, graph_empty, indicators.len() + usize::from(sharp_indicators.is_some())));
            match lifted {
                Some(_) if sharp_indicators.is_some() => {}
                Some(zoom) => {
                    let outlines = div().absolute().size_full().children(indicators);
                    sharp_indicators = Some(session_transition::zoomed(Some(zoom), outlines));
                }
                None => layer = layer.children(indicators),
            }
            // TabTransition2D.build: during Push/Pull and Fly Away, wires and
            // ownership links draw sharp behind panes in their own vector pass
            // rather than baked inside the blurred/cached pane texture.
            if layered_transition {
                let snap = old.map_or(&self.painted_graph, |old| &old.graph);
                if active_flight.is_some() {
                    // Fly Away blurs the arriving panes only; Graffitty fades its
                    // graph layers without blur. Zoom the vectors instead of the
                    // texture.
                    if let Some(zoom) = sharp.filter(|zoom| !graph_empty && zoom.opacity > 0.) {
                        let snap = Rc::new(if ratio == 1. {
                            snap.zoomed(center, zoom.ratio)
                        } else if zoom.ratio == 1. {
                            snap.zoomed(center, ratio)
                        } else {
                            snap.zoomed(center, ratio).zoomed(center, zoom.ratio)
                        });
                        let connected = active_flight.map_or(1., |frame| frame.graph_connected());
                        sharp_graph = Some(div().absolute().size_full()
                            .child(graph::diagram::paint_transition_wires(snap.clone(), zoom.opacity, connected, Default::default()))
                            .child(graph::diagram::paint_transition_sockets(snap, zoom.opacity))
                            .into_any_element());
                    }
                } else {
                    if let Some(pass) = tab_transition::graph_pass(zoom_ratio, opacity) {
                        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                        if opacity.is_some() {
                            terminal_bench::note_transition_graph(old.is_some(), snap.bench_id());
                        }
                        if !graph_empty {
                            let snap = Rc::new(snap.zoomed(center, pass.ratio));
                            // The layer's panes fade over this pass one by one; under
                            // them its wires show what the one faded image would.
                            let drawn = leaving.as_ref().map_or(&self.pane_rects, |tab| &tab.rects);
                            let cover = graph::diagram::Cover::under_panes(pass.opacity, self.pane_fill.a, drawn.values().map(|&[x, y, w, h]| {
                                [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale]
                            }));
                            sharp_graph = Some(div().absolute().size_full()
                                .child(graph::diagram::paint_transition_wires(snap.clone(), pass.opacity, pass.connected, cover))
                                .child(graph::diagram::paint_transition_sockets(snap, pass.opacity))
                                .into_any_element());
                        }
                    }
                }
            }
            // terminal-bench Fly Away order trial: record the lifted layers, and
            // hide one of them for its diagnostic frames.
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            if old.is_none() && let Some(frame) = active_flight {
                use session_transition::bench;
                bench::DRAWN.set(Some((frame.show_live,
                    lifted.filter(|_| sharp_indicators.is_some()), sharp.filter(|_| sharp_graph.is_some()))));
                let [show_outlines, show_graph] = bench::LAYERS.get();
                if !show_outlines { sharp_indicators = None; }
                if !show_graph { sharp_graph = None; }
            }
            // Match the arriving sheet's paint order so Main View's border
            // cannot cover the wire on the first live frame.
            if old.is_none() {
                if let Some(diagram) = &live_diagram {
                    layer = layer.child(self.graph_wires(diagram.clone()));
                }
                if let Some(links) = ownership_links.take() {
                    layer = layer.child(links);
                }
            }
            let rects = leaving.as_ref().map_or(&self.pane_rects, |tab| &tab.rects);
            let moving = self
                .geometry
                .as_ref()
                .and_then(pane_drag::Drag::moving_pane);
            let panes = leaving.as_ref().map_or(&self.subscribed, |tab| &tab.panes);
            let expanded = if old.is_none() { self.expansion.raised() } else { layout.expanded_tile().and_then(pane_id::parse) };
            let typing = old.is_none().then(|| self.typing_pane.raised()).flatten();
            // A moved Expand draws the sheet it leaves under the new one.
            let raised = if old.is_none() { self.raised_panes() } else { moving.or(expanded).into_iter().collect() };
            let carried = if old.is_none() { self.carried_panes() } else { Vec::new() };
            // Pane headers, in the same world pixels as the panes: divider
            // grips leave their title and buttons to click and drag.
            let mut headers: Vec<[f32; 4]> = Vec::new();
            let viewport = window.viewport_size();
            let camera = graffitty_workspace_renderer::Camera {
                offset: [ox, oy], area: [area[0], area[1]], scale, top: self.tab_bar_height(),
                viewport: (old.is_none() && active_flight.is_none() && departure.is_none() && carried.is_empty())
                    .then_some([viewport.width.into(), viewport.height.into()]),
                radius: self.pane_radius,
            };
            let blur = if old.is_none() { self.background_depth() } else { f32::from(expanded.is_some()) };
            let shown_frame = |id: u64| -> Option<[f32; 4]> {
                let key = pane_id::address(id);
                let rect = *rects.get(&key)?;
                let [x, y, w, h] = if old.is_none() { self.displayed_pane_rect(&key, rect, area) } else { rect };
                Some([ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale])
            };
            // Covered tiles stay under every moving sheet of a moved Expand.
            let cover = if old.is_none() && expanded.is_some() {
                expansion::bounds(self.expansion.sheets().into_iter().filter_map(&shown_frame))
            } else {
                expanded.or(typing).and_then(&shown_frame)
            };
            // Each sheet of a moved Expand keeps its own glass: (id, depth, cover).
            let sheet_glass: Vec<(u64, f32, Option<[f32; 4]>)> = if old.is_none() {
                self.expansion.sheets().into_iter().filter_map(|id| {
                    let depth = self.expansion.sheet_depth(id)?;
                    Some((id, depth, expansion::bounds(self.expansion.covering(id).into_iter().filter_map(&shown_frame))))
                }).collect()
            } else {
                Vec::new()
            };
            let typing_depth = expanded.is_none() && blur > 0. && cover.is_some();
            let landing_sheet = active_flight.is_some_and(|f| f.landing_sheet());
            let landing = active_flight.and_then(|f| f.background_arrival(center))
                .filter(|_| (landing_sheet || expanded.is_some()) && old.is_none());
            if landing.is_some() && !landing_sheet {
                layer = div().absolute().size_full().occlude();
            }
            let mut behind = Vec::<AnyElement>::new();
            // Header buttons of the panes drawn so far, in window pixels.
            let mut lower_buttons = Vec::<[f32; 4]>::new();
            // The sheet's own centre. `center` stays the window's, which both tabs zoom about.
            let sheet_center = if self.terminal_world().has_3d_wall() && active_flight.is_some() {
                center
            } else {
                [ox + area[2] * scale * 0.5, oy + area[3] * scale * 0.5]
            };
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            terminal_bench::stage("panes");
            for SessionId(id) in framing::pane_layers(panes, raised, carried) {
                let key = pane_id::address(id);
                // A leaving pane handed to another window leaves its layer too.
                if (old.is_none() && self.carried_out.contains(&key))
                    || (old.is_some() && self.transferred_panes.contains(&id))
                {
                    if old.is_none() && id >= pane_id::CHROMIUM_BASE {
                        self.stream_carried_browser(id, cx);
                    }
                    continue;
                }
                let Some(&[x, y, w, h]) = rects.get(&key) else {
                    continue;
                };
                let base = [x, y, w, h];
                let [x, y] = if old.is_none() { self.shared_move_at(&key, [x, y]) } else { [x, y] };
                let tiled = layout.enabled && layout.window(&key).is_some_and(|w| w.in_main());
                let covered = expanded.is_some() && tiled && expanded != Some(id);
                let rect = [x, y, w, h];
                let (visual, factor) = if old.is_none() {
                    self.displayed_pose(&key, base, area)
                } else { (rect, 1.) };
                // The pane element spans the tile as shown: during a dock
                // slide (`tile_slide`) its background and clip follow the
                // tile's edges, its content stays laid out at 1x from the
                // top-left. Otherwise it is the laid-out size.
                let [shown_w, shown_h] = if old.is_none() && self.tile_slide(area).is_some() && factor > 0. {
                    [visual[2] / factor, visual[3] / factor]
                } else { [w, h] };
                // Metal rasterizes the panel on the CPU; wgpu draws it as one quad.
                let panel = (filter_panels || WGPU_RENDERER).then(|| panel_surface(visual, pane_borders(tiled, rect), factor));
                let projection = camera.project(rect, [visual[0], visual[1]], factor);
                // The camera keeps a margin for decorations. Terminal ink is clipped
                // to the pane, even beneath translucent docks. Keep filtered layers live.
                if record_rejects && old.is_none() && id < pane_id::CHROMIUM_BASE
                    && self.held_panes.shown(id).is_none() && self.expansion.held(id).is_none()
                    && projection.is_none_or(|p| {
                        !workspace_scaled_now && expanded.is_none() && !typing_depth && camera.viewport.is_some()
                            && outside_workspace(
                                [p.offset[0] + (x - area[0]) * p.scale, p.offset[1] + (y - area[1]) * p.scale,
                                 shown_w * p.scale, shown_h * p.scale],
                                [viewport.width.into(), f32::from(viewport.height) - self.chrome_height()],
                            )
                    })
                {
                    self.offscreen_terminals.insert(id);
                }
                let Some(projection) = projection else {
                    // Omitting a subscribed viewport requests full quality. Keep
                    // the pause timer running even after camera culling.
                    if old.is_none() && id >= pane_id::CHROMIUM_BASE {
                        let paused = self.browser_stream_paused(id, Bounds::default(), window, cx);
                        video_viewports.insert(id, StreamView::whole(if paused { 0 } else { self.browser_stream_height(id, 0., cx) }));
                    }
                    continue;
                };
                let [ox, oy] = projection.offset;
                let scale = projection.scale;
                let header_scale = header_scale * factor;
                let sheet_origin = projection.sheet_origin;
                let meta = closed.and_then(|closed| closed.metadata.get(&id)).unwrap_or_else(||
                    pane_drag::pane_meta(&self.metadata, self.geometry.as_ref(), self.arriving.as_ref(), id));
                let focused = old.is_none() && self.pane == Some(id);
                // A leaving tab's headers look as they did before the switch.
                let header_focused = old.map_or(self.pane, |old| old.focused) == Some(id);
                let heading = self.pane_caption(meta, &key);
                let [header_left, header_width] = pane_header::row(w, scale, navigation_zoom);
                // WorkspaceView._refresh_header_agent: derive header indicator
                // suppression from whether this pane's strip actually rendered.
                let active_strips = leaving_strips.as_ref().unwrap_or(&strips);
                let active_fade = old.map_or(self.painted_strip_fade, |old| old.strip_fade);
                let status_strip = active_fade > 0.
                    && active_strips.iter().any(|(k, _, _, a)| k == &key && *a > 0.);
                let compact_viewport = [
                    (f32::from(window.viewport_size().width) - insets[0] - insets[1]).max(1.),
                    (f32::from(window.viewport_size().height) - self.chrome_height() - insets[2] - insets[3]).max(1.),
                ];
                let compact = framing::compact_header(self.touch.enabled, old.map_or(intentional.0, |old| old.projection.0), compact_viewport, [x, y, w, h]);
                let band = pane_header::title_band(scale, header_scale, h, compact);
                let header_layout = self.pane_header_layout(id, &key, pane_header::Header {
                    width: header_width,
                    terminal: id < pane_id::CHROMIUM_BASE,
                    compact,
                    focused: header_focused,
                    hovered: self.hovered_header == Some(id) || (old.is_none() && moving == Some(id)),
                    status_strip,
                    covered,
                }, navigation_zoom, window);
                let title_budget = header_layout
                    .as_ref()
                    .map_or(header_width, pane_header::HeaderLayout::title_width)
                    .max(0.);
                let presenting = id >= pane_id::CHROMIUM_BASE && self.is_browser_presenting(id);
                if old.is_none() {
                    let reserved = if presenting {
                        graffitty_client_core::chromium_presentation::reserved_top_height(
                            h * scale,
                            self.touch.enabled,
                        )
                    } else {
                        pane_header::HEIGHT * header_scale
                    };
                    // pane_header's hover area, or a presenting Chromium pane's top exit band:
                    // divider grips leave it to click, drag, or pull down to exit.
                    headers.push([ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, reserved]);
                }
                let budget = (title_budget - 2. * navigation_zoom).max(0.);
                let wide = self.expansion.widest_width(id).filter(|_| old.is_none())
                    .map_or(budget, |width| title::reveal_budget(budget, w, width, navigation_zoom));
                let (heading, offset, clipped) = self.title_layouts.pane(id, &heading, budget, wide, window);
                let cell = self.cell(id);
                let borders = pane_borders(tiled, [x, y, w, h]);
                let title_left = header_left + header_layout.as_ref().and_then(|l| l.title)
                    .map_or(0., |r| r.x * header_scale);
                let title_origin = [sheet_origin[0] + (x + 2.) * scale + title_left, sheet_origin[1] + (y + 1.) * scale];
                let title_ink = if presenting {
                    div().into_any_element()
                } else {
                    let ink = pane_header::TitleInk { text: heading, origin: title_origin, budget, wide, offset, clipped, navigation_zoom };
                    self.header_title(id, ink, workspace, scale, header_scale, window, cx)
                };
                let paint_panel = panel.is_none();
                let mut pane = div()
                    .id(("pane", id))
                    .when(expanded == Some(id), |p| p.occlude())
                    .absolute()
                    .overflow_hidden()
                    .left(px(ox + (x - area[0]) * scale))
                    .top(px(oy + (y - area[1]) * scale))
                    .w(px(shown_w * scale))
                    .h(px(shown_h * scale))
                    .rounded(px(self.pane_radius * scale))
                    .when(paint_panel, |pane| pane.bg(self.pane_fill))
                    .when(borders[0], |d| d.border_l_1())
                    .when(borders[1], |d| d.border_t_1())
                    .when(borders[2], |d| d.border_r_1())
                    .when(borders[3], |d| d.border_b_1())
                    .border_color(if paint_panel { rgb(0x384151).into() } else { transparent_black() })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ui, _, window, cx| {
                            ui.click_pane(id, cx);
                            ui.focus.focus(window, cx);
                            // A pane behind this one must not take the focus.
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_scroll(cx.listener(move |ui, event: &ScrollEvent, w, cx| {
                        if framing::zoom_modifier(event) && !ui.terminal_owns_modified_wheel(event, w, cx) {
                            // Expanded panes occlude the world's scroll hitbox.
                            // Handle zoom here and keep plain scroll off panes below.
                            ui.canvas_scroll(event, w, cx);
                            return;
                        }
                        let delta = event.delta.pixel_delta(px(cell[1] * scale));
                        let button = if delta.y > px(0.) {4} else if delta.y < px(0.) {5} else if delta.x > px(0.) {6} else if delta.x < px(0.) {7} else {
                            if matches!(event.delta, ScrollDelta::Pixels(_))
                                && (ui.scroll_gestures.contains_key(&id)
                                    || matches!(event.touch_phase, TouchPhase::Started | TouchPhase::MomentumStarted))
                            {
                                let result = ui.precise_scroll(id, 0., event.touch_phase);
                                ui.result(result, cx);
                                cx.notify();
                            }
                            return;
                        };
                        let bypass=ui.settings.settings.terminal.as_ref().and_then(|t|t.mouse_bypass_modifiers).unwrap_or(mouse_bindings::SHIFT);
                        let action=mouse_bindings::lookup(&ui.mouse_bindings,button,pointer::modifier_mask(ui.touch.wheel_modifiers(id, event.modifiers, false)),bypass);
                        let Some(action)=action else {return};
                        if !matches!((button,action),(4,"scroll_up")|(5,"scroll_down")) {
                            let action=action.to_owned();
                            ui.pane=Some(id);
                            let result=ui.run_wheel_binding(id,&action,event,cx);
                            ui.result(result,cx);
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        let result = ui.scroll_history(id, event);
                        ui.result(result, cx);
                        cx.notify();
                    }));
                // Cmd+B and folding keep this pane's last complete content
                // until its own reflow or repaint is ready.
                // A moving sheet can likewise keep the content from
                // before its server reflow (`expansion::Reflows`).
                let held = old.is_none()
                    .then(|| self.held_panes.shown(id).or_else(|| self.expansion.held(id)))
                    .flatten();
                // Kept content draws with the images, caret and scroll taken
                // with it, never the live terminal's resized grid (`frame_view`).
                let held_view = held.map(|(frame, _)| self.frame_views.of(id, frame).unwrap_or_default());
                let drawn = held.map(|(frame, _)| frame)
                    .or_else(|| self.frames.get(&id))
                    .or_else(|| self.tab_previews.get(&id))
                    .or_else(|| pane_drag::carried_frame(self.geometry.as_ref(), self.arriving.as_ref(), id));
                if let Some(frame) = drawn {
                    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                    if opacity.is_some() && active_flight.is_none() {
                        let live = self.frames.get(&id).is_some_and(|f| Rc::ptr_eq(f, frame));
                        terminal_bench::note_transition_pane(id, frame, old.is_some(), live);
                    }
                    let shift_rows = held_view.as_ref().map_or_else(
                        || self.mirrors.get(&id).map_or(0., |m| m.scroll - m.scroll.ceil()),
                        |view| view.scroll_fraction,
                    ) - self.pull_rows(id);
                    // Where text composes: the caret of the content drawn.
                    let caret = match &held_view {
                        Some(view) => frame_view::caret(frame, view.cursor),
                        None => composition_cursor(frame, self.mirrors.get(&id)),
                    };
                    let content_insets = self.terminal_content_insets(meta);
                    let inset = |i: usize| px(content_insets[i] * scale);
                    // Server insets start at the outer pane edge. GPUI positions
                    // absolute children inside the border.
                    let layout_inset = |i: usize| inset(i) - px(if borders[i] { 1. } else { 0. });
                    if focused && self.terminal_takes_text() {
                        // Claude Code and other TUIs hide the terminal cursor:
                        // compose where it is anyway, as the sparks do.
                        let [col, row] = caret.unwrap_or_default().map(f32::from);
                        let pos = point(
                            inset(0) + px(col * cell[0] * scale),
                            inset(1) + px((row + shift_rows) * cell[1] * scale),
                        );
                        self.composition.cursor = Some(Bounds::new(
                            pos + point(
                                px(ox + (x - area[0]) * scale),
                                px(self.tab_bar_height() + oy + (y - area[1]) * scale),
                            ),
                            size(px(cell[0] * scale), px(cell[1] * scale)),
                        ));
                    }
                    let origin = point(
                        px(ox + (x - area[0]) * scale) + inset(0),
                        px(self.tab_bar_height() + oy + (y - area[1]) * scale) + inset(1),
                    );
                    let surface = pointer::Surface {
                        id,
                        origin: origin + point(px(0.), px(shift_rows * cell[1] * scale)),
                        scale,
                        cell,
                    };
                    // A captured drag follows its pane as it scrolls or zooms.
                    if let Some(capture) = &mut self.pointer_capture
                        && old.is_none()
                        && capture.surface.id == surface.id
                    {
                        capture.surface = surface;
                    }
                    if focused && old.is_none() {
                        self.touch_selection.surface = Some(surface);
                    }
                    let mut fx = if focused {
                        // Graffitty projects the wave around the full sheet in canvas
                        // coordinates. Dock and tab insets reserve space inside that sheet.
                        let viewport = window.viewport_size();
                        let sheet_rect = [
                            -x - f32::from(inset(0)) / scale,
                            -y - f32::from(inset(1)) / scale,
                            f32::from(viewport.width),
                            f32::from(viewport.height),
                        ];
                        self.decorations.frame(id, frame, cell, sheet_rect, &self.settings.settings, meta["font_metrics"]["thickness"].as_f64().unwrap_or(1.) as f32)
                    } else {
                        Default::default()
                    };
                    if focused {
                        self.decorations.projection = Some(([f32::from(origin.x), f32::from(origin.y)-self.tab_bar_height()],scale));
                        world_light = fx.take_world_light(self.decorations.projection);
                        spark_overlay = fx.spark_overlay(self.decorations.projection);
                        if active_flight.is_none() {
                            sheet_warp = fx.take_sheet_warp(origin, scale);
                        }
                    }
                    let bell_tint = self.bell_flashes.get(&id).and_then(bell::Flash::tint);
                    if fx.active || bell_tint.is_some() {
                        window.request_animation_frame();
                    }
                    // The terminal blink: the focused cursor and SGR 5 text.
                    let (mut look, period) = terminal::Look::new(self.settings.settings.terminal.as_ref());
                    // Flat 3D decodes the capture as a single ink texture.
                    look.linear_dim = !self.terminal_world().has_3d_wall();
                    let cursor_blinks = focused && look.cursor_blinks(&frame);
                    let text_blinks = terminal_runs::blinking(&frame);
                    let (cursor_on, text_on, next) = terminal::blink_phases(
                        frame_time.saturating_duration_since(self.cursor_epoch).as_secs_f32(),
                        frame_time.saturating_duration_since(self.text_epoch).as_secs_f32(),
                        period,
                    );
                    // Show the preview cursor until the first live scene starts its blink.
                    look.cursor_on = !cursor_blinks || cursor_on || !self.mirrors.contains_key(&id);
                    look.text_on = !text_blinks || text_on;
                    // Scripted frames show only the selected live cursor as active.
                    // Input, IME and PTY focus still follow the native window.
                    let ink_focused = terminal::paint_focus(header_focused, focused, window.is_window_active(), self.launch_options.recording);
                    let ink_lens = self.ink_lens(window, dock_shift);
                    if old.is_none() {
                        // Keep the same title overlap when this grid becomes flight ink.
                        let overlap = (band - f32::from(inset(1))).max(0.);
                        self.painted_ink.insert(id, (ink_focused, look, overlap, ink_lens));
                    }
                    let touch_scroll = self.touch_scroll_surface();
                    if (cursor_blinks && ink_focused) || text_blinks {
                        terminal::wake_for_blink(next, cx);
                    }
                    // A hovered link is found on the live grid: kept content shows none.
                    let frame = match &held_view {
                        Some(_) => frame.clone(),
                        None => link_hover::underlined(id, frame.clone(), hovered_link.as_ref()),
                    };
                    let graphics_layers = match &held_view {
                        Some(view) => view.graphics.clone(),
                        None => self.graphics.layers.get(&id).cloned(),
                    };
                    let graphics_plane = (self.terminal_world().has_3d_wall()
                        && old.is_none()
                        && graphics_layers.as_ref().is_some_and(|l| !l.is_empty())
                        && self.effect_allows("camera.tilt"))
                    .then(|| {
                        use graffitty_scene_core::glam::{Vec2, Vec3};
                        let vp = window.viewport_size();
                        let canvas_size = Vec2::new(
                            f32::from(vp.width),
                            (f32::from(vp.height) - self.chrome_height()).max(1.),
                        )
                        .max(Vec2::ONE);
                        let flat_world::WallPose { tilt, zoom, frame, .. } = self.wall_pose(canvas_size, dock_shift);
                        let frame = frame.unwrap_or_else(|| flat_world::lean_frame_shifted(canvas_size, tilt, dock_shift));
                        let (extent, _) = flat_world::wall_extent(canvas_size);
                        let grid_canvas = Vec2::new(
                            f32::from(origin.x),
                            f32::from(origin.y) - self.tab_bar_height(),
                        );
                        let plane_origin = flat_world::wall_point(canvas_size, grid_canvas);
                        let pixel_u = Vec3::new(extent.x / canvas_size.x, 0., 0.);
                        let pixel_v = Vec3::new(0., -extent.y / canvas_size.y, 0.);
                        let grid_size = Vec2::new(
                            (w * scale - f32::from(inset(0) + inset(2))).max(1.),
                            (h * scale - f32::from(inset(1) + inset(3))).max(1.),
                        );
                        let cam_cfg = self.settings.settings.effects.as_ref().and_then(|e| e.camera.as_ref());
                        let lift = cam_cfg.and_then(|c| c.graphics_plane_lift).unwrap_or(0.20) as f32;
                        let lean_scale = cam_cfg.and_then(|c| c.graphics_plane_tilt_scale).unwrap_or(2.0) as f32;
                        graphics::plane_projection(
                            plane_origin,
                            pixel_u,
                            pixel_v,
                            grid_size,
                            frame.transform.translation,
                            tilt,
                            lift,
                            lean_scale,
                            zoom,
                        )
                    })
                    .flatten();
                    let cell_decorations = match held {
                        Some((_, decorations)) => decorations.cloned(),
                        // Push/Pull keeps outgoing panes subscribed. Their underline
                        // styles, colours and overlines belong to the live grid too.
                        None => self.terminal_decorations.get(&id).cloned(),
                    };
                    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                    if opacity.is_some() && held.is_none() && active_flight.is_none()
                        && let Some(styles) = self.terminal_decorations.get(&id)
                        && !styles.is_empty()
                    {
                        assert!(cell_decorations.as_ref().is_some_and(|d| Rc::ptr_eq(d, styles)),
                            "live tab lost terminal decorations for pane {id}");
                    }
                    pane = pane.child(
                        surface
                            .events(div(), cx)
                            .cursor(self.terminal_cursor(id))
                            .child(touch_scroll)
                            .absolute()
                            .left(layout_inset(0))
                            .top(layout_inset(1))
                            .right(layout_inset(2))
                            .bottom(layout_inset(3))
                            .when(!cfg!(retained_ink) || terminal::bench_direct_text(), |d| d.overflow_hidden())
                            .when(tiled && old.is_none() && self.held_panes.fill_edges(id, self.tile_slide.is_some()), |surface| {
                                // A delayed repaint can still show the previous grid.
                                // Measure the moving edges against the target one.
                                let live = self.frames.get(&id).unwrap_or(&frame);
                                let grid = graffitty_workspace_core::slide_content::Grid { columns: live.columns, rows: live.rows };
                                let extent = grid.background_extent(cell, [shown_w - w, shown_h - h]);
                                surface.child(dock_slide::edge_fill(frame.clone(), cell, scale, shift_rows, extent))
                            })
                            .child(if landing.is_some() && landing_sheet && !covered {
                                div().size_full().overflow_hidden()
                                    .children(active_flight.and_then(|f| f.cell_backing(id))).into_any_element()
                            } else { terminal::surface_with_decorations(
                                workspace,
                                origin,
                                shift_rows,
                                // Nothing of the terminal shows under the composition.
                                match caret
                                    .filter(|_| focused && !self.composition.text.is_empty())
                                {
                                    Some(at) => Rc::new(self.composition.uncover(&frame, at)),
                                    None => frame.clone(),
                                },
                                fx,
                                graphics_layers,
                                graphics_plane,
                                cell,
                                ink_lens,
                                self.pane_fill,
                                bell_tint,
                                meta["font_metrics"]["baseline"].as_f64().map(|b| b as f32),
                                meta["font_metrics"]["thickness"].as_f64().unwrap_or(1.) as f32,
                                self.fonts.clone(),
                                scale,
                                ink_focused,
                                look,
                                cell_decorations,
                            ).into_any_element() }),
                    );
                    if focused
                        && !self.composition.text.is_empty()
                        && let Some([ref col, ref row]) = caret
                    {
                        pane = pane.child(self.preedit(
                            point(
                                layout_inset(0) + px(*col as f32 * cell[0] * scale),
                                layout_inset(1) + px((*row as f32 + shift_rows) * cell[1] * scale),
                            ),
                            frame.columns.saturating_sub(*col),
                            &frame,
                            [cell[0] * scale, cell[1] * scale],
                            meta["font_metrics"]["baseline"].as_f64().map(|b| b as f32 * scale),
                            scale,
                            window,
                        ));
                    }
                } else if id >= pane_id::CHROMIUM_BASE {
                    // Graffitty draws the chrome across the whole pane, over the 1
                    // pt seam border a tiled neighbour adds.
                    let chrome_width = w * scale;
                    if !presenting {
                        pane = pane.child(div().h(px(pane_header::HEIGHT * scale))).child(
                            div()
                                .flex_none()
                                .w(px(chrome_width))
                                .ml(px(-f32::from(borders[0])))
                                .child(self.browser_bar(id, chrome_width, scale, window, cx)),
                        );
                    }
                    let (header_h, bar_h) = graffitty_client_core::chromium_presentation::effective_chrome_heights(
                        presenting,
                        pane_header::HEIGHT,
                        self.browser_chrome_height(id),
                    );
                    let chrome = (header_h + bar_h) * scale;
                    let page_inset = graffitty_client_core::chromium_presentation::effective_page_inset(
                        presenting,
                        PAGE_INSET,
                    );
                    let [_, _, page_w, page_h] = self.expansion.destination(id, base);
                    let height = (page_h * scale - chrome).max(0.) * window.scale_factor();
                    if old.is_none() {
                        let page = Bounds::new(
                            point(px(ox + (x - area[0]) * scale + page_inset * scale), px(self.tab_bar_height() + oy + (y - area[1]) * scale + chrome)),
                            size(px((w * scale - 2. * page_inset * scale).max(0.)), px((h * scale - chrome).max(0.))),
                        );
                        let paused = self.browser_stream_paused(id, page, window, cx);
                        let extent = [(page_w - 2. * page_inset).max(0.), (page_h - chrome / scale).max(0.)];
                        let demand = graffitty_client_core::chromium_presentation::stream_demand(extent, height);
                        let resolved = if paused { 0 } else { self.browser_stream_height(id, demand, cx) };
                        let part = if paused { None } else { self.browser_visible_part(id, page, resolved, window) };
                        video_viewports.insert(id, StreamView { height: resolved, part });
                        browser_extents.insert(id, extent);
                    }
                    let inset = page_inset * scale;
                    let pane_origin = point(
                        px(ox + (x - area[0]) * scale),
                        px(self.tab_bar_height() + oy + (y - area[1]) * scale),
                    );
                    let origin = point(
                        pane_origin.x + px(inset),
                        pane_origin.y + px(chrome),
                    );
                    let clip = (
                        Bounds::new(
                            pane_origin,
                            size(px(w * scale), px(h * scale)),
                        ),
                        px(self.pane_radius * scale),
                    );
                    pane = pane.child(self.browser_surface(
                        id,
                        self.browsers.get(&id).cloned(),
                        None,
                        origin,
                        [(w * scale - 2. * inset).max(1.), (h * scale - chrome).max(1.)],
                        inset - f32::from(borders[0]),
                        clip,
                        scale,
                        cx,
                    ).child(self.touch_page_surface()));
                    if !presenting {
                        pane = pane.children(self.browser_info_line(id, chrome, w * scale, scale, window));
                    }
                    if let Some(find) = self.find_bar(id, chrome, w * scale, scale, window, cx) {
                        pane = pane.child(find);
                    }
                    if presenting && old.is_none() {
                        let pane_size = [w * scale, h * scale];
                        let progress = self.browser_presentation.pill_progress(id, window);
                        pane = pane
                            .child(self.browser_presentation_bounds_tracker(id))
                            .children(self.browser_presentation_pill(id, w * scale, scale, progress, cx))
                            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                                let at = ui.unproject_wall(e.position);
                                let local = [
                                    f32::from(at.x - pane_origin.x),
                                    f32::from(at.y - pane_origin.y),
                                ];
                                ui.browser_presentation_pointer_moved(id, local, pane_size, cx);
                            }))
                            .on_hover(cx.listener(move |ui, inside: &bool, _, cx| {
                                if !*inside {
                                    ui.browser_presentation_pointer_left(id, cx);
                                }
                            }));
                    }
                }
                if id < pane_id::CHROMIUM_BASE {
                    pane = pane.children(self.title_shade(id, band, f32::from(borders[1]), w * scale, scale, window));
                }
                // The projected header can overlap terminal rows in Overview. Give its
                // visible controls the hit priority they have in the reference frontend.
                // WorkspacePane._edge_at: a header button is never a resize edge.
                let mut button_holes: Vec<[f32; 4]> = if presenting {
                    Vec::new()
                } else {
                    header_layout
                        .as_ref()
                        .map_or_else(Vec::new, |layout| layout.button_holes(header_left, header_scale))
                };
                // Keep the painted header under the glass. Its blocker also
                // blocks desktop hover, so mirror hover above it for reveal.
                let covered_header = (covered && old.is_none() && !presenting).then(|| {
                    let expand = header_layout.as_ref().and_then(|layout| layout.covered_expand(header_left, header_scale));
                    div()
                        .id(("covered-header", id))
                        .absolute()
                        .left(px(ox + (x - area[0]) * scale))
                        .top(px(oy + (y - area[1]) * scale))
                        .w(px(shown_w * scale))
                        .h(px((pane_header::HEIGHT * header_scale).min(shown_h * scale)))
                        .overflow_hidden()
                        .on_hover(cx.listener(move |ui, &inside, win, cx| ui.header_hover(id, inside, win, cx)))
                        .children(expand.map(|[bx, by, bw, bh]| {
                            div()
                                .id(("covered-expand", id))
                                .absolute()
                                .left(px(bx))
                                .top(px(by))
                                .w(px(bw))
                                .h(px(bh))
                                .cursor_pointer()
                                .when(self.touch.enabled, |d| d.child(self.touch_control_surface()))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    let result = ui.expand_pane(id);
                                    ui.result(result, cx);
                                    cx.notify();
                                }))
                        }))
                        .into_any_element()
                });
                if !presenting {
                    // Header icons rasterize for this display (mod_panel.rs `header_icon`).
                    self.mod_panels.borrow().header_display_scale.set(window.scale_factor());
                    pane = pane.child(self.pane_header(id, &key, title_ink, header_layout, scale, header_scale, header_left, borders, cx));
                }
                // TerminalWorld._build_ink_view: the glass behind a translucent pane.
                let glass = [ox + (x - area[0]) * scale, oy + (y - area[1]) * scale, w * scale, h * scale];
                if landing.is_some() && !landing_sheet && !covered { continue; }
                if let Some(&(_, depth, sheet_cover)) = sheet_glass.iter().find(|(sheet, ..)| *sheet == id) {
                    // A moved Expand: the covered tiles below, then each sheet
                    // in its own filter (the old one frosts, the new one clears).
                    if !behind.is_empty() {
                        layer = layer.child(expansion::background(std::mem::take(&mut behind), blur, true, sheet_center, camera.scale, cover, self.pane_fill));
                    }
                    if focus == Some(id) && let Some(glow) = raised_glow.take() {
                        layer = layer.child(glow);
                    }
                    layer = layer.children(self.pane_glass(glass, self.pane_radius * scale));
                    let mut sheet = Vec::new();
                    if let Some(panel) = panel { sheet.push(panel.paint(workspace, self.terminal_world()).into_any_element()); }
                    sheet.push(pane.into_any_element());
                    if covered { sheet.push(sheet_rect(visual).occlude().into_any_element()); }
                    sheet.extend(covered_header);
                    layer = layer.child(expansion::background(sheet, depth, true, sheet_center, camera.scale, sheet_cover, self.pane_fill));
                } else if covered || (typing_depth && Some(id) != typing) {
                    // A backdrop inside the filter texture samples only that
                    // capture, not the world. Keep the world glass outside it.
                    layer = layer.children(self.pane_glass(glass, self.pane_radius * scale));
                    if let Some(panel) = panel { behind.push(panel.paint(workspace, self.terminal_world()).into_any_element()); }
                    behind.push(pane.into_any_element());
                    // Filtering changes pixels only. Block the original sibling hitboxes too.
                    if covered { behind.push(sheet_rect(visual).occlude().into_any_element()); }
                    behind.extend(covered_header);
                } else {
                    if !behind.is_empty() && (expanded == Some(id) || typing_depth) {
                        layer = layer.child(expansion::background(std::mem::take(&mut behind), blur, expanded.is_some(), sheet_center, camera.scale, cover, self.pane_fill));
                    }
                    if focus == Some(id) && let Some(glow) = raised_glow.take() {
                        layer = layer.child(glow);
                    }
                    layer = layer.children(self.pane_glass(glass, self.pane_radius * scale));
                    if let Some(panel) = panel { layer = layer.child(panel.paint(workspace, self.terminal_world())); }
                    layer = layer.child(pane);
                }
                // Graffitty resizes a floating pane from every edge; touch reaches outside
                // it.
                let (left, top) = (ox + (x - area[0]) * scale, oy + (y - area[1]) * scale);
                let own_buttons = button_holes.len();
                if !tiled && old.is_none() {
                    // The bands reach past the pane, but not over a button
                    // another pane still shows there.
                    let body = [left, top, w * scale, h * scale];
                    button_holes.extend(lower_buttons.iter()
                        .flat_map(|&button| pane_drag::carve(button, &[body]))
                        .map(|[bx, by, bw, bh]| [bx - left, by - top, bw, bh]));
                    let mut pieces = pane_drag::band_pieces([left, top], [w * scale, h * scale], scale, self.touch.enabled,
                        self.resize_glow(id, scale, window), &button_holes);
                    if presenting {
                        pane_drag::reserve_presentation_top(&mut pieces, top, h * scale, self.touch.enabled);
                    }
                    if graph_editable && !self.graph.open {
                        self.graph.resize_regions.extend(pieces.iter().map(|(rect, _)| *rect));
                    }
                    // Touch gives every band its own touch surface.
                    if self.touch.enabled {
                        for ([bx, by, bw, bh], edges) in pieces {
                            let handle = div().absolute().left(px(bx)).top(px(by)).w(px(bw)).h(px(bh))
                                .cursor(pane_drag::resize_cursor(edges));
                            layer = layer.child(self.geometry_handle(handle, pane_drag::Handle::Size(key.clone(), edges), scale, cx));
                        }
                    } else if !pieces.is_empty() {
                        layer = layer.child(self.resize_band_element(pieces, key.clone(), scale, cx));
                    }
                }
                lower_buttons.extend(button_holes[..own_buttons].iter().map(|&[bx, by, bw, bh]| [left + bx, top + by, bw, bh]));
                #[cfg(native_metal)]
                if blur_radius > 0.45 {
                    layer = layer.child(sheet_rect(visual)
                        .rounded(px(self.pane_radius * scale))
                        .bg(gpui::depth_blur_fill(blur_radius)));
                }
            }
            if !behind.is_empty() {
                layer = layer.child(expansion::background(behind, blur, expanded.is_some(), sheet_center, camera.scale, cover, self.pane_fill));
            }
            if layered_transition {
                let (layer_strips, layer_fade, layer_rects) = match (old, leaving.as_ref(), leaving_strips.as_ref()) {
                    (Some(old), Some(tab), Some(shown)) => (shown.clone(), old.strip_fade, &tab.rects),
                    _ => (strips.clone(), self.painted_strip_fade, &self.pane_rects),
                };
                let mut layer_strips = layer_strips;
                layer_strips.retain(|(key, ..)| !pane_id::parse(key).is_some_and(|id| self.is_browser_presenting(id)));
                if landing.is_some() && !landing_sheet { layer_strips.retain(|(key, ..)| self.covered_tile(key)); }
                if !layer_strips.is_empty() && layer_fade > 0. {
                    let layer_strips = if ratio != 1. {
                        layer_strips
                            .into_iter()
                            .map(|(k, f, [sx, sy, sw, sh], alpha)| {
                                (
                                    k,
                                    f,
                                    [
                                        center[0] + (sx - center[0]) * ratio,
                                        center[1] + (sy - center[1]) * ratio,
                                        sw * ratio,
                                        sh * ratio,
                                    ],
                                    alpha,
                                )
                            })
                            .collect()
                    } else {
                        layer_strips
                    };
                    layer = layer.child(self.pane_strips_layer(
                        window,
                        area,
                        (scale, ox, oy),
                        layer_rects,
                        layer_strips,
                        layer_fade,
                        false,
                        blur,
                        |key| expanded.is_some() && pane_id::parse(key) != expanded
                            && layout.enabled && layout.window(key).is_some_and(|w| w.in_main()),
                        cx,
                    ));
                }
            }
            // Graffitty cross-fades the tabs: the departing one at 1 - phase,
            // the arriving one at phase. Each component fades live with its
            // tab; the window background stays visible.
            let layer = match opacity {
                Some(alpha) if alpha <= 0. => div(),
                Some(alpha) => layer.opacity(alpha),
                None => layer,
            };
            #[cfg(not(native_metal))]
            let layer = {
                let blur = session_transition::ArrivalZoom { ratio: 1., opacity: 1., center: Some(center), blur: blur_radius };
                let blurred = active_flight.is_none() && graffitty_scene_core::depth_blur::depth_blur_active(blur_radius);
                session_transition::zoomed(blurred.then_some(blur), layer)
            };
            match active_flight {
                // Fly Away's arrival zooms and fades in as one image (TabDepthMotion);
                // its graph zooms and fades with it, unblurred, over its blurred outlines
                // and behind the panes (TabTransition2D z -1 tree order).
                Some(frame) if frame.show_live && old.is_none() => {
                    world = world.children(sharp_indicators.take()).children(sharp_graph.take()).child(frame.zoom(layer, center));
                }
                // Fly Away and In's arriving outlines, then graph, fade in beneath the
                // covered sheet and the flying letters (painted last).
                // On an authored world they ride the wall their letters land on.
                Some(frame) if landing.is_some() => match frame.arrival_wall().filter(|_| old.is_none()) {
                    Some(wall) => world = world.child(wall.element(div().absolute().size_full()
                        .children(sharp_indicators.take()).children(sharp_graph.take())
                        .child(session_transition::zoomed(landing, layer)))),
                    None => world = world.children(sharp_indicators.take()).children(sharp_graph.take())
                        .child(session_transition::zoomed(landing, layer)),
                },
                Some(frame) => match frame.arrival_wall().filter(|_| old.is_none()) {
                    Some(wall) => world = world.child(wall.element(div().absolute().size_full()
                        .children(sharp_indicators.take()).children(sharp_graph.take()))),
                    None => world = world.children(sharp_indicators.take()).children(sharp_graph.take()),
                },
                None => world = world.children(sharp_indicators.take()).children(sharp_graph.take()).child(layer),
            }
            if old.is_some() {
                continue;
            }
            let (rearranged, incoming) = self.pane_drop_preview_rects();
            for rect in rearranged {
                world = world.child(
                    sheet_rect(rect)
                        .rounded(px(8. * scale))
                        .bg(Rgba { a: 0.10, ..rgb(0xa5d9c5) })
                        .border(px(2. * scale))
                        .border_color(rgb(0xa5d9c5)),
                );
            }
            for rect in incoming {
                world = world.child(
                    sheet_rect(rect)
                        .rounded(px(8. * scale))
                        .bg(Rgba { a: 0.24, ..rgb(0x80bdff) })
                        .border(px(4. * scale))
                        .border_color(rgb(0x80bdff)),
                );
            }
            // WorkspaceView.dividers_at: no grips while a pane moves.
            let moving = self.geometry.as_ref().is_some_and(pane_drag::Drag::moves_pane);
            if layout.enabled && !moving {
                let dividers = layout.dividers(area);
                let touch = self.touch.enabled;
                // WorkspaceView.dividers_at: the header wins over a grip.
                let pieces = |rect: [f32; 4]| pane_drag::carve(
                    [ox + (rect[0] - area[0]) * scale, oy + (rect[1] - area[1]) * scale, rect[2] * scale, rect[3] * scale],
                    &headers,
                );
                // Over the gaps as shown: a dock slide maps them with the tiles.
                let place = |piece: [f32; 4]| {
                    let [x, y, w, h] = self.shown_grip(piece, area, (scale, ox, oy));
                    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
                };
                for divider in &dividers {
                    let horizontal =
                        divider.axis == graffitty_workspace_core::tiling::Axis::Horizontal;
                    for piece in pieces(pane_drag::divider_hit(divider, scale, touch)) {
                        let handle = place(piece)
                            .when(horizontal, |d| d.cursor_col_resize())
                            .when(!horizontal, |d| d.cursor_row_resize());
                        world = world.child(self.geometry_handle(
                            handle,
                            pane_drag::Handle::Divider(divider.clone()),
                            scale,
                            cx,
                        ));
                    }
                }
                for (rect, nwse, column) in pane_drag::divider_crossings(&dividers, scale, touch) {
                    for piece in pieces(rect) {
                        let handle = place(piece).cursor(if nwse {
                            CursorStyle::ResizeUpLeftDownRight
                        } else {
                            CursorStyle::ResizeUpRightDownLeft
                        });
                        world = world.child(self.geometry_handle(
                            handle,
                            pane_drag::Handle::Divider(column.clone()),
                            scale,
                            cx,
                        ));
                    }
                }
            }
        }
        drop(layers_trace);
        if self.empty_slot.is_some() && let Some(area) = self.canvas_area() {
            let (scale, x, y) = self.sheet_projection(window, area);
            let main = self.fit_projection(window, area, framing::FrameMode::Main);
            self.painted_area = area;
            self.painted_navigation_zoom = self.deliberate_scale(window, area);
            self.zoomed_out.set(graffitty_scene_core::main_detent::zoomed_out(scale, main.0));
            self.painted_indicators = graffitty_workspace_core::navigation::main_boundary_visible(
                [x, y, area[2] * scale, area[3] * scale],
                [main.1, main.2, area[2] * main.0, area[3] * main.0],
            );
            if self.painted_indicators && !layered_transition {
                world = world.child(framing::main_view_outline(
                    Bounds::new(point(px(x), px(y)), size(px(area[2] * scale), px(area[3] * scale))),
                    scale, !self.terminal_world().has_3d_wall(),
                ));
            }
        }
        // Live carried panes from another window, clipped to this canvas and
        // drawn beneath `window_drop::hint` tiling outlines.
        if let Some(carried) = self.live_carried_panes(live_area.zip(live_projection), window, cx) {
            world = world.child(carried);
        }
        if let Some(shade) = self.sheet_shade() { world = world.child(shade); }
        if let Some(overlay) = spark_overlay { world = world.child(overlay); }
        if let Some(frame) = flight {
            world = frame.paint(world);
        }
        let resized = self.size_browser_pages(&browser_extents);
        self.result(resized, cx);
        self.sync_video_viewports(video_viewports);
        // The world, strips and graph form one workspace layer, held as a whole
        // inside `world.present` / `warp_canvas` (WorkspaceView: `canvas_root`).
        world = world.child(self.direct_touch_layer(cx));
        let strip_area = live_area;
        let enabled = strip_area.is_some()
            && self
                .settings
                .mods
                .get("pane-strip")
                .is_some_and(|s| s.enabled != Some(false));
        // Ask for CPU and memory only while a strip shows them. A moving view
        // can hide its strips for a moment, so only a settled one stops asking.
        let moving = layered_transition || self.glide.is_some() || self.fit_motion.is_some();
        self.strips_want_samples = enabled && (!strips.is_empty() || (moving && self.strips_want_samples));
        self.sync_resource_subscription(cx);
        if !layered_transition
            && let (Some(area), Some(proj)) = (strip_area, live_projection)
        {
            world = world.child(self.pane_strips(window, area, proj, strips, cx));
        }
        if handle_alpha > 0. && let Some(diagram) = &live_diagram {
            world = world.child(self.graph_handles(diagram, handle_alpha));
        }
        if graph_editable && let Some(diagram) = live_diagram {
            world = world.child(self.graph_diagram(window, diagram, graph_hit, cx));
        }
        let wall_3d = self.terminal_world().has_3d_wall();
        let flat_wave = if wall_3d {
            let origin = point(px(0.), px(self.tab_bar_height()));
            sheet_warp.take().map(|w| w.to_flat_wave(origin))
        } else {
            None
        };
        let wall = self.flat_wall(window, dock_shift, flat_wave);
        if self.flat_lens.active(frame_now) {
            window.request_animation_frame();
        }
        // When the 3D wall pass runs (always on Flat 3D, or on an external 3D
        // world while tilting/curving/blurring/waving), keep sparks/bolts on
        // the sheet and skip the outer scenery-shade pass so the workspace is
        // captured once and `flat_snapshot` keeps the clean pre-projection scene.
        let wall_owns_canvas = wall_3d && (scenery_shade.is_none() || !wall.at_rest());
        let world_canvas = if wall_owns_canvas {
            effects::warp_canvas(world.size_full().into_any_element(), None, world_light.take(), Some(wall))
        } else {
            world.size_full().into_any_element()
        };
        let presented = self.terminal_world().present(world_canvas, self.world_background(), wall, self.flat_snapshot.clone(), self.flat_surface.clone());
        // Attach workspace-level scroll/pan handlers outside `world.present` so
        // Cmd+wheel zoom and right/middle-drag pan still work from Flat 3D's
        // transparent outer `edge_margin` strip while panes inside remain unhit.
        let mut workspace = div().absolute().inset_0()
            .when(
                (scenery_shade.is_some() || self.world.is_scenery())
                    && !scenery_outside_workspace
                    && !full_window_scenery,
                |d| d.bg(self.world_background()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ui, e: &MouseDownEvent, w, cx| {
                    if cfg!(any(target_os = "android", target_os = "ios"))
                        && ui.on_canvas(e.position, w)
                        && ui.geometry.is_none()
                        && ui.graph.drag.is_none()
                        && ui.pane_at(e.position, w, cx).is_none()
                    {
                        ui.pan = Some((MouseButton::Left, e.position));
                    }
                }),
            )
            .on_scroll(cx.listener(Self::canvas_scroll))
            .child(match scenery_shade.filter(|_| !wall_owns_canvas) {
                Some(shade) => effects::warp_scenery_canvas(presented, sheet_warp, world_light, shade, self.flat_snapshot.clone()),
                None => effects::warp_canvas(presented, sheet_warp, world_light, None),
            });
        for button in [MouseButton::Middle, MouseButton::Right] {
            workspace = workspace.on_mouse_down(
                button,
                cx.listener(move |ui, e: &MouseDownEvent, w, _| {
                    if ui.on_canvas(e.position, w) && !ui.switching_camera() {
                        ui.pan = Some((button, e.position));
                    }
                }),
            );
        }
        self.touch.menu_bounds.set(None);
        self.sync_touch_selection(window, wall);
        let scaled_backdrop = if scenery_outside_workspace || full_window_scenery {
            rgba(0)
        } else {
            self.world_background()
        };
        let mut body = div()
            .relative()
            .flex_1()
            .w_full()
            .mb(px(self.key_strip_reserve()))
            .overflow_hidden()
            .when(scenery_outside_workspace && !full_window_scenery, |d| d.bg(self.world_background()))
            .children(body_landscape)
            // The world fills its dock gaps with its backdrop; mid-slide they keep only that.
            .child(dock_slide::scaled(workspace_shown, scaled_backdrop, workspace))
            // Under the docks and menus, so what they show there keeps its clicks.
            .children(self.gap_drag_area());
        let (insets, travel) = match visual {
            // A sidebar folds in place: the bands and status line span
            // between the edges on screen; nothing slides off.
            Some(visual) if fold => (visual, [0.; 4]),
            Some(visual) => (shown, std::array::from_fn(|i| shown[i] - visual[i])),
            None => (insets, [0.; 4]),
        };
        let dock = self.dock_columns(insets, travel, window, cx);
        let gap = self.docks.gap;
        // The bar's own margins grow with it, so the mod keeps its height.
        let status_scale = self.docks.status_scale;
        let (status_near, status_far) = (px(2. * status_scale + 1.), px(2. * status_scale));
        let status_width = f32::from(window.viewport_size().width) - insets[0] - insets[1] - 2. * gap;
        let status = div()
            .occlude()
            .absolute()
            .left(px(insets[0] + gap))
            .right(px(insets[1] + gap))
            .when(self.docks.status_top, |d| d.top(px(gap + self.docks.status_offset(insets) - travel[2])))
            .when(!self.docks.status_top, |d| d.bottom(px(gap + self.docks.status_offset(insets) - travel[3])))
            // The painted shell extends one pixel toward the workspace.
            .h(px(self.docks.status_height + 1.))
            .when(status_width >= 80. * status_scale, |bar| bar.px(px(4. * status_scale)))
            .pt(if self.docks.status_top { status_far } else { status_near })
            .pb(if self.docks.status_top { status_near } else { status_far })
            .when_else(
                dock::BACKDROP_BLUR,
                |bar| {
                    let color = self.docked_surface("status-line");
                    let blur = self.panel_blur("status-line", color, window.scale_factor());
                    bar.child(dock::status_surface(color, blur, self.docks.status_top))
                },
                |bar| bar.rounded_md().bg(self.docked_surface("status-line")),
            )
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, cx.listener(|ui, e: &MouseDownEvent, _, cx| ui.press_status_line(e.position, cx)))
            .child(self.measure_status_line())
            .child(self.status_touch_target(cx))
            .child(self.script_panel(2, false, false, None, window, cx));
        let floating = self.floating_layer(travel != [0.; 4], window, cx);
        body = body
            .child(dock)
            .when(self.docks.status_line_drawn(visual.is_some()), |d| {
                d.child(div().absolute().inset_0().when(visual.is_some(), |d| d.overflow_hidden()).child(status))
            })
            .children(floating);
        // DockVisibilityTransition stops the mouse until the docks settle,
        // except a zoom over the workspace between them.
        if let Some(visual) = visual {
            let size = window.viewport_size();
            let frame = [0., self.tab_bar_height(), f32::from(size.width), f32::from(size.height) - self.chrome_height()];
            body = body.child(div().absolute().inset_0().occlude().on_scroll(cx.listener(
                move |ui, event: &ScrollEvent, w, cx| ui.on_slide_scroll(event, slide_held, frame, visual, w, cx),
            )));
        }
        if let Some(bar) = self.scroll_bar(cx) {
            body = body.child(bar);
        }
        if self.sidebar {
            let language = graffitty_client_core::localization::effective(
                None,
                self.settings.settings.language.as_deref().unwrap_or("auto"),
            );
            let title =
                graffitty_client_core::localization::text(language, "Sessions").into_owned();
            let mut panel = div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(240.))
                .p(px(10.))
                .bg(rgb(0x20242c))
                .child(title);
            for row in self.sessions.as_array().into_iter().flatten() {
                let Some(key) = row["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let name = row["name"].as_str().unwrap_or(&key).to_owned();
                panel = panel.child(
                    div()
                        .id(SharedString::from(key.clone()))
                        .p(px(6.))
                        .cursor_pointer()
                        .when(key == self.workspace, |d| d.bg(rgb(0x394150)))
                        .child(name)
                        .on_click(cx.listener(move |ui, _, _, cx| {
                            let r = ui.request(json!({"type":"session_switch","name":key}));
                            ui.result(r, cx);
                        })),
                );
            }
            body = body.child(panel);
        }
        let inline_history = self.history_open() && !self.queue_windowed();
        if self.graph.open && !inline_history {
            body = body.child(self.graph_panel(cx));
        }
        self.check_tab_menu_viewport(window);
        self.sync_queue_window(window, cx);
        self.sync_checkpoint_window(window, cx);
        self.sync_key_window(window, cx);
        if self.palette.open {
            body = body.child(self.palette_panel(window, cx));
        }
        if owner_window {
            if self.pending_close.is_some() {
                let button = if self.close_state.server_selected {
                    &self.kill_server_focus
                } else if self.confirm_selected {
                    &self.confirm_close_focus
                } else {
                    &self.cancel_close_focus
                };
                window.focus(button, cx);
            } else if self.kill_server_focus.is_focused(window) || self.cancel_close_focus.is_focused(window)
                || self.confirm_close_focus.is_focused(window)
                || (!self.docks.panel_visible(dock::MESSAGES) && self.message_focus.is_focused(window))
            {
                window.focus(&self.focus, cx);
            }
        }
        // A three-finger swipe slides the tab bar, workspace and docks
        // together; menus and floating controls stay put.
        let swipe = self.remote_slide(window, cx);
        if guest {
            let bar = bar.when_some(
                tab_bar::selected_tab_backdrop(self.world_background(), false, false),
                |bar, fill| bar.bg(fill),
            );
            self.finish_mod_frame(window, cx);
            let body = body.children(self.empty_session_dialog_in(window, cx));
            return remote_swipe::guest(self.touch.compact, bar, body);
        }
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        terminal_bench::stage("overlays");
        let page_underlay = self.page_underlay();
        let swipe_width = f32::from(window.viewport_size().width);
        let terminal_context = commands::terminal_key_context_active(
            self.pane.is_some_and(|id| self.mirrors.contains_key(&id)),
            self.prefix,
            self.key_bindings.pending(),
            self.terminal_tool_mode().is_some(),
            commands::TerminalKeyOverlays {
                editor: self.editor.is_some(),
                palette: self.palette.open,
                tab_menu: self.tab_menu.open,
                close: self.pending_close.is_some() || self.close_state.failure.is_some(),
                checkpoint: self.checkpoint_embedded(),
                clipboard_consent: self.osc_clipboard.consent.is_some(),
                text_dialog: self.messages.dialog.is_some(),
                mod_dialog: self.has_modal_mod_overlay(),
                dictation: self.dictation.owns_keyboard(),
                inline_history: self.history_open() && !self.queue_windowed(),
                graph: self.graph.open
                    || self.graph.wire_menu.is_some()
                    || self.graph.reroute_menu.is_some()
                    || self.graph.port_choice.is_some(),
                popup_menu: commands::PopupMenuOverlays {
                    touch_menu: self.touch.menu.is_some(),
                    title_context: self.title_context.is_some(),
                    empty_context: self.empty_context.is_some(),
                    text_menu: self.text_menu_visible_in_window(cx),
                    link_menu: self.link_menu.is_some(),
                    browser_menu: self.menu_items().is_some(),
                    browser_toolbar_menu: self
                        .browser_toolbar_menu
                        .is_some_and(|(pane, _)| self.metadata.contains_key(&pane)),
                }
                .any(),
                empty_session_failed: self.empty_session.is_failed(),
            }
            .any(),
        );
        // On the window, not on the pane: a tab animation, a pane without its
        // first picture or a reconnect can skip the pane for a frame, and one
        // frame without a text input closes a phone's keyboard.
        self.terminal_typing = self.tab.is_some()
            || self.terminal_typing && self.remote_url.is_some()
                && (self.reconnecting || !self.workspace_topology_ready && !self.messages.server_lost());
        let terminal_input = (self.terminal_typing && self.terminal_takes_text()
            && self.pane.is_none_or(|id| id < pane_id::CHROMIUM_BASE))
            .then(|| self.terminal_input(cx));
        let covered = self.checkpoint_covers_workspace();
        let ground = Rgba { a: 1., ..self.world_background() };
        let desktop = div()
            .when(terminal_context, |root| root.key_context("Terminal"))
            .size_full()
            .flex()
            .flex_col()
            .child(framing::activity_listener(cx.weak_entity()))
            // First, so a focused page or field registered later wins.
            .children(terminal_input)
            .capture_key_down(cx.listener(|ui, e: &KeyDownEvent, _, cx| {
                if !e.is_held {
                    ui.note_main_activity(true, cx);
                }
            }))
            .on_mouse_move(cx.listener(|ui, e: &MouseMoveEvent, w, cx| {
                ui.touch_motion(e, w, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|ui, e: &MouseUpEvent, w, cx| {
                    ui.touch_release(e, w, cx);
                }),
            )
            .child(tab_bar::capture(cx))
            .child(pane_drag::capture(cx))
            .child(dock::capture(cx))
            .child(pointer::capture(cx))
            // TerminalHost._files_dropped: a drop anywhere in the window.
            .on_drop(cx.listener(|ui, paths: &ExternalPaths, _, cx| ui.drop_files(paths.paths().to_vec(), cx)))
            .track_focus(&self.focus)
            .when(!self.empty_session.is_failed(), |root| self.workspace_actions(root, cx))
            .on_key_down(cx.listener(|ui, e: &KeyDownEvent, window, cx| {
                ui.direct_touch.stop_fling();
                // Typing ends a touch selection's pill and handles.
                ui.touch_selection.close();
                let r = ui.key(
                    &e.keystroke,
                    if e.is_held {
                        input::KeyAction::Repeat
                    } else {
                        input::KeyAction::Press
                    },
                    window,
                    cx,
                );
                ui.result(r, cx);
            }))
            .on_key_up(cx.listener(|ui, e: &KeyUpEvent, window, cx| {
                let r = ui.key(&e.keystroke, input::KeyAction::Release, window, cx);
                ui.result(r, cx);
            }))
            .on_modifiers_changed(cx.listener(|ui, _: &ModifiersChangedEvent, _, cx| ui.link_modifiers_changed(cx)))
            .text_size(px(13.))
            .text_color(rgb(0xe4e7ed))
            .children(swipe_gap(swipe, swipe_width, page_underlay.is_some()).map(|[left, width]| {
                div().absolute().top_0().bottom_0().left(px(left)).w(px(width)).bg(self.world_background())
            }))
            // The checkpoint dialog hides the workspace: only it is drawn.
            .when(covered, |root| root.child(div().absolute().inset_0().bg(ground)))
            .children(wallpaper_layer.filter(|_| !covered))
            .children(page_underlay.filter(|_| !covered))
            .when_some(desktop_landscape.filter(|_| !covered), |root, layer| {
                // The scenery's ground slides with it, as the body's does.
                let underlay = div().absolute().inset_0().bg(self.world_background()).child(layer);
                root.child(remote_swipe::slid(swipe, underlay))
            })
            .when(!self.touch.compact && !covered, |root| {
                // The bar keeps its own ground mid-slide: the root paints none under it.
                let bar = bar.when_some(
                    tab_bar::selected_tab_backdrop(self.world_background(), full_window_scenery, false),
                    |bar, fill| bar.bg(fill),
                );
                root.child(remote_swipe::slid(swipe, bar))
            })
            .when(!covered, |root| root.child(remote_swipe::slid(swipe, body)))
            // Over the panes: beneath them the drop outlines would not show.
            .children(pane_drag::window_drop::hint(window, cx))
            // Dialog backdrops must occlude both the floating buttons and their raw hitboxes.
            .when(covered && self.touch.enabled, |root| root.child(self.raw_contacts(cx)))
            .when(!covered && (self.touch.enabled || touch::DESKTOP_MENU || self.dictation.shown() || self.touch.status_mic_held()), |root| {
                root.child(remote_swipe::slid(self.page_offset(), self.touch_layer(window, cx)))
            })
            .children(self.tab_touch_label(window))
            .when(inline_history, |root| root.child(self.history_panel(cx)))
            .when_some(self.log_viewer(window, cx), |root, viewer| root.child(viewer))
                .children(self.checkpoint_overlay())
                .when_some(self.menu_overlay(window, cx), |root, menu| root.child(menu))
                .when_some(self.browser_toolbar_menu_overlay(window, cx), |root, menu| root.child(menu))
                .when(self.tab_menu.open, |root| {
                    root.child(self.tab_menu_backdrop(cx))
                    .child(self.tab_menu_panel(window, cx).occlude())
                })
                .when_some(self.wire_overlay(window, cx), |root, menu| root.child(menu))
                .when_some(self.reroute_overlay(window, cx), |root, menu| root.child(menu))
                .when_some(self.history_choice_overlay(window, cx).filter(|_| !self.queue_windowed()), |root, menu| root.child(menu))
                .when_some(self.port_overlay(window, cx), |root, menu| root.child(menu))
                .when_some(self.link_overlay(window, cx), |root, menu| root.child(menu))
                .children(self.link_tooltip(window))
                .when_some(self.title_context, |root, (tab, at)| {
                    root.child(self.title_context_menu(tab, at, window, cx))
                })
                .when_some(self.empty_context, |root, (anchor, slot, at)| {
                    root.child(self.empty_slot_menu(anchor, slot, at, cx))
                })
                .children(self.mod_overlays(window, cx))
                .children(self.hand_bin(window))
                .when(self.editor.is_some(), |root| {
                    root.child(self.editor_dialog(window, cx))
                })
                .children(self.dictation_key_dialog(window, cx))
                // Cover the tab strip and floating controls as well as the workspace.
                .when_some(self.empty_session_dialog_in(window, cx), |root, dialog| {
                    root.child(gpui::deferred(dialog).with_priority(context_menu::MODAL_LAYER))
                })
                .when_some(self.clipboard_consent_dialog(cx), |root, dialog| {
                    root.child(gpui::deferred(dialog).with_priority(context_menu::MODAL_LAYER))
                })
                // A native window-close request can arrive over any editor.
                .when_some(self.pending_close, |root, target| root.child(self.close_dialog(target, cx)))
                .children(self.failure_dialog(cx))
                .when_some(self.notice_overlay(window, cx), |root, layer| {
                    root.child(layer)
                })
                .children(self.frame_edges(window, cx))
            .into_any_element();
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        terminal_bench::stage("layout");
        self.finish_mod_frame(window, cx);
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if cx.has_global::<terminal_bench::WorkspaceTrial>() {
            return cx.global_mut::<terminal_bench::WorkspaceTrial>().wrap(desktop);
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if cx.has_global::<record_script::Recorder>() {
            return cx.global_mut::<record_script::Recorder>().wrap(desktop);
        }
        desktop
    }
}

/// The `gft` binary paired with `app_exe`: `tools\gft.exe` in a packaged
/// Windows bundle, otherwise sibling `gft` / `gft.exe` (dev builds and Unix).
fn bundled_gft_for(app_exe: &std::path::Path, windows: bool) -> PathBuf {
    if windows {
        let tools = app_exe.with_file_name("tools").join("gft.exe");
        if tools.is_file() {
            return app_socket::installed_path(tools);
        }
    }
    app_socket::installed_path(app_exe.with_file_name(if windows { "gft.exe" } else { "gft" }))
}

/// The local server this app starts when none runs: `gft` beside the app
/// (or `tools\gft.exe` in a packaged Windows bundle).
fn local_launch() -> Result<Launch> {
    let binary = match std::env::var_os("GRAFFITTY_SERVER") {
        Some(path) => PathBuf::from(path),
        None => bundled_gft_for(&std::env::current_exe()?, cfg!(windows)),
    };
    Ok(Launch { binary, shell: None, working_directory: None })
}

/// The `gft` CLI beside the app (or `tools\gft.exe` on Windows), or
/// `GRAFFITTY_BIN`.
fn cli_binary() -> Result<PathBuf> {
    Ok(match std::env::var_os("GRAFFITTY_BIN") {
        Some(path) => PathBuf::from(path),
        None => bundled_gft_for(&std::env::current_exe()?, cfg!(windows)),
    })
}

/// The local server's descriptor.
fn local_descriptor() -> Result<PathBuf> {
    Ok(match std::env::var_os("GRAFFITTY_SERVER_DESCRIPTOR") {
        Some(path) => PathBuf::from(path),
        None => Paths::discover()?.descriptor,
    })
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
const DESKTOP_APP_ID: &str = "com.graffitty.app";

/// GPUI on this OS's platform. On Android, gpui-mobile's, which
/// `android_main` set up.
fn application() -> Application {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    return gpui_platform::application();
    #[cfg(target_os = "android")]
    return Application::with_platform(
        gpui_mobile::android::jni::shared_platform()
            .expect("android_main initialises the platform first")
            .into_rc(),
    );
    #[cfg(target_os = "ios")]
    return Application::with_platform(gpui_mobile::current_platform(false));
}

fn main() -> Result<()> {
    #[cfg(windows)]
    windows_launch::start(std::env::args().any(|arg| arg == "--check-config"));
    let result = launch_app();
    #[cfg(windows)]
    if let Err(error) = &result {
        eprintln!("Error: {error:?}");
        windows_launch::explain(&format!("{error:#}"));
        app_log::exit(1);
    }
    result
}

fn launch_app() -> Result<()> {
    #[cfg(all(any(target_os = "macos", windows), feature = "e2e"))]
    e2e::install();
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    if std::env::args().nth(1).as_deref() == Some("--bench-terminal") {
        return terminal_bench::run();
    }
    // iOS and Android are remote clients: no local server to start.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    if true {
        return mobile::run();
    }
    #[cfg(target_os = "macos")]
    launch::ensure_macos_packaged_path();
    app_log::start();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    graphics_startup::enter();
    let args = launch::args();
    app_socket::remember_executable();
    // SharedWorkspace._ready: an invalid configuration ends the launch (2).
    let (configured, config_file, remembered_file) = match commands::configuration() {
        Ok(configuration) => configuration,
        Err(error) => {
            eprintln!("Configuration error: {error}");
            #[cfg(windows)]
            windows_launch::explain(&format!("Configuration error: {error}"));
            app_log::exit(2);
        }
    };
    // This launch's `--no-fx` and `--plugin=` apply to its own window only.
    let mut launch_options = launch::Launch::parse(&args);
    let settings = launch_options.window_settings(&configured);
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    framing::configure_world_folders(&settings)?;
    if args.iter().any(|arg| arg == "--check-config") {
        println!("{}", launch::config_report(&settings.settings));
        return Ok(());
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let record_plan = match record_script::prepare(&args) {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("{error}");
            #[cfg(windows)]
            windows_launch::explain(&error.to_string());
            app_log::exit(1);
        }
    };
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let recording = record_plan.is_some();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let recording = false;
    launch_options.recording = recording;
    let isolated = recording || std::env::args().skip(1).any(|arg| arg == "--isolated");
    launch::validate_attach(&args)?;
    let handover_failure = match if isolated { app_socket::Handover::Run } else { app_socket::hand_over(&args) } {
        app_socket::Handover::Run => None,
        app_socket::Handover::Exit(code) => app_log::exit(code),
        app_socket::Handover::Alone(reason) => Some(reason),
    };
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if !recording {
        graphics_startup::choose();
    }
    #[cfg(not(target_os = "windows"))]
    let startup = connect_startup_session(&args, isolated, settings.settings.language.as_deref().unwrap_or("auto"))?;
    // Later windows start from the configuration and apply their own flags.
    let app_settings = configured;
    #[cfg(target_os = "windows")]
    let startup_failed = std::sync::Arc::new(std::sync::OnceLock::<String>::new());
    #[cfg(target_os = "windows")]
    let launch_failed = startup_failed.clone();
    let app = application().with_assets(dock::Icons);
    #[cfg(target_os = "macos")]
    {
        let reopen_settings = app_settings.clone();
        app.on_reopen(move |cx| app_socket::reopen_desktop(&reopen_settings, cx));
    }
    app.run(move |cx| {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        cx.set_app_identity(DESKTOP_APP_ID, "Graffitty");
        #[cfg(target_os = "windows")]
        let fail_launch = |message: &str, cx: &mut App| {
            app_socket::release();
            eprintln!("{message}");
            let _ = std::io::Write::flush(&mut std::io::stderr());
            let _ = launch_failed.set(message.to_owned());
            cx.quit();
        };
        #[cfg(target_os = "windows")]
        if let Some(message) = windows_noninteractive_error(cx.graphical_environment().is_some()) {
            fail_launch(message, cx);
            return;
        }
        #[cfg(target_os = "windows")]
        let startup = match connect_startup_session(&args, isolated, settings.settings.language.as_deref().unwrap_or("auto")) {
            Ok(connection) => connection,
            Err(error) => {
                fail_launch(&format!("Cannot connect to Graffitty session server: {error:#}"), cx);
                return;
            }
        };
        server_fonts::add_bundled(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        cx.on_app_quit(|cx| {
            for window in cx.windows() {
                view_state::flush(window, cx);
            }
            app_socket::release();
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            graphics_startup::closed();
            async {}
        })
        .detach();
        let choice = settings.settings.language.clone().unwrap_or_else(|| "auto".into());
        if let Some(graffitty_client_config::config::UiScale::Fixed(scale)) = settings.settings.window.as_ref().and_then(|w| w.ui_scale) {
            cx.set_global(gpui::FixedUiScale(scale as f32));
        }
        desktop_text::install(cx);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        placement::observe_displays(cx);
        cx.set_global(checkpoints::configured::ConfiguredMenus(settings.menu.clone().unwrap_or_default()));
        let shell_bindings = commands::ShellBindings(settings.bindings.clone());
        #[cfg(target_os = "macos")]
        {
            use graffitty_client_config::bindings::Action::{BalanceTileSizes, Copy, CopyMode, Find, FitToAllPanes, FitToMainView, FitToPane, Paste, ShowAllTabs, ToggleSidePanels};
            use graffitty_client_config::bindings::Action::{NextSession, PreviousSession};
            about::register(cx);
            cx.set_global(gpui::AppMenuFallback(checkpoints::workspace_target));
            cx.bind_keys([
                KeyBinding::new("cmd-q", about::Quit, None),
                KeyBinding::new("cmd-h", about::Hide, None),
                KeyBinding::new("alt-cmd-h", about::HideOthers, None),
                KeyBinding::new("cmd-m", commands::Minimize, None),
            ]);
            shell_bindings.bind_menu_action(graffitty_client_config::bindings::Action::LastSession, commands::LastSession, cx);
            for action in [NextSession, PreviousSession] {
                shell_bindings.bind_menu_action(action, commands::StepSession(action), cx);
            }
            for action in [Copy, Paste, Find, CopyMode, BalanceTileSizes, FitToPane, FitToMainView, FitToAllPanes, ShowAllTabs, ToggleSidePanels] {
                shell_bindings.bind_menu_action(action, commands::ShellCommand(action), cx);
            }
        }
        cx.set_global(shell_bindings);
        cx.set_global(remembered_file);
        if isolated {
            cx.set_global(placement::Isolated);
        }
        if cfg!(feature = "e2e") {
            // Native menus run a modal loop the cases cannot click.
            cx.set_global(context_menu::InAppMenus);
        }
        agent_sounds::install(settings.settings.sounds.clone().unwrap_or_default(), &config_file, cx);
        framing::install_main_view_size(cx);
        language::register(choice.clone(), cx);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        power::start(cx);
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if args.iter().any(|arg| arg == "--bench-workspace") && launch::session_connection(&args).is_some() {
            cx.set_global(terminal_bench::WorkspaceTrial::default());
        }
        app_socket::set_primary_server(startup.connection.descriptor.clone());
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let opening = graphics_startup::opening(&args);
        let handle = match startup.with_launch(launch_options).open(settings, true, cx) {
            Ok(handle) => handle,
            Err(error) => {
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                {
                    // The watcher must not inherit the CPU driver.
                    drop(opening);
                    graphics_startup::refused(&args);
                }
                let message = desktop_window_open_error(&error, cfg!(target_os = "windows"));
                #[cfg(target_os = "windows")]
                {
                    fail_launch(&message, cx);
                    return;
                }
                #[cfg(not(target_os = "windows"))]
                {
                    app_socket::release();
                    eprintln!("{message}");
                    let _ = std::io::Write::flush(&mut std::io::stderr());
                    app_log::exit(1);
                }
            }
        };
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            drop(opening);
            graphics_startup::opened();
            let _ = handle.update(cx, |_, window, cx| Desktop::settle_graphics(window, cx));
        }
        #[cfg(target_os = "macos")]
        {
            let (folder_tx, folder_rx) = async_channel::bounded::<()>(1);
            let folder_settings = app_settings.clone();
            window_frame::set_folder_service_notifier(move || {
                let _ = folder_tx.try_send(());
            });
            window_frame::install_folder_services();
            let open_folders = |settings: &graffitty_client_config::config::Resolved, cx: &mut App| {
                for folder in window_frame::take_pending_folders() {
                    app_socket::open_local_window(
                        vec![],
                        PathBuf::from(folder),
                        None,
                        settings.clone(),
                        cx,
                    );
                }
            };
            open_folders(&folder_settings, cx);
            cx.spawn(async move |cx| {
                while folder_rx.recv().await.is_ok() {
                    let _ = cx.update(|cx| {
                        open_folders(&folder_settings, cx);
                    });
                }
            })
            .detach();
        }
        if let Err(error) = app_socket::start(app_settings, cx) {
            eprintln!("Cannot start the app socket: {error:#}");
        }
        if let Some(reason) = handover_failure {
            let _ = handle.update(cx, |ui, _, cx| ui.post_handover_failure(reason, cx));
        }
        // TerminalApplication._open_startup_servers and TerminalHost's `--chromium`.
        match remote_launch::requested(&args).then(|| remote_launch::prepare(&args)) {
            Some(Some(prepared)) => {
                remote_launch::present_with(handle, prepared, servers::prompt_code_required, cx)
            }
            Some(None) => eprintln!("Cannot read remote connection settings"),
            None => {}
        }
        if args.iter().any(|arg| arg == "--chromium") {
            launch::open_chromium(handle, cx);
        }
        checkpoints::install(&choice, cx);
        #[cfg(all(any(target_os = "macos", windows), feature = "e2e"))]
        e2e::serve(cx);
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if cx.has_global::<terminal_bench::WorkspaceTrial>() {
            if args.iter().any(|arg| arg == "--bench-fly-away-order") {
                terminal_bench::run_fly_away_order(handle, cx);
            } else {
                terminal_bench::run_workspace(handle, cx);
            }
            return;
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if let Some(plan) = record_plan {
            record_script::run(plan, handle, cx);
            return;
        }
        cx.activate(true);
    });
    #[cfg(target_os = "windows")]
    if let Some(reason) = startup_failed.get() {
        windows_launch::explain(reason);
        app_log::exit(1);
    }
    Ok(())
}

impl Desktop {
    fn new_window_at(
        &self,
        display: Option<DisplayId>,
        saved: Option<placement::Saved>,
        cx: &mut App,
    ) -> Result<WindowHandle<Desktop>> {
        let (connection, settings) = self.prepare_workspace_window(self.workspace.clone())?;
        open_desktop(connection, settings, display, saved, false, cx)
    }

    fn open_session_window(source: WeakEntity<Self>, workspace: Result<String>, cx: &mut App) {
        let Some(source) = source.upgrade() else { return };
        // The new window's first render reads the source for Resource Monitor rows.
        let result = workspace
            .and_then(|name| source.read(cx).prepare_workspace_window(name))
            .and_then(|(connection, settings)| open_desktop(connection, settings, None, None, false, cx))
            .map(|_| ());
        source.update(cx, |ui, cx| ui.result(result, cx));
    }

    fn prepare_workspace_window(&self, workspace: String) -> Result<(Connection, graffitty_client_config::config::Resolved)> {
        let connection = Self::attach_workspace(&self.connection.descriptor, workspace)?;
        Ok((connection, self.window_settings()))
    }

    /// Settings for another desktop window, before its effects profile and
    /// active world overrides.
    fn window_settings(&self) -> graffitty_client_config::config::Resolved {
        let mut settings = self.settings.clone();
        if let Some(fx) = settings.settings.effects.as_mut() {
            fx.select_profile(&mut self.profile_overlay.clone(), None);
        }
        self.world_settings.restore_user_overrides(&mut settings.settings);
        settings
    }

    /// Applies live `[window]` overrides (`max_fps`, `inactive_max_fps`, Linux
    /// `decorations`, and per-window `ui_scale`) to this window
    /// and mobile frame pacers.
    fn sync_window_settings(&self, window: &Window, cx: &mut Context<Self>) {
        let config = self.settings.settings.window.as_ref();
        let (frame_interval, inactive_frame_interval) = frame_limit::intervals(config);
        #[cfg(target_os = "ios")]
        {
            window.set_frame_intervals(None, Some(inactive_frame_interval));
            gpui_mobile::ios::ffi::set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));
        }
        #[cfg(target_os = "android")]
        {
            window.set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));
            gpui_mobile::android::window::set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        window.set_frame_intervals(Some(frame_interval), Some(inactive_frame_interval));

        if let Some(decorations) = window_frame::decorations(config) {
            window.request_decorations(decorations);
        }

        let scale = window_ui_scale(config);
        let host = self.host_window;
        cx.defer(move |cx| {
            let _ = host.update(cx, |_, win, cx| win.set_fixed_ui_scale(scale, cx));
        });
    }

    /// What a window swapping to another server returns to: this local
    /// session, or the one this remote window already returns to.
    fn return_point(&self) -> Option<(std::path::PathBuf, String)> {
        if self.connection.client.is_remote() {
            return self.local_return.clone();
        }
        let workspace = if self.workspace.is_empty() { self.last_session.clone() } else { self.workspace.clone() };
        Some((self.connection.descriptor.clone(), workspace))
    }

    fn world_background(&self) -> Rgba {
        world_background(&self.background, &self.backdrop)
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn owns_any_server(&self) -> bool {
        self.connection.owns_server() || self.parked_server.is_some()
    }

    fn owns_server_at(&self, descriptor: &std::path::Path) -> bool {
        (self.connection.owns_server() && self.connection.descriptor == descriptor)
            || self.parked_server.as_ref().is_some_and(|owner| owner.descriptor() == descriptor)
    }

    fn attach_workspace(descriptor: &std::path::Path, workspace: String) -> Result<Connection> {
        let mut options = AttachOptions::default();
        video::configure(&mut options);
        options.workspace = workspace;
        options
            .capabilities
            .insert("require_workspace".into(), json!(true));
        options
            .capabilities
            .insert("features".into(), json!(osc_clipboard::FEATURES));
        Connection::attach(descriptor, &options)
    }
}
/// FlatTerminalSpaceWorld._load_background_config: an opaque display (a
/// phone's) tints the world behind the panes #3b4452, at the terminal
/// background's opacity; the panes keep their own fill. Elsewhere the world
/// is the pane fill.
fn world_background(
    background: &graffitty_client_config::config::BackgroundSection,
    backdrop: &backdrop::Backdrop,
) -> Rgba {
    let background = &*backdrop.section(background);
    if cfg!(any(target_os = "ios", target_os = "android")) {
        let mut tinted = background.clone();
        tinted.color = Some(serde_json::from_value(json!("#3b4452")).expect("a colour"));
        let fill = terminal_background(&tinted);
        if cfg!(target_os = "android") { android_world_fill(fill) } else { fill }
    } else {
        terminal_background(background)
    }
}

/// Match the Android canvas over white before the glass samples it.
/// Keep transparent worlds and wallpaper layers clear.
fn android_world_fill(mut fill: Rgba) -> Rgba {
    if fill.a > 0. && fill.a < 1. {
        for channel in [&mut fill.r, &mut fill.g, &mut fill.b] {
            *channel = *channel * fill.a + (1. - fill.a);
        }
        fill.a = 1.;
    }
    fill
}

#[derive(Clone, Copy)]
struct Creation {
    ticket: u64,
    superseded: bool,
    stage: CreationStage,
}

#[derive(Clone, Copy)]
enum CreationStage {
    Create(Option<usize>),
    Regroup(u64),
}

#[derive(Debug, PartialEq)]
enum CreationReply {
    Regroup { slot: usize, pane: u64 },
    Ready(Option<u64>),
}

impl Creation {
    fn reply(request: Option<Self>, created: Option<u64>) -> CreationReply {
        match (request.map(|c| c.stage), created) {
            (Some(CreationStage::Create(Some(slot))), Some(pane)) => CreationReply::Regroup { slot, pane },
            (Some(CreationStage::Regroup(pane)), _) => CreationReply::Ready(Some(pane)),
            _ => CreationReply::Ready(created),
        }
    }
}

/// The server acknowledges a tab it created before the topology that adds
/// it: `handle` sends the ack, `broadcast` the topology after the request.
/// When they arrive in separate polls, the tab is selected once the topology
/// has it, so leaving the previous tab goes through `select` (its dock
/// slide, frozen frame, tile slide, framing, navigation and typing camera
/// stay there) instead of carrying them into the new tab.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CreatedTab {
    tab: u64,
    /// The pane created with it, focused once the tab shows.
    pane: Option<u64>,
}

impl CreatedTab {
    /// The tab to await: none once the topology already has it (`known`).
    fn awaiting(tab: u64, pane: Option<u64>, known: bool) -> Option<Self> {
        (!known).then_some(Self { tab, pane })
    }

    /// The awaited tab, taken once a topology has it (`known`).
    fn arrived(awaited: &mut Option<Self>, known: impl Fn(u64) -> bool) -> Option<Self> {
        awaited.take_if(|created| known(created.tab))
    }
}

/// The strip, `[left, width]` in pixels, that a desktop slid `swipe` pixels
/// across a `width`-wide window uncovers, where the still root paints the
/// world's ground. Each sliding layer (body, scenery, the incoming server, the
/// page underlay) brings its own ground, so the root paints none under them: a
/// translucent ground would stack and darken the panes for the slide. Nothing
/// when at rest or when something is drawn beside the slide.
fn swipe_gap(swipe: f32, width: f32, beside: bool) -> Option<[f32; 2]> {
    if beside || swipe == 0. || swipe.is_nan() {
        return None;
    }
    let uncovered = swipe.abs().min(width);
    Some(if swipe > 0. { [0., uncovered] } else { [width - uncovered, uncovered] })
}

#[cfg(test)]
mod swipe_ground_tests {
    use super::swipe_gap;

    /// Grounds over pixel column `x`: the slid desktop's own and the root's gap.
    fn grounds(x: f32, swipe: f32, width: f32, beside: bool) -> usize {
        let desktop = (swipe..swipe + width).contains(&x);
        let gap = swipe_gap(swipe, width, beside).is_some_and(|[left, w]| (left..left + w).contains(&x));
        usize::from(desktop) + usize::from(gap)
    }

    #[test]
    fn a_sliding_desktop_keeps_one_ground_under_its_panes() {
        for swipe in [-400., -120., -0.5, 0., 0.5, 37., 400.] {
            for x in (0..400).map(|x| x as f32 + 0.5) {
                let on_desktop = (swipe..swipe + 400.).contains(&x);
                // Resisting at an end: the root fills only the uncovered strip.
                assert_eq!(grounds(x, swipe, 400., false), 1, "resist {swipe} at {x}");
                // Beside another server or the list: that layer grounds the gap.
                assert_eq!(grounds(x, swipe, 400., true), usize::from(on_desktop), "beside {swipe} at {x}");
            }
        }
    }

    #[test]
    fn the_gap_is_the_side_the_desktop_left() {
        assert_eq!(swipe_gap(0., 400., false), None);
        assert_eq!(swipe_gap(30., 400., false), Some([0., 30.]));
        assert_eq!(swipe_gap(-30., 400., false), Some([370., 30.]));
        assert_eq!(swipe_gap(-900., 400., false), Some([0., 400.]));
        assert_eq!(swipe_gap(30., 400., true), None);
        assert_eq!(swipe_gap(f32::NAN, 400., false), None);
    }
}

#[cfg(test)]
mod leaving_layer_tests {
    #[test]
    fn leaving_tab_layers_reuse_android_glyphs_during_motion() {
        assert_eq!(super::leaving_layer_navigating(), cfg!(target_os = "android"));
    }
}

#[cfg(test)]
mod sidebar_drag_backing_tests {
    use super::framing::{DriveGate, MainSize, drives_main_tab};

    /// A sidebar drag waits for its width offer's reply and `layout_applied`
    /// before it sends the next one. Main View still lays out the tiles at
    /// the live edge in the meantime, and each pane paints `pane_fill` over
    /// its whole tile, so no part of Main is left uncovered beside the dock.
    /// The grid keeps the last size the server applied and is not stretched.
    /// Only a window that stops driving falls back to the offered area.
    #[test]
    fn a_sidebar_drag_lays_tiles_at_the_live_edge_while_its_offer_is_in_flight() {
        const TAB: u64 = 7;
        let server = [228., 42., 1052., 758.];
        let offered = [268., 42., 1012., 758.];
        let live = [308., 42., 972., 758.];
        let mut size = MainSize::default();
        size.record_offer(TAB, offered, 1);
        assert!(!size.reflow_settled(), "the drag waits for this offer before the next one");
        let gate = DriveGate {
            owner_window: true,
            ready: true,
            presented: true,
            // The offer in flight is this window's claim (`awaiting_claim`).
            owns_tab: true,
            fit_main_view: true,
            fitting: false,
            hold: None,
            area: live,
        };
        assert!(drives_main_tab(gate), "an offer in flight never stops the live layout");
        size.driven = Some((TAB, live));
        assert_eq!(size.tab_area(TAB, Some(server)), Some(live), "tiles follow the dragged edge");
        size.ticket = None;
        assert_eq!(size.tab_area(TAB, Some(server)), Some(live), "also between the reply and layout_applied");
        size.driven = None;
        size.ticket = Some(1);
        assert_eq!(size.tab_area(TAB, Some(server)), Some(offered), "not driving: the offered area, never a stale one");
    }
}

#[cfg(test)]
mod preview_activity_tests {
    use super::PreviewActivity;
    use std::time::{Duration, Instant};

    #[test]
    fn short_android_pauses_never_release_a_later_episodes_preview() {
        let start = Instant::now();
        for ms in [70, 120, 180, 220, 300, 400] {
            let episode = start + Duration::from_millis(ms);
            let mut state = PreviewActivity::Inactive(episode);
            assert!(!state.expire(episode, episode + Duration::from_millis(ms), false, true));
            state = PreviewActivity::Active;
            assert!(!state.expire(episode, episode + PreviewActivity::GRACE, true, true));
        }
        let later = start + Duration::from_secs(3);
        let mut state = PreviewActivity::Inactive(later);
        assert!(!state.expire(start, later, false, true));
        assert!(!state.expire(later, later + PreviewActivity::GRACE, true, true));
        assert!(state.expire(later, later + PreviewActivity::GRACE, false, true));
        assert_eq!(state, PreviewActivity::Released);
        assert!(!state.expire(later, later + PreviewActivity::GRACE, false, true));
    }

    #[test]
    fn a_bare_android_focus_loss_keeps_the_world_until_a_real_pause() {
        let episode = Instant::now();
        let mut state = PreviewActivity::Inactive(episode);
        // A shade held open past the grace: the activity never paused.
        assert!(!state.expire(episode, episode + PreviewActivity::GRACE * 5, false, false));
        assert_eq!(state, PreviewActivity::Inactive(episode));
        // Returning keeps the world; nothing was released.
        state = PreviewActivity::Active;
        assert!(!state.pause(episode + PreviewActivity::GRACE * 6), "an active window never releases on pause");
        // A real pause after the shade outlived its grace releases once.
        let mut state = PreviewActivity::Inactive(episode);
        assert!(state.pause(episode + PreviewActivity::GRACE * 3));
        assert_eq!(state, PreviewActivity::Released);
        assert!(!state.pause(episode + PreviewActivity::GRACE * 4));
        // A pause inside the grace leaves the release to the episode's timer.
        let mut state = PreviewActivity::Inactive(episode);
        assert!(!state.pause(episode + PreviewActivity::GRACE / 2));
        assert!(state.expire(episode, episode + PreviewActivity::GRACE, false, true));
    }

    #[test]
    fn android_memory_warnings_release_only_scenery_no_window_shows() {
        let mut state = PreviewActivity::Inactive(Instant::now());
        assert!(state.memory_warning(), "an inactive window skips the grace");
        assert_eq!(state, PreviewActivity::Released);
        assert!(state.memory_warning(), "a released window stays released");
        state = PreviewActivity::Active;
        for _ in 0..10 {
            assert!(!state.memory_warning(), "a visible world would rebuild at once");
        }
        assert_eq!(state, PreviewActivity::Active);
    }
}

#[cfg(test)]
mod blur_dictation_tests {
    use super::{BRIEF_BLUR, blur_keeps_dictation};

    #[test]
    fn refocusing_before_another_blur_invalidates_the_first_stop_timer() {
        let first = std::time::Instant::now();
        let second = first + std::time::Duration::from_millis(1500);
        assert!(!super::blur_expired(None, first, false));
        assert!(!super::blur_expired(Some(second), first, false));
        assert!(!super::blur_expired(Some(second), second, true));
        assert!(super::blur_expired(Some(second), second, false));
    }

    /// A focus loss or an activity pause keeps a recording, and only briefly.
    #[test]
    fn leaving_the_screen_keeps_a_recording_briefly() {
        assert!(blur_keeps_dictation(false, true, false));
        assert!(blur_keeps_dictation(true, true, false), "another app may flash over the window");
        assert!(blur_keeps_dictation(false, true, true));
        assert!(!blur_keeps_dictation(true, true, true), "a real pause drops the send");
        assert!(!blur_keeps_dictation(false, false, false));
        assert!(!blur_keeps_dictation(true, false, false));
        assert!(BRIEF_BLUR <= std::time::Duration::from_secs(2), "a lost lift stops the microphone soon");
    }
}

#[cfg(test)]
mod transfer_close_tests {
    use super::TransferClose;

    fn pending() -> Option<TransferClose> {
        Some(TransferClose::Pending { origin: "$1".into(), ticket: 7 })
    }

    #[test]
    fn a_late_transfer_cannot_consume_a_newer_close_or_its_fallback() {
        let mut state = pending();
        let mut preview = None;
        assert!(!TransferClose::session_event(&mut state, &mut preview, true, Some("$2")));
        state = Some(TransferClose::Pending { origin: "$2".into(), ticket: 8 });
        assert!(TransferClose::session_event(&mut state, &mut preview, false, Some("$2")));
        assert_eq!(TransferClose::closed(&mut state, Some("$2"), Some("$3".into())), None);
        let waiting = state.clone();
        for success in [true, false] {
            assert_eq!(TransferClose::replied(&mut state, 7, success, success), None);
            assert_eq!(state, waiting);
        }
        assert_eq!(TransferClose::replied(&mut state, 8, false, false), Some("$3".into()));
        assert_eq!(state, None);
    }

    #[test]
    fn an_emptied_origin_closing_after_the_reply_sends_no_fallback() {
        // The reply is taken first: the drop switches to the destination.
        let mut state = pending();
        assert_eq!(TransferClose::replied(&mut state, 7, true, true), None);
        assert!(TransferClose::closes(state.as_ref(), Some("$1")));
        // The close that follows adds no switch to an unrelated session.
        assert_eq!(TransferClose::closed(&mut state, Some("$1"), Some("$3".into())), None);
        assert_eq!(state, None);
    }

    #[test]
    fn an_emptied_origin_closing_before_the_reply_waits_for_it() {
        let mut state = pending();
        assert!(TransferClose::closes(state.as_ref(), Some("$1")));
        assert_eq!(TransferClose::closed(&mut state, Some("$1"), Some("$3".into())), None, "no switch yet");
        // Moved: the drop shows the destination, never the fallback.
        let mut moved = state.clone();
        assert_eq!(TransferClose::replied(&mut moved, 7, true, true), None);
        assert_eq!(moved, None);
        // Failed, or cancelled at its timeout: the fallback goes now.
        assert_eq!(TransferClose::replied(&mut state, 7, false, false), Some("$3".into()));
        assert_eq!(state, None);
    }

    #[test]
    fn other_closes_and_transfers_keep_their_fallback() {
        // The origin keeps other tabs: a later close is not the transfer's.
        let mut state = pending();
        assert_eq!(TransferClose::replied(&mut state, 7, true, false), None);
        assert_eq!(state, None);
        assert_eq!(TransferClose::closed(&mut state, Some("$1"), Some("$3".into())), Some("$3".into()));
        // Another session closing while the transfer waits.
        let mut state = pending();
        assert!(!TransferClose::closes(state.as_ref(), Some("$4")));
        assert_eq!(TransferClose::closed(&mut state, Some("$4"), Some("$3".into())), Some("$3".into()));
        // A failed transfer that closed nothing.
        let mut state = pending();
        assert_eq!(TransferClose::replied(&mut state, 7, false, false), None);
        assert_eq!(state, None);
        // No transfer at all.
        assert_eq!(TransferClose::closed(&mut None, Some("$1"), Some("$3".into())), Some("$3".into()));
    }
}

#[cfg(test)]
mod session_change_tab_drag_tests {
    use super::{session_change_ends_tab_drag, take_drag_switch};

    fn pending() -> Vec<(u64, String)> {
        vec![(4, "$2".to_owned()), (5, "$1".to_owned())]
    }

    #[test]
    fn only_the_drags_own_preview_switch_carries_a_tab_drag() {
        // The Sessions hover preview's own switch keeps the drag and its preview.
        let mut switches = pending();
        let preview = take_drag_switch(&mut switches, false, Some("$2"));
        assert!(preview);
        assert_eq!(switches, vec![(5, "$1".to_owned())], "only that switch is taken");
        assert!(!session_change_ends_tab_drag(true, preview));

        // Any other switch (palette, Sessions click, fallback) ends the drag.
        let mut switches = pending();
        let preview = take_drag_switch(&mut switches, false, Some("$3"));
        assert!(!preview);
        assert_eq!(switches, pending(), "a switch the drag did not ask for keeps its pending ones");
        assert!(session_change_ends_tab_drag(true, preview));
    }

    #[test]
    fn a_close_or_lost_connection_ends_a_tab_drag_even_mid_preview() {
        // A close forgets every pending preview switch, even one to the closed session.
        let mut switches = pending();
        let preview = take_drag_switch(&mut switches, true, Some("$2"));
        assert!(!preview);
        assert!(switches.is_empty());
        assert!(session_change_ends_tab_drag(true, preview));
        // A reconnect resets the strip without a preview switch.
        assert!(session_change_ends_tab_drag(true, false));
    }

    #[test]
    fn a_session_change_without_a_tab_drag_closes_nothing() {
        assert!(!session_change_ends_tab_drag(false, false));
        assert!(!session_change_ends_tab_drag(false, true));
    }
}

#[cfg(test)]
mod created_tab_tests {
    use super::CreatedTab;

    #[test]
    fn monitor_creation_waits_for_regroup_and_keeps_the_new_terminal() {
        use super::{Creation, CreationReply, CreationStage};
        let request = |stage| Some(Creation { ticket: 1, superseded: false, stage });
        assert_eq!(Creation::reply(request(CreationStage::Create(None)), Some(70)), CreationReply::Ready(Some(70)));
        assert_eq!(Creation::reply(request(CreationStage::Create(Some(1))), Some(70)),
            CreationReply::Regroup { slot: 1, pane: 70 });
        assert_eq!(Creation::reply(request(CreationStage::Regroup(70)), None), CreationReply::Ready(Some(70)));
        assert_eq!(Creation::reply(None, None), CreationReply::Ready(None));
    }

    #[test]
    fn a_created_tab_acknowledged_before_its_topology_is_selected_when_it_arrives() {
        // Topology first (same poll): selected at once, nothing awaited.
        assert_eq!(CreatedTab::awaiting(7, Some(70), true), None);
        // Ack first: awaited; the previous tab stays selected meanwhile.
        let mut awaited = CreatedTab::awaiting(7, Some(70), false);
        assert_eq!(awaited, Some(CreatedTab { tab: 7, pane: Some(70) }));
        // A topology without it keeps waiting.
        assert_eq!(CreatedTab::arrived(&mut awaited, |tab| tab == 3), None);
        assert!(awaited.is_some());
        // The topology with it hands over the tab and its pane, once.
        assert_eq!(CreatedTab::arrived(&mut awaited, |tab| tab == 3 || tab == 7), Some(CreatedTab { tab: 7, pane: Some(70) }));
        assert_eq!(awaited, None);
        assert_eq!(CreatedTab::arrived(&mut awaited, |_| true), None);
    }
}

#[cfg(test)]
mod android_color_tests {
    use super::{android_world_fill, terminal_background, rgb, rgba};
    use serde_json::json;

    #[test]
    fn android_world_matches_reference_under_glass() {
        let background = serde_json::from_value(json!({"color":"#3b4452","alpha":0.85})).unwrap();
        let fill = android_world_fill(terminal_background(&background));
        let bytes = [fill.r, fill.g, fill.b, fill.a].map(|v| (v * 255.).round() as u8);
        for (actual, expected) in bytes.into_iter().zip([92, 101, 114, 255]) {
            assert!(actual.abs_diff(expected) <= 1, "{bytes:?}");
        }
        assert_eq!(android_world_fill(rgba(0)), rgba(0));
        assert_eq!(android_world_fill(rgb(0x123456)), rgb(0x123456));
    }
}

fn terminal_background(background: &graffitty_client_config::config::BackgroundSection) -> Rgba {
    let mut pane_fill = background.color.as_ref()
        .and_then(|color| Rgba::try_from(color.as_str()).ok())
        .unwrap_or(rgb(0x282c34));
    pane_fill.a = background.alpha
        .unwrap_or(0.85)
        .clamp(0., 1.) as f32;
    // Flat 2D encodes its premultiplied linear HDR canvas through
    // linear_canvas_composite. GPUI accepts straight sRGB colors.
    if pane_fill.a > 0. && pane_fill.a < 1. {
        let alpha = pane_fill.a;
        for channel in [&mut pane_fill.r, &mut pane_fill.g, &mut pane_fill.b] {
            let linear = if *channel <= 0.04045 {
                *channel / 12.92
            } else {
                ((*channel + 0.055) / 1.055).powf(2.4)
            } * alpha;
            let encoded = if linear <= 0.0031308 {
                linear * 12.92
            } else {
                1.055 * linear.powf(1. / 2.4) - 0.055
            };
            *channel = (encoded / alpha).min(1.);
        }
    }
    pane_fill
}

/// Whether a key event commits pending terminal IME composition before
/// shortcut and terminal-key dispatch.
fn commits_preedit_before_chord(
    action: input::KeyAction,
    modifiers: Modifiers,
    terminal_option_as_alt: bool,
) -> bool {
    action != input::KeyAction::Release
        && (modifiers.control
            || modifiers.platform
            || (terminal_option_as_alt && modifiers.alt))
}

/// Whether AppKit types this Option key into a Chromium page. A dead key
/// (Option+E) reports its spacing accent as text, so sending the key itself
/// would type `´` and lose the composition. Touch-bar Alt has no `ime_char`.
fn browser_option_defers_to_ime(ime_char: Option<&str>, modifiers: Modifiers, dead_key: bool) -> bool {
    dead_key
        && modifiers.alt
        && !modifiers.control
        && !modifiers.platform
        && ime_char.is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

fn option_dead_key() -> bool {
    #[cfg(target_os = "macos")]
    unsafe {
        unsafe extern "C" { fn gft_option_dead_key() -> bool; }
        gft_option_dead_key()
    }
    #[cfg(not(target_os = "macos"))]
    { false }
}

fn window_ui_scale(window_config:Option<&graffitty_client_config::config::WindowSection>) -> Option<f32> {
    match window_config.and_then(|w| w.ui_scale) {
        Some(graffitty_client_config::config::UiScale::Fixed(scale)) if scale.is_finite() && scale > 0. => Some(scale as f32),
        _ => None,
    }
}

fn window_blur(window_config: Option<&graffitty_client_config::config::WindowSection>) -> bool {
    window_config
        .and_then(|c| c.background_blur)
        .unwrap_or(!cfg!(target_os = "linux"))
        && (!cfg!(target_os = "macos")
            || window_config
                .and_then(|c| c.macos.as_ref())
                .and_then(|c| c.blur_radius)
                .unwrap_or(20)
                > 0)
}

#[cfg(target_os = "macos")]
fn set_live_blur(window: &Window, config: Option<&graffitty_client_config::config::WindowSection>, enabled: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "C" {
        fn gft_set_window_blur(view: *mut std::ffi::c_void, radius: i32) -> bool;
    }
    let radius = if enabled { config.and_then(|w| w.macos.as_ref()).and_then(|m| m.blur_radius).unwrap_or(20) as i32 } else { 0 };
    if let Ok(handle) = HasWindowHandle::window_handle(window)
        && let RawWindowHandle::AppKit(view) = handle.as_raw()
        && !unsafe { gft_set_window_blur(view.ns_view.as_ptr(), radius) } && enabled
    {
        window.set_background_appearance(WindowBackgroundAppearance::Blurred);
    }
}

fn background_appearance(
    alpha: f32,
    blur: bool,
    window_config: Option<&graffitty_client_config::config::WindowSection>,
    backdrop: &backdrop::Backdrop,
) -> WindowBackgroundAppearance {
    use graffitty_client_config::config::BlurMaterial;
    if alpha >= 1. && !backdrop.translucent() {
        WindowBackgroundAppearance::Opaque
    } else if blur && !cfg!(target_os = "macos") {
        #[cfg(target_os = "windows")]
        return match window_config.and_then(|c| c.windows.as_ref()).and_then(|w| w.blur_material) {
            Some(BlurMaterial::Mica) => WindowBackgroundAppearance::MicaBackdrop,
            Some(BlurMaterial::Tabbed) => WindowBackgroundAppearance::MicaAltBackdrop,
            Some(BlurMaterial::Acrylic) | None => WindowBackgroundAppearance::Blurred,
        };
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (window_config, BlurMaterial::Acrylic);
            WindowBackgroundAppearance::Blurred
        }
    } else {
        WindowBackgroundAppearance::Transparent
    }
}

fn open_monitor_peer(
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    display: Option<DisplayId>,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    desktop_window(connection, settings, launch::Launch::default(), display, None, false, None, false, None, true, cx)
}

fn open_desktop(
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    display: Option<DisplayId>,
    saved: Option<placement::Saved>,
    main_work_window: bool,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    desktop_window(connection, settings, launch::Launch::default(), display, saved, main_work_window, None, false, None, false, cx)
}

fn open_desktop_with_launch(
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    launch_options: launch::Launch,
    display: Option<DisplayId>,
    saved: Option<placement::Saved>,
    main_work_window: bool,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    desktop_window(connection, settings, launch_options, display, saved, main_work_window, None, false, None, false, cx)
}

/// Checkpoints._present_window's frame: a restored session's window opens
/// at `saved_window`'s position, size and mode (`placement::checkpoint_frame`),
/// clamped onto a connected display. Otherwise as [`open_desktop`].
fn open_restored_desktop_with_launch(
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    launch_options: launch::Launch,
    saved_window: &Value,
    main_work_window: bool,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    desktop_window(connection, settings, launch_options, None, None, main_work_window, None, false, Some(saved_window), false, cx)
}

/// TerminalApplication.open_remote_server in place: `window` now presents
/// `connection`; a server it showed stays connected (`background_servers`).
fn swap_desktop(
    window: WindowHandle<Desktop>,
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    desktop_window(connection, settings, launch::Launch::default(), None, None, false, Some(window), false, None, false, cx)
}

/// `connection` behind `window`, which keeps what it shows (`background_servers`).
fn background_desktop(
    window: WindowHandle<Desktop>,
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    cx: &mut App,
) -> Result<Entity<Desktop>> {
    desktop_window(connection, settings, launch::Launch::default(), None, None, false, Some(window), true, None, false, cx)?;
    background_servers::entities(cx).pop().ok_or_else(|| anyhow::anyhow!("The server was not kept"))
}

/// A tab layer drawn from its departure (Push/Pull's leaving tab and the
/// interrupted layers still fading) changes every frame until it retires.
/// Android reuses glyph masks during motion, including on the direct paint path.
/// The macOS terminal-bench direct A/B (`terminal::bench_direct_text`) matches it.
fn leaving_layer_navigating() -> bool {
    cfg!(target_os = "android") || terminal::bench_direct_text()
}

/// Android can briefly pause a visible activity several times in succession.
/// Only GPU scenery gets a grace period. Each timer belongs to one pause.
#[cfg(any(test, all(target_os = "android", feature = "world-preview", wgpu_renderer)))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewActivity {
    Active,
    Inactive(std::time::Instant),
    Released,
}

#[cfg(any(test, all(target_os = "android", feature = "world-preview", wgpu_renderer)))]
impl PreviewActivity {
    /// Long enough to answer a message in another app and come back. Android
    /// was seen freezing the background app after about twelve seconds; the
    /// release has to run before that, or the frozen app keeps the memory.
    const GRACE: std::time::Duration = std::time::Duration::from_secs(10);

    /// The grace of focus loss `episode` ran out. Only a real activity pause
    /// releases: Android reports a notification shade, system dialog or IME
    /// picker over the still-visible activity as a bare focus loss.
    fn expire(&mut self, episode: std::time::Instant, now: std::time::Instant, active: bool, paused: bool) -> bool {
        if active || !paused || *self != Self::Inactive(episode) || now.duration_since(episode) < Self::GRACE {
            return false;
        }
        *self = Self::Released;
        true
    }

    /// A real pause after a bare focus loss changes no activation. Once that
    /// loss outlived its grace, its timer already passed; release now. A
    /// pause inside the grace leaves the release to the pending timer.
    fn pause(&mut self, now: std::time::Instant) -> bool {
        match *self {
            Self::Inactive(episode) if now.duration_since(episode) >= Self::GRACE => {
                *self = Self::Released;
                true
            }
            _ => false,
        }
    }

    /// Whether a memory warning releases the scenery. A visible window
    /// would rebuild it on its next frame, so it keeps the world.
    fn memory_warning(&mut self) -> bool {
        if *self == Self::Active {
            return false;
        }
        *self = Self::Released;
        true
    }
}

/// The longest a bare Android focus loss keeps a recording
/// (`blur_keeps_dictation`): a lift lost to the system cannot leave the
/// microphone on.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
const BRIEF_BLUR: std::time::Duration = std::time::Duration::from_secs(2);

/// A window blur keeps a recording for [`BRIEF_BLUR`]. Another app can take the
/// screen for a tenth of a second, which pauses the activity as Home does. A
/// send already asked for is dropped by a real pause.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn blur_keeps_dictation(paused: bool, recording: bool, sending: bool) -> bool {
    recording && !(paused && sending)
}

#[cfg(any(test, target_os = "android"))]
fn blur_expired(current: Option<std::time::Instant>, started: std::time::Instant, active: bool) -> bool {
    !active && current == Some(started)
}

/// What leaving the screen stops for dictation: the touch controls (a held
/// status microphone discards), the hold, and the recording, whose draft
/// stays (Dictation._notification(APPLICATION_PAUSED)).
fn leave_dictation(ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) {
    #[cfg(target_os = "android")]
    { ui.dictation_blur = None; }
    ui.cancel_touch_controls(win, cx);
    // The key release may go to another window. Disarm any pending send here.
    ui.dictation.pause();
    cx.notify();
}

fn desktop_window(
    mut connection: Connection,
    mut settings: graffitty_client_config::config::Resolved,
    launch_options: launch::Launch,
    display: Option<DisplayId>,
    saved: Option<placement::Saved>,
    main_work_window: bool,
    into: Option<WindowHandle<Desktop>>,
    behind: bool,
    restored: Option<&Value>,
    monitor_peer: bool,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    let restored_frame = restored.filter(|_| into.is_none()).and_then(|saved| {
        let primary = cx.primary_display().map(|d| d.id());
        let mut displays: Vec<_> = cx.displays().iter().map(|d| placement::CheckpointDisplay {
            id: d.id(),
            visible: d.visible_bounds(),
            offset: d.desktop_bounds().origin - d.bounds().origin,
            #[cfg(target_os = "windows")]
            dpi: Some(d.monitor_scale_factor()),
            #[cfg(not(target_os = "windows"))]
            dpi: None,
        }).collect();
        displays.sort_by_key(|d| Some(d.id) != primary);
        placement::checkpoint_frame(saved, &displays)
    });
    let display = display.or(restored_frame.map(|frame| frame.display));
    let mut profile_overlay = graffitty_client_config::config::ProfileOverlay::default();
    if let Some(fx) = settings.settings.effects.as_mut()
        && let Some(name) = fx.profile.clone()
    {
        let profiles = fx.named_profiles();
        fx.select_profile(&mut profile_overlay, profiles.get(&name));
    }
    // The world this window opens in sets its [terminal] before anything reads it.
    let state_file = world_state_file(cx);
    let configured = settings.settings.world.as_ref().and_then(|w| w.path.as_deref());
    if configured.is_none() && let Some(file) = &state_file
        && let Some(saved) = world_startup::selected(file, configured)
        && let Some(resolved) = framing::World::from_saved_selection(&saved)
    {
        settings.settings.world.get_or_insert_default().path = Some(resolved.selection_path());
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    graffitty_client_config::rendering::apply_defaults(&mut settings.settings, graphics_startup::software());
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let power = power::initial_world(&settings.settings, cx);
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let power = None;
    let mut world = power.unwrap_or_else(|| framing::World::from_settings(&settings.settings));
    if state_file.is_some_and(|file| world_startup::blocked(&file, &world.selection_path())) {
        world = framing::World::Flat2D;
        settings.settings.world.get_or_insert_default().path = Some(world.selection_path());
    }
    let (world_settings, _) = world_settings::configure(&mut settings.settings, &Default::default(), world);
    let effective_backdrop = backdrop::Backdrop::merge(&world_settings.backdrop_config(world.path()), &launch_options.backdrop);
    let link_patterns = link_menu::patterns(&settings.settings.terminal)?;
    let background = settings.settings.terminal.as_ref().and_then(|t| t.background.clone()).unwrap_or_default();
    let pane_fill = terminal_background(&background);
    let pane_radius = world_settings.corner_radius;
    let session_effect = world_settings.session_switch;
    let tab_effect = launch_options.tab_effect(world_settings.tab_switch);
    let blur = window_blur(settings.settings.window.as_ref());
    let (sender, receiver) = async_channel::bounded(1);
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let gpu_wake = sender.clone();
    let video_wake = sender.clone();
    // See Client::relay_reads.
    connection.client.relay_reads()?;
    let wake_sender = sender.clone();
    let wake = connection.client.wakeup()?.subscribe(move || {
        let _ = sender.try_send(());
    })?;
    let size = display
        .and_then(|id| cx.find_display(id))
        .map_or(size(px(1280.), px(800.)), |d| {
            d.bounds().size.min(&size(px(1280.), px(800.)))
        });
    // TerminalApplication._session_window: a new desktop window (when no saved
    // placement was given) takes the active/last desktop window's display and
    // size, offset by (40, 40).
    let sibling = if !monitor_peer && display.is_none() && saved.is_none() && into.is_none() {
        let source = cx
            .active_window()
            .and_then(|w| w.downcast::<Desktop>())
            .or_else(|| cx.windows().into_iter().rev().find_map(|w| w.downcast::<Desktop>()));
        source.and_then(|handle| {
            // Placement needs only the native window. The caller may already
            // be updating its Desktop while opening a sibling.
            AnyWindowHandle::from(handle).update(cx, |_, win, cx| {
                let display = placement::current_display(win, cx)?;
                let db = display.bounds();
                let current = win.window_bounds().get_bounds();
                let sz = current.size.min(&db.size);
                let last = placement::last_origin(db, sz);
                let origin = point(
                    (current.origin.x + px(40.)).clamp(db.origin.x, last.x),
                    (current.origin.y + px(40.)).clamp(db.origin.y, last.y),
                );
                Some((display.id(), Bounds::new(origin, sz)))
            }).ok().flatten()
        })
    } else {
        None
    };
    let into_display = display.is_none().then_some(into).flatten().and_then(|handle| {
        AnyWindowHandle::from(handle)
            .update(cx, |_, win, cx| placement::current_display(win, cx).map(|d| (d.id(), d)))
            .ok()
            .flatten()
    });
    let app: &App = cx;
    let (display, screen) = placement::placement_display(
        display,
        sibling.map(|(id, _)| id),
        into_display,
        |id| app.find_display(id),
        || app.primary_display(),
    );
    // A detached tab carries its own geometry and docks. Otherwise take
    // the window and app-wide docks from the same remembered snapshot.
    let use_saved_bounds = saved.is_some() || (into.is_none() && sibling.is_none());
    let layout = (saved.is_none() && !monitor_peer)
        .then(|| placement::layout_path(app))
        .flatten()
        .map(graffitty_client_config::remembered::Layout::read)
        .unwrap_or_default();
    let saved = saved.or_else(|| placement::Saved::load(&layout, &connection, &**screen.as_ref()?));
    let saved_docks: Option<dock::Preferences> = layout.docks.and_then(|docks| docks.try_into().ok());
    let bounds = screen.as_ref().filter(|_| monitor_peer)
        .map(|d| placement::peer_bounds(d.visible_bounds()))
        .or_else(|| sibling.map(|(_, b)| b))
        .or_else(|| {
            use_saved_bounds
                .then(|| screen.as_ref().zip(saved.as_ref()).map(|(d, p)| p.bounds(d.bounds())))
                .flatten()
        })
        .unwrap_or_else(|| Bounds::centered(display, size, cx));
    // The checkpoint's frame wins over the display's saved placement bounds.
    let bounds = restored_frame.map_or(bounds, |frame| frame.window.get_bounds());
    let (frame_interval, inactive_frame_interval) = frame_limit::intervals(settings.settings.window.as_ref());
    // The window of a dragged tab never takes the keyboard from its source.
    let carried = saved.as_ref().is_some_and(|placement| placement.carried);
    let show = !carried;
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    let show = show && !cx.has_global::<terminal_bench::WorkspaceTrial>();
    let options = WindowOptions {
            #[cfg(target_os = "linux")]
            app_id: Some(crate::DESKTOP_APP_ID.into()),
            #[cfg(target_os = "macos")]
            show,
            focus: show && !launch_options.recording,
            #[cfg(target_os = "macos")]
            srgb_window: true,
            frame_interval: Some(frame_interval),
            inactive_frame_interval: Some(inactive_frame_interval),
            display_id: display,
            window_background: background_appearance(pane_fill.a, blur, settings.settings.window.as_ref(), &effective_backdrop),
            window_bounds: Some(restored_frame.map_or(WindowBounds::Windowed(bounds), |frame| frame.window)),
            window_min_size: Some(gpui::size(px(480.), px(300.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Graffitty".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(13.), px(16.))),
            }),
            window_decorations: window_frame::decorations(settings.settings.window.as_ref()),
            ..Default::default()
        };
    #[cfg(target_os = "macos")]
    let live_blur = (blur && (pane_fill.a < 1. || effective_backdrop.translucent())).then(|| settings.settings.window.clone());
    let swapped = into.is_some();
    let sync_ui_scale = window_ui_scale(settings.settings.window.as_ref())
        != window_ui_scale(world_settings.user_window(&settings.settings));
    let build = move |window: &mut Window, cx: &mut Context<Desktop>| {
                close::watch_close(window, cx);
                // The tab bar's colour around the workspace: iOS shows black otherwise,
                // under the status bar or, on iPhone Duo, down the whole side.
                #[cfg(target_os = "ios")]
                window.set_safe_area_color(rgb(0x20242c));
                // iOS reports a resigned or backgrounded app as an inactive window.
                // Release its retained terminal ink; it repaints directly until active.
                #[cfg(target_os = "ios")]
                cx.observe_window_activation(window, |_: &mut Desktop, win, _| {
                    if !win.is_window_active() {
                        terminal_cache::close_window(win.window_handle().window_id());
                    }
                })
                .detach();
                cx.observe_window_bounds(window, |ui: &mut Desktop, win, cx| {
                    if ui.background_server { return; }
                    if let Some(saved) = placement::Saved::capture(ui, win, cx) {
                        ui.placement = Some(saved);
                    }
                })
                .detach();
                cx.observe_global::<language::Preference>(|ui: &mut Desktop, cx| {
                    let choice = &cx.global::<language::Preference>().0;
                    ui.settings.settings.language = Some(choice.clone());
                    ui.title_state = None;
                    ui.resource_revision += 1;
                    ui.mod_panels.get_mut().set_language(choice);
                    if ui.palette.open { ui.update_palette(cx); }
                    if ui.tab_menu.open { ui.refresh_tab_menu(false); }
                    resources::notify_monitors(cx);
                    cx.notify();
                }).detach();
                cx.observe_global::<notifications::History>(|ui: &mut Desktop, cx| {
                    if ui.docks.panel_visible(4) || ui.toasts.active() {
                        cx.notify()
                    }
                })
                .detach();
                cx.observe_global::<resources::Monitors>(|ui: &mut Desktop, cx| {
                    ui.sync_resource_subscription(cx)
                })
                .detach();
                cx.observe_global::<resources::SystemUsageReaders>(|ui: &mut Desktop, cx| ui.sync_system_usage_subscription(cx))
                    .detach();
                let monitor_id = cx.entity_id();
                cx.on_release(move |ui: &mut Desktop, cx| {
                    cx.defer(background_servers::window_closed);
                    // Another desktop has the window: its caches stay.
                    let shown = !ui.background_server;
                    if shown { tab_bar::live_tear::source_closed(ui.host_window, cx); }
                    if let Some(peer) = ui.monitor_peer.take() { peer.close(); }
                    if shown {
                        #[cfg(retained_ink)]
                        terminal_cache::close_window(ui.host_window.window_id());
                        terminal_runs::close_window(ui.host_window.window_id());
                        session_transition::forget_painted(ui.host_window.window_id());
                    }
                    browser_tabs::retain(monitor_id, |_| false);
                    server_fonts::window_closed(monitor_id, cx);
                    notifications::window_closed(monitor_id, &ui.connection.descriptor, cx);
                    resources::window_closed(monitor_id, cx);
                    if let Some(member) = ui.monitor.take() {
                        if !member.is_primary(ui.host_window) { ui.placement = None; }
                        member.close_view(ui.host_window, cx);
                    }
                    if let Some(handle) = ui.monitor_dialog.take() {
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    }
                    if let Some(handle) = ui.remote_access.window.take() {
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    }
                    if let Some(servers) = ui.servers.take() {
                        let _ = servers.update(cx, |_, window, _| window.remove_window());
                    }
                    ui.close_all_overlays(cx);
                    if cx
                        .try_global::<resources::Monitors>()
                        .is_some_and(|m| m.0.contains_key(&monitor_id))
                    {
                        cx.global_mut::<resources::Monitors>().0.remove(&monitor_id);
                    }
                    resources::notify_monitors(cx);
                    if shown && ui.placement.is_some()
                        && let Err(e) = placement::store(ui, cx, false)
                    {
                        ui.view_save_failed(&e, cx);
                        eprintln!("Could not save window placement: {e}");
                    }
                    if let Some(view) = ui.presentation.take() {
                        view.release(cx);
                    }
                    for owner in [ui.connection.take_owner(), ui.parked_server.take()].into_iter().flatten() {
                        let mut pending = Some(owner);
                        let peers: Vec<_> = cx
                            .windows()
                            .into_iter()
                            .filter_map(|w| w.downcast::<Desktop>())
                            .filter(|handle| handle.window_id() != ui.host_window.window_id())
                            .collect();
                        for &handle in &peers {
                            let _ = handle.update(cx, |other, _, _| {
                                if let Some(owner) = pending.take() {
                                    pending = other.connection.adopt_owner(owner);
                                }
                            });
                            if pending.is_none() {
                                break;
                            }
                        }
                        if pending.is_some() {
                            for handle in peers {
                                let _ = handle.update(cx, |other, _, _| {
                                    if let Some(owner) = pending.take() {
                                        let descriptor = owner.descriptor().to_path_buf();
                                        let local_return = other
                                            .local_return
                                            .as_ref()
                                            .filter(|_| other.connection.client.is_remote());
                                        pending = park_returned_owner(
                                            owner,
                                            &descriptor,
                                            &mut other.parked_server,
                                            local_return,
                                        );
                                    }
                                });
                                if pending.is_none() {
                                    break;
                                }
                            }
                        }
                    }
                })
                .detach();
                cx.observe_window_activation(window, |ui: &mut Desktop, win, cx| {
                    if ui.background_server { return; }
                    ui.report_terminal_focus(win.is_window_active());
                    // A scene back from the background redraws its released scenery.
                    #[cfg(all(target_os = "ios", feature = "world-preview", wgpu_renderer))]
                    if win.is_window_active() && ui.preview.is_some() {
                        cx.notify();
                    }
                    #[cfg(all(target_os = "android", feature = "world-preview", wgpu_renderer))]
                    if win.is_window_active() {
                        if ui.preview_activity == PreviewActivity::Released {
                            cx.notify();
                        }
                        ui.preview_activity = PreviewActivity::Active;
                    } else if ui.preview_activity == PreviewActivity::Active {
                        let episode = std::time::Instant::now();
                        ui.preview_activity = PreviewActivity::Inactive(episode);
                        cx.spawn_in(win, async move |ui, cx| {
                            cx.background_executor().timer(PreviewActivity::GRACE).await;
                            let _ = ui.update_in(cx, |ui, win, _| {
                                // A shade or dialog over the visible activity keeps the
                                // world; the real pause hook below releases it later.
                                let paused = gpui_mobile::android::jni::activity_paused();
                                if ui.preview_activity.expire(episode, std::time::Instant::now(), win.is_window_active(), paused)
                                    && let Some(scene) = &ui.preview
                                {
                                    scene.borrow_mut().release_inactive_gpu();
                                }
                            });
                        })
                        .detach();
                    }
                    if win.is_window_active() {
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        {
                            servers::home::note_viewed(win, cx);
                            ui.follow_docks(win, cx);
                        }
                        #[cfg(target_os = "android")]
                        { ui.dictation_blur = None; }
                        if ui.reconnecting {
                            ui.resume_reconnect.set(true);
                            // The resumed redial dials now: a failure while in the
                            // background no longer reads Offline until this one fails.
                            if ui.remote_url.is_some() {
                                ui.set_remote_status(Some(servers::Status::redial(None)), cx);
                            }
                        }
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        if ui.stream_background {
                            ui.stream_background = false;
                            let acks = ui.release_all_video();
                            let r = ui.send_video_acks(acks);
                            ui.result(r, cx);
                            let r = ui.select(ui.tab);
                            ui.result(r, cx);
                        }
                        ui.sync_active_view_menu(win, cx);
                    } else {
                        // Android reports a notification shade, system dialog or IME
                        // picker over the still-visible activity as a bare focus loss.
                        // Another app flashing over it is a real, equally short pause.
                        // A recording continues, at most BRIEF_BLUR; the microphone
                        // finger's own lift or cancel still ends it.
                        #[cfg(target_os = "android")]
                        let keep_dictation = blur_keeps_dictation(gpui_mobile::android::jni::activity_paused(), ui.dictation.recording(), ui.dictation.closing_async());
                        #[cfg(not(target_os = "android"))]
                        let keep_dictation = false;
                        // A suspended phone may never draw the debounced save frame.
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        ui.sync_saved_views(win, cx, true);
                        ui.cancel_direct_touch(win, cx);
                        ui.cancel_remote_swipe(cx);
                        ui.pan = None;
                        ui.right_press = None;
                        ui.cancel_history_click();
                        ui.clear_wire_hover(cx);
                        ui.page_drag = None;
                        let r = ui.cancel_in_app_browser_menu(cx);
                        ui.result(r, cx);
                        main_menu::clear_transient_workspace_popups(
                            &mut ui.empty_context,
                            &mut ui.browser_toolbar_menu,
                            &mut ui.messages.menu,
                        );
                        ui.cancel_browser_presentation_focus();
                        // A hand carry is put down, not rolled back.
                        ui.hand_blur(win, cx);
                        ui.cancel_drag_on_blur(cx);
                        // A terminal drag ends with the focus, releasing a program's button.
                        let released = ui.cancel_terminal_pointer();
                        ui.result(released, cx);
                        ui.prefix = false;
                        ui.key_bindings.cancel();
                        // TabMenu: the window losing focus hides the menu.
                        ui.tab_menu.open = false;
                        // WorkspacePrefix.focus_lost: the command line closes too.
                        ui.close_palette();
                        if !ui.has_focused_overlay_window(cx) {
                            ui.close_popup_overlays(cx);
                        }
                        // ListDockSpace: losing focus cancels a dock drag or resize.
                        ui.cancel_dock_drag(cx);
                        ui.retain_navigation_focus(None);
                        ui.navigation_held.clear();
                        ui.literal_navigation_key = false;
                        ui.held.clear();
                        ui.ime_held.clear();
                        ui.terminal_presses.clear();
                        elastic::cancel_bar_drag(ui.host_window.window_id());
                        ui.release_text_drags();
                        ui.bar_release(cx);
                        ui.cancel_tab_touch(win, cx);
                        if ui.dragging_tab.is_some() {
                            ui.cancel_tab_drag(win, cx);
                        } else {
                            ui.tab_press = None;
                        }
                        ui.toasts.cancel_touches();
                        ui.touch_selection.cancel_contacts();
                        if !keep_dictation {
                            leave_dictation(ui, win, cx);
                        }
                        #[cfg(target_os = "android")]
                        if keep_dictation {
                            // Key strip state goes; the microphone press keeps its finger.
                            ui.touch.focus_lost();
                            let started = std::time::Instant::now();
                            ui.dictation_blur = Some(started);
                            cx.spawn_in(win, async move |ui, cx| {
                                cx.background_executor().timer(BRIEF_BLUR).await;
                                let _ = ui.update_in(cx, |ui, win, cx| {
                                    if blur_expired(ui.dictation_blur, started, win.is_window_active()) {
                                        leave_dictation(ui, win, cx);
                                    }
                                });
                            })
                            .detach();
                        }
                        // A phone app left the screen (RemoteClient._notification_body).
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        {
                            ui.stream_background = true;
                            let acks = ui.release_all_video();
                            let r = ui.send_video_acks(acks);
                            ui.result(r, cx);
                            let r = ui.select(ui.tab);
                            ui.result(r, cx);
                        }
                        // Release retired frames and retained transition textures when
                        // leaving the foreground so background RSS stays small and
                        // cross-device textures are never reused after GPU recovery.
                        for picture in ui.retired_previews.drain(..) {
                            let _ = win.drop_image(picture.image);
                        }
                        ui.frame_views.prune();
                        ui.graphics.release_unused(win);
                        ui.clear_departure();
                        ui.clear_retired_tabs();
                        ui.session_flight = None;
                        ui.flat_lens.cancel_session_bind();
                        ui.docks.freeze = None;
                        ui.cancel_strip_motion();
                        ui.fit_motion = None;
                        #[cfg(not(native_metal))]
                        {
                            ui.workspace_scaled = false;
                            // Android delays scenery cleanup across transient activity pauses.
                            #[cfg(all(not(any(target_os = "android", target_os = "ios")), feature = "world-preview", wgpu_renderer))]
                            if let Some(scene) = &ui.preview {
                                scene.borrow_mut().release_inactive_gpu();
                            }
                            graphics::clear_wgpu_cache();
                            flat_world::clear_wgpu_cache();
                            session_transition::clear_wgpu_cache();
                            dock_slide::clear_wgpu_cache();
                        }
                        cx.notify();
                    }
                })
                .detach();
                // A real pause after a bare focus loss changes no activation.
                #[cfg(target_os = "android")]
                {
                    let app = cx.to_async();
                    gpui_mobile::android::jni::on_activity_pause(move || {
                        let _ = app.update(|cx| {
                            for handle in cx.windows() {
                                let _ = handle.update(cx, |root, win, cx| {
                                    if let Ok(desktop) = root.downcast::<Desktop>() {
                                        desktop.update(cx, |ui, cx| {
                                            // The blur's timer ends a recording that stays away.
                                            let paused = gpui_mobile::android::jni::activity_paused();
                                            let waiting = ui.dictation_blur.is_some() || !paused;
                                            if !(waiting && blur_keeps_dictation(paused, ui.dictation.recording(), ui.dictation.closing_async())) {
                                                leave_dictation(ui, win, cx);
                                            }
                                            // A pause after a bare focus loss that outlived its grace.
                                            #[cfg(all(feature = "world-preview", wgpu_renderer))]
                                            if ui.preview_activity.pause(std::time::Instant::now())
                                                && let Some(scene) = &ui.preview
                                            {
                                                scene.borrow_mut().release_inactive_gpu();
                                            }
                                        });
                                    }
                                });
                            }
                        });
                    });
                }
                // Every surface is suspended: no repaint can reopen the mesh.
                // The hook holds only the app; windows are found when it runs.
                #[cfg(all(target_os = "ios", feature = "world-preview", wgpu_renderer))]
                {
                    let app = cx.to_async();
                    gpui_mobile::ios::ffi::on_enter_background(move || {
                        let _ = app.update(|cx| {
                            for handle in cx.windows() {
                                let _ = handle.update(cx, |root, _, cx| {
                                    if let Ok(desktop) = root.downcast::<Desktop>() {
                                        desktop.update(cx, |ui, _| {
                                            if let Some(scene) = &ui.preview {
                                                scene.borrow_mut().release_inactive_gpu();
                                            }
                                        });
                                    }
                                });
                            }
                        });
                    });
                }
                #[cfg(target_os = "macos")]
                framing::listen_for_sidecar(window, cx);
                #[cfg(target_os = "macos")]
                tab_bar::listen_for_bar_presses(window, cx);
                #[cfg(target_os = "macos")]
                // One per window: the server in front keeps it.
                let pinch_monitor = (!behind).then(|| framing::listen_for_pinch(window, cx)).flatten();
                #[cfg(not(target_os = "macos"))]
                framing::listen_for_pinch(window, cx);
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                cx.spawn(async move |this, cx| {
                    while receiver.recv().await.is_ok() {
                        let running = this.update(cx, |ui: &mut Desktop, cx| match ui.poll_live(cx) {
                            Ok(changed) => {
                                if changed {
                                    ui.redraw_for_news(cx);
                                }
                                ui.wake.rearm();
                                true
                            }
                            Err(e) => {
                                ui.lose_server(e, cx);
                                cx.notify();
                                true
                            }
                        });
                        if !matches!(running, Ok(true)) {
                            break;
                        }
                    }
                })
                .detach();
                let touch = touch::Controls::default();
                let docks = dock::DockLayout::for_window(&settings, touch.enabled, monitor_peer);
                let mut desktop = Desktop {
                    #[cfg(target_os = "android")]
                    dictation_blur: None,
                    #[cfg(all(feature = "world-preview", wgpu_renderer))]
                    preview: None,
                    #[cfg(all(feature = "world-preview", wgpu_renderer))]
                    preview_selection: None,
                    #[cfg(all(feature = "world-preview", wgpu_renderer))]
                    flat_terminal: None,
                    #[cfg(all(feature = "world-preview", wgpu_renderer))]
                    loading_world: None,
                    #[cfg(all(target_os = "android", feature = "world-preview", wgpu_renderer))]
                    preview_activity: PreviewActivity::Active,
                    #[cfg(all(any(target_os = "ios", target_os = "android"), feature = "world-preview", wgpu_renderer))]
                    _preview_warning: {
                        let owner = cx.weak_entity();
                        cx.on_memory_warning(move |cx| {
                            let _ = owner.update(cx, |ui, _| {
                                #[cfg(target_os = "ios")]
                                let release = gpui_mobile::ios::ffi::backgrounded();
                                #[cfg(target_os = "android")]
                                let release = ui.preview_activity.memory_warning();
                                if let Some(scene) = &ui.preview {
                                    if release {
                                        scene.borrow_mut().release_gpu();
                                    } else {
                                        scene.borrow_mut().trim_visible_gpu();
                                    }
                                }
                            });
                        })
                    },
                    world,
                    profile_overlay,
                    mod_focus: None,
                    strips_want_samples: false,
                    decorations: Default::default(),
                    mod_panels: std::cell::RefCell::new(mod_panel::Panels::new(&settings, cx)),
                    started: std::time::Instant::now(),
                    composition: Default::default(),
                    dictation: Default::default(),
                    draft_touch: Default::default(),
                    hands: Default::default(),
                    hand_carry: Default::default(),
                    hand_motion: Default::default(),
                    hand_monitors: Default::default(),
                    toasts: Default::default(),
                    touch,
                    direct_touch: Default::default(),
                    touch_selection: Default::default(),
                    remote_swipe: Default::default(),
                    pan: None,
                    right_press: None,
                    right_release_handled: false,
                    geometry: None,
                    drop_motion: None,
                    shared_move: None,
                    pane_scene: Default::default(),
                    settle: Default::default(),
                    glide: None,
                    pending_drop: None,
                    regroup_focus: None,
                    strip_drop: None,
                    session_drop: None,
                    arriving: None,
                    drag_switches: Vec::new(),
                    transfer_close: None,
                    preview_transfer: None,
                    docks,
                    resource_samples: Default::default(),
                    resource_subscription: None,
                    system_usage: Value::Null,
                    system_usage_offered: false,
                    system_usage_subscription: None,
                    strip_owner: cx.entity_id(),
                    host_window: window.window_handle(),
                    resource_server: String::new(),
                    server_platform: String::new(),
                    remote_initial_session: None,
                    restoring_session: None,
                    empty_session: Default::default(),
                    remote_url: None,
                    remote_password: None,
                    remote_status: None,
                    ssh_tunnel: None,
                    ssh_sign_in: None,
                    local_return: None,
                    home_view: None,
                    parked_server: None,
                    session_switching: None,
                    session_status: String::new(),
                    monitor_assignments: Vec::new(),
                    empty_views: BTreeMap::new(),
                    empty_slot: None,
                    resource_revision: 0,
                    resource_cache: Default::default(),
                    link_patterns,
                    local_mouse: None,
                    pointer_capture: None,
                    link_press: None,
                    link_hover: None,
                    link_menu: None,
                    mouse_bindings: mouse_bindings::initial(settings.settings.terminal.as_ref()),
                    key_bindings: commands::terminal_key_bindings(&settings),
                    session_environment: rename::local_session_defaults().environment,
                    selection_word_boundaries: settings.settings.terminal.as_ref()
                        .and_then(|t| t.selection_word_boundaries.as_deref()).map(|s| s.chars().collect()),
                    copy_on_select: selection::configured(settings.settings.terminal.as_ref().and_then(|t| t.copy_on_select)),
                    wheel_pending: Default::default(),
                    scroll_gestures: Default::default(),
                    bar_input: Default::default(),
                    selection_scroll: None,
                    selection_generation: 0,
                    scroll_multiplier: settings.settings.terminal.as_ref().and_then(|t| t.scroll_multiplier)
                        .unwrap_or(1.).clamp(0., 100.),
                    settings,
                    tab_menu: Default::default(),
                    palette: Default::default(),
                    palette_watch: Default::default(),
                    palette_history: Default::default(),
                    address: Default::default(),
                    browser_menu: Default::default(),
                    browser_toolbar_menu: None,
                    browser_presentation: Default::default(),
                    find: Default::default(),
                    browser_motion: Default::default(),
                    browser_input: Default::default(),
                    monitor: None,
                    monitor_peer: None,
                    monitor_apply: None,
                    monitor_dialog: None,
                    monitor_window_count: None,
                    monitor_display: None,
                    main_work_window,
                    title_state: None,
                    placement: None,
                    restore_placement: None,
                    remote_peer_pending: monitor_peer,
                    graph: Default::default(),
                    expansion: Default::default(),
                    filetree: None,
                    prefix: false,
                    prefix_trigger: None,
                    held: Default::default(),
                    sessions: Value::Null,
                    stops_when_empty: false,
                    workspace: String::new(),
                    last_session: String::new(),
                    session_tabs: BTreeMap::new(),
                    last_pane_by_tab: BTreeMap::new(),
                    sidebar: false,
                    held_zooms: Default::default(),
                    reveal_tab: None,
                    created_tab: None,
                    creations: Vec::new(),
                    key_zoom: None,
                    tab_hit_bounds: Default::default(),
                    hovered_header: None,
                    title_context: None,
                    empty_context: None,
                    dragging_tab: None,
                    tab_press: None,
                    popup_menus: Default::default(),
                    lists: Default::default(),
                    tab_strip: Default::default(),
                    tab_drag: Default::default(),
                    hovered_tab: None,
                    detach_transfer: None,
                    presentation: None,
                    frame_input: None,
                    editor: None,
                    checkpoints: Default::default(),
                    close_request: None,
                    pending_close: None,
                    reported_focus: None,
                    cursor_epoch: std::time::Instant::now(),
                    text_epoch: std::time::Instant::now(),
                    close_state: Default::default(),
                    confirm_selected: false,
                    cancel_close_focus: cx.focus_handle(),
                    kill_server_focus: cx.focus_handle(),
                    message_focus: cx.focus_handle(),
                    log_focus: cx.focus_handle(),
                    confirm_close_focus: cx.focus_handle(),
                    default_size: 18,
                    font_config: Value::Null,
                    connection,
                    connection_generation: 0,
                    wake,
                    wake_sender,
                    reconnecting: false,
                    terminal_typing: false,
                    resume_reconnect: Rc::default(),
                    focus,
                    state: Default::default(),
                    cursor_trail_delay: 1,
                    session_effect,
                    session_flight: None,
                    tab_effect,
                    departure: None,
                    retired_tabs: Vec::new(),
                    transition_tabs: Default::default(),
                    closed_tab: None,
                    #[cfg(target_os = "macos")]
                    animation_frame_fallback: None,
                    tab_previews: Default::default(),
                    painted_tab: None,
                    painted_indicators: false,
                    indicator_fade: Default::default(),
                    handle_fade: Default::default(),
                    painted_area: [0.; 4],
                    painted_ink: Default::default(),
                    painted_navigation_zoom: 1.,
                    painted_strips: Vec::new(),
                    painted_strip_fade: 0.,
                    painted_graph: Default::default(),
                    pane_rects: Default::default(),
                    tab: None,
                    pane: None,
                    bell_flashes: BTreeMap::new(),
                    subscribed: vec![],
                    titles: Default::default(),
                    pinned_tabs: Default::default(),
                    pending_pane_focus: None,
                    pane_focus_ticket: None,
                    deferred_expansion: None,
                    camera_motion: Default::default(),
                    title_layouts: Default::default(),
                    metadata: Default::default(),
                    mirrors: Default::default(),
                    published_themes: Default::default(),
                    pending_themes: Default::default(),
                    literal_navigation_key: false,
                    navigator_bindings: Value::Null,
                    navigation_inputs: Default::default(),
                    navigation_held: Default::default(),
                    ime_held: Default::default(),
                    terminal_presses: Default::default(),
                    navigator_algorithm: String::new(),
                    remote_check_ticket: None,
                    navigator_config_ticket: None,
                    chromium_focus_request: None,
                    focus_request: None,
                    focus_queue: Default::default(),
                    workspace_requests: Default::default(),
                    transferred_panes: Default::default(),
                    transfer_sources: Default::default(),
                    frontend: Default::default(),
                    workspace_topology_ready: false,
                    frames: Default::default(),
                    offscreen_terminals: Default::default(),
                    terminal_decorations: Default::default(),
                    graphics: Default::default(),
                    pending_terminal_assets: Default::default(),
                    retired_previews: vec![],
                    png_decodes: Default::default(),
                    browsers: Default::default(),
                    browser_parts: Default::default(),
                    video: Default::default(),
                    video_wake,
                    browser_streams: Default::default(),
                    video_viewports: Default::default(),
                    stream_background: false,
                    background_server: false,
                    #[cfg(target_os = "macos")]
                    pinch_monitor,
                    disconnecting: false,
                    pending_tab_tiling: Default::default(),
                    pending_physics: Default::default(),
                    tiling_defaults_synced: None,
                    fresh_session: None,
                    tiling_requests: Default::default(),
                    pending_monitor_family_tab: None,
                    browser_pages: Default::default(),
                    browser_resolution: Default::default(),
                    browser_scale: Default::default(),
                    browser_restarts: Default::default(),
                    browser_info: Default::default(),
                    browser_clipboards: Default::default(),
                    browser_notice: Default::default(),
                    favicons: Default::default(),
                    page_drag: None,
                    page_scroll: Default::default(),
                    browser_primary: Default::default(),
                    zoomed_out: Default::default(),
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    gpu: chromium_gpu::Gpu::new(window, gpu_wake),
                    upload_input: Default::default(),
                    pane_drop_replies: BTreeMap::new(),
                    upload_replies: vec![],
                    staged_drops: vec![],
                    requests: vec![],
                    fonts: Default::default(),
                    background,
                    launch_options: launch_options.clone(),
                    backdrop: effective_backdrop.clone(),
                    sync_background: swapped,
                    sync_window: swapped || sync_ui_scale,
                    pane_fill,
                    pane_radius,
                    world_settings: world_settings.clone(),
                    view_state: Default::default(),
                    typing_camera_intensity: 1.,
                    adaptive: Default::default(),
                    flat_lens: Default::default(),
                    flat_surface: Default::default(),
                    flat_snapshot: Default::default(),
                    typing_pane: Default::default(),
                    framing: Default::default(),
                    previous_framing: Default::default(),
                    fit_motion: None,
                    #[cfg(not(native_metal))]
                    workspace_scaled: false,
                    fit_requested: false,
                    tile_slide: None,
                    held_panes: Default::default(),
                    reflows: Default::default(),
                    frame_views: Default::default(),
                    fit_fallback: None,
                    resize_anchor: None,
                    carried_out: Vec::new(),
                    leaving_panes: Vec::new(),
                    inset_shift: [0.; 2],
                    pending_reveal: None,
                    close_reveal: None,
                    split_view: None,
                    tab_motion: Default::default(),
                    attention: Default::default(),
                    wheel: Default::default(),
                    magnet: Default::default(),
                    main_size: Default::default(),
                    navigation: Default::default(),
                    previous_navigation: Default::default(),
                    tab_views: Default::default(),
                    messages: Default::default(),
                    servers: None,
                    remote_access: Default::default(),
                    osc_clipboard: Default::default(),
                };
                // The world this window opened in reads its own table.
                desktop.apply_world_settings();
                if desktop.settings.settings.effects.as_ref().and_then(|e| e.profile.as_deref()) == Some("off") {
                    desktop.decorations.sync_profile_off_hold(true);
                }
                if let Some(saved) = saved {
                    saved.restore_controls(&mut desktop, saved_docks.as_ref(), window, cx);
                    desktop.restore_placement = Some(saved);
                } else if let Some(docks) = saved_docks {
                    desktop.restore_docks(&docks, window, cx);
                }
                if !monitor_peer { desktop.open_user_panels(cx); }
                // Poll after construction so session observers can read every other window.
                let ready = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = ready.update(cx, |ui, cx| {
                        let result = ui.poll(cx).map(|_| ());
                        ui.result(result, cx);
                        cx.notify();
                    });
                });
                desktop.placement = placement::Saved::capture(&desktop, window, cx);
                desktop
    };
    let handle = match into {
        Some(handle) if behind => {
            background_servers::add(handle, build, cx)?;
            return Ok(handle);
        }
        Some(handle) => {
            background_servers::swap_root(handle, |window, cx| { window.replace_root(cx, build); }, cx)?;
            return Ok(handle);
        }
        None => cx.open_window(options, move |window, cx| {
            #[cfg(target_os = "macos")]
            if let Some(config) = live_blur {
                set_live_blur(window, config.as_ref(), true);
            }
            #[cfg(windows)]
            window_frame::round_corners(window);
            cx.new(|cx| build(window, cx))
        })?,
    };
    #[cfg(target_os = "macos")]
    if !carried && let Some(display) = display {
        placement::finish_open(handle, display, bounds, cx);
    }
    Ok(handle)
}

/// Whether the active input source composes text (Korean, Japanese, Chinese).
/// Where an input method composes: the search status prompt during terminal
/// search, nothing during copy-mode navigation or Quick Select, otherwise the
/// terminal cursor tracked even while a TUI hides it.
fn composition_cursor(frame: &Frame, mirror: Option<&Mirror>) -> Option<[u16; 2]> {
    if let Some(m) = mirror {
        if m.tools.mode() == Some("search") && frame.rows > 0 && frame.columns > 0 {
            let status = m.tools.status();
            let typed = status.split("  [").next().unwrap_or(&status);
            let col: u16 = typed
                .chars()
                .map(|c| if unicode_width::UnicodeWidthChar::width(c).unwrap_or(1) > 1 { 2u16 } else { 1u16 })
                .sum();
            return Some([col.min(frame.columns.saturating_sub(1)), frame.rows - 1]);
        }
        if m.tools.active() {
            return None;
        }
    }
    frame_view::caret(frame, mirror.and_then(|m| m.logical_cursor))
}

fn input_method_active(_window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn gft_input_method_active() -> bool;
        }
        unsafe { gft_input_method_active() }
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::UI::Input::Ime::{IME_CMODE_NATIVE, ImmGetContext, ImmGetConversionStatus, ImmGetOpenStatus, ImmReleaseContext};
        let Ok(handle) = HasWindowHandle::window_handle(_window) else { return false };
        let RawWindowHandle::Win32(raw) = handle.as_raw() else { return false };
        let hwnd = raw.hwnd.get() as *mut std::ffi::c_void;
        unsafe {
            let context = ImmGetContext(hwnd);
            if context.is_null() { return false; }
            let (mut conversion, mut sentence) = (0, 0);
            let active = ImmGetOpenStatus(context) != 0
                && ImmGetConversionStatus(context, &mut conversion, &mut sentence) != 0
                && conversion & IME_CMODE_NATIVE != 0;
            ImmReleaseContext(hwnd, context);
            active
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}

impl Desktop {
    /// Polls the server, or reports no change while the connection is lost:
    /// wakes from video or the GPU keep arriving while reconnecting.
    fn poll_live(&mut self, cx: &mut Context<Self>) -> Result<bool> {
        if self.messages.server_lost() {
            return Ok(false);
        }
        self.poll(cx)
    }

    /// Resets the tab strip for a session change. A tab drag the change does
    /// not carry (a close, any other switch, a lost connection) ends like
    /// Escape (`cancel_tab_drag`): its app-wide preview, live tear-off window
    /// and drop hints go now and the pointer drag stops, so none outlives it.
    /// The tab stays where it is: no switch back to the drag's origin is sent.
    fn reset_session_tab_strip_for(&mut self, preview_switch: bool, cx: &mut Context<Self>) {
        let ends = session_change_ends_tab_drag(self.dragging_tab.is_some(), preview_switch);
        self.reset_session_tab_strip(preview_switch);
        if !ends {
            return;
        }
        mod_panel::set_sessions_drop_hint(None, cx);
        tab_preview::hide(cx);
        tab_bar::live_tear::close(cx);
        pane_drag::window_drop::clear(cx);
        if cx.has_active_drag() {
            // Session events arrive without the window; stop the drag once
            // this update ends. Its release then finds no tab to drop.
            let host = self.host_window;
            cx.defer(move |cx| {
                let _ = host.update(cx, |_, window, cx| cx.stop_active_drag(window));
            });
        }
    }

    fn discard_connection_requests(&mut self, cx: &mut Context<Self>) {
        self.connection_generation += 1;
        self.clear_browser_menu_state();
        main_menu::clear_transient_workspace_popups(
            &mut self.empty_context,
            &mut self.browser_toolbar_menu,
            &mut self.messages.menu,
        );
        self.discard_native_notifications(cx);
        self.remote_peer_pending = false;
        self.ime_held.clear();
        self.terminal_presses.clear();
        self.expansion = Default::default();
        self.filetree = None;
        self.tab_menu.cancel_activation();
        self.navigation_inputs.clear();
        self.arriving = None;
        self.strip_drop = None;
        self.regroup_focus = None;
        self.mod_focus = None;
        self.pending_reveal = None;
        self.view_state.clear_instant_reveal();
        self.remote_check_ticket = None;
        self.navigator_config_ticket = None;
        self.chromium_focus_request = None;
        self.focus_request = None;
        self.focus_queue.clear();
        self.graph.pending_edits.clear();
        self.graph.visual_edits.clear();
        self.graph.undo = Default::default();
        self.drag_switches.clear();
        self.transfer_close = None;
        self.preview_transfer = None;
        self.reset_session_tab_strip_for(false, cx);
        self.reset_attention();
        self.empty_session = Default::default();
        self.close_state.clear_session_commands();
        self.browser_clipboards.clear();
        self.browser_restarts.clear();
        self.video.clear();
        self.pane_drop_replies.clear();
        self.upload_replies.clear();
        self.upload_input = Default::default();
        self.staged_drops.clear();
        self.requests.clear();
        self.creations.clear();
        self.main_size.pending_creates.clear();
        self.workspace_requests.clear();
        self.session_switching = None;
        self.session_status.clear();
        self.transferred_panes.clear();
        for (_, (source, panes)) in std::mem::take(&mut self.transfer_sources) {
            let _ = source.update(cx, |ui, cx| {
                let r = ui.restore_transferred_panes(&panes);
                ui.result(r, cx);
                cx.notify();
            });
        }
        self.tiling_requests.clear();
        self.pending_physics.clear();
        if let Some(DetachRequest::Transfer { source: Some((source, panes)), .. }) = self.detach_transfer.take() {
            let _ = source.update(cx, |ui, cx| {
                let r = ui.restore_transferred_panes(&panes);
                ui.result(r, cx);
                cx.notify();
            });
        }
        self.pane_focus_ticket = None;
        self.deferred_expansion = None;
        self.frontend = Default::default();
        self.cancel_remote_settings(cx);
        self.cancel_monitor_apply("Session connection closed", cx);
        if let Some(member) = &self.monitor { member.connection_changed(self.host_window); }
    }

    /// Reports a broken server connection once and starts reconnecting.
    /// Every poll failure counts: re-attaching also recovers from a bad frame.
    fn lose_server(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        if self.messages.server_lost() {
            return;
        }
        self.discard_connection_requests(cx);
        self.osc_clipboard.clear();
        self.close_request = None;
        self.lose_dictation_connection();
        if messages::is_disconnect(&error) {
            // Stop input immediately. A transient socket loss can recover on the first dial.
            self.disconnected_notice(cx);
            self.messages.lose_server(None);
        } else {
            self.messages.lose_server(Some(error.to_string()));
        }
        self.storage_disconnected(cx);
        cx.notify();
        self.reconnect(cx);
        // UI-12: the card reads Connecting until a redial fails, whatever
        // broke the link; a link nothing redials is Offline at once.
        if self.remote_url.is_some() {
            self.set_remote_status(Some(servers::Status::lost(self.reconnecting, &error.to_string())), cx);
        }
        if !self.reconnecting { self.recovery_stopped(&error, cx); }
    }

    /// Re-attaches a lost server in the background: at once, then with
    /// `reconnect_delay` backoff (250 ms doubling, at most 30 s). A network
    /// window signs in again ([`Self::reconnect_remote`]).
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.reconnecting {
            return;
        }
        if self.connection.client.is_remote() {
            self.reconnect_remote(cx);
            return;
        }
        self.reconnecting = true;
        let descriptor = self.connection.descriptor.clone();
        let workspace = if self.workspace.is_empty() { self.last_session.clone() } else { self.workspace.clone() };
        cx.spawn(async move |this, cx| {
            let mut failures = 0;
            loop {
                let (path, name) = (descriptor.clone(), workspace.clone());
                let attempt = cx
                    .background_executor()
                    .spawn(async move { Self::attach_workspace(&path, name) })
                    .await;
                let connection = match attempt {
                    Ok(connection) => connection,
                    Err(_) => {
                        if this.upgrade().is_none() { return; }
                        cx.background_executor()
                            .timer(graffitty_client_core::transport::reconnect_delay(failures))
                            .await;
                        failures += 1;
                        if this.upgrade().is_none() {
                            return;
                        }
                        continue;
                    }
                };
                let _ = this.update(cx, |ui, cx| {
                    let result = ui.adopt_connection(connection, cx);
                    ui.reconnecting = false;
                    if let Err(error) = result {
                        eprintln!("Retrying workspace attachment: {error:#}");
                        ui.reconnect(cx);
                    }
                    cx.notify();
                });
                return;
            }
        })
        .detach();
    }

    /// RemoteConnection._network_failed: a dropped network link signs in
    /// again with the same password, at once and then with backoff (cut
    /// short when the app comes back), and returns to its session. Every
    /// network failure retries; a rejected password stops it, and a
    /// second factor asks for its code ([`Self::ask_redial_code`]).
    fn reconnect_remote(&mut self, cx: &mut Context<Self>) {
        let Some(target) = servers::redial_target(
            self.remote_url.as_deref(),
            self.remote_password.as_deref(),
            self.ssh_sign_in.as_ref(),
        ) else { return };
        self.reconnecting = true;
        let resume = self.resume_reconnect.clone();
        resume.set(false);
        let session = graffitty_client_core::remote_state::reconnect_preference(
            &self.workspace,
            self.restoring_session.as_ref().map(|(_, target)| target.as_str()),
            self.remote_initial_session.as_deref(),
            &self.last_session,
        ).to_owned();
        cx.spawn(async move |this, cx| {
            let mut failures = 0;
            loop {
                let (profile, endpoint, secret) = (target.profile.clone(), target.endpoint.clone(), target.password.clone());
                let attempt = cx
                    .background_executor()
                    .spawn(async move {
                        let stream = servers::saved_stream(&profile);
                        servers::sign_in_streaming(&endpoint, &secret, stream)
                    })
                    .await;
                let connection = match attempt {
                    Ok(graffitty_client_core::transport::Authentication::Connected(link)) => crate::commands::remote_connection(link, &target.profile),
                    Ok(graffitty_client_core::transport::Authentication::CodeRequired(pending)) => {
                        let _ = this.update(cx, |ui, cx| {
                            if !servers::redial_still_active(ui.reconnecting, target.ssh, ui.ssh_sign_in.is_some()) {
                                return;
                            }
                            ui.reconnecting = false;
                            ui.remote_initial_session = Some(session);
                            ui.ask_redial_code(pending, cx);
                            cx.notify();
                        });
                        return;
                    }
                    // A protocol mismatch needs an update, not another dial.
                    Err(error) if !graffitty_client_core::transport::rejected_login(&error) && servers::incompatible(&error).is_none() => {
                        let status = servers::Status::redial(Some(&error.to_string()));
                        let active = this
                            .update(cx, |ui, cx| {
                                if !servers::redial_still_active(ui.reconnecting, target.ssh, ui.ssh_sign_in.is_some()) {
                                    return false;
                                }
                                ui.set_remote_status(Some(status), cx);
                                true
                            })
                            .unwrap_or(false);
                        if !active {
                            return;
                        }
                        let delay = graffitty_client_core::transport::reconnect_delay(failures);
                        failures += 1;
                        if wait_or_resume(cx, delay, &resume).await {
                            failures = 0;
                        }
                        let active = this
                            .update(cx, |ui, _| {
                                servers::redial_still_active(ui.reconnecting, target.ssh, ui.ssh_sign_in.is_some())
                            })
                            .unwrap_or(false);
                        if !active {
                            return;
                        }
                        continue;
                    }
                    Err(error) => Err(error),
                };
                let _ = this.update(cx, |ui, cx| {
                    if !servers::redial_still_active(ui.reconnecting, target.ssh, ui.ssh_sign_in.is_some()) {
                        return;
                    }
                    ui.reconnecting = false;
                    match connection {
                        Ok(connection) => {
                            ui.remote_initial_session = Some(session);
                            if let Err(error) = ui.adopt_connection(connection, cx) {
                                eprintln!("Retrying workspace attachment: {error:#}");
                                ui.reconnect(cx);
                            }
                        }
                        Err(error) => {
                            ui.recovery_stopped(&error, cx);
                            ui.messages.restore_server();
                            ui.messages.lose_server(Some(format!("{error:#}")));
                            let status = servers::Status::failure(&error);
                            if graffitty_client_core::transport::rejected_login(&error)
                                && let Some(url) = ui.remote_url.clone()
                            {
                                servers::password_rejected(&url, status.clone(), cx);
                            }
                            ui.set_remote_status(Some(status), cx);
                        }
                    }
                    cx.notify();
                });
                return;
            }
        })
        .detach();
    }

    fn reset_workspace_edits(&mut self) {
        if let Some(ticket) = self.main_size.ticket {
            self.connection.client.cancel_request(ticket);
        }
        // A late focus reply otherwise loses its ticket and reaches the generic
        // error banner. A tiling retry must never target the incoming session.
        self.pending_pane_focus = None;
        // The drop's reply or retry belonged to the previous connection.
        self.pending_drop = None;
        self.pending_tab_tiling.clear();
        self.pending_physics.clear();
        self.deferred_expansion = None;
        cancel_layout_requests(
            &mut self.requests,
            self.pane_focus_ticket.take(),
            std::mem::take(&mut self.tiling_requests),
            |ticket| self.connection.client.cancel_request(ticket),
        );
        self.tiling_defaults_synced = None;
        self.main_size = Default::default();
        self.browser_streams.get_mut().clear();
        self.video_viewports.clear();
        self.browser_pages.clear();
        self.browser_resolution.clear();
        self.browser_scale.clear();
        self.workspace_topology_ready = false;
    }

    fn adopt_connection(&mut self, mut connection: Connection, cx: &mut Context<Self>) -> Result<()> {
        // See Client::relay_reads.
        connection.client.relay_reads()?;
        let sender = self.wake_sender.clone();
        let wake = connection.client.wakeup()?.subscribe(move || {
            let _ = sender.try_send(());
        })?;
        // Ready can temporarily clear the workspace before session_switched.
        // Keep the active tab while the new connection restores that session.
        if self.workspace_topology_ready && let Some(tab) = self.tab {
            self.session_tabs.insert(self.workspace.clone(), tab);
        }
        self.reset_workspace_edits();
        self.discard_connection_requests(cx);
        // A restarted server lost every terminal's theme: each restored pane's
        // first scene schedules its theme again.
        self.published_themes.clear();
        // The replacement server has yet to report its inventory. An empty
        // list from the old connection must not enable first-session creation.
        self.sessions = Value::Null;
        let previous = self.connection.descriptor.clone();
        self.connection.hand_off_owner(&mut connection);
        self.connection = connection;
        self.adopt_attention_connection();
        self.wake = wake;
        // The new server session starts with nothing subscribed: `select`
        // subscribes the shown panes again, and pages offer GPU frames again.
        self.resource_subscription = None;
        self.system_usage_subscription = None;
        self.system_usage = Value::Null;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.gpu.forget_server();
        self.messages.restore_server();
        self.reconcile_dictation_target();
        self.toasts.clear_disconnect();
        if previous != self.connection.descriptor {
            self.storage_left_server(&previous, cx);
        }
        self.set_remote_status(None, cx);
        // Ready is queued: poll it now.
        let _ = self.wake_sender.try_send(());
        Ok(())
    }
}


/// The panes, with their metadata, of closed tabs Push/Pull still draws.
fn closed_panes(tabs: &BTreeMap<u64, Rc<TransitionTab>>) -> impl Iterator<Item = (u64, &Value)> {
    tabs.values().filter_map(|tab| tab.closed.as_ref()).flat_map(|closed| closed.metadata.iter().map(|(&id, meta)| (id, meta)))
}

/// The panes to stream: the shown `ids` first, then the panes of the tabs
/// Push/Pull still draws (`leaving`), without repeats or panes handed to
/// another window, at most `max` in all.
fn streamed_panes<'a>(
    ids: &[SessionId],
    leaving: impl IntoIterator<Item = &'a SessionId>,
    transferred: &std::collections::BTreeSet<u64>,
    max: usize,
) -> Vec<SessionId> {
    let mut stream = ids.to_vec();
    for pane in leaving {
        if stream.len() >= max {
            break;
        }
        if !stream.contains(pane) && !transferred.contains(&pane.0) {
            stream.push(*pane);
        }
    }
    stream
}

/// A mobile activation can reselect the previous tab while a new connection
/// is still choosing its session. Only its own topology can authorize pane IDs.
/// Empty selections still retire local frames on session close.
/// `stream` is `desired` plus the panes of tabs Push/Pull still draws.
fn pane_subscription_due(
    topology_ready: bool, workspace: &str, displayed: &[SessionId],
    streamed: &[SessionId], desired: &[SessionId], stream: &[SessionId],
) -> bool {
    (desired.is_empty() || (topology_ready && !workspace.is_empty()))
        && (displayed != desired || streamed != stream)
}

/// Automatic workspace-bound media commands wait for an online connection
/// whose selected workspace has delivered topology and has no pending
/// session switch or transfer on the wire.
fn workspace_media_ready(
    server_lost: bool,
    topology_ready: bool,
    workspace: &str,
    pending_workspace_requests: bool,
) -> bool {
    !server_lost && topology_ready && !workspace.is_empty() && !pending_workspace_requests
}

/// Whether a new tile takes room from the others. Floating windows also pass
/// Window::in_main, but leave the tiles as they are.
fn added_main_tile(
    old: &graffitty_workspace_core::tiling::TabLayout,
    new: &graffitty_workspace_core::tiling::TabLayout,
) -> bool {
    new.enabled && new.windows.iter().any(|w| w.in_main() && old.window(&w.key).is_none())
}

/// Pane-targeted commands require a ready workspace with no pending
/// switch/transfer and a pane still owned by this workspace (not handed off
/// to another window).
fn can_target_pane(media_ready: bool, known_pane: bool, transferred: bool) -> bool {
    media_ready && known_pane && !transferred
}

/// What this window shows of a browser: the height its page streams at, zero
/// while paused, and the visible part of a page zoomed past the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StreamView {
    height: u32,
    part: Option<graffitty_client_core::chromium_presentation::PagePart>,
}

impl StreamView {
    fn whole(height: u32) -> Self { Self { height, part: None } }
}

/// Viewport quality/pause hints to send on `chromium_stream`, filtered to
/// currently subscribed panes so unready or backgrounded renders never cache
/// or drop hints across reconnects.
fn next_video_viewports(
    ready: bool,
    streamed: &[SessionId],
    sent: &BTreeMap<u64, StreamView>,
    desired: &BTreeMap<u64, StreamView>,
) -> Option<BTreeMap<u64, StreamView>> {
    if !ready || desired == sent {
        return None;
    }
    let filtered: BTreeMap<u64, StreamView> = desired
        .iter()
        .filter(|(id, _)| streamed.contains(&SessionId(**id)))
        .map(|(&id, &height)| (id, height))
        .collect();
    (filtered != *sent).then_some(filtered)
}

/// Send queued `terminal_asset_request`s for panes streamed by a ready
/// workspace, keeping unready, unsubscribed, or failed sends queued.
fn flush_pending_assets<K: Ord, E>(
    streamed: &[SessionId],
    pending: &mut BTreeMap<u64, std::collections::BTreeSet<K>>,
    mut already_cached: impl FnMut(u64, &K) -> bool,
    mut send: impl FnMut(u64, &K) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    for &SessionId(id) in streamed {
        let Some(assets) = pending.get_mut(&id) else { continue };
        while let Some(asset) = assets.first() {
            if !already_cached(id, asset) {
                send(id, asset)?;
            }
            assets.pop_first();
        }
        pending.remove(&id);
    }
    Ok(())
}

/// Queues pane `id`'s `theme` unless the server already has it. True when queued.
fn schedule_theme<T: PartialEq>(
    published: &BTreeMap<u64, T>,
    pending: &mut BTreeMap<u64, T>,
    id: u64,
    theme: T,
) -> bool {
    if published.get(&id) == Some(&theme) {
        pending.remove(&id);
        false
    } else {
        pending.insert(id, theme);
        true
    }
}

/// Sends each queued terminal theme to a pane the server streams and records
/// it as published. A shown pane still awaiting its subscription keeps its
/// theme without holding up later panes. A pane no longer shown (closed or
/// hidden) or a closing file tree drops it. A failed send stays queued.
fn flush_pending_themes<T, E>(
    streamed: &[SessionId],
    shown: &[SessionId],
    closing: Option<u64>,
    pending: &mut BTreeMap<u64, T>,
    published: &mut BTreeMap<u64, T>,
    mut send: impl FnMut(u64, &T) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    pending.retain(|&id, _| closing != Some(id) && shown.contains(&SessionId(id)));
    for &SessionId(id) in streamed {
        let Some(theme) = pending.get(&id) else { continue };
        send(id, theme)?;
        if let Some(theme) = pending.remove(&id) {
            published.insert(id, theme);
        }
    }
    Ok(())
}

/// Retire only automatic edits belonging to the outgoing workspace.
/// Unrelated replies, including the session switch itself, still have owners.
fn cancel_layout_requests(
    requests: &mut Vec<(u64, Option<&'static str>)>,
    focus: Option<(u64, u64, u64)>,
    tiling: BTreeMap<u64, TilingEdit>,
    mut cancel: impl FnMut(u64),
) {
    let focus = focus.map(|(ticket, _, _)| ticket);
    requests.retain(|(id, _)| Some(*id) != focus && !tiling.contains_key(id));
    for ticket in focus.into_iter().chain(tiling.into_keys()) {
        cancel(ticket);
    }
}

/// Where a Bevy scenery layer mounts so neither sheet shading nor delayed
/// dock/fit stretch transforms capture, freeze, stretch, or recolor it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SceneryMount {
    /// No Bevy scenery layer is active (Flat 2D / Flat 3D).
    None,
    /// Inside `world`: live `pane_glass` samples the scenery even during linear
    /// spark/bolt passes (`warp_canvas`).
    InsideWorld,
    /// On `body`, outside `dock_slide::scaled` and `warp_scenery_canvas`.
    OutsideWorkspaceTransform,
}

fn scenery_mount(has_preview: bool, scenery_shade: bool, workspace_scaled: bool) -> SceneryMount {
    if !has_preview {
        SceneryMount::None
    } else if scenery_shade || workspace_scaled {
        SceneryMount::OutsideWorkspaceTransform
    } else {
        SceneryMount::InsideWorld
    }
}

/// Keep macOS's 17 ms animation fallback armed while a scenery traversal
/// or Main View pane expansion is active even when the terminal is idle, and
/// disarm it once at rest.
#[cfg(any(target_os = "macos", test))]
fn needs_animation_frame_fallback(
    layered_transition: bool,
    flight_active: bool,
    typing_animation: bool,
    world_travelling: bool,
    expanding: bool,
) -> bool {
    layered_transition || flight_active || typing_animation || world_travelling || expanding
}

/// Same-tab fit and reveal motions (including a fit held for its reflow),
/// camera glides and graph pulses advance only when a frame draws, so they
/// keep the macOS 17 ms fallback armed too until they finish.
/// `flow` is the graph flow this frame ticked, if any. Its pulses are
/// bounded: each ends with its wire animation, or half a second unpainted.
/// A message waiting for delivery only blinks and may wait indefinitely, so
/// it never arms the timer by itself.
#[cfg(any(target_os = "macos", test))]
fn motion_needs_animation_frame_fallback(
    fit_motion: Option<&framing::FitMotion>,
    gliding: bool,
    flow: Option<&graffitty_client_core::graph_flow::Flow>,
) -> bool {
    fit_motion.is_some_and(|motion| !motion.finished()) || gliding || flow.is_some_and(|flow| !flow.pulses.is_empty())
}

/// Connects or starts the local session server for a GUI launch. Deferred on
/// Windows until GPUI confirms the process has a visible interactive desktop.
fn connect_startup_session(args: &[String], isolated: bool, language: &str) -> Result<checkpoints::LocalWindow> {
    let mut launch = local_launch()?;
    let mut options = AttachOptions::default();
    video::configure(&mut options);
    launch::attach_options(args, &launch::launch_directory(), true, &mut options);
    launch.shell = options.capabilities["spawn"]["shell"].as_str().map(str::to_owned);
    options
        .capabilities
        .insert("features".into(), json!(osc_clipboard::FEATURES));
    let descriptor = if isolated {
        None
    } else {
        Some(match launch::session_connection(args) {
            Some(path) => path,
            None => local_descriptor()?,
        })
    };
    checkpoints::LocalWindow::connect(descriptor.as_deref(), &launch, options, launch::restore_checkpoint(args).as_deref())
        .map_err(|error| {
            let full = descriptor.as_deref().and_then(graffitty_client_core::server::exhausted_local_directory);
            local_startup_error(error, full, language)
        })
}

fn local_startup_error(error: anyhow::Error, full: Option<PathBuf>, language: &str) -> anyhow::Error {
    use graffitty_client_core::localization::{effective, text};
    let Some(path) = full else { return error };
    let diagnosis = text(effective(None, language), "Storage full");
    anyhow::anyhow!("{error:#}\n{diagnosis} · {}", path.display())
}

#[cfg(test)]
mod startup_diagnosis_tests {
    use super::local_startup_error;

    #[test]
    fn failed_startup_only_adds_confirmed_storage_diagnosis() {
        let failed = || anyhow::anyhow!("connection failed").context("launch");
        assert_eq!(format!("{:#}", local_startup_error(failed(), None, "en")), "launch: connection failed");
        assert_eq!(local_startup_error(failed(), Some("runtime".into()), "en").to_string(),
            "launch: connection failed\nStorage full · runtime");
    }
}

const WINDOWS_NONINTERACTIVE_MESSAGE: &str =
    "Cannot open a Graffitty window: Windows started this process in a non-interactive session without a visible desktop (such as SSH or a background service).\n\
     Launch Graffitty from an interactive Windows desktop session, or use `gft` CLI commands (or `--check-config`) for headless workflows.";

#[cfg(any(target_os = "windows", test))]
fn windows_noninteractive_error(windowed: bool) -> Option<&'static str> {
    (!windowed).then_some(WINDOWS_NONINTERACTIVE_MESSAGE)
}

fn desktop_window_open_error(error: &anyhow::Error, windows: bool) -> String {
    if windows && format!("{error:#}").contains("cannot open windows while headless") {
        return WINDOWS_NONINTERACTIVE_MESSAGE.to_owned();
    }
    format!("Cannot open Graffitty desktop window: {error:#}")
}

/// Consumes an in-flight restore marker on `session_switched` / `session_closed`,
/// returning `true` only when the switch completed for the restored target itself.
fn take_restored_session(
    restoring: &mut Option<(u64, String)>,
    is_switched: bool,
    workspace: Option<&str>,
) -> bool {
    restoring
        .take()
        .is_some_and(|(_, target)| is_switched && workspace == Some(target.as_str()))
}

/// Parks an isolated server owner on a remote window returning to the same
/// descriptor when no live window on that descriptor adopted it.
fn park_returned_owner<T>(
    owner: T,
    owner_descriptor: &std::path::Path,
    parked: &mut Option<T>,
    local_return: Option<&(std::path::PathBuf, String)>,
) -> Option<T> {
    if parked.is_none() && local_return.is_some_and(|(home, _)| home == owner_descriptor) {
        *parked = Some(owner);
        None
    } else {
        Some(owner)
    }
}

/// Whether `reveal_navigation_target` just returned an owner window from a
/// navigated/overview camera into Main View, requiring an immediate Main-size
/// sync on this frame so the landing frame drives and claims Main View.
fn reveal_needs_main_sync(
    owner_window: bool,
    server_lost: bool,
    was_frames_main: bool,
    frames_main: bool,
) -> bool {
    owner_window && !server_lost && !was_frames_main && frames_main
}

/// Workspace coordinates start below the tab bar. Keep panes touching an edge live.
fn outside_workspace([x, y, w, h]: [f32; 4], [width, height]: [f32; 2]) -> bool {
    x + w < 0. || y + h < 0. || x > width || y > height
}

/// An off-screen terminal can still change the tab strip or need a focus or resize tick.
fn scene_needs_redraw(focused: bool, previous: Option<&Frame>, progress: (u8, i16), mirror: &Mirror) -> bool {
    let Some(frame) = previous else { return true };
    focused || mirror.tools.active() || !mirror.drawn_since_resize()
        || progress != (mirror.progress.state, mirror.progress.value)
        || (frame.columns, frame.rows, frame.exited) != (mirror.columns, mirror.rows, mirror.exited)
        || mirror.vt.title().unwrap_or(b"") != frame.title.as_bytes()
}

#[cfg(test)]
mod workspace_edit_tests {
    use super::{
        BTreeMap, SessionId, added_main_tile, bundled_gft_for, can_target_pane, cancel_layout_requests, desktop_window_open_error,
        StreamView, flush_pending_assets, flush_pending_themes, next_video_viewports, pane_subscription_due,
        reveal_needs_main_sync, schedule_theme, streamed_panes, take_restored_session,
        windows_noninteractive_error, workspace_media_ready,
    };
    use std::collections::BTreeSet;

    #[test]
    fn offscreen_requires_a_gap_on_at_least_one_edge() {
        for gap in [1., 0., -1.] {
            for (x, y) in [(-20. - gap, 0.), (100. + gap, 0.), (0., -10. - gap), (0., 80. + gap)] {
                assert_eq!(super::outside_workspace([x, y, 20., 10.], [100., 80.]), gap > 0.);
            }
        }
    }

    #[test]
    fn offscreen_scene_still_redraws_for_shared_state() {
        let mut mirror = super::Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        let (mut frame, _) = mirror.frame_visible(14, 24.).unwrap();
        let progress = (mirror.progress.state, mirror.progress.value);
        let redraw = |focused, previous| super::scene_needs_redraw(focused, previous, progress, &mirror);
        assert!(redraw(false, None));
        assert!(redraw(true, Some(&frame)));
        assert!(!redraw(false, Some(&frame)));
        assert!(super::scene_needs_redraw(false, Some(&frame), (1, 50), &mirror));
        mirror.tools.start(&mut mirror.vt, "copy_mode", "").unwrap();
        assert!(super::scene_needs_redraw(false, Some(&frame), progress, &mirror));
        mirror.tools.cancel();
        frame.columns += 1;
        assert!(super::scene_needs_redraw(false, Some(&frame), progress, &mirror));
        frame.columns -= 1;
        frame.title.push('x');
        assert!(super::scene_needs_redraw(false, Some(&frame), progress, &mirror));
    }

    #[test]
    fn themes_skip_unstreamed_panes_and_drop_closed_ones() {
        // t1 is shown but not yet streamed; t3 closed; t4 is a closing file tree.
        let shown = [SessionId(1), SessionId(2), SessionId(4)];
        let streamed = [SessionId(2), SessionId(4)];
        let mut pending = BTreeMap::from([(1, "a"), (2, "b"), (3, "c"), (4, "d")]);
        let mut published = BTreeMap::new();
        let mut sent = vec![];
        flush_pending_themes(&streamed, &shown, Some(4), &mut pending, &mut published, |id, theme| {
            sent.push((id, *theme));
            Ok::<_, ()>(())
        })
        .unwrap();
        assert_eq!(sent, [(2, "b")], "a waiting pane does not hold up later panes");
        assert_eq!(pending, BTreeMap::from([(1, "a")]), "only the shown, unstreamed pane waits");
        assert_eq!(published, BTreeMap::from([(2, "b")]));
        // Once t1 streams, its theme goes out.
        flush_pending_themes(&[SessionId(1)], &shown, None, &mut pending, &mut published, |_, _| Ok::<_, ()>(()))
            .unwrap();
        assert!(pending.is_empty() && published[&1] == "a");
    }

    #[test]
    fn a_failed_theme_send_stays_queued() {
        let shown = [SessionId(1), SessionId(2)];
        let mut pending = BTreeMap::from([(1, "a"), (2, "b")]);
        let mut published = BTreeMap::new();
        let failed = flush_pending_themes(&shown, &shown, None, &mut pending, &mut published, |id, _| {
            if id == 2 { Err("closed") } else { Ok(()) }
        });
        assert_eq!(failed, Err("closed"));
        assert_eq!((pending, published), (BTreeMap::from([(2, "b")]), BTreeMap::from([(1, "a")])));
    }

    #[test]
    fn a_new_connection_schedules_published_themes_again() {
        let mut published = BTreeMap::from([(5, "dark")]);
        let mut pending = BTreeMap::new();
        assert!(!schedule_theme(&published, &mut pending, 5, "dark"), "the server already has it");
        assert!(pending.is_empty());
        // `adopt_connection`: a restarted server may have lost it.
        published.clear();
        assert!(schedule_theme(&published, &mut pending, 5, "dark"));
        assert_eq!(pending, BTreeMap::from([(5, "dark")]));
    }

    #[test]
    fn reconnect_defers_and_replays_unchanged_video_viewports() {
        assert!(!workspace_media_ready(true, true, "$1", false));
        assert!(!workspace_media_ready(false, false, "$1", false));
        assert!(!workspace_media_ready(false, true, "", false));
        assert!(!workspace_media_ready(false, true, "$1", true));
        assert!(workspace_media_ready(false, true, "$1", false));

        let browser = graffitty_protocol::pane_id::CHROMIUM_BASE + 1;
        let unchanged = BTreeMap::from([(browser, StreamView::whole(720))]);
        let paused = BTreeMap::from([(browser, StreamView::whole(0))]);
        let mut sent = unchanged.clone();
        assert_eq!(next_video_viewports(true, &[SessionId(browser)], &sent, &unchanged), None);

        // New connection clears cached hints; pre-topology renders send nothing.
        sent.clear();
        assert_eq!(next_video_viewports(false, &[], &sent, &unchanged), None);
        assert_eq!(next_video_viewports(false, &[], &sent, &paused), None);
        // Backgrounded reconnect where browser is not yet subscribed neither sends nor caches.
        assert_eq!(next_video_viewports(true, &[], &sent, &unchanged), None);
        assert!(sent.is_empty());

        // Once topology and subscription return, unchanged hints still replay.
        let replay = next_video_viewports(true, &[SessionId(browser)], &sent, &unchanged);
        assert_eq!(replay.as_ref(), Some(&unchanged));
        sent = replay.unwrap();
        assert_eq!(next_video_viewports(true, &[SessionId(browser)], &sent, &unchanged), None);

        // A freshly reconnected paused browser also sends its pause hint.
        sent.clear();
        assert_eq!(next_video_viewports(true, &[SessionId(browser)], &sent, &paused), Some(paused));
    }

    #[test]
    fn reconnect_queues_and_flushes_terminal_assets_without_dropping() {
        let mut pending = BTreeMap::from([
            (7, BTreeSet::from(["a1", "a2"])),
            (8, BTreeSet::from(["b1"])),
        ]);
        let mut sent = Vec::new();

        // Before resubscription, keep all pending requests.
        flush_pending_assets(&[], &mut pending, |_, _| false, |id, k| -> Result<(), &'static str> {
            sent.push((id, *k));
            Ok(())
        })
        .unwrap();
        assert!(sent.is_empty());
        assert_eq!(pending[&7], BTreeSet::from(["a1", "a2"]));
        assert_eq!(pending[&8], BTreeSet::from(["b1"]));

        // Send failure keeps the failed and subsequent assets queued.
        let err = flush_pending_assets(
            &[SessionId(7)],
            &mut pending,
            |_, _| false,
            |id, k| -> Result<(), &'static str> {
                if *k == "a1" {
                    return Err("link dropped");
                }
                sent.push((id, *k));
                Ok(())
            },
        );
        assert_eq!(err, Err("link dropped"));
        assert!(sent.is_empty());
        assert_eq!(pending[&7], BTreeSet::from(["a1", "a2"]));

        // Already-cached assets are skipped cleanly; unsubscribed panes stay queued.
        flush_pending_assets(
            &[SessionId(7)],
            &mut pending,
            |id, k| id == 7 && *k == "a1",
            |id, k| -> Result<(), &'static str> {
                sent.push((id, *k));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(sent, [(7, "a2")]);
        assert!(!pending.contains_key(&7));
        assert_eq!(pending[&8], BTreeSet::from(["b1"]));

        // Subscribing pane 8 flushes its queued asset too.
        flush_pending_assets(
            &[SessionId(7), SessionId(8)],
            &mut pending,
            |_, _| false,
            |id, k| -> Result<(), &'static str> {
                sent.push((id, *k));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(sent, [(7, "a2"), (8, "b1")]);
        assert!(pending.is_empty());
    }

    #[test]
    fn reconnect_defers_visible_panes_until_the_selected_sessions_topology() {
        let shown = [SessionId(7), SessionId(8)];
        // Connection adopted, empty remote Ready, then selected but no topology.
        for workspace in ["$1", "", "$2"] {
            assert!(!pane_subscription_due(false, workspace, &shown, &[], &shown, &shown));
            assert!(!pane_subscription_due(false, workspace, &shown, &[], &shown[..1], &shown[..1]));
        }
        assert!(!pane_subscription_due(true, "", &shown, &[], &shown, &shown));
        // The restored IDs can match the old window even though the new server streams none.
        assert!(pane_subscription_due(true, "$2", &shown, &[], &shown, &shown));
        assert!(!pane_subscription_due(true, "$2", &shown, &shown, &shown, &shown));
        assert!(pane_subscription_due(true, "$2", &shown, &shown, &shown[..1], &shown[..1]));
        // Client::subscribe([]) sends nothing after session_closed, but the window must clear.
        assert!(pane_subscription_due(false, "", &shown, &[], &[], &[]));
    }

    #[test]
    fn push_pull_streams_the_leaving_tab_until_it_is_drawn_no_more() {
        let shown = [SessionId(7)];
        let both = [SessionId(7), SessionId(3)];
        // A switch streams the arriving pane and the leaving one together.
        assert!(pane_subscription_due(true, "$2", &shown, &[SessionId(3)], &shown, &both));
        assert!(!pane_subscription_due(true, "$2", &shown, &both, &shown, &both));
        // Once the leaving tab is drawn no more, only the shown pane streams.
        assert!(pane_subscription_due(true, "$2", &shown, &both, &shown, &shown));
    }

    #[test]
    fn leaving_panes_stream_after_the_shown_ones_within_the_server_limit() {
        let ids = [SessionId(1), SessionId(2)];
        let leaving = [SessionId(2), SessionId(5), SessionId(6), SessionId(7)];
        let transferred = std::collections::BTreeSet::from([6]);
        // Shown first, no repeats, no pane another window took.
        assert_eq!(streamed_panes(&ids, &leaving, &transferred, 128), [SessionId(1), SessionId(2), SessionId(5), SessionId(7)]);
        // The limit drops leaving panes, never shown ones.
        assert_eq!(streamed_panes(&ids, &leaving, &transferred, 3), [SessionId(1), SessionId(2), SessionId(5)]);
        assert_eq!(streamed_panes(&ids, &leaving, &transferred, 1), ids);
        // Nothing leaving: only the shown panes.
        assert_eq!(streamed_panes(&ids, std::iter::empty(), &transferred, 128), ids);
    }

    #[test]
    fn switching_sessions_retires_stale_focus_and_tiling_replies() {
        let mut requests = vec![(1, None), (2, None), (3, None), (4, Some("Rename Pane")), (5, None)];
        let mut cancelled = Vec::new();
        cancel_layout_requests(
            &mut requests,
            Some((2, 10, 20)),
            BTreeMap::from([(1, super::TilingEdit::Defaults), (3, super::TilingEdit::NewTab(10))]),
            |ticket| cancelled.push(ticket),
        );
        cancelled.sort_unstable();
        assert_eq!(cancelled, [1, 2, 3]);
        assert_eq!(requests, [(4, Some("Rename Pane")), (5, None)]);
    }

    #[test]
    fn world_window_blur_and_ui_scale_helpers_honor_effective_overrides() {
        use super::{window_blur, window_ui_scale};
        use graffitty_client_config::config::{MacosWindow, UiScale, WindowSection};

        assert_eq!(window_ui_scale(None), None);
        assert_eq!(
            window_ui_scale(Some(&WindowSection { ui_scale: Some(UiScale::Auto), ..Default::default() })),
            None
        );
        assert_eq!(
            window_ui_scale(Some(&WindowSection { ui_scale: Some(UiScale::Fixed(1.5)), ..Default::default() })),
            Some(1.5)
        );
        assert_eq!(
            window_ui_scale(Some(&WindowSection { ui_scale: Some(UiScale::Fixed(0.)), ..Default::default() })),
            None
        );

        // Scenery world default `background_blur = false` disables blur even on macOS/Windows.
        let off = WindowSection { background_blur: Some(false), ..Default::default() };
        assert!(!window_blur(Some(&off)));

        // Explicit `background_blur = true` enables blur (subject to macOS radius > 0).
        let on = WindowSection {
            background_blur: Some(true),
            macos: Some(MacosWindow { blur_radius: Some(12) }),
            ..Default::default()
        };
        assert!(window_blur(Some(&on)));

        let zero_radius = WindowSection {
            background_blur: Some(true),
            macos: Some(MacosWindow { blur_radius: Some(0) }),
            ..Default::default()
        };
        assert_eq!(window_blur(Some(&zero_radius)), !cfg!(target_os = "macos"));
    }

    #[test]
    fn commits_preedit_for_option_as_alt_only_on_terminal_panes() {
        use super::{Modifiers, commits_preedit_before_chord, input::KeyAction};
        let plain = Modifiers::default();
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        let ctrl = Modifiers { control: true, ..Modifiers::default() };
        let cmd = Modifiers { platform: true, ..Modifiers::default() };

        assert!(!commits_preedit_before_chord(KeyAction::Press, plain, true));
        assert!(commits_preedit_before_chord(KeyAction::Press, alt, true));
        assert!(commits_preedit_before_chord(KeyAction::Repeat, alt, true));
        assert!(!commits_preedit_before_chord(KeyAction::Release, alt, true));
        // Non-terminal targets (browser/editors) and disabled Option-as-Alt keep Option native.
        assert!(!commits_preedit_before_chord(KeyAction::Press, alt, false));
        assert!(commits_preedit_before_chord(KeyAction::Press, ctrl, false));
        assert!(commits_preedit_before_chord(KeyAction::Press, cmd, false));
    }

    #[test]
    fn browser_only_defers_option_dead_keys_to_the_native_ime() {
        use super::{Keystroke, Modifiers, browser_option_defers_to_ime, input::KeyAction, touch::touch_key_ime};
        let alt = Modifiers { alt: true, ..Modifiers::default() };

        // Regular Option presses must still generate browser key events.
        for text in ["©", "@"] {
            assert!(!browser_option_defers_to_ime(Some(text), alt, false));
        }
        for text in ["´", "¨"] {
            assert!(browser_option_defers_to_ime(Some(text), alt, true));
            assert!(browser_option_defers_to_ime(Some(text), Modifiers { shift: true, ..alt }, true));
            assert!(!browser_option_defers_to_ime(Some(text), alt, false));
            assert!(!browser_option_defers_to_ime(Some(text), Modifiers::default(), true));
            for chord in [Modifiers { control: true, ..alt }, Modifiers { platform: true, ..alt }] {
                assert!(!browser_option_defers_to_ime(Some(text), chord, true));
            }
        }
        // Option+arrow, Option+Tab and Option+Enter stay page keys.
        for text in [None, Some(""), Some("\t"), Some("\n")] {
            assert!(!browser_option_defers_to_ime(text, alt, true));
        }
        // Touch-bar Alt+E stays a page key.
        let plain = Keystroke { modifiers: Modifiers::default(), key: "e".into(), key_char: Some("e".into()) };
        let touched = Keystroke { modifiers: alt, key: "e".into(), key_char: None };
        let (ime_char, _) = touch_key_ime(&plain, Some(&touched), KeyAction::Press);
        assert!(!browser_option_defers_to_ime(ime_char, touched.modifiers, true));
    }

    #[test]
    fn animation_frame_fallback_schedules_idle_world_traversal_and_stops_at_rest() {
        use super::needs_animation_frame_fallback;

        // Idle terminal with world at rest disarms the fallback timer.
        assert!(!needs_animation_frame_fallback(false, false, false, false, false));
        // Idle terminal with active scenery traversal keeps scheduling.
        assert!(needs_animation_frame_fallback(false, false, false, true, false));
        // Active Main View expansion keeps scheduling in quiescent worlds (e.g. Bistro).
        assert!(needs_animation_frame_fallback(false, false, false, false, true));
        // Existing transition/typing triggers still arm the fallback when world is at rest.
        assert!(needs_animation_frame_fallback(true, false, false, false, false));
        assert!(needs_animation_frame_fallback(false, true, false, false, false));
        assert!(needs_animation_frame_fallback(false, false, true, false, false));
    }

    #[test]
    fn animation_frame_fallback_follows_fit_motion_and_camera_glides_until_they_end() {
        use super::{framing::FitMotion, motion_needs_animation_frame_fallback};
        use std::time::Duration;

        assert!(!motion_needs_animation_frame_fallback(None, false, None));
        // A camera glide (tab change without Push/Pull, session glide) keeps it armed.
        assert!(motion_needs_animation_frame_fallback(None, true, None));

        // A same-tab reveal or fit stays armed from its first frame to its last.
        let mut fit = FitMotion::new((1., 0., 0.));
        let began = fit.began();
        assert!(motion_needs_animation_frame_fallback(Some(&fit), false, None));
        let mut frames = 0;
        while !fit.finished() {
            assert!(motion_needs_animation_frame_fallback(Some(&fit), false, None));
            frames += 1;
            assert!(frames < 60, "a 0.3 s fit ends within a second of 16 ms frames");
            fit.tick(began + Duration::from_millis(16 * frames));
        }
        assert!(frames > 1);
        // Render clears a finished fit; until then it no longer arms the timer.
        assert!(!motion_needs_animation_frame_fallback(Some(&fit), false, None));

        // A fit held for its main-area reflow must wake even if the display
        // link stalls, or its hold limit never ends it.
        let mut held = FitMotion::held((1., 0., 0.), [0., 0., 800., 600.]);
        held.tick(held.began() + Duration::from_secs(1));
        assert!(!held.finished());
        assert!(motion_needs_animation_frame_fallback(Some(&held), false, None));
    }

    #[test]
    fn animation_frame_fallback_follows_graph_pulses_but_not_an_idle_or_waiting_graph() {
        use super::motion_needs_animation_frame_fallback as needs;
        use graffitty_client_core::graph_flow::{Flow, Pulse, Waiting};

        let mut flow = Flow::default();
        // An idle graph never keeps the timer armed.
        assert!(!needs(None, false, Some(&flow)));
        // A message waiting for delivery blinks for as long as it waits: no timer.
        flow.waiting.push(Waiting {
            edge: "t1/out>t2/in".into(),
            edge_revision: 1,
            received: false,
            failed: false,
            ids: ["event".to_owned()].into(),
        });
        assert!(flow.active());
        assert!(!needs(None, false, Some(&flow)));
        // A pulse in flight keeps it armed, but only on frames that tick the flow.
        flow.pulses.push(Pulse {
            event_id: "event".into(),
            edge: "t1/out>t2/in".into(),
            edge_revision: 1,
            failed: false,
            confirmed: false,
            age: 0.,
            clock: Default::default(),
        });
        assert!(needs(None, false, Some(&flow)));
        assert!(!needs(None, false, None), "unticked pulses never age, so they cannot hold the timer");
        // tick_graph_flow: dt is capped at 0.1 s; a never-painted pulse retires
        // after 0.5 s, which disarms the timer.
        for _ in 0..6 {
            flow.advance(0.1);
            flow.pulses.retain(|pulse| pulse.keep_after_paint());
        }
        assert!(flow.pulses.is_empty());
        assert!(!needs(None, false, Some(&flow)));
    }

    #[test]
    fn bevy_scenery_mounts_outside_dock_and_fit_stretch_transforms() {
        use super::{SceneryMount, scenery_mount};

        assert_eq!(scenery_mount(false, false, false), SceneryMount::None);
        assert_eq!(scenery_mount(false, false, true), SceneryMount::None);
        assert_eq!(scenery_mount(false, true, true), SceneryMount::None);

        // At rest without sheet shade, Bevy scenery stays inside `world` so live
        // `pane_glass` continues sampling it even during spark/bolt passes.
        assert_eq!(scenery_mount(true, false, false), SceneryMount::InsideWorld);

        // Sheet shading or any dock/fit stretch hoists Bevy scenery onto `body`
        // outside `dock_slide::scaled` and `warp_scenery_canvas`.
        assert_eq!(scenery_mount(true, true, false), SceneryMount::OutsideWorkspaceTransform);
        assert_eq!(scenery_mount(true, false, true), SceneryMount::OutsideWorkspaceTransform);
        assert_eq!(scenery_mount(true, true, true), SceneryMount::OutsideWorkspaceTransform);
    }

    #[test]
    fn pending_workspace_switch_or_transfer_blocks_pane_targeting_and_media() {
        // Ready workspace with a live, non-transferred pane permits targeting.
        assert!(workspace_media_ready(false, true, "$1", false));
        assert!(can_target_pane(true, true, false));

        // Any in-flight session_switch / session_new / session_transfer blocks
        // media and pane-targeted actions before session_switched arrives.
        let ready_during_switch = workspace_media_ready(false, true, "$1", true);
        assert!(!ready_during_switch);
        assert!(!can_target_pane(ready_during_switch, true, false));

        // After a cross-window transfer releases a pane on the source window,
        // it cannot be targeted even before the updated topology arrives.
        assert!(!can_target_pane(true, true, true));

        // Between session_switched and Topology (cleared metadata), stale panes
        // from the outgoing workspace cannot be targeted.
        assert!(!can_target_pane(true, false, false));
    }

    #[test]
    fn only_a_new_main_tile_takes_room_from_the_others() {
        use graffitty_workspace_core::tiling::{TabLayout, Window};
        let mut old = TabLayout { enabled: false, ..Default::default() };
        old.windows.push(Window::new("t1", [0., 0., 360., 240.]));
        let mut next = old.clone();
        next.windows.push(Window::new("t2", [320., 0., 360., 240.]));
        assert!(!added_main_tile(&old, &next));
        next.enabled = true;
        assert!(added_main_tile(&old, &next));
        assert!(!added_main_tile(&next, &next));
        next.window_mut("t2").unwrap().stashed = true;
        assert!(!added_main_tile(&old, &next));
    }

    #[test]
    fn transferred_panes_are_excluded_from_theme_and_asset_flushes() {
        let transferred = BTreeSet::from([2u64]);
        let streamed_all = [SessionId(1), SessionId(2)];
        let streamed: Vec<_> = streamed_all
            .iter()
            .copied()
            .filter(|SessionId(id)| !transferred.contains(id))
            .collect();
        let shown = streamed.clone();

        let mut pending_themes = BTreeMap::from([(1, "dark"), (2, "dark")]);
        let mut published_themes = BTreeMap::new();
        let mut sent_themes = Vec::new();
        flush_pending_themes(
            &streamed,
            &shown,
            None,
            &mut pending_themes,
            &mut published_themes,
            |id, theme| {
                sent_themes.push((id, *theme));
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        assert_eq!(sent_themes, [(1, "dark")]);
        assert!(!pending_themes.contains_key(&2), "transferred pane theme dropped");
        assert!(!published_themes.contains_key(&2));

        let mut pending_assets = BTreeMap::from([
            (1, BTreeSet::from(["a1"])),
            (2, BTreeSet::from(["b1"])),
        ]);
        let mut sent_assets = Vec::new();
        flush_pending_assets(
            &streamed,
            &mut pending_assets,
            |_, _| false,
            |id, key| {
                sent_assets.push((id, *key));
                Ok::<_, ()>(())
            },
        )
        .unwrap();
        assert_eq!(sent_assets, [(1, "a1")]);
    }

    #[test]
    fn source_transfer_keeps_unaffected_panes_responsive_and_restores_on_failure() {
        // Non-switch source transfer leaves workspace_requests empty so unaffected
        // sibling panes stay responsive while transferred_panes isolates only
        // the panes moving out.
        let mut transferred = BTreeSet::from([2u64]);
        let media_ready = workspace_media_ready(false, true, "$1", false);
        assert!(media_ready);
        assert!(can_target_pane(media_ready, true, transferred.contains(&1)));
        assert!(!can_target_pane(media_ready, true, transferred.contains(&2)));

        // If the cross-window transfer returns early or fails asynchronously,
        // restoring the pane re-enables targeting without ever blocking pane 1.
        transferred.remove(&2);
        assert!(can_target_pane(media_ready, true, transferred.contains(&1)));
        assert!(can_target_pane(media_ready, true, transferred.contains(&2)));

        // An actual session_switch still blocks all panes on the connection.
        let switching = workspace_media_ready(false, true, "$1", true);
        assert!(!can_target_pane(switching, true, transferred.contains(&1)));
        assert!(!can_target_pane(switching, true, transferred.contains(&2)));
    }

    #[test]
    fn remote_initial_session_restore_never_swallows_user_session_transition() {
        use graffitty_client_core::remote_state::restore_switch;
        let sessions = serde_json::json!([
            {"id": "$1", "name": "main"},
            {"id": "$2", "name": "work"},
            {"id": "$3", "name": "docs"},
        ]);

        // 1. Mobile/remote connect already attached to "$1": no redundant switch
        //    is sent and restoring_session stays None, so the first user switch
        //    to "$2" runs its normal session transition.
        assert_eq!(restore_switch(&sessions, &mut Some("".into()), "$1", None), None);
        assert_eq!(restore_switch(&sessions, &mut Some("$1".into()), "$1", None), None);
        assert_eq!(restore_switch(&sessions, &mut Some("main".into()), "$1", None), None);
        let mut restoring = None;
        assert!(!take_restored_session(&mut restoring, true, Some("$2")));

        // 2. Connect/reconnect restoring a different saved session ("$2" while
        //    Ready attached to "$1"): restore itself is silent, and the next
        //    user-selected session ("$3") animates normally.
        let target = restore_switch(&sessions, &mut Some("$2".into()), "$1", None).expect("needs restore switch");
        assert_eq!(target, "$2");
        let mut restoring = Some((41, target));
        assert!(take_restored_session(&mut restoring, true, Some("$2")), "restore itself stays silent");
        assert!(restoring.is_none());
        assert!(!take_restored_session(&mut restoring, true, Some("$3")), "subsequent user switch animates");

        // 3. If a user switches to "$3" before a pending restore to "$2" lands,
        //    the mismatching switch still animates and clears the stale restore.
        let mut restoring = Some((42, "$2".into()));
        assert!(!take_restored_session(&mut restoring, true, Some("$3")));
        assert!(restoring.is_none());

        // 4. A session_closed clears any pending restore without marking restored.
        let mut restoring = Some((43, "$2".into()));
        assert!(!take_restored_session(&mut restoring, false, Some("$2")));
        assert!(restoring.is_none());
    }

    #[test]
    fn windows_noninteractive_launch_reports_actionable_error_without_blocking_windowed_sessions() {
        assert_eq!(windows_noninteractive_error(true), None);
        let message = windows_noninteractive_error(false).expect("headless Windows must fail cleanly");
        assert!(message.contains("non-interactive"), "{message}");
        assert!(message.contains("SSH"), "{message}");
        assert!(message.contains("gft"), "{message}");

        let headless = anyhow::anyhow!("cannot open windows while headless");
        assert_eq!(
            desktop_window_open_error(&headless, true),
            message,
            "fallback open_desktop error matches actionable non-interactive guidance on Windows"
        );
        let generic = anyhow::anyhow!("device lost");
        let formatted = desktop_window_open_error(&generic, true);
        assert!(formatted.contains("Cannot open Graffitty desktop window") && formatted.contains("device lost"), "{formatted}");
        let non_windows = desktop_window_open_error(&headless, false);
        assert!(non_windows.contains("cannot open windows while headless"), "{non_windows}");
    }

    #[test]
    fn windows_packaged_app_resolves_tools_gft_while_preserving_dev_and_unix_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Graffitty.exe");
        let tools_gft = dir.path().join("tools").join("gft.exe");
        // Dev Windows layout (no tools/gft.exe): falls back to sibling gft.exe.
        assert_eq!(bundled_gft_for(&app, true), dir.path().join("gft.exe"));
        // Packaged Windows layout (tools/gft.exe present): prefers tools/gft.exe.
        std::fs::create_dir_all(tools_gft.parent().unwrap()).unwrap();
        std::fs::write(&tools_gft, b"").unwrap();
        assert_eq!(bundled_gft_for(&app, true), tools_gft);
        // Non-Windows keeps sibling `gft` even if tools/gft.exe exists.
        assert_eq!(bundled_gft_for(&dir.path().join("gft-gui"), false), dir.path().join("gft"));
    }

    #[test]
    fn non_3d_backdrop_disables_opaque_scenery_landscape_layer() {
        use super::backdrop::{Backdrop, parse};
        let default = Backdrop::default();
        assert!(!default.replaces_scenery(false));
        assert!(default.replaces_scenery(true));
        for flag in ["--world=color", "--world=wallpaper", "--world=transparent", "--opacity=0.5"] {
            assert!(Backdrop::merge(&default, &parse(&[flag.into()])).replaces_scenery(false));
        }
        let color = Backdrop::from_settings(Some("color".into()), None, None, None);
        for flag in ["--world=3d", "--world=bistro"] {
            assert!(!Backdrop::merge(&color, &parse(&[flag.into()])).replaces_scenery(false));
        }
    }

    #[test]
    fn hiding_scenery_releases_preview_gpu_selection_and_loading_marker() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("world-startup.json");
        let loading = super::world_startup::Loading::begin(&state, "bistro".into())
            .unwrap()
            .expect("loading guard");
        let shared = std::rc::Rc::new(std::cell::RefCell::new(false));
        let mut preview = Some(shared.clone());
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        let selected_world = super::framing::World::Bistro;
        #[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
        let selected_world = super::framing::World::Flat3D;
        let mut selection = Some(selected_world);
        let mut loading_world = Some(loading);

        // Even if another Rc handle is still alive on the current frame, release_gpu runs immediately.
        super::release_hidden_scenery(&mut preview, &mut selection, &mut loading_world, |released| {
            *released = true;
        });
        assert!(*shared.borrow(), "hidden scenery must release GPU state immediately");
        assert!(preview.is_none());
        assert!(selection.is_none(), "clearing selection allows clean reload when returning to 3d");
        assert!(loading_world.is_none());
        assert!(!super::world_startup::blocked(&state, "bistro"));

        // Repeated calls while already hidden are no-ops.
        let mut calls = 0usize;
        super::release_hidden_scenery::<bool>(&mut preview, &mut selection, &mut loading_world, |_| {
            calls += 1;
        });
        assert_eq!(calls, 0);
    }

    #[test]
    fn closing_window_parks_isolated_owner_only_on_matching_remote_return() {
        use std::path::PathBuf;
        let isolated = PathBuf::from("/tmp/gr-client-1/server.json");
        let other = PathBuf::from("/tmp/gr-client-2/server.json");
        let mut parked = None;
        let owner = super::park_returned_owner(
            "owner",
            &isolated,
            &mut parked,
            Some(&(other, "$0".into())),
        );
        assert_eq!(owner, Some("owner"));
        assert!(parked.is_none());

        let owner = super::park_returned_owner("owner", &isolated, &mut parked, None);
        assert_eq!(owner, Some("owner"));
        assert!(parked.is_none());

        let owner = super::park_returned_owner(
            "owner",
            &isolated,
            &mut parked,
            Some(&(isolated.clone(), "$0".into())),
        );
        assert_eq!(owner, None);
        assert_eq!(parked, Some("owner"));

        let second = super::park_returned_owner(
            "second",
            &isolated,
            &mut parked,
            Some(&(isolated.clone(), "$1".into())),
        );
        assert_eq!(second, Some("second"));
        assert_eq!(parked, Some("owner"));
    }

    #[test]
    fn reveal_resyncs_main_size_only_when_owner_transitions_into_main_view() {
        assert!(reveal_needs_main_sync(true, false, false, true));
        assert!(!reveal_needs_main_sync(true, false, true, true));
        assert!(!reveal_needs_main_sync(true, false, false, false));
        assert!(!reveal_needs_main_sync(true, false, true, false));
        assert!(!reveal_needs_main_sync(false, false, false, true));
        assert!(!reveal_needs_main_sync(true, true, false, true));
    }
}

/// Drops any loaded 3D scenery preview when a non-3D backdrop replaces it,
/// freeing GPU/host resources immediately and clearing selection so returning
/// to `"3d"` reloads cleanly.
#[cfg(any(test, all(feature = "world-preview", wgpu_renderer)))]
fn release_hidden_scenery<T>(
    preview: &mut Option<std::rc::Rc<std::cell::RefCell<T>>>,
    preview_selection: &mut Option<framing::World>,
    loading_world: &mut Option<world_startup::Loading>,
    release: impl FnOnce(&mut T),
) {
    if let Some(scene) = preview.take() {
        release(&mut *scene.borrow_mut());
    }
    *preview_selection = None;
    *loading_world = None;
}
