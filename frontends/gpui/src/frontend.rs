//! Presentation requests: the workspace API methods the server routes to the
//! app that shows a session (tab lists, Main or Overview, pane focus, Chromium
//! selection). The server answers the shared tiling layout commands itself.
//!
//! Every request gets a reply. Nothing here waits: a request that needs the
//! server first keeps a ticket and finishes in a later poll, or answers
//! `frontend_timeout`, so a stuck request never holds up the server's queue.
use super::*;
use graffitty_workspace_core::tiling::{Rect, TabLayout};
use std::time::{Duration, Instant};

/// `frontend_inflight` limit.
const MAX_INFLIGHT: usize = 32;
/// Graffitty gives a workspace edit ten seconds to be
/// acknowledged.
const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct Frontend {
    generation: u64,
    waiting: Vec<Waiting>,
    /// Acknowledgements of registrations and replies, read and dropped.
    acks: Vec<u64>,
    /// Chromium commands still waiting for the browser host.
    commands: usize,
    /// When a pane.inspect camera move ends. inspect_pane leaves Main View for
    /// its 0.3 s tween, so tiling replies report overview until then.
    inspecting_until: Option<std::time::Instant>,
}

/// WorkspaceView._animate_inspection's tween length.
const INSPECT_SECONDS: f32 = 0.3;

struct Waiting {
    ticket: u64,
    request: u64,
    started: Instant,
    finish: Finish,
}

enum Finish {
    /// Pass the server's own answer through.
    Forward,
    /// A new Chromium: select it.
    Chromium,
    /// A directional move: focus the pane the navigator chose.
    Navigate { tab: u64, origin: u64 },
}

enum Answer {
    Now(Value),
    Later(u64, Finish),
    /// A task replies once the browser host answers.
    Detached,
}

fn error(code: &str, message: impl Into<String>) -> Value {
    json!({"error":{"code":code,"message":message.into()}})
}

fn result(value: Value) -> Value {
    json!({"result":value})
}

/// A server reply as the API answers it: its result or its error, nothing else.
fn passed_through(reply: &Value) -> Value {
    if reply.get("error").is_some_and(|e| !e.is_null()) {
        json!({"error":reply["error"]})
    } else {
        result(reply["result"].clone())
    }
}

/// The tiled pane `direction` of `focused` in the tab's main area.
pub(super) fn focus_target(layout: &TabLayout, area: Rect, focused: &str, direction: &str) -> Result<String, Value> {
    if !["left", "right", "up", "down"].contains(&direction) {
        return Err(error("invalid_params", "Expected left, right, up or down"));
    }
    if !layout.enabled {
        return Err(error("not_tiled", "Use tiling layout tiles first"));
    }
    let mut layout = layout.clone();
    layout.focused = focused.to_owned();
    layout.direction("focus", direction, area)
        .map_err(|_| error("no_neighbor", "No tiled pane in that direction"))?;
    Ok(layout.focused)
}

fn chromium_native_visible(meta: &Value) -> bool {
    meta["state"]["nativeVisible"] == true
}

fn chromium_exited(meta: &Value) -> bool {
    meta["state"]["pid"].as_i64().unwrap_or(-1) <= 0
}

/// Resolve `params["chromium"]` (an explicit `cN` or a positional `:T.P` / `@ID.P`
/// address) to a Chromium pane ID owned by `session`.
///
/// 383-392`: positional targets resolve through this window's tabs first,
/// non-Chromium targets fail with `invalid_target`, missing panes fail with
/// `not_found`, and panes owned by another workspace fail with `forbidden`.
fn resolve_chromium_target(
    raw: Option<&str>,
    resolve_positional: impl FnOnce(&str) -> Option<String>,
    owner_of: impl FnOnce(u64) -> Option<u64>,
    session: u64,
) -> Result<(u64, u64), Value> {
    let Some(raw) = raw else {
        return Err(error("invalid_target", "Explicit cN required"));
    };
    let key = if raw.starts_with(':') || raw.starts_with('@') {
        resolve_positional(raw).ok_or_else(|| {
            error(
                "invalid_target",
                format!("Unknown pane target: {raw}{}", target_hint(raw)),
            )
        })?
    } else {
        raw.to_owned()
    };
    let Some(id) = Some(key.as_str())
        .filter(|k| k.starts_with('c'))
        .and_then(pane_id::parse)
    else {
        return Err(error("invalid_target", "Explicit cN required"));
    };
    let Some(owner) = owner_of(id) else {
        return Err(error("not_found", "Chromium no longer exists"));
    };
    if owner != session {
        return Err(error("forbidden", "Chromium belongs to another workspace"));
    }
    Ok((id, owner))
}

