//! This device's view of each remote server, kept in `remote-views.json`: the
//! last session per server, and per server/session/epoch the active tab and
//! each tab's focused pane and camera. Saves wait 0.4 s after the view settles
//! (RemoteClient.view_save_timer).
use super::*;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

/// RemoteClient.view_save_timer.
const SAVE_DELAY: Duration = Duration::from_millis(400);

/// One tab's saved camera (WorkspaceView.save_navigation): Main View, or the
/// canvas point at the view's middle and its zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Saved {
    overview: bool,
    center: [f32; 2],
    zoom: f32,
    pan_only: bool,
}

impl Saved {
    /// RemoteViewState._navigation.
    fn parse(value: &Value) -> Option<Self> {
        let overview = value["overview"].as_bool()?;
        if value.get("pan_only").is_some_and(|v| !v.is_boolean()) {
            return None;
        }
        let center = value["center"].as_array().filter(|c| c.len() == 2)?;
        let [x, y] = [center[0].as_f64()?, center[1].as_f64()?];
        let zoom = value["zoom"].as_f64().filter(|z| z.is_finite() && *z > 0.)?;
        (x.is_finite() && y.is_finite()).then_some(Self {
            overview,
            center: [x as f32, y as f32],
            zoom: zoom as f32,
            pan_only: value["pan_only"].as_bool().unwrap_or(false),
        })
    }

    fn to_json(self) -> Value {
        json!({"overview": self.overview, "center": self.center, "zoom": self.zoom, "pan_only": self.overview && self.pan_only})
    }

    pub(super) fn projection(self, area: [f32; 4], (w, h): (f32, f32), inset_shift: [f32; 2]) -> (f32, f32, f32) {
        let scale = self.zoom;
        // restore_navigation: the keyboard open now moves the centre with it.
        let center = [0, 1].map(|a| self.center[a] + inset_shift[a] / scale.max(0.01));
        (scale, w * 0.5 - (center[0] - area[0]) * scale, h * 0.5 - (center[1] - area[1]) * scale)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct InstantReveal {
    connection: u64,
    workspace: String,
    tab: u64,
    pane: u64,
}

/// The window's view state for its server.
#[derive(Default)]
pub(super) struct State {
    /// (url, workspace, epoch) the restore below was read for.
    loaded: Option<(String, String, String)>,
    /// Saved views of tabs not shown since they were read.
    views: BTreeMap<u64, Saved>,
    /// The tab to show first, read with the views.
    pub active: Option<u64>,
    /// What the last save (or read) saw, and when the next save is due.
    seen: Option<String>,
    due: Option<Instant>,
    /// Wakes the window when the save is due; a later change replaces it.
    wake: Option<Task<()>>,
    /// The failure cause already reported for the file.
    warned: Option<&'static str>,
    /// Pending reveal target that should snap without `FitMotion` (cross-session agent focus).
    instant_reveal: Option<InstantReveal>,
}

impl State {
    /// Until the first render applies the restored camera, the window can
    /// still show the previous tab's framing. Capture must leave it pending.
    fn capture(&self, tab: u64, live: impl FnOnce() -> Option<Saved>) -> Option<Saved> {
        self.views.get(&tab).copied().or_else(live)
    }

    /// Drops an unapplied saved camera for `tab` when an explicit fit supersedes it.
    pub(super) fn discard_saved_view(&mut self, tab: u64) -> bool {
        self.views.remove(&tab).is_some()
    }

    pub(super) fn mark_instant_reveal(&mut self, connection: u64, workspace: &str, tab: u64, pane: u64) {
        self.instant_reveal = Some(InstantReveal {
            connection,
            workspace: workspace.to_owned(),
            tab,
            pane,
        });
    }

    pub(super) fn clear_instant_reveal(&mut self) {
        self.instant_reveal = None;
    }

    pub(super) fn take_instant_reveal(&mut self, connection: u64, workspace: &str, tab: Option<u64>, pane: u64) -> bool {
        self.instant_reveal.take().is_some_and(|target| {
            target.connection == connection
                && target.workspace == workspace
                && Some(target.tab) == tab
                && target.pane == pane
        })
    }
}

/// RemoteViewState._server.
fn server_key(url: &str) -> String {
    hex(&Sha256::digest(url.trim().trim_end_matches('/').as_bytes()))
}

/// RemoteViewState._key: JSON [url, workspace].
fn connection_key(url: &str, workspace: &str) -> String {
    let text = serde_json::to_string(&json!([url.trim().trim_end_matches('/'), workspace])).unwrap_or_default();
    hex(&Sha256::digest(text.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn path() -> Option<PathBuf> {
    servers::views_path().ok()
}

/// A version 1 document, or an empty one.
fn read() -> Value {
    path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(|value| value["version"].as_f64() == Some(1.) && value["connections"].is_object())
        .unwrap_or_else(|| json!({"version": 1, "connections": {}, "sessions": {}, "recent_connections": []}))
}

/// RemoteClient's preferred session: the profile's, else the last one this
/// device used on `url` (RemoteViewState.session), else none. Whatever it
/// is, `restore_session` opens the server's first session when it is gone.
pub(super) fn initial_session(profile: &str, url: &str) -> String {
    preferred_session(&read(), profile, url)
}

fn preferred_session(document: &Value, profile: &str, url: &str) -> String {
    if !profile.is_empty() {
        return profile.to_owned();
    }
    document["sessions"][server_key(url)].as_str().unwrap_or_default().to_owned()
}

/// A saved entry for this epoch: `(active, tabs)` (RemoteViewState._entry).
fn entry<'a>(document: &'a Value, url: &str, workspace: &str, epoch: &str) -> Option<&'a Value> {
    let entry = &document["connections"][connection_key(url, workspace)];
    (entry["epoch"].as_str() == Some(epoch) && entry["tabs"].is_object()).then_some(entry)
}

/// RemoteViewState's failure causes: a full disk, a quota, or anything else.
fn cause(error: &std::io::Error) -> &'static str {
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::EDQUOT) {
        return "quota";
    }
    if error.kind() == std::io::ErrorKind::StorageFull {
        return "full";
    }
    "other"
}

/// The cameras and focused panes of a local session whose window shows
/// another server, by tab.
pub(super) struct HomeView {
    descriptor: std::path::PathBuf,
    tabs: Vec<(u64, Value)>,
    panes: BTreeMap<u64, u64>,
}

/// Saves a remote window's view now: it is about to close, and a save still
/// waiting for the view to settle would be lost.
pub(super) fn flush(window: AnyWindowHandle, cx: &mut App) {
    if let Some(desktop) = window.downcast::<Desktop>() {
        let _ = desktop.update(cx, |ui, window, cx| ui.sync_saved_views(window, cx, true));
    }
}

impl Desktop {
    /// The remote server this window's views belong to; a local window keeps
    /// none (RemoteClient._save_view skips `shared_local`).
    fn view_identity(&self) -> Option<(String, String)> {
        let url = self.remote_url.clone()?;
        (!self.workspace.is_empty()).then(|| (url, self.workspace.clone()))
    }

