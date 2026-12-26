//! Restore each saved workspace as a detached session on the selected server.
//! The caller prepares trusted launches before opening any connections.
use anyhow::{Context as _, Result, bail, ensure};
use crate::{
    client::Event,
    server::{AttachOptions, Connection, Launch},
};
use graffitty_protocol::pane_id;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::Duration,
};

/// One attached connection.
pub trait Link {
    /// An owner action (`request_action`): the reply, or the server's error.
    fn action(&mut self, request: Value) -> Result<Value>;
    /// A pane RPC (`remote_call`): its result.
    fn rpc(&mut self, pane: u64, method: &str, params: Value) -> Result<Value>;
    /// The tab a pane is in, from the last topology.
    fn tab_of(&self, pane: u64) -> Option<u64>;
    /// The last topology's panes, in its order.
    fn panes(&self) -> Vec<u64>;
    /// The last topology's workspace revision.
    fn revision(&self) -> u64;
    /// The session this connection shows.
    fn workspace(&self) -> String;
}

/// Opens connections to the server being restored into.
pub trait Owner {
    type Link: Link;
    fn attach(&mut self, workspace: &str, capabilities: Map<String, Value>) -> Result<Self::Link>;
}

/// `prepare_startup` check: version 1, and every window lists its
/// chromiums.
fn valid(document: &Value) -> bool {
    document["version"] == 1
        && document["windows"].as_array().is_some_and(|windows| {
            !windows.is_empty()
                && windows.iter().all(|w| w["chromiums"].is_array())
        })
}

fn id(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_f64().filter(|v| *v >= 0.).map(|v| v as u64))
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// WorkspaceLayout.keys: the pane addresses a saved tab tree places.
fn keys(tree: &Value) -> Vec<String> {
    if tree.get("pane").is_some() {
        return vec![text(&tree["pane"])];
    }
    list(&tree["windows"]).iter().map(|w| text(&w["pane"])).collect()
}

/// Checkpoints.spawn_options: the saved directory, or the prepared relaunch
/// command, which runs without login or shell integration.
pub fn spawn_options(pane: &Value) -> Value {
    let mut options = Map::new();
    let cwd = text(&pane["cwd"]);
    if !cwd.is_empty() {
        options.insert("cwd".into(), json!(cwd));
    }
    if let Some(shell) = pane.get("shell") {
        options.insert("shell".into(), shell["program"].clone());
        options.insert("args".into(), shell["args"].clone());
        options.insert("login".into(), shell["login"].clone());
    }
    if let Some(shell) = pane.get("restore_shell") {
        if let Some(original) = pane.get("shell") {
            options.insert("checkpoint_shell".into(), original.clone());
        }
        options.remove("args");
        options.insert("shell".into(), json!(text(shell)));
        if let Some(args) = pane["restore_args"].as_array() {
            options.insert("args".into(), Value::Array(args.iter().map(|a| json!(text(a))).collect()));
        }
        options.insert("login".into(), json!(false));
        options.insert("shell_integration".into(), json!(false));
    }
    Value::Object(options)
}

/// Checkpoints.saved_tabs: the saved tab of every placed pane, by pane ID.
fn saved_tabs(document: &Value) -> BTreeMap<u64, u64> {
    let mut tabs = BTreeMap::new();
    for window in list(&document["windows"]) {
        for tab in list(&window["tabs"]) {
            let Some(tab_id) = id(&tab["id"]) else { continue };
            for key in keys(&tab["tree"]) {
                if let Some(pane) = pane_id::parse(&key) {
                    tabs.insert(pane, tab_id);
                }
            }
        }
    }
    tabs
}

/// Checkpoints.saved_identity: the saved IDs a pane asks for so that `tN`
/// still names it. Only a checkpoint from the local history keeps IDs.
pub fn saved_identity(document: &Value, pane: &Value, opens_tab: bool) -> Map<String, Value> {
    let mut identity = Map::new();
    if document["keep_ids"] != true {
        return identity;
    }
    let through = list(&document["windows"])
        .iter()
        .flat_map(|w| list(&w["panes"]).iter().chain(list(&w["tabs"])))
        .filter_map(|entry| id(&entry["id"]))
        .max()
        .unwrap_or(0);
    let pane_id = id(&pane["id"]).unwrap_or(0);
    identity.insert("id".into(), json!(pane_id));
    identity.insert("through".into(), json!(through));
    if opens_tab && let Some(tab) = saved_tabs(document).get(&pane_id) {
        identity.insert("tab".into(), json!(tab));
    }
    identity
}

/// ServerWorkspace.map_value: every pane address names its restored pane,
/// including both ends of each graph route.
fn map_value(value: &Value, ids: &BTreeMap<u64, u64>) -> Value {
    let map = |key: &str| -> Option<String> {
        ids.get(&pane_id::parse(key)?).map(|id| pane_id::address(*id))
    };
    match value {
        Value::String(key) => map(key).map_or_else(|| value.clone(), Value::String),
        Value::Array(items) => Value::Array(items.iter().map(|v| map_value(v, ids)).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, field)| {
                    let mapped = match key.as_str() {
                        "routes" => Value::Object(
                            field
                                .as_object()
                                .into_iter()
                                .flatten()
                                .map(|(route, v)| (map_route(route, &map), v.clone()))
                                .collect(),
                        ),
                        "reroutes" => field.clone(),
                        _ => map_value(field, ids),
                    };
                    (key.clone(), mapped)
                })
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// ServerWorkspace.map_route: `t1/out>t2/in` with both panes renamed.
fn map_route(route: &str, map: &impl Fn(&str) -> Option<String>) -> String {
    let ends: Vec<&str> = route.split('>').collect();
    if ends.len() != 2 {
        return route.to_owned();
    }
    ends.iter()
        .map(|end| match end.find('/') {
            Some(slash) if slash > 0 => {
                let pane = &end[..slash];
                format!("{}{}", map(pane).unwrap_or_else(|| pane.to_owned()), &end[slash..])
            }
            _ => (*end).to_owned(),
        })
        .collect::<Vec<_>>()
        .join(">")
}

/// ServerWorkspace.encode_tab: a saved tab as the owner's tab layout.
fn encode_tab(group: &Value) -> Value {
    let tree = &group["tree"];
    let windows: Vec<Value> = if tree.get("pane").is_some() { vec![tree.clone()] } else { list(&tree["windows"]).to_vec() }
        .iter()
        .map(|item| {
            let rect = item["rect"]["rect2"].as_array().filter(|r| r.len() == 4).cloned()
                .unwrap_or_else(|| vec![json!(24.), json!(60.), json!(800.), json!(500.)]);
            json!({"key": text(&item["pane"]), "shown": item["shown"].as_bool().unwrap_or(true),
                "stashed": item["stashed"].as_bool().unwrap_or(false),
                "graph_floating": item["graph_floating"].as_bool().unwrap_or(false), "rect": rect})
        })
        .collect();
    let tiles = tree["tiles"].as_object().filter(|t| !t.is_empty()).map_or(Value::Null, |t| Value::Object(t.clone()));
    let axis = tree["tiling_axis"].as_str().unwrap_or("h");
    json!({"enabled": tree["tiling"].as_bool().unwrap_or(false), "physics": tree["physics"].as_bool().unwrap_or(true),
        "expanded": tree["expanded"], "physics_anchor": tree["physics_anchor"], "axis": axis, "gap": tree["tiling_gap"],
        "focused": text(&group["focused"]), "windows": windows, "tiles": tiles,
        "graph_visual": encode_graph(&group["graph_visual"])})
}

/// ServerWorkspace.encode_graph: reroute points as `[x, y]`.
fn encode_graph(visual: &Value) -> Value {
    let reroutes: Map<String, Value> = visual["reroutes"].as_object().into_iter().flatten()
        .map(|(id, point)| {
            let position = point["position"].get("vec2").unwrap_or(&point["position"]).clone();
            (id.clone(), json!({"position": position}))
        })
        .collect();
    let routes = visual["routes"].as_object().cloned().unwrap_or_default();
    json!({"routes": routes, "reroutes": reroutes})
}

/// One restore in progress: saved-to-restored pane and tab IDs.
struct Import<'a> {
    document: &'a Value,
    keep_ids: bool,
    ids: BTreeMap<u64, u64>,
    tabs: BTreeMap<u64, u64>,
}

