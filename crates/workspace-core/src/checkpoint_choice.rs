//! What a person picks when they save or restore a checkpoint: one entry of
//! the history, and which of its sessions.
use crate::checkpoint_preview::{Counts, Preview};
use serde_json::Value;
use std::collections::BTreeSet;

/// The checked sessions. A session is checked until someone clears it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    ids: Vec<String>,
    cleared: BTreeSet<String>,
}

/// The "All sessions" box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum All {
    None,
    Some,
    All,
}

impl Choice {
    /// Lists `preview`'s sessions. Those cleared before stay cleared, so a
    /// refresh keeps the choice. Start another checkpoint from the default.
    pub fn list(&mut self, preview: &Preview) {
        self.ids = preview.sessions.iter().map(|session| session.id.clone()).collect();
        self.cleared.retain(|id| self.ids.contains(id));
    }

    pub fn has(&self, id: &str) -> bool {
        !self.cleared.contains(id) && self.ids.iter().any(|listed| listed == id)
    }

    pub fn toggle(&mut self, id: &str) {
        if !self.cleared.remove(id) && self.ids.iter().any(|listed| listed == id) {
            self.cleared.insert(id.to_owned());
        }
    }

    /// Checks every session, or clears them all when all are checked.
    pub fn toggle_all(&mut self) {
        self.cleared = if self.all() == All::All { self.ids.iter().cloned().collect() } else { BTreeSet::new() };
    }

    pub fn all(&self) -> All {
        match self.cleared.len() {
            0 if !self.ids.is_empty() => All::All,
            cleared if cleared < self.ids.len() => All::Some,
            _ => All::None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.all() == All::None
    }

    /// The `sessions` of a request. None is every session, including one that
    /// opened after the list was drawn.
    pub fn request(&self) -> Option<Vec<String>> {
        (self.all() != All::All).then(|| self.ids.iter().filter(|id| self.has(id)).cloned().collect())
    }

    /// What the checked sessions hold.
    pub fn counts(&self, preview: &Preview) -> Counts {
        preview.sessions.iter().filter(|session| self.has(&session.id)).map(|session| session.counts()).fold(
            Counts::default(),
            |sum, one| Counts {
                sessions: sum.sessions + one.sessions,
                tabs: sum.tabs + one.tabs,
                panes: sum.panes + one.panes,
                agents: sum.agents + one.agents,
            },
        )
    }
}

/// One saved checkpoint in the history.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    pub name: Option<String>,
    pub saved_at: i64,
    pub counts: Counts,
}

/// The history as the server or `gft checkpoint list` reports it, newest
/// first. None when it is not a list of checkpoints.
pub fn entries(list: &Value) -> Option<Vec<Entry>> {
    list.as_array()?
        .iter()
        .map(|entry| {
            let count = |key: &str| Some(entry[key].as_u64()? as usize);
            Some(Entry {
                path: entry["path"].as_str()?.to_owned(),
                name: entry["name"].as_str().filter(|name| !name.is_empty()).map(str::to_owned),
                saved_at: entry["saved_at"].as_i64()?,
                counts: Counts { sessions: count("windows")?, tabs: count("tabs")?, panes: count("panes")?, agents: count("agents")? },
            })
        })
        .collect()
}

/// A checkpoint's age in its largest unit: `<1m`, `5m`, `3h`, `2d`, `6w`.
pub fn age(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    let days = minutes / 1440;
    match minutes {
        0 => "<1m".to_owned(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ if days < 14 => format!("{days}d"),
        _ if days < 61 => format!("{}w", days / 7),
        _ if days < 365 => format!("{}mo", days / 30),
        _ => format!("{}y", days / 365),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkpoint_preview::{Session, Tab};
    use serde_json::json;

    fn preview(ids: &[&str]) -> Preview {
        let session = |id: &&str| Session { id: (*id).into(), tabs: vec![Tab::default(); 2], ..Default::default() };
        Preview { name: None, sessions: ids.iter().map(session).collect() }
    }

    #[test]
    fn every_session_is_checked_until_cleared() {
        let shown = preview(&["$1", "$2", "$3"]);
        let mut choice = Choice::default();
        assert_eq!(choice.all(), All::None);
        choice.list(&shown);
        assert_eq!((choice.all(), choice.request()), (All::All, None));
        choice.toggle("$2");
        assert_eq!((choice.all(), choice.request()), (All::Some, Some(vec!["$1".into(), "$3".into()])));
        let counts = choice.counts(&shown);
        assert_eq!((counts.sessions, counts.tabs), (2, 4));
        choice.toggle("$2");
        assert_eq!(choice.all(), All::All);
        choice.toggle("unlisted");
        assert_eq!(choice.all(), All::All);
    }

    #[test]
    fn the_all_box_checks_a_partial_choice_first() {
        let mut choice = Choice::default();
        choice.list(&preview(&["$1", "$2"]));
        choice.toggle("$1");
        choice.toggle_all();
        assert_eq!(choice.all(), All::All);
        choice.toggle_all();
        assert!(choice.is_empty() && choice.request() == Some(vec![]));
        choice.toggle_all();
        assert_eq!(choice.all(), All::All);
    }

    #[test]
    fn a_refresh_keeps_cleared_sessions_and_checks_new_ones() {
        let mut choice = Choice::default();
        choice.list(&preview(&["$1", "$2"]));
        choice.toggle("$1");
        choice.list(&preview(&["$1", "$3"]));
        assert!(!choice.has("$1") && choice.has("$3") && !choice.has("$2"));
        choice.list(&preview(&["$3"]));
        assert_eq!(choice.all(), All::All);
    }

    #[test]
    fn history_entries_keep_their_name_and_counts() {
        let row = json!({"path": "/a.json", "name": "Before the move", "saved_at": 7, "windows": 1, "tabs": 2, "panes": 3, "agents": 4});
        let mut unnamed = row.clone();
        unnamed["name"] = Value::Null;
        let listed = entries(&json!([row, unnamed])).unwrap();
        assert_eq!(listed[0].name.as_deref(), Some("Before the move"));
        assert_eq!(listed[0].counts, Counts { sessions: 1, tabs: 2, panes: 3, agents: 4 });
        assert_eq!(listed[1].name, None);
        assert_eq!(entries(&json!([])), Some(vec![]));
        assert_eq!(entries(&Value::Null), None);
        assert_eq!(entries(&json!([{"path": "/a.json"}])), None);
    }

    #[test]
    fn ages_use_their_largest_unit() {
        let day = 86400;
        for (seconds, shown) in [
            (-60, "<1m"), (59, "<1m"), (90, "1m"), (7200, "2h"), (3 * day, "3d"), (52 * day, "7w"), (90 * day, "3mo"), (400 * day, "1y"),
        ] {
            assert_eq!(age(seconds), shown);
        }
    }
}
