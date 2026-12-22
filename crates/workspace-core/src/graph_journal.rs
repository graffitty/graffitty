//! Server-owned, metadata-only delivery history. Payloads never enter snapshots.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

const HISTORY_LIMIT: usize = 200;
const TRANSITION_LIMIT: usize = 20;
const DETAIL_ENTRY_BYTE_LIMIT: usize = 64 * 1024;
const DETAIL_TOTAL_BYTE_LIMIT: usize = 2 * 1024 * 1024;
const DETAIL_TTL_SECONDS: f64 = 3600.0;
const MAX_JSON_DEPTH: usize = 32;

#[derive(Clone)]
struct StoredDetail {
    edge: String,
    source: String,
    source_port: String,
    target: String,
    target_port: String,
    edge_revision: u64,
    body: Value,
    bytes: usize,
    finished_at: Option<f64>,
    /// Insertion sequence in the owning journal; keys both eviction indexes.
    seq: u64,
}

/// Snapshots and delete requests must identify the same set regardless of row order.
pub(crate) fn deletion_token(mut ids: Vec<&str>) -> String {
    use sha2::{Digest, Sha256};
    ids.sort_unstable();
    let mut digest = Sha256::new();
    for id in ids {
        digest.update((id.len() as u64).to_be_bytes());
        digest.update(id.as_bytes());
    }
    digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) struct Journal {
    history_limit: usize,
    transition_limit: usize,
    entries: BTreeMap<String, Value>,
    finished: VecDeque<String>,
    /// Bounded in-memory event details for on-demand `graph.queue.message`
    /// lookups only. Never included in `snapshot()` or saved to disk.
    details: BTreeMap<String, StoredDetail>,
    /// Every stored detail by insertion sequence, oldest first.
    detail_order: BTreeMap<u64, String>,
    /// The finished subset of `detail_order`, evicted before pending details.
    finished_details: BTreeMap<u64, String>,
    next_detail_seq: u64,
    detail_bytes: usize,
    detail_entry_limit: usize,
    detail_total_limit: usize,
    detail_ttl_seconds: f64,
    /// Runtime only, never saved or sent: see [`Journal::stamp`].
    stamp: u64,
}

/// Stamps are unique across every journal in the process, so a replaced,
/// restored or transferred journal never repeats one another showed.
fn next_stamp() -> u64 {
    static STAMPS: AtomicU64 = AtomicU64::new(1);
    STAMPS.fetch_add(1, Ordering::Relaxed)
}

impl Default for Journal {
    fn default() -> Self { Self::with_limits(HISTORY_LIMIT, TRANSITION_LIMIT) }
}
impl Journal {
    pub fn with_limits(history_limit: usize, transition_limit: usize) -> Self {
        Self {
            history_limit,
            transition_limit,
            entries: BTreeMap::new(),
            finished: VecDeque::new(),
            details: BTreeMap::new(),
            detail_order: BTreeMap::new(),
            finished_details: BTreeMap::new(),
            next_detail_seq: 0,
            detail_bytes: 0,
            detail_entry_limit: DETAIL_ENTRY_BYTE_LIMIT,
            detail_total_limit: DETAIL_TOTAL_BYTE_LIMIT,
            detail_ttl_seconds: DETAIL_TTL_SECONDS,
            stamp: next_stamp(),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_detail_limits(&mut self, entry_limit: usize, total_limit: usize, ttl_seconds: f64) {
        self.detail_entry_limit = entry_limit;
        self.detail_total_limit = total_limit;
        self.detail_ttl_seconds = ttl_seconds;
        self.trim_details(0);
    }

    #[cfg(test)]
    pub(crate) fn detail_stats(&self) -> (usize, usize) {
        (self.details.len(), self.detail_bytes)
    }

    pub fn format_message_detail(&self, event: &Value) -> Option<Value> {
        build_stored_detail(event, self.detail_entry_limit, None).map(|detail| detail.body)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn message_detail(
        &mut self,
        event_id: &str,
        from: &str,
        from_port: &str,
        to: &str,
        to_port: &str,
        min_revision: u64,
        max_revision: u64,
        at: f64,
    ) -> Option<Value> {
        self.expire_details_at(at);
        if !self.entries.contains_key(event_id) {
            return None;
        }
        let detail = self.details.get(event_id)?;
        let expected_edge = format!("{from}/{from_port}>{to}/{to_port}");
        if detail.edge != expected_edge
            || detail.source != from
            || detail.source_port != from_port
            || detail.target != to
            || detail.target_port != to_port
            || detail.edge_revision < min_revision
            || detail.edge_revision > max_revision
        {
            return None;
        }
        Some(detail.body.clone())
    }

    pub fn expire_details_at(&mut self, at: f64) {
        let expired: Vec<String> = self
            .details
            .iter()
            .filter(|(_, detail)| detail.finished_at.is_some_and(|done| at - done >= self.detail_ttl_seconds))
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            self.remove_detail(&id);
        }
    }

    pub fn remove_details_for_edge(&mut self, edge: &str) {
        let ids: Vec<String> = self
            .details
            .iter()
            .filter(|(_, detail)| detail.edge == edge)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.remove_detail(&id);
        }
    }

    pub fn remove_details_for_node(&mut self, node: &str) {
        let ids: Vec<String> = self
            .details
            .iter()
            .filter(|(_, detail)| detail.source == node || detail.target == node)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.remove_detail(&id);
        }
    }

