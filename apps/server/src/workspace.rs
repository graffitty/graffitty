//! Canonical workspace persistence and session membership.
use graffitty_protocol::pane_id::address as pane_address;
use crate::{Error, Server};
use graffitty_workspace_core::{
    state::{Authority, Edit, Snapshot},
    tiling::{Side, TabLayout, Window},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub struct PaneTransfer<'a> {
    pub anchor: &'a str,
    pub keys: std::collections::BTreeSet<String>,
    pub destination_tab: u64,
    pub placement: graffitty_workspace_core::state::DropPlacement,
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u32,
    epoch: String,
    workspaces: BTreeMap<String, Snapshot>,
}
pub struct Store {
    pub fault: Option<graffitty_protocol::storage::StorageFault>,
    path: PathBuf,
    epoch: String,
    workspaces: BTreeMap<String, Authority>,
}
impl Store {
    pub fn new(descriptor: &Path, epoch: &str, adopting_003: bool) -> Result<Self, Error> {
        let path = descriptor.with_extension("workspace.json");
        let mut workspaces = BTreeMap::new();
        let mut upgraded = false;
        if path.is_file() {
            // Session IDs belong to one owner epoch. A new daemon must not give
            // freshly allocated PTYs a previous daemon's identity/layout.
            let metadata = fs::metadata(&path)?;
            if metadata.len() <= 16 * 1024 * 1024 {
                let document = serde_json::from_slice::<Value>(&fs::read(&path)?).and_then(|mut value| {
                    if adopting_003 && value["version"] == 1 && value["epoch"] == epoch {
                        // Only terminals survive the 0.0.3 holder handover.
                        // Reconciliation drops old browser windows once the server adopts its PTYs.
                        if let Some(spaces) = value["workspaces"].as_object_mut() {
                            for space in spaces.values_mut() {
                                if let Some(tabs) = space["layout"]["tabs"].as_object_mut() {
                                    for tab in tabs.values_mut() {
                                        if tab["windows"].as_array().is_some_and(|windows| windows.iter().any(|w| w["key"].as_str().is_some_and(|s| s.starts_with('%')))) {
                                            crate::holder_upgrade::layout(tab);
                                            upgraded = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    serde_json::from_value::<Document>(value)
                });
                if let Ok(document) = document {
                    if document.version == 1 && document.epoch == epoch {
                        for (name, state) in document.workspaces {
                            workspaces.insert(
                                name,
                                Authority::from_snapshot(state).map_err(|e| e.to_string())?,
                            );
                        }
                    }
                }
            }
        }
        let mut store = Self { fault: None, path, epoch: epoch.into(), workspaces };
        if upgraded { store.persist_all(None)?; }
        Ok(store)
    }
    pub fn snapshot(&self, workspace: &str) -> Snapshot {
        self.workspaces
            .get(workspace)
            .map(|v| v.snapshot().clone())
            .unwrap_or_default()
    }
    #[cfg(test)]
    pub(crate) fn sync(&mut self, name: &str, live: &[(u64, Window)]) -> Result<(), Error> {
        self.reconcile(name, live, false)
    }
    pub fn pane_rect(&self, workspace: &str, tab: u64, key: &str) -> Option<[f64; 4]> {
        let tab = self.workspaces.get(workspace)?.snapshot().layout.tabs.get(&tab)?;
        Some(tab.window(key)?.rect.map(f64::from))
    }
    /// Whether an edit made at `revision` still applies to this workspace
    /// (see [`Authority::accepts`]).
    pub fn accepts(&self, workspace: &str, revision: u64) -> bool {
        self.workspaces.get(workspace).map_or(revision == 0, |owner| owner.accepts(revision))
    }
    pub fn revision(&self, workspace: &str) -> u64 {
        self.workspaces.get(workspace).map_or(0, |v| v.snapshot().revision)
    }
    pub fn remove(&mut self, workspace: &str) -> Result<(), Error> {
        self.remove_live(workspace, false)
    }

    pub fn remove_live(&mut self, workspace: &str, exited: bool) -> Result<(), Error> {
        let previous = self.workspaces.remove(workspace);
        if let Err(error) = self.persist_all(None) {
            // The final live pane has already exited. Keep the authoritative
            // membership in memory and retry the complete layout on the next save.
            if exited && graffitty_protocol::storage::StorageFault::from_error(error.as_ref()).is_some() { return Ok(()); }
            if let Some(previous) = previous { self.workspaces.insert(workspace.into(), previous); }
            return Err(error);
        }
        Ok(())
    }
    fn reconcile(&mut self, name: &str, live: &[(u64, Window)], background: bool) -> Result<(), Error> {
        let mut next = self.workspaces.get(name).cloned().unwrap_or_default();
        let changed = next.reconcile(live).map_err(|e| e.to_string())?;
        if changed || !self.workspaces.contains_key(name) {
            if let Err(e) = self.persist(name, next.snapshot()) {
                if !background || graffitty_protocol::storage::StorageFault::from_error(e.as_ref()).is_none() { return Err(e); }
            }
            self.workspaces.insert(name.into(), next);
        }
        Ok(())
    }
    pub fn regroup(&mut self, name: &str, keys: &std::collections::BTreeSet<String>, source: u64, destination: u64, preserve: bool, slot: Option<(usize, usize)>, drop: Option<(&graffitty_workspace_core::state::DropPlacement, &str)>) -> Result<(), Error> {
        let mut next = self.workspaces.get(name).cloned().ok_or("Unknown workspace")?;
        next.regroup(keys, source, destination, preserve, slot, drop).map_err(|e| e.to_string())?;
        self.persist(name, next.snapshot())?;
        self.workspaces.insert(name.into(), next);
        Ok(())
    }
    pub fn edit(&mut self, name: &str, revision: u64, edit: Edit) -> Result<Snapshot, Error> {
        let mut next = self
            .workspaces
            .get(name)
            .cloned()
            .ok_or("Unknown workspace")?;
        let state = next
            .apply(revision, edit)
            .map_err(|e| e.to_string())?
            .clone();
        self.persist(name, &state)?;
        self.workspaces.insert(name.into(), next);
        Ok(state)
    }
    /// [`Self::edit`] for a frontend's edit, replayed over the owner's
    /// latest wire prunes when it was made before them (see
    /// [`Authority::apply_live`]). `live` tells whether a wire key exists.
    pub fn edit_live(&mut self, name: &str, revision: u64, edit: Edit, live: impl Fn(&str) -> bool) -> Result<Snapshot, Error> {
        let mut next = self.workspaces.get(name).cloned().ok_or("Unknown workspace")?;
        let state = next.apply_live(revision, edit, live).map_err(|e| e.to_string())?.clone();
        self.persist(name, &state)?;
        self.workspaces.insert(name.into(), next);
        Ok(state)
    }
    /// The graph removed these wires: prune their routes in this workspace
    /// only. Returns whether its layout changed.
    pub fn prune_wires(&mut self, name: &str, removed: &std::collections::BTreeSet<String>) -> Result<bool, Error> {
        if removed.is_empty() { return Ok(false); }
        let Some(mut next) = self.workspaces.get(name).cloned() else { return Ok(false) };
        let changed = next.prune_wires(removed).map_err(|e| e.to_string())?;
        if changed { self.persist(name, next.snapshot())?; }
        self.workspaces.insert(name.into(), next);
        Ok(changed)
    }
    /// Commit both sides before live PTY membership changes. A failed write
    /// leaves both in-memory authorities and their undo histories untouched.
    pub fn transfer_tab(&mut self, source: &str, target: &str, tab: u64, pane: Option<&PaneTransfer>) -> Result<(), Error> {
        let old_source = self.workspaces.get(source).cloned().ok_or("Unknown source session")?;
        let old_target = self.workspaces.get(target).cloned();
        let mut from = old_source.clone();
        let mut to = old_target.clone().unwrap_or_default();
        // Stage the group on cloned authorities, using tab IDs absent on the opposite side.
        let staged = if let Some(pane) = pane {
            if from.snapshot().tabs.contains_key(&pane.destination_tab) || !to.snapshot().tabs.contains_key(&pane.destination_tab) {
                return Err("Drop destination changed".into());
            }
            from.regroup(&pane.keys, tab, pane.destination_tab, pane.keys.len() > 1, None, None)?;
            pane.destination_tab
        } else { tab };
        let layout = from.snapshot().layout.tabs.get(&staged).cloned().ok_or("Unknown source tab")?;
        let settings = from.snapshot().tabs[&staged].clone();
        let remaining: Vec<_> = from.snapshot().layout.tabs.iter().filter(|(id, _)| **id != staged)
            .flat_map(|(id, layout)| layout.windows.iter().cloned().map(move |w| (*id, w))).collect();
        let arriving: Vec<_> = to.snapshot().layout.tabs.iter()
            .flat_map(|(id, layout)| layout.windows.iter().cloned().map(move |w| (*id, w)))
            .chain(layout.windows.iter().cloned().map(|w| (tab, w))).collect();
        from.reconcile(&remaining)?;
        to.reconcile(&arriving)?;
        to.receive_tab(tab, layout, settings)?;
        if let Some(pane) = pane {
            to.regroup(&pane.keys, tab, pane.destination_tab, pane.keys.len() > 1, None,
                Some((&pane.placement, pane.anchor)))?;
        } else {
            to.apply(to.snapshot().revision, Edit::Activate { tab })?;
        }
        if remaining.is_empty() { self.workspaces.remove(source); }
        else { self.workspaces.insert(source.into(), from); }
        self.workspaces.insert(target.into(), to);
        if let Err(error) = self.persist_all(None) {
            self.workspaces.insert(source.into(), old_source);
            if let Some(old) = old_target { self.workspaces.insert(target.into(), old); }
            else { self.workspaces.remove(target); }
            return Err(error);
        }
        Ok(())
    }
    pub fn retry(&mut self) -> Result<(), Error> { self.persist_all(None) }
    fn persist(&mut self, name: &str, next: &Snapshot) -> Result<(), Error> {
        self.persist_all(Some((name, next)))
    }
    fn persist_all(&mut self, update: Option<(&str, &Snapshot)>) -> Result<(), Error> {
        let mut workspaces: BTreeMap<_, _> = self
            .workspaces
            .iter()
            .map(|(name, owner)| (name.clone(), owner.snapshot().clone()))
            .collect();
        if let Some((name, next)) = update { workspaces.insert(name.into(), next.clone()); }
        let document = Document {
            version: 1,
            epoch: self.epoch.clone(),
            workspaces,
        };
        let bytes = serde_json::to_vec(&document)?;
        let result = crate::owner_state::write_atomic(&self.path, &bytes);
        match &result {
            Ok(()) => self.fault = None,
            Err(e) => {
                if let Some(fault) = graffitty_protocol::storage::StorageFault::from_error(e) {
                    self.fault = Some(fault);
                }
            }
        }
        Ok(result?)
    }
}

pub fn sync(server: &mut Server, name: &str) -> Result<(), Error> {
    reconcile(server, name, false)
}
pub fn reconcile(server: &mut Server, name: &str, background: bool) -> Result<(), Error> {
    let snapshot = server.workspace_state.snapshot(name);
    let live: Vec<_> = server
        .sessions
        .values()
        .filter(|s| s.workspace == name)
        .map(|s| {
            (
                s.tab,
                Window::new(pane_address(s.id), s.rect.map(|v| v as f32)),
            )
        })
        .chain(
            server
                .chromiums
                .values()
                .filter(|b| b.workspace == name)
                .map(|b| {
                    (
                        b.tab,
                        Window::new(pane_address(b.id), if b.main_window { [1050., 60., 1000., 750.] } else {
                            let owner = pane_address(b.owner);
                            let parent = snapshot.layout.tabs.get(&b.tab).and_then(|tab|tab.windows.iter().find(|w|w.key == owner));
                            let offset = server.chromiums.values().filter(|other|other.session_id==b.session_id && !other.main_window && other.id<b.id).count() as f32;
                            parent.map(|w|[w.rect[0]+w.rect[2]+40.+offset*1040.,w.rect[1],1000.,750.])
                                .unwrap_or([2090.+offset*1040.,60.,1000.,750.])
                        }),
                    )
                }),
        )
        .collect();
    server.workspace_state.reconcile(name, &live, background)?;
    sync_terminal_geometry(server, name)
}

/// A Chromium opened from a terminal outside the Main View (floating, stashed,
/// a graph node, or in a floating tab) goes beside it, to its right, in the
/// terminal's own layer, instead of tiling into Main. A terminal in Main keeps
/// its Chromium in Main.
pub fn place_chromium_beside_owner(server: &mut Server, name: &str, tab: u64, owner: u64, pane: u64) -> Result<(), Error> {
    sync(server, name)?;
    let state = server.workspace_state.snapshot(name);
    let (Some(mut layout), Some(settings)) = (state.layout.tabs.get(&tab).cloned(), state.tabs.get(&tab)) else {
        return Ok(());
    };
    if !beside_owner(&mut layout, &pane_address(owner), &pane_address(pane), settings.area)? {
        return Ok(());
    }
    server.workspace_state.edit(name, state.revision, Edit::Tab { tab, layout, settings: None })?;
    sync_terminal_geometry(server, name)
}

/// Moves `pane` to the right of `owner` when the owner is outside Main.
/// Returns whether it moved.
fn beside_owner(layout: &mut TabLayout, owner: &str, pane: &str, area: [f32; 4]) -> Result<bool, Error> {
    let Some(anchor) = layout.window(owner) else { return Ok(false) };
    if !anchor.shown || (layout.enabled && anchor.in_main()) || layout.window(pane).is_none() {
        return Ok(false);
    }
    layout.move_beside(pane, owner, Side::Right, area)?;
    layout.focused = pane.into();
    Ok(true)
}

pub fn sync_terminal_geometry(server: &mut Server, name: &str) -> Result<(), Error> {
    let state = server.workspace_state.snapshot(name);
    let inset = server.settings.terminal.content_insets;
    let mut rectangles = BTreeMap::new();
    for (id, layout) in &state.layout.tabs {
        rectangles.extend(layout.clone().arrange(state.tabs[id].area));
    }
    for session in server.sessions.values_mut().filter(|s| s.workspace == name) {
        if let Some(rect) = rectangles.get(&pane_address(session.id)) {
            let extent = (f64::from(rect[2]), f64::from(rect[3]));
            if session.layout_extent != Some(extent) {
                session.resize_pixels((extent.0-inset[0]-inset[2]).max(1.), (extent.1-inset[1]-inset[3]).max(1.))?;
                session.layout_extent = Some(extent);
            }
        }
    }
    Ok(())
}

/// Validate and prepare directional layout before spawning the authoritative PTY.
pub fn create_pane(
    server: &mut Server,
    workspace: &str,
    source: u64,
    value: &Value,
) -> Result<u64, Error> {
    let (tab, spawn_source) = server
        .sessions
        .get(&source)
        .filter(|s| s.workspace == workspace)
        .map(|s| (s.tab, Some(s.id)))
        .or_else(|| {
            server.chromiums.get(&source)
                .filter(|b| b.workspace == workspace)
                .map(|b| {
                    let owner = server.sessions.get(&b.owner)
                        .filter(|s| s.workspace == workspace).map(|s| s.id);
                    (b.tab, owner)
                })
        })
        .ok_or("Unknown split source")?;
    let options = value
        .get("spawn")
        .cloned()
        .map(serde_json::from_value::<crate::spawn::SpawnOptions>)
        .transpose()?;
    // A restore recreates a tab's later panes this way, with their saved IDs.
    let saved = crate::SavedIdentity { tab: None, ..crate::SavedIdentity::parse(value)? };
    // An omitted axis creates a free-positioned pane in the source tab.
    let Some(axis) = value.get("axis") else {
        return server.create_with_environment(workspace, Some(tab), spawn_source, options, &[], saved);
    };
    let axis = serde_json::from_value::<graffitty_workspace_core::tiling::Axis>(axis.clone())?;
    let before = value
        .get("before")
        .map(|v| v.as_bool().ok_or("Expected boolean before flag"))
        .transpose()?
        .unwrap_or(false);
    sync(server, workspace)?;
    let old = server.workspace_state.snapshot(workspace);
    let mut layout = old
        .layout
        .tabs
        .get(&tab)
        .cloned()
        .ok_or("Unknown workspace tab")?;
    let key = pane_address(server.pane_identity(saved));
    layout.add_neighbor(
        &pane_address(source),
        &key,
        axis,
        before,
        old.tabs[&tab].area,
    )?;
    let created = server.create_with_environment(workspace, Some(tab), spawn_source, options, &[], saved)?;
    server.sessions.get_mut(&created).unwrap().rect =
        layout.window(&key).unwrap().rect.map(f64::from);
    let applied = (|| -> Result<(), Error> {
        sync(server, workspace)?;
        let revision = server.workspace_state.snapshot(workspace).revision;
        server.workspace_state.edit(
            workspace,
            revision,
            Edit::Tab {
                tab,
                layout,
                settings: None,
            },
        )?;
        Ok(())
    })();
    if let Err(error) = applied {
        server.close(created);
        return Err(error);
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_prune_stays_in_its_workspace_and_keeps_a_stale_frontend_edit() {
        let dir = std::env::temp_dir().join(format!("graffitty-wire-prune-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let descriptor = dir.join("server.json");
        let mut store = Store::new(&descriptor, "epoch", false).unwrap();
        let rect = [0., 0., 100., 80.];
        store.sync("one", &[(1, Window::new("t1", rect))]).unwrap();
        store.sync("two", &[(2, Window::new("t2", rect))]).unwrap();
        // Both workspaces happen to route a wire with the same key.
        for (name, tab) in [("one", 1), ("two", 2)] {
            let current = store.snapshot(name);
            let mut layout = current.layout.tabs[&tab].clone();
            layout.graph_visual.reroutes.insert("bend".into(), graffitty_workspace_core::tiling::Reroute { position: [5., 5.] });
            layout.graph_visual.routes.insert("t1/out>t3/in".into(), vec!["bend".into()]);
            store.edit(name, current.revision, Edit::Tab { tab, layout, settings: None }).unwrap();
        }
        let two = store.snapshot("two");
        let seen = store.snapshot("one");
        let removed = ["t1/out>t3/in".to_string()].into();
        assert!(store.prune_wires("one", &removed).unwrap());
        assert!(!store.prune_wires("missing", &removed).unwrap());
        assert_eq!(store.snapshot("two"), two, "another workspace keeps its route");
        let pruned = store.snapshot("one").layout.tabs[&1].graph_visual.clone();
        assert!(pruned.routes.is_empty() && pruned.reroutes.is_empty());
        // A frontend moved its pane before it saw the prune.
        assert!(store.accepts("one", seen.revision));
        let mut moved = seen.layout.tabs[&1].clone();
        moved.windows[0].rect[0] = 40.;
        store.edit_live("one", seen.revision, Edit::Tab { tab: 1, layout: moved, settings: None }, |_| false).unwrap();
        let reopened = Store::new(&descriptor, "epoch", false).unwrap();
        let tab = &reopened.snapshot("one").layout.tabs[&1];
        assert_eq!(tab.windows[0].rect[0], 40.);
        assert_eq!(tab.graph_visual, pruned);
        assert_eq!(reopened.snapshot("two"), two);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn tab_transfer_preserves_layout_and_rolls_back_failed_persistence() {
        let dir = std::env::temp_dir().join(format!("graffitty-transfer-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let descriptor = dir.join("server.json");
        let mut store = Store::new(&descriptor, "epoch", false).unwrap();
        store.sync("0", &[(1, Window::new("t1", [0., 0., 100., 80.])),
                          (2, Window::new("t2", [20., 10., 100., 80.]))]).unwrap();
        store.sync("1", &[(3, Window::new("t3", [0., 0., 100., 80.]))]).unwrap();
        let before_source = store.snapshot("0");
        let before_target = store.snapshot("1");
        let backup = dir.join("backup.json");
        fs::rename(&store.path, &backup).unwrap();
        fs::create_dir(&store.path).unwrap();
        assert!(store.transfer_tab("0", "1", 2, None).is_err());
        assert_eq!(store.snapshot("0"), before_source);
        assert_eq!(store.snapshot("1"), before_target);
        fs::remove_dir(&store.path).unwrap();
        fs::rename(backup, &store.path).unwrap();
        store.transfer_tab("0", "1", 2, None).unwrap();
        assert_eq!(store.snapshot("0").order, vec![1]);
        assert_eq!(store.snapshot("1").layout.tabs[&2], before_source.layout.tabs[&2]);
        assert_eq!(store.snapshot("1").order, vec![3, 2]);
        let reopened = Store::new(&descriptor, "epoch", false).unwrap();
        assert_eq!(reopened.snapshot("0"), store.snapshot("0"));
        assert_eq!(reopened.snapshot("1"), store.snapshot("1"));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn pane_transfer_commits_the_preview_to_both_sessions_or_neither() {
        let dir = std::env::temp_dir().join(format!("graffitty-pane-transfer-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let descriptor = dir.join("server.json");
        let mut store = Store::new(&descriptor, "epoch", false).unwrap();
        let rect = [100., 100., 300., 200.];
        store.sync("A", &[(1, Window::new("t1", rect)), (1, Window::new("t2", rect))]).unwrap();
        store.sync("B", &[(3, Window::new("t3", rect))]).unwrap();
        let before = (store.snapshot("A"), store.snapshot("B"));
        let area = before.1.tabs[&3].area;
        let mut drop = PaneTransfer {
            anchor: "t2", keys: ["t2".into()].into(), destination_tab: 3,
            placement: graffitty_workspace_core::state::DropPlacement {
                area, point: [area[0] + area[2] * 0.9, area[1] + area[3] * 0.5],
                rectangles: BTreeMap::new(), restore_main: false,
            },
        };
        assert!(store.transfer_tab("A", "B", 1, Some(&drop)).is_err());
        assert_eq!((store.snapshot("A"), store.snapshot("B")), before);
        drop.placement.rectangles.insert("t2".into(), rect);
        store.transfer_tab("A", "B", 1, Some(&drop)).unwrap();
        let reopened = Store::new(&descriptor, "epoch", false).unwrap();
        let (a, b) = (reopened.snapshot("A"), reopened.snapshot("B"));
        assert_eq!(a.order, [1]);
        assert_eq!(a.layout.tabs[&1].windows.len(), 1);
        assert!(a.layout.tabs[&1].window("t1").is_some());
        assert_eq!(b.order, [3]);
        assert_eq!(b.layout.tabs[&3].focused, "t2");
        let layout = b.layout.tabs[&3].clone().arrange(area);
        assert!(layout["t3"][0] < layout["t2"][0]);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn undo_in_receiver_preserves_transferred_group_routes() {
        let dir = std::env::temp_dir().join(format!("graffitty-workspace-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store::new(&dir.join("server.json"), "epoch", false).unwrap();
        let rect = [100., 100., 300., 200.];
        store.sync("A", &[(1, Window::new("t1", rect)), (1, Window::new("t2", rect))]).unwrap();
        store.sync("B", &[(3, Window::new("t3", rect))]).unwrap();
        let source = store.snapshot("A");
        let mut layout = source.layout.tabs[&1].clone();
        let edge = "t1/out>t2/in";
        layout.graph_visual.reroutes.insert("bend".into(), graffitty_workspace_core::tiling::Reroute { position: [125., 115.] });
        layout.graph_visual.routes.insert(edge.into(), vec!["bend".into()]);
        store.edit("A", source.revision, Edit::Tab { tab: 1, layout, settings: None }).unwrap();
        let target = store.snapshot("B");
        let area = target.tabs[&3].area;
        store.edit("B", target.revision, Edit::Defaults { enabled: !target.layout.default_enabled }).unwrap();
        let drop = PaneTransfer {
            anchor: "t1", keys: ["t1".into(), "t2".into()].into(), destination_tab: 3,
            placement: graffitty_workspace_core::state::DropPlacement {
                area, point: [area[0] + area[2] * 0.9, area[1] + area[3] * 0.5],
                rectangles: BTreeMap::from([("t1".into(), rect)]), restore_main: false,
            },
        };
        store.transfer_tab("A", "B", 1, Some(&drop)).unwrap();
        for edit in [Edit::Undo, Edit::Redo] {
            let state = store.edit("B", store.snapshot("B").revision, edit).unwrap();
            let tab = &state.layout.tabs[&3];
            assert!(tab.window("t1").is_some() && tab.window("t2").is_some());
            assert_eq!(tab.graph_visual.routes[edge], ["bend"]);
            assert!(tab.graph_visual.reroutes.contains_key("bend"));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn persisted_layout_is_private_and_scoped_to_its_owner_epoch() {
        let dir =
            std::env::temp_dir().join(format!("graffitty-workspace-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let descriptor = dir.join("server.json");
        let mut store = Store::new(&descriptor, "one", false).unwrap();
        store
            .sync(
                "main",
                &[(1, Window::new("t1", [0., 0., 100., 80.]))],
            )
            .unwrap();
        let current = store.snapshot("main");
        let mut changed = current.layout.tabs[&1].clone();
        changed.windows[0].rect[0] = 320.;
        store
            .edit(
                "main",
                current.revision,
                Edit::Tab {
                    tab: 1,
                    layout: changed,
                    settings: None,
                },
            )
            .unwrap();
        let reopened = Store::new(&descriptor, "one", false).unwrap();
        assert_eq!(reopened.snapshot("main"), store.snapshot("main"));
        assert!(
            Store::new(&descriptor, "two", false)
                .unwrap()
                .snapshot("main")
                .layout
                .tabs
                .is_empty()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&store.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod chromium_placement_tests {
    use super::*;

    const AREA: [f32; 4] = [0., 0., 2000., 1200.];

    fn tab(enabled: bool, owner: impl FnOnce(&mut Window)) -> TabLayout {
        let mut layout = TabLayout { enabled, gap: Some(10.), ..Default::default() };
        let mut terminal = Window::new("t1", [100., 100., 600., 400.]);
        owner(&mut terminal);
        layout.windows.push(terminal);
        layout.windows.push(Window::new("t2", [300., 300., 800., 500.])); // Main's other pane.
        // The new Chromium, where a new pane lands by default.
        layout.windows.push(Window::new("t9", [1050., 60., 1000., 750.]));
        layout
    }

    #[test]
    fn chromium_from_a_terminal_outside_main_goes_to_its_right_in_its_layer() {
        let cases: [(&str, bool, fn(&mut Window)); 3] = [
            ("floating tab", false, |_| {}),
            ("stashed in a tiling tab", true, |w| w.stashed = true),
            ("graph node in a tiling tab", true, |w| w.graph_floating = true),
        ];
        for (name, enabled, owner) in cases {
            let mut layout = tab(enabled, owner);
            assert!(beside_owner(&mut layout, "t1", "t9", AREA).unwrap(), "{name}");
            let anchor = layout.window("t1").unwrap().clone();
            let chromium = layout.window("t9").unwrap();
            assert_eq!(chromium.rect[0], anchor.rect[0] + anchor.rect[2] + 10., "{name}: one gap to the right");
            assert_eq!(chromium.rect[1], anchor.rect[1], "{name}: level with the terminal");
            assert_eq!((chromium.stashed, chromium.graph_floating), (anchor.stashed, anchor.graph_floating), "{name}: same layer");
            assert!(!chromium.in_main() || !enabled, "{name}: not tiled into Main");
            assert_eq!(layout.focused, "t9", "{name}: the new Chromium is focused");
        }
    }

    #[test]
    fn chromium_from_a_terminal_in_main_stays_in_main() {
        let mut layout = tab(true, |_| {});
        assert!(!beside_owner(&mut layout, "t1", "t9", AREA).unwrap());
        assert_eq!(layout.window("t9").unwrap().rect, [1050., 60., 1000., 750.]);
    }
}
