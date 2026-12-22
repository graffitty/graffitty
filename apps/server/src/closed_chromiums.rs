//! Chromium panes that recently closed, by workspace.
//!
//! A client may send a request, such as an automated resize, for a pane
//! that closed before it saw the close. Such a request gets `pane_closed`,
//! which clients need not report. Anything else stays `invalid_target`: a
//! pane in another workspace, an id that never existed or one closed long
//! ago reads the same, so the reply reveals nothing outside the workspace.
use crate::{Error, api};
use graffitty_protocol::pane_id;
use serde_json::Value;
use std::collections::VecDeque;

/// Closes remembered; older ones read as unknown targets again.
const REMEMBERED: usize = 256;

#[derive(Default)]
pub(crate) struct ClosedChromiums(VecDeque<(u64, String)>);

impl ClosedChromiums {
    pub(crate) fn remember(&mut self, id: u64, workspace: &str) {
        self.0.retain(|(known, _)| *known != id);
        if self.0.len() == REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back((id, workspace.to_owned()));
    }

    /// `target` is exactly the canonical `cN` of a Chromium pane that
    /// closed in `workspace` and is not `live` again.
    pub(crate) fn closed(&self, workspace: &str, target: &str, live: impl Fn(u64) -> bool) -> bool {
        let Some(id) = pane_id::parse(target) else { return false };
        id > pane_id::CHROMIUM_BASE
            && pane_id::address(id) == target
            && !live(id)
            && self.0.iter().any(|(known, closed_in)| *known == id && closed_in == workspace)
    }

    /// The reply to a `chromium` target that `workspace` cannot resolve.
    /// Only a resize of a pane closed here is `pane_closed`: a request sent
    /// before its client saw the close.
    pub(crate) fn unresolved_target(&self, workspace: &str, target: &str, action: &Value,
        live: impl Fn(u64) -> bool) -> Error {
        if action == "resize" && self.closed(workspace, target, live) {
            api::error("pane_closed", "Pane is closed")
        } else {
            api::error("invalid_target", "Unknown chromium pane target in this session")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const C1: u64 = pane_id::CHROMIUM_BASE + 1;
    const C2: u64 = pane_id::CHROMIUM_BASE + 2;

    #[test]
    fn only_an_exact_closed_chromium_in_the_same_workspace_is_closed() {
        let mut closed = ClosedChromiums::default();
        closed.remember(C1, "main");
        let gone = |_| false;
        assert!(closed.closed("main", "c1", gone));
        // Another workspace learns nothing about it.
        assert!(!closed.closed("other", "c1", gone));
        // Never opened, a terminal address, or not canonical.
        for target in ["c2", "t1", "c01", "C1", "c1 ", "%1", "1", ""] {
            assert!(!closed.closed("main", target, gone), "{target}");
        }
        // Live again: a real target error, not a stale request.
        assert!(!closed.closed("main", "c1", |id| id == C1));
    }

    #[test]
    fn a_reused_id_belongs_to_its_latest_workspace_and_old_closes_expire() {
        let mut closed = ClosedChromiums::default();
        closed.remember(C1, "main");
        closed.remember(C1, "other");
        assert!(!closed.closed("main", "c1", |_| false));
        assert!(closed.closed("other", "c1", |_| false));

        closed.remember(C2, "main");
        for n in 3..=REMEMBERED as u64 + 1 {
            closed.remember(pane_id::CHROMIUM_BASE + n, "main");
        }
        assert_eq!(closed.0.len(), REMEMBERED);
        assert!(!closed.closed("other", "c1", |_| false), "the oldest close expired");
        assert!(closed.closed("main", "c2", |_| false));
    }

    /// The reply `Server::chromium_target_params` sends for a target its
    /// workspace cannot resolve, as GPUI's `chromium.command` resize sends it.
    #[test]
    fn stale_resize_after_close_is_pane_closed_only_in_its_own_workspace() {
        let code = |closed: &ClosedChromiums, workspace: &str, target: &str, action: Value, live: bool| {
            api::error_details(&closed.unresolved_target(workspace, target, &action, |id| live && id == C1))
                ["code"].as_str().unwrap().to_owned()
        };
        let resize = || serde_json::json!("resize");
        let mut closed = ClosedChromiums::default();
        assert_eq!(code(&closed, "main", "c1", resize(), false), "invalid_target", "not closed yet");
        closed.remember(C1, "main");
        assert_eq!(code(&closed, "main", "c1", resize(), false), "pane_closed");
        assert_eq!(code(&closed, "other", "c1", resize(), false), "invalid_target",
            "another workspace learns nothing");
        for action in [serde_json::json!("navigate"), serde_json::json!(null), serde_json::json!(["resize"])] {
            assert_eq!(code(&closed, "main", "c1", action, false), "invalid_target", "only a resize is stale");
        }
        for target in ["main:c1", "c01", "t1"] {
            assert_eq!(code(&closed, "main", target, resize(), false), "invalid_target", "{target}");
        }
        assert_eq!(code(&closed, "main", "c1", resize(), true), "invalid_target", "live again");
    }
}