    /// After a topology for `epoch`: read the saved active tab, focused
    /// panes and cameras once per server, session and epoch
    /// (RemoteViewState.active_tab / restore_tab).
    pub(super) fn load_saved_views(&mut self, epoch: &str) {
        let Some((url, workspace)) = self.view_identity() else { return };
        let identity = (url.clone(), workspace.clone(), epoch.to_owned());
        if self.view_state.loaded.as_ref() == Some(&identity) {
            return;
        }
        self.view_state.loaded = Some(identity);
        self.view_state.views.clear();
        self.view_state.active = None;
        self.view_state.clear_instant_reveal();
        let document = read();
        let Some(entry) = entry(&document, &url, &workspace, epoch) else { return };
        self.view_state.active = entry["active"].as_u64().filter(|tab| self.state.tabs.contains_key(tab));
        for (tab, saved) in entry["tabs"].as_object().into_iter().flatten() {
            let Some(tab) = tab.parse::<u64>().ok().filter(|tab| self.state.tabs.contains_key(tab)) else { continue };
            if let Some(view) = Saved::parse(&saved["navigation"]) && !self.tab_views.contains_key(&tab) {
                self.view_state.views.insert(tab, view);
            }
            // Closed or hidden panes cannot regain focus through a saved preference.
            let focused = saved["focused"].as_u64();
            let shown = self.state.layout.tabs.get(&tab).is_some_and(|layout| {
                focused.is_some_and(|id| layout.window(&pane_id::address(id)).is_some_and(|w| w.shown))
            });
            if let Some(id) = focused.filter(|_| shown) {
                self.last_pane_by_tab.entry(tab).or_insert(id);
            }
        }
    }

