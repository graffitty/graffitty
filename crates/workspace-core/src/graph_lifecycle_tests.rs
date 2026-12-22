use super::*;

fn fixture(provider: &str) -> Graph {
    let mut graph = Graph::default();
    for id in [1, 2] {
        graph.add(id, "Agent".into());
        let transport = if provider == "antigravity" { "inbox" } else { "native" };
        graph.dispatch(id, "agent.event", &json!({"provider":provider,"event":"SessionStart","pid":id,"transport":transport,"session_id":format!("session-{id}")})).unwrap();
    }
    for output in ["waiting", "error", "turn_completed"] {
        graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","from_port":output})).unwrap();
    }
    graph
}

#[test]
fn codex_osc_clears_busy_without_emitting_a_turn_completion() {
    for state in ["idle", "done"] {
        let mut graph = fixture("codex");
        let prompt = json!({"provider":"codex","event":"UserPromptSubmit","prompt":"review"});
        let report = json!({"app":"codex","state":state});
        graph.dispatch(1, "agent.event", &prompt).unwrap();
        graph.observe_program_status(1, Some(&json!({"app":"cargo","state":"done"})));
        assert_eq!(graph.nodes["t1"]["status"], "busy");
        graph.observe_program_status(1, Some(&report));
        assert_eq!(graph.nodes["t1"]["status"], "idle");
        assert!(graph.queues.get("t2").is_none_or(Vec::is_empty));
        let stop = json!({"provider":"codex","event":"Stop","completion_id":"review","text":"Reviewed"});
        graph.dispatch(1, "agent.event", &stop).unwrap();
        graph.dispatch(1, "agent.event", &stop).unwrap();
        assert_eq!(graph.queues["t2"].len(), 1);
        assert_eq!(graph.queues["t2"][0]["source_port"], "turn_completed");

        graph.dispatch(1, "agent.event", &prompt).unwrap();
        graph.observe_program_status(1, Some(&report));
        assert_eq!(graph.nodes["t1"]["status"], "busy", "a cached report cannot end a new turn");
    }
}

#[test]
fn every_provider_has_ordered_distinct_lifecycle_ports() {
    for provider in ["claude", "codex", "pi", "opencode", "antigravity"] {
        let graph = fixture(provider);
        let outputs = ports(&graph.nodes["t1"], true);
        assert_eq!(outputs.iter().map(|p| string(p, "id")).collect::<Vec<_>>(),
            ["read", "send", "turn_completed", "waiting", "error"]);
        assert_eq!(outputs[2]["color"], "#7bd88f");
        assert_eq!(outputs[3]["color"], "#ffd47a");
        assert_eq!(outputs[4]["color"], "#ff6b6b");
        assert!(outputs[..3].iter().all(|p| p["color"] != outputs[3]["color"]));
    }
}

#[test]
fn waiting_is_transition_triggered_and_errors_are_not_completions() {
    for provider in ["claude", "codex", "pi", "opencode", "antigravity"] {
        let mut graph = fixture(provider);
        for event in ["PermissionRequest", "AwaitingInput", "PreToolUse", "AwaitingInput"] {
            graph.dispatch(1, "agent.event", &json!({"provider":provider,"event":event})).unwrap();
        }
        assert_eq!(graph.queues["t2"].len(), 2);
        assert!(graph.queues["t2"].iter().all(|e| e["source_port"] == "waiting" && e["kind"] == "agent.waiting"));
        let failure = json!({"provider":provider,"event":"Stop","completion_id":"failed-turn","text":"API rate limit reached","outcome":"error"});
        graph.dispatch(1, "agent.event", &failure).unwrap();
        graph.dispatch(1, "agent.event", &failure).unwrap();
        assert_eq!(graph.queues["t2"].len(), 3);
        assert_eq!(graph.queues["t2"][2]["source_port"], "error");
        assert_eq!(graph.queues["t2"][2]["text"], "API rate limit reached");
        graph.dispatch(1, "agent.event", &json!({"provider":provider,"event":"Stop","outcome":"interrupted","completion_id":"interrupt","text":"partial answer"})).unwrap();
        assert_eq!(graph.queues["t2"].len(), 3, "a user interrupt notifies no output");
        assert_eq!(graph.nodes["t1"]["status"], "idle");
        assert!(graph.dispatch(1, "graph.emit", &json!({"output":"error","payload":"fake failure"})).is_err());
    }
}

