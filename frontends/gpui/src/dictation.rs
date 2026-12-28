//! Microphone dictation, kept tied to the pane it started on.
//!
//! - Server dictation runs on the window's own connection, local or network.
//!   No second attach, so no second login.
//! - The recording thread streams to the selected device provider or sends
//!   Opus packets to the UI thread for server dictation.
//! - The bar shows the live transcript while recording (UI-06S, [`preview`]).
//! - A provider key saved on this device skips the server (UI-06C).
//! - No usable key opens "Client-side dictation" centred over
//!   the workspace (UI-06, [`key_dialog`]).
//!
//! # Microphone API, for the floating button (hold-to-talk)
//!
//! | Call | When | Effect |
//! | --- | --- | --- |
//! | [`Desktop::start_dictation`] | press | Record into the bar. Over a failed recording, dismiss it instead. |
//! | [`Desktop::release_dictation_insert`] | release | Stop; once the final transcript arrives, type it. |
//! | [`Desktop::release_dictation_enter`] | slide up, release | The same, then Enter. |
//! | [`Desktop::cancel_dictation`] | slide away, moved button | Discard; nothing is typed. |
//!
//! - Release twice (the microphone drained, the provider still finishing):
//!   send the transcript as it stands.
//! - An empty final transcript closes the bar without sending.
//! - Each call counts as microphone activity: the key dialog waits until
//!   none for [`KEY_OFFER_IDLE`], so a double-tap and hold can still move it.
//!   A move must call `cancel_dictation`, which also drops the dialog.
use super::*;
use async_channel::{Receiver, Sender, TryRecvError};
use graffitty_client_core::client::Client;
use graffitty_scene_core::mic_gesture::{self, Press};
use graffitty_dictation_audio::{
    RATE,
    live::{LiveEncoder, MAX_INPUT_SAMPLES},
};
// Android records through AAudio; the other platforms through cpal.
#[cfg(target_os = "android")]
use graffitty_dictation_audio::android::Session;
#[cfg(not(target_os = "android"))]
use graffitty_dictation_audio::device::Session;
use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

mod edit;
mod key_dialog;
mod key_window;
pub(crate) use key_dialog::ClientDictation;
mod preview;

use crate::address_field::{Field, History};

const RECORD: u8 = 0;
const STOP: u8 = 1;
const CANCEL: u8 = 2;
const LIMIT: u8 = 3;
const LIMIT_MESSAGE: &str = "Recording stopped at 10 minutes. Review the transcript.";
const WAIT_MESSAGE: &str = "No new transcript for 15 seconds. Check the preview before sending.";

const RECONNECTING: &str = "Connection lost. Still recording; the transcript resumes after reconnecting.";

/// A delivery's or cancellation's reply deadline.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// The longest a recording waits without any reply, across slow links and
/// reconnects. The server keeps a silent job longer than this.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// Uploads in flight at once: five seconds of 100 ms batches. Later audio
/// waits on the device.
const MAX_APPENDS: usize = 51;
const POLL_EVERY: Duration = Duration::from_millis(100);
const TICK: Duration = Duration::from_millis(20);
const FINISH_TIMEOUT: Duration = Duration::from_secs(60);
/// FloatingButtons.DOUBLE_TAP_MS plus 50 ms: the key dialog waits this long
/// after the last microphone call, so it never takes a double-tap's second tap.
pub const KEY_OFFER_IDLE: Duration = Duration::from_millis(450);

/// Dictation's texts, translated by the shared catalog.
const KEY_STATUS: &str = "Dictation needs an API key.";
const MOVE_HINT: &str = "To move the floating button, double-tap, hold, then drag.";
const CLOSED: &str = "The destination pane is closed. Your draft is still here.";
const RECONNECTED: &str = "The connection reconnected. Confirm a destination pane before sending; your draft is still here.";
const SERVER_CHANGED: &str = "The server changed. Confirm a destination pane before sending; your draft is still here.";
const WORKSPACE_CHANGED: &str = "The workspace changed. Confirm a destination pane before sending; your draft is still here.";
const TAB_CHANGED: &str = "The chromium tab changed. Select the original tab before sending.";
const NOT_CONFIRMED: &str = "Delivery was not confirmed. Check the pane before sending again; your draft is preserved.";
const DISCONNECTED: &str = "The dictation server is disconnected.";
/// DictationCapture.start: Android asked for the microphone just now.
#[cfg(target_os = "android")]
const NO_MICROPHONE: &str = "Microphone permission is required. In Android Settings → Apps → Graffitty → Permissions → Microphone, allow access, then tap the microphone again.";

/// No provider key is usable: none on the server, server dictation off, or
/// an unreadable device key (DictationTranscriber's `key_needed`).
#[derive(Debug)]
struct KeyNeeded(String);

impl std::fmt::Display for KeyNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for KeyNeeded {}

/// What the recording thread hands the UI thread.
enum Captured {
    /// No device key: the server transcribes. Begin its live job.
    Server,
    /// Opus packets in capture order.
    Audio(Vec<u8>),
    /// Stop drained the microphone and flushed the codec.
    Drained,
    /// The device provider's transcript while speech is still arriving.
    Interim(String),
    /// The device provider's transcript.
    Transcript(String),
    Failed(anyhow::Error),
}

struct Capture {
    state: Arc<AtomicU8>,
    events: Receiver<Captured>,
    /// The session that owns the pane (a Chromium pane's terminal).
    owner: u64,
    live: Option<Live>,
    /// True once the microphone has finished draining (both server and
    /// device-provider dictation, so the draft becomes editable while the
    /// provider is still finalizing the transcript).
    drained: bool,
    /// The device provider's latest partial transcript, until shown.
    interim: Option<String>,
}

/// The recording's connection to the server that owns its job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Link {
    Up,
    /// Lost or still restoring: the recording waits for it.
    Down,
    /// Another server, or the same one restarted: the job is gone.
    Replaced,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.state.store(CANCEL, Ordering::Release);
    }
}

impl Capture {
    /// The transcript once there is one.
    fn tick(&mut self, wire: &mut impl Wire, now: Instant, link: Link) -> Result<Option<String>> {
        if link == Link::Replaced && self.live.take().is_some() {
            anyhow::bail!(DISCONNECTED);
        }
        loop {
            match self.events.try_recv() {
                Ok(Captured::Server) if link == Link::Replaced => anyhow::bail!(DISCONNECTED),
                Ok(Captured::Server) => self.live = Some(Live::new(self.owner, now)),
                Ok(Captured::Audio(data)) => self.live_mut()?.audio(data),
                Ok(Captured::Drained) => {
                    self.drained = true;
                    if let Some(live) = self.live.as_mut() {
                        live.drained = true;
                    }
                }
                Ok(Captured::Interim(text)) => self.interim = Some(text),
                Ok(Captured::Transcript(text)) => return Ok(Some(text)),
                Ok(Captured::Failed(error)) => return Err(error),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => {
                    // A drained server recording ends its thread; nothing else does.
                    anyhow::ensure!(
                        self.live.as_ref().is_some_and(|live| live.drained),
                        "Recording stopped."
                    );
                    break;
                }
            }
        }
        match &mut self.live {
            Some(live) => live.step(wire, now, link == Link::Up),
            None => Ok(None),
        }
    }

    fn live_mut(&mut self) -> Result<&mut Live> {
        self.live
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Could not start live transcription."))
    }

    /// The microphone is done; only the final transcript is pending.
    fn drained(&self) -> bool {
        self.drained || self.live.as_ref().is_some_and(|live| live.drained)
    }
}

/// Why delivery to the recorded destination was blocked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TargetProblem {
    /// Server link is currently down.
    Disconnected,
    /// Switched to a different server descriptor or remote URL.
    ServerChanged,
    /// Connection dropped/reconnected or server epoch changed.
    Reconnected,
    /// Active workspace/session changed.
    WorkspaceChanged,
    /// Original destination pane no longer exists in this workspace.
    PaneClosed,
    /// Target Chromium pane switched away from its original tab.
    TabChanged,
}

impl TargetProblem {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Disconnected => DISCONNECTED,
            Self::ServerChanged => SERVER_CHANGED,
            Self::Reconnected => RECONNECTED,
            Self::WorkspaceChanged => WORKSPACE_CHANGED,
            Self::PaneClosed => CLOSED,
            Self::TabChanged => TAB_CHANGED,
        }
    }

    /// Whether the user can pick and explicitly confirm a live pane on the current server.
    pub(super) fn can_retarget(self) -> bool {
        !matches!(self, Self::Disconnected)
    }
}

/// A live destination pane candidate chosen for explicit confirmation before retargeting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RetargetChoice {
    pub workspace: String,
    pub pane: u64,
    pub page: Option<String>,
    pub label: String,
}

#[derive(Default)]
pub struct Dictation {
    capture: Option<Capture>,
    last_words: Option<Instant>,
    preview_waiting: bool,
    limit_shown: bool,
    /// Ended server jobs still owed a `dictation.cancel`.
    closing: Vec<Live>,
    /// Whether the 20 ms driver task is running.
    ticking: bool,
    /// The bar's transcript: live while recording, then the draft to send,
    /// which the user can edit once the microphone has drained (DictationBar's
    /// TextEdit, [`edit`]).
    pub draft: Field,
    /// The transcript has focus and takes the keyboard (Dictation.owns_keyboard).
    pub(crate) focused: bool,
    history: History,
    /// The transcript's in-app editing menu, at this window point.
    menu: Option<Point<Pixels>>,
    /// One outstanding delivery RPC, with its reply deadline.
    delivery: Option<(u64, Instant)>,
    /// Only the window that kept focus may return to the destination on acknowledgement.
    focus_after_delivery: bool,
    target: Option<(String, u64, Option<String>)>,
    /// Monotonic connection generation, incremented on `lose_connection`.
    pub(super) connection_epoch: u64,
    /// Last `Desktop::connection_generation` observed by dictation.
    connection_generation: u64,
    /// Server-reported epoch string when available (`Event::Topology`).
    pub(super) server_epoch: Option<String>,
    /// Connection & server epoch captured when dictation started (`Dictation.server_epoch`).
    target_epoch: Option<(u64, Option<String>)>,
    /// Server descriptor & remote URL captured when dictation started.
    target_server: Option<(std::path::PathBuf, Option<String>)>,
    /// A pointer owns the microphone until release or cancellation.
    mic_held: bool,
    /// A release asked to send the final transcript; true adds Enter.
    submit: Option<bool>,
    /// A keyboard stop owns subsequent physical Enter presses until the text lands.
    keyboard_stop: bool,
    deferred_enter: bool,
    /// Remaining Chromium input events, sent only after acknowledgement.
    steps: VecDeque<Value>,
    /// The bar's status line: why recording or delivery failed.
    status: String,
    /// Why the last delivery attempt could not target the recorded pane.
    target_problem: Option<TargetProblem>,
    /// True after the user copied the draft; cleared on edit, discard, or new recording.
    draft_copied: bool,
    /// Whether the destination pane picker is expanded in the dictation bar.
    retarget_picker_open: bool,
    /// Candidate destination awaiting explicit confirmation; never applied or sent automatically.
    pending_retarget: Option<RetargetChoice>,
    /// Confirmed destination label shown after explicit retarget (until edited/sent/discarded).
    confirmed_target_label: Option<String>,
    /// When a missing key was found. The dialog opens once the
    /// microphone has idled for `KEY_OFFER_IDLE`.
    key_offer: Option<Instant>,
    /// The last microphone API call.
    touched: Option<Instant>,
    preview: preview::Preview,
    /// "Client-side dictation", open over the workspace; it takes the keyboard.
    key_form: Option<crate::servers::key_form::KeyForm>,
    /// Its own window failed to open: it stays over the workspace.
    key_embedded: bool,
}

impl Dictation {
    pub(crate) fn set_target(&mut self, workspace: &str, pane: u64, page: Option<String>) {
        self.target = Some((workspace.to_owned(), pane, page));
        self.target_epoch = Some((self.connection_epoch, self.server_epoch.clone()));
    }
    /// Record the server's reported epoch (`Event::Topology`), so deliveries
    /// from before a server restart are rejected cleanly. An empty epoch clears
    /// any previous server's epoch so stale values never outlive a switch.
    pub(crate) fn set_server_epoch(&mut self, epoch: &str) {
        let next = (!epoch.is_empty()).then(|| epoch.to_owned());
        if self.server_epoch != next {
            self.server_epoch = next;
            self.retarget_picker_open = false;
            self.pending_retarget = None;
        }
    }
    /// Track whether a microphone button is currently held
    /// (`Dictation._offer_key_settings`: defers the missing-key dialog mid-hold).
    pub(crate) fn set_mic_held(&mut self, held: bool) {
        self.mic_held = held;
        if held {
            self.touched = Some(Instant::now());
        }
    }
    fn connection_problem(
        &self,
        descriptor: &std::path::Path,
        remote_url: Option<&str>,
    ) -> Option<TargetProblem> {
        if let Some((ref target_desc, ref target_url)) = self.target_server
            && (target_desc != descriptor || target_url.as_deref() != remote_url)
        {
            return Some(TargetProblem::ServerChanged);
        }
        if let Some((conn_epoch, ref srv_epoch)) = self.target_epoch {
            // The same server run still has the same panes, so a reconnect to it
            // keeps the destination. Without an epoch only this connection counts.
            let same_run = self.server_epoch == *srv_epoch
                && (srv_epoch.is_some() || conn_epoch == self.connection_epoch);
            if !same_run {
                return Some(TargetProblem::Reconnected);
            }
        }
        None
    }

    fn epoch_matches(&self, descriptor: &std::path::Path, remote_url: Option<&str>) -> bool {
        self.connection_problem(descriptor, remote_url).is_none()
    }

    /// Distinguishes server switch, reconnect/epoch change, workspace switch,
    /// closed pane, and Chromium tab change so live panes are never misreported
    /// as closed and drafts are never auto-sent to another target.
    fn check_target(
        &self,
        server_lost: bool,
        descriptor: &std::path::Path,
        remote_url: Option<&str>,
        current_workspace: &str,
        pane_exists: bool,
        current_page: Option<&str>,
    ) -> std::result::Result<(), TargetProblem> {
        let Some((workspace, _, page)) = &self.target else {
            return Ok(());
        };
        if server_lost {
            return Err(TargetProblem::Disconnected);
        }
        if let Some(problem) = self.connection_problem(descriptor, remote_url) {
            return Err(problem);
        }
        if workspace != current_workspace {
            return Err(TargetProblem::WorkspaceChanged);
        }
        if !pane_exists {
            return Err(TargetProblem::PaneClosed);
        }
        if let Some(expected_page) = page.as_deref()
            && current_page != Some(expected_page)
        {
            return Err(TargetProblem::TabChanged);
        }
        Ok(())
    }

    /// Stage a candidate pane for explicit user confirmation. Does not change
    /// the delivery target or send anything.
    pub(super) fn select_retarget_candidate(&mut self, choice: RetargetChoice) {
        self.pending_retarget = Some(choice);
        self.retarget_picker_open = false;
    }

    pub(super) fn cancel_retarget(&mut self) {
        self.pending_retarget = None;
        self.retarget_picker_open = false;
    }