/// The _checked: an owner action whose error is the import's failure.
fn checked(link: &mut impl Link, request: Value) -> Result<Value> {
    link.action(request)
}

fn sync(link: &mut impl Link) {
    // The _checked: a failed sync is logged, not fatal.
    if let Err(error) = checked(link, json!({"type": "sync"})) {
        eprintln!("Checkpoint import: {error}");
    }
}

fn workspace_edit(link: &mut impl Link, edit: Value) -> Result<Value> {
    let revision = link.revision();
    checked(link, json!({"type": "workspace_edit", "expected_revision": revision, "edit": edit}))
}

impl Import<'_> {
    fn restored(&self, saved: &Value) -> Result<u64> {
        id(saved).and_then(|saved| self.ids.get(&saved).copied())
            .with_context(|| format!("Checkpoint pane {saved} was not restored"))
    }

    fn restored_key(&self, key: &str) -> Result<u64> {
        pane_id::parse(key).and_then(|saved| self.ids.get(&saved).copied())
            .with_context(|| format!("Checkpoint pane {key} was not restored"))
    }

    /// The per-pane setup: its pinned title and font size.
    fn present(&self, link: &mut impl Link, restored: u64, pane: &Value) {
        let _ = link.rpc(restored, "window.set_title", json!({"title": text(&pane["title"])}));
        if let Some(size) = id(&pane["font_size"]) {
            let _ = checked(link, json!({"type": "font_size", "session": restored, "size": size, "remember": false}));
        }
    }

    fn run<O: Owner>(&mut self, owner: &mut O) -> Result<Value> {
        let document = self.document;
        let windows = list(&document["windows"]);
        let homes = saved_tabs(document);
        // Create a detached session with the first pane's saved directory, command and IDs.
        let mut capabilities = Map::new();
        let restore_seed = !list(&windows[0]["panes"]).is_empty();
        if let Some(first) = list(&windows[0]["panes"]).iter().find(|p| p.get("filetree").is_none()) {
            capabilities.insert("spawn".into(), spawn_options(first));
            capabilities.insert("saved".into(), Value::Object(saved_identity(document, first, true)));
        }
        // An unnamed new session gets the same automatic title as a split session.
        capabilities.insert("new_session".into(), json!(true));
        let mut first = match owner.attach("", capabilities.clone()) {
            Err(error) if error.to_string().contains("Working directory does not exist:")
                && capabilities.get_mut("spawn").and_then(Value::as_object_mut).is_some_and(|s| s.remove("cwd").is_some()) =>
                owner.attach("", capabilities)?,
            result => result?,
        };
        sync(&mut first);
        let seed = first.panes().first().copied();
        let mut initial = true;
        // The first restored pane of each saved tab; later ones open beside it.
        let mut openers = BTreeMap::new();
        for pane in windows.iter().flat_map(|w| list(&w["panes"])) {
            if pane.get("filetree").is_some() {
                continue;
            }
            let saved = id(&pane["id"]).context("Checkpoint pane has no ID")?;
            let home = homes.get(&saved).copied();
            let restored = match seed {
                Some(seed) if initial && restore_seed => {
                    if let (Some(home), Some(tab)) = (home, first.tab_of(seed)) {
                        self.tabs.insert(home, tab);
                    }
                    seed
                }
                _ => {
                    // Each pane opens in its own tab at once, under its saved
                    // IDs: gathering single-pane tabs afterwards could not keep
                    // a tab's ID.
                    let joins = home.and_then(|home| openers.get(&home).copied());
                    let mut request = json!({"type": "create", "kind": if joins.is_some() { "pane" } else { "tab" },
                        "spawn": spawn_options(pane)});
                    if let Some(opener) = joins {
                        request["session"] = json!(opener);
                    }
                    for (key, value) in saved_identity(document, pane, joins.is_none()) {
                        request[key] = value;
                    }
                    let created = match checked(&mut first, request.clone()) {
                        Err(error) if error.to_string().contains("Working directory does not exist:")
                            && request["spawn"].as_object_mut().is_some_and(|s| s.remove("cwd").is_some()) =>
                            checked(&mut first, request)?,
                        result => result?,
                    };
                    let restored = id(&created["created"]).context("Missing created pane")?;
                    if joins.is_none() && let (Some(home), Some(tab)) = (home, id(&created["tab"])) {
                        self.tabs.insert(home, tab);
                    }
                    restored
                }
            };
            if let Some(home) = home {
                openers.entry(home).or_insert(restored);
            }
            initial = false;
            self.ids.insert(saved, restored);
            self.present(&mut first, restored, pane);
        }
        // Filetrees are fresh connected Neovim panes, opened only after their owners.
        for pane in windows.iter().flat_map(|w| list(&w["panes"])) {
            let Some(tree) = pane.get("filetree") else { continue };
            let owner = self.restored(&tree["owner"])?;
            let mut toggle = json!({"root": text(&tree["root"])});
            if self.keep_ids {
                toggle["pane_id"] = pane["id"].clone();
            }
            let reply = first.rpc(owner, "filetree.toggle", toggle)?;
            let restored = reply["pane"].as_str().and_then(pane_id::parse).context("Filetree failed to open")?;
            self.ids.insert(id(&pane["id"]).context("Checkpoint pane has no ID")?, restored);
            self.present(&mut first, restored, pane);
        }
        sync(&mut first);
        // A chromium joins its owner's session, and a tab moves to another
        // window only together with its chromiums' owners. Chromiums therefore
        // open once the windows have split; a window holding them completes
        // its tabs then.
        for saved in windows {
            for original in list(&saved["tabs"]) {
                let placed: Vec<u64> = keys(&original["tree"]).iter()
                    .filter_map(|key| self.ids.get(&pane_id::parse(key)?).copied())
                    .collect();
                let Some(&lead) = placed.first() else { continue };
                let tab = first.tab_of(lead).context("A restored pane has no tab")?;
                self.tabs.insert(id(&original["id"]).context("Checkpoint tab has no ID")?, tab);
                let mut moved = false;
                for &target in &placed[1..] {
                    if first.tab_of(target) == Some(tab) {
                        continue;
                    }
                    moved = true;
                    checked(&mut first, json!({"type": "regroup", "pane": pane_id::address(target), "tab": tab}))?;
                }
                // A sync brings the whole session: only after a move, or when
                // the server's layout changed since the last reply.
                if moved { sync(&mut first); }
                if list(&saved["chromiums"]).is_empty()
                    && self.complete_tab(&mut first, lead, saved, original).is_err()
                {
                    sync(&mut first);
                    self.complete_tab(&mut first, lead, saved, original)?;
                }
            }
        }
        sync(&mut first);
        let order: Vec<u64> = windows.iter().flat_map(|w| self.order(Some(w))).collect();
        workspace_edit(&mut first, json!({"op": "reorder", "tabs": order}))?;
        sync(&mut first);
        // Keep all links alive until the layout and graph of each session are complete.
        let mut sessions = vec![first.workspace()];
        let mut hidden = Vec::new();
        for saved in &windows[1..] {
            let tabs = self.order(Some(saved));
            let session = split_session(&mut first, &tabs);
            let link = session.as_deref().and_then(|session| {
                let mut capabilities = Map::new();
                capabilities.insert("require_workspace".into(), json!(true));
                let mut link = owner.attach(session, capabilities).ok()?;
                sync(&mut link);
                Some(link)
            });
            let (Some(session), Some(link)) = (session, link) else {
                bail!("could not restore a saved session");
            };
            hidden.push(link);
            sessions.push(session);
        }
        self.open_chromiums(&mut first, &windows[0])?;
        for (link, saved) in hidden.iter_mut().zip(&windows[1..]) {
            self.open_chromiums(link, saved)?;
        }
        let ids: Map<String, Value> = self.ids.iter()
            .map(|(old, new)| (pane_id::address(*old), json!(pane_id::address(*new))))
            .collect();
        self.finish_graph(&mut first, &windows[0], &ids)?;
        for (link, saved) in hidden.iter_mut().zip(&windows[1..]) {
            self.finish_graph(link, saved, &ids)?;
        }
        // Rename by stable ID only. A live session with the same name always wins.
        for (session, saved) in sessions.iter().zip(windows) {
            if let Some(name) = saved["session_name"].as_str().filter(|s| !s.is_empty()) {
                let result = checked(&mut first, json!({"type":"session_rename","name":session,"new_name":name}));
                if let Err(error) = result {
                    eprintln!("Restored {session} with automatic name: {error}");
                }
            }
        }
        // Lets a later restore of the same checkpoint find these sessions.
        if let Some(checkpoint) = document["source"].as_str() {
            for (window, session) in sessions.iter().enumerate() {
                // A restore of some sessions keeps where each was in the file.
                let window = id(&document["source_windows"][window]).unwrap_or(window as u64);
                let origin = json!({"checkpoint": checkpoint, "window": window});
                if let Err(error) = checked(&mut first, json!({"type":"session_origin","name":session,"origin":origin})) {
                    eprintln!("Restored {session} without its checkpoint's name: {error}");
                }
            }
        }
        drop(hidden);
        let numbered = |map: &BTreeMap<u64, u64>| -> Map<String, Value> {
            map.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()
        };
        Ok(json!({"ok": true, "panes": numbered(&self.ids), "tabs": numbered(&self.tabs), "sessions": sessions}))
    }

    /// A saved window's restored tabs, in saved order.
    fn order(&self, saved: Option<&Value>) -> Vec<u64> {
        saved.into_iter().flat_map(|saved| list(&saved["tabs"]))
            .filter_map(|tab| self.tabs.get(&id(&tab["id"])?).copied())
            .collect()
    }

    /// Restore the graph, spawn links and active tab before detaching.
    fn finish_graph(&self, link: &mut impl Link, saved: &Value, ids: &Map<String, Value>) -> Result<()> {
        let spawned: Vec<Value> = list(&saved["panes"]).iter()
            .filter(|pane| !pane["spawned_by"].is_null())
            .filter(|pane| [&pane["id"], &pane["spawned_by"]].iter().all(|v| id(v).is_some_and(|v| self.ids.contains_key(&v))))
            .map(|pane| json!({"pane": id(&pane["id"]), "spawned_by": id(&pane["spawned_by"]),
                "dies_with_parent": pane["dies_with_parent"].as_bool().unwrap_or(false)}))
            .collect();
        if saved.get("graph").is_some() || !spawned.is_empty() {
            let mut graph = saved.get("graph").cloned().unwrap_or(Value::Null);
            if let Some(messages) = graph.get("run_messages").and_then(Value::as_f64) {
                graph["run_messages"] = json!(messages as i64);
            }
            checked(link, json!({"type": "restore_graph", "graph": graph, "ids": ids, "spawned": spawned}))?;
        }
        sync(link);
        let tab = id(&saved["active"]).and_then(|active| self.tabs.get(&active).copied())
            .context("The saved active tab was not restored")?;
        workspace_edit(link, json!({"op": "activate", "tab": tab}))?;
        Ok(())
    }

    /// Checkpoints._complete_tab: lay out a saved tab and set its title once
    /// all of its panes exist. `caller` is any terminal of its session.
    fn complete_tab(&self, link: &mut impl Link, caller: u64, saved: &Value, original: &Value) -> Result<()> {
        let Some(&tab) = id(&original["id"]).and_then(|saved| self.tabs.get(&saved)) else { return Ok(()) };
        let mut group = map_value(original, &self.ids);
        group["id"] = json!(tab);
        let size = |i: usize| saved["size"][i].as_f64().unwrap_or(0.).trunc();
        let area = original.get("area").filter(|a| !a.is_null()).cloned()
            .unwrap_or_else(|| json!([0, 34, size(0), (size(1) - 34.).max(1.)]));
        workspace_edit(link, json!({"op": "tab", "tab": tab, "layout": encode_tab(&group), "settings": {"area": area}}))?;
        let title = text(&original["title"]);
        if !title.is_empty() {
            let _ = link.rpc(caller, "tab.set_title", json!({"id": tab, "title": title}));
        }
        Ok(())
    }


    /// Checkpoints._open_chromiums: a window's chromiums open on its own
    /// connection, through their owner or its first terminal, then take
    /// their places in its saved tabs.
    fn open_chromiums(&mut self, link: &mut impl Link, saved: &Value) -> Result<()> {
        let chromiums = list(&saved["chromiums"]);
        if chromiums.is_empty() {
            return Ok(());
        }
        let creator = list(&saved["panes"]).iter().find(|p| p.get("filetree").is_none())
            .map(|p| self.restored(&p["id"])).transpose()?.context("No terminal to open chromiums through")?;
        // Template copies go first: a template can be a profile that another
        // saved chromium reopens and locks.
        let templated = |c: &&Value| !c["profile_template"].is_null();
        let ordered = chromiums.iter().filter(templated).chain(chromiums.iter().filter(|c| !templated(c)));
        let mut opened = BTreeSet::new();
        for chromium in ordered {
            let owner = if chromium["owner"].is_null() { creator } else { self.restored(&chromium["owner"])? };
            let restored = self.open_chromium(link, owner, chromium)?;
            let saved_id = id(&chromium["id"]).context("Checkpoint chromium has no ID")?;
            self.ids.insert(saved_id, restored);
            opened.insert(pane_id::address(saved_id));
        }
        sync(link);
        let tabs = list(&saved["tabs"]);
        for original in tabs {
            let Some(saved_tab) = id(&original["id"]) else { continue };
            // A browser-only move leaves the owner in place. A tab of only
            // chromiums is new: its first chromium's move creates it.
            let mut tab = self.tabs.get(&saved_tab).copied();
            for key in keys(&original["tree"]).iter().filter(|key| opened.contains(*key)) {
                let pane = self.restored_key(key)?;
                let mut request = json!({"type": "regroup", "pane": pane_id::address(pane), "tab": tab, "browser_only": true});
                if tab.is_none() && self.keep_ids {
                    request["new_tab"] = json!(saved_tab);
                }
                let reply = checked(link, request)?;
                tab = Some(id(&reply["tab"]).context("Missing regrouped tab")?);
            }
            if let Some(tab) = tab {
                self.tabs.insert(saved_tab, tab);
            }
        }
        // Opening a chromium in its owner's tab disturbed that layout too.
        for original in tabs {
            sync(link);
            self.complete_tab(link, creator, saved, original)?;
        }
        sync(link);
        let order = self.order(Some(saved));
        workspace_edit(link, json!({"op": "reorder", "tabs": order}))?;
        Ok(())
    }

    /// Checkpoints._open_chromium: the saved pages with fresh page state, in
    /// a temporary profile when the saved one is missing or locked.
    fn open_chromium(&self, link: &mut impl Link, owner: u64, saved: &Value) -> Result<u64> {
        let urls = list(&saved["urls"]);
        let mut params = json!({"url": urls.first().map(text).unwrap_or_default()});
        if self.keep_ids {
            let own = id(&saved["id"]).unwrap_or(0);
            let through = list(&self.document["windows"]).iter().flat_map(|w| list(&w["chromiums"]))
                .filter_map(|c| id(&c["id"])).fold(own, u64::max);
            params["id"] = json!(own);
            params["through"] = json!(through);
        }
        for field in ["profile", "profile_template"] {
            if !saved[field].is_null() {
                params[field] = json!(text(&saved[field]));
            }
        }
        let mut reply = link.rpc(owner, "chromium.create", params.clone());
        let named = params.get("profile_template").is_some() || !text(&params["profile"]).is_empty();
        if let Err(error) = &reply && named {
            eprintln!("Checkpoint import: {error}; reopening the chromium with a temporary profile");
            if let Some(fields) = params.as_object_mut() {
                fields.remove("profile_template");
            }
            params["profile"] = json!("");
            reply = link.rpc(owner, "chromium.create", params);
        }
        let key = text(&reply?["chromium"]);
        // Commands queue until the browser is ready. A new tab becomes
        // selected, so the first page, the saved selection, is reselected.
        for url in urls.iter().skip(1) {
            let _ = link.rpc(owner, "chromium.command", json!({"chromium": key, "action": "tab-new", "args": {"url": text(url)}}));
        }
        if urls.len() > 1 {
            let _ = link.rpc(owner, "chromium.command", json!({"chromium": key, "action": "tab-select", "args": {"chromium_id": 1}}));
        }
        let title = text(&saved["title"]);
        if !title.is_empty() {
            let _ = link.rpc(owner, "chromium.set_title", json!({"chromium": key, "title": title}));
        }
        pane_id::parse(&key).context("Chromium failed to open")
    }
}

