//! Filetree panes use the owning server's Neovim process and terminal replication.
use super::*;

enum Phase {
    /// Wait for pending workspace layout edits to settle before sending the RPC
    /// (`WorkspaceFiletree.gd`: `await backend.flush_workspace(host, id)`).
    Flushing { session: u64, focus_tree: bool },
    /// `filetree.toggle` RPC in flight.
    WaitingReply { ticket: u64 },
    /// Reply returned a focus target; wait for it to subscribe (and any closing
    /// filetree pane to leave metadata).
    WaitingTarget { target: u64 },
}

pub struct Toggle {
    tab: u64,
    workspace: String,
    phase: Phase,
    pub(super) closing: Option<u64>,
    started: std::time::Instant,
}

impl Desktop {
    fn filetree_layout_pending(&self) -> bool {
        !self.workspace_topology_ready
            || self.pending_drop.is_some()
            || self.pane_focus_ticket.is_some()
            || self.pending_pane_focus.is_some()
            || !self.workspace_requests.is_empty()
    }

    pub fn toggle_filetree(&mut self, focus: bool) -> Result<()> {
        if self.filetree.is_some() {
            return Ok(());
        }
        let (Some(tab), Some(mut id)) = (self.tab, self.pane) else {
            return Ok(());
        };
        if id >= pane_id::CHROMIUM_BASE {
            let Some(owner) = self.metadata.get(&id).and_then(|m| m["owner"].as_u64()) else {
                return Ok(());
            };
            if !self
                .metadata
                .get(&owner)
                .is_some_and(|m| m["filetree_owner"].is_u64())
            {
                return Ok(());
            }
            id = owner;
        }
        let owner = self
            .metadata
            .get(&id)
            .and_then(|m| m["filetree"]["owner"].as_u64())
            .unwrap_or(id);
        let closing = self.metadata.iter().find_map(|(&tree, m)| {
            (m["filetree"]["owner"].as_u64() == Some(owner)).then_some(tree)
        }).or_else(|| {
            let tree = self.metadata.get(&id)?["filetree_owner"].as_u64()?;
            self.metadata.get(&tree)?["filetree"].is_object().then_some(tree)
        });
        self.publish_pane_focus()?;
        self.filetree = Some(Toggle {
            tab,
            workspace: self.workspace.clone(),
            phase: Phase::Flushing {
                session: id,
                focus_tree: focus,
            },
            closing,
            started: std::time::Instant::now(),
        });
        let _ = self.poll_filetree()?;
        Ok(())
    }

    pub fn poll_filetree(&mut self) -> Result<bool> {
        let Some(mut toggle) = self.filetree.take() else {
            return Ok(false);
        };
        if self.workspace != toggle.workspace || self.tab != Some(toggle.tab) {
            if let Phase::WaitingReply { ticket } = toggle.phase {
                let _ = self.connection.client.cancel_request(ticket);
            }
            return Ok(false);
        }
        if let Phase::Flushing {
            session,
            focus_tree,
        } = toggle.phase
        {
            self.publish_pane_focus()?;
            if !self.filetree_layout_pending() {
                let ticket = self.connection.client.request_async(json!({
                    "type": "rpc",
                    "method": "filetree.toggle",
                    "session": session,
                    "params": {"focus": focus_tree},
                }))?;
                toggle.phase = Phase::WaitingReply { ticket };
            }
        }
        if let Phase::WaitingReply { ticket } = toggle.phase
            && let Some(reply) = self.connection.client.take_reply(ticket)
        {
            let value = match reply {
                Ok(v) => v,
                Err(e) => {
                    self.messages.record(e.to_string());
                    return Ok(true);
                }
            };
            if let Some(err) = value["error"]["message"].as_str() {
                self.messages.record(err.into());
                return Ok(true);
            }
            if let Some(target) = value["result"]["focus"].as_str().and_then(pane_id::parse) {
                toggle.phase = Phase::WaitingTarget { target };
            } else {
                self.settle.wake();
                return Ok(false);
            }
        }
        if let Phase::WaitingTarget { target } = toggle.phase
            && self.subscribed.contains(&SessionId(target))
            && toggle
                .closing
                .is_none_or(|id| !self.metadata.contains_key(&id))
        {
            self.pane = Some(target);
            self.request_pane_focus(target)?;
            self.settle.wake();
            return Ok(true);
        }
        // Enforce the 10 s timeout across all phases (including an in-flight RPC)
        // so a hung reply never permanently locks filetree toggles.
        if toggle.started.elapsed() < std::time::Duration::from_secs(10) {
            self.filetree = Some(toggle);
        } else {
            if let Phase::WaitingReply { ticket } = toggle.phase {
                let _ = self.connection.client.cancel_request(ticket);
            }
            // WorkspaceFiletree.gd: confirm timeout posts an error in Messages.
            self.messages.record(self.label(
                "The filetree's server did not confirm the pane layout. Check its connection and try again.",
            ));
            return Ok(true);
        }
        Ok(false)
    }
}