    /// Explicitly commit the staged destination candidate without sending the draft.
    pub(super) fn confirm_retarget(
        &mut self,
        server_lost: bool,
        descriptor: &std::path::Path,
        remote_url: Option<&str>,
        current_workspace: &str,
        pane_exists: bool,
        current_page: Option<&str>,
    ) -> std::result::Result<RetargetChoice, TargetProblem> {
        if server_lost {
            self.pending_retarget = None;
            self.retarget_picker_open = false;
            self.target_problem = Some(TargetProblem::Disconnected);
            return Err(TargetProblem::Disconnected);
        }
        let Some(choice) = self.pending_retarget.clone() else {
            return Err(self.target_problem.unwrap_or(TargetProblem::PaneClosed));
        };
        if choice.workspace != current_workspace {
            self.pending_retarget = None;
            self.target_problem = Some(TargetProblem::WorkspaceChanged);
            return Err(TargetProblem::WorkspaceChanged);
        }
        if !pane_exists {
            self.pending_retarget = None;
            self.target_problem = Some(TargetProblem::PaneClosed);
            return Err(TargetProblem::PaneClosed);
        }
        if let Some(expected_page) = choice.page.as_deref()
            && current_page != Some(expected_page)
        {
            self.pending_retarget = None;
            self.target_problem = Some(TargetProblem::TabChanged);
            return Err(TargetProblem::TabChanged);
        }
        self.set_target(&choice.workspace, choice.pane, choice.page.clone());
        self.target_server = Some((descriptor.to_path_buf(), remote_url.map(str::to_owned)));
        self.target_problem = None;
        self.pending_retarget = None;
        self.retarget_picker_open = false;
        self.status.clear();
        self.confirmed_target_label = Some(choice.label.clone());
        Ok(choice)
    }

    /// Re-evaluate a preserved draft's target after reconnect or topology
    /// updates so `Disconnected` promotes to `Reconnected` (enabling
    /// retargeting), stale confirmed/staged targets do not outlive a
    /// closed pane or workspace switch, and returning to the original
    /// workspace or Chromium tab clears resolved target errors. Returns the
    /// raw status message key when `status` should be updated (never
    /// overwriting an active `NOT_CONFIRMED` warning).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reconcile_target(
        &mut self,
        server_lost: bool,
        descriptor: &std::path::Path,
        remote_url: Option<&str>,
        current_workspace: &str,
        pane_exists: bool,
        current_page: Option<&str>,
        keep_unconfirmed_status: bool,
    ) -> Option<&'static str> {
        if self.recording()
            || self.delivering()
            || self.draft.text.is_empty()
            || self.target.is_none()
        {
            return None;
        }
        if self
            .pending_retarget
            .as_ref()
            .is_some_and(|choice| server_lost || choice.workspace != current_workspace)
        {
            self.pending_retarget = None;
            self.retarget_picker_open = false;
        }
        let Err(problem) = self.check_target(
            server_lost,
            descriptor,
            remote_url,
            current_workspace,
            pane_exists,
            current_page,
        ) else {
            if self.target_problem.take().is_some() {
                self.pending_retarget = None;
                self.retarget_picker_open = false;
                if !keep_unconfirmed_status {
                    self.status.clear();
                }
            }
            return None;
        };
        let had_problem = self.target_problem;
        let had_confirmed = self.confirmed_target_label.take().is_some();
        if had_problem.is_none() && !had_confirmed {
            return None;
        }
        self.target_problem = Some(problem);
        if !problem.can_retarget() {
            self.retarget_picker_open = false;
            self.pending_retarget = None;
        }
        if had_problem == Some(problem) && !had_confirmed {
            return None;
        }
        if keep_unconfirmed_status {
            return None;
        }
        let message = problem.message();
        self.status = message.to_owned();
        Some(message)
    }

    /// Whether the dictation bar should show draft recovery controls.
    pub(super) fn recovery_shown(&self) -> bool {
        !self.draft.text.is_empty()
            && self.editable()
            && (self.target_problem.is_some()
                || !self.status.is_empty()
                || self.confirmed_target_label.is_some()
                || self.draft_copied)
    }
    fn clear_keyboard_stop(&mut self) {
        self.keyboard_stop = false;
        self.deferred_enter = false;
    }

    /// Delivery failed before confirmation: keep the draft, release keyboard
    /// Enter ownership, and record the localized error status.
    fn record_delivery_error(&mut self, status: String) {
        self.clear_keyboard_stop();
        self.status = status;
    }

    fn preview_wait(&mut self, now: Instant, changed: bool, listening: bool) -> bool {
        if changed || !listening {
            self.last_words = listening.then_some(now);
        }
        let waiting = self.last_words.is_some_and(|last| now.duration_since(last) >= Duration::from_secs(15));
        std::mem::replace(&mut self.preview_waiting, waiting) != waiting
    }

    pub fn recording(&self) -> bool {
        self.capture.is_some()
    }
    /// Stop was asked and the microphone is still flushing
    /// (DictationCapture.draining): the button waits.
    pub fn draining(&self) -> bool {
        self.capture
            .as_ref()
            .is_some_and(|c| c.state.load(Ordering::Acquire) == STOP && !c.drained())
    }
    /// The microphone takes no press: draining, or sent text unanswered
    /// (Dictation._refresh's `disabled`).
    pub fn mic_disabled(&self) -> bool {
        self.draining() || self.delivering()
    }
    /// Sent text is still unanswered; it cannot be canceled.
    pub fn delivering(&self) -> bool {
        self.delivery.is_some()
    }
    /// Whether a send or drain-then-send is in flight and will close the bar asynchronously.
    pub(crate) fn closing_async(&self) -> bool {
        self.delivering() || self.submit.is_some()
    }
    /// Stops recording and keeps the draft (a lifecycle stop sends nothing).
    pub fn stop(&self) {
        if let Some(c) = &self.capture {
            let _ = c
                .state
                .compare_exchange(RECORD, STOP, Ordering::AcqRel, Ordering::Acquire);
        }
    }
    /// Stop on focus loss and keep the draft without sending it.
    pub fn pause(&mut self) {
        self.clear_keyboard_stop();
        self.focus_after_delivery = false;
        // Keep the outstanding ticket. If Chromium already got keyDown,
        // balance it with keyUp. Otherwise cancel both halves of Enter.
        if self.steps.front().is_some_and(|step| step["params"]["event"]["params"]["type"] == "keyDown") {
            self.steps.clear();
        }
        self.submit = None;
        self.mic_held = false;
        self.stop();
    }
    /// Drops the recording and draft; a started server job is still canceled.
    pub fn discard(&mut self) {
        self.clear_keyboard_stop();
        self.end_capture();
        self.draft = Field::default();
        self.focused = false;
        self.history = History::default();
        self.menu = None;
        self.delivery = None;
        self.steps.clear();
        self.target = None;
        self.target_epoch = None;
        self.target_server = None;
        self.mic_held = false;
        self.submit = None;
        self.status.clear();
        self.target_problem = None;
        self.draft_copied = false;
        self.retarget_picker_open = false;
        self.pending_retarget = None;
        self.confirmed_target_label = None;
        self.last_words = None;
        self.preview_waiting = false;
        self.limit_shown = false;
        self.key_offer = None;
        self.preview.reset();
    }
    /// The lost connection took its tickets along: forget its ended server jobs
    /// and advance the connection epoch so pre-reconnect deliveries are rejected.
    /// Recordings keep going: a device provider does not use the server, and a
    /// server job resumes after the reconnect ([`Self::resume_target`]).
    /// Returns the raw status message key when an active delivery or unsent
    /// draft was interrupted.
    pub(crate) fn lose_connection(&mut self) -> Option<&'static str> {
        self.clear_keyboard_stop();
        self.connection_epoch = self.connection_epoch.wrapping_add(1);
        self.server_epoch = None;
        self.closing.clear();
        let was_delivering = self.delivery.take().is_some();
        self.steps.clear();
        self.retarget_picker_open = false;
        self.pending_retarget = None;
        self.confirmed_target_label = None;
        if let Some(live) = self.capture.as_mut().and_then(|c| c.live.as_mut()) {
            live.suspend();
        }
        let message = if was_delivering {
            Some(NOT_CONFIRMED)
        } else if !self.draft.text.is_empty() && self.target.is_some() && !self.recording() {
            Some(DISCONNECTED)
        } else {
            None
        };
        if let Some(message) = message {
            self.target_problem = Some(TargetProblem::Disconnected);
            self.status = message.to_owned();
        }
        message
    }

    /// The link a server recording can use now. Its job survives a reconnect
    /// to the same running server only.
    fn resume_target(&self, unavailable: bool, descriptor: &std::path::Path, remote_url: Option<&str>) -> Link {
        match self.connection_problem(descriptor, remote_url) {
            Some(TargetProblem::ServerChanged) => Link::Replaced,
            _ if unavailable => Link::Down,
            None => Link::Up,
            Some(_) => Link::Replaced,
        }
    }

    /// Whether a server recording is waiting for its connection.
    fn reconnecting(&self) -> bool {
        self.capture.as_ref().and_then(|c| c.live.as_ref()).is_some_and(|live| live.suspended)
    }

    /// Invalidates dictation's connection state when `Desktop::connection_generation`
    /// advanced without a preceding `lose_dictation_connection` (for example,
    /// direct `adopt_connection` replacement).
    fn sync_connection_generation(&mut self, generation: u64) -> Option<&'static str> {
        if self.connection_generation == generation {
            return None;
        }
        self.connection_generation = generation;
        self.lose_connection()
    }
    fn end_capture(&mut self) {
        if let Some(live) = self.capture.take().and_then(|mut c| c.live.take()) {
            self.closing.push(live);
        }
    }
    pub(super) fn mic_press(&self) -> Press {
        if self.mic_held {
            return Press::Ignore;
        }
        mic_gesture::press(self.draining(), self.delivering(), self.shown())
    }

    /// Whether the bar is up.
    pub(crate) fn shown(&self) -> bool {
        self.recording() || self.delivering() || !self.draft.text.is_empty() || !self.status.is_empty()
    }
    /// Whether the driver still has work.
    fn busy(&self) -> bool {
        self.capture.is_some() || !self.closing.is_empty() || self.delivering() || self.key_offer.is_some()
    }

    /// The final transcript arrived: it becomes the draft. Some(enter) when
    /// a release asked to send it; an empty one closes the bar instead.
    fn finished(&mut self, text: String) -> Option<bool> {
        if !self.limit_shown || !text.trim().is_empty() {
            self.draft = Field::new(text);
        }
        let enter = self.submit.take()?;
        if self.draft.text.trim().is_empty() {
            self.discard();
            return None;
        }
        Some(enter)
    }

    /// Missing credentials open the same provider form on every platform.
    /// Non-credential failures release the held-mic latch so lifting the
    /// button later cannot auto-send or dismiss the interrupted state.
    fn failed(&mut self, error: &anyhow::Error, now: Instant) -> bool {
        self.clear_keyboard_stop();
        self.submit = None;
        let offer = error.downcast_ref::<KeyNeeded>().is_some();
        self.key_offer = offer.then_some(now);
        if !offer {
            self.mic_held = false;
        }
        offer
    }

    /// Wait for a pointer release so the dialog cannot steal a drag.
    fn open_key_form_if_due(&mut self, now: Instant) -> bool {
        let Some(found) = self.key_offer else { return false };
        if self.mic_held {
            self.touched = Some(now);
            return false;
        }
        let idle = self.touched.map_or(found, |touched| touched.max(found));
        if now.saturating_duration_since(idle) <= KEY_OFFER_IDLE {
            return false;
        }
        self.key_offer = None;
        self.status.clear();
        self.key_form.get_or_insert_with(|| crate::servers::key_form::KeyForm::new(true));
        true
    }

    /// Sends delivery requests one at a time.
    fn dispatch(&mut self, wire: &mut impl Wire, requests: Vec<Value>) -> Result<()> {
        self.focus_after_delivery = true;
        self.steps = requests.into();
        self.send_step(wire)
    }

    fn send_step(&mut self, wire: &mut impl Wire) -> Result<()> {
        let Some(request) = self.steps.pop_front() else { return Ok(()) };
        let ticket = wire.request(request, None)?;
        self.delivery = Some((ticket, Instant::now() + REPLY_TIMEOUT));
        Ok(())
    }

    /// True after the final acknowledgement. An unanswered request may already
    /// have typed text, so its remaining steps must never be sent automatically.
    fn advance(&mut self, wire: &mut impl Wire, same_tab: bool, now: Instant) -> Result<bool> {
        let Some((ticket, deadline)) = self.delivery else { return Ok(false) };
        let reply = wire.reply(ticket);
        if reply.is_none() && now < deadline { return Ok(false); }
        self.delivery = None;
        if reply.is_none() { wire.forget(ticket); }
        if !reply.is_some_and(|result| result.is_ok()) {
            self.steps.clear();
            anyhow::bail!(NOT_CONFIRMED);
        }
        if self.steps.is_empty() { return Ok(true); }
        if !same_tab {
            self.steps.clear();
            anyhow::bail!(TAB_CHANGED);
        }
        self.send_step(wire)?;
        Ok(false)
    }
}

/// Dictation targets and retarget candidates require a live connection whose
/// topology has arrived for a non-empty active workspace; pre-topology
/// `Desktop::metadata` can still belong to the previous connection.
fn dictation_link_unavailable(server_lost: bool, topology_ready: bool, workspace: &str) -> bool {
    server_lost || !topology_ready || workspace.is_empty()
}

/// Dictation.send's requests, in order: the text, then Enter when asked.
/// `chromium` is the owning session for a Chromium pane.
fn delivery_requests(id: u64, chromium: Option<&Value>, text: &str, enter: bool) -> Vec<Value> {
    let target = pane_id::address(id);
    let Some(owner) = chromium else {
        return vec![json!({"type":"rpc","session":id,"method":"pane.send","params":{"target":target,"text":text,"enter":enter}})];
    };
    let mut events = vec![json!({"method":"Input.insertText","params":{"text":text}})];
    if enter {
        let key = json!({"key":"Enter","code":"Enter","windowsVirtualKeyCode":13});
        for (kind, text) in [("keyDown", Some("\r")), ("keyUp", None)] {
            let mut params = key.clone();
            params["type"] = json!(kind);
            if let Some(text) = text {
                params["text"] = json!(text);
            }
            events.push(json!({"method":"Input.dispatchKeyEvent","params":params}));
        }
    }
    events
        .into_iter()
        .map(|event| json!({"type":"rpc","session":owner,"method":"chromium.input","params":{"chromium":target,"event":event}}))
        .collect()
}

