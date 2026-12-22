//! Keep the provider's delivery handles across live holder adoption.
//! An outstanding add may have reached Codex even if its reply never arrived.
use super::{Graph, Pending, Submission, allowed, has_capacity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Duration};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Saved {
    workspace: String,
    pane: u64,
    event: Value,
    target: Value,
    submission_id: Option<String>,
    prompt_hash: String,
}

fn fields(value: &Value, names: &[&str]) -> Value {
    let mut out = json!({});
    for name in names {
        if let Some(field) = value.get(*name) {
            out[*name] = field.clone();
        }
    }
    out
}

pub(crate) fn save<'a>(
    pending: &Pending,
    graphs: &HashMap<String, Graph>,
    adding: impl Iterator<Item = &'a Value>,
) -> Vec<Saved> {
    let accepted = pending
        .values()
        .filter(|s| !s.cancelling && s.retry_at.is_none())
        .map(|s| (&s.record, false));
    let mut saved = Vec::new();
    for (record, inflight) in accepted.chain(adding.filter(|r| r["allow_queue"] != false).map(|r| (r, true))) {
        let Some(workspace) = record["workspace"].as_str() else {
            continue;
        };
        let Some(graph) = graphs.get(workspace) else {
            continue;
        };
        let Some(pane) = record["id"].as_u64() else {
            continue;
        };
        let event = &record["event"];
        let Some(id) = event["event_id"].as_str() else {
            continue;
        };
        if !allowed(graph, record)
            || !(graph.native_pending(id)
                || inflight
                    && graph
                        .queues
                        .get(&crate::pane_address(pane))
                        .is_some_and(|q| q.iter().any(|e| e["event_id"] == id)))
        {
            continue;
        }
        // Whitelist the public event metadata and private verification fields.
        // Never persist prompt contents, transcripts, payloads or credentials.
        let prompt_hash = if let Some(hash) = record["prompt_hash"].as_str() {
            hash.to_owned()
        } else if let Some(text) = record["text"].as_str() {
            blake3::hash(text.as_bytes()).to_hex().to_string()
        } else {
            continue;
        };
        saved.push(Saved {
            workspace: workspace.into(),
            pane,
            event: fields(
                event,
                &[
                    "event_id",
                    "run_id",
                    "source",
                    "target",
                    "source_port",
                    "target_port",
                    "type",
                    "kind",
                    "created",
                ],
            ),
            target: fields(
                &record["target"],
                &[
                    "provider",
                    "session_id",
                    "provider_home",
                    "pid",
                    "started",
                    "listener_port",
                    "discovery_transport",
                    "integrated",
                ],
            ),
            submission_id: record["submission_id"].as_str().map(str::to_owned),
            prompt_hash,
        });
    }
    saved.sort_unstable_by(|a, b| {
        a.event["event_id"]
            .as_str()
            .cmp(&b.event["event_id"].as_str())
    });
    saved
}

pub(crate) fn restore(
    pending: &mut Pending,
    graphs: &mut HashMap<String, Graph>,
    saved: Vec<Saved>,
) {
    for Saved {
        workspace,
        pane,
        mut event,
        target,
        submission_id,
        prompt_hash,
    } in saved
    {
        if !has_capacity(pending) {
            break;
        }
        let Some(graph) = graphs.get_mut(&workspace) else {
            continue;
        };
        let key = crate::pane_address(pane);
        let Some(node) = graph.nodes.get(&key) else {
            continue;
        };
        let Some(id) = event["event_id"].as_str().map(str::to_owned) else {
            continue;
        };
        if pending.contains_key(&id)
            || event["target"] != key
            || node["provider"] != "codex"
            || target["provider"] != "codex"
            || !target["session_id"].is_string()
            || !target["pid"].is_u64()
            || !target["started"].is_string()
            || ["pid", "started", "session_id", "provider_home"]
                .iter()
                .any(|k| node[*k] != target[*k])
            || !graph.resume_codex_delivery(&mut event, submission_id.is_some())
        {
            continue;
        }
        let record = json!({"workspace":workspace, "id":pane, "target":target, "event":event,
            "inbox_generation":graph.inbox_generation(&key), "submission_id":submission_id, "prompt_hash":prompt_hash});
        pending.insert(
            id,
            Submission {
                record,
                cancelling: false,
                process_ended: false,
                retry_at: None,
                retry_delay: Duration::from_secs(1),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected() -> Graph {
        let mut g = Graph::default();
        for id in [1, 2] {
            g.add(id, "Agent".into());
            g.dispatch(id, "agent.event", &json!({"provider":"codex","event":"SessionStart","pid":id,"session_id":"thread","started":"start"})).unwrap();
        }
        g.dispatch(
            1,
            "graph.connect",
            &json!({"from":"t1","to":"t2","send":true}),
        )
        .unwrap();
        g
    }

    #[test]
    fn interrupted_add_reconciles_by_event_without_replaying_or_saving_the_prompt() {
        let mut g = connected();
        g.dispatch(
            1,
            "graph.send",
            &json!({"to":"t2","text":"private-message"}),
        )
        .unwrap();
        let event = &g.queues["t2"][0];
        let id = event["event_id"].as_str().unwrap().to_owned();
        let text = g.delivery_prompt(event);
        let record = json!({"workspace":"one","id":2,"event":event,"target":g.nodes["t2"],"text":text,"inbox_generation":g.inbox_generation("t2")});
        let mut pending = Pending::new();
        let saved = save(
            &pending,
            &HashMap::from([("one".into(), g)]),
            std::iter::once(&record),
        );
        assert_eq!(saved.len(), 1);
        assert!(
            !serde_json::to_string(&saved)
                .unwrap()
                .contains("private-message")
        );
        let mut graphs = HashMap::from([("one".into(), connected())]);
        let mut stale = saved.clone();
        stale[0].target["session_id"] = json!("other");
        restore(&mut pending, &mut graphs, stale);
        assert!(pending.is_empty());
        restore(&mut pending, &mut graphs, saved);
        assert!(graphs["one"].queues.values().all(|q| q.is_empty()));
        let sample = json!({"records":[pending[&id].record]});
        super::super::finish_poll(
            &mut pending,
            &mut graphs,
            &sample,
            &json!({"error":"offline"}),
        );
        assert!(pending[&id].record["submission_id"].is_null());
        super::super::finish_poll(
            &mut pending,
            &mut graphs,
            &sample,
            &json!({"outcome":"listed","submissions":{(id.clone()):"native"}}),
        );
        assert_eq!(pending[&id].record["submission_id"], "native");
        assert!(super::super::prompt_started(
            &pending[&id],
            2,
            &json!({"session_id":"thread","prompt":text})
        ));
        assert!(!super::super::prompt_started(
            &pending[&id],
            2,
            &json!({"session_id":"thread","prompt":"different"})
        ));
    }
}