/// Checkpoints._split_session: move restored tabs out of the restore
/// session into one new session that no window shows.
fn split_session(link: &mut impl Link, tabs: &[u64]) -> Option<String> {
    let mut session: Option<String> = None;
    for &tab in tabs {
        let mut request = json!({"type": "session_transfer", "tab": tab});
        if let Some(destination) = &session {
            request["destination"] = json!(destination);
        }
        session = Some(text(&checked(link, request).ok()?["workspace"]));
    }
    session.filter(|s| !s.is_empty())
}

/// Restores `document` through `owner`; the receipt Graffitty wrote: `ok`,
/// and either `panes`, `tabs` and `sessions` or `error`.
pub fn restore<O: Owner>(owner: &mut O, document: &Value) -> Value {
    if !valid(document) {
        return json!({"ok": false, "error": "Invalid checkpoint"});
    }
    let mut import = Import { document, keep_ids: document["keep_ids"] == true, ids: BTreeMap::new(), tabs: BTreeMap::new() };
    import.run(owner).unwrap_or_else(|error| {
        eprintln!("Checkpoint import: {error:#}");
        json!({"ok": false, "error": error.to_string()})
    })
}

/// The local server at a descriptor.
pub struct Server(pub PathBuf);

impl Owner for Server {
    type Link = ServerLink;
    fn attach(&mut self, workspace: &str, capabilities: Map<String, Value>) -> Result<ServerLink> {
        let connection = Connection::attach(&self.0, &AttachOptions { workspace: workspace.to_owned(), capabilities })?;
        ServerLink::from_connection(connection)
    }
}

