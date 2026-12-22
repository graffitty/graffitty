use super::*;
use anyhow::Context as _;

#[derive(Debug, Default)]
pub(super) enum Trial {
    #[default]
    Open,
    OpenEditor(u64),
    Reply { owner: u64, tree: u64, ticket: u64 },
    Focus { owner: u64, tree: u64, editor: u64 },
    Close { owner: u64, tree: u64, editor: u64 },
    Done { owner: u64, tree: u64, editor: u64 },
}

impl Trial {
    pub(super) fn step(&mut self, ui: &mut Desktop, cx: &mut Context<Desktop>) -> Result<bool> {
        match *self {
            Self::Open if ui.workspace_topology_ready && !ui.frames.is_empty() => {
                let Some(owner) = ui.pane else { return Ok(false) };
                ui.perform(Action::ToggleFiletree, cx)?;
                *self = Self::OpenEditor(owner);
            }
            Self::OpenEditor(owner) if ui.filetree.is_none() => {
                let Some(tree) = ui.metadata.iter().find_map(|(&id, m)|
                    (m["filetree"]["owner"].as_u64() == Some(owner)).then_some(id))
                else { return Ok(false) };
                let ticket = ui.connection.client.request_async(json!({"type":"rpc",
                    "session":tree, "method":"filetree.open_file",
                    "params":{"path":std::env::var("GRAFFITTY_FILETREE_TEST_FILE")?}}))?;
                *self = Self::Reply { owner, tree, ticket };
            }
            Self::Reply { owner, tree, ticket } => {
                let Some(reply) = ui.connection.client.take_reply(ticket) else { return Ok(false) };
                let reply = reply?;
                let editor = reply["result"]["pane"].as_str().and_then(pane_id::parse)
                    .with_context(|| format!("open_file returned {reply}"))?;
                *self = Self::Focus { owner, tree, editor };
            }
            Self::Focus { owner, tree, editor } if ui.frames.contains_key(&editor) => {
                ui.click_pane(editor, cx);
                *self = Self::Close { owner, tree, editor };
            }
            Self::Close { owner, tree, editor } if ui.pane == Some(editor)
                && ui.pane_focus_ticket.is_none() && ui.workspace_topology_ready
                && ui.workspace_requests.is_empty() => {
                let Some(mut theme) = ui.published_themes.get(&owner).cloned() else { return Ok(false) };
                anyhow::ensure!(ui.subscribed.contains(&SessionId(tree)));
                anyhow::ensure!(ui.metadata[&editor]["filetree_owner"].as_u64() == Some(tree));
                let rects = ui.navigation_rects();
                let source = rects[&pane_id::address(owner)];
                anyhow::ensure!(rects[&pane_id::address(tree)][0] < source[0], "Tree must open left of owner");
                anyhow::ensure!(rects[&pane_id::address(editor)][1] < source[1], "Editor must open above owner");
                ui.perform(Action::ToggleFiletree, cx)?;
                anyhow::ensure!(ui.filetree.as_ref().and_then(|toggle| toggle.closing) == Some(tree));
                theme.background = [29, 71, 113];
                for id in [tree, owner] {
                    ui.published_themes.remove(&id);
                    ui.pending_themes.insert(id, theme.clone());
                }
                ui.flush_terminal_themes()?;
                anyhow::ensure!(ui.published_themes.get(&owner) == Some(&theme));
                anyhow::ensure!(!ui.published_themes.contains_key(&tree) && !ui.pending_themes.contains_key(&tree));
                *self = Self::Done { owner, tree, editor };
            }
            Self::Done { owner, tree, editor } if ui.filetree.is_none()
                && !ui.metadata.contains_key(&tree) && ui.pane == Some(owner) => {
                let viewer = ui.metadata.get(&editor).context("Closing the tree removed the editor")?;
                anyhow::ensure!(viewer["filetree_owner"].is_null(), "Editor still belongs to the closed tree");
                anyhow::ensure!(ui.frames.contains_key(&editor), "Detached editor lost its frame");
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
