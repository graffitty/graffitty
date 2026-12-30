//! Rules that past bugs broke, checked over many generated inputs.
use graffitty_workspace_core::graph::{ActivityClock, Graph, NodeSettings};
use graffitty_workspace_core::state::{Authority, Edit, Snapshot};
use graffitty_workspace_core::tiling::Window;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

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

fn hook(graph: &mut Graph, id: u64, params: Value) {
    graph.dispatch(id, "agent.event", &params).unwrap();
}

/// Two agents, with every finished turn of the first sent to the second.
fn wired(provider: &str) -> Graph {
    let mut graph = Graph::default();
    for id in [1, 2] {
        graph.add(id, format!("Terminal {id}"));
    }
    hook(&mut graph, 1, json!({"provider":provider,"event":"SessionStart","pid":1,"session_id":"sender"}));
    hook(&mut graph, 2, json!({"provider":"claude","event":"SessionStart","pid":100,"session_id":"receiver"}));
    graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","turn_completed":true})).unwrap();
    graph
}

/// Every finished turn is delivered once: two turns may end with the same
/// words, a hook may repeat, and the panes may move to another session.
#[test]
fn each_finished_turn_is_delivered_once() {
    let mut random = Random(20261124);
    for round in 0..150 {
        let provider = random.pick(&["codex", "claude"]);
        let named = provider == "codex" && random.below(2) == 0;
        let mut graph = wired(provider);
        let mut finished: Vec<&str> = Vec::new();
        let mut log = Vec::new();
        for turn in 0..12 {
            let mut prompt = json!({"provider":provider,"event":"UserPromptSubmit","session_id":"sender","prompt":"Continue"});
            let mut stop = json!({"provider":provider,"event":"Stop","session_id":"sender","text":random.pick(&["Done.", "Yes."])});
            if named {
                prompt["turn_id"] = json!(format!("turn-{turn}"));
                stop["turn_id"] = prompt["turn_id"].clone();
            }
            hook(&mut graph, 1, prompt);
            // The user stopped this turn: nothing finished.
            let interrupted = random.below(5) == 0;
            if interrupted {
                stop["outcome"] = json!("interrupted");
            } else {
                finished.push(if stop["text"] == "Done." { "Done." } else { "Yes." });
            }
            for _ in 0..1 + random.below(3) {
                if random.below(4) == 0 {
                    let mut next = Graph::default();
                    graph.transfer_nodes_to(&HashSet::from([1, 2]), &mut next);
                    graph = next;
                    log.push("move".into());
                }
                hook(&mut graph, 1, stop.clone());
                log.push(format!("{turn}: {} {}", stop["text"], stop["outcome"]));
            }
            let queued: Vec<&str> = graph.queues.get("t2").into_iter().flatten().map(|e| e["text"].as_str().unwrap()).collect();
            assert_eq!(queued, finished, "round {round}: {provider}, turn IDs {named}, after {log:?}");
        }
    }
}

/// A queued message waits for the conversation it was sent to. Another
/// conversation in the same pane never gets it, and it is not lost while its
/// own conversation goes on, however Graffitty learns about either.
#[test]
fn a_queued_message_stays_with_its_conversation() {
    let mut random = Random(20261124);
    for round in 0..300 {
        let mut graph = wired("claude");
        let mut receiver = ("claude", 100, "receiver".to_owned());
        let mut waiting: Vec<String> = Vec::new();
        let mut log = Vec::new();
        for step in 0..20 {
            let before = receiver.clone();
            let action = random.below(8);
            match action {
                0..=2 => {
                    let text = format!("message {step}");
                    hook(&mut graph, 1, json!({"provider":"claude","event":"UserPromptSubmit"}));
                    hook(&mut graph, 1, json!({"provider":"claude","event":"Stop","text":text}));
                    waiting.push(text);
                }
                // The process scan misses the conversation, or the process.
                3 => { graph.observe_agent(2, &json!({"provider":receiver.0,"pid":receiver.1,"status":"idle"})); }
                4 => { graph.observe_agent(2, &json!({"provider":"shell","pid":null,"status":"offline"})); }
                _ => {
                    // The same conversation reports again, or another one starts.
                    match random.below(4) {
                        0 => receiver.1 += 1,
                        1 => receiver.2 = format!("session {step}"),
                        2 => receiver = (random.pick(&["claude", "codex"]), receiver.1 + 1, format!("session {step}")),
                        _ => {}
                    }
                    let (provider, pid, session) = &receiver;
                    if action == 5 {
                        graph.observe_agent(2, &json!({"provider":provider,"pid":pid,"session_id":session,"status":"idle"}));
                    } else {
                        let event = if action == 6 { "SessionStart" } else { "UserPromptSubmit" };
                        hook(&mut graph, 2, json!({"provider":provider,"event":event,"pid":pid,"session_id":session}));
                    }
                }
            }
            log.push(format!("{action} {receiver:?}"));
            if receiver != before {
                waiting.clear();
            }
            let queued: Vec<&str> = graph.queues.get("t2").into_iter().flatten().map(|e| e["text"].as_str().unwrap()).collect();
            assert_eq!(queued, waiting, "round {round}: after {log:?}");
        }
    }
}