#[test]
fn unsuccessful_idle_hooks_clear_attention_before_advancing_revision() {
    for (event, outcome) in [("Error", "error"), ("Stop", "error"), ("Stop", "interrupted")] {
        for previous in ["UserPromptSubmit", "AwaitingInput"] {
            let mut graph = fixture("claude");
            graph.dispatch(1, "agent.event", &json!({"provider":"claude","event":previous})).unwrap();
            let before = graph.nodes["t1"]["activity_revision"].as_u64().unwrap();
            let hook = json!({"provider":"claude","event":event,"outcome":outcome});
            graph.dispatch(1, "agent.event", &hook).unwrap();
            let node = &graph.nodes["t1"];
            assert_eq!(node["status"], "idle");
            assert!(node["attention"].is_null(), "{previous} -> {hook}");
            assert_eq!(node["activity_revision"], before + 1);
            graph.dispatch(1, "agent.event", &hook).unwrap();
            assert_eq!(graph.nodes["t1"]["activity_revision"], before + 1);
        }
    }
}

#[test]
fn lifecycle_messages_obey_connection_permissions_and_revocation() {
    let mut graph = fixture("claude");
    graph.dispatch(1, "graph.disconnect", &json!({"from":"t1","to":"t2","from_port":"turn_completed","to_port":"in"})).unwrap();
    assert!(!graph.can_read("t1", "t2"));
    graph.dispatch(1, "agent.event", &json!({"provider":"claude","event":"AwaitingInput"})).unwrap();
    let event = graph.queues["t2"][0].clone();
    assert!(graph.allowed(&event));
    graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","from_port":"waiting","muted":true})).unwrap();
    assert!(!graph.allowed(&event));
    assert!(graph.queues["t2"].is_empty());
    for name in ["PreToolUse", "AwaitingInput"] {
        graph.dispatch(1, "agent.event", &json!({"provider":"claude","event":name})).unwrap();
    }
    assert!(graph.queues["t2"].is_empty());
}

#[test]
fn first_codex_failure_after_empty_baseline_is_delivered() {
    let mut graph = fixture("codex");
    let mut state = json!({"provider":"codex","pid":1,"session_id":"session-1","status":"idle","observed_turn":null});
    graph.observe_agent(1, &state);
    state["observed_turn"] = json!({"id":"first","status":"failed","error":{"message":"API unavailable"}});
    graph.observe_agent(1, &state);
    assert_eq!(graph.queues["t2"].len(), 1);
    assert_eq!(graph.queues["t2"][0]["source_port"], "error");
}

#[test]
fn codex_discovery_uses_new_failed_turns_not_historical_errors_or_interrupts() {
    let mut graph = fixture("codex");
    let mut state = json!({"provider":"codex","pid":1,"session_id":"session-1","status":"idle",
        "observed_turn":{"id":"old","status":"failed","error":{"message":"Old error"}}});
    graph.observe_agent(1, &state);
    assert!(graph.queues.values().all(Vec::is_empty));
    state["observed_turn"] = json!({"id":"interrupted","status":"interrupted"});
    graph.observe_agent(1, &state);
    assert!(graph.queues.values().all(Vec::is_empty));
    state["observed_turn"] = json!({"id":"new","status":"failed","error":{"message":"Quota exceeded"}});
    graph.observe_agent(1, &state);
    graph.observe_agent(1, &state);
    assert_eq!(graph.queues["t2"].len(), 1);
    assert_eq!(graph.queues["t2"][0]["source_port"], "error");
    assert_eq!(graph.queues["t2"][0]["text"], "Quota exceeded");
    state["status"] = json!("waiting");
    graph.observe_agent(1, &state);
    graph.observe_agent(1, &state);
    assert_eq!(graph.queues["t2"].len(), 2);
    assert_eq!(graph.queues["t2"][1]["source_port"], "waiting");
}

