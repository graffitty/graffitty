//! Policy regressions migrated from the removed Graffitty graph
//! executor.
use super::*;

#[path = "graph_lifecycle_tests.rs"]
mod lifecycle;

#[test]
fn delayed_outcomes_follow_the_same_receiver_inbox_as_already_queued_events() {
    for receiver in ["new_session", "discovered_replacement", "resume"] {
        for deliver_first in [true, false] {
            let mut graph = Graph::default();
            for id in 1..=3 {
                graph.add(id, format!("Terminal {id}"));
                let provider = if receiver == "resume" && id == 2 { "adapter" } else { "codex" };
                graph.dispatch(id, "agent.event", &json!({"event":"SessionStart","provider":provider,
                    "pid":id,"session_id":format!("s{id}"),"transport":"inbox"})).unwrap();
                if provider == "adapter" {
                    graph.dispatch(id, "agent.register", &json!({"inputs":[{"id":"in"}],"outputs":[]})).unwrap();
                }
            }
            for id in [2,3] {
                for output in ["turn_completed", "error"] {
                    graph.dispatch(1, "graph.connect", &json!({"from":"t1","from_port":output,"to":format!("t{id}")})).unwrap();
                }
            }
            let completed = graph.outcome_routes(1, false);
            let failed = graph.outcome_routes(1, true);
            assert_eq!((completed.len(), failed.len()), (2,2));
            let deliver = |g: &mut Graph| {
                g.discovered_completion(1, "Answer A", 245, "", &completed).unwrap();
                g.discovered_failure(1, &json!({"id":"B","error":{"message":"B failed"}}), "", &failed).unwrap();
            };
            if deliver_first { deliver(&mut graph); }
            let mut moved = Graph::default();
            graph.transfer_nodes_to(&HashSet::from([1,2,3]), &mut moved);
            if receiver == "discovered_replacement" {
                moved.observe_agent(2, &json!({"provider":"claude","pid":42,"status":"busy"}));
            } else {
                let provider = if receiver == "resume" { "adapter" } else { "codex" };
                moved.dispatch(2, "agent.event", &json!({"event":"SessionStart","provider":provider,
                    "pid":42,"session_id":"replacement","resume_inbox":receiver == "resume"})).unwrap();
            }
            if !deliver_first { deliver(&mut moved); }
            for id in [2,3] {
                let events = moved.dispatch(id, "graph.inbox", &json!({})).unwrap();
                let texts: Vec<_> = events["events"].as_array().unwrap().iter().map(|e| string(e,"text")).collect();
                let wanted = if id == 3 || receiver == "resume" { vec!["Answer A","B failed"] } else { vec![] };
                assert_eq!(texts, wanted, "{receiver} / {deliver_first} / {id}");
            }
        }
    }
}

#[test]
fn delayed_completion_uses_only_continuously_connected_wires() {
    let mut graph = Graph::default();
    for id in 1..=4 {
        graph.add(id, "Terminal".into());
        graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id})).unwrap();
    }
    let wire = |to| json!({"from":"t1","to":format!("t{to}"),"turn_completed":true});
    graph.dispatch(1, "graph.connect", &wire(2)).unwrap();
    graph.dispatch(1, "graph.connect", &wire(4)).unwrap();
    let routes = graph.outcome_routes(1, false);
    graph.dispatch(1, "graph.disconnect", &wire(2)).unwrap();
    graph.dispatch(1, "graph.connect", &wire(2)).unwrap();
    graph.dispatch(1, "graph.connect", &wire(3)).unwrap();
    graph.discovered_completion(1, "Answer A", 100, "", &routes).unwrap();
    assert!(graph.queues.get("t2").is_none_or(Vec::is_empty));
    assert!(graph.queues.get("t3").is_none_or(Vec::is_empty));
    assert_eq!(graph.queues["t4"][0]["text"], "Answer A");
}

#[test]
fn provider_inbox_uses_real_ports_queue_runs_titles_and_completions() {
    let mut graph = Graph::default();
    for (id, provider) in [(1, "codex"), (2, "claude"), (3, "codex")] {
        graph.add(id, "Terminal".into());
        graph.dispatch(id, "agent.event", &json!({"provider":provider,"event":"SessionStart","transport":"inbox","pid":id,"session_id":format!("session-{id}"),"title":provider,"integrated":true})).unwrap();
    }
    graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
    graph.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t3","turn_completed":true})).unwrap();
    for prompt in ["First question", "Second question"] {
        graph.dispatch(1, "graph.send", &json!({"to":"t2","text":prompt})).unwrap();
        let event = graph.dispatch(2, "graph.inbox", &json!({})).unwrap()["events"][0].clone();
        assert_eq!(event["text"], prompt);
        graph.dispatch(2, "graph.ack", &json!({"event_id":event["event_id"],"status":"delivered"})).unwrap();
        let header = message_prompt(&event);
        assert!(header.starts_with("[Graffitty message from t1 (Codex); event "));
        graph.dispatch(2, "agent.event", &json!({"provider":"claude","event":"UserPromptSubmit","prompt":header,"title":"First question"})).unwrap();
        assert_eq!(graph.nodes["t2"]["status"], "busy");
        graph.observe_agent(2, &json!({"provider":"shell","status":"offline","pid":99}));
        assert_eq!(graph.nodes["t2"]["provider"], "claude");
        assert_eq!(graph.nodes["t2"]["status"], "busy");
        graph.dispatch(2, "agent.event", &json!({"provider":"claude","event":"Stop","session_id":"session-2","text":"Same reply"})).unwrap();
        let outputs = &graph.queues["t3"];
        assert_eq!(outputs.last().unwrap()["run_id"], event["run_id"]);
        assert_eq!(graph.nodes["t2"]["status"], "idle");
    }
    assert_eq!(graph.queues["t3"].len(), 2);
    let node = &graph.snapshot()["nodes"][1];
    assert_eq!(node["provider"], "claude");
    assert_eq!(node["manifest"]["name"], "First question");
    assert_eq!(node["manifest"]["outputs"].as_array().unwrap().len(), 5);
    assert!(node.get("heartbeat_at").is_none());
}

#[test]
fn heartbeat_recovers_timed_out_status_without_lifecycle_side_effects() {
    for (event, status) in [("Ready", "idle"), ("UserPromptSubmit", "busy"), ("AwaitingInput", "waiting")] {
        let mut graph = Graph::default();
        graph.add(1, "Agent".into());
        graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":"SessionStart","transport":"inbox","pid":1,"session_id":"session"})).unwrap();
        graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":event})).unwrap();
        for _ in 0..2 {
            let before = graph.notification_revision();
            graph.nodes.get_mut("t1").unwrap()["heartbeat_at"] = json!(now() - 16.0);
            graph.expire();
            assert_eq!(graph.nodes["t1"]["status"], "offline");
            assert_ne!(graph.notification_revision(), before);
            graph.expire(); // Repeated expiry must not overwrite the saved status.
            let offline = graph.notification_revision();
            graph.dispatch(1, "agent.heartbeat", &json!({})).unwrap();
            assert_eq!(graph.nodes["t1"]["status"], status);
            assert_ne!(graph.notification_revision(), offline);
            assert_eq!(graph.nodes["t1"]["session_id"], "session");
            assert!(graph.queues.values().all(Vec::is_empty));
            let recovered = graph.notification_revision();
            graph.dispatch(1, "agent.heartbeat", &json!({})).unwrap();
            assert_eq!(graph.notification_revision(), recovered);
        }
    }
}

#[test]
fn lifecycle_event_supersedes_heartbeat_timeout() {
    for (event, status) in [("SessionEnd", "offline"), ("Ready", "idle")] {
        let mut graph = Graph::default();
        graph.add(1, "Agent".into());
        graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":"SessionStart","transport":"inbox"})).unwrap();
        graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":"UserPromptSubmit"})).unwrap();
        graph.nodes.get_mut("t1").unwrap()["heartbeat_at"] = json!(now() - 16.0);
        graph.expire();
        graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":event})).unwrap();
        graph.dispatch(1, "agent.heartbeat", &json!({})).unwrap();
        assert_eq!(graph.nodes["t1"]["status"], status);
        assert!(graph.timed_out_status.is_empty());
    }
}

#[test]
fn heartbeat_timeout_recovery_moves_with_pane() {
    let mut graph = Graph::default();
    let mut target = Graph::default();
    graph.add(1, "Agent".into());
    graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":"SessionStart","transport":"inbox"})).unwrap();
    graph.nodes.get_mut("t1").unwrap()["heartbeat_at"] = json!(now() - 16.0);
    graph.expire();
    graph.transfer_nodes_to(&HashSet::from([1]), &mut target);
    target.dispatch(1, "agent.heartbeat", &json!({})).unwrap();
    assert_eq!(target.nodes["t1"]["status"], "idle");
    assert!(graph.timed_out_status.is_empty());
}

#[test]
fn inbox_registration_expires_and_native_session_resets_transport() {
    let mut graph = Graph::default(); graph.add(1, "Terminal".into());
    assert!(graph.dispatch(1,"agent.event",&json!({"provider":"codex","event":"SessionStart","transport":"typo"})).is_err());
    graph.dispatch(1,"agent.event",&json!({"provider":"codex","event":"SessionStart","transport":"inbox","pid":1})).unwrap();
    graph.nodes.get_mut("t1").unwrap()["heartbeat_at"] = json!(now() - 14.0);
    graph.expire(); assert_eq!(graph.nodes["t1"]["status"], "idle");
    graph.dispatch(1,"agent.heartbeat",&json!({})).unwrap();
    assert!(graph.nodes["t1"]["heartbeat_at"].as_f64().unwrap() > now() - 1.0);
    graph.nodes.get_mut("t1").unwrap()["heartbeat_at"] = json!(now() - 16.0);
    graph.expire(); assert_eq!(graph.nodes["t1"]["status"], "offline");
    assert!(graph.dispatch(1,"agent.event",&json!({"provider":"codex","event":"Stop","transport":"native"})).is_err());
    graph.dispatch(1,"agent.event",&json!({"provider":"codex","event":"SessionStart","pid":2})).unwrap();
    assert_eq!(graph.nodes["t1"]["transport"], "native");
    assert!(graph.nodes["t1"].get("heartbeat_at").is_none());
    graph.observe_agent(1,&json!({"provider":"codex","status":"busy","pid":2}));
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    graph.dispatch(1,"agent.event",&json!({"provider":"codex","event":"SessionStart","transport":"inbox","pid":3,"transcript_path":"/old/session"})).unwrap();
    graph.observe_agent(1,&json!({"provider":"claude","status":"idle","pid":4}));
    assert_eq!(graph.nodes["t1"]["provider"], "claude");
    assert!(graph.nodes["t1"].get("transport").is_none());
    assert!(graph.nodes["t1"].get("transcript_path").is_none());
}

