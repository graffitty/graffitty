use super::*;
use graffitty_client_core::pane_resources::Sample;
use std::time::{Duration, Instant};
use graffitty_client_core::pane_resources::{Input, groups};

#[derive(Default)]
pub struct Monitors(pub std::collections::HashMap<EntityId, AnyWindowHandle>);
impl Global for Monitors {}
#[derive(PartialEq)]
struct Source {
    /// [`Input::host`].
    host: u64,
    server: String,
    revision: u64,
    focus: Option<u64>,
    partition: Option<Vec<u64>>,
    language: Option<String>,
}
#[derive(Default)]
pub struct Cache {
    sources: Vec<Source>,
    groups: Vec<graffitty_client_core::pane_resources::Group>,
}
impl Cache {
    fn refresh(
        &mut self,
        mut sources: Vec<Source>,
        build: impl FnOnce() -> Vec<graffitty_client_core::pane_resources::Group>,
    ) -> &[graffitty_client_core::pane_resources::Group] {
        sources.sort_by_key(|s| s.host);
        if sources != self.sources {
            self.groups = build();
            self.sources = sources;
        }
        &self.groups
    }
}
/// Windows that show what whole computers use (`Desktop::system_usage`).
#[derive(Default)]
pub struct SystemUsageReaders(pub std::collections::HashMap<EntityId, AnyWindowHandle>);
impl Global for SystemUsageReaders {}

pub fn notify_monitors(cx: &mut App) {
    let readers = cx
        .try_global::<Monitors>()
        .map(|m| m.0.clone())
        .unwrap_or_default();
    redraw(readers, cx);
}

pub fn notify_system_usage_readers(cx: &mut App) {
    let readers = cx.try_global::<SystemUsageReaders>().map(|readers| readers.0.clone()).unwrap_or_default();
    redraw(readers, cx);
}

fn redraw(readers: std::collections::HashMap<EntityId, AnyWindowHandle>, cx: &mut App) {
    for (id, handle) in readers {
        cx.notify(id);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| Desktop::request_redraw(window));
        });
    }
}

#[derive(Clone, serde::Deserialize)]
pub struct Snapshot {
    #[serde(flatten)]
    pub(super) sample: Sample,
    memory_peak_observed: Option<f64>,
    #[serde(default)]
    error: Option<String>,
    /// A Chromium's CPU while some of its processes are still warming up.
    #[serde(default)]
    cpu_percent_partial: Option<f64>,
    /// What the memory reading measures, when not plain "Memory".
    #[serde(default)]
    memory_label: Option<String>,
    /// The sample's age when sent; negative before the first sample.
    #[serde(default = "no_age")]
    sample_age_seconds: f64,
    #[serde(skip, default = "Instant::now")]
    received: Instant,
    /// The server's sampling interval, in seconds.
    #[serde(skip, default = "one_second")]
    pub(super) interval: f64,
}
fn no_age() -> f64 {
    -1.
}
fn one_second() -> f64 {
    1.
}
impl Snapshot {
    fn status_only(status: &str, interval: f64) -> Self {
        Self {
            sample: Sample {
                status: status.to_owned(),
                ..Sample::default()
            },
            memory_peak_observed: None,
            error: None,
            cpu_percent_partial: None,
            memory_label: None,
            sample_age_seconds: -1.,
            received: Instant::now(),
            interval,
        }
    }

    /// TerminalResourceMonitor.snapshot: a running sample older than
    /// max(2 s, 3 intervals) is "stale".
    fn stale_at(&self, now: Instant) -> bool {
        self.sample.status == "running"
            && self.sample_age_seconds >= 0.
            && self.sample_age_seconds + now.saturating_duration_since(self.received).as_secs_f64() > stale_seconds(self.interval)
    }
    pub(super) fn status(&self) -> &str {
        if self.stale_at(Instant::now()) { "stale" } else { &self.sample.status }
    }
    /// The sample with its current status: "stale" once no newer one came.
    pub(super) fn live(&self) -> Sample {
        let mut sample = self.sample.clone();
        sample.status = self.status().to_owned();
        sample
    }
    /// When this sample turns stale, if it can.
    fn stale_in(&self, now: Instant) -> Option<Duration> {
        (self.sample.status == "running" && self.sample_age_seconds >= 0. && !self.stale_at(now)).then(|| {
            let left = stale_seconds(self.interval) - self.sample_age_seconds - now.saturating_duration_since(self.received).as_secs_f64();
            Duration::from_secs_f64(left.max(0.))
        })
    }
}
fn stale_seconds(interval: f64) -> f64 {
    (interval * 3.).max(2.)
}

/// Each window's pending stale check (TerminalResourceMonitor._check_stale).
#[derive(Default)]
struct StaleChecks(std::collections::HashMap<EntityId, Task<()>>);
impl Global for StaleChecks {}

pub(super) fn window_closed(id: EntityId, cx: &mut App) {
    if cx.has_global::<StaleChecks>() { cx.global_mut::<StaleChecks>().0.remove(&id); }
}

/// Per-window active Chromium resource trackers.
/// Kept alongside `Desktop::resource_samples` so `Event::Resources` clearing
/// terminal samples does not drop Chromium snapshots.
#[derive(Default)]
struct ChromiumResources(std::collections::HashMap<EntityId, WindowChromiumResources>);
impl Global for ChromiumResources {}

#[derive(Default)]
struct WindowChromiumResources {
    workspace: String,
    panes: BTreeMap<u64, ChromiumTracker>,
    timer: Option<Task<()>>,
    timer_deadline: Option<Instant>,
}

struct ChromiumTracker {
    snapshot: Snapshot,
    peak: f64,
    last_sequence: Option<u64>,
    in_flight: bool,
    epoch: u64,
    next_poll: Instant,
    active_on_server: bool,
}

fn next_tracker_epoch() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl ChromiumTracker {
    fn new(status: &str, interval: f64, now: Instant) -> Self {
        Self {
            snapshot: Snapshot::status_only(status, interval),
            peak: 0.,
            last_sequence: None,
            in_flight: false,
            epoch: next_tracker_epoch(),
            next_poll: now,
            active_on_server: false,
        }
    }
}

fn is_chromium_pane(id: u64) -> bool {
    id > pane_id::CHROMIUM_BASE
}