    fn take_detail(&mut self, id: &str) -> Option<StoredDetail> {
        let removed = self.details.remove(id)?;
        self.detail_bytes = self.detail_bytes.saturating_sub(removed.bytes);
        self.detail_order.remove(&removed.seq);
        self.finished_details.remove(&removed.seq);
        Some(removed)
    }

    fn remove_detail(&mut self, id: &str) {
        self.take_detail(id);
    }

    /// Evict the oldest finished detail, else the oldest pending one, in
    /// O(log n) per eviction so a full cache of pending fan-out stays linear.
    fn trim_details(&mut self, incoming_bytes: usize) {
        while self.detail_bytes.saturating_add(incoming_bytes) > self.detail_total_limit {
            let candidate = self
                .finished_details
                .first_key_value()
                .or_else(|| self.detail_order.first_key_value())
                .map(|(_, id)| id.clone());
            let Some(id) = candidate else { break };
            self.remove_detail(&id);
        }
    }

    fn insert_detail(&mut self, id: &str, mut detail: StoredDetail) {
        self.remove_detail(id);
        if detail.bytes > self.detail_total_limit {
            return;
        }
        self.trim_details(detail.bytes);
        detail.seq = self.next_detail_seq;
        self.next_detail_seq += 1;
        self.detail_bytes = self.detail_bytes.saturating_add(detail.bytes);
        self.detail_order.insert(detail.seq, id.to_owned());
        if detail.finished_at.is_some() {
            self.finished_details.insert(detail.seq, id.to_owned());
        }
        self.details.insert(id.to_owned(), detail);
    }
    /// Identifies this journal's content: equal stamps mean an equal
    /// [`Journal::snapshot`]. Every change takes a new one, so a caller can
    /// skip building the snapshot while the stamp it last saw holds.
    pub fn stamp(&self) -> u64 { self.stamp }
    fn changed(&mut self) { self.stamp = next_stamp(); }
    pub fn native_pending(&self, id: &str) -> bool {
        self.entries
            .get(id)
            .is_some_and(|row| row["pending"] == true && matches!(row["status"].as_str(), Some("queued in Codex" | "queue acceptance unconfirmed")))
    }
    pub fn codex_counts(&self) -> BTreeMap<&str, usize> {
        let mut counts = BTreeMap::new();
        for row in self.entries.values() {
            if row["pending"] == true && row["status"] == "queued in Codex"
                && let Some(target) = row["target"].as_str()
            {
                *counts.entry(target).or_default() += 1;
            }
        }
        counts
    }
    pub fn contains(&self, id: &str) -> bool { self.entries.contains_key(id) }
    /// Still waiting in Graffitty: queued, or waiting with a stated reason.
    pub fn queued_here(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|row| row["pending"] == true
            && row["status"].as_str().is_some_and(|s| s == "queued in Graffitty" || s.starts_with("waiting: ")))
    }

    pub fn cancellation_requested(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|row| row["pending"] == true &&
            row["status"].as_str().is_some_and(|s| s.starts_with("cancellation pending: ")))
    }

    pub fn matching_ids(&self, edge: &str, revision: u64, pending: bool, ids: Option<&HashSet<String>>) -> HashSet<String> {
        self.entries.iter().filter(|(id, row)| row["edge"] == edge
            && row["edge_revision"].as_u64().is_some_and(|r| r >= revision)
            && row["pending"] == pending && ids.is_none_or(|ids| ids.contains(*id)))
            .map(|(id, _)| id.clone()).collect()
    }

    pub fn remove_finished(&mut self, ids: &HashSet<String>) {
        self.changed();
        self.finished.retain(|id| !ids.contains(id));
        self.entries.retain(|id, _| !ids.contains(id));
        for id in ids {
            self.remove_detail(id);
        }
    }

    pub fn request_removal(&mut self, ids: &HashSet<String>, queued: &HashSet<String>) {
        for id in ids {
            self.remove_detail(id);
            if self.cancellation_requested(id) { continue; }
            if let Some(event) = self.entries.get(id).cloned() {
                if queued.contains(id) { self.record(&event, "cancelled: user request", false); }
                else { self.record(&event, "cancellation pending: user request", true); }
            }
        }
    }

    /// Keep pending native submissions and queued events with their receiver.
    /// A queued event may already have a prompt-start transition before RPC ack.
    pub fn transfer_pending(&mut self, receivers: &HashSet<String>, queued: &HashSet<String>, target: &mut Self) -> HashSet<String> {
        self.changed();
        target.changed();
        let mut moved = HashSet::new();
        self.entries.retain(|id, entry| {
            if entry["target"].as_str().is_some_and(|target| receivers.contains(target)) && (entry["pending"] == true || queued.contains(id)) {
                target.entries.insert(id.clone(), entry.take());
                moved.insert(id.clone());
                false
            } else { true }
        });
        self.finished.retain(|id| {
            if !moved.contains(id) { return true; }
            target.finished.push_back(id.clone());
            false
        });
        for id in &moved {
            if let Some(detail) = self.take_detail(id) {
                target.insert_detail(id, detail);
            }
        }
        target.trim();
        moved
    }

    fn trim(&mut self) {
        while self.finished.len() > self.history_limit {
            let id = self.finished.pop_front().unwrap();
            self.entries.remove(&id);
            self.remove_detail(&id);
            self.changed();
        }
    }

    pub fn started(&mut self, target: &str, prompt: &str) {
        let header = prompt.lines().next().unwrap_or("");
        if !header.starts_with("[Graffitty ") || !header.ends_with(']') {
            return;
        }
        let Some(id) = header
            .split_once("; event ")
            .and_then(|(_, tail)| tail.split_once("; run "))
            .map(|(id, _)| id)
        else {
            return;
        };
        self.confirm(target, id);
    }
    pub fn confirm(&mut self, target: &str, id: &str) {
        if let Some(row) = self
            .entries
            .get(id)
            .filter(|row| row["target"] == target)
            .cloned()
        {
            self.record(&row, "received in conversation", false);
        }
    }
    pub fn record(&mut self, event: &Value, status: &str, pending: bool) {
        let Some(id) = event["event_id"].as_str() else {
            return;
        };
        let now = super::graph::now();
        let user_cancelled = self.entries.get(id).is_some_and(|row| {
            row["status"] == "cancelled: user request"
                || row["status"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("cancellation pending: "))
        });
        if !user_cancelled
            && !self.details.contains_key(id)
            && let Some(detail) =
                build_stored_detail(event, self.detail_entry_limit, (!pending).then_some(now))
        {
            self.insert_detail(id, detail);
        }
        let entry = self.entries.entry(id.into()).or_insert_with(|| {
            json!({
                "event_id":id,"source":event["source"],"target":event["target"],
                "source_port":event["source_port"],"target_port":event["target_port"],
                "edge":super::graph::event_key(event),"edge_revision":event["edge_revision"],"run_id":event["run_id"],
                "kind":event.get("kind").unwrap_or(&event["type"]),
                "queued_at":event.get("created").cloned().unwrap_or(json!(now)),"transitions":[],
            })
        });
        // The prompt-start hook can arrive before the queue RPC finishes.
        if entry["status"] == "received in conversation" {
            return;
        }
        let status: String = status.chars().take(256).collect();
        if entry["status"] == status && entry["pending"] == pending {
            return;
        }
        self.stamp = next_stamp();
        entry["status"] = json!(status);
        entry["pending"] = json!(pending);
        entry["updated_at"] = json!(now);
        let transitions = entry["transitions"].as_array_mut().unwrap();
        transitions.push(json!({"at":now,"status":status}));
        if transitions.len() > self.transition_limit {
            transitions.remove(0);
        }
        self.finished.retain(|value| value != id);
        if !pending {
            self.finished.push_back(id.into());
            if let Some(detail) = self.details.get_mut(id)
                && detail.finished_at.is_none()
            {
                detail.finished_at = Some(now);
                self.finished_details.insert(detail.seq, id.into());
            }
        }
        self.trim();
    }

    pub fn snapshot(&self, edge: &str, edges: &BTreeMap<String, Value>) -> Value {
        let mut rows: Vec<_> = self
            .entries
            .values()
            .filter(|row| edge.is_empty() || row["edge"] == edge)
            .cloned()
            .collect();
        let mut by_edge = BTreeMap::<_, graffitty_protocol::graph::EdgeCounts>::new();
        // Include omitted rows in the guard before applying the display budget.
        let mut scopes = BTreeMap::new();
        for row in &rows {
            let key = row["edge"].as_str().unwrap();
            let counts = by_edge.entry(key.to_owned()).or_default();
            let revision = row["edge_revision"].as_u64().expect("journal event has an edge revision");
            if let Some(start) = edges.get(key).and_then(|e| e["created_revision"].as_u64())
                && revision >= start
            {
                let (_, pending, history) = scopes.entry(key).or_insert_with(|| (start, Vec::new(), Vec::new()));
                let ids = if row["pending"] == true { pending } else { history };
                ids.push(row["event_id"].as_str().expect("journal event has an ID"));
            }
            for count in [&mut counts.all, counts.by_revision.entry(revision).or_default()] {
                count.total += 1;
                count.pending += u64::from(row["pending"] == true);
            }
        }
        for (key, (created_revision, pending, history)) in scopes {
            by_edge.get_mut(key).unwrap().delete_scope = Some(graffitty_protocol::graph::DeleteScope {
                created_revision,
                pending_token: deletion_token(pending),
                history_token: deletion_token(history),
            });
        }
        let pending = rows.iter().filter(|row| row["pending"] == true).count();
        let total = rows.len();
        rows.sort_by(|a, b| {
            b["pending"]
                .as_bool()
                .cmp(&a["pending"].as_bool())
                .then_with(|| {
                    b["queued_at"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["queued_at"].as_f64().unwrap_or(0.0))
                })
        });
        let mut budget = 3 * 1024 * 1024;
        let mut selected = Vec::new();
        for row in rows {
            let bytes = row.to_string().len();
            if selected.len() >= 1000 || bytes > budget {
                break;
            }
            budget -= bytes;
            selected.push(row);
        }
        selected.sort_by(|a, b| {
            b["queued_at"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["queued_at"].as_f64().unwrap_or(0.0))
        });
        json!({"pending":pending,"omitted":total-selected.len(),"events":selected,
            "history_limit":self.history_limit,"transition_limit":self.transition_limit,"by_edge":by_edge})
    }
}

