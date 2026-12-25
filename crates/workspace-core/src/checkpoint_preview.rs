//! What a checkpoint holds, as people look at it: its sessions, their tabs,
//! where each pane sits, and the graph between them. Commands, environments,
//! message filters and conversation IDs stay in the checkpoint file.
use crate::{
    checkpoint::pane_agent,
    pane_id,
    tiling::{Axis, GraphVisual, Rect, Reroute, TabLayout, Window},
};
use graffitty_protocol::graph::{Edge, Manifest, Node, Port};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    /// The name the user gave the checkpoint.
    pub name: Option<String>,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Selects this session in a save or a restore.
    pub id: String,
    pub name: String,
    /// The tab the session showed.
    pub active: Option<u64>,
    pub tabs: Vec<Tab>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: u64,
    pub title: String,
    /// Main View, in the same canvas units as the panes.
    pub area: [f32; 4],
    /// Back to front.
    pub panes: Vec<Pane>,
    /// The selected pane's key.
    pub focused: String,
    /// The panes with graph ports.
    pub nodes: Vec<Node>,
    /// Agent graph wires inside this tab.
    pub wires: Vec<Edge>,
    /// Where the user bent those wires.
    pub visual: GraphVisual,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pane {
    pub key: String,
    pub kind: PaneKind,
    pub title: String,
    pub rect: [f32; 4],
    /// Left, top, right and bottom: a tile has none on Main View's edge.
    pub borders: [bool; 4],
    /// The pane that opened this one.
    pub owner: Option<String>,
    /// `claude`, `codex`, … when a conversation is saved with the pane.
    pub agent: Option<String>,
    /// A terminal's folder, or a file tree's root.
    pub folder: Option<String>,
    /// A browser pane's pages.
    pub pages: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneKind {
    Terminal,
    Filetree,
    Chromium,
    /// A graph node that relaunches from its own command.
    Node,
}

/// Sessions, tabs, panes and agents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub sessions: usize,
    pub tabs: usize,
    pub panes: usize,
    pub agents: usize,
}

impl Session {
    pub fn counts(&self) -> Counts {
        let panes = || self.tabs.iter().flat_map(|tab| &tab.panes);
        Counts {
            sessions: 1,
            tabs: self.tabs.len(),
            panes: panes().count(),
            agents: panes().filter(|pane| pane.agent.is_some()).count(),
        }
    }
}

impl Preview {
    /// Reads a document that [`crate::checkpoint::validate`] accepted.
    pub fn from_document(document: &Value) -> Self {
        let sessions = list(&document["windows"]).iter().zip(session_ids(document)).map(|(window, id)| session(window, id)).collect();
        Self { name: document["name"].as_str().map(str::to_owned), sessions }
    }
}

/// Each saved session's ID, in document order: its workspace ID, or
/// `#<index>` (from 0) when that is missing or not unique.
pub fn session_ids(document: &Value) -> Vec<String> {
    let windows = list(&document["windows"]);
    let mut uses = HashMap::new();
    for window in windows {
        *uses.entry(window["workspace"].as_str()).or_insert(0) += 1;
    }
    windows.iter().enumerate()
        .map(|(index, window)| match window["workspace"].as_str() {
            Some(id) if !id.is_empty() && !id.starts_with('#') && uses[&Some(id)] == 1 => id.to_owned(),
            _ => format!("#{index}"),
        })
        .collect()
}

/// Why a list of session IDs selects nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionError {
    Empty,
    Duplicate(String),
    /// Not in the document: for a save, a session that has closed since.
    Unknown(String),
}

impl std::fmt::Display for SelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "Choose at least one session"),
            Self::Duplicate(id) => write!(f, "Session {id} is listed twice"),
            Self::Unknown(id) => write!(f, "Unknown session: {id}"),
        }
    }
}
impl std::error::Error for SelectionError {}

/// Where `chosen` sessions are among `ids`, in the order of `ids`.
pub fn selected(ids: &[String], chosen: &[String]) -> Result<Vec<usize>, SelectionError> {
    if chosen.is_empty() {
        return Err(SelectionError::Empty);
    }
    let mut kept = BTreeSet::new();
    for id in chosen {
        let index = ids.iter().position(|known| known == id).ok_or_else(|| SelectionError::Unknown(id.clone()))?;
        if !kept.insert(index) {
            return Err(SelectionError::Duplicate(id.clone()));
        }
    }
    Ok(kept.into_iter().collect())
}

