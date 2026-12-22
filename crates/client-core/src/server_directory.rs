//! Shared remote server list ordering and connect-order policy
//! (`DesktopServers.gd`, `RemoteManager.gd`, `RemoteViewState.gd`, and GPUI `servers.rs`).
//!
//! Pure Rust (no UI, network, credential store, or retry timer dependencies).
//! Persistence and on-disk reordering stay in `graffitty_transport::client`;
//! reconnect backoff stays in `graffitty_transport::client::reconnect_delay`.
use std::collections::{HashMap, HashSet};

/// Maximum number of recently viewed saved servers retained in `remote-views.json`
/// (`RemoteViewState.RECENT_LIMIT`).
pub const RECENT_LIMIT: usize = 4;

/// Mobile/home launch restore plan (`RemoteManager._restore_recent_connections`
/// and GPUI `servers::launch_plan`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchPlan {
    /// Servers to dial at launch, most-recently-watched first, then remaining
    /// eligible saved servers in saved order; skips `ssh://` and `connected`.
    pub connect: Vec<String>,
    /// Recent saved non-SSH servers eligible to auto-open on startup, newest first.
    pub candidates: Vec<String>,
}

/// Deterministic merge of saved server order and discovered/active unsaved URLs
/// (`DesktopServers._refresh_list`, GPUI `Chooser::reload`).
///
/// Saved URLs come first in saved order (deduplicated, non-empty); any URLs in
/// `discovered` not already present follow in their input order (deduplicated).
pub fn merge_saved_order(saved_order: &[String], discovered: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut merged = Vec::with_capacity(saved_order.len() + discovered.len());
    for url in saved_order.iter().chain(discovered.iter()) {
        if !url.is_empty() && seen.insert(url.as_str()) {
            merged.push(url.clone());
        }
    }
    merged
}

/// Permutation of `0..present.len()` that orders `present` by `saved_order`
/// (`RemoteManager.saved_servers_reordered`).
///
/// Entries present in `saved_order` come first in `saved_order`'s order;
/// entries absent from `saved_order` (including empty or unsaved/transient
/// entries) follow in their original relative index order.
pub fn order_by_saved(saved_order: &[String], present: &[String]) -> Vec<usize> {
    let mut ranks: HashMap<&str, usize> = HashMap::with_capacity(saved_order.len());
    for (rank, url) in saved_order.iter().enumerate() {
        if !url.is_empty() {
            ranks.entry(url.as_str()).or_insert(rank);
        }
    }
    let mut indices: Vec<usize> = (0..present.len()).collect();
    indices.sort_by_key(|&i| {
        let url = present[i].as_str();
        let rank = if url.is_empty() {
            usize::MAX
        } else {
            ranks.get(url).copied().unwrap_or(usize::MAX)
        };
        (rank, i)
    });
    indices
}

/// Deterministic connect queue from `ordered` server URLs, omitting any URL
/// already in `skip` (connected, in-flight, or ineligible) and deduplicating
/// (`DesktopServers._connect_all`, `RemoteManager._connect_all`, GPUI
/// `Chooser::connect_all` / `connect_all_home`).
pub fn connect_order(ordered: &[String], skip: &[String]) -> Vec<String> {
    let skipped: HashSet<&str> = skip.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut queue = Vec::new();
    for url in ordered {
        if !url.is_empty() && !skipped.contains(url.as_str()) && seen.insert(url.as_str()) {
            queue.push(url.clone());
        }
    }
    queue
}

/// Launch restore connect order and auto-open candidates for saved WebSocket
/// servers (`RemoteManager._restore_recent_connections` and GPUI `launch_plan`).
///
/// - `ssh://` URLs are excluded (interactive sign-in only).
/// - `candidates` lists recent saved non-SSH servers, newest first (even if
///   already connected, so startup can open an already-connected recent server).
/// - `connect` dials `candidates` first, then remaining saved non-SSH servers
///   in saved order, skipping every URL in `connected`.
pub fn launch_connect_plan(
    saved: &[String],
    recent: &[String],
    connected: &[String],
) -> LaunchPlan {
    let mut eligible_set = HashSet::new();
    let mut eligible = Vec::new();
    for url in saved {
        if !url.is_empty()
            && !url.starts_with("ssh://")
            && eligible_set.insert(url.as_str())
        {
            eligible.push(url.clone());
        }
    }

    let mut candidate_set = HashSet::new();
    let mut candidates = Vec::new();
    for url in recent {
        if eligible_set.contains(url.as_str()) && candidate_set.insert(url.as_str()) {
            candidates.push(url.clone());
        }
    }

    let ordered: Vec<String> = candidates
        .iter()
        .cloned()
        .chain(
            eligible
                .into_iter()
                .filter(|url| !candidate_set.contains(url.as_str())),
        )
        .collect();
    let connect = connect_order(&ordered, connected);

    LaunchPlan {
        connect,
        candidates,
    }
}

/// Sanitizes `recent_connections` to unique, non-empty URLs capped at
/// [`RECENT_LIMIT`] (`RemoteViewState._init`, GPUI `servers::recent_connections`).
pub fn normalize_recent_connections(recent: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(RECENT_LIMIT);
    for url in recent {
        if !url.is_empty() && seen.insert(url.as_str()) {
            normalized.push(url.clone());
            if normalized.len() == RECENT_LIMIT {
                break;
            }
        }
    }
    normalized
}

