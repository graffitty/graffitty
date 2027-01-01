//! One camera per app. A focused monitor receives the gestures of its group.
use super::*;
use graffitty_hand_tracking::{Action, Gestures, Hand, model, recording::Recorder};
use std::time::{Duration, Instant};

/// Hand gestures run on macOS, Windows and Linux. On phones and tablets
/// the panel never opens and no model is read or downloaded.
pub(super) const SUPPORTED: bool = cfg!(hand_camera);

/// The downloaded hand model, under `models` in the app data directory.
/// The app never ships it: the panel downloads, checks and removes it.
pub(super) fn model_store() -> Option<&'static model::Store> {
    if !SUPPORTED {
        return None;
    }
    static STORE: std::sync::OnceLock<model::Store> = std::sync::OnceLock::new();
    let root = commands::platform_dirs().data?.join("models");
    Some(STORE.get_or_init(|| model::Store::new(root)))
}

/// How often the camera list is read again while the panel is open, so a
/// camera plugged in or out shows within this time.
#[cfg(hand_camera)]
const CAMERA_LIST_EVERY: Duration = Duration::from_secs(2);

/// The camera to open: the remembered one while it is connected, else
/// `None`, the automatic choice.
#[cfg(hand_camera)]
pub(super) fn camera_choice(cameras: &[hand_camera::Device], remembered: Option<&str>) -> Option<String> {
    let id = remembered?;
    cameras.iter().any(|camera| camera.id == id).then(|| id.to_owned())
}

/// The camera may start: a checked model is in place and no job changes it.
#[cfg_attr(not(hand_camera), allow(dead_code))]
fn model_ready(status: &model::Status) -> bool {
    status.installed && !status.busy()
}

#[derive(Default)]
struct Owner(Option<WeakEntity<Desktop>>);
impl Global for Owner {}

#[cfg_attr(not(hand_camera), allow(dead_code))]
pub(super) struct Panel {
    pub open: bool,
    pub camera: bool,
    pub actions: bool,
    pub background_pause: bool,
    pub wide_preview: bool,
    pub status: String,
    pub hands: Vec<Hand>,
    pub gestures: Gestures,
    pub aspect: f32,
    #[cfg(hand_camera)]
    pub capture: Option<hand_camera::Camera>,
    /// The connected cameras, the automatic choice first. Read again every
    /// [`CAMERA_LIST_EVERY`] while the panel is open.
    #[cfg(hand_camera)]
    pub cameras: Vec<hand_camera::Device>,
    /// The camera the user chose, remembered in hand-panel.json. `None`, or
    /// one that is not connected, means the automatic choice.
    pub camera_id: Option<String>,
    /// The first camera list arrived: the camera waits for it.
    listed: bool,
    /// The list is being read on a timer.
    watching: bool,
    /// What the running camera was opened with ([`camera_choice`]).
    opened: Option<String>,
    /// An unplugged camera switched to another one that has shown no frame
    /// yet. A second loss now is explained, so a camera that never delivers
    /// cannot loop.
    switched: bool,
    pub fps: f32,
    last_frame: Option<Instant>,
    recorder: Recorder,
    epoch: Instant,
    wait_idle: bool,
    running: bool,
    scheduled: bool,
    peer: Option<WindowHandle<Desktop>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            open: false,
            camera: false,
            actions: true,
            background_pause: true,
            wide_preview: true,
            status: String::new(),
            hands: vec![],
            gestures: Default::default(),
            aspect: 4. / 3.,
            #[cfg(hand_camera)]
            capture: None,
            #[cfg(hand_camera)]
            cameras: vec![],
            camera_id: None,
            listed: false,
            watching: false,
            opened: None,
            switched: false,
            fps: 0.,
            last_frame: None,
            recorder: Default::default(),
            epoch: Instant::now(),
            wait_idle: false,
            running: false,
            scheduled: false,
            peer: None,
        }
    }
}