#[test]
fn background_session_speaks_only_for_its_own_pane() {
    let mut graph = fixture("claude");
    // The daemon was started from pane 1, so pane 2's forked conversation
    // reports through pane 1 as well.
    let event = |name: &str, session: &str, parent: &str| json!({"provider":"claude","event":name,"session_id":session,"detached":true,"parent_session_id":parent});
    assert!(graph.dispatch(1, "agent.event", &event("UserPromptSubmit", "fork-of-2", "session-2")).is_err());
    assert_eq!(graph.nodes["t1"]["session_id"], "session-1");
    assert_eq!(graph.nodes["t1"]["status"], "idle", "Another pane's conversation leaves this agent's status alone");
    // Pane 1's own conversation moves to the daemon and keeps speaking for it.
    graph.dispatch(1, "agent.event", &event("SessionStart", "fork-of-1", "session-1")).unwrap();
    assert_eq!(graph.nodes["t1"]["session_id"], "fork-of-1");
    graph.dispatch(1, "agent.event", &event("UserPromptSubmit", "fork-of-1", "session-1")).unwrap();
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    assert!(graph.dispatch(1, "agent.event", &event("Stop", "fork-of-2", "session-2")).is_err());
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    // A pane with no conversation yet takes the first one that reports.
    graph.add(3, "Agent".into());
    graph.dispatch(3, "agent.event", &json!({"provider":"claude","event":"SessionStart","pid":3,"session_id":"fresh","detached":true,"parent_session_id":null})).unwrap();
    assert_eq!(graph.nodes["t3"]["session_id"], "fresh");
}


#[test]
fn integrated_codex_quota_failure_and_retry_update_status_and_wires_once() {
    let mut graph = fixture("codex");
    let prompt = json!({"provider":"codex","event":"UserPromptSubmit","integrated":true});
    let mut scan = json!({"provider":"codex","pid":1,"session_id":"session-1","status":"busy",
        "observed_turn":{"id":"turn-a","status":"inProgress"}});
    graph.dispatch(1, "agent.event", &prompt).unwrap();
    graph.observe_agent(1, &scan);
    scan["status"] = json!("idle");
    scan["observed_turn"] = json!({"id":"turn-a","status":"failed","error":{"message":"Quota exceeded"}});
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["status"], "idle");
    assert!(graph.nodes["t1"]["attention"].is_null());
    graph.dispatch(1, "agent.event", &prompt).unwrap();
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["status"], "busy", "a repeated failed poll cannot undo retry");
    scan["status"] = json!("busy");
    scan["observed_turn"] = json!({"id":"turn-c","status":"inProgress"});
    scan["turn_outcomes"] = json!([{"id":"turn-b","status":"failed","error":{"message":"Retry failed"}}]);
    graph.observe_agent(1, &scan);
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    graph.dispatch(1, "agent.event", &json!({"provider":"codex","event":"Stop","completion_id":"turn-c","text":"Done"})).unwrap();
    assert_eq!(graph.nodes["t1"]["attention"]["kind"], "completed");
    let events = &graph.queues["t2"];
    assert_eq!(events.iter().map(|e| string(e, "source_port")).collect::<Vec<_>>(), ["error","error","turn_completed"]);
    assert_eq!(events[0]["payload"]["turn_id"], "turn-a");
    assert_eq!(events[1]["payload"]["turn_id"], "turn-b");
}