/// Resolve the tab caption shown in UI strips and returned by `tab.list`:
/// a pinned tab name, else the focused pane's localized heading (never a pane-only `.N (key)`).
fn resolve_tab_caption(
    tab: u64,
    pinned: bool,
    active_tab: Option<u64>,
    active_pane: Option<u64>,
    layout_focused: Option<&str>,
    metadata: &BTreeMap<u64, Value>,
    titles: &BTreeMap<u64, String>,
    translate: impl FnOnce(&str) -> String,
) -> String {
    let focused = (!pinned)
        .then(|| {
            active_pane
                .filter(|_| active_tab == Some(tab))
                .or_else(|| pane_id::parse(layout_focused?))
                .and_then(|id| {
                    let meta = metadata.get(&id)?;
                    Some(pane_header::heading(meta, &pane_id::address(id), translate).into_owned())
                })
                .filter(|s| !s.is_empty())
        })
        .flatten();
    focused.or_else(|| titles.get(&tab).cloned()).unwrap_or_default()
}

impl Desktop {
    /// Offer to answer presentation requests for this session.
    pub(super) fn register_frontend(&mut self) -> Result<()> {
        if self.connection.client.is_remote() || self.workspace.is_empty() { return Ok(()) }
        // The server cancels the old activation's requests itself.
        for waiting in std::mem::take(&mut self.frontend.waiting) {
            self.connection.client.cancel_request(waiting.request);
        }
        self.frontend.generation += 1;
        let ticket = self.connection.client.request_async(
            json!({"type":"frontend_register","generation":self.frontend.generation}))?;
        self.frontend.acks.push(ticket);
        Ok(())
    }

    pub(super) fn frontend_request(&mut self, message: &Value, cx: &mut Context<Self>) -> Result<()> {
        if message["generation"].as_u64() != Some(self.frontend.generation) { return Ok(()) }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
        if message["expires_unix_ms"].as_u64().is_none_or(|at| u128::from(at) <= now) { return Ok(()) }
        let Some(ticket) = message["ticket"].as_u64() else { return Ok(()) };
        let answer = if self.frontend.waiting.len() + self.frontend.commands >= MAX_INFLIGHT {
            Answer::Now(error("frontend_busy", "Too many pending presentation requests"))
        } else {
            let session = message["session"].as_u64().unwrap_or_default();
            let method = message["method"].as_str().unwrap_or_default();
            let params = if message["params"].is_object() { message["params"].clone() } else { json!({}) };
            self.dispatch_frontend(ticket, session, method, &params, cx)
                .unwrap_or_else(|e| Answer::Now(error("frontend_error", e.to_string())))
        };
        match answer {
            Answer::Now(response) => self.frontend_reply(ticket, response),
            Answer::Later(request, finish) => {
                self.frontend.waiting.push(Waiting { ticket, request, started: Instant::now(), finish });
                Ok(())
            }
            Answer::Detached => Ok(()),
        }
    }

    fn frontend_reply(&mut self, ticket: u64, response: Value) -> Result<()> {
        let ack = self.connection.client.request_async(
            json!({"type":"frontend_reply","ticket":ticket,"response":response}))?;
        self.frontend.acks.push(ack);
        Ok(())
    }

    /// Finish requests whose server work completed; time out the rest.
    pub(super) fn poll_frontend(&mut self) -> Result<bool> {
        let client = &mut self.connection.client;
        self.frontend.acks.retain(|ack| client.take_reply_message(*ack).is_none());
        let mut changed = false;
        for waiting in std::mem::take(&mut self.frontend.waiting) {
            let Some(reply) = self.connection.client.take_reply_message(waiting.request) else {
                if waiting.started.elapsed() >= DEADLINE {
                    self.connection.client.cancel_request(waiting.request);
                    self.frontend_reply(waiting.ticket, error("frontend_timeout", "Workspace edit was not acknowledged"))?;
                } else {
                    self.frontend.waiting.push(waiting);
                }
                continue;
            };
            changed = true;
            let response = self.finish_frontend(waiting.finish, &reply)?;
            self.frontend_reply(waiting.ticket, response)?;
        }
        Ok(changed)
    }