/// TerminalResourceMonitor.parse_interval: seconds from a string like `"5s"`,
/// `"500ms"`, `"1.5"`, clamped to `[0.1, 3600]`.
fn parse_interval(raw: &str) -> Option<f64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let (digits, scale) = if let Some(s) = text.strip_suffix("ms") {
        (s, 0.001)
    } else if let Some(s) = text.strip_suffix('s') {
        (s, 1.0)
    } else if let Some(s) = text.strip_suffix('m') {
        (s, 60.0)
    } else {
        (text, 1.0)
    };
    let value: f64 = digits.trim().parse().ok()?;
    (value.is_finite() && value > 0.).then(|| (value * scale).clamp(0.1, 3600.))
}

/// Shared resource-monitor configuration (`TerminalResourceMonitor.configure` /
/// `ChromiumResourceMonitor.configure`): enabled by default at 1.0 s interval,
/// honoring `--resource-monitor=off` and `--resource-interval=<value>`.
/// Note: `graffitty_client_config::config::Settings` currently has no
/// `[resource_monitor]` section; `settings` is accepted for future config wiring.
pub(super) fn monitor_config(_settings: &graffitty_client_config::config::Settings) -> (bool, f64) {
    chromium_monitor_config()
}

/// ChromiumResourceMonitor.configure: enabled by default at 1.0 s interval,
/// honoring `--resource-monitor=off` and `--resource-interval=<value>`.
fn chromium_monitor_config() -> (bool, f64) {
    static CONFIG: std::sync::OnceLock<(bool, f64)> = std::sync::OnceLock::new();
    *CONFIG.get_or_init(|| {
        let mut enabled = true;
        let mut interval = 1.0;
        for arg in std::env::args().skip(1) {
            if arg == "--resource-monitor=off" {
                enabled = false;
            } else if let Some(value) = arg.strip_prefix("--resource-interval=")
                && let Some(parsed) = parse_interval(value)
            {
                interval = parsed;
            }
        }
        (enabled, interval)
    })
}

/// ChromiumResourceMonitor._accept_sample: parse a `chromium.command("resources")`
/// payload into `tracker.snapshot`, tracking peak observed memory and ignoring
/// duplicate running revisions so stale detection remains accurate.
fn accept_chromium_sample(tracker: &mut ChromiumTracker, response: Result<Value>, interval: f64) -> bool {
    match response {
        Ok(data)
            if data.get("root_pid").is_some()
                && data.get("status").is_some()
                && data.get("memory_current").is_some()
                && data.get("revision").is_some() =>
        {
            let Ok(mut snapshot) = serde_json::from_value::<Snapshot>(data.clone()) else {
                tracker.snapshot.sample.status = "unavailable".into();
                tracker.snapshot.sample.cpu_valid = false;
                tracker.snapshot.error = Some("Invalid owner resource snapshot".into());
                tracker.snapshot.received = Instant::now();
                tracker.snapshot.interval = interval;
                return true;
            };
            let sequence = data["revision"].as_u64();
            let memory_valid = snapshot.sample.status == "running" && snapshot.sample.process_count.unwrap_or(0.) > 0.;
            snapshot.sample.memory_valid = Some(memory_valid);
            if snapshot.sample.status == "running" {
                if sequence.is_some() && sequence == tracker.last_sequence {
                    return false;
                }
                tracker.last_sequence = sequence;
            }
            snapshot.received = Instant::now();
            if memory_valid
                && let Some(mem) = snapshot.sample.memory_current.filter(|m| m.is_finite() && *m >= 0.)
            {
                tracker.peak = tracker.peak.max(mem);
            }
            snapshot.memory_peak_observed = Some(tracker.peak.max(snapshot.memory_peak_observed.unwrap_or(0.)));
            snapshot.interval = interval;
            tracker.snapshot = snapshot;
            true
        }
        Ok(_) => {
            tracker.snapshot.sample.status = "unavailable".into();
            tracker.snapshot.sample.cpu_valid = false;
            tracker.snapshot.error = Some("Invalid owner resource snapshot".into());
            tracker.snapshot.received = Instant::now();
            tracker.snapshot.interval = interval;
            true
        }
        Err(error) => {
            tracker.snapshot.sample.status = "unavailable".into();
            tracker.snapshot.sample.cpu_valid = false;
            tracker.snapshot.error = Some(error.to_string());
            tracker.snapshot.received = Instant::now();
            tracker.snapshot.interval = interval;
            true
        }
    }
}

pub(super) fn status_since(node: &graffitty_protocol::graph::Node) -> Option<f64> {
    let status = node.extra.get("status")?.as_str()?;
    let history = node.extra.get("status_history")?.as_array()?;
    graffitty_client_core::agent_badge::status_since(history, status)
}

impl Desktop {
    fn wants_chromium_resources(&self, cx: &App) -> bool {
        !self.messages.server_lost()
            && !self.workspace.is_empty()
            && (self.tab_menu.open
                || self.strips_want_samples
                || self.docks.panel_visible(2)
                || cx.try_global::<Monitors>().is_some_and(|m| !m.0.is_empty()))
    }

    /// Re-merges live Chromium snapshots into `self.resource_samples` after
    /// `Event::Resources` clears terminal samples, so Pane Status, Resource
    /// Monitor, strips, and Tab Menu all keep Chromium readings.
    fn sync_chromium_samples_into_map(&mut self, me: EntityId, cx: &App) {
        if !self.wants_chromium_resources(cx) {
            return;
        }
        let Some(window) = cx.try_global::<ChromiumResources>().and_then(|g| g.0.get(&me)) else {
            return;
        };
        if window.workspace != self.workspace {
            return;
        }
        for (&id, tracker) in &window.panes {
            if self.metadata.contains_key(&id) {
                self.resource_samples
                    .entry(id)
                    .or_insert_with(|| tracker.snapshot.clone());
            }
        }
    }

    /// ChromiumResourceMonitor._stop_tracker: tell the server to drop the
    /// Chromium resource monitor lease when monitoring is disabled or hidden.
    fn stop_chromium_tracker(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.messages.server_lost() {
            return;
        }
        let ready = self.metadata.get(&id).is_some_and(|m| {
            m["owner"].as_u64().is_some() && m["state"]["pid"].as_i64().unwrap_or(0) > 0
        });
        if ready {
            let _ = self.browser_request(
                id,
                "resources",
                json!({"enabled": false}),
                Duration::from_secs(5),
                cx,
                |_, _, _| {},
            );
        }
    }