#[test]
fn discovery_only_failure_clears_completion_and_retry_returns_to_work() {
    let mut graph = fixture("codex");
    let mut scan = json!({"provider":"codex","pid":1,"session_id":"session-1","status":"busy",
        "observed_turn":{"id":"first","status":"inProgress"}});
    graph.observe_agent(1, &scan);
    scan["status"] = json!("idle");
    scan["observed_turn"]["status"] = json!("failed");
    graph.observe_agent(1, &scan);
    assert!(graph.nodes["t1"]["attention"].is_null());
    scan["status"] = json!("busy");
    scan["observed_turn"] = json!({"id":"retry","status":"inProgress"});
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    scan["status"] = json!("idle");
    scan["observed_turn"]["status"] = json!("completed");
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["attention"]["kind"], "completed");
    assert_eq!(graph.queues["t2"].len(), 1);
    assert_eq!(graph.queues["t2"][0]["source_port"], "error");
}

#[test]
fn claude_login_prompt_and_hook_emit_one_waiting_event_in_either_order() {
    let blocked = json!({"app":"claude-code","state":"blocked","msg":"Login expired"});
    let hook = json!({"provider":"claude","event":"AwaitingInput","outcome":"error","text":"Login expired"});
    for osc_first in [false, true] {
        let mut graph = fixture("claude");
        for turn in 1..=2 {
            graph.dispatch(1, "agent.event", &json!({"provider":"claude","event":"UserPromptSubmit","integrated":true})).unwrap();
            graph.observe_program_status(1, Some(&json!({"app":"claude-code","state":"working"})));
            if osc_first { graph.observe_program_status(1, Some(&blocked)); }
            graph.dispatch(1, "agent.event", &hook).unwrap();
            graph.observe_program_status(1, Some(&blocked));
            graph.observe_agent(1, &json!({"provider":"claude","pid":1,"session_id":"session-1","status":"busy"}));
            assert_eq!(graph.nodes["t1"]["status"], "waiting");
            assert_eq!(graph.nodes["t1"]["attention"]["kind"], "waiting");
            assert_eq!(graph.queues["t2"].iter().filter(|e| e["source_port"] == "waiting").count(), turn);
            assert_eq!(graph.queues["t2"].iter().filter(|e| e["source_port"] == "error").count(), turn);
        }
    }
}


#[test]
fn codex_prompt_id_keeps_a_newer_hook_busy_during_an_older_failure_poll() {
    let mut graph = fixture("codex");
    let prompt = |id| json!({"provider":"codex","event":"UserPromptSubmit","integrated":true,"turn_id":id});
    graph.dispatch(1, "agent.event", &prompt("a")).unwrap();
    let mut scan = json!({"provider":"codex","session_id":"session-1","pid":1,"status":"busy",
        "observed_turn":{"id":"a","status":"inProgress"}});
    graph.observe_agent(1, &scan);
    graph.dispatch(1, "agent.event", &prompt("b")).unwrap();
    scan["status"] = json!("idle");
    scan["observed_turn"]["status"] = json!("failed");
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    assert_eq!(graph.queues["t2"][0]["payload"]["turn_id"], "a");
    scan["observed_turn"]["id"] = json!("b");
    graph.observe_agent(1, &scan);
    assert_eq!(graph.nodes["t1"]["status"], "idle");
    assert_eq!(graph.queues["t2"].len(), 2);
}