    fn finish_frontend(&mut self, finish: Finish, reply: &Value) -> Result<Value> {
        if reply["type"] == "error" {
            let error = reply.get("error").filter(|e| e.is_object()).cloned()
                .unwrap_or_else(|| json!({"code":"remote_error","message":reply["message"]}));
            return Ok(json!({"error":error}));
        }
        Ok(match finish {
            Finish::Forward => passed_through(reply),
            Finish::Chromium => {
                if let Some(id) = reply["result"]["chromium"].as_str().and_then(pane_id::parse) {
                    // The pane joins the layout with the next topology.
                    self.mod_focus = Some(crate::mod_panel::PendingFocus::new(&self.workspace, id, false));
                    self.apply_mod_focus()?;
                }
                passed_through(reply)
            }
            Finish::Navigate { tab, origin } => {
                let moved = reply["result"]["outcome"] == "moved";
                let destination = reply["result"]["destination"].as_str().and_then(pane_id::parse)
                    .filter(|_| moved && self.tab == Some(tab) && self.pane == Some(origin));
                if let Some(id) = destination {
                    self.pane = Some(id);
                    self.request_pane_focus(id)?;
                }
                let pane = self.pane.map(pane_id::address).unwrap_or_default();
                result(json!({"outcome":if destination.is_some() {"moved"} else {"edge"},"pane":pane}))
            }
        })
    }

    /// `WorkspaceView.is_overview`: Overview, or zoomed out below 95% of
    /// Main, as while a camera move passes through a wider view.
    pub(super) fn overview_shown(&self) -> bool {
        !self.frames_main()
            || self.zoomed_out.get()
            || self.frontend.inspecting_until.is_some_and(|end| std::time::Instant::now() < end)
    }

    pub(super) fn tab_of(&self, key: &str) -> Option<u64> {
        self.state.layout.tabs.iter().find(|(_, l)| l.window(key).is_some()).map(|(id, _)| *id)
    }

    /// `PaneTargets.resolve_tab`: `@ID` or `:N`, this window's Nth tab.
    fn resolve_tab(&self, target: &str) -> Option<u64> {
        if let Some(id) = target.strip_prefix('@').and_then(number) {
            let id = id as u64;
            return self.state.layout.tabs.contains_key(&id).then_some(id);
        }
        let index = target.strip_prefix(':').and_then(number)?.checked_sub(1)?;
        self.visible_tabs().get(index).copied()
    }

    /// `PaneTargets.resolve` for this window: `tN`, `cN`, or `:T.P` /
    /// `@ID.P`, the Pth numbered pane of a tab (from 1, as tmux with
    /// pane-base-index 1).
    fn resolve_target(&self, target: &str) -> Option<String> {
        if pane_id::parse(target).is_some() {
            return self.tab_of(target).map(|_| target.to_owned());
        }
        let (tab, position) = target.split_once('.').filter(|(_, p)| !p.contains('.'))?;
        let tab = self.resolve_tab(tab)?;
        let index = number(position)?.checked_sub(1)?;
        self.state.layout.tabs[&tab].numbered_keys().get(index).cloned()
    }

    /// Select the pane's tab and the pane.
    pub(super) fn reveal(&mut self, id: u64) -> Result<()> {
        let Some(tab) = self.tab_of(&pane_id::address(id)) else { return Ok(()) };
        self.select(Some(tab))?;
        if self.pane != Some(id) { self.composition = Default::default(); }
        self.pane = Some(id);
        self.pending_reveal = Some(id);
        self.view_state.clear_instant_reveal();
        self.request_pane_focus(id)
    }

    /// The tab caption the strip shows: a pinned name, else the focused pane's title.
    pub(super) fn tab_caption(&self, tab: u64) -> String {
        resolve_tab_caption(
            tab,
            self.pinned_tabs.contains(&tab),
            self.tab,
            self.pane,
            self.state.layout.tabs.get(&tab).map(|layout| layout.focused.as_str()),
            &self.metadata,
            &self.titles,
            |name| self.label(name),
        )
    }

    fn chromium_info(&self, id: u64) -> Value {
        let meta = self.metadata.get(&id).cloned().unwrap_or_default();
        json!({"chromium":pane_id::address(id),"surface":id,"pane":pane_id::address(id),
            "tab_id":meta["owner"],"native_visible":chromium_native_visible(&meta),
            "profile":meta["state"]["profile"],
            "temporary_profile":meta["state"]["temporaryProfile"],
            "exited":chromium_exited(&meta)})
    }

