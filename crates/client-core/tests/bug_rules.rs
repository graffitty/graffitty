//! Rules that past bugs broke, checked over many generated inputs.
use graffitty_client_core::agent_attention::AgentAttention;
use graffitty_client_core::agents::{Agents, Input};
use graffitty_client_core::mirror::extra_rows;
use graffitty_client_core::tools::{Controller, viewport_decorations};
use graffitty_terminal_core::new_vt;
use graffitty_terminal_core::vt::selection::Selection;
use graffitty_terminal_core::vt::terminal::{Point, PointCoordinate, ScrollViewport};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// A small seeded generator, so a failing round can be run again.
struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

fn event_id(n: usize) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// The agent list puts the most urgent agents first and the newest change
/// first among equals, to the millisecond. An agent whose child is more urgent
/// stands where that child would. Each new alert makes one sound.
#[test]
fn agents_sort_by_urgency_then_newest_change() {
    let mut random = Random(20261129);
    for round in 0..400 {
        let mut agents = Agents::default();
        for turn in 0..3 {
            let mut input = Vec::new();
            // What each agent stands for: its urgency and the time it changed.
            let mut own = BTreeMap::new();
            let mut children = Vec::new();
            for id in 0..2 + random.below(6) {
                let status = random.pick(&["busy", "waiting", "idle", "error"]);
                let done = status == "idle" && random.below(2) == 0;
                // No two agents change in the same millisecond, but many do in one second.
                let millis = random.below(200) * 10 + id;
                let group = (id >= 2 && random.below(2) == 0).then(|| random.below(2));
                let mut item = json!({"id":id.to_string(), "key":format!("t{id}"), "title":"task", "provider":"pi",
                    "status":status, "program":null, "looking":false, "focused":false,
                    "status_history":[{"status":status, "at":format!("2030-01-01T00:00:{:02}.{:03}Z", millis / 1000, millis % 1000)}]});
                if done {
                    item["attention"] = json!({"event":event_id(round * 100 + turn * 10 + id), "kind":"completed", "seen":false});
                }
                if let Some(root) = group {
                    item["group"] = json!(root.to_string());
                    // A finished child leaves its parent where it was.
                    children.push((root.to_string(), (match status { "waiting" | "error" => 4, "busy" => 2, _ => 1 }, millis)));
                }
                own.insert(id.to_string(), (match status { "waiting" | "error" => 4, "busy" => 2, _ if done => 3, _ => 1 }, millis));
                input.push(item);
            }
            let mut wanted = own.clone();
            for (root, child) in children {
                if child.0 > own[&root].0 {
                    wanted.insert(root.clone(), child.max(wanted[&root]));
                }
            }
            random.shuffle(&mut input);
            let typed = |items: &[Value]| -> Vec<Input> { items.iter().map(|item| serde_json::from_value(item.clone()).unwrap()).collect() };
            let (rows, sounds) = agents.observe(typed(&input), 100);
            let order: Vec<_> = rows.iter().map(|row| (row.id.as_str(), wanted[&row.id])).collect();
            assert_eq!(rows.len(), input.len());
            assert!(order.is_sorted_by(|a, b| a.1 >= b.1), "round {round}: {order:?}");
            assert_eq!(sounds.iter().collect::<BTreeSet<_>>().len(), sounds.len(), "round {round}: {sounds:?} at once");
            random.shuffle(&mut input);
            let (again, sounds) = agents.observe(typed(&input), 101);
            assert_eq!(again.iter().map(|row| &row.id).collect::<Vec<_>>(), rows.iter().map(|row| &row.id).collect::<Vec<_>>(),
                "round {round}: the order depends on the order of the input");
            assert!(sounds.is_empty(), "round {round}: {sounds:?} repeated");
        }
    }
}

/// The server as a client sees it: one event at most per pane, and a clock
/// that grows with each change.
#[derive(Clone, Default)]
struct Server {
    clock: u64,
    panes: BTreeMap<u64, (Option<(String, bool)>, u64)>,
}
impl Server {
    fn set(&mut self, wire: u64, attention: Option<(String, bool)>) {
        self.clock += 1;
        self.panes.insert(wire, (attention, self.clock));
    }
    fn nodes(&self) -> Map<String, Value> {
        self.panes.iter().map(|(wire, (attention, revision))| (wire.to_string(), json!({
            "wire":wire, "status":"idle", "activity_revision":revision,
            "attention":attention.as_ref().map(|(event, seen)| json!({"event":event, "kind":"completed", "seen":seen})),
        }))).collect()
    }
}