impl Desktop {
    /// Take Enter and Escape even when the terminal kept keyboard focus.
    pub(super) fn recording_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) -> Result<bool> {
        use mic_gesture::RecordingKey::*;
        let m = k.modifiers;
        if m.shift || m.control || m.alt || m.platform || !matches!(k.key.as_str(), "enter" | "escape") {
            return Ok(false);
        }
        let command = mic_gesture::recording_key(
            self.dictation.recording() && self.dictation.submit.is_none(),
            self.dictation.keyboard_stop, self.dictation.delivering(), k.key == "escape",
        );
        if command == Pass { return Ok(false); }
        // Swallow the matching repeat and release even after the bar disappears.
        self.ime_held.insert(k.key.clone());
        cx.stop_propagation();
        match command {
            Insert => {
                self.touch.end_mic_press();
                self.dictation.keyboard_stop = true;
                if let Err(e) = self.release_dictation_insert(cx) {
                    self.dictation.clear_keyboard_stop();
                    return Err(e);
                }
            }
            Cancel => {
                self.touch.end_mic_press();
                self.cancel_dictation(cx);
            }
            DeferEnter => self.dictation.deferred_enter = true,
            Consume => self.dictation.deferred_enter = false,
            Pass => unreachable!(),
        }
        Ok(true)
    }

    /// Hands-free dictation uses two presses. Key-up leaves recording latched.
    pub(super) fn toggle_dictation(&mut self, cx: &mut Context<Self>) -> Result<()> {
        match self.dictation.mic_press() {
            Press::Record => self.start_dictation(cx),
            Press::Stop => self.release_dictation_insert(cx),
            Press::Ignore => Ok(()),
        }
    }

    /// Microphone press: record into the bar for the focused pane. Over a
    /// failed recording, the press dismisses it (Dictation._press/_release).
    pub fn start_dictation(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.dictation.touched = Some(Instant::now());
        let had_status = !self.dictation.status.is_empty();
        self.sync_dictation_connection();
        if !had_status && !self.dictation.status.is_empty() {
            cx.notify();
            return Ok(());
        }
        if self.dictation.recording() || self.dictation.delivering() || !self.dictation.draft.text.is_empty() {
            return Ok(());
        }
        if !self.dictation.status.is_empty() {
            self.dictation.discard();
            cx.notify();
            return Ok(());
        }
        self.prefix = false;
        let Some(id) = self.pane else { return Ok(()) };
        let browser = id >= pane_id::CHROMIUM_BASE;
        let meta = self.metadata.get(&id);
        let owner = if browser {
            meta.and_then(|m| m["owner"].as_u64())
                .ok_or_else(|| anyhow::anyhow!("Missing Chromium owner"))?
        } else {
            if meta.is_none() {
                return Ok(());
            }
            id
        };
        let page = if browser {
            Some(
                meta.and_then(|m| m["state"]["primaryTargetId"].as_str())
                    .ok_or_else(|| anyhow::anyhow!("Missing Chromium target"))?
                    .to_owned(),
            )
        } else {
            None
        };
        // Dictation.start, then DictationCapture.start: refuse at once.
        let refused = if self.dictation_link_unavailable() {
            Some(DISCONNECTED)
        } else {
            #[cfg(target_os = "android")]
            let refused = (!gpui_mobile::android::graffitty::request_microphone()).then_some(NO_MICROPHONE);
            #[cfg(not(target_os = "android"))]
            let refused = None;
            refused
        };
        if let Some(reason) = refused {
            self.dictation.discard();
            self.dictation.set_target(&self.workspace, id, page);
            self.dictation.target_server =
                Some((self.connection.descriptor.clone(), self.remote_url.clone()));
            self.dictation.status = self.label(reason);
            cx.notify();
            return Ok(());
        }
        let state = Arc::new(AtomicU8::new(RECORD));
        let worker = state.clone();
        let (send, events) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("GPUI dictation".into())
            .spawn(move || record(&send, &worker, crate::client_dictation::credential))?;
        self.dictation.discard();
        self.dictation.set_target(&self.workspace, id, page);
        self.dictation.target_server =
            Some((self.connection.descriptor.clone(), self.remote_url.clone()));
        self.dictation.capture = Some(Capture {
            state,
            events,
            owner,
            live: None,
            drained: false,
            interim: None,
        });
        self.drive_dictation(cx);
        cx.notify();
        Ok(())
    }

    /// Microphone release: stop, then type the final transcript.
    pub fn release_dictation_insert(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.finish_dictation(false, cx)
    }

    /// Microphone slide-up release: stop, type the final transcript, then Enter.
    pub fn release_dictation_enter(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.finish_dictation(true, cx)
    }

    /// Microphone slide-away or move: discard; nothing is typed.
    pub fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        self.dictation.touched = Some(Instant::now());
        self.dictation.mic_held = false;
        if !self.dictation.delivering() {
            self.dictation.discard();
            cx.notify();
        }
    }

    /// Dictation._finish_and_send.
    fn finish_dictation(&mut self, enter: bool, cx: &mut Context<Self>) -> Result<()> {
        self.dictation.touched = Some(Instant::now());
        self.dictation.mic_held = false;
        // A missing-key response can arrive while the button is still held.
        // Keep the pending form on release, even with an empty transcript.
        if self.dictation.delivering() || self.dictation.key_offer.is_some() {
            return Ok(());
        }
        if let Some(capture) = &self.dictation.capture {
            if !capture.drained() {
                self.dictation.submit = Some(enter);
                self.dictation.stop();
                cx.notify();
                return Ok(());
            }
            // Capture already drained (second stop, or Enter/Stop after pause):
            // cancel pending provider processing and send the draft immediately.
            self.dictation.end_capture();
            self.dictation.submit = None;
            self.drive_dictation(cx);
        }
        if self.dictation.draft.text.trim().is_empty() {
            self.dictation.discard();
        } else {
            if let Err(error) = self.deliver(enter) {
                self.dictation.record_delivery_error(error.to_string());
                cx.notify();
                return Err(error);
            }
            self.drive_dictation(cx);
        }
        cx.notify();
        Ok(())
    }

    /// Starts the 20 ms driver when there is work and it is not running.
    fn drive_dictation(&mut self, cx: &mut Context<Self>) {
        if self.dictation.ticking || !self.dictation.busy() {
            return;
        }
        self.dictation.ticking = true;
        cx.spawn(async move |ui, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                match ui.update(cx, |ui, cx| ui.tick_dictation(cx)) {
                    Ok(true) => {}
                    _ => return,
                }
            }
        })
        .detach();
    }

    /// Whether a Chromium destination still shows the page it started on.
    fn dictation_tab_unchanged(&self) -> bool {
        match &self.dictation.target {
            Some((_, id, Some(page))) => {
                self.metadata.get(id).is_some_and(|m| m["state"]["primaryTargetId"].as_str() == Some(page))
            }
            _ => true,
        }
    }

    /// One driver step: forward audio, read replies, close ended jobs.
    /// False once nothing is left, which also stops the driver.
    fn tick_dictation(&mut self, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let prev_epoch = self.dictation.connection_epoch;
        self.sync_dictation_connection();
        if self.dictation.connection_epoch != prev_epoch {
            cx.notify();
        }
        let same_tab = self.dictation_tab_unchanged();
        // After a reconnect the server accepts the job's requests only once the
        // window is back in the recorded pane's workspace.
        let restoring = self.dictation.reconnecting()
            || !self.dictation.epoch_matches(&self.connection.descriptor, self.remote_url.as_deref());
        let unavailable = self.messages.server_lost()
            || (restoring && (self.dictation_link_unavailable()
                || self.dictation.target.as_ref().is_some_and(|(workspace, ..)| *workspace != self.workspace)));
        let was_reconnecting = self.dictation.reconnecting();
        let link = if self.dictation.capture.is_some() {
            self.dictation.resume_target(unavailable, &self.connection.descriptor, self.remote_url.as_deref())
        } else {
            Link::Down
        };
        let mut wire = Outbox {
            client: &mut self.connection.client,
            sent: false,
        };
        self.dictation
            .closing
            .retain_mut(|live| !live.close(&mut wire, now));
        let outcome = self
            .dictation
            .capture
            .as_mut()
            .and_then(|capture| capture.tick(&mut wire, now, link).transpose());
        let interim = self
            .dictation
            .capture
            .as_mut()
            .and_then(|capture| capture.interim.take().or_else(|| capture.live.as_mut().and_then(Live::take_text)));
        let delivered = self.dictation.advance(&mut wire, same_tab, now);
        if self.dictation.reconnecting() != was_reconnecting {
            cx.notify();
        }
        // Desktop::poll flushes the socket and collects replies.
        if wire.sent {
            let _ = self.wake_sender.try_send(());
        }
        let changed = interim.as_ref().is_some_and(|text| *text != self.dictation.draft.text);
        let listening = outcome.is_none() && self.dictation.capture.as_ref()
            .is_some_and(|c| !c.drained() && c.state.load(Ordering::Acquire) == RECORD);
        if self.dictation.preview_wait(now, changed, listening) {
            cx.notify();
        }
        if !self.dictation.limit_shown && self.dictation.capture.as_ref()
            .is_some_and(|c| c.state.load(Ordering::Acquire) == LIMIT)
        {
            self.dictation.limit_shown = true;
            self.dictation.submit = None;
            self.dictation.mic_held = false;
            self.touch.end_mic_press();
            self.dictation.status = self.label(LIMIT_MESSAGE);
            cx.notify();
        }
        if let Some(text) = interim {
            self.dictation.draft = Field::new(text);
            cx.notify();
        }
        if let Some(result) = outcome {
            self.dictation.end_capture();
            match result {
                Ok(text) => {
                    if let Some(enter) = self.dictation.finished(text)
                        && let Err(e) = self.deliver(enter)
                    {
                        self.dictation.record_delivery_error(e.to_string());
                    }
                }
                Err(e) => {
                    self.dictation.status = if self.dictation.failed(&e, now) {
                        if self.touch.enabled {
                            format!("{}\n{}", self.label(KEY_STATUS), self.label(MOVE_HINT))
                        } else {
                            self.label(KEY_STATUS)
                        }
                    } else {
                        self.touch.end_mic_press();
                        let raw = e.to_string();
                        if raw == DISCONNECTED && !self.dictation.draft.text.is_empty() {
                            let problem = if self.dictation_link_unavailable() {
                                TargetProblem::Disconnected
                            } else {
                                self.dictation
                                    .connection_problem(
                                        &self.connection.descriptor,
                                        self.remote_url.as_deref(),
                                    )
                                    .unwrap_or(TargetProblem::Reconnected)
                            };
                            self.dictation.target_problem = Some(problem);
                            self.dictation.confirmed_target_label = None;
                            if !problem.can_retarget() {
                                self.dictation.retarget_picker_open = false;
                                self.dictation.pending_retarget = None;
                            }
                            self.label(problem.message())
                        } else {
                            self.label(&raw)
                        }
                    };
                }
            }
            cx.notify();
        }
        let delivered = delivered.and_then(|finished| {
            if finished {
                self.confirm_dictation_delivery()?;
                cx.notify();
            }
            Ok(())
        });
        if let Err(e) = delivered {
            let raw = e.to_string();
            if raw == TAB_CHANGED {
                self.dictation.target_problem = Some(TargetProblem::TabChanged);
                self.dictation.confirmed_target_label = None;
            }
            let status = self.label(&raw);
            self.dictation.record_delivery_error(status);
            cx.notify();
        }
        if self.dictation.open_key_form_if_due(now) {
            cx.notify();
        }
        let busy = self.dictation.busy();
        self.dictation.ticking = busy;
        busy
    }

    /// After confirmation, close the bar and return focus to the destination.
    fn confirm_dictation_delivery(&mut self) -> Result<()> {
        let enter = self.dictation.deferred_enter
            && !self.dictation_link_unavailable()
            && self.dictation_tab_unchanged()
            && self.dictation.epoch_matches(&self.connection.descriptor, self.remote_url.as_deref());
        let destination = self.dictation.target.as_ref()
            .filter(|_| self.dictation.focus_after_delivery)
            .map(|(workspace, id, _)| (workspace.clone(), *id));
        self.dictation.discard();
        if let Some((workspace, id)) = destination
            && workspace == self.workspace
            && let Some(tab) = self.tab_of(&pane_id::address(id))
        {
            // Send a real terminal key only after the text RPC was acknowledged.
            if enter && self.pane == Some(id) && self.tab == Some(tab)
                && let Some(mirror) = self.mirrors.get(&id)
            {
                let mut bytes = Vec::new();
                for action in [input::KeyAction::Press, input::KeyAction::Release] {
                    bytes.extend(input::encode_action(&mirror.vt, "Enter", false, false, false, false, action)?);
                }
                if !bytes.is_empty() { self.send_pane_input(id, &bytes)?; }
            }
            // TerminalHost.focus_pane: its tab, then the pane.
            self.select(Some(tab))?;
            if self.pane != Some(id) {
                self.composition = Default::default();
            }
            self.pane = Some(id);
            self.request_pane_focus(id)?;
        }
        Ok(())
    }

    /// Dictation.send: the draft to the pane it was recorded for.
    fn deliver(&mut self, enter: bool) -> Result<()> {
        self.sync_dictation_connection();
        let Some((_, id, page)) = self.dictation.target.clone() else {
            return Ok(());
        };
        let link_unavailable = self.dictation_link_unavailable();
        let pane_exists = !link_unavailable && self.metadata.contains_key(&id);
        let current_page = (!link_unavailable)
            .then(|| {
                self.metadata
                    .get(&id)
                    .and_then(|m| m["state"]["primaryTargetId"].as_str())
            })
            .flatten();
        if let Err(problem) = self.dictation.check_target(
            link_unavailable,
            &self.connection.descriptor,
            self.remote_url.as_deref(),
            &self.workspace,
            pane_exists,
            current_page,
        ) {
            self.dictation.target_problem = Some(problem);
            self.dictation.confirmed_target_label = None;
            if !problem.can_retarget() {
                self.dictation.retarget_picker_open = false;
                self.dictation.pending_retarget = None;
            }
            anyhow::bail!("{}", self.label(problem.message()));
        }
        let d = &self.dictation;
        if d.delivering() || d.recording() || d.draft.text.trim().is_empty() {
            return Ok(());
        }
        let owner = match &page {
            Some(_) => {
                let Some(owner) = self
                    .metadata
                    .get(&id)
                    .and_then(|m| m.get("owner"))
                    .filter(|v| !v.is_null())
                    .cloned()
                else {
                    self.dictation.target_problem = Some(TargetProblem::PaneClosed);
                    self.dictation.confirmed_target_label = None;
                    anyhow::bail!("{}", self.label(CLOSED));
                };
                Some(owner)
            }
            None => None,
        };
        self.dictation.target_problem = None;
        self.dictation.retarget_picker_open = false;
        self.dictation.pending_retarget = None;
        self.dictation.status.clear();
        let requests = delivery_requests(id, owner.as_ref(), &self.dictation.draft.text, enter);
        let mut wire = Outbox {
            client: &mut self.connection.client,
            sent: false,
        };
        self.dictation.dispatch(&mut wire, requests)?;
        let _ = self.wake_sender.try_send(());
        Ok(())
    }

    /// Readable pane label matching `tab_menu::pane_label`: `{key} — {title}`.
    fn dictation_pane_label(&self, pane: u64, key: &str, ordinal: usize) -> String {
        let meta = self.metadata.get(&pane);
        let field = |name: &str| meta.and_then(|m| m[name].as_str()).unwrap_or_default();
        let own = if pane >= pane_id::CHROMIUM_BASE {
            field("title").to_owned()
        } else if meta.is_some_and(|m| m["title_is_fallback"] == true) {
            String::new()
        } else if !field("pinned_title").is_empty() {
            field("pinned_title").to_owned()
        } else if !field("builtin_title").is_empty() {
            self.label(field("builtin_title"))
        } else {
            field("automatic_title").to_owned()
        };
        if own.is_empty() {
            format!("{key} (.{ordinal})")
        } else {
            format!("{key} — {}", own.replace('\n', " "))
        }
    }

    /// Live panes in the active workspace available for explicit retargeting.
    pub(super) fn dictation_target_candidates(&self) -> Vec<RetargetChoice> {
        if self.dictation_link_unavailable() {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut push_pane = |pane: u64, key: &str, ordinal: usize| {
            if !seen.insert(pane) {
                return;
            }
            let Some(meta) = self.metadata.get(&pane) else {
                return;
            };
            let page = if pane >= pane_id::CHROMIUM_BASE {
                if meta["owner"].as_u64().is_none() {
                    return;
                }
                let Some(target) = meta["state"]["primaryTargetId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                else {
                    return;
                };
                Some(target.to_owned())
            } else {
                None
            };
            out.push(RetargetChoice {
                workspace: self.workspace.clone(),
                pane,
                page,
                label: self.dictation_pane_label(pane, key, ordinal),
            });
        };
        for &tab in self.visible_tabs().iter() {
            if let Some(layout) = self.state.layout.tabs.get(&tab) {
                for (index, key) in layout.numbered_keys().iter().enumerate() {
                    if let Some(pane) = pane_id::parse(key) {
                        push_pane(pane, key, index + 1);
                    }
                }
            }
        }
        let mut remaining: Vec<u64> = self.metadata.keys().copied().collect();
        remaining.sort_unstable();
        for (index, pane) in remaining.into_iter().enumerate() {
            let key = pane_id::address(pane);
            push_pane(pane, &key, index + 1);
        }
        if let Some((_, original_pane, _)) = self.dictation.target
            && let Some(pos) = out.iter().position(|c| c.pane == original_pane)
            && pos > 0
        {
            let original = out.remove(pos);
            out.insert(0, original);
        }
        out
    }

    pub(super) fn copy_dictation_draft(&mut self, cx: &mut Context<Self>) {
        if self.dictation.draft.text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(self.dictation.draft.text.clone()));
        self.dictation.draft_copied = true;
        cx.notify();
    }

    pub(super) fn toggle_dictation_retarget_picker(&mut self, cx: &mut Context<Self>) {
        self.sync_dictation_connection();
        if self.dictation_link_unavailable()
            || !self.dictation.target_problem.is_some_and(TargetProblem::can_retarget)
        {
            self.dictation.retarget_picker_open = false;
            cx.notify();
            return;
        }
        self.dictation.retarget_picker_open = !self.dictation.retarget_picker_open;
        cx.notify();
    }

    pub(super) fn select_dictation_retarget(&mut self, choice: RetargetChoice, cx: &mut Context<Self>) {
        self.sync_dictation_connection();
        if self.dictation_link_unavailable() {
            self.dictation.cancel_retarget();
            cx.notify();
            return;
        }
        self.dictation.select_retarget_candidate(choice);
        cx.notify();
    }

    pub(super) fn cancel_dictation_retarget(&mut self, cx: &mut Context<Self>) {
        self.dictation.cancel_retarget();
        cx.notify();
    }

    pub(super) fn confirm_dictation_retarget(&mut self, cx: &mut Context<Self>) {
        self.sync_dictation_connection();
        let Some(choice) = self.dictation.pending_retarget.clone() else {
            cx.notify();
            return;
        };
        let link_unavailable = self.dictation_link_unavailable();
        let pane_exists = !link_unavailable
            && self.metadata.get(&choice.pane).is_some_and(|meta| {
                choice.pane < pane_id::CHROMIUM_BASE || meta["owner"].as_u64().is_some()
            });
        let current_page = (!link_unavailable)
            .then(|| {
                self.metadata
                    .get(&choice.pane)
                    .and_then(|m| m["state"]["primaryTargetId"].as_str())
            })
            .flatten();
        if let Err(problem) = self.dictation.confirm_retarget(
            link_unavailable,
            &self.connection.descriptor,
            self.remote_url.as_deref(),
            &self.workspace,
            pane_exists,
            current_page,
        ) {
            self.dictation.status = self.label(problem.message());
        }
        cx.notify();
    }

    pub(super) fn send_dictation_draft(&mut self, cx: &mut Context<Self>) {
        let result = self.finish_dictation(false, cx);
        self.result(result, cx);
    }

    fn dictation_link_unavailable(&self) -> bool {
        dictation_link_unavailable(
            self.messages.server_lost(),
            self.workspace_topology_ready,
            &self.workspace,
        )
    }

    fn apply_dictation_connection_loss(&mut self, force: bool) {
        let unconfirmed = self.label(NOT_CONFIRMED);
        let had_unconfirmed = self.dictation.status == unconfirmed;
        let message = if force {
            self.dictation.connection_generation = self.connection_generation;
            self.dictation.lose_connection()
        } else {
            self.dictation.sync_connection_generation(self.connection_generation)
        };
        if let Some(message) = message {
            let status = if had_unconfirmed && message == DISCONNECTED {
                unconfirmed
            } else {
                self.label(message)
            };
            self.dictation.status = status;
        }
    }

    fn sync_dictation_connection(&mut self) {
        if self.dictation.connection_generation != self.connection_generation {
            self.apply_dictation_connection_loss(false);
        }
    }

    /// Handles a lost server connection for dictation: a recording waits for
    /// the reconnect, and an interrupted draft gets its localized notice.
    pub(crate) fn lose_dictation_connection(&mut self) {
        self.apply_dictation_connection_loss(true);
    }

    /// Re-evaluates a preserved dictation draft's destination after reconnect,
    /// topology, or pane metadata updates so `Disconnected` promotes to
    /// `Reconnected`, resolved Chromium tab changes clear, and stale confirmed
    /// destinations clear without auto-sending.
    pub(crate) fn reconcile_dictation_target(&mut self) {
        self.sync_dictation_connection();
        let Some((_, id, _)) = &self.dictation.target else {
            return;
        };
        let id = *id;
        let link_unavailable = self.dictation_link_unavailable();
        let pane_exists = !link_unavailable && self.metadata.contains_key(&id);
        let current_page = (!link_unavailable)
            .then(|| {
                self.metadata
                    .get(&id)
                    .and_then(|m| m["state"]["primaryTargetId"].as_str())
            })
            .flatten();
        let keep_unconfirmed = self.dictation.status == self.label(NOT_CONFIRMED);
        if let Some(message) = self.dictation.reconcile_target(
            link_unavailable,
            &self.connection.descriptor,
            self.remote_url.as_deref(),
            &self.workspace,
            pane_exists,
            current_page,
            keep_unconfirmed,
        ) {
            let status = self.label(message);
            self.dictation.status = status;
        }
    }
}

