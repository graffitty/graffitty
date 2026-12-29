//! Direct Manipulation supplies uniform scale plus translation in native pixels.
pub(super) fn travel(old: [f32; 3], new: [f32; 3], pivot: Option<[f32; 2]>, dpi: f32) -> [f32; 2] {
    let ds = new[0] - old[0];
    let pivot = match pivot {
        Some(p) if p.iter().all(|v| v.is_finite()) => p,
        _ if ds == 0. => [0.; 2],
        _ => return [0.; 2],
    };
    std::array::from_fn(|i| ds.mul_add(pivot[i], new[i + 1] - old[i + 1]) / dpi)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Phase {
    Start,
    Move,
    End,
    CoastStart,
    Coast,
    CoastEnd,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Scroll {
    coasting: bool,
    began: bool,
}
impl Scroll {
    pub(super) fn delta(&mut self) -> Phase {
        if self.coasting {
            return Phase::Coast;
        }
        if std::mem::replace(&mut self.began, true) {
            Phase::Move
        } else {
            Phase::Start
        }
    }
    pub(super) fn lift(&mut self) -> Option<[Phase; 2]> {
        if !self.began || self.coasting {
            return None;
        }
        self.coasting = true;
        Some([Phase::End, Phase::CoastStart])
    }
    pub(super) fn finish(&mut self) -> Phase {
        if std::mem::take(self).coasting {
            Phase::CoastEnd
        } else {
            Phase::End
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pivot_and_travel_do_not_move_a_stationary_anchor() {
        let pivot = Some([120., 80.]);
        let a = [1., 0., 0.];
        let b = [1.5, -60., -40.];
        let c = [1.5, -44., -48.];
        let d = [1., 16., -8.];
        assert_eq!(travel(a, b, pivot, 2.), [0., 0.]);
        assert_eq!(travel(b, c, None, 2.), [8., -4.]);
        assert_eq!(travel(c, d, pivot, 2.), [0., 0.]);
        assert_eq!(travel(a, c, pivot, 2.), [8., -4.]);
        assert_eq!(travel(a, c, None, 2.), [0., 0.]);
    }
    #[test]
    fn lift_and_interruption_keep_fling_separate() {
        use Phase::*;
        let mut s = Scroll::default();
        assert_eq!(s.delta(), Start);
        assert_eq!(s.delta(), Move);
        assert_eq!(s.lift(), Some([End, CoastStart]));
        assert_eq!(s.lift(), None);
        assert_eq!(s.delta(), Coast);
        assert_eq!(s.finish(), CoastEnd);
        assert_eq!(s.delta(), Start);
        assert_eq!(s.finish(), End);
    }
}
