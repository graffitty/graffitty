use super::*;
use graffitty_workspace_core::checkpoint_preview::Preview;
use std::time::Duration;

#[derive(Clone)]
pub(super) struct Machine {
    pub(super) label: String,
    pub(super) hostname: String,
    pub(super) descriptor: PathBuf,
    pub(super) local: bool,
    pub(super) handle: Option<WindowHandle<Desktop>>,
}

/// Mobile lists only remote servers; desktop also lists This Computer.
fn listed(local: bool) -> bool {
    !(local && cfg!(any(target_os = "ios", target_os = "android")))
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
        })
    }

    /// The desktop on this server: the one its window shows, or one kept
    /// behind another server.
    pub(super) fn desktop(&self, cx: &App) -> Option<Entity<Desktop>> {
        self.handle
            .filter(|handle| handle.try_read(cx).is_some_and(|ui| ui.connection.descriptor == self.descriptor))
            .and_then(|handle| handle.entity(cx).ok())
            .or_else(|| background_servers::at(&self.descriptor, cx))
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
        Some("checkpoint_info" | "checkpoint_rename") => 370,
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
            Ok(json!({"preview": Preview::default()}))
        }
        _ => anyhow::bail!("No terminal layout to save"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, Preview, Value, json, local_attach_options, request_timeout, without_sessions};
    use graffitty_workspace_core::{checkpoint_choice::entries, checkpoint_preview::Counts};

    fn preview(reply: &Value) -> Preview {
        serde_json::from_value(reply["preview"].clone()).unwrap()
    }

    #[test]
    fn this_computer_without_a_window_asks_its_server_and_never_creates_a_session() {
        let options = local_attach_options();
        assert_eq!(options.workspace, "");
        assert_eq!(options.capabilities["require_workspace"], true);
        for key in ["new_session", "workspace_fallback", "spawn", "saved"] {
            assert!(!options.capabilities.contains_key(key), "{key}");
        }
        // No sessions: Save shows none and cannot save.
        let info = without_sessions(&json!({"type":"checkpoint_info"})).unwrap();
        assert_eq!(preview(&info), Preview::default());
        let save = without_sessions(&json!({"type":"checkpoint_save","shown":[]}));
        assert_eq!(save.unwrap_err().to_string(), "No terminal layout to save");
        assert_eq!(request_timeout(&json!({"type":"checkpoint_rename"})), Duration::from_secs(370));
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
        assert_eq!(preview(&info), Preview::default());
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
        let shown = preview(&info);
        assert_eq!(shown.sessions.len(), 1, "{shown:?}");
        let counts = shown.sessions[0].counts();
        assert!(counts.tabs >= 1 && counts.panes >= 1, "{counts:?}");
        let reply = ask(json!({"type":"checkpoint_save","shown":[]})).unwrap();
        let receipt = &reply["receipt"];
        let path = receipt["path"].as_str().expect("receipt path");
        let saved = std::path::Path::new(path);
        assert!(saved.is_file(), "{path}");
        let saved_counts = Counts {
            sessions: receipt["windows"].as_u64().unwrap() as usize,
            tabs: receipt["tabs"].as_u64().unwrap() as usize,
            panes: receipt["panes"].as_u64().unwrap() as usize,
            agents: receipt["agents"].as_u64().unwrap() as usize,
        };
        assert_eq!(saved_counts, counts);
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
            entries(&history["manual"])
                .is_some_and(|rows| rows.iter().any(|row| same_path(&row.path))),
            "{history}"
        );
        assert_eq!(
            sessions(),
            1,
            "checkpoint requests must not create a session"
        );
    }
}