    fn schedule_chromium_poll_timer(&mut self, me: EntityId, cx: &mut Context<Self>) {
        let now = Instant::now();
        let (next, existing_deadline) = cx
            .try_global::<ChromiumResources>()
            .and_then(|g| g.0.get(&me))
            .map_or((None, None), |w| {
                let next = w
                    .panes
                    .values()
                    .filter(|t| !t.in_flight && t.snapshot.sample.status != "exited")
                    .map(|t| t.next_poll)
                    .min();
                let deadline = w.timer.as_ref().and(w.timer_deadline);
                (next, deadline)
            });
        let Some(at) = next else {
            if cx.has_global::<ChromiumResources>()
                && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
            {
                window.timer = None;
                window.timer_deadline = None;
            }
            return;
        };
        let target = at.max(now + Duration::from_millis(50));
        if existing_deadline.is_some_and(|deadline| deadline <= target) {
            return;
        }
        let wait = target.saturating_duration_since(now);
        let task = cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(wait).await;
            let _ = ui.update(cx, |ui, cx| {
                if cx.has_global::<ChromiumResources>()
                    && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
                {
                    window.timer = None;
                    window.timer_deadline = None;
                }
                ui.poll_chromium_resources(cx);
            });
        });
        if cx.has_global::<ChromiumResources>()
            && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
        {
            window.timer = Some(task);
            window.timer_deadline = Some(target);
        }
    }

    /// ChromiumResourceMonitor._poll / _stop_tracker: actively poll
    /// `chromium.command("resources", {})` for live Chromium panes while
    /// Resource Monitor, Pane Status, strips, or Tab Menu are visible, and
    /// send `{"enabled": false}` when hidden, disabled, or exited.
    #[allow(dead_code)]
    pub(super) fn poll_chromium_resources(&mut self, cx: &mut Context<Self>) {
        let (enabled, interval) = monitor_config(&self.settings.settings);
        let me = cx.entity_id();
        let wants = self.wants_chromium_resources(cx);
        let has_state = cx
            .try_global::<ChromiumResources>()
            .is_some_and(|g| g.0.contains_key(&me));
        if !has_state {
            if !wants {
                return;
            }
            cx.default_global::<ChromiumResources>().0.insert(
                me,
                WindowChromiumResources {
                    workspace: self.workspace.clone(),
                    panes: BTreeMap::new(),
                    timer: None,
                    timer_deadline: None,
                },
            );
            cx.on_release(move |_, cx| {
                if cx.has_global::<ChromiumResources>() {
                    cx.global_mut::<ChromiumResources>().0.remove(&me);
                }
            })
            .detach();
        }

        // Workspace switched: discard stale trackers without sending cross-workspace RPCs.
        let workspace_changed = cx
            .try_global::<ChromiumResources>()
            .and_then(|g| g.0.get(&me))
            .is_some_and(|w| w.workspace != self.workspace);
        if workspace_changed {
            if cx.has_global::<ChromiumResources>()
                && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
            {
                window.workspace = self.workspace.clone();
                window.panes.clear();
                window.timer = None;
                window.timer_deadline = None;
            }
            let before = self.resource_samples.len();
            self.resource_samples.retain(|&id, _| !is_chromium_pane(id));
            if self.resource_samples.len() != before {
                self.resource_revision += 1;
            }
        }

        if !wants || !enabled {
            let mut to_stop = Vec::new();
            if cx.has_global::<ChromiumResources>()
                && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
            {
                window.timer = None;
                window.timer_deadline = None;
                for (&id, tracker) in &mut window.panes {
                    if tracker.active_on_server {
                        tracker.active_on_server = false;
                        tracker.epoch = next_tracker_epoch();
                        tracker.in_flight = false;
                        to_stop.push(id);
                    }
                }
                if !wants {
                    window.panes.clear();
                }
            }
            for id in to_stop {
                self.stop_chromium_tracker(id, cx);
            }
            if !wants {
                let before = self.resource_samples.len();
                self.resource_samples.retain(|&id, _| !is_chromium_pane(id));
                if self.resource_samples.len() != before {
                    self.resource_revision += 1;
                    notify_monitors(cx);
                }
            } else {
                // `--resource-monitor=off` while UI is visible: report "disabled".
                let live_ids: Vec<u64> = self.metadata.keys().copied().filter(|&id| is_chromium_pane(id)).collect();
                let mut changed = false;
                let now = Instant::now();
                for id in live_ids {
                    let snapshot = Snapshot::status_only("disabled", interval);
                    if self.resource_samples.get(&id).is_none_or(|s| s.sample.status != "disabled") {
                        self.resource_samples.insert(id, snapshot.clone());
                        changed = true;
                    }
                    if cx.has_global::<ChromiumResources>()
                        && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
                    {
                        window.panes.entry(id).or_insert_with(|| ChromiumTracker::new("disabled", interval, now));
                    }
                }
                if changed {
                    self.resource_revision += 1;
                    notify_monitors(cx);
                    cx.notify();
                }
            }
            return;
        }

        let live_ids: Vec<u64> = self
            .metadata
            .keys()
            .copied()
            .filter(|&id| is_chromium_pane(id))
            .collect();
        let now = Instant::now();
        let mut to_stop = Vec::new();
        let mut to_poll = Vec::new();
        let mut changed = false;

        // Drop vanished Chromium panes from trackers and samples.
        let mut vanished = Vec::new();
        if cx.has_global::<ChromiumResources>()
            && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
        {
            window.panes.retain(|id, _| {
                let keep = live_ids.contains(id);
                if !keep {
                    vanished.push(*id);
                }
                keep
            });
        }
        for id in vanished {
            if self.resource_samples.remove(&id).is_some() {
                changed = true;
            }
        }

        for id in live_ids {
            let meta = &self.metadata[&id];
            let state = &meta["state"];
            let stopped = !state["error"].as_str().unwrap_or_default().is_empty();
            let ready = !stopped
                && meta["owner"].as_u64().is_some()
                && state["pid"].as_i64().unwrap_or(0) > 0
                && state["chromiumId"].as_i64().unwrap_or(-1) >= 0;

            let mut synced: Option<Snapshot> = None;
            if cx.has_global::<ChromiumResources>()
                && let Some(window) = cx.global_mut::<ChromiumResources>().0.get_mut(&me)
            {
                let tracker = window
                    .panes
                    .entry(id)
                    .or_insert_with(|| ChromiumTracker::new("starting", interval, now));
                if stopped {
                    if tracker.active_on_server {
                        tracker.active_on_server = false;
                        tracker.epoch = next_tracker_epoch();
                        tracker.in_flight = false;
                        to_stop.push(id);
                    }
                    if tracker.snapshot.sample.status != "exited" {
                        tracker.snapshot.sample.status = "exited".into();
                        tracker.snapshot.sample.cpu_valid = false;
                        tracker.snapshot.received = now;
                        synced = Some(tracker.snapshot.clone());
                    }
                } else {
                    if tracker.snapshot.sample.status == "exited" {
                        tracker.last_sequence = None;
                        tracker.snapshot.sample.status = "starting".into();
                        tracker.snapshot.sample.cpu_valid = false;
                        tracker.snapshot.error = None;
                        tracker.snapshot.received = now;
                        tracker.next_poll = now;
                        synced = Some(tracker.snapshot.clone());
                    } else if !self.resource_samples.contains_key(&id) {
                        synced = Some(tracker.snapshot.clone());
                    }
                    if !tracker.in_flight && now >= tracker.next_poll {
                        if !ready {
                            // Keep polling until startup completes (ChromiumResourceMonitor._poll).
                            tracker.next_poll = now + Duration::from_millis(500);
                        } else {
                            tracker.in_flight = true;
                            tracker.active_on_server = true;
                            to_poll.push((id, tracker.epoch, now));
                        }
                    }
                }
            }
            if let Some(snapshot) = synced {
                self.resource_samples.insert(id, snapshot);
                changed = true;
            }
        }

        for id in to_stop {
            self.stop_chromium_tracker(id, cx);
        }

        if changed {
            self.resource_revision += 1;
            notify_monitors(cx);
        }

        for (id, epoch, started) in to_poll {
            let sent = self.browser_request(
                id,
                "resources",
                json!({}),
                Duration::from_secs(12),
                cx,
                move |ui, result, cx| {
                    let delay = Duration::from_secs_f64((interval - started.elapsed().as_secs_f64()).max(0.1));
                    let next_poll = Instant::now() + delay;
                    let wants_now = ui.wants_chromium_resources(cx) && ui.metadata.contains_key(&id);
                    let mut published: Option<Snapshot> = None;
                    if cx.has_global::<ChromiumResources>()
                        && let Some(tracker) = cx
                            .global_mut::<ChromiumResources>()
                            .0
                            .get_mut(&me)
                            .and_then(|w| w.panes.get_mut(&id))
                        && tracker.epoch == epoch
                    {
                        tracker.in_flight = false;
                        tracker.next_poll = next_poll;
                        if wants_now && accept_chromium_sample(tracker, result, interval) {
                            published = Some(tracker.snapshot.clone());
                        }
                    }
                    if let Some(snapshot) = published {
                        ui.resource_samples.insert(id, snapshot);
                        ui.resource_revision += 1;
                        ui.schedule_stale_check(cx);
                        notify_monitors(cx);
                        cx.notify();
                    }
                    if wants_now {
                        ui.schedule_chromium_poll_timer(me, cx);
                    }
                },
            );
            if sent.is_err()
                && cx.has_global::<ChromiumResources>()
                && let Some(tracker) = cx
                    .global_mut::<ChromiumResources>()
                    .0
                    .get_mut(&me)
                    .and_then(|w| w.panes.get_mut(&id))
            {
                tracker.in_flight = false;
                tracker.next_poll = Instant::now() + Duration::from_secs_f64(interval.max(0.1));
            }
        }

        self.schedule_chromium_poll_timer(me, cx);
    }

    /// Redraws once the soonest running sample turns stale, so strips and
    /// Pane Status show "—" / "stale" when the server stops sending.
    pub(super) fn schedule_stale_check(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let me = cx.entity_id();
        self.sync_chromium_samples_into_map(me, cx);
        let Some(wait) = self.resource_samples.values().filter_map(|s| s.stale_in(now)).min() else {
            cx.default_global::<StaleChecks>().0.remove(&me);
            return;
        };
        let task = cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(wait + Duration::from_millis(50)).await;
            let _ = ui.update(cx, |ui, cx| {
                ui.resource_revision += 1;
                notify_monitors(cx);
                ui.schedule_stale_check(cx);
                cx.notify();
            });
        });
        cx.default_global::<StaleChecks>().0.insert(me, task);
    }

    /// ModService._resources: the Pane Status mod's readout of the focused
    /// pane, compact (`cpu`, `memory`) and expanded (`metrics` rows, `message`).
    pub(super) fn pane_status_resources(&self) -> Value {
        let Some(id) = self.pane else { return Value::Null };
        let pane = pane_id::address(id);
        let chromium = is_chromium_pane(id);
        let label = self.label(if chromium { "Chromium %s" } else { "Pane %s" }).replacen("%s", &pane, 1);
        let kind = if chromium { "chromium" } else { "terminal" };
        let mut agent = json!({});
        let mut agent_lines = vec![];
        if !chromium
            && let Some(node) = self.connection.client.graph().and_then(|g| g.nodes.iter().find(|n| n.node == pane))
            // Any program reporting OSC 7501 is an agent too (Badge.program).
            && let app = node.extra.get("program_status").and_then(|p| p["app"].as_str()).unwrap_or_default()
            && let program = graffitty_client_core::programs::agent(node.provider.as_deref().unwrap_or_default(), app)
            && (program.is_some() || node.manifest.is_some())
        {
            let status = node.extra.get("status").and_then(Value::as_str).unwrap_or("unknown");
            let provider = program.as_ref().map_or(node.provider.clone(), |p| Some(p.key.clone()));
            let name = node.manifest.as_ref().map(|m| m.name.clone()).or(program.map(|p| p.name));
            let text = |key: &str| node.extra.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned);
            let queued = node.extra.get("queued").and_then(Value::as_u64).unwrap_or(0);
            let detail = text("queue_error").or_else(|| text("discovery_note")).unwrap_or_default();
            let session = self.label("Session %s").replacen("%s", &text("session_id").unwrap_or_else(|| self.label("discovering…")), 1);
            let queued_label = self.label("%d messages awaiting delivery").replacen("%d", &queued.to_string(), 1);
            let shown = name.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| {
                let p = provider.clone().unwrap_or_default();
                p.chars().next().map(|c| c.to_uppercase().chain(p.chars().skip(1)).collect()).unwrap_or_default()
            });
            agent_lines = vec![String::new(), format!("{shown} · {}", self.label(status)), session.clone(), queued_label.clone()];
            if !detail.is_empty() {
                agent_lines.push(detail.clone());
            }
            let translate = |s: &str| self.label(s);
            agent = json!({"provider":provider,"name":name,"status":status,
                "label":graffitty_client_core::agent_badge::status_label(status, false, &translate),"since":status_since(node),
                "queued":queued,"detail":detail,"session_id":text("session_id").unwrap_or_default(),"session":session,"queued_label":queued_label});
        }
        let Some(snapshot) = self.resource_samples.get(&id) else {
            let message = self.label("Resource monitoring is unavailable for this pane.");
            let tooltip = [vec![label.clone(), message.clone()], agent_lines].concat().join("\n");
            return json!({"pane":pane,"kind":kind,"label":label,"status":"unavailable","status_label":self.label("unavailable"),
                "message":message,"cpu":"—","memory":"—","metrics":[],"tooltip":tooltip,"agent":agent});
        };
        let sample = &snapshot.sample;
        let status = snapshot.status();
        let status = if status.is_empty() { "starting" } else { status };
        let live = status == "running";
        let cpu = sample.cpu_percent.filter(|_| live && sample.cpu_valid).map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
        let memory = sample.memory_current.filter(|_| live && sample.memory_valid != Some(false)).map_or_else(|| "—".into(), |v| format!("{:.0}M", v / 1048576.));
        let mut lines = vec![format!("{label} · {}", self.label(status))];
        let mut metrics = vec![];
        let mut message = String::new();
        if matches!(status, "starting" | "unavailable" | "disabled" | "paused") {
            message = self.label(snapshot.error.as_deref().unwrap_or_default());
            lines.push(message.clone());
        } else {
            let mut cpu_text = sample.cpu_percent.filter(|_| sample.cpu_valid).map_or_else(|| self.label("warming up"), |v| format!("{v:.1}%"));
            if chromium && !sample.cpu_valid {
                cpu_text = snapshot.cpu_percent_partial.map_or_else(|| self.label("unavailable"), |v| self.label("≥ %.1f%% (partial)").replacen("%.1f", &format!("{v:.1}"), 1).replace("%%", "%"));
            }
            let memory_text = sample.memory_current.filter(|_| sample.memory_valid != Some(false)).map_or_else(|| self.label("unavailable"), |v| format!("{:.1} MiB", v / 1048576.));
            let memory_label = self.label(snapshot.memory_label.as_deref().unwrap_or("Memory"));
            let peak = format!("{:.1} MiB", snapshot.memory_peak_observed.unwrap_or(0.) / 1048576.);
            let count = sample.process_count.unwrap_or(0.) as i64;
            let processes = self.label("%d processes · %s PID %d")
                .replacen("%d", &count.to_string(), 1)
                .replacen("%s", &self.label(if chromium { "Chromium host" } else { "Root shell" }), 1)
                .replacen("%d", &(sample.root_pid.unwrap_or(-1.) as i64).to_string(), 1);
            metrics = vec![
                json!({"id":"cpu","icon":"cpu.svg","value":cpu_text,"tooltip":self.label("CPU")}),
                json!({"id":"memory","icon":"ram.svg","value":memory_text,"tooltip":memory_label}),
                json!({"id":"peak","icon":"arrow-up.svg","value":peak,"tooltip":self.label("Peak observed")}),
                json!({"id":"processes","icon":"layers.svg","value":count.to_string(),"tooltip":processes}),
            ];
            lines.extend([
                format!("CPU  {cpu_text}"),
                format!("{memory_label}  {memory_text}"),
                self.label("Peak observed  %.1f MiB").replacen("%.1f", &format!("{:.1}", snapshot.memory_peak_observed.unwrap_or(0.) / 1048576.), 1),
                processes,
            ]);
        }
        let tooltip = [lines, agent_lines].concat().join("\n");
        json!({"pane":pane,"kind":kind,"label":label,"status":status,"status_label":self.label(status),"message":message,
            "cpu":cpu,"memory":memory,"metrics":metrics,"tooltip":tooltip,"agent":agent})
    }

    fn resource_source(&self, host: u64) -> Source {
        Source {
            host,
            server: self.remote_label(),
            revision: self.resource_revision,
            focus: self.pane,
            partition: self
                .presentation
                .as_ref()
                .map(|_| self.visible_tabs().into_owned()),
            language: self.settings.settings.language.clone(),
        }
    }

    fn resource_inputs(&self, host: u64) -> Vec<Input> {
        let tabs: std::collections::HashSet<_> = self.visible_tabs().iter().copied().collect();
        let identity = |key: &str| format!("{}|{key}", self.connection.descriptor.display());
        let mut links = BTreeMap::<&str, Vec<String>>::new();
        let mut agents = BTreeMap::new();
        if let Some(graph) = self.connection.client.graph() {
            for edge in &graph.edges {
                links
                    .entry(&edge.from)
                    .or_default()
                    .push(identity(&edge.to));
                links
                    .entry(&edge.to)
                    .or_default()
                    .push(identity(&edge.from));
            }
            agents.extend(
                graph
                    .nodes
                    .iter()
                    .filter_map(|n| {
                        // Any program reporting OSC 7501 is an agent too (Badge.program).
                        let app = n.extra.get("program_status").and_then(|p| p["app"].as_str()).unwrap_or_default();
                        let provider = n.provider.as_deref().unwrap_or_default();
                        Some((n.node.as_str(), graffitty_client_core::programs::agent(provider, app)?.key))
                    }),
            );
        }
        let server = self.remote_label();
        let session = self
            .sessions
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| s["id"].as_str() == Some(&self.workspace))
            .and_then(|s| ["name", "automatic_name"].iter().find_map(|field| s[*field].as_str().filter(|name| !name.is_empty())))
            .unwrap_or_else(|| self.workspace.trim_start_matches('$'))
            .to_owned();
        self.metadata
            .iter()
            .filter(|(_, m)| m["tab"].as_u64().is_some_and(|t| tabs.contains(&t)))
            .map(|(&id, m)| {
                let key = pane_id::address(id);
                let agent = agents.get(key.as_str());
                let mut connected = links.remove(key.as_str()).unwrap_or_default();
                for owner in ["owner", "filetree_owner", "spawned_by"]
                    .iter()
                    .filter_map(|k| m[k].as_u64())
                    .filter(|owner| *owner != id)
                {
                    connected.push(identity(&pane_id::address(owner)));
                }
                let kind = if m["filetree"].is_object() {
                    "filetree"
                } else if is_chromium_pane(id) {
                    "chromium"
                } else if agent.is_some() {
                    "agent"
                } else {
                    "terminal"
                };
                Input {
                    id: identity(&key),
                    title: self.pane_caption(m, &key).into_owned().into(),
                    key,
                    kind: kind.into(),
                    provider: agent.cloned().unwrap_or_default(),
                    app: m["app"]["id"].as_str().unwrap_or_default().into(),
                    host,
                    server: server.clone(),
                    local: !self.connection.client.is_remote(),
                    session: session.clone(),
                    focused: !self.background_server && self.pane == Some(id),
                    sample: self.resource_samples.get(&id).map(Snapshot::live),
                    connected,
                }
            })
            .collect()
    }

    pub(super) fn pane_resource_groups(&self, cx: &App) -> Value {
        let mut shown = vec![(self.host_window.window_id().as_u64(), self)];
        shown.extend(self.other_desktops(cx).into_iter().filter_map(|(window, other)| {
            let host = if other.background_server { hidden_host(crate::background_servers::entity_of(other, cx)?) }
                else { window.window_id().as_u64() };
            Some((host, other))
        }));
        let sources = shown.iter().map(|(host, ui)| ui.resource_source(*host)).collect();
        let mut cache = self.resource_cache.borrow_mut();
        let groups = cache.refresh(sources, || {
            let inputs: Vec<_> = shown.iter().flat_map(|(host, ui)| ui.resource_inputs(*host)).collect();
            groups(&inputs)
        });
        json!(groups)
    }

    fn start_resource_pane_focus(&mut self, id: u64, key: &str) -> Result<()> {
        let focus = pending_resource_focus(
            &self.workspace,
            self.tab_of(&pane_id::address(id)).is_some(),
            id,
            key,
        )?;
        self.mod_focus = Some(focus);
        self.apply_mod_focus()
    }

    pub(super) fn focus_resource_pane(&mut self, host: u64, key: &str, cx: &mut Context<Self>) -> Result<()> {
        let id = pane_id::parse(key).ok_or_else(|| anyhow::anyhow!("Invalid pane {key}"))?;
        if host == self.host_window.window_id().as_u64() {
            return self.start_resource_pane_focus(id, key);
        }
        if let Some(entity) = hidden_entity(host) {
            if let Some(desktop) = crate::background_servers::by_entity(entity, cx) {
                let key = key.to_owned();
                cx.defer(move |cx| crate::background_servers::present(desktop, move |ui, _, _| ui.start_resource_pane_focus(id, &key), cx));
            }
            return Ok(());
        }
        if let Some(target) = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>())
            .find(|w| w.window_id().as_u64() == host)
        {
            let key = key.to_owned();
            cx.defer(move |cx| {
                let _ = target.update(cx, |ui, w, cx| {
                    if ui.tab_of(&pane_id::address(id)).is_none() {
                        return;
                    }
                    let result = ui.start_resource_pane_focus(id, &key);
                    let routed = if result.is_ok() {
                        ui.route_mod_focus(cx)
                    } else {
                        mod_panel::Routed::Stayed
                    };
                    // Its tab may show on another monitor of that window's group:
                    // only the window that reveals it is activated.
                    if resource_target_takes_focus(result.is_ok(), routed) {
                        mod_panel::take_window_focus(ui, w, cx);
                    }
                    ui.result(result, cx);
                    Self::request_redraw(w);
                    cx.notify();
                });
            });
        }
        Ok(())
    }
}

