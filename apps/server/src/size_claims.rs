//! Track which client last sized each tab's shared main area.
//! A frontend can claim the tab it shows in Main when it fits the main
//! view to its window. The latest claim wins, whatever pane other
//! clients focus, once the owner showing that tab has had no input
//! (key, click, scroll, touch) for `typing_guard::QUIET`. Two people
//! on two devices therefore cannot resize each other's terminals back
//! and forth.
//!
//! Other clients letterbox that area. Closing the claimant ends the
//! claim and preserves the last size.
use crate::typing_guard::Gate;
use serde_json::Value;
use std::{collections::BTreeMap, time::Instant};

#[derive(Default)]
pub struct Claims {
    views: BTreeMap<u64, (String, u64, String)>,
    owners: BTreeMap<(String, u64), u64>,
    activity: BTreeMap<u64, Gate>,
}

impl Claims {
    /// Input on this client's window holds its claims for `QUIET`.
    pub fn activity(&mut self, client: u64, now: Instant) {
        self.activity.entry(client).or_default().human(now);
    }
    pub fn claim(&mut self, workspace: &str, tab: u64, client: u64) {
        self.owners.insert((workspace.into(), tab), client);
    }
    pub fn present(&mut self, client: u64, view: Option<(String, u64, String)>) {
        if let Some(view) = view {
            self.views.insert(client, view);
        } else {
            self.views.remove(&client);
        }
    }
    /// Clients showing this tab, those with a pane in Main first.
    pub fn showing(&self, workspace: &str, tab: u64) -> Vec<u64> {
        let mut clients: Vec<_> = self.views.iter()
            .filter(|(_, (name, id, _))| name == workspace && *id == tab)
            .map(|(client, (_, _, focus))| (focus.is_empty(), *client))
            .collect();
        clients.sort();
        clients.into_iter().map(|(_, client)| client).collect()
    }
    fn shown_focus(&self, workspace: &str, tab: u64, client: u64) -> Option<&str> {
        self.views.get(&client)
            .filter(|(name, id, _)| name == workspace && *id == tab)
            .map(|(_, _, focus)| focus.as_str())
    }
    fn shows_main(&self, workspace: &str, tab: u64, client: u64) -> bool {
        self.shown_focus(workspace, tab, client).is_some_and(|focus| !focus.is_empty())
    }
    /// Only the owner in Main can passively refit a claimed tab to its window.
    pub fn can_refit(&self, workspace: &str, tab: u64, client: u64) -> bool {
        self.owners.get(&(workspace.to_owned(), tab))
            .is_none_or(|owner| *owner == client && self.shows_main(workspace, tab, client))
    }
    /// A visible owner can resize a pane while dragging it in Main or Overview.
    /// Unclaimed tabs also accept dimensions from standalone protocol clients.
    pub fn can_resize_pane(&self, workspace: &str, tab: u64, client: u64) -> bool {
        self.owners.get(&(workspace.to_owned(), tab))
            .is_none_or(|owner| *owner == client && self.shown_focus(workspace, tab, client).is_some())
    }
    /// The client shows this tab with a pane in Main (not Overview), and no
    /// other owner showing it had input within `QUIET`.
    pub fn can_fit(&self, workspace: &str, tab: u64, client: u64, now: Instant) -> bool {
        let held = self.owners.get(&(workspace.to_owned(), tab))
            .filter(|owner| **owner != client && self.shows_main(workspace, tab, **owner))
            .and_then(|owner| self.activity.get(owner))
            .is_some_and(|gate| !gate.remaining(now).is_zero());
        self.shows_main(workspace, tab, client) && !held
    }
    pub fn release(&mut self, client: u64) {
        self.views.remove(&client);
        self.activity.remove(&client);
        self.owners.retain(|_, owner| *owner != client);
    }
    /// Mark each topology tab "self", "other" or "none" for the receiving client,
    /// forgetting claims on tabs that closed or moved to another workspace.
    pub fn annotate(&mut self, topology: &mut Value, workspace: &str, client: u64) {
        let Some(tabs) = topology.get_mut("tabs").and_then(Value::as_array_mut) else { return };
        let live: Vec<u64> = tabs.iter().filter_map(|tab| tab["id"].as_u64()).collect();
        self.owners.retain(|(name, tab), _| name != workspace || live.contains(tab));
        for tab in tabs {
            let Some(id) = tab["id"].as_u64() else { continue };
            tab["size_owner"] = match self.owners.get(&(workspace.to_string(), id)) {
                Some(owner) if *owner == client => "self",
                Some(_) => "other",
                None => "none",
            }
            .into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn roles(claims: &mut Claims, client: u64) -> Vec<String> {
        let mut topology = json!({"tabs":[{"id":1},{"id":2}]});
        claims.annotate(&mut topology, "main", client);
        topology["tabs"].as_array().unwrap().iter()
            .map(|tab| tab["size_owner"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn the_latest_claim_wins_and_each_client_sees_its_own_role() {
        let mut claims = Claims::default();
        assert_eq!(roles(&mut claims, 10), ["none", "none"]);
        claims.claim("main", 1, 10);
        claims.claim("main", 2, 10);
        assert_eq!(roles(&mut claims, 10), ["self", "self"]);
        assert_eq!(roles(&mut claims, 11), ["other", "other"]);
        claims.claim("main", 1, 11);
        assert_eq!(roles(&mut claims, 10), ["other", "self"]);
        assert_eq!(roles(&mut claims, 11), ["self", "other"]);
    }

    #[test]
    fn a_departing_client_leaves_its_tabs_unclaimed_rather_than_handing_them_over() {
        let mut claims = Claims::default();
        claims.claim("main", 1, 10);
        claims.claim("main", 2, 11);
        claims.release(10);
        assert_eq!(roles(&mut claims, 11), ["none", "self"]);
    }

    #[test]
    fn a_client_fits_only_the_tab_it_shows_in_main_whatever_others_focus() {
        let mut claims = Claims::default();
        let now = Instant::now();
        assert!(!claims.can_fit("a", 1, 10, now), "an unreported client cannot fit");
        for (workspace, tab, pane, allowed) in [
            ("b", 1, "t1", false), ("a", 2, "t1", false), ("a", 1, "", false), ("a", 1, "t2", true),
        ] {
            claims.present(10, Some((workspace.into(), tab, pane.into())));
            assert_eq!(claims.can_fit("a", 1, 10, now), allowed, "{workspace}:{tab} {pane:?}");
        }
        for pane in ["t1", "t2", ""] {
            claims.present(11, Some(("a".into(), 1, pane.into())));
            assert!(claims.can_fit("a", 1, 10, now), "another client on {pane:?} cannot block the fit");
        }
        claims.present(10, None);
        assert!(!claims.can_fit("a", 1, 10, now), "a hidden workspace cannot fit");
    }

    #[test]
    fn an_active_owner_on_the_tab_holds_it_until_quiet() {
        use crate::typing_guard::QUIET;
        use std::time::Duration;
        let mut claims = Claims::default();
        let now = Instant::now();
        claims.present(10, Some(("a".into(), 1, "t1".into())));
        claims.present(11, Some(("a".into(), 1, "t2".into())));
        claims.claim("a", 1, 10);
        claims.activity(10, now);
        assert!(!claims.can_fit("a", 1, 11, now + Duration::from_secs(1)), "the active owner keeps its area");
        assert!(claims.can_fit("a", 1, 10, now), "the owner itself can refit");
        assert!(claims.can_fit("a", 1, 11, now + QUIET), "input after the owner goes quiet takes the area");
        claims.claim("a", 2, 10);
        claims.present(12, Some(("a".into(), 2, "t3".into())));
        assert!(claims.can_fit("a", 2, 12, now), "an owner active in another tab holds nothing here");
        claims.present(10, Some(("a".into(), 2, "t3".into())));
        assert!(claims.can_fit("a", 1, 11, now), "an owner that left the tab cannot hold it");
        assert!(!claims.can_fit("a", 2, 12, now), "it holds the tab it now shows");
        claims.release(10);
        assert!(claims.can_fit("a", 2, 12, now), "a departed owner holds nothing");
    }

    #[test]
    fn closed_tabs_are_forgotten_without_touching_other_workspaces() {
        let mut claims = Claims::default();
        claims.claim("main", 3, 10);
        claims.claim("other", 3, 10);
        roles(&mut claims, 10);
        assert!(!claims.owners.contains_key(&("main".to_string(), 3)));
        assert!(claims.owners.contains_key(&("other".to_string(), 3)));
    }
}