    fn rpc(&mut self, session: u64, method: &str, params: Value) -> Result<u64> {
        self.connection.client.request_async(json!({"type":"rpc","session":session,"method":method,"params":params}))
    }

    fn dispatch_frontend(&mut self, ticket: u64, session: u64, method: &str, params: &Value, cx: &mut Context<Self>) -> Result<Answer> {
        let caller = pane_id::address(session);
        let Some(calling_tab) = self.tab_of(&caller) else {
            return Ok(Answer::Now(error("workspace_closed", "Workspace no longer exists")));
        };
        Ok(Answer::Now(match method {
            "identify" => result(json!({"tab_id":session,"terminal":caller,"pane":caller,
                "tab":format!("@{calling_tab}"),"api_version":1})),
            "tab.list" => {
                let tabs: Vec<_> = self.visible_tabs().iter().enumerate().map(|(i, &tab)| {
                    let layout = &self.state.layout.tabs[&tab];
                    json!({"position":i + 1,"id":tab,"tab":format!("@{tab}"),"title":self.tab_caption(tab),
                        "pinned":self.pinned_tabs.contains(&tab),"active":self.tab == Some(tab),
                        "windows":layout.windows.len(),
                        "pid":self.metadata.get(&tab).and_then(|m| m["pid"].as_i64()).unwrap_or(-1),
                        "self":tab == calling_tab})
                }).collect();
                result(json!({"tabs":tabs}))
            }
            "window.set_title" => {
                let request = self.rpc(session, method, params.clone())?;
                return Ok(Answer::Later(request, Finish::Forward));
            }
            "tab.set_title" => {
                let mut params = params.clone();
                // Positions are this window's visible order.
                let target = if let Some(position) = params["position"].as_u64() {
                    let tabs = self.visible_tabs();
                    match position.checked_sub(1).and_then(|i| tabs.get(i as usize)) {
                        Some(tab) => Some(*tab),
                        None => return Ok(Answer::Now(error("no_tab", format!("This window has {} tabs", tabs.len())))),
                    }
                } else if let Some(target) = params["target"].as_str() {
                    match self.resolve_tab(target) {
                        Some(tab) => Some(tab),
                        None => return Ok(Answer::Now(error("no_tab", "Unknown tab target"))),
                    }
                } else {
                    None
                };
                if let (Some(tab), Some(object)) = (target, params.as_object_mut()) {
                    object.remove("position");
                    object.remove("target");
                    object.insert("id".into(), json!(tab));
                }
                let request = self.rpc(session, method, params)?;
                return Ok(Answer::Later(request, Finish::Forward));
            }
            "pane.inspect" => {
                let Some(key) = params["target"].as_str().and_then(|t| self.resolve_target(t)) else {
                    return Ok(Answer::Now(error("invalid_target", "Choose a terminal pane")));
                };
                let id = pane_id::parse(&key).unwrap_or_default();
                self.reveal(id)?;
                if self.framing != framing::FrameMode::Pane(id) { self.fit_view(framing::FrameMode::Pane(id))?; }
                self.frontend.inspecting_until = Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(INSPECT_SECONDS));
                // Graffitty raises its window to show the pane.
                let window = self.host_window;
                cx.defer(move |cx| { let _ = window.update(cx, |_, w, _| w.activate_window()); });
                result(json!({"pane":key,"fitted":true}))
            }
            "navigator.focus" => return self.navigator_focus(session, calling_tab, params),
            "surface.list" | "chromium.list" => {
                let mut surfaces = vec![];
                if method == "surface.list" && session < pane_id::CHROMIUM_BASE {
                    surfaces.push(json!({"id":caller,"kind":"terminal","pane":caller,"tab_id":session}));
                }
                for (&id, meta) in &self.metadata {
                    if id >= pane_id::CHROMIUM_BASE
                        && meta["owner"].as_u64() == Some(session)
                    {
                        let key = pane_id::address(id);
                        surfaces.push(json!({"id":key,"pane":key,"chromium_id":id,"kind":"chromium","tab_id":session,
                            "native_visible":chromium_native_visible(meta),
                            "exited":chromium_exited(meta)}));
                    }
                }
                result(json!({"tab_id":session,"surfaces":surfaces}))
            }
            "chromium.create" => {
                let url = params["url"].as_str().unwrap_or("about:blank");
                if url != "about:blank" && !url.starts_with("http://") && !url.starts_with("https://") {
                    return Ok(Answer::Now(error("invalid_url", "Use http(s) or about:blank")));
                }
                #[cfg(target_os = "windows")]
                let mut params = params.clone();
                #[cfg(not(target_os = "windows"))]
                let params = params.clone();
                #[cfg(target_os = "windows")]
                if !self.connection.client.is_remote()
                    && let Some(luid) = self.gpu.adapter_luid()
                {
                    params["adapter_luid"] = json!(luid);
                }
                let request = self.rpc(session, method, params)?;
                return Ok(Answer::Later(request, Finish::Chromium));
            }
            "chromium.select" | "chromium.present" => {
                let (id, owner) = match resolve_chromium_target(
                    params["chromium"].as_str(),
                    |target| self.resolve_target(target),
                    |id| self.metadata.get(&id).and_then(|meta| meta["owner"].as_u64()),
                    session,
                ) {
                    Ok(resolved) => resolved,
                    Err(response) => return Ok(Answer::Now(response)),
                };
                if method == "chromium.present" {
                    let action = match params["mode"].as_str() {
                        Some("native") => "chrome-native",
                        Some("embedded") => "chrome-world",
                        _ => return Ok(Answer::Now(error("invalid_params", "mode must be native or embedded"))),
                    };
                    #[cfg(target_os = "windows")]
                    if action == "chrome-native"
                        && let Some(pid) = self.metadata.get(&id)
                            .and_then(|meta| meta["state"]["pid"].as_i64())
                            .and_then(|p| u32::try_from(p).ok())
                            .filter(|&p| p > 0)
                    {
                        unsafe {
                            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(pid);
                        }
                    }
                    return self.chromium_request(ticket, owner, id, action, cx);
                } else {
                    self.reveal(id)?;
                    result(self.chromium_info(id))
                }
            }
            tiling if tiling.starts_with("tiling.") => return self.tiling_request(calling_tab, &tiling["tiling.".len()..], params),
            _ => error("unknown_method", format!("Unknown presentation method {method}")),
        }))
    }

    /// `RemoteChromiumSession.request`: start a browser command, then ask for
    /// its result every 25 ms for up to 20 s.
    fn chromium_request(&mut self, ticket: u64, owner: u64, id: u64, action: &str, cx: &mut Context<Self>) -> Result<Answer> {
        let target = pane_id::address(id);
        let mut request = self.rpc(owner, "chromium.command", json!({"chromium":target,"action":action,"args":{}}))?;
        let generation = self.frontend.generation;
        let connection = self.connection_generation;
        self.frontend.commands += 1;
        cx.spawn(async move |ui, cx| {
            let started = Instant::now();
            let mut job: Option<u64> = None;
            loop {
                cx.background_executor().timer(Duration::from_millis(25)).await;
                let step = ui.update(cx, |ui, _| -> Option<Value> {
                    if connection != ui.connection_generation { return Some(Value::Null); }
                    let client = &mut ui.connection.client;
                    if ui.frontend.generation != generation {
                        client.cancel_request(request);
                        return Some(Value::Null);
                    }
                    if started.elapsed() > Duration::from_secs(20) {
                        client.cancel_request(request);
                        return Some(error("chromium_timeout", "Remote chromium request timed out"));
                    }
                    let reply = client.take_reply_message(request)?;
                    if reply["type"] == "error" {
                        return Some(json!({"error":reply.get("error").filter(|e| e.is_object()).cloned()
                            .unwrap_or_else(|| json!({"code":"remote_error","message":reply["message"]}))}));
                    }
                    let stored = &reply["result"];
                    if job.is_none() {
                        job = stored["ticket"].as_u64();
                        if job.is_none() { return Some(error("remote_error", "Missing Chromium ticket")); }
                    } else if stored.is_object() {
                        return Some(if stored.get("result").is_some() != stored.get("error").is_some() {
                            stored.clone()
                        } else {
                            result(stored.clone())
                        });
                    }
                    match ui.rpc(owner, "chromium.result", json!({"chromium":target,"ticket":job})) {
                        Ok(next) => { request = next; None }
                        Err(e) => Some(error("remote_error", e.to_string())),
                    }
                });
                match step {
                    Ok(None) => continue,
                    Ok(Some(response)) => {
                        let _ = ui.update(cx, |ui, cx| {
                            if connection != ui.connection_generation { return; }
                            ui.frontend.commands -= 1;
                            if !response.is_null() {
                                let sent = ui.frontend_reply(ticket, response);
                                ui.result(sent, cx);
                            }
                        });
                        break;
                    }
                    Err(_) => break,
                }
            }
        }).detach();
        Ok(Answer::Detached)
    }

    fn navigator_focus(&mut self, session: u64, calling_tab: u64, params: &Value) -> Result<Answer> {
        let direction = params["direction"].as_str().unwrap_or_default();
        if params.get("direction").is_some() && !["left", "down", "up", "right"].contains(&direction) {
            return Ok(Answer::Now(error("invalid_params", "Expected left, down, up or right")));
        }
        let mut source = session;
        if let Some(target) = params.get("target") {
            let Some(target) = target.as_str() else {
                return Ok(Answer::Now(error("invalid_params", "Expected a pane target string")));
            };
            let Some(key) = self.resolve_target(target) else {
                return Ok(Answer::Now(error("invalid_target", format!("Unknown pane target{}", target_hint(target)))));
            };
            source = pane_id::parse(&key).unwrap_or(session);
        } else if !direction.is_empty() {
            // Untargeted navigation comes from a keypress; drop stale ones.
            if self.tab != Some(calling_tab) {
                return Ok(Answer::Now(error("inactive_tab", "Select the calling tab first")));
            }
            if self.pane != Some(session) {
                let pane = self.pane.map(pane_id::address).unwrap_or_default();
                return Ok(Answer::Now(result(json!({"outcome":"canceled","pane":pane}))));
            }
        }
        let previous = self.pane;
        if direction.is_empty() {
            self.reveal(source)?;
            let pane = pane_id::address(source);
            return Ok(Answer::Now(result(json!({"outcome":if previous == Some(source) {"edge"} else {"moved"},"pane":pane}))));
        }
        let key = pane_id::address(source);
        if !self.pane_rects.contains_key(&key) {
            return Ok(Answer::Now(result(json!({"outcome":"edge","pane":key}))));
        }
        let request = self.rpc(session, "navigator.select", json!({"direction":direction,
            "context":{"origin":key,"rects":self.navigation_rects()}}))?;
        Ok(Answer::Later(request, Finish::Navigate { tab: calling_tab, origin: source }))
    }

    /// `tiling.view` and `tiling.focus` change this window's view.
    fn tiling_request(&mut self, tab: u64, verb: &str, params: &Value) -> Result<Answer> {
        if self.tab != Some(tab) {
            return Ok(Answer::Now(error("inactive_tab", "Select the calling tab first")));
        }
        let view = match verb {
            "view" => {
                let target = match params["mode"].as_str() {
                    Some("main") => framing::FrameMode::Main,
                    Some("overview") => framing::FrameMode::Overview,
                    _ => return Ok(Answer::Now(error("invalid_params", "Expected main or overview"))),
                };
                if self.framing != target { self.fit_view(target)?; }
                target == framing::FrameMode::Overview
            }
            // The pane `tiling.new-window` created from this window's terminal.
            "focus" if params["pane"].is_string() => {
                let Some(id) = params["pane"].as_str().and_then(pane_id::parse) else {
                    return Ok(Answer::Now(error("invalid_params", "Expected a pane address")));
                };
                if self.state.layout.tabs[&tab].window(&pane_id::address(id)).is_some() {
                    self.pane = Some(id);
                    self.request_pane_focus(id)?;
                } else {
                    // Its topology is still on the way.
                    self.regroup_focus = Some((u64::MAX, tab, id));
                }
                self.overview_shown()
            }
            "focus" => {
                let layout = &self.state.layout.tabs[&tab];
                let focused = self.pane.map(pane_id::address).filter(|key| layout.window(key).is_some())
                    .unwrap_or_else(|| layout.focused.clone());
                let direction = params["direction"].as_str().unwrap_or_default();
                let target = match focus_target(layout, self.state.tabs[&tab].area, &focused, direction) {
                    Ok(target) => target,
                    Err(response) => return Ok(Answer::Now(response)),
                };
                if let Some(id) = pane_id::parse(&target) {
                    self.pane = Some(id);
                    self.request_pane_focus(id)?;
                }
                self.overview_shown()
            }
            _ => return Ok(Answer::Now(error("unknown_method", "Unknown tiling command"))),
        };
        let focused = self.pane.map(pane_id::address).unwrap_or_default();
        Ok(Answer::Now(result(json!({"tab":tab,"focused":focused,"view":if view {"overview"} else {"main"}}))))
    }
}

