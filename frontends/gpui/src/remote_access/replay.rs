use super::*;
use anyhow::Context as _;

impl Desktop {
    pub(crate) fn replay_credential_validation(&self, cx: &mut Context<Self>) -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let mut dialog = Settings::new(cx.weak_entity(), cx.focus_handle());
        dialog.auth_path = fixture.path().join("auth.json");
        dialog.telegram = true;
        for (field, value) in [
            (Input::Ip, "127.0.0.1"),
            (Input::Port, "7183"),
            (Input::Token, "123:fixture"),
            (Input::Chat, "100"),
        ] {
            dialog.fields[field as usize] = Field::new(value.into());
        }
        let writes = Cell::new(0);
        let record = |_: &str, _: &str, _: &str| {
            writes.set(writes.get() + 1);
            Ok(())
        };
        for (field, bad, message) in [
            (Input::Password, "mismatch", "Passwords do not match"),
            (Input::Chat, "unknown", "Enter a numeric Telegram chat ID"),
            (
                Input::Profile,
                "two words",
                "Invalid Telegram credential name",
            ),
        ] {
            dialog.manual = field == Input::Password;
            let original =
                std::mem::replace(&mut dialog.fields[field as usize], Field::new(bad.into()));
            anyhow::ensure!(
                dialog.staged_settings(record) == Err(message.into()),
                "Unexpected validation for {field:?}"
            );
            anyhow::ensure!(
                writes.get() == 0
                    && !dialog.saved_token
                    && dialog.text(Input::Token) == "123:fixture"
            );
            dialog.fields[field as usize] = original;
        }
        let rejected = dialog.staged_settings(|_, _, _| Err("Fixture store unavailable".into()));
        anyhow::ensure!(
            rejected == Err("Fixture store unavailable".into())
                && !dialog.saved_token
                && dialog.text(Input::Token) == "123:fixture"
        );
        let result = dialog
            .staged_settings(|profile, token, chat| {
                assert_eq!(
                    (profile, token, chat),
                    (DEFAULT_PROFILE, "123:fixture", "100")
                );
                record(profile, token, chat)
            })
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        anyhow::ensure!(
            writes.get() == 1 && dialog.saved_token && dialog.text(Input::Token).is_empty()
        );
        anyhow::ensure!(
            result["type"] == "auth_reload"
                && result["auth"]["telegram_credential"] == DEFAULT_PROFILE
        );

        // Mirrors `remote_access_settings_smoke.gd`: initial secret concealment,
        // manual-only empty-password refusal without invoking credential saves,
        // manual-only persistence & reopen restoration via `auth::Config::load`,
        // and returning to temporary mode clearing the manual password while
        // restoring length 6.
        let mode_fixture = tempfile::tempdir()?;
        let auth_path = mode_fixture.path().join("auth.json");
        let owner = cx.weak_entity();
        let entity = cx.new(|cx| Settings::new(owner.clone(), cx.focus_handle()));
        let saved_manual = entity.update(cx, |view, cx| -> Result<Value> {
            anyhow::ensure!(
                view.revealed == [false; 4],
                "Remote Access Settings must start with all secrets concealed"
            );
            view.install(
                &json!({
                    "auth_path": auth_path,
                    "bind_address": "127.0.0.1",
                    "port": 7183,
                    "manual": false,
                    "temporary_password_length": 6,
                    "remote": {"token": "abc234"}
                }),
                cx,
            );
            anyhow::ensure!(view.ready && view.sharing && !view.manual && view.temporary == "abc234");
            anyhow::ensure!(!view.editable(Input::Password) && !view.editable(Input::Confirm));
            view.manual = true;
            anyhow::ensure!(view.editable(Input::Password) && view.editable(Input::Confirm));
            let mode_writes = Cell::new(0);
            anyhow::ensure!(
                view.staged_settings(|_, _, _| {
                    mode_writes.set(mode_writes.get() + 1);
                    Ok(())
                }) == Err("Set a manual password before disabling temporary passwords".into()),
                "Manual-only mode must reject an empty password when none is saved"
            );
            anyhow::ensure!(
                mode_writes.get() == 0 && !auth_path.exists(),
                "Rejected manual-only save must not invoke credential writes or create auth.json"
            );
            view.fields[Input::Password as usize] = Field::new("test-only manual password".into());
            view.fields[Input::Confirm as usize] = Field::new("test-only manual password".into());
            let staged = view
                .staged_settings(|_, _, _| {
                    mode_writes.set(mode_writes.get() + 1);
                    Ok(())
                })
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            anyhow::ensure!(
                mode_writes.get() == 0
                    && staged["type"] == "auth_reload"
                    && staged["auth"]["password"].is_object(),
                "Manual-only save must emit a password verifier"
            );
            Ok(staged)
        })?;
        std::fs::write(&auth_path, serde_json::to_vec(&saved_manual["auth"])?)?;
        let persisted = auth::Config::load(&auth_path).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            persisted.password.is_some() && persisted.temporary_password_length == 6,
            "Persisted manual-only auth.json must reload with a password verifier"
        );
        let reopened = cx.new(|cx| Settings::new(owner, cx.focus_handle()));
        let reverted = reopened.update(cx, |view, cx| -> Result<Value> {
            view.install(
                &json!({
                    "auth_path": auth_path,
                    "bind_address": "127.0.0.1",
                    "port": 7183,
                    "manual": persisted.password.is_some(),
                    "temporary_password_length": persisted.temporary_password_length,
                    "remote": {"token": ""}
                }),
                cx,
            );
            anyhow::ensure!(
                view.manual && view.permanent && view.temporary.is_empty() && view.revealed == [false; 4],
                "Reopening settings must preserve manual-only mode and conceal secrets"
            );
            view.manual = false;
            anyhow::ensure!(!view.editable(Input::Password) && !view.editable(Input::Confirm));
            let reverted = view
                .staged_settings(|_, _, _| Ok(()))
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            anyhow::ensure!(
                reverted["type"] == "auth_reload"
                    && reverted["auth"]["password"].is_null()
                    && reverted["auth"]["temporary_password_length"] == 6,
                "Temporary mode must clear the manual password and keep length 6"
            );
            Ok(reverted)
        })?;
        std::fs::write(&auth_path, serde_json::to_vec(&reverted["auth"])?)?;
        let restored = auth::Config::load(&auth_path).map_err(anyhow::Error::msg)?;
        anyhow::ensure!(
            restored.password.is_none() && restored.temporary_password_length == 6,
            "Reloaded temporary-mode auth.json must clear the manual password and keep length 6"
        );
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Reconnect {
    second: Option<WindowHandle<Desktop>>,
    unrelated: Option<u64>,
    restored_subscribed: Option<Vec<graffitty_protocol::SessionId>>,
    /// The restored pane whose theme the new connection must receive again.
    theme_pane: Option<u64>,
}

