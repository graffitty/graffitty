//! Native queue worker results retain the original event, receiver and provider target.
mod recovery;
pub(crate) use recovery::{Saved, restore, save};
use crate::{graph::Graph, pane_address};
use graffitty_protocol::{CodexCancelOutcome, CodexQueueStatus};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub(super) struct Submission {
    pub record: Value,
    pub cancelling: bool,
    process_ended: bool,
    retry_at: Option<Instant>,
    retry_delay: Duration,
}

type Pending = HashMap<String, Submission>;

const CAPACITY: usize = 1024;
pub(super) fn has_capacity(pending: &Pending) -> bool { pending.len() < CAPACITY }

/// Reserve room for each worker that may put a message in an embedded TUI.
/// The worker learns the final route only after verifying the owning process.
pub(super) fn queue_room<'a>(pending: &Pending, active: impl Iterator<Item = &'a Value>) -> bool {
    pending.len() + active.filter(|r| r["allow_queue"] == true).count() < CAPACITY
}

pub(super) fn prompt_started(submission: &Submission, id: u64, params: &Value) -> bool {
    let record = &submission.record;
    let target = &record["target"];
    let Some(prompt) = params["prompt"].as_str() else { return false; };
    let matches = record["prompt_hash"].as_str().map_or_else(
        || record["text"] == prompt,
        |hash| blake3::hash(prompt.as_bytes()).to_hex().as_str() == hash,
    );
    record["id"] == id && matches
        && params["session_id"].is_string() && params["session_id"] == target["session_id"]
        && ["pid", "started"].iter().all(|field| params[*field].is_null() || params[*field] == target[*field])
}

pub(super) fn move_record(record: &mut Value, source: &str, target: &str, moved: &HashSet<u64>) {
    if record["workspace"] == source && record["id"].as_u64().is_some_and(|id| moved.contains(&id)) {
        record["workspace"] = json!(target);
    }
}

pub(super) fn allowed(graph: &Graph, record: &Value) -> bool {
    let event = &record["event"];
    !graph.cancellation_requested(event["event_id"].as_str().unwrap_or("")) && event["target"].as_str().is_some_and(|key| graph.nodes.contains_key(key)
        && record["inbox_generation"] == graph.inbox_generation(key)) && graph.allowed(event)
}

pub(super) fn cancellations(pending: &mut Pending, graphs: &HashMap<String, Graph>) -> Vec<(String, Value)> {
    cancellations_at(pending, graphs, Instant::now())
}

fn cancellations_at(pending: &mut Pending, graphs: &HashMap<String, Graph>, now: Instant) -> Vec<(String, Value)> {
    let mut revoked = Vec::new();
    pending.retain(|id, submission| {
        if submission.cancelling || submission.retry_at.is_some_and(|deadline| now < deadline) { return true; }
        let record = &submission.record;
        if submission.retry_at.is_none() && let Some(graph) = graphs.get(record["workspace"].as_str().unwrap_or(""))
            && allowed(graph, record) {
            return graph.native_pending(id);
        }
        revoked.push((id.clone(), record.clone()));
        true
    });
    revoked
}

/// A rejected add has no native submission to cancel. Leave the original
/// event in Graffitty, where it can still be revoked before the next attempt.
pub(super) fn defer_submit(graphs: &mut HashMap<String, Graph>, record: &Value, result: &Value) -> Option<Duration> {
    if result["threadNotStarted"] == true { return Some(Duration::from_secs(2)); }
    if result["queueFull"] != true { return None; }
    let graph = graphs.get_mut(record["workspace"].as_str()?)?;
    if !allowed(graph, record) { return None; }
    graph.queued_status(&record["event"], "waiting: Codex queue full");
    Some(Duration::from_secs(10))
}

