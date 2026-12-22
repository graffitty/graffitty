//! End-to-end coverage of the shared importer and the GPUI remote adapter.
use graffitty_client_core::checkpoint::*;
use graffitty_client_core::server::{AttachOptions, Connection};
use serde_json::{Map, Value, json};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}};

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

mod tests {
    use super::*;

    /// A path as the server resolves it (`dunce`): Windows `\\?\C:\…` becomes `C:\…`.
    fn plain(path: &Path) -> String {
        let text = path.to_string_lossy().into_owned();
        match text.strip_prefix(r"\\?\") {
            Some(rest) if !rest.starts_with(r"UNC\") => rest.to_owned(),
            _ => text,
        }
    }

    /// This platform's interactive shell and prompt arguments. The program is
    /// canonical because the server records the shell it resolved.
    fn fixture_shell() -> (String, Vec<&'static str>) {
        #[cfg(windows)]
        let (program, args) = (
            std::env::var_os("ComSpec").map_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"), PathBuf::from),
            vec!["/d", "/q"],
        );
        #[cfg(not(windows))]
        let (program, args) = (PathBuf::from("/bin/sh"), vec!["-i"]);
        (plain(&std::fs::canonicalize(program).unwrap()), args)
    }

    /// A captured server restores into new sessions of an isolated server
    /// this test starts and stops. Run explicitly:
    /// GRAFFITTY_TEST_SERVER=/absolute/gft cargo test -p graffitty-gpui real_server -- --ignored
    #[test]
    #[ignore = "requires GRAFFITTY_TEST_SERVER pointing to a built gft"]
    fn a_real_server_restores_its_own_capture() {
        use graffitty_client_core::server::Launch;
        use graffitty_graph_protocol::Rpc as _;
        // Run in a child so concurrent tests never inherit temporary paths.
        const FIXTURE: &str = "GRAFFITTY_TEST_IMPORT_HOME";
        let Some(home) = std::env::var_os(FIXTURE) else {
            let state = tempfile::tempdir().unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            let name = concat!(module_path!(), "::a_real_server_restores_its_own_capture");
            child.args(["--ignored", "--exact", name.split_once("::").unwrap().1, "--nocapture"]);
            for (key, _) in std::env::vars_os() {
                if key.to_string_lossy().starts_with("GRAFFITTY_") {
                    child.env_remove(key);
                }
            }
            let binary = std::env::var_os("GRAFFITTY_TEST_SERVER").expect("Set an explicit test server binary");
            child.env(FIXTURE, state.path())
                .env("HOME", state.path())
                .env("GRAFFITTY_TEST_SERVER", &binary)
                .env("GRAFFITTY_BIN", &binary)
                .env("GRAFFITTY_CHECKPOINT_DIR", state.path().join("checkpoints"));
            for kind in ["STATE", "CONFIG", "DATA", "CACHE"] {
                child.env(format!("XDG_{kind}_HOME"), state.path().join(kind.to_lowercase()));
            }
            #[cfg(windows)]
            for (key, folder) in [("USERPROFILE", "profile"), ("APPDATA", "roaming"), ("LOCALAPPDATA", "local")] {
                std::fs::create_dir_all(state.path().join(folder)).unwrap();
                child.env(key, state.path().join(folder));
            }
            assert!(child.status().unwrap().success(), "isolated restore failed");
            assert!(state.path().join("restore-complete").exists(), "restore test did not run");
            return;
        };
        let state = PathBuf::from(home);
        assert_eq!(std::env::var_os("HOME").as_deref(), Some(state.as_os_str()));
        let (program, args) = fixture_shell();
        let launch = Launch {
            binary: PathBuf::from(std::env::var_os("GRAFFITTY_TEST_SERVER").expect("Set an explicit test server binary")),
            shell: Some(program.clone()),
            working_directory: Some(state.as_path().to_owned()),
        };
        let owner = Connection::isolated(&launch, &AttachOptions { workspace: "source".into(), ..Default::default() }).unwrap();
        let descriptor = owner.descriptor.clone();
        let mut source = Server(descriptor.clone()).attach("source", Map::new()).unwrap();
        source.action(json!({"type": "sync"})).unwrap();
        let seed = source.panes()[0];
        source.action(json!({"type": "create", "kind": "pane", "session": seed})).unwrap();
        source.action(json!({"type": "create", "kind": "tab"})).unwrap();
        source.rpc(seed, "window.set_title", json!({"title": "kept"})).unwrap();
        source.action(json!({"type": "font_size", "session": seed, "size": 19, "remember": false})).unwrap();
        let mut server = Server(descriptor.clone());
        let mut other = server.attach("other", Map::new()).unwrap();
        other.action(json!({"type": "sync"})).unwrap();
        let (endpoint, token) = graffitty_graph_protocol::local_server_at(&descriptor).unwrap();
        let captured = graffitty_graph_protocol::Client::new(endpoint.clone(), token.clone()).call("session.checkpoint", json!({})).unwrap();
        assert_eq!(captured["windows"].as_array().unwrap().len(), 2, "{captured}");

        // Both first and forwarded windows must attach to the receipt's
        // session, without creating a spare shell or resuming a prior one.
        let prepared = state.as_path().join("prepared.json");
        let receipt_path = state.as_path().join("receipt.json");
        let mut document = captured.clone();
        // `session.checkpoint` sorts workspaces alphabetically ("other" before
        // "source"), so move the two-tab window first to verify distinct
        // per-tab camera mapping on `windows[0]`.
        let two_tab = list(&document["windows"])
            .iter()
            .position(|w| list(&w["tabs"]).len() == 2)
            .expect("source window with two tabs");
        document["windows"].as_array_mut().unwrap().swap(0, two_tab);
        assert_eq!(list(&document["windows"][0]["tabs"]).len(), 2);
        assert_eq!(list(&document["windows"][1]["tabs"]).len(), 1);
        let first_nav = json!({"overview": true, "pan_only": false, "center": [120.0, 80.0], "zoom": 1.5});
        let second_nav = json!({"overview": false, "pan_only": true, "center": [640.0, 360.0], "zoom": 0.75});
        document["receipt"] = json!(receipt_path);
        document["windows"][0]["tabs"][0]["navigation"] = first_nav.clone();
        document["windows"][0]["tabs"][1]["navigation"] = second_nav.clone();
        document["windows"][1]["tabs"][0]["navigation"] = json!({"overview": true, "center": [10.0, 20.0], "zoom": 3.0});
        std::fs::write(&prepared, serde_json::to_vec(&document).unwrap()).unwrap();
        let mut private = None;
        let mut first_sessions: Vec<Value> = Vec::new();
        let mut first_tabs: Vec<u64> = Vec::new();
        for first in [true, false] {
            let _ = std::fs::remove_file(&receipt_path);
            assert!(!receipt_path.exists());
            let mut options = AttachOptions::default();
            crate::launch::attach_options(&[], state.as_path(), first, &mut options);
            let path = private.as_ref().map(|w: &crate::checkpoints::LocalWindow| w.connection.descriptor.as_path());
            let mut window = crate::checkpoints::LocalWindow::connect(path, &launch, options, Some(&prepared)).unwrap();
            let receipt: Value = serde_json::from_slice(&std::fs::read(&receipt_path).unwrap()).unwrap();
            assert_eq!(receipt["ok"], true, "{receipt}");
            let receipt_sessions = list(&receipt["sessions"]);
            assert_eq!(receipt_sessions.len(), 2, "{receipt}");
            assert_ne!(receipt_sessions[0], receipt_sessions[1]);
            let ready = window.connection.client.poll().unwrap().into_iter().find_map(|event| match event {
                graffitty_client_core::client::Event::Ready(value) => Some(value),
                _ => None,
            }).unwrap();
            assert_eq!(ready["workspace"], receipt_sessions[0]);
            assert_eq!(window.connection.owns_server(), first);
            let (saved, navigation) = window.restored.as_ref().unwrap();
            assert_eq!(saved, &document);
            let saved_tab_0 = document["windows"][0]["tabs"][0]["id"].as_u64().unwrap();
            let saved_tab_1 = document["windows"][0]["tabs"][1]["id"].as_u64().unwrap();
            let restored_tab_0 = receipt["tabs"][saved_tab_0.to_string()].as_u64().unwrap();
            let restored_tab_1 = receipt["tabs"][saved_tab_1.to_string()].as_u64().unwrap();
            assert_ne!(restored_tab_0, restored_tab_1);
            assert_eq!(
                navigation.0,
                vec![
                    (restored_tab_0, first_nav.clone()),
                    (restored_tab_1, second_nav.clone()),
                ]
            );
            if first {
                first_sessions = receipt_sessions.to_vec();
                first_tabs = vec![restored_tab_0, restored_tab_1];
            } else {
                assert_ne!(ready["workspace"], first_sessions[0], "second restore must not reuse first session");
                for session in receipt_sessions {
                    assert!(
                        !first_sessions.contains(session),
                        "second restore reused an earlier session {session}: {receipt}"
                    );
                }
                assert!(!first_tabs.contains(&restored_tab_0));
                assert!(!first_tabs.contains(&restored_tab_1));
            }
            let (url, key) = graffitty_graph_protocol::local_server_at(&window.connection.descriptor).unwrap();
            let current = graffitty_graph_protocol::Client::new(url, key).call("session.checkpoint", json!({})).unwrap();
            assert_eq!(list(&current["windows"]).len(), if first { 2 } else { 4 });
            for session in receipt_sessions {
                assert!(
                    list(&current["windows"]).iter().any(|w| w["workspace"] == *session),
                    "restored session {session} missing from isolated server: {current}"
                );
            }
            let restored_seed_id = receipt["panes"][seed.to_string()].as_u64().unwrap();
            let restored_win = list(&current["windows"])
                .iter()
                .find(|w| w["workspace"] == receipt_sessions[0])
                .expect("restored first session missing on isolated server");
            assert_eq!(list(&restored_win["tabs"]).len(), 2);
            let restored_seed_pane = list(&restored_win["panes"])
                .iter()
                .find(|p| p["id"].as_u64() == Some(restored_seed_id))
                .expect("restored seed pane missing on isolated server");
            assert_eq!(restored_seed_pane["title"], "kept");
            assert_eq!(restored_seed_pane["font_size"], 19);
            assert!(restored_seed_pane["pid"].as_i64().is_some_and(|pid| pid > 0));
            if first { private = Some(window); }
        }
        drop(private);

        // UI-21: restoring into an isolated server must leave the original server unchanged.
        let owner_summary = |doc: &Value| -> Vec<(String, Option<u64>, Vec<u64>, Vec<(u64, i64, Value, Value)>)> {
            list(&doc["windows"])
                .iter()
                .map(|w| {
                    let tabs = list(&w["tabs"]).iter().filter_map(|t| t["id"].as_u64()).collect();
                    let mut panes: Vec<_> = list(&w["panes"])
                        .iter()
                        .map(|p| {
                            (
                                p["id"].as_u64().unwrap(),
                                p["pid"].as_i64().unwrap(),
                                p["title"].clone(),
                                p["font_size"].clone(),
                            )
                        })
                        .collect();
                    panes.sort_by_key(|(id, _, _, _)| *id);
                    (
                        w["workspace"].as_str().unwrap().to_owned(),
                        w["active"].as_u64(),
                        tabs,
                        panes,
                    )
                })
                .collect()
        };
        let owner_after_isolated = graffitty_graph_protocol::Client::new(endpoint.clone(), token.clone())
            .call("session.checkpoint", json!({}))
            .unwrap();
        assert_eq!(owner_summary(&owner_after_isolated), owner_summary(&captured));

        let receipt = restore(&mut server, &captured);
        assert_eq!(receipt["ok"], true, "{receipt}");
        let sessions = receipt["sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 2);
        let shape = |session: &Value| {
            let mut capabilities = Map::new();
            capabilities.insert("require_workspace".into(), json!(true));
            let mut link = Server(descriptor.clone()).attach(session.as_str().unwrap(), capabilities).unwrap();
            link.action(json!({"type": "sync"})).unwrap();
            let mut tabs: BTreeMap<u64, usize> = BTreeMap::new();
            for pane in link.panes() {
                *tabs.entry(link.tab_of(pane).unwrap()).or_default() += 1;
            }
            let mut counts: Vec<usize> = tabs.into_values().collect();
            counts.sort_unstable();
            counts
        };
        let saved_shape = |window: &Value| {
            let mut counts: Vec<usize> = list(&window["tabs"]).iter().map(|t| if t["tree"].get("pane").is_some() { 1 } else { list(&t["tree"]["windows"]).len() }).collect();
            counts.sort_unstable();
            counts
        };
        assert_eq!(shape(&sessions[0]), saved_shape(&captured["windows"][0]));
        assert_eq!(shape(&sessions[1]), saved_shape(&captured["windows"][1]));
        assert_ne!(sessions[0], captured["windows"][0]["workspace"], "the restore is a new session");

        // Every restored session (including windowless sessions) is listed and keeps pane fields/PIDs.
        let api = graffitty_graph_protocol::Client::new(endpoint.clone(), token.clone());
        let listed = api.call("session.list", json!({})).unwrap();
        let listed_ids: Vec<_> = list(&listed["sessions"])
            .iter()
            .filter_map(|row| row["id"].as_str())
            .collect();
        for session in sessions {
            assert!(
                listed_ids.contains(&session.as_str().unwrap()),
                "windowless/restored session {session} missing from session.list: {listed}"
            );
        }
        let after_restore = api.call("session.checkpoint", json!({})).unwrap();
        for (index, session) in sessions.iter().enumerate() {
            let saved_win = &captured["windows"][index];
            let actual_win = list(&after_restore["windows"])
                .iter()
                .find(|w| w["workspace"] == *session)
                .expect("restored session missing from session.checkpoint");
            let saved_active = saved_win["active"].as_u64().unwrap();
            assert_eq!(
                actual_win["active"],
                receipt["tabs"][saved_active.to_string()],
                "active tab mismatch on restored session {index}"
            );
            assert_eq!(list(&actual_win["tabs"]).len(), list(&saved_win["tabs"]).len());
            assert_eq!(list(&actual_win["panes"]).len(), list(&saved_win["panes"]).len());
            for pane in list(&actual_win["panes"]) {
                assert!(
                    pane["pid"].as_i64().is_some_and(|pid| pid > 0),
                    "restored pane has no live shell PID: {pane}"
                );
            }
        }
        let restored_seed = receipt["panes"][seed.to_string()].as_u64().unwrap();
        let seed_pane = list(&after_restore["windows"])
            .iter()
            .flat_map(|w| list(&w["panes"]))
            .find(|p| p["id"].as_u64() == Some(restored_seed))
            .expect("restored seed pane missing");
        assert_eq!(seed_pane["title"], "kept");
        assert_eq!(seed_pane["font_size"], 19);

        // Session management requires the local server capability.
        let denied = graffitty_graph_protocol::Client::new(
            endpoint,
            "invalid-acceptance-capability",
        )
        .exchange("session.checkpoint", json!({}))
        .unwrap();
        assert_eq!(denied["error"]["code"], "forbidden");
        assert!(denied.get("result").is_none());
        let after_denied = api.call("session.checkpoint", json!({})).unwrap();
        assert_eq!(owner_summary(&after_denied), owner_summary(&after_restore));

        // Authenticate a separate loopback client and restore the first pane over the wire.
        let cwd = std::fs::canonicalize(state.as_path()).unwrap().join("restored-pane");
        std::fs::create_dir(&cwd).unwrap();
        let shell = json!({"program":program,"args":args,"login":false});
        let pane = json!({"id":77,"cwd":plain(&cwd),"shell":shell});
        let doc = json!({"keep_ids":true,"windows":[{"panes":[pane],"tabs":[{"id":88,"tree":{"pane":"t77"}}]}]});
        let caps = Map::from_iter([
            ("spawn".into(), spawn_options(&pane)),
            ("saved".into(), Value::Object(saved_identity(&doc, &pane, true))),
        ]);
        let listener = source.action(json!({"type":"remote_access","enabled":true,"address":"127.0.0.1:0"})).unwrap();
        let mut remote = super::super::RemoteOwner {
            url: listener["result"]["url"].as_str().unwrap().to_owned(),
            endpoint: listener["result"]["url"].as_str().unwrap().to_owned(),
            password: listener["result"]["token"].as_str().unwrap().to_owned(),
            stream: Default::default(),
            challenges: async_channel::bounded(1).0,
            spare: None,
            requested: false,
            cancelled_before_import: false,
        }.attach("", caps).unwrap();
        assert!(remote.panes.contains(&(77, 88)), "{:?}", remote.panes);
        let reply = remote.action(json!({"type":"session_checkpoint"})).unwrap();
        let capture = &reply["result"];
        assert_eq!(capture["windows"].as_array().unwrap().len(), 5);
        let saved = list(&capture["windows"]).iter().flat_map(|w| list(&w["panes"])).find(|p| p["id"] == 77).unwrap();
        assert_eq!(saved["shell"], shell);
        assert_eq!(std::fs::canonicalize(saved["cwd"].as_str().unwrap()).unwrap(), cwd);

        let original_remote_sessions: Vec<String> = list(&capture["windows"])
            .iter()
            .map(|w| w["workspace"].as_str().unwrap().to_owned())
            .collect();

        // Exercise the same remote save / preparation / import / sign-in used
        // by the GPUI menu. The source sessions stay alive, forcing ID remaps.
        let info = remote.action(json!({"type":"checkpoint_info"})).unwrap();
        assert_eq!(info["preview"]["windows"], 5);
        assert!(list(&info["manual"]).is_empty(), "no manual checkpoint saved yet: {info}");

        // Invalid shown presentation fails with invalid_params without writing history.
        let bad_save = remote
            .action(json!({"type":"checkpoint_save","shown":[{"tabs":[88],"mode":9}]}))
            .unwrap_err();
        let bad_save = bad_save
            .downcast_ref::<graffitty_client_core::client::ServerError>()
            .expect("invalid shown should return ServerError");
        assert_eq!(bad_save.code.as_deref(), Some("invalid_params"));
        let after_bad_save = remote.action(json!({"type":"checkpoint_info","history_only":true})).unwrap();
        assert!(list(&after_bad_save["manual"]).is_empty(), "failed save must not write history");

        // Save with a non-empty shown presentation (as GPUI's menu sends) and
        // confirm it round-trips through checkpoint_restore preparation.
        let shown_nav = json!({"overview": true, "pan_only": false, "center": [300.0, 200.0], "zoom": 1.25});
        let shown = json!([{
            "tabs": [88],
            "active": 88,
            "position": [40.0, 60.0],
            "size": [1280.0, 800.0],
            "scale_factor": 2.0,
            "mode": 2,
            "plugin": "flat-3d",
            "navigation": {"88": shown_nav},
        }]);
        let reply = remote.action(json!({"type":"checkpoint_save","shown":shown})).unwrap();
        let path = reply["receipt"]["path"].as_str().unwrap();
        assert_eq!(reply["receipt"]["windows"], 5);
        let history = remote.action(json!({"type":"checkpoint_info"})).unwrap();
        assert_eq!(history["manual"][0]["path"], path);
        assert_eq!(history["manual"][0]["windows"], 5);

        let outside_err = remote
            .action(json!({"type":"checkpoint_restore","tag":"manual","path":"../outside"}))
            .unwrap_err();
        let outside_err = outside_err
            .downcast_ref::<graffitty_client_core::client::ServerError>()
            .expect("unlisted checkpoint path should return ServerError");
        assert_eq!(outside_err.code.as_deref(), Some("not_found"));
        assert_eq!(outside_err.message, "Checkpoint is not in this history");
        let after_outside = remote.action(json!({"type":"session_checkpoint"})).unwrap();
        assert_eq!(list(&after_outside["result"]["windows"]).len(), 5, "failed prepare must not create sessions");

        let mut prepared = remote.action(json!({"type":"checkpoint_restore","tag":"manual","path":path})).unwrap();
        assert!(prepared["document"].get("receipt").is_none());
        let prepared_remote_window = list(&prepared["document"]["windows"])
            .iter()
            .find(|w| list(&w["tabs"]).iter().any(|t| t["id"] == 88))
            .expect("prepared document missing tab 88 window");
        assert_eq!(prepared_remote_window["active"], 88);
        assert_eq!(prepared_remote_window["position"], json!([40.0, 60.0]));
        assert_eq!(prepared_remote_window["size"], json!([1280.0, 800.0]));
        assert_eq!(prepared_remote_window["scale_factor"].as_f64(), Some(2.0));
        assert_eq!(prepared_remote_window["mode"], 2);
        assert_eq!(prepared_remote_window["plugin"], "flat-3d");
        let prepared_tab_88 = list(&prepared_remote_window["tabs"])
            .iter()
            .find(|t| t["id"] == 88)
            .unwrap();
        assert_eq!(prepared_tab_88["navigation"], shown_nav);

        let restored = super::super::restore_remote(
            crate::servers::restore_target(
                listener["result"]["url"].as_str(),
                listener["result"]["token"].as_str(),
                None,
            ).unwrap(),
            async_channel::bounded(1).0, prepared["document"].take(),
        ).unwrap();
        assert_eq!(restored["ok"], true, "{restored}");
        let restored_sessions: Vec<String> = list(&restored["sessions"])
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(restored_sessions.len(), 5, "{restored}");
        assert_eq!(
            restored_sessions.iter().collect::<BTreeSet<_>>().len(),
            5,
            "restored sessions must be distinct: {restored}"
        );
        for session in &restored_sessions {
            assert!(
                !original_remote_sessions.contains(session),
                "remote restore reused an existing session {session}: {restored}"
            );
        }
        assert!(restored["tabs"]["88"].is_number());
        assert_ne!(restored["tabs"]["88"], 88, "live tab 88 must remap to a new tab ID");
        let after = remote.action(json!({"type":"session_checkpoint"})).unwrap();
        let windows = after["result"]["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 10, "all saved sessions restored");
        for session in &restored_sessions {
            let restored_window = windows
                .iter()
                .find(|w| w["workspace"].as_str() == Some(session.as_str()))
                .expect("restored remote session missing from server");
            for restored_pane in list(&restored_window["panes"]) {
                assert!(
                    restored_pane["pid"].as_i64().is_some_and(|pid| pid > 0),
                    "restored remote pane has no live shell PID: {restored_pane}"
                );
            }
        }
        let window = windows.iter().find(|w| list(&w["tabs"]).iter().any(|t| t["id"]==restored["tabs"]["88"])).unwrap();
        assert!(
            restored_sessions.iter().any(|s| window["workspace"].as_str() == Some(s.as_str())),
            "tab 88 window workspace must appear in receipt sessions: {window}"
        );
        let pane = &window["panes"][0];
        assert_ne!(pane["id"], 77);
        assert_eq!(restored["panes"]["77"], pane["id"]);
        assert!(pane["pid"].as_i64().is_some_and(|pid| pid > 0), "restored pane has no live shell PID: {pane}");
        assert_eq!(pane["shell"], shell);
        assert_eq!(std::fs::canonicalize(pane["cwd"].as_str().unwrap()).unwrap(), cwd);

        // Use the real listener as the local end of a tunnel. Only the
        // endpoint can accept a WebSocket, and only its token can sign in.
        let tunnel = crate::servers::SshSignIn {
            endpoint: listener["result"]["url"].as_str().unwrap().to_owned(),
            token: listener["result"]["token"].as_str().unwrap().to_owned(),
        };
        let target = crate::servers::restore_target(
            Some("ssh://fixture.invalid"), None, Some(&tunnel),
        ).unwrap();
        let mut second = remote.action(json!({
            "type":"checkpoint_restore", "tag":"manual", "path":path,
        })).unwrap();
        let receipt = super::super::restore_remote(
            target, async_channel::bounded(1).0, second["document"].take(),
        ).unwrap();
        assert_eq!(receipt["ok"], true, "{receipt}");
        let ssh_sessions: Vec<String> = list(&receipt["sessions"])
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(ssh_sessions.len(), 5, "{receipt}");
        assert_eq!(
            ssh_sessions.iter().collect::<BTreeSet<_>>().len(),
            5,
            "SSH restored sessions must be distinct: {receipt}"
        );
        for session in &ssh_sessions {
            assert!(
                !original_remote_sessions.contains(session) && !restored_sessions.contains(session),
                "SSH restore reused an existing session {session}: {receipt}"
            );
        }
        assert!(receipt["tabs"]["88"].is_number());
        assert_ne!(receipt["tabs"]["88"], 88);
        assert_ne!(receipt["tabs"]["88"], restored["tabs"]["88"]);
        let after_ssh = remote.action(json!({"type":"session_checkpoint"})).unwrap();
        let ssh_windows = after_ssh["result"]["windows"].as_array().unwrap();
        assert_eq!(ssh_windows.len(), 15, "SSH restore must add all 5 saved sessions");
        for session in &ssh_sessions {
            let restored_window = ssh_windows
                .iter()
                .find(|w| w["workspace"].as_str() == Some(session.as_str()))
                .expect("SSH restored session missing from server");
            for restored_pane in list(&restored_window["panes"]) {
                assert!(
                    restored_pane["pid"].as_i64().is_some_and(|pid| pid > 0),
                    "SSH restored pane has no live shell PID: {restored_pane}"
                );
            }
        }
        let ssh_window = ssh_windows
            .iter()
            .find(|w| list(&w["tabs"]).iter().any(|t| t["id"] == receipt["tabs"]["88"]))
            .expect("SSH restored tab 88 window missing");
        assert!(
            ssh_sessions.iter().any(|s| ssh_window["workspace"].as_str() == Some(s.as_str())),
            "SSH tab 88 window workspace must appear in receipt sessions: {ssh_window}"
        );
        let ssh_pane = &ssh_window["panes"][0];
        assert_ne!(ssh_pane["id"], 77);
        assert_ne!(ssh_pane["id"], restored["panes"]["77"]);
        assert_eq!(receipt["panes"]["77"], ssh_pane["id"]);
        assert!(ssh_pane["pid"].as_i64().is_some_and(|pid| pid > 0), "SSH restored pane has no live shell PID: {ssh_pane}");
        assert_eq!(ssh_pane["shell"], shell);
        assert_eq!(std::fs::canonicalize(ssh_pane["cwd"].as_str().unwrap()).unwrap(), cwd);

        // Both the app socket and New Window use this transfer. The source keeps its panes.
        source.action(json!({"type":"sync"})).unwrap();
        let original = source.panes();
        let target = crate::Desktop::create_window_session(
            &descriptor, "source".into(), json!({"type":"create","kind":"tab","session":seed}),
        ).unwrap();
        assert_ne!(target, "source");
        let mut opened = server.attach(&target, Map::from_iter([("require_workspace".into(), json!(true))])).unwrap();
        opened.action(json!({"type":"sync"})).unwrap();
        source.action(json!({"type":"sync"})).unwrap();
        assert_eq!(source.panes(), original);
        assert_eq!(opened.panes().len(), 1);
        assert!(!original.contains(&opened.panes()[0]));
        std::fs::write(state.join("restore-complete"), b"ok").unwrap();
    }

    /// Verifies multi-tab session receipt mapping, restored pane data, and
    /// lack of side effects on error paths without spawning a server process.
    #[test]
    fn importer_receipt_mapping_restored_data_and_error_isolation() {
        use std::{cell::RefCell, rc::Rc};

        #[derive(Default)]
        struct FakeWorld {
            panes: Vec<(u64, String, u64)>,
            next_pane: u64,
            next_tab: u64,
            next_session: u64,
            requests: Vec<(String, Value)>,
            fail_attach: Option<&'static str>,
        }

        struct FakeOwner(Rc<RefCell<FakeWorld>>);
        struct FakeLink(Rc<RefCell<FakeWorld>>, String);

        impl Owner for FakeOwner {
            type Link = FakeLink;

            fn attach(&mut self, workspace: &str, capabilities: Map<String, Value>) -> anyhow::Result<FakeLink> {
                let mut world = self.0.borrow_mut();
                if let Some(message) = world.fail_attach {
                    anyhow::bail!("{message}");
                }
                let session = if capabilities.get("require_workspace") == Some(&json!(true)) {
                    workspace.to_owned()
                } else {
                    world.next_session += 1;
                    let session = format!("${}", world.next_session);
                    world.next_pane += 1;
                    world.next_tab += 1;
                    let (pane, tab) = (world.next_pane, world.next_tab);
                    world.panes.push((pane, session.clone(), tab));
                    session
                };
                world.requests.push((
                    session.clone(),
                    json!({"type": "attach", "workspace": workspace, "capabilities": capabilities}),
                ));
                Ok(FakeLink(self.0.clone(), session))
            }
        }

        impl Link for FakeLink {
            fn action(&mut self, request: Value) -> anyhow::Result<Value> {
                let mut world = self.0.borrow_mut();
                world.requests.push((self.1.clone(), request.clone()));
                Ok(match request["type"].as_str().unwrap() {
                    "create" => {
                        world.next_pane += 1;
                        let pane = world.next_pane;
                        let tab = if request["kind"] == "pane" {
                            let opener = request["session"].as_u64().unwrap();
                            world.panes.iter().find(|p| p.0 == opener).unwrap().2
                        } else {
                            world.next_tab += 1;
                            world.next_tab
                        };
                        world.panes.push((pane, self.1.clone(), tab));
                        json!({"created": pane, "tab": tab})
                    }
                    "session_transfer" => {
                        let destination = match request["destination"].as_str() {
                            Some(dest) => dest.to_owned(),
                            None => {
                                world.next_session += 1;
                                format!("${}", world.next_session)
                            }
                        };
                        let tab = request["tab"].as_u64().unwrap();
                        for pane in world.panes.iter_mut().filter(|p| p.2 == tab) {
                            pane.1 = destination.clone();
                        }
                        json!({"workspace": destination})
                    }
                    _ => json!({}),
                })
            }

            fn rpc(&mut self, pane: u64, method: &str, params: Value) -> anyhow::Result<Value> {
                self.0.borrow_mut().requests.push((
                    self.1.clone(),
                    json!({"type": "rpc", "session": pane, "method": method, "params": params}),
                ));
                Ok(json!({}))
            }

            fn tab_of(&self, pane: u64) -> Option<u64> {
                self.0.borrow().panes.iter().find(|p| p.0 == pane).map(|p| p.2)
            }

            fn panes(&self) -> Vec<u64> {
                self.0.borrow().panes.iter().filter(|p| p.1 == self.1).map(|p| p.0).collect()
            }

            fn revision(&self) -> u64 {
                1
            }

            fn workspace(&self) -> String {
                self.1.clone()
            }
        }

        let shell = json!({"program": "/bin/sh", "args": ["-i"], "login": false});
        let nav_a = json!({"overview": true, "pan_only": false, "center": [120.0, 80.0], "zoom": 1.5});
        let nav_b = json!({"overview": false, "pan_only": true, "center": [640.0, 360.0], "zoom": 0.75});
        let document = json!({
            "version": 1,
            "windows": [
                {
                    "workspace": "$1",
                    "active": 11,
                    "size": [1280, 800],
                    "position": [0, 0],
                    "plugin": "flat-3d",
                    "tabs": [
                        {"id": 10, "focused": "t1", "navigation": nav_a.clone(), "tree": {"windows": [
                            {"pane": "t1", "shown": true, "rect": {"rect2": [0, 0, 640, 800]}},
                            {"pane": "t2", "shown": true, "rect": {"rect2": [640, 0, 640, 800]}},
                        ]}},
                        {"id": 11, "focused": "t3", "navigation": nav_b.clone(), "tree": {"pane": "t3"}},
                    ],
                    "panes": [
                        {"id": 1, "cwd": "/work/alpha", "title": "kept", "font_size": 19, "shell": shell.clone()},
                        {"id": 2, "cwd": "/work/beta", "title": "peer", "shell": shell.clone()},
                        {"id": 3, "cwd": "/work/gamma", "shell": shell.clone()},
                    ],
                    "chromiums": [],
                },
                {
                    "workspace": "$2",
                    "active": 20,
                    "size": [1000, 700],
                    "position": [40, 40],
                    "plugin": "flat-2d",
                    "tabs": [
                        {"id": 20, "focused": "t4", "navigation": {"zoom": 3.0}, "tree": {"pane": "t4"}},
                    ],
                    "panes": [
                        {"id": 4, "cwd": "/work/other", "title": "other", "font_size": 15, "shell": shell.clone()},
                    ],
                    "chromiums": [],
                },
            ],
        });

        let world = Rc::new(RefCell::new(FakeWorld {
            next_pane: 100,
            next_tab: 200,
            next_session: 9,
            ..Default::default()
        }));
        let receipt = restore(&mut FakeOwner(world.clone()), &document);
        assert_eq!(super::super::restore_outcome(receipt.clone(), false).unwrap(), receipt);
        assert_eq!(receipt["sessions"], json!(["$10", "$11"]));
        assert_eq!(receipt["tabs"], json!({"10": 201, "11": 202, "20": 203}));
        assert_eq!(receipt["panes"], json!({"1": 101, "2": 102, "3": 103, "4": 104}));
        assert_eq!(
            super::super::saved_navigation(&document, &receipt),
            super::super::SavedNavigation(vec![(201, nav_a), (202, nav_b)]),
            "both tabs of windows[0] keep distinct cameras and windows[1] does not leak"
        );

        let world = world.borrow();
        let expected_spawn = |cwd: &str| json!({"cwd": cwd, "shell": "/bin/sh", "args": ["-i"], "login": false});
        let first_attach = &world.requests[0].1;
        assert_eq!(first_attach["type"], "attach");
        assert_eq!(first_attach["capabilities"]["spawn"], expected_spawn("/work/alpha"));
        let creates: Vec<&Value> = world.requests.iter().map(|(_, r)| r).filter(|r| r["type"] == "create").collect();
        assert_eq!(creates.len(), 3);
        assert_eq!(creates[0]["spawn"], expected_spawn("/work/beta"));
        assert_eq!(creates[1]["spawn"], expected_spawn("/work/gamma"));
        assert_eq!(creates[2]["spawn"], expected_spawn("/work/other"));
        for (pane, title) in [(101, "kept"), (102, "peer"), (104, "other")] {
            assert!(
                world.requests.iter().any(|(_, r)| {
                    r["type"] == "rpc"
                        && r["method"] == "window.set_title"
                        && r["session"] == pane
                        && r["params"]["title"] == title
                }),
                "missing restored title {title} for pane {pane}"
            );
        }
        for (pane, size) in [(101, 19), (104, 15)] {
            assert!(
                world.requests.iter().any(|(_, r)| {
                    r["type"] == "font_size"
                        && r["session"] == pane
                        && r["size"] == size
                        && r["remember"] == false
                }),
                "missing restored font_size {size} for pane {pane}"
            );
        }
        for (session, active_tab) in [("$10", 202), ("$11", 203)] {
            assert!(
                world.requests.iter().any(|(ws, r)| {
                    ws == session
                        && r["type"] == "workspace_edit"
                        && r["edit"] == json!({"op": "activate", "tab": active_tab})
                }),
                "missing activate tab {active_tab} on session {session}"
            );
        }

        // Error paths: invalid schema and attach failure must have no side effects.
        let invalid_world = Rc::new(RefCell::new(FakeWorld::default()));
        let invalid_receipt = restore(&mut FakeOwner(invalid_world.clone()), &json!({"version": 1, "windows": [{"panes": []}]}));
        assert_eq!(invalid_receipt, json!({"ok": false, "error": "Invalid checkpoint"}));
        assert_eq!(
            super::super::restore_outcome(invalid_receipt, false).unwrap_err().to_string(),
            "Invalid checkpoint"
        );
        assert!(invalid_world.borrow().requests.is_empty());
        assert!(invalid_world.borrow().panes.is_empty());

        let failed_world = Rc::new(RefCell::new(FakeWorld {
            fail_attach: Some("Wrong password"),
            ..Default::default()
        }));
        let failed_receipt = restore(&mut FakeOwner(failed_world.clone()), &document);
        assert_eq!(failed_receipt, json!({"ok": false, "error": "Wrong password"}));
        assert_eq!(
            super::super::restore_outcome(failed_receipt, false).unwrap_err().to_string(),
            "Wrong password"
        );
        assert!(failed_world.borrow().requests.is_empty());
        assert!(failed_world.borrow().panes.is_empty());

        // LocalWindow::connect rejects corrupt or invalid prepared files before
        // starting or touching any server descriptor.
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let receipt_path = dir.path().join("receipt.json");
        let launch = graffitty_client_core::server::Launch {
            binary: dir.path().join("nonexistent-gft"),
            shell: None,
            working_directory: Some(dir.path().to_owned()),
        };

        let corrupt = dir.path().join("corrupt.json");
        std::fs::write(&corrupt, b"{not-json").unwrap();
        assert!(
            crate::checkpoints::LocalWindow::connect(Some(&descriptor), &launch, AttachOptions::default(), Some(&corrupt))
                .err()
                .is_some()
        );
        assert!(!receipt_path.exists());
        assert!(!descriptor.exists());

        let invalid_prepared = dir.path().join("invalid.json");
        std::fs::write(
            &invalid_prepared,
            serde_json::to_vec(&json!({"version": 1, "receipt": receipt_path, "windows": [{"panes": []}]})).unwrap(),
        )
        .unwrap();
        let invalid_error = crate::checkpoints::LocalWindow::connect(
            Some(&descriptor),
            &launch,
            AttachOptions::default(),
            Some(&invalid_prepared),
        )
        .err()
        .expect("invalid checkpoint must fail LocalWindow::connect");
        assert_eq!(invalid_error.to_string(), "Invalid checkpoint");
        let written_receipt: Value = serde_json::from_slice(&std::fs::read(&receipt_path).unwrap()).unwrap();
        assert_eq!(written_receipt, json!({"ok": false, "error": "Invalid checkpoint"}));
        assert!(!descriptor.exists(), "invalid prepared document must never start a server");
    }
}