/// The request side of the window's connection; tests substitute a fake.
trait Wire {
    fn request(&mut self, request: Value, audio: Option<&[u8]>) -> Result<u64>;
    fn reply(&mut self, ticket: u64) -> Option<Result<Value>>;
    /// Drops the ticket so its late reply is discarded.
    fn forget(&mut self, ticket: u64);
}

struct Outbox<'a> {
    client: &'a mut Client,
    sent: bool,
}

impl Wire for Outbox<'_> {
    fn request(&mut self, request: Value, audio: Option<&[u8]>) -> Result<u64> {
        self.sent = true;
        match audio {
            Some(audio) => self.client.request_binary_async(request, audio),
            None => self.client.request_async(request),
        }
    }
    fn reply(&mut self, ticket: u64) -> Option<Result<Value>> {
        self.client.take_reply(ticket)
    }
    fn forget(&mut self, ticket: u64) {
        self.client.cancel_request(ticket);
    }
}

/// Encoded audio the server has not acknowledged, from byte `start`.
struct Batch {
    data: Vec<u8>,
    start: usize,
    /// The append in flight; `None` waits to be sent.
    ticket: Option<u64>,
}

/// One server-owned live job (`dictation.live.*`), driven without blocking.
/// Audio stays here until acknowledged, so a slow link only delays it and a
/// lost one resends it from the offset the server reports.
struct Live {
    owner: u64,
    begin: Option<(u64, Instant)>,
    job: Option<String>,
    /// In order; the ones in flight come first.
    batches: VecDeque<Batch>,
    offset: usize,
    drained: bool,
    /// The connection went away with every ticket; set until it is back.
    suspended: bool,
    /// After a reconnect: the next poll says where the upload resumes.
    resync: bool,
    /// The poll or finish request in flight.
    status: Option<u64>,
    finish_sent: Option<Instant>,
    last_poll: Instant,
    /// The last reply of any kind ([`STALL_TIMEOUT`]).
    heard: Instant,
    /// The latest transcript, interim until `done`; `None` once taken.
    text: Option<String>,
}

impl Live {
    fn new(owner: u64, now: Instant) -> Self {
        Self {
            owner,
            begin: None,
            job: None,
            batches: VecDeque::new(),
            offset: 0,
            drained: false,
            suspended: false,
            resync: false,
            status: None,
            finish_sent: None,
            last_poll: now,
            heard: now,
            text: None,
        }
    }

    fn audio(&mut self, data: Vec<u8>) {
        let start = self.offset;
        self.offset += data.len();
        self.batches.push_back(Batch { data, start, ticket: None });
    }

    /// The connection is gone. Its tickets mean nothing on the next one, so
    /// they are dropped without being forgotten there. A `begin` without a
    /// reply is sent again; the server drops the unused job by itself.
    fn suspend(&mut self) {
        self.suspended = true;
        self.begin = None;
        self.status = None;
        self.finish_sent = None;
        self.resync = self.job.is_some();
        for batch in &mut self.batches {
            batch.ticket = None;
        }
    }

    /// The transcript once the server reports `done`.
    fn step(&mut self, wire: &mut impl Wire, now: Instant, up: bool) -> Result<Option<String>> {
        anyhow::ensure!(now - self.heard < STALL_TIMEOUT, "Live transcription disconnected.");
        if !up {
            if !self.suspended {
                self.suspend();
            }
            return Ok(None);
        }
        self.suspended = false;
        match self.exchange(wire, now) {
            // The socket failed before the window noticed: wait for the redial.
            Err(error) if crate::messages::is_disconnect(&error) => {
                self.suspend();
                Ok(None)
            }
            result => result,
        }
    }

    fn exchange(&mut self, wire: &mut impl Wire, now: Instant) -> Result<Option<String>> {
        self.settle_begin(wire, now)?;
        let Some(job) = self.job.clone() else { return Ok(None) };
        self.reap_appends(wire, now)?;
        if let Some(ticket) = self.status
            && let Some(reply) = wire.reply(ticket)
        {
            self.status = None;
            self.heard = now;
            let reply = reply?;
            let status = &reply["result"];
            // DictationTranscriber: every poll and finish shows its text.
            if let Some(text) = status["text"].as_str() {
                self.text = Some(text.to_owned());
            }
            if let Some(error) = status["error"].as_str() {
                if status["needs_key"] == true {
                    return Err(KeyNeeded(error.to_owned()).into());
                }
                anyhow::bail!("{error}");
            }
            if status["done"] == true {
                return Ok(Some(status["text"].as_str().unwrap_or_default().to_owned()));
            }
            if self.resync {
                self.resume_from(status["received"].as_u64())?;
            }
        }
        if !self.resync {
            self.upload(wire, &job)?;
        }
        if self.status.is_none() {
            // Finish only after every append, the codec tail included, is acknowledged.
            if !self.resync && self.drained && self.batches.is_empty() && self.finish_sent.is_none() {
                let params = json!({"job":job,"offset":self.offset});
                self.status = Some(rpc(wire, self.owner, "dictation.live.finish", params)?);
                self.finish_sent = Some(now);
            } else if self.resync || now - self.last_poll >= POLL_EVERY {
                self.status = Some(rpc(wire, self.owner, "dictation.live.poll", json!({"job":job}))?);
                self.last_poll = now;
            }
        }
        anyhow::ensure!(
            !self.finish_sent.is_some_and(|at| now - at > FINISH_TIMEOUT),
            "Live transcription disconnected."
        );
        Ok(None)
    }