#[test]
fn status_history_records_hook_transitions_with_offsets_and_survives_snapshots() {
    for provider in ["claude", "codex", "opencode", "pi", "antigravity"] {
        let mut graph = Graph::default();
        graph.add(1, "Agent".into());
        let before = chrono::Utc::now();
        for event in [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PermissionRequest",
            "PostToolUse",
            "AwaitingInput",
            "PostToolUse",
            "Stop",
            "Stop",
            "SessionEnd",
        ] {
            graph
                .dispatch(
                    1,
                    "agent.event",
                    &if provider == "antigravity" && event == "SessionStart" {
                        json!({"provider":provider,"event":event,"session_id":"test","transport":"inbox"})
                    } else {
                        json!({"provider":provider,"event":event,"session_id":"test"})
                    },
                )
                .unwrap();
        }
        let snapshot = graph.snapshot();
        let history = snapshot["nodes"][0]["status_history"].as_array().unwrap();
        assert_eq!(
            history
                .iter()
                .map(|entry| entry["status"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["idle", "busy", "waiting", "busy", "waiting", "busy", "idle", "offline"]
        );
        for entry in history {
            assert_eq!(entry["provider"], provider);
            let at = entry["at"].as_str().unwrap();
            assert!(at.ends_with("+00:00"));
            let at = chrono::DateTime::parse_from_rfc3339(at).unwrap();
            assert!(at.timestamp_millis() >= before.timestamp_millis());
            assert!(at <= chrono::Utc::now());
        }
        assert_eq!(
            graph.snapshot()["nodes"][0]["status_history"],
            snapshot["nodes"][0]["status_history"]
        );
    }
}

#[test]
fn status_history_discovery_respects_hooks_and_bounds_retention() {
    let mut graph = Graph::default();
    graph.add(1, "Agent".into());
    graph
        .dispatch(
            1,
            "agent.event",
            &json!({"provider":"claude","event":"SessionStart","pid":1,"integrated":true}),
        )
        .unwrap();
    graph
        .dispatch(
            1,
            "agent.event",
            &json!({"provider":"claude","event":"UserPromptSubmit"}),
        )
        .unwrap();
    graph.observe_agent(1, &json!({"provider":"claude","pid":1,"status":"idle"}));
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    assert_eq!(
        graph.nodes["t1"]["status_history"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    graph.observe_agent(1, &json!({"status":"offline"}));
    graph.observe_agent(1, &json!({"status":"offline"}));
    assert_eq!(
        graph.nodes["t1"]["status_history"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    // A replacement process can report its own state, even at the same pane.
    for index in 0..STATUS_HISTORY_LIMIT + 5 {
        graph.observe_agent(
            1,
            &json!({"provider":"codex","pid":2,"status":if index % 2 == 0 {"busy"} else {"idle"}}),
        );
    }
    let history = graph.nodes["t1"]["status_history"]
        .as_array()
        .unwrap();
    assert_eq!(history.len(), STATUS_HISTORY_LIMIT);
    assert!(history.iter().all(|entry| entry["provider"] == "codex"));
    assert_eq!(
        history.last().unwrap()["status"],
        graph.nodes["t1"]["status"]
    );
    graph.remove(1);
    graph.add(1, "New pane".into());
    assert!(graph.nodes["t1"].get("status_history").is_none());
}

#[test]
fn discovered_provider_timestamp_survives_a_fresh_server_and_cannot_override_hooks() {
    let mut graph = Graph::default();
    graph.add(1, "Task".into());
    let state = json!({"provider":"codex", "pid":10, "status":"idle", "status_at":"2026-11-22T19:00:00+09:00"});
    graph.observe_agent(1, &state);
    assert_eq!(graph.nodes["t1"]["status_history"][0]["at"], "2026-11-22T19:00:00.000+09:00");
    graph.observe_agent(1, &state);
    assert_eq!(graph.nodes["t1"]["status_history"].as_array().unwrap().len(), 1);
    graph.dispatch(1, "agent.event", &json!({"provider":"codex", "event":"PreToolUse", "integrated":true, "pid":10})).unwrap();
    let hooked = graph.nodes["t1"]["status_history"].clone();
    graph.observe_agent(1, &state);
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    assert_eq!(graph.nodes["t1"]["status_history"], hooked, "Old transcript state cannot change hook status or its clock");
}

fn graph() -> Graph {
    let mut g = Graph::default();
    for id in 1..=3 {
        g.add(id, format!("Node {id}"));
        g.dispatch(
            id,
            "agent.event",
            &json!({"provider":"adapter","event":"SessionStart","pid":id}),
        )
        .unwrap();
        g.dispatch(
            id,
            "agent.register",
            &json!({"inputs":[{"id":"in"}],"outputs":[{"id":"out"}]}),
        )
        .unwrap();
    }
    for id in 2..=3 {
        g.dispatch(1,"graph.connect",&json!({"from":"t1","to":format!("t{id}"),"from_port":"out","to_port":"in"})).unwrap();
    }
    g
}
#[test]
fn delete_all_rejects_equal_count_replacement_in_pending_and_trimmed_history() {
    let mut g = graph();
    g.journal = crate::graph_journal::Journal::with_limits(1, 5);
    let edge = "t1/out>t2/in";
    let mut request = g.edges[edge].clone();
    let send = |g: &mut Graph| {
        g.dispatch(1, "graph.send", &json!({"to":"t2","text":"test"})).unwrap()["event_id"].clone()
    };
    let a = send(&mut g);
    let b = send(&mut g);
    request["pending"] = json!(true);
    request["all_count"] = json!(2);
    let snapshot = g.dispatch(1, "graph.queue", &json!({"edge":edge})).unwrap();
    request["all_token"] = snapshot["by_edge"][edge]["delete_scope"]["pending_token"].clone();
    assert!(request["all_token"].is_string());
    let mut mixed = request.clone();
    mixed["event_ids"] = json!([a]);
    assert!(g.dispatch(1, "graph.queue.delete", &mixed).is_err());
    let mut empty = request.clone();
    empty["all_token"] = json!("");
    assert!(g.dispatch(1, "graph.queue.delete", &empty).is_err());
    g.dispatch(2, "graph.ack", &json!({"event_id":a})).unwrap();
    let c = send(&mut g);
    let before = g.snapshot();
    assert!(g.dispatch(1, "graph.queue.delete", &request).is_err());
    assert_eq!(g.snapshot(), before);
    assert_eq!(g.queues["t2"].len(), 2);

    request["pending"] = json!(false);
    request["all_count"] = json!(1);
    request["all_token"] = before["journal"]["by_edge"][edge]["delete_scope"]["history_token"].clone();
    g.dispatch(2, "graph.ack", &json!({"event_id":b})).unwrap();
    assert!(!g.journal.contains(a.as_str().unwrap()));
    assert!(g.dispatch(1, "graph.queue.delete", &request).is_err());
    assert!(g.journal.contains(b.as_str().unwrap()));
    request["all_token"] = g.journal_snapshot()["by_edge"][edge]["delete_scope"]["history_token"].clone();
    send(&mut g);
    g.dispatch(1, "graph.send", &json!({"to":"t3","text":"other wire"})).unwrap();
    g.dispatch(1, "graph.queue.delete", &request).unwrap();
    assert!(!g.journal.contains(b.as_str().unwrap()));
    assert!(g.journal.contains(c.as_str().unwrap()));
}

#[test]
fn inspector_deletion_scopes_ids_and_all_to_the_source_wire_and_generation() {
    let mut g = graph();
    let mut request = g.edges["t1/out>t2/in"].clone();
    for id in [2, 3] {
        g.dispatch(1, "graph.send", &json!({"to":format!("t{id}"),"text":"one","run_id":"run"})).unwrap();
    }
    let other = g.queues["t3"][0]["event_id"].clone();
    request["pending"] = json!(true);
    request["event_ids"] = json!([other]);
    g.dispatch(1, "graph.queue.delete", &request).unwrap();
    assert_eq!(g.queues["t3"].len(), 1);
    request.as_object_mut().unwrap().remove("event_ids");
    request["all_count"] = json!(1);
    assert!(g.dispatch(1, "graph.queue.delete", &request).is_err(), "count alone is unsafe");
    request["all_token"] = g.journal_snapshot()["by_edge"]["t1/out>t2/in"]["delete_scope"]["pending_token"].clone();
    request["all_count"] = json!(2);
    assert!(g.dispatch(1, "graph.queue.delete", &request).is_err());
    request["all_count"] = json!(1);
    assert!(g.dispatch(3, "graph.queue.delete", &request).is_err());
    g.dispatch(1, "graph.queue.delete", &request).unwrap();
    assert!(g.queues["t2"].is_empty());
    assert_eq!(g.queues["t3"].len(), 1);
    assert_eq!(g.runs["run"], 2);
    request["pending"] = json!(false);
    request["all_token"] = g.journal_snapshot()["by_edge"]["t1/out>t2/in"]["delete_scope"]["history_token"].clone();
    g.dispatch(1, "graph.queue.delete", &request).unwrap();
    assert_eq!(g.journal.snapshot("t1/out>t2/in", &g.edges)["events"], json!([]));
    g.dispatch(1, "graph.disconnect", &request).unwrap();
    g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","from_port":"out","to_port":"in"})).unwrap();
    assert!(g.dispatch(1, "graph.queue.delete", &request).is_err());
}

fn send(g: &mut Graph, run: &str) -> Result<Value> {
    g.dispatch(
        1,
        "graph.send",
        &json!({"to":"t2","text":"private","run_id":run}),
    )
}

#[test]
fn a_custom_node_works_while_it_holds_events_it_read() {
    let mut g = graph();
    let first = send(&mut g, "a").unwrap()["event_id"].clone();
    let second = send(&mut g, "b").unwrap()["event_id"].clone();
    // Queued but not yet read: the node has not started on it.
    assert_eq!(g.nodes["t2"]["status"], "idle");
    g.dispatch(2, "graph.inbox", &json!({})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "busy");
    // One handler finishing must not hide the other one still running.
    g.dispatch(2, "graph.ack", &json!({"event_id":first})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "busy");
    // Acknowledged without output (a sink, such as a Slack sender) is done too.
    g.dispatch(2, "graph.ack", &json!({"event_id":second})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "idle");
    let history: Vec<_> = g.nodes["t2"]["status_history"].as_array().unwrap().iter().map(|e| e["status"].clone()).collect();
    assert_eq!(history, [json!("idle"), json!("busy"), json!("idle")]);
}

#[test]
fn a_failed_event_marks_the_custom_node_failed_even_after_it_stops() {
    let mut g = graph();
    let event = send(&mut g, "a").unwrap()["event_id"].clone();
    g.dispatch(2, "graph.inbox", &json!({})).unwrap();
    g.dispatch(2, "graph.progress", &json!({"event_id":event,"status":"failed","message":"handler failed"})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "error");
    g.dispatch(2, "agent.event", &json!({"event":"SessionEnd"})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "error");
    // A restarted node that reads the event again and acknowledges it recovers.
    g.dispatch(2, "agent.event", &json!({"provider":"adapter","event":"SessionStart","pid":22,"resume_inbox":true})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "error");
    g.dispatch(2, "graph.ack", &json!({"event_id":event})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "idle");
}

#[test]
fn a_stopped_custom_node_stays_offline_with_events_waiting() {
    let mut g = graph();
    send(&mut g, "a").unwrap();
    g.dispatch(2, "graph.inbox", &json!({})).unwrap();
    g.dispatch(2, "agent.event", &json!({"event":"SessionEnd"})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "offline");
    // A new process has read nothing from the resumed inbox yet.
    g.dispatch(2, "agent.event", &json!({"provider":"adapter","event":"SessionStart","pid":22,"resume_inbox":true})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "idle");
    g.dispatch(2, "graph.inbox", &json!({})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "busy");
}

#[test]
fn providerless_nodes_register_resume_and_forward_without_inventing_sessions() {
    let mut g = graph();
    // Older adapter registrations normalize to the same providerless kind.
    assert_eq!(g.nodes["t1"]["kind"], "custom");
    assert!(g.nodes["t1"].get("provider").is_none());
    g.dispatch(1, "agent.event", &json!({"kind":"custom","event":"SessionStart","pid":20})).unwrap();
    g.dispatch(1, "agent.register", &json!({"name":"Manual Prompt","inputs":[],"outputs":[{"id":"out"}]})).unwrap();
    g.observe_agent(1, &json!({"provider":"shell","status":"offline"}));
    assert_eq!(g.nodes["t1"]["status"], "idle");
    g.dispatch(1, "graph.emit", &json!({"output":"out","text":"hello","payload":null})).unwrap();
    let event = g.queues["t2"][0].clone();
    assert_eq!(event["sessions"], json!([]));
    g.dispatch(2, "agent.event", &json!({"kind":"custom","event":"SessionStart","pid":99,"resume_inbox":true})).unwrap();
    assert_eq!(g.queues["t2"][0], event);
    g.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t3","from_port":"out","to_port":"in"})).unwrap();
    g.dispatch(2, "graph.forward", &json!({"event_id":event["event_id"],"output":"out","content":{"text":"HELLO"}})).unwrap();
    let forwarded = g.queues["t3"].last().unwrap();
    assert_eq!(forwarded["sessions"], json!([]));
    assert_eq!(forwarded["origin"]["source"], "t1");
    assert_eq!(forwarded["run_id"], event["run_id"]);
    g.dispatch(2, "agent.event", &json!({"event":"SessionEnd"})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "offline");
}

#[test]
fn generic_node_cannot_inherit_the_previous_agents_conversation() {
    let mut g = graph();
    g.dispatch(1, "agent.event", &json!({"provider":"claude","event":"SessionStart","session_id":"old-conversation","transcript_path":"/old/session.jsonl"})).unwrap();
    g.dispatch(1, "agent.event", &json!({"event":"SessionStart","pid":200})).unwrap();
    assert_eq!(g.nodes["t1"]["kind"], "custom");
    for field in ["provider", "session_id", "transcript_path"] {
        assert!(g.nodes["t1"].get(field).is_none(), "stale {field}");
    }
    g.dispatch(1, "agent.register", &json!({"inputs":[],"outputs":[{"id":"out"}]})).unwrap();
    g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","from_port":"out","to_port":"in"})).unwrap();
    g.dispatch(1, "graph.emit", &json!({"output":"out","text":"new prompt","payload":null})).unwrap();
    assert_eq!(g.queues["t2"][0]["sessions"], json!([]));
}

#[test]
fn provider_is_optional_metadata_but_node_kind_controls_custom_ports() {
    let mut g = graph();
    g.dispatch(1, "agent.event", &json!({"kind":"custom","provider":"my-integration","event":"SessionStart"})).unwrap();
    g.dispatch(1, "agent.register", &json!({"inputs":[],"outputs":[]})).unwrap();
    assert_eq!(g.nodes["t1"]["provider"], "my-integration");
    g.dispatch(1, "agent.event", &json!({"event":"SessionEnd"})).unwrap();
    assert_eq!(g.nodes["t1"]["provider"], "my-integration");
    for params in [json!({"kind":"agent"}), json!({"kind":"invalid"}), json!({"provider":42})] {
        let mut start = params;
        start["event"] = json!("SessionStart");
        assert!(g.dispatch(1, "agent.event", &start).is_err());
    }
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"SessionStart"})).unwrap();
    assert!(g.dispatch(1, "agent.register", &json!({"inputs":[],"outputs":[]})).is_err());
}

#[test]
fn run_defaults_are_captured_and_limits_are_enforced_by_the_owner() {
    let mut g = graph();
    send(&mut g, "existing").unwrap();
    let result = g
        .dispatch(1, "graph.run.default", &json!({"limit":2}))
        .unwrap();
    assert_eq!(result["limits"]["pending_per_node"], 10_000);
    assert_eq!(result["limits"]["run_messages"], 2);
    assert_eq!(g.run_limit("existing"), 10_000);
    send(&mut g, "new").unwrap();
    g.dispatch(1, "graph.run.default", &json!({"limit":3}))
        .unwrap();
    send(&mut g, "new").unwrap();
    assert_eq!(
        send(&mut g, "new").unwrap_err(),
        "Graph run message limit reached"
    );
    assert_eq!(g.run_limit("new"), 2);
    g.dispatch(1, "graph.run.limit", &json!({"run_id":"new","limit":4}))
        .unwrap();
    send(&mut g, "new").unwrap();
    g.dispatch(1, "graph.run.limit", &json!({"run_id":"new","limit":1}))
        .unwrap();
    assert!(send(&mut g, "new").is_err());
    assert_eq!(g.runs["new"], 3);
    for invalid in [
        json!(0),
        json!(-1),
        json!(true),
        json!(1.5),
        json!("3"),
        json!(u64::MAX),
    ] {
        assert!(
            g.dispatch(1, "graph.run.default", &json!({"limit":invalid}))
                .is_err()
        );
    }
    for method in ["graph.run.limit", "graph.run.reset"] {
        assert!(
            g.dispatch(1, method, &json!({"run_id":"missing","limit":3}))
                .is_err()
        );
    }
    assert!(
        g.dispatch(99, "graph.run.default", &json!({"limit":1}))
            .is_err()
    );
}

#[test]
fn run_reset_preserves_queues_history_and_other_runs() {
    let mut g = graph();
    let event = send(&mut g, "reset").unwrap();
    g.dispatch(
        2,
        "graph.ack",
        &json!({"event_id":event["event_id"],"status":"delivered"}),
    )
    .unwrap();
    send(&mut g, "reset").unwrap();
    send(&mut g, "other").unwrap();
    g.dispatch(1, "graph.run.limit", &json!({"run_id":"reset","limit":2}))
        .unwrap();
    let before = g.snapshot();
    let result = g
        .dispatch(1, "graph.run.reset", &json!({"run_id":"reset"}))
        .unwrap();
    assert_eq!(result["runs"]["reset"]["count"], 0);
    assert_eq!(result["runs"]["reset"]["limit"], 2);
    let after = g.snapshot();
    for field in ["queues", "journal", "receipts", "edges", "limits"] {
        assert_eq!(before[field], after[field]);
    }
    assert_eq!(g.runs["other"], 1);
    send(&mut g, "reset").unwrap();
}

#[test]
fn fanout_checks_custom_and_default_budgets_before_accepting_any_recipient() {
    let mut g = graph();
    g.dispatch(1, "graph.run.default", &json!({"limit":1}))
        .unwrap();
    let params = json!({"output":"out","payload":"fanout","run_id":"new"});
    let before = g.snapshot();
    assert!(g.dispatch(1, "graph.emit", &params).is_err());
    assert_eq!(g.snapshot(), before);
    g.dispatch(1, "graph.run.default", &json!({"limit":2}))
        .unwrap();
    g.dispatch(1, "graph.emit", &params).unwrap();
    g.dispatch(1, "graph.run.limit", &json!({"run_id":"new","limit":3}))
        .unwrap();
    let before = g.snapshot();
    assert!(g.dispatch(1, "graph.emit", &params).is_err());
    assert_eq!(g.snapshot(), before);
    g.dispatch(1, "graph.run.limit", &json!({"run_id":"new","limit":4}))
        .unwrap();
    g.dispatch(1, "graph.emit", &params).unwrap();
    assert_eq!(g.runs["new"], 4);
}

#[test]
fn retained_run_limits_are_evicted_with_their_counts() {
    let mut g = graph();
    for i in 0..4096 {
        g.runs.insert(i.to_string(), 1);
        g.run_limits.insert(i.to_string(), 17);
    }
    send(&mut g, "new").unwrap();
    assert_eq!(g.runs.len(), 4096);
    assert_eq!(g.run_limits.len(), 4096);
    assert!(g.run_limits.keys().all(|id| g.runs.contains_key(id)));
}

#[test]
fn progress_is_receiver_scoped_and_acknowledgment_is_final() {
    let mut g = graph();
    let sent = send(&mut g, "run").unwrap();
    let params = json!({"event_id":sent["event_id"],"message":"Waiting for review","details":{"custom":[1,2]}});
    assert!(g.dispatch(3, "graph.progress", &params).is_err());
    g.dispatch(2, "graph.progress", &params).unwrap();
    g.dispatch(2, "graph.progress", &params).unwrap();
    assert_eq!(g.queues["t2"].len(), 1);
    assert_eq!(
        g.queues["t2"][0]["progress"]["details"],
        params["details"]
    );
    assert_eq!(g.receipts.len(), 1);
    g.dispatch(
        2,
        "graph.ack",
        &json!({"event_id":sent["event_id"],"status":"delivered"}),
    )
    .unwrap();
    assert!(g.queues["t2"].is_empty());
    assert!(g.dispatch(2, "graph.progress", &params).is_err());
    let journal = g.dispatch(1, "graph.queue", &json!({})).unwrap();
    assert_eq!(
        journal["events"][0]["transitions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(journal["events"][0]["status"], "sent to receiver");
    assert!(!journal.to_string().contains("private"));
}

#[test]
fn receiver_restart_records_cancellation_unless_adapter_explicitly_resumes() {
    for resume in [false, true] {
        let mut g = graph();
        send(&mut g, "run").unwrap();
        g.dispatch(
            2,
            "agent.event",
            &json!({"provider":"adapter","event":"SessionStart","pid":100,"resume_inbox":resume}),
        )
        .unwrap();
        let pending = g.queues.get("t2").map_or(0, Vec::len);
        assert_eq!(pending, usize::from(resume));
        assert_eq!(g.journal_snapshot()["pending"], pending);
    }
}

#[test]
fn manifest_changes_and_disconnects_preserve_only_valid_port_deliveries() {
    let mut g = graph();
    let manifest = json!({"inputs":[{"id":"a"},{"id":"b"}],"outputs":[]});
    g.dispatch(2, "agent.register", &manifest).unwrap();
    for input in ["a", "b"] {
        g.dispatch(
            1,
            "graph.connect",
            &json!({"from":"t1","to":"t2","from_port":"out","to_port":input}),
        )
        .unwrap();
    }
    g.dispatch(
        1,
        "graph.emit",
        &json!({"output":"out","payload":{"nested":[1,2]},"run_id":"run"}),
    )
    .unwrap();
    assert_eq!(g.queues["t2"].len(), 2);
    let mut cosmetic = manifest.clone();
    cosmetic["name"] = json!("Renamed");
    g.dispatch(2, "agent.register", &cosmetic).unwrap();
    assert_eq!(g.queues["t2"].len(), 2);
    g.dispatch(
        1,
        "graph.disconnect",
        &json!({"from":"t1","to":"t2","from_port":"out","to_port":"a"}),
    )
    .unwrap();
    assert_eq!(g.queues["t2"].len(), 1);
    assert_eq!(g.queues["t2"][0]["target_port"], "b");
    for bad in [
        json!({"inputs":[],"outputs":[{"id":"same"},{"id":"same"}]}),
        json!({"inputs":[],"outputs":[{"id":"bad/id"}]}),
    ] {
        assert!(g.dispatch(2, "agent.register", &bad).is_err());
        assert_eq!(g.nodes["t2"]["manifest"]["name"], "Renamed");
    }
}

#[test]
fn forwarding_preserves_rich_content_and_original_sender() {
    let mut g = graph();
    g.dispatch(
        2,
        "graph.connect",
        &json!({"from":"t2","to":"t3","from_port":"out","to_port":"in"}),
    )
    .unwrap();
    let sent = g.dispatch(1,"graph.emit",&json!({"output":"out","payload":{"private":true},"content":[{"type":"image","path":"/result.png"}],"renderings":{"slack":{"blocks":[]}}})).unwrap();
    let id = sent["events"][0]["event_id"].clone();
    let input = g.queues["t2"][0].clone();
    g.dispatch(
        2,
        "graph.forward",
        &json!({"event_id":id,"output":"out","content":{"text":"Approved"}}),
    )
    .unwrap();
    let output = g.queues["t3"].last().unwrap();
    for field in ["content", "renderings", "payload", "run_id"] {
        assert_eq!(input[field], output[field]);
    }
    assert_eq!(output["text"], "Approved");
    assert_eq!(output["origin"]["source"], "t1");
    assert!(
        g.dispatch(
            2,
            "graph.forward",
            &json!({"event_id":id,"output":"out","content":{"sessions":[]}})
        )
        .is_err()
    );
}

#[test]
fn journal_retention_never_discards_pending_work_or_exposes_payloads() {
    let mut g = graph();
    let live = send(&mut g, "live").unwrap();
    for _ in 0..205 {
        let sent = send(&mut g, "history").unwrap();
        g.dispatch(
            2,
            "graph.ack",
            &json!({"event_id":sent["event_id"],"status":"delivered"}),
        )
        .unwrap();
    }
    let snapshot = g.journal_snapshot();
    assert_eq!(snapshot["pending"], 1);
    assert_eq!(snapshot["events"].as_array().unwrap().len(), 201);
    assert!(
        snapshot["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["event_id"] == live["event_id"])
    );
    assert!(!snapshot.to_string().contains("private"));
    for i in 0..25 {
        g.dispatch(
            2,
            "graph.progress",
            &json!({"event_id":live["event_id"],"status":"pending","message":format!("Step {i}")}),
        )
        .unwrap();
    }
    let snapshot = g.journal.snapshot("t1/out>t2/in", &g.edges);
    let row = snapshot["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["event_id"] == live["event_id"])
        .unwrap();
    assert_eq!(row["transitions"].as_array().unwrap().len(), 20);
    assert_eq!(
        g.journal.snapshot("t1/out>t3/in", &g.edges)["events"],
        json!([])
    );
}

#[test]
fn native_prompt_start_is_receiver_scoped_and_wins_a_late_queue_ack() {
    let mut g = graph();
    let sent = send(&mut g, "run").unwrap();
    let prompt = format!(
        "[Graffitty message from t1; event {}; run run]\nhello",
        sent["event_id"].as_str().unwrap()
    );
    g.dispatch(
        3,
        "agent.event",
        &json!({"provider":"adapter","event":"UserPromptSubmit","prompt":prompt}),
    )
    .unwrap();
    assert_eq!(
        g.journal_snapshot()["events"][0]["status"],
        "queued in Graffitty"
    );
    g.dispatch(
        2,
        "agent.event",
        &json!({"provider":"adapter","event":"UserPromptSubmit","prompt":prompt}),
    )
    .unwrap();
    g.dispatch(
        2,
        "graph.ack",
        &json!({"event_id":sent["event_id"],"status":"queued in Codex"}),
    )
    .unwrap();
    assert_eq!(
        g.journal_snapshot()["events"][0]["status"],
        "received in conversation"
    );
    assert_eq!(g.journal_snapshot()["pending"], 0);
    assert!(!g.native_pending(sent["event_id"].as_str().unwrap()));
}

#[test]
fn confirmed_receipt_survives_late_failure_or_disconnect() {
    for disconnect in [false, true] {
        let mut g = graph();
        let sent = send(&mut g, "run").unwrap();
        let prompt = g.delivery_prompt(&g.queues["t2"][0]);
        g.dispatch(2, "agent.event", &json!({"provider":"adapter","event":"UserPromptSubmit","prompt":prompt})).unwrap();
        if disconnect {
            let wire = json!({"from":"t1","to":"t2","from_port":"out","to_port":"in"});
            g.dispatch(1, "graph.disconnect", &wire).unwrap();
            g.dispatch(1, "graph.connect", &wire).unwrap();
        } else {
            g.dispatch(2, "graph.ack", &json!({"event_id":sent["event_id"],"status":"failed: response lost"})).unwrap();
        }
        assert!(g.queues.get("t2").is_none_or(Vec::is_empty));
        let journal = g.journal_snapshot();
        assert_eq!(journal["events"][0]["status"], "received in conversation");
        assert_eq!(journal["pending"], 0);
    }
}

#[test]
fn queue_acceptance_remains_pending_until_the_receiver_starts() {
    let mut g = graph();
    let sent = send(&mut g, "run").unwrap();
    let revision = g.queues["t2"][0]["edge_revision"].as_u64().unwrap();
    g.dispatch(
        2,
        "graph.ack",
        &json!({"event_id":sent["event_id"],"status":"queued in Codex"}),
    )
    .unwrap();
    assert!(g.native_pending(sent["event_id"].as_str().unwrap()));
    assert!(g.queues["t2"].is_empty());
    assert_eq!(g.journal_snapshot()["pending"], 1);
    let row = g.journal_snapshot()["events"][0].clone();
    assert_eq!(row["edge_revision"],revision);
    assert_eq!(g.receipts.last().unwrap()["edge_revision"],revision);
    g.record_delivery(&row, "left Codex queue", false);
    assert_eq!(g.receipts.last().unwrap()["edge_revision"],revision);
    assert!(!g.native_pending(sent["event_id"].as_str().unwrap()));
    assert_eq!(g.journal_snapshot()["pending"], 0);
}

#[test]
fn automatic_session_references_follow_current_read_permission() {
    let mut g = graph();
    g.nodes.get_mut("t1").unwrap()["session_id"] = json!("source-session");
    let path = std::env::current_exe().unwrap();
    g.nodes.get_mut("t1").unwrap()["transcript_path"] = json!(path);
    g.dispatch(
        1,
        "agent.register",
        &json!({"inputs":[],"outputs":[{"id":"out"},{"id":"read","mode":"read"}]}),
    )
    .unwrap();
    let read_edge =
        json!({"from":"t1","from_port":"read","to":"t2","to_port":"in"});
    g.dispatch(1, "graph.connect", &read_edge).unwrap();
    g.dispatch(
        1,
        "graph.emit",
        &json!({"output":"out","payload":"private","run_id":"run"}),
    )
    .unwrap();
    assert_eq!(
        g.dispatch(2, "graph.inbox", &json!({})).unwrap()["events"][0]["sessions"][0]["path"],
        json!(path)
    );
    assert_eq!(g.queues["t2"][0]["sessions"][0]["checkpoint"]["byte_offset"], std::fs::metadata(&path).unwrap().len());
    g.dispatch(1, "graph.disconnect", &read_edge).unwrap();
    let event = g.dispatch(2, "graph.inbox", &json!({})).unwrap()["events"][0].clone();
    assert_eq!(event["sessions"][0]["id"], "source-session");
    assert!(event["sessions"][0].get("path").is_none());
    assert!(event["sessions"][0].get("checkpoint").is_none());
    g.dispatch(
        2,
        "graph.connect",
        &json!({"from":"t2","from_port":"out","to":"t3","to_port":"in"}),
    )
    .unwrap();
    g.dispatch(
        2,
        "graph.forward",
        &json!({"event_id":event["event_id"],"output":"out"}),
    )
    .unwrap();
    assert!(
        g.queues["t3"].last().unwrap()["sessions"][0]
            .get("path")
            .is_none()
    );
    assert_eq!(
        g.adjacent("t2")["incoming"][0]["from_title"],
        "Node 1"
    );
}

#[test]
fn a_rejected_completion_is_visible_in_delivery_history() {
    let mut g = graph();
    g.dispatch(
        1,
        "agent.register",
        &json!({"inputs":[],"outputs":[{"id":"out","mode":"turn_completed"}]}),
    )
    .unwrap();
    g.dispatch(
        1,
        "graph.connect",
        &json!({"from":"t1","from_port":"out","to":"t2","to_port":"in"}),
    )
    .unwrap();
    g.default_run_limit = 1;
    let params = json!({"run_id":"limited","text":"done"});
    g.enqueue_completion("t1", &params, "first".into(), None, None)
        .unwrap();
    assert_eq!(g.queues["t2"][0]["kind"], "turn.completed");
    assert!(
        g.enqueue_completion("t1", &params, "second".into(), None, None)
            .is_err()
    );
    assert_eq!(
        g.receipts.last().unwrap()["status"],
        "failed: Graph run message limit reached"
    );
    assert_eq!(
        g.journal_snapshot()["events"].as_array().unwrap().len(),
        2
    );
}

#[test]
fn configured_node_budgets_and_history_are_used() {
    let settings = NodeSettings { pending_per_node: 1, run_messages: 2, status_history: 2,
        receipts: 2, delivery_history: 1, delivery_transitions: 2, ..Default::default() };
    let mut graph = Graph::with_settings(settings);
    for id in [1, 2] {
        graph.add(id, format!("Agent {id}"));
        graph.dispatch(id, "agent.event", &json!({"provider":"claude","event":"SessionStart","pid":id})).unwrap();
    }
    graph.dispatch(1,"graph.connect",&json!({"from":"t1","to":"t2","send":true})).unwrap();
    graph.dispatch(1,"graph.send",&json!({"to":"t2","text":"one"})).unwrap();
    assert!(graph.dispatch(1,"graph.send",&json!({"to":"t2","text":"two"})).is_err());
    for event in ["UserPromptSubmit", "PermissionRequest", "SessionEnd"] {
        graph.dispatch(1,"agent.event",&json!({"provider":"claude","event":event})).unwrap();
    }
    assert_eq!(graph.nodes["t1"]["status_history"].as_array().unwrap().len(),2);
    let snapshot = graph.snapshot();
    assert_eq!(snapshot["limits"]["pending_per_node"],1);
    assert_eq!(snapshot["limits"]["run_messages"],2);
    for id in 0..4 {
        graph.record_delivery(&json!({"event_id":format!("custom-{id}"),"source":"t1","target":"t2","edge_revision":1}), "delivered", false);
    }
    assert_eq!(graph.receipts.len(),2);
}

#[test]
fn codex_turns_ending_with_the_same_reply_each_notify_their_turn_completed_wire() {
    let mut g = Graph::default();
    for id in [1, 2] { g.add(id, format!("t{id}")); }
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"SessionStart","session_id":"codex-session"})).unwrap();
    g.dispatch(2, "agent.event", &json!({"provider":"claude","event":"SessionStart","session_id":"receiver-session"})).unwrap();
    g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","turn_completed":true})).unwrap();
    let turn = |g: &mut Graph, id: &str| {
        g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"UserPromptSubmit","session_id":"codex-session","turn_id":id,"prompt":"next"})).unwrap();
        g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop","session_id":"codex-session","turn_id":id,"text":"Done."})).unwrap();
    };
    let journaled = |g: &Graph| g.journal_snapshot()["events"].as_array().unwrap().iter()
        .filter(|row| row["edge"] == "t1/turn_completed>t2/in").count();
    turn(&mut g, "turn-1");
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (1, 1));
    // A repeated hook for the same turn is still one completion.
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop","session_id":"codex-session","turn_id":"turn-1","text":"Done."})).unwrap();
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (1, 1));
    // The next turn ends with the same reply: its notification, journal row
    // and so its wire pulse are not dropped as a duplicate.
    turn(&mut g, "turn-2");
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (2, 2));
    let ids: HashSet<_> = g.queues["t2"].iter().map(|e| e["event_id"].as_str().unwrap().to_owned()).collect();
    assert_eq!(ids.len(), 2);
}