/// Only a launch can start a missing server. Once the first workspace
/// exists, a disconnect must fail the restore on that same server.
struct StartupServer<'a> {
    server: Server,
    launch: Option<&'a Launch>,
}

impl Owner for StartupServer<'_> {
    type Link = ServerLink;
    fn attach(&mut self, workspace: &str, capabilities: Map<String, Value>) -> Result<ServerLink> {
        let Some(launch) = self.launch else {
            return self.server.attach(workspace, capabilities);
        };
        let options = AttachOptions { workspace: workspace.to_owned(), capabilities };
        let connection = Connection::connect_or_start(&self.server.0, launch, &options)?;
        self.launch = None;
        ServerLink::from_connection(connection)
    }
}

impl ServerLink {
    fn from_connection(mut connection: Connection) -> Result<Self> {
        // Every new pane brings the whole topology. Otherwise a large one
        // arrives 8 KiB per poll, and each request waits for it.
        connection.client.relay_reads()?;
        let mut link = ServerLink { connection, panes: Vec::new(), revision: 0, workspace: String::new() };
        let events = link.connection.client.poll()?;
        for event in events {
            link.absorb(&event);
        }
        Ok(link)
    }
}

/// A connection that presents nothing: it only follows topology.
pub struct ServerLink {
    connection: Connection,
    panes: Vec<(u64, u64)>,
    revision: u64,
    workspace: String,
}

/// request_action and remote_call wait 10 s.
const TIMEOUT: Duration = Duration::from_secs(10);

impl ServerLink {
    fn absorb(&mut self, event: &Event) {
        match event {
            Event::Ready(ready) => self.workspace = text(&ready["workspace"]),
            Event::Topology(topology) => {
                self.panes = list(&topology["panes"]).iter()
                    .filter_map(|p| Some((id(&p["id"])?, id(&p["tab"])?)))
                    .collect();
                if let Some(revision) = id(&topology["workspace_revision"]) {
                    self.revision = revision;
                }
                if let Some(workspace) = topology["workspace"].as_str() {
                    self.workspace = workspace.to_owned();
                }
            }
            _ => {}
        }
    }

    fn request(&mut self, request: Value) -> Result<Value> {
        let mut events = Vec::new();
        let reply = self.connection.client.request(request, TIMEOUT, |event| events.push(event));
        for event in &events {
            self.absorb(event);
        }
        let reply = reply?;
        if let Some(revision) = id(&reply["workspace_state"]["revision"]) {
            self.revision = revision;
        }
        Ok(reply)
    }
}

impl Link for ServerLink {
    fn action(&mut self, request: Value) -> Result<Value> {
        self.request(request)
    }

    fn rpc(&mut self, pane: u64, method: &str, params: Value) -> Result<Value> {
        let reply = self.request(json!({"type": "rpc", "session": pane, "method": method, "params": params}))?;
        Ok(reply["result"].clone())
    }

    fn tab_of(&self, pane: u64) -> Option<u64> {
        self.panes.iter().find(|(id, _)| *id == pane).map(|(_, tab)| *tab)
    }

    fn panes(&self) -> Vec<u64> {
        self.panes.iter().map(|(id, _)| *id).collect()
    }

    fn revision(&self) -> u64 {
        self.revision
    }

    fn workspace(&self) -> String {
        self.workspace.clone()
    }
}

/// Imports a CLI-prepared checkpoint into the server at `descriptor` and
/// writes the receipt the CLI waits for; the receipt.
pub fn import(descriptor: &Path, prepared: &Path) -> Result<Value> {
    let document: Value = serde_json::from_slice(&std::fs::read(prepared)?).unwrap_or(Value::Null);
    import_document(descriptor, &document, None)
}

