//! Decide who sizes a shared Main View. Each connection owns its own observation state.
pub type Area = [f32; 4];
pub const ACTIVITY_MS: u64 = 1000;

/// A reply carries the accepted layout. Only a full topology identifies the
/// owner and the resulting pane geometry. Either message may arrive first.
pub fn claim_settled(ack: Option<u64>, topology: Option<u64>, elapsed_ms: u64) -> bool {
    elapsed_ms > 10_000 || ack.zip(topology).is_some_and(|(a, t)| t >= a)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SizeOwner {
    #[default]
    None,
    SelfOwned,
    Other,
}

impl SizeOwner {
    pub fn parse(value: &str) -> Self {
        match value {
            "self" => Self::SelfOwned,
            "other" => Self::Other,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityEffect {
    None,
    RefreshHold,
    RequestClaim,
}

pub fn activity(owner: SizeOwner, discrete: bool, pending: bool) -> ActivityEffect {
    match owner {
        SizeOwner::SelfOwned => ActivityEffect::RefreshHold,
        _ if discrete && !pending => ActivityEffect::RequestClaim,
        _ => ActivityEffect::None,
    }
}

pub fn same_area(a: Area, b: Area) -> bool {
    (0..4).all(|i| (a[i] - b[i]).abs() < 0.5)
}

#[derive(Debug, Default)]
pub struct Follow {
    observed_tab: Option<u64>,
    observed_area: Option<Area>,
    held: bool,
    attached: bool,
    explicit: Option<u64>,
}

impl Follow {
    pub fn request(&mut self, tab: u64) {
        self.explicit = Some(tab);
    }

    pub fn requested(&self, tab: u64) -> bool {
        self.explicit == Some(tab)
    }

    pub fn claimed(&mut self) {
        self.explicit = None;
        self.attached = true;
        self.held = true;
    }

    pub fn reconnect(&mut self) {
        self.attached = false;
        self.observed_tab = None;
        self.explicit = None;
    }

    /// Keep requests until the transport actually sends them. A resize or attach
    /// may refit an unclaimed tab, but only discrete input can take another owner's tab.
    pub fn observe(
        &mut self,
        tab: Option<u64>,
        owner: SizeOwner,
        area: Area,
        current: Option<Area>,
        fit: bool,
        pending: bool,
    ) -> bool {
        if !area.iter().all(|n| n.is_finite()) || area[2] < 1. || area[3] < 1. {
            return false;
        }
        let resized = self
            .observed_area
            .replace(area)
            .is_some_and(|old| !same_area(old, area));
        if !fit {
            self.explicit = None;
            return false;
        }
        let Some(tab) = tab else {
            self.reconnect();
            self.held = false;
            return false;
        };
        let switched = self
            .observed_tab
            .replace(tab)
            .is_some_and(|prev| prev != tab);
        if switched {
            self.request(tab);
        }
        match owner {
            SizeOwner::SelfOwned => self.held = true,
            SizeOwner::Other => self.held = false,
            SizeOwner::None => {}
        }
        let differs = current.is_none_or(|other| !same_area(other, area));
        if self.requested(tab) {
            if owner != SizeOwner::SelfOwned || differs {
                return true;
            }
            self.explicit = None;
        }
        if owner == SizeOwner::Other {
            return false;
        }
        if resized {
            self.attached = false;
        }
        if !self.attached {
            return true;
        }
        !pending && self.held && (differs || owner == SizeOwner::None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Follow, SizeOwner, activity, same_area};
    const AREA: [f32; 4] = [0., 34., 1200., 726.];

    #[test]
    fn a_claim_waits_for_both_messages_or_expires() {
        use super::claim_settled;
        assert!(!claim_settled(None, Some(9), 100));
        assert!(!claim_settled(Some(8), None, 100));
        assert!(!claim_settled(Some(8), Some(7), 10_000));
        assert!(claim_settled(Some(8), Some(8), 100));
        assert!(claim_settled(Some(8), Some(9), 100));
        assert!(claim_settled(None, None, 10_001));
    }

    #[test]
    fn input_and_ownership_matrix() {
        use super::ActivityEffect::*;
        for pending in [true, false] {
            for discrete in [true, false] {
                assert_eq!(
                    activity(SizeOwner::SelfOwned, discrete, pending),
                    RefreshHold
                );
                for owner in [SizeOwner::None, SizeOwner::Other] {
                    assert_eq!(
                        activity(owner, discrete, pending),
                        if discrete && !pending {
                            RequestClaim
                        } else {
                            None
                        }
                    );
                }
            }
        }
    }

    #[test]
    fn two_idle_views_of_different_heights_do_not_trade_the_tab_back() {
        let mut views = [Follow::default(), Follow::default()];
        let areas = [AREA, [0., 34., 1200., 680.]];
        let tab = Some(7);
        assert!(views[0].observe(tab, SizeOwner::None, AREA, Some(AREA), true, false));
        views[0].claimed();
        for (turn, owner) in [0, 1, 0].into_iter().enumerate() {
            if turn > 0 {
                views[owner].request(7);
                assert!(views[owner].observe(
                    tab,
                    SizeOwner::Other,
                    areas[owner],
                    Some(areas[1 - owner]),
                    true,
                    false
                ));
                views[owner].claimed();
            }
            // Terminal updates can repaint either view without user input.
            for frame in 0..120 {
                for (i, view) in views.iter_mut().enumerate() {
                    let role = if i == owner {
                        SizeOwner::SelfOwned
                    } else {
                        SizeOwner::Other
                    };
                    let mut local = areas[i];
                    local[3] += if frame % 2 == 0 { 0.125 } else { -0.125 };
                    assert!(!view.observe(tab, role, local, Some(areas[owner]), true, false));
                }
            }
        }
    }

    #[test]
    fn resize_ignores_subpixel_noise_and_pending_claims() {
        let mut f = Follow::default();
        let mut area = AREA;
        assert!(f.observe(Some(1), SizeOwner::None, area, Some(area), true, false));
        f.claimed();
        area[2] += 0.49;
        assert!(same_area(AREA, area));
        assert!(!f.observe(Some(1), SizeOwner::SelfOwned, area, Some(AREA), true, false));
        area[2] += 0.5;
        assert!(f.observe(Some(1), SizeOwner::SelfOwned, area, Some(AREA), true, false));
        f.claimed();
        assert!(!f.observe(Some(1), SizeOwner::None, area, Some(AREA), true, true));
    }
}
