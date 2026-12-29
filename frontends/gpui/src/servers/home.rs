//! The phone and tablet home screen: the touch logo with its "Touch to
//! start" bubble (`ServerStart`), the shared server list, and Connection /
//! Settings tabs.
//!
//! - Launch signs in to every saved server and opens the last one (UI-09, UI-12).
//! - Each connected server has its own window; one signing in stays behind
//!   the page in front until it is asked for.
//! - A workspace slides in over the list and back out on Android Back or
//!   the iOS ‹ ([`crate::remote_swipe`]).
use super::*;
use super::key_form::{self, ACTIVE, KeyForm, KeyFormHost};
use super::launch_cover::Cover;
use super::empty_session::{StartCandidate, StartStep};
use std::collections::BTreeSet;


/// How long an opening workspace may take to lay out before it slides in
/// anyway.
const READY_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// RemoteManager.RESTORE_GRACE: how long the newest recent server has
/// before the next recent one that connected opens instead.
const RESTORE_GRACE: std::time::Duration = std::time::Duration::from_secs(3);
/// How long a workspace stays in front before it counts as the last one
/// viewed. A window opened behind the list is in front only for a moment.
const VIEWED_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// ServerStart's bubble tail: its fill, and the outline of its two outer edges.
const TAIL: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='15' height='18' viewBox='0 0 15 18'><polygon points='1,9 13.5,0 15,0 15,18 13.5,18' fill='white'/></svg>";
const TAIL_EDGE: &str = "<svg xmlns='http://www.w3.org/2000/svg' width='15' height='18' viewBox='0 0 15 18'><polyline points='13.5,0 1,9 13.5,18' fill='none' stroke='white' stroke-width='1' stroke-linecap='round' stroke-linejoin='round'/></svg>";

/// RemoteManager._select_section: an unselected tab's text.
const TAB_TEXT: u32 = 0xe4e4e7;

// Schedule from the original clock so waiting for the next display tick
// does not progressively slow the pulse.
fn next_pulse(elapsed: std::time::Duration) -> std::time::Duration {
    let period = std::time::Duration::from_nanos(66_666_667);
    period - std::time::Duration::from_nanos((elapsed.as_nanos() % period.as_nanos()) as u64)
}

pub(in crate::servers) struct Home {
    pulse_pending: std::cell::Cell<bool>,
    pub(in crate::servers) settings: graffitty_client_config::config::Resolved,
    pub(in crate::servers) settings_tab: bool,
    pub(in crate::servers) choosing_language: bool,
    /// RemoteManager.open_when_ready: the server whose workspace opens once
    /// it is signed in and laid out.
    start: Option<Start>,
    /// RemoteManager._open_all_when_ready: Connect all opens the first
    /// server that can start ([`Chooser::open_any_step`]).
    open_any: bool,
    /// While `open_any` waits: every connected server's window, watched.
    any_watch: Vec<gpui::Subscription>,
    /// RemoteManager._restore_candidates: the recent servers the launch may
    /// open, newest first, until one opens or the user takes over.
    restore: Vec<String>,
    /// RemoteManager._restore_any: the newest is slow or failed, so the
    /// first candidate to connect opens.
    restore_any: bool,
    /// Sign-ins started for the user (launch, Connect all): a missing
    /// password marks the card instead of opening the editor.
    automatic: BTreeSet<String>,
    /// The result of "Clear font cache", under the cache line.
    font_note: Option<String>,
    font_refresh: crate::server_fonts::CacheRefresh,
    /// AboutDialog's open build report.
    about: Option<String>,
    /// Selection state for the About dialog report (SelectableText parity).
    about_selectable: crate::selectable::Selectable,
    /// Open Copy / Select All menu for the About report.
    about_menu: Option<Point<Pixels>>,
    /// The open "Client-side dictation" dialog.
    pub(in crate::servers) dictation: Option<KeyForm>,

    /// Android Back on a workspace, and keys during a page slide.
    _keys: [gpui::Subscription; 2],
    /// The launch artwork fades over the first frames of the home screen.
    cover: Cover,
    /// The home window has been active since it opened. Until then a lost
    /// activation is part of opening it, never a reason to end the cover.
    active_once: bool,
}

/// A lost activation ends the launch cover only after the home window was
/// active once: the first window can report inactive while it is created.
fn activation_ends_cover(active: bool, active_once: bool) -> bool {
    !active && active_once
}

/// The user cancelled `url`'s verification: the launch stops waiting for
/// it and drops it from the restore candidates. True when the restore must
/// look for the next one (its grace fallback skips while a code is asked).
fn drop_launch_server(start: &mut Option<Start>, restore: &mut Vec<String>, url: &str) -> bool {
    start.take_if(|start| start.url == url);
    let candidate = restore.iter().any(|known| known == url);
    restore.retain(|known| known != url);
    candidate && !restore.is_empty()
}

/// RemoteManager.open_when_ready: a workspace waiting to open.
struct Start {
    url: String,
    /// The launch's restore (RemoteManager._restoring): "Connecting…" covers
    /// the list. Touch to start opens another connected server meanwhile.
    restoring: bool,
    /// Touch to start or Connect all (`_start_empty_when_ready`): an empty
    /// server gets its first session. A sign-in or restore never creates one.
    explicit: bool,
    /// Chosen for the user (Touch to start, Connect all): before it asks an
    /// empty server for a session, a server laid out since wins instead
    /// (`_start_target`). A server the user picked stays picked.
    repick: bool,
    /// Its signed-in window, watched until the workspace is laid out.
    watch: Option<gpui::Subscription>,
}

impl Start {
    fn new(url: String, restoring: bool) -> Self {
        Self { url, restoring, explicit: false, repick: false, watch: None }
    }

    /// Touch to start's or Connect all's own choice.
    fn explicit(url: String) -> Self {
        Self { explicit: true, repick: true, ..Self::new(url, false) }
    }
}

impl Home {
    /// True when the phone home screen is showing Settings or a modal/cover
    /// over the server list.
    pub(in crate::servers) fn list_obscured(&self) -> bool {
        self.settings_tab
            || self.about.is_some()
            || self.dictation.is_some()
            || self.start.as_ref().is_some_and(|s| s.restoring)
            || self.cover.is_visible()
    }

    /// Android Back on the home screen: closes its dialog or language list.
    pub(in crate::servers) fn back(&mut self) -> bool {
        if self.about.take().is_some() {
            self.about_selectable.clear();
            self.about_menu = None;
            return true;
        }
        if let Some(form) = self.dictation.as_mut().filter(|form| form.model_open()) {
            form.close_models();
            return true;
        }
        self.dictation.take().is_some()
            || std::mem::take(&mut self.choosing_language)
    }

    /// RemoteManager._edit_connection / _remove_server / _show_chooser:
    /// automatic opening stops (for `url` only, when given). Sign-ins
    /// still finish, behind the list.
    pub(in crate::servers) fn cancel_start(&mut self, url: Option<&str>) {
        self.start.take_if(|s| url.is_none_or(|url| s.url == url));
        self.restore.retain(|known| url.is_some_and(|url| known != url));
        if url.is_none() {
            self.open_any = false;
            self.any_watch.clear();
            self.restore_any = false;
        }
    }

    /// Whether `url`'s sign-in was started for the user; asked once.
    pub(in crate::servers) fn take_automatic(&mut self, url: &str) -> bool {
        self.automatic.remove(url)
    }
}

/// The About report's list, kept between openings.
const ABOUT_LIST: &str = "home-about-report";

/// AboutDialog.present: the report from its first line, at rest, with no
/// selection or menu left from the last opening (as the Info dialog opens).
fn open_about(home: &mut Home, report: String, list: &crate::elastic::ElasticList) {
    home.about = Some(report);
    home.about_selectable.clear();
    home.about_menu = None;
    list.rest_at_start();
}

/// Closes About and returns its retained list to rest at the top so a
/// mid-pull or mid-return close never leaves stale elastic state behind.
fn close_about_state(
    about: &mut Option<String>,
    selectable: &mut crate::selectable::Selectable,
    menu: &mut Option<Point<Pixels>>,
    list: &crate::elastic::ElasticList,
) {
    *about = None;
    selectable.clear();
    *menu = None;
    list.rest_at_start();
}

fn close_about(home: &mut Home, list: &crate::elastic::ElasticList) {
    close_about_state(&mut home.about, &mut home.about_selectable, &mut home.about_menu, list);
}

/// Perfetto slices for a home-screen frame with About open (Android ATrace;
/// nothing elsewhere). `Graffitty.AboutPage` spans `home_page`: the page under
/// the dialog and the dialog. `Graffitty.AboutDialog` nests inside it around
/// `about_dialog` alone. Page minus dialog is the work the Info dialog does not
/// have. Not covered: the server cards built before `home_page`, and GPUI
/// layout, paint and GPU work. Constant names: no report text reaches a trace.
const ABOUT_PAGE_TRACE: &std::ffi::CStr = c"Graffitty.AboutPage";
const ABOUT_DIALOG_TRACE: &std::ffi::CStr = c"Graffitty.AboutDialog";

