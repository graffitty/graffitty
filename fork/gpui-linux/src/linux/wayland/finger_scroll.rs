//! Wayland axis stops refer to the physical axis, before Shift remapping.
#[derive(Default)]
pub(super) struct FingerScroll {
    axes: u8,
    pub(super) active: bool,
}

impl FingerScroll {
    pub(super) fn axis(&mut self, horizontal: bool, stopped: bool) {
        let bit = 1 << u8::from(horizontal);
        if stopped {
            self.axes &= !bit;
        } else {
            self.axes |= bit;
        }
    }

    /// A frame may carry both the last delta and the last stop.
    pub(super) fn frame(&mut self, sample: bool) -> (bool, bool) {
        let began = sample && !self.active;
        self.active |= sample;
        let ended = self.active && self.axes == 0;
        self.active &= !ended;
        (began, ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_once_after_both_axes_even_with_last_delta() {
        let mut scroll = FingerScroll::default();
        scroll.axis(false, false);
        scroll.axis(true, false);
        assert_eq!(scroll.frame(true), (true, false));
        scroll.axis(false, true);
        assert_eq!(scroll.frame(false), (false, false));
        assert_eq!(scroll.frame(true), (false, false));
        scroll.axis(true, true);
        assert_eq!(scroll.frame(true), (false, true));
        assert_eq!(scroll.frame(false), (false, false));
        scroll.axis(false, false);
        scroll.axis(false, true);
        assert_eq!(scroll.frame(true), (true, true));
    }
}