#[test]
fn codex_turns_without_a_turn_id_are_told_apart_only_by_a_prompt_hook() {
    let mut g = Graph::default();
    for id in [1, 2] { g.add(id, format!("t{id}")); }
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"SessionStart","session_id":"codex-session"})).unwrap();
    g.dispatch(2, "agent.event", &json!({"provider":"claude","event":"SessionStart","session_id":"receiver-session"})).unwrap();
    g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","turn_completed":true})).unwrap();
    // Hooks from a Codex that sends no turn ID; `null` is the same as missing.
    let stop = |g: &mut Graph, turn: Value| {
        g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop","session_id":"codex-session","turn_id":turn,"text":"Done."})).unwrap();
    };
    let prompt = |g: &mut Graph| {
        g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"UserPromptSubmit","session_id":"codex-session","prompt":"next"})).unwrap();
    };
    let journaled = |g: &Graph| g.journal_snapshot()["events"].as_array().unwrap().iter()
        .filter(|row| row["edge"] == "t1/turn_completed>t2/in").count();
    prompt(&mut g);
    stop(&mut g, Value::Null);
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (1, 1));
    // A repeated hook with no prompt in between is the same turn.
    stop(&mut g, Value::Null);
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop","session_id":"codex-session","text":"Done."})).unwrap();
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (1, 1));
    // A new prompt is a new turn: the identical reply notifies again, twice over.
    for turns in [2, 3] {
        prompt(&mut g);
        stop(&mut g, Value::Null);
        stop(&mut g, Value::Null);
        assert_eq!((g.queues["t2"].len(), journaled(&g)), (turns, turns));
    }
    // A turn ID still decides on its own: the same turn repeated after a
    // prompt hook stays one completion.
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"UserPromptSubmit","session_id":"codex-session","turn_id":"turn-9","prompt":"next"})).unwrap();
    stop(&mut g, json!("turn-9"));
    prompt(&mut g);
    stop(&mut g, json!("turn-9"));
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (4, 4));
    // The prompt count moves with the pane, so a moved session keeps its turns apart.
    assert_eq!(g.codex_prompts["t1"], 5);
    let mut target = Graph::default();
    g.transfer_nodes_to(&HashSet::from([1]), &mut target);
    assert_eq!(target.codex_prompts["t1"], 5);
    assert!(!g.codex_prompts.contains_key("t1"));
    assert!(target.seen.contains_key("t1"));
    target.remove(1);
    assert!(!target.codex_prompts.contains_key("t1"));
    assert!(!target.seen.contains_key("t1"));
}