#[test]
fn delayed_codex_failures_charge_the_routed_turn_even_after_a_retry() {
    let mut graph = fixture("codex");
    graph.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t1","send":true})).unwrap();
    let prompt = |graph: &mut Graph, turn: &str| {
        let sent = graph.dispatch(2, "graph.send", &json!({"to":"t1","text":"request"})).unwrap();
        let run = string(&sent, "run_id").to_owned();
        let text = format!("[Graffitty message from t2; event accepted; run {run}]\nrequest");
        graph.dispatch(1, "agent.event", &json!({"provider":"codex","event":"UserPromptSubmit",
            "turn_id":turn,"prompt":text,"integrated":true})).unwrap();
        run
    };
    let a = prompt(&mut graph, "a");
    let mut scan = json!({"provider":"codex","session_id":"session-1","pid":1,"status":"busy",
        "observed_turn":{"id":"a","status":"inProgress"}});
    graph.observe_agent(1, &scan);
    let b = prompt(&mut graph, "b");
    scan["observed_turn"] = json!({"id":"b","status":"inProgress"});
    scan["turn_outcomes"] = json!([{"id":"a","status":"failed","error":{"message":"failed A"}}, {"id":"unrouted","status":"failed","error":{"message":"manual turn"}}]);
    graph.observe_agent(1, &scan);
    assert_eq!(graph.queues["t2"][0]["run_id"], a);
    assert_eq!(graph.queues["t2"][0]["payload"]["turn_id"], "a");
    assert_ne!(graph.queues["t2"][1]["run_id"], a);
    assert_ne!(graph.queues["t2"][1]["run_id"], b);
    assert_eq!((graph.runs[&a], graph.runs[&b]), (2, 1));
    scan["observed_turn"]["status"] = json!("failed");
    scan["status"] = json!("idle");
    scan["turn_outcomes"] = json!([]);
    graph.observe_agent(1, &scan);
    assert_eq!(graph.queues["t2"][2]["run_id"], b);
    assert_eq!((graph.runs[&a], graph.runs[&b]), (2, 2));
}

fn agy_event(graph: &mut Graph, id: u64, event: &str, fields: Value) -> Result<Value> {
    let mut params = json!({"provider":"antigravity","event":event,"session_id":format!("session-{id}")});
    params.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    graph.dispatch(id, "agent.event", &params)
}

#[test]
fn antigravity_start_requires_an_explicit_session_and_inbox() {
    let mut graph = Graph::default();
    graph.add(1, "Agent".into());
    for fields in [json!({}), json!({"transport":"native"}), json!({"transport":"inbox","session_id":null}),
        json!({"transport":"inbox","session_id":""}), json!({"transport":"inbox","kind":"custom"})] {
        assert!(agy_event(&mut graph, 1, "SessionStart", fields.clone()).is_err(), "{fields}");
        assert_eq!(graph.nodes["t1"]["provider"], "shell");
    }
    let reply = agy_event(&mut graph, 1, "SessionStart", json!({"transport":"inbox","pid":1})).unwrap();
    assert_eq!(reply["transport"], "inbox");
    assert_eq!(graph.nodes["t1"]["kind"], "agent");
    assert_eq!(graph.nodes["t1"]["status"], "idle");
}

#[test]
fn antigravity_acks_a_message_and_completes_its_run_with_the_exact_response() {
    let mut graph = fixture("antigravity");
    graph.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t1","send":true})).unwrap();
    let sent = graph.dispatch(2, "graph.send", &json!({"to":"t1","text":"review"})).unwrap();
    let inbox = graph.dispatch(1, "graph.inbox", &json!({})).unwrap();
    let event = &inbox["events"][0];
    assert_eq!(event["event_id"], sent["event_id"]);
    assert_eq!(event["source_agent"], "Antigravity");
    let prompt = json!({"prompt":message_prompt(event)});
    agy_event(&mut graph, 1, "UserPromptSubmit", prompt.clone()).unwrap();
    assert_eq!(graph.nodes["t1"]["status"], "busy");
    assert_eq!(graph.nodes["t1"]["run_id"], sent["run_id"]);
    assert_eq!(graph.queues["t1"].len(), 1, "only the wrapper's ack removes the message");
    graph.dispatch(1, "graph.ack", &json!({"event_id":event["event_id"]})).unwrap();
    assert!(graph.queues["t1"].is_empty());

    let response = "  Reviewed.\n\n```rust\nlet x = 1;\n```\n";
    let stop = json!({"text":response,"completion_id":"turn-1","outcome":"completed"});
    for _ in 0..2 { agy_event(&mut graph, 1, "Stop", stop.clone()).unwrap(); }
    assert_eq!(graph.nodes["t1"]["status"], "idle");
    assert_eq!(graph.nodes["t1"]["attention"]["kind"], "completed");
    assert_eq!(graph.queues["t2"].len(), 1, "a repeated Stop is one completion");
    let done = &graph.queues["t2"][0];
    assert_eq!((&done["type"], &done["text"], &done["run_id"]),
        (&json!("turn.completed"), &json!(response), &sent["run_id"]));
    assert_eq!(done["sessions"][0]["provider"], "antigravity");
    assert_eq!(done["sessions"][0]["id"], "session-1");

    // The same reply to a new prompt is a new turn.
    agy_event(&mut graph, 1, "UserPromptSubmit", json!({"prompt":"again"})).unwrap();
    agy_event(&mut graph, 1, "Stop", json!({"text":response,"completion_id":"turn-2"})).unwrap();
    assert_eq!(graph.queues["t2"].len(), 2);
    assert_ne!(graph.queues["t2"][1]["run_id"], sent["run_id"]);
}