/// Marks a row's host as a server kept behind a window, by its entity ID.
/// Below 2^53, so JavaScript keeps it exact.
const HIDDEN_HOST: u64 = 1 << 52;

fn hidden_host(entity: u64) -> u64 {
    entity | HIDDEN_HOST
}

fn hidden_entity(host: u64) -> Option<u64> {
    (host & HIDDEN_HOST != 0).then_some(host & !HIDDEN_HOST)
}

fn pending_resource_focus(workspace: &str, tab_present: bool, id: u64, key: &str) -> Result<mod_panel::PendingFocus> {
    if !tab_present {
        return Err(anyhow::anyhow!("Missing pane {key}"));
    }
    Ok(mod_panel::PendingFocus::new(workspace, id, false))
}

fn resource_target_takes_focus(applied_ok: bool, routed: mod_panel::Routed) -> bool {
    applied_ok && !routed.leaves_invoker()
}

#[cfg(test)]
mod stale_tests {
    use super::{ChromiumTracker, Duration, Instant, Snapshot, accept_chromium_sample, parse_interval};
    use serde_json::json;

    #[test]
    fn delayed_terminal_sample_keeps_its_cpu_memory_and_original_stale_deadline() {
        let sample: Snapshot = serde_json::from_value(json!({
            "status": "running", "sample_age_seconds": 0.5, "cpu_valid": true,
            "cpu_percent": 12.0, "memory_current": 1024.0
        })).unwrap();
        let shown = sample.received + Duration::from_secs(2);
        assert!(sample.sample.cpu_valid);
        assert_eq!(sample.sample.cpu_percent, Some(12.));
        assert_eq!(sample.sample.memory_current, Some(1024.));
        assert_eq!(sample.stale_in(shown), Some(Duration::from_millis(500)));
        let deadline = shown + Duration::from_millis(500);
        assert!(!sample.stale_at(deadline));
        assert!(sample.stale_at(deadline + Duration::from_millis(1)));
        assert_eq!(sample.stale_in(deadline + Duration::from_millis(1)), None);
    }