#[test]
fn claude_hook_turns_ending_with_the_same_reply_each_notify_once() {
    // Fields are exactly what the Claude hook adapter forwards
    // (apps/cli/src/integration.rs): no completion_id, turn_id or transport.
    let mut g = Graph::default();
    for id in [1, 2] { g.add(id, format!("t{id}")); }
    let hook = |event: &str, extra: Value| {
        let mut p = json!({"provider":"claude","event":event,"session_id":"claude-session","transcript_path":"/home/demo/claude.jsonl","integrated":true,"pid":41});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    g.dispatch(1, "agent.event", &hook("SessionStart", json!({}))).unwrap();
    g.dispatch(2, "agent.event", &json!({"provider":"codex","event":"SessionStart","session_id":"receiver-session"})).unwrap();
    g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","turn_completed":true})).unwrap();
    assert_ne!(g.nodes["t1"]["transport"], "inbox");
    let turn = |g: &mut Graph, prompt: &str, reply: &str| {
        g.dispatch(1, "agent.event", &hook("UserPromptSubmit", json!({"prompt":prompt}))).unwrap();
        g.dispatch(1, "agent.event", &hook("Stop", json!({"text":reply}))).unwrap();
    };
    let journaled = |g: &Graph| g.journal_snapshot()["events"].as_array().unwrap().iter()
        .filter(|row| row["edge"] == "t1/turn_completed>t2/in").count();
    turn(&mut g, "first", "Done.");
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (1, 1));
    // A repeated Stop in the same turn still produces one delivery.
    g.dispatch(1, "agent.event", &hook("Stop", json!({"text":"Done."}))).unwrap();
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (1, 1));
    turn(&mut g, "second", "Done.");
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (2, 2));
    assert_eq!(g.nodes["t1"]["status"], "idle");
    turn(&mut g, "third", "Changed.");
    assert_eq!((g.queues["t2"].len(), journaled(&g)), (3, 3));
}