pub(super) fn finish_submit(pending: &mut Pending, graphs: &mut HashMap<String, Graph>,
    mut record: Value, result: &Value) {
    let id = record["id"].as_u64().unwrap_or(0);
    let event_id = record["event"]["event_id"].clone();
    let graph = graphs.get_mut(record["workspace"].as_str().unwrap_or(""));
    let authorized = graph.filter(|g| allowed(g, &record)
        && g.queues.get(&pane_address(id)).is_some_and(|q| q.iter().any(|e| e["event_id"] == event_id)));
    let revoked = authorized.is_none();
    let submission = result["queuedSubmission"]["id"].as_str();
    let uncertain = result["acceptanceUnconfirmed"] == true;
    // Direct delivery (turn/steer or turn/start) never enters Codex's queue,
    // so there is nothing to poll or recall. A turn ID confirms acceptance.
    // Without one (or with an unconfirmed reply) it may have been accepted:
    // it is acknowledged as unconfirmed and never sent again.
    let direct_only = record["allow_queue"] == false && record["target"]["provider"] == "codex";
    if (result["direct"] == true || (direct_only && uncertain)) && result.get("error").is_none() {
        let accepted = !uncertain && result["turnId"].as_str().is_some_and(|turn| !turn.is_empty());
        // Acknowledge once. Revoked while the send ran: it still leaves
        // Graffitty's queue, as Codex may already have it.
        let status = match (accepted, revoked) {
            (true, false) => "delivered to Codex",
            (true, true) => "already delivered to Codex; cannot recall",
            (false, _) => "delivery unconfirmed",
        };
        if let Some(graph) = graphs.get_mut(record["workspace"].as_str().unwrap_or(""))
            && graph.dispatch(id, "graph.ack", &json!({"event_id":event_id,"status":status})).is_err()
        {
            graph.update_delivery(&record["event"], status, false);
        }
        return;
    }
    if submission.is_some() || uncertain {
        // Even a late acceptance of a revoked event needs its original target for cancellation.
        record["submission_id"] = json!(submission);
        // Owner snapshots run repeatedly while the same message waits.
        if let Some(text) = record["text"].as_str() {
            record["prompt_hash"] = json!(blake3::hash(text.as_bytes()).to_hex().as_str());
        }
        pending.insert(event_id.as_str().unwrap_or("").to_owned(), Submission {
            record, cancelling: false, process_ended: false, retry_at: revoked.then(Instant::now), retry_delay: Duration::from_secs(1),
        });
    }
    if let Some(graph) = authorized {
        let status = if result.get("error").is_some() {
            format!("failed: {}", result["error"]["message"].as_str().unwrap_or("delivery failed"))
        } else if uncertain { "queue acceptance unconfirmed".into() } else if submission.is_some() { "queued in Codex".into() } else { "submitted".into() };
        let _ = graph.dispatch(id, "graph.ack", &json!({"event_id":event_id,"status":status}));
    }
}

pub(super) fn finish_poll(pending: &mut Pending, graphs: &mut HashMap<String, Graph>,
    context: &Value, result: &Value) {
    let Ok(status) = serde_json::from_value::<CodexQueueStatus>(result.clone()) else { return; };
    if result.get("error").is_some() { return; }
    for sampled in context["records"].as_array().into_iter().flatten() {
        let Some(id) = sampled["event"]["event_id"].as_str() else { continue; };
        let Some(submission) = pending.get_mut(id) else { continue; };
        let current = &mut submission.record;
        if current["submission_id"] != sampled["submission_id"] { continue; }
        // An earlier queue poll may finish while the delete RPC is still
        // running. Its process observation cannot settle the provider's reply.
        if submission.cancelling {
            if status == CodexQueueStatus::ProcessEnded { submission.process_ended = true; }
            continue;
        }
        let graph = graphs.get_mut(current["workspace"].as_str().unwrap_or(""));
        let final_status = match &status {
            CodexQueueStatus::Listed { submissions } => {
                if submission.retry_at.is_some() { continue; }
                let Some(g) = graph.filter(|g| allowed(g, current)) else { continue; };
                if let Some(provider_id) = submissions.get(id) {
                    if current["submission_id"].is_null() {
                        current["submission_id"] = json!(provider_id);
                        g.update_delivery(&current["event"], "queued in Codex", true);
                    }
                    continue;
                }
                let status = if current["submission_id"].is_null() { "delivery unconfirmed" } else { "left Codex queue" };
                g.update_delivery(&current["event"], status, false);
                pending.remove(id);
                continue;
            }
            CodexQueueStatus::ProcessEnded if submission.retry_at.is_some()
                || !graph.as_deref().is_some_and(|g| allowed(g, current)) =>
                "cancellation unconfirmed: original Codex process ended",
            CodexQueueStatus::ProcessEnded => "delivery unconfirmed: original Codex process ended",
        };
        if let Some(graph) = graph { graph.update_delivery(&current["event"], final_status, false); }
        pending.remove(id);
    }
}

