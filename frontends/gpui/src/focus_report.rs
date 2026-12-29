//! Terminal focus reports (DECSET 1004): a program that asks is told when its
//! pane gains or loses the keyboard.
use super::*;
use graffitty_terminal_core::vt::terminal::Mode;

/// The panes to tell when focus moves: (pane, bytes), the one left first.
fn changes(before: Option<u64>, now: Option<u64>) -> impl Iterator<Item = (u64, &'static [u8])> {
    let moved = before != now;
    let left = before.filter(|_| moved).map(|pane| (pane, b"\x1b[O".as_slice()));
    left.into_iter().chain(now.filter(|_| moved).map(|pane| (pane, b"\x1b[I".as_slice())))
}

impl Desktop {
    /// Reports a change of the terminal that has the keyboard. `active` is
    /// whether the window does. Focus is followed even for programs that do
    /// not ask, so one that asks later gets only real changes.
    pub(super) fn report_terminal_focus(&mut self, active: bool) {
        if self.messages.server_lost() {
            self.reported_focus = None;
            return;
        }
        // A tab preview has no live DECSET state. Wait for the first scene
        // before recording the gain, or the program can miss it permanently.
        let now = self.pane.filter(|&id| {
            active && !self.background_server && id < pane_id::CHROMIUM_BASE && self.mirrors.contains_key(&id)
        });
        if now.is_some() && now != self.reported_focus {
            self.cursor_epoch = std::time::Instant::now();
        }
        for (pane, bytes) in changes(std::mem::replace(&mut self.reported_focus, now), now) {
            let asked = self.mirrors.get(&pane)
                .is_some_and(|m| !m.exited && m.vt.mode(Mode::FOCUS_EVENT).unwrap_or(false));
            if asked && let Err(error) = self.send_pane_input(pane, bytes) {
                eprintln!("Could not report terminal focus: {error:#}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::changes;

    #[test]
    fn focus_is_reported_once_per_change_and_the_pane_left_hears_first() {
        let told = |before, now| changes(before, now).collect::<Vec<_>>();
        let (gained, lost) = (b"\x1b[I".as_slice(), b"\x1b[O".as_slice());
        assert_eq!(told(None, Some(1)), [(1, gained)]);
        assert_eq!(told(Some(1), Some(1)), []);
        assert_eq!(told(Some(1), Some(2)), [(1, lost), (2, gained)]);
        assert_eq!(told(Some(2), None), [(2, lost)]);
    }
}