    #[test]
    fn running_samples_go_stale_after_three_intervals_or_two_seconds() {
        let mut snapshot: Snapshot = serde_json::from_value(json!({"status": "running", "sample_age_seconds": 0.5})).unwrap();
        let now = snapshot.received;
        assert!(!snapshot.stale_at(now + Duration::from_millis(2400)));
        assert!(snapshot.stale_at(now + Duration::from_millis(2600)));
        assert_eq!(snapshot.stale_in(now), Some(Duration::from_millis(2500)));
        snapshot.interval = 0.1;
        assert!(snapshot.stale_at(now + Duration::from_millis(1600)));
        snapshot.interval = 5.;
        assert!(!snapshot.stale_at(now + Duration::from_secs(14)));
        assert!(snapshot.stale_at(now + Duration::from_secs(15)));
        let paused: Snapshot = serde_json::from_value(json!({"status": "paused", "sample_age_seconds": 99})).unwrap();
        assert!(!paused.stale_at(now) && paused.stale_in(now).is_none());
    }

    #[test]
    fn chromium_samples_track_peak_ignore_duplicates_and_flag_invalid_payloads() {
        let mut tracker = ChromiumTracker::new("starting", 1.0, Instant::now());
        let first = json!({
            "root_pid": 4242,
            "status": "running",
            "revision": 7,
            "cpu_valid": true,
            "cpu_percent": 18.5,
            "memory_current": 104_857_600.0,
            "process_count": 4,
            "sample_age_seconds": 0.1
        });
        assert!(accept_chromium_sample(&mut tracker, Ok(first.clone()), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "running");
        assert_eq!(tracker.snapshot.sample.cpu_percent, Some(18.5));
        assert_eq!(tracker.snapshot.sample.memory_valid, Some(true));
        assert_eq!(tracker.snapshot.memory_peak_observed, Some(104_857_600.0));
        // Duplicate running revision is ignored so stale timing advances.
        assert!(!accept_chromium_sample(&mut tracker, Ok(first), 1.0));
        // Lower current memory keeps observed peak.
        let second = json!({
            "root_pid": 4242,
            "status": "running",
            "revision": 8,
            "cpu_valid": true,
            "cpu_percent": 9.0,
            "memory_current": 52_428_800.0,
            "process_count": 3,
            "sample_age_seconds": 0.0
        });
        assert!(accept_chromium_sample(&mut tracker, Ok(second.clone()), 1.0));
        assert_eq!(tracker.snapshot.memory_peak_observed, Some(104_857_600.0));
        assert!(accept_chromium_sample(&mut tracker, Err(anyhow::anyhow!("owner disconnected")), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "unavailable");
        assert!(!tracker.snapshot.sample.cpu_valid);
        assert_eq!(tracker.snapshot.sample.memory_current, Some(52_428_800.0));
        assert_eq!(tracker.snapshot.memory_peak_observed, Some(104_857_600.0));
        let mut recovered = second;
        recovered["revision"] = json!(9);
        assert!(accept_chromium_sample(&mut tracker, Ok(recovered), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "running");
        assert!(tracker.snapshot.sample.cpu_valid);
        assert!(tracker.snapshot.error.is_none());
        // Missing required keys becomes unavailable.
        assert!(accept_chromium_sample(&mut tracker, Ok(json!({"status": "running"})), 1.0));
        assert_eq!(tracker.snapshot.error.as_deref(), Some("Invalid owner resource snapshot"));
        assert_eq!(tracker.snapshot.sample.memory_current, Some(52_428_800.0));
        assert_eq!(tracker.snapshot.sample.status, "unavailable");
        assert!(!tracker.snapshot.sample.cpu_valid);
        assert_eq!(parse_interval("500ms"), Some(0.5));
        assert_eq!(parse_interval("2s"), Some(2.0));
        assert_eq!(parse_interval("0.01s"), Some(0.1));
    }

    #[test]
    fn chromium_samples_preserve_partial_cpu_pause_and_resume_lifecycle() {
        let mut tracker = ChromiumTracker::new("starting", 1.0, Instant::now());
        // Partial CPU sample with helper processes (cpu_valid=false, coverage_gap=true).
        let partial = json!({
            "root_pid": 4242,
            "status": "running",
            "revision": 1,
            "cpu_valid": false,
            "coverage_gap": true,
            "cpu_percent_partial": 12.3,
            "memory_current": 104_857_600.0,
            "process_count": 4,
            "sample_age_seconds": 0.1
        });
        assert!(accept_chromium_sample(&mut tracker, Ok(partial), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "running");
        assert!(!tracker.snapshot.sample.cpu_valid);
        assert_eq!(tracker.snapshot.cpu_percent_partial, Some(12.3));
        assert_eq!(tracker.snapshot.sample.process_count, Some(4.0));
        assert_eq!(tracker.snapshot.sample.root_pid, Some(4242.0));
        assert_eq!(tracker.snapshot.sample.memory_valid, Some(true));
        assert_eq!(tracker.snapshot.interval, 1.0);

        // Next revision upgrades to valid CPU and raises peak memory.
        let running = json!({
            "root_pid": 4242,
            "status": "running",
            "revision": 2,
            "cpu_valid": true,
            "cpu_percent": 4.5,
            "cpu_percent_partial": null,
            "memory_current": 125_829_120.0,
            "process_count": 5,
            "sample_age_seconds": 0.0
        });
        assert!(accept_chromium_sample(&mut tracker, Ok(running.clone()), 1.0));
        assert!(tracker.snapshot.sample.cpu_valid);
        assert_eq!(tracker.snapshot.sample.cpu_percent, Some(4.5));
        assert_eq!(tracker.snapshot.cpu_percent_partial, None);
        assert_eq!(tracker.snapshot.memory_peak_observed, Some(125_829_120.0));

        // Paused snapshot is accepted even at the same revision and never turns stale.
        let paused = json!({
            "root_pid": 4242,
            "status": "paused",
            "revision": 2,
            "cpu_valid": false,
            "memory_current": 0.0,
            "process_count": 0,
            "sample_age_seconds": 0.0
        });
        assert!(accept_chromium_sample(&mut tracker, Ok(paused), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "paused");
        assert_eq!(tracker.snapshot.sample.memory_valid, Some(false));
        assert_eq!(tracker.snapshot.memory_peak_observed, Some(125_829_120.0));
        let paused_at = tracker.snapshot.received;
        assert!(!tracker.snapshot.stale_at(paused_at + Duration::from_secs(7)));
        assert!(tracker.snapshot.stale_in(paused_at).is_none());

        // Duplicate pre-pause running revision is ignored; a newer revision resumes live tracking.
        assert!(!accept_chromium_sample(&mut tracker, Ok(running), 1.0));
        let resumed = json!({
            "root_pid": 4242,
            "status": "running",
            "revision": 3,
            "cpu_valid": true,
            "cpu_percent": 2.0,
            "memory_current": 62_914_560.0,
            "process_count": 3,
            "sample_age_seconds": 0.0
        });
        assert!(accept_chromium_sample(&mut tracker, Ok(resumed), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "running");
        assert_eq!(tracker.snapshot.sample.memory_valid, Some(true));
        assert_eq!(tracker.snapshot.memory_peak_observed, Some(125_829_120.0));
        assert!(tracker.snapshot.stale_in(tracker.snapshot.received).is_some());

        // RPC errors mark the snapshot unavailable while retaining the error reason.
        assert!(accept_chromium_sample(&mut tracker, Err(anyhow::anyhow!("timeout")), 1.0));
        assert_eq!(tracker.snapshot.sample.status, "unavailable");
        assert!(!tracker.snapshot.sample.cpu_valid);
        assert_eq!(tracker.snapshot.error.as_deref(), Some("timeout"));
    }

    #[test]
    fn resource_pane_focus_builds_reveal_target_and_respects_monitor_handoff() {
        use super::{pending_resource_focus, resource_target_takes_focus};
        use crate::mod_panel::Routed;
        assert!(pending_resource_focus("$1", false, 4, "t4").is_err());
        let focus = pending_resource_focus("$1", true, 4, "t4").unwrap();
        assert_eq!(focus.target(), ("$1", 4, false));
        assert!(resource_target_takes_focus(true, Routed::Stayed));
        assert!(resource_target_takes_focus(true, Routed::Dropped));
        assert!(!resource_target_takes_focus(true, Routed::HandedOff(1)));
        assert!(!resource_target_takes_focus(true, Routed::Held));
        assert!(!resource_target_takes_focus(false, Routed::Stayed));
    }

    #[test]
    fn focus_pane_parses_public_key_and_creates_single_reveal_without_fit() {
        use super::{pane_id, pending_resource_focus};

        let terminal = pane_id::parse("t7").expect("public terminal address");
        let browser = pane_id::parse("c2").expect("public chromium address");
        assert_eq!(terminal, 7);
        assert_eq!(browser, pane_id::CHROMIUM_BASE + 2);
        assert_eq!(pane_id::parse("invalid"), None);

        // FocusPane(host, key="t7") uses the same non-fit PendingFocus reveal as FocusAgent.
        let focus = pending_resource_focus("$1", true, terminal, "t7").unwrap();
        assert_eq!(focus.target(), ("$1", 7, false));
        assert!(pending_resource_focus("$1", false, terminal, "t7").is_err());
    }

    #[test]
    fn a_background_servers_rows_name_it_and_windows_do_not() {
        use super::{hidden_entity, hidden_host};
        let entity = (3 << 32) | 7;
        assert_eq!(hidden_entity(hidden_host(entity)), Some(entity));
        assert!(hidden_host(entity) < 1 << 53, "exact in JavaScript");
        assert_eq!(hidden_entity(entity), None);
    }

    #[test]
    fn resource_cache_invalidates_when_language_changes() {
        use super::{Cache, Source};
        use graffitty_client_core::pane_resources::{Input, groups};

        let make_source = |language: Option<&str>, server: &str| Source {
            host: 1,
            server: server.to_owned(),
            revision: 5,
            focus: Some(3),
            partition: None,
            language: language.map(str::to_owned),
        };
        let make_groups = |title: &str| {
            groups(&[Input {
                id: "local|t3".into(),
                host: 1,
                key: "t3".into(),
                kind: "terminal".into(),
                provider: String::new(),
                app: String::new(),
                title: title.into(),
                server: String::new(),
                local: true,
                session: "1".into(),
                focused: true,
                sample: None,
                connected: Vec::new(),
            }])
        };

        let mut cache = Cache::default();
        let mut builds = 0usize;
        let first = cache.refresh(vec![make_source(Some("en-US"), "Lab")], || {
            builds += 1;
            make_groups("File viewer")
        });
        assert_eq!(builds, 1);
        assert_eq!(first[0].rows[0].title, "File viewer");

        // Same language hits cache.
        let cached = cache.refresh(vec![make_source(Some("en-US"), "Lab")], || {
            builds += 1;
            make_groups("unexpected")
        });
        assert_eq!(builds, 1);
        assert_eq!(cached[0].rows[0].title, "File viewer");

        // Language change invalidates cache even when revision, focus, and partition stay equal.
        let localized = cache.refresh(vec![make_source(Some("ko"), "Lab")], || {
            builds += 1;
            make_groups("파일 뷰어")
        });
        assert_eq!(builds, 2);
        assert_eq!(localized[0].rows[0].title, "파일 뷰어");

        // So does a renamed server.
        cache.refresh(vec![make_source(Some("ko"), "Studio")], || {
            builds += 1;
            make_groups("파일 뷰어")
        });
        assert_eq!(builds, 3);
    }

    /// Covers the pure pieces of the session-rebind
    /// monitor isolation: creating a replacement `ChromiumTracker` mints a
    /// strictly newer epoch with a clean `"starting"` snapshot, and bumping the
    /// resource revision invalidates cached `Cache::refresh` groups when samples
    /// are cleared. (Late-callback epoch/workspace rejection in
    /// `Desktop::poll_chromium_resources` and `sync_chromium_samples_into_map`
    /// requires `Context<Desktop>` or a pure production guard helper.)
    #[test]
    fn session_rebind_advances_tracker_epoch_and_invalidates_cache() {
        use super::{Cache, Source};
        use graffitty_client_core::pane_resources::{Input, groups};

        let now = Instant::now();
        let mut old_tracker = ChromiumTracker::new("starting", 1.0, now);
        let old_epoch = old_tracker.epoch;
        let live_37 = json!({
            "root_pid": 1001,
            "status": "running",
            "revision": 1,
            "cpu_valid": true,
            "cpu_percent": 37.0,
            "memory_current": 134_217_728.0,
            "process_count": 2,
            "sample_age_seconds": 0.0
        });
        assert!(accept_chromium_sample(&mut old_tracker, Ok(live_37), 1.0));
        assert_eq!(old_tracker.snapshot.sample.cpu_percent, Some(37.0));

        // Reconnect / session rebind replaces the tracker with a fresh epoch
        // and clean `"starting"` snapshot.
        let new_tracker = ChromiumTracker::new("starting", 1.0, now);
        assert!(new_tracker.epoch > old_epoch, "rebound tracker must advance epoch");
        assert_eq!(new_tracker.snapshot.sample.status, "starting");
        assert_eq!(new_tracker.snapshot.sample.cpu_percent, None);

        // Session switch clears `resource_samples` and bumps `resource_revision`,
        // forcing `Cache::refresh` to drop the previous session's 37.0% reading.
        let make_input = |sample| Input {
            id: "local|t1".into(),
            host: 1,
            key: "t1".into(),
            kind: "terminal".into(),
            provider: String::new(),
            app: String::new(),
            title: "t1".into(),
            server: String::new(),
            local: true,
            session: "1".into(),
            focused: true,
            sample,
            connected: Vec::new(),
        };
        let mut cache = Cache::default();
        let before = cache.refresh(
            vec![Source { host: 1, server: String::new(), revision: 1, focus: Some(1), partition: None, language: None }],
            || groups(&[make_input(Some(old_tracker.snapshot.live()))]),
        );
        assert_eq!(before[0].rows[0].cpu, Some(37.0));
        assert_eq!(before[0].rows[0].memory, Some(134_217_728));

        let after = cache.refresh(
            vec![Source { host: 1, server: String::new(), revision: 2, focus: Some(1), partition: None, language: None }],
            || groups(&[make_input(None)]),
        );
        assert_eq!(after[0].rows[0].cpu, None);
        assert_eq!(after[0].rows[0].memory, None);
    }
}
