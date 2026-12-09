//! `layout_applied` for a client's own `workspace_edit`: sent on its ordered
//! stream once the scene of every terminal the edit resized has reached it.
//! A client can hold its last good frame until then and never show a
//! half-reflowed workspace.
use crate::{Client, Error, Session, send};
use graffitty_protocol::layout::LayoutApplied;
use std::collections::BTreeMap;

/// One edit waiting for its resized terminals to reach the client.
pub struct Pending {
    applied: LayoutApplied,
    /// Terminal and the scene generation its resize produced.
    terminals: Vec<(u64, u64)>,
}

/// Each terminal's scene generation in `workspace`, before an edit.
pub fn generations(sessions: &BTreeMap<u64, Session>, workspace: &str) -> BTreeMap<u64, u64> {
    sessions.values().filter(|s| s.workspace == workspace).map(|s| (s.id, s.scene_generation)).collect()
}

/// The terminals whose scene generation the edit changed, at their new generation.
pub fn resized(sessions: &BTreeMap<u64, Session>, before: &BTreeMap<u64, u64>) -> Vec<(u64, u64)> {
    before.iter().filter_map(|(id, generation)| {
        let now = sessions.get(id)?.scene_generation;
        (now != *generation).then_some((*id, now))
    }).collect()
}

/// Waits for `terminals` before acknowledging `applied` to `c`, or sends it
/// now if nothing needs to reach the client.
pub fn track(c: &mut Client, sessions: &BTreeMap<u64, Session>, applied: LayoutApplied, terminals: Vec<(u64, u64)>) -> Result<(), Error> {
    c.layouts.push(Pending { applied, terminals });
    flush(c, sessions)
}

/// Sends every acknowledgement whose resized scenes the client has received,
/// in edit order. Call after the client's terminal scenes went out.
pub fn flush(c: &mut Client, sessions: &BTreeMap<u64, Session>) -> Result<(), Error> {
    while let Some(pending) = c.layouts.first() {
        let delivered = pending.terminals.iter().all(|&(id, generation)| {
            // A closed or unsubscribed terminal has nothing left to show here.
            !sessions.get(&id).is_some_and(|s| s.workspace == c.workspace)
                || !c.subscribed.contains(&id)
                || c.scenes.delivered(id, generation)
        });
        if !delivered {
            return Ok(());
        }
        let applied = c.layouts.remove(0).applied;
        send(c, applied.message())?;
    }
    Ok(())
}