/// One About slice, open only while About shows and a trace records. Without
/// a trace it costs one `ATrace_isEnabled` call per slice per frame, and none
/// while About is closed. It never allocates or logs; an unwind ends it.
#[must_use]
struct AboutTrace<T: crate::tab_transition::SystemTrace = crate::tab_transition::PlatformTrace> {
    open: bool,
    _thread: std::marker::PhantomData<(T, *const ())>,
}

impl<T: crate::tab_transition::SystemTrace> AboutTrace<T> {
    fn open(about: bool, label: &'static std::ffi::CStr) -> Self {
        let open = about && T::enabled();
        if open {
            T::begin(label);
        }
        Self { open, _thread: std::marker::PhantomData }
    }
}

impl<T: crate::tab_transition::SystemTrace> Drop for AboutTrace<T> {
    fn drop(&mut self) {
        // Only the slice this scope began; a trace stopped meanwhile still pairs.
        if self.open {
            T::end();
        }
    }
}

/// The home screen's window; none on desktops.
pub(in crate::servers) fn home_window(cx: &App) -> Option<WindowHandle<Chooser>> {
    cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()).find(|handle| {
        handle.read(cx).is_ok_and(|chooser| chooser.home.is_some())
    })
}

/// Raises the home screen; false when there is none.
pub(in crate::servers) fn raise(cx: &mut App) -> bool {
    home_window(cx).is_some_and(|handle| {
        handle
            .update(cx, |chooser, window, _| {
                chooser.restore_home_frame_intervals(window);
                window.activate_window();
            })
            .is_ok()
    })
}

/// RemoteManager._show_chooser from a workspace (iOS ‹, Android Back): the
/// front workspace slides back to the list, which stops any automatic
/// opening. False without a home screen.
pub(in crate::servers) fn leave(desktop: &mut Desktop, cx: &mut Context<Desktop>) -> bool {
    let Some(home) = home_window(cx) else { return false };
    let Ok(list) = home.update(cx, |chooser, _, cx| {
        if let Some(home) = chooser.home.as_mut() {
            home.cancel_start(None);
        }
        cx.entity()
    }) else {
        return false;
    };
    let front = cx.window_stack().and_then(|stack| stack.first().copied());
    if front != Some(desktop.host_window) {
        return raise(cx);
    }
    desktop.slide_page(false, list.into(), home.into(), cx);
    true
}

/// Registers each workspace window as it opens ([`Workspaces`]): the list
/// drawn beneath a page slide then shows that server as connected.
fn track_workspaces(cx: &mut App) {
    cx.observe_new(|_: &mut Desktop, window, cx| {
        let Some(window) = window else { return };
        let id = window.window_handle().window_id();
        let entity = cx.weak_entity();
        let known = &mut cx.default_global::<Workspaces>().0;
        known.retain(|_, desktop| desktop.upgrade().is_some());
        known.insert(id, entity);
    })
    .detach();
}

/// The workspace in `window` came to the front, from the list, the Sessions
/// panel or a swipe between servers. If it stays there, its saved server is
/// the one the next launch opens first.
pub(crate) fn note_viewed(window: &Window, cx: &mut Context<Desktop>) {
    let window = window.window_handle();
    cx.spawn(async move |desktop, cx| {
        cx.background_executor().timer(VIEWED_AFTER).await;
        let _ = desktop.update(cx, |desktop, cx| {
            let front = cx.window_stack().and_then(|stack| stack.first().copied()) == Some(window);
            let Some(url) = desktop.remote_url.as_deref().filter(|_| front) else { return };
            if crate::sessions_panel::saved_servers().iter().any(|saved| saved.url == url) {
                update_recent_servers(url, true, cx);
            }
        });
    })
    .detach();
}

/// Android Back on a workspace that closed nothing slides back to the list;
/// while a page slides, its window takes no keys (no second Back, no typing).
fn watch_keys(window: &Window, cx: &mut Context<Chooser>) -> [gpui::Subscription; 2] {
    let home = window.window_handle();
    let back = cx.observe_keystrokes(move |chooser, event, window, cx| {
        if event.keystroke.key != gpui::MOBILE_BACK_KEY || event.action.is_some() {
            return;
        }
        let Some(Some(desktop)) = window.root::<Desktop>() else { return };
        if let Some(home) = chooser.home.as_mut() {
            home.cancel_start(None);
        }
        let list: AnyView = cx.entity().into();
        desktop.update(cx, |desktop, cx| desktop.slide_page(false, list, home, cx));
        cx.stop_propagation();
    });
    let hold = cx.intercept_keystrokes(|_, window, cx| {
        if let Some(Some(desktop)) = window.root::<Desktop>()
            && desktop.read(cx).page_sliding()
        {
            cx.stop_propagation();
        }
    });
    [back, hold]
}

impl Chooser {
    /// The app's first window on phones and tablets.
    pub(crate) fn home(settings: graffitty_client_config::config::Resolved, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        track_workspaces(cx);
        cx.observe_window_activation(window, |ui, win, cx| {
            let active = win.is_window_active();
            let ends_cover = ui.home.as_ref().is_some_and(|home| activation_ends_cover(active, home.active_once));
            if active {
                if let Some(home) = ui.home.as_mut() {
                    home.active_once = true;
                }
                ui.restore_home_frame_intervals(win);
            } else if let Some(home) = ui.home.as_mut() {
                home.about_selectable.cancel_contacts();
                home.about_menu = None;
                if home.about.is_some() {
                    ui.lists.get(ABOUT_LIST, false).release_pull(win);
                }
                cx.notify();
            }
            // Backgrounded, asleep or behind a workspace mid-launch: the wall
            // must not come back on resume or on the way back to the list.
            if ends_cover {
                ui.cancel_launch_cover(win);
            }
        }).detach();
        let lists = crate::elastic::Lists::default();
        let cover = Cover::default();
        let mut chooser = Chooser {
            owner: WeakEntity::new_invalid(),
            parent: window.window_handle(),
            focus,
            entries: Vec::new(),
            saved: Vec::new(),
            error: None,
            attempts: BTreeMap::new(),
            sign_ins: BTreeMap::new(),
            batch: Default::default(),
            batch_shown: false,
            session_actions: BTreeMap::new(),
            passwords: BTreeMap::new(),
            menu: None,
            card_focus: None, card_followed: Default::default(), menu_focus: None,
            more: Vec::new(),
            editor: None,
            removing: None,
            remove_selected: false,
            codes: Default::default(),
            cards: Vec::new(),
            rows: lists.get("server-rows", false).handle().clone(),
            lists,
            reorder: None,
            touches: Default::default(),
            glide: BTreeMap::new(),
            tick: std::time::Instant::now(),
            ssh: BTreeMap::new(),
            ssh_logs: BTreeMap::new(),
            ssh_focus: None,
            ssh_followed: Default::default(),
            ssh_polling: false,
            progress_seen: Vec::new(),
            typed: None,
            worlds: None,
            home: Some(Home {
                pulse_pending: Default::default(),
                settings,
                settings_tab: false,
                choosing_language: false,
                start: None,
                open_any: false,
                any_watch: Vec::new(),
                restore: Vec::new(),
                restore_any: false,
                automatic: BTreeSet::new(),
                font_note: None,
                font_refresh: Default::default(),
                about: None,
                about_selectable: Default::default(),
                about_menu: None,
                dictation: None,
                _keys: watch_keys(window, cx),
                cover,
                active_once: window.is_window_active(),
            }),
        };
        chooser.reload(None);
        // Graffitty draws the page edge to edge: no black status-bar
        // band.
        #[cfg(target_os = "ios")]
        {
            window.set_safe_area_color(rgb(BACKGROUND));
            gpui_mobile::ios::set_status_bar_style(gpui_mobile::StatusBarContentStyle::Light);
        }
        cx.defer_in(window, |chooser, window, cx| chooser.restore_last(window, cx));
        chooser
    }