/// Updates `recent_connections` on remember (moves `url` to front, capped at
/// [`RECENT_LIMIT`]) or forget (removes `url`) (`RemoteViewState.remember_connection`
/// / `forget_connection`, GPUI `servers::update_recent_servers`).
pub fn update_recent_connections(recent: &[String], url: &str, remember: bool) -> Vec<String> {
    let mut next = normalize_recent_connections(recent);
    next.retain(|known| known != url);
    if remember && !url.is_empty() {
        next.insert(0, url.to_owned());
        next.truncate(RECENT_LIMIT);
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn merge_saved_order_keeps_saved_order_then_discovered_without_duplicates() {
        let saved = s(&["wss://b", "wss://a", "wss://b", ""]);
        let discovered = s(&["wss://a", "ws://extra-1", "wss://b", "ws://extra-2", "ws://extra-1", ""]);
        assert_eq!(
            merge_saved_order(&saved, &discovered),
            s(&["wss://b", "wss://a", "ws://extra-1", "ws://extra-2"])
        );
        assert_eq!(merge_saved_order(&[], &s(&["ws://x", "ws://y"])), s(&["ws://x", "ws://y"]));
        assert_eq!(merge_saved_order(&s(&["ws://x"]), &[]), s(&["ws://x"]));
    }

    #[test]
    fn order_by_saved_sorts_known_urls_first_and_preserves_unsaved_order() {
        let saved = s(&["wss://first", "wss://missing", "wss://second"]);
        let present = s(&["ws://unsaved-1", "wss://second", "ws://unsaved-2", "wss://first", ""]);
        let indices = order_by_saved(&saved, &present);
        assert_eq!(indices, vec![3, 1, 0, 2, 4]);
        let ordered: Vec<&str> = indices.iter().map(|&i| present[i].as_str()).collect();
        assert_eq!(ordered, ["wss://first", "wss://second", "ws://unsaved-1", "ws://unsaved-2", ""]);

        // Empty saved order keeps present order untouched.
        assert_eq!(order_by_saved(&[], &present), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn connect_order_skips_already_connected_and_deduplicates() {
        let ordered = s(&["wss://a", "wss://b", "wss://c", "wss://a", ""]);
        let connected = s(&["wss://b"]);
        assert_eq!(connect_order(&ordered, &connected), s(&["wss://a", "wss://c"]));
        assert!(connect_order(&ordered, &s(&["wss://a", "wss://b", "wss://c"])).is_empty());
    }

    #[test]
    fn launch_connect_plan_dials_recent_websocket_servers_first_and_skips_connected_and_ssh() {
        let saved = s(&["ws://a:7183", "ssh://me@b", "ws://c:7183", "wss://d"]);
        let recent = s(&["wss://d", "ws://gone:7183", "ssh://me@b", "ws://c:7183", "wss://d"]);
        let plan = launch_connect_plan(&saved, &recent, &[]);
        assert_eq!(plan.connect, s(&["wss://d", "ws://c:7183", "ws://a:7183"]));
        assert_eq!(plan.candidates, s(&["wss://d", "ws://c:7183"]));

        // Already-connected recent server stays a restore candidate, but is not redialed.
        let partial = launch_connect_plan(&saved, &recent, &s(&["ws://c:7183"]));
        assert_eq!(partial.connect, s(&["wss://d", "ws://a:7183"]));
        assert_eq!(partial.candidates, s(&["wss://d", "ws://c:7183"]));

        // No recent history still dials eligible saved servers in saved order, opening nothing.
        let cold = launch_connect_plan(&saved, &[], &[]);
        assert_eq!(cold.connect, s(&["ws://a:7183", "ws://c:7183", "wss://d"]));
        assert!(cold.candidates.is_empty());

        // Empty saved list connects nothing even when recent history exists.
        assert_eq!(launch_connect_plan(&[], &s(&["ws://a:7183"]), &[]), LaunchPlan::default());
    }

    #[test]
    fn recent_connections_normalize_and_update_within_limit() {
        let raw = s(&["ws://a", "ws://b", "ws://a", "", "ws://c", "ws://d", "ws://e"]);
        assert_eq!(normalize_recent_connections(&raw), s(&["ws://a", "ws://b", "ws://c", "ws://d"]));

        let remembered = update_recent_connections(&s(&["ws://a", "ws://b", "ws://c", "ws://d"]), "ws://e", true);
        assert_eq!(remembered, s(&["ws://e", "ws://a", "ws://b", "ws://c"]));

        let promoted = update_recent_connections(&remembered, "ws://b", true);
        assert_eq!(promoted, s(&["ws://b", "ws://e", "ws://a", "ws://c"]));

        let forgotten = update_recent_connections(&promoted, "ws://e", false);
        assert_eq!(forgotten, s(&["ws://b", "ws://a", "ws://c"]));

        // Empty URL is ignored on remember.
        assert_eq!(update_recent_connections(&forgotten, "", true), forgotten);
    }
}
