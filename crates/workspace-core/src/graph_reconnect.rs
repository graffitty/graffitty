use super::*;

impl Graph {
    /// Validate the whole drag before publishing its new routes or revoking deliveries.
    pub fn reconnect(
        &mut self,
        originals: &[graffitty_protocol::graph::Edge],
        output: bool,
        node: &str,
        port: &str,
        persist_routes: impl FnOnce(&[(String, String)]) -> Result<()>,
    ) -> Result<()> {
        let first = originals.first().ok_or("No wire selected")?;
        let mut changes = Vec::new();
        let mut destinations = HashSet::new();
        for old in originals {
            if (output && (old.from != first.from || old.from_port != first.from_port))
                || (!output && originals.len() != 1)
            {
                return Err("Choose a single socket".into());
            }
            let key = old.key();
            let existing = self.edges.get(&key).ok_or("The wire was removed")?;
            if serde_json::from_value::<graffitty_protocol::graph::Edge>(existing.clone())
                .map_err(|e| e.to_string())?
                != *old
            {
                return Err("The wire changed during the drag".into());
            }
            let mut params = existing.clone();
            let (end, socket) = if output {
                ("from", "from_port")
            } else {
                ("to", "to_port")
            };
            params[end] = json!(node);
            params[socket] = json!(port);
            let read_node = |end| {
                serde_json::from_value(
                    self.nodes
                        .get(string(&params, end))
                        .ok_or("Unknown node")?
                        .clone(),
                )
                .map_err(|e| e.to_string())
            };
            let new = graffitty_protocol::graph::connection(
                &params,
                &read_node("from")?,
                &read_node("to")?,
                |_| None,
            )?;
            let new_key = new.key();
            if self.edges.contains_key(&new_key) || !destinations.insert(new_key.clone()) {
                return Err("That connection already exists".into());
            }
            changes.push((
                key,
                new_key,
                serde_json::to_value(new).map_err(|e| e.to_string())?,
            ));
        }
        persist_routes(
            &changes
                .iter()
                .map(|(old, new, _)| (old.clone(), new.clone()))
                .collect::<Vec<_>>(),
        )?;
        for (old, new, mut edge) in changes {
            self.edges.remove(&old);
            self.revision += 1;
            edge["revision"] = json!(self.revision);
            edge["created_revision"] = json!(self.revision);
            self.edges.insert(new, edge);
        }
        self.revoke();
        self.notification_revision = self.notification_revision.wrapping_add(1);
        Ok(())
    }
}