    /// RemoteManager._restore_recent_connections (UI-09, UI-12): sign in to
    /// every saved server [`launch_plan`] names, with remembered passwords
    /// only, and open the newest recent one once it is laid out. If it has
    /// not connected after RESTORE_GRACE, or fails, the next recent one that
    /// connects opens instead.
    fn restore_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved: Vec<SavedConnection> = self.entries.iter().filter(|e| self.saved.contains(&e.url)).cloned().collect();
        let (urls, candidates) = launch_plan(&saved, &recent_servers());
        let Some(home) = self.home.as_mut() else { return };
        home.start = candidates.first().map(|url| Start::new(url.clone(), true));
        home.restore = candidates;
        home.restore_any = false;
        home.automatic.extend(urls.iter().cloned());
        for url in urls {
            if let Some(index) = self.entries.iter().position(|e| e.url == url) {
                self.open(index, false, window, cx);
            }
        }
        if self.home.as_ref().is_some_and(|home| home.restore.len() > 1) {
            cx.spawn_in(window, async move |ui, cx| {
                cx.background_executor().timer(RESTORE_GRACE).await;
                let _ = ui.update_in(cx, |ui, window, cx| ui.restore_fallback(window, cx));
            })
            .detach();
        }
    }

    /// RemoteManager._restore_fallback: the newest recent server is slow or
    /// failed; open whichever candidate is, or first becomes, connected.
    fn restore_fallback(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.is_some() || !self.codes.is_empty() || !self.list_in_front(cx) {
            return;
        }
        let Some(home) = self.home.as_ref() else { return };
        if home.restore.is_empty() || home.start.as_ref().is_some_and(|s| Self::connected(&s.url, cx).is_some()) {
            return;
        }
        let ready = home.restore.iter().find(|url| Self::connected(url, cx).is_some()).cloned();
        let Some(home) = self.home.as_mut() else { return };
        home.restore_any = true;
        if let Some(url) = ready {
            home.start = Some(Start::new(url, true));
            self.watch_start(window, cx);
        }
        cx.notify();
    }

    /// RemoteManager._restore_failed: a recent server that failed to sign in
    /// hands the launch to the next one.
    pub(in crate::servers) fn restore_failed(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.home.as_mut() else { return };
        if !home.restore.iter().any(|known| known == url) {
            return;
        }
        home.restore.retain(|known| known != url);
        self.restore_fallback(window, cx);
    }

    /// Whether the server list itself is the page in front.
    fn list_in_front(&self, cx: &App) -> bool {
        cx.window_stack().and_then(|stack| stack.first().copied()).is_none_or(|front| front == self.parent)
    }

    /// A sign-in asking for verification, or retrying while Offline: the
    /// restore stops covering the list; it still opens once connected.
    pub(in crate::servers) fn uncover_start(&mut self, url: &str) {
        if let Some(start) = self.home.as_mut().and_then(|h| h.start.as_mut()).filter(|s| s.url == url) {
            start.restoring = false;
        }
    }

    /// The code dialog's Cancel for a sign-in (not a redial): nothing opens
    /// it, and the launch hands off to the next recent server that is, or
    /// becomes, connected.
    pub(in crate::servers) fn verification_cancelled(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(home) = self.home.as_mut() else { return };
        if drop_launch_server(&mut home.start, &mut home.restore, url) {
            self.restore_fallback(window, cx);
        }
    }

    pub(in crate::servers) fn open_after_save(&mut self, url: &str) {
        if let Some(home) = self.home.as_mut() {
            home.cancel_start(None);
            home.start = Some(Start::new(url.to_owned(), false));
        }
    }

    /// A sign-in that ended without a window: its automatic open ends too.
    pub(in crate::servers) fn start_failed(&mut self, url: &str) {
        if let Some(home) = self.home.as_mut() {
            home.start.take_if(|start| start.url == url);
        }
    }

    /// Restores the user's global `[window]` frame intervals on the home
    /// window and mobile frame pacer when returning from a session.
    pub(in crate::servers) fn restore_home_frame_intervals(&self, window: &Window) {
        if let Some(home) = self.home.as_ref() {
            crate::frame_limit::apply_window(window, home.settings.settings.window.as_ref());
        }
    }

    /// A server's window opened from here. It stays behind the page in
    /// front (`front`, the window in front before it opened) until a
    /// workspace is asked for ([`entry_on_connect`]); that one slides in
    /// once laid out.
    pub(in crate::servers) fn opened_from_home(
        &mut self,
        url: &str,
        front: Option<AnyWindowHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_home() {
            return;
        }
        let front = front.unwrap_or(self.parent);
        let is_home = front == self.parent;
        let home_window = self.home.as_ref().and_then(|h| h.settings.settings.window.clone());
        cx.defer(move |cx| {
            if is_home {
                let _ = front.update(cx, |_, window, _| {
                    crate::frame_limit::apply_window(window, home_window.as_ref());
                    window.activate_window();
                });
            } else if let Some(desktop) = front.downcast::<Desktop>() {
                let _ = desktop.update(cx, |desktop, window, _| {
                    crate::frame_limit::apply_window(window, desktop.settings.settings.window.as_ref());
                    window.activate_window();
                });
            } else {
                let _ = front.update(cx, |_, window, _| window.activate_window());
            }
        });
        if self.editor.is_some() || !self.codes.is_empty() { return; }
        let all_connected = !self.saved.is_empty() && self.saved.iter().all(|saved| Self::connected(saved, cx).is_some());
        // RemoteManager._connected_transition: only over the list itself.
        let list_in_front = front == self.parent;
        let Some(home) = self.home.as_mut() else { return };
        // RemoteManager._try_auto_open: after the grace, the first recent
        // server to connect opens while the newest still has not.
        let start_ready = home.start.as_ref().is_some_and(|s| s.url != url && Self::connected(&s.url, cx).is_some());
        if home.restore_any && list_in_front && !start_ready && home.restore.iter().any(|known| known == url) {
            home.start = Some(Start::new(url.to_owned(), true));
        }
        // RemoteManager._open_all_when_ready: Connect all waits on every
        // connected server and opens the first that can start; it never
        // settles on one before its session list says what it holds.
        if home.open_any && home.start.is_none() {
            self.watch_any(cx);
            self.open_any_step(window, cx);
            return;
        }
        let start = home.start.as_ref().map(|s| s.url.as_str());
        let target = match entry_on_connect(url, start, home.open_any, all_connected, list_in_front) {
            Entry::Stay => return,
            Entry::This => url.to_owned(),
            Entry::FirstConnected => match self.entries.iter().find(|e| Self::connected(&e.url, cx).is_some()) {
                Some(entry) => entry.url.clone(),
                None => return,
            },
        };
        let Some(home) = self.home.as_mut() else { return };
        let kept = home.start.as_ref().filter(|s| s.url == target);
        let explicit = kept.is_some_and(|s| s.explicit);
        let repick = kept.is_some_and(|s| s.repick);
        let restoring = kept.is_some_and(|s| s.restoring);
        home.start = Some(Start { explicit, repick, ..Start::new(target, restoring) });
        self.watch_start(window, cx);
    }

    /// RemoteManager._try_auto_open: follow the waiting server's window and
    /// open it once its workspace is laid out (or after [`READY_WAIT`]).
    fn watch_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.home.as_ref().and_then(|h| h.start.as_ref()).map(|s| s.url.clone()) else { return };
        let Some(entity) = Self::connected(&url, cx).and_then(|handle| handle.entity(cx).ok()) else {
            self.start_failed(&url);
            return;
        };
        let watch = cx.observe(&entity, |ui, _, cx| ui.try_enter(false, cx));
        if let Some(start) = self.home.as_mut().and_then(|h| h.start.as_mut()) {
            start.watch = Some(watch);
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READY_WAIT).await;
            let _ = this.update(cx, |ui, cx| {
                if ui.home.as_ref().and_then(|h| h.start.as_ref()).is_some_and(|s| s.url == url) {
                    ui.try_enter(true, cx);
                }
            });
        })
        .detach();
        // It may be laid out already; open after the page in front is back.
        cx.defer_in(window, |ui, _, cx| ui.try_enter(false, cx));
    }

    /// Opens the waiting workspace when it is ready, or `force`d. A server
    /// with no session yet waits for Touch to start or Connect all, which
    /// ask for its first session ([`super::empty_session::start_step`]).
    fn try_enter(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.editor.is_some() || !self.codes.is_empty() { return; }
        let Some(url) = self.home.as_ref().and_then(|h| h.start.as_ref()).map(|s| s.url.clone()) else { return };
        let window = Self::connected(&url, cx);
        // RemoteClient: the workspace opens once the regular font is ready.
        let fonts_ready = !matches!(crate::server_fonts::progress(&url, cx), crate::server_fonts::Progress::Loading(_));
        let (explicit, repick) = self.home.as_ref().and_then(|h| h.start.as_ref()).map_or((false, false), |s| (s.explicit, s.repick));
        let state = window.and_then(|handle| workspace(handle, cx)).map(|desktop| {
            let empty = desktop.sessions.as_array().is_some_and(Vec::is_empty);
            (desktop.workspace_topology_ready && fonts_ready, desktop.sessions_listed(), empty, desktop.first_session())
        });
        let (Some(handle), Some((ready, listed, empty, first))) = (window, state) else {
            if force {
                self.start_failed(&url);
                cx.notify();
            }
            return;
        };
        match super::empty_session::start_step(ready, listed, empty, force, explicit, first) {
            StartStep::Wait => return,
            StartStep::Create => {
                // RemoteManager._start_target: a server laid out meanwhile
                // opens before this empty one gets a session.
                let ready = (if repick { self.start_candidate(Some(&url), cx) } else { None })
                    .filter(|(other, _, kind)| *other != url && *kind == StartCandidate::Ready);
                if let Some((other, target, _)) = ready {
                    self.start_failed(&url);
                    self.enter(&other, target, cx);
                } else {
                    // The watch reruns this once the request or its session lands.
                    let asked = handle
                        .update(cx, |desktop, _, cx| {
                            let asked = desktop.start_empty_session();
                            if asked {
                                cx.notify();
                            }
                            asked
                        })
                        .unwrap_or(false);
                    if asked {
                        return;
                    }
                    self.start_failed(&url);
                }
            }
            StartStep::Enter => {
                self.start_failed(&url);
                self.enter(&url, handle, cx);
            }
            StartStep::Stop => self.start_failed(&url),
        }
        cx.notify();
    }

    /// RemoteManager._go_back on the list: the workspace behind it slides
    /// back in. False when none is open.
    pub(in crate::servers) fn back_to_workspace(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_home() {
            return false;
        }
        let behind = cx.window_stack().unwrap_or_default().into_iter().skip(1).find_map(|w| w.downcast::<Desktop>());
        let Some(target) = behind else { return false };
        let url = target.read(cx).ok().and_then(|desktop| desktop.remote_url.clone()).unwrap_or_default();
        if let Some(home) = self.home.as_mut() {
            home.cancel_start(None);
        }
        self.enter(&url, target, cx);
        true
    }

    /// RemoteManager._open_workspace: the server's workspace slides in over
    /// the list, and becomes the one to reopen at launch.
    fn enter(&mut self, url: &str, target: WindowHandle<Desktop>, cx: &mut Context<Self>) {
        if self.saved.iter().any(|saved| saved == url) {
            update_recent_servers(url, true, cx);
        }
        if let Some(home) = self.home.as_mut() {
            // A workspace opened: the launch's restore is over.
            home.restore.clear();
            home.restore_any = false;
        }
        let list: AnyView = cx.entity().into();
        let home = self.parent;
        // The workspace takes over mid-launch: end the cover in its own
        // window once this update returns (that window may be mid-update now).
        if self.home.as_ref().is_some_and(|h| h.cover.is_visible()) {
            let chooser = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = home.update(cx, |_, window, cx| {
                    let _ = chooser.update(cx, |ui, cx| {
                        ui.cancel_launch_cover(window);
                        cx.notify();
                    });
                });
            });
        }
        let _ = target.update(cx, |desktop, window, cx| {
            crate::frame_limit::apply_window(window, desktop.settings.settings.window.as_ref());
            desktop.slide_page(true, list, home, cx);
            window.activate_window();
        });
    }

    /// RemoteManager's restore cover: "Connecting…" (or the font download)
    /// over the list while the launch reopens the last server; anything
    /// needing the user removes it.
    fn restore_cover(&self, home: &Home, cx: &App) -> Option<Div> {
        let start = home.start.as_ref().filter(|s| s.restoring)?;
        if self.editor.is_some() || !self.codes.is_empty() {
            return None;
        }
        // RemoteManager._update_restore_cover: "Loading server fonts…" shows as is.
        let loading = Some(crate::server_fonts::progress(&start.url, cx))
            .filter(|progress| matches!(progress, crate::server_fonts::Progress::Loading(_)))
            .and_then(|progress| progress.status());
        let caption = loading.map_or_else(|| self.label("Connecting…", cx), |status| self.status_text(&status, cx));
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let spinner = super::restore_spinner::element();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let spinner = {
            static SPIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let turn = SPIN.get_or_init(std::time::Instant::now).elapsed().as_secs_f32() % 2. / 2.;
            svg().path("loader-circle.svg").size(px(20.)).text_color(rgb(0xd8dde6))
                .with_transformation(gpui::Transformation::rotate(gpui::radians(turn * std::f32::consts::TAU)))
        };
        Some(
            div().absolute().inset_0().flex().items_center().justify_center().child(
                div()
                    .px(px(22.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(18.))
                    .bg(rgba(BACKGROUND << 8 | 0xf0))
                    .border_1()
                    .border_color(rgb(0x384151))
                    .child(spinner)
                    .child(caption),
            ),
        )
    }

    /// A replacement inherits the server card. Close old lost workspaces only
    /// after the replacement opens. Explicit disconnect closes all for that URL.
    pub(super) fn close_home_workspaces(url: &str, keep: Option<WindowHandle<Desktop>>, cx: &mut Context<Self>) {
        let handles: Vec<_> = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).filter(|&h| {
            Some(h) != keep && workspace(h, cx).is_some_and(|ui|
                ui.remote_url.as_deref() == Some(url) && (keep.is_none() || ui.messages.server_lost()))
        }).collect();
        let url = url.to_owned();
        cx.defer(move |cx| {
            for handle in handles {
                crate::view_state::flush(handle.into(), cx);
                let _ = handle.update(cx, |ui, window, _| {
                    if ui.remote_url.as_deref() == Some(&url) && (keep.is_none() || ui.messages.server_lost()) {
                        window.remove_window();
                    }
                });
            }
        });
    }

    /// RemoteManager._disconnect: the server's window closes.
    pub(in crate::servers) fn disconnect_home(&mut self, cx: &mut Context<Self>) {
        let Some(url) = self.menu.take().and_then(|index| self.entries.get(index)).map(|e| e.url.clone()) else { return };
        // Whatever is still signing in or redialing ends with it.
        self.sign_ins.remove(&url);
        cx.default_global::<SignInRetries>().0.remove(&url);
        self.codes.retain(|code| code.profile.url != url);
        self.ssh.remove(&url);
        if cx.has_global::<BackgroundSsh>() {
            cx.global_mut::<BackgroundSsh>().remove(&url);
        }
        Self::close_home_workspaces(&url, None, cx);
        // Explicit Disconnect: the launch no longer reopens this server.
        update_recent_servers(&url, false, cx);
        if let Some(home) = self.home.as_mut() {
            home.cancel_start(Some(&url));
        }
        self.attempts.insert(url, (Attempt::Disconnected, "Disconnected · Server is still saved".into()));
        cx.notify();
    }

    /// RemoteManager._connect_all: every saved server not yet connected or
    /// signing in; the first workspace ready opens.
    pub(in crate::servers) fn connect_all_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // RemoteManager._connect_all → _start_connected_workspace: a server
        // the user is waiting for stays the target, now allowed to create
        // its first session. Otherwise a laid-out server wins over an empty
        // one; a connected server still listing waits and decides then.
        let selected = self.home.as_ref().and_then(|h| h.start.as_ref()).filter(|s| !s.restoring && !s.repick).map(|s| s.url.clone());
        let chosen = selected.map(|url| (url, false)).or_else(|| {
            let preferred = self.home.as_ref().and_then(|h| h.start.as_ref()).map(|s| s.url.clone());
            self.start_candidate(preferred.as_deref(), cx).map(|(url, ..)| (url, true))
        });
        if let Some(home) = self.home.as_mut() {
            home.open_any = chosen.is_none();
            if home.open_any {
                // Nothing can start yet: every server decides as it lists.
                home.start = None;
            }
        }
        let ordered: Vec<String> = self.entries.iter().map(|e| e.url.clone()).collect();
        let skip: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| {
                let needs_input_or_busy = matches!(
                    self.attempts.get(&entry.url),
                    Some((Attempt::Connecting | Attempt::Authenticating | Attempt::Verification | Attempt::Password, _))
                );
                Self::connected(&entry.url, cx).is_some()
                    || needs_input_or_busy
                    || !self.saved.contains(&entry.url)
            })
            .map(|entry| entry.url.clone())
            .collect();
        for url in server_directory::connect_order(&ordered, &skip) {
            if let Some(index) = self.entries.iter().position(|e| e.url == url) {
                if let Some(home) = self.home.as_mut() {
                    home.automatic.insert(url);
                }
                self.open(index, false, window, cx);
            }
        }
        if let (Some((url, repick)), Some(home)) = (chosen, self.home.as_mut()) {
            home.start = Some(Start { repick, ..Start::explicit(url.clone()) });
            // One still signing in opens when it connects (`opened_from_home`).
            if Self::connected(&url, cx).is_some() {
                self.watch_start(window, cx);
            }
        } else {
            self.watch_any(cx);
        }
    }

    /// Connect all's wait on every connected server (`_try_auto_open` on
    /// each transport's signals). Replaced as servers connect; dropped
    /// once one opens or the user takes over.
    fn watch_any(&mut self, cx: &mut Context<Self>) {
        let desktops: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| Self::connected(&entry.url, cx).and_then(|handle| handle.entity(cx).ok()))
            .collect();
        let watches = desktops.iter().map(|desktop| cx.observe(desktop, |ui, _, cx| ui.any_changed(cx))).collect();
        if let Some(home) = self.home.as_mut() {
            home.any_watch = watches;
        }
    }

    /// A watched server changed: once any can start, open it in the list's
    /// window (the observer has none).
    fn any_changed(&mut self, cx: &mut Context<Self>) {
        let waiting = self.home.as_ref().is_some_and(|h| h.open_any && h.start.is_none());
        if !waiting || self.start_candidate(None, cx).is_none() {
            return;
        }
        let (parent, chooser) = (self.parent, cx.weak_entity());
        cx.defer(move |cx| {
            let _ = parent.update(cx, |_, window, cx| {
                let _ = chooser.update(cx, |ui, cx| ui.open_any_step(window, cx));
            });
        });
    }

    /// `_start_connected_workspace` under Connect all: the first server
    /// `_start_target` names becomes the start, as Touch to start's choice.
    fn open_any_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.home.as_ref().is_some_and(|h| h.open_any && h.start.is_none()) {
            return;
        }
        let Some((url, ..)) = self.start_candidate(None, cx) else { return };
        if let Some(home) = self.home.as_mut() {
            home.open_any = false;
            home.any_watch.clear();
            home.start = Some(Start::explicit(url));
        }
        self.watch_start(window, cx);
    }

    /// ServerStart (`_update_start_action`): what Touch to start opens. One
    /// connected server is enough: servers still signing in or offline, and
    /// the launch's restore, never hold it back.
    fn start_target(&self, home: &Home, cx: &App) -> Option<(String, WindowHandle<Desktop>, StartCandidate)> {
        self.start_candidate(home.start.as_ref().map(|s| s.url.as_str()), cx)
    }

    /// RemoteManager._start_target(true) over the connected servers, the
    /// waiting start's `preferred` server first: a laid-out one, else the
    /// first known to be empty.
    fn start_candidate(&self, preferred: Option<&str>, cx: &App) -> Option<(String, WindowHandle<Desktop>, StartCandidate)> {
        let servers: Vec<(&str, WindowHandle<Desktop>, Option<StartCandidate>)> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let handle = Self::connected(&entry.url, cx)?;
                Some((entry.url.as_str(), handle, workspace(handle, cx).and_then(Desktop::start_candidate)))
            })
            .collect();
        let kinds: Vec<(&str, Option<StartCandidate>)> = servers.iter().map(|&(url, _, kind)| (url, kind)).collect();
        let (url, kind) = super::empty_session::pick_start(&kinds, preferred)?;
        let &(_, handle, _) = servers.iter().find(|(known, ..)| *known == url)?;
        Some((url.to_owned(), handle, kind))
    }

    /// A connected server whose inventory or layout is still arriving:
    /// Touch to start may become available without any other change.
    fn start_pending(&self, cx: &App) -> bool {
        self.entries.iter().any(|entry| {
            Self::connected(&entry.url, cx)
                .and_then(|handle| workspace(handle, cx))
                .is_some_and(|desktop| desktop.start_candidate().is_none())
        })
    }

    pub(in crate::servers) fn home_page(
        &self,
        home: &Home,
        list: Div,
        compact: bool,
        safe: &gpui::Edges<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let page_trace = AboutTrace::<crate::tab_transition::PlatformTrace>::open(home.about.is_some(), ABOUT_PAGE_TRACE);
        let body = if home.settings_tab { self.settings_section(home, cx) } else { list };
        let connection = self.label("Connection", cx);
        let settings = self.label("Settings", cx);
        let available = f32::from(safe_viewport_size(window.viewport_size(), safe).width);
        let tab_width = ((available - 32.) / 2.).clamp(0., 200.);
        // Allow for both insets, borders, the icon and its gap. Hide both icons together.
        let icons = [&connection, &settings].into_iter().all(|label| {
            let run = window.text_style().to_run(label.len());
            let line = window.text_system().shape_line(label.clone().into(), px(16.), &[run], None);
            f32::from(line.width) + 26. + 20. + 8. <= tab_width
        });
        // Deferred menus would paint above a new verification prompt.
        // Keep drafts in memory and restore them after it closes.
        let active = self.front_layer() == ChooserLayer::Page;
        let dictation = home.dictation.as_ref().filter(|_| active).map(|form| key_form::dialog(self, form, window, cx));
        let worlds = active.then(|| self.worlds_layer(window, cx)).flatten();
        let dialog_trace = AboutTrace::<crate::tab_transition::PlatformTrace>::open(home.about.is_some(), ABOUT_DIALOG_TRACE);
        let about = home.about.as_ref().filter(|_| active).map(|report| self.about_dialog(report, window, cx));
        drop(dialog_trace);
        let cover = self.restore_cover(home, cx);
        if cover.is_some() {
            window.request_animation_frame();
        }
        let page = div()
            .size_full()
            .relative()
            .pt(safe.top)
            .pr(safe.right)
            .pb(safe.bottom)
            .pl(safe.left)
            .flex()
            .flex_col()
            .child(self.touch_start(home, safe, window, cx))
            .child(body)
            .child(
                div()
                    .p(px(if compact { 2. } else { 12. }))
                    .px(px(12.))
                    .flex()
                    .justify_center()
                    .gap(px(8.))
                    .child(self.tab("home-connection", connection, icons.then_some("plug.svg"), tab_width, !home.settings_tab, false, cx))
                    .child(self.tab("home-settings", settings, icons.then_some("settings.svg"), tab_width, home.settings_tab, true, cx)),
            )
            .children(cover)
            .children(dictation)
            .children(worlds)
            .children(about);
        drop(page_trace);
        page
    }

    /// ServerStart: the logo, and while a server is ready its pulsing
    /// "Touch to start" bubble.
    fn touch_start(&self, home: &Home, safe: &gpui::Edges<Pixels>, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let target = self.start_target(home, cx);
        let available = target.is_some();
        // Centered in the room beside the camera, if there is one.
        let width = f32::from(safe_viewport_size(window.viewport_size(), safe).width - window.insets().camera);
        let logo_width = if available && width < 480. { 96. } else { 144. };
        // ServerStart.accessibility_name.
        let name = if available { format!("Graffitty · {}", self.label("Touch to start", cx)) } else { "Graffitty".into() };
        if target.is_none() && self.start_pending(cx) {
            window.request_animation_frame();
        }
        // Only the padded logo and bubble accept taps. Their enclosing row
        // spans the safe area, including empty space on either side.
        let start = |ui: &mut Self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>| {
            // Chosen at the tap, not from the frame drawn before it.
            let Some((url, target, kind)) = ui.home.as_ref().and_then(|home| ui.start_target(home, cx)) else { return };
            if let Some(home) = ui.home.as_mut() {
                home.cancel_start(None);
            }
            // RemoteManager._start_empty_when_ready: an empty server
            // opens once its first session is laid out.
            if kind == StartCandidate::Empty {
                if let Some(home) = ui.home.as_mut() {
                    home.start = Some(Start::explicit(url));
                }
                ui.watch_start(window, cx);
                return;
            }
            ui.enter(&url, target, cx);
        };
        let logo_button = div()
            .id("home-start")
            .role(if available { Role::Button } else { Role::Image })
            .aria_label(name.clone())
            .p(px(6.))
            .rounded(px(8.))
            .when(available, |d| d.cursor_pointer()
                .hover(|s| s.bg(rgba(0xffffff18))).active(|s| s.bg(rgba(0xffffff30)))
                .on_click(cx.listener(start)))
            .child(logo().w(px(logo_width)).h(px(logo_width * 58. / 144.)).object_fit(ObjectFit::Contain));
        let mut row = div()
            .id("home-header")
            .pr(window.insets().camera)
            .h(px(88.))
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .child(logo_button);
        if target.is_some() {
            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
            // Sample the original sine on a 15 Hz clock. Other repaints can
            // still sample it between ticks without starting another timer.
            if window.is_visible() && !home.pulse_pending.replace(true) {
                cx.spawn_in(window, async move |chooser, cx| {
                    cx.background_executor().timer(next_pulse(elapsed)).await;
                    let _ = chooser.update_in(cx, |ui, window, cx| {
                        if let Some(home) = &ui.home {
                            home.pulse_pending.set(false);
                            if window.is_visible() {
                                cx.notify();
                            }
                        }
                    });
                }).detach();
            }
            // ServerStart._update_pulse: alpha 1 → 0.2 → 1 over 2.8 s, sine.
            let phase = elapsed.as_secs_f32() % 2.8 / 2.8;
            let alpha = 0.6 + 0.4 * (phase * std::f32::consts::TAU).cos();
            let left = (width + logo_width) / 2. + 16.;
            let bubble_width = (width - left - 8.).clamp(48., 200.);
            row = row
                .child(
                    div()
                        .absolute()
                        .left(px(left - 8.))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .id("home-start-bubble")
                                .role(Role::Button)
                                .aria_label(name)
                                .p(px(8.))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .active(|s| s.opacity(0.75))
                                .on_click(cx.listener(start))
                                .relative()
                                .child(
                                    div()
                                        .w(px(bubble_width))
                                        .min_h(px(48.))
                                        .px(px(10.))
                                        .py(px(5.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(14.))
                                        .bg(rgb(BUTTON))
                                        .border_1()
                                        .border_color(rgb(0x58697d))
                                        .text_size(px(14.))
                                        .text_center()
                                        // Only the words pulse; the bubble stays (the Label's modulate).
                                        .child(div()
                                            .w_full().min_w_0()
                                            .whitespace_normal()
                                            .line_height(px(18.))
                                            .opacity(alpha)
                                            .child(self.label("Touch to start", cx))),
                                )
                                // Sibling after the bordered bubble: GPUI paints a div's border
                                // after its children, so making the tail a child drew the bubble's
                                // left border right across the tail join.
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-5.))
                                        .top(relative(0.5))
                                        .mt(px(-9.))
                                        .w(px(15.))
                                        .h(px(18.))
                                        .child(svg().path(TAIL).absolute().size_full().text_color(rgb(BUTTON)))
                                        .child(svg().path(TAIL_EDGE).absolute().size_full().text_color(rgb(0x58697d))),
                                ),
                        ),
                );
        }
        row
    }

    /// RemoteManager._build_home's Connection and Settings tabs.
    fn tab(&self, id: &'static str, label: String, icon: Option<&'static str>, width: f32, active: bool, settings: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let color = if active { ACCENT } else { TAB_TEXT };
        super::page_button_frame(id, label.clone(), false, false)
            .gap(px(8.))
            .w(px(width))
            .text_center()
            .text_size(px(16.))
            .text_color(rgb(color))
            .when(active, |d| d.bg(rgb(ACTIVE)).border_1().border_color(rgb(ACCENT)))
            .when_some(icon, |d, icon| d.child(
                svg().flex_none().size(px(20.)).path(icon).text_color(rgb(color))
            ))
            .child(label)
            .on_click(cx.listener(move |ui, _, _, cx| {
                if let Some(home) = ui.home.as_mut() {
                    home.settings_tab = settings;
                    home.choosing_language = false;
                }
                ui.menu = None;
                cx.notify();
            }))
    }

    /// RemoteManager's settings section: language and About.
    fn settings_section(&self, home: &Home, cx: &mut Context<Self>) -> Div {
        let preference = cx.global::<language::Preference>().0.clone();
        let current = language::choices()
            .find(|(code, _)| *code == preference)
            .map_or_else(|| preference.clone(), |(_, name)| self.label(name, cx));
        let mut section = div()
            .w_full()
            .max_w(px(1000.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.label("Language", cx))
            .child(
                dropdown_button("home-language", current)
                    .on_click(cx.listener(|ui, _, _, cx| {
                        if let Some(home) = ui.home.as_mut() {
                            home.choosing_language = !home.choosing_language;
                        }
                        cx.notify();
                    })),
            );
        if home.choosing_language {
            let mut list = context_menu::panel(div().id("home-languages").flex().flex_col());
            for (code, name) in language::choices() {
                let code = code.to_owned();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("home-language-{code}")))
                        .h(px(context_menu::ROW))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(context_menu::hover()))
                        .child(div().w(px(14.)).child(if code == preference { "●" } else { "" }))
                        .child(self.label(name, cx))
                        .on_click(cx.listener(move |ui, _, window, cx| {
                            if let Some(home) = ui.home.as_mut() {
                                home.choosing_language = false;
                            }
                            window.dispatch_action(Box::new(language::SelectLanguage(code.clone())), cx);
                            cx.notify();
                        })),
                );
            }
            section = section.child(list);
        }
        section = self.font_cache(home, section, cx);
        section = self.worlds_button(section, cx);
        section = section.child(page_button("home-dictation", self.label("Client-side dictation", cx), false, false).on_click(cx.listener(
            |ui, _, _, cx| {
                if let Some(home) = ui.home.as_mut() {
                    home.dictation = Some(KeyForm::new(false));
                }
                cx.notify();
            },
        )));
        section = section.child(
            page_button("home-privacy", self.label("Privacy Policy", cx), false, false)
                .on_click(|_, _, cx| cx.open_url("https://graffitty.com/privacy")),
        );
        section = section.child(page_button("home-about", self.label("About Graffitty", cx), false, false).on_click(cx.listener(
            // AboutDialog: the build report with Copy and OK.
            |ui, _, _, cx| {
                let report = ui.about_report(cx);
                let list = ui.lists.get(ABOUT_LIST, false);
                if let Some(home) = ui.home.as_mut() {
                    open_about(home, report, &list);
                }
                cx.notify();
            },
        )));
        div().flex_1().min_h_0().flex().flex_col().child(
            div()
                .id("home-settings-scroll")
                .size_full()
                .overflow_y_scroll()
                .elastic_y(&self.lists.get("home-settings", false))
                .p(px(20.))
                .flex()
                .items_start()
                .justify_center()
                .child(section)
                .child(crate::elastic::bar(self.lists.get("home-settings", false))),
        )
    }

    /// RemoteManager._refresh_font_cache: the downloaded fonts' size, and
    /// "Clear font cache" while there is something to clear.
    fn font_cache(&self, home: &Home, section: Div, cx: &mut Context<Self>) -> Div {
        let status = crate::server_fonts::status(cx);
        let mut line = self
            .label("Font cache: %.1f MiB · files: %d", cx)
            .replacen("%.1f", &format!("{:.1}", status.bytes as f64 / 1048576.), 1)
            .replacen("%d", &status.files.to_string(), 1);
        if status.downloading {
            line.push_str(&self.label(" · downloading", cx));
        }
        home.font_refresh.update(status.downloading, cx);
        let disabled = status.files == 0 || status.downloading;
        let hint = self.label("Remove downloaded fonts. Installed and bundled fonts are kept.", cx);
        let title = self.label("Clear font cache", cx);
        let mut clear = page_button("home-font-cache", title.clone(), false, disabled)
            .aria_label(format!("{title}. {hint}"));
        if !disabled {
            clear = clear.on_click(cx.listener(|ui, _, _, cx| {
                let note = match crate::server_fonts::clear(cx) {
                    Ok(cleared) => ui
                        .label("Cleared %.1f MiB. Active terminals keep their loaded fonts.", cx)
                        .replacen("%.1f", &format!("{:.1}", cleared.bytes as f64 / 1048576.), 1),
                    Err(error) => ui.label(&error, cx),
                };
                if let Some(home) = ui.home.as_mut() {
                    home.font_note = Some(note);
                }
                cx.notify();
            }));
        }
        section
            .child(div().flex().flex_col().child(line).children(home.font_note.clone()))
            .child(clear)
            .child(div().w_full().whitespace_normal().text_size(px(14.)).child(hint))
    }

    /// AboutDialog.present: the narrow, scrolling selectable build report;
    /// Copy puts the selected span (or all text) on the clipboard, OK closes it.
    fn about_dialog(&self, report: &str, window: &Window, cx: &mut Context<Self>) -> Div {
        let viewport = window.viewport_size();
        let (w, h) = crate::messages::about_size(f32::from(viewport.width), f32::from(viewport.height));
        let scale = crate::rename::chrome::fit_scale(viewport, [w + 24., h + 132.]);
        let list = self.lists.get(ABOUT_LIST, false);
        list.dialog_frame(window);
        let mut styled = gpui::StyledText::new(report.to_owned());
        if let Some(range) = self.home.as_ref().and_then(|home| home.about_selectable.selected(report)) {
            styled = styled.with_highlights([(
                range,
                gpui::HighlightStyle { background_color: Some(rgb(crate::rename::chrome::SELECTION).into()), ..Default::default() },
            )]);
        }
        let handles = self.home.as_ref().and_then(|home| home.about_selectable.selected(report)).map(|range| {
            crate::selectable::selection_handles(styled.layout().clone(), report.into(), range, cx.weak_entity(),
                |ui| ui.home.as_mut().map(|home| &mut home.about_selectable),
                |ui, at| { if let Some(home) = ui.home.as_mut() { home.about_menu = at; } })
        });
        let layout = styled.layout().clone();
        let index: std::rc::Rc<dyn Fn(Point<Pixels>) -> usize> =
            std::rc::Rc::new(move |at: Point<Pixels>| layout.index_for_position(at).unwrap_or_else(|i| i));
        let text: std::rc::Rc<str> = report.into();
        let (down, moved, up, raw, menu_text) = (text.clone(), text.clone(), text.clone(), text.clone(), text.clone());
        let (index_down, index_moved, index_raw) = (index.clone(), index.clone(), index.clone());
        let owner = cx.weak_entity();
        let contacts = gpui::canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let dragger = owner.clone();
                let drag_text = raw.clone();
                let drag_index = index_raw.clone();
                window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble || e.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    let _ = dragger.update(cx, |ui, cx| {
                        if let Some(home) = ui.home.as_mut()
                            && home.about_selectable.drag(&drag_text, drag_index(e.position))
                        {
                            cx.notify();
                        }
                    });
                });
                let touch_owner = owner.clone();
                let touch_text = raw.clone();
                let touch_index = index_raw.clone();
                window.on_mouse_event(move |e: &gpui::TouchEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Bubble {
                        return;
                    }
                    let over = e.phase == gpui::TouchPhase::Started && hitbox.is_hovered(window);
                    let claimed = touch_owner
                        .update(cx, |ui, cx| {
                            let Some(home) = ui.home.as_mut() else { return false };
                            let now = std::time::Instant::now();
                            home.about_selectable.yield_to_scroll(&ui.lists.get(ABOUT_LIST, false));
                            let contact = match e.phase {
                                gpui::TouchPhase::Started => {
                                    if home.about_selectable.touch_began(e.id.0, e.position, now, over) {
                                        let id = e.id.0;
                                        let hold_text = touch_text.clone();
                                        let hold_index = touch_index.clone();
                                        cx.spawn_in(window, async move |view, cx| {
                                            cx.background_executor().timer(crate::selectable::HOLD).await;
                                            let _ = view.update_in(cx, |ui, window, cx| {
                                                let list = ui.lists.get(ABOUT_LIST, false);
                                                if let Some(home) = ui.home.as_mut()
                                                    && home.about_selectable.yield_to_scroll(&list)
                                                        .hold_elapsed(id, now, &hold_text, &*hold_index)
                                                {
                                                    window.cancel_touch(gpui::TouchId(id));
                                                    cx.notify();
                                                }
                                            });
                                        })
                                        .detach();
                                    }
                                    crate::selectable::Contact::Pass
                                }
                                gpui::TouchPhase::Moved => home.about_selectable.touch_moved(
                                    e.id.0,
                                    e.position,
                                    now,
                                    &touch_text,
                                    &*touch_index,
                                ),
                                gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => home.about_selectable.touch_ended(
                                    e.id.0,
                                    now,
                                    e.phase == gpui::TouchPhase::Cancelled,
                                    &touch_text,
                                    &*touch_index,
                                ),
                                _ => crate::selectable::Contact::Pass,
                            };
                            match contact {
                                crate::selectable::Contact::Pass => false,
                                crate::selectable::Contact::Take => {
                                    window.cancel_touch(e.id);
                                    cx.notify();
                                    true
                                }
                                crate::selectable::Contact::Menu => {
                                    home.about_menu = Some(e.position);
                                    window.cancel_touch(e.id);
                                    cx.notify();
                                    true
                                }
                            }
                        })
                        .unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let menu = self.home.as_ref().and_then(|home| home.about_menu).map(|at| {
            let copy_src = menu_text.clone();
            let select_src = menu_text.clone();
            let copy_disabled = menu_text.is_empty();
            let all_selected = self.home.as_ref().and_then(|home| home.about_selectable.selected(&menu_text)) == Some(0..menu_text.len());
            let y = if at.y >= px(60.) { at.y - px(56.) } else { at.y + px(crate::touch_selection::TARGET) };
            let pill = div().id("home-about-text-menu").flex().items_center().px(px(4.))
                .rounded_full().border_1().border_color(gpui::white().opacity(0.16)).bg(rgba(0x12171f9e)).occlude()
                .on_mouse_down_out(cx.listener(|ui, _, _, cx| {
                    if let Some(home) = ui.home.as_mut() { home.about_menu = None; }
                    cx.notify();
                }));
            let button = |id, label| div().id(id).role(Role::Button).aria_label(SharedString::clone(&label))
                .h(px(40.)).min_w(px(52.)).px(px(12.)).flex().items_center().justify_center().rounded_full()
                .text_size(px(14.)).cursor_pointer().hover(|s| s.bg(rgb(0x343b46))).child(label);
            let pill = pill.child(button("home-about-menu-copy", self.label("Copy", cx).into())
                .when(!copy_disabled, |d| d.on_click(cx.listener(move |ui, _, _, cx| {
                    if let Some(home) = ui.home.as_mut() {
                        home.about_menu = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(home.about_selectable.copy_text(&copy_src)));
                    }
                    cx.notify();
                })))).when(!all_selected, |d| d.child(div().w(px(1.)).h(px(18.)).bg(gpui::white().opacity(0.14)))
                .child(button("home-about-menu-select-all", self.label("Select All", cx).into())
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        if let Some(home) = ui.home.as_mut() { home.about_selectable.select_all(&select_src); }
                        cx.notify();
                    }))));
            deferred(anchored().position(point(at.x, y)).snap_to_window_with_margin(Edges::all(px(4.))).child(pill)).with_priority(3)
        });
        let report_body = div()
            .id("home-about-report-text")
            .relative()
            .w_full()
            .cursor(gpui::CursorStyle::IBeam)
            .whitespace_normal()
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &gpui::MouseDownEvent, _, cx| {
                if let Some(home) = ui.home.as_mut() {
                    home.about_menu = None;
                    home.about_selectable.mouse_press(&down, index_down(e.position), e);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |ui, e: &gpui::MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left)
                    && let Some(home) = ui.home.as_mut()
                    && home.about_selectable.drag(&moved, index_moved(e.position))
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(move |ui, e: &gpui::MouseUpEvent, _, cx| {
                if let Some(home) = ui.home.as_mut() {
                    home.about_selectable.release();
                    if e.click_count >= 2 && home.about_selectable.selected(&up).is_some() {
                        home.about_menu = Some(e.position);
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|ui, _, _, _| {
                if let Some(home) = ui.home.as_mut() {
                    home.about_selectable.release();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &gpui::MouseDownEvent, _, cx| {
                if let Some(home) = ui.home.as_mut() {
                    home.about_menu = Some(e.position);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(styled)
            .child(contacts)
            .when(handles.is_some(), |d| d.pb(px(crate::touch_selection::TARGET)))
            .children(handles);
        #[cfg(target_os = "android")]
        let report_body = {
            let _ = report_body;
            crate::selectable::android::reader("home-about", report.to_owned(), false)
        };
        let copy_report = report.to_owned();
        crate::rename::chrome::backdrop()
            .occlude()
            .bg(rgba(0x00000080))
            .child(
                crate::rename::chrome::panel_scaled(scale)
                    .flex()
                    .flex_col()
                    .gap(px(12. * scale))
                    .child(crate::rename::chrome::title(self.label("About Graffitty", cx)))
                    // The Info dialog's frame: the text scrolls inside a fixed
                    // box and the bar stays on the box, outside the content.
                    .child(
                        div()
                            .relative()
                            .w(px(w * scale))
                            .h(px(h * scale))
                            .child(
                                div()
                                    .id(ABOUT_LIST)
                                    .size_full()
                                    .overflow_y_scroll()
                                    .elastic_y(&list)
                                    .child(report_body),
                            )
                            .child(crate::elastic::bar(list)),
                    )
                    .child(
                        crate::rename::chrome::actions()
                            .child(crate::rename::chrome::button_scaled("home-about-copy", self.label("Copy", cx), true, false, scale).on_click(cx.listener(
                                move |ui, _, _, cx| {
                                    #[cfg(target_os = "android")]
                                    {
                                        let _ = (ui, cx);
                                        crate::selectable::android::action("home-about", true, &copy_report);
                                    }
                                    #[cfg(not(target_os = "android"))]
                                    let copied = ui
                                        .home
                                        .as_ref()
                                        .map_or_else(|| copy_report.clone(), |h| h.about_selectable.copy_text(&copy_report));
                                    #[cfg(not(target_os = "android"))]
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied));
                                },
                            )))
                            .child(crate::rename::chrome::button_scaled("home-about-ok", self.label("OK", cx), true, false, scale).on_click(cx.listener(
                                |ui, _, _, cx| {
                                    let list = ui.lists.get(ABOUT_LIST, false);
                                    if let Some(home) = ui.home.as_mut() {
                                        close_about(home, &list);
                                    }
                                    cx.notify();
                                },
                            ))),
                    ),
            )
            .children(menu)
    }

    /// Keys for the home screen's own dialog; true when it took the key.
    pub(in crate::servers) fn home_key(
        &mut self,
        k: &Keystroke,
        action: graffitty_client_core::input::KeyAction,
        command: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.worlds_key(k, action, cx) {
            return true;
        }
        // AcceptDialog: Escape and Enter close About like OK; Cmd/Ctrl+C copies, Cmd/Ctrl+A selects all.
        if let Some(home) = self.home.as_mut().filter(|h| h.about.is_some()) {
            if command && k.key == "c" {
                if let Some(report) = &home.about {
                    #[cfg(target_os = "android")]
                    crate::selectable::android::action("home-about", true, report);
                    #[cfg(not(target_os = "android"))]
                    cx.write_to_clipboard(ClipboardItem::new_string(home.about_selectable.copy_text(report)));
                }
                cx.stop_propagation();
                return true;
            }
            if command && k.key == "a" {
                if let Some(report) = &home.about {
                    #[cfg(target_os = "android")]
                    crate::selectable::android::action("home-about", false, report);
                    #[cfg(not(target_os = "android"))]
                    home.about_selectable.select_all(report);
                }
                cx.stop_propagation();
                cx.notify();
                return true;
            }
            match about_dismiss_key(&k.key, action) {
                AboutDismissKey::Close => {
                    close_about(home, &self.lists.get(ABOUT_LIST, false));
                    cx.stop_propagation();
                    cx.notify();
                    return true;
                }
                AboutDismissKey::Ignore => {
                    cx.stop_propagation();
                    return true;
                }
                AboutDismissKey::Other => {}
            }
        }
        if self.key_form().is_none() {
            return false;
        }
        key_form::key(self, k, action, cx);
        cx.stop_propagation();
        true
    }

    /// AboutDialog's report for this app.
    fn about_report(&self, cx: &App) -> String {
        crate::messages::about_report(&|source| self.label(source, cx))
    }

    pub(in crate::servers) fn launch_cover(&mut self, window: &mut Window) {
        // The home page also renders behind workspaces. Only its own window drives the fade.
        if window.window_handle() == self.parent && let Some(home) = self.home.as_mut() {
            home.cover.draw(window);
        }
    }

    fn cancel_launch_cover(&mut self, window: &mut Window) {
        if window.window_handle() == self.parent && let Some(home) = self.home.as_mut() {
            home.cover.cancel(window);
        }
    }
}

impl KeyFormHost for Chooser {
    fn key_text() -> Typing {
        Typing::DictationKey
    }

    fn key_form(&mut self) -> Option<&mut KeyForm> {
        self.home.as_mut()?.dictation.as_mut()
    }

    fn close_key_form(&mut self, _: &mut Context<Self>) {
        if let Some(home) = self.home.as_mut() {
            home.dictation = None;
        }
    }

    fn form_label(&self, source: &str, cx: &App) -> String {
        self.label(source, cx)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AboutDismissKey {
    Other,
    Ignore,
    Close,
}

fn about_dismiss_key(key: &str, action: graffitty_client_core::input::KeyAction) -> AboutDismissKey {
    if !matches!(key, "escape" | "enter") {
        AboutDismissKey::Other
    } else if action == graffitty_client_core::input::KeyAction::Press {
        AboutDismissKey::Close
    } else {
        AboutDismissKey::Ignore
    }
}

#[cfg(test)]
mod tests {
    use super::{ABOUT_DIALOG_TRACE, ABOUT_PAGE_TRACE, AboutDismissKey, AboutTrace, Start, about_dismiss_key, activation_ends_cover, close_about_state, drop_launch_server, next_pulse};
    use gpui::{Point, point, px};
    use graffitty_client_core::input::KeyAction;

    thread_local! {
        /// (recording, calls) for a recorder standing in for ATrace.
        static TRACE: std::cell::RefCell<(bool, Vec<String>)> = const { std::cell::RefCell::new((false, Vec::new())) };
    }

    struct Recorder;

    impl crate::tab_transition::SystemTrace for Recorder {
        fn enabled() -> bool {
            TRACE.with_borrow_mut(|(on, calls)| {
                calls.push("ask".into());
                *on
            })
        }
        fn begin(label: &std::ffi::CStr) {
            TRACE.with_borrow_mut(|(_, calls)| calls.push(format!("begin {}", label.to_str().unwrap())));
        }
        fn end() {
            TRACE.with_borrow_mut(|(_, calls)| calls.push("end".into()));
        }
    }

    /// One home_page frame as it traces: the page slice, the dialog nested in it.
    fn frame(about: bool, on: bool, stop_mid_frame: bool) -> Vec<String> {
        TRACE.set((on, Vec::new()));
        let page = AboutTrace::<Recorder>::open(about, ABOUT_PAGE_TRACE);
        if stop_mid_frame {
            TRACE.with_borrow_mut(|(on, _)| *on = false);
        }
        let dialog = AboutTrace::<Recorder>::open(about, ABOUT_DIALOG_TRACE);
        drop(dialog);
        drop(page);
        TRACE.with_borrow(|(_, calls)| calls.clone())
    }

    #[test]
    fn an_about_frame_traces_the_dialog_inside_the_page_under_it() {
        assert_eq!(frame(true, true, false), ["ask", "begin Graffitty.AboutPage", "ask", "begin Graffitty.AboutDialog", "end", "end"]);
    }

    #[test]
    fn about_slices_open_only_while_about_shows_and_a_trace_records() {
        assert!(frame(false, true, false).is_empty(), "About closed: not even asked");
        assert_eq!(frame(true, false, false), ["ask", "ask"], "no recording: nothing begins");
        // A recording stopped mid-frame never leaves an unpaired end.
        assert_eq!(frame(true, true, true), ["ask", "begin Graffitty.AboutPage", "ask", "end"]);
    }

    #[test]
    fn home_page_wraps_only_about_dialog_in_the_dialog_slice() {
        let source = include_str!("home.rs");
        let page = source.find("fn home_page(").unwrap();
        let body = &source[page..page + source[page..].find("\n    }\n").unwrap()];
        let at = |needle: &str| body.find(needle).unwrap_or_else(|| panic!("home_page lacks {needle}"));
        let opened = at("AboutTrace::<crate::tab_transition::PlatformTrace>::open(home.about.is_some(), ABOUT_PAGE_TRACE)");
        let dialog = at("ABOUT_DIALOG_TRACE)");
        let built = at("self.about_dialog(report, window, cx)");
        let closed = at("drop(dialog_trace);");
        let page_closed = at("drop(page_trace);");
        assert!(opened < dialog && dialog < built && built < closed && closed < page_closed);
        assert_eq!(body.matches("about_dialog(").count(), 1);
    }

    #[test]
    fn pulse_deadlines_stay_aligned_after_a_late_frame() {
        use std::time::Duration;
        let tick = next_pulse(Duration::ZERO);
        assert_eq!(tick.as_millis(), 66);
        let late = Duration::from_millis(17);
        assert_eq!(next_pulse(tick * 3 + late), tick - late);
        assert_eq!(next_pulse(tick * 4), tick);
    }

    #[test]
    fn only_a_window_that_was_active_ends_the_cover_when_it_loses_activation() {
        assert!(!activation_ends_cover(false, false), "opening the first window");
        assert!(activation_ends_cover(false, true), "backgrounded or behind a workspace");
        assert!(!activation_ends_cover(true, true) && !activation_ends_cover(true, false));
    }

    #[test]
    fn closing_about_rests_its_elastic_list_and_clears_selection() {
        let report = "Graffitty: 0.0.16".to_owned();
        let mut about = Some(report.clone());
        let mut selectable = crate::selectable::Selectable::default();
        selectable.select_all(&report);
        let mut menu = Some(point(px(20.), px(20.)));
        let list = crate::elastic::ElasticList::default();

        assert!(list.pan(point(px(0.), px(24.)), gpui::TouchPhase::Started, 0.));
        list.handle().set_offset(point(px(0.), px(-40.)));
        list.handle().set_overscroll(point(px(0.), px(-18.)));
        assert!(list.active());

        close_about_state(&mut about, &mut selectable, &mut menu, &list);
        assert!(about.is_none());
        assert_eq!(selectable.selected(&report), None);
        assert!(menu.is_none());
        assert!(!list.active());
        assert_eq!(list.handle().offset(), Point::default());
        assert_eq!(list.handle().overscroll(), Point::default());
    }

    /// UI-12: cancelling the launch's Telegram code stops waiting for that
    /// server and hands the launch to the next recent one; the grace
    /// fallback skipped while the dialog was open, so it runs now. Other
    /// servers' launch state is untouched.
    #[test]
    fn a_cancelled_launch_code_hands_the_launch_to_the_next_server() {
        let urls = |list: &[&str]| list.iter().map(|url| url.to_string()).collect::<Vec<_>>();
        let mut start = Some(Start::new("ws://a".into(), false));
        let mut restore = urls(&["ws://a", "ws://b"]);
        assert!(drop_launch_server(&mut start, &mut restore, "ws://a"));
        assert!(start.is_none(), "the cancelled server no longer opens");
        assert_eq!(restore, urls(&["ws://b"]));

        let mut start = Some(Start::new("ws://a".into(), false));
        let mut restore = urls(&["ws://a"]);
        assert!(!drop_launch_server(&mut start, &mut restore, "ws://a"), "no other recent server");
        assert!(start.is_none() && restore.is_empty());

        let mut start = Some(Start::new("ws://a".into(), true));
        let mut restore = urls(&["ws://a", "ws://b"]);
        assert!(!drop_launch_server(&mut start, &mut restore, "ws://c"), "a server outside the launch");
        assert!(start.as_ref().is_some_and(|s| s.url == "ws://a" && s.restoring));
        assert_eq!(restore, urls(&["ws://a", "ws://b"]));
    }

    #[test]
    fn about_dismiss_key_closes_only_on_press_and_swallows_repeats() {
        assert_eq!(about_dismiss_key("escape", KeyAction::Press), AboutDismissKey::Close);
        assert_eq!(about_dismiss_key("enter", KeyAction::Press), AboutDismissKey::Close);
        assert_eq!(about_dismiss_key("escape", KeyAction::Repeat), AboutDismissKey::Ignore);
        assert_eq!(about_dismiss_key("enter", KeyAction::Repeat), AboutDismissKey::Ignore);
        assert_eq!(about_dismiss_key("escape", KeyAction::Release), AboutDismissKey::Ignore);
        assert_eq!(about_dismiss_key("c", KeyAction::Press), AboutDismissKey::Other);
    }
}
