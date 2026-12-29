//! The touch strip contributes one chord per content press. Hardware
//! modifiers remain live and are combined at the platform boundary.
use std::collections::BTreeMap;
type Chord = [u8; 3];

#[derive(Default)]
pub struct PointerChords(BTreeMap<u64, (Chord, u8)>);

impl PointerChords {
    pub fn packet(
        &mut self,
        target: u64,
        down: u8,
        up: u8,
        visible: bool,
        live: &mut Chord,
    ) -> Chord {
        if let Some((saved, buttons)) = self.0.get_mut(&target) {
            let result = *saved;
            *buttons = (*buttons | down) & !up;
            if *buttons == 0 {
                self.0.remove(&target);
            }
            return result;
        }
        let saved = if visible { *live } else { [0; 3] };
        if down != 0 {
            self.0.insert(target, (saved, down));
            if visible {
                for m in live {
                    if *m == 1 {
                        *m = 0;
                    }
                }
            }
        }
        saved
    }

    /// Wheel and pan packets over a held target belong to its press.
    /// Only an independent wheel action can spend a new one-shot.
    pub fn wheel(&self, target: u64, visible: bool, live: &mut Chord, spend: bool) -> Chord {
        if let Some((saved, _)) = self.0.get(&target) {
            return *saved;
        }
        if !visible {
            return [0; 3];
        }
        let saved = *live;
        if spend {
            for m in live {
                if *m == 1 {
                    *m = 0;
                }
            }
        }
        saved
    }

    pub fn cancel(&mut self, target: u64) -> Chord {
        self.0.remove(&target).map(|(m, _)| m).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_modified_presses_keep_independent_chords() {
        let mut p = PointerChords::default();
        let mut live = [0; 3];
        assert_eq!(p.packet(1, 1, 0, true, &mut live), [0; 3]);
        live = [1, 0, 2];
        assert_eq!(p.packet(1, 0, 0, true, &mut live), [0; 3]);
        assert_eq!(p.packet(2, 1, 0, true, &mut live), [1, 0, 2]);
        assert_eq!(live, [0, 0, 2]);
        live = [0, 1, 0];
        assert_eq!(p.packet(1, 0, 1, true, &mut live), [0; 3]);
        assert_eq!(p.packet(2, 2, 0, true, &mut live), [1, 0, 2]);
        assert_eq!(p.packet(2, 0, 1, false, &mut live), [1, 0, 2]);
        assert_eq!(p.packet(2, 0, 2, false, &mut live), [1, 0, 2]);
        assert_eq!(live, [0, 1, 0]);
        assert_eq!(p.packet(2, 0, 0, false, &mut live), [0; 3]);
    }

    #[test]
    fn a_wheel_over_a_held_target_cannot_spend_a_new_chord() {
        for original in [[0; 3], [1, 0, 0]] {
            let mut chords = PointerChords::default();
            let mut live = original;
            chords.packet(1, 1, 0, true, &mut live);
            live = [0, 1, 0];
            for spend in [false, true] {
                assert_eq!(chords.wheel(1, true, &mut live, spend), original);
                assert_eq!(live, [0, 1, 0]);
            }
            assert_eq!(chords.packet(1, 0, 1, true, &mut live), original);
            assert_eq!(chords.wheel(1, true, &mut live, true), [0, 1, 0]);
            assert_eq!(live, [0; 3]);
        }
    }

    #[test]
    fn an_unmatched_release_cannot_spend_a_latch() {
        let mut p = PointerChords::default();
        let mut live = [1, 0, 0];
        p.packet(1, 0, 1, true, &mut live);
        assert_eq!(live, [1, 0, 0]);
        p.packet(1, 1, 0, true, &mut live);
        assert_eq!(p.cancel(1), [1, 0, 0]);
        assert_eq!(p.cancel(1), [0; 3]);
    }
}