    /// Requests the job, then takes `begin`'s reply once it has arrived.
    fn settle_begin(&mut self, wire: &mut impl Wire, now: Instant) -> Result<()> {
        if self.job.is_some() {
            return Ok(());
        }
        let Some((ticket, _)) = self.begin else {
            let params = json!({"format":"opus","sample_rate":RATE});
            self.begin = Some((rpc(wire, self.owner, "dictation.live.begin", params)?, now));
            return Ok(());
        };
        let Some(reply) = wire.reply(ticket) else { return Ok(()) };
        self.begin = None;
        self.heard = now;
        let reply = reply.map_err(|error| match error.downcast_ref::<ServerError>() {
            // A server with dictation switched off has no key to offer either.
            Some(server) if server.code.as_deref() == Some("dictation_disabled") => {
                KeyNeeded(server.message.clone()).into()
            }
            _ => error,
        })?;
        let job = reply["result"]["job"]
            .as_str()
            .filter(|job| !job.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Could not start live transcription."))?;
        self.job = Some(job.to_owned());
        Ok(())
    }

    /// Takes the acknowledgements that have arrived. Appends are
    /// acknowledged in order.
    fn reap_appends(&mut self, wire: &mut impl Wire, now: Instant) -> Result<()> {
        while let Some(ticket) = self.batches.front().and_then(|batch| batch.ticket) {
            let Some(reply) = wire.reply(ticket) else { break };
            self.heard = now;
            reply?;
            self.batches.pop_front();
        }
        Ok(())
    }

    /// Drops what the server already has. It takes whole batches only.
    fn resume_from(&mut self, received: Option<u64>) -> Result<()> {
        let received = received.and_then(|at| usize::try_from(at).ok());
        while let Some(batch) = self.batches.front()
            && received.is_some_and(|at| batch.start + batch.data.len() <= at)
        {
            self.batches.pop_front();
        }
        let next = self.batches.front().map_or(self.offset, |batch| batch.start);
        anyhow::ensure!(received == Some(next), "Live transcription disconnected.");
        self.resync = false;
        Ok(())
    }

    /// Sends waiting audio in order, at most [`MAX_APPENDS`] at once.
    fn upload(&mut self, wire: &mut impl Wire, job: &str) -> Result<()> {
        for batch in self.batches.iter_mut().take(MAX_APPENDS).filter(|batch| batch.ticket.is_none()) {
            let header = json!({"type":"rpc","session":self.owner,"method":"dictation.live.append","params":{"job":job,"offset":batch.start}});
            batch.ticket = Some(wire.request(header, Some(&batch.data))?);
        }
        Ok(())
    }

    /// The transcript the server last reported, once.
    fn take_text(&mut self) -> Option<String> {
        self.text.take()
    }

    /// Cancels the job; true once nothing is owed. A pending `begin` gets its
    /// reply deadline, so a job it allocates late is still canceled.
    fn close(&mut self, wire: &mut impl Wire, now: Instant) -> bool {
        for ticket in self.batches.drain(..).filter_map(|batch| batch.ticket).chain(self.status.take()) {
            wire.forget(ticket);
        }
        if let Some((ticket, sent)) = self.begin {
            match wire.reply(ticket) {
                Some(reply) => {
                    let reply = reply.ok();
                    self.job = reply
                        .as_ref()
                        .and_then(|v| v["result"]["job"].as_str())
                        .map(str::to_owned);
                }
                None if now - sent < REPLY_TIMEOUT => return false,
                None => wire.forget(ticket),
            }
            self.begin = None;
        }
        if let Some(job) = self.job.take()
            && let Ok(ticket) = rpc(wire, self.owner, "dictation.cancel", json!({"job":job}))
        {
            wire.forget(ticket);
        }
        true
    }
}

fn rpc(wire: &mut impl Wire, owner: u64, method: &str, params: Value) -> Result<u64> {
    wire.request(
        json!({"type":"rpc","session":owner,"method":method,"params":params}),
        None,
    )
}

/// The recording thread. Every exit except a drained server stream reports.
fn record(
    events: &Sender<Captured>,
    state: &AtomicU8,
    credential: impl FnOnce() -> Result<Option<(&'static str, &'static str, String)>, &'static str>,
) {
    let result = (|| {
        // Keychain access can outlast the press or trigger a window blur.
        // Finish an unstarted capture without opening a mic or a provider.
        if state.load(Ordering::Acquire) != RECORD {
            return Ok(Some(String::new()));
        }
        let credentials = credential();
        if state.load(Ordering::Acquire) != RECORD {
            return Ok(Some(String::new()));
        }
        match credentials {
            Ok(Some((provider, model, key))) => return client(provider, model, &key, events, state).map(Some),
            Ok(None) => {}
            Err(message) => return Err(KeyNeeded(message.to_owned()).into()),
        }
        let _ = events.try_send(Captured::Server);
        let mut codec = LiveEncoder::new().map_err(anyhow::Error::msg)?;
        capture(events, state, |pcm, finish| {
            let data = codec.encode(pcm, finish).map_err(anyhow::Error::msg)?;
            if !data.is_empty() {
                events.try_send(Captured::Audio(data)).map_err(|_| anyhow::anyhow!(DISCONNECTED))?;
            }
            Ok(())
        })?;
        Ok(None)
    })();
    let last = match result {
        Ok(None) => return,
        Ok(Some(text)) => Captured::Transcript(text),
        Err(error) => Captured::Failed(error),
    };
    let _ = events.try_send(last);
}

/// A rejected device key reopens the provider form.
fn provider_error(message: String) -> anyhow::Error {
    if message == graffitty_dictation_audio::client_provider::BAD_KEY {
        KeyNeeded(message).into()
    } else {
        anyhow::Error::msg(message)
    }
}

/// Send each 100 ms microphone batch directly to the live provider.
/// Dropping the session cancels the socket worker, including during setup.
fn client(provider: &str, model: &str, key: &str, events: &Sender<Captured>, state: &AtomicU8) -> Result<String> {
    use graffitty_dictation_audio::realtime;
    let mut live = realtime::Session::new(provider, model, key, "").map_err(provider_error)?;
    let mut shown = String::new();
    let mut sent_audio = false;
    let mut preview = |session: &realtime::Session| -> Result<Option<String>> {
        let status = session.snapshot();
        if let Some(error) = status.error {
            return Err(provider_error(error));
        }
        if status.done {
            return Ok(Some(status.text));
        }
        if shown != status.text {
            shown = status.text;
            let _ = events.try_send(Captured::Interim(shown.clone()));
        }
        Ok(None)
    };
    capture(events, state, |pcm, _| {
        if !pcm.is_empty() {
            live.append(pcm).map_err(provider_error)?;
            sent_audio = true;
        }
        anyhow::ensure!(preview(&live)?.is_none(), "Live transcription disconnected.");
        Ok(())
    })?;
    if state.load(Ordering::Acquire) == CANCEL || !sent_audio {
        return Ok(String::new());
    }
    live.finish().map_err(provider_error)?;
    let stopped = Instant::now();
    while state.load(Ordering::Acquire) != CANCEL {
        if let Some(text) = preview(&live)? {
            return Ok(text);
        }
        anyhow::ensure!(stopped.elapsed() < FINISH_TIMEOUT, "Live transcription disconnected.");
        std::thread::sleep(TICK);
    }
    Ok(String::new())
}

/// Both routes drain the same microphone tail before finalizing.
fn capture(
    events: &Sender<Captured>,
    state: &AtomicU8,
    mut consume: impl FnMut(&[f32], bool) -> Result<()>,
) -> Result<()> {
    let mic = Session::start().map_err(anyhow::Error::msg)?;
    let mut pending = Vec::with_capacity(MAX_INPUT_SAMPLES);
    loop {
        match state.load(Ordering::Acquire) {
            CANCEL => return Ok(()),
            STOP => mic.stop(),
            _ => {}
        }
        let sample = mic.poll();
        if let Some(error) = sample.error {
            anyhow::bail!("{error}");
        }
        if sample.done && sample.drain.as_ref().is_some_and(|d|
            d.delivered >= graffitty_dictation_audio::MAX_RECORDING_SAMPLES as u64)
        {
            let _ = state.compare_exchange(RECORD, LIMIT, Ordering::AcqRel, Ordering::Acquire);
        }
        // Accumulate microphone polls into 100 ms PCM batches.
        let mut remaining = sample.samples.as_slice();
        loop {
            let take = remaining.len().min(MAX_INPUT_SAMPLES - pending.len());
            pending.extend(remaining[..take].iter().map(|v| f32::from(*v) / 32768.));
            remaining = &remaining[take..];
            let finish = sample.done && remaining.is_empty();
            if pending.len() == MAX_INPUT_SAMPLES || finish {
                if state.load(Ordering::Acquire) == CANCEL {
                    return Ok(());
                }
                consume(&pending, finish)?;
                pending.clear();
            }
            if remaining.is_empty() {
                break;
            }
        }
        if sample.done {
            let _ = events.try_send(Captured::Drained);
            return Ok(());
        }
        std::thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    // Named imports: the parent's glob would bring in `gpui::test`.
    use super::{
        Capture, Captured, Dictation, KEY_OFFER_IDLE, KeyNeeded, Link, Live, MAX_APPENDS, NOT_CONFIRMED, POLL_EVERY, RECORD,
        REPLY_TIMEOUT, STALL_TIMEOUT, TAB_CHANGED, Wire, delivery_requests,
    };
    use anyhow::Result;
    use graffitty_client_core::client::ServerError;
    use serde_json::{Value, json};
    use std::{
        collections::HashMap,
        sync::{Arc, atomic::AtomicU8},
        time::{Duration, Instant},
    };

    #[test]
    fn empty_final_at_recording_limit_keeps_the_preview() {
        let mut d = Dictation::default();
        d.limit_shown = true;
        d.draft.text = "보존".into();
        assert_eq!(d.finished(String::new()), None);
        assert_eq!(d.draft.text, "보존");
    }

    #[test]
    fn unchanged_preview_reports_waiting_without_stopping_or_sending() {
        let mut d = Dictation::default();
        let t = Instant::now();
        assert!(!d.preview_wait(t, true, true));
        assert!(!d.preview_wait(t + Duration::from_secs(14), false, true));
        assert!(d.preview_wait(t + Duration::from_secs(15), false, true));
        assert!(d.preview_waiting && d.submit.is_none());
        assert!(d.preview_wait(t + Duration::from_secs(16), true, true));
        assert!(!d.preview_waiting);
        assert!(!d.preview_wait(t + Duration::from_secs(61), false, false));
    }

    /// Records requests and queues replies supplied by the test.
    #[derive(Default)]
    pub(super) struct Fake {
        sent: Vec<(u64, Value, Option<Vec<u8>>)>,
        replies: HashMap<u64, Result<Value>>,
        forgotten: Vec<u64>,
    }

    impl Wire for Fake {
        fn request(&mut self, request: Value, audio: Option<&[u8]>) -> Result<u64> {
            let ticket = self.sent.len() as u64 + 1;
            self.sent.push((ticket, request, audio.map(<[u8]>::to_vec)));
            Ok(ticket)
        }
        fn reply(&mut self, ticket: u64) -> Option<Result<Value>> {
            self.replies.remove(&ticket)
        }
        fn forget(&mut self, ticket: u64) {
            self.forgotten.push(ticket);
        }
    }

    impl Fake {
        fn method(&self, ticket: u64) -> String {
            self.sent[ticket as usize - 1].1["method"]
                .as_str()
                .unwrap()
                .to_owned()
        }
        fn last(&self) -> &(u64, Value, Option<Vec<u8>>) {
            self.sent.last().unwrap()
        }
        pub(super) fn answer(&mut self, ticket: u64, result: Value) {
            self.replies.insert(ticket, Ok(json!({"result": result})));
        }
    }

    /// A job whose `begin` is on the wire.
    fn begin(wire: &mut Fake, owner: u64, now: Instant) -> Live {
        let mut live = Live::new(owner, now);
        assert!(live.step(wire, now, true).unwrap().is_none());
        live
    }

    #[test]
    fn queued_audio_uploads_after_begin_then_finishes_and_cancels() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 7, start);
        assert_eq!(wire.sent[0].1["session"], 7);
        assert_eq!(wire.method(1), "dictation.live.begin");
        live.audio(vec![1, 2, 3]);
        live.audio(vec![4, 5]);
        live.drained = true;
        assert_eq!(wire.sent.len(), 1, "audio waits for the job");
        assert!(live.step(&mut wire, start, true).unwrap().is_none());

        wire.answer(1, json!({"job":"j1"}));
        let now = start + Duration::from_millis(10);
        assert!(live.step(&mut wire, now, true).unwrap().is_none());
        let appends: Vec<_> = wire.sent[1..3]
            .iter()
            .map(|(_, v, audio)| (v["params"]["offset"].as_u64().unwrap(), audio.clone().unwrap()))
            .collect();
        assert_eq!(appends, [(0, vec![1, 2, 3]), (3, vec![4, 5])]);
        assert_eq!(wire.sent.len(), 3, "finish waits for every append");

        wire.answer(2, json!({}));
        wire.answer(3, json!({}));
        assert!(live.step(&mut wire, now, true).unwrap().is_none());
        let (finish, request, _) = wire.last().clone();
        assert_eq!(wire.method(finish), "dictation.live.finish");
        assert_eq!(request["params"], json!({"job":"j1","offset":5}));

        wire.answer(finish, json!({"done":false}));
        let later = now + POLL_EVERY;
        assert!(live.step(&mut wire, later, true).unwrap().is_none());
        let poll = wire.last().0;
        assert_eq!(wire.method(poll), "dictation.live.poll");
        wire.answer(poll, json!({"done":true,"text":"hello"}));
        assert_eq!(live.step(&mut wire, later, true).unwrap().as_deref(), Some("hello"));

        assert!(live.close(&mut wire, later));
        let (cancel, request, _) = wire.last().clone();
        assert_eq!(wire.method(cancel), "dictation.cancel");
        assert_eq!(request["params"]["job"], "j1");
        assert!(wire.forgotten.contains(&cancel));
    }

