//! Select a server catalog independently of which window has focus.
use super::*;

pub(super) struct AgentSource<'a> {
    pub sessions: std::rc::Rc<Value>,
    pub catalog: &'a Desktop,
    pub active: Option<&'a Desktop>,
}

/// Whether a window can take an agent's focus now.
fn live(ui: &Desktop) -> bool {
    !ui.messages.server_lost() && ui.workspace_topology_ready && !ui.workspace.is_empty()
}

/// Whether the server's agents are known. They belong to the server, not to
/// the session in front: a window between two sessions still lists them. Only
/// a server that has not named its epoch must finish its first session, which
/// settles the rows' identity.
fn listed(ui: &Desktop) -> bool {
    !ui.messages.server_lost() && (!ui.attention.epoch().is_empty() || live(ui))
}

pub(super) fn agent_sources<'a>(ui: &'a Desktop, cx: &'a App) -> Vec<AgentSource<'a>> {
    let active = cx.active_window().map(|w| w.window_id());
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for view in std::iter::once(ui).chain(ui.other_desktops(cx).into_iter().map(|(_, view)| view)) {
        if listed(view) {
            groups
                .entry((
                    view.session_group(),
                    view.attention.epoch(),
                    view.attention
                        .epoch()
                        .is_empty()
                        .then_some(view.strip_owner),
                ))
                .or_default()
                .push(view);
        }
    }
    groups
        .into_values()
        .filter_map(|views| {
            let catalogs: Vec<_> = views
                .iter()
                .map(|view| view.attention.inventory.borrow().clone())
                .collect();
            let i =
                agent_catalog::newest(catalogs.iter().map(|c| (c.revision, c.sessions.as_ref())))?;
            let inventory = &catalogs[i];
            for peer in &views {
                inventory.share(&mut peer.attention.inventory.borrow_mut());
            }
            let active = views.iter().copied().find(|view| {
                !view.background_server && active == Some(view.host_window.window_id())
            });
            Some(AgentSource {
                sessions: inventory.sessions.clone(),
                catalog: views[i],
                active,
            })
        })
        .collect()
}

impl Desktop {
    pub(crate) fn remember_agent_catalog(&self, cx: &App) {
        if self
            .attention
            .inventory
            .borrow_mut()
            .receive(self.attention.catalog_revision, &self.sessions)
        {
            self.share_agent_catalog(cx);
        }
    }

    pub(crate) fn share_agent_catalog(&self, cx: &App) {
        if self.attention.epoch().is_empty() {
            return;
        }
        let inventory = self.attention.inventory.borrow();
        for (_, peer) in self.other_desktops(cx) {
            if peer.session_group() == self.session_group()
                && peer.attention.epoch() == self.attention.epoch()
            {
                inventory.share(&mut peer.attention.inventory.borrow_mut());
            }
        }
    }

    pub(super) fn agent_destination<'a>(&'a self, id: &str, cx: &'a App) -> Option<&'a Desktop> {
        let (group, epoch, address) = agent_catalog::split(id)?;
        let (ws, _) = address.rsplit_once('/')?;
        let views: Vec<_> = std::iter::once(self)
            .chain(self.other_desktops(cx).into_iter().map(|(_, view)| view))
            .filter(|view| {
                view.session_group() == group
                    && view.attention.epoch() == epoch
                    && (!epoch.is_empty() || std::ptr::eq(*view, self))
                    && live(view)
            })
            .collect();
        agent_catalog::destination(views.iter().map(|ui| ui.workspace.as_str()), ws)
            .map(|i| views[i])
    }

    pub(super) fn agent_elsewhere(&self, id: &str, cx: &App) -> bool {
        self.agent_destination(id, cx)
            .is_some_and(|view| !std::ptr::eq(view, self))
    }
}