#[cfg_attr(not(hand_camera), allow(dead_code))]
impl Panel {
    fn load_preferences(&mut self, data: &Value) {
        self.background_pause = data["pause_in_background"].as_bool().unwrap_or(true);
        self.camera_id = data["camera"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
    }

    fn preferences(&self) -> Value {
        json!({
            "pause_in_background": self.background_pause,
            "camera": self.camera_id,
        })
    }

    /// The user chose a camera in the panel; `None` is Automatic. The camera
    /// turns on and reopens when the choice differs from the one running.
    pub(super) fn choose_camera(&mut self, id: Option<String>) {
        self.camera_id = id;
        self.camera = true;
        self.switched = false;
        self.reopen_if_changed();
    }

    /// A new camera list. True when it differs from the last one. The
    /// running camera reopens when the choice changed: the remembered
    /// camera came back, or left.
    #[cfg(hand_camera)]
    fn list_cameras(&mut self, cameras: Vec<hand_camera::Device>) -> bool {
        let changed = !self.listed || self.cameras != cameras;
        self.listed = true;
        if changed {
            self.cameras = cameras;
            self.reopen_if_changed();
        }
        changed
    }

    /// What the camera opens with now: the remembered camera while it is
    /// connected; the automatic choice otherwise, and while a camera that
    /// took over after an unplug has shown no frame yet.
    #[cfg(hand_camera)]
    fn camera_to_open(&self) -> Option<String> {
        if self.switched {
            return None;
        }
        camera_choice(&self.cameras, self.camera_id.as_deref())
    }

    fn reopen_if_changed(&mut self) {
        #[cfg(hand_camera)]
        if self.capture.is_some() && self.camera_to_open() != self.opened {
            self.capture = None;
            self.status.clear();
        }
    }

    /// The camera in use was unplugged. True when another one may take
    /// over; false when the one that took over was lost before it showed a
    /// frame, so the loss is explained.
    fn switch_after_unplug(&mut self) -> bool {
        !std::mem::replace(&mut self.switched, true)
    }

    /// One tracked frame through the recogniser at its capture time.
    /// Returns the actions to act on.
    fn track(&mut self, hands: Vec<Hand>, aspect: f32, at: Instant, monitor_group: bool) -> Vec<Action> {
        if let Some(prev) = self.last_frame.replace(at) {
            let rate = 1. / at.saturating_duration_since(prev).as_secs_f32().max(0.001);
            self.fps = if self.fps == 0. { rate } else { self.fps * 0.8 + rate * 0.2 };
        }
        self.switched = false;
        self.hands = hands;
        self.aspect = aspect;
        let time = at.saturating_duration_since(self.epoch).as_secs_f64();
        self.gestures.set_monitor_group(monitor_group);
        let actions = self.gestures.update(&self.hands, aspect, time);
        self.recorder.push(time, aspect, &self.hands, self.gestures.mode(), &actions);
        let acted = if self.actions && !self.wait_idle { actions } else { Vec::new() };
        if self.gestures.mode().is_empty() {
            self.wait_idle = false;
        }
        acted
    }
}

/// A session step ends the batch: the rest of it belonged to the session
/// it left.
#[cfg_attr(not(hand_camera), allow(dead_code))]
fn until_session(mut events: Vec<Action>) -> Vec<Action> {
    if let Some(i) = events.iter().position(|a| matches!(a, Action::Session(d) if *d != 0)) {
        events.truncate(i + 1);
    }
    events
}

fn prefs() -> Option<std::path::PathBuf> {
    Some(commands::state_directory()?.join("hand-panel.json"))
}

impl Desktop {
    pub(super) fn toggle_hands(&mut self, actions_only: bool, cx: &mut Context<Self>) {
        if !SUPPORTED {
            return;
        }
        if let Some(owner) = cx
            .try_global::<Owner>()
            .and_then(|o| o.0.as_ref()?.upgrade())
            && owner.entity_id() != cx.entity_id()
            && owner.read(cx).hands.open
        {
            owner.update(cx, |ui, cx| ui.toggle_hands(actions_only, cx));
            return;
        }
        if actions_only {
            if !self.hands.open {
                return;
            }
            self.hands.actions = !self.hands.actions;
        } else {
            self.hands.open = !self.hands.open;
            self.toggle_local_panel(dock::HANDS, cx);
            if self.hands.open {
                cx.set_global(Owner(Some(cx.weak_entity())));
                self.hands.camera = true;
                if let Some(data) = prefs()
                    .and_then(|p| std::fs::read(p).ok())
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                {
                    self.hands.load_preferences(&data);
                }
                #[cfg(hand_camera)]
                self.watch_cameras(cx);
                // Learn the download size for the panel. Nothing is
                // downloaded until the user asks.
                if let Some(store) = model_store() {
                    let status = store.status();
                    if !status.installed && !status.busy() && status.download_size.is_none() {
                        store.check();
                    }
                }
            }
        }
        self.hand_changed(cx);
    }