/// Views compare activity revisions to find the newest state of a pane. So a
/// pane's revision grows with every change it shows, also when it moves to
/// another session or its ID is used again.
#[test]
fn newer_agent_activity_always_has_a_higher_revision() {
    let mut random = Random(20261124);
    for round in 0..150 {
        let clock = ActivityClock::default();
        let mut graphs = [(); 2].map(|()| Graph::with_activity_clock(NodeSettings::default(), clock.clone()));
        for id in 1..=3 {
            graphs[0].add(id, "Terminal".into());
        }
        let mut latest: HashMap<u64, (Value, u64)> = HashMap::new();
        let mut log = Vec::new();
        for step in 0..40 {
            let id = 1 + random.below(3) as u64;
            let at = usize::from(graphs[1].nodes.contains_key(&format!("t{id}")));
            let action = random.below(9);
            log.push((action, id));
            match action {
                0..=4 => {
                    let event = random.pick(&["SessionStart", "UserPromptSubmit", "Stop", "AwaitingInput", "SessionEnd"]);
                    hook(&mut graphs[at], id, json!({"provider":"claude","event":event,"pid":id,"text":format!("answer {step}")}));
                }
                5 => {
                    let state = random.pick(&["working", "blocked", "idle"]);
                    graphs[at].observe_program_status(id, Some(&json!({"app":"claude-code","state":state})));
                }
                6 => {
                    let event = graphs[at].nodes[&format!("t{id}")]["attention"]["event"].clone();
                    if event.is_string() {
                        graphs[at].dispatch(id, "agent.seen", &json!({"event":event})).unwrap();
                    }
                }
                7 => {
                    let [first, second] = &mut graphs;
                    let (from, to) = if at == 0 { (first, second) } else { (second, first) };
                    from.transfer_nodes_to(&HashSet::from([id]), to);
                }
                _ => {
                    graphs[at].remove(id);
                    graphs[random.below(2)].add(id, "Terminal".into());
                }
            }
            for id in 1..=3 {
                let key = format!("t{id}");
                let node = graphs.iter().find_map(|graph| graph.nodes.get(&key)).unwrap();
                let shown = json!([node["status"], node["provider"], node["attention"], node["program_status"]]);
                let revision = node["activity_revision"].as_u64().unwrap_or(0);
                if let Some((old, seen)) = latest.get(&id) {
                    assert!(revision > *seen || revision == *seen && shown == *old,
                        "round {round}: {key} changed from {old} at revision {seen} to {shown} at {revision} after {log:?}");
                }
                latest.insert(id, (shown, revision));
            }
        }
    }
}

/// Reordering tabs, by hand or through Undo and Redo, keeps each monitor
/// group in the order of its tabs, and moves no tab to another monitor.
#[test]
fn monitor_groups_follow_the_tab_order() {
    let mut random = Random(20261202);
    for round in 0..150 {
        let mut owner = Authority::default();
        let mut live: Vec<_> = (1..=4).map(|id| (id, Window::new(format!("t{id}"), [24., 60., 800., 500.]))).collect();
        // A second pane, so that a tab can give one away and stay open.
        live.extend((1..=4).map(|id| (id, Window::new(format!("t{}", id + 10), [90., 90., 400., 300.]))));
        owner.reconcile(&live).unwrap();
        owner.apply(owner.snapshot().revision, Edit::SubtabPositions {
            previous: vec![], positions: vec![[0, 0, 800, 600], [800, 0, 800, 600]],
        }).unwrap();
        let mut log = Vec::new();
        for _ in 0..14 {
            let before = owner.snapshot().clone();
            let revision = before.revision;
            let action = random.below(6);
            let edit = match action {
                0 | 1 => {
                    let mut tabs = before.order.clone();
                    random.shuffle(&mut tabs);
                    Edit::Reorder { tabs }
                }
                2 | 3 => Edit::Undo,
                4 => Edit::Redo,
                _ => {
                    // Move one pane to the empty monitor of a group.
                    let source = 1 + random.below(4) as u64;
                    let next = before.order.iter().max().unwrap() + 1;
                    let families = &before.subtabs.as_ref().unwrap().families;
                    let family = random.below(families.len());
                    if families[family].iter().flatten().count() == 1 && before.layout.tabs[&source].windows.len() == 2 {
                        let slot = usize::from(families[family][0].is_some());
                        owner.regroup(&BTreeSet::from([format!("t{}", source + 10)]), source, next, false, Some((family, slot)), None).unwrap();
                        log.push(format!("pane of {source} to {next}"));
                    }
                    continue;
                }
            };
            log.push(format!("{edit:?}"));
            if owner.apply(revision, edit).is_err() {
                assert!((2..=4).contains(&action), "round {round}: {log:?}");
                continue;
            }
            let after = owner.snapshot();
            let groups = |state: &Snapshot| {
                state.subtabs.as_ref().unwrap().families.iter().cloned().collect::<BTreeSet<_>>()
            };
            assert_eq!(groups(after), groups(&before), "round {round}: a tab changed monitor after {log:?}");
            if after.order != before.order {
                let first = |row: &Vec<Option<u64>>| after.order.iter().position(|tab| row.contains(&Some(*tab)));
                let families = &after.subtabs.as_ref().unwrap().families;
                assert!(families.is_sorted_by_key(first), "round {round}: {families:?} for tabs {:?} after {log:?}", after.order);
            }
        }
    }
}