    /// The shown tab's saved camera, once it can be projected.
    pub(super) fn restore_saved_view(&mut self, win: &Window) {
        let Some(tab) = self.tab else { return };
        let Some(area) = self.tab_area(tab) else { return };
        let Some(saved) = self.view_state.views.remove(&tab) else { return };
        let (w, h) = self.view_size(win);
        let top = self.tab_bar_height();
        let previous = self.resize_anchor.take();
        // Preserve mobile keyboard height deltas that coincide with restoring a saved tab.
        framing::accumulate_mobile_inset_shift(
            &mut self.inset_shift,
            previous,
            self.touch.enabled,
            [w, h],
            top,
        );
        if !saved.overview {
            self.framing = framing::FrameMode::Main;
            self.navigation = Default::default();
            self.record_resize_anchor(win);
            return;
        }
        let view = saved.projection(area, (w, h), self.inset_shift);
        self.keep_view(win, area, view);
        // Preserve the saved excursion kind without distorting the restored zoom:
        // pan_only=true still returns to Main on typing, while pan_only=false stays
        // chosen even when its zoom happens to equal Main's fit.
        self.navigation = if saved.pan_only {
            self.navigation.as_pan_only()
        } else {
            self.navigation.as_chosen()
        };
        self.record_resize_anchor(win);
    }

    fn view_size(&self, win: &Window) -> (f32, f32) {
        let size = win.viewport_size();
        (f32::from(size.width), f32::from(size.height) - self.chrome_height())
    }

    /// One tab's camera.
    fn saved_view(&self, win: &Window, tab: u64, (mode, navigation): (framing::FrameMode, framing::Navigation)) -> Option<Saved> {
        let area = self.tab_area(tab)?;
        let (w, h) = self.view_size(win);
        let fit = self.fit_projection(win, area, mode);
        let (scale, x, y) = navigation.project(fit.0, fit.1, fit.2);
        let overview = mode != framing::FrameMode::Main || navigation != framing::Navigation::default();
        // save_navigation: as if the keyboard were closed.
        let shift = self.inset_shift.map(|s| s / scale.max(0.01));
        Some(Saved {
            overview,
            center: [area[0] + (w * 0.5 - x) / scale - shift[0], area[1] + (h * 0.5 - y) / scale - shift[1]],
            zoom: scale,
            pan_only: mode == framing::FrameMode::Main && navigation.is_pan_only(),
        })
    }

    /// A tab's camera as the checkpoint saves it (`navigation`), or
    /// None before it was ever shown.
    pub(super) fn tab_navigation(&self, win: &Window, tab: u64) -> Option<Value> {
        self.view_state.capture(tab, || {
            let view = if Some(tab) == self.tab {
                (self.framing, self.navigation)
            } else {
                self.tab_views.get(&tab).copied()?
            };
            self.saved_view(win, tab, view)
        }).map(Saved::to_json)
    }

    /// A restored checkpoint's camera for `tab`, applied when it is shown
    /// (Checkpoints._import_shared → WorkspaceView.restore_navigation).
    pub(super) fn adopt_navigation(&mut self, tab: u64, navigation: &Value) {
        if let Some(view) = Saved::parse(navigation) {
            self.view_state.views.insert(tab, view);
        }
    }

    /// This window is about to show another server: what its local session
    /// looks like now, or the look a remote window already carries.
    pub(super) fn leave_home(&mut self, win: &Window) -> Option<HomeView> {
        if self.connection.client.is_remote() {
            return self.home_view.take();
        }
        let mut panes = self.last_pane_by_tab.clone();
        panes.extend(self.tab.zip(self.pane));
        Some(HomeView {
            descriptor: self.connection.descriptor.clone(),
            tabs: self.state.layout.tabs.keys().filter_map(|&tab| Some((tab, self.tab_navigation(win, tab)?))).collect(),
            panes,
        })
    }

    /// The other half of [`Self::leave_home`], on the new desktop before its
    /// first frame: back on the same local server, its tabs look as before.
    pub(super) fn arrive(&mut self, view: Option<HomeView>) {
        if self.connection.client.is_remote() {
            self.home_view = view;
        } else if self.background_server {
            // It stayed connected behind the window and kept its own view.
        } else if let Some(view) = view.filter(|view| view.descriptor == self.connection.descriptor) {
            for (tab, navigation) in &view.tabs {
                self.adopt_navigation(*tab, navigation);
            }
            self.last_pane_by_tab.extend(view.panes);
        }
    }