#[test]
fn native_and_inbox_prompts_preserve_the_same_complete_visible_event() {
    let mut g = Graph::default();
    for id in [1, 2] { g.add(id, format!("t{id}")); }
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"SessionStart","session_id":"source-session","transcript_path":"/home/demo/session.jsonl"})).unwrap();
    g.dispatch(2, "agent.event", &json!({"provider":"claude","event":"SessionStart","session_id":"receiver-session"})).unwrap();
    g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","turn_completed":true})).unwrap();
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop","session_id":"source-session","text":"Ready","model":"gpt-test","payload":{"review":true},"content":[{"type":"text","text":"Details"}],"renderings":{"slack":{"text":"Review"}}})).unwrap();
    let raw = g.queues["t2"][0].clone();
    let inbox = g.dispatch(2, "graph.inbox", &json!({})).unwrap();
    let prompt = message_prompt(&inbox["events"][0]);
    assert_eq!(g.delivery_prompt(&raw), prompt);
    assert!(prompt.starts_with("[Graffitty message from t1 (Codex, gpt-test); event "));
    let envelope: Value = serde_json::from_str(prompt.split_once("\nPayload (JSON): ").unwrap().1).unwrap();
    assert_eq!(envelope, inbox["events"][0]);
    assert_eq!(envelope["sessions"][0]["path"], "/home/demo/session.jsonl");
    assert_eq!(envelope["payload"]["review"], true);
    assert_eq!(envelope["content"][0]["text"], "Details");
    assert_eq!(envelope["renderings"]["slack"]["text"], "Review");
    // Formatting cannot bypass the same session-path visibility check as take.
    g.edges.clear();
    assert!(!g.delivery_prompt(&raw).contains("/home/demo/session.jsonl"));
}

#[test]
fn opencode_return_to_home_clears_the_closed_conversation_and_receipt() {
    let mut graph = Graph::default();
    graph.add(1, "OpenCode".into());
    let selected = json!({"kind":"agent","provider":"opencode","event":"SessionStart","transport":"inbox",
        "integrated":true,"pid":123,"session_id":"conversation","transcript_path":"selected.jsonl"});
    graph.dispatch(1, "agent.event", &selected).unwrap();
    for event in ["UserPromptSubmit","Stop","SessionEnd"] {
        graph.dispatch(1, "agent.event", &json!({"provider":"opencode","event":event,"session_id":"conversation"})).unwrap();
    }
    assert_eq!(graph.nodes["t1"]["attention"]["kind"], "completed");
    let receipt = graph.nodes["t1"]["attention"]["event"].clone();
    let home = json!({"kind":"agent","provider":"opencode","event":"SessionStart","transport":"native","integrated":true,"pid":123});
    graph.dispatch(1, "agent.event", &home).unwrap();
    assert_eq!(graph.nodes["t1"]["status"], "idle");
    for field in ["session_id", "transcript_path", "attention"] { assert!(graph.nodes["t1"][field].is_null(), "{field}"); }
    graph.dispatch(1, "agent.seen", &json!({"event":receipt})).unwrap();
    assert!(graph.nodes["t1"]["attention"].is_null());
}

#[test]
fn opencode_home_screen_reports_idle_until_its_process_exits() {
    let mut graph = Graph::default();
    graph.add(1, "OpenCode".into());
    let detected = json!({"provider":"opencode","pid":123,"status":"unknown"});
    graph.observe_agent(1, &detected);
    graph.dispatch(1, "agent.event", &json!({"kind":"agent","provider":"opencode",
        "event":"SessionStart","transport":"native","integrated":true,"pid":123})).unwrap();
    graph.observe_agent(1, &detected);
    assert_eq!(graph.nodes["t1"]["status"], "idle");
    assert!(graph.nodes["t1"].get("session_id").is_none());
    assert!(graph.nodes["t1"].get("transcript_path").is_none());
    graph.observe_agent(1, &json!({"status":"offline"}));
    assert_eq!(graph.nodes["t1"]["status"], "offline");
}

#[test]
fn opencode_has_native_ports_and_switching_sessions_revokes_old_queue() {
    let mut graph = Graph::default();
    for (id, provider) in [(1, "claude"), (2, "opencode")] {
        graph.add(id, provider.into());
        graph.dispatch(id,"agent.event",&json!({"provider":provider,"event":"SessionStart","transport":"inbox","pid":id,"session_id":"ses_first"})).unwrap();
    }
    assert_eq!(ports(&graph.nodes["t2"],true).iter().map(|p|string(p,"id")).collect::<Vec<_>>(), vec!["read","send","turn_completed","waiting","error"]);
    graph.dispatch(1,"graph.connect",&json!({"from":"t1","to":"t2","send":true})).unwrap();
    graph.dispatch(1,"graph.connect",&json!({"from":"t1","to":"t2","read":true})).unwrap();
    graph.dispatch(1,"graph.send",&json!({"to":"t2","text":"old session input"})).unwrap();
    assert!(graph.can_read("t1","t2"));
    graph.dispatch(2,"graph.connect",&json!({"from":"t2","to":"t1","turn_completed":true})).unwrap();
    graph.dispatch(2,"agent.event",&json!({"provider":"opencode","event":"Stop","session_id":"ses_first","completion_id":"msg_idle1","text":"done","outcome":"succeeded"})).unwrap();
    assert_eq!(graph.queues["t1"][0]["sessions"][0]["provider"], "opencode");
    assert_eq!(graph.queues["t1"][0]["text"], "done");
    assert!(graph.can_read("t2","t1"));
    graph.dispatch(2,"agent.event",&json!({"provider":"opencode","event":"SessionStart","transport":"inbox","pid":2,"session_id":"ses_second"})).unwrap();
    assert!(graph.dispatch(2,"graph.inbox",&json!({})).unwrap()["events"].as_array().unwrap().is_empty());
}

#[test]
fn pi_has_native_ports_and_switching_sessions_revokes_old_queue() {
    let mut graph = Graph::default();
    for (id, provider) in [(1, "claude"), (2, "pi")] {
        graph.add(id, provider.into());
        graph.dispatch(id,"agent.event",&json!({"provider":provider,"event":"SessionStart","transport":"inbox","pid":id,"session_id":"ses_first"})).unwrap();
    }
    assert_eq!(ports(&graph.nodes["t2"],true).iter().map(|p|string(p,"id")).collect::<Vec<_>>(), vec!["read","send","turn_completed","waiting","error"]);
    graph.dispatch(1,"graph.connect",&json!({"from":"t1","to":"t2","send":true})).unwrap();
    graph.dispatch(1,"graph.connect",&json!({"from":"t1","to":"t2","read":true})).unwrap();
    graph.dispatch(1,"graph.send",&json!({"to":"t2","text":"old session input"})).unwrap();
    assert!(graph.can_read("t1","t2"));
    graph.dispatch(2,"graph.connect",&json!({"from":"t2","to":"t1","turn_completed":true})).unwrap();
    graph.dispatch(2,"agent.event",&json!({"provider":"pi","event":"Stop","session_id":"ses_first","completion_id":"msg_idle1","text":"done","outcome":"succeeded"})).unwrap();
    assert_eq!(graph.queues["t1"][0]["sessions"][0]["provider"], "pi");
    assert_eq!(graph.queues["t1"][0]["text"], "done");
    assert!(graph.can_read("t2","t1"));
    graph.dispatch(2,"agent.event",&json!({"provider":"pi","event":"SessionStart","transport":"inbox","pid":2,"session_id":"ses_second"})).unwrap();
    assert!(graph.dispatch(2,"graph.inbox",&json!({})).unwrap()["events"].as_array().unwrap().is_empty());
}

#[test]
fn nodes_opt_in_to_checkpoint_recovery_with_private_command_and_state() {
    let mut graph = Graph::default(); graph.add(1, "Terminal".into());
    let restore = json!({"command":["/usr/bin/python3","judge.py","--strict"],"cwd":std::env::temp_dir().join("work").to_string_lossy(),"env":{"GRAFFITTY_NODE_CONFIG":"/work/node.json"}});
    let start = |restore: Value| json!({"kind":"custom","event":"SessionStart","pid":7,"transport":"inbox","restore":restore});
    // State needs a declared relaunch to come back to.
    graph.dispatch(1,"agent.event",&json!({"kind":"custom","event":"SessionStart","pid":6,"transport":"inbox"})).unwrap();
    assert!(graph.dispatch(1,"agent.checkpoint",&json!({"state":{"cursor":1}})).is_err());
    for invalid in [json!({"command":[]}), json!({"command":[""]}), json!({"command":["x"],"cwd":"relative"}),
                    json!({"command":["x"],"env":{"DYLD_INSERT_LIBRARIES":"/tmp/x"}}), json!({"command":["x"],"env":{"GRAFFITTY_TOKEN":"t"}}),
                    json!({"command":["x"],"shell":true})] {
        assert!(graph.dispatch(1,"agent.event",&start(invalid.clone())).is_err(), "{invalid}");
    }
    assert!(graph.dispatch(1,"agent.event",&json!({"kind":"custom","event":"Stop","restore":restore})).is_err(), "only at SessionStart");
    graph.dispatch(1,"agent.event",&start(restore.clone())).unwrap();
    graph.dispatch(1,"agent.checkpoint",&json!({"state":{"cursor":41}})).unwrap();
    assert!(graph.dispatch(1,"agent.checkpoint",&json!({"state":"x".repeat(64 * 1024)})).is_err());
    assert_eq!(graph.nodes["t1"]["restore"], restore);
    assert_eq!(graph.nodes["t1"]["checkpoint_state"], json!({"cursor":41}));
    // Peers never see how a node relaunches or what it keeps.
    let listed = &graph.snapshot()["nodes"][0];
    assert!(listed.get("restore").is_none() && listed.get("checkpoint_state").is_none());
    graph.dispatch(1,"agent.checkpoint",&json!({"state":null})).unwrap();
    assert!(graph.nodes["t1"].get("checkpoint_state").is_none());
    // A new process starts over: an old relaunch or state is not inherited.
    graph.dispatch(1,"agent.checkpoint",&json!({"state":{"cursor":42}})).unwrap();
    graph.dispatch(1,"agent.event",&json!({"kind":"custom","event":"SessionStart","pid":8,"transport":"inbox"})).unwrap();
    assert!(graph.nodes["t1"].get("restore").is_none() && graph.nodes["t1"].get("checkpoint_state").is_none());
}