#[test]
fn antigravity_osc_status_joins_hooks_without_duplicate_outputs() {
    let mut graph = fixture("antigravity");
    let report = |state| json!({"app":"antigravity","state":state});
    agy_event(&mut graph, 1, "UserPromptSubmit", json!({"prompt":"go"})).unwrap();
    graph.observe_program_status(1, Some(&report("working")));
    graph.observe_program_status(1, Some(&report("blocked")));
    assert_eq!(graph.nodes["t1"]["status"], "waiting");
    agy_event(&mut graph, 1, "PermissionRequest", json!({})).unwrap();
    assert_eq!(graph.queues["t2"].len(), 1);
    assert_eq!(graph.queues["t2"][0]["source_port"], "waiting");
    graph.observe_program_status(1, Some(&report("working")));
    // The program can report idle just before the wrapper sends the response.
    graph.observe_program_status(1, Some(&report("idle")));
    assert_eq!(graph.nodes["t1"]["status"], "idle");
    assert_eq!(graph.queues["t2"].len(), 1, "a status report has no response to deliver");
    agy_event(&mut graph, 1, "Stop", json!({"text":"done","completion_id":"turn-1"})).unwrap();
    assert_eq!(graph.queues["t2"].len(), 2);
    assert_eq!(graph.queues["t2"][1]["source_port"], "turn_completed");
}

#[test]
fn antigravity_registration_survives_scans_and_rejects_other_conversations() {
    let mut graph = fixture("antigravity");
    graph.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t1","send":true})).unwrap();
    graph.dispatch(2, "graph.send", &json!({"to":"t1","text":"queued"})).unwrap();
    for scan in [json!({"provider":"shell","status":"unintegrated"}), json!({"status":"offline"}),
        json!({"provider":"antigravity","pid":1,"status":"unknown"})] {
        graph.observe_agent(1, &scan);
        assert_eq!(graph.nodes["t1"]["transport"], "inbox");
        assert_eq!(graph.nodes["t1"]["status"], "idle");
    }
    // The shared server keeps the environment of the pane that started it.
    assert!(agy_event(&mut graph, 1, "Stop",
        json!({"session_id":"elsewhere","detached":true,"text":"not ours"})).is_err());
    assert_eq!(graph.nodes["t1"]["session_id"], "session-1");
    // Registering again after a lost reply keeps the queue; a new conversation clears it.
    let start = json!({"transport":"inbox","pid":1});
    agy_event(&mut graph, 1, "SessionStart", start.clone()).unwrap();
    assert_eq!(graph.queues["t1"].len(), 1);
    agy_event(&mut graph, 1, "SessionStart", json!({"transport":"inbox","pid":1,"session_id":"next"})).unwrap();
    assert!(graph.queues.get("t1").is_none_or(Vec::is_empty));
    agy_event(&mut graph, 1, "SessionEnd", json!({"session_id":"next"})).unwrap();
    assert_eq!(graph.nodes["t1"]["status"], "offline");
}