fn event_has_message_body(event: &Value) -> bool {
    event.get("text").is_some() || event.get("payload").is_some() || event.get("content").is_some()
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "transcript_path"
            | "session_file"
            | "session_path"
            | "sessions_path"
            | "rollout_path"
            | "provider_home"
            | "socket_path"
            | "registry_dir"
            | "launch_context"
            | "checkpoint_state"
            | "restore"
            | "heartbeat_at"
    ) {
        return true;
    }
    let normalized: String = lower
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(char::from)
        .collect();
    matches!(
        normalized.as_str(),
        "token"
            | "accesstoken"
            | "refreshtoken"
            | "authtoken"
            | "localtoken"
            | "idtoken"
            | "apikey"
            | "secret"
            | "clientsecret"
            | "password"
            | "passwd"
            | "authorization"
            | "cookie"
            | "setcookie"
            | "privatekey"
            | "bearer"
            | "credential"
            | "credentials"
    )
}

fn sanitize_json(value: &Value, inside_sessions: bool, depth: usize, truncated: &mut bool) -> Value {
    if depth >= MAX_JSON_DEPTH {
        *truncated |= !value.is_null();
        return Value::Null;
    }
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if is_sensitive_key(k) {
                    continue;
                }
                if inside_sessions && matches!(k.as_str(), "path" | "checkpoint") {
                    continue;
                }
                let child_sessions = k == "sessions" && v.is_array();
                out.insert(k.clone(), sanitize_json(v, child_sessions, depth + 1, truncated));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| sanitize_json(item, inside_sessions, depth + 1, truncated))
                .collect(),
        ),
        _ => value.clone(),
    }
}