#[test]
fn osc_7501_drives_unintegrated_nodes_and_unrelated_reports_preserve_hook_status() {
    let mut g = Graph::default();
    g.add(1, "Terminal".into());
    g.add(2, "Terminal".into());
    let working = json!({"state":"working","app":"cargo"});
    g.observe_program_status(1, Some(&working));
    assert_eq!(g.nodes["t1"]["status"], "busy");
    assert_eq!(g.nodes["t1"]["program_status"]["app"], "cargo");
    // Discovery cannot read cargo, so its "unknown" leaves the report's status.
    g.observe_agent(1, &json!({"provider":"cargo","pid":7,"status":"unknown"}));
    assert_eq!(g.nodes["t1"]["status"], "busy");
    g.observe_program_status(1, Some(&json!({"state":"blocked","kind":"permission"})));
    assert_eq!(g.nodes["t1"]["status"], "waiting");
    g.observe_program_status(1, Some(&json!({"state":"done"})));
    assert_eq!(g.nodes["t1"]["status"], "idle");
    g.observe_program_status(1, None);
    assert_eq!(g.nodes["t1"]["status"], "unintegrated");
    assert!(g.nodes["t1"].get("program_status").is_none());
    // The provider's own newer report replaces a hook status that missed its
    // stop (a turn cut off by a checkpoint restore); a scan cannot undo it.
    g.dispatch(2, "agent.event", &json!({"provider":"claude","event":"UserPromptSubmit","prompt":"go","pid":9})).unwrap();
    g.observe_program_status(2, Some(&json!({"state":"idle","app":"claude-code"})));
    assert_eq!(g.nodes["t2"]["status"], "idle");
    g.observe_agent(2, &json!({"provider":"claude","pid":9,"status":"busy"}));
    assert_eq!(g.nodes["t2"]["status"], "idle");
    // The next hook is newer than the report and takes over until it changes.
    g.dispatch(2, "agent.event", &json!({"provider":"claude","event":"UserPromptSubmit","prompt":"again","pid":9})).unwrap();
    assert_eq!(g.nodes["t2"]["status"], "busy");
    g.observe_program_status(2, Some(&json!({"state":"working","app":"claude-code"})));
    assert_eq!(g.nodes["t2"]["status"], "busy");
    // Another program's record in the same terminal never decides an agent's status.
    g.observe_program_status(2, Some(&json!({"state":"idle","app":"cargo"})));
    assert_eq!(g.nodes["t2"]["status"], "busy");
    // Lifecycle hooks take status over from an earlier report.
    g.observe_program_status(1, Some(&working));
    g.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop"})).unwrap();
    assert_eq!(g.nodes["t1"]["status"], "idle");
    g.observe_program_status(1, Some(&working));
    assert_eq!(g.nodes["t1"]["status"], "idle");
}

#[test]
fn osc_7501_program_reclaims_pane_after_integrated_provider_goes_offline() {
    let mut g = Graph::default();
    g.add(1, "Terminal".into());
    g.add(2, "Terminal".into());
    g.add(3, "Terminal".into());

    // 1. opencode exits, then Antigravity reports OSC 7501 in the same pane.
    g.dispatch(1, "agent.event", &json!({"provider":"opencode","event":"SessionStart","pid":101})).unwrap();
    g.dispatch(1, "agent.event", &json!({"provider":"opencode","event":"SessionEnd","pid":101})).unwrap();
    assert_eq!(g.nodes["t1"]["status"], "offline");
    g.observe_program_status(1, Some(&json!({"app":"antigravity","state":"idle"})));
    assert_eq!(g.nodes["t1"]["provider"], "shell");
    assert_eq!(g.nodes["t1"]["status"], "idle");
    assert_eq!(g.nodes["t1"]["status_source"], "program");
    assert!(g.nodes["t1"].get("pid").is_none());

    // 2. Antigravity is working, launches a child codex command that exits via SessionEnd.
    g.observe_program_status(2, Some(&json!({"app":"antigravity","state":"working"})));
    assert_eq!(g.nodes["t2"]["status"], "busy");
    g.dispatch(2, "agent.event", &json!({"provider":"codex","event":"UserPromptSubmit","pid":202,"integrated":true})).unwrap();
    assert_eq!(g.nodes["t2"]["provider"], "codex");
    assert_eq!(g.nodes["t2"]["status"], "busy");
    g.dispatch(2, "agent.event", &json!({"provider":"codex","event":"SessionEnd","pid":202})).unwrap();
    assert_eq!(g.nodes["t2"]["provider"], "shell");
    assert_eq!(g.nodes["t2"]["status"], "busy");
    assert_eq!(g.nodes["t2"]["status_source"], "program");
    assert!(g.nodes["t2"].get("pid").is_none());

    for (id, provider, alias) in [(4, "antigravity", "agy"), (5, "copilot", "github-copilot")] {
        g.add(id, "Terminal".into());
        let key = format!("t{id}");
        g.observe_agent(id, &json!({"provider":provider,"status":"unknown","pid":404}));
        g.observe_program_status(id, Some(&json!({"app":alias,"state":"working"})));
        g.observe_agent(id, &json!({"provider":provider,"status":"offline","pid":404}));
        assert_eq!(g.nodes[&key]["provider"], provider);
        assert_eq!(g.nodes[&key]["status"], "offline", "the provider's alias cannot reclaim its own stale status");
    }

    // 3. A provider's own stale OSC 7501 record never resurrects it after SessionEnd.
    g.dispatch(3, "agent.event", &json!({"provider":"claude","event":"UserPromptSubmit","pid":303,"integrated":true})).unwrap();
    g.observe_program_status(3, Some(&json!({"app":"claude-code","state":"done"})));
    g.dispatch(3, "agent.event", &json!({"provider":"claude","event":"SessionEnd","pid":303})).unwrap();
    assert_eq!(g.nodes["t3"]["provider"], "claude");
    assert_eq!(g.nodes["t3"]["status"], "offline");
}

#[test]
fn claude_blocked_prompt_clears_busy_until_the_next_turn() {
    let mut graph = Graph::default();
    graph.add(1, "Agent".into());
    let start = json!({"provider":"claude","event":"UserPromptSubmit","pid":7,"session_id":"fixture","integrated":true});
    graph.dispatch(1, "agent.event", &start).unwrap();
    graph.observe_program_status(1, Some(&json!({"state":"blocked","app":"claude-code","msg":"Login expired"})));
    graph.observe_agent(1, &json!({"provider":"claude","pid":7,"session_id":"fixture","status":"busy"}));
    assert_eq!(graph.nodes["t1"]["status"], "waiting");
    assert_eq!(graph.nodes["t1"]["attention"]["kind"], "waiting");
    graph.dispatch(1, "agent.event", &start).unwrap();
    assert_eq!(graph.nodes["t1"]["status"], "busy");
}

#[test]
fn discovery_unknown_never_replaces_lifecycle_status_after_a_restart() {
    // A restarted server rediscovers a running pi pane as a plain process.
    let mut g = Graph::default();
    g.add(1, "Terminal".into());
    let scan = json!({"provider":"pi","pid":7,"status":"unknown"});
    g.observe_agent(1, &scan);
    assert_eq!(g.nodes["t1"]["status"], "unknown");
    // Its extension keeps sending lifecycle events without a new SessionStart.
    g.dispatch(1, "agent.event", &json!({"kind":"agent","provider":"pi","event":"Stop","text":"done"})).unwrap();
    assert_eq!(g.nodes["t1"]["status"], "idle");
    g.observe_agent(1, &scan);
    assert_eq!(g.nodes["t1"]["status"], "idle");
    g.dispatch(1, "agent.event", &json!({"kind":"agent","provider":"pi","event":"PreToolUse"})).unwrap();
    g.observe_agent(1, &scan);
    assert_eq!(g.nodes["t1"]["status"], "busy");
    // The heartbeat reply tells the extension its registration is gone.
    assert!(g.dispatch(1, "agent.heartbeat", &json!({})).unwrap()["transport"].is_null());
    g.dispatch(1, "agent.event", &json!({"kind":"agent","provider":"pi","event":"SessionStart","transport":"inbox","integrated":true,"pid":7})).unwrap();
    assert_eq!(g.dispatch(1, "agent.heartbeat", &json!({})).unwrap()["transport"], "inbox");
    // A real discovered status, a new process, or an exit still takes over.
    g.observe_agent(1, &json!({"provider":"pi","pid":8,"status":"unknown"}));
    assert_eq!(g.nodes["t1"]["status"], "unknown");
    g.dispatch(1, "agent.event", &json!({"kind":"agent","provider":"pi","event":"Stop"})).unwrap();
    g.observe_agent(1, &json!({"provider":"claude","pid":8,"status":"busy"}));
    assert_eq!(g.nodes["t1"]["status"], "busy");
    g.observe_agent(1, &json!({"status":"offline"}));
    assert_eq!(g.nodes["t1"]["status"], "offline");
    g.observe_agent(1, &json!({"provider":"pi","pid":8,"status":"unknown"}));
    assert_eq!(g.nodes["t1"]["status"], "unknown");
}

#[test]
fn transcript_reads_use_the_granting_wire_without_sending_messages() {
    let mut graph = Graph::default();
    for id in 1..=2 {
        graph.add(id, format!("Agent {id}"));
        graph.dispatch(id, "agent.event", &json!({"event":"SessionStart","provider":"codex","pid":id,"session_id":format!("s{id}")})).unwrap();
    }
    graph.record_read("t1", "t2");
    graph.record_read("t1", "t1");
    assert!(graph.receipts.is_empty());
    for port in ["turn_completed", "read"] {
        graph.dispatch(1, "graph.connect", &json!({"from":"t1","from_port":port,"to":"t2"})).unwrap();
    }
    graph.record_read("t1", "t2");
    assert_eq!(graph.receipts.len(), 1);
    assert_eq!(graph.receipts[0]["edge"], "t1/read>t2/in");
    assert_eq!(graph.receipts[0]["status"], "transcript read");
    assert!(graph.queues.values().all(|q| q.is_empty()));
    assert!(graph.runs.is_empty());
    for edge in graph.edges.values_mut() { edge["muted"] = json!(true); }
    graph.record_read("t1", "t2");
    assert_eq!(graph.receipts.len(), 1);
    for edge in graph.edges.values_mut() { edge["muted"] = json!(false); edge["stop_at"] = json!(1.0); }
    graph.record_read("t1", "t2");
    assert_eq!(graph.receipts.len(), 1);
    for edge in graph.edges.values_mut() {
        if edge["turn_completed"] == true { edge.as_object_mut().unwrap().remove("stop_at"); }
    }
    graph.record_read("t1", "t2");
    assert_eq!(graph.receipts[1]["edge"], "t1/turn_completed>t2/in");
}

