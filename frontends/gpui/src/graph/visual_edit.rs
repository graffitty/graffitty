//! Retry only reroute edits. Never resubmit an old tab over a newer pane layout.
use super::*;
use graffitty_workspace_core::tiling::{GraphVisual, TabLayout};

pub(crate) struct VisualEdit {
    workspace: String,
    tab: u64,
    before: GraphVisual,
    after: GraphVisual,
}

fn request(tab: u64, revision: u64, layout: &TabLayout) -> Value {
    json!({"type":"workspace_edit","expected_revision":revision,
        "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}})
}

impl VisualEdit {
    fn retry(self, current: &Snapshot) -> Option<Value> {
        let mut layout = current.layout.tabs.get(&self.tab)?.clone();
        if layout.graph_visual != self.before {
            return None;
        }
        layout.graph_visual = self.after;
        Some(request(self.tab, current.revision, &layout))
    }
}

impl Desktop {
    pub(super) fn request_graph_visual(&mut self, tab: u64, after: GraphVisual) -> Result<()> {
        let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else {
            return Ok(());
        };
        let before = std::mem::replace(&mut layout.graph_visual, after);
        if before == layout.graph_visual {
            return Ok(());
        }
        let ticket =
            self.connection
                .client
                .request_async(request(tab, self.state.revision, &layout))?;
        self.graph.visual_edits.insert(
            ticket,
            VisualEdit {
                workspace: self.workspace.clone(),
                tab,
                before,
                after: layout.graph_visual,
            },
        );
        self.requests.push((ticket, None));
        Ok(())
    }

    // None means the replacement ticket now owns the reply and undo tracking.
    pub(crate) fn finish_visual_request(&mut self, id: u64, raw: Value) -> Option<Result<Value>> {
        let edit = self.graph.visual_edits.remove(&id)?;
        if raw["type"] != "error" {
            return Some(Ok(raw));
        }
        let error = ServerError::from_reply(&raw);
        if error.message.starts_with("Workspace revision conflict:")
            && self.workspace_topology_ready
            && self.workspace_requests.is_empty()
            && edit.workspace == self.workspace
            && raw["workspace"] == self.workspace
            && let Ok(snapshot) = serde_json::from_value::<Snapshot>(raw["workspace_state"].clone())
            && snapshot.validate().is_ok()
            && let Some(value) = edit.retry(&snapshot)
        {
            // A second conflict is surfaced through the ordinary reply path.
            match self.connection.client.request_async(value) {
                Ok(ticket) => {
                    self.graph.undo.replace_visual_ticket(id, ticket);
                    self.requests.push((ticket, None));
                    return None;
                }
                Err(e) => return Some(Err(e.into())),
            }
        }
        Some(Err(error.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::{GraphVisual, Snapshot, TabLayout, VisualEdit};
    use graffitty_workspace_core::tiling::Reroute;

    #[test]
    fn retry_preserves_new_layout_and_refuses_competing_reroutes() {
        let mut current = Snapshot::default();
        current.revision = 6415;
        let mut after = GraphVisual::default();
        after
            .reroutes
            .insert("bend".into(), Reroute { position: [1., 2.] });
        let edit = || VisualEdit {
            workspace: String::new(),
            tab: 1,
            before: GraphVisual::default(),
            after: after.clone(),
        };
        assert!(edit().retry(&current).is_none());
        current.layout.tabs.insert(
            1,
            TabLayout {
                gap: Some(12.),
                ..Default::default()
            },
        );
        let value = edit().retry(&current).unwrap();
        assert_eq!(value["expected_revision"], 6415);
        let applied: TabLayout = serde_json::from_value(value["edit"]["layout"].clone()).unwrap();
        assert_eq!(applied.gap, Some(12.));
        assert_eq!(applied.graph_visual, after);
        let tab = current.layout.tabs.get_mut(&1).unwrap();
        tab.graph_visual = after.clone();
        tab.graph_visual.reroutes.get_mut("bend").unwrap().position = [3., 4.];
        assert!(edit().retry(&current).is_none());
    }
}