    /// Each frame: schedule a save 0.4 s after the view last changed, and
    /// write it once navigation has settled (RemoteClient._save_view).
    pub(super) fn sync_saved_views(&mut self, win: &mut Window, cx: &mut Context<Self>, immediate: bool) {
        if !self.workspace_topology_ready || self.session_switching.is_some() || self.restoring_session.is_some() { return; }
        let Some((url, workspace)) = self.view_identity() else { return };
        let Some(epoch) = self.view_state.loaded.as_ref().filter(|l| l.0 == url && l.1 == workspace).map(|l| l.2.clone()) else { return };
        let Some(tab) = self.tab else { return };
        if self.view_state.views.contains_key(&tab) || self.tab_area(tab).is_none() { return; }
        let current = (self.framing, self.navigation);
        let signature = format!("{workspace}|{tab}|{:?}|{:?}|{:?}|{:?}", self.pane, current_key(current), self.tab_views.iter().map(|(t, v)| (*t, current_key(*v))).collect::<Vec<_>>(), self.last_pane_by_tab);
        let now = Instant::now();
        if self.view_state.seen.as_deref() != Some(signature.as_str()) {
            self.view_state.seen = Some(signature);
            self.view_state.due = Some(now + SAVE_DELAY);
            if !immediate {
                self.view_state.wake = Some(cx.spawn_in(win, async move |view, cx| {
                    cx.background_executor().timer(SAVE_DELAY).await;
                    let _ = view.update(cx, |_, cx| cx.notify());
                }));
                return;
            }
        }
        let navigating = self.pan.is_some() || self.geometry.is_some() || self.fit_motion.is_some() || self.wheel.active();
        if self.view_state.due.is_none() { return; }
        if !immediate && (self.view_state.due.is_some_and(|due| now < due) || navigating) {
            if navigating && self.view_state.due.is_some() {
                win.request_animation_frame();
            }
            return;
        }
        self.view_state.due = None;
        self.view_state.wake = None;
        let mut tabs = serde_json::Map::new();
        let mut document = read();
        let key = connection_key(&url, &workspace);
        if let Some(previous) = entry(&document, &url, &workspace, &epoch) {
            tabs = previous["tabs"].as_object().cloned().unwrap_or_default();
        }
        for (&id, layout) in &self.state.layout.tabs {
            let focused = if Some(id) == self.tab { self.pane } else { self.last_pane_by_tab.get(&id).copied() }
                .or_else(|| pane_id::parse(&layout.focused));
            let mut saved = json!({"focused": focused.map_or(json!(-1), |id| json!(id))});
            if let Some(navigation) = self.tab_navigation(win, id) {
                saved["navigation"] = navigation;
            }
            tabs.insert(id.to_string(), saved);
        }
        document["connections"][key] = json!({"epoch": epoch, "active": tab, "tabs": tabs});
        document["sessions"][server_key(&url)] = json!(workspace);
        let Some(path) = path() else { return };
        let written = (|| {
            if let Some(directory) = path.parent() {
                std::fs::create_dir_all(directory)?;
            }
            let temporary = path.with_extension("json.tmp");
            std::fs::write(&temporary, document.to_string())?;
            std::fs::rename(&temporary, &path)
        })();
        match written {
            Ok(()) => self.view_state.warned = None,
            Err(error) => {
                let cause = cause(&error);
                if self.view_state.warned == Some(cause) {
                    return;
                }
                self.view_state.warned = Some(cause);
                // RemoteViewState._save_failed.
                let (title, body) = match cause {
                    "full" => ("Storage full", self.label("Free space on this device so Graffitty can save your workspace view.")),
                    "quota" => ("Storage quota exceeded", self.label("Free space on this device so Graffitty can save your workspace view.")),
                    _ => ("Workspace layout", self.label("Could not save the workspace view on this device: %s").replacen("%s", &error.to_string(), 1)),
                };
                self.post_notice(notifications::Level::Warning, title, body, 8., None, cx);
            }
        }
    }
}

/// A comparable stand-in for a tab's camera.
fn current_key((mode, navigation): (framing::FrameMode, framing::Navigation)) -> String {
    format!("{:?}{:?}", mode, navigation)
}

#[cfg(test)]
mod tests {
    use super::{Saved, connection_key, preferred_session, server_key};
    use graffitty_client_core::remote_state::restore_session;
    use serde_json::json;

