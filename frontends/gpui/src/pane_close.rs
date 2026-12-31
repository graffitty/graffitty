//! Closing the focused pane focuses its nearest survivor and reveals it.
use super::*;

/// The view a close left, captured before the closed pane's rect is gone.
pub(super) struct Origin {
    tab: u64,
    key: String,
    rects: BTreeMap<String, [f32; 4]>,
    /// Away from Main View.
    overview: bool,
    /// The deliberate view then (no typing camera), when it was drawn.
    view: Option<(f32, f32, f32)>,
}

/// `_finish_pane_close`: the shown survivor whose centre was closest
/// to the closed pane's, by the rects before the close.
pub(super) fn nearest_survivor<'a>(
    rects: &BTreeMap<String, [f32; 4]>,
    closed: &str,
    survivors: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let centre = |r: &[f32; 4]| [r[0] + r[2] * 0.5, r[1] + r[3] * 0.5];
    let from = centre(rects.get(closed)?);
    survivors
        .into_iter()
        .filter(|key| *key != closed)
        .filter_map(|key| {
            let [x, y] = centre(rects.get(key)?);
            Some((key, (x - from[0]).powi(2) + (y - from[1]).powi(2)))
        })
        .fold(None, |best: Option<(&str, f32)>, (key, d)| match best {
            Some((_, b)) if b <= d => best,
            _ => Some((key, d)),
        })
        .map(|(key, _)| key)
}

impl Desktop {
    /// Before `select(tab)` rearranges: the focused pane of the shown tab
    /// left the workspace.
    pub(super) fn pane_close_origin(&self, next: Option<u64>) -> Option<Origin> {
        let (tab, id) = (self.tab?, self.pane?);
        if next != Some(tab) || self.geometry.is_some() {
            return None;
        }
        let key = pane_id::address(id);
        if !self.pane_rects.contains_key(&key)
            || self.state.layout.tabs.values().any(|layout| layout.window(&key).is_some())
            || !self.state.layout.tabs.contains_key(&tab)
        {
            return None;
        }
        Some(Origin {
            tab,
            key,
            rects: self.pane_rects.clone(),
            overview: self.framing != framing::FrameMode::Main || self.navigation != framing::Navigation::default(),
            view: self.resize_anchor.filter(|anchor| anchor.2 == tab).map(|anchor| anchor.4),
        })
    }

    /// After `select` chose the shown panes: focus the nearest survivor and
    /// leave the camera move to the next frame.
    pub(super) fn finish_pane_close(&mut self, origin: Origin, shown: &[SessionId]) -> Result<()> {
        if self.tab != Some(origin.tab) {
            return Ok(());
        }
        let keys: Vec<String> = shown.iter().map(|id| pane_id::address(id.0)).collect();
        let Some(nearest) = nearest_survivor(&origin.rects, &origin.key, keys.iter().map(String::as_str))
            .and_then(pane_id::parse)
        else {
            return Ok(());
        };
        if self.pane != Some(nearest) {
            self.composition = Default::default();
        }
        self.pane = Some(nearest);
        if self.follow_close() {
            self.adaptive.after_close(nearest);
        }
        self.close_reveal = Some((nearest, origin));
        self.request_pane_focus(nearest)
    }

    /// `pan_after_close`, once the window can project the sheet.
    pub(super) fn pan_after_close(&mut self, win: &Window) {
        if win.window_handle() != self.host_window { return; }
        let Some((id, origin)) = self.close_reveal.take() else { return };
        let key = pane_id::address(id);
        let (Some(rect), Some(area)) = (
            self.pane_rects.get(&key).copied(),
            (self.tab == Some(origin.tab)).then(|| self.state.tabs.get(&origin.tab)).flatten().map(|t| t.area),
        ) else {
            return;
        };
        self.magnet.release();
        let continuous = self.keeps_camera_on_close();
        if !origin.overview {
            let grown = [area[0] - 1., area[1] - 1., area[2] + 2., area[3] + 2.];
            // Staying in Main View keeps its camera, typing zoom included.
            if (0..2).all(|a| rect[a] >= grown[a] && rect[a] + rect[a + 2] <= grown[a] + grown[a + 2]) {
                self.framing = framing::FrameMode::Main;
                self.navigation = Default::default();
                return;
            }
        } else if let Some(view) = origin.view {
            // The excursion keeps its place, even when it was fitted to the closed pane.
            if continuous {
                self.keep_base_view(win, area, view);
            } else {
                self.keep_view(win, area, view);
            }
        }
        if continuous {
            self.reveal_navigation_target_with(id, win, false, true);
        } else {
            self.reveal_navigation_target(id, win);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::nearest_survivor;
    use std::collections::BTreeMap;

    #[test]
    fn closing_focuses_the_pane_whose_centre_was_closest() {
        let rects: BTreeMap<String, [f32; 4]> = [
            ("t1".to_owned(), [0., 0., 100., 100.]),
            ("t2".to_owned(), [300., 0., 100., 100.]),
            ("t3".to_owned(), [110., 0., 100., 100.]),
            ("t4".to_owned(), [0., 105., 100., 100.]),
        ]
        .into();
        assert_eq!(nearest_survivor(&rects, "t1", ["t1", "t2", "t3", "t4"]), Some("t4"));
        // A pane without a rect before the close is not a candidate.
        assert_eq!(nearest_survivor(&rects, "t1", ["t5", "t2"]), Some("t2"));
        assert_eq!(nearest_survivor(&rects, "t9", ["t2"]), None);
    }

    #[test]
    fn closing_far_end_of_three_floating_panes_picks_near_survivor_and_reveals_with_minimal_pan() {
        use graffitty_workspace_core::navigation::reveal_delta;

        let far = [-1800., 100., 400., 300.];
        let near = [600., 100., 400., 300.];
        let closing = [1100., 100., 400., 300.];
        let rects: BTreeMap<String, [f32; 4]> = [
            ("t1".to_owned(), far),
            ("t2".to_owned(), near),
            ("t3".to_owned(), closing),
        ]
        .into();

        assert_eq!(nearest_survivor(&rects, "t3", ["t1", "t2"]), Some("t2"));

        // Viewport centered on `closing` at zoom 0.6 (a 480x360 logical view covers 800x600 canvas).
        let zoom = 0.6_f32;
        let viewport = [900., -50., 800., 600.];
        let delta = reveal_delta(viewport, near, None, 24.0 / zoom);
        assert!(delta[0] < 0., "must pan left toward the near survivor: {delta:?}");
        assert_eq!(delta[1], 0., "vertical alignment requires no vertical pan");
        let panned = [viewport[0] + delta[0], viewport[1] + delta[1], viewport[2], viewport[3]];
        assert_eq!(reveal_delta(panned, near, None, 24.0 / zoom), [0., 0.], "reveal settles in one pan");
    }
}