/// PaneTargets.number: a plain decimal without sign or leading zeros.
fn number(text: &str) -> Option<usize> {
    let value: usize = text.parse().ok()?;
    (value.to_string() == text).then_some(value)
}

/// PaneTargets.hint: why a positional target can never match.
fn target_hint(target: &str) -> &'static str {
    if (target.starts_with(':') || target.starts_with('@')) && target.ends_with(".0") {
        " (pane numbers start at 1)"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's `test` attribute would shadow the standard one.
    use super::{
        chromium_exited, chromium_native_visible, focus_target, number, passed_through,
        resolve_chromium_target, resolve_tab_caption, target_hint,
    };

    #[test]
    fn positions_are_plain_numbers_and_zero_panes_get_a_hint() {
        assert_eq!(number("12"), Some(12));
        assert_eq!(number("0"), Some(0));
        for bad in ["", "01", "+1", "-1", "1.0", " 1"] {
            assert_eq!(number(bad), None, "{bad}");
        }
        assert_eq!(target_hint(":1.0"), " (pane numbers start at 1)");
        assert_eq!(target_hint("@4.0"), " (pane numbers start at 1)");
        assert_eq!(target_hint(":1.2"), "");
        assert_eq!(target_hint("t0"), "");
    }
    use graffitty_workspace_core::tiling::{Axis, Node, Rect, TabLayout, Window};
    use serde_json::Value;

    const AREA: Rect = [0., 0., 800., 400.];

    fn two_tiles() -> TabLayout {
        TabLayout {
            enabled: true,
            focused: "t2".into(),
            windows: vec![Window::new("t1", AREA), Window::new("t2", AREA)],
            tiles: Some(Node::branch(Axis::Vertical, vec![Node::leaf("t1"), Node::leaf("t2")])),
            ..Default::default()
        }
    }

    fn focus(layout: &TabLayout, from: &str, direction: &str) -> Result<String, String> {
        focus_target(layout, AREA, from, direction).map_err(|e| e["error"]["code"].as_str().unwrap().to_owned())
    }

    #[test]
    fn focus_moves_from_this_windows_pane_without_editing_the_layout() {
        let layout = two_tiles();
        assert_eq!(focus(&layout, "t2", "up"), Ok("t1".into()));
        assert_eq!(focus(&layout, "t1", "down"), Ok("t2".into()));
        assert_eq!(layout, two_tiles());
    }

    #[test]
    fn tiling_errors_use_references_codes() {
        let mut layout = two_tiles();
        assert_eq!(focus(&layout, "t2", "left"), Err("no_neighbor".into()));
        assert_eq!(focus(&layout, "t2", "north"), Err("invalid_params".into()));
        layout.enabled = false;
        assert_eq!(focus(&layout, "t2", "up"), Err("not_tiled".into()));
    }

    #[test]
    fn server_errors_pass_through_unchanged() {
        let ok: Value = serde_json::from_str(r#"{"type":"ack","request":3,"result":{"id":1}}"#).unwrap();
        let failed: Value = serde_json::from_str(r#"{"type":"error","error":{"code":"x","message":"m"}}"#).unwrap();
        assert_eq!(passed_through(&ok).to_string(), r#"{"result":{"id":1}}"#);
        assert_eq!(passed_through(&failed).to_string(), r#"{"error":{"code":"x","message":"m"}}"#);
    }

    #[test]
    fn chromium_status_reads_native_visible_and_pid() {
        let running: Value = serde_json::json!({"state":{"pid":4242,"nativeVisible":true}});
        assert!(chromium_native_visible(&running));
        assert!(!chromium_exited(&running));

        let stopped: Value = serde_json::json!({"state":{"pid":0,"nativeVisible":false}});
        assert!(!chromium_native_visible(&stopped));
        assert!(chromium_exited(&stopped));

        let missing: Value = serde_json::json!({"state":{}});
        assert!(!chromium_native_visible(&missing));
        assert!(chromium_exited(&missing));
    }

    #[test]
    fn chromium_target_resolves_positional_and_explicit_addresses() {
        use graffitty_protocol::pane_id;
        let own = pane_id::parse("c1").unwrap();
        let other = pane_id::parse("c2").unwrap();
        let resolve = |target: &str| match target {
            ":1.1" => Some("t1".to_owned()),
            ":1.2" => Some("c1".to_owned()),
            "@10.2" => Some("c2".to_owned()),
            _ => None,
        };
        let owner_of = |id: u64| match id {
            x if x == own => Some(1),
            x if x == other => Some(2),
            _ => None,
        };

        assert_eq!(resolve_chromium_target(Some("c1"), resolve, owner_of, 1), Ok((own, 1)));
        assert_eq!(resolve_chromium_target(Some(":1.2"), resolve, owner_of, 1), Ok((own, 1)));
        assert_eq!(resolve_chromium_target(Some("@10.2"), resolve, owner_of, 2), Ok((other, 2)));

        // Cross-workspace access is rejected for both explicit and positional addresses.
        let cross_pos = resolve_chromium_target(Some("@10.2"), resolve, owner_of, 1).unwrap_err();
        assert_eq!(cross_pos["error"]["code"], "forbidden");
        let cross_direct = resolve_chromium_target(Some("c2"), resolve, owner_of, 1).unwrap_err();
        assert_eq!(cross_direct["error"]["code"], "forbidden");

        // Positional address resolving to a terminal pane is rejected.
        let term = resolve_chromium_target(Some(":1.1"), resolve, owner_of, 1).unwrap_err();
        assert_eq!(term["error"]["code"], "invalid_target");
        assert_eq!(term["error"]["message"], "Explicit cN required");

        // Unknown positional target includes the pane-index hint when ending in `.0`.
        let zero = resolve_chromium_target(Some(":1.0"), resolve, owner_of, 1).unwrap_err();
        assert_eq!(zero["error"]["code"], "invalid_target");
        assert!(zero["error"]["message"].as_str().unwrap().contains("pane numbers start at 1"));

        // Missing explicit Chromium returns not_found; missing/non-Chromium returns invalid_target.
        let missing = resolve_chromium_target(Some("c99"), resolve, owner_of, 1).unwrap_err();
        assert_eq!(missing["error"]["code"], "not_found");
        let empty = resolve_chromium_target(None, resolve, owner_of, 1).unwrap_err();
        assert_eq!(empty["error"]["code"], "invalid_target");
    }

    #[test]
    fn tab_caption_localizes_builtin_titles_without_pane_ordinals() {
        use serde_json::json;
        use std::collections::BTreeMap;

        let ko = |name: &str| graffitty_client_core::localization::text("ko", name).into_owned();
        let mut metadata = BTreeMap::new();
        metadata.insert(
            7,
            json!({
                "tab": 10,
                "title": "t7",
                "title_is_fallback": true,
                "pinned_title": "",
                "builtin_title": "",
            }),
        );
        metadata.insert(
            3,
            json!({
                "tab": 10,
                "title": "File viewer",
                "title_is_fallback": false,
                "pinned_title": "",
                "builtin_title": "File viewer",
            }),
        );
        metadata.insert(
            4,
            json!({
                "tab": 10,
                "title": "File viewer",
                "title_is_fallback": false,
                "pinned_title": "File viewer",
                "builtin_title": "File viewer",
            }),
        );
        let mut titles = BTreeMap::new();
        titles.insert(10, "Build".to_owned());

        // Fallback focused pane keeps its plain pane address for tabs and tab.list (never `.2 (t7)`).
        assert_eq!(
            resolve_tab_caption(10, false, Some(10), Some(7), Some("t3"), &metadata, &titles, ko),
            "t7",
        );
        // Builtin pane title localizes for UI captions while pinned titles with the same words stay literal.
        assert_eq!(
            resolve_tab_caption(10, false, Some(10), Some(3), Some("t7"), &metadata, &titles, ko),
            "파일 뷰어",
        );
        assert_eq!(
            resolve_tab_caption(10, false, Some(10), Some(4), Some("t7"), &metadata, &titles, ko),
            "File viewer",
        );
        // Inactive tab follows layout.focused, pinned tab keeps its tab title, missing pane falls back to titles.
        assert_eq!(
            resolve_tab_caption(10, false, Some(20), Some(7), Some("t3"), &metadata, &titles, ko),
            "파일 뷰어",
        );
        assert_eq!(
            resolve_tab_caption(10, true, Some(10), Some(3), Some("t3"), &metadata, &titles, ko),
            "Build",
        );
        assert_eq!(
            resolve_tab_caption(10, false, Some(20), None, Some("t99"), &metadata, &titles, ko),
            "Build",
        );
    }
}