pub(super) fn finish_cancel(pending: &mut Pending, graphs: &mut HashMap<String, Graph>, record: &Value, result: &Value) {
    let Some(id) = record["event"]["event_id"].as_str() else { return; };
    let Some(submission) = pending.get_mut(id) else { return; };
    if submission.record["submission_id"] != record["submission_id"] { return; }
    let graph = graphs.get_mut(submission.record["workspace"].as_str().unwrap_or(""));
    let outcome = serde_json::from_value::<CodexCancelOutcome>(result.clone()).ok()
        .filter(|_| result.get("error").is_none())
        .or_else(|| submission.process_ended.then_some(CodexCancelOutcome::ProcessEnded));
    let status = match outcome {
        Some(CodexCancelOutcome::Deleted) => "cancelled in Codex".to_owned(),
        Some(CodexCancelOutcome::Absent) => "already left Codex queue; cannot recall".to_owned(),
        Some(CodexCancelOutcome::ProcessEnded) => "cancellation unconfirmed: original Codex process ended".to_owned(),
        None => {
            submission.cancelling = false;
            submission.retry_at = Some(Instant::now() + submission.retry_delay);
            submission.retry_delay = (submission.retry_delay * 2).min(Duration::from_secs(30));
            format!("cancellation pending: {}", result["error"]["message"].as_str().unwrap_or("unconfirmed queue response"))
        }
    };
    if let Some(graph) = graph { graph.update_delivery(&record["event"], &status, outcome.is_none()); }
    if outcome.is_some() { pending.remove(id); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two Codex agents, t1 -> t2 with Send, and `texts` queued for t2.
    fn direct_fixture(texts: &[&str]) -> (HashMap<String, Graph>, Value, Value) {
        let mut graph = Graph::default();
        for id in [1, 2] {
            graph.add(id, "Agent".into());
            graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id,"session_id":format!("s{id}")})).unwrap();
        }
        let wire = graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
        for text in texts { graph.dispatch(1, "graph.send", &json!({"to":"t2","text":text})).unwrap(); }
        let event = graph.queues["t2"][0].clone();
        let record = json!({"workspace":"one","id":2,"target":graph.nodes["t2"],"event":event,
            "inbox_generation":graph.inbox_generation("t2"),"text":graph.delivery_prompt(&event)});
        (HashMap::from([("one".into(), graph)]), record, wire)
    }

    fn journal_status(graphs: &HashMap<String, Graph>, event_id: &Value) -> Value {
        let journal = graphs["one"].snapshot()["journal"].clone();
        journal["events"].as_array().unwrap().iter().find(|row| row["event_id"] == *event_id).unwrap()["status"].clone()
    }

    #[test]
    fn embedded_workers_reserve_capacity_and_direct_only_timeouts_never_enter_the_queue() {
        let mut pending = Pending::new();
        let active = json!({"allow_queue":true});
        let direct = json!({"allow_queue":false});
        assert!(queue_room(&pending, std::iter::repeat_n(&active, CAPACITY - 1).chain([&direct])));
        assert!(!queue_room(&pending, std::iter::repeat_n(&active, CAPACITY)));
        let (mut graphs, mut record, _) = direct_fixture(&["lost reply"]);
        record["allow_queue"] = json!(false);
        let id = record["event"]["event_id"].clone();
        assert!(save(&pending, &graphs, std::iter::once(&record)).is_empty());
        finish_submit(&mut pending, &mut graphs, record, &json!({"acceptanceUnconfirmed":true}));
        assert!(pending.is_empty());
        assert_eq!(journal_status(&graphs, &id), "delivery unconfirmed");
    }

    #[test]
    fn a_confirmed_direct_turn_is_acknowledged_once_and_never_tracked() {
        let (mut graphs, record, _) = direct_fixture(&["first", "next"]);
        let event_id = record["event"]["event_id"].clone();
        // Even with the reconciliation table full, a direct send adds nothing to it.
        let mut pending: Pending = (0..CAPACITY).map(|index| (format!("old-{index}"), Submission {
            record: json!({}), cancelling: false, process_ended: false, retry_at: None, retry_delay: Duration::from_secs(1),
        })).collect();
        let reply = json!({"direct":true,"turnId":"turn-7"});
        assert_eq!(defer_submit(&mut graphs, &record, &reply), None);
        finish_submit(&mut pending, &mut graphs, record.clone(), &reply);
        assert_eq!(pending.len(), CAPACITY);
        assert!(!pending.contains_key(event_id.as_str().unwrap()));
        assert!(!graphs["one"].native_pending(event_id.as_str().unwrap()));
        assert_eq!(graphs["one"].queues["t2"].len(), 1, "it left Graffitty's queue");
        assert_eq!(graphs["one"].queues["t2"][0]["text"], "next");
        assert_eq!(journal_status(&graphs, &event_id), "delivered to Codex");
        let receipts = |graphs: &HashMap<String, Graph>| graphs["one"].receipts.iter().filter(|r| r["event_id"] == event_id).count();
        assert_eq!(receipts(&graphs), 1);
        // A repeated result for the same send acknowledges nothing again.
        finish_submit(&mut pending, &mut graphs, record, &reply);
        assert_eq!(receipts(&graphs), 1);
        assert_eq!(graphs["one"].queues["t2"].len(), 1);
    }

    #[test]
    fn an_unconfirmed_direct_send_is_never_resubmitted() {
        for reply in [
            json!({"direct":true,"acceptanceUnconfirmed":true}),
            json!({"direct":true}),
            json!({"direct":true,"turnId":""}),
        ] {
            let (mut graphs, record, _) = direct_fixture(&["only"]);
            let event_id = record["event"]["event_id"].clone();
            let mut pending = HashMap::new();
            assert_eq!(defer_submit(&mut graphs, &record, &reply), None, "{reply}");
            finish_submit(&mut pending, &mut graphs, record, &reply);
            assert!(pending.is_empty(), "{reply}: no queue to poll or recall");
            assert!(graphs["one"].queues["t2"].is_empty(), "{reply}: not sent again");
            assert_eq!(journal_status(&graphs, &event_id), "delivery unconfirmed", "{reply}");
            assert!(cancellations(&mut pending, &graphs).is_empty());
        }
        // An explicit rejection fails once, as before.
        let (mut graphs, record, _) = direct_fixture(&["only"]);
        let event_id = record["event"]["event_id"].clone();
        let mut pending = HashMap::new();
        finish_submit(&mut pending, &mut graphs, record, &json!({"direct":true,"error":{"message":"turn rejected"}}));
        assert!(pending.is_empty() && graphs["one"].queues["t2"].is_empty());
        assert_eq!(journal_status(&graphs, &event_id), "failed: turn rejected");
    }

    #[test]
    fn a_direct_turn_accepted_after_revocation_leaves_the_queue_and_needs_no_cancel() {
        let (mut graphs, record, wire) = direct_fixture(&["late"]);
        let event_id = record["event"]["event_id"].clone();
        let mut muted = wire;
        muted["muted"] = json!(true);
        graphs.get_mut("one").unwrap().dispatch(1, "graph.connect", &muted).unwrap();
        assert!(!allowed(&graphs["one"], &record));
        let mut pending = HashMap::new();
        finish_submit(&mut pending, &mut graphs, record, &json!({"direct":true,"turnId":"turn-9"}));
        assert!(pending.is_empty() && cancellations(&mut pending, &graphs).is_empty());
        assert!(graphs["one"].queues.get("t2").is_none_or(|queue| queue.is_empty()), "unmuting cannot send it twice");
        assert_eq!(journal_status(&graphs, &event_id), "already delivered to Codex; cannot recall");
    }

    #[test]
    fn full_codex_queue_keeps_the_original_head_until_accepted() {
        let mut graph = Graph::default();
        for id in [1, 2] {
            graph.add(id, "Agent".into());
            graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id})).unwrap();
        }
        graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
        for text in ["first", "next"] { graph.dispatch(1, "graph.send", &json!({"to":"t2","text":text})).unwrap(); }
        let event = graph.queues["t2"][0].clone();
        let record = json!({"workspace":"one","id":2,"event":event,"inbox_generation":graph.inbox_generation("t2")});
        let mut graphs = HashMap::from([("one".into(), graph)]);
        for _ in 0..2 {
            assert_eq!(defer_submit(&mut graphs, &record, &json!({"queueFull":true})), Some(Duration::from_secs(10)));
            assert_eq!(graphs["one"].queues["t2"][0], event);
            let journal = graphs.get_mut("one").unwrap().dispatch(2, "graph.queue", &json!({})).unwrap();
            let row = journal["events"].as_array().unwrap().iter().find(|r| r["event_id"] == event["event_id"]).unwrap();
            assert_eq!(row["status"], "waiting: Codex queue full");
            assert_eq!(row["pending"], true);
        }
        assert_eq!(defer_submit(&mut graphs, &record, &json!({"acceptanceUnconfirmed":true})), None);
        let mut pending = HashMap::new();
        finish_submit(&mut pending, &mut graphs, record, &json!({"queuedSubmission":{"id":"accepted"}}));
        assert_eq!(pending.len(), 1);
        assert_eq!(graphs["one"].queues["t2"].len(), 1);
        assert_eq!(graphs["one"].queues["t2"][0]["text"], "next");
    }

    #[test]
    fn reservations_bound_native_admission_but_inbox_owner_sends_still_queue() {
        let mut pending = Pending::new();
        for index in 0..CAPACITY - 1 {
            pending.insert(index.to_string(), Submission {
                record: json!({}), cancelling: false, process_ended: false,
                retry_at: None, retry_delay: Duration::from_secs(1),
            });
        }
        assert!(has_capacity(&pending));
        assert!(!queue_room(&pending, std::iter::once(&json!({"allow_queue":true}))), "the active worker reserves the final slot");
        let mut graph = Graph::default();
        for id in 1..=2 {
            graph.add(id, "Embedded agent".into());
            graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","transport":"inbox","pid":id})).unwrap();
        }
        graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
        graph.dispatch(1, "graph.send", &json!({"to":"t2","text":"owner prompt"})).unwrap();
        assert_eq!(graph.dispatch(2, "graph.take", &json!({})).unwrap()["events"].as_array().unwrap().len(), 1);
        assert_eq!(pending.len(), CAPACITY - 1);
    }

    #[test]
    fn inspector_deletes_only_the_selected_submission_even_when_acceptance_arrives_late() {
        for late in [false, true] {
            let mut graph = Graph::default();
            for id in [1, 2] {
                graph.add(id, "Agent".into());
                graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id})).unwrap();
            }
            let mut wire = graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
            for text in ["delete", "keep"] { graph.dispatch(1, "graph.send", &json!({"to":"t2","text":text})).unwrap(); }
            let event = graph.queues["t2"][0].clone();
            let id = event["event_id"].as_str().unwrap();
            let record = json!({"workspace":"one","id":2,"event":event,"inbox_generation":graph.inbox_generation("t2")});
            let mut graphs = HashMap::from([("one".into(), graph)]);
            let mut pending = HashMap::new();
            let reply = json!({"queuedSubmission":{"id":"provider-id"}});
            if !late { finish_submit(&mut pending, &mut graphs, record.clone(), &reply); }
            wire["pending"] = json!(true);
            wire["event_ids"] = json!([id]);
            graphs.get_mut("one").unwrap().dispatch(1, "graph.queue.delete", &wire).unwrap();
            if late { finish_submit(&mut pending, &mut graphs, record, &reply); }
            let (_, cancel) = cancellations(&mut pending, &graphs).pop().unwrap();
            assert_eq!(cancel["event"]["event_id"], id);
            finish_cancel(&mut pending, &mut graphs, &cancel, &json!(CodexCancelOutcome::Deleted));
            let graph = graphs.get_mut("one").unwrap();
            assert_eq!(graph.receipts.last().unwrap()["status"], "cancelled in Codex");
            wire["pending"] = json!(false);
            graph.dispatch(1, "graph.queue.delete", &wire).unwrap();
            assert_eq!(graph.queues["t2"].len(), 1);
            assert_ne!(graph.queues["t2"][0]["event_id"], id);
            assert_eq!(graph.dispatch(1, "graph.queue", &json!({})).unwrap()["events"].as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn ambiguous_add_is_cancellable_before_or_after_reconciliation() {
        for poll_first in [false, true] {
            let mut g = Graph::default();
            for id in [1,2] {
                g.add(id, "Agent".into());
                g.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id})).unwrap();
            }
            let wire = g.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
            g.dispatch(1, "graph.send", &json!({"to":"t2","text":"test"})).unwrap();
            let event = g.queues["t2"][0].clone();
            let id = event["event_id"].as_str().unwrap();
            let record = json!({"workspace":"one","id":2,"event":event,"inbox_generation":g.inbox_generation("t2")});
            let mut graphs = HashMap::from([("one".into(), g)]);
            let mut pending = HashMap::new();
            finish_submit(&mut pending, &mut graphs, record, &json!({"acceptanceUnconfirmed":true}));
            assert!(graphs["one"].native_pending(id));
            if poll_first {
                let sample = json!({"records":[pending[id].record]});
                finish_poll(&mut pending, &mut graphs, &sample, &json!({"outcome":"listed","submissions":{(id):"provider-id"}}));
                assert_eq!(pending[id].record["submission_id"], "provider-id");
            }
            let mut muted = wire;
            muted["muted"] = json!(true);
            graphs.get_mut("one").unwrap().dispatch(1, "graph.connect", &muted).unwrap();
            let (_, cancel) = cancellations(&mut pending, &graphs).pop().unwrap();
            assert_eq!(cancel["event"]["event_id"], id);
            finish_cancel(&mut pending, &mut graphs, &cancel, &json!(CodexCancelOutcome::Deleted));
            assert!(pending.is_empty());
        }
    }

    #[test]
    fn cancel_reply_settles_the_submission_when_a_process_exit_poll_races_it() {
        for poll_first in [false, true] {
            for (reply, expected) in [
                (json!(CodexCancelOutcome::Deleted), "cancelled in Codex"),
                (json!(CodexCancelOutcome::Absent), "already left Codex queue; cannot recall"),
                (json!(CodexCancelOutcome::Absent), "received in conversation"),
                (json!(CodexCancelOutcome::ProcessEnded), "cancellation unconfirmed: original Codex process ended"),
                (json!({"error":{"message":"lost reply"}}), "cancellation unconfirmed: original Codex process ended"),
            ] {
                let mut graph = Graph::default();
                for id in [1,2] {
                    graph.add(id, "Agent".into());
                    graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id,"session_id":format!("s{id}")})).unwrap();
                }
                let wire = graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
                graph.dispatch(1, "graph.send", &json!({"to":"t2","text":"test"})).unwrap();
                let event = graph.queues["t2"][0].clone();
                let id = event["event_id"].as_str().unwrap();
                let record = json!({"workspace":"one","id":2,"target":graph.nodes["t2"],"event":event,"inbox_generation":graph.inbox_generation("t2"),"text":graph.delivery_prompt(&event)});
                let mut graphs = HashMap::from([("one".into(), graph)]);
                let mut pending = HashMap::new();
                finish_submit(&mut pending, &mut graphs, record, &json!({"queuedSubmission":{"id":"sub-A"}}));
                let poll = json!({"records":[pending[id].record]});
                graphs.get_mut("one").unwrap().dispatch(1, "graph.disconnect", &wire).unwrap();
                let cancel = cancellations(&mut pending, &graphs).pop().unwrap().1;
                pending.get_mut(id).unwrap().cancelling = true;
                let gone = json!(CodexQueueStatus::ProcessEnded);
                if poll_first {
                    finish_poll(&mut pending, &mut graphs, &poll, &gone);
                    assert!(pending[id].cancelling);
                    assert!(cancellations(&mut pending, &graphs).is_empty());
                }
                // The receiver can move again after either worker launched.
                let moved = HashSet::from([1,2]);
                let mut destination = Graph::default();
                graphs.get_mut("one").unwrap().transfer_nodes_to(&moved, &mut destination);
                graphs.insert("two".into(), destination);
                move_record(&mut pending.get_mut(id).unwrap().record, "one", "two", &moved);
                if expected == "received in conversation" {
                    let hook = json!({"provider":"codex","event":"UserPromptSubmit","session_id":"s2","pid":2,"prompt":cancel["text"]});
                    pending.retain(|_, submission| !prompt_started(submission, 2, &hook));
                    graphs.get_mut("two").unwrap().dispatch(2, "agent.event", &hook).unwrap();
                }
                finish_cancel(&mut pending, &mut graphs, &cancel, &reply);
                if !poll_first { finish_poll(&mut pending, &mut graphs, &poll, &gone); }
                assert!(pending.is_empty());
                assert_eq!(graphs["two"].snapshot()["journal"]["events"][0]["status"], expected, "{poll_first} / {reply}");
            }
        }
    }

    #[test]
    fn retired_process_releases_native_admission_with_unconfirmed_provider_outcome() {
        let mut graph = Graph::default();
        graph.add(1, "Old receiver".into());
        let mut graphs = HashMap::from([("one".into(), graph)]);
        let mut pending = HashMap::new();
        for index in 0..CAPACITY {
            let id = format!("event-{index}");
            let record = json!({"id":1,"workspace":"one","event":{"event_id":id,"source":"t0","source_port":"send","target":"t1","target_port":"in","edge_revision":1,"type":"message"}});
            finish_submit(&mut pending, &mut graphs, record, &json!({"queuedSubmission":{"id":format!("old-{index}")}}));
        }
        assert!(!has_capacity(&pending));
        for (_, record) in cancellations(&mut pending, &graphs) {
            finish_cancel(&mut pending, &mut graphs, &record, &json!(CodexCancelOutcome::ProcessEnded));
        }
        assert!(pending.is_empty() && cancellations(&mut pending, &graphs).is_empty());
        assert!(has_capacity(&pending));
        let journal = graphs["one"].snapshot()["journal"].clone();
        assert_eq!(journal["pending"], 0);
        assert!(journal["events"].as_array().unwrap().iter().all(|row| row["status"] == "cancellation unconfirmed: original Codex process ended"));
        let graph = graphs.get_mut("one").unwrap();
        for id in [2,3] {
            graph.add(id, "Healthy agent".into());
            graph.dispatch(id,"agent.event",&json!({"provider":"codex","event":"SessionStart","pid":id,"session_id":format!("s{id}")})).unwrap();
        }
        graph.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t3","send":true})).unwrap();
        graph.dispatch(2, "graph.send", &json!({"to":"t3","text":"healthy delivery"})).unwrap();
        let event = graph.queues["t3"][0].clone();
        let record = json!({"workspace":"one","id":3,"event":event,"target":graph.nodes["t3"],"inbox_generation":graph.inbox_generation("t3")});
        finish_submit(&mut pending, &mut graphs, record, &json!({"queuedSubmission":{"id":"healthy-submission"}}));
        assert!(graphs["one"].native_pending(event["event_id"].as_str().unwrap()));
        let id = event["event_id"].as_str().unwrap();
        let poll = json!({"records":[pending[id].record]});
        finish_poll(&mut pending, &mut graphs, &poll, &json!({"error":{"message":"permission denied"}}));
        assert!(graphs["one"].native_pending(id));
        finish_poll(&mut pending, &mut graphs, &poll, &json!(CodexQueueStatus::ProcessEnded));
        assert!(pending.is_empty() && !graphs["one"].native_pending(id));
        assert_eq!(graphs["one"].receipts.last().unwrap()["status"], "delivery unconfirmed: original Codex process ended");
    }

    #[test]
    fn revoked_submission_retries_only_its_original_thread_after_binding_returns() {
        for deleted in [true, false] {
            let mut graph = Graph::default();
            for id in [1,2] {
                graph.add(id, "Terminal".into());
                graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart",
                    "pid":id,"started":"birth","session_id":format!("s{id}"),"transport":"native"})).unwrap();
            }
            graph.dispatch(1, "graph.connect", &json!({"from":"t1","from_port":"error","to":"t2"})).unwrap();
            graph.discovered_failure(1, &json!({"id":"turn","error":{"message":"Quota exceeded"}}), "", &graph.outcome_routes(1, true)).unwrap();
            let event = graph.queues["t2"][0].clone();
            let id = event["event_id"].as_str().unwrap();
            let original = json!({"workspace":"one","id":2,"target":graph.nodes["t2"],"event":event,
                "inbox_generation":graph.inbox_generation("t2"),"text":graph.delivery_prompt(&event)});
            let mut graphs = HashMap::from([("one".into(), graph)]);
            let mut pending = HashMap::new();
            finish_submit(&mut pending, &mut graphs, original.clone(), &json!({"queuedSubmission":{"id":"submission-A"}}));
            graphs.get_mut("one").unwrap().observe_agent(2, &json!({"provider":"codex","pid":2,"started":"birth","session_id":"B"}));
            let (_, first) = cancellations(&mut pending, &graphs).pop().unwrap();
            pending.get_mut(id).unwrap().cancelling = true;
            assert!(cancellations(&mut pending, &graphs).is_empty());
            finish_cancel(&mut pending, &mut graphs, &first, &json!({"error":{"message":"Codex frontend thread binding changed"}}));
            assert!(cancellations(&mut pending, &graphs).is_empty());
            for _ in 0..8 {
                let deadline = pending[id].retry_at.unwrap();
                let retry = cancellations_at(&mut pending, &graphs, deadline).pop().unwrap().1;
                assert_eq!(retry["target"], original["target"]);
                pending.get_mut(id).unwrap().cancelling = true;
                finish_cancel(&mut pending, &mut graphs, &retry, &json!({"error":{"message":"binding unavailable"}}));
            }
            assert_eq!(pending[id].retry_delay, Duration::from_secs(30));
            assert!(graphs["one"].receipts.last().unwrap()["status"].as_str().unwrap().starts_with("cancellation pending"));
            graphs.get_mut("one").unwrap().observe_agent(2, &json!({"provider":"codex","pid":2,"started":"birth","session_id":"s2"}));
            let hook = |session: &str| json!({"session_id":session,"pid":2,"started":"birth","prompt":original["text"]});
            assert!(!prompt_started(&pending[id], 2, &hook("B")));
            assert!(prompt_started(&pending[id], 2, &hook("s2")));
            let deadline = pending[id].retry_at.unwrap();
            let retry = cancellations_at(&mut pending, &graphs, deadline).pop().unwrap().1;
            assert_eq!(retry["target"], original["target"]);
            assert_eq!(retry["submission_id"], "submission-A");
            finish_cancel(&mut pending, &mut graphs, &retry, &json!(if deleted { CodexCancelOutcome::Deleted } else { CodexCancelOutcome::Absent }));
            assert!(pending.is_empty());
            assert!(cancellations(&mut pending, &graphs).is_empty());
            assert_eq!(graphs["one"].receipts.last().unwrap()["status"], if deleted {
                "cancelled in Codex" } else { "already left Codex queue; cannot recall" });
        }
    }

    #[test]
    fn queued_codex_submission_follows_its_receiver_through_transfer() {
        for scenario in ["acknowledged", "accept_in_flight", "poll_in_flight", "cancel_in_flight",
            "receiver_moves", "sender_moves", "replacement", "accept_after_replacement", "prompt_before_ack"] {
            let mut graph = Graph::default();
            for id in [1,2] {
                graph.add(id, "Terminal".into());
                graph.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart",
                    "pid":id,"session_id":format!("s{id}"),"transport":"native"})).unwrap();
            }
            let wire = graph.dispatch(1, "graph.connect", &json!({"from":"t1","from_port":"error","to":"t2"})).unwrap();
            let routes = graph.outcome_routes(1, true);
            graph.discovered_failure(1, &json!({"id":"turn","error":{"message":"Quota exceeded"}}), "", &routes).unwrap();
            let event = graph.queues["t2"][0].clone();
            let id = event["event_id"].as_str().unwrap();
            let mut context = json!({"workspace":"one","id":2,"target":graph.nodes["t2"],"event":event,
                "inbox_generation":graph.inbox_generation("t2"),"text":graph.delivery_prompt(&event)});
            let accepted = json!({"queuedSubmission":{"id":"submission-A"}});
            let mut graphs = HashMap::from([("one".into(), graph)]);
            let mut pending = HashMap::new();
            let late = matches!(scenario, "accept_in_flight" | "accept_after_replacement" | "prompt_before_ack");
            if !late {
                finish_submit(&mut pending, &mut graphs, context.clone(), &accepted);
                assert!(graphs["one"].native_pending(id));
            }
            if scenario == "prompt_before_ack" {
                graphs.get_mut("one").unwrap().dispatch(2, "agent.event", &json!({"provider":"codex",
                    "event":"UserPromptSubmit","prompt":context["text"]})).unwrap();
            }
            if scenario == "cancel_in_flight" {
                graphs.get_mut("one").unwrap().dispatch(1, "graph.disconnect", &wire).unwrap();
                context = cancellations(&mut pending, &graphs).pop().unwrap().1;
                pending.get_mut(id).unwrap().cancelling = true;
            }
            let poll = json!({"records":[pending.get(id).map(|s| &s.record)]}); // retained before the workspace changes
            let moved = match scenario {
                "sender_moves" => HashSet::from([1]), "receiver_moves" => HashSet::from([2]), _ => HashSet::from([1,2])
            };
            let mut destination = Graph::default();
            graphs.get_mut("one").unwrap().transfer_nodes_to(&moved, &mut destination);
            graphs.insert("two".into(), destination);
            move_record(&mut context, "one", "two", &moved);
            for record in pending.values_mut() { move_record(&mut record.record, "one", "two", &moved); }
            let owner = if moved.contains(&2) { "two" } else { "one" };
            if matches!(scenario, "replacement" | "accept_after_replacement") {
                graphs.get_mut(owner).unwrap().observe_agent(2, &json!({"provider":"codex","session_id":"new","pid":99}));
            }
            if late { finish_submit(&mut pending, &mut graphs, context.clone(), &accepted); }
            if scenario == "cancel_in_flight" {
                finish_cancel(&mut pending, &mut graphs, &context, &json!(CodexCancelOutcome::Deleted));
                assert!(!graphs[owner].native_pending(id));
                assert_eq!(graphs[owner].receipts.last().unwrap()["status"], "cancelled in Codex");
                continue;
            }
            if matches!(scenario, "sender_moves" | "receiver_moves" | "replacement" | "accept_after_replacement") {
                let revoked = cancellations(&mut pending, &graphs);
                assert_eq!(revoked.len(), 1, "{scenario}");
                assert_eq!(revoked[0].1["submission_id"], "submission-A");
                assert_eq!(revoked[0].1["target"]["session_id"], "s2");
                continue;
            }
            assert!(cancellations(&mut pending, &graphs).is_empty(), "{scenario}");
            assert!(!graphs["one"].native_pending(id));
            if scenario == "prompt_before_ack" { assert!(pending.is_empty()); continue; }
            assert!(graphs[owner].native_pending(id));
            if scenario == "poll_in_flight" {
                finish_poll(&mut pending, &mut graphs, &poll, &json!({"outcome":"listed","submissions":{(id):"submission-A"}}));
                assert!(graphs[owner].native_pending(id));
                finish_poll(&mut pending, &mut graphs, &poll, &json!({"outcome":"listed","submissions":{}}));
                assert!(pending.is_empty());
                assert_eq!(graphs[owner].receipts.last().unwrap()["status"], "left Codex queue");
            }
        }
    }
}
