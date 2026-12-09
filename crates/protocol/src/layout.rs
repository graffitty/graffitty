//! `layout_applied`: the owner's word that a client's `workspace_edit` has
//! reached that client in full.
//!
//! The owner sends it on the client's ordered stream after the edit's reply
//! and after the resized scene of every terminal the edit resized and the
//! client subscribes to. Receiving it means the client already holds the
//! reflowed workspace. An edit that resized nothing is applied at once.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutApplied {
    /// The `request` of the client's `workspace_edit`.
    pub edit: u64,
    /// The workspace revision the edit produced.
    pub revision: u64,
}

impl LayoutApplied {
    pub const TYPE: &'static str = "layout_applied";

    pub fn message(self) -> Value {
        serde_json::json!({"type": Self::TYPE, "edit": self.edit, "revision": self.revision})
    }

    /// The acknowledgement in `value`, if it is one.
    pub fn parse(value: &Value) -> Option<Self> {
        if value["type"] != Self::TYPE {
            return None;
        }
        Some(Self { edit: value["edit"].as_u64()?, revision: value["revision"].as_u64()? })
    }
}

#[cfg(test)]
mod tests {
    use super::LayoutApplied;

    #[test]
    fn round_trips_and_rejects_other_messages() {
        let applied = LayoutApplied { edit: 7, revision: 12 };
        let message = applied.message();
        assert_eq!(message["type"], "layout_applied");
        assert_eq!(LayoutApplied::parse(&message), Some(applied));
        assert_eq!(LayoutApplied::parse(&serde_json::json!({"type": "ack", "request": 7})), None);
        assert_eq!(LayoutApplied::parse(&serde_json::json!({"type": "layout_applied", "edit": 7})), None);
    }
}
