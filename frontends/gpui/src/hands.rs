//! One camera per app. A focused monitor receives the gestures of its group.
use super::*;
use graffitty_hand_tracking::{Action, Gestures, Hand, model, recording::Recorder};
use std::time::{Duration, Instant};

/// Hand gestures run on macOS only. Elsewhere, phones and tablets
/// included, the panel never opens and no model is read or downloaded.
pub(super) const SUPPORTED: bool = cfg!(target_os = "macos");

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

/// The camera may start: a checked model is in place and no job changes it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn model_ready(status: &model::Status) -> bool {
    status.installed && !status.busy()
}

#[derive(Default)]
struct Owner(Option<WeakEntity<Desktop>>);
impl Global for Owner {}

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
    #[cfg(target_os = "macos")]
    pub capture: Option<hand_camera::Camera>,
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
            #[cfg(target_os = "macos")]
            capture: None,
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

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Panel {
    fn load_preferences(&mut self, data: &Value) {
        self.background_pause = data["pause_in_background"].as_bool().unwrap_or(true);
    }

    fn preferences(&self) -> Value {
        json!({
            "pause_in_background": self.background_pause,
        })
    }

    /// One tracked frame through the recogniser at its capture time.
    /// Returns the actions to act on.
    fn track(&mut self, hands: Vec<Hand>, aspect: f32, at: Instant, monitor_group: bool) -> Vec<Action> {
        if let Some(prev) = self.last_frame.replace(at) {
            let rate = 1. / at.saturating_duration_since(prev).as_secs_f32().max(0.001);
            self.fps = if self.fps == 0. { rate } else { self.fps * 0.8 + rate * 0.2 };
        }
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
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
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
            #[cfg(target_os = "macos")]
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
        #[cfg(target_os = "macos")]
        self.poll_camera(window, cx);
        #[cfg(not(target_os = "macos"))]
        let _ = (window, cx);
    }

    #[cfg(target_os = "macos")]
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
        let capture = ready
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
            } else if ready && self.hands.camera {
                self.hands.status = self.label("Paused while Graffitty is in the background.");
            } else if !ready {
                self.hands.status.clear();
            }
        } else {
            let h = &mut self.hands;
            let frames = (|| {
                if h.capture.is_none() {
                    let store = model_store().ok_or("no app data directory")?;
                    h.capture = Some(hand_camera::Camera::start(store.clone())?);
                    h.status.clear();
                }
                h.capture.as_mut().unwrap().poll()
            })();
            match frames {
                Err(error) => {
                    eprintln!("Hand camera: {error}");
                    let state = h
                        .capture
                        .as_ref()
                        .map(|c| c.state())
                        .unwrap_or(hand_camera::State::Failed);
                    let message = hand_panel::camera_text(Some(state), false)
                        .unwrap_or("Hand gestures could not start.");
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
