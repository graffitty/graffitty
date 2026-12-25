use super::*;
use std::time::Duration;

#[derive(Clone)]
pub(super) struct Machine {
    pub(super) label: String,
    hostname: String,
    pub(super) descriptor: PathBuf,
    pub(super) local: bool,
    pub(super) handle: Option<WindowHandle<Desktop>>,
    generation: u64,
}

/// Mobile lists only remote servers; desktop also lists This Computer.
fn listed(local: bool) -> bool {
    !(local && cfg!(any(target_os = "ios", target_os = "android")))
}

/// Keeps cached checkpoint history only while a lost window is actively
/// retrying; hides it from menus until reconnected, and drops the cache once
/// recovery stops or the window closes.
fn retain_cache(server_lost: bool, reconnecting: bool, local: bool) -> bool {
    server_lost && reconnecting && listed(local)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestRoute<H> {
    Window(H),
    LocalDirect,
}

/// Resolves which live route should carry a request for `descriptor`.
/// Keeps the cached window handle while it is still connected to the same
/// server; otherwise re-resolves from the current connected machines for
/// the exact same `descriptor` (another live window, or `LocalDirect` on
/// desktop for `This Computer`). Never falls back to another server.
fn resolve_route<'a, H: Copy>(
    descriptor: &Path,
    local: bool,
    cached: Option<H>,
    cached_usable: bool,
    live: impl IntoIterator<Item = (&'a Path, bool, Option<H>)>,
    local_direct_allowed: bool,
) -> Option<RequestRoute<H>> {
    match cached {
        None => (local && local_direct_allowed).then_some(RequestRoute::LocalDirect),
        Some(handle) if cached_usable => Some(RequestRoute::Window(handle)),
        Some(_) => {
            let (_, candidate_local, candidate_handle) = live
                .into_iter()
                .find(|(candidate_descriptor, _, _)| *candidate_descriptor == descriptor)?;
            match candidate_handle {
                Some(handle) => Some(RequestRoute::Window(handle)),
                None => (candidate_local && local_direct_allowed)
                    .then_some(RequestRoute::LocalDirect),
            }
        }
    }
}

impl Machine {
    fn connected(ui: &Desktop) -> Option<Self> {
        let local = !ui.connection.client.is_remote();
        if ui.messages.server_lost() || !listed(local) {
            return None;
        }
        Some(Self {
            hostname: ui.resource_server.clone(),
            label: if local {
                ui.label("This Computer")
            } else {
                ui.remote_label()
            },
            descriptor: ui.connection.descriptor.clone(),
            local,
            handle: ui.host_window.downcast::<Desktop>(),
            generation: ui.connection_generation,
        })
    }

    /// The window and connection a reply belongs to. A change means a
    /// reconnect or another window, so earlier requests are stale.
    pub(super) fn connection(&self) -> Option<(u64, u64)> {
        self.handle
            .map(|handle| (handle.window_id().as_u64(), self.generation))
    }

    /// The desktop on this server: the one its window shows, or one kept
    /// behind another server.
    pub(super) fn desktop(&self, cx: &App) -> Option<Entity<Desktop>> {
        self.handle
            .filter(|handle| handle.try_read(cx).is_some_and(|ui| ui.connection.descriptor == self.descriptor))
            .and_then(|handle| handle.entity(cx).ok())
            .or_else(|| background_servers::at(&self.descriptor, cx))
    }

    /// Servers of open windows temporarily retrying a lost connection. Their
    /// cached history stays preserved in memory until reconnect succeeds,
    /// recovery stops, or the window closes, while hidden from menus.
    pub(super) fn waiting(cx: &App) -> Vec<PathBuf> {
        cx.windows()
            .into_iter()
            .filter_map(|w| w.downcast::<Desktop>()?.try_read(cx))
            .chain(background_servers::all(cx))
            .filter(|ui| {
                retain_cache(
                    ui.messages.server_lost(),
                    ui.reconnecting,
                    !ui.connection.client.is_remote(),
                )
            })
            .map(|ui| ui.connection.descriptor.clone())
            .collect()
    }

    pub(super) fn all(current: Option<&Desktop>, cx: &App) -> Vec<Self> {
        let others = cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<Desktop>())
            .filter(|w| current.is_none_or(|ui| w.window_id() != ui.host_window.window_id()))
            .filter_map(|w| Self::connected(w.try_read(cx)?))
            .chain(background_servers::all(cx).filter_map(Self::connected));
        let mut machines = Vec::new();
        for machine in current.and_then(Self::connected).into_iter().chain(others) {
            if !machines
                .iter()
                .any(|m: &Self| m.descriptor == machine.descriptor)
            {
                machines.push(machine);
            }
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if !machines.iter().any(|m| m.local)
            && let Ok(descriptor) = local_descriptor()
        {
            machines.push(Self {
                label: "This Computer".into(),
                hostname: String::new(),
                descriptor,
                local: true,
                handle: None,
                generation: 0,
            });
        }
        machines.sort_by(|a, b| {
            b.local
                .cmp(&a.local)
                .then(a.label.cmp(&b.label))
                .then(a.descriptor.cmp(&b.descriptor))
        });
        machines
    }

    /// Asks this machine's server. This Computer without an open window is
    /// asked over its own short connection, so the server does every save.
    /// If the cached window handle closed or disconnected, re-resolves once
    /// against live connections for the exact same server descriptor.
    pub(super) async fn request(&self, value: Value, cx: &mut gpui::AsyncApp) -> Result<Value> {
        let timeout = request_timeout(&value);
        let route = cx.update(|cx| {
            let cached_usable = self
                .desktop(cx)
                .is_some_and(|desktop| desktop.try_read(cx).is_some_and(|ui| !ui.messages.server_lost()));
            let live = if self.handle.is_some() && !cached_usable {
                Self::all(None, cx)
            } else {
                Vec::new()
            };
            resolve_route(
                &self.descriptor,
                self.local,
                self.handle,
                cached_usable,
                live.iter()
                    .map(|m| (m.descriptor.as_path(), m.local, m.handle)),
                listed(true),
            )
        });
        let handle = match route {
            Some(RequestRoute::Window(handle)) => handle,
            Some(RequestRoute::LocalDirect) => {
                let descriptor = self.descriptor.clone();
                return cx
                    .background_spawn(async move { local_request(&descriptor, value, timeout) })
                    .await;
            }
            None => anyhow::bail!("Session connection closed"),
        };
        let routed = Self { handle: Some(handle), ..self.clone() };
        let entity = cx
            .update(|cx| routed.desktop(cx))
            .context("Session connection closed")?
            .downgrade();
        let (generation, ticket) = entity.update(cx, |ui, _| {
            ensure!(
                ui.connection.descriptor == self.descriptor && !ui.messages.server_lost(),
                "Session connection closed"
            );
            Ok::<_, anyhow::Error>((
                ui.connection_generation,
                ui.connection.client.request_async(value)?,
            ))
        })??;
        Desktop::await_client_reply_with_timeout(&entity, generation, ticket, timeout, cx)
            .await
            .context("Session connection closed")?
    }
}

/// History refreshes retry independently. Interactive requests allow
/// 120 seconds per server CLI call plus 10 seconds for transport.
fn request_timeout(value: &Value) -> Duration {
    Duration::from_secs(match value["type"].as_str() {
        Some("checkpoint_info") if value["history_only"] == true => 10,
        Some("checkpoint_info") => 370,
        Some("checkpoint_restore") => 250,
        _ => 130,
    })
}

/// Attach to an existing session only: with no name and `require_workspace`,
/// the server picks the last viewed or oldest session and never creates one.
fn local_attach_options() -> AttachOptions {
    AttachOptions {
        workspace: String::new(),
        capabilities: serde_json::Map::from_iter([("require_workspace".to_owned(), json!(true))]),
    }
}

/// One request to this computer's server, on a connection that closes with
/// the reply. Nothing is written on the client side.
fn local_request(descriptor: &Path, value: Value, timeout: Duration) -> Result<Value> {
    match Connection::attach(descriptor, &local_attach_options()) {
        Ok(mut connection) => connection.client.request(value, timeout, |_| {}),
        // The server refuses the attach when it has no session to select.
        Err(_) if has_no_sessions(descriptor) => without_sessions(&value),
        Err(error) => Err(error.context("Session connection closed")),
    }
}

fn has_no_sessions(descriptor: &Path) -> bool {
    let Ok((endpoint, token)) = graffitty_graph_protocol::local_server_at(descriptor) else {
        return false;
    };
    graffitty_graph_protocol::Client::new(endpoint, token)
        .call("session.list", json!({}))
        .is_ok_and(|list| list["sessions"].as_array().is_some_and(Vec::is_empty))
}

/// What the server answers when it has no sessions: an empty preview, and
/// nothing to save.
fn without_sessions(request: &Value) -> Result<Value> {
    match request["type"].as_str() {
        Some("checkpoint_info") => {
            Ok(json!({"preview": {"windows": 0, "tabs": 0, "panes": 0, "agents": 0}}))
        }
        _ => anyhow::bail!("No terminal layout to save"),
    }
}

pub(super) struct SaveForm {
    pub(super) machines: Vec<Machine>,
    pub(super) selected: usize,
    pub(super) expanded: bool,
    pub(super) preview: Option<[u64; 4]>,
    pub(super) message: Option<String>,
}

impl SaveForm {
    fn select(&mut self, index: usize) -> Option<Machine> {
        let machine = self.machines.get(index)?.clone();
        self.selected = index;
        self.expanded = false;
        self.message = None;
        self.preview = None;
        Some(machine)
    }
}

fn preview(value: &Value) -> Result<[u64; 4]> {
    let count = |key: &str| {
        value[key]
            .as_u64()
            .context("Could not count checkpoint items")
    };
    Ok([
        count("windows")?,
        count("tabs")?,
        count("panes")?,
        count("agents")?,
    ])
}

impl Desktop {
    pub(super) fn close_checkpoints(&mut self, cx: &mut Context<Self>) {
        self.checkpoints.generation += 1;
        self.checkpoints.menu = None;
        self.checkpoints.window = None;
        self.checkpoints.save = None;
        cx.notify();
    }

    pub(crate) fn checkpoint_save(&mut self, cx: &mut Context<Self>) {
        if is_busy() {
            return;
        }
        let mut machines = Machine::all(Some(self), cx);
        if machines.is_empty() {
            return self.checkpoint_message("Session connection closed", cx);
        }
        for m in &mut machines {
            if m.local {
                m.label = self.label("This Computer");
            }
        }
        self.checkpoint_list(SAVE, Vec::new(), cx);
        self.checkpoints.save = Some(SaveForm {
            machines,
            selected: 0,
            expanded: false,
            preview: None,
            message: None,
        });
        self.select_checkpoint_machine(0, cx);
    }

    pub(super) fn select_checkpoint_machine(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.checkpoints.busy {
            return;
        }
        let Some(form) = self.checkpoints.save.as_mut() else {
            return;
        };
        let Some(machine) = form.select(index) else {
            return;
        };
        self.checkpoints.generation += 1;
        let generation = self.checkpoints.generation;
        cx.spawn(async move |ui, cx| {
            let result = machine
                .request(json!({"type":"checkpoint_info"}), cx)
                .await
                .and_then(|info| preview(&info["preview"]));
            let _ = ui.update(cx, |ui, cx| {
                if ui.checkpoints.generation != generation {
                    return;
                }
                if let Some(form) = ui.checkpoints.save.as_mut() {
                    match result {
                        Ok(counts) => form.preview = Some(counts),
                        Err(e) => {
                            eprintln!("Checkpoint preview: {e}");
                            form.message = Some("Could not count checkpoint items".into());
                        }
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn submit_checkpoint(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.checkpoints.save.as_mut() else {
            return;
        };
        if form.preview.is_none() && form.message.is_some() && !self.checkpoints.busy {
            let index = form.selected;
            return self.select_checkpoint_machine(index, cx);
        }
        if form.preview.is_none_or(|p| p[0] == 0) || !try_begin() {
            return;
        }
        let machine = form.machines[form.selected].clone();
        form.message = None;
        form.expanded = false;
        self.checkpoints.busy = true;
        let generation = self.checkpoints.generation;
        cx.spawn(async move |ui, cx| {
            let shown = cx.update(|cx| shown_windows(&machine.descriptor, cx));
            // The selected server captures and writes the checkpoint; this
            // client only says how its windows were shown.
            let result = machine
                .request(json!({"type":"checkpoint_save","shown":shown}), cx)
                .await
                .map(|mut response| response["receipt"].take());
            finish();
            let _ = ui.update(cx, |ui, cx| {
                ui.checkpoints.busy = false;
                cx.notify();
                if result.is_ok() {
                    native::invalidate(cx);
                }
                let name = if machine.hostname.is_empty() || machine.label == machine.hostname {
                    machine.label
                } else {
                    format!("{} ({})", machine.label, machine.hostname)
                };
                let (path, counts) = match &result {
                    Ok(receipt) => (receipt["path"].as_str(), preview(receipt).ok()),
                    Err(error) => {
                        eprintln!("Checkpoint save: {error}");
                        (None, None)
                    }
                };
                let (title, body) = match path {
                    Some(path) => ("Checkpoint saved", format!("{name}\n{path}")),
                    None => ("Checkpoint save failed", name),
                };
                let label = ui.label(title);
                if ui.checkpoints.generation == generation
                    && let Some(form) = ui.checkpoints.save.as_mut()
                {
                    if let Some(counts) = counts {
                        form.preview = Some(counts);
                    }
                    let message = if path.is_some() {
                        format!("{label} · {body}")
                    } else {
                        title.into()
                    };
                    form.message = Some(message);
                } else {
                    let id = cx
                        .default_global::<notifications::History>()
                        .post(title, body);
                    ui.deliver_notice(id, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Duration, Machine, SaveForm, Value, json, local_attach_options, preview, request_timeout,
        retain_cache, without_sessions,
    };

    #[test]
    fn temporary_retry_retains_cache_while_stopped_or_connected_does_not() {
        assert!(retain_cache(true, true, false));
        assert!(!retain_cache(true, false, false));
        assert!(!retain_cache(false, false, false));
        assert!(!retain_cache(false, true, false));
        let desktop = !cfg!(any(target_os = "ios", target_os = "android"));
        assert_eq!(retain_cache(true, true, true), desktop);
        assert!(!retain_cache(true, false, true));
    }

    #[test]
    fn switching_machines_clears_the_receipt_and_old_counts_before_the_reply() {
        let mut form = SaveForm {
            machines: ["local", "remote"]
                .into_iter()
                .map(|name| Machine {
                    label: name.into(),
                    hostname: name.into(),
                    descriptor: name.into(),
                    local: name == "local",
                    handle: None,
                    generation: 0,
                })
                .collect(),
            selected: 0,
            expanded: true,
            preview: Some([1, 2, 3, 4]),
            message: Some("saved".into()),
        };
        assert_eq!(form.select(1).unwrap().label, "remote");
        assert_eq!(form.selected, 1);
        assert!(!form.expanded);
        assert_eq!(form.preview, None);
        assert_eq!(form.message, None);
        assert!(form.select(99).is_none());
        assert_eq!(form.selected, 1);
        assert!(preview(&Value::Null).is_err());
        assert!(preview(&json!({"windows": 1, "tabs": 2, "panes": 3})).is_err());
        assert_eq!(
            preview(&json!({"windows":2,"tabs":4,"panes":7,"agents":3})).unwrap(),
            [2, 4, 7, 3]
        );
    }

    #[test]
    fn this_computer_without_a_window_asks_its_server_and_never_creates_a_session() {
        let options = local_attach_options();
        assert_eq!(options.workspace, "");
        assert_eq!(options.capabilities["require_workspace"], true);
        for key in ["new_session", "workspace_fallback", "spawn", "saved"] {
            assert!(!options.capabilities.contains_key(key), "{key}");
        }
        // No sessions: Save shows zero counts and cannot save.
        let info = without_sessions(&json!({"type":"checkpoint_info"})).unwrap();
        assert_eq!(preview(&info["preview"]).unwrap(), [0; 4]);
        let save = without_sessions(&json!({"type":"checkpoint_save","shown":[]}));
        assert_eq!(save.unwrap_err().to_string(), "No terminal layout to save");
        // Preview and save wait as long as the server's own CLI runs allow.
        assert_eq!(
            request_timeout(&json!({"type":"checkpoint_info"})),
            Duration::from_secs(370)
        );
        assert_eq!(
            request_timeout(&json!({"type":"checkpoint_save"})),
            Duration::from_secs(130)
        );
        assert_eq!(
            request_timeout(&json!({"type":"checkpoint_restore"})),
            Duration::from_secs(250)
        );
        assert_eq!(
            request_timeout(&json!({"type":"checkpoint_info","history_only":true})),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn closed_or_stale_cached_handle_reresolves_only_for_the_same_server() {
        use super::{RequestRoute, resolve_route};
        use std::path::Path;

        let local = Path::new("/state/server.json");
        let isolated = Path::new("/tmp/isolated/server.json");
        let remote_b = Path::new("/remote/b.json");
        let remote_c = Path::new("/remote/c.json");
        let empty: [(&Path, bool, Option<u64>); 0] = [];

        // Live cached handle stays in use without consulting other windows.
        assert_eq!(
            resolve_route(
                remote_b,
                false,
                Some(10u64),
                true,
                [(remote_b, false, Some(20u64))],
                true,
            ),
            Some(RequestRoute::Window(10)),
        );

        // Cached remote window closed (or disconnected / switched server) while
        // another live window stays connected to server B -> re-resolves to it.
        assert_eq!(
            resolve_route(
                remote_b,
                false,
                Some(10u64),
                false,
                [(local, true, None), (remote_b, false, Some(20u64))],
                true,
            ),
            Some(RequestRoute::Window(20)),
        );

        // Cached last local window closed on desktop while This Computer is
        // still listed with handle: None -> re-resolves to LocalDirect.
        assert_eq!(
            resolve_route(
                local,
                true,
                Some(1u64),
                false,
                [(local, true, None), (remote_b, false, Some(20u64))],
                true,
            ),
            Some(RequestRoute::LocalDirect),
        );

        // Mobile never falls back to LocalDirect.
        assert_eq!(
            resolve_route(local, true, Some(1u64), false, [(local, true, None)], false),
            None,
        );

        // Isolated local server whose only window closed never falls back to
        // the default local server descriptor.
        assert_eq!(
            resolve_route(
                isolated,
                true,
                Some(2u64),
                false,
                [(local, true, None)],
                true,
            ),
            None,
        );

        // Remote server with no remaining live window never falls back to
        // This Computer or another remote server (UI-21 step 5).
        assert_eq!(
            resolve_route(
                remote_b,
                false,
                Some(10u64),
                false,
                [(local, true, None), (remote_c, false, Some(30u64))],
                true,
            ),
            None,
        );

        // Initially windowless desktop local machine keeps LocalDirect; remote does not.
        assert_eq!(
            resolve_route(local, true, None, false, empty, true),
            Some(RequestRoute::LocalDirect),
        );
        assert_eq!(
            resolve_route(remote_b, false, None, false, empty, true),
            None,
        );
    }

    /// This Computer with no open window, on a real private server started
    /// by `tests/gpui/checkpoint_server_only.py`.
    #[test]
    #[ignore = "needs a private server: run tests/gpui/checkpoint_server_only.py"]
    fn this_computer_without_a_window_previews_and_saves_on_a_real_server() {
        use super::{AttachOptions, Connection, local_request};
        let descriptor = std::path::PathBuf::from(
            std::env::var_os("GRAFFITTY_SERVER_DESCRIPTOR").expect("GRAFFITTY_SERVER_DESCRIPTOR"),
        );
        let sessions = || {
            let (endpoint, token) = graffitty_graph_protocol::local_server_at(&descriptor)
                .unwrap_or_else(|error| panic!("{error}"));
            let client = graffitty_graph_protocol::Client::new(endpoint, token);
            graffitty_graph_protocol::Rpc::call(&client, "session.list", json!({}))
                .unwrap_or_else(|error| panic!("{error}"))["sessions"]
                .as_array()
                .expect("session list")
                .len()
        };
        let ask = |value: Value| {
            let timeout = request_timeout(&value);
            local_request(&descriptor, value, timeout)
        };

        // No sessions: the attach is refused, nothing is created.
        assert_eq!(sessions(), 0);
        let info = ask(json!({"type":"checkpoint_info"})).unwrap();
        assert_eq!(preview(&info["preview"]).unwrap(), [0; 4]);
        let save = ask(json!({"type":"checkpoint_save","shown":[]}));
        assert_eq!(save.unwrap_err().to_string(), "No terminal layout to save");
        assert_eq!(
            sessions(),
            0,
            "checkpoint requests must not create a session"
        );

        // One session whose frontend has gone: the server previews and saves it.
        let mut created = AttachOptions {
            workspace: String::new(),
            ..AttachOptions::default()
        };
        created
            .capabilities
            .insert("new_session".into(), json!(true));
        drop(Connection::attach(&descriptor, &created).unwrap());
        assert_eq!(sessions(), 1, "the session outlives its frontend");
        let info = ask(json!({"type":"checkpoint_info"})).unwrap();
        let counts = preview(&info["preview"]).unwrap();
        assert!(counts[0] >= 1 && counts[2] >= 1, "{counts:?}");
        let reply = ask(json!({"type":"checkpoint_save","shown":[]})).unwrap();
        let receipt = &reply["receipt"];
        let path = receipt["path"].as_str().expect("receipt path");
        let saved = std::path::Path::new(path);
        assert!(saved.is_file(), "{path}");
        assert_eq!(preview(receipt).unwrap(), counts);
        let history = ask(json!({"type":"checkpoint_info","history_only":true})).unwrap();
        let same_path = |listed: &str| {
            let listed = std::path::Path::new(listed);
            listed == saved
                || std::fs::canonicalize(listed)
                    .ok()
                    .zip(std::fs::canonicalize(saved).ok())
                    .is_some_and(|(a, b)| a == b)
        };
        assert!(
            history["manual"]
                .as_array()
                .is_some_and(|rows| rows
                    .iter()
                    .any(|row| row["path"].as_str().is_some_and(same_path))),
            "{history}"
        );
        assert_eq!(
            sessions(),
            1,
            "checkpoint requests must not create a session"
        );
    }
}