/// A result you looked at stays read until the server knows it, through lost
/// connections, hidden panes and late updates. A result you never looked at
/// stays unread. Once the server answers, nothing is left to send.
#[test]
fn a_result_is_read_once_you_saw_it_and_only_then() {
    let mut random = Random(20261224);
    for round in 0..300 {
        let mut server = Server::default();
        for wire in 1..=3 {
            server.set(wire, None);
        }
        let mut client = AgentAttention::default();
        let mut read: BTreeSet<String> = BTreeSet::new();
        let mut events = 0;
        // A list of all agents that is still on its way.
        let mut late = server.clone();
        let mut log = Vec::new();
        for _ in 0..30 {
            let wire = 1 + random.below(3) as u64;
            let action = random.below(8);
            match action {
                // An agent finishes, or starts to work again.
                0 | 1 => {
                    events += 1;
                    server.set(wire, Some((event_id(events), false)));
                }
                2 => server.set(wire, None),
                // The client looks at some panes. The others may be missing.
                3..=5 => {
                    let mut nodes = server.nodes();
                    let live: HashSet<String> = nodes.keys().filter(|_| random.below(4) > 0).cloned().collect();
                    nodes.retain(|_, _| random.below(5) > 0);
                    let visible: HashSet<String> = live.iter().filter(|_| random.below(3) == 0).cloned().collect();
                    for key in &visible {
                        if let Some(node) = nodes.get(key) && node["attention"]["seen"] == false {
                            read.insert(node["attention"]["event"].as_str().unwrap().into());
                        }
                    }
                    log.push(format!("sees {visible:?} of {:?}", nodes.keys()));
                    client.observe(&Value::Object(nodes), &visible, &live);
                }
                6 => {
                    client.reconcile_inventory(late.clock, &Value::Object(late.nodes()));
                    late = server.clone();
                }
                // The server gets what the client has to send.
                _ => for sent in client.acknowledgements().as_array().unwrap() {
                    let event = sent["event"].as_str().unwrap();
                    assert!(read.contains(event), "round {round}: {event} was never looked at, after {log:?}");
                    let wire = sent["key"].as_str().unwrap().parse().unwrap();
                    if server.panes[&wire].0.as_ref().is_some_and(|(current, _)| current == event) {
                        server.set(wire, Some((event.into(), true)));
                    }
                },
            }
            log.push(format!("{action} {wire}: {:?}", server.panes));
            for (attention, _) in server.panes.values() {
                let Some((event, false)) = attention else { continue };
                let shown = client.projected_attention(&json!({"event":event, "kind":"completed", "seen":false}));
                assert_eq!(shown["seen"], json!(read.contains(event)), "round {round}: {event} after {log:?}");
            }
        }
        // The server answers everything: send what is left, then look once more.
        let live: HashSet<String> = server.nodes().keys().cloned().collect();
        for _ in 0..2 {
            client.observe(&Value::Object(server.nodes()), &HashSet::new(), &live);
            client.reconcile_inventory(server.clock, &Value::Object(server.nodes()));
            for sent in client.acknowledgements().as_array().unwrap() {
                server.set(sent["key"].as_str().unwrap().parse().unwrap(), Some((sent["event"].as_str().unwrap().into(), true)));
            }
        }
        assert!(!client.has_pending(), "round {round}: still waiting for {client:?} after {log:?}");
    }
}

/// Every selected row on screen is highlighted, including the rows that show
/// only in part while you scroll, and drawing them does not scroll the pane.
#[test]
fn every_selected_row_on_screen_is_highlighted() {
    let mut random = Random(20261219);
    let mut partial = 0;
    for round in 0..300 {
        let rows = 3 + random.below(8) as u16;
        let mut vt = new_vt(24, rows, 1024 * 1024).unwrap();
        for _ in 0..usize::from(rows) * 2 + random.below(20) {
            vt.vt_write(b"selected text\r\n");
        }
        let total = vt.total_rows().unwrap();
        let history = total - usize::from(rows);
        // Rows above the bottom, and the height of the text area, in quarters.
        let scroll = random.below(history * 4) as f32 / 4.;
        let height = f32::from(rows) + random.below(4) as f32 / 4.;
        vt.scroll_viewport(ScrollViewport::Bottom);
        vt.scroll_viewport(ScrollViewport::Delta(-(scroll.ceil() as isize)));
        let top = vt.scrollbar().unwrap().offset;
        // The last row is empty: the cursor waits there.
        let (first, last) = (random.below(total - 1), random.below(total - 1));
        let at = |y: usize| vt.grid_ref(Point::Screen(PointCoordinate { x: 3, y: y as u32 })).unwrap();
        let selection = Selection::new(at(first), at(last), false);
        vt.set_selection(Some(&selection)).unwrap();
        let extra = extra_rows(height, rows, scroll);
        partial += usize::from(extra == 2);
        let frame = usize::from(rows) + extra;
        let (spans, _) = viewport_decorations(&mut vt, &Controller::default(), rows, 24, frame).unwrap();
        let shown: Vec<usize> = spans.iter().map(|span| usize::from(span[0])).collect();
        let wanted: Vec<usize> = (0..frame).filter(|row| (first.min(last)..=first.max(last)).contains(&(top as usize + row))).collect();
        assert_eq!(shown, wanted, "round {round}: rows {first} to {last}, {rows} rows of {height} at {scroll}");
        assert_eq!(vt.scrollbar().unwrap().offset, top, "round {round}: the pane scrolled");
    }
    assert!(partial > 20, "only {partial} rounds showed two partial rows");
}