fn json_string_encoded_len(s: &str) -> usize {
    let mut len = 2;
    for byte in s.bytes() {
        len += match byte {
            b'"' | b'\\' | b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t' => 2,
            0x00..=0x1f => 6,
            _ => 1,
        };
    }
    len
}

fn json_byte_len(value: &Value) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

/// Truncate `s` to at most `max_bytes` UTF-8 bytes without splitting a
/// multi-byte character, an incomplete `<tag...` / `[tag...` markup sequence,
/// an HTML `&entity`, or a trailing odd escape backslash.
fn trim_str_utf8_markup(s: &str, max_bytes: usize) -> (&str, bool) {
    if s.len() <= max_bytes {
        return (s, false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let slice = &s[..end];
    if let Some(open) = slice.rfind('<') {
        let closed_after = slice[open + 1..].contains('>');
        let starts_tag = s[open + 1..]
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!' | b'?'));
        if !closed_after && starts_tag {
            end = open;
        }
    }
    let slice = &s[..end];
    if let Some(open) = slice.rfind('[') {
        let closed_after = slice[open + 1..].contains(']');
        let starts_tag = s[open + 1..]
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'/');
        if !closed_after && starts_tag {
            end = open;
        }
    }
    let slice = &s[..end];
    if let Some(amp) = slice.rfind('&') {
        let tail = &slice[amp + 1..];
        let orig_starts_entity = s[amp + 1..]
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'#');
        if !tail.contains(';')
            && tail.len() <= 12
            && tail.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')
            && (!tail.is_empty() || orig_starts_entity)
        {
            end = amp;
        }
    }
    let trailing_slashes = s[..end].bytes().rev().take_while(|&b| b == b'\\').count();
    if trailing_slashes % 2 == 1 {
        end -= 1;
    }
    (&s[..end], true)
}

fn trim_json_string(s: &str, max_json_bytes: usize) -> (String, bool) {
    if json_string_encoded_len(s) <= max_json_bytes {
        return (s.to_owned(), false);
    }
    if max_json_bytes <= 2 {
        return (String::new(), !s.is_empty());
    }
    let mut used = 2usize;
    let mut raw_end = 0usize;
    for (idx, ch) in s.char_indices() {
        let ch_len = ch.len_utf8();
        let encoded = match ch {
            '"' | '\\' | '\x08' | '\x0c' | '\n' | '\r' | '\t' => 2,
            c if (c as u32) < 0x20 => 6,
            _ => ch_len,
        };
        if used + encoded > max_json_bytes {
            break;
        }
        used += encoded;
        raw_end = idx + ch_len;
    }
    let (trimmed, _) = trim_str_utf8_markup(s, raw_end);
    (trimmed.to_owned(), true)
}