    #[test]
    fn server_errors_and_silence_end_the_recording() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        assert!(live.step(&mut wire, start + REPLY_TIMEOUT * 2, true).unwrap().is_none(), "a slow link only waits");
        let error = live.step(&mut wire, start + STALL_TIMEOUT, true).unwrap_err();
        assert!(error.to_string().contains("disconnected"));

        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.replies.insert(1, Err(anyhow::anyhow!("Dictation is disabled")));
        let error = live.step(&mut wire, start, true).unwrap_err();
        assert_eq!(error.to_string(), "Dictation is disabled");
        assert!(!Dictation::default().failed(&error, start), "plain text is not a credential error");

        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.answer(1, json!({"job":"j"}));
        live.step(&mut wire, start + POLL_EVERY, true).unwrap();
        let poll = wire.last().0;
        wire.answer(poll, json!({"error":"Provider failed"}));
        let error = live.step(&mut wire, start + POLL_EVERY, true).unwrap_err();
        assert_eq!(error.to_string(), "Provider failed");
    }

    /// (append offset, audio) of every append sent from request `from` on.
    fn appends(wire: &Fake, from: usize) -> Vec<(u64, Vec<u8>)> {
        wire.sent[from..]
            .iter()
            .filter(|(_, v, _)| v["method"] == "dictation.live.append")
            .map(|(_, v, audio)| (v["params"]["offset"].as_u64().unwrap(), audio.clone().unwrap()))
            .collect()
    }

    /// Past the in-flight limit, audio waits on the device and follows in
    /// order as acknowledgements free their slots.
    #[test]
    fn a_slow_link_delays_audio_without_losing_it() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.answer(1, json!({"job":"j"}));
        for n in 0..MAX_APPENDS + 2 {
            live.audio(vec![n as u8]);
        }
        live.drained = true;
        live.step(&mut wire, start, true).unwrap();
        assert_eq!(appends(&wire, 0).len(), MAX_APPENDS);
        // A later one answered alone frees nothing.
        wire.answer(3, json!({}));
        let later = start + REPLY_TIMEOUT * 3;
        live.step(&mut wire, later, true).unwrap();
        assert_eq!(appends(&wire, 0).len(), MAX_APPENDS);
        wire.answer(2, json!({}));
        live.step(&mut wire, later, true).unwrap();
        let sent = appends(&wire, 0);
        assert_eq!(sent.len(), MAX_APPENDS + 2);
        assert!(sent.iter().enumerate().all(|(n, (at, audio))| *at == n as u64 && audio[..] == [n as u8]));
        let requests: Vec<_> = wire.sent.iter().map(|(ticket, v, _)| (*ticket, v["method"].clone())).collect();
        for (ticket, method) in requests {
            if method == "dictation.live.append" || method == "dictation.live.poll" {
                wire.answer(ticket, json!({"done":false}));
            }
        }
        live.step(&mut wire, later, true).unwrap();
        assert_eq!(wire.method(wire.last().0), "dictation.live.finish");
        assert_eq!(wire.last().1["params"]["offset"], MAX_APPENDS + 2);

        // An answered failure still ends the recording.
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.answer(1, json!({"job":"j"}));
        live.audio(vec![0]);
        live.step(&mut wire, start, true).unwrap();
        wire.replies.insert(2, Err(anyhow::anyhow!("append refused")));
        assert_eq!(live.step(&mut wire, start, true).unwrap_err().to_string(), "append refused");
    }

    /// The link drops mid-sentence: recording continues, and the same job
    /// resumes at the byte the server reports, on a connection with new tickets.
    #[test]
    fn a_reconnect_resends_exactly_what_the_server_misses() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 7, start);
        wire.answer(1, json!({"job":"j"}));
        live.audio(vec![1, 1]);
        live.audio(vec![2, 2, 2]);
        live.step(&mut wire, start, true).unwrap();
        assert_eq!(appends(&wire, 0).len(), 2);

        // Down for 20 seconds. The server got the first batch; its reply was lost.
        live.suspend();
        live.audio(vec![3]);
        live.drained = true;
        let back = start + Duration::from_secs(20);
        assert!(live.step(&mut wire, back, false).unwrap().is_none());
        assert!(wire.forgotten.is_empty(), "old tickets never reach the new connection");

        let mut wire = Fake::default();
        live.step(&mut wire, back, true).unwrap();
        assert_eq!(wire.sent.len(), 1, "asks before sending audio");
        assert_eq!(wire.method(1), "dictation.live.poll");
        assert_eq!(wire.last().1["params"], json!({"job":"j"}));
        wire.answer(1, json!({"done":false,"text":"hello","received":2}));
        live.step(&mut wire, back, true).unwrap();
        assert_eq!(live.take_text().as_deref(), Some("hello"));
        assert_eq!(appends(&wire, 0), [(2, vec![2, 2, 2]), (5, vec![3])]);
        wire.answer(2, json!({}));
        wire.answer(3, json!({}));
        live.step(&mut wire, back, true).unwrap();
        assert_eq!(wire.method(wire.last().0), "dictation.live.finish");
        assert_eq!(wire.last().1["params"]["offset"], 6);

        // The finish reply is lost too: it is asked again.
        live.suspend();
        let mut wire = Fake::default();
        live.step(&mut wire, back, true).unwrap();
        wire.answer(1, json!({"done":false,"received":6}));
        live.step(&mut wire, back, true).unwrap();
        assert_eq!(wire.method(2), "dictation.live.finish");
        wire.answer(2, json!({"done":true,"text":"hello world"}));
        assert_eq!(live.step(&mut wire, back, true).unwrap().as_deref(), Some("hello world"));

        // Audio the device no longer has cannot be resent.
        let mut live = Live::new(7, start);
        live.job = Some("j".into());
        live.offset = 9;
        live.suspend();
        let mut wire = Fake::default();
        live.step(&mut wire, start, true).unwrap();
        wire.answer(1, json!({"done":false,"received":4}));
        assert!(live.step(&mut wire, start, true).is_err());
    }

    #[test]
    fn a_socket_error_waits_and_a_lost_begin_is_sent_again() {
        struct Broken;
        impl Wire for Broken {
            fn request(&mut self, _: Value, _: Option<&[u8]>) -> Result<u64> {
                Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into())
            }
            fn reply(&mut self, _: u64) -> Option<Result<Value>> { None }
            fn forget(&mut self, _: u64) {}
        }
        let start = Instant::now();
        let mut live = Live::new(1, start);
        live.audio(vec![1]);
        assert!(live.step(&mut Broken, start, true).unwrap().is_none());
        assert!(live.suspended);
        let mut wire = Fake::default();
        live.step(&mut wire, start, true).unwrap();
        live.suspend();
        let mut wire = Fake::default();
        live.step(&mut wire, start, true).unwrap();
        assert_eq!(wire.method(1), "dictation.live.begin");
        wire.answer(1, json!({"job":"j"}));
        live.step(&mut wire, start, true).unwrap();
        assert_eq!(appends(&wire, 0), [(0, vec![1])]);
        assert!(live.step(&mut wire, start + STALL_TIMEOUT, false).is_err(), "an outage has an end");
    }

    /// The same server run takes the recording and its destination back;
    /// a restarted or different one does not.
    #[test]
    fn only_the_same_server_run_resumes_a_recording() {
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let other = std::path::PathBuf::from("/tmp/server-b.json");
        let recording = || {
            let (send, events) = async_channel::unbounded();
            std::mem::forget(send);
            let mut wire = Fake::default();
            let mut d = Dictation::default();
            d.set_server_epoch("epoch-1");
            d.set_target("main", 1, None);
            d.target_server = Some((desc.clone(), None));
            d.capture = Some(Capture {
                state: Arc::new(AtomicU8::new(RECORD)), events, owner: 1,
                live: Some(begin(&mut wire, 1, Instant::now())), drained: false, interim: None,
            });
            d.mic_held = true;
            d.submit = Some(true);
            assert_eq!(d.lose_connection(), None, "a recording is not interrupted");
            assert!(d.recording() && d.reconnecting() && d.mic_held);
            assert_eq!(d.submit, Some(true), "a release during the outage still sends");
            assert_eq!(d.resume_target(true, &desc, None), Link::Down);
            d
        };
        let mut d = recording();
        d.set_server_epoch("epoch-1");
        assert_eq!(d.resume_target(false, &desc, None), Link::Up);
        assert_eq!(d.check_target(false, &desc, None, "main", true, None), Ok(()));
        let mut d = recording();
        d.set_server_epoch("epoch-2");
        assert_eq!(d.check_target(false, &desc, None, "main", true, None), Err(super::TargetProblem::Reconnected));
        assert_eq!(d.resume_target(false, &desc, None), Link::Replaced);
        assert_eq!(recording().resume_target(false, &desc, None), Link::Replaced, "an unnamed run");
        assert_eq!(recording().resume_target(false, &other, None), Link::Replaced);
    }

    #[test]
    fn closing_waits_for_begin_and_cancels_the_late_job() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        assert!(!live.close(&mut wire, start));
        wire.answer(1, json!({"job":"late"}));
        assert!(live.close(&mut wire, start));
        assert_eq!(wire.method(2), "dictation.cancel");
        assert_eq!(wire.sent[1].1["params"]["job"], "late");

        // A begin that never answers is forgotten, with nothing to cancel.
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        assert!(live.close(&mut wire, start + REPLY_TIMEOUT));
        assert_eq!(wire.forgotten, [1]);
        assert_eq!(wire.sent.len(), 1);
    }

    #[test]
    fn a_device_provider_shows_live_words_before_stop_without_server_requests() {
        let (send, events) = async_channel::unbounded();
        let mut capture = Capture {
            state: Arc::new(AtomicU8::new(RECORD)),
            events,
            owner: 9,
            live: None,
            drained: false,
            interim: None,
        };
        let mut wire = Fake::default();
        send.try_send(Captured::Interim("part 1".into())).unwrap();
        assert_eq!(capture.tick(&mut wire, Instant::now(), Link::Down).unwrap(), None);
        assert_eq!(capture.interim.take().as_deref(), Some("part 1"));
        assert!(!capture.drained(), "partial text must arrive before Stop");
        assert!(wire.sent.is_empty());
        send.try_send(Captured::Drained).unwrap();
        assert_eq!(capture.tick(&mut wire, Instant::now(), Link::Down).unwrap(), None);
        assert!(capture.drained(), "device-provider capture becomes editable on drain");
        send.try_send(Captured::Transcript("part 1 part 2".into())).unwrap();
        assert_eq!(capture.tick(&mut wire, Instant::now(), Link::Down).unwrap().as_deref(), Some("part 1 part 2"));
    }

    #[test]
    fn pending_server_capture_never_begins_on_a_replacement_connection() {
        let mut dictation = Dictation::default();
        dictation.set_target("main", 9, None);
        let (send, events) = async_channel::unbounded();
        dictation.capture = Some(Capture {
            state: Arc::new(AtomicU8::new(RECORD)), events, owner: 9,
            live: None, drained: false, interim: None,
        });
        dictation.lose_connection();
        send.try_send(Captured::Server).unwrap();
        let link = dictation.resume_target(false, std::path::Path::new("server"), None);
        let mut wire = Fake::default();
        let error = dictation.capture.as_mut().unwrap().tick(&mut wire, Instant::now(), link).unwrap_err();
        assert_eq!(error.to_string(), super::DISCONNECTED);
        assert!(wire.sent.is_empty());
    }

    #[test]
    fn stopping_during_key_lookup_finishes_without_opening_a_provider() {
        use super::{CANCEL, STOP, record};
        use std::sync::atomic::Ordering;
        for end in [STOP, CANCEL] {
            let state = AtomicU8::new(RECORD);
            let (send, events) = async_channel::unbounded();
            record(&send, &state, || {
                state.store(end, Ordering::Release);
                Err("credential prompt dismissed")
            });
            assert!(matches!(events.try_recv(), Ok(Captured::Transcript(text)) if text.is_empty()));
            assert!(events.is_empty());
            record(&send, &state, || panic!("stopped before credential lookup"));
            assert!(matches!(events.try_recv(), Ok(Captured::Transcript(text)) if text.is_empty()));
        }
    }

    #[test]
    fn capture_drives_its_job_from_thread_events() {
        let start = Instant::now();
        let (send, events) = async_channel::unbounded();
        let mut capture = Capture {
            state: Arc::new(AtomicU8::new(RECORD)),
            events,
            owner: 9,
            live: None,
            drained: false,
            interim: None,
        };
        let mut wire = Fake::default();
        send.try_send(Captured::Server).unwrap();
        send.try_send(Captured::Audio(vec![1])).unwrap();
        send.try_send(Captured::Drained).unwrap();
        drop(send);
        assert!(capture.tick(&mut wire, start, Link::Up).unwrap().is_none());
        assert_eq!(wire.method(1), "dictation.live.begin");
        assert!(capture.live.as_ref().unwrap().drained);
        drop(capture);

        // A thread that ends without draining has failed.
        let (send, events) = async_channel::unbounded::<Captured>();
        drop(send);
        let mut capture = Capture {
            state: Arc::new(AtomicU8::new(RECORD)),
            events,
            owner: 9,
            live: None,
            drained: false,
            interim: None,
        };
        assert!(capture.tick(&mut Fake::default(), start, Link::Up).is_err());
    }

    #[test]
    fn polls_show_the_interim_transcript_once_each() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.answer(1, json!({"job":"j"}));
        live.step(&mut wire, start + POLL_EVERY, true).unwrap();
        wire.answer(wire.last().0, json!({"done":false,"text":"hel"}));
        let later = start + POLL_EVERY * 2;
        assert!(live.step(&mut wire, later, true).unwrap().is_none());
        assert_eq!(live.take_text().as_deref(), Some("hel"));
        assert_eq!(live.take_text(), None, "taken once");
        wire.answer(wire.last().0, json!({"done":false,"text":"hello wor"}));
        live.step(&mut wire, later + POLL_EVERY, true).unwrap();
        assert_eq!(live.take_text().as_deref(), Some("hello wor"));
        // A failing poll still shows what was heard (DictationTranscriber.changed).
        wire.answer(wire.last().0, json!({"done":false,"text":"hello world","error":"Provider failed"}));
        assert!(live.step(&mut wire, later + POLL_EVERY * 2, true).is_err());
        assert_eq!(live.take_text().as_deref(), Some("hello world"));
    }

    #[test]
    fn missing_keys_are_told_apart_from_other_failures() {
        let start = Instant::now();
        // Server dictation switched off: begin is refused.
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        let disabled = ServerError { code: Some("dictation_disabled".into()), message: "Dictation is disabled".into() };
        wire.replies.insert(1, Err(disabled.into()));
        let error = live.step(&mut wire, start, true).unwrap_err();
        assert!(error.downcast_ref::<KeyNeeded>().is_some());
        assert_eq!(error.to_string(), "Dictation is disabled");
        let mut dictation = Dictation::default();
        assert!(dictation.failed(&error, start));
        assert!(dictation.open_key_form_if_due(start + KEY_OFFER_IDLE * 2));
        assert!(dictation.key_form_open());

        // Enabled without a key: the first poll says so.
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.answer(1, json!({"job":"j"}));
        live.step(&mut wire, start + POLL_EVERY, true).unwrap();
        wire.answer(wire.last().0, json!({"error":"No server API key","needs_key":true}));
        let error = live.step(&mut wire, start + POLL_EVERY, true).unwrap_err();
        assert!(error.downcast_ref::<KeyNeeded>().is_some());

        let mut dictation = Dictation::default();
        assert!(dictation.failed(&error, start));
        assert!(dictation.open_key_form_if_due(start + KEY_OFFER_IDLE * 2));
        assert!(dictation.key_form_open());

        // Other refusals stay plain errors.
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        let busy = ServerError { code: Some("busy".into()), message: "Dictation is busy".into() };
        wire.replies.insert(1, Err(busy.into()));
        assert!(live.step(&mut wire, start, true).unwrap_err().downcast_ref::<KeyNeeded>().is_none());
    }

    #[test]
    fn missing_key_opens_settings_once_after_a_shortcut_or_pointer_release() {
        let start = Instant::now();
        let missing: anyhow::Error = KeyNeeded("no key".into()).into();
        for held in [false, true] {
            let mut dictation = Dictation { submit: Some(false), mic_held: held, ..Default::default() };
            assert!(dictation.failed(&missing, start));
            assert_eq!(dictation.submit, None, "a failure sends nothing");
            assert!(!dictation.open_key_form_if_due(start + KEY_OFFER_IDLE));
            let release = start + KEY_OFFER_IDLE * 2;
            if held {
                assert!(!dictation.open_key_form_if_due(release));
                dictation.set_mic_held(false);
                assert!(!dictation.open_key_form_if_due(release + KEY_OFFER_IDLE));
            }
            assert!(dictation.open_key_form_if_due(release + KEY_OFFER_IDLE * 2));
            assert!(dictation.key_form_open() && dictation.owns_keyboard());
            assert!(!dictation.open_key_form_if_due(release + KEY_OFFER_IDLE * 3));
        }

        let mut dictation = Dictation::default();
        assert!(dictation.failed(&missing, start));
        dictation.discard();
        assert!(!dictation.open_key_form_if_due(start + KEY_OFFER_IDLE * 3));
        assert!(!dictation.failed(&anyhow::anyhow!("Provider failed"), start));
    }

    #[test]
    fn reconnect_or_epoch_change_invalidates_pending_delivery_target() {
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let other = std::path::PathBuf::from("/tmp/server-b.json");
        let mut dictation = Dictation::default();
        dictation.set_server_epoch("epoch-1");
        dictation.set_target("main", 1, None);
        dictation.target_server = Some((desc.clone(), None));
        assert!(dictation.epoch_matches(&desc, None));
        assert!(!dictation.epoch_matches(&other, None), "server switch invalidates target");
        assert!(!dictation.epoch_matches(&desc, Some("https://remote")), "remote switch invalidates target");

        // A server epoch change rejects pre-restart dictation.
        dictation.set_server_epoch("epoch-2");
        assert!(!dictation.epoch_matches(&desc, None));

        // A connection loss increments connection_epoch and rejects pre-reconnect dictation.
        let mut dictation = Dictation::default();
        dictation.set_target("main", 1, None);
        assert!(dictation.epoch_matches(&desc, None));
        dictation.lose_connection();
        assert!(!dictation.epoch_matches(&desc, None));
    }

    #[test]
    fn a_release_sends_the_final_transcript_and_empty_ones_close() {
        let mut dictation = Dictation::default();
        assert_eq!(dictation.finished("kept".into()), None, "no release: only a draft");
        assert_eq!(dictation.draft.text, "kept");

        let mut dictation = Dictation::default();
        dictation.submit = Some(true);
        assert_eq!(dictation.finished("ls -la".into()), Some(true));
        assert_eq!(dictation.draft.text, "ls -la");

        let mut dictation = Dictation::default();
        dictation.submit = Some(false);
        dictation.status = "old".into();
        assert_eq!(dictation.finished("  ".into()), None);
        assert!(!dictation.shown(), "silence closes the bar");
    }

    #[test]
    fn a_second_enter_waits_for_the_final_text_and_is_dropped_on_failure_or_silence() {
        let mut d = Dictation::default();
        for text in ["hello", "  "] {
            d.keyboard_stop = true;
            d.deferred_enter = true;
            d.submit = Some(false);
            assert_eq!(d.finished(text.to_owned()), (text == "hello").then_some(false));
            assert_eq!(d.deferred_enter, text == "hello");
            d.failed(&anyhow::anyhow!("lost"), Instant::now());
            assert!(!d.deferred_enter && !d.keyboard_stop);
        }
    }

    #[test]
    fn hands_free_recording_keeps_the_keyboard_and_respects_pointer_capture_and_drain() {
        use super::Press;
        let mut dictation = Dictation::default();
        assert_eq!(dictation.mic_press(), Press::Record);
        let (_send, events) = async_channel::unbounded();
        dictation.capture = Some(Capture {
            state: Arc::new(AtomicU8::new(RECORD)),
            events,
            owner: 9,
            live: None,
            drained: false,
            interim: None,
        });
        assert!(!dictation.owns_keyboard());
        assert_eq!(dictation.mic_press(), Press::Stop);
        dictation.set_mic_held(true);
        assert_eq!(dictation.mic_press(), Press::Ignore);
        dictation.set_mic_held(false);
        dictation.stop();
        assert_eq!(dictation.mic_press(), Press::Ignore);
        dictation.discard();
        dictation.delivery = Some((1, Instant::now()));
        assert_eq!(dictation.mic_press(), Press::Ignore);
    }

    #[test]
    fn a_pause_stops_recording_keeps_the_draft_and_waits_for_the_drain() {
        let (_send, events) = async_channel::unbounded();
        let mut dictation = Dictation {
            capture: Some(Capture {
                state: Arc::new(AtomicU8::new(RECORD)),
                events,
                owner: 9,
                live: None,
                drained: false,
                interim: None,
            }),
            submit: Some(true),
            keyboard_stop: true,
            deferred_enter: true,
            draft: super::Field::new("kept".into()),
            ..Dictation::default()
        };
        assert!(!dictation.mic_disabled());
        dictation.pause();
        assert_eq!(dictation.submit, None, "the pending send is dropped");
        assert!(!dictation.keyboard_stop && !dictation.deferred_enter);
        assert_eq!(dictation.draft.text, "kept");
        assert!(dictation.draining() && dictation.mic_disabled());
    }

    #[test]
    fn deliveries_type_the_text_then_enter() {
        let terminal = delivery_requests(5, None, "hi", true);
        assert_eq!(terminal.len(), 1);
        assert_eq!(terminal[0]["method"], "pane.send");
        assert_eq!(terminal[0]["session"], 5);
        assert_eq!(terminal[0]["params"]["text"], "hi");
        assert_eq!(terminal[0]["params"]["enter"], true);
        assert_eq!(delivery_requests(5, None, "hi", false)[0]["params"]["enter"], false);

        let owner = json!(3);
        assert_eq!(delivery_requests(9, Some(&owner), "hi", false).len(), 1);
        let page = delivery_requests(9, Some(&owner), "hi", true);
        let events: Vec<_> = page.iter().map(|r| r["params"]["event"].clone()).collect();
        assert!(page.iter().all(|r| r["method"] == "chromium.input" && r["session"] == 3));
        assert_eq!(events[0], json!({"method":"Input.insertText","params":{"text":"hi"}}));
        assert_eq!(events[1]["params"]["type"], "keyDown");
        assert_eq!(events[1]["params"]["text"], "\r");
        assert_eq!(events[2]["params"]["type"], "keyUp");
        assert!(events[2]["params"].get("text").is_none());
    }

    #[test]
    fn stalled_delivery_releases_the_draft_without_sending_more_input() {
        let owner = json!(3);
        for browser in [None, Some(&owner)] {
            let mut wire = Fake::default();
            let mut d = Dictation::default();
            d.draft = super::Field::new("keep this".into());
            d.dispatch(&mut wire, delivery_requests(9, browser, "keep this", true)).unwrap();
            let deadline = d.delivery.unwrap().1;
            assert!(d.busy());
            assert!(!d.advance(&mut wire, true, deadline - Duration::from_millis(1)).unwrap());
            assert_eq!(d.advance(&mut wire, true, deadline).unwrap_err().to_string(), NOT_CONFIRMED);
            assert_eq!(wire.forgotten, [1]);
            wire.answer(1, json!({}));
            assert!(!d.advance(&mut wire, true, deadline).unwrap());
            assert_eq!(wire.sent.len(), 1);
            assert!(!d.busy() && !d.delivering());
            assert_eq!(d.draft.text, "keep this");
        }
    }

    #[test]
    fn blur_cancels_an_unsent_enter_but_releases_a_pressed_key() {
        for pressed in [false, true] {
            let mut wire = Fake::default();
            let mut d = Dictation::default();
            d.dispatch(&mut wire, delivery_requests(9, Some(&json!(3)), "hi", true)).unwrap();
            if pressed {
                wire.answer(1, json!({}));
                assert!(!d.advance(&mut wire, true, Instant::now()).unwrap());
            }
            d.pause();
            assert!(!d.focus_after_delivery);
            assert!(d.delivering());
            wire.answer(if pressed { 2 } else { 1 }, json!({}));
            let done = d.advance(&mut wire, true, Instant::now()).unwrap();
            if pressed {
                assert!(!done);
                assert_eq!(wire.sent[2].1["params"]["event"]["params"]["type"], "keyUp");
                wire.answer(3, json!({}));
                assert!(d.advance(&mut wire, true, Instant::now()).unwrap());
            } else {
                assert!(done);
                assert_eq!(wire.sent.len(), 1);
            }
            assert!(!d.delivering());
        }
    }

    #[test]
    fn chromium_steps_go_one_at_a_time_and_stop_at_a_failure() {
        let owner = json!(3);
        let mut wire = Fake::default();
        let mut dictation = Dictation::default();
        dictation.dispatch(&mut wire, delivery_requests(9, Some(&owner), "hi", true)).unwrap();
        assert_eq!(wire.sent.len(), 1);
        assert!(dictation.delivering());
        dictation.advance(&mut wire, true, Instant::now()).unwrap();
        assert_eq!(wire.sent.len(), 1, "waits for the reply");
        wire.answer(1, json!({}));
        dictation.advance(&mut wire, true, Instant::now()).unwrap();
        wire.answer(2, json!({}));
        dictation.advance(&mut wire, true, Instant::now()).unwrap();
        assert_eq!(wire.sent.len(), 3);
        assert_eq!(dictation.delivery.unwrap().0, 3);
        wire.answer(3, json!({}));
        assert!(dictation.advance(&mut wire, true, Instant::now()).unwrap());
        assert!(!dictation.delivering());

        // A refused insert never presses Enter.
        let mut wire = Fake::default();
        let mut dictation = Dictation::default();
        dictation.dispatch(&mut wire, delivery_requests(9, Some(&owner), "hi", true)).unwrap();
        wire.replies.insert(1, Err(anyhow::anyhow!("Unknown chromium")));
        assert_eq!(dictation.advance(&mut wire, true, Instant::now()).unwrap_err().to_string(), NOT_CONFIRMED);
        assert!(!dictation.delivering());
        assert_eq!(wire.sent.len(), 1);

        // Neither does one whose tab changed in between.
        let mut wire = Fake::default();
        let mut dictation = Dictation::default();
        dictation.dispatch(&mut wire, delivery_requests(9, Some(&owner), "hi", true)).unwrap();
        wire.answer(1, json!({}));
        assert_eq!(dictation.advance(&mut wire, false, Instant::now()).unwrap_err().to_string(), TAB_CHANGED);
        assert_eq!(wire.sent.len(), 1);

        // A terminal delivery is one request.
        let mut wire = Fake::default();
        let mut dictation = Dictation::default();
        dictation.dispatch(&mut wire, delivery_requests(5, None, "hi", true)).unwrap();
        assert_eq!(dictation.delivery.unwrap().0, 1);
    }

    #[test]
    fn target_check_distinguishes_reconnect_server_workspace_closed_and_tab() {
        use super::{CLOSED, DISCONNECTED, RECONNECTED, SERVER_CHANGED, TargetProblem, WORKSPACE_CHANGED};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let other = std::path::PathBuf::from("/tmp/server-b.json");
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, Some("page-a".into()));
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("keep draft".into());

        // Valid target passes.
        assert_eq!(d.check_target(false, &desc, None, "main", true, Some("page-a")), Ok(()));

        // Disconnected link is reported as disconnected, not closed.
        assert_eq!(
            d.check_target(true, &desc, None, "main", true, Some("page-a")),
            Err(TargetProblem::Disconnected)
        );
        assert_eq!(TargetProblem::Disconnected.message(), DISCONNECTED);
        assert!(!TargetProblem::Disconnected.can_retarget());

        // Server switch is distinguished from reconnect and pane close.
        assert_eq!(
            d.check_target(false, &other, None, "main", true, Some("page-a")),
            Err(TargetProblem::ServerChanged)
        );
        assert_eq!(
            d.check_target(false, &desc, Some("https://remote"), "main", true, Some("page-a")),
            Err(TargetProblem::ServerChanged)
        );
        assert_eq!(TargetProblem::ServerChanged.message(), SERVER_CHANGED);

        // Workspace switch is distinguished from pane close.
        assert_eq!(
            d.check_target(false, &desc, None, "other-ws", true, Some("page-a")),
            Err(TargetProblem::WorkspaceChanged)
        );
        assert_eq!(TargetProblem::WorkspaceChanged.message(), WORKSPACE_CHANGED);

        // Missing pane on same server/epoch/workspace is reported as closed.
        assert_eq!(
            d.check_target(false, &desc, None, "main", false, None),
            Err(TargetProblem::PaneClosed)
        );
        assert_eq!(TargetProblem::PaneClosed.message(), CLOSED);

        // Chromium tab mismatch is reported as tab changed.
        assert_eq!(
            d.check_target(false, &desc, None, "main", true, Some("page-b")),
            Err(TargetProblem::TabChanged)
        );
        assert_eq!(TargetProblem::TabChanged.message(), TAB_CHANGED);

        // Connection loss / reconnect is distinguished from pane close even when pane lives.
        d.lose_connection();
        assert_eq!(
            d.check_target(false, &desc, None, "main", true, Some("page-a")),
            Err(TargetProblem::Reconnected)
        );
        assert_eq!(TargetProblem::Reconnected.message(), RECONNECTED);
        assert_eq!(d.draft.text, "keep draft");
    }

    #[test]
    fn retarget_requires_explicit_confirmation_and_never_auto_sends() {
        use super::{RetargetChoice, TargetProblem};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("important draft".into());

        // Reconnect blocks original target and preserves draft.
        d.lose_connection();
        d.target_problem = Some(TargetProblem::Reconnected);
        assert!(d.recovery_shown());

        // Picking a candidate stages it without changing target or dispatching delivery.
        let choice = RetargetChoice {
            workspace: "main".into(),
            pane: 2,
            page: None,
            label: "t2 — zsh".into(),
        };
        d.select_retarget_candidate(choice.clone());
        assert_eq!(d.target, Some(("main".into(), 1, None)), "staging does not retarget yet");
        assert_eq!(d.pending_retarget.as_ref(), Some(&choice));
        assert_eq!(
            d.check_target(false, &desc, None, "main", true, None),
            Err(TargetProblem::Reconnected),
            "unconfirmed retarget still blocks delivery"
        );
        assert!(!d.delivering());

        // Confirming rejects if the candidate pane disappeared before confirmation.
        assert_eq!(
            d.confirm_retarget(false, &desc, None, "main", false, None),
            Err(TargetProblem::PaneClosed)
        );
        assert_eq!(d.target, Some(("main".into(), 1, None)));
        assert_eq!(d.draft.text, "important draft");

        // Re-select and explicitly confirm a live pane: target updates, draft stays unsent.
        d.select_retarget_candidate(choice.clone());
        assert_eq!(
            d.confirm_retarget(false, &desc, None, "main", true, None),
            Ok(choice)
        );
        assert_eq!(d.target, Some(("main".into(), 2, None)));
        assert_eq!(d.target_problem, None);
        assert_eq!(d.confirmed_target_label.as_deref(), Some("t2 — zsh"));
        assert_eq!(d.draft.text, "important draft");
        assert!(!d.delivering(), "confirming target must not auto-send");
        assert_eq!(d.check_target(false, &desc, None, "main", true, None), Ok(()));
    }

    #[test]
    fn non_key_failure_clears_mic_hold_while_key_needed_keeps_it() {
        let now = Instant::now();
        let mut d = Dictation {
            mic_held: true,
            submit: Some(true),
            draft: super::Field::new("partial transcript".into()),
            ..Default::default()
        };
        assert!(!d.failed(&anyhow::anyhow!("Microphone was interrupted"), now));
        assert!(!d.mic_held, "non-credential error must release held mic latch");
        assert_eq!(d.submit, None);
        assert_eq!(d.draft.text, "partial transcript");

        let mut d_key = Dictation { mic_held: true, ..Default::default() };
        assert!(d_key.failed(&KeyNeeded("no key".into()).into(), now));
        assert!(d_key.mic_held, "missing key waits for pointer release before opening settings");
    }

    #[test]
    fn lose_connection_reports_interrupted_delivery_and_draft_and_promotes_on_reconnect() {
        use super::{CLOSED, DISCONNECTED, RECONNECTED, RetargetChoice, TargetProblem};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");

        // 1) In-flight delivery interrupted by disconnect preserves draft + NOT_CONFIRMED,
        //    and reconnect promotes Disconnected -> Reconnected without overwriting NOT_CONFIRMED.
        let mut wire = Fake::default();
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("in flight".into());
        d.dispatch(&mut wire, delivery_requests(1, None, "in flight", false)).unwrap();
        assert_eq!(d.lose_connection(), Some(NOT_CONFIRMED));
        assert!(!d.delivering());
        assert_eq!(d.target_problem, Some(TargetProblem::Disconnected));
        assert_eq!(d.status, NOT_CONFIRMED);
        assert!(d.recovery_shown());
        assert!(!d.target_problem.unwrap().can_retarget());
        // Reconnect promotes Disconnected -> Reconnected (enabling retargeting) while keeping NOT_CONFIRMED.
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, None, true),
            None
        );
        assert_eq!(d.target_problem, Some(TargetProblem::Reconnected));
        assert!(d.target_problem.unwrap().can_retarget());
        assert_eq!(d.status, NOT_CONFIRMED);
        assert_eq!(d.draft.text, "in flight");

        // 2) An unsent draft reports the disconnect.
        let mut d = Dictation::default();
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("spoken words".into());
        assert_eq!(d.lose_connection(), Some(DISCONNECTED));
        assert_eq!(d.target_problem, Some(TargetProblem::Disconnected));

        // With a preserved draft, reconnect promotes Disconnected -> Reconnected and updates status.
        d.draft = super::Field::new("spoken words".into());
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, None, false),
            Some(RECONNECTED)
        );
        assert_eq!(d.target_problem, Some(TargetProblem::Reconnected));
        assert_eq!(d.status, RECONNECTED);
        assert!(d.recovery_shown());

        // 3) Confirmed destination closing clears stale confirmation and reopens recovery.
        d.select_retarget_candidate(RetargetChoice {
            workspace: "main".into(),
            pane: 2,
            page: None,
            label: "t2 — zsh".into(),
        });
        assert!(d.confirm_retarget(false, &desc, None, "main", true, None).is_ok());
        assert_eq!(d.confirmed_target_label.as_deref(), Some("t2 — zsh"));
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", false, None, false),
            Some(CLOSED)
        );
        assert_eq!(d.confirmed_target_label, None);
        assert_eq!(d.target_problem, Some(TargetProblem::PaneClosed));
        assert_eq!(d.status, CLOSED);
    }

    /// A phone call stops the recording and drops the connection. Back in the
    /// app, the draft sends to its pane without a new confirmation.
    #[test]
    fn a_draft_keeps_its_destination_after_reconnecting_to_the_same_server_run() {
        use super::{CLOSED, DISCONNECTED, RECONNECTED, TargetProblem};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let interrupted = |epoch: &str| {
            let mut d = Dictation::default();
            d.set_server_epoch("epoch-1");
            d.set_target("main", 1, None);
            d.target_server = Some((desc.clone(), None));
            d.draft = super::Field::new("spoken before the call".into());
            assert_eq!(d.lose_connection(), Some(DISCONNECTED));
            assert_eq!(
                d.check_target(true, &desc, None, "main", true, None),
                Err(TargetProblem::Disconnected)
            );
            d.set_server_epoch(epoch);
            d
        };
        let mut d = interrupted("epoch-1");
        assert_eq!(d.reconcile_target(false, &desc, None, "main", true, None, false), None);
        assert_eq!(d.target_problem, None);
        assert!(d.status.is_empty() && !d.recovery_shown());
        assert_eq!(d.check_target(false, &desc, None, "main", true, None), Ok(()));
        assert_eq!(d.draft.text, "spoken before the call");
        assert!(!d.delivering(), "reconnecting must not send");

        // The pane closed during the call, or the server restarted: ask again.
        let mut d = interrupted("epoch-1");
        assert_eq!(d.reconcile_target(false, &desc, None, "main", false, None, false), Some(CLOSED));
        let mut d = interrupted("epoch-2");
        assert_eq!(d.reconcile_target(false, &desc, None, "main", true, None, false), Some(RECONNECTED));

        // Text that may already have arrived keeps its warning.
        let mut wire = Fake::default();
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("in flight".into());
        d.dispatch(&mut wire, delivery_requests(1, None, "in flight", false)).unwrap();
        assert_eq!(d.lose_connection(), Some(NOT_CONFIRMED));
        d.set_server_epoch("epoch-1");
        assert_eq!(d.reconcile_target(false, &desc, None, "main", true, None, true), None);
        assert_eq!(d.status, NOT_CONFIRMED);
        assert!(d.recovery_shown() && !d.delivering());
    }

    #[test]
    fn delivery_error_releases_keyboard_stop_and_deferred_enter() {
        let mut d = Dictation {
            draft: super::Field::new("keep draft".into()),
            keyboard_stop: true,
            deferred_enter: true,
            ..Default::default()
        };
        d.record_delivery_error(super::CLOSED.to_owned());
        assert!(!d.keyboard_stop && !d.deferred_enter);
        assert_eq!(d.status, super::CLOSED);
        assert_eq!(d.draft.text, "keep draft");
        assert_eq!(
            super::mic_gesture::recording_key(
                d.recording() && d.submit.is_none(),
                d.keyboard_stop,
                d.delivering(),
                false,
            ),
            super::mic_gesture::RecordingKey::Pass,
        );
    }

    #[test]
    fn reconcile_clears_resolved_tab_or_workspace_problem_without_clearing_unconfirmed() {
        use super::{RetargetChoice, TAB_CHANGED, TargetProblem, WORKSPACE_CHANGED};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, Some("page-a".into()));
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("keep draft".into());

        // Returning to the original Chromium tab clears TabChanged, staged retarget, and status.
        d.target_problem = Some(TargetProblem::TabChanged);
        d.status = TAB_CHANGED.to_owned();
        d.retarget_picker_open = true;
        d.pending_retarget = Some(RetargetChoice {
            workspace: "main".into(),
            pane: 2,
            page: None,
            label: "t2 — zsh".into(),
        });
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, Some("page-a"), false),
            None
        );
        assert_eq!(d.target_problem, None);
        assert!(d.status.is_empty());
        assert!(d.pending_retarget.is_none() && !d.retarget_picker_open);
        assert_eq!(d.draft.text, "keep draft");

        // Returning to the original workspace preserves NOT_CONFIRMED when active.
        d.target_problem = Some(TargetProblem::WorkspaceChanged);
        d.status = NOT_CONFIRMED.to_owned();
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, Some("page-a"), true),
            None
        );
        assert_eq!(d.target_problem, None);
        assert_eq!(d.status, NOT_CONFIRMED);

        // Returning to the original workspace without NOT_CONFIRMED clears WorkspaceChanged status.
        d.target_problem = Some(TargetProblem::WorkspaceChanged);
        d.status = WORKSPACE_CHANGED.to_owned();
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, Some("page-a"), false),
            None
        );
        assert_eq!(d.target_problem, None);
        assert!(d.status.is_empty());
    }

    #[test]
    fn reconcile_invalidates_confirmed_chromium_destination_on_tab_change_and_clears_on_return() {
        use super::{RetargetChoice, TAB_CHANGED, TargetProblem};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("keep draft".into());
        d.target_problem = Some(TargetProblem::PaneClosed);

        d.select_retarget_candidate(RetargetChoice {
            workspace: "main".into(),
            pane: 1001,
            page: Some("page-a".into()),
            label: "c1 — Docs".into(),
        });
        assert!(d.confirm_retarget(false, &desc, None, "main", true, Some("page-a")).is_ok());
        assert_eq!(d.confirmed_target_label.as_deref(), Some("c1 — Docs"));
        assert_eq!(d.target_problem, None);

        // Switching the confirmed Chromium pane to another tab (via `pane_update`) clears the
        // stale confirmation and reopens recovery with TabChanged.
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, Some("page-b"), false),
            Some(TAB_CHANGED)
        );
        assert_eq!(d.confirmed_target_label, None);
        assert_eq!(d.target_problem, Some(TargetProblem::TabChanged));
        assert_eq!(d.status, TAB_CHANGED);
        assert!(d.recovery_shown());
        assert_eq!(d.draft.text, "keep draft");

        // Switching back to the original Chromium tab clears TabChanged without sending.
        assert_eq!(
            d.reconcile_target(false, &desc, None, "main", true, Some("page-a"), false),
            None
        );
        assert_eq!(d.target_problem, None);
        assert!(d.status.is_empty());
        assert_eq!(d.draft.text, "keep draft");
    }

    #[test]
    fn provider_failure_after_interim_preserves_draft_keeps_bar_visible_and_discards_cleanly() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 1, start);
        wire.answer(1, json!({"job": "j"}));
        live.step(&mut wire, start + POLL_EVERY, true).unwrap();

        // Interim transcript arrives while finger is down.
        wire.answer(wire.last().0, json!({"done": false, "text": "안녕 draft"}));
        let t1 = start + POLL_EVERY * 2;
        assert!(live.step(&mut wire, t1, true).unwrap().is_none());
        let mut dictation = Dictation {
            mic_held: true,
            submit: Some(false),
            ..Default::default()
        };
        if let Some(text) = live.take_text() {
            dictation.draft = super::Field::new(text);
        }
        assert_eq!(dictation.draft.text, "안녕 draft");
        assert!(dictation.shown());

        // Provider failure on next poll preserves draft, clears auto-submit and held latch,
        // keeps the error bar visible, and does not open the missing-key settings offer.
        let err_msg = "Live transcription failed. Check the server's provider model and quota in server.toml, then retry. The preview is preserved.";
        wire.answer(wire.last().0, json!({"done": false, "text": "안녕 draft", "error": err_msg}));
        let err = live.step(&mut wire, t1 + POLL_EVERY, true).unwrap_err();
        if let Some(text) = live.take_text() {
            dictation.draft = super::Field::new(text);
        }
        dictation.status = err.to_string();
        assert!(!dictation.failed(&err, t1 + POLL_EVERY));
        assert!(dictation.shown());
        assert_eq!(dictation.draft.text, "안녕 draft");
        assert_eq!(dictation.status, err_msg);
        assert_eq!(dictation.submit, None, "failure clears pending automatic submission");
        assert!(!dictation.mic_held && !dictation.delivering());

        // Dismissing via discard closes the bar and empties draft/status.
        dictation.discard();
        assert!(!dictation.shown());
        assert!(dictation.draft.text.is_empty() && dictation.status.is_empty());

        // Setup failure before any interim text leaves draft empty while keeping status visible.
        let mut setup_wire = Fake::default();
        let mut setup_live = begin(&mut setup_wire, 1, start);
        setup_wire.answer(1, json!({"job": "j2"}));
        setup_live.step(&mut setup_wire, start + POLL_EVERY, true).unwrap();
        setup_wire.answer(
            setup_wire.last().0,
            json!({"error": "The transcription model is unavailable. Check the server's live model in server.toml and that its API key can use it, then retry."}),
        );
        let setup_err = setup_live.step(&mut setup_wire, t1, true).unwrap_err();
        assert_eq!(setup_live.take_text(), None);
        let mut setup_d = Dictation { submit: Some(false), ..Default::default() };
        setup_d.status = setup_err.to_string();
        assert!(!setup_d.failed(&setup_err, t1));
        assert!(setup_d.shown());
        assert!(setup_d.draft.text.is_empty());
        assert_eq!(setup_d.submit, None);
        setup_d.discard();
        assert!(!setup_d.shown());
    }

    /// Live server uploads use compact Opus (< 960 B for a 100 ms / 9600 B
    /// PCM chunk), and canceling via `×` (`discard`) forgets any in-flight
    /// poll so late replies cannot reopen the preview bar or repopulate the
    /// draft.
    #[test]
    fn discard_during_inflight_poll_ignores_late_response_and_opus_stays_compact() {
        let start = Instant::now();
        let mut wire = Fake::default();
        let mut live = begin(&mut wire, 9, start);
        wire.answer(1, json!({"job": "j"}));
        live.step(&mut wire, start, true).unwrap();

        let mut encoder = super::LiveEncoder::new().unwrap();
        let pcm = vec![0.001_f32; super::MAX_INPUT_SAMPLES];
        let opus = encoder.encode(&pcm, false).unwrap();
        assert!(!opus.is_empty() && opus.len() < 960, "expected compressed Opus < 960 B, got {}", opus.len());
        live.audio(opus);
        assert!(live.offset > 0 && live.offset < 960, "live upload offset={}", live.offset);
        let append_ticket = wire.last().0;
        wire.answer(append_ticket, json!({}));

        // First poll returns interim words and a second poll is sent in flight.
        let t1 = start + POLL_EVERY;
        assert!(live.step(&mut wire, t1, true).unwrap().is_none());
        let first_poll = wire.last().0;
        assert_eq!(wire.method(first_poll), "dictation.live.poll");
        wire.answer(first_poll, json!({"done": false, "text": "Interim words"}));
        let t2 = t1 + POLL_EVERY;
        assert!(live.step(&mut wire, t2, true).unwrap().is_none());
        let inflight_poll = wire.last().0;
        assert_eq!(wire.method(inflight_poll), "dictation.live.poll");

        let (_send, events) = async_channel::unbounded();
        let mut dictation = Dictation {
            capture: Some(Capture {
                state: Arc::new(AtomicU8::new(RECORD)),
                events,
                owner: 9,
                live: Some(live),
                drained: false,
                interim: None,
            }),
            ..Default::default()
        };
        if let Some(text) = dictation.capture.as_mut().unwrap().live.as_mut().unwrap().take_text() {
            dictation.draft = super::Field::new(text);
        }
        assert!(dictation.shown() && dictation.recording());
        assert_eq!(dictation.draft.text, "Interim words");

        // Pressing × cancels immediately; the active server job moves to `closing`.
        dictation.discard();
        assert!(!dictation.shown());
        assert!(!dictation.recording());
        assert!(dictation.draft.text.is_empty());
        assert_eq!(dictation.closing.len(), 1);

        // Even if the in-flight poll reply arrives late, closing forgets it and cancels the job.
        wire.answer(inflight_poll, json!({"done": false, "text": "late words"}));
        dictation.closing.retain_mut(|live| !live.close(&mut wire, t2 + POLL_EVERY));
        assert!(dictation.closing.is_empty());
        assert!(wire.forgotten.contains(&inflight_poll));
        assert_eq!(wire.method(wire.last().0), "dictation.cancel");
        assert_eq!(wire.last().1["params"]["job"], "j");
        assert!(!dictation.shown());
        assert!(dictation.draft.text.is_empty());
    }

    #[test]
    fn server_epoch_clears_on_disconnect_connection_switch_and_empty_epoch() {
        use super::{RetargetChoice, TargetProblem};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        assert_eq!(d.server_epoch.as_deref(), Some("epoch-1"));
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.retarget_picker_open = true;
        d.pending_retarget = Some(RetargetChoice {
            workspace: "main".into(),
            pane: 2,
            page: None,
            label: "t2 — zsh".into(),
        });

        // Empty epoch clears the previous server's epoch, invalidates the
        // recorded target, and drops any staged candidate from the old epoch.
        d.set_server_epoch("");
        assert_eq!(d.server_epoch, None);
        assert!(d.pending_retarget.is_none() && !d.retarget_picker_open);
        assert_eq!(
            d.check_target(false, &desc, None, "main", true, None),
            Err(TargetProblem::Reconnected)
        );

        // Recording under an empty epoch is also invalidated if a server epoch arrives later.
        d.set_target("main", 1, None);
        assert_eq!(d.check_target(false, &desc, None, "main", true, None), Ok(()));
        d.set_server_epoch("epoch-2");
        assert_eq!(
            d.check_target(false, &desc, None, "main", true, None),
            Err(TargetProblem::Reconnected)
        );

        // Connection loss clears `server_epoch` so a replacement server that
        // omits `"epoch"` never inherits the old epoch.
        assert_eq!(d.server_epoch.as_deref(), Some("epoch-2"));
        d.lose_connection();
        assert_eq!(d.server_epoch, None);

        // Direct connection replacement (`adopt_connection` without `lose_server`)
        // clears `server_epoch` even when no dictation target is active.
        let mut idle = Dictation::default();
        idle.set_server_epoch("epoch-old");
        let before = idle.connection_epoch;
        assert_eq!(idle.sync_connection_generation(1), None);
        assert_eq!(idle.server_epoch, None);
        assert_eq!(idle.connection_epoch, before.wrapping_add(1));
        assert_eq!(idle.sync_connection_generation(1), None);
        assert_eq!(idle.connection_epoch, before.wrapping_add(1));
    }

    #[test]
    fn direct_connection_replacement_invalidates_saved_draft_and_inflight_delivery() {
        use super::{DISCONNECTED, TargetProblem};
        let desc = std::path::PathBuf::from("/tmp/server-a.json");
        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, None);
        d.target_server = Some((desc.clone(), None));
        d.draft = super::Field::new("unsent draft".into());

        // Direct connection replacement invalidates a clean saved draft without sending.
        assert_eq!(d.sync_connection_generation(1), Some(DISCONNECTED));
        assert_eq!(d.server_epoch, None);
        assert_eq!(d.target_problem, Some(TargetProblem::Disconnected));
        assert_eq!(d.status, DISCONNECTED);
        assert_eq!(d.draft.text, "unsent draft");
        assert_eq!(
            d.check_target(false, &desc, None, "main", true, None),
            Err(TargetProblem::Reconnected)
        );

        // In-flight delivery on a replaced connection becomes NOT_CONFIRMED and stops.
        let mut wire = Fake::default();
        let mut delivering = Dictation::default();
        delivering.set_server_epoch("epoch-1");
        delivering.set_target("main", 1, None);
        delivering.target_server = Some((desc.clone(), None));
        delivering.draft = super::Field::new("in flight".into());
        delivering
            .dispatch(&mut wire, delivery_requests(1, None, "in flight", true))
            .unwrap();
        assert_eq!(delivering.sync_connection_generation(1), Some(NOT_CONFIRMED));
        assert!(!delivering.delivering());
        assert_eq!(delivering.server_epoch, None);
        assert_eq!(delivering.target_problem, Some(TargetProblem::Disconnected));
        assert_eq!(delivering.status, NOT_CONFIRMED);
        assert_eq!(delivering.draft.text, "in flight");
    }

    #[test]
    fn pre_topology_reconnect_blocks_retarget_and_delivery_until_topology_ready() {
        use super::{
            DISCONNECTED, RECONNECTED, RetargetChoice, SERVER_CHANGED, TargetProblem,
            dictation_link_unavailable,
        };
        let desc_a = std::path::PathBuf::from("/tmp/server-a.json");
        let desc_b = std::path::PathBuf::from("/tmp/server-b.json");
        assert!(dictation_link_unavailable(false, false, "main"));
        assert!(dictation_link_unavailable(false, true, ""));
        assert!(dictation_link_unavailable(true, true, "main"));
        assert!(!dictation_link_unavailable(false, true, "main"));

        let mut d = Dictation::default();
        d.set_server_epoch("epoch-1");
        d.set_target("main", 1, None);
        d.target_server = Some((desc_a.clone(), None));
        d.draft = super::Field::new("keep draft".into());
        assert_eq!(d.lose_connection(), Some(DISCONNECTED));
        assert_eq!(d.server_epoch, None);

        // After `adopt_connection`, `server_lost` is false but `topology_ready` is still false:
        // keep `Disconnected`, block retarget confirmation, and refuse delivery.
        let pre_topology = dictation_link_unavailable(false, false, "main");
        assert_eq!(
            d.reconcile_target(pre_topology, &desc_a, None, "main", true, None, false),
            None
        );
        assert_eq!(d.target_problem, Some(TargetProblem::Disconnected));
        assert!(!d.target_problem.unwrap().can_retarget());
        d.select_retarget_candidate(RetargetChoice {
            workspace: "main".into(),
            pane: 2,
            page: None,
            label: "t2 — stale".into(),
        });
        assert_eq!(
            d.confirm_retarget(pre_topology, &desc_a, None, "main", true, None),
            Err(TargetProblem::Disconnected)
        );
        assert_eq!(d.target, Some(("main".into(), 1, None)));
        assert_eq!(
            d.check_target(pre_topology, &desc_a, None, "main", true, None),
            Err(TargetProblem::Disconnected)
        );

        // Once topology arrives on the same server, promote Disconnected -> Reconnected.
        let ready = dictation_link_unavailable(false, true, "main");
        assert_eq!(
            d.reconcile_target(ready, &desc_a, None, "main", true, None, false),
            Some(RECONNECTED)
        );
        assert_eq!(d.target_problem, Some(TargetProblem::Reconnected));
        assert!(d.target_problem.unwrap().can_retarget());
        assert!(!d.delivering());

        // Switching to a different server promotes to ServerChanged and never auto-sends.
        assert_eq!(
            d.reconcile_target(ready, &desc_b, None, "main", true, None, false),
            Some(SERVER_CHANGED)
        );
        assert_eq!(d.target_problem, Some(TargetProblem::ServerChanged));
        assert_eq!(d.status, SERVER_CHANGED);
        assert_eq!(d.draft.text, "keep draft");
        assert!(!d.delivering());
    }
}