    pub(super) fn hand_changed(&mut self, cx: &mut Context<Self>) {
        let h = &mut self.hands;
        if let Some(file) = prefs() {
            let _ = std::fs::create_dir_all(file.parent().unwrap());
            if let Err(e) = std::fs::write(
                file,
                h.preferences()
                    .to_string(),
            ) {
                eprintln!("Hand preferences: {e}");
            }
        }
        if !h.open || !h.camera {
            #[cfg(hand_camera)]
            {
                h.capture = None;
            }
            h.last_frame = None;
            h.fps = 0.;
            h.hands.clear();
            h.gestures = Gestures::default();
            h.status.clear();
        }
        if !h.actions {
            h.wait_idle = true;
        }
        cx.notify();
    }

    pub(super) fn save_hands(&mut self, cx: &mut Context<Self>) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let saved = commands::state_directory().and_then(|p| {
            self.hands
                .recorder
                .save(&p.join(format!("hand-recordings/hand-{stamp}.jsonl")))
                .ok()
        });
        self.hands.status = self.label(if saved.is_some() {
            "Recording saved"
        } else {
            "Could not save the recording"
        });
        cx.notify();
    }

    fn dispatch_hand(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Monitor(at) => self.hand_monitor(at, window, cx),
            Action::Move(_)
            | Action::Drop
            | Action::Commit
            | Action::ResizeBegin
            | Action::Resize(_) => self.hand_carry(action, window, cx),
            _ => self.hand_motion(action, window, cx),
        }
    }

    pub(super) fn poll_hands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(hand_camera)]
        self.poll_camera(window, cx);
        #[cfg(not(hand_camera))]
        let _ = (window, cx);
    }

    /// Reads the camera list off the UI thread now and every
    /// [`CAMERA_LIST_EVERY`] while the panel is open. Listing never asks
    /// for camera access.
    #[cfg(hand_camera)]
    fn watch_cameras(&mut self, cx: &mut Context<Self>) {
        if self.hands.watching {
            return;
        }
        self.hands.watching = true;
        cx.spawn(async move |ui, cx| {
            loop {
                let cameras = cx.background_executor().spawn(async { hand_camera::devices() }).await;
                let open = ui.update(cx, |ui, cx| {
                    if !ui.hands.open {
                        ui.hands.watching = false;
                        ui.hands.listed = false;
                        return false;
                    }
                    if ui.hands.list_cameras(cameras) {
                        cx.notify();
                    }
                    true
                });
                if !open.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(CAMERA_LIST_EVERY).await;
            }
        })
        .detach();
    }

    #[cfg(hand_camera)]
    fn poll_camera(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.hands.open && !self.hands.running && self.hands.peer.is_none() {
            return;
        }
        let peer = self
            .monitor
            .as_ref()
            .and_then(|m| m.focused_peer(cx))
            .filter(|h| h.window_id() != window.window_handle().window_id());
        let active = window.is_window_active() || peer.is_some() || cx.active_window().is_some();
        let model = model_store().map(|store| store.status());
        let ready = model.as_ref().is_some_and(model_ready);
        // A running download repaints the panel's progress.
        let working = self.hands.open && model.as_ref().is_some_and(|m| m.busy());
        // The camera waits for the first camera list, so it opens the
        // remembered camera at once instead of switching to it.
        let capture = ready
            && self.hands.listed
            && self.hands.open
            && self.hands.camera
            && (active || !self.hands.background_pause);
        if (capture || working) && !self.hands.scheduled {
            self.hands.scheduled = true;
            cx.spawn(async move |ui, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let _ = ui.update(cx, |ui, cx| {
                    ui.hands.scheduled = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let mut events = Vec::new();
        if !capture {
            self.hands.capture = None;
            self.hands.last_frame = None;
            self.hands.fps = 0.;
            self.hands.hands.clear();
            self.hands.gestures = Gestures::default();
            if model.is_none() {
                self.hands.status = self.label("Hand gestures could not start.");
            } else if ready && self.hands.camera && self.hands.listed {
                self.hands.status = self.label("Paused while Graffitty is in the background.");
            } else if !ready {
                self.hands.status.clear();
            }
        } else {
            let h = &mut self.hands;
            let frames = (|| {
                if h.capture.is_none() {
                    let store = model_store().ok_or("no app data directory")?;
                    // After an unplug the list may still name the lost
                    // camera for a moment: open the automatic choice.
                    let choice = h.camera_to_open();
                    h.capture = Some(hand_camera::Camera::start(store.clone(), choice.clone())?);
                    h.opened = choice;
                    h.status.clear();
                }
                h.capture.as_mut().unwrap().poll()
            })();
            match frames {
                // Unplugged: the next poll opens the automatic choice, or
                // reports that no camera is left.
                Err(error) if error == hand_camera::DISCONNECTED && h.switch_after_unplug() => {
                    eprintln!("Hand camera: {error} Switching to another camera.");
                    h.capture = None;
                    h.last_frame = None;
                    h.fps = 0.;
                    h.hands.clear();
                    h.gestures = Gestures::default();
                    h.wait_idle = true;
                }
                Err(error) => {
                    eprintln!("Hand camera: {error}");
                    let state = h
                        .capture
                        .as_ref()
                        .map(|c| c.state())
                        .unwrap_or(hand_camera::State::Failed);
                    let message = hand_panel::failure_text(state, &error);
                    h.last_frame = None;
                    h.gestures = Gestures::default();
                    h.camera = false;
                    h.capture = None;
                    h.hands.clear();
                    self.hands.status = self.label(message);
                }
                Ok(frames) if frames.is_empty() => {
                    if h.last_frame
                        .is_some_and(|t| t.elapsed() >= Duration::from_secs(5))
                    {
                        h.last_frame = None;
                        h.fps = 0.;
                        h.hands.clear();
                        h.gestures = Gestures::default();
                        h.wait_idle = true;
                    }
                }
                Ok(frames) => {
                    let monitor_group = self.monitor.is_some();
                    for frame in frames {
                        events.extend(h.track(frame.hands, frame.aspect, frame.at, monitor_group));
                    }
                    events = until_session(events);
                }
            }
        }
        let enabled = self.hands.last_frame.is_some()
            && self
                .hands
                .capture
                .as_ref()
                .is_some_and(|c| matches!(c.state(), hand_camera::State::Running))
            && self.hands.actions;
        let previous = self.hands.peer.take();
        if self.hands.running && (!enabled || previous != peer) {
            if let Some(old) = previous {
                cx.defer(move |cx| {
                    let _ = old.update(cx, |ui, w, cx| ui.dispatch_hand(Action::Commit, w, cx));
                });
            } else {
                self.dispatch_hand(Action::Commit, window, cx);
            }
        }
        self.hands.running = enabled;
        if !enabled {
            return;
        }
        if let Some(target) = peer {
            self.hands.peer = peer;
            cx.defer(move |cx| {
                let _ = target.update(cx, move |ui, w, cx| {
                    for event in events {
                        ui.dispatch_hand(event, w, cx);
                    }
                });
            });
        } else {
            for event in events {
                self.dispatch_hand(event, window, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Panel, model, model_ready, until_session};
    #[cfg(hand_camera)]
    use super::camera_choice;
    #[cfg(hand_camera)]
    use crate::hand_camera::Device;
    use std::time::{Duration, Instant};

    #[test]
    fn the_background_pause_choice_survives_reopening() {
        let mut panel = Panel::default();
        panel.load_preferences(&serde_json::json!({}));
        assert!(panel.background_pause);
        panel.background_pause = false;
        let mut reopened = Panel::default();
        reopened.load_preferences(&panel.preferences());
        assert!(!reopened.background_pause);
        assert!(reopened.actions);
    }

    #[cfg(hand_camera)]
    fn device(id: &str) -> Device {
        Device { id: id.into(), name: format!("Camera {id}") }
    }

    #[cfg(hand_camera)]
    #[test]
    fn the_chosen_camera_is_remembered_and_automatic_while_it_is_absent() {
        let mut panel = Panel::default();
        panel.choose_camera(Some("usb".into()));
        assert!(panel.camera, "choosing a camera turns it on");
        let mut reopened = Panel::default();
        reopened.load_preferences(&panel.preferences());
        assert_eq!(reopened.camera_id.as_deref(), Some("usb"));
        // Not connected: the automatic choice, and the choice is kept.
        assert_eq!(camera_choice(&[device("built-in")], reopened.camera_id.as_deref()), None);
        assert_eq!(camera_choice(&[], Some("usb")), None);
        assert_eq!(camera_choice(&[device("built-in"), device("usb")], reopened.camera_id.as_deref()).as_deref(), Some("usb"));
        assert_eq!(camera_choice(&[device("built-in"), device("usb")], None), None);
        // Automatic is saved as no camera; so are an empty or missing one.
        panel.choose_camera(None);
        assert!(panel.preferences()["camera"].is_null());
        for data in [serde_json::json!({}), serde_json::json!({"camera": ""}), serde_json::json!({"camera": 3})] {
            reopened.load_preferences(&data);
            assert_eq!(reopened.camera_id, None);
        }
    }

    #[cfg(hand_camera)]
    #[test]
    fn the_camera_list_reports_a_change_once() {
        let mut panel = Panel::default();
        assert!(panel.list_cameras(vec![]), "the first list always counts: the camera waits for it");
        assert!(!panel.list_cameras(vec![]));
        assert!(panel.list_cameras(vec![device("a")]), "plugged in");
        assert!(!panel.list_cameras(vec![device("a")]));
        assert!(panel.list_cameras(vec![device("a"), device("b")]));
        assert!(panel.list_cameras(vec![device("b")]), "unplugged");
        assert_eq!(panel.cameras, [device("b")]);
    }

    #[test]
    fn an_unplugged_camera_switches_once_then_explains() {
        let mut panel = Panel::default();
        assert!(panel.switch_after_unplug());
        assert!(!panel.switch_after_unplug(), "lost again before any frame: explain");
        // A frame from the camera that took over: the next loss switches again.
        panel.track(vec![], 1., Instant::now(), false);
        assert!(panel.switch_after_unplug());
        // Choosing a camera by hand starts over.
        panel.choose_camera(None);
        assert!(panel.switch_after_unplug());
    }

    /// The list still names the unplugged camera until it is read again.
    /// The camera that takes over opens as the automatic choice, so the
    /// fresh list does not reopen it a second time.
    #[cfg(hand_camera)]
    #[test]
    fn the_camera_that_takes_over_is_not_reopened_by_the_next_list() {
        let mut panel = Panel::default();
        panel.camera_id = Some("usb".into());
        panel.list_cameras(vec![device("built-in"), device("usb")]);
        assert_eq!(panel.camera_to_open().as_deref(), Some("usb"));
        assert!(panel.switch_after_unplug());
        assert_eq!(panel.camera_to_open(), None, "the stale list still names usb");
        panel.list_cameras(vec![device("built-in")]);
        assert_eq!(panel.camera_to_open(), None, "unchanged: nothing reopens");
        // Plugged in again after frames arrived: back to the remembered one.
        panel.track(vec![], 1., Instant::now(), false);
        panel.list_cameras(vec![device("built-in"), device("usb")]);
        assert_eq!(panel.camera_to_open().as_deref(), Some("usb"));
    }

    #[test]
    fn the_camera_waits_for_an_installed_model_that_no_job_is_changing() {
        let status = |installed, stage| model::Status { installed, stage, ..Default::default() };
        assert!(model_ready(&status(true, model::Stage::Idle)));
        assert!(!model_ready(&status(false, model::Stage::Idle)));
        assert!(!model_ready(&status(false, model::Stage::Downloading)));
        assert!(!model_ready(&status(true, model::Stage::Removing)));
    }

    #[test]
    fn each_tracked_frame_counts_at_its_capture_time() {
        let mut panel = Panel::default();
        let start = Instant::now();
        assert!(panel.track(vec![], 4. / 3., start, false).is_empty());
        // Two frames polled together still read 25 fps, not one late frame.
        panel.track(vec![], 16. / 9., start + Duration::from_millis(40), false);
        assert!((panel.fps - 25.).abs() < 0.1, "{}", panel.fps);
        assert_eq!((panel.aspect, panel.last_frame), (16. / 9., Some(start + Duration::from_millis(40))));
        // A frame captured before an earlier one never breaks the rate.
        panel.track(vec![], 1., start, false);
        assert!(panel.fps.is_finite());
    }

    #[test]
    fn an_idle_recogniser_ends_the_wait_and_suspended_actions_stay_quiet() {
        let mut panel = Panel { wait_idle: true, actions: false, ..Default::default() };
        assert!(panel.track(vec![], 1., Instant::now(), false).is_empty());
        assert!(!panel.wait_idle, "no gesture under way: the next one acts");
    }

    #[test]
    fn a_session_step_ends_the_batch() {
        let batch = vec![Action::Fit, Action::Session(1), Action::Scroll(0.5), Action::FitAll];
        assert_eq!(until_session(batch), [Action::Fit, Action::Session(1)]);
        let quiet = vec![Action::Session(0), Action::Font(1)];
        assert_eq!(until_session(quiet.clone()), quiet, "a zero step switches nothing");
        assert!(until_session(vec![]).is_empty());
    }
}