#[test]
fn queued_message_shows_why_it_waits_until_discovery_clears() {
    let mut g = graph();
    let sent = send(&mut g, "run").unwrap();
    let event = g.queues["t2"][0].clone();
    assert_eq!(event["event_id"], sent["event_id"]);
    let status = |g: &Graph| g.journal_snapshot()["events"][0]["status"].clone();
    g.queued_status(&event, "waiting: Claude session record rejected (procStart mismatch)");
    assert_eq!(status(&g), "waiting: Claude session record rejected (procStart mismatch)");
    assert_eq!(g.journal_snapshot()["events"][0]["pending"], true);
    g.queued_status(&event, "queued in Graffitty");
    assert_eq!(status(&g), "queued in Graffitty");
    // A cancellation or a delivery in progress keeps its own status.
    g.journal.record(&event, "cancellation pending: user request", true);
    g.queued_status(&event, "waiting: anything");
    assert_eq!(status(&g), "cancellation pending: user request");

    // The note belongs to the latest live scan only.
    let mut g = Graph::default();
    g.add(1, "Claude".into());
    let rejected = json!({"provider":"claude","pid":7,"started":"s","status":"unknown","socket_path":null,
        "discovery_note":"Claude session record rejected (procStart mismatch)"});
    g.observe_agent(1, &rejected);
    assert_eq!(g.nodes["t1"]["discovery_note"], rejected["discovery_note"]);
    assert!(g.nodes["t1"]["socket_path"].is_null());
    g.observe_agent(1, &json!({"provider":"claude","pid":7,"started":"s","status":"idle","socket_path":"/tmp/c.sock"}));
    assert!(g.nodes["t1"].get("discovery_note").is_none());
    assert_eq!(g.nodes["t1"]["socket_path"], "/tmp/c.sock");
}

#[test]
fn take_consumes_what_inbox_only_shows() {
    let mut g = graph();
    let first = send(&mut g, "run").unwrap();
    let second = send(&mut g, "run").unwrap();
    let ids = |v: &Value| v["events"].as_array().unwrap().iter().map(|e| e["event_id"].clone()).collect::<Vec<_>>();
    // inbox looks without consuming.
    assert_eq!(ids(&g.dispatch(2, "graph.inbox", &json!({})).unwrap()), [first["event_id"].clone(), second["event_id"].clone()]);
    assert_eq!(g.queues["t2"].len(), 2);
    // An event being pushed natively is left for that push.
    g.push_started(first["event_id"].as_str().unwrap());
    let before = g.notification_revision();
    assert_eq!(ids(&g.dispatch(2, "graph.take", &json!({})).unwrap()), [second["event_id"].clone()]);
    assert_ne!(g.notification_revision(), before, "taking changes the queue");
    assert_eq!(ids(&g.dispatch(2, "graph.inbox", &json!({})).unwrap()), [first["event_id"].clone()]);
    let history = g.journal_snapshot();
    let row = |id: &Value| history["events"].as_array().unwrap().iter().find(|r| &r["event_id"] == id).unwrap().clone();
    assert_eq!((row(&second["event_id"])["status"].clone(), row(&second["event_id"])["pending"].clone()), (json!("read from inbox"), json!(false)));
    assert_eq!(row(&first["event_id"])["status"], "queued in Graffitty");
    // A taken event is finished: it cannot be acknowledged, and is not taken twice.
    assert!(g.dispatch(2, "graph.ack", &json!({"event_id":second["event_id"]})).is_err());
    let idle = g.notification_revision();
    assert!(ids(&g.dispatch(2, "graph.take", &json!({})).unwrap()).is_empty());
    assert_eq!(g.notification_revision(), idle, "an empty take is read-only");
    g.push_finished(first["event_id"].as_str().unwrap());
    assert_eq!(ids(&g.dispatch(2, "graph.take", &json!({})).unwrap()), [first["event_id"].clone()]);
    assert!(g.queues["t2"].is_empty());
}

#[test]
fn a_late_prompt_confirms_a_message_the_queue_poll_lost() {
    let mut g = graph();
    let sent = send(&mut g, "run").unwrap();
    let prompt = g.delivery_prompt(&g.queues["t2"][0]);
    g.dispatch(2, "graph.ack", &json!({"event_id":sent["event_id"],"status":"queued in Codex"})).unwrap();
    let row = g.journal_snapshot()["events"][0].clone();
    // The queue poll saw it leave Codex's queue before the prompt hook arrived.
    g.record_delivery(&row, "left Codex queue", false);
    g.dispatch(2, "agent.event", &json!({"provider":"adapter","event":"UserPromptSubmit","prompt":prompt})).unwrap();
    assert_eq!(g.journal_snapshot()["events"][0]["status"], "received in conversation");
}

#[test]
fn codex_discovery_confirms_a_message_that_left_the_queue() {
    let mut g = graph();
    g.dispatch(2, "agent.event", &json!({"provider":"codex","event":"SessionStart","session_id":"s","pid":2})).unwrap();
    let sent = send(&mut g, "run").unwrap();
    let id = sent["event_id"].as_str().unwrap().to_owned();
    g.dispatch(2, "graph.ack", &json!({"event_id":id,"status":"queued in Codex"})).unwrap();
    let row = g.journal_snapshot()["events"][0].clone();
    g.record_delivery(&row, "left Codex queue", false);
    // A daemon-hosted Codex sends no prompt hook; its turn list names the message.
    let mut state = g.nodes["t2"].clone();
    state["received_event_ids"] = json!([id]);
    g.observe_agent(2, &state);
    assert_eq!(g.journal_snapshot()["events"][0]["status"], "received in conversation");
}

#[test]
fn reconnect_keeps_the_original_wires_until_the_whole_edit_is_valid_and_saved() {
    let mut g = graph();
    let key = "t1/out>t2/in";
    let mut params = g.edges[key].clone();
    params["contains"] = json!("needle");
    params["muted"] = json!(true);
    params["outcome"] = json!("review");
    params["stop_at"] = json!(now() + 3600.);
    g.dispatch(1, "graph.connect", &params).unwrap();
    let original = g.edges.clone();
    let selected = serde_json::from_value(original[key].clone()).unwrap();
    let wires = std::slice::from_ref(&selected);
    assert!(g.reconnect(wires, false, "t3", "in", |_| panic!("duplicate target reached storage")).is_err());
    assert!(g.reconnect(wires, true, "t3", "out", |_| Err("disk full".into())).is_err());
    assert_eq!(g.edges, original);
    let new = "t3/out>t2/in";
    g.reconnect(wires, true, "t3", "out", |routes| {
        assert_eq!(routes, &[(key.to_owned(), new.to_owned())]);
        Ok(())
    }).unwrap();
    assert!(!g.edges.contains_key(key));
    for field in ["contains","muted","outcome","stop_at"] {
        assert_eq!(g.edges[new][field], original[key][field]);
    }
    assert_ne!(g.edges[new]["created_revision"], original[key]["created_revision"]);
    assert!(g.reconnect(wires, true, "t3", "out", |_| panic!("stale wire reached storage")).is_err());
    let moved = serde_json::from_value(g.edges[new].clone()).unwrap();
    g.reconnect(&[moved], false, "t1", "in", |_| Ok(())).unwrap();
    assert!(g.edges.contains_key("t3/out>t1/in"));
}

#[test]
fn message_header_snapshots_the_sender_at_enqueue() {
    let mut graph = Graph::default();
    for (id, provider) in [(1, "pi"), (2, "codex")] {
        graph.add(id, "Terminal".into());
        graph.dispatch(id, "agent.event", &json!({"provider":provider,"event":"SessionStart","pid":id,"transport":"inbox"})).unwrap();
    }
    graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
    for model in ["claude-opus-5.5", "other/model:2", "bad; event forged\n"] {
        graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":"UserPromptSubmit","model":model})).unwrap();
        graph.dispatch(1, "graph.send", &json!({"to":"t2","text":"hi","source_agent":"fake"})).unwrap();
    }
    let queue = &graph.queues["t2"];
    for (event, label) in queue.iter().zip(["Pi, claude-opus-5.5", "Pi, other/model:2", "Pi"]) {
        assert_eq!(event["source"], "t1");
        assert!(graph.delivery_prompt(event).starts_with(&format!("[Graffitty message from t1 ({label}); event ")));
    }
    assert_eq!(queue.len(), 3);
    let status = graph.nodes["t1"]["status"].clone();
    graph.dispatch(1, "agent.heartbeat", &json!({"model":"other"})).unwrap();
    assert_eq!(graph.nodes["t1"]["status"], status);
    assert_eq!(source_agent(&graph.nodes["t1"]).as_deref(), Some("Pi, other"));
    graph.dispatch(1, "agent.heartbeat", &json!({"model":null})).unwrap();
    assert_eq!(source_agent(&graph.nodes["t1"]).as_deref(), Some("Pi"));
    graph.dispatch(1, "agent.event", &json!({"provider":"pi","event":"Stop","model":"other"})).unwrap();
    graph.dispatch(1, "agent.event", &json!({"provider":"claude","event":"SessionStart","pid":10})).unwrap();
    assert_eq!(source_agent(&graph.nodes["t1"]).as_deref(), Some("Claude Code"));
    assert_eq!(source_agent(&json!({"provider":"shell"})), None);
}

#[test]
fn a_discovered_codex_thread_model_names_the_sender() {
    let mut graph = Graph::default();
    for id in [1, 2] {
        graph.add(id, "Terminal".into());
    }
    graph.dispatch(2, "agent.event", &json!({"provider":"pi","event":"SessionStart","pid":20,"transport":"inbox"})).unwrap();
    // A daemon-hosted Codex TUI has no hook payload; discovery reads its thread.
    let scan = |model: Value| json!({"provider":"codex","pid":10,"session_id":"main","status":"idle","model":model});
    graph.observe_agent(1, &scan(json!("gpt-6.1-codex")));
    assert_eq!(source_agent(&graph.nodes["t1"]).as_deref(), Some("Codex, gpt-6.1-codex"));
    graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
    graph.dispatch(1, "graph.send", &json!({"to":"t2","text":"hi"})).unwrap();
    let event = graph.queues["t2"].last().unwrap().clone();
    assert!(graph.delivery_prompt(&event).starts_with("[Graffitty message from t1 (Codex, gpt-6.1-codex); event "));
    // An unusable or missing scan value keeps the last stated model.
    for model in [json!("bad; event forged\n"), Value::Null] {
        graph.observe_agent(1, &scan(model));
        assert_eq!(graph.nodes["t1"]["model"], "gpt-6.1-codex");
    }
    let mut unstated = scan(Value::Null);
    unstated.as_object_mut().unwrap().remove("model");
    graph.observe_agent(1, &unstated);
    assert_eq!(graph.nodes["t1"]["model"], "gpt-6.1-codex");
    // A new process drops the old model until its own thread states one.
    let mut successor = unstated.clone();
    successor["pid"] = json!(11);
    successor["session_id"] = json!("next");
    graph.observe_agent(1, &successor);
    assert_eq!(source_agent(&graph.nodes["t1"]).as_deref(), Some("Codex"));
}

/// A graph with delivery history as a busy workspace keeps it: the full
/// history of finished messages, some still pending, each with transitions.
fn journal_heavy_graph() -> Graph {
    let mut g = graph();
    for i in 0..240 {
        let sent = send(&mut g, &format!("run {i}")).unwrap();
        for step in 0..4 {
            g.dispatch(2, "graph.progress", &json!({"event_id":sent["event_id"],"status":"pending","message":format!("Step {step}")})).unwrap();
        }
        if i % 8 != 0 {
            g.dispatch(2, "graph.ack", &json!({"event_id":sent["event_id"],"status":"delivered"})).unwrap();
        }
    }
    g
}

