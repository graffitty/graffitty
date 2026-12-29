//! An agent keeps its identity while its session and presenting window change.
use crate::agents_tree::{Edge, Node};
use serde_json::Value;
use std::rc::Rc;

/// Each live window retains the highest revision it learned from any
/// attachment in its epoch, even when the first recipient disconnects.
#[derive(Default, Clone)]
pub struct Inventory {
    pub revision: u64,
    pub sessions: Rc<Value>,
}

impl Inventory {
    pub fn receive(&mut self, revision: u64, sessions: &Value) -> bool {
        if revision < self.revision || !valid(sessions) {
            return false;
        }
        if revision == self.revision && self.sessions.as_ref() == sessions {
            return false;
        }
        self.revision = revision;
        self.sessions = Rc::new(sessions.clone());
        true
    }

    pub fn share(&self, peer: &mut Self) {
        if self.revision > peer.revision
            || (self.revision == peer.revision && peer.sessions.is_null())
        {
            *peer = self.clone();
        }
    }
}

fn valid(sessions: &Value) -> bool {
    sessions.as_array().is_some_and(|rows| {
        rows.iter().all(|s| {
            s["id"].as_str().is_some_and(|id| !id.is_empty())
                && (s["agents"].is_null()
                    || s["agents"]
                        .as_array()
                        .is_some_and(|agents| agents.iter().all(|agent| agent["pane"].is_u64())))
        })
    })
}

pub const MARK: char = '\u{1f}';

pub fn route(group: &str, epoch: &str, session: &str, pane: &str) -> String {
    format!("{group}{MARK}{epoch}{MARK}{session}/{pane}")
}

pub fn split(route: &str) -> Option<(&str, &str, &str)> {
    let (group, rest) = route.split_once(MARK)?;
    let (epoch, address) = rest.split_once(MARK)?;
    Some((group, epoch, address))
}

pub fn pin_key(route: &str) -> Option<String> {
    let (group, epoch, address) = split(route)?;
    let (_, key) = address.rsplit_once('/')?;
    graffitty_protocol::pane_id::parse(key)?;
    (!epoch.is_empty()).then(|| format!("{group}{MARK}{epoch}{MARK}{key}"))
}

/// Select only among live attachments to one server epoch.
pub fn newest<'a>(sources: impl Iterator<Item = (u64, &'a Value)>) -> Option<usize> {
    sources
        .enumerate()
        .filter(|(_, (_, sessions))| valid(sessions))
        .max_by_key(|(_, (revision, _))| *revision)
        .map(|(i, _)| i)
}

pub fn destination<'a>(sessions: impl Iterator<Item = &'a str>, target: &str) -> Option<usize> {
    sessions
        .enumerate()
        .min_by_key(|(_, session)| *session != target)
        .map(|(i, _)| i)
}

pub fn tree(value: &Value) -> (Vec<Node>, Vec<Edge>) {
    fn entries<T: serde::de::DeserializeOwned>(v: &Value) -> Vec<T> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect()
    }
    (entries(&value["nodes"]), entries(&value["edges"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pins_survive_transfer_but_not_restart() {
        let pin = |epoch, ws| pin_key(&route("group", epoch, ws, "t7"));
        assert_eq!(pin("one", "a"), pin("one", "b"));
        assert_ne!(pin("two", "a"), pin("one", "a"));
        assert_eq!(pin("", "a"), None);
    }

    #[test]
    fn latest_valid_inventory_wins_independent_of_focus() {
        let valid = json!([{"id":"a"}]);
        let invalid = json!([{"id":null}]);
        assert_eq!(
            newest([(2, &valid), (4, &valid), (5, &invalid)].into_iter()),
            Some(1)
        );
        assert_eq!(newest([(4, &valid), (2, &valid)].into_iter()), Some(0));
        assert_eq!(newest([(6, &json!([]))].into_iter()), Some(0));
    }

    #[test]
    fn losing_the_first_recipient_cannot_resurrect_a_removed_agent() {
        let mut late = Inventory::default();
        let mut fresh = Inventory::default();
        let origin = json!([{"id":"a","agents":[{"pane":7}]}]);
        let moved = json!([{"id":"b","agents":[{"pane":7}]}]);
        late.receive(1, &json!([]));
        fresh.receive(2, &origin);
        fresh.share(&mut late);
        fresh.receive(3, &moved);
        fresh.share(&mut late);
        assert!(!late.receive(2, &origin));
        assert_eq!(late.sessions.as_ref(), &moved);
        fresh.receive(4, &json!([]));
        fresh.share(&mut late);
        drop(fresh);
        assert!(!late.receive(3, &moved));
        assert!(!late.receive(5, &json!([{"id":"b","agents":[{}]}])));
        assert_eq!(late.sessions.as_ref(), &json!([]));
    }

    #[test]
    fn prefer_attached_session_before_switching() {
        let select = |ws| destination(["A", "B", "C"].into_iter(), ws);
        assert_eq!(select("B"), Some(1));
        assert_eq!(select("D"), Some(0));
        assert_eq!(select("A"), Some(0));
    }

    #[test]
    fn malformed_items_do_not_destroy_a_tree() {
        let (nodes, edges) = tree(
            &json!({"nodes":[{"key":"t1","kind":"agent"},null,{"key":"t2","kind":"agent"}],
            "edges":[42,{"from":"t1","to":"t2"}]}),
        );
        assert_eq!((nodes.len(), edges.len()), (2, 1));
        assert!(tree(&json!({"edges":{"from":"t1","to":"t2"}})).1.is_empty());
    }
}