impl Reconnect {
    pub(crate) fn step(&mut self, ui: &mut Desktop, cx: &mut Context<Desktop>) -> Result<bool> {
        let Some(second) = self.second else {
            if ui.workspace_topology_ready {
                self.second = Some(ui.new_window(None, cx)?);
            }
            return Ok(false);
        };
        second.update(cx, |peer, _, cx| -> Result<bool> {
            if !peer.workspace_topology_ready {
                return Ok(false);
            }
            if let Some(ticket) = self.unrelated {
                // Its first scene on the new connection schedules and sends the theme.
                if self.theme_pane.is_some_and(|pane| !peer.published_themes.contains_key(&pane)) {
                    return Ok(false);
                }
                let Some(reply) = peer.connection.client.take_reply(ticket) else {
                    return Ok(false);
                };
                reply?;
                if let Some(expected) = &self.restored_subscribed {
                    anyhow::ensure!(
                        peer.connection.client.subscribed() == expected.as_slice()
                            && &peer.subscribed == expected,
                        "reconnect did not re-subscribe restored panes after topology: client={:?} window={:?} expected={:?}",
                        peer.connection.client.subscribed(),
                        peer.subscribed,
                        expected,
                    );
                    anyhow::ensure!(
                        peer.pending_terminal_assets.is_empty(),
                        "deferred terminal asset requests did not flush after reconnect: {:?}",
                        peer.pending_terminal_assets,
                    );
                    anyhow::ensure!(
                        peer.messages.latest().is_none(),
                        "unexpected reconnect error notice: {:?}",
                        peer.messages.latest()
                    );
                }
                let dialog = peer.remote_access.window.unwrap().read(cx)?;
                anyhow::ensure!(
                    !dialog.ready
                        && !dialog.busy
                        && dialog.status == Some("Session connection closed".into())
                );
                let handle = peer.remote_access.window.unwrap();
                handle.update(cx, |view, _, cx| {
                    view.save(cx);
                    view.regenerate(cx);
                })?;
                anyhow::ensure!(peer.remote_access.requests.is_empty());
                peer.show_remote_settings(cx)?;
                anyhow::ensure!(handle.read(cx)?.busy && !handle.read(cx)?.ready);
                anyhow::ensure!(peer.remote_access.requests.len() == 1);
                peer.cancel_remote_settings(cx);
                handle.update(cx, |view, _, _| view.ready = true)?;
                peer.cancel_remote_settings(cx);
                anyhow::ensure!(!handle.read(cx)?.ready);
                return Ok(true);
            }
            peer.show_remote_settings(cx)?;
            let handle = peer.remote_access.window.unwrap();
            handle.update(cx, |view, _, _| view.ready = true)?;
            // Exercise the save-reply route with a read-only owner request.
            let ticket = peer
                .connection
                .client
                .request_async(json!({"type":"auth_settings"}))?;
            peer.remote_access
                .requests
                .push((ticket, handle, Request::Save));
            let temp = tempfile::tempdir()?;
            let folder = temp.path().join("TemporaryItems/NSIRD_reconnect");
            std::fs::create_dir_all(&folder)?;
            let screenshot = folder.join("screen.png");
            std::fs::write(&screenshot, b"fixture")?;
            let pane = peer.pane.context("missing terminal pane")?;
            peer.paste_file_paths(pane, vec![screenshot], cx)?;
            anyhow::ensure!(peer.staged_drops.len() == 1);
            let shown_before = peer.subscribed.clone();
            anyhow::ensure!(
                !shown_before.is_empty() && peer.tab.is_some() && shown_before.contains(&SessionId(pane)),
                "expected visible subscribed panes before reconnect"
            );
            let fake_browser = pane_id::CHROMIUM_BASE + 999;
            peer.metadata.insert(
                fake_browser,
                json!({"owner": pane, "state": {"chromiumId": 1}}),
            );
            peer.browser_pages.insert(fake_browser, [1280, 720]);
            peer.video_viewports.insert(fake_browser, 720);
            let connection =
                Desktop::attach_workspace(&peer.connection.descriptor, peer.workspace.clone())?;
            anyhow::ensure!(peer.sessions_listed(), "missing initial session list");
            peer.adopt_connection(connection, cx)?;
            anyhow::ensure!(!peer.sessions_listed(), "reconnect retained the old session list");
            anyhow::ensure!(peer.start_candidate().is_none(), "reconnect offered a stale workspace");
            anyhow::ensure!(
                peer.published_themes.is_empty(),
                "a new connection must publish terminal themes again"
            );
            self.theme_pane = Some(pane);
            anyhow::ensure!(peer.remote_access.requests.is_empty());
            anyhow::ensure!(peer.staged_drops.is_empty());
            anyhow::ensure!(
                peer.video_viewports.is_empty() && peer.browser_pages.is_empty(),
                "new connection should invalidate cached video viewports and browser page sizes"
            );
            anyhow::ensure!(
                !peer.workspace_topology_ready && peer.connection.client.subscribed().is_empty(),
                "fresh connection should start without topology or pane subscriptions"
            );
            // Reselecting the previous tab before topology arrives (mobile activation
            // during reconnect) must defer `subscribe` until matching topology returns.
            peer.select(peer.tab)?;
            anyhow::ensure!(
                peer.connection.client.subscribed().is_empty(),
                "reconnect subscribed before topology arrived: {:?}",
                peer.connection.client.subscribed()
            );
            anyhow::ensure!(
                peer.subscribed == shown_before,
                "previous tab panes should remain displayed while subscription is deferred"
            );
            // Automatic browser resize, quality hints and terminal asset requests must
            // also defer until topology + subscription return without dropping assets.
            let queued_requests = peer.requests.len();
            peer.size_browser_pages(&BTreeMap::from([(fake_browser, [1280., 720.])]))?;
            anyhow::ensure!(
                peer.browser_pages.is_empty() && peer.requests.len() == queued_requests,
                "browser resize ran before topology arrived"
            );
            peer.sync_video_viewports(BTreeMap::from([(fake_browser, 720)]));
            anyhow::ensure!(
                peer.video_viewports.is_empty(),
                "chromium_stream ran before topology arrived"
            );
            let deferred_asset =
                graffitty_protocol::terminal_scene::AssetKey("a".repeat(64));
            peer.pending_terminal_assets
                .entry(pane)
                .or_default()
                .insert(deferred_asset.clone());
            peer.flush_terminal_assets()?;
            anyhow::ensure!(
                peer.pending_terminal_assets
                    .get(&pane)
                    .is_some_and(|assets| assets.contains(&deferred_asset)),
                "queued terminal asset request was dropped or sent before topology"
            );
            self.restored_subscribed = Some(shown_before);
            // The fixture has no real browser or image. Remove the synthetic
            // records before the new connection can send requests for them.
            peer.metadata.remove(&fake_browser);
            peer.pending_terminal_assets.remove(&pane);
            peer.poll_staged_drops(cx);
            let dialog = handle.read(cx)?;
            anyhow::ensure!(
                !dialog.ready,
                "Old Access Settings can still save to the replacement connection"
            );
            self.unrelated = Some(
                peer.connection
                    .client
                    .request_async(json!({"type":"auth_settings"}))?,
            );
            Ok(false)
        })?
    }
}