/// Restore the same parsed document used for window presentation. Only
/// a cold local launch may supply a server to start.
pub fn import_document(descriptor: &Path, document: &Value, launch: Option<&Launch>) -> Result<Value> {
    let mut owner = StartupServer { server: Server(descriptor.to_owned()), launch };
    let receipt = restore(&mut owner, document);
    if let Some(path) = document["receipt"].as_str() {
        std::fs::write(path, serde_json::to_vec(&receipt)?)?;
    }
    ensure!(receipt["ok"] == true, "{}", text(&receipt["error"]));
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    /// A server's sessions: pane → (session, tab), and every request sent.
    #[derive(Default)]
    struct World {
        panes: Vec<(u64, String, u64)>,
        next_pane: u64,
        next_tab: u64,
        next_chromium: u64,
        sessions: u64,
        requests: Vec<(String, Value)>,
        refuse_profiles: bool,
    }

    struct Fake(Rc<RefCell<World>>);
    struct FakeLink(Rc<RefCell<World>>, String);

    impl Owner for Fake {
        type Link = FakeLink;
        fn attach(&mut self, workspace: &str, capabilities: Map<String, Value>) -> Result<FakeLink> {
            let mut world = self.0.borrow_mut();
            world.requests.push((workspace.to_owned(), json!({"type": "attach", "capabilities": capabilities})));
            if capabilities.get("require_workspace") != Some(&json!(true)) {
                world.sessions += 1;
                world.next_pane += 1;
                world.next_tab += 1;
                let (pane, tab) = (world.next_pane, world.next_tab);
                world.panes.push((pane, workspace.to_owned(), tab));
            }
            Ok(FakeLink(self.0.clone(), workspace.to_owned()))
        }
    }

    impl Link for FakeLink {
        fn action(&mut self, request: Value) -> Result<Value> {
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
                "regroup" => {
                    let pane = pane_id::parse(request["pane"].as_str().unwrap()).unwrap();
                    let tab = match request["tab"].as_u64() {
                        Some(tab) => tab,
                        None => { world.next_tab += 1; world.next_tab }
                    };
                    let session = self.1.clone();
                    match world.panes.iter_mut().find(|p| p.0 == pane) {
                        Some(entry) => entry.2 = tab,
                        None => world.panes.push((pane, session, tab)),
                    }
                    json!({"tab": tab})
                }
                "session_transfer" => {
                    let destination = match request["destination"].as_str() {
                        Some(d) => d.to_owned(),
                        None => { world.sessions += 1; format!("${}", world.sessions) }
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

        fn rpc(&mut self, pane: u64, method: &str, params: Value) -> Result<Value> {
            let mut world = self.0.borrow_mut();
            world.requests.push((self.1.clone(), json!({"type": "rpc", "session": pane, "method": method, "params": params})));
            let tab = world.panes.iter().find(|p| p.0 == pane).map(|p| p.2).unwrap_or(0);
            Ok(match method {
                "filetree.toggle" => {
                    world.next_pane += 1;
                    let id = world.next_pane;
                    world.panes.push((id, self.1.clone(), tab));
                    json!({"pane": pane_id::address(id)})
                }
                "chromium.create" => {
                    if world.refuse_profiles
                        && (!text(&params["profile"]).is_empty()
                            || !text(&params["profile_template"]).is_empty())
                    {
                        bail!("Profile is in use");
                    }
                    world.next_chromium += 1;
                    let id = pane_id::CHROMIUM_BASE + world.next_chromium;
                    world.panes.push((id, self.1.clone(), tab));
                    json!({"chromium": pane_id::address(id)})
                }
                _ => json!({}),
            })
        }

        fn tab_of(&self, pane: u64) -> Option<u64> {
            self.0.borrow().panes.iter().find(|p| p.0 == pane).map(|p| p.2)
        }

        fn panes(&self) -> Vec<u64> {
            self.0.borrow().panes.iter().filter(|p| p.1 == self.1).map(|p| p.0).collect()
        }

        fn revision(&self) -> u64 {
            7
        }

        fn workspace(&self) -> String {
            self.1.clone()
        }
    }

    fn window(panes: Value, tabs: Value, chromiums: Value, active: u64) -> Value {
        json!({"panes": panes, "tabs": tabs, "chromiums": chromiums, "active": active,
            "size": [1000, 700], "position": [0, 0], "plugin": "flat-2d"})
    }

    fn tab(id: u64, panes: &[&str], title: &str) -> Value {
        let windows: Vec<Value> = panes.iter()
            .map(|p| json!({"pane": p, "shown": true, "rect": {"rect2": [1, 2, 3, 4]}})).collect();
        json!({"id": id, "title": title, "focused": panes[0], "tree": {"windows": windows, "tiling": true, "tiles": {}}})
    }

    fn sent<'a>(world: &'a World, kind: &str) -> Vec<&'a Value> {
        world.requests.iter().map(|(_, r)| r).filter(|r| r["type"] == kind).collect()
    }

    /// Two saved windows: the first restores into a new session through its
    /// seed pane, the second moves into a windowless session of its own.
    #[test]
    fn a_checkpoint_restores_through_owner_actions() {
        let mut document = json!({"version": 1, "keep_ids": true, "windows": [
            window(json!([
                {"id": 3, "cwd": "/a", "title": "first", "font_size": 15},
                {"id": 4, "cwd": "/b"},
                {"id": 5, "filetree": {"owner": 3, "root": "/a"}},
            ]), json!([tab(10, &["t3", "t4", "t5"], "Work")]), json!([]), 10),
            window(json!([{"id": 6, "cwd": "/c", "spawned_by": 3}]),
                json!([tab(11, &["t6", "c2"], ""), tab(12, &["c3"], "")]),
                json!([{"id": pane_id::CHROMIUM_BASE + 2, "owner": 6, "urls": ["https://a", "https://b"]},
                       {"id": pane_id::CHROMIUM_BASE + 3, "owner": null, "urls": ["https://c"], "profile": "work"}]), 11),
        ]});
        let world = Rc::new(RefCell::new(World { refuse_profiles: true, ..World::default() }));
        let receipt = restore(&mut Fake(world.clone()), &document);
        assert_eq!(receipt["ok"], true, "{receipt}");
        let world = world.borrow();
        let (name, attach) = &world.requests[0];
        assert!(name.is_empty());
        assert_eq!(attach["capabilities"]["new_session"], true);
        assert_eq!(attach["capabilities"]["spawn"], json!({"cwd": "/a"}));
        assert_eq!(attach["capabilities"]["saved"], json!({"id": 3, "through": 12, "tab": 10}));
        // t3 is the seed pane (1); t4 joins its tab; t6 opens its own.
        assert_eq!(receipt["panes"]["3"], 1);
        let creates = sent(&world, "create");
        assert_eq!(creates[0]["kind"], "pane");
        assert_eq!(creates[0]["session"], 1);
        assert_eq!(creates[0]["id"], 4);
        assert!(creates[0].get("tab").is_none(), "a joining pane does not open its tab");
        assert_eq!(creates[1]["kind"], "tab");
        assert_eq!(creates[1]["tab"], 11);
        assert_eq!(sent(&world, "font_size")[0]["session"], 1);
        // The first tab's layout names restored panes.
        let edits = sent(&world, "workspace_edit");
        let layout = &edits.iter().find(|e| e["edit"]["op"] == "tab").unwrap()["edit"]["layout"];
        let keys: Vec<_> = layout["windows"].as_array().unwrap().iter().map(|w| w["key"].clone()).collect();
        let restored = |saved: &str| json!(pane_id::address(receipt["panes"][saved].as_u64().unwrap()));
        assert_eq!(keys, vec![restored("3"), restored("4"), restored("5")]);
        assert_eq!(layout["rect"], Value::Null);
        assert_eq!(layout["windows"][0]["rect"], json!([1, 2, 3, 4]));
        assert_eq!(layout["tiles"], Value::Null);
        assert_eq!(layout["focused"], restored("3"));
        // The second window's tab moves to a new session, finished there.
        assert_eq!(sent(&world, "session_transfer").len(), 1);
        assert_eq!(receipt["sessions"], json!([name, "$2"]));
        let hidden: Vec<_> = world.requests.iter().filter(|(w, _)| w == "$2").map(|(_, r)| r).collect();
        assert!(hidden.iter().any(|r| r["method"] == "chromium.create"), "chromiums open on their session's link");
        // A refused profile reopens in a temporary one.
        let creates: Vec<_> = hidden.iter().filter(|r| r["method"] == "chromium.create").collect();
        assert_eq!(creates.len(), 3);
        assert_eq!(creates[2]["params"]["profile"], "");
        assert!(hidden.iter().any(|r| r["params"]["action"] == "tab-select"));
        let graph = hidden.iter().find(|r| r["type"] == "restore_graph").unwrap();
        assert_eq!(graph["spawned"], json!([{"pane": 6, "spawned_by": 3, "dies_with_parent": false}]));
        assert_eq!(graph["ids"]["t3"], restored("3"));
        assert!(hidden.iter().any(|r| r["edit"]["op"] == "activate"));
        // The tab of only chromiums is created by its first chromium's move.
        let new_tab = hidden.iter().find(|r| r["type"] == "regroup" && r["tab"].is_null()).unwrap();
        assert_eq!(new_tab["new_tab"], 12);
        assert!(receipt["tabs"]["12"].is_u64());
    }

    #[test]
    fn an_invalid_checkpoint_is_refused_without_attaching() {
        let world = Rc::new(RefCell::new(World::default()));
        let receipt = restore(&mut Fake(world.clone()), &json!({"version": 1, "windows": [{"panes": []}]}));
        assert_eq!(receipt, json!({"ok": false, "error": "Invalid checkpoint"}));
        assert!(world.borrow().requests.is_empty());
    }

    #[test]
    fn graph_routes_and_reroutes_follow_restored_panes() {
        let ids = BTreeMap::from([(3, 9), (pane_id::CHROMIUM_BASE + 1, pane_id::CHROMIUM_BASE + 4)]);
        let group = json!({"focused": "t3", "title": "x", "graph_visual": {
            "routes": {"t3/out>c1/in": {"via": ["r1"]}}, "reroutes": {"r1": {"position": {"vec2": [5, 6]}}}},
            "tree": {"physics_anchor": "c1", "windows": [{"pane": "t3"}]}});
        let tab = encode_tab(&map_value(&group, &ids));
        assert_eq!(tab["graph_visual"]["routes"], json!({"t9/out>c4/in": {"via": ["r1"]}}));
        assert_eq!(tab["graph_visual"]["reroutes"]["r1"]["position"], json!([5, 6]));
        assert_eq!(tab["physics_anchor"], "c4");
        assert_eq!(tab["windows"][0], json!({"key": "t9", "shown": true, "stashed": false, "graph_floating": false, "rect": [24., 60., 800., 500.]}));
        assert_eq!(tab["axis"], "h");
        assert_eq!(map_route("t5/a>t3/b", &|k: &str| ids.get(&pane_id::parse(k)?).map(|i| pane_id::address(*i))), "t5/a>t9/b");
    }

    #[test]
    fn saved_shell_survives_a_generated_launcher_without_leaking_its_arguments() {
        let shell = json!({"program":"/bin/zsh","args":["-i"],"login":true});
        let mut pane = json!({"shell": shell});
        assert_eq!(spawn_options(&pane), json!({"shell":"/bin/zsh","args":["-i"],"login":true}));
        pane["restore_shell"] = json!("/run/launcher");
        assert_eq!(spawn_options(&pane), json!({"shell":"/run/launcher","login":false,
            "checkpoint_shell":shell,"shell_integration":false}));
    }

    #[test]
    fn a_relaunched_pane_runs_its_prepared_command_plainly() {
        let options = spawn_options(&json!({"cwd": "/w", "restore_shell": "/bin/sh", "restore_args": ["-c", "x"]}));
        assert_eq!(options, json!({"cwd": "/w", "shell": "/bin/sh", "args": ["-c", "x"], "login": false, "shell_integration": false}));
        assert!(saved_identity(&json!({"windows": []}), &json!({"id": 1}), true).is_empty());
    }

    #[test]
    fn expanded_split_pane_maps_and_encodes_on_restore() {
        let ids = BTreeMap::from([(3, 9), (4, 10), (pane_id::CHROMIUM_BASE + 1, pane_id::CHROMIUM_BASE + 4)]);
        let group = json!({
            "focused": "t4",
            "tree": {
                "tiling": true,
                "expanded": "t4",
                "tiles": {"axis": "h", "children": [{"pane": "t3"}, {"pane": "t4"}]},
                "windows": [{"pane": "t3"}, {"pane": "t4"}],
            }
        });
        let encoded = encode_tab(&map_value(&group, &ids));
        assert_eq!(encoded["expanded"], "t10");
        assert_eq!(encoded["focused"], "t10");

        let browser = json!({"focused": "c1", "tree": {"tiling": true, "expanded": "c1", "windows": [{"pane": "t3"}, {"pane": "c1"}]}});
        assert_eq!(encode_tab(&map_value(&browser, &ids))["expanded"], "c4");

        let unexpanded = json!({"focused": "t3", "tree": {"tiling": true, "windows": [{"pane": "t3"}, {"pane": "t4"}]}});
        assert_eq!(encode_tab(&map_value(&unexpanded, &ids))["expanded"], Value::Null);

        let mut split_tab = tab(10, &["t3", "t4"], "Split");
        split_tab["focused"] = json!("t4");
        split_tab["tree"]["expanded"] = json!("t4");
        let document = json!({"version": 1, "windows": [
            window(json!([{"id": 3, "cwd": "/a"}, {"id": 4, "cwd": "/b"}]), json!([split_tab]), json!([]), 10)
        ]});
        let world = Rc::new(RefCell::new(World::default()));
        let receipt = restore(&mut Fake(world.clone()), &document);
        assert_eq!(receipt["ok"], true, "{receipt}");
        let world = world.borrow();
        let layout = &sent(&world, "workspace_edit")
            .into_iter()
            .find(|e| e["edit"]["op"] == "tab")
            .unwrap()["edit"]["layout"];
        let restored_4 = pane_id::address(receipt["panes"]["4"].as_u64().unwrap());
        assert_eq!(layout["expanded"], restored_4);
        assert_eq!(layout["focused"], restored_4);
    }

    /// Multi-window Chromium restore preserves selected-first page order,
    /// distinct persistent profiles, profile-template ordering, null-owner
    /// terminal resolution, and pinned titles without keeping IDs when disabled.
    #[test]
    fn multi_window_chromium_restore_preserves_selected_page_profiles_templates_and_titles() {
        let first_chromium = pane_id::CHROMIUM_BASE + 1;
        let second_chromium = pane_id::CHROMIUM_BASE + 2;
        let templated_chromium = pane_id::CHROMIUM_BASE + 3;
        let document = json!({
            "version": 1,
            "keep_ids": false,
            "windows": [
                window(
                    json!([
                        {"id": 11, "cwd": "/work", "filetree": {"owner": 10, "root": "/work"}},
                        {"id": 10, "cwd": "/work"},
                    ]),
                    json!([tab(100, &["t10", "t11", "c1"], "Win0")]),
                    json!([{
                        "id": first_chromium,
                        "owner": null,
                        "urls": ["http://site/second.html?window=0", "http://site/first.html?window=0"],
                        "profile": "/profiles/0",
                        "title": "Window Zero",
                    }]),
                    100,
                ),
                window(
                    json!([{"id": 20, "cwd": "/work"}]),
                    json!([tab(200, &["t20", "c2", "c3"], "Win1")]),
                    json!([
                        {
                            "id": second_chromium,
                            "owner": 20,
                            "urls": ["http://site/second.html?window=1", "http://site/first.html?window=1"],
                            "profile": "/profiles/1",
                        },
                        {
                            "id": templated_chromium,
                            "owner": 20,
                            "urls": ["http://site/clone.html"],
                            "profile_template": "/profiles/1",
                        },
                    ]),
                    200,
                ),
            ],
        });

        let world = Rc::new(RefCell::new(World::default()));
        let receipt = restore(&mut Fake(world.clone()), &document);
        assert_eq!(receipt["ok"], true, "{receipt}");
        assert_eq!(receipt["sessions"], json!(["", "$2"]));
        let world = world.borrow();

        // Window 0: null owner resolves to its first non-filetree terminal (pane 1),
        // opens the selected URL first, creates the background tab, re-selects tab 1,
        // keeps its persistent profile, omits saved IDs, and restores its title.
        let win0_rpcs: Vec<&Value> = world
            .requests
            .iter()
            .filter(|(w, r)| w.is_empty() && r["type"] == "rpc")
            .map(|(_, r)| r)
            .collect();
        let win0_creates: Vec<&Value> = win0_rpcs
            .iter()
            .copied()
            .filter(|r| r["method"] == "chromium.create")
            .collect();
        assert_eq!(win0_creates.len(), 1);
        assert_eq!(win0_creates[0]["session"], 1);
        assert_eq!(
            win0_creates[0]["params"],
            json!({"url": "http://site/second.html?window=0", "profile": "/profiles/0"})
        );
        let win0_cmds: Vec<&Value> = win0_rpcs
            .iter()
            .copied()
            .filter(|r| r["method"] == "chromium.command")
            .collect();
        assert_eq!(win0_cmds.len(), 2);
        assert_eq!(
            win0_cmds[0]["params"],
            json!({"chromium": "c1", "action": "tab-new", "args": {"url": "http://site/first.html?window=0"}})
        );
        assert_eq!(
            win0_cmds[1]["params"],
            json!({"chromium": "c1", "action": "tab-select", "args": {"chromium_id": 1}})
        );
        assert!(win0_rpcs.iter().any(|r| {
            r["method"] == "chromium.set_title"
                && r["params"] == json!({"chromium": "c1", "title": "Window Zero"})
        }));
        let win0_regroups: Vec<&Value> = world
            .requests
            .iter()
            .filter(|(w, r)| w.is_empty() && r["type"] == "regroup" && r["browser_only"] == true)
            .map(|(_, r)| r)
            .collect();
        assert_eq!(win0_regroups.len(), 1);
        assert_eq!(win0_regroups[0]["pane"], "c1");
        assert_eq!(win0_regroups[0]["tab"], 1);

        // Window 1: template copy opens before the chromium that locks /profiles/1,
        // and the second window's multi-tab selection order is preserved on "$2".
        let win1_rpcs: Vec<&Value> = world
            .requests
            .iter()
            .filter(|(w, r)| w == "$2" && r["type"] == "rpc")
            .map(|(_, r)| r)
            .collect();
        let win1_creates: Vec<&Value> = win1_rpcs
            .iter()
            .copied()
            .filter(|r| r["method"] == "chromium.create")
            .collect();
        assert_eq!(win1_creates.len(), 2);
        assert_eq!(win1_creates[0]["session"], 2);
        assert_eq!(win1_creates[1]["session"], 2);
        assert_eq!(
            win1_creates[0]["params"],
            json!({"url": "http://site/clone.html", "profile_template": "/profiles/1"})
        );
        assert_eq!(
            win1_creates[1]["params"],
            json!({"url": "http://site/second.html?window=1", "profile": "/profiles/1"})
        );
        let win1_cmds: Vec<&Value> = win1_rpcs
            .iter()
            .copied()
            .filter(|r| r["method"] == "chromium.command")
            .collect();
        assert_eq!(win1_cmds.len(), 2);
        assert_eq!(
            win1_cmds[0]["params"],
            json!({"chromium": "c3", "action": "tab-new", "args": {"url": "http://site/first.html?window=1"}})
        );
        assert_eq!(
            win1_cmds[1]["params"],
            json!({"chromium": "c3", "action": "tab-select", "args": {"chromium_id": 1}})
        );
        let win1_regroups: Vec<&Value> = world
            .requests
            .iter()
            .filter(|(w, r)| w == "$2" && r["type"] == "regroup" && r["browser_only"] == true)
            .map(|(_, r)| r)
            .collect();
        assert_eq!(win1_regroups.len(), 2);
        assert_eq!(win1_regroups[0]["pane"], "c3");
        assert_eq!(win1_regroups[0]["tab"], 2);
        assert_eq!(win1_regroups[1]["pane"], "c2");
        assert_eq!(win1_regroups[1]["tab"], 2);
        let win1_layout = &world
            .requests
            .iter()
            .find(|(w, r)| w == "$2" && r["type"] == "workspace_edit" && r["edit"]["op"] == "tab")
            .unwrap()
            .1["edit"]["layout"];
        let win1_keys: Vec<&str> = win1_layout["windows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w["key"].as_str().unwrap())
            .collect();
        assert_eq!(win1_keys, vec!["t2", "c3", "c2"]);
        assert_eq!(receipt["panes"][&templated_chromium.to_string()], pane_id::CHROMIUM_BASE + 2);
        assert_eq!(receipt["panes"][&second_chromium.to_string()], pane_id::CHROMIUM_BASE + 3);

        // When profiles and templates are refused, open_chromium strips profile_template
        // and retries with a temporary profile (`profile: ""`).
        let refused_world = Rc::new(RefCell::new(World {
            refuse_profiles: true,
            ..World::default()
        }));
        let refused_receipt = restore(&mut Fake(refused_world.clone()), &document);
        assert_eq!(refused_receipt["ok"], true, "{refused_receipt}");
        let refused_world = refused_world.borrow();
        let refused_win1_creates: Vec<&Value> = refused_world
            .requests
            .iter()
            .filter(|(w, r)| w == "$2" && r["type"] == "rpc" && r["method"] == "chromium.create")
            .map(|(_, r)| r)
            .collect();
        assert_eq!(refused_win1_creates.len(), 4);
        assert_eq!(
            refused_win1_creates[0]["params"],
            json!({"url": "http://site/clone.html", "profile_template": "/profiles/1"})
        );
        assert_eq!(
            refused_win1_creates[1]["params"],
            json!({"url": "http://site/clone.html", "profile": ""})
        );
        assert!(refused_win1_creates[1]["params"].get("profile_template").is_none());
        assert_eq!(
            refused_win1_creates[2]["params"],
            json!({"url": "http://site/second.html?window=1", "profile": "/profiles/1"})
        );
        assert_eq!(
            refused_win1_creates[3]["params"],
            json!({"url": "http://site/second.html?window=1", "profile": ""})
        );
    }

    /// Three-window restore transfers multi-tab windowless sessions into one
    /// destination per window and restores pane titles, font sizes, filetrees,
    /// graphs (with integer `run_messages` and `spawned` links) and active tabs.
    #[test]
    fn three_window_restore_preserves_multi_tab_transfers_pane_fields_and_graph() {
        let mut first_window = window(
            json!([
                {"id": 1, "cwd": "/a", "title": "Alpha", "font_size": 16},
                {"id": 2, "cwd": "/b", "title": "Beta", "font_size": 18},
                {"id": 3, "title": "Tree", "filetree": {"owner": 1, "root": "/tree"}},
            ]),
            json!([tab(10, &["t1", "t2", "t3"], "Main")]),
            json!([]),
            10,
        );
        first_window["graph"] = json!({
            "edges": [{"from": "t1", "to": "t2", "from_port": "send", "to_port": "in"}],
            "run_messages": 5.0,
        });
        let second_window = window(
            json!([{"id": 5, "cwd": "/c", "title": "Second", "font_size": 14}]),
            json!([tab(20, &["t5"], "Work")]),
            json!([]),
            20,
        );
        let mut third_window = window(
            json!([
                {"id": 6, "cwd": "/d", "title": "Third-A"},
                {"id": 7, "cwd": "/d", "title": "Third-B"},
                {"id": 8, "cwd": "/d", "title": "Third-C", "spawned_by": 6, "dies_with_parent": true},
            ]),
            json!([tab(30, &["t6", "t7"], "Pair"), tab(31, &["t8"], "Solo")]),
            json!([]),
            31,
        );
        third_window["graph"] = json!({
            "edges": [{"from": "t6", "to": "t7", "from_port": "out", "to_port": "in"}],
            "run_messages": 7,
        });
        let document = json!({
            "version": 1,
            "keep_ids": true,
            "source": "checkpoint-1.json",
            // Chosen from a longer checkpoint: the second session was left out.
            "source_windows": [0, 2, 3],
            "windows": [first_window, second_window, third_window],
        });
        let world = Rc::new(RefCell::new(World::default()));
        let receipt = restore(&mut Fake(world.clone()), &document);
        assert_eq!(receipt["ok"], true, "{receipt}");
        assert_eq!(receipt["sessions"], json!(["", "$2", "$3"]));

        let world = world.borrow();
        let pane = |saved: u64| receipt["panes"][saved.to_string()].as_u64().unwrap();
        let tab_id = |saved: u64| receipt["tabs"][saved.to_string()].as_u64().unwrap();

        let origins: Vec<_> = sent(&world, "session_origin").iter().map(|r| r["origin"].clone()).collect();
        assert_eq!(json!(origins), json!([{"checkpoint":"checkpoint-1.json","window":0},
            {"checkpoint":"checkpoint-1.json","window":2}, {"checkpoint":"checkpoint-1.json","window":3}]));

        // Multi-tab windowless sessions transfer later tabs into the same destination.
        let transfers = sent(&world, "session_transfer");
        assert_eq!(transfers.len(), 3, "{transfers:?}");
        assert_eq!(transfers[0]["tab"], tab_id(20));
        assert!(transfers[0].get("destination").is_none());
        assert_eq!(transfers[1]["tab"], tab_id(30));
        assert!(transfers[1].get("destination").is_none());
        assert_eq!(transfers[2]["tab"], tab_id(31));
        assert_eq!(transfers[2]["destination"], "$3");

        let rpcs = sent(&world, "rpc");
        for (saved, title) in [(1, "Alpha"), (2, "Beta"), (3, "Tree"), (5, "Second")] {
            assert!(
                rpcs.iter().any(|r| {
                    r["method"] == "window.set_title"
                        && r["session"] == pane(saved)
                        && r["params"]["title"] == title
                }),
                "missing title {title} for saved pane {saved}"
            );
        }
        let fonts = sent(&world, "font_size");
        for (saved, size) in [(1, 16), (2, 18), (5, 14)] {
            assert!(
                fonts.iter().any(|r| {
                    r["session"] == pane(saved) && r["size"] == size && r["remember"] == false
                }),
                "missing font_size {size} for saved pane {saved}"
            );
        }
        assert!(
            rpcs.iter().any(|r| {
                r["method"] == "filetree.toggle"
                    && r["session"] == pane(1)
                    && r["params"] == json!({"root": "/tree", "pane_id": 3})
            }),
            "missing filetree.toggle with remapped owner and pane_id"
        );

        let graph_on = |ws: &str| {
            world
                .requests
                .iter()
                .find(|(session, r)| session == ws && r["type"] == "restore_graph")
                .map(|(_, r)| r)
                .unwrap()
        };
        let g0 = graph_on("");
        assert_eq!(g0["graph"]["run_messages"], json!(5));
        assert_eq!(g0["ids"]["t1"], pane_id::address(pane(1)));
        assert_eq!(g0["ids"]["t3"], pane_id::address(pane(3)));
        let g2 = graph_on("$3");
        assert_eq!(g2["graph"]["run_messages"], json!(7));
        assert_eq!(
            g2["spawned"],
            json!([{"pane": 8, "spawned_by": 6, "dies_with_parent": true}])
        );

        for (ws, saved_active) in [("", 10), ("$2", 20), ("$3", 31)] {
            assert!(
                world.requests.iter().any(|(session, r)| {
                    session == ws
                        && r["type"] == "workspace_edit"
                        && r["edit"] == json!({"op": "activate", "tab": tab_id(saved_active)})
                }),
                "missing activate for {ws} tab {saved_active}"
            );
        }
    }

    #[test]
    fn split_session_stops_when_transfer_fails_or_returns_empty() {
        use std::collections::VecDeque;

        struct ScriptedTransferLink {
            replies: VecDeque<Result<Value>>,
            sent: Vec<Value>,
        }

        impl Link for ScriptedTransferLink {
            fn action(&mut self, request: Value) -> Result<Value> {
                self.sent.push(request);
                self.replies.pop_front().unwrap_or_else(|| bail!("unexpected action"))
            }
            fn rpc(&mut self, _: u64, _: &str, _: Value) -> Result<Value> { Ok(json!({})) }
            fn tab_of(&self, _: u64) -> Option<u64> { None }
            fn panes(&self) -> Vec<u64> { Vec::new() }
            fn revision(&self) -> u64 { 1 }
            fn workspace(&self) -> String { "$1".into() }
        }

        // Empty tab list sends nothing.
        let mut empty = ScriptedTransferLink { replies: VecDeque::new(), sent: Vec::new() };
        assert_eq!(split_session(&mut empty, &[]), None);
        assert!(empty.sent.is_empty());

        // First transfer failure stops immediately without sending tab 42.
        let mut first_fail = ScriptedTransferLink {
            replies: VecDeque::from([Err(anyhow::anyhow!("host detached"))]),
            sent: Vec::new(),
        };
        assert_eq!(split_session(&mut first_fail, &[41, 42]), None);
        assert_eq!(first_fail.sent, vec![json!({"type": "session_transfer", "tab": 41})]);

        // Failure on the second tab stops without sending tab 43.
        let mut second_fail = ScriptedTransferLink {
            replies: VecDeque::from([
                Ok(json!({"workspace": "$2"})),
                Err(anyhow::anyhow!("host detached")),
            ]),
            sent: Vec::new(),
        };
        assert_eq!(split_session(&mut second_fail, &[41, 42, 43]), None);
        assert_eq!(
            second_fail.sent,
            vec![
                json!({"type": "session_transfer", "tab": 41}),
                json!({"type": "session_transfer", "tab": 42, "destination": "$2"}),
            ]
        );

        // Single tab returning an empty workspace string yields None.
        let mut blank = ScriptedTransferLink {
            replies: VecDeque::from([Ok(json!({"workspace": ""}))]),
            sent: Vec::new(),
        };
        assert_eq!(split_session(&mut blank, &[41]), None);
    }

    #[test]
    fn saved_identity_ignores_chromium_ids_and_omits_tab_for_unplaced_pane() {
        let win = json!({
            "panes": [{"id": 3}, {"id": 4}, {"id": 9}],
            "chromiums": [{"id": pane_id::CHROMIUM_BASE + 12}],
            "tabs": [{"id": 7, "tree": {"windows": [{"pane": "t3"}, {"pane": "t4"}]}}],
        });
        let mut saved = json!({"keep_ids": true, "windows": [win]});
        assert_eq!(saved_tabs(&saved), BTreeMap::from([(3, 7), (4, 7)]));
        assert_eq!(
            Value::Object(saved_identity(&saved, &saved["windows"][0]["panes"][0], true)),
            json!({"id": 3, "tab": 7, "through": 9})
        );
        assert_eq!(
            Value::Object(saved_identity(&saved, &saved["windows"][0]["panes"][1], false)),
            json!({"id": 4, "through": 9})
        );
        assert_eq!(
            Value::Object(saved_identity(&saved, &saved["windows"][0]["panes"][2], true)),
            json!({"id": 9, "through": 9})
        );
        saved["keep_ids"] = json!(false);
        assert!(saved_identity(&saved, &saved["windows"][0]["panes"][0], true).is_empty());

        // Plain cwd keeps default shell; Windows PowerShell restore passes prepared args plainly.
        assert_eq!(spawn_options(&json!({"cwd": "/work"})), json!({"cwd": "/work"}));
        let windows = spawn_options(&json!({
            "cwd": "C:/work",
            "restore_shell": "pwsh.exe",
            "restore_args": ["-NoLogo", "-NoExit", "-ExecutionPolicy", "Bypass", "-File", "C:/restore/pane-3.ps1"],
        }));
        assert_eq!(
            windows,
            json!({
                "cwd": "C:/work",
                "shell": "pwsh.exe",
                "args": ["-NoLogo", "-NoExit", "-ExecutionPolicy", "Bypass", "-File", "C:/restore/pane-3.ps1"],
                "login": false,
                "shell_integration": false,
            })
        );
    }

    #[test]
    fn encode_tab_and_map_value_preserve_stashed_negative_rect_split_weights_and_literal_percent_title() {
        let ids = BTreeMap::from([
            (1, 11),
            (2, 12),
            (7, 17),
            (9, 19),
            (10, 20),
            (pane_id::CHROMIUM_BASE + 1, pane_id::CHROMIUM_BASE + 5),
        ]);
        let literal_title = json!({
            "focused": "c1",
            "title": "%1",
            "tree": {"windows": [{"pane": "t1"}, {"pane": "c1"}]},
            "graph_visual": {"routes": {"t1/out>t2/in": ["r1"]}},
        });
        let mapped_title = map_value(&literal_title, &ids);
        assert_eq!(mapped_title["title"], "%1");
        assert_eq!(mapped_title["focused"], "c5");
        assert_eq!(mapped_title["tree"]["windows"][0]["pane"], "t11");
        assert_eq!(mapped_title["tree"]["windows"][1]["pane"], "c5");
        assert_eq!(mapped_title["graph_visual"]["routes"], json!({"t11/out>t12/in": ["r1"]}));

        let stashed_tab = json!({
            "id": 7,
            "title": "review",
            "focused": "t9",
            "tree": {
                "windows": [
                    {"pane": "t7", "rect": {"rect2": [-420.0, 80.0, 400.0, 300.0]}, "stashed": true},
                    {"pane": "t9", "rect": {"rect2": [4.0, 80.0, 800.0, 600.0]}, "shown": true},
                ],
                "tiles": {
                    "axis": "h",
                    "children": [
                        {"pane": "t9", "weight": 0.37},
                        {"pane": "t10", "weight": 0.63},
                    ],
                },
                "tiling": true,
            },
        });
        let mapped = map_value(&stashed_tab, &ids);
        assert_eq!(mapped["title"], "review");
        let encoded = encode_tab(&mapped);
        assert_eq!(encoded["focused"], "t19");
        assert_eq!(encoded["enabled"], true);
        assert_eq!(encoded["windows"][0]["key"], "t17");
        assert_eq!(encoded["windows"][0]["rect"], json!([-420.0, 80.0, 400.0, 300.0]));
        assert_eq!(encoded["windows"][0]["stashed"], true);
        assert_eq!(encoded["tiles"]["axis"], "h");
        assert_eq!(encoded["tiles"]["children"][0]["pane"], "t19");
        assert!((encoded["tiles"]["children"][0]["weight"].as_f64().unwrap() - 0.37).abs() < 1e-6);
        assert_eq!(encoded["tiles"]["children"][1]["pane"], "t20");
        assert!((encoded["tiles"]["children"][1]["weight"].as_f64().unwrap() - 0.63).abs() < 1e-6);
    }

}