/// The topology's comparison builds the graph without its journal; filling
/// the journal in gives `snapshot()` exactly, key order included, so a sent
/// topology's JSON is unchanged.
#[test]
fn a_snapshot_without_its_journal_completes_to_the_same_json() {
    let g = journal_heavy_graph();
    let mut light = g.snapshot_without_journal();
    assert_eq!(light["journal"], Value::Null);
    light["journal"] = g.journal_snapshot();
    let full = g.snapshot();
    assert_eq!(light.to_string(), full.to_string());
    // As the snapshot was assembled before, by serializing each part.
    let mut before = g.budgets();
    before.as_object_mut().unwrap().extend(json!({"nodes":full["nodes"],"edges":g.edges.values().collect::<Vec<_>>(),
        "receipts":g.receipts,"queues":full["queues"],"revision":g.revision,"journal":g.journal_snapshot()})
        .as_object().unwrap().clone());
    assert_eq!(before.to_string(), full.to_string());
    assert!(full["journal"]["events"].as_array().unwrap().len() > 200);
}

/// A change to the journal alone leaves the rest of the snapshot as it was
/// and changes only the stamp; one that changes nothing keeps the stamp.
#[test]
fn a_journal_only_change_shows_in_its_stamp() {
    let mut g = graph();
    let sent = send(&mut g, "a").unwrap();
    let (light, stamp, journal) = (g.snapshot_without_journal(), g.journal_stamp(), g.journal_snapshot());
    let event = json!({"event_id":sent["event_id"]});
    g.queued_status(&event, "waiting: receiver busy");
    assert_eq!(g.snapshot_without_journal(), light, "only the journal changed");
    assert_ne!(g.journal_snapshot(), journal);
    assert_ne!(g.journal_stamp(), stamp, "so the stamp tells it");
    let stamp = g.journal_stamp();
    g.queued_status(&event, "waiting: receiver busy");
    assert_eq!(g.journal_stamp(), stamp, "the same status: nothing to rebuild");
}

/// Moving panes to another workspace's graph changes both journals' stamps;
/// a new graph never shows an old stamp. Sender and receiver move together:
/// a wire crossing the new boundary would cancel the message instead.
#[test]
fn moved_and_new_graphs_change_their_journal_stamps() {
    let mut g = graph();
    send(&mut g, "a").unwrap();
    let mut moved = Graph::default();
    let (from, to) = (g.journal_stamp(), moved.journal_stamp());
    g.transfer_nodes_to(&HashSet::from([1, 2]), &mut moved);
    assert_ne!(g.journal_stamp(), from);
    assert_ne!(moved.journal_stamp(), to);
    assert_eq!(moved.journal_snapshot()["pending"], 1, "the pending message moved with its receiver");
    assert_eq!(g.journal_snapshot()["events"], json!([]), "and left the source journal");
    assert_ne!(Graph::default().journal_stamp(), Graph::default().journal_stamp());
}

/// Server-side repeat comparison (`SentTopology::changed`) on an idle
/// workspace with a full delivery history, before and after: the graph
/// serialized with its journal on every pass, or without it plus the stamp.
///
///     cargo test --release -p graffitty-workspace-core repeat_comparison -- --ignored --nocapture
#[test]
#[ignore = "benchmark"]
fn repeat_comparison_skips_the_journal() {
    let g = journal_heavy_graph();
    let passes = 500;
    let time = |label: &str, pass: &dyn Fn() -> usize| {
        let started = std::time::Instant::now();
        let bytes: usize = (0..passes).map(|_| pass()).sum();
        let per_pass = started.elapsed().as_secs_f64() * 1000. / passes as f64;
        println!("{label}: {per_pass:.3} ms per pass, {} bytes", bytes / passes);
        per_pass
    };
    let full = time("with the journal", &|| g.snapshot().to_string().len());
    let light = time("by its stamp", &|| {
        std::hint::black_box(g.journal_stamp());
        g.snapshot_without_journal().to_string().len()
    });
    println!("{:.1}x less per idle pass", full / light);
    assert!(light < full);
}

#[test]
fn queue_message_enforces_contract_auth_delivered_retention_live_fallback_and_cleanup() {
    let mut g = graph();
    let edge = g.edges["t1/out>t2/in"].clone();
    let created_revision = edge["created_revision"].as_u64().unwrap();
    let request = |event_id: &str| {
        json!({
            "from": "t1",
            "from_port": "out",
            "to": "t2",
            "to_port": "in",
            "created_revision": created_revision,
            "event_id": event_id,
        })
    };

    // Enqueue a message with rich payload/content and sensitive metadata.
    g.nodes.get_mut("t1").unwrap()["transcript_path"] = json!("/tmp/private/rollout.jsonl");
    let sent = g
        .dispatch(
            1,
            "graph.emit",
            &json!({
                "output": "out",
                "text": "Hello <b>world</b>",
                "payload": {
                    "note": "visible",
                    "api_key": "secret-key",
                    "transcript_path": "/tmp/private/leak.jsonl",
                    "sessions": [{"id": "s1", "path": "/tmp/private/s1.jsonl", "checkpoint": {"byte_offset": 12}}]
                },
                "content": [{"type": "text", "text": "block body"}]
            }),
        )
        .unwrap();
    let id_t2 = sent["events"][0]["event_id"].as_str().unwrap().to_owned();
    let id_t3 = sent["events"][1]["event_id"].as_str().unwrap().to_owned();

    // Normal snapshots and graph.queue never carry message bodies or payloads.
    for snap in [g.snapshot(), g.dispatch(1, "graph.queue", &json!({})).unwrap()] {
        let serialized = snap.to_string();
        assert!(!serialized.contains("Hello <b>world</b>"));
        assert!(!serialized.contains("block body"));
        assert!(!serialized.contains("secret-key"));
    }

    // Reject extra fields (pending / selection), wrong source pane, wrong edge, wrong revision.
    let mut with_pending = request(&id_t2);
    with_pending["pending"] = json!(true);
    assert!(g.dispatch(1, "graph.queue.message", &with_pending).is_err());
    let mut with_selection = request(&id_t2);
    with_selection["selection"] = json!("all");
    assert!(g.dispatch(1, "graph.queue.message", &with_selection).is_err());
    assert!(g.dispatch(2, "graph.queue.message", &request(&id_t2)).is_err());
    assert!(g.dispatch(3, "graph.queue.message", &request(&id_t2)).is_err());
    assert!(g.dispatch(1, "graph.queue.message", &request(&id_t3)).is_err());
    let mut wrong_rev = request(&id_t2);
    wrong_rev["created_revision"] = json!(created_revision + 1);
    assert!(g.dispatch(1, "graph.queue.message", &wrong_rev).is_err());

    // Source pane reads pending message on demand without bumping notification_revision or stamp.
    let rev_before = g.notification_revision();
    let stamp_before = g.journal_stamp();
    let reply = g.dispatch(1, "graph.queue.message", &request(&id_t2)).unwrap();
    assert_eq!(g.notification_revision(), rev_before);
    assert_eq!(g.journal_stamp(), stamp_before);
    assert_eq!(reply["event_id"], id_t2);
    assert_eq!(reply["text"], "Hello <b>world</b>");
    assert_eq!(reply["payload"], json!({"note": "visible", "sessions": [{"id": "s1"}]}));
    assert_eq!(reply["content"], json!([{"type": "text", "text": "block body"}]));
    assert_eq!(reply["truncated"], false);
    assert_eq!(reply.as_object().unwrap().len(), 5);

    // Already-delivered entries stay inspectable after graph.ack removes them from live queue.
    g.dispatch(2, "graph.ack", &json!({"event_id": id_t2})).unwrap();
    assert!(g.queues["t2"].is_empty());
    let delivered = g.dispatch(1, "graph.queue.message", &request(&id_t2)).unwrap();
    assert_eq!(delivered, reply);

    // Deleting finished history cleans up its detail immediately.
    let mut del = edge.clone();
    del["pending"] = json!(false);
    del["event_ids"] = json!([id_t2]);
    g.dispatch(1, "graph.queue.delete", &del).unwrap();
    assert!(g.dispatch(1, "graph.queue.message", &request(&id_t2)).is_err());

    // Live queue fallback serves a pending event even after detail cache eviction.
    g.journal.set_detail_limits(512, 1, 3600.0);
    let fallback_sent = g
        .dispatch(
            1,
            "graph.send",
            &json!({"to": "t2", "text": "live fallback", "payload": {"token": "nope", "ok": true}}),
        )
        .unwrap();
    let fallback_id = fallback_sent["event_id"].as_str().unwrap().to_owned();
    assert_eq!(g.journal.detail_stats(), (0, 0), "overall byte cap prevented cache insert");
    let live = g.dispatch(1, "graph.queue.message", &request(&fallback_id)).unwrap();
    assert_eq!(live["text"], "live fallback");
    assert_eq!(live["payload"], json!({"ok": true}));
    assert_eq!(live["truncated"], false);

    // Deleting pending message removes it from both live queue and details.
    let mut del_pending = edge.clone();
    del_pending["pending"] = json!(true);
    del_pending["event_ids"] = json!([fallback_id]);
    g.dispatch(1, "graph.queue.delete", &del_pending).unwrap();
    assert!(g.dispatch(1, "graph.queue.message", &request(&fallback_id)).is_err());

    // Reconnecting the wire advances created_revision and invalidates old wire lookups.
    g.journal.set_detail_limits(4096, 65536, 3600.0);
    let old_sent = g.dispatch(1, "graph.send", &json!({"to": "t2", "text": "before reconnect"})).unwrap();
    let old_id = old_sent["event_id"].as_str().unwrap().to_owned();
    g.dispatch(2, "graph.ack", &json!({"event_id": old_id})).unwrap();
    g.dispatch(1, "graph.disconnect", &edge).unwrap();
    let reconnected = g
        .dispatch(
            1,
            "graph.connect",
            &json!({"from": "t1", "to": "t2", "from_port": "out", "to_port": "in"}),
        )
        .unwrap();
    let new_rev = reconnected["created_revision"].as_u64().unwrap();
    assert!(g.dispatch(1, "graph.queue.message", &request(&old_id)).is_err());
    let mut new_req = request(&old_id);
    new_req["created_revision"] = json!(new_rev);
    assert!(g.dispatch(1, "graph.queue.message", &new_req).is_err());
}

#[test]
fn hookless_codex_discovery_keeps_provider_home_and_launch_context_out_of_snapshots() {
    let mut graph = Graph::default();
    graph.add(1, "Sender".into());
    graph.add(2, "Receiver".into());
    let session_id = "11111111-2222-4333-8444-555555555555";
    graph.observe_agent(
        2,
        &json!({
            "provider": "codex",
            "pid": 4242,
            "session_id": session_id,
            "status": "idle",
            "provider_home": "/private/codex-home",
            "launch_context": {"proxy": "none"},
            "transcript_path": "/private/codex-home/sessions/rollout.jsonl"
        }),
    );
    assert_eq!(graph.nodes["t2"]["provider_home"], "/private/codex-home");
    for snap in [
        graph.snapshot(),
        graph.snapshot_without_journal(),
        graph.dispatch(1, "graph.list", &json!({})).unwrap(),
    ] {
        let node = snap["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["node"] == "t2")
            .unwrap();
        assert_eq!(node["provider"], "codex");
        assert_eq!(node["session_id"], session_id);
        assert_eq!(node["status"], "idle");
        assert_eq!(node["pid"], 4242);
        assert!(node.get("provider_home").is_none());
        assert!(node.get("launch_context").is_none());
        assert!(node.get("transcript_path").is_none());
    }
    let decoded = graffitty_protocol::graph::Snapshot::decode(graph.snapshot()).unwrap();
    let node = decoded.nodes.iter().find(|n| n.node == "t2").unwrap();
    assert_eq!(node.provider.as_deref(), Some("codex"));
    assert_eq!(node.session_id.as_deref(), Some(session_id));
    assert!(!node.extra.contains_key("provider_home"));
    assert!(!node.extra.contains_key("launch_context"));
}