/// Keeps only the `chosen` sessions of a document, in their saved order;
/// where they were in it. The document is unchanged on an error.
pub fn select_sessions(document: &mut Value, chosen: &[String]) -> Result<Vec<usize>, SelectionError> {
    let kept = selected(&session_ids(document), chosen)?;
    if let Some(windows) = document["windows"].as_array_mut() {
        let mut index = 0;
        windows.retain(|_| {
            index += 1;
            kept.contains(&(index - 1))
        });
    }
    Ok(kept)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A string that shows something.
fn label(value: &Value) -> Option<String> {
    value.as_str().map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// The last part of a path on any platform; the path itself for a root.
fn folder_name(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or(path).to_owned()
}

fn page_name(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().filter(|host| !host.is_empty()).unwrap_or(url).to_owned()
}

fn session(window: &Value, id: String) -> Session {
    let mut panes: HashMap<String, Pane> = list(&window["panes"]).iter().filter_map(terminal)
        .chain(list(&window["chromiums"]).iter().filter_map(chromium))
        .map(|pane| (pane.key.clone(), pane))
        .collect();
    let nodes: Vec<Node> = list(&window["graph"]["nodes"]).iter().filter_map(|saved| node(saved, &panes)).collect();
    let wires: Vec<Edge> = list(&window["graph"]["edges"]).iter().filter_map(wire).collect();
    let tabs: Vec<Tab> = list(&window["tabs"]).iter().map(|saved| tab(window, saved, &mut panes, &nodes, &wires)).collect();
    let name = label(&window["session_name"]).or_else(|| label(&window["automatic_name"]))
        .or_else(|| tabs.iter().map(|tab| &tab.title).find(|title| !title.is_empty()).cloned())
        .unwrap_or_else(|| id.clone());
    Session { id, name, active: window["active"].as_u64(), tabs }
}

/// A saved graph node: only what its ports look like.
fn node(saved: &Value, panes: &HashMap<String, Pane>) -> Option<Node> {
    let key = saved["node"].as_str()?;
    let plain = |ports: Vec<Port>| ports.into_iter().map(|port| Port { icon: None, extra: Default::default(), ..port }).collect();
    let manifest = Manifest::decode(saved["manifest"].clone()).ok()
        .map(|m| Manifest { name: m.name, inputs: plain(m.inputs), outputs: plain(m.outputs), icon: None, extra: Default::default() });
    let provider = panes.get(key)?.agent.clone();
    Some(Node { node: key.to_owned(), kind: None, provider, session_id: None, manifest, extra: Default::default() })
}

/// A saved wire without its message filter.
fn wire(saved: &Value) -> Option<Edge> {
    let edge: Edge = serde_json::from_value(saved.clone()).ok()?;
    Some(Edge { contains: String::new(), outcome: String::new(), extra: Default::default(), ..edge })
}

/// The saved bends of the wires.
fn visual(saved: &Value) -> Option<GraphVisual> {
    let routes = serde_json::from_value(saved["routes"].clone()).ok()?;
    let reroutes = saved["reroutes"].as_object()?.iter()
        .map(|(id, bend)| {
            let at = &bend["position"];
            let position = serde_json::from_value(at.get("vec2").unwrap_or(at).clone()).ok()?;
            Some((id.clone(), Reroute { position }))
        })
        .collect::<Option<_>>()?;
    Some(GraphVisual { routes, reroutes }).filter(|visual| visual.validate().is_ok())
}

fn owner(id: &Value) -> Option<String> {
    id.as_u64().map(pane_id::address)
}

fn terminal(saved: &Value) -> Option<Pane> {
    let key = pane_id::address(saved["id"].as_u64()?);
    let tree = saved.get("filetree").filter(|tree| !tree.is_null());
    let node = saved.get("node").filter(|node| !node.is_null());
    let agent = pane_agent(saved).map(str::to_owned);
    let folder = label(tree.map_or(&saved["cwd"], |tree| &tree["root"]));
    let kind = match (tree, node) {
        (Some(_), _) => PaneKind::Filetree,
        (None, Some(_)) if agent.is_none() => PaneKind::Node,
        _ => PaneKind::Terminal,
    };
    let title = label(&saved["title"])
        .or_else(|| (kind == PaneKind::Node).then(|| label(&node?["command"][0]).map(|program| folder_name(&program))).flatten())
        .or_else(|| folder.as_deref().map(folder_name))
        .unwrap_or_default();
    let owner = tree.and_then(|tree| owner(&tree["owner"])).or_else(|| owner(&saved["spawned_by"]));
    Some(Pane { key, kind, title, rect: [0.; 4], borders: [true; 4], owner, agent, folder, pages: vec![] })
}

fn chromium(saved: &Value) -> Option<Pane> {
    let key = pane_id::address(saved["id"].as_u64()?);
    let pages: Vec<String> = list(&saved["urls"]).iter().filter_map(label).collect();
    let title = label(&saved["title"]).or_else(|| pages.first().map(|url| page_name(url))).unwrap_or_default();
    Some(Pane { key, kind: PaneKind::Chromium, title, rect: [0.; 4], borders: [true; 4], owner: owner(&saved["owner"]), agent: None, folder: None, pages })
}

fn tab(window: &Value, saved: &Value, panes: &mut HashMap<String, Pane>, nodes: &[Node], wires: &[Edge]) -> Tab {
    let area = rect(&saved["area"]).unwrap_or_else(|| {
        // The area a restore uses.
        let size = |axis: usize| window["size"][axis].as_f64().unwrap_or(0.) as f32;
        [0., 34., size(0).max(1.), (size(1) - 34.).max(1.)]
    });
    let layout = layout(saved);
    // The split behind an expanded pane, so that every pane can be seen.
    let rects: BTreeMap<String, Rect> = layout.navigation_rects(area);
    let mut order: Vec<&Window> = layout.windows.iter().collect();
    order.sort_by_key(|window| (window.shown, window.key == layout.focused));
    let placed: Vec<Pane> = order.into_iter()
        .filter_map(|window| {
            let mut pane = panes.remove(&window.key)?;
            pane.rect = rects.get(&window.key).copied().unwrap_or(window.rect);
            pane.borders = layout.borders(layout.enabled && window.in_main(), pane.rect, area);
            Some(pane)
        })
        .collect();
    let has = |key: &str| placed.iter().any(|pane| pane.key == key);
    let nodes = nodes.iter().filter(|node| has(&node.node)).cloned().collect();
    let wires = wires.iter().filter(|wire| has(&wire.from) && has(&wire.to)).cloned().collect();
    let visual = visual(&saved["graph_visual"]).unwrap_or_default();
    let title = label(&saved["title"])
        .or_else(|| placed.iter().find(|pane| pane.key == layout.focused).map(|pane| pane.title.clone()))
        .unwrap_or_default();
    Tab { id: saved["id"].as_u64().unwrap_or(0), title, area, panes: placed, focused: layout.focused, nodes, wires, visual }
}

fn rect(value: &Value) -> Option<Rect> {
    let numbers: Vec<f32> = list(value).iter().filter_map(|v| v.as_f64().map(|n| n as f32).filter(|n| n.is_finite())).collect();
    <[f32; 4]>::try_from(numbers).ok().filter(|rect| rect[2] > 0. && rect[3] > 0.)
}

/// The saved tab as a restore lays it out.
fn layout(saved: &Value) -> TabLayout {
    let tree = &saved["tree"];
    let leaves = if tree.get("pane").is_some() { std::slice::from_ref(tree) } else { list(&tree["windows"]) };
    let windows = leaves.iter()
        .filter_map(|leaf| {
            Some(Window {
                shown: leaf["shown"].as_bool().unwrap_or(true),
                stashed: leaf["stashed"].as_bool().unwrap_or(false),
                graph_floating: leaf["graph_floating"].as_bool().unwrap_or(false),
                ..Window::new(leaf["pane"].as_str()?, rect(&leaf["rect"]["rect2"]).unwrap_or([24., 60., 800., 500.]))
            })
        })
        .collect();
    TabLayout {
        enabled: tree["tiling"].as_bool().unwrap_or(false),
        axis: if tree["tiling_axis"] == "v" { Axis::Vertical } else { Axis::Horizontal },
        gap: tree["tiling_gap"].as_f64().map(|gap| gap as f32),
        focused: saved["focused"].as_str().unwrap_or_default().to_owned(),
        windows,
        tiles: serde_json::from_value(tree["tiles"].clone()).ok(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkpoint::{summary_counts, validate};
    use serde_json::json;

    const CONVERSATION: &str = "22222222-2222-4222-8222-222222222222";

    fn window(key: &str, x: f32, stashed: bool) -> Value {
        json!({"pane":key,"shown":true,"stashed":stashed,"graph_floating":false,"rect":{"rect2":[x,60,300,200]}})
    }

    /// Two tiled agents with a stashed node, then a session without tiling.
    fn document() -> Value {
        let folder = |name: &str| std::env::temp_dir().join(name).to_string_lossy().into_owned();
        let edge = |from: &str, to: &str, port: &str| json!({"from":from,"from_port":port,"to":to,"to_port":"in","read":true,"send":false,"contains":"a filter"});
        let ports = json!({"inputs":[{"id":"in"}],"outputs":[{"id":"read","mode":"read","color":"#8ecaff","line_style":"solid"}]});
        let bend = json!({"routes":{"t1/read>t2/in":["r1"]},"reroutes":{"r1":{"position":{"vec2":[340.,900.]}}}});
        json!({"version":1,"name":"Before the upgrade","windows":[
            {"workspace":"$4","session_name":null,"automatic_name":"graffitty","active":7,"position":[0,0],"size":[1000,834],
             "tabs":[
                {"id":7,"title":"","focused":"t1","area":[100,34,1000,800],"graph_visual":bend,
                 "tree":{"windows":[window("t1",0.,false),window("t2",0.,false),window("t3",1400.,true)],
                    "tiling":true,"tiling_axis":"h","tiling_gap":0,"expanded":"t1",
                    "tiles":{"axis":"h","children":[{"pane":"t1","weight":0.25},{"pane":"t2","weight":0.75}]}}},
                {"id":8,"title":"Docs","focused":"c1","tree":{"windows":[window("c1",0.,false)]}}],
             "panes":[
                {"id":1,"cwd":folder("app"),"title":"","agent":{"kind":"claude","session_id":CONVERSATION,"env":{}}},
                {"id":2,"cwd":folder("lib"),"title":"Review","agent":{"kind":"codex","session_id":null,"env":{}}},
                {"id":3,"cwd":folder("lib"),"title":"","spawned_by":1,"node":{"command":["/opt/bin/pi","--session","/tmp/s.jsonl"]}}],
             "chromiums":[{"id":graffitty_protocol::pane_id::CHROMIUM_BASE + 1,"owner":null,"urls":["https://example.com/a?b"]}],
             "graph":{"nodes":[{"node":"t1","manifest":ports,"attention":null},{"node":"t2","manifest":null}],"edges":[edge("t1","t2","read"),edge("t1","t2","send"),edge("t2","c1","read")]}},
            {"workspace":"$9","session_name":"Work","active":3,"position":[0,0],"size":[900,700],
             "tabs":[{"id":3,"focused":"t4","tree":{"windows":[window("t4",10.,false),window("t5",20.,false),window("t6",30.,false)]}}],
             "panes":[{"id":4,"cwd":folder("work")},{"id":5,"cwd":folder("work"),"filetree":{"owner":4,"root":folder("tree")}},
                {"id":6,"cwd":folder("work"),"node":{"command":["/opt/bin/judge"]}}],
             "chromiums":[]}]})
    }

    #[test]
    fn the_fixture_is_a_checkpoint() {
        let mut document = document();
        document["windows"][0]["graph"] = json!({"nodes":[],"edges":[]});
        validate(&document).unwrap();
    }

    #[test]
    fn a_preview_names_places_and_marks_every_pane() {
        let preview = Preview::from_document(&document());
        assert_eq!(preview.name.as_deref(), Some("Before the upgrade"));
        let [first, second] = &preview.sessions[..] else { panic!("{preview:?}") };
        assert_eq!((first.id.as_str(), first.name.as_str(), first.active), ("$4", "graffitty", Some(7)));
        assert_eq!((second.id.as_str(), second.name.as_str()), ("$9", "Work"));

        let tab = &first.tabs[0];
        assert_eq!((tab.id, tab.title.as_str(), tab.area), (7, "app", [100., 34., 1000., 800.]), "an untitled tab shows its focused pane");
        // The split, not the rects from before tiling or the expanded pane.
        let shown: Vec<_> = tab.panes.iter().map(|p| (p.key.as_str(), p.title.as_str(), p.agent.as_deref(), p.rect)).collect();
        assert_eq!(shown, [
            ("t2", "Review", None, [350., 34., 750., 800.]),
            ("t3", "lib", Some("pi"), [1400., 60., 300., 200.]),
            ("t1", "app", Some("claude"), [100., 34., 250., 800.]),
        ], "the focused pane is on top; an unresolved conversation is not an agent");
        let borders: Vec<_> = tab.panes.iter().map(|p| p.borders).collect();
        assert_eq!(borders, [[true, false, false, false], [true; 4], [false, false, true, false]], "as the workspace draws tiles");
        assert_eq!(tab.panes[1].owner.as_deref(), Some("t1"));
        assert_eq!(tab.focused, "t1");
        let wires: Vec<_> = tab.wires.iter().map(Edge::key).collect();
        assert_eq!(wires, ["t1/read>t2/in", "t1/send>t2/in"], "every wire inside the tab");
        assert_eq!((&tab.visual.routes[&wires[0]][..], tab.visual.reroutes["r1"].position), (&["r1".to_owned()][..], [340., 900.]));
        let ports: Vec<_> = tab.nodes.iter().map(|n| (n.node.as_str(), n.ports(false).len(), n.ports(true).len())).collect();
        assert_eq!(ports, [("t1", 1, 1), ("t2", 0, 0)]);

        let page = &first.tabs[1].panes[0];
        assert_eq!((page.kind, page.title.as_str(), page.pages.len()), (PaneKind::Chromium, "example.com", 1));
        assert_eq!(first.tabs[1].area, [0., 34., 1000., 800.], "the area a restore uses");
        let kinds: Vec<_> = second.tabs[0].panes.iter().map(|p| (p.kind, p.title.as_str(), p.rect[0])).collect();
        assert_eq!(kinds, [(PaneKind::Filetree, "tree", 20.), (PaneKind::Node, "judge", 30.), (PaneKind::Terminal, "work", 10.)]);
    }

    #[test]
    fn preview_counts_are_the_listed_counts() {
        let document = document();
        let counts = Preview::from_document(&document).sessions.iter().map(Session::counts).fold((0, 0, 0, 0), |sum, c| {
            (sum.0 + c.sessions, sum.1 + c.tabs, sum.2 + c.panes, sum.3 + c.agents)
        });
        assert_eq!(counts, (2, 3, 7, 2));
        assert_eq!(counts, summary_counts(&document));
    }

    #[test]
    fn a_preview_never_carries_commands_filters_or_conversations() {
        let text = serde_json::to_string(&Preview::from_document(&document())).unwrap();
        for secret in [CONVERSATION, "s.jsonl", "/opt/bin", "a filter"] {
            assert!(!text.contains(secret), "{secret}");
        }
    }

    #[test]
    fn missing_and_repeated_session_ids_use_the_index() {
        let ids = |workspaces: Value| {
            let windows: Vec<_> = workspaces.as_array().unwrap().iter().map(|id| json!({"workspace":id})).collect();
            session_ids(&json!({"windows":windows}))
        };
        assert_eq!(ids(json!(["$1", "$2"])), ["$1", "$2"]);
        assert_eq!(ids(json!([null, "$2", ""])), ["#0", "$2", "#2"]);
        assert_eq!(ids(json!(["$1", "$2", "$1"])), ["#0", "$2", "#2"]);
        assert_eq!(ids(json!(["#1", null])), ["#0", "#1"], "a saved ID never takes another session's index");
        assert!(session_ids(&json!({})).is_empty());
    }

    #[test]
    fn a_selection_keeps_saved_order_and_refuses_bad_lists() {
        let chosen = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let mut both = document();
        assert_eq!(select_sessions(&mut both, &chosen(&["$9", "$4"])).unwrap(), [0, 1]);
        assert_eq!(both, document());
        let mut one = document();
        assert_eq!(select_sessions(&mut one, &chosen(&["$9"])).unwrap(), [1]);
        assert_eq!(one["windows"], json!([document()["windows"][1]]));
        validate(&one).unwrap();
        for (ids, error) in [
            (&[][..], SelectionError::Empty),
            (&["$9", "$9"][..], SelectionError::Duplicate("$9".into())),
            (&["$9", "$5"][..], SelectionError::Unknown("$5".into())),
        ] {
            let mut refused = document();
            assert_eq!(select_sessions(&mut refused, &chosen(ids)).unwrap_err(), error);
            assert_eq!(refused, document());
        }
    }

    #[test]
    fn titles_come_from_either_kind_of_path() {
        for (path, name) in [("/Users/Shared/gft/demo", "demo"), ("/srv/app/", "app"), ("/", "/"), (r"C:\work\demo", "demo"), (r"C:\", "C:")] {
            assert_eq!(folder_name(path), name, "{path}");
        }
        for (url, name) in [("https://example.com/a", "example.com"), ("http://127.0.0.1:8000", "127.0.0.1:8000"), ("about:blank", "about:blank")] {
            assert_eq!(page_name(url), name, "{url}");
        }
    }
}