fn trim_json_value(value: &Value, max_bytes: usize, depth: usize) -> (Value, bool) {
    if json_byte_len(value) <= max_bytes {
        return (value.clone(), false);
    }
    if depth >= MAX_JSON_DEPTH {
        return (Value::Null, true);
    }
    match value {
        Value::String(s) => {
            if max_bytes < 2 {
                return (Value::Null, true);
            }
            let (trimmed, _) = trim_json_string(s, max_bytes);
            (Value::String(trimmed), true)
        }
        Value::Array(items) => {
            if max_bytes < 2 {
                return (Value::Null, true);
            }
            let mut out = Vec::new();
            let mut used = 2usize;
            let mut truncated = false;
            for item in items {
                let sep = usize::from(!out.is_empty());
                if used + sep >= max_bytes {
                    truncated = true;
                    break;
                }
                let remaining = max_bytes - used - sep;
                let item_len = json_byte_len(item);
                if item_len <= remaining {
                    out.push(item.clone());
                    used += sep + item_len;
                } else {
                    if remaining >= 4 && matches!(item, Value::String(_) | Value::Array(_) | Value::Object(_)) {
                        let (sub, _) = trim_json_value(item, remaining, depth + 1);
                        let sub_len = json_byte_len(&sub);
                        if !sub.is_null() && used + sep + sub_len <= max_bytes {
                            out.push(sub);
                        }
                    }
                    truncated = true;
                    break;
                }
            }
            (Value::Array(out), truncated)
        }
        Value::Object(map) => {
            if max_bytes < 2 {
                return (Value::Null, true);
            }
            let mut small = Vec::new();
            let mut large = Vec::new();
            for (k, v) in map {
                let key_overhead = json_string_encoded_len(k) + 1;
                let val_len = json_byte_len(v);
                if val_len <= 64 {
                    small.push((k, v, key_overhead, val_len));
                } else {
                    large.push((k, v, key_overhead, val_len));
                }
            }
            let small_budget = if large.is_empty() { max_bytes } else { max_bytes / 2 };
            let mut selected = BTreeMap::new();
            let mut used = 2usize;
            let mut truncated = false;
            for (k, v, key_overhead, val_len) in small {
                let sep = usize::from(!selected.is_empty());
                if used + sep + key_overhead + val_len <= small_budget {
                    selected.insert(k.clone(), v.clone());
                    used += sep + key_overhead + val_len;
                } else {
                    truncated = true;
                }
            }
            for (k, v, key_overhead, _) in large {
                let sep = usize::from(!selected.is_empty());
                if used + sep + key_overhead + 2 > max_bytes {
                    truncated = true;
                    break;
                }
                let remaining = max_bytes - used - sep - key_overhead;
                let (sub, _) = trim_json_value(v, remaining, depth + 1);
                let sub_len = json_byte_len(&sub);
                if used + sep + key_overhead + sub_len <= max_bytes && (!sub.is_null() || v.is_null()) {
                    selected.insert(k.clone(), sub);
                    used += sep + key_overhead + sub_len;
                }
                truncated = true;
            }
            let out: serde_json::Map<String, Value> = selected.into_iter().collect();
            (Value::Object(out), truncated)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => (Value::Null, true),
    }
}

fn allocate_budgets(sizes: &[usize], budget: usize) -> Vec<usize> {
    let mut caps = vec![0; sizes.len()];
    let mut remaining = budget;
    let mut active: Vec<usize> = (0..sizes.len()).collect();
    while !active.is_empty() && remaining > 0 {
        let share = remaining / active.len();
        if share == 0 {
            for &i in active.iter().take(remaining) {
                caps[i] += 1;
            }
            break;
        }
        let mut next_active = Vec::new();
        let mut used_round = 0usize;
        for &i in &active {
            let need = sizes[i].saturating_sub(caps[i]);
            if need <= share {
                caps[i] += need;
                used_round += need;
            } else {
                caps[i] += share;
                used_round += share;
                next_active.push(i);
            }
        }
        remaining -= used_round;
        if next_active.len() == active.len() {
            for &i in next_active.iter().take(remaining) {
                if caps[i] < sizes[i] {
                    caps[i] += 1;
                }
            }
            break;
        }
        active = next_active;
    }
    caps
}

fn build_stored_detail(event: &Value, entry_limit: usize, finished_at: Option<f64>) -> Option<StoredDetail> {
    if !event_has_message_body(event) {
        return None;
    }
    let event_id = event["event_id"].as_str()?;
    let source = event["source"].as_str()?;
    let source_port = event["source_port"].as_str().unwrap_or("");
    let target = event["target"].as_str()?;
    let target_port = event["target_port"].as_str().unwrap_or("");
    let edge_revision = event["edge_revision"].as_u64()?;
    let raw_text = event.get("text").and_then(Value::as_str).unwrap_or("");
    let mut truncated = false;
    let raw_payload = sanitize_json(&event["payload"], false, 0, &mut truncated);
    let raw_content = sanitize_json(event.get("content").unwrap_or(&json!([])), false, 0, &mut truncated);

    let full = json!({
        "event_id": event_id,
        "text": raw_text,
        "payload": raw_payload,
        "content": raw_content,
        "truncated": truncated,
    });
    let full_bytes = json_byte_len(&full);
    let (body, bytes) = if full_bytes <= entry_limit {
        (full, full_bytes)
    } else {
        let empty = json!({
            "event_id": event_id,
            "text": "",
            "payload": Value::Null,
            "content": [],
            "truncated": true,
        });
        let base_bytes = json_byte_len(&empty);
        let budget = entry_limit.checked_sub(base_bytes)?;
        let text_extra = json_string_encoded_len(raw_text).saturating_sub(2);
        let payload_extra = json_byte_len(&raw_payload).saturating_sub(4);
        let content_extra = json_byte_len(&raw_content).saturating_sub(2);
        let caps = allocate_budgets(&[text_extra, payload_extra, content_extra], budget);
        let (mut text, _) = trim_json_string(raw_text, 2 + caps[0]);
        let (mut payload, _) = trim_json_value(&raw_payload, 4 + caps[1], 0);
        let (mut content, _) = trim_json_value(&raw_content, 2 + caps[2], 0);
        let mut body = json!({
            "event_id": event_id,
            "text": text,
            "payload": payload,
            "content": content,
            "truncated": true,
        });
        let mut bytes = json_byte_len(&body);
        while bytes > entry_limit {
            let excess = bytes - entry_limit;
            let t_extra = json_string_encoded_len(&text).saturating_sub(2);
            let p_extra = json_byte_len(&payload).saturating_sub(4);
            let c_extra = json_byte_len(&content).saturating_sub(2);
            let max_extra = t_extra.max(p_extra).max(c_extra);
            if max_extra == 0 {
                break;
            }
            if c_extra == max_extra {
                let next_cap = (2 + c_extra).saturating_sub(excess);
                let (next, _) = trim_json_value(&content, next_cap, 0);
                content = if json_byte_len(&next) < json_byte_len(&content) { next } else { json!([]) };
            } else if p_extra == max_extra {
                let next_cap = (4 + p_extra).saturating_sub(excess);
                let (next, _) = trim_json_value(&payload, next_cap, 0);
                payload = if json_byte_len(&next) < json_byte_len(&payload) { next } else { Value::Null };
            } else {
                let next_cap = (2 + t_extra).saturating_sub(excess);
                let (next, _) = trim_json_string(&text, next_cap);
                text = if next.len() < text.len() { next } else { String::new() };
            }
            body = json!({
                "event_id": event_id,
                "text": text,
                "payload": payload,
                "content": content,
                "truncated": true,
            });
            let next_bytes = json_byte_len(&body);
            if next_bytes >= bytes {
                break;
            }
            bytes = next_bytes;
        }
        (body, bytes)
    };
    Some(StoredDetail {
        edge: super::graph::event_key(event),
        source: source.into(),
        source_port: source_port.into(),
        target: target.into(),
        target_port: target_port.into(),
        edge_revision,
        body,
        bytes,
        finished_at,
        seq: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, target: &str) -> Value {
        json!({"event_id":id,"source":"t1","target":target,"source_port":"out","target_port":"in",
            "edge_revision":1,"run_id":"r","type":"message","created":1.0})
    }

    #[test]
    fn delete_scope_includes_omitted_events_but_excludes_the_prior_wire() {
        let mut journal = Journal::with_limits(2, 3);
        let key = "t1/out>t2/in";
        let edges = BTreeMap::from([(key.to_owned(), json!({"created_revision":2}))]);
        journal.record(&event("old", "t2"), "sent", false);
        let mut hidden = event("hidden", "t2");
        hidden["edge_revision"] = json!(2);
        journal.record(&hidden, "sent", false);
        for n in 0..1000 {
            let mut row = event(&format!("pending-{n}"), "t2");
            row["edge_revision"] = json!(3);
            journal.record(&row, "queued in Graffitty", true);
        }
        let snapshot = journal.snapshot(key, &edges);
        assert_eq!(snapshot["omitted"], 2);
        let scope = &snapshot["by_edge"][key]["delete_scope"];
        assert_eq!(scope["history_token"], deletion_token(vec!["hidden"]));
        let mut next = event("replacement", "t2");
        next["edge_revision"] = json!(3);
        journal.remove_finished(&HashSet::from(["hidden".into()]));
        journal.record(&next, "sent", false);
        let changed = journal.snapshot(key, &edges);
        assert_eq!(changed["events"], snapshot["events"]);
        let current = &changed["by_edge"][key]["delete_scope"];
        assert_ne!(current["history_token"], scope["history_token"]);
        assert_eq!(current["pending_token"], scope["pending_token"]);
    }

    /// Every step that changes the snapshot changes the stamp: a caller
    /// holding a stamp never misses a journal change. A step that changes
    /// nothing keeps it, so an unchanged journal is never rebuilt.
    #[test]
    fn the_stamp_changes_with_every_journal_change() {
        let mut journal = Journal::with_limits(2, 3);
        let mut other = Journal::with_limits(2, 3);
        let mut seen = (journal.stamp(), journal.snapshot("", &BTreeMap::new()));
        let mut step = |journal: &Journal, name: &str, changes: bool| {
            let now = (journal.stamp(), journal.snapshot("", &BTreeMap::new()));
            assert_eq!(now.1 != seen.1, changes, "{name}: snapshot");
            assert_eq!(now.0 != seen.0, changes, "{name}: stamp");
            seen = now;
        };
        journal.record(&event("a", "t2"), "queued in Graffitty", true);
        step(&journal, "record", true);
        journal.record(&event("a", "t2"), "queued in Graffitty", true);
        step(&journal, "the same status again", false);
        for transition in 0..4 {
            journal.record(&event("a", "t2"), &format!("waiting: {transition}"), true);
            step(&journal, "a transition past the limit", true);
        }
        journal.started("t2", "[Graffitty message from t1; event a; run r]\ntext");
        step(&journal, "started", true);
        journal.record(&event("a", "t2"), "failed: late", false);
        step(&journal, "after received in conversation", false);
        journal.started("t2", "no header");
        step(&journal, "a prompt from elsewhere", false);
        for id in ["b", "c", "d"] {
            journal.record(&event(id, "t2"), "delivered", false);
            step(&journal, "history trimmed", true);
        }
        journal.record(&event("e", "t3"), "queued in Graffitty", true);
        step(&journal, "pending for t3", true);
        journal.request_removal(&HashSet::from(["e".to_owned()]), &HashSet::new());
        step(&journal, "removal requested", true);
        journal.request_removal(&HashSet::from(["e".to_owned()]), &HashSet::new());
        step(&journal, "removal requested again", false);
        journal.remove_finished(&HashSet::from(["c".to_owned()]));
        step(&journal, "remove finished", true);
        let before = other.stamp();
        journal.transfer_pending(&HashSet::from(["t3".to_owned()]), &HashSet::new(), &mut other);
        step(&journal, "transfer out", true);
        assert_ne!(other.stamp(), before, "the receiving journal changed too");
    }

    /// A new journal (a replaced or restored graph) never repeats a stamp,
    /// even with equal content.
    #[test]
    fn every_journal_has_its_own_stamp() {
        let (one, two) = (Journal::default(), Journal::default());
        assert_eq!(one.snapshot("", &BTreeMap::new()), two.snapshot("", &BTreeMap::new()));
        assert_ne!(one.stamp(), two.stamp());
    }

    #[test]
    fn detail_reports_depth_loss_even_when_the_body_fits() {
        let nested = |depth: usize, leaf: Value| {
            (0..depth).fold(leaf, |value, _| Value::Array(vec![value]))
        };
        for field in ["payload", "content"] {
            for (depth, leaf, truncated) in [
                (MAX_JSON_DEPTH - 1, json!("visible"), false),
                (MAX_JSON_DEPTH, Value::Null, false),
                (MAX_JSON_DEPTH, json!("omitted"), true),
            ] {
                let mut input = event("depth", "t2");
                input[field] = nested(depth, leaf.clone());
                let detail = build_stored_detail(&input, DETAIL_ENTRY_BYTE_LIMIT, None).unwrap();
                assert_eq!(detail.body["truncated"], truncated, "{field} at depth {depth}");
                assert_eq!(detail.body[field], nested(depth, if truncated { Value::Null } else { leaf }));
                assert_eq!(detail.bytes, json_byte_len(&detail.body));
            }
        }
    }

    #[test]
    fn detail_requires_room_for_its_envelope() {
        let mut input = event("small", "t2");
        input["text"] = json!("some text");
        assert!(build_stored_detail(&input, 1, None).is_none());
    }

    #[test]
    fn detail_trimming_preserves_utf8_markup_json_and_strips_sensitive_metadata() {
        let mut journal = Journal::with_limits(10, 5);
        journal.set_detail_limits(360, 4096, 60.0);
        let rich = json!({
            "event_id": "m1",
            "source": "t1",
            "target": "t2",
            "source_port": "out",
            "target_port": "in",
            "edge_revision": 1,
            "run_id": "r1",
            "type": "message",
            "text": "한글 <span>hello</span> [color=#ff0000]world[/color] &amp; ".repeat(12),
            "payload": {
                "keep": "visible",
                "api_key": "sk-secret",
                "Authorization": "Bearer abc",
                "transcript_path": "/Users/test/rollout.jsonl",
                "sessions": [{"id": "s1", "path": "/tmp/session.jsonl", "checkpoint": {"byte_offset": 99}}]
            },
            "content": [{"type": "text", "text": "<b>block</b> ".repeat(30)}],
            "sessions": [{"id": "s1", "path": "/tmp/top-secret.jsonl"}]
        });
        journal.record(&rich, "queued in Graffitty", true);
        // Normal snapshots remain strictly metadata-only.
        let snap = journal.snapshot("", &BTreeMap::new());
        let row = &snap["events"][0];
        assert!(row.get("text").is_none() && row.get("payload").is_none() && row.get("content").is_none());

        let detail = journal
            .message_detail("m1", "t1", "out", "t2", "in", 1, 1, super::super::graph::now())
            .expect("stored detail");
        assert_eq!(detail["event_id"], "m1");
        assert_eq!(detail["truncated"], true);
        assert!(json_byte_len(&detail) <= 360, "entry exceeded byte cap: {}", json_byte_len(&detail));
        let serialized = detail.to_string();
        for forbidden in ["sk-secret", "Bearer", "rollout.jsonl", "session.jsonl", "top-secret.jsonl", "checkpoint"] {
            assert!(!serialized.contains(forbidden), "leaked {forbidden} in {serialized}");
        }
        // Trimmed text must not end mid-tag or mid-entity.
        let (cut_html, truncated) = trim_str_utf8_markup("Hello <span class=\"a\">world</span>", 12);
        assert!(truncated);
        assert_eq!(cut_html, "Hello ");
        let (cut_bb, truncated) = trim_str_utf8_markup("Hello [color=#ff0000]red[/color]", 14);
        assert!(truncated);
        assert_eq!(cut_bb, "Hello ");
        let (cut_entity, truncated) = trim_str_utf8_markup("Tom &amp; Jerry", 7);
        assert!(truncated);
        assert_eq!(cut_entity, "Tom ");
        let (cut_math, truncated) = trim_str_utf8_markup("a < b and c > d", 10);
        assert!(truncated);
        assert_eq!(cut_math, "a < b and ");
        let (cut_utf8, truncated) = trim_str_utf8_markup("한글테스트", 7);
        assert!(truncated);
        assert_eq!(cut_utf8, "한글");
    }

    fn stored(bytes: usize, finished: bool) -> StoredDetail {
        StoredDetail {
            edge: "t1/out>t2/in".into(),
            source: "t1".into(),
            source_port: "out".into(),
            target: "t2".into(),
            target_port: "in".into(),
            edge_revision: 1,
            body: Value::Null,
            bytes,
            finished_at: finished.then_some(1.0),
            seq: 0,
        }
    }

    fn assert_detail_indexes(journal: &Journal) {
        assert_eq!(journal.detail_order.len(), journal.details.len());
        assert_eq!(journal.detail_bytes, journal.details.values().map(|d| d.bytes).sum::<usize>());
        for (seq, id) in &journal.detail_order {
            assert_eq!(journal.details[id].seq, *seq);
        }
        let mut finished: Vec<_> = journal.details.values().filter(|d| d.finished_at.is_some()).map(|d| d.seq).collect();
        finished.sort_unstable();
        assert_eq!(journal.finished_details.keys().copied().collect::<Vec<_>>(), finished);
    }

    /// Oldest finished first, then oldest pending; a re-inserted id moves to the back.
    #[test]
    fn detail_eviction_prefers_oldest_finished_then_oldest_pending() {
        let mut journal = Journal::with_limits(10, 5);
        journal.set_detail_limits(100, 40, 10.0);
        journal.insert_detail("p1", stored(10, false));
        journal.insert_detail("f1", stored(10, true));
        journal.insert_detail("p2", stored(10, false));
        journal.insert_detail("f2", stored(10, true));
        journal.insert_detail("p3", stored(10, false));
        assert!(!journal.details.contains_key("f1"));
        assert_detail_indexes(&journal);
        journal.insert_detail("p4", stored(10, false));
        assert!(!journal.details.contains_key("f2"));
        journal.insert_detail("p1", stored(10, false));
        journal.insert_detail("p5", stored(10, false));
        let ids: Vec<_> = journal.detail_order.values().cloned().collect();
        assert_eq!(ids, ["p3", "p4", "p1", "p5"], "p2 is the oldest pending once no finished remain");
        assert_detail_indexes(&journal);
    }

    /// A full cache of pending fan-out evicts in O(log n): 20k inserts at the
    /// cap, then node removal, finish without rescanning the order per entry.
    #[test]
    fn pending_fanout_at_the_byte_cap_evicts_and_removes_in_order() {
        let mut journal = Journal::with_limits(10, 5);
        journal.set_detail_limits(100, 1_000, 10.0);
        for n in 0..20_000 {
            journal.insert_detail(&format!("e{n}"), stored(10, false));
        }
        assert_eq!(journal.detail_stats(), (100, 1_000));
        assert_eq!(journal.detail_order.first_key_value().map(|(_, id)| id.as_str()), Some("e19900"));
        assert_detail_indexes(&journal);
        journal.remove_details_for_node("t2");
        assert_eq!(journal.detail_stats(), (0, 0));
        assert!(journal.detail_order.is_empty() && journal.finished_details.is_empty());
    }

    #[test]
    fn detail_cache_enforces_total_byte_cap_deletion_and_ttl_expiry() {
        let mut journal = Journal::with_limits(10, 5);
        journal.set_detail_limits(256, 400, 10.0);
        let msg = |id: &str, text: &str| {
            json!({
                "event_id": id,
                "source": "t1",
                "target": "t2",
                "source_port": "out",
                "target_port": "in",
                "edge_revision": 1,
                "run_id": "r1",
                "type": "message",
                "text": text,
                "payload": null,
                "content": []
            })
        };
        let t0 = super::super::graph::now();
        journal.record(&msg("e1", &"a".repeat(120)), "delivered", false);
        journal.record(&msg("e2", &"b".repeat(120)), "delivered", false);
        journal.record(&msg("e3", &"c".repeat(120)), "delivered", false);
        let (count, bytes) = journal.detail_stats();
        assert!(bytes <= 400, "total bytes {bytes} exceeded cap");
        assert!(count <= 2, "oldest finished entry should be evicted: count={count}");
        assert!(journal.message_detail("e1", "t1", "out", "t2", "in", 1, 1, t0).is_none());
        assert!(journal.message_detail("e3", "t1", "out", "t2", "in", 1, 1, t0).is_some());
        // TTL expiry cleans up finished details once age >= ttl.
        journal.expire_details_at(t0 + 11.0);
        assert_eq!(journal.detail_stats(), (0, 0));
        assert!(journal.message_detail("e3", "t1", "out", "t2", "in", 1, 1, t0 + 11.0).is_none());
    }
}