    #[test]
    fn immediate_recapture_preserves_pending_camera_until_render() {
        let mut state = super::State::default();
        let overview = Saved { overview: true, center: [-32., 48.], zoom: 0.5, pan_only: true };
        let main = Saved { overview: false, center: [0., 0.], zoom: 1., pan_only: false };
        state.views.insert(7, overview);
        assert_eq!(state.capture(7, || Some(main)), Some(overview));
        assert_eq!(state.capture(8, || Some(main)), Some(main));
        assert_eq!(state.views.remove(&7), Some(overview));
        assert_eq!(state.capture(7, || Some(main)), Some(main));
    }

    #[test]
    fn a_missing_or_stale_session_opens_the_servers_first() {
        let sessions = json!([{"id": "s1", "name": "main"}, {"id": "s2", "name": "work"}]);
        let empty = json!({"version": 1, "connections": {}, "sessions": {}});
        // No file or no entry for this server: the server's first session.
        let preferred = preferred_session(&empty, "", "ws://a:7183");
        assert_eq!(restore_session(&sessions, &preferred).as_deref(), Some("s1"));
        // A remembered session the server no longer lists: the same.
        let stale = json!({"sessions": {server_key("ws://a:7183"): "gone"}});
        let preferred = preferred_session(&stale, "", "ws://a:7183");
        assert_eq!(preferred, "gone");
        assert_eq!(restore_session(&sessions, &preferred).as_deref(), Some("s1"));
        // A remembered one that still exists, and the profile's own first.
        let saved = json!({"sessions": {server_key("ws://a:7183"): "s2"}});
        assert_eq!(restore_session(&sessions, &preferred_session(&saved, "", "ws://a:7183")).as_deref(), Some("s2"));
        assert_eq!(preferred_session(&saved, "main", "ws://a:7183"), "main");
    }

    #[test]
    fn an_empty_catalog_preserves_the_saved_session_preference_for_a_later_reconnect() {
        use graffitty_client_core::remote_state::save_view;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-views.json");
        let url = "wss://example.test/remote";
        let session = "$4";
        let document = json!({
            "version": 1,
            "sessions": {server_key(url): session},
            "connections": {}
        });
        save_view(&path, &serde_json::to_vec(&document).unwrap()).unwrap();
        let reopened: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let preferred = preferred_session(&reopened, "", url);
        assert!(restore_session(&json!([]), &preferred).is_none());
        let selected = restore_session(&json!([{"id":"$2"},{"id":"$4"}]), &preferred).unwrap();
        assert_eq!(selected, session);
    }

