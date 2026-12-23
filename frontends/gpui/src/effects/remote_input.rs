//! Keys the server typed into a pane (`gft terminal press`, demo typing)
//! burst the same effects as local typing, at each key's cell.
//! Observational only: nothing is sent and focus does not move.
use super::*;

/// One `terminal_input` key: its cell before input and the typed code point
/// (8 Backspace, 127 Delete, 0 none).
fn keys(message: &Value) -> Vec<([u16; 2], Option<char>)> {
    let cell = |v: &Value| u16::try_from(v.as_u64()?).ok();
    message["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|key| {
            let at = [cell(&key["cell"][0])?, cell(&key["cell"][1])?];
            let unicode = key["unicode"].as_u64().and_then(|u| char::from_u32(u32::try_from(u).ok()?)).filter(|c| *c != '\0');
            Some((at, unicode))
        })
        .collect()
}

/// The terminal whose keys show: the focused one, once it is painted.
fn shown_pane(message: &Value, focused: Option<u64>, painted: impl Fn(u64) -> bool) -> Option<u64> {
    message["session"].as_u64().filter(|&id| focused == Some(id) && id < pane_id::CHROMIUM_BASE && painted(id))
}

impl Desktop {
    /// RemoteClient._input_activity: only the focused pane's keys show.
    pub(crate) fn terminal_input_effects(&mut self, message: &Value) {
        let Some(id) = shown_pane(message, self.pane, |id| self.frames.contains_key(&id)) else { return };
        let keys = keys(message);
        if keys.is_empty() {
            return;
        }
        // WorkspaceView._typing_started: remote/scripted typing into the focused
        // pane inside Main returns a pan-only excursion to Main View too.
        self.return_to_main_for_typing();
        for (at, key) in keys {
            // WorkspaceView._typing_started: the typed pane's camera reacts too.
            self.adaptive.typed(id);
            self.settle.typed(self.tab, id);
            self.decorations.pulse_at(id, self.frames.get(&id), self.cell(id), &self.settings.settings, key, self.mirrors.get(&id), Some(at));
            if self.decorations.gate.allows("pane_zoom") {
                self.typing_pane.pulse(self.tab, id, &self.settings.settings);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn another_viewers_typing_shows_only_in_the_focused_visible_pane() {
        use super::{pane_id::CHROMIUM_BASE, shown_pane};
        let message = |id: u64| json!({"type": "terminal_input", "session": id, "keys": [{"unicode": 97, "cell": [0, 0]}]});
        assert_eq!(shown_pane(&message(7), Some(7), |_| true), Some(7));
        assert_eq!(shown_pane(&message(7), Some(7), |_| false), None, "the pane is not painted");
        assert_eq!(shown_pane(&message(7), Some(8), |_| true), None, "another pane has the focus");
        assert_eq!(shown_pane(&message(7), None, |_| true), None);
        assert_eq!(shown_pane(&message(CHROMIUM_BASE), Some(CHROMIUM_BASE), |_| true), None, "a page has no typing effects");
        assert_eq!(shown_pane(&json!({"type": "terminal_input"}), Some(7), |_| true), None);
    }

    #[test]
    fn keys_carry_their_cell_and_code_point() {
        let message = json!({"type": "terminal_input", "session": 3, "keys": [
            {"unicode": 120, "cell": [4, 2]}, {"unicode": 8, "cell": [5, 2]}, {"unicode": 0, "cell": [1, 0]}, {"cell": "bad"}
        ]});
        assert_eq!(super::keys(&message), vec![([4, 2], Some('x')), ([5, 2], Some('\x08')), ([1, 0], None)]);
    }

    #[test]
    fn keys_decode_multibyte_unicode_and_pulse_at_each_server_cell_once() {
        let demo = json!({"type": "terminal_input", "session": 1, "keys": [
            {"unicode": u32::from('한'), "cell": [3, 1]},
            {"unicode": u32::from('🙂'), "cell": [5, 1]},
        ]});
        let alt_b = json!({"type": "terminal_input", "session": 1, "keys": [
            {"unicode": u32::from('b'), "cell": [7, 2]},
        ]});
        let quiet_empty = json!({"type": "terminal_input", "session": 1, "keys": []});
        let ordinary_c = json!({"type": "terminal_input", "session": 1, "keys": [
            {"unicode": u32::from('c'), "cell": [8, 2]},
        ]});

        assert_eq!(super::keys(&demo), vec![([3, 1], Some('한')), ([5, 1], Some('🙂'))]);
        assert_eq!(super::keys(&alt_b), vec![([7, 2], Some('b'))]);
        assert!(super::keys(&quiet_empty).is_empty());
        assert_eq!(super::keys(&ordinary_c), vec![([8, 2], Some('c'))]);

        let mut mirror = super::Mirror::new(40, 8, (10, 20), Default::default()).unwrap();
        let frame = super::Rc::new(mirror.frame(14).unwrap().0);
        assert_eq!(frame.cursor, [0, 0]);
        let cell = [10., 20.];
        let cfg = super::Settings::default();
        let mut fx = super::TerminalFx::default();

        for message in [&demo, &alt_b, &quiet_empty, &ordinary_c] {
            for (at, key) in super::keys(message) {
                fx.pulse_at(1, Some(&frame), cell, &cfg, key, Some(&mirror), Some(at));
            }
        }

        let centers: Vec<[f32; 2]> = fx.splashes.iter().map(|&(_, pos)| pos).collect();
        assert_eq!(
            centers,
            vec![
                [3.5 * cell[0], 1.5 * cell[1]],
                [5.5 * cell[0], 1.5 * cell[1]],
                [7.5 * cell[0], 2.5 * cell[1]],
                [8.5 * cell[0], 2.5 * cell[1]],
            ],
            "each observational key bursts once at the server-reported cell, not frame.cursor"
        );
        assert_eq!(fx.embers.len(), 4 * 6);
    }
}