    #[test]
    fn keys_match_references_remote_view_state() {
        // sha256 of `["ws://a:7183","main"]` and of `ws://a:7183`.
        assert_eq!(connection_key("ws://a:7183/ ", "main"), connection_key("ws://a:7183", "main"));
        assert_eq!(server_key("ws://a:7183/"), server_key("ws://a:7183"));
        assert_eq!(server_key("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn navigation_round_trips_and_rejects_bad_values() {
        let saved = Saved { overview: true, center: [10., 20.], zoom: 0.5, pan_only: true };
        assert_eq!(Saved::parse(&saved.to_json()), Some(saved));
        assert_eq!(Saved::parse(&json!({"overview": true, "center": [0, 0], "zoom": 0})), None);
        assert_eq!(Saved::parse(&json!({"overview": true, "center": [0, 0], "zoom": 1, "pan_only": 1})), None);
        assert!(Saved::parse(&json!({"overview": false, "center": [0, 0], "zoom": 1})).is_some_and(|s| !s.pan_only));
        for malformed in [
            json!({"overview": true, "center": [0], "zoom": 1}),
            json!({"overview": true, "center": [null, 0], "zoom": 1}),
            json!({"overview": true, "center": ["x", 0], "zoom": 1}),
            json!({"overview": true, "center": [0, 0], "zoom": -0.5}),
            json!({"overview": true, "center": [0, 0], "zoom": "large"}),
            json!({"overview": true, "center": [0, 0], "zoom": 1, "pan_only": "yes"}),
            json!({"overview": "true", "center": [0, 0], "zoom": 1}),
        ] {
            assert_eq!(Saved::parse(&malformed), None, "must reject malformed navigation: {malformed}");
        }
        let main_view = Saved::parse(&json!({"overview": false, "center": [0, 0], "zoom": 1, "pan_only": true})).unwrap();
        assert!(!main_view.overview);
        assert_eq!(main_view.to_json()["pan_only"], json!(false));
    }

    #[test]
    fn saved_overview_without_pan_only_restores_as_chosen_and_pan_only_round_trips_across_tabs() {
        use crate::framing::{FrameMode, Navigation};
        use graffitty_scene_core::main_detent::{fit_in_insets, should_return_to_main_on_typing};

        let area = [0., 34., 1000., 700.];
        let inside = [8., 42., 400., 350.];
        let main = fit_in_insets([1000., 700.], [0.; 4], area, area, 1.);

        // Saved Overview missing `pan_only` stays valid and restores as chosen (typing keeps Overview).
        let legacy_overview = Saved::parse(&json!({"overview": true, "center": [530.0, 384.0], "zoom": main.0})).unwrap();
        assert!(legacy_overview.overview && !legacy_overview.pan_only);
        let legacy_view = legacy_overview.projection(area, (1000., 700.), [0., 0.]);
        let legacy_nav = Navigation::default().rebased(FrameMode::Main, legacy_view, main).as_chosen();
        assert!(!legacy_nav.is_pan_only());
        assert!(!should_return_to_main_on_typing(legacy_nav.is_pan_only(), false, area, inside));

        // A pan-only excursion survives serialization and tab switching while an unsaved tab has no saved view.
        let excursion = Saved { overview: true, center: [540., 384.], zoom: main.0, pan_only: true };
        let parsed_excursion = Saved::parse(&excursion.to_json()).unwrap();
        assert_eq!(parsed_excursion, excursion);
        let mut state = super::State::default();
        state.views.insert(1, parsed_excursion);
        assert_eq!(state.views.get(&2), None, "unsaved tab falls back to default Main View");
        let restored = state.views.remove(&1).unwrap();
        let restored_view = restored.projection(area, (1000., 700.), [0., 0.]);
        let restored_nav = Navigation::default().rebased(FrameMode::Main, restored_view, main).as_pan_only();
        assert!(restored_nav.is_pan_only());
        assert!(should_return_to_main_on_typing(restored_nav.is_pan_only(), false, area, inside));

        // A zoomed Overview saves with `pan_only: false` and remains chosen after restore.
        let zoomed = Saved { overview: true, center: [333., 444.], zoom: 0.4, pan_only: false };
        let parsed_zoomed = Saved::parse(&zoomed.to_json()).unwrap();
        assert!(parsed_zoomed.overview && !parsed_zoomed.pan_only);
        let zoomed_view = parsed_zoomed.projection(area, (1000., 700.), [0., 0.]);
        let zoomed_nav = Navigation::default().rebased(FrameMode::Main, zoomed_view, main).as_chosen();
        assert!(!zoomed_nav.is_pan_only());
        assert!(!should_return_to_main_on_typing(zoomed_nav.is_pan_only(), false, area, inside));
    }

    #[test]
    fn instant_reveal_matches_only_its_target_pane_and_clears_once() {
        let mut state = super::State::default();
        assert!(!state.take_instant_reveal(1, "beta", Some(10), 42));

        // Wrong pane must not consume instant mode and clears the stale mark.
        state.mark_instant_reveal(1, "beta", 10, 42);
        assert!(!state.take_instant_reveal(1, "beta", Some(10), 7), "a reveal for another pane must not consume instant mode");
        assert!(!state.take_instant_reveal(1, "beta", Some(10), 42), "stale instant target was cleared by the intervening reveal");

        // Stale connection, workspace, or tab must not trigger instant snap for a reused pane ID.
        state.mark_instant_reveal(1, "beta", 10, 42);
        assert!(!state.take_instant_reveal(2, "beta", Some(10), 42));
        state.mark_instant_reveal(1, "beta", 10, 42);
        assert!(!state.take_instant_reveal(1, "gamma", Some(10), 42));
        state.mark_instant_reveal(1, "beta", 10, 42);
        assert!(!state.take_instant_reveal(1, "beta", Some(11), 42));
        state.mark_instant_reveal(1, "beta", 10, 42);
        assert!(!state.take_instant_reveal(1, "beta", None, 42));

        // Exact match applies once.
        state.mark_instant_reveal(1, "beta", 10, 42);
        assert!(state.take_instant_reveal(1, "beta", Some(10), 42));
        assert!(!state.take_instant_reveal(1, "beta", Some(10), 42), "instant mode applies once");

        // Explicit clear cancels a pending mark.
        state.mark_instant_reveal(1, "beta", 10, 42);
        state.clear_instant_reveal();
        assert!(!state.take_instant_reveal(1, "beta", Some(10), 42));
    }

    #[test]
    fn discard_saved_view_clears_only_the_fitted_tab() {
        let mut state = super::State::default();
        let overview = Saved { overview: true, center: [550., 400.], zoom: 0.8, pan_only: false };
        state.views.insert(10, overview);
        state.views.insert(20, overview);
        assert!(state.discard_saved_view(10));
        assert!(!state.discard_saved_view(10));
        assert!(!state.views.contains_key(&10));
        assert_eq!(state.views.get(&20).copied(), Some(overview));
    }

    #[test]
    fn mobile_saved_view_restore_preserves_keyboard_inset_shift_without_double_counting() {
        use crate::framing::{ResizeAnchor, accumulate_mobile_inset_shift};

        let full = [411.0_f32, 700.];
        let kb_open = [411.0_f32, 450.];
        let top = 42.0_f32;
        let area = [0.0_f32, top, full[0], full[1]];
        let saved = Saved { overview: true, center: [200., 350.], zoom: 0.8, pan_only: false };
        let previous: ResizeAnchor = (full, top, 1, area, (1.0, 0., 0.), [0.; 4]);
        let mut shift = [0.0_f32; 2];

        // Entering a saved-view tab on the same frame the soft keyboard opens must
        // accumulate the height delta before projecting and refreshing the anchor.
        accumulate_mobile_inset_shift(&mut shift, Some(previous), true, kb_open, top);
        assert!((shift[1] - (-125.0)).abs() < 1e-4, "expected -125 px inset shift, got {shift:?}");
        let full_projected = saved.projection(area, (full[0], full[1]), [0., 0.]);
        let kb_projected = saved.projection(area, (kb_open[0], kb_open[1]), shift);
        assert!((kb_projected.2 - full_projected.2).abs() < 1e-4, "restored screen Y stays pinned under open keyboard");

        // The immediately following `anchor_navigation` sees the refreshed anchor at
        // `kb_open` and must not double-count `inset_shift[1]`.
        let refreshed: ResizeAnchor = (kb_open, top, 2, area, kb_projected, [0.; 4]);
        accumulate_mobile_inset_shift(&mut shift, Some(refreshed), true, kb_open, top);
        assert!((shift[1] - (-125.0)).abs() < 1e-4);

        // Closing the soft keyboard returns `inset_shift[1]` cleanly to zero.
        accumulate_mobile_inset_shift(&mut shift, Some(refreshed), true, full, top);
        assert!(shift[1].abs() < 1e-4, "closing keyboard restores inset_shift to 0, got {shift:?}");

        let mut last = full;
        for inset in [0., 320., 320., 0., 420., 420., 0., 500., 0.] {
            let size = [full[0], full[1] - inset];
            let anchor: ResizeAnchor = (last, top, 2, area, full_projected, [0.; 4]);
            accumulate_mobile_inset_shift(&mut shift, Some(anchor), true, size, top);
            assert_eq!(shift, [0., -inset * 0.5]);
            let shown = saved.projection(area, (size[0], size[1]), shift);
            assert!((shown.2 - full_projected.2).abs() < 1e-4);
            last = size;
        }

        // Non-touch or width-changing resizes never touch `inset_shift`.
        let mut unchanged = [0.0_f32; 2];
        accumulate_mobile_inset_shift(&mut unchanged, Some(previous), false, kb_open, top);
        accumulate_mobile_inset_shift(&mut unchanged, Some(previous), true, [500., 450.], top);
        assert_eq!(unchanged, [0., 0.]);
    }

    #[test]
    fn distinct_sessions_preserve_independent_overview_projections_and_epoch_isolation() {
        let url = "ws://fixture.test:7183";
        let alpha_key = connection_key(url, "$1");
        let beta_key = connection_key(url, "$2");
        assert_ne!(alpha_key, beta_key);

        let alpha = Saved { overview: true, center: [-230., 415.], zoom: 0.63, pan_only: false };
        let beta = Saved { overview: true, center: [740., -125.], zoom: 1.37, pan_only: false };
        let document = json!({
            "version": 1,
            "connections": {
                alpha_key: {
                    "epoch": "ep-1",
                    "active": 2,
                    "tabs": {"2": {"focused": 2, "navigation": alpha.to_json()}}
                },
                beta_key: {
                    "epoch": "ep-1",
                    "active": 5,
                    "tabs": {"5": {"focused": 5, "navigation": beta.to_json()}}
                }
            },
            "sessions": {}
        });

        let a_entry = super::entry(&document, url, "$1", "ep-1").expect("alpha entry");
        let b_entry = super::entry(&document, url, "$2", "ep-1").expect("beta entry");
        assert_eq!(a_entry["active"], 2);
        assert_eq!(b_entry["active"], 5);
        assert_eq!(Saved::parse(&a_entry["tabs"]["2"]["navigation"]), Some(alpha));
        assert_eq!(Saved::parse(&b_entry["tabs"]["5"]["navigation"]), Some(beta));
        assert!(super::entry(&document, url, "$1", "ep-other").is_none());

        // Saved::projection places center at the viewport midpoint and shifts by inset_shift / zoom.
        let area = [100., 50., 1200., 800.];
        let (w, h) = (1000., 700.);
        for saved in [alpha, beta] {
            let (scale, ox, oy) = saved.projection(area, (w, h), [0., 0.]);
            assert!((scale - saved.zoom).abs() < 1e-6);
            let screen_x = ox + (saved.center[0] - area[0]) * scale;
            let screen_y = oy + (saved.center[1] - area[1]) * scale;
            assert!((screen_x - w * 0.5).abs() < 1e-3 && (screen_y - h * 0.5).abs() < 1e-3);

            let (k_scale, k_ox, k_oy) = saved.projection(area, (w, h), [0., 120.]);
            assert!((k_scale - saved.zoom).abs() < 1e-6);
            assert!((k_ox - ox).abs() < 1e-3);
            assert!(((oy - k_oy) - 120.).abs() < 1e-3);
        }
    }

    #[test]
    fn url_workspace_epoch_isolation_and_multi_server_sessions() {
        use graffitty_client_core::remote_state::save_view;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-views.json");
        let url = "ws://example.test:7183";
        let key = connection_key(url, "main");
        let bad_key = connection_key("ws://bad-tabs.test:7183", "main");
        let document = json!({
            "version": 1,
            "connections": {
                key: {
                    "epoch": "live-owner",
                    "active": 11,
                    "tabs": {"11": {"focused": 12, "navigation": {"overview": false, "center": [0, 0], "zoom": 1.0, "pan_only": false}}}
                },
                bad_key: {
                    "epoch": "live-owner",
                    "active": 11,
                    "tabs": []
                }
            },
            "sessions": {server_key(url): "work"}
        });
        save_view(&path, &serde_json::to_vec(&document).unwrap()).unwrap();
        let reopened: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

        assert!(super::entry(&reopened, "ws://example.test:7183/", "main", "live-owner").is_some());
        assert!(super::entry(&reopened, "ws://other.test:7183", "main", "live-owner").is_none());
        assert!(super::entry(&reopened, url, "different", "live-owner").is_none());
        assert!(super::entry(&reopened, url, "main", "different").is_none());
        assert!(super::entry(&reopened, "ws://bad-tabs.test:7183", "main", "live-owner").is_none());

        assert_eq!(preferred_session(&reopened, "", "ws://example.test:7183/"), "work");
        assert_eq!(preferred_session(&reopened, "", "ws://other.test:7183"), "");
    }

    #[test]
    fn save_failure_cause_classifies_storage_full_quota_and_other() {
        assert_eq!(super::cause(&std::io::Error::from(std::io::ErrorKind::StorageFull)), "full");
        #[cfg(unix)]
        assert_eq!(super::cause(&std::io::Error::from_raw_os_error(libc::EDQUOT)), "quota");
        assert_eq!(super::cause(&std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied")), "other");
        assert_eq!(super::cause(&std::io::Error::new(std::io::ErrorKind::NotFound, "missing parent")), "other");
    }
}
